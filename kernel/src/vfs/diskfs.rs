use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::storage::{BlockDevice, SECTOR_SIZE};

use super::{FileSystem, Metadata, NodeType, VfsError};

/// On-disk superblock signature (`RUSTFS01`).
pub const DISKFS_MAGIC: [u8; 8] = *b"RUSTFS01";
/// On-disk layout version.
pub const DISKFS_VERSION: u32 = 1;
/// Maximum simultaneous files in the persistent root directory.
pub const DISKFS_MAX_FILES: usize = 64;
/// First LBA of the directory table (`64 × 64 B = 8 sectors`).
pub const DISKFS_DIR_START_SECTOR: u64 = 1;
/// Number of 512-byte sectors occupied by the directory table.
pub const DISKFS_DIR_SECTORS: usize = 8;
/// First LBA of the file data region.
pub const DISKFS_DATA_START_SECTOR: u64 = DISKFS_DIR_START_SECTOR + DISKFS_DIR_SECTORS as u64;
/// Contiguous sectors reserved per file slot (`16 × 512 B = 8 KiB`).
pub const DISKFS_SECTORS_PER_FILE: usize = 16;
/// Maximum byte length of a single persistent file (`8 KiB`).
pub const DISKFS_MAX_FILE_SIZE: usize = DISKFS_SECTORS_PER_FILE * SECTOR_SIZE;
/// Minimum total sectors required on the backing block device (`1033`).
pub const DISKFS_MIN_SECTORS: u64 =
    DISKFS_DATA_START_SECTOR + (DISKFS_MAX_FILES * DISKFS_SECTORS_PER_FILE) as u64;

const ENTRY_BYTES: usize = 64;
const ENTRIES_PER_SECTOR: usize = SECTOR_SIZE / ENTRY_BYTES;
const MAX_NAME_LEN: usize = 47;

#[derive(Debug, Clone, Copy)]
struct DirEntry {
    used: bool,
    name_len: u8,
    size: u32,
    start_sector: u32,
    name: [u8; 48],
}

impl DirEntry {
    const fn empty() -> Self {
        Self {
            used: false,
            name_len: 0,
            size: 0,
            start_sector: 0,
            name: [0; 48],
        }
    }

    fn name_str(&self) -> Option<&str> {
        let len = usize::from(self.name_len).min(MAX_NAME_LEN);
        core::str::from_utf8(&self.name[..len]).ok()
    }

    fn encode(&self, out: &mut [u8; ENTRY_BYTES]) {
        out.fill(0);
        out[0] = u8::from(self.used);
        out[1] = self.name_len;
        out[4..8].copy_from_slice(&self.size.to_le_bytes());
        out[8..12].copy_from_slice(&self.start_sector.to_le_bytes());
        out[16..64].copy_from_slice(&self.name);
    }

    fn decode(raw: &[u8]) -> Self {
        let used = raw[0] != 0;
        let name_len = raw[1].min(MAX_NAME_LEN as u8);
        let size = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]])
            .min(DISKFS_MAX_FILE_SIZE as u32);
        let start_sector = u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]);
        let mut name = [0u8; 48];
        name.copy_from_slice(&raw[16..64]);
        Self {
            used,
            name_len,
            size,
            start_sector,
            name,
        }
    }
}

/// Safe (`0 unsafe`) persistent filesystem (`RUSTFS01`) backed by any [`BlockDevice`].
pub struct DiskFs<D: BlockDevice> {
    device: D,
    entries: [DirEntry; DISKFS_MAX_FILES],
}

impl<D: BlockDevice> DiskFs<D> {
    /// Mounts an existing `RUSTFS01` filesystem from `device`, or formats a
    /// fresh superblock and empty directory table if no valid signature exists.
    pub fn mount_or_format(mut device: D) -> Result<Self, VfsError> {
        let total = device.sector_count();
        if total < DISKFS_MIN_SECTORS {
            return Err(VfsError::InvalidPath);
        }

        let mut sb = [0u8; SECTOR_SIZE];
        device
            .read_sector(0, &mut sb)
            .map_err(|_| VfsError::InvalidPath)?;

        let magic_ok = sb[0..8] == DISKFS_MAGIC;
        let version = u32::from_le_bytes([sb[8], sb[9], sb[10], sb[11]]);

        let mut entries = [DirEntry::empty(); DISKFS_MAX_FILES];
        if magic_ok && version == DISKFS_VERSION {
            let mut sector = [0u8; SECTOR_SIZE];
            for sec_idx in 0..DISKFS_DIR_SECTORS {
                device
                    .read_sector(DISKFS_DIR_START_SECTOR + sec_idx as u64, &mut sector)
                    .map_err(|_| VfsError::InvalidPath)?;
                for slot in 0..ENTRIES_PER_SECTOR {
                    let idx = sec_idx * ENTRIES_PER_SECTOR + slot;
                    let off = slot * ENTRY_BYTES;
                    entries[idx] = DirEntry::decode(&sector[off..off + ENTRY_BYTES]);
                }
            }
            return Ok(Self { device, entries });
        }

        // Format fresh RUSTFS01 superblock and zeroed directory table.
        sb.fill(0);
        sb[0..8].copy_from_slice(&DISKFS_MAGIC);
        sb[8..12].copy_from_slice(&DISKFS_VERSION.to_le_bytes());
        sb[12..16].copy_from_slice(&(total as u32).to_le_bytes());
        sb[16..20].copy_from_slice(&(DISKFS_MAX_FILES as u32).to_le_bytes());
        sb[20..24].copy_from_slice(&(DISKFS_DATA_START_SECTOR as u32).to_le_bytes());
        sb[24..28].copy_from_slice(&(DISKFS_SECTORS_PER_FILE as u32).to_le_bytes());

        device
            .write_sector(0, &sb)
            .map_err(|_| VfsError::InvalidPath)?;

        let zero = [0u8; SECTOR_SIZE];
        for sec_idx in 0..DISKFS_DIR_SECTORS {
            device
                .write_sector(DISKFS_DIR_START_SECTOR + sec_idx as u64, &zero)
                .map_err(|_| VfsError::InvalidPath)?;
        }

        Ok(Self { device, entries })
    }

