use super::{
    http::{read_body_up_to, MAX_FILE_BYTES, TIMEOUT},
    tag_from_ref,
    trust_root::TrustRoots,
    CheckError,
};
use crate::{forge::Forge, ubi::ReleaseInfo};
use anyhow::{anyhow, Context, Result};
use log::{debug, warn};
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use sigstore_verify::{
    trust_root::SigstoreInstance,
    types::{Bundle, Sha256Hash, SignatureContent},
    IdentityMatcher, VerificationPolicy,
};
use url::Url;

const RELEASE_PREDICATE_TYPE: &str = "https://in-toto.io/attestation/release/v0.2";
const PROVENANCE_PREDICATE_TYPE: &str = "https://slsa.dev/provenance/v1";

// GitHub signs release attestations itself, with a certificate that has this as its SAN.
const RELEASE_SIGNER: &str = "https://dotcom.releases.github.com";
// A build provenance attestation is signed with a certificate that Sigstore issued for a GitHub
// Actions OIDC token.
pub(super) const ACTIONS_OIDC_ISSUER: &str = "https://token.actions.githubusercontent.com";

// We ask for 100 attestations per page, and one file rarely has more than a few. The cap keeps a
// server that keeps sending `next` links from sending us into an endless loop.
const MAX_ATTESTATION_PAGES: usize = 5;

pub(crate) const RELEASE_ATTESTATION: &str = "release attestation";
pub(crate) const PROVENANCE_ATTESTATION: &str = "build provenance attestation";

// Checks the GitHub attestations for a file with the given digest, and returns the kinds that
// passed. An empty list means there were none to check.
pub(crate) async fn check(
    forge: &Forge,
    client: &Client,
    roots: &mut TrustRoots,
    release: &ReleaseInfo,
    asset_name: &str,
    sha256_hex: &str,
) -> Result<Vec<&'static str>, CheckError> {
    let digest = Sha256Hash::from_hex(sha256_hex)
        .with_context(|| format!("`{sha256_hex}` is not a SHA-256 digest in hex"))
        .map_err(CheckError::Failed)?;
    let entries = fetch_attestation_list(forge, client, sha256_hex)
        .await
        .map_err(CheckError::Lookup)?;
    debug!("found {} attestation(s) for `{asset_name}`", entries.len());

    // The tag in the release info is not signed. When the caller asked for a tag, that is the one
    // the attestation has to name, so that a server can't hand us an older release in its place.
    let tag = forge.requested_tag().or(release.tag.as_deref());

    let mut release_check = KindCheck::default();
    let mut provenance_check = ProvenanceCheck::default();
    let mut unreadable = None;
    for entry in entries {
        // The initiator is not signed, so we only use it to skip a download we don't need. What
        // kind of attestation a bundle holds comes from the signed statement inside it.
        let already_passed = match entry.initiator.as_deref() {
            Some("github") => release_check.passed,
            Some("user") => provenance_check.passed(),
            _ => false,
        };
        if already_passed {
            continue;
        }

        // One bundle that we can't get or can't parse must not hide another one that verifies, so
        // we keep going and decide what this means once we have seen them all.
        let bundle = match entry.bundle(client).await {
            Ok(bundle) => bundle,
            Err(e) => {
                debug!("could not read an attestation: {e:#}");
                unreadable = Some(e);
                continue;
            }
        };
        let SignatureContent::DsseEnvelope(envelope) = &bundle.content else {
            debug!("skipping a bundle that is not an attestation");
            continue;
        };
        let payload = envelope.payload.as_bytes();
        let kind = match serde_json::from_slice::<StatementKind>(payload)
            .context("failed to parse the statement in a Sigstore bundle from GitHub")
        {
            Ok(kind) => kind,
            Err(e) => {
                debug!("could not read an attestation: {e:#}");
                unreadable = Some(e);
                continue;
            }
        };

        match kind.predicate_type.as_str() {
            RELEASE_PREDICATE_TYPE => {
                let res = verify_release_attestation(
                    roots,
                    &digest,
                    &bundle,
                    payload,
                    forge.project_name(),
                    tag,
                )
                .await;
                release_check.record(res);
            }
            PROVENANCE_PREDICATE_TYPE => {
                let res = verify_provenance_attestation(
                    roots,
                    &digest,
                    &bundle,
                    forge.project_name(),
                    tag,
                )
                .await;
                provenance_check.record(res);
            }
            other => debug!("skipping an attestation with the predicate type `{other}`"),
        }
    }

    if release.immutable && !release_check.found {
        // The one we could not read may have been the release attestation, so we can't say that
        // there is none. The caller treats a failed lookup for an immutable release as an error.
        if let Some(e) = unreadable {
            return Err(CheckError::Lookup(e));
        }
        // Without this, someone who could swap an asset could get past the check by not having an
        // attestation for the new file.
        return Err(CheckError::Failed(anyhow!(
            "GitHub says that this release is immutable, so it must have a release attestation \
             that covers `{asset_name}`, but there is none",
        )));
    }

    let mut passed = vec![];
    if release_check.finish(RELEASE_ATTESTATION, asset_name)? {
        passed.push(RELEASE_ATTESTATION);
    }
    let release_passed = !passed.is_empty();
    if provenance_check.finish(asset_name, tag, release_passed)? {
        passed.push(PROVENANCE_ATTESTATION);
    }
    if let Some(e) = unreadable {
        if passed.is_empty() {
            return Err(CheckError::Lookup(e));
        }
        warn!(
            "Could not read one of the attestations for `{asset_name}`, but another one \
             verified: {e:#}",
        );
    }
    Ok(passed)
}

