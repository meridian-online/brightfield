//! The model pane's inspector: a join's evidence and a sample of its joined rows, a table's types
//! and the values that failed to cast, the actions each offers, and Open in grid, which puts the
//! rows in the grid with the pane kept behind it.
//!
//! The Protocols here are opened through the app's own open, with the `brightfield-shell` binary
//! cargo built as their runner, under a scratch folder of this file's that the config directory
//! and arc's directories point at before anything reads them. Nothing here needs a FineType
//! bundle: a column without a label passes through uncast, so the failures a test reads are ones
//! it made by retyping a column.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

use crate::support::harness::runner;
use brightfield_ossie::{Edit, Grade, Model};
use brightfield_render::model_scene::Selection;
use brightfield_shell::data_file::{self, Opened};
use brightfield_shell::design::Mode;
use brightfield_shell::model_inspector::{self, Inspected, ModelAction, PREVIEW_ROWS};
use brightfield_shell::model_pane::{Dispatched, ModelPane, ModelView};
use brightfield_shell::window::{Boot, MeridianApp};

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-model-inspector-{}", std::process::id()));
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

/// The retail extract: eight CSVs, and the model written for them.
fn retail() -> PathBuf {
    scratch();
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../brightfield-ossie/fixtures/retail_extract")
}

/// The model written for the retail extract, with a possible join and likely ones.
fn retail_model() -> Model {
    let text = std::fs::read_to_string(retail().join("model.ossie.yaml")).unwrap();
    brightfield_ossie::read(&text).unwrap()
}

/// Held around each open that makes a Protocol folder, so a test that checks no folder was made
/// cannot see one its siblings made meanwhile.
fn folder_lock() -> MutexGuard<'static, ()> {
    static OPENS: Mutex<()> = Mutex::new(());
    OPENS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The folder at `dir` opened as a Protocol and run, with `model` saved over the one the open
/// found, so its joins and types are the written ones.
fn opened(dir: &Path, model: Model) -> ModelPane {
    let opened = {
        let _held = folder_lock();
        data_file::open_any(dir, &runner()).expect("it opens")
    };
    let Opened::Model(protocol) = opened else {
        panic!("several tables are a model");
    };
    let mut pane = ModelPane::open(protocol, runner()).expect("the model reads");
    pane.save_model(model).expect("the written model runs");
    pane
}

/// The retail extract opened as a Protocol and run, with the model written for it.
fn opened_retail() -> ModelPane {
    opened(&retail(), retail_model())
}

/// A pane over the written retail model, with no database behind it, in a folder of its own.
///
/// One folder per call: when every call copied the model into one folder, a test's copy could
/// truncate the file while a test on another thread was reading it, and that read failed with
/// "missing field `version`".
fn written_retail() -> ModelPane {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = scratch().join(format!(
        "written-retail-{}",
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(
        retail().join("model.ossie.yaml"),
        dir.join("model.ossie.yaml"),
    )
    .unwrap();
    let protocol = brightfield_shell::own_files::OwnProtocol {
        dir,
        sources: brightfield_engine::sources::SourceSet::default(),
        profiles: Vec::new(),
    };
    ModelPane::open(protocol, runner()).expect("the retail model reads")
}

/// The folder each opened Protocol is made in.
fn own_dir() -> PathBuf {
    brightfield_shell::protocols_dir::root()
}

/// Draw `pane` once, with `events`, in a context of its own.
fn draw(ctx: &egui::Context, pane: &mut ModelPane, events: Vec<egui::Event>) {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1400.0, 900.0),
        )),
        events,
        ..Default::default()
    };
    let _ = ctx.run_ui(raw, |ui| pane.ui(ui, Mode::Light));
}

/// The two frames of a click at `at`: the press, then the release.
fn click(ctx: &egui::Context, pane: &mut ModelPane, at: egui::Pos2) {
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    draw(ctx, pane, vec![egui::Event::PointerMoved(at), button(true)]);
    draw(ctx, pane, vec![button(false)]);
}

#[test]
fn preview_sql_samples_child_then_joins() {
    let model = retail_model();
    let sql = brightfield_protocol::preview::join_preview_sql(
        &model,
        "transactions_customers",
        PREVIEW_ROWS,
    );
    // The child side is sampled in its own subquery, and the join to the whole parent comes after.
    let child = "(SELECT * FROM \"transactions\" USING SAMPLE 20 ROWS) AS child";
    let at_child = sql.find(child).unwrap_or_else(|| panic!("{sql}"));
    let at_join = sql
        .find("JOIN \"customers\" AS parent")
        .unwrap_or_else(|| panic!("{sql}"));
    assert!(at_child < at_join, "{sql}");
    assert!(
        sql.contains("ON child.\"customer_id\" = parent.\"customer_id\""),
        "{sql}"
    );
    assert!(sql.ends_with("LIMIT 20"), "{sql}");
    assert_eq!(sql.matches("USING SAMPLE").count(), 1, "{sql}");

    // Open in grid reads every child row.
    let all = brightfield_protocol::preview::join_rows_sql(&model, "transactions_customers");
    assert!(
        !all.contains("USING SAMPLE") && !all.contains("LIMIT"),
        "{all}"
    );
    assert!(
        all.contains("FROM \"transactions\" AS child LEFT JOIN"),
        "{all}"
    );

    // A table folded into another has no silver table, so its side reads the raw one through
    // silver's cast projection.
    let fold = model
        .relationships
        .iter()
        .find(|r| r.to == "categories" || r.from == "categories")
        .expect("a join to the folded categories");
    let sql = brightfield_protocol::preview::join_preview_sql(&model, &fold.name, PREVIEW_ROWS);
    assert!(sql.contains("FROM \"raw_categories\""), "{sql}");

    assert!(brightfield_protocol::preview::join_preview_sql(&model, "no_such_join", 20).is_empty());
}

/// A join's preview runs on the retail model the pane opened and ran: read before anything
/// changes the model, by a test that opens it anyway.
fn preview_runs_on_retail(pane: &mut ModelPane) {
    let joined = pane
        .model
        .relationships
        .iter()
        .find(|r| {
            model_inspector::materialised(&pane.model, &r.from)
                && model_inspector::materialised(&pane.model, &r.to)
                && r.from != r.to
        })
        .cloned()
        .expect("the model joins two of the retail tables");
    pane.focus.selected = Some(Selection::Relationship(joined.name.clone()));
    let Some(Inspected::Join(details)) = pane.inspected().cloned() else {
        panic!("a join's inspector");
    };
    let rows = details.preview.expect("the preview runs");
    assert!(!rows.rows.is_empty(), "the sample holds rows");
    assert!(rows.rows.len() <= PREVIEW_ROWS, "{}", rows.rows.len());
    let from = format!("{}.", joined.from);
    let to = format!("{}.", joined.to);
    assert!(
        rows.columns.iter().any(|c| c.starts_with(&from)),
        "{rows:?}"
    );
    assert!(rows.columns.iter().any(|c| c.starts_with(&to)), "{rows:?}");
    assert!(
        !rows.columns.iter().any(|c| c.contains("__source")),
        "lineage is left out: {:?}",
        rows.columns
    );
    // Each sampled row found its parent: the parent's key matches the child's.
    let child_key = format!("{from}{}", joined.from_columns[0]);
    let parent_key = format!("{to}{}", joined.to_columns[0]);
    for i in 0..rows.rows.len() {
        if let Some(parent) = rows.value(i, &parent_key) {
            assert_eq!(rows.value(i, &child_key), Some(parent));
        }
    }

    // The evidence is listed, and how much of the data it was measured on.
    assert_eq!(details.evidence.len(), 4, "{:?}", details.evidence);
    assert!(
        [
            "Verified on the full data",
            "Sample only",
            "Added by hand: no discovery pass has verified it"
        ]
        .contains(&details.verified.as_str()),
        "{}",
        details.verified
    );
}

