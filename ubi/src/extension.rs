use crate::arch::ALL_ARCHES_RE;
use crate::os::ALL_OSES_RE;
use anyhow::Result;
use itertools::Itertools;
use lazy_regex::regex;
use log::debug;
use platforms::{Os, Platform};
use regex::Regex;
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::LazyLock,
};
use strum::{EnumIter, IntoEnumIterator};
use thiserror::Error;

#[derive(Debug, Error)]
pub(crate) enum ExtensionError {
    #[error("{} has unknown extension {ext:}", path.display())]
    UnknownExtension { path: PathBuf, ext: String },
}

#[derive(Debug, EnumIter, PartialEq, Eq)]
pub(crate) enum Extension {
    AppImage,
    Bash,
    Bat,
    Bz,
    Bz2,
    Cjs,
    Cmd,
    Exe,
    Fish,
    Gz,
    Jar,
    Js,
    Ksh,
    Lua,
    Mjs,
    Phar,
    Php,
    Pl,
    Ps1,
    Py,
    Pyz,
    Rb,
    SevenZip,
    Sh,
    Tar,
    TarBz,
    TarBz2,
    TarGz,
    TarXz,
    TarZst,
    Tbz,
    Tcl,
    Tgz,
    Txz,
    Tzst,
    Vbs,
    Xz,
    Zip,
    Zsh,
    Zst,
}

