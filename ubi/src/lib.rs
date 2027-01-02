//! A library for downloading and installing pre-built binaries from GitHub, GitLab, or Forgejo
//! releases.
//!
//! UBI stands for "Universal Binary Installer". It downloads and installs pre-built binaries from
//! GitHub, GitLab, or Forgejo releases. It is designed to be used in shell scripts and other
//! automation.
//!
//! This project also ships a CLI tool named `ubi`. See [the project's GitHub
//! repo](https://github.com/houseabsolute/ubi) for more details on installing and using this tool.
//!
//! The main entry point for programmatic use is the [`UbiBuilder`] struct. Here is an example of its
//! usage:
//!
//! ```no_run
//! use ubi::UbiBuilder;
//!
//! // Any tokio runtime works. This one just doesn't need tokio's `rt-multi-thread` feature.
//! #[tokio::main(flavor = "current_thread")]
//! async fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     let mut ubi = UbiBuilder::new()
//!         .project("houseabsolute/precious")
//!         .install_dir("/usr/local/bin")
//!         .build()?;
//!
//!     ubi.install_binary().await?;
//!
//!     Ok(())
//! }
//! ```
//!
//! ## Installed Executable Naming
//!
//! If you call [`UbiBuilder::rename_exe_to`], the executable is installed with exactly that name.
//! No extension is added to it, not even `.exe` on Windows.
//!
//! Otherwise, the installed name is the value passed to [`UbiBuilder::exe`] if you set one, or the
//! project name if you didn't. This is the same whether the release is an archive file, a
//! compressed executable, or a bare executable. So if a tarball for `houseabsolute/precious`
//! contains `precious-linux-amd64`, it is installed as `precious`.
//!
//! If the file has one of these extensions for an executable or script, that extension is kept:
//!
//! - `.AppImage`
//! - `.bash`
//! - `.bat`
//! - `.cjs`
//! - `.cmd`
//! - `.exe`
//! - `.fish`
//! - `.jar`
//! - `.js`
//! - `.ksh`
//! - `.lua`
//! - `.mjs`
//! - `.phar`
//! - `.php`
//! - `.pl`
//! - `.ps1`
//! - `.py`
//! - `.pyz`
//! - `.rb`
//! - `.sh`
//! - `.tcl`
//! - `.vbs`
//! - `.zsh`
//!
//! For example, a file named `tool-linux.py` from a project named `tool` is installed as `tool.py`.
//! This only applies to bare files and files in an archive. For a compressed file like
//! `tool-linux.py.gz`, `ubi` only looks at the `.gz` extension, so it is installed as `tool`. On
//! Windows, if there is no extension to keep, `.exe` is added, unless the name already ends in
//! `.bat`, `.cmd`, `.exe`, or `.vbs`. If the name already ends in one of the extensions above and
//! `ubi` adds a different one, the new extension replaces the old one. For example,
//! `--exe tool.exe` with a file named `tool.bat` installs `tool.bat`.
//!
//! Using the project name instead of the file's own name makes sense because many projects put the
//! version or platform in their file names. For example, `rust-analyzer` provides releases as
//! compressed executables with names like `rust-analyzer-x86_64-apple-darwin` and
//! `rust-analyzer-x86_64-unknown-linux-musl`, so installing these as `rust-analyzer` seems like
//! better behavior.
//!
//! ## How `ubi` Finds the Right Release Artifact
//!
//! <div class="warning">Note that the exact set of steps that are followed to find a release
//! artifacts is not considered part of the API, and may change in any future release.</div>
//!
//! If you work on a project and you'd like to make sure that `ubi` can install it, please see [my
//! blog post, Naming Your Binary Executable
//! Releases](https://blog.urth.org/2023/04/16/naming-your-binary-executable-releases/) for more
//! details.
//!
//! When you call [`Ubi::install_binary`], it looks at the release assets (downloadable files) for a
//! project and tries to find the "right" asset for the platform it's running on. The matching logic
//! currently works like this:
//!
//! First it filters out assets with extensions it doesn't recognize. Right now this is anything that
//! doesn't match one of the following:
//!
//! - `.7z`
//! - `.AppImage` (Linux only)
//! - `.bat` (Windows only)
//! - `.bz2`
//! - `.bz`
//! - `.exe` (Windows only)
//! - `.gz`
//! - `.jar`
//! - `.phar`
//! - `.py`
//! - `.pyz`
//! - `.sh`
//! - `.tar.bz2`
//! - `.tar.bz`
//! - `.tar.gz`
//! - `.tar.xz`
//! - `.tar.zst`
//! - `.tar`
//! - `.tbz`
//! - `.tgz`
//! - `.txz`
//! - `.tzst`
//! - `.xz`
//! - `.zip`
//! - `.zst`
//! - No extension
//!
//! It tries to be careful about what constitutes an extension. It's common for release filenames to
//! include a dot (`.`) in the filename before something that's _not_ intended as an extension, for
//! example `some-tool.linux.amd64` or `some-tools-linux-x86-64-1.3.5.tar.gz`.
//!
//! If, after filtering for extensions, there's only one asset, it will try to install this one, on
//! the assumption that this project releases assets which are not platform-specific (like a shell
//! script) _or_ that this project only releases for one platform and you're running `ubi` on that
//! platform.
//!
//! If there are multiple matching assets, it will first filter them based on your platform. It does
//! this in several stages:
//!
//! - First it filters based on your OS, which is something like Linux, macOS, Windows, FreeBSD,
//!   etc. It looks at the asset filenames to see which ones match your OS, using a (hopefully
//!   complete) regex.
//! - Next it filters based on your CPU architecture, which is something like x86-64, ARM64,
//!   PowerPC, etc. Again, this is done with a regex. If no asset names your architecture, it keeps
//!   the assets that don't name any architecture instead, since a build with no architecture in its
//!   name may still work on yours. Windows on ARM64 can also run x86 programs by emulating them, so
//!   there, if no asset names ARM64, it keeps the x86-64 assets if there are any. If not, it keeps
//!   the assets that don't name any architecture, and if there are none of those either, it keeps
//!   the 32-bit x86 assets.
//! - If you are running on a Linux system using musl as its libc, it will also filter out anything
//!   _not_ compiled against musl. This filter looks to see if the file name contains an indication
//!   of which libc it was compiled against. Typically, this is something like "-gnu" or "-musl". If
//!   it does contain this indicator, names that are _not_ musl are filtered out. You can use the
//!   [`UbiBuilder::is_musl`] method to explicitly say that the platform is using musl. If this
//!   isn't set, then it will try to detect if you are using musl by looking at the output of `ldd
//!   /bin/ls`. However, if there is no libc indicator, the asset will still be included, but musl
//!   assets will be preferred over assets with no indication of which libc they use.
//!
//! At this point, any remaining assets should work on your platform, so if there's more than one
//! match, it attempts to pick the best one.
//!
//! - If you've provided a string to [`UbiBuilder::matching`], this is used as a filter at this
//!   point. If no asset contains the string, this returns an error.
//! - If your platform is macOS on ARM64 and any assets are ARM64 builds, it keeps only those. If
//!   there are no ARM64 assets but there is a universal asset with `all` in its name, it keeps only
//!   the universal assets.
//! - If you are on a 64-bit platform and some asset names show they are 64-bit, it drops the assets
//!   that don't.
//! - If some assets are builds for an x86-64 microarchitecture level, like `amd64v3` or
//!   `x86_64-v2`, and some are plain builds, it filters out the level builds. These need newer CPU
//!   features and can crash on an older CPU. If only level builds are left, it keeps them all.
//! - If some assets are `AppImage` files and some are archive files, it drops the archive files.
//!   An `AppImage` file holds everything the program needs to run, while an archive is often a
//!   bundle of the program and its support files, and `ubi` only installs the program from it
//!   unless you call [`UbiBuilder::extract_all`].
//! - If every asset left is an archive file, it drops each zip or 7z file that has a tarball with
//!   the same name apart from the extension, like `project.zip` next to `project.tar.gz`. Zip and
//!   7z files don't reliably record whether a file is executable, and `ubi` uses that to find the
//!   right file in a tarball, as described in the next section. A tarball with a different name is
//!   left alone, since it may be a different build, like debug symbols.
//!
//! Finally, if there are still multiple assets left, it sorts them by file name and picks the first
//! one. The sorting is done to make sure it always picks the same one every time it's run.
//!
//! ## How `ubi` Finds the Right Executable in an Archive File
//!
//! If the selected release artifact is an archive file (a tarball, zip, or 7z file), then `ubi`
//! will look inside the archive to find the right executable.
//!
//! It first tries to find a file matching the exact name of the project (plus an extension on
//! Windows). So for example, if you're installing
//! [`houseabsolute/precious`](https://github.com/houseabsolute/precious), it will look in the
//! archive for a file named `precious` on Unix-like systems and `precious.bat`, `precious.cmd`,
//! `precious.exe`, or `precious.vbs` on Windows. Note that if it finds an exact match, it does not
//! check the file's mode.
//!
//! If it can't find an exact match (or always, on Windows) it will look for a file that _starts
//! with_ the project name. This is mostly to account for projects that include things like
//! platforms or release names in their executables. Using
//! [`houseabsolute/precious`](https://github.com/houseabsolute/precious) as an example again, it
//! will match a file named `precious-linux-amd64` or `precious-v1.2.3`. In this case, it will
//! _rename_ the extracted file to `precious`. On Unix-like systems, if the archive is a tarball,
//! these partial matches will only be considered if the file's mode includes an executable bit. Zip
//! and 7z files don't reliably record whether a file is executable, so for those it guesses from
//! the name. It skips a partial match with an extension that isn't for a program, like
//! `precious.md`, `precious.toml`, or `precious.1.gz`, since that's most likely a doc or config
//! file. It also prefers a partial match with no extension over one with an extension like `.bash`,
//! which might be a shell completion file. On Windows, it looks for a partial match that is a
//! `.bat`, `.cmd`, `.exe`, or `.vbs` file, and the extracted file will be renamed to `precious`
//! plus that extension, like `precious.exe`.
//!
//! On Windows, if more than one file matches, it picks the `.exe` file first, then `.bat`, `.cmd`,
//! and `.vbs`, in that order. That's because the other files are often launchers for the `.exe`.
//! This order counts for more than an exact name, so `precious-x86_64.exe` beats `precious.cmd`.
//! An exact name only wins over a partial match with the same extension.
//!
//! ## Verifying Signed Attestations
//!
//! With the `attestations` feature, which is on by default, `ubi` checks any signed attestation or
//! signature it can find for a release asset before it installs from it. An attestation is a signed
//! statement about a file, which names the file by its SHA-256 digest. If one of these does not
//! verify, [`Ubi::install_binary`] returns an error and installs nothing.
//!
//! For a project on github.com, `ubi` asks GitHub for the attestations for the file. There are two
//! kinds:
//!
//! * Release attestations. GitHub signs one of these itself for every immutable release. It lists
//!   every asset in the release, and says which repo and tag the release is for. `ubi` checks that
//!   GitHub signed it, and that it is for the project and tag being installed.
//! * Build provenance attestations. A project makes these in a GitHub Actions workflow, with the
//!   `actions/attest` action or the older `actions/attest-build-provenance` action. `ubi` checks
//!   that the attestation was signed for a workflow run in the project's own repo. When that run
//!   was for a tag, the attestation only counts for the release with that tag, or for the tag you
//!   set.
//!
//! Most projects have neither of these, so by default it is not an error when there is nothing to
//! check. It is an error when GitHub says that a release is immutable but there is no release
//! attestation for the asset, or when you call [`UbiBuilder::require_attestation`] and nothing
//! verifies.
//!
//! `ubi` looks up attestations by the digest of the file it downloaded. If someone swaps a file on
//! a release that is not immutable, the new file has no attestations, which looks the same as a
//! project that never made any. So the default only protects an install from an immutable release.
//! Call [`UbiBuilder::require_attestation`] for a project that you know has attestations.
//!
//! Looking up attestations takes one more request to the GitHub API for each install. If that
//! request fails, `ubi` logs a warning and carries on, unless the release is immutable or you
//! called [`UbiBuilder::require_attestation`].
//!
//! To check a signature, `ubi` needs a trust root, which is the set of signing keys that GitHub and
//! Sigstore use. It has one built in, and when that one is too old, it fetches the current one
//! from `tuf-repo.github.com` or `tuf-repo-cdn.sigstore.dev`.
//!
//! On every forge, `ubi` also looks in the release for a signature made with `cosign`. That is
//! either a bundle for the asset, which is a file with the asset's name and `.sigstore.json` at
//! the end, or a checksum file that lists the asset and has such a bundle of its own. A signature
//! only means something when `ubi` knows who should have made it. For a project on github.com or
//! gitlab.com, it accepts a signature made by the project's own CI. For any other signer, call
//! [`UbiBuilder::cosign_identity`] and [`UbiBuilder::cosign_issuer`]. Without those, a bundle from
//! a signer that `ubi` can't confirm only gets a warning in the log, and does not count as a check.
//! With them, the install fails unless the release has a bundle from that signer that covers the
//! asset.
//!
//! A signature that was made in a CI run for a tag only counts for the release with that tag, or
//! for the tag you set. Any other `cosign` signature shows that the signer signed the file at some
//! point, not that the file belongs to this release. Someone who can change a release could put
//! back a signed file from an older release. The release attestation of an immutable release on
//! github.com does not have this gap.
//!
//! There are no checks at all when you set a `url`. GitHub attestations are not checked for GitLab
//! and Forgejo, for GitHub Enterprise Server, or for GitHub Enterprise Cloud with data residency.
//! Call [`UbiBuilder::skip_verification`] to turn the checks off.
//!
//! ## Features
//!
//! This crate offers these features:
//!
#![doc = document_features::document_features!()]

