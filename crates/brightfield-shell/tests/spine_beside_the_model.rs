//! The model pane holds its Protocol's spine, built again on a frame when the model's generation
//! or shared fold state moves, and the navigator rail draws it beside the pane and beside a
//! table's grid. Windows are headless, as in the model pane's own tests. A test reads the spine
//! the window holds through `model_spine_rows`, and what the rail drew through `spine_rows`.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::support::harness::{button as button_at, runner};
use brightfield_shell::design::Mode;
use brightfield_shell::model_inspector::ModelAction;
use brightfield_shell::model_pane::ModelPane;
use brightfield_shell::protocol::{SpineRole, SpineRow, MODEL_STEP};
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_workbench::arrangement;

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-spine-model-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols"] {
            std::fs::create_dir_all(root.join(sub)).expect("a scratch folder");
        }
        // Set once, before any test in this file reads them, and never changed.
        std::env::set_var(
            brightfield_shell::startup::CONFIG_DIR_VAR,
            root.join("config"),
        );
        std::env::set_var(
            brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR,
            root.join("protocols"),
        );
        std::env::set_var("ARCFORM_HISTORY_DIR", root.join("history"));
        std::env::set_var("ARCFORM_DB_DIR", root.join("db"));
        root
    })
}

/// The retail extract: eight CSVs, and the model written for them, whose joins the spine leads
/// with. The own-files fixture's discovery proposes no join, so its spine has no joined tables.
fn fixture() -> PathBuf {
    scratch();
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../brightfield-ossie/fixtures/retail_extract")
}

/// One headless window that opened the fixture folder and saved its written model.
struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    /// The frame clock, which a click needs to move on between frames.
    time: f64,
}

impl Window {
    fn over_fixture() -> Self {
        Self::open(&fixture(), true)
    }

    /// The engine's own-files fixture as discovery left it: no join, no written model saved.
    fn over_own_files() -> Self {
        scratch();
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../brightfield-engine/tests/data/own_files");
        Self::open(&dir, false)
    }

    fn open(dir: &Path, save_written: bool) -> Self {
        let mut win = Self {
            app: MeridianApp::headless(Boot::empty(), Mode::Light).running_with(Some(runner())),
            ctx: egui::Context::default(),
            time: 0.0,
        };
        win.frame(Vec::new());
        win.app
            .open_path_knowing(&win.ctx, &dir.to_string_lossy(), &[]);
        // The open's full pass lands before the test looks, then the written model is saved over
        // the one discovery found, which makes the silver tables and the joins the spine reads.
        let pane = win
            .app
            .model_pane_mut()
            .expect("the folder opens into the model pane");
        pane.finish_discovery();
        if save_written {
            let text = std::fs::read_to_string(dir.join("model.ossie.yaml")).unwrap();
            pane.save_model(brightfield_ossie::read(&text).unwrap())
                .expect("the written model runs");
        }
        win.frame(Vec::new());
        // The open leaves the sources browser over the window, which would take every click.
        if win.app.sources_browser().is_some() {
            win.frame(vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]);
            win.frame(Vec::new());
        }
        win
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        let _ = self.frame_output(events);
    }

    fn frame_output(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
        self.time += 1.0;
        let raw = egui::RawInput {
            time: Some(self.time),
            // Tall enough that every row of the retail Protocol's spine is drawn inside the rail,
            // beside the model pane and beside the grid, so a click lands without scrolling. The
            // rail stops above the bottom console and the status band, and at 1600 points the
            // spine's last table row was drawn under them, where a click opens nothing.
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 2000.0),
            )),
            events,
            ..Default::default()
        };
        self.ctx.run_ui(raw, |ui| self.app.draw(ui))
    }

    fn rows(&self) -> Vec<SpineRow> {
        self.app
            .model_spine_rows()
            .expect("a frame built the spine")
    }

    fn pane(&self) -> &ModelPane {
        self.app.model_pane().expect("the model pane is open")
    }
}

/// Two of the joined tables of the written retail model, and the join between them.
const LISTED_TABLES: [&str; 2] = ["loyalty_visits", "customers"];
/// The written retail model's one possible join discovery proposed, which waits on the analyst:
/// `customer_segments` is listed with no join until it is kept.
const PROPOSED_JOIN: &str = "customer_segments_customers";
const PROPOSED_TABLE: &str = "customer_segments";

/// The checks that only read the window the retail fixture opens to, run over one window, since
/// each open runs the fixture's written model: the spine model first, drawn beside the pane, its
/// rows named controls, and the pane an open place above it.
#[test]
fn the_model_pane_draws_its_spine_beside_it() {
    let win = Window::over_fixture();
    the_model_pane_holds_its_protocols_spine_model_first(&win);
    a_protocol_of_several_sources_draws_its_spine_beside_the_model(&win);
    the_spine_rows_beside_the_model_are_named_controls(&win);
    the_model_pane_is_an_open_place_above_its_spine(&win);
}

fn the_model_pane_holds_its_protocols_spine_model_first(win: &Window) {
    let rows = win.rows();
    let model = rows
        .iter()
        .find(|r| r.role == SpineRole::Model && r.label == MODEL_STEP);
    assert!(model.is_some(), "no model row in {rows:?}");
    for table in LISTED_TABLES {
        assert!(
            rows.iter()
                .any(|r| r.role == SpineRole::Asset && r.label == table),
            "no row for {table} in {rows:?}"
        );
    }
    // The tables stand above the model that joins them.
    let at = |label: &str| rows.iter().position(|r| r.label == label).unwrap();
    assert!(at("customers") < at(MODEL_STEP));
}

#[test]
fn the_spine_follows_the_model_when_a_join_changes() {
    let mut win = Window::over_fixture();
    let before = win.rows();
    let joins = |rows: &[SpineRow]| {
        rows.iter()
            .find(|r| r.role == SpineRole::Model)
            .map(|r| r.kind.clone())
    };
    win.app
        .perform_model_action(&win.ctx, ModelAction::Keep(PROPOSED_JOIN.to_string()));
    win.frame(Vec::new());
    let after = win.rows();
    assert_ne!(before, after, "the spine did not follow the kept join");
    assert_ne!(joins(&before), joins(&after), "the model row's kind held");
    let model_after = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Model)
        .expect("model row drawn after join kept");
    assert!(
        model_after.kind.contains("join"),
        "model row reflects updated join count: {:?}",
        model_after.kind
    );
}

#[test]
fn a_missing_manifest_leaves_an_empty_spine_and_the_pane() {
    let mut win = Window::over_fixture();
    let manifest = win.pane().protocol.dir.join("arcform.yaml");
    std::fs::remove_file(&manifest).expect("the opened Protocol has a manifest");
    win.frame(Vec::new());
    let rows = win.rows();
    assert!(
        !rows.iter().any(|r| r.role == SpineRole::Asset),
        "table rows without a manifest: {rows:?}"
    );
    assert!(win.app.model_pane().is_some());
}

#[test]
fn a_manifest_change_rebuilds_the_spine() {
    let mut win = Window::over_fixture();
    assert!(!win.rows().iter().any(|r| r.label == "extra_step"));
    // A step written into the manifest, as a save from a table's grid does, with no model action.
    let manifest = win.pane().protocol.dir.join("arcform.yaml");
    let mut text = std::fs::read_to_string(&manifest).unwrap();
    text.push_str(
        "- name: extra_step\n  sql: models/01_load_customers.sql\n  produces:\n  - extra_table\n",
    );
    std::fs::write(&manifest, text).unwrap();
    // The write may land inside the clock's granularity of the last one.
    let file = std::fs::File::options()
        .write(true)
        .open(&manifest)
        .unwrap();
    file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(10))
        .unwrap();
    win.frame(Vec::new());
    assert!(
        win.rows()
            .iter()
            .any(|r| r.step_id() == Some("extra_step") || r.label == "extra_table"),
        "the new step is not in {:?}",
        win.rows()
    );
}

#[test]
fn a_model_with_no_join_still_lists_the_model_step() {
    // The own-files fixture's discovery proposes no join, so its model makes none.
    let mut win = Window::over_own_files();
    let rows = win.rows();
    let model: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r.role == SpineRole::Model)
        .map(|(at, _)| at)
        .collect();
    assert_eq!(model, vec![rows.len() - 1], "{rows:?}");
    assert_eq!(rows.last().unwrap().kind, "model \u{b7} 0 joins");
    win.frame(Vec::new());
}

/// Over the model pane the window fills Run while the spine it draws marks a step as owed a
/// run, and fills nothing once the run has landed. The Protocol's own document holds no steps
/// while the pane is shown, so the rule reads the pane's spine. The open runs the Protocol,
/// so the step owed a run is one written into the manifest after it.
#[test]
fn run_is_filled_over_the_model_pane_while_its_spine_owes_a_run() {
    use brightfield_shell::window::Filled;
    let mut win = Window::over_own_files();
    win.frame(Vec::new());
    assert!(win.app.model_pane().is_some(), "the model pane is not open");
    assert_eq!(
        win.app.filled_button(),
        Filled::None,
        "a Protocol whose every step ran at the open reads {:?}",
        win.app.filled_screen()
    );

    let dir = win.pane().protocol.dir.clone();
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::write(
        dir.join("models/99_extra.sql"),
        "create or replace table extra_table as select 1 as one;\n",
    )
    .unwrap();
    let manifest = dir.join("arcform.yaml");
    let mut text = std::fs::read_to_string(&manifest).unwrap();
    text.push_str("- name: extra_step\n  sql: models/99_extra.sql\n  produces:\n  - extra_table\n");
    std::fs::write(&manifest, text).unwrap();
    // The write may land inside the clock's granularity of the last one.
    let file = std::fs::File::options()
        .write(true)
        .open(&manifest)
        .unwrap();
    file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(10))
        .unwrap();
    let out = win.frame_output(Vec::new());
    assert_eq!(
        win.app.filled_button(),
        Filled::Run,
        "one frame after a manifest edit, the window reads {:?}",
        win.app.filled_screen()
    );
    let run = win.app.run_control_rect().expect("the title band drew Run");
    let run_key = brightfield_keys::keys_label("cmd-enter", brightfield_keys::KeyPlatform::host());
    let mut run_words = Vec::new();
    fn collect_in(shape: &egui::Shape, rect: egui::Rect, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => {
                let bounds = text.galley.rect.translate(text.pos.to_vec2());
                if rect.expand(1.0).contains_rect(bounds) {
                    out.push(text.galley.text().to_owned());
                }
            }
            egui::Shape::Vec(shapes) => {
                for child in shapes {
                    collect_in(child, rect, out);
                }
            }
            _ => {}
        }
    }
    for clipped in &out.shapes {
        collect_in(&clipped.shape, run, &mut run_words);
    }
    assert!(
        run_words.contains(&run_key),
        "Run was not drawn filled with {run_key} on the first frame after the manifest edit: {run_words:?}"
    );

    win.click(run.center());
    for _ in 0..200 {
        if win.app.model_pane_run().is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.frame(Vec::new());
    }
    assert!(
        win.app.model_pane_run().is_some(),
        "Run over the model pane left no run record"
    );
    win.frame(Vec::new());
    assert_eq!(
        win.app.filled_button(),
        Filled::None,
        "after the model's Protocol ran the window reads {:?}",
        win.app.filled_screen()
    );
}

impl Window {
    /// Click the last text drawn that reads `words`, such as a menu's item.
    fn click_text(&mut self, words: &str) {
        fn find(shape: &egui::Shape, words: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == words => {
                    Some(t.pos + t.galley.size() / 2.0)
                }
                egui::Shape::Vec(all) => all.iter().rev().find_map(|s| find(s, words)),
                _ => None,
            }
        }
        let shapes = self.frame_output(Vec::new()).shapes;
        let at = shapes
            .iter()
            .rev()
            .find_map(|clipped| find(&clipped.shape, words))
            .unwrap_or_else(|| panic!("nothing drawn reads {words:?}"));
        self.click(at);
    }

    fn click(&mut self, at: egui::Pos2) {
        // One frame for the whole click: the frame clock moves a second a frame, and a press
        // held across a second is no click.
        self.frame(vec![
            egui::Event::PointerMoved(at),
            button_at(at, true),
            button_at(at, false),
        ]);
        self.frame(Vec::new());
        self.frame(Vec::new());
    }

    fn drawn_row(&self, label: &str) -> brightfield_shell::protocol::SpineRowDrawn {
        self.app
            .spine_rows()
            .iter()
            .find(|r| r.label == label)
            .unwrap_or_else(|| panic!("no drawn row {label} in {:?}", self.app.spine_rows()))
            .clone()
    }
}

fn a_protocol_of_several_sources_draws_its_spine_beside_the_model(win: &Window) {
    let drawn = win.app.spine_rows();
    let at = |label: &str| {
        drawn
            .iter()
            .position(|r| r.label == label)
            .unwrap_or_else(|| panic!("no drawn row {label} in {drawn:?}"))
    };
    for table in LISTED_TABLES {
        assert!(at(table) < at(MODEL_STEP), "{table} follows the model row");
    }
    let model = &drawn[at(MODEL_STEP)];
    assert_eq!(model.role, SpineRole::Model);
    assert!(model.washed, "the model's row is not the selected one");
    // `customer_segments` has no join, and is listed with the other tables.
    assert!(
        drawn.iter().all(|r| !r.label.starts_with("NO JOIN")),
        "retired NO JOIN heading must not draw: {drawn:?}"
    );
    assert!(
        drawn.iter().all(|r| r.role != SpineRole::StageHeader),
        "a short Protocol's list has no stage headings: {drawn:?}"
    );
    assert!(at(PROPOSED_TABLE) < at(MODEL_STEP));
    let canvas = win
        .app
        .region_rect(arrangement::CANVAS)
        .expect("the canvas drew");
    for row in drawn {
        assert!(
            row.rect.max.x <= canvas.min.x + 0.5,
            "{} reaches into the model pane: {:?} vs {canvas:?}",
            row.label,
            row.rect
        );
    }
}

/// The labels of the spine's rows as drawn, the head row first.
fn spine_labels(win: &Window, count: usize) -> Vec<String> {
    win.app
        .spine_rows()
        .iter()
        .take(count)
        .map(|r| r.label.clone())
        .collect()
}

