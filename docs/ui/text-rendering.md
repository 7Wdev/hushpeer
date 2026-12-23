# UI text rendering: scripts, right-to-left text and styled messages

Status: built 2026-11-30 (UI session, owner requests). Linux rendering verified headless with
screenshots. Windows: the patched DirectWrite tests pass on a GitHub Windows runner and the
owner has run test builds; the 2026-11-30 style and composer changes are not yet seen on Windows.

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
- `crates/hushpeer-ui/src/smart_input.rs`, `SmartInput`: the composer editor (grows line by line,
  then scrolls; bidi-aware caret; IME, clipboard, undo; diacritic-by-diacritic Backspace). It also
  counts its lines at other widths (`set_width_probes`) for the toolbar below.
- `crates/hushpeer-ui/src/composer.rs`, floating toolbar: the tools fold to give the text room,
  one row up to two lines, a 2 × 2 grid from three lines (`GRID_LINES`), one column from six
  (`COLUMN_LINES`), where the input shows up to eight lines. Each layout is judged at its own
  input width, with one line of hysteresis, so it never undoes itself. Tools spring to their
  slots one after another and the bar's height springs at every new line (Material 3 Expressive
  springs, `TOOL_SPRING`, `BAR_SPRING`).
  The style chip (for example "Slant") sits inline, centred with the emoji button, while the
  tools are in one row; when they fold it springs up onto the input's top edge as a floating
  label, so the text keeps the whole width.
  Holding a tool keeps the Material button-group effect in every layout: it grows and its
  neighbours give way across its row and along its column (`toolbar_grid_deltas`, an
  owner-approved addition to `vendor/gpui-kit-material`, see its `HUSHPEER_PATCH.md`).
- `crates/hushpeer-ui/src/paragraph.rs`, `BidiParagraph`: plain text containing right-to-left
  letters. GPUI's own wrapper assumes glyphs advance left to right and garbles wrapped RTL lines on
  every platform, so this element breaks lines itself (logical order), shapes each line with a
  direction mark when needed, and right-aligns lines of an RTL paragraph. It honours
  `whitespace_nowrap`, `text_ellipsis` and `line_clamp`. `render_flag_text` uses it whenever the
  text contains an RTL letter, and GPUI's `StyledText` otherwise.
- `crates/hushpeer-core/src/bidi_labels.rs` (round 16): people's text inside the interface's own
  lines, see "Names, previews and labels" below. In the UI: `render_name`, `render_label`,
  `render_notice` and `render_preview` (`lib.rs`), `bidi::preview` and `bidi::preview_in`.
- `crates/hushpeer-ui/src/fx_text.rs`, `FxText`: the element behind every styled message. It
  shapes once and paints each effect layer glyph by glyph. Emoji take part in every layer: real
  colour in the face layer, a rounded silhouette (or round halo for glows) in the layer's colour
  elsewhere, since colour-emoji sprites cannot be tinted. Emoji runs use the emoji font in its
  normal style, so they are never italicised or emboldened.
- `crates/hushpeer-ui/src/funky_type.rs`: the 12 styles. Containers (Neon tube, Mono stamp, Ribbon
  pill, Editorial rules, Brush swash) are drawn here; glyph effects are in `fx_text.rs`.
- `crates/hushpeer-ui/src/style_matrix.rs`: preview-only page with every style in every language.
- `crates/hushpeer-ui/src/lib.rs`: `FontTable`, `font_candidates(script, role)`, `fx_font(style,
  script)`. One typeface per (script, role): Display, Serif, Script, Mono. Candidates list Windows,
  then macOS/iOS, then Linux/Android (Noto) names; the first installed wins.
- `crates/hushpeer-core/src/model.rs`: `ScriptKind` (33 scripts), `script_of`, `scripts_in`,
  `detect_dominant_script`, `SUPPORTED_LANGUAGES` (73 languages with a shoutout each, tested).

## Names, previews and labels

A bubble holds one text by one writer. A line of the chat list holds several: who wrote it, a
file's name, the message. Joined as plain text they were read as one text, and with Arabic or
Hebrew in them they came out wrong on every platform:

| Line | Before | Now |
|---|---|---|
| "إيلينا: محمد said he'll be late" | محمد first, then إيلينا | the sender first, then the message |
| "You: جربت iPhone 15 Pro؟" | an English line because of "You" | right to left, as its bubble |
| "ياسمين Khalil is typing..." | right to left, "..." in front | English, the name whole inside it |
| "Group voice · سهرة (Music night) 2026 (6) · 00:21" | "2026 (6)" away from the name | the name whole |
| a preview of another chat | judged by the chat on screen | judged by its own chat |

`bidi_labels` lays out each part on its own, in an isolate of its own direction:

- **A name** (person, chat, file) takes the direction of its first letter, like the box it was
  written in, or that of the direction mark in front of it, kept since round 17 when the box showed
  the other one (`name_as_written`). It never turns with the conversation. In a list it stays at the left, beside its
  avatar, in either direction (`render_name`); cut short, its "…" is at its end, on the left of a
  right-to-left name.
