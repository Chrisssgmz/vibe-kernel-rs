#![no_std]

/// Current version of the Ring 0 <-> Ring 3 syscall ABI contract.
pub const ABI_VERSION: u32 = 1;

/// Lowest valid virtual address for user-space buffers and mappings (4 MiB).
pub const USER_SPACE_START: usize = 0x0000_0000_0040_0000;

/// Exclusive upper bound of the canonical lower-half user address space.
pub const USER_SPACE_END: usize = 0x0000_7FFF_FFFF_F000;

/// Standard output file descriptor.
pub const FD_STDOUT: u64 = 1;

/// Standard error file descriptor.
pub const FD_STDERR: u64 = 2;

/// Stable syscall numbers shared between Ring 0 (`kernel`) and Ring 3 (`userland`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u64)]
pub enum SyscallNumber {
    Exit = 0,
    Write = 1,
    ClockTicks = 2,
    GetAbiVersion = 3,
}

impl SyscallNumber {
    pub const fn from_u64(raw: u64) -> Option<Self> {
        match raw {
            0 => Some(Self::Exit),
            1 => Some(Self::Write),
            2 => Some(Self::ClockTicks),
            3 => Some(Self::GetAbiVersion),
            _ => None,
        }
    }
}

/// Stable negative-encoded error codes returned in `RAX` on syscall failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i64)]
pub enum Errno {
    InvalidSyscall = 1,
    InvalidArgument = 2,
    BadAddress = 3,
    BadFileDescriptor = 4,
    PermissionDenied = 5,
}

impl Errno {
    pub const fn to_syscall_ret(self) -> u64 {
        (-(self as i64)) as u64
    }

    pub const fn from_i64(code: i64) -> Option<Self> {
        match code {
            1 => Some(Self::InvalidSyscall),
            2 => Some(Self::InvalidArgument),
            3 => Some(Self::BadAddress),
            4 => Some(Self::BadFileDescriptor),
            5 => Some(Self::PermissionDenied),
            _ => None,
        }
    }
}

/// Decodes a raw `RAX` syscall return value into `Ok(value)` or `Err(Errno)`.
pub const fn decode_syscall_ret(raw: u64) -> Result<u64, Errno> {
    let signed = raw as i64;
    if signed < 0 {
        let code = signed.saturating_neg();
        match Errno::from_i64(code) {
            Some(errno) => Err(errno),
            None => Err(Errno::InvalidArgument),
        }
    } else {
        Ok(raw)
    }
}
