# Changelog

Todos los hitos notables aprobados por `os-reviewer` se registran en este archivo.

## [Fase 6 — Cierre de Etapa 1] — Transición a Ring 3 y ABI de Syscalls — 2026-12-30

### Añadido
- **Crate Frontera `abi/` (`abi/Cargo.toml`, `abi/src/lib.rs`):**
  - Crate `#![no_std]` puro (0 dependencias, 0 `unsafe`) registrado en el Cargo Workspace raíz (`members = ["abi", "kernel"]`).
  - Contrato estable ABI v1: `ABI_VERSION`, `USER_SPACE_START`, `USER_SPACE_END`, `FD_STDOUT`, `FD_STDERR`, `SyscallNumber` (`Exit`, `Write`, `ClockTicks`, `GetAbiVersion`), `Errno`, `to_syscall_ret` y `decode_syscall_ret`.
- **Soporte Hardware Ring 3 (`kernel/src/gdt.rs`, `kernel/src/interrupts.rs`, `kernel/src/memory.rs`):**
  - GDT reordenada según requisito estricto del MSR `STAR` (`kernel_code` `0x08`, `kernel_data` `0x10`, `user_data` `0x1B`, `user_code` `0x23`, `tss` `0x28`), pila `PRIVILEGE_STACK` (20 KiB) en `TSS.privilege_stack_table[0]` (`RSP0`) y recarga de `SS`.
  - Manejador `#GP` (*General Protection Fault*, vector 13) en `IDT`.
  - `memory::map_user_page` (`USER_ACCESSIBLE` en los 4 niveles) y validador *read-only* `memory::is_user_readable`.
- **Subsistema de Syscalls y Modo Usuario (`kernel/src/syscall.rs`, `kernel/src/usermode.rs`):**
  - Configuración de `EFER.SCE`, `STAR`, `LSTAR`, `SFMASK` (`IF | DF`), pila dedicada `SYSCALL_STACK` (20 KiB) y trampolín `syscall_entry` (`naked_asm!`).
  - Validación defensiva `validate_user_buffer` y despacho de `GetAbiVersion`, `ClockTicks`, `Write` y `Exit`.
  - Transición controlada Ring 0 → Ring 3 vía `iretq` (`usermode::enter_user_mode`, limpiando todos los registros GPR) y retorno limpio al kernel vía `SyscallNumber::Exit`.
- **Pruebas de Integración en QEMU (`kernel/tests/usermode_syscalls.rs`):**
  - `test_validate_user_buffer_defensive` y `test_ring3_execution_and_syscalls` ejecutando código x86_64 real en **Ring 3** (`CPL == 3`), probando `GetAbiVersion`, `ClockTicks`, `Write` válido, rechazo `-BadAddress` ante puntero de kernel, rechazo `-BadFileDescriptor`, rechazo `-InvalidSyscall` y retorno limpio `Exit(42)`.

### Verificado
- `cargo build --workspace --offline`, `cargo clippy --offline -p abi` y `cargo clippy --offline --tests`: OK (0 warnings).
- `cargo bootimage --manifest-path kernel/Cargo.toml`: imagen arrancable actualizada.
- `cargo test --offline`: **10/10 suites aprobadas** en QEMU headless (incluyendo ejecución real en Ring 3 `[ring3:syscall ok]`).
- Arranque de producción en QEMU headless: 6 banners completos (incluyendo `Ring 3 & Syscall ABI v1`) + ATA PIO + eco PS/2 (`ring3`).
- **Hito alcanzado:** **Etapa 1 (Solo Kernel — Ring 0) 100 % completada**; proyecto listo para iniciar la **Etapa 2 (Userland / Ring 3)** sobre `abi/`.

## [Fase 5] — Drivers Base y Almacenamiento en Ring 0 — 2026-12-30

### Añadido
- **Capa de Almacenamiento (`kernel/src/storage/`):**
  - `SECTOR_SIZE` (`512`), `BlockError` y trait `BlockDevice` en `kernel/src/storage/mod.rs` (0 `unsafe`).
  - `RamDisk` 100 % seguro respaldado por `Vec<u8>` en `kernel/src/storage/ramdisk.rs`.
  - Driver real **ATA PIO LBA28** en `kernel/src/storage/ata_pio.rs` sobre puertos `0x1F0..=0x1F7` y `0x3F6` (`IDENTIFY`, `READ SECTORS`, `WRITE SECTORS` + `CACHE FLUSH`, *timeouts* acotados, transacciones en `without_interrupts` y protección `read_only = true` para el disco de arranque).
