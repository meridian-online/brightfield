# Model Screen Part 2: `join_ui/` Decomposition, Model Diagram Pills, and Grid Join Parity Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Decompose the 4,946-line `join_profile_ui.rs` into a focused `join_ui/` module family, ship full Grid `&` join parity over `JoinSummaryView` and the upfront rules engine (with pill-level `×` undo, shared SQL peek, honest `Not in <table>` notes, and strictly-`N:M` `Duplicates` tab), and upgrade `brightfield-render::model_scene` with soft dimming, `Derived` card eyebrows, thousands-separated row counts, and uniform in-edge `JoinSummaryView` pills.

**Architecture:** Builds directly on Part 1 (`JoinSummaryView`, `KeyWordRule`, `RuleCandidate`, `EdgeLabel.pill_text` / `pill_severity`, `DatasetMeta.derived`). Task 1 performs a pure move of `join_profile_ui.rs` into `join_ui/` modules with zero behaviour change (`docs/source-layout.md` rule); Tasks 2 to 4 upgrade the shared widgets (`venn.rs`, `rules.rs`, `unmatched.rs`, `grid_strip.rs`) and `window/join_workbench.rs::profile_has_any_warning`; Task 5 upgrades `brightfield-render::model_scene` and projects `JoinSummaryView` onto diagram edge pills.

**Tech Stack:** Rust, egui/eframe, Vello (`brightfield-render`), `meridian_design` / `meridian_egui`, `egui_kittest`, `cargo nextest`.

**Spec:** `docs/superpowers/specs/2027-01-02-model-screen-design.md` (this plan implements Layer 1 diagram rendering, Section 6 Grid parity, and the shared `join_ui/` module split from Section 7; fold only these sections when this branch lands).

**Estimated size:** ~2,150 net lines of new/modified code and tests (excluding the pure-move file split of `join_profile_ui.rs` in Task 1; Part 2 of 3).

## Global Constraints

- Uses Brightfield's existing `meridian_design` tokens (`surfaces.frame`, `surfaces.raised`, `radius::PANEL`, `meridian_design::semantic`, shared column-kind hues) and passes `tests/token_discipline.rs` (zero raw colour literals or bare box-model floats).
- Every source file stays well below `docs/source-layout.md`'s 5,000-line ceiling; pure moves stay in their own commit with zero logic edits.
- Never wrap clickable dimmed controls in `add_enabled_ui(false)`; never register off-screen hit rects for clipped controls; bound all dynamic lists with scroll heights.
- Plain analyst vocabulary only: retire `fan-out` and `Cartesian product` from UI copy (`multiplies rows`, `Every pair`), format every row count with thousands separators, and use `Not in <table>` for genuine gaps without forcing a near spelling.
- Public repository hygiene: no private planning identifiers or local paths in code, comments, tests, or commits; run `cargo xtask ci --step fmt`, `--step clippy`, touched `cargo nextest` tests (including deferred `brightfield-shell` `shell` and `gpu` tests) before committing, and `--step comment-citations` after committing.

## Review Focus

1. **Cross join in Grid `&` workbench:** switching to `Cross` must show 100% paired bars (or 0% if either table is empty), hide unmatched/matched tabs and `Rules first`, display the `Every pair` summary, and clear any active `key_filter` / `bar_filter` without panicking. Pinned in Task 4.
2. **Enabling and removing a word-removal rule via pill-level `×` undo while value mappings/exclusions exist:** enabling a rule re-keys matching fixes via `rekey_fixes_for_word_rule`; removing a rule with `×` preserves any orphaned mapping/exclusion pill with a subtle `no matching rows` note rather than silently dropping it. Pinned in Task 3.
3. **2-table single-join diagram spacing at `960 x 640`:** `model_scene::lay_out` must widen the horizontal gap between the two cards enough that the in-edge pill (`86.1% / 94.8% · 4,629 / 13 unmatched`) has zero overlap with either table card. Pinned in Task 5.
4. **Soft dimming contrast in both Light and Dark modes:** selecting one table or join must keep unrelated cards on `pal.card` fill (never solid grey `pal.dimmed` fill) while keeping card titles readable and clickable. Pinned in Task 5.
5. **Grid `profile_has_any_warning` and auto-collapse parity:** a Left join with 0 left unmatched rows but `> 0` right unmatched rows must stay amber and NOT auto-collapse as clean; a calm `1:N` join with 0 unmatched rows must NOT show the `Duplicates` tab. Pinned in Task 4.

---

### Task 1: Pure-move decomposition of `join_profile_ui.rs` into `join_ui/`

**Estimated diff:** Pure move of 4,946 lines into 6 child modules (0 net behaviour lines).

