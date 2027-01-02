# Attestation and Signature Verification

Design for checking signed attestations and signatures on the release assets that `ubi` installs.

## Goal

Before `ubi` installs a file, it checks any signed proof that the forge or the release offers for
that file. A check that fails stops the install.

## Decisions

These were made on 2027-01-01.

- Verification is on by default. `ubi` checks whatever signed material a release offers. When there
  is nothing signed to check, it carries on without an error.
- Only cryptographic checks are in scope. Plain checksum files and the digest in the GitHub release
  API are not checked on their own. They only repeat what the forge already told us, and a broken
  download shows up as a corrupt file anyway.

## What Each Forge Offers

| Forge                    | Signed checks `ubi` can do                                           |
| ------------------------ | -------------------------------------------------------------------- |
| GitHub                   | Release attestations, build provenance attestations, cosign bundles  |
| GitLab                   | Cosign bundles in the release                                        |
| Forgejo and Codeberg     | Cosign bundles in the release                                        |
| GitHub Enterprise Server | Cosign bundles in the release (it has no attestation API as of 3.23) |

Facts that the design depends on, checked against the live APIs on 2027-01-01:

- GitHub serves attestations at `GET /repos/{owner}/{repo}/attestations/sha256:{hex}`. For a public
  repo this works without a token and costs one request from the API rate limit. For a repo that has
  attestations but none for the digest, it returns 200 and an empty list. For a repo with no
  attestations at all, it returns 404.
- Each entry has `bundle`, `bundle_url`, and `initiator`. The inline `bundle` is `null` in some
  responses and is removed in API version `2026-03-10`, so `ubi` uses it when it is there and
  `bundle_url` when it is not. That URL is on another host (Azure blob storage), is valid for about
  an hour, and returns a raw snappy block that holds the bundle JSON.
- Every bundle is a Sigstore bundle, version 0.3, with a DSSE envelope around an in-toto statement.
- A release attestation exists for an immutable release. The release JSON has an `immutable` field.
  GitHub signs it itself, with its own CA and an RFC 3161 timestamp, and with no transparency log
  entry. Its predicate type is `https://in-toto.io/attestation/release/v0.2`, its certificate SAN is
  `https://dotcom.releases.github.com`, and its `initiator` is `github`. The statement lists every
  asset by name and SHA-256, and the predicate has `repository` and `tag`.
- A build provenance attestation comes from a workflow that runs `actions/attest`, or the older
  `actions/attest-build-provenance`. Its predicate type is `https://slsa.dev/provenance/v1` and its
  `initiator` is `user`. For a public repo it is signed by the public Sigstore instance and has a
  Rekor entry. For a private repo it is signed by GitHub's own instance, with a signed timestamp and
  no Rekor entry.
- GitLab has an attestation API, but it is an experiment, it is only in the Ultimate tier, it is
  behind a feature flag that is off by default, and it only covers job artifacts. Release links are
  not covered.
- Forgejo has no attestations and no digest for release attachments.

## Behavior

### Default

1. `ubi` picks an asset and downloads it as it does now. Then it computes the SHA-256 of the
   download.
2. It collects every signed check that applies (see "The Checks" below).
3. If any check fails, the install fails. The downloaded file is never unpacked.
4. If at least one check passes, and none fails, the install carries on. `ubi` logs what it checked
   at the info level.
5. If there is nothing to check, the install carries on. `ubi` logs that at the debug level.

A release that GitHub marks as immutable must have a release attestation. If the lookup finds none,
that is a failure, not "nothing to check". Otherwise someone could swap an asset and get past the
check by not having an attestation for the new file.

The default does not catch a swapped asset on a release that is not immutable. The lookup is by the
digest of the download, so a swapped file has no attestations, and that looks the same as a project
that never made any. GitHub's `immutable` flag is also not signed. Only `--require-attestation`
closes this gap.

If the attestation lookup itself fails, for example because of the rate limit, then:

- For an immutable release, or with `--require-attestation`, the install fails.
- Otherwise `ubi` logs a warning and carries on.

An attestation that `ubi` can't download or parse counts as a failed lookup, unless another
attestation for the file verifies. Then `ubi` logs a warning about the one it could not read.

### `--require-attestation`

The install fails unless at least one signed check passes. A cosign bundle counts. This is for
people who know that a project signs its releases and want a missing signature to be an error.

### `--no-verify`

`ubi` skips all checks and makes no extra requests. This is the way out when a check is broken, for
example when the trust root can't be refreshed on a network with no access to the TUF servers.

### `--self-upgrade`

