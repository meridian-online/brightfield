//! **A generated dashboard composes its hero and nothing else.**
//!
//! No surface draws a generated dashboard's column tiles: the grid draws
//! rows, and the Columns tab draws each column from its profile. So a table
//! opens with its hero composed and its tiles skipped, however wide it is,
//! and [`ChartDoc::composed_plots`] is the count that says so
//! (`a_wide_table_composes_its_hero_alone_in_the_grid_the_chart_and_the_split`).
//! An authored dashboard still composes each of its plots, since each is
//! drawn; a saved version on show is drawn in the hero pane at the same
//! layout, so it composes its hero alone
//! (`an_authored_dashboard_composes_every_plot_and_a_shown_version_its_hero`).
//!
//! No GPU: `MeridianApp::headless` reserves the same boxes and paints no
//! pixels.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::support::harness::{button, housing};
use brightfield_protocol::layout::Flow;
use brightfield_shell::app::ChartDoc;
use brightfield_shell::design::Mode;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_workbench::arrangement::INSPECTOR_RAIL;

const SCREEN: egui::Rect = egui::Rect {
    min: egui::Pos2::ZERO,
    max: egui::pos2(1440.0, 900.0),
};

fn hermetic_home() {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-hero-only-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols"] {
            std::fs::create_dir_all(root.join(sub)).expect("scratch subdir");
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
    });
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bf-hero-only-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A CSV of `cols` numeric columns and 40 rows, each column given a tile.
fn write_wide_csv(dir: &Path, cols: usize) -> PathBuf {
    use std::fmt::Write as _;
    let csv = dir.join(format!("wide_{cols}.csv"));
    let mut text = String::new();
    for c in 0..cols {
        if c > 0 {
            text.push(',');
        }
        let _ = write!(text, "col_{c:03}");
    }
    text.push('\n');
    for r in 0..40usize {
        for c in 0..cols {
            if c > 0 {
                text.push(',');
            }
            let _ = write!(text, "{}", ((r + c * 3) % 25) + 1);
        }
        text.push('\n');
    }
    std::fs::write(&csv, text).expect("wide csv writes");
    csv
}

struct Live {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
}

impl Live {
    fn new(boot: Boot, screen: egui::Rect) -> Self {
        hermetic_home();
        let mut live = Self {
            app: MeridianApp::headless(boot, Mode::Light),
            ctx: egui::Context::default(),
            screen,
        };
        live.settle();
        live
    }

    fn open_path(path: &Path) -> Self {
        hermetic_home();
        let chosen = path.to_str().expect("utf-8 path");
        let boot =
            Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
        Self::new(boot, SCREEN)
    }

    /// From the grid a table opens on to its chart, the hero at the canvas's
    /// full width over a few rows, with the inspector rail collapsed.
    fn show_chart(&mut self) {
        self.app.open_queue().ask_verb("show-chart");
        if !self.app.rail_is_collapsed(INSPECTOR_RAIL) {
            self.app.open_queue().ask_verb("toggle-inspector-rail");
        }
        self.settle();
    }

    /// From the chart to the split, the hero beside the grid.
    fn split(&mut self) {
        self.app.open_queue().ask_verb("split-canvas");
        self.settle();
        assert!(self.app.split_partner().is_some(), "Split did not open");
    }

    fn settle(&mut self) {
        for _ in 0..8 {
            let raw = egui::RawInput {
                screen_rect: Some(self.screen),
                ..Default::default()
            };
            let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        }
    }

    /// One frame with `events`.
    fn events(&mut self, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            events,
            ..Default::default()
        };
        let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
    }

    fn click(&mut self, at: egui::Pos2) {
        for events in [
            vec![egui::Event::PointerMoved(at)],
            vec![egui::Event::PointerMoved(at), button(at, true)],
            vec![egui::Event::PointerMoved(at), button(at, false)],
        ] {
            let raw = egui::RawInput {
                screen_rect: Some(self.screen),
                events,
                ..Default::default()
            };
            let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        }
        self.settle();
    }

    fn doc(&self) -> &ChartDoc {
        self.app.chart_doc()
    }
}

#[test]
fn a_wide_table_composes_its_hero_alone_in_the_grid_the_chart_and_the_split() {
    let dir = TempDir::new("wide-300");
    let csv = write_wide_csv(&dir.0, 300);
    let mut live = Live::open_path(&csv);

    assert_eq!(
        live.doc().tile_columns().len(),
        300,
        "every column of the wide table earned a tile"
    );
    assert_eq!(
        live.doc().composed_plots(),
        1,
        "the grid a wide table opens on composed more than its hero"
    );

    live.show_chart();
    assert!(live.app.split_partner().is_none(), "Chart opened the split");
    assert_eq!(
        live.doc().composed_plots(),
        1,
        "the chart of a wide table composed more than its hero"
    );

    live.split();
    assert_eq!(
        live.doc().composed_plots(),
        1,
        "the split dashboard over a wide table composed more than its hero"
    );
}

