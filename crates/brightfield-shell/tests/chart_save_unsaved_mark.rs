//! **A tile's scale switch marks the window title unsaved; the view-only
//! `count · share` normalise toggle leaves it clean.**
//!
//! A scale switch rewrites the live spec, records a pending edit, and rebuilds
//! the page while the file on disk keeps the spec it had. The window says so
//! by appending [`UNSAVED_MARK`] to [`MeridianApp::title`], and the assertions
//! here read that title: the sentence a reader sees, rather than the flag
//! behind it. The `count · share` normalise toggle is a view-only interaction
//! toggle that updates the rendered view without recording an unsaved edit.
//!
//! # What is covered and what is not
//!
//! Covered: the scale switch marking the title, through the real gesture and
//! through the document's own entry point; the view-only normalise toggle
//! changing the displayed reading while leaving the title unmarked; a refused
//! switch leaving it unmarked, on both refusals that leave the previous page
//! standing; a file opened, a brush swept, a focus moved and a pick of the
//! state already showing leaving it unmarked; and a second file opened after
//! an edit starting clean. Not covered: Save clearing the mark, which
//! `tests/chart_save_writes_chart.rs` holds.

use crate::support::harness::housing;
use brightfield_protocol::layout::Flow;
use brightfield_shell::app::{GridLayout, CHART};
use brightfield_shell::design::Mode;
use brightfield_shell::editor::EDITOR;
use brightfield_shell::window::{Boot, MeridianApp, UNSAVED_MARK};
use brightfield_spec::layout::{PlotAxis, ScaleType, StackOffset};
use brightfield_workbench::PaneKey;

fn housing_boot() -> Boot {
    let path = housing();
    let chosen = path.to_str().expect("utf-8 fixture path");
    Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()))
}

fn no_coord_housing_boot(name: &str) -> (std::path::PathBuf, Boot) {
    let dir = scratch_dir(name);
    let raw = std::fs::read_to_string(housing()).expect("housing csv reads");
    let mut lines = raw.lines();
    let header: Vec<&str> = lines
        .next()
        .expect("header")
        .split(',')
        .map(str::trim)
        .collect();
    let idx = |col: &str| header.iter().position(|c| *c == col).expect("column");
    let order = [
        idx("population"),
        idx("median_income"),
        idx("house_age"),
        idx("avg_rooms"),
        idx("avg_bedrooms"),
        idx("avg_occupancy"),
        idx("median_house_value"),
    ];
    let mut out = String::new();
    let row_fmt = |cols: &[&str], buf: &mut String| {
        for (k, &i) in order.iter().enumerate() {
            if k > 0 {
                buf.push(',');
            }
            buf.push_str(cols[i].trim());
        }
        buf.push('\n');
    };
    row_fmt(&header, &mut out);
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split(',').collect();
        row_fmt(&cols, &mut out);
    }
    let data = dir.join("california_housing_sample.csv");
    std::fs::write(&data, out).expect("write hero fixture");
    let boot = Boot::data_file(data.to_str().expect("utf-8 path")).expect("open hero fixture");
    (dir, boot)
}

/// The authored grouped histogram, the only shape that draws a normalise
/// control — see `tests/tile_normalise_switch.rs`.
fn grouped_boot() -> Boot {
    let spec = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/rect-bin-count-grouped-shares.yaml");
    Boot::open(
        spec.to_str().expect("utf-8 example path"),
        Flow::Vertical,
        None,
    )
    .expect("the example opens")
}