impl Extension {
    pub(crate) fn extension(&self) -> &'static str {
        match self {
            Extension::AppImage => ".AppImage",
            Extension::Bat => ".bat",
            Extension::Bash => ".bash",
            Extension::Cjs => ".cjs",
            Extension::Cmd => ".cmd",
            Extension::Fish => ".fish",
            Extension::Js => ".js",
            Extension::Ksh => ".ksh",
            Extension::Lua => ".lua",
            Extension::Mjs => ".mjs",
            Extension::Php => ".php",
            Extension::Pl => ".pl",
            Extension::Ps1 => ".ps1",
            Extension::Rb => ".rb",
            Extension::Tcl => ".tcl",
            Extension::Vbs => ".vbs",
            Extension::Zsh => ".zsh",
            Extension::Bz => ".bz",
            Extension::Bz2 => ".bz2",
            Extension::Exe => ".exe",
            Extension::Gz => ".gz",
            Extension::Jar => ".jar",
            Extension::Phar => ".phar",
            Extension::Py => ".py",
            Extension::Pyz => ".pyz",
            Extension::SevenZip => ".7z",
            Extension::Sh => ".sh",
            Extension::Tar => ".tar",
            Extension::TarBz => ".tar.bz",
            Extension::TarBz2 => ".tar.bz2",
            Extension::TarGz => ".tar.gz",
            Extension::TarXz => ".tar.xz",
            Extension::TarZst => ".tar.zst",
            Extension::Tbz => ".tbz",
            Extension::Tgz => ".tgz",
            Extension::Txz => ".txz",
            Extension::Tzst => ".tzst",
            Extension::Xz => ".xz",
            Extension::Zip => ".zip",
            Extension::Zst => ".zst",
        }
    }

    pub(crate) fn extension_without_dot(&self) -> &str {
        self.extension().strip_prefix('.').unwrap()
    }

    pub(crate) fn is_archive(&self) -> bool {
        match self {
            Extension::AppImage
            | Extension::Bat
            | Extension::Bash
            | Extension::Cjs
            | Extension::Cmd
            | Extension::Fish
            | Extension::Js
            | Extension::Ksh
            | Extension::Lua
            | Extension::Mjs
            | Extension::Php
            | Extension::Pl
            | Extension::Ps1
            | Extension::Rb
            | Extension::Tcl
            | Extension::Vbs
            | Extension::Zsh
            | Extension::Bz
            | Extension::Bz2
            | Extension::Exe
            | Extension::Gz
            | Extension::Jar
            | Extension::Phar
            | Extension::Py
            | Extension::Pyz
            | Extension::Sh
            | Extension::Xz
            | Extension::Zst => false,
            Extension::SevenZip
            | Extension::Tar
            | Extension::TarBz
            | Extension::TarBz2
            | Extension::TarGz
            | Extension::TarXz
            | Extension::TarZst
            | Extension::Tbz
            | Extension::Tgz
            | Extension::Txz
            | Extension::Tzst
            | Extension::Zip => true,
        }
    }

    pub(crate) fn should_preserve_extension_on_install(&self) -> bool {
        match self {
            Extension::AppImage
            | Extension::Bat
            | Extension::Bash
            | Extension::Cjs
            | Extension::Cmd
            | Extension::Fish
            | Extension::Js
            | Extension::Ksh
            | Extension::Lua
            | Extension::Mjs
            | Extension::Php
            | Extension::Pl
            | Extension::Ps1
            | Extension::Rb
            | Extension::Tcl
            | Extension::Vbs
            | Extension::Zsh
            | Extension::Exe
            | Extension::Jar
            | Extension::Phar
            | Extension::Py
            | Extension::Pyz
            | Extension::Sh => true,
            Extension::Bz
            | Extension::Gz
            | Extension::Bz2
            | Extension::SevenZip
            | Extension::Tar
            | Extension::TarBz
            | Extension::TarBz2
            | Extension::TarGz
            | Extension::TarXz
            | Extension::TarZst
            | Extension::Tbz
            | Extension::Tgz
            | Extension::Txz
            | Extension::Tzst
            | Extension::Xz
            | Extension::Zip
            | Extension::Zst => false,
        }
    }

    pub(crate) fn matches_platform(&self, platform: &Platform) -> bool {
        match self {
            Extension::AppImage => platform.target_os == Os::Linux,
            Extension::Bat | Extension::Cmd | Extension::Exe | Extension::Vbs => {
                platform.target_os == Os::Windows
            }
            Extension::Bz
            | Extension::Bz2
            | Extension::Gz
            | Extension::Jar
            | Extension::Bash
            | Extension::Cjs
            | Extension::Fish
            | Extension::Js
            | Extension::Ksh
            | Extension::Lua
            | Extension::Mjs
            | Extension::Php
            | Extension::Pl
            | Extension::Ps1
            | Extension::Rb
            | Extension::Tcl
            | Extension::Zsh
            | Extension::Phar
            | Extension::Py
            | Extension::Pyz
            | Extension::SevenZip
            | Extension::Sh
            | Extension::Tar
            | Extension::TarBz
            | Extension::TarBz2
            | Extension::TarGz
            | Extension::TarXz
            | Extension::TarZst
            | Extension::Tbz
            | Extension::Tgz
            | Extension::Txz
            | Extension::Tzst
            | Extension::Xz
            | Extension::Zip
            | Extension::Zst => true,
        }
    }

    // We know these script extensions so that we keep them when we install a file from an archive.
    // But releases often include helper scripts like `install.ps1` next to the real binaries, so we
    // don't treat them as release assets. Otherwise a helper script could break picking between
    // assets that would work fine without it.
    pub(crate) fn can_be_release_asset(&self) -> bool {
        !matches!(
            self,
            Extension::Bash
                | Extension::Cjs
                | Extension::Cmd
                | Extension::Fish
                | Extension::Js
                | Extension::Ksh
                | Extension::Lua
                | Extension::Mjs
                | Extension::Php
                | Extension::Pl
                | Extension::Ps1
                | Extension::Rb
                | Extension::Tcl
                | Extension::Vbs
                | Extension::Zsh
        )
    }

    pub(crate) fn is_tarball(&self) -> bool {
        match self {
            Extension::Tar
            | Extension::TarBz
            | Extension::TarBz2
            | Extension::TarGz
            | Extension::TarXz
            | Extension::TarZst
            | Extension::Tbz
            | Extension::Tgz
            | Extension::Txz
            | Extension::Tzst => true,
            Extension::AppImage
            | Extension::Bash
            | Extension::Bat
            | Extension::Bz
            | Extension::Bz2
            | Extension::Cjs
            | Extension::Cmd
            | Extension::Exe
            | Extension::Fish
            | Extension::Gz
            | Extension::Jar
            | Extension::Js
            | Extension::Ksh
            | Extension::Lua
            | Extension::Mjs
            | Extension::Phar
            | Extension::Php
            | Extension::Pl
            | Extension::Ps1
            | Extension::Py
            | Extension::Pyz
            | Extension::Rb
            | Extension::SevenZip
            | Extension::Sh
            | Extension::Tcl
            | Extension::Vbs
            | Extension::Xz
            | Extension::Zip
            | Extension::Zsh
            | Extension::Zst => false,
        }
    }

    pub(crate) fn is_windows_only(&self) -> bool {
        matches!(
            self,
            Extension::Bat | Extension::Cmd | Extension::Exe | Extension::Vbs
        )
    }

    pub(crate) fn from_path(path: &Path) -> Result<Option<Extension>> {
        let Some(ext_str_from_path) = path.extension() else {
            return Ok(None);
        };
        // Extensions are not case sensitive, so `foo.EXE` and `foo.TAR.GZ` should match too.
        let path_str = path.to_string_lossy().to_lowercase();

        // We need to try the longest extensions first so that ".tar.gz" matches before ".gz" and so
        // on for other compression formats.
        if let Some(ext) = Extension::iter()
            .sorted_by(|a, b| Ord::cmp(&a.extension().len(), &b.extension().len()))
            .rev()
            // This is intentionally using a string comparison instead of looking at
            // path.extension(). That's because the `.extension()` method returns `"bz"` for paths
            // like "foo.tar.bz", instead of "tar.bz".
            .find(|e| path_str.ends_with(&e.extension().to_lowercase()))
        {
            return Ok(Some(ext));
        }

        if extension_is_part_of_version(path, ext_str_from_path) {
            debug!(
                "the extension {} is part of the version, ignoring",
                ext_str_from_path.to_string_lossy(),
            );
            return Ok(None);
        }

        if extension_is_platform(ext_str_from_path) {
            debug!(
                "the extension {} is a platform name, ignoring",
                ext_str_from_path.to_string_lossy(),
            );
            return Ok(None);
        }

        Err(ExtensionError::UnknownExtension {
            path: path.to_path_buf(),
            ext: ext_str_from_path.to_string_lossy().to_string(),
        }
        .into())
    }
}

