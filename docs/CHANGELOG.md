# Changelog

Historial cronológico de hitos aprobados del proyecto `rust-kernel`.

---

## [Etapa 3 — Fase U5 (Final)] — Persistencia en Disco (`DiskFs`) e Imágenes Arrancables (`.img` / `.qcow2` / `.vdi`) — 2026-12-30

### Añadido
- **ATA PIO Primary Slave `[RW]` (`kernel/src/storage/ata_pio.rs`):** soporte de unidad esclava (`0xB0`/`0xF0`) mediante `probe_primary_slave(read_only: bool)`, preservando Primary Master estrictamente `[RO]`.
- **Sistema de archivos persistente `DiskFs` (`kernel/src/vfs/diskfs.rs`, 0 `unsafe`):** formato en disco `RUSTFS01` (superblock en sector 0, 64 archivos × `8 KiB`, `mount_or_format` con *auto-format* en discos nuevos y durabilidad inmediata vía `CMD_CACHE_FLUSH`).
- **Punto de montaje transparente `/disk` (`kernel/src/vfs/mod.rs`, `kernel/src/process.rs`, `kernel/src/main.rs`):** enrutamiento unificado `vfs::{stat, read, write, create_file, create_dir, truncate, remove, list_dir}` hacia `DISK_FS` (`/disk/...`) y `ROOT_FS` (`RamFs`), permitiendo usar `ls /disk`, `write /disk/...`, `cat /disk/...` y `rm /disk/...` desde `/bin/sh` sin alterar ABI v4.
- **Imágenes distribuibles y CI (`scripts/mkdist.sh`, `Makefile`, `.github/workflows/ci.yml`):**
  - `make disk` (`target/disk.img` 1 MiB persistente), `make dist` (`target/dist/vibe-kernel-rs.{img,qcow2,vdi}` para USB, QEMU/KVM y VirtualBox), `make run` y `make run-qcow2`.
  - Corregida en CI la caché de `bootimage` + `cargo-bootimage` (`v2-...`) y añadido paso `make dist`.
- **Pruebas (`kernel/tests/persistent_fs.rs`):** 15.ª suite en QEMU validando formateo, CRUD multisector, límites, persistencia tras remontaje simulado y arranque en vivo desde `vibe-kernel-rs.qcow2` con `/disk` montado (**15/15 suites en QEMU**, `-D warnings`).

---

## [Etapa 3 — Fase U4] — Planificación Preemptiva en Ring 3, Pipes (IPC), Pipelines y PowerOff (ABI v4) — 2026-12-30

### Añadido
- **ABI v4 (`abi/src/lib.rs`, 0 dependencias, 0 `unsafe`):** `ABI_VERSION = 4`, `FD_INHERIT = u64::MAX`, `SyscallNumber::{SpawnAsync = 15, Pipe = 16, PowerOff = 17}` y `Errno::BrokenPipe = 12`.
- **Planificador Preemptivo en Ring 3 (`kernel/src/{interrupts,usermode,process,syscall}.rs`):**
  - `#[repr(C)] TrapFrame` (15 GPRs + frame `iretq`), `resume_trap_frame` y trampolín `timer_irq_entry` en IRQ 0 con preempción *round-robin* (quantum 20 ms) **exclusiva de Ring 3 (`CS & 3 == 3`)** y EOI garantizado antes de conmutar `CR3`.
  - `RUN_QUEUE`, `spawn_async_from_vfs` con redirección de `FD_STDIN`/`FD_STDOUT`, `request_yield_current` y `exit_current` con liberación inmediata de FDs/pipes y conmutación directa al siguiente proceso `Ready`.
