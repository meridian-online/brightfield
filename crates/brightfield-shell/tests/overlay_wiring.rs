//! The overlay slot, driven through real frames: the keys that open each
//! overlay, the keyboard that works inside one, and the invariant that no
//! bare verb fires underneath.
//!
//! All GPU-free, on the `front_door.rs` harness pattern: one
//! `egui::Context` for the window's whole life, real `run_ui` frames, events
//! fed as a user would press them. The delegates' own behaviour — filtering,
//! ranking, confirm semantics — is unit-tested beside them in
//! `overlays.rs`; what is held here is the *wiring*: key → open, picker
//! event → model effect, escape → closed.

use std::path::PathBuf;

use brightfield_engine::coordinator::Interaction;
use brightfield_engine::{RecordBatch, SqlPredicate};
use brightfield_protocol::layout::Flow;
use brightfield_shell::app::ChartDoc;
use brightfield_shell::design::Mode;
use brightfield_shell::navigation::AxisLock;
use brightfield_shell::overlays::{chart_palette_candidates, chart_palette_verbs};
use brightfield_shell::pipeline::live_spec;
use brightfield_shell::starts;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_spec::analysis::ComponentPath;
use brightfield_workbench::arrangement::{INSPECTOR_RAIL, LEDGER_RAIL};

use crate::support::scenes;

/// A window under test — see `front_door.rs` for why the context lives as
/// long as the window.
struct Window {
    app: Box<MeridianApp>,
    ctx: egui::Context,
    screen: egui::Rect,
    /// Every command the frames asked the platform to carry out, oldest first:
    /// where a clipboard write shows.
    commands: Vec<egui::OutputCommand>,
    /// The nodes of the last frame's accesskit update, once
    /// [`Window::read_accesskit`] has turned it on: what a screen reader is
    /// told about each drawn widget.
    accesskit: Vec<egui::accesskit::Node>,
}

impl Window {
    fn open(boot: Boot) -> Self {
        Self {
            app: Box::new(MeridianApp::headless_with_layout(
                boot,
                default_layout(),
                Mode::Light,
            )),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 820.0)),
            commands: Vec::new(),
            accesskit: Vec::new(),
        }
    }

    /// Publish the accesskit tree from the next frame on.
    fn read_accesskit(&mut self) {
        self.ctx.enable_accesskit();
    }

    /// The protocol view over the shipped crosswalk — a real graph for the
    /// grammar and the jump to act on.
    fn crosswalk() -> Self {
        let boot = Boot::start(starts::CROSSWALK, Flow::Vertical).expect("the crosswalk ships");
        let mut win = Self::open(boot);
        win.settle();
        assert!(
            win.app.graph_on_canvas(),
            "the crosswalk did not put its graph on the canvas"
        );
        win
    }

    /// A chart over `fixture` (a name under `examples/`), with a real
    /// DuckDB session behind it — what the dispatchability test needs:
    /// `pan_view` / `zoom_view` / `clear_selection` are engine queries, not
    /// field writes, and a live session is what lets one prove a query ran.
    fn live_chart(fixture: &str) -> Self {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join(fixture);
        let (live, composed) = live_spec(path.to_str().expect("utf-8 fixture path"))
            .unwrap_or_else(|e| panic!("{fixture} loads live: {e}"));
        let mut boot = Boot::charts(composed);
        boot.live = Some(live);
        boot.spec_path = Some(path);
        let mut win = Self::open(boot);
        win.settle();
        assert!(
            !win.app.graph_on_canvas(),
            "the fixture did not put its chart on the canvas"
        );
        win
    }

    fn run(&mut self, frames: Vec<Vec<egui::Event>>) {
        for events in frames {
            let raw = egui::RawInput {
                screen_rect: Some(self.screen),
                events,
                ..Default::default()
            };
            let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
            self.commands.extend(out.platform_output.commands);
            if let Some(update) = out.platform_output.accesskit_update {
                self.accesskit = update.nodes.into_iter().map(|(_, node)| node).collect();
            }
        }
    }

    fn settle(&mut self) {
        self.run(vec![Vec::new(), Vec::new()]);
    }

    fn key(&mut self, key: egui::Key) {
        self.run(vec![vec![press(key)], Vec::new()]);
    }

    fn type_text(&mut self, text: &str) {
        self.run(vec![vec![egui::Event::Text(text.to_owned())], Vec::new()]);
    }

    /// The longnames the open palette lists, read off the delegate the window
    /// is holding — the list that frame drew, not a list rebuilt from an
    /// allow table.
    fn palette_rows(&self) -> Vec<String> {
        self.app.open_palette_rows()
    }
}

fn press(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::default(),
    }
}

