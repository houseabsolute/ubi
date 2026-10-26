use std::env;

// mostly copied from the current_platform crate.
fn main() {
    // Cargo sets the host and target env vars for build scripts, but not
    // crates:
    // https://doc.rust-lang.org/cargo/reference/environment-variables.html#environment-variables-cargo-sets-for-build-scripts
    // So we just re-export them to the crate code.
    println!("cargo:rustc-env=TARGET={}", env::var("TARGET").unwrap());
    // Cargo keeps a separate build of this script's output for each target, so the script never
    // needs to re-run when a source file changes. Without any `rerun-if` line, Cargo would re-run it
    // every time a file in the package changes. `rerun-if-env-changed=TARGET` can't be used here,
    // because it checks Cargo's own environment, not the `TARGET` that Cargo gives this script.
    println!("cargo:rerun-if-changed=build.rs");
}