#[test]
fn a_click_on_a_tables_row_opens_its_grid_and_keeps_the_spine() {
    let mut win = Window::over_fixture();
    let before = win.app.spine_rows().to_vec();
    let row = win.drawn_row("customers");
    assert!(row.control, "the table's row is not a control");
    win.click(row.rect.center());
    assert!(win.app.chart_doc().grid_drawn().is_some(), "no grid opened");
    assert!(win.app.model_pane().is_some(), "the model pane was let go");
    assert!(win.app.is_model_behind_grid(), "the model is not waiting");
    assert_eq!(win.app.model_grid_table(), Some("customers"));
    // The spine stays the Protocol's while the table is in the grid.
    let after = spine_labels(&win, before.len());
    let was: Vec<String> = before.iter().map(|r| r.label.clone()).collect();
    assert_eq!(after, was, "the rows changed when the grid opened");
    assert!(
        win.drawn_row("customers").washed,
        "the table's row is not selected"
    );
    assert!(
        !win.drawn_row(MODEL_STEP).washed,
        "the model's row is still selected"
    );
    // The Protocol's graph is not what the head row's chip would put on the canvas, so the chip
    // is a readout.
    let chip = win
        .app
        .spine_rows()
        .first()
        .and_then(|head| head.chip)
        .expect("the head row drew the graph chip");
    assert!(!chip.live, "the graph chip is a control beside the grid");
    // The Columns tab beside the grid lists the opened table's columns, once
    // its profile has been read on a worker.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let columns: Vec<String> = loop {
        win.frame(Vec::new());
        if let Some(drawn) = win
            .app
            .column_explorer_drawn()
            .filter(|d| !d.rows.is_empty())
        {
            break drawn.rows.iter().map(|r| r.column.clone()).collect();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the Columns tab beside the grid listed no column"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    let customers = win
        .pane()
        .model
        .datasets
        .iter()
        .find(|d| d.name == "customers")
        .expect("the model has customers");
    for field in &customers.fields {
        assert!(
            columns.contains(&field.name),
            "the Columns tab lists no {} in {columns:?}",
            field.name
        );
    }
    assert!(!columns.iter().any(|c| c == "store_id"), "{columns:?}");
}

#[test]
fn the_model_row_goes_back_to_the_model() {
    let mut win = Window::over_fixture();
    let row = win.drawn_row("customers");
    win.click(row.rect.center());
    assert!(win.app.is_model_behind_grid());
    let model = win.drawn_row(MODEL_STEP);
    win.click(model.rect.center());
    assert!(!win.app.is_model_behind_grid());
    assert!(win.app.model_pane().is_some());
    assert!(
        win.drawn_row(MODEL_STEP).washed,
        "the model's row is not selected again"
    );
}

#[test]
fn another_tables_row_opens_that_table_instead() {
    let mut win = Window::over_fixture();
    let row = win.drawn_row("customers");
    win.click(row.rect.center());
    assert_eq!(win.app.model_grid_table(), Some("customers"));
    let other = win.drawn_row("loyalty_visits");
    win.click(other.rect.center());
    assert!(win.app.is_model_behind_grid());
    assert_eq!(win.app.model_grid_table(), Some("loyalty_visits"));
    assert!(win.app.chart_doc().grid_drawn().is_some());
    assert!(win.drawn_row("loyalty_visits").washed);
    assert!(!win.drawn_row("customers").washed);
}

#[test]
fn unsaved_grid_edits_hold_the_spine_click() {
    let mut win = dirty_customers_grid();
    let model = win.drawn_row(MODEL_STEP);
    // Without a Versions store, switching back to the model refuses and keeps the dirty grid.
    win.click(model.rect.center());
    assert!(win.app.is_model_behind_grid(), "the grid let go");
    assert!(
        win.app
            .notifications()
            .iter()
            .any(|n| n.title == "Could not keep unsaved edits in Versions"),
        "no notice of the Versions refusal"
    );

    // With a Versions store configured, clicking the model row succeeds without blocking.
    let history_root = std::env::temp_dir().join(format!(
        "bf-spine-model-click-versions-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&history_root);
    win.app
        .set_history(Some(brightfield_protocol::HistoryStore::At(history_root)));
    let model = win.drawn_row(MODEL_STEP);
    win.click(model.rect.center());
    assert!(
        !win.app.is_model_behind_grid(),
        "model row click with a Versions store must return to the model"
    );
}

#[test]
fn returning_to_model_over_clean_grid_ignores_models_own_unsaved_draft() {
    let mut win = Window::over_fixture();
    let model_file = win
        .app
        .model_pane()
        .expect("model pane open")
        .protocol
        .dir
        .join("model.ossie.yaml");

    // Create a refused file edit on the model pane itself so file_edit_unsaved()
    // stays true across frames.
    win.app.set_history(None);
    let pane = win.app.model_pane_mut().expect("model pane open");
    let broken = pane.file_text().replace("\ndatasets:\n", "\ndatasets: :\n");
    assert_ne!(broken, pane.file_text(), "the model YAML should be broken");
    pane.set_file_draft(broken);
    let _ = pane.tick_file_edit(0);
    let _ = pane.tick_file_edit(brightfield_shell::model_pane::FILE_PAUSE_MS);
    assert!(
        pane.file_error().is_some(),
        "broken model YAML should be refused"
    );
    assert!(
        win.app.model_pane().unwrap().file_edit_unsaved(),
        "refused model draft should remain unsaved"
    );
    win.frame(Vec::new());

    // Without a Versions store, opening a clean grid and returning to the model
    // must succeed and leave the model's own draft intact.
    let row = win.drawn_row("customers");
    win.click(row.rect.center());
    assert!(win.app.is_model_behind_grid());
    assert!(!win.app.chart_doc().has_unsaved_work());

    let model = win.drawn_row(MODEL_STEP);
    win.click(model.rect.center());
    assert!(
        !win.app.is_model_behind_grid(),
        "returning over a clean grid must not be blocked by the model's own draft"
    );
    assert!(
        win.app.model_pane().unwrap().file_edit_unsaved(),
        "the model's own unsaved draft must return intact"
    );

    // With a Versions store attached, a clean grid round-trip must also record
    // no new Unsaved version of model.ossie.yaml.
    let history_dir = scratch().join("model-roundtrip-history");
    let _ = std::fs::remove_dir_all(&history_dir);
    std::fs::create_dir_all(&history_dir).expect("history dir");
    let store = brightfield_protocol::HistoryStore::At(history_dir);
    win.app.set_history(Some(store.clone()));

    let row = win.drawn_row("customers");
    win.click(row.rect.center());
    assert!(win.app.is_model_behind_grid());
    let model = win.drawn_row(MODEL_STEP);
    win.click(model.rect.center());
    assert!(!win.app.is_model_behind_grid());
    assert!(win.app.model_pane().unwrap().file_edit_unsaved());

    let unsaved_model_versions = store
        .versions(&model_file)
        .map(|list| {
            list.versions
                .into_iter()
                .filter(|v| v.kind == brightfield_protocol::chart_history::HistoryKind::Unsaved)
                .count()
        })
        .unwrap_or(0);
    assert_eq!(
        unsaved_model_versions, 0,
        "returning to the model over a clean grid must not write a model.yaml version"
    );
}

#[test]
fn a_collapsed_navigator_beside_the_model_records_no_rows() {
    let mut win = Window::over_fixture();
    assert!(!win.app.spine_rows().is_empty());
    let toggle = win
        .app
        .rail_collapse_rect(arrangement::NAVIGATOR_RAIL)
        .expect("the rail drew a collapse control");
    win.click(toggle.center());
    assert!(
        win.app.spine_rows().is_empty(),
        "rows beside a collapsed rail"
    );
    let thin = win
        .app
        .region_rect(arrangement::NAVIGATOR_RAIL)
        .expect("the collapsed rail drew its thin column");
    assert!(
        !win.app.thin_marks().is_empty(),
        "the thin navigator beside the model drew no step marks"
    );
    for mark in win.app.thin_marks() {
        assert!(
            thin.contains(mark.rect.center()),
            "the thin mark for {} at {:?} is outside the thin rail {thin:?}",
            mark.step,
            mark.rect
        );
    }
    assert_eq!(
        win.app.rail_stub_label_rect(arrangement::NAVIGATOR_RAIL),
        None,
        "the thin navigator beside the model draws step marks, not a stub label"
    );
    assert_eq!(
        win.app.rail_stub_dot(arrangement::NAVIGATOR_RAIL),
        None,
        "the navigator stub marks no selection"
    );
    assert!(win.app.region_rect(arrangement::CANVAS).is_some());
    let toggle = win
        .app
        .rail_collapse_rect(arrangement::NAVIGATOR_RAIL)
        .expect("the stub drew its control");
    win.click(toggle.center());
    assert!(!win.app.spine_rows().is_empty(), "the rows did not return");
}

fn the_spine_rows_beside_the_model_are_named_controls(win: &Window) {
    for table in LISTED_TABLES {
        let row = win.drawn_row(table);
        assert!(
            win.app
                .named_controls()
                .iter()
                .any(|c| c.rect == row.rect && c.name == table),
            "{table} is not a named control"
        );
    }
}

/// Opens `customers`' grid and makes its dashboard dirty, with a condition its view holds and no
/// file does.
fn dirty_customers_grid() -> Window {
    let mut win = Window::over_fixture();
    let row = win.drawn_row("customers");
    win.click(row.rect.center());
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("1 = 1".to_string()),
            order: None,
        });
    win.frame(Vec::new());
    assert!(win.app.chart_doc().has_unsaved_work(), "the grid is clean");
    win
}

#[test]
fn unsaved_grid_edits_hold_a_click_on_another_tables_row() {
    let mut win = dirty_customers_grid();
    let other = win.drawn_row("loyalty_visits");
    // Without a Versions store, switching to another table refuses and keeps customers held.
    win.click(other.rect.center());
    assert!(win.app.is_model_behind_grid());
    assert_eq!(win.app.model_grid_table(), Some("customers"));
    assert!(
        win.app
            .notifications()
            .iter()
            .any(|n| n.title == "Could not keep unsaved edits in Versions"),
        "no notice of the Versions refusal"
    );

    // With a Versions store configured, clicking another table switches without blocking.
    let history_root = std::env::temp_dir().join(format!(
        "bf-spine-model-other-table-versions-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&history_root);
    win.app
        .set_history(Some(brightfield_protocol::HistoryStore::At(history_root)));
    let other = win.drawn_row("loyalty_visits");
    win.click(other.rect.center());
    assert!(win.app.is_model_behind_grid());
    assert_eq!(win.app.model_grid_table(), Some("loyalty_visits"));
}

#[test]
fn a_click_on_the_row_of_the_table_in_the_grid_does_nothing() {
    // With a dirty dashboard and no Versions store: a reopen would raise the
    // Versions refusal notice and let go of the edits, and neither happens.
    let mut win = dirty_customers_grid();
    let own = win.drawn_row("customers");
    assert!(!own.control, "the grid's own table is drawn as a control");
    win.click(own.rect.center());
    assert!(win.app.is_model_behind_grid());
    assert_eq!(win.app.model_grid_table(), Some("customers"));
    assert!(
        win.app.chart_doc().has_unsaved_work(),
        "the grid was reopened"
    );
    assert!(
        !win.app
            .notifications()
            .iter()
            .any(|n| n.title == "Could not keep unsaved edits in Versions"),
        "the click tried to go back"
    );
}

/// The model's tables that have rows of their own for the grid to open, by name, in name order.
fn model_tables(win: &Window) -> Vec<String> {
    let model = &win.pane().model;
    let mut tables: Vec<String> = model
        .datasets
        .iter()
        .map(|d| d.name.clone())
        .filter(|name| brightfield_shell::model_inspector::materialised(model, name))
        .collect();
    tables.sort();
    tables
}

/// Each table of the model that has rows of its own has one row beside the model pane that
/// opens them, and the click opens that table's rows in the grid with its row selected on
/// the rail. The rows are clicked in turn, with the model's row taken back to the model between
/// them.
fn every_table_opens_from_one_row(mut win: Window) {
    let tables = model_tables(&win);
    assert!(!tables.is_empty());
    let drawn: Vec<(String, String, bool)> = win
        .app
        .spine_rows()
        .iter()
        .map(|r| (r.label.clone(), r.kind.clone(), r.control))
        .collect();
    let controls: Vec<String> = win
        .app
        .spine_rows()
        .iter()
        .filter(|r| r.control && r.role == brightfield_shell::protocol::SpineRole::Asset)
        .map(|r| r.label.clone())
        .collect();
    // A table outside the model has no rows to open, so its row answers with the step that makes
    // it, which it shares the row with.
    let (controls, steps): (Vec<String>, Vec<String>) = controls
        .into_iter()
        .partition(|label| tables.contains(label));
    for label in steps {
        let row = win.drawn_row(&label);
        win.click(row.rect.center());
        assert!(
            row.step.is_some() && win.app.step_pane_snapshot().step == row.step,
            "a click on {label} opened neither its rows nor its step"
        );
        let model = win.drawn_row(MODEL_STEP);
        win.click(model.rect.center());
    }
    assert_eq!(
        controls.len(),
        tables.len(),
        "control rows {controls:?} for tables {tables:?}; drawn {drawn:?}"
    );
    let mut opened = Vec::new();
    for label in controls {
        let row = win.drawn_row(&label);
        win.click(row.rect.center());
        let table = win
            .app
            .model_grid_table()
            .map(str::to_string)
            .unwrap_or_else(|| {
                panic!("a click on {label} opened no table: {:?}", said(&win));
            });
        assert!(
            win.drawn_row(&label).washed,
            "{label} is not selected while {table} is in the grid"
        );
        opened.push(table);
        let model = win.drawn_row(MODEL_STEP);
        win.click(model.rect.center());
        assert!(!win.app.is_model_behind_grid(), "{label}'s grid held");
    }
    opened.sort();
    assert_eq!(opened, tables, "the rows opened these tables");
}

#[test]
fn every_table_of_the_retail_model_opens_from_its_row() {
    every_table_opens_from_one_row(Window::over_fixture());
}

#[test]
fn every_table_of_a_protocol_with_no_saved_model_opens_from_its_row() {
    every_table_opens_from_one_row(Window::over_own_files());
}

// ---- the spine picks a table for an operation, among the model's tables ----

mod pick {
    use std::cell::RefCell;

    use brightfield_shell::operation_ui::{
        Begin, By, Draft, Keeps, NameRule, OperationUi, Stage, Start,
    };

    thread_local! {
        /// The tables the last `begin` on this thread was handed, each with its columns.
        pub static TAKEN: RefCell<Vec<(String, Vec<String>)>> = const { RefCell::new(Vec::new()) };
    }

    fn begin_join(b: &Begin<'_>) -> Result<Draft, String> {
        TAKEN.with(|taken| *taken.borrow_mut() = b.taken.to_vec());
        let mut draft = Draft::empty("join-tables");
        draft.on = b.table.map(str::to_string);
        draft.reads = b
            .taken
            .iter()
            .map(|(table, _)| ("other".to_string(), table.clone()))
            .collect();
        draft.set("using", b.column.unwrap_or_default().to_string());
        Ok(draft)
    }

    fn begin_append(b: &Begin<'_>) -> Result<Draft, String> {
        let mut draft = Draft::empty("append-rows");
        draft.on = b.table.map(str::to_string);
        Ok(draft)
    }

    /// An operation that reads a list of other tables, as appending rows does.
    pub static APPEND_LIKE: OperationUi = OperationUi {
        long_name: "append-rows",
        verb: "append-rows",
        stage: Stage::Model,
        icon: "row-insert-bottom",
        starts: &[Start::Spine { role: "other" }],
        begin: begin_append,
        keeps: Keeps::OnEnter,
        field: None,
        form: None,
        name: NameRule {
            word: "appended",
            from: By::Nothing,
            with_by: false,
        },
    };

    /// An operation that reads one other table, as joining two tables does.
    pub static JOIN_LIKE: OperationUi = OperationUi {
        long_name: "join-tables",
        verb: "join-tables",
        stage: Stage::Model,
        icon: "arrows-join",
        starts: &[Start::Spine { role: "other" }],
        begin: begin_join,
        keeps: Keeps::OnEnter,
        field: None,
        form: None,
        name: NameRule {
            word: "joined",
            from: By::Nothing,
            with_by: false,
        },
    };
}

/// While the grid holds one of a model's tables, an operation that reads a second table picks it
/// among the model's other tables: each the model joins to the one in front says `related`, the
/// cursor starts on the first of them, and the table taken is handed over with the columns of its
/// grid copy, which the operation's preview reads.
#[test]
fn the_spine_picks_among_the_models_tables_while_one_is_in_the_grid() {
    use brightfield_shell::protocol::IN_FRONT;
    use brightfield_workbench::PaneKey;

    let mut win = Window::over_fixture();
    let row = win.drawn_row("customers");
    win.click(row.rect.center());
    assert_eq!(win.app.model_grid_table(), Some("customers"));
    assert!(win
        .app
        .focus_pane(PaneKey::new(brightfield_shell::data_grid::DATA)));
    win.frame(Vec::new());

    // Start from the spine on `customer_id`, once arc's description has come.
    let ctx = win.ctx.clone();
    let from = brightfield_shell::operation_ui::Start::Spine { role: "other" };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !win
        .app
        .start_operation_spec(&ctx, &pick::JOIN_LIKE, from, Some("customer_id"))
    {
        let said = win.app.operation_said().unwrap_or_default().to_string();
        assert!(said.starts_with("Reading arc's description"), "{said}");
        assert!(
            std::time::Instant::now() < deadline,
            "arc never described the join"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.frame(Vec::new());
    }
    // The columns of each table's grid copy are read on a worker.
    while win
        .app
        .spine_pick()
        .is_some_and(|p| p.candidates().iter().any(|c| c.columns.is_none()))
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the columns never arrived"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        win.frame(Vec::new());
    }
    win.frame(Vec::new());

    // The candidates are the model's other tables that have rows to read.
    let model = win.pane().model.clone();
    let pick = win.app.spine_pick().expect("the pick is open").clone();
    assert_eq!(pick.in_front(), "customers");
    let candidates: Vec<&str> = pick.candidates().iter().map(|c| c.table.as_str()).collect();
    assert!(!candidates.contains(&"customers"), "{candidates:?}");
    assert!(candidates.contains(&"loyalty_visits"), "{candidates:?}");
    // Each the model joins to `customers` says so, and no other does.
    let joined = |table: &str| {
        model.relationships.iter().any(|r| {
            (r.from == table && r.to == "customers") || (r.from == "customers" && r.to == table)
        })
    };
    for candidate in pick.candidates() {
        assert_eq!(
            candidate.related,
            joined(&candidate.table),
            "{}",
            candidate.table
        );
        assert!(
            candidate.columns.as_ref().is_some_and(|c| !c.is_empty()),
            "{} has no columns",
            candidate.table
        );
    }
    let under = pick.under_cursor().expect("a candidate").clone();
    assert!(under.related, "the cursor starts on {}", under.table);
    // The rail says the same: the table in front, and `related` on the cursor's row.
    assert_eq!(win.drawn_row("customers").kind, IN_FRONT);
    let drawn = win.drawn_row(&under.table);
    assert_eq!(drawn.kind, "related");
    assert!(drawn.washed);

    // Enter hands the table over with its columns, and the draft's preview reads it.
    win.frame(vec![egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    win.frame(Vec::new());
    assert!(win.app.spine_pick().is_none());
    let taken = pick::TAKEN.with(|taken| taken.borrow().clone());
    assert_eq!(taken.len(), 1);
    assert_eq!(taken[0].0, under.table);
    assert_eq!(Some(&taken[0].1), under.columns.as_ref());
    assert!(taken[0].1.contains(&"customer_id".to_string()), "{taken:?}");
    let making = win
        .app
        .making()
        .unwrap_or_else(|| panic!("no draft: {:?}", win.app.operation_said()));
    assert_eq!(
        making.draft.reads,
        [("other".to_string(), under.table.clone())]
    );
    assert!(win
        .app
        .finish_operation_reads(std::time::Duration::from_secs(60)));
    let reads = win.app.draft_reads().expect("the draft is read");
    assert_eq!(reads.refusal(), None);
    let answer = reads.current().expect("the draft is answered");
    assert_eq!(answer.unread, None);
    let joined_rows = answer.rows;
    assert!(joined_rows > 0, "the join of the two tables has rows");
    // The copy of the table taken was written at the take, and of no other candidate.
    let grid = win.pane().protocol.dir.join(".grid");
    for candidate in pick.candidates() {
        let copied = grid.join(format!("{}.parquet", candidate.table)).is_file();
        assert_eq!(
            copied,
            candidate.table == under.table,
            "{}",
            candidate.table
        );
    }

    // Enter keeps the draft, and the kept step reads the table taken too: its grid
    // previews, and its rows are counted.
    let enter = || egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    win.frame(vec![enter()]);
    win.frame(Vec::new());
    let kept = win.app.chart_doc().typed_steps().to_vec();
    assert_eq!(kept.len(), 1, "{:?}", win.app.operation_said());
    let name = kept[0].name.clone();
    let counted = |win: &Window| win.app.chart_doc().typed_steps()[0].rows;
    let previewing = |win: &Window| {
        win.app
            .chart_doc()
            .grid_preview()
            .is_none_or(|p| p.is_reading())
    };
    while counted(&win).is_none() || previewing(&win) {
        assert!(
            std::time::Instant::now() < deadline,
            "{name} was never read"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        win.frame(Vec::new());
    }
    assert_eq!(counted(&win), Some(joined_rows));
    let page = win
        .app
        .chart_doc()
        .grid_preview()
        .and_then(|p| p.page())
        .unwrap_or_else(|| panic!("the kept step's grid shows no page"));
    assert!(!page.rows.is_empty(), "the kept step's grid shows no rows");

    // Another operation started over the kept step's grid: the pick offers the tables the rail lists there,
    // the model's, and no other: each candidate has a row of its own, named in the primary ink,
    // and the cursor's is the one drawn selected. The kept step has no row on that rail and is
    // no candidate.
    assert!(win
        .app
        .focus_pane(PaneKey::new(brightfield_shell::data_grid::DATA)));
    win.frame(Vec::new());
    while !win
        .app
        .start_operation_spec(&ctx, &pick::APPEND_LIKE, from, None)
    {
        let said = win.app.operation_said().unwrap_or_default().to_string();
        assert!(said.starts_with("Reading arc's description"), "{said}");
        assert!(
            std::time::Instant::now() < deadline,
            "arc never described the append"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.frame(Vec::new());
    }
    while win
        .app
        .spine_pick()
        .is_some_and(|p| p.candidates().iter().any(|c| c.columns.is_none()))
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the append pick columns never arrived"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        win.frame(Vec::new());
    }
    win.frame(Vec::new());
    win.frame(Vec::new());
    let again = win.app.spine_pick().expect("the pick opened again").clone();
    let offered: Vec<&str> = again
        .candidates()
        .iter()
        .map(|c| c.table.as_str())
        .collect();
    assert!(!offered.contains(&name.as_str()), "{offered:?}");
    // The grid's own table is one of them now that a step of it is in front, and it is read
    // as the loaded table is, with no copy to write.
    let own = again.candidate("customers").expect("customers is offered");
    assert_eq!(
        own.source,
        brightfield_shell::spine_pick::CandidateSource::Step
    );
    let selected = again.under_cursor().expect("a candidate").table.clone();
    for candidate in again.candidates() {
        let row = win.drawn_row(&candidate.table);
        assert_eq!(
            row.muted, candidate.disjoint,
            "{} muted state did not match disjointness",
            candidate.table
        );
        assert!(row.control, "{} has no row to pick", candidate.table);
        assert_eq!(
            row.washed,
            candidate.table == selected,
            "{}",
            candidate.table
        );
    }
    win.frame(vec![egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    win.frame(Vec::new());
    assert!(win.app.spine_pick().is_none());
    assert_eq!(win.app.chart_doc().typed_steps().len(), 1);

    // Save records the step through arc. Which tables its preview loads is read from the
    // step, not from what this window picked: with the taken table's copy gone, as in a folder
    // another session left, the saved step's grid writes the copy again and shows the join's rows.
    let copy = grid.join(format!("{}.parquet", under.table));
    std::fs::remove_file(&copy).expect("the copy written at the take is there");
    win.app
        .save_protocol(&ctx)
        .expect("a Protocol to save")
        .unwrap_or_else(|e| panic!("the Save records {name}: {e}"));
    assert!(
        win.app.chart_doc().typed_steps().is_empty(),
        "{name} is recorded"
    );
    win.frame(Vec::new());
    while previewing(&win) {
        assert!(
            std::time::Instant::now() < deadline,
            "{name} was never read again"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        win.frame(Vec::new());
    }
    assert!(copy.is_file(), "the copy was not written again");
    // A copy from before the Protocol's database last changed is not current either. The next
    // frame writes it again, and the grid reads the step again from the new copy.
    let protocol = win.pane().protocol.clone();
    let current = |table: &str| {
        brightfield_shell::own_files::grid_copy_is_current(
            &protocol,
            table,
            brightfield_shell::own_files::database_changed(&protocol),
        )
    };
    assert!(current(&under.table));
    assert!(!current("no_such_table"));
    // The copy was written within the last two seconds, so the next write of it waits them out.
    std::thread::sleep(std::time::Duration::from_millis(2100));
    std::fs::File::options()
        .write(true)
        .open(&copy)
        .and_then(|file| file.set_modified(std::time::SystemTime::UNIX_EPOCH))
        .expect("the copy's time is set back");
    assert!(!current(&under.table));
    let reads_before = win.app.chart_doc().preview_reads_started();
    win.frame(Vec::new());
    assert!(
        current(&under.table),
        "the frame did not write the copy again"
    );
    win.frame(Vec::new());
    while previewing(&win) {
        assert!(
            std::time::Instant::now() < deadline,
            "{name} was never read from the new copy"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        win.frame(Vec::new());
    }
    assert!(
        win.app.chart_doc().preview_reads_started() > reads_before,
        "the grid did not read the step again"
    );
    let page = win
        .app
        .chart_doc()
        .grid_preview()
        .and_then(|p| p.page())
        .unwrap_or_else(|| panic!("the saved step's grid shows no page"));
    assert!(!page.rows.is_empty(), "the saved step's grid shows no rows");
}

/// Opening a Model join materialises it as a first-class Protocol step on the model's spine,
/// so an operation that reads a second table can pick another model table from the spine.
#[test]
fn over_a_joins_rows_the_spine_offers_other_model_tables() {
    let mut win = Window::over_fixture();
    let join = win
        .pane()
        .model
        .relationships
        .iter()
        .find(|r| !brightfield_ossie::is_proposal(r))
        .map(|r| r.name.clone())
        .expect("the written model makes a join");
    win.app.perform_model_action(
        &win.ctx.clone(),
        ModelAction::OpenInGrid(brightfield_render::model_scene::Selection::Relationship(
            join.clone(),
        )),
    );
    win.frame(Vec::new());
    win.frame(Vec::new());
    assert!(
        win.app.is_model_behind_grid(),
        "the join's rows did not open"
    );
    let step_name = win
        .pane()
        .model
        .relationships
        .iter()
        .find(|r| r.name == join)
        .and_then(|r| r.meta.materialised_step.clone())
        .expect("opening a model join materialises a Protocol step");
    assert_eq!(win.app.model_grid_table(), Some(step_name.as_str()));
    let ctx = win.ctx.clone();
    let from = brightfield_shell::operation_ui::Start::Spine { role: "other" };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        if win
            .app
            .start_operation_spec(&ctx, &pick::JOIN_LIKE, from, None)
        {
            assert!(
                win.app.spine_pick().is_some(),
                "joining over a materialised join step opens the spine pick over model tables"
            );
            break;
        }
        let said = win.app.operation_said().unwrap_or_default().to_string();
        assert!(
            said.starts_with("Reading arc's description"),
            "unexpected refusal starting join over materialised join step: {said}"
        );
        assert!(
            std::time::Instant::now() < deadline,
            "arc never described the join"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.frame(Vec::new());
    }
}

/// While a run this window started is writing the model's database, the spine opens no pick over
/// the model's tables, whose columns are read from that database, and says why. Once the run has
/// landed the same start opens it.
#[test]
fn a_pick_over_a_models_tables_waits_for_the_run_to_end() {
    use brightfield_shell::window::PICK_AFTER_THE_RUN;
    use brightfield_workbench::PaneKey;

    let mut win = Window::over_fixture();
    let row = win.drawn_row("customers");
    win.click(row.rect.center());
    assert!(win
        .app
        .focus_pane(PaneKey::new(brightfield_shell::data_grid::DATA)));
    win.frame(Vec::new());
    let ctx = win.ctx.clone();
    let from = brightfield_shell::operation_ui::Start::Spine { role: "other" };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    // The pick opens once arc's description has come, and Esc closes it again.
    while !win
        .app
        .start_operation_spec(&ctx, &pick::JOIN_LIKE, from, Some("customer_id"))
    {
        let said = win.app.operation_said().unwrap_or_default().to_string();
        assert!(said.starts_with("Reading arc's description"), "{said}");
        assert!(
            std::time::Instant::now() < deadline,
            "arc never described the join"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.frame(Vec::new());
    }
    assert!(win.app.spine_pick().is_some());
    win.frame(vec![egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    win.frame(Vec::new());
    assert!(win.app.spine_pick().is_none());

    // A run is under way from the moment it starts until a frame takes its landing.
    assert!(win.app.run_protocol(&ctx), "the run started");
    assert!(win.app.run_outstanding());
    assert!(!win
        .app
        .start_operation_spec(&ctx, &pick::JOIN_LIKE, from, Some("customer_id")));
    assert_eq!(win.app.operation_said(), Some(PICK_AFTER_THE_RUN));
    assert!(win.app.spine_pick().is_none());

    while win.app.run_outstanding() {
        assert!(std::time::Instant::now() < deadline, "the run never landed");
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.frame(Vec::new());
    }
    // The grid is the table's again after the run, and the same start opens the pick.
    win.frame(Vec::new());
    assert!(win
        .app
        .focus_pane(PaneKey::new(brightfield_shell::data_grid::DATA)));
    win.frame(Vec::new());
    assert!(
        win.app
            .start_operation_spec(&ctx, &pick::JOIN_LIKE, from, Some("customer_id")),
        "{:?}",
        win.app.operation_said()
    );
    assert!(win.app.spine_pick().is_some());
}

/// The model's open places as their tabs read, top to bottom.
fn place_labels(win: &Window) -> Vec<String> {
    win.app
        .places_drawn()
        .iter()
        .map(|p| p.label.clone())
        .collect()
}

/// Click the open place at `index`, on its label rather than its close control.
fn click_place(win: &mut Window, index: usize) {
    let at = win.app.places_drawn()[index].rect.left_center() + egui::vec2(24.0, 0.0);
    win.click(at);
}

/// Press ⌘W, the close-place key.
fn close_key(win: &mut Window) {
    win.frame(vec![egui::Event::Key {
        key: egui::Key::W,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    }]);
    win.frame(Vec::new());
}

fn the_model_pane_is_an_open_place_above_its_spine(win: &Window) {
    assert!(
        place_labels(win).is_empty(),
        "a lone open place stays hidden until a second place opens: {:?}",
        place_labels(win)
    );
    assert_eq!(
        win.app.open_model_places().map(|p| p.places().to_vec()),
        Some(vec![brightfield_shell::spine::ModelPlace::Model])
    );
}

#[test]
fn a_tables_rows_opened_from_the_model_are_a_place_and_its_tab_goes_back() {
    let mut win = Window::over_fixture();
    let row = win.drawn_row("customers");
    win.click(row.rect.center());
    assert!(win.app.is_model_behind_grid());
    assert_eq!(
        place_labels(&win),
        ["Protocol \u{b7} Model", "customers \u{b7} Grid"]
    );
    // With two places open, the places strip stands above the spine.
    let tab = win.app.places_drawn()[0].rect;
    let model = win.drawn_row(MODEL_STEP);
    assert!(tab.bottom() <= model.rect.top(), "{tab:?} over {model:?}");
    assert!(win.app.places_drawn()[1].current);
    click_place(&mut win, 0);
    assert!(
        !win.app.is_model_behind_grid(),
        "the model's tab left the grid"
    );
    assert!(win.app.places_drawn()[0].current);
    click_place(&mut win, 1);
    assert!(
        win.app.is_model_behind_grid(),
        "the rows' tab opened no grid"
    );
    assert_eq!(win.app.model_grid_table(), Some("customers"));
    // Another table's rows add a place of their own; going back to the first takes its tab.
    let other = win.drawn_row("loyalty_visits");
    win.click(other.rect.center());
    assert_eq!(place_labels(&win).len(), 3);
    click_place(&mut win, 1);
    assert_eq!(win.app.model_grid_table(), Some("customers"));
    assert_eq!(place_labels(&win).len(), 3, "a place was added twice");
}

#[test]
fn closing_the_rows_place_goes_back_to_the_model_and_the_model_stays() {
    let mut win = Window::over_fixture();
    let row = win.drawn_row("customers");
    win.click(row.rect.center());
    close_key(&mut win);
    assert!(
        !win.app.is_model_behind_grid(),
        "⌘W left the rows on the canvas"
    );
    assert!(
        place_labels(&win).is_empty(),
        "closing down to one place hides the places strip: {:?}",
        place_labels(&win)
    );
    assert_eq!(
        win.app.open_model_places().map(|p| p.places().to_vec()),
        Some(vec![brightfield_shell::spine::ModelPlace::Model])
    );
    // The last place is never closed: the model stays on the canvas.
    close_key(&mut win);
    assert!(win.app.model_pane().is_some() && !win.app.is_model_behind_grid());
    assert!(place_labels(&win).is_empty());
    assert_eq!(
        win.app.open_model_places().map(|p| p.places().to_vec()),
        Some(vec![brightfield_shell::spine::ModelPlace::Model])
    );
}

#[test]
fn unsaved_grid_edits_hold_a_place_and_its_close() {
    let mut win = dirty_customers_grid();
    let before = place_labels(&win);
    assert_eq!(before.len(), 2);
    assert!(
        win.app.open_model_places().is_some(),
        "the model holds no places"
    );
    // Without a Versions store, clicking the model place or closing via ⌘W refuses cleanly.
    click_place(&mut win, 0);
    assert!(win.app.is_model_behind_grid(), "the grid let go");
    close_key(&mut win);
    assert!(win.app.is_model_behind_grid(), "⌘W let the grid go");
    assert_eq!(place_labels(&win), before, "the list moved");
    assert!(
        win.app
            .notifications()
            .iter()
            .any(|n| n.title == "Could not keep unsaved edits in Versions"),
        "no notice of the Versions refusal"
    );

    // With a Versions store configured, ⌘W closes the place back to the model without blocking.
    let history_root = std::env::temp_dir().join(format!(
        "bf-spine-model-place-versions-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&history_root);
    win.app
        .set_history(Some(brightfield_protocol::HistoryStore::At(history_root)));
    close_key(&mut win);
    assert!(
        !win.app.is_model_behind_grid(),
        "⌘W with a Versions store must close back to the model"
    );
}

/// **A materialised join's rows are a first-class table place**, drawn above the model's spine:
/// its tab goes back to the model, and the join step's tab opens the same rows again without
/// adding a second place.
#[test]
fn a_joins_rows_opened_from_the_model_are_a_place_and_its_tab_reopens_them() {
    use brightfield_shell::spine::ModelPlace;
    let mut win = Window::over_fixture();
    let join = win
        .pane()
        .model
        .relationships
        .iter()
        .find(|r| !brightfield_ossie::is_proposal(r))
        .map(|r| r.name.clone())
        .expect("the written model makes a join");
    win.app.perform_model_action(
        &win.ctx.clone(),
        ModelAction::OpenInGrid(brightfield_render::model_scene::Selection::Relationship(
            join.clone(),
        )),
    );
    win.frame(Vec::new());
    win.frame(Vec::new());
    assert!(
        win.app.is_model_behind_grid(),
        "the join's rows did not open"
    );
    let step_name = win
        .pane()
        .model
        .relationships
        .iter()
        .find(|r| r.name == join)
        .and_then(|r| r.meta.materialised_step.clone())
        .expect("opening a model join materialises a Protocol step");
    let listed = vec![ModelPlace::Model, ModelPlace::Table(step_name.clone())];
    let places = |win: &Window| win.app.open_model_places().map(|p| p.places().to_vec());
    assert_eq!(places(&win), Some(listed.clone()));
    assert_eq!(
        place_labels(&win),
        [
            "Protocol \u{b7} Model".to_string(),
            format!("{step_name} \u{b7} Grid")
        ]
    );
    click_place(&mut win, 0);
    assert!(
        !win.app.is_model_behind_grid(),
        "the model's tab left the grid"
    );
    click_place(&mut win, 1);
    assert!(
        win.app.is_model_behind_grid(),
        "the join step's tab opened no rows"
    );
    assert_eq!(
        win.app.model_grid_table(),
        Some(step_name.as_str()),
        "the materialised join step's rows opened"
    );
    assert_eq!(places(&win), Some(listed), "a place was added twice");
}

#[test]
fn multi_table_csv_drop_stays_folded_in_model_view() {
    let dir = scratch().join("two-csv-folded-model");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch two-csv dir");
    let mut orders = String::from("order_id,customer_id,amount\n");
    for i in 1..=20 {
        orders.push_str(&format!("{i},{},{}\n", (i % 4) + 1, i * 10));
    }
    std::fs::write(dir.join("orders.csv"), orders).expect("write orders.csv");
    std::fs::write(
        dir.join("customers.csv"),
        "customer_id,name\n1,Alice\n2,Bob\n3,Carol\n4,Dan\n",
    )
    .expect("write customers.csv");

    let mut win = Window::open(&dir, false);
    assert!(win.app.model_pane().is_some(), "Model view is active");

    // Populate `orders__failed` with 12 quarantined rows and run the Protocol so
    // the collapsed ingest drawer reflects a real 12-row quarantine run.
    let proto_dir = win.pane().protocol.dir.clone();
    let failed_sql = std::fs::read_dir(proto_dir.join("models"))
        .expect("models dir")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.contains("failed_orders"))
        })
        .expect("failed_orders sql file");
    std::fs::write(
        &failed_sql,
        "CREATE OR REPLACE TABLE \"orders__failed\" AS \
         SELECT 'orders.csv' AS \"__source_file\", NULL::VARCHAR AS \"__source_part\", \
         (i + 1)::BIGINT AS \"__source_row\", 'amount' AS \"column\", 'bad_num' AS \"value\" \
         FROM range(12) t(i);\n",
    )
    .expect("write 12 failed rows sql");
    let run_out = brightfield_shell::run::arc_with_args(&runner(), &proto_dir, &["run"]);
    assert!(
        run_out.succeeded,
        "arc run with 12 failed rows failed:\n{}\n{}",
        run_out.stdout, run_out.stderr
    );
    let manifest = proto_dir.join("arcform.yaml");
    if let Ok(file) = std::fs::File::options().write(true).open(&manifest) {
        let _ =
            file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(10));
    }
    win.frame(Vec::new());
    win.frame(Vec::new());

    let rows = win.rows();
    // A short Protocol's list has no stage headings.
    assert!(
        rows.iter().all(|r| r.role != SpineRole::StageHeader),
        "expected no stage headings in {rows:?}"
    );
    assert!(
        rows.iter()
            .any(|r| r.role == SpineRole::Model && r.label == MODEL_STEP),
        "expected the model row in {rows:?}"
    );

    // Plumbing steps/nodes (`load_*`, `raw_*`, `silver_*`, `failed_*`) stay hidden
    // inside collapsed PlumbingDrawers at rest.
    for hidden in [
        "load_orders",
        "raw_orders",
        "silver_orders",
        "failed_orders",
        "load_customers",
        "raw_customers",
        "silver_customers",
        "failed_customers",
    ] {
        assert!(
            !rows.iter().any(|r| r.label == hidden),
            "{hidden} leaked out of its collapsed plumbing drawer: {rows:?}"
        );
    }

    // Both silver tables are visible outcomes with collapsed plumbing drawers beneath them.
    assert!(rows
        .iter()
        .any(|r| r.role == SpineRole::Asset && r.label == "orders"));
    assert!(rows
        .iter()
        .any(|r| r.role == SpineRole::Asset && r.label == "customers"));

    let orders_idx = rows
        .iter()
        .position(|r| r.role == SpineRole::Asset && r.label == "orders")
        .expect("orders row");
    let orders_drawer = rows
        .get(orders_idx + 1)
        .filter(|r| r.role == SpineRole::PlumbingDrawer)
        .expect("collapsed plumbing drawer directly beneath orders");
    assert_eq!(
        orders_drawer.badge_text.as_deref(),
        Some("12 values not converted"),
        "collapsed ingest drawer must surface the 12-value quarantine badge: {orders_drawer:?}"
    );

    // Shared FoldState: clicking the drawer in Spine expands it in both Spine and Graph.
    let drawn_drawer = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::PlumbingDrawer && r.kind == "12 values not converted")
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "orders plumbing drawer with 12 values badge not drawn in {:?}",
                win.app.spine_rows()
            )
        });
    let click_at = drawn_drawer.fold_rect.unwrap_or(drawn_drawer.rect).center();
    win.click(click_at);

    let after = win.rows();
    assert!(
        after
            .iter()
            .any(|r| r.role == SpineRole::DrawerStep && r.label == "load_orders"),
        "clicking orders drawer must reveal load_orders in Spine: {after:?}"
    );
    assert!(
        !win.app.protocol_model().fold_state.open_drawers.is_empty(),
        "clicking drawer in Model view must mutate shared ProtocolDoc FoldState"
    );

    // Switch navigator to Graph width and verify the expanded drawer's nodes are visible there too.
    win.frame(vec![egui::Event::Key {
        key: egui::Key::B,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers {
            command: true,
            shift: true,
            ..Default::default()
        },
    }]);
    win.frame(Vec::new());
    win.frame(Vec::new());
    let graph_labels: Vec<String> = win
        .app
        .rail_graph_nodes()
        .iter()
        .map(|n| n.label.clone())
        .collect();
    assert!(
        graph_labels.iter().any(|l| l == "raw_orders"),
        "expanded drawer must stay synced into Graph width: {graph_labels:?}"
    );
}

/// Helper: two-CSV Protocol (`orders` with 12 quarantined rows, `customers`
/// with 0 failed rows) opened in Model view with `arc run` completed.
fn open_two_csv_with_failed_orders(tag: &str) -> Window {
    let dir = scratch().join(tag);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch two-csv dir");
    let mut orders = String::from("order_id,customer_id,amount\n");
    for i in 1..=20 {
        orders.push_str(&format!("{i},{},{}\n", (i % 4) + 1, i * 10));
    }
    std::fs::write(dir.join("orders.csv"), orders).expect("write orders.csv");
    std::fs::write(
        dir.join("customers.csv"),
        "customer_id,name\n1,Alice\n2,Bob\n3,Carol\n4,Dan\n",
    )
    .expect("write customers.csv");

    let mut win = Window::open(&dir, false);
    assert!(win.app.model_pane().is_some(), "Model view is active");

    let proto_dir = win.pane().protocol.dir.clone();
    let failed_sql = std::fs::read_dir(proto_dir.join("models"))
        .expect("models dir")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.contains("failed_orders"))
        })
        .expect("failed_orders sql file");
    std::fs::write(
        &failed_sql,
        "CREATE OR REPLACE TABLE \"orders__failed\" AS \
         SELECT 'orders.csv' AS \"__source_file\", NULL::VARCHAR AS \"__source_part\", \
         (i + 1)::BIGINT AS \"__source_row\", 'amount' AS \"column\", 'bad_num' AS \"value\" \
         FROM range(12) t(i);\n",
    )
    .expect("write 12 failed rows sql");
    let run_out = brightfield_shell::run::arc_with_args(&runner(), &proto_dir, &["run"]);
    assert!(
        run_out.succeeded,
        "arc run with 12 failed rows failed:\n{}\n{}",
        run_out.stdout, run_out.stderr
    );
    let manifest = proto_dir.join("arcform.yaml");
    if let Ok(file) = std::fs::File::options().write(true).open(&manifest) {
        let _ =
            file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(10));
    }
    win.frame(Vec::new());
    win.frame(Vec::new());
    win
}

fn cycle_spine_width(win: &mut Window) {
    win.frame(vec![egui::Event::Key {
        key: egui::Key::B,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers {
            command: true,
            shift: true,
            ..Default::default()
        },
    }]);
    win.frame(Vec::new());
    win.frame(Vec::new());
}

#[test]
fn thin_spine_quarantine_diamond_opens_orders_never_sibling_customers() {
    use brightfield_shell::protocol::ThinMarkKind;
    use brightfield_shell::spine::SpineWidth;

    let mut win = open_two_csv_with_failed_orders("two-csv-thin-quarantine");
    while win.app.spine_width() != SpineWidth::Thin {
        cycle_spine_width(&mut win);
    }

    // Thin width draws one mark per step without duplicating `silver_orders`
    // or `silver_customers` across both the anchor row and the expanded ingest
    // drawer.
    let mut seen_steps = std::collections::BTreeSet::new();
    for m in win.app.thin_marks() {
        assert!(
            seen_steps.insert(m.step.clone()),
            "Thin width duplicated step mark {:?}: {:?}",
            m.step,
            win.app.thin_marks()
        );
    }

    let q_mark = win
        .app
        .thin_marks()
        .iter()
        .find(|m| m.kind == ThinMarkKind::Quarantine)
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "expected Quarantine diamond in Thin width, got {:?}",
                win.app.thin_marks()
            )
        });
    assert!(
        q_mark.shown.contains("orders__failed"),
        "quarantine diamond must belong to orders__failed, got {q_mark:?}"
    );

    win.click(q_mark.rect.center());
    let opened = win
        .app
        .model_grid_table()
        .expect("clicking Thin quarantine diamond must open a table grid")
        .to_string();
    assert!(
        opened.eq_ignore_ascii_case("orders") || opened.eq_ignore_ascii_case("orders__failed"),
        "Thin quarantine click must open orders (or orders__failed), never sibling customers: got {opened:?}"
    );
    assert!(
        !opened.eq_ignore_ascii_case("customers"),
        "Thin quarantine click fell through to unrelated sibling table customers"
    );

    // The Model/Grid SpineOverride must carry the rolled-up `"12 values not converted"`
    // quarantine badge and row count for the `orders` anchor into Graph width.
    let spine_override = win
        .app
        .protocol_doc()
        .spine_override
        .as_ref()
        .expect("Grid opened from Model view installs SpineOverride");
    let orders_node_id = spine_override
        .graph
        .nodes
        .iter()
        .find(|(_, n)| n.label == "orders")
        .map(|(id, _)| id.clone())
        .expect("orders node in override graph");
    assert_eq!(
        spine_override
            .warning_badges
            .get(&orders_node_id)
            .map(String::as_str),
        Some("12 values not converted"),
        "override Graph input must carry rolled-up '12 values not converted' quarantine badge on orders anchor: {:?}",
        spine_override.warning_badges
    );
    assert_eq!(
        spine_override.row_counts.get(&orders_node_id).copied(),
        Some(20),
        "override Graph input must carry measured row count on orders anchor: {:?}",
        spine_override.row_counts
    );
}

