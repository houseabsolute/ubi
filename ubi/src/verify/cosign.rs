use super::{
    github::ACTIONS_OIDC_ISSUER,
    http::{read_body_up_to, MAX_FILE_BYTES, TIMEOUT},
    trust_root::TrustRoots,
    CheckError, FileDigest,
};
use crate::{
    forge::Forge,
    ubi::{Asset, CosignSigner, ReleaseInfo},
};
use anyhow::{anyhow, Context, Result};
use log::{debug, warn};
use reqwest::{
    header::{HeaderValue, ACCEPT},
    Client, StatusCode,
};
use sigstore_verify::{
    trust_root::SigstoreInstance,
    types::{bundle::VerificationMaterialContent, Bundle, Sha256Hash},
    VerificationPolicy, VerificationResult,
};
use std::path::Path;

// A bundle from `cosign sign-blob` is an asset of the release, next to the file it signs.
const BUNDLE_SUFFIX: &str = ".sigstore.json";

// The issuer of the OIDC tokens that gitlab.com gives to its CI jobs.
const GITLAB_OIDC_ISSUER: &str = "https://gitlab.com";

// A release has one checksum file, or a few at most. The cap bounds how many files a release with
// lots of them can make us fetch.
const MAX_CHECKSUM_FILES: usize = 5;

pub(crate) const COSIGN_SIGNATURE: &str = "cosign signature";
pub(crate) const SIGNED_CHECKSUMS: &str = "signed checksum file";

// What we need to fetch another file of the release.
pub(crate) struct ReleaseFiles<'a> {
    pub(crate) forge: &'a Forge,
    pub(crate) client: &'a Client,
    pub(crate) send_token_to_asset_links: bool,
}

// Who we expect to have signed a project's releases.
//
// `cosign` has no default for this, and for a good reason. A bundle shows that someone signed the
// file, and anyone can get a certificate from Sigstore, so a bundle only means something when we
// know who that someone should be.
pub(crate) enum Expected<'a> {
    // The caller told us.
    Given(&'a CosignSigner),
    // For a project on github.com, a release that a workflow in the project's own repo signed is
    // as good as a build provenance attestation, so we look for that.
    GitHubActions { repo_url: String },
    // The same for a CI job of a project on gitlab.com.
    GitLabCi { identity_prefix: String },
    // We have no idea who signs for a project on a forge that someone hosts themselves.
    Unknown,
}

// Checks a downloaded asset against the cosign bundles in its release, and returns the kind of
// check that passed, if any.
//
// There are two places a signature for an asset can be. One is a bundle for the asset itself. The
// other is a bundle for a checksum file that lists the asset, which is how goreleaser signs a
// release.
//
// The rules are:
//
// * A bundle that does not verify is a failure, and so is a signed checksum file that lists the
//   asset with another digest.
// * A bundle that verifies but is from a signer we can't confirm is only a warning, unless the
//   caller told us who signs. Someone who could swap an asset could also delete its bundle, so
//   failing here would protect no one, and it would break the install of any project that signs
//   in a way we did not guess.
// * When the caller told us who signs, they expect a signature. Then anything short of a bundle
//   from that signer that covers the asset is a failure.
// * A bundle that is no use to us, or that we can't get, must not hide another one that is fine.
//   So we look at all of them before we say that there was nothing to check.
// * A signature that was made in a CI run for a tag only counts for the release with that tag.
//   Without this, someone who can change a release could put back the signed files of an older
//   release, and they would pass.
pub(crate) async fn check(
    files: &ReleaseFiles<'_>,
    roots: &mut TrustRoots,
    expected: &Expected<'_>,
    release: &ReleaseInfo,
    asset_name: &str,
    digest: &mut FileDigest<'_>,
) -> Result<Vec<&'static str>, CheckError> {
    let candidates = candidates(&release.assets, asset_name);
    if candidates.is_empty() {
        if expected.is_given() {
            return Err(CheckError::Failed(anyhow!(
                "you set a cosign identity, but the release has no cosign bundle for \
                 `{asset_name}`",
            )));
        }
        return Ok(vec![]);
    }
    debug!(
        "found {} cosign bundle(s) that may cover `{asset_name}`",
        candidates.len(),
    );

    let sha256_hex = digest.hex().map_err(CheckError::Failed)?.to_string();
    let download = Downloaded {
        path: digest.path(),
        sha256_hex: &sha256_hex,
    };
    // The tag that the forge gives for a release is not signed, so when the caller asked for a
    // tag, that is the one we go by.
    let release_tag = files.forge.requested_tag().or(release.tag.as_deref());
    let mut unusable: Vec<(&Candidate<'_>, Unusable)> = vec![];
    let mut lookup_error = None;
    for candidate in &candidates {
        let res = check_one(
            files,
            roots,
            expected,
            candidate,
            asset_name,
            &download,
            release_tag,
        )
        .await;
        match res {
            // One signature from the right signer is enough, and stopping here saves the requests
            // for the others.
            Ok(Outcome::Passed(what)) => {
                for (other, why) in &unusable {
                    debug!("{}", why.as_warning(other, asset_name));
                }
                if let Some(e) = &lookup_error {
                    debug!("could not get another cosign bundle in the release: {e:#}");
                }
                return Ok(vec![what]);
            }
            Ok(Outcome::Unusable(why)) => unusable.push((candidate, why)),
            Err(CheckError::Lookup(e)) => {
                lookup_error.get_or_insert(e);
            }
            Err(e @ CheckError::Failed(_)) => return Err(e),
        }
    }

    if expected.is_given() {
        if let Some(e) = lookup_error {
            return Err(CheckError::Lookup(e));
        }
        let reasons = unusable
            .iter()
            .map(|(candidate, why)| why.as_reason(candidate, asset_name))
            .collect::<Vec<_>>();
        return Err(CheckError::Failed(anyhow!(
            "you set a cosign identity, but none of the cosign bundles in the release covers \
             `{asset_name}`: {}",
            reasons.join("; "),
        )));
    }

    // A project signs all the files of a release as the same signer, so we only warn about a
    // signer we can't confirm once.
    let mut warned_about: Vec<&Signer> = vec![];
    for (candidate, why) in &unusable {
        match why {
            Unusable::OtherSigner(signer) if warned_about.contains(&signer) => {
                debug!("`{}` is from the same signer", candidate.bundle.name);
            }
            Unusable::OtherSigner(signer) => {
                warned_about.push(signer);
                warn!("{}", why.as_warning(candidate, asset_name));
            }
            Unusable::NotABundle
            | Unusable::KeySigned
            | Unusable::OtherTag { .. }
            | Unusable::OtherHash
            | Unusable::NotListed => warn!("{}", why.as_warning(candidate, asset_name)),
        }
    }
    match lookup_error {
        Some(e) => Err(CheckError::Lookup(e)),
        None => Ok(vec![]),
    }
}

// The file we are about to install from.
struct Downloaded<'a> {
    path: &'a Path,
    sha256_hex: &'a str,
}

enum Outcome {
    Passed(&'static str),
    Unusable(Unusable),
}

// Why a file with the name of a bundle gave us nothing to check the asset against. None of these
// means that a signature is wrong.
enum Unusable {
    // The file is not a bundle in the format we can read. Older versions of cosign wrote another
    // format, and some projects give those files this name too.
    NotABundle,
    // A bundle like this only says which key signed, and we would need to get that key from
    // somewhere we trust to check it.
    KeySigned,
    // The bundle verifies, but not as the signer we expect.
    OtherSigner(Signer),
    // The bundle verifies and the signer is right, but it was signed in a CI run for another tag.
    // This is what the signed files of an older release look like when someone puts them into a
    // newer one. It does not count as a check. It is not a failure either, for the same reason that
    // an unknown signer is not one. Someone who could do this could also delete the bundle.
    OtherTag { signed_for: String, release: String },
    // The signed checksum file only lists the asset with a hash that is not SHA-256.
    OtherHash,
    // The signed checksum file has no line for the asset.
    NotListed,
}

impl Unusable {
    // What to tell a caller who did not say who signs. For them this is not an error.
    fn as_warning(&self, candidate: &Candidate<'_>, asset_name: &str) -> String {
        let bundle_name = &candidate.bundle.name;
        let signed_name = &candidate.signed.name;
        match self {
            Unusable::NotABundle => format!(
                "`{bundle_name}` is not a Sigstore bundle that ubi can read, so it was not checked",
            ),
            Unusable::KeySigned => format!(
                "`{bundle_name}` is signed with a key, and ubi has no way to know which key is \
                 the right one, so it was not checked",
            ),
            Unusable::OtherSigner(signer) => format!(
                "`{bundle_name}` is signed by `{}` (issuer `{}`). ubi does not know whether that \
                 is the right signer for this project, so this does not count as a check. To \
                 check the signer, set cosign_identity (--cosign-identity) and cosign_issuer \
                 (--cosign-issuer).",
                signer.identity, signer.issuer,
            ),
            Unusable::OtherTag {
                signed_for,
                release,
            } => format!(
                "`{bundle_name}` was signed in a CI run for the tag `{signed_for}`, but this \
                 release has the tag `{release}`, so this does not count as a check",
            ),
            Unusable::OtherHash => format!(
                "The signed checksum file `{signed_name}` lists `{asset_name}` with a hash that \
                 is not SHA-256, so there was nothing to check that file against",
            ),
            Unusable::NotListed => format!(
                "The signed checksum file `{signed_name}` does not list `{asset_name}`, so there \
                 was nothing to check that file against",
            ),
        }
    }

