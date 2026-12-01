# Standalone Chart Split Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task inline. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Allow `Split` (`⌘\`) on any live standalone Mosaic chart opened with no Protocol behind it to toggle its live rows grid beside the chart on the canvas, while keeping the standalone chart as one pane on open.

**Architecture:** Track standalone-chart split eligibility with two small helpers on `MeridianApp` (`standalone_chart_can_split` and `standalone_split_open`) over the existing `split_open` flag, starting `split_open` closed only when booting or adopting a standalone chart (`CanvasHolds::Chart` with `tiles.is_none()`). When split, render `draw_canvas_chart_pane` in `rects.hero` and `grid_pane_body` + `DATA` (`DataGridItem`) in `rects.grid` via a dedicated `draw_canvas_standalone_split` helper sharing `canvas_pane_rects`, `drag_canvas_split`, and the `rows_note` helper with `draw_canvas_pane_group`.

**Tech Stack:** Rust, `egui`, `brightfield-shell` (`window.rs`, `data_grid.rs`, `app.rs`), `brightfield-workbench`, `brightfield-keys`, `cargo test -p brightfield-shell`.

**Spec:** `docs/superpowers/specs/2026-12-01-standalone-chart-split-design.md`

## Global Constraints

- A standalone chart (`CanvasHolds::Chart`, `tiles.is_none()`) opens as one pane (`canvas_panes().panes.is_empty()`), with no baseline or layout churn.
- Protocol windows (including multi-step Protocols that open on the graph) still initialise `split_open = true`.
- Non-live (one-shot / still) standalone charts still refuse `split-canvas` with `SPLIT_NEEDS`.
- Closing a standalone split from either pane returns to the chart alone, moves `Workspace` focus off `DATA` back to `CHART`, and cancels any open foot-row prompt.
- Public repository hygiene: no private planning identifiers, local paths, or external product references in code, comments, docs, or commits.
- Before each commit: `cargo xtask ci --step fmt`, `cargo xtask ci --step clippy`, and touched tests. After each commit: `cargo xtask ci --step comment-citations` and `roborev wait <sha>`.

## Review Focus

1. **Closing a standalone split while the grid holds focus and an open foot-row field:** closing `split-canvas` must clear `DATA` focus back to `CHART` and cancel the open foot field, so subsequent `w` / `o` or cursor presses do not target an invisible grid (pinned in Task 1).
2. **Non-live (one-shot) standalone chart (`Boot::charts(compose_spec(...))`):** pressing `split-canvas` must refuse with `SPLIT_NEEDS` and leave the canvas as one pane rather than opening an empty still-frame grid (pinned in Task 1).
3. **Multi-plot standalone spec (`examples/dashboard.yaml` opened live):** opens as one pane, splits cleanly into `"map"` and `"grid"` without panicking or clipping to generated-dashboard `gutter + tile_width` math, and closes back to one pane (pinned in Task 1).
4. **Document transitions between standalone charts and Protocols:** opening a standalone chart after a split data-file Protocol starts unsplit, and opening a data-file Protocol after a closed standalone chart starts split (pinned in Task 1).
5. **Foot-row `where` filter in a split standalone chart:** pressing `w` in the split grid opens `FootField::Where` without error and submitting a filter narrows the rows shown without requiring a Protocol (pinned in Task 2).

---

### Task 1: Standalone chart Split toggle and two-pane canvas rendering

**Files:**
- Modify: `crates/brightfield-shell/src/window.rs` (constructor around line 4749, `documents_changed` around line 5354, `canvas_draws_grid` around line 8809, canvas draw branch around line 9260-9528, `split_canvas` around line 11180, new `draw_canvas_standalone_split` and shared `grid_rows_note` helper near line 23910)
- Test: `crates/brightfield-shell/tests/grid_spot.rs`

**Interfaces:**
- Consumes: `MeridianApp::canvas_holds`, `MeridianApp::tiles`, `MeridianApp::split_open`, `ChartDoc::is_live()`, `canvas_pane_rects`, `drag_canvas_split`, `draw_canvas_chart_pane`, `grid_pane_body`, `draw_chart_body`, `SPLIT_NEEDS`, `SPLIT_CANVAS`.
- Produces:
  - `fn MeridianApp::is_standalone_chart(&self) -> bool` (`matches!(self.canvas_holds, CanvasHolds::Chart) && self.tiles.is_none()`)
  - `fn MeridianApp::standalone_chart_can_split(&self) -> bool` (`self.is_standalone_chart() && self.charts.doc.is_live()`)
  - `fn MeridianApp::standalone_split_open(&self) -> bool` (`self.split_open && self.standalone_chart_can_split()`)
  - `fn draw_canvas_standalone_split(...) -> CanvasPanes` drawing `draw_canvas_chart_pane` in `rects.hero` and `grid_pane_body` + `DATA` + `rows_note` in `rects.grid`.

- [ ] **Step 1: Write failing tests in `crates/brightfield-shell/tests/grid_spot.rs`**

Add five tests covering live standalone chart open/split/close, grid-focused close clearing `DATA` focus and foot prompt, non-live standalone chart refusing Split with `SPLIT_NEEDS`, live multi-plot `examples/dashboard.yaml` splitting cleanly, and document transitions between standalone chart and data-file Protocol:

