//! **A Protocol saved before dashboards had a folder of their own reopens as it did.**
//!
//! An earlier Brightfield wrote the chart a Save kept to `panels/<name>.yaml`. Save now writes
//! `dashboards/<name>.yaml`, and a reopen reads that first and the older file when the new one is
//! not there. The older file is never moved and never rewritten: a Save over it writes the new
//! path and leaves the old bytes as they were. The panel-tile window, which belongs to panels an
//! agent wrote, does not take Brightfield's own file for one.

use std::path::{Path, PathBuf};

use brightfield_protocol::layout::Flow;
use brightfield_shell::design::Mode;
use brightfield_shell::window::{Boot, MeridianApp};

const NAME: &str = "california_housing_sample";

/// What the earlier build's chart held beyond what the generator writes.
const NOTE: &str = "# kept by an earlier build";

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bf-older-panels-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp directory for the fixture");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A Protocol folder as the earlier build left it: the manifest and its model beside the data
/// file, and the chart under `panels/`, with a comment in it the generator never writes.
struct Older {
    folder: PathBuf,
    panel: PathBuf,
    _root: TempDir,
}

impl Older {
    fn new(name: &str) -> Self {
        let root = TempDir::new(name);
        let folder = root.0.join("data");
        std::fs::create_dir_all(&folder).expect("the data file's folder");
        let csv = folder.join(format!("{NAME}.csv"));
        std::fs::copy(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests/data/california_housing_sample.csv"),
            &csv,
        )
        .expect("the housing sample copies");
        let opened = brightfield_shell::data_file::open(csv.to_str().expect("utf-8"))
            .expect("the CSV opens");
        opened
            .protocol
            .save_to(&folder)
            .expect("the Protocol saves");
        let generated = std::fs::read_to_string(opened.spec_file.as_ref().expect("a spec"))
            .expect("the generated spec reads");
        let panel = folder.join("panels").join(format!("{NAME}.yaml"));
        std::fs::create_dir_all(panel.parent().expect("a parent")).expect("panels/");
        std::fs::write(&panel, format!("{NOTE}\n{generated}")).expect("the older chart writes");
        Self {
            folder,
            panel,
            _root: root,
        }
    }

    fn dashboard(&self) -> PathBuf {
        brightfield_model::panel_capture::dashboard_file(&self.folder, NAME)
    }

    fn open(&self) -> (MeridianApp, egui::Context) {
        let manifest = self.folder.join("arcform.yaml");
        let boot = Boot::open(manifest.to_str().expect("utf-8"), Flow::Vertical, None)
            .unwrap_or_else(|e| panic!("reopen {}: {e}", manifest.display()));
        let mut app = MeridianApp::headless(boot, Mode::Light);
        let ctx = egui::Context::default();
        settle(&mut app, &ctx);
        (app, ctx)
    }
}

fn frame(app: &mut MeridianApp, ctx: &egui::Context, time: f64, events: Vec<egui::Event>) {
    let modifiers = events
        .iter()
        .find_map(|e| match e {
            egui::Event::Key { modifiers, .. } => Some(*modifiers),
            _ => None,
        })
        .unwrap_or_default();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 820.0),
        )),
        time: Some(time),
        modifiers,
        events,
        ..Default::default()
    };
    let _ = ctx.run_ui(raw, |ui| app.draw(ui));
}

fn settle(app: &mut MeridianApp, ctx: &egui::Context) {
    for i in 0..4 {
        frame(app, ctx, f64::from(i), Vec::new());
    }
}

/// Edit the document, so a Save has something to keep, then press Cmd+S.
fn edit_and_save(app: &mut MeridianApp, ctx: &egui::Context) {
    app.chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("house_age > 28".to_owned()),
            order: None,
        });
    settle(app, ctx);
    let command = egui::Modifiers {
        command: true,
        ..Default::default()
    };
    frame(
        app,
        ctx,
        10.0,
        vec![egui::Event::Key {
            key: egui::Key::S,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: command,
        }],
    );
    settle(app, ctx);
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

#[test]
fn a_protocol_saved_into_panels_reopens_on_its_saved_dashboard() {
    let older = Older::new("reopens");
    assert!(!older.dashboard().exists(), "no dashboards/ file is there");

    let (app, _ctx) = older.open();

    assert_eq!(
        app.chart_doc().spec_path.as_deref(),
        Some(absolute(&older.panel).as_path()),
        "the document reads the chart the earlier build saved"
    );
}

#[test]
fn a_protocol_saved_into_panels_is_not_opened_as_tiles() {
    let older = Older::new("tiles");

    assert!(
        !brightfield_shell::protocol_panels::agent_panels_in(&older.folder),
        "Brightfield's own panel is not a panel an agent wrote"
    );
    // The tables and joins folders an earlier build wrote beside it are Brightfield's too.
    for sub in ["tables", "joins"] {
        let nested = older.folder.join("panels").join(sub);
        std::fs::create_dir_all(&nested).expect("a nested folder");
        std::fs::write(nested.join("orders.yaml"), "plot: []\n").expect("a nested chart");
    }
    assert!(!brightfield_shell::protocol_panels::agent_panels_in(
        &older.folder
    ));
}

#[test]
fn a_panel_an_agent_wrote_beside_brightfields_own_still_opens_as_tiles() {
    let older = Older::new("agent");
    std::fs::write(
        older.folder.join("panels").join("by_agent.yaml"),
        "plot: []\n",
    )
    .expect("an agent's panel");

    assert!(brightfield_shell::protocol_panels::agent_panels_in(
        &older.folder
    ));
}

#[test]
fn saving_a_protocol_that_has_an_older_panel_writes_dashboards_and_leaves_the_panel() {
    let older = Older::new("saves");
    let before = std::fs::read(&older.panel).expect("the older chart reads");
    let (mut app, ctx) = older.open();

    edit_and_save(&mut app, &ctx);

    assert!(
        older.dashboard().is_file(),
        "Save wrote {}",
        older.dashboard().display()
    );
    assert_eq!(
        std::fs::read(&older.panel).expect("the older chart is still there"),
        before,
        "the older chart is byte-identical"
    );
    let (reopened, _ctx) = older.open();
    assert_eq!(
        reopened.chart_doc().spec_path.as_deref(),
        Some(absolute(&older.dashboard()).as_path()),
        "the reopen prefers dashboards/ over panels/"
    );
}
