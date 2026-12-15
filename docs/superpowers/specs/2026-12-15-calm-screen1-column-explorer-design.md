# Calm Two-Surface Screen 1 and Unified Zero-Click Column Explorer

**Date:** 2026-12-15
**Status:** Approved (2026-12-15)
**Branch:** `design/calm-screen1-column-explorer`

## 1. Intent and the Why

When an explorer drops a fresh single data file (such as a CSV or Parquet table) into Brightfield at 1440x900, the first two seconds should feel calm, legible, and immediately informative. Today, Screen 1 opens into four simultaneous vertical panes (Protocol spine, Map, cramped 2-column Grid, and Inspector) plus an open Shape ribbon with overflowing unlabeled icon buttons and an expanded `Run log` drawer carrying one status line. Twelve of fourteen columns vanish off the table, string columns show blank boxes instead of frequency distributions, and encoding/column controls repeat across three separate rails.

This design restores first-glance clarity without giving up Brightfield's three unique strengths: instant auto-visualisation with linked brushing, FineType semantic typing with automatic failed-row quarantine, and a reproducible local Protocol underneath every exploration.

The founder's core intent is threefold:
- In the first two seconds on a dropped file, the explorer should look at **the data grid (with compact distribution headers) and a unified zero-click Column Explorer rail**.
- The Protocol graph on the left should start thin and quiet, and **reveal itself through doing** as the explorer filters, sorts, or shapes the table (appending a visible pending draft mark immediately on `Keep as filter` or `order by`, turning solid on `⌘S`, rather than demanding a wide sidebar upfront).
- Where Brightfield has an auto-generated chart or map for the file, it should appear quietly as a **collapsible mini-map / mini-chart** pinned at the top of the Column Explorer rail that invites exploration without stealing half the screen, expanding on interaction.

## 2. Goals, Non-Goals, and Anti-Goals

