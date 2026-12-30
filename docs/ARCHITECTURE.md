# Arquitectura del Proyecto (`rust-kernel`)

> **Modelo arquitectónico:** Separación estricta en dos etapas independientes — **Etapa 1: Kernel Bare-Metal (Ring 0)** y **Etapa 2: Sistema Operativo / Userland (Ring 3)**.
> Documento de referencia vivo para `os-architect` y `os-reviewer`.

---

## 1. Principios Rectores y Separación de Etapas

El proyecto separa de forma estricta el **núcleo privilegiado (Ring 0)** del **espacio de usuario / sistema operativo (Ring 3)** mediante dos etapas independientes:

1. **Etapa 1 — Solo Kernel (Alcance Activo):**
   - Construcción exclusiva de un kernel bare-metal `x86_64` en Rust (`#![no_std]`, `#![no_main]`), completamente desacoplado de cualquier shell, consola interactiva de usuario, librería estándar o aplicación.
   - El kernel no asume nada sobre cómo será el futuro shell, gestor de ventanas, sistema de paquetes o utilidades de userland.
2. **Etapa 2 — Sistema Operativo / Userland (Fase Futura):**
   - Se desarrollará de forma independiente (en una carpeta `userland/` excluida del build del kernel o en un repositorio externo) una vez que el kernel exponga paginación, aislamiento de procesos y la ABI de *syscalls*.
   - El código de *userland* **jamás** accede a puertos I/O, MMIO, registros privilegiados (`CR3`, `MSR`, `GDTR`, `IDTR`) ni direcciones físicas.

---

## 2. Estructura de Carpetas Propuesta (Cargo Workspace Aislado)

Para evitar que las banderas bare-metal del kernel (`disable-redzone`, `-sse`, `bootimage runner`) contaminen futuros binarios de Ring 3, el kernel vive aislado en `kernel/` dentro de un Cargo Workspace, reservando `abi/` para el contrato compartido `#![no_std]` y manteniendo `userland/` fuera del workspace del kernel (o en repositorio externo):

