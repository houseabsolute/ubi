use anyhow::{anyhow, Context, Result};
use clap::{builder::Resettable, ArgMatches};
use clap_complete_command::Shell;
use cmd::cmd;
use log::{debug, error};
use std::{
    env,
    ffi::OsString,
    io::{self, Write},
    path::{Path, PathBuf},
    str::FromStr,
};
use ubi::{ColorChoice, ForgeType, Ubi, UbiBuilder};

mod cmd;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let matches = match completion_matches(env::args_os()) {
        Ok(Some(m)) => m,
        Ok(None) => cmd().get_matches(),
        Err(e) => e.exit(),
    };
    let res = init_logger_from_matches(&matches);
    if let Err(e) = res {
        eprintln!("Error creating logger: {e:?}");
        std::process::exit(126);
    }

    if let Some(shell) = matches.get_one::<Shell>("completion") {
        match generate_completions(*shell) {
            Ok(()) => std::process::exit(0),
            Err(e) => {
                error!("could not write completion script: {e:?}");
                std::process::exit(127);
            }
        }
    }

    let status = match make_ubi(&matches, env::current_exe) {
        Ok((mut u, old_exe)) => finish(u.install_binary().await, old_exe),
        Err(e) => {
            error!("{e:?}");
            127
        }
    };
    std::process::exit(status);
}

// People run `ubi --completion <shell>` from the same shell config that exports their `UBI_*`
// env vars. clap treats an arg set from its env var the same as one given on the command line,
// so those vars would conflict with `--completion`, or need `--project`, and the shell would
// get an error instead of a script. Nothing is installed here, so those settings don't matter.
// When `--completion` is on the command line, we parse with every env var detached. That
// includes `UBI_COLOR`, so only `--color` sets the color for this call. An error from that parse
// is returned as is, so that it only names things the user typed. Without `--completion`, we
// return `None` and leave everything to the normal parse.
fn completion_matches<I, T>(args: I) -> Result<Option<ArgMatches>, clap::Error>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let args = args.into_iter().map(Into::into).collect::<Vec<OsString>>();
    // No arg takes a value that starts with a hyphen, so this can only be the flag itself.
    let has_completion = args.iter().skip(1).any(|a| {
        a.to_str()
            .is_some_and(|a| a == "--completion" || a.starts_with("--completion="))
    });
    if !has_completion {
        return Ok(None);
    }

    cmd()
        .mut_args(|arg| arg.env(Resettable::Reset))
        .try_get_matches_from(args)
        .map(Some)
}

// Finding the current exe can fail, for example on Linux when `/proc` is not mounted. Only
// `--self-upgrade` needs it, so we take a function and only call it then. Tests pass a function
// that fails.
fn make_ubi(
    matches: &ArgMatches,
    current_exe: impl FnOnce() -> std::io::Result<PathBuf>,
) -> Result<(Ubi<'_>, Option<OldExe>)> {
    if matches.get_flag("self-upgrade") {
        let ubi_exe_path = current_exe().context("could not find path for current executable")?;
        let ubi_exe_path = resolve_exe_symlinks(&ubi_exe_path)?;
        return self_upgrade_ubi(
            &ubi_exe_path,
            matches.get_one::<u32>("min-age-days").copied(),
            cfg!(target_os = "windows"),
        );
    }

    let mut builder = UbiBuilder::new();
    if let Some(p) = matches.get_one::<String>("project") {
        builder = builder.project(p);
    }
    if let Some(t) = matches.get_one::<String>("tag") {
        builder = builder.tag(t);
    }
    if let Some(u) = matches.get_one::<String>("url") {
        builder = builder.url(u);
    }
    if let Some(dir) = matches.get_one::<String>("in") {
        builder = builder.install_dir(dir);
    }
    if let Some(m) = matches.get_one::<String>("matching") {
        builder = builder.matching(m);
    }
    if let Some(r) = matches.get_one::<String>("matching-regex") {
        builder = builder.matching_regex(r);
    }
    if let Some(e) = matches.get_one::<String>("exe") {
        builder = builder.exe(e);
    }
    if let Some(e) = matches.get_one::<String>("rename-exe-to") {
        builder = builder.rename_exe_to(e);
    }
    if matches.get_flag("extract-all") {
        builder = builder.extract_all();
    }
    if let Some(ft) = matches.get_one::<String>("forge") {
        builder = builder.forge(
            ForgeType::from_str(ft).with_context(|| format!("failed to parse forge type: {ft}"))?,
        );
    }
    if let Some(url) = matches.get_one::<String>("api-base-url") {
        builder = builder.api_base_url(url);
    }
    if let Some(days) = matches.get_one::<u32>("min-age-days") {
        builder = builder.min_age_days(*days);
    }
    if matches.get_flag("send-token-to-asset-links") {
        builder = builder.send_token_to_asset_links();
    }

    Ok((builder.build()?, None))
}

