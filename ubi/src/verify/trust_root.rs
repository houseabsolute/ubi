use crate::builder::reqwest_client;
use anyhow::{anyhow, Context, Result};
use log::{debug, warn};
use sigstore_verify::{
    trust_root::{SigstoreInstance, TrustedRoot, TufConfig},
    types::{Artifact, Bundle},
    VerificationPolicy, VerificationResult,
};
use std::time::Duration;

// The TUF client docs say to set a timeout, so that a server that sends its answer very slowly
// can't hang the fetch. The files are small, so this is generous.
const TUF_TIMEOUT: Duration = Duration::from_secs(30);

// The trust roots we verify bundles against. A trust root lists the CAs, timestamp authorities, and
// transparency logs of one Sigstore instance, with the dates each one was in use.
//
// We start with the roots built into `sigstore-verify`. Those go stale, since an instance adds a
// new CA from time to time, and GitHub's does so a few times a year. So when a bundle fails in a
// way that a stale root would explain, we fetch the current root through TUF and try once more.
// The TUF metadata is checked against root keys that are built into the crate, so the fetch does
// not add anyone new to trust. We keep nothing on disk, since `ubi` has no cache directory.
pub(crate) struct TrustRoots {
    github: Option<Root>,
    public_good: Option<Root>,
}

struct Root {
    trusted: TrustedRoot,
    // True when there is no point in fetching this root again.
    is_current: bool,
    // Why the fetch failed, if it did. For GitHub the built-in root is too old most of the time, so
    // a failed fetch is the likely cause of what fails next, and the user has to be told about it.
    fetch_error: Option<String>,
}

impl TrustRoots {
    pub(crate) fn new() -> Self {
        TrustRoots {
            github: None,
            public_good: None,
        }
    }

    // For tests, so that they don't need the network and don't depend on what the built-in roots
    // hold.
    #[cfg(test)]
    pub(crate) fn with_roots(github: TrustedRoot, public_good: TrustedRoot) -> Self {
        TrustRoots {
            github: Some(Root {
                trusted: github,
                is_current: true,
                fetch_error: None,
            }),
            public_good: Some(Root {
                trusted: public_good,
                is_current: true,
                fetch_error: None,
            }),
        }
    }

    pub(crate) async fn verify(
        &mut self,
        instance: SigstoreInstance,
        artifact: impl Into<Artifact<'_>> + Copy,
        bundle: &Bundle,
        policy: &VerificationPolicy,
    ) -> Result<VerificationResult> {
        let slot = self.slot(instance);
        if slot.is_none() {
            *slot = Some(Root {
                trusted: TrustedRoot::from_embedded(instance)?,
                is_current: false,
                fetch_error: None,
            });
        }
        let current = slot.as_mut().expect("we just filled this in");

        let err = match sigstore_verify::verify(artifact, bundle, policy, &current.trusted) {
            Ok(result) => return Ok(result),
            Err(e) => e,
        };
        if !could_be_a_stale_root(&err) {
            return Err(err.into());
        }

        if !current.is_current {
            debug!(
                "the bundle did not verify with the built-in trust root ({err}), so we are \
                 fetching the current one",
            );
            // A failed fetch is not worth repeating for each bundle we look at.
            current.is_current = true;
            match fetch_root(instance).await {
                Ok(root) => {
                    current.trusted = root;
                    return Ok(sigstore_verify::verify(
                        artifact,
                        bundle,
                        policy,
                        &current.trusted,
                    )?);
                }
                Err(fetch_err) => {
                    warn!("Could not fetch the current trust root: {fetch_err:#}");
                    current.fetch_error = Some(format!("{fetch_err:#}"));
                }
            }
        }

        match &current.fetch_error {
            Some(fetch_err) => Err(anyhow!(err).context(format!(
                "the trust root that is built into ubi may be too old, and fetching the current \
                 one failed: {fetch_err}",
            ))),
            None => Err(err.into()),
        }
    }

    fn slot(&mut self, instance: SigstoreInstance) -> &mut Option<Root> {
        if matches!(instance, SigstoreInstance::GitHub) {
            &mut self.github
        } else {
            &mut self.public_good
        }
    }
}

// A root that is too old has no entry for the CA, timestamp authority, or log that the bundle
// uses, so those are the checks that fail. Anything else, like a digest that doesn't match, would
// fail the same way with a newer root.
fn could_be_a_stale_root(err: &sigstore_verify::Error) -> bool {
    matches!(
        err,
        sigstore_verify::Error::Certificate(_)
            | sigstore_verify::Error::Timestamp(_)
            | sigstore_verify::Error::TransparencyLog(_)
    )
}

async fn fetch_root(instance: SigstoreInstance) -> Result<TrustedRoot> {
    let client = reqwest_client(Some(TUF_TIMEOUT))?;
    let config = TufConfig::for_instance(instance)
        .with_http_client(client)
        .without_cache();
    TrustedRoot::from_tuf(config)
        .await
        .context("failed to fetch the trust root through TUF")
}
