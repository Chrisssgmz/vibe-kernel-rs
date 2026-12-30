#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -ne 2 ]; then
    echo "Usage: $0 <bootimage.bin> <output_dir>" >&2
    exit 1
fi

BOOTIMAGE="$1"
OUT_DIR="$2"

if [ ! -f "$BOOTIMAGE" ]; then
    echo "Error: bootimage not found at '$BOOTIMAGE'" >&2
    exit 1
fi

if ! command -v qemu-img >/dev/null 2>&1; then
    echo "Error: qemu-img is required to generate .qcow2 and .vdi images" >&2
    exit 1
fi

mkdir -p "$OUT_DIR"

RAW_IMG="$OUT_DIR/vibe-kernel-rs.img"
QCOW2_IMG="$OUT_DIR/vibe-kernel-rs.qcow2"
VDI_IMG="$OUT_DIR/vibe-kernel-rs.vdi"

cp "$BOOTIMAGE" "$RAW_IMG"
rm -f "$QCOW2_IMG" "$VDI_IMG"

qemu-img convert -f raw -O qcow2 -c "$RAW_IMG" "$QCOW2_IMG"
qemu-img convert -f raw -O vdi "$RAW_IMG" "$VDI_IMG"

echo "Generated distributable bootable images in $OUT_DIR:"
ls -lh "$RAW_IMG" "$QCOW2_IMG" "$VDI_IMG"
