# Protocol grouping, plumbing drawers, Spine stages and Graph filtering

Large Protocols accumulate two distinct kinds of noise: ingestion and validation plumbing (raw loads, silver casts, quarantine tables, pre-join key cleans, and publish-side validation gates) and structural scale (dozens of analytical steps across multiple domains). Brightfield keeps every step explicit in `arcform.yaml` while presenting an outcome-first hierarchy across the Protocol Spine and the Workflow Graph, paired with non-destructive quick-chip filtering, structured graph selectors, and one-click lineage focus. Read this before changing `brightfield-protocol`'s `stage.rs`, `collapse.rs`, `selector.rs`, or `filter.rs`, `brightfield-render`'s `asset_scene.rs`, or `brightfield-shell`'s `protocol/{spine,outline_pane,canvas_pane,filter_bar,nav}.rs`.

## Step metadata and stage resolution

Every step in `arcform.yaml` may carry three optional metadata fields parsed and carried into both manifest-derived and emitted-contract `AssetGraph`s:

- **`stage:`** assigns an analytical stage. Five canonical stages form the default left-to-right (or top-to-bottom) order: `Acquire`, `Shape`, `Join`, `Model`, and `Publish`. Any other non-empty string is preserved as a freeform `ResolvedStage::Custom(String)` and placed after the canonical stages in topological order.
- **`group:`** assigns a named sub-group inside a stage (for example `ingest/orders`, `join/orders_with_customers`, or `edgar`). Two-level folding groups steps inside their stage by `group:`.
- **`tags:`** attaches lightweight string tags such as `plumbing` or `pre-join`.

When a step omits `stage:`, `brightfield_protocol::stage::classify_graph` resolves it deterministically through four tiers using `BTreeMap` and `BTreeSet`:

1. **Authored `stage:`** on the step, matched ASCII case-insensitively against the five canonical names or kept verbatim as `ResolvedStage::Custom`.
2. **Catalog operator default** via `arc::spec::default_stage_for_operator`, with one contextual refinement for `parquet_export`: an export that feeds downstream steps resolves to `Shape`, while a terminal `AssetKind::Dataset` export resolves to `Publish`.
3. **SQL and structural rules**: ingest chains resolve to `Acquire`, join steps and pre-join key-clean steps (`-- brightfield-join:` / `-- brightfield-clean-keys:` headers or `pre-join` tags) resolve to `Join`, `check:` and `measure:` steps resolve to the stage of their target table (falling back to `Publish`), and all other SQL or command steps resolve to `Shape`.
4. **Synthetic artefact nodes**: charts, dashboards, bound reports, and unauthored terminal datasets resolve to `Publish`.

## Outcome-first plumbing drawers

Plumbing steps exist to produce, clean, or verify an outcome table or dataset rather than to stand as separate analytical milestones. `classify_graph` attaches recognised plumbing steps to their outcome anchor node as a `PlumbingDrawer`, keeping them collapsed at rest while preserving every step and diagnostic one click away:

- **Ingest chains (`ingest/<table>`).** Steps tagged `plumbing` under an `ingest/*` group fold into an ingest drawer beneath the clean outcome table (for example `load_countries`, `raw_countries`, `silver_countries`, and optional `countries__failed` folded under `countries`).
- **Legacy structural ingest detection.** Existing own-files Protocols authored before `stage:` / `group:` / `tags:` existed still fold when a complete `load_<table> -> raw_<table> -> silver_<table>` chain (with optional `<table>__failed`) is present. Authored `raw_*` steps in getting-started Protocols that lack a paired `load_*` / `silver_*` chain are deliberately left unfolded.
- **Pre-join key cleans (`join/<join_step>`).** Pre-join key-cleaning steps (`tags: [plumbing, pre-join]` or `-- brightfield-clean-keys:` headers) fold into a pre-join drawer beneath the consuming join step's output table (`1 pre-join key clean` or `N pre-join key cleans`).
- **Publish sidecar gates.** Terminal `finetype_validate`, `frictionless_validate`, and `datapackage_describe` steps attached to a terminal dataset fold into a publish drawer beneath that dataset. Both manifest and contract paths preserve `finetype_validate` as an edge shield on the guarded edge and list all three gates in the Spine drawer without synthesising a Graph node for `frictionless_validate` on the contract path.

