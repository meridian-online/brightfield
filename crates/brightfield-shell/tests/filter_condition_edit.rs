//! End-to-end window tests for the **Condition** field: a saved filter's
//! condition typed over in the Inspector's Step section, previewed as it is
//! typed, and written into its step in place by Save, with `arcform.yaml` and
//! the other steps' files left byte for byte and a version recorded.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use brightfield_engine::RowsView;
use brightfield_protocol::layout::Flow;
use brightfield_shell::design::Mode;
use brightfield_shell::inspector::Section;
use brightfield_shell::protocol::{
    condition_field_id, condition_value_id, FilterCondition, SpineRole, CONDITION_LABEL,
    KEEPS_LABEL, ORDER_LABEL, REVERT_CONDITION, SORTS_LABEL,
};
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{
    Boot, CanvasHolds, MeridianApp, RightRailTab, StepPreviewStatus, MODEL_WRITES_THIS_STEP,
};
use brightfield_shell::{protocols_dir, starts, startup, trust};

use crate::support::harness::{click_at, collect_text, runner};

const PATIENCE: Duration = Duration::from_secs(60);

/// The filter Save records from the housing grid.
const HOUSING_FILTER: &str = "california_housing_filtered_by_house_age";

/// The hand-written fixture's manifest: its comment must outlive a save.
const MANIFEST: &str = "# hand-written: keep this comment
name: orders_kept
engine: duckdb
db: local.duckdb
steps:
  - name: load
    sql: models/load.sql
  - name: big
    sql: models/big.sql   # the filter
";

/// The fixture's filter, as arc writes one.
const BIG: &str = "-- generated: filter-rows on orders
-- operation: {\"arguments\":{\"where\":\"amount > 15\"},\"on\":\"orders\",\"operation\":\"filter-rows\"}
CREATE OR REPLACE TABLE \"big\" AS
SELECT *
FROM orders
WHERE amount > 15;
";

/// The fixture's sort, as arc writes one.
const SORTED: &str = "-- generated: sort-rows on orders
-- operation: {\"arguments\":{\"order_by\":\"amount DESC\"},\"on\":\"orders\",\"operation\":\"sort-rows\"}
CREATE OR REPLACE TABLE \"big\" AS
SELECT *
FROM orders
ORDER BY amount DESC;
";

/// The parts of a condition a test names, without what the words say of it.
fn facts_of(c: &FilterCondition) -> (String, String, bool, bool, Option<String>) {
    let FilterCondition {
        step,
        text,
        edited,
        reads,
        refusal,
        ..
    } = c.clone();
    (step, text, edited, reads, refusal)
}

/// This process's folders, apart from the machine's own.
fn scratch(test: &str) -> PathBuf {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    let root = ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-condition-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols"] {
            std::fs::create_dir_all(root.join(sub)).expect("a scratch folder");
        }
        std::env::set_var(startup::CONFIG_DIR_VAR, root.join("config"));
        std::env::set_var(protocols_dir::PROTOCOLS_DIR_VAR, root.join("protocols"));
        std::env::set_var("ARCFORM_HISTORY_DIR", root.join("history"));
        std::env::set_var("ARCFORM_DB_DIR", root.join("db"));
        root
    });
    let dir = root.join(test);
    std::fs::create_dir_all(&dir).expect("the test's folder");
    dir
}

/// A bare press of `key`.
fn press(key: egui::Key) -> egui::Event {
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
    texts: Vec<(egui::Pos2, String)>,
}