#[test]
fn table_inspector_lists_failed_rows_with_lineage() {
    let mut pane = opened_retail();
    preview_runs_on_retail(&mut pane);
    // Nothing is selected again, as the open left the pane.
    pane.focus.selected = None;
    // `name` holds people's names; read as whole numbers, every one of them fails.
    let retyped = brightfield_ossie::apply(
        &pane.model,
        &Edit::Retype {
            dataset: "customers".into(),
            field: "name".into(),
            finetype: "representation.numeric.integer_number".into(),
        },
    )
    .expect("customers has a name");
    pane.save_model(retyped).expect("the save runs");
    pane.focus.selected = Some(Selection::Dataset("customers".into()));
    let Some(Inspected::Table(details)) = pane.inspected().cloned() else {
        panic!("a table's inspector");
    };
    let failed = details
        .failed
        .expect("customers has tables")
        .expect("the failures read");
    for lineage in ["__source_file", "__source_part", "__source_row"] {
        assert!(failed.columns.iter().any(|c| c == lineage), "{failed:?}");
    }
    assert!(!failed.rows.is_empty(), "the names failed");
    for i in 0..failed.rows.len() {
        assert_eq!(failed.value(i, "column"), Some("name"));
        assert!(
            failed
                .value(i, "__source_file")
                .is_some_and(|f| f.ends_with("customers.csv")),
            "{failed:?}"
        );
        let row: i64 = failed.value(i, "__source_row").unwrap().parse().unwrap();
        assert!(row >= 1);
    }
    let name = details.columns.iter().find(|c| c.name == "name").unwrap();
    assert_eq!(name.failed, failed.rows.len() as u64);
    // The catalogue's title when a bundle is staged, and the label itself without one.
    assert!(
        ["Integer Number", "representation.numeric.integer_number"].contains(&name.chip.as_str()),
        "{}",
        name.chip
    );
    assert!(details.columns.iter().all(|c| !c.name.starts_with("__")));

    // Drawn, the inspector heads with the table, lists its columns and offers Open in grid.
    let ctx = egui::Context::default();
    draw(&ctx, &mut pane, Vec::new());
    let drawn = pane.drawn().inspector.clone().expect("the inspector drew");
    assert_eq!(drawn.title, "Table customers");
    assert!(
        drawn.lines.iter().any(|l| l.starts_with("name [")),
        "{drawn:?}"
    );
    for action in [
        "Change role",
        "Leave out",
        "Retype column\u{2026}",
        "Open in grid",
    ] {
        assert!(
            drawn.actions.iter().any(|a| a == action),
            "{action}: {drawn:?}"
        );
    }
    assert_eq!(
        drawn.table,
        Some((failed.columns.clone(), failed.rows.len()))
    );
}

