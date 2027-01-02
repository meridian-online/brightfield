# Model Screen Part 3: Three-Level Layout, Global Rails, Inline Add Join, and Explicit Two-Tier Save Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver the complete three-level Model screen in `brightfield-shell`: dominant Model diagram with inline `+ Add join` popover and plain copy, narrowed foldable bottom strip (`All joins`, `Rules first`, unmatched/matched, `Every pair`) with Console auto-yield, Model join and table inspectors mounted in global `INSPECTOR_RAIL`, global `LEDGER_RAIL` (Console) enabled on Model view, and explicit two-tier `Save ⌘S` / `Keep as a step` + `Run` staging with read-only live CTE previews and staged two-pass `Rediscover`.

**Architecture:** Builds on Part 1 (`JoinSummaryView`, `KeyWordRule`, `derived: true` sync) and Part 2 (`join_ui/` module family, `model_scene` in-edge pills and soft dimming). Adds `join_ui/inspector.rs` for Model's right rail, wires `window/frame.rs`, `window/situation.rs`, `window/status.rs`, and `window/filled.rs` to host Model inside global `INSPECTOR_RAIL` and `LEDGER_RAIL`, replaces Model's buried add-join flow with an inline popover offering `Source tables` and `Derived tables`, and introduces in-memory staging (`has_analyst_edits`, `has_pending_discovery`, `.discovery/staged.ossie.yaml`, and live CTE `Open in Grid` previews).

**Tech Stack:** Rust, egui/eframe, `brightfield-workbench` (`arrangement.rs`), `meridian_design` / `meridian_egui`, `egui_kittest`, `cargo nextest`.

**Spec:** `docs/superpowers/specs/2027-01-02-model-screen-design.md` (this plan implements Sections 1, 4 UI, 5, and the Model host parts of Section 7, and folds the completed spec into `docs/chrome.md`, `docs/model-joins.md`, `docs/model-roles-and-combined-tables.md`, and `changelog.d/`).

**Estimated size:** ~2,450 lines of code and tests (Part 3 of 3).

## Global Constraints

- Uses Brightfield's global `INSPECTOR_RAIL` (`INSPECTOR_RAIL_WIDTH`, `INSPECTOR_RAIL_MIN_WIDTH`, `Collapse::To(chrome::rail_selector_height())`, `⌘⌥B`) and global `LEDGER_RAIL` (`Run log | Problems | Versions | Editor | Tests`) with existing `meridian_design` tokens (`surfaces.frame`, `surfaces.raised`, `radius::PANEL`, `meridian_design::semantic`). Passes `tests/region_gate.rs`, `tests/two_tones.rs`, `tests/token_discipline.rs`, and `tests/minimum_size.rs` at `960 x 640`.
- Strictly one filled button per screen following `window/filled.rs` (`Save ⌘S` while `has_analyst_edits` is true -> `Run ⌘↩` when saved steps are unrun/stale -> none at rest). `⌘S` is printed ONLY on `Save`, never on `Keep as a step`.
- Plain analyst vocabulary throughout: `Model file` (no `Ossie file`), `Keep as a step` (no `Materialise as Protocol step`), `Needs role` (no `unclear`), `multiplies rows` (no `fan-out`), `Every pair` (no `Cartesian product`), plain tooltips on `Fold into…` and table roles, thousands-separated row counts.
- Public repository hygiene: no private planning identifiers or local paths in code, comments, tests, or commits; run `cargo xtask ci --step fmt`, `--step clippy`, touched `cargo nextest` tests (including `shell` and `gpu` suites), and `--step comment-citations` after committing.

## Review Focus