#[derive(Debug, Deserialize)]
struct AttestationList {
    attestations: Vec<AttestationEntry>,
}

#[derive(Debug, Deserialize)]
struct AttestationEntry {
    // GitHub sends the bundle inline in some responses, and only as a link in others. Newer
    // versions of its API only send the link.
    bundle: Option<serde_json::Value>,
    // This is not a `Url` because a link that does not parse would then fail the whole list, with
    // an error that quotes the link and the access token in it.
    bundle_url: Option<String>,
    initiator: Option<String>,
}

async fn fetch_attestation_list(
    forge: &Forge,
    client: &Client,
    sha256_hex: &str,
) -> Result<Vec<AttestationEntry>> {
    let mut url = Some(attestations_url(forge, sha256_hex)?);
    let mut entries = vec![];
    let mut pages = 0;
    while let Some(page_url) = url.take() {
        if pages == MAX_ATTESTATION_PAGES {
            debug!("Stopping after {MAX_ATTESTATION_PAGES} pages of attestations");
            break;
        }
        pages += 1;

        let resp = forge
            .send_api_request(client, page_url.clone(), "Getting attestations")
            .await?;
        // GitHub sends a 404 for a repo that has no attestations at all, and an empty list for a
        // repo that has some but none for this digest. We got here by reading a release from this
        // repo, so a 404 is not about the repo being missing.
        if resp.status() == StatusCode::NOT_FOUND {
            break;
        }
        let resp = resp
            .error_for_status()
            .with_context(|| format!("HTTP request to {page_url} returned an error status"))?;
        let next_url = Forge::next_page_url(&resp);
        let list = resp
            .json::<AttestationList>()
            .await
            .context("failed to parse attestations JSON response")?;
        entries.extend(list.attestations);
        url = next_url.and_then(|next| forge.next_page_on_our_origin(next));
    }
    Ok(entries)
}

fn attestations_url(forge: &Forge, sha256_hex: &str) -> Result<Url> {
    let (owner, repo) = forge.project_name().split_once('/').ok_or_else(|| {
        anyhow!(
            "the project name `{}` is not an owner and a repo",
            forge.project_name()
        )
    })?;

    let mut url = forge.api_base_url().clone();
    url.path_segments_mut()
        .expect("http and https URLs always have path segments")
        .push("repos")
        .push(owner)
        .push(repo)
        .push("attestations")
        .push(&format!("sha256:{sha256_hex}"));
    url.query_pairs_mut().append_pair("per_page", "100");
    Ok(url)
}

impl AttestationEntry {
    async fn bundle(self, client: &Client) -> Result<Bundle> {
        let json = if let Some(bundle) = self.bundle.filter(|b| !b.is_null()) {
            bundle.to_string()
        } else {
            let url = self.bundle_url.ok_or_else(|| {
                anyhow!("an attestation from GitHub has no bundle and no bundle URL")
            })?;
            let url = Url::parse(&url)
                .map_err(|e| anyhow!("an attestation from GitHub has a bad bundle URL: {e}"))?;
            fetch_bundle(client, &url).await?
        };
        Bundle::from_json(&json).context("failed to parse a Sigstore bundle from GitHub")
    }
}

