//! **New chart is a visible button**: the canvas pane header carries a
//! `+ New chart` button beside its switcher, and a short list's menu offers
//! **New chart**, wherever `new-chart` can act.
//! Each takes the verb ⌥⌘N takes and opens the suggestion four-square over
//! the table in focus; each goes once the four-square is on the canvas, and
//! neither is drawn where New chart is greyed.

use crate::support::scenes;

use brightfield_keys::activity::NEW_CHART;
use brightfield_protocol::chart_history::HistoryKind;
use brightfield_protocol::HistoryStore;
use brightfield_shell::app::ExploratoryMove;
use brightfield_shell::shelf::{RowEdit, SettingValue, TITLE_ROW};
use brightfield_shell::window::{CanvasHolds, NEW_CHART_LABEL};
use brightfield_workbench::channel::ShelfChannel;

/// The `two_tables` Protocol with a saved chart over its opened table, so
/// that a click on the chart's spine row puts a chart on the canvas.
const PLOT_OVER_PRICES: &str =
    "plot:\n  - mark: dot\n    data: { from: prices }\n    x: price\n    y: beds\n";

#[test]
fn the_grid_header_carries_new_chart_and_it_opens_the_four_square() {
    let mut win = scenes::data_file();
    let table = win.app.protocol_model().table().cloned().expect("a table");
    win.press("cmd-alt-g");
    win.settle();
    let button = win
        .app
        .new_chart_button_drawn()
        .cloned()
        .expect("the grid's header drew no New chart button");
    assert_eq!(button.label, NEW_CHART_LABEL);
    let key = brightfield_keys::keys_label("cmd-alt-n", brightfield_keys::KeyPlatform::host());
    let label = win.app.protocol_model().node_label(&table).to_owned();
    assert_eq!(button.tooltip, format!("New chart over {label} ({key})"));
    assert!(drew(&win, "New chart"), "the button's words were not drawn");

    win.click(button.rect.center());
    assert_eq!(win.applied, [NEW_CHART], "{}", win.said());
    assert_eq!(win.app.canvas_holds(), &CanvasHolds::Draft { table });
    assert!(win.app.four_square_cells().is_some());
    // The four-square is up: a second New chart would change nothing.
    assert!(
        win.app.new_chart_button_drawn().is_none(),
        "New chart stays over its own four-square"
    );
}

#[test]
fn new_chart_comes_back_once_the_canvas_leaves_the_four_square() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    win.press("cmd-alt-n");
    assert!(matches!(win.app.canvas_holds(), CanvasHolds::Draft { .. }));
    assert!(win.app.new_chart_button_drawn().is_none());
    // Back to the grid: the draft is kept, but the four-square is off the
    // canvas, so New chart can act here and its button is drawn.
    win.press("cmd-alt-g");
    win.settle();
    assert!(
        !matches!(win.app.canvas_holds(), CanvasHolds::Draft { .. }),
        "the canvas holds {:?}",
        win.app.canvas_holds()
    );
    assert!(
        win.app.new_chart_button_drawn().is_some(),
        "New chart's button is missing off the four-square: {}",
        win.said()
    );
}

#[test]
fn a_chart_header_carries_new_chart_too() {
    let mut win = scenes::two_tables("ncbutton", &[("charts/a.yaml", PLOT_OVER_PRICES)]);
    win.press("cmd-alt-c");
    win.settle();
    assert!(
        matches!(
            win.app.canvas_holds(),
            CanvasHolds::Dashboard { .. } | CanvasHolds::Chart
        ),
        "the canvas holds {:?}",
        win.app.canvas_holds()
    );
    let button = win
        .app
        .new_chart_button_drawn()
        .cloned()
        .expect("the chart's header drew no New chart button");
    win.click(button.rect.center());
    assert_eq!(win.applied, [NEW_CHART], "{}", win.said());
    assert!(matches!(win.app.canvas_holds(), CanvasHolds::Draft { .. }));
}

#[test]
fn a_short_lists_menu_offers_new_chart() {
    let mut win = scenes::data_file();
    let table = win.app.protocol_model().table().cloned().expect("a table");
    win.press("cmd-alt-g");
    win.expand_spine();
    win.settle();
    assert!(
        win.app.new_chart_chip().is_none(),
        "a short list has no chip of its own for New chart"
    );
    win.choose_from_list_menu("New chart");
    assert_eq!(win.applied, [NEW_CHART], "{}", win.said());
    assert_eq!(win.app.canvas_holds(), &CanvasHolds::Draft { table });
}

