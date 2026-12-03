//! A fast wheel down the grid over the California Housing Parquet keeps up:
//! the frame never waits on a read, and every row it shows carries its values.
//!
//! The grid holds a window of rows around the screen and reads the next one on
//! a worker while the held one still covers it, so a scroll is served from
//! rows already held. A read on the frame itself is left for a jump past the
//! held window, which this test also makes, to show it still draws values.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use brightfield_engine::coordinator::Coordinator;
use brightfield_engine::RowsView;
use brightfield_shell::app::ChartDoc;
use brightfield_shell::data_grid::{
    DataGridItem, EngineRows, GridCache, RowSource, Shown, PAGE_PAD,
};
use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::LiveDashboard;
use brightfield_spec::analysis::analyse_spec;
use brightfield_spec::{parse_spec, Format};
use brightfield_workbench::{Item, ItemCtx, PaneKey};

/// One frame at 60 Hz, the pace a window draws at.
const FRAME: Duration = Duration::from_micros(16_667);
/// How far one frame's wheel moves the grid: about twenty rows, 27,000 points
/// a second, faster than a hand flicks a wheel.
const WHEEL_PER_FRAME: f32 = 450.0;
const FRAMES: usize = 240;

fn housing_spec() -> String {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/california_housing.parquet");
    format!(
        "data:\n  housing: {{ file: {path:?} }}\nplot:\n  - mark: dot\n    data: {{ from: housing }}\n    x: longitude\n    y: latitude\n",
        path = path.display().to_string()
    )
}

fn live_doc(yaml: &str) -> ChartDoc {
    let mut live = LiveDashboard::load_str(yaml, None).expect("the housing spec loads");
    let composed = live.present().expect("present");
    let mut doc = ChartDoc::headless(composed);
    doc.attach_live(live);
    doc
}

fn collect_text(shape: &egui::Shape, out: &mut Vec<egui::Pos2>) {
    match shape {
        egui::Shape::Text(text) => out.push(text.pos),
        egui::Shape::Vec(shapes) => {
            for shape in shapes {
                collect_text(shape, out);
            }
        }
        _ => {}
    }
}

/// Draw the pane once with `events`, and say where its text landed.
fn frame(
    doc: &mut ChartDoc,
    item: &mut DataGridItem,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<egui::Pos2> {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1200.0, 800.0),
        )),
        events,
        ..Default::default()
    };
    let out = ctx.run_ui(raw, |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            let mut requests = Vec::new();
            let mut cx = ItemCtx::new(
                Mode::Light,
                PaneKey::new(item.item_id()),
                egui_tiles::TileId::from_u64(1),
                true,
                &mut requests,
            );
            item.ui(doc, ui, &mut cx);
        });
    });
    let mut texts = Vec::new();
    for clipped in &out.shapes {
        collect_text(&clipped.shape, &mut texts);
    }
    texts
}

/// The rows at least half on screen that drew no text.
fn blank_rows(doc: &ChartDoc, texts: &[egui::Pos2]) -> Vec<u64> {
    let drawn = doc.grid_drawn().expect("the grid draws");
    drawn
        .row_cells
        .iter()
        .filter(|(_, rect, clip)| clip.intersect(*rect).height() > rect.height() * 0.5)
        .filter(|(_, rect, _)| {
            !texts
                .iter()
                .any(|pos| rect.contains(*pos + egui::vec2(1.0, 4.0)))
        })
        .map(|(row, _, _)| *row)
        .collect()
}

fn wheel(unit: egui::MouseWheelUnit, down: f32) -> Vec<egui::Event> {
    vec![egui::Event::MouseWheel {
        unit,
        delta: egui::vec2(0.0, -down),
        modifiers: egui::Modifiers::NONE,
        phase: egui::TouchPhase::Move,
    }]
}

