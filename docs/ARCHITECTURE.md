# Arquitectura Técnica (`rust-kernel`)

Documento de referencia viva del diseño del kernel `x86_64` bare-metal, sus invariantes de seguridad/concurrencia y la frontera con el futuro espacio de usuario.

---

## 1. Modelo de Aislamiento y Frontera ABI (Ring 0 ↔ Ring 3)

El proyecto separa estrictamente dos capas:

- **Etapa 1 — Kernel (`kernel/`, Ring 0, completada):** código `#![no_std]` / `#![no_main]` desacoplado de cualquier shell o aplicación de usuario.
- **Etapa 2 / 3 — Userland (`userland/`, workspace Cargo independiente excluido del workspace raíz, Ring 3 — U1–U5 completadas):** programas sin privilegios (`/bin/init`, `/bin/hello`, `/bin/sh`, `/bin/upper`) ejecutados concurrentemente en espacios `CR3` independientes con almacenamiento persistente en `/disk`, dependiendo únicamente de `abi/` y sin tocar hardware ni direcciones físicas.

### Contrato de Syscalls (`abi/`, v4)
[`abi/`](../abi/src/lib.rs) es un crate `#![no_std]` sin dependencias externas y con **0 `unsafe`**. Define la única interfaz compartida entre Ring 0 y Ring 3:

- **Espacio de usuario:** `[USER_SPACE_START = 0x40_0000, USER_SPACE_END = 0x0000_7FFF_FFFF_F000)`.
- **Descriptores y banderas:** `FD_STDIN = 0`, `FD_STDOUT = 1`, `FD_STDERR = 2`, `FD_INHERIT = u64::MAX`; `O_RDONLY = 0`, `O_WRONLY = 1`, `O_RDWR = 2`, `O_CREATE = 4`, `O_TRUNC = 8`.
- **Convención `x86_64` (`syscall` / `sysretq`):**
  - `RAX`: número de syscall (entrada) / valor de retorno o `-Errno` (salida).
  - `RDI`, `RSI`, `RDX`, `R10`, `R8`, `R9`: hasta 6 argumentos (preservados por `syscall_entry` según ABI System V).
  - `RCX`, `R11`: reservados por hardware (`RIP` y `RFLAGS` de retorno).
- **Syscalls ABI v4 activas:**

| Número | Nombre | Argumentos | Retorno |
| :--- | :--- | :--- | :--- |
| `0` | `Exit` | `arg0 = exit_code` | Cierra FDs/pipes y conmuta al siguiente `Ready` o retorna a Ring 0 |
| `1` | `Write` | `fd`, `ptr`, `len` (≤ `4096`) | Bytes escritos (VGA+COM1, VFS o `PipeWrite`) o `-Errno` |
| `2` | `ClockTicks` | — | Ticks monotónicos del PIT (`100 Hz`) |
| `3` | `GetAbiVersion` | — | `ABI_VERSION` (`4`) |
| `4` | `Read` | `fd`, `ptr`, `len` (≤ `4096`) | Bytes leídos (`FD_STDIN`, VFS o `PipeRead` con EOF `0`) o `-Errno` |
| `5` | `Open` | `path_ptr`, `path_len` (≤ `256`), `flags` | Nuevo descriptor `fd` (≥ `3`) o `-Errno` |
| `6` | `Close` | `fd` (≥ `3`) | `0` o `-Errno` |
| `7` | `GetPid` | — | `Pid` del proceso activo (`0` si no hay PCB) |
| `8` | `Brk` | `new_brk` (`0` = consultar) | Límite actual del heap del proceso o `-Errno` |
| `9` | `Spawn` | `path_ptr`, `path_len` (≤ `256`) | `Pid` del proceso hijo ejecutado síncronamente en `CR3` aislado |
| `10` | `WaitPid` | `pid` | Código de salida cosechado, `-WouldBlock` si sigue activo o `-Errno` |
| `11` | `ListDir` | `path_ptr`, `path_len`, `out_ptr`, `out_len` | Bytes escritos (`\n`-separados) en `out_ptr` o `-Errno` |
| `12` | `Mkdir` | `path_ptr`, `path_len` (≤ `256`) | `0` o `-Errno` |
| `13` | `Unlink` | `path_ptr`, `path_len` (≤ `256`) | `0` o `-Errno` |
| `14` | `Yield` | — | `0` (resetea *quantum*; `enable_and_hlt` solo si no hay `Ready` ni `STDIN`) |
| `15` | `SpawnAsync` | `path_ptr`, `path_len`, `stdin_fd`, `stdout_fd` | `Pid` encolado en `RUN_QUEUE` con redirección opcional de FDs |
| `16` | `Pipe` | `out_fds_ptr` (`[u64; 2]`) | Escribe `[read_fd, write_fd]` y retorna `0` o `-Errno` |
| `17` | `PowerOff` | — | Apaga QEMU vía ACPI `0x604` (fallback `cli; hlt`, no retorna) |

