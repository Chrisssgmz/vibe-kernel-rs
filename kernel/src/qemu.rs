use x86_64::instructions::port::Port;

const ISA_DEBUG_EXIT_IOBASE: u16 = 0xf4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum QemuExitCode {
    Success = 0x10,
    Failed = 0x11,
}

pub fn exit_qemu(exit_code: QemuExitCode) {
    // SAFETY: Port 0xf4 corresponds to QEMU's `isa-debug-exit` device
    // (`iobase=0xf4,iosize=0x04`) configured in bootimage test arguments.
    // Writing a `u32` exit code cleanly terminates the VM with status
    // `(exit_code << 1) | 1` without accessing or aliasing kernel memory.
    unsafe {
        let mut port = Port::new(ISA_DEBUG_EXIT_IOBASE);
        port.write(exit_code as u32);
    }
}
