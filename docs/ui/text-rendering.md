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

## Direction is the writer's intent, not the first letter

Paragraph direction and the isolation of embedded phrases, numbers and links come from
`hushpeer_core::bidi_intent` (matrix-language model with a conversation prior); see
`bidi-intent.md`. The composer (`smart_input.rs`) uses the same engine, so the draft looks like
the sent message.

## Pieces

- `crates/hushpeer-ui/src/bidi.rs`: intended paragraph direction (`bidi_intent`) and the
  conversation prior.
- `crates/hushpeer-ui/src/smart_input.rs`, `SmartInput`: the composer editor (grows to 6 lines,
  then scrolls; bidi-aware caret; IME, clipboard, undo; diacritic-by-diacritic Backspace).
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

## Bundled styled-text fonts

`crates/hushpeer-ui/assets/fonts/fx/` (2.8 MB, 21 files; `build.py`, `PROVENANCE.md`, OFL texts in
`licenses/`): 18 style faces and 3 mark-complete faces for rare diacritics. One matched family per style, so a style has the same vibe on every platform and in
Latin, Cyrillic, Hebrew and Arabic (Persian, Urdu and Kurdish use the Arabic faces):

| Style | Latin | Cyrillic | Hebrew | Arabic |
|---|---|---|---|---|
| Slant, 3D Pop, Wave | Barlow Black Italic | Rubik Black Italic | Rubik Black Italic | Kufam Black Italic |
| Neon, Sticker, Rainbow | Fredoka Bold | Rubik Black | Fredoka Bold | Baloo Bhaijaan 2 ExtraBold |
| Ribbon | Bricolage Grotesque ExtraBold | Rubik Black | Rubik Black | Baloo Bhaijaan 2 ExtraBold |
| Brush | Pacifico | Pacifico | Playpen Sans Hebrew ExtraBold | Aref Ruqaa Bold |
| Editorial | Playfair Display Bold | Playfair Display Bold | Frank Ruhl Libre Bold | Amiri Bold |
| Retro | Anton | Rubik Black | Karantina Bold | Lalezar |
| Mono | IBM Plex Mono Bold | IBM Plex Mono Bold | IBM Plex Sans Hebrew Bold | IBM Plex Sans Arabic Bold |
| Glitch | Handjet (pixel) | Handjet | Handjet | Handjet |

(Bundled under "Hushpeer ..." family names; see `PROVENANCE.md`.) Other scripts use the device's
fonts from `FontTable`. Each bundled face is one static instance marked Regular, and is requested
at weight 400, upright: asking for another weight would make DirectWrite synthesise bold or make
cosmic-text skip the face.

Sizes: `build.py` measures each face's letter height (Latin capitals; Hebrew letters without
ascenders; Arabic alef, lam, kaf and tah). `fx_font` scales every style so its letters stand at
0.70 of the base size (Hebrew at 0.86 and Arabic at 1.06 of that, the median balance of fonts
designed for several scripts). A face that serves the style's Latin too keeps its own balance.
`style_size_factor` then evens the styles out against each other (wide Mono and pill styles a
little smaller; condensed Retro and Glitch faces, and lowercase Brush, a little larger).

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
`funky-showcase-mixed` (mixed scripts and directions), `chat-showcase-intent` (direction from
intent, isolated numbers and links), `chat-showcase-diacritics` and `funky-showcase-diacritics`
(fully vocalised Arabic, Hebrew with cantillation), `composer-long` / `composer-overflow` /
`composer-intent` / `composer-marks` (the growing composer), `funky-showcase-world-<0..6>` (12 languages
per page from `SUPPORTED_LANGUAGES`), `chat-showcase-world` (plain bubbles, wrapped Arabic and
Hebrew), `composer-ar` / `composer-he` / `composer-mixed` (composer input), and the older
`funky-showcase-en|he|ar|global`.

On Windows: `cargo test -p gpui-pre-windows` (includes `rtl_runs_are_laid_out_in_visual_order`),
then the same preview menus, and type Arabic and Hebrew into the composer.

## Screenshots

`docs/ui/screenshots/` holds the 2026-11-30 headless Linux renders: Arabic before and after (the
"after" predates the bundled fonts), all 12 styles in light and dark, Arabic, Hebrew and Cyrillic
with the bundled fonts, mixed-language styled messages, plain bubbles in many languages, and
three language showcase pages (`languages-pages.png`, before the bundled fonts).

## Known limits

- **Linux only**: GPUI's cosmic-text backend does not honour an explicitly requested
  `Noto Color Emoji` run, so an emoji falls back to the first installed font that has it. With
  GNU FreeFont installed, 🔥 💥 ✨ come out as monochrome outlines and flags as boxed letters.
  Present before this work; Android has no FreeFont.
- Other text inputs (search fields, dialogs) still use gpui-kit's `Input`: their text displays
  correctly, but they are left-aligned and their caret follows GPUI's logical model.
