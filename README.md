# vibe-kernel-rs

[![CI](https://github.com/Chrisssgmz/vibe-kernel-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/Chrisssgmz/vibe-kernel-rs/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/Rust-nightly%20%7C%20Edition%202024-orange?logo=rust)](rust-toolchain.toml)
[![Arch](https://img.shields.io/badge/arch-x86__64-blue)](kernel/x86_64-rust_kernel.json)
[![License: MIT](https://img.shields.io/badge/license-MIT-yellow.svg)](LICENSE)

Proyecto para construir desde cero un **sistema operativo propio con su kernel bare-metal `x86_64` en Rust (`#![no_std]`)**, aprendiendo cómo funcionan por dentro el arranque, la memoria virtual, las interrupciones, los procesos aislados, el espacio de usuario y el almacenamiento en disco.

El repositorio separa el **kernel privilegiado (Ring 0)** del **espacio de usuario (Ring 3)** mediante una interfaz de syscalls compartida (`abi/`), e incluye un shell interactivo (`/bin/sh`), pipelines entre procesos y un disco persistente montado en `/disk`.

---

## Requisitos

- **Rust `nightly`** (`rust-src`, `llvm-tools`, `clippy` — se instalan automáticamente vía [`rust-toolchain.toml`](rust-toolchain.toml))
- **`bootimage`** (`cargo install bootimage`)
- **`qemu-system-x86_64`** (y `qemu-img` si quieres generar imágenes `.qcow2` / `.vdi`)

## Uso rápido

```bash
make run        # Compila todo y arranca el sistema operativo en QEMU (con /disk persistente)
make test       # Ejecuta las 15 suites de pruebas automatizadas en QEMU
make clippy     # Linting estricto (-D warnings)
make dist       # Genera imágenes arrancables (.img, .qcow2, .vdi) en target/dist/
```

> Todo se ejecuta dentro de **QEMU**; no toca el sistema ni los discos de tu PC.

---

## Estructura del proyecto

```text
vibe-kernel-rs/
├── abi/          # Contrato de syscalls compartido entre kernel y userland (0 unsafe)
├── kernel/       # Kernel x86_64 bare-metal (Ring 0) y 15 suites de pruebas en QEMU
├── userland/     # Runtime libos y programas en Ring 3 (/bin/init, /bin/hello, /bin/upper, /bin/sh)
├── scripts/      # Empaquetado de imágenes arrancables (.img, .qcow2, .vdi)
├── docs/         # Arquitectura técnica detallada y changelog
└── Makefile      # Comandos de compilación, pruebas y ejecución
```

---

## Documentación

- [Arquitectura técnica](docs/ARCHITECTURE.md) — diseño interno, mapa de memoria, syscalls ABI v4 y fronteras `unsafe`
- [Historial de cambios](docs/CHANGELOG.md) — evolución paso a paso por fases

Distribuido bajo licencia [MIT](LICENSE).
