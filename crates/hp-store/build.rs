//! Build guard (M1a spec §2.6): OpenSSL must be built with its assembly on x86-64 MSVC.
//!
//! `openssl-src` (vendored OpenSSL under rusqlite's `bundled-sqlcipher-vendored-openssl`) adds
//! `no-asm` on MSVC targets when NASM is not ready, silently: OpenSSL then uses its table-based C
//! AES, which is slower and not constant-time. This script repeats exactly openssl-src's decision
//! (`OPENSSL_RUST_USE_NASM` = `1` / `0`, otherwise `cmd /C where nasm`) and fails the build when
//! the answer is "no". Both build scripts see the same environment, so they agree. Linux and
//! Android builds of openssl-src never add `no-asm`.

use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=OPENSSL_RUST_USE_NASM");
    println!("cargo:rerun-if-env-changed=PATH");
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if env != "msvc" || arch != "x86_64" {
        return;
    }
    let ready = match std::env::var("OPENSSL_RUST_USE_NASM").ok().as_deref() {
        Some("1") => true,
        Some("0") => false,
        _ => Command::new("cmd").args(["/C", "where nasm"]).output().map(|o| o.status.success()).unwrap_or(false),
    };
    if !ready {
        panic!(
            "hp-store: NASM is not available, so the vendored OpenSSL would be built with `no-asm` \
             (table-based AES, not constant-time). Install NASM (`winget install NASM.NASM`) and \
             put `C:\\Program Files\\NASM` on PATH; see docs/HANDOFF.md, \"Setting up on another machine\"."
        );
    }
}