1. **Non-Model command gating while `self.protocol.doc` stays populated behind `ModelDoc`:** pressing Grid/Chart/Step shortcuts or inspecting `window_situation` while on Model view must NOT enable Grid/Chart/Graph/Asset/Step commands, while Model, Console, `Run`, and `Save` commands remain active. Pinned in Task 2.
2. **Console auto-yield and manual-resize preservation:** opening `LEDGER_RAIL` when remaining `CANVAS` height is `< 480 pt` folds the bottom strip to `36 pt`; closing Console restores its earlier height UNLESS the analyst manually toggled or dragged the strip while Console was open. Pinned in Task 3.
3. **`⇄ Flip` direction across join kinds:** flipping `countries -> world_cities` (`Left`) to `world_cities -> countries` keeps `Left`, moves per-side mappings/exclusions/word rules/clean-step refs with their respective table, updates default prefix if unchanged from `world_cities_`, and updates output rows + plain sentence live before Save; hidden on `Cross`. Pinned in Task 1.
4. **Two-pass `Rediscover` with and without analyst edits:** initial open full-pass persists cleanly to `model.ossie.yaml` when `has_analyst_edits == false` (leaving no filled Save button); explicit `Rediscover` writes `.discovery/staged.ossie.yaml` so sample -> full runs without mutating `model.ossie.yaml` and offers `Apply discovery` / `Discard` (or `Merge proposals` / `Keep my edits` when `has_analyst_edits == true`). Pinned in Task 5.
5. **`Open in Grid` on a staged or saved-but-unrun join + derived table actions:** clicking an unmatched row or `Open in Grid` opens a read-only live CTE preview with zero disk writes and zero `arc run` calls; derived table cards remain joinable and openable in Grid while `Fold into…`, `Split`, `Retype column…`, and `Leave out` are disabled with the plain explanation. Pinned in Tasks 4 and 5.

---

### Task 1: Model right-rail join inspector (`join_ui/inspector.rs`) and `⇄ Flip` direction

**Estimated diff:** ~540 lines of code and tests.

**Files:**
- Create: `crates/brightfield-shell/src/join_ui/inspector.rs`
- Modify: `crates/brightfield-shell/src/join_ui/mod.rs`
- Modify: `crates/brightfield-shell/src/join_ui/state.rs`
- Test: unit and `egui_kittest` tests in `join_ui/inspector.rs`

**Interfaces:**
- Consumes: `JoinSummaryView`, `venn::{draw_venn_grid, draw_match_balance_bars}`, `JoinWorkbenchState`, `JoinWorkbenchMode`, `meridian_design` tokens.
- Produces:
  - `JoinWorkbenchAction::{FlipDirection, KeepAsStep, SaveModel, ResetStagedEdits}`
  - `JoinWorkbenchState::flip_direction(&mut self)` (swaps `left_table`/`right_table`, clause sides, per-side mappings/exclusions/word rules, updates default prefix if `<old_right>_`, preserves `self.kind`)
  - `inspector::draw_model_join_inspector(ui, state, summary, out_cols, dirty, is_materialised, filled_save, mode) -> Vec<JoinWorkbenchAction>` drawing: header (`<left> → <right>`, `Edit keys`, `⇄ Flip` hidden on Cross), `Match balance` / `Rows included`, `Join type` (7 Venn glyphs + plain sentence), `Can this join be trusted?` (3 checks from `JoinSummaryView`), `What it makes` (step name, output rows, prefix, column-kind coloured output columns), and pinned footer (`Reset`, plain `Keep as a step`, `Save ⌘S` filled iff `filled_save`).

- [ ] **Step 1: Write failing tests in `join_ui/inspector.rs`**