#[test]
fn thin_spine_keeps_quarantine_diamond_when_drawer_is_open() {
    use brightfield_shell::protocol::ThinMarkKind;
    use brightfield_shell::spine::SpineWidth;

    let mut win = open_two_csv_with_failed_orders("two-csv-open-drawer-thin");
    let drawn_drawer = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::PlumbingDrawer && r.kind == "12 values not converted")
        .cloned()
        .expect("orders plumbing drawer with 12 values badge drawn");
    win.click(drawn_drawer.fold_rect.unwrap_or(drawn_drawer.rect).center());
    assert!(
        win.rows()
            .iter()
            .any(|r| r.role == SpineRole::DrawerStep && r.label == "load_orders"),
        "orders drawer must be open in List width"
    );

    while win.app.spine_width() != SpineWidth::Thin {
        cycle_spine_width(&mut win);
    }

    let q_marks: Vec<_> = win
        .app
        .thin_marks()
        .iter()
        .filter(|m| m.kind == ThinMarkKind::Quarantine)
        .cloned()
        .collect();
    assert_eq!(
        q_marks.len(),
        1,
        "Thin width must still draw the quarantine diamond when its drawer is open: {:?}",
        win.app.thin_marks()
    );
    assert!(q_marks[0].clickable);
    assert!(q_marks[0].shown.contains("orders__failed"));
}