/// What a longer list has chips for is in a short list's menu, and the graph
/// is one click away in its head row.
#[test]
fn a_short_list_reaches_what_a_longer_one_has_chips_for() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    win.expand_spine();
    win.settle();
    assert!(win.app.compact_chip().is_none());
    assert!(win.app.expand_all_chip().is_none());
    assert!(win.app.spine_filter_bar().is_none());

    win.choose_from_list_menu("Expand all");
    let opened = win.app.protocol_model().fold_state.clone();
    win.choose_from_list_menu("Compact");
    assert_ne!(
        win.app.protocol_model().fold_state,
        opened,
        "Compact and Expand all left the graph folded alike"
    );

    win.choose_from_list_menu("Filter steps");
    assert!(
        win.app.spine_filter_bar().is_some_and(|bar| bar.expanded),
        "Filter steps opened no filter"
    );
    win.choose_from_list_menu("Filter steps");
    assert!(win.app.spine_filter_bar().is_none());

    let graph = win.app.spine_rows()[0].chip.expect("the graph's control");
    win.click(graph.rect.center());
    assert!(win.app.graph_on_canvas(), "{}", win.said());
}

#[test]
fn neither_is_drawn_where_new_chart_is_greyed() {
    use brightfield_keys::Availability;
    use brightfield_render::model_scene::Selection;
    // A folder's model table in the grid: New chart starts no chart there.
    let mut win = scenes::own_files();
    let dataset = win
        .app
        .model_pane_mut()
        .and_then(|pane| pane.layout().cards.first().map(|card| card.dataset.clone()))
        .expect("the model lists a table");
    let ctx = win.ctx.clone();
    assert!(win
        .app
        .open_model_in_grid(&ctx, &Selection::Dataset(dataset)));
    win.expand_spine();
    win.settle();
    assert!(
        matches!(
            win.app.availability_of(NEW_CHART),
            Some(Availability::Missing(_))
        ),
        "New chart reads {:?} over the model's table",
        win.app.availability_of(NEW_CHART)
    );
    assert!(win.app.new_chart_button_drawn().is_none());
    let menu = win.app.list_menu().expect("a short list has a menu");
    win.click(menu.center());
    win.settle();
    assert!(drew(&win, "Expand all"), "the menu did not open");
    assert!(!drew(&win, "New chart"), "the menu offers New chart");
}

/// The banner a draft raises when Versions cannot keep the work it replaces.
const NOT_KEPT: &str = "Could not keep unsaved edits in Versions";

