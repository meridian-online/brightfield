# Bound Protocol Report Design

## Intent and why

A Protocol is reproducible: re-running it on updated data rebuilds every table and redraws every chart. Today's `report.md` breaks that contract. `arc report write` takes prose with numbers baked in by an agent and appends static `## How this was derived`, `## Charts` and `## Run` sections. When the Protocol re-runs on revised data, `brightfield export-pdf` redraws the charts from the new tables and leaves the prose and provenance sections behind, showing only a stale-table warning banner.

This design binds a Protocol's report directly to the Protocol's own tables, measures, checks and charts so that:

- Numbers, dates, ranked entity names, summary tables and charts update automatically on every re-run.
- Qualitative narrative claims can guard themselves with Protocol SQL `check:` steps so that if new data reverses a finding, the report flags the broken premise visibly instead of presenting stale prose as fact.
- Provenance (*How this was derived* and *Run*) is generated fresh at render time from the latest run record rather than stamped once into Markdown.
- An explorer can read the live rendered report inside Brightfield alongside the Protocol's tables, charts and dashboards, and export it to PDF from the window or headlessly.

## Goals, non-goals and anti-goals

### Goals

- **Bound values, tables and inline charts:** Report prose interpolates values from Protocol `measure:` steps and materialized tables, embeds tables inline, and places charts (`charts/<name>.yaml`, `dashboards/<name>.yaml`, and legacy `panels/<name>.yaml`) inline beside the sentences that discuss them.
- **Guarded prose claims:** Narrative blocks attach Protocol `check:` steps (`severity: warn`) with explicit `<!-- guard: <check> -->` ... `<!-- /guard -->` markers. Passing checks render clean prose; failing checks surface the check's `risk:` line and violating row count inline in preview and block a clean headless PDF export by default.
- **Configurable report path and title:** A Protocol defaults to `report.md` at its root, may point to another relative path via `report:` in `arcform.yaml`, and sets its document `title` and `subtitle` in YAML frontmatter.
- **Fresh provenance at render time:** *How this was derived* and *Run* are generated from the current run record when rendering rather than baked into the authored Markdown file.
- **Read-only Report node in Brightfield:** Brightfield adds a Report node to the Protocol graph and spine that previews rendered Typst pages (`preview_pages`) in the window, reloads on file edits or re-runs, and provides *Export report as PDF* in the view and on the Publish tab.
- **Single parser, resolver and updated skills in `arc`:** `arcform` owns parsing, validation (`arc report check`, updated `arc report write`), binding resolution and the updated `presenting-findings` skill and MCP tool descriptions so agents and Brightfield share one report format and Brightfield drops its old snapshot `## Charts` and `## Run` text parsers.
- **Pre-Trust sharing:** Shared `.zip` archives (`Save a copy to share…`) carry everything needed to preview the bound report safely on arrival before Trust, without executing code or SQL.

### Non-goals

- **No in-window report editor or interactive authoring:** Editing stays in the Markdown file on disk (written by an agent or external editor). Interactive authoring and action-oriented report surfaces belong to future Panels work.
- **No inline SQL queries inside the report file (for now):** All queries live in `arcform.yaml` steps (`sql:`, `measure:`, `check:`). Adding Evidence-style inline SQL blocks inside a report file is intentionally deferred to a dedicated future brainstorm on reporting.
- **No conditional/loop templating language (`if`/`else`/`for`) in Markdown:** Re-run changes are expressed through bound data slots and `check:` guards, keeping Markdown readable and avoiding a custom template programming language.
- **No legacy snapshot `report.md` compatibility layer:** Since Brightfield and arcform are in early access with no external users depending on the snapshot format, `arc report write` switches cleanly to pure bound reports, Brightfield drops its legacy `## Charts` and `## Run` parsers, and the CO2 test fixture migrates to the bound format.
- **No local raster image loading (`![Logo](assets/logo.png)`):** Non-`.yaml` Markdown images keep `brightfield-report`'s current behaviour of rendering their plain alt text, with no local image loading or Share archive image bundling in this project.
- **No HTML or resolved-Markdown export target in this project:** Output formats stay focused on Brightfield's in-window preview and offline Typst PDF export.
- **No multiple-reports folder (`reports/*.md`) discovery yet:** A Protocol declares at most one report file (`report.md` by default, or the path configured by `report:` in `arcform.yaml`).

