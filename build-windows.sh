#!/bin/sh
# Builds the Windows program on Linux. Needs the mingw-w64 compiler. `rustup target add x86_64-pc-windows-gnu` lets you
# drop RUSTC_BOOTSTRAP and -Zbuild-std; without it, Rust's own library is built from source (rustup component add rust-src).
cd "$(dirname "$0")" && RUSTC_BOOTSTRAP=1 CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="-Clink-args=-static-libgcc" \
  cargo build --release -p rustyaudiobooks-app --features desktop --bin RustyAudiobooks --target x86_64-pc-windows-gnu -Zbuild-std=std,panic_abort "$@"
