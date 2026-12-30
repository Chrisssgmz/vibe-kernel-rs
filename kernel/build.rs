use std::path::PathBuf;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(has_userland_init)");
    println!("cargo:rustc-check-cfg=cfg(has_userland_hello)");
    println!("cargo:rustc-check-cfg=cfg(has_userland_sh)");
    println!("cargo:rustc-check-cfg=cfg(has_userland_upper)");

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let release_dir = manifest_dir
        .parent()
        .expect("kernel must live inside workspace root")
        .join("userland/target/x86_64-userland/release");

    for (bin, cfg_name) in [
        ("init", "has_userland_init"),
        ("hello", "has_userland_hello"),
        ("sh", "has_userland_sh"),
        ("upper", "has_userland_upper"),
    ] {
        let path = release_dir.join(bin);
        println!("cargo:rerun-if-changed={}", path.display());
        if path.is_file() {
            println!("cargo:rustc-cfg={cfg_name}");
        }
    }
}
