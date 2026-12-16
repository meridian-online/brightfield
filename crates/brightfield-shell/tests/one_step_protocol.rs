//! **What a data file opens as, on the side of the window that is not the
//! picture**: one SQL step, one table, and the table's own columns in the
//! navigator rail.
//!
//! The dashboard half of opening a file is held by `tests/data_file.rs` and
//! `tests/dashboard_baseline.rs`. What is held here is the other document —
//! the Protocol brightfield writes and never runs — and the three surfaces it
//! fills: the navigator rail's outline, the Steps pane, and the inspector rail
//! when a tile is clicked. Plus the two things that make it durable: a spec the
//! pinned `arc` loader accepts, and a front door that lists it afterwards.
//!
//! # The fixtures are written at test time
//!
//! Every test here opens a real file through DuckDB, and Save writes beside
//! that file — so a committed fixture would mean a test that dirties the
//! checkout it runs in. Each test builds its own directory and removes it.
//!
//! # What the type beside a column is, in a test binary
//!
//! `LoadOptions::packaged` looks for a FineType bundle beside the running
//! executable and a `cargo test` binary has none, so every column here arrives
//! `SemanticType::NotAsked` and its DuckDB type is what the generator chose the
//! tile from — the same fact `tests/dashboard_baseline.rs` records for the
//! picture. So the assertions below compare the rail's note against
//! `Tile::chosen_by`, which is *what decided this tile*, rather than against a
//! label that would be present only on a machine carrying a bundle. A build
//! that does carry one fails these by naming the label it found, which is the
//! right way round.
//!
//! That leaves the *labelled* branch — the one a packaged build takes for every
//! column — unreached by anything an engine can produce here.
//! [`a_labelled_column_sends_its_leaf_to_the_rail_and_its_whole_label_to_the_inspector`]
//! reaches it without a bundle, by handing the generator a
//! [`ColumnProfile`](brightfield_engine::ColumnProfile) that carries a label
//! and driving the real inspector over the result.
//!
//! # What is read back is what the frame painted
//!
//! Where a claim is about a rail, it is asserted against the galleys the frame
//! handed the painter — [`Window::drawn_text`] — rather than against the
//! document field the rail is drawn from. Both were true in the round of this
//! file that was refused, and only one of them is what a person sees: the
//! inspector's whole column block could be deleted and every
//! document-field assertion would stay green.

use std::path::{Path, PathBuf};

use crate::support::harness::button as button_at;
use brightfield_engine::semantic::ValueCheck;
use brightfield_engine::{ColumnProfile, SemanticType};
use brightfield_protocol::contract::Outcome;
use brightfield_protocol::contract_graph::RunView;
use brightfield_protocol::layout::Flow;
use brightfield_shell::dashboard::{ChosenBy, Dashboard};
use brightfield_shell::design::Mode;
use brightfield_shell::one_step::{self, OneStepProtocol};
use brightfield_shell::protocol::SpineRole;
use brightfield_shell::startup::{default_layout, opening_boot};
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_shell::{data_file, protocol};
use brightfield_workbench::RunState;

/// Point the Protocols folder and the config directory at scratch folders of this process's,
/// before anything reads them, so the front door these tests draw lists what the tests made and
/// not what is in the home directory, and nothing is written there.
fn hermetic() {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-one-step-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "protocols"] {
            std::fs::create_dir_all(root.join(sub)).expect("a scratch folder");
        }
        std::env::set_var(
            brightfield_shell::startup::CONFIG_DIR_VAR,
            root.join("config"),
        );
        std::env::set_var(
            brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR,
            root.join("protocols"),
        );
        root
    });
}

/// A directory of this test's own, removed when the test ends.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        hermetic();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dir =
            std::env::temp_dir().join(format!("bf-one-step-{name}-{}-{nanos}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp directory for the fixture");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn write(&self, name: &str, contents: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, contents).expect("the fixture writes");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Four columns, three of which earn a tile: a `VARCHAR` of stations ranked, a
/// `BIGINT` of readings binned, a `DOUBLE` of depths binned — and a `survey`
/// column of one distinct value, which a picture of it draws as a single bar,
/// so the generator declines it.
///
/// The declined column is the point of the fourth: the navigator rail lists the
/// **table's** columns, not the dashboard's tiles, so a column with no picture
/// still has a row.
const HARBOUR_CSV: &str = "station,reading,depth,survey\n\
                           north,12,4.5,autumn\n\
                           north,18,6.0,autumn\n\
                           south,31,2.5,autumn\n\
                           south,44,9.5,autumn\n\
                           east,7,1.0,autumn\n\
                           east,25,7.5,autumn\n\
                           west,52,3.0,autumn\n\
                           west,63,8.0,autumn\n";

/// [`HARBOUR_CSV`]'s columns reordered so the **declined** one comes first.
///
/// The order is the assertion. `wire_columns` hands the chart document one
/// entry per tile in the composition's plot order; building that list by
/// filtering the *column* list instead is indistinguishable from it right up
/// until a column with no tile sits ahead of one that has a picture, at which
/// point index 0 is `survey` and plot 0 draws `station`.
const DECLINED_FIRST_CSV: &str = "survey,station,reading,depth\n\
                                  autumn,north,12,4.5\n\
                                  autumn,north,18,6.0\n\
                                  autumn,south,31,2.5\n\
                                  autumn,south,44,9.5\n\
                                  autumn,east,7,1.0\n\
                                  autumn,east,25,7.5\n\
                                  autumn,west,52,3.0\n\
                                  autumn,west,63,8.0\n";

/// The columns [`HARBOUR_CSV`] declares, in the file's own order.
const HARBOUR_COLUMNS: &[&str] = &["station", "reading", "depth", "survey"];

/// The column the generator declines — one distinct value.
const DECLINED: &str = "survey";

/// A window under test, with one `egui::Context` for its whole life and one
/// screen rect. The arrangement `tests/data_file.rs` drives its gestures
/// through, so the geometry a click aims at here is the geometry that file's
/// clicks land on.
struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
}

impl Window {
    fn over(boot: Boot) -> Self {
        Self::with_layout(boot, default_layout())
    }

    fn with_layout(boot: Boot, layout: brightfield_workbench::SavedLayout) -> Self {
        hermetic();
        let mut win = Self {
            app: MeridianApp::headless_with_layout(boot, layout, Mode::Light),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 820.0)),
        };
        win.settle();
        win
    }

    fn run(&mut self, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            events,
            ..Default::default()
        };
        let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    fn key(&mut self, key: egui::Key) {
        self.run(vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::default(),
        }]);
        self.run(Vec::new());
    }

    fn type_text(&mut self, text: &str) {
        self.run(vec![egui::Event::Text(text.to_owned())]);
        self.run(Vec::new());
    }

    /// Every string this window's next frame hands the painter **inside
    /// `rect`** — the device for asking what one rail drew rather than what
    /// the window drew.
    fn drawn_text_in(&mut self, rect: egui::Rect) -> Vec<String> {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            ..Default::default()
        };
        let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        let mut text = Vec::new();
        for clipped in &out.shapes {
            collect_text_in(&clipped.shape, rect, &mut text);
        }
        text
    }

    /// Pick rail `id`'s `index`-th name, at the place a pointer would find it.
    fn pick_rail_tab(&mut self, id: brightfield_workbench::arrangement::RegionId, index: usize) {
        let at = self
            .app
            .rail_name_rect(id, index)
            .expect("the rail drew that name")
            .center();
        self.run(vec![
            egui::Event::PointerMoved(at),
            button_at(at, true),
            button_at(at, false),
        ]);
        self.settle();
    }

    /// Click rail `id`'s collapse control, at the place a pointer would find
    /// it — the caret that reopens a stub, or closes an open rail.
    fn click_rail_caret(&mut self, id: brightfield_workbench::arrangement::RegionId) {
        let at = self
            .app
            .rail_collapse_rect(id)
            .expect("the rail drew its collapse control")
            .center();
        self.run(vec![
            egui::Event::PointerMoved(at),
            button_at(at, true),
            button_at(at, false),
        ]);
        self.settle();
    }

    /// [`Self::click_rail_caret`], called where rail `id` last drew collapsed
    /// to its stub — read off the drawn width against the stub's own measure,
    /// so a caller that does not know which default a fixture opened with can
    /// still ask for the rail open.
    fn reopen_if_collapsed(&mut self, id: brightfield_workbench::arrangement::RegionId) {
        let width = self.app.region_rect(id).expect("the rail drew").width();
        if (width - brightfield_workbench::chrome::rail_selector_height()).abs() < 0.5 {
            self.click_rail_caret(id);
        }
    }

    /// Every string this window's next frame hands the painter.
    ///
    /// Read off the frame's own shapes rather than off a document field,
    /// because the claim is about what a person sees — `one_window.rs` and
    /// `front_door.rs` read their rails the same way and for the same reason.
    fn drawn_text(&mut self) -> Vec<String> {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            ..Default::default()
        };
        let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        let mut text = Vec::new();
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut text);
        }
        text
    }

    /// **Save, through the gesture a person has.** Open the chart command
    /// palette with `space`, type the verb's longname (an exact match ranks
    /// first) and confirm with enter — `overlay_wiring.rs`'s
    /// `confirm_chart_verb`, which is the path that sweep drives each chart
    /// verb through.
    ///
    /// Calling `MeridianApp::save_protocol` directly is what the refused round
    /// of this file did, and it proved the method rather than the product: no
    /// gesture in the shipped app produced the verb, so replacing the call
    /// with a no-op left the suite green.
    fn save_through_the_palette(&mut self) {
        assert!(
            self.app.has_protocol_to_save(),
            "this window has no Protocol behind it, so the palette will not \
             offer Save and the gesture below would be typing into a list that \
             does not contain it"
        );
        self.key(egui::Key::Space);
        assert_eq!(
            self.app.open_overlay(),
            Some("palette"),
            "space did not open the chart palette"
        );
        self.settle();
        // The row is there BEFORE it is typed. What a window offers is a
        // property of that window's state, and the other half of that claim —
        // that a chart-spec window is offered a greyed row — is
        // `overlay_wiring.rs::a_chart_start_greys_save_and_run_with_their_sentences`.
        let rows = self.app.open_palette_rows();
        assert!(
            rows.iter().any(|r| r == "save-spec"),
            "the palette over a window with a Protocol does not offer Save: \
             {rows:?}"
        );
        self.type_text("save-spec");
        self.key(egui::Key::Enter);
        assert_eq!(
            self.app.open_overlay(),
            None,
            "confirming save-spec did not close the palette"
        );
        self.settle();
    }

    /// A pointer position in the middle of plot `index`'s data area, in the
    /// window coordinates the frame drew it at — `tests/data_file.rs`'s `at`,
    /// at the one fraction this file needs.
    ///
    /// Off the plot's **drawn** rect rather than off the page origin plus its
    /// place on the page: the canvas draws one page through two views, and a
    /// tile the grid pane re-homes is nowhere near where the page put it.
    /// `tests/empty_extent_navigation.rs::plot_data_point` reads the same way.
    fn middle_of(&self, index: usize) -> egui::Pos2 {
        let drawn = self.app.composed_plot_rects()[index];
        let l = &self.app.chart_doc().composed.plots[index].layout;
        #[allow(clippy::cast_possible_truncation)]
        egui::pos2(
            drawn.left() + ((l.plot_x_start() + l.plot_x_end()) / 2.0) as f32,
            drawn.top() + ((l.plot_y_start() + l.plot_y_end()) / 2.0) as f32,
        )
    }

    /// **Throw the layout switch on the grid pane's header band to its columns
    /// state**, and settle.
    ///
    /// A tiled column's own picture is on screen only with the grid
    /// transposed: untransposed the grid pane draws a table and each column's
    /// distribution is a rug in its header band, so a click aimed at a tile
    /// past the hero lands on the table. `tests/navigator_spine.rs` carries
    /// the same helper, in the shape its own harness uses.
    ///
    /// Aimed at the rect the frame recorded, and the state is read back: a
    /// miss would leave the click below selecting nothing and this file's
    /// `assert_ne!` reading two copies of the first selection.
    fn transpose_the_grid(&mut self) {
        let at = self
            .app
            .chart_doc()
            .grid_layout_switch
            .as_ref()
            .expect("the grid pane's header band drew a layout switch")
            .states
            .iter()
            .find(|(state, _)| *state == brightfield_shell::app::GridLayout::Charts)
            .expect("the switch offers a columns state")
            .1
            .center();
        self.run(vec![egui::Event::PointerMoved(at), button_at(at, true)]);
        self.run(vec![button_at(at, false)]);
        self.settle();
        assert_eq!(
            self.app.grid_layout(),
            brightfield_shell::app::GridLayout::Charts,
            "the click at {at:?} did not throw the switch, so no tile past the \
             hero is on screen"
        );
    }

    /// Press and release on plot `index` — two frames, because the chart's
    /// gesture machine is edge-triggered on the button state at the end of a
    /// frame and a press plus a release inside one frame leaves it unchanged.
    fn click_tile(&mut self, index: usize) {
        let pos = self.middle_of(index);
        self.run(vec![egui::Event::PointerMoved(pos), button_at(pos, true)]);
        self.run(vec![button_at(pos, false)]);
        self.settle();
    }
}

