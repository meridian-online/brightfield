//! Regression tests for widening the data grid and counting visible columns.
//!
//! 1. Widening a data grid pane with a long text column reveals adjacent
//!    columns instead of stretching one column across the freed width.
//! 2. The header's `"N of M columns"` readout matches the actual count of
//!    visible columns: never off by one on clipped rightmost columns, never
//!    `"0 of N"` when a column fills the viewport, and omitted when all
//!    columns of the table are visible.

use brightfield_shell::app::ChartDoc;
use brightfield_shell::data_grid::{
    min_column_width, DataGridItem, TableDrawn, NATURAL_MAX_COLUMN_WIDTH,
};
use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::LiveDashboard;
use brightfield_shell::protocol::NodeView;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_workbench::arrangement;
use brightfield_workbench::{Item, ItemCtx, PaneKey};

/// A 14-column airports-shaped inline table where `name` contains a 60-char
/// value alongside short neighbour columns (`city`, `country`, `iata`, `icao`,
/// etc.).
const AIRPORTS_SPEC: &str = r#"
data:
  t:
    - { id: 11979, name: "Nagurskoye", city: "Nagurskoye", country: "Russia", iata: "\\N", icao: "UODN", latitude: 80.80, longitude: 47.66, altitude: 59, timezone: 3, dst: "N", tz: "Europe/Moscow", kind: "airport", source: "OurAirports" }
    - { id: 13011, name: "[Duplicate] Illertissen see EDMI - ED-0425 location moved", city: "Illertissen", country: "Germany", iata: "\\N", icao: "EDMI", latitude: 89.50, longitude: 10.12, altitude: 1690, timezone: 1, dst: "E", tz: "Europe/Berlin", kind: "airport", source: "OurAirports" }
plot:
  - mark: dot
    data: { from: t }
    x: longitude
    y: latitude
"#;

fn live_doc(yaml: &str) -> ChartDoc {
    let mut live = LiveDashboard::load_str(yaml, None).expect("load live spec");
    let composed = live.present().expect("present");
    let mut doc = ChartDoc::headless(composed);
    doc.attach_live(live);
    doc
}

/// Independently count visible columns from drawn header rects and clips
/// (whole columns plus partially clipped columns exposing at least half of
/// their width and at least `min_column_width()`, or 1 if any header slice is
/// painted).
fn count_visible_columns(drawn: &TableDrawn) -> usize {
    let min_w = min_column_width();
    let count = drawn
        .header_cells
        .iter()
        .filter(|(_, rect, clip)| {
            let shown = clip.intersect(*rect);
            shown.height() > 0.5
                && shown.width() > 0.5
                && (clip.contains_rect(rect.shrink(0.5))
                    || (shown.width() >= min_w && shown.width() * 2.0 >= rect.width()))
        })
        .count();
    if count > 0 {
        return count;
    }
    usize::from(drawn.header_cells.iter().any(|(_, rect, clip)| {
        let shown = clip.intersect(*rect);
        shown.width() > 0.5 && shown.height() > 0.5
    }))
}

