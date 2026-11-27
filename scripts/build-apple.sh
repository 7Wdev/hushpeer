#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
echo "Building macOS universal/native release..."
cargo build --release -p hushpeer-desktop

echo "Building iOS arm64 static library..."
rustup target add aarch64-apple-ios aarch64-apple-ios-sim || true
cargo build -p hushpeer-mobile --lib --target aarch64-apple-ios --release

if command -v xcodegen >/dev/null 2>&1; then
  (cd ios && xcodegen generate --spec project.yml)
fi