/// The galleys in `shape`, flattened. `Shape::Vec` nests, so a walk that reads
/// the top level and stops misses whatever a widget put inside a group.
fn collect_text(shape: &egui::epaint::Shape, into: &mut Vec<String>) {
    match shape {
        egui::epaint::Shape::Text(t) => into.push(t.galley.text().to_string()),
        egui::epaint::Shape::Vec(shapes) => {
            for s in shapes {
                collect_text(s, into);
            }
        }
        _ => {}
    }
}

/// [`collect_text`], kept to the galleys drawn inside `rect`.
fn collect_text_in(shape: &egui::epaint::Shape, rect: egui::Rect, into: &mut Vec<String>) {
    match shape {
        egui::epaint::Shape::Text(t) if rect.contains(t.pos) => {
            into.push(t.galley.text().to_string());
        }
        egui::epaint::Shape::Vec(shapes) => {
            for s in shapes {
                collect_text_in(s, rect, into);
            }
        }
        _ => {}
    }
}

/// One frame's worth of the `open-home` keystroke, cmd-shift-h. `command` and
/// `shift` are what `consume_key`'s logical match reads — mac_cmd/ctrl are
/// platform detail the pattern ignores — so this fires the same whichever
/// runner it is on. `front_door.rs`'s spelling, for the same reason.
fn press_home() -> Vec<egui::Event> {
    let modifiers = egui::Modifiers {
        command: true,
        shift: true,
        ..Default::default()
    };
    [true, false]
        .into_iter()
        .map(|pressed| egui::Event::Key {
            key: egui::Key::H,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        })
        .collect()
}

/// What the generator decided each column's type was, in the file's own order —
/// the answer the rail's note has to agree with.
fn decided_types(opened: &data_file::OpenedFile) -> Vec<(String, String)> {
    opened
        .protocol
        .columns
        .iter()
        .map(|c| {
            let tile =
                opened.dashboard.tiles().iter().find(|t| {
                    t.column() == c.column || t.paired_column() == Some(c.column.as_str())
                });
            let decided = match tile.map(brightfield_shell::dashboard::Tile::chosen_by) {
                Some(ChosenBy::Storage { type_name }) => type_name.clone(),
                Some(ChosenBy::Meaning { label, .. }) => {
                    label.rsplit('.').next().unwrap_or(label).to_string()
                }
                // A point map is chosen from the pair rather than from either
                // column's own type, so the rail falls back to each column's
                // own label — or, with no label, to its storage type.
                Some(ChosenBy::CoordinatePair { .. }) => c.label.as_deref().map_or_else(
                    || c.storage.clone(),
                    |l| l.rsplit('.').next().unwrap_or(l).to_string(),
                ),
                // A declined column has no tile, so no label chose one for it;
                // the rail shows what the engine stored it as.
                None => c.storage.clone(),
            };
            (c.column.clone(), decided)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// AC1 — the navigator rail lists the table and its columns
// ---------------------------------------------------------------------------

/// **The navigator rail lists one table asset and, beneath it, every column of
/// the file with the type the generator chose its tile from.**
///
/// Three separable claims in one test because they are one row set: the table
/// is there, every column of the file is under it at depth 1, and each one's
/// note is the type that decided its picture. An empty outline fails the first,
/// a missing column fails the second, and a note naming something other than
/// what `Tile::chosen_by` says fails the third.
#[test]
fn the_navigator_rail_lists_the_table_and_every_column_under_it() {
    let dir = TempDir::new("outline");
    let path = dir.write("harbour.csv", HARBOUR_CSV);
    let opened = data_file::open(&path.to_string_lossy()).expect("an ordinary CSV opens");
    let inputs = opened.protocol.inputs().expect("the Protocol builds");
    let model = protocol::ProtocolModel::new(inputs, Flow::Vertical);

    let rows: Vec<(u8, String, String)> = model
        .outline()
        .into_iter()
        .map(|row| {
            let note = row
                .note
                .unwrap_or_else(|| brightfield_protocol::kind_label(row.kind).to_string());
            (row.depth, row.label, note)
        })
        .collect();
    assert!(
        !rows.is_empty(),
        "the outline is empty — the rail would still read `No assets yet` over a \
         file the window has open"
    );

    // One table asset, named after the file, at the top level.
    let tables: Vec<&(u8, String, String)> = rows
        .iter()
        .filter(|(depth, _, note)| *depth == 0 && note == "table")
        .collect();
    assert_eq!(
        tables.len(),
        1,
        "expected exactly one table asset in the outline, saw {rows:?}"
    );
    assert_eq!(tables[0].1, "harbour", "the table is named after the file");

    // The file it reads is there too, spelled the way the spec spells it.
    assert!(
        rows.iter()
            .any(|(depth, label, note)| *depth == 0 && note == "file" && label == "./harbour.csv"),
        "the file the step reads has no row: {rows:?}"
    );

    // Every column of the file, in the file's own order, under the table.
    let columns: Vec<&str> = rows
        .iter()
        .filter(|(depth, _, _)| *depth == 1)
        .map(|(_, label, _)| label.as_str())
        .collect();
    assert_eq!(
        columns, HARBOUR_COLUMNS,
        "the columns under the table are not the file's columns in the file's order"
    );
    assert!(
        columns.contains(&DECLINED),
        "`{DECLINED}` earns no tile, and the rail lists the TABLE's columns \
         rather than the dashboard's tiles — leaving it out would make a column \
         of the file invisible"
    );

    // …each with the type that decided its picture.
    let noted: Vec<(String, String)> = rows
        .iter()
        .filter(|(depth, _, _)| *depth == 1)
        .map(|(_, label, note)| (label.clone(), note.clone()))
        .collect();
    assert_eq!(
        noted,
        decided_types(&opened),
        "a column's note in the rail is not the type the generator chose its \
         tile from — left is what the rail drew, right is what `chosen_by` says"
    );
}

/// **The model's yank, given no selection, falls back to the table the canvas holds.**
///
/// `ProtocolModel::new` boots a data-file Protocol with no asset selected —
/// the wash stays off every row, held by `navigator_spine.rs`'s fresh-open
/// test — but the window's canvas already holds the table's dashboard.
/// `canvas_node` is the address the window passes through from that latch
/// (`crate::window::CanvasHolds::node`), and a verb that needs a subject
/// falls back to it when no asset is explicitly picked, so the model returns
/// `true` from `feed_events` and fills `take_yank_request` with the table's
/// address rather than leaving it `None`. The keystroke itself is not fed on a
/// data-file window — that is a separate gate at the window level — but this
/// test proves the model's side of the fallback: `yanking_a_fresh_open_falls_back_to_the_tables_address`
/// holds that the model now keeps `feed_events` returning `true` even when
/// `self.selected` is `None`.
#[test]
fn yanking_a_fresh_open_falls_back_to_the_tables_address() {
    let dir = TempDir::new("yank-fallback");
    let path = dir.write("harbour.csv", HARBOUR_CSV);
    let opened = data_file::open(&path.to_string_lossy()).expect("an ordinary CSV opens");
    let inputs = opened.protocol.inputs().expect("the Protocol builds");
    let mut model = protocol::ProtocolModel::new(inputs, Flow::Vertical);

    assert!(
        model.selected().is_none(),
        "a fresh data-file open selects nothing — this test is about the \
         state that makes `y` need a fallback at all"
    );
    let table = model
        .table()
        .cloned()
        .expect("a one-step Protocol names the table it read");

    let y = egui::Event::Key {
        key: egui::Key::Y,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::default(),
    };
    assert!(
        model.feed_events(&[y], Some(&table)),
        "y did nothing even with the canvas's own node offered as a fallback"
    );
    assert_eq!(
        model.take_yank_request(),
        Some(table.clone()),
        "y yanked something other than the table the canvas holds"
    );
    assert_eq!(model.yank_flash(), Some(&table));
}

/// A coordinate pair: eight points around one city, plus a reading.
///
/// `longitude` and `latitude` are drawn as ONE point map — the fixture
/// `tests/point_map_baseline.rs` uses, in this file for the other half of that
/// fact: two column rows over one plot.
const COORDINATE_CSV: &str = "longitude,latitude,reading\n\
                              -122.40,37.77,12\n\
                              -122.42,37.75,18\n\
                              -122.41,37.79,25\n\
                              -122.43,37.78,9\n\
                              -122.39,37.76,31\n\
                              -122.44,37.80,14\n\
                              -122.38,37.74,22\n\
                              -122.45,37.81,6\n";

/// **Both halves of a coordinate pair are listed as drawn, and the two of them
/// share one plot.**
///
/// A point map is one tile over two columns, which is the one shape where the
/// navigator rail's list and the chart document's tile list cannot be the same
/// list. Matching a column to a tile by the tile's own column alone leaves
/// `latitude` reading as declined in a rail that is sitting beside a map of it;
/// filtering the column list to the ones with a tile puts two entries where the
/// composition places one plot, and every click from there on names the column
/// next door.
#[test]
fn both_halves_of_a_coordinate_pair_are_drawn_and_share_one_plot() {
    let dir = TempDir::new("coordinates");
    let path = dir.write("points.csv", COORDINATE_CSV);
    let mut win =
        Window::over(Boot::data_file(&path.to_string_lossy()).expect("the file opens as a boot"));
    if win.app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
        win.app.open_queue().ask_verb("show-chart");
        win.settle();
    }

    let columns = win.app.protocol_model().columns().to_vec();
    let lon = columns
        .iter()
        .find(|c| c.column == "longitude")
        .expect("the rail lists longitude");
    let lat = columns
        .iter()
        .find(|c| c.column == "latitude")
        .expect("the rail lists latitude");
    assert!(
        lat.tile.is_some(),
        "latitude reads as declined in the rail while the canvas draws a map \
         of it: {}",
        lat.because
    );
    assert_eq!(lon.tile, lat.tile, "both halves name the same picture");
    assert_eq!(lon.paired.as_deref(), Some("latitude"));
    assert_eq!(lat.paired.as_deref(), Some("longitude"));

    // One plot for the pair, and the tile list is as long as the plot list.
    let tiles = win.app.chart_doc().tile_columns().len();
    assert_eq!(
        tiles,
        win.app.chart_doc().composed.plots.len(),
        "the window holds {tiles} tile columns for {} placed plots — a point \
         map is one tile over two columns, so a list built by filtering the \
         COLUMNS is one longer than the plots it indexes",
        win.app.chart_doc().composed.plots.len()
    );

    // …and a click on the map names a column that map draws.
    win.click_tile(0);
    let picked = win
        .app
        .chart_doc()
        .selected_column()
        .cloned()
        .expect("the click selects");
    let drawn_by_plot = plot_columns(&win.app, 0);
    assert!(
        drawn_by_plot.contains(&picked.column),
        "the inspector names `{}` for plot 0, which draws {drawn_by_plot:?}",
        picked.column
    );
    // The fixture is one step, so the inspector opened collapsed to its stub
    // — the caret reopens it on the pane the selection above already set.
    win.reopen_if_collapsed(brightfield_workbench::arrangement::INSPECTOR_RAIL);
    // The Inspector tab is the one these facts are on; over a grid the rail
    // opens on Columns.
    win.app
        .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);
    let after = win.drawn_text();
    assert!(
        after.iter().any(|t| t == "DRAWN WITH"),
        "the inspector says nothing about the other half of the pair, so a \
         reader looking at a map is told about one axis of it: {after:?}"
    );
}

/// **A click on a coordinate column's own row in the outline selects that
/// column's own histogram, not the joint map.**
///
/// `plot_order` lists the joint map ahead of either coordinate's own
/// histogram (`a_coordinate_pairs_tile_takes_the_position_of_whichever_column_comes_first`
/// pins the map at the position of whichever of the pair comes first in the
/// table), so `tile_columns` carries two entries named `longitude` — the map's
/// and the histogram's — before it carries one named `latitude`. A forward
/// search by name alone meets the map first for `longitude`'s row and would
/// hand the inspector the pair's reason and pairing for a click that landed
/// on a plain histogram row.
#[test]
fn a_click_on_a_coordinate_columns_outline_row_selects_its_own_histogram() {
    let dir = TempDir::new("coordinates-outline-click");
    let path = dir.write("points.csv", COORDINATE_CSV);
    let mut win =
        Window::over(Boot::data_file(&path.to_string_lossy()).expect("the file opens as a boot"));

    // The map really is ahead of longitude's own histogram in `tile_columns`,
    // or this test is not driving the case it claims to.
    let names: Vec<&str> = win
        .app
        .chart_doc()
        .tile_columns()
        .iter()
        .map(|c| c.column.as_str())
        .collect();
    let map_at = names.iter().position(|c| *c == "longitude").unwrap();
    let histogram_at = names[map_at + 1..]
        .iter()
        .position(|c| *c == "longitude")
        .map(|i| i + map_at + 1);
    assert!(
        histogram_at.is_some(),
        "fixture check: `tile_columns` names `longitude` once at {map_at} and \
         nowhere past it, so this fixture does not carry the two entries the \
         click is meant to tell apart: {names:?}"
    );

    win.app.chart_doc_mut().select_column("longitude");
    let picked = win
        .app
        .chart_doc()
        .selected_column()
        .cloned()
        .expect("longitude names a tile, so the click selects");
    assert_eq!(
        picked.tile.as_deref(),
        Some(brightfield_shell::chart_kinds::BINNED_HISTOGRAM.as_str()),
        "a click on longitude's outline row selected {:?}, which is the \
         joint map's tile rather than longitude's own histogram",
        picked.tile
    );
    assert_eq!(
        picked.paired, None,
        "longitude's own histogram row carries no pairing, but the row this \
         click selected does: {:?}",
        picked.paired
    );
}

// ---------------------------------------------------------------------------
// AC2 — the Steps pane lists the one step
// ---------------------------------------------------------------------------

/// **The Steps pane lists exactly one step: a SQL read of the file, not run.**
///
/// Read off the sheet the pane renders (`data_grid::StepSheetRows` is a
/// projection of exactly these rows), so a step that is not emitted fails the
/// count and a step emitted as the wrong kind or with a run status it did not
/// earn fails the two assertions after it.
#[test]
fn the_steps_pane_lists_one_sql_step_that_has_not_run() {
    let dir = TempDir::new("steps");
    let path = dir.write("harbour.csv", HARBOUR_CSV);
    let opened = data_file::open(&path.to_string_lossy()).expect("an ordinary CSV opens");
    let inputs = opened.protocol.inputs().expect("the Protocol builds");
    let model = protocol::ProtocolModel::new(inputs, Flow::Vertical);

    let rows = model.sheet().rows();
    assert_eq!(
        rows.len(),
        1,
        "a data file is one step, and the Steps pane draws one row per step: {:?}",
        rows.iter().map(|r| r.name.clone()).collect::<Vec<_>>()
    );
    assert_eq!(rows[0].name, one_step::STEP_NAME);
    assert_eq!(rows[0].kind, "sql", "the step reads the file with SQL");
    assert_eq!(
        rows[0].detail,
        one_step::MODEL_PATH,
        "the row names the model the step runs"
    );
    assert_eq!(
        rows[0].status, "not run",
        "brightfield writes the spec and never a run record, so the step has to \
         say it has not run rather than showing a status it did not earn"
    );
}

// ---------------------------------------------------------------------------
// AC3 — a click on a tile fills the inspector rail
// ---------------------------------------------------------------------------

/// The columns the plot at `index` actually draws, off its
/// [`PlotHandle`](brightfield_shell::pipeline::PlotHandle) — the x and y
/// channels of its first mark, with the count column the SQL layer synthesises
/// dropped.
///
/// This is the independent side of AC3's join. The document's own
/// `tile_columns[n]` is what `wire_columns` put there; the plot handle is what
/// the composition placed. Comparing the inspector against the first is
/// circular — it is the same value read twice — and comparing it against the
/// second is the assertion that catches a list that has slipped out of step
/// with the plots.
fn plot_columns(app: &MeridianApp, index: usize) -> Vec<String> {
    let plot = &app.chart_doc().composed.plots[index];
    [plot.x_column.as_ref(), plot.y_column.as_ref()]
        .into_iter()
        .flatten()
        .filter(|c| !c.starts_with("__bf_"))
        .cloned()
        .collect()
}

/// **Clicking a tile selects the column that plot draws, and the inspector
/// draws that column's block.**
///
/// Two independent claims, and the refused round of this file had neither.
///
/// The first is the join: the column the inspector names is a column the
/// *clicked plot* draws, read off its `PlotHandle` rather than off the list
/// `wire_columns` built. The fixture's first column earns no tile, so a
/// tile-column list built by filtering the columns instead of by walking the
/// dashboard's tiles is off by one from plot 0 onwards — and the assertion
/// below is what says so.
///
/// The second is that the rail drew something: the column's name, the
/// `finetype` caption and its type, harvested from the frame's own galleys. An
/// inspector whose column block returned immediately leaves `selected_column`
/// set and the rail blank, which an assertion against the document alone
/// passes through.
#[test]
fn clicking_a_tile_selects_the_column_that_plot_draws_and_the_inspector_shows_it() {
    let dir = TempDir::new("tile-click");
    // `survey` is first and earns no tile — see DECLINED_FIRST_CSV.
    let path = dir.write("harbour.csv", DECLINED_FIRST_CSV);
    let mut win =
        Window::over(Boot::data_file(&path.to_string_lossy()).expect("the file opens as a boot"));
    if win.app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
        win.app.open_queue().ask_verb("show-chart");
        win.settle();
    }
    // The fixture is one step, so the inspector opened collapsed to its stub
    // — reopened here so its empty state is legible below, the way a reader
    // who clicked the caret first would see it.
    win.reopen_if_collapsed(brightfield_workbench::arrangement::INSPECTOR_RAIL);
    // The Inspector tab is the one these facts are on; over a grid the rail
    // opens on Columns.
    win.app
        .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);

    assert!(
        win.app.chart_doc().selected_column().is_none(),
        "nothing is selected before anything is clicked — otherwise this test \
         cannot tell the click apart from the initial state"
    );
    let before = win.drawn_text();
    assert!(
        before.iter().any(|t| t == "Nothing selected"),
        "the inspector rail does not start on its empty state, so a later \
         assertion that it left that state proves nothing: {before:?}"
    );
    let tiles = win.app.chart_doc().tile_columns().len();
    assert_eq!(
        tiles,
        win.app.chart_doc().composed.plots.len(),
        "the window holds {tiles} tile columns for {} placed plots — a click \
         on the last plot would index the wrong column or none",
        win.app.chart_doc().composed.plots.len()
    );
    assert!(tiles >= 2, "this fixture needs two tiles; saw {tiles}");

    win.click_tile(0);
    let picked = win.app.chart_doc().selected_column().cloned().expect(
        "clicking a tile selects the column it draws — the inspector \
                 would still read `Nothing selected`",
    );

    // The join, against the composition rather than against the list under test.
    let drawn_by_plot = plot_columns(&win.app, 0);
    assert!(
        !drawn_by_plot.is_empty(),
        "plot 0 names no column on either channel, so the comparison below \
         would pass over an empty set"
    );
    assert!(
        drawn_by_plot.contains(&picked.column),
        "the inspector names `{}` for a click on plot 0, which draws {:?} — \
         the tile-column list is out of step with the plots the composition \
         placed",
        picked.column,
        drawn_by_plot
    );
    assert_ne!(
        picked.column, DECLINED,
        "the click named the column the generator DECLINED, which draws no \
         plot at all"
    );

    // …and the rail drew it.
    let after = win.drawn_text();
    for expected in [picked.column.as_str(), "FINETYPE", "STORAGE", "TILE"] {
        assert!(
            after.iter().any(|t| t == expected),
            "the inspector rail drew no `{expected}` after the click, so the \
             column block is not on screen: {after:?}"
        );
    }
    assert!(
        after.iter().any(|t| t == picked.full_type()),
        "the inspector rail drew no type for the selected column: {after:?}"
    );
    assert!(
        !after.iter().any(|t| t == "Nothing selected"),
        "the inspector rail is still on its empty state after a click"
    );

    // …and the navigator rail's highlight follows it, so the two rails cannot
    // name two different columns.
    let highlighted: Vec<String> = win
        .app
        .protocol_model()
        .outline()
        .into_iter()
        .filter(|r| r.depth == 1 && r.selected)
        .map(|r| r.label)
        .collect();
    assert_eq!(
        highlighted,
        vec![picked.column.clone()],
        "the outline highlights exactly the column the inspector is showing"
    );

    // A second tile moves the selection rather than adding to it, and lands on
    // that plot's column too. Thrown here rather than at the open, because the
    // hero above is in the hero pane either way round and only this click
    // needs a tile.
    win.transpose_the_grid();
    win.click_tile(1);
    let second = win
        .app
        .chart_doc()
        .selected_column()
        .cloned()
        .expect("the second click selects");
    assert_ne!(second.column, picked.column, "the selection did not move");
    assert!(
        plot_columns(&win.app, 1).contains(&second.column),
        "the second click named a column plot 1 does not draw"
    );
}