- **VFS Mínimo y Dispositivos de Caracteres (`kernel/src/vfs/`):**
  - `VfsError`, `NodeType`, `Metadata`, trait `FileSystem`, trait `CharDevice` y adaptadores `SerialConsole` / `VgaConsole` en `kernel/src/vfs/mod.rs` (0 `unsafe`).
  - Sistema de archivos jerárquico en memoria `RamFs` en `kernel/src/vfs/ramfs.rs` (0 `unsafe`) con validación estricta de rutas absolutas.
- **Integración y Pruebas (`kernel/src/main.rs`, `kernel/tests/storage_vfs.rs`):**
  - Sondeo no destructivo del Primary Master ATA en `kernel_main` (`read_only = true`).
  - 4 pruebas de integración en QEMU (`test_ata_pio_identify_and_read_mbr` verificando firma MBR `[0x55, 0xAA]`, `test_ramdisk_read_write_and_bounds`, `test_ramfs_crud_and_directories`, `test_char_device_serial_write`).

### Verificado
- `cargo build --offline` y `cargo clippy --tests --offline`: OK (0 warnings del crate, 0 nuevas dependencias).
- `cargo bootimage --manifest-path kernel/Cargo.toml`: imagen arrancable actualizada.
- `cargo test --offline`: 9/9 suites aprobadas en QEMU headless (`lib` 5/5, `main` 1/1, `basic_boot` 1/1, `hardware_interrupts` 2/2, `heap_allocation` 6/6, `multitasking` 3/3, `should_panic` 1/1, `stack_overflow` 1/1, `storage_vfs` 4/4).
- Arranque de producción en QEMU headless: detección real `ATA PIO 'QEMU HARDDISK' 1664 sectors [RO] + VFS RamFs` + flujo en vivo `Executor` + teclado PS/2 (`ata`).

## [Fase 4] — Multitarea Cooperativa y Planificación en Ring 0 — 2026-12-30

### Añadido
- **Subsistema de Tareas y Ejecutor (`kernel/src/task/`):**
  - `TaskId` (monotónico con `AtomicU64`), `Task` (`Pin<Box<dyn Future<Output = ()>>>`) y `yield_now()` en `kernel/src/task/mod.rs`.
  - `Executor` cooperativo 100 % seguro (0 `unsafe`) en `kernel/src/task/executor.rs` usando `alloc::task::Wake`, `crossbeam-queue` (`ArrayQueue`), `run_until_idle`, `run_until_empty`, `run() -> !` y suspensión atómica `enable_and_hlt()`.
- **Desacoplamiento *Lock-Free* de IRQ 1 (`kernel/src/keyboard.rs`):**
  - `on_interrupt()` únicamente lee `0x60` y encola en `SCANCODE_QUEUE` (`ArrayQueue<u8>`) despertando `AtomicWaker`.
  - Implementados `ScancodeStream` (`futures_util::stream::Stream<Item = u8>`) y tarea de diagnóstico Ring 0 `print_keypresses()`, ejecutada en `kernel/src/main.rs` sobre `Executor`.
- **Temporizador Asíncrono Multi-Tarea (`kernel/src/timer.rs`):**
  - `SleepTicks` y `timer::sleep_ticks(u64)` con `WAITERS` protegido bajo `without_interrupts`, *fast-path* atómico `NEXT_WAKE_TICK` y despertar sin asignaciones en heap ni spin-wait dentro de `on_tick()`.
- **Pruebas de Integración (`kernel/tests/multitasking.rs`):**
  - 3 pruebas nuevas en QEMU: `test_cooperative_tasks_interleave`, `test_async_timer_sleep_concurrent` (PIT real) y `test_scancode_stream_async`.

### Verificado
- `cargo build --offline` y `cargo clippy --tests --offline`: OK (0 warnings del crate).
- `cargo bootimage --manifest-path kernel/Cargo.toml`: imagen arrancable actualizada.
- `cargo test --offline`: 8/8 suites aprobadas en QEMU headless (`lib` 5/5, `main` 1/1, `basic_boot` 1/1, `hardware_interrupts` 2/2, `heap_allocation` 6/6, `multitasking` 3/3, `should_panic` 1/1, `stack_overflow` 1/1).
- Validación en vivo de la imagen de producción en QEMU con inyección de teclas PS/2 (`async`): flujo completo **IRQ 1 → `ArrayQueue` → `AtomicWaker` → `Executor` → `print_keypresses()` → COM1** verificado sin *deadlocks* ni *faults*.

## [Fase 3] — Gestión de Memoria (Paginación, Frame Allocator y Heap) — 2026-12-30