### Anti-goals

- **Silent stale prose or mixed-vintage runs:** Never quietly render a PDF where a guarded narrative premise failed, a binding failed to resolve, or the latest run stopped partway through leaving stale tables behind.
- **Hidden computation outside the Protocol DAG:** Never run unrecorded queries during preview or export that do not appear in `arcform.yaml` and *How this was derived*.
- **Breaking plain Markdown tools:** Report source files must remain readable in GitHub, Obsidian and plain text editors without turning prose into dense tag clutter.
- **Analyst-wince PDF layout:** Never regress the PDF quality bar (clean layout, truthful titles and axes, no overlapping elements, sensible legend placement, readable tables with landscape fallback for wide tables).
- **Network or external-runtime dependence:** Both in-window preview and headless `export-pdf` must run fully offline, including inside the sandboxed Mac App Store build.

## Constraints

- **Two repositories, lockstep rev-pin:** `arcform` owns the manifest schema, report parser/validator/resolver, CLI/MCP verbs (`arc report check`, `arc report write`) and bundled `presenting-findings` skill. `brightfield` embeds `arc` via a rev-pinned git dependency in `Cargo.toml` and owns chart rendering, Typst typesetting (`brightfield-report`), `export-pdf`, the in-window Report node and Share archives. `arcform` work lands first; `brightfield` bumps the pinned `arc` rev and builds on it.
- **Offline Typst pipeline:** `brightfield-report` compiles offline with bundled Inter and JetBrains Mono fonts via `typst` / `typst-pdf` / `typst-render`. Every text character from the report, bound values, `risk:` lines or provenance descriptions must continue to be escaped before entering Typst markup so user or data text cannot inject Typst functions.
- **Pre-Trust safety boundary:** Opening an untrusted Protocol or shared `.zip` archive in Brightfield must never run DuckDB SQL from the archive before the user presses Trust. Reading `.results/*.parquet` and a compact `.results/run-summary.json` is safe before Trust.
- **Charts and dashboards folders:** Brightfield stores saved plots in `charts/<name>.yaml` and composed layouts in `dashboards/<name>.yaml`, keeping `panels/` free for future Panels while still reading older Protocols' `panels/<name>.yaml` files. Inline chart embeds accept `charts/<name>.yaml`, `dashboards/<name>.yaml` and legacy `panels/<name>.yaml`.
- **`arc` measure type rule:** `arc`'s `measure:` steps return one row of numbers only (doubles / SQL `NULL`). Text values (such as ranked country names) and dates therefore come from materialized Protocol tables, not `measure:` steps.

## Approaches considered

Three ways to design the bound report format and evaluation engine were weighed before writing this design:

1. **Approach 1: Protocol-only bindings in plain Markdown, resolved by `arc` (Selected).** Standard YAML frontmatter, `{{ ... }}` value slots reading Protocol `measures` and materialized tables, `{{ table(...) }}` for inline tables, standard Markdown `![Caption](charts/<name>.yaml)` for inline charts, and paired `<!-- guard: <check> -->` ... `<!-- /guard -->` comment markers for `check:` guards. Zero SQL inside the report file; `arc` parses, validates and resolves bindings from the latest run record and materialized tables (DuckDB or `.results/` Parquet).
   - *Why chosen:* Keeps `arcform.yaml` as the single complete DAG of all computation, preserves Brightfield's pre-Trust safety boundary for shared `.zip` archives, degrades cleanly in plain Markdown viewers, and gives `arc` and Brightfield one shared parser/resolver.
   - *Acknowledged trade-off:* Requiring every derived value to exist in a Protocol step may deter users expecting Evidence-style inline SQL blocks inside Markdown; that question is explicitly queued for a later reporting brainstorm.
