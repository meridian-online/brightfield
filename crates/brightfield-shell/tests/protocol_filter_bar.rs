//! End-to-end tests for the Graph canvas quick-chip filter bar, 1-click lineage
//! focus, pointer folding on Stage/Group/Family tiles and plumbing drawer
//! footers, and the compact Spine filter strip when the Grid holds the canvas.

use brightfield_protocol::filter::LineageDirection;
use brightfield_protocol::graph::AssetKind;
use brightfield_protocol::layout::Flow;
use brightfield_protocol::stage::{KindBadge, ResolvedStage};
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::{load_protocol_offline, load_protocol_str, SpineRole};
use brightfield_shell::window::{Boot, CanvasHolds, MeridianApp};
use brightfield_workbench::arrangement::NAVIGATOR_RAIL;

use crate::support::harness::{click_at, key_down};
use crate::support::scenes;

const EDGAR: &str = "../../examples/protocol/edgar_gleif/arcform.yaml";

struct Live {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
}

impl Live {
    fn open(boot: Boot) -> Self {
        let mut live = Self {
            app: MeridianApp::headless(boot, Mode::Light),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 920.0)),
        };
        live.settle();
        live
    }

    fn crosswalk() -> Self {
        let inputs = load_protocol_offline(EDGAR).expect("load edgar_gleif offline");
        Self::open(Boot::protocol(inputs, Flow::Vertical, None))
    }

    fn run(&mut self, frames: Vec<Vec<egui::Event>>) {
        for events in frames {
            let raw = egui::RawInput {
                screen_rect: Some(self.screen),
                events,
                ..Default::default()
            };
            let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        }
    }

    fn settle(&mut self) {
        self.run(vec![Vec::new(), Vec::new(), Vec::new()]);
    }

    fn click(&mut self, pos: egui::Pos2) {
        self.run(vec![click_at(pos), Vec::new(), Vec::new()]);
    }

    fn press_key(&mut self, key: egui::Key) {
        self.run(vec![vec![key_down(key)], Vec::new(), Vec::new()]);
    }

    fn type_text(&mut self, text: &str) {
        let events: Vec<egui::Event> = text
            .chars()
            .map(|ch| egui::Event::Text(ch.to_string()))
            .collect();
        self.run(vec![events, Vec::new(), Vec::new()]);
    }
}

fn single_kind_sql_protocol() -> Live {
    let yaml = r"
name: sql_only
steps:
  - name: step_a
    stage: shape
    sql: models/a.sql
  - name: step_b
    stage: publish
    sql: models/b.sql
";
    let sql = [
        ("models/a.sql", "CREATE TABLE alpha AS SELECT 1 AS id;"),
        ("models/b.sql", "CREATE TABLE beta AS SELECT id FROM alpha;"),
    ];
    let inputs = load_protocol_str(yaml, &sql).expect("load single-kind sql protocol");
    Live::open(Boot::protocol(inputs, Flow::Vertical, None))
}

fn drawer_and_group_protocol() -> Live {
    let yaml = r"
name: fold_demo
steps:
  - name: fetch_raw
    stage: acquire
    group: source_feed
    op: http_fetch@1
    with: { url: 'https://example.com/orders.csv', out: build/orders.csv }
  - name: load_orders
    group: ingest/orders
    tags: [plumbing]
    sql: models/load_orders.sql
  - name: silver_orders
    group: ingest/orders
    tags: [plumbing]
    sql: models/silver_orders.sql
  - name: failed_orders
    group: ingest/orders
    tags: [plumbing]
    sql: models/failed_orders.sql
  - name: clean_a
    stage: shape
    group: prep
    sql: models/clean_a.sql
  - name: clean_b
    stage: shape
    group: prep
    sql: models/clean_b.sql
  - name: publish_out
    stage: publish
    sql: models/publish_out.sql
";
    let sql = [
        (
            "models/load_orders.sql",
            "CREATE TABLE raw_orders AS SELECT * FROM read_csv('build/orders.csv');",
        ),
        (
            "models/silver_orders.sql",
            "CREATE TABLE orders AS SELECT * FROM raw_orders;",
        ),
        (
            "models/failed_orders.sql",
            "CREATE TABLE orders__failed AS SELECT * FROM raw_orders WHERE false;",
        ),
        (
            "models/clean_a.sql",
            "CREATE TABLE staged_a AS SELECT * FROM orders;",
        ),
        (
            "models/clean_b.sql",
            "CREATE TABLE staged_b AS SELECT * FROM staged_a;",
        ),
        (
            "models/publish_out.sql",
            "CREATE TABLE final_out AS SELECT * FROM staged_b;",
        ),
    ];
    let inputs = load_protocol_str(yaml, &sql).expect("load drawer_and_group_protocol");
    Live::open(Boot::protocol(inputs, Flow::Vertical, None))
}