// On some platforms, like macOS, `env::current_exe` gives the path that was run, which can be a
// symlink to the real exe. Installing replaces the file at the install path, so without this we
// would replace the link with the new version and leave the real exe, and any other links to it,
// at the old version. We leave Windows alone, since `canonicalize` gives a `\\?\` path there, and
// the running exe is moved aside by its path.
#[cfg(not(target_os = "windows"))]
fn resolve_exe_symlinks(path: &Path) -> Result<PathBuf> {
    path.canonicalize()
        .with_context(|| format!("could not resolve the path `{}`", path.display()))
}

#[cfg(target_os = "windows")]
#[allow(clippy::unnecessary_wraps)]
fn resolve_exe_symlinks(path: &Path) -> Result<PathBuf> {
    Ok(path.to_path_buf())
}

// We take `is_windows` instead of checking the target OS here so the tests can check the Windows
// behavior on every platform.
fn self_upgrade_ubi(
    ubi_exe_path: &Path,
    min_age_days: Option<u32>,
    is_windows: bool,
) -> Result<(Ubi<'static>, Option<OldExe>)> {
    // The user may have installed ubi under another name, like `ubi-bin`, so we install the new
    // version under the running exe's own name. Otherwise we'd write a new `ubi` next to it and
    // leave the old version in place. `rename_exe_to` borrows the name for as long as the `Ubi`
    // lives, and the path is only made in `make_ubi`, so we leak it. This happens once per run.
    let exe_name = ubi_exe_path
        .file_name()
        .ok_or_else(|| {
            anyhow!(
                "executable path `{}` has no file name",
                ubi_exe_path.display()
            )
        })?
        .to_str()
        .ok_or_else(|| {
            anyhow!(
                "the file name in the executable path `{}` is not valid UTF-8, so ubi cannot \
                 upgrade itself under that name",
                ubi_exe_path.display()
            )
        })?;
    let install_name = self_upgrade_install_name(exe_name, is_windows);
    let replaces_running_exe = install_name == exe_name;
    let install_name: &'static str = Box::leak(install_name.to_string().into_boxed_str());
    let install_dir = ubi_exe_path
        .parent()
        .ok_or_else(|| anyhow!("executable path `{}` has no parent", ubi_exe_path.display()))?;
    let mut builder = UbiBuilder::new()
        .project("houseabsolute/ubi")
        .install_dir(install_dir)
        .rename_exe_to(install_name);
    if let Some(days) = min_age_days {
        builder = builder.min_age_days(days);
    }
    let ubi = builder.build()?;

    // We say this after the build, so that we don't promise an install that the build then rejects.
    if !replaces_running_exe {
        println!(
            "{exe_name} is running, so the new version will be installed at {}",
            install_dir.join(install_name).display(),
        );
    }

    // Windows won't let us replace the exe that is running, but it does let us rename it.
    let old_exe = if is_windows && replaces_running_exe {
        Some(OldExe::move_aside(ubi_exe_path)?)
    } else {
        None
    };

    Ok((ubi, old_exe))
}