fn extension_is_part_of_version(path: &Path, ext_str: &OsStr) -> bool {
    let ext_str = ext_str.to_string_lossy().to_string();

    let version_number_ext_re = regex!(r"^[0-9]+");
    if !version_number_ext_re.is_match(&ext_str) {
        return false;
    }

    // This matches something like "foo_3.2.1_linux_amd64" and captures "1_linux_amd64".
    let version_number_re = regex!(r"[0-9]+\.([0-9]+[^.]*)$");
    let Some(caps) = version_number_re.captures(path.to_str().expect(
        "this path came from a UTF-8 string originally so it should always convert back to one",
    )) else {
        return false;
    };
    let Some(dot_num) = caps.get(1) else {
        return false;
    };

    // If the extension starts with the last part of the version then it's not
    // a real extension.
    ext_str == dot_num.as_str()
}

fn extension_is_platform(ext_str: &OsStr) -> bool {
    static PLATFORM_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            &[ALL_OSES_RE.as_str(), ALL_ARCHES_RE.as_str()]
                .iter()
                .map(|r| format!("(?:{r})"))
                .join("|"),
        )
        .unwrap()
    });

    PLATFORM_RE.is_match(ext_str.to_string_lossy().as_ref())
}

#[cfg(test)]
mod test {
    use super::*;
    use rstest::rstest;

