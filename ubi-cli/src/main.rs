use anyhow::{anyhow, Context, Result};
use clap::{
    builder::{BoolishValueParser, Resettable},
    Arg, ArgAction, ArgGroup, ArgMatches, Command,
};
use clap_complete_command::Shell;
use log::{debug, error};
use std::{
    env,
    ffi::OsString,
    io::{self, Write},
    path::{Path, PathBuf},
    str::FromStr,
};
use strum::VariantNames;
use ubi::{ColorChoice, ForgeType, Ubi, UbiBuilder};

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

const MAX_TERM_WIDTH: usize = 100;

#[allow(clippy::too_many_lines)]
fn cmd() -> Command {
    Command::new("ubi")
        .version(env!("CARGO_PKG_VERSION"))
        .author("Dave Rolsky <autarch@urth.org>")
        .about("The universal binary release installer")
        .arg(env_arg(
            Arg::new("project")
                .long("project")
                .short('p')
                .help(concat!(
                    "The project you want to install, like houseabsolute/precious",
                    " or https://github.com/houseabsolute/precious. You cannot pass",
                    " this when `--url` is passed.",
                )),
            "UBI_PROJECT",
        ))
        .arg(env_arg(
            Arg::new("tag")
                .long("tag")
                .short('t')
                .requires("project")
                .help(concat!(
                    "The tag to download. Defaults to the latest release.",
                    " This can only be passed with `--project`. You cannot pass this when",
                    " `--url` or `--min-age-days` are passed.",
                )),
            "UBI_TAG",
        ))
        .arg(env_arg(
            Arg::new("url")
                .long("url")
                .short('u')
                .conflicts_with_all(["tag", "project"])
                .help(concat!(
                    "The url of the file to download. This can be provided instead of a project",
                    " or tag. This will not look up releases with the forge site's API, so you",
                    " will never hit its API limits. With this parameter, you do not need to set a",
                    " token env var except for private repos. You cannot pass this when",
                    " `--project`, `--tag`, `--min-age-days`, or `--send-token-to-asset-links` are",
                    " passed. If the URL has fewer",
                    " than two path segments, you must also pass `--exe` or `--extract-all`, since",
                    " ubi can't guess the executable name from it. This can also be a GitHub API",
                    " asset URL. For GitHub Enterprise, also pass `--api-base-url`."
                )),
            "UBI_URL",
        ))
        .arg(env_arg(
            Arg::new("in")
                .long("in")
                .short('i')
                .help("The directory in which the binary should be placed. Defaults to ./bin."),
            "UBI_IN",
        ))
        .arg(env_arg(
            Arg::new("exe")
                .long("exe")
                .short('e')
                .help(concat!(
                    "The name of the executable to look for in an archive file. By default this is the",
                    " same as the project name, so for houseabsolute/precious we look for `precious` or",
                    " `precious.exe`. When running on Windows the `.exe` suffix will be added, as needed.",
                    " Unless you pass `--rename-exe`, this is also the name the executable is installed",
                    " as, including when the release file is a bare or compressed executable. This does",
                    " not change which release file is downloaded. You cannot pass this when",
                    " `--extract-all` is passed.",
                )),
            "UBI_EXE",
        ))
        .arg(env_arg(
            Arg::new("rename-exe-to")
                .long("rename-exe")
                .help(concat!(
                    "The name to use for the executable after it is unpacked. By default this is the same",
                    " as the name of the file passed for the `--exe` flag. If that flag isn't passed, this",
                    " is the same as the name of the project. Note that when passed, this name is used as-is,",
                    " so on Windows, `.exe` will not be appended to the name given. You cannot pass this",
                    " when `--extract-all` is passed.",
                )),
            "UBI_RENAME_EXE",
        ))
        .arg(bool_env_arg(
            Arg::new("extract-all")
                .long("extract-all")
                .action(ArgAction::SetTrue)
                // `SetTrue` defaults to a value parser that only accepts "true" and "false". That's
                // too strict for an env var, where people will reasonably write `UBI_EXTRACT_ALL=1`.
                .value_parser(BoolishValueParser::new())
                .conflicts_with_all(["exe", "rename-exe-to"])
                .help(concat!(
                    "Pass this to tell `ubi` to extract all files from the archive. By default",
                    " `ubi` will only extract an executable from an archive file. But if this is",
                    " true, it will simply unpack the archive file. If all of the contents of the",
                    " archive file share a top-level directory, that directory will be removed",
                    " during unpacking. In other words, if an archive contains",
                    " `./project/some-file` and `./project/docs.md`, it will extract them as",
                    " `some-file` and `docs.md`. You cannot pass this when `--exe` or",
                    " `--rename-exe` are passed.",
                )),
            "UBI_EXTRACT_ALL",
        ))
        .arg(env_arg(
            Arg::new("min-age-days")
                .long("min-age-days")
                .value_parser(clap::value_parser!(u32))
                .requires("project")
                .conflicts_with_all(["tag", "url"])
                .help(concat!(
                    "Minimum age in days for releases. Only releases at least this many days old",
                    " will be installed. This is useful for mitigating supply chain attacks. It's",
                    " especially useful for projects that use GitHub's immutable releases",
                    " feature. This can only be passed with `--project` or `--self-upgrade`.",
                    " You cannot pass this with `--tag` or `--url`.",
                )),
            "UBI_MIN_AGE_DAYS",
        ))
        .arg(env_arg(
            Arg::new("matching")
                .long("matching")
                .short('m')
                .help(concat!(
                    "A string that will be matched against the release filename when there are",
                    " multiple matching files for your OS/arch. For example, there may be",
                    " multiple releases for an OS/arch that differ by compiler (MSVC vs. gcc)",
                    " or linked libc (glibc vs. musl). Note that this will be ignored if there",
                    " is only one matching release filename for your OS/arch.",
                )),
            "UBI_MATCHING",
        ))
        .arg(env_arg(
            Arg::new("matching-regex")
                .long("matching-regex")
                .short('r')
                .help(concat!(
                    "A regular expression string that will be matched against release filenames before",
                    " matching against your OS/arch. If the pattern yields a single match, that release",
                    " will be selected. If no matches are found, this will result in an error.",
                )),
            "UBI_MATCHING_REGEX",
        ))
        .arg(env_arg(
            Arg::new("forge")
                .long("forge")
                .value_parser(clap::builder::PossibleValuesParser::new(
                    ForgeType::VARIANTS,
                ))
                .help(concat!(
                    "The forge to use. If this isn't passed, then the value of `--project` or `--url`",
                    " will be checked for codeberg.org (Forgejo) or gitlab.com (GitLab). If this",
                    " contains any other domain _or_ if it does not have a domain at all, then the",
                    " default is GitHub.",
                )),
            "UBI_FORGE",
        ))
        .arg(env_arg(
            Arg::new("api-base-url")
                .long("api-base-url")
                .help(concat!(
                    "The base URL for the forge site's API. This is useful for testing or if you want",
                    " to operate against an Enterprise version of GitHub or GitLab. This should be",
                    " the full URL to the root of the API, such as",
                    " `https://github.my-corp.example.com/api/v3` for GitHub Enterprise or",
                    " `https://gitlab.my-corp.example.com/api/v4` for GitLab. If the forge lives under",
                    " a path, like `https://my-corp.example.com/gitlab/api/v4`, then `ubi` strips",
                    " that path from a project URL or `--url` on the same host before it looks for",
                    " the project name.",
                )),
            "UBI_API_BASE_URL",
        ))
        .arg(bool_env_arg(
            Arg::new("send-token-to-asset-links")
                .long("send-token-to-asset-links")
                .action(ArgAction::SetTrue)
                .value_parser(BoolishValueParser::new())
                .conflicts_with("url")
                .help(concat!(
                    "Send the forge token with a release asset download even when the asset's",
                    " link points to another host. By default, the token only goes to the forge's",
                    " own API and project URLs. Use this for a self-hosted GitLab or Forgejo",
                    " server whose asset links use its external URL when you reach its API at",
                    " another URL, like an internal host name. Only use this with a forge and",
                    " project you trust, since anyone who can edit a release can point its asset",
                    " links at any host. This includes plain `http` links, where anyone on the",
                    " network path can read the token. You cannot pass this when `--url` is passed.",
                )),
            "UBI_SEND_TOKEN_TO_ASSET_LINKS",
        ))
        .arg(bool_env_arg(
            Arg::new("require-attestation")
                .long("require-attestation")
                .action(ArgAction::SetTrue)
                .value_parser(BoolishValueParser::new())
                .conflicts_with_all(["no-verify", "url"])
                .help(concat!(
                    "Fail unless the release asset has a signed attestation or a cosign signature",
                    " that verifies. By default, ubi checks any of these that it finds for a",
                    " release asset, and one that does not verify stops the install, but it is not",
                    " an error when there is nothing to check. Use this when you know that a",
                    " project signs its releases. You cannot pass this when `--no-verify` or",
                    " `--url` is passed.",
                )),
            "UBI_REQUIRE_ATTESTATION",
        ))
        .arg(bool_env_arg(
            Arg::new("no-verify")
                .long("no-verify")
                .action(ArgAction::SetTrue)
                .value_parser(BoolishValueParser::new())
                .conflicts_with_all(["cosign-identity", "cosign-issuer", "require-attestation"])
                .help(concat!(
                    "Install without checking any signed attestations or signatures. Use this",
                    " when a check can't work, for example on a network that can't reach the",
                    " servers that ubi gets the current trust roots from. You cannot pass this",
                    " when `--require-attestation`, `--cosign-identity`, or `--cosign-issuer` is",
                    " passed.",
                )),
            "UBI_NO_VERIFY",
        ))
        .arg(env_arg(
            Arg::new("cosign-identity")
                .long("cosign-identity")
                .value_name("regex")
                .requires("cosign-issuer")
                .conflicts_with("url")
                .help(concat!(
                    "The identity that signs this project's releases with cosign, as a regex that",
                    " has to match the whole identity. For a release signed in CI this is the URL",
                    " of the workflow, and for a person or service account it is an email",
                    " address. With this, the install fails unless the release has a cosign",
                    " bundle from this signer for the file. Without it, ubi accepts a signature",
                    " from the project's own CI on github.com or gitlab.com, and only warns about",
                    " any other signer. You must pass `--cosign-issuer` too. You cannot pass this",
                    " when `--no-verify` or `--url` is passed.",
                )),
            "UBI_COSIGN_IDENTITY",
        ))
        .arg(env_arg(
            Arg::new("cosign-issuer")
                .long("cosign-issuer")
                .value_name("url")
                .requires("cosign-identity")
                .conflicts_with("url")
                .help(concat!(
                    "The issuer of the identity that signs this project's releases with cosign.",
                    " This is the URL of the service that the signer logged in with, like",
                    " `https://token.actions.githubusercontent.com` for GitHub Actions. It has to",
                    " match exactly. You must pass `--cosign-identity` too. You cannot pass this",
                    " when `--no-verify` or `--url` is passed.",
                )),
            "UBI_COSIGN_ISSUER",
        ))
        .arg(env_arg(
            Arg::new("color")
                .long("color")
                .value_parser(clap::builder::PossibleValuesParser::new(
                    ColorChoice::VARIANTS,
                ))
                .default_value("auto")
                .help(concat!(
                    "When to colorize output. The default, `auto`, colorizes output when stderr is",
                    " a terminal and the `NO_COLOR` environment variable is not set. Setting",
                    " `NO_COLOR` to the empty string or to `0` is treated as not setting it at all.",
                )),
            "UBI_COLOR",
        ))
        .arg(
            Arg::new("self-upgrade")
                .long("self-upgrade")
                .conflicts_with_all([
                    "api-base-url",
                    "completion",
                    "cosign-identity",
                    "cosign-issuer",
                    "exe",
                    "extract-all",
                    "forge",
                    "in",
                    "matching",
                    "matching-regex",
                    "project",
                    "rename-exe-to",
                    "require-attestation",
                    "send-token-to-asset-links",
                    "tag",
                    "url",
                ])
                .action(ArgAction::SetTrue)
                .help(concat!(
                    "Use ubi to upgrade to the latest version of ubi. This requires the new",
                    " release to have a signed attestation that verifies, unless you pass",
                    " `--no-verify`. You can also pass `--min-age-days` with this, but not flags",
                    " that choose what to install or where.",
                )),
        )
        .arg(
            Arg::new("completion")
                .long("completion")
                .value_name("shell")
                .conflicts_with_all([
                    "api-base-url",
                    "cosign-identity",
                    "cosign-issuer",
                    "exe",
                    "extract-all",
                    "forge",
                    "in",
                    "matching",
                    "matching-regex",
                    "min-age-days",
                    "no-verify",
                    "project",
                    "rename-exe-to",
                    "require-attestation",
                    "self-upgrade",
                    "send-token-to-asset-links",
                    "tag",
                    "url",
                ])
                .value_parser(clap::builder::EnumValueParser::<Shell>::new())
                .help(concat!(
                    "Generate the completion script for the specified shell. You cannot pass",
                    " flags that choose what to install or where with this.",
                )),
        )
        .arg(
            Arg::new("verbose")
                .short('v')
                .long("verbose")
                .action(ArgAction::SetTrue)
                .help("Enable verbose output."),
        )
        .arg(
            Arg::new("debug")
                .short('d')
                .long("debug")
                .action(ArgAction::SetTrue)
                .help("Enable debugging output."),
        )
        .arg(
            Arg::new("quiet")
                .short('q')
                .long("quiet")
                .action(ArgAction::SetTrue)
                .help("Suppresses most output."),
        )
        .group(
            ArgGroup::new("require one of")
                .args(["project", "url", "self-upgrade", "completion"])
                .required(true),
        )
        .group(
            ArgGroup::new("log-level")
                .args(["verbose", "debug", "quiet"]),
        )
        .max_term_width(MAX_TERM_WIDTH)
}

