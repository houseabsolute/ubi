//! Checks the signed attestations and signatures for a release asset before we install from it.
//!
//! The design is in `docs/superpowers/specs/2027-01-01-attestation-verification-design.md`.

mod cosign;
mod github;
mod http;
mod trust_root;

use crate::{
    forge::Forge,
    ubi::{CosignSigner, ReleaseInfo, VerifyMode},
};
use anyhow::{anyhow, Context, Result};
use cosign::{Expected, ReleaseFiles};
use log::{debug, info, warn};
use reqwest::Client;
use sha2::{Digest, Sha256};
use std::{fmt::Write as _, fs::File, io::Read, path::Path};
use trust_root::TrustRoots;

pub(crate) enum CheckError {
    // We could not find out what signed material exists, or could not get it. The caller decides
    // whether that stops the install.
    Lookup(anyhow::Error),
    // Something that has to verify did not, or something that has to exist does not.
    Failed(anyhow::Error),
}

pub(crate) struct Verifier<'a> {
    pub(crate) mode: VerifyMode,
    pub(crate) forge: &'a Forge,
    pub(crate) client: &'a Client,
    pub(crate) cosign_signer: Option<&'a CosignSigner>,
    pub(crate) send_token_to_asset_links: bool,
}

impl Verifier<'_> {
    // Checks a downloaded asset against whatever signed material exists for it. The rules are:
    //
    // * A check that fails is an error.
    // * When there is nothing to check, that is only an error if the caller requires an
    //   attestation, or told us who signs the project's releases with cosign.
    // * A release with no release info is a `--url` download. We never ask the forge about those,
    //   so there is nothing to check them against.
    pub(crate) async fn verify_download(
        &self,
        release: Option<&ReleaseInfo>,
        asset_name: &str,
        path: &Path,
    ) -> Result<()> {
        if self.mode == VerifyMode::Skip {
            debug!("not checking attestations for `{asset_name}`, as asked");
            return Ok(());
        }

        let res = match release {
            Some(release) => self.run_checks(release, asset_name, path).await,
            None => Ok(vec![]),
        };
        let passed = res.and_then(|passed| require_a_pass(self.mode, asset_name, passed));

        // A bug in a check, or a network that can't reach the TUF servers, must not leave someone
        // with no way to install, so we say how to turn the checks off. A cosign signer can't be
        // set together with that option, so we say that too.
        let passed = passed.with_context(|| {
            let how = if self.cosign_signer.is_some() {
                "stop setting the cosign identity and issuer, and set skip_verification \
                 (--no-verify)"
            } else {
                "set skip_verification (--no-verify)"
            };
            format!(
                "`{asset_name}` did not pass the attestation checks, so it was not installed - to \
                 install without these checks, {how}",
            )
        })?;

        if passed.is_empty() {
            debug!("found nothing signed to check `{asset_name}` against");
        } else {
            info!("Verified the {} for {asset_name}", join_list(&passed));
        }
        Ok(())
    }

    async fn run_checks(
        &self,
        release: &ReleaseInfo,
        asset_name: &str,
        path: &Path,
    ) -> Result<Vec<&'static str>> {
        let mut roots = TrustRoots::new();
        let mut digest = FileDigest::new(path);
        let mut passed = vec![];

        if self.forge.is_github_dot_com() {
            let sha256_hex = digest.hex()?.to_string();
            passed.extend(
                check_github(
                    self.mode,
                    self.forge,
                    self.client,
                    &mut roots,
                    release,
                    asset_name,
                    &sha256_hex,
                )
                .await?,
            );
        }

        let files = ReleaseFiles {
            forge: self.forge,
            client: self.client,
            send_token_to_asset_links: self.send_token_to_asset_links,
        };
        let expected = Expected::for_forge(self.forge, self.cosign_signer);
        passed.extend(
            check_cosign(
                still_need_a_pass(self.mode, &passed),
                &files,
                &mut roots,
                &expected,
                release,
                asset_name,
                &mut digest,
            )
            .await?,
        );

        Ok(passed)
    }
}

// This is apart from `Verifier` so that tests can run it against a mock server, which
// `Forge::is_github_dot_com` rules out.
async fn check_github(
    mode: VerifyMode,
    forge: &Forge,
    client: &Client,
    roots: &mut TrustRoots,
    release: &ReleaseInfo,
    asset_name: &str,
    sha256_hex: &str,
) -> Result<Vec<&'static str>> {
    match github::check(forge, client, roots, release, asset_name, sha256_hex).await {
        Ok(passed) => Ok(passed),
        Err(CheckError::Failed(e)) => Err(e),
        // For an immutable release we know there is an attestation to check, and with `Require`
        // the caller wants one. In both cases, carrying on without the lookup would skip a check
        // that has to happen. Otherwise most projects have no attestations at all, and a failed
        // lookup, like one that hits the API rate limit, should not stop their installs.
        Err(CheckError::Lookup(e)) if release.immutable || mode == VerifyMode::Require => Err(e
            .context(format!(
                "failed to look up the attestations for `{asset_name}`"
            ))),
        Err(CheckError::Lookup(e)) => {
            warn!(
                "Could not look up the attestations for `{asset_name}`, so it is being installed \
                 without checking them: {e:#}",
            );
            Ok(vec![])
        }
    }
}

