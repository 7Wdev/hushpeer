#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
cargo build --release -p hushpeer-desktop
ls -lh target/release/hushpeer-desktop