2. **Approach 2: Evidence-style Markdown with inline `sql` fences + `{{ ... }}` slots (Not selected for now).** Same Markdown surface plus fenced ```` ```sql <name> ```` blocks executed read-only against the Protocol's tables at render time.
   - *Why deferred:* Splits analytical logic across `arcform.yaml` and the report file (leaving queries outside `arc test` and *How this was derived*) and introduces SQL execution during preview before Trust. Revisit in the later reporting brainstorm.
3. **Approach 3: Evidence-style Markdoc component tags (`{% value %}`, `{% chart %}`, `{% table %}`, `{% guard %}`) (Not selected).** Structured component tags instead of `{{ ... }}` and Markdown image links.
   - *Why rejected:* Noisy inside prose sentences, renders as raw tag syntax in standard Markdown viewers, and pulls the format toward a custom templating DSL.

## Design

### 1. Manifest configuration and file discovery

Add an optional top-level `report:` string field to `arcform.yaml` (in `arcform/src/manifest.rs`):

```yaml
name: co2-per-capita
report: report.md          # optional; defaults to "report.md" when omitted
```

- **Default:** When `report:` is omitted, tools look for `report.md` at the Protocol root.
- **Custom path:** When set (for example `report: reports/co2-summary.md` or `report: co2-brief.md`), it must be a relative path resolving strictly inside the Protocol directory (checked via `protocol_files::resolves_inside`; symlinks or `..` escaping the directory are refused).
- **Presence:** A Protocol with no report file at the default path simply has no Report node in Brightfield; `export-pdf` and `arc report check` fail cleanly naming the expected path. If `report:` is explicitly configured in `arcform.yaml` and the file does not exist, `arc report check` reports it as missing.

### 2. Report Markdown format

A bound report is UTF-8 Markdown with optional YAML frontmatter and four lightweight extensions.

#### 2.1 YAML frontmatter

Optional `---`-delimited YAML block at byte 0:

```yaml
---
title: Per-capita CO2 across the G7, China and India
subtitle: Territorial emissions since 1990 (OWID)
provenance: true
---
```

- `title` (optional string): Overrides the PDF document title, top heading and Brightfield Report node label. When omitted, falls back to the first heading in `README.md`, then the Protocol manifest `name` (existing behaviour).
- `subtitle` (optional string): Rendered small beneath the title. When omitted, defaults to the latest run's formatted completion date (existing behaviour). When set, the run date still appears in the *Run* provenance section.
- `provenance` (optional bool, default `true`): Controls whether Brightfield appends the render-time *How this was derived* and *Run* sections.
- Unknown frontmatter keys are ignored with a validation warning from `arc report check` so extra metadata does not break rendering.

#### 2.2 Inline value bindings (`{{ ... }}`)

Values inside prose (headings, paragraphs, list items, blockquotes, table cells) use double-brace slots `{{ <ref> [| <format>] }}`. Literal double braces inside fenced code blocks or inline code spans (`` `{{ ... }}` ``) are **not** evaluated, so documentation and SQL snippets remain untouched.

Supported reference forms:

1. **Protocol measure:**
   - `{{ measures.<step>.<column> }}`
   - Reads the recorded numeric value from the latest run record's measures map (`<step>.<column>`).
2. **Table cell by zero-based row index:**
   - `{{ tables.<table>[<index>].<column> }}`
   - Reads column `<column>` from row `<index>` in the table's stored order (e.g. `ORDER BY` in the step's SQL; negative indices such as `[-1]` read from the end).
   - Shorthand for single-row tables: `{{ tables.<table>.<column> }}` is valid if and only if `<table>` has exactly 1 row; 0 rows or >1 rows is a resolution error naming the table and row count.
3. **Table cell by key match:**
   - `{{ tables.<table>[<key_col>="<value>"].<column> }}` (single or double quotes around string literals; unquoted integers/booleans also accepted).
   - Matches rows where `<key_col>` equals `<value>` (exact match). Must match **exactly one row**; 0 matches or >1 matches is a resolution error naming the table, predicate and match count.
4. **Run metadata:**
   - `{{ run.id }}`, `{{ run.finished_date }}` (human date such as `16 October 2026`), `{{ run.finished_at }}` (ISO-8601 timestamp), `{{ run.outcome }}`.

Optional format pipe (`| <format>`):

- Numeric formats:
  - `,.0f`, `,.1f`, `,.2f`, `.1f`, `.2f` (fixed decimals, optional thousands separator)
  - `+.1f`, `+.2f` (explicit leading `+` for positive numbers)
  - `.0%`, `.1%`, `+.1%` (multiplies ratio by 100 and appends `%`)
  - `.1pp`, `+.1pp` (formats an already-percentage value like `-56.9` as `-56.9%` / `+302.1%` without multiplying by 100)
  - `int` (rounded integer with thousands separator, e.g. `50,411`)
- Date formats:
  - `date` (e.g. `16 October 2026`), `iso` (`2026-10-16`), `year` (`2026`).
- Default formatting when no pipe is given:
  - Integers format cleanly without `.0`; floats format with trimmed trailing zeros (up to 4 decimal places); strings and dates format as stored.
  - SQL `NULL` in a value binding is a resolution error unless the binding supplies `| default("<text>")`, so a missing headline figure cannot silently turn into a blank or `"null"`.

#### 2.3 Inline table bindings (`{{ table(...) }}`)

A standalone paragraph containing only `{{ table("<table_name>" [, cols="a,b,c"] [, limit=N]) }}` expands to a Markdown/Typst table drawn from the named Protocol table:

- Reads columns in table order (or the subset/order listed in `cols="..."`), capped at `limit` rows (default cap: 50 rows; if truncated, appends a small italic caption line *"Showing first N of M rows from `<table>`."* so a large table cannot blow up a PDF).
- Inherits `brightfield-report`'s existing table typography rules (9pt default, 8pt from 7 columns, right-aligned numbers, repeated header across pages, landscape page from 10 columns).
- Column headers default to the table's exact column names so nothing surprises an author.

#### 2.4 Inline chart embeds

Charts are embedded inline using standard Markdown image syntax pointing to a relative `.yaml` chart, dashboard or legacy panel file inside the Protocol:

```markdown
![Change in per-capita CO2, 1990 to latest](charts/co2_per_capita_change_pct.yaml)
```

- Recognised paths: `charts/<name>.yaml`, `dashboards/<name>.yaml` and legacy `panels/<name>.yaml`, all resolved relative to the Protocol root and checked with `resolves_inside`.
- **Caption rule:** If the Markdown alt text is non-empty, it is used as the chart's caption in the report; if empty (`![](charts/foo.yaml)`), Brightfield uses the chart spec's `title:` field, falling back to the filename stem.
- Non-`.yaml` Markdown images keep `brightfield-report`'s existing behaviour (plain alt text; no local raster loading and no network fetches).
- A chart referenced more than once is rendered once and reused.

#### 2.5 Narrative `check:` guards

A prose claim that depends on a qualitative condition attaches one or more Protocol `check:` steps (declared in `arcform.yaml`) using explicit paired HTML comment markers, which stay invisible in GitHub, Obsidian and plain Markdown previews:

```markdown
<!-- guard: every_g7_below_1990 -->
Every G7 country emits less CO2 per person than it did in 1990, while China's
per-capita emissions rose {{ measures.co2_headline.china_change_pct | +.1pp }}
through {{ measures.co2_headline.latest_year | int }}.
<!-- /guard -->
```

- **Explicit pairs only:** Every opening `<!-- guard: <check>[, <check2>, ...] -->` must have a matching closing `<!-- /guard -->`. Nesting is supported via stack matching. An unclosed or unmatched marker is a parse error naming the line number. (No implicit single-paragraph shorthand, eliminating lookahead ambiguity.)
- **Check lookup:** Every named check must match a `check:` step in `arcform.yaml`. Referencing an unknown step or a non-`check:` step is a validation error. `<!-- guard: ... -->` is intended for `severity: warn` checks; `arc report check` emits a warning if a guard points at a `severity: error` check (because a failure there already halts the run before rendering).
- **Check verdict:** Read from the latest run record's check results (`passed` when 0 rows returned; `failed` when >0 rows returned, carrying the check's `risk:` string, severity and `rows_returned`).
  - *When all listed checks passed:* The guarded prose renders normally, with no visual clutter.
  - *When any listed check failed:* The guarded prose still renders (with all its bound values updated to the new run) inside a clearly styled amber/red **Premise failed** callout box displaying the check step name, violating row count and `risk:` line (e.g. `Premise failed · every_g7_below_1990 (1 row): The report claims every G7 country emits less CO2 per person than in 1990`).
  - *When a check did not run in the latest run:* Treated as a failed guard naming the unrun check.

#### 2.6 Failed-run and stale-edit policy

- **Failed or partial run:** If the latest run's `outcome` is not `"success"` (for example, an upstream SQL step errored or a `severity: error` check halted `arc run` mid-DAG), `resolve_report` returns a `RunNotGreen` error naming the failed step and its error or `risk:` line. Brightfield's Report view shows that failure state with a *Run Protocol* button instead of rendering pages, and headless `export-pdf` exits non-zero. A new run date is never stamped onto leftover tables from an earlier run.
- **Edited step after the latest run:** When a step producing a table referenced by the report has been modified on disk since the latest run (detected from the manifest/file timestamps or hashes), Brightfield's Report preview shows a stale-Protocol notice with a *Run Protocol* button, and `export-pdf` refuses unless the Protocol is re-run.

### 3. `arcform` architecture (`arc::report` and `arc::spec`)

All parsing, validation and resolution live in `arcform` so CLI users, agents (`arc mcp`) and Brightfield share one exact implementation.

#### 3.1 Library API exported via `arc::spec`

- `report_path(dir: &Path) -> Result<Option<PathBuf>>`: Reads `arcform.yaml`'s optional `report:` field (default `report.md`), validates it resolves inside `dir`, and returns `Some(path)` if the file exists (or `None` when omitted and `report.md` does not exist; errors if explicitly configured in `arcform.yaml` and missing).
- `parse_report(markdown: &str) -> Result<ParsedReport>`: Parses frontmatter, `{{ ... }}` value slots, `{{ table(...) }}` directives, inline `![...](*.yaml)` chart refs and paired `<!-- guard: ... -->` ... `<!-- /guard -->` spans with line/column spans.
- `report_dependencies(parsed: &ParsedReport) -> ReportDependencies`: Lists every Protocol table, measure, check step and chart/dashboard/panel path referenced by the report. Used by Brightfield's Protocol graph builder (to draw upstream edges to the Report node) and Share archive builder (to export all report-referenced tables into `.results/` Parquet).
- `check_report(dir: &Path) -> Result<ReportCheckResult>`: Validates syntax, every referenced table/column (against the latest run's DuckDB database or `.results/` Parquet), every referenced measure and check step (warning if a guard targets a `severity: error` check), every referenced chart/dashboard/panel file (running `check_chart` on each), run outcome, and guard verdicts. Returns structured diagnostics with line numbers.
- `resolve_report(dir: &Path, source: TableSource) -> Result<ResolvedReport>`:
  - `TableSource` supports either the Protocol's DuckDB database (read-only, post-Trust / CLI) **or** a `.results/` Parquet directory + `.results/run-summary.json` (pre-Trust Share archive, reading Parquet through an in-memory DuckDB connection without attaching the Protocol database or executing any Protocol SQL).
  - Gates on `contract.run.outcome == "success"` (returning `RunNotGreen` otherwise).
  - Resolves every `{{ ... }}` value slot and `{{ table(...) }}` directive, records every guard verdict (`Passed`, `Failed { name, risk, rows_returned }`, `NotRun { name }`), resolves every chart path and caption, and produces structured `ReportProvenance` (steps with descriptions, outcomes and assets; run id, finished time, outcome and asset content hashes).
  - Returns an error listing all unresolved bindings (missing table/column, key mismatch, out-of-range index, unguarded `NULL`) rather than substituting empty strings.

#### 3.2 CLI, MCP verbs and bundled skills in `arcform`

- **CLI conventions preserved:** Both `arc report write` and `arc report check` follow `arc`'s `--dir <dir>` convention (defaulting to `.`). `arc report write` reads authored Markdown from `--file <path>`, `--prose <text>`, or stdin (preserving existing stdin piping), and drops `--run <run_id>` (since bound reports always resolve live against the latest run).
- **`arc report write`** (and MCP tool `report_write`):
  - Validates the input with `parse_report` and `check_report` before writing to the configured report path via `replace_file_with_history` (preserving local history and provenance log).
  - Writes pure authored Markdown (no static `## How this was derived`, `## Charts` or `## Run` sections appended).
  - Refuses to write on syntax or binding errors (returning structured line-numbered diagnostics); allows saving with warnings when a `check:` guard currently fails so an author or agent can inspect and revise the prose.
