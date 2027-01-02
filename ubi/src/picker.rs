use std::{borrow::Cow, collections::HashSet, path::Path};

use crate::{
    arch::{
        aarch64_re, arm_re, cpu_64_bit_re, loongarch64_re, macos_aarch64_and_x86_64_re,
        macos_aarch64_only_re, mips64_re, mips64le_re, mips_re, mipsle_re, ppc32_re, ppc64_re,
        ppc64le_re, riscv64_re, s390x_re, sparc64_re, x86_32_re, x86_64_microarch_level_re,
        x86_64_re, ALL_ARCHES_RE,
    },
    extension::Extension,
    os::{
        android_re, freebsd_re, fuchsia, illumos_re, linux_re, macos_re, netbsd_re, solaris_re,
        windows_re,
    },
    ubi::Asset,
};
use anyhow::{anyhow, Context, Result};
use itertools::Itertools;
use lazy_regex::{regex, Lazy};
use log::debug;
use platforms::{Arch, Endian, Os, Platform};
use regex::Regex;

#[derive(Debug)]
pub(crate) struct AssetPicker<'a> {
    matching: Option<&'a str>,
    matching_regex: Option<&'a str>,
    platform: Platform,
    is_musl: bool,
    archive_only: bool,
}

impl<'a> AssetPicker<'a> {
    pub(crate) fn new(
        matching: Option<&'a str>,
        matching_regex: Option<&'a str>,
        platform: Platform,
        is_musl: bool,
        archive_only: bool,
    ) -> Self {
        Self {
            matching,
            matching_regex,
            platform,
            is_musl,
            archive_only,
        }
    }

    pub(crate) fn pick_asset(&mut self, assets: Vec<Asset>) -> Result<Asset> {
        let all_names = assets.iter().map(|a| &a.name).join(", ");

        let mut assets = self.filter_by_extension(assets);
        if assets.is_empty() {
            let filter = if self.archive_only {
                "for archive files (tarball, zip, or 7z)"
            } else {
                "for valid extensions"
            };
            return Err(anyhow!(
                "could not find a release asset after filtering {filter} from {all_names}",
            ));
        }

        if let Some(r) = self.matching_regex {
            let re =
                Regex::new(r).with_context(|| format!("failed to compile matching regex: {r}"))?;
            assets.retain(|a| {
                debug!("matching regex `{r}` against asset name = {}", a.name);
                re.is_match(&a.name)
            });
            if assets.is_empty() {
                return Err(anyhow!(
                    "could not find a release asset matching the regex {r} from {all_names}"
                ));
            }
        }

        if assets.len() == 1 {
            debug!("there is only one asset to pick");
            return Ok(assets.remove(0));
        }

        let mut matches = self.os_matches(assets);
        if matches.is_empty() {
            return Err(anyhow!(
                "could not find a release asset for this OS ({}) from {all_names}",
                self.platform.target_os,
            ));
        }

        matches = self.arch_matches(matches);
        if matches.is_empty() {
            return Err(anyhow!(
                "could not find a release asset for this OS ({}) and architecture ({}) from {all_names}",
                self.platform.target_os,
                self.platform.target_arch,
            ));
        }

        matches = self.libc_matches(matches);
        if matches.is_empty() {
            let libc_name = self.libc_name();
            return Err(anyhow!(
                "could not find a release asset for this OS ({}), architecture ({}), and libc ({}) from {all_names}",
                self.platform.target_os,
                self.platform.target_arch,
                libc_name,
            ));
        }

        let picked = self.pick_asset_from_matches(matches)?;
        debug!("picked asset from matches named {}", picked.name);
        Ok(picked)
    }

    fn filter_by_extension(&self, assets: Vec<Asset>) -> Vec<Asset> {
        debug!("filtering out assets that do not have a valid extension");
        assets
            .into_iter()
            .filter(|a| {
                match Extension::from_path(Path::new(&a.name)).with_context(|| {
                    format!("failed to parse extension from asset name: {}", a.name)
                }) {
                    Err(e) => {
                        debug!("skipping asset with invalid extension: {e}");
                        false
                    }
                    Ok(Some(ext)) if !ext.can_be_release_asset() => {
                        debug!(
                            "skipping asset because `{}` files are not release assets",
                            ext.extension()
                        );
                        false
                    }
                    Ok(Some(ext)) => {
                        debug!("found valid extension, `{}`", ext.extension());
                        if self.archive_only {
                            if ext.is_archive() {
                                debug!("including this asset because it is an archive file");
                                return true;
                            }
                            debug!("not including this asset because it is not an archive file");
                            false
                        } else if ext.matches_platform(&self.platform) {
                            debug!("including this asset because this extension is valid for this platform");
                            true
                        } else {
                            debug!("skipping asset because this extension is not valid for this platform");
                            false
                        }
                    }
                    Ok(None) => {
                        debug!("found asset with no extension, `{}`", a.name);
                        if self.archive_only {
                            debug!("not including this asset because it is not an archive file");
                            return false;
                        }
                        true
                    }
                }
            })
            .collect()
    }

    fn os_matches(&self, assets: Vec<Asset>) -> Vec<Asset> {
        let os_matcher = self.os_matcher();
        debug!("matching assets against OS using {}", os_matcher.as_str());

        let mut matches: Vec<Asset> = vec![];

        // This could all be done much more simply with the iterator's .find()
        // method, but then there's no place to put all the debugging output.
        for asset in assets {
            debug!("matching OS against asset name = {}", asset.name);

            if os_matcher.is_match(&asset.name) {
                if self.platform.target_os != Os::Android && android_re().is_match(&asset.name) {
                    debug!("does not match our OS");
                    continue;
                }

                debug!("matches our OS");
                matches.push(asset);
            } else {
                debug!("does not match our OS");
            }
        }

        matches
    }

    fn arch_matches(&self, mut os_matches: Vec<Asset>) -> Vec<Asset> {
        let arch_matcher = self.arch_matcher();
        debug!(
            "matching assets against CPU architecture using {}",
            arch_matcher.as_str(),
        );

        let mut matches: Vec<Asset> = vec![];
        if os_matches.len() == 1 {
            debug!("there is only one asset that matches our OS");
            let name = arch_part_of_name(&os_matches[0].name);
            if arch_matcher.is_match(&name) {
                debug!("matches our CPU architecture");
                matches.push(os_matches.remove(0));
            } else if ALL_ARCHES_RE.is_match(&name) {
                debug!("it matches a CPU architecture which is not ours");
            } else {
                debug!("does not match any CPU architecture, so we will try it");
                matches.push(os_matches.remove(0));
            }
        } else {
            for asset in &os_matches {
                debug!(
                    "matching CPU architecture against asset name = {}",
                    asset.name,
                );
                if arch_matcher.is_match(&arch_part_of_name(&asset.name)) {
                    debug!("matches our CPU architecture");
                    matches.push(asset.clone());
                } else {
                    debug!("does not match our CPU architecture");
                }
            }

            // On x86-64 Windows a bare `win32`, as in `tool-win32.zip`, counts as our arch, so
            // that we can install a project that only ships a 32-bit build. But an asset with no
            // arch in its name, like `tool-windows.zip`, is more likely to be an x86-64 build, so
            // when every match is a bare `win32` we take the assets with no arch instead. With
            // `--matching`, we keep both for now, so that the user can still ask for the `win32`
            // asset. Once that filter has run, `maybe_prefer_no_arch_over_win32` picks between
            // whatever is left.
            if self.running_on_windows_x86_64()
                && !matches.is_empty()
                && matches.iter().all(|a| is_bare_win32(&a.name))
            {
                let mut no_arch = os_matches
                    .iter()
                    .filter(|a| !ALL_ARCHES_RE.is_match(&arch_part_of_name(&a.name)))
                    .cloned()
                    .collect::<Vec<_>>();
                if !no_arch.is_empty() {
                    debug!(
                        "only win32 assets matched our CPU architecture, so we will try the \
                         assets without an architecture instead"
                    );
                    if self.matching.is_some() {
                        no_arch.append(&mut matches);
                    }
                    matches = no_arch;
                }
            }

            // No regex matches a bare `x86`, since it would also match inside `x86-64`. So with
            // names like `tool-windows-x64.zip` and `tool-windows-x86.zip`, the `x86` asset looks
            // like it has no arch, and the step below would pick it. On Windows on ARM64 we would
            // rather run the x86-64 build, so we look for one first.
            if matches.is_empty() && self.running_on_windows_arm() {
                let fallbacks = Self::windows_arm_fallback(&os_matches);
                if fallbacks.iter().any(|a| cpu_64_bit_re().is_match(&a.name)) {
                    debug!(
                        "there are no ARM64 assets for Windows, so we will try the x86-64 assets"
                    );
                    return fallbacks;
                }
            }

            if matches.is_empty() {
                debug!("no assets matched our CPU architecture, will look for assets without an architecture");
                for asset in &os_matches {
                    debug!("matching against asset name = {}", asset.name);
                    if ALL_ARCHES_RE.is_match(&arch_part_of_name(&asset.name)) {
                        debug!("matches a CPU architecture which is not ours");
                    } else {
                        debug!("does not match any CPU architecture, so we will try it");
                        matches.push(asset.clone());
                    }
                }
            }
        }

        if matches.is_empty() && self.running_on_windows_arm() {
            debug!(
                "there are no ARM64 or no-arch assets for Windows, so we will try the x86 assets"
            );
            return Self::windows_arm_fallback(&os_matches);
        }

        matches
    }

