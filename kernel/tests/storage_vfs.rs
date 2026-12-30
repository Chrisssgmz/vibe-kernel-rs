#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(rust_kernel::test_runner)]
#![reexport_test_harness_main = "test_main"]

extern crate alloc;

use bootloader::BootInfo;
use core::panic::PanicInfo;
use rust_kernel::allocator;
use rust_kernel::memory::{self, BootInfoFrameAllocator};
use rust_kernel::storage::ata_pio::AtaPioDrive;
use rust_kernel::storage::ramdisk::RamDisk;
use rust_kernel::storage::{BlockDevice, BlockError, SECTOR_SIZE};
use rust_kernel::vfs::ramfs::RamFs;
use rust_kernel::vfs::{CharDevice, FileSystem, Metadata, NodeType, SerialConsole, VfsError};
use rust_kernel::{hlt_loop, test_panic_handler};
use x86_64::VirtAddr;

// SAFETY: `_start` is the unique freestanding entry point for the
// `storage_vfs` integration test binary expected by `bootloader 0.9`,
// receiving `&'static BootInfo` via the System V C ABI.
#[unsafe(no_mangle)]
pub extern "C" fn _start(boot_info: &'static BootInfo) -> ! {
    kernel_main(boot_info)
}

fn kernel_main(boot_info: &'static BootInfo) -> ! {
    rust_kernel::init();

    let phys_mem_offset = VirtAddr::new(boot_info.physical_memory_offset);
    // SAFETY: `bootloader 0.9` (`map_physical_memory`) maps all physical
    // memory at `phys_mem_offset` and `memory::init` is called once.
    let mut mapper = unsafe { memory::init(phys_mem_offset) };
    // SAFETY: `boot_info.memory_map` is provided by the bootloader and all
    // `Usable` regions are free at startup.
    let mut frame_allocator = unsafe { BootInfoFrameAllocator::init(&boot_info.memory_map) };

    allocator::init_heap(&mut mapper, &mut frame_allocator).expect("heap initialization failed");

    test_main();
    hlt_loop();
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    test_panic_handler(info)
}

#[test_case]
fn test_ata_pio_identify_and_read_mbr() {
    let mut drive =
        AtaPioDrive::probe_primary_master(true).expect("Primary Master ATA drive must be present");
    assert!(drive.is_read_only());
    assert!(drive.sector_count() > 0);
    assert!(!drive.model().is_empty());

    let mut mbr = [0u8; SECTOR_SIZE];
    drive
        .read_sector(0, &mut mbr)
        .expect("reading MBR sector 0 failed");
    assert_eq!([mbr[510], mbr[511]], [0x55, 0xAA]);

    assert_eq!(drive.write_sector(0, &mbr), Err(BlockError::ReadOnly));
    assert_eq!(
        drive.read_sector(drive.sector_count(), &mut mbr),
        Err(BlockError::OutOfBounds)
    );
}

#[test_case]
fn test_ramdisk_read_write_and_bounds() {
    let mut disk = RamDisk::new(8);
    assert_eq!(disk.sector_count(), 8);

    let mut write_buf = [0u8; SECTOR_SIZE];
    for (i, byte) in write_buf.iter_mut().enumerate() {
        *byte = (i % 251) as u8;
    }

    disk.write_sector(3, &write_buf)
        .expect("writing sector 3 failed");

    let mut read_buf = [0u8; SECTOR_SIZE];
    disk.read_sector(3, &mut read_buf)
        .expect("reading sector 3 failed");
    assert_eq!(read_buf, write_buf);

    let mut empty_buf = [0xFFu8; SECTOR_SIZE];
    disk.read_sector(4, &mut empty_buf)
        .expect("reading sector 4 failed");
    assert!(empty_buf.iter().all(|&b| b == 0));

    assert_eq!(
        disk.read_sector(8, &mut read_buf),
        Err(BlockError::OutOfBounds)
    );
    assert_eq!(
        disk.write_sector(8, &write_buf),
        Err(BlockError::OutOfBounds)
    );
}

#[test_case]
fn test_ramfs_crud_and_directories() {
    let mut fs = RamFs::new();

    assert_eq!(
        fs.stat("/"),
        Ok(Metadata {
            node_type: NodeType::Directory,
            size: 0
        })
    );

    fs.create_dir("/dev").expect("create /dev failed");
    fs.create_dir("/tmp").expect("create /tmp failed");
    assert_eq!(fs.create_dir("/tmp"), Err(VfsError::AlreadyExists));

    fs.create_file("/tmp/hello.txt")
        .expect("create /tmp/hello.txt failed");
    assert_eq!(
        fs.write("/tmp/hello.txt", 0, b"rust-kernel"),
        Ok(11)
    );
    assert_eq!(fs.write("/tmp/hello.txt", 5, b"OSDEV!"), Ok(6));

    assert_eq!(
        fs.stat("/tmp/hello.txt"),
        Ok(Metadata {
            node_type: NodeType::File,
            size: 11
        })
    );

    let mut out = [0u8; 16];
    let n = fs
        .read("/tmp/hello.txt", 0, &mut out)
        .expect("read failed");
    assert_eq!(&out[..n], b"rust-OSDEV!");

    let mut partial = [0u8; 5];
    let pn = fs
        .read("/tmp/hello.txt", 5, &mut partial)
        .expect("partial read failed");
    assert_eq!(&partial[..pn], b"OSDEV");

    assert_eq!(fs.list_dir("/").expect("list / failed"), ["dev", "tmp"]);
    assert_eq!(
        fs.list_dir("/tmp").expect("list /tmp failed"),
        ["hello.txt"]
    );

    assert_eq!(fs.remove("/tmp"), Err(VfsError::NotEmpty));
    assert_eq!(fs.read("/tmp", 0, &mut out), Err(VfsError::IsDirectory));
    assert_eq!(fs.stat("relative/path"), Err(VfsError::InvalidPath));
    assert_eq!(fs.stat("/tmp/../dev"), Err(VfsError::InvalidPath));
    assert_eq!(fs.stat("/missing"), Err(VfsError::NotFound));

    fs.remove("/tmp/hello.txt")
        .expect("remove /tmp/hello.txt failed");
    fs.remove("/tmp").expect("remove empty /tmp failed");
    assert_eq!(fs.stat("/tmp"), Err(VfsError::NotFound));
}

#[test_case]
fn test_char_device_serial_write() {
    let console = SerialConsole;
    let written = console
        .write_bytes(b"[char_dev:ok] ")
        .expect("serial char device write failed");
    assert_eq!(written, 14);
}
