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

## Status

Type-checked with `cargo check -p gpui-pre-windows --target x86_64-pc-windows-msvc --tests` on
Linux. **Not yet run on Windows**: run `cargo test -p gpui-pre-windows` there and look at the
composer with Arabic and Hebrew input.

## Updating GPUI

When `gpui-pre` is upgraded, check whether upstream fixed RTL in `direct_write.rs`. If not, copy
the new version of the crate here and re-apply the marked changes.
