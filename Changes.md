<!-- next-header -->

## NEXT - TBD

- `ubi` now checks the signed attestations for a release asset before it installs from it. If an
  attestation does not verify, `ubi` stops and installs nothing. For now this only works for
  projects on github.com. It checks two kinds of attestation. The first is the release attestation
  that GitHub signs for every immutable release, which shows that the file is the one that was in
  the release when it was published. The second is a build provenance attestation from the
  `actions/attest` or `actions/attest-build-provenance` action, which shows that the file was built
  by a GitHub Actions workflow in the project's own repo. When that workflow ran for a tag, the
  attestation only counts for the release with that tag. Most projects have neither, so by default
  it is not an error when there is nothing to check. But when GitHub says that a release is
  immutable and there is no release attestation for the file, that is an error. This means that the
  default only protects an install from an immutable release. For any other release, a swapped file
  has no attestation, which is not an error unless you pass `--require-attestation`. Each install
  from GitHub now makes one more API request, to look up the attestations.
- `ubi` now also checks signatures made with cosign, on every forge. It looks in the release for a
  bundle for the asset, which is a file with the asset's name and `.sigstore.json` at the end. It
  also looks for a checksum file that has such a bundle, which is how goreleaser signs a release,
  and then checks that the checksum file lists the asset with the SHA-256 of the download. If a
  bundle does not verify, `ubi` stops and installs nothing. For a project on github.com or
  gitlab.com, `ubi` accepts a signature made by the project's own CI. When a bundle is from any
  other signer, `ubi` prints a warning that says who signed, and the signature does not count as a
  check. The same goes for a signature that was made in a CI run for another tag than the one of the
  release, which is what the signed files of an older release look like in a newer one.
- Added `--cosign-identity` and `--cosign-issuer` flags, and `UbiBuilder::cosign_identity` and
  `UbiBuilder::cosign_issuer` methods, to say who signs a project's releases with cosign. With
  these, the install fails unless the release has a cosign bundle from that signer that covers the
  asset. You can also set these with the `UBI_COSIGN_IDENTITY` and `UBI_COSIGN_ISSUER` env vars.
- Added a `--require-attestation` flag and a `UbiBuilder::require_attestation` method. With this,
  the install fails unless the release asset has a signed attestation or cosign signature that
  verifies. You can also set this with the `UBI_REQUIRE_ATTESTATION` env var.
- Added a `--no-verify` flag and a `UbiBuilder::skip_verification` method, which turn off these
  checks. You can also set this with the `UBI_NO_VERIFY` env var.
- `--self-upgrade` now requires the new release of `ubi` to have a signed attestation that verifies.
  Every release of `ubi` since v0.13.0 has one. Pass `--no-verify` with it to turn this check off.
- Each release archive of `ubi` now has a build provenance attestation, which the release workflow
  makes. It shows that the archive was built by that workflow in the `ubi` repo. `ubi` checks it
  when it installs or upgrades `ubi`, and you can check it yourself with
  `gh attestation verify <file> --repo houseabsolute/ubi`.
- The `ubi` library has a new `attestations` feature, which is on by default. It adds the
  `sigstore-verify` crate and the crates it needs, and it needs Rust 1.86 or newer. Turn off the
  default features to leave it out.

## 0.14.0 - 2026-12-12

- **Security fix:** `ubi` used the asset name from the forge as a file path for the download without
  checking it. GitLab release links allow any text as a name, so a name that was an absolute path,
  or one that started with `../`, made `ubi` write the download outside its temp directory. A
  project's maintainer, or whoever runs a self-hosted forge, could use this to overwrite files that
  the user running `ubi` can write to, like `~/.bashrc`. Now `ubi` only uses the last part of the
  name, so the download always goes in its temp directory. A name with no last part, like `..`, is
  now an error. This also fixes a bug where an asset name with a `/` in it broke the download.
  Reported by @zachariah-mithani (Zachariah Mithani). GHSA-56xj-65jv-grxr.
- **Security fix:** `ubi` sent the forge token to any host it downloaded a release from. With
  `--url`, or with a release asset link that points somewhere other than the forge, the
  `Authorization` header went to that other host, even over plain `http`. The token is now only sent
  to the forge's API and project sites, like `api.github.com` and `github.com`. If you use `--url`
  with a private repo on GitHub Enterprise or a self-hosted forge, you must now also pass
  `--api-base-url` for that server so that `ubi` knows to send it the token. With a custom
  `--api-base-url`, the token is only sent to that server, and not to the public forge site.
- Added a `--completion` flag, which prints a shell completion script for `ubi`. It takes the shell
  name, which is one of `bash`, `carapace`, `elvish`, `fish`, `nushell`, `powershell`, or `zsh`. For
  example, `ubi --completion fish` prints the script for fish. You can't pass it with
  `--self-upgrade` or with flags that choose what to install or where. The `UBI_*` env vars are
  ignored with this flag, so it is safe to run from a shell config that sets them. Implemented by
  @antoniszymanski (Antoni Szymański). GH #185.
- With the `rustls-tls` feature, which is the default, `ubi` now uses `aws-lc-rs` as its TLS crypto
  provider instead of `ring`. The `rustls` project has deprecated its `ring` provider, because
  `ring` has no post-quantum algorithms. Building `ubi` from source now needs a C compiler, and on
  32-bit x86 Windows it needs NASM too.
- The `ubi` library no longer installs a `rustls` crypto provider as the process-wide default when
  it builds its HTTP client. It still uses a default provider that your application has installed.
- There is no longer a release binary for 32-bit x86 Windows. Building `aws-lc-rs` for it needs
  NASM, which the release build does not have.
- `ubi` on NetBSD now needs NetBSD 10 or newer, because `aws-lc-rs` uses `getentropy`, which NetBSD
  9 does not have. NetBSD 9 is no longer supported by the NetBSD project.
- Fixed a bug where a self-hosted GitLab or Forgejo under a URL path, like
  `https://host.example.com/gitlab`, did not work with a full project URL. The path became part of
  the project name, so `--project https://host.example.com/gitlab/group/proj` looked up
  `gitlab/group/proj`. For Forgejo, a `--url` also made `ubi` look for an executable named after the
  owner. When `--api-base-url` is on the same host and ends in `/api/vN`, like
  `https://host.example.com/gitlab/api/v4`, `ubi` now strips the part before `/api` from the URL
  before it looks for the project name.