/// The `two_tables` Protocol showing its table's dashboard, with an x title
/// put on it through the shelf and not saved, keeping its versions in a store
/// of its own. Answers the dashboard's file, which its versions are kept
/// against, and the store.
fn edited_chart(stem: &str) -> (scenes::Window, std::path::PathBuf, HistoryStore) {
    let mut win = scenes::two_tables(stem, &[("charts/a.yaml", PLOT_OVER_PRICES)]);
    win.press("cmd-alt-c");
    win.settle();
    assert!(
        matches!(win.app.canvas_holds(), CanvasHolds::Dashboard { .. }),
        "the canvas holds {:?}",
        win.app.canvas_holds()
    );
    let dir = win
        .app
        .protocol_model()
        .source()
        .expect("the Protocol has a folder")
        .dir
        .canonicalize()
        .expect("the folder resolves");
    let history = scenes::scratch().join(format!("{stem}-history-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&history);
    let store = HistoryStore::At(history);
    win.app.set_history(Some(store.clone()));
    let title = RowEdit {
        channel: ShelfChannel::X,
        row: TITLE_ROW,
        value: SettingValue::Text("an unsaved title".to_owned()),
    };
    assert!(win.app.chart_doc_mut().set_axis_row(0, &title));
    win.settle();
    assert!(win.app.chart_doc().has_unsaved_work());
    (win, dir.join("dashboards/prices.yaml"), store)
}

/// How many unsaved versions `store` keeps of `file`.
fn kept(store: &HistoryStore, file: &std::path::Path) -> usize {
    store.versions(file).map_or(0, |list| {
        list.versions
            .iter()
            .filter(|v| v.kind == HistoryKind::Unsaved)
            .count()
    })
}

/// That New chart answered by opening the four-square, with the chart's edit
/// kept as a version and gone from the document the draft now holds.
fn opened_over_the_kept_edit(win: &scenes::Window, file: &std::path::Path, store: &HistoryStore) {
    assert!(
        matches!(win.app.canvas_holds(), CanvasHolds::Draft { .. }),
        "the canvas holds {:?}: {}",
        win.app.canvas_holds(),
        win.said()
    );
    assert!(win.app.four_square_cells().is_some(), "no four-square");
    assert_eq!(kept(store, file), 1, "the edit was not kept in Versions");
    assert!(
        !win.app.chart_doc().has_unsaved_work(),
        "the draft holds the chart's edit"
    );
    assert!(
        !win.app.notifications().iter().any(|n| n.title == NOT_KEPT),
        "a refusal banner was raised"
    );
    assert!(
        !drew(
            win,
            "Save or discard your changes before starting a new chart."
        ),
        "the old refusal was drawn"
    );
}

#[test]
fn new_chart_by_pointer_over_an_edited_chart_keeps_the_edit_and_opens_the_four_square() {
    let (mut win, file, store) = edited_chart("ncedited-click");
    let button = win
        .app
        .new_chart_button_drawn()
        .cloned()
        .expect("the chart's header drew no New chart button");
    win.click(button.rect.center());
    win.settle();
    assert_eq!(win.applied, [NEW_CHART], "{}", win.said());
    opened_over_the_kept_edit(&win, &file, &store);
}

#[test]
fn new_chart_by_key_over_an_edited_chart_keeps_the_edit_and_opens_the_four_square() {
    let (mut win, file, store) = edited_chart("ncedited-key");
    win.press("cmd-alt-n");
    win.settle();
    assert_eq!(win.answered, [NEW_CHART], "{}", win.said());
    opened_over_the_kept_edit(&win, &file, &store);
}

#[test]
fn closing_the_draft_puts_the_edited_chart_back_still_edited() {
    let (mut win, _, _) = edited_chart("ncedited-back");
    win.press("cmd-alt-n");
    win.settle();
    assert!(win.app.draft().is_some(), "no draft opened: {}", win.said());
    win.press("cmd-w");
    win.settle();
    assert!(win.app.draft().is_none(), "cmd-w left the draft open");
    assert!(
        matches!(win.app.canvas_holds(), CanvasHolds::Dashboard { .. }),
        "the canvas holds {:?}",
        win.app.canvas_holds()
    );
    assert!(
        win.app.chart_doc().has_unsaved_work(),
        "the chart put back draws its edit but does not read Edited"
    );
    assert_eq!(
        win.app.chart_doc().unsaved_edits().len(),
        1,
        "the chart put back lost its edit"
    );
    assert!(
        matches!(
            win.app.chart_doc().top_exploratory_move(),
            Some(ExploratoryMove::ChartTweak { .. } | ExploratoryMove::PlotEdit { .. })
        ),
        "Step back offers {:?} over the chart put back",
        win.app.chart_doc().top_exploratory_move()
    );
    let ctx = win.ctx.clone();
    assert!(win.app.step_back(&ctx), "Step back did nothing");
    win.settle();
    assert!(
        !win.app.chart_doc().has_unsaved_work(),
        "Step back left the edit"
    );
}

#[test]
fn the_tables_own_work_stays_live_under_the_draft_and_after_it() {
    let (mut win, _, _) = edited_chart("ncedited-work");
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: None,
            order: Some("price".into()),
        });
    assert!(win.app.chart_doc().grid_view_unrecorded());
    win.settle();
    win.press("cmd-alt-n");
    win.settle();
    assert!(win.app.draft().is_some(), "no draft opened: {}", win.said());
    assert!(
        win.app.chart_doc().grid_view_unrecorded(),
        "the draft dropped the table's grid view"
    );
    win.press("cmd-w");
    win.settle();
    assert!(win.app.draft().is_none(), "cmd-w left the draft open");
    assert!(
        win.app.chart_doc().grid_view_unrecorded(),
        "the chart put back dropped the table's grid view"
    );
    assert_eq!(
        win.app.chart_doc().unsaved_edits().len(),
        1,
        "the chart put back lost its edit"
    );
}