impl Window {
    fn over(boot: Boot) -> Self {
        let mut win = Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
                .running_with(Some(runner())),
            ctx: egui::Context::default(),
            texts: Vec::new(),
        };
        win.settle();
        win
    }

    fn run(&mut self, events: Vec<egui::Event>) {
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
                egui::vec2(1440.0, 2000.0),
            )),
            modifiers,
            events,
            ..Default::default()
        };
        let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        self.texts.clear();
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut self.texts);
        }
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.run(Vec::new());
        }
    }

    fn until(&mut self, what: &str, mut done: impl FnMut(&Self) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        loop {
            self.run(Vec::new());
            if done(self) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{what}: condition {:?}, canvas {:?}, step pane {:?}",
                self.condition(),
                self.app.canvas_holds(),
                self.app.step_pane_snapshot().status,
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn chord(&mut self, key: egui::Key) {
        self.run(vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        }]);
        self.settle();
    }

    fn condition(&self) -> Option<&FilterCondition> {
        self.app.protocol_doc().filter_condition.as_ref()
    }

    /// Show the Step section, with the condition of `step` in it.
    fn show_condition(&mut self, step: &str) {
        self.app.set_right_rail_tab(RightRailTab::Inspector);
        self.settle();
        assert_eq!(self.condition().map(|c| c.step.as_str()), Some(step));
        // Beside the field and beside the text that stands in for it.
        let drawn = |w: &Self| {
            let mut texts = w.texts.iter();
            texts.any(|(_, t)| t == CONDITION_LABEL || t == ORDER_LABEL)
        };
        if !drawn(self) {
            self.app.toggle_inspector_section(Section::Step);
        }
        // An opened section unfolds over `DURATION_MORPH_S`.
        for _ in 0..4 {
            self.settle();
        }
        assert!(drawn(self), "no condition is drawn: {:?}", self.texts);
    }

    /// Click the condition field of `step`, which takes the keyboard.
    fn focus_condition(&mut self, step: &str) {
        let field = self
            .ctx
            .read_response(condition_field_id(step))
            .expect("the condition field is drawn")
            .rect;
        self.run(click_at(field.center()));
        self.run(Vec::new());
        assert!(self.ctx.memory(|m| m.has_focus(condition_field_id(step))));
    }

    /// Click the condition field of `step` and type `text` over what it holds.
    fn type_condition(&mut self, step: &str, text: &str) {
        self.focus_condition(step);
        self.chord(egui::Key::A);
        self.run(vec![egui::Event::Text(text.to_string())]);
        self.settle();
        assert_eq!(
            self.condition().map(|c| c.text.as_str()),
            Some(text),
            "the field does not hold what was typed"
        );
    }

    fn click_text(&mut self, text: &str) {
        let at = self
            .texts
            .iter()
            .find(|(_, t)| t == text)
            .unwrap_or_else(|| panic!("no {text:?} is drawn"))
            .0;
        self.run(click_at(at + egui::vec2(3.0, 3.0)));
        self.settle();
    }

    fn drew(&self, text: &str) -> bool {
        self.texts.iter().any(|(_, t)| t == text)
    }

    /// Put the graph on the canvas from its chip on the spine.
    fn show_graph(&mut self) {
        let chip = self
            .app
            .spine_rows()
            .iter()
            .find_map(|r| r.chip)
            .expect("the spine draws the graph's chip");
        self.run(click_at(chip.rect.center()));
        self.settle();
        assert_eq!(self.app.canvas_holds(), &CanvasHolds::Graph);
    }

    /// Click the spine's row named `label` whose role is `of`.
    fn click_row(&mut self, label: &str, of: impl Fn(SpineRole) -> bool) {
        if self.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
            self.run(vec![egui::Event::Key {
                key: egui::Key::B,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
            }]);
            self.settle();
        }
        let at = self
            .app
            .spine_rows()
            .iter()
            .find(|r| of(r.role) && r.label == label)
            .unwrap_or_else(|| {
                let rows = self.app.spine_rows().iter();
                let rows: Vec<_> = rows.map(|r| (r.role, &r.label)).collect();
                panic!("no spine row for {label}: {rows:?}")
            })
            .rect
            .center();
        self.run(click_at(at));
        self.settle();
    }

    /// The least `house_age` on the page the grid previews, once one drew.
    fn least_age(&self) -> Option<f64> {
        let preview = self.app.chart_doc().grid_preview()?;
        let page = preview.page()?;
        let at = page.columns.iter().position(|c| c.name == "house_age")?;
        page.rows
            .iter()
            .filter_map(|row| row[at].full().parse::<f64>().ok())
            .reduce(f64::min)
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The one model file under `dir` arc generated for a filter.
fn filter_model(dir: &Path) -> PathBuf {
    std::fs::read_dir(dir.join("models"))
        .expect("the models folder")
        .flatten()
        .map(|entry| entry.path())
        .find(|path| read(path).starts_with("-- generated: filter-rows"))
        .expect("a filter's model")
}

/// How many saves the Protocol's version log records. arc checkpoints a file it
/// has not logged before ahead of its first save, which is not counted.
fn saves(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join(arc::spec::VERSIONS_FILENAME)).map_or(0, |log| {
        log.lines()
            .filter(|line| line.contains("\"kind\":\"save\""))
            .count()
    })
}

