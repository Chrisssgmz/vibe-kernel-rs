use x86_64::instructions::interrupts;
use x86_64::instructions::port::Port;

use super::{BlockDevice, BlockError, SECTOR_SIZE};

const PRIMARY_IO_BASE: u16 = 0x1F0;
const PRIMARY_CTRL_PORT: u16 = 0x3F6;

const REG_DATA: u16 = 0;
const REG_SECTOR_COUNT: u16 = 2;
const REG_LBA_LOW: u16 = 3;
const REG_LBA_MID: u16 = 4;
const REG_LBA_HIGH: u16 = 5;
const REG_DRIVE_HEAD: u16 = 6;
const REG_STATUS_CMD: u16 = 7;

const STATUS_ERR: u8 = 0x01;
const STATUS_DRQ: u8 = 0x08;
const STATUS_DF: u8 = 0x20;
const STATUS_BSY: u8 = 0x80;

const CMD_IDENTIFY: u8 = 0xEC;
const CMD_READ_SECTORS: u8 = 0x20;
const CMD_WRITE_SECTORS: u8 = 0x30;
const CMD_CACHE_FLUSH: u8 = 0xE7;

const MAX_LBA28: u64 = 0x0FFF_FFFF;
const POLL_TIMEOUT: usize = 1_000_000;
const MODEL_BYTES: usize = 40;

pub struct AtaPioDrive {
    io_base: u16,
    ctrl_port: u16,
    is_slave: bool,
    read_only: bool,
    sector_count: u64,
    model: [u8; MODEL_BYTES],
    model_len: usize,
}

impl AtaPioDrive {
    /// Probes the x86 Primary Master ATA PIO drive (`0x1F0` / `0x3F6`) via
    /// ATA `IDENTIFY` (`0xEC`). Pass `read_only = true` to protect the boot
    /// image from accidental writes.
    pub fn probe_primary_master(read_only: bool) -> Result<Self, BlockError> {
        Self::probe_primary(false, read_only)
    }

    /// Probes the x86 Primary Slave ATA PIO drive (`0x1F0` / `0x3F6`, drive
    /// select `0xB0`/`0xF0`) via ATA `IDENTIFY` (`0xEC`) for persistent storage.
    pub fn probe_primary_slave(read_only: bool) -> Result<Self, BlockError> {
        Self::probe_primary(true, read_only)
    }

    fn probe_primary(is_slave: bool, read_only: bool) -> Result<Self, BlockError> {
        let mut drive = Self {
            io_base: PRIMARY_IO_BASE,
            ctrl_port: PRIMARY_CTRL_PORT,
            is_slave,
            read_only,
            sector_count: 0,
            model: [b' '; MODEL_BYTES],
            model_len: 0,
        };

        let identify_words = interrupts::without_interrupts(|| drive.identify())?;

        let sectors = u64::from(identify_words[60]) | (u64::from(identify_words[61]) << 16);
        if sectors == 0 {
            return Err(BlockError::NotPresent);
        }
        drive.sector_count = sectors;

        // ATA IDENTIFY words 27..=46 store the ASCII model string with each
        // 16-bit word byte-swapped (high byte first, then low byte).
        let mut idx = 0usize;
        for &word in &identify_words[27..=46] {
            let high = (word >> 8) as u8;
            let low = (word & 0xFF) as u8;
            drive.model[idx] = if (0x20..=0x7E).contains(&high) {
                high
            } else {
                b' '
            };
            drive.model[idx + 1] = if (0x20..=0x7E).contains(&low) {
                low
            } else {
                b' '
            };
            idx += 2;
        }
        let mut trimmed_len = MODEL_BYTES;
        while trimmed_len > 0 && drive.model[trimmed_len - 1] == b' ' {
            trimmed_len -= 1;
        }
        drive.model_len = trimmed_len;

        Ok(drive)
    }

