use itertools::Itertools;
use lazy_regex::{regex, Lazy};
use regex::Regex;
use std::sync::LazyLock;

// 32-bit ARM Android targets put the ABI right after the OS, as in `armv7-linux-androideabi`.
pub(crate) fn android_re() -> &'static Lazy<Regex> {
    regex!(r"(?i:(?:\b|_)android(?:eabi)?(?:\b|_))")
}

pub(crate) fn freebsd_re() -> &'static Lazy<Regex> {
    regex!(r"(?i:(?:\b|_)freebsd(?:\b|_))")
}

pub(crate) fn fuchsia() -> &'static Lazy<Regex> {
    regex!(r"(?i:(?:\b|_)fuchsia(?:\b|_))")
}

pub(crate) fn illumos_re() -> &'static Lazy<Regex> {
    regex!(r"(?i:(?:\b|_)illumos(?:\b|_))")
}

pub(crate) fn linux_re() -> &'static Lazy<Regex> {
    // The "static" thing is used by [`yao`](https://github.com/yao-pkg/pkg).
    regex!(r"(?i:(?:\b|_)linux(?:static)?(?:\b|_|32|64))")
}

pub(crate) fn macos_re() -> &'static Lazy<Regex> {
    regex!(r"(?i:(?:\b|_)(?:darwin|mac(?:osx?)?|osx)(?:\b|_))")
}

pub(crate) fn netbsd_re() -> &'static Lazy<Regex> {
    regex!(r"(?i:(?:\b|_)netbsd(?:\b|_))")
}

pub(crate) fn solaris_re() -> &'static Lazy<Regex> {
    regex!(r"(?i:(?:\b|_)solaris(?:\b|_))")
}

pub(crate) fn windows_re() -> &'static Lazy<Regex> {
    regex!(r"(?i:(?:\b|_)win(?:32|64|dows)?(?:\b|_))")
}

pub(crate) static ALL_OSES_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        &[
            freebsd_re(),
            fuchsia(),
            illumos_re(),
            linux_re(),
            macos_re(),
            netbsd_re(),
            solaris_re(),
            windows_re(),
        ]
        .iter()
        .map(|r| format!("(?:{})", r.as_str()))
        .join("|"),
    )
    .unwrap()
});
