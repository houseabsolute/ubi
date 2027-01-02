// Getting these running on other archs would be challenging, since the tests would have to be
// adjusted to account for every platform with a release for one of the projects that's used in
// these tests.
#![cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    target_os = "macos",
    target_os = "windows"
))]

use anyhow::{anyhow, Context, Result};
use rstest::*;
use serial_test::serial;
#[cfg(target_family = "unix")]
use std::os::unix::fs::PermissionsExt;
#[cfg(target_family = "unix")]
use std::os::unix::prelude::*;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process,
};
use tempfile::TempDir;
use which::which;

// Cargo builds this binary for the test run with the same target, profile and features as the
// tests themselves, so CI tests the same `ubi` it builds, like a `native-tls` or musl build.
#[fixture]
#[once]
fn ubi() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ubi"))
}

#[fixture]
fn td() -> TempDir {
    let mut td = TempDir::with_prefix("ubi-integration-test-").expect("could not create tempdir");
    if let Ok(p) = env::var("UBI_TESTS_PRESERVE_TEMPDIR") {
        if !(p.is_empty() || p == "0") {
            println!("Preserving tempdir: {}", td.path().display());
            td.disable_cleanup(true);
        }
    }
    td
}

#[rstest]
#[serial]
fn precious(td: TempDir, ubi: &Path) -> Result<()> {
    run_test(
        td.path(),
        ubi,
        &["--project", "houseabsolute/precious"],
        make_exe_pathbuf(&["bin", "precious"]),
    )
}

// The v0.14.0 release of ubi is an immutable release, so GitHub made a signed attestation for it.
// This checks a real attestation end to end, with the trust root that `ubi` gets through TUF.
#[rstest]
#[serial]
fn ubi_with_require_attestation(td: TempDir, ubi: &Path) -> Result<()> {
    run_test(
        td.path(),
        ubi,
        &[
            "--project",
            "houseabsolute/ubi",
            "--tag",
            "v0.14.0",
            "--require-attestation",
        ],
        make_exe_pathbuf(&["bin", "ubi"]),
    )
}

// goreleaser signs the checksum file of each release with cosign, in a workflow in its own repo.
// This checks a real signed checksum file end to end. The release is also immutable, so the
// release attestation passes too, and we look at the output to see that both checks ran.
#[rstest]
#[serial]
fn goreleaser_with_signed_checksums(td: TempDir, ubi: &Path) -> Result<()> {
    clean_tempdir(td.path())?;
    env::set_current_dir(td.path())?;

    let output = process::Command::new(ubi)
        .args([
            "--project",
            "goreleaser/goreleaser",
            "--tag",
            "v2.20.7",
            "--require-attestation",
            "--verbose",
        ])
        .output()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "ubi failed: {stderr}");
    assert!(
        stderr.contains("release attestation") && stderr.contains("signed checksum file for"),
        "stderr was: {stderr}",
    );
    assert!(
        make_exe_pathbuf(&["bin", "goreleaser"]).exists(),
        "goreleaser was installed",
    );

    Ok(())
}

// The same release, with the wrong signer named. The signature is fine, but it is not from who we
// said to expect, so nothing may be installed.
#[rstest]
#[serial]
fn goreleaser_with_the_wrong_cosign_identity_fails(td: TempDir, ubi: &Path) -> Result<()> {
    clean_tempdir(td.path())?;
    env::set_current_dir(td.path())?;

    let output = process::Command::new(ubi)
        .args([
            "--project",
            "goreleaser/goreleaser",
            "--tag",
            "v2.20.7",
            "--cosign-identity",
            "someone@example\\.com",
            "--cosign-issuer",
            "https://accounts.google.com",
        ])
        .output()?;
    assert!(!output.status.success(), "ubi should have failed");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("which is not the cosign identity and issuer you set"),
        "stderr was: {stderr}",
    );
    assert!(
        !make_exe_pathbuf(&["bin", "goreleaser"]).exists(),
        "nothing should have been installed",
    );

    Ok(())
}

// This release is from before GitHub had attestations, so it has none.
#[rstest]
#[serial]
fn precious_with_require_attestation_fails(td: TempDir, ubi: &Path) -> Result<()> {
    clean_tempdir(td.path())?;
    env::set_current_dir(td.path())?;

    let output = process::Command::new(ubi)
        .args([
            "--project",
            "houseabsolute/precious",
            "--tag",
            "v0.7.3",
            "--require-attestation",
        ])
        .output()?;
    assert!(!output.status.success(), "ubi should have failed");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("a signed attestation is required"),
        "stderr was: {stderr}",
    );
    assert!(
        !make_exe_pathbuf(&["bin", "precious"]).exists(),
        "nothing should have been installed",
    );

    Ok(())
}

