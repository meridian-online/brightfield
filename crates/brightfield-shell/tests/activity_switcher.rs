//! **The activities of the node in focus**: Grid and Chart over a table or a
//! chart, Model over the model step, each switched to by its key or its menu
//! command, and each greyed with the sentence its verb says.

use crate::support::scenes;

use brightfield_keys::activity::{NEW_CHART, RELATE, SHOW_CHART, SHOW_GRID, SPLIT_CANVAS};
use brightfield_keys::{Availability, Need};
use brightfield_shell::node_activity::{offers, FocusedNode, NodeActivity};
use brightfield_shell::protocol::NodeView;
use brightfield_shell::window::CanvasHolds;
use brightfield_workbench::arrangement;

/// The data file's table and the chart that reads it. A raw data file opens on
/// its Grid with its generated dashboard live behind it.
fn table_and_chart(win: &scenes::Window) -> (String, String) {
    match win.app.canvas_holds() {
        CanvasHolds::Dashboard { node, table } => (table.clone(), node.clone()),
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
        other => panic!("a data file opens on its grid or dashboard, not {other:?}"),
    }
}

/// Switch a raw data file window from its initial Grid to its live Dashboard,
/// returning `(table, chart)`.
fn open_chart(win: &mut scenes::Window) -> (String, String) {
    if win.app.canvas_holds().view() == Some(NodeView::Grid) {
        win.press("cmd-alt-c");
    }
    match win.app.canvas_holds() {
        CanvasHolds::Dashboard { node, table } => (table.clone(), node.clone()),
        other => panic!("cmd-alt-c did not open the dashboard: {other:?}"),
    }
}

/// [`open_chart`], with its rows split beside it.
fn open_split(win: &mut scenes::Window) -> (String, String) {
    let opened = open_chart(win);
    win.press("cmd-\\");
    assert!(win.app.split_partner().is_some(), "Split opened no rows");
    opened
}

#[test]
fn switching_from_chart_to_grid_and_back_keeps_the_node_and_the_selection() {
    let mut win = scenes::data_file();
    let (table, chart) = open_chart(&mut win);
    assert!(
        scenes::arrange(&mut win, Need::Column(brightfield_keys::ColumnKind::Any)),
        "a column could not be selected"
    );
    win.settle();
    let column = win
        .app
        .chart_doc()
        .selected_column_name()
        .map(str::to_owned);
    assert!(column.is_some(), "the scene selected no column");
    let selected = win.app.protocol_model().selected().cloned();

    win.press("cmd-alt-g");
    assert_eq!(win.answered, [SHOW_GRID]);
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::View {
            node: table.clone(),
            view: NodeView::Grid,
        }
    );
    assert_eq!(
        win.app.node_in_focus(),
        Some(FocusedNode::Table(table.clone()))
    );
    assert_eq!(
        win.app
            .chart_doc()
            .selected_column_name()
            .map(str::to_owned),
        column
    );
    assert_eq!(win.app.protocol_model().selected().cloned(), selected);

    win.press("cmd-alt-c");
    assert_eq!(win.answered, [SHOW_CHART]);
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard { node: chart, table }
    );
    assert_eq!(
        win.app
            .chart_doc()
            .selected_column_name()
            .map(str::to_owned),
        column
    );
    assert_eq!(win.app.protocol_model().selected().cloned(), selected);
}

#[test]
fn chart_opens_the_one_chart_that_reads_the_node() {
    let mut win = scenes::data_file();
    let (table, chart) = open_chart(&mut win);
    let model = win.app.protocol_model();
    assert_eq!(model.charts_reading(&table), vec![chart.clone()]);
    assert_eq!(model.table_read_by(&chart), Some(&table));
    assert_eq!(model.table_read_by(&table), None, "a table is no chart");
    win.choose(SHOW_GRID);
    assert_eq!(win.applied, [SHOW_GRID]);
    assert_eq!(win.app.canvas_holds().view(), Some(NodeView::Grid));

    win.choose(SHOW_CHART);
    assert_eq!(win.applied, [SHOW_CHART]);
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard { node: chart, table }
    );
}

