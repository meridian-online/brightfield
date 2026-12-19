# Interactive Spine, Step + Output Split, and Live Query Inspection Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make every Protocol spine item reactive across `Thin`, `List`, and `Graph` widths, open a live-editable Step + Output split (`CanvasHolds::Step`) backed by warm whole-table DuckDB previews and `arc sql rewrite`, add cursor-to-AST inspection with scoped SQL completions, and mark picked steps on the Protocol graph with an unfolded `Step` Inspector.

**Architecture:** Extend `brightfield-protocol` (`SeamKind::Measure`, `EdgeRoute.vias`, `StepFacts`), `brightfield-engine` (`WarmPreview::open_from_protocol_db` + `sql_ast` over DuckDB 2.0 `json_serialize_sql`), `brightfield-render` (`AssetInk` part/edge highlight states in two passes), and `brightfield-keys` (`pick-step` bound to `s` in `BindingContext::Protocol`). In `brightfield-shell`, replace `ProtocolModel.selected` with exclusive `Pick { Asset | Step }`, remove the redundant `grid` sub-row, add `CanvasHolds::Step { step }` and `Place::Step(step)` with an early `reconcile_canvas_holds` guard, and build `step_editor.rs` + `window/step_pane.rs` with full `⌘S` / `Run ⌘↩` / `⌘W` / `Leaving` / trust-gate / lock-handoff lifecycles.

**Tech Stack:** Rust workspace (`brightfield-protocol`, `brightfield-engine`, `brightfield-render`, `brightfield-keys`, `brightfield-shell`), DuckDB 2.0 (`duckdb = "=1.20001.0"`), `arc` (`arcform` rev `2116c288d29a8848e902fbc79f43afb3f3d3e274`), `egui` + `meridian_design` / `meridian_egui`, `vello` / `kurbo`, `cargo-nextest`.

**Spec:** `docs/superpowers/specs/2026-12-19-step-pick-instant-sql-design.md`

## Global Constraints

- **Public repository hygiene:** No private planning identifiers, internal project IDs, or external product comparisons in code, comments, commit messages, PR text, or docs.
- **Terminology:** Use "SQL completions" and "live query inspection" in UI copy and comments; never use "Intellisense".
- **Chrome and tokens (`docs/chrome.md`):** Respect the seven declared chrome regions; keep the open header to two rows (one collapsed); never draw a keycap or hint for an unbound/unfed key; resolve all colours from `meridian_design::semantic(dark)` (never laundered through hex strings).
- **Editor architecture (`crates/brightfield-shell/src/editor.rs`):** Build `step_editor.rs` on `egui::TextEdit::multiline` + custom `LayoutJob` layouter with no new code-editor crate dependency, using `Access::ReadOnly` styling (full-contrast selectable text, never `ui.disable()`) for read-only and untrusted steps.
- **Key registry discipline (`crates/brightfield-keys`):** Declare `pick-step` (`s`) once in `BindingContext::Protocol` so it never collides with Grid's `s` (`split-column`).
- **Preview safety boundaries (`crates/brightfield-engine/src/preview.rs`):** Enforce 256 MiB file limit (`PREVIEW_FILE_LIMIT_BYTES`), 2 GB memory limit with spilling disabled, 30 s query deadline (`PREVIEW_DEADLINE`), `enable_external_access = false` + `lock_configuration = true` before user SQL runs, and DuckDB file-lock handoff before `arc run`.
- **Source layout and doc comments (`docs/source-layout.md`, `CLAUDE.md`):** Keep every source file under 5,000 lines (and `window/*.rs` under 3,500 lines), use parameter structs instead of `#[allow(clippy::too_many_arguments)]`, never insert items between a `///` doc block and its target item, and register every new `brightfield-shell` test file in `tests/shell.rs` or `tests/gpu.rs` (`docs/shell-tests.md`).
- **One cargo build at a time:** Run `cargo xtask ci --step fmt`, `--step clippy`, and touched tests before committing, and `--step comment-citations` after committing.

## Review Focus

1. **Multi-statement self-referential prefix drift:** Typing inside statement `k` of a multi-statement script whose earlier statement mutates a table in place must run inside `BEGIN ... ROLLBACK` over a cached prefix so repeated previews never drift per keystroke (pinned in Task 2).
2. **Untrusted hand-written Protocol isolation:** Clicking a SQL step in a restricted/untrusted Protocol must render `Access::ReadOnly` SQL, open no `WarmPreview`, attach no DuckDB, pre-load no local files, and disable `⌘S` until trusted (pinned in Task 7).
3. **Document-swap buffer isolation vs in-place reload preservation:** Opening two Protocols that both define a step named `load` sequentially must clear all `StepSqlBuffer`s, `Pick::Step`, `WarmPreview` connections, and prefix caches (`documents_changed`), while in-place node moves and reloads within the same Protocol (`documents_changed_reloading` / `documents_changed_within`) must keep dirty buffers untouched and refresh only clean buffers (pinned in Task 7).
4. **Two-writer conflict flow on `⌘S` and `Run ⌘↩`:** Editing a SQL file externally while the editor buffer is dirty must arm conflict on first `⌘S` without touching disk, abort `Run ⌘↩` while armed, overwrite on a second consecutive `⌘S`, reset armed state on further typing, and restore disk contents on **Reload from disk** (pinned in Task 7).
5. **Unrun manifest-only Protocol holding `CanvasHolds::Step`:** Clicking a step row on an unrun Protocol with no chart document must survive subsequent frames in `reconcile_canvas_holds`, render `StepFacts` in the Inspector (never `"Nothing selected"`), and keep `d d` / `remove-step` and `⌥⌘G` aligned with the picked step (pinned in Tasks 5 and 6).

---

### Task 1: Bump `arcform` pin, add `SeamKind::Measure`, `EdgeRoute.vias`, `StepFacts`, and `operation::rewrite_sql`

**Files:**
- Modify: `Cargo.toml` (`arc` git `rev` pin) and `Cargo.lock`
- Modify: `crates/brightfield-protocol/src/graph.rs` (`SeamKind::Measure`, manifest & reading graph builders)
- Modify: `crates/brightfield-protocol/src/contract_graph.rs` (`SeamKind::Measure` mapping)
- Modify: `crates/brightfield-protocol/src/layout.rs` (`EdgeRoute.vias`)
- Modify: `crates/brightfield-protocol/src/panel.rs` (`StepFacts`, `step_facts_for`)
- Modify: `crates/brightfield-shell/src/operation.rs` (`rewrite_sql`)
- Test: `crates/brightfield-protocol/src/panel.rs` (`mod tests`), `crates/brightfield-protocol/src/layout.rs` (`mod tests`), `crates/brightfield-shell/tests/sql_through_arc.rs` (`shell` suite)

**Interfaces:**
- Consumes: `arc` (`arcform` rev `2116c288d29a8848e902fbc79f43afb3f3d3e274`), existing `crate::run::arc_with_args` (imported in `operation.rs`) and `operation::refusal`.
- Produces:
  - `brightfield_protocol::graph::SeamKind::Measure { model: String }`
  - `brightfield_protocol::layout::EdgeRoute { from, to, via: Option<StepId>, vias: Vec<StepId>, shield, points }`
  - `brightfield_protocol::panel::{StepFacts, step_facts_for(graph: &AssetGraph, statuses: &BTreeMap<StepId, SeamStatus>, steps: &BTreeMap<StepId, StepView>, stale: bool, step: &StepId) -> Option<StepFacts>}` where `StepFacts` carries `step: StepId`, `kind: &'static str` (`"sql" | "op" | "check" | "measure" | "command" | "opaque"`), `reason: Option<String>`, `transform: Option<String>` (`name@version` for `Op`, model path for `Sql`/`Check`/`Measure`, never bare `"SQL model"`), `status: SeamStatus`, `step_state: Option<StepState>`, `skip_reason: Option<SkipReason>`, `stale: bool`, `reads: Vec<(AssetId, String)>`, `writes: Vec<(AssetId, String)>`, and no `address` field.
  - `brightfield_shell::operation::rewrite_sql(runner: &Runner, dir: &Path, step: &str, sql: &str) -> Result<String, String>`

- [ ] **Step 1: Bump `arc` rev in `Cargo.toml` and update `Cargo.lock`**

Set `arc` in `[workspace.dependencies]` in `Cargo.toml` to `rev = "2116c288d29a8848e902fbc79f43afb3f3d3e274"` (verify `sqlparser = "0.64"` and `duckdb = "=1.20001.0"` stay identical; follow `README.md` §"The arcform dependency" if any transitive dep floats above the CI toolchain pin).

Run: `cargo update -p arcform && cargo test -p brightfield-protocol --test roundtrip`
Expected: PASS (no validator regressions across the hand-authored corpus).

- [ ] **Step 2: Write failing tests for `SeamKind::Measure`, `EdgeRoute.vias`, `StepFacts`, and `operation::rewrite_sql`**

Add unit tests:
- In `crates/brightfield-protocol/src/layout.rs` (`mod tests`): `parallel_edges_between_two_assets_collect_all_vias_in_lane` building a graph with two distinct steps connecting `(a -> b)` and asserting the single routed `EdgeRoute` has `vias == vec!["step_a", "step_b"]` and `via == Some("step_a")`.
- In `crates/brightfield-protocol/src/panel.rs` (`mod tests`): `step_facts_covers_offline_measure_sql_op_reads_writes_and_transform` asserting `SeamKind::Measure` offline and post-run both report `kind == "measure"` and `transform == Some("measures/m.sql")`, `SeamKind::Sql` reports its model path (never `"SQL model"`), `SeamKind::Op` reports `name@version`, `reads` and `writes` collect all linked `(AssetId, label)` pairs in deterministic order, and `step_facts_for` works offline with empty `statuses`/`steps`.
- In `crates/brightfield-shell/tests/sql_through_arc.rs` (`shell` suite, using `Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))` so it invokes the real `arc` binary, not a stub): `rewrite_sql_updates_sql_check_and_measure_steps_in_place` creating a temp Protocol with one `sql:`, one `check:`, and one `measure:` step and asserting `rewrite_sql` rewrites each file in place on disk and returns `Err` cleanly on an unknown step name without modifying disk.

- [ ] **Step 3: Run the new tests to verify they fail**

Run: `cargo test -p brightfield-protocol -- parallel_edges_between_two_assets_collect_all_vias_in_lane step_facts_covers_offline`
Expected: FAIL (missing `SeamKind::Measure`, `EdgeRoute.vias`, `StepFacts`).

- [ ] **Step 4: Implement `SeamKind::Measure`, `EdgeRoute.vias`, `StepFacts`, and `operation::rewrite_sql`**

- Add `SeamKind::Measure { model: String }` in `crates/brightfield-protocol/src/graph.rs`; emit it in `build_graph`, `build_graph_from_reading`, and `crates/brightfield-protocol/src/contract_graph.rs`; update all exhaustive `match` arms on `SeamKind` across the workspace (including `panel.rs`, `protocol/spine.rs`, `protocol/queries.rs`).
- Add `pub vias: Vec<StepId>` on `EdgeRoute` in `crates/brightfield-protocol/src/layout.rs`, collecting every distinct non-empty `edge.via` folded into a `(from, to)` lane in deterministic order while preserving `via: Option<StepId>` as `vias.first().cloned()`.
- Implement `StepFacts` and `step_facts_for` in `crates/brightfield-protocol/src/panel.rs`, reading `graph.seams`, `graph.edges`, `graph.nodes`, `statuses`, `steps`, and `stale: bool` (keeping `brightfield-protocol` decoupled from shell `EditOverlay`).
- Implement `rewrite_sql(runner: &Runner, dir: &Path, step: &str, sql: &str) -> Result<String, String>` in `crates/brightfield-shell/src/operation.rs` invoking `arc_with_args(runner, dir, &["sql", "rewrite", "--step", step, "--", sql])` (omitting `--dir`, matching `record_sql`).