mod arch;
mod archive;
mod builder;
mod extension;
mod forge;
mod forgejo;
mod github;
mod gitlab;
mod installer;
mod os;
mod picker;
#[cfg(test)]
mod test;
#[cfg(test)]
mod test_log;
mod ubi;
#[cfg(feature = "attestations")]
mod verify;

pub use crate::{builder::UbiBuilder, forge::ForgeType, ubi::Ubi};

// The version of the `ubi` crate.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(feature = "logging")]
use fern::{
    colors::{Color, ColoredLevelConfig},
    Dispatch,
};
#[cfg(feature = "logging")]
use std::io::IsTerminal;

/// This determines whether `ubi` colorizes its logging output.
// It'd be nice to use clap::ValueEnum here, but then we'd need to add clap as a dependency for the
// library code, which would be annoying for downstream users who just want to use the library.
#[cfg(feature = "logging")]
#[derive(
    strum::AsRefStr,
    Clone,
    Copy,
    Debug,
    Default,
    strum::EnumString,
    PartialEq,
    Eq,
    strum::VariantNames,
)]
pub enum ColorChoice {
    /// Colorize output when stderr is a terminal and the `NO_COLOR` environment variable is not
    /// set to a value that asks us to disable color. Any value other than an empty string or `0`
    /// disables color.
    #[strum(serialize = "auto")]
    #[default]
    Auto,
    /// Always colorize output, even when stderr is not a terminal.
    #[strum(serialize = "always")]
    Always,
    /// Never colorize output.
    #[strum(serialize = "never")]
    Never,
}

