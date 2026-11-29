# Spike S5 — rusqlite with bundled SQLCipher

Date: 2026-11-29. Code: `spikes/sqlcipher-check/` (outside the workspace). Brief: `docs/briefs/M1-identity-store-session.md`, step 0.

## Result

**Builds and passes on all three targets**: `x86_64-pc-windows-msvc`, Linux (WSL, `x86_64-unknown-linux-gnu`) and `aarch64-linux-android` (run on the phone, core 7). On every target, open / write / reopen with the right key returns the data; reopening with a wrong key or with no key fails with `file is not a database`; the plaintext marker is absent from both the database file and the WAL; the file does not start with the SQLite magic.

**Windows needs two build tools that were not installed**: a native Windows Perl (Strawberry Perl) and NASM. Without Perl the build fails. Without NASM it succeeds but silently builds OpenSSL with `no-asm` (details below).

## What was built

| Item | Value |
|---|---|
| Crate | `rusqlite = "=0.43.0"`, feature `bundled-sqlcipher-vendored-openssl` |
| Pulled in | `libsqlite3-sys 0.40.0`, `sqlcipher-src 420.0.0+sqlcipher-4.20.0-sqlite-3.54.1-libtomcrypt-1.18.2`, `openssl-sys 0.9.118`, `openssl-src 300.6.1+3.6.3` |
| SQLCipher | 4.20.0 community, SQLite 3.54.1 |
| Crypto provider | **OpenSSL 3.6.3, compiled from source and linked statically** (`PRAGMA cipher_provider` = `openssl`) |
| Defaults reported | AES-256-CBC, HMAC-SHA512, 4096 B pages, `kdf_iter` 256000 (unused: the spike gives a raw 32-byte key, `PRAGMA key = "x'…'"`, so no PBKDF2 runs) |
| Settings used | `journal_mode = WAL` (confirmed), `secure_delete = ON` (confirmed), `synchronous = FULL` (SQLite default, reported) and `NORMAL` (for comparison) |

### Crypto backend

`libsqlite3-sys` only knows two providers. It uses OpenSSL everywhere, either system (`OPENSSL_DIR`, or `-lcrypto` on Unix) or vendored (the feature above). On Apple hosts building for Apple targets without OpenSSL it uses CommonCrypto (`-DSQLCIPHER_CRYPTO_CC`). `sqlcipher-src` ships libtomcrypt sources, but `libsqlite3-sys 0.40.0`'s build script never selects them. The vendored variant is the only one that builds the same way on Windows and Android with no system library, so the spike used it.

Licences: rusqlite, libsqlite3-sys, openssl-sys MIT; openssl-src MIT/Apache-2.0; OpenSSL 3 Apache-2.0; SQLCipher community edition BSD-style (Zetetic). All compatible with the MIT workspace.

### Build prerequisites

