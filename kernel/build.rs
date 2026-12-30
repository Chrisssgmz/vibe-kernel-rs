use std::path::PathBuf;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(has_userland_init)");

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let init_elf = manifest_dir
        .parent()
        .expect("kernel must live inside workspace root")
        .join("userland/target/x86_64-userland/release/init");

    println!("cargo:rerun-if-changed={}", init_elf.display());
    if init_elf.is_file() {
        println!("cargo:rustc-cfg=has_userland_init");
    }
}