fn press_with(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

// ---------------------------------------------------------------------------
// Opening and closing
// ---------------------------------------------------------------------------

/// `space` opens the palette on the protocol view; escape closes it. The
/// escape arrives as the picker's own dismissal — the picker inside the
/// modal consumes it first — and the wiring treats that as close.
#[test]
fn space_opens_the_palette_and_escape_closes_it() {
    let mut win = Window::crosswalk();
    assert_eq!(win.app.open_overlay(), None);

    win.key(egui::Key::Space);
    assert_eq!(win.app.open_overlay(), Some("palette"));

    win.key(egui::Key::Escape);
    assert_eq!(win.app.open_overlay(), None);
}

/// Pressing Space delivers both a key event and `Event::Text(" ")` in the
/// same frame. The palette opens and draws in that frame, so its query line
/// must start empty rather than with `" "`, both on first open and when
/// reopened once the modal's layout size is cached.
#[test]
fn space_with_its_text_opens_the_palette_with_an_empty_query() {
    for mut win in [Window::crosswalk(), Window::open(Boot::empty())] {
        for attempt in 1..=2 {
            win.run(vec![vec![
                press(egui::Key::Space),
                egui::Event::Text(" ".to_owned()),
            ]]);
            assert_eq!(
                win.app.open_overlay(),
                Some("palette"),
                "attempt {attempt}: Space did not open the palette"
            );
            assert_eq!(
                win.app.open_picker_query(),
                Some(""),
                "attempt {attempt}: Space's text landed in the palette query"
            );
            // A character typed on the next frame still reaches the query line.
            win.type_text("s");
            assert_eq!(
                win.app.open_picker_query(),
                Some("s"),
                "attempt {attempt}: the palette query line did not take focus"
            );
            win.key(egui::Key::Escape);
            assert_eq!(win.app.open_overlay(), None);
        }
    }
}

/// Pressing `?` delivers both a key event (with or without Shift) and
/// `Event::Text("?")` in the same frame. The Keys sheet opens and draws in
/// that frame, so its query line must start empty rather than filtered to
/// `"?"`, both on first open and when reopened.
#[test]
fn question_mark_with_its_text_opens_the_help_sheet_with_an_empty_query() {
    let variants = [
        press(egui::Key::Questionmark),
        press_with(egui::Key::Questionmark, egui::Modifiers::SHIFT),
    ];
    for mut win in [Window::crosswalk(), Window::open(Boot::empty())] {
        for (i, key_event) in variants.iter().enumerate() {
            win.run(vec![vec![
                key_event.clone(),
                egui::Event::Text("?".to_owned()),
            ]]);
            assert_eq!(
                win.app.open_overlay(),
                Some("help"),
                "variant {i}: ? did not open the help sheet"
            );
            assert_eq!(
                win.app.open_picker_query(),
                Some(""),
                "variant {i}: ?'s text landed in the help sheet query"
            );
            win.type_text("s");
            assert_eq!(
                win.app.open_picker_query(),
                Some("s"),
                "variant {i}: the help sheet query line did not take focus"
            );
            win.key(egui::Key::Escape);
            assert_eq!(win.app.open_overlay(), None);
        }
    }
}

/// Opening the palette, help sheet or quick open through `MeridianApp::apply`
/// in a frame carrying a bare key's `Event::Text` (such as Space activating a
/// focused control) must not seed the newly opened picker's query line.
#[test]
fn apply_opening_a_picker_drops_the_frames_text() {
    let mut win = Window::crosswalk();
    for (verb, expected_overlay) in [
        ("open-palette", "palette"),
        ("open-help", "help"),
        ("quick-open", "quick-open"),
    ] {
        for attempt in 1..=2 {
            win.app.open_queue().ask_verb(verb);
            win.run(vec![vec![egui::Event::Text(" ".to_owned())]]);
            assert_eq!(
                win.app.open_overlay(),
                Some(expected_overlay),
                "{verb} attempt {attempt} did not open {expected_overlay}"
            );
            assert_eq!(
                win.app.open_picker_query(),
                Some(""),
                "{verb} attempt {attempt}: the frame's text landed in the picker query"
            );
            win.key(egui::Key::Escape);
            assert_eq!(win.app.open_overlay(), None);
        }
    }
}

/// Activating the front door's Keys button with Space while it holds focus
/// delivers `Event::Text(" ")` in the same frame that opens the help sheet;
/// the sheet's query line must still start empty.
#[test]
fn front_door_help_button_activated_by_space_starts_with_an_empty_query() {
    let mut win = Window::open(Boot::empty());
    win.settle();
    let help_rect = win.app.front_door_help_rect().expect("Keys button drawn");

    for attempt in 1..=2 {
        // Tab until the front door's Keys button takes keyboard focus, then
        // press Space with its Text(" ") in the same frame.
        let mut focused = false;
        for _ in 0..32 {
            win.run(vec![vec![press(egui::Key::Tab)]]);
            let focused_id = win.ctx.memory(|m| m.focused());
            if focused_id
                .and_then(|id| win.ctx.read_response(id))
                .is_some_and(|r| r.rect == help_rect)
            {
                focused = true;
                break;
            }
        }
        assert!(
            focused,
            "attempt {attempt}: Tab never focused the front door's Keys button"
        );

        win.run(vec![vec![
            press(egui::Key::Space),
            egui::Event::Text(" ".to_owned()),
        ]]);
        assert_eq!(win.app.open_overlay(), Some("help"));
        assert_eq!(
            win.app.open_picker_query(),
            Some(""),
            "attempt {attempt}: Space's text landed in the help sheet query when activated from the front door button"
        );
        win.key(egui::Key::Escape);
        assert_eq!(win.app.open_overlay(), None);
    }
}

/// `?` opens the help sheet — on either view, because a reference sheet is
/// read-only — and escape closes it.
#[test]
fn question_mark_opens_the_help_sheet_on_both_views() {
    // The charts view (an empty boot opens on the default active view).
    let mut win = Window::open(Boot::empty());
    win.settle();
    win.key(egui::Key::Questionmark);
    assert_eq!(win.app.open_overlay(), Some("help"));
    win.key(egui::Key::Escape);
    assert_eq!(win.app.open_overlay(), None);

    // The protocol view.
    let mut win = Window::crosswalk();
    win.key(egui::Key::Questionmark);
    assert_eq!(win.app.open_overlay(), Some("help"));
    win.key(egui::Key::Escape);
    assert_eq!(win.app.open_overlay(), None);
}

/// The sheet `?` opens is titled "Keys", and names each command it lists by the command's label,
/// as a menu does, and none by its long name.
#[test]
fn the_keys_sheet_is_titled_keys_and_names_commands_by_their_labels() {
    let mut win = scenes::data_file();
    win.key(egui::Key::Questionmark);
    win.settle();
    assert_eq!(win.app.open_overlay(), Some("help"));
    let texts: Vec<&str> = win.drawn.iter().map(|(_, t)| t.as_str()).collect();
    assert!(
        texts.contains(&brightfield_shell::window::KEYS_SHEET_TITLE),
        "the sheet is not titled {:?}: {texts:?}",
        brightfield_shell::window::KEYS_SHEET_TITLE
    );
    let registry = brightfield_keys::registry();
    let by_label = registry
        .iter()
        .filter(|verb| texts.contains(&verb.label))
        .count();
    assert!(by_label >= 3, "the sheet drew {by_label} commands' labels");
    let by_longname: Vec<&str> = registry
        .iter()
        .filter(|verb| verb.label != verb.longname && texts.contains(&verb.longname))
        .map(|verb| verb.longname)
        .collect();
    assert!(
        by_longname.is_empty(),
        "the sheet names commands by their long names: {by_longname:?}"
    );
}

/// `space` opens the palette over a chart too — the gate that
/// used to fire only where the graph held the canvas now fires either way —
/// and escape closes it exactly as it does over the graph. The candidate list
/// it opens with is restricted to [`CHART_PALETTE_VERBS`]; that restriction
/// is proven dispatchable, verb by verb, in
/// [`every_chart_palette_candidate_actually_dispatches`] below.
#[test]
fn space_opens_the_palette_over_a_chart_too() {
    let mut win = Window::open(Boot::empty());
    win.settle();
    assert!(!win.app.graph_on_canvas());
    assert_eq!(win.app.open_overlay(), None);

    win.key(egui::Key::Space);
    assert_eq!(win.app.open_overlay(), Some("palette"));

    win.key(egui::Key::Escape);
    assert_eq!(
        win.app.open_overlay(),
        None,
        "escape did not close the chart-view palette"
    );
}

// ---------------------------------------------------------------------------
// No bare verb underneath
// ---------------------------------------------------------------------------

/// While an overlay is open, the protocol grammar is not fed: a `j` typed at
/// the palette must never also walk the DAG under it. The same key moves the
/// cursor again the moment the overlay closes.
#[test]
fn no_bare_verb_fires_under_an_open_overlay() {
    let mut win = Window::crosswalk();

    // The grammar works before: j moves the cursor off its boot seed.
    let booted = win.app.protocol_model().selected().cloned();
    assert!(booted.is_some(), "the nav seeds a cursor at boot");
    win.key(egui::Key::J);
    let selected = win.app.protocol_model().selected().cloned();
    assert_ne!(selected, booted, "j moved nothing — the fixture is inert");

    // Open the palette; j now belongs to the overlay's keyboard.
    win.key(egui::Key::Space);
    assert_eq!(win.app.open_overlay(), Some("palette"));
    win.key(egui::Key::J);
    assert_eq!(
        win.app.protocol_model().selected().cloned(),
        selected,
        "a bare verb fired underneath the open overlay"
    );

    // Close; the grammar is live again.
    win.key(egui::Key::Escape);
    win.key(egui::Key::J);
    assert_ne!(
        win.app.protocol_model().selected().cloned(),
        selected,
        "the grammar did not come back after the overlay closed"
    );
}

// ---------------------------------------------------------------------------
// Confirming
// ---------------------------------------------------------------------------

/// Typing a query and confirming runs the verb through the same dispatch a
/// keystroke uses: `steps` finds `open-steps-sheet`, enter runs it, the
/// sheet opens, the overlay closes.
#[test]
fn the_palette_runs_the_confirmed_verb() {
    let mut win = Window::crosswalk();
    assert!(!win.app.protocol_model().show_sheet());

    win.key(egui::Key::Space);
    win.settle(); // the query line takes focus
    win.type_text("steps");
    win.key(egui::Key::Enter);

    assert_eq!(win.app.open_overlay(), None, "a run closes the palette");
    assert!(
        win.app.protocol_model().show_sheet(),
        "the confirmed verb did not dispatch"
    );
}

/// `/` focuses the Protocol search/filter input on the graph rather than
/// opening the retired jump overlay, and Escape unwinds it cleanly.
#[test]
fn slash_focuses_protocol_filter_search_and_escape_blurs() {
    let mut win = Window::crosswalk();
    assert!(!win.app.protocol_model().filter_search_focused);

    win.key(egui::Key::Slash);
    assert_eq!(win.app.open_overlay(), None);
    assert!(win.app.protocol_model().filter_search_focused);

    win.key(egui::Key::Escape);
    assert!(!win.app.protocol_model().filter_search_focused);
}

// ---------------------------------------------------------------------------
// The chart palette lists nothing it cannot run
// ---------------------------------------------------------------------------

/// How many rows a mark's own query holds — the un-fakeable read: it comes
/// off the live DuckDB session, not off a field the navigation code writes,
/// so a zoom that changed nothing real still moves this number.
fn mark_rows(doc: &mut ChartDoc, mark: usize) -> usize {
    doc.live_coordinator()
        .expect("a live document")
        .chart_rows(mark)
        .expect("the mark queries")
        .iter()
        .map(RecordBatch::num_rows)
        .sum()
}

/// The addressed plot's x/y span — `(x_max - x_min, y_max - y_min)`. Pan
/// moves the frame without changing this; zoom does not. Reading it (rather
/// than checking just [`ChartDoc::navigated`]) is what tells a pan verb
/// apart from a verb that accidentally zoomed instead.
fn domain_span(doc: &ChartDoc) -> (f64, f64) {
    use brightfield_render::channel::Channel;
    let plot = doc.composed.plots.first().expect("the fixture has a plot");
    let span = |channel| {
        let scale = plot.scales.get(channel).expect("a continuous scale");
        scale.domain_max().expect("continuous") - scale.domain_min().expect("continuous")
    };
    (span(Channel::X), span(Channel::Y))
}

/// A directory of this test's own for the `save-protocol` case, which writes.
fn save_fixture_dir() -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let dir = std::env::temp_dir().join(format!("bf-overlay-save-{}-{nanos}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temp directory for the fixture");
    dir
}

/// Open the chart palette, type `longname` verbatim (an exact match ranks
/// first) and confirm — the same path a person takes, not a shortcut around
/// it.
fn confirm_chart_verb(win: &mut Window, longname: &str) {
    win.key(egui::Key::Space);
    assert_eq!(
        win.app.open_overlay(),
        Some("palette"),
        "space did not open the chart palette"
    );
    win.settle(); // the query line takes focus
    win.type_text(longname);
    win.key(egui::Key::Enter);
    assert_eq!(
        win.app.open_overlay(),
        None,
        "confirming {longname} did not close the palette"
    );
}

/// Choose `longname` from the chart palette over `win`, a scenes window whose
/// canvas holds no graph, as a person does: `space`, the long name typed, and
/// enter on the row it ranks first, which is checked to be `longname`'s. The
/// overlay left open after it, if any, is the answer.
fn choose_on_chart_palette(win: &mut scenes::Window, longname: &str) -> Option<&'static str> {
    assert!(
        !win.app.graph_on_canvas(),
        "{longname}: the graph holds the canvas, so space opens the Protocol palette"
    );
    win.key(egui::Key::Space);
    assert_eq!(
        win.app.open_overlay(),
        Some("palette"),
        "space did not open the chart palette"
    );
    win.settle();
    win.type_text(longname);
    assert_eq!(
        win.app.open_palette_rows().first().map(String::as_str),
        Some(longname),
        "typing {longname} ranks another row first"
    );
    assert!(
        !win.app
            .open_palette_missing()
            .iter()
            .any(|(greyed, _)| *greyed == longname),
        "{longname} is greyed here: {:?}",
        win.app.open_palette_missing()
    );
    win.key(egui::Key::Enter);
    win.settle();
    win.app.open_overlay()
}

