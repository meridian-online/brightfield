# Bound Protocol Report Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace static snapshot `report.md` files with Protocol-bound Markdown reports whose values, inline tables, inline charts, narrative `check:` guards and render-time provenance stay in sync across re-runs, previewed read-only inside Brightfield and exported to PDF headlessly or from the Publish tab.

**Architecture:** All parsing, dependency extraction, validation (`arc report check`, updated `arc report write`) and resolution (`resolve_report` over DuckDB or pre-Trust `.results/` Parquet + `.results/run-summary.json`) live in `arcform` and are exported through `arc::spec`. `brightfield` bumps its pinned `arc` git rev, upgrades `brightfield-report` (offline Typst) and `export-pdf` to consume `ResolvedReport` directly (retiring its legacy `## Charts` / `## Run` parsers), adds a read-only `AssetKind::Report` / `CanvasHolds::Report` preview view plus *Export report as PDF* on the Publish tab, and extends `share_protocol::write_archive` for pre-Trust report previews.

**Tech Stack:** Rust (2021 edition), `arcform` (`arc::spec`, `duckdb`, `serde_yaml`, `clap`), `brightfield` (`brightfield-protocol`, `brightfield-report` with `typst`/`typst-pdf`/`typst-render` and `pulldown-cmark`, `brightfield-keys`, `brightfield-shell` with `egui`/`wgpu`).

**Spec:** `docs/superpowers/specs/2026-12-09-bound-protocol-report-design.md`

## Global Constraints

- **Two-phase cross-repo build:** Phase A (Tasks 1 to 4) lands in `arcform` first; Phase B (Tasks 5 to 10) bumps the pinned `arc` git revision in `brightfield`'s root `Cargo.toml` and `Cargo.lock` and builds Brightfield's side.
- **No SQL in report Markdown:** All queries remain `sql:`, `measure:` or `check:` steps in `arcform.yaml`; `resolve_report` executes no SQL from report prose.
- **Offline and sandboxed:** Both `brightfield-report` and Brightfield's preview/export paths run completely offline with bundled Inter and JetBrains Mono fonts and zero external runtimes.
- **Typst escaping invariant:** Every text fragment from report prose, frontmatter, bound values, inline table cells, `risk:` lines and provenance descriptions must pass through `markdown::escape` before entering Typst markup.
- **Strict run gate:** `resolve_report` and `export-pdf` refuse non-green runs (`contract.run.outcome != "success"`) and steps edited after the latest run; `export-pdf` refuses failed guards by default unless `--allow-failed-guards` is passed.
- **No legacy snapshot compatibility:** `arc report write` writes pure bound Markdown only, `brightfield-report` drops `listed_charts` / `reported_run`, and Brightfield's CO2 fixture migrates to the bound format.
- **Path containment:** Configured `report:` paths and embedded chart paths (`charts/*.yaml`, `dashboards/*.yaml`, `panels/*.yaml`) must be relative and resolve strictly inside the Protocol directory (`resolves_inside`).
- **Pre-Trust safety:** Opening a shared `.zip` archive before Trust reads only `.results/*.parquet` and `.results/run-summary.json` (which never carries host paths or environment variables) with zero SQL from the archive.
- **Local gates:** Before each commit in `brightfield`, run `cargo xtask ci --step fmt`, `cargo xtask ci --step clippy`, and touched tests; after each commit, run `cargo xtask ci --step comment-citations`. In `arcform`, run `cargo fmt --check`, `cargo clippy --all-targets`, and touched tests.

## Review Focus

