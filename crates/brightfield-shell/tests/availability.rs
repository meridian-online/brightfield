//! What the window holds, as a command's declared needs read it: the
//! situation each arrangement of the window reports, and the availability a
//! command reads from it.

use crate::support::scenes;

use brightfield_keys::{Availability, Condition, Selected, Situation};

fn holds(situation: &Situation, selected: &[Selected], conditions: &[Condition]) {
    for what in selected {
        assert!(
            situation.selected.contains(what),
            "{what:?} is not held: {situation:?}"
        );
    }
    for condition in conditions {
        assert!(
            situation.conditions.contains(condition),
            "{condition:?} does not hold: {situation:?}"
        );
    }
}

#[test]
fn the_front_door_holds_no_protocol() {
    let win = scenes::door();
    let situation = win.app.situation();
    assert_eq!(situation.selected, Vec::new(), "{situation:?}");
    assert_eq!(situation.sources, 0);
    assert_eq!(situation.column, None);
    for condition in [
        Condition::ProtocolToRun,
        Condition::Trusted,
        Condition::UnsavedWork,
        Condition::SelectionHeld,
    ] {
        assert!(
            !situation.conditions.contains(&condition),
            "{condition:?} holds on the front door: {situation:?}"
        );
    }
    assert_eq!(
        win.app.availability_of("open-home"),
        Some(Availability::Missing(
            "You are already on the Home screen.".to_owned()
        ))
    );
    assert_eq!(
        win.app.availability_of("open"),
        Some(Availability::Available)
    );
    assert_eq!(win.app.availability_of("no-such-command"), None);
}

#[test]
fn a_data_file_protocol_holds_a_chart_its_rows_and_its_source() {
    let mut win = scenes::data_file();
    let opening = win.app.situation();
    holds(&opening, &[Selected::Protocol, Selected::Rows], &[]);
    assert!(!opening.selected.contains(&Selected::Chart));
    assert!(!opening.selected.contains(&Selected::Graph));
    assert!(!opening.selected.contains(&Selected::Model));
    assert_eq!(opening.sources, 1);

    win.press("cmd-alt-c");
    let situation = win.app.situation();
    holds(
        &situation,
        &[Selected::Protocol, Selected::Chart, Selected::Rows],
        &[
            Condition::ProtocolToRun,
            Condition::Trusted,
            Condition::TakesSources,
            Condition::FileToReload,
            Condition::ShelfDrawn,
            Condition::NotRunning,
            Condition::SecretsSupplied,
        ],
    );
    assert!(!situation.selected.contains(&Selected::Graph));
    assert!(!situation.selected.contains(&Selected::Model));
    assert_eq!(situation.sources, 1);
    for verb in ["run-protocol", "zoom-in", "reload-data", "open-home"] {
        assert_eq!(
            win.app.availability_of(verb),
            Some(Availability::Available),
            "{verb}"
        );
    }
    assert_eq!(
        win.app.availability_of("organise-joins"),
        Some(Availability::Missing(
            "Organise joins needs two or more sources. Add another source first.".to_owned()
        ))
    );
}

