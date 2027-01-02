# Model Screen Part 1: Join Summary View, Rules Engine, and Derived-Table Sync Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver the shared data-model, profiling, rule-discovery, SQL-generation, and Ossie-sync foundation for the redesigned Model screen and Grid join parity: `JoinSummaryView` for all seven join types, matched `N:M` row-multiplication detection, upfront cleaning rules with whole-column recovered and broken row counts, shared SQL expression peek, many-to-one default orientation, and joined derived-table support.

**Architecture:** Extends `brightfield-ossie` (`KeySide`, `KeyWordRule`, `KeyNormalise.ignore_hyphens_and_spaces`, `DatasetMeta.derived` / `source_step`, `Evidence.matched_nm_duplicates`, `EdgeLabel` live summary fields) and `brightfield-engine::join_profile` (pure `JoinSummaryView::from_profile`, matched `N:M`, child `join_profile/rules.rs` for upfront rule discovery and full-column impact scoring), then wires deterministic SQL emission, worker hashing/Spine marks, silver gating, and derived-table sync in `brightfield-protocol` and `brightfield-shell`.

**Tech Stack:** Rust, DuckDB (read-only connections via `brightfield-engine`), serde/YAML (`brightfield-ossie`), `cargo nextest`.

**Spec:** `docs/superpowers/specs/2027-01-02-model-screen-design.md` (this plan implements Sections 2, 3, 4, and the non-UI portions of Section 7).

**Estimated size:** ~1,980 lines of code and tests (Part 1 of 3; full spec exceeds 5,000 LoC across engine, `join_ui/` decomposition, and Model three-level host, so split into three independently useful parts).

## Global Constraints

- Minimum window and token discipline remain unchanged (`960 x 640`, zero raw colour literals, `docs/source-layout.md` 5,000-line ceiling per file).
- Zero `__join_key_*` helper column leakage into joined output tables; hand-authored join SQL files without Brightfield or `arc` headers remain untouched; schema-breaking rewrites still pass through `check_rewrite_schema_guard`.
- All schema inspection and rule scoring run through DuckDB's read-only worker connection (`JoinProfileWorker` / `compute_join_profile_on_conn`), never hand-rolled SQL parsers.
- Existing `model.ossie.yaml` files and `-- brightfield-join:` / `-- brightfield-clean-keys:` headers without `ignore_hyphens_and_spaces`, `word_rules`, `derived`, `source_step`, or `matched_nm_duplicates` must deserialise cleanly.
- Full and managed editions run identically with zero external binaries.
- Public repository hygiene: no private planning identifiers or local paths in code, comments, tests, or commits; run `cargo xtask ci --step fmt`, `--step clippy`, touched `cargo nextest` tests before each commit, and `--step comment-citations` after committing.

## Review Focus

1. **`Right` join over an `N:1` pair (`world_cities RIGHT JOIN countries`):** right-table rows repeat per matching left row (`right_extra_rows > 0`), so `JoinSummaryView` must report calm one-to-many multiplication of right rows (never green `No row is counted twice` and never red `N:M`). Pinned in Task 2.
2. **Unrelated unmatched duplicate key on left + ordinary `1:N` matched key on right:** table-wide `left_duplicate_keys > 0 && right_duplicate_keys > 0` must NOT trigger red `N:M` when `matched_nm_keys == 0`. Pinned in Task 2.
3. **Custom SQL `ON` condition with `N:M` multiplication (`is_custom_condition == true`):** `left_duplicate_keys` and `right_duplicate_keys` are 0, yet `left_extra_rows > 0 && right_extra_rows > 0` must still trigger red `N:M` (`has_fanout_warning == true`). Pinned in Task 2.
4. **Word-removal rule combined with `exclude_values` and `KeyMapping`:** enabling `StripSuffixWord(" region")` and excluding displayed `"West Fiji"` or mapping `"West Fiji" -> "Fiji"` must remove/map raw `"West Fiji region"` identically in both live preview CTEs and written `*_clean_keys` SQL. Pinned in Tasks 3 and 4.
5. **Derived-table edit guards and legacy deserialisation:** legacy `model.ossie.yaml` and SQL headers without new fields deserialise cleanly, and `brightfield-ossie::apply` refuses `Fold`, `Retype`, `Exclude`, and using a `derived: true` dataset as a fold host. Pinned in Tasks 1 and 5.