/// The data file's grid with its generated dashboard opened as a second place:
/// two open places, the dashboard current.
fn data_file_with_two_places() -> scenes::Window {
    let mut win = scenes::data_file();
    assert_eq!(choose_on_chart_palette(&mut win, "show-chart"), None);
    assert_eq!(
        win.app.open_places().places().len(),
        2,
        "the chart did not open as a second place"
    );
    assert_eq!(win.app.open_places().current(), Some(1));
    win
}

/// **A shipped chart start greys Save and Run, each with its sentence.**
///
/// `signals-dashboard` is one of the four shipped starts that open a chart
/// spec, and a chart spec has no Protocol behind it — so `save_protocol`
/// returns with no file written. A live row there is the defect this
/// test exists to keep out: a palette row that confirms, closes the palette,
/// and does nothing.
///
/// Read off the palette the window actually opened, through the key a person
/// presses, rather than off the allow list.
#[test]
fn a_chart_start_greys_save_and_run_with_their_sentences() {
    let boot = Boot::start(starts::DASHBOARD, Flow::Vertical).expect("the start ships");
    let mut win = Window::open(boot);
    win.settle();
    assert!(!win.app.graph_on_canvas());
    assert!(
        !win.app.has_protocol_to_save(),
        "a shipped chart start has no Protocol behind it — if it did, this \
         test would be asserting the wrong thing about the wrong window"
    );

    win.key(egui::Key::Space);
    assert_eq!(win.app.open_overlay(), Some("palette"));
    win.settle();
    let rows = win.palette_rows();
    let missing = win.app.open_palette_missing();
    assert!(
        rows.iter().any(|r| r == "clear-selection"),
        "the palette is missing the verbs every chart window lists, so this \
         is not the chart palette: {rows:?}"
    );
    for (verb, sentence) in [
        ("save-protocol", "Nothing to save: every change is saved."),
        (
            "save-spec",
            "Nothing to save in the editor: its text matches the file.",
        ),
        (
            "run-protocol",
            "Run needs a Protocol. Open one, or open a data file or a folder.",
        ),
    ] {
        assert!(
            rows.iter().any(|r| r == verb),
            "{verb} is not listed: {rows:?}"
        );
        assert!(
            missing.iter().any(|(v, s)| *v == verb && s == sentence),
            "a window with no Protocol to act on lists {verb} live, or with \
             other words: {missing:?}"
        );
    }
    // A row whose inputs the window holds is not greyed.
    assert!(
        !missing.iter().any(|(v, _)| *v == "zoom-in"),
        "zoom-in is greyed over a chart: {missing:?}"
    );
    win.key(egui::Key::Escape);
}

/// A chart edit over a window with no Protocol leaves Save greyed, saying what
/// it needs: there is no file for it to write. The edit stays unsaved.
#[test]
fn save_is_greyed_over_a_chart_edit_with_no_protocol() {
    let spec = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/rect-bin-count-grouped-shares.yaml");
    let boot = Boot::open(
        spec.to_str().expect("utf-8 example path"),
        Flow::Vertical,
        None,
    )
    .expect("the example opens");
    let mut win = Window::open(boot);
    win.settle();
    assert!(win.app.chart_doc_mut().set_plot_scale(
        0,
        brightfield_spec::layout::PlotAxis::Y,
        brightfield_spec::layout::ScaleType::Log
    ));
    win.settle();
    assert!(win.app.has_unsaved_work() && !win.app.has_protocol_to_save());

    win.key(egui::Key::Space);
    assert_eq!(win.app.open_overlay(), Some("palette"));
    win.settle();
    let missing = win.app.open_palette_missing();
    assert!(
        missing.iter().any(|(v, s)| *v == "save-protocol"
            && s == "Open or create a Protocol before saving this chart."),
        "Save is live, or greyed with other words: {missing:?}"
    );
}

/// Confirming a greyed row keeps the palette open, with the row still saying
/// the sentence it declares, and runs nothing: over a shipped chart
/// start, Run starts no run.
#[test]
fn confirming_a_greyed_row_says_its_sentence_and_runs_nothing() {
    let boot = Boot::start(starts::DASHBOARD, Flow::Vertical).expect("the start ships");
    let mut win = Window::open(boot);
    win.settle();
    let banners = win.app.notifications().iter().count();

    win.key(egui::Key::Space);
    assert_eq!(win.app.open_overlay(), Some("palette"));
    win.settle();
    win.type_text("run-protocol");
    win.key(egui::Key::Enter);

    assert_eq!(
        win.app.open_overlay(),
        Some("palette"),
        "confirming a greyed row closed the palette"
    );
    assert!(!win.app.run_in_progress(), "a greyed Run started a run");
    assert_eq!(
        win.app.notifications().iter().count(),
        banners,
        "a greyed Run reached its handler, which raised a banner"
    );
    // The picker picks nothing on a greyed row, so the sentence is the one the
    // row itself carries rather than a hint under the query.
    assert_eq!(win.app.open_palette_hint(), None);
    assert!(
        win.app.open_palette_missing().iter().any(|(v, s)| {
            *v == "run-protocol"
                && s == "Run needs a Protocol. Open one, or open a data file or a folder."
        }),
        "the greyed Run lost its sentence: {:?}",
        win.app.open_palette_missing()
    );
    win.key(egui::Key::Escape);
    assert_eq!(win.app.open_overlay(), None);
}

/// A greyed row is drawn greyed: the open palette tells a screen reader the
/// row is disabled, and gives the sentence that says why as its description.
#[test]
fn a_greyed_row_is_drawn_disabled_and_says_its_sentence() {
    let boot = Boot::start(starts::DASHBOARD, Flow::Vertical).expect("the start ships");
    let mut win = Window::open(boot);
    win.settle();
    win.read_accesskit();

    win.key(egui::Key::Space);
    assert_eq!(win.app.open_overlay(), Some("palette"));
    win.type_text("run-protocol");
    win.settle();

    let sentence = "Run needs a Protocol. Open one, or open a data file or a folder.";
    let described: Vec<_> = win
        .accesskit
        .iter()
        .filter(|node| node.description() == Some(sentence))
        .collect();
    assert!(
        !described.is_empty(),
        "no drawn node gives the greyed Run's sentence"
    );
    assert!(
        described.iter().all(|node| node.is_disabled()),
        "the greyed Run's row is drawn live"
    );
    // A row whose inputs the window holds is not drawn disabled.
    win.run(vec![vec![press(egui::Key::Escape)], Vec::new()]);
    win.key(egui::Key::Space);
    win.type_text("zoom-in");
    win.settle();
    assert_eq!(win.app.open_overlay(), Some("palette"));
    // The row's name is an `egui::Label`; the query field holds the same text
    // in a text input, so only a label node shows the row was drawn.
    assert!(
        win.accesskit
            .iter()
            .any(|node| node.role() == egui::accesskit::Role::Label
                && node.value() == Some("zoom-in")),
        "the palette drew no zoom-in row"
    );
    // The disabled flag and the sentence sit on the row itself, so a live
    // zoom-in row leaves no node both disabled and described, other than the
    // title band's greyed Run, which says Run's own sentence, and the greyed
    // commands of the ribbon's row, each saying its own.
    let ribbon: Vec<String> = win
        .app
        .ribbon_command_rects()
        .iter()
        .filter_map(|(longname, _)| match win.app.availability_of(longname) {
            Some(brightfield_keys::Availability::Missing(said)) => Some(said),
            _ => None,
        })
        .collect();
    assert!(
        !win.accesskit.iter().any(|node| node.is_disabled()
            && node
                .description()
                .is_some_and(|d| d != sentence && !ribbon.iter().any(|r| r == d))),
        "zoom-in is drawn greyed over a chart"
    );
    win.key(egui::Key::Escape);
}

/// Run one arm of the sweep below in a stack frame of its own. An unoptimised
/// build gives a function room for every arm's window at once, and the sweep's
/// arms together left too little of a test thread's stack to draw a window in.
#[inline(never)]
fn own_frame(prove: impl FnOnce()) {
    prove();
}

