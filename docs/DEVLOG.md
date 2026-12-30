# Bitácora de Desarrollo (`rust-kernel`)

Registro detallado del proceso de desarrollo, metodología y avance fase por fase del kernel bare-metal en Rust (`x86_64`).

> **Estado actual:** **Etapa 1 (Solo Kernel — Ring 0) 100 % COMPLETADA y APROBADA** (Fases 1 a 6 cerradas con **10/10 suites de pruebas en QEMU**, incluyendo ejecución real en Ring 3 y `syscall`/`sysretq` sobre la frontera `abi/`). Listo para iniciar la **Etapa 2 (Sistema Operativo / Userland en Ring 3)**.

---

## Flujo de Desarrollo (Pipeline de 3 Niveles)

El desarrollo de cada fase sigue un flujo iterativo estructurado mediante skills locales en `.agents/skills/`:

```text
  Petición / Fase del Roadmap
              │
              ▼
┌──────────────────────────────┐
│ Nivel 1: os-architect        │ ◄── Reporte de fallo de diseño / bloqueo
│ Diseña y genera Spec técnica │     (lee docs/ARCHITECTURE.md)
└─────────────┬────────────────┘
              │ Especificación Técnica
              ▼
┌──────────────────────────────┐
│ Nivel 2: os-builder          │ ◄── Reporte de fallo de código
│ Implementa código #![no_std] │     (fiel a la Spec, sin rediseñar)
└─────────────┬────────────────┘
              │ Código + Resumen de Implementación
              ▼
┌──────────────────────────────┐
│ Nivel 3: os-reviewer         │
│ Audita, testea y valida QEMU │
└─────────────┬────────────────┘
              │ Aprobado
              ▼
  Actualiza docs/ARCHITECTURE.md
  y docs/CHANGELOG.md → Fin de ciclo
```

| Nivel | Skill | Responsabilidad principal |
| :--- | :--- | :--- |
| **Nivel 1** | [`os-architect`](../.agents/skills/os-architect/SKILL.md) | Diseñar la arquitectura, contratos y fronteras `unsafe` sin escribir implementación final. |
| **Nivel 2** | [`os-builder`](../.agents/skills/os-builder/SKILL.md) | Implementar fielmente la especificación en Rust `#![no_std]` y autoverificar compilación e higiene `unsafe`. |
| **Nivel 3** | [`os-reviewer`](../.agents/skills/os-reviewer/SKILL.md) | Auditar código y seguridad, ejecutar pruebas/QEMU y actualizar [`ARCHITECTURE.md`](ARCHITECTURE.md) y [`CHANGELOG.md`](CHANGELOG.md) al aprobar. |

---

## Tablero de Fases (Etapa 1 — Solo Kernel)

| Fase | Nombre | Alcance resumido | Estado |
| :--- | :--- | :--- | :--- |
| **Fase 1** | Entorno Bare-Metal y Arranque (Boot) | Toolchain `nightly`, `build-std`, target JSON `x86_64`, `bootloader 0.9` + `bootimage`, drivers VGA (`0xb8000`) y UART (`0x3F8`), `#[panic_handler]` y framework de tests automáticos en QEMU. | ✅ Completada |
| **Fase 2** | CPU, Interrupciones y Hardware Básico | GDT, TSS (IST 20 KiB), IDT (*Breakpoint*, *Invalid Opcode*, *Double Fault*, *Page Fault*), Dual PIC 8259 con enmascaramiento, PIT (`100 Hz`) y teclado PS/2. | ✅ Completada |
| **Fase 3** | Gestión de Memoria | Mapa de memoria (`BootInfo` + `map_physical_memory`), paginación de 4 niveles (`OffsetPageTable`), *frame allocator* (`BootInfoFrameAllocator`) y *heap allocator* (`FixedSizeBlockAllocator`, `100 KiB`, `alloc`). | ✅ Completada |
| **Fase 4** | Multitarea y Planificación | Tareas asíncronas de kernel (`Task`, `Executor` con `Wake` y `enable_and_hlt`), `yield_now()`, `timer::sleep_ticks(u64)` y desacoplamiento *lock-free* de IRQ 1 (`ScancodeStream`). | ✅ Completada |
| **Fase 5** | Drivers Base y Almacenamiento | Abstracciones `BlockDevice`, `CharDevice` y `FileSystem`, driver real ATA PIO LBA28 (`0x1F0`/`0x3F6`, modo `[RO]`), `RamDisk` y VFS mínimo `RamFs`. | ✅ Completada |
| **Fase 6** | Transición a Ring 3 y ABI de Syscalls | Crate compartido `abi/` (v1, 0 deps, 0 `unsafe`), GDT/TSS Ring 3, paginación `USER_ACCESSIBLE`, MSRs `EFER`/`STAR`/`LSTAR`/`SFMASK` (`syscall`/`sysretq`), validación defensiva en 4 niveles y ejecución real en Ring 3. | ✅ Completada |