fn orders_protocol(dir: &Path) {
    std::fs::create_dir_all(dir.join("models")).expect("the models folder");
    std::fs::write(dir.join("arcform.yaml"), MANIFEST).expect("the manifest writes");
    std::fs::write(
        dir.join("models/load.sql"),
        "CREATE OR REPLACE TABLE orders AS SELECT * FROM (VALUES (10), (20), (30), (40)) t(amount);\n",
    )
    .expect("the load writes");
    std::fs::write(dir.join("models/big.sql"), BIG).expect("the filter writes");
}

/// A filter no run has reached: the grid in front previews each edit, and Save
/// writes the condition into the step, which stays arc's filter.
#[test]
fn an_unrun_filters_condition_previews_in_the_grid_and_saves_in_place() {
    let dir = scratch("unrun");
    let data = dir.join(starts::HOUSING_FILE);
    std::fs::write(&data, include_bytes!("data/california_housing.parquet")).expect("the data");
    let mut win = Window::over(Boot::data_file(&data.to_string_lossy()).expect("it opens"));
    win.app.chart_doc_mut().apply_grid_view(RowsView {
        condition: Some("house_age > 28".to_owned()),
        order: None,
    });
    win.settle();
    win.app
        .save_protocol(&win.ctx)
        .expect("a Protocol to save")
        .expect("the filter is recorded");
    win.settle();
    // The Step section, over the filter's own rows.
    win.show_condition(HOUSING_FILTER);
    win.until("the saved filter's rows", |w| w.least_age().is_some());
    let canvas = win.app.canvas_holds().clone();
    let manifest = read(&dir.join("arcform.yaml"));
    let model = filter_model(&dir);
    let in_editor = |w: &Window, condition: &str| {
        let sql = w.app.chart_doc().step_sql();
        sql.is_some_and(|(_, sql)| sql.contains(&format!("WHERE {condition};")))
    };
    assert!(in_editor(&win, "house_age > 28"));
    let before = saves(&dir);

    win.type_condition(HOUSING_FILTER, "house_age > 50");
    win.until("the edited rows", |w| {
        w.least_age().is_some_and(|a| a > 50.0)
    });
    assert_eq!(win.app.canvas_holds(), &canvas, "the grid stays in front");
    assert!(win.app.carries_unsaved_mark());
    assert!(
        read(&model).contains("house_age > 28"),
        "nothing is written"
    );

    // The Columns tab describes the edited rows, all of one age.
    win.type_condition(HOUSING_FILTER, "house_age > 51");
    win.app.set_right_rail_tab(RightRailTab::Columns);
    win.until("the edited rows' columns", |w| {
        w.app.column_explorer_drawn().is_some_and(|drawn| {
            let mut rows = drawn.rows.iter();
            rows.any(|r| r.column == "house_age" && r.summary == "1 const")
        })
    });

    // The Step section describing the data file leaves the grid's edit alone.
    let file = format!("./{}", starts::HOUSING_FILE);
    win.click_row(&file, |role| role == SpineRole::Asset);
    assert_eq!(win.app.canvas_holds(), &canvas, "the grid stays in front");
    win.app.set_right_rail_tab(RightRailTab::Inspector);
    win.settle();
    assert_eq!(win.condition(), None, "the Step section is the file's");
    win.until("the edited rows", |w| {
        w.least_age().is_some_and(|a| a > 51.0)
    });
    win.click_row(HOUSING_FILTER, |role| role == SpineRole::Asset);
    win.show_condition(HOUSING_FILTER);

    // Text that is not a condition yet keeps the last rows that were.
    win.type_condition(HOUSING_FILTER, "house_age >");
    assert!(win.condition().is_some_and(|c| !c.reads));
    win.until("the last good rows", |w| {
        w.least_age().is_some_and(|a| a > 50.0)
    });
    assert_eq!(
        win.app.step_pane_snapshot().status,
        StepPreviewStatus::Idle,
        "the step pane previewed while it was not drawn"
    );

    win.type_condition(HOUSING_FILTER, "house_age > 51");
    win.chord(egui::Key::S);
    let saved = read(&model);
    assert!(saved.starts_with("-- generated: filter-rows on california_housing\n"));
    assert!(saved.contains("\"where\":\"house_age > 51\""), "{saved}");
    assert!(saved.contains("WHERE house_age > 51;"), "{saved}");
    assert!(in_editor(&win, "house_age > 51"), "the Editor is stale");
    assert_eq!(read(&dir.join("arcform.yaml")), manifest);
    assert_eq!(saves(&dir), before + 1, "one save is recorded");
    assert!(!win.app.carries_unsaved_mark());
    assert_eq!(
        win.condition().map(facts_of),
        Some((
            HOUSING_FILTER.to_owned(),
            "house_age > 51".to_owned(),
            false,
            true,
            None
        )),
        "the Step section left the step it saved"
    );
    win.until("the saved rows", |w| {
        w.least_age().is_some_and(|a| a > 51.0)
    });
}

