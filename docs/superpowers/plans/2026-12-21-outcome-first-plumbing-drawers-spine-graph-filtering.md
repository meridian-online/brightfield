# Outcome-First Plumbing Drawers, Left Stage Headers, Hybrid Stage/Group Folding, and Quick-Chip Filtering Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver outcome-first plumbing drawers, uniform left stage headers in the Spine, two-level stage/group tile folding on the Graph canvas with explicit stage and kind pills, and zero-syntax quick-chip filtering with 1-click dimmed lineage focus across `brightfield-protocol`, `brightfield-render`, `brightfield-keys`, and `brightfield-shell`.

**Architecture:** Bump the pinned `arc` and `meridian-design` / `meridian-egui` revisions to bring optional `stage`/`group`/`tags` metadata and contrast-gated `StagePalette` tokens into Brightfield, then build a pure, deterministic 3-layer folding and filtering pipeline in `brightfield-protocol` (`stage.rs`, `collapse.rs`, `filter.rs`). Wire that single dynamic `FoldState` and `FilterState` across `ProtocolModel`, `ModelDoc`/`SpineOverride`, the Spine list rail (`SpineWidth::List`), Vello Graph cards/tiles (`asset_scene.rs` + `layout.rs`), and the quick-chip filter header (`filter_bar.rs`).

**Tech Stack:** Rust 1.95, `arc` (`arcform` rev `631dabf62e53a898ddef0fd40c5b3586452177a9`), `meridian-design` / `meridian-egui` (rev `d2f2f67624c50bdad05a292570eeaa157a65676d`), `egui` 0.35, `vello` 0.9, `cargo-nextest`, `cargo xtask ci`, Tart macOS VM for GUI verification.

**Spec:** Approved tagged step grouping, collapsible Spine/Graph views, and quick-chip filtering design (2026-12-20; folded into `docs/protocol-grouping-and-filtering.md` and sibling docs on completion).

## Global Constraints

- Public repository hygiene: zero private planning identifiers, spec-option shorthand labels, private repo names, local paths, or external vendor/product names in code, comments, UI copy, docs, commit messages, or PR text.
- Design tokens: every stage pill, folded-tile, plumbing-drawer, and filter-chip colour comes from `meridian-design` semantic tokens (`StagePalette`, `Semantic`) clearing 4.5:1 contrast in Light and Dark modes; zero literal hex values in `brightfield-shell` (`crates/brightfield-shell/tests/token_discipline.rs` scans `crates/brightfield-shell/src`) or in new stage/tile painting in `brightfield-render` (verified by unit tests checking `AssetInk` derives every stage ink from `meridian_design::semantic(dark).stages`).
- Preserve `meridian-design::marks::StepMark`'s 5 canonical glyphs unchanged; quarantine counts (`12 failed`) and validation warnings (`1 warn`) render solely as trailing amber badges on rows, drawers, and collapsed headers.
- Preserve `SpineWidth::Thin` on single-file drops unchanged; left stage headers and outcome-first folding apply to `SpineWidth::List`, `SpineWidth::Graph`, and `CanvasHolds::Graph`.
- Keep `finetype_validate` as an edge shield on both `graph.rs` and `contract_graph.rs` (never a Graph node); keep `frictionless_validate` without synthesising a new `AssetNode` in `contract_graph.rs`, while listing all three publish gates in the Spine's publish-gates drawer on both paths.
- Never fold small getting-started Protocols (`<= 8` non-plumbing steps) at rest; never hide failures (auto-expand enclosing stage/group/family/drawer on run failure); never draw axis-aligned hull rectangles around expanded Graph stages or groups.
- Keep `NAVIGATOR_RAIL_WIDTH = 248.0` default and `NAVIGATOR_RAIL_MIN_WIDTH = 160.0` minimum; bound dynamic sections cleanly with zero off-screen hit rects; keep every source file under 5,000 lines and zero `#[allow(clippy::too_many_arguments)]`.
- Run `cargo xtask ci --step fmt`, `--step clippy`, and touched tests (in their actual nextest suite: `--test shell` for `tests/shell.rs` modules and `--test gpu --test-threads 1` for `tests/gpu.rs` modules) before each commit, and `--step comment-citations` after each commit.

## Review Focus

1. **Authored getting-started Protocols with `raw_*` or `load_*` step names** (`examples/starts/nyc-yellow-taxi`, `examples/starts/palmer-penguins`, `examples/starts/epoch-ai-models`): must classify zero steps as plumbing and open with every stage expanded at rest (`<= 8` non-plumbing steps) — tested in Task 2 and Task 3.
2. **Interleaving DAGs that re-enter an earlier stage downstream** (`Acquire -> Shape -> Acquire -> Publish`): must emit two contiguous topological stage bands without inverting dependency edges or introducing cycles in `layout.rs` — tested in Task 3.
3. **Standalone contract views (`build_contract_view`) containing `finetype_validate` and `frictionless_validate`** where `frictionless_validate` has no `AssetNode` in `contract.assets`: `finetype_validate` remains an edge shield, `frictionless_validate` is listed in the Spine publish-gates drawer without synthesising a Graph `AssetNode`, and clicking it opens its report in the Inspector — tested in Task 2 and Task 6.
4. **Run failure inside a deeply collapsed path** (failed step inside a collapsed plumbing drawer inside a collapsed group inside a collapsed stage): reloading `ProtocolModel` after a run finishes preserves `FoldState` for the same Protocol and auto-expands every enclosing fold on the path to the failed step — tested in Task 3 and Task 5.
5. **Narrow 160 pt Spine width and document swaps with active quick-chip filters**: at 160 pt width, headers, `Compact`/`Expand all`, trailing amber badges, and row names stay bounded with zero off-screen hit rects; switching Protocols clears `FoldState` and `FilterState` so stale filters never dim the newly opened Protocol — tested in Task 5, Task 6, and Task 8.

---

### Task 1: Pin `arcform` and `meridian-design`, propagate step metadata, and update writers & `edgar_gleif`

**Files:**
- Modify: `Cargo.toml`, `Cargo.lock`
- Modify: `crates/brightfield-protocol/src/contract.rs`
- Modify: `crates/brightfield-protocol/src/graph.rs`
- Modify: `crates/brightfield-protocol/src/contract_graph.rs`
- Modify: `crates/brightfield-shell/src/own_files.rs`
- Modify: `crates/brightfield-shell/src/join_sync.rs`
- Modify: `examples/protocol/edgar_gleif/arcform.yaml`
- Test: `crates/brightfield-protocol/src/graph.rs`, `crates/brightfield-protocol/src/contract_graph.rs`, `crates/brightfield-shell/tests/inline_key_cleaning.rs`

**Interfaces:**
- Consumes: `arc::spec::{Step, StepReading, RecordedStep, OperationRequest, default_stage_for_operator, operator_catalog_names}` (rev `631dabf62e53a898ddef0fd40c5b3586452177a9`), `meridian_design::semantic::{StagePalette, StageInk}` (rev `d2f2f67624c50bdad05a292570eeaa157a65676d`).
- Produces:
  - `brightfield_protocol::contract::Narrative` adds `pub stage_authored: bool`, `pub group: Option<String>`, `pub tags: Vec<String>` (all `#[serde(default, ...)]`).
  - `brightfield_protocol::graph::Seam` adds `pub stage: Option<String>`, `pub stage_authored: bool`, `pub group: Option<String>`, `pub tags: Vec<String>`.
  - `brightfield_protocol::contract_graph::StepView` adds `pub stage: Option<String>`, `pub stage_authored: bool`, `pub group: Option<String>`, `pub tags: Vec<String>`.
  - `own_files.rs` emits `stage: acquire`, `group: ingest/<table>`, `tags: [plumbing]` on generated `load_*`, `silver_*`, `failed_*` steps.
  - `join_sync.rs` emits `stage: join`, `group: join/<join_step>`, `tags: [plumbing, pre-join]` on generated `*_clean_keys` steps and `stage: join` on generated join steps.