#[test]
fn spine_pick_over_model_grid_does_not_thrash_model_spine_cache() {
    use brightfield_shell::operation_ui::{
        Begin, By, Draft, Keeps, NameRule, OperationUi, Stage, Start,
    };

    fn begin_join(b: &Begin<'_>) -> Result<Draft, String> {
        let mut draft = Draft::empty("join-tables");
        draft.on = b.table.map(str::to_string);
        draft.reads = b
            .taken
            .iter()
            .map(|(table, _)| ("other".to_string(), table.clone()))
            .collect();
        Ok(draft)
    }

    static JOIN_FOR_CACHE_TEST: OperationUi = OperationUi {
        long_name: "join-tables",
        verb: "join-tables",
        stage: Stage::Model,
        icon: "arrows-join",
        starts: &[Start::Spine { role: "other" }],
        begin: begin_join,
        keeps: Keeps::OnEnter,
        field: None,
        form: None,
        name: NameRule {
            word: "joined",
            from: By::Nothing,
            with_by: false,
        },
    };

    let mut win = open_two_csv_with_failed_orders("two-csv-pick-cache");
    // Open `orders` in the grid behind the model so `model_behind_grid()` is active.
    let orders_row = win.drawn_row("orders");
    win.click(orders_row.rect.center());
    assert_eq!(win.app.model_grid_table(), Some("orders"));

    // Start a SpinePick over the model's tables (`sync_places` calls
    // `model.spine(fold, &[])` while `frame.rs` calls
    // `model.spine(fold, &reveal_tables)` on each frame).
    let ctx = win.ctx.clone();
    let started = (0..600).any(|_| {
        if win.app.start_operation_spec(
            &ctx,
            &JOIN_FOR_CACHE_TEST,
            Start::Spine { role: "other" },
            Some("customer_id"),
        ) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.frame(Vec::new());
        false
    });
    assert!(started, "SpinePick must start over model table grid");
    win.frame(Vec::new());
    win.frame(Vec::new());

    let loads_before = win.app.model_spine_load_count();
    assert!(loads_before >= 1, "initial model spine loaded");

    // Pump several frames while SpinePick is active: `sync_places` and
    // `frame.rs` alternate `reveal_tables = &[]` and `reveal_tables = &[...]`
    // across frames without reloading `agent_protocol_inputs`.
    for _ in 0..6 {
        win.frame(Vec::new());
    }
    assert_eq!(
        win.app.model_spine_load_count(),
        loads_before,
        "alternating resting and pick-revealed ModelDoc::spine calls must not thrash or reload from disk"
    );
}