/// Widening the data grid pane reveals adjacent columns (`city`, `country`,
/// `iata`, `icao`) instead of stretching `name` across the freed width, and
/// `TableDrawn::on_screen()` matches the actual count of visible columns.
#[test]
fn widening_the_data_grid_pane_reveals_adjacent_columns_instead_of_stretching_one() {
    let doc = live_doc(AIRPORTS_SPEC);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(320.0, 260.0))
        .build_ui_state(
            move |ui, state: &mut (ChartDoc, DataGridItem)| {
                brightfield_shell::design::apply(ui.ctx(), Mode::Light);
                let (doc, item) = state;
                let mut requests = Vec::new();
                let mut cx = ItemCtx::new(
                    Mode::Light,
                    PaneKey::new(item.item_id()),
                    egui_tiles::TileId::from_u64(1),
                    true,
                    &mut requests,
                );
                item.ui(doc, ui, &mut cx);
            },
            (doc, DataGridItem::new()),
        );
    harness.run();

    let narrow = harness
        .state()
        .0
        .grid_drawn()
        .cloned()
        .expect("narrow grid drew");
    assert_eq!(narrow.columns, 14);
    let narrow_name = narrow
        .header_cells
        .iter()
        .find(|(col, ..)| *col == 1)
        .expect("name column header drew")
        .1;
    assert!(
        narrow_name.width() <= NATURAL_MAX_COLUMN_WIDTH + 0.5,
        "auto-sized `name` column took {} pt, exceeding NATURAL_MAX_COLUMN_WIDTH ({})",
        narrow_name.width(),
        NATURAL_MAX_COLUMN_WIDTH
    );
    let narrow_visible = count_visible_columns(&narrow);
    assert_eq!(
        narrow.on_screen(),
        narrow_visible,
        "narrow visible column count ({}) must match actual drawn columns ({narrow_visible})",
        narrow.on_screen()
    );
    assert!(
        narrow.on_screen() >= 2,
        "at 320 pt wide, both `id` and `name` are drawn so count must be >= 2, got {}",
        narrow.on_screen()
    );

    // Widen the grid pane (as happens when collapsing a sidebar).
    harness.set_size(egui::vec2(640.0, 260.0));
    harness.run();

    let wide = harness
        .state()
        .0
        .grid_drawn()
        .cloned()
        .expect("widened grid drew");
    let wide_name = wide
        .header_cells
        .iter()
        .find(|(col, ..)| *col == 1)
        .expect("name column header drew after widen")
        .1;
    assert!(
        (wide_name.width() - narrow_name.width()).abs() < 0.5,
        "widening the pane stretched `name` from {} pt to {} pt instead of keeping its width",
        narrow_name.width(),
        wide_name.width()
    );
    let wide_visible = count_visible_columns(&wide);
    assert_eq!(
        wide.on_screen(),
        wide_visible,
        "widened visible column count ({}) must match actual drawn columns ({wide_visible})",
        wide.on_screen()
    );
    assert!(
        wide.on_screen() >= narrow.on_screen() + 3,
        "widening from 320 pt to 640 pt should expose at least 3 additional columns \
         (city, country, iata/icao), went from {} to {}",
        narrow.on_screen(),
        wide.on_screen()
    );
    // Verify city (col 2), country (col 3), iata (col 4), and icao (col 5) are visible.
    for (col_idx, label) in [(2, "city"), (3, "country"), (4, "iata"), (5, "icao")] {
        let (_, rect, clip) = wide
            .header_cells
            .iter()
            .find(|(c, ..)| *c == col_idx)
            .unwrap_or_else(|| panic!("column {label} (index {col_idx}) missing after widen"));
        assert!(
            TableDrawn::header_cell_visible(*rect, *clip),
            "column {label} should be visible after widening the pane: rect={rect:?}, clip={clip:?}"
        );
    }

    // Verify text cells preserve both left and right `pad_x` insets and that a
    // value wider than `NATURAL_MAX_COLUMN_WIDTH` truncates with an ellipsis
    // inside its column instead of overflowing into the next column.
    let pad_x = meridian_design::control::binding(meridian_design::spacing::ROW_DENSE).pad_x;
    let painted_texts = collect_painted_texts(&harness.output().shapes);
    let short_cell = painted_texts
        .iter()
        .find(|(text, rect)| text == "Nagurskoye" && wide_name.x_range().contains(rect.center().x))
        .expect("short name cell painted inside name column");
    assert!(
        (short_cell.1.left() - (wide_name.left() + pad_x)).abs() <= 1.0,
        "text cell left edge ({}) should keep pad_x ({pad_x}) from column left ({})",
        short_cell.1.left(),
        wide_name.left()
    );
    let long_cell = painted_texts
        .iter()
        .find(|(text, rect)| {
            text.starts_with("[Duplicate] Illertissen") && wide_name.x_range().contains(rect.left())
        })
        .expect("long name cell painted inside name column");
    assert!(
        (long_cell.1.left() - (wide_name.left() + pad_x)).abs() <= 1.0,
        "truncated text cell left edge ({}) should keep pad_x ({pad_x}) from column left ({})",
        long_cell.1.left(),
        wide_name.left()
    );
    assert!(
        long_cell.1.right() <= wide_name.right() - pad_x + 1.0,
        "truncated text cell right edge ({}) should stay clear of column right ({}) by pad_x ({pad_x})",
        long_cell.1.right(),
        wide_name.right()
    );
    assert!(
        long_cell.0.contains('\u{2026}'),
        "long text cell should draw truncated with an ellipsis, got {:?}",
        long_cell.0
    );
}