// The link is to a file on another host, not to the GitHub API, and it carries its own short-lived
// access token in its query. The file is the bundle JSON as one raw snappy block.
//
// This never sends the forge token. The link does not need it, and an unsigned API response picks
// the host.
async fn fetch_bundle(client: &Client, url: &Url) -> Result<String> {
    // The query holds an access token, so we leave it out of logs and errors.
    let shown = {
        let mut u = url.clone();
        u.set_query(None);
        u
    };
    debug!("Getting attestation bundle from `{shown}`");

    // An error from reqwest has the whole URL in it, so we take that out. What is left still says
    // why the request failed, like a timeout or a refused connection.
    let mut resp = client
        .get(url.clone())
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|e| {
            anyhow::Error::new(e.without_url())
                .context(format!("failed to execute HTTP request to {shown}"))
        })?;
    if resp.status() != StatusCode::OK {
        return Err(anyhow!("error requesting {shown}: {}", resp.status()));
    }
    let Some(compressed) = read_body_up_to(&mut resp, MAX_FILE_BYTES)
        .await
        .map_err(|e| {
            anyhow::Error::new(e.without_url()).context(format!(
                "failed to read the attestation bundle from {shown}"
            ))
        })?
    else {
        return Err(anyhow!("the attestation bundle at {shown} is too big"));
    };

    // The block starts with the size of what is in it, so we can check that before we unpack it.
    let len = snap::raw::decompress_len(&compressed)
        .with_context(|| format!("the attestation bundle at {shown} is not snappy data"))?;
    if len > MAX_FILE_BYTES {
        return Err(anyhow!("the attestation bundle at {shown} is too big"));
    }
    let json = snap::raw::Decoder::new()
        .decompress_vec(&compressed)
        .with_context(|| format!("failed to unpack the attestation bundle from {shown}"))?;
    String::from_utf8(json)
        .with_context(|| format!("the attestation bundle at {shown} is not UTF-8"))
}

#[derive(Debug, Deserialize)]
struct StatementKind {
    #[serde(rename = "predicateType")]
    predicate_type: String,
}

// GitHub makes one of these for an immutable release, and signs it itself. It lists the digest of
// every asset in the release, and says which repo and tag the release is for.
async fn verify_release_attestation(
    roots: &mut TrustRoots,
    digest: &Sha256Hash,
    bundle: &Bundle,
    payload: &[u8],
    project_name: &str,
    tag: Option<&str>,
) -> Result<()> {
    // GitHub's own Sigstore instance has no transparency log, and its certificates carry no SCT, so
    // we can't ask for either. It proves when the signature was made with an RFC 3161 signed
    // timestamp instead. The crate still wants a verified time with the log check off, and the
    // trust root for this instance has no log keys, so a bundle with no signed timestamp fails.
    let policy = VerificationPolicy::any_identity()
        .require_identity(IdentityMatcher::Uri(RELEASE_SIGNER.to_string()))
        .skip_tlog_unsafe()
        .skip_sct();
    // This also checks that the digest is one of the subjects in the statement.
    roots
        .verify(SigstoreInstance::GitHub, digest, bundle, &policy)
        .await?;

    // The signature covers the payload, so now we can believe what it says.
    let statement: ReleaseStatement = serde_json::from_slice(payload)
        .context("failed to parse the statement in the release attestation")?;
    let predicate = statement.predicate;
    if !predicate.repository.eq_ignore_ascii_case(project_name) {
        // GitHub redirects the old name of a renamed repo to the new one, so this is what someone
        // who still uses the old name sees.
        return Err(anyhow!(
            "the release attestation is for the repo `{}`, not `{project_name}` - if the repo was \
             renamed, use its new name",
            predicate.repository,
        ));
    }
    let Some(tag) = tag else {
        return Err(anyhow!(
            "the release has no tag name to check the release attestation against"
        ));
    };
    if predicate.tag != tag {
        return Err(anyhow!(
            "the release attestation is for the tag `{}`, not `{tag}`",
            predicate.tag,
        ));
    }

    Ok(())
}

#[derive(Debug, Deserialize)]
struct ReleaseStatement {
    predicate: ReleasePredicate,
}

#[derive(Debug, Deserialize)]
struct ReleasePredicate {
    repository: String,
    tag: String,
}