/// **A labelled column sends its leaf to the navigator rail and its whole
/// label to the inspector.**
///
/// The branch a packaged build takes for every column, and the one no engine
/// in this test binary can produce: `LoadOptions::packaged` finds no FineType
/// bundle beside a `cargo test` executable, so every profiled column arrives
/// `SemanticType::NotAsked`. The profile is therefore built here, carrying a
/// label, and put through the real generator and the real inspector.
///
/// Four claims, because the rail and the inspector deliberately show different
/// amounts of one string: the rail's note is the label's **leaf** (248 logical
/// points do not hold `representation.numeric.decimal_number` beside a column
/// name), the inspector's `finetype` row is the **whole** label, `storage`
/// stays the DuckDB type, and the tile's reason names the semantic type rather
/// than the storage one.
#[test]
fn a_labelled_column_sends_its_leaf_to_the_rail_and_its_whole_label_to_the_inspector() {
    const LABEL: &str = "representation.numeric.decimal_number";
    let profile = ColumnProfile {
        name: "median_income".to_string(),
        type_name: "DOUBLE".to_string(),
        non_null: 16_640,
        nulls: 0,
        distinct: 12_000,
        min: Some("0.4999".to_string()),
        max: Some("15.0001".to_string()),
        semantic: SemanticType::Labelled {
            label: LABEL.to_string(),
            confidence: 0.99,
            check: ValueCheck::Checked {
                checked: 100,
                failed: 0,
            },
        },
        temporal: None,
        top: None,
        example: None,
        moments: None,
        distinct_approximate: false,
        top_values: Vec::new(),
    };
    let path = Path::new("/data/california_housing.parquet");
    let dashboard = Dashboard::of(path, std::slice::from_ref(&profile));
    assert_eq!(
        dashboard.tiles().len(),
        1,
        "the generator declined the labelled column, so there is no tile to \
         read a reason off: {:?}",
        dashboard.omitted()
    );
    assert!(
        matches!(dashboard.tiles()[0].chosen_by(), ChosenBy::Meaning { .. }),
        "the label did not decide the tile, so this fixture is exercising the \
         storage branch under a different name: {:?}",
        dashboard.tiles()[0].chosen_by()
    );

    let spec = OneStepProtocol::of(path, std::slice::from_ref(&profile), &dashboard);
    let facts = &spec.columns[0];
    assert_eq!(
        facts.leaf, "decimal_number",
        "the navigator rail draws the label's leaf, not the whole of it"
    );
    assert_eq!(
        facts.full_type(),
        LABEL,
        "the inspector's `finetype` row is the whole label"
    );
    assert_eq!(facts.storage, "DOUBLE", "storage is the DuckDB type");
    assert!(
        facts.because.contains(LABEL),
        "the tile's reason has to name the semantic type it was chosen from: {}",
        facts.because
    );

    // …and the real inspector draws it. The document is a real window's — only
    // the tile columns are this fixture's, because a labelled profile cannot
    // come out of the engine here.
    let dir = TempDir::new("labelled-inspector");
    let real = dir.write("harbour.csv", HARBOUR_CSV);
    let mut win =
        Window::over(Boot::data_file(&real.to_string_lossy()).expect("the file opens as a boot"));
    win.app.chart_doc_mut().set_tile_columns(spec.tiles.clone());
    win.app.chart_doc_mut().select_tile(0);
    win.settle();
    // The fixture is one step, so the inspector opened collapsed to its stub
    // — reopened here to read the whole label off the open pane rather than
    // off the stub, which draws the selection's name and not its label.
    win.reopen_if_collapsed(brightfield_workbench::arrangement::INSPECTOR_RAIL);
    // The Inspector tab is the one these facts are on; over a grid the rail
    // opens on Columns.
    win.app
        .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);
    let drawn = win.drawn_text();
    assert!(
        drawn.iter().any(|t| t == LABEL),
        "the inspector rail drew no whole label for a labelled column — it \
         shows the leaf, or nothing: {drawn:?}"
    );
    assert!(
        drawn.iter().any(|t| t == "DOUBLE"),
        "the inspector rail drew no storage type beside the label: {drawn:?}"
    );
}