- **Validación defensiva en Ring 0 (`syscall::validate_user_buffer` / `validate_user_buffer_mut`):** antes de leer o escribir cualquier puntero de usuario (`Write`, `Read`, `ListDir`, `Pipe`, rutas), el kernel valida `len <= 4096`, no-overflow, rango `[USER_SPACE_START, USER_SPACE_END]` y permisos en los **4 niveles** de paginación mediante `memory::is_user_readable` (`PRESENT | USER_ACCESSIBLE`) o `memory::is_user_writable` (`PRESENT | WRITABLE | USER_ACCESSIBLE`, bloqueando escrituras sobre `.text`/`.rodata`).

---

## 2. Mapa de Subsistemas (`kernel/src/`)

| Capa | Módulo(s) | Responsabilidad |
| :--- | :--- | :--- |
| **Arranque y tests** | `lib.rs`, `main.rs`, `qemu.rs` | Secuencia `init()`, `kprintln!`, `hlt_loop()`, `custom_test_frameworks`, cierre QEMU (`isa-debug-exit`) y `power_off()` ACPI (`0x604`). |
| **CPU e interrupciones** | `gdt.rs`, `interrupts.rs` | GDT (`STAR`), TSS (`IST[0]` + `RSP0`), IDT (`#BP`, `#UD`, `#DF`, `#GP`, `#PF`), trampolín `timer_irq_entry` (preempción exclusiva Ring 3) y Dual PIC 8259. |
| **Memoria** | `memory.rs`, `allocator.rs`, `allocator/fixed_size_block.rs` | Paginación L4 (`OffsetPageTable`), `GlobalFrameAllocator` O(1), `KERNEL_L4_FRAME`, `create_user_address_space` (`PML4[1]` privado), `mapper_for_l4`, `switch_address_space`, `is_user_readable`/`is_user_writable`, W^X/NX y heap `512 KiB`. |
| **Multitarea y Pipes** | `task/`, `pipe.rs` | `Executor` cooperativo Ring 0 (`enable_and_hlt`) y pipes anónimos IPC de `4 KiB` (`PipeReader`/`PipeWriter` con EOF y `BrokenPipe`, 0 `unsafe`). |
| **Hardware y VFS** | `vga_buffer.rs`, `serial.rs`, `timer.rs`, `keyboard.rs`, `storage/`, `vfs/` | VGA texto (`0xb8000`, `\x08`, `\x0c`), UART COM1 (`0x3F8`, `\x0c` → ANSI), PIT `100 Hz` + `sleep_ticks`, PS/2 (`init_queues`, `drain_scancodes_to_stdin`, `STDIN_QUEUE`), ATA PIO LBA28 (Primary Master `[RO]` + Primary Slave `[RW]`), `RamDisk`, `CharDevice`, `ROOT_FS` (`RamFs`) y `DISK_FS` (`DiskFs` `RUSTFS01` montado en `/disk`, 0 `unsafe`). |
| **Procesos, ELF y Syscalls** | `process.rs`, `elf.rs`, `syscall.rs`, `usermode.rs` | PCB (`Pid`, `l4_frame`, `fd_table`, `brk_*`, `TrapFrame`, `quantum`), planificador *round-robin* `RUN_QUEUE`, `spawn_async_from_vfs`, `exit_current`/`resume_trap_frame`, cargador ELF64 W^X, pool `SYSCALL_STACKS[4]`, MSRs y despacho ABI v4. |
| **Userland (`userland/`)** | `libos/`, `init/`, `hello/`, `sh/`, `upper/` | Workspace independiente (`x86_64-userland.json`, `linker.ld`); wrappers seguros ABI v4 (`pipe`, `spawn_async`, `poweroff`, `read_line`, `BrkBuffer`), `/bin/init`, `/bin/hello`, `/bin/upper` y shell `/bin/sh` con pipelines `|` (0 `unsafe`). |

