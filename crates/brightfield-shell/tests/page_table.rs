//! Window end-to-end tests for spec-declared `input: table` widgets drawn on
//! the chart page: batched scroll loading, header-click sorting, and
//! hover-rest selection publishing into a bound view.

use crate::support::harness::screen;
use brightfield_engine::RecordBatch;
use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::LiveDashboard;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};

fn open_window(yaml: &str) -> MeridianApp {
    let mut live = LiveDashboard::load_str(yaml, None).expect("spec loads live");
    let composed = live.present().expect("first paint");
    let mut boot = Boot::charts(composed);
    boot.live = Some(live);
    MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
}

fn frame(app: &mut MeridianApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    frame_with_mod(app, ctx, events, egui::Modifiers::default());
}

fn frame_with_mod(
    app: &mut MeridianApp,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
    modifiers: egui::Modifiers,
) {
    let raw = egui::RawInput {
        screen_rect: Some(screen()),
        events,
        modifiers,
        ..Default::default()
    };
    let _ = ctx.run_ui(raw, |ui| app.draw(ui));
}

fn click_with_mod(
    app: &mut MeridianApp,
    ctx: &egui::Context,
    pos: egui::Pos2,
    modifiers: egui::Modifiers,
) {
    frame_with_mod(app, ctx, vec![egui::Event::PointerMoved(pos)], modifiers);
    frame_with_mod(
        app,
        ctx,
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers,
        }],
        modifiers,
    );
    frame_with_mod(
        app,
        ctx,
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers,
        }],
        modifiers,
    );
    frame(app, ctx, Vec::new());
}

fn mark_rows(app: &mut MeridianApp, mark: usize) -> usize {
    app.chart_doc_mut()
        .live_coordinator()
        .expect("live")
        .chart_rows(mark)
        .expect("mark rows")
        .iter()
        .map(RecordBatch::num_rows)
        .sum()
}

/// Hovering a row in an `input: table` does not publish on the moving frame,
/// publishes a `PointSet` clause once the pointer rests on the next frame,
/// narrows a bound plot to that row, and clears when the pointer leaves.
#[test]
fn page_table_hover_rest_publishes_point_set_and_clears_on_leave() {
    const SPEC: &str = r#"
params:
  hover: { select: intersect }
data:
  t:
    - { name: Alice, x: 1, y: 10 }
    - { name: Bob, x: 2, y: 20 }
    - { name: Charlie, x: 3, y: 30 }
vconcat:
  - plot:
      - mark: dot
        data: { from: t, filterBy: $hover }
        x: x
        y: y
    width: 400
    height: 180
  - input: table
    from: t
    as: $hover
    columns: [name, x, y]
    width: 400
    height: 150
"#;
    let mut app = open_window(SPEC);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, Vec::new());
    frame(&mut app, &ctx, Vec::new());

    assert_eq!(mark_rows(&mut app, 0), 3, "unfiltered before hover");
    let row0_rect = app
        .chart_doc()
        .page_inputs
        .table_rects
        .get("root/vconcat[1]")
        .expect("table drew")
        .rows
        .iter()
        .find(|(idx, _)| *idx == 0)
        .expect("row 0 visible")
        .1;

    // Frame 1: pointer arrives on row 0 -> moving frame, does NOT publish yet.
    frame(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(row0_rect.center())],
    );
    assert!(
        app.chart_doc()
            .live_dashboard()
            .unwrap()
            .session()
            .current_selections()
            .get("hover")
            .is_none_or(Vec::is_empty),
        "moving onto a row must not publish before the pointer rests"
    );

    // Frame 2: pointer rests on row 0 -> publishes PointSet, narrows plot to 1 row.
    frame(&mut app, &ctx, Vec::new());
    assert_eq!(mark_rows(&mut app, 0), 1, "plot narrowed to hovered row");
    let held = app
        .chart_doc()
        .live_dashboard()
        .unwrap()
        .session()
        .current_selections()
        .get("hover")
        .expect("clause on $hover");
    assert_eq!(
        held[0].1.to_string(),
        "(\"name\", \"x\", \"y\") IN (('Alice', 1, 10))"
    );

    // Pointer leaves the table -> clears clause and restores all 3 rows.
    frame(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(egui::pos2(2.0, 2.0))],
    );
    frame(&mut app, &ctx, Vec::new());
    assert_eq!(
        mark_rows(&mut app, 0),
        3,
        "plot restored when pointer leaves table"
    );
}

/// Clicking a column header sorts ascending, clicking again sorts descending,
/// and Cmd-clicking resets the sort order. Also verifies standalone input-only
/// specs (no plot or mark, like `table.yaml`) compose and draw cleanly.
#[test]
fn standalone_page_table_sorts_on_header_click_and_loads_batches() {
    const SPEC: &str = r#"
data:
  items:
    - { name: Charlie, score: 30 }
    - { name: Alice, score: 10 }
    - { name: Eve, score: 50 }
    - { name: Bob, score: 20 }
    - { name: Dave, score: 40 }
input: table
from: items
columns: [name, score]
rowBatch: 2
width: 320
height: 180
"#;
    let mut app = open_window(SPEC);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, Vec::new());
    frame(&mut app, &ctx, Vec::new());

    let table_path = "root";
    let first_name = |app: &MeridianApp| -> String {
        app.chart_doc()
            .page_inputs
            .tables
            .get(table_path)
            .expect("table model")
            .rows[0]
            .cells[0]
            .clone()
    };
    assert_eq!(first_name(&app), "Charlie");

    let score_hdr = app
        .chart_doc()
        .page_inputs
        .table_rects
        .get(table_path)
        .expect("table rects")
        .headers
        .iter()
        .find(|(name, _)| name == "score")
        .expect("score header")
        .1;

    // Click 1: ascending -> Alice (10) first.
    click_with_mod(
        &mut app,
        &ctx,
        score_hdr.center(),
        egui::Modifiers::default(),
    );
    assert_eq!(first_name(&app), "Alice");

    // Click 2: descending -> Eve (50) first.
    click_with_mod(
        &mut app,
        &ctx,
        score_hdr.center(),
        egui::Modifiers::default(),
    );
    assert_eq!(first_name(&app), "Eve");

    // Cmd-click: reset -> natural order (Charlie) first.
    let cmd = egui::Modifiers {
        command: true,
        ..Default::default()
    };
    click_with_mod(&mut app, &ctx, score_hdr.center(), cmd);
    assert_eq!(first_name(&app), "Charlie");

    // Batch loading on scroll: table starts with rowBatch=2 (total 5) and loads
    // subsequent batches automatically as the body sees the bottom of the list.
    assert_eq!(
        app.chart_doc()
            .page_inputs
            .tables
            .get(table_path)
            .unwrap()
            .total_rows,
        5
    );
    for _ in 0..3 {
        frame(&mut app, &ctx, Vec::new());
    }
    assert_eq!(
        app.chart_doc()
            .page_inputs
            .tables
            .get(table_path)
            .unwrap()
            .rows
            .len(),
        5,
        "batched scroll loading fetched all 5 rows"
    );
}