#[rstest]
#[serial]
fn precious_with_tag(td: TempDir, ubi: &Path) -> Result<()> {
    let precious_bin = make_exe_pathbuf(&["bin", "precious"]);
    run_test(
        td.path(),
        ubi,
        &["--project", "houseabsolute/precious", "--tag", "v0.7.2"],
        precious_bin.clone(),
    )?;

    let (stdout, _) = run_command(precious_bin.as_ref(), &["--version"])?;
    assert!(stdout.is_some(), "got stdout from precious");
    assert!(
        stdout.unwrap().contains("precious 0.7.2"),
        "downloaded version 0.7.2"
    );

    Ok(())
}

#[rstest]
#[serial]
fn precious_with_full_url_for_project(td: TempDir, ubi: &Path) -> Result<()> {
    run_test(
        td.path(),
        ubi,
        &["--project", "https://github.com/houseabsolute/precious"],
        make_exe_pathbuf(&["bin", "precious"]),
    )
}

#[rstest]
#[serial]
fn precious_with_releases_url_for_project(td: TempDir, ubi: &Path) -> Result<()> {
    run_test(
        td.path(),
        ubi,
        &[
            "--project",
            "https://github.com/houseabsolute/precious/releases",
        ],
        make_exe_pathbuf(&["bin", "precious"]),
    )
}

#[rstest]
#[serial]
fn precious_with_rename_to(td: TempDir, ubi: &Path) -> Result<()> {
    let rename_to = if cfg!(windows) {
        "gollum.exe"
    } else {
        "gollum"
    };
    run_test(
        td.path(),
        ubi,
        &[
            "--project",
            "https://github.com/houseabsolute/precious",
            "--rename-exe",
            rename_to,
        ],
        make_exe_pathbuf(&["bin", "gollum"]),
    )
}

#[rstest]
#[serial]
fn precious_with_in(td: TempDir, ubi: &Path) -> Result<()> {
    let in_dir = make_dir_pathbuf(&["sub", "dir"]);
    run_test(
        td.path(),
        ubi,
        &[
            "--project",
            "houseabsolute/precious",
            "--in",
            &in_dir.to_string_lossy(),
        ],
        make_exe_pathbuf(&["sub", "dir", "precious"]),
    )
}

#[rstest]
#[serial]
#[cfg(target_os = "linux")]
fn precious_with_url(td: TempDir, ubi: &Path) -> Result<()> {
    let precious_bin = make_exe_pathbuf(&["bin", "precious"]);
    run_test(
        td.path(),
        ubi,
        &["--url", "https://github.com/houseabsolute/precious/releases/download/v0.1.7/precious-Linux-x86_64-musl.tar.gz"],
        make_exe_pathbuf(&["bin", "precious"]),
    )?;

    let (stdout, _) = run_command(precious_bin.as_ref(), &["--version"])?;
    assert!(stdout.is_some(), "got stdout from precious");
    assert!(
        stdout.unwrap().contains("precious 0.1.7"),
        "downloaded version 0.1.7"
    );

    Ok(())
}

#[rstest]
#[serial]
fn precious_with_exe(td: TempDir, ubi: &Path) -> Result<()> {
    run_test(
        td.path(),
        ubi,
        &["--project", "BurntSushi/ripgrep", "--exe", "rg"],
        make_exe_pathbuf(&["bin", "rg"]),
    )
}

#[rstest]
#[serial]
fn rust_analyzer(td: TempDir, ubi: &Path) -> Result<()> {
    let rust_analyzer_bin = make_exe_pathbuf(&["bin", "rust-analyzer"]);
    run_test(
        td.path(),
        ubi,
        &["--project", "rust-analyzer/rust-analyzer"],
        rust_analyzer_bin.clone(),
    )?;

    let (stdout, _) = run_command(rust_analyzer_bin.as_ref(), &["--help"])?;
    assert!(stdout.is_some(), "got stdout from rust-analyzer");
    assert!(
        stdout
            .unwrap()
            .contains("LSP server for the Rust programming language"),
        "got expected --help output"
    );

    Ok(())
}