// On Windows, a self-upgrade renames the running exe to `ubi-old.exe` and leaves it behind. If the
// user runs that file to upgrade again, we can't install over it while it runs. We can't know what
// it was called before it was moved aside, so we install the new version under the default name,
// `ubi.exe`.
fn self_upgrade_install_name(exe_name: &str, is_windows: bool) -> &str {
    if is_windows && exe_name.eq_ignore_ascii_case(OLD_EXE_NAME) {
        "ubi.exe"
    } else {
        exe_name
    }
}

fn finish(res: Result<()>, old_exe: Option<OldExe>) -> i32 {
    match res {
        Ok(()) => {
            if let Some(old_exe) = old_exe {
                println!(
                    "The self-upgrade operation left an old binary behind that must be deleted manually: {}",
                    old_exe.old.display(),
                );
            }
            0
        }
        Err(e) => {
            error!("{e:?}");
            if let Some(old_exe) = old_exe {
                old_exe.restore();
            }
            1
        }
    }
}

const OLD_EXE_NAME: &str = "ubi-old.exe";

struct OldExe {
    exe: PathBuf,
    old: PathBuf,
}

impl OldExe {
    fn move_aside(exe: &Path) -> Result<OldExe> {
        let mut old = exe.to_path_buf();
        old.set_file_name(OLD_EXE_NAME);
        debug!("renaming {} to {}", exe.display(), old.display());
        std::fs::rename(exe, &old)
            .with_context(|| format!("failed to rename {} to {}", exe.display(), old.display()))?;
        Ok(OldExe {
            exe: exe.to_path_buf(),
            old,
        })
    }

    // The installer writes the new exe to a temp file and renames it into place as its last step,
    // so a failed install should leave nothing at the exe path. If something is there anyway, the
    // rename replaces it, since the old exe is the one we know works.
    fn restore(self) {
        debug!("renaming {} to {}", self.old.display(), self.exe.display());
        if let Err(e) = std::fs::rename(&self.old, &self.exe) {
            error!(
                "Could not move the old binary at {} back to {}: {e}",
                self.old.display(),
                self.exe.display(),
            );
        }
    }
}

fn generate_completions(shell: Shell) -> io::Result<()> {
    let buf: &[u8] = match shell {
        Shell::Bash => include_bytes!(concat!(env!("OUT_DIR"), "/ubi.bash")),
        Shell::Carapace => include_bytes!(concat!(env!("OUT_DIR"), "/ubi.yaml")),
        Shell::Elvish => include_bytes!(concat!(env!("OUT_DIR"), "/ubi.elv")),
        Shell::Fish => include_bytes!(concat!(env!("OUT_DIR"), "/ubi.fish")),
        Shell::Nu => include_bytes!(concat!(env!("OUT_DIR"), "/ubi.nu")),
        Shell::PowerShell => include_bytes!(concat!(env!("OUT_DIR"), "/_ubi.ps1")),
        Shell::Zsh => include_bytes!(concat!(env!("OUT_DIR"), "/_ubi")),
        // `Shell` is non-exhaustive, so a newer `clap_complete_command` can add a shell that has
        // no arm here. We panic for that instead of telling the compiler it can't happen, which
        // would be undefined behavior.
        _ => unreachable!("there is no completion script for {shell:?}"),
    };
    io::stdout().write_all(buf)
}