// This is apart from `Verifier` so that tests can say which signer to expect for a project on a
// mock server.
async fn check_cosign(
    need_a_pass: bool,
    files: &ReleaseFiles<'_>,
    roots: &mut TrustRoots,
    expected: &Expected<'_>,
    release: &ReleaseInfo,
    asset_name: &str,
    digest: &mut FileDigest<'_>,
) -> Result<Vec<&'static str>> {
    match cosign::check(files, roots, expected, release, asset_name, digest).await {
        Ok(passed) => Ok(passed),
        Err(CheckError::Failed(e)) => Err(e),
        // A caller who still needs a check to pass, or who told us who signs, wants this check to
        // happen, so we can't carry on without the files for it. Otherwise a bundle that we could
        // not download is like a release that has none.
        Err(CheckError::Lookup(e)) if need_a_pass || expected.is_given() => Err(e.context(
            format!("failed to get a cosign bundle, or the file it signs, for `{asset_name}`"),
        )),
        Err(CheckError::Lookup(e)) => {
            warn!(
                "Could not get a cosign bundle, or the file it signs, for `{asset_name}`, so it \
                 is being installed without that check: {e:#}",
            );
            Ok(vec![])
        }
    }
}

// With `Require` the caller wants one check to pass, whichever it is. Once one has, a cosign bundle
// that we can't get is no reason to stop the install.
fn still_need_a_pass(mode: VerifyMode, passed: &[&str]) -> bool {
    mode == VerifyMode::Require && passed.is_empty()
}

// The tag in a git ref that a CI job ran for, like `refs/tags/v1.2.3`. A job that ran for a branch
// or a pull request has no tag.
fn tag_from_ref(source_ref: &str) -> Option<&str> {
    source_ref
        .strip_prefix("refs/tags/")
        .filter(|tag| !tag.is_empty())
}

fn join_list(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_string(),
        [first, second] => format!("{first} and {second}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

fn require_a_pass(
    mode: VerifyMode,
    asset_name: &str,
    passed: Vec<&'static str>,
) -> Result<Vec<&'static str>> {
    if passed.is_empty() && mode == VerifyMode::Require {
        return Err(anyhow!(
            "a signed attestation is required, but there is none for `{asset_name}`",
        ));
    }
    Ok(passed)
}

// The SHA-256 of the download. Hashing a big file takes a while, and many installs have nothing to
// check it against, so we only do it when a check asks for it.
pub(crate) struct FileDigest<'a> {
    path: &'a Path,
    hex: Option<String>,
}

impl<'a> FileDigest<'a> {
    fn new(path: &'a Path) -> Self {
        FileDigest { path, hex: None }
    }

    #[cfg(test)]
    pub(crate) fn known(path: &'a Path, hex: &str) -> Self {
        FileDigest {
            path,
            hex: Some(hex.to_string()),
        }
    }

    pub(crate) fn path(&self) -> &'a Path {
        self.path
    }

    pub(crate) fn hex(&mut self) -> Result<&str> {
        if self.hex.is_none() {
            let hex = sha256_hex_of_file(self.path)?;
            debug!("the SHA-256 of {} is {hex}", self.path.display());
            self.hex = Some(hex);
        }
        Ok(self.hex.as_deref().expect("we just filled this in"))
    }
}