#[rstest]
#[serial]
fn golangci_lint(td: TempDir, ubi: &Path) -> Result<()> {
    let golangci_lint_bin = make_exe_pathbuf(&["bin", "golangci-lint"]);
    run_test(
        td.path(),
        ubi,
        &["--project", "golangci/golangci-lint"],
        golangci_lint_bin.clone(),
    )?;

    let (stdout, _) = run_command(golangci_lint_bin.as_ref(), &["--version"])?;
    assert!(stdout.is_some(), "got stdout from golangci-lint");
    assert!(
        stdout.unwrap().contains("golangci-lint has version"),
        "got the expected stdout",
    );

    Ok(())
}

#[rstest]
#[serial]
fn ubi_self_upgrade(td: TempDir, ubi: &Path) -> Result<()> {
    // This is safe to run in CI for a release tag. The `publish-release` job in
    // .github/workflows/ci.yml waits for this test, and it creates a draft, which GitHub never
    // returns as the latest release, so this can't find a release whose binaries aren't all
    // uploaded yet.
    let new_ubi_dir = TempDir::new()?;
    // We use a name other than `ubi` because a self-upgrade must replace the running exe under its
    // own name, not write a new `ubi` next to it.
    let ubi_copy = make_exe_pathbuf(&[
        new_ubi_dir
            .path()
            .to_str()
            .ok_or_else(|| anyhow!("Could not convert path to str"))?,
        "ubi-bin",
    ]);
    fs::copy(ubi, ubi_copy.as_path())?;

    let old_content = fs::read(ubi_copy.as_path())?;

    run_test(
        td.path(),
        ubi_copy.as_ref(),
        &["--self-upgrade"],
        ubi_copy.clone(),
    )?;

    // The release we download is never the same build as the one we're testing.
    assert!(
        fs::read(ubi_copy)? != old_content,
        "the self-upgrade replaced ubi with the downloaded release",
    );

    Ok(())
}

#[rstest]
#[serial]
// This project's Linux release does not work on a musl platform. Strictly speaking, this test can
// be run when the _target_ is musl but the platform is not, but it's easiest to skip it with a
// `cfg` directive.
#[cfg(not(target_env = "musl"))]
fn hx(td: TempDir, ubi: &Path) -> Result<()> {
    // This project's 22.08.1 release has an xz-compressed tarball.
    let hx_bin = make_exe_pathbuf(&["bin", "hx"]);
    run_test(
        td.path(),
        ubi,
        &[
            "--project",
            "helix-editor/helix",
            "--exe",
            "hx",
            "--tag",
            "22.08.1",
        ],
        hx_bin.clone(),
    )?;

    let (stdout, _) = run_command(hx_bin.as_ref(), &["--version"])?;
    assert!(stdout.is_some(), "got stdout from hx");
    assert!(
        stdout.unwrap().contains("22.08.1"),
        "got the expected stdout",
    );

    Ok(())
}

#[rstest]
#[serial]
#[cfg(target_os = "linux")]
fn prettycrontab(td: TempDir, ubi: &Path) -> Result<()> {
    // This project only has a Linux release. It has a single `.xz` file in
    // its releases which uncompresses to an ELF binary.
    let prettycrontab_bin = make_exe_pathbuf(&["bin", "prettycrontab"]);
    run_test(
        td.path(),
        ubi,
        &["--project", "mfontani/prettycrontab", "--tag", "v0.0.2"],
        prettycrontab_bin.clone(),
    )?;

    let (stdout, _) = run_command(prettycrontab_bin.as_ref(), &["-version"])?;
    assert!(stdout.is_some(), "got stdout from prettycrontab");
    assert!(
        stdout.unwrap().contains("v0.0.2"),
        "got the expected stdout",
    );

    Ok(())
}

#[rstest]
#[serial]
#[cfg(target_os = "linux")]
fn tstdin(td: TempDir, ubi: &Path) -> Result<()> {
    // This project has multiple releases, which are binaries. The darwin and linux executables are xz'ed.
    let tstdin_bin = make_exe_pathbuf(&["bin", "tstdin"]);
    run_test(
        td.path(),
        ubi,
        &["--project", "mfontani/tstdin", "--tag", "v0.2.3"],
        tstdin_bin.clone(),
    )?;

    let (stdout, _) = run_command(tstdin_bin.as_ref(), &["-version"])?;
    assert!(stdout.is_some(), "got stdout from tstdin");
    assert!(
        stdout.unwrap().contains("v0.2.3"),
        "got the expected stdout",
    );

    Ok(())
}

