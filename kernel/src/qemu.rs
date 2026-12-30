use x86_64::instructions::port::Port;

const ISA_DEBUG_EXIT_IOBASE: u16 = 0xf4;
const QEMU_ACPI_PM1A_CNT: u16 = 0x604;
const BOCHS_ACPI_SHUTDOWN: u16 = 0xB004;
const ACPI_POWEROFF_VALUE: u16 = 0x2000;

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

/// Powers off QEMU cleanly via the PIIX4/Bochs ACPI shutdown I/O ports, falling
/// back to a permanent `cli; hlt` loop on bare-metal hardware.
pub fn power_off() -> ! {
    x86_64::instructions::interrupts::disable();
    // SAFETY: Writing `0x2000` (SLP_TYPa | SLP_EN) to QEMU's ACPI PM1a_CNT port
    // `0x604` (and legacy Bochs port `0xB004`) requests an immediate VM poweroff
    // with no memory side effects; on physical hardware it falls through safely.
    unsafe {
        Port::<u16>::new(QEMU_ACPI_PM1A_CNT).write(ACPI_POWEROFF_VALUE);
        Port::<u16>::new(BOCHS_ACPI_SHUTDOWN).write(ACPI_POWEROFF_VALUE);
    }
    crate::kprintln!("System halted.");
    crate::hlt_loop();
}
