//! Build guard (M1a spec §0.2; docs/spikes/libcrux-check.md, addendum): on aarch64 the whole
//! build must have libcrux's NEON code disabled, so libcrux's multiplexing entry points (the
//! incremental ML-KEM API has no other) can only reach the portable implementation. Cargo gives
//! every build script of one build the same environment, so what this script sees is what
//! libcrux's build scripts see. The workspace sets the variable in `.cargo/config.toml`.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=LIBCRUX_DISABLE_SIMD128");
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let disabled = std::env::var("LIBCRUX_DISABLE_SIMD128").map(|v| v == "1").unwrap_or(false);
    if arch == "aarch64" && !disabled {
        panic!(
            "hp-crypto: aarch64 builds require LIBCRUX_DISABLE_SIMD128=1 (set in .cargo/config.toml) \
             so that libcrux's unverified NEON code is not compiled in"
        );
    }
}