- **Pipes anónimos IPC y Apagado ACPI (`kernel/src/pipe.rs`, `kernel/src/qemu.rs`, `kernel/src/main.rs`):**
  - `kernel/src/pipe.rs` (0 `unsafe`): buffer circular de `4 KiB` con conteo `Clone`/`Drop` propagando `EOF` (`Ok(0)`) y `BrokenPipe`.
  - `qemu::power_off()` (puertos ACPI `0x604`/`0xB004` + fallback `cli; hlt`) invocado al salir de `/bin/sh` (`exit`) o vía comando `poweroff`.
- **Userland ABI v4 (`userland/libos/`, `userland/upper/`, `userland/sh/`):**
  - Wrappers `pipe`, `spawn_async`, `poweroff` y `waitpid` con espera automática sobre `WouldBlock`.
  - Nuevo filtro ELF64 `/bin/upper` (0 `unsafe`) y soporte de **pipelines `cmd1 | cmd2`** + `poweroff` en `/bin/sh` (0 `unsafe`).
- **Pruebas (`kernel/tests/preemptive_pipes.rs`):** 14.ª suite en QEMU validando `pipe` (`EOF`/`BrokenPipe`) y ejecución preemptiva concurrente real de `/bin/hello | /bin/upper` en 3 `CR3` independientes (**14/14 suites en QEMU**, `-D warnings`).

---

## [Etapa 2 — Fase U3] — Consola/TTY Interactivo y Shell `/bin/sh` en Ring 3 (ABI v3) — 2026-12-30

### Añadido
- **ABI v3 (`abi/src/lib.rs`, 0 dependencias, 0 `unsafe`):** `ABI_VERSION = 3`, bandera `O_TRUNC = 8` y syscalls `ListDir = 11`, `Mkdir = 12`, `Unlink = 13` y `Yield = 14`.
- **TTY, Teclado PS/2 y VFS en Ring 0 (`kernel/`):**
  - Heap del kernel ampliado a `512 KiB` (128 páginas); `keyboard::init_queues()`, `drain_scancodes_to_stdin()` y `has_stdin_bytes()` activos desde `memory::init_kernel_memory`.
  - Soporte TTY uniforme en `vga_buffer.rs` (`\x08` retroceso de cursor y `\x0c` limpieza de pantalla) y `SerialConsole` (`\x0c` → `\x1b[2J\x1b[H`); `FileSystem::truncate` en `RamFs` + soporte `O_TRUNC` en `process::open_file`.
  - Operaciones de proceso `list_dir`, `create_dir`, `unlink` y `handle_yield` con `enable_and_hlt()` + `disable()` (espera interactiva sin *busy-spin*).
- **Runtime `libos` y Shell `/bin/sh` (`userland/libos/`, `userland/sh/`):**
  - `syscall4` (`r10`), wrappers seguros `list_dir`, `mkdir`, `unlink`, `yield_cpu`, `read_byte_blocking` y editor de línea interactivo `read_line` (eco, `Backspace` `\x08 \x08`, `Enter`).
  - Binario ELF64 `/bin/sh` (0 `unsafe`) con prompt `rust-os> ` y comandos `help`, `ls`, `cat`, `write`, `mkdir`, `rm`, `echo`, `clear`, `uname`, `ticks`, `pid`, `run`/`/<path>` y `exit`, lanzado automáticamente al arrancar tras `/bin/init`.
- **Pruebas (`kernel/tests/shell_tty.rs`):** 13.ª suite en QEMU validando VGA `\x08`/`\x0c`, `truncate`/directorios ABI v3 y sesión real guionizada de `/bin/sh` en Ring 3 con edición por `Backspace` y ejecución de `/bin/hello` (**13/13 suites en QEMU** + arranque interactivo verificado).

---

## [Etapa 2 — Fase U2] — Procesos Aislados (`CR3` + PCB) y Syscalls Completas (ABI v2) — 2026-12-30

