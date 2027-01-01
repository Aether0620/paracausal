//! Makes Windows ask for administrator rights when the program starts, which
//! capturing traffic needs, and gives it its icon and version details.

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

    const ICON: &str = "../../assets/icon.ico";
    println!("cargo::rerun-if-changed={ICON}");
    // The version numbers come from Cargo.toml. Windows shows the description as
    // the program's name, such as in Task Manager and when it asks for the rights.
    winresource::WindowsResource::new()
        .set_icon(ICON)
        .set("ProductName", "Paracausal")
        .set("FileDescription", "Paracausal")
        .set("InternalName", "paracausal")
        .set("OriginalFilename", "paracausal.exe")
        .compile_for("paracausal")
        .expect("the icon and the version details");
}