```text
rust-kernel/
├── Cargo.toml                  # Cargo Workspace raíz (`members = ["abi", "kernel"]`, `default-members = ["kernel"]`, `exclude = ["userland"]`)
├── rust-toolchain.toml         # Toolchain Rust nightly y componentes (`rust-src`, `llvm-tools`, `clippy`)
├── .cargo/
│   └── config.toml             # `build-std`, `json-target-spec = true`, `target = "kernel/x86_64-rust_kernel.json"`, `bootimage runner`
├── SPEC.md                     # Especificación Técnica activa para `os-builder`
├── README.md                   # Visión general, roadmap y bitácora del proceso
├── docs/
│   ├── ARCHITECTURE.md         # Este documento (estado vivo y fronteras arquitectónicas)
│   └── CHANGELOG.md            # Historial de hitos aprobados por `os-reviewer`
├── .agents/
│   └── skills/                 # Pipeline de desarrollo (`os-architect`, `os-builder`, `os-reviewer`)
├── abi/                        # [FRONTERA COMPARTIDA — 0 deps, 0 unsafe] Crate `#![no_std]` puro: ABI_VERSION, SyscallNumber, Errno, límites de espacio de usuario
│   ├── Cargo.toml
│   └── src/lib.rs
├── kernel/                     # [ETAPA 1 — RING 0] Crate aislado del kernel bare-metal
│   ├── Cargo.toml              # Manifiesto de `rust_kernel` + `[package.metadata.bootimage]`
│   ├── x86_64-rust_kernel.json # Target personalizado bare-metal x86_64 (sin red zone ni SIMD/FP)
│   ├── src/
│   │   ├── lib.rs              # Raíz de librería (`extern crate alloc`), `init()`, framework de tests, `hlt_loop`
│   │   ├── main.rs             # Punto de entrada `_start(boot_info)` -> `kernel_main` y `#[panic_handler]`
│   │   ├── memory.rs           # Paginación L4 (`OffsetPageTable`), `BootInfoFrameAllocator`, `map_user_page` e `is_user_readable`
│   │   ├── allocator.rs        # Heap virtual del kernel (`100 KiB`), `Locked<A>`, `#[global_allocator]` e `init_heap`
│   │   ├── allocator/
│   │   │   └── fixed_size_block.rs # Asignador de bloques fijos (8..2048 B) + fallback `linked_list_allocator::Heap`
│   │   ├── task/
│   │   │   ├── mod.rs          # `TaskId`, `Task` y primitiva cooperativa `yield_now()`
│   │   │   └── executor.rs     # `Executor` basado en `alloc::task::Wake`, `ArrayQueue` y `enable_and_hlt()`
│   │   ├── storage/
│   │   │   ├── mod.rs          # `SECTOR_SIZE` (`512`), `BlockError` y trait `BlockDevice`
│   │   │   ├── ata_pio.rs      # Driver ATA PIO LBA28 (`0x1F0..=0x1F7`, `0x3F6`) con modo `[RO]` protector
│   │   │   └── ramdisk.rs      # `RamDisk` 100 % seguro en memoria implementando `BlockDevice`
│   │   ├── vfs/
│   │   │   ├── mod.rs          # `VfsError`, `Metadata`, `FileSystem`, `CharDevice` (`SerialConsole`/`VgaConsole`)
│   │   │   └── ramfs.rs        # `RamFs` jerárquico en memoria 100 % seguro implementando `FileSystem`
│   │   ├── syscall.rs          # MSRs `EFER`/`STAR`/`LSTAR`/`SFMASK`, `syscall_entry`, validación defensiva y despacho ABI v1
│   │   ├── usermode.rs         # Transición Ring 0 -> Ring 3 (`iretq`) y retorno controlado vía `SyscallNumber::Exit`
│   │   ├── vga_buffer.rs       # Driver temprano VGA texto (`0xb8000`)
│   │   ├── serial.rs           # Driver temprano UART 16550 (`0x3F8`)
│   │   ├── qemu.rs             # Control de salida QEMU (`isa-debug-exit`, `0xf4`)
│   │   ├── gdt.rs              # GDT (orden `STAR`: `0x08`/`0x10`/`0x1B`/`0x23`/`0x28`) y TSS (`IST[0]` + `RSP0`, 20 KiB c/u)
│   │   ├── interrupts.rs       # IDT (excepciones CPU incl. `#GP` + IRQs) y Dual PIC 8259
│   │   ├── timer.rs            # Driver PIT 8253/8254 (`100 Hz`), contador atómico y `sleep_ticks(u64)` asíncrono
│   │   └── keyboard.rs         # Driver PS/2 (`0x60`) desacoplado vía `ArrayQueue` + `AtomicWaker` + `ScancodeStream`
│   └── tests/                  # Pruebas de integración ejecutadas en QEMU headless (10 suites totales)
└── userland/                   # [ETAPA 2 — RING 3 / O REPO EXTERNO] Excluido del workspace del kernel; importa únicamente `abi/`
```

> **Estado de migración:** ✅ Completada y aprobada por `os-reviewer`. Todo el código del kernel Ring 0 vive aislado dentro de `kernel/` bajo el Cargo Workspace raíz.

---

## 3. Contrato Estricto de Frontera: ABI de Syscalls (Ring 0 ↔ Ring 3)

La **única frontera permitida** entre el kernel (Etapa 1) y el futuro sistema operativo / userland (Etapa 2) será una **ABI estable de llamadas al sistema (*syscalls*)**.

### 3.1 Reglas Inquebrantables del Contrato
1. **Frontera única:** Ningún programa de Ring 3 puede invocar funciones internas del kernel, compartir estructuras Rust sin `#[repr(C)]` ni leer/escribir hardware directamente.
2. **Desacoplamiento semántico:** El kernel ofrece únicamente primitivas de bajo nivel (gestión de memoria virtual, tareas/procesos, IPC/streams, tiempo, I/O básico). El kernel desconoce conceptos de interfaz de usuario o shell.
3. **Validación defensiva en Ring 0:** Todo puntero, longitud o descriptor recibido desde Ring 3 en una syscall debe ser validado por el kernel (rango en espacio de usuario, alineación y permisos de página) antes de desreferenciarse.
4. **Tipo de datos estable (`abi/`):** Cuando se implemente la Fase de Syscalls, el crate `#![no_std]` `abi/` contendrá únicamente constantes de números de syscall, enums `#[repr(i64)]` de códigos de error (`Errno`) y estructuras `#[repr(C)]`, siendo la única dependencia compartible con `userland/` (local o externo).

### 3.2 Convención de Llamada Reservada (`x86_64`)
Se reserva desde ahora la convención estándar System V AMD64 para la instrucción `syscall` / `sysretq`:

| Registro | Rol en la ABI de Syscalls |
| :--- | :--- |
| `RAX` | Número de syscall (entrada) / Valor de retorno o `-Errno` (salida) |
| `RDI`, `RSI`, `RDX`, `R10`, `R8`, `R9` | Hasta 6 argumentos escalares/punteros de usuario |
| `RCX`, `R11` | Reservados por hardware (`RIP` y `RFLAGS` de retorno en `syscall`/`sysretq`) |

### 3.3 Categorías de Syscalls Previstas (Definición Detallada en Fases Posteriores)
- **Ciclo de vida de procesos/hilos:** `exit`, `yield`, `spawn`, `wait`.
- **Memoria virtual de usuario:** `mmap`, `munmap`, `mprotect`.
- **E/S e IPC:** `read`, `write`, `open`, `close`, canales/mensajes.
- **Tiempo y diagnóstico:** `clock_ticks`, `sleep`.

---

## 4. Hojas de Ruta Separadas

### Etapa 1 — Kernel Bare-Metal (Ring 0) *(Alcance Actual)*
| Fase | Nombre | Alcance | Estado |
| :--- | :--- | :--- | :--- |
| **Fase 1** | Entorno Bare-Metal, Workspace Aislado y Arranque | Aislamiento en `kernel/`, Rust `nightly`, `build-std`, target JSON `x86_64`, `bootloader 0.9` + `bootimage`, salida temprana VGA (`0xb8000`) y UART (`0x3F8`), `#[panic_handler]` y tests automáticos en QEMU. | ✅ Completada |
| **Fase 2** | CPU, Interrupciones y Hardware Básico | GDT, TSS (IST 20 KiB), IDT (*Breakpoint*, *Invalid Opcode*, *Double Fault*, *Page Fault*), Dual PIC 8259 con enmascaramiento, PIT (`100 Hz`) y teclado PS/2. | ✅ Completada |
| **Fase 3** | Gestión de Memoria | Mapa de memoria (`BootInfo`), paginación de 4 niveles (`OffsetPageTable`), *frame allocator* (`BootInfoFrameAllocator`) y *heap allocator* (`FixedSizeBlockAllocator`, `100 KiB`, `alloc`). | ✅ Completada |
| **Fase 4** | Multitarea y Planificación | Tareas asíncronas de kernel (`Task`, `Executor` con `Wake` + `enable_and_hlt`), `yield_now()`, `timer::sleep_ticks(u64)` multi-tarea y desacoplamiento *lock-free* de IRQ 1 (`ScancodeStream`). | ✅ Completada |
| **Fase 5** | Drivers Base y Almacenamiento | Abstracciones `BlockDevice` / `CharDevice` / `FileSystem`, driver real ATA PIO LBA28 (`0x1F0`/`0x3F6`, modo `[RO]`), `RamDisk` y VFS mínimo `RamFs` (0 nuevas dependencias). | ✅ Completada |
| **Fase 6** | Transición a Ring 3 y ABI de Syscalls | Crate compartido `abi/` (v1), GDT/TSS Ring 3 (`0x1B`/`0x23`, `RSP0`), paginación `USER_ACCESSIBLE`, MSRs `EFER`/`STAR`/`LSTAR`/`SFMASK` (`syscall`/`sysretq`), validación defensiva en 4 niveles y ejecución real Ring 3 en QEMU. | ✅ Completada (**Etapa 1 cerrada**) |

### Etapa 2 — Sistema Operativo / Userland (Ring 3) *(Fase Futura — Fuera de Alcance Actual)*
- **U1 — Runtime y `libos`:** Envoltorio seguro sobre el crate `abi/` (syscalls), *allocator* de espacio de usuario y punto de entrada `_start` de procesos Ring 3.
- **U2 — Servicios base:** Gestor de consola/TTY, servicios de sistema de archivos o drivers en espacio de usuario (si se opta por modelo microkernel/híbrido).
- **U3 — Shell y utilidades:** Intérprete de comandos y herramientas de usuario ejecutándose estrictamente en Ring 3 sobre la ABI de syscalls.

---

## 5. Estado Técnico Actual del Kernel (Snapshot Verificado)