### Añadido
- **ABI v2 (`abi/src/lib.rs`, 0 dependencias, 0 `unsafe`):** `ABI_VERSION = 2`, `FD_STDIN`, banderas `O_RDONLY`/`O_WRONLY`/`O_RDWR`/`O_CREATE`, syscalls `Read`, `Open`, `Close`, `GetPid`, `Brk`, `Spawn`, `WaitPid` y errores `NotFound`, `AlreadyExists`, `OutOfMemory`, `TooManyOpenFiles`, `WouldBlock`, `ExecFormatError`.
- **Aislamiento real por `CR3` y Gestor de Procesos (`kernel/src/memory.rs`, `kernel/src/process.rs`, `kernel/src/allocator.rs`):**
  - `GlobalFrameAllocator`, `KERNEL_L4_FRAME`, `create_user_address_space` (clona L4 del kernel y limpia `PML4[1]` privado de 512 GiB), `mapper_for_l4`, `switch_address_space` e `is_user_writable` (validación en los 4 niveles).
  - Heap del kernel ampliado a `256 KiB` (64 páginas).
  - PCB (`Process` con `Pid`, `l4_frame`, `fd_table`, `brk_*`, `state`), `spawn_from_vfs`, `wait_pid`, operaciones de FDs sobre `ROOT_FS` (`vfs::with_root_fs`) y `FD_STDIN` (`keyboard::STDIN_QUEUE`), y `adjust_brk` con páginas W^X (`NO_EXECUTE`) puestas a cero bajo demanda.
- **Syscalls anidadas seguras (`kernel/src/syscall.rs`, `kernel/src/usermode.rs`):**
  - Pool `SYSCALL_STACKS` (`4 × 16 KiB`) y pila `KERNEL_RETURN_STACK[4]` para `sys_spawn` anidado sin corrupción de pilas.
  - `validate_user_buffer_mut` (bloquea `sys_read` sobre `.text`/`.rodata`), preservación de registros `rdi/rsi/rdx/r8/r9/r10` en `syscall_entry` (ABI System V) y `cli` antes de `sysretq`.
- **Userland ABI v2 (`userland/libos/`, `userland/hello/`, `userland/init/`):**
  - Wrappers seguros `read`, `open`, `close`, `getpid`, `brk`, `spawn`, `waitpid` y `BrkBuffer` seguro en `libos`.
  - Segundo binario ELF64 `/bin/hello` (0 `unsafe`) y `/bin/init` ampliado (0 `unsafe`) verificando VFS, `FD_STDIN`, `brk`, `spawn`/`waitpid` y aislamiento real `CR3` en `0x80_0040_0000`.
- **Pruebas (`kernel/tests/process_isolation.rs`):** nueva suite dedicada validando aislamiento `CR3`, VFS, `FD_STDIN`, `spawn`/`waitpid` y rechazo `Errno::BadAddress` al intentar escribir sobre páginas RO (**12/12 suites en QEMU** + arranque de producción verificado).

---

## [Etapa 2 — Fase U1] — `userland/libos`, Binario ELF `/bin/init` y Cargador ELF64 — 2026-12-30

### Añadido
- **Workspace independiente `userland/` (Ring 3, 0 dependencias externas):**
  - Target `userland/x86_64-userland.json`, `userland/.cargo/config.toml` (`build-std`) y `userland/linker.ld` con 3 segmentos `PT_LOAD` W^X alineados a 4 KiB (`R E`, `R`, `RW`) en `0x0000_0080_0000_0000`.
  - `userland/libos/`: wrappers seguros sobre `abi/` (`exit`, `write`, `clock_ticks`, `abi_version`), `Stdout`/`Stderr`, macros `print!`/`println!`/`eprint!`/`eprintln!`, macro `entry!` y `#[panic_handler]` de usuario.
  - `userland/init/`: primer programa real de usuario en Rust 100 % seguro (0 `unsafe`) compilado a ELF64.