- [ ] **Step 5: Run tests, fmt, clippy, and commit**

Run:
```bash
cargo xtask ci --step fmt
cargo xtask ci --step clippy
cargo test -p brightfield-protocol
cargo nextest list -p brightfield-shell --test shell sql_through_arc::
cargo nextest run -p brightfield-shell --test shell sql_through_arc::
```
Expected: `sql_through_arc::rewrite_sql_updates_sql_check_and_measure_steps_in_place` is listed and PASS across all tests and checks.

```bash
git add Cargo.toml Cargo.lock crates/brightfield-protocol/ crates/brightfield-shell/
git commit -m "Bump arcform pin and add Measure seam, lane vias, StepFacts, and rewrite_sql"
cargo xtask ci --step comment-citations
```

---

### Task 2: Multi-step `WarmPreview::open_from_protocol_db`, prefix replay cache, in-place honesty, and schema introspection (`brightfield-engine`)

**Files:**
- Create: `crates/brightfield-engine/src/step_preview.rs` (`ProtocolDbGate`, `ProtocolRunGuard`, `ProtocolPreviewOpen`, `PrefixStatement`, `StepPreviewResult`, `WarmSchema`, `WarmPreview::open_from_protocol_db`, `WarmPreview::preview_step_script`, `WarmPreview::introspect_schema`, `WarmPreview::attached_databases`, prefix cache and catalog teardown)
- Modify: `crates/brightfield-engine/src/preview.rs` (`PreviewRefusal::InPlaceMutation`, `PreviewRefusal::RunInProgress`, minimal `pub(crate)` accessors/fields on `WarmPreview` so `preview.rs` stays well under the 5,000-line ceiling)
- Modify: `crates/brightfield-engine/src/lib.rs` (`mod step_preview;` and re-export new public preview types)
- Modify: `docs/source-layout.md` (record `crates/brightfield-engine/src/step_preview.rs`)
- Test: `crates/brightfield-engine/tests/warm_preview.rs`

**Interfaces:**
- Consumes: Existing `WarmPreview`, `PreviewStop`, `PreviewOp`, `FileReader`, `PreviewExtensions`, `profile_of_table`, `ColumnProfile`, `PREVIEW_FILE_LIMIT_BYTES`, `PREVIEW_DEADLINE`, `PREVIEW_MEMORY_LIMIT`.
- Produces:
  - `pub struct ProtocolDbGate` (process-wide per-DB registry via `ProtocolDbGate::for_db(db_path: &Path) -> Arc<ProtocolDbGate>` keyed by canonicalising the nearest existing ancestor directory and re-attaching remaining components - matching `own_files::lock_key` so symlinked paths resolve identically before and after `db_path` exists on disk - plus `new()` for isolated tests; holds `run_active: AtomicUsize` ref-count, `active_stop: Mutex<Option<PreviewStop>>`, and `attach_mu: Mutex<()>` with `is_run_active() -> bool`, `register_stop(&self, stop: &PreviewStop)`, `lock_attach(&self) -> std::sync::MutexGuard<'_, ()>`, `begin_run(&self)` which increments `run_active`, stops any registered `PreviewStop`, and acquires+drops `attach_mu`, `end_run(&self)` which decrements `run_active`, and `begin_run_guard(self: &Arc<Self>) -> ProtocolRunGuard` whose `Drop` calls `end_run()` so cancelled or failed runs can never leak `run_active`)
  - `pub struct ProtocolRunGuard` (RAII token returned by `ProtocolDbGate::begin_run_guard`)
  - `pub struct ProtocolPreviewOpen<'a> { pub db_path: Option<&'a Path>, pub tables: &'a [String], pub later_in_place_tables: &'a BTreeSet<String>, pub protocol_dir: Option<&'a Path>, pub granted_paths: &'a [PathBuf], pub params: &'a BTreeMap<String, String>, pub step_sql: &'a str, pub upstream: &'a [(String, PreviewOp)], pub file_limit: u64, pub stop: &'a PreviewStop, pub extensions: PreviewExtensions<'a>, pub db_gate: &'a ProtocolDbGate, pub snapshot_revision: u64 }`
  - `pub struct PrefixStatement { pub sql: String, pub target_table: Option<String>, pub read_tables: BTreeSet<String> }`
  - `pub struct StepPreviewResult { pub page: WarmPage, pub total_rows: u64, pub profiles: Vec<ColumnProfile> }`
  - `pub struct WarmSchema { pub tables: Vec<(String, Vec<(String, String)>)>, pub functions: Vec<String> }`
  - `PreviewRefusal::InPlaceMutation { table: String }` (human message: `"This step modifies `<table>` in place; Run to preview."`)
  - `PreviewRefusal::RunInProgress` (human message: `"Run in progress."`)
  - `WarmPreview::open_from_protocol_db(open: ProtocolPreviewOpen<'_>) -> Result<Self, PreviewRefusal>`
  - `WarmPreview::preview_step_script(&mut self, prefix_statements: &[PrefixStatement], query_sql: &str, query_read_tables: &BTreeSet<String>, script_in_place_tables: &BTreeSet<String>, limit: usize, stop: &PreviewStop) -> Result<StepPreviewResult, PreviewRefusal>`
  - `WarmPreview::introspect_schema(&self) -> WarmSchema`
  - `WarmPreview::snapshot_revision(&self) -> u64`, `WarmPreview::loaded_tables(&self) -> &BTreeSet<String>`, and `WarmPreview::attached_databases(&self) -> Vec<String>` (for verifying detach via `duckdb_databases()`)

- [ ] **Step 1: Write failing integration tests in `crates/brightfield-engine/tests/warm_preview.rs`**

Add tests exercising:
1. `protocol_db_warm_preview_copies_tables_detaches_and_locks_external_access`: creates a DuckDB file with an upstream table, calls `open_from_protocol_db`, asserts `attached_databases()` (from `SELECT database_name FROM duckdb_databases()`) does NOT list `"__bf_src"` (directly proving `DETACH` ran), previews a `SELECT` returning exact whole-table aggregates plus `total_rows` and `ColumnProfile`s, and asserts a query attempting `read_csv` on an ungranted file fails under `lock_configuration = true`.
2. `protocol_db_warm_preview_preloads_local_files_and_substitutes_arc_params`: creates a Protocol folder containing a local CSV and a step SQL calling `read_csv('data/in.csv')` and `getenv('ARC_PARAM_LIMIT')`, asserts `open_from_protocol_db` + `preview_step_script` returns the exact rows using `params["LIMIT"]` while keeping external access locked for any new ungranted path.
3. `multi_statement_self_referential_script_does_not_drift_across_repeated_previews`: builds a 3-statement script where statement 1 non-self-referentially creates `a` with 3 rows, statement 2 runs `CREATE OR REPLACE TABLE a AS SELECT x + 1 AS x FROM a`, and statement 3 runs `SELECT sum(x) AS total FROM a`; previews statement 3 twice, then edits statement 3 to `SELECT sum(x) + 10 AS total FROM a`, and asserts the first two runs return identical values and the third is exactly `+ 10` (proving cached prefix replay + `BEGIN ... ROLLBACK` snapshot isolation).
4. `single_self_referential_step_on_protocol_db_returns_in_place_refusal`: creates a `db_path` holding table `orders` and calls `preview_step_script` with `script_in_place_tables` containing `"orders"` (with no non-self-referential earlier statement creating `orders`), asserting `Err(PreviewRefusal::InPlaceMutation { table })` with `table == "orders"`.
5. `self_referential_prefix_read_then_replace_or_later_step_mutation_returns_in_place_refusal`: tests three cases against `db_path` holding `orders`: (a) statement 1 in `prefix_statements` is `CREATE OR REPLACE TABLE orders AS SELECT ... FROM orders` and cursor is in statement 2 (`SELECT * FROM orders`); (b) statement 1 reads `orders` (`CREATE TABLE tmp AS SELECT * FROM orders WHERE ok`) and statement 2 replaces `orders` (`CREATE OR REPLACE TABLE orders AS SELECT * FROM tmp`), previewing statement 1 with `script_in_place_tables` containing `"orders"`; and (c) `later_in_place_tables` contains `"orders"` and the active query reads `orders`. Asserts all three return `Err(PreviewRefusal::InPlaceMutation { table })` with `table == "orders"`.
6. `warm_preview_introspect_schema_returns_tables_columns_and_functions`: asserts `introspect_schema()` returns warm table columns with DuckDB types, built-in DuckDB functions and macros (`coalesce`, `count`, `sum`), and prefix-defined macros (refreshing when the prefix changes so newly defined macros appear and torn-down macros disappear).
7. `protocol_db_warm_preview_skips_attach_when_run_active_and_handles_external_lock`: tests three cases: (a) builds `ProtocolPreviewOpen` referencing a shared `Arc<ProtocolDbGate>`, calls `let _guard = db_gate.begin_run_guard()` *after* constructing the request (and on an unlocked `db_path`), then invokes `open_from_protocol_db` and asserts it returns `Err(PreviewRefusal::RunInProgress)` immediately without attempting `ATTACH`, and that dropping `_guard` restores `is_run_active() == false`; (b) verifies `ProtocolDbGate::for_db` returns the same `Arc` via `Arc::ptr_eq` for a non-existent `db_path` accessed through a symlink vs its canonicalised ancestor after creation; and (c) with `is_run_active() == false` and a separate child process (via `std::env::current_exe()` running a `#[ignore]` lock-holder helper test that opens `db_path` read-write, writes a row inside an open transaction, prints `"LOCKED"` on stdout, and waits for stdin EOF so POSIX `fcntl` record locks genuinely contend across processes), asserts `open_from_protocol_db` returns a clean refusal without hanging.
8. `prefix_cache_rebuild_drops_non_replace_views_types_macros_and_variables`: runs a 3-statement script where statement 1 defines a non-`OR REPLACE` `CREATE VIEW v AS SELECT 1 AS x` and `CREATE TYPE mood AS ENUM ('ok', 'bad')`, statement 2 defines `CREATE MACRO bump(n) AS n + 1` and `SET VARIABLE k = 5`, and statement 3 runs `SELECT bump(x) + getvariable('k') FROM v`; previews statement 3 (asserting `introspect_schema().functions` includes `"bump"`), then moves cursor back to statement 2 (shorter prefix, asserting `"bump"` is no longer listed), then back to statement 3, asserting every preview succeeds with no "already exists" error and statement 2 cannot see objects created only in statement 2.
9. `prefix_cache_rebuild_rolls_back_cleanly_on_mid_rebuild_error_or_stop`: runs a prefix where statement 1 defines a non-`OR REPLACE` `CREATE VIEW v AS SELECT 1 AS x`, `SET VARIABLE k = 5`, and replaces a base table `a`; then triggers a rebuild with a broken/stopped statement 2 (after teardown has reset variables); then reverts and previews the original prefix again, asserting zero `"already exists"` errors, `getvariable('k') == 5`, and identical pristine rows from `a`.

- [ ] **Step 2: Run the new tests to verify they fail**