### 5.1 Toolchain, Target y Dependencias
| Componente | Configuración activa |
| :--- | :--- |
| **Toolchain Rust** | `nightly` (`rustc 1.103.0-nightly`), `rust-src`, `llvm-tools`, `clippy` |
| **Edition** | `2024` (`#[unsafe(no_mangle)]` obligatorio; prohibidas referencias a `static mut`) |
| **Features nightly** | `#![feature(abi_x86_interrupt)]`, `#![feature(custom_test_frameworks)]` |
| **Target bare-metal** | `kernel/x86_64-rust_kernel.json` (`target-pointer-width: 64`, `rustc-abi: "softfloat"`, `disable-redzone: true`, `-mmx,-sse,-sse2,-sse3,-ssse3,-sse4.1,-sse4.2,-avx,-avx2,+soft-float`, `panic-strategy: "abort"`, `rust-lld`) |
| **Cargo unstable** | `build-std = ["core", "compiler_builtins", "alloc"]`, `build-std-features = ["compiler-builtins-mem"]`, `json-target-spec = true` |
| **Bootloader / Emulador** | `bootloader = "0.9"` (`0.9.35`, feature `map_physical_memory`), `bootimage 0.10.5`, `qemu-system-x86_64 11.1.4` |
| **Crates `#![no_std]`** | `abi` (local, 0 deps, 0 `unsafe`), `bootloader 0.9` (`map_physical_memory`), `crossbeam-queue 0.3` (`alloc`), `futures-util 0.3` (`alloc`), `linked_list_allocator 0.10` (`default-features = false`), `spin 0.9`, `uart_16550 0.2`, `volatile 0.2.6`, `x86_64 0.14` (`default-features = false`, `features = ["instructions", "abi_x86_interrupt"]`), `pic8259 0.10`, `pc-keyboard 0.7` |

> **Restricciones activas:** `extern crate alloc` está habilitado tras `allocator::init_heap`. Siguen prohibidos `std`, punto flotante y SIMD. Mantener `default-features = false` en `x86_64 0.14` (incompatibilidad de `core::iter::Step` en `rustc 1.103.0-nightly`) y usar `#[unsafe(no_mangle)] pub extern "C" fn _start(boot_info: &'static BootInfo) -> !` en lugar de `bootloader::entry_point!` (incompatible con `edition = "2024"`).

### 5.2 Mapa de Memoria, Pilas y Puertos de Hardware
| Recurso | Dirección / Puerto | Uso | Propietario |
| :--- | :--- | :--- | :--- |
| MMIO VGA texto | `0xb8000` (`4000` B) | Pantalla 80×25 (`Volatile<ScreenChar>`) | `vga_buffer.rs` |
| Mapa físico completo | `boot_info.physical_memory_offset` | Acceso a tablas de páginas vía `OffsetPageTable` | `memory.rs` |
| Heap virtual del kernel | `0x_4444_4444_0000` (`100 KiB`, 25 páginas 4 KiB) | Memoria dinámica Ring 0 (`PRESENT \| WRITABLE`) | `allocator.rs` |
| Espacio virtual Ring 3 | `0x0000_0080_0000_0000` (PML4 índice 1, `USER_SPACE_START..USER_SPACE_END`) | Páginas mapeadas con `USER_ACCESSIBLE` en los 4 niveles | `memory.rs` / `usermode.rs` |
| Pilas Ring 0 (`.bss`) | `3 × 20 KiB` (align 16) | `DOUBLE_FAULT_STACK` (`IST[0]`), `PRIVILEGE_STACK` (`RSP0`), `SYSCALL_STACK` | `gdt.rs` / `syscall.rs` |
| PIC 8259 Maestro/Esclavo | `0x20/0x21`, `0xA0/0xA1` | IRQs 0..15 remapeadas a vectores 32..47 | `interrupts.rs` |
| PIT 8253/8254 | `0x40`, `0x43` | Temporizador canal 0 a `100 Hz` | `timer.rs` |
| PS/2 Keyboard | `0x60` | Lectura de *scancodes* Set 1 (IRQ 1) | `keyboard.rs` |
| ATA PIO Primario | `0x1F0..=0x1F7`, `0x3F6` | `IDENTIFY` (`0xEC`), `READ`/`WRITE` LBA28 (`0x20`/`0x30`), `FLUSH` (`0xE7`) | `storage/ata_pio.rs` |
| UART 16550 (`COM1`) | `0x3F8` | Logs serie y salida de tests | `serial.rs` |
| QEMU `isa-debug-exit` | `0xf4` (4 B) | Cierre determinista en tests (`0x10` → 33) | `qemu.rs` |