/// Returns true if the `NO_COLOR` env var is set to a value that asks us to disable color.
///
/// <https://no-color.org/> says that any non-empty value disables color, regardless of what that
/// value is. We deviate from that in one place, by also treating `0` as unset. Someone who writes
/// `NO_COLOR=0` quite clearly means "do not disable color", and honoring the spec to the letter
/// here would do the opposite of what they asked for.
#[cfg(feature = "logging")]
fn no_color_is_set() -> bool {
    std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty() && v.to_str() != Some("0"))
}

#[cfg(feature = "logging")]
impl ColorChoice {
    fn use_color(self) -> bool {
        self.use_color_for(std::io::stderr().is_terminal())
    }

    // This takes the terminal check as an argument so tests can try both answers. Tests almost
    // never run with stderr on a terminal, so without this they could only ever check one.
    fn use_color_for(self, stderr_is_terminal: bool) -> bool {
        match self {
            ColorChoice::Always => true,
            ColorChoice::Never => false,
            ColorChoice::Auto => !no_color_is_set() && stderr_is_terminal,
        }
    }
}

/// This function initializes logging for the application. It's public for the sake of the `ubi`
/// binary, but it lives in the library crate so that test code can also enable logging.
///
/// # Errors
///
/// This can return a `log::SetLoggerError` error.
#[cfg(feature = "logging")]
pub fn init_logger(level: log::LevelFilter, color: ColorChoice) -> Result<(), log::SetLoggerError> {
    let dispatch = if color.use_color() {
        // Error, warning, and info messages are all meant for the user to read, so the whole line
        // gets a color. Debug and trace messages are diagnostics, so they're dimmed to keep them
        // out of the way of the messages that matter. Note that we cannot use plain black or
        // white anywhere here, since either one is unreadable against a terminal background of
        // the same color. Bright black is fine, since it renders as gray.
        let line_colors = ColoredLevelConfig::new()
            .error(Color::Red)
            .warn(Color::Yellow)
            .info(Color::Green)
            .debug(Color::BrightBlack)
            .trace(Color::BrightBlack);
        // Debug and trace share a line color, so debug's level name is highlighted against it to
        // tell the two apart.
        let level_colors = line_colors.debug(Color::Cyan);

        Dispatch::new().format(move |out, message, record| {
            out.finish(format_args!(
                "{color_line}[{target}][{level}{color_line}] {message}\x1B[0m",
                color_line = format_args!(
                    "\x1B[{}m",
                    line_colors.get_color(&record.level()).to_fg_str()
                ),
                target = record.target(),
                level = level_colors.color(record.level()),
                message = message,
            ));
        })
    } else {
        Dispatch::new().format(|out, message, record| {
            out.finish(format_args!(
                "[{target}][{level}] {message}",
                target = record.target(),
                level = record.level(),
                message = message,
            ));
        })
    };

    dispatch
        .level(level)
        // This is very noisy.
        .level_for("hyper", log::LevelFilter::Error)
        .chain(std::io::stderr())
        .apply()
}