- **`arc report check`** (and MCP tool `report_check`):
  - Runs `check_report(dir)`, prints a concise summary of resolved bindings, checked charts and guard verdicts, and exits non-zero on any syntax error, unresolved binding, missing/broken chart, non-green run or failed guard.
- **Bundled skills and MCP descriptions updated in this build:**
  - Update `skills/presenting-findings/SKILL.md` (and `references/report.md` if present) and `arc mcp`'s `report_write` / `report_check` tool descriptions so agents author bound reports with frontmatter, `{{ ... }}` bindings, inline `![Caption](charts/<name>.yaml)` embeds and `<!-- guard: ... -->` ... `<!-- /guard -->` blocks backed by `severity: warn` checks.

### 4. Typesetting and headless PDF export (`brightfield-report` and `brightfield-shell`)

#### 4.1 `brightfield-report` updates

- Drop the legacy snapshot text parsers (`listed_charts`, `reported_run` and `## Charts` list-item replacement).
- Extend `ReportInput` to accept resolved report segments from `arc::spec::ResolvedReport`:
  - Frontmatter `title` and `subtitle` (falling back to `README.md` heading / Protocol name and run date).
  - Inline chart embeds matched by path (`charts/<name>.yaml`, `dashboards/<name>.yaml`, `panels/<name>.yaml`).
  - Inline bound tables using `brightfield-report`'s existing typography rules (9pt default, 8pt from 7 columns, right-aligned numbers, repeated header across pages, landscape page from 10 columns).
  - Failed-guard callout blocks drawn with a left amber/red border, tinted background and header `Premise failed · <check> (<n> rows): <risk>`.
  - Render-time provenance appendix (*How this was derived* and *Run*) formatted from `ReportProvenance` whenever frontmatter `provenance` is `true` (default).
