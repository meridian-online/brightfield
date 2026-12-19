//! **New chart is a visible button**: the canvas pane header carries a
//! `+ New chart` button beside its switcher, and a `+ new chart` chip sits on
//! its own row under the spine's head, wherever `new-chart` can act.
//! Each takes the verb ⌥⌘N takes and opens the suggestion four-square over
//! the table in focus; each goes once the four-square is on the canvas, and
//! neither is drawn where New chart is greyed.

use crate::support::scenes;

use brightfield_keys::activity::NEW_CHART;
use brightfield_shell::window::{CanvasHolds, NEW_CHART_LABEL};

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
    assert!(
        drew(&win, "+ New chart"),
        "the button's words were not drawn"
    );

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
fn the_spine_head_carries_a_new_chart_chip() {
    let mut win = scenes::data_file();
    let table = win.app.protocol_model().table().cloned().expect("a table");
    win.press("cmd-alt-g");
    win.expand_spine();
    win.settle();
    let chip = win
        .app
        .new_chart_chip()
        .expect("the spine's head drew no New chart chip");
    let head = &win.app.spine_rows()[0];
    let graph = head.chip.expect("the spine's head drew no graph chip");
    // On its own row under the head, so the caption keeps its step count.
    assert!(
        chip.top() >= head.rect.bottom() - 0.5,
        "the chip {chip:?} is not under the head row {:?}",
        head.rect
    );
    assert!(
        head.name_rect.right() <= graph.rect.left(),
        "the caption {:?} runs under the graph chip {:?}",
        head.name_rect,
        graph.rect
    );
    // And above the first spine row.
    if let Some(first) = win.app.spine_rows().get(1) {
        assert!(chip.bottom() <= first.rect.top() + 0.5);
    }
    assert!(drew(&win, "+ new chart"));

    win.click(chip.center());
    assert_eq!(win.applied, [NEW_CHART], "{}", win.said());
    assert_eq!(win.app.canvas_holds(), &CanvasHolds::Draft { table });
    assert!(win.app.new_chart_chip().is_none());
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
    assert!(win.app.new_chart_chip().is_none());
}

/// Whether the last frame drew `text` anywhere.
fn drew(win: &scenes::Window, text: &str) -> bool {
    win.drawn.iter().any(|(_, said)| said == text)
}