---

### Task 1: `brightfield-ossie` schema extensions, matched `N:M` verify, derived guards, and `EdgeLabel` live pill fields

**Estimated diff:** ~340 lines of code and tests.

**Files:**
- Modify: `crates/brightfield-ossie/src/model.rs`
- Modify: `crates/brightfield-ossie/src/verify.rs`
- Modify: `crates/brightfield-ossie/src/edit.rs`
- Modify: `crates/brightfield-ossie/src/validate.rs`
- Modify: `crates/brightfield-ossie/src/layout.rs`
- Test: inline unit tests in the modified `brightfield-ossie` modules

**Interfaces:**
- Consumes: existing `Model`, `Dataset`, `DatasetMeta`, `KeyNormalise`, `KeyCleaning`, `Evidence`, `Edit`, `EdgeLabel`.
- Produces:
  - `brightfield_ossie::{KeySide, KeyWordRule, EdgeSeverity}`
  - `KeyNormalise { ..., pub ignore_hyphens_and_spaces: bool }`
  - `KeyCleaning { ..., pub word_rules: Vec<KeyWordRule> }` (with updated `needs_left_clean`, `needs_right_clean`, `fix_count`)
  - `DatasetMeta { ..., pub derived: bool, pub source_step: Option<String> }`
  - `Evidence { ..., pub matched_nm_duplicates: u64 }`
  - `EdgeLabel { ..., pub pill_text: Option<String>, pub pill_severity: Option<EdgeSeverity> }`
  - `verify::evidence_sql` selecting `matched_nm_duplicates` and `verify::apply_evidence` emitting row-multiplication warning strictly when `measured.matched_nm_duplicates > 0`.

- [ ] **Step 1: Write failing unit tests in `model.rs`, `verify.rs`, and `edit.rs`**

Add tests asserting:
1. `legacy_model_yaml_without_new_fields_deserialises_with_defaults` (`ignore_hyphens_and_spaces == false`, `word_rules.is_empty()`, `derived == false`, `source_step.is_none()`, `matched_nm_duplicates == 0`).
2. `key_cleaning_counts_hyphen_flag_and_word_rules_per_side` (a `Left` `StripSuffixWord` makes `needs_left_clean() == true`, `needs_right_clean() == false`, increments `fix_count()` by 1).
3. `apply_evidence_warns_only_on_matched_nm_duplicates` (`parent_duplicates > 0` with `matched_nm_duplicates == 0` emits no duplication warning; `matched_nm_duplicates > 0` emits a warning naming the repeated columns).
4. `apply_refuses_silver_only_edits_on_derived_dataset` (`Edit::Fold`, `Edit::Retype`, `Edit::Exclude`, and folding another table *into* a `derived: true` host return `Err` with plain explanation; `Edit::SetRole` succeeds).
5. `validate_accepts_derived_dataset_with_step_source_and_no_source_file`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo nextest run -p brightfield-ossie`
Expected: FAIL (missing fields/types and unguarded derived edits). Cost: ~4 s.

- [ ] **Step 3: Implement schema, verify, validation, edit guards, and `EdgeLabel` fields**

- In `crates/brightfield-ossie/src/model.rs`: add `KeySide` (`Left`, `Right`), `KeyWordRule` (`StripPrefixWord { side: KeySide, column: String, word: String }`, `StripSuffixWord { side: KeySide, column: String, word: String }`), `KeyNormalise.ignore_hyphens_and_spaces`, `KeyCleaning.word_rules`, `DatasetMeta.derived` + `source_step`, and `Evidence.matched_nm_duplicates` (all with `#[serde(default, ...)]`). Update `KeyNormalise::any`, `KeyNormalise::is_empty`, `KeyCleaning::{needs_left_clean, needs_right_clean, fix_count}`.
- In `crates/brightfield-ossie/src/verify.rs`: extend `evidence_sql` to compute `matched_nm_duplicates` as the count of matched keys where `child_cnt > 1 AND parent_cnt > 1`; update `warning()` in `apply_evidence` to emit the multiplication warning strictly when `measured.matched_nm_duplicates > 0`.
- In `crates/brightfield-ossie/src/edit.rs` and `validate.rs`: refuse `Fold` (both target and host), `Unfold`, `Split`, `Retype`, and `Exclude`/`Include` on `derived: true` datasets with `"Built by a Protocol step; edit or filter that step instead"`; accept `WireDataset.source = "<source_step>"` with `DatasetMeta.source_file = ""` in `brightfield_ossie::read` and `validate` when `derived == true`. Keep `Dataset::has_own_table` returning `true` for non-excluded `derived: true` datasets (while `silver::has_silver` returns `false` in Task 5).
- In `crates/brightfield-ossie/src/layout.rs`: add `EdgeSeverity { Clean, Warning, Danger, Neutral }` and optional `pill_text` / `pill_severity` fields on `EdgeLabel` (default `None`).