// A GitHub Actions workflow makes one of these with `actions/attest`, or with the older
// `actions/attest-build-provenance`. It shows that the file was built by a workflow run for the
// repo.
//
// We check which repo the run was for, but not which workflow file signed. `gh attestation verify`
// also wants the workflow file to be in the same repo by default. Many projects sign from a
// reusable workflow in another repo, and that rule would fail their installs.
async fn verify_provenance_attestation(
    roots: &mut TrustRoots,
    digest: &Sha256Hash,
    bundle: &Bundle,
    project_name: &str,
    tag: Option<&str>,
) -> Result<Provenance> {
    // A public repo is signed by the public Sigstore instance, which records the signature in a
    // transparency log. A private repo is signed by GitHub's own instance, which has no log. Each
    // bundle is fully checked against the root of the instance we pick here, so a bundle that lies
    // about this does not verify.
    let from_github_instance = bundle.verification_material.tlog_entries.is_empty();
    let mut policy = VerificationPolicy::any_identity().require_issuer(ACTIONS_OIDC_ISSUER);
    let instance = if from_github_instance {
        policy = policy.skip_tlog_unsafe().skip_sct();
        SigstoreInstance::GitHub
    } else {
        SigstoreInstance::PublicGood
    };
    let result = roots.verify(instance, digest, bundle, &policy).await?;

    let ci_claims = result.certificate().map(|c| &c.ci_claims);
    let source_repo = ci_claims.and_then(|c| c.source_repository_uri.as_deref());
    let expect = format!("https://github.com/{project_name}");
    match source_repo {
        Some(repo) if repo.eq_ignore_ascii_case(&expect) => {}
        Some(repo) => {
            return Err(anyhow!(
                "the build provenance attestation is for a build of `{repo}`, not `{expect}` - if \
                 the repo was renamed, use its new name",
            ));
        }
        None => {
            return Err(anyhow!(
                "the build provenance attestation does not say which repo it was built from",
            ));
        }
    }

    // GitHub finds attestations by the digest of the file, so a file from an older release still
    // has its attestation when someone puts it into a newer release. A run for a branch names no
    // tag, so then there is nothing to compare.
    let signed_for = ci_claims
        .and_then(|c| c.source_repository_ref.as_deref())
        .and_then(tag_from_ref);
    match (signed_for, tag) {
        (Some(signed_for), Some(tag)) if signed_for != tag => {
            Ok(Provenance::ForAnotherTag(signed_for.to_string()))
        }
        _ => Ok(Provenance::Counts),
    }
}

// What a build provenance attestation that verifies, and that is for the right repo, tells us.
enum Provenance {
    Counts,
    // It was made in a CI run for another tag than the one of this release. That does not count as
    // a check. It is not a failure either, since a project can fill a release from a run for
    // another tag, and since someone who could put an old file into a release could also pick a
    // file that has no attestation at all.
    ForAnotherTag(String),
}

// Tracks the build provenance attestations. On top of what `KindCheck` does, this remembers one
// that was for another tag, so that we can say why a file that has an attestation got no check.
#[derive(Default)]
struct ProvenanceCheck {
    kind: KindCheck,
    for_another_tag: Option<String>,
}

impl ProvenanceCheck {
    fn record(&mut self, res: Result<Provenance>) {
        match res {
            Ok(Provenance::Counts) => self.kind.record(Ok(())),
            // This is neither a pass nor a failure, so it is not recorded as either one.
            Ok(Provenance::ForAnotherTag(signed_for)) => {
                debug!("an attestation was made in a CI run for the tag `{signed_for}`");
                self.for_another_tag = Some(signed_for);
            }
            Err(e) => self.kind.record(Err(e)),
        }
    }

    fn passed(&self) -> bool {
        self.kind.passed
    }

    fn finish(
        self,
        asset_name: &str,
        tag: Option<&str>,
        release_passed: bool,
    ) -> Result<bool, CheckError> {
        if self.kind.finish(PROVENANCE_ATTESTATION, asset_name)? {
            return Ok(true);
        }
        if let (Some(signed_for), Some(tag)) = (self.for_another_tag, tag) {
            let msg = format!(
                "The build provenance attestation for `{asset_name}` was made in a CI run for the \
                 tag `{signed_for}`, but this release has the tag `{tag}`, so it does not count \
                 as a check",
            );
            // A release attestation that passed names this tag, so we know that the file belongs
            // to this release. Then this only tells us how the project fills its releases, and a
            // warning on every install would be noise.
            if release_passed {
                debug!("{msg}");
            } else {
                warn!("{msg}");
            }
        }
        Ok(false)
    }
}

// Tracks the attestations of one kind. Any one of them that verifies is enough, since a workflow
// that runs more than once makes more than one.
#[derive(Default)]
struct KindCheck {
    found: bool,
    passed: bool,
    last_error: Option<anyhow::Error>,
}

impl KindCheck {
    fn record(&mut self, res: Result<()>) {
        self.found = true;
        match res {
            Ok(()) => self.passed = true,
            Err(e) => {
                debug!("an attestation did not verify: {e:#}");
                self.last_error = Some(e);
            }
        }
    }

    // Returns whether an attestation of this kind passed. When there were some and none passed,
    // that is an error, since a file that has attestations has to match one of them.
    fn finish(self, what: &str, asset_name: &str) -> Result<bool, CheckError> {
        if self.passed {
            return Ok(true);
        }
        match self.last_error {
            Some(e) => Err(CheckError::Failed(
                e.context(format!("the {what} for `{asset_name}` did not verify")),
            )),
            None => Ok(false),
        }
    }
}