- **Cargador ELF64 en el Kernel (`kernel/src/elf.rs`, `kernel/src/memory.rs`, `kernel/build.rs`):**
  - `memory::phys_to_virt` y `map_user_page_with_flags` con permisos W^X (`NO_EXECUTE` cuando `EFER.NXE` está activo).
  - Parser y cargador ELF64 estático (`validate_elf_header`, `load_elf`) con validación en 2 pasadas, carga vía alias físico (manteniendo `.text`/`.rodata` RO en Ring 3), puesta a cero de marcos y pila de 16 KiB con página de guarda.
  - Empaquetado de `/bin/init` en `RamFs` y ejecución real en Ring 3 durante el arranque en `kernel/src/main.rs`.
  - Suite `kernel/tests/userland_elf.rs`: rechazo de ELFs corruptos/maliciosos y ejecución real de `/bin/init` en Ring 3 (**11/11 suites en QEMU**).

---

## [Auditoría Post-Etapa 1] — Optimización y Limpieza Integral — 2026-12-30

### Optimizado y Cambiado
- **Asignador de marcos O(1) (`kernel/src/memory.rs`):** `BootInfoFrameAllocator` reemplazó el recorrido lineal `nth(next)` por un cursor `(region_idx, next_addr)` O(1); `is_user_readable` usa `VirtAddr::try_new` para rechazar direcciones no canónicas sin `panic!`.
- **Bootstrap centralizado (`kernel/src/memory.rs`, `kernel/src/main.rs`, `kernel/tests/`):** introducido `memory::init_kernel_memory(boot_info)` eliminando la duplicación de inicialización de paginación/heap en `main.rs` y 4 tests de integración.
- **Higiene y rendimiento:** invariantes de `ListNode` en `FixedSizeBlockAllocator` promovidas a `const` assertions en compilación; deduplicación de `Waker` en `timer::SleepTicks::poll`; escritura UTF-8 parcial por tramos (`utf8_chunks`) en `SerialConsole`/`VgaConsole`; macro `kprintln!` para salida dual VGA+UART; `abi::decode_syscall_ret` marcada `const fn`; eliminado código muerto (`gdt::privilege_stack_top`).
- **Documentación:** eliminado `docs/DEVLOG.md` (redundante y con enlaces a `.agents/` ignorado en Git); reescritos `README.md`, `docs/ARCHITECTURE.md` y `docs/CHANGELOG.md` sin duplicidades.

---

## [Fase 6 — Cierre de Etapa 1] — Transición a Ring 3 y ABI de Syscalls — 2026-12-30

### Añadido
- Crate compartido `abi/` (`#![no_std]`, 0 dependencias, 0 `unsafe`): `ABI_VERSION = 1`, `SyscallNumber` (`Exit`, `Write`, `ClockTicks`, `GetAbiVersion`), `Errno` y límites de espacio de usuario.
- GDT reordenada para MSR `STAR` (`0x08`/`0x10`/`0x1B`/`0x23`/`0x28`), pila `RSP0` (20 KiB) en TSS, manejador `#GP` (vector 13) en IDT, `memory::map_user_page` y validador *read-only* `memory::is_user_readable`.
- Subsistema `kernel/src/syscall.rs` (`EFER.SCE`, `STAR`, `LSTAR`, `SFMASK`, pila dedicada `SYSCALL_STACK`, trampolín `naked_asm!`, validación defensiva) y `kernel/src/usermode.rs` (`iretq` hacia Ring 3 limpiando registros GPR y retorno por `Exit`).
- Suite `kernel/tests/usermode_syscalls.rs`: validación defensiva de punteros y ejecución real de código en **Ring 3 (`CPL == 3`)** con `syscall`/`sysretq` y `Exit(42)` (**10/10 suites en QEMU**).

---

## [Fase 5] — Drivers Base y Almacenamiento en Ring 0 — 2026-12-30