- Added a `--send-token-to-asset-links` flag and a `UbiBuilder::send_token_to_asset_links` method.
  `ubi` now only sends the forge token to the forge's own API and project URLs. But a self-hosted
  GitLab or Forgejo server builds its asset links from its own external URL, so if you reach its API
  at another URL, like an internal host name, a private asset fails to download. With this flag,
  `ubi` sends the token to every asset link the forge gives it. Only use it with a forge and project
  you trust, since anyone who can edit a release can point its asset links at any host. This
  includes plain `http` links, where anyone on the network path can read the token.
- Fixed a bug where `ubi` on 32-bit ARM Linux could pick an Android build named with `androideabi`,
  like `tool-Linux-androideabi-armv7.tar.gz`, which doesn't run there. On 32-bit ARM Android, `ubi`
  now picks those assets.
- The `ubi` library no longer depends on `serial_test`, which it only used in its own tests, or on
  `async-trait`, which it didn't use at all. Crates that depend on `ubi` no longer build them.
- When every asset left after filtering is an archive, and a zip or 7z file has a tarball with the
  same name apart from the extension, `ubi` now drops the zip or 7z file in favor of the tarball.
  Zip and 7z files don't reliably record whether a file is executable, which `ubi` uses to find the
  right file in an archive. Before, it picked whichever name sorted first, so it could pick a 7z
  file over a tarball.
- When the download fails, `bootstrap-ubi.ps1` now stops with an error. Before, it carried on and
  could install an old `ubi.exe` left in `%TEMP%` by an earlier run. It also now cleans up the files
  it puts in `%TEMP%`.
- When `curl` fails, for example because it can't connect, `bootstrap-ubi.sh` now says so and exits
  with 5. Before, it exited with `curl`'s own exit code, which could be 6, the same code the script
  uses when the server doesn't return the file.
- On MIPS, unless `TAG` is a release from `v0.0.20` to `v0.0.28`, `bootstrap-ubi.sh` now says that
  only those releases have builds for your CPU. Before, it tried to download a file that doesn't
  exist and failed with a 404.
- `bootstrap-ubi.sh` now asks for the right file when `TAG` is an old release on Linux. Before, it
  asked for files that don't exist for `powerpc64le` from `v0.0.20` to `v0.1.1`, for every CPU from
  `v0.0.1` to `v0.0.10`, and for 32-bit x86 from `v0.0.20` to `v0.0.23`.
- `bootstrap-ubi.sh` no longer says the install directory is not in your `PATH` when it is. This
  happened on Alpine and other systems with BusyBox `grep`, and with a directory name that has regex
  characters in it, like `+`. With regex characters like `.`, it could also skip the note when the
  directory was not in your `PATH`.
- On Windows, `bootstrap-ubi.sh` now only extracts `ubi.exe` from the release zip, and it replaces
  an existing `ubi.exe` without asking. Before, it put the docs from the zip into the install
  directory too. On a second run, `unzip` asked whether to replace each file, and when the script
  was piped to `sh`, it read the rest of the script as its answers.
- `--self-upgrade` now replaces the running `ubi` executable even when it has another name, like
  `ubi-bin`. Before, it always wrote the new version to `ubi` (or `ubi.exe`) in the same directory.
  On Unix, the running executable stayed at the old version. On Windows, it was renamed to
  `ubi-old.exe`, so nothing was left under its original name. Running the `ubi-old.exe` that an
  earlier upgrade left behind still installs `ubi.exe`.
- `ubi` no longer fails when it can't find the path to its own executable, unless you pass
  `--self-upgrade`. Only that needs the path. Before, any install failed with "could not find path
  for current executable", for example on Linux when `/proc` is not mounted.
- The `ubi` crate's TLS features now fully control which TLS backend `reqwest` uses. Before, the
  workspace always turned on `reqwest`'s `rustls-no-provider` feature, so with
  `default-features = false` and no TLS feature, `UbiBuilder::build` panicked because no rustls
  crypto provider was installed. Now it returns a `Ubi`, though with no TLS backend it can only make
  plain `http` requests, so it can't reach the GitHub, GitLab or Forgejo APIs over `https`.
- A `--url` that points at a GitHub API asset URL, like
  `https://api.github.com/repos/owner/repo/releases/assets/12345`, now works. Before, `ubi` saved
  the download with the asset ID as its name, so it could not tell the file was an archive. It
  copied the archive as the executable and installed it under the owner's name. Now, when the URL's
  file name has no extension `ubi` knows, `ubi` uses the file name the server sends, if that name
  has one. This works for any `--url`, like `https://example.com/download/latest`. `ubi` also finds
  the owner and repo after `repos` in the path.
- A `--url` with fewer than two path segments, like `https://example.com/tool.tar.gz`, now works
  when you also pass `--exe` or `--extract-all`. Before, `ubi` always failed because it could not
  find a project name in the URL. Without either flag, the error now says to pass one of them.
- A very large `--min-age-days` value, more than about 4.3 million days, now gives an error instead
  of making `ubi` panic.
- An `--api-base-url` value that is not an `http` or `https` URL, such as `localhost:8080`, is now
  rejected with a clear error. Before, `ubi` accepted it and then panicked. Trailing `/` characters
  on the API base URL no longer put `//` in the API request paths.
- GitLab project URLs with no project name after the owner, such as `https://gitlab.com/owner/` or
  `https://gitlab.com/owner/-/releases`, are now rejected. Before, `ubi` treated the owner as the
  project name. A URL whose path starts with `/-/` could also make `ubi` panic when debug logging
  was on.
- Fixed a bug where a `--project` value whose owner name starts with "http", like `httpie/cli`, was
  parsed as a URL and failed. Now only a value that starts with `http://` or `https://` is treated
  as a URL.
- Fixed an error message for `--extract-all` that named the install directory and said "the tarball"
  when `ubi` failed to read the temp directory it had unpacked the archive into. It now names the
  temp directory and says "the archive".
- Fixed a bug where installing a single executable from anything other than a tarball wrote into the
  old file instead of replacing it. On Linux this failed with `Text file busy` when the old
  executable was running, and if the install path was a symlink, it overwrote the file the link
  pointed to. Now every format writes the new file next to the old one and renames it into place.
  Tarball installs removed the old file before they wrote the new one, so a failed install could
  leave no file or a partial one. Now a failed write leaves the old file in place. This means the
  new file is owned by the user running `ubi`, and it no longer shares hard links with other paths.
  Replacing a file needs write access to its directory, so if `ubi` can't create a file there but
  can write to the old file, it writes into the old file instead.
- Fixed a bug where `--extract-all` wrote into existing files instead of replacing them. On Unix,
  installing again failed if a file from the last install was read-only, and on Linux it failed if
  an executable from the last install was running. Now each file is replaced, the same way a single
  executable is, so installed files no longer share hard links with other paths. As with a single
  executable, if `ubi` can't create a file in a directory but can write to the old file, it writes
  into the old file.