#[test]
fn a_narrow_table_composes_its_hero_alone_too() {
    let mut live = Live::open_path(&housing());
    let tiles = live.doc().tile_columns().len();
    assert!(tiles > 1, "the housing sample earns a tile per column");
    assert_eq!(live.doc().composed_plots(), 1);

    live.show_chart();
    assert_eq!(
        live.doc().composed_plots(),
        1,
        "the chart over {tiles} tiles composed more than its hero"
    );

    live.split();
    assert_eq!(
        live.doc().composed_plots(),
        1,
        "the split dashboard over {tiles} tiles composed more than its hero"
    );
}

#[test]
fn an_authored_dashboard_composes_every_plot_and_a_shown_version_its_hero() {
    use brightfield_protocol::chart_history::LocalHistory;
    use brightfield_protocol::HistoryStore;
    use brightfield_workbench::arrangement::LEDGER_RAIL;
    use std::fmt::Write as _;

    hermetic_home();
    let dir = TempDir::new("authored-versioned");

    // An authored dashboard of 26 plots: no generated tile grid.
    let authored_path = dir.0.join("authored_26.yaml");
    let cols = [
        "longitude",
        "latitude",
        "house_age",
        "avg_rooms",
        "avg_bedrooms",
        "population",
        "median_income",
        "median_house_value",
    ];
    let mut yaml = format!(
        "data:\n  housing:\n    file: \"{}\"\nvconcat:\n",
        housing().display()
    );
    for row in 0..5 {
        yaml.push_str("  - hconcat:\n");
        let count = if row < 4 { 5 } else { 6 };
        for col in 0..count {
            let field = cols[(row * 5 + col) % cols.len()];
            let _ = writeln!(
                yaml,
                "      - plot:\n          - mark: rectY\n            data: {{ from: housing }}\n            x: {{ bin: {field} }}\n            y: {{ count: }}\n        width: 240\n        height: 180"
            );
        }
    }
    std::fs::write(&authored_path, yaml).expect("authored spec writes");
    let authored_boot =
        Boot::open(&authored_path.to_string_lossy(), Flow::Vertical, None).expect("authored opens");
    let authored = Live::new(
        authored_boot,
        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1400.0)),
    );
    assert!(authored.doc().tile_columns().is_empty());
    assert_eq!(authored.doc().composed.plots.len(), 26);
    assert_eq!(authored.doc().composed_plots(), 26);

    // A saved version on show over a generated dashboard of 26 tiles.
    let folder = dir.0.join("wide-versions");
    std::fs::create_dir_all(&folder).expect("wide folder");
    let wide_csv = write_wide_csv(&folder, 26);
    let history_root = dir.0.join(".arcform").join("history");
    let wide_boot = Boot::data_file(&wide_csv.to_string_lossy()).expect("wide data opens");
    hermetic_home();
    let mut versioned = Live {
        app: MeridianApp::headless(wide_boot, Mode::Light)
            .keeping_history(Some(HistoryStore::At(history_root.clone()))),
        ctx: egui::Context::default(),
        screen: SCREEN,
    };
    versioned.settle();
    versioned.show_chart();
    assert_eq!(
        versioned.doc().composed_plots(),
        1,
        "before a version is shown the generated dashboard composes its hero alone"
    );

    let manifest = versioned
        .app
        .save_protocol(&versioned.ctx)
        .expect("protocol saves")
        .expect("manifest path");
    let chart_file = manifest
        .parent()
        .expect("protocol folder")
        .join("dashboards")
        .join("wide_26.yaml");
    let saved_yaml = std::fs::read_to_string(&chart_file).expect("saved dashboard reads");
    let previous_yaml = saved_yaml.replacen("col_000", "col_000 prior", 1);
    LocalHistory::at_root(&history_root)
        .record_checkpoint_for_file(&chart_file, &previous_yaml)
        .expect("version records");
    versioned.app.chart_doc_mut().versions_mut().invalidate();

    crate::support::harness::open_console_tab(
        &mut versioned,
        crate::support::harness::ConsoleTab::Versions,
        |w| &w.app,
        |w, e| w.events(e),
    );
    let versions_panel = versioned
        .app
        .region_rect(LEDGER_RAIL)
        .expect("ledger rail rect")
        .center();
    versioned.click(versions_panel);
    assert!(versioned.app.chart_doc_mut().move_version_cursor(true));
    // The page the version's first `present` composed, before any frame
    // reflows it.
    assert!(versioned.doc().shown_version().is_some());
    assert_eq!(
        versioned.doc().composed_plots(),
        1,
        "the version's first present composed its tiles as well as its hero"
    );
    versioned.settle();
    assert!(
        versioned.doc().shown_version().is_some(),
        "Versions focus should keep the version on show across frames"
    );
    assert_eq!(versioned.doc().composed.plots.len(), 26);
    assert_eq!(
        versioned.doc().composed_plots(),
        1,
        "a version on show is drawn in the hero pane, its tiles past the pane's edge, \
         so it composes its hero alone"
    );
}