#[test]
fn closing_stage_band_stays_closed_when_opening_model_for_same_dir() {
    use brightfield_shell::spine::SpineWidth;

    // 1. Open a single-file own-files Protocol (`self.model` is `None`,
    // `self.own_protocol()` holds the directory).
    let dir = scratch().join("close-stage-same-dir");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let orders_csv = dir.join("orders.csv");
    let customers_csv = dir.join("customers.csv");
    std::fs::write(
        &orders_csv,
        "order_id,customer_id,amount\n1,1,10\n2,2,20\n3,3,30\n",
    )
    .expect("write orders.csv");
    std::fs::write(
        &customers_csv,
        "customer_id,name\n1,Alice\n2,Bob\n3,Carol\n",
    )
    .expect("write customers.csv");

    let mut win = Window {
        app: MeridianApp::headless(Boot::empty(), Mode::Light).running_with(Some(runner())),
        ctx: egui::Context::default(),
        time: 0.0,
    };
    win.frame(Vec::new());
    win.app
        .open_path_knowing(&win.ctx, &orders_csv.to_string_lossy(), &[]);
    win.frame(Vec::new());
    assert!(
        win.app.model_pane().is_none(),
        "single-file drop opens in Protocol view without ModelDoc"
    );
    assert!(
        win.app.own_protocol().is_some(),
        "single-file drop created an own-files Protocol"
    );

    // 2. Widen Spine from Thin to List and manually close the resting-open
    // `Acquire` stage band.
    while win.app.spine_width() != SpineWidth::List {
        cycle_spine_width(&mut win);
    }
    let folds = &mut win.app.protocol_model_mut().fold_state;
    let acquire_band_id = folds
        .open_stages
        .iter()
        .find(|id| id.to_lowercase().contains("acquire"))
        .cloned()
        .expect("Acquire starts open at rest");
    folds.toggle_stage(&acquire_band_id);

    // 3. Drop the second CSV onto the open Protocol so `add_sources` calls
    // `open_model_pane_with` for the same directory while `self.model` was `None`.
    win.time += 1.0;
    let raw = egui::RawInput {
        time: Some(win.time),
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1440.0, 2000.0),
        )),
        dropped_files: vec![egui::DroppedFile {
            path: Some(customers_csv),
            ..Default::default()
        }],
        ..Default::default()
    };
    let _ = win.ctx.run_ui(raw, |ui| win.app.draw(ui));
    win.frame(Vec::new());
    if let Some(pane) = win.app.model_pane_mut() {
        pane.finish_discovery();
    }
    win.frame(Vec::new());
    if win.app.sources_browser().is_some() {
        win.frame(vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        win.frame(Vec::new());
    }
    assert!(
        win.app.model_pane().is_some(),
        "adding second source opened Model view"
    );

    assert!(
        !win.app
            .protocol_model()
            .fold_state
            .open_stages
            .contains(&acquire_band_id),
        "a stage folded in the Protocol view opened again with the Model view"
    );
}

#[test]
fn failed_ingest_step_run_from_model_pane_auto_expands_its_plumbing_drawer() {
    use brightfield_shell::spine::SpineWidth;

    let mut win = open_two_csv_with_failed_orders("model-pane-failed-run-auto-expand");
    while win.app.spine_width() != SpineWidth::List {
        cycle_spine_width(&mut win);
    }

    // At rest after a passing run, the ingest plumbing drawer anchored on
    // `orders` starts collapsed and `load_orders` is not drawn as a DrawerStep.
    let orders_drawer_anchor = win
        .rows()
        .into_iter()
        .find(|r| {
            r.role == SpineRole::PlumbingDrawer
                && r.badge_text.as_deref() == Some("12 values not converted")
        })
        .and_then(|r| r.id)
        .expect("orders ingest plumbing drawer row");
    assert!(
        !win.app
            .protocol_model()
            .fold_state
            .open_drawers
            .contains(&orders_drawer_anchor),
        "orders ingest drawer starts collapsed at rest"
    );
    assert!(
        !win.app
            .spine_rows()
            .iter()
            .any(|r| r.role == SpineRole::DrawerStep && r.label == "load_orders"),
        "load_orders must not draw while its ingest drawer is collapsed"
    );

    // Quiet resting drawer paints no step mark and reports `mark: None`.
    let quiet_drawer = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::PlumbingDrawer && r.kind == "12 values not converted")
        .cloned()
        .expect("quiet resting orders drawer drawn");
    assert_eq!(
        quiet_drawer.mark, None,
        "quiet Ok plumbing drawer must report mark: None matching what is painted"
    );

    // Break `load_orders`'s SQL and trigger a whole run from the Model pane.
    let proto_dir = win.pane().protocol.dir.clone();
    let load_sql = std::fs::read_dir(proto_dir.join("models"))
        .expect("models dir")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.contains("load_orders"))
        })
        .expect("load_orders sql file");
    std::fs::write(
        &load_sql,
        "CREATE OR REPLACE TABLE raw_orders AS SELECT * FROM nonexistent_broken_source_table;\n",
    )
    .expect("write failing load_orders sql");

    win.app.open_queue().ask_verb("run-protocol");
    win.frame(Vec::new());
    win.frame(Vec::new());

    assert!(
        win.app.model_pane_run().is_some(),
        "failed run started from Model pane recorded a RunView"
    );
    assert!(
        win.app
            .protocol_model()
            .fold_state
            .open_drawers
            .contains(&orders_drawer_anchor),
        "failed load_orders step must auto-expand the collapsed orders ingest drawer: {:?}",
        win.app.protocol_model().fold_state.open_drawers
    );
    assert!(
        win.app
            .spine_rows()
            .iter()
            .any(|r| r.role == SpineRole::DrawerStep && r.label == "load_orders"),
        "failing load_orders DrawerStep row must be drawn in SpineWidth::List: {:?}",
        win.app.spine_rows()
    );

    // Manually closing the drawer after the failed run must stay closed on
    // subsequent frames for the same run id (auto-expand fires once per run).
    let drawn_rows = win.app.spine_rows();
    let orders_idx = drawn_rows
        .iter()
        .position(|r| r.role == SpineRole::Asset && r.label == "orders")
        .expect("orders asset row drawn");
    let drawn_drawer = drawn_rows[orders_idx + 1..]
        .iter()
        .find(|r| r.role == SpineRole::PlumbingDrawer)
        .cloned()
        .expect("orders ingest drawer row drawn");
    win.click(drawn_drawer.fold_rect.unwrap_or(drawn_drawer.rect).center());
    win.frame(Vec::new());
    win.frame(Vec::new());
    assert!(
        !win.app
            .protocol_model()
            .fold_state
            .open_drawers
            .contains(&orders_drawer_anchor),
        "manually closing the drawer stays closed for the same failed run id"
    );

    // Folding a drawer back after a failed step paints and reports the rolled-up Failed mark.
    let folded_after_fail = win
        .app
        .spine_rows()
        .iter()
        .skip_while(|r| !(r.role == SpineRole::Asset && r.label == "orders"))
        .skip(1)
        .find(|r| r.role == SpineRole::PlumbingDrawer)
        .cloned()
        .expect("collapsed orders drawer drawn after failed run");
    assert_eq!(
        folded_after_fail.mark,
        Some(meridian_egui::StepMark::Failed),
        "collapsed plumbing drawer enclosing a failed step must paint and report Failed mark"
    );

    // Re-open the drawer and choose `Compact` in the list's menu: even
    // after a failed run, `Compact` must restore the resting compact fold
    // (closing the drawer) rather than keeping it open.
    win.click(
        folded_after_fail
            .fold_rect
            .unwrap_or(folded_after_fail.rect)
            .center(),
    );
    assert!(
        win.app
            .protocol_model()
            .fold_state
            .open_drawers
            .contains(&orders_drawer_anchor),
        "drawer reopened before clicking Compact"
    );
    let menu = win.app.list_menu().expect("a short list has a menu");
    win.click(menu.center());
    win.frame(Vec::new());
    win.click_text("Compact");
    win.frame(Vec::new());
    assert!(
        !win.app
            .protocol_model()
            .fold_state
            .open_drawers
            .contains(&orders_drawer_anchor),
        "Compact in Model Spine must close the ingest drawer even when the newest run failed"
    );
}

