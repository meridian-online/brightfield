//! **The open places above the spine**: each place the canvas shows is listed
//! once, a click brings it back, ⌘W closes the current one but never the last (whose tab offers no close control),
//! and ⇧⌘] and ⇧⌘[ walk the list.

use crate::support::scenes;

use brightfield_keys::places::{CLOSE_PLACE, NEXT_PLACE, PREV_PLACE};
use brightfield_shell::protocol::NodeView;
use brightfield_shell::spine::Place;
use brightfield_shell::window::CanvasHolds;

/// The data file's table and the chart that reads it. A raw data file opens on
/// its Grid with its generated dashboard live behind it.
fn table_and_chart(win: &scenes::Window) -> (String, String) {
    match win.app.canvas_holds() {
        CanvasHolds::View {
            node,
            view: NodeView::Grid,
        } => {
            let chart = win
                .app
                .chart_reading(node)
                .unwrap_or_else(|| panic!("no chart reads {node}"));
            (node.clone(), chart)
        }
        CanvasHolds::Dashboard { node, table } => (table.clone(), node.clone()),
        other => panic!("a data file opens on its grid or dashboard, not {other:?}"),
    }
}

fn places(win: &scenes::Window) -> Vec<Place> {
    win.app.open_places().places().to_vec()
}

/// The data file with three places open: its grid, its chart and the graph,
/// the graph current.
fn three_places() -> (scenes::Window, String, String) {
    let mut win = scenes::data_file();
    let (table, chart) = table_and_chart(&win);
    win.press("cmd-alt-c");
    assert!(
        win.graph_to_canvas(),
        "the graph chip put no graph on the canvas"
    );
    win.settle();
    assert_eq!(
        places(&win),
        [
            Place::Grid(table.clone()),
            Place::Chart {
                node: chart.clone(),
                table: table.clone()
            },
            Place::Graph,
        ]
    );
    (win, table, chart)
}

#[test]
fn focusing_a_node_adds_its_place_once() {
    let mut win = scenes::data_file();
    win.expand_spine();
    let (table, chart) = table_and_chart(&win);
    let on_grid = Place::Grid(table.clone());
    assert_eq!(places(&win), std::slice::from_ref(&on_grid));
    win.press("cmd-alt-c");
    win.press("cmd-alt-g");
    win.press("cmd-alt-c");
    assert_eq!(places(&win), [on_grid, Place::Chart { node: chart, table }]);
    assert_eq!(win.app.open_places().current(), Some(1));
    let drawn = win.app.places_drawn();
    assert_eq!(drawn.len(), 2, "both places are drawn: {drawn:?}");
    assert!(drawn[0].label.ends_with(" · Grid"), "{drawn:?}");
    assert!(drawn[1].label.ends_with(" · Chart"), "{drawn:?}");
    assert!(drawn[1].current && !drawn[0].current, "{drawn:?}");
    assert!(
        drawn[0].rect.bottom() <= drawn[1].rect.top(),
        "the places stack: {drawn:?}"
    );
    let first_row = win
        .app
        .spine_rows()
        .first()
        .map(|row| row.rect)
        .expect("the spine is drawn");
    assert!(
        drawn[1].rect.bottom() <= first_row.top(),
        "the places stand above the spine: {drawn:?}, {first_row:?}"
    );
}

#[test]
fn clicking_a_place_brings_its_node_and_view_back() {
    let (mut win, table, chart) = three_places();
    let grid = win.app.places_drawn()[0].rect.left_center() + egui::vec2(24.0, 0.0);
    win.click(grid);
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::View {
            node: table.clone(),
            view: NodeView::Grid,
        }
    );
    assert_eq!(win.app.open_places().current(), Some(0));
    let chart_at = win.app.places_drawn()[1].rect.left_center() + egui::vec2(24.0, 0.0);
    win.click(chart_at);
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: chart,
            table: table.clone()
        }
    );
    assert_eq!(win.app.open_places().current(), Some(1));
    let graph_at = win.app.places_drawn()[2].rect.left_center() + egui::vec2(24.0, 0.0);
    win.click(graph_at);
    assert!(
        win.app.graph_on_canvas(),
        "the graph's place brings it back"
    );
    // The graph chip still leads back to where the graph was reached from.
    assert!(win.graph_to_canvas());
    let chip = win
        .app
        .spine_rows()
        .iter()
        .find_map(|r| r.chip)
        .expect("the spine's head draws the chip");
    win.click(chip.rect.center());
    assert!(matches!(
        win.app.canvas_holds(),
        CanvasHolds::Dashboard { .. }
    ));
    assert_eq!(places(&win).len(), 3, "no place was added twice");
}