This requires an attestation, as with `--require-attestation`. The releases of `ubi` have been
immutable since v0.13.0, so each one has a release attestation. `--no-verify` can be passed with
`--self-upgrade`, and turns the check off. Without that, someone whose network can't reach the TUF
servers would have no way to upgrade this way.

### Other modes

- `--url`: no checks in the first version. `--require-attestation` conflicts with `--url`.
- A custom `--api-base-url` with the GitHub forge type: no attestation lookup, since GitHub
  Enterprise Server has no attestation API. Cosign bundles are still checked.
- `--min-age-days`: no change. The checks use the tag of the release that was picked.

## The Checks

All Sigstore checks verify the certificate chain against a trust root, the signature on the DSSE
envelope or the file, and the proof of when the signature was made. For the public Sigstore instance
that is a Rekor entry and an SCT. For GitHub's own instance it is an RFC 3161 signed timestamp. A
release attestation always comes from GitHub's instance. For a build provenance attestation, `ubi`
uses the public instance when the bundle has a Rekor entry, and GitHub's when it has none. A bundle
is fully checked against the root of the instance that was picked, so one that lies about this does
not verify.

### GitHub release attestation

Runs when the forge is GitHub with the default API URL. `ubi` looks at every attestation whose
signed statement has the release predicate type. One must pass all of these:

- It chains to GitHub's trust root and has a valid signed timestamp.
- The certificate SAN is `https://dotcom.releases.github.com`.
- The predicate's `repository` is the project, compared without regard to case.
- The predicate's `tag` is the tag the user asked for. When they asked for none, it is the tag of
  the picked release, which comes from the unsigned release info.
- The statement has a subject whose SHA-256 is the hash of the download.

### GitHub build provenance

Runs in the same case, from the same lookup response. `ubi` looks at every attestation whose signed
statement has the SLSA provenance v1 predicate type. If there are none, this check does not apply.
If there are some, one must pass all of these:

- It chains to the trust root for its instance, with the proof that instance uses.
- The certificate's OIDC issuer extension is `https://token.actions.githubusercontent.com`.
- The certificate's source repository URI extension is `https://github.com/{owner}/{repo}`, compared
  without regard to case.
- The statement has a subject whose SHA-256 is the hash of the download.

An attestation that passes all of these can still be for another release. GitHub finds attestations
by the hash of the file, so a file from an older release keeps its attestation when someone puts it
into a newer one. So when the certificate's source repository ref extension is `refs/tags/{tag}`,
the tag has to be the one the user asked for, or the tag of the release when they asked for none. An
attestation for another tag is neither a pass nor a failure. It gets a warning when no other build
provenance attestation passes, unless the release attestation passed, since that one names the tag.
It is not a failure because a project can fill a release from a run for another tag, and because
failing would add nothing. Someone who can put an old file into a release can also pick a file with
no attestation. An attestation from a run for a branch names no tag, so there is nothing to compare.

This differs from `gh attestation verify --repo` in one way. `gh` also wants the SAN, which names
the workflow file that signed, to be in the same repo. Many projects sign from a reusable workflow
in another repo, so that rule would fail their installs. `ubi` does not check the SAN by default. A
later `--signer-workflow` flag can pin it.

### Cosign bundle in the release

Runs on every forge. `ubi` looks in the release's asset list for these, in this order:

1. `{asset}.sigstore.json`, a bundle that signs the asset.
2. A signed checksum file, which is how goreleaser does it. That is a file named `SHA256SUMS`,
   `SHA256SUMS.txt`, or any name that ends with `checksums.txt`, with a `{that name}.sigstore.json`
   next to it. `ubi` verifies the bundle against the checksum file, then looks for a line in the
   checksum file that lists the asset. A checksum file with no bundle is ignored.

The first one that passes is enough, and `ubi` does not fetch the rest. A bundle that is no use, or
that can't be downloaded, does not stop `ubi` from looking at the others. At most five signed
checksum files are looked at.

The bundle for a checksum file is verified against the whole file. The bundle for the asset is
verified against the asset's SHA-256, since an asset can be very big. When the library says that a
SHA-256 is not enough for the bundle, `ubi` reads the whole asset and verifies against that. This is
what lets it check a signature made with a key like P-384 or Ed25519.

A bundle only means something when `ubi` knows which signer to expect:

| Case                                             | Expected signer                                                                        |
| ------------------------------------------------ | -------------------------------------------------------------------------------------- |
| `--cosign-identity` and `--cosign-issuer` passed | Those, on any forge. The identity is a regex that has to match the whole SAN           |
| GitHub, default API URL                          | Issuer `https://token.actions.githubusercontent.com`, source repository is the project |
| gitlab.com                                       | Issuer `https://gitlab.com`, SAN starts with `https://gitlab.com/{project}//`          |
| Anything else                                    | None                                                                                   |