### Añadido
- **Soporte de `alloc` y Mapa Físico del Bootloader:**
  - `.cargo/config.toml` actualizado con `build-std = ["core", "compiler_builtins", "alloc"]`.
  - `kernel/Cargo.toml` actualizado con `bootloader = { version = "0.9", features = ["map_physical_memory"] }` y `linked_list_allocator = { version = "0.10", default-features = false }`.
  - Punto de entrada `#[unsafe(no_mangle)] pub extern "C" fn _start(boot_info: &'static BootInfo) -> !` -> `kernel_main` en `kernel/src/main.rs` (compatible con Edition 2024).
- **Paginación de 4 Niveles y Asignador Físico (`kernel/src/memory.rs`):**
  - `memory::init(physical_memory_offset) -> OffsetPageTable<'static>` a partir de `CR3`.
  - `BootInfoFrameAllocator` (`FrameAllocator<Size4KiB>`) sobre regiones `MemoryRegionType::Usable` del mapa E820.
- **Heap Dinámico del Kernel (`kernel/src/allocator.rs`, `kernel/src/allocator/fixed_size_block.rs`):**
  - Región virtual dedicada `[0x_4444_4444_0000, +100 KiB)` mapeada dinámicamente con `PRESENT | WRITABLE` y vaciado inmediato de TLB (`init_heap`).
  - `#[global_allocator]` propio (`Locked<FixedSizeBlockAllocator>`) con listas de bloques de 8..2048 B + *fallback* `linked_list_allocator::Heap`, protegiendo `alloc` y `dealloc` con `without_interrupts`.
- **Pruebas de Integración (`kernel/tests/heap_allocation.rs`):**
  - 6 pruebas nuevas en QEMU: `simple_allocation`, `large_vec`, `many_boxes`, `many_boxes_long_lived`, `fallback_large_allocation` y `page_translation_check`.

### Verificado
- `cargo build --offline` y `cargo clippy --tests --offline`: OK (0 warnings del crate).
- `cargo bootimage --manifest-path kernel/Cargo.toml`: imagen arrancable actualizada.
- `cargo test --offline`: 7/7 suites aprobadas en QEMU headless (`lib` 5/5, `main` 1/1, `basic_boot` 1/1, `hardware_interrupts` 2/2, `heap_allocation` 6/6, `should_panic` 1/1, `stack_overflow` 1/1).
- Arranque de imagen de producción + verificación de heap + inyección real de teclas PS/2 (`mem`) en QEMU headless: OK sin *page fault* ni *triple fault*.

## [Refactorización] — Separación Ring 0 / Ring 3 y Cargo Workspace Aislado (`kernel/`) — 2026-12-30

### Cambiado
- **Separación estricta de arquitectura en `docs/ARCHITECTURE.md`:**
  - Definidas dos etapas independientes: **Etapa 1 (Solo Kernel — Ring 0)** y **Etapa 2 (Sistema Operativo / Userland — Ring 3)**.
  - Documentado el contrato estricto de la futura **ABI de Syscalls** (`x86_64` `syscall`/`sysretq`) como única frontera entre Ring 0 y Ring 3, reservando el futuro crate `#![no_std]` `abi/`.
- **Migración a Cargo Workspace aislado (`SPEC.md`):**
  - `Cargo.toml` raíz convertido en workspace (`resolver = "3"`, `members = ["kernel"]`, `default-members = ["kernel"]`, `exclude = ["userland"]`).
  - Movidos `Cargo.toml`, `x86_64-rust_kernel.json`, `src/` y `tests/` dentro de `kernel/` sin duplicados en la raíz.
  - Actualizado `.cargo/config.toml` a `target = "kernel/x86_64-rust_kernel.json"`.

### Verificado
- `cargo build --offline` y `cargo clippy --tests --offline` desde la raíz: OK (0 warnings del crate).
- `cargo bootimage --manifest-path kernel/Cargo.toml`: imagen arrancable generada correctamente.
- `cargo test --offline` desde la raíz: 6/6 suites aprobadas en QEMU headless sin regresiones.
- Arranque de imagen de producción + inyección de teclas PS/2 en QEMU: OK.

## [Fase 2] — CPU, Interrupciones y Hardware Básico — 2026-12-30

### Añadido
- **GDT y TSS (`src/gdt.rs`):**
  - Configuración de `GlobalDescriptorTable` (segmento de código Ring 0 + TSS) y `TaskStateSegment` con pila de emergencia IST[0] de 20 KiB alineada a 16 bytes (sin referencias a `static mut`, compatible con Edition 2024).
  - Recarga de `CS` y carga de `TR` (`load_tss`).