    #[rstest]
    #[case::AppImage("foo.AppImage", Ok(Some(Extension::AppImage)))]
    #[case::upper_case_exe("foo.EXE", Ok(Some(Extension::Exe)))]
    #[case::lower_case_app_image("foo.appimage", Ok(Some(Extension::AppImage)))]
    #[case::upper_case_tar_gz("foo.TAR.GZ", Ok(Some(Extension::TarGz)))]
    #[case::Bz("foo.bz", Ok(Some(Extension::Bz)))]
    #[case::Bash("foo.bash", Ok(Some(Extension::Bash)))]
    #[case::Cjs("foo.cjs", Ok(Some(Extension::Cjs)))]
    #[case::Cmd("foo.cmd", Ok(Some(Extension::Cmd)))]
    #[case::Fish("foo.fish", Ok(Some(Extension::Fish)))]
    #[case::Js("foo.js", Ok(Some(Extension::Js)))]
    #[case::Ksh("foo.ksh", Ok(Some(Extension::Ksh)))]
    #[case::Lua("foo.lua", Ok(Some(Extension::Lua)))]
    #[case::Mjs("foo.mjs", Ok(Some(Extension::Mjs)))]
    #[case::Php("foo.php", Ok(Some(Extension::Php)))]
    #[case::Pl("foo.pl", Ok(Some(Extension::Pl)))]
    #[case::Ps1("foo.ps1", Ok(Some(Extension::Ps1)))]
    #[case::Rb("foo.rb", Ok(Some(Extension::Rb)))]
    #[case::Tcl("foo.tcl", Ok(Some(Extension::Tcl)))]
    #[case::Vbs("foo.vbs", Ok(Some(Extension::Vbs)))]
    #[case::Zsh("foo.zsh", Ok(Some(Extension::Zsh)))]
    #[case::Bz1("foo.bz2", Ok(Some(Extension::Bz2)))]
    #[case::Exe("foo.exe", Ok(Some(Extension::Exe)))]
    #[case::Gz("foo.gz", Ok(Some(Extension::Gz)))]
    #[case::Jar("foo.jar", Ok(Some(Extension::Jar)))]
    #[case::Phar("foo.phar", Ok(Some(Extension::Phar)))]
    #[case::Py("foo.py", Ok(Some(Extension::Py)))]
    #[case::Pyz("foo.pyz", Ok(Some(Extension::Pyz)))]
    #[case::Sh("foo.sh", Ok(Some(Extension::Sh)))]
    #[case::Tar("foo.tar", Ok(Some(Extension::Tar)))]
    #[case::SevenZip("foo.7z", Ok(Some(Extension::SevenZip)))]
    #[case::TarBz("foo.tar.bz", Ok(Some(Extension::TarBz)))]
    #[case::TarBz2("foo.tar.bz2", Ok(Some(Extension::TarBz2)))]
    #[case::TarGz("foo.tar.gz", Ok(Some(Extension::TarGz)))]
    #[case::TarXz("foo.tar.xz", Ok(Some(Extension::TarXz)))]
    #[case::TarZst("foo.tar.zst", Ok(Some(Extension::TarZst)))]
    #[case::Xz("foo.xz", Ok(Some(Extension::Xz)))]
    #[case::Zip("foo.zip", Ok(Some(Extension::Zip)))]
    #[case::no_extension("foo", Ok(None))]
    #[case::version_and_platform_look_like_extension1("foo_3.2.1_linux_amd64", Ok(None))]
    #[case::version_and_platform_look_like_extension2("foo_3.9.1.linux.amd64", Ok(None))]
    #[case::version_and_platform_look_like_extension3(
        "i386-linux-ghcup-0.1.30.0-linux_amd64",
        Ok(None)
    )]
    #[case::platform_looks_like_extension("some-tool.linux.i386", Ok(None))]
    #[case::platform_looks_like_extension2("some-tool.linux.armhf", Ok(None))]
    #[case::version_looks_like_extension1("i386-linux-ghcup-0.1.30.0", Ok(None))]
    #[case::unknown_extension(
        "foo.bar",
        Err(
            ExtensionError::UnknownExtension { path: PathBuf::from("foo.bar"), ext: "bar".to_string() }.into()
        ),
    )]
    #[allow(non_snake_case)]
    fn from_path(#[case] path: &str, #[case] expect: Result<Option<Extension>>) {
        crate::test_log::init_logging();

        let ext = Extension::from_path(Path::new(path));
        if expect.is_ok() {
            assert!(ext.is_ok());
            assert_eq!(ext.unwrap(), expect.unwrap());
        } else {
            assert_eq!(
                ext.unwrap_err().to_string(),
                expect.unwrap_err().to_string()
            );
        }
    }

    #[test_log::test]
    fn matches_platform() -> Result<()> {
        let freebsd = Platform::find("x86_64-unknown-freebsd").unwrap().clone();
        let linux = Platform::find("x86_64-unknown-linux-gnu").unwrap().clone();
        let macos = Platform::find("aarch64-apple-darwin").unwrap().clone();
        let windows = Platform::find("x86_64-pc-windows-msvc").unwrap().clone();

        let ext = Extension::from_path(Path::new("foo.exe"))?.unwrap();
        assert!(
            ext.matches_platform(&windows),
            "foo.exe is valid on {windows}"
        );
        for p in [&freebsd, &linux, &macos] {
            assert!(!ext.matches_platform(p), "foo.exe is not valid on {p}");
        }

        let ext = Extension::from_path(Path::new("foo.AppImage"))?.unwrap();
        assert!(
            ext.matches_platform(&linux),
            "foo.exe is valid on {windows}"
        );
        for p in [&freebsd, &macos, &windows] {
            assert!(!ext.matches_platform(p), "foo.AppImage is not valid on {p}");
        }

        let ext = Extension::from_path(Path::new("foo.tar.gz"))?.unwrap();
        for p in [&freebsd, &linux, &macos, &windows] {
            assert!(ext.matches_platform(p), "foo.tar.gz is valid on {p}");
        }

        Ok(())
    }

    // The README and the crate docs list every extension we keep on install. This makes sure those
    // lists change when the code does.
    #[rstest]
    #[case::readme("../README.md")]
    #[case::crate_docs("src/lib.rs")]
    fn docs_list_every_preserved_extension(#[case] path: &str) -> Result<()> {
        let exts = Extension::iter()
            .filter(Extension::should_preserve_extension_on_install)
            .map(|e| format!("`{}`", e.extension()))
            .collect::<Vec<_>>();
        assert_docs_contain_list(path, exts, "")
    }

    // The README and the crate docs list every extension a release asset can have, with a note on
    // the ones that only work on one OS. This makes sure those lists change when the code does.
    #[rstest]
    #[case::readme("../README.md")]
    #[case::crate_docs("src/lib.rs")]
    fn docs_list_every_release_asset_extension(#[case] path: &str) -> Result<()> {
        let platforms = [
            ("FreeBSD", "x86_64-unknown-freebsd"),
            ("Linux", "x86_64-unknown-linux-gnu"),
            ("macOS", "aarch64-apple-darwin"),
            ("Windows", "x86_64-pc-windows-msvc"),
        ];
        let exts = Extension::iter()
            .filter(Extension::can_be_release_asset)
            .map(|e| {
                let oses = platforms
                    .iter()
                    .filter(|(_, p)| e.matches_platform(Platform::find(p).unwrap()))
                    .map(|(os, _)| *os)
                    .collect::<Vec<_>>();
                // The docs can only say an extension works everywhere or on one OS. If that
                // changes, the docs need a new way to say which OSes it works on.
                let only = match oses.as_slice() {
                    [os] => format!(" ({os} only)"),
                    o if o.len() == platforms.len() => String::new(),
                    o => panic!("{} matches some but not all OSes: {o:?}", e.extension()),
                };
                format!("`{}`{only}", e.extension())
            })
            .collect::<Vec<_>>();
        assert_docs_contain_list(path, exts, "\n- No extension")
    }

    fn assert_docs_contain_list(path: &str, mut items: Vec<String>, after: &str) -> Result<()> {
        items.sort_by_key(|e| e.to_lowercase());
        // The blank lines make sure the docs don't list an item before or after these ones.
        let expect = format!(
            "\n\n{}{after}\n\n",
            items.iter().map(|e| format!("- {e}")).join("\n")
        );

        let mut path = Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
        // The published crate has its own copy of the workspace README instead of a parent dir.
        if !path.exists() {
            path = Path::new(env!("CARGO_MANIFEST_DIR")).join(path.file_name().unwrap());
        }
        let docs = std::fs::read_to_string(&path)?
            .lines()
            .map(|l| l.trim_start_matches("//!").trim())
            .join("\n");
        assert!(
            docs.contains(&expect),
            "{} should contain this list: {expect}",
            path.display(),
        );

        Ok(())
    }
}