#[test]
fn a_fast_wheel_down_the_housing_grid_never_waits_and_shows_every_value() {
    let mut doc = live_doc(&housing_spec());
    let mut item = DataGridItem::new();
    let ctx = egui::Context::default();
    for _ in 0..3 {
        frame(&mut doc, &mut item, &ctx, Vec::new());
    }
    let drawn = doc.grid_drawn().expect("the grid draws");
    let total = drawn.rows;
    assert!(
        total > 10_000,
        "the housing table has its rows, not {total}"
    );
    let over = drawn
        .row_cells
        .iter()
        .find(|(_, rect, clip)| clip.intersect(*rect).area() > 0.0)
        .expect("a row is visible")
        .1
        .center();
    frame(
        &mut doc,
        &mut item,
        &ctx,
        vec![egui::Event::PointerMoved(over)],
    );
    let waits_before = item.waits();

    let mut slowest = Duration::ZERO;
    let mut last_row = 0;
    for n in 0..FRAMES {
        let began = Instant::now();
        let texts = frame(
            &mut doc,
            &mut item,
            &ctx,
            wheel(egui::MouseWheelUnit::Point, WHEEL_PER_FRAME),
        );
        let took = began.elapsed();
        slowest = slowest.max(took);
        let blank = blank_rows(&doc, &texts);
        assert!(
            blank.is_empty(),
            "frame {n} drew rows {blank:?} with no values"
        );
        last_row = doc
            .grid_drawn()
            .expect("the grid draws")
            .row_cells
            .last()
            .map_or(0, |r| r.0);
        if let Some(rest) = FRAME.checked_sub(took) {
            std::thread::sleep(rest);
        }
    }
    let waited = item.waits() - waits_before;
    eprintln!("scrolled to row {last_row} of {total}; slowest frame {slowest:?}; waits {waited}");
    assert!(
        last_row > 4_000,
        "the wheel moved the grid deep into the table, to row {last_row}"
    );
    // A debug build draws and reads several times slower than the release
    // build a person runs, so it is held to drawing values, not to the pace.
    // The frame's own time is printed rather than held to the budget: on a
    // machine running other builds it measures them as much as the grid, and
    // the read, the one thing here that grows with the table, is off it.
    if cfg!(not(debug_assertions)) {
        assert_eq!(
            waited, 0,
            "a frame waited on a read the worker should have made ahead of it"
        );
    }

    // A jump past the held window is read on the frame that reaches it, and
    // every frame of the jump draws its rows with their values: none is left
    // blank waiting for a read.
    let waits_before = item.waits();
    let mut events = wheel(egui::MouseWheelUnit::Page, 200.0);
    for n in 0..30 {
        let texts = frame(&mut doc, &mut item, &ctx, std::mem::take(&mut events));
        let blank = blank_rows(&doc, &texts);
        assert!(
            blank.is_empty(),
            "frame {n} of the jump drew rows {blank:?} with no values"
        );
    }
    assert!(
        item.waits() > waits_before,
        "the jump outran the held window and was read on a frame"
    );
}

/// The same scroll, one step at a time, with each read ahead let land before
/// the next step: whatever the machine's pace, a scroll that moves twenty rows
/// a step down nearly 5,000 rows crosses the held window about ten times, and
/// is served from rows read ahead every time.
#[test]
fn each_window_a_scroll_reaches_was_read_ahead_of_it() {
    let parsed = parse_spec(&housing_spec(), Format::Yaml).expect("parse");
    let analysis = analyse_spec(&parsed.spec).expect("analyse");
    let coordinator = Coordinator::load(parsed.spec, analysis, None).expect("load");
    let session = coordinator.session();
    let view = RowsView::default();
    let shown = Shown::new();
    let mut cache = GridCache::default();
    let mut rows = EngineRows::new(session, 1, 0, 0, &view, &shown, &mut cache);
    let mut read_ahead = 0;
    let mut top = 0;
    while top < 5_000 {
        let visible = top..top + 40;
        rows.prepare(visible.clone());
        if rows.reading_ahead() {
            read_ahead += 1;
            let deadline = Instant::now() + Duration::from_secs(60);
            while rows.reading_ahead() {
                assert!(Instant::now() < deadline, "the read ahead never landed");
                std::thread::sleep(Duration::from_millis(2));
                rows.prepare(visible.clone());
            }
        }
        assert!(
            (0..rows.columns().len()).all(|col| rows.cell_text(visible.end - 1, col).is_some()),
            "row {} is held with its values",
            visible.end - 1
        );
        top += 20;
    }
    assert!(rows.error().is_none(), "{:?}", rows.error());
    drop(rows);
    assert!(
        read_ahead >= 5_000 / (2 * PAGE_PAD as usize),
        "the scroll read ahead only {read_ahead} times"
    );
    assert_eq!(
        cache.waits(),
        0,
        "a step reached rows that had not been read ahead of it"
    );
}