#[test]
fn a_grid_filter_stepped_back_under_the_draft_is_gone_from_the_chart_put_back() {
    let (mut win, _, _) = edited_chart("ncedited-filter");
    let rows = |win: &scenes::Window| {
        let rows = win
            .app
            .chart_doc()
            .composed
            .rows
            .expect("the chart counts rows");
        (rows.selected, rows.total)
    };
    assert_eq!(rows(&win), (3, 3));
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("price > 15".to_string()),
            order: None,
        });
    win.settle();
    assert_eq!(
        rows(&win),
        (2, 3),
        "the grid's where did not reach the chart"
    );
    win.press("cmd-alt-n");
    win.settle();
    assert!(win.app.draft().is_some(), "no draft opened: {}", win.said());
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView::default());
    win.settle();
    win.press("cmd-w");
    win.settle();
    assert!(win.app.draft().is_none(), "cmd-w left the draft open");
    assert_eq!(
        rows(&win),
        (3, 3),
        "the chart put back still draws the filter the grid no longer holds"
    );
}

#[test]
fn an_edited_chart_over_a_moved_to_node_can_still_be_kept_after_its_draft_closes() {
    let mut win = scenes::two_tables("ncedited-moved", &[]);
    scenes::click_grid_under(&mut win, "price_bands");
    win.settle();
    assert_eq!(
        win.app.protocol_model().table().map(String::as_str),
        Some(scenes::TWO_TABLES_BANDS)
    );
    // The moved-to node's generated chart stands behind its grid, with no
    // file of its own: a Save writes it from the text it was generated as.
    assert!(win.app.draft().is_none());
    let history = scenes::scratch().join(format!("ncedited-moved-history-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&history);
    win.app.set_history(Some(HistoryStore::At(history)));
    let title = RowEdit {
        channel: ShelfChannel::X,
        row: TITLE_ROW,
        value: SettingValue::Text("an unsaved title".to_owned()),
    };
    assert!(win.app.chart_doc_mut().set_axis_row(0, &title));
    win.settle();
    assert!(win.app.chart_doc().has_unsaved_work());

    win.press("cmd-alt-n");
    win.settle();
    assert!(win.app.draft().is_some(), "no draft opened: {}", win.said());
    win.press("cmd-w");
    win.settle();
    assert!(win.app.draft().is_none(), "cmd-w left the draft open");
    assert!(
        win.app.chart_doc().has_unsaved_work(),
        "the chart put back lost its edit"
    );

    // The chart put back can be kept again: New chart over it opens.
    win.press("cmd-alt-n");
    win.settle();
    assert!(
        win.app.draft().is_some(),
        "the chart put back could not be kept: {}",
        win.said()
    );
    assert!(
        !win.app.notifications().iter().any(|n| n.title == NOT_KEPT),
        "a refusal banner was raised"
    );
}

#[test]
fn an_untouched_draft_over_the_tables_work_closes_with_nothing_to_keep() {
    let mut win = scenes::data_file();
    win.app.set_history(None);
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: None,
            order: Some("median_income".into()),
        });
    assert!(win.app.chart_doc().grid_view_unrecorded());
    win.settle();
    win.press("cmd-alt-n");
    win.settle();
    assert!(win.app.draft().is_some(), "no draft opened: {}", win.said());
    win.press("cmd-w");
    win.settle();
    assert!(
        win.app.draft().is_none(),
        "closing an untouched draft was refused: {}",
        win.said()
    );
    assert!(
        !win.app.notifications().iter().any(|n| n.title == NOT_KEPT),
        "a refusal banner was raised over work closing drops nothing of"
    );
    assert!(win.app.chart_doc().grid_view_unrecorded());
}

#[test]
fn new_chart_over_an_edit_versions_cannot_keep_stays_on_the_chart_and_says_why() {
    let (mut win, _, _) = edited_chart("ncedited-nostore");
    win.app.set_history(None);
    win.press("cmd-alt-n");
    win.settle();
    assert!(
        matches!(win.app.canvas_holds(), CanvasHolds::Dashboard { .. }),
        "the canvas holds {:?}",
        win.app.canvas_holds()
    );
    assert!(win.app.draft().is_none(), "a draft opened over the edit");
    assert!(
        win.app.chart_doc().has_unsaved_work(),
        "the edit Versions could not keep was dropped"
    );
    assert!(
        win.app.notifications().iter().any(|n| n.title == NOT_KEPT),
        "no banner said why"
    );
}