/// Every verb the chart palette lists is dispatchable at the
/// chart altitude.
///
/// This walks the REAL candidate list — [`chart_palette_candidates`], not a
/// hand-copied mirror of it — and for each longname opens the chart palette
/// through real key events, types it, confirms with enter, and checks the
/// one piece of live state that verb is documented to change. An
/// unrecognised longname panics rather than being skipped: that is what
/// stops a verb added to [`CHART_PALETTE_VERBS`] later from riding through
/// this sweep unproven, which is the exact silent no-op the sweep exists to catch.
///
/// Proof this sweep can fail: deleting the `"reset-extent" => { ... }` arm
/// below (so it falls to the `other => panic!` case) reddens this test with
/// "reset-extent is listed on the chart palette with no dispatch proof" —
/// the sweep does not pass an unproven verb by omission.
#[test]
fn every_chart_palette_candidate_actually_dispatches() {
    // Each verb is chosen on a window that holds what it needs, so its row is
    // live there: `confirm_chart_verb` fails on a greyed row, which keeps the
    // palette open. What a window without the input shows is held by
    // `overlays::the_chart_palette_greys_save_where_there_is_nothing_to_save`
    // and `a_chart_start_greys_save_and_run_with_their_sentences` above.
    let candidates = chart_palette_candidates();
    assert!(!candidates.is_empty(), "the chart palette lists nothing");
    assert_eq!(
        candidates.len(),
        chart_palette_verbs().len(),
        "the chart palette's candidate count does not match its verbs: \
         {candidates:?}"
    );

    for longname in candidates {
        match longname {
            "clear-selection" => own_frame(|| {
                let mut win = Window::live_chart("crossfilter.yaml");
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
                assert!(win.app.chart_doc().selection_active());
                confirm_chart_verb(&mut win, longname);
                assert!(
                    !win.app.chart_doc().selection_active(),
                    "clear-selection did not clear the held selection"
                );
            }),
            "keep-selection-as-filter" => own_frame(|| {
                let mut win = Window::live_chart("crossfilter.yaml");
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
                assert!(win.app.chart_doc().selection_active());
                confirm_chart_verb(&mut win, longname);
                assert!(
                    !win.app.chart_doc().selection_active(),
                    "keep-selection-as-filter did not retire the gesture selection"
                );
                assert_eq!(
                    win.app.chart_doc().grid_view().condition.as_deref(),
                    Some("temp > 5"),
                    "keep-selection-as-filter did not move the brushed SQL into the grid's where"
                );
            }),
            "split-canvas" => own_frame(|| {
                let mut win = Window::live_chart("scatter.yaml");
                assert!(
                    win.app.canvas_panes().panes.is_empty(),
                    "standalone chart opens as one pane before split-canvas"
                );
                confirm_chart_verb(&mut win, longname);
                assert_eq!(
                    win.app
                        .canvas_panes()
                        .panes
                        .iter()
                        .map(|p| p.name)
                        .collect::<Vec<_>>(),
                    vec!["map", "grid"],
                    "split-canvas from the chart palette did not open the rows grid"
                );
                confirm_chart_verb(&mut win, longname);
                assert!(
                    win.app.canvas_panes().panes.is_empty(),
                    "a second split-canvas from the chart palette did not close the split"
                );
            }),
            "pan-left" | "pan-right" | "pan-up" | "pan-down" => own_frame(|| {
                let mut win = Window::live_chart("scatter.yaml");
                assert!(
                    !win.app.chart_doc().navigated(),
                    "fixture starts unnavigated"
                );
                let before = domain_span(win.app.chart_doc());
                confirm_chart_verb(&mut win, longname);
                assert!(
                    win.app.chart_doc().navigated(),
                    "{longname} did not navigate the frame"
                );
                let after = domain_span(win.app.chart_doc());
                assert!(
                    (before.0 - after.0).abs() < 1e-9 && (before.1 - after.1).abs() < 1e-9,
                    "{longname} changed the frame's span ({before:?} -> {after:?}) — \
                     that is a zoom, not a pan"
                );
            }),
            "zoom-in" => own_frame(|| {
                let mut win = Window::live_chart("scatter.yaml");
                let before = mark_rows(win.app.chart_doc_mut(), 0);
                confirm_chart_verb(&mut win, longname);
                let after = mark_rows(win.app.chart_doc_mut(), 0);
                assert!(
                    after < before,
                    "zoom-in did not narrow the picture: {after} vs {before}"
                );
            }),
            "zoom-out" => own_frame(|| {
                let mut win = Window::live_chart("scatter.yaml");
                assert!(
                    win.app.chart_doc_mut().zoom_view(2.0),
                    "priming a zoom to zoom back out of"
                );
                let zoomed = mark_rows(win.app.chart_doc_mut(), 0);
                confirm_chart_verb(&mut win, longname);
                let after = mark_rows(win.app.chart_doc_mut(), 0);
                assert!(
                    after > zoomed,
                    "zoom-out did not widen the picture: {after} vs {zoomed}"
                );
            }),
            "cycle-axis-lock" => own_frame(|| {
                let mut win = Window::live_chart("scatter.yaml");
                assert_eq!(win.app.chart_doc().axis_lock, AxisLock::Both);
                confirm_chart_verb(&mut win, longname);
                assert_eq!(
                    win.app.chart_doc().axis_lock,
                    AxisLock::XOnly,
                    "cycle-axis-lock did not cycle the lock"
                );
            }),
            "reset-extent" => own_frame(|| {
                let mut win = Window::live_chart("scatter.yaml");
                assert!(
                    win.app.chart_doc_mut().zoom_view(2.0),
                    "priming a zoom to reset"
                );
                assert!(win.app.chart_doc().navigated());
                confirm_chart_verb(&mut win, longname);
                assert!(
                    !win.app.chart_doc().navigated(),
                    "reset-extent did not clear the navigated frame"
                );
            }),
            "open-home" => own_frame(|| {
                let mut win = Window::live_chart("scatter.yaml");
                assert!(!win.app.chart_doc().is_empty(), "fixture starts loaded");
                confirm_chart_verb(&mut win, longname);
                assert!(
                    win.app.chart_doc().is_empty(),
                    "open-home did not return to the front door"
                );
            }),
            "save-spec" => own_frame(|| {
                // The YAML editor's save: its buffer reaches its file.
                let mut win = scenes::data_file();
                assert!(scenes::arrange(
                    &mut win,
                    brightfield_keys::Need::Condition(brightfield_keys::Condition::EditorChanges)
                ));
                let (file, text) = win
                    .app
                    .chart_doc()
                    .editor_buffer()
                    .cloned()
                    .expect("the editor holds changes");
                assert_eq!(choose_on_chart_palette(&mut win, longname), None);
                assert_eq!(
                    std::fs::read_to_string(&file).expect("the file reads"),
                    text,
                    "save-spec did not write the editor's text"
                );
            }),
            "save-protocol" => own_frame(|| {
                // The window's Save. A chart window has no Protocol behind it,
                // so the proof needs a window that does: a data file, opened
                // into a directory this test owns. What is read back is the
                // FILE — the verb is only dispatched if something wrote it.
                let dir = save_fixture_dir();
                let csv = dir.join("harbour.csv");
                std::fs::write(
                    &csv,
                    "station,reading\nnorth,12\nsouth,31\neast,7\nwest,52\n",
                )
                .expect("the fixture writes");
                let mut win = Window::open(
                    Boot::data_file(csv.to_str().expect("utf-8")).expect("the file opens"),
                );
                win.settle();
                let spec = dir.join("arcform.yaml");
                assert!(
                    !spec.exists(),
                    "the spec is unsaved until the verb is dispatched"
                );
                confirm_chart_verb(&mut win, longname);
                assert!(
                    spec.is_file(),
                    "save-protocol did not write {} — the verb reached no handler",
                    spec.display()
                );
                let _ = std::fs::remove_dir_all(&dir);
            }),
            "run-protocol" => own_frame(|| {
                // The window's Run, over a data file in a directory this test
                // owns, with the runner cargo built beside this suite. What is
                // read back is the RECORD `arc` wrote — a verb that reached no
                // handler starts no run and writes none.
                let dir = save_fixture_dir();
                let csv = dir.join("harbour.csv");
                std::fs::write(
                    &csv,
                    "station,reading\nnorth,12\nsouth,31\neast,7\nwest,52\n",
                )
                .expect("the fixture writes");
                let boot = Boot::data_file(csv.to_str().expect("utf-8")).expect("the file opens");
                let mut win = Window {
                    app: Box::new(
                        MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
                            .running_with(Some(brightfield_shell::run::Runner::at(env!(
                                "CARGO_BIN_EXE_brightfield-shell"
                            )))),
                    ),
                    ..Window::open(Boot::empty())
                };
                win.settle();
                confirm_chart_verb(&mut win, longname);
                assert!(
                    win.app.run_in_progress(),
                    "run-protocol started no run — the verb reached no handler"
                );
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
                while win.app.run_in_progress() {
                    assert!(std::time::Instant::now() < deadline, "the run hung");
                    win.settle();
                }
                assert_eq!(
                    brightfield_shell::run::record_paths_newest_first(&dir).len(),
                    1,
                    "run-protocol wrote no run record"
                );
                let _ = std::fs::remove_dir_all(&dir);
            }),
            "copy-chart-picture" => own_frame(|| {
                // What is read back is the picture the frame handed the
                // clipboard: a verb that reached no handler copies nothing.
                let mut win = Window::live_chart("scatter.yaml");
                confirm_chart_verb(&mut win, longname);
                let copied = win.commands.iter().find_map(|c| match c {
                    egui::OutputCommand::CopyImage(image) => Some(image.size),
                    _ => None,
                });
                let size = copied.expect("copy-chart-picture put no picture on the clipboard");
                assert!(size[0] > 0 && size[1] > 0, "the copied picture is empty");
            }),
            "export-chart-picture" => own_frame(|| {
                // What is read back is the FILE, written into a folder the
                // test owns in place of the dialog's answer.
                let dir = save_fixture_dir();
                let path =
                    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/scatter.yaml");
                let (live, composed) =
                    live_spec(path.to_str().expect("utf-8")).expect("scatter loads live");
                let mut boot = Boot::charts(composed);
                boot.live = Some(live);
                boot.spec_path = Some(path);
                let mut win = Window {
                    app: Box::new(
                        MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
                            .exporting_pictures_to(dir.clone()),
                    ),
                    ..Window::open(Boot::empty())
                };
                win.settle();
                confirm_chart_verb(&mut win, longname);
                let written = dir.join("scatter.png");
                let picture = image::open(&written).unwrap_or_else(|e| {
                    panic!("export-chart-picture wrote no {}: {e}", written.display())
                });
                assert!(picture.width() > 0 && picture.height() > 0);
                let _ = std::fs::remove_dir_all(&dir);
            }),
            "save-rows-csv" | "save-rows-excel" => own_frame(|| {
                // Run a fixture Protocol so the node has rows in the last run's
                // database, then confirm the save verb from the palette and
                // check that the file is written (or, when DuckDB's excel
                // extension cannot load offline, that the verb reached
                // export_table and raised its toast).
                let dir = save_fixture_dir();
                let exports = dir.join("out");
                let csv = dir.join("harbour.csv");
                std::fs::write(
                    &csv,
                    "station,reading\nnorth,12\nsouth,31\neast,7\nwest,52\n",
                )
                .expect("the fixture writes");
                let boot = Boot::data_file(csv.to_str().expect("utf-8")).expect("the file opens");
                let mut win = Window {
                    app: Box::new(
                        MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
                            .running_with(Some(brightfield_shell::run::Runner::at(env!(
                                "CARGO_BIN_EXE_brightfield-shell"
                            ))))
                            .exporting_files_to(exports.clone()),
                    ),
                    ..Window::open(Boot::empty())
                };
                win.settle();
                confirm_chart_verb(&mut win, "run-protocol");
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
                while win.app.run_in_progress() {
                    assert!(std::time::Instant::now() < deadline, "the run hung");
                    win.settle();
                }
                win.settle();
                confirm_chart_verb(&mut win, longname);
                let ext = if longname == "save-rows-excel" {
                    "xlsx"
                } else {
                    "csv"
                };
                let written = exports.join(format!("harbour.{ext}"));
                if longname == "save-rows-csv" {
                    let text = std::fs::read_to_string(&written).unwrap_or_else(|e| {
                        panic!("save-rows-csv wrote no {}: {e}", written.display())
                    });
                    assert_eq!(text.lines().count(), 5, "header + 4 rows: {text}");
                } else if written.is_file() {
                    assert!(
                        std::fs::metadata(&written).expect("xlsx metadata").len() > 0,
                        "save-rows-excel wrote an empty file"
                    );
                } else {
                    // When the excel extension is neither bundled nor cached,
                    // the verb still dispatched and toasted the error rather
                    // than silently doing nothing.
                    let conn = duckdb::Connection::open_in_memory().expect("DuckDB");
                    let sql = if brightfield_engine::Extensions::linked().installs() {
                        "INSTALL excel; LOAD excel;"
                    } else {
                        "LOAD excel;"
                    };
                    assert!(
                        conn.execute_batch(sql).is_err(),
                        "excel extension is available but save-rows-excel wrote no {}",
                        written.display()
                    );
                }
                let _ = std::fs::remove_dir_all(&dir);
            }),
            "share-protocol" => own_frame(|| {
                // Save a copy to share opens its dialog over a Protocol folder
                // with a manifest on disk. Confirming it from the palette swaps
                // the palette for the Share dialog.
                let dir = save_fixture_dir();
                let csv = dir.join("harbour.csv");
                std::fs::write(&csv, "station,reading\nnorth,12\nsouth,31\n")
                    .expect("the fixture writes");
                let mut win = Window::open(
                    Boot::data_file(csv.to_str().expect("utf-8")).expect("the file opens"),
                );
                win.settle();
                confirm_chart_verb(&mut win, "save-protocol");
                win.key(egui::Key::Space);
                assert_eq!(win.app.open_overlay(), Some("palette"));
                win.settle();
                win.type_text(longname);
                win.key(egui::Key::Enter);
                win.settle();
                assert_eq!(
                    win.app.open_overlay(),
                    Some("share-protocol"),
                    "share-protocol opened no Share dialog"
                );
                let _ = std::fs::remove_dir_all(&dir);
            }),
            "export-report-pdf" => own_frame(|| {
                // Run a minimal Protocol holding a bound report with no charts
                // so Typst compiles without GPU, confirm export-report-pdf from
                // the palette, and verify the PDF lands in exports.
                let dir = save_fixture_dir();
                let exports = dir.join("out");
                let csv = dir.join("harbour.csv");
                std::fs::write(&csv, "station,reading\nnorth,12\nsouth,31\n")
                    .expect("the fixture writes");
                std::fs::write(dir.join("report.md"), "# Harbour Report\n\nCount test.\n")
                    .expect("report writes");
                let boot = Boot::data_file(csv.to_str().expect("utf-8")).expect("the file opens");
                let mut win = Window {
                    app: Box::new(
                        MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
                            .running_with(Some(brightfield_shell::run::Runner::at(env!(
                                "CARGO_BIN_EXE_brightfield-shell"
                            ))))
                            .exporting_files_to(exports.clone()),
                    ),
                    ..Window::open(Boot::empty())
                };
                win.settle();
                confirm_chart_verb(&mut win, "run-protocol");
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
                while win.app.run_in_progress() {
                    assert!(std::time::Instant::now() < deadline, "the run hung");
                    win.settle();
                }
                win.settle();
                confirm_chart_verb(&mut win, longname);
                let export_deadline =
                    std::time::Instant::now() + std::time::Duration::from_secs(60);
                while win.app.report_export_in_progress() {
                    assert!(
                        std::time::Instant::now() < export_deadline,
                        "export-report-pdf hung"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(25));
                    win.run(vec![Vec::new()]);
                }
                win.settle();
                let written = exports.join("report.pdf");
                let pdf = std::fs::read(&written).unwrap_or_else(|e| {
                    panic!("export-report-pdf wrote no {}: {e}", written.display())
                });
                assert!(pdf.starts_with(b"%PDF"), "expected %PDF header");
                let _ = std::fs::remove_dir_all(&dir);
            }),
            "run-protocol-tests" => own_frame(|| {
                let dir = save_fixture_dir();
                let csv = dir.join("harbour.csv");
                std::fs::write(&csv, "station,reading\nnorth,12\nsouth,31\n")
                    .expect("the fixture writes");
                let boot = Boot::data_file(csv.to_str().expect("utf-8")).expect("the file opens");
                let mut win = Window {
                    app: Box::new(
                        MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
                            .running_with(Some(brightfield_shell::run::Runner::at(env!(
                                "CARGO_BIN_EXE_brightfield-shell"
                            )))),
                    ),
                    ..Window::open(Boot::empty())
                };
                win.settle();
                confirm_chart_verb(&mut win, "run-protocol");
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
                while win.app.run_in_progress() {
                    assert!(std::time::Instant::now() < deadline, "the run hung");
                    win.settle();
                }
                std::fs::write(
                    dir.join("tests.yaml"),
                    "- name: smoke\n  risk: Readings vanish\n  checks:\n    - SELECT * FROM harbour WHERE reading < 0\n",
                )
                .expect("tests.yaml writes");
                win.settle();
                confirm_chart_verb(&mut win, longname);
                let test_deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
                while win.app.tests_in_progress() {
                    assert!(
                        std::time::Instant::now() < test_deadline,
                        "run-protocol-tests hung"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(25));
                    win.run(vec![Vec::new()]);
                }
                win.settle();
                assert_eq!(
                    win.app.protocol_tests().counts(),
                    (1, 0, 0),
                    "run-protocol-tests did not record a passing test"
                );
                let _ = std::fs::remove_dir_all(&dir);
            }),
            // read-file's verb is the sources browser's, over a Protocol
            // Brightfield made of a data file: what is read back is the browser
            // over the window, which a verb that reached no handler does not open.
            "open-sources-browser" => own_frame(|| {
                // The Protocols folder is the scenes' one, which
                // `every_window_verb_on_the_chart_palette_acts_from_it` reads
                // on a thread of its own, perhaps at the same time: repointing
                // the process-wide variable here would leave that test a
                // folder this arm deletes.
                scenes::scratch();
                let dir = save_fixture_dir();
                let csv = dir.join("harbour.csv");
                std::fs::write(&csv, "station,reading\nnorth,12\nsouth,31\n")
                    .expect("the fixture writes");
                let mut win = Window {
                    app: Box::new(
                        MeridianApp::headless_with_layout(
                            Boot::empty(),
                            default_layout(),
                            Mode::Light,
                        )
                        .running_with(Some(
                            brightfield_shell::run::Runner::at(env!(
                                "CARGO_BIN_EXE_brightfield-shell"
                            )),
                        )),
                    ),
                    ..Window::open(Boot::empty())
                };
                win.settle();
                win.app
                    .open_queue()
                    .push(brightfield_shell::open_queue::OpenRequest::Path(csv));
                win.settle();
                assert!(
                    win.app.own_protocol().is_some(),
                    "the open made no Protocol"
                );
                // Confirming the row puts the browser where the palette was, so
                // `confirm_chart_verb`'s closed palette is not what is read here.
                win.key(egui::Key::Space);
                assert_eq!(win.app.open_overlay(), Some("palette"));
                win.settle();
                win.type_text(longname);
                win.key(egui::Key::Enter);
                win.settle();
                assert_eq!(
                    win.app.open_overlay(),
                    Some("sources-browser"),
                    "open-sources-browser opened no sources browser"
                );
                let _ = std::fs::remove_dir_all(&dir);
            }),
            // An operation's verb, over a data file in a directory this test
            // owns, with the grid's cursor on a cell. What is read back is that
            // the operation started, or said on the status band what it needs:
            // a verb that reached no handler does neither.
            verb if brightfield_shell::operation_ui::by_verb(verb).is_some() => own_frame(|| {
                let dir = save_fixture_dir();
                let csv = dir.join("harbour.csv");
                std::fs::write(
                    &csv,
                    "station,reading\nnorth,12\nsouth,31\neast,7\nwest,52\n",
                )
                .expect("the fixture writes");
                let mut win = Window::open(
                    Boot::data_file(csv.to_str().expect("utf-8")).expect("the file opens"),
                );
                win.settle();
                win.app.chart_doc_mut().grid_cursor =
                    Some(brightfield_shell::data_grid::GridCursor { row: 0, col: 0 });
                win.settle();
                // An operation this one-table file cannot start (a fill with
                // no missing values, a join with no second table) is greyed
                // with the sentence its key says, and refuses to run, as a
                // greyed row does.
                if let Some(brightfield_keys::Availability::Missing(sentence)) =
                    win.app.availability_of(verb)
                {
                    win.key(egui::Key::Space);
                    win.settle();
                    assert!(
                        win.app
                            .open_palette_missing()
                            .contains(&(verb, sentence.clone())),
                        "{verb} cannot start here and its row is not greyed with {sentence:?}"
                    );
                    let _ = std::fs::remove_dir_all(&dir);
                    return;
                }
                win.key(egui::Key::Space);
                assert_eq!(win.app.open_overlay(), Some("palette"));
                win.settle();
                win.type_text(verb);
                win.key(egui::Key::Enter);
                win.settle();
                assert_ne!(
                    win.app.open_overlay(),
                    Some("palette"),
                    "confirming {verb} did not close the palette"
                );
                let doc = win.app.chart_doc();
                assert!(
                    doc.foot_asking().is_some()
                        || doc.making().is_some()
                        || doc.typed_steps().iter().any(|s| s.operation.is_some())
                        || win.app.open_overlay() == Some("destination")
                        || win.app.operation_said().is_some(),
                    "{verb} started no operation and said nothing"
                );
                let _ = std::fs::remove_dir_all(&dir);
            }),
            // A built packaged operator's verb, over a data file in a directory
            // this test owns, with the grid's cursor on a cell. Confirming it
            // from the chart palette starts the operator form (or reports its
            // pending arc description / refusal on the status band).
            verb if brightfield_shell::operator_ui::by_verb(verb).is_some() => own_frame(|| {
                let dir = save_fixture_dir();
                let csv = dir.join("harbour.csv");
                std::fs::write(
                    &csv,
                    "station,reading\nnorth,12\nsouth,31\neast,7\nwest,52\n",
                )
                .expect("the fixture writes");
                let mut win = Window::open(
                    Boot::data_file(csv.to_str().expect("utf-8")).expect("the file opens"),
                );
                win.settle();
                win.app.chart_doc_mut().grid_cursor =
                    Some(brightfield_shell::data_grid::GridCursor { row: 0, col: 0 });
                win.settle();
                if let Some(brightfield_keys::Availability::Missing(sentence)) =
                    win.app.availability_of(verb)
                {
                    win.key(egui::Key::Space);
                    win.settle();
                    assert!(
                        win.app
                            .open_palette_missing()
                            .contains(&(verb, sentence.clone())),
                        "{verb} cannot start here and its row is not greyed with {sentence:?}"
                    );
                    let _ = std::fs::remove_dir_all(&dir);
                    return;
                }
                confirm_chart_verb(&mut win, verb);
                win.settle();
                assert!(
                    win.app.making_operator().is_some()
                        || win.app.spine_pick().is_some()
                        || win.app.open_overlay() == Some("destination")
                        || win.app.operation_said().is_some(),
                    "{verb} started no operator and said nothing"
                );
                let _ = std::fs::remove_dir_all(&dir);
            }),
            verb if brightfield_shell::share_door::Want::from_verb(verb).is_some() => {
                own_frame(|| {
                    let want = brightfield_shell::share_door::Want::from_verb(verb)
                        .expect("matched above");
                    let dir = save_fixture_dir();
                    let csv = dir.join("harbour.csv");
                    std::fs::write(
                        &csv,
                        "station,reading\nnorth,12\nsouth,31\neast,7\nwest,52\n",
                    )
                    .expect("the fixture writes");
                    let mut win = Window::open(
                        Boot::data_file(csv.to_str().expect("utf-8")).expect("the file opens"),
                    );
                    win.settle();
                    if win.app.canvas_holds().view()
                        == Some(brightfield_shell::protocol::NodeView::Grid)
                    {
                        win.app.open_queue().ask_verb("show-chart");
                        win.settle();
                    }
                    win.commands.clear();
                    confirm_chart_verb(&mut win, verb);
                    let opened: Vec<_> = win
                        .commands
                        .iter()
                        .filter_map(|c| match c {
                            egui::OutputCommand::OpenUrl(open) => Some(open.clone()),
                            _ => None,
                        })
                        .collect();
                    assert_eq!(
                        opened,
                        vec![egui::OpenUrl::new_tab(
                            brightfield_shell::share_door::door_url(want)
                        )],
                        "{verb} did not open its door URL"
                    );
                    let _ = std::fs::remove_dir_all(&dir);
                })
            }
            "share" => own_frame(|| {
                // Share opens its menu below the title band's Share button:
                // confirming it from the palette swaps the palette for the
                // menu, which draws its rows.
                let mut win = Window::live_chart("scatter.yaml");
                win.key(egui::Key::Space);
                assert_eq!(win.app.open_overlay(), Some("palette"));
                win.settle();
                win.type_text(longname);
                win.key(egui::Key::Enter);
                win.settle();
                assert_eq!(
                    win.app.open_overlay(),
                    Some("share-menu"),
                    "share opened no Share menu"
                );
                assert!(
                    !win.app.share_menu_rows().is_empty(),
                    "the Share menu drew no rows"
                );
            }),
            verb if brightfield_keys::ribbon::RIBBON_VERBS.contains(&verb) => own_frame(|| {
                let dir = save_fixture_dir();
                let csv = dir.join("harbour.csv");
                std::fs::write(&csv, "station,reading\nnorth,12\nsouth,31\n")
                    .expect("the fixture writes");
                let mut win = Window::open(
                    Boot::data_file(csv.to_str().expect("utf-8")).expect("the file opens"),
                );
                win.settle();
                // Away from the tab the verb selects first, so choosing it is
                // seen to move the ribbon.
                let away = if verb == "show-context-tab" {
                    "show-model-tab"
                } else {
                    "show-context-tab"
                };
                confirm_chart_verb(&mut win, away);
                let before = win.app.ribbon();
                confirm_chart_verb(&mut win, verb);
                assert_ne!(win.app.ribbon(), before, "{verb} did not move the ribbon");
                let _ = std::fs::remove_dir_all(&dir);
            }),
            // The window's own verbs are proved by
            // `every_window_verb_on_the_chart_palette_acts_from_it`, on a
            // test thread of their own: this test's frame already holds a
            // window for each arm above, and one more window's frames on top
            // of it overflow the thread's stack.
            verb if window_verb_proof(verb).is_some() => {}
            other => panic!(
                "{other} is listed on the chart palette with no dispatch proof in \
                 this sweep — add a case above before adding it to CHART_PALETTE_VERBS"
            ),
        }
    }
}