/// A scratch directory for a fixture that has to be written, unique to this
/// process and this call.
fn scratch_dir(name: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let dir = std::env::temp_dir().join(format!(
        "bf-chart-save-mark-{name}-{}-{nanos}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temp directory for the fixture");
    dir
}

/// A window that keeps its own `egui::Context` for its whole life, because a
/// click is resolved against the widget id a *previous* frame registered —
/// the harness `tests/tile_scale_switch.rs` uses, over this file's assertions.
struct Live {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
    /// Every title the window has asked the OS window to take, in order.
    titles: Vec<String>,
}

impl Live {
    fn open(boot: Boot) -> Self {
        let size = boot.window_size();
        Self {
            app: MeridianApp::headless(boot, Mode::Light),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size.0, size.1)),
            titles: Vec::new(),
        }
    }

    fn run(&mut self, frames: Vec<Vec<egui::Event>>) {
        for events in frames {
            let raw = egui::RawInput {
                screen_rect: Some(self.screen),
                events,
                ..Default::default()
            };
            let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
            for viewport in out.viewport_output.values() {
                for command in &viewport.commands {
                    if let egui::ViewportCommand::Title(title) = command {
                        self.titles.push(title.clone());
                    }
                }
            }
        }
    }

    fn settle(&mut self) {
        self.run(vec![Vec::new(), Vec::new(), Vec::new()]);
    }

    fn show_chart(&mut self) {
        if self.app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
            self.app.open_queue().ask_verb("show-chart");
            self.settle();
        }
    }

    /// Press and release the primary button over `pos`, as five frames.
    fn click(&mut self, pos: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        self.run(vec![
            vec![egui::Event::PointerMoved(pos)],
            vec![egui::Event::PointerMoved(pos), button(true)],
            vec![egui::Event::PointerMoved(pos), button(false)],
            Vec::new(),
            Vec::new(),
        ]);
    }

    /// Put the grid in its columns layout, the one where each histogram tile
    /// is on screen with its switch — untransposed the tiles are composed
    /// outside the hero pane's clip and a click has nothing to land on. See
    /// `Live::transpose` in `tests/tile_scale_switch.rs`.
    fn transpose(&mut self) {
        let at = self
            .app
            .chart_doc()
            .grid_layout_switch
            .as_ref()
            .expect("the grid pane's header band drew a layout switch")
            .states
            .iter()
            .find(|(state, _)| *state == GridLayout::Charts)
            .expect("the switch offers a columns state")
            .1
            .center();
        self.click(at);
        self.settle();
        assert_eq!(
            self.app.grid_layout(),
            GridLayout::Charts,
            "the click at {at:?} did not throw the switch"
        );
    }

    /// Throw the scale switch on `column`'s tile to `kind`.
    fn switch_to(&mut self, column: &str, kind: ScaleType) {
        let drawn = self.app.chart_doc().scale_switches.clone();
        let switch = drawn
            .iter()
            .find(|s| s.column == column)
            .unwrap_or_else(|| panic!("no scale switch for {column:?}"));
        let at = switch
            .states
            .iter()
            .find(|(state, _)| *state == kind)
            .unwrap_or_else(|| panic!("{column}'s switch offers no {kind:?}"))
            .1
            .center();
        self.click(at);
    }

    /// Throw the normalise control to `offset`.
    fn normalise_to(&mut self, offset: StackOffset) {
        let control = self
            .app
            .chart_doc()
            .normalise_switches
            .first()
            .cloned()
            .expect("the grouped plot draws a normalise control");
        let at = control
            .states
            .iter()
            .find(|(state, _)| *state == offset)
            .unwrap_or_else(|| panic!("the control offers no {offset:?}"))
            .1
            .center();
        self.click(at);
    }

    /// Sweep a brush across plot `plot` and release.
    fn brush(&mut self, plot: usize, from: f32, to: f32) {
        let rect = self.app.composed_plot_rects()[plot];
        let at = |f: f32| egui::pos2(rect.left() + rect.width() * f, rect.center().y);
        let (start, end) = (at(from), at(to));
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        self.run(vec![
            vec![egui::Event::PointerMoved(start)],
            vec![egui::Event::PointerMoved(start), button(start, true)],
            vec![egui::Event::PointerMoved(end)],
            vec![egui::Event::PointerMoved(end), button(end, false)],
            Vec::new(),
            Vec::new(),
        ]);
    }

    /// Open the housing file again in the same window, as the front door's
    /// picker does.
    fn open_again(&mut self) {
        let path = housing();
        let ctx = self.ctx.clone();
        self.app
            .open_data_file(&ctx, path.to_str().expect("utf-8 fixture path"));
        self.settle();
    }

    /// The plot the tile for `column` draws on.
    fn plot_of(&self, column: &str) -> usize {
        self.app
            .chart_doc()
            .scale_switches
            .iter()
            .find(|s| s.column == column)
            .unwrap_or_else(|| panic!("no scale switch for {column:?}"))
            .plot
    }
}