Assert:
1. `flip_direction_preserves_join_kind_moves_per_side_fixes_and_updates_default_prefix` (Review Focus #3).
2. `inspector_hides_flip_and_unmatched_check_on_cross_join`.
3. `inspector_never_draws_cmd_s_on_keep_as_a_step_and_fills_save_only_when_dirty`.
4. `inspector_omits_right_columns_and_prefix_on_semi_and_anti`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo nextest run -p brightfield-shell --lib join_ui::`
Expected: FAIL. Cost: ~12 s.

- [ ] **Step 3: Implement `join_ui/inspector.rs` and `flip_direction`**

Keep vertical layout bounded inside `ScrollArea::vertical()` above the pinned footer so every section stays reachable at `960 x 640`.

- [ ] **Step 4: Run tests and lint**

Run: `cargo nextest run -p brightfield-shell --lib join_ui:: && cargo xtask ci --step clippy`
Expected: PASS. Cost: ~20 s.

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-shell/src/join_ui/
git commit -m "Add Model right-rail join inspector and flip-direction support in join_ui"
```
Run `cargo xtask ci --step comment-citations` (Expected: PASS, ~2 s).

---

### Task 2: Mount Model in global `INSPECTOR_RAIL` and enable global `LEDGER_RAIL` (Console)

**Estimated diff:** ~520 lines of code and tests.

**Files:**
- Modify: `crates/brightfield-shell/src/window/frame.rs`
- Modify: `crates/brightfield-shell/src/window/model_pane.rs`
- Modify: `crates/brightfield-shell/src/window/situation.rs`
- Modify: `crates/brightfield-shell/src/window/status.rs`
- Modify: `crates/brightfield-shell/src/window/protocol_versions.rs`
- Modify: `crates/brightfield-shell/src/window/filled.rs`
- Modify: `crates/brightfield-shell/src/window/rails.rs`
- Test: `crates/brightfield-shell/tests/region_gate.rs`, `crates/brightfield-shell/tests/minimum_size.rs`, `crates/brightfield-shell/tests/model_pane.rs`

**Interfaces:**
- Consumes: `inspector::draw_model_join_inspector`, `model_inspector::draw_table_inspector`, `arrangement::{INSPECTOR_RAIL, LEDGER_RAIL}`.
- Produces:
  - Model view renders its join inspector or table inspector inside global `INSPECTOR_RAIL` (sharing `⌘⌥B`, resize persistence, collapse stub, and `region_gate` accounting) and renders global `LEDGER_RAIL` (`Run log | Problems | Versions | Editor | Tests`, defaulting `Versions` to Protocol versions) + status-band run-status trigger (updating both `window/status.rs::draws_the_rails` and `window/protocol_versions.rs::console_can_draw`).
  - `ModelDoc` keeps `self.protocol.doc` populated from `ModelDoc`'s Protocol dir; `window_situation` gates Grid/Chart/Graph/Asset/Step selections and conditions on `model_pane.is_none()` while wiring `ModelDoc`'s `has_analyst_edits` into `has_unsaved_work` and `window/filled.rs`.

- [ ] **Step 1: Write failing tests in `tests/model_pane.rs` and `tests/region_gate.rs`**

Assert:
1. `model_view_mounts_global_inspector_and_ledger_rails_within_region_gate_at_960x640`.
2. `model_view_gates_grid_chart_step_commands_while_protocol_doc_powers_console_tabs` (Review Focus #1).
3. `model_filled_button_is_none_at_rest_save_when_dirty_and_run_when_unrun`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo nextest run -p brightfield-shell --test shell region_gate:: model_pane::`
Expected: FAIL. Cost: ~25 s.

- [ ] **Step 3: Wire global `INSPECTOR_RAIL`, `LEDGER_RAIL`, `situation.rs` gating, `status.rs`, and `filled.rs`**

Update `window/frame.rs`'s `ModelDoc::shown()` branch to draw `LEDGER_RAIL` and `INSPECTOR_RAIL` through the shared rail helpers, keeping `self.protocol.doc` populated and gating non-Model selections in `situation.rs`.

- [ ] **Step 4: Run tests and lint**

Run:
```bash
cargo nextest run -p brightfield-shell --test shell region_gate:: minimum_size:: model_pane::
cargo nextest run -p brightfield-shell --test gpu --test-threads 1 two_tones
cargo xtask ci --step clippy
```
Expected: PASS. Cost: ~55 s.

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-shell/src/window/ crates/brightfield-shell/tests/
git commit -m "Mount Model view right rail in global INSPECTOR_RAIL and enable global Console"
```
Run `cargo xtask ci --step comment-citations` (Expected: PASS, ~2 s).

---

### Task 3: Narrowed foldable bottom strip (`All joins`, `Rules first`, unmatched/matched) with Console auto-yield

**Estimated diff:** ~460 lines of code and tests.

**Files:**
- Modify: `crates/brightfield-shell/src/window/frame.rs`
- Modify: `crates/brightfield-shell/src/window/join_workbench.rs`
- Modify: `crates/brightfield-shell/src/join_ui/state.rs`
- Test: `crates/brightfield-shell/tests/model_pane.rs`

**Interfaces:**
- Consumes: `unmatched::{draw_all_joins_table, draw_unmatched_table, draw_every_pair_summary}`, `rules::{draw_rules_first_bar, draw_active_fixes_bar}`, `JoinSummaryView`.
- Produces:
  - `ModelBottomStripState { pub height_pt: f32, pub folded: bool, pub active_tab: ModelBottomTab, pub auto_folded_by_console: bool, pub height_before_console: Option<f32>, pub manual_change_during_console: bool }`
  - Landing tab rule: `AllJoins` when `model.relationships.len() >= 2`; `UnmatchedLeft` when `== 1` (or `EveryPair` when `kind == Cross`).
  - Default height `~30%` clamped to `170.0..=228.0` pt, draggable splitter up to `55%` of `CANVAS` height, folding to `36.0` pt on `⌄` click or dragging `< 56.0` pt, and auto-folding to `36.0` pt when `LEDGER_RAIL` opens leaving `< 480.0` pt above it (restoring on Console close iff `!manual_change_during_console`).
  - Roll-up bar showing output rows, per-side unmatched counts (`4,629 / 13 unmatched`), plain multi-join badges (`1 join multiplies rows`, `2 joins unmatched`, `All clean`), and fold toggle.

- [ ] **Step 1: Write failing tests in `tests/model_pane.rs`**

Assert:
1. `bottom_strip_lands_on_all_joins_for_multi_join_and_unmatched_left_for_single_join`.
2. `bottom_strip_auto_folds_when_console_leaves_under_480pt_and_respects_manual_override` (Review Focus #2).
3. `all_joins_single_click_selects_and_stays_while_double_click_opens_unmatched`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo nextest run -p brightfield-shell --test shell model_pane::`
Expected: FAIL. Cost: ~25 s.

- [ ] **Step 3: Implement bottom-strip state machine, drag splitter, and Console auto-yield**

Wire `ModelBottomStripState` inside `JoinWorkbenchHost` (reset on `reset_for_document_change`).

- [ ] **Step 4: Run tests and lint**

Run: `cargo nextest run -p brightfield-shell --test shell model_pane:: && cargo xtask ci --step clippy`
Expected: PASS. Cost: ~35 s.

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-shell/src/window/ crates/brightfield-shell/src/join_ui/state.rs crates/brightfield-shell/tests/model_pane.rs
git commit -m "Add narrowed foldable Model bottom strip with All joins overview and Console auto-yield"
```
Run `cargo xtask ci --step comment-citations` (Expected: PASS, ~2 s).

---

### Task 4: Inline `+ Add join` popover, plain copy, and derived-table inspector gating

**Estimated diff:** ~440 lines of code and tests.

**Files:**
- Modify: `crates/brightfield-shell/src/model_pane.rs`
- Modify: `crates/brightfield-shell/src/model_inspector.rs`
- Modify: `crates/brightfield-shell/src/window/situation.rs`
- Test: `crates/brightfield-shell/tests/model_pane.rs`

**Interfaces:**
- Consumes: `brightfield_engine::join_profile::prefer_many_to_one_order`, `join_sync::is_eligible_derived_model_step`, `Dataset::has_own_table`, `meridian_egui::Popover::show`.
- Produces:
  - Inline `+ Add join` popover anchored directly under the pane header's single `+ Add join` button (`Source tables` + `Derived tables` sections, overlap-ranked key pair oriented many-to-one, live sampled overlap line, `Cancel` / `Create join`).
  - Plain copy across Model header, `Diagram | List | Model file` view switch, `Needs role` (retiring `unclear`), `Keep as a step` (retiring `Materialise as Protocol step`), plain tooltips on `Fold into…` and all six table roles, thousands-separated row counts.
  - Separate `model_inspector::queryable(model, dataset)` predicate (true for base silver tables and non-excluded `derived: true` tables) used by `Open in Grid`, `add_join_picker_with_default`, `reshape_action`, and `Condition::TwoModelTables`, while disabling `Fold into…`, `Unfold`, `Split`, `Retype column…`, and `Leave out / Include` on `derived: true` cards with `"Built by a Protocol step; edit or filter that step instead"`.

- [ ] **Step 1: Write failing tests in `tests/model_pane.rs`**

Assert:
1. `add_join_header_button_opens_inline_popover_with_many_to_one_default_and_derived_group`.
2. `model_view_uses_model_file_needs_role_and_keep_as_a_step_with_no_ossie_jargon`.
3. `derived_table_card_enables_join_and_open_in_grid_while_disabling_silver_only_actions` (Review Focus #5).

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo nextest run -p brightfield-shell --test shell model_pane::`
Expected: FAIL. Cost: ~25 s.

- [ ] **Step 3: Implement inline `+ Add join` popover, plain copy, tooltips, and `queryable` predicate**

Remove duplicate `+ Add join` chrome clutter while preserving `+` card drag ports and `List` view `+ Join`.

- [ ] **Step 4: Run tests and lint**

Run: `cargo nextest run -p brightfield-shell --test shell model_pane:: && cargo xtask ci --step clippy`
Expected: PASS. Cost: ~35 s.

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-shell/src/model_pane.rs crates/brightfield-shell/src/model_inspector.rs crates/brightfield-shell/src/window/situation.rs crates/brightfield-shell/tests/model_pane.rs
git commit -m "Add inline Add join popover with derived tables, plain Model vocabulary, and derived-card action gating"
```
Run `cargo xtask ci --step comment-citations` (Expected: PASS, ~2 s).

---

### Task 5: Explicit two-tier `Save ⌘S` / `Keep as a step`, staged two-pass `Rediscover`, live CTE `Open in Grid`, and docs fold

**Estimated diff:** ~490 lines of code and tests (plus doc updates).

**Files:**
- Modify: `crates/brightfield-shell/src/model_pane.rs`
- Modify: `crates/brightfield-shell/src/window/model_pane.rs`
- Modify: `crates/brightfield-shell/src/window/join_workbench.rs`
- Modify: `crates/brightfield-shell/src/discovery.rs`
- Modify: `docs/chrome.md`, `docs/model-joins.md`, `docs/model-roles-and-combined-tables.md`
- Create: `changelog.d/model-screen-three-level-layout.md`
- Test: `crates/brightfield-shell/tests/model_pane.rs`, `crates/brightfield-shell/tests/join_workbench.rs`

**Interfaces:**
- Consumes: `join_sync::{materialise_model_join, rewrite_committed_join, check_rewrite_schema_guard, prune_orphaned_derived_datasets}`, `join_profile_worker::build_subgrid_sql`.
- Produces:
  - In-memory Model staging (`has_analyst_edits: bool`, `has_pending_discovery: bool`, `staged_model: Model`, `disk_model: Model`): join edits, key fixes, table reshapes, and `Model file` text edits mutate `staged_model` without writing disk or calling `arc run`; `Reset` / `⌘Z` restores cleanly; leaving Model with `has_analyst_edits` shows an inline Save / Discard prompt.
  - `Save ⌘S` commits `staged_model` -> `model.ossie.yaml`, updates silver steps if table reshapes changed them, and updates already-materialised join steps (guarded by `check_rewrite_schema_guard`), leaving exploratory joins off the Spine and never calling `arc run`.
  - `Keep as a step` opts the selected join into `arcform.yaml` (creating/updating `*_clean_keys` + join step, reordering pre-join cleans) and commits pending `staged_model` in one save without calling `arc run`, leaving `Run ⌘↩` filled.
  - `open_model_in_grid` opens a read-only live CTE preview over existing DuckDB tables whenever a join or table is staged or saved-but-unrun (zero disk writes, zero `arc run`).
  - Initial open background full pass persists directly to `model.ossie.yaml` when `!has_analyst_edits`; explicit `Rediscover` writes `<protocol>/.discovery/staged.ossie.yaml` as `--base` for both passes and surfaces an inline `Apply discovery` / `Discard` (or `Merge proposals` / `Keep my edits` when `has_analyst_edits`) banner without mutating `model.ossie.yaml` mid-run.

- [ ] **Step 1: Write failing tests in `tests/model_pane.rs` and `tests/join_workbench.rs`**

Assert:
1. `model_edits_stage_in_memory_and_save_keeps_exploratory_joins_off_spine_without_running_arc`.
2. `keep_as_a_step_records_selected_join_and_leaves_run_filled_without_auto_running`.
3. `open_in_grid_on_staged_or_unrun_join_opens_readonly_cte_preview_without_running_arc` (Review Focus #5).
4. `rediscover_uses_staged_base_and_prompts_when_analyst_edits_exist_while_initial_full_pass_persists_cleanly` (Review Focus #4).
5. `model_file_edits_stage_until_save_and_reset_reverts_cleanly`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo nextest run -p brightfield-shell --test shell model_pane:: join_workbench::`
Expected: FAIL. Cost: ~25 s.

- [ ] **Step 3: Implement two-tier staging, `.discovery/staged.ossie.yaml` Rediscover, live CTE `Open in Grid`, and fold docs + changelog**

Fold the completed spec sections into `docs/chrome.md`, `docs/model-joins.md`, and `docs/model-roles-and-combined-tables.md`, add `changelog.d/model-screen-three-level-layout.md`, and delete the spec and plan files before calling Part 3 ready to merge.

- [ ] **Step 4: Run full Part 3 verification**

Run:
```bash
cargo nextest run -p brightfield-shell --test shell model_pane:: join_workbench:: region_gate:: minimum_size::
cargo nextest run -p brightfield-shell --test gpu --test-threads 1 two_tones model_scene
cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo xtask ci --step changelog-entries && cargo xtask ci --step token-discipline
```
Expected: PASS, 0 failures, 0 warnings. Cost: ~75 s.

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-shell/src/ docs/ changelog.d/ crates/brightfield-shell/tests/
git commit -m "Implement explicit two-tier Model Save, staged Rediscover, and live CTE Grid previews"
```
Run `cargo xtask ci --step comment-citations` (Expected: PASS, ~2 s).
