.PHONY: all userland build clippy bootimage disk dist test run run-qcow2 clean

BOOTIMAGE := target/x86_64-rust_kernel/debug/bootimage-rust_kernel.bin
DISK_IMG := target/disk.img
DIST_DIR := target/dist
QCOW2_IMG := $(DIST_DIR)/vibe-kernel-rs.qcow2

all: build

userland:
	cd userland && cargo build --release

build: userland
	cargo build --workspace

clippy:
	cd userland && cargo clippy -- -D warnings
	cargo clippy -p abi -- -D warnings
	cargo clippy --tests -- -D warnings

bootimage: userland
	cargo bootimage --manifest-path kernel/Cargo.toml

disk:
	@if [ ! -f "$(DISK_IMG)" ]; then \
		mkdir -p target && dd if=/dev/zero of="$(DISK_IMG)" bs=512 count=2048 status=none; \
		echo "Created persistent data disk: $(DISK_IMG) (1 MiB)"; \
	fi

dist: bootimage
	./scripts/mkdist.sh "$(BOOTIMAGE)" "$(DIST_DIR)"

test: userland
	cargo test

run: bootimage disk
	qemu-system-x86_64 \
		-drive format=raw,file="$(BOOTIMAGE)",index=0,media=disk \
		-drive format=raw,file="$(DISK_IMG)",index=1,media=disk \
		-serial stdio

run-qcow2: dist disk
	qemu-system-x86_64 \
		-drive format=qcow2,file="$(QCOW2_IMG)",index=0,media=disk \
		-drive format=raw,file="$(DISK_IMG)",index=1,media=disk \
		-serial stdio

clean:
	cargo clean
	cd userland && cargo clean
