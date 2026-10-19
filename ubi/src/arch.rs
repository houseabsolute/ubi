use itertools::Itertools;
use lazy_regex::{regex, Lazy};
use regex::Regex;
use std::sync::LazyLock;

// This is a special case to account for the fact that MacOS ARM systems can
// also run x86-64 binaries.
pub(crate) fn macos_aarch64_and_x86_64_re() -> &'static Lazy<Regex> {
    regex!(
        r"(?ix)
        (?:
            \b
            |
            _
        )
        (?:
            aarch_?64
            |
            arm_?64
            |
            # Release names almost always use `armv8` to mean 64-bit ARM.
            armv8
            |
            arm
            |
            x86[_-]64
            |
            x64
            |
            amd64
            |
            all
        )
        (?:
            \b
            |
            _
        )
        "
    )
}

pub(crate) fn macos_aarch64_only_re() -> &'static Lazy<Regex> {
    regex!(
        r"(?ix)
        (?:
            \b
            |
            _
        )
        (?:
            aarch_?64
            |
            arm_?64
            |
            # Release names almost always use `armv8` to mean 64-bit ARM.
            armv8
            |
            arm
        )
        (?:
            \b
            |
            _
        )
        "
    )
}

pub(crate) fn aarch64_re() -> &'static Lazy<Regex> {
    regex!(
        r"(?ix)
        (?:
            \b
            |
            _
        )
        (?:
            aarch_?64
            |
            arm_?64
            |
            # Release names almost always use `armv8` to mean 64-bit ARM.
            armv8
        )
        (?:
            \b
            |
            _
        )
        "
    )
}

pub(crate) fn arm_re() -> &'static Lazy<Regex> {
    regex!(
        r"(?ix)
        (?:
            \b
            |
            _
        )
        (?:
            # `armv7l` and `armv6l` are what `uname -m` prints. `armhf` and `armel` are Debian's
            # names for hard-float and soft-float 32-bit ARM.
            arm(?:v[0-7]l?)?
            |
            arm(?:hf|el)
        )
        (?:
            \b
            |
            _
        )
        "
    )
}

pub(crate) fn loongarch64_re() -> &'static Lazy<Regex> {
    regex!(
        r"(?ix)
        (?:
            \b
            |
            _
        )
        # Go calls this `loong64`.
        loong(?:arch)?64
        (?:
            \b
            |
            _
        )
        "
    )
}

pub(crate) fn mipsle_re() -> &'static Lazy<Regex> {
    regex!(
        r"(?ix)
        (?:
            \b
            |
            _
        )
        mips(?:el|le)
        (?:
            \b
            |
            _
        )
        "
    )
}

pub(crate) fn mips_re() -> &'static Lazy<Regex> {
    regex!(
        r"(?ix)
        (?:
            \b
            |
            _
        )
        mips
        (?:
            \b
            |
            _
        )
        "
    )
}

pub(crate) fn mips64le_re() -> &'static Lazy<Regex> {
    regex!(
        r"(?ix)
        (?:
            \b
            |
            _
        )
        mips_?64(?:el|le)
        (?:
            \b
            |
            _
        )
        "
    )
}

pub(crate) fn mips64_re() -> &'static Lazy<Regex> {
    regex!(
        r"(?ix)
        (?:
            \b
            |
            _
        )
        mips_?64
        (?:
            \b
            |
            _
        )
        "
    )
}

pub(crate) fn ppc32_re() -> &'static Lazy<Regex> {
    regex!(
        r"(?ix)
        (?:
            \b
            |
            _
        )
        (?:
            powerpc
            |
            ppc
        )
        (?:
            \b
            |
            _
        )
        "
    )
}

pub(crate) fn ppc64_re() -> &'static Lazy<Regex> {
    regex!(
        r"(?ix)
        (?:
            \b
            |
            _
        )
        (?:
             (?:
                 powerpc64
                 |
                 ppc64
             )
             (?:be)?
             |
             (?:
                 powerpc
                 |
                 ppc
             )
             (?:be)?
             _?64
        )
        (?:
            \b
            |
            _
        )
        "
    )
}