### 5.3 Vectores IDT e Invariantes Anti-Deadlock
- **Excepciones:** `#BP` (3), `#UD` (6), `#DF` (8, sobre **IST[0]**), `#GP` (13), `#PF` (14, lee `CR2`).
- **Syscalls (`x86_64` `syscall`/`sysretq`):** `EFER.SCE` activo, `STAR` (`0x08`/`0x10`/`0x1B`/`0x23`), `LSTAR` → `syscall_entry`, `SFMASK` = `IF | DF`. Syscalls ABI v1: `Exit` (`0`), `Write` (`1`, validado por `validate_user_buffer` + `is_user_readable`), `ClockTicks` (`2`), `GetAbiVersion` (`3`).
- **IRQs habilitadas inicialmente:** `IRQ 0` (vector 32, PIT) e `IRQ 1` (vector 33, PS/2); resto enmascarado (`PIC1 = 0b1111_1100`, `PIC2 = 0b1111_1111`).
- **Anti-deadlock y concurrencia:**
  - Todos los bloqueos de `WRITER`, `SERIAL1`, `PICS`, `KEYBOARD`, `WAITERS` y `ALLOCATOR` (`GlobalAlloc::alloc` / `dealloc`) fuera de handlers se ejecutan dentro de `without_interrupts`.
  - **IRQ 1 desacoplada:** `keyboard::on_interrupt()` únicamente lee `0x60` y empuja el *scancode* a `SCANCODE_QUEUE` (`ArrayQueue<u8>` *lock-free*) despertando `AtomicWaker`; nunca bloquea VGA/UART/Mutex dentro de la interrupción.
  - **IRQ 0 no bloqueante:** `timer::on_tick()` usa *fast-path* atómico (`NEXT_WAKE_TICK`), `WAITERS.try_lock()` y buffer en pila `[Option<Waker>; 16]` sin alocar en heap dentro de la interrupción, invocando `.wake()` tras soltar el lock.
  - **Suspensión sin *race conditions*:** `Executor::sleep_if_idle()` ejecuta `interrupts::disable()`, comprueba `task_queue.is_empty()` y llama atómicamente a `interrupts::enable_and_hlt()`.

### 5.4 Inventario de Fronteras `unsafe`
Todas las operaciones `unsafe` quedan confinadas en los drivers/tablas de bajo nivel con comentarios `// SAFETY:` obligatorios:
- `kernel/src/memory.rs` (`active_level_4_table`, `init`, `map_user_page`, `is_user_readable` en solo lectura, `BootInfoFrameAllocator::init`, `unsafe impl FrameAllocator<Size4KiB>`)
- `kernel/src/syscall.rs` (`Efer::update`, `syscall_entry` con `naked_asm!`, `slice::from_raw_parts` únicamente tras `validate_user_buffer`, llamada a `exit_from_user_mode`)
- `kernel/src/usermode.rs` (`enter_user_mode` vía `iretq` limpiando registros GPR, `exit_from_user_mode` restaurando contexto Ring 0)
- `kernel/src/allocator.rs` (`mapper.map_to(...)?.flush()` y `ALLOCATOR.lock().init(HEAP_START, HEAP_SIZE)` bajo `without_interrupts`)
- `kernel/src/allocator/fixed_size_block.rs` (`init`, `GlobalAlloc::alloc` y `GlobalAlloc::dealloc` con `without_interrupts` y `assert!` de tamaño/alineación para `ListNode`)
- `kernel/src/vga_buffer.rs` (`0xb8000` único en `Lazy<Mutex<Writer>>`)
- `kernel/src/serial.rs` (`SerialPort::new(0x3F8)` único en `Lazy<Mutex<SerialPort>>`)
- `kernel/src/qemu.rs` (`Port::new(0xf4).write(...)`)
- `kernel/src/gdt.rs` (`CS::set_reg`, `load_tss`, dirección IST vía `&raw const`)
- `kernel/src/interrupts.rs` (`ChainedPics::new`, `set_stack_index`, `initialize`, `read_masks`/`write_masks`, EOI)
- `kernel/src/timer.rs` (escritura atómica a `0x43`/`0x40`)
- `kernel/src/keyboard.rs` (lectura de `0x60`)
- `kernel/src/storage/ata_pio.rs` (5 helpers privados de puertos ATA `0x1F0..=0x1F7` y `0x3F6` ejecutados únicamente bajo `without_interrupts` con *timeouts* acotados y protección `read_only`)
- **Crates/Subsistemas 100 % seguros (0 `unsafe`):** `abi/`, `kernel/src/task/`, `kernel/src/storage/{mod,ramdisk}.rs` y `kernel/src/vfs/`.
- Puntos de entrada `#[unsafe(no_mangle)] pub extern "C" fn _start` en `kernel/src/main.rs`, `kernel/src/lib.rs` (`cfg(test)`) y `kernel/tests/*.rs` (incluyendo `usermode_syscalls.rs`).