## Three-layer folding, auto-fold threshold and run failures

Folding is a pure, deterministic three-layer pass in `brightfield_protocol::collapse::fold_graph` driven by one shared `FoldState` (`open_stages`, `open_groups`, `open_families`, `open_drawers`, `cte_expanded`):

1. **Layer 1 - Parameterised families.** Homogeneous parameter-variant families (steps fetching from the same external host or sharing a pure transform cycle) collapse into a `Family` tile that takes its first constituent step's resolved stage, and takes a group only when every constituent step shares the same authored group (otherwise left ungrouped).
2. **Layer 2 - Plumbing drawers.** Closed plumbing drawers hide their constituent plumbing steps and internal intermediates behind the outcome anchor node, rewiring external inputs straight to the anchor and surfacing quarantine or failure badges on the anchor.
3. **Layer 3 - Topological stage banding and two-level tiles.** Remaining nodes are partitioned into topological `StageBand`s (preserving DAG direction even when a later stage feeds back into an earlier stage name) and optional `GroupBand`s inside each stage. Closed stages render as stacked `StageTile` nodes (`Stage -> Group -> Step` drill-down); Brightfield draws no enclosing bounding-box hulls around open stages or groups, avoiding overlapping boxes on complex DAGs.

At rest, `FoldState::default_for` applies `AUTO_FOLD_STEP_THRESHOLD = 8` counted over non-plumbing steps:

- **At `<= 8` non-plumbing steps**, every stage and group opens expanded (plumbing drawers remain collapsed at rest). Small Protocols such as getting-started examples show all analytical steps immediately with zero extra clicks.
- **Above 8 non-plumbing steps**, `Acquire` and `Shape` stage bands default to collapsed while `Join`, `Model`, and `Publish` stay open so the analyst sees downstream outcomes first and drills into upstream preparation on demand.
- **Auto-expand on run failure.** When a Protocol run records a failed step or check, any enclosing stage, group, family, or plumbing drawer containing that failing step opens automatically so the failure is never hidden behind a folded tile or drawer.

## Navigator Spine in List and Thin widths

In `SpineWidth::List` (the rail's sheet is 248 pt wide by default and 160 pt at its narrowest; the rail itself, with the 9 pt of gaps round its sheet, is 257 pt and 169 pt), the Spine renders uniform left stage headers instead of bespoke model-first join curves or unjoined buckets (`model_first`, `UNJOINED_HEADING`, `join_curves`, and redundant `grid` view sub-rows are retired):

- **Left stage headers and groups.** Each stage band renders a collapsible header with its stage label and count, followed by optional group headers and rows.
- **Merged 1:1 `(Step, Asset)` rows.** When a step produces a single table or dataset, Spine merges the step and its output into one row carrying the asset name, row count, and status mark; step duration and timing move to row hover, the Step pane header, and the Run log. The row of a step kept and not saved reads `not recorded` in place of its row count, since its mark alone reads as any step not run. Multi-output steps remain a parent step row with indented child asset rows beneath it.
- **Plumbing drawer rows.** An outcome row with a plumbing drawer carries a collapsible drawer disclosure showing the plumbing count and trailing amber badges for quarantine rows or warnings. Clicking opens the drawer inline to expose raw loads, pre-join cleans, or publish gates.
- **Five-glyph `StepMark` and warnings.** The five status glyphs (not run, running, ok, failed, stale) are unchanged; warnings and quarantine counts sit as trailing amber badges rather than inventing extra status shapes.
- **What a warning badge counts.** A badge counts distinct warnings, so a Graph card and its Spine row agree and a collapsed tile counts everything under it once. A card also counts what its plumbing drawer holds, which the Spine shows on the drawer's own row. A mark about one table, or a statement arc could not read, shows on that table or statement and not on the step's other tables. A step's mark is also written on the tables the step makes, and is still one warning. The same words about two steps are two warnings; a warning about one table, such as two steps creating it, is one however many steps carry it. An issue no mark explains, an unread statement, a join warning and a flagged check each count, and failed rows are shown ahead of any count.
- **Shared `FoldState` across Spine, Graph and Model view.** `ProtocolDoc` and `ModelDoc` (`SpineOverride`) share one `FoldState`, so folding a stage, group, family, or plumbing drawer in the Spine updates the Graph and persists when switching between Grid, Chart, Model, and Graph views.
- **Header controls and `SpinePick`.** The Spine header provides `Compact` and `Expand all` controls (sized to remain legible down to 160 pt) alongside the `graph` chip. Temporary `SpinePick` mode (for example when picking a table for an operation) temporarily reveals candidate tables inside folded stages without mutating the analyst's resting `FoldState`.
- **`SpineWidth::Thin` preservation.** Thin width keeps one mark per step regardless of drawer or stage fold state, including the warning-ink outlined diamond with a centre dot for a non-empty quarantine table (`<table>__failed`) so failed rows are never hidden in Thin width.

## Open Graph cards and stacked tiles

Colour in Brightfield means only what kind of column something is: stages are told apart by word and symbol rather than hue. The Vello Graph renderer (`brightfield_render::asset_scene`), the Spine's stage header pill, collapsed stage and group tiles, and the Stage filter chips all share one neutral contrast-gated warm grey (`meridian-design`'s `StagePalette::custom` in both Light and Dark modes), while `StepMark` glyphs and status/warning colours stay unchanged:

