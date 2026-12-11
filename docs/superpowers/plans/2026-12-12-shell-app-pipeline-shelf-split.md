# Split `brightfield-shell` `app.rs`, `pipeline.rs`, and `shelf.rs`

Design record: [`docs/source-layout.md`](../../source-layout.md).

## Goal

Split three `brightfield-shell` files over 5,000 lines (`app.rs` at 7,641 lines, `pipeline.rs` at 6,004 lines, and `shelf.rs` at 6,451 lines) into child modules by concern with pure, behaviour-preserving moves, and remove all five `#[allow(clippy::too_many_arguments)]` suppressions in `pipeline.rs` in a separate commit. Every public item stays reachable at its existing path through `pub use` re-exports in the parent file.

## Non-goals

- No behaviour, UI, layout, or pixel-baseline changes.
- No refactoring of long functions inside moving commits.
- No changes to `protocol.rs`, `capture.rs`, `column_list.rs`, `data_grid.rs`, or `share_protocol.rs` (tracked in sibling stages).

## Calls made on Hugh's behalf

All calls below are reversible, preserve behaviour, and follow `docs/source-layout.md`:

1. **Module boundaries and names.**
   - `app/`: `controls.rs`, `editor.rs`, `interact.rs`, `navigation.rs`, `panes.rs`, `save.rs`, `shelf_edit.rs` (leaving `app.rs` with core `ChartDoc` state, lifecycle, layout/facts/present, `ModuleHost`, re-exports, and cross-module tests).
   - `pipeline/`: `compose.rs`, `handles.rs`, `live.rs`, `reshape.rs` (leaving `pipeline.rs` with `Composed`, controls, one-shot entry points, row counts, re-exports, and cross-module tests).
   - `shelf/`: `card.rs`, `list.rs`, `list_ui.rs`, `settings.rs` (leaving `shelf.rs` with `Binding`, `ShelfChannels`, `ShelfBand`, key helpers, re-exports, and `paint_words_tests`).
2. **Removing `pipeline.rs`'s five `too_many_arguments` suppressions.**
   - Drop the two stale `#[allow(clippy::too_many_arguments)]` attributes on `compose` (6 arguments) and `compose_with` (7 arguments), which are within Clippy's default threshold of 7.
   - Group the shared immutable composition inputs of `compose_from_results` and `compose_from_results_with_layout` into private `ComposeInputs<'a>` while keeping `&mut PlotPins` and `&mut Option<Vec<RightBand>>` as explicit `&mut` parameters.
   - Group the five resolved plot-axis settings passed to `inert_axis_instructions` into private `PlotAxisSettings<'a>`.
3. **`token_discipline.rs` allowlist path for `shelf-column-card`.**
   - Move `ColumnList::show_card` to `crates/brightfield-shell/src/shelf/card.rs` and update `OVERLAY_ALLOW` and its test in `crates/brightfield-shell/tests/token_discipline.rs` to target `src/shelf/card.rs` while verifying no other file in `src/shelf/` admits hand-rolled overlays.

## Tasks

### Task 1: Split `crates/brightfield-shell/src/app.rs` into child modules

- Create `crates/brightfield-shell/src/app/{controls,editor,interact,navigation,panes,save,shelf_edit}.rs` following `docs/source-layout.md` (present-tense `//!` header, four named `use` groups, no `use super::*`, minimal `pub(super)` widening, `pub use` re-exports in `app.rs`).
- Move unit tests that exercise only one child module into that child; keep cross-module tests in `app.rs`.
- Commit as a pure move commit.
- **Verify:** line-accounting script comparing base `app.rs` with `app.rs` + `app/*.rs` shows zero unexpected token/line diffs; `cargo xtask ci --step fmt`, `--step clippy`, `--step doc`, `--step comment-citations`; `cargo nextest run -p brightfield-shell --lib app::`.

### Task 2: Split `crates/brightfield-shell/src/pipeline.rs` into child modules

- Create `crates/brightfield-shell/src/pipeline/{compose,handles,live,reshape}.rs` with pure moves and `pub use` re-exports in `pipeline.rs`.
- Move isolated unit tests (`stacked_path_helpers_preserve_nested_suffixes` into `reshape.rs`, `compose_from_results` batch-assembly tests into `compose.rs`, keeping live/row-count cross-module tests in `pipeline.rs`).
- Commit as a pure move commit.
- **Verify:** line-accounting script comparing base `pipeline.rs` with `pipeline.rs` + `pipeline/*.rs` shows zero unexpected diffs; `cargo xtask ci --step fmt`, `--step clippy`, `--step doc`, `--step comment-citations`; `cargo nextest run -p brightfield-shell --lib pipeline::`.

### Task 3: Remove all five `#[allow(clippy::too_many_arguments)]` suppressions in `pipeline`

- In `pipeline.rs`: drop stale `#[allow(clippy::too_many_arguments)]` from `compose` and `compose_with`.
- In `pipeline/compose.rs`: introduce `ComposeInputs<'a>` for `compose_from_results` and `compose_from_results_with_layout`, and `PlotAxisSettings<'a>` for `inert_axis_instructions`; update callers in `pipeline.rs`, `pipeline/live.rs`, and `pipeline/compose.rs` keeping argument evaluation order unchanged.
- Commit separately from the Task 2 move commit.
- **Verify:** `rg -n "too_many_arguments" crates/brightfield-shell/src/pipeline*` returns empty; `cargo xtask ci --step fmt`, `--step clippy`, `--step doc`, `--step comment-citations`; `cargo nextest run -p brightfield-shell --lib pipeline::`.

### Task 4: Split `crates/brightfield-shell/src/shelf.rs` into child modules

- Create `crates/brightfield-shell/src/shelf/{card,list,list_ui,settings}.rs` with pure moves and `pub use` re-exports in `shelf.rs`.
- Update `crates/brightfield-shell/tests/token_discipline.rs` so `OVERLAY_ALLOW` and `a_second_hand_rolled_overlay_in_the_shelf_is_still_a_violation` target `src/shelf/card.rs` and reject hand-rolled overlays across the rest of `src/shelf/`.
- Commit as a pure move commit (plus the path-keyed test update required by `docs/source-layout.md`).
- **Verify:** line-accounting script comparing base `shelf.rs` with `shelf.rs` + `shelf/*.rs` shows zero unexpected diffs; `cargo xtask ci --step fmt`, `--step clippy`, `--step doc`, `--step comment-citations`; `cargo nextest run -p brightfield-shell --lib shelf::` and `cargo nextest run -p brightfield-shell --test shell token_discipline::`.

### Task 5: Fold layout docs, remove temporary plan, and run full verification

- Update `docs/source-layout.md` with the new `app/`, `pipeline/`, and `shelf/` module tables, the `ComposeInputs` and `PlotAxisSettings` parameter structs, and refreshed remaining file-count (3 files over 5,000 lines) and suppression-count (16 remaining) tables.
- Update `CLAUDE.md` (`docs/source-layout.md` one-liner) and any path comments in `docs/maps.md`, `docs/column-formats.md`, and `crates/` pointing at moved items.
- Delete `docs/superpowers/plans/2026-12-12-shell-app-pipeline-shelf-split.md`.
- **Verify:** `cargo xtask ci --step fmt`, `--step clippy`, `--step doc`, `--step comment-citations`; `brightfield-shell` unit and end-to-end suites (`shell`, `gpu`, `managed` as touched); PR gate `cargo xtask gate <pr>` green; `roborev review --branch --wait` closed Pass (`P`).