/// A filter that has run, in a Protocol a person wrote. Over the run's table
/// the first edit opens the step in `StepPane`, which previews it, and the
/// field keeps the keyboard. Revert puts the saved condition back, and Save
/// leaves the manifest and the load alone.
#[test]
fn a_ran_filters_condition_previews_in_the_step_pane_and_saves_in_place() {
    let dir = scratch("ran");
    orders_protocol(&dir);
    let ran = brightfield_shell::run::Run::begin(&runner(), &dir, || {}).wait();
    assert!(ran.succeeded, "{}", ran.log);
    trust::Store::current().trust(&dir).expect("trusted");
    let mut win = Window::over(Boot::empty());
    win.app.open_protocol_path(&win.ctx, &dir.to_string_lossy());
    win.settle();
    let in_step_pane = CanvasHolds::Step {
        step: "big".to_owned(),
    };
    win.click_row("big", |role| role != SpineRole::Step);
    win.show_condition("big");
    assert!(matches!(win.app.canvas_holds(), CanvasHolds::View { .. }));
    assert!(win.texts.iter().any(|(_, t)| *t == CONDITION_LABEL));
    assert_eq!(
        win.condition().map(|c| c.columns.len()),
        Some(1),
        "the grid's rows give the words the columns to choose from"
    );

    win.type_condition("big", "amount > 3");
    assert_eq!(win.app.canvas_holds(), &in_step_pane);
    win.run(vec![egui::Event::Text("5".to_string())]);
    win.settle();
    assert_eq!(
        win.condition().map(|c| c.text.as_str()),
        Some("amount > 35"),
        "the field lost the keyboard as the canvas moved"
    );
    win.until("the edited rows", |w| {
        let snap = w.app.step_pane_snapshot();
        snap.status == StepPreviewStatus::Ready && snap.preview_rows == 1
    });
    win.click_text(REVERT_CONDITION);
    assert!(win
        .condition()
        .is_some_and(|c| c.text == "amount > 15" && !c.edited));
    assert!(!win.app.has_dirty_step_sql());

    // Save refuses text that is not finished, and keeps the edit.
    win.type_condition("big", "amount >");
    win.chord(egui::Key::S);
    assert_eq!(read(&dir.join("models/big.sql")), BIG);
    assert!(win.app.step_pane_snapshot().save_error.is_some());
    assert!(win
        .condition()
        .is_some_and(|c| c.text == "amount >" && c.edited));

    let load = read(&dir.join("models/load.sql"));
    let before = saves(&dir);
    win.type_condition("big", "amount > 25");
    win.chord(egui::Key::S);
    assert_eq!(
        read(&dir.join("models/big.sql")),
        BIG.replace("amount > 15", "amount > 25")
    );
    assert_eq!(read(&dir.join("arcform.yaml")), MANIFEST);
    assert_eq!(read(&dir.join("models/load.sql")), load);
    assert_eq!(saves(&dir), before + 1, "one save is recorded");
    assert_eq!(win.app.canvas_holds(), &in_step_pane);
}