- **Open cards.** Every open analytical card carries an explicit stage eyebrow in the shared neutral stage ink with a single `StepMark` beside the stage pill above the title, up to three automatic `KindBadge` pills (`Csv`, `Parquet`, `Json`, `Excel`, `Http`, `Dlt`, `Zip`, `Splink`, `Ml`, `FineType`, `Check`, `Python`, `Join`, `Sql`, `Shell`, `DuckDb`, `Chart`, `Dashboard`, `Report`) with a `+N` rollup badge when more than three apply, a trailing amber warning badge when warnings or quarantine rows exist, and a clickable plumbing-drawer footer strip on drawer anchors.
- **Expanded SQL CTE cards (`DESCRIBE` schema and `EXPLAIN` estimate).** When a SQL step's CTEs are expanded (`za`) on a trusted Protocol whose DuckDB database exists on disk, `brightfield_protocol::cte_measure` opens the database strictly read-only on a background worker (`window/cte_measure.rs`, coordinated through `ProtocolDbGate`), rewrites each parsed CTE's `WITH` prefix to `SELECT * FROM "<cte>"` without injecting `AS MATERIALIZED` or executing the query, and runs `DESCRIBE` and `EXPLAIN (FORMAT JSON)`. On the CTE card, the estimated row count sits in the metadata row marked explicitly as an estimate (`~20 rows (est.)`, never an exact materialised count) and the schema chip (`3 cols`) sits beside the `SQL` kind pill in the pill row (reserving space so it never collides with kind pills or warning badges). When a database is absent, an upstream table is missing, a CTE body failed to parse, or the Protocol is restricted or untrusted, the CTE stays honestly unmeasured.
- **Stacked tiles and pointer folding.** Collapsed `StageTile`, `GroupTile`, and `Family` tiles render with a stacked-card silhouette (`TILE_STACK_OFFSET`), summary counts, the shared neutral stage pill and kind pills (`Family` tiles use the same neutral stage border), and amber warning badges when issues exist. Clicking a tile's fold affordance or a card's drawer footer strip expands that fold in place (refolding is done with `za` on the drawer's anchor or member, or from the Spine's stage/group headers, drawer rows, or `Compact`); a double-click guard ensures double-clicking a table card to open its Grid never accidentally expands a neighbouring fold control.

## Idle edge flow dots and optional ambient background field

Because step runs finish too quickly for a run-driven animation to teach graph direction, an idle Protocol canvas moves a small neutral dot along each visible edge in the direction data flows (`crates/brightfield-render/src/asset_scene/motion.rs` and `crates/brightfield-shell/src/protocol/canvas_pane.rs`):

