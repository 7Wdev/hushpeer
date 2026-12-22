# Hushpeer changes to the vendored gpui-kit-material

This copy is modified for Hushpeer. Earlier UI work added the Material 3 Expressive button-group
sibling press physics (`ToolbarButtonGroup`, commit `5dc08c9`).

## Press groups in rows, grids and columns (2026-11-30, owner-approved)

The composer's floating toolbar folds its tools from a row into a 2 x 2 grid and a column
(`crates/hushpeer-ui/src/composer.rs`), so the group press effect has to work along columns too.
`ToolbarButtonGroup` lays its buttons out in a row itself and only changes their width.

- `components/toolbar.rs`: `ToolbarButton` has a `height_delta` next to `width_delta`; its pill
  (`PILL + height_delta`) and target (`TARGET + height_delta`) follow it. New public
  `ToolbarButton::press_group(probe, width_delta, height_delta)` lets a caller that owns the
  layout drive the effect (the probe reports while the button is held, as in the group).
- `toolbar_grid_deltas(count, cols, pressed, ratio)` (exported from `components`): the held
  button grows by the same amount as in `ToolbarButtonGroup`; its neighbours in the same row
  give way in width, those in the same column in height, so every row and column keeps its
  length. For a single row it returns `ToolbarButtonGroup`'s widths.
- Existing callers are unchanged (`height_delta` is 0 unless `press_group` sets it).

Tests: `crates/hushpeer-ui/src/composer.rs`, `toolbar_layout_tests`
(`a_held_tool_grows_across_its_row_and_along_its_column`); the kit's own test suite does not
compile in this repository (its conformance reference files are not vendored).

## Search bar and text field around the caller's own editor (2026-12-22)

The search and name boxes use Hushpeer's editor (`crates/hushpeer-ui/src/smart_input.rs`), which
places caret, typing and deleting in text that mixes writing directions, inside the kit's own
search bar and text field.

- `components/search.rs`: `SearchField::around(id, focus, editor)` (`BarInput::Around`).
- `components/text_field.rs`: `TextField::around(id, focus, value, editor)` (`FieldInput::Around`).
- The kit draws the shape, label, icons and states; the editor paints its text and caret. Existing
  constructors and callers are unchanged.