- Fixed some case-sensitive name matching. On Windows, with `--exe Foo` and an archive that held
  `Foo-cli.exe` before `Foo.exe`, `ubi` installed `Foo-cli.exe`. Matching the `--exe` name to an
  archive member on Windows now ignores case everywhere. Also, file extensions are now matched
  without regard to case on every platform, so names like `tool.EXE` and `tool.TAR.GZ` are
  recognized. When `ubi` keeps the extension of an installed file, it now uses the standard
  spelling, so `tool.EXE` is installed as `tool.exe` and `tool.appimage` as `tool.AppImage`.
- When the assets left after filtering for your platform include both an AppImage and an archive,
  `ubi` now always picks the AppImage. Before, it picked whichever name sorted first. That was
  usually the AppImage, but not when the archive was a `.7z` file, or when its name had `x64` or
  `amd64` where the AppImage's had `x86_64`. An archive is often a bundle of the program and the
  files it needs, and `ubi` only installs the program from it unless you pass `--extract-all`, so
  the program might not run. Note that since `ubi` now matches extensions without regard to case, it
  also sees lower case `.appimage` files, like neovim's. For projects like that, `ubi` now installs
  `bin/tool.AppImage` instead of `bin/tool` from the archive. It leaves an old `bin/tool` in place,
  so running `tool` still runs the old version. An AppImage needs FUSE to run. To keep getting the
  archive, pass something like `--matching tar.gz`.
- Fixed a bug where `--extract-all` on a `.7z` archive on Unix ignored the file modes stored in the
  archive, so executables lost their executable bit. Tarballs and zip files already kept these
  modes.
- Fixed a bug where an install name with a dot in it lost part of its name when `ubi` kept the
  extension of the installed file. For example, `--exe lua5.4` with an archive member named
  `lua5.4.exe` installed `lua5.exe`. Now it installs `lua5.4.exe`.
- Fixed a bug where `ubi` read only the first stream of a gzip, bzip2, or xz file that held several
  streams, like the files `pigz` and `pbzip2` write. For a bare compressed executable, `ubi`
  installed a truncated file and reported success. For a tarball, it could fail to find the
  executable.
- Fixed a bug where installing a file from an archive failed if the file had an extension `ubi`
  didn't know, like `pkg/project.bin`. The error was `pkg/project.bin has unknown extension bin`.
  Now `ubi` installs the file without that extension. This only applies to tarballs, which record
  whether a file is executable. In a zip or 7z file, which don't reliably record that, `ubi` skips a
  partial match with an extension that isn't for a program, like `project.md`, `project.toml`, or
  `project.1.gz`, since it's most likely a doc or config file. So `project.bin` in a zip file still
  isn't installed. It also prefers a partial match with no extension over one with an extension like
  `.bash`, so it doesn't install a shell completion file instead of the program.
- When `ubi` installs a file from an archive, it now keeps more script extensions on the installed
  file: `.bash`, `.cjs`, `.cmd`, `.fish`, `.js`, `.ksh`, `.lua`, `.mjs`, `.php`, `.pl`, `.ps1`,
  `.rb`, `.tcl`, `.vbs`, and `.zsh`. On Windows, it also looks for `.cmd` and `.vbs` files in an
  archive, as it does for `.bat` and `.exe`. It still doesn't pick release assets with these
  extensions, since those are often helper scripts like `install.ps1`.
- On Windows, when an archive has more than one matching file, like `tool.exe` and `tool.bat`, `ubi`
  now picks the `.exe`. This holds even when the other file has the exact name and the `.exe` only
  starts with it, like `tool.bat` and `tool-x86_64.exe`. Before, it picked the first exact match in
  the archive, or the first partial match if there was none.
- On macOS ARM, when more than one ARM asset matched, `ubi` picked the first one the forge listed.
  It skipped the 64-bit filter and the sort by name that the README describes. Now it runs both, so
  it picks `arm64` over plain `arm` and picks the same asset every time.
- Fixed a bug where `ubi` on macOS ARM would pick an x86-64 asset over a universal asset named with
  `all`, like `tool-macos-all.tar.gz`. The universal build runs natively, so `ubi` now picks it.
- Fixed a bug where `ubi` on 64-bit Windows would not pick an asset named with `win32`, like
  `tool-win32.zip`, when the release also had assets for other platforms. A 32-bit build runs on
  64-bit Windows, so `ubi` now picks it when there's no 64-bit build. `ubi` also now knows that
  `ia32` means 32-bit x86, and that in names like `tool-win32-x64.zip`, `win32` is the OS and the
  arch comes after it. Before, 32-bit Windows treated every name with `win32` in it as a 32-bit
  build, so it could pick `tool-win32-x64.zip` or `tool-win32-arm64.zip`.
- Fixed a bug where a failed `--self-upgrade` on Windows left no `ubi.exe` behind. `ubi` renames
  itself to `ubi-old.exe` before the upgrade, and nothing renamed it back when the upgrade failed.
  Now `ubi` moves the old binary back.
- The `Debug` output for `UbiBuilder` and `Ubi` no longer shows the API token. The `ubi` CLI never
  printed it, but code that uses the library and logs these values with `{:?}` would have shown the
  token.
- Fixed a bug where `--self-upgrade` ignored `--min-age-days` and `UBI_MIN_AGE_DAYS`, so a
  self-upgrade skipped the minimum age check. It also quietly ignored `--matching`,
  `--matching-regex`, `--rename-exe` and `--api-base-url`. These four flags, and their env vars, are
  now an error with `--self-upgrade`.
- Fixed a bug where `--forge` and `UBI_FORGE` were ignored when `--project` was a full URL or when
  `--url` was used. `ubi` then treated a self-hosted GitLab or Forgejo as GitHub, so it read the
  wrong token and, for GitLab, used the wrong API path.
- Fixed a bug where `--extract-all` did not keep symlinks on Unix. A link to a directory became an
  empty directory, a link to a file became a copy, and a broken link stopped the install partway
  through. This was a regression in 0.7.0. `ubi` now checks every link in the archive before it
  installs anything, and refuses to install an archive with a link that points outside the install
  directory. It also refuses to write through a symlink that is already in the install directory and
  leads outside it. A link like Debian's `/usr/local/man -> share/man`, which stays inside, is fine.
  If a file in the archive is at a path that is a symlink, maybe from an earlier install, `ubi`
  replaces the link with the file. If a directory is in the way of a link or file in the archive,
  `ubi` removes it when it is empty. Older versions of `ubi` installed a link to a directory as an
  empty directory, so a reinstall over one of those just works. If the directory is not empty, `ubi`
  stops before it installs anything and asks you to remove it. On Windows, creating links needs
  special rights, so `ubi` still copies the file each link points to. A link to a directory becomes
  an empty directory there.