/// **A generated dashboard opens at the window its hero and the grid pane
/// beside it need**, 1691 by 936 for the housing sample, and **the window does
/// not grow with the tile count**: two tables whose tile counts differ open at
/// one size, since no tile is drawn.
///
/// The size counts the frame's gaps with the panes: the gap the canvas and
/// each rail leave round their sheets, across and down, and the gap between
/// the canvas's two panes.
#[test]
fn the_window_a_data_file_opens_at_does_not_grow_with_the_tile_count() {
    hermetic_home();
    let housing_boot = Boot::data_file(&housing().to_string_lossy()).expect("housing opens");
    assert_eq!(
        housing_boot.window_size(),
        (1691.0, 936.0),
        "the housing sample opens at the window its hero and grid pane need"
    );

    let (few, many) = (TempDir::new("few-tiles"), TempDir::new("many-tiles"));
    let few = Boot::data_file(&write_wide_csv(&few.0, 4).to_string_lossy()).expect("few opens");
    let many = Boot::data_file(&write_wide_csv(&many.0, 30).to_string_lossy()).expect("many opens");
    assert_ne!(
        few.stacked_tiles, many.stacked_tiles,
        "the two tables earn the same tile count, so equal windows say nothing"
    );
    assert_eq!(few.window_size(), many.window_size());
    assert_eq!(few.window_size().0, housing_boot.window_size().0);
}

/// **A shown version with more plots than the table has tiles still composes
/// its hero alone.** A version saved before a column was dropped holds a tile
/// the table no longer has; the placements are counted on the page's own
/// plots, so the plot past the table's tiles is skipped with the rest rather
/// than composed at full size past the pane's edge.
#[test]
fn a_shown_version_with_a_plot_the_table_lacks_composes_its_hero_alone() {
    use brightfield_protocol::chart_history::LocalHistory;
    use brightfield_protocol::HistoryStore;
    use brightfield_workbench::arrangement::LEDGER_RAIL;

    hermetic_home();
    let dir = TempDir::new("version-more-plots");
    let folder = dir.0.join("wide-versions");
    std::fs::create_dir_all(&folder).expect("wide folder");
    let wide_csv = write_wide_csv(&folder, 12);
    let history_root = dir.0.join(".arcform").join("history");
    let wide_boot = Boot::data_file(&wide_csv.to_string_lossy()).expect("wide data opens");
    let mut versioned = Live {
        app: MeridianApp::headless(wide_boot, Mode::Light)
            .keeping_history(Some(HistoryStore::At(history_root.clone()))),
        ctx: egui::Context::default(),
        screen: SCREEN,
    };
    versioned.settle();
    versioned.show_chart();
    let tiles = versioned.doc().tile_columns().len();
    assert_eq!(versioned.doc().composed.plots.len(), tiles);

    let manifest = versioned
        .app
        .save_protocol(&versioned.ctx)
        .expect("protocol saves")
        .expect("manifest path");
    let chart_file = manifest
        .parent()
        .expect("protocol folder")
        .join("dashboards")
        .join("wide_12.yaml");
    let saved_yaml = std::fs::read_to_string(&chart_file).expect("saved dashboard reads");
    // The column of tiles is the page's last item, and its last tile the
    // file's last item at this depth: a copy of it is one plot more.
    let last_tile = saved_yaml
        .rfind("\n    - ")
        .expect("fixture check: the saved dashboard lists its tiles");
    let mut previous_yaml = saved_yaml.clone();
    if !previous_yaml.ends_with('\n') {
        previous_yaml.push('\n');
    }
    previous_yaml.push_str(saved_yaml[last_tile + 1..].trim_end_matches('\n'));
    previous_yaml.push('\n');
    LocalHistory::at_root(&history_root)
        .record_checkpoint_for_file(&chart_file, &previous_yaml)
        .expect("version records");
    versioned.app.chart_doc_mut().versions_mut().invalidate();

    crate::support::harness::open_console_tab(
        &mut versioned,
        crate::support::harness::ConsoleTab::Versions,
        |w| &w.app,
        |w, e| w.events(e),
    );
    let versions_panel = versioned
        .app
        .region_rect(LEDGER_RAIL)
        .expect("ledger rail rect")
        .center();
    versioned.click(versions_panel);
    assert!(versioned.app.chart_doc_mut().move_version_cursor(true));
    versioned.settle();
    assert!(versioned.doc().shown_version().is_some());
    assert_eq!(
        versioned.doc().composed.plots.len(),
        tiles + 1,
        "fixture check: the version on show holds one plot more than the table has tiles"
    );
    assert_eq!(
        versioned.doc().composed_plots(),
        1,
        "the version's plot past the table's tiles was composed beside its hero"
    );
}