**Files:**
- Remove: `crates/brightfield-shell/src/join_profile_ui.rs`
- Create: `crates/brightfield-shell/src/join_ui/mod.rs`
- Create: `crates/brightfield-shell/src/join_ui/state.rs`
- Create: `crates/brightfield-shell/src/join_ui/venn.rs`
- Create: `crates/brightfield-shell/src/join_ui/rules.rs`
- Create: `crates/brightfield-shell/src/join_ui/unmatched.rs`
- Create: `crates/brightfield-shell/src/join_ui/grid_strip.rs`
- Modify: `crates/brightfield-shell/src/lib.rs` (re-export `pub use join_ui as join_profile_ui;` or update call sites cleanly)

**Interfaces:**
- Consumes: existing `join_profile_ui` public API.
- Produces: identical public exports under `crate::join_ui` (with `mod.rs` re-exporting all existing public types and functions so callers compile unchanged).

- [ ] **Step 1: Move `join_profile_ui.rs` items into `join_ui/{mod,state,venn,rules,unmatched,grid_strip}.rs` with zero logic edits**

Verify every module is under 1,500 lines and keep existing tests beside their owning modules.

- [ ] **Step 2: Run existing unit and shell tests to verify pure move**

Run:
```bash
cargo nextest run -p brightfield-shell --lib join_ui::
cargo nextest run -p brightfield-shell --test shell join_workbench::
cargo xtask ci --step fmt && cargo xtask ci --step clippy
```
Expected: PASS, 0 failures, 0 warnings. Cost: ~35 s.

- [ ] **Step 3: Commit**

```bash
git add crates/brightfield-shell/src/
git commit -m "Split join_profile_ui.rs into join_ui module family (pure move)"
```
Run `cargo xtask ci --step comment-citations` (Expected: PASS, ~2 s).

---

### Task 2: Wire `JoinSummaryView` into `join_ui/venn.rs` and `join_ui/state.rs`

**Estimated diff:** ~420 lines of code and tests.

**Files:**
- Modify: `crates/brightfield-shell/src/join_ui/state.rs`
- Modify: `crates/brightfield-shell/src/join_ui/venn.rs`
- Test: unit tests in `join_ui/venn.rs` and `join_ui/state.rs`

**Interfaces:**
- Consumes: `brightfield_engine::join_profile::{JoinSummaryView, JoinSeverity, BarSummary, TrustCheck, JoinWordRule, rekey_fixes_for_word_rule}`.
- Produces:
  - `JoinWorkbenchState::summary_view(&self) -> JoinSummaryView` (delegating to `JoinSummaryView::from_profile` or `JoinSummaryView::measuring`)
  - `JoinWorkbenchAction::{ToggleWordRule(JoinWordRule), ToggleHyphensAndSpaces, RemoveFixPill(ActiveFixId), ToggleShowSqlPeek}`
  - `ActiveFixId` & `ActiveFixPill { pub id: ActiveFixId, pub label: String, pub sql_expr: String, pub orphaned: bool }`
  - `JoinWorkbenchState::active_fix_pills(&self) -> Vec<ActiveFixPill>` (derived deterministically from `self.cleaning`)
  - `venn::draw_venn_grid(ui, state, pal, out)` (compact 4+3 or 7-across Venn glyph picker + boxed `summary.plain_sentence`)
  - `venn::draw_match_balance_bars(ui, state, summary, pal, out)` (clickable stacked bars reading `summary.left_bar` and `summary.right_bar`).

- [ ] **Step 1: Write failing unit tests in `join_ui/state.rs` and `join_ui/venn.rs`**

Assert:
1. `active_fix_pills_derives_one_pill_per_flag_word_rule_mapping_and_exclusion` (single source of truth; removing a pill removes only that entry).
2. `summary_view_returns_measuring_when_profile_absent_and_accurate_cross_bars_when_cross`.
3. `venn_sentence_and_bars_match_all_seven_join_kinds`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo nextest run -p brightfield-shell --lib join_ui::`
Expected: FAIL. Cost: ~12 s.

- [ ] **Step 3: Implement `JoinSummaryView` wiring, `ActiveFixPill` derivation, and shared `venn.rs` renderers**

Ensure zero raw colour literals (use `meridian_design::semantic` via `chrome::colour`).

- [ ] **Step 4: Run tests and lint**

Run: `cargo nextest run -p brightfield-shell --lib join_ui:: && cargo xtask ci --step clippy`
Expected: PASS. Cost: ~20 s.

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-shell/src/join_ui/state.rs crates/brightfield-shell/src/join_ui/venn.rs
git commit -m "Drive join_ui bars, Venn glyphs, and active fix pills from JoinSummaryView"
```
Run `cargo xtask ci --step comment-citations` (Expected: PASS, ~2 s).

---

