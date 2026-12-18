# Direct Model-View Join Creation, Collapsible Join Quality Profile, and Inline Pre-Join Key Cleaning Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver synced two-tier Model and Protocol joins, direct Model-view join creation across Diagram, List, and Organise joins, a collapsible 3-column Join Profile workbench with `All | Matched (J) | Left Unmatched (L) | Right Unmatched (R)` Grid tabs and a persistent 1-line post-commit strip, and inline pre-join key cleaning recorded as explicit upstream `arc sql record` steps.

**Architecture:** Extend `brightfield-ossie` with relationship join/cleaning metadata and card-column layout; add a batched DuckDB `JoinProfile` and in-process fuzzy-suggestion engine in `brightfield-engine`; render card column previews, `+` drag ports, and self-explaining edge pills in `brightfield-render::model_scene`; and build a shared collapsible Join Profile workbench widget, `arc sql rewrite`/`reorder` sync orchestration, and asynchronous profile/sub-grid worker in `brightfield-shell` wired into both Model view and Grid view.

**Tech Stack:** Rust workspace (`brightfield-ossie`, `brightfield-engine`, `brightfield-render`, `brightfield-keys`, `brightfield-workbench`, `brightfield-shell`), DuckDB (`duckdb` crate via `WarmPreview` and read-only Protocol DB), Vello + Kurbo (`model_scene`), egui + `meridian-design` / `meridian-egui`, and pinned `arc` CLI (`arc operation record join-tables`, `arc sql record`, `arc sql rewrite`, `arc edit-protocol`).

**Spec:** Approved design specification (`2026-12-16-model-view-joins-and-join-quality-profile-design.md`).

## Global Constraints

- **Public repository hygiene:** Never include private planning identifiers, private repository names, local filesystem paths, or competitor-following phrasing in tracked source code, comments, commit messages, branch names, or pull request text.
- **Design system tokens only:** Every colour, spacing, border, and status role comes from `meridian-design` via `chrome::colour` (no literal hex values; must pass `token_discipline.rs` in both Light and Dark modes).
- **Layout taxonomy:** The collapsible Join Profile workbench lives as a docked split pane inside the Canvas (bottom split of Model view; top split of a joined table's Grid pane) and collapses to a 28 pt 1-line strip; no global window rail is added and header chrome stays 2 rows open / 1 collapsed.
- **No `#[allow(clippy::too_many_arguments)]` and no file over 5,000 lines:** Use focused parameter structs and child modules per `docs/source-layout.md`.
- **Determinism:** Never use `HashMap` on an order-bearing path; use `BTreeMap`/`BTreeSet` or explicit tie-breaking sorts.
- **SQL and `arc` ownership:** Standard exact/left-only joins record via `arc operation record join-tables`; clean steps and symmetric-normalised or in-place rewritten join steps record via `arc sql record` / `arc sql rewrite` with Brightfield's leading `-- brightfield-clean-keys: <json>` or `-- brightfield-join: <json>` comment ahead of an explicit `CREATE OR REPLACE TABLE "<step>" AS ...` statement (never writing into `arc`'s `-- generated:` / `-- operation:` namespace).
- **Lifecycle and narrow viewports:** Clear all new window state, caches, and per-frame drawn records on `documents_changed`, `adopt_boot`, `back_to_model`, and top-of-frame `draw` resets; bound every scrollable list and collapsible section with explicit height budgets.
- **Doc-comment attachment (`///`):** Never insert an item between a `///` block and its target; run `cargo xtask ci --step comment-citations` after every commit.

## Review Focus

1. **Row multiplication hidden behind `INNER JOIN` row loss:** When duplicate right keys multiply matched rows on an `INNER JOIN` whose total `output_rows <= left_total_rows`, `left_extra_rows = matched_output_rows - left_matched_rows > 0` must still trigger the `Role::Danger` fan-out alert (pinned in Task 2).
2. **NULL-key rows dropped by naive `NOT IN` exclusions:** Excluding a specific non-NULL unmatched key value (such as `'XK'`) must emit `WHERE "<col>" IS NULL OR "<col>" NOT IN ('XK')` so NULL-key rows are never dropped unless NULL exclusion is explicitly toggled (pinned in Task 1).
3. **Mixed storage types on a `using` join with symmetric Quick Normalise:** Joining an `INTEGER` column `id` to a `VARCHAR` column `id` with `Trim`/`Ignore case` enabled must cast both sides to `VARCHAR` in the clean steps and emit `coalesce(CAST(t."id" AS VARCHAR), CAST(o."id" AS VARCHAR)) AS "id"` so DuckDB binds cleanly and preserves output column names (pinned in Task 1).
4. **Multiple joins over the same table pair or shared lookup table:** Joining `flights.origin -> airports.code` and `flights.dest -> airports.code` with inline key cleaning on both must disambiguate both join steps (`flights_joined_airports`, `flights_joined_airports_on_dest`) and both clean steps (`flights_clean_keys`, `flights_dest_clean_keys`) and append both relationships in `model.ossie.yaml` without overwriting (pinned in Task 1 and Task 6).
5. **Grid operation or Chart launch while a diagnostic tab is active:** Dropped-row and duplicate-key tabs must disable Grid shaping, foot-row recording, and Chart creation with an explicit status sentence; surviving-output ephemeral slices (`J`/`L`/`R` when retained) must clear automatically with a status notice when starting a Grid operation or switching to Chart (pinned in Task 7).

---

### Task 1: Ossie Join Metadata, Brightfield SQL Header Parser, SQL Builders, and `arc` Rewrite/Reorder Wrappers

**Files:**
- Modify: `crates/brightfield-ossie/src/model.rs`
- Modify: `crates/brightfield-ossie/src/edit.rs`
- Modify: `crates/brightfield-ossie/src/lib.rs`
- Modify: `crates/brightfield-shell/src/operation.rs`
- Create: `crates/brightfield-shell/src/join_sql.rs`
- Modify: `crates/brightfield-shell/src/generated.rs`
- Modify: `crates/brightfield-shell/src/lib.rs`

