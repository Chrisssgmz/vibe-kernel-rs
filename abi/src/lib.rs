#![no_std]

/// Current version of the Ring 0 <-> Ring 3 syscall ABI contract.
pub const ABI_VERSION: u32 = 4;

/// Lowest valid virtual address for user-space buffers and mappings (4 MiB).
pub const USER_SPACE_START: usize = 0x0000_0000_0040_0000;

/// Exclusive upper bound of the canonical lower-half user address space.
pub const USER_SPACE_END: usize = 0x0000_7FFF_FFFF_F000;

/// Standard input file descriptor.
pub const FD_STDIN: u64 = 0;

/// Standard output file descriptor.
pub const FD_STDOUT: u64 = 1;

/// Standard error file descriptor.
pub const FD_STDERR: u64 = 2;

/// Sentinel passed to `SpawnAsync` to keep the child's default `FD_STDIN`/`FD_STDOUT`.
pub const FD_INHERIT: u64 = u64::MAX;

/// Open flags for `SyscallNumber::Open`.
pub const O_RDONLY: u64 = 0;
pub const O_WRONLY: u64 = 1;
pub const O_RDWR: u64 = 2;
pub const O_CREATE: u64 = 4;
pub const O_TRUNC: u64 = 8;

/// Stable syscall numbers shared between Ring 0 (`kernel`) and Ring 3 (`userland`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u64)]
pub enum SyscallNumber {
    Exit = 0,
    Write = 1,
    ClockTicks = 2,
    GetAbiVersion = 3,
    Read = 4,
    Open = 5,
    Close = 6,
    GetPid = 7,
    Brk = 8,
    Spawn = 9,
    WaitPid = 10,
    ListDir = 11,
    Mkdir = 12,
    Unlink = 13,
    Yield = 14,
    SpawnAsync = 15,
    Pipe = 16,
    PowerOff = 17,
}

impl SyscallNumber {
    pub const fn from_u64(raw: u64) -> Option<Self> {
        match raw {
            0 => Some(Self::Exit),
            1 => Some(Self::Write),
            2 => Some(Self::ClockTicks),
            3 => Some(Self::GetAbiVersion),
            4 => Some(Self::Read),
            5 => Some(Self::Open),
            6 => Some(Self::Close),
            7 => Some(Self::GetPid),
            8 => Some(Self::Brk),
            9 => Some(Self::Spawn),
            10 => Some(Self::WaitPid),
            11 => Some(Self::ListDir),
            12 => Some(Self::Mkdir),
            13 => Some(Self::Unlink),
            14 => Some(Self::Yield),
            15 => Some(Self::SpawnAsync),
            16 => Some(Self::Pipe),
            17 => Some(Self::PowerOff),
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
    NotFound = 6,
    AlreadyExists = 7,
    OutOfMemory = 8,
    TooManyOpenFiles = 9,
    WouldBlock = 10,
    ExecFormatError = 11,
    BrokenPipe = 12,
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
            6 => Some(Self::NotFound),
            7 => Some(Self::AlreadyExists),
            8 => Some(Self::OutOfMemory),
            9 => Some(Self::TooManyOpenFiles),
            10 => Some(Self::WouldBlock),
            11 => Some(Self::ExecFormatError),
            12 => Some(Self::BrokenPipe),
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