/// Over the graph, a key typed in the condition field is the field's, Esc with
/// it. With the field left, the graph's keys move the selection, and the field
/// follows it in the same frame.
#[test]
fn a_key_typed_in_the_condition_field_is_not_the_graphs() {
    let dir = scratch("graph");
    orders_protocol(&dir);
    trust::Store::current().trust(&dir).expect("trusted");
    let mut win = Window::over(Boot::empty());
    win.app.open_protocol_path(&win.ctx, &dir.to_string_lossy());
    win.settle();
    win.click_row("big", |role| role != SpineRole::Step);
    win.show_graph();
    let filter = win
        .app
        .protocol_model()
        .node_of_step_table("big")
        .expect("the filter's table is a node")
        .clone();
    assert_eq!(win.app.protocol_model().selected(), Some(&filter));
    win.show_condition("big");

    // The graph's own keys, with no field holding the keyboard.
    win.run(vec![press(egui::Key::H), press(egui::Key::K)]);
    assert_ne!(win.app.protocol_model().selected(), Some(&filter));
    assert_eq!(win.condition(), None, "the last filter's field is drawn");
    win.run(vec![press(egui::Key::L), press(egui::Key::J)]);
    assert_eq!(win.app.protocol_model().selected(), Some(&filter));
    assert_eq!(win.condition().map(|c| c.step.as_str()), Some("big"));
    win.settle();

    // Esc leaves the field and not the selection.
    win.focus_condition("big");
    win.run(vec![press(egui::Key::Escape)]);
    assert_eq!(win.app.protocol_model().selected(), Some(&filter));
    assert_eq!(win.app.canvas_holds(), &CanvasHolds::Graph);
    win.settle();

    // `h` walks the graph towards the load, and here is a letter.
    win.focus_condition("big");
    win.run(vec![
        press(egui::Key::H),
        egui::Event::Text("h".to_string()),
    ]);
    win.settle();
    assert_eq!(win.condition().map(|c| c.step.as_str()), Some("big"));
    assert!(win
        .condition()
        .is_some_and(|c| c.edited && c.text.contains('h')));

    // Saved from the graph, the step stays the one the Step section describes.
    win.type_condition("big", "amount > 25");
    win.show_graph();
    win.chord(egui::Key::S);
    assert!(read(&dir.join("models/big.sql")).contains("WHERE amount > 25;"));
    assert_eq!(win.condition().map(|c| c.step.as_str()), Some("big"));
}

/// A Protocol not trusted yet shows the condition and takes no edit of it.
#[test]
fn an_untrusted_protocols_condition_is_text_and_not_a_field() {
    let dir = scratch("untrusted");
    orders_protocol(&dir);
    let mut win = Window::over(Boot::empty());
    win.app.open_protocol_path(&win.ctx, &dir.to_string_lossy());
    win.settle();
    assert!(win.app.restricted().is_some());
    win.click_row("big", |role| role != SpineRole::Step);
    win.show_condition("big");
    assert!(win.texts.iter().any(|(_, t)| t == "amount > 15"));
    assert!(win.condition().is_some_and(|c| c
        .refusal
        .as_deref()
        .is_some_and(|r| r.contains("Trust this Protocol"))));
    assert!(win.ctx.read_response(condition_field_id("big")).is_none());
}

