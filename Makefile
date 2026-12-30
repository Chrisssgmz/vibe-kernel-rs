.PHONY: all userland build clippy bootimage test run clean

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

test: userland
	cargo test

run: userland
	cargo run

clean:
	cargo clean
	cd userland && cargo clean