// ---------------------------------------------------------------------------
// The window's own verbs on the chart palette
// ---------------------------------------------------------------------------

/// The proof that the window's own `verb` acts when chosen from the chart
/// palette, for the verbs the sweep chooses over a data file's dashboard,
/// where the Protocol palette's sweep chooses them over the graph
/// (`every_row_the_protocol_palette_offers_as_enabled_does_something_when_chosen`).
/// A verb with no proof here and no arm in
/// [`every_chart_palette_candidate_actually_dispatches`] fails that sweep.
fn window_verb_proof(verb: &str) -> Option<fn(&str)> {
    Some(match verb {
        "toggle-outline-rail" => outline_toggle_takes_focus,
        "cycle-spine-width" => spine_width_cycles,
        "toggle-inspector-rail" | "toggle-console" => rail_toggle_folds_or_opens,
        "open-run-log" | "open-run-quality" | "open-chart-versions" | "open-protocol-tests" => {
            console_tab_opens
        }
        "show-grid" => grid_takes_the_canvas,
        "show-chart" => chart_takes_the_canvas_back,
        "new-chart" => new_chart_draws_the_four_square,
        "step-back" => step_back_peels_exploratory_move,
        "relate" => relate_brings_the_model_back,
        "next-place" | "prev-place" => place_walk_moves,
        "close-place" => close_place_closes,
        "quick-open"
        | "new-protocol"
        | "open-preferences"
        | "open-downloaded-assets"
        | "open-credentials" => opens_its_overlay,
        "open" => open_raises_the_picker,
        "rename-protocol" => rename_opens_the_name_field,
        "untrust-protocol" => untrust_reopens_restricted,
        "quit" => quit_closes,
        "show-stored-values" => stored_values_show,
        "copy-cell" | "copy-row" | "copy-column" | "copy-rows" => copy_reaches_the_clipboard,
        "mark-row-selected" | "mark-row-flagged" | "mark-row-starred" => mark_goes_on_the_row,
        "mark-rows-shown" | "show-marked-rows" => marks_list_opens,
        "paste-table" => paste_asks_for_the_clipboard,
        "open-protocol-versions" => protocol_versions_are_listed,
        "add-check" => add_check_opens_the_form,
        "derive-by-example" => derive_by_example_opens_the_form,
        "add-command-step" => add_command_step_opens_the_form,
        _ => return None,
    })
}