- **A label** is a sentence of the interface, in English, with names put in by `embed_name` and
  other words of a person by `embed_words` (`render_label`). Notices in a chat ("... joined the
  group") are stored that way when a name needs it; older ones are drawn as before.
- **A preview** (chat list, quote, pin, the banner over the composer) takes its message's
  direction with its own conversation's prior; the paragraphs of a message follow one another,
  each in its own direction.

The lines carry their whole layout as isolates, and `laid_out` draws exactly that, with every
level pinned (`display_line` would look for phrases again and move the colon behind a name). They
are for display only: copying, editing and sending use the message itself. **New code that shows a
name must use these functions, not `.child(name)`;** the kit's plain-string places (a dialog's
supporting text) cut wrapped names in the middle, so `dialogs.rs` draws those lines itself.

Short forms: `first_name` keeps names whole ("عبد الرحمن", "أبو عبد الله", "نور الدين",
"Dr. Sara", not "عبد", "أبو", "نور", "Dr."), and `initials` takes letters only ("مايا (Work)" is
"م", it was "م("), with two Arabic letters kept from joining into a word. A photo's or video's
title is its file name without the extension (`clean_media_title`): a date in it keeps its hyphens,
since "2024 05 12" as three numbers runs backwards in a right-to-left title.

**Search** (`hushpeer_core::search_key`, chat list and messages) finds a word however it is
spelled: with or without hamza, vowel points and tatweel, ة or ه, ى or ي, the Persian and Urdu
letters, and digits of either script. 60 000 mixed messages take 5 to 9 ms (an Arabic or
Hebrew word took about 26 ms before).

To see all of it: `--preview-names=mixed`, with any `--preview-menu` (`lightbox-photo` and
`lightbox-video` for the full-screen viewer) or none. A run with either
option writes nothing to disk (`HushpeerApp::keep_nothing`): the prototype files messages, pins
and mutes by chat title, so a renamed chat would have lost them.

## Bundled styled-text fonts

`crates/hushpeer-ui/assets/fonts/fx/` (57 fonts, 7.1 MB; `build.py`, `PROVENANCE.md`, OFL texts in
`licenses/`): one matched family per style, so a style has the same vibe on every platform and in
every bundled script (Persian, Urdu and Kurdish use the Arabic faces; Hindi, Marathi and Nepali
the Devanagari ones). Updated 2026-11-30 after the owner found mismatches (Wave in Arabic, Retro
sizes, light Indic text):

| Style | Latin | Cyrillic | Greek | Hebrew | Arabic | Devanagari | Bengali | Tamil | Thai |
|---|---|---|---|---|---|---|---|---|---|
| Slant, 3D Pop, Wave | Barlow Black It. | Rubik Black It. | Fira Sans Black It. | Rubik Black It. | Kufam Black It. | Noto Sans Black | Noto Sans Black | Noto Sans Black | Kanit Black It. |
| Neon, Sticker, Rainbow | Fredoka Bold | M+ Rounded ExtraBold | M+ Rounded ExtraBold | Fredoka Bold | Baloo Bhaijaan 2 | Baloo 2 | Baloo Da 2 | Baloo Thambi 2 | Mali Bold |
| Ribbon | Bricolage ExtraBold | Rubik Black | M+ Rounded ExtraBold | Rubik Black | Baloo Bhaijaan 2 | Baloo 2 | Baloo Da 2 | Baloo Thambi 2 | Mali Bold |
| Brush | Pacifico | Pacifico | Playpen Sans | Playpen Sans Hebrew | Aref Ruqaa | Kalam Bold | Galada | Kavivanar | Sriracha |
| Editorial | Playfair Display | Playfair Display | Noto Serif Display | Frank Ruhl Libre | Amiri Bold | Noto Serif | Noto Serif | Noto Serif | Noto Serif |
| Retro | Anton | Oswald Bold | Fira Sans Extra Cond. Black | Karantina Bold | Changa ExtraBold | Noto Sans Ext. Cond. Black | same | same | same |
| Mono | IBM Plex Mono | IBM Plex Mono | JetBrains Mono | IBM Plex Sans Hebrew | IBM Plex Sans Arabic | IBM Plex Sans Devanagari | Noto Sans Bold | Noto Sans Bold | IBM Plex Sans Thai |
| Glitch | Handjet (pixel) | Handjet | Handjet | Handjet | Handjet | Retro face | Retro face | Retro face | Retro face |

Georgian, Armenian and Ethiopic have a Noto Sans Black face for every heavy style (condensed for
Retro; Armenian Glitch uses Handjet); their Brush, Editorial and Mono, and Chinese, Japanese,
Korean and the remaining scripts, use the device's fonts from `FontTable` (CJK fonts are too large
to bundle). Bundled faces carry Latin (core Latin for the non-Latin faces), so mixed-language
messages stay in one family. Each face is one static instance marked Regular, requested at weight
400 upright.