/// Panes over the written model made on several threads at once, as the tests that use
/// `written_retail` are: each reads the whole model, not a copy another thread is midway through
/// writing.
#[test]
fn written_retail_panes_made_at_once_each_read_the_whole_model() {
    let threads: Vec<_> = (0..8)
        .map(|_| {
            std::thread::spawn(|| {
                for _ in 0..25 {
                    assert_eq!(written_retail().model.datasets.len(), 8);
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().expect("each pane reads the whole model");
    }
}

#[test]
fn possible_join_offers_keep() {
    let mut pane = written_retail();
    let possible = pane
        .model
        .relationships
        .iter()
        .find(|r| r.meta.grade == Grade::Possible)
        .expect("the written model has a possible join")
        .name
        .clone();
    pane.focus.selected = Some(Selection::Relationship(possible.clone()));
    assert_eq!(
        pane.offered_actions(),
        vec![
            ModelAction::Keep(possible.clone()),
            ModelAction::Drop(possible.clone()),
            ModelAction::ChangeKeys(possible.clone()),
            ModelAction::ShowInFile,
            ModelAction::OpenInGrid(Selection::Relationship(possible.clone())),
        ]
    );
    let ctx = egui::Context::default();
    draw(&ctx, &mut pane, Vec::new());
    let drawn = pane.drawn().inspector.clone().expect("the inspector drew");
    assert_eq!(drawn.title, format!("Join {possible}"));
    assert_eq!(
        drawn.actions,
        [
            "Keep",
            "Drop",
            "Change keys\u{2026}",
            "Show in file",
            "Open in grid"
        ]
    );
    assert!(drawn
        .lines
        .iter()
        .any(|l| l == "Grade: possible, found by discovery"));
}

#[test]
fn likely_join_does_not_offer_keep() {
    let mut pane = written_retail();
    pane.focus.selected = Some(Selection::Relationship("transactions_customers".into()));
    let offered = pane.offered_actions();
    assert!(!offered.contains(&ModelAction::Keep("transactions_customers".into())));
    assert_eq!(
        offered.first(),
        Some(&ModelAction::Drop("transactions_customers".into()))
    );
    let ctx = egui::Context::default();
    draw(&ctx, &mut pane, Vec::new());
    let drawn = pane.drawn().inspector.clone().expect("the inspector drew");
    assert!(!drawn.actions.iter().any(|a| a == "Keep"), "{drawn:?}");
    assert!(drawn.lines.iter().any(|l| l == "Verified on the full data"));
    // No database stands behind this pane, and the preview says so rather than drawing nothing.
    assert!(
        drawn
            .lines
            .iter()
            .any(|l| l.starts_with("Could not read the rows")),
        "{drawn:?}"
    );
}

#[test]
fn a_list_row_selects_and_the_rest_dims() {
    let mut pane = written_retail();
    pane.view = ModelView::List;
    let ctx = egui::Context::default();
    draw(&ctx, &mut pane, Vec::new());
    assert!(pane.drawn().inspector.is_none(), "nothing selected yet");
    assert!(pane.drawn().list_lit.iter().all(|lit| *lit));
    let row = pane
        .drawn()
        .body
        .iter()
        .position(|line| line.contains(" · promo_codes"))
        .expect("promo_codes has a row");
    let at = pane.drawn().list_rows[row].center();
    click(&ctx, &mut pane, at);
    assert_eq!(
        pane.focus.selected,
        Some(Selection::Dataset("promo_codes".into()))
    );
    draw(&ctx, &mut pane, Vec::new());
    let drawn = pane.drawn().clone();
    // promo_codes joins nothing, so it alone stays lit.
    for (i, lit) in drawn.list_lit.iter().enumerate() {
        assert_eq!(*lit, i == row, "{}", drawn.body[i]);
    }
    assert_eq!(
        drawn.inspector.map(|i| i.title),
        Some("Table promo_codes".to_string())
    );
    // The diagram shares the selection: switching views keeps it and its inspector.
    pane.view = ModelView::Diagram;
    draw(&ctx, &mut pane, Vec::new());
    assert_eq!(
        pane.drawn().inspector.as_ref().map(|i| i.title.as_str()),
        Some("Table promo_codes")
    );
}

#[test]
fn the_inspectors_actions_change_the_model_through_the_pane() {
    let mut pane = opened_retail();
    let dir = pane.protocol.dir.clone();
    let dropped = pane.model.relationships[0].name.clone();
    pane.focus.selected = Some(Selection::Relationship(dropped.clone()));
    assert!(matches!(
        pane.dispatch(ModelAction::Drop(dropped.clone())),
        Dispatched::Done(_)
    ));
    let written =
        brightfield_ossie::read(&std::fs::read_to_string(dir.join("model.ossie.yaml")).unwrap())
            .unwrap();
    assert!(!written.relationships.iter().any(|r| r.name == dropped));
    assert!(written.meta.rejected.iter().any(|r| r.name == dropped));
    assert_eq!(pane.focus.selected, None, "the dropped join is let go");

    let table = pane.model.datasets[0].name.clone();
    assert!(matches!(
        pane.dispatch(ModelAction::ChangeRole {
            dataset: table.clone(),
            role: brightfield_ossie::Role::Bridge,
        }),
        Dispatched::Done(_)
    ));
    let d = pane
        .model
        .datasets
        .iter()
        .find(|d| d.name == table)
        .unwrap();
    assert_eq!(d.meta.role, brightfield_ossie::Role::Bridge);
    assert_eq!(d.meta.decided_by, brightfield_ossie::DecidedBy::Analyst);

    // The actions that need a choice open a picker, and change nothing yet.
    let joined = pane.model.relationships[0].name.clone();
    let before = pane.model.clone();
    for asks in [
        ModelAction::ChangeKeys(joined),
        ModelAction::FoldInto("customer_segments".into()),
        ModelAction::RetypeColumn(table.clone()),
    ] {
        assert!(
            matches!(pane.dispatch(asks.clone()), Dispatched::Picking(_)),
            "{asks:?}"
        );
        assert!(pane.picker().is_some(), "{asks:?}");
    }
    assert_eq!(pane.model, before);
    assert!(matches!(
        pane.dispatch(ModelAction::ChangeKeys("x".into())),
        Dispatched::Failed(_)
    ));
    assert!(matches!(
        pane.dispatch(ModelAction::Keep("no_such_join".into())),
        Dispatched::Failed(_)
    ));
    pane.dispatch(ModelAction::ShowInFile);
    assert_eq!(pane.view, ModelView::File);
}

/// One headless window that opened the retail extract into the model pane.
struct Window {
    app: MeridianApp,
    ctx: egui::Context,
}

impl Window {
    fn over_retail() -> Self {
        let mut win = Self {
            app: MeridianApp::headless(Boot::empty(), Mode::Light).running_with(Some(runner())),
            ctx: egui::Context::default(),
        };
        win.frame(Vec::new());
        win.app
            .open_path_knowing(&win.ctx, &retail().to_string_lossy(), &[]);
        let pane = win.app.model_pane_mut().expect("the folder opens a model");
        // The open's full pass lands before the test's model is saved over it.
        pane.finish_discovery();
        pane.save_model(retail_model())
            .expect("the written model runs");
        win.frame(Vec::new());
        win
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
    }
}

fn folders_in(dir: &Path) -> usize {
    std::fs::read_dir(dir).map_or(0, |d| d.flatten().filter(|e| e.path().is_dir()).count())
}

#[test]
fn open_in_grid_shows_silver_rows() {
    // Held throughout, so the counts below see only the folders this test's window makes.
    let _held = folder_lock();
    let mut win = Window::over_retail();
    let dir = win.app.model_pane().unwrap().protocol.dir.clone();
    let folders = folders_in(&own_dir());
    let silver = model_inspector::query(&dir, "SELECT count(*) AS n FROM \"transactions\"")
        .expect("the silver table reads");
    let rows: u64 = silver.value(0, "n").unwrap().parse().unwrap();
    assert!(rows > 0);

    let ctx = win.ctx.clone();
    win.app.perform_model_action(
        &ctx,
        ModelAction::OpenInGrid(Selection::Dataset("transactions".into())),
    );
    win.frame(Vec::new());
    win.frame(Vec::new());
    let pane = win
        .app
        .model_pane()
        .expect("the pane is kept behind the grid");
    assert_eq!(pane.protocol.dir, dir);
    assert_eq!(
        win.app
            .chart_doc()
            .grid_drawn()
            .expect("the grid drew")
            .rows,
        rows,
        "the grid holds every silver row"
    );
    assert!(!win.app.front_door_is_live());

    // Back to the model: the same pane over the same folder, and no new Protocol made.
    assert!(win.app.back_to_model());
    win.frame(Vec::new());
    let pane = win.app.model_pane().expect("the pane is back");
    assert_eq!(pane.protocol.dir, dir);
    assert_eq!(
        pane.drawn().view,
        Some(ModelView::Diagram),
        "it draws again"
    );
    assert_eq!(folders_in(&own_dir()), folders, "no second Protocol folder");

    // A join opens its joined rows, and Esc is the way back.
    let join = pane
        .model
        .relationships
        .iter()
        .find(|r| {
            model_inspector::materialised(&pane.model, &r.from)
                && model_inspector::materialised(&pane.model, &r.to)
        })
        .expect("a join between two tables")
        .name
        .clone();
    assert!(win
        .app
        .open_model_in_grid(&ctx, &Selection::Relationship(join)));
    win.frame(Vec::new());
    win.frame(Vec::new());
    assert!(
        win.app
            .chart_doc()
            .grid_drawn()
            .expect("the grid drew")
            .rows
            > 0
    );
    win.frame(vec![egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    win.frame(Vec::new());
    assert_eq!(
        win.app.model_pane().and_then(|p| p.drawn().view),
        Some(ModelView::Diagram)
    );
    assert!(win.app.chart_doc().grid_drawn().is_none());
    assert_eq!(folders_in(&own_dir()), folders);
}

/// Draw `pane` as the list, click the row whose text contains `needle`, and draw it again.
fn click_list_row(ctx: &egui::Context, pane: &mut ModelPane, needle: &str) {
    pane.view = ModelView::List;
    draw(ctx, pane, Vec::new());
    let row = pane
        .drawn()
        .body
        .iter()
        .position(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("no row with {needle:?}: {:?}", pane.drawn().body));
    let at = pane.drawn().list_rows[row].center();
    click(ctx, pane, at);
    draw(ctx, pane, Vec::new());
}

/// Click the inspector's button reading `label`, and answer the actions it chose.
fn click_button(ctx: &egui::Context, pane: &mut ModelPane, label: &str) -> Vec<ModelAction> {
    let drawn = pane.drawn().inspector.clone().expect("the inspector drew");
    let at = drawn
        .actions
        .iter()
        .filter(|a| *a != "Change role")
        .position(|a| a == label)
        .unwrap_or_else(|| panic!("no {label:?} button: {:?}", drawn.actions));
    click(ctx, pane, drawn.button_rects[at].center());
    pane.take_actions()
}

#[test]
fn a_folded_table_is_selected_from_the_list_and_unfolded() {
    let mut pane = opened_retail();
    let ctx = egui::Context::default();
    click_list_row(&ctx, &mut pane, "categories · folded into products");
    assert_eq!(
        pane.focus.selected,
        Some(Selection::Dataset("categories".into()))
    );
    let drawn = pane.drawn().inspector.clone().expect("the inspector drew");
    assert_eq!(drawn.title, "Table categories");
    assert!(
        drawn.lines.iter().any(|l| l == "Folded into products"),
        "{drawn:?}"
    );
    let chosen = click_button(&ctx, &mut pane, "Unfold categories");
    assert_eq!(chosen, vec![ModelAction::Unfold("categories".into())]);
    for action in chosen {
        assert!(matches!(pane.dispatch(action), Dispatched::Done(_)));
    }
    let categories = pane
        .model
        .datasets
        .iter()
        .find(|d| d.name == "categories")
        .unwrap();
    assert_eq!(categories.meta.folded_into, None);
    // Unfolded, it has a row of its own in the list.
    draw(&ctx, &mut pane, Vec::new());
    assert!(
        pane.drawn()
            .body
            .iter()
            .any(|l| l.contains(" · categories · ") && !l.contains("folded into")),
        "{:?}",
        pane.drawn().body
    );
}

#[test]
fn a_hosts_inspector_unfolds_each_folded_table() {
    let mut pane = written_retail();
    pane.focus.selected = Some(Selection::Dataset("products".into()));
    let ctx = egui::Context::default();
    draw(&ctx, &mut pane, Vec::new());
    let drawn = pane.drawn().inspector.clone().expect("the inspector drew");
    assert!(
        drawn.actions.iter().any(|a| a == "Unfold categories"),
        "{drawn:?}"
    );
    assert!(drawn.actions.iter().any(|a| a == "Fold into\u{2026}"));
}

#[test]
fn a_left_out_table_is_selected_from_the_list_and_offers_include() {
    let mut pane = written_retail();
    pane.model = brightfield_ossie::apply(
        &pane.model,
        &Edit::Exclude {
            dataset: "promo_codes".into(),
        },
    )
    .unwrap();
    let ctx = egui::Context::default();
    click_list_row(&ctx, &mut pane, "left out · promo_codes");
    assert_eq!(
        pane.focus.selected,
        Some(Selection::Dataset("promo_codes".into()))
    );
    let drawn = pane.drawn().inspector.clone().expect("the inspector drew");
    assert_eq!(drawn.title, "Table promo_codes");
    assert!(drawn.lines.iter().any(|l| l == "Left out of the model"));
    assert!(!drawn.actions.iter().any(|a| a == "Leave out"), "{drawn:?}");
    let chosen = click_button(&ctx, &mut pane, "Include");
    assert_eq!(chosen, vec![ModelAction::Include("promo_codes".into())]);
}

#[test]
fn a_fold_joins_preview_casts_the_folded_side() {
    // The retail extract with a category key that is no number, so the raw key column is text.
    let dir = scratch().join("retail-n-a");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for entry in std::fs::read_dir(retail()).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".csv") {
            std::fs::copy(entry.path(), dir.join(&name)).unwrap();
        }
    }
    let categories = dir.join("categories.csv");
    let mut text = std::fs::read_to_string(&categories).unwrap();
    text.push_str("n/a,Unknown\n");
    std::fs::write(&categories, text).unwrap();

    // Both sides' key typed as a whole number: silver casts it, and `n/a` reads NULL.
    let mut model = retail_model();
    for dataset in ["products", "categories"] {
        model = brightfield_ossie::apply(
            &model,
            &Edit::Retype {
                dataset: dataset.into(),
                field: "category_id".into(),
                finetype: "representation.numeric.integer_number".into(),
            },
        )
        .unwrap();
    }
    let mut pane = opened(&dir, model);
    let fold = pane
        .model
        .relationships
        .iter()
        .find(|r| r.from == "products" && r.to == "categories")
        .expect("the fold join")
        .name
        .clone();
    pane.focus.selected = Some(Selection::Relationship(fold));
    let Some(Inspected::Join(details)) = pane.inspected().cloned() else {
        panic!("a join's inspector");
    };
    let rows = details.preview.expect("the preview runs despite the n/a");
    assert_eq!(rows.rows.len(), 5, "every product is sampled: {rows:?}");
    for i in 0..rows.rows.len() {
        // Every product's category is found: the keys compare as silver casts them.
        assert!(rows.value(i, "categories.name").is_some(), "{rows:?}");
        assert_eq!(
            rows.value(i, "categories.category_id"),
            rows.value(i, "products.category_id")
        );
    }
}

impl Window {
    /// Open the inspector rail with ⌘⌥B, where it is shut.
    fn open_inspector(&mut self) {
        use brightfield_workbench::arrangement::INSPECTOR_RAIL;
        if !self.app.rail_is_collapsed(INSPECTOR_RAIL) {
            return;
        }
        self.toggle_inspector();
        assert!(
            !self.app.rail_is_collapsed(INSPECTOR_RAIL),
            "the rail opened"
        );
    }

    /// Shut or open the inspector rail with ⌘⌥B.
    fn toggle_inspector(&mut self) {
        let modifiers = egui::Modifiers {
            alt: true,
            command: true,
            mac_cmd: cfg!(target_os = "macos"),
            ctrl: !cfg!(target_os = "macos"),
            ..Default::default()
        };
        self.frame(vec![egui::Event::Key {
            key: egui::Key::B,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }]);
        self.frame(Vec::new());
    }

    /// The two frames of a click at `at`, then one to settle.
    fn click(&mut self, at: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(vec![egui::Event::PointerMoved(at), button(true)]);
        self.frame(vec![button(false)]);
        self.frame(Vec::new());
    }

    /// The Column section's retype row, when it lists one.
    fn retype_row(&self) -> Option<brightfield_shell::inspector::ColumnCommand> {
        self.app
            .inspector_column_commands()
            .into_iter()
            .find(|c| c.verb == brightfield_shell::inspector::RETYPE_COLUMN)
    }
}

/// The type a column of names cannot be cast to, so its retype is seen in the model and in the
/// failures it makes.
const INTEGER: &str = "representation.numeric.integer_number";

/// **The inspector retypes the grid's column in the model behind it.** Over the rows of a table
/// the model pane opened, the Column section lists Retype column for the selected column, with no
/// key, since ⇧T is the pane's. It opens the picker on that column and the type the model gives
/// it, in view in the rail, and Retype writes the type into the model and opens the table's rows again with the column
/// still selected.
#[test]
fn the_inspector_retypes_the_grids_column_in_the_model() {
    use brightfield_shell::model_inspector::ModelPicker;
    let _held = folder_lock();
    let mut win = Window::over_retail();
    let ctx = win.ctx.clone();
    assert!(win
        .app
        .open_model_in_grid(&ctx, &Selection::Dataset("customers".into())));
    win.frame(Vec::new());
    win.open_inspector();
    win.app.chart_doc_mut().select_column("name");
    win.frame(Vec::new());
    assert!(
        win.app.chart_doc().selected_column().is_some(),
        "the dashboard selected name"
    );

    let row = win
        .retype_row()
        .expect("retype is listed over the model's rows");
    assert_eq!(row.unavailable, None, "name is one of customers' columns");
    assert_eq!(row.key, None, "the pane's key is not shown on the grid");

    assert!(win.app.retype_selected_column(&ctx), "the picker opened");
    win.frame(Vec::new());
    let retype = win.app.inspector_retype();
    let Some(ModelPicker::Retype { dataset, field, .. }) = retype.picker() else {
        panic!("a retype picker: {:?}", retype.picker());
    };
    assert_eq!((dataset.as_str(), field.as_str()), ("customers", "name"));

    retype.with_picker(|picker| {
        if let ModelPicker::Retype { finetype, .. } = picker {
            *finetype = INTEGER.to_string();
        }
    });
    // The picker scrolls itself into view over the frames after it opens.
    for _ in 0..8 {
        win.frame(Vec::new());
    }
    let drawn = win.app.inspector_retype().drawn();
    let at = drawn
        .picker
        .iter()
        .position(|label| label == "Retype")
        .unwrap_or_else(|| panic!("no Retype button: {drawn:?}"));
    let button = drawn.picker_rects[at];
    let rail = win
        .app
        .region_rect(brightfield_workbench::arrangement::INSPECTOR_RAIL)
        .expect("the rail drew");
    assert!(
        rail.contains(button.center()),
        "the Retype button {button:?} is outside the rail {rail:?}"
    );
    win.click(button.center());

    let pane = win
        .app
        .model_pane()
        .expect("the pane is kept behind the grid");
    let typed = pane
        .model
        .datasets
        .iter()
        .find(|d| d.name == "customers")
        .and_then(|d| d.fields.iter().find(|f| f.name == "name"))
        .and_then(|f| f.meta.finetype.clone());
    assert_eq!(
        typed.as_deref(),
        Some(INTEGER),
        "the model holds the new type; {} toasts, the pane says {:?}, picker {:?}",
        win.app.toasts().len(),
        pane.status(),
        win.app.inspector_retype().picker()
    );
    assert!(
        win.app.inspector_retype().picker().is_none(),
        "the picker closed"
    );
    assert!(win.app.is_model_behind_grid(), "the grid is up again");
    assert_eq!(
        win.app.chart_doc().selected_column_name(),
        Some("name"),
        "the column is still selected"
    );
}

/// **Over a join's rows the retype row is greyed** with the sentence saying it needs one table's,
/// and the picker does not open. With no model behind the grid the row is not listed at all
/// (`what_can_be_done_lists_the_columns_commands_with_their_keys`).
#[test]
fn the_retype_row_needs_one_tables_rows() {
    let _held = folder_lock();
    let mut win = Window::over_retail();
    let ctx = win.ctx.clone();
    let pane = win.app.model_pane().unwrap();
    let join = pane
        .model
        .relationships
        .iter()
        .find(|r| {
            model_inspector::materialised(&pane.model, &r.from)
                && model_inspector::materialised(&pane.model, &r.to)
        })
        .expect("a join between two tables")
        .name
        .clone();
    assert!(win
        .app
        .open_model_in_grid(&ctx, &Selection::Relationship(join)));
    win.frame(Vec::new());
    win.open_inspector();
    let column = win
        .app
        .chart_doc()
        .tile_columns()
        .first()
        .expect("the join's rows have a tile")
        .column
        .clone();
    win.app.chart_doc_mut().select_column(&column);
    win.frame(Vec::new());
    let row = win
        .retype_row()
        .expect("retype is listed over the model's rows");
    assert_eq!(
        row.unavailable.as_deref(),
        Some(brightfield_shell::window::RETYPE_NEEDS_A_TABLE)
    );
    assert!(!win.app.retype_selected_column(&ctx), "nothing opened");
    assert!(win.app.inspector_retype().picker().is_none());
}

/// **The retype picker closes when another column is selected**, rather than retyping the column
/// it opened on from under another column's description.
#[test]
fn the_retype_picker_closes_when_another_column_is_selected() {
    let _held = folder_lock();
    let mut win = Window::over_retail();
    let ctx = win.ctx.clone();
    assert!(win
        .app
        .open_model_in_grid(&ctx, &Selection::Dataset("customers".into())));
    win.frame(Vec::new());
    win.app.chart_doc_mut().select_column("name");
    win.frame(Vec::new());
    assert!(win.app.retype_selected_column(&ctx), "the picker opened");
    win.frame(Vec::new());
    assert_eq!(
        win.app.inspector_retype().opened_on().as_deref(),
        Some("name")
    );
    let other = win
        .app
        .chart_doc()
        .tile_columns()
        .iter()
        .map(|c| c.column.clone())
        .find(|c| c != "name")
        .expect("customers has another tiled column");
    win.app.chart_doc_mut().select_column(&other);
    win.frame(Vec::new());
    assert!(
        win.app.inspector_retype().picker().is_none(),
        "the picker stayed open on name with {other} selected"
    );
}

/// **Closing Retype's picker puts the rail back as the reader left it**:
/// shut, on Columns, with the Column section at the reader's setting,
/// whether a type was chosen or another column was selected instead.
#[test]
fn closing_the_retype_picker_puts_the_rail_back() {
    use brightfield_shell::inspector::Section;
    use brightfield_shell::model_inspector::ModelPicker;
    use brightfield_shell::window::RightRailTab;
    use brightfield_workbench::arrangement::INSPECTOR_RAIL;
    for choose in [true, false] {
        let _held = folder_lock();
        let mut win = Window::over_retail();
        let ctx = win.ctx.clone();
        assert!(win
            .app
            .open_model_in_grid(&ctx, &Selection::Dataset("customers".into())));
        win.frame(Vec::new());
        win.app.set_right_rail_tab(RightRailTab::Columns);
        if !win.app.rail_is_collapsed(INSPECTOR_RAIL) {
            win.toggle_inspector();
        }
        win.app.chart_doc_mut().select_column("name");
        win.frame(Vec::new());
        assert!(win.app.rail_is_collapsed(INSPECTOR_RAIL));
        assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);

        assert!(win.app.retype_selected_column(&ctx), "the picker opened");
        win.frame(Vec::new());
        assert!(
            !win.app.rail_is_collapsed(INSPECTOR_RAIL),
            "the rail opened"
        );
        assert_eq!(win.app.right_rail_tab(), RightRailTab::Inspector);
        assert_eq!(win.app.inspector_section_set(Section::Column), Some(true));

        if choose {
            win.app.inspector_retype().with_picker(|picker| {
                if let ModelPicker::Retype { finetype, .. } = picker {
                    *finetype = INTEGER.to_string();
                }
            });
            for _ in 0..8 {
                win.frame(Vec::new());
            }
            let drawn = win.app.inspector_retype().drawn();
            let at = drawn
                .picker
                .iter()
                .position(|label| label == "Retype")
                .unwrap_or_else(|| panic!("no Retype button: {drawn:?}"));
            win.click(drawn.picker_rects[at].center());
        } else {
            let other = win
                .app
                .chart_doc()
                .tile_columns()
                .iter()
                .map(|c| c.column.clone())
                .find(|c| c != "name")
                .expect("customers has another tiled column");
            win.app.chart_doc_mut().select_column(&other);
        }
        for _ in 0..4 {
            win.frame(Vec::new());
        }
        assert!(
            win.app.inspector_retype().picker().is_none(),
            "choose {choose}: the picker closed"
        );
        assert!(
            win.app.rail_is_collapsed(INSPECTOR_RAIL),
            "choose {choose}: the rail stayed open"
        );
        assert_eq!(
            win.app.right_rail_tab(),
            RightRailTab::Columns,
            "choose {choose}: canvas {:?}, selected {:?}",
            win.app.canvas_holds(),
            win.app.protocol_model().selected()
        );
        assert_eq!(
            win.app.inspector_section_set(Section::Column),
            None,
            "choose {choose}: the Column section was left as Retype set it"
        );
    }
}

/// **An ask that ends while Retype's picker is open leaves the rail open** on
/// Inspector with the Column section open; closing the picker then puts the
/// rail back, shut, on Columns. The overlapping ask is the check form, which
/// opens over the model's rows and leaves the picker standing.
#[test]
fn an_ask_ending_under_an_open_retype_leaves_the_rail_open() {
    use brightfield_shell::inspector::Section;
    use brightfield_shell::window::RightRailTab;
    use brightfield_workbench::arrangement::INSPECTOR_RAIL;
    let _held = folder_lock();
    let mut win = Window::over_retail();
    let ctx = win.ctx.clone();
    assert!(win
        .app
        .open_model_in_grid(&ctx, &Selection::Dataset("customers".into())));
    win.frame(Vec::new());
    win.app.set_right_rail_tab(RightRailTab::Columns);
    if !win.app.rail_is_collapsed(INSPECTOR_RAIL) {
        win.toggle_inspector();
    }
    win.app.chart_doc_mut().select_column("name");
    win.frame(Vec::new());
    assert!(win.app.retype_selected_column(&ctx), "the picker opened");
    win.frame(Vec::new());

    assert!(win.app.start_check_form(&ctx), "the check form opened");
    win.frame(Vec::new());
    assert!(win.app.making_check().is_some());
    assert!(
        win.app.inspector_retype().picker().is_some(),
        "the check form closed the picker, so the asks do not overlap"
    );
    win.app.drop_check_form(&ctx);
    for _ in 0..3 {
        win.frame(Vec::new());
    }
    assert!(win.app.inspector_retype().picker().is_some());
    assert!(
        !win.app.rail_is_collapsed(INSPECTOR_RAIL),
        "the check form's end shut the rail under the open picker"
    );
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Inspector);
    assert_eq!(win.app.inspector_section_set(Section::Column), Some(true));

    let other = win
        .app
        .chart_doc()
        .tile_columns()
        .iter()
        .map(|c| c.column.clone())
        .find(|c| c != "name")
        .expect("customers has another tiled column");
    win.app.chart_doc_mut().select_column(&other);
    for _ in 0..3 {
        win.frame(Vec::new());
    }
    assert!(win.app.inspector_retype().picker().is_none());
    assert!(win.app.rail_is_collapsed(INSPECTOR_RAIL));
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    assert_eq!(win.app.inspector_section_set(Section::Column), None);
}

/// **Retype chosen from a menu shows its picker, or opens nothing.** With the inspector rail shut
/// and the Column section closed, it opens both, so the picker is drawn; with no column selected
/// it opens no picker.
#[test]
fn retype_from_a_menu_opens_the_rail_and_section_or_nothing() {
    use brightfield_shell::inspector::Section;
    use brightfield_workbench::arrangement::INSPECTOR_RAIL;
    let _held = folder_lock();
    let mut win = Window::over_retail();
    let ctx = win.ctx.clone();
    assert!(win
        .app
        .open_model_in_grid(&ctx, &Selection::Dataset("customers".into())));
    win.frame(Vec::new());
    assert!(
        !win.app.retype_selected_column(&ctx),
        "the picker opened with no column selected"
    );
    assert!(win.app.inspector_retype().picker().is_none());

    win.open_inspector();
    win.app.chart_doc_mut().select_column("name");
    win.app
        .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);
    win.frame(Vec::new());
    let column_open = |win: &Window| {
        win.app
            .inspector_sections()
            .iter()
            .any(|(section, open)| *section == Section::Column && *open)
    };
    assert!(column_open(&win), "the Column section is drawn open");
    win.app.toggle_inspector_section(Section::Column);
    win.frame(Vec::new());
    assert!(!column_open(&win), "the Column section closed");
    // Shut, and on its Columns tab, the rail draws no Column section; Retype
    // opens the rail on its Inspector tab.
    win.app
        .set_right_rail_tab(brightfield_shell::window::RightRailTab::Columns);
    win.toggle_inspector();
    assert!(win.app.rail_is_collapsed(INSPECTOR_RAIL), "the rail shut");

    assert!(win.app.retype_selected_column(&ctx), "the picker opened");
    win.frame(Vec::new());
    assert!(
        !win.app.rail_is_collapsed(INSPECTOR_RAIL),
        "the rail opened"
    );
    assert_eq!(
        win.app.right_rail_tab(),
        brightfield_shell::window::RightRailTab::Inspector
    );
    assert!(
        column_open(&win),
        "the Column section opened: {:?}",
        win.app.inspector_sections()
    );
    assert!(
        !win.app.inspector_retype().drawn().picker.is_empty(),
        "the picker drew"
    );
}

/// Open the Columns tab's card for `column` and put it on `log`, then frames until its
/// picture is binned again or the card says why it cannot. Answers the card.
fn log_card_of(
    win: &mut Window,
    column: &str,
) -> brightfield_shell::column_explorer::NumericCardDrawn {
    use brightfield_shell::column_explorer::{CardParts, Picture};
    use brightfield_shell::grid_scale::GridScale;
    let card = |win: &Window| {
        win.app
            .column_explorer_drawn()
            .and_then(|drawn| drawn.cards.iter().find(|card| card.column == column))
            .and_then(|card| match &card.parts {
                CardParts::Numeric(numeric) => Some(numeric.clone()),
                _ => None,
            })
    };
    let row = win
        .app
        .column_explorer_drawn()
        .and_then(|drawn| drawn.rows.iter().find(|row| row.column == column))
        .unwrap_or_else(|| panic!("no row for {column}: {:?}", win.app.column_explorer_said()))
        .name_rect
        .center();
    win.click(row);
    let log = card(win)
        .expect("the card opened")
        .switch
        .iter()
        .find(|(scale, _)| *scale == GridScale::Log)
        .expect("the switch offers log")
        .1
        .center();
    win.click(log);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        win.frame(Vec::new());
        let drawn = card(win).expect("the card stays open");
        if matches!(drawn.picture, Picture::Rebinned(_))
            || drawn.note.as_deref().is_some_and(|n| {
                n.starts_with("Could not")
                    || n.contains(brightfield_shell::explorer_rebin::NO_CONNECTION_HELD)
            })
        {
            return drawn;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the log picture never landed: {:?}",
            drawn.note
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// **A card on `log` reads a model table's rows again, and a join's.** Each opens in the
/// grid from a snapshot of its rows in the Protocol's `.grid` folder, which the window's
/// session loads, so the card is binned again over those rows and reads them from that file.
#[test]
fn a_log_card_reads_a_model_tables_rows_and_a_joins() {
    use brightfield_shell::column_explorer::Picture;
    let _held = folder_lock();
    let mut win = Window::over_retail();
    let ctx = win.ctx.clone();
    let dir = win.app.model_pane().unwrap().protocol.dir.clone();
    assert!(win
        .app
        .open_model_in_grid(&ctx, &Selection::Dataset("transactions".into())));
    win.frame(Vec::new());
    win.await_columns_tab("amount");
    let table = log_card_of(&mut win, "amount");
    assert_eq!(
        table.picture,
        Picture::Rebinned(brightfield_engine::RebinScale::Log),
        "{:?}",
        table.note
    );
    let (rows, included) = kept_rebin(&win, "amount");
    assert_eq!(rows.data, snapshot_of(&dir, "transactions"));
    assert_eq!(
        win.app.protocol_model().source().map(|s| s.data.clone()),
        Some(rows.data.clone()),
        "the grid's rows and the card's are one file"
    );
    assert!(included.is_some_and(|n| n > 0), "{included:?}");

    assert!(win.app.back_to_model());
    win.frame(Vec::new());
    let (join, tx_is_left) = join_over_transactions(&win);
    let amount_col = if tx_is_left {
        "amount"
    } else {
        "transactions_amount"
    };
    assert!(win
        .app
        .open_model_in_grid(&ctx, &Selection::Relationship(join.clone())));
    win.frame(Vec::new());
    let step_name = win
        .app
        .model_pane()
        .and_then(|p| p.model.relationships.iter().find(|r| r.name == join))
        .and_then(|r| r.meta.materialised_step.clone())
        .expect("opening a relationship materialises a step in model.ossie.yaml");
    assert!(
        arc::spec::Manifest::load(&dir)
            .expect("manifest loads")
            .top_level_steps()
            .iter()
            .any(|s| s.name == step_name),
        "materialised join step {step_name} is recorded in arcform.yaml"
    );
    assert!(
        win.app.chart_doc().views_are_steps(),
        "materialised join opens as a first-class Spine step with views_are_steps = true"
    );
    win.await_columns_tab(amount_col);
    let started = win.app.explorer_rebins().started();
    let joined = log_card_of(&mut win, amount_col);
    assert_eq!(
        joined.picture,
        Picture::Rebinned(brightfield_engine::RebinScale::Log),
        "{:?}",
        joined.note
    );
    assert_eq!(
        win.app.explorer_rebins().started(),
        started + 1,
        "one read over the join's rows"
    );
    let (rows, included) = kept_rebin(&win, amount_col);
    assert_eq!(rows.data, snapshot_of(&dir, &step_name));
    assert_eq!(
        win.app.protocol_model().source().map(|s| s.data.clone()),
        Some(rows.data.clone()),
        "the grid's rows and the card's are one file"
    );
    let positive = parquet_count(&rows.data, &format!("\"{amount_col}\" > 0"));
    assert_eq!(
        included,
        Some(positive),
        "the bins cover the join's positive amounts"
    );
}

/// **A `where` over a model table's grid is measured over the rows it keeps**: the header
/// band and the Columns tab count the snapshot's rows the condition keeps, not the table's.
#[test]
fn a_where_over_a_model_tables_grid_measures_the_rows_it_keeps() {
    let _held = folder_lock();
    let mut win = Window::over_retail();
    let ctx = win.ctx.clone();
    let dir = win.app.model_pane().unwrap().protocol.dir.clone();
    assert!(win
        .app
        .open_model_in_grid(&ctx, &Selection::Dataset("transactions".into())));
    win.frame(Vec::new());
    win.await_columns_tab("amount");
    let file = snapshot_of(&dir, "transactions");
    win.assert_where_measures(&file, "quantity > 1", "amount");
}

/// **A `where` over a materialised join's grid is measured over the rows it keeps**, as a table's is.
#[test]
fn a_where_over_a_joins_grid_measures_the_rows_it_keeps() {
    let _held = folder_lock();
    let mut win = Window::over_retail();
    let ctx = win.ctx.clone();
    let dir = win.app.model_pane().unwrap().protocol.dir.clone();
    let (join, tx_is_left) = join_over_transactions(&win);
    let amount_col = if tx_is_left {
        "amount"
    } else {
        "transactions_amount"
    };
    let qty_col = if tx_is_left {
        "quantity"
    } else {
        "transactions_quantity"
    };
    assert!(win
        .app
        .open_model_in_grid(&ctx, &Selection::Relationship(join.clone())));
    win.frame(Vec::new());
    let step_name = win
        .app
        .model_pane()
        .and_then(|p| p.model.relationships.iter().find(|r| r.name == join))
        .and_then(|r| r.meta.materialised_step.clone())
        .expect("opening a relationship materialises a step in model.ossie.yaml");
    win.await_columns_tab(amount_col);
    let file = snapshot_of(&dir, &step_name);
    win.assert_where_measures(&file, &format!("\"{qty_col}\" > 1"), amount_col);
}

/// The file the grid's rows of the model table or materialised step `name` are snapshotted to.
fn snapshot_of(dir: &Path, name: &str) -> PathBuf {
    dir.join(".grid").join(format!("{name}.parquet"))
}

/// How many of the rows in the Parquet file at `file` meet `condition`.
fn parquet_count(file: &Path, condition: &str) -> u64 {
    let conn = duckdb::Connection::open_in_memory().expect("open DuckDB");
    let n: i64 = conn
        .query_row(
            &format!("SELECT count(*) FROM read_parquet(?) WHERE {condition}"),
            [file.display().to_string()],
            |row| row.get(0),
        )
        .expect("count the rows");
    u64::try_from(n).expect("a count")
}

/// The rows a kept `log` answer for `column` read, and how many values it binned.
fn kept_rebin(
    win: &Window,
    column: &str,
) -> (brightfield_shell::explorer_rebin::SessionRows, Option<u64>) {
    win.app
        .explorer_rebins()
        .kept()
        .find(|(key, _)| key.column == column)
        .map(|(key, answer)| (key.rows.clone(), answer.as_ref().map(|r| r.included).ok()))
        .unwrap_or_else(|| panic!("no answer is kept for {column}"))
}

/// The model's join over `transactions` and another table with rows of its own,
/// paired with whether `transactions` is the left (`from`) side of the join.
fn join_over_transactions(win: &Window) -> (String, bool) {
    let pane = win.app.model_pane().expect("the pane is kept");
    let rel = pane
        .model
        .relationships
        .iter()
        .find(|r| {
            model_inspector::materialised(&pane.model, &r.from)
                && model_inspector::materialised(&pane.model, &r.to)
                && (r.from == "transactions" || r.to == "transactions")
        })
        .expect("a join over transactions");
    (rel.name.clone(), rel.from == "transactions")
}

impl Window {
    /// Open the right rail on its Columns tab and frame until it lists `column`.
    fn await_columns_tab(&mut self, column: &str) {
        use brightfield_shell::window::RightRailTab;
        self.open_inspector();
        if self.app.right_rail_tab() != RightRailTab::Columns {
            self.app.set_right_rail_tab(RightRailTab::Columns);
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while self
            .app
            .column_explorer_drawn()
            .is_none_or(|drawn| !drawn.rows.iter().any(|row| row.column == column))
        {
            assert!(
                std::time::Instant::now() < deadline,
                "the Columns tab never listed {column}: {:?}",
                self.app.column_explorer_said()
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
            self.frame(Vec::new());
        }
    }

    /// Keep `condition` as the grid's `where`, frame until the band has read the rows it
    /// keeps, and check the band and the Columns tab count those rows of `file` in `column`.
    fn assert_where_measures(&mut self, file: &Path, condition: &str, column: &str) {
        let all = parquet_count(file, "true");
        let kept = parquet_count(file, condition);
        assert!(
            kept > 0 && kept < all,
            "fixture check: {kept} of {all} rows kept"
        );
        self.app
            .chart_doc_mut()
            .apply_grid_view(brightfield_engine::RowsView {
                condition: Some(condition.to_owned()),
                order: None,
            });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        loop {
            self.frame(Vec::new());
            if self.app.chart_doc().grid_band_condition() == Some(condition) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the band never measured the kept rows; the tab says {:?}",
                self.app.column_explorer_said()
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        self.frame(Vec::new());
        let band = self.app.chart_doc().grid_band_facts();
        assert_eq!(
            band.get(column).map(|c| c.rows),
            Some(kept),
            "the band counts the rows the condition keeps"
        );
        let profiles = self
            .app
            .chart_doc()
            .grid_rows_profiles()
            .expect("the Columns tab's profiles describe the kept rows");
        let profile = profiles
            .iter()
            .find(|p| p.name == column)
            .expect("the kept rows' profile names the column");
        assert_eq!(profile.non_null + profile.nulls, kept);
    }
}

/// **A tab the reader picks while Retype asks stands when the ask ends**,
/// whether the rail was shut on Columns or open on Inspector before. Retype
/// opens the rail on Inspector; a click on `Columns` in the strip is the
/// reader's pick, and a click on another column's row there ends the ask and
/// opens that column's card, with the rail left open on Columns.
#[test]
fn a_tab_picked_while_retype_asks_stands_when_it_ends() {
    use brightfield_shell::window::RightRailTab;
    use brightfield_workbench::arrangement::INSPECTOR_RAIL;
    for shut_on_columns in [true, false] {
        let _held = folder_lock();
        let mut win = Window::over_retail();
        let ctx = win.ctx.clone();
        assert!(win
            .app
            .open_model_in_grid(&ctx, &Selection::Dataset("customers".into())));
        win.frame(Vec::new());
        if shut_on_columns {
            win.app.set_right_rail_tab(RightRailTab::Columns);
            if !win.app.rail_is_collapsed(INSPECTOR_RAIL) {
                win.toggle_inspector();
            }
        } else {
            win.open_inspector();
            win.app.set_right_rail_tab(RightRailTab::Inspector);
        }
        win.app.chart_doc_mut().select_column("name");
        win.frame(Vec::new());

        assert!(win.app.retype_selected_column(&ctx), "the picker opened");
        win.frame(Vec::new());
        assert_eq!(win.app.right_rail_tab(), RightRailTab::Inspector);
        let columns = win
            .app
            .named_controls()
            .iter()
            .find(|control| control.name.starts_with("Columns"))
            .expect("the strip names Columns")
            .rect
            .center();
        win.click(columns);
        assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
        win.await_columns_tab("email");
        let row = win
            .app
            .column_explorer_drawn()
            .and_then(|drawn| drawn.rows.iter().find(|row| row.column == "email"))
            .expect("the tab lists email")
            .name_rect
            .center();
        win.click(row);
        for _ in 0..4 {
            win.frame(Vec::new());
        }
        assert!(
            win.app.inspector_retype().picker().is_none(),
            "shut {shut_on_columns}: selecting another column ended the ask"
        );
        assert!(
            !win.app.rail_is_collapsed(INSPECTOR_RAIL),
            "shut {shut_on_columns}: the ask's end shut the rail"
        );
        assert_eq!(
            win.app.right_rail_tab(),
            RightRailTab::Columns,
            "shut {shut_on_columns}: the ask's end took the reader's tab"
        );
        assert!(
            win.app
                .column_explorer_drawn()
                .is_some_and(|drawn| drawn.cards.iter().any(|card| card.column == "email")),
            "shut {shut_on_columns}: the email card opened"
        );
    }
}

/// A pane over the model dovetail's sample pass writes for the retail extract, with no database
/// behind it: it has role scores, combined tables and the pass it came from.
fn written_dovetail() -> ModelPane {
    let mut pane = written_retail();
    let text = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../brightfield-ossie/fixtures/dovetail/retail.sample.ossie.yaml"),
    )
    .unwrap();
    std::fs::write(pane.protocol.dir.join("model.ossie.yaml"), text).unwrap();
    let protocol = pane.protocol.clone();
    pane = ModelPane::open(protocol, runner()).expect("dovetail's model reads");
    pane
}

#[test]
fn a_marginal_role_says_so_and_lists_its_scores() {
    let mut pane = written_dovetail();
    let ctx = egui::Context::default();
    let mut lines = |name: &str| {
        pane.focus.selected = Some(Selection::Dataset(name.into()));
        draw(&ctx, &mut pane, Vec::new());
        pane.drawn().inspector.clone().expect("the inspector").lines
    };
    let marginal = "Marginal: check this role before relying on it".to_string();
    let categories = lines("categories");
    assert!(categories.contains(&marginal), "{categories:?}");
    assert!(
        categories.contains(&"Role scores: reference 1.00, entity 0.80".to_string()),
        "{categories:?}"
    );
    let stores = lines("stores");
    assert!(!stores.contains(&marginal), "{stores:?}");
    assert!(
        stores.contains(&"Role scores: entity 1.00, reference 0.20".to_string()),
        "{stores:?}"
    );
    let promo = lines("promo_codes");
    assert!(
        promo.contains(&"No role stood out: choose one if you know it".to_string()),
        "{promo:?}"
    );
}

#[test]
fn a_combined_table_names_its_parts_and_offers_split() {
    let mut pane = written_dovetail();
    let ctx = egui::Context::default();
    pane.focus.selected = Some(Selection::Dataset("suppliers".into()));
    draw(&ctx, &mut pane, Vec::new());
    let drawn = pane.drawn().inspector.clone().expect("the inspector");
    assert!(
        drawn.lines.contains(
            &"Combined from suppliers_north, suppliers_south, each holding some of the rows. The \
              region column says which table a row came from"
                .to_string()
        ),
        "{:?}",
        drawn.lines
    );
    assert!(drawn.actions.contains(&"Split suppliers".to_string()));
    assert_eq!(
        click_button(&ctx, &mut pane, "Split suppliers"),
        vec![ModelAction::Split("suppliers".into())]
    );

    pane.focus.selected = Some(Selection::Dataset("suppliers_north".into()));
    draw(&ctx, &mut pane, Vec::new());
    let drawn = pane.drawn().inspector.clone().expect("the inspector");
    assert!(drawn.lines.contains(&"Part of suppliers".to_string()));
    assert!(!drawn.actions.iter().any(|a| a.starts_with("Split")));
}

#[test]
fn the_header_and_the_list_say_what_the_model_came_from() {
    let mut pane = written_dovetail();
    pane.view = ModelView::List;
    let ctx = egui::Context::default();
    draw(&ctx, &mut pane, Vec::new());
    assert_eq!(
        pane.drawn().header.get(1).map(String::as_str),
        Some(
            "Found from a sample of up to 50,000 rows per table \u{b7} column types from the \
             data packages"
        )
    );
    let body = pane.drawn().body.clone();
    assert!(
        body.iter()
            .any(|l| l.contains("suppliers \u{b7} combines suppliers_north, suppliers_south")),
        "{body:?}"
    );
    assert!(
        body.iter()
            .any(|l| l.contains("suppliers_north \u{b7} part of suppliers")),
        "{body:?}"
    );
    // The model written by hand records no pass, so nothing is said of one.
    let mut pane = written_retail();
    draw(&ctx, &mut pane, Vec::new());
    let header = pane.drawn().header.clone();
    assert!(!header.is_empty());
    assert!(
        !header
            .iter()
            .any(|l| l.starts_with("Found from") || l.starts_with("Joins checked")),
        "{header:?}"
    );
}
