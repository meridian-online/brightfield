//! Layering marks from a second table onto a chart from the shelf: adding a
//! layer via the shelf's table picker, editing each layer's own table columns
//! and mark kind independently, removing and undoing layers, saving without
//! injected paths, gaining an edge from the second table in the Protocol graph,
//! and reopening with every layer live.

use std::path::{Path, PathBuf};

use brightfield_protocol::Flow;
use brightfield_shell::app::CHART;
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::OUTLINE;
use brightfield_shell::shelf::Binding;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_workbench::channel::ShelfChannel;
use brightfield_workbench::PaneKey;

use crate::support::harness::{button, key_down};

struct MultiTableFixture {
    dir: PathBuf,
    csv: PathBuf,
}

impl MultiTableFixture {
    /// A Protocol folder with three tabular assets in its manifest and a
    /// DuckDB database holding `stores` and `benchmarks` (plus an optional
    /// unrun `pending_table` or geometry table `regions`).
    fn create(stem: &str, with_regions: bool, with_unrun: bool) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "bf-second-table-layer-{}-{stem}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("models")).expect("models dir");

        let csv = dir.join("stores.csv");
        std::fs::write(
            &csv,
            "month,revenue,store_name\n1,120.5,North\n3,145.0,South\n6,160.2,West\n12,180.0,East\n",
        )
        .expect("stores csv");

        // Let Brightfield write its canonical first-step manifest and load model,
        // then append a SQL step (`benchmarks`) and optional unrun step so the
        // folder opens as a real multi-table Protocol both on open and on
        // `adopt_saved_protocol`.
        let seed_boot = Boot::data_file(csv.to_str().expect("utf-8")).expect("seed boot");
        let source = seed_boot.protocol.source.expect("one-step source");
        source.save_to(&dir).expect("save_to");

        std::fs::write(
            dir.join("models/benchmarks.sql"),
            "CREATE OR REPLACE TABLE \"benchmarks\" AS\nSELECT month AS period, revenue + 10.0 AS goal, store_name AS tier FROM \"stores\"\n",
        )
        .expect("benchmarks sql");

        let mut manifest =
            std::fs::read_to_string(dir.join("arcform.yaml")).expect("read manifest");
        manifest = manifest.replacen("steps:\n", "db: local.duckdb\nsteps:\n", 1);
        manifest.push_str(
            "  - name: benchmarks\n    sql: models/benchmarks.sql\n    depends_on:\n      - stores\n",
        );

        let conn = duckdb::Connection::open(dir.join("local.duckdb")).expect("duckdb");
        conn.execute_batch(
            "CREATE TABLE stores (month INTEGER, revenue DOUBLE, store_name VARCHAR);\n\
             INSERT INTO stores VALUES (1, 120.5, 'North'), (3, 145.0, 'South'), (6, 160.2, 'West'), (12, 180.0, 'East');\n\
             CREATE TABLE benchmarks (period INTEGER, goal DOUBLE, tier VARCHAR);\n\
             INSERT INTO benchmarks VALUES (1, 130.0, 'A'), (3, 150.0, 'A'), (6, 155.0, 'B'), (12, 175.0, 'B');",
        )
        .expect("populate duckdb");

        if with_regions {
            std::fs::write(
                dir.join("models/regions.sql"),
                "CREATE OR REPLACE TABLE \"regions\" AS\nSELECT month AS rx, revenue AS ry FROM \"stores\"\n",
            )
            .expect("regions sql");
            manifest.push_str(
                "  - name: regions\n    sql: models/regions.sql\n    depends_on:\n      - stores\n",
            );
            conn.execute_batch(
                "CREATE TABLE regions AS SELECT 1 AS rx, 100.0 AS ry, 'r1' AS region_name;",
            )
            .expect("regions table");
        }

