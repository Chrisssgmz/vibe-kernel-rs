use alloc::collections::{BTreeMap, VecDeque};
use alloc::string::{String, ToString};
use alloc::vec;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use abi::{
    Errno, FD_INHERIT, FD_STDERR, FD_STDIN, FD_STDOUT, O_CREATE, O_RDONLY, O_RDWR, O_TRUNC,
    O_WRONLY,
};
use spin::{Lazy, Mutex};
use x86_64::VirtAddr;
use x86_64::instructions::interrupts;
use x86_64::registers::control::Cr3;
use x86_64::structures::paging::{Page, PhysFrame, Size4KiB};

use crate::memory::{self, GlobalFrameAllocator};
use crate::pipe::{self, PipeReader, PipeWriter};
use crate::usermode::{self, TrapFrame};
use crate::vfs::{CharDevice, FileSystem, SerialConsole, VfsError, VgaConsole};
use crate::{elf, keyboard, syscall, vfs};

/// Start of the per-process dynamic heap (`sys_brk`) inside private `PML4[1]`.
pub const USER_HEAP_START: u64 = 0x0000_0080_0040_0000;
/// Exclusive upper bound of the per-process dynamic heap (1 MiB).
pub const USER_HEAP_MAX: u64 = 0x0000_0080_0050_0000;
/// Maximum open file descriptors per process.
pub const MAX_FDS: usize = 32;
/// Maximum simultaneous nested `spawn_from_vfs` executions.
pub const MAX_PROCESS_DEPTH: usize = syscall::MAX_SYSCALL_DEPTH;