#[test]
fn folding_stage_in_model_spine_keeps_derived_table_open_place() {
    use brightfield_shell::spine::SpineWidth;

    let mut win = open_two_csv_with_failed_orders("model-fold-keeps-derived-place");
    while win.app.spine_width() != SpineWidth::List {
        cycle_spine_width(&mut win);
    }

    // Record a derived SQL step in `stage: shape` and run the Protocol so
    // `order_totals` is a materialised derived table outside `model.datasets`.
    let proto_dir = win.pane().protocol.dir.clone();
    let rec = brightfield_shell::run::arc_with_args(
        &runner(),
        &proto_dir,
        &[
            "sql",
            "record",
            "--name",
            "order_totals",
            "--stage",
            "shape",
            "CREATE OR REPLACE TABLE order_totals AS SELECT customer_id, SUM(amount) AS total FROM orders GROUP BY customer_id",
        ],
    );
    assert!(
        rec.succeeded,
        "arc sql record order_totals failed:\n{}\n{}",
        rec.stdout, rec.stderr
    );
    let run_out = brightfield_shell::run::arc_with_args(&runner(), &proto_dir, &["run"]);
    assert!(
        run_out.succeeded,
        "arc run with order_totals failed:\n{}\n{}",
        run_out.stdout, run_out.stderr
    );
    let manifest = proto_dir.join("arcform.yaml");
    if let Ok(file) = std::fs::File::options().write(true).open(&manifest) {
        let _ =
            file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(20));
    }
    win.frame(Vec::new());
    win.frame(Vec::new());

    // Clicking the leading step mark (`step_rect`) on a merged table row in
    // Model view opens that table's Grid just like clicking the name.
    let orders_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "orders")
        .cloned()
        .expect("orders merged row in Model Spine");
    let orders_mark_rect = orders_row
        .step_rect
        .expect("merged orders row carries leading step_rect");
    win.click(orders_mark_rect.center());
    assert_eq!(
        win.app.model_grid_table(),
        Some("orders"),
        "clicking merged row's leading mark in Model view must open orders Grid"
    );

    // Open the derived `order_totals` table in the Grid via the Spine.
    let derived_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "order_totals")
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "expected derived order_totals asset row in Model Spine, got {:?}",
                win.app.spine_rows()
            )
        });
    win.click(derived_row.rect.center());
    assert_eq!(
        win.app.model_grid_table(),
        Some("order_totals"),
        "clicking derived table opens its Grid"
    );

    lengthen(&mut win, &proto_dir);
    // Fold the Shape stage while `order_totals` is still on the canvas:
    // `orders` must stay unmarked (not falsely shown as on-canvas) and stay
    // clickable to switch back.
    let shape_header_grid = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::StageHeader && r.label == "Shape")
        .cloned()
        .expect("Shape stage header drawn over Grid");
    win.click(
        shape_header_grid
            .fold_rect
            .unwrap_or(shape_header_grid.rect)
            .center(),
    );
    win.frame(Vec::new());
    let orders_while_folded = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "orders")
        .cloned()
        .expect("orders row still visible while Shape is folded");
    assert!(
        orders_while_folded.on_canvas.is_none(),
        "orders must not be marked on_canvas when Shape holding order_totals folds: {orders_while_folded:?}"
    );
    assert!(
        orders_while_folded.control,
        "orders must remain clickable while order_totals's stage is folded"
    );
    // Unfold Shape so the Model-pane fold check below starts with Shape open.
    let shape_header_reopen = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::StageHeader && r.label == "Shape")
        .cloned()
        .expect("Shape stage header drawn to reopen");
    win.click(
        shape_header_reopen
            .fold_rect
            .unwrap_or(shape_header_reopen.rect)
            .center(),
    );
    win.frame(Vec::new());

    assert!(
        win.app
            .places_drawn()
            .iter()
            .any(|p| p.label.starts_with("order_totals")),
        "order_totals must appear in Open Places: {:?}",
        win.app.places_drawn()
    );

    // Return to the Model pane via Open Places.
    let model_tab = win
        .app
        .places_drawn()
        .iter()
        .find(|p| p.label.contains("Model"))
        .cloned()
        .expect("Model tab in Open Places");
    win.click(model_tab.rect.left_center() + egui::vec2(24.0, 0.0));
    assert!(
        win.app.model_grid_table().is_none(),
        "Model pane active again"
    );

    // Fold the Shape stage header holding `order_totals` and settle frames.
    let shape_header = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::StageHeader && r.label == "Shape")
        .cloned()
        .expect("Shape stage header drawn in Model Spine");
    win.click(shape_header.fold_rect.unwrap_or(shape_header.rect).center());
    win.frame(Vec::new());
    win.frame(Vec::new());

    assert!(
        !win.app
            .spine_rows()
            .iter()
            .any(|r| r.role == SpineRole::Asset && r.label == "order_totals"),
        "order_totals is hidden while Shape stage is folded"
    );
    assert!(
        win.app
            .places_drawn()
            .iter()
            .any(|p| p.label.starts_with("order_totals")),
        "folding Shape stage must NOT close open place for derived table order_totals: {:?}",
        win.app.places_drawn()
    );
}

/// The titles of the banners up, for a failed assertion's message.
fn said(win: &Window) -> Vec<String> {
    win.app
        .notifications()
        .iter()
        .map(|n| n.title.clone())
        .collect()
}

/// The step on the canvas, as the step pane reads it.
fn step_on_canvas(win: &Window) -> Option<String> {
    win.app.step_pane_snapshot().step
}

/// Press ⌘`key`, with ⇧ when `shift` is set.
fn command_key(win: &mut Window, key: egui::Key, shift: bool) {
    win.frame(vec![egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers {
            shift,
            ..egui::Modifiers::COMMAND
        },
    }]);
    win.frame(Vec::new());
}

/// Click the row of `label`, a step's or a table's, opening the drawer beneath its table first
/// when a step the Protocol was made with is folded in one.
fn click_row(win: &mut Window, label: &str) {
    let drawn = |win: &Window| win.app.spine_rows().iter().any(|r| r.label == label);
    if !drawn(win) {
        let table = ["load_", "silver_", "failed_"]
            .iter()
            .find_map(|prefix| label.strip_prefix(prefix))
            .unwrap_or_else(|| panic!("no row {label} in {:?}", win.app.spine_rows()));
        let rows = win.app.spine_rows();
        let at = rows
            .iter()
            .position(|r| r.role == SpineRole::Asset && r.label == table)
            .unwrap_or_else(|| panic!("no row {table} in {rows:?}"));
        let drawer = rows[at + 1].clone();
        assert_eq!(drawer.role, SpineRole::PlumbingDrawer, "{drawer:?}");
        win.click(drawer.fold_rect.unwrap_or(drawer.rect).center());
    }
    let row = win.drawn_row(label);
    win.click(row.rect.center());
}

/// The load step of `sales` in the own-files fixture, and an edit of its SQL that still reads.
const LOAD_SALES: &str = "load_sales";

/// Open `load_sales` from the pane and type an edit into its SQL, answering the edited text.
fn edit_load_sales(win: &mut Window) -> String {
    click_row(win, LOAD_SALES);
    assert_eq!(step_on_canvas(win).as_deref(), Some(LOAD_SALES));
    let saved = win
        .app
        .step_sql_buffer(LOAD_SALES)
        .expect("the step's SQL was read")
        .current
        .clone();
    let edited = format!("-- checked by hand\n{saved}");
    let ctx = win.ctx.clone();
    win.app.set_step_sql_text(&ctx, LOAD_SALES, &edited);
    win.frame(Vec::new());
    assert!(win.app.has_dirty_step_sql(), "the edit was not taken");
    edited
}

/// The text of `load_sales`' SQL file.
fn load_sales_on_disk(win: &Window) -> String {
    std::fs::read_to_string(
        win.pane()
            .protocol
            .dir
            .join(format!("models/01_{LOAD_SALES}.sql")),
    )
    .expect("the load step's file")
}

/// Wait for the step on the canvas to preview its output, which must hold rows.
fn previews_its_rows(win: &mut Window) {
    use brightfield_shell::window::StepPreviewStatus;
    let step = step_on_canvas(win);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let snap = win.app.step_pane_snapshot();
        // A step just opened may still hold the status of the one before it.
        if matches!(snap.status, StepPreviewStatus::Ready) && snap.preview_rows > 0 {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{step:?} has no preview: {snap:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.frame(Vec::new());
    }
}

/// **A step row beside the model pane opens the step**, over the waiting pane, as a place of its
/// own, its row the one marked, and the crumb goes back. A load step, whose file is outside the
/// Protocol's folder, and a step that reads the Protocol's tables each preview their output there.
#[test]
fn a_step_row_beside_the_model_opens_its_step_pane() {
    use brightfield_shell::spine::ModelPlace;
    let mut win = Window::over_own_files();
    click_row(&mut win, LOAD_SALES);
    assert_eq!(step_on_canvas(&win).as_deref(), Some(LOAD_SALES));
    assert!(win.app.is_model_behind_grid(), "the pane does not wait");
    assert_eq!(
        win.app.open_model_places().map(|p| p.places().to_vec()),
        Some(vec![
            ModelPlace::Model,
            ModelPlace::Step(LOAD_SALES.to_string())
        ])
    );
    assert_eq!(
        place_labels(&win),
        [
            "Protocol \u{b7} Model".to_string(),
            format!("{LOAD_SALES} \u{b7} Step")
        ]
    );
    let marked: Vec<String> = win
        .app
        .spine_rows()
        .iter()
        .filter(|r| r.washed)
        .map(|r| r.label.clone())
        .collect();
    assert_eq!(marked, [LOAD_SALES], "the wrong rows are marked");
    assert_eq!(
        win.app.status_lead(),
        format!("{LOAD_SALES} \u{b7} Step"),
        "the status band names something else"
    );
    let snap = win.app.step_pane_snapshot();
    assert!(!snap.is_read_only, "a load step's SQL is the reader's");
    previews_its_rows(&mut win);
    click_row(&mut win, "silver_sales");
    previews_its_rows(&mut win);

    let crumb = win
        .app
        .crumb_link_rect()
        .expect("the step's header has no way back to the model");
    win.click(crumb.center());
    assert!(!win.app.is_model_behind_grid(), "the crumb went nowhere");
}

/// A step opened over a table's rows leaves the grid's document in place, so unsaved edits there
/// hold nothing up, keep the rows' tab marked, and are still there when the step is closed or the
/// table's row is clicked.
#[test]
fn a_step_row_beside_the_grid_opens_over_unsaved_edits() {
    let mut win = dirty_customers_grid();
    click_row(&mut win, "silver_loyalty_visits");
    assert_eq!(
        step_on_canvas(&win).as_deref(),
        Some("silver_loyalty_visits")
    );
    assert!(
        win.app.chart_doc().has_unsaved_work(),
        "opening the step dropped the grid's edits"
    );
    assert!(win.app.notifications().is_empty());
    // The step pane is left for another step without going by way of the model.
    click_row(&mut win, "silver_customers");
    assert_eq!(step_on_canvas(&win).as_deref(), Some("silver_customers"));
    // Closing the step's place goes back up the list to the step before it.
    close_key(&mut win);
    assert_eq!(
        step_on_canvas(&win).as_deref(),
        Some("silver_loyalty_visits")
    );
    let rows_are_as_left = |win: &Window, how: &str| {
        assert_eq!(step_on_canvas(win), None, "{how} left the step up");
        assert_eq!(win.app.model_grid_table(), Some("customers"), "{how}");
        assert!(
            win.app.chart_doc().has_unsaved_work(),
            "{how} dropped the grid's edits"
        );
        assert_eq!(said(win), Vec::<String>::new(), "{how}");
    };
    let marked = |win: &Window| -> Vec<String> {
        let places = win.app.places_drawn().iter();
        places
            .filter(|p| p.dirty)
            .map(|p| p.label.clone())
            .collect()
    };
    assert_eq!(marked(&win), ["customers \u{b7} Grid"]);
    close_key(&mut win);
    rows_are_as_left(&win, "closing the step");
    assert_eq!(marked(&win), ["customers \u{b7} Grid"]);

    click_row(&mut win, "silver_customers");
    assert_eq!(step_on_canvas(&win).as_deref(), Some("silver_customers"));
    click_row(&mut win, "customers");
    rows_are_as_left(&win, "the table's row");
}

/// The rows of the table whose grid stands behind a step open from its row.
#[test]
fn a_table_row_leaves_a_step_for_its_rows() {
    let mut win = Window::over_own_files();
    click_row(&mut win, "silver_sales");
    assert_eq!(step_on_canvas(&win).as_deref(), Some("silver_sales"));
    click_row(&mut win, "sales");
    assert_eq!(step_on_canvas(&win), None, "the step kept the canvas");
    assert_eq!(win.app.model_grid_table(), Some("sales"));
}

/// **A step the model writes is read-only**, and says so: each run writes its SQL afresh from the
/// model, so an edit would be lost.
#[test]
fn a_step_the_model_writes_opens_read_only() {
    let mut win = Window::over_own_files();
    for step in ["silver_sales", "failed_sales"] {
        click_row(&mut win, step);
        let snap = win.app.step_pane_snapshot();
        assert_eq!(snap.step.as_deref(), Some(step));
        assert!(snap.is_read_only, "{step} takes edits a run would drop");
        let ctx = win.ctx.clone();
        win.app.set_step_sql_text(&ctx, step, "SELECT 1");
        assert!(!win.app.has_dirty_step_sql(), "{step} took an edit");
    }
}

/// **A step's unsaved SQL outlives the way back to the model** and a table's rows, its place
/// carrying the dot, and ⌘S from the pane writes it and leaves the pane on the canvas.
#[test]
fn a_steps_unsaved_sql_is_kept_across_the_model_and_saved_from_it() {
    let mut win = Window::over_own_files();
    let edited = edit_load_sales(&mut win);
    click_place(&mut win, 0);
    assert!(!win.app.is_model_behind_grid());
    assert!(win.app.has_dirty_step_sql(), "the way back dropped the SQL");
    assert!(win.app.has_unsaved_work(), "a close would not ask");
    click_row(&mut win, "items");
    assert!(win.app.has_dirty_step_sql(), "a table's rows dropped it");
    click_place(&mut win, 1);
    assert_eq!(step_on_canvas(&win).as_deref(), Some(LOAD_SALES));
    assert_eq!(
        win.app.step_sql_buffer(LOAD_SALES).map(|b| &b.current),
        Some(&edited)
    );

    click_place(&mut win, 0);
    assert_ne!(load_sales_on_disk(&win), edited);
    command_key(&mut win, egui::Key::S, false);
    assert!(
        !win.app.has_dirty_step_sql(),
        "⌘S left the SQL unsaved: {:?}",
        said(&win)
    );
    assert!(load_sales_on_disk(&win).contains("checked by hand"));
    assert!(!win.app.is_model_behind_grid(), "the save left the pane");
    assert!(
        win.app.spine_rows().iter().any(|r| r.label == LOAD_SALES),
        "the pane's spine went with the save"
    );
}

/// Reloading the Protocol's files asks about a step's unsaved SQL first, and then opens the
/// Protocol afresh with the step still on the canvas.
#[test]
fn a_reload_asks_about_unsaved_sql_and_keeps_the_step() {
    use brightfield_shell::overlays::CloseAnswer;
    let mut win = Window::over_own_files();
    edit_load_sales(&mut win);
    let ctx = win.ctx.clone();
    win.app.reload_data_file(&ctx);
    win.frame(Vec::new());
    assert!(win.app.close_question().is_some(), "nothing was asked");
    assert!(!load_sales_on_disk(&win).contains("checked by hand"));

    // A reload writes the model's own steps afresh, so a line added to one shows that it ran.
    let silver = std::fs::read_dir(win.pane().protocol.dir.join("models"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.to_string_lossy().ends_with("silver_sales.sql"))
        .expect("the silver step's file");
    let written = std::fs::read_to_string(&silver).unwrap();
    std::fs::write(&silver, format!("{written}-- not the model's\n")).unwrap();
    win.app
        .answer_close_question(&ctx, CloseAnswer::SaveAndClose);
    win.frame(Vec::new());
    win.frame(Vec::new());
    assert!(win.app.close_question().is_none(), "{:?}", said(&win));
    assert_eq!(
        std::fs::read_to_string(&silver).unwrap(),
        written,
        "the files were not reloaded: {:?}",
        said(&win)
    );
    assert_eq!(step_on_canvas(&win).as_deref(), Some(LOAD_SALES));
    assert!(load_sales_on_disk(&win).contains("checked by hand"));
    let buffer = win.app.step_sql_buffer(LOAD_SALES).expect("its SQL");
    assert!(!buffer.dirty && buffer.current.contains("checked by hand"));
}

/// **A derived table shares its row with the step that makes it**: beside the pane and beside the
/// grid the mark opens the step and the name opens the rows, and folding the step's stage away
/// closes neither its place nor its unsaved SQL.
#[test]
fn a_derived_tables_mark_opens_its_step_and_its_name_opens_its_rows() {
    let mut win = Window::over_own_files();
    let dir = win.pane().protocol.dir.clone();
    for args in [
        &[
            "sql",
            "record",
            "--name",
            "sales_named",
            "--stage",
            "shape",
            "CREATE OR REPLACE TABLE sales_named AS SELECT id, name, length(name) AS letters FROM sales",
        ][..],
        // One row of one column, which has nothing to chart.
        &[
            "sql",
            "record",
            "--name",
            "sales_count",
            "--stage",
            "shape",
            "CREATE OR REPLACE TABLE sales_count AS SELECT count(*) AS n FROM sales",
        ][..],
        &["run"][..],
    ] {
        let out = brightfield_shell::run::arc_with_args(&runner(), &dir, args);
        assert!(out.succeeded, "{}\n{}", out.stdout, out.stderr);
    }
    touch_manifest(&dir);
    win.frame(Vec::new());
    win.frame(Vec::new());
    let mark_of = |win: &Window, label: &str| {
        win.drawn_row(label)
            .step_rect
            .expect("a merged row's mark")
            .center()
    };
    let mark = |win: &Window| mark_of(win, "sales_named");
    let at = mark_of(&win, "sales_count");
    win.click(at);
    assert_eq!(
        step_on_canvas(&win).as_deref(),
        Some("sales_count"),
        "a table with nothing to chart kept its step from opening: {:?}",
        said(&win)
    );
    assert!(said(&win).is_empty(), "{:?}", said(&win));
    // Asked for those rows from the step, the grid opens on them though no column can be charted.
    grid_key(&mut win);
    assert_eq!(step_on_canvas(&win), None, "Grid left the step up");
    assert!(said(&win).is_empty(), "{:?}", said(&win));
    assert_eq!(win.app.model_grid_table(), Some("sales_count"));
    // A folder in the place of the file the grid copies the rows to: asked again, it says it
    // could not open them, over the step.
    let copy = dir.join(".grid").join("sales_count.parquet");
    std::fs::remove_file(&copy).expect("the grid's copy of the rows");
    std::fs::create_dir(&copy).expect("a folder in its place");
    click_place(&mut win, 0);
    // From the model, with no grid open, the step still opens when its own table's rows cannot:
    // another table's grid carries it, and nothing is left to say.
    let at = mark_of(&win, "sales_count");
    win.click(at);
    assert_eq!(step_on_canvas(&win).as_deref(), Some("sales_count"));
    assert!(said(&win).is_empty(), "{:?}", said(&win));
    click_place(&mut win, 0);
    let at = win.drawn_row("sales_named").name_rect.center();
    win.click(at);
    win.frame(Vec::new());
    let at = mark_of(&win, "sales_count");
    win.click(at);
    grid_key(&mut win);
    assert_eq!(step_on_canvas(&win).as_deref(), Some("sales_count"));
    assert_eq!(said(&win), ["Could not open these rows in the grid"]);
    assert_eq!(win.app.model_grid_table(), Some("sales_named"));
    click_place(&mut win, 0);
    assert!(!win.app.is_model_behind_grid());
    let at = mark(&win);
    win.click(at);
    assert_eq!(
        step_on_canvas(&win).as_deref(),
        Some("sales_named"),
        "canvas {:?}, grid {:?}, banners {:?}",
        win.app.canvas_holds(),
        win.app.model_grid_table(),
        said(&win)
    );
    let row = win.drawn_row("sales_named");
    assert!(row.washed && row.control, "{row:?}");
    win.click(row.name_rect.center());
    assert_eq!(step_on_canvas(&win), None, "the name kept the step");
    assert_eq!(win.app.model_grid_table(), Some("sales_named"));
    let at = mark(&win);
    win.click(at);
    assert_eq!(step_on_canvas(&win).as_deref(), Some("sales_named"));

    let saved = win
        .app
        .step_sql_buffer("sales_named")
        .expect("the step's SQL was read")
        .current
        .clone();
    let ctx = win.ctx.clone();
    win.app
        .set_step_sql_text(&ctx, "sales_named", &format!("-- by hand\n{saved}"));
    let dir = win.pane().protocol.dir.clone();
    lengthen(&mut win, &dir);
    let shape = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::StageHeader && r.label == "Shape")
        .cloned()
        .expect("the Shape stage's header");
    win.click(shape.fold_rect.unwrap_or(shape.rect).center());
    assert!(
        !win.rows().iter().any(|r| r.label == "sales_named"),
        "the stage did not fold"
    );
    click_place(&mut win, 0);
    assert!(!win.app.is_model_behind_grid());
    assert!(
        win.app.has_dirty_step_sql(),
        "folding dropped the step's SQL"
    );
    assert!(
        place_labels(&win).contains(&"sales_named \u{b7} Step".to_string()),
        "folding closed the step's place: {:?}",
        place_labels(&win)
    );
}

/// Run the Protocol and wait for its run to land.
fn run_and_land(win: &mut Window) {
    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "the run did not start");
    land(win);
}