---

## Registro Cronológico

### 2026-12-30 — Preparación inicial
- Conversión e instalación del pipeline de 3 niveles (`os-architect`, `os-builder`, `os-reviewer`) en `.agents/skills/`.
- Creación de la bitácora base de seguimiento del roadmap.

### 2026-12-30 — Fase 1 completada: Entorno Bare-Metal y Arranque (Boot)
- Configuración de Rust `nightly` (`edition = "2024"`), target JSON `x86_64-rust_kernel.json` (sin *red zone*, sin SIMD/FP, `softfloat`, `rust-lld`) y `build-std` para `core` y `compiler_builtins`.
- Integración de `bootloader 0.9` + `bootimage`, arranque en 64 bits (*Long Mode*) y verificación real en QEMU sin *triple fault*.
- Implementación de drivers seguros para VGA (`0xb8000`), puerto serie UART (`0x3F8`) y `isa-debug-exit` (`0xf4`), todos encapsulando `unsafe` con invariantes `// SAFETY:` y `without_interrupts`.
- Configuración de `#[panic_handler]` y `custom_test_frameworks` con 4 suites aprobadas en QEMU (`lib`, `main`, `basic_boot`, `should_panic`).
- Creación de [`ARCHITECTURE.md`](ARCHITECTURE.md) y [`CHANGELOG.md`](CHANGELOG.md).

### 2026-12-30 — Fase 2 completada: CPU, Interrupciones y Hardware Básico
- Implementación de GDT y TSS (`gdt.rs`) con pila de emergencia IST[0] de 20 KiB alineada a 16 bytes (compatible con Rust Edition 2024).
- Implementación de IDT (`interrupts.rs`) cubriendo *Breakpoint*, *Invalid Opcode*, *Double Fault* (sobre IST[0]) y *Page Fault* (leyendo `CR2`), junto con el controlador Dual PIC 8259 (vectores 32..47) y control de máscaras de IRQ (`set_irq_mask`).
- Implementación de drivers iniciales para PIT 8253/8254 (`100 Hz`, contador atómico `AtomicU64`) y teclado PS/2 (`0x60` con `pc-keyboard`).
- Verificación completa en QEMU: 6/6 suites de test aprobadas (incluyendo `stack_overflow` y `hardware_interrupts`) e inyección real de teclas PS/2 en la imagen de producción.

### 2026-12-30 — Reestructuración a Cargo Workspace aislado (`kernel/`) y separación Ring 0 / Ring 3
- Definición formal en [`ARCHITECTURE.md`](ARCHITECTURE.md) de dos etapas independientes (Etapa 1: Solo Kernel Ring 0; Etapa 2: Userland Ring 3) conectadas exclusivamente por una ABI de *syscalls* (`syscall`/`sysretq`) vía crate `abi/`.
- Migración completa del kernel al subdirectorio `kernel/` bajo un Cargo Workspace raíz (`default-members = ["kernel"]`, `exclude = ["userland"]`), manteniendo 6/6 suites de pruebas y arranque PS/2 en QEMU sin regresiones.

