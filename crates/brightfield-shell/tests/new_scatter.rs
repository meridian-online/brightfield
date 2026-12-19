//! **A new scatter of two measures starts plain and is called by its own name.**
//!
//! Two measures that are not a coordinate pair are no map, so a scatter picked
//! from the suggestion four-square starts with `regions: off`, drawing its dots
//! and no outlines, and keeps the switch that turns them on. Its pane and the
//! Outline's heading name the chart by the name it would be saved under, and
//! not `Map`, which is the name of a point map's pane.
//!
//! The table is `airport_altitudes.csv`: an airport's name, its altitude and its
//! latitude, eighty rows, which is past the fewest rows a plot finds regions
//! over, so regions would draw were they on.

use crate::support::scenes;

use brightfield_shell::four_square::{self, Cell};
use brightfield_spec::ast::SpecValue;
use brightfield_spec::layout::collect_plot_nodes;
use brightfield_workbench::channel::ShelfChannel;

/// A window over the altitudes, with a draft open over its table and the
/// four-square's scatter picked. Answers the window and the draft's name.
fn picked_scatter() -> (scenes::Window, String) {
    let mut win = scenes::data_file_of("altitudes", "airport_altitudes.csv");
    if win.app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
        win.app.open_queue().ask_verb("show-chart");
        win.settle();
    }
    let table = win
        .app
        .protocol_model()
        .table()
        .cloned()
        .expect("the data file holds a table");
    let ctx = win.ctx.clone();
    assert!(
        win.app.open_draft(&ctx, &table),
        "no draft opened over {table}: {}",
        win.said()
    );
    win.settle();
    let cells = {
        let model = win.app.protocol_model();
        let source = model.source().expect("the data file has a Protocol");
        let label = model
            .table_label()
            .expect("the held table has a label")
            .to_string();
        four_square::suggestions(&source.profiles, &label, &source.data, Some(&source.dir))
    };
    let at = cells
        .iter()
        .position(|c| matches!(c, Cell::Chart { kind, .. } if kind.as_str() == "scatter"))
        .unwrap_or_else(|| panic!("the altitudes suggest no scatter: {cells:?}"));
    assert!(win.app.pick_suggestion(&ctx, at), "the pick was refused");
    win.settle();
    let name = win.app.draft().expect("the draft is held").name.clone();
    assert!(
        name.ends_with("_scatter"),
        "the pick did not make a scatter draft: {name}"
    );
    (win, name)
}

/// The `regions` key the live spec holds on the hero's plot.
fn hero_regions(win: &scenes::Window) -> Option<SpecValue> {
    let doc = win.app.chart_doc();
    let path = &doc.composed.plots[0].path;
    let live = doc.live_dashboard().expect("the draft is live");
    collect_plot_nodes(live.spec())
        .into_iter()
        .find(|(p, _)| p == path)
        .and_then(|(_, node)| node.attributes.get("regions").cloned())
}

/// The text the last frame drew inside `rect`.
fn text_in(win: &scenes::Window, rect: egui::Rect) -> Vec<String> {
    win.drawn
        .iter()
        .filter(|(r, _)| rect.contains_rect(*r) || rect.intersects(*r))
        .map(|(_, t)| t.clone())
        .collect()
}

#[test]
fn a_new_scatter_of_two_measures_starts_with_its_regions_off() {
    let (mut win, _) = picked_scatter();
    assert_eq!(
        hero_regions(&win),
        Some(SpecValue::String("off".to_string())),
        "the new scatter does not say `regions: off`"
    );
    // Give the region worker the time it would take to answer, were it asked.
    for _ in 0..20 {
        win.settle();
    }
    let doc = win.app.chart_doc();
    let live = doc.live_dashboard().expect("the draft is live");
    assert!(
        live.regions()
            .drawn_on(&doc.composed.plots[0])
            .is_none_or(|r| r.regions.is_empty()),
        "the new scatter draws region outlines over its dots"
    );
    assert!(
        !doc.regions_switches.is_empty(),
        "the new scatter has no regions switch to turn its regions on"
    );
}

#[test]
fn a_new_scatter_is_headed_by_its_own_name_and_not_map() {
    let (mut win, name) = picked_scatter();
    let pane = win
        .app
        .canvas_panes()
        .pane("map")
        .expect("the canvas drew the hero pane");
    let header = text_in(&win, pane.header).join(" ");
    assert!(
        header.contains(&name),
        "the scatter's pane is not headed by its name {name:?}: {header:?}"
    );
    assert!(
        !header.contains("Map"),
        "the scatter's pane is called a map: {header:?}"
    );

    // The Outline's list on x is headed with the same name.
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 1200.0));
    win.settle();
    win.expand_spine();
    let cell = win.app.shelf_drawn().expect("the band drew").cells[ShelfChannel::X.index()];
    win.click(cell.center());
    win.settle();
    let heading = win
        .drawn
        .iter()
        .map(|(_, t)| t.as_str())
        .find(|t| t.starts_with("OUTLINE"))
        .unwrap_or_else(|| panic!("no Outline heading was drawn: {}", win.said()))
        .to_string();
    assert!(
        heading.ends_with(&format!("x axis of {name}")),
        "the Outline is not headed with the scatter's name {name:?}: {heading:?}"
    );
    assert!(
        !heading.contains("Map"),
        "the Outline calls the scatter a map: {heading:?}"
    );
}
