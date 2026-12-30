# Arquitectura Técnica (`rust-kernel`)

Documento de referencia viva del diseño del kernel `x86_64` bare-metal, sus invariantes de seguridad/concurrencia y la frontera con el futuro espacio de usuario.

---

## 1. Modelo de Aislamiento y Frontera ABI (Ring 0 ↔ Ring 3)

El proyecto separa estrictamente dos capas:

- **Etapa 1 — Kernel (`kernel/`, Ring 0, completada):** código `#![no_std]` / `#![no_main]` desacoplado de cualquier shell o aplicación de usuario.
- **Etapa 2 — Userland (`userland/`, workspace Cargo independiente excluido del workspace raíz, Ring 3, en progreso — U1 completada):** programas sin privilegios que dependen únicamente de `abi/` y **nunca** acceden a puertos I/O, MMIO, registros de control ni direcciones físicas.

### Contrato de Syscalls (`abi/`, v1)
[`abi/`](../abi/src/lib.rs) es un crate `#![no_std]` sin dependencias externas y con **0 `unsafe`**. Define la única interfaz compartida entre Ring 0 y Ring 3:

- **Espacio de usuario:** `[USER_SPACE_START = 0x40_0000, USER_SPACE_END = 0x0000_7FFF_FFFF_F000)`.
- **Convención `x86_64` (`syscall` / `sysretq`):**
  - `RAX`: número de syscall (entrada) / valor de retorno o `-Errno` (salida).
  - `RDI`, `RSI`, `RDX`, `R10`, `R8`, `R9`: hasta 6 argumentos.
  - `RCX`, `R11`: reservados por hardware (`RIP` y `RFLAGS` de retorno).
- **Syscalls ABI v1 activas:**

| Número | Nombre | Argumentos | Retorno |
| :--- | :--- | :--- | :--- |
| `0` | `Exit` | `arg0 = exit_code` | Sale del contexto Ring 3 devolviendo `exit_code` a Ring 0 |
| `1` | `Write` | `fd` (`1`/`2`), `ptr`, `len` (≤ `4096`) | Bytes escritos en VGA + COM1 o `-Errno` |
| `2` | `ClockTicks` | — | Ticks monotónicos del PIT (`100 Hz`) |
| `3` | `GetAbiVersion` | — | `ABI_VERSION` (`1`) |

- **Validación defensiva en Ring 0 (`syscall::validate_user_buffer`):** antes de leer cualquier puntero de usuario, el kernel valida `len <= 4096`, no-overflow, rango `[USER_SPACE_START, USER_SPACE_END]` y permisos `PRESENT | USER_ACCESSIBLE` en los **4 niveles** de paginación mediante `memory::is_user_readable`.

---

## 2. Mapa de Subsistemas (`kernel/src/`)

| Capa | Módulo(s) | Responsabilidad |
| :--- | :--- | :--- |
| **Arranque y tests** | `lib.rs`, `main.rs`, `qemu.rs` | Secuencia `init()`, `kprintln!`, `hlt_loop()`, `custom_test_frameworks` y cierre QEMU (`isa-debug-exit`). |
| **CPU e interrupciones** | `gdt.rs`, `interrupts.rs` | GDT (`STAR`), TSS (`IST[0]` + `RSP0`), IDT (`#BP`, `#UD`, `#DF`, `#GP`, `#PF`) y Dual PIC 8259 (`set_irq_mask`). |
| **Memoria** | `memory.rs`, `allocator.rs`, `allocator/fixed_size_block.rs` | Paginación L4 (`OffsetPageTable`), `BootInfoFrameAllocator` O(1), `init_kernel_memory`, `phys_to_virt`, `map_user_page_with_flags` (W^X / NX), `is_user_readable` y heap `100 KiB`. |
| **Multitarea** | `task/mod.rs`, `task/executor.rs` | `TaskId`, `Task`, `yield_now()` y `Executor` cooperativo (`alloc::task::Wake`, `ArrayQueue`, `enable_and_hlt`). |
| **Hardware y VFS** | `vga_buffer.rs`, `serial.rs`, `timer.rs`, `keyboard.rs`, `storage/`, `vfs/` | VGA texto (`0xb8000`), UART COM1 (`0x3F8`), PIT `100 Hz` + `sleep_ticks`, PS/2 (`ScancodeStream`), ATA PIO LBA28 (`[RO]`), `RamDisk`, `CharDevice` y `RamFs`. |
| **Ring 3, ELF y Syscalls** | `elf.rs`, `syscall.rs`, `usermode.rs` | Cargador ELF64 estático (`ET_EXEC`, W^X vía alias físico, pila 16 KiB + guarda), MSRs `EFER`/`STAR`/`LSTAR`/`SFMASK`, `syscall_entry`, despacho ABI v1 y transición `iretq` / `Exit`. |
| **Userland (`userland/`)** | `libos/`, `init/` | Workspace independiente (`x86_64-userland.json`, `linker.ld`); wrappers seguros de `syscall`, `print!`/`println!`, `entry!`, `#[panic_handler]` y primer binario ELF64 `/bin/init` (0 `unsafe`). |