- `a_live_standalone_chart_opens_as_one_pane_and_splits_on_demand`
- `closing_a_standalone_split_from_the_grid_clears_grid_focus_and_foot_prompt`
- `a_non_live_standalone_chart_refuses_split_and_stays_one_pane`
- `a_live_multi_plot_standalone_spec_splits_with_its_rows_and_closes`
- `document_transitions_keep_protocol_split_open_and_standalone_unsplit`

- [ ] **Step 2: Run the new tests to verify they fail**

Run: `cargo test -p brightfield-shell --test grid_spot standalone`
Expected: FAIL (live standalone chart refuses Split and draws no `"grid"` pane).

- [ ] **Step 3: Implement standalone chart split in `crates/brightfield-shell/src/window.rs`**

1. Add `is_standalone_chart(&self) -> bool`, `standalone_chart_can_split(&self) -> bool`, and `standalone_split_open(&self) -> bool` beside `split_partner`.
2. Initialise `split_open` in `MeridianApp::new` (after `reconcile_canvas_holds()`, so `self.split_open = !self.is_standalone_chart()`) and in `documents_changed` (`self.split_open = !self.is_standalone_chart()`).
3. Update `split_canvas(&mut self, ctx: &egui::Context) -> bool`:
   - If `self.standalone_split_open()` is true: set `self.split_open = false`, `self.split_focus = NodeActivity::Chart`, cancel any open foot field (`self.charts.doc.foot_cancel()`), and if `self.ws().focus() == Some(PaneKey::new(DATA))` call `self.ws_mut().set_focus(PaneKey::new(CHART))`, request repaint, and return `true`.
   - If `self.standalone_chart_can_split()` is true (and not yet open): set `self.split_open = true`, `self.split_focus = NodeActivity::Chart`, request repaint, and return `true`.
   - Leave Protocol `split_partner()` open/close behaviour untouched.
4. Include `self.standalone_split_open()` in `canvas_draws_grid` (`window.rs:8809`).
5. In the canvas chart draw branch (`window.rs:9260-9486`), when `stacked.is_none()` and `self.standalone_split_open()` and `item == CHART`:
   - Reset `min_page_height`, `pane_views`, `wheel_taken`, `canvas_scroll`; set `charts.doc.grid_density = Some(GridDensity::Compact)`.
   - Draw via `draw_canvas_standalone_split(...)` returning `CanvasPanes` with `"map"` and `"grid"` panes plus `rows_note`, and run `canvas_split = drag_canvas_split(ui, body, canvas_split)`.
   - Extract a shared `grid_rows_note` helper used by both `draw_canvas_pane_group` and `draw_canvas_standalone_split` so off-screen column readout logic is not duplicated.

- [ ] **Step 4: Run tests, fmt, and clippy**

Run:
- `cargo test -p brightfield-shell --test grid_spot`
- `cargo test -p brightfield-shell --test activity_switcher`
- `cargo test -p brightfield-shell --test canvas_pane_group an_authored_spec_still_draws_one_pane`
- `cargo xtask ci --step fmt`
- `cargo xtask ci --step clippy`
Expected: all PASS with zero warnings.

- [ ] **Step 5: Commit and verify citations and roborev**

Commit `crates/brightfield-shell/src/window.rs` and `crates/brightfield-shell/tests/grid_spot.rs`, then run `cargo xtask ci --step comment-citations` and `roborev wait <sha>`.

---

### Task 2: Restore `operation_start::a_window_with_no_protocol_still_opens_the_where_field` and test foot-row filtering

**Files:**
- Modify: `crates/brightfield-shell/tests/operation_start.rs:195-215`

**Interfaces:**
- Consumes: `split-canvas` palette verb on `OpWindow::on_live_chart("scatter.yaml")` from Task 1.
- Produces: unignored `a_window_with_no_protocol_still_opens_the_where_field` test plus a test verifying a submitted `where` expression filters rows in the standalone split grid.

- [ ] **Step 1: Unignore `a_window_with_no_protocol_still_opens_the_where_field` and add filtering assertion**

In `crates/brightfield-shell/tests/operation_start.rs`:
1. Remove the `#[ignore = ...]` attribute on `a_window_with_no_protocol_still_opens_the_where_field`.
2. Open the split when `win.app.chart_doc().grid_drawn().is_none()` via `win.palette("split-canvas")`.
3. Add a test `a_window_with_no_protocol_filters_rows_from_the_where_field` that opens `scatter.yaml`, splits via `split-canvas`, applies a `where` view (`weight > 70`), and asserts the grid row count narrows to the matching subset (9 of 16 rows) without any Protocol error.

- [ ] **Step 2: Run the operation_start tests, fmt, and clippy**

Run:
- `cargo test -p brightfield-shell --test operation_start`
- `cargo xtask ci --step fmt`
- `cargo xtask ci --step clippy`
Expected: all PASS, 0 ignored in `operation_start`.

- [ ] **Step 3: Commit and verify citations and roborev**

Commit `crates/brightfield-shell/tests/operation_start.rs`, then run `cargo xtask ci --step comment-citations` and `roborev wait <sha>`.