**Secuencia de arranque (`main.rs` → `lib::init`):**
1. `gdt::init()` → 2. `interrupts::init_idt()` → 3. `timer::init()` → 4. `interrupts::init_pics()` → 5. `syscall::init()` → 6. `interrupts::enable()` → 7. `memory::init_kernel_memory(boot_info)` (heap `512 KiB` + `keyboard::init_queues()`) → 8. Sondeo ATA PIO Primary Master `[RO]` + montaje automático de Primary Slave `[RW]` (`DiskFs` `RUSTFS01`) en `/disk` → 9. Poblado de `ROOT_FS` (`/bin/{init,hello,sh,upper}`, `/etc/motd`, `/tmp`) y ejecución de `/bin/init` → `/bin/sh` (`rust-os> `) → 10. `qemu::power_off()` al salir del shell.

---

## 3. Memoria, Pilas, GDT/IDT y Puertos de Hardware

### Memoria Virtual, MMIO y Pilas
| Región | Dirección / Tamaño | Propósito | Propietario |
| :--- | :--- | :--- | :--- |
| VGA texto (MMIO) | `0xb8000` (`4000 B`, 80×25) | Salida de texto temprana (`Volatile<ScreenChar>`) | `vga_buffer.rs` |
| Mapa físico completo | `boot_info.physical_memory_offset` | Acceso a tablas de páginas vía `OffsetPageTable` | `memory.rs` |
| Heap virtual del kernel | `0x_4444_4444_0000` (`512 KiB`, 128 págs) | Memoria dinámica Ring 0 (`PRESENT \| WRITABLE`) | `allocator.rs` |
| Espacio privado Ring 3 (`PML4[1]`, por proceso) | ELF en `0x80_0000_0000` (W^X), pila `0x80_001FC000..0x80_00200000` (16 KiB + guarda), heap `sys_brk` `0x80_0040_0000..0x80_0050_0000` (1 MiB, NX) | Aislamiento completo por `CR3` (512 GiB privados por proceso) | `memory.rs` / `elf.rs` / `process.rs` |
| Pilas Ring 0 (`.bss`) | `2 × 20 KiB` + `4 × 16 KiB` (align 16) | `DOUBLE_FAULT_STACK` (`IST[0]`), `PRIVILEGE_STACK` (`RSP0`), pool `SYSCALL_STACKS[4]` | `gdt.rs` / `syscall.rs` |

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
| `0x604`, `0xB004` (2 B) | ACPI PM1a_CNT (QEMU/Bochs) | Apagado limpio de la VM (`0x2000`) | `qemu.rs` |

---

## 4. Modelo de Concurrencia e Invariantes Anti-Deadlock