- Keep the strict Typst escaping invariant: every string from prose, frontmatter, bound table cells, `risk:` lines and provenance descriptions passes through `markdown::escape`.
- Keep all five PDF quality-bar protections intact (non-breaking chart blocks with 70% shrink-to-fit before page break, 8pt / landscape wide-table rules, crisp 3x DPI chart renders).

#### 4.2 Headless `brightfield export-pdf`

- Reads the Protocol's configured report path via `arc::spec::report_path(&dir)`.
- Calls `arc::spec::resolve_report(&dir, ...)` (using the Protocol's DuckDB database, or `.results/` Parquet + `.results/run-summary.json` when no database exists).
- Renders each referenced chart PNG via the existing headless GPU pipeline (`capture::render_export`).
- **Exit policy:**
  - Exits non-zero on missing report file, failed/partial run (`RunNotGreen`), stale edited step, unresolved bindings, missing/broken charts, or missing GPU.
  - Exits non-zero by default if one or more `<!-- guard: ... -->` checks failed or did not run, printing each failed guard's name, row count and `risk:` line to stderr.
  - Passing `--allow-failed-guards` writes the PDF with the inline **Premise failed** callout boxes and a top-of-page-1 summary notice.

### 5. Read-only Report node and preview in Brightfield

#### 5.1 Protocol graph and spine

- When `arc::spec::report_path` returns `Some`, Brightfield adds a **Report** node to `ProtocolModel`:
  - Node id: `report.<protocol>.<slug>` (using the filename stem, e.g. `report.co2_per_capita.report`).
  - Label: frontmatter `title`, falling back to the filename stem.
  - Edges: incoming edges from every chart, dashboard, table, measure and check step named in `report_dependencies`.
  - Spine placement: listed in the spine with a distinct Report badge/icon alongside dashboards and charts.
- Opening a Protocol keeps its current landing view; selecting the Report node in the spine, graph, ⌘P or places opens it on the canvas.

#### 5.2 Canvas view (`CanvasHolds::Report`)

- Add a `CanvasHolds::Report { node: AssetId }` variant (peer of `Graph`, `Dashboard`, `View`, `Draft`, `Chart`).
- Slim header bar above the rendered pages with *Export report as PDF*, *Reveal file*, page counter (`Page 1 of 3`) and fit-width / zoom controls.
- **Worker-thread rendering pipeline** (matching `ShelfWorker` so the window thread stays responsive):
  1. Resolves the report via `arc::spec::resolve_report` (using DuckDB when trusted and run, or `.results/` Parquet + `.results/run-summary.json` before Trust). If the Protocol has not run or the latest run failed, displays a clear status panel naming the issue and a *Run Protocol* button.
  2. Captures referenced chart PNGs offscreen on the wgpu device (cached by chart content hash + table run hash).
  3. Compiles page PNGs via `brightfield_report::preview_pages(&input, preview_ppi)` matching window scale factor.
- Renders A4 pages vertically in a scrollable document viewport with subtle page shadows, plus a top summary banner whenever any `check:` guard failed (listing check names and `risk:` lines) or any binding failed to resolve (listing exact line numbers).
- **Live refresh:** Re-renders automatically when the file watcher detects an edit to the report file or a referenced chart, or when a Protocol run finishes.

#### 5.3 Publish tab command

- Add `export-report-pdf` (*Export report as PDF*) to the `Publish` stage tab in `crates/brightfield-keys/src/ribbon.rs`, enabled whenever the open Protocol has a report file and a green run (or shipped `.results/`), greyed with a plain-English reason otherwise (*This Protocol has no report file.* / *Run the Protocol before exporting its report.* / *Fix the failed run before exporting its report.*).
- Opens a native save dialog defaulting to `<report-stem>.pdf`. If any `check:` guard failed, shows a confirmation dialog naming the broken premises before writing a flagged PDF.

### 6. Sharing (`write_archive`)

Update Brightfield's Share archive builder (`docs/share.md`):

- Include the configured report file (whether `report.md` or a custom relative path from `arcform.yaml`'s `report:`), plus `charts/` and `dashboards/` alongside `panels/`.
- Include Parquet snapshots in `.results/` for every table referenced in `report_dependencies` (in addition to tables read by charts/panels).
- Include `.results/run-summary.json` carrying only the latest run's `run_id`, `finished_at`, `outcome`, step names/descriptions/outcomes/asset metadata (names, row counts, content hashes), `measures` and `checks` verdicts (never local host paths or environment variables), so a recipient opening the shared `.zip` can preview the bound report safely before pressing Trust.

## Calls made on Hugh's behalf (please verify while reading)

1. **`NULL` in an inline value binding (`{{ ... }}`):** Treated as a resolution error unless the author writes `| default("<text>")`, rather than silently printing blank or `"null"` in a headline sentence.
2. **Inline table row cap:** `{{ table("name") }}` defaults to `limit=50` with an explicit truncation caption (*"Showing first 50 of N rows"*), preventing an accidental full-table dump from creating a huge PDF.
3. **Explicit guard pairs only:** Require paired `<!-- guard: <check> -->` ... `<!-- /guard -->` comments (no implicit single-paragraph shorthand) so block boundaries and nesting are unambiguous.
4. **CLI conventions:** Preserve `--dir <dir>` and stdin fallback on `arc report write` / `check`, and drop `--run <run_id>` since bound reports resolve live against the latest run.
5. **Non-`.yaml` raster images:** Keep `brightfield-report`'s current behaviour (plain alt text; no local raster image loading or Share image bundling in this project).
6. **Report toolbar vs new contextual ribbon tab:** Put report-specific controls (*Export PDF*, page count, zoom, *Reveal file*) in the report pane's header bar and add *Export report as PDF* to the existing `Publish` tab rather than adding a fifth contextual ribbon tab.
7. **Interactive export with a failed guard:** Headless `export-pdf` exits non-zero unless `--allow-failed-guards` is passed; in Brightfield, clicking *Export report as PDF* with a failed guard shows a confirmation dialog naming the broken premises before writing a flagged PDF.
8. **Follow-up brainstorm issue:** File a separate `brainstorm`-labelled issue for inline SQL blocks inside a Protocol's report file (` ```sql <name> `), since Approach 1 keeps SQL strictly in `arcform.yaml` for now.

## Left to the builder

- Exact parser implementation for `{{ ... }}` expressions and format specifiers (keeping zero external runtime dependencies and clear line/column error spans).
- Exact Typst styling tokens (padding, amber/red accent colours from `meridian-design`) for the **Premise failed** callout box and provenance appendix.
- Worker thread plumbing, texture upload/eviction for multi-page `preview_pages` PNGs, and caching keys in `brightfield-shell`.
- Exact JSON schema of `.results/run-summary.json` (respecting the no-host-paths/no-secrets invariant).
- Migrating Brightfield's CO2 test fixture (`tests/fixtures/agent-protocols/co2-per-capita/report.md`, adding a `measure:` and `check:` step) to exercise the full bound report path.

## Verification

- **`arcform` unit and integration tests:** Parsing all binding forms (measures, table index, negative index, single-row shorthand, key lookup, formats including `.1pp` vs `.1%`, `NULL` with/without `default`, inline tables, chart embeds, nested and multi-check `<!-- guard: ... -->` ... `<!-- /guard -->` pairs, unclosed-guard errors, ignoring bindings inside code blocks/spans); `arc report check` passing on valid bound report, warning on `severity: error` guards, and failing with line numbers on bad table/column/key/index/check/chart; `resolve_report` gating on `run.outcome == "success"` and producing identical output over DuckDB and `.results/` Parquet + `.results/run-summary.json`; `arc report write` stdin/`--file`/`--prose`/`--dir` behaviour and bundled `presenting-findings` skill updated.
- **`brightfield-report` unit tests:** Frontmatter title/subtitle, inline chart placement and caption fallback, inline bound tables (including 7-column and 10-column landscape rules), Typst escaping of hostile data strings inside bound values and `risk:` lines, failed-guard callout rendering, and render-time provenance appendix.
- **`brightfield-shell` end-to-end tests:**
  - Re-run test on the migrated bound CO2 fixture: mutate source data so rankings swap and numbers change, re-run `arc`, verify `export-pdf` produces updated prose, numbers and charts with zero edits to `report.md`; mutate source data so a G7 country rises above 1990, re-run, verify `export-pdf` exits non-zero naming `every_g7_below_1990` and its `risk:` line, and `--allow-failed-guards` writes a flagged PDF; fail an upstream step and verify `export-pdf` exits non-zero refusing to mix runs.
  - Window test: open Protocol with bound report, verify Report node appears in spine and graph with upstream edges, selecting it renders preview pages on worker without blocking, editing `report.md` or re-running refreshes the preview, a failed run shows the failed-run panel with *Run Protocol*, and *Export report as PDF* is wired on the Publish tab.
  - Share pre-Trust test: `write_archive` includes the configured report file, report-referenced `.results/` Parquet and `.results/run-summary.json`; opening the `.zip` before Trust previews the bound report cleanly with zero SQL execution.