    // Windows on ARM64 can run x86-64 and 32-bit x86 programs by emulating them. Many projects
    // don't ship an ARM64 build for Windows, so we fall back to those. The x86-64 regex matches
    // 32-bit x86 names too, since an x86-64 host can run them, and the 64-bit filter that runs
    // later keeps only the x86-64 assets when there are both. That's what we want, since Windows 11
    // runs x86-64 programs, and Windows 10 on ARM, which could only run 32-bit x86 programs, is no
    // longer supported by Microsoft.
    fn windows_arm_fallback(os_matches: &[Asset]) -> Vec<Asset> {
        let re = x86_64_re();
        os_matches
            .iter()
            .filter(|a| re.is_match(&arch_part_of_name(&a.name)))
            .cloned()
            .collect()
    }

    fn libc_matches(&mut self, matches: Vec<Asset>) -> Vec<Asset> {
        if !self.is_musl {
            return matches;
        }

        debug!("filtering out glibc assets since this is a musl platform");

        let mut libc_matches: Vec<Asset> = vec![];
        for asset in &matches {
            debug!("checking for glibc in asset name = {}", asset.name);
            if Self::glibc_regex().is_match(&asset.name) {
                debug!("indicates glibc and is not compatible with a musl platform");
                continue;
            } else if Self::musl_regex().is_match(&asset.name) {
                debug!("indicates musl");
            } else {
                debug!("name does not indicate the libc it was compiled against");
            }

            libc_matches.push(asset.clone());
        }

        if self.is_musl && libc_matches.len() > 1 {
            debug!("multiple candidate assets remain, filtering for musl-specific assets over assets without a libc in the name");
            let musl_only = libc_matches
                .iter()
                .filter(|a| Self::musl_regex().is_match(&a.name))
                .collect::<Vec<_>>();
            if musl_only.is_empty() {
                debug!("there are no musl-specific assets, keeping all candidates");
            } else {
                debug!(
                    "found musl-specific assets, filtering out assets without a libc in the name"
                );
                libc_matches = musl_only.into_iter().cloned().collect();
            }
        }

        libc_matches
    }

    // Target triples for some arches add an ABI right after the libc, e.g. `gnueabihf`, `gnux32`
    // or `muslabi64`, so we allow those suffixes here.
    fn glibc_regex() -> &'static Lazy<Regex> {
        regex!(
            r"(?i:(?:\b|_)(?:gnu(?:eabihf|eabi|abi64|abin32|abiv2hf|abiv2|elfv2|x32|spe|sf)?|glibc)(?:\b|_))"
        )
    }

    fn musl_regex() -> &'static Lazy<Regex> {
        regex!(r"(?i:(?:\b|_)(?:alpine|musl(?:eabihf|eabi|abi64|abin32|spe|sf)?)(?:\b|_))")
    }

    fn libc_name(&mut self) -> &'static str {
        if self.is_musl {
            "musl"
        } else if self.platform.target_os == Os::Linux {
            "glibc"
        } else {
            "native"
        }
    }

    fn pick_asset_from_matches(&mut self, mut matches: Vec<Asset>) -> Result<Asset> {
        if matches.len() == 1 {
            debug!("only found one candidate asset");
            return Ok(matches.remove(0));
        }

        // Apply --matching filter if there's multiple matches.
        let matches = self.maybe_filter_for_matching_string(matches)?;
        let matches = self.maybe_prefer_no_arch_over_win32(matches);

        // This comes before 64-bit filtering so that we pick assets with just "arm" in the name
        // (not "arm64") on macOS ARM over something with "x86-64" in the name.
        let filtered = self.maybe_filter_for_macos_arm(matches);
        let filtered = self.maybe_filter_for_64_bit_arch(filtered);
        let filtered = maybe_filter_out_microarch_levels(filtered);
        let filtered = maybe_prefer_appimages_over_archives(filtered);
        let mut filtered = maybe_prefer_tarballs(filtered);

        if filtered.len() == 1 {
            debug!("only found one candidate asset after filtering");
            return Ok(filtered.remove(0));
        }

        debug!(
            "cannot disambiguate multiple asset names, picking the first one after sorting by name"
        );
        // We don't have any other criteria we could use to pick the right
        // one, and we want to pick the same one every time.
        Ok(filtered
            .into_iter()
            .sorted_by_key(|a| a.name.clone())
            .next()
            .unwrap())
    }

    // With `--matching`, `arch_matches` keeps both the bare `win32` assets and the ones with no
    // arch. If the `--matching` string didn't choose between them, as with `--matching msvc` for
    // `tool-win32-msvc.zip` and `tool-windows-msvc.zip`, we still want the one with no arch.
    fn maybe_prefer_no_arch_over_win32(&self, matches: Vec<Asset>) -> Vec<Asset> {
        if !self.running_on_windows_x86_64()
            || !matches.iter().any(|a| is_bare_win32(&a.name))
            || matches.iter().all(|a| is_bare_win32(&a.name))
        {
            return matches;
        }

        debug!("dropping the win32 assets, since there are other assets we can use");
        matches
            .into_iter()
            .filter(|a| !is_bare_win32(&a.name))
            .collect()
    }

    fn maybe_filter_for_64_bit_arch(&self, matches: Vec<Asset>) -> Vec<Asset> {
        if !matches!(
            self.platform.target_arch,
            Arch::AArch64
                | Arch::Loongarch64
                | Arch::Mips64
                | Arch::PowerPc64
                | Arch::Riscv64
                | Arch::S390X
                | Arch::Sparc64
                | Arch::X86_64
        ) {
            return matches.into_iter().collect();
        }

        let asset_names = matches.iter().map(|a| a.name.as_str()).collect::<Vec<_>>();
        debug!("found multiple candidate assets, filtering for 64-bit binaries in {asset_names:?}");

        if !matches.iter().any(|a| cpu_64_bit_re().is_match(&a.name)) {
            debug!("no 64-bit assets found, falling back to all assets");
            return matches;
        }

        let sixty_four_bit = matches
            .into_iter()
            .filter(|a| cpu_64_bit_re().is_match(&a.name))
            .collect::<Vec<_>>();
        debug!(
            "found 64-bit assets: {}",
            sixty_four_bit.iter().map(|a| a.name.as_str()).join(",")
        );
        sixty_four_bit
    }

    fn maybe_filter_for_matching_string(&self, matches: Vec<Asset>) -> Result<Vec<Asset>> {
        if self.matching.is_none() {
            return Ok(matches);
        }

        let m = self.matching.unwrap();
        debug!(r#"looking for assets matching the string "{m}" passed in --matching"#);
        let filtered: Vec<Asset> = matches.into_iter().filter(|a| a.name.contains(m)).collect();

        if filtered.is_empty() {
            return Err(anyhow!(
                r#"could not find any assets containing our --matching string, "{m}""#,
            ));
        }

        debug!("found {} asset(s) matching the string", filtered.len());
        Ok(filtered)
    }

    fn maybe_filter_for_macos_arm(&self, matches: Vec<Asset>) -> Vec<Asset> {
        if !self.running_on_macos_arm() {
            return matches;
        }

        let asset_names = matches.iter().map(|a| a.name.as_str()).collect::<Vec<_>>();
        debug!(
            "found multiple candidate assets and running on macOS ARM, filtering for arm64 binaries in {asset_names:?}",
        );

        let arch_matcher = macos_aarch64_only_re();
        if matches.iter().any(|a| arch_matcher.is_match(&a.name)) {
            let filtered = matches
                .into_iter()
                .filter(|a| arch_matcher.is_match(&a.name))
                .collect::<Vec<_>>();
            debug!(
                "found ARM binaries: {}",
                filtered.iter().map(|a| a.name.as_str()).join(",")
            );
            return filtered;
        }

        // A universal build runs natively on ARM, so we want it over an x86-64 build that would run
        // under Rosetta. We look for it after ARM names so that an ARM-only build still wins.
        let universal_matcher = regex!(r"(?i:(?:\b|_)all(?:\b|_))");
        if matches.iter().any(|a| universal_matcher.is_match(&a.name)) {
            let filtered = matches
                .into_iter()
                .filter(|a| universal_matcher.is_match(&a.name))
                .collect::<Vec<_>>();
            debug!(
                "found universal binaries: {}",
                filtered.iter().map(|a| a.name.as_str()).join(",")
            );
            return filtered;
        }

        debug!("did not find any ARM or universal binaries");
        matches
    }

    fn os_matcher(&self) -> &'static Lazy<Regex> {
        debug!("current OS = {}", self.platform.target_os);

        // If new platforms are added, we _do_ want this `unreachable` to panic, since we need to
        // explicitly add support for new platforms.
        #[allow(clippy::wildcard_enum_match_arm)]
        match self.platform.target_os {
            // The strings the regexes match are those supported by Rust
            // (based on the platforms crate) and Go (based on
            // https://gist.github.com/asukakenji/f15ba7e588ac42795f421b48b8aede63).
            //
            // There are some OS variants in the platforms package that don't
            // correspond to any target supported by rustup. Those are
            // commented out here.
            //
            //Os::Dragonfly => regex!(r"(?i:(?:\b|_)dragonfly(?:\b|_))"),
            Os::Android => android_re(),
            Os::FreeBSD => freebsd_re(),
            Os::Fuchsia => fuchsia(),
            //Os::Haiku => regex!(r"(?i:(?:\b|_)haiku(?:\b|_))"),
            Os::IllumOS => illumos_re(),
            Os::Linux => linux_re(),
            Os::MacOS => macos_re(),
            Os::NetBSD => netbsd_re(),
            //Os::OpenBSD => regex!(r"(?i:(?:\b|_)openbsd(?:\b|_))"),
            Os::Solaris => solaris_re(),
            //Os::VxWorks => regex!(r"(?i:(?:\b|_)vxworks(?:\b|_))"),
            Os::Windows => windows_re(),
            _ => unreachable!(
                "Cannot determine what type of compiled binary to use for this platform"
            ),
        }
    }

    fn arch_matcher(&self) -> &'static Lazy<Regex> {
        debug!("current CPU architecture = {}", self.platform.target_arch);

        if self.running_on_macos_arm() {
            return macos_aarch64_and_x86_64_re();
        }

        match (self.platform.target_arch, self.platform.target_endian) {
            (Arch::AArch64, _) => aarch64_re(),
            (Arch::Arm, _) => arm_re(),
            (Arch::Loongarch64, _) => loongarch64_re(),
            (Arch::Mips, Endian::Little) => mipsle_re(),
            (Arch::Mips, Endian::Big) => mips_re(),
            (Arch::Mips64, Endian::Little) => mips64le_re(),
            (Arch::Mips64, Endian::Big) => mips64_re(),
            (Arch::PowerPc, _) => ppc32_re(),
            (Arch::PowerPc64, Endian::Big) => ppc64_re(),
            (Arch::PowerPc64, Endian::Little) => ppc64le_re(),
            //(Arch::Riscv32, _) => regex!(r"(?i:(?:\b|_)riscv(?:32)?(?:\b|_))"),
            (Arch::Riscv64, _) => riscv64_re(),
            (Arch::S390X, _) => s390x_re(),
            // Sparc is not supported by Go. 32-bit Sparc is not supported
            // by Rust, AFAICT.
            //(Arch::Sparc, _) => regex!(r"(?i:(?:\b|_)sparc(?:\b|_))"),
            (Arch::Sparc64, _) => sparc64_re(),
            (Arch::X86, _) => x86_32_re(),
            (Arch::X86_64, _) => x86_64_re(),
            _ => unreachable!(
                "Cannot determine what type of compiled binary to use for this CPU architecture"
            ),
        }
    }

    fn running_on_macos_arm(&self) -> bool {
        self.platform.target_os == Os::MacOS && self.platform.target_arch == Arch::AArch64
    }

    fn running_on_windows_x86_64(&self) -> bool {
        self.platform.target_os == Os::Windows && self.platform.target_arch == Arch::X86_64
    }

    fn running_on_windows_arm(&self) -> bool {
        self.platform.target_os == Os::Windows && self.platform.target_arch == Arch::AArch64
    }
}

