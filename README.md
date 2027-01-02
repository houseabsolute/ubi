# The Universal Binary Installer Library and CLI Tool

When I say "universal", I mean it downloads binaries from GitHub, GitLab, or Forgejo releases.

When I say "binary", I mean it handles single-file executables like those created by most Go and
Rust projects.

When I say "installer", I mean it plops the binary wherever you tell it to.

And finally, when I say "UBI", I don't mean
"[universal basic income](https://en.wikipedia.org/wiki/Universal_basic_income)", but that'd be nice
too.

## Should You Use This Tool?

If you want to manage _per-project_ tooling, I strongly recommend using
[`mise`](https://mise.jdx.dev/) instead of `ubi`. But if you just want a simple tool for globally
installing tools like [`ripgrep`](https://github.com/burntsushi/ripgrep) or
[`go-grip`](https://github.com/chrishrb/go-grip), then `ubi` is a good choice.

## Using UBI as a Library

```
[dependencies]
ubi = "x.y.z"
```

See the [`ubi` docs on docs.rs](https://docs.rs/ubi/latest/ubi/) for more details.

## Installing the CLI Tool

You can install the CLI tool by hand by downloading the latest
[release from the releases page](https://github.com/houseabsolute/ubi/releases).

The releases of `ubi` are signed in two ways, and you can check a file that you downloaded with the
[GitHub CLI](https://cli.github.com/):

- Every release since v0.13.0 is an
  [immutable release](https://docs.github.com/en/code-security/supply-chain-security/understanding-your-software-supply-chain/immutable-releases),
  so GitHub has signed an attestation that lists the files in it. This shows that the file is the
  one that was in the release when it was published.
- Every release after v0.14.0 also has a build provenance attestation for each archive. This shows
  that the archive was built by the release workflow in this repo.

```
# Checks the release attestation. Use the tag of the release you downloaded from.
gh release verify-asset v0.14.0 ubi-Linux-musl-x86_64.tar.gz --repo houseabsolute/ubi
# Checks the build provenance attestation. This fails for a file from v0.14.0 or older, since
# those have none.
gh attestation verify ubi-Linux-musl-x86_64.tar.gz --repo houseabsolute/ubi
```

There are also bootstrap installer scripts that provide a half-assed implementation of `ubi`:

### Linux, macOS, FreeBSD, and NetBSD

```
curl --silent --location \
    https://raw.githubusercontent.com/houseabsolute/ubi/master/bootstrap/bootstrap-ubi.sh |
    sh
```

If you run this as a non-root user, it will install `ubi` into `$HOME/bin`. If run as root, it
installs it into `/usr/local/bin`. The script does not create the install directory, so it must
already exist. If it doesn't, the script exits with an error. To create `$HOME/bin`, run
`mkdir -p "$HOME/bin"`.

#### Environment Variable Parameters

The bootstrap script supports several environment variables as parameters.

| Variable              | Description                                                                                                                                                                                                                                                                                               |
| --------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `TARGET`              | The directory in which to install `ubi`. Defaults to `$HOME/bin` for non-root users and `/usr/local/bin` for root. This directory must already exist.                                                                                                                                                     |
| `TAG`                 | The `ubi` version tag to download. Defaults to the latest release.                                                                                                                                                                                                                                        |
| `FILENAME`            | The name of the [release file asset](https://github.com/houseabsolute/ubi/releases) to download. This skips the platform detection and just downloads the file with this name. Use this if the bootstrap script fails to detect your platform (but please consider submitting a PR to fix the detection). |
| `UBI_DEBUG_BOOTSTRAP` | If this is set to any non-empty value, the script prints each command before it runs it. Use this to debug problems with the script.                                                                                                                                                                      |

To set these variables, you can either set them in the environment before running the script, or you
can set them on the command line. Note that you need to set them on the _right_ side of the pipe.
For example, to install a specific version of `ubi` using the `TAG` env var:

```
curl --silent --location \
    https://raw.githubusercontent.com/houseabsolute/ubi/master/bootstrap/bootstrap-ubi.sh |
    TAG=v0.0.15 sh
```

### Windows

```
powershell -exec bypass -c "Invoke-WebRequest -URI 'https://raw.githubusercontent.com/houseabsolute/ubi/master/bootstrap/bootstrap-ubi.ps1' -UseBasicParsing | Invoke-Expression"
```

You can run this from a command or the Powershell command line. This will install `ubi.exe` into the
current directory.

## How to Use It

The `ubi` CLI tool takes the following command line flags:

| Key                                       | Env Var                         | Type             | Required?                                                                     | Description                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| ----------------------------------------- | ------------------------------- | ---------------- | ----------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `-p`, `--project <project>`               | `UBI_PROJECT`                   | string           | no (but you must pass this, `--url`, `--self-upgrade`, or `--completion`)     | The project you want to install, like houseabsolute/precious or https://github.com/houseabsolute/precious. You cannot pass this with the `--url` flag.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `-t`, `--tag <tag>`                       | `UBI_TAG`                       | string           | no                                                                            | The tag to download. Defaults to the latest release. This is only valid if you also pass `--project`. You cannot pass this with `--url` or `--min-age-days`.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `-u`, `--url <url>`                       | `UBI_URL`                       | string           | no (but you must pass this, `--project`, `--self-upgrade`, or `--completion`) | The url of the file to download. This can be provided instead of a project or tag. This will not look up releases with the forge site's API, so you never hit its API limits. With this flag, you only need to set a token env var for a private repo. You cannot pass `--project`, `--tag`, `--min-age-days`, or `--send-token-to-asset-links` with this flag. If the URL has fewer than two path segments, you must also pass `--exe` or `--extract-all`, since ubi can't guess the executable name from it. This can also be a GitHub API asset URL, like `https://api.github.com/repos/owner/repo/releases/assets/12345`. For GitHub Enterprise, also pass `--api-base-url`. |
| `-i`, `--in <in>`                         | `UBI_IN`                        | string           | no                                                                            | The directory in which the binary should be placed. Defaults to `./bin`.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| `-e`, `--exe <exe>`                       | `UBI_EXE`                       | string           | no                                                                            | The name of the executable to look for in an archive file. By default this is the same as the project name, so for houseabsolute/precious we look for `precious` or `precious.exe`. When running on Windows the `.exe` suffix will be added, as needed. Unless you pass `--rename-exe`, this is also the name the executable is installed as, including when the release file is a bare or compressed executable. This does not change which release file is downloaded. You cannot pass `--extract-all` when this is set.                                                                                                                                                       |
| `-m`, `--matching <matching>`             | `UBI_MATCHING`                  | string           | no                                                                            | A string that will be matched against the release filename when there are multiple matching files for your OS/arch. For example, there may be multiple releases for an OS/arch that differ by compiler (MSVC vs. gcc) or linked libc (glibc vs. musl). Note that this will be ignored if there is only one matching release filename for your OS/arch.                                                                                                                                                                                                                                                                                                                           |
| `-r`, `--matching-regex <matching-regex>` | `UBI_MATCHING_REGEX`            | string           | no                                                                            | A regular expression string that will be matched against release filenames before matching against your OS/arch. If the pattern yields a single match, that release will be selected. If no matches are found, this will result in an error.                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `--min-age-days <min-age-days>`           | `UBI_MIN_AGE_DAYS`              | positive integer | no                                                                            | Minimum age in days for releases. Only releases at least this many days old will be installed. This is useful for mitigating supply chain attacks. It's especially useful for projects that use GitHub's immutable releases feature. This can only be passed with `--project` or `--self-upgrade`. You cannot pass this with `--tag` or `--url`.                                                                                                                                                                                                                                                                                                                                 |
| `--rename-exe <rename-exe-to>`            | `UBI_RENAME_EXE`                | string           | no                                                                            | The name to use for the executable after it is unpacked. By default this is the same as the name of the file passed for the `--exe` flag. If that flag isn't passed, this is the same as the name of the project. Note that when set, this name is used as-is, so on Windows, `.exe` will not be appended to the name given. You cannot pass `--extract-all` when this is set.                                                                                                                                                                                                                                                                                                   |
| `--extract-all`                           | `UBI_EXTRACT_ALL`               | boolean          | no                                                                            | Pass this to tell `ubi` to extract all files from the archive. By default `ubi` will only extract an executable from an archive file. But if this is true, it will simply unpack the archive file. If all of the contents of the archive file share a top-level directory, that directory will be removed during unpacking. In other words, if an archive contains `./project/some-file` and `./project/docs.md`, it will extract them as `some-file` and `docs.md`. You cannot pass `--exe` or `--rename-exe` when this is set.                                                                                                                                                 |
| `--forge <forge>`                         | `UBI_FORGE`                     | enum (string)    | no                                                                            | The forge to use. If this isn't set, then the value of `--project` or `--url` will be checked for codeberg.org (Forgejo) or gitlab.com (GitLab). If this contains any other domain _or_ if it does not have a domain at all, then the default is GitHub. \[possible values: `forgejo`, `github`, `gitlab`\]                                                                                                                                                                                                                                                                                                                                                                      |
| `--api-base-url <api-base-url>`           | `UBI_API_BASE_URL`              | string           | no                                                                            | The base URL for the forge site's API. This is useful for testing or if you want to operate against an Enterprise version of GitHub or GitLab. This should be the full URL to the root of the API, such as `https://github.my-corp.example.com/api/v3` for GitHub Enterprise or `https://gitlab.my-corp.example.com/api/v4` for GitLab. If the forge lives under a path, like `https://my-corp.example.com/gitlab/api/v4`, then `ubi` strips that path from a project URL or `--url` on the same host before it looks for the project name.                                                                                                                                      |
| `--send-token-to-asset-links`             | `UBI_SEND_TOKEN_TO_ASSET_LINKS` | boolean          | no                                                                            | Send the forge token with a release asset download even when the asset's link points to another host. By default, the token only goes to the forge's own API and project URLs. Use this for a self-hosted GitLab or Forgejo server whose asset links use its external URL when you reach its API at another URL, like an internal host name. Only use this with a forge and project you trust, since anyone who can edit a release can point its asset links at any host. This includes plain `http` links, where anyone on the network path can read the token. You cannot pass `--url` with this flag.                                                                         |
| `--require-attestation`                   | `UBI_REQUIRE_ATTESTATION`       | boolean          | no                                                                            | Fail unless the release asset has a signed attestation or a cosign signature that verifies. By default, `ubi` checks any of these that it finds for a release asset, and one that does not verify stops the install, but it is not an error when there is nothing to check. Use this when you know that a project signs its releases. See [Verifying Signed Attestations](#verifying-signed-attestations) for details. You cannot pass `--no-verify` or `--url` with this flag.                                                                                                                                                                                                  |
| `--no-verify`                             | `UBI_NO_VERIFY`                 | boolean          | no                                                                            | Install without checking any signed attestations or signatures. Use this when a check can't work, for example on a network that can't reach the servers that `ubi` gets the current trust roots from. You can pass this with `--self-upgrade`. You cannot pass `--require-attestation`, `--cosign-identity`, or `--cosign-issuer` with this flag.                                                                                                                                                                                                                                                                                                                                |
| `--cosign-identity <regex>`               | `UBI_COSIGN_IDENTITY`           | string           | no                                                                            | The identity that signs this project's releases with [cosign](https://github.com/sigstore/cosign), as a regex that has to match the whole identity. For a release signed in CI this is the URL of the workflow, and for a person or a service account it is an email address. With this, the install fails unless the release has a cosign bundle from this signer for the file. Without it, `ubi` accepts a signature from the project's own CI on github.com or gitlab.com, and only warns about any other signer. See [Cosign Signatures](#cosign-signatures) for details. You must pass `--cosign-issuer` too. You cannot pass `--no-verify` or `--url` with this flag.      |
| `--cosign-issuer <url>`                   | `UBI_COSIGN_ISSUER`             | string           | no                                                                            | The issuer of the identity that signs this project's releases with cosign. This is the URL of the service that the signer logged in with, like `https://token.actions.githubusercontent.com` for GitHub Actions. It has to match exactly. You must pass `--cosign-identity` too. You cannot pass `--no-verify` or `--url` with this flag.                                                                                                                                                                                                                                                                                                                                        |
| `--color <color>`                         | `UBI_COLOR`                     | enum (string)    | no                                                                            | When to colorize output. The default, `auto`, colorizes output when stderr is a terminal and the `NO_COLOR` environment variable is not set. Setting `NO_COLOR` to the empty string or to `0` is treated as not setting it at all. \[possible values: `auto`, `always`, `never`\]                                                                                                                                                                                                                                                                                                                                                                                                |
| `--self-upgrade`                          |                                 | boolean          | no (but you must pass this, `--project`, `--url`, or `--completion`)          | Use ubi to upgrade to the latest version of ubi. The `--api-base-url`, `--cosign-identity`, `--cosign-issuer`, `--exe`, `--extract-all`, `--forge`, `--in`, `--matching`, `--matching-regex`, `--project`, `--rename-exe`, `--require-attestation`, `--send-token-to-asset-links`, `--tag`, and `--url` args cannot be passed with this flag, and setting one of their env vars is an error too. You can pass `--min-age-days` or set `UBI_MIN_AGE_DAYS`, and you can pass `--no-verify` or set `UBI_NO_VERIFY`.                                                                                                                                                                 |
| `--completion <shell>`                    |                                 | enum (string)    | no (but you must pass this, `--project`, `--url`, or `--self-upgrade`)        | Print the completion script for the given shell, which is one of `bash`, `carapace`, `elvish`, `fish`, `nushell`, `powershell`, or `zsh`. You cannot pass `--self-upgrade` or any flag that chooses what to install or where with this flag. The `UBI_*` env vars are ignored with this flag.                                                                                                                                                                                                                                                                                                                                                                                    |
| `-v`, `--verbose`                         |                                 | boolean          | no                                                                            | Enable verbose output.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `-d`, `--debug`                           |                                 | boolean          | no                                                                            | Enable debugging output.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| `-q`, `--quiet`                           |                                 | boolean          | no                                                                            | Suppresses most output.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `-h`, `--help`                            |                                 | boolean          | no                                                                            | Print help.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `-V`, `--version`                         |                                 | boolean          | no                                                                            | Print version.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |

### Setting Flags with Environment Variables

Every flag with an entry in the `Env Var` column above can be set through that environment variable
instead of on the command line. There are three rules worth knowing:

- A flag passed on the command line always wins over the corresponding environment variable.
- An environment variable set to the empty string is treated as if it were not set at all. This
  makes it easy to conditionally override a default in a script:

  ```sh
  UBI_TAG=$MY_TAG ubi --project houseabsolute/precious
  ```

  If `$MY_TAG` is empty, this installs the latest release, exactly as if `--tag` had not been
  passed.

- Values from environment variables are subject to the same conflict rules as the flags themselves.
  If you export `UBI_URL` in your shell profile, then running `ubi --project houseabsolute/precious`
  is an error, because `--url` and `--project` cannot be combined.

Note that `--self-upgrade`, `--completion`, and the `--verbose`, `--debug`, and `--quiet` flags
cannot be set through environment variables.

`ubi` also honors the [`NO_COLOR`](https://no-color.org/) environment variable. Under the default
`--color auto`, setting `NO_COLOR` disables colorized output. Setting it to the empty string or to
`0` is treated as not setting it at all, so color is left enabled. Passing `--color always` or
`--color never` overrides `NO_COLOR` entirely.

Also note that `--self-upgrade` conflicts with `--api-base-url`, `--cosign-identity`,
`--cosign-issuer`, `--exe`, `--extract-all`, `--forge`, `--in`, `--matching`, `--matching-regex`,
`--project`, `--rename-exe`, `--require-attestation`, `--send-token-to-asset-links`, `--tag`, and
`--url`, so if any of the corresponding environment variables are set in your shell,
`ubi --self-upgrade` will fail with a conflict error. If you have one of these set in your shell
profile, unset it for the duration of the command:

```sh
env -u UBI_PROJECT -u UBI_IN ubi --self-upgrade
```

The `--completion` flag is different. It ignores all of the `UBI_*` environment variables, so you
can run it from a shell profile that sets them.

## Shell Completion

Run `ubi --completion <shell>` to print a completion script for your shell. The shell is one of
`bash`, `carapace`, `elvish`, `fish`, `nushell`, `powershell`, or `zsh`. How you load the script
depends on your shell. For example:

```sh
# bash, in ~/.bashrc
source <(ubi --completion bash)

# zsh, in ~/.zshrc, after the line that runs compinit
source <(ubi --completion zsh)

# fish, in ~/.config/fish/config.fish
ubi --completion fish | source
```

## Using a Forge Token

You can set a token for GitHub in the `GITHUB_TOKEN` environment variable. For GitLab, you can
either use `CI_JOB_TOKEN` or `GITLAB_TOKEN`. The former is set in GitLab CI automatically, and it
will be preferred if both are set. For Codeberg/Forgejo, you can either use `CODEBERG_TOKEN` or
`FORGEJO_TOKEN`.

If a token environment variable is set, then this will be used for all API calls. This is required
to download releases for a private project. If you are running `ubi` against GitHub in a CI
environment that runs jobs frequently, you may also need this, as GitHub has a very low rate limit
for anonymous API requests.

However, you can also use the `--url` option to bypass the forge site API by providing the download
link directly.

By default, the token is only sent to the forge's own sites, like `api.github.com` and `github.com`,
and never to any other host. This applies to `--url` and to release assets that link to another
site. If you use `--url` with a private repo on GitHub Enterprise or a self-hosted forge, also pass
`--api-base-url` for that server, so that `ubi` knows it can send the token there. When you pass
`--api-base-url`, the token is only sent to that URL's host, and not to the public forge site.

A self-hosted GitLab or Forgejo server builds its asset links from its own external URL. If you
reach its API at another URL, like an internal host name or another port, the token is not sent with
those downloads, so a private asset fails to download. Pass `--send-token-to-asset-links` to send
the token to every asset link the forge gives `ubi`. Only do this for a forge and project you trust,
since anyone who can edit a release can point its asset links at any host. This includes plain
`http` links, where anyone on the network path can read the token.

## Verifying Signed Attestations

Before `ubi` installs from a release asset, it checks any signed attestation or signature it can
find for that asset. An attestation is a signed statement about a file, which names the file by its
SHA-256 digest. `ubi` checks the signature, who signed it, and what it says. If one of these does
not verify, `ubi` stops and installs nothing.

There are two kinds of check. For a project on github.com, `ubi` asks GitHub for the attestations
for the file, which this section is about. On every forge, it looks in the release for a signature
made with cosign, which [Cosign Signatures](#cosign-signatures) is about.

GitHub has two kinds of attestation:

- **Release attestations.** GitHub signs one of these itself for every
  [immutable release](https://docs.github.com/en/code-security/supply-chain-security/understanding-your-software-supply-chain/immutable-releases).
  It lists every asset in the release, and says which repo and tag the release is for. `ubi` checks
  that GitHub signed it, and that it is for the project and tag you are installing from. This shows
  that the file you downloaded is the one that was in the release when it was published.
- **Build provenance attestations.** A project makes these in a GitHub Actions workflow, with the
  [`actions/attest`](https://github.com/actions/attest) action, or with the older
  [`actions/attest-build-provenance`](https://github.com/actions/attest-build-provenance) action.
  `ubi` checks that the attestation was signed for a workflow run in the project's own repo. This
  shows that the file was built by the project's CI, and not built somewhere else and then uploaded.
  When that workflow ran for a tag, the tag has to be the tag of the release you are installing
  from, or the tag you passed with `--tag`. An attestation for another tag does not count as a
  check, and `ubi` prints a warning unless the release attestation verified. This is what the file
  of an older release looks like when someone puts it into a newer one. An attestation from a run
  for a branch names no tag, so it counts for any release.

Most projects have neither of these, so by default it is not an error when there is nothing to
check. There are two cases where it is:

- GitHub says that a release is immutable, but there is no release attestation for the asset.
- You pass `--require-attestation`. Then the install fails unless at least one attestation or cosign
  signature verifies.

The default has a limit that you should know about. `ubi` looks up attestations by the digest of the
file it downloaded. If someone swaps a file on a release that is not immutable, the new file has no
attestations, and to `ubi` that looks the same as a project that never made any. So the default only
protects you when the release is immutable. If you know that a project has attestations for its
releases, pass `--require-attestation`, so that a file without one is an error.

Looking up attestations takes one more request to the GitHub API for each install. If that request
fails, for example because you hit the API rate limit, `ubi` prints a warning and carries on. But
for an immutable release, or with `--require-attestation`, it stops.

To check a signature, `ubi` needs to know which signing keys GitHub and Sigstore use. This set of
keys is called a trust root, and it changes a few times a year. `ubi` has one built in, and when
that one is too old, it fetches the current one from `tuf-repo.github.com` or
`tuf-repo-cdn.sigstore.dev`. What it fetches is itself signed, and `ubi` checks that too. The
built-in one for GitHub is too old most of the time, so a network that blocks these hosts makes the
check fail for an immutable release. `ubi` prints a warning when the fetch fails.

`ubi` does not check GitHub attestations in these cases:

- With `--url`, since `ubi` does not ask the forge about the release at all. Nothing is checked for
  these installs.
- For GitLab and Forgejo, which have no attestations for release assets.
- For GitHub Enterprise Server, which has no attestation API, and for GitHub Enterprise Cloud with
  data residency (`ghe.com`).

In the last two cases, `ubi` still checks cosign signatures.

If a check fails and you are sure that the release is fine, you can pass `--no-verify` to install
without any checks.

### Cosign Signatures

`ubi` also checks signatures made with [cosign](https://github.com/sigstore/cosign), on every forge.
It looks in the release for one of these:

- A cosign bundle for the asset itself. This is a file with the name of the asset and
  `.sigstore.json` at the end, like `project-linux-amd64.tar.gz.sigstore.json`.
- A checksum file that has a bundle of its own, which is how [goreleaser](https://goreleaser.com/)
  signs a release. The checksum file is named `SHA256SUMS` or `SHA256SUMS.txt`, or has a name that
  ends with `checksums.txt`, in upper or lower case. Its bundle has the same name with
  `.sigstore.json` at the end. `ubi` checks the signature on the checksum file, and then checks that
  the file lists the asset with the SHA-256 of the download. A checksum file with no bundle is not
  signed, so `ubi` ignores it.

A signature shows that someone signed the file, and anyone can get a certificate to sign with. So a
signature only means something when `ubi` knows who should have made it:

- For a project on github.com, `ubi` accepts a signature made in a GitHub Actions workflow run for
  the project's own repo.
- For a project on gitlab.com, it accepts a signature made in a CI job of the project.
- For any other signer, you have to say who it is with `--cosign-identity` and `--cosign-issuer`.
  This is the case for a project that signs its releases by hand or in another CI system, and for
  any project on a forge that someone hosts themselves.

When a release has a bundle from a signer that `ubi` can't confirm, `ubi` prints a warning and
carries on. The signature does not count as a check, so with `--require-attestation` it is not
enough. The warning shows the identity and issuer that signed, which you can pass to the two flags
once you know that they are right. Get them from the project's own docs where you can, since the
bundle is the thing you are trying to check.

`--cosign-identity` is a regex, and it has to match the whole identity in the signing certificate.
`--cosign-issuer` has to match exactly. For example, cosign signs its own releases with a Google
service account:

```sh
ubi --project sigstore/cosign \
    --cosign-identity 'keyless@projectsigstore\.iam\.gserviceaccount\.com' \
    --cosign-issuer https://accounts.google.com
```

When you pass these flags, you are telling `ubi` to expect a signature. The install then fails
unless the release has a bundle from that signer that covers the asset. A release can have bundles
from other signers too, and `ubi` only needs one from the signer you named.

A signature that was made in a CI run for a tag says which tag that was. `ubi` then checks that it
is the tag of the release you are installing from, or the tag you passed with `--tag`. A signature
for another tag does not count as a check, and `ubi` prints a warning. This is what it looks like
when someone puts the signed files of an older release into a newer one. With
`--require-attestation`, the install then fails unless another check passes. With the two cosign
flags, it fails unless another bundle from that signer passes.

This also turns away a release that a project fills from a CI run for another tag, like a `stable`
or `v1` release that gets the files of each new version. To install from one of those with the
cosign flags, you have to pass `--no-verify`.

`ubi` stops at the first bundle that passes, so it may not read every bundle in a release. Some
things that it finds on the way stop the install whoever the signer is, since they mean that the
release does not match what was signed:

- The bundle for the asset is for a file with another digest.
- The signature on a checksum file does not verify.
- A signed checksum file from a signer that `ubi` accepts lists the asset with another digest.
- A bundle was signed with a certificate that is not from the public Sigstore service. `ubi` can't
  tell a certificate from a private Sigstore service apart from a forged one. If a project signs
  with a private service, you have to pass `--no-verify` to install from it.

Some bundles give `ubi` nothing to check. It carries on past those, and prints a warning when no
other bundle passes:

- A bundle that was signed with a key and not with a certificate, since `ubi` has no way to know
  which key is the right one.
- A file with the name of a bundle that is in another format, like the one that older versions of
  cosign wrote.

`ubi` does not look at the `.sig` and `.pem` files that cosign can write.

A cosign signature has limits that you should know about:

- Without `--cosign-identity` and `--cosign-issuer`, it is not an error when a release has no
  bundle. So someone who can change a release can swap a file and delete its bundle, and `ubi`
  installs the file. Pass the two flags, or `--require-attestation`, for a project that you know
  signs its releases.
- A signature that names no tag only shows that the signer signed this file at some point. That is
  the case for a signature from a person or a service account, and for one from a CI run for a
  branch. It does not show that the file belongs to this release. Someone who can change a release
  could put back a file from an older release, with the bundle that was made for it, and the check
  passes. A bundle for the asset itself does not name the file either, so any file from that signer
  passes under any name. For a project on github.com, an immutable release closes this gap, since
  its release attestation names the tag.
- Without `--tag`, `ubi` installs from the release that the forge says is the latest one, and
  compares signatures with that release's tag. Someone who can change releases could make an older
  release the latest one, and its signatures match its own tag. Pass `--tag` to say which release
  you want.

## Installed Executable Naming

If you pass `--rename-exe`, the executable is installed with exactly that name. No extension is
added to it, not even `.exe` on Windows.

Otherwise, the installed name is the `--exe` value if you passed one, or the project name if you
didn't. This is the same whether the release is an archive file, a compressed executable, or a bare
executable. So if a tarball for `houseabsolute/precious` contains `precious-linux-amd64`, it is
installed as `precious`.

If the file has one of these extensions for an executable or script, that extension is kept:

- `.AppImage`
- `.bash`
- `.bat`
- `.cjs`
- `.cmd`
- `.exe`
- `.fish`
- `.jar`
- `.js`
- `.ksh`
- `.lua`
- `.mjs`
- `.phar`
- `.php`
- `.pl`
- `.ps1`
- `.py`
- `.pyz`
- `.rb`
- `.sh`
- `.tcl`
- `.vbs`
- `.zsh`

For example, a file named `tool-linux.py` from a project named `tool` is installed as `tool.py`.
This only applies to bare files and files in an archive. For a compressed file like
`tool-linux.py.gz`, `ubi` only looks at the `.gz` extension, so it is installed as `tool`. On
Windows, if there is no extension to keep, `.exe` is added, unless the name already ends in `.bat`,
`.cmd`, `.exe`, or `.vbs`. If the name already ends in one of the extensions above and `ubi` adds a
different one, the new extension replaces the old one. For example, `--exe tool.exe` with a file
named `tool.bat` installs `tool.bat`.

Using the project name instead of the file's own name makes sense because many projects put the
version or platform in their file names. For example, `rust-analyzer` provides releases as
compressed executables with names like `rust-analyzer-x86_64-apple-darwin` and
`rust-analyzer-x86_64-unknown-linux-musl`, so installing these as `rust-analyzer` seems like better
behavior.

## How `ubi` Finds the Right Release Artifact

<!-- prettier-ignore-start -->
> [!WARNING]
> Note that the exact set of steps that `ubi` follows to find a release artifacts is not considered
> part of the API, and may change in any future release.
<!-- prettier-ignore-end -->

If you work on a project and you'd like to make sure that `ubi` can install it, please see
[my blog post, Naming Your Binary Executable Releases](https://blog.urth.org/2023/04/16/naming-your-binary-executable-releases/)
for more details.

When `ubi` looks at the release assets (downloadable files) for a project, it tries to find the
"right" asset for the platform it's running on. The matching logic currently works like this:

First it filters out assets with extensions it doesn't recognize. Right now this is anything that
doesn't match one of the following:

- `.7z`
- `.AppImage` (Linux only)
- `.bat` (Windows only)
- `.bz2`
- `.bz`
- `.exe` (Windows only)
- `.gz`
- `.jar`
- `.phar`
- `.py`
- `.pyz`
- `.sh`
- `.tar.bz2`
- `.tar.bz`
- `.tar.gz`
- `.tar.xz`
- `.tar.zst`
- `.tar`
- `.tbz`
- `.tgz`
- `.txz`
- `.tzst`
- `.xz`
- `.zip`
- `.zst`
- No extension

It tries to be careful about what constitutes an extension. It's common for release filenames to
include a dot (`.`) in the filename before something that's _not_ intended as an extension, for
example `some-tool.linux.amd64` or `some-tools-linux-x86-64-1.3.5.tar.gz`.

If, after filtering for extensions, there's only one asset, it will try to install this one, on the
assumption that this project releases assets which are not platform-specific (like a shell script)
_or_ that this project only releases for one platform and you're running `ubi` on that platform.

If there are multiple matching assets, it will first filter them based on your platform. It does
this in several stages:

- First it filters based on your OS, which is something like Linux, macOS, Windows, FreeBSD, etc. It
  looks at the asset filenames to see which ones match your OS, using a (hopefully complete) regex.
- Next it filters based on your CPU architecture, which is something like x86-64, ARM64, PowerPC,
  etc. Again, this is done with a regex. If no asset names your architecture, it keeps the assets
  that don't name any architecture instead, since a build with no architecture in its name may still
  work on yours. Windows on ARM64 can also run x86 programs by emulating them, so there, if no asset
  names ARM64, it keeps the x86-64 assets if there are any. If not, it keeps the assets that don't
  name any architecture, and if there are none of those either, it keeps the 32-bit x86 assets.
- If you are running on a Linux system using musl as its libc, it will also filter out anything
  _not_ compiled against musl. This filter looks to see if the file name contains an indication of
  which libc it was compiled against. Typically, this is something like "-gnu" or "-musl". If it
  does contain this indicator, names that are _not_ musl are filtered out. However, if there is no
  libc indicator, the asset will still be included, but musl assets will be preferred over assets
  with no indication of which libc they use.

At this point, any remaining assets should work on your platform, so if there's more than one match,
it attempts to pick the best one.

- If you've provided a `--matching` string, this is used as a filter at this point. If no asset
  contains the string, `ubi` exits with an error.
- If your platform is macOS on ARM64 and any assets are ARM64 builds, it keeps only those. If there
  are no ARM64 assets but there is a universal asset with `all` in its name, it keeps only the
  universal assets.
- If you are on a 64-bit platform and some asset names show they are 64-bit, it drops the assets
  that don't.
- If some assets are builds for an x86-64 microarchitecture level, like `amd64v3` or `x86_64-v2`,
  and some are plain builds, it filters out the level builds. These need newer CPU features and can
  crash on an older CPU. If only level builds are left, it keeps them all.
- If some assets are AppImages and some are archive files, it drops the archive files. An AppImage
  holds everything the program needs to run, while an archive is often a bundle of the program and
  its support files, and `ubi` only installs the program from it unless you pass `--extract-all`.
- If every asset left is an archive file, it drops each zip or 7z file that has a tarball with the
  same name apart from the extension, like `project.zip` next to `project.tar.gz`. Zip and 7z files
  don't reliably record whether a file is executable, and `ubi` uses that to find the right file in
  a tarball, as described in the next section. A tarball with a different name is left alone, since
  it may be a different build, like debug symbols.

Finally, if there are still multiple assets left, it sorts them by file name and picks the first
one. The sorting is done to make sure it always picks the same one every time it's run.

## How `ubi` Finds the Right Executable in an Archive File

If the selected release artifact is an archive file (a tarball, zip, or 7z file), then `ubi` will
look inside the archive to find the right executable.

It first tries to find a file matching the exact name of the project (plus an extension on Windows).
So for example, if you're installing
[`houseabsolute/precious`](https://github.com/houseabsolute/precious), it will look in the archive
for a file named `precious` on Unix-like systems and `precious.bat`, `precious.cmd`, `precious.exe`,
or `precious.vbs` on Windows. Note that if it finds an exact match, it does not check the file's
mode.

If it can't find an exact match (or always, on Windows) it will look for a file that _starts with_
the project name. This is mostly to account for projects that include things like platforms or
release names in their executables. Using
[`houseabsolute/precious`](https://github.com/houseabsolute/precious) as an example again, it will
match a file named `precious-linux-amd64` or `precious-v1.2.3`. In this case, it will _rename_ the
extracted file to `precious`. On Unix-like systems, if the archive is a tarball, these partial
matches will only be considered if the file's mode includes an executable bit. Zip and 7z files
don't reliably record whether a file is executable, so for those it guesses from the name. It skips
a partial match with an extension that isn't for a program, like `precious.md`, `precious.toml`, or
`precious.1.gz`, since that's most likely a doc or config file. It also prefers a partial match with
no extension over one with an extension like `.bash`, which might be a shell completion file. On
Windows, it looks for a partial match that is a `.bat`, `.cmd`, `.exe`, or `.vbs` file, and the
extracted file will be renamed to `precious` plus that extension, like `precious.exe`.

On Windows, if more than one file matches, it picks the `.exe` file first, then `.bat`, `.cmd`, and
`.vbs`, in that order. That's because the other files are often launchers for the `.exe`. This order
counts for more than an exact name, so `precious-x86_64.exe` beats `precious.cmd`. An exact name
only wins over a partial match with the same extension.

## Installing an Entire Archive

When you pass `--extract-all`, `ubi` will install the entire contents of the archive instead of just
looking for an executable. When it does this, it will sometimes skip the top level directory of an
archive. So, for example, let's assume you invoke `ubi` like this:

```
$> ubi --project some-org/borkinator --extract-all --in ~/.local
```

If the release archive is structured like this:

```
└── borkinator-linux-x86_64
    ├── bin
    │   └── borkinator
    ├── lib
    │   └── borkinator
    │      └── parser
    │           └── c.so
```

It will be installed like this:

```
└── .local
    ├── bin
    │   └── borkinator
    ├── lib
    │   └── borkinator
    │       └── parser
    │           └── c.so
```

In other words, the installer essentially treats the top-level directory in the archive as if it
doesn't exist.

## Upgrading `ubi`

You can run `ubi --self-upgrade` to upgrade `ubi` using `ubi`. Note that you must have write
permissions to the directory containing `ubi` for this to work.

A self-upgrade requires the new release to have a signed attestation that verifies, as if you had
passed `--require-attestation`. Every release of `ubi` since v0.13.0 is an immutable release, so
GitHub has signed an attestation for it. Every release after v0.14.0 also has a build provenance
attestation from the release workflow, and `ubi` checks that too. If the check can't work on your
network, you can run `ubi --self-upgrade --no-verify` to upgrade without it. Setting `UBI_NO_VERIFY`
does the same.

On Windows, this leaves behind a file named `ubi-old.exe` that must be deleted manually. If you run
`ubi-old.exe --self-upgrade`, the new version is installed as `ubi.exe`, since Windows won't let a
program replace its own file while it runs.

## Best Practices for Using `ubi` in CI

There are a few things you'll want to consider when using `ubi` in CI.

First, there are forge site API rate limits. See the
[GitHub API rate limits documentation](https://docs.github.com/en/rest/overview/resources-in-the-rest-api#rate-limiting)
and
[GitLab API rate limits documentation](https://docs.gitlab.com/ee/user/gitlab_com/index.html#gitlabcom-specific-rate-limits).
Forgejo has no standard limit, since each server, like Codeberg, sets its own. Codeberg appears to
limit requests without a token more strictly, so setting `CODEBERG_TOKEN` or `FORGEJO_TOKEN` may
help if you hit a limit.

The GitHub limit can be as low as 60 requests per hour per IP when not providing a `GITHUB_TOKEN`,
so you will almost certainly want to provide this if you are getting releases from GitHub. Each
install from GitHub makes two API requests, one for the release and one to look up
[signed attestations](#verifying-signed-attestations) for the file it downloads.

When running in GitHub Actions you can use the `${{ secrets.GITHUB_TOKEN }}` syntax to set this env
var, and in that case the rate limits are per repository.

```yaml
- name: Install UBI
  shell: bash
  run: |
    mkdir -p "$HOME/bin"
    curl --silent --location \
        https://raw.githubusercontent.com/houseabsolute/ubi/master/bootstrap/bootstrap-ubi.sh |
        sh

- name: Install tools with UBI
  shell: bash
  run: |
    "$HOME/bin/ubi" --project houseabsolute/precious --in "$HOME/bin"
  env:
    GITHUB_TOKEN: ${{ secrets.GITHUB_TOKEN }}
```

Similarly, the GitLab CI system sets a `CI_JOB_TOKEN` for all jobs. Make sure this environment
variable is set when you use `ubi` to install something from GitLab in CI.

**Note for GitHub Enterprise Server:** If you are running `ubi` from an Action in a GitHub
Enterprise Server installation, `secrets.GITHUB_TOKEN` is a token for that server. To install
releases from github.com, you will need to create a separate token for github.com and pass that as
your `GITHUB_TOKEN`.

If you only run `ubi` on one platform, you can avoid hitting the forge site's API entirely by using
the `--url` parameter. But if you run on multiple platforms this can be tedious to maintain and it
largely defeats the purpose of using `ubi`.

If you are downloading executables from repos you don't control _and_ you don't use the `--url`
parameter, then you should use the `--tag` parameter to specify the released version you want to
install. Otherwise `ubi` will always download the latest version, which can lead to surprises,
especially if you are running the tools you download in CI.

## Using `ubi` with GitHub Enterprise or GitLab for Enterprise

The command line tool takes an `--api-base-url` flag for this purpose. This should be the full URL
to the root of the API, including its path, because `ubi` adds the API paths directly after it. For
GitHub Enterprise this is something like `https://github.my-corp.example.com/api/v3`. For GitLab it
is something like `https://gitlab.my-corp.example.com/api/v4`.

If the forge lives under a path, like `https://my-corp.example.com/gitlab/api/v4`, then a project
URL or `--url` on the same host should start with that path, like
`https://my-corp.example.com/gitlab/group/project`. `ubi` strips the path before it looks for the
project name in the URL. This only works when the API base URL ends in `/api/vN`.

## Why This Is Useful

With the rise of Go and Rust, it has become increasingly common for very useful tools like
[ripgrep](https://github.com/BurntSushi/ripgrep) to publish releases in the form of a tarball or zip
file containing a single executable. Having a single tool capable of downloading the right binary
for your platform is quite handy.

Yes, this can be done in half a dozen lines of shell on Unix systems, but do you know how to do the
equivalent in Powershell?

Once you have `ubi` installed, you can use it to install any of these single-binary tools on Linux,
macOS, and Windows.

### Is This Better Than Installing from Source?

I think so. While you can use `go` or `cargo` to install these tools, that requires an entire
language toolchain. Then you have to actually compile the tool, which may require downloading and
compiling many dependencies. This is going to be a lot slower and more error prone than installing a
binary.

### Is This Better Than Installing from a deb/RPM/homebrew/chocolatey Package?

That's debatable. The big advantage of using `ubi` is that you can use `ubi` in the same way on
Linux, macOS, and Windows. The big disadvantage is that you're not using a package manager, so you
don't get any record of the installation, a way to uninstall, etc. If a tool provides
platform-specific packages for your platforms, you should probably consider using those instead of
`ubi`.

### Is this Better Than Installing via `curl https://some.site/random/installer.sh | sh`?

Isn't literally anything else better than this?

In all seriousness, `ubi` does not download arbitrary code from a random website and execute it
locally when you install anything. That seems like a good thing.

## Developing with `just`

This repo contains a `Justfile` with recipes for common development tasks. These recipes all run in
a [dev container](https://containers.dev/), so you need a working Docker (or Podman) installation.
Both `just` and the [Dev Container CLI](https://github.com/devcontainers/cli) are provided by `mise`
(see below), so once you've run `mise install` you can run recipes with `mise exec -- just ...`:

```
# Runs `cargo test` in the dev container
mise exec -- just test
# Passes RUST_LOG=debug and extra args on to `cargo test`
mise exec -- just test debug -- --nocapture
# Lints and tidies all code in the dev container
mise exec -- just lint -a
mise exec -- just tidy -a
# Opens an interactive shell in the dev container
mise exec -- just shell
# Recreates the dev container from scratch
mise exec -- just rebuild
```

The `test`, `shell`, and `lint` recipes pass your `github.ubiTestingToken`,
`gitlab.ubiTestingToken`, and `codeberg.ubiTestingToken` git config values into the container as
`GITHUB_TOKEN`, `GITLAB_TOKEN`, and `CODEBERG_TOKEN`. The tests that hit those forges' APIs need
them so they aren't rate limited, and zizmor, one of the linters, needs the GitHub token for its
online audits. If one of these git config values isn't set, the recipes use the environment variable
with the same name from your shell instead.

## Linting and Tidying this Code

The code in this repo is linted and tidied with
[`precious`](https://github.com/houseabsolute/precious). This repo contains a `mise.toml` file.
[Mise](https://mise.jdx.dev/) is a tool for managing dev tools with per-repo configuration. You can
install `mise` and use it to run `precious` as follows:

```
# Installs mise
curl https://mise.run | sh
# Installs precious and other dev tools
mise install
```

Once this is done, you can run `precious` via `mise`:

```
# Lints all code
mise exec -- precious lint -a
# Tidies all code
mise exec -- precious tidy -a
```

If you want to use `mise` for other projects, see [its documentation](https://mise.jdx.dev/) for
more details on how you can configure your shell to always activate `mise`.

## Developing UBI

Development happens inside a [dev container](https://containers.dev/), so the only things you need
on your own machine are Docker and `mise`. The container provides Rust, `mise`, and every tool that
`mise` itself runs.

The `mise.toml` file in this repo pins versions of both `just` and the `devcontainer` CLI, so
[activating `mise` in your shell](https://mise.jdx.dev/) gets you both of them. Make sure it is
activated for whatever tool you use to make git commits as well, since the pre-commit hook runs
`just`.

All of the common tasks are `just` recipes. The first one you run builds the container, which takes
a few minutes. After that it is reused.

```
# Runs the test suite
just test
# Passes extra arguments to cargo test
just test "" -p ubi
# Sets RUST_LOG for the test run
just test debug
# Lints all code
just lint -a
# Tidies all code
just tidy -a
# Opens a shell inside the container
just shell
```

If the container gets into a bad state, or if the `Justfile` or anything in `.devcontainer` changes,
rebuild it:

```
just rebuild
```

Note that `devcontainer up` reuses an existing container without checking whether its mounts still
match, so a container created before a `Justfile` change may need a `just rebuild` before it works
again.

### Git Hooks

Run `git/setup.pl` once to install the pre-commit hook, which runs `just lint -s` to lint the files
you have staged.

### Working in a Git Worktree

This all works from a `git worktree` as well as from the main checkout. In a worktree, the `.git`
entry is a file pointing at a git dir outside the workspace, so the `Justfile` bind-mounts the main
repo's git dir into the container at the same path it has on the host. Without this, git commands
inside the container would fail, including the ones `precious` runs to find staged or modified files
for `just lint` and `just tidy`.
