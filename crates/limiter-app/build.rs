//! Makes Windows ask for administrator rights when the program starts. Capturing
//! traffic needs them.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let target = |name: &str| std::env::var(name).unwrap_or_default();
    if target("CARGO_CFG_TARGET_ENV") != "msvc" {
        return;
    }
    // Only for the program: the tests of the library do not get these. The
    // linker writes the manifest, and there is no other one. DPI awareness is set
    // when the program starts.
    println!("cargo::rustc-link-arg-bins=/MANIFEST:EMBED");
    println!(
        "cargo::rustc-link-arg-bins=/MANIFESTUAC:level='requireAdministrator' uiAccess='false'"
    );
}