/// Flatten painted text galleys and their bounding rects from a frame's shapes.
fn collect_painted_texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, egui::Rect)> {
    fn walk(shape: &egui::epaint::Shape, out: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::epaint::Shape::Text(t) => {
                let rect = egui::Rect::from_min_size(t.pos, t.galley.size());
                let rendered: String = t
                    .galley
                    .rows
                    .iter()
                    .flat_map(|r| r.glyphs.iter().map(|g| g.chr))
                    .collect();
                out.push((rendered, rect));
            }
            egui::epaint::Shape::Vec(list) => {
                for s in list {
                    walk(s, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for clipped in shapes {
        walk(&clipped.shape, &mut out);
    }
    out
}

/// Write a temporary CSV and boot a headless `MeridianApp` at 1440x900 inside
/// an `egui_kittest::Harness`.
fn open_csv_window(
    csv_name: &str,
    csv_body: &str,
) -> (
    tempfile::TempDir,
    egui_kittest::Harness<'static, MeridianApp>,
) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join(csv_name);
    std::fs::write(&path, csv_body).expect("write fixture csv");
    let boot = Boot::data_file(path.to_str().expect("utf-8 path")).expect("boot data file");
    let app = MeridianApp::headless(boot, Mode::Light);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1440.0, 900.0))
        .build_ui_state(
            |ui, app: &mut MeridianApp| {
                app.draw(ui);
            },
            app,
        );
    for _ in 0..3 {
        harness.step();
    }
    (dir, harness)
}

/// Collapsing the right rail in Chart+Grid split view over a 14-column
/// airports-shaped CSV widens the grid pane, reveals adjacent columns instead
/// of stretching `name`, and keeps the header `"N of 14 columns"` counter
/// equal to the actual number of visible columns.
#[test]
fn collapsing_rail_on_airports_split_reveals_columns_and_counts_accurately() {
    let mut csv = String::from(
        "id,name,city,country,iata,icao,latitude,longitude,altitude,timezone,dst,tz,kind,source\n",
    );
    csv.push_str("1,Goroka Airport,Goroka,Papua New Guinea,GKA,AYGA,-6.081689,145.391881,5282,10,U,Pacific/Port_Moresby,airport,OurAirports\n");
    csv.push_str("2,Madang Airport,Madang,Papua New Guinea,MAG,AYMD,-5.207083,145.7887,20,10,U,Pacific/Port_Moresby,airport,OurAirports\n");
    csv.push_str("13011,[Duplicate] Illertissen see EDMI - ED-0425 location moved,Illertissen,Germany,\\N,EDMI,89.5,10.12,1690,1,E,Europe/Berlin,airport,OurAirports\n");
    csv.push_str("11979,Nagurskoye,Nagurskoye,Russia,\\N,UODN,80.80,47.66,59,3,N,Europe/Moscow,airport,OurAirports\n");

    let (_dir, mut harness) = open_csv_window("airports.csv", &csv);

    // Move to the split Chart+Grid view with both the expanded left rail and
    // open right rail, matching the 4-pane dashboard layout at 1440x900.
    {
        let app = harness.state_mut();
        if app.canvas_holds().view() == Some(NodeView::Grid) {
            app.open_queue().ask_verb("show-chart");
        }
        app.open_queue().ask_verb("split-canvas");
        if app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
            app.open_queue().ask_verb("cycle-spine-width");
        }
        if app.rail_is_collapsed(arrangement::INSPECTOR_RAIL) {
            app.open_queue().ask_verb("toggle-inspector-rail");
        }
    }
    for _ in 0..4 {
        harness.step();
    }

    let before_grid_w = harness
        .state()
        .canvas_panes()
        .pane("grid")
        .expect("grid pane in split view")
        .body
        .width();
    let before_drawn = harness
        .state()
        .chart_doc()
        .grid_drawn()
        .cloned()
        .expect("grid drawn before collapse");
    let before_name_w = before_drawn
        .header_cells
        .iter()
        .find(|(c, ..)| *c == 1)
        .expect("name header before collapse")
        .1
        .width();
    let before_visible = count_visible_columns(&before_drawn);
    assert_eq!(before_drawn.on_screen(), before_visible);
    assert!(
        before_name_w <= NATURAL_MAX_COLUMN_WIDTH + 0.5,
        "`name` column width before collapse ({before_name_w}) exceeds NATURAL_MAX_COLUMN_WIDTH"
    );
    let (_, before_note) = harness
        .state()
        .canvas_panes()
        .rows_note
        .clone()
        .expect("14-column split grid shows column counter");
    assert_eq!(
        before_note,
        format!("{before_visible} of 14 columns"),
        "before-collapse header counter must match actual visible columns"
    );

    // Collapse the right rail to widen the split dashboard and grid pane.
    harness
        .state_mut()
        .open_queue()
        .ask_verb("toggle-inspector-rail");
    for _ in 0..4 {
        harness.step();
    }

    let after_grid_w = harness
        .state()
        .canvas_panes()
        .pane("grid")
        .expect("grid pane after collapse")
        .body
        .width();
    assert!(
        after_grid_w > before_grid_w + 80.0,
        "collapsing the right rail should widen the grid pane ({before_grid_w} -> {after_grid_w})"
    );
    let after_drawn = harness
        .state()
        .chart_doc()
        .grid_drawn()
        .cloned()
        .expect("grid drawn after collapse");
    let after_name_w = after_drawn
        .header_cells
        .iter()
        .find(|(c, ..)| *c == 1)
        .expect("name header after collapse")
        .1
        .width();
    assert!(
        (after_name_w - before_name_w).abs() < 0.5,
        "collapsing the right rail stretched `name` from {before_name_w} to {after_name_w}"
    );
    let after_visible = count_visible_columns(&after_drawn);
    assert_eq!(after_drawn.on_screen(), after_visible);
    assert!(
        after_visible > before_visible,
        "widening the grid pane should reveal additional columns ({before_visible} -> {after_visible})"
    );
    let (_, after_note) = harness
        .state()
        .canvas_panes()
        .rows_note
        .clone()
        .expect("14-column grid still shows column counter");
    assert_eq!(
        after_note,
        format!("{after_visible} of 14 columns"),
        "after-collapse header counter must match actual visible columns"
    );
}