1. **Hostile Typst and Markdown characters in data cells and `risk:` lines:** Bound values, inline table cells and `risk:` lines containing `#set`, `[`, `]`, `$`, `\`, `*`, `|` or newlines must escape cleanly into literal Typst text without breaking compilation or table column counts (pinned in Task 5).
2. **Double braces inside code spans and fenced code blocks:** `{{ ... }}` inside inline code spans or fenced code blocks must stay literal, while unclosed `{{` or unmatched `<!-- /guard -->` in prose must fail parsing with line numbers (pinned in Task 1).
3. **Ambiguous or missing table lookups:** `tables.t[k="v"].col` matching 0 or >1 rows, out-of-range indices, `tables.t.col` shorthand on a 0-row or multi-row table, and unguarded SQL `NULL` must return targeted resolution errors naming table, selector and count (pinned in Task 2).
4. **Edited step file after a green run:** Modifying a SQL model or `arcform.yaml` after `arc run` succeeded must be detected so `export-pdf` refuses and preview warns instead of stamping fresh provenance onto stale rows (pinned in Tasks 2 and 6).
5. **Path traversal and pre-Trust archive isolation:** `report: ../outside.md`, symlinks escaping the Protocol directory, and `![x](../other.yaml)` must be refused; opening a shared `.zip` with no `.duckdb` must render the bound report strictly from `.results/*.parquet` + `.results/run-summary.json` (pinned in Tasks 1 and 10).

---

## Phase A: `arcform` (Parser, Resolver, CLI, MCP, Skills)

### Task 1: Manifest `report:` field, path discovery and report Markdown parser

**Files:**
- Modify: `arcform/src/manifest.rs` (add optional `report: Option<String>` field to `Manifest`)
- Create: `arcform/src/report_parse.rs`
- Modify: `arcform/src/lib.rs`, `arcform/src/spec.rs` (export `report_path`, `parse_report`, `report_dependencies` and AST types)
- Test: `arcform/tests/report_parse.rs`

**Interfaces:**
- Consumes: `crate::manifest::Manifest`, `crate::protocol_files::resolves_inside`, `serde_yaml`.
- Produces (re-exported from `arc::spec`):
  - `pub const DEFAULT_REPORT_FILENAME: &str = "report.md";`
  - `pub fn report_path(dir: &Path) -> Result<Option<PathBuf>>;`
  - `pub struct ReportFrontmatter { pub title: Option<String>, pub subtitle: Option<String>, pub provenance: bool, pub unknown_keys: Vec<String> }`
  - `pub enum ValueRef { Measure { step: String, column: String }, TableIndex { table: String, index: isize, column: String }, TableSingle { table: String, column: String }, TableLookup { table: String, key_column: String, key_value: LookupLiteral, column: String }, RunField(RunField) }`
  - `pub enum LookupLiteral { Str(String), Int(i64), Bool(bool) }`
  - `pub enum RunField { Id, FinishedDate, FinishedAt, Outcome }`
  - `pub enum ValueFormat { Fixed { commas: bool, plus: bool, decimals: u8 }, Percent { plus: bool, decimals: u8 }, PercentagePoints { plus: bool, decimals: u8 }, Int, Date, Iso, Year }`
  - `pub struct ValueBinding { pub reference: ValueRef, pub format: Option<ValueFormat>, pub default: Option<String>, pub line: usize, pub col: usize }`
  - `pub struct TableDirective { pub table: String, pub cols: Option<Vec<String>>, pub limit: usize, pub line: usize }`
  - `pub struct ChartEmbed { pub path: String, pub alt: String, pub line: usize }`
  - `pub enum ReportNode { Markdown(String), Value(ValueBinding), Table(TableDirective), Chart(ChartEmbed), Guard { checks: Vec<String>, line: usize, children: Vec<ReportNode> } }`
  - `pub struct ParsedReport { pub frontmatter: ReportFrontmatter, pub nodes: Vec<ReportNode> }`
  - `pub struct ReportDependencies { pub tables: BTreeSet<String>, pub measures: BTreeSet<(String, String)>, pub checks: BTreeSet<String>, pub charts: BTreeSet<String> }`
  - `pub fn parse_report(markdown: &str) -> Result<ParsedReport>;`
  - `pub fn report_dependencies(parsed: &ParsedReport) -> ReportDependencies;`

- [ ] **Step 1: Write failing tests in `arcform/tests/report_parse.rs`**

Cover:
1. `report_path_defaults_to_report_md_and_respects_manifest_override`: omitted `report:` returns `None` if absent and `Some("report.md")` if present; `report: reports/q4.md` returns `Some("reports/q4.md")` and errors if file is missing.
2. `report_path_refuses_traversal_and_outside_symlinks`: `report: ../secret.md` and a symlink pointing outside `dir` return errors (Review Focus #5).
3. `parse_report_extracts_frontmatter_values_tables_charts_and_guards`: parses `title`, `subtitle`, `provenance: false`, unknown frontmatter key warning, `measures.s.c | +.1pp`, `tables.t[0].c`, `tables.t[-1].c`, `tables.t.c`, `tables.t[country="China"].change_pct | +.1pp`, `tables.t[id=42].val | default("N/A")`, `run.finished_date`, `{{ table("t", cols="a,b", limit=10) }}`, `![Caption](charts/foo.yaml)`, `![](panels/bar.yaml)`, and nested `<!-- guard: c1, c2 --> ... <!-- /guard -->`.
4. `parse_report_preserves_braces_in_code_and_rejects_malformed_syntax`: `{{ not_a_binding }}` inside inline backticks and fenced code blocks stays literal `ReportNode::Markdown`; unclosed `{{`, unmatched `<!-- /guard -->`, unclosed `<!-- guard: a -->`, and `![bad](../outside.yaml)` return line-numbered parse errors (Review Focus #2 and #5).
5. `report_dependencies_collects_all_referenced_assets`: verifies `tables`, `measures`, `checks` and `charts` sets across top-level and nested guard nodes.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test --test report_parse` (in `arcform`)
Expected: FAIL (missing `report_parse` module and `Manifest::report`).

- [ ] **Step 3: Implement `Manifest::report`, `report_path`, `parse_report` and `report_dependencies`**

- Add `#[serde(default, skip_serializing_if = "Option::is_none")] pub report: Option<String>` to `Manifest` in `arcform/src/manifest.rs` and reject escaping paths during manifest load.
- Implement `arcform/src/report_parse.rs` with a single-pass scanner that tracks fenced code blocks (`` ``` `` / `~~~`) and inline code spans before matching `{{ ... }}`, `<!-- guard: ... -->` / `<!-- /guard -->` (with an explicit nesting stack), standalone `{{ table(...) }}` paragraphs (default `limit = 50`), and inline `![alt](<path>.yaml)` embeds restricted to `charts/`, `dashboards/` and `panels/` prefixes with no `..`.
- Re-export the public items in `arcform/src/spec.rs`.

- [ ] **Step 4: Run tests and lints**

Run: `cargo fmt --check && cargo clippy --all-targets && cargo test --test report_parse` (in `arcform`)
Expected: PASS.

- [ ] **Step 5: Commit**

Commit message: `Add manifest report path and bound report Markdown parser`

---

### Task 2: Report binding validator, pre-Trust `RunSummary` and resolver in `arcform`

**Files:**
- Create: `arcform/src/report_resolve.rs`
- Modify: `arcform/src/lib.rs`, `arcform/src/spec.rs`
- Test: `arcform/tests/report_resolve.rs`

**Interfaces:**
- Consumes: Task 1's `ParsedReport`, `ReportDependencies`, `report_path`; `crate::contract::{Contract, load_contract}`; `crate::chart_check::check_chart`; `crate::protocol_read::protocol_db_path`; `crate::manifest::Manifest`.
- Produces (re-exported from `arc::spec`):
  - `pub struct RunSummary { pub run_id: String, pub finished_at: Option<String>, pub outcome: String, pub manifest_sha256: Option<String>, pub steps: Vec<SummaryStep>, pub assets: Vec<SummaryAsset>, pub measures: BTreeMap<String, Option<f64>>, pub checks: BTreeMap<String, SummaryCheck> }` (serialisable JSON for `.results/run-summary.json`; carries no host paths or env vars)
  - `pub fn run_summary_from_contract(contract: &Contract, manifest: &Manifest) -> RunSummary;`
  - `pub enum TableSource { Database(PathBuf), ParquetResults { results_dir: PathBuf, summary: RunSummary } }`
  - `pub enum GuardStatus { Passed, Failed { name: String, risk: String, rows_returned: u64 }, NotRun { name: String } }`
  - `pub struct ResolvedTable { pub name: String, pub columns: Vec<String>, pub numeric_columns: Vec<bool>, pub rows: Vec<Vec<String>>, pub total_rows: usize, pub truncated: bool }`
  - `pub struct ResolvedChart { pub path: String, pub caption: String }`
  - `pub enum ResolvedBlock { Markdown(String), Table(ResolvedTable), Chart(ResolvedChart), Guarded { statuses: Vec<GuardStatus>, children: Vec<ResolvedBlock> } }`
  - `pub struct ResolvedReport { pub title: Option<String>, pub subtitle: Option<String>, pub provenance_enabled: bool, pub blocks: Vec<ResolvedBlock>, pub charts: Vec<ResolvedChart>, pub failed_guards: Vec<GuardStatus>, pub provenance: RunSummary }`
  - `pub struct ReportDiagnostic { pub line: Option<usize>, pub severity: DiagnosticSeverity, pub message: String }`
  - `pub struct ReportCheckResult { pub bindings_checked: usize, pub charts_checked: usize, pub guards_checked: usize, pub diagnostics: Vec<ReportDiagnostic> }` (with `pub fn has_errors(&self) -> bool`)
  - `pub fn check_report(dir: &Path) -> Result<ReportCheckResult>;`
  - `pub fn check_report_markdown(dir: &Path, markdown: &str) -> Result<ReportCheckResult>;`
  - `pub fn resolve_report(dir: &Path, source: &TableSource) -> Result<ResolvedReport>;`

- [ ] **Step 1: Write failing tests in `arcform/tests/report_resolve.rs`**

Cover:
1. `resolve_report_formats_measures_tables_dates_and_inline_tables`: resolves `measures.<step>.<col>`, `tables.t[0].c`, `tables.t[-1].c`, `tables.t.c`, `tables.t[k="v"].c`, `run.finished_date`, numeric formats (`,.2f`, `+.1%`, `+.1pp`, `int`), date formats (`date`, `iso`, `year`), and `{{ table("t", limit=2) }}` with `truncated = true` and `total_rows`.
2. `resolve_report_rejects_null_without_default_and_ambiguous_lookups`: verifies targeted errors for SQL `NULL` without `default`, `NULL` with `| default("N/A")` succeeding, key lookup matching 0 rows, key lookup matching 2 rows, single-row shorthand on 0-row and 2-row tables, and out-of-range index (Review Focus #3).
3. `resolve_report_evaluates_guards_and_refuses_non_green_run`: passing `severity: warn` check yields `GuardStatus::Passed`; failing `severity: warn` check yields `GuardStatus::Failed` carrying `risk` and `rows_returned`; `outcome != "success"` returns `RunNotGreen` error naming the failed step.
4. `resolve_report_detects_edited_step_after_green_run`: editing `arcform.yaml` (changing `manifest_sha256`) or a referenced SQL model file after `arc run` succeeds produces a stale-edit error (Review Focus #4).
5. `resolve_report_matches_identically_over_duckdb_and_parquet_results`: exports tables to `.results/*.parquet` + `run_summary_from_contract`, resolves via `TableSource::ParquetResults`, and asserts `ResolvedReport` equals `TableSource::Database` resolution.
6. `check_report_warns_on_severity_error_guard_and_reports_broken_chart`: verifies warning diagnostic when `<!-- guard: ... -->` targets a `severity: error` check, and error diagnostics for missing column/table/measure/chart.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test --test report_resolve` (in `arcform`)
Expected: FAIL (missing `report_resolve`).

- [ ] **Step 3: Implement `arcform/src/report_resolve.rs` and exports in `arcform/src/spec.rs`**

- Open DuckDB read-only (attaching or `open_with_flags(READ_ONLY)`) for `TableSource::Database`, or an in-memory DuckDB reading `read_parquet('<results_dir>/<parquet_name>')` for `TableSource::ParquetResults` (never executing user SQL from the report; table and column identifiers quoted cleanly).
- Check `contract.run.outcome == "success"` and verify `manifest_sha256` + referenced SQL step file mtimes against `contract.run.started_at` (for `Database` mode) before resolving.
- Implement value formatting, inline table materialisation with `numeric_columns` flags, guard verdict lookup from `contract.steps`, and `check_report` / `check_report_markdown`.

- [ ] **Step 4: Run tests and lints**

Run: `cargo fmt --check && cargo clippy --all-targets && cargo test --test report_resolve` (in `arcform`)
Expected: PASS.

- [ ] **Step 5: Commit**

Commit message: `Add bound report validator, resolver and pre-Trust run summary`

---

### Task 3: `arc report write`, `arc report check`, and MCP tools in `arcform`

**Files:**
- Modify: `arcform/src/report.rs`
- Modify: `arcform/src/cli.rs` (`ReportCmd::Write`, add `ReportCmd::Check`)
- Modify: `arcform/src/mcp/hero.rs`, `arcform/src/mcp/mod.rs` (update `report_write`, add `report_check`)
- Modify: `arcform/tests/report.rs`

**Interfaces:**
- Consumes: Task 1's `report_path`; Task 2's `check_report`, `check_report_markdown`, `ReportCheckResult`; `crate::protocol_files::replace_file_with_history`.
- Produces:
  - CLI: `arc report write [--dir <dir>] [--file <path> | --prose <text>]` (falls back to stdin when neither `--file` nor `--prose` is given; drops `--run`), `arc report check [--dir <dir>]`.
  - MCP: `report_write { prose, dir? }` (keeps the `prose` parameter name, drops `run`), `report_check { dir? }`.

- [ ] **Step 1: Update and add failing tests in `arcform/tests/report.rs`**

Cover:
1. `report_write_writes_pure_bound_markdown_with_history`: writes to `report.md` (and custom `report: reports/brief.md`), records history, appends no `## How this was derived` / `## Charts` / `## Run`, accepts `--file`, `--prose` and stdin.
2. `report_write_refuses_syntax_and_binding_errors_but_allows_failed_guard_with_warning`: bad `{{ tables.missing.col }}` refuses write (file unchanged) with line-numbered diagnostics; failing `severity: warn` guard writes the file and reports the guard warning.
3. `report_check_cli_exits_zero_on_valid_and_nonzero_on_failed_guard_or_error`: tests `arc report check --dir <dir>` exit codes and stderr/stdout summaries.
4. `mcp_report_write_and_report_check_roundtrip`: tests `report_write` and `report_check` through `arc mcp` JSON-RPC dispatch.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test --test report` (in `arcform`)
Expected: FAIL against old snapshot writer and missing `ReportCmd::Check`.

- [ ] **Step 3: Implement updated `arcform/src/report.rs`, CLI and MCP handlers**

- Rewrite `write_report(dir, markdown, history)` in `arcform/src/report.rs` to validate via `check_report_markdown`, refuse on syntax/binding errors (separating hard errors from failed-guard warnings), resolve target path via `manifest.report` (creating parent folder inside `dir` if needed after `resolves_inside`), and write via `replace_file_with_history`.
- Update `ReportCmd` in `arcform/src/cli.rs` (drop `--run`, add `--file` and `--prose` alongside stdin fallback, add `Check { #[arg(long, default_value = ".")] dir: PathBuf }`).
- Update `report_write` and register `report_check` in `arcform/src/mcp/hero.rs` and `arcform/src/mcp/mod.rs`.

- [ ] **Step 4: Run full affected `arcform` test suite**

Run: `cargo fmt --check && cargo clippy --all-targets && cargo test --test report --test mcp_stdout --test spec_contract` (in `arcform`)
Expected: PASS.

- [ ] **Step 5: Commit**

Commit message: `Switch arc report write to bound reports and add arc report check`

---

### Task 4: Update `arcform`'s bundled `presenting-findings` skill and architecture docs

**Files:**
- Modify: `arcform/skills/presenting-findings/SKILL.md`
- Modify: `arcform/skills/presenting-findings/references/` (any report reference file present)
- Modify: `arcform/docs/ARCHITECTURE.md`

**Interfaces:**
- Consumes: Task 1 to 3 syntax, CLI and MCP contracts.
- Produces: Updated analyst skill teaching bound `report.md` authoring (frontmatter, `{{ measures.* }}`, `{{ tables.* }}`, `{{ table(...) }}`, inline `![Caption](charts/<name>.yaml)`, `<!-- guard: <check> -->` ... `<!-- /guard -->` backed by `severity: warn` checks, and `arc report check` / `report_check`).

- [ ] **Step 1: Check existing skill tests**

Run: `cargo test skills` (in `arcform`) to see what skill validation tests check (frontmatter, line limits, tool names).

- [ ] **Step 2: Update `skills/presenting-findings/SKILL.md`, references and `docs/ARCHITECTURE.md`**

- Teach agents to bind every number, date and ranked name to Protocol `measure:` steps or tables, place `![Caption](charts/<name>.yaml)` inline beside the prose, attach `<!-- guard: <check> -->` ... `<!-- /guard -->` around qualitative claims with `severity: warn` checks, and verify with `report_check` / `arc report check`.
- Document the bound report format, manifest `report:` field, `arc::spec` exports and CLI/MCP verbs in `arcform/docs/ARCHITECTURE.md`.

- [ ] **Step 3: Run `arcform` full test and lint gate**

Run: `cargo fmt --check && cargo clippy --all-targets && cargo test` (in `arcform`)
Expected: PASS (ready for `arcform` PR and merge; record the merged commit SHA for Task 5).

- [ ] **Step 4: Commit**

Commit message: `Teach presenting-findings skill and docs the bound report format`

---

## Phase B: `brightfield` (Typst Renderer, `export-pdf`, Report Node/Preview, Publish Tab, Share)

### Task 5: Bump pinned `arc` rev and upgrade `brightfield-report` for bound reports

**Files:**
- Modify: `Cargo.toml`, `Cargo.lock` (bump `arc` git rev to the merged Phase A commit)
- Modify: `crates/brightfield-report/Cargo.toml` (keep `brightfield-report` decoupled from DuckDB and `arc` by defining plain owned structs in `brightfield-report` mirroring `ResolvedReport`, so `brightfield-report` stays pure Typst with zero DuckDB dependency)
- Modify: `crates/brightfield-report/src/lib.rs`, `crates/brightfield-report/src/markdown.rs`

**Interfaces:**
- Consumes: `typst`, `typst-pdf`, `typst-render`, `pulldown-cmark`.
- Produces (from `brightfield-report`):
  - Drops `ListedChart`, `listed_charts`, `ReportedRun`, `reported_run`.
  - `pub struct GuardNotice { pub name: String, pub risk: String, pub rows_returned: Option<u64>, pub not_run: bool }`
  - `pub struct BoundTable { pub name: String, pub columns: Vec<String>, pub numeric_columns: Vec<bool>, pub rows: Vec<Vec<String>>, pub total_rows: usize, pub truncated: bool }`
  - `pub enum ReportSegment { Markdown(String), Table(BoundTable), Chart { path: String, caption: String }, Guarded { failed: Vec<GuardNotice>, children: Vec<ReportSegment> } }`
  - `pub struct ProvenanceStep { pub name: String, pub description: Option<String>, pub state: String, pub made: Vec<String> }`
  - `pub struct ProvenanceAsset { pub id: String, pub hash: Option<String> }`
  - `pub struct Provenance { pub run_id: String, pub finished: Option<String>, pub outcome: String, pub steps: Vec<ProvenanceStep>, pub assets: Vec<ProvenanceAsset> }`
  - `pub struct ReportInput<'a> { pub segments: &'a [ReportSegment], pub charts: &'a [ChartImage], pub banner: Option<&'a str>, pub title: Option<&'a str>, pub subtitle: Option<&'a str>, pub provenance: Option<&'a Provenance> }`
  - `pub fn to_typst(input: &ReportInput) -> String;`
  - `pub fn compile_pdf(input: &ReportInput) -> Result<Vec<u8>, String>;`
  - `pub fn preview_pages(input: &ReportInput, ppi: f32) -> Result<Vec<Vec<u8>>, String>;`

- [ ] **Step 1: Bump `arc` rev in `Cargo.toml` and `Cargo.lock` and write failing `brightfield-report` tests**

Add unit tests in `crates/brightfield-report/src/lib.rs` / `markdown.rs`:
1. `renders_inline_charts_tables_failed_guard_callout_and_provenance`: compiles PDF and preview PNGs from `ReportSegment::Markdown`, `ReportSegment::Chart`, `ReportSegment::Table` (including 7-column 8pt and 10-column landscape tables, plus truncation caption), `ReportSegment::Guarded` (both passing and failed), and `Provenance`.
2. `escapes_hostile_typst_and_markdown_characters_in_bound_data`: feeds `#set text(fill: red)`, `[bracket]`, `$math$`, `\`, `*bold*`, `|pipe|` and newlines through `title`, `BoundTable` cells, `GuardNotice::risk` and `ProvenanceStep::description`, asserting `compile_pdf` succeeds cleanly and Typst source contains no unescaped function calls (Review Focus #1).
3. `non_yaml_markdown_images_keep_plain_alt_text`: `![Logo](assets/logo.png)` in `ReportSegment::Markdown` renders its plain alt text without failing offline compilation.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p brightfield-report`
Expected: FAIL against old `ReportInput` signature.

- [ ] **Step 3: Implement `ReportSegment`, guard callout Typst macro, bound table emitter and provenance appendix in `brightfield-report`**

- Add a `#let bf-guard-failed(header, body)` Typst helper (left amber/red border, light tint fill, `breakable: true`, bold header naming check, row count and `risk:` line).
- Emit inline charts using existing `#bf-chart` (keeping 70% shrink-to-fit before page break), inline `BoundTable` using existing table alignment / 7-col 8pt / 10-col landscape rules, and optional `## How this was derived` + `## Run` appendix from `Provenance`.
- Remove legacy `listed_charts`, `reported_run`, `CHARTS_HEADING` / `RUN_HEADING` parsers.

- [ ] **Step 4: Run checks**

Run: `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo test -p brightfield-report`
Expected: PASS.

- [ ] **Step 5: Commit and verify comment citations**

Commit message: `Render bound report segments, guard callouts and provenance in brightfield-report`
Run: `cargo xtask ci --step comment-citations`

---

### Task 6: Rewrite headless `brightfield export-pdf` and migrate CO2 fixture

**Files:**
- Modify: `crates/brightfield-shell/src/export.rs`
- Modify: `crates/brightfield-shell/src/protocol_panels.rs` (load/compose `charts/*.yaml`, `dashboards/*.yaml` and `panels/*.yaml` referenced by a report)
- Modify: `tests/fixtures/agent-protocols/co2-per-capita/` (`arcform.yaml`, add `measures/co2_headline.sql`, add `checks/every_g7_below_1990.sql`, migrate `report.md` to bound syntax)
- Modify: `crates/brightfield-shell/tests/export_pdf.rs`

**Interfaces:**
- Consumes: `arc::spec::{report_path, resolve_report, TableSource, ResolvedReport}`; Task 5's `brightfield_report::{ReportInput, ReportSegment, compile_pdf, preview_pages}`.
- Produces (in `crates/brightfield-shell/src/export.rs`):
  - `Export::Pdf { dir: PathBuf, out: Option<PathBuf>, allow_failed_guards: bool }`
  - `pub struct PreparedReport { pub input_owned: OwnedReportInput, pub failed_guards: Vec<GuardNotice>, pub report_file: PathBuf }` (with `pub fn input(&self) -> ReportInput<'_>`)
  - `pub fn prepare_report(dir: &Path, confined: bool) -> Result<PreparedReport, Vec<String>>;`
  - `pub fn export_pdf_to(dir: &Path, out: &Path, allow_failed_guards: bool, confined: bool) -> Result<(), Vec<String>>;`

- [ ] **Step 1: Migrate CO2 fixture and write failing integration tests in `crates/brightfield-shell/tests/export_pdf.rs`**

Cover:
1. `bound_co2_report_updates_prose_and_charts_after_data_change_without_editing_report`: runs migrated CO2 fixture, mutates the CSV so rankings swap and values change, re-runs `arc`, runs `export-pdf`, and asserts the rendered Typst/PDF carries the new country order and numbers with zero edits to `report.md`.
2. `failed_guard_blocks_export_pdf_unless_allowed`: mutates CO2 CSV so Japan exceeds its 1990 value, re-runs `arc` (succeeds with `severity: warn`), verifies `export-pdf` exits non-zero naming `every_g7_below_1990` and its `risk:` line, and verifies `export-pdf --allow-failed-guards` exits 0 with the callout and top banner.
3. `failed_run_and_edited_step_refuse_export_pdf`: breaks an upstream SQL step (or edits a SQL file after a green run) and asserts `export-pdf` exits non-zero refusing to render stale tables (Review Focus #4).
4. `custom_manifest_report_path_and_frontmatter_title`: tests `report: reports/co2-brief.md` with YAML `title:` and `subtitle:`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p brightfield-shell --test export_pdf`
Expected: FAIL.

- [ ] **Step 3: Implement `prepare_report`, `--allow-failed-guards` flag, and `protocol_panels` chart loading**

- Parse `--allow-failed-guards` in `parse_export` for `export-pdf`.
- Update `prepare_report` to locate the report via `arc::spec::report_path`, pick `TableSource::ParquetResults` when `confined` (or when no `.duckdb` exists and `.results/run-summary.json` is present) else `TableSource::Database`, call `arc::spec::resolve_report`, render each unique `ResolvedChart` PNG via `render_export` at `PDF_CHART_SCALE` (stripping top-level `title:` so the caption appears once), and map `ResolvedReport` to `brightfield-report` segments + `Provenance`.
- Remove legacy `stale_tables` / `is_no_such_run` / hardcoded `REPORT_FILE` code from `export.rs`.

- [ ] **Step 4: Run checks**

Run: `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo test -p brightfield-shell --test export_pdf`
Expected: PASS.

- [ ] **Step 5: Commit and verify comment citations**

Commit message: `Render bound reports in export-pdf and gate on failed guards`
Run: `cargo xtask ci --step comment-citations`

---

### Task 7: Report node in `ProtocolGraph` and Brightfield's spine

**Files:**
- Create: `crates/brightfield-protocol/src/report_file.rs`
- Modify: `crates/brightfield-protocol/src/graph.rs` (add `AssetKind::Report`), `crates/brightfield-protocol/src/lib.rs`
- Modify: `crates/brightfield-shell/src/protocol.rs` (spine row, badge/icon, graph chip, picking opens `CanvasHolds::Report`)
- Test: `crates/brightfield-protocol/src/report_file.rs`, `crates/brightfield-shell/tests/report_node.rs`

**Interfaces:**
- Consumes: `arc::spec::{report_path, parse_report, report_dependencies}`.
- Produces:
  - `AssetKind::Report` in `brightfield-protocol`
  - `pub fn report_node_id(proto: &str, stem: &str) -> String` (`report.<proto>.<stem>`)
  - `pub fn attach_report_node(graph: &mut ProtocolGraph, dir: &Path, proto: &str)` (adds the Report node with frontmatter `title` or filename stem as label and edges from each referenced chart, dashboard, table, measure and check step; degrades gracefully with a node badge if the report file has a parse error so the Protocol still opens)

- [ ] **Step 1: Write failing tests in `crates/brightfield-protocol/src/report_file.rs` and `crates/brightfield-shell/tests/report_node.rs`**

Cover:
1. `attach_report_node_adds_edges_from_tables_charts_measures_and_checks`: verifies node id `report.<proto>.<stem>`, frontmatter title override, and upstream edges from every dependency.
2. `protocol_without_report_adds_no_report_node`: verifies unchanged graph when no report exists.
3. `protocol_with_custom_report_path_shows_report_row_in_spine`: opens a Protocol with `report: reports/brief.md` and verifies the spine lists the Report row and graph draws it.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p brightfield-protocol report_file && cargo test -p brightfield-shell --test report_node`
Expected: FAIL.

- [ ] **Step 3: Implement `AssetKind::Report`, `report_file.rs` and spine/graph integration**

- Add `AssetKind::Report` (`is_tabular() == false`), handle it exhaustively across graph layout, spine rendering and inspector summary.
- Call `attach_report_node` wherever `ProtocolGraph` attaches `charts/` and `dashboards/` files on Protocol open and refresh.

- [ ] **Step 4: Run checks**

Run: `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo test -p brightfield-protocol && cargo test -p brightfield-shell --test report_node`
Expected: PASS.

- [ ] **Step 5: Commit and verify comment citations**

Commit message: `Add Report node and upstream edges to Protocol graph and spine`
Run: `cargo xtask ci --step comment-citations`

---

### Task 8: Read-only Report preview canvas (`CanvasHolds::Report`) in Brightfield

**Files:**
- Create: `crates/brightfield-shell/src/report_view.rs`
- Modify: `crates/brightfield-shell/src/window.rs` (add `CanvasHolds::Report { node: AssetId }`, worker polling, file-watcher & run-completion reload triggers)
- Modify: `crates/brightfield-shell/src/canvas.rs` (draw Report canvas branch)
- Modify: `crates/brightfield-shell/src/protocol.rs` (picking a Report node sets `CanvasHolds::Report { node }`)
- Test: `crates/brightfield-shell/tests/report_view.rs`

**Interfaces:**
- Consumes: Task 6's `prepare_report`; `brightfield_report::preview_pages`; Task 7's `AssetKind::Report`.
- Produces:
  - `CanvasHolds::Report { node: AssetId }`
  - `pub struct ReportPreviewWorker` (single-slot background worker matching `ShelfWorker`'s latest-request-wins pattern, returning rendered page RGBA textures, page count, failed-guard summary, or structured error/unrun/failed-run state)
  - `pub fn draw_report_canvas(...)` (slim header bar with *Export report as PDF*, *Reveal file*, `Page X of Y`, zoom/fit-width; failed-guard banner when any guard failed; failed-run / unrun empty state with *Run Protocol*; scrollable vertical stack of A4 page images)

- [ ] **Step 1: Write failing tests in `crates/brightfield-shell/tests/report_view.rs`**

Cover:
1. `selecting_report_node_renders_preview_pages_on_worker`: opens bound CO2 Protocol, picks the Report node, steps frames until worker lands, asserts page textures exist and page counter reads `Page 1 of N`.
2. `failed_guard_shows_inline_banner_in_report_preview`: opens Protocol with a failed `severity: warn` guard, asserts preview renders pages and displays the failed-guard banner naming the check and `risk:` line.
3. `failed_or_unrun_protocol_shows_status_panel_with_run_action`: opens an unrun Protocol and a failed-run Protocol, asserts no stale pages render and the status panel exposes the *Run Protocol* action.
4. `editing_report_or_rerunning_protocol_refreshes_preview`: edits `report.md` on disk (and triggers a Protocol re-run), asserts worker re-renders updated pages automatically.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p brightfield-shell --test report_view`
Expected: FAIL.

- [ ] **Step 3: Implement `report_view.rs`, `CanvasHolds::Report`, worker polling and canvas rendering**

- Keep GPU chart capture and Typst `preview_pages` off the UI thread (or run chart capture on the existing offscreen wgpu helper and Typst layout/render on the worker thread with chart PNG caching keyed by `(chart_path, chart_hash, run_id)` so UI frames never stall).
- Wire `CanvasHolds::Report` through `move_to_node`, places/tabs (`<title> · Report`), file-watcher reloads and post-run refreshes.

- [ ] **Step 4: Run checks**

Run: `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo test -p brightfield-shell --test report_view`
Expected: PASS.

- [ ] **Step 5: Commit and verify comment citations**

Commit message: `Add read-only Report preview canvas with worker-rendered pages`
Run: `cargo xtask ci --step comment-citations`

---

### Task 9: *Export report as PDF* on Publish tab and interactive failed-guard confirmation

**Files:**
- Modify: `crates/brightfield-keys/src/lib.rs` (register `export-report-pdf` verb with `VerbStatus::Built`)
- Modify: `crates/brightfield-keys/src/ribbon.rs` (add `entry("export-report-pdf", "file-type-pdf")` or matching Tabler icon to `PUBLISH`)
- Modify: `crates/brightfield-shell/src/window.rs`, `crates/brightfield-shell/src/report_view.rs` (command condition, save dialog, failed-guard confirmation dialog)
- Modify: `docs/ribbon.md`
- Test: `crates/brightfield-keys/src/ribbon.rs`, `crates/brightfield-shell/tests/report_view.rs`

**Interfaces:**
- Consumes: Task 6's `prepare_report`, `export_pdf_to`; Task 8's `ReportPreviewWorker` / header bar.
- Produces:
  - Verb `export-report-pdf` on `Stage::Publish` and in the command palette, guarded by `Condition::ReportToExport`:
    - No report file: *"This Protocol has no report file."*
    - Protocol not run (and no shipped `.results/`): *"Run the Protocol before exporting its report."*
    - Latest run failed: *"Fix the failed run before exporting its report."*

- [ ] **Step 1: Write failing tests in `crates/brightfield-keys` and `crates/brightfield-shell/tests/report_view.rs`**

Cover:
1. `export_report_pdf_is_registered_on_publish_tab`: verifies `stage_of("export-report-pdf") == Some(Stage::Publish)` and passes `the_ribbon_lists_only_built_commands`.
2. `export_report_pdf_refusal_messages_match_protocol_state`: asserts each of the three greyed-out refusal sentences when the Protocol has no report, has not run, or failed its last run.
3. `export_report_pdf_with_failed_guard_prompts_confirmation_before_writing`: invokes `export-report-pdf` on a Protocol with a failed `severity: warn` guard, verifies confirmation state names the failed check and `risk:` line, confirming writes the flagged PDF and cancelling writes nothing.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p brightfield-keys && cargo test -p brightfield-shell --test report_view`
Expected: FAIL.

- [ ] **Step 3: Implement verb, ribbon entry, refusal condition and save/confirmation flow**

- Wire both the Publish tab entry and the Report header bar button to the single `export-report-pdf` command path.
- Update `docs/ribbon.md` with the new Publish-tab entry and refusal strings.

- [ ] **Step 4: Run checks**

Run: `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo test -p brightfield-keys && cargo test -p brightfield-shell --test report_view`
Expected: PASS.

- [ ] **Step 5: Commit and verify comment citations**

Commit message: `Add Export report as PDF command on Publish tab with guard confirmation`
Run: `cargo xtask ci --step comment-citations`

---

### Task 10: Share archive (`write_archive`) and pre-Trust bound report preview

**Files:**
- Modify: `crates/brightfield-shell/src/share_protocol.rs`
- Modify: `docs/share.md`
- Create: `docs/bound-reports.md` (and add one line to `CLAUDE.md` pointing at it)
- Test: `crates/brightfield-shell/tests/share_protocol.rs`

**Interfaces:**
- Consumes: `arc::spec::{report_path, parse_report, report_dependencies, run_summary_from_contract}`; Task 6's `prepare_report(dir, /*confined=*/true)`; Task 8's `CanvasHolds::Report`.
- Produces:
  - `write_archive` allow-list includes the configured report path (`report:` or `report.md`), `charts/`, `dashboards/`, `panels/`, `.results/<table_parquet>` for every table in `report_dependencies` (deduplicated with chart/panel tables), and `.results/run-summary.json` (no host paths, no env vars).

- [ ] **Step 1: Write failing tests in `crates/brightfield-shell/tests/share_protocol.rs`**

Cover:
1. `share_archive_packs_configured_report_report_tables_and_run_summary`: builds a Protocol with custom `report: reports/brief.md` referencing a table that no chart reads, runs `write_archive`, inspects the `.zip` entries to confirm `reports/brief.md`, `charts/`, that table's `.results/*.parquet`, and `.results/run-summary.json` (asserting the JSON contains no home/temp directory paths).
2. `opening_shared_zip_before_trust_previews_bound_report_without_duckdb`: extracts the `.zip` into a fresh directory with no `.duckdb` file, opens it untrusted in Brightfield (and calls `prepare_report(..., confined=true)`), asserts the bound report previews cleanly with resolved values, inline charts, guard status and provenance with zero SQL execution (Review Focus #5).

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p brightfield-shell --test share_protocol`
Expected: FAIL.

- [ ] **Step 3: Implement `share_protocol.rs` archive additions and fold docs**

- Replace hardcoded `REPORT_FILE` in `share_protocol.rs` with `arc::spec::report_path`; add `charts/` and `dashboards/` to the allow-list; union `report_dependencies.tables` into the `.results/` Parquet export set; write `.results/run-summary.json` from `run_summary_from_contract`.
- Update `docs/share.md`, write `docs/bound-reports.md` recording the shipped design and rulings, and add its one-line index entry to `CLAUDE.md`.

- [ ] **Step 4: Run Brightfield gate checks and touched end-to-end tests**

Run: `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo test -p brightfield-report && cargo test -p brightfield-keys && cargo test -p brightfield-protocol && cargo test -p brightfield-shell --test export_pdf --test report_node --test report_view --test share_protocol`
Expected: PASS.

- [ ] **Step 5: Commit and verify comment citations**

Commit message: `Pack bound reports and pre-Trust run summaries in Share archives`
Run: `cargo xtask ci --step comment-citations`

---

## Task Dependency Graph and Verification Cost

- **Phase A (`arcform`):** `Task 1 -> Task 2 -> Task 3 -> Task 4` (each task runs focused `cargo test --test <target>` in seconds; Task 4 runs `arcform`'s full `cargo test`, ~1 to 2 minutes).
- **Phase B (`brightfield`):** `Task 4 (merged in arcform) -> Task 5 -> Task 6 -> {Task 7, Task 10}` and `Task 7 -> Task 8 -> Task 9` (Tasks 5 to 9 each run focused crate/target tests in seconds to ~1 minute; full `cargo xtask gate <pr>` runs on the Mac Studio lane at PR time).