/// **The inspector rail draws no Save on either kind of window, while the
/// palette on the data-file window offers one** — the two surfaces read off
/// the same two windows, in the same frames.
///
/// The rail draws a *pane's* toolbar entry, and the entry declared for
/// `save-spec` is `EditorPane`'s: the editor's own buffer save. The verb,
/// dispatched, writes the Protocol. One name, two writes — so a Save button in
/// this rail is dead over a clean buffer and wrong over a dirty one, where the
/// click saves the Protocol and reports success over an edit that was never
/// written. It draws neither, and the palette carries the Protocol save, where
/// the row is the verb rather than a pane's button.
///
/// Both windows carry a spec file, so the editor pane has a buffer and
/// declares its Save entry in either case — otherwise the absences below would
/// be true for the wrong reason. The rail naming that file is the guard.
#[test]
fn the_inspector_rail_draws_no_save_while_the_palette_offers_one() {
    use brightfield_workbench::arrangement::{INSPECTOR_RAIL, LEDGER_RAIL};

    /// Focus the editor pane over `win` and read the inspector rail's text.
    fn rail_text(win: &mut Window) -> Vec<String> {
        // The Editor is the console's fourth name, after Run log, Problems and Versions;
        // the pane has to DRAW before it opens a buffer, and it draws
        // when its tab is picked and not before.
        win.pick_rail_tab(LEDGER_RAIL, 3);
        assert!(
            win.app.focus_pane(brightfield_workbench::PaneKey::new(
                brightfield_shell::editor::EDITOR
            )),
            "the editor pane is not in this window's tree"
        );
        win.settle();
        // A one-step Protocol (the data-file window below) opens the
        // inspector collapsed to its stub, which draws no toolbar for the
        // focused editor to reach — reopened here so both windows this
        // function reads from are the same shape.
        win.reopen_if_collapsed(INSPECTOR_RAIL);
        win.app
            .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);
        let rect = win
            .app
            .region_rect(INSPECTOR_RAIL)
            .expect("the inspector rail drew");
        win.drawn_text_in(rect)
    }

    // A window over a chart spec: a buffer to save, and no Protocol. The boot is made before the
    // window, so the scratch folders are set first.
    hermetic();
    let spec = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/dashboard.yaml");
    let mut chart = Window::over(
        Boot::open(spec.to_str().expect("utf-8"), Flow::Vertical, None).expect("the spec opens"),
    );
    assert!(!chart.app.has_protocol_to_save());
    let chart_rail = rail_text(&mut chart);
    // The editor pane titles its subject from its open FILE, so the rail
    // naming one is proof the pane has a buffer — and `EditorPane::describe`
    // declares its Save entry under exactly that condition. Without this the
    // absences below could be an editor that never opened anything.
    assert!(
        chart_rail.iter().any(|t| t == "dashboard.yaml"),
        "the rail is not naming a focused editor with a buffer, so the \
         toolbar it filters is empty and the assertion below proves nothing: \
         {chart_rail:?}"
    );
    assert!(
        !chart_rail.iter().any(|t| t == "Save"),
        "the inspector rail drew a Save button on a window with no Protocol \
         behind it — pressing it reaches `save_protocol`, finds no source and \
         returns: {chart_rail:?}"
    );

    // A window a data file opened: the same focused pane, and a Protocol —
    // and the rail still draws no Save, because the entry is the editor's.
    let dir = TempDir::new("rail-save");
    let path = dir.write("harbour.csv", HARBOUR_CSV);
    let mut data =
        Window::over(Boot::data_file(&path.to_string_lossy()).expect("the file opens as a boot"));
    assert!(data.app.has_protocol_to_save());
    let data_rail = rail_text(&mut data);
    assert!(
        data_rail.iter().any(|t| t == "harbour.yaml"),
        "the rail is not naming a focused editor with a buffer over the \
         generated spec: {data_rail:?}"
    );
    assert!(
        !data_rail.iter().any(|t| t == "Save"),
        "the inspector rail drew the EDITOR's Save on a window whose \
         `save-spec` writes the PROTOCOL — a dirty buffer clicked there is \
         reported saved and is not: {data_rail:?}"
    );

    // …and the surface that does offer it, on the same window, in the same
    // state: the palette, where the row is the verb and not a pane's button.
    data.key(egui::Key::Space);
    assert_eq!(data.app.open_overlay(), Some("palette"));
    data.settle();
    let rows = data.app.open_palette_rows();
    assert!(
        rows.iter().any(|r| r == "save-spec"),
        "the Protocol save is offered nowhere at all on a window that has \
         one to write: {rows:?}"
    );
    data.key(egui::Key::Escape);
}

/// **A second data file opened in the same window reopens the editor pane on
/// its own generated spec, through the live window a person actually
/// drives — not a bare pane mutated by hand.**
///
/// Reaches the editor the way [`the_inspector_rail_draws_no_save_while_the_palette_offers_one`]
/// does: `pick_rail_tab(LEDGER_RAIL, 3)` then `focus_pane`, both on a real
/// `Window`. The buffer is dirtied through the same click-and-keystroke route
/// a person's fingers take, not `buffer_mut` standing in for one, and the
/// switch is `MeridianApp::open_data_file` — the front door's own entry
/// point — called a second time on the window January already opened, rather
/// than a second `Window`, which would not show one session holding two
/// files.
#[test]
fn a_second_data_file_reopens_the_editor_pane_through_the_ledger_rail_and_abandons_an_unsaved_edit()
{
    use brightfield_workbench::arrangement::LEDGER_RAIL;

    let jan_dir = TempDir::new("ledger-switch-january");
    let feb_dir = TempDir::new("ledger-switch-february");
    let jan = jan_dir.write("january.csv", HARBOUR_CSV);
    let feb = feb_dir.write("february.csv", HARBOUR_CSV);

    let mut win =
        Window::over(Boot::data_file(&jan.to_string_lossy()).expect("the file opens as a boot"));
    let ctx = win.ctx.clone();

    // Reach the editor the way a person does: pick its tab on the ledger
    // rail, then focus it. `pick_rail_tab` alone is what makes the pane
    // draw and open January's spec on its first drawn frame.
    win.pick_rail_tab(LEDGER_RAIL, 3);
    assert!(
        win.app.focus_pane(brightfield_workbench::PaneKey::new(
            brightfield_shell::editor::EDITOR
        )),
        "the editor pane is not in this window's tree"
    );
    win.settle();
    // The ledger rail opens closed to its strip on a one-step Protocol (a
    // data file) — reopened here for the room a real click into the code
    // surface needs, the same move `reopen_if_collapsed` exists for.
    win.reopen_if_collapsed(LEDGER_RAIL);

    assert_eq!(
        win.app
            .chart_pane_title(brightfield_workbench::PaneKey::new(
                brightfield_shell::editor::EDITOR
            )),
        Some("january.yaml".to_string()),
        "the first drawn frame did not open January's own generated spec"
    );
    let jan_spec = win
        .app
        .chart_doc()
        .spec_path
        .clone()
        .expect("the first document carries the spec it was composed from");

    // Click into the editor's own body — below the rail's selector strip,
    // near its leading edge — and type, the same widget a real keystroke
    // reaches rather than a document field standing in for one.
    let rail_rect = win
        .app
        .region_rect(LEDGER_RAIL)
        .expect("the ledger rail drew open");
    let body_top = rail_rect.top() + brightfield_workbench::chrome::rail_selector_height();
    // Past the gutter's line-number column, not into it — the gutter is a
    // hover-sense-only allocation and a click there reaches no widget.
    let edit_at = egui::pos2(rail_rect.left() + 150.0, body_top + 32.0);
    win.run(vec![
        egui::Event::PointerMoved(edit_at),
        button_at(edit_at, true),
        button_at(edit_at, false),
    ]);
    win.settle();
    win.type_text("# unsaved\n");

    let toolbar_before = win
        .app
        .chart_pane_toolbar(brightfield_workbench::PaneKey::new(
            brightfield_shell::editor::EDITOR,
        ));
    assert!(
        toolbar_before
            .iter()
            .any(|t| t.id == "editor-save" && t.enabled),
        "the click and keystroke did not reach the editor's buffer, so the \
         switch below abandons nothing and proves nothing: {toolbar_before:?}"
    );

    // February's data file, opened into the same window January is already
    // open in — the entry point a second front-door pick reaches through.
    // A one-step Protocol closes the ledger rail to its strip when a boot
    // is adopted, February's included, so the reader has to open the
    // editor's tab again to look at it — the same click `pick_rail_tab`
    // above stood in for, driven a second time.
    win.app.open_data_file(&ctx, &feb.to_string_lossy());
    win.settle();
    win.pick_rail_tab(LEDGER_RAIL, 3);
    assert!(
        win.app.focus_pane(brightfield_workbench::PaneKey::new(
            brightfield_shell::editor::EDITOR
        )),
        "the editor pane is not in the window February was opened into"
    );
    win.settle();

    // AC1, through the live window: the pane shows February's spec, never
    // January's.
    assert_eq!(
        win.app
            .chart_pane_title(brightfield_workbench::PaneKey::new(
                brightfield_shell::editor::EDITOR
            )),
        Some("february.yaml".to_string()),
        "the editor kept showing January's spec beside February's document"
    );

    // AC2, through the live window: the switch raised a standing warning
    // naming January's generated spec.
    let status_after = win
        .app
        .chart_pane_status(brightfield_workbench::PaneKey::new(
            brightfield_shell::editor::EDITOR,
        ));
    let warned = status_after
        .iter()
        .any(|s| s.id == "editor-warning" && s.text.contains(&*jan_spec.to_string_lossy()));
    assert!(
        warned,
        "switching data files with an unsaved edit raised no warning naming \
         {}: {status_after:?}",
        jan_spec.display()
    );
}