    pub fn model(&self) -> &str {
        core::str::from_utf8(&self.model[..self.model_len]).unwrap_or("unknown")
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    fn read_u8(&self, offset: u16) -> u8 {
        // SAFETY: `self.io_base + offset` addresses a valid primary ATA bus
        // I/O register (`0x1F0..=0x1F7`) accessed inside `without_interrupts`.
        unsafe {
            let mut port: Port<u8> = Port::new(self.io_base + offset);
            port.read()
        }
    }

    fn write_u8(&self, offset: u16, value: u8) {
        // SAFETY: `self.io_base + offset` addresses a valid primary ATA bus
        // I/O register (`0x1F0..=0x1F7`) accessed inside `without_interrupts`.
        unsafe {
            let mut port: Port<u8> = Port::new(self.io_base + offset);
            port.write(value);
        }
    }

    fn read_data_u16(&self) -> u16 {
        // SAFETY: `self.io_base + REG_DATA` (`0x1F0`) is the 16-bit ATA PIO
        // data port read only after `DRQ` is asserted inside `without_interrupts`.
        unsafe {
            let mut port: Port<u16> = Port::new(self.io_base + REG_DATA);
            port.read()
        }
    }

    fn write_data_u16(&self, value: u16) {
        // SAFETY: `self.io_base + REG_DATA` (`0x1F0`) is the 16-bit ATA PIO
        // data port written only after `DRQ` is asserted inside `without_interrupts`.
        unsafe {
            let mut port: Port<u16> = Port::new(self.io_base + REG_DATA);
            port.write(value);
        }
    }

    fn io_delay_400ns(&self) {
        // SAFETY: Reading the ATA Alternate Status port (`0x3F6`) four times
        // introduces the standard ~400 ns settle delay without side effects.
        unsafe {
            let mut ctrl: Port<u8> = Port::new(self.ctrl_port);
            for _ in 0..4 {
                let _ = ctrl.read();
            }
        }
    }

    fn wait_not_busy(&self) -> Result<u8, BlockError> {
        for _ in 0..POLL_TIMEOUT {
            let status = self.read_u8(REG_STATUS_CMD);
            if status & STATUS_BSY == 0 {
                return Ok(status);
            }
            core::hint::spin_loop();
        }
        Err(BlockError::Timeout)
    }

    fn wait_drq(&self) -> Result<(), BlockError> {
        for _ in 0..POLL_TIMEOUT {
            let status = self.read_u8(REG_STATUS_CMD);
            if status & (STATUS_ERR | STATUS_DF) != 0 {
                return Err(BlockError::HardwareFault);
            }
            if status & STATUS_BSY == 0 && status & STATUS_DRQ != 0 {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err(BlockError::Timeout)
    }

    fn identify(&self) -> Result<[u16; 256], BlockError> {
        let drive_sel = if self.is_slave { 0xB0 } else { 0xA0 };
        self.write_u8(REG_DRIVE_HEAD, drive_sel);
        self.io_delay_400ns();

        self.write_u8(REG_SECTOR_COUNT, 0);
        self.write_u8(REG_LBA_LOW, 0);
        self.write_u8(REG_LBA_MID, 0);
        self.write_u8(REG_LBA_HIGH, 0);
        self.write_u8(REG_STATUS_CMD, CMD_IDENTIFY);

        let status = self.read_u8(REG_STATUS_CMD);
        if status == 0x00 || status == 0xFF {
            return Err(BlockError::NotPresent);
        }

        self.wait_not_busy()?;

        if self.read_u8(REG_LBA_MID) != 0 || self.read_u8(REG_LBA_HIGH) != 0 {
            return Err(BlockError::NotPresent);
        }

        self.wait_drq()?;

        let mut words = [0u16; 256];
        for word in &mut words {
            *word = self.read_data_u16();
        }
        Ok(words)
    }

    fn select_lba28(&self, lba: u64, sector_count: u8) -> Result<(), BlockError> {
        self.wait_not_busy()?;
        let drive_base = if self.is_slave { 0xF0 } else { 0xE0 };
        let head_bits = ((lba >> 24) & 0x0F) as u8;
        self.write_u8(REG_DRIVE_HEAD, drive_base | head_bits);
        self.io_delay_400ns();
        self.write_u8(REG_SECTOR_COUNT, sector_count);
        self.write_u8(REG_LBA_LOW, (lba & 0xFF) as u8);
        self.write_u8(REG_LBA_MID, ((lba >> 8) & 0xFF) as u8);
        self.write_u8(REG_LBA_HIGH, ((lba >> 16) & 0xFF) as u8);
        Ok(())
    }
}

impl BlockDevice for AtaPioDrive {
    fn sector_count(&self) -> u64 {
        self.sector_count
    }

    fn read_sector(&mut self, lba: u64, buf: &mut [u8; SECTOR_SIZE]) -> Result<(), BlockError> {
        if lba >= self.sector_count || lba > MAX_LBA28 {
            return Err(BlockError::OutOfBounds);
        }

        interrupts::without_interrupts(|| {
            self.select_lba28(lba, 1)?;
            self.write_u8(REG_STATUS_CMD, CMD_READ_SECTORS);
            self.io_delay_400ns();
            self.wait_drq()?;

            for chunk in buf.as_chunks_mut::<2>().0 {
                *chunk = self.read_data_u16().to_le_bytes();
            }
            Ok(())
        })
    }

    fn write_sector(&mut self, lba: u64, buf: &[u8; SECTOR_SIZE]) -> Result<(), BlockError> {
        if self.read_only {
            return Err(BlockError::ReadOnly);
        }
        if lba >= self.sector_count || lba > MAX_LBA28 {
            return Err(BlockError::OutOfBounds);
        }

        interrupts::without_interrupts(|| {
            self.select_lba28(lba, 1)?;
            self.write_u8(REG_STATUS_CMD, CMD_WRITE_SECTORS);
            self.io_delay_400ns();
            self.wait_drq()?;

            for &chunk in buf.as_chunks::<2>().0 {
                let word = u16::from_le_bytes(chunk);
                self.write_data_u16(word);
            }

            self.write_u8(REG_STATUS_CMD, CMD_CACHE_FLUSH);
            self.io_delay_400ns();
            let status = self.wait_not_busy()?;
            if status & (STATUS_ERR | STATUS_DF) != 0 {
                return Err(BlockError::HardwareFault);
            }
            Ok(())
        })
    }
}