- Fixed a bug where, on Windows, `ubi` installed some executables without a `.exe` extension, so
  Windows could not run them. This affected assets that are a single compressed file (`.gz`, `.bz`,
  `.bz2`, `.xz` and `.zst`) and bare files with no extension. This was a regression in 0.5.0.
- Added support for more CPU arch names in asset names: `armv7l`, `armv6l`, `armhf`, `armel`,
  `armv8` (treated as 64-bit ARM), `ppc64el`, `loong64` and `loongarch64`. Before this, `ubi`
  treated assets with these names as having no arch. This meant that on a host with no asset for its
  CPU, `ubi` could install one of these assets instead of failing.
- Fixed a panic on LoongArch64 hosts. `ubi` did not know how to match assets for this CPU.
- Fixed a bug where `ubi` did not know that `i386` in an asset name means 32-bit x86. On a host with
  no asset for its CPU, like an aarch64 host with only `i386` and `amd64` assets, it would install
  the `i386` asset instead of failing. On an i686 host, it could pick the wrong asset instead of the
  `i386` one. Names ending in `.i386` were also rejected as having an unknown extension.
- On Windows on ARM64, when a release has no ARM64 build for Windows, `ubi` now picks an x86-64
  build, which Windows can run by emulating it. If there's no x86-64 build, it picks a build with no
  architecture in its name, or else a 32-bit x86 build. Before, `ubi` failed for many of these
  releases, or picked a 32-bit build like `tool-windows-x86.zip` or `jq-windows-i386.exe` even when
  there was an x86-64 one.
- Fixed a bug where, on a musl host, `ubi` did not recognize libc names with an ABI suffix, such as
  `gnueabihf`, `gnuabi64`, `musleabihf` or `muslabi64`. So on a host like
  `armv7-unknown-linux-musleabihf`, it could pick a `gnueabihf` asset over the `musleabihf` one.
  This was a regression in 0.8.3.
- Fixed a bug where, on a 64-bit host, `ubi` could pick a 32-bit asset when the version number
  contained `64`, like `golangci-lint-1.64.5-linux-386.tar.gz` over
  `golangci-lint-1.64.5-linux-amd64.tar.gz`. The 0.8.3 release said this was fixed, but the fix was
  incomplete. The 64-bit check also now knows about names with a suffix after the `64`, like
  `ppc64le`, `mips64el`, `riscv64gc` and `amd64v3`. It no longer treats `x8664`, with no separator,
  as 64-bit, which matches how `ubi` matches x86-64 names for the host.
- `ubi` now matches `riscv64gc` asset names on RISC-V hosts and x86-64 microarch level names like
  `amd64v3` and `amd64-v3` on x86-64 hosts. A microarch level build needs newer CPU features and can
  crash on an older CPU, so when both a plain build and a level build are available, `ubi` now picks
  the plain one.
- Fixed a bug where a GitLab release could be backdated to pass `--min-age-days`. Whoever creates a
  GitLab release can set its `released_at` date to anything. `ubi` now uses the later of
  `released_at` and `created_at`, which the GitLab server sets itself.
- Fixed a bug where `--min-age-days` failed with "failed to parse releases list JSON response" when
  the list held a draft release. GitHub lists drafts when the token has push access to the repo.
  Draft releases are now skipped.
- Fixed a bug where `--min-age-days` only looked at the first page of releases, which is the 30 most
  recent on GitHub. If none of those were old enough, `ubi` gave up, even when an older release
  existed. It now asks for 100 releases per page, or the server's maximum if that is lower, and
  follows the forge's pagination links, looking at up to 10 pages. The error when no release is old
  enough now says how many pages it looked at.
- Fixed a bug where `--min-age-days` could install a prerelease on GitHub and Forgejo. Without that
  flag, `ubi` installs the latest release, which is never a prerelease. With it, `ubi` took the
  first release that was old enough, prerelease or not. Prereleases are now skipped.

## 0.13.0 - 2026-10-21

- The `ubi` crate no longer declares a minimum supported Rust version (MSRV). It was 1.88. The crate
  is now only tested with the current stable Rust release.
- Fixed a bug where a token env var set to the empty string, like `GITHUB_TOKEN=`, was treated as a
  token. This made `ubi` send an `Authorization: Bearer ` header, which the forge rejects, instead
  of simply making an unauthenticated request. An empty token is now treated as not being set at
  all, whether it comes from an env var or is passed to `UbiBuilder::token`.
- Updated to the latest rustls-webpki and webpki-root-certs crates to remove support for the
  compromised eMudhra intermediate CA certificates.

## 0.12.0 - 2026-08-31

- Fixed a bug where `ubi` checked the env var `CI_TOKEN` for a GitLab token. This is now
  `CI_JOB_TOKEN`, which is what GitLab actually sets in CI.
- Added a `--color` flag, settable with `UBI_COLOR`, which accepts `auto`, `always`, or `never`.
  Previously, `ubi` always emitted ANSI color escapes, even when its output was redirected to a file
  or a pipe, which made saved logs hard to read. The new default, `auto`, colorizes output only when
  stderr is a terminal and the `NO_COLOR` env var is not set. Setting `NO_COLOR` to the empty string
  or to `0` is treated as not setting it at all.
- **Breaking change for library users:** `ubi::init_logger` now takes a second argument, a
  `ubi::ColorChoice`. Pass `ColorChoice::default()` to keep the previous behavior of colorizing
  output, except that it is now suppressed when stderr is not a terminal or `NO_COLOR` is set.
- Fixed up the colors for logging. The `DEBUG` label was black, which made it unreadable in
  terminals with a dark background. It is now cyan. `INFO` level messages are now green. Previously,
  they looked identical to `DEBUG` level messages.
- When `ubi` was asked to install an executable to a path where a directory already existed, it
  failed with a bare `Is a directory (os error 21)`. It now gives a more helpful message with
  guidance on how to fix the problem. In addition, it checks some various cases that would prevent
  the install from working before it downloads anything. However, not all cases can be checked
  before download. Inspired by a report from @oalders (Olaf Alders). GH #136.

## 0.10.0 - 2026-07-26