**Secuencia de arranque (`main.rs` → `lib::init`):**
1. `gdt::init()` → 2. `interrupts::init_idt()` → 3. `timer::init()` → 4. `interrupts::init_pics()` → 5. `syscall::init()` → 6. `interrupts::enable()` → 7. `memory::init_kernel_memory(boot_info)` → 8. Sondeo ATA PIO `[RO]` → 9. Carga de `/bin/init` desde `RamFs` (`elf::load_elf`) y ejecución en Ring 3 (`enter_user_mode`) → 10. `Executor::run()`.

---

## 3. Memoria, Pilas, GDT/IDT y Puertos de Hardware

### Memoria Virtual, MMIO y Pilas
| Región | Dirección / Tamaño | Propósito | Propietario |
| :--- | :--- | :--- | :--- |
| VGA texto (MMIO) | `0xb8000` (`4000 B`, 80×25) | Salida de texto temprana (`Volatile<ScreenChar>`) | `vga_buffer.rs` |
| Mapa físico completo | `boot_info.physical_memory_offset` | Acceso a tablas de páginas vía `OffsetPageTable` | `memory.rs` |
| Heap virtual del kernel | `0x_4444_4444_0000` (`100 KiB`, 25 págs) | Memoria dinámica Ring 0 (`PRESENT \| WRITABLE`) | `allocator.rs` |
| Región virtual Ring 3 | `0x0000_0080_0000_0000` (ELF `.text` RX / `.rodata` R / `.data` RW) y pila `0x80_001FC000..0x80_00200000` (16 KiB + guarda) | Segmentos ELF64 W^X mapeados `USER_ACCESSIBLE` en 4 niveles | `elf.rs` / `usermode.rs` |
| Pilas Ring 0 (`.bss`) | `3 × 20 KiB` (align 16) | `DOUBLE_FAULT_STACK` (`IST[0]`), `PRIVILEGE_STACK` (`RSP0`), `SYSCALL_STACK` | `gdt.rs` / `syscall.rs` |

### GDT (Orden Estricto para `STAR` MSR) e IDT
- **Selectores GDT:** `0x08` (`kernel_code`), `0x10` (`kernel_data`), `0x1B` (`user_data`, RPL 3), `0x23` (`user_code`, RPL 3), `0x28` (`TSS`, 16 bytes).
- **Vectores IDT:** `#BP` (`3`), `#UD` (`6`), `#DF` (`8`, usa **IST[0]**), `#GP` (`13`), `#PF` (`14`, lee `CR2`), `IRQ 0` (`32`, PIT), `IRQ 1` (`33`, PS/2). El resto de IRQs del Dual PIC 8259 arrancan enmascaradas (`PIC1 = 0b1111_1100`, `PIC2 = 0xFF`).