    // What to tell a caller who did say who signs. For them this is part of an error.
    fn as_reason(&self, candidate: &Candidate<'_>, asset_name: &str) -> String {
        let bundle_name = &candidate.bundle.name;
        let signed_name = &candidate.signed.name;
        match self {
            Unusable::NotABundle => {
                format!("`{bundle_name}` is not a Sigstore bundle that ubi can read")
            }
            Unusable::KeySigned => format!(
                "`{bundle_name}` is signed with a key, not with a certificate for the cosign \
                 identity you set",
            ),
            Unusable::OtherSigner(signer) => format!(
                "`{bundle_name}` is signed by `{}` (issuer `{}`), which is not the cosign identity \
                 and issuer you set",
                signer.identity, signer.issuer,
            ),
            Unusable::OtherTag {
                signed_for,
                release,
            } => format!(
                "`{bundle_name}` was signed in a CI run for the tag `{signed_for}`, but this \
                 release has the tag `{release}`",
            ),
            Unusable::OtherHash => {
                format!("`{signed_name}` lists `{asset_name}` with a hash that is not SHA-256")
            }
            Unusable::NotListed => format!("`{signed_name}` does not list `{asset_name}`"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Asset,
    Checksums,
}

struct Candidate<'a> {
    kind: Kind,
    // The asset itself, or a checksum file.
    signed: &'a Asset,
    bundle: &'a Asset,
}

// The bundle for the asset itself comes first, since it takes one request and the checksum file
// takes two.
fn candidates<'a>(assets: &'a [Asset], asset_name: &str) -> Vec<Candidate<'a>> {
    let bundle_for = |name: &str| {
        let bundle_name = format!("{name}{BUNDLE_SUFFIX}");
        assets.iter().find(|a| a.name == bundle_name)
    };

    let mut candidates = vec![];
    if let (Some(signed), Some(bundle)) = (
        assets.iter().find(|a| a.name == asset_name),
        bundle_for(asset_name),
    ) {
        candidates.push(Candidate {
            kind: Kind::Asset,
            signed,
            bundle,
        });
    }

    let checksum_files = assets
        .iter()
        .filter(|a| is_checksum_file_name(&a.name))
        // A checksum file with no bundle is not signed, so it proves nothing.
        .filter_map(|signed| bundle_for(&signed.name).map(|bundle| (signed, bundle)))
        .collect::<Vec<_>>();
    if checksum_files.len() > MAX_CHECKSUM_FILES {
        debug!(
            "the release has {} signed checksum files, and we only look at the first \
             {MAX_CHECKSUM_FILES}",
            checksum_files.len(),
        );
    }
    for (signed, bundle) in checksum_files.into_iter().take(MAX_CHECKSUM_FILES) {
        candidates.push(Candidate {
            kind: Kind::Checksums,
            signed,
            bundle,
        });
    }
    candidates
}

// These are the names that goreleaser and `sha256sum` users give a checksum file. A name that
// matches by accident does no harm, since the file only counts when it has a bundle that verifies
// and it lists the asset.
fn is_checksum_file_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.ends_with("checksums.txt") || name == "sha256sums" || name == "sha256sums.txt"
}

async fn check_one(
    files: &ReleaseFiles<'_>,
    roots: &mut TrustRoots,
    expected: &Expected<'_>,
    candidate: &Candidate<'_>,
    asset_name: &str,
    download: &Downloaded<'_>,
    release_tag: Option<&str>,
) -> Result<Outcome, CheckError> {
    let bundle_name = &candidate.bundle.name;
    let bundle = match fetch_bundle(files, candidate.bundle).await? {
        Ok(bundle) => bundle,
        Err(why) => return Ok(Outcome::Unusable(why)),
    };
    let checksums = match candidate.kind {
        Kind::Asset => None,
        Kind::Checksums => Some(
            files
                .fetch(candidate.signed)
                .await
                .map_err(CheckError::Lookup)?,
        ),
    };

    // This checks the signature, the certificate, and the transparency log entry, but not who the
    // signer is. We do that ourselves below, since the crate can only match an identity exactly.
    let policy = VerificationPolicy::any_identity();
    let verified = if let Some(checksums) = &checksums {
        roots
            .verify(
                SigstoreInstance::PublicGood,
                checksums.as_slice(),
                &bundle,
                &policy,
            )
            .await
    } else {
        verify_asset(roots, download, &bundle, &policy).await
    };
    let result = verified
        .with_context(|| {
            format!(
                "the cosign bundle `{bundle_name}` did not verify for `{}`",
                candidate.signed.name,
            )
        })
        .map_err(CheckError::Failed)?;

    let signer = Signer::new(&result)
        .with_context(|| format!("could not tell who signed the cosign bundle `{bundle_name}`"))
        .map_err(CheckError::Failed)?;
    if !expected.matches(&signer) {
        return Ok(Outcome::Unusable(Unusable::OtherSigner(signer)));
    }
    debug!(
        "`{bundle_name}` is signed by `{}` (issuer `{}`)",
        signer.identity, signer.issuer,
    );
    // This comes before the tag is compared. A checksum file from the right signer that lists the
    // asset with another digest stops the install, whichever tag it was signed for.
    let outcome = match checksums {
        Some(checksums) => check_listing(
            &candidate.signed.name,
            &checksums,
            asset_name,
            download.sha256_hex,
        )?,
        None => Outcome::Passed(COSIGN_SIGNATURE),
    };

    // A signature from a person, or from a CI run for a branch, names no tag. Then there is
    // nothing to compare, and the signature counts for any release.
    if let (Outcome::Passed(_), Some(signed_for), Some(release)) =
        (&outcome, signer.tag(), release_tag)
    {
        if signed_for != release {
            return Ok(Outcome::Unusable(Unusable::OtherTag {
                signed_for: signed_for.to_string(),
                release: release.to_string(),
            }));
        }
    }
    Ok(outcome)
}

// An asset can be very big, so we give the crate the SHA-256 that we already have, and not the
// file. That is all it needs for the kinds of key that nearly everyone signs with. For the others
// it needs the file itself, and then we read all of it. If we skipped those bundles, a project that
// signs with one of those keys would get no check at all.
async fn verify_asset(
    roots: &mut TrustRoots,
    download: &Downloaded<'_>,
    bundle: &Bundle,
    policy: &VerificationPolicy,
) -> Result<VerificationResult> {
    let sha256_hex = download.sha256_hex;
    let digest = Sha256Hash::from_hex(sha256_hex)
        .with_context(|| format!("`{sha256_hex}` is not a SHA-256 digest in hex"))?;
    match roots
        .verify(SigstoreInstance::PublicGood, &digest, bundle, policy)
        .await
    {
        Err(e) if needs_the_whole_file(&e) => {
            let path = download.path;
            debug!(
                "the bundle can't be checked against a SHA-256 ({e:#}), so we are reading all of \
                 {}",
                path.display(),
            );
            let bytes = std::fs::read(path).with_context(|| {
                format!("failed to read {} to check its signature", path.display())
            })?;
            roots
                .verify(
                    SigstoreInstance::PublicGood,
                    bytes.as_slice(),
                    bundle,
                    policy,
                )
                .await
        }
        res => res,
    }
}

// The crate says this when it was given a digest and needs another kind of digest, or the file
// itself, to check the signature.
fn needs_the_whole_file(err: &anyhow::Error) -> bool {
    matches!(
        err.downcast_ref::<sigstore_verify::Error>(),
        Some(sigstore_verify::Error::UnsupportedArtifact(_))
    )
}

// The inner error is for a file that we got but can't use as a bundle.
async fn fetch_bundle(
    files: &ReleaseFiles<'_>,
    asset: &Asset,
) -> Result<Result<Bundle, Unusable>, CheckError> {
    let bundle_json = files.fetch(asset).await.map_err(CheckError::Lookup)?;
    let parsed = std::str::from_utf8(&bundle_json)
        .map_err(anyhow::Error::new)
        .and_then(|json| Bundle::from_json(json).map_err(anyhow::Error::new));
    let bundle = match parsed {
        Ok(bundle) => bundle,
        Err(e) => {
            // The parser's error quotes parts of the file, and whoever made the file chose those.
            // The install goes on after this, so we keep that text out of the warning, and take
            // any control characters out of it here. Otherwise the file could write lines to the
            // terminal that look like they are from ubi.
            debug!(
                "`{}` did not parse as a Sigstore bundle: {}",
                asset.name,
                format!("{e:#}").escape_debug(),
            );
            return Ok(Err(Unusable::NotABundle));
        }
    };

    if matches!(
        bundle.verification_material.content,
        VerificationMaterialContent::PublicKey(_)
    ) {
        return Ok(Err(Unusable::KeySigned));
    }
    Ok(Ok(bundle))
}

// The checksum file's signature is good and from the right signer, so what it says about the asset
// can be believed.
fn check_listing(
    checksums_name: &str,
    checksums: &[u8],
    asset_name: &str,
    sha256_hex: &str,
) -> Result<Outcome, CheckError> {
    match find_checksum(&String::from_utf8_lossy(checksums), asset_name, sha256_hex) {
        Listed::Match => Ok(Outcome::Passed(SIGNED_CHECKSUMS)),
        // We can't tell which kind of hash a line has, only how long it is. A file of SHA-256
        // hashes is by far the most common kind with this length.
        Listed::Mismatch(listed) => Err(CheckError::Failed(anyhow!(
            "the signed checksum file `{checksums_name}` lists `{asset_name}` with the hash \
             {listed}, but the SHA-256 of the download is {sha256_hex}",
        ))),
        Listed::OtherHash => Ok(Outcome::Unusable(Unusable::OtherHash)),
        Listed::No => Ok(Outcome::Unusable(Unusable::NotListed)),
    }
}