#[test]
fn filter_bar_shows_present_stages_and_hides_kind_row_on_single_kind_protocol() {
    // Single-kind SQL Protocol: present stages (`Shape`, `Publish`) appear;
    // Row 2 (`Kind` chips) is hidden because there is <= 1 distinct KindBadge.
    let single = single_kind_sql_protocol();
    let bar = single
        .app
        .graph_filter_bar()
        .expect("graph filter bar drawn on single-kind protocol");
    let stages: Vec<Option<ResolvedStage>> =
        bar.stage_chips.iter().map(|(s, _, _)| s.clone()).collect();
    assert_eq!(
        stages,
        vec![
            None,
            Some(ResolvedStage::Shape),
            Some(ResolvedStage::Publish)
        ],
        "Stage chips must list only All + stages present in folded bands: {stages:?}"
    );
    assert!(
        !bar.kind_row_shown,
        "Kind row must be hidden when <= 1 distinct KindBadge exists"
    );
    assert!(bar.kind_chips.is_empty());

    // Multi-kind edgar_gleif: present stages match folded bands and Row 2 shows Kind chips.
    let edgar = Live::crosswalk();
    let edgar_bar = edgar
        .app
        .graph_filter_bar()
        .expect("graph filter bar drawn on edgar_gleif");
    let edgar_stages: Vec<Option<ResolvedStage>> = edgar_bar
        .stage_chips
        .iter()
        .map(|(s, _, _)| s.clone())
        .collect();
    assert_eq!(
        edgar_stages,
        vec![
            None,
            Some(ResolvedStage::Acquire),
            Some(ResolvedStage::Shape),
            Some(ResolvedStage::Join),
            Some(ResolvedStage::Model),
            Some(ResolvedStage::Publish),
        ],
        "edgar_gleif must show All + all five present stages in band order: {edgar_stages:?}"
    );
    assert!(
        edgar_bar.kind_row_shown,
        "edgar_gleif has multiple distinct KindBadges so Row 2 must be shown"
    );
    assert!(
        edgar_bar
            .kind_chips
            .iter()
            .any(|(k, _, _)| *k == Some(KindBadge::Splink)),
        "edgar_gleif Kind row must include Splink: {:?}",
        edgar_bar.kind_chips
    );
    assert!(
        edgar_bar
            .kind_chips
            .iter()
            .any(|(k, _, _)| *k == Some(KindBadge::Sql)),
        "edgar_gleif Kind row must include SQL: {:?}",
        edgar_bar.kind_chips
    );
    assert!(
        edgar_bar.search_rect.is_some(),
        "Graph filter bar must mount the search input"
    );
    assert!(
        edgar_bar.warnings_chip.is_some(),
        "Graph filter bar must draw the warnings toggle chip"
    );
}

#[test]
fn substring_search_and_stage_kind_chips_dim_non_matching_and_count_hidden_matches() {
    let mut win = Live::crosswalk();

    // Acquire starts collapsed on edgar_gleif.
    let acquire_band_id = win
        .app
        .protocol_model()
        .folded
        .bands
        .iter()
        .find(|b| b.stage == ResolvedStage::Acquire)
        .expect("Acquire band")
        .id
        .clone();
    assert!(
        !win.app
            .protocol_model()
            .fold_state
            .open_stages
            .contains(&acquire_band_id),
        "Acquire must start collapsed at rest"
    );

    // Focus search via `/` and type `"ncen"`.
    win.run(vec![
        vec![
            key_down(egui::Key::Slash),
            egui::Event::Text("/".to_owned()),
        ],
        Vec::new(),
    ]);
    assert!(
        win.app.protocol_model().filter_search_focused,
        "/ must focus filter search input"
    );
    win.type_text("ncen");
    assert_eq!(win.app.protocol_model().filter.query, "ncen");

    // Acquire StageTile stays undimmed with hidden_matches > 0 while unrelated Publish sink dims.
    let matches = &win.app.protocol_model().filter_matches;
    assert!(matches.active);
    assert!(
        matches.visible_matches.contains(&acquire_band_id),
        "Acquire tile must stay undimmed when hidden ncen nodes match"
    );
    let hidden = matches
        .hidden_match_counts
        .get(&acquire_band_id)
        .copied()
        .unwrap_or(0);
    assert!(
        hidden > 0,
        "Acquire tile must carry hidden_match_counts > 0, got {hidden}"
    );
    assert!(
        !matches
            .visible_matches
            .contains("file.edgar_gleif.build/edgar_gleif.parquet"),
        "unrelated Publish sink must dim under query 'ncen'"
    );

    // Clicking the Acquire StageTile on the Graph canvas expands it to reveal matching group/steps.
    let viewport = win.app.canvas_viewport().expect("graph canvas viewport");
    let acquire_rect = win
        .app
        .protocol_model()
        .layout()
        .positions
        .get(&acquire_band_id)
        .expect("Acquire tile laid out")
        .clone();
    let acquire_center = egui::pos2(
        viewport.min.x + (acquire_rect.x + acquire_rect.width * 0.5) as f32,
        viewport.min.y + (acquire_rect.y + acquire_rect.height * 0.5) as f32,
    );
    win.click(acquire_center);
    assert!(
        win.app
            .protocol_model()
            .fold_state
            .open_stages
            .contains(&acquire_band_id),
        "clicking Acquire tile on Graph canvas must expand Acquire"
    );
    assert!(
        win.app
            .protocol_model()
            .filter_matches
            .visible_matches
            .iter()
            .any(|id| id.contains("ncen")),
        "expanding Acquire must reveal matching ncen group/family/steps"
    );

    // Clicking a Stage chip (`Model`) + Kind chip (`Splink`) filters accordingly.
    let model_chip_rect = win
        .app
        .graph_filter_bar()
        .expect("filter bar")
        .stage_chips
        .iter()
        .find(|(s, _, _)| *s == Some(ResolvedStage::Model))
        .expect("Model stage chip")
        .2;
    win.click(model_chip_rect.center());
    assert_eq!(
        win.app.protocol_model().filter.stage,
        Some(ResolvedStage::Model)
    );
    let splink_chip_rect = win
        .app
        .graph_filter_bar()
        .expect("filter bar")
        .kind_chips
        .iter()
        .find(|(k, _, _)| *k == Some(KindBadge::Splink))
        .expect("Splink kind chip")
        .2;
    win.click(splink_chip_rect.center());
    assert_eq!(
        win.app.protocol_model().filter.kind,
        Some(KindBadge::Splink)
    );

    // Strict Escape unwind order:
    // 1. Focus search on the Graph canvas -> 1st Esc blurs & clears search query,
    //    keeping stage/kind chips active.
    // 2. Open the Steps sheet -> opening the sheet hides the Graph filter header,
    //    clears `filter_search_focused`, and makes `focus-jump` unavailable.
    // 3. Next Esc clears stage/kind filters, keeping the sheet open.
    // 4. Next Esc closes the Steps sheet, restoring `focus-jump` availability.
    win.run(vec![
        vec![
            key_down(egui::Key::Slash),
            egui::Event::Text("/".to_owned()),
        ],
        Vec::new(),
    ]);
    assert!(win.app.protocol_model().filter_search_focused);
    assert_eq!(
        win.app.availability_of("focus-jump"),
        Some(brightfield_keys::Availability::Available)
    );
    assert_eq!(win.app.protocol_model().filter.query, "ncen");

    win.press_key(egui::Key::Escape);
    assert!(
        !win.app.protocol_model().filter_search_focused,
        "1st Esc must blur search"
    );
    assert!(
        win.app.protocol_model().filter.query.is_empty(),
        "1st Esc must clear search query"
    );
    assert!(
        win.app.protocol_model().has_active_filter(),
        "1st Esc must leave stage/kind chips active"
    );

    // Opening the Steps sheet hides the filter header, clears search focus,
    // and marks `focus-jump` unavailable so `/` cannot target a hidden widget.
    win.app.protocol_model_mut().filter_search_focused = true;
    win.app.protocol_model_mut().set_show_sheet(true);
    win.settle();
    assert!(
        !win.app.protocol_model().filter_search_focused,
        "opening Steps sheet must clear filter_search_focused"
    );
    assert!(
        win.app.graph_filter_bar().is_none(),
        "Graph filter header must not render over the Steps sheet"
    );
    assert!(
        matches!(
            win.app.availability_of("focus-jump"),
            Some(brightfield_keys::Availability::Missing(_))
        ),
        "focus-jump must be unavailable while Steps sheet hides the search header, got {:?}",
        win.app.availability_of("focus-jump")
    );
    assert!(win.app.protocol_model().show_sheet());

    win.press_key(egui::Key::Escape);
    assert!(
        !win.app.protocol_model().has_active_filter(),
        "Esc on Steps sheet must clear active stage/kind filters before closing the sheet"
    );
    assert!(
        win.app.protocol_model().show_sheet(),
        "Esc clearing filters must leave Steps sheet open"
    );

    win.press_key(egui::Key::Escape);
    assert!(
        !win.app.protocol_model().show_sheet(),
        "next Esc must close Steps sheet"
    );
    assert_eq!(
        win.app.availability_of("focus-jump"),
        Some(brightfield_keys::Availability::Available),
        "closing Steps sheet must restore focus-jump availability"
    );
}

