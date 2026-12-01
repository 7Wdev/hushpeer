#!/bin/bash
# Builds hp-cli for the phone (aarch64-linux-android) in WSL, from a copy of the working tree.
# Usage (in WSL): tools/phone/android-build.sh <output path> [--no-refusal-signal]
#   --no-refusal-signal: the copy's `m4_refusal_signal` is set to false (M4 before/after run);
#   the Windows working tree is never edited.
# Needs: ~/android-ndk-r28c, rustup target aarch64-linux-android.
set -e
OUT="$1"
[ -n "$OUT" ] || { echo "usage: $0 <output path> [--no-refusal-signal]"; exit 2; }
source ~/.cargo/env
SRC=$(cd "$(dirname "$0")/../.." && pwd)
DST=~/hp-android-build
rsync -a --delete --exclude target --exclude .git --exclude corpus --exclude artifacts --exclude reference "$SRC"/ "$DST"/
cd "$DST"
if [ "$2" = "--no-refusal-signal" ]; then
  sed -i 's/            m4_refusal_signal: true,/            m4_refusal_signal: false,/' crates/hp-route/src/params.rs
  sed -i 's/        assert!(p.m4_refusal_signal, /        assert!(!p.m4_refusal_signal, /' crates/hp-route/src/params.rs
  grep -q "m4_refusal_signal: false" crates/hp-route/src/params.rs || { echo "patch failed"; exit 1; }
fi
B=~/android-ndk-r28c/toolchains/llvm/prebuilt/linux-x86_64/bin
export ANDROID_NDK_ROOT=~/android-ndk-r28c
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=$B/aarch64-linux-android35-clang
export CC_aarch64_linux_android=$B/aarch64-linux-android35-clang
export AR_aarch64_linux_android=$B/llvm-ar
export RANLIB_aarch64_linux_android=$B/llvm-ranlib
export PATH=$B:/usr/local/bin:/usr/bin:/bin:$HOME/.cargo/bin
cargo build --release --target aarch64-linux-android -p hp-cli 2>&1 | grep -E "^error" -A12 | head -40
cargo build --release --target aarch64-linux-android -p hp-cli 2>&1 | tail -1
cp target/aarch64-linux-android/release/hp-cli "$OUT"
ls -l "$OUT"