#[test]
fn a_table_and_a_chart_each_offer_grid_then_chart_and_both_can_be_taken() {
    let mut win = scenes::data_file();
    let (table, chart) = open_chart(&mut win);
    let on_chart = FocusedNode::Chart {
        node: chart,
        table: table.clone(),
    };
    assert_eq!(win.app.node_in_focus(), Some(on_chart));
    for step in [None, Some("cmd-alt-g")] {
        if let Some(keys) = step {
            win.press(keys);
            assert_eq!(
                win.app.node_in_focus(),
                Some(FocusedNode::Table(table.clone()))
            );
        }
        let offered = offers(&win.app);
        assert_eq!(
            offered.iter().map(|o| o.activity).collect::<Vec<_>>(),
            [NodeActivity::Grid, NodeActivity::Chart]
        );
        assert_eq!(
            offered.iter().map(|o| o.verb).collect::<Vec<_>>(),
            [SHOW_GRID, SHOW_CHART]
        );
        assert!(
            offered.iter().all(|o| o.unavailable.is_none()),
            "{offered:?}"
        );
    }
    assert_eq!(win.app.canvas_holds().view(), Some(NodeView::Grid));
}

/// The menu row `longname` draws, with the sentence it is greyed with.
fn menu_missing(win: &scenes::Window, longname: &str) -> Option<String> {
    win.app
        .menu_rows()
        .into_iter()
        .find(|row| row.longname == longname)
        .unwrap_or_else(|| panic!("{longname} is on no menu"))
        .missing
}

#[test]
fn over_the_graph_with_nothing_selected_grid_and_chart_are_greyed_and_do_nothing() {
    let mut win = scenes::data_file();
    assert!(win.graph_to_canvas(), "the graph did not take the canvas");
    assert_eq!(win.app.protocol_model().selected(), None);
    assert_eq!(win.app.node_in_focus(), None);
    assert!(offers(&win.app).is_empty());
    assert_eq!(
        menu_missing(&win, SHOW_GRID).as_deref(),
        Some("Grid needs a table or view. Select one in the sidebar first.")
    );
    assert_eq!(
        menu_missing(&win, SHOW_CHART).as_deref(),
        Some("Chart needs a table or view. Select one in the sidebar first.")
    );
    win.press("cmd-alt-g");
    assert!(win.answered.is_empty(), "a refused key is not answered");
    assert_eq!(
        win.app.menu_said(),
        Some("Grid needs a table or view. Select one in the sidebar first.")
    );
    assert_eq!(win.app.canvas_holds(), &CanvasHolds::Graph);
}

#[test]
fn chart_over_a_node_nothing_reads_opens_a_draft_on_the_four_square() {
    let mut win = scenes::two_tables("nothing-reads", &[]);
    scenes::click_grid_under(&mut win, "price_bands");
    win.settle();
    let bands = scenes::TWO_TABLES_BANDS.to_string();
    assert_eq!(
        win.app.protocol_model().table(),
        Some(&bands),
        "the window did not move to the second table: {}",
        win.said()
    );
    assert!(win.app.protocol_model().charts_reading(&bands).is_empty());
    assert_eq!(menu_missing(&win, SHOW_CHART), None);
    let offered = offers(&win.app);
    let chart = offered
        .iter()
        .find(|o| o.activity == NodeActivity::Chart)
        .expect("a table is offered Chart");
    assert_eq!(chart.unavailable, None, "Chart is greyed over {bands}");

    win.press("cmd-alt-c");
    assert_eq!(win.answered, [SHOW_CHART]);
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Draft {
            table: bands.clone()
        },
        "{}",
        win.said()
    );
    assert!(
        win.app.four_square_cells().is_some(),
        "the draft over {bands} does not show the suggestion four-square"
    );
}

#[test]
fn relate_needs_two_sources() {
    let mut win = scenes::data_file();
    let sentence = "Relate needs two sources. Add another source first.";
    assert_eq!(
        win.app.availability_of(RELATE),
        Some(Availability::Missing(sentence.to_string()))
    );
    let holds = win.app.canvas_holds().clone();
    win.press("cmd-alt-m");
    assert!(win.answered.is_empty(), "a refused key is not answered");
    assert_eq!(win.app.menu_said(), Some(sentence));
    // Relate is on the Model tab, so its sentence stands under that tab.
    assert_eq!(
        win.app.ribbon_reason().map(|r| r.sentence.as_str()),
        Some(sentence),
        "nothing said why"
    );
    assert_eq!(win.app.canvas_holds(), &holds, "the canvas moved");
}

