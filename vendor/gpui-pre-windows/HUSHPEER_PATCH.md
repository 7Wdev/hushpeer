# Hushpeer patch to `gpui-pre-windows` 0.3.14

Copied from crates.io `gpui-pre-windows` 0.3.14 (Zed's `gpui_windows` at `f126950`) and wired in
through `[patch.crates-io]` in the workspace `Cargo.toml`. Approved by the owner on 2026-11-30.
Only `src/direct_write.rs` differs from the published crate; every change is marked
`Hushpeer patch`.

## The bug

`DirectWriteState::layout_line_without_separators` shapes text with `IDWriteTextLayout`, which
does bidi analysis and Arabic shaping correctly. The `DrawGlyphRun` callback then ignored the
run's `baselineOriginX` and `bidiLevel` and placed every run's glyphs left to right in array
order. DirectWrite lists the glyphs of a right-to-left run in logical order from the right edge,
so Hebrew and Arabic came out mirrored (for example `رهيب` drawn as `ر هيـب`), in every text
element: chat bubbles, the composer `Input`, the sidebar. The paragraph was also always laid out
left to right.

macOS/iOS (CoreText) and Linux/Android (cosmic-text) already return glyphs in visual order with
the paragraph direction taken from the first strong character.

## The change

1. `paragraph_is_rtl`: first-strong-character paragraph direction (UAX #9 P2-P3). A right-to-left
   paragraph gets `DWRITE_READING_DIRECTION_RIGHT_TO_LEFT`, no wrapping, and a layout box exactly
   as wide as the text (`SetMaxWidth`), because DirectWrite aligns it to the right edge.
2. `DrawGlyphRun` places glyphs from `baselineoriginx`: left to right for even `bidiLevel`, right
   to left (`x = origin - pen - advance - advanceOffset`) for odd. Right-to-left runs are reversed
   into visual order.
3. `assemble_visual_runs` sorts runs by left edge, merges neighbours with the same font, and
   shifts the line so it starts at `x = 0`. Width is `max_x - min_x`.
4. Index conversion restarts when runs arrive out of logical order (`RendererContext::seek_utf16`).
5. Tests: the Hebrew strings were removed from `tabs_preserve_native_advances_and_cursor`
   (it asserted the mirrored layout) and `rtl_runs_are_laid_out_in_visual_order` was added.

## Second change: shaders compiled at startup when cross-compiled (2026-11-30)

Upstream precompiles the HLSL shaders with `fxc.exe` in release builds (`build.rs`, only when the
build host is Windows) and, in debug builds, compiles `src/shaders.hlsl` at startup from the
build machine's `CARGO_MANIFEST_DIR`, a path that does not exist on any other machine.

- `build.rs` sets `cfg(hushpeer_runtime_shaders)` when the target is Windows and the build host
  is not (cross-compiling from Linux, where there is no `fxc.exe`).
- In `directx_renderer.rs` (`shader_resources`), the runtime path is used for
  `any(debug_assertions, hushpeer_runtime_shaders)` and now compiles the shader source embedded
  with `include_str!` (`alpha_correction.hlsl` inlined in place of its `#include`) with
  `D3DCompile` from `d3dcompiler_47.dll` (part of Windows 10 and 11); release cross-builds use
  `D3DCOMPILE_OPTIMIZATION_LEVEL3`. Native Windows release builds are unchanged (precompiled).

Cross-build used for the owner's test build:

```
rustup target add x86_64-pc-windows-gnu      # plus: apt-get install gcc-mingw-w64-x86-64
CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc \
  cargo build --release --target x86_64-pc-windows-gnu -p hushpeer-desktop
```

The MSVC target needs Microsoft's SDK and CRT (for example through `cargo-xwin`), whose download
hosts were not reachable from the build environment.

## Third change: right-to-left lines in a finite box (2026-11-30)

The first Windows run showed every right-to-left line (Arabic or Hebrew chat bubbles, styled
messages, the composer) empty, while left-to-right lines containing Arabic were fine. DirectWrite
aligns a right-to-left paragraph to the right edge of its layout box, and GPUI creates every
layout with an infinite width, so the glyphs sat at x = +inf. Shrinking the box afterwards did
not rescue it: measured on a GitHub Windows runner (`rtl_layout_box_diagnostics`, run
46468875962), an infinite box reports `left = inf`, `widthIncludingTrailingWhitespace = NaN` and
the first character at x = inf, so there is no width to shrink to; a 65536 px box reports the
right width (32.06 px for "سلام" at 16 px) and the first character at x = 65536.

- `layout_directed_line` (the former body of `layout_line_without_separators`) creates a
  right-to-left layout in a finite box (`RTL_LAYOUT_BOX_WIDTH`, 65536) and then shrinks it to the
  text. `assemble_visual_runs` moves the line to x = 0 either way.
- `layout_line_without_separators` lays a right-to-left line out again left to right if the
  right-to-left layout fails, draws nothing for text with ink, or puts glyphs outside the line
  (`is_plausible`), and logs a warning (text length only). Each right-to-left run is still
  drawn in the right order then; only the order of runs within the line can differ.
- Tests: `rtl_runs_are_laid_out_in_visual_order` now also shapes the lines `BidiParagraph`
  produces (leading RLM, isolates, two fonts); `rtl_layout_box_diagnostics` prints what
  DirectWrite reports for infinite and finite boxes (`DWRITE-DIAG` lines).
- `.github/workflows/windows-text.yml` runs this crate's tests on a GitHub Windows runner.

## Fourth change: Google Rambler voice-wave blur & halftone HLSL shader (2026-12-01)

Added a real-time DirectX 11 (`ps_4_1`) fragment shader (`rambler_wave_shader`) inside
`src/shaders.hlsl` for the voice recording capsule. Activated exclusively when a `LinearGradient`
quad carries a sentinel angle `<= -10000.0` (impossible for normal CSS gradients, zero ABI change):

- `phase_time = -10000.0 - angle`, `voice_level = colors[0].percentage`, `band_low = colors[0].color.a`,
  `band_high = colors[1].color.a`, and `style_mode = colors[1].percentage` (`0.0` dark capsule, `1.0`
  light capsule, `2.0` outer atmospheric wave bloom).
- Evaluates live 3-band microphone vocal lobes + multi-swell voice noise with a 9-tap spatial Gaussian
  wave blur, smooth vertical optical Gaussian falloff, seamless bottom-arc pill corner glow, fine
  45-degree shimmering halftone micro-dot texture, and Bayer 4x4 dithering at native display VSync Hz.

## Fifth change: a test of bidi order (2026-12-01)

The owner's test build 7 drew "eعديb" (an Arabic word typed inside "eb") inside an Arabic line as
"b, the Arabic word, e": DirectWrite does not follow the isolates (LRI/RLI/PDI) Hushpeer puts
around such insertions. Hushpeer now pins every run's bidi level itself
(`hushpeer_core::bidi_intent::display_line`, marks and LRO/RLO ... PDF) instead of relying on
isolates; nothing in this crate's code changed for it.

- Test `pinned_bidi_levels_are_drawn_in_order`: shapes the lines `display_line` produces for the
  framed word, "iPhone 15" inside Arabic and "123عدي456", and asserts the left-to-right order of
  their glyphs. It also prints (`DWRITE-DIAG bidi`) how the same lines come out with isolates and
  with embeddings, for the record. Run 46727505419 (23/23): isolates b-word-e (as with no
  controls), embeddings and pinned e-word-b; number and digits pinned in order.

## Sixth change: Real-time DX11 backdrop Gaussian blur for frosted pills (2026-12-01)

Added a GPU backdrop blur pass in `src/directx_renderer.rs` + `backdrop_blur_shader` in
`src/shaders.hlsl`. Activated exclusively when a `LinearGradient` quad carries a sentinel angle
`<= -20000.0` (zero ABI change):

- `DirectXRenderer::draw_quads` detects blur quads, copies only their padded bounding box from the
  current `render_target` into a lazily-allocated `backdrop_texture` via `CopySubresourceRegion`,
  and binds its SRV + clamp-to-edge linear sampler to `quad_fragment`.
- `backdrop_blur_shader` runs a 33-tap 3-ring isotropic Gaussian kernel with hardware bilinear
  filtering, subtle chroma vibrancy lift (`colors[1].percentage`), strokeless frosted tint overlay
  (`colors[0].color`), and Bayer 4x4 dithering.

## Status

Type-checked with `cargo check -p gpui-pre-windows --target x86_64-pc-windows-msvc --tests` on
Linux. First Windows run (owner, test build 1, 2026-11-30): the app starts and renders, the
runtime-compiled shaders work, left-to-right lines containing Arabic are correct, right-to-left
lines were empty (third change). With the third change: all 22 tests of this crate pass on a
GitHub Windows runner (`.github/workflows/windows-text.yml`, run 46468875962), and the owner's
test build 2 shows Arabic styled text.

## Updating GPUI

When `gpui-pre` is upgraded, check whether upstream fixed RTL in `direct_write.rs`. If not, copy
the new version of the crate here and re-apply the marked changes.
