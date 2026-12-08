# Hushpeer — instructions for coding agents

Hushpeer is a serverless, post-quantum, mesh messenger in Rust. The UI prototype exists; everything below it is being built from `HLD.md`.

## Read first

0. `docs/HANDOFF.md` — where the project stands right now and what to do next. If you were told only "continue", start there.
1. `HLD.md` — the design. Section 1.1 lists the owner's decisions (D1–D20). They are final: do not reopen, weaken or "improve" them.
2. `docs/ALGORITHMS.md` — how each decision is computed, with the measurements behind it. Implement these algorithms as written; if one seems wrong or slow, measure, report and ask before changing it.
3. The brief for the milestone you were given, in `docs/briefs/`.
4. The approved spec for that milestone in `docs/spec/`, if it exists yet.

## How work proceeds

Work one milestone at a time, in the order of HLD §16. For each milestone:

1. **Spec.** Write `docs/spec/M<n>-<topic>.md`: exact byte layouts, state machines, error cases, test vectors to be produced. List any deviation from `HLD.md` at the top. Stop and wait for the owner's approval.
2. **Build.** Implement against the approved spec. Tests are written with the code, not after.
3. **Prove.** Run the milestone's acceptance tests from HLD §16 and report the actual output. If a target is missed, report the numbers; do not tune constants or loosen a test to pass.
4. **Record.** Update `HLD.md` in the same change if the spec deviated from it.

Stop and ask the owner when: the HLD is silent or contradicts itself; a decision would change user-visible behaviour, privacy, or a constant in HLD §17; a dependency has to be added that is not named in the HLD; an acceptance test cannot be met.

## Keep the handoff current

`docs/HANDOFF.md` must always describe the real state of the project, so that anyone can continue from a fresh session with nothing but the repository. This applies to every agent, orchestrator and implementor alike.

Update its "Current state", "Next action" and "Open items" sections, and its "Last updated" date:

- every time you stop to wait for the owner (a spec ready for approval, a question, a blocker);
- every time a step of a brief is finished, started or abandoned;
- every time a decision, constant or document changes, or a new open item or risk appears;
- before your final message of any working session, without exception.

Write it so a reader with no chat history knows what is done, what is half-done (and which files hold it), what was tried and failed, and the exact next command or prompt. Never leave a statement there that is no longer true. If you answered or received questions that are not yet reflected in the spec or the HLD, say where the answers are recorded. Updating the handoff is part of the work, not optional cleanup: a session that ends with a stale handoff is not finished.

## Hard rules

- **Do not touch** `crates/hushpeer-ui`, `crates/hushpeer-desktop`, `crates/hushpeer-mobile`, `vendor/`, `android/`, `ios/` unless the brief says so. The only seam to the UI is the `hp-api` crate (HLD §15).
- **No servers.** Nothing may depend on infrastructure operated by the project. Third-party infrastructure is limited to the Mainline DHT and Tor, as the HLD describes.
- **Crypto.** Only the primitives and crates named in HLD §4. No custom primitives. Do not copy or link libsignal (AGPL); implement from the public specifications. `#![forbid(unsafe_code)]` in every `hp-*` crate except platform shims.
- **Determinism.** Time comes from an injected `Clock`, randomness from an injected `Rng`. `hp-route`, `hp-session`, `hp-group`, `hp-mix`, `hp-media` never call the OS clock, network or filesystem directly. State machines are pure `step(state, input) -> (state, outputs)`.
- **Parsing.** Reject trailing bytes, unknown versions and out-of-range lengths. No `unwrap`, `expect` or unchecked indexing on data that came from the network or disk. Every wire type has a round-trip test and a fuzz target.
- **Secrets.** Secret types implement `Zeroize` and `ZeroizeOnDrop`, and are not `Clone` or `Debug`. Compare with `subtle`. Never log keys, tags, addresses or message content.
- **Wire changes** require a version bump in `hp-wire` and regenerated golden vectors in the same commit.
- **Constants** of HLD §17 live only in `crates/hp-wire/src/consts.rs`, named as there. Cryptographic parameters of HLD §4 (Argon2id profiles, key and ciphertext sizes) live only in `crates/hp-crypto/src/params.rs`, because `hp-crypto` does not depend on `hp-wire`.
- **Contribution is mandatory** (D17): never add a setting, flag or command that disables relaying, carrying or mailbox duty.
- **Privacy (owner, 2026-12-08). This repository and issue #1 are public.**
  - Never write any of these into a file, a commit message, or an issue or pull-request comment: a real IP address or network prefix, a user name, a path from anyone's machine, a key, a secret, an invite link, or a personal email address.
  - Check raw logs and traces for these before pasting them anywhere.
  - Write addresses as `x.x.x.x`; in tests, use the documentation ranges `192.0.2.0/24`, `198.51.100.0/24`, `203.0.113.0/24` and `2001:db8::/32`. Write paths with placeholders such as `<user>`, `$env:LOCALAPPDATA` or `~`.
  - `tools/privacy-check.py` checks public IP addresses, paths naming a user and private key blocks.
    - Enable its hooks once in every clone: `git config core.hooksPath .githooks`.
    - Run `python tools/privacy-check.py --tree` before a push.
    - CI runs it on every push.
  - A line that must keep a public address (a well-known resolver, a boundary case in a test) carries the marker `privacy-check: allow`.
  - Commit with the GitHub noreply email address, not a personal one.
  - If something private was pushed, stop, tell the owner, and replace it in the next commit.

## Workspace conventions

- New crates go in `crates/hp-*`, `edition = "2024"`, `license = "MIT"`, added to the root `Cargo.toml` members and `[workspace.dependencies]`.
- Keep the existing release profile for the UI crates. Every `hp-*` crate gets `[profile.release.package.<crate>] opt-level = 3`, as do the cryptographic dependency crates: crypto code is inlined into whichever crate calls it, and at `opt-level = "z"` it measured 1.1–1.6× slower (M0 report).
- Throw-away prototypes go in `spikes/<name>/` with their own `Cargo.toml`, outside the workspace. Results go in `docs/spikes/<name>.md`.
- Commit only when the owner asks. One logical change per commit.

## Commands

`cargo` is at `~/.cargo/bin` and may not be on `PATH`.

- All tests: `cargo test --workspace --exclude <the three vendor crates>`. The vendored crates' own tests do not compile (missing `serde_json` dev-dependency, present before M0) and are outside this work.
- One crate: `cargo test -p hp-wire`
- Lints: `cargo clippy -p <each hp-* crate> --all-targets --all-features -- -D warnings`. Acceptance covers the `hp-*` crates only. `hushpeer-core` and `vendor/` have existing lint findings that belong to the UI owners; do not fix them, and do not add new ones.
- Benchmarks: `cargo run --release -p hp-bench`
- Fuzzing: `cargo +nightly fuzz run <target> -- -max_total_time=600`, from the crate's `fuzz/` directory, **in WSL or Linux**. On Windows (MSVC) libFuzzer detects crashes but saves no reproducer, so Windows runs do not count for acceptance.
- Android cross-build of a test binary: target `aarch64-linux-android` is installed; NDK at `C:\AndroidSdk\ndk\28.2.13676358`; set `CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER`, `CC_aarch64_linux_android` and `AR_aarch64_linux_android` to the NDK's `aarch64-linux-android35-clang.cmd` and `llvm-ar.exe`. When driving `adb` from Git Bash, set `MSYS_NO_PATHCONV=1`. Remove anything pushed to the phone when done.

## Reporting

State what was built, what was run, and the real results. If something was skipped or is failing, say so first.
