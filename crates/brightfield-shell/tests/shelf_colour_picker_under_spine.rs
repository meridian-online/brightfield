//! **The colour-encoding picker stays visible and clickable beneath a five-step
//! spine at 1440x900**, whether opened from the shelf band's colour cell or
//! from the right Inspector's Encoding section.
//!
//! When a five-step table workflow opens at 1440x900, the console and
//! inspector rails open alongside the navigator rail. Without a dedicated
//! scroll budget for the active shelf picker in the left rail, the five-step
//! spine pushed the picker below the rail's bottom edge to zero visible rows,
//! and clicking `colour · add a column` in the Inspector left no visible
//! picker (and with the rail shut, the opening click outside the floating card
//! dismissed the card on the next frame).

use crate::support::harness::{button, housing};

use brightfield_shell::app::CHART;
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::{load_protocol_str, SpineRole, SHELF_LIST_FALLBACK_FLOOR};
use brightfield_shell::shelf::Binding;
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

/// Find the visible picker rect (either the Outline rail's clipped picker
/// viewport or the floating shelf card) and the clickable row rect for
/// `column`, asserting that the picker is at least 160 px tall and the row is
/// fully visible inside it.
fn visible_picker_and_row(
    harness: &Harness<'_, MeridianApp>,
    column: &str,
) -> (egui::Rect, egui::Rect) {
    let app = harness.state();
    if let Some(card) = app.shelf_card_drawn() {
        assert!(
            card.rect.height() >= SHELF_LIST_FALLBACK_FLOOR,
            "floating colour picker is only {:.1} px tall (expected >= {SHELF_LIST_FALLBACK_FLOOR})",
            card.rect.height()
        );
        let row = card
            .list
            .rows
            .iter()
            .find(|r| r.column == column)
            .unwrap_or_else(|| panic!("floating picker missing column {column:?}"));
        assert!(
            card.rect.contains_rect(row.rect),
            "column row {column:?} ({:?}) is clipped outside floating picker {:?}",
            row.rect,
            card.rect
        );
        return (card.rect, row.rect);
    }
    let viewport = app
        .shelf_list_viewport()
        .expect("neither the Outline picker viewport nor the floating shelf card is visible");
    assert!(
        viewport.height() >= SHELF_LIST_FALLBACK_FLOOR,
        "Outline colour picker viewport is only {:.1} px tall (expected >= {SHELF_LIST_FALLBACK_FLOOR})",
        viewport.height()
    );
    let row = app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Column && r.label == column)
        .unwrap_or_else(|| panic!("Outline picker missing column {column:?}"));
    assert!(
        viewport.contains_rect(row.rect),
        "column row {column:?} ({:?}) is clipped outside Outline picker viewport {:?}",
        row.rect,
        viewport
    );
    (viewport, row.rect)
}