/// What a marked title looks like beside its unmarked self.
fn marked(title: &str) -> String {
    format!("{title} {UNSAVED_MARK}")
}

/// The unmarked title of a freshly opened window, asserted unmarked so the
/// comparison after a switch is against a title that could have been marked.
fn clean_title(live: &Live) -> String {
    let title = live.app.title();
    assert!(
        !UNSAVED_MARK.is_empty() && !title.contains(UNSAVED_MARK),
        "a window with no edit is titled {title:?}, which already carries the mark"
    );
    title
}

/// **AC1, through the gesture.** Throwing a tile's scale switch marks the
/// title, and the mark is the constant after the subject the title had.
#[test]
fn throwing_a_tiles_scale_switch_marks_the_title() {
    let (dir, boot) = no_coord_housing_boot("marks-title");
    let mut live = Live::open(boot);
    live.settle();
    live.show_chart();
    let before = clean_title(&live);

    live.switch_to("population", ScaleType::Log);

    assert_eq!(
        live.app.title(),
        marked(&before),
        "the switch changed the chart and the title says nothing"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// **The OS window's title follows the mark.** The top bar reads the title
/// each frame; the OS title is pushed, and a switch is thrown after every
/// opener that pushes one, so the window has to push it again itself.
#[test]
fn throwing_a_switch_re_titles_the_os_window() {
    let (dir, boot) = no_coord_housing_boot("retitles-os");
    let mut live = Live::open(boot);
    live.settle();
    live.show_chart();
    let before = clean_title(&live);
    live.titles.clear();

    live.switch_to("population", ScaleType::Log);

    assert_eq!(
        live.titles.last(),
        Some(&marked(&before)),
        "the OS window was asked for {:?} and the mark never reached it",
        live.titles
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// **AC1, on the y axis.** The generated tiles bin their x axis, so no click
/// reaches a `yScale` write; the document's own entry point is the one the
/// control calls, and it takes the axis.
#[test]
fn a_y_scale_write_marks_the_title() {
    let mut live = Live::open(housing_boot());
    live.settle();
    live.show_chart();
    let before = clean_title(&live);
    let plot = live.plot_of("population");

    let thrown = live
        .app
        .chart_doc_mut()
        .set_plot_scale(plot, PlotAxis::Y, ScaleType::Log);

    assert!(
        thrown,
        "the y scale write was refused: {:?}",
        live.app.chart_doc().chart_fault()
    );
    assert_eq!(live.app.title(), marked(&before));
}

/// **AC2.** Throwing the `count · share` normalise control is a view-only
/// interaction toggle: it updates the rendered stack offset without marking
/// the window title unsaved or recording pending edits.
#[test]
fn throwing_the_normalise_control_leaves_the_title_unmarked() {
    let mut live = Live::open(grouped_boot());
    live.settle();
    let before = clean_title(&live);

    live.normalise_to(StackOffset::Normalize);
    assert_eq!(
        live.app.title(),
        before,
        "a pick of the reading already showing marked the title"
    );

    live.normalise_to(StackOffset::None);
    assert_eq!(
        live.app.chart_doc().normalise_switches[0].active,
        StackOffset::None,
        "clicking count must switch the displayed reading to count"
    );
    assert_eq!(
        live.app.title(),
        before,
        "toggling count · share must not mark a view-only toggle as an unsaved edit"
    );
    assert!(
        !live.app.chart_doc().has_unsaved_work(),
        "toggling count · share must not record unsaved work"
    );

    live.normalise_to(StackOffset::Normalize);
    assert_eq!(
        live.app.chart_doc().normalise_switches[0].active,
        StackOffset::Normalize,
        "clicking share must switch the displayed reading back to share"
    );
    assert_eq!(
        live.app.title(),
        before,
        "toggling back to share must keep the title unmarked"
    );
}

/// **AC3, the two refusals that leave the previous page standing.** A plot the
/// page does not have, and a rebuild the engine refuses: the second is the one
/// where the spec edit was accepted and changed the spec, so the mark has to
/// wait for the rebuild rather than follow the edit.
#[test]
fn a_switch_the_chart_refuses_leaves_the_title_unmarked() {
    // A plot index off the end of the page.
    let mut live = Live::open(housing_boot());
    live.settle();
    let before = clean_title(&live);
    let off_the_end = live.app.chart_doc().composed.plots.len();
    assert!(!live
        .app
        .chart_doc_mut()
        .set_plot_scale(off_the_end, PlotAxis::X, ScaleType::Log));
    assert_eq!(
        live.app.title(),
        before,
        "a plot that is not there marked it"
    );

    // An authored spec whose data file is gone by the time the switch rebuilds.
    let dir = scratch_dir("engine-refusal");
    let data = dir.join("readings.csv");
    std::fs::write(&data, "v\n1\n2\n5\n9\n20\n40\n90\n200\n400\n900\n")
        .expect("the fixture writes");
    let spec = dir.join("readings.yaml");
    std::fs::write(
        &spec,
        "data:\n  rows:\n    file: readings.csv\nplot:\n  - mark: rectY\n    \
         data: { from: rows }\n    x: { bin: v }\n    y: { count: }\n    \
         fill: steelblue\nwidth: 640\nheight: 400\n",
    )
    .expect("the spec writes");
    let boot = Boot::open(
        spec.to_str().expect("utf-8 temp path"),
        Flow::Vertical,
        None,
    )
    .unwrap_or_else(|e| panic!("open {}: {e}", spec.display()));
    let mut live = Live::open(boot);
    live.settle();
    let before = clean_title(&live);

    std::fs::remove_file(&data).expect("the data file goes");
    let thrown = live
        .app
        .chart_doc_mut()
        .set_plot_scale(0, PlotAxis::X, ScaleType::Log);

    assert!(
        !thrown,
        "the rebuild over a missing file was not refused, so this test refuses nothing"
    );
    assert!(
        live.app.chart_doc().chart_fault().is_some(),
        "the refusal left no fault to show"
    );
    assert_eq!(
        live.app.title(),
        before,
        "the engine refused the switch and the title says the chart changed"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// **AC4.** A file opened with no chart change, a brush swept on a tile, and
/// focus moved between panes each leave the title unmarked.
#[test]
fn opening_brushing_and_moving_focus_leave_the_title_unmarked() {
    let mut live = Live::open(housing_boot());
    live.settle();
    live.transpose();
    let before = clean_title(&live);

    let plot = live
        .app
        .chart_doc()
        .tile_columns()
        .iter()
        .position(|c| c.column == "population")
        .expect("population tile");
    live.brush(plot, 0.2, 0.6);
    live.settle();
    assert!(
        live.app.chart_doc().selection_sql().is_some(),
        "the sweep committed no selection, so it is not a brush the title was asked about"
    );
    assert_eq!(live.app.title(), before, "a brush marked the title");

    // Read at each stop, not once at the end: a title that marked while the
    // editor held focus and cleared when the chart took it back would pass a
    // read taken after the second move.
    assert!(live.app.focus_pane(PaneKey::new(EDITOR)));
    live.settle();
    assert_eq!(
        live.app.title(),
        before,
        "moving focus to the editor pane marked the title"
    );
    assert!(live.app.focus_pane(PaneKey::new(CHART)));
    live.settle();
    assert_eq!(
        live.app.title(),
        before,
        "moving focus to the chart pane marked the title"
    );
}

/// **A write of the value the spec already holds is not an edit.** The switch
/// accepts the pick and rebuilds the page over the same spec, and a title that
/// marked on it would tell a reader they had something to lose when they had
/// not. The same entry point with a value the spec does not hold marks, so the
/// first half cannot pass by the mark never being set.
#[test]
fn writing_the_value_the_spec_already_holds_leaves_the_title_unmarked() {
    let dir = scratch_dir("same-value");
    std::fs::write(
        dir.join("readings.csv"),
        "v\n1\n2\n5\n9\n20\n40\n90\n200\n400\n900\n",
    )
    .expect("the fixture writes");
    let spec = dir.join("readings.yaml");
    std::fs::write(
        &spec,
        "data:\n  rows:\n    file: readings.csv\nplot:\n  - mark: rectY\n    \
         data: { from: rows }\n    x: { bin: v }\n    y: { count: }\n    \
         fill: steelblue\nxScale: log\nwidth: 640\nheight: 400\n",
    )
    .expect("the spec writes");
    let boot = Boot::open(
        spec.to_str().expect("utf-8 temp path"),
        Flow::Vertical,
        None,
    )
    .unwrap_or_else(|e| panic!("open {}: {e}", spec.display()));
    let mut live = Live::open(boot);
    live.settle();
    let before = clean_title(&live);

    let same = live
        .app
        .chart_doc_mut()
        .set_plot_scale(0, PlotAxis::X, ScaleType::Log);
    assert!(
        same,
        "the write was refused, so this test writes nothing: {:?}",
        live.app.chart_doc().chart_fault()
    );
    assert_eq!(
        live.app.title(),
        before,
        "a write of the scale the spec already declared marked the title"
    );

    let changed = live
        .app
        .chart_doc_mut()
        .set_plot_scale(0, PlotAxis::X, ScaleType::Linear);
    assert!(changed, "the change was refused");
    assert_eq!(live.app.title(), marked(&before));
    let _ = std::fs::remove_dir_all(&dir);
}

/// **Opening a file replaces the document the edit was made to**, so the second
/// window starts clean and the mark does not follow the switch across files.
#[test]
fn opening_a_data_file_after_an_edit_starts_unmarked() {
    let (dir, boot) = no_coord_housing_boot("starts-unmarked");
    let mut live = Live::open(boot);
    live.settle();
    live.show_chart();
    live.switch_to("population", ScaleType::Log);
    assert!(
        live.app.title().ends_with(UNSAVED_MARK),
        "the edit did not mark the title, so the reopen proves nothing"
    );

    live.open_again();

    assert!(
        !live.app.title().contains(UNSAVED_MARK),
        "the document was replaced and the title still says unsaved: {:?}",
        live.app.title()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// An applied grid view is a change the file does not hold, so the title says
/// so; clearing it, or recording it, takes the mark away.
#[test]
fn an_applied_view_raises_the_unsaved_mark() {
    let mut live = Live::open(housing_boot());
    live.settle();
    assert!(!live.app.carries_unsaved_mark());
    live.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("house_age = 28".to_string()),
            order: None,
        });
    live.settle();
    assert!(live.app.carries_unsaved_mark());
    live.app
        .chart_doc_mut()
        .mark_grid_condition_recorded("california_housing_filtered_by_house_age".to_string());
    assert!(!live.app.carries_unsaved_mark());
}

/// The title the window pushes to the OS follows the view too, and an empty
/// view drops the mark.
#[test]
fn the_pushed_title_shows_the_mark_for_a_view_and_an_empty_view_drops_it() {
    let mut live = Live::open(housing_boot());
    live.settle();
    live.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("house_age = 28".to_string()),
            order: None,
        });
    live.titles.clear();
    live.settle();
    assert!(
        live.titles.last().is_some_and(|t| t.contains(UNSAVED_MARK)),
        "the OS title was not marked: {:?}",
        live.titles
    );
    live.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView::default());
    live.titles.clear();
    live.settle();
    assert!(!live.app.carries_unsaved_mark());
    assert!(
        live.titles
            .last()
            .is_some_and(|t| !t.contains(UNSAVED_MARK)),
        "the OS title kept the mark: {:?}",
        live.titles
    );
}
