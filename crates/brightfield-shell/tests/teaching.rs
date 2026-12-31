//! After a command is chosen with the pointer (ribbon, menu, switcher, toolbar
//! or inspector), the status band names the command and the key that runs it in
//! the current dispatch context for [`TEACH_FOR`] seconds. Running the same
//! command by its key teaches nothing; a command with no key in the current
//! dispatch context teaches nothing; and a later mouse use replaces the
//! message.

use crate::support::scenes;

use std::time::{Duration, Instant};

use brightfield_keys::{keys_label, BindingContext, KeyPlatform};
use brightfield_shell::menu_bar::MenuHost;
use brightfield_shell::window::TEACH_FOR;
use brightfield_workbench::arrangement::STATUS_BAND;
use scenes::Window;

/// A data-file window with the Grid focused and its cursor on a cell, reached
/// without clicking any command that would already seed a teaching message.
fn grid_cell_scene() -> Window {
    let mut win = scenes::data_file();
    // Open the ribbon and ensure Grid view by keyboard so no pointer command is
    // taught yet, then click a data cell to place the grid's cursor.
    if win.app.ribbon().collapsed {
        win.press("alt-r");
    }
    win.press("cmd-alt-g");
    scenes::hold_keys(&mut win, BindingContext::Grid, "filter-rows-at-cursor");
    assert!(
        win.app.chart_doc().grid_cursor_on_cell(),
        "expected grid cursor on a cell"
    );
    assert_eq!(
        win.app.dispatch_context(),
        brightfield_keys::DispatchContext::GridFocused,
        "expected GridFocused dispatch context"
    );
    assert_eq!(
        win.app.teaching(),
        None,
        "clicking a cell to focus the grid must not teach a command"
    );
    win
}

/// Where the last frame drew `longname` on the ribbon's command row.
fn ribbon_command(win: &Window, longname: &str) -> egui::Rect {
    win.app
        .ribbon_command_rects()
        .iter()
        .find(|(name, _)| *name == longname)
        .map(|(_, rect)| *rect)
        .unwrap_or_else(|| {
            panic!(
                "the ribbon drew no {longname:?} command; drew {:?}",
                win.app
                    .ribbon_command_rects()
                    .iter()
                    .map(|(n, _)| *n)
                    .collect::<Vec<_>>()
            )
        })
}

/// The text galleys painted inside `STATUS_BAND` on the last frame, sorted
/// left-to-right.
fn status_band_texts(win: &Window) -> (egui::Rect, Vec<(egui::Rect, String)>) {
    let band = win
        .app
        .region_rect(STATUS_BAND)
        .expect("the status band drew");
    let mut inside: Vec<(egui::Rect, String)> = win
        .drawn
        .iter()
        .filter(|(rect, _)| band.contains(rect.center()))
        .cloned()
        .collect();
    inside.sort_by(|a, b| a.0.left().total_cmp(&b.0.left()));
    (band, inside)
}

/// Reconstruct the teaching sentence painted by `meridian_egui::teaching_message`
/// inside the status band (its three galleys: command, `" · next time, press"`,
/// and the keycap), returning `None` when no teaching copy is drawn.
fn status_band_teaching_sentence(win: &Window) -> Option<String> {
    let (_, inside) = status_band_texts(win);
    let copy_at = inside
        .iter()
        .position(|(_, text)| text == " \u{b7} next time, press")?;
    let command = inside.get(copy_at.checked_sub(1)?)?;
    let key = inside.get(copy_at + 1)?;
    Some(format!("{}{} {}", command.1, inside[copy_at].1, key.1))
}

#[test]
fn after_filter_rows_is_clicked_the_status_band_says_next_time_press_w() {
    let mut win = grid_cell_scene();
    let filter_rect = ribbon_command(&win, "filter-rows-at-cursor");
    win.click(filter_rect.center());

    assert_eq!(
        win.app.teaching(),
        Some(("Filter rows".to_string(), "W".to_string()))
    );
    assert_eq!(
        status_band_teaching_sentence(&win).as_deref(),
        Some("Filter rows \u{b7} next time, press W")
    );
}

