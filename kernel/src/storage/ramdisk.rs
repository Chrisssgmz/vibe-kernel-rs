use alloc::vec;
use alloc::vec::Vec;

use super::{BlockDevice, BlockError, SECTOR_SIZE};

/// Safe in-memory block device backed by a contiguous `Vec<u8>`.
pub struct RamDisk {
    data: Vec<u8>,
    sectors: u64,
}

impl RamDisk {
    pub fn new(sectors: usize) -> Self {
        let byte_len = sectors
            .checked_mul(SECTOR_SIZE)
            .expect("RamDisk size overflow");
        Self {
            data: vec![0u8; byte_len],
            sectors: sectors as u64,
        }
    }
}

impl BlockDevice for RamDisk {
    fn sector_count(&self) -> u64 {
        self.sectors
    }

    fn read_sector(&mut self, lba: u64, buf: &mut [u8; SECTOR_SIZE]) -> Result<(), BlockError> {
        if lba >= self.sectors {
            return Err(BlockError::OutOfBounds);
        }
        let start = (lba as usize) * SECTOR_SIZE;
        buf.copy_from_slice(&self.data[start..start + SECTOR_SIZE]);
        Ok(())
    }

    fn write_sector(&mut self, lba: u64, buf: &[u8; SECTOR_SIZE]) -> Result<(), BlockError> {
        if lba >= self.sectors {
            return Err(BlockError::OutOfBounds);
        }
        let start = (lba as usize) * SECTOR_SIZE;
        self.data[start..start + SECTOR_SIZE].copy_from_slice(buf);
        Ok(())
    }
}