#[test]
fn the_model_step_offers_model_and_relate_is_taken_there() {
    let mut win = scenes::own_files();
    assert_eq!(win.app.node_in_focus(), Some(FocusedNode::Model));
    let offered = offers(&win.app);
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0].activity, NodeActivity::Model);
    assert_eq!(offered[0].unavailable, None);
    win.choose(RELATE);
    assert_eq!(win.applied, [RELATE]);
    assert!(win.app.model_pane().is_some());
    assert!(
        matches!(
            win.app.availability_of(SHOW_GRID),
            Some(Availability::Missing(_))
        ),
        "the model holds no table's rows, so Grid is greyed"
    );
}

#[test]
fn relate_brings_the_model_back_from_behind_a_tables_grid() {
    use brightfield_render::model_scene::Selection;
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
    win.settle();
    assert!(win.app.is_model_behind_grid(), "the model is not waiting");
    assert!(
        matches!(
            win.app.node_in_focus(),
            Some(FocusedNode::Table(_) | FocusedNode::Chart { .. })
        ),
        "the table's rows are in focus: {:?}",
        win.app.node_in_focus()
    );
    assert_eq!(
        win.app.availability_of(RELATE),
        Some(Availability::Available)
    );

    win.press("cmd-alt-m");
    assert_eq!(win.answered, [RELATE]);
    assert!(
        !win.app.is_model_behind_grid(),
        "the model is still behind the grid"
    );
    assert_eq!(win.app.node_in_focus(), Some(FocusedNode::Model));
}

#[test]
fn the_chart_chord_as_the_mac_delivers_it_shows_the_chart_and_the_picture_chord_does_not() {
    let mut win = scenes::data_file();
    let (table, chart) = table_and_chart(&win);
    win.press("cmd-alt-g");
    assert_eq!(win.app.canvas_holds().view(), Some(NodeView::Grid));

    // The host makes a copy of the chord while Shift is held as well: that is
    // the chart picture's chord, not the Chart activity's.
    win.answered.clear();
    let picture = egui::Modifiers::COMMAND | egui::Modifiers::ALT | egui::Modifiers::SHIFT;
    win.frame(picture, vec![egui::Event::Copy]);
    win.settle();
    assert!(
        !win.answered.contains(&SHOW_CHART),
        "the picture chord showed the chart"
    );
    assert_eq!(win.app.canvas_holds().view(), Some(NodeView::Grid));

    // The host makes a copy of ⌘⌥C in place of its key event.
    win.answered.clear();
    win.frame(
        egui::Modifiers::COMMAND | egui::Modifiers::ALT,
        vec![egui::Event::Copy],
    );
    win.settle();
    assert_eq!(win.answered, [SHOW_CHART]);
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard { node: chart, table }
    );
}

// ---------------------------------------------------------------------------
// The pane header: the node and the step that made it, the switcher, and the
// node's kind and size
// ---------------------------------------------------------------------------

/// The table's label, as the spine names it.
fn label_of(win: &scenes::Window, node: &str) -> String {
    win.app
        .protocol_model()
        .label_of(&node.to_string())
        .unwrap_or(node)
        .to_string()
}

#[test]
fn the_pane_header_names_the_node_and_the_step_that_made_it() {
    let mut win = scenes::data_file();
    let (table, _) = table_and_chart(&win);
    win.press("cmd-alt-g");
    let crumbs = win.app.header_crumbs();
    assert_eq!(
        crumbs,
        vec![label_of(&win, &table)],
        "the header names the node directly without a step breadcrumb: {crumbs:?}"
    );
    let drawn = win.app.pane_header().expect("the grid drew a pane header");
    let labels: Vec<&str> = drawn.crumbs.iter().map(|(c, _)| c.as_str()).collect();
    assert_eq!(labels, crumbs, "the header drew other crumbs than it names");
    assert!(drawn.title.is_some(), "the header drew the screen title");
}