#[test]
fn the_same_command_by_its_key_teaches_nothing() {
    let mut win = grid_cell_scene();
    win.press("w");
    assert!(
        win.answered.contains(&"filter-rows-at-cursor"),
        "expected W to perform filter-rows-at-cursor; answered {:?}",
        win.answered
    );
    assert_eq!(win.app.teaching(), None);
    assert_eq!(status_band_teaching_sentence(&win), None);
}

#[test]
fn the_message_goes_after_four_seconds() {
    assert_eq!(
        TEACH_FOR,
        Duration::from_secs_f64(meridian_egui::notify::DEFAULT_TOAST_SECONDS),
        "TEACH_FOR must match the design system's default toast lifetime"
    );

    let mut win = grid_cell_scene();
    let t0 = Instant::now();
    win.app.set_clock(t0);

    let filter_rect = ribbon_command(&win, "filter-rows-at-cursor");
    win.click(filter_rect.center());
    assert_eq!(
        win.app.teaching(),
        Some(("Filter rows".to_string(), "W".to_string()))
    );
    assert_eq!(
        status_band_teaching_sentence(&win).as_deref(),
        Some("Filter rows \u{b7} next time, press W")
    );

    // Still up just before four seconds.
    win.app.set_clock(t0 + Duration::from_millis(3900));
    win.settle();
    assert_eq!(
        win.app.teaching(),
        Some(("Filter rows".to_string(), "W".to_string()))
    );
    assert_eq!(
        status_band_teaching_sentence(&win).as_deref(),
        Some("Filter rows \u{b7} next time, press W")
    );

    // Gone once four seconds have elapsed.
    win.app.set_clock(t0 + TEACH_FOR);
    win.settle();
    assert_eq!(win.app.teaching(), None);
    assert_eq!(status_band_teaching_sentence(&win), None);
}

#[test]
fn a_command_with_no_key_teaches_nothing() {
    // On a data file's chart over its rows, with the Grid focused, `zoom-in` is available
    // (the chart is live), and its Workspace binding (`=`) does not fire while
    // `dispatch_context()` is `GridFocused`.
    let mut win = scenes::data_file();
    win.press("cmd-alt-c");
    scenes::hold_keys(&mut win, BindingContext::Grid, "filter-rows-at-cursor");
    assert_eq!(
        win.app.dispatch_context(),
        brightfield_keys::DispatchContext::GridFocused
    );
    assert_eq!(win.app.teaching(), None);

    win.choose("zoom-in");
    assert!(
        win.applied.contains(&"zoom-in"),
        "expected zoom-in to run from the menu; applied {:?}",
        win.applied
    );
    assert_eq!(
        win.app.teaching(),
        None,
        "a command whose binding does not fire in the current dispatch context teaches nothing"
    );
    assert_eq!(status_band_teaching_sentence(&win), None);
}

#[test]
fn the_next_mouse_use_replaces_the_message() {
    let mut win = grid_cell_scene();
    let t0 = Instant::now();
    win.app.set_clock(t0);

    let filter_rect = ribbon_command(&win, "filter-rows-at-cursor");
    win.click(filter_rect.center());
    assert_eq!(
        win.app.teaching(),
        Some(("Filter rows".to_string(), "W".to_string()))
    );

    // Leave the filter form by Escape (keyboard, teaches nothing), then click
    // Sort rows on the ribbon two seconds later.
    win.app.set_clock(t0 + Duration::from_secs(2));
    win.press("escape");
    let sort_rect = ribbon_command(&win, "sort-rows-at-cursor");
    win.click(sort_rect.center());
    assert_eq!(
        win.app.teaching(),
        Some(("Sort rows".to_string(), "O".to_string()))
    );
    assert_eq!(
        status_band_teaching_sentence(&win).as_deref(),
        Some("Sort rows \u{b7} next time, press O")
    );

    // The replacement reset the four-second window: still visible at t0 + 5s,
    // gone at t0 + 6s.
    win.app.set_clock(t0 + Duration::from_secs(5));
    win.settle();
    assert_eq!(
        win.app.teaching(),
        Some(("Sort rows".to_string(), "O".to_string()))
    );
    win.app.set_clock(t0 + Duration::from_secs(6));
    win.settle();
    assert_eq!(win.app.teaching(), None);
}