    /// Consumes the filesystem wrapper and returns the underlying block device.
    pub fn into_inner(self) -> D {
        self.device
    }

    fn parse_filename(path: &str) -> Result<Option<&str>, VfsError> {
        if !path.starts_with('/') {
            return Err(VfsError::InvalidPath);
        }
        if path == "/" {
            return Ok(None);
        }
        let name = path.trim_start_matches('/').trim_end_matches('/');
        if name.is_empty()
            || name.contains('/')
            || name == "."
            || name == ".."
            || name.len() > MAX_NAME_LEN
        {
            return Err(VfsError::InvalidPath);
        }
        Ok(Some(name))
    }

    fn find_slot(&self, name: &str) -> Option<usize> {
        self.entries
            .iter()
            .position(|e| e.used && e.name_str() == Some(name))
    }

    fn flush_entry_sector(&mut self, slot: usize) -> Result<(), VfsError> {
        let sec_idx = slot / ENTRIES_PER_SECTOR;
        let base_slot = sec_idx * ENTRIES_PER_SECTOR;
        let mut sector = [0u8; SECTOR_SIZE];
        for offset_slot in 0..ENTRIES_PER_SECTOR {
            let mut raw = [0u8; ENTRY_BYTES];
            self.entries[base_slot + offset_slot].encode(&mut raw);
            let off = offset_slot * ENTRY_BYTES;
            sector[off..off + ENTRY_BYTES].copy_from_slice(&raw);
        }
        self.device
            .write_sector(DISKFS_DIR_START_SECTOR + sec_idx as u64, &sector)
            .map_err(|_| VfsError::InvalidPath)
    }
}

impl<D: BlockDevice> FileSystem for DiskFs<D> {
    fn stat(&self, path: &str) -> Result<Metadata, VfsError> {
        match Self::parse_filename(path)? {
            None => Ok(Metadata {
                node_type: NodeType::Directory,
                size: self.entries.iter().filter(|e| e.used).count(),
            }),
            Some(name) => {
                let idx = self.find_slot(name).ok_or(VfsError::NotFound)?;
                Ok(Metadata {
                    node_type: NodeType::File,
                    size: self.entries[idx].size as usize,
                })
            }
        }
    }

    fn read(&self, _path: &str, _offset: usize, _buf: &mut [u8]) -> Result<usize, VfsError> {
        // Note: `BlockDevice::read_sector` takes `&mut self`; use `read_mut`
        // through `vfs::read` (which holds exclusive `&mut DiskFs` under Mutex).
        Err(VfsError::InvalidPath)
    }