/// Click the notice button reading `label`.
fn click_notice(win: &mut scenes::Window, label: &str) {
    let at = win
        .drawn
        .iter()
        .rev()
        .find(|(_, said)| said == label)
        .unwrap_or_else(|| panic!("no {label} was drawn"))
        .0
        .center();
    win.click(at);
    win.settle();
}

#[test]
fn the_notice_over_an_unkept_edit_discards_it_where_it_is_read() {
    let (mut win, file, _) = edited_chart("ncnotice-discard");
    let before = std::fs::read_to_string(&file).ok();
    win.app.set_history(None);
    win.press("cmd-alt-n");
    win.settle();
    assert!(win.app.notifications().iter().any(|n| n.title == NOT_KEPT));
    click_notice(&mut win, "Discard");
    assert!(
        !win.app.chart_doc().has_unsaved_chart_edit(),
        "the edit is still there: {}",
        win.said()
    );
    assert!(
        !win.app.notifications().iter().any(|n| n.title == NOT_KEPT),
        "the notice outlived what it was about"
    );
    assert_eq!(std::fs::read_to_string(&file).ok(), before);
}

/// Discard puts back a step taken off the spine and not saved, which is no
/// move that Step back takes back.
#[test]
fn discard_on_a_notice_puts_back_a_step_being_removed() {
    let dir = scenes::scratch().join(format!("ncnotice-removal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("an input folder");
    let csv = dir.join("removal_notice.csv");
    std::fs::write(&csv, "id,val\n1,10\n2,20\n3,40\n").expect("the table");
    let mut win = scenes::Window::open(brightfield_shell::window::Boot::empty());
    win.open_path(&csv);
    let own = win.app.own_protocol().expect("a Protocol").dir.clone();
    let manifest = own.join("arcform.yaml");
    let mut doc: serde_yaml::Value =
        serde_yaml::from_str(&std::fs::read_to_string(&manifest).expect("the manifest"))
            .expect("the manifest parses");
    let step: serde_yaml::Value =
        serde_yaml::from_str("name: tidy\nsql: models/09_tidy.sql\n").expect("a step");
    doc.get_mut("steps")
        .and_then(serde_yaml::Value::as_sequence_mut)
        .expect("steps")
        .push(step);
    std::fs::write(
        own.join("models/09_tidy.sql"),
        "CREATE OR REPLACE TABLE \"tidy\" AS\nSELECT * FROM removal_notice;\n",
    )
    .expect("the step's SQL");
    std::fs::write(&manifest, serde_yaml::to_string(&doc).expect("yaml")).expect("the manifest");

    let mut win = scenes::Window::open(brightfield_shell::window::Boot::empty());
    win.open_path(&csv);
    if win.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
        win.app.open_queue().ask_verb("cycle-spine-width");
        win.settle();
    }
    let row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.matches_step("tidy"))
        .expect("the spine drew the step")
        .rect;
    win.click(row.center());
    win.settle();
    win.press("d d");
    win.settle();
    assert!(
        win.app.chart_doc().is_removing("tidy"),
        "d d removed nothing: {}",
        win.said()
    );
    // Versions cannot keep the removal, so the move to another table is refused.
    win.app.set_history(None);
    scenes::click_grid_under(&mut win, "removal_notice");
    win.settle();
    let not_kept =
        |win: &scenes::Window| win.app.notifications().iter().any(|n| n.title == NOT_KEPT);
    assert!(not_kept(&win), "no notice: {}", win.said());
    assert!(
        win.app.chart_doc().is_removing("tidy"),
        "fixture check: the removal went before Discard was clicked"
    );
    click_notice(&mut win, "Discard");
    assert!(
        !win.app.chart_doc().is_removing("tidy"),
        "Discard left the step being removed"
    );
    assert!(!not_kept(&win), "the notice outlived the discarded removal");
}

