# Interactive Spine, Step + Output Split, and Live Query Inspection Design

Date: 2026-12-19
Status: Approved (2026-12-19)

## Intent and the why

Brightfield's navigator spine lists everything a Protocol reads, does, and produces across three widths (`Thin`, `List`, and `Graph`). Today, working through it splits step logic from live output and leaves step-only rows flat:

- In `List` width, maker step rows jump straight to their output table's Grid while burying the step's SQL read-only inside Console › Editor, and step-only rows (`check:`, `measure:`, or steps that make no node) stay flat under the pointer and ignore clicks.
- Tabular assets still carry a redundant indented `grid` sub-row beneath the table row in `List` width, and clicking a step mark in `Thin` width or a table node in `Graph` rail width does not consistently open immediate outputs or step views for step-only rows.
- SQL steps cannot be edited live beside their output anywhere in the window, and the Inspector's `Step` section starts folded beneath chart sections (and behind the `Columns` tab on Grid views).

The design goal is responsiveness and transparency: every choice an explorer makes in the spine should visibly react (following the principle that a tool feels rewarding to the degree it recognises and responds to choices and actions), moving through outputs should feel immediate like a sheet stack, and editing SQL should give instant, live feedback with no write-run-wait loop and no hidden backend.

This spec covers **Project 1 of a four-project arc** that unifies SQL, operators, and the Protocol graph across four altitudes:

1. **Project 1 (this spec):** Full spine reactivity across `Thin`, `List`, and `Graph` widths; a live-editable **Step + Output split** canvas view backed by a warm whole-table DuckDB preview and `arc sql rewrite`; cursor-to-AST clause/expression highlighting, CTE-under-cursor live preview, and statement-scoped SQL completions; and picked-step marking on the Protocol graph with the `s` key.
2. **Project 2 (follow-on, cross-repo with `arcform`):** Hand-in-hand bidirectional SQL and arcform operator evolution (expanding `arc sql recognise` in-process across core operations, rendering operator glyphs in the graph/spine/editor, keeping Operation forms and live SQL synced with no hard swap, and surfacing parsed inputs, outputs, functions, and macros when SQL grows past a single operation).
3. **Project 3 (follow-on):** Nested expression tree breakdown in the preview grid's column headers (unfolding computed expressions into sub-expression columns with live values).
4. **Project 4 (follow-on):** Operator tagging, grouping, graph altitudes, and an upgraded wide Graph view (topology backdrop, runtime flow animation, and execution/grouping interaction).

## Goals