The signers for github.com and gitlab.com are a guess. A real project shows why it can only be a
guess. The releases of cosign itself are signed with a Google service account, not in a workflow of
its repo. So the rules depend on whether the user told `ubi` who signs:

- **A bundle that `ubi` looks at and that does not verify is always a failure.** That covers a
  bundle for a file with another digest, a signature that does not match, and a certificate that
  does not chain to the public Sigstore root. It is what a swapped asset looks like when its bundle
  was left in place.
- **A signed checksum file from a signer that `ubi` accepts, which lists the asset with another
  SHA-256, is always a failure.**
- **A bundle that verifies but is not from the guessed signer is a warning.** The same goes for a
  forge where there is no guess. The warning shows the signer that was found and names the two
  flags. The signature does not count as a check, so with `--require-attestation` it is not enough.
  Failing here would protect no one, since someone who could swap an asset could also delete its
  bundle, and it would break the install of every project that signs in a way `ubi` did not guess.
- **With the flags, the user expects a signature.** The install fails unless the release has a
  bundle from that signer that covers the asset. One such bundle is enough, and bundles from other
  signers do not matter. When there is none, the error says why each bundle that was found did not
  count.
- **The checks stop at the first pass.** So a bundle that would fail is only a failure when `ubi`
  gets to it before another one passes.
- **A signature from a CI run for a tag only counts for that tag.** Sigstore puts the ref that a CI
  job ran for in the certificate. When it is `refs/tags/{tag}`, the tag has to be the one the user
  asked for, or the tag of the release when they asked for none. A signature for another tag is
  treated like one from an unknown signer. It gets a warning and does not count, and with the flags
  it is one of the reasons in the error. This is what the signed files of an older release look like
  when someone puts them into a newer one. A signed checksum file is read before the tag is
  compared, so one from the right signer that lists the asset with another digest is still a
  failure. A certificate with a branch ref, or with no ref, names no tag, so there is nothing to
  compare.
- A bundle that was signed with a key has no certificate, so there is no signer to check. It gets a
  warning. With the flags it does not count.
- A file with the name of a bundle that does not parse as a Sigstore bundle, like one in the format
  that cosign 2 wrote, gets a warning. With the flags it does not count.
- A signed checksum file that does not list the asset, or lists it with a hash that is not 64 hex
  characters long, gives nothing to check. It gets a warning. With the flags it does not count.
- A bundle or checksum file that can't be downloaded only matters when no other bundle passes. Then
  it is a failure with the flags, and with `--require-attestation` when no other check has passed.
  Otherwise it is a warning.

The bundle and the checksum file are release assets, so the forge token goes to them by the same
rules as the download of the asset itself, including `--send-token-to-asset-links`.

## Trust Roots

`ubi` first uses the trust roots built into `sigstore-verify`, one for the public Sigstore instance
and one for GitHub's. When a bundle fails to verify against the built-in root, `ubi` fetches the
current `trusted_root.json` through TUF (`tuf-repo-cdn.sigstore.dev` or `tuf-repo.github.com`) with
its own `reqwest` client, and tries once more. The TUF metadata is checked against the root keys
built into the crate.

For GitHub's instance, the TUF fetch will be the usual path and not a rare one. GitHub rotates its
signing CA a few times a year, and the built-in root lags behind. The build spike showed this. The
root in `sigstore-verify` 0.18.0, from 2026-12-03, has no entry for the CA that GitHub started to
use on 2026-11-20, so it can't verify the attestation for the v0.14.0 release of `ubi`. The root
from TUF can.

The first version keeps nothing on disk, since `ubi` has no cache directory today. That means a few
small requests to the TUF server on each install that needs the refresh. A cache is worth a second
look in phase 2, now that we know the refresh is the common case for GitHub.

The TUF client docs say to set timeouts on the HTTP client, so that a bad mirror can't hang the
fetch. The `reqwest` client that `ubi` builds has none, so the fetch uses its own client with one.

When the fetch fails, `ubi` logs a warning, and the error for the check that then fails says that
the built-in root may be too old and why the fetch failed.

This has to ship in the same release that turns checks on by default. Without it, release
attestations would fail to verify most of the time.

## Library API

- A new cargo feature on the `ubi` crate, `attestations`, on by default. It turns on
  `sigstore-verify` with its `aws-lc-rs` and `tuf` features, plus `snap` and `sha2`. With the
  feature off, nothing is checked, and `require_attestation` makes `build` return an error.