- [ ] **Step 1: Bump git rev pins in `Cargo.toml` and update `Cargo.lock`**

Update `Cargo.toml`:
- `arc`: `rev = "631dabf62e53a898ddef0fd40c5b3586452177a9"`
- `meridian-design` and `meridian-egui`: `rev = "d2f2f67624c50bdad05a292570eeaa157a65676d"`
Run `cargo update -p arcform -p meridian-design -p meridian-egui` and update any existing struct initialisers of `RecordedStep` / `OperationRequest` across the workspace (`stage: None, group: None, tags: Vec::new()`) so the workspace compiles cleanly.

- [ ] **Step 2: Write failing tests for metadata propagation in `brightfield-protocol`**

Add unit tests in `crates/brightfield-protocol/src/graph.rs` and `contract_graph.rs`:
- `seam_carries_authored_stage_group_and_tags_from_reading`: parses a manifest with explicit `stage: join`, `group: sec_entities`, `tags: [plumbing, pre-join]` and an unauthored `http_fetch@1` step; asserts `Seam.{stage, stage_authored, group, tags}` on both `build_graph` and `build_graph_from_reading`.
- `contract_view_propagates_narrative_stage_group_and_tags`: parses a `b5/1` contract JSON containing `stage`, `stage_authored`, `group`, and `tags` (and a legacy `b5/1` contract omitting those three optional fields); asserts both parse cleanly and populate `Seam` and `StepView`.

- [ ] **Step 3: Run failing tests**

Run: `cargo nextest run -p brightfield-protocol seam_carries_authored_stage_group_and_tags_from_reading contract_view_propagates_narrative_stage_group_and_tags`
Expected: FAIL (fields not present on `Narrative`, `Seam`, `StepView`).

- [ ] **Step 4: Propagate `stage`, `stage_authored`, `group`, `tags` through `Narrative`, `Seam`, and `StepView`**

Update:
- `crates/brightfield-protocol/src/contract.rs::Narrative` with `#[serde(default, skip_serializing_if = "std::ops::Not::not")] pub stage_authored: bool`, `#[serde(default, skip_serializing_if = "Option::is_none")] pub group: Option<String>`, `#[serde(default, skip_serializing_if = "Vec::is_empty")] pub tags: Vec<String>`.
- `crates/brightfield-protocol/src/graph.rs::Seam` and both `decode_step` / `decode_step_from_reading` (using `step.stage`, `arc::spec::default_stage_for_operator`, `step.group`, `step.tags`, or `reading.stage`, `reading.stage_authored`, `reading.group`, `reading.tags`).
- `crates/brightfield-protocol/src/contract_graph.rs::build_contract_view` to forward `step.narrative`'s four fields onto both `Seam` and `StepView`.

- [ ] **Step 5: Update `own_files.rs`, `join_sync.rs`, and `examples/protocol/edgar_gleif/arcform.yaml`**

- In `crates/brightfield-shell/src/own_files.rs`: write `stage: acquire`, `group: ingest/<table>`, `tags: [plumbing]` when creating `load_<table>`, `silver_<table>`, and `failed_<table>` steps in `write_of`, `add_sources_with`, and `write_silver`. Add a unit test asserting newly generated steps carry those fields and round-trip through `arc::spec::load_manifest`.
- In `crates/brightfield-shell/src/join_sync.rs`: pass `stage: Some("join")`, `group: Some(format!("join/{join_step}"))`, `tags: vec!["plumbing", "pre-join"]` when recording pre-join key-clean (`*_clean_keys`) steps, and `stage: Some("join")` when recording join steps in `materialise_model_join` and `record_grid_join_with_cleaning`. Add/extend test assertions in `crates/brightfield-shell/tests/inline_key_cleaning.rs` checking the emitted YAML carries `stage`, `group`, and `tags`.
- In `examples/protocol/edgar_gleif/arcform.yaml`: add explicit `stage:` and `group:` metadata preserving comments and execution order:
  - `fetch_edgar`, `fetch_cik_lookup`: `stage: acquire`, `group: sec_entities`
  - `build_sec_entities`, `export_sec_entities`: `stage: shape`, `group: sec_entities`
  - `fetch_gleif`, `fetch_gleif_sec_registrations`: `stage: acquire`, `group: gleif_register`
  - `fetch_ncen_*`, `extract_ncen_*`: `group: sec_ncen` (explicit `stage: acquire` on fetches, `stage: shape` on extracts — keeping cross-stage family inheritance testable)
  - `load`: `stage: shape`
  - `resolve`: `stage: model`
  - `tier`: `stage: join`
  - `package`, `export_edgar_gleif`, `validate`, `describe`: `stage: publish`

- [ ] **Step 6: Verify and commit**

Run:
```bash
cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo nextest run -p brightfield-protocol && cargo nextest run -p brightfield-shell --test shell inline_key_cleaning::
```
Expected: PASS.
Commit changes and run `cargo xtask ci --step comment-citations`.

---

### Task 2: Stage resolution, automatic `KindBadge`, and outcome-first plumbing detection (`brightfield-protocol`)

**Files:**
- Create: `crates/brightfield-protocol/src/stage.rs`
- Modify: `crates/brightfield-protocol/src/lib.rs`
- Test: `crates/brightfield-protocol/src/stage.rs`

**Interfaces:**
- Consumes: `AssetGraph`, `AssetNode`, `AssetKind`, `Seam`, `SeamKind`, `arc::spec::{default_stage_for_operator, operator_catalog_names}`.
- Produces (re-exported from `brightfield_protocol`):
  - `pub enum ResolvedStage { Acquire, Shape, Join, Model, Publish, Custom(String) }` with `canonical_rank(&self) -> u8`, `display_label(&self) -> Cow<'_, str>`, `palette_key(&self) -> &str`, `from_raw(raw: &str) -> Self`.
  - `pub enum KindBadge { Csv, Parquet, Json, Excel, Http, Dlt, Zip, Splink, Ml, FineType, Check, Python, Join, Sql, Shell, DuckDb, Chart, Dashboard, Report }` with `label(&self) -> &'static str`.
  - `pub enum PlumbingKind { Ingest, PreJoin, PublishGate }`
  - `pub struct PlumbingDrawer { pub anchor: AssetId, pub kind: PlumbingKind, pub label: String, pub steps: Vec<StepId>, pub hidden_nodes: Vec<AssetId>, pub kinds: Vec<KindBadge> }`
  - `pub struct ClassificationInput<'a> { pub sql_sources: &'a BTreeMap<StepId, String>, pub source_steps: &'a BTreeSet<StepId> }`
  - `pub struct GraphClassification { pub node_stages: BTreeMap<AssetId, ResolvedStage>, pub step_stages: BTreeMap<StepId, ResolvedStage>, pub node_kinds: BTreeMap<AssetId, Vec<KindBadge>>, pub step_kinds: BTreeMap<StepId, Vec<KindBadge>>, pub drawers: BTreeMap<AssetId, PlumbingDrawer>, pub step_to_drawer_anchor: BTreeMap<StepId, AssetId> }`
  - `pub fn classify_graph(graph: &AssetGraph, input: &ClassificationInput<'_>) -> GraphClassification`
  - `pub fn rollup_kinds(kinds: impl IntoIterator<Item = KindBadge>, max_shown: usize) -> (Vec<KindBadge>, usize)`