/// In a Protocol of several files, a saved filter whose step name starts with
/// `failed_` or `silver_` (the default name over a table such as
/// `failed_payments` or `silver_invoices`) has a read-only SQL buffer, so its
/// Condition is drawn as text with the model-owned reason and leaves the canvas
/// where it is, while an ordinary filter in the same Protocol stays editable.
#[test]
fn a_model_named_filter_in_a_multi_file_protocol_is_text_while_an_ordinary_filter_stays_editable() {
    let dir = scratch("multi_file_model_filter");
    for file in ["failed_payments.csv", "silver_invoices.csv", "orders.csv"] {
        std::fs::write(dir.join(file), "id,amount\n1,10\n2,30\n").expect("source csv");
    }

    let mut win = Window::over(Boot::empty());
    win.app
        .open_path_knowing(&win.ctx, &dir.to_string_lossy(), &[]);
    win.app
        .model_pane_mut()
        .expect("the folder opens into the model pane")
        .finish_discovery();
    win.settle();
    if win.app.sources_browser().is_some() {
        win.run(vec![press(egui::Key::Escape)]);
        win.settle();
    }

    for (table, step) in [
        ("failed_payments", "failed_payments_filtered_by_amount"),
        ("silver_invoices", "silver_invoices_filtered_by_amount"),
    ] {
        win.click_row(table, |role| role == SpineRole::Asset);
        assert!(win.app.is_model_behind_grid(), "model stands behind grid");
        win.app.chart_doc_mut().apply_grid_view(RowsView {
            condition: Some("amount > 15".to_owned()),
            order: None,
        });
        win.settle();
        win.app
            .save_protocol(&win.ctx)
            .expect("a Protocol to save")
            .expect("the filter is recorded");
        win.settle();

        let canvas_before = win.app.canvas_holds().clone();
        win.show_condition(step);
        assert_eq!(
            win.condition().map(facts_of),
            Some((
                step.to_owned(),
                "amount > 15".to_owned(),
                false,
                true,
                Some(MODEL_WRITES_THIS_STEP.to_owned())
            )),
            "{step} must carry the buffer's read-only refusal"
        );
        assert!(
            win.texts.iter().any(|(_, t)| t == "amount > 15"),
            "{step} condition text is not drawn"
        );
        assert!(
            win.texts.iter().any(|(_, t)| t == MODEL_WRITES_THIS_STEP),
            "{step} refusal reason is not drawn"
        );
        assert!(
            win.ctx.read_response(condition_field_id(step)).is_none(),
            "{step} must be text and not an editable field"
        );
        assert_eq!(
            win.app.canvas_holds(),
            &canvas_before,
            "inspecting {step} must leave the canvas where it is"
        );
    }

    // An ordinary filter in the same multi-file Protocol stays editable.
    let ordinary = "orders_filtered_by_amount";
    win.click_row("orders", |role| role == SpineRole::Asset);
    assert!(win.app.is_model_behind_grid(), "model stands behind grid");
    win.app.chart_doc_mut().apply_grid_view(RowsView {
        condition: Some("amount > 15".to_owned()),
        order: None,
    });
    win.settle();
    win.app
        .save_protocol(&win.ctx)
        .expect("a Protocol to save")
        .expect("the filter is recorded");
    win.settle();

    win.show_condition(ordinary);
    assert_eq!(
        win.condition().and_then(|c| c.refusal.as_deref()),
        None,
        "an ordinary filter must stay editable"
    );
    assert!(
        win.ctx
            .read_response(condition_field_id(ordinary))
            .is_some(),
        "an ordinary filter must draw an editable field"
    );
    win.type_condition(ordinary, "amount > 25");
    assert!(win.app.has_dirty_step_sql(), "ordinary filter took typing");
}

/// A saved filter sitting inside an arc block has a read-only SQL buffer, so
/// its Condition is drawn as text with the block reason and leaves the canvas
/// where it is.
#[test]
fn a_filter_inside_a_block_is_text_with_its_reason() {
    const BLOCK_MANIFEST: &str = "name: orders_in_block
engine: duckdb
db: local.duckdb
steps:
  - name: load
    sql: models/load.sql
  - name: gate
    only_if: \"SELECT true\"
    steps:
      - name: big
        sql: models/big.sql
";
    let dir = scratch("in_block");
    std::fs::create_dir_all(dir.join("models")).expect("models folder");
    std::fs::write(dir.join("arcform.yaml"), BLOCK_MANIFEST).expect("manifest");
    std::fs::write(
        dir.join("models/load.sql"),
        "CREATE OR REPLACE TABLE orders AS SELECT * FROM (VALUES (10), (20), (30)) t(amount);\n",
    )
    .expect("load sql");
    std::fs::write(dir.join("models/big.sql"), BIG).expect("filter sql");
    trust::Store::current().trust(&dir).expect("trusted");

    let mut win = Window::over(Boot::empty());
    win.app.open_protocol_path(&win.ctx, &dir.to_string_lossy());
    win.settle();
    win.click_row("big", |role| role != SpineRole::Step);
    let canvas_before = win.app.canvas_holds().clone();
    win.show_condition("big");
    let expected = "Read-only: big sits inside block gate. Edit models/big.sql directly.";
    assert_eq!(
        win.condition().and_then(|c| c.refusal.as_deref()),
        Some(expected)
    );
    assert!(win.texts.iter().any(|(_, t)| t == "amount > 15"));
    assert!(win.texts.iter().any(|(_, t)| t == expected));
    assert!(win.ctx.read_response(condition_field_id("big")).is_none());
    assert_eq!(win.app.canvas_holds(), &canvas_before);
}

/// The front door draws no Step section, so nothing there would replace the
/// condition of the Protocol just closed.
#[test]
fn a_closed_protocols_condition_is_not_kept() {
    let dir = scratch("closed");
    orders_protocol(&dir);
    trust::Store::current().trust(&dir).expect("trusted");
    let mut win = Window::over(Boot::empty());
    win.app.open_protocol_path(&win.ctx, &dir.to_string_lossy());
    win.settle();
    win.click_row("big", |role| role != SpineRole::Step);
    win.show_condition("big");
    // Home's key, cmd-shift-h.
    win.run(vec![egui::Event::Key {
        key: egui::Key::H,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
    }]);
    win.settle();
    assert!(win.app.front_door_is_live());
    assert_eq!(win.condition(), None, "the closed Protocol's is kept");
}