#[test]
fn clicking_colour_shelf_pill_under_five_step_spine_at_1440x900_opens_visible_clickable_picker() {
    for mode in [Mode::Light, Mode::Dark] {
        let mut harness = open_harness(egui::vec2(1440.0, 900.0), mode);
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
        assert!(
            !harness
                .state()
                .rail_is_collapsed(arrangement::INSPECTOR_RAIL),
            "inspector rail starts open on a five-step workflow"
        );
        assert!(
            !harness.state().rail_is_collapsed(arrangement::LEDGER_RAIL),
            "console rail starts open on a five-step workflow"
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
        click_at(&mut harness, colour_cell.center());

        assert_eq!(
            harness
                .state()
                .protocol_model()
                .column_list()
                .map(|l| l.channel()),
            Some(ShelfChannel::Colour),
            "clicking the colour shelf pill opened the colour column picker"
        );
        assert!(
            harness.state().shelf_list_viewport().is_some(),
            "at 1440x900 with the navigator rail open the picker draws in the Outline rail"
        );
        assert!(
            harness.state().shelf_card_drawn().is_none(),
            "at 1440x900 with the navigator rail open no floating card is hung"
        );
        let (viewport, row_rect) = visible_picker_and_row(&harness, "median_house_value");
        assert!(
            viewport.height() >= 160.0,
            "colour picker viewport height {:.1} < 160.0 in {mode:?}",
            viewport.height()
        );

        click_at(&mut harness, row_rect.center());

        assert!(
            harness.state().protocol_model().column_list().is_none(),
            "single-clicking a column closed the picker"
        );
        assert_eq!(
            colour_binding(&harness),
            Binding::Column("median_house_value".to_owned()),
            "single-clicking median_house_value applied it to the chart's colour channel"
        );
    }
}

#[test]
fn clicking_inspector_colour_row_under_five_step_spine_at_1440x900_opens_visible_clickable_picker()
{
    let mut harness = open_harness(egui::vec2(1440.0, 900.0), Mode::Light);
    assert_eq!(colour_binding(&harness), Binding::Unset);

    let colour_row = harness
        .state()
        .inspector_encoding()
        .into_iter()
        .find(|row| row.channel == ShelfChannel::Colour)
        .expect("Inspector Encoding lists the colour row");
    assert_eq!(colour_row.label, "colour \u{b7} add a column");

    click_at(&mut harness, colour_row.rect.center());

    assert_eq!(
        harness
            .state()
            .protocol_model()
            .column_list()
            .map(|l| l.channel()),
        Some(ShelfChannel::Colour),
        "clicking Inspector colour row opened the colour picker"
    );
    assert!(
        harness.state().shelf_list_viewport().is_some(),
        "at 1440x900 with the navigator rail open the Inspector row opens the picker in the Outline rail"
    );
    assert!(
        harness.state().shelf_card_drawn().is_none(),
        "at 1440x900 with the navigator rail open no floating card is hung"
    );
    let (viewport, row_rect) = visible_picker_and_row(&harness, "median_income");
    assert!(
        viewport.height() >= 160.0,
        "colour picker viewport height {:.1} < 160.0",
        viewport.height()
    );

    click_at(&mut harness, row_rect.center());

    assert!(
        harness.state().protocol_model().column_list().is_none(),
        "single-clicking a column closed the picker"
    );
    assert_eq!(
        colour_binding(&harness),
        Binding::Column("median_income".to_owned()),
        "single-clicking median_income applied it to the chart's colour channel"
    );
}

#[test]
fn clicking_inspector_colour_row_with_navigator_shut_keeps_floating_card_open_and_clickable() {
    let mut harness = open_harness(egui::vec2(1440.0, 900.0), Mode::Light);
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

    let colour_row = harness
        .state()
        .inspector_encoding()
        .into_iter()
        .find(|row| row.channel == ShelfChannel::Colour)
        .expect("Inspector Encoding lists the colour row");
    click_at(&mut harness, colour_row.rect.center());

    assert!(
        harness.state().shelf_card_drawn().is_some(),
        "clicking the Inspector colour row with the navigator shut opened and kept the floating card"
    );
    let (card_rect, row_rect) = visible_picker_and_row(&harness, "population");
    assert!(card_rect.height() >= 160.0);

    click_at(&mut harness, row_rect.center());

    assert!(harness.state().shelf_card_drawn().is_none());
    assert_eq!(
        colour_binding(&harness),
        Binding::Column("population".to_owned()),
        "single-clicking population in the floating card applied it to the chart's colour channel"
    );
}

#[test]
fn short_navigator_rail_falls_back_to_floating_card_instead_of_clipping_picker() {
    // At 1440x520 with the five-step console open, the left rail body is below
    // the Outline picker's visibility floor, so clicking the colour shelf pill
    // falls back to the floating shelf card anchored beneath the cell.
    let mut harness = open_harness(egui::vec2(1440.0, 520.0), Mode::Light);
    assert!(
        !harness
            .state()
            .rail_is_collapsed(arrangement::NAVIGATOR_RAIL),
        "navigator rail is open"
    );
    let spine_body = harness
        .state()
        .spine_body()
        .expect("navigator rail drew its spine body");
    assert!(
        spine_body.height() < 248.0,
        "precondition: rail body ({:.1} px) is shorter than the inline split threshold",
        spine_body.height()
    );

    let colour_cell = harness
        .state()
        .shelf_drawn()
        .expect("shelf band drew")
        .cells[ShelfChannel::Colour.index()];
    click_at(&mut harness, colour_cell.center());

    assert!(
        harness.state().shelf_list_viewport().is_none(),
        "cramped navigator rail does not render a clipped inline picker"
    );
    let (card_rect, row_rect) = visible_picker_and_row(&harness, "median_house_value");
    assert!(
        card_rect.height() >= 160.0,
        "fallback floating card is {:.1} px tall (< 160.0)",
        card_rect.height()
    );

    click_at(&mut harness, row_rect.center());

    assert_eq!(
        colour_binding(&harness),
        Binding::Column("median_house_value".to_owned()),
        "single-clicking a column in the fallback card applied it to the chart's colour channel"
    );
}