fn sha256_hex_of_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)
        .with_context(|| format!("failed to open {} to compute its digest", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .with_context(|| format!("failed to read {} to compute its digest", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(to_hex(&hasher.finalize()))
}

fn to_hex(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(hex, "{byte:02x}").expect("writing to a String can't fail");
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::ForgeType;
    use mockito::{Matcher, Mock, Server, ServerGuard};
    use rstest::rstest;
    use serde_json::json;
    use sigstore_verify::{
        trust_root::{SigstoreInstance, TrustedRoot},
        types::PayloadBytes,
    };
    use std::io::Write as _;
    use tempfile::NamedTempFile;
    use url::Url;

    const TOKEN: &str = "not-a-real-token";

    // This is the attestation that GitHub made for the v0.14.0 release of `ubi`, which is an
    // immutable release.
    const UBI_RELEASE_BUNDLE: &str =
        include_str!("../test-data/attestations/ubi-v0.14.0-release.sigstore.json");
    const UBI_ASSET: &str = "ubi-Linux-musl-x86_64.tar.gz";
    const UBI_ASSET_SHA256: &str =
        "f64ed7631b97324e7d415e71383bb8f14d09a6dd0ab7c0c54c7324423e735572";

    // This is one of the build provenance attestations for the v2.108.0 release of the GitHub CLI,
    // which is signed by the public Sigstore instance.
    const GH_PROVENANCE_BUNDLE: &str =
        include_str!("../test-data/attestations/gh-v2.108.0-provenance.sigstore.json");
    const GH_ASSET: &str = "gh_2.108.0_linux_amd64.tar.gz";
    const GH_ASSET_SHA256: &str =
        "09e70fd99387e52be0194131aafbac111d3404970ccc0a936f77654bba5f691e";

    // This is the build provenance attestation for the v2.20.7 release of goreleaser. Unlike the
    // one for the GitHub CLI, it was signed in a CI run for the tag, not for a branch.
    const GORELEASER_PROVENANCE_BUNDLE: &str =
        include_str!("../test-data/attestations/goreleaser-v2.20.7-provenance.sigstore.json");
    const GORELEASER_ASSET: &str = "goreleaser_Linux_x86_64.tar.gz";
    const GORELEASER_ASSET_SHA256: &str =
        "64e922d54505a8ac65e01b8d494833092c28310c49f4601a41a9d5bc7cda8553";

    // GitHub's trust root as its TUF repo served it on 2027-01-01. A bundle is checked as of the
    // time it was signed, so the bundles above verify against this copy for good. We can't use the
    // root built into `sigstore-verify` for this. The one in 0.18.0 was already too old for the
    // release bundle when that version came out, since GitHub had started to sign with a new CA two
    // weeks before.
    const GITHUB_TRUSTED_ROOT: &str =
        include_str!("../test-data/attestations/github-trusted-root-2027-01-01.json");

    #[test_log::test(tokio::test)]
    async fn release_attestation_passes() -> Result<()> {
        let mut server = Server::new_async().await;
        let m = mock_attestations(
            &mut server,
            "houseabsolute/ubi",
            UBI_ASSET_SHA256,
            &json!([inline_entry("github", UBI_RELEASE_BUNDLE)?]),
        )
        .await;

        let passed = check(
            VerifyMode::WhenPresent,
            &server,
            "houseabsolute/ubi",
            &release("v0.14.0", true),
            UBI_ASSET,
            UBI_ASSET_SHA256,
        )
        .await?;
        assert_eq!(passed, [github::RELEASE_ATTESTATION]);

        m.assert_async().await;
        Ok(())
    }

    // GitHub treats owner and repo names as case-insensitive, and the attestation has the name as
    // GitHub spells it, which may not be how the user typed it.
    #[test_log::test(tokio::test)]
    async fn release_attestation_passes_for_a_project_name_in_another_case() -> Result<()> {
        let mut server = Server::new_async().await;
        mock_attestations(
            &mut server,
            "HouseAbsolute/UBI",
            UBI_ASSET_SHA256,
            &json!([inline_entry("github", UBI_RELEASE_BUNDLE)?]),
        )
        .await;

        let passed = check(
            VerifyMode::WhenPresent,
            &server,
            "HouseAbsolute/UBI",
            &release("v0.14.0", true),
            UBI_ASSET,
            UBI_ASSET_SHA256,
        )
        .await?;
        assert_eq!(passed, [github::RELEASE_ATTESTATION]);
        Ok(())
    }

    #[test_log::test(tokio::test)]
    async fn release_attestation_for_another_tag_fails() -> Result<()> {
        let mut server = Server::new_async().await;
        mock_attestations(
            &mut server,
            "houseabsolute/ubi",
            UBI_ASSET_SHA256,
            &json!([inline_entry("github", UBI_RELEASE_BUNDLE)?]),
        )
        .await;

        let err = check(
            VerifyMode::WhenPresent,
            &server,
            "houseabsolute/ubi",
            &release("v0.13.0", true),
            UBI_ASSET,
            UBI_ASSET_SHA256,
        )
        .await
        .unwrap_err();
        assert_contains(&err, "is for the tag `v0.14.0`, not `v0.13.0`");
        Ok(())
    }

    // The tag in the release info is not signed, so a server could send the info and the
    // attestation for an older release when we ask for a newer one.
    #[test_log::test(tokio::test)]
    async fn release_attestation_for_a_tag_other_than_the_one_asked_for_fails() -> Result<()> {
        let mut server = Server::new_async().await;
        mock_attestations(
            &mut server,
            "houseabsolute/ubi",
            UBI_ASSET_SHA256,
            &json!([inline_entry("github", UBI_RELEASE_BUNDLE)?]),
        )
        .await;

        let err = check_with_forge(
            VerifyMode::WhenPresent,
            &forge(&server, "houseabsolute/ubi", Some("v0.14.1"))?,
            &release("v0.14.0", true),
            UBI_ASSET,
            UBI_ASSET_SHA256,
        )
        .await
        .unwrap_err();
        assert_contains(&err, "is for the tag `v0.14.0`, not `v0.14.1`");
        Ok(())
    }

    #[test_log::test(tokio::test)]
    async fn release_attestation_for_another_repo_fails() -> Result<()> {
        let mut server = Server::new_async().await;
        mock_attestations(
            &mut server,
            "houseabsolute/precious",
            UBI_ASSET_SHA256,
            &json!([inline_entry("github", UBI_RELEASE_BUNDLE)?]),
        )
        .await;

        let err = check(
            VerifyMode::WhenPresent,
            &server,
            "houseabsolute/precious",
            &release("v0.14.0", true),
            UBI_ASSET,
            UBI_ASSET_SHA256,
        )
        .await
        .unwrap_err();
        assert_contains(
            &err,
            "is for the repo `houseabsolute/ubi`, not `houseabsolute/precious`",
        );
        Ok(())
    }

    // The real API only returns attestations that list the digest we ask about. This is what
    // happens if a server returns one that does not.
    #[test_log::test(tokio::test)]
    async fn release_attestation_for_another_file_fails() -> Result<()> {
        let other_sha256 = UBI_ASSET_SHA256.replacen('f', "0", 1);
        let mut server = Server::new_async().await;
        mock_attestations(
            &mut server,
            "houseabsolute/ubi",
            &other_sha256,
            &json!([inline_entry("github", UBI_RELEASE_BUNDLE)?]),
        )
        .await;

        let err = check(
            VerifyMode::WhenPresent,
            &server,
            "houseabsolute/ubi",
            &release("v0.14.0", true),
            UBI_ASSET,
            &other_sha256,
        )
        .await
        .unwrap_err();
        assert_contains(
            &err,
            "the release attestation for `ubi-Linux-musl-x86_64.tar.gz` did not verify",
        );
        assert_contains(&err, "artifact does not match");
        Ok(())
    }

    #[test_log::test(tokio::test)]
    async fn a_changed_statement_fails() -> Result<()> {
        let mut bundle: serde_json::Value = serde_json::from_str(UBI_RELEASE_BUNDLE)?;
        let payload = bundle["dsseEnvelope"]["payload"]
            .as_str()
            .ok_or(anyhow!("the bundle has no payload"))?;
        // This makes the statement say what a check for v0.14.1 wants to hear. The digests in it
        // stay as they were, so the only thing wrong is that the signature no longer covers it.
        let statement = String::from_utf8(PayloadBytes::from_base64(payload)?.as_bytes().to_vec())?;
        let changed = statement.replace("v0.14.0", "v0.14.1");
        assert_ne!(statement, changed);
        bundle["dsseEnvelope"]["payload"] =
            PayloadBytes::new(changed.into_bytes()).to_base64().into();

        let mut server = Server::new_async().await;
        mock_attestations(
            &mut server,
            "houseabsolute/ubi",
            UBI_ASSET_SHA256,
            &json!([{ "initiator": "github", "bundle": bundle, "bundle_url": null }]),
        )
        .await;

        let err = check(
            VerifyMode::WhenPresent,
            &server,
            "houseabsolute/ubi",
            &release("v0.14.1", true),
            UBI_ASSET,
            UBI_ASSET_SHA256,
        )
        .await
        .unwrap_err();
        assert_contains(&err, "signature");
        Ok(())
    }

    // GitHub's own Sigstore instance has no transparency log, so the signed timestamp is the only
    // proof that the signature was made while the certificate was valid. A log entry from the
    // public instance must not stand in for it.
    #[rstest]
    #[case::and_nothing_else(false, "timestamp verification data")]
    #[case::but_a_log_entry(true, "unknown transparency log")]
    #[test_log::test(tokio::test)]
    async fn release_attestation_with_no_signed_timestamp_fails(
        #[case] with_a_log_entry: bool,
        #[case] expect: &str,
    ) -> Result<()> {
        let mut bundle: serde_json::Value = serde_json::from_str(UBI_RELEASE_BUNDLE)?;
        let material = bundle["verificationMaterial"]
            .as_object_mut()
            .ok_or(anyhow!("the bundle has no verification material"))?;
        assert!(material.remove("timestampVerificationData").is_some());
        if with_a_log_entry {
            let other: serde_json::Value = serde_json::from_str(GH_PROVENANCE_BUNDLE)?;
            let entries = other["verificationMaterial"]["tlogEntries"].clone();
            assert!(entries.as_array().is_some_and(|e| !e.is_empty()));
            material.insert("tlogEntries".to_string(), entries);
        }

        let mut server = Server::new_async().await;
        mock_attestations(
            &mut server,
            "houseabsolute/ubi",
            UBI_ASSET_SHA256,
            &json!([{ "initiator": "github", "bundle": bundle, "bundle_url": null }]),
        )
        .await;

        let err = check(
            VerifyMode::WhenPresent,
            &server,
            "houseabsolute/ubi",
            &release("v0.14.0", true),
            UBI_ASSET,
            UBI_ASSET_SHA256,
        )
        .await
        .unwrap_err();
        assert_contains(&err, expect);
        Ok(())
    }

    #[test_log::test(tokio::test)]
    async fn immutable_release_with_no_attestation_fails() -> Result<()> {
        let mut server = Server::new_async().await;
        mock_attestations(
            &mut server,
            "houseabsolute/ubi",
            UBI_ASSET_SHA256,
            &json!([]),
        )
        .await;

        let err = check(
            VerifyMode::WhenPresent,
            &server,
            "houseabsolute/ubi",
            &release("v0.14.0", true),
            UBI_ASSET,
            UBI_ASSET_SHA256,
        )
        .await
        .unwrap_err();
        assert_contains(&err, "this release is immutable");
        Ok(())
    }

    #[test_log::test(tokio::test)]
    async fn release_with_no_attestation_has_nothing_to_check() -> Result<()> {
        let mut server = Server::new_async().await;
        mock_attestations(
            &mut server,
            "houseabsolute/ubi",
            UBI_ASSET_SHA256,
            &json!([]),
        )
        .await;

        let passed = check(
            VerifyMode::WhenPresent,
            &server,
            "houseabsolute/ubi",
            &release("v0.12.0", false),
            UBI_ASSET,
            UBI_ASSET_SHA256,
        )
        .await?;
        assert_eq!(passed, [] as [&str; 0]);
        Ok(())
    }

    // GitHub sends a 404 for a repo that has no attestations at all.
    #[test_log::test(tokio::test)]
    async fn repo_with_no_attestations_has_nothing_to_check() -> Result<()> {
        let mut server = Server::new_async().await;
        let m = server
            .mock(
                "GET",
                format!("/repos/houseabsolute/ubi/attestations/sha256:{UBI_ASSET_SHA256}").as_str(),
            )
            .match_query(Matcher::Any)
            .with_status(404)
            .expect(1)
            .create_async()
            .await;

        let passed = check(
            VerifyMode::WhenPresent,
            &server,
            "houseabsolute/ubi",
            &release("v0.12.0", false),
            UBI_ASSET,
            UBI_ASSET_SHA256,
        )
        .await?;
        assert_eq!(passed, [] as [&str; 0]);

        m.assert_async().await;
        Ok(())
    }

    #[rstest]
    #[case::when_present_and_not_immutable(VerifyMode::WhenPresent, false, true)]
    #[case::when_present_and_immutable(VerifyMode::WhenPresent, true, false)]
    #[case::require_and_not_immutable(VerifyMode::Require, false, false)]
    #[test_log::test(tokio::test)]
    async fn failed_lookup(
        #[case] mode: VerifyMode,
        #[case] immutable: bool,
        #[case] expect_ok: bool,
    ) -> Result<()> {
        let mut server = Server::new_async().await;
        server
            .mock(
                "GET",
                format!("/repos/houseabsolute/ubi/attestations/sha256:{UBI_ASSET_SHA256}").as_str(),
            )
            .match_query(Matcher::Any)
            .with_status(403)
            .create_async()
            .await;

        let res = check(
            mode,
            &server,
            "houseabsolute/ubi",
            &release("v0.14.0", immutable),
            UBI_ASSET,
            UBI_ASSET_SHA256,
        )
        .await;
        if expect_ok {
            assert_eq!(res?, [] as [&str; 0]);
        } else {
            assert_contains(&res.unwrap_err(), "failed to look up the attestations");
        }
        Ok(())
    }

    #[test_log::test(tokio::test)]
    async fn attestations_on_a_later_page_are_checked() -> Result<()> {
        let mut server = Server::new_async().await;
        let path = format!("/repos/houseabsolute/ubi/attestations/sha256:{UBI_ASSET_SHA256}");
        let first = server
            .mock("GET", path.as_str())
            .match_query(Matcher::Exact("per_page=100".into()))
            .match_header("Authorization", Matcher::Exact(format!("Bearer {TOKEN}")))
            .with_status(200)
            .with_header(
                "Link",
                &format!(
                    r#"<{}{path}?per_page=100&after=abc>; rel="next""#,
                    server.url()
                ),
            )
            .with_body(json!({ "attestations": [] }).to_string())
            .expect(1)
            .create_async()
            .await;
        let second = server
            .mock("GET", path.as_str())
            .match_query(Matcher::Exact("per_page=100&after=abc".into()))
            .match_header("Authorization", Matcher::Exact(format!("Bearer {TOKEN}")))
            .with_status(200)
            .with_body(
                json!({ "attestations": [inline_entry("github", UBI_RELEASE_BUNDLE)?] })
                    .to_string(),
            )
            .expect(1)
            .create_async()
            .await;

        let passed = check(
            VerifyMode::WhenPresent,
            &server,
            "houseabsolute/ubi",
            &release("v0.14.0", true),
            UBI_ASSET,
            UBI_ASSET_SHA256,
        )
        .await?;
        assert_eq!(passed, [github::RELEASE_ATTESTATION]);

        first.assert_async().await;
        second.assert_async().await;
        Ok(())
    }

    // A bundle that we can't download is like a lookup that failed, unless another attestation
    // verifies. The link has an access token in its query, which must not end up in the error.
    #[rstest]
    #[case::alone(VerifyMode::WhenPresent, false, false, Some(&[][..]))]
    #[case::alone_and_immutable(VerifyMode::WhenPresent, true, false, None)]
    #[case::alone_and_required(VerifyMode::Require, false, false, None)]
    #[case::next_to_a_good_one(
        VerifyMode::WhenPresent,
        true,
        true,
        Some(&[github::RELEASE_ATTESTATION][..]),
    )]
    #[test_log::test(tokio::test)]
    async fn an_attestation_that_cannot_be_downloaded(
        #[case] mode: VerifyMode,
        #[case] immutable: bool,
        #[case] with_a_good_one: bool,
        #[case] expect: Option<&[&str]>,
    ) -> Result<()> {
        let mut server = Server::new_async().await;
        let bundle_url = format!("{}/bundles/gone.json.sn?sig=secret", server.url());
        let mut entries =
            vec![json!({ "initiator": "user", "bundle": null, "bundle_url": bundle_url })];
        if with_a_good_one {
            entries.push(inline_entry("github", UBI_RELEASE_BUNDLE)?);
        }
        mock_attestations(
            &mut server,
            "houseabsolute/ubi",
            UBI_ASSET_SHA256,
            &json!(entries),
        )
        .await;
        // The forge token is never sent for a bundle, even to the API's own host.
        let bundle = server
            .mock("GET", "/bundles/gone.json.sn")
            .match_query(Matcher::Any)
            .match_header("Authorization", Matcher::Missing)
            .with_status(410)
            .expect(1)
            .create_async()
            .await;

        let res = check(
            mode,
            &server,
            "houseabsolute/ubi",
            &release("v0.14.0", immutable),
            UBI_ASSET,
            UBI_ASSET_SHA256,
        )
        .await;
        if let Some(expect) = expect {
            assert_eq!(res?, expect);
        } else {
            let err = res.unwrap_err();
            assert_contains(&err, "failed to look up the attestations");
            assert_contains(&err, "/bundles/gone.json.sn: 410 Gone");
            assert!(!format!("{err:#}").contains("secret"), "{err:#}");
        }

        bundle.assert_async().await;
        Ok(())
    }

    // GitHub only links to the bundle in some responses. The link is to another host, which must
    // not get the forge token, and the file there is snappy data.
    #[test_log::test(tokio::test)]
    async fn provenance_attestation_from_a_bundle_url_passes() -> Result<()> {
        let mut server = Server::new_async().await;
        let mut bundle_url = Url::parse(&server.url())?.join("/bundles/1.json.sn?sig=secret")?;
        // Every mock server listens on 127.0.0.1, so this name makes the bundle's host differ from
        // the API's host.
        bundle_url.set_host(Some("localhost"))?;

        let list = mock_attestations(
            &mut server,
            "cli/cli",
            GH_ASSET_SHA256,
            &json!([{ "initiator": "user", "bundle": null, "bundle_url": bundle_url }]),
        )
        .await;
        let bundle = server
            .mock("GET", "/bundles/1.json.sn")
            .match_query(Matcher::UrlEncoded("sig".into(), "secret".into()))
            .match_header("Authorization", Matcher::Missing)
            .with_status(200)
            .with_body(snap::raw::Encoder::new().compress_vec(GH_PROVENANCE_BUNDLE.as_bytes())?)
            .expect(1)
            .create_async()
            .await;

        let passed = check(
            VerifyMode::WhenPresent,
            &server,
            "cli/cli",
            &release("v2.108.0", false),
            GH_ASSET,
            GH_ASSET_SHA256,
        )
        .await?;
        assert_eq!(passed, [github::PROVENANCE_ATTESTATION]);

        list.assert_async().await;
        bundle.assert_async().await;
        Ok(())
    }

    #[test_log::test(tokio::test)]
    async fn provenance_attestation_for_another_repo_fails() -> Result<()> {
        let mut server = Server::new_async().await;
        mock_attestations(
            &mut server,
            "someone/cli",
            GH_ASSET_SHA256,
            &json!([inline_entry("user", GH_PROVENANCE_BUNDLE)?]),
        )
        .await;

        let err = check(
            VerifyMode::WhenPresent,
            &server,
            "someone/cli",
            &release("v2.108.0", false),
            GH_ASSET,
            GH_ASSET_SHA256,
        )
        .await
        .unwrap_err();
        assert_contains(
            &err,
            "is for a build of `https://github.com/cli/cli`, not `https://github.com/someone/cli`",
        );
        Ok(())
    }

    // GitHub finds attestations by the digest of a file, so a file from an older release still has
    // its attestation when someone puts it into a newer release. An attestation from a CI run for
    // a tag must only count for the release with that tag.
    #[rstest]
    #[case::same_tag(Some("v2.20.7"), None, true)]
    #[case::another_tag(Some("v2.20.8"), None, false)]
    // The tag that the forge gives for a release is not signed, so the tag that the caller asked
    // for wins.
    #[case::asked_for_the_same_tag(Some("v2.20.8"), Some("v2.20.7"), true)]
    #[case::asked_for_another_tag(Some("v2.20.7"), Some("v2.20.8"), false)]
    // With no tag to compare with, the repo is all we can check.
    #[case::no_tag_known(None, None, true)]
    #[test_log::test(tokio::test)]
    async fn provenance_attestation_from_a_ci_run_for_a_tag(
        #[case] release_tag: Option<&str>,
        #[case] requested_tag: Option<&str>,
        #[case] expect_pass: bool,
    ) -> Result<()> {
        let mut server = Server::new_async().await;
        mock_attestations(
            &mut server,
            "goreleaser/goreleaser",
            GORELEASER_ASSET_SHA256,
            &json!([inline_entry("user", GORELEASER_PROVENANCE_BUNDLE)?]),
        )
        .await;

        let release = ReleaseInfo {
            tag: release_tag.map(String::from),
            immutable: false,
            assets: vec![],
        };
        let passed = check_with_forge(
            VerifyMode::WhenPresent,
            &forge(&server, "goreleaser/goreleaser", requested_tag)?,
            &release,
            GORELEASER_ASSET,
            GORELEASER_ASSET_SHA256,
        )
        .await?;
        if expect_pass {
            assert_eq!(passed, [github::PROVENANCE_ATTESTATION]);
        } else {
            assert_eq!(passed, [] as [&str; 0]);
        }
        Ok(())
    }

    // The repo is checked before the tag. An attestation from a build of another repo is a
    // failure, whichever tag it was for, and must not turn into a warning.
    #[test_log::test(tokio::test)]
    async fn provenance_attestation_for_another_repo_and_another_tag_fails() -> Result<()> {
        let mut server = Server::new_async().await;
        mock_attestations(
            &mut server,
            "someone/goreleaser",
            GORELEASER_ASSET_SHA256,
            &json!([inline_entry("user", GORELEASER_PROVENANCE_BUNDLE)?]),
        )
        .await;

        let err = check(
            VerifyMode::WhenPresent,
            &server,
            "someone/goreleaser",
            &release("v2.20.8", false),
            GORELEASER_ASSET,
            GORELEASER_ASSET_SHA256,
        )
        .await
        .unwrap_err();
        assert_contains(
            &err,
            "is for a build of `https://github.com/goreleaser/goreleaser`, not \
             `https://github.com/someone/goreleaser`",
        );
        Ok(())
    }

    // The GitHub CLI makes its attestations in a CI run for a branch. One of those names no tag,
    // so it counts for any release.
    #[test_log::test(tokio::test)]
    async fn provenance_attestation_from_a_ci_run_for_a_branch_passes_for_any_tag() -> Result<()> {
        let mut server = Server::new_async().await;
        mock_attestations(
            &mut server,
            "cli/cli",
            GH_ASSET_SHA256,
            &json!([inline_entry("user", GH_PROVENANCE_BUNDLE)?]),
        )
        .await;

        let passed = check(
            VerifyMode::WhenPresent,
            &server,
            "cli/cli",
            &release("v2.109.0", false),
            GH_ASSET,
            GH_ASSET_SHA256,
        )
        .await?;
        assert_eq!(passed, [github::PROVENANCE_ATTESTATION]);
        Ok(())
    }

    // An attestation for another tag is not a failure, but it must not hide one.
    #[test_log::test(tokio::test)]
    async fn bad_attestation_beside_one_for_another_tag_fails() -> Result<()> {
        let mut bad: serde_json::Value = serde_json::from_str(GORELEASER_PROVENANCE_BUNDLE)?;
        bad["dsseEnvelope"]["signatures"][0]["sig"] = "AAAA".into();

        let mut server = Server::new_async().await;
        mock_attestations(
            &mut server,
            "goreleaser/goreleaser",
            GORELEASER_ASSET_SHA256,
            &json!([
                inline_entry("user", GORELEASER_PROVENANCE_BUNDLE)?,
                { "initiator": "user", "bundle": bad, "bundle_url": null },
            ]),
        )
        .await;

        let err = check(
            VerifyMode::WhenPresent,
            &server,
            "goreleaser/goreleaser",
            &release("v2.20.8", false),
            GORELEASER_ASSET,
            GORELEASER_ASSET_SHA256,
        )
        .await
        .unwrap_err();
        assert_contains(
            &err,
            "the build provenance attestation for `goreleaser_Linux_x86_64.tar.gz` did not verify",
        );
        Ok(())
    }

    // One attestation that verifies is enough, since a workflow that runs twice makes two. But
    // when a file has attestations and none of them verifies, that is a failure.
    #[test_log::test(tokio::test)]
    async fn one_good_attestation_among_bad_ones_passes() -> Result<()> {
        let mut bad: serde_json::Value = serde_json::from_str(GH_PROVENANCE_BUNDLE)?;
        bad["dsseEnvelope"]["signatures"][0]["sig"] = "AAAA".into();

        let mut server = Server::new_async().await;
        mock_attestations(
            &mut server,
            "cli/cli",
            GH_ASSET_SHA256,
            &json!([
                { "initiator": "user", "bundle": bad, "bundle_url": null },
                inline_entry("user", GH_PROVENANCE_BUNDLE)?,
            ]),
        )
        .await;

        let passed = check(
            VerifyMode::WhenPresent,
            &server,
            "cli/cli",
            &release("v2.108.0", false),
            GH_ASSET,
            GH_ASSET_SHA256,
        )
        .await?;
        assert_eq!(passed, [github::PROVENANCE_ATTESTATION]);
        Ok(())
    }

    #[rstest]
    #[case::when_present(VerifyMode::WhenPresent, true)]
    #[case::require(VerifyMode::Require, false)]
    #[case::skip(VerifyMode::Skip, true)]
    #[test_log::test(tokio::test)]
    async fn a_forge_with_nothing_to_check(
        #[case] mode: VerifyMode,
        #[case] expect_ok: bool,
    ) -> Result<()> {
        let forge = ForgeType::GitLab.new_forge("owner/project".to_string(), None, None, None)?;
        let file = NamedTempFile::new()?;

        let res = verifier(mode, &forge, &Client::new())
            .verify_download(
                Some(&release("v1.0.0", false)),
                "project.tar.gz",
                file.path(),
            )
            .await;
        if expect_ok {
            res?;
        } else {
            let err = res.unwrap_err();
            assert_contains(&err, "a signed attestation is required");
            assert_contains(&err, "--no-verify");
        }
        Ok(())
    }

    // `--no-verify` can't be passed with a cosign signer, so the way out that the error names has
    // to say so.
    #[test_log::test(tokio::test)]
    async fn error_with_a_cosign_signer_says_how_to_skip_the_checks() -> Result<()> {
        let forge = ForgeType::GitLab.new_forge("owner/project".to_string(), None, None, None)?;
        let file = NamedTempFile::new()?;
        let signer = CosignSigner::new("someone@example[.]com", "https://accounts.google.com")?;
        let client = Client::new();
        let mut verifier = verifier(VerifyMode::WhenPresent, &forge, &client);
        verifier.cosign_signer = Some(&signer);

        let err = verifier
            .verify_download(
                Some(&release("v1.0.0", false)),
                "project.tar.gz",
                file.path(),
            )
            .await
            .unwrap_err();
        assert_contains(
            &err,
            "the release has no cosign bundle for `project.tar.gz`",
        );
        assert_contains(
            &err,
            "stop setting the cosign identity and issuer, and set skip_verification (--no-verify)",
        );
        Ok(())
    }

    // The file does not exist and the release is immutable, so this fails if it tries to check
    // anything.
    #[test_log::test(tokio::test)]
    async fn skip_checks_nothing() -> Result<()> {
        let forge = ForgeType::GitHub.new_forge("owner/project".to_string(), None, None, None)?;
        verifier(VerifyMode::Skip, &forge, &Client::new())
            .verify_download(
                Some(&release("v1.0.0", true)),
                "project.tar.gz",
                Path::new("/no/such/file"),
            )
            .await
    }

    #[rstest]
    #[case::when_present_with_none(VerifyMode::WhenPresent, &[], true)]
    #[case::require_with_none(VerifyMode::Require, &[], false)]
    #[case::require_with_one(VerifyMode::Require, &[github::PROVENANCE_ATTESTATION], true)]
    fn require_a_pass(
        #[case] mode: VerifyMode,
        #[case] passed: &[&'static str],
        #[case] expect_ok: bool,
    ) {
        let res = super::require_a_pass(mode, "project.tar.gz", passed.to_vec());
        assert_eq!(res.is_ok(), expect_ok);
    }

    #[rstest]
    #[case(VerifyMode::WhenPresent, &[], false)]
    #[case(VerifyMode::WhenPresent, &["release attestation"], false)]
    #[case(VerifyMode::Require, &[], true)]
    #[case(VerifyMode::Require, &["release attestation"], false)]
    fn still_need_a_pass(#[case] mode: VerifyMode, #[case] passed: &[&str], #[case] expect: bool) {
        assert_eq!(super::still_need_a_pass(mode, passed), expect);
    }

    #[rstest]
    #[case(&["a"], "a")]
    #[case(&["a", "b"], "a and b")]
    #[case(&["a", "b", "c"], "a, b, and c")]
    fn join_list(#[case] items: &[&str], #[case] expect: &str) {
        assert_eq!(super::join_list(items), expect);
    }

    #[test]
    fn sha256_hex_of_file() -> Result<()> {
        let mut file = NamedTempFile::new()?;
        file.write_all(b"abc")?;
        file.flush()?;

        // This is the test vector for "abc" from the SHA-2 standard.
        assert_eq!(
            super::sha256_hex_of_file(file.path())?,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        );
        Ok(())
    }

    // This one needs the network. It shows that the refresh through TUF works with our own HTTP
    // client and TLS setup on each target where CI runs the tests, and that it is what makes a
    // recent bundle from GitHub verify. The TUF server is only served over `https`, so there is
    // nothing to test when the crate is built with no TLS backend.
    #[cfg(any(
        feature = "rustls-tls",
        feature = "native-tls",
        feature = "native-tls-vendored"
    ))]
    #[test_log::test(tokio::test)]
    async fn release_attestation_passes_with_the_trust_root_from_tuf() -> Result<()> {
        let mut server = Server::new_async().await;
        mock_attestations(
            &mut server,
            "houseabsolute/ubi",
            UBI_ASSET_SHA256,
            &json!([inline_entry("github", UBI_RELEASE_BUNDLE)?]),
        )
        .await;

        let forge = forge(&server, "houseabsolute/ubi", None)?;
        let passed = check_github(
            VerifyMode::WhenPresent,
            &forge,
            &Client::new(),
            &mut TrustRoots::new(),
            &release("v0.14.0", true),
            UBI_ASSET,
            UBI_ASSET_SHA256,
        )
        .await?;
        assert_eq!(passed, [github::RELEASE_ATTESTATION]);
        Ok(())
    }

    // Runs the GitHub checks against the mock server with trust roots that need no network.
    async fn check(
        mode: VerifyMode,
        server: &ServerGuard,
        project: &str,
        release: &ReleaseInfo,
        asset_name: &str,
        sha256_hex: &str,
    ) -> Result<Vec<&'static str>> {
        check_with_forge(
            mode,
            &forge(server, project, None)?,
            release,
            asset_name,
            sha256_hex,
        )
        .await
    }

    async fn check_with_forge(
        mode: VerifyMode,
        forge: &Forge,
        release: &ReleaseInfo,
        asset_name: &str,
        sha256_hex: &str,
    ) -> Result<Vec<&'static str>> {
        let mut roots = TrustRoots::with_roots(
            TrustedRoot::from_json(GITHUB_TRUSTED_ROOT)?,
            TrustedRoot::from_embedded(SigstoreInstance::PublicGood)?,
        );
        check_github(
            mode,
            forge,
            &Client::new(),
            &mut roots,
            release,
            asset_name,
            sha256_hex,
        )
        .await
    }

    fn forge(server: &ServerGuard, project: &str, tag: Option<&str>) -> Result<Forge> {
        ForgeType::GitHub.new_forge(
            project.to_string(),
            tag.map(String::from),
            Some(server.url()),
            Some(TOKEN.to_string()),
        )
    }

    // Every request to the attestations API has to carry the forge token.
    async fn mock_attestations(
        server: &mut ServerGuard,
        project: &str,
        sha256_hex: &str,
        attestations: &serde_json::Value,
    ) -> Mock {
        server
            .mock(
                "GET",
                format!("/repos/{project}/attestations/sha256:{sha256_hex}").as_str(),
            )
            .match_query(Matcher::UrlEncoded("per_page".into(), "100".into()))
            .match_header("Authorization", Matcher::Exact(format!("Bearer {TOKEN}")))
            .with_status(200)
            .with_body(json!({ "attestations": attestations }).to_string())
            .expect(1)
            .create_async()
            .await
    }

    fn inline_entry(initiator: &str, bundle_json: &str) -> Result<serde_json::Value> {
        let bundle: serde_json::Value = serde_json::from_str(bundle_json)?;
        Ok(json!({ "initiator": initiator, "bundle": bundle, "bundle_url": null }))
    }

    fn release(tag: &str, immutable: bool) -> ReleaseInfo {
        ReleaseInfo {
            tag: Some(tag.to_string()),
            immutable,
            assets: vec![],
        }
    }

    fn verifier<'a>(mode: VerifyMode, forge: &'a Forge, client: &'a Client) -> Verifier<'a> {
        Verifier {
            mode,
            forge,
            client,
            cosign_signer: None,
            send_token_to_asset_links: false,
        }
    }

    fn assert_contains(err: &anyhow::Error, expect: &str) {
        let msg = format!("{err:#}");
        assert!(msg.contains(expect), "`{msg}` does not contain `{expect}`");
    }
}