/// A notice answers for the edits it was raised over: it stays while they are
/// unsaved, goes when they are settled without its buttons, and is not there
/// to discard an edit made after.
#[test]
fn a_notice_goes_with_its_edits_and_leaves_later_ones_alone() {
    let not_kept =
        |win: &scenes::Window| win.app.notifications().iter().any(|n| n.title == NOT_KEPT);
    let (mut win, file, _) = edited_chart("ncnotice-stale");
    win.app.set_history(None);
    win.press("cmd-alt-n");
    win.settle();
    win.settle();
    assert!(not_kept(&win), "the notice left while its edit is unsaved");
    win.press("cmd-s");
    win.settle();
    assert!(
        std::fs::read_to_string(&file).is_ok_and(|text| text.contains("an unsaved title")),
        "the Save key wrote no title: {}",
        win.said()
    );
    assert!(!not_kept(&win), "the notice outlived the edit it is about");
    let later = RowEdit {
        channel: ShelfChannel::X,
        row: TITLE_ROW,
        value: SettingValue::Text("a later title".to_owned()),
    };
    assert!(win.app.chart_doc_mut().set_axis_row(0, &later));
    win.settle();
    assert!(!not_kept(&win), "the notice is back over another edit");
    assert!(win.app.chart_doc().has_unsaved_work());

    // An undo settles one too.
    win.press("cmd-alt-n");
    win.settle();
    assert!(not_kept(&win), "no notice: {}", win.said());
    let ctx = win.ctx.clone();
    assert!(win.app.step_back(&ctx));
    win.settle();
    assert!(!not_kept(&win), "the notice outlived the undone edit");
}

/// Discard on the notice about a retyped column opens the table again, whose
/// values that are not of the new type are empty.
#[test]
fn discard_on_the_retype_notice_shows_the_retyped_rows() {
    use brightfield_shell::model_inspector::ModelPicker;
    const BEFORE_RETYPE: &str = "The grid shows values from before the type change";
    let mut win = scenes::own_files();
    let ctx = win.ctx.clone();
    assert!(win.app.open_model_in_grid(
        &ctx,
        &brightfield_render::model_scene::Selection::Dataset("orders".into())
    ));
    win.settle();
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("customer_id > 0".to_owned()),
            order: None,
        });
    win.settle();
    assert!(win.app.chart_doc().has_unsaved_work());
    assert!(drew(&win, "10"), "the grid drew no order 10");
    win.app.chart_doc_mut().select_column("id");
    win.settle();
    assert!(win.app.retype_selected_column(&ctx), "{}", win.said());
    win.app.inspector_retype().with_picker(|picker| {
        let ModelPicker::Retype {
            labels, finetype, ..
        } = picker
        else {
            panic!("not the retype picker");
        };
        *finetype = labels
            .iter()
            .find(|label| label.starts_with("datetime.date."))
            .expect("a date type")
            .clone();
    });
    win.settle();
    win.settle();
    let drawn = win.app.inspector_retype().drawn();
    let at = drawn
        .picker
        .iter()
        .position(|says| says == "Retype")
        .expect("a Retype button");
    win.click(drawn.picker_rects[at].center());
    win.settle();
    let told = |win: &scenes::Window| {
        win.app
            .notifications()
            .iter()
            .any(|n| n.title == BEFORE_RETYPE)
    };
    assert!(told(&win), "no notice: {}", win.said());
    click_notice(&mut win, "Discard");
    win.settle();
    assert!(!told(&win), "the notice outlived the edit");
    assert!(!win.app.chart_doc().has_unsaved_work());
    assert_eq!(
        win.app
            .chart_doc()
            .selected_column()
            .map(|c| c.column.clone()),
        Some("id".to_owned())
    );
    assert!(!drew(&win, "10"), "the grid still shows the untyped rows");
}

/// Try to leave the draft in view while Versions can keep nothing, and click
/// the notice's Discard.
fn discard_the_draft(win: &mut scenes::Window) {
    win.app.set_history(None);
    scenes::click_grid_under(win, "price_bands");
    win.settle();
    assert!(
        win.app.draft().is_some(),
        "the draft was left: {}",
        win.said()
    );
    assert!(
        win.app.notifications().iter().any(|n| n.title == NOT_KEPT),
        "leaving the draft raised no notice: {}",
        win.said()
    );
    click_notice(win, "Discard");
    assert!(win.app.draft().is_none(), "the draft is still there");
    assert!(
        !win.app.notifications().iter().any(|n| n.title == NOT_KEPT),
        "the notice outlived the draft"
    );
}

#[test]
fn discard_over_a_new_chart_leaves_the_edits_of_the_chart_it_replaced() {
    let (mut win, _, _) = edited_chart("ncnotice-over");
    win.press("cmd-alt-n");
    win.settle();
    let ctx = win.ctx.clone();
    assert!(win.app.pick_suggestion(&ctx, 0), "no cell was picked");
    win.settle();
    discard_the_draft(&mut win);
    assert_eq!(
        win.app.chart_doc().unsaved_edits().len(),
        1,
        "the chart put back lost its edit"
    );
}