#[test]
fn closing_the_current_place_moves_to_the_one_above() {
    let (mut win, table, chart) = three_places();
    win.press("cmd-w");
    assert_eq!(win.answered, [CLOSE_PLACE]);
    assert_eq!(
        places(&win),
        [
            Place::Grid(table.clone()),
            Place::Chart {
                node: chart.clone(),
                table: table.clone()
            },
        ]
    );
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: chart,
            table: table.clone(),
        }
    );
    // The close control on the current place does the same.
    let row = win.app.places_drawn()[1].rect;
    let close = egui::pos2(
        row.right() - meridian_design::spacing::SPACE_2 - meridian_design::control::HEIGHT_XS / 2.0,
        row.center().y,
    );
    win.click(close);
    assert_eq!(places(&win), [Place::Grid(table.clone())]);
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::View {
            node: table,
            view: NodeView::Grid,
        }
    );
}

#[test]
fn the_last_place_cannot_be_closed_out_of_the_window() {
    let mut win = scenes::data_file();
    let before = places(&win);
    assert_eq!(before.len(), 1);
    win.press("cmd-w");
    assert_eq!(win.answered, [CLOSE_PLACE]);
    assert_eq!(places(&win), before);
    assert!(
        !win.app.front_door_is_live(),
        "the window stays on the Protocol"
    );
    assert_eq!(win.app.canvas_holds().view(), Some(NodeView::Grid));
}

#[test]
fn next_and_previous_place_walk_the_list() {
    let (mut win, table, _) = three_places();
    win.press("cmd-shift-]");
    assert_eq!(win.answered, [NEXT_PLACE]);
    assert_eq!(
        win.app.open_places().current(),
        Some(0),
        "the top after the bottom"
    );
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::View {
            node: table,
            view: NodeView::Grid,
        }
    );
    win.press("cmd-shift-]");
    assert!(matches!(
        win.app.canvas_holds(),
        CanvasHolds::Dashboard { .. }
    ));
    win.press("cmd-shift-[");
    assert_eq!(win.answered, [PREV_PLACE]);
    assert_eq!(win.app.open_places().current(), Some(0));
    // The Window menu's items walk it the same way.
    win.choose(PREV_PLACE);
    assert_eq!(win.applied, [PREV_PLACE]);
    assert!(win.app.graph_on_canvas(), "the bottom before the top");
    win.choose(NEXT_PLACE);
    assert_eq!(win.app.open_places().current(), Some(0));
}

#[test]
fn the_front_door_closes_every_place_and_offers_no_place_verb() {
    let (mut win, _, _) = three_places();
    win.choose("open-home");
    assert!(win.app.front_door_is_live());
    assert!(places(&win).is_empty());
    assert!(win.app.places_drawn().is_empty());
    // The key is refused with its sentence, and taken, so the door stays.
    win.press("cmd-w");
    assert!(win.answered.is_empty());
    assert!(win.app.menu_said().is_some(), "⌘W on the door says why");
    assert!(win.app.front_door_is_live(), "⌘W on the door leaves it");
}

/// **Opening another file closes the places of the one before.** The places
/// are one Protocol's: a file opened over the data file, with no visit to the
/// front door between, lists its own grid alone, not the graph and chart the
/// file before it had open.
#[test]
fn opening_another_file_closes_the_places_of_the_one_before() {
    let (mut win, table, _) = three_places();
    let other = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/california_housing_sample.csv");
    win.open_path(&other);
    win.settle();
    let (other_table, _) = table_and_chart(&win);
    assert_ne!(
        other_table, table,
        "the second file opened the first's table"
    );
    assert_eq!(places(&win), [Place::Grid(other_table)]);
}

/// **The model lists places of its own.** With the model pane on the canvas
/// its one place is drawn and the place verbs are offered; ⌘W is taken, and
/// leaves the pane, the last place, where it was.
#[test]
fn the_model_holds_the_canvas_as_a_place_of_its_own() {
    use brightfield_shell::spine::ModelPlace;
    let mut win = scenes::own_files();
    assert!(win.app.model_pane().is_some() && !win.app.is_model_behind_grid());
    let labels: Vec<String> = win
        .app
        .places_drawn()
        .iter()
        .map(|p| p.label.clone())
        .collect();
    assert_eq!(labels, ["Protocol \u{b7} Model"]);
    for verb in [NEXT_PLACE, PREV_PLACE, CLOSE_PLACE] {
        assert_eq!(
            win.app.availability_of(verb),
            Some(brightfield_keys::Availability::Available),
            "{verb} is not offered over the model"
        );
    }
    win.answered.clear();
    win.press("cmd-w");
    assert_eq!(win.answered, [CLOSE_PLACE]);
    assert!(win.app.model_pane().is_some() && !win.app.is_model_behind_grid());
    assert_eq!(
        win.app.open_model_places().map(|p| p.places().to_vec()),
        Some(vec![ModelPlace::Model])
    );
}