#[test]
fn lineage_focus_upstream_downstream_both_and_clear() {
    let mut win = Live::crosswalk();
    let sink = "file.edgar_gleif.build/edgar_gleif.parquet".to_string();
    let resolved = "file.edgar_gleif.build/resolved.parquet".to_string();
    let acquire_band_id = win
        .app
        .protocol_model()
        .folded
        .bands
        .iter()
        .find(|b| b.stage == ResolvedStage::Acquire)
        .expect("Acquire band")
        .id
        .clone();

    // Select the `resolved.parquet` mid-pipeline node so both upstream and downstream are non-trivial.
    win.app.protocol_model_mut().select_id(resolved.clone());
    win.settle();

    let bar = win.app.graph_filter_bar().expect("filter bar");
    assert!(
        bar.lineage_strip_shown,
        "contextual lineage strip must appear when a node is selected"
    );
    assert_eq!(
        bar.lineage_target_label.as_deref(),
        Some("build/resolved.parquet")
    );

    // Click Upstream.
    let upstream_rect = bar
        .lineage_buttons
        .iter()
        .find(|(d, _, _)| *d == Some(LineageDirection::Upstream))
        .expect("Upstream button")
        .2;
    win.click(upstream_rect.center());
    assert_eq!(
        win.app.protocol_model().filter.lineage_anchor.as_deref(),
        Some(resolved.as_str())
    );
    assert_eq!(
        win.app.protocol_model().filter.lineage_dir,
        Some(LineageDirection::Upstream)
    );
    assert!(
        win.app
            .protocol_model()
            .filter_matches
            .visible_matches
            .contains(&acquire_band_id),
        "Upstream from resolved.parquet must keep Acquire undimmed"
    );
    assert!(
        !win.app
            .protocol_model()
            .filter_matches
            .visible_matches
            .contains(&sink),
        "Upstream from resolved.parquet must dim downstream sink"
    );

    // Switch to Downstream.
    let downstream_rect = win
        .app
        .graph_filter_bar()
        .expect("filter bar")
        .lineage_buttons
        .iter()
        .find(|(d, _, _)| *d == Some(LineageDirection::Downstream))
        .expect("Downstream button")
        .2;
    win.click(downstream_rect.center());
    assert_eq!(
        win.app.protocol_model().filter.lineage_dir,
        Some(LineageDirection::Downstream)
    );
    assert!(
        win.app
            .protocol_model()
            .filter_matches
            .visible_matches
            .contains(&sink),
        "Downstream from resolved.parquet must keep terminal sink undimmed"
    );
    assert!(
        !win.app
            .protocol_model()
            .filter_matches
            .visible_matches
            .contains(&acquire_band_id),
        "Downstream from resolved.parquet must dim upstream Acquire tile"
    );

    // Switch to Both.
    let both_rect = win
        .app
        .graph_filter_bar()
        .expect("filter bar")
        .lineage_buttons
        .iter()
        .find(|(d, _, _)| *d == Some(LineageDirection::Both))
        .expect("Both button")
        .2;
    win.click(both_rect.center());
    assert_eq!(
        win.app.protocol_model().filter.lineage_dir,
        Some(LineageDirection::Both)
    );
    assert!(win
        .app
        .protocol_model()
        .filter_matches
        .visible_matches
        .contains(&acquire_band_id));
    assert!(win
        .app
        .protocol_model()
        .filter_matches
        .visible_matches
        .contains(&sink));

    // Also test selecting `edgar_gleif.parquet` -> Upstream -> Show full Protocol -> Clear.
    win.app.protocol_model_mut().select_id(sink.clone());
    win.settle();
    let up_sink_rect = win
        .app
        .graph_filter_bar()
        .expect("filter bar")
        .lineage_buttons
        .iter()
        .find(|(d, _, _)| *d == Some(LineageDirection::Upstream))
        .expect("Upstream button")
        .2;
    win.click(up_sink_rect.center());
    assert_eq!(
        win.app.protocol_model().filter.lineage_anchor.as_deref(),
        Some(sink.as_str())
    );
    assert!(win
        .app
        .protocol_model()
        .filter_matches
        .visible_matches
        .contains(&acquire_band_id));

    // Click Show full Protocol -> clears lineage focus while leaving other filter criteria intact.
    win.app
        .protocol_model_mut()
        .set_filter_stage(Some(ResolvedStage::Publish));
    win.settle();
    let show_all_rect = win
        .app
        .graph_filter_bar()
        .expect("filter bar")
        .lineage_buttons
        .iter()
        .find(|(d, _, _)| d.is_none())
        .expect("Show full Protocol button")
        .2;
    win.click(show_all_rect.center());
    assert_eq!(win.app.protocol_model().filter.lineage_anchor, None);
    assert_eq!(
        win.app.protocol_model().filter.stage,
        Some(ResolvedStage::Publish),
        "Show full Protocol clears only lineage focus, preserving stage chip"
    );

    // Click Clear -> resets all filters.
    let clear_rect = win
        .app
        .graph_filter_bar()
        .expect("filter bar")
        .clear_button
        .expect("Clear button shown while stage filter is active");
    win.click(clear_rect.center());
    assert!(
        !win.app.protocol_model().has_active_filter(),
        "Clear must reset every filter criterion"
    );
    assert!(!win.app.protocol_model().filter_matches.active);
}