- **Secciones críticas protegidas:** todo acceso fuera de handlers a `WRITER`, `SERIAL1`, `PICS`, `KEYBOARD`, `WAITERS`, `ALLOCATOR`, `GLOBAL_FRAME_ALLOCATOR`, `PROCESS_TABLE`, `RUN_QUEUE`, `ROOT_FS`, `DISK_FS` y `PipeInner` se ejecuta dentro de `interrupts::without_interrupts`.
- **Preempción exclusiva en Ring 3 (IRQ 0):** `timer_irq_dispatch` envía EOI al PIC 8259 antes de cualquier cambio de contexto y **jamás** conmuta cuando `(frame.cs & 3) == 0`, evitando *deadlocks* sobre spinlocks del kernel. Para Ring 3 usa `try_lock()` sobre `PROCESS_TABLE`/`RUN_QUEUE`, conmutando `CR3` + `TrapFrame` cada 20 ms (`QUANTUM_TICKS = 2`).
- **IRQ 1 desacoplada y `FD_STDIN`:** `keyboard::init_queues()` inicializa `SCANCODE_QUEUE` y `STDIN_QUEUE` al activar el heap. `keyboard::on_interrupt()` únicamente lee `0x60`, empuja el byte a `SCANCODE_QUEUE` y despierta `AtomicWaker` (nunca adquiere locks en interrupción). `SyscallNumber::Yield` resetea el *quantum* del proceso actual y solo ejecuta `enable_and_hlt()` cuando `!has_ready_processes() && !has_stdin_bytes()`, evitando robar IRQ 0 en Ring 0 cuando hay procesos `Ready`.
- **IRQ 0 sin bloqueo ni heap:** `timer::on_tick()` usa *fast-path* atómico (`NEXT_WAKE_TICK`), `WAITERS.try_lock()` y un buffer en pila `[Option<Waker>; 16]`, invocando `.wake()` solo tras liberar el lock. `SleepTicks::poll` deduplica registros mediante `waker.will_wake`.
- **Suspensión atómica:** `Executor::sleep_if_idle()` deshabilita IRQs, comprueba `task_queue.is_empty()` y ejecuta `interrupts::enable_and_hlt()` evitando perder despertares.
- **Syscalls y `sys_spawn` anidado:** `SFMASK` enmascara `IF | DF` al entrar en `syscall_entry`. Cada nivel de anidación (`depth < 4`) utiliza su propia pila en `SYSCALL_STACKS[depth]` y su slot en `KERNEL_RETURN_STACK[depth]`. `syscall_entry` preserva `rdi/rsi/rdx/r8/r9/r10` y ejecuta `cli` antes de restaurar el `rsp` de usuario y `sysretq` (dado que `exit_user_mode_asm` reactiva `IF` al finalizar un hijo).

---

## 5. Matriz de Fronteras `unsafe`

Crates y subsistemas **100 % seguros (0 `unsafe`):** `abi/`, `userland/{init,hello,sh,upper}/`, `kernel/src/pipe.rs`, `kernel/src/task/`, `kernel/src/storage/{mod,ramdisk}.rs` y `kernel/src/vfs/`.