#[test]
fn the_header_offers_grid_and_chart_with_their_keys() {
    let mut win = scenes::data_file();
    let (choices, selected) = win
        .app
        .canvas_header()
        .activities
        .expect("the dashboard's header offers its activities");
    let platform = brightfield_keys::KeyPlatform::host();
    assert_eq!(
        choices
            .iter()
            .map(|c| (c.label, c.keystroke.clone()))
            .collect::<Vec<_>>(),
        [
            (
                "Grid",
                Some(brightfield_keys::keys_label("cmd-alt-g", platform))
            ),
            (
                "Chart",
                Some(brightfield_keys::keys_label("cmd-alt-c", platform))
            ),
        ]
    );
    assert_eq!(choices[selected].label, "Grid", "a data file opens on Grid");
    // The keys are offered on each option's hover, and none is drawn on the switcher.
    let header = win.app.pane_header().expect("the grid drew a pane header");
    assert_eq!(header.option_tips, ["Grid", "Chart"]);
    let switcher = header.switcher.expect("the header drew the switcher");
    let keys: Vec<String> = choices.iter().filter_map(|c| c.keystroke.clone()).collect();
    let on_switcher: Vec<&String> = win
        .drawn
        .iter()
        .filter(|(rect, text)| switcher.expand(1.0).contains_rect(*rect) && keys.contains(text))
        .map(|(_, text)| text)
        .collect();
    assert!(
        on_switcher.is_empty(),
        "the switcher draws keys at rest: {on_switcher:?}"
    );

    // A click on Chart, the switcher's second option, performs Chart's command.
    let switcher = win
        .app
        .pane_header()
        .and_then(|h| h.switcher)
        .expect("the header drew the switcher");
    let header = win.app.pane_header().cloned().unwrap();
    let after_crumbs = header.crumbs.last().map(|(_, r)| r.right()).unwrap();
    assert!(
        switcher.left() > after_crumbs,
        "the switcher is not after the breadcrumb"
    );
    win.applied.clear();
    win.click(egui::pos2(
        switcher.right() - switcher.width() / 4.0,
        switcher.center().y,
    ));
    assert_eq!(win.applied, [SHOW_CHART]);
    assert!(matches!(
        win.app.canvas_holds(),
        CanvasHolds::Dashboard { .. }
    ));
    let (_, selected) = win.app.canvas_header().activities.unwrap();
    assert_eq!(selected, 1, "the dashboard's header does not show Chart");

    // …and Grid, its first, brings the grid back.
    let switcher = win.app.pane_header().and_then(|h| h.switcher).unwrap();
    win.applied.clear();
    win.click(egui::pos2(
        switcher.left() + switcher.width() / 4.0,
        switcher.center().y,
    ));
    assert_eq!(win.applied, [SHOW_GRID]);
    assert_eq!(win.app.canvas_holds().view(), Some(NodeView::Grid));
    let (_, selected) = win.app.canvas_header().activities.unwrap();
    assert_eq!(selected, 0, "the grid's header does not show Grid");
}

#[test]
fn an_activity_the_node_cannot_take_is_greyed_with_its_reason() {
    // A data file opened and not saved has no folder, so no run of it can be
    // read for a node other than the table it opened as.
    let mut win = scenes::two_tables_unsaved("unsaved");
    let table = win.app.protocol_model().table().cloned().expect("a table");
    scenes::click_grid_under(&mut win, "price_bands");
    win.settle();
    let other = match win.app.canvas_holds() {
        CanvasHolds::View { node, .. } if *node != table => node.clone(),
        other => panic!("the canvas holds {other:?}, not price_bands' grid"),
    };
    assert_eq!(
        win.app.node_in_focus(),
        Some(FocusedNode::Table(other.clone()))
    );
    let sentence = "Save the Protocol to chart this step.";
    assert_eq!(menu_missing(&win, SHOW_CHART).as_deref(), Some(sentence));
    assert_eq!(
        menu_missing(&win, SHOW_GRID).as_deref(),
        Some("Save the Protocol to view rows for this step.")
    );
    assert_eq!(menu_missing(&win, NEW_CHART).as_deref(), Some(sentence));
    let (choices, _) = win
        .app
        .canvas_header()
        .activities
        .expect("the grid's header offers its activities");
    let chart = choices
        .iter()
        .find(|c| c.label == "Chart")
        .expect("a table is offered Chart");
    assert_eq!(chart.unavailable.as_deref(), Some(sentence));

    // A click on the greyed option performs nothing.
    let holds = win.app.canvas_holds().clone();
    let switcher = win.app.pane_header().and_then(|h| h.switcher).unwrap();
    win.applied.clear();
    win.click(egui::pos2(
        switcher.right() - switcher.width() / 4.0,
        switcher.center().y,
    ));
    assert!(win.applied.is_empty(), "{:?}", win.applied);
    assert_eq!(win.app.canvas_holds(), &holds, "the canvas moved");

    // Its key says the sentence and does nothing.
    win.press("cmd-alt-c");
    assert!(win.answered.is_empty(), "a refused key is not answered");
    assert_eq!(win.app.menu_said(), Some(sentence));
    assert_eq!(win.app.canvas_holds(), &holds);
}

