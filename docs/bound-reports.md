# Bound Protocol reports

A Protocol's bound report (`report.md`, or a custom relative path configured by `report:` in `arcform.yaml`) binds narrative prose directly to the Protocol's own `measure:` steps, materialised tables, `check:` guards, and charts so every re-run updates all figures, tables, charts, guard verdicts, and provenance automatically. Read this before changing bound-report parsing or resolution integration, `brightfield-report`, headless `export-pdf`, the Report node and canvas preview (`report_view`), Publish tab PDF export, or Share archive report packaging.

## Why bound reports

Re-running a Protocol on new data rebuilds every table and redraws every chart. Previously, static Markdown reports baked numbers and provenance sections into the prose once, leaving narrative figures stale whenever data changed. Binding report slots, inline tables, chart embeds, and narrative premise checks to the Protocol run keeps prose, numbers, charts, and provenance in lockstep without embedding arbitrary queries outside `arcform.yaml`.

## Manifest configuration and file discovery

An optional top-level `report:` field in `arcform.yaml` sets the report file path relative to the Protocol directory:

```yaml
name: co2_per_capita
report: reports/co2-brief.md   # optional; defaults to "report.md" when omitted
```

- **Default discovery:** When `report:` is omitted, `arc::spec::report_path` looks for `report.md` at the Protocol root and returns `Ok(None)` when absent.
- **Configured path and containment:** Both `arcform` manifest validation and `arc::spec::report_path` normalise the relative path and check `resolves_inside` (refusing leading `/`, `\`, `..`, symlink escapes, and symlink loops). If `report:` is explicitly configured and the file is missing or unreadable, `report_path` returns an error rather than `Ok(None)`.

## Report Markdown syntax

A bound report is UTF-8 Markdown with optional YAML frontmatter and four lightweight extensions. Literal `{{ ... }}` inside fenced code blocks or inline code spans is left untouched.

### YAML frontmatter

An optional `---`-delimited YAML block at byte 0 supports three keys:

- `title` (optional string): Overrides the PDF document title, top heading, and Brightfield Report node label. When omitted, the PDF document title and preview heading fall back to the first heading in `README.md` then the Protocol manifest `name`, while the Brightfield Report node label falls back to the report filename stem.
- `subtitle` (optional string): Rendered beneath the title. When omitted, Brightfield defaults to `Run finished <date>` from the latest run's completion date.
- `provenance` (optional bool, default `true`): Controls whether Brightfield appends the render-time *How this was derived* and *Run* sections.
- Unknown frontmatter keys are ignored with a validation warning from `arc report check`.

### Inline value bindings

Prose headings, paragraphs, list items, blockquotes, and Markdown table cells support `{{ <ref> [| <format>] }}` value slots:

| Reference form | What it reads |
|---|---|
| `{{ measures.<step>.<column> }}` | Recorded numeric value from the latest run's `measure:` step |
| `{{ tables.<table>[<index>].<column> }}` | Column from zero-based row `<index>` (negative indices such as `[-1]` count from the end) |
| `{{ tables.<table>.<column> }}` | Single-row shorthand, valid only when `<table>` holds exactly 1 row |
| `{{ tables.<table>[<key_col>="<value>"].<column> }}` | Key match (string literals, unquoted integers, or booleans); valid only when exactly 1 row matches |
| `{{ run.id }}`, `{{ run.finished_date }}`, `{{ run.finished_at }}`, `{{ run.outcome }}` | Metadata from the latest run |

Optional `| <format>` pipes cover numeric fixed formats (`,.0f`, `,.1f`, `,.2f`, `.1f`, `.2f`, `+.1f`, `+.2f`), ratios as percentages (`.0%`, `.1%`, `+.1%`), already-percentage values (`.1pp`, `+.1pp` without multiplying by 100), rounded comma-separated integers (`int`), and dates (`date`, `iso`, `year`). When no pipe is given, integers omit `.0`, floats trim trailing zeros up to 4 decimal places, and strings/dates print as stored. SQL `NULL` in a value binding is an error unless `| default("<text>")` is supplied.

### Inline table bindings

A standalone paragraph holding `{{ table("<table_name>" [, cols="a,b,c"] [, limit=N]) }}` expands to a Typst table drawn from `<table_name>`. It defaults to `limit=50` rows and appends a small muted medium-weight truncation caption (`Showing first N of M rows from <table>.`) when truncated, using `brightfield-report`'s table layout rules (9pt default, 8pt from 7 columns, right-aligned numeric columns, repeated headers across page breaks, and a dedicated landscape page from 10 columns at the top level of the report).

### Inline chart embeds

Standard Markdown image syntax embeds relative `.yaml` specs inside the Protocol folder:

```markdown
![Change in per-capita CO2, 1990 to latest](charts/co2_per_capita_change_pct.yaml)
```

Recognised paths live under `charts/<name>.yaml`, `dashboards/<name>.yaml`, and legacy `panels/<name>.yaml` (validated via `protocol_panels::validate_report_chart_rel` and `resolves_inside`). Non-empty Markdown alt text becomes the caption; empty alt text (`![](charts/foo.yaml)`) falls back to the spec's `title:` field, then the filename stem. Non-`.yaml` image links render as plain alt text without loading local raster files or fetching from the network. A chart referenced multiple times is rendered once and reused.

### Narrative premise guards

Qualitative claims can attach one or more Protocol `check:` steps using explicit paired HTML comment markers:

```markdown
<!-- guard: every_g7_below_1990 -->
Every G7 country emits less CO2 per person than it did in 1990.
<!-- /guard -->
```

- Opening `<!-- guard: <check>[, <check2>, ...] -->` and closing `<!-- /guard -->` tags are matched by stack, supporting nesting; unmatched tags are parse errors with line numbers.
- Every named check must refer to a `check:` step in `arcform.yaml` (preferring `severity: warn`, since `severity: error` already halts a run before rendering and triggers a warning in `arc report check`).
- When all named checks pass, the guarded prose renders normally. When any check fails or did not run in the latest run, the prose still renders with updated bound values inside a styled **Premise failed** callout box naming the check, violating row count (or `not run`), and the check's `risk:` sentence.

### Failed-run and stale-edit policy

- **Non-green run:** If the latest run's `outcome` is not `"success"`, `arc::spec::resolve_report` fails with `ReportRunNotGreen` naming the failed step and reason rather than stamping a new date onto partial results.
- **Edited step or manifest:** If a manifest or SQL step (`sql:`, `check:`, `measure:`) changed after the latest run, `resolve_report` returns `ReportStale`. Both Brightfield's Report view and headless `export-pdf` refuse to render stale results and prompt or require a fresh run.

## Architecture across crates

- **`arcform` (`arc::spec`):** Owns `report_path`, `parse_report`, `report_dependencies`, `check_report`, `resolve_report`, `run_summary`, and the `arc report check` and `arc report write` CLI/MCP tools. `TableSource` resolves against either `TableSource::Database(db_path)` (read-only DuckDB) or `TableSource::ParquetResults { results_dir, summary }` (in-memory DuckDB over `.results/*.parquet` plus `.results/run-summary.json` with zero Protocol SQL executed).
- **`brightfield-report`:** Turns resolved `ReportSegment` values, rendered `ChartImage` PNGs, optional top notice `banner`, `title`/`subtitle`, and `Provenance` into Typst source (`to_typst`) and compiles offline using bundled Inter and JetBrains Mono fonts (`compile_pdf`, `preview_pages`). All report prose, frontmatter, table cells, `risk:` lines, and provenance text pass through `markdown::escape_markup` (or `markdown::string_literal` where quoted) so data cannot inject Typst markup.
- **`brightfield-protocol` (`report_file::attach_report_node`):** Discovers the configured report via `arc::spec::report_path`, attaches an `AssetKind::Report` node (`report.<protocol>.<stem>`) labelled by frontmatter `title` (or filename stem), and wires deduplicated incoming edges from tables, charts, dashboards, panels, `measure:` steps, and `check:` steps returned by `report_dependencies`. Parse or missing-file errors degrade the Report node with `node.issue` populated while still opening the Protocol.
- **Headless `brightfield export-pdf` (`crates/brightfield-shell/src/export.rs`):** Resolves the bound report, renders each embedded chart/dashboard/panel offscreen on the GPU at `PDF_CHART_SCALE` (3.0x), and compiles the PDF. Exits non-zero on missing report, unrun/failed/stale Protocol, unresolved bindings, broken charts, missing GPU, or any failed/unrun guard check (printing each check name, row count, and `risk:` line to stderr). Passing `--allow-failed-guards` writes the PDF with a page-1 summary notice banner and inline **Premise failed** callouts. When `.duckdb` is absent and `.results/run-summary.json` is present (or when `confined = true`), `prepare_report_classified` resolves from `.results/` without touching DuckDB.
- **Window Report node and preview (`crates/brightfield-shell/src/report_view.rs`):** Selecting the Report node in the spine, graph, places, or Quick Open enters `CanvasHolds::Report { node }`. `ReportPreviewWorker` prepares the report, captures missing chart PNGs on the GPU (reused via `ReportChartCache` keyed by directory, path, content SHA-256 including resolved dashboard charts, `run_id`, and `confined`), and rasterises A4 pages via `brightfield_report::preview_pages` off the UI thread. The canvas draws a header bar (*Export report as PDF*, *Reveal file*, optional *All panels* when `panels/` exists, page counter, `-`/Fit/`+` zoom controls), a top warning callout when guards fail, a status panel with *Run Protocol* when unrun/failed/stale, and refreshes automatically on file-watcher changes or run completions.
- **Publish tab export (`crates/brightfield-shell/src/window/export.rs`):** `export-report-pdf` (*Export report as PDF*) sits on the `Publish` ribbon tab alongside `share-protocol`, sharing one cached readiness predicate (`Condition::ReportToExport`) across the ribbon, command palette, menus, and Report header bar. Invoking it opens a save dialog defaulting to `<report-stem>.pdf` and runs preparation and Typst compilation on `ReportExportWorker`; if any guard failed or did not run, `Overlay::ExportReportConfirm` lists the affected checks and requires explicit confirmation (*Export flagged PDF*) before writing the file. Both prepare and write workers re-check `cancelled.load(Ordering::Acquire)` right after `compile_pdf` and before writing bytes to disk so a cancelled export never leaves an output file behind.
- **Pre-Trust Share packaging (`crates/brightfield-shell/src/share_protocol.rs`):** `write_archive` includes `arc::spec::report_path` (supporting custom relative paths such as `reports/brief.md`), `charts/`, `dashboards/`, `panels/`, all manifest `sql:`/`check:`/`measure:` SQL files, `.results/*.parquet` for the deduplicated union of panel, chart, dashboard, and `report_dependencies.tables`, and `.results/run-summary.json` generated by `arc::spec::run_summary` (with local host paths scrubbed). Unpacking and opening a shared `.zip` before Trust opens the Protocol restricted and previews the bound report cleanly from `.results/` with zero SQL execution.

## Design rulings

- **SQL `NULL` in an inline value binding is an error unless `| default("<text>")` is given.** A missing headline metric must not silently turn into blank space or `"null"` in prose.
- **Inline `{{ table(...) }}` defaults to `limit=50` rows.** Truncated tables append an explicit row-count caption so an unbounded query cannot accidentally produce a hundred-page PDF.
- **Explicit paired guard comments only.** Requiring `<!-- guard: ... -->` ... `<!-- /guard -->` keeps block boundaries and nesting unambiguous without inventing single-paragraph lookahead rules.
- **Plain alt text for non-`.yaml` image links.** Local raster images are not loaded or bundled into Share archives; inline embeds target `charts/`, `dashboards/`, and legacy `panels/` `.yaml` specs.
- **Header controls and the existing Publish tab rather than a fifth contextual ribbon tab.** Page navigation, zoom, and *Reveal file* belong in the Report pane header bar, while *Export report as PDF* joins `share-protocol` on `Publish`.
- **Confirmation modal in the window vs non-zero exit on the CLI.** Headless `export-pdf` refuses failed guards unless `--allow-failed-guards` is passed, so automated scripts never publish broken premises silently; interactively, the confirmation modal names every failing guard before writing a flagged PDF.
- **All SQL remains in `arcform.yaml` steps.** Keeping queries in `arcform.yaml` keeps `arcform.yaml` as the complete computation DAG, feeds *How this was derived*, and preserves Brightfield's pre-Trust safety boundary on shared `.zip` archives. Evaluating inline SQL code blocks inside report Markdown is deferred to a separate future design decision.

## Verification

- `cargo test -p brightfield-report`: frontmatter title/subtitle, inline chart placement and caption fallback, inline bound tables (7-column 8pt and 10-column landscape rules), Typst escaping of hostile strings in bound values and `risk:` lines, failed-guard callout rendering, and render-time provenance appendix.
- `cargo nextest run -p brightfield-shell --test shell -E 'test(/^export_pdf::/) | test(/^report_node::/) | test(/^share_archive::/)'` (and `--test gpu --test-threads 1 report_view::`): live re-run value/chart updates without editing `report.md`, failed-guard CLI refusal and `--allow-failed-guards` flagged PDF, non-green and stale-edit refusals, Report node graph/spine/inspector wiring, worker preview rendering, Publish tab modal flow, Share archive packaging of custom report paths, report-only tables, and `.results/run-summary.json`, and pre-Trust bound report preview with zero SQL execution.
