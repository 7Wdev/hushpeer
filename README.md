<p align="center">
  <img src="assets/logo.png" alt="Hushpeer Logo" width="140" />
</p>

# Hushpeer — Unified Multiplatform Material 3 Expressive GPU Chat

A single unified Rust UI built with **GPUI**, **Longbridge `gpui-kit`**, and **`gpui-kit-material`** (Material 3 Expressive), targeting **Windows, Linux, Android, macOS, and iOS**.

## Architecture
- `crates/hushpeer-core`: Pure-Rust `TextArena` (zero per-message heap allocation), 24-byte `CompactMessage`, `O(log N)` `PrefixHeightIndex` virtualizer, sub-2 ms full-text search, and `HUSH02` CRC32 binary persistence.
- `crates/hushpeer-ui`: Unified Material 3 Expressive UI featuring adaptive layouts (`NavigationBar` on mobile `<640px`, `NavigationRail` + multi-pane on tablet/desktop), morphing 35-shape `MaterialShape` header constellations, chained member-tinted bubbles, floating Material 3 Expressive message toolbar & live voice waveform recorder, 20 `md3.io` presets, and heavy display typography callouts (`NICE`, `3D Extrude`, `Wave`).
- `crates/hushpeer-desktop`: Native GPU desktop runner (Windows, Linux, macOS) with embedded Windows app icon (`assets/hushpeer.ico`).
- `crates/hushpeer-mobile` + `android/` + `ios/`: Native mobile runner (`arm64-v8a` Vulkan via `GpuiInputActivity`/`GpuiActivity` on Android, Metal/UIKit via `AppDelegate.swift` + XcodeGen on iOS).

## Quick Commands
- **Tests & 100k Benchmark**: `cargo test -p hushpeer-core --release -- --nocapture`
- **Windows Release**: `.\scripts\build-windows.ps1` (or `cargo run --release -p hushpeer-desktop`)
- **Android Build**: `.\scripts\build-android.ps1`
- **Linux Release**: `./scripts/build-linux.sh`
- **macOS & iOS**: `./scripts/build-apple.sh`