#[test]
fn graph_canvas_click_toggles_stage_group_tile_and_drawer_footer() {
    let mut win = drawer_and_group_protocol();

    // Collapse Acquire stage so we have a StageTile on canvas.
    let acquire_band_id = win
        .app
        .protocol_model()
        .folded
        .bands
        .iter()
        .find(|b| b.stage == ResolvedStage::Acquire)
        .expect("Acquire band")
        .id
        .clone();
    // Collapse Shape's `prep` group so we have a GroupTile on canvas.
    let prep_group_id = win
        .app
        .protocol_model()
        .folded
        .bands
        .iter()
        .flat_map(|b| b.groups.iter())
        .find(|g| g.name == "prep")
        .expect("prep group")
        .id
        .clone();
    win.app
        .protocol_model_mut()
        .fold_state
        .open_stages
        .remove(&acquire_band_id);
    win.app
        .protocol_model_mut()
        .fold_state
        .open_groups
        .remove(&prep_group_id);
    win.app.protocol_model_mut().rebuild_folded();
    win.settle();

    // Verify all three collapsed affordances exist in the layout.
    assert_eq!(
        win.app
            .protocol_model()
            .displayed_graph()
            .nodes
            .get(&acquire_band_id)
            .map(|n| n.kind),
        Some(AssetKind::StageTile)
    );
    assert_eq!(
        win.app
            .protocol_model()
            .displayed_graph()
            .nodes
            .get(&prep_group_id)
            .map(|n| n.kind),
        Some(AssetKind::GroupTile)
    );

    // 1. Click StageTile on CanvasPane -> expands Acquire in FoldState (both Graph and Spine).
    let viewport = win.app.canvas_viewport().expect("viewport");
    let stage_rect = win
        .app
        .protocol_model()
        .layout()
        .positions
        .get(&acquire_band_id)
        .expect("StageTile positioned")
        .clone();
    win.click(egui::pos2(
        viewport.min.x + (stage_rect.x + stage_rect.width * 0.5) as f32,
        viewport.min.y + (stage_rect.y + stage_rect.height * 0.5) as f32,
    ));
    assert!(
        win.app
            .protocol_model()
            .fold_state
            .open_stages
            .contains(&acquire_band_id),
        "clicking StageTile on Graph must expand Acquire in FoldState"
    );

    // 2. Click GroupTile (`prep`) on CanvasPane -> expands `prep` in FoldState.
    let viewport = win.app.canvas_viewport().expect("viewport");
    let group_rect = win
        .app
        .protocol_model()
        .layout()
        .positions
        .get(&prep_group_id)
        .expect("GroupTile positioned")
        .clone();
    win.click(egui::pos2(
        viewport.min.x + (group_rect.x + group_rect.width * 0.5) as f32,
        viewport.min.y + (group_rect.y + group_rect.height * 0.5) as f32,
    ));
    assert!(
        win.app
            .protocol_model()
            .fold_state
            .open_groups
            .contains(&prep_group_id),
        "clicking GroupTile on Graph must expand prep in FoldState"
    );

    // 3. Click collapsed plumbing drawer footer strip on `orders` anchor -> expands drawer in FoldState.
    let anchor_id = win
        .app
        .protocol_model()
        .layout()
        .drawer_rects
        .keys()
        .next()
        .cloned()
        .expect("orders anchor must carry a collapsed plumbing drawer");
    assert!(
        !win.app
            .protocol_model()
            .fold_state
            .open_drawers
            .contains(&anchor_id),
        "drawer must start collapsed"
    );
    let drawer = win
        .app
        .canvas_drawers()
        .iter()
        .find(|d| d.anchor == anchor_id)
        .expect("CanvasPane recorded screen rect for collapsed drawer footer")
        .clone();
    win.click(drawer.rect.center());
    assert!(
        win.app
            .protocol_model()
            .fold_state
            .open_drawers
            .contains(&anchor_id),
        "clicking collapsed plumbing drawer footer must expand it in FoldState"
    );
    // Spine reflects the expanded drawer steps immediately.
    assert!(
        win.app
            .spine_rows()
            .iter()
            .any(|r| r.role == SpineRole::DrawerStep),
        "expanding drawer on Graph canvas must also reveal DrawerStep rows in Spine"
    );
}

