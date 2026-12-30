# Rust Kernel (`x86_64` Bare-Metal)

Kernel bare-metal `#![no_std]` / `#![no_main]` escrito en **Rust (Edition 2024)** para `x86_64`, diseñado con separación estricta entre el **Kernel privilegiado (Ring 0)** y el futuro **Userland / Sistema Operativo (Ring 3)** mediante una frontera única definida en [`abi/`](abi/src/lib.rs).

> **Estado:** **Etapa 1 (Kernel Ring 0) completada** + **Etapa 2 / Fases U1 y U2 completadas** (`userland/libos`, procesos aislados `CR3` + PCB, ABI v2, cargador ELF64 W^X y binarios `/bin/init` + `/bin/hello`). **12/12 suites de pruebas en QEMU** y 0 warnings.

---

## Arquitectura General

```text
┌───────────────────────────────────────────────────────┐
│  Etapa 2 (En progreso — U1–U2 ✅): userland/ (Ring 3)  │
│  libos · /bin/init · /bin/hello (CR3) · futuro shell  │
└──────────────────────────┬────────────────────────────┘
                           │ Única frontera permitida
                           ▼
┌───────────────────────────────────────────────────────┐
│  abi/ (#![no_std], 0 deps, 0 unsafe — ABI v2)         │
│  SyscallNumber (0..=10) · Errno · FD_* · O_*          │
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

## Capacidades del Kernel (Etapa 1)

- **Arranque Bare-Metal:** target JSON `x86_64` sin *red zone* ni SIMD/FP (`softfloat`), `build-std` (`core`, `compiler_builtins`, `alloc`) y `bootloader 0.9` + `bootimage`.
- **CPU e Interrupciones:** GDT ordenada para `STAR` (`0x08`/`0x10`/`0x1B`/`0x23`/`0x28`), TSS (`IST[0]` + `RSP0`), IDT (`#BP`, `#UD`, `#DF`, `#GP`, `#PF`), Dual PIC 8259 con control de máscaras, PIT (`100 Hz`) y teclado PS/2 (`0x60`).
- **Memoria:** paginación de 4 niveles (`OffsetPageTable`), `GlobalFrameAllocator` O(1), tablas `CR3` independientes por proceso (`PML4[1]` privado), validadores `is_user_readable`/`is_user_writable` en 4 niveles y heap de `256 KiB` (`FixedSizeBlockAllocator` + *fallback*).
- **Multitarea (`async/await`):** `Executor` cooperativo 100 % seguro (`enable_and_hlt`), `yield_now()`, `timer::sleep_ticks(u64)` y desacoplamiento *lock-free* de IRQ 1 (`ScancodeStream` + `STDIN_QUEUE`).
- **Almacenamiento y VFS:** traits `BlockDevice`, `CharDevice` y `FileSystem`; driver real ATA PIO LBA28 (`[RO]`), `RamDisk` y `ROOT_FS` (`RamFs` jerárquico global, 0 `unsafe`).
- **Procesos, ELF64 y Userland (`abi/`, `kernel/src/{process,elf,syscall}.rs`, `userland/`):** transición vía `iretq`, `syscall`/`sysretq` ABI v2 (`Exit`, `Write`, `ClockTicks`, `GetAbiVersion`, `Read`, `Open`, `Close`, `GetPid`, `Brk`, `Spawn`, `WaitPid`), PCB con FDs y `brk`, cargador ELF64 W^X, runtime `userland/libos` y binarios `/bin/init` + `/bin/hello` (0 `unsafe`) ejecutándose en `CR3` aislados al arrancar.

---

## Requisitos e Inicio Rápido

Requisitos: **Rust `nightly`** (`rust-src`, `llvm-tools`, `clippy`, gestionados por [`rust-toolchain.toml`](rust-toolchain.toml)), **`bootimage`** (`cargo install bootimage`) y **`qemu-system-x86_64`**.

```bash
# 1. Compilar los binarios ELF64 de userland (desde `userland/` para usar su `.cargo/config.toml`)
(cd userland && cargo build --release)

# 2. Compilar workspace del kernel (abi + kernel)
cargo build --workspace

# 3. Análisis estático (0 warnings)
(cd userland && cargo clippy)
cargo clippy -p abi
cargo clippy --tests

# 4. Generar imagen arrancable (.bin) con /bin/init y /bin/hello embebidos
cargo bootimage --manifest-path kernel/Cargo.toml

# 5. Ejecutar las 12 suites de pruebas en QEMU headless
cargo test

# 6. Arrancar el sistema operativo en QEMU (lanza /bin/init -> /bin/hello en CR3 aislados)
cargo run
```

> Toda ejecución ocurre aislada dentro de **QEMU**; no modifica discos ni el arranque del sistema anfitrión.

---

## Estructura del Repositorio

```text
rust-kernel/
├── Cargo.toml                  # Workspace (`members = ["abi", "kernel"]`, `exclude = ["userland"]`)
├── rust-toolchain.toml         # Canal nightly y componentes requeridos
├── .cargo/config.toml          # `build-std`, `json-target-spec`, target y `bootimage runner`
├── abi/                        # Contrato compartido Ring 0 ↔ Ring 3 (`#![no_std]`, 0 deps, 0 `unsafe`)
├── kernel/                     # Kernel bare-metal Ring 0 (`src/`, `tests/`, `build.rs`, target JSON)
├── userland/                   # Workspace independiente Ring 3 (`libos/`, `init/`, `hello/`, `linker.ld`)
└── docs/
    ├── ARCHITECTURE.md         # Diseño técnico, mapa de memoria/HW, concurrencia e inventario `unsafe`
    └── CHANGELOG.md            # Historial cronológico por fase aprobada
```

---

## Documentación

- [Arquitectura técnica y contrato ABI](docs/ARCHITECTURE.md)
- [Historial de cambios (Changelog)](docs/CHANGELOG.md)
