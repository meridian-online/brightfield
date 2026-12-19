//! **Opening a folder of two CSVs and starting a join from it**: the window opens onto the
//! model, with the ribbon's Model tab selected; a table opened from the spine shows its rows
//! with the Grid and Chart switcher above them; and the table the spine's pick offers is taken
//! with the mouse as well as with Enter.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::support::harness::{button as button_at, runner};
use brightfield_keys::ribbon::Stage;
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::{NodeView, SpineRole, SpineRowDrawn};
use brightfield_shell::ribbon::RibbonPick;
use brightfield_shell::window::{Boot, CanvasHolds, MeridianApp};

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root =
            std::env::temp_dir().join(format!("bf-multi-table-onboarding-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols", "data"] {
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
        std::env::set_var("ARCFORM_HISTORY_DIR", root.join("history"));
        std::env::set_var("ARCFORM_DB_DIR", root.join("db"));
        root
    })
}

/// A fresh folder of `world_cities.csv` and `countries.csv`, which share `country_code`. The
/// cities lead with a numeric id, as the GeoNames extract the defect was seen on does.
fn two_csv_folder(slug: &str) -> PathBuf {
    let dir = scratch().join("data").join(slug);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a two-CSV folder");
    let mut cities = String::from("geonameid,city,country_code,population\n");
    let places = [
        ("Sydney", "AU"),
        ("Melbourne", "AU"),
        ("Auckland", "NZ"),
        ("Wellington", "NZ"),
        ("Tokyo", "JP"),
        ("Osaka", "JP"),
    ];
    for i in 0..1_200_u32 {
        let (city, code) = places[i as usize % places.len()];
        cities.push_str(&format!(
            "{},{city} {i},{code},{}\n",
            2_000_000 + i * 17,
            1_000 + i * 31
        ));
    }
    std::fs::write(dir.join("world_cities.csv"), cities).expect("world_cities.csv");
    std::fs::write(
        dir.join("countries.csv"),
        concat!(
            "country_code,country_name,region\n",
            "AU,Australia,Oceania\n",
            "NZ,New Zealand,Oceania\n",
            "JP,Japan,Asia\n",
        ),
    )
    .expect("countries.csv");
    dir
}

fn key_event(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    time: f64,
}

impl Window {
    fn open_folder(dir: &Path) -> Self {
        let mut win = Self {
            app: MeridianApp::headless(Boot::empty(), Mode::Light).running_with(Some(runner())),
            ctx: egui::Context::default(),
            time: 0.0,
        };
        win.frame(Vec::new());
        win.app
            .open_path_knowing(&win.ctx, &dir.to_string_lossy(), &[]);
        let pane = win
            .app
            .model_pane_mut()
            .expect("the two-CSV folder opens into the model pane");
        pane.finish_discovery();
        win.frame(Vec::new());
        if win.app.sources_browser().is_some() {
            win.frame(vec![key_event(egui::Key::Escape)]);
            win.frame(Vec::new());
        }
        win
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.frame_after(1.0, events);
    }

    fn frame_after(&mut self, seconds: f64, events: Vec<egui::Event>) {
        self.time += seconds;
        let raw = egui::RawInput {
            time: Some(self.time),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 1200.0),
            )),
            events,
            ..Default::default()
        };
        let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
    }

    /// A press and release at `at`.
    fn click(&mut self, at: egui::Pos2) {
        self.frame(vec![
            egui::Event::PointerMoved(at),
            button_at(at, true),
            button_at(at, false),
        ]);
        self.frame(Vec::new());
        self.frame(Vec::new());
    }

    /// Two presses and releases at `at`, a few frames apart and inside the double-click delay,
    /// as a double click arrives.
    fn double_click(&mut self, at: egui::Pos2) {
        self.frame(vec![egui::Event::PointerMoved(at)]);
        self.frame_after(0.02, vec![button_at(at, true), button_at(at, false)]);
        self.frame_after(0.02, Vec::new());
        self.frame_after(0.02, Vec::new());
        self.frame_after(0.02, vec![button_at(at, true), button_at(at, false)]);
        self.frame(Vec::new());
        self.frame(Vec::new());
    }

    fn drawn_row(&self, label: &str) -> SpineRowDrawn {
        self.app
            .spine_rows()
            .iter()
            .find(|r| r.role == SpineRole::Asset && r.label == label)
            .unwrap_or_else(|| {
                panic!(
                    "no drawn asset spine row {label:?} in {:?}",
                    self.app.spine_rows()
                )
            })
            .clone()
    }

    /// Open `table` from its spine row, and let its rows settle.
    fn open_from_spine(&mut self, table: &str) {
        let row = self.drawn_row(table);
        assert!(row.control, "{table}'s row is not a control");
        self.click(row.rect.center());
        assert_eq!(self.app.model_grid_table(), Some(table));
        for _ in 0..4 {
            self.frame(Vec::new());
        }
    }

    /// Start `Join tables on a key` over the grid's table on `column`, and wait until the spine's
    /// pick has read every candidate's columns.
    fn start_join(&mut self, column: &str) {
        let spec = brightfield_shell::operation_ui::by_verb("join-tables")
            .expect("join-tables operation is registered");
        let from = brightfield_shell::operation_ui::Start::Spine { role: "other" };
        let deadline = Instant::now() + Duration::from_secs(120);
        let ctx = self.ctx.clone();
        while !self
            .app
            .start_operation_spec(&ctx, spec, from, Some(column))
        {
            let said = self.app.operation_said().unwrap_or_default().to_string();
            assert!(said.starts_with("Reading arc's description"), "{said}");
            assert!(Instant::now() < deadline, "arc never described join-tables");
            std::thread::sleep(Duration::from_millis(20));
            self.frame(Vec::new());
        }
        while self
            .app
            .spine_pick()
            .is_some_and(|p| p.candidates().iter().any(|c| c.columns.is_none()))
        {
            assert!(
                Instant::now() < deadline,
                "spine pick columns never arrived"
            );
            std::thread::sleep(Duration::from_millis(5));
            self.frame(Vec::new());
        }
        self.frame(Vec::new());
        assert!(self.app.spine_pick().is_some(), "the spine is not picking");
    }
}