/// Step back out of a new chart takes its notice down, so Discard is not left
/// to act on the edits of the chart put back.
#[test]
fn stepping_back_out_of_a_new_chart_takes_its_notice_down() {
    let (mut win, _, _) = edited_chart("ncnotice-back");
    win.press("cmd-alt-n");
    win.settle();
    let ctx = win.ctx.clone();
    assert!(win.app.pick_suggestion(&ctx, 0), "no cell was picked");
    win.settle();
    win.app.set_history(None);
    scenes::click_grid_under(&mut win, "price_bands");
    win.settle();
    assert!(win.app.notifications().iter().any(|n| n.title == NOT_KEPT));
    assert!(win.app.step_back(&ctx), "{}", win.said());
    win.settle();
    assert!(win.app.draft().is_none(), "the draft is still there");
    assert_eq!(win.app.chart_doc().unsaved_edits().len(), 1);
    assert!(
        !win.app.notifications().iter().any(|n| n.title == NOT_KEPT),
        "the new chart's notice is left over the chart put back"
    );
}

/// Text the YAML editor saved into a generated chart's temporary file is no
/// move that Step back takes back, and Discard lets it go all the same.
#[test]
fn discard_takes_back_text_saved_into_the_generated_file() {
    let mut win = scenes::two_tables("ncnotice-generated", &[]);
    win.press("cmd-alt-c");
    win.settle();
    crate::support::harness::open_console_tab(
        &mut win,
        crate::support::harness::ConsoleTab::Editor,
        |w| &w.app,
        |w, e| w.run(vec![e]),
    );
    assert!(win.app.focus_pane(brightfield_workbench::PaneKey::new(
        brightfield_shell::editor::EDITOR
    )));
    win.settle();
    let rail = win
        .app
        .region_rect(brightfield_workbench::arrangement::LEDGER_RAIL)
        .expect("the console is open");
    let top = rail.top() + brightfield_workbench::chrome::rail_selector_height();
    win.click(egui::pos2(rail.left() + 150.0, top + 32.0));
    win.settle();
    win.type_text("# typed by hand\n");
    win.settle();
    win.app.open_queue().ask_verb("save-spec");
    win.settle();
    assert!(win.app.chart_doc().editor_buffer().is_none());
    assert!(win.app.chart_doc().has_unsaved_work(), "fixture check");

    win.app.set_history(None);
    scenes::click_grid_under(&mut win, "price_bands");
    win.settle();
    assert!(
        win.app.notifications().iter().any(|n| n.title == NOT_KEPT),
        "no notice: {}",
        win.said()
    );
    click_notice(&mut win, "Discard");
    assert!(
        !win.app.chart_doc().has_unsaved_work(),
        "the text is still unsaved: {}",
        win.said()
    );
    assert!(!win.app.notifications().iter().any(|n| n.title == NOT_KEPT));
    assert!(win.app.chart_doc().live_dashboard().is_some());
}

#[test]
fn discard_drops_a_new_chart_begun_on_the_shelf() {
    let mut win = scenes::two_tables("ncnotice-shelf", &[]);
    win.press("cmd-alt-n");
    win.settle();
    let table = win
        .app
        .protocol_model()
        .source()
        .expect("the file is held")
        .profiles
        .clone();
    assert!(
        win.app
            .chart_doc_mut()
            .keep_shelf_column(0, ShelfChannel::X, "price", &table),
        "the shelf refused the column: {}",
        win.said()
    );
    win.settle();
    discard_the_draft(&mut win);
    assert!(!win.app.chart_doc().has_unsaved_work());
}

#[test]
fn the_notice_over_an_unkept_edit_saves_it_where_it_is_read() {
    let (mut win, file, _) = edited_chart("ncnotice-save");
    win.app.set_history(None);
    win.press("cmd-alt-n");
    win.settle();
    click_notice(&mut win, "Save");
    assert!(
        std::fs::read_to_string(&file).is_ok_and(|text| text.contains("an unsaved title")),
        "Save wrote no title to {}: {}",
        file.display(),
        win.said()
    );
    assert!(!win.app.notifications().iter().any(|n| n.title == NOT_KEPT));
}

/// Whether the last frame drew `text` anywhere.
fn drew(win: &scenes::Window, text: &str) -> bool {
    win.drawn.iter().any(|(_, said)| said == text)
}