- [ ] **Step 4: Verify tests and lint**

Run: `cargo nextest run -p brightfield-ossie && cargo xtask ci --step fmt && cargo xtask ci --step clippy`
Expected: PASS, 0 warnings. Cost: ~15 s.

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-ossie/src/
git commit -m "Extend brightfield-ossie with KeyWordRule, derived datasets, matched N:M verify, and EdgeLabel pill fields"
```
Run `cargo xtask ci --step comment-citations` (Expected: PASS, ~2 s).

---

### Task 2: `brightfield-engine` `JoinSummaryView`, matched `N:M` fan-out, and many-to-one orientation

**Estimated diff:** ~420 lines of code and tests.

**Files:**
- Modify: `crates/brightfield-engine/src/join_profile.rs`
- Test: inline unit + DuckDB integration tests in `crates/brightfield-engine/src/join_profile.rs`

**Interfaces:**
- Consumes: `JoinProfile`, `JoinKind`, `ObservedCardinality`, `compute_equality_profile`, `compute_custom_condition_profile`.
- Produces:
  - `JoinProfile.matched_nm_keys: u64` and `JoinProfile::has_nm_fanout(&self) -> bool`
  - Updated `JoinProfile::has_fanout_warning(&self, kind: JoinKind) -> bool` (strictly matched `N:M` for `Left | Inner | Right | Full`, `false` for `Semi | Anti | Cross`)
  - `JoinSeverity { Clean, Warning, Danger, Neutral }`
  - `BarSummary { pub pct: f64, pub label: String, pub is_clean: bool, pub muted_remainder: bool }`
  - `TrustCheck { pub severity: JoinSeverity, pub title: String, pub detail: String, pub show_flip: bool, pub show_duplicate_actions: bool }`
  - `JoinSummaryView { pub severity: JoinSeverity, pub edge_pill_text: String, pub left_bar: BarSummary, pub right_bar: BarSummary, pub output_rows: u64, pub plain_sentence: String, pub row_mult_check: TrustCheck, pub null_check: TrustCheck, pub unmatched_check: Option<TrustCheck>, pub show_key_tabs: bool, pub show_duplicates_tab: bool }`
  - `JoinSummaryView::from_profile(profile: &JoinProfile, left_table: &str, right_table: &str, kind: JoinKind) -> JoinSummaryView`
  - `JoinSummaryView::measuring() -> JoinSummaryView`
  - `prefer_many_to_one_order(left_unique: bool, right_unique: bool) -> bool` (returns `true` when `left_unique && !right_unique`, signalling caller to swap so the many side sits on the left).

- [ ] **Step 1: Write failing tests covering all 7 join kinds and all 3 Review Focus cases**

Add tests in `crates/brightfield-engine/src/join_profile.rs`:
1. `summary_view_cross_join_pairs_all_non_empty_rows_without_unmatched_checks` (verifies 100% bars, `L × R` output, `show_key_tabs == false`, `unmatched_check.is_none()`, `edge_pill_text == "Cross · 8,276,013 rows"`, and handles empty table -> 0% / 0 rows / amber notice).
2. `summary_view_walkthrough_left_join_matches_spec_worked_example` (`33,237` cities -> `249` countries, `28,608` / `236` matched -> `edge_pill_text == "86.1% / 94.8% · 4,629 / 13 unmatched"`, `left_bar.label == "86.1% matched · 4,629 empty right"`, `right_bar.label == "94.8% matched · 13 dropped"`, `severity == Warning`).
3. `summary_view_right_join_on_n_to_1_reports_calm_one_to_many_not_no_row_counted_twice` (Review Focus #1: `world_cities RIGHT JOIN countries` -> `row_mult_check.severity == Neutral`, detail names repeated right rows, `show_duplicate_actions == false`).
4. `equality_profile_unmatched_left_duplicate_does_not_trigger_red_nm` (Review Focus #2: DuckDB fixture with unique matched left keys + one unmatched duplicate left key + 1:N right keys -> `matched_nm_keys == 0`, `has_fanout_warning(JoinKind::Left) == false`).
5. `custom_condition_nm_triggers_red_fanout_while_one_to_many_stays_calm` (Review Focus #3: custom SQL `ON` with both `left_extra_rows > 0 && right_extra_rows > 0` -> `has_fanout_warning == true` & `Danger`; custom `1:N` -> `false` & calm).
6. `summary_view_semi_and_anti_follow_spec_table` (`Semi` green when `LU == 0` even if `RU > 0`; `Anti` neutral/good showing `<LU> kept`).
7. `prefer_many_to_one_order_swaps_only_unique_left_to_non_unique_right`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo nextest run -p brightfield-engine join_profile::`
Expected: FAIL (missing `JoinSummaryView` and `matched_nm_keys`). Cost: ~8 s.