/// Wait for the run under way to land.
fn land(win: &mut Window) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while win.app.run_outstanding() {
        assert!(std::time::Instant::now() < deadline, "the run never landed");
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.frame(Vec::new());
    }
    win.frame(Vec::new());
}

/// **After a run, going back from a step shows the rows that run made**, and over unsaved edits
/// the rows stay as they were with a banner saying which run they are from.
#[test]
fn going_back_from_a_step_after_a_run_shows_the_new_rows() {
    let mut win = Window::over_own_files();
    let dir = win.pane().protocol.dir.clone();
    let recorded = "CREATE OR REPLACE TABLE sales_named AS SELECT id, name FROM sales";
    for args in [
        &["sql", "record", "--name", "sales_named", recorded][..],
        &["run"][..],
    ] {
        let out = brightfield_shell::run::arc_with_args(&runner(), &dir, args);
        assert!(out.succeeded, "{}\n{}", out.stdout, out.stderr);
    }
    touch_manifest(&dir);
    win.frame(Vec::new());
    win.frame(Vec::new());
    let open_rows = |win: &mut Window| {
        let at = win.drawn_row("sales_named").name_rect.center();
        win.click(at);
        win.frame(Vec::new());
        assert_eq!(step_on_canvas(win), None);
        assert_eq!(win.app.model_grid_table(), Some("sales_named"));
        win.app
            .chart_doc()
            .grid_drawn()
            .expect("the grid drew")
            .rows
    };
    let open_step = |win: &mut Window| {
        let at = win.drawn_row("sales_named").step_rect.expect("its mark");
        win.click(at.center());
        assert_eq!(step_on_canvas(win).as_deref(), Some("sales_named"));
    };
    let rows = open_rows(&mut win);
    open_step(&mut win);
    let ctx = win.ctx.clone();
    let doubled = |times: usize| {
        let all = vec!["SELECT id, name FROM sales"; times].join(" UNION ALL ");
        format!("CREATE OR REPLACE TABLE sales_named AS {all};\n")
    };
    win.app.set_step_sql_text(&ctx, "sales_named", &doubled(2));
    run_and_land(&mut win);
    assert_eq!(step_on_canvas(&win).as_deref(), Some("sales_named"));
    assert_eq!(open_rows(&mut win), rows * 2, "{:?}", said(&win));

    // The step header's Grid, by its key, goes back the same way.
    open_step(&mut win);
    win.app.set_step_sql_text(&ctx, "sales_named", &doubled(3));
    run_and_land(&mut win);
    grid_key(&mut win);
    assert_eq!(step_on_canvas(&win), None, "Grid left the step up");
    let drawn = win.app.chart_doc().grid_drawn().expect("the grid drew");
    assert_eq!(drawn.rows, rows * 3, "{:?}", said(&win));

    // A filter from the Columns tab goes over the new rows.
    let one = Some("1".to_string());
    assert!(win
        .app
        .chart_doc_mut()
        .toggle_explorer_value("id", one.clone()));
    win.frame(Vec::new());
    let filter = win.app.chart_doc().explorer_filter().clone();
    open_step(&mut win);
    win.app.set_step_sql_text(&ctx, "sales_named", &doubled(5));
    run_and_land(&mut win);
    grid_key(&mut win);
    assert_eq!(
        win.app.chart_doc().explorer_filter(),
        &filter,
        "{:?}",
        said(&win)
    );
    assert!(win.app.chart_doc_mut().toggle_explorer_value("id", one));
    win.frame(Vec::new());
    let drawn = win.app.chart_doc().grid_drawn().expect("the grid drew");
    assert_eq!(drawn.rows, rows * 5, "{:?}", said(&win));

    // A run that fails has no new rows to tell of over a selection.
    let live = win.app.chart_doc().live_dashboard().expect("a live page");
    let name = live.rows_selection().expect("the rows' selection");
    assert!(win.app.chart_doc_mut().apply_interaction(
        brightfield_engine::coordinator::Interaction::Select {
            name,
            contributor: brightfield_spec::analysis::ComponentPath("root/a-chart".to_string()),
            predicate: brightfield_engine::SqlPredicate::Expr("id IS NOT NULL".to_string()),
        }
    ));
    win.frame(Vec::new());
    open_step(&mut win);
    let broken = "CREATE OR REPLACE TABLE sales_named AS SELECT id, name FROM no_such_table;\n";
    win.app.set_step_sql_text(&ctx, "sales_named", broken);
    run_and_land(&mut win);
    assert_ne!(win.app.protocol_model().last_run_word(), "success");
    grid_key(&mut win);
    assert_eq!(step_on_canvas(&win), None, "Grid left the step up");
    let after = said(&win);
    assert!(
        !after.iter().any(|t| t.contains("from before the last run")),
        "{after:?}"
    );

    // Run saves the edits it finds, so these are made once it has landed.
    open_step(&mut win);
    win.app.set_step_sql_text(&ctx, "sales_named", &doubled(4));
    run_and_land(&mut win);
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("1 = 1".to_string()),
            order: None,
        });
    win.frame(Vec::new());
    assert!(win.app.chart_doc().has_unsaved_work(), "nothing is unsaved");
    assert_eq!(open_rows(&mut win), rows * 5);
    assert!(win.app.chart_doc().has_unsaved_work(), "the edits went");
    assert_eq!(
        said(&win),
        ["sales_named shows rows from before the last run"]
    );

    // Opening another document dismisses the stale-rows banner rather than leaving it over the
    // new document naming a table from the Protocol that was left.
    let other_csv = scratch().join("before_run_banner_other.csv");
    std::fs::write(&other_csv, "k,v\n1,a\n2,b\n").unwrap();
    win.app.open_data_file(&ctx, &other_csv.to_string_lossy());
    win.frame(Vec::new());
    if win.app.close_question().is_some() {
        win.app.answer_close_question(
            &ctx,
            brightfield_shell::overlays::CloseAnswer::CloseWithoutSaving,
        );
        win.frame(Vec::new());
    }
    assert!(
        win.app.model_pane().is_none(),
        "the other file did not replace the model Protocol"
    );
    assert!(
        said(&win).is_empty(),
        "the before-run banner survived opening another document: {:?}",
        said(&win)
    );
}

/// A table of several kept over its earlier rows as a run landed shows the run's on the way back
/// from another the grid moved to, and a banner where they cannot be read.
#[test]
fn a_kept_table_of_several_shows_the_runs_rows_on_the_way_back() {
    use brightfield_shell::node_activity::NodeActivity;
    // The files are copied, since this one is written to.
    scratch();
    let files = tempfile::tempdir().expect("a folder");
    let from =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../brightfield-engine/tests/data/own_files");
    for entry in std::fs::read_dir(from).expect("the files") {
        let entry = entry.expect("a file");
        std::fs::copy(entry.path(), files.path().join(entry.file_name())).expect("its copy");
    }
    let sales = files.path().join("sales.csv");
    let write_sales = |rows: usize| {
        let lines =
            (1..=rows).map(|i| format!("{i},{},{}.5\n", ["a", "b", "c"][i % 3], i * i % 17));
        let text = std::iter::once("id,name,mag\n".to_string()).chain(lines);
        std::fs::write(&sales, text.collect::<String>()).expect("the CSV writes");
    };
    write_sales(20);
    let mut win = Window::open(files.path(), false);
    let dir = win.pane().protocol.dir.clone();
    let ctx = win.ctx.clone();
    click_row(&mut win, "sales");
    win.frame(Vec::new());
    let recorded = "CREATE OR REPLACE TABLE sales_named AS SELECT id, name FROM sales";
    let args = ["sql", "record", "--name", "sales_named", recorded];
    let out = brightfield_shell::run::arc_with_args(&runner(), &dir, &args);
    assert!(out.succeeded, "{}\n{}", out.stdout, out.stderr);
    run_and_land(&mut win);
    let drawn_rows = |win: &Window| {
        let drawn = win.app.chart_doc().grid_drawn();
        drawn.expect("the grid drew").rows
    };
    let before = drawn_rows(&win);

    let select = |win: &mut Window| {
        let live = win.app.chart_doc().live_dashboard().expect("a live page");
        let name = live.rows_selection().expect("the rows' selection");
        assert!(win.app.chart_doc_mut().apply_interaction(
            brightfield_engine::coordinator::Interaction::Select {
                name,
                contributor: brightfield_spec::analysis::ComponentPath("root/a-chart".to_string()),
                predicate: brightfield_engine::SqlPredicate::Expr("id IS NOT NULL".to_string()),
            }
        ));
        win.frame(Vec::new());
    };
    select(&mut win);
    write_sales(21);
    run_and_land(&mut win);
    assert_eq!(drawn_rows(&win), before, "{:?}", said(&win));

    let nodes = win.app.protocol_model().tables();
    let node = |name: &str| {
        let found = nodes.iter().find(|(_, label, _)| label == name);
        found.expect("it is in the graph").0.clone()
    };
    let (sales, named) = (node("sales"), node("sales_named"));
    let go = |win: &mut Window, to: &String| {
        let moved = win.app.move_to_node(&ctx, to, NodeActivity::Grid);
        assert!(moved, "{to}: {:?}", said(win));
        win.frame(Vec::new());
    };
    go(&mut win, &named);
    go(&mut win, &sales);
    assert_eq!(drawn_rows(&win), 21, "{:?}", said(&win));

    // Those are the run's rows, so leaving a step over them says nothing of an earlier run.
    select(&mut win);
    let step = win.drawn_row("sales_named").step_rect.expect("its mark");
    win.click(step.center());
    assert!(step_on_canvas(&win).is_some(), "no step opened");
    click_row(&mut win, "sales");
    win.frame(Vec::new());
    assert_eq!(step_on_canvas(&win), None, "the row left the step up");
    assert_eq!(win.app.model_grid_table(), Some("sales"));
    assert_eq!(said(&win), Vec::<String>::new());

    write_sales(22);
    run_and_land(&mut win);
    assert_eq!(drawn_rows(&win), 21, "{:?}", said(&win));
    go(&mut win, &named);
    let database = arc::spec::protocol_db_path(&dir).expect("the database's path");
    let conn = duckdb::Connection::open(database).expect("the database");
    conn.execute_batch("DROP TABLE sales").expect("it goes");
    drop(conn);
    go(&mut win, &sales);
    assert_eq!(said(&win), ["Could not read the rows of sales"]);
}

