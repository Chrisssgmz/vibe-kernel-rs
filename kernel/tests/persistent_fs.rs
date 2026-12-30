#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(rust_kernel::test_runner)]
#![reexport_test_harness_main = "test_main"]

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::vec;
use bootloader::BootInfo;
use core::panic::PanicInfo;
use rust_kernel::storage::{BlockDevice, BlockError, SECTOR_SIZE};
use rust_kernel::vfs::diskfs::{DISKFS_MAX_FILE_SIZE, DiskFs};
use rust_kernel::vfs::{FileSystem, NodeType, VfsError};
use rust_kernel::{hlt_loop, memory, test_panic_handler, vfs};

/// Sparse in-memory `BlockDevice` storing only written sectors so a full 1 MiB
/// (2048-sector) disk fits comfortably inside the 512 KiB test heap.
struct SparseDisk {
    sectors: u64,
    blocks: BTreeMap<u64, [u8; SECTOR_SIZE]>,
}

impl SparseDisk {
    fn new(sectors: u64) -> Self {
        Self {
            sectors,
            blocks: BTreeMap::new(),
        }
    }
}

impl BlockDevice for SparseDisk {
    fn sector_count(&self) -> u64 {
        self.sectors
    }

    fn read_sector(&mut self, lba: u64, buf: &mut [u8; SECTOR_SIZE]) -> Result<(), BlockError> {
        if lba >= self.sectors {
            return Err(BlockError::OutOfBounds);
        }
        if let Some(data) = self.blocks.get(&lba) {
            buf.copy_from_slice(data);
        } else {
            buf.fill(0);
        }
        Ok(())
    }

    fn write_sector(&mut self, lba: u64, buf: &[u8; SECTOR_SIZE]) -> Result<(), BlockError> {
        if lba >= self.sectors {
            return Err(BlockError::OutOfBounds);
        }
        self.blocks.insert(lba, *buf);
        Ok(())
    }
}

// SAFETY: `_start` is the unique freestanding entry point for the
// `persistent_fs` integration test binary expected by `bootloader 0.9`.
#[unsafe(no_mangle)]
pub extern "C" fn _start(boot_info: &'static BootInfo) -> ! {
    kernel_main(boot_info)
}

fn kernel_main(boot_info: &'static BootInfo) -> ! {
    rust_kernel::init();

    // SAFETY: `boot_info` is supplied once by `bootloader 0.9` (`map_physical_memory`).
    let _ = unsafe { memory::init_kernel_memory(boot_info) };

    test_main();
    hlt_loop();
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    test_panic_handler(info)
}

#[test_case]
fn test_diskfs_format_crud_and_remount_persistence() {
    let raw_disk = SparseDisk::new(2048);
    let mut fs = DiskFs::mount_or_format(raw_disk).expect("format DiskFs failed");

    // Create two files, including multi-sector content (> 512 bytes)
    fs.create_file("/hello.txt").expect("create /hello.txt failed");
    fs.write("/hello.txt", 0, b"persisted across reboot!")
        .expect("write /hello.txt failed");

    fs.create_file("/big.bin").expect("create /big.bin failed");
    let big_payload = vec![0x5Au8; 1200];
    assert_eq!(fs.write("/big.bin", 0, &big_payload), Ok(1200));

    // Create and remove a temporary file
    fs.create_file("/temp.txt").expect("create /temp.txt failed");
    fs.write("/temp.txt", 0, b"ephemeral").expect("write /temp.txt failed");
    fs.remove("/temp.txt").expect("remove /temp.txt failed");
    assert_eq!(fs.stat("/temp.txt"), Err(VfsError::NotFound));

    // Simulate cold reboot: drop DiskFs, recover raw sectors, and remount
    let persisted_disk = fs.into_inner();
    let mut remounted =
        DiskFs::mount_or_format(persisted_disk).expect("remount DiskFs failed");

    let entries = remounted.list_dir("/").expect("list_dir / failed");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0], "big.bin");
    assert_eq!(entries[1], "hello.txt");

    let meta = remounted.stat("/hello.txt").expect("stat /hello.txt failed");
    assert_eq!(meta.node_type, NodeType::File);
    assert_eq!(meta.size, 24);

    let mut read_buf = [0u8; 64];
    let n = remounted
        .read_file("/hello.txt", 0, &mut read_buf)
        .expect("read_file /hello.txt failed");
    assert_eq!(&read_buf[..n], b"persisted across reboot!");

    let mut big_out = vec![0u8; 1200];
    assert_eq!(remounted.read_file("/big.bin", 0, &mut big_out), Ok(1200));
    assert_eq!(big_out, big_payload);

    // Truncate and verify persisted size = 0 after another remount
    remounted.truncate("/hello.txt").expect("truncate failed");
    let remounted2 = DiskFs::mount_or_format(remounted.into_inner()).expect("remount 2 failed");
    assert_eq!(remounted2.stat("/hello.txt").unwrap().size, 0);
}

#[test_case]
fn test_diskfs_bounds_and_errors() {
    // Undersized disk rejected
    let tiny = SparseDisk::new(16);
    assert!(DiskFs::mount_or_format(tiny).is_err());

    let mut fs = DiskFs::mount_or_format(SparseDisk::new(2048)).expect("format failed");
    assert_eq!(fs.create_dir("/sub"), Err(VfsError::InvalidPath));
    assert_eq!(fs.create_file("/nested/file"), Err(VfsError::InvalidPath));
    assert_eq!(fs.create_file("/.."), Err(VfsError::InvalidPath));

    fs.create_file("/a.txt").expect("create /a.txt failed");
    assert_eq!(fs.create_file("/a.txt"), Err(VfsError::AlreadyExists));

    // Writing past 8 KiB file slot limit rejected
    assert_eq!(
        fs.write("/a.txt", DISKFS_MAX_FILE_SIZE, b"x"),
        Err(VfsError::InvalidPath)
    );
    assert_eq!(fs.remove("/missing"), Err(VfsError::NotFound));
}

#[test_case]
fn test_vfs_mount_routing_unmounted_disk() {
    assert!(!vfs::is_disk_mounted());
    assert_eq!(vfs::stat("/disk"), Err(VfsError::NotFound));
    assert_eq!(vfs::stat("/disk/foo"), Err(VfsError::NotFound));

    vfs::create_dir("/tmp").expect("create /tmp failed");
    vfs::create_file("/tmp/ram.txt").expect("create /tmp/ram.txt failed");
    vfs::write("/tmp/ram.txt", 0, b"ramfs").expect("write /tmp/ram.txt failed");

    let mut buf = [0u8; 16];
    let n = vfs::read("/tmp/ram.txt", 0, &mut buf).expect("read /tmp/ram.txt failed");
    assert_eq!(&buf[..n], b"ramfs");

    let root = vfs::list_dir("/").expect("list_dir / failed");
    assert!(root.iter().any(|e| e == "tmp"));
    assert!(!root.iter().any(|e| e == "disk"));
}