#[test]
fn the_headers_right_end_says_the_nodes_kind_and_size() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    let rows = win
        .app
        .chart_doc()
        .composed
        .rows
        .map(|rows| rows.total)
        .expect("the data file's rows are counted");
    let note = win
        .app
        .canvas_header()
        .size_note
        .expect("the grid's header says the table's size");
    assert_eq!(
        note,
        format!("{} rows", brightfield_shell::column_header::thousands(rows))
    );
    let drawn = win.app.pane_header().cloned().expect("the pane header");
    let at = drawn.size_note.expect("the note was drawn");
    let title = drawn.title.expect("the title was drawn");
    let switcher = drawn.switcher.expect("the switcher was drawn");
    assert!(
        at.left() > title.right() && at.right() < switcher.left(),
        "the note ({at:?}) should sit beside the title ({title:?}) and left of the switcher ({switcher:?})"
    );
    let pane = win.app.canvas_panes().panes[0];
    assert!(
        (pane.header.right() - switcher.right()) < 24.0,
        "the switcher is not at the header's right end: {switcher:?} in {:?}",
        pane.header
    );
}

#[test]
fn the_open_header_is_two_rows() {
    let mut win = scenes::data_file();
    if win.app.ribbon().collapsed {
        win.app.open_queue().ask_verb("toggle-ribbon");
        win.settle();
    }
    let ribbon = win
        .app
        .region_rect(arrangement::RIBBON_BAND)
        .expect("the ribbon band drew");
    // Nothing is drawn between the ribbon's command row and the canvas, the
    // rails and the panes: the band that carried the breadcrumb is gone, and
    // the pane header carries it.
    for region in [
        arrangement::CANVAS,
        arrangement::NAVIGATOR_RAIL,
        arrangement::INSPECTOR_RAIL,
    ] {
        let rect = win.app.region_rect(region).expect("the region drew");
        assert!(
            (rect.top() - ribbon.bottom()).abs() < 1.0,
            "{region:?} starts at {} below a ribbon band ending at {}",
            rect.top(),
            ribbon.bottom()
        );
    }
    assert!(
        win.app
            .drawn_regions()
            .iter()
            .all(|(id, _)| id.as_str() != "locator-band"),
        "a locator band was drawn"
    );
}

/// The grid's "N of M columns" note keeps off the switcher and the crumbs as
/// the window narrows, and is left out when there is no room for it.
#[test]
fn the_columns_note_never_lands_on_the_switcher_or_the_crumbs() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    assert_eq!(win.answered, [SHOW_GRID]);
    let mut noted = 0;
    for width in [1280.0, 1000.0, 800.0, 700.0, 620.0, 560.0] {
        win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 820.0));
        win.settle();
        let header = win
            .app
            .pane_header()
            .cloned()
            .expect("the grid drew a pane header");
        let Some((note, text)) = win.app.canvas_panes().rows_note.clone() else {
            continue;
        };
        noted += 1;
        let switcher = header.switcher.expect("the grid's header has a switcher");
        assert!(
            !note.intersects(switcher),
            "at {width}: {text:?} at {note:?} lands on the switcher {switcher:?}"
        );
        for (crumb, rect) in &header.crumbs {
            assert!(
                !note.intersects(*rect),
                "at {width}: {text:?} at {note:?} lands on the crumb {crumb:?}"
            );
        }
    }
    assert!(
        noted > 0,
        "no width drew the columns note, so this held nothing"
    );
}

/// The panes the canvas drew, by the activity each shows, left to right.
fn panes_showing(win: &scenes::Window) -> Vec<NodeActivity> {
    win.app
        .canvas_panes()
        .panes
        .iter()
        .map(|pane| pane.activity)
        .collect()
}

/// A press in the middle of `activity`'s pane, where a reader clicks to work
/// in it, which gives that pane focus.
fn focus_pane(win: &mut scenes::Window, activity: NodeActivity) {
    let pane = *win
        .app
        .canvas_panes()
        .pane_showing(activity)
        .unwrap_or_else(|| panic!("no pane shows {activity:?}"));
    win.click(pane.body.center());
    assert_eq!(
        panes_showing(win),
        [NodeActivity::Chart, NodeActivity::Grid],
        "the press in the {activity:?} pane closed the split"
    );
}