#[test]
fn double_clicking_collapsed_stage_tile_expands_once_and_stays_on_graph() {
    let mut win = Live::crosswalk();
    let acquire_band_id = win
        .app
        .protocol_model()
        .folded
        .bands
        .iter()
        .find(|b| b.stage == ResolvedStage::Acquire)
        .expect("Acquire band")
        .id
        .clone();
    assert!(
        !win.app
            .protocol_model()
            .fold_state
            .open_stages
            .contains(&acquire_band_id),
        "Acquire starts collapsed on edgar_gleif"
    );

    let viewport = win.app.canvas_viewport().expect("graph canvas viewport");
    let acquire_rect = win
        .app
        .protocol_model()
        .layout()
        .positions
        .get(&acquire_band_id)
        .expect("Acquire tile laid out")
        .clone();
    let pos = egui::pos2(
        viewport.min.x + (acquire_rect.x + acquire_rect.width * 0.5) as f32,
        viewport.min.y + (acquire_rect.y + acquire_rect.height * 0.5) as f32,
    );

    // Send two rapid clicks (click 1 toggles the tile; click 2 arrives as an
    // egui double_click on the rebuilt layout and must be ignored).
    win.run(vec![click_at(pos), click_at(pos), Vec::new(), Vec::new()]);

    assert!(
        win.app
            .protocol_model()
            .fold_state
            .open_stages
            .contains(&acquire_band_id),
        "double-clicking collapsed Acquire must expand it once"
    );
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Graph,
        "double-clicking a folded tile must stay on Graph rather than opening a Grid"
    );
    assert!(
        win.app.protocol_model().fold_state.open_groups.is_empty()
            && win.app.protocol_model().fold_state.open_families.is_empty(),
        "second click of double-click must not toggle a newly revealed group or family tile"
    );
}

#[test]
fn spine_compact_filter_toggle_works_when_grid_is_on_canvas() {
    let mut win = scenes::data_file();
    // Ensure Grid is on the canvas (not Graph) and expand the Spine from Thin to List.
    assert!(!win.app.graph_on_canvas());
    assert!(matches!(win.app.canvas_holds(), CanvasHolds::View { .. }));
    if win.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
        let caret = win
            .app
            .rail_collapse_rect(NAVIGATOR_RAIL)
            .expect("navigator collapse caret")
            .center();
        win.click(caret);
    }

    // Graph filter bar is not drawn when Grid is on canvas; Spine filter toggle IS drawn.
    assert!(
        win.app.graph_filter_bar().is_none(),
        "Graph filter header must not appear while Grid holds the canvas"
    );
    let spine_filter = win
        .app
        .spine_filter_bar()
        .expect("Spine compact filter toggle must appear when Grid is on canvas");
    assert!(
        !spine_filter.expanded,
        "Spine filter strip starts collapsed"
    );
    let toggle_rect = spine_filter
        .toggle_chip
        .expect("Spine filter toggle chip rect");

    // Click toggle to open compact filter strip.
    win.click(toggle_rect.center());
    let opened = win
        .app
        .spine_filter_bar()
        .expect("Spine filter strip after toggle");
    assert!(
        opened.expanded,
        "clicking toggle must open Spine filter strip"
    );
    assert!(
        !opened.stage_chips.is_empty(),
        "compact Spine filter strip must show present stage chips"
    );
    let warn_rect = opened
        .warnings_chip
        .as_ref()
        .expect("compact Spine filter strip must show warnings toggle")
        .1;

    // Click Warnings toggle -> dims non-warning Spine rows identically to Graph filtering.
    win.click(warn_rect.center());
    assert!(
        win.app.protocol_model().filter.warnings_only,
        "clicking Warnings in Spine compact filter strip must enable warnings_only"
    );
    assert!(
        win.app.protocol_model().filter_matches.active,
        "warnings_only must activate filter_matches"
    );
    assert!(
        win.app
            .protocol_model()
            .spine()
            .iter()
            .any(|r| r.role == SpineRole::Asset && r.dimmed),
        "clean asset rows in Spine must dim when warnings_only is active"
    );
    assert!(
        win.app
            .spine_rows()
            .iter()
            .any(|r| r.role == SpineRole::Asset && r.dimmed),
        "drawn Spine rows must record dimmed state under Spine compact filter"
    );
}