- [ ] **Step 3: Implement `matched_nm_keys`, updated `has_fanout_warning`, `JoinSummaryView`, and `prefer_many_to_one_order`**

- Compute `matched_nm_keys` inside `__bf_m` (`COUNT(*) FILTER (WHERE l_cnt > 1 AND r_cnt > 1)`) in `compute_equality_profile`; update `JoinProfile::has_nm_fanout` (`if self.is_custom_condition { self.left_extra_rows > 0 && self.right_extra_rows > 0 } else { self.matched_nm_keys > 0 }`), `has_fanout_warning`, and `JoinProfile::has_warnings()` (deriving unmatched and fan-out warning state from `JoinSummaryView::from_profile` so `Left | Inner | Right | Full` flag `LU > 0 || RU > 0` and `Semi` flags `LU > 0`).
- Implement `JoinSummaryView::from_profile` matching every cell of the spec's Section 2 table verbatim (using thousands-separated integers, per-side unmatched counts, and plain copy without `fan-out` or `Cartesian product` in user-facing labels).

- [ ] **Step 4: Run tests and lint**

Run: `cargo nextest run -p brightfield-engine join_profile:: && cargo xtask ci --step clippy`
Expected: PASS (updating any existing unit tests that asserted red fan-out on `1:N` joins to assert the new strictly-`N:M` contract). Cost: ~18 s.

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-engine/src/join_profile.rs
git commit -m "Add JoinSummaryView, matched N:M detection, and many-to-one orientation in brightfield-engine"
```
Run `cargo xtask ci --step comment-citations` (Expected: PASS, ~2 s).

---

### Task 3: `brightfield-engine` upfront rule discovery (`join_profile/rules.rs`), `broken_rows` scoring, and post-word-rule CTEs

**Estimated diff:** ~560 lines of code and tests.

**Files:**
- Create: `crates/brightfield-engine/src/join_profile/rules.rs` (converting `join_profile.rs` -> `join_profile/mod.rs` or keeping `#[path]` / child module cleanly under `join_profile/`)
- Modify: `crates/brightfield-engine/src/join_profile.rs` (or `join_profile/mod.rs`)
- Test: DuckDB integration tests in `crates/brightfield-engine/src/join_profile/rules.rs`