#[test]
fn split_opens_the_same_node_in_the_other_activity_beside_it() {
    let mut win = scenes::data_file();
    assert_eq!(
        panes_showing(&win),
        [NodeActivity::Grid],
        "a raw data file opens on Grid alone"
    );
    let (table, chart) = open_chart(&mut win);
    assert!(
        win.app.split_partner().is_none() && win.app.rows_beneath(),
        "Chart opens over its rows and not beside them"
    );

    // From the table's grid alone, the split opens its chart beside it, and
    // the grid keeps focus.
    win.press("cmd-alt-g");
    assert_eq!(panes_showing(&win), [NodeActivity::Grid]);
    win.press("cmd-\\");
    assert_eq!(win.answered, [SPLIT_CANVAS]);
    assert_eq!(
        panes_showing(&win),
        [NodeActivity::Chart, NodeActivity::Grid]
    );
    assert_eq!(win.app.focused_canvas_pane(), Some(NodeActivity::Grid));
    // The canvas holds the chart's page, whichever pane has focus.
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: chart.clone(),
            table: table.clone(),
        }
    );

    // From the chart alone, the split opens its rows beside it, and the chart
    // keeps focus; the menu's Split does what the key does.
    win.choose(SPLIT_CANVAS);
    assert_eq!(
        panes_showing(&win),
        [NodeActivity::Grid],
        "the chart's pane closed"
    );
    win.press("cmd-alt-c");
    assert!(
        win.app.split_partner().is_none(),
        "the split came back unasked"
    );
    win.choose(SPLIT_CANVAS);
    assert_eq!(win.applied, [SPLIT_CANVAS]);
    assert_eq!(
        panes_showing(&win),
        [NodeActivity::Chart, NodeActivity::Grid]
    );
    assert_eq!(win.app.focused_canvas_pane(), Some(NodeActivity::Chart));
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard { node: chart, table }
    );
}

#[test]
fn each_pane_of_a_split_keeps_its_own_header() {
    let mut win = scenes::data_file();
    let (table, chart) = open_split(&mut win);
    let panes = win.app.canvas_panes();
    assert_eq!(panes.panes.len(), 2);
    assert_eq!(panes.headers.len(), 2, "each pane drew its own node header");
    for (pane, header) in panes.panes.iter().zip(&panes.headers) {
        let switcher = header.switcher.expect("each pane drew its switcher");
        assert!(
            pane.header.contains_rect(switcher),
            "{:?}'s switcher {switcher:?} is outside its header {:?}",
            pane.activity,
            pane.header
        );
        assert_eq!(
            header
                .options
                .iter()
                .map(|(label, _)| label.as_str())
                .collect::<Vec<_>>(),
            ["Grid", "Chart"],
            "{:?}'s switcher",
            pane.activity
        );
        // At half the canvas the chart's long title can take the band from
        // the crumbs before it, so what is drawn is held to some crumb, and
        // what each names is read off the header it was given.
        assert!(
            !header.crumbs.is_empty(),
            "{:?} drew no crumb",
            pane.activity
        );
    }
    // The chart's header names the chart, the grid's the table it reads, and
    // each shows its own activity. The grid's names its node alone, leaving
    // its band's trailing end to its switches and its columns note.
    let chart_holds = win.app.canvas_holds().clone();
    let grid_holds = win.app.split_partner().expect("the canvas is split");
    let chart_header = win.app.canvas_header_for(&chart_holds);
    let crumbs: Vec<String> = chart_header
        .breadcrumb
        .iter()
        .map(|c| c.label.clone())
        .collect();
    assert_eq!(crumbs, [label_of(&win, &chart)], "the chart's: {crumbs:?}");
    let (choices, selected) = chart_header.activities.unwrap();
    assert_eq!(choices[selected].label, "Chart");
    let grid_drawn: Vec<&str> = panes.headers[1]
        .crumbs
        .iter()
        .map(|(c, _)| c.as_str())
        .collect();
    assert_eq!(
        grid_drawn,
        [label_of(&win, &table).as_str()],
        "the grid's drawn crumbs"
    );
    let (choices, selected) = win.app.canvas_header_for(&grid_holds).activities.unwrap();
    assert_eq!(choices[selected].label, "Grid");
}