- [ ] **Step 1: Write failing tests in `crates/brightfield-protocol/src/stage.rs`**

Write unit tests pinning every classification rule and Review Focus items 1 & 3:
- `operator_default_stages_match_arcform_catalog`: iterates `arc::spec::operator_catalog_names()` verifying every catalog operator's resolved stage matches `arc::spec::default_stage_for_operator` (with `run_protocol` falling back cleanly), and confirms unauthored mid-pipeline `parquet_export` (`AssetKind::File` consumed downstream) resolves to `Shape` while terminal `AssetKind::Dataset` resolves to `Publish`.
- `sql_join_and_clean_keys_resolve_to_join_and_attach_pre_join_drawer`: verifies `-- brightfield-clean-keys:` and `-- brightfield-join:` / `-- operation:` `join-tables` resolve to `Join`, and the pre-join key-clean step attaches as a `PlumbingKind::PreJoin` drawer on the consuming join node.
- `legacy_own_files_ingest_chain_folds_while_getting_started_raw_steps_stay_unfolded`: verifies a legacy `load_countries -> raw_countries -> silver_countries -> countries (+ failed_countries -> countries__failed)` chain without `tags:` attaches to `countries` (in `Acquire`), while authored `examples/starts/nyc-yellow-taxi/arcform.yaml`, `examples/starts/palmer-penguins/arcform.yaml`, and `examples/starts/epoch-ai-models/arcform.yaml` (carrying `raw_trips`, `raw_penguins`, and `raw_models`) produce **zero** plumbing drawers.
- `publish_gates_attach_to_terminal_dataset_on_both_manifest_and_contract_paths`: verifies on both `build_graph` and `build_contract_view` that `finetype_validate` stays `edge.shield == true` (zero Graph node), `datapackage_describe` (`datapackage.json`) and manifest-path `frictionless_validate` (`#effect` node) enter `drawer.hidden_nodes`, and all three gate steps appear in `drawer.steps` on both paths without synthesising any `AssetNode` in `contract_graph.rs`.
- `automatic_kind_badges_and_rollup_cap`: verifies CSV/Parquet/JSON/Excel/HTTP/DLT/Zip/Splink/ML/FineType/Check/Python/Join/SQL/Shell/DuckDB/Chart/Dashboard/Report badge derivation and `rollup_kinds(..., 3)` returning `(3 distinct badges, overflow)`.

- [ ] **Step 2: Run failing tests**

Run: `cargo nextest run -p brightfield-protocol stage::`
Expected: FAIL (`stage` module does not exist).

- [ ] **Step 3: Implement `crates/brightfield-protocol/src/stage.rs` and re-export from `lib.rs`**