#[test]
fn a_command_chosen_from_a_menu_teaches_its_key() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-c");
    assert_eq!(
        win.app.dispatch_context(),
        brightfield_keys::DispatchContext::CanvasFocused
    );
    win.choose("zoom-in");
    assert!(
        win.applied.contains(&"zoom-in"),
        "expected zoom-in to apply; applied {:?}",
        win.applied
    );
    let key = keys_label("=", KeyPlatform::host());
    assert_eq!(
        win.app.teaching(),
        Some(("Zoom in".to_string(), key.clone()))
    );
    assert_eq!(
        status_band_teaching_sentence(&win).as_deref(),
        Some(format!("Zoom in \u{b7} next time, press {key}").as_str())
    );
}

#[test]
fn a_command_chosen_from_the_mark_menu_teaches_its_key() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-c");
    win.app.set_menu_host(MenuHost::Mark);
    win.settle();
    let mark = win.app.mark_rect().expect("the title band drew the mark");
    win.click(mark.center());
    let view = win
        .app
        .mark_menu_drawn()
        .iter()
        .find(|row| row.menu == "View" && row.longname.is_none())
        .expect("View menu title")
        .rect;
    win.click(view.center());
    let zoom = win
        .app
        .mark_menu_drawn()
        .iter()
        .find(|row| row.menu == "View" && row.longname == Some("zoom-in"))
        .expect("Zoom in menu row")
        .rect;
    win.click(zoom.center());

    let key = keys_label("=", KeyPlatform::host());
    assert_eq!(
        win.app.teaching(),
        Some(("Zoom in".to_string(), key.clone()))
    );
    assert_eq!(
        status_band_teaching_sentence(&win).as_deref(),
        Some(format!("Zoom in \u{b7} next time, press {key}").as_str())
    );
}

#[test]
fn a_refused_run_teaches_nothing() {
    let spec = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/protocol/edgar_gleif/arcform.yaml");
    let inputs = brightfield_shell::protocol::load_protocol_offline(
        spec.to_str().expect("utf-8 fixture path"),
    )
    .expect("load offline protocol");
    let boot = brightfield_shell::window::Boot::protocol(
        inputs,
        brightfield_protocol::layout::Flow::Vertical,
        None,
    );
    let mut win = Window::open_with_runner(boot, None);

    // Click Run in the title band with no runner configured: the run is
    // refused and must not advertise its key in the status band.
    let run = win.app.run_control_rect().expect("the title band drew Run");
    win.click(run.center());
    assert_eq!(win.app.teaching(), None);
    assert_eq!(status_band_teaching_sentence(&win), None);

    // The menu route through `apply` also refuses and teaches nothing.
    win.choose("run-protocol");
    assert_eq!(win.applied, Vec::<&str>::new());
    assert_eq!(win.app.teaching(), None);
}