/// **Going Home takes the Save offer with the document — at the door, and in
/// the start opened after it.**
///
/// One window walked through three states: a data file, the front door, and a
/// shipped chart start. The palette is built by asking the live protocol
/// document, so each of the three answers for itself.
///
/// The **front door** is the state a cached answer gets wrong, and it is the
/// one a reader reaches first. The door's frame does not draw the chart view's
/// regions at all, so a flag written while those regions drew is not written
/// there — while the palette key still opens the chart palette over it. A
/// window that had a data file open a moment ago would offer a Save that
/// reaches `save_protocol`, finds no source and returns.
///
/// The start is `signals-dashboard`, one of the four shipped starts that open
/// a chart spec. It is reached by its **Protocols** row rather than by a
/// Datasets card: the generated chart starts are off the door's catalogue, so
/// the layout is seeded with a record of this one and the row is what the
/// third state is entered through. Which control raises the open changes
/// nothing this test asks — `open_start` is the same either side, and
/// `either_route_to_the_same_subject_leaves_the_same_window` is where that is
/// held.
///
/// Watched redden, one mutation: `MeridianApp::has_protocol_to_save` widened
/// to `source().is_some() || !self.charts.doc.is_empty()`, the plausible "the
/// chart window can save its spec". The first two states are unmoved — the
/// door's chart document is empty — and the third fails at "a shipped chart
/// start has no Protocol behind it", which is the state the row route now
/// reaches.
#[test]
fn going_home_takes_the_save_offer_with_the_start() {
    let dir = TempDir::new("home-then-start");
    let path = dir.write("harbour.csv", HARBOUR_CSV);
    let mut remembering = default_layout();
    remembering.remember(brightfield_workbench::Recent {
        id: brightfield_shell::starts::DASHBOARD.to_string(),
        name: "signals-dashboard".to_string(),
        run: RunState::NeverRun,
        grid_layout: brightfield_workbench::GridLayout::Rows,
        grid_sort: Default::default(),
        grid_scale: Default::default(),
        opened_at: 1,
    });
    let mut win = Window::with_layout(
        Boot::data_file(&path.to_string_lossy()).expect("the file opens as a boot"),
        remembering,
    );

    // 1. The data file: a Protocol, and the offer.
    assert!(win.app.has_protocol_to_save());
    win.key(egui::Key::Space);
    assert_eq!(win.app.open_overlay(), Some("palette"));
    win.settle();
    assert!(
        win.app.open_palette_rows().iter().any(|r| r == "save-spec"),
        "the fixture starts without the offer, so its disappearance below \
         would prove nothing"
    );
    win.key(egui::Key::Escape);

    // 2. Home. Both documents are emptied in place.
    win.run(press_home());
    win.settle();
    assert!(
        win.app.front_door_is_live(),
        "cmd-shift-h did not reach the front door"
    );
    assert!(!win.app.has_protocol_to_save());

    // …and the palette opened AT THE DOOR offers nothing to save. The door
    // draws none of the chart view's regions, so this is the state a value
    // cached while they drew would still be answering for.
    win.key(egui::Key::Space);
    assert_eq!(
        win.app.open_overlay(),
        Some("palette"),
        "the palette key does not open a palette at the front door"
    );
    win.settle();
    let door_rows = win.app.open_palette_rows();
    assert!(
        door_rows.iter().any(|r| r == "clear-selection"),
        "the door's palette lists nothing a chart window offers, so a \
         greyed row in it proves nothing: {door_rows:?}"
    );
    let door_missing = win.app.open_palette_missing();
    assert!(
        door_missing.iter().any(|(v, _)| *v == "save-spec"),
        "the front door offers a live Save; the document it was true of was \
         emptied one gesture ago, and confirming it here does nothing: \
         {door_missing:?}"
    );
    win.key(egui::Key::Escape);

    // 3. A shipped chart start, off the door's own Protocols row.
    let row = win
        .app
        .front_door_rows()
        .iter()
        .find(|r| r.id == brightfield_shell::starts::DASHBOARD)
        .expect("the door draws a row for the remembered signals dashboard")
        .rect
        .center();
    win.run(vec![
        egui::Event::PointerMoved(row),
        button_at(row, true),
        button_at(row, false),
    ]);
    win.settle();
    assert!(
        !win.app.front_door_is_live(),
        "the row click opened nothing"
    );
    assert!(
        !win.app.has_protocol_to_save(),
        "a shipped chart start has no Protocol behind it"
    );

    win.key(egui::Key::Space);
    assert_eq!(win.app.open_overlay(), Some("palette"));
    win.settle();
    let rows = win.app.open_palette_rows();
    assert!(
        rows.iter().any(|r| r == "clear-selection"),
        "the palette is missing the verbs every chart window offers, so this \
         is not the chart palette: {rows:?}"
    );
    let missing = win.app.open_palette_missing();
    assert!(
        missing.iter().any(|(v, _)| *v == "save-spec"),
        "the live Save offer outlived the document it was true of — \
         confirming it here closes the palette and does nothing: {missing:?}"
    );
    win.key(egui::Key::Escape);
}

// ---------------------------------------------------------------------------
// AC4 — Save, and the round trip back
// ---------------------------------------------------------------------------

/// **Save writes an `arcform.yaml` the pinned `arc` loader accepts, and
/// reopening that file regenerates the same dashboard over the same columns.**
///
/// The loader is `brightfield_protocol::parse_manifest_str`, which is
/// `arc::spec::Manifest::from_yaml_str` — the same gate `arc run` loads with,
/// linked from the pinned revision rather than reimplemented here.
///
/// The round trip goes through `Boot::open`, which is what `main` reaches and
/// what a front-door row reaches, so what is compared is the product's own
/// route rather than a second one written for the test.
#[test]
fn save_writes_a_spec_the_loader_accepts_and_reopening_it_regenerates_the_dashboard() {
    let dir = TempDir::new("round-trip");
    let path = dir.write("harbour.csv", HARBOUR_CSV);
    let named = path.to_string_lossy().into_owned();

    let mut win = Window::over(Boot::data_file(&named).expect("the file opens as a boot"));
    let before: Vec<(String, Option<String>)> = win
        .app
        .protocol_model()
        .columns()
        .iter()
        .map(|c| (c.column.clone(), c.tile.clone()))
        .collect();

    let saved = dir.path().join("arcform.yaml");
    assert!(
        !saved.exists(),
        "the spec is unsaved until the gesture — otherwise the assertion \
         below cannot tell the Save apart from the open"
    );
    win.save_through_the_palette();
    assert!(
        saved.is_file(),
        "the palette's Save wrote nothing to {} — the verb reached no \
         handler, which is what happens when `save-spec` has no producer at \
         the chart altitude",
        saved.display()
    );
    assert!(
        dir.path().join(one_step::MODEL_PATH).is_file(),
        "the step's model has to be written too — a manifest naming a model \
         that is not there is a Protocol `arc run` refuses at its first step"
    );

    // The pinned loader's own verdict on the bytes on disk.
    let text = std::fs::read_to_string(&saved).expect("the manifest reads back");
    let manifest = brightfield_protocol::parse_manifest_str(&text)
        .expect("the spec Save wrote has to load through arc's own gate");
    assert_eq!(manifest.steps.len(), 1);
    assert_eq!(
        manifest.steps[0].depends_on,
        vec!["./harbour.csv".to_string()],
        "the step declares the file it reads"
    );
    assert_eq!(
        manifest.steps[0].produces,
        vec!["harbour".to_string()],
        "…and the table it produces"
    );

    // Reopening the saved spec — the route `main` and the front door take.
    let reopened = Boot::open(&saved.to_string_lossy(), Flow::Vertical, None)
        .expect("the saved Protocol reopens");
    assert!(
        !reopened.graph_on_canvas(),
        "reopening a one-step Protocol lands on the dashboard, not on a \
         lineage graph over a run that never happened"
    );
    let win2 = Window::over(reopened);
    let after: Vec<(String, Option<String>)> = win2
        .app
        .protocol_model()
        .columns()
        .iter()
        .map(|c| (c.column.clone(), c.tile.clone()))
        .collect();
    assert_eq!(
        after, before,
        "reopening the saved spec drew a different set of tile kinds over a \
         different set of columns"
    );
    assert_eq!(
        win2.app.chart_doc().composed.plots.len(),
        win.app.chart_doc().composed.plots.len(),
        "the reopened dashboard places a different number of plots"
    );
}

/// A spec whose bytes the loader would refuse is **not written**: the gate runs
/// in memory, before the directory is touched.
///
/// Driven by handing `save_to` a manifest that will not load, which is the one
/// thing `OneStepProtocol` cannot produce on its own — so this is the guard on
/// the guard, not a restatement of the test above.
#[test]
fn a_spec_the_loader_refuses_is_not_written() {
    let dir = TempDir::new("refused");
    let path = dir.write("harbour.csv", HARBOUR_CSV);
    let opened = data_file::open(&path.to_string_lossy()).expect("an ordinary CSV opens");
    let mut broken = opened.protocol.clone();
    // Two steps with one name — arc's validator refuses it, so this is a spec
    // `arc run` would not load either.
    broken.manifest = format!(
        "name: broken\nsteps:\n  - name: load\n    sql: {model}\n  - name: load\n    sql: {model}\n",
        model = one_step::MODEL_PATH
    );

    let out = TempDir::new("refused-out");
    let err = broken
        .save_to(out.path())
        .expect_err("a spec the loader refuses must not be written");
    assert!(
        err.contains("duplicate step name"),
        "the refusal carries arc's own diagnostic: {err}"
    );
    assert!(
        !OneStepProtocol::manifest_path_in(out.path()).exists(),
        "the gate ran after the write — a refused spec left a file behind"
    );
}

/// A **model** the loader would never look at, and Save refuses it anyway.
///
/// `arc::spec::Manifest::from_yaml_str` touches no filesystem, so a manifest
/// naming a `sql:` model that is malformed — or absent — is a manifest it
/// accepts. The manifest gate alone would write both files and report success
/// over a model nothing can read. `save_to` puts the model through the same
/// derivation the rails use and refuses a spec that would draw an issue chip.
#[test]
fn a_model_that_will_not_parse_is_not_written() {
    let dir = TempDir::new("bad-model");
    let path = dir.write("harbour.csv", HARBOUR_CSV);
    let opened = data_file::open(&path.to_string_lossy()).expect("an ordinary CSV opens");
    let mut broken = opened.protocol.clone();
    broken.model =
        "CREATE OR REPLACE TABLE harbour AS SELECT * FROM read_csv('unterminated;\n".to_string();

    // The manifest is untouched, so the loader is happy with it — which is the
    // point: the refusal below cannot come from that gate.
    brightfield_protocol::parse_manifest_str(&broken.manifest)
        .expect("the manifest itself is still valid");

    let out = TempDir::new("bad-model-out");
    let err = broken
        .save_to(out.path())
        .expect_err("a model that does not parse must not be written");
    assert!(
        err.contains("clean graph"),
        "the refusal names what failed: {err}"
    );
    assert!(
        !OneStepProtocol::manifest_path_in(out.path()).exists(),
        "the manifest was written beside a model that cannot be read"
    );
    assert!(
        !out.path().join(one_step::MODEL_PATH).exists(),
        "the model was written after the gate refused it"
    );
}

/// **A file name with an apostrophe in it.**
///
/// `data_file::accept` admits one — it is not glob syntax and not a control
/// character — so it reaches the spec, where the path crosses two languages
/// that both need it escaped and are escaped separately: a YAML scalar in
/// `depends_on:` and a SQL string literal in the model. Doubling it in one and
/// not the other writes an unterminated literal to `models/load.sql` and
/// reports success.
///
/// Held three ways, none of which needs a network or an external binary:
///
/// 1. the spec's own graph derivation, which parses the model with the same
///    sqlparser the rails use, resolves **one** file node and reports no
///    degrade — an unterminated literal degrades the step to an issue chip;
/// 2. `save_to`, which now refuses such a spec rather than writing it, so a
///    written spec is one that parsed;
/// 3. **DuckDB itself**, executing the written model. The engine's own
///    dependency, on the version the shell links, run from the protocol
///    directory because that is where `arc run` resolves a relative
///    `depends_on:` from.
#[test]
fn a_file_name_with_an_apostrophe_survives_both_escapes() {
    let dir = TempDir::new("apostrophe");
    let path = dir.write("it's harbour.csv", HARBOUR_CSV);
    let opened = data_file::open(&path.to_string_lossy()).expect("an apostrophe is openable");
    let spec = &opened.protocol;
    assert_eq!(spec.spelled, "./it's harbour.csv");
    assert_eq!(
        spec.name, "it_s_harbour",
        "a stem with an apostrophe and a space is sanitised into an unquoted \
         identifier, so the model's CREATE TABLE target needs no quoting"
    );
    assert!(
        spec.model.contains("read_csv('./it''s harbour.csv')"),
        "the SQL literal doubles the apostrophe: {}",
        spec.model
    );
    assert!(
        spec.manifest.contains("'./it''s harbour.csv'"),
        "the YAML scalar doubles it too: {}",
        spec.manifest
    );

    // 1. The graph reads one file, and nothing degraded.
    let inputs = spec.inputs().expect("the Protocol builds");
    assert!(
        inputs.degrade_report().is_empty(),
        "the model did not parse: {:?}",
        inputs.degrade_report()
    );
    let files: Vec<String> = inputs
        .graph_full
        .nodes
        .values()
        .filter(|n| n.kind == brightfield_protocol::AssetKind::File)
        .map(|n| n.label.clone())
        .collect();
    assert_eq!(
        files,
        vec!["./it's harbour.csv".to_string()],
        "the two escapes decoded to different strings, so the graph holds two \
         nodes for one file"
    );

    // 2. It is written rather than refused.
    let saved = spec.save_to(dir.path()).expect("the spec saves");
    assert!(saved.is_file());
    let model = std::fs::read_to_string(dir.path().join(one_step::MODEL_PATH))
        .expect("the model reads back");

    // 3. DuckDB runs it, from the directory arc would run it from.
    let here = std::env::current_dir().expect("a working directory");
    std::env::set_current_dir(dir.path()).expect("the protocol directory");
    let conn = duckdb::Connection::open_in_memory().expect("an in-memory DuckDB");
    let ran = conn.execute_batch(&model);
    // The table is named from the sanitised stem — `it's harbour` cannot be an
    // unquoted identifier, so it is `it_s_harbour` — and the count is asked of
    // the name the spec declares rather than of one typed here.
    let counted: Result<i64, _> =
        conn.query_row(&format!("SELECT count(*) FROM {}", spec.name), [], |r| {
            r.get(0)
        });
    std::env::set_current_dir(here).expect("the working directory is restored");
    ran.unwrap_or_else(|e| panic!("DuckDB refused the model brightfield wrote: {e}\n{model}"));
    assert_eq!(
        counted.expect("the table is there to count"),
        8,
        "the model read a different file, or none"
    );
}

