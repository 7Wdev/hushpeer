# Spike S7: HQC and SLH-DSA (throw-away)

Brief: `docs/briefs/S7-pq-diversity.md`. Results: `docs/spikes/pq-diversity.md`. Outside the workspace; adds nothing to any `hp-*` crate.

- `src/main.rs`: sizes and median timings for:
  - HQC-128/192/256 (`hqc-kem` 0.1.0-rc.0);
  - SLH-DSA SHA2/SHAKE-128s/f, both `fips205` 0.5.0 and RustCrypto `slh-dsa` 0.2.0-rc.5;
  - libcrux 0.0.12 ML-KEM-768 and ML-DSA-65 as the baseline, on the same machine.
- `costs.py`: the Hushpeer size model (`python -I costs.py`; output in `costs-output.txt`).
- `pc-run1.txt`, `pc-run2.txt`: two desktop runs.

## PC

```
cargo build --release
./target/release/pq-diversity        # about 2 min; --quick for a short run
```

## Phone (Galaxy S25 Ultra, core 7): run on 2026-12-01, results in `phone-cpu7-run{1,2}.txt`

Build with NEON off, as Hushpeer does, so that the baseline is libcrux's portable code. NDK paths are those of `CLAUDE.md`.

```
N='C:\AndroidSdk\ndk\28.2.13676358\toolchains\llvm\prebuilt\windows-x86_64\bin'
export LIBCRUX_DISABLE_SIMD128=1 CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$N\aarch64-linux-android35-clang.cmd" \
  CC_aarch64_linux_android="$N\aarch64-linux-android35-clang.cmd" AR_aarch64_linux_android="$N\llvm-ar.exe"
cargo build --release --target aarch64-linux-android
export MSYS_NO_PATHCONV=1
adb -d push target/aarch64-linux-android/release/pq-diversity /data/local/tmp/pq-diversity
adb -d shell 'chmod 755 /data/local/tmp/pq-diversity && taskset 80 /data/local/tmp/pq-diversity' > phone-cpu7-run1.txt
adb -d shell 'taskset 80 /data/local/tmp/pq-diversity' > phone-cpu7-run2.txt
adb -d shell 'rm /data/local/tmp/pq-diversity'       # clean up
```

`taskset 80` pins to cpu7. Run only after checking `.live/status.log` that the implementor is not using the phone.

## Official HQC KATs (§8.4 of the result)

Not stored here (19 MB). Fetch and check:

```
P='https://gitlab.com/api/v4/projects/pqc-hqc%2Fhqc/repository/files'
for i in 1 3 5; do
  curl -sS "$P/kats%2Fref%2Fhqc-$i%2FPQCkemKAT_32.rsp/raw?ref=v5.1.0" -o v5.1.0-hqc-$i.rsp
done
# v5.0.0: PQCkemKAT_2321 / _4602 / _7333 (levels 1 / 3 / 5), ref=v5.0.0
sha256sum *.rsp      # compare with docs/spikes/pq-diversity.md §8.4
```