Implement `classify_graph` with deterministic `BTreeMap`/`BTreeSet` iteration (zero `HashMap` on order-bearing paths):
- Stage resolution follows the exact 4-tier priority order: (1) authored `seam.stage` (`stage_authored == true`), (2) operator default via `arc::spec::default_stage_for_operator` with mid-pipeline `parquet_export` -> `Shape` vs terminal `Dataset` -> `Publish`, (3) SQL/Brightfield classification (`own_files` ingest chains + clean tables -> `Acquire`; join / pre-join key-clean headers -> `Join`; `check:`/`measure:` -> checked table's stage else `Publish`; other SQL/command -> `Shape`), (4) synthetic nodes (`Chart`/`Dashboard`/`Report`/terminal `Dataset` -> `Publish`).
- Plumbing detection checks explicit `"plumbing"` tag OR structural legacy patterns:
  - Ingest: `load_<table>` producing `raw_<table>` paired with `silver_<table>` (+ optional `failed_<table>`), or steps in `input.source_steps`, attaching source file + `load_*` + `raw_*` + `silver_*` + `failed_*` + `*__failed` to clean output `<table>`.
  - Pre-join: `tags` contains `"pre-join"` or SQL carries `-- brightfield-clean-keys:`, attaching to the consuming join step's primary output node.
  - Publish gates: `finetype_validate`, `frictionless_validate`, `datapackage_describe` targeting a terminal `AssetKind::Dataset` (or its `datapackage.json`), attaching to that `Dataset` node.
- Drawer labels follow exact concise wording (`"3 ingest steps"`, `"1 pre-join key clean"`, `"2 publish gates"`, pluralised cleanly).

- [ ] **Step 4: Verify and commit**

Run: `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo nextest run -p brightfield-protocol`
Expected: PASS.
Commit and run `cargo xtask ci --step comment-citations`.

---

### Task 3: Unified dynamic `FoldState`, 3-layer `fold_graph`, topological stage banding, and quick-chip `filter.rs` (`brightfield-protocol`)

**Files:**
- Modify: `crates/brightfield-protocol/src/graph.rs`
- Modify: `crates/brightfield-protocol/src/collapse.rs`
- Create: `crates/brightfield-protocol/src/filter.rs`
- Modify: `crates/brightfield-protocol/src/lib.rs`
- Modify (minimal compiling match arms until Task 4): `crates/brightfield-protocol/src/layout.rs`, `crates/brightfield-protocol/src/panel.rs`, `crates/brightfield-render/src/asset_scene.rs`, `crates/brightfield-shell/src/protocol/` (anywhere exhaustive on `AssetKind`)
- Test: `crates/brightfield-protocol/src/collapse.rs`, `crates/brightfield-protocol/src/filter.rs`

**Interfaces:**
- Consumes: `stage::{classify_graph, ClassificationInput, GraphClassification, KindBadge, PlumbingDrawer, ResolvedStage}`, `cte::explode_ctes`.
- Produces (re-exported from `brightfield_protocol`):
  - `AssetKind::StageTile`, `AssetKind::GroupTile`.
  - `AssetNode` carries `pub stage: Option<ResolvedStage>`, `pub group: Option<String>`, `pub kinds: Vec<KindBadge>`, `pub plumbing_drawer: Option<PlumbingDrawer>`, `pub tile_steps: Vec<StepId>`, `pub tile_group_count: Option<usize>`.
  - `pub struct FoldState { pub open_stages: BTreeSet<String>, pub open_groups: BTreeSet<String>, pub open_families: BTreeSet<String>, pub open_drawers: BTreeSet<AssetId>, pub cte_expanded: BTreeSet<StepId> }`
  - `pub struct GroupBand { pub id: String, pub name: String, pub stage_band_id: String, pub step_ids: Vec<StepId>, pub node_ids: Vec<AssetId> }`
  - `pub struct StageBand { pub id: String, pub stage: ResolvedStage, pub ordinal: usize, pub step_ids: Vec<StepId>, pub node_ids: Vec<AssetId>, pub groups: Vec<GroupBand> }`
  - `pub struct FoldedGraph { pub graph: AssetGraph, pub bands: Vec<StageBand>, pub classification: GraphClassification, pub full_to_visible: BTreeMap<AssetId, AssetId>, pub step_to_visible: BTreeMap<StepId, AssetId>, pub non_plumbing_step_count: usize }`
  - `pub const AUTO_FOLD_STEP_THRESHOLD: usize = 8;`
  - `impl FoldState`: `default_for(graph_full, input) -> Self`, `expand_all(folded) -> Self`, `reset_compact(graph_full, input) -> Self`, `auto_expand_failed(&mut self, graph_full, input, failed_steps: &BTreeSet<StepId>) -> bool`, `toggle_stage`, `toggle_group`, `toggle_family`, `toggle_drawer`, `toggle_cte`.
  - `pub fn fold_graph(graph_full: &AssetGraph, input: &ClassificationInput<'_>, state: &FoldState) -> FoldedGraph`
  - `pub fn topological_stage_bands(graph: &AssetGraph, classification: &GraphClassification) -> Vec<StageBand>`
  - In `filter.rs`:
    - `pub enum LineageDirection { Upstream, Downstream, Both }`
    - `pub struct FilterState { pub query: String, pub stage: Option<ResolvedStage>, pub kind: Option<KindBadge>, pub warnings_only: bool, pub lineage_anchor: Option<AssetId>, pub lineage_dir: Option<LineageDirection> }`
    - `pub struct FilterSignals<'a> { pub statuses: &'a BTreeMap<StepId, SeamStatus>, pub quarantine_rows: &'a BTreeMap<AssetId, u64>, pub warning_steps: &'a BTreeSet<StepId> }`
    - `pub struct FilterMatches { pub active: bool, pub matched_full_nodes: BTreeSet<AssetId>, pub visible_matches: BTreeSet<AssetId>, pub hidden_match_counts: BTreeMap<AssetId, usize> }`
    - `pub fn evaluate_filter(graph_full: &AssetGraph, folded: &FoldedGraph, signals: &FilterSignals<'_>, filter: &FilterState) -> FilterMatches`

- [ ] **Step 1: Write failing tests in `collapse.rs` and `filter.rs`**

Write unit tests covering:
- `edgar_gleif_default_fold_and_two_level_drilldown`: loads `examples/protocol/edgar_gleif/arcform.yaml`, verifies resting `FoldState::default_for` collapses `Acquire` and `Shape` into `StageTile`s while keeping `Join`, `Model`, `Publish` open; opening `Acquire` reveals `GroupTile`s (`sec_entities`, `gleif_register`, `sec_ncen`); opening `sec_ncen` reveals the cross-stage `Family` tile inheriting `Acquire` stage; opening the `Family` reveals individual steps; opening the publish-gates drawer restores `datapackage.json` while keeping `finetype_validate` as an edge shield.
- `large_synthetic_protocol_folds_acquire_and_shape_above_threshold`: constructs a synthetic 10-step Protocol spanning `Acquire`, `Shape`, `Join`, `Model`, `Publish`, and a custom stage `"audit"` (independent of `edgar_gleif`); verifies `FoldState::default_for` folds `Acquire` and `Shape` bands (and groups within them) while leaving `Join`, `Model`, `Publish`, and `Custom("audit")` expanded, and an 8-step variant opens every stage expanded.
- `multi_table_drop_collapses_plumbing_drawers_keeping_outcome_nodes`: two CSV ingest chains + pre-join key-clean step + join stay `<= 8` non-plumbing steps (all stages open) with plumbing drawers collapsed at rest.
- `small_getting_started_protocols_open_fully_expanded`: `examples/starts/nyc-yellow-taxi/arcform.yaml` (`<= 8` non-plumbing steps) has all stages open and zero folded tiles.
- `topological_stage_bands_split_reentering_stage_without_inverting_edges` (Review Focus #2): constructs `Acquire(a) -> Shape(b) -> Acquire(c) -> Publish(d)`; asserts two distinct `Acquire` bands (`band.0` before `Shape`, `band.2` after `Shape`) and zero backward edges between bands.
- `auto_expand_failed_opens_enclosing_stage_group_family_and_drawer` (Review Focus #4): marks a step inside a collapsed `ingest/*` drawer and a step inside `sec_ncen` inside collapsed `Acquire` as failed; asserts `auto_expand_failed` returns `true` and makes both failed steps directly visible in `fold_graph`.
- `fold_graph_is_deterministic_and_idempotent`: verifies identical input yields byte-identical node/edge order and re-folding does not duplicate tiles or edges.
- `filter_lineage_traverses_uncollapsed_graph_and_counts_hidden_matches`: on `edgar_gleif` with `Acquire` collapsed, runs substring search for `"ncen"` and `LineageDirection::Upstream` from `edgar_gleif.parquet`; asserts `Acquire` `StageTile` stays undimmed (`visible_matches` contains it) with accurate `hidden_match_counts[acquire_tile] > 0`, while unrelated nodes are absent from `visible_matches`.
- `filter_warnings_only_matches_failed_and_quarantine_anchors`: asserts `warnings_only: true` matches failed steps, warning steps, and anchors whose collapsed plumbing drawer holds non-zero quarantine rows.

- [ ] **Step 2: Run failing tests**

Run: `cargo nextest run -p brightfield-protocol collapse:: filter::`
Expected: FAIL (types/functions not yet implemented).

- [ ] **Step 3: Implement `AssetKind::{StageTile, GroupTile}`, `FoldState`, `fold_graph`, `topological_stage_bands`, and `filter.rs`**

Implement cleanly in `graph.rs`, `collapse.rs`, and `filter.rs`:
- **Default-fold rule in `FoldState::default_for(graph_full, input)`**:
  1. Plumbing drawers always start collapsed (`open_drawers` empty).
  2. Count non-plumbing steps (`non_plumbing_step_count = graph_full.seams.len() - plumbing_steps.len()`).
  3. If `non_plumbing_step_count <= AUTO_FOLD_STEP_THRESHOLD` (8): add every `StageBand::id` to `open_stages` and every `GroupBand::id` to `open_groups` (so small getting-started and two-table Protocols open all stages and groups expanded at rest).
  4. If `non_plumbing_step_count > AUTO_FOLD_STEP_THRESHOLD` (8): keep `Acquire` and `Shape` stage bands collapsed (absent from `open_stages`, and their `GroupBand::id`s absent from `open_groups` so opening `Acquire`/`Shape` first lands on named `GroupTile`s), while adding `Join`, `Model`, `Publish`, and `Custom(_)` stage bands (and their groups) to `open_stages` / `open_groups`.
- **Three composable fold layers in `fold_graph`**:
  - Layer 1 (parameterised families): preserve `collapse_families_except`, assigning the `Family` tile the resolved stage (and shared `group:`, if all members share it) of its first step.
  - Layer 2 (plumbing drawers): for each anchor whose id is NOT in `state.open_drawers`, remove `drawer.hidden_nodes` and internal seams, attach `drawer` onto the anchor's `AssetNode::plumbing_drawer`, and retarget external edges to `anchor` (deduplicating self-loops and preserving `shield: true` edges).
  - Layer 3 (stage and group bands): compute `topological_stage_bands` via Kahn topological sort with `ResolvedStage::canonical_rank()` + stage name tie-breaker; for each collapsed `StageBand` replace its nodes with one `AssetKind::StageTile`; for each open `StageBand` with authored `group:`s, replace each collapsed `GroupBand` with one `AssetKind::GroupTile`. Record `full_to_visible` and `step_to_visible` maps across all three layers.
- Populate `AssetNode.{stage, group, kinds, tile_steps, tile_group_count}` on every surviving node.
- Add minimal compiling match arms for `AssetKind::StageTile | AssetKind::GroupTile` in `layout.rs`, `panel.rs`, `asset_scene.rs`, and `brightfield-shell` (delegating to `Family` until Task 4).
- In `filter.rs`, implement `evaluate_filter` running BFS over `graph_full.edges` for `Upstream`/`Downstream`/`Both`, intersecting with substring/stage/kind/warnings predicates, and projecting onto `folded.full_to_visible` to populate `visible_matches` and `hidden_match_counts`.

- [ ] **Step 4: Verify and commit**

Run: `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo nextest run -p brightfield-protocol`
Expected: PASS.
Commit and run `cargo xtask ci --step comment-citations`.

---

### Task 4: Graph layout geometry and Vello card/tile rendering with `StagePalette` (`brightfield-protocol/src/layout.rs`, `brightfield-render`)

**Files:**
- Modify: `crates/brightfield-protocol/src/layout.rs`
- Modify: `crates/brightfield-render/src/ink.rs`
- Modify: `crates/brightfield-render/src/asset_scene.rs`
- Test: `crates/brightfield-protocol/src/layout.rs`, `crates/brightfield-render/src/asset_scene.rs`

**Interfaces:**
- Consumes: `AssetKind::{StageTile, GroupTile}`, `AssetNode.{stage, kinds, plumbing_drawer, tile_steps, tile_group_count}`, `meridian_design::semantic::{StagePalette, StageInk}`, `FilterMatches`.
- Produces:
  - `Layout::drawer_rects: BTreeMap<AssetId, Rect>` (hit-test rect for each anchor's collapsed plumbing drawer footer strip).
  - `AssetInk::stages` + `pub fn stage_ink(&self, stage: &ResolvedStage) -> (Color, Color, Color)` resolved strictly via `meridian_design::semantic(dark).stages.for_stage(stage.palette_key())`.
  - `GraphMarks<'a>` adds optional `filter_matches: Option<&'a FilterMatches>`, `row_counts: Option<&'a BTreeMap<AssetId, u64>>`, `warning_badges: Option<&'a BTreeMap<AssetId, String>>`.

- [ ] **Step 1: Write failing tests in `layout.rs` and `asset_scene.rs`**

- In `crates/brightfield-protocol/src/layout.rs`:
  - `layout_sizes_stage_group_tiles_and_drawer_footer_rects_without_overlap`: builds a folded graph with an open card carrying a collapsed `PlumbingDrawer`, a `StageTile`, and a `GroupTile`; asserts every `layout.positions` rect is pairwise disjoint and `layout.drawer_rects[&anchor]` lies strictly inside `layout.positions[&anchor]`.
- In `crates/brightfield-render/src/asset_scene.rs`:
  - `asset_ink_resolves_all_stage_palettes_in_light_and_dark`: verifies `AssetInk::for_mode(false)` and `AssetInk::for_mode(true)` map all 5 canonical stages plus `Custom("audit")` directly from `meridian_design::semantic(dark).stages` with exact colour equality (`crate::ink::ink`).
  - `render_folded_tiles_open_stage_cards_and_dimmed_filter_in_both_modes`: renders a scene containing a `StageTile`, `GroupTile`, open card with stage eyebrow + `Kind` pills + plumbing drawer footer + amber warning badge + dimmed non-matching node + collapsed tile with hidden match count in Light and Dark modes without panicking and emitting non-empty scene geometry.

- [ ] **Step 2: Run failing tests**

Run: `cargo nextest run -p brightfield-protocol layout:: && cargo nextest run -p brightfield-render asset_scene::`
Expected: FAIL.

- [ ] **Step 3: Update `layout.rs`, `ink.rs`, and `asset_scene.rs`**

- `crates/brightfield-protocol/src/layout.rs`:
  - Update `node_width` and `node_height` to reserve room for the open-card eyebrow (`[Stage pill] [StepMark]`), title + metadata, bottom `Kind` pill row, and footer plumbing disclosure strip (`DRAWER_STRIP_HEIGHT = 22.0`) when `node.plumbing_drawer.is_some()`.
  - Size `AssetKind::StageTile` and `AssetKind::GroupTile` as stacked-edge tiles (so `[Stage pill] [×N]`, title/summary, and up to 3 rolled-up `Kind` pills fit cleanly).
  - Compute `Layout::drawer_rects` directly from the final placed `Rect` of each anchor node with `plumbing_drawer.is_some()`.
- `crates/brightfield-render/src/asset_scene.rs`:
  - Resolve `StagePalette` in `AssetInk::for_mode(dark)` via `crate::ink::ink` (zero hardcoded colour literals).
  - Paint open cards with an explicit `[Stage pill]` eyebrow (`StageInk` fill/border/foreground) beside the single `StepMark` glyph, title, optional row-count/summary line, bottom automatic `Kind` pills + trailing amber warning badge, and footer disclosure strip (`▸ <drawer.label>   Expand`) when `plumbing_drawer.is_some()`.
  - Paint `StageTile` and `GroupTile` as stacked-edge tiles with `[Stage pill] [×N]`, summary, rolled-up `Kind` pills, worst status/warning badge, and optional quiet `N matches` pill when `filter_matches` reports hidden matches.
  - When `filter_matches.is_some_and(|m| m.active)` and a node is not in `m.visible_matches`, render the node and its incident edges at ~22% opacity in place (using `ink_with_alpha` / layer alpha) without shifting coordinates.

- [ ] **Step 4: Verify and commit**

Run: `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo nextest run -p brightfield-protocol -p brightfield-render`
Expected: PASS.
Commit and run `cargo xtask ci --step comment-citations`.

---

### Task 5: Unified `ProtocolModel` fold/filter state, retiring `chain_contracted` & `scope_graph`, and keyboard/focus unwind (`brightfield-shell`, `brightfield-keys`)

**Files:**
- Modify: `crates/brightfield-shell/src/protocol.rs`
- Modify: `crates/brightfield-shell/src/protocol/load.rs`
- Modify: `crates/brightfield-shell/src/protocol/nav.rs`
- Modify: `crates/brightfield-shell/src/protocol/run_state.rs`
- Modify: `crates/brightfield-shell/src/window/run.rs`
- Modify: `crates/brightfield-shell/src/window/keys.rs`
- Modify: `crates/brightfield-shell/src/window/frame.rs`
- Modify: `crates/brightfield-shell/src/window/apply.rs`
- Modify (minimal compile adaptation until Task 6): `crates/brightfield-shell/src/protocol/spine.rs`, `crates/brightfield-shell/src/window/model_pane.rs`
- Modify: `crates/brightfield-keys/src/registry.rs` (if command descriptions/bindings reference retired modes)
- Test: `crates/brightfield-shell/src/protocol/nav.rs`, `crates/brightfield-shell/tests/availability.rs`, `crates/brightfield-shell/tests/workflow_graph_baseline.rs`

**Interfaces:**
- Consumes: `FoldState`, `FoldedGraph`, `fold_graph`, `FilterState`, `FilterMatches`, `evaluate_filter`, `ClassificationInput`.
- Produces on `ProtocolModel`:
  - `pub fold_state: FoldState`, `pub folded: FoldedGraph`, `pub filter: FilterState`, `pub filter_matches: FilterMatches`, `pub filter_search_focused: bool`.
  - `pub fn rebuild_folded(&mut self)` (recomputes `folded`, `filter_matches`, and `recompute_layout()`, maintaining focus/selection projection cleanly).
  - `pub fn reset_compact(&mut self)` and `pub fn expand_all_folds(&mut self)`.
  - `pub fn toggle_stage_fold(&mut self, band_id: &str)`, `pub fn toggle_group_fold(&mut self, group_id: &str)`, `pub fn toggle_family_fold(&mut self, family_id: &str)`, `pub fn toggle_drawer_fold(&mut self, anchor: &str)`.
  - `pub fn apply_run_failure_auto_expand(&mut self) -> bool`.
  - `pub fn set_filter_query(&mut self, query: String)`, `pub fn set_filter_stage(&mut self, stage: Option<ResolvedStage>)`, `pub fn set_filter_kind(&mut self, kind: Option<KindBadge>)`, `pub fn toggle_filter_warnings(&mut self)`, `pub fn set_lineage_focus(&mut self, anchor: Option<AssetId>, dir: Option<LineageDirection>)`, `pub fn clear_filters(&mut self)`.
  - Strict `Escape` unwind method `pub fn escape_step(&mut self) -> bool` handling: (1) blur/clear search input if focused -> (2) clear active lineage focus or filter chips -> (3) close `show_sheet` (letting outer window handler close overlays if none of 1-3 was active).

- [ ] **Step 1: Write failing tests for unified `FoldState`, failure auto-expand, document-swap reset, and keyboard unwind**

Add tests verifying:
- `za` toggles whichever `StageTile`, `GroupTile`, `Family` tile, plumbing anchor, or multi-CTE SQL node is focused, and syncs across Spine and Graph.
- `Enter` expands a focused folded tile or opens a focused tabular/report node's Grid/Report (no `scope_graph` re-layout).
- `/` focuses `filter_search_focused` in Protocol Graph/Spine context.
- `Escape` unwinds strictly in order: (1) search focus/text -> (2) active lineage focus / filter chips -> (3) `show_sheet` -> outer overlay.
- `land_run` preserves `FoldState` for the same Protocol dir and calls `apply_run_failure_auto_expand()` when any step has `SeamStatus::Failed` (Review Focus #4).
- Switching to another Protocol (`open` with a different protocol dir / `documents_changed`) resets `FoldState` to `default_for` and clears `FilterState` (Review Focus #5).

- [ ] **Step 2: Run failing tests**

Run: `cargo nextest run -p brightfield-shell --lib protocol::`
Expected: FAIL.

- [ ] **Step 3: Refactor `ProtocolModel`, `nav.rs`, `run.rs`, and `keys.rs`**

- Remove `graph_collapsed`, `graph_contracted`, `display_expanded`, `spine_expanded`, `chain_contracted`, and `scope_graph` from `ProtocolModel` (keeping `graph_full` as the single source of truth).
- Store `sql_sources: BTreeMap<StepId, String>` and `source_steps: BTreeSet<StepId>` on `ProtocolInputs` / `ProtocolModel` so `ClassificationInput` is always ready for `fold_graph`.
- Update `ProtocolModel::displayed_graph(&self) -> &AssetGraph` to return `&self.folded.graph`.
- Update `protocol/spine.rs::spine_graph` and `window/model_pane.rs` minimally to read `&self.folded.graph` so the workspace compiles cleanly between Task 5 and Task 6.
- Update `window/run.rs::land_run` so reloading the same Protocol dir carries over the user's `FoldState` (and `FilterState`) and runs `apply_run_failure_auto_expand()`; opening a different Protocol dir resets both.
- Update `window/keys.rs` and `protocol/nav.rs` for `/`, `Enter`, `za`, and the 3-step `Escape` unwind order. Update `brightfield-keys` descriptions/registry if `protocol-drill-in` / `toggle-fold` copy references retired `scope_graph` or `chain_contracted`.

- [ ] **Step 4: Verify and commit**

Run:
```bash
cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo nextest run -p brightfield-keys && cargo nextest run -p brightfield-shell --lib protocol:: && cargo nextest run -p brightfield-shell --test shell availability:: && cargo nextest run -p brightfield-shell --test gpu --test-threads 1 workflow_graph_baseline::
```
Expected: PASS.
Commit and run `cargo xtask ci --step comment-citations`.

---

### Task 6: Uniform left stage headers in Spine (`SpineWidth::List`), shared `FoldState` in `ModelDoc`/`SpineOverride`, and retiring `model_first`/`UNJOINED_HEADING`/`join_curves` (`brightfield-shell`)

**Files:**
- Modify: `crates/brightfield-shell/src/protocol/spine.rs`
- Modify: `crates/brightfield-shell/src/protocol/outline_pane.rs`
- Modify: `crates/brightfield-shell/src/window/model_pane.rs`
- Modify: `crates/brightfield-shell/src/window/frame.rs`
- Modify: `crates/brightfield-shell/src/protocol.rs` (`SpineOverride`, `SpineRowDrawn`)
- Modify: `crates/brightfield-shell/tests/navigator_spine.rs` (`gpu` suite), `tests/spine_beside_the_model.rs`, `tests/spine_widths.rs`, `tests/spine_pick.rs`, `tests/inline_key_cleaning.rs` (`shell` suite)

**Interfaces:**
- Consumes: `ProtocolModel::{fold_state, folded, filter_matches, toggle_*_fold, reset_compact, expand_all_folds}`, `meridian_design::semantic(dark).stages`, `meridian_design::marks::StepMark`.
- Produces:
  - `SpineRole` adds `StageHeader`, `GroupHeader`, `PlumbingDrawer`, `DrawerStep`; retires `SpineRole::Unjoined` and redundant `SpineRole::View` `grid` sub-row.
  - `Spine` retires `join_curves` and `UNJOINED_HEADING`.
  - `SpineRow` carries `pub stage: Option<ResolvedStage>`, `pub badge_text: Option<String>` (trailing amber warning/quarantine badge e.g. `"12 failed"`, `"1 warn"`), `pub kind_badge: Option<String>`, `pub hidden_matches: usize`, `pub dimmed: bool`, `pub count_badge: Option<usize>`.
  - `ModelDoc::spine()` accepts `&FoldState` (shared from `ProtocolDoc`'s `ProtocolModel` whenever `model_behind_grid()` or Model view is active) so `ModelDoc` and `ProtocolDoc` render identical folded left-header spines.

- [ ] **Step 1: Write failing tests for left stage headers, merged 1:1 rows, shared `ModelDoc` fold state, and 160 pt width bounds**

Add/update tests covering:
- `left_stage_headers_and_merged_rows`: on `edgar_gleif`, verifies uniform left stage headers (`Acquire`, `Shape`, `Join`, `Model`, `Publish`), zero `UNJOINED_HEADING` / `NO JOIN` rows, zero `SpineRole::View` `"grid"` sub-rows, merged 1:1 `(Step, Asset)` rows (`edgar_gleif.parquet` clickable directly), and multi-output `load.sql` rendered as parent step + indented assets.
- `multi_table_csv_drop_stays_folded_in_model_view`: opens a two-CSV Protocol with Model view active; asserts `ModelDoc::spine()` shares `FoldState`, hides `load_*`/`raw_*`/`silver_*`/`failed_*` inside collapsed plumbing drawers with amber quarantine badge (`12 failed` when quarantine rows > 0), places `model` in the `Model` stage band, and clicking the drawer expands it in both Spine and Graph.
- `publish_gates_drawer_lists_all_three_gates_on_contract_and_manifest_paths` (Review Focus #3): asserts `finetype_validate`, `frictionless_validate`, and `datapackage_describe` all appear inside the expanded publish-gates drawer in the Spine on both manifest and contract views, and clicking a gate row selects that step so the Inspector shows its validation report/descriptor.
- `spine_narrow_160pt_width_keeps_controls_bounded_and_visible` (Review Focus #5): renders the Spine rail at `248.0` pt and `160.0` pt; asserts all clickable rects (`fold_rect`, `Compact`, `Expand all`, row hit rects) lie strictly within `spine_body` / panel bounds with zero overflow.
- `thin_spine_unchanged_on_single_file_drop`: confirms `calm_screen1` and `SpineWidth::Thin` behaviour remain untouched.

- [ ] **Step 2: Run failing tests**

Run:
```bash
cargo nextest run -p brightfield-shell --test shell spine_beside_the_model:: && cargo nextest run -p brightfield-shell --test gpu --test-threads 1 navigator_spine::
```
Expected: FAIL.

- [ ] **Step 3: Implement uniform left stage headers in `protocol/spine.rs`, `protocol/outline_pane.rs`, and `window/model_pane.rs`**

- Rewrite `ProtocolModel::spine_rows()` / `spine()` to walk `self.folded.bands` in topological band order:
  - Emit a `SpineRole::StageHeader` row for each band (`[▸/▾] [rolled-up StepMark] [Stage pill] [quiet summary when collapsed] ... [amber warn/fail badge] [×N]`), with `SpineFold` wired to `toggle_stage_fold(band.id)`.
  - When the stage band is open:
    - For each `GroupBand` in the stage, emit a `SpineRole::GroupHeader` row (`depth: 1`, `▸ ● <group_name> [Kind] [×N]`) wired to `toggle_group_fold(group.id)`.
    - For each visible non-grouped node (or member of an open group), merge 1:1 `(Step, Asset)` pairs into one full-width clickable row (`[StepMark] [name] ... [row count or Kind pill] [amber warning badge]`), keeping multi-output steps (`>= 2` non-plumbing produced assets) as parent step + indented child asset rows. Place `SpineRole::Model` inside the `Model` stage band when a model file exists.
    - Beneath any anchor carrying a `PlumbingDrawer`, emit a dashed inset `SpineRole::PlumbingDrawer` row (`▸ <drawer.label> · <kinds> [amber badge]`) wired to `toggle_drawer_fold(anchor)`. When that drawer is open, emit its constituent steps/nodes indented beneath it (including `finetype_validate`, `frictionless_validate`, and `datapackage_describe` as `SpineRole::DrawerStep` rows whose click selects `Pick::Step(step_id)` for the Inspector).
  - Compute `crate::spine::lanes` over the post-folding visible rows, mapping `graph_full` edges through `folded.full_to_visible` so gutter lines connect only visible rows and never dangle.
  - Apply `self.filter_matches`: dim non-matching rows (~22% ink alpha) and attach `hidden_matches` count badges to collapsed headers/drawers holding hidden matches.
- Add compact `Compact` and `Expand all` buttons in the Spine header beside the `graph` toggle (fitted cleanly down to 160 pt rail width).
- Update `ModelDoc::spine()` (`window/model_pane.rs`) and `SpineOverride` (`protocol.rs`, `window/frame.rs`) to accept and mutate the shared `FoldState` (with `folds: true` whenever not in join-candidate picking mode), retiring `model_first()`, `UNJOINED_HEADING`, and `join_curves` painting (`paint_join_curve`).
- Update affected Spine tests (`navigator_spine.rs` in `gpu`, plus `spine_beside_the_model.rs`, `spine_widths.rs`, `spine_pick.rs`, `inline_key_cleaning.rs` in `shell`) to assert the new left-header Spine behaviour and keep `named_controls()` in sync.

- [ ] **Step 4: Verify and commit**

Run:
```bash
cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo nextest run -p brightfield-shell --test shell spine_beside_the_model:: spine_widths:: spine_pick:: calm_screen1:: inline_key_cleaning:: token_discipline:: rail_entry_ids:: && cargo nextest run -p brightfield-shell --test gpu --test-threads 1 navigator_spine::
```
Expected: PASS.
Commit and run `cargo xtask ci --step comment-citations`.

---

### Task 7: Quick-chip filter bar, 1-click lineage focus, and pointer folding on Graph canvas (`brightfield-shell`)

**Files:**
- Create: `crates/brightfield-shell/src/protocol/filter_bar.rs`
- Modify: `crates/brightfield-shell/src/protocol.rs`
- Modify: `crates/brightfield-shell/src/protocol/canvas_pane.rs`
- Modify: `crates/brightfield-shell/src/protocol/outline_pane.rs`
- Modify: `crates/brightfield-shell/src/window/canvas_panes.rs`
- Modify: `crates/brightfield-shell/src/window/frame.rs`
- Test: `crates/brightfield-shell/tests/protocol_filter_bar.rs` (declare in `crates/brightfield-shell/tests/shell.rs`)

**Interfaces:**
- Consumes: `ProtocolModel::{filter, filter_matches, folded, pick, set_filter_*, toggle_filter_warnings, set_lineage_focus, clear_filters, toggle_*_fold}`, `Layout::drawer_rects`, `meridian_design::semantic(dark).stages`.
- Produces:
  - `protocol/filter_bar.rs::draw_graph_filter_header(ui, doc, mode)` rendering:
    - Row 1: plain substring search input (`Find step or table...`, focused when `filter_search_focused`), Stage quick chips (`All` + only stages present in `doc.model.folded`), and `Warnings / failures` toggle chip (with count badge when > 0).
    - Row 2 (hidden when `<= 1` distinct `KindBadge` exists in the Protocol): `Kind` quick chips (`All` + only distinct kinds present).
    - Contextual lineage strip (when a node is selected): `Selected: <name> · Lineage focus: [Upstream] [Downstream] [Both] [Show all]   [Clear]`.
  - `protocol/filter_bar.rs::draw_spine_filter_strip(ui, doc, mode)`: compact toggleable filter strip/popover in the Spine header when `CanvasHolds::Graph` is not currently open.
  - `CanvasHit::Drawer(AssetId)` in `protocol/canvas_pane.rs` checked against `layout.drawer_rects` before node rects.
  - Test hook `doc.filter_bar_drawn` / `named_controls` registration for filter chips and lineage buttons so accessibility and end-to-end tests can click and assert them cleanly.

- [ ] **Step 1: Write failing end-to-end tests in `crates/brightfield-shell/tests/protocol_filter_bar.rs`**

Declare `mod protocol_filter_bar;` in `crates/brightfield-shell/tests/shell.rs` and write tests covering:
- `filter_bar_shows_present_stages_and_hides_kind_row_on_single_kind_protocol`: confirms Stage chips list only stages present in the Protocol, and Row 2 (`Kind` chips) is hidden on a 1-kind Protocol and shown on `edgar_gleif`.
- `substring_search_and_stage_kind_chips_dim_non_matching_and_count_hidden_matches`: types `"ncen"` in search on `edgar_gleif` while `Acquire` is collapsed; asserts `Acquire` tile stays undimmed with `hidden_matches > 0`, clicking `Acquire` expands it to reveal matching group/steps, and `Escape` unwinds search -> filter -> sheet.
- `lineage_focus_upstream_downstream_both_and_clear`: selects `edgar_gleif.parquet`, clicks `Upstream`, asserts upstream stages/nodes stay undimmed and unrelated nodes dim; switches to `Downstream` / `Both` / `Show all` / `Clear`.
- `graph_canvas_click_toggles_stage_group_tile_and_drawer_footer`: clicks a `StageTile`, `GroupTile`, and collapsed plumbing drawer footer strip on `CanvasPane` and asserts `FoldState` updates in both Graph and Spine.
- `spine_compact_filter_toggle_works_when_grid_is_on_canvas`: with Grid on the canvas (not Graph), opens the Spine compact filter strip, filters by stage/warnings, and confirms Spine rows dim/highlight identically.

- [ ] **Step 2: Run failing tests**

Run: `cargo nextest run -p brightfield-shell --test shell protocol_filter_bar::`
Expected: FAIL.

- [ ] **Step 3: Implement `protocol/filter_bar.rs` and wire into `canvas_pane.rs`, `canvas_panes.rs`, `outline_pane.rs`, and `frame.rs`**

- Implement `filter_bar.rs` using `meridian_design::semantic(dark)` and `StagePalette` tokens (zero hex literals; bounded horizontal wrapping/scrolling so narrow viewports never clip hit rects off-screen).
- Wire `draw_graph_filter_header` into `CanvasHolds::Graph` directly inside the canvas top band (`window/frame.rs` / `window/canvas_panes.rs`) — never adding a global window rail.
- Wire `draw_spine_filter_strip` toggle into the Spine header when `!graph_on_canvas`.
- Update `CanvasPane::ui` and `hit_test` (`protocol/canvas_pane.rs`):
  - Pass `filter_matches`, `row_counts`, and `warning_badges` into `GraphMarks` when rendering the Vello scene.
  - Check `layout.drawer_rects` (`CanvasHit::Drawer(anchor)`) before `layout.positions`.
  - Clicking `CanvasHit::Drawer(anchor)` calls `doc.model.toggle_drawer_fold(&anchor)`.
  - Clicking `CanvasHit::Node(id)` on a `StageTile`, `GroupTile`, or `Family` expands/toggles it in `FoldState` (and selects it); clicking a regular node selects it (and double-clicking opens Grid / Report as before).

- [ ] **Step 4: Verify and commit**

Run:
```bash
cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo xtask ci --step shell-test-suites && cargo nextest run -p brightfield-shell --test shell protocol_filter_bar:: token_discipline:: rail_entry_ids:: && cargo nextest run -p brightfield-shell --test gpu --test-threads 1 navigator_spine::
```
Expected: PASS.
Commit and run `cargo xtask ci --step comment-citations`.

---

### Task 8: Docs fold, pixel baseline refresh, full CI verification, and Tart macOS GUI check

**Files:**
- Create: `docs/protocol-grouping-and-filtering.md`
- Modify: `docs/chrome.md`, `docs/model-joins.md`, `docs/source-layout.md`, `CLAUDE.md`
- Modify: affected pixel baselines under `crates/brightfield-shell/tests/snapshots/` (only those legitimately changed by left-stage-header Spine and stage/kind Graph cards, verified visually)
- Delete: `docs/superpowers/plans/2026-12-21-outcome-first-plumbing-drawers-spine-graph-filtering.md` (after all build tasks land, before calling the branch ready)

**Interfaces:**
- Consumes: All completed implementation from Tasks 1-7.
- Produces: Complete durable docs in `docs/`, green `cargo xtask ci`, green deferred `brightfield-shell` (`shell` + `gpu`) suites, and visually verified Tart macOS GUI screenshots at 1440x900 (Light and Dark modes, 248 pt and 160 pt Spine widths) across multi-table CSV drop, `examples/protocol/edgar_gleif`, and `examples/starts/nyc-yellow-taxi`.

- [ ] **Step 1: Write `docs/protocol-grouping-and-filtering.md` and update sibling docs**

Document in plain English (zero private planning IDs, zero spec-option shorthand labels, zero external vendor/tool names):
- Optional `stage:`, `group:`, and `tags:` fields, canonical 5-stage order (`Acquire -> Shape -> Join -> Model -> Publish`) plus freeform custom stages, and catalog operator defaults from `arc::spec::default_stage_for_operator` with mid-pipeline vs terminal `parquet_export` refinement.
- Outcome-first plumbing drawers (`ingest/*`, `pre-join` key cleaning, publish sidecar gates preserving `finetype_validate` as an edge shield), the 8-step auto-fold threshold (`Acquire` and `Shape` folded above 8 non-plumbing steps), auto-expand on run failure, and 3-layer pure `FoldState` folding (families -> plumbing drawers -> topological stage/group tiles, zero overlapping hull boxes).
- Uniform left stage headers in `SpineWidth::List`, merged 1:1 `(Step, Asset)` rows, shared `FoldState` with `ModelDoc`, unchanged 5-glyph `StepMark` with trailing amber badges, and `SpineWidth::Thin` preservation.
- Open Graph card stage eyebrow + automatic `Kind` badges (`StagePalette` contrast-gated tokens) and quick-chip filtering + 1-click `Upstream / Downstream / Both` dimmed lineage focus + `Escape` unwind order.
- Update `docs/chrome.md` (left stage headers in Spine, retired `UNJOINED_HEADING` / `join_curves`, Graph filter header inside canvas band), `docs/model-joins.md` (pre-join key-clean `stage`/`group`/`tags` metadata and pre-join plumbing drawer), `docs/source-layout.md` (`stage.rs`, `filter.rs`, `protocol/filter_bar.rs`), and `CLAUDE.md` (`docs/` index entry).

- [ ] **Step 2: Run full deferred `brightfield-shell` suites and inspect any snapshot diffs**

Run:
```bash
cargo nextest run -p brightfield-shell --test shell && cargo nextest run -p brightfield-shell --test gpu --test-threads 1
```
If left-stage-header Spine or stage/kind Graph card snapshots (`spine_model_first_*`, `graph_picked_step_*`, etc.) fail due to the intentional visual redesign, update those specific baselines on this Mac Studio using the test suite's snapshot update flow, then inspect every updated PNG with `read_file` to confirm crisp layout, contrast, and alignment in both Light and Dark modes.

- [ ] **Step 3: Run Tart macOS GUI verification (`testing-macos-apps-in-tart`)**

Verify the built Brightfield app in Tart across:
1. Two-file CSV drop (`world_cities.csv` + `countries.csv` + pre-join key-clean join): collapsed plumbing drawers with quarantine/clean badges, 5 outcome rows in Spine (both Grid and Model views), 1-click drawer expand.
2. `examples/protocol/edgar_gleif`: resting compact view (`Acquire` and `Shape` folded, `Join`/`Model`/`Publish` open), 2-level stage -> group -> step drill-down, quick-chip filtering + `Upstream` lineage focus dimming non-matching nodes in place.
3. `examples/starts/nyc-yellow-taxi`: `<= 8` non-plumbing steps opens fully expanded with zero plumbing drawers.
Capture and inspect screenshots in both Light and Dark modes at 1440x900, including both 248 pt default and 160 pt minimum Spine rail widths.

- [ ] **Step 4: Delete temporary plan file, run full `cargo xtask ci`, and commit**

Delete `docs/superpowers/plans/2026-12-21-outcome-first-plumbing-drawers-spine-graph-filtering.md`, commit the docs/baselines/cleanup, and run:
```bash
cargo xtask ci && cargo xtask ci --step comment-citations
```
Expected: Every step passes with zero failures.
