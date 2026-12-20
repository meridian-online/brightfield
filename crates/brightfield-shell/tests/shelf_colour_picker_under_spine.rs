//! **The colour-encoding picker opens as a card under its shelf cell, visible
//! and clickable beside a five-step spine at 1440x900.**
//!
//! When a five-step table workflow opens at 1440x900, the console and
//! inspector rails open alongside the navigator rail. The picker is not drawn
//! in the navigator rail, where a five-step spine once pushed it below the
//! rail's foot to no visible row: it hangs from the cell it was opened on,
//! inside the window above the status band, with at least 180 points for its
//! list where the window has them. The click or key that opens it must not
//! dismiss it on the next frame, and the navigator rail never takes the focus.
//!
//! Three more tests place the card directly: under a cell with room below it,
//! over a cell too low for that, and across a cell with room on neither side.

use crate::support::harness::{button, housing};

use brightfield_shell::app::CHART;
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::{load_protocol_str, OUTLINE};
use brightfield_shell::shelf::{card_placement, Binding, CARD_MIN_LIST_HEIGHT, CARD_WIDTH};
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_workbench::arrangement;
use brightfield_workbench::channel::ShelfChannel;
use brightfield_workbench::PaneKey;
use egui_kittest::Harness;

/// Build a five-step table workflow over the housing point-map sample.
///
/// The five steps populate the spine so the navigator rail carries five steps
/// and their tables (and the ledger and inspector rails open expanded by
/// default, matching a real multi-step workflow), while the opened table's
/// generated dashboard holds the active point-map pane with an unbound colour
/// channel.
fn five_step_point_map_boot() -> Boot {
    let path = housing();
    let mut boot = Boot::data_file(path.to_str().expect("utf-8 path")).expect("the sample opens");
    let table = boot
        .protocol
        .table
        .clone()
        .expect("the sample holds a table");
    let stem = table
        .rsplit('.')
        .next()
        .expect("table id has a stem")
        .to_string();
    let manifest = format!(
        "name: {stem}\n\
         engine: duckdb\n\
         steps:\n  \
         - name: load\n    \
           sql: models/load.sql\n    \
           depends_on:\n      \
           - './{stem}.csv'\n    \
           produces:\n      \
           - {stem}\n  \
         - name: clean\n    \
           sql: models/clean.sql\n    \
           depends_on:\n      \
           - {stem}\n    \
           produces:\n      \
           - {stem}_clean\n  \
         - name: enrich\n    \
           sql: models/enrich.sql\n    \
           depends_on:\n      \
           - {stem}_clean\n    \
           produces:\n      \
           - {stem}_enriched\n  \
         - name: summarise\n    \
           sql: models/summarise.sql\n    \
           depends_on:\n      \
           - {stem}_enriched\n    \
           produces:\n      \
           - {stem}_summary\n  \
         - name: publish\n    \
           sql: models/publish.sql\n    \
           depends_on:\n      \
           - {stem}_summary\n    \
           produces:\n      \
           - {stem}_published\n"
    );
    let models = [
        (
            "models/load.sql",
            format!("CREATE OR REPLACE TABLE {stem} AS SELECT * FROM read_csv('./{stem}.csv');\n"),
        ),
        (
            "models/clean.sql",
            format!("CREATE OR REPLACE TABLE {stem}_clean AS SELECT * FROM {stem};\n"),
        ),
        (
            "models/enrich.sql",
            format!("CREATE OR REPLACE TABLE {stem}_enriched AS SELECT * FROM {stem}_clean;\n"),
        ),
        (
            "models/summarise.sql",
            format!("CREATE OR REPLACE TABLE {stem}_summary AS SELECT * FROM {stem}_enriched;\n"),
        ),
        (
            "models/publish.sql",
            format!("CREATE OR REPLACE TABLE {stem}_published AS SELECT * FROM {stem}_summary;\n"),
        ),
    ];
    let borrowed: Vec<(&str, &str)> = models
        .iter()
        .map(|(path, sql)| (*path, sql.as_str()))
        .collect();
    let mut inputs = load_protocol_str(&manifest, &borrowed)
        .unwrap_or_else(|e| panic!("five-step manifest loads: {e}"));
    inputs.hold_table(table);
    inputs.columns = std::mem::take(&mut boot.protocol.columns);
    inputs.tiles = std::mem::take(&mut boot.protocol.tiles);
    inputs.source = boot.protocol.source.take();
    boot.protocol = inputs;
    boot
}

fn open_harness(size: egui::Vec2, mode: Mode) -> Harness<'static, MeridianApp> {
    let app = MeridianApp::headless_with_layout(five_step_point_map_boot(), default_layout(), mode);
    let mut harness = Harness::builder()
        .with_size(size)
        .with_pixels_per_point(1.0)
        .build_ui_state(|ui, app: &mut MeridianApp| app.draw(ui), app);
    settle(&mut harness);
    assert!(
        harness.state_mut().focus_pane(PaneKey::new(CHART)),
        "the point-map pane takes focus"
    );
    settle(&mut harness);
    harness
}