- **IDT y Dual PIC 8259 (`src/interrupts.rs`):**
  - Manejadores de excepciones de CPU: *Breakpoint* (`#BP`), *Invalid Opcode* (`#UD`), *Double Fault* (`#DF` en pila IST[0]) y *Page Fault* (`#PF` con lectura de `CR2`).
  - Integración de `pic8259 = "0.10"` remapeando IRQs a vectores 32..47, máscara inicial habilitando solo Timer (IRQ 0) y Keyboard (IRQ 1), y control seguro de máscaras con `set_irq_mask`.
- **Drivers Iniciales de Hardware:**
  - Temporizador PIT 8253/8254 (`src/timer.rs`) programado a `100 Hz` con contador atómico *lock-free* `AtomicU64`.
  - Teclado PS/2 (`src/keyboard.rs`) con `pc-keyboard = "0.7"` (`ScancodeSet1`, `Us104Key`), lectura del puerto `0x60`, decodificación a caracteres/teclas y salida por VGA y puerto serie.
- **Inicialización y Pruebas en QEMU:**
  - Secuencia ordenada `rust_kernel::init()` en `src/lib.rs` invocada al arrancar el kernel (`src/main.rs`) y en pruebas.
  - Pruebas unitarias nuevas: `test_breakpoint_exception` y `test_keyboard_scancode_decode`.
  - Pruebas de integración nuevas: `tests/stack_overflow.rs` (verificación real de TSS/IST evitando *Triple Fault*) y `tests/hardware_interrupts.rs` (verificación de ticks del PIT y enmascaramiento/desenmascaramiento de IRQ 0).

### Verificado
- `cargo build`: OK (0 warnings del crate).
- `cargo clippy --tests`: OK (0 warnings, 0 errores).
- `cargo bootimage`: imagen arrancable actualizada correctamente.
- `cargo test`: 6/6 binarios aprobados en QEMU headless (`lib` 5/5, `main` 1/1, `basic_boot` 1/1, `hardware_interrupts` 2/2, `should_panic` 1/1, `stack_overflow` 1/1).
- Arranque de imagen de producción en QEMU headless con inyección real de teclas PS/2 (`sendkey o`, `sendkey k` vía monitor de QEMU): banner de arranque, inicialización completa y eco real `"ok"` por puerto serie vía IRQ 1.

## [Fase 1] — Entorno Bare-Metal y Arranque (Boot) — 2026-12-30

### Añadido
- **Toolchain y Target Bare-Metal:**
  - `rust-toolchain.toml` fijando Rust `nightly` (`rust-src`, `llvm-tools`, `clippy`).
  - `x86_64-rust_kernel.json` sin *red zone*, sin MMX/SSE/AVX, `softfloat`, `panic-strategy: "abort"` y enlazador `rust-lld`.
  - `.cargo/config.toml` con `build-std = ["core", "compiler_builtins"]`, `compiler-builtins-mem`, `json-target-spec = true` y `runner = "bootimage runner"`.
- **Arranque y Núcleo `#![no_std]` / `#![no_main]`:**
  - Integración de `bootloader 0.9` + `bootimage` y estructura librería/binario (`src/lib.rs`, `src/main.rs`) en Rust Edition 2024.
  - `hlt_loop()` y `#[panic_handler]` diferenciado para modo normal y modo test.
- **Drivers de Salida Temprana y Control de QEMU:**
  - Driver seguro para buffer de texto VGA `0xb8000` (`src/vga_buffer.rs`) con `Volatile`, `spin::Lazy<Mutex<Writer>>`, `without_interrupts`, `print!` y `println!`.
  - Driver seguro para puerto serie UART 16550 `COM1` (`0x3F8`) (`src/serial.rs`) con `without_interrupts`, `serial_print!` y `serial_println!`.
  - Abstracción de salida QEMU `isa-debug-exit` (`0xf4`) en `src/qemu.rs`.
- **Framework de Pruebas Automáticas en QEMU:**
  - `custom_test_frameworks` (`Testable`, `test_runner`, `test_panic_handler`).
  - Tests unitarios de VGA (`test_println_simple`, `test_println_many`, `test_println_output`) y de binario (`trivial_assertion`).
  - Tests de integración en QEMU (`tests/basic_boot.rs`, `tests/should_panic.rs`).
- **Documentación Institucional:**
  - Creación de `docs/ARCHITECTURE.md` y `docs/CHANGELOG.md`.

### Verificado
- `cargo build`: OK (0 warnings del crate).
- `cargo clippy --tests`: OK (0 warnings, 0 errores).
- `cargo bootimage`: imagen arrancable generada correctamente.
- `cargo test`: 4/4 binarios de prueba aprobados en QEMU headless (`lib` 3/3, `main` 1/1, `basic_boot` 1/1, `should_panic` 1/1).
- Arranque de imagen de producción en QEMU headless sin *triple fault* con banner verificado por puerto serie.
