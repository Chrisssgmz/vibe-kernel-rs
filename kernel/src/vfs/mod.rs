use alloc::string::String;
use alloc::vec::Vec;

pub mod ramfs;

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
    fn remove(&mut self, path: &str) -> Result<(), VfsError>;
    fn list_dir(&self, path: &str) -> Result<Vec<String>, VfsError>;
}

pub trait CharDevice {
    fn write_bytes(&self, data: &[u8]) -> Result<usize, VfsError>;
}

pub struct SerialConsole;

impl CharDevice for SerialConsole {
    fn write_bytes(&self, data: &[u8]) -> Result<usize, VfsError> {
        let text = core::str::from_utf8(data).unwrap_or("\u{FFFD}");
        crate::serial_print!("{text}");
        Ok(data.len())
    }
}

pub struct VgaConsole;

impl CharDevice for VgaConsole {
    fn write_bytes(&self, data: &[u8]) -> Result<usize, VfsError> {
        let text = core::str::from_utf8(data).unwrap_or("\u{FFFD}");
        crate::print!("{text}");
        Ok(data.len())
    }
}