#[rstest]
#[serial]
#[cfg(target_os = "linux")]
fn delta(td: TempDir, ubi: &Path) -> Result<()> {
    let delta_bin = make_exe_pathbuf(&["bin", "delta"]);
    run_test(
        td.path(),
        ubi,
        &[
            "--project",
            "dandavison/delta",
            "--tag",
            "0.13.0",
            "--matching",
            "musl",
        ],
        delta_bin.clone(),
    )?;

    let (stdout, _) = run_command(delta_bin.as_ref(), &["--version"])?;
    assert!(stdout.is_some(), "got stdout from delta");
    assert!(
        stdout.unwrap().contains("delta 0.13.0"),
        "got the expected stdout",
    );
    let (stdout, _) = run_command(
        &PathBuf::from("file"),
        &[delta_bin.to_string_lossy().as_ref()],
    )?;
    assert!(stdout.is_some(), "got stdout from file");
    assert!(
        stdout.unwrap().contains("statically linked"),
        "got the expected stdout",
    );

    Ok(())
}

#[rstest]
#[serial]
fn omegasort_go(td: TempDir, ubi: &Path) -> Result<()> {
    // The omegasort release for macOS on an M1 is named "omegasort_0.0.5_Darwin_arm64.tar.gz", but
    // macOS reports its architecture as "aarch64". This was fixed in ubi 0.0.16.
    run_test(
        td.path(),
        ubi,
        &[
            "--project",
            "https://github.com/houseabsolute/omegasort-go",
            "--exe",
            "omegasort",
            "--tag",
            "v0.0.5",
        ],
        make_exe_pathbuf(&["bin", "omegasort"]),
    )
}

#[rstest]
#[serial]
fn tailwindcss(td: TempDir, ubi: &Path) -> Result<()> {
    // This is a bare binary. The Windows release has a filename ending in ".exe" which ubi
    // initially rejected.
    run_test(
        td.path(),
        ubi,
        &["--project", "tailwindlabs/tailwindcss", "--tag", "v3.2.7"],
        make_exe_pathbuf(&["bin", "tailwindcss"]),
    )
}

#[rstest]
#[serial]
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
fn ubi_0_0_27_macos_x86_64(td: TempDir, ubi: &Path) -> Result<()> {
    // The tarball for the Darwin x86-64 release uses the GNU sparse format,
    // which isn't supported by the tar crate
    // (https://github.com/alexcrichton/tar-rs/issues/295). Switching to the
    // binstall-tar fork of the tar crate fixes this.
    let ubi_bin = make_exe_pathbuf(&["bin", "ubi"]);
    run_test(
        td.path(),
        ubi,
        &["--project", "houseabsolute/ubi", "--tag", "v0.0.27"],
        ubi_bin.clone(),
    )?;

    let (stdout, _) = run_command(ubi_bin.as_ref(), &["--version"])?;
    assert!(stdout.is_some(), "got stdout from ubi");
    assert!(
        stdout.unwrap().contains("ubi 0.0.27"),
        "got the expected stdout",
    );

    Ok(())
}

#[rstest]
#[serial]
fn yt_dlp(td: TempDir, ubi: &Path) -> Result<()> {
    // This project has some releases that contain an architecture in the name and some that don't,
    // e.g. `yt-dlp_linux` and `yt-dlp_linux_aarch64`. This tests that we pick one of the
    // no-architecture releases when there's no file matching our architecture.
    run_test(
        td.path(),
        ubi,
        &["--project", "yt-dlp/yt-dlp", "--tag", "2024.04.09"],
        make_exe_pathbuf(&["bin", "yt-dlp"]),
    )
}

#[rstest]
#[serial]
fn direnv(td: TempDir, ubi: &Path) -> Result<()> {
    // This project releases bare binaries with the platform name looking like an extension,
    // e.g. "direnv.darwin-amd64".
    run_test(
        td.path(),
        ubi,
        &["--project", "direnv/direnv", "--tag", "v2.35.0"],
        make_exe_pathbuf(&["bin", "direnv"]),
    )
}

