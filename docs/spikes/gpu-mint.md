# Postage minting on the GPU (2026-12-04, spec §15.16)

Stand-in session, on the owner's decision of 2026-12-04: use the GPU for postage when it is faster, together with the CPU. Provisional, for orch to confirm.

## What was built

- `crates/hp-mint-gpu`: a WGSL compute shader that evaluates the postage function, `BLAKE3(bundle_id ‖ nonce)`, for a range of nonces in one call and returns the smallest nonce that qualifies. It runs through `wgpu` 30.0.1, the version the mobile UI already links: Vulkan on Android, Metal on Apple devices, DX12 or Vulkan on desktop.
- `hp-crypto` `MintHelper`: `postage_mint_parallel` gives the helper ranges from the same counter its CPU threads take their blocks from. The CPU threads and the GPU share one search, and each does as much of it as it is fast. The result is still the smallest qualifying nonce, the one the CPU alone finds.
- The GPU is not trusted. `hp-crypto` checks every nonce the helper reports with the `blake3` crate. A helper that fails or reports a wrong nonce is dropped for that search, and its range is searched on the CPU.
- At start, `hp_mint_gpu::probe` compares the GPU's answers with the CPU's on eight ranges (two bundle ids, one with a high nonce word). A GPU whose answers differ is not used. It then measures the GPU and sets the size of a call so that one call takes about 12 ms. A software renderer, or a GPU that needs more than 24 ms for 2^14 nonces, is not used.
- The difficulty, the function and the stamps are unchanged. Only bundle ids and nonces reach the GPU; both are on the wire anyway.

## Measurements

`spikes/gpu-mint` mints a burst on the CPU alone, with the GPU beside one CPU thread, and with the GPU beside all CPU threads, and checks that all three give the same nonces. The phone binary was run from `/data/local/tmp` through `adb shell`, on USB power, and removed afterwards.

**Galaxy S24 Ultra (Adreno 750, Vulkan), 41 stamps at 22 bits (about 180 M tries), three rounds:**

| Minter | Time | Rate |
|---|---|---|
| CPU, 8 threads | 1.11–1.31 s | 133–162 M tries/s |
| GPU beside 1 CPU thread | 0.244–0.247 s | 705–739 M tries/s |
| GPU beside 8 CPU threads | 0.245–0.322 s | 561–709 M tries/s |

- The GPU's raw rate is 1 350–1 490 M tries/s in calls of 2^22 nonces (2.9 ms a call). The burst's rate is about half of that, because the call that contains the hit is computed to its end, and at 22 bits a call of 2^22 is one stamp's expected work. Calls of 2^20 or 2^21 gave the same burst time within 10 %.
- For the request's 14 stamps (4 CPU threads, as the flagship profile): 0.41–0.56 s on the CPU, 0.07–0.09 s with the GPU.
- Set-up (device, shader, self-check, measurement): 0.15–0.27 s on the phone, 0.5 s on the PC. It runs once, at start, off the engine thread.

**This PC (RTX 5090 Laptop GPU, Vulkan):** 14 700 M tries/s raw; the burst takes 0.031 s against 0.74 s on 4 CPU threads. The PC's GPU is not used in the latency tests (below).

## The model's phones

No budget or old phone was available, so their GPUs are scaled from the S24 Ultra by published graphics benchmarks. This is a rough estimate: a game benchmark is not an integer compute workload, and drivers differ.

| Profile | GPU | Benchmark against Adreno 750 | Raw rate | Rate used |
|---|---|---|---|---|
| Budget 2022 (Snapdragon 680) | Adreno 610 | 3DMark Wild Life Unlimited 385–589 against about 19 000: 1/32 to 1/49 | 29–44 M tries/s | 32 M tries/s (cautious 22) |
| Old low-end (Snapdragon 625) | Adreno 506 | Sling Shot Extreme graphics about 420 against about 1 100–1 480 for the Adreno 610: 0.28–0.38 of it | 8–15 M tries/s | 10 M tries/s (cautious 6) |

- A slow GPU gets smaller calls (12 ms each), so less of each call is wasted than on the S24 Ultra; the rate used is about 0.9 of the central raw rate.
- These add to the profiles' CPU minting, which is about 30 M tries/s (budget) and 20 M tries/s (old) with the vectorized minter. So the GPU roughly doubles a budget phone's minting and adds half to an old phone's.
- **Not known:** whether the Adreno 506's Vulkan 1.0 driver runs the shader at all. If it does not, or gives wrong answers, `probe` returns nothing and the phone mints on its CPU as before.
- Phones with Mali or PowerVR GPUs were not looked at.

**In the latency tests** the test machine mints on its CPU alone, and `SimCpu::gpu_mint_rate` adds the modelled GPU's rate: a stamp that took `t` on the PC after `n` tries takes `n / (n / (t × mint_slowdown) + gpu_mint_rate)`, and never less than `t`. `HP_SIM_OLD_PHONE=T,S,M,G` sets it, `G` in millions of tries per second. The flagship profile's minting with its GPU would be faster than this PC's CPU, so that profile is limited to the PC's speed: its burst takes 0.59 s in the model against 0.25 s measured on the phone.

## Sources

- Notebookcheck, Adreno 750 benchmarks (Wild Life Unlimited median about 19 000).
- HWBOT and HWPure submissions for the Adreno 610 (Wild Life 385–589, Sling Shot Extreme about 1 480).
- Notebookcheck, Adreno 506 (Sling Shot Extreme Unlimited graphics about 420; Vulkan listed).