### 2026-12-30 — Fase 3 completada: Gestión de Memoria (Paginación, Frame Allocator y Heap)
- Activación de `map_physical_memory` en `bootloader 0.9` y `"alloc"` en `build-std`, recibiendo `BootInfo` en `_start` (compatible con Edition 2024).
- Implementación de paginación de 4 niveles (`OffsetPageTable`) y `BootInfoFrameAllocator` en `kernel/src/memory.rs`.
- Implementación de heap virtual de `100 KiB` (`0x_4444_4444_0000`) y `#[global_allocator]` propio (`FixedSizeBlockAllocator` con *fallback* y protección `without_interrupts`) en `kernel/src/allocator.rs` y `kernel/src/allocator/fixed_size_block.rs`.
- Verificación completa en QEMU: 7/7 suites aprobadas (incluyendo 6/6 tests en `kernel/tests/heap_allocation.rs`) y arranque de producción con teclado PS/2 validado.

### 2026-12-30 — Fase 4 completada: Multitarea Cooperativa y Planificación en Ring 0
- Implementación del subsistema `kernel/src/task/` (100 % Rust seguro, 0 `unsafe`): `TaskId`, `Task`, `yield_now()` y `Executor` basado en `alloc::task::Wake`, `ArrayQueue` y suspensión atómica `enable_and_hlt()`.
- Desacoplamiento *lock-free* de IRQ 1 en `kernel/src/keyboard.rs` (`ArrayQueue<u8>` + `AtomicWaker` + `ScancodeStream` + `print_keypresses()`) y temporizador asíncrono multi-tarea `timer::sleep_ticks(u64)` en `kernel/src/timer.rs`.
- Verificación completa en QEMU: 8/8 suites aprobadas (incluyendo 3/3 en `kernel/tests/multitasking.rs`) y flujo en vivo IRQ 1 → `Executor` → VGA/COM1 validado en la imagen de producción.

### 2026-12-30 — Fase 5 completada: Drivers Base y Almacenamiento en Ring 0
- Implementación de `kernel/src/storage/` (`BlockDevice`, `RamDisk` 100 % seguro y driver real ATA PIO LBA28 sobre `0x1F0..=0x1F7`/`0x3F6` con protección `[RO]` y *timeouts* acotados) sin dependencias externas nuevas.
- Implementación de `kernel/src/vfs/` (`FileSystem`, `RamFs` jerárquico 100 % seguro y `CharDevice` con `SerialConsole`/`VgaConsole`).
- Verificación completa en QEMU: 9/9 suites aprobadas (incluyendo lectura real del MBR `[0x55, 0xAA]` en `storage_vfs.rs`) y arranque de producción detectando `ATA PIO 'QEMU HARDDISK'` + `Executor` PS/2.

### 2026-12-30 — Fase 6 completada (Cierre de Etapa 1): Transición a Ring 3 y ABI de Syscalls
- Creación del crate frontera `abi/` (`#![no_std]`, 0 dependencias, 0 `unsafe`) con `ABI_VERSION = 1`, `SyscallNumber`, `Errno` y límites del espacio de usuario.
- Extensión de `kernel/src/gdt.rs` (orden estricto `STAR` + `RSP0` en TSS), `kernel/src/interrupts.rs` (`#GP`) y `kernel/src/memory.rs` (`map_user_page` e `is_user_readable` en 4 niveles).
- Implementación de `kernel/src/syscall.rs` (`EFER`/`STAR`/`LSTAR`/`SFMASK`, `syscall_entry` en `naked_asm!`, validación defensiva y despacho ABI v1) y `kernel/src/usermode.rs` (`iretq` hacia Ring 3 y retorno por `Exit`).
- Verificación completa en QEMU: **10/10 suites aprobadas**, incluyendo ejecución real de código x86_64 en **Ring 3 (`CPL == 3`)** invocando `syscall`/`sysretq` en `kernel/tests/usermode_syscalls.rs` y arranque de producción validado. **Etapa 1 del Kernel cerrada.**