/// Open the hand-written fixture with `sql` as its `big` step, on that step.
fn on_big(test: &str, sql: &str) -> (PathBuf, Window) {
    on_big_in(test, sql, |dir| {
        let mut win = Window::over(Boot::empty());
        win.app.open_protocol_path(&win.ctx, &dir.to_string_lossy());
        win
    })
}

/// [`on_big`], in the window `open` makes over the fixture's folder.
fn on_big_in(test: &str, sql: &str, open: impl FnOnce(&Path) -> Window) -> (PathBuf, Window) {
    let dir = scratch(test);
    orders_protocol(&dir);
    std::fs::write(dir.join("models/big.sql"), sql).expect("the step writes");
    let ran = brightfield_shell::run::Run::begin(&runner(), &dir, || {}).wait();
    assert!(ran.succeeded, "{}", ran.log);
    trust::Store::current().trust(&dir).expect("trusted");
    let mut win = open(&dir);
    win.settle();
    win.click_row("big", |role| role != SpineRole::Step);
    win.show_condition("big");
    let mark = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.matches_step("big"))
        .and_then(|r| r.step_rect)
        .expect("the step's mark");
    win.run(click_at(mark.center()));
    win.until("the step's rows", |w| {
        w.app.step_pane_snapshot().status == StepPreviewStatus::Ready
    });
    win.settle();
    (dir, win)
}

/// The step's SQL as it stands in its pane.
fn sql_of(win: &Window) -> String {
    let buffer = win.app.step_sql_buffer("big");
    buffer.map(|b| b.current.clone()).unwrap_or_default()
}

/// **A filter's words and its SQL are one condition**: a comparison or value
/// changed in words is written into the SQL, and SQL typed over the condition
/// comes back as words, or as the field alone where the words cannot say it.
#[test]
fn changing_a_filters_words_or_its_sql_changes_the_other() {
    let (dir, mut win) = on_big("words", BIG);
    assert!(win.drew(KEEPS_LABEL), "{:?}", win.texts);

    win.click_text("more than");
    win.click_text("at least");
    assert!(
        sql_of(&win).contains("WHERE amount >= 15;"),
        "{}",
        sql_of(&win)
    );

    let value = win
        .ctx
        .read_response(condition_value_id("big"))
        .expect("the value's field is drawn")
        .rect;
    win.run(click_at(value.center()));
    win.chord(egui::Key::A);
    // Half a number changes nothing and stays in the field.
    win.run(vec![egui::Event::Text("-".to_string())]);
    win.settle();
    assert!(
        sql_of(&win).contains("WHERE amount >= 15;"),
        "{}",
        sql_of(&win)
    );
    win.run(vec![egui::Event::Text("5".to_string())]);
    win.settle();
    assert!(
        sql_of(&win).contains("WHERE amount >= -5;"),
        "{}",
        sql_of(&win)
    );

    let typed = BIG.replace("WHERE amount > 15", "WHERE amount < 25");
    win.app.set_step_sql_text(&win.ctx, "big", &typed);
    win.settle();
    assert!(win.drew("less than"), "{:?}", win.texts);
    win.until("the rows of the typed SQL", |w| {
        w.app.step_pane_snapshot().preview_rows == 2
    });

    let two = BIG.replace("WHERE amount > 15", "WHERE amount > 5 AND amount < 25");
    win.app.set_step_sql_text(&win.ctx, "big", &two);
    win.settle();
    assert!(!win.drew(KEEPS_LABEL), "two conditions drew as one");
    assert_eq!(
        win.condition().map(|c| c.text.as_str()),
        Some("amount > 5 AND amount < 25")
    );
    assert_eq!(read(&dir.join("models/big.sql")), BIG, "nothing is written");
}