/// **Each of the window's own verbs on the chart palette acts when chosen
/// there**: the rails, the console and its tabs, the grid's stored values, the open places, the node's
/// activities and New chart, the check, by-example and command forms, quick open, and the
/// Protocol's open, new, rename, untrust, Preferences and Quit. Each is chosen through the palette's keys on
/// a window where it has work, and the state it is documented to change is
/// read. The verbs are the palette's own list, filtered to the ones
/// [`window_verb_proof`] proves, and the count is held so a proof that stops
/// matching a listed verb is not passed over.
#[test]
fn every_window_verb_on_the_chart_palette_acts_from_it() {
    let proved: Vec<&str> = chart_palette_candidates()
        .into_iter()
        .filter(|verb| window_verb_proof(verb).is_some())
        .collect();
    assert_eq!(
        proved.len(),
        40,
        "the chart palette lists another set of the window's verbs: {proved:?}"
    );
    for verb in proved {
        window_verb_proof(verb).expect("filtered above")(verb);
    }
}

/// The rows on the canvas with the grid's cursor on a cell.
fn on_a_grid_cell() -> scenes::Window {
    let mut win = scenes::data_file();
    assert_eq!(choose_on_chart_palette(&mut win, "show-grid"), None);
    assert!(scenes::click_a_grid_cell(&mut win), "no cell took a click");
    win
}