- New `UbiBuilder` methods: `require_attestation()`, `skip_verification()`, `cosign_identity(&str)`,
  and `cosign_issuer(&str)`.
- `sigstore-verify` needs Rust 1.86. The crates have no `rust-version` today.
- With `native-tls` and `attestations` together, the build still includes `aws-lc-rs`, because
  `sigstore-verify` uses it for its crypto.

## CLI

| Flag                    | Env var                   |
| ----------------------- | ------------------------- |
| `--require-attestation` | `UBI_REQUIRE_ATTESTATION` |
| `--no-verify`           | `UBI_NO_VERIFY`           |
| `--cosign-identity`     | `UBI_COSIGN_IDENTITY`     |
| `--cosign-issuer`       | `UBI_COSIGN_ISSUER`       |

- `--require-attestation` and `--no-verify` conflict with each other.
- `--require-attestation` conflicts with `--url`.
- `--cosign-identity` and `--cosign-issuer` must be passed together. They conflict with `--url` and
  `--no-verify`.
- All four conflict with `--completion`. All but `--no-verify` conflict with `--self-upgrade`.

## Why `sigstore-verify`

`sigstore-verify` 0.18 is from the `sigstore/sigstore-rust` project. mise and cargo-binstall both
use it now.

- It verifies v0.3 DSSE bundles with either a Rekor entry or an RFC 3161 timestamp. This was tested
  against fixtures of both kinds, with no network.
- Its `verify` call is sync and takes bytes, so `ubi` does all the HTTP with its own client and its
  own token rules.
- It adds 37 packages to `Cargo.lock`, all pure Rust. There is no second `reqwest`, no `ring`, and
  no OpenSSL.
- `sigstore` (sigstore-rs) can't verify signed timestamps, needs exactly one log entry, and adds
  about 60 crates.
- `sigstore-verification` is archived and adds about 220 crates, with a second `reqwest`.
- Writing our own verifier is not realistic. The verify stack in `sigstore-rust` is about 20,000
  lines.

The crate is before 1.0 and its API breaks often, so the version is pinned to one minor release.

## Code Changes

- `ubi/src/forge.rs`: `Release` also reads `tag_name` and `immutable`. `fetch_assets` and
  `fetch_assets_with_min_age` return the tag, the immutable flag, and the whole asset list, not just
  the list.
- `ubi/src/ubi.rs`: `asset_and_release()` returns the release info next to the picked asset.
  `install_binary` calls the verifier between the download and the install.
- `ubi/src/verify.rs` (new): hashes the download, decides which checks apply, runs them, and turns
  the results into one outcome using the rules in "Behavior".
- `ubi/src/verify/github.rs` (new): the attestation lookup, the `bundle_url` fetch with snappy
  decoding, and the two GitHub policies. The lookup goes to the API with the token. The `bundle_url`
  fetch never sends the token, has a timeout, and stops reading at a size limit, since an unsigned
  response picks the host.
- `ubi/src/verify/cosign.rs` (new): finds bundle assets, parses checksum files, and holds the
  expected signer rules.
- `ubi/src/verify/http.rs` (new): the timeout and the size limit for the small signed files.
- `ubi/src/verify/trust_root.rs` (new): the built-in roots and the TUF refresh.
- `ubi/src/picker.rs`: a test that a `.sigstore.json` file is never picked as the asset to install.
- `ubi/src/builder.rs`, `ubi-cli/src/main.rs`: the new options and their conflicts.
- `ubi/Cargo.toml`, `Cargo.toml`: the feature and the new dependencies.
- `.github/workflows/ci.yml`: the `library-features` job also builds with `attestations` as the only
  feature. Its build with `rustls-tls` as the only feature covers `attestations` being off.
- `.github/workflows/ci.yml`: a new `attest-release` job makes a build provenance attestation for
  the release archives with `actions/attest`. It is apart from the other jobs so that no other job
  can store an attestation, and the release job waits for it.
- `README.md`, `ubi/src/lib.rs`, `Changes.md`: docs.

## Phases

1. **Spike.** Add `sigstore-verify` behind the feature with a small real check, and build it for
   every target in the CI matrix. If a target fails, the choices are to turn the feature off for
   that target or to look again at the crate.
2. **GitHub attestations.** The release info plumbing, the download hash, the lookup, both GitHub
   checks, the trust root refresh, `--require-attestation`, `--no-verify`, and the `--self-upgrade`
   rule. This is the first version that can ship.
3. **Cosign bundles.** The bundle lookup on every forge, signed checksum files, the expected signer
   rules, `--cosign-identity`, and `--cosign-issuer`.