// ---------------------------------------------------------------------------
// AC5 — the front door lists it on the next launch
// ---------------------------------------------------------------------------

/// **On the next launch the front door's Protocols section lists the saved
/// Protocol, ahead of the curated Datasets.**
///
/// "The next launch" is a second window built over the layout the first one
/// wrote into — the same value `startup::boot_layout` would hand back — over
/// an empty boot, which is the front door. What is read is the frame: the sections
/// in the order they were drawn, and the rows drawn under the Protocols
/// heading, off the galleys the painter was handed.
#[test]
fn a_saved_protocol_leads_the_front_door_on_the_next_launch() {
    let dir = TempDir::new("front-door");
    let path = dir.write("harbour.csv", HARBOUR_CSV);
    let mut first =
        Window::over(Boot::data_file(&path.to_string_lossy()).expect("the file opens as a boot"));
    first.save_through_the_palette();
    let saved = dir.path().join("arcform.yaml");
    assert!(saved.is_file(), "the palette's Save wrote the spec");
    let layout = first.app.layout().clone();
    assert!(
        layout
            .recents
            .iter()
            .any(|r| r.id == saved.to_string_lossy()),
        "saving records the Protocol in the layout's recents, which is the only \
         thing a later launch has to go on: {:?}",
        layout.recents
    );

    // The next launch: the same layout, opened on nothing.
    let next = Window::with_layout(Boot::empty(), layout);
    assert!(
        next.app.front_door_is_live(),
        "a launch that opens nothing shows the front door"
    );
    let sections: Vec<&str> = next
        .app
        .front_door_sections()
        .iter()
        .map(|(name, _)| *name)
        .collect();
    assert_eq!(
        sections,
        vec!["Protocols", "Datasets"],
        "with work to return to, the analyst's own Protocols lead the door and \
         the curated Datasets follow"
    );
    let rows: Vec<&str> = next
        .app
        .front_door_rows()
        .iter()
        .map(|r| r.name.as_str())
        .collect();
    assert!(
        rows.contains(&"harbour"),
        "the saved Protocol has no row under the Protocols heading: {rows:?}"
    );
}

/// A recent naming a Protocol that has since been deleted draws no row — the
/// same rule a start id this build no longer ships already gets.
#[test]
fn a_saved_protocol_that_has_gone_draws_no_row() {
    let dir = TempDir::new("front-door-gone");
    let path = dir.write("harbour.csv", HARBOUR_CSV);
    let mut first =
        Window::over(Boot::data_file(&path.to_string_lossy()).expect("the file opens as a boot"));
    first.save_through_the_palette();
    let saved = dir.path().join("arcform.yaml");
    assert!(saved.is_file(), "the palette's Save wrote the spec");
    let mut layout = first.app.layout().clone();
    // The layout still remembers it; the file is gone.
    std::fs::remove_file(&saved).expect("the spec is removed");
    layout.opened = None;

    let next = Window::with_layout(Boot::empty(), layout);
    let rows: Vec<&str> = next
        .app
        .front_door_rows()
        .iter()
        .map(|r| r.name.as_str())
        .collect();
    assert!(
        !rows.contains(&"harbour"),
        "a row whose click cannot land is worse than a shorter list: {rows:?}"
    );
    let sections: Vec<&str> = next
        .app
        .front_door_sections()
        .iter()
        .map(|(name, _)| *name)
        .collect();
    assert_eq!(
        sections,
        vec!["Datasets", "Protocols"],
        "with nothing left to return to the door is a first run again"
    );
}

/// Clicking the row reopens the Protocol as its dashboard — the whole point of
/// listing it.
#[test]
fn clicking_a_saved_protocols_row_reopens_it_as_the_dashboard() {
    let dir = TempDir::new("door-click");
    let path = dir.write("harbour.csv", HARBOUR_CSV);
    let mut first =
        Window::over(Boot::data_file(&path.to_string_lossy()).expect("the file opens as a boot"));
    first.save_through_the_palette();
    let saved = dir.path().join("arcform.yaml");
    assert!(saved.is_file(), "the palette's Save wrote the spec");
    let layout = first.app.layout().clone();

    let mut next = Window::with_layout(Boot::empty(), layout);
    let row = next
        .app
        .front_door_rows()
        .iter()
        .find(|r| r.id == saved.to_string_lossy())
        .expect("the saved Protocol has a row")
        .clone();
    let centre = row.rect.center();
    next.run(vec![
        egui::Event::PointerMoved(centre),
        button_at(centre, true),
        button_at(centre, false),
    ]);
    next.settle();

    assert!(
        !next.app.front_door_is_live(),
        "the click left the door up — nothing was opened"
    );
    assert!(
        !next.app.chart_doc().is_empty(),
        "the row reopened the Protocol without the dashboard it is a Protocol for"
    );
    assert_eq!(
        next.app
            .protocol_model()
            .columns()
            .iter()
            .map(|c| c.column.clone())
            .collect::<Vec<_>>(),
        HARBOUR_COLUMNS
            .iter()
            .map(|c| (*c).to_string())
            .collect::<Vec<_>>(),
        "the reopened window's rails list the file's columns"
    );
}

// ---------------------------------------------------------------------------
// The window as a whole
// ---------------------------------------------------------------------------

/// A window over a data file draws the **chart** on the canvas and the Protocol
/// in the rails — not the lineage graph.
///
/// The rule is `graph_takes_the_canvas`: the graph takes it when there is no
/// chart to hold it. Filling the protocol document was the change that could have moved
/// this, and moving it would replace the analyst's dashboard with a two-node
/// diagram.
#[test]
fn a_data_file_keeps_its_chart_on_the_canvas_now_that_the_rails_are_full() {
    let dir = TempDir::new("canvas");
    let path = dir.write("harbour.csv", HARBOUR_CSV);
    let boot = Boot::data_file(&path.to_string_lossy()).expect("the file opens as a boot");
    assert!(
        !boot.graph_on_canvas(),
        "the canvas holds the chart; the rails hold the Protocol"
    );
    let win = Window::over(boot);
    assert!(!win.app.graph_on_canvas());
    assert!(
        win.app.protocol_model().has_assets(),
        "the rails have something to draw"
    );
}

/// The run state a saved Protocol is remembered in is **never run** — because
/// brightfield writes the spec and no run record, so there is no run to report.
#[test]
fn a_saved_protocol_is_remembered_as_never_run() {
    let dir = TempDir::new("run-state");
    let path = dir.write("harbour.csv", HARBOUR_CSV);
    let mut win =
        Window::over(Boot::data_file(&path.to_string_lossy()).expect("the file opens as a boot"));
    win.save_through_the_palette();
    let saved = dir.path().join("arcform.yaml");
    assert!(saved.is_file(), "the palette's Save wrote the spec");
    let layout = win.app.layout();
    let recent = layout
        .recents
        .iter()
        .find(|r| r.id == saved.to_string_lossy())
        .expect("the save is remembered");
    assert_eq!(recent.run, RunState::NeverRun);
    assert_eq!(recent.name, "harbour");
}

/// A hand-written one-step Protocol manifest: one `op:` step, `name` and
/// `op` as given.
///
/// Written here rather than opened as a data file because **every one-step
/// Protocol the rest of this suite has is the generated one**, whose step is
/// `load`, of kind `sql`, at status `not run`. Against that fixture alone,
/// `latest_log_entry` could return the literal string `load · sql · not run` and
/// go unnoticed — measured: 92 tests stay green on that substitution. A step
/// named and kinded differently is what tells a format from a constant.
fn one_step_manifest(name: &str, with: &str) -> String {
    format!(
        "name: readings\nengine: duckdb\ndb: build/readings.db\nsteps:\n  \
         - name: {name}\n{with}"
    )
}

/// A `http_fetch@1` step body — the operator's own `with:` fields, which the
/// manifest parser validates, so a typo here is a load failure rather than a
/// silently different fixture.
const FETCH: &str = "    op: http_fetch@1\n    with:\n      url:                      https://example.invalid/readings.parquet\n      out:                      build/readings.parquet\n";

/// A `parquet_export@1` step body, for the same reason.
const EXPORT: &str = "    op: parquet_export@1\n    with:\n      input:                       readings\n      dest: build/readings.parquet\n";

/// A run record over a hand-written Protocol, with `outcome` as its outcome.
///
/// The run a contract carries, put there directly: executing the step is
/// `arc`'s, needs a network and an engine this test binary has neither of, and
/// what the strip reads is the header a finished run WRITES. The other fields
/// are what a run that finished would carry, and none of them reaches the
/// strip — which is itself part of the claim below, since a summary reading
/// the id or a timestamp would not move when the outcome does.
fn run_record(outcome: Outcome) -> RunView {
    RunView {
        run_id: "2026-09-16T09-00-00Z".to_string(),
        protocol: "readings".to_string(),
        outcome,
        started_at: Some("2026-09-16T09:00:00Z".to_string()),
        finished_at: Some("2026-09-16T09:04:00Z".to_string()),
        complete: true,
        params: Vec::new(),
        checks: brightfield_protocol::contract::ChecksSummary::default(),
    }
}

/// **The ledger strip's summary reads the RUN's state, and it is derived.**
///
/// AC2, both halves in one loop. The first row is the run-less Protocol a
/// hand-written manifest produces — the same state a data file opens in — and
/// the strip has to say *last run · not run* over it. The rows after it give
/// the same Protocol a run record whose outcome differs, and the strip has to
/// say each outcome's own word.
///
/// **What makes this a test of derivation rather than of a literal.** Five
/// documents read back off the galleys the painter was handed. A summary that
/// hard-coded *not run* fails on row two; a summary that hard-coded any
/// outcome fails on row one and on three of the four others; and a summary
/// that read the sheet row's `status` string instead of the run record fails
/// on each row after the first, because the hand-written manifest's step is
/// unrun in all five, which the loop asserts before it reads the strip.
///
/// The step's name and operator alternate down the rows while the outcome
/// moves independently of them, so a summary that reached for the step —
/// its label, its kind, its status — could not track the column that changes.
///
/// The step's own *status* is deliberately not varied here. It is the spine's
/// column, from the per-step map, and
/// `the_strip_reads_the_run_and_the_spine_reads_the_step` is where the two are
/// held apart on one screen.
#[test]
fn the_ledger_strips_summary_reads_the_runs_state_and_not_a_literal() {
    use brightfield_workbench::arrangement::LEDGER_RAIL;

    for (step, body, run, want) in [
        ("ingest_readings", FETCH, None, "last run \u{b7} not run"),
        (
            "tide_gauge",
            EXPORT,
            Some(Outcome::Success),
            "last run \u{b7} success",
        ),
        (
            "ingest_readings",
            FETCH,
            Some(Outcome::Error),
            "last run \u{b7} failed",
        ),
        (
            "tide_gauge",
            EXPORT,
            Some(Outcome::Partial),
            "last run \u{b7} partial",
        ),
        (
            "ingest_readings",
            FETCH,
            Some(Outcome::Unknown),
            "last run \u{b7} unrecognised",
        ),
    ] {
        let mut inputs = protocol::load_protocol_str(&one_step_manifest(step, body), &[])
            .unwrap_or_else(|e| panic!("the hand-written manifest loads: {e}"));
        assert_eq!(
            inputs.sheet_rows.len(),
            1,
            "the fixture is a Protocol of ONE step, or the rail does not \
             collapse and there is no strip to read"
        );
        assert_eq!(
            inputs.sheet_rows[0].status, "not run",
            "the manifest loader leaves the step unrun in every row of this \
             loop, which is what makes the summary's movement the run's"
        );
        inputs.run = run.map(run_record);

        let mut win = Window::over(Boot::protocol(inputs, Flow::Vertical, None));
        let rect = win
            .app
            .region_rect(LEDGER_RAIL)
            .expect("the ledger rail drew");
        let words = win.drawn_text_in(rect);
        assert!(
            words.iter().any(|w| w == want),
            "the ledger's strip drew {words:?}, which does not contain \
             {want:?} — the summary is not reading this Protocol's run record"
        );
    }
}