| Módulo | Operación `unsafe` | Invariante garantizada (`// SAFETY:`) |
| :--- | :--- | :--- |
| `process.rs` | `create_user_address_space`, `mapper_for_l4`, `switch_address_space`, `enter_user_mode`, `resume_trap_frame`, `write_bytes` (`brk`) | L4 exclusiva por proceso con mapeos Ring 0 clonados; restauración incondicional de `CR3`/`RSP`/`PID`; cierre previo de FDs/pipes en `exit_current`. |
| `elf.rs` | `map_user_page_with_flags`, `write_bytes`, `copy_nonoverlapping` | Validación en 2 pasadas dentro de `[USER_SPACE_START, USER_SPACE_END)` sin solapamiento; escritura vía alias físico exclusivo; puesta a cero previa de cada marco. |
| `userland/libos/` | `asm!("syscall")` (`syscall0..syscall4`), `BrkBuffer` (`from_raw_parts`/`_mut`) y `#[unsafe(no_mangle)]` en `entry!` | Convención ABI v4 (`RAX`, `RDI`/`RSI`/`RDX`/`R10`, `RCX`/`R11` clobbered); slices `brk` respaldados por páginas no nulas exclusivas; símbolo único `_start` declarado en `linker.ld`. |
| `gdt.rs` | `&raw const` de pilas, `CS`/`SS::set_reg`, `load_tss` | `GDT`/`TSS` `'static`, pilas alineadas a 16 B, sin referencias a `static mut`. |
| `interrupts.rs` | `ChainedPics::new`, `set_stack_index`, `set_handler_addr`, `timer_irq_entry` (`naked_asm!`), IMR y EOI | Offsets 32/40 sin solapamiento, IST[0] exclusivo para `#DF`, `TrapFrame` alineado a 16 B en `RSP0`, EOI previo a `mov cr3, rax`. |
| `memory.rs` | `CR3` → `OffsetPageTable`, `create_user_address_space`, `mapper_for_l4`, `switch_address_space`, `map_user_page_with_flags`, `check_user_mapping`, `GlobalFrameAllocator` | Invocación única de `init`, marcos `Usable` monotónicos bajo `without_interrupts`, lectura *read-only* de tablas en los 4 niveles. |
| `allocator/` | `map_to`, `Heap::init`, `GlobalAlloc` (`ListNode` / *fallback*) | Páginas mapeadas y *flushed* antes de `init`; invariantes `ListNode` verificadas en tiempo de compilación (`const`); `without_interrupts`. |
| `syscall.rs` | `Efer::update`, `naked_asm!` (`syscall_entry`), `slice::from_raw_parts`/`_mut` | `SFMASK` asegura `IF=0`; `cli` antes de `sysretq`; pila alineada a 16 B; `from_raw_parts`/`_mut` solo tras `validate_user_buffer`/`_mut`. |
| `usermode.rs` | `naked_asm!` (`iretq`, `resume_trap_frame`, restauración Ring 0 por slot) | Valida rango y alineación de `entry`/`user_rsp`; slots exclusivos `KERNEL_RETURN_STACK[depth]`; limpia todos los GPR antes de `iretq`. |
| `vga_buffer.rs` / `serial.rs` / `qemu.rs` | `0xb8000`, `SerialPort::new(0x3F8)`, puertos `0xf4`, `0x604`, `0xB004` | Instancias únicas en `Lazy<Mutex<_>>` (`Volatile` en VGA); puertos de salida/apagado encapsulados. |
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
- **U2 — Procesos aislados (`CR3` + PCB) y Syscalls Completas (ABI v2):** ✅ **Completada** (**12/12 suites en QEMU**, aislamiento real `CR3` verificado entre `/bin/init` y `/bin/hello` compartiendo `0x80_0040_0000`, `open`/`read`/`write`/`close`/`getpid`/`brk`/`spawn`/`waitpid` y `FD_STDIN`).
- **U3 — Consola/TTY Interactivo y Shell `/bin/sh` en Ring 3 (ABI v3):** ✅ **Completada** (**13/13 suites en QEMU**, TTY con `Backspace`/`clear`, PS/2 + `Yield` sin *busy-spin*, `ListDir`/`Mkdir`/`Unlink`/`O_TRUNC`, y shell `/bin/sh` interactivo con 0 `unsafe` arrancando en QEMU).
- **U4 — Planificación Preemptiva en Ring 3, Pipes (IPC), Pipelines y Apagado ACPI (ABI v4):** ✅ **Completada** (**14/14 suites en QEMU**, planificador *round-robin* por PIT IRQ 0 exclusivo de Ring 3, pipes anónimos con EOF/`BrokenPipe`, `/bin/upper`, pipelines `cmd1 | cmd2` en `/bin/sh` y apagado ACPI `0x604`).
- **U5 — Persistencia en Disco (`DiskFs` sobre ATA PIO) e Imágenes Distribuibles (`.img` / `.qcow2` / `.vdi`):** ✅ **Completada** (**15/15 suites en QEMU**, ATA PIO Primary Slave `[RW]` montado transparentemente en `/disk` con `RUSTFS01` y 0 `unsafe`, más `scripts/mkdist.sh` + `make dist` generando imágenes arrancables para USB/QEMU/VirtualBox).