// The arch regexes treat `win32` as 32-bit x86, since a name like `tool-win32.zip` has no other
// arch in it. But Node-style names use `win32` as the OS and put the real arch after it, as in
// `tool-win32-arm64.zip`. For those names we drop `win32` so only the real arch is matched.
fn arch_part_of_name(name: &str) -> Cow<'_, str> {
    let win32_re = win32_re();
    if !win32_re.is_match(name) {
        return Cow::Borrowed(name);
    }

    let without_win32 = win32_re.replace_all(name, "-");
    if ALL_ARCHES_RE.is_match(&without_win32) {
        Cow::Owned(without_win32.into_owned())
    } else {
        Cow::Borrowed(name)
    }
}

// This is true when `win32` is the only arch in the name. `arch_part_of_name` drops `win32` from a
// name that has another arch, so if it's still there, nothing else in the name is an arch.
fn is_bare_win32(name: &str) -> bool {
    win32_re().is_match(&arch_part_of_name(name))
}

fn win32_re() -> &'static Lazy<Regex> {
    regex!(r"(?i)(?:\b|_)win32(?:\b|_)")
}

// A microarch level build like `amd64v3` needs newer CPU features and can crash on an older CPU,
// so we prefer a plain build when there is one. When only level builds are left, we keep them all.
fn maybe_filter_out_microarch_levels(matches: Vec<Asset>) -> Vec<Asset> {
    let (levels, plain): (Vec<_>, Vec<_>) = matches
        .into_iter()
        .partition(|a| x86_64_microarch_level_re().is_match(&a.name));
    if plain.is_empty() {
        return levels;
    }
    if !levels.is_empty() {
        debug!(
            "dropping microarch level assets in favor of plain builds: {}",
            levels.iter().map(|a| a.name.as_str()).join(",")
        );
    }
    plain
}

// Some projects ship both an AppImage and an archive for Linux. An AppImage holds everything the
// program needs to run. The archive is often a bundle of the program and the libraries and data
// files it needs, and outside of `--extract-all` mode we only install the program from it, which
// leaves the user with a program that can't run. We can't leave this to the final sort by name,
// since a `.7z` file, or a name with `x64` or `amd64` where the AppImage's has `x86_64`, sorts
// before the AppImage. In `--extract-all` mode, AppImages are filtered out before we get here.
fn maybe_prefer_appimages_over_archives(matches: Vec<Asset>) -> Vec<Asset> {
    let extensions = matches
        .iter()
        .map(|a| Extension::from_path(Path::new(&a.name)).ok().flatten())
        .collect::<Vec<_>>();
    if !extensions.iter().flatten().any(Extension::is_archive)
        || !extensions.contains(&Some(Extension::AppImage))
    {
        return matches;
    }

    let (archives, others): (Vec<_>, Vec<_>) = matches
        .into_iter()
        .zip(extensions)
        .partition(|(_, e)| e.as_ref().is_some_and(Extension::is_archive));
    debug!(
        "dropping archive assets in favor of AppImages: {}",
        archives.iter().map(|(a, _)| a.name.as_str()).join(",")
    );
    others.into_iter().map(|(a, _)| a).collect()
}

// Zip and 7z files don't reliably record whether a file is executable, and the installer uses that
// to find the right file in a tarball, so a tarball is the safer pick among archive formats. This
// only applies when every asset left is an archive, so it never changes whether we pick an archive
// or a bare executable. We only drop a zip or 7z file when there's a tarball with the same name
// apart from the extension, since that's the same build in another format. A tarball with another
// name may be something else entirely, like debug symbols or a CLI that ships next to an app.
fn maybe_prefer_tarballs(matches: Vec<Asset>) -> Vec<Asset> {
    let extensions = matches
        .iter()
        .map(|a| Extension::from_path(Path::new(&a.name)).ok().flatten())
        .collect::<Vec<_>>();
    if !extensions
        .iter()
        .all(|e| e.as_ref().is_some_and(Extension::is_archive))
    {
        return matches;
    }

    let tarball_stems = matches
        .iter()
        .zip(&extensions)
        .filter_map(|(a, e)| {
            e.as_ref()
                .filter(|e| e.is_tarball())
                .map(|e| name_without_extension(&a.name, e).to_lowercase())
        })
        .collect::<HashSet<_>>();
    let (dropped, kept): (Vec<_>, Vec<_>) =
        matches.into_iter().zip(extensions).partition(|(a, e)| {
            e.as_ref().is_some_and(|e| {
                !e.is_tarball()
                    && tarball_stems.contains(&name_without_extension(&a.name, e).to_lowercase())
            })
        });
    if !dropped.is_empty() {
        debug!(
            "dropping zip and 7z assets in favor of tarballs with the same name: {}",
            dropped.iter().map(|(a, _)| a.name.as_str()).join(",")
        );
    }
    kept.into_iter().map(|(a, _)| a).collect()
}

// `Extension::from_path` matched the extension at the end of the name without regard to case, and
// extensions are ASCII, so we can almost always cut it off by its length. A few non-ASCII
// characters turn into ASCII letters when lower cased, so the cut could land inside a character. We
// keep the whole name then instead of panicking.
fn name_without_extension<'a>(name: &'a str, ext: &Extension) -> &'a str {
    name.get(..name.len() - ext.extension().len())
        .unwrap_or(name)
}

#[cfg(test)]
mod test {
    use super::*;
    use rstest::rstest;
    use url::Url;

    // These are the assets from neovim's v0.11.2 release.
    const NEOVIM_ASSETS: &[&str] = &[
        "nvim-linux-arm64.appimage",
        "nvim-linux-arm64.appimage.zsync",
        "nvim-linux-arm64.tar.gz",
        "nvim-linux-x86_64.appimage",
        "nvim-linux-x86_64.appimage.zsync",
        "nvim-linux-x86_64.tar.gz",
        "nvim-macos-arm64.tar.gz",
        "nvim-macos-x86_64.tar.gz",
        "nvim-win64.msi",
        "nvim-win64.zip",
        "shasum.txt",
    ];