/// **The ledger strip's names are Run log, Problems, Versions and Editor, in that
/// order, and Steps is not among them.**
///
/// AC1, read off geometry rather than off a bag of strings: each name is
/// looked up by the rect the strip recorded for it, at its index, so a rail
/// that drew the right four words in the wrong order fails. The negative is
/// the whole strip's galleys, so a fifth name saying *Steps* fails it wherever
/// it drew.
///
/// The strip's words are each pane's own `Subject` title, read through
/// `pane_title_of`, so this is also the assertion that the four ids
/// `LEDGER_PANES` declares resolve to the four panes intended — an id no
/// registry has would draw the id itself.
#[test]
fn the_ledger_strip_names_the_run_record_and_not_the_steps() {
    use brightfield_workbench::arrangement::LEDGER_RAIL;

    let dir = TempDir::new("ledger-names");
    let path = dir.write("harbour.csv", HARBOUR_CSV);
    let mut win =
        Window::over(Boot::data_file(&path.to_string_lossy()).expect("the file opens as a boot"));

    for (index, want) in ["Run log", "Problems", "Versions", "Editor"]
        .iter()
        .enumerate()
    {
        let rect = win
            .app
            .rail_name_rect(LEDGER_RAIL, index)
            .unwrap_or_else(|| panic!("the ledger strip drew no name at index {index}"));
        let words = win.drawn_text_in(rect);
        assert!(
            words.iter().any(|w| w == want),
            "the ledger strip's name at index {index} drew {words:?}, which \
             does not read {want:?} — the rail's panes are out of order or \
             one of them is not the pane the arrangement names"
        );
    }
    assert_eq!(
        win.app.rail_name_rect(LEDGER_RAIL, 4),
        None,
        "the ledger strip drew a fifth name, so its panes are not the four \
         the ledger declares"
    );

    let rail = win
        .app
        .region_rect(LEDGER_RAIL)
        .expect("the ledger rail drew");
    let words = win.drawn_text_in(rail);
    assert!(
        !words.iter().any(|w| w == "Steps"),
        "the ledger strip drew {words:?}, which names Steps — the step list \
         is the navigator spine's, and a rail repeating it puts the one step \
         on the screen twice"
    );
}

/// **Clicking Log opens the rail on the Log pane and its not-run empty state,
/// and Quality likewise.**
///
/// AC3, driven as a reader drives it: the rail is collapsed to its strip on a
/// data file, and a click on a name at the rect the strip recorded is what
/// reopens it on that pane. The pane is then identified two ways at once — the
/// rail reports the `Subject` title of the pane it is showing, and the frame
/// carries that pane's empty-state headline and body line — so a rail that
/// opened on the wrong pane fails on the subject, and one that sent the pane
/// to the wrong document's draw path, where no item answers to its key, fails
/// on the empty state it then does not draw.
///
/// The subject cannot be read off the galleys: the strip draws all four names
/// whichever pane is open, and a pane's own header band is suppressed under
/// that strip. `MeridianApp::rail_pane_title` is the hook, and the body is the
/// independent half beside it.
///
/// The two panes are read in one test because the claim is about the pair: the
/// bodies differ in one line, and a test that read only one of them would pass
/// over a rail that drew the same pane under both names.
#[test]
fn clicking_log_on_the_strip_opens_the_rail_on_the_not_run_empty_state() {
    use brightfield_workbench::arrangement::LEDGER_RAIL;

    let dir = TempDir::new("ledger-log");
    let path = dir.write("harbour.csv", HARBOUR_CSV);
    let mut win =
        Window::over(Boot::data_file(&path.to_string_lossy()).expect("the file opens as a boot"));

    for (index, title, line) in [
        (
            0,
            "Run log",
            "The last run's log appears here once the Protocol runs.",
        ),
        (
            1,
            "Problems",
            "Each step the last run failed appears here, with why, once the \
             Protocol runs.",
        ),
    ] {
        win.pick_rail_tab(LEDGER_RAIL, index);
        let rect = win
            .app
            .region_rect(LEDGER_RAIL)
            .expect("the ledger rail drew");
        let words = win.drawn_text_in(rect);
        assert!(
            words.iter().any(|w| w == title),
            "picking the ledger strip's name at index {index} left it drawing \
             {words:?}, which does not carry {title:?} as the open pane's own \
             header"
        );
        assert!(
            words.iter().any(|w| w == "Not run"),
            "the rail opened on {title} over a Protocol with no run behind it \
             and drew {words:?}, which carries no not-run empty state"
        );
        assert!(
            words.iter().any(|w| w == line),
            "the {title} pane's body drew {words:?}, which does not say what \
             would fill it: {line:?}"
        );
    }
}

/// **The strip reads the run and the spine reads the step, on one screen.**
///
/// The run's state is drawn in one place. Hugh ruled on 2026-09-11, from the running
/// app, that both stay: the navigator spine's step row keeps the STEP's
/// status, and the ledger strip reads `last run \u{b7} not run` as the RUN's
/// state. The step row now carries that status as its mark, the not-run glyph
/// a screen reader names, rather than as words, so the words are drawn in one
/// place: this asserts the mark, and that nothing else on the first screen
/// draws the words a second time.
///
/// **The negative is counted over the whole frame, not searched band by
/// band.** A band-by-band search passes when it looks in the wrong place, and
/// a region that draws no rect this frame — the status band is an overlay and
/// has one only when it has a line to draw — would be skipped silently by one.
/// Counting every galley the frame paints instead, and then placing each of
/// them, cannot be vacuous: one galley carries the words and it is inside the
/// ledger rail, so no other place has them. The named bands are read after
/// that, because the count says how many there are and these say a particular
/// band is not where one of them went.
#[test]
fn the_strip_reads_the_run_and_the_spine_reads_the_step() {
    use brightfield_workbench::arrangement::{
        LEDGER_RAIL, NAVIGATOR_RAIL, STATUS_BAND, TITLE_BAND,
    };

    let dir = TempDir::new("one-place");
    let path = dir.write("harbour.csv", HARBOUR_CSV);
    let mut win =
        Window::over(Boot::data_file(&path.to_string_lossy()).expect("the file opens as a boot"));
    if win.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
        win.app.open_queue().ask_verb("cycle-spine-width");
        win.settle();
    }

    let ledger = win
        .app
        .region_rect(LEDGER_RAIL)
        .expect("the ledger rail drew");
    let strip_words = win.drawn_text_in(ledger);
    assert!(
        strip_words.iter().any(|w| w == "last run \u{b7} not run"),
        "the ledger strip drew {strip_words:?}, which does not read the run's \
         state"
    );

    let spine = win
        .app
        .region_rect(NAVIGATOR_RAIL)
        .expect("the navigator rail drew");
    let step = win
        .app
        .spine_rows()
        .iter()
        .find(|row| row.role == SpineRole::Step)
        .expect("the navigator spine drew a step row");
    assert_eq!(
        step.mark,
        Some(meridian_egui::StepMark::NotRun),
        "the navigator spine's step row is marked {:?}, which does not carry \
         the step's own status, which the spine keeps",
        step.mark
    );
    assert!(
        spine.contains_rect(step.rect),
        "the step row at {:?} is outside the navigator rail at {spine:?}",
        step.rect
    );

    let whole: Vec<String> = win
        .drawn_text()
        .into_iter()
        .filter(|w| w.contains("not run"))
        .collect();
    assert_eq!(
        whole.len(),
        1,
        "the first screen drew {whole:?} — the run's state belongs to the \
         ledger strip and the step's to the spine's mark, so a second galley \
         carrying the words is a second place drawing the state"
    );
    let in_ledger = strip_words.iter().filter(|w| w.contains("not run")).count();
    assert_eq!(
        in_ledger, 1,
        "the one galley reading `not run` is not in the ledger rail: {whole:?}"
    );

    // …and the title band, read by its own rect. It draws on each frame of
    // this window, so a missing rect is a failure rather than a skip. The
    // status band is an `Extent::Overlay` and has a rect on a frame it has a
    // line for, and `StatusDrawn::drawn` is what says whether this was one.
    let rect = win
        .app
        .region_rect(TITLE_BAND)
        .unwrap_or_else(|| panic!("the title band drew no rect to read"));
    let words = win.drawn_text_in(rect);
    assert!(
        !words.iter().any(|w| w.contains("not run")),
        "the title band drew {words:?}, which carries the run's state"
    );
    match win.app.region_rect(STATUS_BAND) {
        Some(rect) => {
            let words = win.drawn_text_in(rect);
            assert!(
                !words.iter().any(|w| w.contains("not run")),
                "the status band drew {words:?}, which carries the run's state"
            );
        }
        None => assert!(
            win.app.rail().drawn.is_empty(),
            "the status rail reports entries {:?} but pushed no rect, so this \
             screen's status band went unread",
            win.app.rail().drawn
        ),
    }
}

/// **The ledger default is re-derived when a document is adopted, in both
/// directions.**
///
/// `apply_ledger_default` runs at construction and again in `adopt_boot`, and
/// its own doc says why the second call exists: *"opening a Protocol of several
/// steps into this window gives that Protocol its rail back."* Deleting the
/// `adopt_boot` call left 314 tests green, because a test that reads the rail's
/// height reads it on a window CONSTRUCTED over the document it is asking
/// about, and construction has its own call.
///
/// So this opens a second document into a window that already has one, both
/// ways round, and reads the rail's DRAWN height each time. One window, three
/// documents, three heights.
#[test]
fn adopting_a_document_re_derives_the_ledger_default() {
    use brightfield_workbench::arrangement::LEDGER_RAIL;

    let region =
        brightfield_workbench::arrangement::default_arrangement().expect_region(LEDGER_RAIL);
    let strip = region.collapsed_extent().expect("the collapsed measure");
    let open = region.default_extent().expect("the declared measure");

    let dir = TempDir::new("adopt-ledger");
    let path = dir.write("harbour.csv", HARBOUR_CSV);
    let many = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/protocol/edgar_gleif/arcform.yaml");

    // A window over the data file: one step, so the rail is its strip.
    let mut win =
        Window::over(Boot::data_file(&path.to_string_lossy()).expect("the file opens as a boot"));
    let height = |win: &mut Window| -> f32 {
        win.settle();
        win.app
            .region_rect(LEDGER_RAIL)
            .expect("the ledger rail drew")
            .height()
    };
    assert!(
        (height(&mut win) - strip).abs() < 0.5,
        "the window did not open collapsed, so neither reading below is a change"
    );

    // …and the many-step Protocol adopted into that same window, through the
    // route a front door row takes. `Boot::open` refuses a run-less manifest
    // unless the offline gate is lifted — the same opt-in `one_window.rs`
    // makes, set and removed around the one call that needs it, which the
    // mandated `--test-threads=1` keeps ordered. The other manifest fixtures
    // in this binary go through `load_protocol_offline`, which does not gate,
    // so the variable is read here and not by them.
    let ctx = win.ctx.clone();
    std::env::set_var(protocol::OFFLINE_VAR, "1");
    win.app
        .open_protocol_path(&ctx, many.to_str().expect("utf-8 fixture path"));
    std::env::remove_var(protocol::OFFLINE_VAR);
    let after = height(&mut win);
    assert!(
        (after - open).abs() < 0.5,
        "a Protocol of {} steps adopted into this window drew its ledger rail \
         {after} points tall where it declares {open} — the default is decided \
         once at construction, so the rail a reader is given belongs to the \
         document they closed",
        win.app.protocol_model().sheet().len()
    );
    assert!(
        win.app.protocol_model().sheet().len() > 1,
        "the fixture Protocol has one step, so the two states are the same one"
    );

    // …and back: the data file adopted into the window the Protocol left.
    win.app.open_data_file(&ctx, &path.to_string_lossy());
    let back = height(&mut win);
    assert!(
        (back - strip).abs() < 0.5,
        "a one-step Protocol adopted into this window drew its ledger rail \
         {back} points tall where its strip is {strip} — 180 points of rail \
         holding one row, kept from the document before it"
    );
}