**Interfaces:**
- Consumes: `brightfield_ossie::{Model, Relationship, RelationshipMeta, Edit, apply}`, `crate::operation::{record_sql, record_step, remove_step}`, `crate::run::arc_with_args`.
- Produces:
  - `brightfield_ossie::{KeyNormalise, KeyMapping, KeyCleaning}`
  - `RelationshipMeta` optional fields: `materialised_step`, `join_kind`, `prefix`, `left_clean_step`, `right_clean_step`, `key_cleaning`
  - `Edit::UpdateJoinMeta { relationship, join_kind, prefix, materialised_step, left_clean_step, right_clean_step, key_cleaning }`
  - `Edit::SyncJoin { from, to, from_columns, to_columns, join_kind, prefix, materialised_step, left_clean_step, right_clean_step, key_cleaning }`
  - `crate::operation::{rewrite_sql, reorder_step_before}` (reusing existing `crate::operation::remove_step` with its manifest-race protection and SQL file cleanup)
  - `crate::join_sql::{BRIGHTFIELD_JOIN_HEADER, BRIGHTFIELD_CLEAN_KEYS_HEADER, CleanSide, BrightfieldJoinHeader, BrightfieldCleanKeysHeader, parse_brightfield_join_header, parse_brightfield_clean_keys_header, parse_join_step_metadata, normalised_key_expr, clean_step_sql, materialised_join_sql, disambiguate_join_step_name, disambiguate_clean_step_name}`

- [ ] **Step 1: Write failing tests in `brightfield-ossie` and `brightfield-shell`**

In `crates/brightfield-ossie/src/edit.rs` (`mod tests`), add unit tests asserting:
- `KeyCleaning` and `RelationshipMeta` materialisation fields roundtrip through `brightfield_ossie::write` and `brightfield_ossie::read` while existing YAML without those keys reads with `None`.
- `Edit::SyncJoin` upserts an existing relationship matching `materialised_step` or `(from, to, from_columns, to_columns)`, and appends a second distinct relationship when `(from, to)` matches but `(from_columns, to_columns)` differs (`flights.origin -> airports.code` vs `flights.dest -> airports.code`).
- `Edit::UpdateJoinMeta` updates `join_kind`, `prefix`, `key_cleaning`, and clean/materialised step links without disturbing other fields.