#[rstest]
#[serial]
fn wren_cli(td: TempDir, ubi: &Path) -> Result<()> {
    // This project used just "mac" in the macOS release names, which `ubi` didn't look for until
    // 0.2.4.
    run_test(
        td.path(),
        ubi,
        &[
            "--project",
            "wren-lang/wren-cli",
            "--tag",
            "0.4.0",
            "--exe",
            "wren_cli",
        ],
        make_exe_pathbuf(&["bin", "wren_cli"]),
    )
}

#[rstest]
#[serial]
fn glab_from_gitlab(td: TempDir, ubi: &Path) -> Result<()> {
    run_test(
        td.path(),
        ubi,
        &[
            "--project",
            "gitlab-org/cli",
            "--exe",
            "glab",
            "--forge",
            "gitlab",
        ],
        make_exe_pathbuf(&["bin", "glab"]),
    )
}

#[rstest]
#[serial]
fn glab_1_4_9_from_gitlab(td: TempDir, ubi: &Path) -> Result<()> {
    run_test(
        td.path(),
        ubi,
        &[
            "--project",
            "gitlab-org/cli",
            "--tag",
            "v1.49.0",
            "--exe",
            "glab",
            "--forge",
            "gitlab",
        ],
        make_exe_pathbuf(&["bin", "glab"]),
    )
}

#[rstest]
#[serial]
fn glab_1_4_9_from_gitlab_with_releases_url(td: TempDir, ubi: &Path) -> Result<()> {
    run_test(
        td.path(),
        ubi,
        &[
            "--project",
            "https://gitlab.com/gitlab-org/cli/-/releases",
            "--tag",
            "v1.49.0",
            "--exe",
            "glab",
        ],
        make_exe_pathbuf(&["bin", "glab"]),
    )
}

#[rstest]
#[serial]
#[cfg(not(target_os = "windows"))]
fn terra_transformer(td: TempDir, ubi: &Path) -> Result<()> {
    // Test deeply nested GitLab project - skip on Windows there is no windows binary for target.
    //
    // This is pinned to a tag because newer releases of this project do not attach any binary
    // assets. Resolving the latest release from GitLab is covered by `glab_from_gitlab`.
    run_test(
        td.path(),
        ubi,
        &[
            "--project",
            "gitlab-com/gl-infra/terra-transformer",
            "--forge",
            "gitlab",
            "--tag",
            "v1.32.29",
        ],
        make_exe_pathbuf(&["bin", "terra-transformer"]),
    )
}

#[rstest]
#[serial]
#[cfg(not(target_os = "windows"))]
fn terra_transformer_with_issues_url(td: TempDir, ubi: &Path) -> Result<()> {
    // Test deeply nested GitLab project - skip on Windows there is no windows binary for target
    run_test(
        td.path(),
        ubi,
        &[
            "--project",
            "https://gitlab.com/gitlab-com/gl-infra/terra-transformer/-/issues/1",
            "--tag",
            "v1.31.17",
        ],
        make_exe_pathbuf(&["bin", "terra-transformer"]),
    )
}

#[rstest]
#[serial]
#[cfg(target_os = "linux")]
fn timg_appimage_release(td: TempDir, ubi: &Path) -> Result<()> {
    run_test(
        td.path(),
        ubi,
        &["--project", "hzeller/timg", "--tag", "v1.6.1"],
        make_exe_pathbuf(&["bin", "timg.AppImage"]),
    )
}

#[rstest]
#[serial]
#[cfg(target_os = "macos")]
fn golines(td: TempDir, ubi: &Path) -> Result<()> {
    // This project releases macOS binaries named "golines_0.12.2_darwin_all.tar.gz".
    run_test(
        td.path(),
        ubi,
        &["--project", "segmentio/golines", "--tag", "v0.12.2"],
        make_exe_pathbuf(&["bin", "golines"]),
    )
}

#[rstest]
#[serial]
fn scorecard(td: TempDir, ubi: &Path) -> Result<()> {
    // As of their v5.0.0 release, this project produced archive file that contained executables
    // with names like `scorecard-linux-amd64`. They have since changed that starting with v5.1.0.
    run_test(
        td.path(),
        ubi,
        &["--project", "ossf/scorecard", "--tag", "v5.0.0"],
        make_exe_pathbuf(&["bin", "scorecard"]),
    )
}