        if with_unrun {
            std::fs::write(
                dir.join("models/future_targets.sql"),
                "CREATE OR REPLACE TABLE \"future_targets\" AS\nSELECT month AS p, revenue AS g FROM \"stores\"\n",
            )
            .expect("future_targets sql");
            manifest.push_str(
                "  - name: future_targets\n    sql: models/future_targets.sql\n    depends_on:\n      - stores\n",
            );
        }

        std::fs::write(dir.join("arcform.yaml"), manifest).expect("manifest");
        Self { dir, csv }
    }

    fn write_chart(&self, name: &str, yaml: &str) {
        let dir = self.dir.join("charts");
        std::fs::create_dir_all(&dir).expect("charts dir");
        std::fs::write(dir.join(format!("{name}.yaml")), yaml).expect("chart yaml");
    }
}

impl Drop for MultiTableFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
}

impl Window {
    fn open_data(path: &Path) -> Self {
        let boot = Boot::data_file(path.to_str().expect("utf-8")).expect("data_file opens");
        let mut win = Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0)),
        };
        win.settle();
        win
    }

    fn open_protocol(manifest: &Path) -> Self {
        let boot = Boot::open(manifest.to_str().expect("utf-8"), Flow::default(), None)
            .expect("saved protocol opens");
        let mut win = Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0)),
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
        for _ in 0..4 {
            self.run(Vec::new());
        }
    }

    fn click(&mut self, pos: egui::Pos2) {
        self.run(vec![
            egui::Event::PointerMoved(pos),
            button(pos, true),
            button(pos, false),
        ]);
        self.settle();
    }

    fn press(&mut self, key: egui::Key) {
        self.run(vec![key_down(key)]);
        self.settle();
    }

    fn table_id(&self, label: &str) -> String {
        self.app
            .protocol_model()
            .tables()
            .into_iter()
            .find(|(_, l, _)| l.eq_ignore_ascii_case(label))
            .map(|(id, _, _)| id)
            .unwrap_or_else(|| panic!("no table named {label}"))
    }
}