4. **Our own releases and the docs.** Add build provenance to the release workflow, so that `ubi`
   releases have both kinds of attestation. Write the README section and the `Changes.md` entries.

## Testing

- Unit tests use real bundles saved as fixtures, served through `mockito`: a release attestation, a
  public build provenance attestation, and a cosign bundle. A bundle is checked as of the time it
  was signed, so a fixture stays valid for as long as the trust root keeps the old CA.
- Every check gets failing cases: the wrong hash, the wrong repo, the wrong tag, a changed payload,
  the wrong predicate type, a bundle from another repo, and the wrong signer.
- Tests for the rules: an immutable release with no attestation fails, a lookup error warns or fails
  as described, `--require-attestation` with nothing to check fails, and `--no-verify` makes no
  requests.
- Tests that the token goes to the attestation API and not to the `bundle_url` host.
- Integration tests in `ubi-cli/tests/ubi.rs` against real projects: one with an immutable release,
  one with build provenance, and one with a goreleaser signed checksum file.

## Risks

- `sigstore-verify` may not build on every target `ubi` ships for. Phase 1 exists to find out.
- The TUF feature needs `tokio` with its `fs` feature. `ubi` only gets `tokio` through `reqwest`
  today.
- Each GitHub install makes one more API request. Without a token that halves the number of installs
  per hour, from 60 to 30.
- On by default means a bug in a check can block installs. `--no-verify` is the way out, and the
  error messages should name it.
- A build provenance attestation from a private repo has not been tested, only read about. No test
  runs the code path for one, since there is no bundle to use as a fixture.
- A bundle that verifies against the built-in root never causes a refresh. The built-in root for
  GitHub lists a CA with no end date that the root from TUF has since retired. So a retired CA stays
  trusted until `sigstore-verify` is updated. Fetching the root on every install would fix this at
  the cost of a few more requests each time.
- Both GitHub checks compare repo names. After a repo is renamed, someone who still uses the old
  name gets a failure, since GitHub redirects the API requests but the attestation has the new name.
  The error says to use the new name.
- The checks do not compare the name of the asset with the subject names in the statement, only the
  digest. Someone who controls the API responses could serve one signed asset of a release under the
  name of another.
- A cosign signature that names no tag is not tied to a release. That covers a signature from a
  person or a service account, and one from a CI run for a branch. Someone who can change a release
  can put back a signed file from an older one, with its bundle or its signed checksum file, and the
  check passes. A bundle for the asset itself is not tied to a file name either.
- The tag check can turn away a good release. A project whose release workflow runs for one tag and
  fills a release with another tag, like a `stable` or `v1` release, gets a warning on every
  install. The install fails with the cosign flags, and with `--require-attestation` when no other
  check passes.
- Without `--tag`, the tag to compare with comes from the forge, which is not signed. Someone who
  can change releases can make an older release the latest one, and its signatures match its tag.
- A build provenance attestation from a CI run for a branch is not tied to a release either, since
  it names no tag. The GitHub CLI signs this way. Only the release attestation of an immutable
  release always names the tag.
- Without the cosign flags, deleting a bundle from a release turns the check off.
- A bundle from a private Sigstore instance does not verify against the public root, so it blocks
  the install until the user passes `--no-verify`.
- A checksum file does not say which hash it uses. A line with 64 hex characters is taken as
  SHA-256, so a signed file of SHA3-256 or BLAKE2s hashes fails the install.
- A line in a checksum file matches the asset by the last part of its path, so `linux/tool` and
  `windows/tool` both count as `tool`. The download only has to match one of them.
- Any bundle named `{asset}.sigstore.json` from the expected signer counts, including one that holds
  an in-toto attestation of any kind, as long as the asset's SHA-256 is one of its subjects. A
  statement that only has SHA-512 subjects fails the install.
- The fields of a bundle that say how it was signed are not themselves signed. Someone who can
  change a release can edit a bundle so that it looks key-signed, which gets a warning, or so that
  `ubi` has to read the whole asset into memory to check it. Neither gets a swapped file past a
  check that would have caught it, since that person could also delete the bundle.
- With the default features, a self-upgrade needs the TUF fetch to work most of the time. On a
  network that blocks it, the user has to pass `--no-verify`.

## Left Out

- GitLab attestations. They can be added when the feature leaves the experiment stage and covers
  release assets.
- GHE.com tenants, which use a different issuer and trust root.
- Checks in `--url` mode.
- `--signer-workflow` and similar flags to pin the workflow that signed.
- minisign, GPG, `*.into.jsonl` files from `slsa-github-generator`, and the old cosign layout of
  `.sig` plus `.pem` files.
- A cache for TUF metadata.