fn copy_reaches_the_clipboard(verb: &str) {
    let mut win = on_a_grid_cell();
    win.commands.clear();
    assert_eq!(choose_on_chart_palette(&mut win, verb), None);
    assert!(
        win.commands
            .iter()
            .any(|c| matches!(c, egui::OutputCommand::CopyText(text) if !text.is_empty())),
        "{verb} put nothing on the clipboard"
    );
}

fn mark_goes_on_the_row(verb: &str) {
    let mut win = on_a_grid_cell();
    assert_eq!(choose_on_chart_palette(&mut win, verb), None);
    assert_eq!(
        win.app.chart_doc().row_marks().here().len(),
        1,
        "{verb} marked no row: {}",
        win.said()
    );
}

fn marks_list_opens(verb: &str) {
    let mut win = on_a_grid_cell();
    assert_eq!(choose_on_chart_palette(&mut win, "mark-row-flagged"), None);
    assert_eq!(
        choose_on_chart_palette(&mut win, verb),
        Some("marks"),
        "{verb} opened no list"
    );
}

fn paste_asks_for_the_clipboard(verb: &str) {
    let mut win = scenes::data_file();
    win.viewport_commands.clear();
    assert_eq!(choose_on_chart_palette(&mut win, verb), None);
    assert!(
        win.viewport_commands
            .contains(&egui::ViewportCommand::RequestPaste),
        "{verb} did not ask for the clipboard"
    );
}

fn protocol_versions_are_listed(verb: &str) {
    let mut win = scenes::data_file();
    assert_eq!(choose_on_chart_palette(&mut win, verb), None);
    win.settle();
    assert!(
        !win.app.rail_is_collapsed(LEDGER_RAIL) && win.app.chart_doc().versions().lists_protocol(),
        "{verb} did not list the Protocol's versions: {:?}",
        win.app.chart_doc().versions().listing()
    );
}

fn stored_values_show(verb: &str) {
    let mut win = scenes::data_file();
    assert!(!brightfield_shell::data_grid::showing_stored(&win.ctx));
    assert_eq!(choose_on_chart_palette(&mut win, verb), None);
    assert!(
        brightfield_shell::data_grid::showing_stored(&win.ctx),
        "{verb} did not turn the grid to its stored values"
    );
}

fn add_check_opens_the_form(verb: &str) {
    let mut win = scenes::data_file();
    // Switch canvas to the grid so `add-check`'s `GridRows` need is met.
    assert_eq!(choose_on_chart_palette(&mut win, "show-grid"), None);
    assert!(win.app.making_check().is_none());
    assert_eq!(choose_on_chart_palette(&mut win, verb), None);
    assert!(
        win.app.making_check().is_some(),
        "{verb} did not open the check form in the inspector"
    );
}

fn add_command_step_opens_the_form(verb: &str) {
    let mut win = scenes::data_file();
    assert!(win.app.making_command().is_none());
    assert_eq!(choose_on_chart_palette(&mut win, verb), None);
    assert!(
        win.app.making_command().is_some(),
        "{verb} did not open the command form in the inspector"
    );
}

fn derive_by_example_opens_the_form(verb: &str) {
    let mut win = scenes::data_file();
    // Switch canvas to the grid so `derive-by-example`'s `GridRows` need is met.
    assert_eq!(choose_on_chart_palette(&mut win, "show-grid"), None);
    assert!(win.app.making_by_example().is_none());
    assert_eq!(choose_on_chart_palette(&mut win, verb), None);
    assert!(
        win.app.making_by_example().is_some(),
        "{verb} did not open the derive-by-example form in the inspector"
    );
}

fn step_back_peels_exploratory_move(verb: &str) {
    let mut win = scenes::data_file();
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("\"house_age\" >= 20".to_string()),
            order: None,
        });
    win.settle();
    assert!(win.app.chart_doc().grid_view_unrecorded());
    assert_eq!(choose_on_chart_palette(&mut win, verb), None);
    assert!(
        !win.app.chart_doc().grid_view_unrecorded(),
        "{verb} did not peel off the pending grid filter"
    );
}

fn outline_toggle_takes_focus(verb: &str) {
    let mut win = scenes::data_file();
    let outline = brightfield_workbench::PaneKey::new(brightfield_shell::protocol::OUTLINE);
    assert_ne!(win.app.focused_pane(), Some(outline));
    assert_eq!(choose_on_chart_palette(&mut win, verb), None);
    assert_eq!(
        win.app.focused_pane(),
        Some(outline),
        "{verb} did not take focus to the Outline"
    );
}

fn spine_width_cycles(verb: &str) {
    let mut win = scenes::data_file();
    let before = win.app.spine_width();
    assert_eq!(choose_on_chart_palette(&mut win, verb), None);
    assert_eq!(
        win.app.spine_width(),
        before.next(),
        "{verb} did not cycle the spine width"
    );
}

fn rail_toggle_folds_or_opens(verb: &str) {
    let mut win = scenes::data_file();
    let rail = if verb == "toggle-console" {
        LEDGER_RAIL
    } else {
        INSPECTOR_RAIL
    };
    let before = win.app.rail_is_collapsed(rail);
    assert_eq!(choose_on_chart_palette(&mut win, verb), None);
    assert_ne!(
        win.app.rail_is_collapsed(rail),
        before,
        "{verb} did not fold or open its rail"
    );
}

fn console_tab_opens(verb: &str) {
    let mut win = scenes::data_file();
    assert_eq!(choose_on_chart_palette(&mut win, verb), None);
    let want = match verb {
        "open-run-log" => "Run log",
        "open-run-quality" => "Problems",
        "open-protocol-tests" => "Tests",
        _ => "Versions",
    };
    assert!(
        !win.app.rail_is_collapsed(LEDGER_RAIL),
        "{verb} left the console closed"
    );
    assert_eq!(
        win.app.rail_pane_title(LEDGER_RAIL).as_deref(),
        Some(want),
        "{verb} opened the console on the wrong tab"
    );
}

fn grid_takes_the_canvas(verb: &str) {
    let mut win = data_file_with_two_places();
    assert_ne!(
        win.app.canvas_holds().view(),
        Some(brightfield_shell::protocol::NodeView::Grid),
        "precondition: canvas holds the dashboard before {verb}"
    );
    assert_eq!(choose_on_chart_palette(&mut win, verb), None);
    assert_eq!(
        win.app.canvas_holds().view(),
        Some(brightfield_shell::protocol::NodeView::Grid),
        "{verb} did not put the grid on the canvas"
    );
}

fn chart_takes_the_canvas_back(verb: &str) {
    let mut win = scenes::data_file();
    assert_eq!(
        win.app.canvas_holds().view(),
        Some(brightfield_shell::protocol::NodeView::Grid),
        "precondition: data file opens on the grid before {verb}"
    );
    assert_eq!(choose_on_chart_palette(&mut win, verb), None);
    assert_ne!(
        win.app.canvas_holds().view(),
        Some(brightfield_shell::protocol::NodeView::Grid),
        "{verb} left the grid on the canvas"
    );
}

fn new_chart_draws_the_four_square(verb: &str) {
    let mut win = scenes::data_file();
    assert_eq!(choose_on_chart_palette(&mut win, verb), None);
    assert!(
        win.app.four_square_cells().is_some(),
        "{verb} drew no suggestion four-square"
    );
}

/// Two sources open the model; a table's grid opened from it puts the model
/// behind the grid, where the chart palette opens and Relate brings the model
/// back.
fn relate_brings_the_model_back(verb: &str) {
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
    assert_eq!(choose_on_chart_palette(&mut win, verb), None);
    assert!(
        !win.app.is_model_behind_grid(),
        "{verb} left the model behind the grid"
    );
}