#[test]
fn the_crosswalk_puts_its_graph_on_the_canvas() {
    let mut win = scenes::crosswalk();
    let situation = win.app.situation();
    holds(&situation, &[Selected::Protocol, Selected::Graph], &[]);
    assert!(
        !situation.selected.contains(&Selected::Chart),
        "{situation:?}"
    );
    assert_eq!(
        win.app.availability_of("zoom-in"),
        Some(Availability::Missing(
            "Zoom in needs a chart. Open a chart first.".to_owned()
        ))
    );
    assert_eq!(
        win.app.availability_of("focus-jump"),
        Some(Availability::Available)
    );
    // `/` in Protocol Graph context focuses the live search TextEdit in the
    // canvas header rather than opening an overlay; typing updates filter.query
    // without walking the DAG, and Escape clears and blurs it cleanly.
    assert!(!win.app.protocol_model().filter_search_focused);
    let before_cursor = win.app.protocol_model().selected().cloned();
    win.press("/");
    assert!(
        win.app.protocol_model().filter_search_focused,
        "/ must focus filter_search_focused on the Protocol graph"
    );
    assert_eq!(
        win.app.open_overlay(),
        None,
        "/ must not open an overlay in Protocol Graph context"
    );
    win.frame(
        egui::Modifiers::NONE,
        vec![
            scenes::press(egui::Key::J),
            egui::Event::Text("j".to_owned()),
        ],
    );
    assert!(
        win.repaint_asked,
        "editing the graph filter search query must request a repaint"
    );
    win.settle();
    assert_eq!(
        win.app.protocol_model().filter.query,
        "j",
        "typing while search is focused must update filter.query"
    );
    assert_eq!(
        win.app.protocol_model().selected().cloned(),
        before_cursor,
        "bare j typed into search must not move DAG selection"
    );
    win.press("escape");
    assert!(
        !win.app.protocol_model().filter_search_focused,
        "Escape must blur filter_search_focused first"
    );
    assert!(
        win.app.protocol_model().filter.query.is_empty(),
        "Escape while search is focused must clear filter.query"
    );
    // When the canvas header is too narrow to mount the search input
    // (`avail < 60.0`), `/` clears `filter_search_focused` cleanly so bare
    // navigation keys (`j`) are not swallowed by a hidden field.
    let saved_screen = win.screen;
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(260.0, 600.0));
    win.settle();
    let before_narrow = win.app.protocol_model().selected().cloned();
    win.press("/");
    assert!(
        !win.app.protocol_model().filter_search_focused,
        "narrow canvas header without room for search must clear filter_search_focused"
    );
    win.key(egui::Key::J);
    assert_ne!(
        win.app.protocol_model().selected().cloned(),
        before_narrow,
        "bare j must still move graph selection when narrow header suppresses search"
    );
    win.screen = saved_screen;
    win.settle();
    // A shipped start keeps the name it came with.
    assert_eq!(
        win.app.availability_of("rename-protocol"),
        Some(Availability::Missing(
            "Only a Protocol made in Brightfield can be renamed. This one keeps the name it came with."
                .to_owned()
        ))
    );
    assert_eq!(
        scenes::data_file().app.availability_of("rename-protocol"),
        Some(Availability::Available)
    );
    // A shipped start has no folder to stop trusting.
    assert_eq!(
        win.app.availability_of("untrust-protocol"),
        Some(Availability::Missing(
            "Stop trusting needs a Protocol kept in a folder. Open a Protocol folder first."
                .to_owned()
        ))
    );
    assert_eq!(
        scenes::data_file().app.availability_of("untrust-protocol"),
        Some(Availability::Available)
    );
}

#[test]
fn an_own_files_protocol_of_two_tables_has_two_sources_and_the_model() {
    let win = scenes::own_files();
    let situation = win.app.situation();
    holds(
        &situation,
        &[Selected::Protocol, Selected::Model],
        &[Condition::ProtocolToRun, Condition::TakesSources],
    );
    assert_eq!(situation.sources, 2, "{situation:?}");
    assert!(
        !situation.selected.contains(&Selected::Chart),
        "the model pane holds the canvas: {situation:?}"
    );
    assert_eq!(
        win.app.availability_of("cycle-model-view"),
        Some(Availability::Available)
    );
    // Run acts on the model pane's Protocol, which has no data file's source.
    assert_eq!(
        win.app.availability_of("run-protocol"),
        Some(Availability::Available)
    );
}

/// A selection held on the chart is a condition Clear selection waits on. The
/// kept column Undo waits on is read where the shelf's own tests keep one
/// (`shelf_column_route.rs`'s `a_kept_column_is_a_condition`).
#[test]
fn a_held_selection_is_a_condition() {
    use brightfield_engine::coordinator::Interaction;
    use brightfield_engine::SqlPredicate;
    use brightfield_spec::analysis::ComponentPath;

    let mut win = scenes::live_chart("crossfilter.yaml");
    let before = win.app.situation();
    holds(&before, &[Selected::Protocol, Selected::Chart], &[]);
    assert!(!before.conditions.contains(&Condition::SelectionHeld));
    assert_eq!(
        win.app.availability_of("clear-selection"),
        Some(Availability::Missing(
            "Clear selection needs a selection. Drag across the chart to select part of it first."
                .to_owned()
        ))
    );
    // A chart spec has no Protocol for Save or Run to act on.
    assert!(!before.conditions.contains(&Condition::ProtocolToRun));

    assert!(
        win.app
            .chart_doc_mut()
            .apply_interaction(Interaction::Select {
                name: "brush".to_string(),
                contributor: ComponentPath("root/hconcat[0]".to_string()),
                predicate: SqlPredicate::Expr("temp > 5".to_string()),
            }),
        "the fixture accepted a selection"
    );
    assert!(
        win.app
            .situation()
            .conditions
            .contains(&Condition::SelectionHeld),
        "{:?}",
        win.app.situation()
    );
    assert_eq!(
        win.app.availability_of("clear-selection"),
        Some(Availability::Available)
    );
}