fn settle(harness: &mut Harness<'_, MeridianApp>) {
    for _ in 0..4 {
        harness.step();
    }
}

fn click_at(harness: &mut Harness<'_, MeridianApp>, pos: egui::Pos2) {
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(pos));
    harness.step();
    harness.input_mut().events.push(button(pos, true));
    harness.step();
    harness.input_mut().events.push(button(pos, false));
    settle(harness);
}

fn colour_binding(harness: &Harness<'_, MeridianApp>) -> Binding {
    harness
        .state()
        .shelf_band()
        .expect("the shelf band drew")
        .channels()
        .colour
        .clone()
}

fn press_key(harness: &mut Harness<'_, MeridianApp>, key: egui::Key, text: &str) {
    harness.input_mut().events.push(egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    harness
        .input_mut()
        .events
        .push(egui::Event::Text(text.to_owned()));
    settle(harness);
}

/// The window above the status band, where the card must stay.
fn card_bounds(harness: &Harness<'_, MeridianApp>, size: egui::Vec2) -> egui::Rect {
    let status = harness
        .state()
        .region_rect(arrangement::STATUS_BAND)
        .expect("the status band drew");
    egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(size.x, status.top()))
}

/// The card and the clickable row for `column`, asserting that the card is at
/// least [`CARD_MIN_LIST_HEIGHT`] tall, hangs from `cell`, stays inside
/// `bounds` and holds the row whole.
fn visible_picker_and_row(
    harness: &Harness<'_, MeridianApp>,
    column: &str,
    cell: egui::Rect,
    bounds: egui::Rect,
) -> (egui::Rect, egui::Rect) {
    let card = harness
        .state()
        .shelf_card_drawn()
        .expect("the picker drew as a card");
    assert!(
        card.rect.height() >= CARD_MIN_LIST_HEIGHT,
        "the picker is only {:.1} tall (expected >= {CARD_MIN_LIST_HEIGHT})",
        card.rect.height()
    );
    assert!(
        bounds.expand(0.5).contains_rect(card.rect),
        "the picker {:?} leaves the window above the status band {bounds:?}",
        card.rect
    );
    assert!(
        (card.rect.top() - cell.bottom()).abs() <= 1.0
            && (card.rect.left() - cell.left()).abs() <= 1.0,
        "the picker {:?} does not hang from its cell {cell:?}",
        card.rect
    );
    let row = card
        .list
        .rows
        .iter()
        .find(|r| r.column == column)
        .unwrap_or_else(|| panic!("the picker is missing column {column:?}"));
    assert!(
        card.rect.contains_rect(row.rect),
        "column row {column:?} ({:?}) is clipped outside the picker {:?}",
        row.rect,
        card.rect
    );
    (card.rect, row.rect)
}

#[test]
fn clicking_colour_pill_on_five_step_protocol_opens_anchored_popover_and_applies_column() {
    let size = egui::vec2(1440.0, 900.0);
    for mode in [Mode::Light, Mode::Dark] {
        for by_key in [false, true] {
            let mut harness = open_harness(size, mode);
            assert_eq!(
                harness.state().protocol_model().sheet().len(),
                5,
                "fixture carries five steps"
            );
            assert!(
                !harness
                    .state()
                    .rail_is_collapsed(arrangement::NAVIGATOR_RAIL),
                "navigator rail starts open"
            );
            assert_eq!(
                colour_binding(&harness),
                Binding::Unset,
                "point map starts with no colour column"
            );

            let colour_cell = harness
                .state()
                .shelf_drawn()
                .expect("shelf band drew")
                .cells[ShelfChannel::Colour.index()];
            if by_key {
                press_key(&mut harness, egui::Key::E, "e");
                press_key(&mut harness, egui::Key::C, "c");
            } else {
                click_at(&mut harness, colour_cell.center());
            }

            assert_eq!(
                harness
                    .state()
                    .protocol_model()
                    .column_list()
                    .map(|l| l.channel()),
                Some(ShelfChannel::Colour),
                "the colour cell opened its column picker (by key: {by_key})"
            );
            assert_ne!(
                harness.state().focused_pane(),
                Some(PaneKey::new(OUTLINE)),
                "the navigator rail did not take the focus"
            );
            assert_eq!(
                harness.state().focused_pane(),
                Some(PaneKey::new(CHART)),
                "the chart's pane keeps the focus while its picker is open"
            );
            let bounds = card_bounds(&harness, size);
            let (_, row_rect) =
                visible_picker_and_row(&harness, "median_house_value", colour_cell, bounds);

            click_at(&mut harness, row_rect.center());

            assert!(
                harness.state().protocol_model().column_list().is_none(),
                "single-clicking a column closed the picker"
            );
            assert!(harness.state().shelf_card_drawn().is_none());
            assert_eq!(
                colour_binding(&harness),
                Binding::Column("median_house_value".to_owned()),
                "one click on median_house_value put it on the chart's colour channel"
            );
        }
    }
}