- **Chrome tokens only.** Resting flow dots take `meridian_design::semantic(dark).text.muted` (`AssetInk::flow_dot`), never the chart series palette; edges belonging to a picked step take `borders.focus` (`AssetInk::pick_edge()`), and edges dimmed by an active filter dim their dots by `FILTER_DIM_ALPHA`.
- **Two layers outside the cached Vello raster.** Both the flow dots (painted over edges at `Cards` and `Names` scales, omitted at `Stages`) and the optional curl-noise ambient vector field (painted behind the graph across the canvas viewport) are emitted directly through the pane painter. `CanvasKey` carries a boolean `transparent_canvas` flag (switching between opaque and transparent node-scene backdrops once when the ambient preference toggles) and no time term, so the Vello node texture is never re-encoded per animation frame.
- **Ambient field preference.** Off by default, toggled via **Preferences** -> **Protocol canvas** (`Off` / `On`) and stored in `preferences.json` under `protocol_canvas_ambient_field`.
- **Focus, modal, and Reduce motion gating.** Animation runs only while the window has keyboard focus, no modal overlay is open, and Reduce motion (`appearance::reduce_motion()`) is off. When the window loses focus or Reduce motion is active, no animation repaints are scheduled (returning to 0 fps idle), flow dots are omitted so the static arrowheads remain as the still frame, and an enabled ambient field holds a static frame. While a modal overlay is open over the graph, motion freezes in place behind the modal scrim with no background animation repaints until the overlay closes.

## Fitting the whole graph to its pane

`f` (`fit-graph`, also in the Graph ribbon tab, the View menu and the palette) draws the whole graph inside its pane, and `f` again returns it to full size with the selection in view. The fit is a state, not a single jump: it holds through folds, `t` flow flips, window resizes and the reload after a run or a save, and it never draws the graph above full size. The scale is `ProtocolDoc::graph_scale`, worked out from the pane's box and the layout, so the raster, the hit test and the focus ring read one number.

A card shrunk far enough is unreadable, so `GraphDetail::for_scale` in `crates/brightfield-render/src/asset_scene/detail.rs` picks one of three drawings:

| Scale | Drawing | What a click does |
| --- | --- | --- |
| 0.75 and up | The full cards, smaller, with their view chips and drawer strips | As at full size |
| 0.15 to 0.75 | Each node as its name, on a plane tinted by its step's mark | Selects or unfolds, as a card does |
| Under 0.15 | One shape per stage band, and a plain shape for a node no stage holds | Returns to full size at that stage's first node |

- **Cards stop at 0.75.** A card's name is then 8.25 points and its pills a little over 7; smaller than that, the name alone reads better.
- **No type under 8 points in the two smaller drawings.** A name takes as many lines as its box holds, is then cut in the middle, since neighbouring names mostly start alike and differ at the end, and is left off rather than set smaller. Hovering a node or a stage says its whole name.
- **Overlapping stages stay readable.** A stage's shape is the box round its nodes, so two can overlap: the smaller is drawn on top and takes the click, every name is drawn over every shape and sits at the top of its own box, and the ring goes round the selected node's whole stage.
- **The tint is the step's mark and nothing else.** It is the same `StepMark` the full card and the spine draw, so a step skipped because it is current reads as done and one edited since its run reads as stale at every scale. Stages keep the one neutral ink. A tile or a stage takes the worst mark it holds, in the order the spine rolls up a header, and a step that has not run is untinted.
- **The key is `f` because the chart's zoom has `=`, `-` and `0`.** One gesture was asked for, not a zoom range, and `f` frames a view in several 3D tools.
- **The window is still sized for the common states and clamped to the display.** Fitting scales what is in the pane; it does not bring a window's edge back on screen.

## Quick-chip filtering, lineage focus and keyboard flow

`brightfield_protocol::filter::evaluate_filter` always evaluates active predicates against the full uncollapsed `AssetGraph` (including expanded CTE working graphs and nodeless steps) and projects matches back onto the visible `FoldedGraph`:

- **Graph filter header.** When the Workflow Graph holds the canvas (and neither the Steps sheet nor an empty-Protocol placeholder is showing), `crates/brightfield-shell/src/protocol/filter_bar.rs` renders a bounded filter header at the top of the Graph canvas:
  - **Search and structured selectors (`Find step or table...`).** A plain single word runs case-insensitive substring matching across node labels, step names, authored groups, tags, operator names, stage labels, and kind badge labels. Typing any selector operator or qualifier switches to the structured graph selector grammar in `brightfield_protocol::selector`:
    - **Lineage traversal:** `+name` (upstream ancestors), `name+` (downstream descendants), `+name+` (both), `N+name` / `name+M` / `N+name+M` (depth-bounded hop counts), and `@name` (target, all downstream descendants, and every upstream ancestor feeding those descendants). Bare names resolve case-insensitively by exact node label, path basename, or step name first, falling back to exact file or dataset stem when none matches; `*` enables wildcard matching.
    - **Qualifiers:** `op:<name>` (or `op:<name>@<version>`) for catalog operators, `step:<name>`, `stage:<name>`, `group:<name>`, `tag:<name>`, `kind:<name>`, and `status:<state>` (`ok`, `failed`/`error`, `running`, `skipped`, `not_run`). Because an operator is drawn as a marked edge (or a validation shield on its guarded edge for `finetype_validate`) rather than a node of its own, `op:` and `step:` selectors record `matched_edge_steps` and `matched_shield_targets` on `FilterMatches` so both `asset_scene.rs` and `asset_scene/detail.rs` keep matched operator and shield edges at full ink even when upstream endpoints dim.
    - **Set algebra:** whitespace separates unions (`a b`) and commas separate intersections (`a,b`), and selectors compose with active Stage, Kind, Warnings, and Lineage focus chips.
    - **Inline diagnostics:** malformed selectors (dangling `+`, unknown `prefix:`, invalid `status:`) and unresolvable terms dim the non-matching graph and display a calm bounded inline warning notice inside the filter header band (and inside the expanded Spine filter strip) without overflowing narrow viewports. On a partial union (`valid +missing+`), valid matches stay full ink while the unresolved term is reported.
    - **Raster cache invalidation:** `ProtocolModel::filter_gen` advances whenever `FilterMatches` changes (including `visible_matches`, `matched_edge_steps`, `matched_shield_targets`, `hidden_match_counts`, and `selector_issue`) and is carried in both `CanvasKey` and `RailGraphKey`.
  - **Stage quick chips** (`All` plus each stage present in the Protocol's topological band order) and a **`Warnings`** toggle chip showing the distinct warning/quarantine count. A warning about one table, or a statement arc could not read, matches that table or statement, the step's own row, and the collapsed stage, group or drawer holding either, and not the step's other tables. A warning about the whole step matches everything the step makes. The chip counts each matching table, file or statement once, so a warning about a whole step counts everything the step makes, and it counts a warned step that makes nothing when its warning is not already on a counted item. A row that merges a step with its one table is that table's row, so it dims when the step's warning is about a different table, just as it shows no badge for it. An open stage or group header dims when every row under it does.
  - **Contextual Kind chips** on a second row, automatically hidden on single-kind Protocols (`<= 1` distinct `KindBadge`) so simple SQL-only Protocols stay uncluttered.
  - **One-click lineage strip** shown whenever a node is selected or lineage-anchored: `Upstream`, `Downstream`, `Both`, `Show all`, and `Clear`.
- **Non-destructive dimming and hidden-match pills.** Non-matching cards, edges, and Spine rows dim in place to `FILTER_DIM_ALPHA` (`0.22` opacity) instead of reflowing the layout. Collapsed tiles and drawer anchors that contain matching hidden nodes stay undimmed and display an `N matches` pill so the analyst knows where to drill in.
- **Compact Spine filter strip.** When the canvas holds a Protocol's Grid, Chart, or Step view rather than the Graph (and not the Model view or a Grid opened from the Model view), a compact `Filter` toggle chip sits in the Spine header and expands an inline Spine filter strip (search, stage chips, contextual kind chips, warnings toggle, clear) backed by the same `FilterState`.
- **Keyboard shortcuts and strict three-step `Escape` unwind.**
  - **`/` (`focus-jump`)** focuses the Graph filter search input (and is unavailable when the Graph filter header is hidden, such as on the Steps sheet or an empty Protocol).
  - **`za` (`toggle-fold`)** toggles the focused `StageTile`, `GroupTile`, `Family` tile, plumbing drawer, or SQL CTE expansion (cycling drawer then CTEs then closing both on a drawer anchor whose SQL declares CTEs; no-op under `Pick::Step`).
  - **`Enter`** expands a focused folded tile or opens the focused table or report.
  - **`Escape`** unwinds strictly in three steps inside Protocol view before yielding to outer window handlers (overlays, panel tiles):
    1. Blur and clear the filter search input if focused.
    2. Clear active lineage focus and filter chips if any filter is active.
    3. Close the Steps sheet if open.
  - **A reload of the same Protocol** (a run landing, a save, a step kept) keeps the search's focus along with its query and chips, so letters typed across a landing stay in the field and never reach the graph's keys. Opening another Protocol clears all three.