/// A 4-column table where all 4 columns fit on screen reports 4 of 4 and omits
/// the off-screen column counter instead of showing `"3 of 4 columns"`.
#[test]
fn four_column_grid_with_all_columns_visible_reports_no_off_screen_counter() {
    let csv = "\
name,country,subcountry,geonameid
's-Gravenzande,Netherlands,South Holland,2747364
's-Hertogenbosch,Netherlands,North Brabant,2747351
Aachen,Germany,North Rhine-Westphalia,3247449
Aalborg,Denmark,North Denmark,2624886
";
    let (_dir, harness) = open_csv_window("world_cities.csv", csv);
    let drawn = harness
        .state()
        .chart_doc()
        .grid_drawn()
        .cloned()
        .expect("4-column grid drew");
    assert_eq!(drawn.columns, 4);
    assert_eq!(
        drawn.on_screen(),
        4,
        "all 4 visible columns must be counted: header_cells={:?}",
        drawn.header_cells
    );
    assert!(
        !drawn.some_column_is_off_screen(),
        "4-column grid with all 4 columns visible must not report columns off screen"
    );
    assert_eq!(
        harness.state().canvas_panes().rows_note,
        None,
        "header must not display an off-screen counter when all 4 columns are visible"
    );
}

/// A 10-column table whose first column has long strings in a narrow viewport
/// never reports `"0 of 10 columns"` - including when the pane is narrower
/// than half of the first column's width - and matches the actual visible
/// column readout in the full window.
#[test]
fn wide_first_column_in_narrow_grid_never_reports_zero_of_n_columns() {
    // 1. Direct grid harness over a table whose first column is capped at
    //    `NATURAL_MAX_COLUMN_WIDTH` (240 pt), laid out at 100 pt wide (< half
    //    of 240 pt). No column satisfies `header_cell_visible`, exercising the
    //    fallback in `TableDrawn::on_screen()` directly so it reports 1 rather
    //    than 0.
    const WIDE_FIRST_SPEC: &str = r#"
data:
  t:
    - { model: "AWD-LSTM - 3-layer LSTM (tied) + continuous cache pointer + dynamic evaluation", org: "Salesforce", year: 2017 }
    - { model: "AlphaFold", org: "DeepMind", year: 2020 }
plot:
  - mark: dot
    data: { from: t }
    x: year
    y: year
"#;
    let doc = live_doc(WIDE_FIRST_SPEC);
    let mut pane_harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(100.0, 220.0))
        .build_ui_state(
            move |ui, state: &mut (ChartDoc, DataGridItem)| {
                brightfield_shell::design::apply(ui.ctx(), Mode::Light);
                let (doc, item) = state;
                let mut requests = Vec::new();
                let mut cx = ItemCtx::new(
                    Mode::Light,
                    PaneKey::new(item.item_id()),
                    egui_tiles::TileId::from_u64(1),
                    true,
                    &mut requests,
                );
                item.ui(doc, ui, &mut cx);
            },
            (doc, DataGridItem::new()),
        );
    pane_harness.run();
    let narrow = pane_harness
        .state()
        .0
        .grid_drawn()
        .cloned()
        .expect("narrow grid drew");
    assert!(
        !narrow
            .header_cells
            .iter()
            .any(|(_, rect, clip)| TableDrawn::header_cell_visible(*rect, *clip)),
        "100 pt pane over a 240 pt first column should exercise the fallback: {:?}",
        narrow.header_cells
    );
    assert_eq!(
        narrow.on_screen(),
        1,
        "narrow pane with a painted column slice must report 1 rather than 0"
    );

    // 2. Full window over a 10-column table with a wide first column: assert
    //    unconditionally that the off-screen readout is drawn, never says
    //    `0 of 10 columns`, and matches the independently counted visible
    //    columns.
    let csv = "\
model,organisation,domain,publication_year,parameters,compute,access,country,authors,link
AWD-LSTM - 3-layer LSTM (tied) + continuous cache pointer + dynamic evaluation,Salesforce Research,Language,2017,24000000,1.2e19,open,USA,Merity et al.,https://example.org/awd
AlphaFold,Google DeepMind,Biology,2020,93000000,1.4e23,open,UK,Jumper et al.,https://example.org/af
";
    let (_dir, mut harness) = open_csv_window("models.csv", csv);
    harness.set_size(egui::vec2(900.0, 640.0));
    for _ in 0..3 {
        harness.step();
    }
    let drawn = harness
        .state()
        .chart_doc()
        .grid_drawn()
        .cloned()
        .expect("10-column grid drew");
    let visible = count_visible_columns(&drawn);
    assert!(
        (1..10).contains(&visible),
        "expected partial view of 10 columns, got {visible}"
    );
    assert_eq!(drawn.on_screen(), visible);
    let (_, note) = harness
        .state()
        .canvas_panes()
        .rows_note
        .clone()
        .expect("10-column grid at 900x640 must draw its off-screen column counter");
    assert_ne!(note, "0 of 10 columns", "must never report 0 of 10 columns");
    assert_eq!(note, format!("{visible} of 10 columns"));
}
