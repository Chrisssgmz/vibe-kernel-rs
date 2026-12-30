# vibe-kernel-rs (`x86_64` Bare-Metal Kernel & OS)

[![CI](https://github.com/Chrisssgmz/vibe-kernel-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/Chrisssgmz/vibe-kernel-rs/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/Rust-nightly%20%7C%20Edition%202024-orange?logo=rust)](rust-toolchain.toml)
[![Arch](https://img.shields.io/badge/arch-x86__64%20bare--metal-blue)](kernel/x86_64-rust_kernel.json)
[![ABI](https://img.shields.io/badge/syscall%20ABI-v3%20(0%20unsafe)-brightgreen)](abi/src/lib.rs)
[![License: MIT](https://img.shields.io/badge/license-MIT-yellow.svg)](LICENSE)

Sistema operativo bare-metal `#![no_std]` / `#![no_main]` escrito en **Rust (Edition 2024)** para `x86_64`, diseñado con separación estricta entre el **Kernel privilegiado (Ring 0)** y el **Userland (Ring 3)** mediante una frontera única definida en [`abi/`](abi/src/lib.rs).

> **Estado (`v0.4.0`):** **Etapa 1 (Kernel Ring 0) y Etapa 2 (Userland Ring 3: U1–U3) completadas** — procesos aislados (`CR3` + PCB), ABI v3 (`15` syscalls), cargador ELF64 W^X, runtime `userland/libos`, `/bin/init`, `/bin/hello` y shell interactivo `/bin/sh` (**0 `unsafe`** en apps). **13/13 suites en QEMU** y 0 warnings.

---

## Demo en QEMU (`make run`)

```text
[kernel] Rust Kernel booted (x86_64 bare-metal)
[kernel] CPU GDT/TSS, IDT, PIC 8259, PIT (100 Hz) & PS/2 Keyboard initialized
[kernel] Ring 3 & Syscall ABI v3 (EFER/STAR/LSTAR/SFMASK) initialized
[kernel] Memory (4-level paging, frame allocator & 512 KiB heap) initialized
[kernel] Storage (ATA PIO 'QEMU HARDDISK' 3148 sectors [RO] + VFS RamFs) initialized
[kernel] Spawning /bin/init (29144 bytes) in isolated CR3...
[init] Ring 3 userland started (pid=1, ABI v3, ticks=7)
[init] VFS /tmp/init.txt write/read/close verified (26 bytes)
[hello] child process started (pid=2)
[hello] /etc/motd: Welcome to Rust OS (ABI v3)
[hello] private brk @ 0x8000400000 verified (pid=2), exiting with code 7
[init] CR3 isolation verified (child pid=2 exited 7, brk sentinel intact), exiting with code 0
[kernel] /bin/init (pid=1) exited with code 0
[kernel] Spawning /bin/sh (36984 bytes) in isolated CR3...
=== Rust OS Shell (/bin/sh, pid=3, Ring 3, ABI v3) ===
Type 'help' for available commands.
rust-os> ls /
bin
etc
tmp
rust-os> /bin/hello
[hello] child process started (pid=4)
[hello] /etc/motd: Welcome to Rust OS (ABI v3)
[hello] private brk @ 0x8000400000 verified (pid=4), exiting with code 7
[sh] /bin/hello (pid=4) exited with code 7
rust-os>
```

---

## Arquitectura General

```text
┌───────────────────────────────────────────────────────┐
│  Etapa 2 (Completada — U1–U3 ✅): userland/ (Ring 3)   │
│  libos · /bin/init · /bin/hello · shell /bin/sh (CR3) │
└──────────────────────────┬────────────────────────────┘
                           │ Única frontera permitida
                           ▼
┌───────────────────────────────────────────────────────┐
│  abi/ (#![no_std], 0 deps, 0 unsafe — ABI v3)         │
│  SyscallNumber (0..=14) · Errno · FD_* · O_*          │
└──────────────────────────┬────────────────────────────┘
                           │ syscall / sysretq (x86_64)
                           ▼
┌───────────────────────────────────────────────────────┐
│  Etapa 1 (Completada): kernel/ (Ring 0 Bare-Metal)    │
│  GDT/TSS · IDT/PIC · Paginación/CR3 · PCB · Executor  │
│  PIT · PS/2 · ATA PIO · VFS RamFs · ELF64 · Syscalls  │
└───────────────────────────────────────────────────────┘
```

---

## Capacidades Implementadas

- **Arranque Bare-Metal:** target JSON `x86_64` sin *red zone* ni SIMD/FP (`softfloat`), `build-std` (`core`, `compiler_builtins`, `alloc`) y `bootloader 0.9` + `bootimage`.
- **CPU e Interrupciones:** GDT ordenada para `STAR` (`0x08`/`0x10`/`0x1B`/`0x23`/`0x28`), TSS (`IST[0]` + `RSP0`), IDT (`#BP`, `#UD`, `#DF`, `#GP`, `#PF`), Dual PIC 8259 con control de máscaras, PIT (`100 Hz`) y teclado PS/2 (`0x60`).
- **Memoria y Aislamiento `CR3`:** paginación de 4 niveles (`OffsetPageTable`), `GlobalFrameAllocator` O(1), tablas `CR3` independientes por proceso (`PML4[1]` privado de 512 GiB), validadores `is_user_readable`/`is_user_writable` en los 4 niveles y heap de `512 KiB` (`FixedSizeBlockAllocator` + *fallback*).
- **Multitarea (`async/await`):** `Executor` cooperativo 100 % seguro (`enable_and_hlt`), `yield_now()`, `timer::sleep_ticks(u64)` y desacoplamiento *lock-free* de IRQ 1 (`ScancodeStream` + `STDIN_QUEUE` + `drain_scancodes_to_stdin`).
- **Almacenamiento y VFS:** traits `BlockDevice`, `CharDevice` y `FileSystem`; driver real ATA PIO LBA28 (`[RO]`), `RamDisk` y `ROOT_FS` (`RamFs` jerárquico global con `truncate`, 0 `unsafe`).
- **Procesos, ELF64, TTY y Shell (`abi/`, `kernel/`, `userland/`):** transición `iretq`, `syscall`/`sysretq` ABI v3 (`0..=14`: `Exit`, `Write`, `ClockTicks`, `GetAbiVersion`, `Read`, `Open`, `Close`, `GetPid`, `Brk`, `Spawn`, `WaitPid`, `ListDir`, `Mkdir`, `Unlink`, `Yield`), PCB con FDs y `brk`, cargador ELF64 W^X, runtime `userland/libos` (`read_line`, `BrkBuffer`), binarios `/bin/init` + `/bin/hello` y **shell interactivo `/bin/sh`** (`help`, `ls`, `cat`, `write`, `mkdir`, `rm`, `echo`, `clear`, `uname`, `ticks`, `pid`, `run`, `exit`) con **0 `unsafe`**.

---

## Requisitos e Inicio Rápido

Requisitos: **Rust `nightly`** (`rust-src`, `llvm-tools`, `clippy`, gestionados por [`rust-toolchain.toml`](rust-toolchain.toml)), **`bootimage`** (`cargo install bootimage`) y **`qemu-system-x86_64`**.

### Con `make` (recomendado)

```bash
make run        # Compila userland + kernel y arranca el shell /bin/sh en QEMU
make test       # Ejecuta las 13 suites de pruebas en QEMU headless
make clippy     # Análisis estático estricto (-D warnings) en userland, abi y kernel
make bootimage  # Genera target/x86_64-rust_kernel/debug/bootimage-rust_kernel.bin
```

### Comandos manuales equivalentes

```bash
(cd userland && cargo build --release)
cargo build --workspace
cargo bootimage --manifest-path kernel/Cargo.toml
cargo test
cargo run
```

> Toda ejecución ocurre aislada dentro de **QEMU**; no modifica discos ni el arranque del sistema anfitrión.

---

## Estructura del Repositorio

```text
vibe-kernel-rs/
├── Cargo.toml                  # Workspace (`members = ["abi", "kernel"]`, `exclude = ["userland"]`)
├── Makefile                    # Atajos (`make run`, `make test`, `make clippy`, `make bootimage`)
├── LICENSE                     # Licencia MIT
├── rust-toolchain.toml         # Canal nightly y componentes requeridos
├── .cargo/config.toml          # `build-std`, `json-target-spec`, target y `bootimage runner`
├── .github/workflows/ci.yml    # CI en GitHub Actions (build, clippy y 13 suites en QEMU)
├── abi/                        # Contrato compartido Ring 0 ↔ Ring 3 (`#![no_std]`, 0 deps, 0 `unsafe`)
├── kernel/                     # Kernel bare-metal Ring 0 (`src/`, `tests/`, `build.rs`, target JSON)
├── userland/                   # Workspace independiente Ring 3 (`libos/`, `init/`, `hello/`, `sh/`, `linker.ld`)
└── docs/
    ├── ARCHITECTURE.md         # Diseño técnico, mapa de memoria/HW, concurrencia e inventario `unsafe`
    └── CHANGELOG.md            # Historial cronológico por fase aprobada
```

---

## Documentación y Licencia

- [Arquitectura técnica y contrato ABI](docs/ARCHITECTURE.md)
- [Historial de cambios (Changelog)](docs/CHANGELOG.md)
- Distribuido bajo licencia [MIT](LICENSE).