    #[rstest]
    #[case::x86_64_unknown_linux_gnu_only_one_asset(
        "x86_64-unknown-linux-gnu",
        &["project-Linux-x86_64.tar.gz"],
        None,
        None,
        0
    )]
    #[case::x86_64_unknown_linux_gnu_pick_lower_case_appimage_over_tarball(
        "x86_64-unknown-linux-gnu",
        NEOVIM_ASSETS,
        None,
        None,
        3
    )]
    #[case::aarch64_unknown_linux_gnu_pick_lower_case_appimage_over_tarball(
        "aarch64-unknown-linux-gnu",
        NEOVIM_ASSETS,
        None,
        None,
        0
    )]
    // ".7z" sorts before ".AppImage", so this only passes if the AppImage is preferred on purpose.
    #[case::x86_64_unknown_linux_gnu_pick_appimage_over_7z(
        "x86_64-unknown-linux-gnu",
        &["tool-linux-x86_64.7z", "tool-linux-x86_64.AppImage"],
        None,
        None,
        1
    )]
    #[case::x86_64_unknown_linux_gnu_pick_appimage_over_tarball_that_sorts_first(
        "x86_64-unknown-linux-gnu",
        &[
            "tool-1.2.3-linux-x86_64.tar.gz",
            "tool-linux-x86_64-1.2.3.AppImage",
        ],
        None,
        None,
        1
    )]
    // These are two of the Linux x86_64 assets from Heroic Games Launcher's v2.22.4 release.
    // "x64" sorts before "x86_64", so the final sort by name would pick the tarball.
    #[case::x86_64_unknown_linux_gnu_pick_appimage_over_tarball_with_x64_in_name(
        "x86_64-unknown-linux-gnu",
        &[
            "Heroic-2.22.4-linux-x64.tar.xz",
            "Heroic-2.22.4-linux-x86_64.AppImage",
        ],
        None,
        None,
        1
    )]
    // Only archives are dropped, so a single compressed file stays and wins the final sort here.
    #[case::x86_64_unknown_linux_gnu_appimage_only_drops_archives(
        "x86_64-unknown-linux-gnu",
        &[
            "tool-linux-x86_64.gz",
            "tool-linux-x86_64.tar.gz",
            "tool-x86_64-linux.AppImage",
        ],
        None,
        None,
        0
    )]
    #[case::x86_64_unknown_linux_gnu_matching_picks_tarball_over_appimage(
        "x86_64-unknown-linux-gnu",
        NEOVIM_ASSETS,
        Some("tar.gz"),
        None,
        5
    )]
    #[case::x86_64_unknown_linux_gnu_pick_x86_64_asset(
        "x86_64-unknown-linux-gnu",
        &["project-Linux-i686.tar.gz", "project-Linux-x86_64.tar.gz"],
        None,
        None,
        1
    )]
    #[case::x86_64_unknown_linux_gnu_do_not_pick_asset_with_64_in_version(
        "x86_64-unknown-linux-gnu",
        &["project-a-Linux.tar.gz", "project-b-Linux-1.64.0.tar.gz"],
        None,
        None,
        0
    )]
    #[case::x86_64_unknown_linux_gnu_pick_64_bit_asset_when_version_has_64(
        "x86_64-unknown-linux-gnu",
        &["project-1.64.5-linux-386.tar.gz", "project-1.64.5-linux-amd64.tar.gz"],
        None,
        None,
        1
    )]
    #[case::x86_64_unknown_linux_gnu_pick_microarch_level_asset_over_32_bit(
        "x86_64-unknown-linux-gnu",
        &["project-linux-386.tar.gz", "project-linux-amd64v3.tar.gz"],
        None,
        None,
        1
    )]
    // A microarch level build like `amd64_v3` needs newer CPU features, like AVX2, so it can crash
    // on an older CPU. A plain build is safer, even when the level build sorts first by name.
    #[case::x86_64_unknown_linux_gnu_prefer_plain_asset_over_microarch_level(
        "x86_64-unknown-linux-gnu",
        &["project-amd64_v3-linux.tar.gz", "project-x86_64-linux.tar.gz"],
        None,
        None,
        1
    )]
    #[case::x86_64_unknown_linux_gnu_prefer_plain_asset_over_microarch_level_without_separator(
        "x86_64-unknown-linux-gnu",
        &["project-amd64v3-linux.tar.gz", "project-x86_64-linux.tar.gz"],
        None,
        None,
        1
    )]
    // `.7z` is the one extension we support that starts with a digit, so it must not look like the
    // rest of a version.
    #[case::x86_64_unknown_linux_gnu_prefer_plain_asset_over_microarch_level_7z(
        "x86_64-unknown-linux-gnu",
        &["project-linux-amd64-v3.7z", "project-linux-amd64.tar.gz"],
        None,
        None,
        1
    )]
    // The `-v4.0.0` here is a version, not a microarch level, so that asset is the plain build.
    #[case::x86_64_unknown_linux_gnu_prefer_plain_asset_with_version_over_microarch_level(
        "x86_64-unknown-linux-gnu",
        &["project-linux-amd64-v3-v4.0.0.gz", "project-linux-amd64-v4.0.0.gz"],
        None,
        None,
        1
    )]
    #[case::x86_64_unknown_linux_gnu_keep_microarch_levels_when_no_plain_asset(
        "x86_64-unknown-linux-gnu",
        &["project-linux-amd64-v3.tar.gz", "project-linux-amd64-v2.tar.gz"],
        None,
        None,
        1
    )]
    #[case::riscv64gc_unknown_linux_gnu_pick_riscv64gc_asset(
        "riscv64gc-unknown-linux-gnu",
        &["project-linux-386.tar.gz", "project-linux-riscv64gc.tar.gz"],
        None,
        None,
        1
    )]
    #[case::x86_64_unknown_linux_gnu_pick_first_asset_from_two_matching_32_bit_assets(
        "x86_64-unknown-linux-gnu",
        &["project-Linux-i686-gnu.tar.gz", "project-Linux-i686-musl.tar.gz"],
        None,
        None,
        0
    )]
    #[case::x86_64_unknown_linux_gnu_pick_asset_with_matching_string_when_matching_is_set(
        "x86_64-unknown-linux-gnu",
        &["project-Linux-x86_64-gnu.tar.gz", "project-Linux-x86_64-musl.tar.gz"],
        Some("musl"),
        None,
        1
    )]
    #[case::x86_64_unknown_linux_gnu_pick_asset_with_matching_string_from_two_32_bit_assets_when_matching_is_set(
        "x86_64-unknown-linux-gnu",
        &["project-Linux-i686-gnu.tar.gz", "project-Linux-i686-musl.tar.gz"],
        Some("musl"),
        None,
        1
    )]
    #[case::x86_64_unknown_linux_gnu_pick_asset_without_a_suffix_when_matching_regex_is_set(
        "x86_64-unknown-linux-gnu",
        &["project-Linux-x86_64-suffix.tar.gz", "project-Linux-x86_64.tar.gz"],
        None,
        Some(r"\d+\.tar"),
        1
    )]
    #[case::x86_64_unknown_linux_gnu_pick_amd64_over_i386(
        "x86_64-unknown-linux-gnu",
        &["tool-linux-i386.tar.gz", "tool-linux-amd64.tar.gz"],
        None,
        None,
        1
    )]
    #[case::x86_64_pc_windows_msvc_pick_win32_over_other_os(
        "x86_64-pc-windows-msvc",
        &["tool-win32.zip", "tool-linux-amd64.tar.gz"],
        None,
        None,
        0
    )]
    #[case::x86_64_pc_windows_msvc_pick_win64_over_win32(
        "x86_64-pc-windows-msvc",
        &["tool-win32.zip", "tool-win64.zip"],
        None,
        None,
        1
    )]
    // An asset with no arch in its name is more likely an x86-64 build than a 32-bit one, so it
    // beats a bare `win32`.
    #[case::x86_64_pc_windows_msvc_pick_no_arch_over_win32(
        "x86_64-pc-windows-msvc",
        &["tool-linux.tar.gz", "tool-win32.zip", "tool-windows.zip"],
        None,
        None,
        2
    )]
    #[case::x86_64_pc_windows_msvc_pick_no_arch_exe_over_win32(
        "x86_64-pc-windows-msvc",
        &["tool-win32.exe", "tool-windows.exe"],
        None,
        None,
        1
    )]
    // The user can still ask for the `win32` asset by name.
    #[case::x86_64_pc_windows_msvc_matching_picks_win32_over_no_arch(
        "x86_64-pc-windows-msvc",
        &["tool-win32.zip", "tool-windows-debug.zip", "tool-windows.zip"],
        Some("win32"),
        None,
        0
    )]
    // A `--matching` string that fits both kinds of asset doesn't change which one we prefer.
    #[case::x86_64_pc_windows_msvc_matching_both_picks_no_arch_over_win32(
        "x86_64-pc-windows-msvc",
        &["tool-win32-msvc.zip", "tool-windows-gnu.zip", "tool-windows-msvc.zip"],
        Some("msvc"),
        None,
        2
    )]
    // Here `win32` is the OS, so the `x64` asset is a real match for our arch and stays ahead of
    // the asset with no arch.
    #[case::x86_64_pc_windows_msvc_pick_win32_x64_over_no_arch(
        "x86_64-pc-windows-msvc",
        &["tool-win32-x64.zip", "tool-windows.zip"],
        None,
        None,
        0
    )]
    // Other 32-bit names still beat an asset with no arch, as they always have.
    #[case::x86_64_pc_windows_msvc_pick_i686_over_no_arch(
        "x86_64-pc-windows-msvc",
        &["tool-windows-i686.zip", "tool-windows.zip"],
        None,
        None,
        0
    )]
    // A 32-bit Windows host has nothing better than the `win32` asset.
    #[case::i686_pc_windows_msvc_pick_win32_over_no_arch(
        "i686-pc-windows-msvc",
        &["tool-win32.zip", "tool-windows.zip"],
        None,
        None,
        0
    )]
    // Windows on ARM64 can run x86-64 and 32-bit x86 programs, so when there's no ARM64 build we
    // fall back to those, preferring x86-64. These names are like jq's 1.7.1 release.
    #[case::aarch64_pc_windows_msvc_falls_back_to_x86_64(
        "aarch64-pc-windows-msvc",
        &["jq-linux-arm64", "jq-windows-amd64.exe", "jq-windows-i386.exe"],
        None,
        None,
        1
    )]
    // The 32-bit name sorts first here, so this checks that we prefer x86-64 on purpose and not
    // because of the final sort by name.
    #[case::aarch64_pc_windows_msvc_prefers_x86_64_over_386(
        "aarch64-pc-windows-msvc",
        &["tool-windows-386.zip", "tool-windows-amd64.zip"],
        None,
        None,
        1
    )]
    // No regex matches a bare `x86`, so the `x86` asset looks like it has no arch.
    #[case::aarch64_pc_windows_msvc_prefers_x64_over_x86(
        "aarch64-pc-windows-msvc",
        &["tool-windows-x64.zip", "tool-windows-x86.zip"],
        None,
        None,
        0
    )]
    #[case::aarch64_pc_windows_msvc_prefers_x86_64_over_no_arch(
        "aarch64-pc-windows-msvc",
        &["tool-windows.zip", "tool-windows-x86_64.zip"],
        None,
        None,
        1
    )]
    // A build with no arch in its name is more likely to be x86-64 than 32-bit, so we take it over
    // a 32-bit build.
    #[case::aarch64_pc_windows_msvc_prefers_no_arch_over_i386(
        "aarch64-pc-windows-msvc",
        &["tool-windows-i386.zip", "tool-windows.zip"],
        None,
        None,
        1
    )]
    #[case::aarch64_pc_windows_msvc_falls_back_to_x86(
        "aarch64-pc-windows-msvc",
        &["jq-linux-arm64", "jq-windows-i386.exe"],
        None,
        None,
        1
    )]
    #[case::aarch64_pc_windows_msvc_falls_back_to_x86_with_other_arches(
        "aarch64-pc-windows-msvc",
        &["tool-windows-i386.zip", "tool-windows-riscv64.zip"],
        None,
        None,
        0
    )]
    #[case::aarch64_pc_windows_msvc_falls_back_with_one_windows_asset(
        "aarch64-pc-windows-msvc",
        &["tool-linux-arm64.tar.gz", "tool-x86_64-pc-windows-msvc.zip"],
        None,
        None,
        1
    )]
    #[case::aarch64_pc_windows_msvc_prefers_arm64(
        "aarch64-pc-windows-msvc",
        &["tool-windows-amd64.zip", "tool-windows-arm64.zip", "tool-windows-i386.zip"],
        None,
        None,
        1
    )]
    #[case::x86_64_pc_windows_msvc_pick_win32_x64_over_win32_arm64(
        "x86_64-pc-windows-msvc",
        &[
            "biome-darwin-arm64",
            "biome-darwin-x64",
            "biome-linux-arm64",
            "biome-linux-x64",
            "biome-win32-arm64.exe",
            "biome-win32-x64.exe"
        ],
        None,
        None,
        5
    )]
    #[case::x86_64_pc_windows_msvc_pick_win32_ia32_over_win32_arm64(
        "x86_64-pc-windows-msvc",
        &["tool-win32-arm64.zip", "tool-win32-ia32.zip"],
        None,
        None,
        1
    )]
    #[case::i686_pc_windows_msvc_pick_win32_ia32_over_other_win32_arches(
        "i686-pc-windows-msvc",
        &["biome-win32-arm64.exe", "biome-win32-x64.exe", "biome-win32-ia32.exe"],
        None,
        None,
        2
    )]
    #[case::i686_pc_windows_msvc_pick_win32_over_win32_x64(
        "i686-pc-windows-msvc",
        &["tool-win32-x64.zip", "tool-win32.zip"],
        None,
        None,
        1
    )]
    #[case::aarch64_unknown_linux_gnu_ia32_is_not_arch_less(
        "aarch64-unknown-linux-gnu",
        &["tool-linux-ia32.tar.gz", "tool-linux.tar.gz"],
        None,
        None,
        1
    )]
    #[case::aarch64_apple_darwin_pick_all_over_x86_64(
        "aarch64-apple-darwin",
        &["tool-macos-all.tar.gz", "tool-macos-x86_64.tar.gz"],
        None,
        None,
        0
    )]
    #[case::aarch64_apple_darwin_pick_arm64_over_all(
        "aarch64-apple-darwin",
        &["tool-macos-all.tar.gz", "tool-macos-arm64.tar.gz"],
        None,
        None,
        1
    )]
    #[case::aarch64_apple_darwin_sort_arm_assets_by_name(
        "aarch64-apple-darwin",
        &["tool-macos-arm64-b.tar.gz", "tool-macos-arm64-a.tar.gz"],
        None,
        None,
        1
    )]
    #[case::aarch64_apple_darwin_pick_arm64_over_arm(
        "aarch64-apple-darwin",
        &["tool-macos-arm.tar.gz", "tool-macos-arm64.tar.gz"],
        None,
        None,
        1
    )]
    #[case::x86_64_unknown_linux_gnu_ignore_helper_scripts(
        "x86_64-unknown-linux-gnu",
        &["install.ps1", "tool", "install.js"],
        None,
        None,
        1
    )]
    #[case::x86_64_pc_windows_msvc_ignore_helper_scripts(
        "x86_64-pc-windows-msvc",
        &["tool.exe", "install.cmd", "install.ps1"],
        None,
        None,
        0
    )]
    #[case::i686_unknown_linux_gnu_pick_i386_over_amd64(
        "i686-unknown-linux-gnu",
        &["some-tool.linux.amd64", "some-tool.linux.i386"],
        None,
        None,
        1
    )]
    #[case::i686_unknown_linux_gnu_pick_one_asset(
        "i686-unknown-linux-gnu",
        &["project-Linux-i686.tar.gz"],
        None,
        None,
        0
    )]
    #[case::i686_unknown_linux_gnu_pick_asset_with_matching_string_when_matching_is_set(
        "i686-unknown-linux-gnu",
        &["project-Linux-i686-gnu.tar.gz", "project-Linux-i686-musl.tar.gz"],
        Some("musl"),
        None,
        1
    )]
    #[case::x86_64_unknown_linux_gnu_pick_correct_arch_when_multiple_assets_match_string(
        "x86_64-unknown-linux-gnu",
        &["project-Linux-i686-musl.tar.gz", "project-Linux-x86_64-musl.tar.gz"],
        Some("musl"),
        None,
        1
    )]
    #[case::aarch64_apple_darwin_pick_one_asset(
        "aarch64-apple-darwin",
        &["project-Macos-aarch64.tar.gz"],
        None,
        None,
        0
    )]
    #[case::aarch64_apple_darwin_pick_asset_with_mac_in_the_name(
        "aarch64-apple-darwin",
        &["project-Linux-x86-64.tar.gz", "project-Mac-x86-64.tar.gz"],
        None,
        None,
        1
    )]
    #[case::aarch64_apple_darwin_pick_asset_with_macosx_in_the_name(
        "aarch64-apple-darwin",
        &["project-Linux-x86-64.tar.gz", "project-Macosx-x86-64.tar.gz"],
        None,
        None,
        1
    )]
    #[case::aarch64_apple_darwin_pick_the_aarch64_asset_on_macOS_ARM(
        "aarch64-apple-darwin",
        &["project-Macos-x86-64.tar.gz", "project-Macos-aarch64.tar.gz"],
        None,
        None,
        1
    )]
    #[case::aarch64_apple_darwin_pick_the_arm_asset_on_macOS_ARM(
        "aarch64-apple-darwin",
        &["project-Macos-x86-64.tar.gz", "project-Macos-arm.tar.gz"],
        None,
        None,
        1
    )]
    #[case::aarch64_apple_darwin_pick_the_armv8_asset_on_macOS_ARM(
        "aarch64-apple-darwin",
        &["project-darwin-amd64.tar.gz", "project-darwin-armv8.tar.gz"],
        None,
        None,
        1
    )]
    #[case::aarch64_apple_darwin_pick_armv8_over_all(
        "aarch64-apple-darwin",
        &["project-darwin-all.tar.gz", "project-darwin-armv8.tar.gz"],
        None,
        None,
        1
    )]
    #[case::aarch64_apple_darwin_respect_matching_filter_over_arm_preference(
        "aarch64-apple-darwin",
        &["project-a-darwin-arm64.tar.gz", "project-b-darwin-arm64.tar.gz"],
        Some("project-b"),
        None,
        1
    )]
    // These cases each have a second asset that sorts first, so they only pass if the arch matching
    // and the macOS ARM preference for universal builds pick the right one. With just one asset,
    // `pick_asset` returns it without any matching.
    #[case::aarch64_apple_darwin_pick_the_x86_64_asset_on_macOS_ARM_if_no_aarch64_asset_is_available(
        "aarch64-apple-darwin",
        &["project-Macos-i686.tar.gz", "project-Macos-x86-64.tar.gz"],
        None,
        None,
        1
    )]
    #[case::aarch64_apple_darwin_pick_the_all_asset_on_macOS_ARM_if_no_aarch64_asset_is_available(
        "aarch64-apple-darwin",
        &["project-a-Macos-x86-64.tar.gz", "project-b-Macos-all.tar.gz"],
        None,
        None,
        1
    )]
    #[case::x86_64_unknown_linux_musl_only_one_asset(
        "x86_64-unknown-linux-musl",
        &["project-Linux-x86_64.tar.gz"],
        None,
        None,
        0
    )]
    #[case::x86_64_unknown_linux_musl_pick_the_musl_asset_over_gnu_on_a_musl_platform(
        "x86_64-unknown-linux-musl",
        &["project-Linux-x86_64-gnu.tar.gz", "project-Linux-x86_64-musl.tar.gz"],
        None,
        None,
        1
    )]
    #[case::x86_64_unknown_linux_musl_pick_the_musl_asset_with_dashes_in_name(
        "x86_64-unknown-linux-musl",
        &["project-Linux-x86_64_gnu.tar.gz", "project-Linux-x86_64_musl.tar.gz"],
        None,
        None,
        1
    )]
    #[case::x86_64_unknown_linux_musl_pick_the_musl_asset_with_alpine_in_name(
        "x86_64-unknown-linux-musl",
        // The "a" and "z" bit are so that when we pick from multiple by sorting, we pick the
        // non-musl asset. This makes sure we test the check for "alpine" in the name.
        &["a-project-Linux-x86_64.tar.gz", "z-project-Linux-x86_64-alpine.tar.gz"],
        None,
        None,
        1
    )]
    #[case::x86_64_unknown_linux_musl_pick_the_musl_asset_over_glibc_on_a_musl_platform(
        "x86_64-unknown-linux-musl",
        &["project-Linux-x86_64-glibc.tar.gz", "project-Linux-x86_64-musl.tar.gz"],
        None,
        None,
        1
    )]
    #[case::x86_64_unknown_linux_musl_pick_the_musl_asset_over_unspecified_libc_on_a_musl_platform(
        "x86_64-unknown-linux-musl",
        &["project-Linux-x86_64.tar.gz", "project-Linux-x86_64-musl.tar.gz"],
        None,
        None,
        1
    )]
    #[case::armv7_unknown_linux_gnueabihf_pick_armv7l(
        "armv7-unknown-linux-gnueabihf",
        &["tool-linux-armv7l.tar.gz", "tool-generic-linux.tar.gz"],
        None,
        None,
        0
    )]
    #[case::armv7_unknown_linux_gnueabihf_pick_armhf(
        "armv7-unknown-linux-gnueabihf",
        &["tool-linux-armhf.tar.gz", "tool-generic-linux.tar.gz"],
        None,
        None,
        0
    )]
    #[case::aarch64_unknown_linux_gnu_pick_armv8(
        "aarch64-unknown-linux-gnu",
        &["tool-linux-armv8.tar.gz", "tool-generic-linux.tar.gz"],
        None,
        None,
        0
    )]
    #[case::powerpc64le_unknown_linux_gnu_pick_ppc64el(
        "powerpc64le-unknown-linux-gnu",
        &["tool-linux-ppc64el.tar.gz", "tool-generic-linux.tar.gz"],
        None,
        None,
        0
    )]
    #[case::loongarch64_unknown_linux_gnu_pick_loong64(
        "loongarch64-unknown-linux-gnu",
        &["tool-linux-loong64.tar.gz", "tool-generic-linux.tar.gz"],
        None,
        None,
        0
    )]
    #[case::loongarch64_unknown_linux_gnu_pick_loongarch64(
        "loongarch64-unknown-linux-gnu",
        &["tool-linux-loongarch64.tar.gz", "tool-generic-linux.tar.gz"],
        None,
        None,
        0
    )]
    #[case::armv7_unknown_linux_musleabihf_pick_the_musleabihf_asset_over_gnueabihf(
        "armv7-unknown-linux-musleabihf",
        &[
            "ripgrep-14.1.1-armv7-unknown-linux-gnueabihf.tar.gz",
            "ripgrep-14.1.1-armv7-unknown-linux-musleabihf.tar.gz",
        ],
        None,
        None,
        1
    )]
    #[case::armv7_unknown_linux_musleabi_pick_the_musleabi_asset_over_gnueabi(
        "armv7-unknown-linux-musleabi",
        &[
            "project-armv7-unknown-linux-gnueabi.tar.gz",
            "project-armv7-unknown-linux-musleabi.tar.gz",
        ],
        None,
        None,
        1
    )]
    #[case::mips64_unknown_linux_muslabi64_pick_the_muslabi64_asset_over_gnuabi64(
        "mips64-unknown-linux-muslabi64",
        &[
            "tool-mips64-unknown-linux-gnuabi64.tar.gz",
            "tool-mips64-unknown-linux-muslabi64.tar.gz",
        ],
        None,
        None,
        1
    )]
    #[case::armv7_unknown_linux_musleabihf_pick_the_musleabihf_asset_over_unspecified_libc(
        "armv7-unknown-linux-musleabihf",
        &["project-armv7-linux.tar.gz", "project-linux-armv7-musleabihf.tar.gz"],
        None,
        None,
        1
    )]
    // Without an ABI suffix in the glibc regex, the gnueabihf asset would not be filtered out. Since
    // neither asset says musl, both would be kept, and the glibc asset sorts first.
    #[case::armv7_unknown_linux_musleabihf_pick_the_unspecified_libc_asset_over_gnueabihf(
        "armv7-unknown-linux-musleabihf",
        &[
            "project-armv7-unknown-linux-gnueabihf.tar.gz",
            "project-armv7-unknown-linux.tar.gz",
        ],
        None,
        None,
        1
    )]
    #[case::mips64_unknown_linux_muslabi64_pick_the_unspecified_libc_asset_over_gnuabi64(
        "mips64-unknown-linux-muslabi64",
        &["tool-mips64-linux-gnuabi64.tar.gz", "tool-mips64-linux.tar.gz"],
        None,
        None,
        1
    )]
    #[case::project_aarch64_unknown_linux_pick_the_non_Android_asset_when_not_on_Android(
        "aarch64-unknown-linux-gnu",
        &["project-aarch64-linux-android.tar.gz", "project-aarch64-unknown-linux.tar.gz"],
        None,
        None,
        1
    )]
    #[case::project_picks_android_on_android(
        "aarch64-linux-android",
        &["project-aarch64-linux-android.tar.gz", "project-aarch64-unknown-linux.tar.gz"],
        None,
        None,
        0
    )]
    // 32-bit ARM Android targets are named `androideabi`, like `armv7-linux-androideabi`.
    #[case::armv7_unknown_linux_gnueabihf_pick_the_non_Android_asset_over_androideabi(
        "armv7-unknown-linux-gnueabihf",
        &["tool-Linux-androideabi-armv7.tar.gz", "tool-Linux-gnueabihf-armv7.tar.gz"],
        None,
        None,
        1
    )]
    #[case::armv7_linux_androideabi_picks_androideabi(
        "armv7-linux-androideabi",
        &["tool-Linux-gnueabihf-armv7.tar.gz", "tool-Linux-androideabi-armv7.tar.gz"],
        None,
        None,
        1
    )]
    #[case::project_picks_android_not_mandroid(
        "aarch64-linux-android",
        &["project-aarch64-linux-mandroid.tar.gz", "project-aarch64-linux-z-android.tar.gz"],
        None,
        None,
        1
    )]
    #[case::linuxstatic_in_asset_name(
        "x86_64-unknown-linux-gnu",
        &["project-x86-64-linuxstatic.tar.gz", "project-x86-64-windows.tar.gz"],
        None,
        None,
        0
    )]
    // Zip and 7z files can lose the executable bit, so a tarball wins even when it sorts last.
    #[case::prefer_tarball_over_7z(
        "x86_64-unknown-linux-gnu",
        &["project-Linux-x86_64.7z", "project-Linux-x86_64.tar.gz"],
        None,
        None,
        1
    )]
    #[case::prefer_tarball_over_zip_and_7z(
        "x86_64-unknown-linux-gnu",
        &["project-Linux-x86_64.7z", "project-Linux-x86_64.zip", "project-Linux-x86_64.tar.xz"],
        None,
        None,
        2
    )]
    // A tarball only beats a zip with the same name, since then they're the same build in two
    // formats. These are from electron's v45.0.0 release, where the only tarball is debug symbols,
    // and from VSCodium, where the tarball is a CLI and the zip is the app.
    #[case::no_tarball_preference_for_a_different_build(
        "x86_64-apple-darwin",
        &[
            "chromedriver-v45.0.0-darwin-x64.zip",
            "electron-v45.0.0-darwin-x64-dsym.tar.xz",
            "electron-v45.0.0-darwin-x64.zip",
        ],
        None,
        None,
        0
    )]
    #[case::no_tarball_preference_for_a_cli_tarball(
        "aarch64-apple-darwin",
        &[
            "VSCodium-darwin-arm64-1.105.17075.zip",
            "vscodium-cli-darwin-arm64-1.105.17075.tar.gz",
        ],
        None,
        None,
        0
    )]
    // Only the 7z with a matching tarball is dropped. The other one is still in the final sort.
    #[case::drop_only_the_7z_with_a_matching_tarball(
        "x86_64-unknown-linux-gnu",
        &["a-Linux-x86_64.7z", "b-Linux-x86_64.7z", "b-Linux-x86_64.tar.gz"],
        None,
        None,
        0
    )]
    #[case::prefer_a_short_tarball_extension(
        "x86_64-unknown-linux-gnu",
        &["project-Linux-x86_64.7z", "project-Linux-x86_64.tgz"],
        None,
        None,
        1
    )]
    // Names that differ only in case are the same build. These are from ollama's releases, where
    // the zip is the app and the tarball is the CLI.
    #[case::prefer_tarball_whose_name_differs_in_case(
        "x86_64-apple-darwin",
        &["Ollama-darwin.zip", "ollama-darwin.tgz"],
        None,
        None,
        1
    )]
    // An upper case extension is stripped like a lower case one when we compare names.
    #[case::prefer_tarball_with_an_upper_case_extension(
        "x86_64-unknown-linux-gnu",
        &["project-Linux-x86_64.7z", "project-Linux-x86_64.TAR.GZ"],
        None,
        None,
        1
    )]
    // The tarball preference only picks between archive formats. With a bare executable in the
    // mix, the final sort by name decides, as it did before.
    #[case::no_tarball_preference_with_a_bare_executable(
        "x86_64-unknown-linux-gnu",
        &["project-a-Linux-x86_64.7z", "project-b-Linux-x86_64", "project-c-Linux-x86_64.tar.gz"],
        None,
        None,
        0
    )]
    // A release that is signed with cosign has a bundle next to each asset, and sometimes a signed
    // checksum file. We read those to check the asset, but they are never what we install.
    #[case::never_pick_a_cosign_bundle_or_a_checksum_file(
        "x86_64-unknown-linux-gnu",
        &[
            "cosign-linux-amd64-kms.sigstore.json",
            "cosign-linux-amd64.sigstore.json",
            "cosign_checksums.txt",
            "cosign_checksums.txt.sigstore.json",
            "cosign-linux-amd64",
        ],
        None,
        None,
        4
    )]
    #[allow(non_snake_case)]
    fn pick_asset(
        #[case] platform_name: &str,
        #[case] asset_names: &[&str],
        #[case] matching: Option<&str>,
        #[case] matching_regex: Option<&str>,
        #[case] expect_idx: usize,
    ) -> Result<()> {
        crate::test_log::init_logging();

        let platform = Platform::find(platform_name)
            .ok_or(anyhow!("invalid platform name - {platform_name}"))?
            .clone();
        let mut picker = AssetPicker {
            matching,
            matching_regex,
            platform,
            is_musl: platform_name.contains("musl"),
            archive_only: false,
        };

        let url = Url::parse("https://example.com")?;
        let assets = asset_names
            .iter()
            .map(|name| Asset {
                name: (*name).to_string(),
                url: url.clone(),
            })
            .collect::<Vec<_>>();

        let picked_asset = picker.pick_asset(assets)?;
        assert_eq!(picked_asset.name, asset_names[expect_idx]);

        Ok(())
    }

    // Each ABI suffix that a target triple, from Rust or GNU, puts after the libc name.
    #[rstest]
    #[case::gnu("x-linux-gnu.tar.gz")]
    #[case::gnueabihf("x-linux-gnueabihf.tar.gz")]
    #[case::gnueabi("x-linux-gnueabi.tar.gz")]
    #[case::gnuabi64("x-linux-gnuabi64.tar.gz")]
    #[case::gnuabin32("x-linux-gnuabin32.tar.gz")]
    #[case::gnuabiv2hf("x-linux-gnuabiv2hf.tar.gz")]
    #[case::gnuabiv2("x-linux-gnuabiv2.tar.gz")]
    #[case::gnuelfv2("x-linux-gnuelfv2.tar.gz")]
    #[case::gnux32("x-linux-gnux32.tar.gz")]
    #[case::gnuspe("x-linux-gnuspe.tar.gz")]
    #[case::gnusf("x-linux-gnusf.tar.gz")]
    #[case::glibc("x-linux-glibc.tar.gz")]
    #[case::upper_case("x-linux-GNUEABIHF.tar.gz")]
    #[case::underscores("x_linux_gnueabihf.tar.gz")]
    fn glibc_regex_matches(#[case] name: &str) {
        assert!(AssetPicker::glibc_regex().is_match(name));
        assert!(!AssetPicker::musl_regex().is_match(name));
    }

    #[rstest]
    #[case::musl("x-linux-musl.tar.gz")]
    #[case::musleabihf("x-linux-musleabihf.tar.gz")]
    #[case::musleabi("x-linux-musleabi.tar.gz")]
    #[case::muslabi64("x-linux-muslabi64.tar.gz")]
    #[case::muslabin32("x-linux-muslabin32.tar.gz")]
    #[case::muslspe("x-linux-muslspe.tar.gz")]
    #[case::muslsf("x-linux-muslsf.tar.gz")]
    #[case::alpine("x-alpine.tar.gz")]
    #[case::upper_case("x-linux-MUSLEABIHF.tar.gz")]
    #[case::underscores("x_linux_musleabihf.tar.gz")]
    fn musl_regex_matches(#[case] name: &str) {
        assert!(AssetPicker::musl_regex().is_match(name));
        assert!(!AssetPicker::glibc_regex().is_match(name));
    }

    // A libc name only counts as a whole word, so these must not match.
    #[rstest]
    #[case::gnux("x-linux-gnux.tar.gz")]
    #[case::gnueabihfx("x-linux-gnueabihfx.tar.gz")]
    #[case::musleabihfx("x-linux-musleabihfx.tar.gz")]
    #[case::gnu_at_the_start_of_a_word("gnutools-linux.tar.gz")]
    #[case::gnu_at_the_end_of_a_word("x-linux-libgnu.tar.gz")]
    #[case::musl_at_the_end_of_a_word("x-linux-libmusl.tar.gz")]
    fn libc_regexes_do_not_match(#[case] name: &str) {
        assert!(!AssetPicker::glibc_regex().is_match(name));
        assert!(!AssetPicker::musl_regex().is_match(name));
    }

    #[rstest]
    #[case::picks_tarball_from_multiple_matches_tarball_first(
        "x86_64-unknown-linux-gnu",
        &["project-Linux-x86_64.tar.gz", "project-Linux-x86_64.gz"],
        None,
        None,
        0
    )]
    #[case::picks_tarball_from_multiple_matches_tarball_last(
        "x86_64-unknown-linux-gnu",
        &["project-Linux-x86_64.gz", "project-Linux-x86_64.tar.gz"],
        None,
        None,
        1
    )]
    #[case::picks_tarball_over_zip_tarball_first(
        "x86_64-unknown-linux-gnu",
        &["project-Linux-x86_64.tar.gz", "project-Linux-x86_64.zip"],
        None,
        None,
        0
    )]
    #[case::picks_tarball_over_zip_tarball_last(
        "x86_64-unknown-linux-gnu",
        &["project-Linux-x86_64.zip", "project-Linux-x86_64.tar.gz"],
        None,
        None,
        1
    )]
    // In this mode, AppImages are filtered out early, so the preference for them never applies.
    #[case::picks_tarball_over_appimage(
        "x86_64-unknown-linux-gnu",
        &["project-Linux-x86_64.AppImage", "project-Linux-x86_64.tar.gz"],
        None,
        None,
        1
    )]
    // ".7z" sorts before ".tar.gz", so this catches a picker that only gets the zip cases above
    // right because of the final sort by name.
    #[case::picks_tarball_over_7z(
        "x86_64-unknown-linux-gnu",
        &["project-Linux-x86_64.7z", "project-Linux-x86_64.tar.gz"],
        None,
        None,
        1
    )]
    fn pick_asset_archive_only(
        #[case] platform_name: &str,
        #[case] asset_names: &[&str],
        #[case] matching: Option<&str>,
        #[case] matching_regex: Option<&str>,
        #[case] expect_idx: usize,
    ) -> Result<()> {
        crate::test_log::init_logging();

        let platform = Platform::find(platform_name)
            .ok_or(anyhow!("invalid platform"))?
            .clone();
        let mut picker = AssetPicker {
            matching,
            matching_regex,
            platform,
            is_musl: platform_name.contains("musl"),
            archive_only: true,
        };

        let url = Url::parse("https://example.com")?;
        let assets = asset_names
            .iter()
            .map(|name| Asset {
                name: (*name).to_string(),
                url: url.clone(),
            })
            .collect::<Vec<_>>();

        let picked_asset = picker.pick_asset(assets)?;
        assert_eq!(picked_asset.name, asset_names[expect_idx]);

        Ok(())
    }

    #[rstest]
    #[case::project_Linux_x86_64_suffix_tar_gz_project_Linux_x86_64_tar_gz(
        "x86_64-unknown-linux-gnu",
        false,
        &["project-Linux-x86_64-suffix.tar.gz", "project-Linux-x86_64.tar.gz"],
        None,
        Some(r"\d+\.zip"),
        "could not find a release asset matching the regex \\d+\\.zip from "
    )]
    #[case::x86_64_unknown_linux_gnu_no_assets_for_this_OS(
        "x86_64-unknown-linux-gnu",
        false,
        &["project-macOS-arm64.tar.gz", "project-Windows-i686-gnu.tar.gz"],
        None,
        None,
        "could not find a release asset for this OS (linux) from"
    )]
    #[case::i686_unknown_linux_gnu_no_assets_for_this_arch(
        "i686-unknown-linux-gnu",
        false,
        &["project-Linux-x86_64-gnu.tar.gz", "project-Windows-i686-gnu.tar.gz"],
        None,
        None,
        "could not find a release asset for this OS (linux) and architecture (x86) from"
    )]
    // The x86 fallback is only for Windows on ARM64. A 32-bit x86 host can't run x86-64 programs.
    #[case::i686_pc_windows_msvc_does_not_fall_back_to_x86_64(
        "i686-pc-windows-msvc",
        false,
        &["tool-windows-amd64.zip", "tool-windows-arm64.zip"],
        None,
        None,
        "could not find a release asset for this OS (windows) and architecture (x86)"
    )]
    #[case::x86_64_unknown_linux_musl_only_one_Linux_asset_and_it_is_gnu(
        "x86_64-unknown-linux-musl",
        false,
        &["project-Linux-x86_64-gnu.tar.gz", "project-Windows-i686-gnu.tar.gz"],
        None,
        None,
        "could not find a release asset for this OS (linux), architecture (x86_64), and libc (musl) from"
    )]
    #[case::x86_64_unknown_linux_musl_no_valid_extensions(
        "x86_64-unknown-linux-musl",
        false,
        &["project-Linux-x86_64-gnu.glorp", "project-Linux-x86-64-gnu.asfasf"],
        None,
        None,
        "could not find a release asset after filtering for valid extensions from"
    )]
    #[case::x86_64_unknown_linux_musl_no_archive_files(
        "x86_64-unknown-linux-musl",
        true,
        &["project-Linux-x86_64-gnu.gz", "project-Linux-x86-64-gnu.bz", "project-Linux-x86-64-gnu"],
        None,
        None,
        "could not find a release asset after filtering for archive files (tarball, zip, or 7z) from"
    )]
    #[case::x86_64_unknown_linux_musl_does_not_pick_exe_files(
        "x86_64-unknown-linux-musl",
        false,
        &["project.exe"],
        None,
        None,
        "could not find a release asset after filtering for valid extensions"
    )]
    #[case::x86_64_unknown_linux_gnu_does_not_pick_riscv64gc(
        "x86_64-unknown-linux-gnu",
        false,
        &["tool-riscv64gc-unknown-linux-gnu.tar.gz", "tool-aarch64-unknown-linux-gnu.tar.gz"],
        None,
        None,
        "could not find a release asset for this OS (linux) and architecture (x86_64)"
    )]
    #[case::x86_64_pc_windows_msvc_does_not_pick_AppImage_files(
        "x86_64-pc-windows-msvc",
        false,
        &["project.AppImage"],
        None,
        None,
        "could not find a release asset after filtering for valid extensions"
    )]
    #[case::aarch64_apple_darwin_does_not_pick_AppImage_files(
        "aarch64-apple-darwin",
        false,
        &["project.AppImage"],
        None,
        None,
        "could not find a release asset after filtering for valid extensions"
    )]
    #[case::aarch64_unknown_linux_gnu_does_not_pick_i386(
        "aarch64-unknown-linux-gnu",
        false,
        &["tool-linux-i386.tar.gz", "tool-linux-amd64.tar.gz"],
        None,
        None,
        "could not find a release asset for this OS (linux) and architecture (aarch64)"
    )]
    #[case::x86_64_unknown_linux_gnu_does_not_pick_armv7l(
        "x86_64-unknown-linux-gnu",
        false,
        &["tool-linux-arm64.tar.gz", "tool-linux-armv7l.tar.gz"],
        None,
        None,
        "could not find a release asset for this OS (linux) and architecture (x86_64)"
    )]
    #[case::x86_64_unknown_linux_gnu_does_not_pick_armhf(
        "x86_64-unknown-linux-gnu",
        false,
        &["tool-linux-arm64.tar.gz", "tool-linux-armhf.tar.gz"],
        None,
        None,
        "could not find a release asset for this OS (linux) and architecture (x86_64)"
    )]
    #[case::x86_64_unknown_linux_gnu_does_not_pick_armel(
        "x86_64-unknown-linux-gnu",
        false,
        &["tool-linux-arm64.tar.gz", "tool-linux-armel.tar.gz"],
        None,
        None,
        "could not find a release asset for this OS (linux) and architecture (x86_64)"
    )]
    #[case::x86_64_unknown_linux_gnu_does_not_pick_armv6l(
        "x86_64-unknown-linux-gnu",
        false,
        &["tool-linux-arm64.tar.gz", "tool-linux-armv6l.tar.gz"],
        None,
        None,
        "could not find a release asset for this OS (linux) and architecture (x86_64)"
    )]
    #[case::x86_64_unknown_linux_gnu_does_not_pick_armv8(
        "x86_64-unknown-linux-gnu",
        false,
        &["tool-linux-arm64.tar.gz", "tool-linux-armv8.tar.gz"],
        None,
        None,
        "could not find a release asset for this OS (linux) and architecture (x86_64)"
    )]
    #[case::x86_64_unknown_linux_gnu_does_not_pick_ppc64el(
        "x86_64-unknown-linux-gnu",
        false,
        &["tool-linux-arm64.tar.gz", "tool-linux-ppc64el.tar.gz"],
        None,
        None,
        "could not find a release asset for this OS (linux) and architecture (x86_64)"
    )]
    // The Windows on ARM64 fallback only covers x86 builds.
    #[case::aarch64_pc_windows_msvc_does_not_fall_back_to_other_arches(
        "aarch64-pc-windows-msvc",
        false,
        &["tool-windows-riscv64.zip", "tool-windows-ppc64le.zip"],
        None,
        None,
        "could not find a release asset for this OS (windows) and architecture (aarch64)"
    )]
    #[case::x86_64_unknown_linux_gnu_does_not_pick_loong64(
        "x86_64-unknown-linux-gnu",
        false,
        &["tool-linux-arm64.tar.gz", "tool-linux-loong64.tar.gz"],
        None,
        None,
        "could not find a release asset for this OS (linux) and architecture (x86_64)"
    )]
    #[case::x86_64_unknown_linux_gnu_does_not_pick_loongarch64(
        "x86_64-unknown-linux-gnu",
        false,
        &["tool-linux-arm64.tar.gz", "tool-linux-loongarch64.tar.gz"],
        None,
        None,
        "could not find a release asset for this OS (linux) and architecture (x86_64)"
    )]
    #[allow(non_snake_case)]
    fn pick_asset_errors(
        #[case] platform_name: &str,
        #[case] archive_only: bool,
        #[case] asset_names: &[&str],
        #[case] matching: Option<&str>,
        #[case] matching_regex: Option<&str>,
        #[case] expect_err: &str,
    ) -> Result<()> {
        crate::test_log::init_logging();

        let platform = Platform::find(platform_name)
            .ok_or(anyhow!("invalid platform"))?
            .clone();
        let mut picker = AssetPicker {
            matching,
            matching_regex,
            platform,
            is_musl: platform_name.contains("musl"),
            archive_only,
        };

        let url = Url::parse("https://example.com")?;
        let assets = asset_names
            .iter()
            .map(|name| Asset {
                name: (*name).to_string(),
                url: url.clone(),
            })
            .collect::<Vec<_>>();

        let Err(err) = picker.pick_asset(assets) else {
            panic!("expected an error that starts with `{expect_err}`");
        };
        assert!(err.to_string().starts_with(expect_err));

        Ok(())
    }
}