pub(crate) fn init_logger_from_matches(matches: &ArgMatches) -> Result<()> {
    let level = if matches.get_flag("debug") {
        log::LevelFilter::Debug
    } else if matches.get_flag("verbose") {
        log::LevelFilter::Info
    } else if matches.get_flag("quiet") {
        log::LevelFilter::Error
    } else {
        log::LevelFilter::Warn
    };

    let color = match matches.get_one::<String>("color") {
        Some(c) => ColorChoice::from_str(c)
            .with_context(|| format!("failed to parse color choice: {c}"))?,
        None => ColorChoice::default(),
    };

    ubi::init_logger(level, color).context("failed to initialize the logger")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::tests::EnvGuard;
    use serial_test::serial;

    // A setting in the environment must not break `--completion`, even one that would conflict
    // with it, or need `--project`, if it were given as a flag.
    #[rstest::rstest]
    #[case::none(&[])]
    #[case::project_and_more(&[
        ("UBI_PROJECT", "houseabsolute/precious"),
        ("UBI_TAG", "v1.2.3"),
        ("UBI_IN", "/usr/local/bin"),
        ("UBI_EXE", "precious"),
        ("UBI_RENAME_EXE", "prec"),
        ("UBI_MATCHING", "musl"),
        ("UBI_MATCHING_REGEX", "musl$"),
        ("UBI_FORGE", "gitlab"),
        ("UBI_API_BASE_URL", "https://example.com/api/v4"),
        ("UBI_SEND_TOKEN_TO_ASSET_LINKS", "1"),
        ("UBI_COLOR", "never"),
    ])]
    #[case::url(&[
        ("UBI_URL", "https://example.com/some/file.tar.gz"),
        ("UBI_EXTRACT_ALL", "1"),
    ])]
    #[case::min_age_days_without_project(&[("UBI_MIN_AGE_DAYS", "7")])]
    #[case::tag_without_project(&[("UBI_TAG", "v1.2.3")])]
    #[case::invalid_values(&[("UBI_MIN_AGE_DAYS", "soon"), ("UBI_COLOR", "sometimes")])]
    #[serial]
    fn completion_ignores_env_vars(#[case] env: &[(&str, &str)]) {
        let _guard = EnvGuard::new(env);
        for args in [
            &["ubi", "--completion", "fish"][..],
            &["ubi", "--completion=fish", "--quiet", "--color", "always"],
        ] {
            let matches = completion_matches(args.iter().copied())
                .unwrap_or_else(|e| panic!("{args:?} should parse: {e}"))
                .expect("--completion was passed");
            assert!(matches!(
                matches.get_one::<Shell>("completion"),
                Some(Shell::Fish),
            ));
        }
    }

    // When the command line itself is wrong, the error must be about what the user typed. The
    // normal parse would name the env vars' args too, or report them instead of the real mistake.
    #[rstest::rstest]
    #[case::conflicting_flag(
        &["--in", "/usr/local/bin"],
        clap::error::ErrorKind::ArgumentConflict,
        "--in",
    )]
    #[case::two_log_levels(
        &["--verbose", "--debug"],
        clap::error::ErrorKind::ArgumentConflict,
        "--debug",
    )]
    #[case::unknown_flag(&["--nope"], clap::error::ErrorKind::UnknownArgument, "--nope")]
    #[serial]
    fn completion_errors_ignore_env_vars(
        #[case] args: &[&str],
        #[case] kind: clap::error::ErrorKind,
        #[case] names: &str,
    ) {
        let _guard = EnvGuard::new(&[
            ("UBI_PROJECT", "houseabsolute/precious"),
            ("UBI_TAG", "v1.2.3"),
            ("UBI_MIN_AGE_DAYS", "soon"),
            ("UBI_COLOR", "sometimes"),
        ]);
        let err = completion_matches(["ubi", "--completion", "fish"].iter().chain(args).copied())
            .unwrap_err();
        assert_eq!(err.kind(), kind);
        // The usage text after the first line names `--project` for every error.
        let message = err
            .to_string()
            .lines()
            .next()
            .unwrap_or_default()
            .to_string();
        assert!(message.contains(names), "{names} is not in: {message}");
        for arg in ["--project", "--tag", "--min-age-days", "--color"] {
            assert!(!message.contains(arg), "{arg} is in: {message}");
        }
    }

    #[test]
    #[serial]
    fn completion_with_an_unknown_shell_is_an_error() {
        let _guard = EnvGuard::new(&[]);
        let err = completion_matches(["ubi", "--completion", "nope"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::InvalidValue);
    }

    // These are left to the normal parse, which reads the env vars.
    #[rstest::rstest]
    #[case::install(&["ubi", "--project", "houseabsolute/precious"])]
    #[case::self_upgrade(&["ubi", "--self-upgrade"])]
    #[case::no_args(&["ubi"])]
    #[case::help(&["ubi", "--help"])]
    #[serial]
    fn completion_matches_is_none_for(#[case] args: &[&str]) {
        let _guard = EnvGuard::new(&[]);
        assert!(completion_matches(args.iter().copied()).unwrap().is_none());
    }

    // On Windows we move the running exe aside before the upgrade. If the upgrade fails, the user
    // must still have a working ubi, so we move the old exe back.
    #[test]
    fn a_failed_self_upgrade_restores_the_old_exe() -> Result<()> {
        let td = tempfile::tempdir()?;
        let exe = td.path().join("ubi.exe");
        std::fs::write(&exe, "old")?;

        let old_exe = OldExe::move_aside(&exe)?;
        let status = finish(Err(anyhow!("network is down")), Some(old_exe));

        assert_eq!(status, 1);
        assert_eq!(std::fs::read_to_string(&exe)?, "old");
        assert!(!td.path().join("ubi-old.exe").exists());

        Ok(())
    }

    #[test]
    fn a_successful_self_upgrade_keeps_the_new_exe() -> Result<()> {
        let td = tempfile::tempdir()?;
        let exe = td.path().join("ubi.exe");
        std::fs::write(&exe, "old")?;

        let old_exe = OldExe::move_aside(&exe)?;
        std::fs::write(&exe, "new")?;
        let status = finish(Ok(()), Some(old_exe));

        assert_eq!(status, 0);
        assert_eq!(std::fs::read_to_string(&exe)?, "new");
        assert_eq!(
            std::fs::read_to_string(td.path().join("ubi-old.exe"))?,
            "old"
        );

        Ok(())
    }

    // A failed install should not leave a file at the exe path, but if one is there, we still put
    // the old exe back.
    #[test]
    fn a_failed_self_upgrade_replaces_anything_at_the_exe_path() -> Result<()> {
        let td = tempfile::tempdir()?;
        let exe = td.path().join("ubi.exe");
        std::fs::write(&exe, "old")?;

        let old_exe = OldExe::move_aside(&exe)?;
        std::fs::write(&exe, "ne")?;
        let status = finish(Err(anyhow!("disk is full")), Some(old_exe));

        assert_eq!(status, 1);
        assert_eq!(std::fs::read_to_string(&exe)?, "old");

        Ok(())
    }

    #[test]
    #[serial]
    fn send_token_to_asset_links_reaches_the_builder() {
        let _guard = EnvGuard::new(&[]);
        let matches = cmd()
            .try_get_matches_from([
                "ubi",
                "--project",
                "houseabsolute/precious",
                "--send-token-to-asset-links",
            ])
            .unwrap();
        let (ubi, _) = make_ubi(&matches, || Err(std::io::Error::other("not used"))).unwrap();
        // `Ubi` has no getter for this, so we look at its debug output. The debug output is not in
        // the failure message, so a failed test can't print anything else from the `Ubi`.
        let debug = format!("{ubi:?}");
        assert!(
            debug.contains("send_token_to_asset_links: true"),
            "send_token_to_asset_links was not set",
        );
    }

    #[rstest::rstest]
    #[case::flag(&[], &["--min-age-days", "7"])]
    #[case::env(&[("UBI_MIN_AGE_DAYS", "7")], &[])]
    #[serial]
    fn self_upgrade_uses_min_age_days(#[case] env: &[(&str, &str)], #[case] args: &[&str]) {
        let _guard = EnvGuard::new(env);
        let matches = cmd()
            .try_get_matches_from(["ubi", "--self-upgrade"].iter().chain(args))
            .unwrap();
        let td = tempfile::tempdir().unwrap();
        let exe_path = td.path().join("ubi");
        // On Windows, a self-upgrade moves the current exe aside before installing, so it has to
        // exist.
        std::fs::write(&exe_path, "").unwrap();
        let (ubi, _) = make_ubi(&matches, || Ok(exe_path.clone())).unwrap();
        // `Ubi` has no getter for this, so we look at its debug output. The debug output is not in
        // the failure message, so a failed test can't print anything else from the `Ubi`.
        let debug = format!("{ubi:?}");
        assert!(
            debug.contains("min_age_days: Some(7)"),
            "min_age_days was not set to 7",
        );
    }

    // A user may have installed ubi under another name, like `ubi-bin`. A self-upgrade has to
    // replace that file, not write a new `ubi` next to it and leave the old one in place.
    #[test]
    #[serial]
    fn self_upgrade_replaces_the_running_exe_under_its_own_name() {
        let _guard = EnvGuard::new(&[]);
        let matches = cmd()
            .try_get_matches_from(["ubi", "--self-upgrade"])
            .unwrap();
        let td = tempfile::tempdir().unwrap();
        // The temp dir can be under a symlink, as on macOS, and a self-upgrade resolves those.
        let exe_path = td.path().canonicalize().unwrap().join("ubi-bin");
        // On Windows, a self-upgrade moves the current exe aside before installing, so it has to
        // exist.
        std::fs::write(&exe_path, "").unwrap();
        let (ubi, _) = make_ubi(&matches, || Ok(exe_path.clone())).unwrap();
        // `Ubi` has no getter for this, so we look at its debug output. The debug output is not in
        // the failure message, so a failed test can't print anything else from the `Ubi`.
        let debug = format!("{ubi:?}");
        assert!(
            debug.contains(&format!("install_path: {exe_path:?}")),
            "the install path was not {}",
            exe_path.display(),
        );
    }

    // On macOS, `env::current_exe` gives the path that was run, which can be a symlink. Installing
    // replaces the file at the install path, so we have to install over the real exe, or the link
    // would become the new version and the real exe would stay at the old one.
    #[cfg(target_family = "unix")]
    #[test]
    #[serial]
    fn self_upgrade_replaces_the_exe_that_a_symlink_points_to() {
        let _guard = EnvGuard::new(&[]);
        let matches = cmd()
            .try_get_matches_from(["ubi", "--self-upgrade"])
            .unwrap();
        let td = tempfile::tempdir().unwrap();
        let root = td.path().canonicalize().unwrap();
        let real_dir = root.join("opt");
        let link_dir = root.join("bin");
        std::fs::create_dir_all(&real_dir).unwrap();
        std::fs::create_dir_all(&link_dir).unwrap();
        let exe_path = real_dir.join("ubi-real");
        std::fs::write(&exe_path, "").unwrap();
        let link_path = link_dir.join("ubi");
        std::os::unix::fs::symlink(&exe_path, &link_path).unwrap();

        let (ubi, _) = make_ubi(&matches, || Ok(link_path.clone())).unwrap();
        // `Ubi` has no getter for this, so we look at its debug output. The debug output is not in
        // the failure message, so a failed test can't print anything else from the `Ubi`.
        let debug = format!("{ubi:?}");
        assert!(
            debug.contains(&format!("install_path: {exe_path:?}")),
            "the install path was not {}",
            exe_path.display(),
        );
    }

    // We install the new version under the running exe's name, and that name has to be a string.
    // The error should say that, and not that the path has no file name.
    #[cfg(target_family = "unix")]
    #[test]
    fn self_upgrade_error_for_a_name_that_is_not_utf8() {
        use std::os::unix::ffi::OsStrExt;

        let exe_path = Path::new("/some/dir").join(std::ffi::OsStr::from_bytes(b"ubi-\xff"));
        let Err(err) = self_upgrade_ubi(&exe_path, None, false) else {
            panic!("expected an error for a name that is not valid UTF-8");
        };
        assert!(
            err.to_string().contains("is not valid UTF-8"),
            "got error: {err}",
        );
    }

    // On Windows we move the running exe aside before installing over it. When we're running from
    // the `ubi-old.exe` that an earlier upgrade left behind, we install `ubi.exe` instead, so there
    // is nothing to move aside.
    #[rstest::rstest]
    #[case::running_exe("ubi.exe", "ubi.exe", true)]
    #[case::old_exe("ubi-old.exe", "ubi.exe", false)]
    #[serial]
    fn self_upgrade_on_windows(
        #[case] exe_name: &str,
        #[case] install_name: &str,
        #[case] moves_aside: bool,
    ) -> Result<()> {
        let _guard = EnvGuard::new(&[]);
        let td = tempfile::tempdir()?;
        let exe_path = td.path().join(exe_name);
        std::fs::write(&exe_path, "old")?;

        let (ubi, old_exe) = self_upgrade_ubi(&exe_path, None, true)?;
        assert_eq!(old_exe.is_some(), moves_aside);
        assert_eq!(exe_path.exists(), !moves_aside);
        assert!(td.path().join(OLD_EXE_NAME).exists());

        // `Ubi` has no getter for this, so we look at its debug output. The debug output is not in
        // the failure message, so a failed test can't print anything else from the `Ubi`.
        let install_path = td.path().join(install_name);
        let debug = format!("{ubi:?}");
        assert!(
            debug.contains(&format!("install_path: {install_path:?}")),
            "the install path was not {}",
            install_path.display(),
        );

        Ok(())
    }

    // On Windows, a self-upgrade leaves the old exe behind as `ubi-old.exe`. If the user runs that
    // file to upgrade again, we can't replace it while it runs, so we install `ubi.exe` instead.
    #[rstest::rstest]
    #[case::plain_name("ubi.exe", true, "ubi.exe")]
    #[case::other_name("ubi-bin.exe", true, "ubi-bin.exe")]
    #[case::old_exe("ubi-old.exe", true, "ubi.exe")]
    #[case::old_exe_in_upper_case("UBI-OLD.EXE", true, "ubi.exe")]
    #[case::old_exe_name_not_on_windows("ubi-old.exe", false, "ubi-old.exe")]
    fn self_upgrade_install_name_for(
        #[case] exe_name: &str,
        #[case] is_windows: bool,
        #[case] expect: &str,
    ) {
        assert_eq!(self_upgrade_install_name(exe_name, is_windows), expect);
    }

    // `env::current_exe` can fail, for example on Linux when `/proc` is not mounted. Only
    // `--self-upgrade` needs the path, so a normal install must still work.
    #[test]
    #[serial]
    fn install_works_when_current_exe_fails() {
        let _guard = EnvGuard::new(&[]);
        let matches = cmd()
            .try_get_matches_from(["ubi", "--project", "houseabsolute/precious"])
            .unwrap();
        if let Err(e) = make_ubi(&matches, failing_current_exe) {
            panic!("expected make_ubi to succeed, got error: {e:#}");
        }
    }

    #[test]
    #[serial]
    fn self_upgrade_fails_when_current_exe_fails() {
        let _guard = EnvGuard::new(&[]);
        let matches = cmd()
            .try_get_matches_from(["ubi", "--self-upgrade"])
            .unwrap();
        match make_ubi(&matches, failing_current_exe) {
            Ok(_) => panic!("expected make_ubi to fail"),
            Err(e) => assert_eq!(
                format!("{e:#}"),
                "could not find path for current executable: no /proc",
            ),
        }
    }

    fn failing_current_exe() -> std::io::Result<PathBuf> {
        Err(std::io::Error::other("no /proc"))
    }
}
