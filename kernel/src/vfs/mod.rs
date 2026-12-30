use alloc::string::String;
use alloc::vec::Vec;
use spin::{Lazy, Mutex};
use x86_64::instructions::interrupts;

use self::ramfs::RamFs;

pub mod ramfs;

static ROOT_FS: Lazy<Mutex<RamFs>> = Lazy::new(|| Mutex::new(RamFs::new()));

/// Runs `f` with exclusive access to the kernel's global root [`RamFs`] under
/// `without_interrupts`.
pub fn with_root_fs<R>(f: impl FnOnce(&mut RamFs) -> R) -> R {
    interrupts::without_interrupts(|| {
        let mut fs = ROOT_FS.lock();
        f(&mut fs)
    })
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