### Añadido
- `kernel/src/storage/`: `BlockDevice`, `RamDisk` (0 `unsafe`) y driver real **ATA PIO LBA28** (`0x1F0..=0x1F7`, `0x3F6`) con `IDENTIFY`, `READ`/`WRITE`, `CACHE FLUSH`, *timeouts* acotados y protección `read_only` para el disco de arranque.
- `kernel/src/vfs/`: `FileSystem`, `RamFs` jerárquico (0 `unsafe`) y `CharDevice` (`SerialConsole`, `VgaConsole`).
- Suite `kernel/tests/storage_vfs.rs`: verificación real de `IDENTIFY` + firma MBR `[0x55, 0xAA]` en `LBA 0`, `RamDisk`, `RamFs` y `CharDevice` (**9/9 suites en QEMU**).

---

## [Fase 4] — Multitarea Cooperativa y Planificación en Ring 0 — 2026-12-30

### Añadido
- `kernel/src/task/` (0 `unsafe`): `TaskId`, `Task`, `yield_now()` y `Executor` (`alloc::task::Wake`, `crossbeam-queue::ArrayQueue`, suspensión atómica `enable_and_hlt`).
- Desacoplamiento *lock-free* de IRQ 1 en `kernel/src/keyboard.rs` (`ArrayQueue<u8>`, `AtomicWaker`, `ScancodeStream`, `print_keypresses`) y temporizador asíncrono multi-tarea `timer::sleep_ticks(u64)`.
- Suite `kernel/tests/multitasking.rs`: intercalado cooperativo, `sleep_ticks` concurrente sobre PIT real y `ScancodeStream` (**8/8 suites en QEMU**).

---

## [Fase 3] — Gestión de Memoria (Paginación, Frame Allocator y Heap) — 2026-12-30

### Añadido
- Activación de `"alloc"` en `build-std`, feature `map_physical_memory` en `bootloader 0.9` y entrada `_start(boot_info: &'static BootInfo)` compatible con Edition 2024.
- `kernel/src/memory.rs` (`OffsetPageTable` L4 y `BootInfoFrameAllocator`) y `kernel/src/allocator/` (heap virtual de `100 KiB` en `0x_4444_4444_0000`, `FixedSizeBlockAllocator` + *fallback* `linked_list_allocator::Heap` bajo `without_interrupts`).
- Suite `kernel/tests/heap_allocation.rs` (6 pruebas: `Box`, `Vec`, reutilización, *fallback* > 2048 B y traducción de direcciones; **7/7 suites en QEMU**).

---

## [Workspace] — Separación Ring 0 / Ring 3 y Aislamiento en `kernel/` — 2026-12-30

### Cambiado
- Migración del kernel a un Cargo Workspace raíz (`members = ["kernel"]`, `default-members = ["kernel"]`, `exclude = ["userland"]`) aislando configuración bare-metal del futuro espacio de usuario.

---

## [Fase 2] — CPU, Interrupciones y Hardware Básico — 2026-12-30

### Añadido
- GDT y TSS con pila de emergencia `IST[0]` (20 KiB, alineada a 16 B, compatible con Edition 2024).
- IDT (`#BP`, `#UD`, `#DF` sobre IST[0], `#PF` con `CR2`), Dual PIC 8259 remapeado a vectores 32..47 (`set_irq_mask`), PIT `100 Hz` (`AtomicU64`) y teclado PS/2 (`pc-keyboard`).
- Suites `stack_overflow.rs` (captura real de `#DF` sin *Triple Fault*) y `hardware_interrupts.rs` (**6/6 suites en QEMU**).

---

## [Fase 1] — Entorno Bare-Metal y Arranque (Boot) — 2026-12-30

### Añadido
- Rust `nightly` (`edition = "2024"`), target JSON `x86_64` sin *red zone* ni SIMD/FP (`softfloat`, `rust-lld`), `build-std` (`core`, `compiler_builtins`), `bootloader 0.9` + `bootimage`.
- Drivers iniciales VGA texto (`0xb8000`), UART 16550 COM1 (`0x3F8`) e `isa-debug-exit` (`0xf4`), `#[panic_handler]` y `custom_test_frameworks` (**4/4 suites iniciales en QEMU**).
