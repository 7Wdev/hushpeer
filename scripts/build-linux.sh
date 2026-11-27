#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
cargo build --release -p pulse-desktop
ls -lh target/release/pulse-desktop