#[cfg(all(test, feature = "logging"))]
mod color_choice_tests {
    use super::ColorChoice;
    use serial_test::serial;
    use std::env;

    /// Sets `NO_COLOR` to the given value and restores the original value when dropped.
    struct NoColorGuard(Option<std::ffi::OsString>);

    impl NoColorGuard {
        fn new(value: Option<&str>) -> Self {
            let saved = env::var_os("NO_COLOR");
            match value {
                Some(v) => env::set_var("NO_COLOR", v),
                None => env::remove_var("NO_COLOR"),
            }
            NoColorGuard(saved)
        }
    }

    impl Drop for NoColorGuard {
        fn drop(&mut self) {
            match self.0.take() {
                Some(v) => env::set_var("NO_COLOR", v),
                None => env::remove_var("NO_COLOR"),
            }
        }
    }

    #[test]
    #[serial]
    fn always_and_never_ignore_no_color_and_the_terminal() {
        for no_color in [None, Some(""), Some("0"), Some("1")] {
            let _guard = NoColorGuard::new(no_color);
            for is_terminal in [true, false] {
                assert!(
                    ColorChoice::Always.use_color_for(is_terminal),
                    "Always with NO_COLOR={no_color:?} and is_terminal={is_terminal}"
                );
                assert!(
                    !ColorChoice::Never.use_color_for(is_terminal),
                    "Never with NO_COLOR={no_color:?} and is_terminal={is_terminal}"
                );
            }
        }
    }