#[rstest]
#[serial]
fn slangc(td: TempDir, ubi: &Path) -> Result<()> {
    run_test(
        td.path(),
        ubi,
        &[
            "--project",
            "shader-slang/slang",
            "--tag",
            "v2025.9.2",
            "--exe",
            "slangc",
            "--matching-regex",
            r"\d+\.tar",
        ],
        make_exe_pathbuf(&["bin", "slangc"]),
    )
}

#[rstest]
#[serial]
#[cfg(target_os = "windows")]
fn sevenzip(td: TempDir, ubi: &Path) -> Result<()> {
    run_test(
        td.path(),
        ubi,
        &[
            "--project",
            "ip7z/7zip",
            "--tag",
            "25.00",
            "--exe",
            "7za.exe",
            "--matching-regex",
            r"extra\.7z",
        ],
        make_exe_pathbuf(&["bin", "7za.exe"]),
    )?;

    run_test(
        td.path(),
        ubi,
        &[
            "--project",
            "ip7z/7zip",
            "--tag",
            "25.00",
            "--matching-regex",
            r"extra\.7z",
            "--extract-all",
        ],
        make_exe_pathbuf(&["bin", "7za.exe"]),
    )
}

#[rstest]
#[serial]
fn neovim(td: TempDir, ubi: &Path) -> Result<()> {
    const DYN_LIB: &str = if cfg!(windows) { "c.dll" } else { "c.so" };

    run_test(
        td.path(),
        ubi,
        &[
            "--project",
            "neovim/neovim",
            "--tag",
            "v0.11.2",
            "--extract-all",
            "--in",
            ".",
        ],
        make_exe_pathbuf(&["bin", "nvim"]),
    )?;

    let root = td.path().to_path_buf();

    let build_path = |components| {
        let mut pb = root.clone();
        pb.extend(components);
        pb
    };

    let mut extra_paths = vec![build_path(vec!["lib", "nvim", "parser", DYN_LIB])];
    if cfg!(target_os = "linux") {
        extra_paths.push(build_path(vec!["share", "applications", "nvim.desktop"]));
    }

    for p in extra_paths {
        assert!(fs::exists(&p)?, "expected file to exist: {}", p.display());
    }

    Ok(())
}

#[rstest]
#[serial]
#[cfg(target_os = "linux")]
fn forgejo_cli(td: TempDir, ubi: &Path) -> Result<()> {
    run_test(
        td.path(),
        ubi,
        &[
            "--project",
            "https://codeberg.org/Cyborus/forgejo-cli/",
            "--tag",
            "v0.3.0",
        ],
        make_exe_pathbuf(&["bin", "forgejo-cli"]),
    )
}

fn make_exe_pathbuf(path: &[&str]) -> PathBuf {
    let mut pb = make_dir_pathbuf(path);
    if cfg!(windows) {
        pb.set_extension("exe");
    }
    pb
}

fn make_dir_pathbuf(path: &[&str]) -> PathBuf {
    let mut iter = path.iter();
    let mut pb = PathBuf::from(iter.next().unwrap());
    for v in iter {
        pb.push(v);
    }
    pb
}

fn run_test(td: &Path, cmd: &Path, args: &[&str], expect: PathBuf) -> Result<()> {
    clean_tempdir(td)?;
    env::set_current_dir(td)?;

    println!("Running test [{}] in {}", args.join(" "), td.display());

    let debug = matches!(env::var("UBI_TESTS_DEBUG"), Ok(v) if !(v.is_empty() || v == "0"));
    let mut args = args.to_vec();
    if debug {
        args.push("--debug");
    }

    check_command_result(cmd, &args, debug)?;
    if let Err(e) = check_installed_binary(td, expect) {
        dump_tree(td)?;
        return Err(e);
    }

    Ok(())
}

fn clean_tempdir(td: &Path) -> Result<()> {
    for entry in fs::read_dir(td)? {
        let entry = entry?;
        if entry.metadata()?.is_dir() {
            fs::remove_dir_all(entry.path())?;
        } else {
            fs::remove_file(entry.path())?;
        }
    }

    Ok(())
}

fn check_command_result(cmd: &Path, args: &[&str], debug: bool) -> Result<()> {
    let (stdout, stderr) = run_command(cmd, args)?;

    if cfg!(windows) && args.contains(&"--self-upgrade") {
        assert!(stdout.unwrap_or_default().contains(
            "The self-upgrade operation left an old binary behind that must be deleted manually"
        ));
    } else {
        assert_eq!(
            stdout.unwrap_or_default(),
            String::new(),
            "no output to stdout",
        );
    }
    if debug {
        print!("{}", stderr.unwrap());
    } else {
        assert_eq!(
            stderr.unwrap_or_default(),
            String::new(),
            "no output to stderr",
        );
    }

    Ok(())
}