**Interfaces:**
- Consumes: DuckDB `Connection`, `JoinProfileRequest`, `JoinCleaningSpec`, `JoinNormaliseFlags`.
- Produces:
  - `JoinKeySide { Left, Right }`
  - `JoinWordRule { StripPrefixWord { side: JoinKeySide, column: String, word: String }, StripSuffixWord { side: JoinKeySide, column: String, word: String } }`
  - `JoinNormaliseFlags { ..., pub ignore_hyphens_and_spaces: bool }`
  - `JoinCleaningSpec { ..., pub word_rules: Vec<JoinWordRule> }`
  - `RuleKind { TrimAndIgnoreCase, TrimSpaces, IgnoreCase, StripAccents, IgnoreHyphensAndSpaces, StripSpaces, WordRule(JoinWordRule) }`
  - `RuleCandidate { pub kind: RuleKind, pub label: String, pub sql_preview: String, pub recovered_rows: u64, pub recovered_distinct: u64, pub broken_rows: u64, pub broken_distinct: u64 }`
  - `JoinProfile.rule_candidates: Vec<RuleCandidate>`
  - `pub fn word_rule_sql_expr(base_expr: &str, rules: &[JoinWordRule], side: JoinKeySide, column: &str) -> String` (shared by preview CTEs, SQL peek, and `join_sql.rs`!)
  - `pub fn rekey_fixes_for_word_rule(cleaning: &mut JoinCleaningSpec, rule: &JoinWordRule)` (re-keys matching existing mappings/exclusions when a word rule is enabled).

- [ ] **Step 1: Write failing DuckDB tests for rule discovery, `broken_rows`, and post-word-rule exclusions/mappings**