    #[test]
    #[serial]
    fn auto_respects_no_color() {
        // A meaningfully set `NO_COLOR` disables color even when stderr is a terminal.
        // Only an exact `0` counts as unset, so `00` and `false` still disable color.
        for no_color in ["1", "true", "yes", "false", "00", "anything at all"] {
            let _guard = NoColorGuard::new(Some(no_color));
            for is_terminal in [true, false] {
                assert!(
                    !ColorChoice::Auto.use_color_for(is_terminal),
                    "Auto with NO_COLOR={no_color} and is_terminal={is_terminal}"
                );
            }
        }
    }

    #[test]
    #[serial]
    fn auto_matches_stderr_is_a_terminal_when_no_color_is_not_meaningfully_set() {
        // An unset, empty, or `0` value all mean "the user did not ask us to disable color".
        for no_color in [None, Some(""), Some("0")] {
            let _guard = NoColorGuard::new(no_color);
            for is_terminal in [true, false] {
                assert_eq!(
                    ColorChoice::Auto.use_color_for(is_terminal),
                    is_terminal,
                    "Auto with NO_COLOR={no_color:?} and is_terminal={is_terminal}"
                );
            }
        }
    }
}

#[cfg(test)]
mod feature_docs_tests {
    // `document_features!()` silently skips any feature without a `##` comment in Cargo.toml, so
    // this makes sure each feature we define shows up in the crate docs.
    #[test]
    fn docs_list_every_feature() {
        let docs = document_features::document_features!();
        let cargo_toml = include_str!("../Cargo.toml");
        // This goes line by line, rather than splitting on "\n[features]\n", since Cargo.toml has
        // CRLF line endings when it's checked out on Windows.
        let features = cargo_toml
            .lines()
            .map(str::trim)
            .skip_while(|l| *l != "[features]")
            .skip(1)
            .take_while(|l| !l.starts_with('['))
            .filter(|l| !l.starts_with('#') && !l.is_empty())
            .filter_map(|l| l.split_once('=').map(|(name, _)| name.trim()))
            .filter(|name| *name != "default")
            .collect::<Vec<_>>();
        assert_ne!(features, [] as [&str; 0]);

        for feature in features {
            assert!(
                docs.contains(&format!("**`{feature}`**")),
                "the crate docs do not list the `{feature}` feature",
            );
        }
    }
}