### Task 3: `Rules first` strip, pill-level `×` undo, shared SQL peek, and honest `Not in <table>` rows

**Estimated diff:** ~580 lines of code and tests.

**Files:**
- Modify: `crates/brightfield-shell/src/join_ui/rules.rs`
- Modify: `crates/brightfield-shell/src/join_ui/unmatched.rs`
- Test: `egui_kittest` / unit tests in `join_ui/rules.rs` and `join_ui/unmatched.rs`

**Interfaces:**
- Consumes: `JoinProfile.rule_candidates`, `ActiveFixPill`, `word_rule_sql_expr`.
- Produces:
  - `rules::draw_rules_first_bar(ui, state, pal, out)` (candidate pills showing `+<recovered> rows · <broken> broken`, amber badge when `broken > 0`)
  - `rules::draw_active_fixes_bar(ui, state, pal, out)` (dismissible `✓ <label> ×` pills, hover tooltip showing `pill.sql_expr`, `SQL` toggle expanding read-only mono SQL peek drawer, and `no matching rows` note on orphaned pills)
  - `unmatched::draw_unmatched_table(ui, side, state, pal, out)` (value, thousands-separated row count, proportional share bar, `Use <target>` when one-click available, italic `Not in <table>` note when no candidate meets `0.72` beside `Choose…`, separate `NULL` row)
  - `unmatched::draw_every_pair_summary(ui, state, summary, pal)` (Cross join tab body)
  - `unmatched::draw_all_joins_table(ui, rows, selected_rel, pal)` (multi-join overview table for Part 3's bottom strip, tested in isolation here).

- [ ] **Step 1: Write failing tests in `rules.rs` and `unmatched.rs`**

Assert:
1. `rules_first_bar_shows_recovered_and_broken_counts_and_emits_toggle_action`.
2. `active_fixes_bar_undoes_single_pill_and_shows_shared_sql_peek` (Review Focus #2: enabling a word rule re-keys an existing mapping; removing the word rule with `×` flags an orphaned mapping with `no matching rows` instead of dropping it).
3. `unmatched_table_shows_not_in_table_note_when_no_suggestion_meets_floor` (`Tonga` renders `Not in countries` + `Choose…`, zero one-click `Use` button).
4. `all_joins_table_distinguishes_single_click_select_from_double_click_or_badge_open`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo nextest run -p brightfield-shell --lib join_ui::`
Expected: FAIL. Cost: ~12 s.

- [ ] **Step 3: Implement `rules.rs` and `unmatched.rs`**

Follow `meridian_design` tokens and `docs/copy-standard.md` (zero jargon, thousands separators via `format_int`).

- [ ] **Step 4: Run tests and lint**

Run: `cargo nextest run -p brightfield-shell --lib join_ui:: && cargo xtask ci --step clippy`
Expected: PASS. Cost: ~20 s.

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-shell/src/join_ui/rules.rs crates/brightfield-shell/src/join_ui/unmatched.rs
git commit -m "Add Rules first strip, pill-level undo with SQL peek, and Not in table rows to join_ui"
```
Run `cargo xtask ci --step comment-citations` (Expected: PASS, ~2 s).

---

### Task 4: Grid `&` join parity in `join_ui/grid_strip.rs` and `window/join_workbench.rs`

**Estimated diff:** ~550 lines of code and tests.

**Files:**
- Modify: `crates/brightfield-shell/src/join_ui/grid_strip.rs`
- Modify: `crates/brightfield-shell/src/window/join_workbench.rs`
- Test: `crates/brightfield-shell/tests/join_workbench.rs` (in `shell` suite)

**Interfaces:**
- Consumes: `JoinSummaryView`, `rules::draw_rules_first_bar`, `rules::draw_active_fixes_bar`, `unmatched::draw_unmatched_table`, `unmatched::draw_every_pair_summary`, `venn::draw_match_balance_bars`.
- Produces:
  - Grid top workbench and collapsed 1-line strip driven entirely by `JoinSummaryView` (retiring `fan-out` / `Cartesian product` labels, hiding `Duplicates` tab on calm `1:N` joins, showing `Every pair` on Cross).
  - `window/join_workbench.rs::profile_has_any_warning` delegating to `JoinSummaryView::from_profile` (amber whenever `LU > 0 || RU > 0` on `Left | Inner | Right | Full`, or `LU > 0` on `Semi`).
  - Action handlers for `ToggleWordRule`, `ToggleHyphensAndSpaces`, `RemoveFixPill`, and `rekey_fixes_for_word_rule` wired into Grid draft and committed join state.

- [ ] **Step 1: Write failing tests in `crates/brightfield-shell/tests/join_workbench.rs`**

Assert:
1. `grid_cross_join_shows_100_percent_paired_and_every_pair_without_key_tabs` (Review Focus #1).
2. `grid_left_join_with_right_only_unmatched_stays_amber_and_does_not_auto_collapse` (Review Focus #5).
3. `grid_calm_1_to_n_hides_duplicates_tab_while_nm_shows_red_and_duplicates_tab` (Review Focus #5).
4. `grid_word_rule_pill_recovers_rows_and_pill_x_undoes_cleanly`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo nextest run -p brightfield-shell --test shell join_workbench::`
Expected: FAIL. Cost: ~25 s.

- [ ] **Step 3: Wire `grid_strip.rs` and `window/join_workbench.rs`**

Replace legacy 3-column summary bars and hardcoded `fan-out` / `Cartesian` strings with `JoinSummaryView` and `rules.rs` / `unmatched.rs`.

- [ ] **Step 4: Run tests and lint**

Run: `cargo nextest run -p brightfield-shell --test shell join_workbench:: && cargo xtask ci --step clippy`
Expected: PASS. Cost: ~35 s.

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-shell/src/join_ui/grid_strip.rs crates/brightfield-shell/src/window/join_workbench.rs crates/brightfield-shell/tests/join_workbench.rs
git commit -m "Wire JoinSummaryView, upfront rules, and pill-level undo into Grid join workbench"
```
Run `cargo xtask ci --step comment-citations` (Expected: PASS, ~2 s).

---

### Task 5: `brightfield-render::model_scene` soft dimming, `Derived` card eyebrow, and uniform in-edge `JoinSummaryView` pills

**Estimated diff:** ~600 lines of code and tests.

**Files:**
- Modify: `crates/brightfield-render/src/model_scene.rs`
- Modify: `crates/brightfield-ossie/src/layout.rs` (widen 2-table edge gap cleanly when needed for pill clearance)
- Modify: `crates/brightfield-shell/src/model_pane.rs` (project live `JoinSummaryView` `pill_text` / `pill_severity` onto `EdgeLabel` before rendering)
- Test: `crates/brightfield-render/tests/model_scene.rs` and `crates/brightfield-shell/tests/model_pane.rs`

**Interfaces:**
- Consumes: `brightfield_ossie::layout::{EdgeLabel, EdgeSeverity}`, `brightfield_ossie::DatasetMeta.derived`, `JoinSummaryView::{edge_pill_text, severity}`.
- Produces:
  - Soft-dimmed unselected cards in `model_scene.rs` keeping `pal.card` fill with blended ink/border in both Light and Dark modes (never solid-grey `pal.dimmed` fill).
  - Plain role eyebrows (`Needs role` instead of `unclear`), `Derived` badge on `dataset.meta.derived == true`, and thousands-separated row counts.
  - Uniform in-edge pills rendering `e.pill_text` + `e.pill_severity` dot (falling back to `"Measuring…"` while unmeasured), guaranteed zero overlap with cards via `model_scene::lay_out` even on 2-table models at `960 x 640`.

- [ ] **Step 1: Write failing tests in `crates/brightfield-render/tests/model_scene.rs`**

Assert:
1. `two_table_edge_pill_has_zero_overlap_with_either_card_at_960x640` (Review Focus #3: checks `label_rects` vs `card_rect` for `86.1% / 94.8% · 4,629 / 13 unmatched`).
2. `unselected_card_keeps_card_fill_not_dimmed_grey_in_light_and_dark` (Review Focus #4).
3. `derived_dataset_card_shows_derived_eyebrow_and_plain_needs_role_label`.
4. `edge_pill_renders_join_summary_view_text_and_severity_dot`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo nextest run -p brightfield-render --test model_scene`
Expected: FAIL. Cost: ~12 s.

- [ ] **Step 3: Implement `model_scene.rs`, `layout.rs` spacing, and `model_pane.rs` pill projection**

Update pixel baselines only on the Mac Studio if existing `model_scene` snapshots shift intentionally (never from hosted CI).

- [ ] **Step 4: Run full Part 2 verification**

Run:
```bash
cargo nextest run -p brightfield-ossie -p brightfield-render
cargo nextest run -p brightfield-shell --lib join_ui::
cargo nextest run -p brightfield-shell --test shell join_workbench:: model_pane::
cargo nextest run -p brightfield-shell --test gpu --test-threads 1 model_scene
cargo xtask ci --step fmt && cargo xtask ci --step clippy
```
Expected: PASS, 0 failures, 0 warnings. Cost: ~60 s.

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-ossie/src/layout.rs crates/brightfield-render/ crates/brightfield-shell/src/model_pane.rs
git commit -m "Add soft card dimming, Derived eyebrows, and uniform in-edge JoinSummaryView pills in model_scene"
```
Run `cargo xtask ci --step comment-citations` (Expected: PASS, ~2 s).
