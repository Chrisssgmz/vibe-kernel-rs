# Rust Kernel (`x86_64` Bare-Metal)

Kernel bare-metal `#![no_std]` / `#![no_main]` escrito en **Rust (Edition 2024)** para `x86_64`, diseñado con separación estricta entre el **Kernel privilegiado (Ring 0)** y el futuro **Userland / Sistema Operativo (Ring 3)** mediante una frontera única definida en [`abi/`](abi/src/lib.rs).

> **Estado:** **Etapa 1 (Kernel Ring 0) completada** — 6 fases operativas, 0 warnings y **10/10 suites de pruebas en QEMU** (incluyendo ejecución real en Ring 3 y `syscall`/`sysretq`). Listo para iniciar la **Etapa 2 (Userland)** sobre `abi/`.

---

## Arquitectura General

```text
┌───────────────────────────────────────────────────────┐
│  Etapa 2 (Futura): userland/ (Ring 3 o repo externo)  │
│  Runtime, libos, servicios y shell — sin acceso a HW  │
└──────────────────────────┬────────────────────────────┘
                           │ Única frontera permitida
                           ▼
┌───────────────────────────────────────────────────────┐
│  abi/ (#![no_std], 0 dependencias, 0 unsafe)          │
│  SyscallNumber · Errno · ABI_VERSION · límites Ring 3 │
└──────────────────────────┬────────────────────────────┘
                           │ syscall / sysretq (x86_64)
                           ▼
┌───────────────────────────────────────────────────────┐
│  Etapa 1 (Completada): kernel/ (Ring 0 Bare-Metal)    │
│  GDT/TSS · IDT/PIC · Paginación/Heap · Executor ·     │
│  PIT · PS/2 · ATA PIO · VFS RamFs · Syscalls/Ring 3   │
└───────────────────────────────────────────────────────┘
```

---

## Capacidades del Kernel (Etapa 1)

- **Arranque Bare-Metal:** target JSON `x86_64` sin *red zone* ni SIMD/FP (`softfloat`), `build-std` (`core`, `compiler_builtins`, `alloc`) y `bootloader 0.9` + `bootimage`.
- **CPU e Interrupciones:** GDT ordenada para `STAR` (`0x08`/`0x10`/`0x1B`/`0x23`/`0x28`), TSS (`IST[0]` + `RSP0`), IDT (`#BP`, `#UD`, `#DF`, `#GP`, `#PF`), Dual PIC 8259 con control de máscaras, PIT (`100 Hz`) y teclado PS/2 (`0x60`).
- **Memoria:** paginación de 4 niveles (`OffsetPageTable`), `BootInfoFrameAllocator` O(1), mapeo `USER_ACCESSIBLE`, validador *read-only* de punteros de usuario y heap de `100 KiB` (`FixedSizeBlockAllocator` + *fallback*).
- **Multitarea (`async/await`):** `Executor` cooperativo 100 % seguro (`enable_and_hlt`), `yield_now()`, `timer::sleep_ticks(u64)` y desacoplamiento *lock-free* de IRQ 1 (`ScancodeStream`).
- **Almacenamiento y VFS:** traits `BlockDevice`, `CharDevice` y `FileSystem`; driver real ATA PIO LBA28 (`[RO]`), `RamDisk` y `RamFs` jerárquico (0 `unsafe`).
- **Ring 3 y Syscalls:** transición vía `iretq`, entrada/salida `syscall`/`sysretq` (`EFER`/`STAR`/`LSTAR`/`SFMASK`) y validación defensiva en 4 niveles antes de leer buffers de usuario.

---

## Requisitos e Inicio Rápido

Requisitos: **Rust `nightly`** (`rust-src`, `llvm-tools`, `clippy`, gestionados por [`rust-toolchain.toml`](rust-toolchain.toml)), **`bootimage`** (`cargo install bootimage`) y **`qemu-system-x86_64`**.

```bash
# Compilar workspace (abi + kernel)
cargo build --workspace

# Análisis estático (0 warnings)
cargo clippy -p abi
cargo clippy --tests

# Generar imagen arrancable (.bin)
cargo bootimage --manifest-path kernel/Cargo.toml

# Ejecutar las 10 suites de pruebas en QEMU headless
cargo test

# Arrancar el kernel en QEMU (ventana VGA + puerto serie en terminal)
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
├── kernel/                     # Kernel bare-metal Ring 0 (`src/`, `tests/`, target JSON)
└── docs/
    ├── ARCHITECTURE.md         # Diseño técnico, mapa de memoria/HW, concurrencia e inventario `unsafe`
    └── CHANGELOG.md            # Historial cronológico por fase aprobada
```

---

## Documentación

- [Arquitectura técnica y contrato ABI](docs/ARCHITECTURE.md)
- [Historial de cambios (Changelog)](docs/CHANGELOG.md)