### Puertos I/O (`x86_64`)
| Puerto(s) | Dispositivo | Uso | Módulo |
| :--- | :--- | :--- | :--- |
| `0x20/0x21`, `0xA0/0xA1` | Dual PIC 8259 | Remapeo vectores 32..47, EOI y máscaras IMR | `interrupts.rs` |
| `0x40`, `0x43` | PIT 8253/8254 | Canal 0 modo 3 a `100 Hz` | `timer.rs` |
| `0x60` | Controlador PS/2 | Lectura de *scancodes* Set 1 en IRQ 1 | `keyboard.rs` |
| `0x1F0..=0x1F7`, `0x3F6` | ATA PIO Primario | `IDENTIFY` (`0xEC`), `READ`/`WRITE` LBA28, `FLUSH` (`0xE7`) | `storage/ata_pio.rs` |
| `0x3F8` (`COM1`) | UART 16550 | Logs y salida de tests (`-serial stdio`) | `serial.rs` |
| `0xf4` (4 bytes) | QEMU `isa-debug-exit` | Salida determinista de tests (`0x10` → exit `33`) | `qemu.rs` |

---

## 4. Modelo de Concurrencia e Invariantes Anti-Deadlock

- **Secciones críticas protegidas:** todo acceso fuera de handlers a `WRITER`, `SERIAL1`, `PICS`, `KEYBOARD`, `WAITERS` y `ALLOCATOR` (`GlobalAlloc::alloc` / `dealloc`) se ejecuta dentro de `interrupts::without_interrupts`.
- **IRQ 1 desacoplada:** `keyboard::on_interrupt()` únicamente lee `0x60`, empuja el byte a `ArrayQueue<u8>` y despierta `AtomicWaker` (nunca adquiere locks de VGA/UART/teclado en interrupción).
- **IRQ 0 sin bloqueo ni heap:** `timer::on_tick()` usa *fast-path* atómico (`NEXT_WAKE_TICK`), `WAITERS.try_lock()` y un buffer en pila `[Option<Waker>; 16]`, invocando `.wake()` solo tras liberar el lock. `SleepTicks::poll` deduplica registros mediante `waker.will_wake`.
- **Suspensión atómica:** `Executor::sleep_if_idle()` deshabilita IRQs, comprueba `task_queue.is_empty()` y ejecuta `interrupts::enable_and_hlt()` evitando perder despertares.
- **Syscalls:** `SFMASK` enmascara `IF | DF` al entrar en `syscall_entry`, asegurando cambio atómico a `SYSCALL_STACK` con alineación de 16 bytes antes de `call syscall_dispatch`.

---

## 5. Matriz de Fronteras `unsafe`

Crates y subsistemas **100 % seguros (0 `unsafe`):** `abi/`, `userland/init/`, `kernel/src/task/`, `kernel/src/storage/{mod,ramdisk}.rs` y `kernel/src/vfs/`.