pub(crate) fn ppc64le_re() -> &'static Lazy<Regex> {
    regex!(
        r"(?ix)
        (?:
            \b
            |
            _
        )
        (?:
             # Debian calls this `ppc64el`.
             (?:
                 powerpc64
                 |
                 ppc64
             )
             (?:le|el)
             |
             (?:
                 powerpc
                 |
                 ppc
             )
             le
             _?64
        )
        (?:
            \b
            |
            _
        )
        "
    )
}

pub(crate) fn riscv64_re() -> &'static Lazy<Regex> {
    regex!(
        r"(?ix)
        (?:
            \b
            |
            _
        )
        # `gc` names the standard set of ISA extensions, which is what Rust's `riscv64gc` targets
        # build for.
        riscv(_?64(?:gc)?)?
        (?:
            \b
            |
            _
        )
        "
    )
}

pub(crate) fn s390x_re() -> &'static Lazy<Regex> {
    regex!(
        r"(?ix)
        (?:
            \b
            |
            _
        )
        s390x?(?:_?64)?
        (?:
            \b
            |
            _
        )
        "
    )
}

pub(crate) fn sparc64_re() -> &'static Lazy<Regex> {
    regex!(
        r"(?ix)
        (?:
            \b
            |
            _
        )
        sparc(?:_?64)?
        (?:
            \b
            |
            _
        )
        "
    )
}

pub(crate) fn x86_32_re() -> &'static Lazy<Regex> {
    regex!(
        r"(?ix)
        (?:
            \b
            |
            _
        )
        (?:
            386 | i386 | i586 | i686
            |
            # Node and Electron call 32-bit x86 `ia32`.
            ia32
            |
            x86[_-]32
            |
            # This is gross but the OS matcher will reject this on non-Windows
            # platforms.
            win32
        )
        (?:
            \b
            |
            _
        )
        "
    )
}

pub(crate) fn x86_64_re() -> &'static Lazy<Regex> {
    regex!(
        r"(?ix)
        (?:
            \b
            |
            _
        )
        (?:
            386 | i386 | i586 | i686
            |
            # Node and Electron call 32-bit x86 `ia32`.
            ia32
            |
            x86[_-]32
            |
            # The optional `v` level is a microarch level like `amd64v3`, which needs newer CPU
            # features. The picker prefers a plain build when it has a choice.
            (?:
                x86[_-]64
                |
                x64
                |
                amd64
            )
            (?:v\d+)?
            |
            linux64
            |
            # This is gross but the OS matcher will reject this on non-Windows
            # platforms.
            win64
            |
            # A 32-bit Windows build runs on 64-bit Windows, and some projects only ship that.
            win32
        )
        (?:
            \b
            |
            _
        )
        "
    )
}

// This is a regex to match all the different 64-bit CPU architecture strings we might
// encounter. This is used when filtering multiple matching assets for 64-bit architectures.
pub(crate) fn cpu_64_bit_re() -> &'static Lazy<Regex> {
    regex!(
        r"(?ix)
        (?:
            \b
            |
            _
        )
        (?:
            x86[_-]64
            |
            x64
            |
            amd64
            |
            linux64
            |
            win64
            |
            aarch[_-]?64
            |
            arm[_-]?64
            |
            armv8
            |
            loong(?:arch)?64
            |
            mips[_-]?64
            |
            powerpc(?:le)?[_-]?64
            |
            ppc(?:le)?[_-]?64
            |
            riscv[_-]?64
            |
            s390x?[_-]?64
            |
            sparc[_-]?64

        )
        # Some names add an endianness (`ppc64le`, `mips64el`), an ISA extension (`riscv64gc`), or a
        # microarch level (`amd64v3`) right after the `64`, with no separator. We leave out Apple's
        # `arm64e`, because third-party arm64e binaries don't run on macOS without a special boot
        # setting.
        (?:le|el|gc|v\d+)?
        (?:
            \b
            |
            _
        )
        "
    )
}

// Matches an x86-64 microarch level like `amd64v3` or `x86_64_v2`. A build for a higher level
// needs newer CPU features, like AVX2 for v3, so it can crash on an older CPU.
pub(crate) fn x86_64_microarch_level_re() -> &'static Lazy<Regex> {
    regex!(
        r"(?ix)
        (?:
            \b
            |
            _
        )
        (?:
            x86[_-]64
            |
            x64
            |
            amd64
        )
        [_-]?
        # There are only four levels. A bigger number is a version, like `amd64-v7`.
        v[1-4]
        # Many names put a version right after the arch, like `amd64-v2.1.6`, so a `.` only ends a
        # level when an extension follows it. The regex crate has no lookahead, so we spell out
        # what may come next. Extensions start with a letter, except for `.7z`.
        (?:
            [_-]
            |
            \.(?:[a-z]|7z)
            |
            $
        )
        "
    )
}