#[test]
fn the_activity_keys_act_on_the_pane_with_focus() {
    let mut win = scenes::data_file();
    open_split(&mut win);
    assert_eq!(win.app.focused_canvas_pane(), Some(NodeActivity::Chart));

    // With the grid's pane in focus, Grid is the pane's own, and the split
    // stands; Chart moves focus to the chart beside it, since the window
    // draws one chart.
    focus_pane(&mut win, NodeActivity::Grid);
    assert_eq!(win.app.focused_canvas_pane(), Some(NodeActivity::Grid));
    assert!(
        matches!(win.app.canvas_holds(), CanvasHolds::Dashboard { .. }),
        "a press in the grid's pane moved the canvas off the chart's page"
    );
    win.press("cmd-alt-g");
    assert_eq!(win.answered, [SHOW_GRID]);
    assert_eq!(
        panes_showing(&win),
        [NodeActivity::Chart, NodeActivity::Grid]
    );
    win.press("cmd-alt-c");
    assert_eq!(
        panes_showing(&win),
        [NodeActivity::Chart, NodeActivity::Grid]
    );
    assert_eq!(win.app.focused_canvas_pane(), Some(NodeActivity::Chart));

    // With the chart's pane in focus, Grid is the table's grid, alone.
    win.press("cmd-alt-g");
    assert_eq!(panes_showing(&win), [NodeActivity::Grid]);
    assert_eq!(win.app.canvas_holds().view(), Some(NodeView::Grid));

    // …and Chart from there brings the chart's page back, split.
    win.press("cmd-alt-c");
    assert_eq!(
        panes_showing(&win),
        [NodeActivity::Chart, NodeActivity::Grid]
    );
    assert_eq!(win.app.focused_canvas_pane(), Some(NodeActivity::Chart));
}

#[test]
fn split_again_closes_the_pane_without_focus() {
    let mut win = scenes::data_file();
    open_split(&mut win);
    // The chart has focus, so the grid's pane closes.
    win.press("cmd-\\");
    assert_eq!(win.answered, [SPLIT_CANVAS]);
    assert_eq!(win.app.split_partner(), None);
    assert!(
        win.app.rows_beneath(),
        "the rows went back beneath the chart"
    );

    // Split again, give the grid focus, and the chart's pane closes.
    win.press("cmd-\\");
    assert_eq!(
        panes_showing(&win),
        [NodeActivity::Chart, NodeActivity::Grid]
    );
    focus_pane(&mut win, NodeActivity::Grid);
    win.press("cmd-\\");
    assert_eq!(panes_showing(&win), [NodeActivity::Grid]);
    assert_eq!(win.app.canvas_holds().view(), Some(NodeView::Grid));
}

/// Over the graph a split has nothing to pair, so Split is greyed with its
/// sentence: the key is refused, saying why, and the canvas stays as it was.
#[test]
fn split_over_the_graph_is_refused_and_says_why() {
    let mut win = scenes::data_file();
    assert!(
        win.graph_to_canvas(),
        "the graph could not be put on the canvas"
    );
    assert_eq!(
        win.app.availability_of(SPLIT_CANVAS),
        Some(Availability::Missing(
            brightfield_shell::window::SPLIT_NEEDS.to_owned()
        )),
        "Split is not greyed with its sentence over the graph"
    );
    let before = win.app.canvas_holds().clone();
    win.press("cmd-\\");
    assert!(
        win.answered.is_empty(),
        "a refused Split was answered: {:?}",
        win.answered
    );
    assert_eq!(win.app.canvas_holds(), &before);
    assert!(
        win.drawn
            .iter()
            .any(|(_, text)| text == brightfield_shell::window::SPLIT_NEEDS),
        "no toast said why the split was not made"
    );
}

#[test]
fn the_menus_split_over_the_graph_says_why_as_the_key_does() {
    let mut win = scenes::data_file();
    assert!(
        win.graph_to_canvas(),
        "the graph could not be put on the canvas"
    );
    let before = win.app.canvas_holds().clone();
    win.choose(SPLIT_CANVAS);
    assert_eq!(win.app.canvas_holds(), &before);
    assert_eq!(
        win.app.menu_said(),
        Some(brightfield_shell::window::SPLIT_NEEDS)
    );
}