Run: `cargo test -p brightfield-engine --test warm_preview`
Expected: FAIL across all nine new tests (missing `ProtocolPreviewOpen`, `ProtocolDbGate`, and `open_from_protocol_db`).

- [ ] **Step 3: Implement `open_from_protocol_db`, prefix replay cache, snapshot isolation, in-place guard, and `introspect_schema` in `crates/brightfield-engine/src/step_preview.rs`**

Implementation approach:
- Add `PreviewRefusal::InPlaceMutation { table: String }` and `PreviewRefusal::RunInProgress` with clear `Display` messages in `crates/brightfield-engine/src/preview.rs`, and keep all new Protocol-DB preview logic in `crates/brightfield-engine/src/step_preview.rs` (recording it in `docs/source-layout.md`).
- In `open_from_protocol_db`:
  1. Check `open.db_gate.is_run_active()` (returning `Err(PreviewRefusal::RunInProgress)` if `open.db_path.is_some()`) and `stop.is_stopped()` early, register `open.db_gate.register_stop(open.stop)`, then verify/load any requested `extensions` before locking.
  2. When `db_path` exists: acquire `let _guard = open.db_gate.lock_attach();` and re-check `open.db_gate.is_run_active()` (`Err(PreviewRefusal::RunInProgress)`) and `stop.is_stopped()` (`Err(PreviewRefusal::Superseded)`) *inside* the mutex so no attach can race with `ProtocolDbGate::begin_run_guard`. Then run `ATTACH '<escaped>' AS __bf_src (READ_ONLY)`, copy each requested table in `tables` (`CREATE TABLE "<t>" AS SELECT * FROM __bf_src."<t>"`) inside a `Watchdog` enforcing `PREVIEW_DEADLINE` and `PREVIEW_MEMORY_LIMIT` (2 GB, spilling off), skipping tables absent in `__bf_src`, and unconditionally `DETACH __bf_src` before dropping `_guard` (even on error/stop).
  3. Inspect `step_sql` for literal local file-reader calls (`read_csv`, `read_parquet`, `read_json_auto`, including globs and options) whose resolved path sits inside `protocol_dir` or `granted_paths`, enforce cumulative `file_limit` (256 MiB), pre-load each into an internal in-memory table (`__bf_file_<n>`), and record its rewrite mapping on `WarmPreview` (`preloaded_files: Vec<(String, String)>` + `params: BTreeMap<String, String>`).
  4. Apply `SET enable_external_access = false; SET lock_configuration = true;` and then run any `upstream` ops (matching `open_stoppable`).
  5. Record `snapshot_revision`, `later_in_place_tables`, pristine base table list (`base_tables: BTreeSet<String>`), baseline catalog snapshot (existing tables, views, macros, types, and variables), and an empty `prefix_cache: Option<PrefixCache>` storing `(snapshot_revision, prefix_sqls, created_objects: Vec<PrefixObject>)` where `PrefixObject` covers `ShadowedTable(String)`, `Table(String)`, `View(String)`, `Macro(String)`, `TableMacro(String)`, `Type(String)`, and `Variable(String)`.
- In `preview_step_script`:
  1. Apply pre-loaded file-reader and `getenv('ARC_PARAM_*')` substitutions to each prefix statement's SQL and `query_sql`.
  2. Enforce in-place mutation honesty using the union `refusal_tables = self.later_in_place_tables ∪ script_in_place_tables` (where `script_in_place_tables` is computed over ALL statements `0..N` of the step script in `sql_ast`, catching both self-referential statements and read-in-stmt-1-then-replace-in-stmt-2 patterns) while walking `prefix_statements` in order with `freshly_created: BTreeSet<String>` (lowercased):
     - For each prefix statement: if any table in `read_tables` is in `refusal_tables` and NOT in `freshly_created`, return `Err(PreviewRefusal::InPlaceMutation { table })`. If `target_table` is `Some(t)` where `read_tables` contains `t` and `!freshly_created.contains(&t)`, return `Err(PreviewRefusal::InPlaceMutation { table: t })`. Otherwise, if `target_table` is `Some(t)`, insert `t` into `freshly_created`.
     - For the active query: if any table in `query_read_tables` is in `refusal_tables` and NOT in `freshly_created`, return `Err(PreviewRefusal::InPlaceMutation { table })`.
  3. Validate every statement in `prefix_statements` is an allowed DDL/session statement (`CREATE [OR REPLACE] [TEMP|TEMPORARY] {TABLE|VIEW|MACRO}`, `CREATE TYPE`, `SET VARIABLE`), refusing `COPY`, `ATTACH`, `EXPORT`, or other side-effecting statements cleanly.
  4. If `prefix_cache` is missing, marked `stale`, or does not match `(self.snapshot_revision, prefix_sqls)`: execute the teardown + shadowing + prefix replay inside `BEGIN TRANSACTION` ... `COMMIT` (handling non-transactional `SET VARIABLE` explicitly since DuckDB user variables live in client-context state outside transaction rollback):
     - Tear down every object in `prefix_cache.created_objects` in reverse order (`ShadowedTable(t)` restores via `CREATE OR REPLACE TABLE "<t>" AS SELECT * FROM "__bf_base_<t>"; DROP TABLE "__bf_base_<t>";`, and created objects run `DROP VIEW IF EXISTS`, `DROP TABLE IF EXISTS`, `DROP MACRO IF EXISTS`, `DROP MACRO TABLE IF EXISTS`, `DROP TYPE IF EXISTS`, `RESET VARIABLE`), and `RESET VARIABLE` for any current variable in `duckdb_variables()` that was not in the baseline variable snapshot.
     - Snapshot DuckDB catalogs (`duckdb_tables()`, `duckdb_views()`, `duckdb_functions()` where `function_type IN ('macro', 'table_macro')`, `duckdb_types()`, `duckdb_variables()`).
     - Before executing each prefix statement whose `target_table` is `Some(t)` already present in `self.base_tables` and not yet shadowed, save a pristine copy (`CREATE TABLE "__bf_base_<t>" AS SELECT * FROM "<t>"`) and push `PrefixObject::ShadowedTable(t)` onto `new_created_objects`.
     - Execute `prefix_sqls` inside `Watchdog`, diff catalogs before vs after (excluding `__bf_base_*` and already-shadowed base tables) to append newly created tables/views/macros/types/variables to `new_created_objects`, then `COMMIT`, update `prefix_cache` with `stale = false`, and invalidate cached `functions` so script-defined macros refresh on the next `introspect_schema()`.
     - On ANY error or `PreviewStop` interruption before `COMMIT`, drop the `Watchdog`, unconditionally run `ROLLBACK` (restoring catalog objects cleanly), and mark `prefix_cache.stale = true` (keeping `created_objects` intact) so even if the user reverts back to the previous prefix, the next preview forces a fresh teardown and variable replay rather than reading a variable reset by the aborted rebuild.
  5. Inside `BEGIN TRANSACTION`: materialize `CREATE TEMP TABLE __bf_preview_result AS <query_sql>`, read up to `limit` rows into a `WarmPage`, call the existing `profile_of_table(&self.conn, "__bf_preview_result", &refused_in)` inside the same transaction to compute exact `total_rows` and `Vec<ColumnProfile>`, then unconditionally `ROLLBACK` (dropping `__bf_preview_result` and rolling back any mutations) before returning `StepPreviewResult { page, total_rows, profiles }`.
- In `introspect_schema`: query `DESCRIBE "<t>"` for every non-internal warm table (excluding `__bf_*`) and cache `SELECT DISTINCT function_name FROM duckdb_functions() WHERE function_type IN ('scalar', 'aggregate', 'table', 'macro', 'table_macro') ORDER BY function_name`, refreshing the cached list whenever `prefix_cache` rebuilds.
- Re-export `PrefixStatement`, `ProtocolDbGate`, `ProtocolPreviewOpen`, `ProtocolRunGuard`, `StepPreviewResult`, and `WarmSchema` in `crates/brightfield-engine/src/lib.rs`.

- [ ] **Step 4: Run tests, fmt, clippy, and commit**

Run: `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo test -p brightfield-engine --test warm_preview`
Expected: PASS on all new and existing `warm_preview` tests.

```bash
git add crates/brightfield-engine/src/step_preview.rs crates/brightfield-engine/src/preview.rs crates/brightfield-engine/src/lib.rs crates/brightfield-engine/tests/warm_preview.rs docs/source-layout.md
git commit -m "Add WarmPreview::open_from_protocol_db, prefix replay cache, and schema introspection"
cargo xtask ci --step comment-citations
```

---

### Task 3: DuckDB 2.0 SQL lexer, `json_serialize_sql` span aligner, CTE rewriter, and scoped completions (`brightfield-engine::sql_ast`)

**Files:**
- Create: `crates/brightfield-engine/src/sql_ast.rs`
- Modify: `crates/brightfield-engine/src/lib.rs` (`pub mod sql_ast;` and key re-exports)
- Test: `crates/brightfield-engine/src/sql_ast.rs` (`mod tests`)

**Interfaces:**
- Consumes: `duckdb::Connection`, `crate::sql_gate::{serialized_sql, probe_statement_count}`, `crate::step_preview::{PrefixStatement, WarmSchema}`.
- Produces:
  - `pub enum SqlTokenKind { Identifier, QuotedIdentifier, Keyword, Number, String, DollarString, LineComment, BlockComment, Punct, Operator }`
  - `pub struct SqlToken { pub kind: SqlTokenKind, pub span: Range<usize> }`
  - `pub fn lex_sql(sql: &str) -> Vec<SqlToken>`
  - `pub fn split_statements(sql: &str) -> Vec<Range<usize>>`
  - `pub struct CteSpan { pub name: String, pub span: Range<usize>, pub body_span: Range<usize> }`
  - `pub enum CompletionScope { TableRef, QualifiedColumn { qualifier: String }, Expression { tables_in_scope: Vec<String>, ctes_in_scope: Vec<String> } }`
  - `pub struct CursorAnalysis { pub active_statement_index: usize, pub prefix_statements: Vec<PrefixStatement>, pub active_select_span: Option<Range<usize>>, pub active_expr_span: Option<Range<usize>>, pub active_cte: Option<String>, pub ctes: Vec<CteSpan>, pub preview_sql: String, pub target_table: Option<String>, pub query_read_tables: BTreeSet<String>, pub script_in_place_tables: BTreeSet<String>, pub completion_scope: CompletionScope, pub prefix_span: Range<usize> }`
  - `pub fn analyse_cursor(conn: &Connection, sql: &str, cursor_byte: usize) -> CursorAnalysis`
  - `pub enum CompletionKind { Table, Cte, Column, Function, Keyword }`
  - `pub struct SqlCompletionItem { pub label: String, pub kind: CompletionKind, pub detail: Option<String> }`
  - `pub fn complete_sql(scope: &CompletionScope, prefix: &str, schema: &WarmSchema) -> Vec<SqlCompletionItem>`

- [ ] **Step 1: Write failing unit tests in `crates/brightfield-engine/src/sql_ast.rs`**

