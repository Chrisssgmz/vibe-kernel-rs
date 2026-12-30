#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(rust_kernel::test_runner)]
#![reexport_test_harness_main = "test_main"]

extern crate alloc;

use alloc::vec;
use bootloader::BootInfo;
use core::panic::PanicInfo;
use rust_kernel::elf::{self, ElfError};
use rust_kernel::memory::{self, BootInfoFrameAllocator};
use rust_kernel::vfs::FileSystem;
use rust_kernel::vfs::ramfs::RamFs;
use rust_kernel::{hlt_loop, test_panic_handler, usermode};
use spin::Mutex;
use x86_64::instructions::interrupts;
use x86_64::structures::paging::OffsetPageTable;

struct MemState {
    mapper: OffsetPageTable<'static>,
    frame_allocator: BootInfoFrameAllocator,
}

static MEM: Mutex<Option<MemState>> = Mutex::new(None);

#[cfg(has_userland_init)]
static INIT_ELF: &[u8] = include_bytes!("../../userland/target/x86_64-userland/release/init");

// SAFETY: `_start` is the unique freestanding entry point for the
// `userland_elf` integration test binary expected by `bootloader 0.9`.
#[unsafe(no_mangle)]
pub extern "C" fn _start(boot_info: &'static BootInfo) -> ! {
    kernel_main(boot_info)
}

fn kernel_main(boot_info: &'static BootInfo) -> ! {
    rust_kernel::init();

    // SAFETY: `boot_info` is supplied once by `bootloader 0.9` (`map_physical_memory`).
    let (mapper, frame_allocator) = unsafe { memory::init_kernel_memory(boot_info) };

    interrupts::without_interrupts(|| {
        *MEM.lock() = Some(MemState {
            mapper,
            frame_allocator,
        });
    });

    test_main();
    hlt_loop();
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    test_panic_handler(info)
}

fn build_synthetic_elf(entry: u64, seg_vaddr: u64) -> [u8; 128] {
    let mut buf = [0u8; 128];
    // ELF64 header (64 bytes)
    buf[0..4].copy_from_slice(&[0x7F, b'E', b'L', b'F']);
    buf[4] = 2; // ELFCLASS64
    buf[5] = 1; // ELFDATA2LSB
    buf[6] = 1; // EV_CURRENT
    buf[16..18].copy_from_slice(&2u16.to_le_bytes()); // ET_EXEC
    buf[18..20].copy_from_slice(&62u16.to_le_bytes()); // EM_X86_64
    buf[24..32].copy_from_slice(&entry.to_le_bytes()); // e_entry
    buf[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff
    buf[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize
    buf[56..58].copy_from_slice(&1u16.to_le_bytes()); // e_phnum

    // Program header at offset 64 (56 bytes)
    buf[64..68].copy_from_slice(&1u32.to_le_bytes()); // PT_LOAD
    buf[68..72].copy_from_slice(&5u32.to_le_bytes()); // PF_R | PF_X
    buf[72..80].copy_from_slice(&120u64.to_le_bytes()); // p_offset
    buf[80..88].copy_from_slice(&seg_vaddr.to_le_bytes()); // p_vaddr
    buf[96..104].copy_from_slice(&8u64.to_le_bytes()); // p_filesz
    buf[104..112].copy_from_slice(&8u64.to_le_bytes()); // p_memsz
    buf
}

#[test_case]
fn test_elf_rejects_malformed_and_kernel_segments() {
    assert_eq!(elf::validate_elf_header(&[0u8; 16]), Err(ElfError::TooSmall));
    assert_eq!(
        elf::validate_elf_header(&[0u8; 64]),
        Err(ElfError::InvalidMagic)
    );

    let bad_entry = build_synthetic_elf(0xFFFF_8000_0000_0000, 0x0000_0080_0000_0000);
    assert_eq!(
        elf::validate_elf_header(&bad_entry),
        Err(ElfError::OutOfUserSpace)
    );

    let kernel_seg_high = build_synthetic_elf(0x0000_0080_0000_0000, 0xFFFF_8000_0000_0000);
    let kernel_seg_vga = build_synthetic_elf(0x0000_0080_0000_0000, 0xb8000);

    interrupts::without_interrupts(|| {
        let mut guard = MEM.lock();
        let mem = guard.as_mut().expect("memory state not initialized");

        // SAFETY: Both synthetic ELFs fail validation in Pass 1 before any page is mapped.
        unsafe {
            assert_eq!(
                elf::load_elf(&kernel_seg_high, &mut mem.mapper, &mut mem.frame_allocator)
                    .unwrap_err(),
                ElfError::OutOfUserSpace
            );
            assert_eq!(
                elf::load_elf(&kernel_seg_vga, &mut mem.mapper, &mut mem.frame_allocator)
                    .unwrap_err(),
                ElfError::OutOfUserSpace
            );
        }
    });
}

#[test_case]
fn test_load_and_run_userland_init_elf() {
    #[cfg(not(has_userland_init))]
    panic!("userland/init ELF not built; run `cd userland && cargo build --release` first");

    #[cfg(has_userland_init)]
    {
        let mut fs = RamFs::new();
        fs.create_dir("/bin").expect("create /bin failed");
        fs.create_file("/bin/init").expect("create /bin/init failed");
        fs.write("/bin/init", 0, INIT_ELF)
            .expect("write /bin/init failed");

        let meta = fs.stat("/bin/init").expect("stat /bin/init failed");
        let mut elf_bytes = vec![0u8; meta.size];
        let n = fs
            .read("/bin/init", 0, &mut elf_bytes)
            .expect("read /bin/init failed");
        assert_eq!(n, INIT_ELF.len());

        let loaded = interrupts::without_interrupts(|| {
            let mut guard = MEM.lock();
            let mem = guard.as_mut().expect("memory state not initialized");
            // SAFETY: Validated `userland/init` ELF mapped into unused PML4 index 1.
            unsafe { elf::load_elf(&elf_bytes, &mut mem.mapper, &mut mem.frame_allocator) }
                .expect("failed to load userland/init ELF")
        });

        // SAFETY: `loaded.entry` and `loaded.stack_top` were mapped and zeroed by `elf::load_elf`.
        let exit_code = unsafe { usermode::enter_user_mode(loaded.entry, loaded.stack_top) };
        assert_eq!(exit_code, 0);
    }
}