/// `Arg::env` reads the env var when it's called and treats a var set to the empty string as a
/// present-but-empty value. We want an empty var to mean "not set at all", so that a script can do
/// `UBI_TAG=$SOME_VAR ubi ...` without caring whether `$SOME_VAR` is empty. Since `Arg::env` reads
/// the var here and now, we get that behavior by simply not attaching the env var when it's empty.
fn env_arg(arg: Arg, name: &'static str) -> Arg {
    if env::var_os(name).is_some_and(|v| v.is_empty()) {
        arg
    } else {
        arg.env(name)
    }
}

/// clap treats an arg as _present_ whenever its env var is attached and set, and a present arg
/// participates in `conflicts_with_all` checks regardless of its parsed boolean value. So for a
/// boolean flag like `--extract-all`, attaching the env var for a falsy value (e.g.
/// `UBI_EXTRACT_ALL=0`) would still make clap treat `--extract-all` as present and trigger
/// conflicts with `--exe`/`--rename-exe`, even though the flag's parsed value is `false`. To
/// avoid that, we don't attach the env var at all when its value is empty or falsy, which mirrors
/// what `env_arg` already does for the empty case.
///
/// The falsy literals mirror clap's own `FALSE_LITERALS` in
/// `clap_builder::util::str_to_bool`, which are `pub(crate)` and so can't be imported directly.
/// This list must be kept in sync with that one.
fn bool_env_arg(arg: Arg, name: &'static str) -> Arg {
    const FALSE_LITERALS: &[&str] = &["n", "no", "f", "false", "off", "0"];
    if env::var_os(name).is_some_and(|v| {
        let v = v.to_string_lossy();
        v.is_empty() || FALSE_LITERALS.contains(&v.to_lowercase().as_str())
    }) {
        arg
    } else {
        arg.env(name)
    }
}