#[test]
fn clicking_colour_shelf_pill_with_navigator_shut_keeps_card_open_and_clickable() {
    let size = egui::vec2(1440.0, 900.0);
    let mut harness = open_harness(size, Mode::Light);
    let collapse = harness
        .state()
        .rail_collapse_rect(arrangement::NAVIGATOR_RAIL)
        .expect("navigator rail collapse button")
        .center();
    click_at(&mut harness, collapse);
    assert!(
        harness
            .state()
            .rail_is_collapsed(arrangement::NAVIGATOR_RAIL),
        "navigator rail collapsed"
    );

    let colour_cell = harness
        .state()
        .shelf_drawn()
        .expect("shelf band drew")
        .cells[ShelfChannel::Colour.index()];
    click_at(&mut harness, colour_cell.center());

    assert!(
        harness.state().shelf_card_drawn().is_some(),
        "clicking the colour shelf pill with the navigator shut opened and kept the card"
    );
    let bounds = card_bounds(&harness, size);
    let (_, row_rect) = visible_picker_and_row(&harness, "population", colour_cell, bounds);

    click_at(&mut harness, row_rect.center());

    assert!(harness.state().shelf_card_drawn().is_none());
    assert_eq!(
        colour_binding(&harness),
        Binding::Column("population".to_owned()),
        "single-clicking population in the card applied it to the chart's colour channel"
    );
}

#[test]
fn a_short_window_keeps_the_picker_inside_it_with_a_row_to_click() {
    // At 1440x520 with the five-step console open there is little room under
    // the shelf band, and the navigator rail's body is shorter still. The card
    // stays inside the window above the status band and keeps a clickable row.
    let size = egui::vec2(1440.0, 520.0);
    let mut harness = open_harness(size, Mode::Light);
    let colour_cell = harness
        .state()
        .shelf_drawn()
        .expect("shelf band drew")
        .cells[ShelfChannel::Colour.index()];
    click_at(&mut harness, colour_cell.center());

    let bounds = card_bounds(&harness, size);
    let (_, row_rect) = visible_picker_and_row(&harness, "median_house_value", colour_cell, bounds);

    click_at(&mut harness, row_rect.center());

    assert_eq!(
        colour_binding(&harness),
        Binding::Column("median_house_value".to_owned()),
        "single-clicking a column in the card applied it to the chart's colour channel"
    );
}

#[test]
fn a_cell_with_room_under_it_hangs_its_card_below() {
    let bounds = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1440.0, 870.0));
    let cell = egui::Rect::from_min_size(egui::pos2(400.0, 120.0), egui::vec2(160.0, 28.0));
    let placed = card_placement(cell, bounds);
    assert_eq!(placed.pivot, egui::Align2::LEFT_TOP);
    assert_eq!(placed.at, cell.left_bottom());
    assert!(placed.room >= CARD_MIN_LIST_HEIGHT);
    assert!(cell.bottom() + placed.room < bounds.bottom());
}

#[test]
fn a_cell_low_in_the_window_stands_its_card_on_its_top_edge() {
    let bounds = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1440.0, 870.0));
    let cell = egui::Rect::from_min_size(egui::pos2(400.0, 780.0), egui::vec2(160.0, 28.0));
    let placed = card_placement(cell, bounds);
    assert_eq!(
        placed.pivot,
        egui::Align2::LEFT_BOTTOM,
        "62 points under the cell is less than the list's floor, so the card stands on it"
    );
    assert_eq!(placed.at, cell.left_top());
    assert!(placed.room >= CARD_MIN_LIST_HEIGHT);
    assert!(cell.top() - placed.room > bounds.top());
}

#[test]
fn a_cell_with_room_on_neither_side_is_covered_and_one_at_the_edge_is_kept_inside() {
    // 300 points of window, the cell in its middle: under 180 on either side.
    let bounds = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(600.0, 300.0));
    let cell = egui::Rect::from_min_size(egui::pos2(560.0, 136.0), egui::vec2(160.0, 28.0));
    let placed = card_placement(cell, bounds);
    assert_eq!(placed.pivot, egui::Align2::LEFT_BOTTOM);
    assert!(
        (placed.room - CARD_MIN_LIST_HEIGHT).abs() < 0.01,
        "the list gets its floor where the window holds it: {}",
        placed.room
    );
    assert!(placed.at.y <= bounds.bottom());
    assert!(placed.at.y - placed.room >= bounds.top());
    assert!(
        placed.at.x + CARD_WIDTH <= bounds.right() + 0.01,
        "a cell at the window's right edge keeps its card inside: {}",
        placed.at.x
    );

    // A window shorter than the floor gives what it has and no more.
    let squat = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(600.0, 120.0));
    let low = egui::Rect::from_min_size(egui::pos2(40.0, 60.0), egui::vec2(160.0, 28.0));
    let placed = card_placement(low, squat);
    assert!(placed.room <= squat.height());
    assert!(placed.room > 0.0);
}