#[test]
fn clicking_add_sources_over_a_one_table_grid_or_canvas_teaches_shift_a() {
    let key = keys_label("shift-a", KeyPlatform::host());
    let expected_sentence = format!("Add sources \u{b7} next time, press {key}");

    // One-table grid: `with_nulls.csv` has no map backdrop table, so the
    // Protocol holds a single table and Shift+A opens the sources browser.
    // Clicking Add sources on the Connect tab shows its reminder even though
    // the click opens the SourcesBrowser overlay.
    let mut grid = scenes::data_file_with_nulls();
    grid.app.set_clock(Instant::now());
    if grid.app.ribbon().collapsed {
        grid.press("alt-r");
    }
    grid.press("cmd-alt-g");
    scenes::hold_keys(&mut grid, BindingContext::Grid, "filter-rows-at-cursor");
    grid.press("alt-c");
    assert_eq!(
        grid.app.dispatch_context(),
        brightfield_keys::DispatchContext::GridFocused
    );
    assert!(
        grid.app.add_sources_takes_the_key(),
        "expected one-table grid to give Shift+A to Add sources"
    );
    assert_eq!(grid.app.teaching(), None);
    let add_sources = ribbon_command(&grid, "open-sources-browser");
    grid.click(add_sources.center());
    assert_eq!(grid.app.open_overlay(), Some("sources-browser"));
    assert_eq!(
        grid.app.teaching(),
        Some(("Add sources".to_string(), key.clone()))
    );
    assert_eq!(
        status_band_teaching_sentence(&grid).as_deref(),
        Some(expected_sentence.as_str())
    );

    // One-table canvas: Shift+A opens the sources browser here too.
    let mut canvas = scenes::data_file_with_nulls();
    canvas.app.set_clock(Instant::now());
    if canvas.app.ribbon().collapsed {
        canvas.press("alt-r");
    }
    canvas.press("cmd-alt-c");
    canvas.press("alt-c");
    assert_eq!(
        canvas.app.dispatch_context(),
        brightfield_keys::DispatchContext::CanvasFocused
    );
    assert!(canvas.app.add_sources_takes_the_key());
    assert_eq!(canvas.app.teaching(), None);
    let add_sources = ribbon_command(&canvas, "open-sources-browser");
    canvas.click(add_sources.center());
    assert_eq!(canvas.app.open_overlay(), Some("sources-browser"));
    assert_eq!(
        canvas.app.teaching(),
        Some(("Add sources".to_string(), key.clone()))
    );
    assert_eq!(
        status_band_teaching_sentence(&canvas).as_deref(),
        Some(expected_sentence.as_str())
    );
}

#[test]
fn clicking_add_sources_over_two_tables_teaches_nothing() {
    // Two-table model pane: Shift+A is Add join's, not Add sources'.
    let mut model = scenes::own_files();
    model.app.set_clock(Instant::now());
    if model.app.ribbon().collapsed {
        model.press("alt-r");
    }
    model.press("alt-c");
    assert!(model.app.model_pane().is_some());
    assert!(!model.app.add_sources_takes_the_key());
    assert_eq!(model.app.teaching(), None);
    let add_sources = ribbon_command(&model, "open-sources-browser");
    model.click(add_sources.center());
    assert_eq!(model.app.open_overlay(), Some("sources-browser"));
    assert_eq!(model.app.teaching(), None);
    assert_eq!(status_band_teaching_sentence(&model), None);

    // Two-table grid: Shift+A is Append rows', not Add sources'.
    let mut grid = scenes::own_files();
    grid.app.set_clock(Instant::now());
    let dataset = grid
        .app
        .model_pane_mut()
        .and_then(|pane| pane.layout().cards.first().map(|card| card.dataset.clone()))
        .expect("the model lists a table");
    let ctx = grid.ctx.clone();
    assert!(grid.app.open_model_in_grid(
        &ctx,
        &brightfield_render::model_scene::Selection::Dataset(dataset)
    ));
    grid.settle();
    assert!(grid.app.is_model_behind_grid());
    if grid.app.ribbon().collapsed {
        grid.press("alt-r");
    }
    scenes::hold_keys(&mut grid, BindingContext::Grid, "filter-rows-at-cursor");
    grid.press("alt-c");
    assert_eq!(
        grid.app.dispatch_context(),
        brightfield_keys::DispatchContext::GridFocused
    );
    assert!(!grid.app.add_sources_takes_the_key());
    assert_eq!(grid.app.teaching(), None);
    let add_sources = ribbon_command(&grid, "open-sources-browser");
    grid.click(add_sources.center());
    assert_eq!(grid.app.open_overlay(), Some("sources-browser"));
    assert_eq!(grid.app.teaching(), None);
    assert_eq!(status_band_teaching_sentence(&grid), None);
}