const PAGE_SIZE: u64 = 4096;
/// Preemptive Ring 3 round-robin time slice in PIT ticks (`2` ticks = 20 ms).
const QUANTUM_TICKS: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pid(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessState {
    Ready,
    Running,
    Exited(u64),
}

#[derive(Debug, Clone)]
enum FileDescriptor {
    Stdin,
    Stdout,
    Stderr,
    VfsFile {
        path: String,
        offset: usize,
        readable: bool,
        writable: bool,
    },
    PipeRead(PipeReader),
    PipeWrite(PipeWriter),
}

struct Process {
    l4_frame: PhysFrame<Size4KiB>,
    fd_table: BTreeMap<u64, FileDescriptor>,
    brk_start: u64,
    brk_current: u64,
    brk_mapped_end: u64,
    saved_ctx: TrapFrame,
    quantum: u8,
    state: ProcessState,
}

impl Process {
    fn new(l4_frame: PhysFrame<Size4KiB>, saved_ctx: TrapFrame, state: ProcessState) -> Self {
        let mut fd_table = BTreeMap::new();
        fd_table.insert(FD_STDIN, FileDescriptor::Stdin);
        fd_table.insert(FD_STDOUT, FileDescriptor::Stdout);
        fd_table.insert(FD_STDERR, FileDescriptor::Stderr);
        Self {
            l4_frame,
            fd_table,
            brk_start: USER_HEAP_START,
            brk_current: USER_HEAP_START,
            brk_mapped_end: USER_HEAP_START,
            saved_ctx,
            quantum: QUANTUM_TICKS,
            state,
        }
    }

    fn alloc_fd(&self) -> Result<u64, Errno> {
        for fd in 3..(MAX_FDS as u64) {
            if !self.fd_table.contains_key(&fd) {
                return Ok(fd);
            }
        }
        Err(Errno::TooManyOpenFiles)
    }
}

static NEXT_PID: AtomicU64 = AtomicU64::new(1);
static CURRENT_PID: AtomicU64 = AtomicU64::new(0);
static SCHED_ROOT_PID: AtomicU64 = AtomicU64::new(0);
static ACTIVE_DEPTH: AtomicUsize = AtomicUsize::new(0);
static PROCESS_TABLE: Lazy<Mutex<BTreeMap<Pid, Process>>> = Lazy::new(|| Mutex::new(BTreeMap::new()));
static RUN_QUEUE: Lazy<Mutex<VecDeque<Pid>>> = Lazy::new(|| Mutex::new(VecDeque::new()));

struct DepthGuard;

impl Drop for DepthGuard {
    fn drop(&mut self) {
        ACTIVE_DEPTH.fetch_sub(1, Ordering::AcqRel);
    }
}

fn map_vfs_error(err: VfsError) -> Errno {
    match err {
        VfsError::NotFound => Errno::NotFound,
        VfsError::AlreadyExists => Errno::AlreadyExists,
        VfsError::IsDirectory
        | VfsError::NotDirectory
        | VfsError::NotEmpty
        | VfsError::InvalidPath => Errno::InvalidArgument,
    }
}

/// Returns the PID of the currently executing Ring 3 process, if any.
pub fn current_pid() -> Option<Pid> {
    let raw = CURRENT_PID.load(Ordering::Acquire);
    if raw == 0 { None } else { Some(Pid(raw)) }
}

/// Loads an ELF64 executable from the global root VFS (`path`) into a freshly
/// created isolated `CR3` address space, executes it synchronously in Ring 3
/// until `Exit`, restores the caller's `CR3` and syscall stack, and returns
/// the spawned child's [`Pid`].
pub fn spawn_from_vfs(path: &str) -> Result<Pid, Errno> {
    let elf_bytes = vfs::with_root_fs(|fs| {
        let meta = fs.stat(path).map_err(map_vfs_error)?;
        let mut buf = vec![0u8; meta.size];
        let read_len = fs.read(path, 0, &mut buf).map_err(map_vfs_error)?;
        buf.truncate(read_len);
        Ok::<_, Errno>(buf)
    })?;

    let depth = ACTIVE_DEPTH.fetch_add(1, Ordering::AcqRel);
    let _depth_guard = DepthGuard;
    if depth >= MAX_PROCESS_DEPTH {
        return Err(Errno::OutOfMemory);
    }

    // SAFETY: `init_kernel_memory` has completed; returns a fresh L4 frame with
    // kernel mappings cloned and `PML4[1]` cleared for this process alone.
    let l4_frame = unsafe { memory::create_user_address_space() }.map_err(|_| Errno::OutOfMemory)?;

    // SAFETY: `l4_frame` is exclusively owned by this process and not yet active.
    let loaded = unsafe {
        let mut proc_mapper = memory::mapper_for_l4(l4_frame);
        let mut alloc = GlobalFrameAllocator;
        elf::load_elf(&elf_bytes, &mut proc_mapper, &mut alloc)
    }
    .map_err(|_| Errno::ExecFormatError)?;
    drop(elf_bytes);

    let pid = Pid(NEXT_PID.fetch_add(1, Ordering::Relaxed));
    let initial_ctx = TrapFrame::new_user(loaded.entry, loaded.stack_top);
    interrupts::without_interrupts(|| {
        PROCESS_TABLE
            .lock()
            .insert(pid, Process::new(l4_frame, initial_ctx, ProcessState::Running));
    });

    let prev_pid = CURRENT_PID.swap(pid.0, Ordering::AcqRel);
    let prev_root = SCHED_ROOT_PID.swap(pid.0, Ordering::AcqRel);
    let (prev_cr3, _) = Cr3::read();
    let prev_syscall_rsp = syscall::current_kernel_syscall_rsp();

    syscall::set_kernel_syscall_rsp(syscall::stack_top_for_depth(depth));
    // SAFETY: `l4_frame` contains all kernel Ring 0 mappings cloned from
    // `KERNEL_L4_FRAME` plus this process's validated Ring 3 ELF and stack.
    unsafe {
        memory::switch_address_space(l4_frame);
    }

    // SAFETY: `loaded.entry` and `loaded.stack_top` were mapped and zeroed into
    // `l4_frame`, and `depth` has its own dedicated syscall stack and return slot.
    let exit_code = unsafe { usermode::enter_user_mode(loaded.entry, loaded.stack_top) };

    // SAFETY: `prev_cr3` was the valid active address space prior to spawning.
    unsafe {
        memory::switch_address_space(prev_cr3);
    }
    syscall::set_kernel_syscall_rsp(prev_syscall_rsp);
    SCHED_ROOT_PID.store(prev_root, Ordering::Release);
    CURRENT_PID.store(prev_pid, Ordering::Release);

    interrupts::without_interrupts(|| {
        if let Some(pcb) = PROCESS_TABLE.lock().get_mut(&pid) {
            pcb.fd_table.clear();
            pcb.state = ProcessState::Exited(exit_code);
        }
    });

    Ok(pid)
}

/// Loads an ELF64 executable from `ROOT_FS` into an isolated `CR3`, optionally
/// redirects its `FD_STDIN`/`FD_STDOUT` from the caller's FDs, and schedules it
/// concurrently on `RUN_QUEUE` for preemptive Ring 3 execution without blocking.
pub fn spawn_async_from_vfs(path: &str, stdin_fd: u64, stdout_fd: u64) -> Result<Pid, Errno> {
    let parent_pid = current_pid().ok_or(Errno::PermissionDenied)?;

    let (stdin_override, stdout_override) = interrupts::without_interrupts(|| {
        let table = PROCESS_TABLE.lock();
        let parent = table.get(&parent_pid).ok_or(Errno::NotFound)?;
        let stdin = if stdin_fd == FD_INHERIT {
            None
        } else {
            Some(
                parent
                    .fd_table
                    .get(&stdin_fd)
                    .cloned()
                    .ok_or(Errno::BadFileDescriptor)?,
            )
        };
        let stdout = if stdout_fd == FD_INHERIT {
            None
        } else {
            Some(
                parent
                    .fd_table
                    .get(&stdout_fd)
                    .cloned()
                    .ok_or(Errno::BadFileDescriptor)?,
            )
        };
        Ok::<_, Errno>((stdin, stdout))
    })?;

    let elf_bytes = vfs::with_root_fs(|fs| {
        let meta = fs.stat(path).map_err(map_vfs_error)?;
        let mut buf = vec![0u8; meta.size];
        let read_len = fs.read(path, 0, &mut buf).map_err(map_vfs_error)?;
        buf.truncate(read_len);
        Ok::<_, Errno>(buf)
    })?;

    // SAFETY: `init_kernel_memory` has completed; allocates an isolated L4 frame.
    let l4_frame = unsafe { memory::create_user_address_space() }.map_err(|_| Errno::OutOfMemory)?;

    // SAFETY: `l4_frame` is exclusively owned by this child and not yet active.
    let loaded = unsafe {
        let mut proc_mapper = memory::mapper_for_l4(l4_frame);
        let mut alloc = GlobalFrameAllocator;
        elf::load_elf(&elf_bytes, &mut proc_mapper, &mut alloc)
    }
    .map_err(|_| Errno::ExecFormatError)?;
    drop(elf_bytes);

    let pid = Pid(NEXT_PID.fetch_add(1, Ordering::Relaxed));
    let mut pcb = Process::new(
        l4_frame,
        TrapFrame::new_user(loaded.entry, loaded.stack_top),
        ProcessState::Ready,
    );
    if let Some(entry) = stdin_override {
        pcb.fd_table.insert(FD_STDIN, entry);
    }
    if let Some(entry) = stdout_override {
        pcb.fd_table.insert(FD_STDOUT, entry);
    }

    interrupts::without_interrupts(|| {
        PROCESS_TABLE.lock().insert(pid, pcb);
        RUN_QUEUE.lock().push_back(pid);
    });

    Ok(pid)
}

/// Allocates a new anonymous kernel pipe and installs `(read_fd, write_fd)` in
/// the currently active process's FD table.
pub fn create_pipe_for_current() -> Result<(u64, u64), Errno> {
    let pid = current_pid().ok_or(Errno::PermissionDenied)?;
    let (reader, writer) = pipe::create_pipe();
    interrupts::without_interrupts(|| {
        let mut table = PROCESS_TABLE.lock();
        let pcb = table.get_mut(&pid).ok_or(Errno::NotFound)?;
        let read_fd = pcb.alloc_fd()?;
        pcb.fd_table.insert(read_fd, FileDescriptor::PipeRead(reader));
        let write_fd = match pcb.alloc_fd() {
            Ok(fd) => fd,
            Err(err) => {
                pcb.fd_table.remove(&read_fd);
                return Err(err);
            }
        };
        pcb.fd_table
            .insert(write_fd, FileDescriptor::PipeWrite(writer));
        Ok((read_fd, write_fd))
    })
}

/// Called from PIT IRQ 0 when a Ring 3 process (`CS & 3 == 3`) is interrupted.
/// Performs preemptive round-robin context switching once the current quantum
/// reaches zero, returning the next process's physical `CR3` (or `0` if unchanged).
pub fn on_ring3_timer_tick(frame: &mut TrapFrame) -> u64 {
    let Some(cur_pid) = current_pid() else {
        return 0;
    };
    let Some(mut table) = PROCESS_TABLE.try_lock() else {
        return 0;
    };
    let Some(mut queue) = RUN_QUEUE.try_lock() else {
        return 0;
    };
    if queue.is_empty() {
        return 0;
    }

    let should_switch = match table.get_mut(&cur_pid) {
        Some(cur) => {
            cur.quantum = cur.quantum.saturating_sub(1);
            cur.quantum == 0
        }
        None => return 0,
    };
    if !should_switch {
        return 0;
    }

    let mut next_pid = None;
    while let Some(candidate) = queue.pop_front() {
        if table
            .get(&candidate)
            .is_some_and(|p| p.state == ProcessState::Ready)
        {
            next_pid = Some(candidate);
            break;
        }
    }
    let Some(next_pid) = next_pid else {
        return 0;
    };

    if let Some(cur) = table.get_mut(&cur_pid) {
        cur.saved_ctx = *frame;
        cur.state = ProcessState::Ready;
        cur.quantum = QUANTUM_TICKS;
        queue.push_back(cur_pid);
    }

    let next = table.get_mut(&next_pid).expect("validated ready process");
    next.state = ProcessState::Running;
    next.quantum = QUANTUM_TICKS;
    *frame = next.saved_ctx;
    let next_cr3 = next.l4_frame.start_address().as_u64();
    CURRENT_PID.store(next_pid.0, Ordering::Release);
    next_cr3
}

/// Resets the current process's remaining quantum to `0` so the next PIT tick
/// immediately preempts it if another `Ready` process is waiting.
pub fn request_yield_current() {
    let Some(cur_pid) = current_pid() else {
        return;
    };
    interrupts::without_interrupts(|| {
        if let Some(pcb) = PROCESS_TABLE.lock().get_mut(&cur_pid) {
            pcb.quantum = 0;
        }
    });
}

/// Returns `true` if at least one `Ready` process is waiting on `RUN_QUEUE`.
pub fn has_ready_processes() -> bool {
    interrupts::without_interrupts(|| !RUN_QUEUE.lock().is_empty())
}

/// Handles `SyscallNumber::Exit` for the active process: closes all its open
/// FDs (releasing pipes for EOF/BrokenPipe), marks it `Exited(exit_code)`, and
/// either resumes the next `Ready` process in `RUN_QUEUE` or returns to Ring 0
/// if the root process of the current nesting level is exiting.
pub fn exit_current(exit_code: u64) -> ! {
    let Some(cur_pid) = current_pid() else {
        // SAFETY: Fallback for Ring 3 test snippets launched without a PCB.
        unsafe { usermode::exit_from_user_mode(exit_code) }
    };

    let root_pid = SCHED_ROOT_PID.load(Ordering::Acquire);
    let next_to_run = interrupts::without_interrupts(|| {
        let mut table = PROCESS_TABLE.lock();
        if let Some(pcb) = table.get_mut(&cur_pid) {
            pcb.fd_table.clear();
            pcb.state = ProcessState::Exited(exit_code);
        }

        if cur_pid.0 == root_pid {
            RUN_QUEUE.lock().clear();
            return None;
        }

        let mut queue = RUN_QUEUE.lock();
        while let Some(candidate) = queue.pop_front() {
            if let Some(next) = table.get_mut(&candidate)
                && next.state == ProcessState::Ready
            {
                next.state = ProcessState::Running;
                next.quantum = QUANTUM_TICKS;
                let ctx = next.saved_ctx;
                let cr3 = next.l4_frame.start_address().as_u64();
                CURRENT_PID.store(candidate.0, Ordering::Release);
                return Some((ctx, cr3));
            }
        }
        None
    });

    if let Some((ctx, cr3_phys)) = next_to_run {
        // SAFETY: `ctx` resides on the active Ring 0 syscall stack (mapped in
        // all address spaces), and `cr3_phys` is the next process's valid L4.
        unsafe { usermode::resume_trap_frame(&raw const ctx, cr3_phys) }
    }

    // SAFETY: Root process is exiting (or no ready peers remain); returns to
    // the saved Ring 0 context from `usermode::enter_user_mode`.
    unsafe { usermode::exit_from_user_mode(exit_code) }
}

/// Reaps an exited process from `PROCESS_TABLE` and returns its exit code.
pub fn wait_pid(pid: Pid) -> Result<u64, Errno> {
    interrupts::without_interrupts(|| {
        let mut table = PROCESS_TABLE.lock();
        match table.get(&pid).map(|p| p.state) {
            Some(ProcessState::Exited(code)) => {
                table.remove(&pid);
                Ok(code)
            }
            Some(ProcessState::Running | ProcessState::Ready) => Err(Errno::WouldBlock),
            None => Err(Errno::NotFound),
        }
    })
}

/// Opens a file from the global root VFS in the current process's FD table.
pub fn open_file(path: &str, flags: u64) -> Result<u64, Errno> {
    let pid = current_pid().ok_or(Errno::PermissionDenied)?;
    let create = flags & O_CREATE != 0;
    let trunc = flags & O_TRUNC != 0;
    let mode = flags & 0b11;
    let (readable, writable) = match mode {
        O_RDONLY => (true, false),
        O_WRONLY => (false, true),
        O_RDWR => (true, true),
        _ => return Err(Errno::InvalidArgument),
    };

    vfs::with_root_fs(|fs| {
        match fs.stat(path) {
            Ok(meta) => {
                if meta.node_type == crate::vfs::NodeType::Directory {
                    return Err(Errno::InvalidArgument);
                }
                if trunc && writable {
                    fs.truncate(path).map_err(map_vfs_error)?;
                }
            }
            Err(VfsError::NotFound) if create => {
                fs.create_file(path).map_err(map_vfs_error)?;
            }
            Err(err) => return Err(map_vfs_error(err)),
        }
        Ok(())
    })?;

    interrupts::without_interrupts(|| {
        let mut table = PROCESS_TABLE.lock();
        let pcb = table.get_mut(&pid).ok_or(Errno::NotFound)?;
        let fd = pcb.alloc_fd()?;
        pcb.fd_table.insert(
            fd,
            FileDescriptor::VfsFile {
                path: path.to_string(),
                offset: 0,
                readable,
                writable,
            },
        );
        Ok(fd)
    })
}

/// Closes an open file descriptor in the current process's FD table.
pub fn close_fd(fd: u64) -> Result<(), Errno> {
    let pid = current_pid().ok_or(Errno::PermissionDenied)?;
    if fd <= FD_STDERR {
        return Err(Errno::PermissionDenied);
    }
    interrupts::without_interrupts(|| {
        let mut table = PROCESS_TABLE.lock();
        let pcb = table.get_mut(&pid).ok_or(Errno::NotFound)?;
        pcb.fd_table
            .remove(&fd)
            .map(|_| ())
            .ok_or(Errno::BadFileDescriptor)
    })
}

/// Reads from an open descriptor (`FD_STDIN` or VFS file) of the active process.
pub fn read_fd(fd: u64, dst: &mut [u8]) -> Result<usize, Errno> {
    let pid = current_pid().ok_or(Errno::PermissionDenied)?;
    let entry = interrupts::without_interrupts(|| {
        let table = PROCESS_TABLE.lock();
        let pcb = table.get(&pid).ok_or(Errno::NotFound)?;
        pcb.fd_table
            .get(&fd)
            .cloned()
            .ok_or(Errno::BadFileDescriptor)
    })?;

    match entry {
        FileDescriptor::Stdin => {
            keyboard::drain_scancodes_to_stdin();
            let mut count = 0usize;
            for slot in dst.iter_mut() {
                match keyboard::try_pop_stdin_byte() {
                    Some(byte) => {
                        *slot = byte;
                        count += 1;
                    }
                    None => break,
                }
            }
            if count == 0 && !dst.is_empty() {
                Err(Errno::WouldBlock)
            } else {
                Ok(count)
            }
        }
        FileDescriptor::Stdout | FileDescriptor::Stderr | FileDescriptor::PipeWrite(_) => {
            Err(Errno::PermissionDenied)
        }
        FileDescriptor::PipeRead(reader) => reader.read(dst),
        FileDescriptor::VfsFile {
            path,
            offset,
            readable,
            ..
        } => {
            if !readable {
                return Err(Errno::PermissionDenied);
            }
            let read_len =
                vfs::with_root_fs(|fs| fs.read(&path, offset, dst).map_err(map_vfs_error))?;
            interrupts::without_interrupts(|| {
                if let Some(pcb) = PROCESS_TABLE.lock().get_mut(&pid)
                    && let Some(FileDescriptor::VfsFile {
                        offset: stored_off, ..
                    }) = pcb.fd_table.get_mut(&fd)
                {
                    *stored_off = stored_off.saturating_add(read_len);
                }
            });
            Ok(read_len)
        }
    }
}

/// Writes to an open descriptor (`FD_STDOUT`/`FD_STDERR` or VFS file) of the active process.
pub fn write_fd(fd: u64, src: &[u8]) -> Result<usize, Errno> {
    let pid = current_pid().ok_or(Errno::PermissionDenied)?;
    let entry = interrupts::without_interrupts(|| {
        let table = PROCESS_TABLE.lock();
        let pcb = table.get(&pid).ok_or(Errno::NotFound)?;
        pcb.fd_table
            .get(&fd)
            .cloned()
            .ok_or(Errno::BadFileDescriptor)
    })?;

    match entry {
        FileDescriptor::Stdout | FileDescriptor::Stderr => {
            let serial = SerialConsole;
            let vga = VgaConsole;
            let _ = vga.write_bytes(src);
            serial.write_bytes(src).map_err(map_vfs_error)
        }
        FileDescriptor::Stdin | FileDescriptor::PipeRead(_) => Err(Errno::PermissionDenied),
        FileDescriptor::PipeWrite(writer) => writer.write(src),
        FileDescriptor::VfsFile {
            path,
            offset,
            writable,
            ..
        } => {
            if !writable {
                return Err(Errno::PermissionDenied);
            }
            let written =
                vfs::with_root_fs(|fs| fs.write(&path, offset, src).map_err(map_vfs_error))?;
            interrupts::without_interrupts(|| {
                if let Some(pcb) = PROCESS_TABLE.lock().get_mut(&pid)
                    && let Some(FileDescriptor::VfsFile {
                        offset: stored_off, ..
                    }) = pcb.fd_table.get_mut(&fd)
                {
                    *stored_off = stored_off.saturating_add(written);
                }
            });
            Ok(written)
        }
    }
}

/// Adjusts the current process's program break (`sys_brk`), mapping new zeroed
/// `USER_ACCESSIBLE | WRITABLE | NO_EXECUTE` pages on demand in its own `CR3`.
pub fn adjust_brk(new_brk: u64) -> Result<u64, Errno> {
    let pid = current_pid().ok_or(Errno::PermissionDenied)?;

    interrupts::without_interrupts(|| {
        let mut table = PROCESS_TABLE.lock();
        let pcb = table.get_mut(&pid).ok_or(Errno::NotFound)?;

        if new_brk == 0 {
            return Ok(pcb.brk_current);
        }
        if new_brk < pcb.brk_start || new_brk > USER_HEAP_MAX {
            return Err(Errno::OutOfMemory);
        }

        if new_brk > pcb.brk_mapped_end {
            // SAFETY: `pcb.l4_frame` is this process's private L4 table and we
            // hold `PROCESS_TABLE` under `without_interrupts`.
            let mut mapper = unsafe { memory::mapper_for_l4(pcb.l4_frame) };
            let mut alloc = GlobalFrameAllocator;

            while pcb.brk_mapped_end < new_brk {
                let page = Page::<Size4KiB>::containing_address(VirtAddr::new(pcb.brk_mapped_end));
                // SAFETY: `pcb.brk_mapped_end` lies strictly in the process's
                // private `USER_HEAP_START..USER_HEAP_MAX` region.
                let frame = unsafe {
                    memory::map_user_page_with_flags(&mut mapper, &mut alloc, page, true, false)
                }
                .map_err(|_| Errno::OutOfMemory)?;

                let frame_virt =
                    memory::phys_to_virt(frame.start_address()).ok_or(Errno::OutOfMemory)?;
                // SAFETY: Newly allocated exclusive 4 KiB frame zeroed before Ring 3 access.
                unsafe {
                    core::ptr::write_bytes(frame_virt.as_mut_ptr::<u8>(), 0, PAGE_SIZE as usize);
                }

                pcb.brk_mapped_end += PAGE_SIZE;
            }
        }

        pcb.brk_current = new_brk;
        Ok(pcb.brk_current)
    })
}

/// Lists entries of directory `path` in `ROOT_FS` as newline-separated UTF-8
/// names written into `dst`.
pub fn list_dir(path: &str, dst: &mut [u8]) -> Result<usize, Errno> {
    let entries = vfs::with_root_fs(|fs| fs.list_dir(path).map_err(map_vfs_error))?;
    let mut written = 0usize;
    for name in entries {
        let bytes = name.as_bytes();
        let needed = bytes.len() + 1;
        if written + needed > dst.len() {
            if written == 0 {
                return Err(Errno::InvalidArgument);
            }
            break;
        }
        dst[written..written + bytes.len()].copy_from_slice(bytes);
        dst[written + bytes.len()] = b'\n';
        written += needed;
    }
    Ok(written)
}

/// Creates a new directory at `path` in the global root VFS.
pub fn create_dir(path: &str) -> Result<(), Errno> {
    vfs::with_root_fs(|fs| fs.create_dir(path).map_err(map_vfs_error))
}

/// Removes a file or empty directory at `path` in the global root VFS.
pub fn unlink(path: &str) -> Result<(), Errno> {
    vfs::with_root_fs(|fs| fs.remove(path).map_err(map_vfs_error))
}