/// Of two places, the one after the current and the one before it are both
/// the other.
fn place_walk_moves(verb: &str) {
    let mut win = data_file_with_two_places();
    assert_eq!(choose_on_chart_palette(&mut win, verb), None);
    assert_eq!(
        win.app.open_places().current(),
        Some(0),
        "{verb} did not move to the other place"
    );
}

fn close_place_closes(verb: &str) {
    let mut win = data_file_with_two_places();
    assert_eq!(choose_on_chart_palette(&mut win, verb), None);
    assert_eq!(
        win.app.open_places().places().len(),
        1,
        "{verb} closed no place"
    );
}

fn opens_its_overlay(verb: &str) {
    let mut win = scenes::data_file();
    let want = match verb {
        "open-preferences" => "preferences",
        "open-downloaded-assets" => "downloaded-assets",
        "open-credentials" => "credentials",
        other => other,
    };
    assert_eq!(
        choose_on_chart_palette(&mut win, verb),
        Some(want),
        "{verb} opened no {want}"
    );
    if verb == "quick-open" {
        assert!(
            !win.app.quick_open_rows().is_empty(),
            "{verb} listed no table"
        );
    }
}

fn open_raises_the_picker(verb: &str) {
    let mut win = scenes::data_file();
    let before = win.app.picker_asks();
    assert_eq!(choose_on_chart_palette(&mut win, verb), None);
    assert!(win.app.picker_asks() > before, "{verb} raised no picker");
}

fn rename_opens_the_name_field(verb: &str) {
    let mut win = scenes::data_file();
    assert_eq!(choose_on_chart_palette(&mut win, verb), None);
    assert_eq!(
        win.app.place_field(),
        Some(brightfield_shell::window::PlaceField::Name),
        "{verb} did not open the Protocol's name field"
    );
}

fn untrust_reopens_restricted(verb: &str) {
    let mut win = scenes::data_file();
    assert!(
        win.app.restricted().is_none(),
        "the made Protocol opened restricted"
    );
    assert_eq!(choose_on_chart_palette(&mut win, verb), None);
    win.settle();
    assert!(
        win.app.restricted().is_some(),
        "{verb} did not open the Protocol again restricted"
    );
}

fn quit_closes(verb: &str) {
    let mut win = scenes::data_file();
    assert_eq!(choose_on_chart_palette(&mut win, verb), None);
    assert!(
        win.app.is_closing(),
        "{verb} did not close a window with nothing to lose"
    );
}

fn empty_test_op_defaults(
    _: &brightfield_shell::operator_ui::OperatorBegin<'_>,
) -> std::collections::BTreeMap<String, serde_json::Value> {
    std::collections::BTreeMap::new()
}

fn test_op_name(draft: &brightfield_shell::operator_ui::OperatorDraft) -> String {
    brightfield_shell::operator_ui::slug_step_name(&draft.op_name)
}

static OVERLAY_TEST_FETCH: brightfield_shell::operator_ui::OperatorUi =
    brightfield_shell::operator_ui::OperatorUi {
        op_name: "http_fetch",
        op_ref: "http_fetch@1",
        verb: "op-http-fetch",
        stage: brightfield_keys::ribbon::Stage::Connect,
        icon: "download",
        start: brightfield_shell::operator_ui::OperatorStart::Protocol,
        binding_specs: &[],
        defaults: empty_test_op_defaults,
        field_widget: None,
        check: None,
        full_edition: false,
        name_rule: test_op_name,
        follow: None,
        notes: None,
    };

#[test]
fn operator_slot_availability_tracks_editable_protocol_and_trust() {
    use brightfield_keys::Availability;
    use brightfield_shell::operator_ui::{self, OperatorUi};

    // `parquet_export` is a built production Table-scoped slot; `http_fetch` is
    // registered via `with_test_slots` to cover Protocol-scoped availability too.
    static SLOTS: [&OperatorUi; 1] = [&OVERLAY_TEST_FETCH];
    operator_ui::with_test_slots(&SLOTS, || {
        // Standalone chart has no editable Protocol: both operator slots are unavailable
        // and name themselves by their catalogue titles.
        let standalone = Window::live_chart("scatter.yaml");
        assert!(!standalone.app.has_editable_protocol());
        let fetch_missing = standalone
            .app
            .availability_of("op-http-fetch")
            .expect("op-http-fetch registered");
        assert!(
            matches!(fetch_missing, Availability::Missing(ref s) if s.contains("Fetch a file over HTTP")),
            "standalone chart should refuse op-http-fetch by catalogue title: {fetch_missing:?}"
        );
        let export_missing = standalone
            .app
            .availability_of("op-parquet-export")
            .expect("op-parquet-export registered");
        assert!(
            matches!(export_missing, Availability::Missing(ref s) if s.contains("Export to Parquet")),
            "standalone chart should refuse op-parquet-export by catalogue title: {export_missing:?}"
        );

        // Data-file Protocol opens on a trusted grid: both Protocol-scoped and Table-scoped
        // operators are available.
        let mut win = scenes::data_file();
        assert!(win.app.has_editable_protocol());
        assert_eq!(
            win.app.availability_of("op-http-fetch"),
            Some(Availability::Available)
        );
        assert_eq!(
            win.app.availability_of("op-parquet-export"),
            Some(Availability::Available)
        );
        assert!(
            chart_palette_verbs().contains(&"op-parquet-export"),
            "chart_palette_verbs must include built operator slots"
        );
        assert!(
            chart_palette_verbs().contains(&"op-http-fetch"),
            "chart_palette_verbs must include Protocol-scoped operator slots"
        );

        // Untrusting the Protocol revokes EditableProtocol and refuses operator slots
        // with the trust-specific sentence rather than the generic EditableProtocol default.
        assert_eq!(choose_on_chart_palette(&mut win, "untrust-protocol"), None);
        win.settle();
        assert!(!win.app.has_editable_protocol());
        let untrusted_fetch = win
            .app
            .availability_of("op-http-fetch")
            .expect("op-http-fetch registered");
        let expected_trust_sentence =
            brightfield_keys::Need::Condition(brightfield_keys::Condition::Trusted)
                .default_sentence()
                .replace("{command}", "Fetch a file over HTTP");
        let generic_editable_sentence =
            brightfield_keys::Need::Condition(brightfield_keys::Condition::EditableProtocol)
                .default_sentence()
                .replace("{command}", "Fetch a file over HTTP");
        assert_ne!(expected_trust_sentence, generic_editable_sentence);
        assert_eq!(
            untrusted_fetch,
            Availability::Missing(expected_trust_sentence),
            "untrusted Protocol must refuse op-http-fetch with the trust sentence, not the generic EditableProtocol default"
        );
    });
}

/// A toast painted at the bottom-right corner lets pointer clicks pass through
/// to the control beneath it: clicking on a live toast's drawn text lands on
/// the underlying Columns row and opens its card while the toast is still
/// showing.
#[test]
fn clicking_a_control_under_a_toast_lands_on_the_control() {
    let csv =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/california_housing_sample.csv");
    let boot = Boot::data_file(csv.to_str().expect("utf-8 fixture path")).expect("open fixture");
    let mut win = scenes::Window::open_with_runner(boot, None);
    // Size the window so the Columns tab in the right rail extends behind the
    // bottom-right corner where a toast paints.
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 530.0));
    win.settle();

    // Trigger a real confirmation toast through the window.
    win.choose(brightfield_shell::grid_copy::COPY_ROWS);
    assert_eq!(
        win.app.toasts().len(),
        1,
        "expected one live toast after copy-rows"
    );

    let (toast_rect, toast_text) = win
        .drawn
        .iter()
        .find(|(_, text)| text.starts_with("Copied "))
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "expected a drawn toast starting with 'Copied '; drew {:?}",
                win.drawn
            )
        });

    let (column, row_rect, overlap) = win
        .app
        .column_explorer_drawn()
        .expect("Columns tab drew in the right rail")
        .rows
        .iter()
        .find_map(|row| {
            let overlap = row.rect.intersect(toast_rect);
            (overlap.width() > 2.0 && overlap.height() > 2.0)
                .then(|| (row.column.clone(), row.rect, overlap))
        })
        .unwrap_or_else(|| {
            panic!(
                "no Columns row overlapped toast {toast_text:?} at {toast_rect:?}; rows: {:?}",
                win.app.column_explorer_drawn().map(|d| {
                    d.rows
                        .iter()
                        .map(|r| (&r.column, r.rect))
                        .collect::<Vec<_>>()
                })
            )
        });
    assert!(
        !win.app.column_explorer_state().open.contains(&column),
        "{column} started open before clicking"
    );

    let click_at = overlap.center();
    assert!(
        toast_rect.contains(click_at) && row_rect.contains(click_at),
        "click point {click_at:?} must lie inside both toast {toast_rect:?} and row {row_rect:?}"
    );
    win.click(click_at);

    assert_eq!(
        win.app.toasts().len(),
        1,
        "the toast must still be alive when the click lands"
    );
    assert!(
        win.app.column_explorer_state().open.contains(&column),
        "clicking {click_at:?} through toast {toast_text:?} ({toast_rect:?}) did not open \
         Columns row {column:?} ({row_rect:?})"
    );
}
