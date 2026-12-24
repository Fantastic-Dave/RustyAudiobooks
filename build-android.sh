#!/bin/sh
. /home/claude/atc/env.sh
cd /home/claude/foredge && cargo build --release -p rustyaudiobooks-app --lib --target aarch64-linux-android -Zbuild-std=std,panic_abort "$@"