pub(crate) static ALL_ARCHES_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        &[
            aarch64_re(),
            arm_re(),
            loongarch64_re(),
            mipsle_re(),
            mips_re(),
            mips64le_re(),
            mips64_re(),
            ppc32_re(),
            ppc64_re(),
            ppc64le_re(),
            riscv64_re(),
            s390x_re(),
            sparc64_re(),
            x86_32_re(),
            x86_64_re(),
        ]
        .iter()
        .map(|r| format!("(?:{})", r.as_str()))
        .join("|"),
    )
    .unwrap()
});

#[cfg(test)]
mod test {

    use test_case::test_case;

    #[test_case("project-linux-amd64.tar.gz", true ; "amd64")]
    #[test_case("project-linux-x86_64.tar.gz", true ; "x86_64")]
    #[test_case("project-linux-arm64.tar.gz", true ; "arm64")]
    #[test_case("project-linux-ppc64.tar.gz", true ; "ppc64")]
    #[test_case("project-linux-ppc64le.tar.gz", true ; "ppc64le")]
    #[test_case("project-linux-powerpc64le.tar.gz", true ; "powerpc64le")]
    #[test_case("project-linux-mips64le.tar.gz", true ; "mips64le")]
    #[test_case("project-linux-mips64el.tar.gz", true ; "mips64el")]
    #[test_case("project-linux-riscv64gc.tar.gz", true ; "riscv64gc")]
    #[test_case("project-linux-amd64v3.tar.gz", true ; "amd64v3")]
    #[test_case("project-linux-x86_64_v2.tar.gz", true ; "x86_64_v2")]
    #[test_case("project-linux-x86_64v2.tar.gz", true ; "x86_64v2")]
    #[test_case("project-linux-amd64v10.tar.gz", true ; "multi-digit microarch level")]
    #[test_case("project-linux-armv8.tar.gz", true ; "armv8")]
    #[test_case("project-linux-loong64.tar.gz", true ; "loong64")]
    #[test_case("project-linux-loongarch64.tar.gz", true ; "loongarch64")]
    // Third-party arm64e binaries don't run on macOS without a special boot setting, so this must
    // not count as a normal 64-bit ARM build.
    #[test_case("project-darwin-arm64e.tar.gz", false ; "arm64e")]
    #[test_case("project-1.64.5-linux-386.tar.gz", false ; "64 in version")]
    #[test_case("project-linux-i686.tar.gz", false ; "i686")]
    #[test_case("project-linux-amd64x.tar.gz", false ; "unknown suffix")]
    #[test_case("project-linux-armv7l.tar.gz", false ; "armv7l")]
    #[test_case("project-linux-armhf.tar.gz", false ; "armhf")]
    fn cpu_64_bit_re(name: &str, expect: bool) {
        assert_eq!(super::cpu_64_bit_re().is_match(name), expect, "{name}");
    }

    #[test_case("project-linux-armv7.tar.gz", true ; "armv7")]
    #[test_case("project-linux-armv7l.tar.gz", true ; "armv7l")]
    #[test_case("project-linux-armv6l.tar.gz", true ; "armv6l")]
    #[test_case("project-linux-armhf.tar.gz", true ; "armhf")]
    #[test_case("project-linux-armel.tar.gz", true ; "armel")]
    #[test_case("project-linux-armv8.tar.gz", false ; "armv8 is 64-bit")]
    #[test_case("project-linux-armx.tar.gz", false ; "unknown suffix")]
    fn arm_re(name: &str, expect: bool) {
        assert_eq!(super::arm_re().is_match(name), expect, "{name}");
    }

    #[test_case("project-linux-arm64.tar.gz", true ; "arm64")]
    #[test_case("project-linux-armv8.tar.gz", true ; "armv8")]
    #[test_case("project-linux-armv7.tar.gz", false ; "armv7")]
    fn aarch64_re(name: &str, expect: bool) {
        assert_eq!(super::aarch64_re().is_match(name), expect, "{name}");
    }