fn run_command(cmd: &Path, args: &[&str]) -> Result<(Option<String>, Option<String>)> {
    let mut c = process::Command::new(cmd);
    for a in args {
        c.arg(a);
    }
    // The child inherits our environment, so setting this is really a way of insisting that the
    // token is there. An empty value is what we get when the dev container forwards a token that
    // the host did not have, so treat that the same as not being set at all - otherwise the tests
    // run unauthenticated and fail later with opaque rate limit errors.
    let github_token = env::var("GITHUB_TOKEN").unwrap_or_default();
    if github_token.is_empty() {
        return Err(anyhow!(
            "The GITHUB_TOKEN env var must be set to a non-empty value to run these tests"
        ));
    }
    c.env("GITHUB_TOKEN", github_token);
    // Without this golangci-lint will try to use /.cache as its cache dir in
    // Docker containers, which it may not have access to.
    c.env("GOLANGCI_LINT_CACHE", env::temp_dir());

    output_from_command(c, cmd, args)
}

fn output_from_command(
    mut c: process::Command,
    cmd: &Path,
    args: &[&str],
) -> Result<(Option<String>, Option<String>)> {
    let cstr = command_string(cmd, args);
    println!("Running [{cstr}].");

    let output = c
        .output()
        .with_context(|| format!("failed to run command {cstr}"))?;
    match output.status.code() {
        Some(0) => Ok((
            to_option_string(&output.stdout),
            to_option_string(&output.stderr),
        )),
        Some(code) => {
            let mut msg = format!("ran {cstr} and got non-zero exit code: {code}");
            if !output.stdout.is_empty() {
                msg.push_str("\nStdout:\n");
                msg.push_str(&String::from_utf8_lossy(&output.stdout));
            }
            if !output.stderr.is_empty() {
                msg.push_str("\nStderr:\n");
                msg.push_str(&String::from_utf8_lossy(&output.stderr));
            }
            Err(anyhow!(msg))
        }
        None => {
            let cstr = command_string(cmd, args);
            if output.status.success() {
                return Err(anyhow!("ran {cstr} successfully but it had no exit code"));
            }
            let signal = signal_from_status(output.status);
            Err(anyhow!(
                "ran {cstr} successfully but was killed by signal {signal}",
            ))
        }
    }
}

fn command_string(cmd: &Path, args: &[&str]) -> String {
    let mut cstr = cmd.to_string_lossy().to_string();
    if !args.is_empty() {
        cstr.push(' ');
        cstr.push_str(args.join(" ").as_str());
    }
    cstr
}

fn to_option_string(v: &[u8]) -> Option<String> {
    if v.is_empty() {
        None
    } else {
        Some(String::from_utf8_lossy(v).to_string())
    }
}

#[cfg(target_family = "unix")]
fn signal_from_status(status: process::ExitStatus) -> i32 {
    status.signal().unwrap_or(0)
}

#[cfg(target_family = "windows")]
fn signal_from_status(_: process::ExitStatus) -> i32 {
    0
}

fn check_installed_binary(td: &Path, mut expect: PathBuf) -> Result<()> {
    if cfg!(windows) && !expect.to_string_lossy().ends_with(".exe") {
        expect.set_extension("exe");
    }

    let expect_str = expect.to_string_lossy();

    let exists = fs::exists(&expect)?;
    if !exists {
        dump_tree(td)?;
    }
    assert!(fs::exists(&expect)?);
    let meta =
        fs::metadata(&expect).with_context(|| format!("getting fs metadata for {expect_str}"))?;
    assert!(meta.is_file(), "downloaded file into expected location");
    #[cfg(target_family = "unix")]
    assert!(
        meta.permissions().mode() & 0o111 != 0,
        "downloaded file is executable",
    );

    Ok(())
}

fn dump_tree(td: &Path) -> Result<()> {
    println!("Dumping contents of {}", td.display());
    if let Ok(tree) = which("tree") {
        let output = process::Command::new(tree)
            .arg(td)
            .output()
            .context("running tree")?;
        println!("{}", String::from_utf8_lossy(&output.stdout));
    }

    Ok(())
}