#[test]
fn narrow_viewports_bound_filter_bar_and_spine_filter_strip_without_overflow() {
    use brightfield_workbench::arrangement::{CANVAS, NAVIGATOR_RAIL_MIN_WIDTH};

    // Narrow Graph canvas keeps all registered filter bar controls strictly within the canvas band.
    let mut graph = Live::crosswalk();
    graph.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(720.0, 680.0));
    graph.settle();
    let canvas_rect = graph.app.region_rect(CANVAS).expect("canvas region");
    let bar = graph.app.graph_filter_bar().expect("graph filter bar");
    assert!(
        canvas_rect.expand(0.5).contains_rect(bar.rect),
        "graph filter bar {:?} overflowed canvas {:?}",
        bar.rect,
        canvas_rect
    );
    for control in &bar.controls {
        assert!(
            bar.rect.expand(0.5).contains_rect(control.rect),
            "graph filter control {:?} at {:?} overflowed filter bar {:?}",
            control.name,
            control.rect,
            bar.rect
        );
    }

    // Narrow Spine rail (`160pt`) keeps the expanded compact filter strip bounded inside spine_body.
    let mut win = scenes::data_file();
    if win.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
        let caret = win
            .app
            .rail_collapse_rect(NAVIGATOR_RAIL)
            .expect("navigator collapse caret")
            .center();
        win.click(caret);
    }
    let rail = win.app.region_rect(NAVIGATOR_RAIL).expect("navigator rail");
    let start = egui::pos2(rail.right(), rail.center().y);
    let end = egui::pos2(rail.left() + NAVIGATOR_RAIL_MIN_WIDTH, rail.center().y);
    let btn = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    win.frame(
        egui::Modifiers::NONE,
        vec![egui::Event::PointerMoved(start)],
    );
    win.frame(egui::Modifiers::NONE, vec![btn(start, true)]);
    win.frame(egui::Modifiers::NONE, vec![egui::Event::PointerMoved(end)]);
    win.frame(egui::Modifiers::NONE, vec![btn(end, false)]);
    win.settle();

    let toggle = win
        .app
        .spine_filter_bar()
        .and_then(|s| s.toggle_chip)
        .expect("Spine filter toggle chip at 160pt");
    win.click(toggle.center());
    let body = win.app.spine_body().expect("spine body");
    let opened = win
        .app
        .spine_filter_bar()
        .expect("expanded Spine filter bar at 160pt");
    assert!(opened.expanded);
    for control in &opened.controls {
        assert!(
            body.expand(0.5).contains_rect(control.rect),
            "Spine filter control {:?} at {:?} overflowed narrow spine body {:?}",
            control.name,
            control.rect,
            body
        );
    }
}

#[test]
fn focus_jump_is_unavailable_and_slash_is_ignored_on_step_and_report_canvases() {
    // 1. `CanvasHolds::Step` via clicking a real multi-output step row in the Spine.
    let mut win = Live::crosswalk();
    assert_eq!(
        win.app.availability_of("focus-jump"),
        Some(brightfield_keys::Availability::Available)
    );
    let shape_band_id = win
        .app
        .protocol_model()
        .folded
        .bands
        .iter()
        .find(|b| b.stage == ResolvedStage::Shape)
        .expect("Shape band")
        .id
        .clone();
    win.app
        .protocol_model_mut()
        .toggle_stage_fold(&shape_band_id);
    win.settle();
    let step_row_rect = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Step && r.control)
        .expect("expanded Shape reveals a clickable step row in Spine")
        .rect;
    win.app.protocol_model_mut().filter_search_focused = true;
    win.click(step_row_rect.center());
    assert!(
        matches!(win.app.canvas_holds(), CanvasHolds::Step { .. }),
        "clicking a step row must open CanvasHolds::Step, got {:?}",
        win.app.canvas_holds()
    );
    assert!(
        !win.app.protocol_model().filter_search_focused,
        "leaving Graph for Step pane must clear filter_search_focused"
    );
    assert!(
        win.app.graph_filter_bar().is_none(),
        "Graph filter header must not render on Step pane"
    );
    assert!(
        matches!(
            win.app.availability_of("focus-jump"),
            Some(brightfield_keys::Availability::Missing(_))
        ),
        "focus-jump must be unavailable on Step pane: {:?}",
        win.app.availability_of("focus-jump")
    );
    win.run(vec![
        vec![
            key_down(egui::Key::Slash),
            egui::Event::Text("/".to_owned()),
        ],
        Vec::new(),
    ]);
    assert!(
        !win.app.protocol_model().filter_search_focused,
        "/ must not focus hidden filter search on Step pane"
    );

    // 2. `CanvasHolds::Report` via clicking a Report node on a Protocol carrying `report.md`.
    let dir = tempfile::tempdir().expect("temp report protocol dir");
    std::fs::create_dir_all(dir.path().join("models")).expect("models dir");
    std::fs::write(
        dir.path().join("arcform.yaml"),
        "name: reported\nengine: duckdb\nsteps:\n  - name: build_items\n    sql: models/items.sql\n",
    )
    .expect("write manifest");
    std::fs::write(
        dir.path().join("models/items.sql"),
        "CREATE TABLE items AS SELECT 1 AS id;\n",
    )
    .expect("write sql");
    std::fs::write(
        dir.path().join("report.md"),
        "---\ntitle: Items Report\n---\n\n# Items\n",
    )
    .expect("write report");
    let inputs = load_protocol_offline(&dir.path().join("arcform.yaml").to_string_lossy())
        .expect("load reported protocol");
    let mut report_win = Live::open(Boot::protocol(inputs, Flow::Vertical, None));
    assert_eq!(
        report_win.app.availability_of("focus-jump"),
        Some(brightfield_keys::Availability::Available)
    );
    let report_row_rect = report_win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label.to_ascii_lowercase().contains("report"))
        .expect("Report row in Spine")
        .rect;
    report_win.app.protocol_model_mut().filter_search_focused = true;
    report_win.click(report_row_rect.center());
    assert!(
        matches!(report_win.app.canvas_holds(), CanvasHolds::Report { .. }),
        "clicking Report row must open CanvasHolds::Report, got {:?}",
        report_win.app.canvas_holds()
    );
    assert!(
        !report_win.app.protocol_model().filter_search_focused,
        "leaving Graph for Report pane must clear filter_search_focused"
    );
    assert!(
        report_win.app.graph_filter_bar().is_none(),
        "Graph filter header must not render on Report pane"
    );
    assert!(
        matches!(
            report_win.app.availability_of("focus-jump"),
            Some(brightfield_keys::Availability::Missing(_))
        ),
        "focus-jump must be unavailable on Report pane: {:?}",
        report_win.app.availability_of("focus-jump")
    );
    report_win.run(vec![
        vec![
            key_down(egui::Key::Slash),
            egui::Event::Text("/".to_owned()),
        ],
        Vec::new(),
    ]);
    assert!(
        !report_win.app.protocol_model().filter_search_focused,
        "/ must not focus hidden filter search on Report pane"
    );

    // 3. Steps sheet open while `canvas_holds()` is still `CanvasHolds::Graph`:
    //    `graph_filter_header_visible()` is false, so `focus-jump` is unavailable
    //    and pressing `/` leaves `filter_search_focused == false`.
    let mut sheet_win = Live::crosswalk();
    sheet_win.app.protocol_model_mut().filter_search_focused = true;
    sheet_win.app.protocol_model_mut().set_show_sheet(true);
    sheet_win.settle();
    assert_eq!(
        sheet_win.app.canvas_holds(),
        &CanvasHolds::Graph,
        "Steps sheet keeps canvas_holds == CanvasHolds::Graph"
    );
    assert!(sheet_win.app.protocol_model().show_sheet());
    assert!(
        sheet_win.app.graph_filter_bar().is_none(),
        "Graph filter header must not render while Steps sheet is open"
    );
    assert!(
        matches!(
            sheet_win.app.availability_of("focus-jump"),
            Some(brightfield_keys::Availability::Missing(_))
        ),
        "focus-jump must be unavailable while Steps sheet is open: {:?}",
        sheet_win.app.availability_of("focus-jump")
    );
    assert!(
        !sheet_win.app.protocol_model().filter_search_focused,
        "Steps sheet frame must clear filter_search_focused while canvas_holds == Graph"
    );
    sheet_win.run(vec![vec![
        key_down(egui::Key::Slash),
        egui::Event::Text("/".to_owned()),
    ]]);
    assert!(
        !sheet_win.app.keys_answered().contains(&"focus-jump"),
        "/ must not dispatch focus-jump while Steps sheet is open: {:?}",
        sheet_win.app.keys_answered()
    );
    sheet_win.run(vec![Vec::new()]);
    assert!(
        !sheet_win.app.protocol_model().filter_search_focused,
        "/ must not focus hidden filter search while Steps sheet is open"
    );

    // 4. Empty Protocol (`empty_protocol().is_some()`): filter header hidden,
    //    `focus-jump` unavailable, and `/` ignored.
    let empty_dir = tempfile::tempdir().expect("temp empty protocol parent");
    let mut empty_win = Live::open(Boot::empty());
    let ctx = empty_win.ctx.clone();
    empty_win.app.make_new_protocol_in(&ctx, empty_dir.path());
    empty_win.settle();
    assert!(empty_win.app.empty_protocol().is_some());
    assert!(
        empty_win.app.graph_filter_bar().is_none(),
        "Graph filter header must not render on an empty Protocol"
    );
    assert!(
        matches!(
            empty_win.app.availability_of("focus-jump"),
            Some(brightfield_keys::Availability::Missing(_))
        ),
        "focus-jump must be unavailable on an empty Protocol: {:?}",
        empty_win.app.availability_of("focus-jump")
    );
    empty_win.run(vec![vec![
        key_down(egui::Key::Slash),
        egui::Event::Text("/".to_owned()),
    ]]);
    assert!(
        !empty_win.app.keys_answered().contains(&"focus-jump"),
        "/ must not dispatch focus-jump on an empty Protocol: {:?}",
        empty_win.app.keys_answered()
    );
    empty_win.run(vec![Vec::new()]);
    assert!(
        !empty_win.app.protocol_model().filter_search_focused,
        "/ must not focus hidden filter search on an empty Protocol"
    );
}