- **Breaking change for library users:** the `rustls-tls-native-roots` cargo feature has been
  removed. As of `reqwest` 0.13 there is no corresponding feature to enable. Root certificates are
  now always sourced from the platform's trust store via `rustls-platform-verifier`, which is what
  this feature used to select, so enabling it is no longer meaningful.
- Most CLI flags can now be set with a corresponding `UBI_*` environment variable, for example
  `UBI_TAG` for `--tag` or `UBI_PROJECT` for `--project`. A variable set to the empty string is
  treated as unset, so scripts can pass a possibly-empty value without building up a command line by
  hand. Flags passed on the command line take precedence over environment variables. Requested by
  @BatmanAoD (Kyle J Strand). GH #153.
- The prebuilt macOS binaries were dynamically linked against Homebrew's `liblzma`, so they failed
  to start on any machine that did not have that Homebrew package installed. `liblzma` is now
  compiled from source and linked statically on all platforms. Reported by @examosa (Jules Amonith).
  GH #151.
- Fixed the `bootstrap-ubi.sh` script's handling of the `TAG` env var. Any `v0` tag with a patch
  version, like `v0.1.1` or `v0.0.15`, made the script's version comparison fail. The shell printed
  an error, like `bad number` under busybox `sh`. For `v0.0.x` and `v0.1.x` tags, the script then
  downloaded the wrong filename and failed with a 404 on most platforms. Reported by @BatmanAoD
  (Kyle J Strand). GH #152.
- Upgraded `zip` from 3.x to 8.x. The old `< 4.0.0` pin existed because `zip` 4 conflicted with
  `xz2` over `lzma-sys`, but modern `zip` does not depend on `lzma-sys` at all. This also removes
  the last C implementation of bzip2 from the dependency tree: `zip` 3 pinned `bzip2` 0.5, which
  uses the C `bzip2-sys`, while `zip` 8 uses `bzip2` 0.6, which uses the pure-Rust `libbz2-rs-sys`
  that `ubi` was already using directly. Previously bzip2 was compiled twice, once as C and once as
  Rust. As a side benefit, `ubi` can now read xz-compressed entries in zip files, at no cost in
  dependencies, since the pure-Rust `lzma-rust2` crate that implements this was already in the tree
  by way of `sevenz-rust2`.
- **The minimum supported Rust version (MSRV) for the `ubi` crate is now 1.88**, up from 1.85. This
  is required by `zip` 8.
- Upgraded `reqwest` to 0.13. Its `rustls` feature now pulls in the `aws-lc-rs` crypto provider,
  which requires a C/C++ toolchain and does not build under `cross` for several platforms that `ubi`
  supports, notably NetBSD and PowerPC64. The `rustls-tls` feature now enables `reqwest`'s
  `rustls-no-provider` feature instead, and `ubi` installs the `ring` provider itself. There should
  be no user-visible change from this.

## 0.9.0 - 2026-01-11

- Added a new `--min-age-days` flag that tells `ubi` to only consider releases at least that old.
  This is useful for mitigating supply chain attacks, especially for projects that use GitHub's
  immutable releases feature. GH #145.

## 0.8.4 - 2025-11-01

- This is the same as 0.8.3, but I had to publish this with a new tag because of a failed experiment
  with using GitHub's new immutable releases feature.

## 0.8.3 - 2025-11-01

- Fixed a bug where `ubi` would pick an asset with `64` in the name when trying to pick the best
  match on a 64-bit platform. This could include things like `project-Linux-1.64.0.tgz`, where the
  `64` is part of the version. Now it uses a pickier regex that looks for actual CPU architecture
  names, like `x86-64` or `arm64`.
- Made it possible to use `ubi` on Android.
- Added `linuxstatic` as a string to look for when checking for Linux asset names. Apparently,
  [the `yao` tool](https://github.com/yao-pkg/pkg) produces assets with this string in the name (why
  the hate for dashes, I ask?). Reported by @egnor (Daniel Egnor). GH #142.
- Improved libc matching. Previously, this only checked for literal substrings like `-gnu` or
  `-musl`. This meant that an asset name with dashes, like `foo_linux_musl.tar.gz`, would not be
  matched. Now this uses regexes to better match the libc name. Reported by @egnor (Daniel Egnor).
  GH #142.
- When on a platform with musl as its libc, `ubi` will now prefer an asset with an explicit
  indication that it was compiled with musl over an asset with no libc indication in the name. In
  other words, it will prefer `project-linux-x86-64-musl.tar.gz` over `project-linux-x86-64.tar.gz`.
  Suggested by @egnor (Daniel Egnor). GH #142.

## 0.8.2 - 2025-10-19

- Fixed a bug introduced in 0.8.0, which caused `ubi` to prefer the `browser_download_url` over the
  `url` for a GitHub asset. When both are present, it will now use the `url` field. This is
  important because when downloading assets from a private repo, the `url` will work with the
  authentication headers that `ubi` sets. Fixed by @rnaveiras (Raúl Naveiras). GH #139.
- Added more context to errors and made `ubi` display the full error context when it fails. This
  should help with debugging issues like #136.

## 0.8.1 - 2025-10-11

