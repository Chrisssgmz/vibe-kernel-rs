use alloc::string::{String, ToString};
use alloc::vec::Vec;
use spin::{Lazy, Mutex};
use x86_64::instructions::interrupts;

use crate::storage::ata_pio::AtaPioDrive;

use self::diskfs::DiskFs;
use self::ramfs::RamFs;

pub mod diskfs;
pub mod ramfs;

static ROOT_FS: Lazy<Mutex<RamFs>> = Lazy::new(|| Mutex::new(RamFs::new()));
static DISK_FS: Lazy<Mutex<Option<DiskFs<AtaPioDrive>>>> = Lazy::new(|| Mutex::new(None));

/// Runs `f` with exclusive access to the kernel's global root [`RamFs`] under
/// `without_interrupts`.
pub fn with_root_fs<R>(f: impl FnOnce(&mut RamFs) -> R) -> R {
    interrupts::without_interrupts(|| {
        let mut fs = ROOT_FS.lock();
        f(&mut fs)
    })
}

/// Mounts the persistent ATA PIO [`DiskFs`] at `/disk`.
pub fn mount_disk_fs(fs: DiskFs<AtaPioDrive>) {
    interrupts::without_interrupts(|| {
        *DISK_FS.lock() = Some(fs);
    });
}

/// Returns `true` if a persistent disk filesystem is mounted at `/disk`.
pub fn is_disk_mounted() -> bool {
    interrupts::without_interrupts(|| DISK_FS.lock().is_some())
}

fn split_disk_mount(path: &str) -> Option<&str> {
    if path == "/disk" || path == "/disk/" {
        return Some("/");
    }
    path.strip_prefix("/disk").filter(|rest| rest.starts_with('/'))
}

fn with_disk_fs<R>(f: impl FnOnce(&mut DiskFs<AtaPioDrive>) -> Result<R, VfsError>) -> Result<R, VfsError> {
    interrupts::without_interrupts(|| {
        let mut guard = DISK_FS.lock();
        let disk = guard.as_mut().ok_or(VfsError::NotFound)?;
        f(disk)
    })
}

pub fn stat(path: &str) -> Result<Metadata, VfsError> {
    if let Some(sub) = split_disk_mount(path) {
        with_disk_fs(|disk| disk.stat(sub))
    } else {
        with_root_fs(|fs| fs.stat(path))
    }
}

pub fn read(path: &str, offset: usize, buf: &mut [u8]) -> Result<usize, VfsError> {
    if let Some(sub) = split_disk_mount(path) {
        with_disk_fs(|disk| disk.read_file(sub, offset, buf))
    } else {
        with_root_fs(|fs| fs.read(path, offset, buf))
    }
}

pub fn write(path: &str, offset: usize, data: &[u8]) -> Result<usize, VfsError> {
    if let Some(sub) = split_disk_mount(path) {
        with_disk_fs(|disk| disk.write(sub, offset, data))
    } else {
        with_root_fs(|fs| fs.write(path, offset, data))
    }
}

pub fn create_file(path: &str) -> Result<(), VfsError> {
    if let Some(sub) = split_disk_mount(path) {
        with_disk_fs(|disk| disk.create_file(sub))
    } else {
        with_root_fs(|fs| fs.create_file(path))
    }
}

pub fn create_dir(path: &str) -> Result<(), VfsError> {
    if let Some(sub) = split_disk_mount(path) {
        with_disk_fs(|disk| disk.create_dir(sub))
    } else {
        with_root_fs(|fs| fs.create_dir(path))
    }
}

pub fn truncate(path: &str) -> Result<(), VfsError> {
    if let Some(sub) = split_disk_mount(path) {
        with_disk_fs(|disk| disk.truncate(sub))
    } else {
        with_root_fs(|fs| fs.truncate(path))
    }
}

pub fn remove(path: &str) -> Result<(), VfsError> {
    if let Some(sub) = split_disk_mount(path) {
        with_disk_fs(|disk| disk.remove(sub))
    } else {
        with_root_fs(|fs| fs.remove(path))
    }
}

pub fn list_dir(path: &str) -> Result<Vec<String>, VfsError> {
    if let Some(sub) = split_disk_mount(path) {
        return with_disk_fs(|disk| disk.list_dir(sub));
    }
    let mut entries = with_root_fs(|fs| fs.list_dir(path))?;
    if path == "/" && is_disk_mounted() && !entries.iter().any(|e| e == "disk") {
        entries.push("disk".to_string());
        entries.sort();
    }
    Ok(entries)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VfsError {
    NotFound,
    AlreadyExists,
    IsDirectory,
    NotDirectory,
    NotEmpty,
    InvalidPath,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeType {
    File,
    Directory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Metadata {
    pub node_type: NodeType,
    pub size: usize,
}

pub trait FileSystem {
    fn stat(&self, path: &str) -> Result<Metadata, VfsError>;
    fn read(&self, path: &str, offset: usize, buf: &mut [u8]) -> Result<usize, VfsError>;
    fn write(&mut self, path: &str, offset: usize, data: &[u8]) -> Result<usize, VfsError>;
    fn create_file(&mut self, path: &str) -> Result<(), VfsError>;
    fn create_dir(&mut self, path: &str) -> Result<(), VfsError>;
    fn truncate(&mut self, path: &str) -> Result<(), VfsError>;
    fn remove(&mut self, path: &str) -> Result<(), VfsError>;
    fn list_dir(&self, path: &str) -> Result<Vec<String>, VfsError>;
}

pub trait CharDevice {
    fn write_bytes(&self, data: &[u8]) -> Result<usize, VfsError>;
}

pub struct SerialConsole;

impl CharDevice for SerialConsole {
    fn write_bytes(&self, data: &[u8]) -> Result<usize, VfsError> {
        for chunk in data.utf8_chunks() {
            if !chunk.valid().is_empty() {
                for (idx, part) in chunk.valid().split('\x0c').enumerate() {
                    if idx > 0 {
                        crate::serial_print!("\x1b[2J\x1b[H");
                    }
                    if !part.is_empty() {
                        crate::serial_print!("{part}");
                    }
                }
            }
            if !chunk.invalid().is_empty() {
                crate::serial_print!("\u{FFFD}");
            }
        }
        Ok(data.len())
    }
}

pub struct VgaConsole;

impl CharDevice for VgaConsole {
    fn write_bytes(&self, data: &[u8]) -> Result<usize, VfsError> {
        for chunk in data.utf8_chunks() {
            if !chunk.valid().is_empty() {
                crate::print!("{}", chunk.valid());
            }
            if !chunk.invalid().is_empty() {
                crate::print!("\u{FFFD}");
            }
        }
        Ok(data.len())
    }
}