#[test]
fn spine_filter_search_escape_unwinds_query_then_chips() {
    let mut win = scenes::data_file();
    assert!(!win.app.graph_on_canvas());
    if win.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
        let caret = win
            .app
            .rail_collapse_rect(NAVIGATOR_RAIL)
            .expect("navigator collapse caret")
            .center();
        win.click(caret);
    }

    // Open the Spine filter strip.
    let toggle = win
        .app
        .spine_filter_bar()
        .and_then(|d| d.toggle_chip)
        .expect("Spine filter toggle chip drawn");
    win.click(toggle.center());
    assert!(win.app.protocol_model().spine_filter_open);

    // Activate a stage chip, then click the Spine search field and type a query.
    let stage_rect = win
        .app
        .spine_filter_bar()
        .expect("Spine filter strip drawn")
        .stage_chips
        .iter()
        .find_map(|(st, _, r)| st.as_ref().map(|_| *r))
        .expect("at least one stage chip in Spine filter strip");
    win.click(stage_rect.center());
    let chosen_stage = win
        .app
        .protocol_model()
        .filter
        .stage
        .clone()
        .expect("stage chip activated");

    let search_rect = win
        .app
        .spine_filter_bar()
        .and_then(|d| d.search_rect)
        .expect("Spine filter search input drawn");
    win.click(search_rect.center());
    win.run(vec![
        vec![egui::Event::Text("housing".to_owned())],
        Vec::new(),
    ]);
    assert!(
        win.app.protocol_model().filter_search_focused,
        "clicking and typing in Spine search field must set filter_search_focused"
    );
    assert_eq!(win.app.protocol_model().filter.query, "housing");
    assert_eq!(
        win.app.protocol_model().filter.stage,
        Some(chosen_stage.clone())
    );

    // 1st Escape: blurs Spine search and clears query, keeping the stage chip.
    win.run(vec![vec![key_down(egui::Key::Escape)], Vec::new()]);
    assert!(
        !win.app.protocol_model().filter_search_focused,
        "1st Escape must blur Spine search field"
    );
    assert_eq!(
        win.app.protocol_model().filter.query,
        "",
        "1st Escape must clear Spine search query"
    );
    assert_eq!(
        win.app.protocol_model().filter.stage,
        Some(chosen_stage),
        "1st Escape must keep active stage chip"
    );

    // 2nd Escape (with Outline focused): clears active stage chip.
    win.run(vec![vec![key_down(egui::Key::Escape)], Vec::new()]);
    assert!(
        win.app.protocol_model().filter.stage.is_none(),
        "2nd Escape must clear active stage chip"
    );
    assert!(!win.app.protocol_model().has_active_filter());
}