| Target | Prerequisites | Clean build, release |
|---|---|---|
| Windows (MSVC) | Visual Studio C++ build tools (already present), **Strawberry Perl** (`winget install StrawberryPerl.StrawberryPerl`, 5.42.3, `C:\Strawberry\perl\bin` on `PATH`), **NASM** (`winget install NASM.NASM`, 3.02, `C:\Program Files\NASM` on `PATH`) | 261.6 s (with NASM), 245.4 s (without) |
| Linux (WSL Ubuntu 26.04) | `build-essential` (gcc 15.2, make 4.4.1) and the system perl 5.40.1; nothing extra | 45.5 s |
| Android (`aarch64-linux-android`) | Built **inside WSL** with the Linux NDK r28c (`android-ndk-r28c-linux.zip`, SHA-1 `a7b54a5de87fecd125a17d54f73c446199e72a64`, matching Google's `repository2-3.xml`), unpacked to `~/android-ndk-r28c`; `rustup target add aarch64-linux-android`; `CC`, `AR`, `RANLIB` and the linker set to the NDK's `aarch64-linux-android35-clang` / `llvm-ar` / `llvm-ranlib`; script below | 27.9 s (host build scripts already compiled by the Linux build, so not fully clean) |

Failures on the way, all on Windows:

- **No Perl on `PATH`** (PowerShell): `Error configuring OpenSSL build: Command 'perl' not found. Is perl installed?`
- **Git for Windows' MSYS Perl** (Git Bash): `Can't locate Locale/Maketext/Simple.pm in @INC`. OpenSSL's Windows build needs a native Windows Perl.
- **Without NASM**, `openssl-src` adds `no-asm` on MSVC with only a build-script note, no warning in the cargo output. That build passed, but OpenSSL then uses its portable C AES (table lookups, no AES-NI). That is slower: point reads took 19.5 µs against 8.2 µs with NASM. It is also not constant-time with respect to cache timing. **The Windows build must have NASM**, and `hp-store` should fail the build if `no-asm` is configured on x86-64; how is a spec question. The Linux and Android builds were confirmed (build-script output) to configure `linux-x86_64` and `linux-aarch64` without `no-asm`.

The Android cross-build was not tried from Windows. With Strawberry Perl it might work, but OpenSSL's Unix-style Android build also needs `make`. WSL was the straightforward route.

Android build script used (in WSL):

```bash
B=~/android-ndk-r28c/toolchains/llvm/prebuilt/linux-x86_64/bin
export ANDROID_NDK_ROOT=~/android-ndk-r28c
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=$B/aarch64-linux-android35-clang
export CC_aarch64_linux_android=$B/aarch64-linux-android35-clang
export AR_aarch64_linux_android=$B/llvm-ar
export RANLIB_aarch64_linux_android=$B/llvm-ranlib
export PATH=$B:/usr/local/bin:/usr/bin:/bin:$HOME/.cargo/bin
cargo build --release --target aarch64-linux-android
```

Binary sizes (release, not stripped): Windows 6.2 MB, Android 7.5 MB.

## Timings

The workload is 1 KiB BLOB rows in `t(id INTEGER PRIMARY KEY, body BLOB)`, 20 warm-up rows, then 500 autocommit inserts, 30 transactions of 100 rows, and 20 000 point reads at random keys over the 3 520 rows. All figures are medians, with p10 and p90 also given. Lower is better for every row.

### Desktop: Windows, NVMe system disk (C:), OpenSSL with assembly

| Operation | `synchronous=FULL` | `synchronous=NORMAL` |
|---|---|---|
| Insert 1 KiB, one row per transaction | **932 µs** (p10 633, p90 1018) | 16.4 µs |
| Insert 100 × 1 KiB in one transaction | **1.41 ms** (14.1 µs per row) | 444 µs (4.4 µs per row) |
| Point read, 1 KiB row | **8.2 µs** (p10 1.8, p90 9.9) | 8.2 µs |

The same binary on D: (a SATA 3 TB hard disk) took 33.4 ms per autocommit insert with `FULL`, since every commit waits for the disk. This only shows that the disk dominates. The figure that counts is the NVMe one.

### Desktop: Linux (WSL 2, ext4 virtual disk)

| Operation | `FULL` | `NORMAL` |
|---|---|---|
| Insert 1 KiB, one row per transaction | **2.38 ms** (p10 2.31, p90 2.78) | 15.1 µs |
| Insert 100 × 1 KiB in one transaction | **2.72 ms** (27.2 µs per row) | 397 µs (4.0 µs per row) |
| Point read | **7.1 µs** (p10 1.8, p90 7.4) | 7.0 µs |

WSL's fsync crosses the Hyper-V virtual disk, so the `FULL` commit cost is higher than on native Linux would be; native Linux was not measured.

### Phone: Galaxy S25 Ultra (SM-S938B, Android 17), core 7 (`taskset 80`), `/data/local/tmp` on f2fs

| Operation | `FULL` | `NORMAL` |
|---|---|---|
| Insert 1 KiB, one row per transaction | **80.6 µs** (p10 78.3, p90 108) | 13.6 µs |
| Insert 100 × 1 KiB in one transaction | **512 µs** (5.1 µs per row) | 400 µs (4.0 µs per row) |
| Point read | **5.8 µs** (p10 1.0, p90 6.7) | 5.7 µs |

The phone's `/data` is mounted with `fsync_mode=nobarrier`, so an fsync does not wait for a flash cache flush; that is why a durable commit costs 81 µs here against about 1 ms on the desktop NVMe. The app's own data directory is on the same file system.

### What the numbers mean for M1

- The brief requires session state to be written before a bundle is released (persist before send). At `FULL`, a message costs about 1 ms on the Windows NVMe desktop and about 0.1 ms on the phone, per transaction. Grouping the ratchet state, the message body and the skipped keys of one message into one transaction keeps it at one commit.
- Point reads are bimodal: about 1–2 µs from SQLCipher's page cache and about 6–8 µs when a page has to be read and decrypted. The 3 520-row table (about 4 MB) is larger than SQLite's default 2 MB cache. The cache size is a spec choice.
- `synchronous=NORMAL` in WAL mode is 15–60× cheaper per commit but can lose the last transactions on power loss, though not on an application crash. That would break "persist before send" for power loss. Which level to use is a question for the spec (below); the HLD does not say.

## Other observations

- **SQLCipher logs decryption failures**: three `ERROR CORE …` lines on a wrong key (`hmac check failed for pgno=1`, `error decrypting page 1 data`, `sqlcipher_codec_ctx_set_error`). They go to stderr on Windows and Linux and to **logcat** (tag `sqlcipher`) on Android. They contain no key material, but they are logging the app did not choose. SQLCipher has `PRAGMA cipher_log_level` / `cipher_log` to control this; not yet tried.
- `secure_delete = ON` was confirmed set; whether deleted bytes are really gone from the file after a checkpoint is an M1 acceptance test, not covered here.

## Cleanup

- Phone: `/data/local/tmp/sqlcipher-check` and `/data/local/tmp/s5work` removed. `ls -la /data/local/tmp` shows only files that predate this session (`dalvik-cache`, three `*.sha1`).
- Windows: the spike's `target/` remains under `spikes/sqlcipher-check/` (git-ignored). The work directories were removed by the program.
- Left installed on purpose, needed for M1: Strawberry Perl and NASM on Windows; in WSL, the copy `~/s5`, the NDK `~/android-ndk-r28c` and the Rust target `aarch64-linux-android`.