Sizes: `build.py` measures each face's letters (Latin and Greek capitals; Hebrew letters without
ascenders; Arabic alef, lam, kaf and tah; the Devanagari and Bengali headline; the body of Tamil,
Thai and Georgian letters; Ethiopic letters; Armenian capitals). `fx_font` scales every style so
its letters stand at 0.70 of the base size times the script's ratio to Latin capitals in
harmonised designs (`script_ink_ratio`: Hebrew 0.86, Arabic 1.06 over the bundled multi-script
families; Devanagari 0.87, Bengali 0.89, Tamil 0.81, Thai 0.77, Georgian 0.79 measured on Noto
Sans). A face that serves the style's Latin too keeps its own balance. `style_size_factor` evens
the styles out against each other, and `optical_correction` fixes three faces whose measured
letters mislead (Changa 0.88, Karantina 1.10, Amiri 1.08), checked on the style matrix.

`build.py` keeps the shaping and default display features only (joining, conjuncts, marks,
kerning, contextual alternates); stylistic sets are never applied by the app.

## Effects that work in every script

- **Wave**: the vertical offset follows one sine along the reading direction (one wave every 3.1
  em), so the wave has the same shape in every script. Letters that stand apart (Latin, Cyrillic,
  Greek, Hebrew, CJK) bob one by one; joined and complex scripts (Arabic, the Indic scripts, Thai,
  ...) are drawn in 2-device-pixel vertical strips, each moved by the wave at its centre, so the
  strokes bend and stay joined. Colours alternate letter by letter (cluster by cluster) in every
  script.
- **Emoji** are drawn at the message's base size in every style (`FxSpec::emoji_scale`), not at
  the size of the style's typeface, and what follows them closes up.
- **Greek capitals** drop the tonos in the shouting styles (Πάμε → ΠΑΜΕ), as Greek all-caps
  setting does.

## Checking every combination

`--preview-menu=funky-matrix-<0..4>` (`style_matrix.rs`) draws all 12 styles in four languages
per page with the same phrase: English, Arabic, Hebrew, Russian; Persian, Urdu, Greek, Hindi;
Bengali, Tamil, Thai, Georgian; Chinese, Japanese, Korean, Amharic; mixed Arabic/Hebrew with
English and fully vocalised Arabic and Hebrew. Screenshots of the 2026-11-30 state are in
`docs/ui/screenshots/style-matrix-*.png`.

## Wrapping

No message runs past its room on one line. `FxText` and `BidiParagraph` answer GPUI's
min-content measurement by breaking as narrowly as they can (a word longer than the line is split
between letters), so a flex parent never sizes a bubble from the unbroken text; before painting
they lay out again if their stored layout was made for another width. Styled messages are capped
at a chat bubble's maximum width (`bubble_max_w` in `timeline.rs`, plus room for the effects).
`--preview-menu=chat-showcase-long` shows long words, links and long styled shouts.

## Performance

Text layouts are cached across frames (`layout_cache.rs`, a per-thread LRU keyed by everything
that shapes the layout: text, font, size, line height, colour, width, conversation direction):
`BidiParagraph` (2048 entries) and `FxText` (1024). The composer reuses its last layout while
nothing that shapes it changes (its spring animations re-render it every frame).

`--preview-menu=perf-<plain|styled>-<seconds>` fills the open chat with 4000 messages (plain
multilingual, or half of them styled in every style and 20 languages, with long words), scrolls
through it, and prints the CPU time of each frame (render to the end of paint; the GPU is not
included) and a per-section breakdown (`perf_spans.rs`), also written to `hushpeer-perf.txt` in
the working directory (Windows release builds have no console), then quits. On the 2026-11-30 build
container (Xeon 2.3 GHz, software Vulkan), mean / p99 per frame: plain 10.3 / 16.1 ms before the
caches, 7.1 / 10.8 ms after; half styled 8.7 / 14.2 ms before, 6.3 / 10.8 ms after. The code of
this workstream accounts for about 0.4 ms of a frame; most of the rest is the app re-rendering
and laying out the whole window on every scrolled frame (one `HushpeerApp` view).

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

Preview menus (desktop `main.rs`): `funky-matrix-<0..4>` (every style in every language, see
above), `funky-showcase-styles` (all 12 styles with emoji),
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

- Chinese, Japanese, Korean and the scripts without a bundled face use the device's fonts, so
  their weight and slant in the heavy and italic styles depend on the platform (DirectWrite
  synthesises bold and oblique; cosmic-text on Linux and Android does not).
- Slant, 3D Pop and Wave are upright in Devanagari, Bengali, Tamil, Georgian, Armenian and
  Ethiopic: these scripts have no italic designs, and drawing a synthetic slant strip by strip
  would cost tens of thousands of glyph draws per message with the 3D Pop extrusion.
- **Linux only**: GPUI's cosmic-text backend does not honour an explicitly requested
  `Noto Color Emoji` run, so an emoji falls back to the first installed font that has it. With
  GNU FreeFont installed, 🔥 💥 ✨ come out as monochrome outlines and flags as boxed letters.
  Present before this work; Android has no FreeFont.