    #[test_case("project-linux-ppc64.tar.gz", true ; "ppc64")]
    #[test_case("project-linux-ppc64le.tar.gz", false ; "ppc64le")]
    #[test_case("project-linux-ppc64el.tar.gz", false ; "ppc64el")]
    fn ppc64_re(name: &str, expect: bool) {
        assert_eq!(super::ppc64_re().is_match(name), expect, "{name}");
    }

    #[test_case("project-linux-loong64.tar.gz", true ; "loong64")]
    #[test_case("project-linux-loongarch64.tar.gz", true ; "loongarch64")]
    #[test_case("project-linux-loongarch.tar.gz", false ; "loongarch")]
    #[test_case("project-linux-loong32.tar.gz", false ; "loong32")]
    fn loongarch64_re(name: &str, expect: bool) {
        assert_eq!(super::loongarch64_re().is_match(name), expect, "{name}");
    }

    #[test_case("project-linux-ppc64le.tar.gz", true ; "ppc64le")]
    #[test_case("project-linux-ppc64el.tar.gz", true ; "ppc64el")]
    #[test_case("project-linux-ppc64.tar.gz", false ; "ppc64")]
    fn ppc64le_re(name: &str, expect: bool) {
        assert_eq!(super::ppc64le_re().is_match(name), expect, "{name}");
    }

    #[test_case("project-linux-386.tar.gz", true ; "386")]
    #[test_case("project-linux-i386.tar.gz", true ; "i386")]
    #[test_case("project.linux.i386", true ; "i386 as extension")]
    #[test_case("project-linux-i686.tar.gz", true ; "i686")]
    #[test_case("project-linux-ia32.tar.gz", true ; "ia32")]
    #[test_case("project-linux-i3860.tar.gz", false ; "unknown suffix")]
    fn x86_32_re(name: &str, expect: bool) {
        assert_eq!(super::x86_32_re().is_match(name), expect, "{name}");
    }

    #[test_case("project-linux-x86_64.tar.gz", true ; "x86_64")]
    #[test_case("project-linux-amd64v3.tar.gz", true ; "amd64v3")]
    #[test_case("project-linux-x86_64v2.tar.gz", true ; "x86_64v2")]
    #[test_case("project-linux-x64v4.tar.gz", true ; "x64v4")]
    #[test_case("project-linux-i386.tar.gz", true ; "i386")]
    #[test_case("project-win32.zip", true ; "win32")]
    #[test_case("project-linux-ia32.tar.gz", true ; "ia32")]
    #[test_case("project-linux-amd64x.tar.gz", false ; "unknown suffix")]
    fn x86_64_re(name: &str, expect: bool) {
        assert_eq!(super::x86_64_re().is_match(name), expect, "{name}");
    }

    #[test_case("project-linux-riscv64.tar.gz", true ; "riscv64")]
    #[test_case("project-linux-riscv64gc.tar.gz", true ; "riscv64gc")]
    #[test_case("project-linux-riscv64x.tar.gz", false ; "unknown suffix")]
    fn riscv64_re(name: &str, expect: bool) {
        assert_eq!(super::riscv64_re().is_match(name), expect, "{name}");
    }

    #[test_case("project-linux-amd64v3.tar.gz", true ; "no separator")]
    #[test_case("project-linux-amd64_v3.tar.gz", true ; "underscore")]
    #[test_case("project-linux-x86_64-v2.tar.gz", true ; "x86_64 with hyphen")]
    #[test_case("mihomo-linux-amd64-v3-v1.19.32.gz", true ; "level then version")]
    #[test_case("mihomo-linux-amd64-v3.gz", true ; "level then extension")]
    #[test_case("project-linux-amd64-v3.7z", true ; "level then 7z extension")]
    #[test_case("project-linux-amd64-v3.7.1.tar.gz", false ; "version that starts with 3.7")]
    #[test_case("project-linux-amd64-v3", true ; "level at end")]
    #[test_case("project-linux-amd64.tar.gz", false ; "plain")]
    #[test_case("syncthing-linux-amd64-v2.1.6.tar.gz", false ; "version after arch")]
    #[test_case("mihomo-linux-amd64-v1.19.32.gz", false ; "longer version after arch")]
    #[test_case("project-linux-amd64-v7.tar.gz", false ; "version with no dot after arch")]
    #[test_case("project-linux-amd64-v20240101.tar.gz", false ; "date version after arch")]
    fn x86_64_microarch_level_re(name: &str, expect: bool) {
        assert_eq!(
            super::x86_64_microarch_level_re().is_match(name),
            expect,
            "{name}"
        );
    }