    fn write(&mut self, path: &str, offset: usize, data: &[u8]) -> Result<usize, VfsError> {
        let Some(name) = Self::parse_filename(path)? else {
            return Err(VfsError::IsDirectory);
        };
        let idx = self.find_slot(name).ok_or(VfsError::NotFound)?;
        let end = offset.checked_add(data.len()).ok_or(VfsError::InvalidPath)?;
        if end > DISKFS_MAX_FILE_SIZE {
            return Err(VfsError::InvalidPath);
        }

        let start_sector = u64::from(self.entries[idx].start_sector);
        let old_size = self.entries[idx].size as usize;

        // Zero-fill gap if writing past previous EOF.
        if offset > old_size {
            let mut pos = old_size;
            let mut sec_buf = [0u8; SECTOR_SIZE];
            while pos < offset {
                let sec_off = pos / SECTOR_SIZE;
                let in_sec = pos % SECTOR_SIZE;
                let to_zero = (SECTOR_SIZE - in_sec).min(offset - pos);
                let lba = start_sector + sec_off as u64;
                self.device
                    .read_sector(lba, &mut sec_buf)
                    .map_err(|_| VfsError::InvalidPath)?;
                sec_buf[in_sec..in_sec + to_zero].fill(0);
                self.device
                    .write_sector(lba, &sec_buf)
                    .map_err(|_| VfsError::InvalidPath)?;
                pos += to_zero;
            }
        }

        let mut written = 0usize;
        let mut sec_buf = [0u8; SECTOR_SIZE];
        while written < data.len() {
            let abs_pos = offset + written;
            let sec_off = abs_pos / SECTOR_SIZE;
            let in_sec = abs_pos % SECTOR_SIZE;
            let chunk = (SECTOR_SIZE - in_sec).min(data.len() - written);
            let lba = start_sector + sec_off as u64;

            if chunk < SECTOR_SIZE {
                self.device
                    .read_sector(lba, &mut sec_buf)
                    .map_err(|_| VfsError::InvalidPath)?;
            }
            sec_buf[in_sec..in_sec + chunk].copy_from_slice(&data[written..written + chunk]);
            self.device
                .write_sector(lba, &sec_buf)
                .map_err(|_| VfsError::InvalidPath)?;
            written += chunk;
        }

        if end > old_size {
            self.entries[idx].size = end as u32;
            self.flush_entry_sector(idx)?;
        }
        Ok(written)
    }

    fn create_file(&mut self, path: &str) -> Result<(), VfsError> {
        let Some(name) = Self::parse_filename(path)? else {
            return Err(VfsError::IsDirectory);
        };
        if self.find_slot(name).is_some() {
            return Err(VfsError::AlreadyExists);
        }
        let slot = self
            .entries
            .iter()
            .position(|e| !e.used)
            .ok_or(VfsError::InvalidPath)?;

        let mut name_buf = [0u8; 48];
        name_buf[..name.len()].copy_from_slice(name.as_bytes());
        self.entries[slot] = DirEntry {
            used: true,
            name_len: name.len() as u8,
            size: 0,
            start_sector: (DISKFS_DATA_START_SECTOR + (slot * DISKFS_SECTORS_PER_FILE) as u64)
                as u32,
            name: name_buf,
        };
        self.flush_entry_sector(slot)
    }

    fn create_dir(&mut self, _path: &str) -> Result<(), VfsError> {
        Err(VfsError::InvalidPath)
    }

    fn truncate(&mut self, path: &str) -> Result<(), VfsError> {
        let Some(name) = Self::parse_filename(path)? else {
            return Err(VfsError::IsDirectory);
        };
        let idx = self.find_slot(name).ok_or(VfsError::NotFound)?;
        self.entries[idx].size = 0;
        self.flush_entry_sector(idx)
    }

    fn remove(&mut self, path: &str) -> Result<(), VfsError> {
        let Some(name) = Self::parse_filename(path)? else {
            return Err(VfsError::IsDirectory);
        };
        let idx = self.find_slot(name).ok_or(VfsError::NotFound)?;
        self.entries[idx] = DirEntry::empty();
        self.flush_entry_sector(idx)
    }

    fn list_dir(&self, path: &str) -> Result<Vec<String>, VfsError> {
        match Self::parse_filename(path)? {
            None => {
                let mut names: Vec<String> = self
                    .entries
                    .iter()
                    .filter(|e| e.used)
                    .filter_map(|e| e.name_str().map(ToString::to_string))
                    .collect();
                names.sort();
                Ok(names)
            }
            Some(name) => {
                if self.find_slot(name).is_some() {
                    Err(VfsError::NotDirectory)
                } else {
                    Err(VfsError::NotFound)
                }
            }
        }
    }
}

impl<D: BlockDevice> DiskFs<D> {
    /// Reads bytes from persistent file `path` starting at `offset` using
    /// mutable hardware access on the backing [`BlockDevice`].
    pub fn read_file(&mut self, path: &str, offset: usize, buf: &mut [u8]) -> Result<usize, VfsError> {
        let Some(name) = Self::parse_filename(path)? else {
            return Err(VfsError::IsDirectory);
        };
        let idx = self.find_slot(name).ok_or(VfsError::NotFound)?;
        let file_size = self.entries[idx].size as usize;
        if offset >= file_size || buf.is_empty() {
            return Ok(0);
        }

        let start_sector = u64::from(self.entries[idx].start_sector);
        let to_read = (file_size - offset).min(buf.len());
        let mut done = 0usize;
        let mut sec_buf = [0u8; SECTOR_SIZE];

        while done < to_read {
            let abs_pos = offset + done;
            let sec_off = abs_pos / SECTOR_SIZE;
            let in_sec = abs_pos % SECTOR_SIZE;
            let chunk = (SECTOR_SIZE - in_sec).min(to_read - done);
            let lba = start_sector + sec_off as u64;
            self.device
                .read_sector(lba, &mut sec_buf)
                .map_err(|_| VfsError::InvalidPath)?;
            buf[done..done + chunk].copy_from_slice(&sec_buf[in_sec..in_sec + chunk]);
            done += chunk;
        }
        Ok(done)
    }
}