#[test]
fn a_one_table_protocol_offers_its_own_table_for_a_layer() {
    let dir = std::env::temp_dir().join(format!("bf-single-layer-strip-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dir");
    let csv = dir.join("solo.csv");
    std::fs::write(&csv, "price,beds\n10,1\n20,2\n30,4\n").expect("csv");

    let mut win = Window::open_data(&csv);
    win.app.open_queue().ask_verb("show-chart");
    win.settle();
    assert!(win.app.shelf_drawn().is_some(), "shelf band draws");
    let add = win
        .app
        .shelf_layer_strip_drawn()
        .and_then(|strip| strip.add_layer)
        .expect("+ Add layer is drawn over the Protocol's one table");
    win.click(add.center());
    let choices = win.app.add_layer_choices().expect("the sheet opened");
    assert_eq!(choices.len(), 1, "{choices:?}");
    assert!(
        choices[0].starts_with("solo \u{b7} on this chart"),
        "{choices:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn add_layer_from_second_table_edit_per_layer_save_and_gain_graph_edge() {
    let fx = MultiTableFixture::create("full_flow", false, false);
    let mut win = Window::open_data(&fx.csv);

    let stores_id = win.table_id("stores");
    let benchmarks_id = win.table_id("benchmarks");

    // Start a new draft chart over `stores` and pick the first chart suggestion.
    assert!(win.app.open_draft(&win.ctx, &stores_id), "open draft");
    win.settle();
    let chart_cell = win
        .app
        .four_square_specs()
        .expect("four square")
        .iter()
        .position(|s| s.as_deref().is_some_and(|y| !y.contains("vconcat:")))
        .expect("a chart suggestion");
    assert!(
        win.app.pick_suggestion(&win.ctx, chart_cell),
        "pick suggestion"
    );
    win.settle();

    let strip = win
        .app
        .shelf_layer_strip_drawn()
        .expect("layer strip drawn")
        .clone();
    let add_rect = strip.add_layer.expect("+ Add layer button drawn");
    assert_eq!(win.app.shelf_layers().len(), 1);

    // Click `+ Add layer`: opens the Add layer modal listing the chart's own
    // table first and the other after it.
    win.click(add_rect.center());
    assert_eq!(win.app.open_overlay(), Some("add-layer"));
    let choices = win.app.add_layer_choices().expect("add-layer choices");
    assert_eq!(choices.len(), 2, "every table is offered: {choices:?}");
    assert!(
        choices[0].starts_with("stores \u{b7} on this chart")
            && choices[1].starts_with("benchmarks"),
        "the chart's own table leads: {choices:?}"
    );

    // Step to the second and confirm with Enter -> adds a layer from `benchmarks` and activates layer 1.
    win.press(egui::Key::ArrowDown);
    win.press(egui::Key::Enter);
    assert_eq!(win.app.open_overlay(), None);
    let layers = win.app.shelf_layers();
    assert_eq!(layers.len(), 2, "two editable layers: {layers:?}");
    assert_eq!(layers[1].0.as_deref(), Some("benchmarks"));
    assert_eq!(win.app.shelf_active_layer(), 1);
    let strip_after = win
        .app
        .shelf_layer_strip_drawn()
        .expect("layer strip stays drawn with two layers");
    assert_eq!(strip_after.layers.len(), 2);
    assert!(
        strip_after.add_layer.is_some(),
        "+ Add layer stays, as any table can be drawn again"
    );

    // Clicking the x cell on layer 1 opens `benchmarks`'s columns, NOT `stores`'s.
    let x_cell = win.app.shelf_drawn().expect("shelf band").cells[ShelfChannel::X.index()];
    win.click(x_cell.center());
    let list = win
        .app
        .protocol_model()
        .column_list()
        .expect("column list open");
    let col_names = list.display();
    assert!(
        col_names.contains(&"period") && col_names.contains(&"goal"),
        "layer 1 must list benchmarks columns: {col_names:?}"
    );
    assert!(
        !col_names.contains(&"revenue") && !col_names.contains(&"store_name"),
        "layer 1 must not mix stores columns into benchmarks mark: {col_names:?}"
    );

    // Bind `period` on x and `goal` on y for layer 1.
    let band_before_l0 = {
        win.app.select_shelf_layer(0);
        win.settle();
        win.app.shelf_band().expect("band").channels().clone()
    };
    win.app.select_shelf_layer(1);
    win.settle();

    // Bind via UI clicks on x and y cells. When a channel is unset, the list
    // opens with no row highlighted, so ArrowDown lands on row 0 (`period`).
    let x_cell = win.app.shelf_drawn().expect("band").cells[ShelfChannel::X.index()];
    win.click(x_cell.center());
    win.press(egui::Key::ArrowDown);
    win.press(egui::Key::Enter);
    assert_eq!(
        win.app.shelf_band().expect("band").channels().x,
        Binding::Column("period".to_string())
    );

    let y_cell = win.app.shelf_drawn().expect("band").cells[ShelfChannel::Y.index()];
    win.click(y_cell.center());
    // Row 0 is `period`, row 1 is `goal`.
    win.press(egui::Key::ArrowDown);
    win.press(egui::Key::ArrowDown);
    win.press(egui::Key::Enter);
    assert_eq!(
        win.app.shelf_band().expect("band").channels().y,
        Binding::Column("goal".to_string())
    );

    // Layer 0 stayed completely untouched.
    win.app.select_shelf_layer(0);
    win.settle();
    assert_eq!(
        win.app.shelf_band().expect("band").channels(),
        &band_before_l0,
        "editing layer 1 must leave layer 0's bindings untouched"
    );

    // An opacity kept on layer 1's mark cell is layer 1's alone, and `u` takes
    // it back.
    let opacities = |win: &Window| -> Vec<bool> {
        let doc = win.app.chart_doc();
        let spec = doc.live_spec().expect("live spec");
        brightfield_spec::edit::plot_at_path(spec, &doc.composed.plots[0].path)
            .expect("hero plot")
            .items
            .iter()
            .filter_map(|item| match item {
                brightfield_spec::ast::Component::Mark(m) => {
                    Some(m.options.contains_key("opacity"))
                }
                _ => None,
            })
            .collect()
    };
    win.app.select_shelf_layer(1);
    win.settle();
    let mark_cell = win.app.shelf_drawn().expect("band").cells[ShelfChannel::Mark.index()];
    win.click(mark_cell.center());
    win.press(egui::Key::Tab);
    win.press(egui::Key::ArrowDown);
    win.press(egui::Key::Enter);
    win.run(vec![egui::Event::Text("0.5".to_string())]);
    win.press(egui::Key::Enter);
    let after = opacities(&win);
    assert_eq!(after.last(), Some(&true), "layer 1's mark takes it");
    assert_eq!(
        after.iter().filter(|set| **set).count(),
        1,
        "layer 0's marks do not: {after:?}"
    );
    win.run(vec![
        crate::support::harness::key_down(egui::Key::U),
        egui::Event::Text("u".to_string()),
    ]);
    win.settle();
    assert!(opacities(&win).iter().all(|set| !set), "u takes it back");
    win.press(egui::Key::Escape);
    win.app.select_shelf_layer(0);
    win.settle();

    // Save the draft chart -> writes `charts/<name>.yaml` reading both tables by
    // name (no absolute data paths), and the chart node gains edges from BOTH
    // `stores` and `benchmarks` in the Protocol graph!
    let saved_path = win
        .app
        .save_draft(&win.ctx)
        .expect("save_draft returns Some")
        .expect("save_draft succeeds");
    win.settle();

    let yaml = std::fs::read_to_string(&saved_path).expect("read saved chart yaml");
    assert!(
        yaml.contains("from: stores"),
        "saved yaml reads stores:\n{yaml}"
    );
    assert!(
        yaml.contains("from: benchmarks"),
        "saved yaml reads benchmarks:\n{yaml}"
    );
    assert!(
        !yaml.contains(".parquet") && !yaml.contains("stores.csv"),
        "saved yaml must not embed absolute or injected file paths:\n{yaml}"
    );

    let chart_stem = saved_path
        .file_stem()
        .expect("stem")
        .to_string_lossy()
        .into_owned();
    let proto = win.app.protocol_model().protocol.clone();
    let chart_node = format!("chart.{proto}.{chart_stem}");

    let tables_read = win.app.protocol_model().tables_read_by(&chart_node);
    assert!(
        tables_read.contains(&&stores_id) && tables_read.contains(&&benchmarks_id),
        "chart node must have edges from both stores and benchmarks, got: {tables_read:?}"
    );
    assert!(
        win.app
            .protocol_model()
            .charts_reading(&benchmarks_id)
            .contains(&chart_node),
        "benchmarks' charts_reading must include the layered chart"
    );

    // The reopened chart holds both layers live and editable on the shelf.
    assert_eq!(win.app.shelf_layers().len(), 2);
}

#[test]
fn editing_a_saved_chart_to_add_a_second_table_layer_updates_graph_edges_on_save() {
    let fx = MultiTableFixture::create("saved_chart_edge", false, false);
    fx.write_chart(
        "rev",
        "plot:\n  - mark: dot\n    data: { from: stores }\n    x: month\n    y: revenue\nwidth: 480\nheight: 300\n",
    );

    let mut win = Window::open_data(&fx.csv);
    let stores_id = win.table_id("stores");
    let benchmarks_id = win.table_id("benchmarks");
    let proto = win.app.protocol_model().protocol.clone();
    let chart_node = format!("chart.{proto}.rev");

    // Before adding a layer: only `stores` feeds `chart.layered_demo.rev`.
    assert_eq!(
        win.app.protocol_model().tables_read_by(&chart_node),
        vec![&stores_id]
    );

    // Focus `stores`'s Grid so `show-chart` asks Which chart (`stores · dashboard`
    // vs `rev · chart`), then pick `rev`.
    win.app.open_queue().ask_verb("show-grid");
    win.settle();
    win.app.open_queue().ask_verb("show-chart");
    win.settle();
    assert_eq!(win.app.open_overlay(), Some("which-chart"));
    let choices = win.app.which_chart_choices().expect("which-chart choices");
    let rev_row = choices
        .iter()
        .position(|c| c.starts_with("rev "))
        .unwrap_or_else(|| panic!("no rev choice in {choices:?}"));
    for _ in 0..rev_row {
        win.press(egui::Key::ArrowDown);
    }
    win.press(egui::Key::Enter);
    assert_eq!(win.app.open_overlay(), None);
    let _ = win.app.focus_pane(PaneKey::new(CHART));
    win.settle();
    assert_eq!(win.app.shelf_layers().len(), 1);

    // Add a layer from `benchmarks`.
    assert!(
        win.app.add_layer_from_table(&win.ctx, &benchmarks_id),
        "add layer from benchmarks"
    );
    win.settle();
    assert_eq!(win.app.shelf_layers().len(), 2);

    // Save the saved chart -> file gains `from: benchmarks`, graph gains edge from `benchmarks`!
    win.app
        .save_protocol(&win.ctx)
        .expect("save_protocol returns Some")
        .expect("save_protocol succeeds");
    win.settle();

    let yaml = std::fs::read_to_string(fx.dir.join("charts/rev.yaml")).expect("read rev.yaml");
    assert!(
        yaml.contains("from: benchmarks"),
        "rev.yaml now contains benchmarks layer:\n{yaml}"
    );
    let tables_after = win.app.protocol_model().tables_read_by(&chart_node);
    assert!(
        tables_after.contains(&&stores_id) && tables_after.contains(&&benchmarks_id),
        "saved chart node must gain edge from benchmarks after Save, got: {tables_after:?}"
    );
}

/// A column put on a channel from the Outline is the held table's, so it goes on
/// a layer that reads that table, whichever layer the shelf is on, and is
/// refused where the only layer left reads another.
#[test]
fn a_column_from_the_outline_goes_only_on_a_layer_that_reads_its_table() {
    let fx = MultiTableFixture::create("outline_put", false, false);
    let mut win = Window::open_data(&fx.csv);
    let stores_id = win.table_id("stores");
    let benchmarks_id = win.table_id("benchmarks");
    assert!(win.app.open_draft(&win.ctx, &stores_id));
    win.settle();
    let chart_cell = win
        .app
        .four_square_specs()
        .expect("four square")
        .iter()
        .position(|s| s.as_deref().is_some_and(|y| !y.contains("vconcat:")))
        .expect("chart suggestion");
    assert!(win.app.pick_suggestion(&win.ctx, chart_cell));
    win.settle();
    assert!(win.app.add_layer_from_table(&win.ctx, &benchmarks_id));
    win.settle();
    assert_eq!(win.app.shelf_active_layer(), 1);

    let x = |win: &Window| win.app.shelf_band().expect("a band").channels().x.clone();
    let put_x = |win: &mut Window, column: &str| {
        win.app.chart_doc_mut().select_column(column);
        win.settle();
        assert_eq!(win.app.protocol_model().outline_column(), Some(column));
        assert!(win.app.focus_pane(PaneKey::new(OUTLINE)));
        win.settle();
        win.press(egui::Key::Z);
        win.press(egui::Key::X);
    };

    // With the shelf on `benchmarks`, the column goes on the layer of `stores`.
    let benchmarks_x = x(&win);
    put_x(&mut win, "store_name");
    assert_eq!(x(&win), benchmarks_x, "the layer of benchmarks moved");
    win.app.select_shelf_layer(0);
    win.settle();
    assert_eq!(x(&win), Binding::Column("store_name".to_string()));

    // With the layer of `stores` gone, there is none for it to go on.
    assert!(win.app.remove_shelf_layer(&win.ctx, 0));
    win.settle();
    assert_eq!(win.app.shelf_layers().len(), 1);
    let left = x(&win);
    put_x(&mut win, "revenue");
    assert_eq!(x(&win), left, "a column of stores went on benchmarks");
    let fault = win.app.chart_doc().chart_fault().expect("a refusal");
    assert!(fault.detail.contains("No layer of this chart"), "{fault:?}");
}

#[test]
fn remove_layer_and_undo_and_unrun_table_refusal() {
    let fx = MultiTableFixture::create("undo_and_unrun", false, true);
    let mut win = Window::open_data(&fx.csv);
    let stores_id = win.table_id("stores");
    let benchmarks_id = win.table_id("benchmarks");
    let unrun_id = win.table_id("future_targets");

    assert!(win.app.open_draft(&win.ctx, &stores_id));
    win.settle();
    let chart_cell = win
        .app
        .four_square_specs()
        .expect("four square")
        .iter()
        .position(|s| s.as_deref().is_some_and(|y| !y.contains("vconcat:")))
        .expect("chart suggestion");
    assert!(win.app.pick_suggestion(&win.ctx, chart_cell));
    win.settle();

    // Trying to add an unrun table refuses cleanly without altering the chart.
    assert!(
        !win.app.add_layer_from_table(&win.ctx, &unrun_id),
        "unrun table must be refused"
    );
    assert_eq!(win.app.shelf_layers().len(), 1);

    // Cannot remove the sole remaining layer.
    assert!(
        !win.app.remove_shelf_layer(&win.ctx, 0),
        "cannot remove sole layer"
    );

    // Add `benchmarks`, then remove it, then undo the removal, then undo the add.
    assert!(win.app.add_layer_from_table(&win.ctx, &benchmarks_id));
    win.settle();
    assert_eq!(win.app.shelf_layers().len(), 2);

    assert!(win.app.remove_shelf_layer(&win.ctx, 1));
    win.settle();
    assert_eq!(win.app.shelf_layers().len(), 1);
    assert_eq!(win.app.shelf_active_layer(), 0);

    // Undo restores the removed layer.
    assert!(win.app.focus_pane(PaneKey::new(CHART)));
    win.settle();
    win.press(egui::Key::E);
    win.press(egui::Key::U);
    assert_eq!(
        win.app.shelf_layers().len(),
        2,
        "u must restore the removed layer"
    );

    // Second undo takes back adding the layer.
    win.press(egui::Key::U);
    assert_eq!(
        win.app.shelf_layers().len(),
        1,
        "second u must undo adding the layer"
    );
}

#[test]
fn reopening_saved_layered_chart_and_held_dashboard_keeps_both_layers_live() {
    let fx = MultiTableFixture::create("fresh_reopen", false, false);

    // 1. Create and save a layered `charts/<name>.yaml`, then close the window
    //    and reopen the Protocol in a brand-new `MeridianApp`.
    let chart_stem = {
        let mut win = Window::open_data(&fx.csv);
        let stores_id = win.table_id("stores");
        let benchmarks_id = win.table_id("benchmarks");

        assert!(win.app.open_draft(&win.ctx, &stores_id));
        win.settle();
        let chart_cell = win
            .app
            .four_square_specs()
            .expect("four square")
            .iter()
            .position(|s| s.as_deref().is_some_and(|y| !y.contains("vconcat:")))
            .expect("chart suggestion");
        assert!(win.app.pick_suggestion(&win.ctx, chart_cell));
        win.settle();

        assert!(win.app.add_layer_from_table(&win.ctx, &benchmarks_id));
        win.settle();
        let x_cell = win.app.shelf_drawn().expect("band").cells[ShelfChannel::X.index()];
        win.click(x_cell.center());
        win.press(egui::Key::ArrowDown);
        win.press(egui::Key::Enter);
        let y_cell = win.app.shelf_drawn().expect("band").cells[ShelfChannel::Y.index()];
        win.click(y_cell.center());
        win.press(egui::Key::ArrowDown);
        win.press(egui::Key::ArrowDown);
        win.press(egui::Key::Enter);
        win.settle();
        let saved_path = win
            .app
            .save_draft(&win.ctx)
            .expect("save_draft returns Some")
            .expect("save_draft succeeds");
        win.settle();
        saved_path
            .file_stem()
            .expect("stem")
            .to_string_lossy()
            .into_owned()
    };

    // Reopen fresh: open the saved layered chart via Which chart and verify
    // both layers load live with `benchmarks`'s columns on layer 1.
    {
        let mut win = Window::open_data(&fx.csv);
        let stores_id = win.table_id("stores");
        let benchmarks_id = win.table_id("benchmarks");
        let proto = win.app.protocol_model().protocol.clone();
        let chart_node = format!("chart.{proto}.{chart_stem}");
        let tables_read = win.app.protocol_model().tables_read_by(&chart_node);
        assert!(
            tables_read.contains(&&stores_id) && tables_read.contains(&&benchmarks_id),
            "reopened Protocol graph must carry both table edges on {chart_node}: {tables_read:?}"
        );

        win.app.open_queue().ask_verb("show-grid");
        win.settle();
        win.app.open_queue().ask_verb("show-chart");
        win.settle();
        assert_eq!(win.app.open_overlay(), Some("which-chart"));
        let choices = win.app.which_chart_choices().expect("which-chart choices");
        let row = choices
            .iter()
            .position(|c| c.starts_with(&format!("{chart_stem} ")))
            .unwrap_or_else(|| panic!("no {chart_stem} choice in {choices:?}"));
        for _ in 0..row {
            win.press(egui::Key::ArrowDown);
        }
        win.press(egui::Key::Enter);
        assert_eq!(win.app.open_overlay(), None);
        let _ = win.app.focus_pane(PaneKey::new(CHART));
        win.settle();

        let layers = win.app.shelf_layers();
        assert_eq!(
            layers.len(),
            2,
            "reopened saved chart keeps both layers: {layers:?}"
        );
        assert_eq!(layers[1].0.as_deref(), Some("benchmarks"));

        win.app.select_shelf_layer(1);
        win.settle();
        let band = win.app.shelf_drawn().expect("shelf band");
        let band_mark_cols: Vec<&str> = band
            .column_marks
            .iter()
            .flatten()
            .map(|m| m.column.as_str())
            .collect();
        assert!(
            band_mark_cols.contains(&"period") && band_mark_cols.contains(&"goal"),
            "reopened layered chart layer 1 must draw benchmarks column marks in the shelf band BEFORE opening the picker: {band_mark_cols:?}"
        );
        assert!(
            !band_mark_cols.contains(&"revenue"),
            "reopened saved chart layer 1 band must not show stores marks: {band_mark_cols:?}"
        );
        let x_cell = band.cells[ShelfChannel::X.index()];
        win.click(x_cell.center());
        let list = win
            .app
            .protocol_model()
            .column_list()
            .expect("column list open on reopened layer 1");
        let cols = list.display();
        assert!(
            cols.contains(&"period") && cols.contains(&"goal"),
            "reopened saved chart layer 1 must offer benchmarks columns: {cols:?}"
        );
        assert!(
            !cols.contains(&"revenue"),
            "reopened saved chart layer 1 must not offer stores columns: {cols:?}"
        );
    }

    // 2. Add a `benchmarks` layer to the held table's own dashboard
    //    (`dashboards/stores.yaml`), save via `save_protocol`, and reopen in a
    //    brand-new `MeridianApp` to exercise `one_step.rs` + `boot.rs::load_saved_chart`.
    {
        let mut win = Window::open_data(&fx.csv);
        let benchmarks_id = win.table_id("benchmarks");

        // Open `stores · dashboard` via Which chart (since `charts/<chart_stem>.yaml` exists).
        win.app.open_queue().ask_verb("show-grid");
        win.settle();
        win.app.open_queue().ask_verb("show-chart");
        win.settle();
        assert_eq!(win.app.open_overlay(), Some("which-chart"));
        let choices = win.app.which_chart_choices().expect("which-chart choices");
        let row = choices
            .iter()
            .position(|c| c.starts_with("stores "))
            .unwrap_or_else(|| panic!("no stores dashboard choice in {choices:?}"));
        for _ in 0..row {
            win.press(egui::Key::ArrowDown);
        }
        win.press(egui::Key::Enter);
        assert_eq!(win.app.open_overlay(), None);
        let _ = win.app.focus_pane(PaneKey::new(CHART));
        win.settle();

        assert!(win.app.add_layer_from_table(&win.ctx, &benchmarks_id));
        win.settle();
        assert_eq!(win.app.shelf_layers().len(), 2);
        let x_cell = win.app.shelf_drawn().expect("band").cells[ShelfChannel::X.index()];
        win.click(x_cell.center());
        win.press(egui::Key::ArrowDown);
        win.press(egui::Key::Enter);
        let y_cell = win.app.shelf_drawn().expect("band").cells[ShelfChannel::Y.index()];
        win.click(y_cell.center());
        win.press(egui::Key::ArrowDown);
        win.press(egui::Key::ArrowDown);
        win.press(egui::Key::Enter);
        win.settle();

        win.app
            .save_protocol(&win.ctx)
            .expect("save_protocol returns Some")
            .expect("save_protocol succeeds");
        win.settle();
    }

    // Reopen fresh via the saved Protocol manifest: `dashboards/stores.yaml` is
    // loaded directly by `Boot::saved_protocol` -> `boot.rs::load_saved_chart`,
    // and its `benchmarks` edge is attached by `one_step.rs`.
    {
        let mut win = Window::open_protocol(&fx.dir.join("arcform.yaml"));
        let stores_id = win.table_id("stores");
        let benchmarks_id = win.table_id("benchmarks");
        let proto = win.app.protocol_model().protocol.clone();
        let dash_node = format!("dashboard.{proto}.stores");
        let tables_read = win.app.protocol_model().tables_read_by(&dash_node);
        assert!(
            tables_read.contains(&&stores_id) && tables_read.contains(&&benchmarks_id),
            "reopened held dashboard must carry edges from both stores and benchmarks: {tables_read:?}"
        );

        let _ = win.app.focus_pane(PaneKey::new(CHART));
        win.settle();

        let layers = win.app.shelf_layers();
        assert_eq!(
            layers.len(),
            2,
            "reopened held dashboard must keep both layers live: {layers:?}"
        );
        assert_eq!(layers[1].0.as_deref(), Some("benchmarks"));

        win.app.select_shelf_layer(1);
        win.settle();
        let band = win.app.shelf_drawn().expect("shelf band");
        let band_mark_cols: Vec<&str> = band
            .column_marks
            .iter()
            .flatten()
            .map(|m| m.column.as_str())
            .collect();
        assert!(
            band_mark_cols.contains(&"period") && band_mark_cols.contains(&"goal"),
            "reopened layered chart layer 1 must draw benchmarks column marks in the shelf band BEFORE opening the picker: {band_mark_cols:?}"
        );
        assert!(
            !band_mark_cols.contains(&"revenue"),
            "reopened saved chart layer 1 band must not show stores marks: {band_mark_cols:?}"
        );
        let x_cell = band.cells[ShelfChannel::X.index()];
        win.click(x_cell.center());
        let list = win
            .app
            .protocol_model()
            .column_list()
            .expect("column list open on reopened dashboard layer 1");
        let cols = list.display();
        assert!(
            cols.contains(&"period") && cols.contains(&"goal"),
            "reopened held dashboard layer 1 must offer benchmarks columns: {cols:?}"
        );
        assert!(
            !cols.contains(&"revenue"),
            "reopened held dashboard layer 1 must not offer stores columns: {cols:?}"
        );
    }
}