    // The x86-64 spellings and microarch levels are written out separately in several regexes, so
    // this checks that they all agree on the same set of names.
    #[test_case("x86_64", false)]
    #[test_case("x86-64", false)]
    #[test_case("x64", false)]
    #[test_case("amd64", false)]
    #[test_case("AMD64", false)]
    #[test_case("X86_64", false)]
    #[test_case("linux64", false)]
    #[test_case("win64", false)]
    #[test_case("x86_64v2", true)]
    #[test_case("x86_64_v2", true)]
    #[test_case("x86_64-v2", true)]
    #[test_case("x86-64-v3", true)]
    #[test_case("x64v3", true)]
    #[test_case("x64-v4", true)]
    #[test_case("amd64v3", true)]
    #[test_case("amd64_v3", true)]
    #[test_case("amd64-v3", true)]
    #[test_case("x86-64_v2", true)]
    #[test_case("AMD64V3", true)]
    fn x86_64_regexes_agree(arch: &str, is_level: bool) {
        let name = format!("project-linux-{arch}.tar.gz");
        assert!(super::x86_64_re().is_match(&name), "x86_64_re: {name}");
        assert!(
            super::cpu_64_bit_re().is_match(&name),
            "cpu_64_bit_re: {name}"
        );
        assert!(
            super::ALL_ARCHES_RE.is_match(&name),
            "ALL_ARCHES_RE: {name}"
        );
        assert_eq!(
            super::x86_64_microarch_level_re().is_match(&name),
            is_level,
            "x86_64_microarch_level_re: {name}"
        );
    }

    // This writes out the x86-64 spellings too, so it has to stay in sync with `x86_64_re` for
    // plain builds. It does not take microarch levels.
    #[test_case("x86_64")]
    #[test_case("x86-64")]
    #[test_case("x64")]
    #[test_case("amd64")]
    fn macos_aarch64_and_x86_64_re_agrees(arch: &str) {
        let name = format!("project-darwin-{arch}.tar.gz");
        assert!(
            super::macos_aarch64_and_x86_64_re().is_match(&name),
            "{name}"
        );
    }

    #[test_case("x8664")]
    #[test_case("x8664v3")]
    #[test_case("x8664-v3")]
    fn x86_64_regexes_reject(arch: &str) {
        let name = format!("project-linux-{arch}.tar.gz");
        assert!(!super::x86_64_re().is_match(&name), "x86_64_re: {name}");
        assert!(
            !super::cpu_64_bit_re().is_match(&name),
            "cpu_64_bit_re: {name}"
        );
        assert!(
            !super::ALL_ARCHES_RE.is_match(&name),
            "ALL_ARCHES_RE: {name}"
        );
        assert!(
            !super::x86_64_microarch_level_re().is_match(&name),
            "x86_64_microarch_level_re: {name}"
        );
    }

    #[test_case("project-linux-riscv64gc.tar.gz", true ; "riscv64gc")]
    #[test_case("project-linux-amd64v3.tar.gz", true ; "amd64v3")]
    #[test_case("project-linux-armv7l.tar.gz", true ; "armv7l")]
    #[test_case("project-linux-armv6l.tar.gz", true ; "armv6l")]
    #[test_case("project-linux-armhf.tar.gz", true ; "armhf")]
    #[test_case("project-linux-armel.tar.gz", true ; "armel")]
    #[test_case("project-linux-armv8.tar.gz", true ; "armv8")]
    #[test_case("project-linux-ppc64el.tar.gz", true ; "ppc64el")]
    #[test_case("project-linux-loong64.tar.gz", true ; "loong64")]
    #[test_case("project-linux-loongarch64.tar.gz", true ; "loongarch64")]
    fn all_arches_re(name: &str, expect: bool) {
        assert_eq!(super::ALL_ARCHES_RE.is_match(name), expect, "{name}");
    }
}