| Módulo | Operación `unsafe` | Invariante garantizada (`// SAFETY:`) |
| :--- | :--- | :--- |
| `elf.rs` | `map_user_page_with_flags`, `write_bytes`, `copy_nonoverlapping` | Validación en 2 pasadas dentro de `[USER_SPACE_START, USER_SPACE_END)` sin solapamiento; escritura vía alias físico exclusivo; puesta a cero previa de cada marco. |
| `userland/libos/` | `asm!("syscall")` y `#[unsafe(no_mangle)]` en `entry!` | Convención ABI v1 (`RAX`, `RDI..R9`, `RCX`/`R11` clobbered); símbolo único `_start` declarado en `linker.ld`. |
| `gdt.rs` | `&raw const` de pilas, `CS`/`SS::set_reg`, `load_tss` | `GDT`/`TSS` `'static`, pilas alineadas a 16 B, sin referencias a `static mut`. |
| `interrupts.rs` | `ChainedPics::new`, `set_stack_index`, IMR y EOI | Offsets 32/40 sin solapamiento, IST[0] exclusivo para `#DF`, IMR bajo `without_interrupts`. |
| `memory.rs` | `CR3` → `OffsetPageTable`, `map_user_page`, `is_user_readable`, `FrameAllocator` | Invocación única de `init`, marcos `Usable` entregados una sola vez en O(1), lectura *read-only* de tablas. |
| `allocator/` | `map_to`, `Heap::init`, `GlobalAlloc` (`ListNode` / *fallback*) | Páginas mapeadas y *flushed* antes de `init`; invariantes `ListNode` verificadas en tiempo de compilación (`const`); `without_interrupts`. |
| `syscall.rs` | `Efer::update`, `naked_asm!` (`syscall_entry`), `slice::from_raw_parts` | `SFMASK` asegura `IF=0`; pila alineada a 16 B; `from_raw_parts` solo tras `validate_user_buffer`. |
| `usermode.rs` | `naked_asm!` (`iretq` / restauración Ring 0) | Valida rango y alineación de `entry`/`user_rsp`; limpia todos los GPR antes de `iretq`. |
| `vga_buffer.rs` / `serial.rs` / `qemu.rs` | `0xb8000`, `SerialPort::new(0x3F8)`, `Port::new(0xf4)` | Instancias únicas en `Lazy<Mutex<_>>` (`Volatile` en VGA); puerto `isa-debug-exit` cerrado tras enum. |
| `timer.rs` / `keyboard.rs` / `storage/ata_pio.rs` | Puertos `0x40/0x43`, `0x60`, `0x1F0..=0x1F7`/`0x3F6` | Secuencias atómicas en `without_interrupts`; `POLL_TIMEOUT` acotado y `read_only` protector en ATA PIO. |
| `main.rs`, `lib.rs`, `tests/*.rs` | `#[unsafe(no_mangle)]` en `_start`, `init_kernel_memory` | Símbolo de entrada único por binario (ABI C, divergente) requerido por `bootloader 0.9`. |

---

## 6. Toolchain y Restricciones de Compilación

- **Toolchain:** Rust `nightly` (`rustc 1.103.0-nightly`, `edition = "2024"`), componentes `rust-src`, `llvm-tools`, `clippy`.
- **Target:** `kernel/x86_64-rust_kernel.json` (`target-pointer-width: 64`, `rustc-abi: "softfloat"`, `disable-redzone: true`, `-mmx,-sse..-avx2,+soft-float`, `panic-strategy: "abort"`, `rust-lld`).
- **Cargo `[unstable]`:** `build-std = ["core", "compiler_builtins", "alloc"]`, `build-std-features = ["compiler-builtins-mem"]`, `json-target-spec = true`.
- **Restricciones vigentes:**
  - Prohibido `std`, punto flotante (`f32`/`f64`) y SIMD en `kernel/` y `abi/`.
  - Mantener `default-features = false` en `x86_64 0.14` (su feature `nightly` rompe `core::iter::Step` en `rustc 1.103.0-nightly`).
  - Usar `#[unsafe(no_mangle)] pub extern "C" fn _start(boot_info: &'static BootInfo) -> !` en lugar de `bootloader::entry_point!` (genera `#[export_name]` sin `unsafe`, inválido en Edition 2024).

---

## 7. Hoja de Ruta — Etapa 2 (Userland, Ring 3)

- **U1 — Runtime `libos`, primer binario ELF `/bin/init` y cargador ELF64:** ✅ **Completada** (**11/11 suites en QEMU**, ejecución real de `/bin/init` en Ring 3 al arrancar).
- **U2 — Syscalls de E/S y procesos:** lectura de teclado desde Ring 3 (`Read` sobre `FD_STDIN`), syscalls de VFS (`Open`/`Read`/`Write`/`Close`) y aislamiento por proceso (`CR3` dedicado).
- **U3 — Consola/TTY y Shell en Ring 3:** terminal interactivo (con soporte de Backspace/líneas) y utilidades de usuario ejecutándose 100 % en Ring 3.
