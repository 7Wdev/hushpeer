# Material 3 Expressive (M3E) Design Contract (Hushpeer)

Reference: <https://m3.material.io/blog/building-with-m3-expressive> and vendored `gpui-kit-material` (`m3.material.io` specs).

All current and future UI components in Hushpeer MUST strictly follow Material 3 Expressive guidelines:

## 1. Leading Icons in Lists & Menus (Do / Don't)
- **DO** render leading icons in list items and vertical menus as clean, bare `20dp`–`24dp` Material Symbols directly on the row surface (`gap: 12dp–16dp`, `px: 12dp–16dp`).
- **DON'T** wrap list item or menu item icons in rounded-square or tinted pill background boxes — icon boxes add visual clutter and compete with true hero containers (avatars, FABs, and `IconButton`s).
- Reserve circular or shaped icon containers strictly for standalone `IconButton`s, FABs, avatars, and prominent media/badge headers.

## 2. Expressive Segmented Lists & Tonal Containment
- **DO** use **M3 Expressive Segmented Lists** (`16dp` outer corners, `4dp` inner corners, `2dp` inter-item gap, `SURFACE_CONTAINER` / `SURFACE_CONTAINER_HIGH` tonal fills) for stacked action/settings rows rather than cramming items behind hairline dividers inside outlined boxes.
- **DO** separate distinct semantic groups (such as permanent deletion vs. regular actions) using an `8dp–12dp` spatial group gap rather than a faint grey divider line.
- **DO** apply M3E shape morphing on press/selection (e.g., segmented list items rounding toward `16dp` on press, `ButtonGroup` / `ToolbarButtonGroup` neighbor-aware width expansion).
- **DON'T** rely on `OUTLINE_VARIANT` borders alone to convey hierarchy or touch targets; use tonal surface layering (`SURFACE_CONTAINER_LOW` -> `SURFACE_CONTAINER` -> `SURFACE_CONTAINER_HIGH` -> `SURFACE_CONTAINER_HIGHEST`).

## 3. Semantic Color Hierarchy (Do / Don't)
- **Neutral / Maintenance actions** (e.g. `Clear chat`, `Pin`, `Mute`, `Copy`, `Read all`):
  - Bare icon: `ColorRole::ON_SURFACE_VARIANT`
  - Headline: `ColorRole::ON_SURFACE`
  - Supporting text: `ColorRole::ON_SURFACE_VARIANT`
  - Hover state layer: `ON_SURFACE` at 8% over the item container.
- **Caution / Reversible Exit / Restriction actions** (e.g. `Leave group`, `Block contact`):
  - Bare icon & headline: `ColorRole::WARNING` (distinct warm amber role guaranteed readable across all 20 themes)
  - Hover state layer: `ColorRole::WARNING_BG`
  - **DON'T** color exit or block actions with `ColorRole::ERROR` — keep them visually distinct from permanent data destruction.
- **Irreversible Destructive actions** (e.g. `Delete chat`, `Delete message`):
  - Reserved **exclusively** for permanent, irreversible removal.
  - Bare icon & headline: `ColorRole::ERROR`
  - Subtle resting tint (when isolated as a segmented destructive action): `blend(SURFACE_CONTAINER_HIGH, ERROR_CONTAINER, 0.24)`
  - Hover state layer: `ColorRole::ERROR_CONTAINER` (paired with `ON_ERROR_CONTAINER` or high-contrast `ERROR`).
- **DON'T** hardcode hex colors where a `ColorRole` token exists; always pair container roles with their matching `ON_*` roles across both light and dark modes.

## 4. Vertical Menus
- Standard vertical menus sit on `SURFACE_CONTAINER_LOW` / `SURFACE_CONTAINER_HIGHEST` with `16dp`–`20dp` outer corners, `40dp`–`44dp` rows, `12dp` item corner radius, `20dp` bare leading icons, and `8dp` separation before destructive groups.
- **DON'T** embed unrelated switches or inputs inside a single menu item row; keep menu choices focused and scannable.

## 5. Motion Physics & Display-Hz Fidelity
- Use Material 3 Expressive spring tokens (`MotionToken::FastSpatial`, `DefaultSpatial`, `FastEffects`) for all state, shape, and reveal transitions, always obeying `DISPLAY_HZ_RULES.md` (zero FPS caps, hardware VSync only).