/// **AC4 — a one-step Protocol opens with its ledger rail closed to its strip,
/// and the strip names the step.**
///
/// Two halves, and both are read off a frame the window drew rather than off
/// the state the window holds. The rail's **drawn** height comes back through
/// `MeridianApp::region_rect`, so a rail that was recorded collapsed and drawn
/// at its full height fails here; the strip's words come back through
/// [`Window::drawn_text_in`], which is the galleys the painter was handed.
///
/// Driven through `Boot::data_file` and a real frame, the way the shell opens
/// a file, rather than by calling the collapse path: a criterion driven
/// through the function it is implemented by passes with the gesture missing.
///
/// The **other** half of the claim is the one that keeps the protocol
/// baselines still. A Protocol of several steps is not a one-row list, so its
/// rail opens at the height it declares and its strip carries no summary; the
/// same assertions are made over `examples/protocol/edgar_gleif`, in the
/// negative, in the same test — because "collapsed for one step" and
/// "collapsed always" are the same reading of a window with one file in it.
#[test]
fn a_one_step_protocol_opens_with_the_ledger_closed_to_its_strip() {
    use brightfield_workbench::arrangement::LEDGER_RAIL;

    let region =
        brightfield_workbench::arrangement::default_arrangement().expect_region(LEDGER_RAIL);
    let strip = region
        .collapsed_extent()
        .expect("the ledger rail declares what it collapses to");
    let open = region
        .default_extent()
        .expect("the ledger rail declares what it opens at");
    assert!(
        strip < open,
        "the ledger's collapsed measure {strip} is not smaller than its \
         declared {open}, so nothing below distinguishes the two states"
    );

    let dir = TempDir::new("ledger-strip");
    let path = dir.write("harbour.csv", HARBOUR_CSV);
    let mut win =
        Window::over(Boot::data_file(&path.to_string_lossy()).expect("the file opens as a boot"));
    let rect = win
        .app
        .region_rect(LEDGER_RAIL)
        .expect("the ledger rail drew");
    assert!(
        (rect.height() - strip).abs() < 0.5,
        "opening a data file drew the ledger rail {} points tall where the \
         strip it collapses to is {strip} — it opened at its declared {open}, \
         which is 180 points of rail holding one row",
        rect.height()
    );

    // The RUN's state, said at the strip's trailing end. `not run` is derived
    // rather than written: a data file opens as a Protocol no run stands
    // behind, and the absence of a run record IS that state.
    let words = win.drawn_text_in(rect);
    assert!(
        words.iter().any(|w| w == "last run \u{b7} not run"),
        "the collapsed ledger's strip drew {words:?}, which does not name the \
         last run's state"
    );
    let summary = win
        .app
        .rail_summary_rect(LEDGER_RAIL)
        .expect("the strip drew a summary");
    let control = win
        .app
        .rail_collapse_rect(LEDGER_RAIL)
        .expect("the strip drew its collapse control");
    assert!(
        summary.right() <= control.left(),
        "the summary drew at {summary:?} and the collapse control at \
         {control:?} — the summary is under the control the reader clicks"
    );
    assert!(
        rect.contains_rect(summary),
        "the summary drew at {summary:?}, outside the rail's own {rect:?}"
    );

    // …and a Protocol of several steps keeps the rail it declares, AND keeps
    // the summary — which is the half of this test the recut moves. While the
    // summary was a summary of one step, a many-step Protocol had none to
    // give and the assertions here were that it drew nothing. The summary is
    // now the RUN's state, and a run of six steps has a state exactly as a run
    // of one does: the contract's *"for a Protocol of one step or many"*
    // clause. What still distinguishes the two windows is the rail's height.
    let spec = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/protocol/edgar_gleif/arcform.yaml");
    let inputs = protocol::load_protocol_offline(spec.to_str().expect("utf-8 fixture path"))
        .unwrap_or_else(|e| panic!("load {}: {e}", spec.display()));
    let mut many = Window::over(Boot::protocol(inputs, Flow::Vertical, None));
    let rect = many
        .app
        .region_rect(LEDGER_RAIL)
        .expect("the ledger rail drew");
    assert!(
        (rect.height() - open).abs() < 0.5,
        "a Protocol of several steps drew its ledger rail {} points tall where \
         it declares {open} — the collapse is not conditioned on the step \
         count and the protocol baselines move with it",
        rect.height()
    );
    assert!(
        many.app.rail_summary_rect(LEDGER_RAIL).is_some(),
        "the ledger's strip drew no summary over a Protocol of several steps, \
         so the run's state is missing from the window that most has a run to \
         report"
    );
    let words = many.drawn_text_in(rect);
    assert!(
        words.iter().any(|w| w == "last run \u{b7} not run"),
        "the many-step window's ledger drew {words:?}, which does not read \
         the run's state — the summary is still conditioned on the step count"
    );
    assert!(
        !words.iter().any(|w| w.contains(" \u{b7} sql \u{b7} ")),
        "the many-step window's ledger drew a step summary: {words:?}"
    );
}

/// **A document saved with the grid transposed reopens transposed.**
///
/// The gesture a reader has, end to end and through no shortcut: the switch
/// on the grid pane's own header band is thrown by a click at the rect the
/// frame drew it at, Save is reached through the command palette, the layout
/// the shell would write on exit is flushed to disk, and a **second window**
/// — over an empty boot, built on what `persist::load` read back — is sent
/// to the manifest that was written. What is read at the end is
/// `MeridianApp::grid_layout`, the state the next frame draws from, not the
/// field on the record.
///
/// The second window is asserted to open on **rows** before it is sent
/// anywhere, which is the assertion that makes the last one mean something: a
/// window that was already transposed would read `Columns` at the end whether
/// or not a single byte of this survived the round trip. It is also why the
/// reopen goes through a new window rather than through the one that saved —
/// `grid_layout` is a latch on the window, and the window that threw the
/// switch is still holding it.
///
/// Watched redden, two mutations. Deleting the `grid_layout_of` restore from
/// `MeridianApp::open_protocol_path` fails at the last assertion with `Rows`
/// — the record written and not read. Passing `GridLayout::default()`
/// instead of `self.grid_layout` to `remember` in `save_protocol` fails the
/// same way, which is the write half.
#[test]
fn a_document_saved_transposed_reopens_transposed() {
    let dir = TempDir::new("transposed-reopen");
    let path = dir.write("harbour.csv", HARBOUR_CSV);
    let mut win = Window::over(Boot::data_file(&path.to_string_lossy()).expect("the file opens"));
    assert_eq!(
        win.app.grid_layout(),
        brightfield_workbench::GridLayout::Rows,
        "a data file did not open on its rows, so the throw below is not a \
         change and nothing after it is a round trip"
    );
    win.transpose_the_grid();
    win.save_through_the_palette();

    let layout_path = dir.path().join(brightfield_workbench::persist::LAYOUT_FILE);
    let written = win
        .app
        .flush_layout(&layout_path)
        .expect("saving a Protocol remembers it, which leaves the layout dirty");
    assert!(
        written.is_ok(),
        "the layout file did not write: {written:?}"
    );
    let (restored, outcome) = brightfield_workbench::persist::load(
        &layout_path,
        brightfield_shell::startup::default_layout,
    );
    assert_eq!(
        outcome,
        brightfield_workbench::persist::LoadOutcome::Restored,
        "the layout written after a save came back as {outcome:?}"
    );

    let mut reopened = Window::with_layout(Boot::empty(), restored);
    assert_eq!(
        reopened.app.grid_layout(),
        brightfield_workbench::GridLayout::Rows,
        "a fresh window opened transposed before it was sent to any document, \
         so the assertion below cannot tell a restore from a latch"
    );
    let manifest = OneStepProtocol::manifest_path_in(dir.path());
    let spelled = manifest.to_str().expect("utf-8 manifest path").to_string();
    reopened.app.open_protocol_path(&reopened.ctx, &spelled);
    reopened.settle();
    assert_eq!(
        reopened.app.grid_layout(),
        brightfield_workbench::GridLayout::Charts,
        "the document was saved with the grid transposed and reopened on its \
         rows — the layout the reader left it in did not survive the save"
    );
}

/// **Two documents remembered in one saved layout each restore their own grid
/// layout when opened through the front door's row — not whichever row the
/// lookup happens to answer with.**
///
/// One `SavedLayout` carries two rows, `A` transposed and `B` on its rows,
/// seeded directly with `SavedLayout::remember` rather than through two save
/// gestures: what is under test is the read `open_protocol_path` makes,
/// [`brightfield_workbench::persist::SavedLayout::grid_layout_of`], and that
/// function does not care how its row arrived. Both are real, distinct data
/// files a `Boot::open` can actually load, opened one after the other through
/// the same window — the front door's own route, the one a click on either
/// row takes — with `MeridianApp::grid_layout` read back after each.
///
/// `A` is opened first so a lookup that quietly answers "whichever row is at
/// the head of the list" is caught immediately rather than on the
/// second call; `B` is opened second so the opposite bug — "whichever row is
/// at the tail" — is caught too. Between the two, `open_protocol_path`
/// re-remembers each row it opens, which is the ordinary product behaviour
/// and not incidental to this test: it is what proves the lookup is keyed on
/// the id passed at each call rather than on a position that reshuffles under
/// it.
///
/// Watched redden, one mutation: rewriting `grid_layout_of` to ignore `id`
/// and return `self.recents.first().map(|r| r.grid_layout)` — fails at `A`,
/// which reads back `B`'s rows layout instead of its own transposed one.
#[test]
fn each_remembered_document_restores_its_own_grid_layout() {
    let dir_a = TempDir::new("two-documents-a");
    let dir_b = TempDir::new("two-documents-b");
    let path_a = dir_a.write("harbour.csv", HARBOUR_CSV);
    let path_b = dir_b.write("harbour.csv", DECLINED_FIRST_CSV);
    let spelled_a = path_a.to_str().expect("utf-8 fixture path").to_string();
    let spelled_b = path_b.to_str().expect("utf-8 fixture path").to_string();
    assert_ne!(
        spelled_a, spelled_b,
        "the two fixtures share a path, so the lookup below cannot tell them apart"
    );

    let mut layout = default_layout();
    layout.remember(brightfield_workbench::Recent {
        id: spelled_a.clone(),
        name: "A".to_string(),
        run: RunState::NeverRun,
        grid_layout: brightfield_workbench::GridLayout::Charts,
        grid_sort: Default::default(),
        grid_scale: Default::default(),
        opened_at: 1_000,
    });
    layout.remember(brightfield_workbench::Recent {
        id: spelled_b.clone(),
        name: "B".to_string(),
        run: RunState::NeverRun,
        grid_layout: brightfield_workbench::GridLayout::Rows,
        grid_sort: Default::default(),
        grid_scale: Default::default(),
        opened_at: 2_000,
    });

    let mut win = Window::with_layout(Boot::empty(), layout);

    win.app.open_protocol_path(&win.ctx, &spelled_a);
    win.settle();
    assert_eq!(
        win.app.grid_layout(),
        brightfield_workbench::GridLayout::Charts,
        "A was saved transposed and opened on its rows — the row a click on \
         A's own front-door entry takes did not restore A's own layout"
    );

    win.app.open_protocol_path(&win.ctx, &spelled_b);
    win.settle();
    assert_eq!(
        win.app.grid_layout(),
        brightfield_workbench::GridLayout::Rows,
        "B was saved on its rows and opened transposed — the row a click on \
         B's own front-door entry takes restored some other document's \
         layout instead of B's own"
    );
}

/// **A launch that boots straight onto a saved document's own path opens on
/// the layout saved for it** — the route `main.rs` takes, not only a click on
/// the front door's row.
///
/// The path is saved transposed, then a fresh window is built exactly the way
/// `main` builds one: `startup::opening_boot` over the path (in place of the
/// spec `main` would have read off the command line), handed to
/// `MeridianApp::with_layout`'s device-free twin over the saved layout
/// `startup::boot_layout` would have read off disk. `MeridianApp::grid_layout`
/// is read back after the window settles — the state the first frame draws
/// from, not the field on the record, which is what would still read
/// `Columns` if the window were not consulting it.
///
/// Watched redden, one mutation: seeding the window's `grid_layout` from
/// `crate::app::GridLayout::default()` regardless of what the boot names —
/// which is what the args route did before this — fails here at `Rows`,
/// where the document was saved transposed.
#[test]
fn a_launch_over_a_saved_path_opens_on_its_own_grid_layout() {
    let dir = TempDir::new("args-route-transposed");
    let path = dir.write("harbour.csv", HARBOUR_CSV);
    let spelled = path.to_str().expect("utf-8 fixture path").to_string();

    let mut saved = default_layout();
    saved.remember(brightfield_workbench::Recent {
        id: spelled.clone(),
        name: "Harbour".to_string(),
        run: RunState::NeverRun,
        grid_layout: brightfield_workbench::GridLayout::Charts,
        grid_sort: Default::default(),
        grid_scale: Default::default(),
        opened_at: 1_000,
    });

    let boot =
        opening_boot(Some(&spelled), None, Flow::Vertical, None).expect("the named file opens");
    let win = Window::with_layout(boot, saved);

    assert_eq!(
        win.app.grid_layout(),
        brightfield_workbench::GridLayout::Charts,
        "a launch straight onto a saved path opened on its rows — the args \
         route does not consult the layout saved for the document it was \
         told to open"
    );
}
