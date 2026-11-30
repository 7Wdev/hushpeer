# UI text rendering: scripts, right-to-left text and styled messages

Status: built 2026-11-30 (UI session, owner request). Linux rendering verified headless with
screenshots; Windows type-checked only, **not yet run on Windows**.

## Rule: text stays in logical order

Messages, previews and inputs hold text in logical (typing) order. The platform text system
reorders right-to-left runs and shapes them:

| Platform | Text system | Right-to-left |
|---|---|---|
| macOS, iOS | CoreText (`gpui-pre-apple`, `vendor/gpui-mobile`) | correct upstream |
| Linux, Android | cosmic-text + harfrust (`gpui-pre-wgpu`) | correct upstream |
| Windows | DirectWrite (`gpui-pre-windows`) | upstream drew RTL glyph runs mirrored; fixed in `vendor/gpui-pre-windows` (see its `HUSHPEER_PATCH.md`), owner-approved |

The former `rtl_shaper` reversed Arabic and Hebrew into visual order and substituted Arabic
presentation forms. That only worked on Windows (every other platform reversed the text a second
time), broke wrapped lines and could not reach the composer input. It is removed.

## Pieces

- `crates/hushpeer-ui/src/bidi.rs`: paragraph direction (first strong character, UAX #9 P2-P3).
- `crates/hushpeer-ui/src/paragraph.rs`, `BidiParagraph`: plain text containing right-to-left
  letters. GPUI's own wrapper assumes glyphs advance left to right and garbles wrapped RTL lines on
  every platform, so this element breaks lines itself (logical order), shapes each line with a
  direction mark when needed, and right-aligns lines of an RTL paragraph. It honours
  `whitespace_nowrap`, `text_ellipsis` and `line_clamp`. `render_flag_text` uses it whenever the
  text contains an RTL letter, and GPUI's `StyledText` otherwise.
- `crates/hushpeer-ui/src/fx_text.rs`, `FxText`: the element behind every styled message. It
  shapes once and paints each effect layer glyph by glyph. Emoji take part in every layer: real
  colour in the face layer, a rounded silhouette (or round halo for glows) in the layer's colour
  elsewhere, since colour-emoji sprites cannot be tinted. Emoji runs use the emoji font in its
  normal style, so they are never italicised or emboldened.
- `crates/hushpeer-ui/src/funky_type.rs`: the 12 styles. Containers (Neon tube, Mono stamp, Ribbon
  pill, Editorial rules, Brush swash) are drawn here; glyph effects are in `fx_text.rs`.
- `crates/hushpeer-ui/src/lib.rs`: `FontTable`, `font_candidates(script, role)`, `fx_font(style,
  script)`. One typeface per (script, role): Display, Serif, Script, Mono. Candidates list Windows,
  then macOS/iOS, then Linux/Android (Noto) names; the first installed wins.
- `crates/hushpeer-core/src/model.rs`: `ScriptKind` (33 scripts), `script_of`, `scripts_in`,
  `detect_dominant_script`, `SUPPORTED_LANGUAGES` (73 languages with a shoutout each, tested).

## "Each style looks the same in every language"

A style's weight, slant and effects are fixed (`style_typography`); only the typeface comes from the
script. Size is normalised per script (`ScriptKind::optical_size_scale`) and line height per script
(`line_height_factor`, the tallest script present in a mixed message wins). Poster styles uppercase
only characters of cased scripts. Decorations that have a direction (Slant underline, Mono cursor,
Neon and Ribbon gradients) start from the reading direction. The Neon tube is dark in both themes.

## Crispness

Effect offsets are snapped to device pixels (GPUI rasterises glyphs at 1/4 px horizontally and whole
pixels vertically), rims use 16 directions plus an inner ring, glows use faint concentric rings,
extrusion is one device pixel per step, and styled text is drawn with grayscale anti-aliasing
(`TextRenderingMode::Grayscale` during `FxText::paint`) so coloured layers show no ClearType
fringes.

## Flags

The bundled `HushpeerFlags.ttf` exists because Windows' emoji font has no flags. It is used on
Windows only. Elsewhere flags go to the platform colour emoji font.

## Checking it

Headless on Linux (needs `xvfb`, `mesa-vulkan-drivers`, `libxkbcommon-dev`,
`libxkbcommon-x11-dev`, `imagemagick`; fonts from `fonts-noto-core` and `fonts-noto-cjk`):

```
VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json xvfb-run -s "-screen 0 1300x2080x24" \
  target/debug/hushpeer-desktop --preview-menu=funky-showcase-styles --window-size=1220x2000
```

Then take a screenshot with `import -window root out.png` from inside the same display.

Preview menus (desktop `main.rs`): `funky-showcase-styles` (all 12 styles with emoji),
`funky-showcase-mixed` (mixed scripts and directions), `funky-showcase-world-<0..6>` (12 languages
per page from `SUPPORTED_LANGUAGES`), `chat-showcase-world` (plain bubbles, wrapped Arabic and
Hebrew), `composer-ar` / `composer-he` / `composer-mixed` (composer input), and the older
`funky-showcase-en|he|ar|global`.

On Windows: `cargo test -p gpui-pre-windows` (includes `rtl_runs_are_laid_out_in_visual_order`),
then the same preview menus, and type Arabic and Hebrew into the composer.

## Screenshots

`docs/ui/screenshots/` holds the 2026-11-30 headless Linux renders: Arabic before and after,
all 12 styles in light and dark, mixed-language styled messages, plain bubbles in many languages,
and three language showcase pages.

## Known limits

- **Linux only**: GPUI's cosmic-text backend does not honour an explicitly requested
  `Noto Color Emoji` run, so an emoji falls back to the first installed font that has it. With
  GNU FreeFont installed, 🔥 💥 ✨ come out as monochrome outlines and flags as boxed letters.
  Present before this work; Android has no FreeFont.
- Carets and selection in right-to-left input follow GPUI's logical-index model (as on Linux and
  macOS before): text displays correctly, but caret movement across an RTL run is not visual.
- The composer input is left-aligned for RTL text (gpui-kit `Input` has no direction alignment).