- The change in 0.7.4 to look for "arm" on macOS caused `ubi` to not respect the `--matching`
  option. Reported (#137) and fixed (#138) by @prashantv.

## 0.8.0 - 2025-09-14

- Added support for releases done via
  [Codeberg](https://codeberg.org/)/[Forgejo](https://forgejo.org/). Based on PR #107 from @pepicrft
  (Pedro Piñera Buendía).

## 0.7.4 - 2025-08-24

- Changed macOS on ARM artifact name matching to look for "arm", not just "arm64", _before_ looking
  for 64-bit names. This means that `ubi` will pick something like "foo-macos-arm.tgz" over
  "foo-macos-x86-64.tgz" on the macOS ARM platform. Implemented by @itochan (Kazunori Jo). GH #132.
- Added support for Zstd compression with both standalone files and tarballs. Implemented by
  @alaviss. GH #134.
- Fixed handling of the `--rename-exe` option. For some file types, like `.AppImage` files, this
  would preserve the extension on the file even if the value passed to `--rename-exe` did _not_
  include the extension. This contradicted the documentation, which said that the name was used as
  given. Reported by @pale3 (Marko Rakamaric). GH #129.
- Fixed regressions introduced in 0.7.0 by eliminating default features for `clap`, which made the
  CLI experience generally worse.

## 0.7.3 - 2025-07-27

- Added support for 7-Zip archives (`.7z`). Based on PR #130 from @yjoer (Yeoh Joer).
- Added support for projects on GitLab with more than one slash in the path name, like
  https://gitlab.com/gitlab-com/gl-infra/terra-transformer. GitLab allows for more path components
  in project names, unlike GitHub. Based on PR #115 from @suprememoocow (Andrew Newdigate).
- Added support for release artifacts with `.sh` and `.py` extension. Based on PR #127 from
  @Finkregh (Oluf Lorenzen).

## 0.7.2 - 2025-06-19

- Added support for release artifacts with a `.phar` extension. Based on PR #126 from @dpassen
  (Derek Passen).

## 0.7.1 - 2025-06-13

- Set the minimum support Rust version (MSRV) of the `ubi` crate to 1.85.

## 0.7.0 - 2025-06-08

- Added a new `--matching-regex` CLI flag and `UbiBuilder::matching_regex` method. This regex is
  matched against potential release filenames _before_ attempting to find a release with a matching
  OS, architecture, etc. This is useful for doing things like filtering for a single tool when a
  project releases multiple tools in a single GitHub release. PR by @yjoer (Yeoh Joer). GH #122.
- The logic for determining whether or not to include a top-level directory when `--extract-all` is
  passed has been fixed. Previously, if the directory where the archive was extracted into was not
  empty, then when `ubi` checked for whether it should ignore a top-level directory in the archive,
  it would see these files, and never ignore the top-level directory. Now it extracts the archive
  into a temp directory and checks that. This makes the behavior of `--extract-all` more
  predictable, and it means you can use to, for example, extract an archive into an existing tree,
  like `~/.local`, that contains `~/.local/bin`, `~/.local/share`, etc. Reported by @jinnatar (Jinna
  Kiisuo). GH #106.
- Changed dependency declarations to mostly eliminate default features, which removed quite a few
  transitive dependencies.

## 0.6.1 - 2025-03-18

- Upgraded the dependency on `zip` to 2.4.1. Previously, `ubi` pinned `zip` 2.2.3, which was yanked,
  because the 2.3.0 release broke `ubi`'s tests.

## 0.6.0 - 2025-03-16

- The `UbiBuilder::github_token` and `UbiBuilder::gitlab_token` methods are deprecated in favor of a
  new `UbiBuilder::token` method. These deprecated methods will be removed in a future release.
- Added support for release artifacts with a `.jar` extension. Based on PR #110 from @vemoo.
- `ubi` could incorrectly pick a release for Android when running on Linux aarch64 platforms.
  Reported by @jahands (Jacob Hands). GH #111.

## 0.5.2 - 2025-02-22

- This is identical to 0.5.1, but it was necessary to work around a bug in my GitHub release
  automation. The 0.5.1 is no longer available on GitHub, but the crates.io releases still exist and
  there's no issue with using it.

## 0.5.1 - 2025-02-22

- Fixed a bug introduced in the last release where `ubi` could pick a file with a partial match over
  an exact match, but only with zip files. Reported by @oalders (Olaf Alders). GH #100.

## 0.5.0 - 2025-02-15

- On Windows, `ubi` now looks for files with `.bat` extensions as an executable. This applies both
  to releases of standalone files and executables in an archive file (tarball or zip). Based on work
  by @timothysparg (Tim Sparg) in PR #97.
- If there are no files that are an exact match for the project name in an archive file, `ubi` will
  now look for files that _start_ with the project name. On non-Windows, boxes, this will only match
  executables. On Windows, this will only match `.bat` or `.exe` files. Based on work by
  @timothysparg (Tim Sparg) in PR #97.

## 0.4.2 - 2025-02-04

- Added `all` to the list of architecture strings to match against for macOS on ARM64. It looks like
  this is in use in the wild. See https://github.com/segmentio/golines/releases/tag/v0.12.2 for an
  example. Reported by Shyam Subramaniyam.

## 0.4.1 - 2025-01-18

- Fixed a bug where `ubi` where zip files containing a directory that matched the expected
  executable name caused `ubi` to extract the directory instead of the actual executable, resulting
  in a 0-length file. Based on a PR #89 from @fiadliel (Gary Coady). Fixes #88.
- Added a new `UbiBuilder::rename_exe_to` method, along with a `--rename-exe` CLI flag. When this is
  set, the installed executable will use the name given here, instead of the name that it has in the
  downloaded file. This is useful for projects that do releases where the executable name includes
  things like a version number of platform information. Based on discussion in #86.
- Added support for release artifacts with a `.pyz` extension. These are zip files containing Python
  code, and they can be directly executed. Based on PR #85 from @itochan (Kazunori Jo).
- Added support for release artifacts with a `.AppImage` extension. These will only be picked when
  running Linux. Requested by @saulrh (Saul Reynolds-Haertle). GH #86.
- Fixed a bug where `ubi` would consider an asset with `.exe` extension on non-Windows platforms. In
  practice, this would probably only have been an issue for projects with exactly one release
  artifact, where that artifact had a `.exe` extension.
- The `--extract-all` CLI option added in the previous release did not have any description in the
  help output. This has been fixed.

## 0.4.0 - 2025-01-03

- The `ubi` CLI tool now takes an optional `--extract-all` argument. If this is passed, it will only
  look for archive files and it will extract the entire contents of an archive it finds. There is
  also a new corresponding `UbiBuilder::extract_all` method. Requested by @Entze (Lukas Grassauer).
  GH #68.
- The `UbiBuilder::install_dir` method now takes `AsRef<Path>` instead of `PathBuf`, which should
  make it more convenient to use.
- Previously, `ubi` would create the install directory very early in its process, well before it had
  something to install. This meant that if it failed to find an asset, couldn't download the asset,
  or other errors happened, it would leave this directory behind. Now it creates this directory
  immediately before writing the executable it found to disk.

## 0.3.0 - 2024-12-26

- `ubi` now works with GitLab in addition to GitHub. For the command-line program, if the value you
  pass to `--project` has a `gitlab.com` domain, like `https://gitlab.com/gitlab-org/cli`, this will
  just work. If you just pass a project name, like `gitlab-org/cli`, then you will also need to pass
  `--forge gitlab` in order to tell `ubi` to use gitlab. The library interface works the same way,
  with a new `UbiBuilder::forge` method. Requested by @SangeloDev. GH #51.
- When looking for macOS assets, `ubi` will now match against `macosx` in asset names, not just
  `macos` and `osx`. Implemented by @kattouf (Vasiliy Kattouf). GH #80.
- Added a new `--api-base-url` CLI argument. This should allow you to use `ubi` with Enterprise
  installations of GitHub and GitLab. Requested by @oalders (Olaf Alders). GH #69.
- Renamed the `UbiBuilder::github_api_url_base` method to `api_base_url` and changed it to take a
  `&str` instead of a `String`, which is consistent with all the other builder methods.

## 0.2.4 - 2024-11-24

- `ubi` will now look for just "mac" or "Mac" in a filename when running on macOS. Previously, `ubi`
  would not treat a filename like "foo-mac-x86-64.tar.gz" as a match for macOS. Reported by @jdx
  (Jeff Dickey). GH #79.

## 0.2.3 - 2024-11-22

- Fixed the code to detect whether the filename includes a version number that looks like an
  extension. If the filename ended with the version, like `foo-1.2.3`, then this was not handled
  properly. It only worked if there something after the version as well, like
  `foo-1.2.3-linux-amd64`. Based on a bug report by @FelisNivalis. GH #77.

## 0.2.2 - 2024-11-10

- Added an `is_musl` method to the `UbiBuilder` struct to allow setting this manually.
- Fix handling of file "extensions" that just contain the OS and architecture, like ".linux.amd64".
  Implemented by @jdx (Jeff Dickey). GH #71.

## 0.2.1 - 2024-10-27

- When running on Linux, `ubi` now checks to see if the platform is using `musl` and will prefer a
  release artifact with "musl" in the name. Previously, it would usually pick a glibc artifact if
  there were multiple artifacts that matched the platform OS and architecture, which would not work
  on musl-based platforms like Alpine Linux. Reported by @BurnerWah. GH #70.
- Fixed a bug in the handling of release artifact names with version numbers in them that look like
  extensions. This caused `ubi` to fail when trying to install `shfmt` 3.10.0, and probably many
  other tools. Reported by @jimeh (Jim Myhrberg). GH #67.
- Work around release artifacts that put the platform name after a period, so it looks like an
  extension. This is the case with `direnv`, at least with the v2.35.0 release, which has release
  artifacts like "direnv.linux-amd64". Reported by @jimeh (Jim Myhrberg). GH #67.

## 0.2.0 - 2024-09-02

- For this release, the library and CLI code have been split into two crates. The library code now
  has fewer dependencies, as there were a few dependencies that were only needed for the CLI code,
  notably `clap`, `fern`, and `tokio`.

## 0.1.2 - 2024-08-31

- Added several cargo features to control which crates `reqwest` uses for TLS. The features are:
  - **`rustls-tls`** _(enabled by default)_ — enables the `rustls-tls` feature for the `reqwest`
    crate.
  - **`rustls-tls-native-roots`** — enables the `rustls-tls-native-roots` feature for the `reqwest`
    crate.
  - **`native-tls`** — enables the `native-tls` feature for the `reqwest` crate.
  - **`native-tls-vendored`** — enables the `native-tls-vendored` feature for the `reqwest` crate.

  Requested by @jdx. GH #62.

## 0.1.1 - 2024-07-21

- Fix documentation links to link to the library docs, not the CLI docs.

## 0.1.0 - 2024-07-21

- UBI can now be used as a library. See the [`ubi` docs on docs.rs](https://docs.rs/ubi/latest/ubi/)
  for more details.

## 0.0.32 - 2024-06-01

- Fix support for plain `.tar` files with no compression.
- Fix handling of files with a version in the filename and no extension, like
  `shfmt_v3.8.0_linux_arm64`. This was fixed before but I broke it in the 0.0.31 release.

## 0.0.31 - 2024-06-01

- Added support for the `.bz2` and `.tar.bz2` file extensions.

## 0.0.30 - 2024-05-11

- When a project's releases contain a mix of file names with and without an architecture, `ubi` will
  try one of the no-architecture names if it doesn't find any matches for the current architecture.
  An example of this is the `yt-dlp/yt-dlp` project, which has releases named `yt-dlp_linux` and
  `yt-dlp_linux_aarch64`.
- `ubi` is now always compiled with `rustls`, instead of using `openssl` on some platforms.

## 0.0.29 - 2023-12-17

- If there is only one match for the platform's OS and the release filename has no architecture in
  it, `ubi` will now pick that one (and hope that it works). This fixes an issue reported by
  @krisan. GH #48.
- As of this release there are no longer binaries built for MIPS on Linux. These targets have been
  demoted to tier 3 support by the Rust compiler.

## 0.0.28 - 2023-09-09

- Fixed a bug with tarballs that use the GNU sparse format. Such tarballs were not extracted
  properly, leading to the extracted executable being garbled. This was an issue with the macOS
  x86-64 release of ubi, which broke the `--self-upgrade` flag on that platform. Reported by Olaf
  Alders. GH #45.

## 0.0.27 - 2023-08-19

- The bootstrap script should handle more possible ARM processors correctly, including for the
  Raspberry Pi. Reported by Olaf Alders. GH #41.
- On macOS ARM, ubi will now pick an x86-64 macOS binary if no ARM binary is available. Reported by
  Olaf Alders. GH #44.

## 0.0.26 - 2023-06-03

- The bootstrap script has been updated to try to handle more operating systems and CPU
  architectures. In addition, you can bypass its platform detection entirely by setting a `FILENAME`
  environment variable, which should be the name of one of the
  [release file assets](https://github.com/houseabsolute/ubi/releases). Reported by Ole-Andreas
  Nylund. Addresses GH #38.
- On 32-bit platforms, `ubi` would always fail when given a `--matching` option on the command line.
  Reported by Ole-Andreas Nylund. Fixes #40.

## 0.0.25 - 2023-05-13

- Help output is now line-wrapped based on your terminal width.
- Fix handling of tarballs that contain a directory matching the project name. In such cases, `ubi`
  would extract that directory instead of looking for the binary _in_ the tarball. Reported by
  Rafael Bodill. GH #36.

## 0.0.24 - 2023-04-20

- Fixed a bug when there were multiple potential matching releases for a platform, and either none
  of the releases were 64-bit or the platform itself was not a 64-bit platform.

## 0.0.23 - 2023-04-11

- Fix match for the jq and mkcert projects. This expands the matching a bit on Linux x86 platforms
  to match "linux32" and "linux64". It also handles filenames with version strings like
  "mkcert-v1.4.4-linux-arm" properly. Previously, it treated the last bit after the "." in the
  version as an extension and rejected this as an invalid extension. Now there is a bit of a gross
  hack to check explicitly for versions in the filename that appear to be an extension. Addresses
  #34.

## 0.0.22 - 2023-04-02

- The `--self-upgrade` option now works on Windows. However, it leaves behind a binary named
  `ubi-old.exe` that must be deleted manually. Addresses #21.

## 0.0.21 - 2023-03-12

- Improved matching of OS and CPU architecture names in release asset names. This release should do
  a better job with more projects.

## 0.0.20 - 2023-03-04

- This release includes a number of changes to support building on many more platforms.
  - The full list of architectures that binaries are released for is:
    - FreeBSD x86-64 **new**
    - Linux x86-64
    - Linux aarch64 (aka arm64)
    - Linux arm (32-bit)
    - Linux i586 (x86 32-bit) **new**
    - Linux mips (32-bit) **new**
    - Linux mipsel (32-bit little-endian) **new**
    - Linux mips64 **new**
    - Linux mips64el (little-endian) **new**
    - Linux PowerPC (32-bit) **new**
    - Linux PowerPC64 **new**
    - Linux PowerPC64le (little-endian) **new**
    - Linux riscv64 **new**
    - Linux s390x **new**
    - NetBSD x86-64 **new**
    - Windows x86-64
    - Windows i686 (32-bit) **new**
    - Windows aarch64 (aka arm64) **new**
    - macOS x86-64
    - macOS aarch64 (aka arm64)
  - The code supports some other OS and CPU architectures internally, but I do not have any way to
    build these:
    - Fuchsia x86-64 and aarch64 - not supported by `cross`.
    - Illumos x86-64 - OpenSSL build fails with odd error about `granlib` executable.
    - Linux Sparc64 - not supported by OpenSSL.
    - Solaris x86-64 - supported by `cross` but building the [`mio`](https://lib.rs/crates/mio)
      crate fails.
    - Solaris Sparc - not supported by OpenSSL.
  - In order to do this, `ubi` now uses the [`openssl`](https://lib.rs/crates/openssl) crate under
    the hood instead of [`rustls`](https://lib.rs/crates/rustls). That's because `rustls` depends on
    [`ring`](https://lib.rs/crates/ring), which does not support nearly as many CPU architectures as
    OpenSSL. The `vendored` feature for the `openssl` crate is enabled, which causes it to compile
    and statically link a copy of OpenSSL into the resulting binary. This makes the resulting binary
    more portable at the cost of not using the system OpenSSL.

## 0.0.19 - 2023-02-18

- Fixed handling of bare executables on Windows. It would reject these because it wasn't expecting
  to download a file with a `.exe` extension.

## 0.0.18 - 2023-01-22

- Most errors no longer print out usage information. Now this is only printed for errors related to
  invalid CLI arguments. GH #22.
- Really fix handling of bare xz-compressed binaries. Based on PR #27 from Marco Fontani.
- Add support for bare bz-compressed binaries.

## 0.0.17 - 2022-10-29

- Fixed handling of xz-compressed tarballs. These were ignored even though there was code to handle
  them properly. Reported by Danny Kirkham. GH #24.

## 0.0.16 - 2022-10-04

- Fixed matching the "aarch64" architecture for macOS. At least with Go, these binaries end up
  labeled as "arm64" instead of "aarch64", and `ubi` should treat that as a match. Reported by Ajay
  Vijayakumar.

## 0.0.15 - 2022-09-05

- Added a `--self-upgrade` flag, which will use `ubi` to upgrade `ubi`. Note that this flag does not
  work on Windows.

## 0.0.14 - 2022-09-04

- Added a `--url` flag as an alternative to `--project`. This bypasses the need for using the GitHub
  API, so you don't have to worry about the API limits. This is a good choice for use in CI.

## 0.0.13 - 2022-09-01

- Releases are now downloaded using the GitHub REST API instead of trying to just download a tarball
  directly. This lets `ubi` download releases from private projects.

## 0.0.12 - 2022-07-04

- Bare xz-compressed binaries are now handled properly. Previously ubi would download and "install"
  the compressed file as an executable. Now ubi will uncompress this file properly. Based on PR #19
  from Marco Fontani.
- Fixed a bug in handling of xz-compressed tarballs. There was some support for this, but it wasn't
  complete. These should now be handled just like other compressed tarballs.

## 0.0.11 - 2022-07-03

- Improved handling of urls passed to `--project` so any path that contains an org/user and repo
  works. For example `https://github.com/houseabsolute/precious/releases` and
  `https://github.com/BurntSushi/ripgrep/pull/2049` will now work.
- All Linux binaries are now compiled with musl statically linked instead of dynamically linking
  glibc. This should increase portability.
- The Linux ARM target is now just "arm" instead of "armv7", without hard floats ("hf"). This should
  make the ARM binary more portable.

## 0.0.10 - 2022-07-02

- Fixed releases for Linux ARM64 and ARM 32-bit. The 32-bit release was getting uploaded as aarch64.

## 0.0.9 - 2022-07-02

- This release includes native binaries for Linux ARM64 and ARM (32-bit).
- Added a new flag, `--matching`, which can be used to pick a specific release file when there are
  multiple matching options for your OS and CPU architecture. Based on PR #18 from Marco Fontani.
  Fixes #17.
- When there multiple matches and `--matching` is not given, the same release file will always be
  picked. Previously this was not guaranteed.
- Improved filtering of 32-bit executables when running on 64-bit machines.

## 0.0.8 - 2022-04-25

- No code changes from the last release. The binary releases built by GitHub Actions now build on
  Ubuntu 18.04 instead of 20.04. This restores compatibility with systems using glibc 2.27. Reported
  by Olaf Alders. GH #16.
- This release also includes native ARM64 binaries for macOS 11+.

## 0.0.7 - 2022-04-23

- Include "x64" as a match for the `x86_64` architecture.

## 0.0.6 - 2021-01-15

- Changed CPU architecture matching to be stricter based on the current platform's CPU.
- Changed file extension mapping to work of an allowed list of extensions. This is stricter than the
  previous check, which just filtered out a few things like `.deb` and `.rpm`.

## 0.0.5 - 2021-01-15

- Include s390 and s390x in possible arch list. This also fixes a bug where that arch might be used
  when running `ubi` on any platform.
- Ignore `.deb` and `.rpm` files.
- Look for multiple valid files to download and prefer 64-bit binaries on 64-bit CPUs.

## 0.0.4 - 2021-01-15

- Add support for releases which are either the bare executable or a gzipped executable, like
  rust-analyzer.

## 0.0.3 - 2021-01-15

- Update tokio and other async deps to avoid panics and eliminate deprecated net2 crate from dep
  tree.

## 0.0.2 - 2021-01-09

- When running on Windows, add ".exe" to the user-supplied --exe name if it doesn't already have it.
  This makes it simpler to use ubi with the exact same invocation across platforms.

## 0.0.1 - 2021-01-07

- First release