impl<'a> Expected<'a> {
    pub(crate) fn for_forge(forge: &Forge, given: Option<&'a CosignSigner>) -> Self {
        if let Some(signer) = given {
            return Expected::Given(signer);
        }
        if forge.is_github_dot_com() {
            return Expected::GitHubActions {
                repo_url: format!("https://github.com/{}", forge.project_name()),
            };
        }
        if forge.is_gitlab_dot_com() {
            // The identity of a GitLab CI job is the URL of its CI config file, which starts with
            // the project's URL and `//`. The `//` keeps `owner/project` from matching a job of
            // `owner/project-fork`.
            return Expected::GitLabCi {
                identity_prefix: format!("https://gitlab.com/{}//", forge.project_name()),
            };
        }
        Expected::Unknown
    }

    pub(crate) fn is_given(&self) -> bool {
        matches!(self, Expected::Given(_))
    }

    fn matches(&self, signer: &Signer) -> bool {
        match self {
            Expected::Given(given) => {
                given.issuer == signer.issuer && given.identity.is_match(&signer.identity)
            }
            // GitHub and GitLab both treat the names in a project path as case-insensitive, and
            // the certificate has the name as the forge spells it, which may not be how the user
            // typed it.
            Expected::GitHubActions { repo_url } => {
                signer.issuer == ACTIONS_OIDC_ISSUER
                    && signer
                        .source_repo
                        .as_deref()
                        .is_some_and(|repo| repo.eq_ignore_ascii_case(repo_url))
            }
            Expected::GitLabCi { identity_prefix } => {
                signer.issuer == GITLAB_OIDC_ISSUER
                    && signer
                        .identity
                        .get(..identity_prefix.len())
                        .is_some_and(|start| start.eq_ignore_ascii_case(identity_prefix))
            }
            Expected::Unknown => false,
        }
    }
}

impl ReleaseFiles<'_> {
    // The file is a release asset, like the one we install from, so the forge token goes to it by
    // the same rules.
    async fn fetch(&self, asset: &Asset) -> Result<Vec<u8>> {
        debug!("Getting `{}` from {}", asset.name, asset.url);

        let mut req_builder = self.client.get(asset.url.clone()).timeout(TIMEOUT).header(
            ACCEPT,
            HeaderValue::from_str("application/octet-stream")
                .context("failed to create header value for Accept header")?,
        );
        req_builder = if self.send_token_to_asset_links {
            self.forge.maybe_add_token_header(req_builder)?
        } else {
            self.forge
                .maybe_add_token_header_for_download(&asset.url, req_builder)?
        };

        // A forge sends a download on to a URL with an access token in its query, and reqwest puts
        // the URL it failed on in its errors. So we take the URL out, and say which one we asked
        // for ourselves.
        let mut resp = req_builder
            .send()
            .await
            .map_err(|e| anyhow::Error::new(e.without_url()))
            .with_context(|| format!("failed to execute HTTP request to {}", asset.url))?;
        if resp.status() != StatusCode::OK {
            return Err(anyhow!("error requesting {}: {}", asset.url, resp.status()));
        }
        read_body_up_to(&mut resp, MAX_FILE_BYTES)
            .await
            .map_err(|e| anyhow::Error::new(e.without_url()))
            .with_context(|| format!("failed to read `{}` from {}", asset.name, asset.url))?
            .ok_or_else(|| anyhow!("`{}` at {} is too big", asset.name, asset.url))
    }
}

// The parts of a signing certificate that say who signed.
#[derive(Debug, PartialEq, Eq)]
struct Signer {
    identity: String,
    issuer: String,
    // Sigstore puts these in a certificate it makes for a CI job. The ref is the branch or tag
    // that the job ran for, like `refs/tags/v1.2.3`.
    source_repo: Option<String>,
    source_ref: Option<String>,
}

impl Signer {
    fn new(result: &VerificationResult) -> Result<Self> {
        Ok(Signer {
            identity: result
                .identity()
                .ok_or_else(|| anyhow!("the signing certificate has no identity"))?
                .as_str()
                .to_string(),
            issuer: result
                .issuer()
                .ok_or_else(|| anyhow!("the signing certificate has no issuer"))?
                .to_string(),
            source_repo: result
                .certificate()
                .and_then(|c| c.ci_claims.source_repository_uri.clone()),
            source_ref: result
                .certificate()
                .and_then(|c| c.ci_claims.source_repository_ref.clone()),
        })
    }