Add tests in `rules.rs`:
1. `discovers_trailing_region_rule_with_zero_broken_rows` (fixture with `"Japan region"`, `"Fiji region"`, `"Japan"`, `"Fiji"` -> surfaces `StripSuffixWord(" region")` with `recovered_rows > 0, broken_rows == 0`, sorted before any rule with `broken_rows > 0`).
2. `reports_nonzero_broken_rows_transparently` (fixture where stripping a suffix breaks an already-matched key -> `broken_rows > 0`, sorted after zero-broken rules).
3. `discovers_ignore_hyphens_and_spaces_rule_and_matches_timor_leste` (`"Timor Leste"` vs `"Timor-Leste"`).
4. `discovers_right_side_prefix_or_suffix_word_rule` (scans unmatched values on both sides).
5. `post_word_rule_exclude_values_and_case_mapping_apply_to_stripped_value` (Review Focus #4: with `StripSuffixWord(" region")` active, excluding `"West Fiji"` drops raw `"West Fiji region"` rows, and mapping `"West Fiji" -> "Fiji"` matches raw `"West Fiji region"` to `"Fiji"` in `compute_join_profile_on_conn` and `diagnostic_subgrid_query`).
6. `rekey_fixes_for_word_rule_updates_existing_mapping_and_exclusion`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo nextest run -p brightfield-engine join_profile::`
Expected: FAIL (module and types do not exist yet). Cost: ~8 s.

- [ ] **Step 3: Implement `rules.rs` and wire into `join_profile`**

- Add `ignore_hyphens_and_spaces` to `JoinNormaliseFlags` and update `normalised_key_expr` to strip `[-\u2013\u2014_\s]+` when set.
- Implement `word_rule_sql_expr` emitting the exact case-insensitive `CASE WHEN lower(right(CAST("col" AS VARCHAR), N)) = ' word' THEN left(...) ELSE CAST("col" AS VARCHAR) END` (and symmetric `left`/`substr` for `StripPrefixWord`).
- Update `build_key_side_cte` and `diagnostic_subgrid_query` so SQL order is strictly: (1) `word_rule_sql_expr`, (2) non-NULL `exclude_values` against `post_word_expr`, (3) `CASE` mappings against `post_word_expr`, (4) `normalised_key_expr`.
- Implement candidate discovery (symmetric flags + both-side prefix/suffix token scan over top 500 unmatched values, keeping candidates recovering `>= 2` rows or `>= 2` distinct values, verifying up to top 8 candidates over the full DuckDB key column for exact `recovered_rows` and `broken_rows`, filtering `recovered_rows > 0`, sorting `broken_rows == 0` first then descending `recovered_rows`).

- [ ] **Step 4: Run tests and lint**

Run: `cargo nextest run -p brightfield-engine && cargo xtask ci --step fmt && cargo xtask ci --step clippy`
Expected: PASS, 0 warnings. Cost: ~22 s.

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-engine/src/
git commit -m "Add upfront join cleaning rule discovery, broken-row scoring, and post-word-rule CTEs"
```
Run `cargo xtask ci --step comment-citations` (Expected: PASS, ~2 s).

---

### Task 4: `brightfield-shell` `join_sql.rs` and `join_profile_worker.rs` parity

**Estimated diff:** ~380 lines of code and tests.

**Files:**
- Modify: `crates/brightfield-shell/src/join_sql.rs`
- Modify: `crates/brightfield-shell/src/join_profile_worker.rs`
- Test: inline unit tests in `join_sql.rs` and `join_profile_worker.rs`

**Interfaces:**
- Consumes: `brightfield_engine::join_profile::{word_rule_sql_expr, JoinWordRule, JoinKeySide, JoinProfile::has_fanout_warning}`, `brightfield_ossie::{KeyWordRule, KeyNormalise}`.
- Produces:
  - `BrightfieldJoinHeader` storing `word_rules` solely inside its existing `key_cleaning: Option<KeyCleaning>` (no duplicate top-level `word_rules` field)
  - `BrightfieldCleanKeysHeader { ..., pub word_rules: Vec<KeyWordRule> }` (filtered to `header.side`)
  - `clean_step_sql` emitting word rules -> `exclude_values` on `post_word_expr` -> `CASE` mappings on `post_word_expr` -> symmetric normalisation (including `ignore_hyphens_and_spaces`), reusing `word_rule_sql_expr` verbatim so SQL peek and written SQL match byte-for-byte.
  - `hash_join_request` hashing `ignore_hyphens_and_spaces` and `word_rules`.
  - `join_profile_warning_mark` deriving both fan-out and unmatched status from `JoinSummaryView::from_profile(profile, profile.kind)` and formatting per-side unmatched counts (`<LU> / <RU> unmatched`, never summing rows across tables on `Full`).

- [ ] **Step 1: Write failing tests in `join_sql.rs` and `join_profile_worker.rs`**

Add tests asserting:
1. `clean_step_sql_runs_word_rules_before_exclusions_and_case_and_matches_preview_in_duckdb` (Review Focus #4: executes generated `clean_step_sql` in DuckDB and verifies exact rows match `compute_join_profile_on_conn` preview).
2. `clean_step_sql_emits_zero_helper_columns_when_only_word_rules_and_mappings_active` (`SELECT * REPLACE (...)`, no `__join_key_*`).
3. `parse_brightfield_join_header_accepts_legacy_json_without_word_rules_or_hyphens`.
4. `hash_join_request_differs_when_word_rule_or_hyphen_flag_changes`.
5. `join_profile_warning_mark_is_calm_on_1_to_n_and_warns_on_nm_or_any_unmatched`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo nextest run -p brightfield-shell --lib join_sql:: join_profile_worker::`
Expected: FAIL. Cost: ~12 s.

- [ ] **Step 3: Implement `join_sql.rs` and `join_profile_worker.rs` updates**

- Add `#[serde(default, skip_serializing_if = "Vec::is_empty")] pub word_rules: Vec<KeyWordRule>` to `BrightfieldCleanKeysHeader` (keeping `BrightfieldJoinHeader`'s single copy inside `key_cleaning.word_rules`) and update `normalised_key_expr` and `clean_step_sql` to call `brightfield_engine::join_profile::word_rule_sql_expr`.
- Update `hash_join_request` and `join_profile_warning_mark` (delegating to `JoinSummaryView::from_profile` and formatting per-side `<LU> / <RU> unmatched`).

- [ ] **Step 4: Run tests and lint**

Run: `cargo nextest run -p brightfield-shell --lib join_sql:: join_profile_worker:: && cargo xtask ci --step clippy`
Expected: PASS. Cost: ~20 s.

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-shell/src/join_sql.rs crates/brightfield-shell/src/join_profile_worker.rs
git commit -m "Emit KeyWordRule clean steps, share SQL peek expression, and align Spine marks to matched N:M"
```
Run `cargo xtask ci --step comment-citations` (Expected: PASS, ~2 s).

---

### Task 5: `brightfield-shell` `join_sync.rs` and `brightfield-protocol/src/silver.rs` derived-table sync & rule round-trip

**Estimated diff:** ~280 lines of code and tests.

**Files:**
- Modify: `crates/brightfield-protocol/src/silver.rs`
- Modify: `crates/brightfield-shell/src/join_sync.rs`
- Test: inline tests in `silver.rs` and `join_sync.rs`

**Interfaces:**
- Consumes: `brightfield_ossie::{DatasetMeta, KeyWordRule, KeyCleaning}`, `brightfield_engine::join_profile::{JoinCleaningSpec, JoinWordRule}`, `join_sql::BrightfieldJoinHeader`.
- Produces:
  - `silver::has_silver(d: &Dataset) -> bool` returning `false` when `d.meta.derived`.
  - `join_sync::cleaning_spec_to_ossie` / `ossie_to_cleaning_spec` round-tripping `ignore_hyphens_and_spaces` and `word_rules`, `JoinCommitConfig::to_clean_header` filtering `word_rules` to `header.side`, and `join_sync::header_from_recorded_step` merging left and right clean-step `word_rules` back into `merged_cleaning.word_rules`.
  - `join_sync::is_eligible_derived_model_step(dir: &Path, step_name: &str) -> bool` (true for non-plumbing, non-join derived Protocol steps; false for `load_*`/`raw_*`/`silver_*`/`*_clean_keys`/`*_failed` and steps carrying `-- brightfield-join:` or `operation: join-tables`).
  - `join_sync::sync_grid_join_to_model` upserting eligible derived datasets (`derived: true`, `source_step: Some(step)`, `source: step`, `source_file: ""`) when a Grid `&` join reads them, while skipping chained joins over already-materialised join steps.
  - `join_sync::prune_orphaned_derived_datasets(model: &mut Model)` removing any `derived: true` dataset referenced by zero relationships.

- [ ] **Step 1: Write failing tests in `silver.rs` and `join_sync.rs`**

Add tests asserting:
1. `has_silver_returns_false_for_derived_dataset` (Review Focus #5).
2. `cleaning_spec_round_trips_word_rules_and_hyphen_flag_through_ossie`.
3. `sync_grid_join_to_model_adds_single_table_derived_dataset_and_skips_materialised_join_step` (`quake_regions` joined to `countries` syncs into `model.ossie.yaml` with `derived: true`; `orders_joined_customers` joined to `products` is skipped).
4. `prune_orphaned_derived_datasets_removes_unreferenced_derived_and_keeps_base_tables`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo nextest run -p brightfield-protocol silver:: && cargo nextest run -p brightfield-shell --lib join_sync::`
Expected: FAIL. Cost: ~15 s.

- [ ] **Step 3: Implement `silver.rs` and `join_sync.rs` updates**

Implement `has_silver` guard, `KeyWordRule` conversions, `is_eligible_derived_model_step`, updated `sync_grid_join_to_model`, and `prune_orphaned_derived_datasets`.

- [ ] **Step 4: Run full Part 1 verification**

Run:
```bash
cargo nextest run -p brightfield-ossie -p brightfield-protocol -p brightfield-engine
cargo nextest run -p brightfield-shell --lib join_sql:: join_sync:: join_profile_worker::
cargo xtask ci --step fmt && cargo xtask ci --step clippy
```
Expected: PASS, 0 failures, 0 warnings. Cost: ~35 s.

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-protocol/src/silver.rs crates/brightfield-shell/src/join_sync.rs
git commit -m "Sync joined single-table derived steps into Model and round-trip KeyWordRule cleaning specs"
```
Run `cargo xtask ci --step comment-citations` (Expected: PASS, ~2 s).