In `crates/brightfield-shell/src/join_sql.rs` (`mod tests`), add unit tests asserting:
- `clean_step_sql` evaluates `CASE` value maps before symmetric normalisation, uses `SELECT * REPLACE (...)` with no `__join_key_*` columns when no symmetric chip is enabled, and adds `__join_key_<col>` starting with `CAST("<col>" AS VARCHAR)` when any symmetric chip is enabled.
- `clean_step_sql` emits `WHERE "<col>" IS NULL OR "<col>" NOT IN ('XK')` for non-NULL exclusions (Review Focus #2) and adds `"<col>" IS NOT NULL` only when `exclude_nulls == true`.
- `materialised_join_sql` emits `-- brightfield-join: <json>\nCREATE OR REPLACE TABLE "<name>" AS\n...`, strips all `__join_key_*` columns, emits `SELECT t.* EXCLUDE (...)` for `semi`/`anti`, emits `coalesce(CAST(t."id" AS VARCHAR), CAST(o."id" AS VARCHAR)) AS "id"` when left/right storage types differ on a `using` layout (Review Focus #3), emits `coalesce(t."id", o."id") AS "id"` when storage types match, and emits `COLUMNS(o.* EXCLUDE (...)) AS '<prefix>\0'` for `condition`/mixed layouts.
- `parse_join_step_metadata` parses both `-- brightfield-join: <json>` headers and unedited `arc operation record join-tables` (`-- generated:` + `-- operation:`) SQL files.
- `disambiguate_join_step_name` and `disambiguate_clean_step_name` disambiguate colliding joins on the same table pair without overwriting (`flights_joined_airports`, `flights_joined_airports_on_dest`, `flights_clean_keys`, `flights_dest_clean_keys`, `_2`) (Review Focus #4).
- `generated::parse_sql_step` accepts SQL files opening with `-- brightfield-join:` or `-- brightfield-clean-keys:` immediately before `CREATE OR REPLACE TABLE "<step>" AS` and extracts their `reads` cleanly.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p brightfield-ossie --lib && cargo test -p brightfield-shell --lib join_sql`
Expected: FAIL (missing types/module/functions).

- [ ] **Step 3: Implement `brightfield-ossie` metadata and edits**

Add `KeyNormalise`, `KeyMapping`, `KeyCleaning` to `crates/brightfield-ossie/src/model.rs` (re-exported in `lib.rs`). Add the six optional fields to `RelationshipMeta` with `#[serde(default, skip_serializing_if = "Option::is_none")]`. Add `Edit::UpdateJoinMeta` and `Edit::SyncJoin` to `crates/brightfield-ossie/src/edit.rs` and handle them in `apply`.

- [ ] **Step 4: Implement `arc` wrappers in `operation.rs`, `join_sql.rs`, and `generated.rs` header support**

Add `rewrite_sql` and `reorder_step_before` in `crates/brightfield-shell/src/operation.rs` using `arc sql rewrite --step <step> -- <sql>` and `arc edit-protocol reorder steps name=<step> before=<before>` (both verified against the pinned `arc` binary's `--help`). Reuse existing `crate::operation::remove_step` for step deletion so manifest-race checks and model-file cleanup are preserved.
Create `crates/brightfield-shell/src/join_sql.rs` with the header structs, parser, SQL builders, and name disambiguators, and declare `pub mod join_sql;` in `crates/brightfield-shell/src/lib.rs`.
Update `parse_sql_step` in `crates/brightfield-shell/src/generated.rs` to allow a single leading `-- brightfield-join:` or `-- brightfield-clean-keys:` comment line ahead of `CREATE OR REPLACE TABLE "<name>" AS` (without altering `parse_generated`'s handling of `-- generated:`).

- [ ] **Step 5: Verify tests, clippy, and commit**

Run: `cargo test -p brightfield-ossie --lib && cargo test -p brightfield-shell --lib join_sql && cargo test -p brightfield-shell --lib generated:: && cargo xtask ci --step fmt && cargo xtask ci --step clippy`
Expected: PASS.
Commit changes and run `cargo xtask ci --step comment-citations`.

---

### Task 2: Join Quality Profile Engine, In-Process Fuzzy Matcher, and Diagnostic Sub-Grid SQL (`brightfield-engine`)

**Files:**
- Create: `crates/brightfield-engine/src/join_profile.rs`
- Modify: `crates/brightfield-engine/src/lib.rs`
- Modify: `crates/brightfield-engine/src/preview.rs`

**Interfaces:**
- Consumes: `duckdb::Connection`, `WarmPreview`, `PreviewStop`, `PreviewRefusal`.
- Produces:
  - `brightfield_engine::join_profile::{JoinKind, JoinClause, JoinNormaliseFlags, JoinKeyMapping, JoinCleaningSpec, JoinProfileRequest, ObservedCardinality, ProfileScope, KeySuggestion, UnmatchedKeyEntry, MatchedKeyEntry, DuplicateKeyEntry, JoinProfile, JoinGridTab, TabMode, compute_join_profile_on_conn, compute_join_profile_in_db, rank_fuzzy_suggestions, tab_mode, diagnostic_subgrid_query, surviving_slice_predicate, describe_query_columns}` (also re-exported from `brightfield_engine`).
  - `WarmPreview::compute_join_profile(&self, req: &JoinProfileRequest, stop: &PreviewStop) -> Result<JoinProfile, PreviewRefusal>`
  - `WarmPreview::describe_sql_columns(&self, sql: &str) -> Result<Vec<(String, String)>, String>`

- [ ] **Step 1: Write failing unit tests in `crates/brightfield-engine/src/join_profile.rs`**

Add DuckDB-backed unit tests exercising real in-memory tables (`world_cities`-style dirty countries + duplicate-key fan-out + NULL keys + composite keys + custom SQL condition + all 7 join kinds):
- `profile_reports_unmatched_both_sides_and_fuzzy_suggestions`: left has `United States`, `United Kingdom`, `Netherlands`, `No country found for alpha-2 code: XK`, and `NULL`; right has `United States of America`, `United Kingdom of Great Britain and Northern Ireland`, `Netherlands (Kingdom of the)`, `Antarctica`. Asserts exact `left_total_rows`, `left_matched_rows`, `left_unmatched_rows`, `left_null_key_rows`, `right_unmatched` contains `Antarctica`, and `United States` gets top suggestion `United States of America` with `score >= 0.72`.
- `inner_join_fanout_warning_fires_even_when_output_rows_less_than_left_total` (Review Focus #1): left has 10 rows (6 unmatched, 4 matching a duplicated right key appearing 2x -> `matched_output_rows = 8`, `output_rows = 8 < 10`, `left_matched_rows = 4`, `left_extra_rows = 4`, `matched_fanout_ratio = 2.0`). Asserts `has_fanout_warning(JoinKind::Inner) == true`, `right_duplicate_keys == 1`, and `top_duplicate_keys` lists the key with `multiplicity == 2`.
- `semi_anti_and_cross_cardinality_and_tab_modes`: asserts `semi` and `anti` never report fan-out; `cross` computes `output_rows == left_total_rows * right_total_rows` and hides `J`/`L`/`R`/duplicate tabs (`TabMode::Hidden`); asserts exact `TabMode` (`SurvivingSlice` vs `ReadOnlySubGrid` vs `Hidden`) across all 7 join kinds for every `JoinGridTab`.
- `normalise_recovery_rows_detects_case_and_whitespace_fixes`: left has `' France '` while right has `'france'`; with chips OFF, asserts `normalise_recovery_rows == 1`; with `trim_spaces` + `ignore_case` ON, asserts 100% matched and `normalise_recovery_rows == 0`.
- `custom_condition_computes_counts_without_key_lists`: range/compound `custom_condition` produces exact `left_matched_rows`, `right_matched_rows`, `output_rows`, and empty key-value lists.
- `diagnostic_subgrid_query_returns_expected_dropped_and_duplicate_rows`: executes generated SQL for `RightUnmatched` on a `LEFT JOIN` and `DuplicateKeys` on a duplicating `LEFT JOIN`, verifying real DuckDB rows returned.
- `describe_query_columns_detects_column_set_and_types`: executes `DESCRIBE` on a join query and returns exact `(name, duckdb_type)` pairs.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p brightfield-engine --lib join_profile`
Expected: FAIL (module not found).

- [ ] **Step 3: Implement `crates/brightfield-engine/src/join_profile.rs` and `WarmPreview` hooks**

Implement the structs, deterministic in-process Jaro-Winkler + token/prefix containment ranker (`threshold >= 0.72`, capped to 500 unmatched right keys, top 3 suggestions per unmatched left key), batched DuckDB profile SQL (evaluating value maps before symmetric normalisation via CTEs on the connection without mutating any table, handling single and composite clauses, NULL separation, matched-row fan-out, and `normalise_recovery_rows` probe), `tab_mode`, `diagnostic_subgrid_query`, `surviving_slice_predicate`, `describe_query_columns`, `compute_join_profile_in_db`, and `WarmPreview::compute_join_profile` / `describe_sql_columns`.

- [ ] **Step 4: Run tests, clippy, and commit**

Run: `cargo test -p brightfield-engine --lib join_profile && cargo xtask ci --step fmt && cargo xtask ci --step clippy`
Expected: PASS.
Commit changes and run `cargo xtask ci --step comment-citations`.

---

### Task 3: Model Layout Column Previews, Diagram Drag Ports, Self-Explaining Edge Pills, and Key Availability (`brightfield-ossie`, `brightfield-render`, `brightfield-keys`, `brightfield-shell`)

**Files:**
- Modify: `crates/brightfield-ossie/src/layout.rs`
- Modify: `crates/brightfield-ossie/src/lib.rs`
- Modify: `crates/brightfield-render/src/model_scene.rs`
- Modify: `crates/brightfield-render/tests/model_scene.rs`
- Modify: `crates/brightfield-keys/src/availability.rs`
- Modify: `crates/brightfield-keys/src/registry.rs`
- Modify: `crates/brightfield-shell/src/window/situation.rs`

**Interfaces:**
- Consumes: `brightfield_ossie::{Model, Dataset, Relationship, Role}`, `meridian_design::{semantic, spacing, viz}`.
- Produces:
  - `brightfield_ossie::{CardColumn, Card}` (`Card` adds `columns: Vec<CardColumn>`, `more_columns: usize`, `open_grid_y: Option<f64>`)
  - `brightfield_ossie::EdgeLabel` (adds `cardinality: String`, `match_pct: Option<f64>`, `warning_count: u64`, `has_fanout: bool`)
  - `brightfield_render::model_scene::{PortSide, ModelHover, DragWire, ModelHit, render_model_interactive, hit_test_detailed, card_port_point}` (preserving `render_model` and `hit_test` for backwards compatibility)
  - `brightfield_keys::Condition::TwoModelTables` pushed into `Situation::conditions` whenever Model view holds at least two materialised datasets, replacing `NEEDS_MODEL_TABLE` on `add-join` with `&[Need::Selected(Selected::Model), Need::Condition(Condition::TwoModelTables)]` so the always-visible header button, ribbon, palette, and menu are enabled whenever 2+ tables exist (even without a selected card) and greyed with `"Add join needs at least two tables."` otherwise.

- [ ] **Step 1: Write failing tests**

In `crates/brightfield-ossie/src/layout.rs` (`mod tests`):
- `card_columns_order_join_keys_then_pk_then_finetype_then_remaining_capped_at_four`: dataset with 7 fields (generic text, FineType `geography.location.country`, PK `id`, active join key `country_code`, plus 3 others) yields exactly 4 `CardColumn`s in spec priority order with `more_columns == 3`.
- `edge_label_carries_keys_cardinality_match_pct_and_warning_count`: verifies `EdgeLabel` formats `<left> = <right> · N:1 · 93.5%` and populates `warning_count` and `has_fanout`.

In `crates/brightfield-render/tests/model_scene.rs`:
- Update/add tests asserting `hit_test_detailed` resolves `ModelHit::CardColumn`, `ModelHit::CardPort`, `ModelHit::CardOpenGrid`, `ModelHit::Relationship`, and `ModelHit::Dataset`, and `render_model_interactive` renders cards with formatted thousands row counts (`33,237 rows`), 4 columns, `+` ports on hover, rubber-band drag wire, and edge pills cleanly in both Light and Dark modes.

In `crates/brightfield-keys`:
- Add availability test asserting `add-join` is enabled when `Selected::Model` is active and `Condition::TwoModelTables` is in `Situation::conditions` (with no table selected), and disabled with `"Add join needs at least two tables."` when `Condition::TwoModelTables` is absent.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p brightfield-ossie --lib layout:: && cargo test -p brightfield-keys && cargo test -p brightfield-render --test model_scene`
Expected: FAIL.

- [ ] **Step 3: Implement card-column layout, scene rendering/hit-testing, and `TwoModelTables` availability**

Update `crates/brightfield-ossie/src/layout.rs` with deterministic 4-column selection, `Card` height sizing (widening `CARD_WIDTH` to `236.0` and `BAND_GAP` to `300.0` so column names + FineType tags + self-explaining pills fit cleanly without clipping), and enriched `EdgeLabel`.
Update `crates/brightfield-render/src/model_scene.rs` to draw thousands-separated row counts, up to 4 column rows (active/proposed join keys tinted with `sem.column_shading.source_wash`, FineType leaf suffix on right), `+<N> more columns` + `Open grid` footer row, `+` connector port circles on hovered/selected card/column edges, active rubber-band `DragWire` Bezier, and self-explaining edge pills with `Role::Warning`/`Role::Danger` badges.
Update `crates/brightfield-keys/src/availability.rs` and `registry.rs` to add `Condition::TwoModelTables` and replace `NEEDS_MODEL_TABLE` on `add-join` with `NEEDS_MODEL_TWO_TABLES` (`&[Need::Selected(Selected::Model), Need::Condition(Condition::TwoModelTables)]`), and update `crates/brightfield-shell/src/window/situation.rs` to push `Condition::TwoModelTables` into `Situation::conditions` when at least two materialised model datasets exist.

- [ ] **Step 4: Run tests, clippy, and commit**

Run: `cargo test -p brightfield-ossie && cargo test -p brightfield-keys && cargo test -p brightfield-render --test model_scene && cargo xtask ci --step fmt && cargo xtask ci --step clippy`
Expected: PASS.
Commit changes and run `cargo xtask ci --step comment-citations`.

---

### Task 4: Direct Model-View Join Creation (Diagram, List, Organise Joins) and Model Stage Tab Sync (`brightfield-shell`)

**Files:**
- Modify: `crates/brightfield-shell/src/model_pane.rs`
- Modify: `crates/brightfield-shell/src/model_inspector.rs`
- Modify: `crates/brightfield-shell/src/organise_joins.rs`
- Modify: `crates/brightfield-shell/src/organise_joins_view.rs`
- Modify: `crates/brightfield-shell/src/window/model_pane.rs`
- Modify: `crates/brightfield-shell/src/window/situation.rs`
- Modify: `crates/brightfield-shell/src/window/overlay.rs`

**Interfaces:**
- Consumes: `brightfield_render::model_scene::{ModelHit, DragWire, ModelHover, render_model_interactive, hit_test_detailed}`, `crate::operation_ui::join_tables::rank_join_keys`, `brightfield_engine::preview::JoinSampleStats`.
- Produces:
  - `ModelAction::MaterialiseJoin(String)`
  - `ModelAction::InspectJoin(String)`
  - `ModelAction::OpenAddJoin { from: Option<String>, to: Option<String> }`
  - `ModelAction::Rediscover`
  - `OrganiseBuilder` (inline `+ Add join` builder inside `Organise` with live overlap `%` sampling and `Add` action)
  - `Organise::Effect::AddJoin { from, from_col, to, to_col }` and `Organise::Effect::InspectProfile(String)`
  - `ModelPane::sample_best_join_keys(&self, from: &str, to: &str) -> Option<(String, String)>` (reusing PR #787's overlap-aware ranker over Protocol DB)
  - `ModelDrawn` records for header `+ Add join` / `Rediscover`, List `Joins (N)` / `Tables (N)` rows & inline buttons, and `Organise` builder state.

- [ ] **Step 1: Write failing tests**

In `crates/brightfield-shell/src/organise_joins.rs` (`mod tests`):
- `organise_builder_present_when_model_has_zero_joins_and_adds_join`: model with 2 tables and 0 joins opens `Organise` with an inline builder populated with valid tables/columns and submitting emits `Effect::AddJoin`.
- `organise_rows_carry_match_pct_cardinality_warning_and_inspect_profile`: asserts each `Row` carries formatted `match_pct`, `cardinality`, `warning`, and triggering inspect emits `Effect::InspectProfile(rel)`.

In `crates/brightfield-shell/tests/model_pane.rs` (or a focused unit test in `model_pane.rs`):
- Always-visible `+ Add join` and `Rediscover` appear in Model header in `Diagram` and `List` views; `+ Add join` is dimmed with `"Add join needs at least two tables."` when < 2 materialised tables exist.
- `List` view draws `Joins (N)` top section with inline `Materialise step ->` / `Open step`, `Edit`, `Keep` (if proposal), `Drop` buttons and `Tables (N)` second section with inline `+ Join` and `Open grid` buttons.
- Dragging from a card's column port to another card's column immediately adds a join with that exact `(from_col, to_col)` pair and selects it.
- Opening Model view activates `Stage::Model` in `RibbonState`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p brightfield-shell --lib organise_joins && cargo nextest run -p brightfield-shell --test shell model_pane::`
Expected: FAIL.

- [ ] **Step 3: Implement Model header, Diagram hover/drag/context-menu, List view rewrite, Organise joins inline builder, and Stage::Model sync**

1. Add `sample_best_join_keys(&self, from: &str, to: &str)` in `model_pane.rs` / `model_inspector.rs` reusing `brightfield_engine::preview::sample_join_candidates_on_conn` (or read-only DB helper) + `operation_ui::join_tables::rank_join_keys` so `+ Add join` and card-to-card drag default to overlap-aware keys rather than blind same-name matching.
2. Update `model_pane.rs::ui`: add always-visible `+ Add join` and `Rediscover` buttons beside `Diagram | List | Ossie file`; on `Diagram`, pass `ModelHover` and `DragWire` to `render_model_interactive`, handle `ModelHit::CardPort`, `ModelHit::CardColumn`, `ModelHit::CardOpenGrid`, and edge right-click context menu; on `List`, render `Joins (N)` above `Tables (N)` with inline action buttons.
3. Update `organise_joins.rs` and `organise_joins_view.rs`: enrich rows with `match%`, `cardinality`, warning badge, and `Inspect profile`; render the inline `+ Add join` builder row (From table, From column, To table, To column, live overlap `%` badge, `Add` button) even on 0-join models; wire `Effect::AddJoin` and `Effect::InspectProfile` in `window/overlay.rs`.
4. Update `window/model_pane.rs` (`open_model_pane_with` and `back_to_model`): set `self.ribbon.select_stage(Stage::Model)` when entering Model view so the title band highlights `Model` instead of stale `Shape`.
5. Keep right-side `model_inspector` intact for both tables and joins in Task 4 so intermediate commits remain usable; Task 7 switches `Selection::Relationship(_)` atomically from right-side `model_inspector` to the bottom-docked Join Profile workbench.

- [ ] **Step 4: Run tests, clippy, and commit**

Run: `cargo test -p brightfield-shell --lib organise_joins && cargo nextest run -p brightfield-shell --test shell organise_joins:: && cargo nextest run -p brightfield-shell --test shell model_pane:: && cargo xtask ci --step fmt && cargo xtask ci --step clippy`
Expected: PASS (updating any old assertions in `organise_joins.rs` / `model_pane.rs` that asserted the dead-end empty message or old List layout).
Commit changes and run `cargo xtask ci --step comment-citations`.

---

### Task 5: Collapsible 3-Column Join Profile Workbench Widget & Inline Key Cleaning UI (`brightfield-shell`)

**Files:**
- Create: `crates/brightfield-shell/src/join_profile_ui.rs`
- Modify: `crates/brightfield-shell/src/lib.rs`

**Interfaces:**
- Consumes: `brightfield_engine::join_profile::{JoinKind, JoinClause, JoinNormaliseFlags, JoinKeyMapping, JoinCleaningSpec, JoinProfile, JoinGridTab, TabMode, tab_mode}`, `brightfield_workbench::chrome`, `meridian_design::{semantic, scales, spacing, Role}`.
- Produces:
  - `JoinWorkbenchMode` (`ModelEdge { relationship, is_proposal, materialised_step }`, `GridDraft`, `GridCommitted { step_name, dirty, schema_warning }`)
  - `BarSlice` (`LeftIncluded`, `LeftExcluded`, `RightIncluded`, `RightExcluded`)
  - `JoinWorkbenchState` (join kind, clauses, advanced SQL condition, prefix, `JoinCleaningSpec`, `expanded`, `height`, `active_tab`, `bar_filter`, `key_filter`, inline mapping popover state, `profile: Option<JoinProfile>`, `loading: bool`, `error: Option<String>`)
  - `JoinWorkbenchAction` (config edits, normalise/mapping/exclusion edits, `MaterialiseStep`, `OpenStep(String)`, `KeepJoin`, `DropJoin`, `ShowInFile`, `ApplyInPlace`, `ConfirmSchemaBreakingApply`, `CommitDraft`, `CancelDraft`, `SelectTab(JoinGridTab)`, `OpenSourceTable(String)`, `DeduplicateTable(String)`, `ToggleExpanded(bool)`)
  - `JoinWorkbenchDrawn` (non-vacuous test hooks recording strip text, badges, tabs, unmatched entries, changes bar, action button rects)
  - `draw_workbench(ui, state, mode_ctx, left_cols, right_cols, theme) -> (Vec<JoinWorkbenchAction>, JoinWorkbenchDrawn)`
  - `draw_collapsed_strip(ui, state, theme) -> (Vec<JoinWorkbenchAction>, JoinWorkbenchDrawn)`
  - `draw_join_grid_tabs(ui, state, theme) -> (Vec<JoinWorkbenchAction>, JoinGridTabsDrawn)`

- [ ] **Step 1: Write failing unit tests in `crates/brightfield-shell/src/join_profile_ui.rs`**

Add egui headless UI tests (`egui::Context::default().run(...)`) asserting:
- `collapsed_strip_wording_for_clean_unmatched_and_fanout`: asserts exact 1-line strip copy and action buttons for (a) clean 100% matched `N:1 (1.00x)`, (b) unmatched warning (`8 unmatched values (2,148 rows)` + `[Show unmatched (2,148)]` + `[Expand Join Profile]`), and (c) fan-out danger (`Row multiplication: ... +5,980 extra rows` + `[Inspect duplicates]` + `[Expand Join Profile]`).
- `expanded_workbench_renders_three_columns_venn_bars_normalise_and_changes_bar`: runs a frame over a `JoinProfile` with unmatched left/right keys and fuzzy suggestions; asserts `JoinWorkbenchDrawn` records all 7 Venn kinds, Included/Excluded bars, Quick Normalise chips + recovery badge, left/right unmatched lists, and `Pre-join key fixes (N)` Changes bar after applying a mapping.
- `custom_condition_shows_equality_note_in_columns_two_and_three`: asserts Columns 2 and 3 render `"Key-value lists apply to equality clauses; use L / R tabs to inspect unmatched rows"` when `advanced_condition` is active.
- `grid_tabs_omit_jlr_on_cross_and_show_readonly_banner_on_dropped_subgrid`: asserts `cross` renders only `All output`, and selecting `Right Unmatched · R` on a `LEFT JOIN` marks `read_only_subgrid == true` with `Open <table> in Grid`.
- `token_discipline`: verify zero literal hex colours exist in `join_profile_ui.rs` (all colours via `chrome::colour` / `meridian_design`).

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p brightfield-shell --lib join_profile_ui`
Expected: FAIL.

- [ ] **Step 3: Implement `crates/brightfield-shell/src/join_profile_ui.rs`**

Implement the 3-column Join Profile workbench (default height 210 pt, resizable divider clamping `[165.0, 320.0]`, bounded scroll areas in Columns 2 and 3 so narrow viewports never clip sibling controls), clickable 7-kind Venn diagrams painted with `ui.painter()` in `meridian-design` tokens, clickable Included/Excluded stacked bars, Quick Normalise chips + recovery prompt badge, inline unmatched-key 1-click `Map -> <suggestion>` button + custom target / `Exclude rows with this value` popover, `NULL` summary row with `Exclude NULLs` toggle, `Pre-join key fixes` Changes bar with `Undo all`, collapsed 28 pt strip, and `All | Matched (J) | Left Unmatched (L) | Right Unmatched (R)` + Duplicates tab bar. Declare `pub mod join_profile_ui;` in `crates/brightfield-shell/src/lib.rs`.

- [ ] **Step 4: Run tests, token discipline check, clippy, and commit**

Run: `cargo test -p brightfield-shell --lib join_profile_ui && cargo nextest run -p brightfield-shell --test shell token_discipline:: && cargo xtask ci --step fmt && cargo xtask ci --step clippy`
Expected: PASS.
Commit changes and run `cargo xtask ci --step comment-citations`.

---

### Task 6: Synced Two-Tier Materialisation, In-Place Rewrites with Schema Guard, and Bidirectional Grid `&` Sync (`brightfield-shell`)

**Files:**
- Create: `crates/brightfield-shell/src/join_sync.rs`
- Modify: `crates/brightfield-shell/src/lib.rs`
- Modify: `crates/brightfield-shell/src/window/save.rs`
- Modify: `crates/brightfield-shell/src/window/model_pane.rs`
- Modify: `crates/brightfield-shell/src/model_pane.rs`

**Interfaces:**
- Consumes: `crate::join_sql::*`, `crate::operation::{record_step, record_sql, rewrite_sql, reorder_step_before, remove_step, StepRemoval}`, `brightfield_ossie::{Model, Edit, apply, KeyCleaning}`, `brightfield_engine::join_profile::describe_query_columns`.
- Produces:
  - `MaterialiseResult { step_name, left_clean_step, right_clean_step, relationship_name }`
  - `SchemaGuardResult { Ok, NeedsConfirmation { removed_columns, affected_steps, affected_charts } }`
  - `join_sync::materialise_model_join(runner, dir, model, rel_name, cfg) -> Result<(Model, MaterialiseResult), String>`
  - `join_sync::check_rewrite_schema_guard(dir, step_name, cfg) -> Result<SchemaGuardResult, String>` (evaluates the candidate output columns by inlining any pending left/right clean-step SQL as CTEs over the existing source tables before running `DESCRIBE`, so adding key cleaning to a committed join with no existing clean-step tables succeeds cleanly)
  - `join_sync::rewrite_committed_join(runner, dir, model_opt, step_name, cfg) -> Result<(Option<Model>, MaterialiseResult), String>`
  - `join_sync::sync_grid_join_to_model(dir, step_name, header) -> Result<bool, String>`
  - `join_sync::drop_model_join_plan(dir, model, rel_name) -> DropJoinPlan { materialised_step, clean_steps, downstream_readers }`
  - `join_sync::remove_materialised_join_steps(runner, dir, plan) -> Result<(), String>`

- [ ] **Step 1: Write failing integration tests in `crates/brightfield-shell/src/join_sync.rs`**

Add real temp-folder Protocol tests using the pinned `arc` runner (`tests/support/harness` pattern or unit test with `Runner::this_binary()` / `arc`):
- `materialise_exact_join_records_arc_join_tables_and_updates_ossie`: materialising `world_cities.country = countries.name` with no symmetric chips records `arc operation record join-tables`, runs `arc`, creates `world_cities_joined_countries` in DuckDB, and writes `materialised_step: world_cities_joined_countries` into `model.ossie.yaml`.
- `materialise_with_symmetric_normalise_emits_both_clean_steps_and_excludes_helper_columns`: with `Trim + Ignore case` + value map `United States -> United States of America`, records `world_cities_clean_keys`, `countries_clean_keys`, and `world_cities_joined_countries` (via `arc sql record` with `-- brightfield-join:`), runs `arc`, verifies output table contains zero `__join_key_*` columns and holds display value `'United States of America'`.
- `in_place_rewrite_preserves_step_and_guards_schema_breaking_edits`: switching `left -> inner` passes schema guard and rewrites in place via `arc sql rewrite` preserving `-- brightfield-join:` header; adding key cleaning (both value maps and symmetric normalise chips) to an already-committed join that has no clean steps yet passes `check_rewrite_schema_guard` with `SchemaGuardResult::Ok` (never failing on missing unrun clean tables); changing `prefix` when a downstream filter step reads `countries_region` triggers `SchemaGuardResult::NeedsConfirmation` naming that downstream step.
- `undo_all_key_fixes_removes_unshared_clean_steps`: rewriting a cleaned join with empty `KeyCleaning` removes `left_clean_step` and `right_clean_step` via `operation::remove_step`, verifies both steps and their `models/*_clean_keys.sql` files are deleted, and clears them on `model.ossie.yaml`.
- `grid_join_sync_appends_distinct_key_pair_and_skips_derived_step` (Review Focus #4): committing `flights.origin -> airports.code` and `flights.dest -> airports.code` writes two distinct relationships in `model.ossie.yaml`; committing a join over `flights_filtered` (not in `model.datasets`) skips `model.ossie.yaml` sync without error.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p brightfield-shell --lib join_sync`
Expected: FAIL.

- [ ] **Step 3: Implement `join_sync.rs` and wire into `window/save.rs` and `window/model_pane.rs`**

Create `crates/brightfield-shell/src/join_sync.rs` implementing materialisation, clean-step ordering (`reorder_step_before`), schema-guard `DESCRIBE` comparison (inlining pending clean-step SQL as CTEs over existing source tables so unrun clean steps never break `DESCRIBE`) + downstream step/chart scanner, in-place `rewrite_sql`, undo-clean-step pruning via `operation::remove_step` (handling `StepRemoval::Gone`, `Removed { left_behind }`, and `NotPutBack`), drop-plan inspection, and Grid-to-Model sync.
Wire `sync_grid_join_to_model` (plus optional inline key-cleaning step recording on Grid `&` save) into `MeridianApp::record_pending` in `crates/brightfield-shell/src/window/save.rs` (and reload `self.model` when a synced write updates `model.ossie.yaml`, invalidating `ModelDoc` spine).
Wire `ModelAction::MaterialiseJoin` and `Selection::Relationship` in `open_model_in_grid` (`crates/brightfield-shell/src/window/model_pane.rs`) to materialise via `materialise_model_join` and open the resulting first-class Spine node via `Selection::Dataset(step_name)` (`ModelGrid::Table`, `views_are_steps = true`), replacing ephemeral `.grid/<join>.parquet` snapshots.

- [ ] **Step 4: Run tests, clippy, and commit**

Run: `cargo test -p brightfield-shell --lib join_sync && cargo xtask ci --step fmt && cargo xtask ci --step clippy`
Expected: PASS.
Commit changes and run `cargo xtask ci --step comment-citations`.

---

### Task 7: Async Join Profile Worker, Model & Grid Workbench Integration, Ephemeral/Sub-Grid Tabs, and Spine Warning Badges (`brightfield-shell`)

**Files:**
- Create: `crates/brightfield-shell/src/join_profile_worker.rs`
- Modify: `crates/brightfield-shell/src/lib.rs`
- Modify: `crates/brightfield-shell/src/operation_ui/reads.rs`
- Modify: `crates/brightfield-shell/src/operation_ui/join_tables.rs`
- Modify: `crates/brightfield-shell/src/window.rs`
- Modify: `crates/brightfield-shell/src/window/operation_host.rs`
- Modify: `crates/brightfield-shell/src/window/grid_pane.rs`
- Modify: `crates/brightfield-shell/src/window/model_pane.rs`
- Modify: `crates/brightfield-shell/src/window/rails.rs`
- Modify: `crates/brightfield-shell/src/window/frame.rs`
- Modify: `crates/brightfield-shell/src/window/node_move.rs`
- Modify: `crates/brightfield-shell/src/protocol/spine.rs`

**Interfaces:**
- Consumes: `crate::join_profile_ui::*`, `crate::join_sync::*`, `crate::join_sql::parse_join_step_metadata`, `brightfield_engine::join_profile::*`.
- Produces:
  - `JoinProfileWorker` + `JoinProfileCacheKey` (`(dir, key_id, sql_hash, db_mtime, db_len)`) computing `JoinProfile` and read-only diagnostic sub-grid `GridPage` asynchronously off the UI thread.
  - `MeridianApp` workbench state (cleared on `documents_changed`, `adopt_boot`, `back_to_model`, and top-of-frame `draw` resets for `drawn` records), plus test hooks: `join_workbench_drawn()`, `join_strip_text()`, `join_grid_tabs_drawn()`, `is_join_subgrid_readonly()`.

- [ ] **Step 1: Write failing tests for worker caching, Grid/Model Join Profile wiring, and diagnostic tab guards**

Add unit tests in `crates/brightfield-shell/src/join_profile_worker.rs`:
- `cache_invalidates_when_sql_hash_or_db_mtime_changes`
- `subgrid_query_returns_readonly_page_for_right_unmatched_and_duplicates`

Add shell end-to-end tests in `crates/brightfield-shell/tests/join_profile_workbench.rs` (declared in `crates/brightfield-shell/tests/shell.rs`):
- `selecting_model_edge_docks_2b_below_canvas_and_hides_right_model_inspector`
- `grid_join_setup_uses_top_docked_2b_and_leaves_right_rail_on_columns`
- `committed_join_persists_collapsed_strip_across_reopen_and_auto_collapses_on_chart_switch`
- `diagnostic_subgrid_disables_shaping_and_chart_while_ephemeral_slice_clears_on_op` (Review Focus #5)
- `committed_join_with_unmatched_or_fanout_displays_spine_warning_mark`

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p brightfield-shell --lib join_profile_worker && cargo nextest run -p brightfield-shell --test shell join_profile_workbench::`
Expected: FAIL.

- [ ] **Step 3: Implement `join_profile_worker.rs` and wire Model view, Grid `&`, Committed Joins, Diagnostic Sub-Grids, and Spine Marks**

1. Implement `crates/brightfield-shell/src/join_profile_worker.rs` (single latest-wins worker thread for `JoinProfile` + read-only sub-grid pages over read-only Protocol DB, keyed by `(dir, key_id, sql_hash, db_mtime, db_len)`).
2. Extend `operation_ui/reads.rs` (`DraftReads`) to compute live `JoinProfile` on its already-open `WarmPreview` whenever a `join-tables` draft changes (returning `JoinProfile` alongside `DraftAnswer`, plus computing live SQL with key-cleaning CTEs when chips/mappings are toggled during draft setup).
3. In `window/operation_host.rs` & `window/rails.rs`: when `making.spec.long_name == "join-tables"`, suppress the narrow right-rail `Section::Operation` form (keeping the right rail on `Columns`) and route `making` to the top-docked Join Profile workbench in `window/grid_pane.rs`! Keep `operation_ui/join_tables.rs` public constants/ranker intact and sync draft edits bidirectionally between `JoinWorkbenchState` and `making.draft`.
4. In `window/model_pane.rs` & `model_pane.rs`: when a `Selection::Relationship(name)` is selected in Model view, close right-side `model_inspector` and dock the Join Profile workbench at the bottom of the Model canvas (default 210 pt, resizable `[165, 320]`), feed it from `JoinProfileWorker`, update `Model` edge pills with live `match%`/warning counts, and dispatch `MaterialiseStep`, `KeepJoin`, `DropJoin` (with materialised-step confirmation warning), `ShowInFile`, and live key-cleaning/clause edits.
5. In `window/grid_pane.rs`, `window/node_move.rs`, `window/frame.rs`:
   - Detect when the focused Grid node is a committed join step (via `parse_join_step_metadata` on its SQL file, covering both own-files and single-file Protocols!).
   - Manage default expanded/collapsed state: expanded during draft creation, edge inspection, or first open of a committed join with unresolved warnings; auto-collapsed to 28 pt 1-line strip on `Collapse`, on clean 100%-matched `N:1`/`1:1` joins, or when switching to `Chart` or `Split` view.
   - Render `draw_join_grid_tabs` directly above the Grid table rows:
     - On `TabMode::SurvivingSlice`: apply ephemeral `WHERE` slice on the grid query without touching `foot` or `PendingWork`; clear it with a status-band notice whenever the explorer starts a Grid operation or switches to `Chart`.
     - On `TabMode::ReadOnlySubGrid`: render the read-only diagnostic sub-grid table over the source table schema (from `JoinProfileWorker` or `WarmPreview`), refuse Grid shaping operations, foot-row `where`/`order by` recording, and Chart creation with an explicit status sentence, and wire `Open <table> in Grid` and `Deduplicate <table>` buttons.
   - Wire `ApplyInPlace` on dirty committed joins through `join_sync::check_rewrite_schema_guard` -> optional inline confirmation -> `join_sync::rewrite_committed_join`, refreshing the Protocol and marking downstream steps stale.
6. In `crates/brightfield-shell/src/protocol/spine.rs`: attach a warning mark (`row.marks`) on committed join Spine rows whose cached/verified `JoinProfile` reports unmatched keys or row multiplication.
7. Ensure `documents_changed`, `adopt_boot`, `back_to_model`, and `MeridianApp::draw` reset all per-document and per-frame join workbench state cleanly.

- [ ] **Step 4: Run tests, clippy, and commit**

Run: `cargo test -p brightfield-shell --lib join_profile_worker && cargo nextest run -p brightfield-shell --test shell join_profile_workbench:: && cargo xtask ci --step fmt && cargo xtask ci --step clippy`
Expected: PASS.
Commit changes and run `cargo xtask ci --step comment-citations`.

---

### Task 8: End-to-End Regression Suite, Existing Test Updates, Docs Fold, Full Gate, and Multi-Table Verification

**Files:**
- Modify: `crates/brightfield-shell/tests/model_inspector.rs` (update join-open assertions for first-class materialised Spine step and Join Profile coexistence)
- Modify: `crates/brightfield-shell/tests/operation_join_tables.rs` (update form-hosting assertions for top-docked Join Profile workbench)
- Modify: `crates/brightfield-shell/tests/model_pane.rs`, `organise_joins.rs`, `open_places.rs`, `spine_beside_the_model.rs` (verify/update where touched)
- Create: `crates/brightfield-shell/tests/model_view_join_creation.rs` (registered in `crates/brightfield-shell/tests/shell.rs`)
- Create: `crates/brightfield-shell/tests/inline_key_cleaning.rs` (registered in `crates/brightfield-shell/tests/shell.rs`)
- Create: `docs/model-joins.md` (folded durable feature record covering synced Model and Protocol joins, Diagram card columns and drag ports, the collapsible 3-column Join Profile workbench with persistent strip, and inline pre-join key cleaning)
- Modify: `CLAUDE.md` (add `docs/model-joins.md` to Docs index)
- Modify: `docs/operation-forms.md` (update decision 47 to describe the top-docked Join Profile workbench, bidirectional Model sync, and inline key cleaning)
- Delete: `docs/superpowers/plans/2026-12-19-model-view-joins-and-join-quality-profile.md` (deleted on branch once folded)

**Interfaces:**
- Consumes: All modules from Tasks 1 to 7.
- Produces: Complete verified test suite, folded documentation, clean `cargo xtask ci` run, multi-table GUI walk verification evidence, and ready pull request.

- [ ] **Step 1: Write end-to-end tests in `model_view_join_creation.rs` and `inline_key_cleaning.rs`**

Cover the complete multi-table exploration flows end-to-end:
- `model_view_join_creation.rs`: multi-table `world_cities` + `countries` fixture opens in Model view with `Model` stage tab active, cards showing up to 4 prioritised columns (`country`, `name`), always-visible `+ Add join` in Diagram/List/Organise, creating a join via drag/List/Organise, inspecting the Join Profile showing all unmatched countries (`United States`, `United Kingdom`, `Netherlands`, `'No country found for alpha-2 code: XK'`) and right-side unmatched keys (`United States of America`, `Antarctica`), clicking `Materialise as Protocol step ->` to produce a first-class clickable Spine step, filtering/charting downstream of it, and Grid `&` syncing back into `model.ossie.yaml` (upsert + distinct-key append + skipping derived steps).
- `inline_key_cleaning.rs`: applying Quick Normalise chips + 1-click fuzzy value mapping (`United States -> United States of America`) + NULL-safe exclusion (`'No country found for alpha-2 code: XK'`) inside the Join Profile, committing to record `world_cities_clean_keys`, `countries_clean_keys`, and `world_cities_joined_countries`, verifying zero `__join_key_*` columns in DuckDB output, verifying display case preserved, verifying single-file Protocol reopen restores the Join Profile and key cleaning, verifying in-place schema-preserving rewrite and schema-breaking downstream warning, and verifying `Undo all` removes unshared clean steps and their SQL files.

- [ ] **Step 2: Run all touched `brightfield-shell` end-to-end tests**

Run:
```bash
cargo nextest run -p brightfield-shell --test shell \
  model_view_join_creation:: \
  inline_key_cleaning:: \
  join_profile_workbench:: \
  operation_join_tables:: \
  model_inspector:: \
  model_pane:: \
  model_reshape:: \
  organise_joins:: \
  spine_beside_the_model:: \
  open_places:: \
  activity_switcher:: \
  token_discipline:: \
  menu_commands::
```
Expected: PASS (0 failures).

- [ ] **Step 3: Fold spec and plan into `docs/model-joins.md` and update `CLAUDE.md` / `docs/operation-forms.md`**

Write `docs/model-joins.md` in plain English (no private planning refs, no option shorthand, and no naming of external products), add its index entry to `CLAUDE.md`, update `docs/operation-forms.md` decision 47, and delete this temporary plan file before final commit.

- [ ] **Step 4: Run full local gate (`cargo xtask ci`) and live multi-table GUI walk**

Run: `cargo xtask ci`
Expected: PASS across every step (`fmt`, `clippy`, `doc`, `deny`, `comment-citations`, `shell-test-suites`, `workflow-coverage`, `test-default`, `test-one-thread`).
Run a live multi-table GUI walk in a macOS VM confirming `world_cities.csv` + `countries.csv` direct Model join creation, unmatched country diagnostics, and inline key cleaning in flow.

- [ ] **Step 5: Push branch, open PR, run `cargo xtask gate <pr>` and branch review**

Ensure every review closes cleanly and `local-gate` is green on the pull request head.