1. **Zero dead clicks in the spine:** Every row naming a thing (`Asset`, `Step`, `Column`, plus `Model` where a model pane is present) draws the hover fill and answers a click; captions (`Caption`, `Unjoined`) stay flat.
2. **Immediate outputs on table and `Thin` clicks:** Clicking any tabular asset row in `List` or `Graph` width, or any step mark in `Thin` width, immediately switches the canvas to show that table's output (Grid), removing the redundant indented `grid` sub-row from `List` width.
3. **First-class Step + Output split:** Clicking a step row in `List` width picks that step (highlighting every spine row belonging to it) and opens `CanvasHolds::Step { step }`: the step's logic on top and its live output beneath.
4. **Live-editable Instant SQL for SQL steps:** Editing any writable SQL step (model, check, or measure) runs against a warm whole-table isolated DuckDB preview (exact results up to 256 MiB, millisecond cancellation, fade-don't-clear on errors, live column statistics band following the preview) and saves in place via `arc sql rewrite` with `⌘S`.
5. **Live query inspection and scoped SQL completions:** Cursor-to-AST span mapping from DuckDB 2.0's `json_serialize_sql` plus a Rust SQL lexer highlights the active `SELECT`/CTE clause and the expression under the cursor, previews whichever CTE or subquery the cursor is inside, and powers statement-scoped SQL completions (tables, CTEs, in-scope columns with types, DuckDB functions/macros, keywords).
6. **Reactive Protocol graph and visible Step Inspector:** Whenever the Protocol graph is visible (main `Graph` canvas or left-rail `Graph` width), the picked step draws as its marked edges (`AssetInk::pick_edge`) in a second pass with its read and written assets tinted (`AssetInk::part_border`, `AssetInk::part_plane`), rest of graph left at rest, framed in view, reachable by `s`, and described immediately in an unfolded `Step` section of the Inspector.

## Non-goals

- **No running a step from its spine row:** Run stays in the title band (`⌘↩`).
- **No Console Run log / Problems filtering for a picked step:** Console diagnostic tabs stay Protocol-wide.
- **No changes to join-pick spine mode:** While an operation asks for a second table (`spine_pick.is_some()`), candidate dimming and selection rules stay as built.
- **No new `arc` run-record fields:** Step timings/attempts beyond what `arc` already records are unchanged.
- **No expanding `arc sql recognise` beyond `filter-rows` in this project:** Project 1 shows a quiet recognition badge whenever `arc sql recognise` matches (today `filter-rows`) and delegates rewriting to `arc sql rewrite`; broader multi-operation recognition and bidirectional Operation-form sync belong to Project 2.
- **No nested expression-tree column headers in the preview grid:** Belongs to Project 3 (though `sql_ast` in Project 1 keeps expression nodes intact so Project 3 builds straight on it).
- **No editable `op:` parameter sliders or graph grouping/animation:** `op:` steps display their existing read-only `step_values` visual readout in `StepPane` here; graph altitudes, grouping, topology background, and runtime animation belong to Project 4.

## Anti-goals (what would make this a failure)

- **Sampling that silently lies about aggregates:** Live previews must run against warm whole tables (within the 256 MiB / 2 GB / 30 s preview limits), never a silent 5,000-row storage-order prefix that makes `COUNT` or `AVG` wrong without warning.
- **Flashing or blanking the grid on every incomplete keystroke:** While SQL is temporarily invalid mid-edit, the last valid preview rows remain visible and faded beneath a single calm inline DuckDB error line.
- **Silently dropping unsaved SQL edits:** Switching spine rows, tabs, or closing the window must never discard dirty SQL buffers without keeping them per step or prompting on close.
- **Breaking real DuckDB 2.0 SQL idioms:** `FROM`-first queries, `GROUP BY ALL`, `SELECT * EXCLUDE (...)`, `COLUMNS(...)`, chained CTEs, and DuckDB macros must parse and inspect cleanly without false syntax errors.
- **Burying Step facts in the Inspector:** Clicking a step while the Inspector is open must show the Step section immediately, never folded behind irrelevant Chart sections.
- **Locking or corrupting the Protocol's DuckDB file during live typing:** Live preview runs strictly on an isolated, external-access-locked in-memory connection; disk writes happen only on explicit Save (`⌘S`) or auto-save before Run (`⌘↩`) via `arc sql rewrite`.

## Prerequisites

- **`arcform` `check:` and `measure:` rewrite support:** Extend `arc sql rewrite` in `arcform` so it rewrites `check:` and `measure:` step SQL files in place (preserving step name, `arcform.yaml` slot, and history) in addition to `sql:` steps, and bump Brightfield's pinned `arcform` commit before wiring `check:` and `measure:` saving in Project 1.

## Constraints

- **Public repository hygiene:** No private planning identifiers or external company product comparisons in code comments, commit messages, PR descriptions, or surviving docs.
- **Chrome architecture (`docs/chrome.md`):** Respect the seven declared regions; keep the open header to two rows (one collapsed); never draw a keycap or hint for an unbound/unfed key; use `meridian_design` / `meridian_egui` tokens and components without ad-hoc stand-ins.
- **Editor architecture (`crates/brightfield-shell/src/editor.rs`):** Build the SQL editor on `egui::TextEdit` + custom `LayoutJob` layouter (no external code-editor crate), reading colours directly from `meridian_design::semantic(dark)` and using `Access::ReadOnly` styling (full-contrast copyable text, never `ui.disable()`) for unwritable steps.
- **Key registry discipline (`crates/brightfield-keys`):** Every new key binding (`s` for `pick-step`) is declared once in the registry. Bare `s` is already `split-column` in `BindingContext::Grid`, so `pick-step` binds to `s` in `BindingContext::Protocol` (fed on the Graph canvas and when the Spine holds focus via `⌘B`) and never collides with Grid.
- **Safety boundaries (`crates/brightfield-engine/src/preview.rs`):** Keep the 256 MiB file limit, 2 GB memory limit with spilling disabled, 30 s query deadline, external access locked off after table load, and read-only single-query gating for preview execution.
- **Bounded layouts and narrow viewports:** Both panes of the `StepPane` vertical split, the completion popup, and the spine list must bound their scroll areas and remain usable at minimum rail and window widths.

## Approaches weighed

| Approach | Summary | Trade-offs | Decision |
|---|---|---|---|
| **1. Dedicated `StepPane` + DuckDB-parser AST service** | Exclusive `Pick { Asset \| Step }`; `CanvasHolds::Step { step }` vertical split (live `TextEdit` SQL editor on top, `DataGrid` + `PREVIEW_STATISTICS` below); `WarmPreview` extended to snapshot Protocol DB tables; `sql_ast` pairs DuckDB 2.0 `json_serialize_sql` with a Rust SQL lexer for spans, CTE rewriting, and catalog-scoped completions; `⌘S` saves via `arc sql rewrite`. | Touches `CanvasHolds`, `OpenPlaces`, `reconcile_canvas_holds`, `status_lead`, and `ribbon.rs`; requires thorough DuckDB lexer/span tests. | **Chosen.** Gives SQL + live rows a first-class home, handles 100% of DuckDB 2.0 syntax truthfully, and builds the exact engine layer Projects 2 and 3 extend. |
| **2. Reuse `Grid` + auto-expanded `Console › Editor`** | No `CanvasHolds::Step`; clicking a step opens its output table in Grid and expands the bottom Console's Editor tab with editable SQL. | Smaller `window/` diff, but puts SQL *below* rows (inverted from Instant SQL), collides with `Run log`/`Problems`/`Versions`/YAML in the console, and handles `op:`, unrun, and multi-output steps poorly. | Rejected. |
| **3. `StepPane` using `sqlparser-rs` for AST spans** | Same UI and engine split as Approach 1, using `sqlparser-rs` (`DuckDbDialect`) for native AST spans instead of `json_serialize_sql`. | Avoids a custom span aligner, but `sqlparser-rs` lags DuckDB 2.0 idioms (`FROM`-first, `GROUP BY ALL`, `EXCLUDE`, `COLUMNS`, macros), breaking live inspection on real DuckDB queries. | Rejected. |

## Detailed design

### 1. Selection model and spine behaviour

#### Exclusive pick (`crates/brightfield-shell/src/protocol.rs`, `brightfield-protocol`)

- Replace `ProtocolModel.selected: Option<AssetId>` with an exclusive `Pick`:
  ```rust
  #[derive(Clone, Debug, PartialEq, Eq)]
  pub enum Pick {
      Asset(AssetId),
      Step(StepId),
  }
  ```
- Picking a step clears any picked asset (and `on_column_row`); picking an asset clears any picked step. Existing `selected() -> Option<&AssetId>` remains as a convenience accessor returning `Some(id)` only for `Pick::Asset(id)`, plus `picked_step() -> Option<&StepId>` and `pick() -> Option<&Pick>`.
- Update `selected_step()` (`protocol/queries.rs`) to return `Some(step)` directly under `Pick::Step(step)`, and the producing step of `id` under `Pick::Asset(id)`. `removable_step()` keeps its existing filters (recorded, not fixed, not a load) over `selected_step()`, so `Selected::Step` in `window/situation.rs`, `d d` in `feed_column_chord`, and the palette's `remove-step` all act on the picked step shown in the spine (pinned by an end-to-end test clicking a removable step row in List width, pressing `d d` with the Spine focused, and asserting removal is drafted and palette availability agrees).
- When `Pick::Step(step)` is active, every `SpineRow` with `role == SpineRole::Step && label == step` sets `selected = true` so multi-row steps (such as `load` appearing above five tables in `edgar_gleif`) draw the picked cursor fill and focus bar on every one of their rows.

#### Spine widths (`crates/brightfield-shell/src/protocol/spine.rs`, `outline_pane.rs`, `protocol.rs`)

- **List width:**
  - Remove the redundant indented `SpineRole::View` (`grid`) sub-row beneath tabular assets in `spine_units`. `NodeView::Grid` remains on the graph's view chips and in `CanvasHolds::View`, and the pane header's segmented control (`Grid ⌥⌘G` | `Chart ⌥⌘C`) remains the switcher between activities.
  - `default_senses_click(row)` returns `true` for `SpineRole::Asset | SpineRole::Step` (dropping `SpineRole::View` now that `spine_units` emits no `grid` sub-row; `outline_row` already senses clicks on `SpineRole::Column`, and `SpineRole::Model` continues to be handled by the `spine_override` branch where a model pane exists, never marked clickable with no handler). `SpineRole::Caption` and `SpineRole::Unjoined` stay inert and flat.
  - **Table / tabular asset click (`AssetKind::is_tabular()`):** Sets `Pick::Asset(id)` and immediately opens `CanvasHolds::View { node: id, view: NodeView::Grid }` (recording it in `OpenPlaces`).
  - **Dashboard / Chart asset click:** Sets `Pick::Asset(id)` and opens `CanvasHolds::Dashboard { node, table }` (existing behaviour).
  - **Report asset click:** Sets `Pick::Asset(id)` and opens `CanvasHolds::Report { node }` (existing behaviour).
  - **File / Source / Family / Opaque asset click:** Sets `Pick::Asset(id)`. If the canvas currently holds `Graph`, stays on `Graph` and frames the node; otherwise leaves the canvas on its current view while updating the Inspector to describe that asset (and if the user clicks a clickable `Writes`/`Reads` pill or switches to `Graph`, they jump immediately).
  - **Step row click (`SpineRole::Step`):** Sets `Pick::Step(step)` (whether or not the step has run), leaves any panel-tile gallery cleanly via `deselect_panel_tile_cleanly`, and opens `CanvasHolds::Step { step }`.
  - **Multi-source `ModelDoc` (`spine_override`):** When a Protocol has a `model.ossie.yaml` and the spine renders under `spine_override`, step clicks route to the step's output table (matching `Thin` width, using `step_target_table`) so they are no longer dead ends; extending `ModelPlace` and document-swapping to host `StepPane` inside `ModelDoc` is a follow-on.
  - **Spine-pick mode (`spine_pick.is_some()`):** Unchanged; only candidate tables sense clicks and non-candidates stay muted.
- **Thin width (`draw_thin_spine`):**
  - Clicking a step mark immediately shows that step's output: if `step_target_asset` resolves to a tabular node, sets `Pick::Asset(id)` and opens `CanvasHolds::View { node: id, view: NodeView::Grid }`; if it resolves to a Dashboard/Report, opens that Dashboard/Report; if the step produces no output node (e.g. a `check:`, `measure:`, or in-place step), sets `Pick::Step(step)` and opens `CanvasHolds::Step { step }` so no `Thin` dot is ever a dead click.
  - `focused_thin_step` highlights the step matching `Pick::Step(step)` directly when a step is picked, falling back to the focused asset's producing step as today.
- **Graph width (`draw_rail_graph_over`):**
  - Clicking a tabular node sets `Pick::Asset(id)` and opens `CanvasHolds::View { node: id, view: NodeView::Grid }`; Dashboard/Chart opens Dashboard; Report opens Report; non-tabular nodes set `Pick::Asset(id)`.
  - Renders through the shared `render_asset_graph_with_marks` with `picked_step` passed in (and included in `RailGraphKey`), so picking a step in `List` or via `s` also highlights its edges and read/written assets in the rail DAG.

#### `CanvasHolds::Step` and `OpenPlaces` (`crates/brightfield-shell/src/window/boot.rs`, `spine.rs`, `window.rs`)

- Add `CanvasHolds::Step { step: StepId }` and `Place::Step(StepId)` (tab label `<step> · Step`, activity `"Step"`).
- `CanvasHolds::shows(&self, row)`:
  - For `Self::View { node, .. }`: update to match the table's `SpineRole::Asset` row (`row.role == SpineRole::Asset && row.id.as_ref() == Some(node)`), as the `Dashboard` and `Report` arms already do, so removing the `grid` sub-row keeps both the List on-canvas bar and `focused_thin_step`'s fallback working cleanly. Update existing `brightfield-shell` tests (such as `navigator_spine` and `spine_widths`) that click or assert on the removed `grid` sub-row in the same change, and add an end-to-end test clicking a table row in `List` width and asserting that its `Asset` row draws the on-canvas bar while Grid holds the canvas.
  - For `Self::Step { step }`: returns `true` for `row.role == SpineRole::Step && row.label == *step` (so a step row shows the on-canvas bar when another row is hovered/inspected, and the picked bar when picked).
- `CanvasHolds::node(&self)` returns `None` for `Self::Step { .. }` (a step is not a single asset; Inspector and step-values queries read `Pick::Step` directly).
- `reconcile_canvas_holds`: Handle `CanvasHolds::Step { step }` as an **early return at the top of `reconcile_canvas_holds`** (alongside `CanvasHolds::Report`, BEFORE `graph_takes_the_canvas` and the `model.table().is_none()` fallback), returning early whenever `model.graph_collapsed.seams.contains_key(step) || model.graph_full.seams.contains_key(step) || model.is_typed(step)`. Otherwise an unrun manifest-only Protocol with no open chart document would immediately reset `Step` back to `Graph` or `Chart` on the next frame. Also keep `CanvasHolds::Graph` live when `graph_reached_from` was `CanvasHolds::Step { step }` and that step still exists, so the `graph` chip round-trips cleanly between `Step` and `Graph`. Include an end-to-end test clicking a step row on an unrun manifest-only Protocol with no chart document and verifying the canvas still holds `Step` across subsequent frames.
- `status_lead`: Shows `<step> · Step` (plus `modified` when dirty, or active CTE name when cursor is in a CTE).
- `ribbon.rs`: Maps `CanvasHolds::Step { .. }` to a clean contextual tab (`Step · <step>`).

### 2. The `StepPane` canvas view

#### Layout and header

- **Pane header and `node_in_focus` alignment:**
  - Left: breadcrumbs `<step>` (or `<step> › <active_output>` for single/selected output), followed by a segmented activity switcher: **`Step`** (active) plus **`Grid ⌥⌘G`** and **`Chart ⌥⌘C`** **only when the step has a tabular output**.
  - Map `CanvasHolds::Step { step }` in `node_in_focus()` (`window/canvas_panes.rs`) to `FocusedNode::Table(<active_output>)` using the exact same active-output predicate as the header breadcrumb and output tabs (and `None` when the step has no tabular output, drawing neither the `Grid`/`Chart` segments nor their keycaps). That guarantees `show-grid` (`⌥⌘G`) and `show-chart` (`⌥⌘C`) share one availability and target predicate with the rendered switcher (pinned by an end-to-end test pressing `⌥⌘G` on a `Step` canvas and asserting the canvas holds that output's `Grid`).
  - Right: trailing metadata `<model path or op@version>` · `<state/duration>` (dropped cleanly before crowding the switcher on narrow viewports).
- **Vertical split:** Draggable horizontal divider (default 42% top / 58% bottom, min 120 pt each, clamped safely when window height shrinks). Divider ratio persists in session state.

#### Top pane: Logic surface by step kind

1. **SQL steps (`SeamKind::Sql`, `SeamKind::Check`, and `SeamKind::Measure`):**
   - **Graph seam consistency:** Add `SeamKind::Measure { model: String }` in `brightfield-protocol` so offline manifest loading (`graph.rs`) and post-run contract loading (`contract_graph.rs`) both represent measure steps consistently instead of mapping them to `Sql` offline and `Opaque` post-run.
   - **Buffer lifecycle, document-swap reset, and two-writer guard:** Opening a recorded step loads its SQL file from disk (or `StepView::sql_text` for contract-only steps) into a per-step `StepSqlBuffer { saved: String, current: String, dirty: bool, conflict_armed: bool, writable: bool, path: Option<PathBuf> }`. Whenever the window reloads or moves within the same Protocol (`documents_changed_reloading` / `documents_changed_within`), dirty buffers stay untouched in memory and clean (`!dirty`) buffers refresh their `saved` and `current` text from disk. **Document-swap reset (`documents_changed`):** on every real document swap (Open, Home, or front-door link where the Protocol changes, after the `Leaving` guard has resolved dirty buffers), clear all `StepSqlBuffer`s, `Pick::Step`, cached `WarmPreview` connections, and prefix-replay caches so buffers can never leak between Protocols that share a step name (pinned by an end-to-end test opening two Protocols sharing a `load` step sequentially and asserting the second Protocol's `StepPane` shows its own SQL, plus an end-to-end test editing a step, closing its tab with `⌘W`, clicking another table in the same Protocol to trigger an in-place reload, and asserting the dirty edit stays intact). `StepPane` is the sole writer for step SQL files: while `CanvasHolds::Step` holds the canvas, Console › Editor's read-only `step_sql` path returns `None` so two surfaces never show the same SQL at once (keeping Console › Editor's read-only view only when viewing a table's `Grid`). Before writing via `arc sql rewrite`, verify `buffer.path` resolves inside the current Protocol's `manifest_dir` and compare the file currently on disk against `buffer.saved`, following the full `brightfield_model::spec_save` two-writer guard: the **first `⌘S`** after an external disk change sets `conflict_armed = true`, leaves disk untouched, and shows a conflict notice ("Changed on disk since the editor read it; press ⌘S again to overwrite or Reload from disk"); a **second consecutive `⌘S`** forces the write through `arc sql rewrite` and clears `conflict_armed`; clicking **Reload from disk** in the status strip discards the local edit and reloads `saved`/`current` from disk (any edit after arming clears `conflict_armed` so a new conflict re-arms before overwriting). While any dirty buffer has an unresolved conflict, `Run ⌘↩` aborts with that conflict notice pointing at overwrite or reload (pinned by an end-to-end test modifying the file on disk while dirty, asserting the first `⌘S` leaves disk untouched, the second `⌘S` writes the buffer, and Reload from disk restores the disk text). Opening an unsaved `TypedStep` (created from the statement palette and not yet written to `arcform.yaml`) edits that pending `TypedStep` in place in memory and saves it via `arc sql record` when the Protocol saves.
   - **Writable vs read-only (including Protocol trust gate):** Writable only when the Protocol lives in a writable folder on disk (`manifest_dir` present and file writable) **and is trusted** (`docs/hand-written-protocols.md`). In a restricted (untrusted) Protocol, the SQL editor renders in `editor.rs`'s `Access::ReadOnly` treatment (full-contrast selectable/copyable text, `read-only` pill, no `⌘S`), no `WarmPreview` opens, no Protocol DuckDB attaches, and no local files pre-load; the bottom pane shows the same "needs trusting" prompt as `Restricted::run_refused`. Editing, live preview, and `⌘S` activate once the reader trusts the Protocol (pinned by an end-to-end test clicking a step in an untrusted Protocol and asserting no preview runs and Save is unavailable). Embedded/contract-only Protocols and unwritable files use the same `Access::ReadOnly` treatment with no `⌘S`.
   - **Editor widget (`crates/brightfield-shell/src/step_editor.rs`):** Built on `egui::TextEdit::multiline` inside a bounded vertical/horizontal scroll area with a line-number gutter and a custom `LayoutJob` layouter using `meridian_design::semantic(dark)` tokens:
     - Syntax colours for SQL keywords, string literals, numbers, comments, operators, and identifiers.
     - **Clause wash:** Pale focus tint over the character span of the active `SELECT` / CTE body containing the cursor (`sql_ast::CursorAnalysis::active_select_span`).
     - **Expression box:** Subtle warm outline/tint over the innermost expression, function call, or table reference under the cursor (`sql_ast::CursorAnalysis::active_expr_span`).
     - Tab key inserts two spaces (or accepts an open completion); `⌘S` saves via `arc sql rewrite`; `Esc` dismisses an open completion popup (or falls through when closed).
   - **Scoped SQL completions popup:**
     - Opens automatically after typing 1+ identifier characters (or after `.` on a table alias/name) or on `Ctrl+Space`, anchored directly below the cursor's screen rect (flipped above if near the bottom of the top pane).
     - Items show label, kind glyph (`table`, `cte`, `col`, `fn`, `kw`), and type leaf (e.g. `DOUBLE`, `VARCHAR`) from the warm DuckDB schema.
     - `Up`/`Down` navigate, `Tab` or `Enter` inserts/replaces the identifier prefix at the cursor, `Esc` closes without mutating text.
   - **Status strip (between top editor and bottom output):**
     - Left: preview status pill (`✓ Instant preview · <target> · <N> rows`, `Updating…`, or `Unrun upstream`), plus a quiet recognition badge (`Recognised: filter-rows`) whenever `arc sql recognise` recognises the current statement, plus a `Modified · ⌘S to save` tag when dirty.
     - On syntax or binder error: replaces the status pill with one calm inline error line showing DuckDB's message in warning/critical ink while keeping the last valid output rows faded below.
     - For a SQL query with CTEs: compact clickable CTE chips (`CTE: parsed`, `final SELECT`) synced both ways with the editor cursor (moving the cursor updates the active chip; clicking a chip moves the cursor to that CTE and previews it).
2. **Operator steps (`SeamKind::Op`):**
   - Top pane renders `crate::step_values::draw_step_values` (`arc step describe` visual bars, chips, reads, and writes) inside a bounded scroll area, reusing the existing `StepDescriptions` background worker.
3. **Command and opaque steps (`SeamKind::Command`, `SeamKind::Opaque`):**
   - Top pane shows the step's kind, `Why` description, reads/writes pills, and any degrade/issue explanation cleanly.

#### Bottom pane: Live Output surface

- **SQL and Operator steps with tabular output:** Renders Brightfield's existing `DataGrid` + live `PREVIEW_STATISTICS` column band (histograms, valid/missing bars, ranges profiled over the actual previewed rows on the worker).
  - **CTE-under-cursor preview:** When the cursor sits inside a CTE (or selectable subquery), the bottom grid previews that CTE's rows and column stats. Moving the cursor back to the outer `SELECT` previews the final output.
  - **Multi-output SQL steps** (e.g. a script with several `CREATE OR REPLACE TABLE` statements such as `edgar_gleif`'s `load`): A compact strip of output table tabs lets the analyst pick any table the step produces; moving the cursor into one statement of a multi-statement script automatically follows that statement's output.
  - **Fade-don't-clear:** When the current SQL text fails to parse or bind, the last valid rows and column headers stay visible at reduced opacity rather than flashing blank.
- **Check steps (`SeamKind::Check`):** Bottom pane previews the check query live in `DataGrid`; 0 returned rows renders a calm "0 failing rows · check passes" state; 1+ rows shows the failing rows immediately.
- **Measure steps (`StepKind::Measure`):** Bottom pane previews the measure query's single result row alongside the previous comparison run's delta where available.
- **Unrun / missing-upstream fallback:** When an upstream step requires an unrun command/network/operator output not yet present in the Protocol's DuckDB or local files, the bottom pane shows a calm notice naming the missing upstream step and `Run ⌘↩` while keeping the SQL editor, AST highlights, and static completions live.

#### Saving edits in place (`arc sql rewrite`), `Run ⌘↩`, and closing guards

- **Prerequisite in `arcform`:** Extend `arc sql rewrite` in `arcform` so it rewrites `check:` and `measure:` step SQL files in place (preserving step name, `arcform.yaml` slot, and history) in addition to `sql:` steps, and bump Brightfield's pinned `arcform` commit before wiring `check:` and `measure:` saving.
- **Saving (`⌘S` / Save button):**
  1. `⌘S` (`save_everything`) saves all dirty writable SQL step buffers across the window: for recorded `sql:`, `check:`, and `measure:` steps, invoke `arc_with_args(runner, dir, &["sql", "rewrite", "--step", step, "--", buffer])` (omitting `--dir` because `arc_with_args` already runs in `dir`, matching `operation.rs`'s `record_sql` convention; verify the `--step` flag name against `arc sql rewrite --help` when the prerequisite pin bump lands), and `arc sql record` for unsaved `TypedStep`s, alongside any other unsaved Protocol drafts.
  2. On success: updates `saved = current`, clears `dirty`, bumps `step_values_revision` and invalidates cached previews, reloads the Protocol manifest/graph so lineage changes (e.g. reading a new table or adding a CTE) appear immediately in the spine and graph, and marks the step and its downstream dependents `Stale` via `EditOverlay` until `Run ⌘↩` runs.
  3. On refusal (e.g. syntax error or `arc` refusal): keeps the offending buffer dirty, preserves any earlier steps that succeeded, and surfaces `arc`'s exact message in the status strip.
- **`Run ⌘↩` with dirty SQL buffers:** Pressing `Run ⌘↩` while any SQL step buffer is dirty first auto-saves all dirty SQL buffers via `arc sql rewrite` (and `arc sql record` for pending `TypedStep`s), then starts `arc run`. If any dirty buffer fails to parse or is refused by `arc`, `Run` aborts before executing `arc run`, focuses that step, and shows the error in the status strip so `Run` never silently executes stale SQL on disk.
- **`⌘W` and `closing.rs` guard:**
  - Closing a dirty `Step` tab with `⌘W` closes the tab silently while keeping the dirty buffer in memory (the step remains in the spine with its unsaved dot, so re-clicking the step restores the edits).
  - Navigating away from the document (Home, Open, Reload, or window close) feeds dirty step SQL buffers into `has_unsaved_work()` and Brightfield's existing `Leaving` guard (Save / Close without saving / Cancel). Save writes all dirty buffers first; Close without saving discards dirty step SQL buffers (without archiving partial SQL into chart Versions).

### 3. Engine layer (`crates/brightfield-engine`)

#### Multi-step warm preview (`preview.rs`)

- Add `WarmPreview::open_from_protocol_db(open: ProtocolPreviewOpen<'_>)` (carrying `db_path`, `tables`, `later_in_place_tables`, `protocol_dir`, `granted_paths`, `params`, `step_sql`, `upstream`, `file_limit`, `stop`, `extensions`, `db_gate: &ProtocolDbGate`, and `snapshot_revision`) in `crates/brightfield-engine/src/step_preview.rs`:
  - Opens an isolated in-memory DuckDB connection.
  - **Lock coordination with `arc run`:** Attaches `db_path` in `READ_ONLY` mode (when present on disk and no `arc run` is active), copies the requested upstream tables into in-memory tables (subject to the 2 GB memory cap and 30 s deadline), and detaches `db_path` immediately once the copy finishes. Because a DuckDB `READ_ONLY` attach still holds a file lock while copying, `Run ⌘↩` must signal `PreviewStop` on any in-flight preview and wait for `db_path` to detach before launching `arc run`. Conversely, while `arc run` is running, previews reuse already-copied warm tables where available and otherwise show a calm "Run in progress" state if attaching `db_path` is refused on a lock.
  - **Local file readers and `ARC_PARAM_*` in step SQL:** Before locking `enable_external_access = false`, inspects the step's SQL for literal local file-reader calls (`read_csv`, `read_parquet`, `read_json_auto`, including globs and reader options) whose paths resolve inside the Protocol folder or existing step `depends_on` grants (within the 256 MiB total cap), pre-loads each into an in-memory table, and rewrites those calls in the preview query to read the in-memory tables. Substitutes `arcform.yaml` `params:` defaults (or last-run parameter values) for `getenv('ARC_PARAM_*')` expressions in the preview query. Then locks `enable_external_access = false` before running any user SQL. If an edit introduces a brand-new ungranted path or remote URL, external access stays locked and the preview shows a calm notice saying `Run ⌘↩` reads new external sources (and when a step is unmodified and its output table already exists in `db_path`, reads the materialised table directly).
  - **In-place mutation honesty and snapshot isolation:** Because `db_path` holds the state after the last full run rather than each intermediate pre-step snapshot, if the step being previewed (or a later step in the Protocol) mutates one of its input tables in place (`meta.in_place` or a step that both reads and overwrites the same table without an earlier upstream copy in `db_path`), the pre-step state of that table cannot be recovered from `db_path`; show a calm notice ("This step modifies `<table>` in place; Run `⌘↩` to preview") and no rows rather than silently running against post-step rows. Where pre-step inputs are available (such as an earlier statement in the same multi-statement script creating `a` before an intermediate statement runs `CREATE OR REPLACE TABLE a AS SELECT ... FROM a`), keep pristine copies (or run each replay and preview inside `BEGIN … ROLLBACK`) so repeated previews always start from the identical snapshot and never drift per keystroke. Pin both paths in engine tests: (1) a multi-statement script where statement 1 creates `a`, statement 2 self-referentially replaces `a`, and statement 3 selects from `a`, previewing statement 3 twice and once more after an edit inside statement 3 and asserting identical rows; and (2) a single self-referential step whose input exists only in `db_path`, asserting it returns the in-place notice and no rows.
  - Reuses existing `WarmPreview` whole-table exact reads, `PreviewStop` ~10 ms cancellation, and post-page column profiling (`PREVIEW_STATISTICS`).
- **Multi-statement scripts (e.g. chained `CREATE OR REPLACE TABLE` statements such as `tier.sql`, plus macros/variables):** Inside the external-access-locked in-memory connection (matching `PreviewOp::Model`'s safety boundary), when the cursor sits in statement `k` of a multi-statement script, `WarmPreview` replays preceding `CREATE [OR REPLACE] [TEMP|TEMPORARY] {TABLE|VIEW|MACRO}`, `CREATE TYPE`, and `SET VARIABLE` statements `1..k-1` first and **caches that replayed prefix state keyed on `(warm_snapshot_revision, prefix_sql_1_to_k_minus_1)`** so typing inside statement `k` runs only statement `k`'s `SELECT` (inside `BEGIN … ROLLBACK`, rebuilding the prefix only when statements `1..k-1` or the warm snapshot change). Side-effecting statements (`COPY`, `ATTACH`, `EXPORT`) remain refused, and any unreplayable earlier statement is reported cleanly in the preview strip rather than letting statement `k` fail with a confusing binder error.
- Add a lightweight schema-introspection method on `WarmPreview`: returns the list of warm table names and their `(column_name, type_name)` pairs via `DESCRIBE`, plus cached DuckDB scalar/aggregate/table function names from `duckdb_functions()`, to feed scoped SQL completions without touching the UI thread.
- **Debounce / responsiveness:** Re-run previews on a short debounce (50 ms on typing; 0 ms when clicking a CTE chip or moving the cursor between CTEs without editing text), cancelling any in-flight preview immediately via `PreviewStop`.

#### Cursor-to-AST and CTE rewriting (`crates/brightfield-engine/src/sql_ast.rs`)

- **Rust SQL lexer:** Tokenises DuckDB 2.0 SQL accurately into byte-span tokens (`Identifier`, `QuotedIdentifier`, `Keyword`, `Number`, `String`, `DollarString`, `LineComment`, `BlockComment`, `Punct`, `Operator`).
- **Span alignment against `json_serialize_sql`:**
  - Strips any leading `CREATE [OR REPLACE] [TEMP|TEMPORARY] {TABLE|VIEW} <name> AS` wrapper (remembering its byte offset so spans map back to the user's buffer verbatim) or isolates the active statement in a multi-statement script by semicolon token boundaries.
  - Parses the inner query via DuckDB 2.0's `json_serialize_sql`.
  - Walks the AST (CTEs in `cte_map.map`, nested `SELECT_NODE` / `SET_OPERATION_NODE` subqueries, `select_list`, `from_table`, `where_clause`, `group_expressions`, `modifiers`, function calls, column refs) and aligns each node's `query_location` with the lexer token stream to compute exact `(start, end)` byte spans.
- **Outputs (`CursorAnalysis`):**
  - `active_select_span: Option<Range<usize>>` (for the pale wash).
  - `active_expr_span: Option<Range<usize>>` (for the warm expression box).
  - `active_cte: Option<String>` and `ctes: Vec<CteSpan { name, span, body_span }>` (for CTE chips and CTE-under-cursor preview).
  - `preview_sql: String`: the rewritten read-only `SELECT` to execute against `WarmPreview` (when the cursor is inside CTE `k`, emits `WITH <cte_1>, ..., <cte_k> SELECT * FROM <cte_k>`; when in the outer query, emits the full query).
  - `completion_scope: CompletionScope`: AST-derived cursor context (`TableRef` after `FROM`/`JOIN`, `QualifiedColumn(qualifier)` after `alias.`, `Expression { tables_in_scope, ctes_in_scope }` inside `SELECT`/`WHERE`/`GROUP BY`/`ORDER BY`/`ON`/`HAVING`/`QUALIFY`) plus the current identifier prefix span.
- **Multi-statement scripts:** Splits by top-level `;` tokens; `CursorAnalysis` inspects whichever statement holds the cursor and previews its `SELECT` body (stripping `CREATE TABLE ... AS`).

### 4. Protocol graph marking, framing, and keyboard (`brightfield-protocol`, `brightfield-render`, `brightfield-shell`, `brightfield-keys`)

- **Parallel lanes (`crates/brightfield-protocol/src/layout.rs`):** Extend `EdgeRoute` with `vias: Vec<StepId>` (collecting every distinct non-empty `via` folded into a `(from, to)` lane, while keeping `via: Option<StepId>` as the first for backwards compatibility) so two steps connecting the same asset pair both highlight cleanly when picked.
- **Three visual states on `AssetInk` (`crates/brightfield-render/src/asset_scene.rs`):**
  - `part_border(self) -> Color`: `borders.focus` (stroke width `1.5`).
  - `part_plane(self, base: Color) -> Color`: `base` mixed 10% toward `borders.focus`.
  - `pick_edge(self) -> Color`: `borders.focus` (stroke width `2.0`, drawn in a second pass after all rest edges so shared channels draw whole; chevrons on picked edges draw in `pick_edge`).
  - Pass `picked_step: Option<&StepId>` into `render_asset_graph_with_marks`. The step's part is every node that is a `from` or `to` endpoint of any edge with `vias.contains(step)` (plus any node whose `node.step == Some(step)`, and for step-only check/measure steps, the nodes their edges read). Rest of the graph stays at rest (not dimmed). No node is added and no re-layout runs.
  - Include `picked_step` in both `CanvasKey` and `RailGraphKey`.
- **Framing the part (`crates/brightfield-shell/src/protocol/canvas_pane.rs`):** When a step is picked while the Graph canvas is active (or switched to), compute the bounding box of all nodes in the step's part and scroll to centre that box in the viewport (clamped to the graph's extent), gated on `frame_gen` so manual scrolling is never fought.
- **Keys (`crates/brightfield-keys`, `protocol/nav.rs`, `protocol/queries.rs`):**
  - Register `pick-step` bound to `s` in `BindingContext::Protocol` (scores: frequency 3, mnemonic 5, convention 3).
  - Fed both on `CanvasHolds::Graph` (`feed_events`) and when the Spine holds focus (`feed_column_chord` via `⌘B`), never colliding with Grid's `s` (`split-column`).
  - Picks the step that produces the selected (or canvas-held) asset; on an external input with no producer, picks the first step that reads it. From the Graph, `s` marks that step on the Graph (staying on Graph so keyboard exploration of the Graph is fluid; `protocol-drill-in` (`Enter`) handles `Pick::Step` by narrowing the scope graph to the induced subgraph of the step's read and written assets, and `protocol-drill-out` (`Esc`/`Backspace`) pops that scope back to the full graph using the existing registry verbs with no second binding; pressing `h`/`j`/`k`/`l` steps to the nearest neighbour of the step's first output/input asset and returns to `Pick::Asset`). From the focused Spine outside the Graph, `s` opens `CanvasHolds::Step { step }`.
  - Add `s step` to `graph_grammar_line` in the status band.
  - `StepsSheet` (`S`): Opening `S` lands its cursor on `picked_step` if one is set; moving `j`/`k` in `S` keeps `picked_step` synced with the sheet's cursor row.

### 5. Right rail: Inspector visibility and Step facts (`crates/brightfield-shell/src/inspector.rs`, `protocol/inspector_pane.rs`, `brightfield-protocol/src/panel.rs`)

- **Section visibility (`window/frame.rs`, `inspector.rs`):** Pass `chart: !doc.is_empty() && !matches!(self.canvas_holds, CanvasHolds::Graph | CanvasHolds::Step { .. })` (and `column: ... && !matches!(...)`) into `InspectorSelection`. When the canvas holds `Graph` or `Step`, chart-only sections (`Column`, `Reads`, `Parameters`) step aside; additionally, on transition to a new `Pick::Step` when no `Operation` form is active, open `Section::Step` and close any sections drawn above it (`Column`, `Reads`, `Parameters`) so `sections_open` unfolds `Section::Step` reliably without fighting manual collapses on subsequent frames.
- **Empty-state gate and `StepFacts` dispatch (`protocol.rs`, `protocol/inspector_pane.rs`, `brightfield-protocol/src/panel.rs`):**
  - Update `ProtocolModel::has_selection(canvas_node)` to return `true` under `Pick::Step(step)` whenever `step` exists in `graph_collapsed.seams`, `graph_full.seams`, or `typed`, so `InspectorPane::empty_state` returns `None` instead of `"Nothing selected"`.
  - Branch `InspectorPane::ui` on `doc.model.pick()`: render `StepFacts` under `Pick::Step(step)` and `InspectorFacts` under `Pick::Asset(id)` (or `canvas_node` fallback). Pin with an end-to-end test picking a step in `List` width and separately pressing `s` on the `Graph` canvas, asserting the `Step` section draws the step's name, `Why`, `Reads`, and `Writes` rather than the `"Nothing selected"` empty state.
  - Add `StepFacts` in `brightfield-protocol/src/panel.rs` built directly from `graph.seams`, `statuses`, `steps`, `stale: bool`, and `graph.edges` (so it works offline/unrun as well as after a run while keeping `brightfield-protocol` decoupled from shell types):
  - Step name, kind (`sql`, `op`, `check`, `measure`, `command`, `opaque`), `Why` (`Seam::description`), Transform (operator `name@version` or SQL model path from `SeamKind`, never the bare `"SQL model"` placeholder), Status (`ok`, `failed`, `skipped`, `up to date`, `not run`, `stale`) + skip reason, `Reads` (list of `(AssetId, label)`), and `Writes` (list of `(AssetId, label)`).
  - No `Address` field and no `y` yank hint for a picked step (a step has no dotted asset address; `y` on a picked step is a no-op).
  - `Reads` and `Writes` render as clickable pills in `InspectorPane` that jump directly to that asset's Grid (or select non-tabular files).
  - For `SeamKind::Op`, `inspected_operator_step` also reads `Pick::Step(step)` directly so `step_values` populate in both `StepPane` and Inspector.
  - Empty-state text updated to mention step rows alongside nodes and asset rows.

## Calls made on the owner's behalf

Please check these while reviewing; each is reversible:

1. **Multi-output steps in `StepPane`:** Show output table tabs at the top of the bottom pane (defaulting to the first written table, and following the statement under the cursor in multi-statement scripts).
2. **`Thin` dot clicks on step-only rows (`check:`, `measure:`, in-place steps):** Because these produce no output table, clicking their `Thin` dot opens `CanvasHolds::Step { step }` rather than doing nothing.
3. **`s` pressed on the Graph canvas vs focused Spine:** On the Graph canvas, `s` picks and highlights the step *on the Graph* (so keyboard DAG navigation stays in flow, with `Enter` narrowing to its part and `Esc` widening). From the focused Spine outside the Graph, `s` opens `CanvasHolds::Step { step }`.
4. **`y` on a picked step:** No-op (and no Address field in Inspector), since a step has no dotted asset address.
5. **Preview debounce:** 50 ms on text edits (0 ms on cursor-only CTE moves), relying on `PreviewStop` (~10 ms cancellation) for burst typing.
6. **File/Source row click in `List`:** Selects the asset and shows its facts in the Inspector without tearing down the current Grid/Chart canvas (unless already on Graph, where it frames the node).
7. **`StepsSheet` (`S`) cursor sync:** Moving `j`/`k` in the Steps sheet keeps `Pick::Step` synced so the sheet and spine never disagree.
8. **Dirty step SQL across `⌘S`, `⌘W`, and `closing.rs`:** `⌘S` saves all dirty SQL buffers across the window; `⌘W` on a dirty `Step` tab closes the tab silently while keeping the buffer in memory (marked on the spine row); Home / Open / Reload / window close trigger the existing `Leaving` guard (where "Close without saving" discards dirty step SQL rather than writing partial SQL into chart Versions).
9. **Unsaved `TypedStep` editing in `StepPane`:** Opening an unsaved `TypedStep` edits it in place in memory and saves via `arc sql record` on `⌘S`, rather than treating it as read-only.
10. **Local file readers, `ARC_PARAM_*`, and multi-statement scripts in `WarmPreview`:** Pre-load declared/Protocol-local file-reader calls and substitute `params:` defaults before locking external access (falling back to the DB snapshot when unmodified or a calm notice on new ungranted/remote paths), and execute preceding `CREATE TABLE`/`VIEW` statements `1..k-1` inside the locked memory DB for multi-statement scripts.
11. **`SeamKind::Measure`:** Add a `Measure` variant in `brightfield-protocol` so offline manifest and post-run contract graphs agree on measure steps.

## What is left to the builder

- Exact module layout and file splits inside `crates/brightfield-engine/src/sql_ast.rs` and `crates/brightfield-shell/src/step_editor.rs` (respecting `docs/source-layout.md`'s 5,000-line ceiling).
- Exact token colour choices from `meridian_design::semantic(dark)` for SQL syntax classes, the clause wash, and the expression highlight box (must pass contrast checks in both light and dark modes).
- Exact layout geometry and keyboard focus handoff between `TextEdit` and the completion popup (ensuring `Up`/`Down`/`Tab`/`Enter`/`Esc` are consumed cleanly before `TextEdit` processes them when the popup is open).
- Worker thread lifecycle and caching strategy for `WarmPreview` instances across step switches: a locked `WarmPreview` (`SET lock_configuration = true`) can never attach `db_path` or read new files again, so reuse a warm connection only while the Protocol DB revision and the set of required upstream tables and granted local file reads are already loaded in it; whenever switching steps or editing SQL introduces a table or granted file not yet copied, open a fresh connection on the worker, load, lock, and swap it in while keeping the previous rows faded on screen.
- Test organisation across `brightfield-engine` unit tests (lexer, span aligner, CTE rewrite, `open_from_protocol_db`, scoped completions), `brightfield-protocol` unit tests (parallel `vias`, `StepFacts`), `brightfield-render` tests (three `AssetInk` states, two-pass edge paint), and `brightfield-shell` end-to-end and snapshot tests (`navigator_spine`, `spine_widths`, `workflow_graph_baseline`, plus a new `step_pane.rs` test file declared in the `shell` suite's root and GPU snapshot tests in the `gpu` suite's root per `docs/shell-tests.md`, covering both `edgar_gleif` and a data-file / multi-step Protocol).