#[test]
fn selector_grammar_narrows_graph_reports_unresolvable_and_clears_on_escape() {
    let mut win = Live::crosswalk();
    let acquire_band_id = win
        .app
        .protocol_model()
        .folded
        .bands
        .iter()
        .find(|b| b.stage == ResolvedStage::Acquire)
        .expect("Acquire band")
        .id
        .clone();
    let resolved = "file.edgar_gleif.build/resolved.parquet".to_string();
    let sink = "file.edgar_gleif.build/edgar_gleif.parquet".to_string();

    // At rest, no selector notice is shown.
    assert!(
        win.app
            .graph_filter_bar()
            .expect("filter bar")
            .selector_notice
            .is_none(),
        "resting filter bar must show no selector notice"
    );

    // 1. Focus search via `/` and type `+resolved.parquet` (upstream lineage).
    win.run(vec![
        vec![
            key_down(egui::Key::Slash),
            egui::Event::Text("/".to_owned()),
        ],
        Vec::new(),
    ]);
    win.type_text("+resolved.parquet");
    let matches = &win.app.protocol_model().filter_matches;
    assert!(matches.active);
    assert!(matches.selector_issue.is_none());
    assert!(
        matches.visible_matches.contains(&acquire_band_id),
        "+resolved.parquet must keep Acquire undimmed"
    );
    assert!(matches.visible_matches.contains(&resolved));
    assert!(
        !matches.visible_matches.contains(&sink),
        "+resolved.parquet must dim downstream terminal sink"
    );
    assert!(win
        .app
        .graph_filter_bar()
        .expect("filter bar")
        .selector_notice
        .is_none());

    // 2. Operator selector `op:splink` keeps `resolve` edges and `resolved.parquet`
    //    full ink while dimming unrelated nodes and Spine rows.
    win.app
        .protocol_model_mut()
        .set_filter_query("op:splink".to_string());
    win.settle();
    let op_matches = &win.app.protocol_model().filter_matches;
    assert!(op_matches.visible_matches.contains(&resolved));
    assert!(!op_matches.visible_matches.contains(&sink));
    assert!(op_matches.matched_edge_steps.contains("resolve"));
    assert!(op_matches.selector_issue.is_none());

    // 3. Shield operator `op:finetype_validate` keeps the guarded terminal sink
    //    and its shield edge undimmed.
    win.app
        .protocol_model_mut()
        .set_filter_query("op:finetype_validate".to_string());
    win.settle();
    let shield_matches = &win.app.protocol_model().filter_matches;
    assert!(shield_matches.visible_matches.contains(&sink));
    assert!(shield_matches.matched_shield_targets.contains(&sink));
    assert!(shield_matches.selector_issue.is_none());

    // 4. Unresolvable selector dims the graph and renders a bounded inline notice.
    win.app
        .protocol_model_mut()
        .set_filter_query("+missing_asset+".to_string());
    win.settle();
    let bar = win.app.graph_filter_bar().expect("filter bar");
    let (msg, notice_rect) = bar
        .selector_notice
        .as_ref()
        .expect("unresolvable selector must render inline notice");
    assert_eq!(msg, "No step or table matches \"missing_asset\".");
    assert!(
        bar.rect.expand(0.5).contains_rect(*notice_rect),
        "selector notice {:?} must stay bounded inside filter bar {:?}",
        notice_rect,
        bar.rect
    );
    assert!(win
        .app
        .protocol_model()
        .filter_matches
        .visible_matches
        .is_empty());

    // 5. Invalid selector syntax reports its plain-English error and remains
    //    bounded even at a narrow viewport.
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(720.0, 680.0));
    win.app
        .protocol_model_mut()
        .set_filter_query("unknown:foo".to_string());
    win.settle();
    let narrow_bar = win.app.graph_filter_bar().expect("narrow filter bar");
    let (err_msg, err_rect) = narrow_bar
        .selector_notice
        .as_ref()
        .expect("invalid selector syntax must render inline notice");
    assert!(
        err_msg.contains("Unknown selector \"unknown:\""),
        "unexpected error message: {err_msg}"
    );
    assert!(
        narrow_bar.rect.expand(0.5).contains_rect(*err_rect),
        "narrow selector notice {:?} overflowed filter bar {:?}",
        err_rect,
        narrow_bar.rect
    );

    // 6. Clearing via Escape removes the query and clears the notice.
    win.press_key(egui::Key::Escape);
    if win.app.protocol_model().has_active_filter() {
        win.press_key(egui::Key::Escape);
    }
    assert!(!win.app.protocol_model().filter_matches.active);
    assert!(
        win.app
            .graph_filter_bar()
            .expect("filter bar after Esc")
            .selector_notice
            .is_none(),
        "clearing filters must clear the selector notice"
    );
}

#[test]
fn spine_filter_strip_reports_selector_notice_bounded_inside_narrow_rail() {
    let mut win = scenes::data_file();
    if win.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
        let caret = win
            .app
            .rail_collapse_rect(NAVIGATOR_RAIL)
            .expect("navigator collapse caret")
            .center();
        win.click(caret);
    }
    let toggle = win
        .app
        .spine_filter_bar()
        .and_then(|d| d.toggle_chip)
        .expect("Spine filter toggle chip");
    win.click(toggle.center());
    win.app
        .protocol_model_mut()
        .set_filter_query("op:nonexistent".to_string());
    win.settle();

    let body = win.app.spine_body().expect("spine body");
    let strip = win.app.spine_filter_bar().expect("expanded spine filter");
    let (msg, rect) = strip
        .selector_notice
        .as_ref()
        .expect("Spine filter strip must surface unresolvable selector notice");
    assert_eq!(msg, "No operator matches \"op:nonexistent\".");
    assert!(
        body.expand(0.5).contains_rect(*rect),
        "Spine selector notice {:?} overflowed spine body {:?}",
        rect,
        body
    );
}
