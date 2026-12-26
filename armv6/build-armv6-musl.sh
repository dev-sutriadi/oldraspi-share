#!/bin/sh
# Cross-build a static ARMv6 (Raspberry Pi 1) musl binary with the linker that comes with Rust.
# Needs: rustup target add arm-unknown-linux-musleabihf
set -eu
export CARGO_TARGET_ARM_UNKNOWN_LINUX_MUSLEABIHF_LINKER=rust-lld
export CARGO_TARGET_ARM_UNKNOWN_LINUX_MUSLEABIHF_RUSTFLAGS="-C target-cpu=arm1176jzf-s"
cargo build --locked --release --target arm-unknown-linux-musleabihf "$@"
