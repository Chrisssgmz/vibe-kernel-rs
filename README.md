# Rust Kernel (`x86_64` Bare-Metal)

Kernel bare-metal `#![no_std]` / `#![no_main]` escrito en **Rust (Edition 2024)** para arquitectura `x86_64`, diseñado con separación estricta entre el **Kernel privilegiado (Ring 0)** y el futuro **Userland / Sistema Operativo (Ring 3)** mediante una frontera única basada en una **ABI de Syscalls** (`abi/`).

> **Estado:** **Etapa 1 (Kernel Ring 0) completada** — Fases 1 a 6 operativas y verificadas en QEMU (**10/10 suites de pruebas**). Listo para construir **Userland (Etapa 2)** sobre `abi/`.

---

## Características Implementadas (Etapa 1 — Ring 0)

- **Arranque Bare-Metal `x86_64`:** target JSON personalizado (`kernel/x86_64-rust_kernel.json`) sin *red zone*, sin SIMD/punto flotante (`softfloat`), `build-std` (`core`, `compiler_builtins`, `alloc`) y `bootloader 0.9` + `bootimage`.
- **CPU, Excepciones e Interrupciones:**
  - GDT configurada con el orden estricto del MSR `STAR` (`kernel_code`, `kernel_data`, `user_data`, `user_code`, `tss`) y TSS con pilas dedicadas de 20 KiB (`IST[0]` para `#DF` y `RSP0` para retorno desde Ring 3).
  - IDT con manejadores para `#BP`, `#UD`, `#DF` (IST), `#GP` y `#PF` (`CR2`).
  - Controlador Dual PIC 8259 remapeado a vectores `32..47` con control dinámico de máscaras de IRQ.
- **Gestión de Memoria:**
  - Paginación de 4 niveles (`OffsetPageTable`), `BootInfoFrameAllocator` sobre el mapa E820 del bootloader, mapeo de páginas `USER_ACCESSIBLE` y validador *read-only* de permisos en los 4 niveles (`is_user_readable`).
  - Heap virtual del kernel (`100 KiB` en `0x_4444_4444_0000`) con `#[global_allocator]` propio (`FixedSizeBlockAllocator` + *fallback* y protección `without_interrupts`).
- **Multitarea Cooperativa (`async/await`):**
  - `Executor` 100 % Rust seguro (`alloc::task::Wake`, `ArrayQueue`, suspensión atómica `enable_and_hlt`), `yield_now()` y temporizador asíncrono multi-tarea `timer::sleep_ticks(u64)` sobre PIT `100 Hz`.
  - Teclado PS/2 (`0x60`) desacoplado de IRQ 1 mediante cola *lock-free* y `ScancodeStream`.
- **Almacenamiento y VFS Mínimo:**
  - Traits `BlockDevice`, `CharDevice` (`SerialConsole`, `VgaConsole`) y `FileSystem`.
  - Driver real **ATA PIO LBA28** (`0x1F0..=0x1F7`, `0x3F6`) con modo `[RO]` protector para el disco de arranque, `RamDisk` y `RamFs` jerárquico en memoria (0 `unsafe`).
- **Transición a Ring 3 y ABI de Syscalls (`abi/`):**
  - Crate `#![no_std]` compartido [`abi/`](abi/src/lib.rs) sin dependencias externas y con **0 `unsafe`** (`ABI_VERSION = 1`, `SyscallNumber`, `Errno`, límites de espacio de usuario).
  - Entrada/salida `syscall`/`sysretq` (`EFER.SCE`, `STAR`, `LSTAR`, `SFMASK`), pila de syscalls dedicada, validación defensiva de punteros de usuario y transición real Ring 0 ↔ Ring 3 (`iretq` / `Exit`).

---

## Arquitectura (Separación Ring 0 ↔ Ring 3)

```text
┌───────────────────────────────────────────────────────┐
│  Etapa 2 (Futura): userland/ (Ring 3 / Repo externo)  │
│  Runtime, libos, servicios, shell — sin acceso a HW   │
└──────────────────────────┬────────────────────────────┘
                           │ Única frontera permitida
                           ▼
┌───────────────────────────────────────────────────────┐
│  abi/ (#![no_std], 0 dependencias, 0 unsafe)          │
│  SyscallNumber, Errno, ABI_VERSION, límites Ring 3    │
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

## Requisitos

- **Rust `nightly`** con componentes `rust-src`, `llvm-tools` y `clippy` (gestionados automáticamente por [`rust-toolchain.toml`](rust-toolchain.toml)).
- **`bootimage`**:
  ```bash
  cargo install bootimage
  ```
- **`qemu-system-x86_64`** (emulador QEMU para ejecución y pruebas).

---

## Inicio Rápido

```bash
# Compilar workspace completo (abi + kernel)
cargo build --workspace

# Análisis estático sin warnings
cargo clippy -p abi
cargo clippy --tests

# Generar la imagen arrancable (.bin)
cargo bootimage --manifest-path kernel/Cargo.toml

# Ejecutar las 10 suites de pruebas automáticas en QEMU headless
cargo test

# Arrancar el kernel en QEMU (ventana VGA + logs por puerto serie en terminal)
cargo run
```

> Todo se ejecuta dentro de **QEMU** de forma aislada; no modifica discos ni el arranque del sistema anfitrión.

---

## Estructura del Repositorio

```text
rust-kernel/
├── Cargo.toml                  # Cargo Workspace (`members = ["abi", "kernel"]`, `exclude = ["userland"]`)
├── rust-toolchain.toml         # Toolchain Rust nightly y componentes requeridos
├── .cargo/config.toml          # `build-std`, `json-target-spec`, target bare-metal y `bootimage runner`
├── abi/                        # Contrato compartido Ring 0 ↔ Ring 3 (`#![no_std]`, 0 deps, 0 `unsafe`)
├── kernel/                     # Kernel bare-metal Ring 0 (`rust_kernel`)
│   ├── Cargo.toml
│   ├── x86_64-rust_kernel.json # Target personalizado x86_64 (sin red zone ni SIMD/FP)
│   ├── src/                    # gdt, interrupts, memory, allocator, task, storage, vfs, syscall, usermode, drivers
│   └── tests/                  # 8 binarios de integración + 2 unitarios en QEMU (10 suites totales)
└── docs/
    ├── ARCHITECTURE.md         # Arquitectura detallada, mapa de memoria/puertos e inventario `unsafe`
    ├── CHANGELOG.md            # Historial de cambios por fase aprobada
    └── DEVLOG.md               # Bitácora cronológica y flujo de desarrollo
```

---

## Documentación

- [Arquitectura del sistema y contrato ABI](docs/ARCHITECTURE.md)
- [Historial de cambios (Changelog)](docs/CHANGELOG.md)
- [Bitácora del proceso de desarrollo](docs/DEVLOG.md)