### Goals
- **Calm two-surface Screen 1 on single-file drop (1440x900):** Reclaim the viewport for the Data Grid (~4 to 5 readable columns with compact ~70 pt headers, layered type/role column shading, and ~19+ rows on a typical 14-column table) alongside a unified right-hand Column Explorer rail (~348 pt).
- **Zero-click column literacy across every type:** Show compact inline distributions for numeric, temporal, and categorical/text columns immediately on open, exposing sentinel strings (such as `\N` at 21%), dominant categories, constant 1-value columns, and FineType invalid/null shares without switching views.
- **Quiet auto-chart mini-map:** Offer the auto-generated chart or map (such as a geographic point map) pinned calmly at the top of the Column Explorer rail, collapsible to one line and expanding into Split (`⌘\`) or Chart (`⌥⌘C`) view on click or interaction (auto-hiding once the full chart is visible on the canvas).
- **Progressive Protocol discovery:** Open the navigator rail at `SpineWidth::Thin` on single-file drop so the vertical strip of state marks sits quietly on the left, immediately appends a dashed/hollow pending mark when the explorer keeps a filter (`⇧W`) or applies `order by`, and turns solid once `⌘S` writes the step to `arcform.yaml`.
- **Quarantine visibility while thin:** Keep FineType's failed-rows table (for example, `353 failed rows`) immediately discoverable via an amber mark on the thin spine and a clickable quarantine badge on the grid pane header.
- **Single authoritative control surface:** Consolidate the right rail into `[Columns | Inspector]` (defaulting to `Columns`), absorb the grid's separate `list` and `charts` sub-modes into the Column Explorer, retire duplicate `FIELDS` / `OUTLINE` / mirrored Inspector `Encoding` lists, and anchor chart encoding edits directly to inline popovers on the chart's own `mark / x / y / colour` shelf pills.
- **Live analytical fluidity:** Clicking a categorical value bar or brushing a histogram/map applies a live ephemeral cross-filter (self-excluding each filtered column so sibling values stay visible to compare or toggle) that recomputes every other column's sparklines, top-value bars, and statistics asynchronously off the UI thread; `Keep as filter` (`⇧W`) promotes the active filter into the grid footer and appends a pending mark to the thin spine.

### Non-Goals
- Redesigning the chart grammar, Mosaic spec format, or the suggestion four-square picker.
- Changing how multi-file folders open into the Model pane (`relate`) or how bound Markdown reports render.
- Implementing Base16 custom themes or macOS Dark Mode appearance switching (tracked as separate work; all new surfaces must still use `meridian-egui` semantic tokens so light and dark modes both render cleanly).
- Changing onboarding modal sequencing or map hover tooltip fields (tracked separately).
- Live-session DuckDB connection sharing for filtered profiling above the 256 MiB preview file limit or on unsaved model joins (explicit honest notice is shown instead; engine-wide connection sharing is separate follow-up work).

### Anti-Goals (Failure Conditions)
Even if every test passes, this design has failed if any of the following hold:
1. **A three-pane squeeze returns on Screen 1:** Opening a 14-column CSV at 1440x900 leaves fewer than 4 grid columns readable or opens the Inspector tab, full Protocol spine, expanded ribbon, or expanded `Run log` by default.
2. **Blank bordered boxes for string or constant columns:** Any populated string or constant column renders an empty white rectangle in the Column Explorer (or in the compact grid header) instead of a top-value proportion bar or constant-value indicator.
3. **Hidden quarantine failures:** A table with FineType quarantine rows hides its failed-row count until the user manually expands the Protocol spine.
4. **Clipped or displaced encoding pickers:** Clicking `mark`, `x`, `y`, or `colour` on a chart shelf jumps focus across the window or clips a picker to zero height in a sidebar.
5. **UI-thread stalls during brushing or profiling:** Live brush recomputation blocks frame rendering, or profiling breaks the engine's bounded scan ceiling (`SCANS_PER_SOURCE = 3`).
6. **Stale or impossible statistics:** Displayed distinct counts exceed row counts (`distinct > row_count`), or filtered views silently display whole-table column profiles without either recomputing them or showing an explicit preview-limit notice.

## 3. Constraints

- **Single arrangement declaration (`brightfield-workbench::arrangement`):** Every band and rail width/height must be declared in `arrangement.rs` and satisfied by `the_drawn_regions_match_the_declared_arrangement`. No new floating overlays are introduced into the shipped arrangement (`no_shipped_region_floats` continues to hold).
- **Design system tokens (`meridian-egui`):** All chrome, borders, typography (Inter with tabular figures `tnum`, `zero`), type-tinted fills, and Tabler icons come from `meridian-egui` tokens. No custom hardcoded colours or stand-in overlay layers.
- **Engine profiling budget (`brightfield-engine`):** Full-table and filtered column profiles must stay bounded in memory and stay within `SCANS_PER_SOURCE = 3` physical leaf scans per source, chunked in 64-column batches for wide tables.
- **Keyboard and named-control contracts:** Every visible control on Screen 1 must carry a readable label or hover text (holding the named-controls test). Existing shortcuts (`⌥R` ribbon, `⇧⌘B` spine width, `⌘B` focus spine, `⌘⌥B` toggle right rail, `⌘J` toggle console, `⌥⌘G` / `⌥⌘C` Grid/Chart, `⌘\` Split, `⇧W` Keep as filter, `⌘P` Quick open, `Space` Palette) remain wired through `crates/brightfield-keys` and never display a keycap that does not fire in the active context.
- **Getting Started and saved Protocols:** Saved Protocols that carry an authored dashboard or chart continue to open onto their authored picture so newcomers can follow curated workflows step by step, while inheriting the calm chrome defaults (collapsed ribbon, collapsed 1-line console, no duplicate Inspector open by default).

## 4. Approaches Considered

Three arrangements were evaluated for placing the quiet auto-plotted mini-map alongside the locked **Grid + Column Explorer** two-surface Screen 1:

| Approach | Screen 1 Arrangement (1440x900) | Strengths | Trade-offs |
| --- | --- | --- | --- |
| **Option A: Mini-Map Pinned at Top of Column Explorer Rail (Chosen)** | Thin left spine (`NAVIGATOR_THIN_WIDTH`) + Data Grid (`GridDensity::Compact`) + right `[Columns \| Inspector]` rail (~348 pt) with a quiet collapsible ~125 pt auto-chart preview card pinned above the scrollable column rows. | Strictly two primary surfaces; zero occlusion of grid cells; fits `no_shipped_region_floats`; instant outlier visibility (polar dots jump out at zero clicks); collapses to a 1-line bar when pure column scanning is preferred. | Shows roughly 10 of 14 columns above the fold while the mini-map card is expanded (all 14 fit once collapsed). |
| **Option B: Floating Mini-Map in Bottom-Right of Grid** | Full-height right Column Explorer rail (all 14 columns above the fold) + floating ~205x110 pt map card tucked over the bottom-right corner of the grid. | All 14 columns and the map are visible simultaneously at zero scroll. | Covers bottom-right grid cells until dismissed; introduces a floating overlay over data against the square, non-occluding chrome contract. |
| **Option C: Micro-Preview Chip in Grid Pane Header** | Full-height right Column Explorer rail + 24x14 pt thumbnail chip (`Map · lat × lon ↗`) inside the 30 pt grid pane header. | Absolute maximum calm, zero occlusion, all 14 columns visible above the fold. | Thumbnail is too small to spot visual outliers (such as a single North Pole dot) until the user clicks to open the chart. |

Two grid column header densities were evaluated alongside Option A:
- **Option 1A (Slim 2-line headers, ~36 pt):** Name, glyph, semantic leaf, and subtle validity `%` (~7 columns, ~26 rows).
- **Option 1B (Compact histogram headers, `GridDensity::Compact`, ~70 pt - Chosen):** Retains the compact validity bar, inline mini-histogram / categorical top-value bar, and range / distinct summary inside every grid column header (~4 to 5 columns, ~19+ rows) while replacing today's oversized 127 pt `GridDensity::Full` default on Screen 1.

Two thin-spine lifecycles on `Keep as filter` (`⇧W`) and `order by` were evaluated:
- **Option 2A (Pending draft mark immediately, solid on `⌘S` - Chosen):** Appends a dashed/hollow pending node on the thin spine the instant `⇧W` or `order by` is applied, turning solid once `⌘S` writes `arcform.yaml` (disappearing cleanly if cleared before Save).
- **Option 2B (Auto-record step immediately on `⇧W`):** Writes `arcform.yaml` immediately on disk with no separate `⌘S` confirmation.

Four grid column-shading models were evaluated in both Light and Dark modes:
- **S1 (Type-coloured cell ink only):** Storage-type foreground ink on neutral backgrounds.
- **S2 (Subtle type background washes only):** Neutral text ink with faint 3 to 5% vertical column tints by type family.
- **S3 (Layered hybrid: type ink + active Source/Preview role washes):** Type-tinted text ink on neutral resting backgrounds, reserving blue/amber washes for active Source and Preview columns.
- **S3 + S2 resting washes (Chosen):** Combines S3's type-tinted foreground ink and active Source/Preview/invalid role washes with S2's faint 3 to 5% resting vertical column tints by storage type family (overridden cleanly by stronger Source/Preview role washes whenever a column is actively filtered or transformed).

**Why Option A + 1B + 2A + S3/S2 shading was chosen:** The founder selected Option A for calm, zero-occlusion mini-map serendipity, Option 1B to keep inline column visualisations visible right over the table rows alongside the Column Explorer, Option 2A to give immediate sheet-stack visual feedback without losing Brightfield's explicit `⌘S` Save boundary, and S3 with S2 resting washes so both storage types and active Source/Preview transformation roles read effortlessly in Light and Dark modes.

## 5. Detailed Design

### 5.1 Screen 1 Resting State: Single-File Drop vs Saved Protocol

#### Raw single data file drop (`Boot::data_file`, `Boot::of_one_source` with no saved chart/dashboard)
1. **Canvas opens in Grid activity (`NodeView::Grid`)** on the opened table's rows using **`GridDensity::Compact`** (~70 pt column headers with validity bar, inline numeric histogram or categorical top-value bar, and min..max or distinct/top summary, replacing today's 127 pt `GridDensity::Full` forced on `NodeView::Grid` in `window/frame.rs`).
2. **Title band (1 row, `TITLE_BAND_HEIGHT`):** Document name, stage tabs (`Connect · Shape · Model · Publish | Grid · <table>`), run-status pill, Name/Location fields, Share, and `Run ⌘↩`.
3. **Ribbon (`RIBBON_BAND`):** Starts **collapsed** (`SavedLayout::ribbon_collapsed` defaults to `true` when no saved layout overrides it). Clicking any stage tab or pressing `⌥R` / `⌥C` / `⌥S` / `⌥M` / `⌥P` / `⌥X` drops that tab's command row as a popover (existing behaviour in `docs/ribbon.md`).
4. **Navigator rail (`NAVIGATOR_RAIL`):** Starts at **`SpineWidth::Thin`** (`NAVIGATOR_THIN_WIDTH`, ~34 to 36 pt), showing vertical step state marks for the ingested table and any quarantine step.
5. **Right rail (`INSPECTOR_RAIL`, tabbed `[Columns | Inspector]`):** Starts **open** on the **`Columns`** tab at `348.0 pt` (`INSPECTOR_RAIL_WIDTH` updated or `COLUMN_EXPLORER_RAIL_WIDTH` declared in `arrangement.rs`, resizable down to `220.0 pt`).
6. **Console (`LEDGER_RAIL`):** Starts **collapsed** to its 1-line selector strip (`Run log · Problems · Versions · Editor` + latest preview/run status + `⌘J`). Opens automatically only on a failed run or when the user clicks a tab / presses `⌘J`.
7. **Status band (`STATUS_BAND`):** Single bottom line showing focused node/column, 4-second keyboard teaching hints, active filter/brush summary (with clamped, rounded coordinates and `Keep as filter` when brushed), and row count / engine state.

#### Saved or Getting Started Protocol (carries an authored dashboard or saved chart)
- Opens onto its authored dashboard or chart on the canvas (preserving step-by-step guided Protocol comprehension).
- Inherits the calm chrome defaults unless a persisted layout overrides them: **ribbon collapsed** (`ribbon_collapsed: true`), **console collapsed** to 1-line strip, **right rail collapsed** when viewing a pure dashboard (or open to `Columns` when viewing a table grid).
- Navigator spine opens at `SpineWidth::List` for multi-step authored Protocols so the reader sees the curated workflow narrative immediately, while still collapsible to `Thin` via `⇧⌘B` or the rail caret. *(Call made on founder's behalf; reversible without architectural impact.)*

#### Grid Column Shading: Characters and Backgrounds (Option S3 + S2 Resting Washes)
Extend `data_grid.rs` (`CellInk` and per-column background fills, driven strictly by `meridian-egui` semantic tokens for both Light and Dark modes so all text clears a 4.5:1 contrast floor):
- **Cell foreground ink (by storage type & value health):**
  - Numeric (`INT*`, `DOUBLE`, `DECIMAL`, etc.): muted forest/emerald ink in Light mode, crisp mint ink in Dark mode.
  - Text / Categorical (`VARCHAR`, etc.): deep slate-teal ink in Light mode, crisp cyan ink in Dark mode (making numbers trapped in `VARCHAR` visually unmistakable right beside true numeric columns).
  - Temporal (`DATE`, `TIME`, `TIMESTAMP`): deep plum/violet ink in Light mode, soft lavender ink in Dark mode.
  - `NULL`: muted italic ink (`CellInk::Muted`).
  - Known literal sentinel tokens (`\N`, `NA`, `N/A`, `NULL`, `NaN`): subtle amber/warning monospace treatment with gentle tint pill so sentinel strings jump off the grid without altering underlying data.
- **Resting column background washes (S2):** Ultra-subtle (~3 to 5%) vertical background tint per column by storage type family (faint lavender numeric, faint sky-blue text/categorical, faint mint temporal, matching the Column Explorer's type palette) with a matching 2 pt header top accent rule.
- **Active role background washes (S3, overriding resting type tints cleanly):**
  - **Source / Filtered column** (the column currently targeted by an operation form or carrying an active Column Explorer filter): calm sky-blue vertical wash + crisp top `Source` / `Filtered` role bar on the header.
  - **Preview / Derived column** (a newly derived, extracted, or retyped column being previewed before saving): warm amber/cream vertical wash + top `Preview` role bar on the header.
  - **Invalid / Failed cells** (values failing their FineType constraint where known): subtle rose cell background wash so problematic rows read immediately.
- **Theme compatibility:** All column ink and wash tokens live in `meridian-egui`'s light/dark semantic token tables (no hardcoded RGB literals in `brightfield-shell`) so future Base16 themes derive them cleanly.

### 5.2 Thin Protocol Spine, Pending Draft Marks, and FineType Quarantine Surface

- **Growing through doing (Option 2A):** On single-file drop, `SpineWidth::Thin` renders one compact mark per step/output in vertical sequence, with the active table's mark highlighted.
  - Whenever the explorer keeps a filter (`⇧W` -> unrecorded `where` in `grid_foot.rs`) or applies a footer `order by` sort, `ProtocolDoc` / `spine_thin_ui` immediately renders a **pending draft step mark** (dashed/hollow accent-coloured node connected by a dashed edge below the active table mark, with a subtle highlight pulse).
  - Hovering the pending mark shows a tooltip naming the draft transformation and Save cue (for example, `Pending: filter iata = '\N' · Press ⌘S to save step`).
  - If the user expands the spine to `SpineWidth::List` or `SpineWidth::Graph` while pending edits exist, the same pending draft row appears cleanly marked as unsaved beneath the table node.
  - Pressing `⌘S` records the `filter-rows` / `sort-rows` step into `arcform.yaml`, and the pending mark converts seamlessly into a solid recorded step mark. Clearing `where` and `order by` before Save removes the pending mark immediately.
  - Applied shaping operations recorded directly to the Protocol (such as renaming or hiding a column) append their solid step mark immediately as before.
- **Hover and click:** Hovering any mark in `SpineWidth::Thin` shows a crisp tooltip with the step/table name, row count, and state. Clicking a mark focuses that node (and clicking a table's mark opens its Grid directly, rather than only highlighting it). Clicking the expand caret or pressing `⇧⌘B` cycles `Thin -> List -> Graph`.
- **Failed-rows quarantine discovery:** When FineType produces a quarantine table (such as `<table>__failed` with > 0 rows):
  1. The thin spine renders a distinct warning-ink diamond/badge mark for the failed table (hover: `airports__failed · 353 rows`).
  2. The Grid pane header renders a calm, clickable warning pill right beside the `[Grid | Chart]` switcher: e.g. `353 failed rows` (using warning semantic tokens). Clicking the pill switches the Grid immediately to the quarantine table (with a breadcrumb/back link to the main table). When there are 0 failed rows, no pill is drawn.

### 5.3 Unified Zero-Click Column Explorer Rail

The right rail (`INSPECTOR_RAIL` region, default width `348.0 pt`, minimum `220.0 pt`, toggleable with `⌘⌥B`) becomes a two-tab rail: **`Columns (N)`** and **`Inspector`**.

#### Tab switching rules
- Over any table Grid (or Split view containing a Grid), the rail defaults to **`Columns (N)`**.
- Opening an operation form (filter, sort, transform, add-check) or explicitly picking a Protocol step's details switches the rail to **`Inspector`** (expanding the rail if collapsed) and restores the previous tab/state on `Esc`, Keep, or Cancel (matching existing `RailBeforeAsk` lifecycle).
- Inside **`Inspector`**, the redundant `FIELDS` section and redundant `ENCODING` mirror are **removed**. `Inspector` keeps `Operation` (when active), `Column` (format drop-down, column actions, Retype when backed by a model), `Reads` + `Parameters` (when a chart is active), and `Step` (step reason, status, operator parameter values, checks, and measures).

#### Auto-Chart Mini-Map Card (pinned top of `Columns` tab)
- Shown whenever Brightfield's auto-visualisation generator produces a hero chart or map for the active table (for example, `Map · latitude × longitude` on `airports.csv`, or the top recommended chart on a non-spatial table) **and the hero chart is not already visible on the canvas**.
- **Auto-hide on Split / Chart *(call made on founder's behalf)*:** When the user expands into Split (`⌘\`) or Chart (`⌥⌘C`) view so the full hero chart is visible on the canvas, the mini-map card hides automatically (preventing a duplicate map beside the full map and reusing `LiveDashboard`'s single `HERO_PLOT` slot cleanly without dual-target rendering). Returning to Grid-only view restores the mini-map card in its previous expanded/collapsed state.
- **Compact layout:** Header row (`Auto-map · lat × lon` or chart title, collapse chevron `▾`/`▸`, and `Expand ↗` control) over a ~110 to 125 pt live-rendered preview canvas (total card height ~140 to 150 pt, composing `HERO_PLOT` at mini-card dimensions with axes and dense-region labels stripped for mini-scale clarity while preserving bundled geographic country/land backdrop borders so geo point maps remain legible).
- **Interactions:**
  - **Clicking `Expand ↗` or clicking the preview** opens the chart in Split view beside the Grid (`⌘\`) if in Grid mode; pressing `⌥⌘C` switches to full Chart focus as before.
  - **Filter synchronisation:** Any active Column Explorer bar filter or histogram brush publishes into `Coordinator`, narrowing/highlighting points inside the mini-map live.
  - **Collapsing:** Clicking the card's chevron collapses it to a 1-line 26 pt bar (`▸ Auto-map · lat × lon   Expand ↗`), freeing the full rail height so all 14+ columns sit above the fold without scrolling. Collapse state is held per session in window state.

#### Pure egui Rendering Architecture *(call made on founder's behalf)*
All compact Column Explorer rows and all expanded column cards paint directly in egui from `ColumnProfile` (rather than rehoming `LiveDashboard` Mosaic tiles into the right rail):
- Eliminates frame-order and dual-surface conflicts with `CentralPanel` in Split mode.
- Works identically across every table source (opening CSV, ran steps, quarantine tables, unrun 128-row previews, and filtered profiles) with zero blank fallback boxes.
- Uses `meridian-egui` semantic tokens for crisp borderless typography and type-tinted fills in both light and dark modes.
- Expanded numeric and temporal histograms provide direct egui horizontal range brushing that emits standard `SqlPredicate` values into `Coordinator`, keeping full linked cross-filtering with the Grid and Hero chart.

#### Column List Controls (header strip below mini-map)
- **Inline search/filter box** (`Filter columns…`) to narrow wide tables instantaneously by column name or FineType label.
- **Compact sort control** (`Source`, `Name`, `Valid`, `Distinct`) restoring source order on `Source` ascending, and resetting vertical scroll to the top whenever the sort changes.
- **`Examples` toggle** (preserving existing `column_list::showing_examples` behaviour: swaps inline sparklines for the first non-null sample value on closed rows).

#### Compact Column Row (zero-click state, ~24 to 26 pt height)
Every column renders one borderless, hairline-separated row with right-aligned tabular figures and zero empty boxes:
1. **FineType / storage glyph** (existing `type_glyph::glyph_for`, tooltip names full semantic type + storage type).
2. **Column name** (ellipsis-truncated cleanly with full name on hover).
3. **Inline visual (every type gets a meaningful visual):**
   - **Numeric:** Lavender-tinted mini-histogram (`DISPLAY_BINS = 24` bars folded from `ColumnMoments::distribution`, hairline baseline, subtle vertical zero line when `min < 0 < max`). If constant (1 distinct value), renders a solid single-bar indicator with `1 const` instead of an empty box.
   - **Temporal:** Mint-tinted mini time-series / histogram (`DISPLAY_BINS = 24` equal-width epoch-microsecond buckets from `ColumnProfile::temporal`).
   - **Categorical / Text / Boolean:** Soft sky-blue horizontal proportion bar:
     - **Constant (1 distinct value):** Full-width soft fill + `1 const` (constant value on hover) so zero-variance columns jump out immediately.
     - **Dominant / repeated values (e.g. `iata` with `\N` at 21%, `country` with `United States` at 20%):** Stacked top-value proportion bar showing the leading value's share (tinted gently in warning/amber ink if it matches a known null-sentinel token such as `\N`, `NULL`, `N/A`, `NaN`, or empty string, or highlighted cleanly as top share) beside the remaining cardinality bar.
     - **High-cardinality / unique text (e.g. `name`, `icao`):** Cardinality fill bar proportional to `distinct / non_null` + formatted distinct count (`7.68K`).
4. **Key summary figure** (right-aligned, tabular): top value + share (`\N 21%`, `US 20%`) when top share >= 5% on categorical, `1 const` on constant, distinct count (`7.68K`) on near-unique text, or compact range (`-1.3k..14k`) on numeric.
5. **Invalid / null share indicator** (right-aligned): subtle `-` when 100% valid; tinted percentage (`0.6%`, `4.6%`) when nulls or FineType failures exist, never clipped with `...`.

#### 1-Click Inline Expansion
Clicking any column row toggles its expanded detail card directly beneath the row (multiple rows may stay open simultaneously; ephemeral per pane, not saved to disk):
- **Type-tinted header strip** showing full column name, FineType semantic leaf + storage type, exact/clamped distinct count, and valid/null/failed breakdown.
- **Numeric expanded card:**
  - Step-histogram (with dashed zero line when spanning 0 and hairline horizontal gridlines) + rug strip + quartile ladder (`p5`, `p25`, `median`, `p75`, `p95`), brushable horizontally to cross-filter the grid and all other columns.
  - Scale switch (`auto · linear · log · symlog`) scoped to the expanded numeric card: linear renders directly from `ColumnMoments::distribution` (`BIN_RESOLUTION = 480` folded to 24 bins); when `log` or `symlog` is active (including when `auto` selects `log` for `skew > 3.0 && min > 0.0`), an on-demand background DuckDB re-bin query bins that single expanded column in transformed space so skewed ranges never collapse into one left-hand spike.
  - Right-aligned tabular statistics: `min`, `max`, `p5`, `p25`, `median`, `p75`, `p95`, `mean`, `sd`.
- **Temporal expanded card:**
  - Bucketed histogram over the temporal span (from `TemporalDistribution`), brushable horizontally to cross-filter.
  - Span duration + `earliest`, `latest`, `p5`, `p25`, `median`, `p75`, `p95`.
- **Categorical / Text expanded card:**
  - **Top 10 values** ordered by frequency descending, each row drawn with a proportional background bar, full value label (tooltip if truncated), right-aligned exact count, and right-aligned percentage (e.g. `\N | 1,626 | 21%`).
  - **Hatched `Other` row** at the bottom whenever remaining non-null rows exist (`Other (6,232 values) | 6,070 | 79%`), plus a `NULL` row if nulls > 0.
  - **Click-to-filter bars:** Clicking any value row (including `\N` or `NULL`) toggles that value in the active ephemeral cross-filter.

#### Retirement of Redundant Column Surfaces
- **Grid pane header:** Remove the `rows · list · charts` layout switch from the grid pane header and remove the auto-appearing `SIDE_LIST_FROM = 900.0` duplicate side list inside the grid body. The grid pane always draws `rows` under `GridDensity::Compact` headers (updating categorical grid headers to draw the same top-value/cardinality bar rather than blank boxes), while the right-hand Column Explorer rail owns all zero-click full-schema overviews and expanded distributions. *(Legacy layout files storing `grid_layout: list` or `charts` continue to deserialise without error and open onto `rows` with the Column Explorer rail open.)*
- **Left rail `OUTLINE` sub-panel:** Retire the bottom-left `OUTLINE · N columns` column list under the Protocol spine. The Protocol rail now owns only Open Places and the Protocol Spine (never crushing column pickers to zero height).
- **Chart encoding pickers:** Clicking `mark`, `x`, `y`, or `colour` pills on a chart's shelf (or pressing `m`, `x`, `y`, `c`) opens an **inline popover anchored directly beneath that pill**, with a bounded scroll height (at least 180 pt visible when viewport allows), instant keyboard search, and single-click column application. No encoding click redirects focus across the window to the left rail.

### 5.4 Cross-Filter Semantics and Live Brush Recomputation

- **Cross-filter self-exclusion and multi-select *(call made on founder's behalf)*:**
  - **Within a categorical column:** Clicking a value bar (such as `\N`) selects it; clicking a second value bar in the same column OR-accumulates it (`"col" IN ('A', 'B')`, or `("col" IN (...) OR "col" IS NULL)` when `NULL` is included); clicking an already-selected bar deselects it.
  - **Across columns:** Predicates from different columns (categorical bar selections, expanded numeric/temporal brushes, map brushes, and the grid's applied `where`) combine with `AND`.
  - **Self-exclusion:** When rendering any column that currently holds an active Column Explorer filter, that column's bars/histogram are computed excluding its own predicate (keeping sibling values visible in dimmed ink while highlighting active selections), whereas all unfiltered columns reflect the full combined predicate.
- **Asynchronous worker profiling with `WarmPreview` reuse *(call made on founder's behalf)*:**
  - Generalise `MeridianApp::follow_grid_condition` (`window/column_profiles.rs`) to reuse a warm preview DuckDB connection (`WarmPreview`) so repeated brush drags and bar clicks do not re-load the file on every change, with a short debounce (~80 to 120 ms during drag; immediate on mouse-up or bar click) and request superseding so only the latest filter state completes.
  - Issue one base filtered profile pass under the full combined predicate (serving all unfiltered columns and the grid's compact headers) plus lightweight single-column self-excluded queries only for the few columns that currently hold an active Column Explorer filter (typically 1 to 2 columns).
  - **Honest limit fallback:** When a source cannot be profiled on the preview connection (files over `PREVIEW_FILE_LIMIT_BYTES` = 256 MiB, unsaved model joins with no file source, or query timeout), keep the whole-table profile and display a calm, explicit `"Showing whole-table profiles (filter preview limit)"` notice pill in the Column Explorer header rather than silently presenting unfiltered numbers as filtered.
  - **No flicker, instant clear:** While a filtered profile is computing, keep the previous rendered profile with a subtle loading indicator on the rail header; when all brushes and filters are cleared, snap instantaneously back to the cached whole-table profile with zero re-query.
- **Promotion to Protocol step:** Whenever any ephemeral brush or bar click is active, `Keep as filter` (`⇧W`) appears in the status band and at the top of the Column Explorer rail (alongside `Clear filter`). Invoking `Keep as filter` promotes the active predicate into the grid's `where` and immediately appends the pending draft mark to the thin Protocol spine (Section 5.2).

### 5.5 Engine Profiling Extension (`brightfield-engine`)

To populate top-10 categorical frequency bars with exact counts and percentages, add temporal histogram buckets, and clamp distinct counts while preserving `SCANS_PER_SOURCE = 3` and bounded memory:
1. **Extend `ColumnProfile` (`crates/brightfield-engine/src/profile.rs`):**
   - Add `pub top_values: Vec<TopValue>` where `pub struct TopValue { pub value: String, pub count: u64 }` (up to 10 entries, ordered descending by `count`, then deterministically by `value` on ties).
   - Keep `pub top: Option<String>` derived from `top_values.first().map(|v| v.value.clone())` for backwards compatibility with existing callers.
   - Clamp `distinct` to `non_null.min(row_count)` and add `pub distinct_approximate: bool` (set `true` when `approx_count_distinct` was used past `EXACT_DISTINCT_CEILING`) so displayed distinct counts never exceed row counts.
   - Extend `TemporalQuantiles` (or add `pub temporal_bins: Option<TemporalDistribution>`) with `DISPLAY_BINS = 24` equal-width bucket counts over the temporal `[min, max]` span (`epoch_us`), plus `min_us` and `max_us` for brush predicate formatting.
2. **Query strategy (`crates/brightfield-engine/src/profiler.rs`):**
   - **Pass 2 (existing single aggregate SELECT):** Keep `approx_top_k("col", 10)` (returning the full list of up to 10 candidate values instead of indexing `[1]` and discarding entries 2..10), plus existing numeric moments and temporal `min`/`max`/`quantile_disc`.
   - **Pass 3 (existing single follow-up scan, `SCANS_PER_SOURCE = 3`):** Already scans the table once per 64-column chunk for numeric distributions and low-cardinality exact distinct counts. In the exact same Pass 3 scan:
     - For each categorical column with candidate values from Pass 2, compute exact counts for its <= 10 candidate values via `COUNT(*) FILTER (WHERE CAST("col" AS VARCHAR) = ...)` terms (bounded O(10) accumulators per column, zero extra leaf scans!).
     - For each temporal column with `min < max`, compute its 24 equal-width bucket counts over `epoch_us` in the same Pass 3 scan (bounded 24-bin array, zero extra leaf scans!).
   - **On-demand transformed re-binning:** Provide a focused helper in `brightfield-engine` (`rebin_numeric_column(table, col, where_sql, scale)`) invoked only when the user expands a numeric card in `log` or `symlog` scale.
3. **Sentinel detection (presentation-level hint):** A pure helper in `brightfield-shell` flags well-known literal missing-value tokens (`\N`, `NA`, `N/A`, `NULL`, `null`, `None`, `NaN`, `-`, empty string) for gentle warning tinting in the Column Explorer bar without mutating underlying data or FineType types.

### 5.6 State Lifecycle and Invariants

- **Document swap / reload:** Switching Protocols, reopening a file, or changing the focused table node clears expanded column cards, ephemeral bar filters, pending filter-profile jobs, and resets the rail to the `Columns` tab when landing on a Grid.
- **Unrun steps:** On an unrun Protocol step (128-row preview), the Column Explorer renders from the preview profile with bar-click filtering and histogram brushing disabled and displays the existing honest notice (`"Run the step to brush its columns"`).
- **Narrow viewports (< 1024 pt):** The right rail honours its `220.0 pt` minimum width and may be collapsed with `⌘⌥B` (leaving a slim toggle stub), while the grid footer (`where` / `order by`) preserves `FIELD_FLOOR` and drops trailing counts before overlapping.

## 6. Decisions Made vs Left to the Builder

### Locked by Founder
- Screen 1 on a dropped file shows **Data Grid + unified zero-click Column Explorer rail** in the first two seconds.
- Grid uses **Compact Histogram Headers (`GridDensity::Compact`, ~70 pt)** beside the Column Explorer (Option 1B), retiring the 127 pt `GridDensity::Full` default on Screen 1.
- Grid uses **Layered Column Shading (Option S3 + S2 resting washes):** type-tinted cell ink + amber `\N` sentinel / muted italic `NULL` treatment + faint 3 to 5% resting vertical column tints by storage type family, overridden by crisp sky-blue `Source`/`Filtered` and warm-amber `Preview` role washes (plus subtle rose cell tints for invalid values) in both Light and Dark modes.
- Left Protocol spine starts at **`SpineWidth::Thin`** and immediately appends a **pending draft step mark** on `Keep as filter` (`⇧W`) or `order by`, turning solid on `⌘S` (Option 2A).
- Auto-plotted chart/map appears as a **collapsible mini-map card pinned at the top of the Column Explorer rail** (Option A), expanding on click/interaction.
- Chrome calm defaults: ribbon collapsed to title-band tabs, `Run log` collapsed to 1-line strip, clickable failed-rows quarantine badge visible while spine is thin.
- Right rail consolidates into `[Columns | Inspector]`, absorbing `list`/`charts` grid sub-modes and retiring duplicate `FIELDS`/`OUTLINE`/mirrored `Encoding`; chart encoding pickers open as inline popovers anchored to the shelf pills.

### Calls Made on Founder's Behalf (Reversible)
1. **Pure egui rendering from `ColumnProfile`:** Paint all compact rows and expanded cards directly in egui (adding Pass-3 temporal bucketing within `SCANS_PER_SOURCE = 3` and on-demand single-column DuckDB re-binning for `log`/`symlog`), rather than rehoming `LiveDashboard` Mosaic tiles into the right rail.
2. **Auto-hide the mini-map card in Split / Chart view:** Hide the mini-map card automatically whenever the full hero chart is already on the canvas (`⌘\` or `⌥⌘C`), keeping a single `HERO_PLOT` slot and zero visual duplication.
3. **Cross-filter self-exclusion and within-column multi-select:** Filtered columns self-exclude their own predicate so sibling values stay visible to compare or toggle; clicking multiple bars in one column OR-accumulates (`IN (...)`), while predicates across columns AND together.
4. **Warm preview-connection live profiling with honest limit notice:** Reuse `WarmPreview` for drag recomputation under the 256 MiB preview limit, and display an explicit `"Showing whole-table profiles (filter preview limit)"` notice pill when a file exceeds the limit or has no previewable source.
5. **Authored / Getting Started Protocols:** Saved Protocols with an authored dashboard still open onto their authored picture with `SpineWidth::List` and calm chrome defaults (collapsed ribbon, collapsed 1-line console, no duplicate right Inspector open by default).

### Left to the Builder
- Exact pixel spacing, hairline stroke weights, and pastel token picks from `meridian-egui` (preserving 4.5:1 text contrast in both light and dark modes).
- Exact debounce interval (80 to 120 ms) and LRU cache size for filtered `ColumnProfiles`.
- Exact micro-animation or highlight pulse duration when a pending or saved mark appends to `SpineWidth::Thin`.
- Updating existing `brightfield-shell` snapshot baselines and end-to-end tests that asserted the old 4-pane defaults (`ribbon_collapsed == false`, `SpineWidth::List` on raw file open, `GridDensity::Full` on `NodeView::Grid`, `OUTLINE` shelf routing, or `rows · list · charts` header switches).

## 7. Verification Plan (High-Level)

- **Engine unit tests (`brightfield-engine`):** Verify `top_values` ordering and exact counts/percentages (including `\N` sentinel and constant 1-value columns), temporal 24-bin bucketing, `distinct <= non_null.min(row_count)` clamping, on-demand `log`/`symlog` re-binning, `SCANS_PER_SOURCE = 3` physical leaf-scan invariant on mixed multi-column tables, and wide-table chunking (> 64 columns).
- **Shell `egui_kittest` tests (`brightfield-shell`):**
  - Fresh single-file open at 1440x900 opens with `ribbon_collapsed == true`, `SpineWidth::Thin`, collapsed `LEDGER_RAIL`, Grid activity with `GridDensity::Compact` headers (>= 4 visible columns), open `Columns` rail, pinned mini-map card, and clickable failed-rows badge when quarantine rows exist.
  - Mini-map collapse/expand toggle, click-to-expand into Split view, and auto-hide while Split or Chart shows the full hero chart.
  - Categorical bar click applies self-excluding live cross-filter (within-column `IN (...)`, cross-column `AND`), updates sibling columns asynchronously, and `Keep as filter` (`⇧W`) immediately appends a dashed pending draft mark on the thin spine that turns solid on `⌘S` and disappears if cleared before Save.
  - Preview-limit notice displays honestly when a source cannot be live-profiled under a filter.
  - Inline chart shelf popover (`mark / x / y / colour`) opens anchored beside the pill at >= 180 pt height and applies column selection in 1 click.
  - Saved/authored Protocol opens onto its authored dashboard with collapsed ribbon and collapsed console.
  - Grid column shading verifies distinct semantic tokens for numeric vs text vs temporal cell ink and resting column washes, `Source`/`Filtered` and `Preview` role wash precedence, sentinel/NULL ink styling, and >= 4.5:1 text contrast in both light and dark modes.
  - Named-controls test and `the_drawn_regions_match_the_declared_arrangement` pass with zero regressions.
- **Visual baselines (`brightfield-shot`, local Apple Silicon only):** Refresh light and dark Screen 1 baselines showing the calm 2-surface Grid (`GridDensity::Compact`) + Column Explorer + mini-map layout.
- **Deferred nightly shell suites:** Run touched `brightfield-shell` `shell` and `gpu` suites explicitly alongside `cargo xtask ci`.