/// **A table's rows opened from the model are a place**, below the model's,
/// and the place verbs walk between the two: ⇧⌘[ goes back to the pane, ⇧⌘]
/// opens the rows again, and ⌘W on the rows closes their place and shows the
/// pane.
#[test]
fn the_model_and_the_rows_it_opened_are_walked_as_places() {
    use brightfield_render::model_scene::Selection;
    use brightfield_shell::spine::ModelPlace;
    let mut win = scenes::own_files();
    let dataset = win
        .app
        .model_pane_mut()
        .and_then(|pane| pane.layout().cards.first().map(|card| card.dataset.clone()))
        .expect("the model lists a table");
    let ctx = win.ctx.clone();
    assert!(win
        .app
        .open_model_in_grid(&ctx, &Selection::Dataset(dataset.clone())));
    win.settle();
    // The grid's own activities do not add a place: the rows are one place.
    win.press("cmd-alt-g");
    assert!(win.app.is_model_behind_grid(), "the model is not waiting");
    let rows = ModelPlace::Table(dataset.clone());
    let model_places =
        |win: &scenes::Window| win.app.open_model_places().map(|p| p.places().to_vec());
    assert_eq!(
        model_places(&win),
        Some(vec![ModelPlace::Model, rows.clone()])
    );
    assert_eq!(win.app.places_drawn().len(), 2);
    assert!(win.app.places_drawn()[1].current);
    win.press("cmd-shift-[");
    assert_eq!(win.answered, [PREV_PLACE]);
    assert!(!win.app.is_model_behind_grid(), "⇧⌘[ left the rows up");
    win.press("cmd-shift-]");
    assert!(win.app.is_model_behind_grid(), "⇧⌘] opened no rows");
    assert_eq!(win.app.model_grid_table(), Some(dataset.as_str()));
    win.press("cmd-w");
    assert_eq!(win.answered, [CLOSE_PLACE]);
    assert!(!win.app.is_model_behind_grid(), "⌘W left the rows up");
    assert_eq!(model_places(&win), Some(vec![ModelPlace::Model]));
    // The Protocol's own list was never opened over the model.
    assert!(win.app.open_places().places().is_empty());
}

/// The open places drawn on their own, as the navigator's pane draws them.
fn drawn_places(
    places: Vec<brightfield_shell::protocol::PlaceTab>,
) -> egui_kittest::Harness<'static> {
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(280.0, 240.0))
        .build_ui(move |ui| {
            let _ = brightfield_shell::protocol::places_ui(ui, &places);
        });
    harness.run();
    harness
}

fn place(node: &str, current: bool) -> brightfield_shell::protocol::PlaceTab {
    brightfield_shell::protocol::PlaceTab {
        node: node.to_owned(),
        activity: "Grid",
        current,
        dirty: false,
    }
}

#[test]
fn a_lone_place_offers_no_close_control() {
    use egui::accesskit::Role;
    use egui_kittest::kittest::Queryable;
    // The last place is never closed, so its tab exposes no Close button.
    let lone = drawn_places(vec![place("trips", true)]);
    let _ = lone.get_by_role_and_label(Role::Tab, "trips · Grid");
    assert!(
        lone.query_by_role_and_label(Role::Button, "Close")
            .is_none(),
        "a lone place exposes a Close button"
    );
    // With a second place open, the current one can be closed again.
    let two = drawn_places(vec![place("trips", true), place("zones", false)]);
    let _ = two.get_by_role_and_label(Role::Button, "Close");
}

#[test]
fn place_chords_work_while_a_widget_holds_keyboard_focus_but_not_under_an_overlay() {
    let (mut win, _, _) = three_places();
    let focus_id = egui::Id::new("focused-place-control");
    win.ctx.memory_mut(|m| m.request_focus(focus_id));
    assert!(
        win.ctx.egui_wants_keyboard_input(),
        "precondition: an egui widget holds keyboard focus"
    );

    win.press("cmd-shift-]");
    assert_eq!(win.answered, [NEXT_PLACE]);
    assert_eq!(win.app.open_places().current(), Some(0));

    win.ctx.memory_mut(|m| m.request_focus(focus_id));
    win.press("cmd-shift-[");
    assert_eq!(win.answered, [PREV_PLACE]);
    assert_eq!(win.app.open_places().current(), Some(2));

    win.ctx.memory_mut(|m| m.request_focus(focus_id));
    win.press("cmd-w");
    assert_eq!(win.answered, [CLOSE_PLACE]);
    assert_eq!(places(&win).len(), 2);

    // An open modal/palette overlay still blocks place chords.
    win.press("cmd-shift-p");
    win.press("cmd-w");
    assert!(
        win.answered.is_empty(),
        "cmd-w must not fire while an overlay owns the keyboard: {:?}",
        win.answered
    );
    assert_eq!(places(&win).len(), 2);
}

#[test]
fn place_menu_verbs_teach_only_when_more_than_one_place_is_open() {
    let mut win = scenes::data_file();
    assert_eq!(places(&win).len(), 1);
    for verb in [NEXT_PLACE, PREV_PLACE, CLOSE_PLACE] {
        win.choose(verb);
        assert_eq!(win.applied, [verb]);
        assert_eq!(
            win.app.teaching(),
            None,
            "{verb} on a lone place must not show a teaching message"
        );
    }

    let (mut win, _, _) = three_places();
    win.choose(NEXT_PLACE);
    assert_eq!(win.applied, [NEXT_PLACE]);
    assert_eq!(
        win.app.teaching().map(|(label, _)| label),
        Some("Next place".to_owned())
    );
}