    // The tag that the CI job ran for, if it ran for a tag.
    fn tag(&self) -> Option<&str> {
        self.source_ref
            .as_deref()
            .and_then(|r| r.strip_prefix("refs/tags/"))
            .filter(|tag| !tag.is_empty())
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Listed {
    // The file has a line for the asset with the SHA-256 of the download.
    Match,
    // It only has lines for the asset with another SHA-256. This holds the first of them.
    Mismatch(String),
    // It only has lines for the asset with a hash of another length, like SHA-512.
    OtherHash,
    No,
}

// Finds the asset in a checksum file in the format that `sha256sum` writes, which is a hash in hex,
// then spaces, then the file name. When the asset is listed more than once, the download only has
// to match one of the lines.
fn find_checksum(checksums: &str, asset_name: &str, sha256_hex: &str) -> Listed {
    let mut listed = Listed::No;
    // Some Windows tools put a byte order mark at the start of a file, which would make the first
    // hash look like it is not one.
    for line in checksums.trim_start_matches('\u{feff}').lines() {
        let Some((hash, name)) = line.trim().split_once(char::is_whitespace) else {
            continue;
        };
        // `sha256sum` puts a `*` before the name of a file it read in binary mode. Some tools
        // write a path, and the asset is the file at the end of it.
        let name = name.trim_start().trim_start_matches('*');
        let name = name.rsplit('/').next().unwrap_or(name);
        if name != asset_name || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }

        if hash.len() != 64 {
            if listed == Listed::No {
                listed = Listed::OtherHash;
            }
        } else if hash.eq_ignore_ascii_case(sha256_hex) {
            return Listed::Match;
        } else if !matches!(listed, Listed::Mismatch(_)) {
            listed = Listed::Mismatch(hash.to_ascii_lowercase());
        }
    }
    listed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{forge::ForgeType, ubi::VerifyMode};
    use mockito::{Matcher, Mock, Server, ServerGuard};
    use rstest::rstest;
    use sigstore_verify::trust_root::TrustedRoot;
    use std::path::PathBuf;
    use tempfile::NamedTempFile;
    use url::Url;

    const TOKEN: &str = "not-a-real-token";

    // The v2.20.7 release of goreleaser has one checksum file for all of its assets, with a bundle
    // for that file. A workflow in the project's own repo signed it.
    const GORELEASER_CHECKSUMS: &[u8] =
        include_bytes!("../../test-data/attestations/goreleaser-v2.20.7-checksums.txt");
    const GORELEASER_CHECKSUMS_BUNDLE: &str =
        include_str!("../../test-data/attestations/goreleaser-v2.20.7-checksums.txt.sigstore.json");
    const GORELEASER_REPO_URL: &str = "https://github.com/goreleaser/goreleaser";
    const GORELEASER_ISSUER: &str = "https://token.actions.githubusercontent.com";
    const GORELEASER_IDENTITY: &str =
        "https://github.com/goreleaser/goreleaser/.github/workflows/release.yml@refs/tags/v2.20.7";
    const GORELEASER_TAG: &str = "v2.20.7";
    const GORELEASER_ASSET: &str = "goreleaser_Linux_x86_64.tar.gz";
    const GORELEASER_ASSET_SHA256: &str =
        "64e922d54505a8ac65e01b8d494833092c28310c49f4601a41a9d5bc7cda8553";

    // The v3.1.7 release of cosign has a bundle for each binary. A Google service account signed
    // them, so on their own they say nothing about the repo they are for.
    const COSIGN_BUNDLE: &str =
        include_str!("../../test-data/attestations/cosign-v3.1.7-linux-amd64.sigstore.json");
    const COSIGN_IDENTITY: &str = r"keyless@projectsigstore\.iam\.gserviceaccount\.com";
    const COSIGN_ISSUER: &str = "https://accounts.google.com";
    const COSIGN_ASSET: &str = "cosign-linux-amd64";
    const COSIGN_ASSET_SHA256: &str =
        "51c91de4d1a42872db0067b48518175e8cb08f6c1d53c21bdc8cb1c552f53afe";

    // The same release has a second bundle for each binary, signed with a key and not with a
    // certificate.
    const COSIGN_KEY_BUNDLE: &str =
        include_str!("../../test-data/attestations/cosign-v3.1.7-linux-amd64-kms.sigstore.json");

    // It also has a checksum file for all of its assets, signed by the same service account.
    const COSIGN_CHECKSUMS: &[u8] =
        include_bytes!("../../test-data/attestations/cosign-v3.1.7-checksums.txt");
    const COSIGN_CHECKSUMS_BUNDLE: &str =
        include_str!("../../test-data/attestations/cosign-v3.1.7-checksums.txt.sigstore.json");

    // The build provenance attestation for an asset of the v2.108.0 release of the GitHub CLI.
    // This is not a signature over the file. It is a signed statement that names the file.
    const GH_PROVENANCE_BUNDLE: &str =
        include_str!("../../test-data/attestations/gh-v2.108.0-provenance.sigstore.json");
    const GH_ASSET: &str = "gh_2.108.0_linux_amd64.tar.gz";
    const GH_ASSET_SHA256: &str =
        "09e70fd99387e52be0194131aafbac111d3404970ccc0a936f77654bba5f691e";

    #[test_log::test(tokio::test)]
    async fn signed_checksum_file_from_the_projects_own_workflow_passes() -> Result<()> {
        let mut release = TestRelease::new().await;
        release.tag = Some(GORELEASER_TAG.to_string());
        release.add_unfetched(GORELEASER_ASSET);
        let checksums = release.add("checksums.txt", GORELEASER_CHECKSUMS, 1).await;
        let bundle = release
            .add(
                "checksums.txt.sigstore.json",
                GORELEASER_CHECKSUMS_BUNDLE.as_bytes(),
                1,
            )
            .await;

        let passed = release
            .check(
                VerifyMode::WhenPresent,
                &github_actions(GORELEASER_REPO_URL),
                GORELEASER_ASSET,
                GORELEASER_ASSET_SHA256,
            )
            .await?;
        assert_eq!(passed, [SIGNED_CHECKSUMS]);

        checksums.assert_async().await;
        bundle.assert_async().await;
        Ok(())
    }

    // GitHub treats owner and repo names as case-insensitive, and the certificate has the name as
    // GitHub spells it, which may not be how the user typed it.
    #[test_log::test(tokio::test)]
    async fn signed_checksum_file_passes_for_a_project_name_in_another_case() -> Result<()> {
        let release = goreleaser_release(GORELEASER_CHECKSUMS).await;
        let passed = release
            .check(
                VerifyMode::WhenPresent,
                &github_actions("https://github.com/GoReleaser/GORELEASER"),
                GORELEASER_ASSET,
                GORELEASER_ASSET_SHA256,
            )
            .await?;
        assert_eq!(passed, [SIGNED_CHECKSUMS]);
        Ok(())
    }

    #[test_log::test(tokio::test)]
    async fn signed_checksum_file_with_another_digest_for_the_asset_fails() -> Result<()> {
        let release = goreleaser_release(GORELEASER_CHECKSUMS).await;
        let other_sha256 = GORELEASER_ASSET_SHA256.replacen('6', "0", 1);
        let err = release
            .check(
                VerifyMode::WhenPresent,
                &github_actions(GORELEASER_REPO_URL),
                GORELEASER_ASSET,
                &other_sha256,
            )
            .await
            .unwrap_err();
        assert_contains(
            &err,
            &format!(
                "the signed checksum file `checksums.txt` lists `{GORELEASER_ASSET}` with the hash \
                 {GORELEASER_ASSET_SHA256}, but the SHA-256 of the download is {other_sha256}",
            ),
        );
        Ok(())
    }

    // Someone who can swap an asset can also change the line for it in the checksum file. The
    // signature is what stops that.
    #[test_log::test(tokio::test)]
    async fn changed_checksum_file_fails() -> Result<()> {
        let other_sha256 = GORELEASER_ASSET_SHA256.replacen('6', "0", 1);
        let changed = String::from_utf8(GORELEASER_CHECKSUMS.to_vec())?
            .replace(GORELEASER_ASSET_SHA256, &other_sha256);
        let release = goreleaser_release(changed.as_bytes()).await;

        let err = release
            .check(
                VerifyMode::WhenPresent,
                &github_actions(GORELEASER_REPO_URL),
                GORELEASER_ASSET,
                &other_sha256,
            )
            .await
            .unwrap_err();
        assert_contains(
            &err,
            "the cosign bundle `checksums.txt.sigstore.json` did not verify for `checksums.txt`",
        );
        Ok(())
    }

    // The bundle was signed in a CI run for the tag v2.20.7. Someone who can change a release could
    // put the signed files of an older release into a newer one, and this is what that looks like.
    // It must not count as a check, so that a caller who expects a signature gets an error.
    #[rstest]
    #[case::same_tag(Some("v2.20.7"), None, false, Some(true))]
    #[case::another_tag(Some("v2.20.8"), None, false, Some(false))]
    #[case::another_tag_with_a_given_signer(Some("v2.20.8"), None, true, None)]
    // The tag that the forge gives for a release is not signed, so the tag that the caller asked
    // for wins.
    #[case::asked_for_the_same_tag(Some("v2.20.8"), Some("v2.20.7"), false, Some(true))]
    #[case::asked_for_another_tag(Some("v2.20.7"), Some("v2.20.8"), false, Some(false))]
    #[case::asked_for_another_tag_with_a_given_signer(Some("v2.20.7"), Some("v2.20.8"), true, None)]
    // With no tag to compare with, the signer is all we can check.
    #[case::no_tag_known(None, None, false, Some(true))]
    #[test_log::test(tokio::test)]
    async fn signature_from_a_ci_run_for_a_tag(
        #[case] release_tag: Option<&str>,
        #[case] requested_tag: Option<&str>,
        #[case] given: bool,
        #[case] expect_pass: Option<bool>,
    ) -> Result<()> {
        let mut release = goreleaser_release(GORELEASER_CHECKSUMS).await;
        release.tag = release_tag.map(String::from);
        release.requested_tag = requested_tag.map(String::from);

        let signer = CosignSigner::new(
            r"https://github\.com/goreleaser/goreleaser/.+",
            GORELEASER_ISSUER,
        )?;
        let expected = if given {
            Expected::Given(&signer)
        } else {
            github_actions(GORELEASER_REPO_URL)
        };
        let res = release
            .check(
                VerifyMode::WhenPresent,
                &expected,
                GORELEASER_ASSET,
                GORELEASER_ASSET_SHA256,
            )
            .await;
        match expect_pass {
            Some(true) => assert_eq!(res?, [SIGNED_CHECKSUMS]),
            Some(false) => assert_eq!(res?, [] as [&str; 0]),
            None => assert_contains(
                &res.unwrap_err(),
                "`checksums.txt.sigstore.json` was signed in a CI run for the tag `v2.20.7`, but \
                 this release has the tag `v2.20.8`",
            ),
        }
        Ok(())
    }

    // A checksum file from the right signer that lists the asset with another digest stops the
    // install, even when it was signed for another tag. The tag only decides whether a match
    // counts.
    #[test_log::test(tokio::test)]
    async fn checksum_file_for_another_tag_with_another_digest_fails() -> Result<()> {
        let mut release = goreleaser_release(GORELEASER_CHECKSUMS).await;
        release.tag = Some("v2.20.8".to_string());

        let err = release
            .check(
                VerifyMode::WhenPresent,
                &github_actions(GORELEASER_REPO_URL),
                GORELEASER_ASSET,
                &GORELEASER_ASSET_SHA256.replacen('6', "0", 1),
            )
            .await
            .unwrap_err();
        assert_contains(
            &err,
            "the signed checksum file `checksums.txt` lists `goreleaser_Linux_x86_64.tar.gz` with \
             the hash",
        );
        Ok(())
    }

    // What a checksum file says only counts when we know that the right signer signed it. From
    // any other signer, a line with another digest is as meaningless as a line that matches.
    #[test_log::test(tokio::test)]
    async fn checksum_file_from_an_unconfirmed_signer_with_another_digest_only_warns() -> Result<()>
    {
        let release = goreleaser_release(GORELEASER_CHECKSUMS).await;
        let passed = release
            .check(
                VerifyMode::WhenPresent,
                &github_actions("https://github.com/someone/else"),
                GORELEASER_ASSET,
                &GORELEASER_ASSET_SHA256.replacen('6', "0", 1),
            )
            .await?;
        assert_eq!(passed, [] as [&str; 0]);
        Ok(())
    }

    // A release can have a bundle for the asset and a signed checksum file. When the first one
    // can't be downloaded, the second one still gets its say, for a pass and for a failure.
    #[rstest]
    #[case::checksum_file_passes(GORELEASER_ASSET_SHA256, None)]
    #[case::checksum_file_fails(
        "04e922d54505a8ac65e01b8d494833092c28310c49f4601a41a9d5bc7cda8553",
        Some("but the SHA-256 of the download is 04e922d5")
    )]
    #[test_log::test(tokio::test)]
    async fn bundle_that_cannot_be_downloaded_does_not_hide_a_signed_checksum_file(
        #[case] sha256_hex: &str,
        #[case] expect_err: Option<&str>,
    ) -> Result<()> {
        let mut release = goreleaser_release(GORELEASER_CHECKSUMS).await;
        // There is no mock for this one, so the server answers with an error.
        release.add_unfetched("goreleaser_Linux_x86_64.tar.gz.sigstore.json");

        let res = release
            .check(
                VerifyMode::Require,
                &github_actions(GORELEASER_REPO_URL),
                GORELEASER_ASSET,
                sha256_hex,
            )
            .await;
        match expect_err {
            None => assert_eq!(res?, [SIGNED_CHECKSUMS]),
            Some(expect) => assert_contains(&res.unwrap_err(), expect),
        }
        Ok(())
    }

    // A caller who tells us who signs wants one bundle from that signer. A release can have other
    // bundles too, and those must not get in the way.
    #[rstest]
    #[case::after_a_bundle_signed_with_a_key(true)]
    #[case::after_a_checksum_file_from_another_signer(false)]
    #[test_log::test(tokio::test)]
    async fn bundle_from_the_given_signer_passes(#[case] key_bundle_first: bool) -> Result<()> {
        let mut release = TestRelease::new().await;
        release.add_unfetched(COSIGN_ASSET);
        if key_bundle_first {
            release
                .add(
                    "cosign-linux-amd64.sigstore.json",
                    COSIGN_KEY_BUNDLE.as_bytes(),
                    1,
                )
                .await;
        } else {
            release.add("checksums.txt", GORELEASER_CHECKSUMS, 1).await;
            release
                .add(
                    "checksums.txt.sigstore.json",
                    GORELEASER_CHECKSUMS_BUNDLE.as_bytes(),
                    1,
                )
                .await;
        }
        release
            .add("cosign_checksums.txt", COSIGN_CHECKSUMS, 1)
            .await;
        release
            .add(
                "cosign_checksums.txt.sigstore.json",
                COSIGN_CHECKSUMS_BUNDLE.as_bytes(),
                1,
            )
            .await;

        let signer = CosignSigner::new(COSIGN_IDENTITY, COSIGN_ISSUER)?;
        let passed = release
            .check(
                VerifyMode::WhenPresent,
                &Expected::Given(&signer),
                COSIGN_ASSET,
                COSIGN_ASSET_SHA256,
            )
            .await?;
        assert_eq!(passed, [SIGNED_CHECKSUMS]);
        Ok(())
    }

    // When no bundle is from the signer the caller named, the error says what each one was.
    #[test_log::test(tokio::test)]
    async fn error_for_a_given_signer_lists_every_bundle() -> Result<()> {
        let mut release = goreleaser_release(GORELEASER_CHECKSUMS).await;
        release
            .add(
                "goreleaser_Linux_x86_64.tar.gz.sigstore.json",
                COSIGN_KEY_BUNDLE.as_bytes(),
                1,
            )
            .await;

        let signer = CosignSigner::new(COSIGN_IDENTITY, COSIGN_ISSUER)?;
        let err = release
            .check(
                VerifyMode::WhenPresent,
                &Expected::Given(&signer),
                GORELEASER_ASSET,
                GORELEASER_ASSET_SHA256,
            )
            .await
            .unwrap_err();
        assert_contains(
            &err,
            &format!(
                "none of the cosign bundles in the release covers `{GORELEASER_ASSET}`: \
                 `goreleaser_Linux_x86_64.tar.gz.sigstore.json` is signed with a key, not with a \
                 certificate for the cosign identity you set; `checksums.txt.sigstore.json` is \
                 signed by `{GORELEASER_IDENTITY}` (issuer `{GORELEASER_ISSUER}`), which is not \
                 the cosign identity and issuer you set",
            ),
        );
        Ok(())
    }

    // A signed checksum file that has no line for the asset gives us nothing to check. That is only
    // a failure for a caller who told us to expect a signature.
    #[rstest]
    #[case::guessed_signer(false, true)]
    #[case::given_signer(true, false)]
    #[test_log::test(tokio::test)]
    async fn signed_checksum_file_that_does_not_list_the_asset(
        #[case] given: bool,
        #[case] expect_ok: bool,
    ) -> Result<()> {
        let mut release = TestRelease::new().await;
        release.tag = Some(GORELEASER_TAG.to_string());
        release.add_unfetched("goreleaser-installer.exe");
        release.add("checksums.txt", GORELEASER_CHECKSUMS, 1).await;
        release
            .add(
                "checksums.txt.sigstore.json",
                GORELEASER_CHECKSUMS_BUNDLE.as_bytes(),
                1,
            )
            .await;

        let signer = CosignSigner::new(&regex::escape(GORELEASER_IDENTITY), GORELEASER_ISSUER)?;
        let expected = if given {
            Expected::Given(&signer)
        } else {
            github_actions(GORELEASER_REPO_URL)
        };
        let res = release
            .check(
                VerifyMode::WhenPresent,
                &expected,
                "goreleaser-installer.exe",
                GORELEASER_ASSET_SHA256,
            )
            .await;
        if expect_ok {
            assert_eq!(res?, [] as [&str; 0]);
        } else {
            assert_contains(
                &res.unwrap_err(),
                "none of the cosign bundles in the release covers `goreleaser-installer.exe`",
            );
        }
        Ok(())
    }

    // A signature that verifies only counts when it is from the signer we expect. When we guessed
    // who that is, a bundle from someone else is a warning. When the caller told us, it is a
    // failure.
    #[rstest]
    #[case::guess_for_github(None, Some(&[][..]))]
    #[case::given_and_right(
        Some((COSIGN_IDENTITY, COSIGN_ISSUER)),
        Some(&[COSIGN_SIGNATURE][..]),
    )]
    #[case::given_as_a_pattern(
        Some((r".+@projectsigstore\.iam\.gserviceaccount\.com", COSIGN_ISSUER)),
        Some(&[COSIGN_SIGNATURE][..]),
    )]
    #[case::given_with_another_issuer(
        Some((COSIGN_IDENTITY, "https://token.actions.githubusercontent.com")),
        None,
    )]
    // The regex has to match the whole identity, not just a part of it.
    #[case::given_as_part_of_the_identity(Some(("keyless@", COSIGN_ISSUER)), None)]
    #[case::given_as_another_identity(Some(("someone@example.com", COSIGN_ISSUER)), None)]
    #[test_log::test(tokio::test)]
    async fn bundle_for_the_asset(
        #[case] given: Option<(&str, &str)>,
        #[case] expect: Option<&[&str]>,
    ) -> Result<()> {
        let mut release = TestRelease::new().await;
        release.add_unfetched(COSIGN_ASSET);
        release
            .add(
                "cosign-linux-amd64.sigstore.json",
                COSIGN_BUNDLE.as_bytes(),
                1,
            )
            .await;

        let signer = given
            .map(|(identity, issuer)| CosignSigner::new(identity, issuer))
            .transpose()?;
        let expected = match &signer {
            Some(signer) => Expected::Given(signer),
            None => github_actions("https://github.com/sigstore/cosign"),
        };
        let res = release
            .check(
                VerifyMode::WhenPresent,
                &expected,
                COSIGN_ASSET,
                COSIGN_ASSET_SHA256,
            )
            .await;
        if let Some(expect) = expect {
            assert_eq!(res?, expect);
        } else {
            let err = res.unwrap_err();
            assert_contains(
                &err,
                "`cosign-linux-amd64.sigstore.json` is signed by \
                 `keyless@projectsigstore.iam.gserviceaccount.com` (issuer \
                 `https://accounts.google.com`), which is not the cosign identity and issuer you \
                 set",
            );
        }
        Ok(())
    }

    // This is what a swapped asset looks like when its bundle was left in place. It fails whoever
    // the signer is, since the bundle says which file it is for.
    #[rstest]
    #[case::guessed_signer(false)]
    #[case::given_signer(true)]
    #[test_log::test(tokio::test)]
    async fn bundle_for_the_asset_with_another_digest_fails(#[case] given: bool) -> Result<()> {
        let mut release = TestRelease::new().await;
        release.add_unfetched(COSIGN_ASSET);
        release
            .add(
                "cosign-linux-amd64.sigstore.json",
                COSIGN_BUNDLE.as_bytes(),
                1,
            )
            .await;

        let signer = CosignSigner::new(COSIGN_IDENTITY, COSIGN_ISSUER)?;
        let expected = if given {
            Expected::Given(&signer)
        } else {
            Expected::Unknown
        };
        let err = release
            .check(
                VerifyMode::WhenPresent,
                &expected,
                COSIGN_ASSET,
                &COSIGN_ASSET_SHA256.replacen('5', "0", 1),
            )
            .await
            .unwrap_err();
        assert_contains(
            &err,
            "the cosign bundle `cosign-linux-amd64.sigstore.json` did not verify for \
             `cosign-linux-amd64`",
        );
        Ok(())
    }

    #[rstest]
    #[case::guessed_signer(false, true)]
    #[case::given_signer(true, false)]
    #[test_log::test(tokio::test)]
    async fn bundle_signed_with_a_key(#[case] given: bool, #[case] expect_ok: bool) -> Result<()> {
        let mut release = TestRelease::new().await;
        release.add_unfetched(COSIGN_ASSET);
        release
            .add(
                "cosign-linux-amd64.sigstore.json",
                COSIGN_KEY_BUNDLE.as_bytes(),
                1,
            )
            .await;

        let signer = CosignSigner::new(COSIGN_IDENTITY, COSIGN_ISSUER)?;
        let expected = if given {
            Expected::Given(&signer)
        } else {
            Expected::Unknown
        };
        let res = release
            .check(
                VerifyMode::WhenPresent,
                &expected,
                COSIGN_ASSET,
                COSIGN_ASSET_SHA256,
            )
            .await;
        if expect_ok {
            assert_eq!(res?, [] as [&str; 0]);
        } else {
            assert_contains(&res.unwrap_err(), "is signed with a key");
        }
        Ok(())
    }

    // Some bundles can't be checked with only the SHA-256 of the asset. For those we check against
    // the file itself, and a bundle that does not match the file stops the install.
    #[rstest]
    #[case::guessed_signer(false)]
    #[case::given_signer(true)]
    #[test_log::test(tokio::test)]
    async fn bundle_that_claims_another_kind_of_digest_fails(#[case] given: bool) -> Result<()> {
        let mut bundle: serde_json::Value = serde_json::from_str(COSIGN_BUNDLE)?;
        bundle["messageSignature"]["messageDigest"] = serde_json::json!({
            "algorithm": "SHA2_384",
            // This is 48 bytes of zeros, which is the size of a SHA-384.
            "digest": "A".repeat(64),
        });

        let mut release = TestRelease::new().await;
        release.add_unfetched(COSIGN_ASSET);
        release
            .add(
                "cosign-linux-amd64.sigstore.json",
                bundle.to_string().as_bytes(),
                2,
            )
            .await;
        let signer = CosignSigner::new(COSIGN_IDENTITY, COSIGN_ISSUER)?;
        let expected = if given {
            Expected::Given(&signer)
        } else {
            Expected::Unknown
        };

        // There is no file at the path yet. This shows that the check goes on to read the file,
        // and that it stops the install when it can't.
        let err = release
            .check(
                VerifyMode::WhenPresent,
                &expected,
                COSIGN_ASSET,
                COSIGN_ASSET_SHA256,
            )
            .await
            .unwrap_err();
        assert_contains(&err, "to check its signature");

        let download = NamedTempFile::new()?;
        std::fs::write(download.path(), "this is not the file that was signed")?;
        release.download = download.path().to_path_buf();
        let err = release
            .check(
                VerifyMode::WhenPresent,
                &expected,
                COSIGN_ASSET,
                COSIGN_ASSET_SHA256,
            )
            .await
            .unwrap_err();
        assert_contains(
            &err,
            "the cosign bundle `cosign-linux-amd64.sigstore.json` did not verify for \
             `cosign-linux-amd64`",
        );
        Ok(())
    }

    // A file with the name of a bundle may be in a format that we can't read, like the one that
    // older versions of cosign wrote. That says nothing about the asset.
    #[rstest]
    #[case::guessed_signer(false, true)]
    #[case::given_signer(true, false)]
    #[test_log::test(tokio::test)]
    async fn file_that_is_not_a_bundle(#[case] given: bool, #[case] expect_ok: bool) -> Result<()> {
        let mut release = TestRelease::new().await;
        release.add_unfetched(COSIGN_ASSET);
        release
            .add(
                "cosign-linux-amd64.sigstore.json",
                br#"{"base64Signature": "AAAA", "cert": "AAAA"}"#,
                1,
            )
            .await;

        let signer = CosignSigner::new(COSIGN_IDENTITY, COSIGN_ISSUER)?;
        let expected = if given {
            Expected::Given(&signer)
        } else {
            Expected::Unknown
        };
        let res = release
            .check(
                VerifyMode::WhenPresent,
                &expected,
                COSIGN_ASSET,
                COSIGN_ASSET_SHA256,
            )
            .await;
        if expect_ok {
            assert_eq!(res?, [] as [&str; 0]);
        } else {
            assert_contains(
                &res.unwrap_err(),
                "`cosign-linux-amd64.sigstore.json` is not a Sigstore bundle that ubi can read",
            );
        }
        Ok(())
    }

    // A bundle that does not verify stops the install, even when the bundle before it was only no
    // use to us.
    #[test_log::test(tokio::test)]
    async fn bad_bundle_after_an_unusable_one_fails() -> Result<()> {
        let changed = String::from_utf8(GORELEASER_CHECKSUMS.to_vec())?.replace("64e9", "04e9");
        let mut release = goreleaser_release(changed.as_bytes()).await;
        release
            .add(
                "goreleaser_Linux_x86_64.tar.gz.sigstore.json",
                COSIGN_KEY_BUNDLE.as_bytes(),
                1,
            )
            .await;

        let err = release
            .check(
                VerifyMode::WhenPresent,
                &github_actions(GORELEASER_REPO_URL),
                GORELEASER_ASSET,
                GORELEASER_ASSET_SHA256,
            )
            .await
            .unwrap_err();
        assert_contains(
            &err,
            "the cosign bundle `checksums.txt.sigstore.json` did not verify for `checksums.txt`",
        );
        Ok(())
    }

    // A bundle can hold a signed statement about the asset in place of a signature over it, which
    // is what `cosign attest-blob` and GitHub's attestation actions make. From the right signer,
    // that is as good as a signature.
    #[rstest]
    #[case::from_the_projects_own_workflow("https://github.com/cli/cli", "v2.108.0", true)]
    #[case::from_another_repo("https://github.com/someone/else", "v2.108.0", false)]
    // The statement was signed in a CI run for the branch `trunk`, which is how the GitHub CLI
    // makes its releases. A signature like that names no tag, so it counts for any release.
    #[case::for_any_tag("https://github.com/cli/cli", "v2.109.0", true)]
    #[test_log::test(tokio::test)]
    async fn bundle_with_a_signed_statement_about_the_asset(
        #[case] repo_url: &str,
        #[case] release_tag: &str,
        #[case] expect_pass: bool,
    ) -> Result<()> {
        let mut release = TestRelease::new().await;
        release.tag = Some(release_tag.to_string());
        release.add_unfetched(GH_ASSET);
        release
            .add(
                "gh_2.108.0_linux_amd64.tar.gz.sigstore.json",
                GH_PROVENANCE_BUNDLE.as_bytes(),
                1,
            )
            .await;

        let passed = release
            .check(
                VerifyMode::WhenPresent,
                &github_actions(repo_url),
                GH_ASSET,
                GH_ASSET_SHA256,
            )
            .await?;
        if expect_pass {
            assert_eq!(passed, [COSIGN_SIGNATURE]);
        } else {
            assert_eq!(passed, [] as [&str; 0]);
        }
        Ok(())
    }

    // Most releases have no bundles. That must cost no requests, and it is only a failure for a
    // caller who told us to expect a signature. A checksum file with no bundle is not signed, so
    // it does not count.
    #[rstest]
    #[case::guessed_signer(false, true)]
    #[case::given_signer(true, false)]
    #[test_log::test(tokio::test)]
    async fn release_with_no_bundles(#[case] given: bool, #[case] expect_ok: bool) -> Result<()> {
        let mut release = TestRelease::new().await;
        release.add_unfetched(GORELEASER_ASSET);
        let checksums = release.add("checksums.txt", GORELEASER_CHECKSUMS, 0).await;

        let signer = CosignSigner::new(COSIGN_IDENTITY, COSIGN_ISSUER)?;
        let expected = if given {
            Expected::Given(&signer)
        } else {
            github_actions(GORELEASER_REPO_URL)
        };
        let res = release
            .check(
                VerifyMode::Require,
                &expected,
                GORELEASER_ASSET,
                GORELEASER_ASSET_SHA256,
            )
            .await;
        if expect_ok {
            assert_eq!(res?, [] as [&str; 0]);
        } else {
            assert_contains(
                &res.unwrap_err(),
                "the release has no cosign bundle for `goreleaser_Linux_x86_64.tar.gz`",
            );
        }

        checksums.assert_async().await;
        Ok(())
    }

    // The bundle for the asset takes one request and a signed checksum file takes two, so when the
    // first one passes we leave the other alone.
    #[test_log::test(tokio::test)]
    async fn checksum_file_is_not_fetched_when_the_bundle_for_the_asset_passes() -> Result<()> {
        let mut release = TestRelease::new().await;
        release.add_unfetched(COSIGN_ASSET);
        release
            .add(
                "cosign-linux-amd64.sigstore.json",
                COSIGN_BUNDLE.as_bytes(),
                1,
            )
            .await;
        let checksums = release
            .add("cosign_checksums.txt", GORELEASER_CHECKSUMS, 0)
            .await;
        let checksums_bundle = release
            .add(
                "cosign_checksums.txt.sigstore.json",
                GORELEASER_CHECKSUMS_BUNDLE.as_bytes(),
                0,
            )
            .await;

        let signer = CosignSigner::new(COSIGN_IDENTITY, COSIGN_ISSUER)?;
        let passed = release
            .check(
                VerifyMode::WhenPresent,
                &Expected::Given(&signer),
                COSIGN_ASSET,
                COSIGN_ASSET_SHA256,
            )
            .await?;
        assert_eq!(passed, [COSIGN_SIGNATURE]);

        checksums.assert_async().await;
        checksums_bundle.assert_async().await;
        Ok(())
    }

    #[rstest]
    #[case::when_present(VerifyMode::WhenPresent, false, true)]
    #[case::require(VerifyMode::Require, false, false)]
    #[case::given_signer(VerifyMode::WhenPresent, true, false)]
    #[test_log::test(tokio::test)]
    async fn bundle_that_cannot_be_downloaded(
        #[case] mode: VerifyMode,
        #[case] given: bool,
        #[case] expect_ok: bool,
    ) -> Result<()> {
        let mut release = TestRelease::new().await;
        release.add_unfetched(COSIGN_ASSET);
        // There is no mock for this one, so the server answers with an error.
        release.add_unfetched("cosign-linux-amd64.sigstore.json");

        let signer = CosignSigner::new(COSIGN_IDENTITY, COSIGN_ISSUER)?;
        let expected = if given {
            Expected::Given(&signer)
        } else {
            Expected::Unknown
        };
        let res = release
            .check(mode, &expected, COSIGN_ASSET, COSIGN_ASSET_SHA256)
            .await;
        if expect_ok {
            assert_eq!(res?, [] as [&str; 0]);
        } else {
            assert_contains(
                &res.unwrap_err(),
                "failed to get a cosign bundle, or the file it signs, for `cosign-linux-amd64`",
            );
        }
        Ok(())
    }

    // The bundle for a checksum file is no use without the checksum file.
    #[rstest]
    #[case::when_present(VerifyMode::WhenPresent, true)]
    #[case::require(VerifyMode::Require, false)]
    #[test_log::test(tokio::test)]
    async fn checksum_file_that_cannot_be_downloaded(
        #[case] mode: VerifyMode,
        #[case] expect_ok: bool,
    ) -> Result<()> {
        let mut release = TestRelease::new().await;
        release.add_unfetched(GORELEASER_ASSET);
        // There is no mock for this one, so the server answers with an error.
        release.add_unfetched("checksums.txt");
        release
            .add(
                "checksums.txt.sigstore.json",
                GORELEASER_CHECKSUMS_BUNDLE.as_bytes(),
                1,
            )
            .await;

        let res = release
            .check(
                mode,
                &github_actions(GORELEASER_REPO_URL),
                GORELEASER_ASSET,
                GORELEASER_ASSET_SHA256,
            )
            .await;
        if expect_ok {
            assert_eq!(res?, [] as [&str; 0]);
        } else {
            assert_contains(
                &res.unwrap_err(),
                "failed to get a cosign bundle, or the file it signs, for \
                 `goreleaser_Linux_x86_64.tar.gz`",
            );
        }
        Ok(())
    }

    // A bundle is a release asset like any other, so it gets the forge token by the same rules as
    // the download of the asset itself.
    #[rstest]
    #[case::on_the_forge(false, false, true)]
    #[case::on_another_host(true, false, false)]
    #[case::on_another_host_with_send_token_to_asset_links(true, true, true)]
    #[test_log::test(tokio::test)]
    async fn forge_token_for_the_bundle(
        #[case] on_another_host: bool,
        #[case] send_token_to_asset_links: bool,
        #[case] expect_token: bool,
    ) -> Result<()> {
        let mut release = TestRelease::new().await;
        release.send_token_to_asset_links = send_token_to_asset_links;
        release.add_unfetched(COSIGN_ASSET);

        let mut url = Url::parse(&release.server.url())?.join("/assets/bundle")?;
        if on_another_host {
            // Every mock server listens on 127.0.0.1, so this name makes the host differ from the
            // API's host.
            url.set_host(Some("localhost"))?;
        }
        release.assets.push(Asset {
            name: "cosign-linux-amd64.sigstore.json".to_string(),
            url,
        });
        let authorization = if expect_token {
            Matcher::Exact(format!("Bearer {TOKEN}"))
        } else {
            Matcher::Missing
        };
        let bundle = release
            .server
            .mock("GET", "/assets/bundle")
            .match_header("Authorization", authorization)
            .match_header("Accept", "application/octet-stream")
            .with_status(200)
            .with_body(COSIGN_BUNDLE)
            .expect(1)
            .create_async()
            .await;

        let signer = CosignSigner::new(COSIGN_IDENTITY, COSIGN_ISSUER)?;
        let passed = release
            .check(
                VerifyMode::WhenPresent,
                &Expected::Given(&signer),
                COSIGN_ASSET,
                COSIGN_ASSET_SHA256,
            )
            .await?;
        assert_eq!(passed, [COSIGN_SIGNATURE]);

        bundle.assert_async().await;
        Ok(())
    }

    #[rstest]
    #[case::github_actions_for_the_repo(
        github_actions("https://github.com/owner/repo"),
        "https://github.com/owner/repo/.github/workflows/release.yml@refs/tags/v1.0.0",
        ACTIONS_OIDC_ISSUER,
        Some("https://github.com/owner/repo"),
        true
    )]
    // A release that is signed in a reusable workflow has that workflow as its identity, and the
    // repo that called it as its source repo.
    #[case::github_actions_with_a_reusable_workflow(
        github_actions("https://github.com/owner/repo"),
        "https://github.com/other/workflows/.github/workflows/release.yml@refs/heads/main",
        ACTIONS_OIDC_ISSUER,
        Some("https://github.com/owner/repo"),
        true
    )]
    #[case::github_actions_for_another_repo(
        github_actions("https://github.com/owner/repo"),
        "https://github.com/owner/repo-fork/.github/workflows/release.yml@refs/tags/v1.0.0",
        ACTIONS_OIDC_ISSUER,
        Some("https://github.com/owner/repo-fork"),
        false
    )]
    #[case::github_actions_with_no_source_repo(
        github_actions("https://github.com/owner/repo"),
        "https://github.com/owner/repo/.github/workflows/release.yml@refs/tags/v1.0.0",
        ACTIONS_OIDC_ISSUER,
        None,
        false
    )]
    // Anyone can get a certificate that names a repo in its identity from another issuer.
    #[case::github_actions_from_another_issuer(
        github_actions("https://github.com/owner/repo"),
        "https://github.com/owner/repo/.github/workflows/release.yml@refs/tags/v1.0.0",
        "https://example.com",
        Some("https://github.com/owner/repo"),
        false
    )]
    #[case::gitlab_ci_for_the_project(
        gitlab_ci("https://gitlab.com/group/project//"),
        "https://gitlab.com/group/project//.gitlab-ci.yml@refs/tags/v1.0.0",
        GITLAB_OIDC_ISSUER,
        None,
        true
    )]
    #[case::gitlab_ci_for_the_project_in_another_case(
        gitlab_ci("https://gitlab.com/group/project//"),
        "https://gitlab.com/Group/Project//.gitlab-ci.yml@refs/tags/v1.0.0",
        GITLAB_OIDC_ISSUER,
        None,
        true
    )]
    #[case::gitlab_ci_for_a_project_with_a_longer_name(
        gitlab_ci("https://gitlab.com/group/project//"),
        "https://gitlab.com/group/project-fork//.gitlab-ci.yml@refs/tags/v1.0.0",
        GITLAB_OIDC_ISSUER,
        None,
        false
    )]
    #[case::gitlab_ci_for_a_subgroup_project(
        gitlab_ci("https://gitlab.com/group/project//"),
        "https://gitlab.com/group/project/sub//.gitlab-ci.yml@refs/tags/v1.0.0",
        GITLAB_OIDC_ISSUER,
        None,
        false
    )]
    #[case::gitlab_ci_from_another_issuer(
        gitlab_ci("https://gitlab.com/group/project//"),
        "https://gitlab.com/group/project//.gitlab-ci.yml@refs/tags/v1.0.0",
        "https://gitlab.example.com",
        None,
        false
    )]
    // The identity is shorter than the prefix, and has a character that is more than one byte.
    #[case::gitlab_ci_with_a_short_identity(
        gitlab_ci("https://gitlab.com/group/project//"),
        "https://gitlab.com/group/proj\u{e9}",
        GITLAB_OIDC_ISSUER,
        None,
        false
    )]
    #[case::unknown(
        Expected::Unknown,
        "https://github.com/owner/repo/.github/workflows/release.yml@refs/tags/v1.0.0",
        ACTIONS_OIDC_ISSUER,
        Some("https://github.com/owner/repo"),
        false
    )]
    fn expected_signer_matches(
        #[case] expected: Expected<'static>,
        #[case] identity: &str,
        #[case] issuer: &str,
        #[case] source_repo: Option<&str>,
        #[case] expect: bool,
    ) {
        let signer = Signer {
            identity: identity.to_string(),
            issuer: issuer.to_string(),
            source_repo: source_repo.map(String::from),
            source_ref: None,
        };
        assert_eq!(expected.matches(&signer), expect);
    }

    #[rstest]
    #[case::tag(Some("refs/tags/v1.2.3"), Some("v1.2.3"))]
    #[case::tag_with_a_slash(Some("refs/tags/cli/v1.2.3"), Some("cli/v1.2.3"))]
    #[case::branch(Some("refs/heads/main"), None)]
    #[case::pull_request(Some("refs/pull/1/merge"), None)]
    #[case::no_tag_name(Some("refs/tags/"), None)]
    #[case::not_from_ci(None, None)]
    fn signer_tag(#[case] source_ref: Option<&str>, #[case] expect: Option<&str>) {
        let signer = Signer {
            identity: "someone@example.com".to_string(),
            issuer: "https://accounts.google.com".to_string(),
            source_repo: None,
            source_ref: source_ref.map(String::from),
        };
        assert_eq!(signer.tag(), expect);
    }

    #[rstest]
    #[case::github(
        ForgeType::GitHub,
        None,
        "GitHubActions for https://github.com/owner/repo"
    )]
    #[case::gitlab(
        ForgeType::GitLab,
        None,
        "GitLabCi for https://gitlab.com/owner/repo//"
    )]
    #[case::forgejo(ForgeType::Forgejo, None, "Unknown")]
    #[case::github_enterprise(
        ForgeType::GitHub,
        Some("https://github.example.com/api/v3"),
        "Unknown"
    )]
    #[case::gitlab_self_hosted(
        ForgeType::GitLab,
        Some("https://gitlab.example.com/api/v4"),
        "Unknown"
    )]
    fn expected_signer_for_a_forge(
        #[case] forge_type: ForgeType,
        #[case] api_base: Option<&str>,
        #[case] expect: &str,
    ) -> Result<()> {
        let forge = forge_type.new_forge(
            "owner/repo".to_string(),
            None,
            api_base.map(String::from),
            None,
        )?;
        let got = match Expected::for_forge(&forge, None) {
            Expected::Given(_) => "Given".to_string(),
            Expected::GitHubActions { repo_url } => format!("GitHubActions for {repo_url}"),
            Expected::GitLabCi { identity_prefix } => format!("GitLabCi for {identity_prefix}"),
            Expected::Unknown => "Unknown".to_string(),
        };
        assert_eq!(got, expect);

        // What the caller says wins on every forge.
        let signer = CosignSigner::new(COSIGN_IDENTITY, COSIGN_ISSUER)?;
        assert!(Expected::for_forge(&forge, Some(&signer)).is_given());
        Ok(())
    }

    // Only this one error from the crate means that it needs the file. Any other one means that
    // the check failed.
    #[test]
    fn needs_the_whole_file() {
        let unsupported = sigstore_verify::Error::UnsupportedArtifact("no digest".to_string());
        assert!(super::needs_the_whole_file(&anyhow::Error::new(
            unsupported
        )));

        let invalid = sigstore_verify::Error::InvalidBundle("not for this file".to_string());
        assert!(!super::needs_the_whole_file(&anyhow::Error::new(invalid)));
        assert!(!super::needs_the_whole_file(&anyhow!("some other error")));
    }

    #[test]
    fn candidates() -> Result<()> {
        let url = Url::parse("https://example.com")?;
        let names = [
            "a_checksums.txt",
            "a_checksums.txt.sigstore.json",
            // This one has no bundle, so it is not signed.
            "b_checksums.txt",
            "project.tar.gz",
            "project.tar.gz.sigstore.json",
            // A bundle for another asset says nothing about ours.
            "project.zip",
            "project.zip.sigstore.json",
            "c_checksums.txt",
            "c_checksums.txt.sigstore.json",
            "d_checksums.txt",
            "d_checksums.txt.sigstore.json",
            "e_checksums.txt",
            "e_checksums.txt.sigstore.json",
            "f_checksums.txt",
            "f_checksums.txt.sigstore.json",
            // This is one more signed checksum file than we look at.
            "g_checksums.txt",
            "g_checksums.txt.sigstore.json",
        ];
        let assets = names
            .iter()
            .map(|name| Asset {
                name: (*name).to_string(),
                url: url.clone(),
            })
            .collect::<Vec<_>>();

        let got = super::candidates(&assets, "project.tar.gz")
            .iter()
            .map(|c| (c.kind, c.signed.name.as_str(), c.bundle.name.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            got,
            [
                (
                    Kind::Asset,
                    "project.tar.gz",
                    "project.tar.gz.sigstore.json"
                ),
                (
                    Kind::Checksums,
                    "a_checksums.txt",
                    "a_checksums.txt.sigstore.json"
                ),
                (
                    Kind::Checksums,
                    "c_checksums.txt",
                    "c_checksums.txt.sigstore.json"
                ),
                (
                    Kind::Checksums,
                    "d_checksums.txt",
                    "d_checksums.txt.sigstore.json"
                ),
                (
                    Kind::Checksums,
                    "e_checksums.txt",
                    "e_checksums.txt.sigstore.json"
                ),
                (
                    Kind::Checksums,
                    "f_checksums.txt",
                    "f_checksums.txt.sigstore.json"
                ),
            ],
        );

        // An asset bundle only counts when the release also has the asset.
        assert!(super::candidates(&assets[4..5], "project.tar.gz").is_empty());
        Ok(())
    }

    #[rstest]
    #[case("checksums.txt", true)]
    #[case("syft_1.58.0_checksums.txt", true)]
    #[case("Checksums.txt", true)]
    #[case("SHA256SUMS", true)]
    #[case("sha256sums.txt", true)]
    #[case("checksums.txt.sigstore.json", false)]
    #[case("checksums.txt.sig", false)]
    #[case("project.tar.gz", false)]
    #[case("SHA512SUMS", false)]
    fn is_checksum_file_name(#[case] name: &str, #[case] expect: bool) {
        assert_eq!(super::is_checksum_file_name(name), expect);
    }

    #[rstest]
    #[case::listed("aa11  project.tar.gz\n{ours}  project.zip\n", Listed::Match)]
    #[case::binary_mode("{ours} *project.zip\n", Listed::Match)]
    #[case::with_a_path("{ours}  ./dist/project.zip\n", Listed::Match)]
    #[case::upper_case_hash("{OURS}  project.zip\n", Listed::Match)]
    #[case::windows_line_endings("{ours}  project.zip\r\n", Listed::Match)]
    #[case::byte_order_mark("\u{feff}{ours}  project.zip\n", Listed::Match)]
    #[case::another_digest("{theirs}  project.zip\n", Listed::Mismatch("{theirs}".to_string()))]
    // The download only has to match one of the lines for the asset.
    #[case::listed_twice("{theirs}  project.zip\n{ours}  dist/project.zip\n", Listed::Match)]
    #[case::listed_twice_with_other_digests(
        "{theirs}  project.zip\n{ours_sha512}  project.zip\n",
        Listed::Mismatch("{theirs}".to_string())
    )]
    #[case::another_kind_of_hash("{ours_sha512}  project.zip\n", Listed::OtherHash)]
    #[case::not_listed("{ours}  project.tar.gz\n", Listed::No)]
    // A name that only ends with the asset's name is another file.
    #[case::longer_name("{ours}  my-project.zip\n", Listed::No)]
    #[case::not_a_hash("not-a-hash  project.zip\n", Listed::No)]
    #[case::no_name("{ours}\n", Listed::No)]
    #[case::empty("", Listed::No)]
    fn find_checksum(#[case] checksums: &str, #[case] expect: Listed) {
        let ours = "ab".repeat(32);
        let theirs = "cd".repeat(32);
        let fill = |s: &str| {
            s.replace("{ours}", &ours)
                .replace("{OURS}", &ours.to_ascii_uppercase())
                .replace("{theirs}", &theirs)
                .replace("{ours_sha512}", &"ab".repeat(64))
        };
        let expect = match expect {
            Listed::Mismatch(listed) => Listed::Mismatch(fill(&listed)),
            other @ (Listed::Match | Listed::OtherHash | Listed::No) => other,
        };
        assert_eq!(
            super::find_checksum(&fill(checksums), "project.zip", &ours),
            expect
        );
    }

    async fn goreleaser_release(checksums: &[u8]) -> TestRelease {
        let mut release = TestRelease::new().await;
        release.tag = Some(GORELEASER_TAG.to_string());
        release.add_unfetched(GORELEASER_ASSET);
        release.add("checksums.txt", checksums, 1).await;
        release
            .add(
                "checksums.txt.sigstore.json",
                GORELEASER_CHECKSUMS_BUNDLE.as_bytes(),
                1,
            )
            .await;
        release
    }

    // A release on a mock server. Each file added to it is an asset of the release.
    struct TestRelease {
        server: ServerGuard,
        assets: Vec<Asset>,
        send_token_to_asset_links: bool,
        // The file that was downloaded. Most tests only need its digest, which they make up, and
        // for them this is a path with no file at it.
        download: PathBuf,
        // The tag that the forge gives for the release, and the tag that the caller asked for.
        tag: Option<String>,
        requested_tag: Option<String>,
    }

    impl TestRelease {
        async fn new() -> Self {
            TestRelease {
                server: Server::new_async().await,
                assets: vec![],
                send_token_to_asset_links: false,
                download: PathBuf::new(),
                tag: Some("v1.0.0".to_string()),
                requested_tag: None,
            }
        }

        // Adds an asset that the server serves, and that must be asked for `hits` times. The
        // server is the forge's API host, so every request for it has to carry the token.
        async fn add(&mut self, name: &str, content: &[u8], hits: usize) -> Mock {
            let path = self.add_unfetched(name);
            self.server
                .mock("GET", path.as_str())
                .match_header("Authorization", Matcher::Exact(format!("Bearer {TOKEN}")))
                .match_header("Accept", "application/octet-stream")
                .with_status(200)
                .with_body(content)
                .expect(hits)
                .create_async()
                .await
        }

        // Adds an asset that the server has no answer for, and returns its path.
        fn add_unfetched(&mut self, name: &str) -> String {
            let path = format!("/assets/{name}");
            self.assets.push(Asset {
                name: name.to_string(),
                url: Url::parse(&self.server.url())
                    .and_then(|u| u.join(&path))
                    .expect("the server URL and the asset name make a URL"),
            });
            path
        }

        async fn check(
            &self,
            mode: VerifyMode,
            expected: &Expected<'_>,
            asset_name: &str,
            sha256_hex: &str,
        ) -> Result<Vec<&'static str>> {
            let forge = ForgeType::GitHub.new_forge(
                "owner/repo".to_string(),
                self.requested_tag.clone(),
                Some(self.server.url()),
                Some(TOKEN.to_string()),
            )?;
            let client = Client::new();
            let files = ReleaseFiles {
                forge: &forge,
                client: &client,
                send_token_to_asset_links: self.send_token_to_asset_links,
            };
            let release = ReleaseInfo {
                tag: self.tag.clone(),
                immutable: false,
                assets: self.assets.clone(),
            };
            // These tests need no network for trust roots. The GitHub root is not used at all.
            let mut roots = TrustRoots::with_roots(
                TrustedRoot::from_embedded(SigstoreInstance::GitHub)?,
                TrustedRoot::from_embedded(SigstoreInstance::PublicGood)?,
            );
            super::super::check_cosign(
                mode == VerifyMode::Require,
                &files,
                &mut roots,
                expected,
                &release,
                asset_name,
                &mut FileDigest::known(&self.download, sha256_hex),
            )
            .await
        }
    }

    fn github_actions(repo_url: &str) -> Expected<'static> {
        Expected::GitHubActions {
            repo_url: repo_url.to_string(),
        }
    }

    fn gitlab_ci(identity_prefix: &str) -> Expected<'static> {
        Expected::GitLabCi {
            identity_prefix: identity_prefix.to_string(),
        }
    }

    fn assert_contains(err: &anyhow::Error, expect: &str) {
        let msg = format!("{err:#}");
        assert!(msg.contains(expect), "`{msg}` does not contain `{expect}`");
    }
}