Add unit tests covering:
1. `lex_sql_handles_duckdb_tokens_comments_and_dollar_strings`: asserts exact byte spans for single-quoted escaped strings, double-quoted identifiers, `$$...$$` / `$tag$...$tag$` dollar strings, `--` line comments, nested `/* /* */ */` block comments, numbers, and multi-char operators (`::`, `->`, `->>`, `!=`, `<>`).
2. `analyse_cursor_maps_chained_ctes_and_rewrites_preview_sql`: parses a `WITH a AS (...), b AS (SELECT ... FROM a) SELECT * FROM b` query; asserts cursor inside `a` sets `active_cte == Some("a")` and `preview_sql` wraps `WITH a AS (...) SELECT * FROM a`; cursor inside `b` sets `active_cte == Some("b")` and includes both `a` and `b`; cursor in final `SELECT` sets `active_cte == None` and returns the full query.
3. `analyse_cursor_handles_duckdb_2_idioms_and_create_table_wrapper`: verifies `CREATE OR REPLACE TABLE out AS FROM orders SELECT * EXCLUDE (raw), COLUMNS('amt_.*') GROUP BY ALL` maps `active_select_span` and `active_expr_span` back to exact byte offsets in the original buffer (accounting for the `CREATE OR REPLACE TABLE out AS` header), sets `target_table == Some("out")`, and populates `script_in_place_tables` both when `orders` is self-referentially replaced (`CREATE OR REPLACE TABLE orders AS ... FROM orders`) AND when statement 1 reads `orders` and statement 2 replaces `orders` (`CREATE TABLE tmp AS SELECT * FROM orders; CREATE OR REPLACE TABLE orders AS SELECT * FROM tmp;`).
4. `analyse_cursor_isolates_active_statement_in_multi_statement_script_and_agrees_with_duckdb`: splits a 3-statement script (plus fixtures with dollar strings and nested comments) at top-level `;`, asserts `split_statements(sql).len()` agrees with `crate::sql_gate::probe_statement_count(sql, "script")`, returns statements `0..k` as `prefix_statements` (with each statement's `target_table` and `read_tables` populated), and sets `active_statement_index == k` and `preview_sql` to statement `k`'s inner `SELECT`.
5. `analyse_cursor_recovers_completion_scope_on_incomplete_sql`: tests incomplete typing (`SELECT o. FROM orders o`, `SELECT * FROM ord`, `WITH c AS (SELECT 1 AS x) SELECT  FROM c`) where `serialized_sql` returns a syntax error, verifying token-level fallback still returns `QualifiedColumn { qualifier: "o" }`, `TableRef`, and `Expression { tables_in_scope: ["c"], ctes_in_scope: ["c"] }`.
6. `complete_sql_scopes_columns_tables_ctes_and_functions`: asserts `TableRef` ranks matching warm tables and CTEs (no columns), `QualifiedColumn` returns only columns of the resolved table/alias with their DuckDB types in `detail`, and `Expression` ranks in-scope columns above functions and keywords.

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test -p brightfield-engine sql_ast::tests`
Expected: FAIL (module not yet implemented).

- [ ] **Step 3: Implement `crates/brightfield-engine/src/sql_ast.rs` and export from `lib.rs`**

Implementation approach:
- Implement `lex_sql` as a single-pass UTF-8 byte scanner supporting DuckDB 2.0 nested block comments (`/* ... */`), line comments (`--`), dollar-quoted strings, doubled-quote escapes, and ASCII keyword classification.
- Implement `split_statements` tracking parenthesis depth over non-comment/non-string tokens, splitting on top-level `;`, and cross-checking statement count against `crate::sql_gate::probe_statement_count` in tests.
- Detect and strip leading `CREATE [OR REPLACE] [TEMP|TEMPORARY] {TABLE|VIEW} [IF NOT EXISTS] <target> AS` via tokens, recording `header_end` byte offset and `target_table`, populate `PrefixStatement { sql, target_table, read_tables }` for each statement `0..k`, and compute `script_in_place_tables` across ALL statements `0..N` of the script (walking `0..N` with `created_earlier` and `read_from_db`: any table read before being created by an earlier statement and later written by any statement `0..N` goes into `script_in_place_tables`).
- Parse the inner query via the existing `crate::sql_gate::serialized_sql(conn, inner_sql)` helper instead of duplicating `json_serialize_sql` plumbing (never executes the user query).
- Walk the returned JSON AST (`statements[0].node`, `cte_map.map`, `select_list`, `from_table`, `where_clause`, `group_expressions`, `modifiers`) using each node's `query_location` plus the lexer token stream to recover exact `(start, end)` byte ranges shifted by `header_end`:
  - `active_select_span`: tightest `SELECT_NODE` / CTE body containing `cursor_byte`.
  - `active_expr_span`: tightest expression / function / column / table-ref node inside `active_select_span` containing `cursor_byte`.
  - `ctes`: each CTE's name, header+body span, and inner body span (used for chips and CTE-under-cursor rewriting).
- When `json_serialize_sql` reports a syntax error (common mid-typing), fall back cleanly to token-level CTE/FROM/alias scanning so `completion_scope`, `ctes`, `prefix_span`, and `prefix_statements` still work smoothly without throwing away the user's completion popup.
- Implement `complete_sql` performing case-insensitive prefix-first then substring matching over `WarmSchema` tables, in-scope CTEs, in-scope columns (resolving `FROM tbl alias` / `JOIN tbl AS alias` qualifiers), DuckDB functions, and core SQL keywords.

- [ ] **Step 4: Run tests, fmt, clippy, and commit**

Run: `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo test -p brightfield-engine sql_ast::tests`
Expected: PASS on all `sql_ast` unit tests.

```bash
git add crates/brightfield-engine/src/sql_ast.rs crates/brightfield-engine/src/lib.rs
git commit -m "Add DuckDB 2.0 SQL lexer, AST span aligner, CTE rewriter, and scoped completions"
cargo xtask ci --step comment-citations
```

---

### Task 4: Protocol graph marking (`AssetInk`, two-pass picked edges) (`brightfield-render`)

**Files:**
- Modify: `crates/brightfield-render/src/asset_scene.rs` (`AssetInk::{part_border, part_plane, pick_edge}`, `GraphMarks<'a>`, `render_asset_graph_with_marks` taking `&GraphMarks<'_>` and two-pass edge paint)
- Modify: `crates/brightfield-render/src/lib.rs` (re-export `GraphMarks`)
- Modify: callers of `render_asset_graph_with_marks` across `crates/brightfield-render/` and `crates/brightfield-shell/` (building `GraphMarks` with `picked_step: None` until Task 5 wires `picked_step`)
- Test: `crates/brightfield-render/src/asset_scene.rs` (`mod tests`)

**Interfaces:**
- Consumes: `EdgeRoute.vias` from Task 1.
- Produces:
  - `AssetInk::part_border(self) -> Color` (`self.accent`, i.e. `borders.focus`)
  - `AssetInk::part_plane(self, base: Color) -> Color` (`base` mixed 10% toward `self.accent`)
  - `AssetInk::pick_edge(self) -> Color` (`self.accent`, i.e. `borders.focus`)
  - `pub struct GraphMarks<'a> { pub status: &'a BTreeMap<StepId, SeamStatus>, pub marks: &'a BTreeMap<StepId, StepMark>, pub showing: Option<(&'a AssetId, &'a str)>, pub picked_step: Option<&'a StepId> }`
  - `render_asset_graph_with_marks(scene: &mut Scene, layout: &Layout, graph: &AssetGraph, marks: &GraphMarks<'_>, dark: bool)` (5 parameters, keeping clippy `too_many_arguments` clean with no `#[allow]`)

- [ ] **Step 1: Write failing tests in `brightfield-render`**

- In `crates/brightfield-render/src/asset_scene.rs` (`mod tests`):
  - `asset_ink_part_and_pick_states_resolve_in_light_and_dark`: asserts `part_border == accent`, `pick_edge == accent`, and `part_plane(node_fill)` differs from `node_fill` in both light and dark modes (10% mix toward `accent`).
  - `picked_step_highlights_parallel_vias_in_second_pass_without_re_layout`: builds a graph with two steps sharing a lane and another unrelated step, renders with `picked_step = Some(&step)`, and asserts the picked lane's edges and part nodes render cleanly with distinct strokes/fills while layout coordinates remain unchanged and unrelated nodes stay at rest.

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test -p brightfield-render asset_ink_part_and_pick`
Expected: FAIL.

- [ ] **Step 3: Implement `AssetInk` states and two-pass edge paint**

- In `crates/brightfield-render/src/asset_scene.rs`:
  - Add `pub fn part_border(self) -> Color`, `pub fn part_plane(self, base: Color) -> Color`, and `pub fn pick_edge(self) -> Color` on `AssetInk`.
  - Introduce `pub struct GraphMarks<'a> { pub status: &'a BTreeMap<StepId, SeamStatus>, pub marks: &'a BTreeMap<StepId, StepMark>, pub showing: Option<(&'a AssetId, &'a str)>, pub picked_step: Option<&'a StepId> }` and update `render_asset_graph_with_marks(scene, layout, graph, marks: &GraphMarks<'_>, dark)` (re-export `GraphMarks` in `crates/brightfield-render/src/lib.rs`, and update `render_asset_graph_with_status` and existing call sites to pass `GraphMarks` with `picked_step: None` for now).
  - Compute the picked step's part set (`BTreeSet<&AssetId>`): every `from` and `to` of any lane with `route.vias.iter().any(|s| s == step)`, plus every node whose `node.step.as_deref() == Some(step.as_str())`, plus endpoints of graph edges with `edge.via.as_deref() == Some(step.as_str())` (covering step-only check/measure steps).
  - Pass 1: paint all non-picked lanes at rest. Pass 2: paint all picked lanes (`route.vias.iter().any(|s| s == step)`) with stroke width `2.0` in `palette.pick_edge()` and chevrons in `palette.pick_edge()`.
  - When painting nodes, if `in_part`: use `palette.part_plane(base_fill)` and border `palette.part_border()` at stroke width `1.5`. Leave non-part nodes unchanged at rest.

- [ ] **Step 4: Run tests, fmt, clippy, and commit**

Run: `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo test -p brightfield-render --lib`
Expected: PASS.

```bash
git add crates/brightfield-render/ crates/brightfield-shell/
git commit -m "Add picked-step AssetInk states and two-pass edge paint in brightfield-render"
cargo xtask ci --step comment-citations
```

---

### Task 5: Register `pick-step` key, exclusive `Pick { Asset | Step }`, zero-dead-click spine across all three widths, Graph part framing, and `s` / `S` / `d d` / drill navigation (`brightfield-keys`, `brightfield-shell`)

**Files:**
- Modify: `crates/brightfield-keys/src/registry.rs` (`pick-step` bound to `s` in `BindingContext::Protocol`, scores frequency `3`, mnemonic `5`, convention `3`, plus updating `longname_snapshot_is_stable` - landed in the same commit as its handler and `keys_answered` scene so every commit passes `keys_answered` and `brightfield-keys`)
- Modify: `crates/brightfield-keys/tests/data/keymap-research.md` (add `pick-step` score row so `provenance.rs::every_bound_longname_has_a_score_row` passes)
- Modify: `crates/brightfield-shell/src/protocol.rs` (`Pick`, `selected()`, `picked_step()`, `pick()`, `select_step()`, `has_selection()`, `StepsSheet` cursor sync, `draw_thin_spine`, `focused_thin_step`, `draw_rail_graph_over` + `picked_step` in `RailGraphKey`)
- Modify: `crates/brightfield-shell/src/protocol/queries.rs` (`selected_step()`, `removable_step()`, `inspected_operator_step()`)
- Modify: `crates/brightfield-shell/src/protocol/spine.rs` (remove redundant `SpineRole::View` `grid` sub-row, highlight every `SpineRow` matching `Pick::Step`)
- Modify: `crates/brightfield-shell/src/protocol/outline_pane.rs` (`default_senses_click` -> `Asset | Step`, `List` clicks for table/step/dashboard/report/file, `ModelDoc` `spine_override` step->table routing, `step_target_asset()`, `step_target_table()` widened to `pub(super)` as needed by `protocol.rs`)
- Modify: `crates/brightfield-shell/src/protocol/canvas_pane.rs` (`picked_step` in `CanvasKey` + `render_asset_graph_with_marks`, part bounding-box framing gated on `frame_gen`, `s step` in `graph_grammar_line`)
- Modify: `crates/brightfield-shell/src/protocol/nav.rs` (`pick-step` `s`, `protocol-drill-in`/`out` on `Pick::Step`, `h/j/k/l` return to `Pick::Asset`, `y` no-op on `Pick::Step`)
- Modify: `crates/brightfield-shell/src/window/boot.rs` (update `CanvasHolds::shows(View)` to match `SpineRole::Asset` row)
- Modify: `crates/brightfield-shell/src/window/apply.rs` & `crates/brightfield-shell/src/window/keys.rs` (route `pick-step` on Graph canvas and focused Spine, handle `List`/`Thin`/`Graph` immediate-Grid and step-pick asks)
- Modify: `crates/brightfield-shell/tests/support/{operations,scenes}.rs` (add `pick-step` scene arrangement for `keys_answered` on a Graph canvas with a selected node; update `show_grid_of`, `click_grid_under`, and `keep_a_second_table` to click the table's `Asset` row) and existing tests that clicked/asserted on the removed `grid` sub-row or previous step-row/asset-row click behaviour: `crates/brightfield-shell/tests/{navigator_spine,spine_widths,dashboard_baseline,snapshot,outline_list,report_view,step_rows_open_their_sql,square_look,remove_step,check_form,typed_sql_nodes,operator_step_save,one_step_protocol,run_control,protocol_run_start,generated_any_operation,open_hand_written,text_ink_frame,move_to_node,grid_any_table,column_header_band,typed_sql_end_to_end,generated_reopen,palette_words,node_preview_run,spine_pick,typed_sql_save,inspector_contract,operation_from_the_cursor,typed_sql_keep}.rs`

**Interfaces:**
- Consumes: `SeamKind::Measure`, `EdgeRoute.vias` (Task 1); `GraphMarks`, `render_asset_graph_with_marks(scene, layout, graph, &marks, dark)` (Task 4).
- Produces:
  - Registered command `pick-step` (`s`, `BindingContext::Protocol`, scores frequency `3`, mnemonic `5`, convention `3`) with matching `scenes::scene_for` arrangement for `keys_answered`.
  - `pub enum Pick { Asset(AssetId), Step(StepId) }` in `crates/brightfield-shell/src/protocol.rs`
  - `ProtocolModel::{pick, picked_step, select_step, step_part_nodes}`
  - Updated `ProtocolModel::{selected, selected_step, removable_step, has_selection, inspected_operator_step}` working uniformly for `Pick::Asset` and `Pick::Step`
  - `SpineRow` with no `grid` sub-row beneath tabular assets; `CanvasHolds::shows(View)` matching `SpineRole::Asset`.
  - Note: Keep `#807`'s right-click **Edit step** menu on saved operator step rows in `outline_pane.rs` intact alongside left-click step picking.

- [ ] **Step 1: Write failing tests for `pick-step` key registry, `Pick`, zero-dead-click spine, `d d` under `Pick::Step`, and `s` / drill / `StepsSheet` sync**

Add unit test in `crates/brightfield-keys/src/registry.rs` (`mod tests`):
- `pick_step_binds_s_in_protocol_without_colliding_with_grid_split_column`: asserts `pick-step` is registered on `s` in `BindingContext::Protocol`, Grid's `s` (`split-column`) stays intact, and registry invariants pass.

Add non-pixel end-to-end tests in `crates/brightfield-shell/tests/spine_widths.rs` (in the `shell` suite, so they run fast without a GPU device):
1. `clicking_a_table_row_in_list_opens_grid_and_marks_asset_row_on_canvas`: clicks a tabular `Asset` row in `List` width, asserts canvas holds `View { node, Grid }`, asserts no `SpineRole::View` (`grid`) sub-row exists, and asserts the `Asset` row draws `on_canvas.is_some()`.
2. `clicking_thin_step_dot_opens_output_grid_or_step_for_check`: clicks a tabular step dot in `Thin` width and asserts `Grid` opens immediately; clicks a step-only (`check:`/`measure:`) dot and asserts `Pick::Step` activates.
3. `clicking_step_row_in_list_picks_all_its_rows_and_dd_drafts_removal`: clicks a removable step row in `List` width, asserts `Pick::Step` marks every spine row belonging to that step, presses `d d` with the Spine focused, and asserts removal is drafted and palette availability for `remove-step` agrees.
4. `s_key_on_graph_picks_step_drills_part_and_syncs_steps_sheet`: opens Graph canvas, presses `s` on a node, asserts `Pick::Step` marks its producing step (or first reader on an external input), presses `Enter` to narrow `scope_graph` to the step's part, presses `Esc` to pop back, opens `S` (`StepsSheet`) and asserts cursor lands on `picked_step` and `j`/`k` keeps `picked_step` synced.

- [ ] **Step 2: Run the new tests to verify they fail**

First verify the filter lists all 4 new shell tests: `cargo nextest list -p brightfield-shell --test shell -E 'test(/^spine_widths::(clicking_a_table_row_in_list_opens_grid|clicking_thin_step_dot_opens_output_grid|clicking_step_row_in_list_picks|s_key_on_graph_picks_step)/)'`
Then run: `cargo test -p brightfield-keys pick_step_binds_s && cargo nextest run -p brightfield-shell --test shell -E 'test(/^spine_widths::(clicking_a_table_row_in_list_opens_grid|clicking_thin_step_dot_opens_output_grid|clicking_step_row_in_list_picks|s_key_on_graph_picks_step)/)'`
Expected: FAIL on assertions/compile.

- [ ] **Step 3: Implement `pick-step` registration, `Pick`, spine reactivity across all three widths, Graph part framing, and `s`/`S`/`d d`/drill handling**

- Register `pick-step` bound to `s` in `BindingContext::Protocol` in `crates/brightfield-keys/src/registry.rs` (frequency 3, mnemonic 5, convention 3, description `"Pick the selected asset's step"`), add `pick-step` to `longname_snapshot_is_stable`, add its score row (`s`, frequency 3, mnemonic 5, convention 3, motor note: left-hand home row, `Protocol`-only so it does not collide with Grid `split-column`) in `crates/brightfield-keys/tests/data/keymap-research.md`, and add its `scenes::scene_for` arrangement (a Graph canvas with a selected node) in `crates/brightfield-shell/tests/support/scenes.rs` so `keys_answered::every_protocol_key_is_answered` and `brightfield-keys`'s provenance tests pass.

- Replace `selected: Option<AssetId>` with `pick: Option<Pick>` on `ProtocolModel`; keep `selected(&self) -> Option<&AssetId>` returning `Some(id)` for `Pick::Asset(id)` only; add `picked_step(&self) -> Option<&StepId>`, `pick(&self) -> Option<&Pick>`, and `select_step(&mut self, step: StepId)` (clearing `on_column_row`).
- Update `selected_step()` to return `Some(step)` directly under `Pick::Step(step)`; add `knows_step(&self, step: &str) -> bool` (`graph_collapsed.seams.contains_key(step) || graph_full.seams.contains_key(step) || self.is_typed(step)`, leaving existing case-insensitive `has_step` untouched); update `has_selection(canvas_node)` to return `true` when `Pick::Step(step)` satisfies `self.knows_step(step)`; update `inspected_operator_step` to read `Pick::Step(step)` directly.
- Remove the `SpineRole::View` (`grid`) emission in `spine_units` (`protocol/spine.rs`), update `CanvasHolds::shows` (`window/boot.rs`) so `Self::View { node, .. }` matches `SpineRole::Asset && row.id.as_ref() == Some(node)`, and mark every `SpineRole::Step` row with `label == *step` as `selected = true` under `Pick::Step(step)`.
- Update `crates/brightfield-shell/src/protocol/outline_pane.rs`:
  - `default_senses_click`: `matches!(row.role, SpineRole::Asset | SpineRole::Step)`.
  - `List` clicks: tabular `Asset` -> `Pick::Asset` + open `Grid`; `Dashboard`/`Report` -> existing; File/Source/Family/Opaque -> `Pick::Asset` (frame if on Graph, keep current canvas otherwise); `Step` -> `deselect_panel_tile_cleanly` + `Pick::Step(step)` (opening `CanvasHolds::Step` is wired in Task 6).
  - `ModelDoc` (`spine_override`): route `Step` clicks to `step_target_table` (opening that table's Grid).
- Update `crates/brightfield-shell/src/protocol.rs`:
  - `Thin` clicks (`draw_thin_spine`): resolve `step_target_asset` -> open Grid (tabular) / Dashboard / Report, or `Pick::Step(step)` for step-only marks (opening `CanvasHolds::Step` is wired in Task 6); highlight `Pick::Step` in `focused_thin_step`.
  - `Graph` rail (`draw_rail_graph_over`): pass `picked_step` into `render_asset_graph_with_marks` and `RailGraphKey`; clicking tabular/Dashboard/Report nodes opens Grid/Dashboard/Report immediately.
- Update `canvas_pane.rs` and `nav.rs`:
  - Pass `picked_step` into `CanvasKey` and `render_asset_graph_with_marks`; compute part bounding box (`step_part_nodes`) and centre-scroll gated on `frame_gen`.
  - Wire `pick-step` (`s`) on Graph canvas (`feed_events`) and focused Spine (`feed_column_chord`); add `s step` to `graph_grammar_line`; handle `Pick::Step` in `protocol-drill-in` (`Enter` -> induced subgraph of step's read/written assets), `protocol-drill-out` (`Esc`/`Backspace`), `h/j/k/l` (nearest neighbour -> `Pick::Asset`), and `y` (no-op); sync `StepsSheet` (`S`) open cursor and `j`/`k` with `Pick::Step`.
- Update the existing shell and gpu tests (including `snapshot.rs::step_values_script`) and `tests/support/{scenes,operations}.rs` that clicked or asserted on the removed `grid` sub-row or previous step-row/asset-row click routing (`step_rows_open_their_sql`, `square_look`, `remove_step`, `snapshot`, `outline_list`, `report_view`, etc.) to match the new contract: table rows open `Grid` (with Console › Editor read-only `step_sql`), and `List` step rows select `Pick::Step` (opening `CanvasHolds::Step` in Task 6).

- [ ] **Step 4: Run `brightfield-keys` tests, `keys_answered`, all helper-consuming `shell` suites, and touched `gpu` suites (`navigator_spine`, `dashboard_baseline`, `snapshot`, `outline_list`, `report_view`), fmt, clippy, and commit**

Run:
```bash
cargo xtask ci --step fmt
cargo xtask ci --step clippy
cargo test -p brightfield-keys
cargo nextest list -p brightfield-shell --test shell -E 'test(/^(keys_answered|spine_widths|step_rows_open_their_sql|square_look|remove_step|check_form|typed_sql_nodes|operator_step_save|one_step_protocol|run_control|protocol_run_start|move_to_node|grid_any_table|spine_pick|inspector_contract|operator_step_edit|operation_\w*|menu_commands|mark_menu|share_rows|activity_switcher|column_explorer|column_format|draft_leave_asks|new_chart_button|non_blocking_exploration|secrets_preflight_flow|by_example_form|typed_sql_keep|typed_sql_save|typed_sql_end_to_end|open_hand_written|generated_any_operation|generated_reopen|node_preview_run|palette_words|column_header_band|text_ink_frame)::/)'
cargo nextest run -p brightfield-shell --test shell -E 'test(/^(keys_answered|spine_widths|step_rows_open_their_sql|square_look|remove_step|check_form|typed_sql_nodes|operator_step_save|one_step_protocol|run_control|protocol_run_start|move_to_node|grid_any_table|spine_pick|inspector_contract|operator_step_edit|operation_\w*|menu_commands|mark_menu|share_rows|activity_switcher|column_explorer|column_format|draft_leave_asks|new_chart_button|non_blocking_exploration|secrets_preflight_flow|by_example_form|typed_sql_keep|typed_sql_save|typed_sql_end_to_end|open_hand_written|generated_any_operation|generated_reopen|node_preview_run|palette_words|column_header_band|text_ink_frame)::/)'
cargo nextest run -p brightfield-shell --test gpu --test-threads 1 -E 'test(/^(navigator_spine|dashboard_baseline|snapshot|outline_list|report_view)::/)'
```
Expected: PASS on `brightfield-keys`, `keys_answered`, all touched and helper-consuming `shell`-suite files, and all five touched `gpu`-suite files (note any `grid_view_light`/`dark` baseline pixel delta from removing the `grid` sub-row for Task 8 baseline update if on M5 Max).

```bash
git add crates/brightfield-keys/ crates/brightfield-shell/
git commit -m "Register pick-step key and add exclusive Pick, reactive three-width spine, and Graph part framing"
cargo xtask ci --step comment-citations
```

---

### Task 6: `CanvasHolds::Step`, `Place::Step`, early reconcile, `node_in_focus`, ribbon/status, and unfolded Step Inspector (`brightfield-shell`)

**Files:**
- Modify: `crates/brightfield-shell/src/window/boot.rs` (`CanvasHolds::Step { step: StepId }`, `shows`, `node`, `view`)
- Modify: `crates/brightfield-shell/src/spine.rs` (`Place::Step(StepId)`)
- Modify: `crates/brightfield-shell/src/window.rs` (`reconcile_canvas_holds` early return + `graph_reached_from` round-trip)
- Modify: `crates/brightfield-shell/src/window/canvas_panes.rs` (`node_in_focus` mapping `CanvasHolds::Step` to `FocusedNode::Table(active_output)` via shared helper `step_active_output`)
- Modify: `crates/brightfield-shell/src/window/status.rs` (`status_lead` for `CanvasHolds::Step`)
- Modify: `crates/brightfield-shell/src/window/ribbon.rs` (`Step · <step>` contextual tab)
- Modify: `crates/brightfield-shell/src/window/places.rs` (open/focus/close `Place::Step`)
- Modify: `crates/brightfield-shell/src/window/frame.rs` (`InspectorSelection` hiding chart/column sections on `Graph`/`Step`; auto-opening `Section::Step` once on transition into a new `Pick::Step` when no `Operation` form is active)
- Modify: `crates/brightfield-shell/src/window/apply.rs` (return `None` from `step_sql_in_front` while `CanvasHolds::Step` holds the canvas so Console › Editor never duplicates `StepPane`, keeping read-only `step_sql` on `CanvasHolds::View { Grid }`)
- Modify: `crates/brightfield-shell/src/protocol/inspector_pane.rs` (`StepFacts` UI with clickable `Reads`/`Writes` pills, no `Address`/`y` hint, `#807`'s **Edit step** button on saved `op:` steps, updated empty-state copy)
- Test: `crates/brightfield-shell/tests/spine_widths.rs` (`shell` suite), `crates/brightfield-shell/tests/inspector_contract.rs` (`shell` suite), `crates/brightfield-shell/tests/step_rows_open_their_sql.rs` (`shell` suite)

**Interfaces:**
- Consumes: `StepFacts`, `step_facts_for` (Task 1); `Pick::Step`, `ProtocolModel::has_selection`, `ProtocolModel::inspected_operator_step` (Task 5).
- Produces:
  - `CanvasHolds::Step { step: StepId }`
  - `Place::Step(StepId)` (tab label `<step> · Step`, activity `"Step"`)
  - `MeridianApp::step_active_output(&self, step: &str) -> Option<AssetId>` (single predicate shared by `node_in_focus()` and Task 7's `StepPane` header switcher)
  - `InspectorPane` rendering `StepFacts` under `Pick::Step` with clickable `Reads`/`Writes` pills routing through `ProtocolDoc` asks.

- [ ] **Step 1: Write failing end-to-end tests**

Add tests in `crates/brightfield-shell/tests/spine_widths.rs` and `crates/brightfield-shell/tests/inspector_contract.rs` (both in the `shell` suite):
1. `unrun_manifest_only_protocol_keeps_step_canvas_across_frames`: opens an unrun manifest-only Protocol with no chart document, clicks a step row in `List` width, steps multiple frames, and asserts `canvas_holds == CanvasHolds::Step { step }` stays intact (and clicking the `graph` chip round-trips to `Graph` and stays there).
2. `alt_cmd_g_on_step_canvas_opens_active_output_grid`: opens a `Step` canvas for a step with a tabular output, triggers `show-grid` (`⌥⌘G`), and asserts the canvas switches to `CanvasHolds::View { node: active_output, view: NodeView::Grid }`; on a step-only (`check:`) step with no tabular output, asserts `node_in_focus()` is `None` and `show-grid` is unavailable.
3. `picking_a_step_unfolds_step_inspector_with_facts_and_clickable_pills`: picks a step in `List` width (and separately presses `s` on the `Graph` canvas, and moves `j`/`k` in `StepsSheet` `S` while a Chart canvas is open) with the Inspector open (even after `Section::Step` was collapsed or chart sections above it were open), asserts the Inspector shows the step's name, `Why`, transform (model path or `op@version`, never `"SQL model"`), `Reads`, and `Writes` (never `"Nothing selected"`, no `Address` row, no `y` yank hint); collapses `Section::Step`, steps several frames, and asserts it stays collapsed until another step is picked; and clicks a `Writes` table pill asserting the canvas switches to that table's Grid.

- [ ] **Step 2: Run the new tests to verify they fail**

First verify the filter lists all 3 new tests: `cargo nextest list -p brightfield-shell --test shell -E 'test(/^spine_widths::unrun_manifest_only_protocol_keeps_step_canvas/) | test(/^spine_widths::alt_cmd_g_on_step_canvas/) | test(/^inspector_contract::picking_a_step_unfolds_step_inspector/)'`
Then run: `cargo nextest run -p brightfield-shell --test shell -E 'test(/^spine_widths::unrun_manifest_only_protocol_keeps_step_canvas/) | test(/^spine_widths::alt_cmd_g_on_step_canvas/) | test(/^inspector_contract::picking_a_step_unfolds_step_inspector/)'`
Expected: 3 tests listed and FAIL.

- [ ] **Step 3: Implement `CanvasHolds::Step`, `Place::Step`, early reconcile, `node_in_focus`, and Step Inspector**

- Add `CanvasHolds::Step { step: StepId }` (`shows` returns `row.role == SpineRole::Step && row.label == *step`; `node` returns `None`; `view` returns `None`) and `Place::Step(StepId)`, and route `List` step clicks, step-only `Thin` clicks, and focused-Spine `s` outside the Graph to open `CanvasHolds::Step { step }` (recording `Place::Step(step)` in `OpenPlaces`).
- At the very top of `reconcile_canvas_holds` (beside `CanvasHolds::Report`, BEFORE `self.tiles.is_some()`, `graph_takes_the_canvas`, and `model.table().is_none()`), return early for `CanvasHolds::Step { step }` whenever `model.knows_step(step)` (leaving existing case-insensitive `has_step` untouched); whenever `model.pick().is_none()` while `CanvasHolds::Step { step }` is kept (such as right after `ProtocolDoc::open` rebuilds the model on `⌘S` save or a landed `Run`), re-apply `model.select_step(step.clone())` so the spine pick, Inspector `StepFacts`, and `d d` / `remove-step` never drop after a reload. Also allow `CanvasHolds::Step` in `still_there` and `self.tiles.is_some()` so `graph_reached_from` round-trips cleanly.
- Implement `step_active_output(&self, step: &str) -> Option<AssetId>` (selected output tab for multi-output steps if still valid, else first tabular output written by `step`) and use it in `node_in_focus()` for `CanvasHolds::Step { step }`.
- Update `status_lead`, `ribbon.rs`, and `places.rs` for `CanvasHolds::Step` / `Place::Step`.
- In `window/frame.rs`: pass `chart: !self.charts.doc.is_empty() && !matches!(self.canvas_holds, CanvasHolds::Graph | CanvasHolds::Step { .. })` and `column: ... && !matches!(self.canvas_holds, CanvasHolds::Graph | CanvasHolds::Step { .. })` into `InspectorSelection`. Track `last_picked_step: Option<StepId>` on `MeridianApp` and, ONLY when `picked_step` transitions to a new `Some(step)` (and no `Operation` form is active), open `Section::Step` in `self.inspector_open` AND close any chart/column sections drawn above it (`Section::Column`, `Section::Reads`, `Section::Parameters`, matching `inspector::toggle_section`'s rule so `sections_open` actually unfolds `Section::Step` even while a Chart canvas is open behind `StepsSheet`), letting the reader collapse `Section::Step` across subsequent repaints until another step is picked.
- In `protocol/inspector_pane.rs`: branch `InspectorPane::ui` on `doc.model.pick()`: under `Pick::Step(step)` compute `step_facts_for` and render step name, kind, `Why`, transform, status/skip reason, clickable `Reads` and `Writes` pills (setting a `ProtocolDoc` jump ask handled in `apply.rs`), `step_values` + `#807`'s **Edit step** button for `SeamKind::Op`, and no `Address` / no `y` hint. Update empty-state copy to mention step rows alongside nodes and asset rows.
- Update `crates/brightfield-shell/src/window/apply.rs` so `step_sql_in_front` returns `None` while `CanvasHolds::Step` holds the canvas (preventing two SQL surfaces from competing over the same step file while preserving read-only `step_sql` when viewing a table's `Grid`), and update `crates/brightfield-shell/tests/step_rows_open_their_sql.rs` to assert clicking a `List` step row opens `CanvasHolds::Step` (while clicking a table row opens its `Grid` and read-only Editor `step_sql`).

- [ ] **Step 4: Run tests, fmt, clippy, and commit**

Run:
```bash
cargo xtask ci --step fmt
cargo xtask ci --step clippy
cargo nextest run -p brightfield-shell --test shell -E 'test(/^(spine_widths|step_rows_open_their_sql|square_look|remove_step|inspector_contract|operator_step_edit|open_places|ribbon)::/)'
cargo nextest run -p brightfield-shell --test gpu --test-threads 1 -E 'test(/^navigator_spine::/)'
```
Expected: PASS.

```bash
git add crates/brightfield-shell/
git commit -m "Add CanvasHolds::Step, Place::Step, early reconcile, node_in_focus, and StepFacts Inspector"
cargo xtask ci --step comment-citations
```

---

### Task 7: `StepPane` vertical split, `step_editor.rs`, live worker preview, scoped SQL completions, `⌘S` / `Run ⌘↩` / `⌘W` / `Leaving` / trust gate (`brightfield-shell`)

**Files:**
- Create: `crates/brightfield-shell/src/step_editor.rs` (`StepEditorWidget`, `sql_layout_job`, scoped completions popup, keyboard interception)
- Create: `crates/brightfield-shell/src/window/step_pane.rs` (`StepPaneState`, `StepSqlBuffer`, background `WarmPreview` worker with `PreviewStop` + lock handoff, vertical split drawing, status strip, CTE chips, multi-output tabs, `op:` `step_values` view, `⌘S` two-writer guard + `arc sql rewrite`, Reload from disk)
- Modify: `crates/brightfield-shell/src/lib.rs` (`pub mod step_editor;`)
- Modify: `crates/brightfield-shell/src/window.rs` (`mod step_pane;`, `step_pane: StepPaneState` field on `MeridianApp`; in `documents_changed` compare incoming vs `last_protocol_dir` and clear all buffers/caches/connections when they differ, or refresh clean buffers' text and `writable` flag while preserving dirty buffers when reopening the same Protocol; in `documents_changed_reloading` / `documents_changed_within` keep dirty buffers and refresh clean buffers; include dirty SQL buffers in `has_unsaved_work`)
- Modify: `crates/brightfield-shell/src/window/canvas_panes.rs` (render `StepPane` when `CanvasHolds::Step { step }` holds the canvas, with header breadcrumbs + segmented `Step` | `Grid ⌥⌘G` | `Chart ⌥⌘C` switcher)
- Modify: `crates/brightfield-shell/src/window/save.rs` (`⌘S` saves all dirty SQL buffers via `save_dirty_step_sql_buffers` alongside `save_operator_edit`)
- Modify: `crates/brightfield-shell/src/window/run.rs` (`Run ⌘↩` auto-saves dirty SQL buffers first, aborts on error/refusal/conflict; acquires `ProtocolDbGate::for_db(&db_path).begin_run_guard()` inside `launch_run` right where `Run::begin` / `Run::begin_with_secrets` spawns `arc` and stores it on `PendingRun` so Download/Secrets sheets never hold `run_active` and `poll_run`/`land_run` drops it automatically)
- Modify: `crates/brightfield-shell/src/window/preview_run.rs`, `crates/brightfield-shell/src/model_pane.rs` (`run_whole` at lines 1231-1232 and `run_loads` at line 1256), and `crates/brightfield-shell/src/own_files.rs` (`run_preview` plus `try_protocol_database_lock(dir)` built on `Mutex::try_lock()`) to acquire `ProtocolDbGate::for_db(&db_path).begin_run_guard()` ahead of `own_files::protocol_database_lock(dir)` around every `arc` subprocess that opens the Protocol DB read-write
- Modify: `crates/brightfield-shell/src/window/places.rs` (`⌘W` closes dirty `Step` tab silently while keeping buffer in memory; spine marks dirty steps)
- Modify: `crates/brightfield-shell/src/window/closing.rs` (feed dirty SQL buffers into `Leaving` guard; Save writes them; Close without saving discards them without writing to chart Versions)
- Modify: `crates/brightfield-shell/src/window/trust.rs` (when `trust_restricted` reopens the same Protocol while `CanvasHolds::Step { step }` holds the canvas, restore `CanvasHolds::Step { step }` and `Pick::Step(step)` after the trusted reopen lands so the pane stays up and transitions immediately to writable + live preview)
- Modify: `crates/brightfield-shell/src/protocol/spine.rs` (show unsaved indicator on spine step rows with dirty `StepSqlBuffer`)
- Test: `crates/brightfield-shell/src/step_editor.rs` (`mod tests`), `crates/brightfield-shell/tests/step_pane.rs` (declared in `crates/brightfield-shell/tests/shell.rs`)

**Interfaces:**
- Consumes: `operation::rewrite_sql` (Task 1); `ProtocolDbGate`, `ProtocolRunGuard`, `ProtocolPreviewOpen`, `PrefixStatement`, `StepPreviewResult`, `WarmPreview::open_from_protocol_db`, `preview_step_script`, `introspect_schema`, `PreviewRefusal::{InPlaceMutation, RunInProgress}` (Task 2); `sql_ast::{lex_sql, analyse_cursor, complete_sql, CursorAnalysis, CompletionScope, SqlCompletionItem}` (Task 3); `CanvasHolds::Step`, `Place::Step`, `step_active_output` (Task 6); existing `own_files::protocol_database_lock`.
- Produces:
  - `step_editor::draw_step_sql_editor(ui, state, input) -> StepEditorOutcome` (Meridian `LayoutJob` SQL highlighting, `active_select_span` wash, `active_expr_span` box, line gutter, `Access::ReadOnly` mode, scoped completions popup anchored to cursor rect with `Up`/`Down`/`Tab`/`Enter`/`Esc` handling).
  - `StepSqlBuffer { saved: String, current: String, dirty: bool, conflict_armed: bool, writable: bool, path: Option<PathBuf> }`
  - `MeridianApp` lifecycle methods in `window/step_pane.rs`: `draw_step_pane`, `save_dirty_step_sql_buffers`, `reload_step_sql_from_disk`, `has_dirty_step_sql`, `reset_step_pane_state`.

- [ ] **Step 1: Write failing unit tests in `step_editor.rs` and end-to-end tests in `crates/brightfield-shell/tests/step_pane.rs` (add `mod step_pane;` to `crates/brightfield-shell/tests/shell.rs`)**

In `crates/brightfield-shell/tests/step_pane.rs`, write end-to-end tests pinning every contract in the spec and Review Focus:
1. `clicking_sql_step_opens_live_split_and_edits_preview_without_flashing_on_syntax_error`: opens a Protocol with a SQL step, clicks the step row in `List` width, verifies SQL loads in the top editor and live rows + `PREVIEW_STATISTICS` render in the bottom grid; types a valid `WHERE` edit and asserts rows update live; types invalid mid-edit SQL and asserts the last valid rows stay visible (faded) beneath one inline DuckDB error line.
2. `cte_cursor_and_chips_preview_active_cte_and_restore_final_select`: opens a CTE-bearing SQL step, clicks a CTE chip (and moves cursor into the CTE), asserts bottom grid previews that CTE's rows and status lead shows the CTE name; clicks `final SELECT` chip and asserts final output returns.
3. `cmd_s_rewrites_sql_check_and_measure_steps_and_handles_two_writer_conflict`: edits `sql:`, `check:`, and `measure:` step buffers and saves via `⌘S`, asserting each file updates on disk via `arc sql rewrite`, clears dirty, and preserves `Pick::Step` so the Inspector still renders `StepFacts` (never `"Nothing selected"`) and the spine rows stay marked; then externally modifies a SQL file on disk while the buffer is dirty, asserts first `⌘S` leaves disk untouched and shows the conflict notice, asserts `Run ⌘↩` aborts while conflict is armed, asserts second consecutive `⌘S` overwrites disk, and separately tests clicking **Reload from disk** restores disk content and clears dirty.
4. `run_auto_saves_dirty_sql_or_aborts_on_refusal_and_hands_off_db_lock`: edits a valid SQL step without pressing `⌘S` and presses `Run ⌘↩`, asserting the edit is saved first, `arc run` executes with no DuckDB lock failure, and once the run lands the Inspector still renders `StepFacts` and spine rows stay marked; starts both a node preview run (`preview_run`) and `own_files::run_preview` over the same Protocol folder while `StepPane` has an active preview open (and across a document swap while a run is still in flight) and asserts each succeeds with no DuckDB lock error and `ProtocolDbGate::for_db(&db_path).is_run_active()` returns to `false` once finished; while holding `own_files::protocol_database_lock(dir)` (simulating an in-flight `run_preview`), triggers a `StepPane` preview needing a fresh connection and asserts `"Run in progress"` appears within a bounded timeout without blocking on the lock; starts a Run on a Protocol declaring a secret (opening the Secrets sheet) and asserts `is_run_active()` stays `false` while waiting on the sheet (and after cancelling the sheet) and becomes `true` only once `launch_run` spawns `arc`; then types broken SQL and presses `Run ⌘↩`, asserting `arc run` does NOT start and the offending step focuses with the error.
5. `cmd_w_keeps_dirty_sql_across_in_place_reload_and_document_swap_clears`: edits a SQL step, presses `⌘W` to close the tab, clicks another table in the same Protocol (triggering `documents_changed_reloading` / `documents_changed_within`), re-clicks the step row and asserts the dirty SQL edit is STILL preserved; triggers Home/Open and asserts `Leaving` guard prompts (and "Close without saving" discards dirty SQL); then opens two different Protocols that both have a step named `load` sequentially and asserts the second Protocol's `StepPane` shows the second Protocol's SQL and zero leaked buffers.
6. `untrusted_protocol_step_pane_is_read_only_with_no_preview_or_save`: opens an untrusted hand-written Protocol, clicks a SQL step row, asserts editor is `Access::ReadOnly`, no `WarmPreview` runs, `⌘S` is disabled, and the bottom pane shows the "needs trusting" prompt; trusts the Protocol and asserts the same step's `StepPane` stays on the canvas with `Pick::Step` restored, its buffer refreshes to `writable == true`, live preview activates, and `⌘S` is enabled.
7. `operator_step_renders_step_values_and_output_grid_and_check_zero_rows_passes`: clicks a saved `op:` step in `List` width and asserts `step_values` render in the top pane with its output grid below; clicks a passing `check:` step and asserts the `"0 failing rows · check passes"` calm state.
8. `typed_step_opens_editable_in_step_pane_and_records_on_save`: creates an unsaved `TypedStep`, opens it in `StepPane`, edits SQL in memory, saves via `⌘S`, and asserts `arc sql record` writes it.

- [ ] **Step 2: Run the new tests to verify they fail**

Run: `cargo nextest run -p brightfield-shell --test shell step_pane::`
Expected: FAIL.

- [ ] **Step 3: Implement `crates/brightfield-shell/src/step_editor.rs`**

- Build on `egui::TextEdit::multiline` inside a bounded scroll area (`egui::ScrollArea::both`) with a monospace line-number gutter, matching `editor.rs`'s `Access::ReadOnly` treatment (reading surface fill, full-contrast selectable/copyable text, `read-only` badge, never `ui.disable()`).
- Implement `sql_layout_job(sql, tokens, active_select_span, active_expr_span, dark) -> LayoutJob` using `meridian_design::semantic(dark)` directly: syntax inks for keywords, strings, numbers, comments, operators, identifiers; pale focus wash over `active_select_span`; warm subtle highlight over `active_expr_span`.
- Implement scoped SQL completions popup: opens automatically after 1+ identifier chars or `.`, or on `Ctrl+Space`; positioned below cursor screen rect (flipped above near bottom of top pane); displays label, kind glyph (`table`, `cte`, `col`, `fn`, `kw`), and DuckDB type leaf; consumes `Up`/`Down`/`Tab`/`Enter`/`Esc` cleanly before `TextEdit` processes them when open.

- [ ] **Step 4: Implement `crates/brightfield-shell/src/window/step_pane.rs` and wire window lifecycles**

- `StepPaneState`:
  - `buffers: BTreeMap<StepId, StepSqlBuffer>` + `last_protocol_dir: Option<PathBuf>`: in `documents_changed`, compare incoming Protocol dir against `last_protocol_dir` - when they differ (real document swap), call `reset_step_pane_state()` clearing all buffers, `WarmPreview`, prefix cache, and `Pick::Step`; when they match (same-Protocol reopen such as `trust_restricted` or Recents reopen) or on `documents_changed_reloading` / `documents_changed_within`, preserve dirty buffers and refresh clean (`!dirty`) buffers' disk text and `writable` flag.
  - `split_ratio: f32` (default `0.42`, draggable horizontal divider, min `120.0` pt per pane, clamped to available height).
  - `selected_output: BTreeMap<StepId, AssetId>` (for multi-output steps, auto-following cursor statement in multi-statement scripts).
  - Background worker thread owning `Option<WarmPreview>` (reused only while `snapshot_revision`, required upstream tables, `later_in_place_tables` computed from downstream steps in the Protocol graph, and granted file paths match; otherwise builds a fresh locked connection on the worker while keeping previous rows faded on screen). Feeds `CursorAnalysis.{prefix_statements, preview_sql, query_read_tables, script_in_place_tables}` into `preview_step_script` and passes the returned `StepPreviewResult { page, total_rows, profiles }` to `DataGrid` and its column statistics header band.
  - Debounce: 50 ms after text edits, 0 ms after cursor-only CTE changes, cancelling in-flight queries via `PreviewStop`.
  - Look up the process-wide `ProtocolDbGate::for_db(&db_path)` in both the `StepPane` worker and every `arc` subprocess spawn site (so the gate survives document swaps and is reachable from free functions like `own_files::run_preview`). **Non-blocking, deadlock-free lock discipline:** before opening a fresh `WarmPreview`, the `StepPane` worker checks `ProtocolDbGate::for_db(&db_path).is_run_active()` and then calls a new non-blocking `own_files::try_protocol_database_lock(dir) -> Option<MutexGuard<'static, ()>>` (`Mutex::try_lock()` recovering poisoned locks via `TryLockError::Poisoned(p) => Some(p.into_inner())` and mapping `TryLockError::WouldBlock => None`, matching `protocol_database_lock`). If `is_run_active()` is true or `try_protocol_database_lock` returns `None`, the worker immediately reports `PreviewRefusal::RunInProgress` (reusing already-copied warm tables if sufficient, otherwise showing `"Run in progress"` without blocking on an in-flight run); only when the try-lock succeeds does it call `open_from_protocol_db` (which internally acquires and drops `attach_mu`). Every run caller calls `ProtocolDbGate::for_db(&db_path).begin_run_guard()` FIRST while holding no locks (setting `run_active`, calling `stop.stop()`, and acquiring+dropping `attach_mu` before returning), and only AFTER `begin_run_guard()` returns acquires `own_files::protocol_database_lock(dir)`. Because the worker never blocks on `protocol_database_lock` and run callers never hold `attach_mu` while waiting for `protocol_database_lock`, no deadlock or run-duration UI stall can occur. Acquire the RAII `ProtocolRunGuard` inside `window/run.rs::launch_run` (storing it on `PendingRun`, which covers analyst runs, panel-Protocol runs, and reading-Protocol runs while ensuring Download/Secrets preflight sheets never hold `run_active`), `window/preview_run.rs`, `src/model_pane.rs` (`run_whole` and `run_loads`), and `src/own_files.rs` (`run_preview`), so every subprocess opening `db_path` read-write excludes `StepPane` attaches atomically and `Drop` releases `run_active` automatically when the run lands, fails, or is dropped.
  - Bottom output states: live `DataGrid` + `PREVIEW_STATISTICS` (with fade-don't-clear on syntax/binder error and compact multi-output table tabs auto-following the cursor statement in multi-statement scripts); `SeamKind::Check` renders `"0 failing rows · check passes"` when 0 rows return and failing rows otherwise; `SeamKind::Measure` previews its single result row alongside the previous comparison run's delta where available (`previous_measures`); unrun/missing upstream renders a calm notice naming the missing upstream step and `Run ⌘↩` while keeping the editor, AST highlights, and static completions live; `SeamKind::Op` renders `step_values` in the top pane; `SeamKind::Command` and `SeamKind::Opaque` render step kind, `Why`, reads/writes pills, and any degrade/issue explanation in the top pane.
  - Recognition badge: run `arc sql recognise` (existing in-process / worker path) quietly on clean/valid statements to display `"Recognised: filter-rows"` when matched.
- Wire `StepPane` into `canvas_panes.rs` (breadcrumbs `<step>` or `<step> › <active_output>`, segmented switcher `Step` + `Grid ⌥⌘G` / `Chart ⌥⌘C` only when `step_active_output` is `Some`, right-aligned `<model path or op@version> · <state/duration>` dropped cleanly before crowding on narrow viewports).
- Wire `save.rs`: `save_dirty_step_sql_buffers` verifies path inside `manifest_dir`, checks disk bytes against `buffer.saved` for two-writer conflict (`conflict_armed` on 1st `⌘S`, overwrite on 2nd consecutive `⌘S`, cleared on any edit or **Reload from disk**), invokes `operation::rewrite_sql` for recorded `sql:`/`check:`/`measure:` steps and `operation::record_sql` for pending `TypedStep`s, bumps `step_values_revision`, reloads manifest/graph, and marks step + downstream stale via `EditOverlay`.
- Wire `window/run.rs`, `window/preview_run.rs`, `src/model_pane.rs` (`run_whole` and `run_loads`), and `src/own_files.rs` (`run_preview`): before spawning `arc run` on analyst-initiated runs (beside `#807`'s `save_edit_before_run`), if `has_dirty_step_sql()` is true and no run is in progress, auto-save dirty buffers (aborting and focusing the offending step on parse error, refusal, or armed conflict); acquire `ProtocolDbGate::for_db(&db_path).begin_run_guard()` inside `window/run.rs::launch_run` (stored on `PendingRun`, past Download/Secrets gates) and at the spawn sites in `window/preview_run.rs`, `src/model_pane.rs` (`run_whole`, `run_loads`), and `src/own_files.rs` (`run_preview`) strictly ahead of `own_files::protocol_database_lock(dir)`, so `Drop` releases `run_active` automatically when the run retires.
- Wire `places.rs` (`⌘W` closes `Place::Step` silently keeping dirty buffer), `closing.rs` (`has_unsaved_work` + `Leaving` guard), `window.rs` (`documents_changed` compares incoming vs `last_protocol_dir` - resetting on real swap and refreshing clean buffers' text + `writable` on same-Protocol reopen; `documents_changed_reloading` / `documents_changed_within` refreshes clean buffers and preserves dirty ones), and `trust.rs` (untrusted Protocol renders `Access::ReadOnly`, starts no worker preview, disables `⌘S`, shows "needs trusting" prompt; `trust_restricted` remembers an open `CanvasHolds::Step { step }` across `take_or_ask` and restores `CanvasHolds::Step { step }` + `Pick::Step(step)` once trusted).

- [ ] **Step 5: Run tests, fmt, clippy, and commit**

Run: `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo xtask ci --step shell-test-suites && cargo nextest run -p brightfield-shell --test shell step_pane::`
Expected: PASS across all `step_pane` tests, `shell-test-suites`, `fmt`, and `clippy`.

```bash
git add crates/brightfield-shell/
git commit -m "Add StepPane vertical split, SQL editor with completions, warm preview worker, and save/run/trust lifecycles"
cargo xtask ci --step comment-citations
```

---

### Task 8: GPU snapshots, docs fold, deferred nightly suite verification, and PR readiness

**Files:**
- Create: `crates/brightfield-shell/tests/step_pane_baseline.rs` (declared in `crates/brightfield-shell/tests/gpu.rs`)
- Create/Update: `crates/brightfield-shell/tests/snapshots/` PNG baselines (generated on Mac Studio M5 Max only if needed, asserting facts before snapshot per `docs/shell-tests.md`)
- Modify: `docs/chrome.md`, `docs/inspector.md`, `docs/open-places.md`, `docs/source-layout.md`, `docs/shell-tests.md`, `docs/hand-written-protocols.md` (fold durable design rulings; keep public-repo hygiene)
- Delete: `docs/superpowers/specs/2026-12-19-step-pick-instant-sql-design.md` and `docs/superpowers/plans/2026-12-20-step-pick-instant-sql.md` (in the final doc-fold commit before PR ready, once implementation is verified)

**Interfaces:**
- Consumes: All functionality from Tasks 1 to 7.
- Produces: Verified light/dark GPU baselines, updated repo `docs/`, clean `cargo xtask ci`, and green touched `shell` + `gpu` suites.

- [ ] **Step 1: Add GPU snapshot tests in `crates/brightfield-shell/tests/step_pane_baseline.rs` and declare `mod step_pane_baseline;` in `crates/brightfield-shell/tests/gpu.rs`**

Add light and dark tests (asserting facts first, taking snapshot last):
1. `step_pane_sql_split_light_and_dark_baselines`: opens `StepPane` on a SQL step with CTE chips, active clause wash, and live output grid with `PREVIEW_STATISTICS`.
2. `graph_picked_step_light_and_dark_baselines`: opens the Protocol graph, picks a step with `s`, asserts part nodes and edges are marked in `AssetInk` states, and captures light and dark baselines.

- [ ] **Step 2: Run GPU suite tests (including existing `dashboard_baseline`, `workflow_graph_baseline`, `navigator_spine`, and new `step_pane_baseline`)**

Run: `cargo nextest run -p brightfield-shell --test gpu --test-threads 1 -E 'test(/^(step_pane_baseline|dashboard_baseline|workflow_graph_baseline|navigator_spine)::/)'`
Expected: Inspect any moved baseline (e.g. `grid_view_light`/`dark` reflecting the removed `grid` sub-row) and update baselines only on Apple M5 Max after verifying the visual diff matches the approved design.

- [ ] **Step 3: Fold durable rulings into `docs/` and remove temporary spec and plan files**

Update:
- `docs/chrome.md`: three-width spine reactivity (removal of redundant `grid` sub-row, immediate Grid on table/`Thin`/`Graph` clicks, `List` step click opening `StepPane`, `s` key in `Protocol`).
- `docs/inspector.md`: unfolded `Step` section under `Graph`/`Step`, `StepFacts` with clickable `Reads`/`Writes` pills and no `Address`/`y` on picked steps.
- `docs/open-places.md`: `Place::Step` and `⌘W` preserving dirty SQL buffers in memory.
- `docs/source-layout.md`: `window/step_pane.rs` and `step_editor.rs` entries.
- `docs/shell-tests.md`: new `step_pane_baseline` PNG baselines in the audit table.
- `docs/hand-written-protocols.md`: untrusted Protocol `StepPane` `Access::ReadOnly` + no-preview trust gate.

Remove `docs/superpowers/specs/2026-12-19-step-pick-instant-sql-design.md` and `docs/superpowers/plans/2026-12-20-step-pick-instant-sql.md`.

- [ ] **Step 4: Run full local verification and hygiene checks**

Run:
```bash
cargo xtask ci
cargo xtask ci --step test-default --nightly
cargo xtask ci --step test-one-thread --nightly
```
Expected: Full `cargo xtask ci`, full nightly `shell` suite (`test-default --nightly`), and full nightly `gpu` suite (`test-one-thread --nightly`, guaranteeing zero deferred regressions in `keys_answered`, `snapshot`, `outline_list`, `report_view`, `dashboard_baseline`, `workflow_graph_baseline`, `navigator_spine`, `step_pane_baseline`, or any helper-consuming suite) all PASS; zero em/en dashes or private planning IDs in git diff; `cargo xtask ci --step comment-citations` passes after committing.

```bash
git add docs/ crates/brightfield-shell/tests/
git commit -m "Add StepPane and picked-step Graph baselines and document interactive spine"
cargo xtask ci --step comment-citations
```
