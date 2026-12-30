#![no_std]
#![no_main]

use libos::{ABI_VERSION, abi_version, clock_ticks, entry, println};

entry!(main);

fn main() -> u64 {
    let ver = abi_version();
    let ticks = clock_ticks();
    println!("[init] Ring 3 userland started (ABI v{ver}, ticks={ticks})");

    if ver != ABI_VERSION {
        println!("[init] ABI mismatch: expected v{ABI_VERSION}, got v{ver}");
        return 2;
    }

    println!("[init] Ring 3 ELF checks passed, exiting with code 0");
    0
}