#[test]
fn opening_onto_the_model_selects_the_ribbons_model_tab() {
    let win = Window::open_folder(&two_csv_folder("model_tab"));
    assert!(
        win.app.model_pane().is_some() && !win.app.is_model_behind_grid(),
        "the folder did not open onto the model"
    );
    assert_eq!(
        win.app.ribbon().selected,
        RibbonPick::Stage(Stage::Model),
        "the ribbon's tab is not Model while the canvas shows the model"
    );
}

#[test]
fn a_table_opened_from_the_spine_shows_its_rows_under_the_grid_and_chart_switcher() {
    let mut win = Window::open_folder(&two_csv_folder("grid_switcher"));
    win.open_from_spine("world_cities");
    assert!(
        matches!(
            win.app.canvas_holds(),
            CanvasHolds::View {
                view: NodeView::Grid,
                ..
            }
        ),
        "the canvas holds {:?}, not the table's grid",
        win.app.canvas_holds()
    );
    assert!(
        win.app.chart_doc().grid_drawn().is_some(),
        "the table's rows were not drawn"
    );
    let header = win
        .app
        .pane_header()
        .expect("the canvas drew the table's pane header");
    let options: Vec<&str> = header.options.iter().map(|(l, _)| l.as_str()).collect();
    assert!(
        header.switcher.is_some() && options.contains(&"Grid") && options.contains(&"Chart"),
        "no Grid and Chart switcher over the rows: {options:?}"
    );

    // The switcher's Chart puts the table's chart on the canvas, with the switcher still above
    // it, and its Grid brings the rows back.
    win.click(option_at(&win, "Chart"));
    assert!(
        matches!(win.app.canvas_holds(), CanvasHolds::Dashboard { .. }),
        "Chart did not open the table's chart: {:?}",
        win.app.canvas_holds()
    );
    win.click(option_at(&win, "Grid"));
    assert!(
        matches!(
            win.app.canvas_holds(),
            CanvasHolds::View {
                view: NodeView::Grid,
                ..
            }
        ),
        "Grid did not bring the rows back: {:?}",
        win.app.canvas_holds()
    );
    assert_eq!(win.app.model_grid_table(), Some("world_cities"));
}

/// Where the pane header's switcher drew its option `label`.
fn option_at(win: &Window, label: &str) -> egui::Pos2 {
    let header = win
        .app
        .pane_header()
        .expect("the canvas drew a pane header");
    header
        .options
        .iter()
        .find(|(l, _)| l == label)
        .map(|(_, rect)| rect.center())
        .unwrap_or_else(|| panic!("the switcher drew no {label}: {:?}", header.options))
}

#[test]
fn a_click_on_the_table_under_the_pick_takes_it() {
    let mut win = Window::open_folder(&two_csv_folder("pick_click"));
    win.open_from_spine("world_cities");
    win.start_join("country_code");
    let cursor = win
        .app
        .spine_pick()
        .and_then(|p| p.under_cursor())
        .map(|c| c.table.clone());
    assert_eq!(cursor.as_deref(), Some("countries"));
    let row = win.drawn_row("countries");
    assert!(row.control, "the offered table does not answer a click");
    win.click(row.rect.center());
    assert!(
        win.app.spine_pick().is_none(),
        "the click left the pick open: {:?}",
        win.app.operation_said()
    );
    assert!(win.app.making().is_some(), "{:?}", win.app.operation_said());
}

#[test]
fn a_double_click_on_an_offered_table_takes_it() {
    let mut win = Window::open_folder(&two_csv_folder("pick_double_click"));
    win.open_from_spine("world_cities");
    win.start_join("country_code");
    let row = win.drawn_row("countries");
    win.double_click(row.rect.center());
    assert!(
        win.app.spine_pick().is_none(),
        "the double click left the pick open: {:?}",
        win.app.operation_said()
    );
    assert!(win.app.making().is_some(), "{:?}", win.app.operation_said());
    // The second press is the double click's, not a click that opens the taken table's rows.
    assert_eq!(win.app.model_grid_table(), Some("world_cities"));
}