/// The column menu offers no name that only an earlier edit of the SQL gave.
#[test]
fn a_column_an_earlier_edit_named_is_not_offered() {
    let (_, mut win) = on_big("columns", BIG);
    let columns = |w: &Window| -> Vec<String> {
        let condition = w.condition().expect("the condition");
        let named = condition.columns.iter().map(|c| c.mark.column.clone());
        named.collect()
    };
    assert_eq!(columns(&win), ["amount"]);

    let projected = BIG.replace("SELECT *", "SELECT amount AS temporary_name");
    let second = format!("{BIG}SELECT amount AS temporary_name FROM orders;\n");
    for edited in [projected, second] {
        win.app.set_step_sql_text(&win.ctx, "big", &edited);
        let inside = edited.find("temporary_name").expect("the name");
        win.app.set_step_cursor_byte(&win.ctx, "big", inside);
        win.until("the renamed column's rows", |w| {
            w.app.step_pane_snapshot().preview_columns == ["temporary_name"]
        });

        let unknown = BIG.replace("amount > 15;", "nothing_here > 15;");
        win.app.set_step_sql_text(&win.ctx, "big", &unknown);
        win.app.set_step_cursor_byte(&win.ctx, "big", 0);
        win.until("the refused preview", |w| {
            matches!(
                w.app.step_pane_snapshot().status,
                StepPreviewStatus::ErrorStaleRows(_)
            )
        });
        win.settle();
        assert!(!columns(&win).contains(&"temporary_name".to_owned()));
    }
}

/// **A sort arc did not record itself is saved as SQL, and the window says so.**
#[test]
fn a_sort_arc_cannot_update_is_saved_as_sql_with_a_notice() {
    save_an_unrecorded_sort(on_big);
}

/// The notice closes too with a Protocol the window started on.
#[test]
fn a_saved_as_sql_notice_closes_with_a_protocol_the_window_started_on() {
    save_an_unrecorded_sort(|_, sql| {
        on_big_in("order-started", sql, |dir| {
            let manifest = dir.join("arcform.yaml");
            let boot = Boot::open(&manifest.to_string_lossy(), Flow::Vertical, None);
            Window::over(boot.expect("the Protocol opens"))
        })
    });
}

/// Save a new order for a sort arc has no record of, in the window `open`
/// makes, then go to the front door.
fn save_an_unrecorded_sort(open: impl FnOnce(&str, &str) -> (PathBuf, Window)) {
    let unrecorded: String = SORTED
        .lines()
        .filter(|line| !line.starts_with("-- operation:"))
        .map(|line| format!("{line}\n"))
        .collect();
    let (dir, mut win) = open("order-unrecorded", &unrecorded);
    assert!(win.drew(SORTS_LABEL), "{:?}", win.texts);

    win.click_text("high to low");
    win.click_text("low to high");
    win.chord(egui::Key::S);
    let saved = read(&dir.join("models/big.sql"));
    assert!(saved.contains("ORDER BY amount ASC"), "{saved}");
    assert!(!saved.contains("-- operation:"), "{saved}");
    assert!(win.drew("big was saved as SQL"), "{:?}", win.texts);

    // The notice is this Protocol's, and closes with it. Home is cmd-shift-h.
    win.run(vec![egui::Event::Key {
        key: egui::Key::H,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
    }]);
    win.settle();
    assert!(win.app.front_door_is_live());
    assert!(!win.drew("big was saved as SQL"), "{:?}", win.texts);
}

/// **A sort's words and its SQL are one order**, saved in place as a sort, and
/// SQL that is no longer the sort arc wrote is SQL alone.
#[test]
fn changing_a_sorts_words_or_its_sql_changes_the_other() {
    let (dir, mut win) = on_big("order-words", SORTED);
    assert!(win.drew(SORTS_LABEL), "{:?}", win.texts);

    win.click_text("high to low");
    win.click_text("low to high");
    assert!(
        sql_of(&win).contains("ORDER BY amount ASC;"),
        "{}",
        sql_of(&win)
    );
    win.chord(egui::Key::S);
    let saved = read(&dir.join("models/big.sql"));
    assert!(saved.contains("\"order_by\":\"amount ASC\""), "{saved}");
    assert!(saved.contains("ORDER BY amount ASC;"), "{saved}");

    win.app
        .set_step_sql_text(&win.ctx, "big", &saved.replace("ASC;", "DESC;"));
    win.settle();
    assert!(win.drew("high to low"), "{:?}", win.texts);

    let other = "CREATE OR REPLACE TABLE big AS SELECT amount FROM orders LIMIT 2;\n";
    win.app.set_step_sql_text(&win.ctx, "big", other);
    win.settle();
    assert_eq!(win.condition(), None, "other SQL still reads as the sort");
    assert!(!win.drew(SORTS_LABEL));
}