// A reader that stops early, as in `ubi --completion fish | head -1`, closes the pipe. That is the
// reader's choice and not a failure, so we don't report it.
fn generate_completions(shell: Shell) -> io::Result<()> {
    match write_completions(shell, &mut io::stdout()) {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        res => res,
    }
}

// The generators panic when a write fails. Writing to memory first can't fail, and it lets us
// return the real write error to the caller. We flush here because `main` exits right after this,
// and an error from the flush at exit would be lost.
fn write_completions(shell: Shell, out: &mut dyn Write) -> io::Result<()> {
    let mut script = Vec::new();
    shell.generate(&mut cmd(), &mut script);
    out.write_all(&script)?;
    out.flush()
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
            matches.get_flag("no-verify"),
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
    if matches.get_flag("require-attestation") {
        builder = builder.require_attestation();
    }
    if matches.get_flag("no-verify") {
        builder = builder.skip_verification();
    }
    if let Some(identity) = matches.get_one::<String>("cosign-identity") {
        builder = builder.cosign_identity(identity);
    }
    if let Some(issuer) = matches.get_one::<String>("cosign-issuer") {
        builder = builder.cosign_issuer(issuer);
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
    no_verify: bool,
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
    // Every release of ubi since v0.13.0 is an immutable release, which GitHub signs an attestation
    // for. So a release with no attestation is either too old to upgrade to this way, or something
    // is wrong with it. The check needs servers that some networks block, and a user there still
    // has to be able to upgrade, so they can turn it off.
    builder = if no_verify {
        builder.skip_verification()
    } else {
        builder.require_attestation()
    };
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

#[cfg(test)]
mod tests {
    use super::*;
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

    // `Shell` is non-exhaustive, so this also covers any shell that a newer
    // `clap_complete_command` adds.
    #[test]
    #[serial]
    fn every_shell_gets_a_completion_script() {
        use clap::ValueEnum;

        let _guard = EnvGuard::new(&[]);
        for shell in Shell::value_variants() {
            let mut script = Vec::new();
            write_completions(*shell, &mut script).unwrap();
            let script = String::from_utf8(script).unwrap();
            assert!(
                script.contains("self-upgrade"),
                "the {shell:?} script does not mention --self-upgrade",
            );
        }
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

    /// Every env var the CLI knows about. The test guard clears all of these before each test so
    /// that a variable set in the developer's own shell cannot influence the results.
    const ALL_ENV_VARS: &[&str] = &[
        "UBI_API_BASE_URL",
        "UBI_COLOR",
        "UBI_COSIGN_IDENTITY",
        "UBI_COSIGN_ISSUER",
        "UBI_EXE",
        "UBI_EXTRACT_ALL",
        "UBI_FORGE",
        "UBI_IN",
        "UBI_MATCHING",
        "UBI_MATCHING_REGEX",
        "UBI_MIN_AGE_DAYS",
        "UBI_NO_VERIFY",
        "UBI_PROJECT",
        "UBI_RENAME_EXE",
        "UBI_REQUIRE_ATTESTATION",
        "UBI_SEND_TOKEN_TO_ASSET_LINKS",
        "UBI_TAG",
        "UBI_URL",
    ];

    /// Clears all `UBI_*` vars, sets the given ones, and restores the original environment when
    /// dropped. Tests using this must be `#[serial]`, since the environment is process-global.
    struct EnvGuard {
        saved: Vec<(&'static str, Option<OsString>)>,
    }

    impl EnvGuard {
        fn new(vars: &[(&str, &str)]) -> Self {
            let saved = ALL_ENV_VARS
                .iter()
                .map(|name| (*name, env::var_os(name)))
                .collect();
            for name in ALL_ENV_VARS {
                env::remove_var(name);
            }
            for (name, value) in vars {
                debug_assert!(
                    ALL_ENV_VARS.contains(name),
                    "{name} is not listed in ALL_ENV_VARS; add it there so EnvGuard can restore it",
                );
                env::set_var(name, value);
            }
            Self { saved }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for (name, value) in &self.saved {
                match value {
                    Some(v) => env::set_var(name, v),
                    None => env::remove_var(name),
                }
            }
        }
    }

    #[test]
    #[serial]
    fn tag_from_env() {
        let _guard = EnvGuard::new(&[("UBI_TAG", "v1.2.3")]);
        let matches = cmd()
            .try_get_matches_from(["ubi", "--project", "houseabsolute/precious"])
            .unwrap();
        assert_eq!(
            matches.get_one::<String>("tag").map(String::as_str),
            Some("v1.2.3"),
        );
    }

    #[test]
    #[serial]
    fn tag_flag_overrides_env() {
        let _guard = EnvGuard::new(&[("UBI_TAG", "v1.2.3")]);
        let matches = cmd()
            .try_get_matches_from([
                "ubi",
                "--project",
                "houseabsolute/precious",
                "--tag",
                "v4.5.6",
            ])
            .unwrap();
        assert_eq!(
            matches.get_one::<String>("tag").map(String::as_str),
            Some("v4.5.6"),
        );
    }

    #[test]
    #[serial]
    fn empty_tag_env_is_unset() {
        let _guard = EnvGuard::new(&[("UBI_TAG", "")]);
        let matches = cmd()
            .try_get_matches_from(["ubi", "--project", "houseabsolute/precious"])
            .unwrap();
        assert_eq!(matches.get_one::<String>("tag"), None);
    }

    #[test]
    #[serial]
    fn string_values_from_env() {
        let _guard = EnvGuard::new(&[
            ("UBI_PROJECT", "houseabsolute/precious"),
            ("UBI_IN", "/usr/local/bin"),
            ("UBI_EXE", "precious"),
            ("UBI_RENAME_EXE", "prec"),
            ("UBI_MATCHING", "musl"),
            ("UBI_MATCHING_REGEX", "musl$"),
            ("UBI_FORGE", "gitlab"),
            ("UBI_API_BASE_URL", "https://example.com/api/v4"),
        ]);
        let matches = cmd().try_get_matches_from(["ubi"]).unwrap();

        let expect = [
            ("project", "houseabsolute/precious"),
            ("in", "/usr/local/bin"),
            ("exe", "precious"),
            ("rename-exe-to", "prec"),
            ("matching", "musl"),
            ("matching-regex", "musl$"),
            ("forge", "gitlab"),
            ("api-base-url", "https://example.com/api/v4"),
        ];
        for (id, value) in expect {
            assert_eq!(
                matches.get_one::<String>(id).map(String::as_str),
                Some(value),
                "{id} from env",
            );
        }
    }

    #[test]
    #[serial]
    fn url_from_env() {
        let _guard = EnvGuard::new(&[("UBI_URL", "https://example.com/some/file.tar.gz")]);
        let matches = cmd().try_get_matches_from(["ubi"]).unwrap();
        assert_eq!(
            matches.get_one::<String>("url").map(String::as_str),
            Some("https://example.com/some/file.tar.gz"),
        );
    }

    #[test]
    #[serial]
    fn min_age_days_from_env() {
        let _guard = EnvGuard::new(&[
            ("UBI_PROJECT", "houseabsolute/precious"),
            ("UBI_MIN_AGE_DAYS", "7"),
        ]);
        let matches = cmd().try_get_matches_from(["ubi"]).unwrap();
        assert_eq!(matches.get_one::<u32>("min-age-days"), Some(&7));
    }

    #[test]
    #[serial]
    fn invalid_min_age_days_from_env_is_an_error() {
        let _guard = EnvGuard::new(&[
            ("UBI_PROJECT", "houseabsolute/precious"),
            ("UBI_MIN_AGE_DAYS", "not-a-number"),
        ]);
        let err = cmd().try_get_matches_from(["ubi"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::ValueValidation);
    }

    #[test]
    #[serial]
    fn empty_env_vars_are_all_unset() {
        let vars = ALL_ENV_VARS.iter().map(|n| (*n, "")).collect::<Vec<_>>();
        let _guard = EnvGuard::new(&vars);
        let matches = cmd()
            .try_get_matches_from(["ubi", "--project", "houseabsolute/precious"])
            .unwrap();

        for id in [
            "tag",
            "url",
            "in",
            "exe",
            "rename-exe-to",
            "matching",
            "matching-regex",
            "forge",
            "api-base-url",
        ] {
            assert_eq!(matches.get_one::<String>(id), None, "{id} is unset");
        }
        assert_eq!(matches.get_one::<u32>("min-age-days"), None);
    }

    #[test]
    #[serial]
    fn extract_all_from_env() {
        for value in ["1", "true", "yes", "on"] {
            let _guard = EnvGuard::new(&[("UBI_EXTRACT_ALL", value)]);
            let matches = cmd()
                .try_get_matches_from(["ubi", "--project", "houseabsolute/precious"])
                .unwrap();
            assert!(matches.get_flag("extract-all"), "UBI_EXTRACT_ALL={value}");
        }
    }

    #[test]
    #[serial]
    fn falsy_extract_all_from_env() {
        for value in ["0", "false", "no", "off", "n", "f", "FALSE", "Off", ""] {
            let _guard = EnvGuard::new(&[("UBI_EXTRACT_ALL", value)]);
            let matches = cmd()
                .try_get_matches_from(["ubi", "--project", "houseabsolute/precious"])
                .unwrap();
            assert!(!matches.get_flag("extract-all"), "UBI_EXTRACT_ALL={value}");
        }
    }

    #[test]
    #[serial]
    fn falsy_extract_all_from_env_does_not_conflict_with_exe() {
        for value in ["0", "false", "no", "off", "n", "f", "FALSE", "Off", ""] {
            let _guard = EnvGuard::new(&[("UBI_EXTRACT_ALL", value)]);
            let matches = cmd()
                .try_get_matches_from(["ubi", "--project", "houseabsolute/precious", "--exe", "x"])
                .unwrap_or_else(|e| panic!("UBI_EXTRACT_ALL={value} should not error: {e}"));
            assert!(!matches.get_flag("extract-all"), "UBI_EXTRACT_ALL={value}");
        }
    }

    #[test]
    #[serial]
    fn truthy_extract_all_from_env_still_conflicts_with_exe() {
        for value in ["1", "true", "yes", "on"] {
            let _guard = EnvGuard::new(&[("UBI_EXTRACT_ALL", value)]);
            let err = cmd()
                .try_get_matches_from(["ubi", "--project", "houseabsolute/precious", "--exe", "x"])
                .unwrap_err();
            assert_eq!(
                err.kind(),
                clap::error::ErrorKind::ArgumentConflict,
                "UBI_EXTRACT_ALL={value}",
            );
        }
    }

    #[test]
    #[serial]
    fn invalid_extract_all_from_env_is_an_error() {
        let _guard = EnvGuard::new(&[("UBI_EXTRACT_ALL", "banana")]);
        let err = cmd()
            .try_get_matches_from(["ubi", "--project", "houseabsolute/precious"])
            .unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::ValueValidation);
    }

    #[test]
    #[serial]
    fn extract_all_flag_works_without_env() {
        let _guard = EnvGuard::new(&[]);
        let matches = cmd()
            .try_get_matches_from([
                "ubi",
                "--project",
                "houseabsolute/precious",
                "--extract-all",
            ])
            .unwrap();
        assert!(matches.get_flag("extract-all"));
    }

    #[test]
    #[serial]
    fn project_from_env_satisfies_required_group() {
        let _guard = EnvGuard::new(&[("UBI_PROJECT", "houseabsolute/precious")]);
        let matches = cmd().try_get_matches_from(["ubi"]).unwrap();
        assert_eq!(
            matches.get_one::<String>("project").map(String::as_str),
            Some("houseabsolute/precious"),
        );
    }

    #[test]
    #[serial]
    fn no_project_or_url_anywhere_is_an_error() {
        let _guard = EnvGuard::new(&[]);
        let err = cmd().try_get_matches_from(["ubi"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::MissingRequiredArgument);
    }

    #[test]
    #[serial]
    fn send_token_to_asset_links_conflicts_with_url() {
        let _guard = EnvGuard::new(&[]);
        let err = cmd()
            .try_get_matches_from([
                "ubi",
                "--url",
                "https://example.com/some/file.tar.gz",
                "--send-token-to-asset-links",
            ])
            .unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);
    }

    // A falsy value means the flag is not set, so it must not conflict with `--url`.
    #[test]
    #[serial]
    fn send_token_to_asset_links_off_in_env_does_not_conflict_with_url() {
        let _guard = EnvGuard::new(&[("UBI_SEND_TOKEN_TO_ASSET_LINKS", "0")]);
        let matches = cmd()
            .try_get_matches_from(["ubi", "--url", "https://example.com/some/file.tar.gz"])
            .unwrap();
        assert!(!matches.get_flag("send-token-to-asset-links"));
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

    #[test]
    #[serial]
    fn send_token_to_asset_links_from_env() {
        let _guard = EnvGuard::new(&[
            ("UBI_PROJECT", "houseabsolute/precious"),
            ("UBI_SEND_TOKEN_TO_ASSET_LINKS", "1"),
        ]);
        let matches = cmd().try_get_matches_from(["ubi"]).unwrap();
        assert!(matches.get_flag("send-token-to-asset-links"));
    }

    #[test]
    #[serial]
    fn url_from_env_conflicts_with_project_flag() {
        let _guard = EnvGuard::new(&[("UBI_URL", "https://example.com/some/file.tar.gz")]);
        let err = cmd()
            .try_get_matches_from(["ubi", "--project", "houseabsolute/precious"])
            .unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);
    }

    // These flags only make sense for a project you pick. `--self-upgrade` always installs ubi
    // itself, so we reject them instead of ignoring them.
    #[rstest::rstest]
    #[case::matching(&["--matching", "musl"])]
    #[case::matching_regex(&["--matching-regex", "x"])]
    #[case::rename_exe(&["--rename-exe", "foo"])]
    #[case::api_base_url(&["--api-base-url", "https://example.com"])]
    #[case::send_token_to_asset_links(&["--send-token-to-asset-links"])]
    // A self-upgrade requires an attestation unless `--no-verify` is passed, so this can't change
    // anything.
    #[case::require_attestation(&["--require-attestation"])]
    // The releases of ubi are not signed with cosign.
    #[case::cosign_signer(&[
        "--cosign-identity",
        "someone@example.com",
        "--cosign-issuer",
        "https://accounts.google.com",
    ])]
    #[serial]
    fn self_upgrade_conflicts_with(#[case] args: &[&str]) {
        let _guard = EnvGuard::new(&[]);
        let err = cmd()
            .try_get_matches_from(["ubi", "--self-upgrade"].iter().chain(args))
            .unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);
    }

    // A setting in the environment counts too. Ignoring it would install something other than
    // what the user's settings ask for, so we fail the same way we do for a flag.
    #[test]
    #[serial]
    fn self_upgrade_conflicts_with_env_var() {
        let _guard = EnvGuard::new(&[("UBI_MATCHING", "musl")]);
        let err = cmd()
            .try_get_matches_from(["ubi", "--self-upgrade"])
            .unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);
    }

    #[test]
    #[serial]
    fn completion_takes_a_shell() {
        let _guard = EnvGuard::new(&[]);
        let matches = cmd()
            .try_get_matches_from(["ubi", "--completion", "fish"])
            .unwrap();
        assert!(matches!(
            matches.get_one::<Shell>("completion"),
            Some(Shell::Fish),
        ));
    }

    // `--completion` only prints a script and installs nothing, so we reject every flag that
    // chooses what to install or where, instead of ignoring it. Only flags are rejected. For
    // `--completion`, `main` parses with the env vars detached.
    #[rstest::rstest]
    #[case::api_base_url(&["--api-base-url", "https://example.com"])]
    #[case::cosign_signer(&[
        "--cosign-identity",
        "someone@example.com",
        "--cosign-issuer",
        "https://accounts.google.com",
    ])]
    #[case::exe(&["--exe", "foo"])]
    #[case::extract_all(&["--extract-all"])]
    #[case::forge(&["--forge", "gitlab"])]
    #[case::in_dir(&["--in", "/usr/local/bin"])]
    #[case::matching(&["--matching", "musl"])]
    #[case::matching_regex(&["--matching-regex", "x"])]
    #[case::min_age_days(&["--min-age-days", "7"])]
    #[case::no_verify(&["--no-verify"])]
    #[case::project(&["--project", "houseabsolute/precious"])]
    #[case::rename_exe(&["--rename-exe", "foo"])]
    #[case::require_attestation(&["--require-attestation"])]
    #[case::self_upgrade(&["--self-upgrade"])]
    #[case::send_token_to_asset_links(&["--send-token-to-asset-links"])]
    #[case::tag(&["--tag", "v1.2.3"])]
    #[case::url(&["--url", "https://example.com/some/file.tar.gz"])]
    #[serial]
    fn completion_conflicts_with(#[case] args: &[&str]) {
        let _guard = EnvGuard::new(&[]);
        let err = cmd()
            .try_get_matches_from(["ubi", "--completion", "fish"].iter().chain(args))
            .unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);
    }

    #[rstest::rstest]
    #[case::url(&["--url", "https://example.com/some/file.tar.gz", "--require-attestation"])]
    #[case::no_verify(&[
        "--project",
        "houseabsolute/precious",
        "--require-attestation",
        "--no-verify",
    ])]
    #[serial]
    fn require_attestation_conflicts_with(#[case] args: &[&str]) {
        let _guard = EnvGuard::new(&[]);
        let err = cmd()
            .try_get_matches_from(["ubi"].iter().chain(args))
            .unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);
    }

    #[rstest::rstest]
    #[case::default(&[], &[], "verify_mode: WhenPresent")]
    #[case::require_flag(&[], &["--require-attestation"], "verify_mode: Require")]
    #[case::require_env(&[("UBI_REQUIRE_ATTESTATION", "1")], &[], "verify_mode: Require")]
    #[case::no_verify_flag(&[], &["--no-verify"], "verify_mode: Skip")]
    #[case::no_verify_env(&[("UBI_NO_VERIFY", "1")], &[], "verify_mode: Skip")]
    // A falsy value means the flag is not set.
    #[case::no_verify_off_in_env(&[("UBI_NO_VERIFY", "0")], &[], "verify_mode: WhenPresent")]
    #[serial]
    fn verify_flags_reach_the_builder(
        #[case] env: &[(&str, &str)],
        #[case] args: &[&str],
        #[case] expect: &str,
    ) {
        let _guard = EnvGuard::new(env);
        let matches = cmd()
            .try_get_matches_from(
                ["ubi", "--project", "houseabsolute/precious"]
                    .iter()
                    .chain(args),
            )
            .unwrap();
        let (ubi, _) = make_ubi(&matches, || Err(std::io::Error::other("not used"))).unwrap();
        // `Ubi` has no getter for this, so we look at its debug output. The debug output is not in
        // the failure message, so a failed test can't print anything else from the `Ubi`.
        let debug = format!("{ubi:?}");
        assert!(debug.contains(expect), "the Ubi does not have `{expect}`");
    }

    const COSIGN_ARGS: &[&str] = &[
        "--cosign-identity",
        "someone@example.com",
        "--cosign-issuer",
        "https://accounts.google.com",
    ];

    // A signature only means something when both parts of the signer are known, so one flag
    // without the other is a mistake.
    #[rstest::rstest]
    #[case::only_the_identity(&[], &["--cosign-identity", "someone@example.com"])]
    #[case::only_the_issuer(&[], &["--cosign-issuer", "https://accounts.google.com"])]
    #[case::only_the_identity_in_env(&[("UBI_COSIGN_IDENTITY", "someone@example.com")], &[])]
    #[serial]
    fn cosign_identity_and_issuer_must_be_passed_together(
        #[case] env: &[(&str, &str)],
        #[case] args: &[&str],
    ) {
        let _guard = EnvGuard::new(env);
        let err = cmd()
            .try_get_matches_from(["ubi", "--project", "sigstore/cosign"].iter().chain(args))
            .unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::MissingRequiredArgument);
    }

    #[rstest::rstest]
    #[case::url(&["--url", "https://example.com/some/file.tar.gz"])]
    #[case::no_verify(&["--project", "sigstore/cosign", "--no-verify"])]
    #[serial]
    fn cosign_signer_conflicts_with(#[case] args: &[&str]) {
        let _guard = EnvGuard::new(&[]);
        let err = cmd()
            .try_get_matches_from(["ubi"].iter().chain(COSIGN_ARGS).chain(args))
            .unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);
    }

    #[rstest::rstest]
    #[case::flags(&[], COSIGN_ARGS)]
    #[case::env(
        &[
            ("UBI_COSIGN_IDENTITY", "someone@example.com"),
            ("UBI_COSIGN_ISSUER", "https://accounts.google.com"),
        ],
        &[],
    )]
    #[serial]
    fn cosign_signer_reaches_the_builder(#[case] env: &[(&str, &str)], #[case] args: &[&str]) {
        let _guard = EnvGuard::new(env);
        let matches = cmd()
            .try_get_matches_from(["ubi", "--project", "sigstore/cosign"].iter().chain(args))
            .unwrap();
        let (ubi, _) = make_ubi(&matches, || Err(std::io::Error::other("not used"))).unwrap();
        // `Ubi` has no getter for this, so we look at its debug output. The debug output is not in
        // the failure message, so a failed test can't print anything else from the `Ubi`.
        let debug = format!("{ubi:?}");
        for expect in [
            "someone@example.com",
            r#"issuer: "https://accounts.google.com""#,
        ] {
            assert!(debug.contains(expect), "the Ubi does not have `{expect}`");
        }
    }

    // The releases of ubi are immutable, so each one has an attestation from GitHub. A release
    // without one is not something a self-upgrade should install. But the check can't work on a
    // network that blocks the trust root servers, so `--no-verify` turns it off.
    #[rstest::rstest]
    #[case::default(&[], &[], "verify_mode: Require")]
    #[case::no_verify_flag(&[], &["--no-verify"], "verify_mode: Skip")]
    #[case::no_verify_env(&[("UBI_NO_VERIFY", "1")], &[], "verify_mode: Skip")]
    #[case::no_verify_off_in_env(&[("UBI_NO_VERIFY", "0")], &[], "verify_mode: Require")]
    #[case::no_verify_empty_in_env(&[("UBI_NO_VERIFY", "")], &[], "verify_mode: Require")]
    #[serial]
    fn self_upgrade_verify_mode(
        #[case] env: &[(&str, &str)],
        #[case] args: &[&str],
        #[case] expect: &str,
    ) {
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
        assert!(debug.contains(expect), "the Ubi does not have `{expect}`");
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
        let Err(err) = self_upgrade_ubi(&exe_path, None, false, false) else {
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

        let (ubi, old_exe) = self_upgrade_ubi(&exe_path, None, false, true)?;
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

    #[test]
    #[serial]
    fn env_vars_are_attached_to_exactly_the_expected_args() {
        let _guard = EnvGuard::new(&[]);
        let mut got = cmd()
            .get_arguments()
            .filter_map(|a| a.get_env().map(|e| e.to_string_lossy().into_owned()))
            .collect::<Vec<_>>();
        got.sort();
        assert_eq!(got, ALL_ENV_VARS);
    }

    #[test]
    #[serial]
    fn color_defaults_to_auto() {
        let _guard = EnvGuard::new(&[]);
        let matches = cmd()
            .try_get_matches_from(["ubi", "--project", "houseabsolute/precious"])
            .unwrap();
        assert_eq!(
            matches.get_one::<String>("color").map(String::as_str),
            Some("auto"),
        );
    }

    #[test]
    #[serial]
    fn color_from_env_and_flag() {
        for value in ColorChoice::VARIANTS {
            let _guard = EnvGuard::new(&[("UBI_COLOR", *value)]);
            let matches = cmd()
                .try_get_matches_from(["ubi", "--project", "houseabsolute/precious"])
                .unwrap();
            assert_eq!(
                matches.get_one::<String>("color").map(String::as_str),
                Some(*value),
                "UBI_COLOR={value}",
            );
        }

        // The flag wins over the environment variable.
        let _guard = EnvGuard::new(&[("UBI_COLOR", "never")]);
        let matches = cmd()
            .try_get_matches_from([
                "ubi",
                "--project",
                "houseabsolute/precious",
                "--color",
                "always",
            ])
            .unwrap();
        assert_eq!(
            matches.get_one::<String>("color").map(String::as_str),
            Some("always"),
        );
    }

    #[test]
    #[serial]
    fn invalid_color_is_an_error() {
        let _guard = EnvGuard::new(&[]);
        let err = cmd()
            .try_get_matches_from([
                "ubi",
                "--project",
                "houseabsolute/precious",
                "--color",
                "sometimes",
            ])
            .unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::InvalidValue);
    }
}