/// **A moved grid judges staleness by its own rows**, not by the originally opened model table:
/// rows read after a run raise no before-run banner when returning from their step over an
/// unsaved filter, while a moved node whose reread was skipped for unsaved edits still raises the
/// banner, and going Home dismisses it.
#[test]
fn a_moved_grid_judges_before_run_by_its_own_rows() {
    use brightfield_shell::node_activity::NodeActivity;
    use brightfield_shell::overlays::CloseAnswer;

    let mut win = Window::over_own_files();
    let dir = win.pane().protocol.dir.clone();
    let ctx = win.ctx.clone();

    // Open a model table's grid, record a derived SQL step, and run it so `land_run` marks the
    // originally opened table (`sales`) as read before the run.
    click_row(&mut win, "sales");
    win.frame(Vec::new());
    assert_eq!(win.app.model_grid_table(), Some("sales"));

    let recorded = "CREATE OR REPLACE TABLE sales_named AS SELECT id, name FROM sales";
    let out = brightfield_shell::run::arc_with_args(
        &runner(),
        &dir,
        &["sql", "record", "--name", "sales_named", recorded],
    );
    assert!(out.succeeded, "{}\n{}", out.stdout, out.stderr);
    run_and_land(&mut win);
    win.frame(Vec::new());

    // Move the grid onto the derived table (`sales_named`), which reads its rows from the
    // finished run while `sales` stays the originally opened model table behind it.
    let derived_node = win
        .app
        .protocol_model()
        .tables()
        .into_iter()
        .find(|(_, label, _)| label == "sales_named")
        .map(|(id, _, _)| id)
        .expect("sales_named is in the Protocol graph");
    assert!(
        win.app
            .move_to_node(&ctx, &derived_node, NodeActivity::Grid),
        "could not move to sales_named: {:?}",
        said(&win)
    );
    win.frame(Vec::new());
    assert_eq!(win.app.model_grid_table(), Some("sales"));
    assert_eq!(win.app.protocol_model().table(), Some(&derived_node));
    assert_ne!(win.app.opened_as(), Some(&derived_node));
    let initial_rows = win
        .app
        .chart_doc()
        .grid_drawn()
        .expect("sales_named grid drew")
        .rows;

    // Apply an unsaved grid filter, open the step from the spine, and press the step header's
    // Grid: the moved rows were read after the last run, so no banner appears and the filter stays.
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("id > 0".to_string()),
            order: None,
        });
    win.frame(Vec::new());
    assert!(win.app.chart_doc().has_unsaved_work(), "nothing is unsaved");
    let step_at = win.drawn_row("sales_named").step_rect.expect("its mark");
    win.click(step_at.center());
    assert_eq!(step_on_canvas(&win).as_deref(), Some("sales_named"));
    grid_key(&mut win);
    assert_eq!(step_on_canvas(&win), None, "Grid left the step up");
    assert!(
        said(&win).is_empty(),
        "a moved grid read after the run raised a banner: {:?}",
        said(&win)
    );
    assert!(win.app.chart_doc().has_unsaved_work(), "the filter went");
    assert_eq!(
        win.app.chart_doc().grid_view().condition.as_deref(),
        Some("id > 0")
    );

    // Now land another run while the moved node holds unsaved edits so its reread is skipped:
    // returning from the step must warn that the moved node's rows predate the last run.
    let doubled =
        "CREATE OR REPLACE TABLE sales_named AS SELECT id, name FROM sales UNION ALL SELECT id, name FROM sales;\n";
    win.app.set_step_sql_text(&ctx, "sales_named", doubled);
    assert!(win.app.run_protocol(&ctx), "the run did not start");
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("id >= 1".to_string()),
            order: None,
        });
    win.frame(Vec::new());
    assert!(
        win.app.chart_doc().has_unsaved_work(),
        "unsaved filter was not kept while the run is in flight"
    );
    land(&mut win);
    assert_eq!(
        win.app
            .chart_doc()
            .grid_drawn()
            .expect("sales_named grid drew")
            .rows,
        initial_rows,
        "unsaved edits should have held off rereading the moved node"
    );
    let step_at = win.drawn_row("sales_named").step_rect.expect("its mark");
    win.click(step_at.center());
    assert_eq!(step_on_canvas(&win).as_deref(), Some("sales_named"));
    grid_key(&mut win);
    assert_eq!(step_on_canvas(&win), None, "Grid left the step up");
    assert_eq!(
        said(&win),
        ["sales_named shows rows from before the last run"]
    );
    assert_eq!(
        win.app.chart_doc().grid_view().condition.as_deref(),
        Some("id >= 1")
    );

    // Going Home while the banner is up dismisses it instead of leaving it over the front door.
    win.frame(vec![egui::Event::Key {
        key: egui::Key::H,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
    }]);
    win.frame(Vec::new());
    for _ in 0..2 {
        if win.app.close_question().is_some() {
            win.app
                .answer_close_question(&ctx, CloseAnswer::CloseWithoutSaving);
            win.frame(Vec::new());
        }
    }
    assert!(
        win.app.front_door_is_live(),
        "Home did not reach the front door: {:?}",
        said(&win)
    );
    assert!(
        !said(&win)
            .iter()
            .any(|title| title.contains("shows rows from before the last run")),
        "the before-run banner survived going Home: {:?}",
        said(&win)
    );
}

/// Going back from a step to a table whose saved chart was on the canvas goes back to the chart.
#[test]
fn going_back_from_a_step_goes_back_to_the_saved_chart() {
    use brightfield_shell::window::CanvasHolds;
    let mut win = Window::over_own_files();
    let dir = win.pane().protocol.dir.clone();
    let chart = brightfield_model::panel_capture::table_dashboard_file(&dir, "sales");
    std::fs::create_dir_all(chart.parent().unwrap()).unwrap();
    std::fs::write(
        &chart,
        "data:\n  opened:\n    file: .grid/sales.parquet\nplot:\n  - mark: dot\n    data:\n      from: opened\n    x: id\n    y: id\n",
    )
    .unwrap();
    click_row(&mut win, "sales");
    win.frame(Vec::new());
    let held = win.app.canvas_holds().clone();
    assert!(
        matches!(held, CanvasHolds::Dashboard { .. } | CanvasHolds::Chart),
        "the saved chart did not open: {held:?}, {:?}",
        said(&win)
    );
    for close in [true, false] {
        click_row(&mut win, "silver_sales");
        assert_eq!(step_on_canvas(&win).as_deref(), Some("silver_sales"));
        if close {
            close_key(&mut win);
        } else {
            click_row(&mut win, "sales");
        }
        assert_eq!(win.app.canvas_holds(), &held, "closed: {close}");
    }
}

/// Press ⌥⌘G, the key of the step header's Grid.
fn grid_key(win: &mut Window) {
    win.frame(vec![egui::Event::Key {
        key: egui::Key::G,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers {
            alt: true,
            ..egui::Modifiers::COMMAND
        },
    }]);
    win.frame(Vec::new());
    win.frame(Vec::new());
}

/// Grid over a step that makes another table than the one behind it opens that table as its row
/// does, with a place and a status band that name it.
#[test]
fn grid_from_a_step_over_another_table_opens_the_steps_own() {
    let mut win = Window::over_own_files();
    click_row(&mut win, "items");
    assert_eq!(win.app.model_grid_table(), Some("items"));
    click_row(&mut win, "silver_sales");
    grid_key(&mut win);
    assert_eq!(step_on_canvas(&win), None);
    assert_eq!(win.app.model_grid_table(), Some("sales"));
    let current: Vec<_> = win
        .app
        .places_drawn()
        .iter()
        .filter(|p| p.current)
        .map(|p| p.label.clone())
        .collect();
    assert_eq!(current, ["sales \u{b7} Grid"]);
    assert!(
        win.app.status_lead().contains("sales"),
        "{}",
        win.app.status_lead()
    );
}

/// A manifest that does not parse when a run lands, or is then missing, names no step as removed,
/// so unsaved SQL stays.
#[test]
fn a_manifest_that_does_not_parse_drops_no_unsaved_sql() {
    let mut win = Window::over_own_files();
    let dir = win.pane().protocol.dir.clone();
    click_row(&mut win, "sales");
    click_row(&mut win, LOAD_SALES);
    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "the run did not start");
    let edited = edit_load_sales(&mut win);
    std::fs::write(dir.join("arcform.yaml"), "name: [half\n").unwrap();
    land(&mut win);
    assert_eq!(
        win.app
            .step_sql_buffer(LOAD_SALES)
            .map(|b| (&b.current, b.dirty)),
        Some((&edited, true)),
        "{:?}",
        said(&win)
    );
    assert!(win.app.has_unsaved_work(), "the kept SQL is not marked");
    std::fs::remove_file(dir.join("arcform.yaml")).unwrap();
    win.frame(Vec::new());
    win.frame(Vec::new());
    assert!(
        win.app.has_unsaved_work(),
        "a missing manifest dropped the SQL: {:?}",
        said(&win)
    );
    win.app.reload_data_file(&ctx);
    assert!(win.app.close_question().is_some(), "nothing was asked");
}

/// Grid over a load step opens the raw table it makes, named by the place and the status band,
/// and after a run that reads more rows, the table that was behind the step opens with them, from
/// its own step's Grid and from its row.
#[test]
fn grid_from_a_load_step_opens_its_raw_table_and_the_way_back_works() {
    let data = scratch().join("own_files_that_grow");
    std::fs::create_dir_all(&data).unwrap();
    let file = data.join("sales.csv");
    std::fs::write(&file, "id,name\n1,a\n2,b\n3,c\n").unwrap();
    std::fs::write(data.join("items.csv"), "id,item\n1,x\n2,y\n3,z\n").unwrap();
    let mut win = Window::open(&data, false);
    click_row(&mut win, "sales");
    let rows = |win: &Window| win.app.chart_doc().grid_drawn().expect("a grid").rows;
    win.frame(Vec::new());
    let sales = rows(&win);
    click_row(&mut win, LOAD_SALES);
    grid_key(&mut win);
    assert_eq!(step_on_canvas(&win), None, "{:?}", said(&win));
    assert_eq!(win.app.model_grid_table(), Some("raw_sales"));
    assert!(
        win.app.status_lead().contains("raw_sales"),
        "{}",
        win.app.status_lead()
    );
    std::fs::write(&file, "id,name\n1,a\n2,b\n3,c\n4,d\n").unwrap();
    run_and_land(&mut win);
    click_row(&mut win, "silver_sales");
    grid_key(&mut win);
    assert_eq!(win.app.model_grid_table(), Some("sales"));
    assert_eq!(rows(&win), sales + 1);
    click_row(&mut win, LOAD_SALES);
    grid_key(&mut win);
    assert_eq!(win.app.model_grid_table(), Some("raw_sales"));
    click_row(&mut win, "sales");
    win.frame(Vec::new());
    assert_eq!(win.app.model_grid_table(), Some("sales"));
    assert_eq!(rows(&win), sales + 1);

    // The raw table's place stays open behind the other's, and opens it again.
    let raw = place_labels(&win)
        .iter()
        .position(|label| label.starts_with("raw_sales"))
        .unwrap_or_else(|| panic!("its place closed: {:?}", place_labels(&win)));
    click_place(&mut win, raw);
    win.frame(Vec::new());
    assert_eq!(win.app.model_grid_table(), Some("raw_sales"));
    assert_eq!(said(&win), Vec::<String>::new());
}

/// A step taken out of the manifest while its SQL is edited over the model loses its buffer when
/// a run reads the manifest again.
#[test]
fn a_step_removed_from_the_manifest_loses_its_unsaved_sql_when_a_run_lands() {
    let mut win = Window::over_own_files();
    let dir = win.pane().protocol.dir.clone();
    std::fs::write(
        dir.join("models/no_empty_sales.sql"),
        "SELECT * FROM sales WHERE false;\n",
    )
    .unwrap();
    let manifest = dir.join("arcform.yaml");
    let without = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(
        &manifest,
        format!("{without}- name: no_empty_sales\n  check: models/no_empty_sales.sql\n  risk: a sale with no name\n  depends_on:\n  - silver_sales\n"),
    )
    .unwrap();
    touch_manifest(&dir);
    win.frame(Vec::new());
    win.frame(Vec::new());
    click_row(&mut win, "no_empty_sales");
    assert_eq!(step_on_canvas(&win).as_deref(), Some("no_empty_sales"));
    std::fs::write(&manifest, without).unwrap();
    touch_manifest(&dir);
    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "the run did not start");
    win.app
        .set_step_sql_text(&ctx, "no_empty_sales", "SELECT 1 WHERE false;\n");
    assert!(win.app.has_dirty_step_sql(), "the edit was not taken");
    land(&mut win);
    assert!(
        !win.app.has_dirty_step_sql(),
        "a step the Protocol no longer has kept its unsaved SQL"
    );
}

/// Add join steps to the Protocol until the open list is past the length that
/// draws stage headings, and let the window read them.
fn lengthen(win: &mut Window, dir: &Path) {
    let path = dir.join("arcform.yaml");
    let manifest = std::fs::read_to_string(&path).expect("the manifest reads");
    let first = manifest
        .lines()
        .find(|line| line.trim_start().starts_with("- "))
        .expect("the manifest lists a step");
    let indent = &first[..first.len() - first.trim_start().len()];
    let mut steps = String::from("steps:\n");
    for n in 0..9 {
        steps.push_str(&format!(
            "{indent}- name: extra_{n}\n{indent}  stage: join\n{indent}  sql: models/extra_{n}.sql\n"
        ));
        std::fs::write(
            dir.join(format!("models/extra_{n}.sql")),
            format!("CREATE OR REPLACE TABLE extra_{n} AS SELECT {n} AS n;\n"),
        )
        .expect("the extra step's SQL writes");
    }
    std::fs::write(&path, manifest.replacen("steps:\n", &steps, 1)).expect("the manifest writes");
    touch_manifest(dir);
    win.frame(Vec::new());
    win.frame(Vec::new());
    assert!(
        win.app
            .spine_rows()
            .iter()
            .any(|r| r.role == SpineRole::StageHeader),
        "the longer list has no stage headings: {:?}",
        win.app.spine_rows()
    );
}

/// Date the manifest in `dir` ahead, so a change within the clock's grain is seen.
fn touch_manifest(dir: &Path) {
    std::fs::File::options()
        .write(true)
        .open(dir.join("arcform.yaml"))
        .unwrap()
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(20))
        .unwrap();
}

/// A step that makes no table opens beside one the Protocol has, and takes edits.
#[test]
fn a_check_step_with_no_table_of_its_own_opens() {
    let mut win = Window::over_own_files();
    let dir = win.pane().protocol.dir.clone();
    std::fs::write(
        dir.join("models/no_empty_sales.sql"),
        "SELECT * FROM sales WHERE false;\n",
    )
    .unwrap();
    let manifest = dir.join("arcform.yaml");
    let mut text = std::fs::read_to_string(&manifest).unwrap();
    text.push_str("- name: no_empty_sales\n  check: models/no_empty_sales.sql\n  risk: a sale with no name\n  depends_on:\n  - silver_sales\n");
    std::fs::write(&manifest, text).unwrap();
    touch_manifest(&dir);
    win.frame(Vec::new());
    win.frame(Vec::new());
    click_row(&mut win, "no_empty_sales");
    let snap = win.app.step_pane_snapshot();
    assert_eq!(snap.step.as_deref(), Some("no_empty_sales"));
    assert!(snap.is_check_step && !snap.is_read_only, "{snap:?}");
}
