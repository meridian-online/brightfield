//! End-to-end Join Profile workbench integration tests across Model view, Grid
//! join setup, committed join steps, diagnostic tabs (ephemeral slices and
//! read-only sub-grids), Spine warning marks, and rewrite safety guards.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use brightfield_engine::join_profile::{JoinGridTab, JoinKind};
use brightfield_ossie::{apply, Edit, JoinMetaUpdate};
use brightfield_render::model_scene::Selection;
use brightfield_shell::data_file;
use brightfield_shell::design::Mode;
use brightfield_shell::inspector::Section;
use brightfield_shell::join_sync::{materialise_model_join, JoinCommitConfig};
use brightfield_shell::operation::{self, StepRequest};
use brightfield_shell::window::{Boot, MeridianApp};

use crate::support::harness::{button, key_down, runner};
use crate::support::operations::OpWindow;

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root =
            std::env::temp_dir().join(format!("bf-join-profile-workbench-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols", "work"] {
            std::fs::create_dir_all(root.join(sub)).expect("scratch folder");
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

fn fresh_dir(label: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = scratch().join("work").join(format!("{label}-{n}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create test dir");
    dir
}

/// Build an own-files folder with `orders.csv` and `countries.csv` plus a
/// written `model.ossie.yaml` connecting `orders.country_code -> countries.code`.
fn write_orders_countries_folder(dir: &Path, clean_matches: bool) {
    let orders_csv = if clean_matches {
        concat!(
            "order_id,country_code,amount\n",
            "1,AU,100\n",
            "2,GB,200\n",
            "3,US,300\n",
            "4,AU,400\n",
        )
    } else {
        concat!(
            "order_id,country_code,amount\n",
            "1,AU,100\n",
            "2,GB,200\n",
            "3,XX,300\n",
            "4,ZZ,400\n",
        )
    };
    let countries_csv = if clean_matches {
        concat!(
            "code,country_name,region\n",
            "AU,Australia,Oceania\n",
            "GB,United Kingdom,Europe\n",
            "US,United States,Americas\n",
        )
    } else {
        concat!(
            "code,country_name,region\n",
            "AU,Australia,Oceania\n",
            "GB,United Kingdom,Europe\n",
            "JP,Japan,Asia\n",
        )
    };
    std::fs::write(dir.join("orders.csv"), orders_csv).expect("write orders.csv");
    std::fs::write(dir.join("countries.csv"), countries_csv).expect("write countries.csv");
    let model_yaml = concat!(
        "version: 0.2.0.dev0\n",
        "name: orders_countries\n",
        "datasets:\n",
        "- name: orders\n",
        "  source: orders.csv\n",
        "  fields:\n",
        "  - name: order_id\n",
        "    expression:\n      sql: order_id\n",
        "  - name: country_code\n",
        "    expression:\n      sql: country_code\n",
        "  - name: amount\n",
        "    expression:\n      sql: amount\n",
        "  custom_extensions:\n",
        "  - vendor_name: MERIDIAN\n",
        "    data: '{\"role\":\"event\",\"role_evidence\":[],\"excluded\":false,\"decided_by\":\"analyst\",\"source_file\":\"orders.csv\",\"rows\":4}'\n",
        "- name: countries\n",
        "  source: countries.csv\n",
        "  primary_key:\n  - code\n",
        "  fields:\n",
        "  - name: code\n",
        "    expression:\n      sql: code\n",
        "  - name: country_name\n",
        "    expression:\n      sql: country_name\n",
        "  - name: region\n",
        "    expression:\n      sql: region\n",
        "  custom_extensions:\n",
        "  - vendor_name: MERIDIAN\n",
        "    data: '{\"role\":\"reference\",\"role_evidence\":[],\"excluded\":false,\"decided_by\":\"analyst\",\"source_file\":\"countries.csv\",\"rows\":3}'\n",
        "relationships:\n",
        "- name: orders_countries\n",
        "  from: orders\n",
        "  to: countries\n",
        "  from_columns:\n  - country_code\n",
        "  to_columns:\n  - code\n",
        "  custom_extensions:\n",
        "  - vendor_name: MERIDIAN\n",
        "    data: '{\"grade\":\"likely\",\"evidence\":{\"value_overlap\":0.5,\"orphans\":2,\"child_rows\":4,\"child_type\":\"VARCHAR\",\"parent_type\":\"VARCHAR\",\"types_agree\":true,\"name_similarity\":0.5},\"cardinality\":\"N:1\",\"verified\":\"full\",\"decided_by\":\"analyst\",\"join_kind\":\"left\"}'\n",
    );
    std::fs::write(dir.join("model.ossie.yaml"), model_yaml).expect("write model.ossie.yaml");
}

struct TestWin {
    app: MeridianApp,
    ctx: egui::Context,
    time: f64,
}

impl TestWin {
    fn blank() -> Self {
        scratch();
        let mut win = Self {
            app: MeridianApp::headless(Boot::empty(), Mode::Light).running_with(Some(runner())),
            ctx: egui::Context::default(),
            time: 0.0,
        };
        win.frame(Vec::new());
        win
    }

    fn open_model_folder(dir: &Path) -> Self {
        let mut win = Self::blank();
        win.app
            .open_path_knowing(&win.ctx, &dir.to_string_lossy(), &[]);
        let pane = win
            .app
            .model_pane_mut()
            .expect("folder opens into model pane");
        pane.finish_discovery();
        let text = std::fs::read_to_string(dir.join("model.ossie.yaml")).expect("read model yaml");
        pane.save_model(brightfield_ossie::read(&text).expect("parse model"))
            .expect("initial model run succeeds");
        win.frame(Vec::new());
        if win.app.sources_browser().is_some() {
            win.key(egui::Key::Escape);
        }
        win
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.time += 1.0 / 60.0;
        let raw = egui::RawInput {
            time: Some(self.time),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 960.0),
            )),
            events,
            ..Default::default()
        };
        let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
    }

    fn key(&mut self, key: egui::Key) {
        self.frame(vec![key_down(key)]);
        self.frame(Vec::new());
    }

    fn click(&mut self, at: egui::Pos2) {
        self.frame(vec![egui::Event::PointerMoved(at), button(at, true)]);
        self.frame(vec![button(at, false)]);
        self.frame(Vec::new());
    }

    fn verb(&mut self, name: &'static str) -> bool {
        self.app.open_queue().ask_verb(name);
        self.frame(Vec::new());
        let applied = self.app.verbs_applied().contains(&name);
        self.frame(Vec::new());
        applied
    }

    fn wait_until(
        &mut self,
        timeout: Duration,
        mut pred: impl FnMut(&MeridianApp) -> bool,
    ) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            self.frame(Vec::new());
            if pred(&self.app) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    }
}

#[test]
fn selecting_model_edge_docks_workbench_below_canvas_and_hides_right_model_inspector() {
    let dir = fresh_dir("model-edge-dock");
    write_orders_countries_folder(&dir, false);
    let mut win = TestWin::open_model_folder(&dir);

    // 1. Selecting a table keeps the 360 pt right-side model inspector open.
    win.app.model_pane_mut().unwrap().focus.selected = Some(Selection::Dataset("orders".into()));
    win.frame(Vec::new());
    assert!(
        win.app.model_pane().unwrap().drawn().inspector.is_some(),
        "selecting a table must keep the right-side model inspector open"
    );
    assert!(
        win.app.join_workbench_drawn().is_none(),
        "Join Profile workbench must not draw when a table is selected"
    );

    // 2. Selecting a join edge closes the right-side model inspector and docks
    //    the Join Profile workbench below the Model canvas with live async metrics,
    //    and projects live match% / orphans / warning onto the Model edge pill.
    {
        let pane = win.app.model_pane_mut().unwrap();
        if let Some(rel) = pane
            .model
            .relationships
            .iter_mut()
            .find(|r| r.name == "orders_countries")
        {
            rel.meta.evidence.value_overlap = 1.0;
            rel.meta.evidence.orphans = 0;
            rel.meta.warning = None;
        }
        pane.focus.selected = Some(Selection::Relationship("orders_countries".into()));
    }
    let ready = win.wait_until(Duration::from_secs(60), |app| {
        app.join_workbench_drawn()
            .and_then(|d| d.verification_badge.as_deref())
            .is_some()
    });
    assert!(ready, "async Join Profile never arrived in Model view");
    assert!(
        win.app.model_pane().unwrap().drawn().inspector.is_none(),
        "selecting a join edge must hide the right-side model inspector"
    );
    let wb = win
        .app
        .join_workbench_drawn()
        .expect("Join Profile workbench drew below Model canvas");
    assert!(
        wb.rect.bottom() > 700.0 && wb.rect.height() >= 150.0,
        "workbench should dock at the bottom of the Model canvas: {:?}",
        wb.rect
    );
    assert!(
        wb.left_unmatched_keys
            .iter()
            .any(|k| k == "XX" || k == "ZZ"),
        "expected unmatched left keys in Model view workbench, got {:?}",
        wb.left_unmatched_keys
    );
    let live_rel = win
        .app
        .model_pane()
        .unwrap()
        .model
        .relationships
        .iter()
        .find(|r| r.name == "orders_countries")
        .expect("relationship present");
    assert_eq!(
        live_rel.meta.evidence.orphans, 2,
        "live JoinProfile must project unmatched count onto Model edge"
    );
    assert!(
        (live_rel.meta.evidence.value_overlap - 0.5).abs() < 1e-6,
        "live JoinProfile must project 50% overlap onto Model edge, got {}",
        live_rel.meta.evidence.value_overlap
    );
    assert!(
        live_rel.meta.warning.is_some(),
        "live JoinProfile must project warning text onto Model edge pill"
    );
}

#[test]
fn model_edge_over_a_number_and_a_text_key_says_why_in_plain_words() {
    let dir = fresh_dir("model-edge-mismatch");
    write_orders_countries_folder(&dir, false);
    let mut win = TestWin::open_model_folder(&dir);
    {
        let pane = win.app.model_pane_mut().unwrap();
        let rel = pane
            .model
            .relationships
            .iter_mut()
            .find(|r| r.name == "orders_countries")
            .expect("relationship present");
        rel.from_columns = vec!["order_id".into()];
        pane.focus.selected = Some(Selection::Relationship("orders_countries".into()));
    }
    let shown = win.wait_until(Duration::from_secs(60), |app| {
        app.join_workbench_drawn()
            .is_some_and(|d| d.profile_error.is_some())
    });
    assert!(
        shown,
        "the workbench never said why the join has no profile"
    );
    let error = win
        .app
        .join_workbench_drawn()
        .and_then(|d| d.profile_error.clone())
        .expect("drawn error");
    assert!(
        error.starts_with(
            "Cannot join these columns: `orders.order_id` contains whole numbers, but \
             `countries.code` contains text such as 'AU'."
        ),
        "{error}"
    );
}

#[test]
fn grid_join_setup_uses_top_docked_workbench_and_leaves_right_rail_on_columns() {
    let orders_csv = concat!(
        "order_id,country_code,amount\n",
        "1,AU,100\n",
        "2,GB,200\n",
        "3,XX,300\n",
    );
    let countries_csv = concat!(
        "country_code,country_name\n",
        "AU,Australia\n",
        "GB,United Kingdom\n",
        "JP,Japan\n",
    );
    let mut win = OpWindow::on_inline_csv_prepared("orders.csv", orders_csv, |dir| {
        let opened = data_file::open(&dir.join("orders.csv").to_string_lossy()).expect("open");
        opened.protocol.save_to(dir).expect("save");
        std::fs::write(dir.join("countries.csv"), countries_csv).expect("write countries");
        let req = StepRequest {
            long_name: "read-file".to_string(),
            on: None,
            reads: Vec::new(),
            args: vec![("path".to_string(), "./countries.csv".to_string())],
        };
        operation::record_step(&runner(), dir, "countries", &req).expect("record countries");
    });

    win.cursor_on("country_code");
    for _ in 0..600 {
        win.press("&");
        if win.app.spine_pick().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    let deadline = Instant::now() + Duration::from_secs(60);
    while win
        .app
        .spine_pick()
        .is_some_and(|p| p.candidates().iter().any(|c| c.columns.is_none()))
    {
        assert!(Instant::now() < deadline, "spine pick columns never loaded");
        std::thread::sleep(Duration::from_millis(5));
        win.run(Vec::new());
    }
    win.settle();
    win.key(egui::Key::Enter);
    win.settle_reads();
    win.wait_for_preview();

    let wb = win
        .app
        .join_workbench_drawn()
        .expect("top-docked Join Profile workbench drew in Grid view");
    assert!(
        wb.title
            .as_deref()
            .is_some_and(|t| t.contains("country_code")),
        "expected workbench title naming country_code, got {:?}",
        wb.title
    );
    assert!(
        wb.verification_badge.is_some(),
        "live Join Profile should arrive alongside DraftAnswer"
    );
    assert!(
        win.app.join_grid_tabs_drawn().is_some(),
        "Join Grid diagnostic tab strip must render above Grid table rows"
    );
    assert!(
        !win.app
            .inspector_sections()
            .iter()
            .any(|(s, _)| *s == Section::Operation),
        "Grid join setup must not open the narrow right-rail Operation section"
    );
}

#[test]
fn committed_join_persists_collapsed_strip_across_reopen_and_auto_collapses_on_chart_switch() {
    let dir = fresh_dir("committed-collapse");
    write_orders_countries_folder(&dir, true);

    // 1. Open model, materialise clean 100%-matched N:1 join, and run Protocol.
    let mut win = TestWin::open_model_folder(&dir);
    let proto_dir = win.app.model_pane().unwrap().protocol.dir.clone();
    assert!(
        win.app.open_model_in_grid(
            &win.ctx.clone(),
            &Selection::Relationship("orders_countries".into())
        ),
        "clean model join opens in Grid"
    );
    let step_name = win
        .app
        .model_grid_table()
        .expect("materialised step table open")
        .to_string();

    // 2. Reopen the saved Protocol in a fresh window and open the committed join step.
    let mut reopened = TestWin::blank();
    reopened
        .app
        .open_path_knowing(&reopened.ctx, &proto_dir.to_string_lossy(), &[]);
    reopened.frame(Vec::new());
    if reopened.app.sources_browser().is_some() {
        reopened.key(egui::Key::Escape);
    }
    assert!(
        reopened.app.open_model_in_grid(
            &reopened.ctx.clone(),
            &Selection::Dataset(step_name.clone())
        ),
        "reopened committed join step opens"
    );
    let _ = reopened.verb(brightfield_keys::activity::SHOW_GRID);

    // Clean 100%-matched N:1 join auto-collapses to the 28 pt 1-line strip.
    let strip_ready = reopened.wait_until(Duration::from_secs(60), |app| {
        app.join_strip_text()
            .is_some_and(|text| text.contains("100%") && text.contains("matched"))
    });
    assert!(
        strip_ready,
        "expected collapsed 1-line strip for clean 100%-matched join, got {:?}",
        reopened.app.join_workbench_drawn()
    );

    // Click Expand Join Profile -> expanded workbench renders.
    let expand_rect = reopened
        .app
        .join_workbench_drawn()
        .expect("strip drew")
        .action_buttons
        .iter()
        .find(|(label, _)| label == "Expand Join Profile")
        .map(|(_, r)| *r)
        .expect("Expand Join Profile button drew");
    reopened.click(expand_rect.center());
    reopened.frame(Vec::new());
    assert!(
        reopened.app.join_strip_text().is_none()
            && reopened
                .app
                .join_workbench_drawn()
                .is_some_and(|d| d.title.is_some()),
        "clicking Expand Join Profile must expand the workbench"
    );

    // Switch to Chart view and back to Grid view -> workbench auto-collapses to strip.
    let _ = reopened.verb(brightfield_keys::activity::SHOW_CHART);
    let _ = reopened.verb(brightfield_keys::activity::SHOW_GRID);
    assert!(
        reopened.app.join_strip_text().is_some(),
        "switching to Chart and back to Grid must auto-collapse the workbench to its 1-line strip"
    );
}

#[test]
fn diagnostic_subgrid_disables_shaping_and_chart_while_ephemeral_slice_clears_on_op() {
    let dir = fresh_dir("diagnostic-tabs-guard");
    write_orders_countries_folder(&dir, false);
    let mut win = TestWin::open_model_folder(&dir);
    assert!(
        win.app.open_model_in_grid(
            &win.ctx.clone(),
            &Selection::Relationship("orders_countries".into())
        ),
        "unmatched model join opens"
    );
    let _ = win.verb(brightfield_keys::activity::SHOW_GRID);

    // Wait for committed join profile & tabs to arrive.
    let ready = win.wait_until(Duration::from_secs(60), |app| {
        app.join_grid_tabs_drawn().is_some()
            && app
                .join_workbench_drawn()
                .and_then(|d| d.verification_badge.as_deref())
                .is_some()
    });
    assert!(ready, "committed join profile and tabs never appeared");

    // 1. Click Left Unmatched (surviving-output ephemeral slice for LEFT JOIN).
    let left_tab_rect = win
        .app
        .join_grid_tabs_drawn()
        .expect("tabs drew")
        .tabs
        .iter()
        .find(|(tab, _, _)| *tab == JoinGridTab::LeftUnmatched)
        .map(|(_, _, r)| *r)
        .expect("Left Unmatched tab drew");
    win.click(left_tab_rect.center());
    win.frame(Vec::new());
    assert!(
        !win.app.is_join_subgrid_readonly(),
        "Left Unmatched on LEFT JOIN is a surviving-output slice, not a read-only sub-grid"
    );
    assert!(
        win.app.chart_doc().pending_in_order().is_empty(),
        "ephemeral surviving-output slice must not queue PendingWork for Save"
    );
    assert!(
        win.app.chart_doc().grid_foot().asking().is_none(),
        "ephemeral surviving-output slice must not open or populate grid_foot"
    );
    // Starting a Grid shaping operation clears the ephemeral slice with a status
    // notice and never records the diagnostic predicate into the foot row.
    let sort_spec = brightfield_shell::operation_ui::by_verb("sort-rows-at-cursor")
        .expect("sort-rows operation spec");
    let _ = win
        .app
        .start_operation_spec(&win.ctx.clone(), sort_spec, sort_spec.starts[0], None);
    win.frame(Vec::new());
    assert!(
        win.app
            .operation_said()
            .is_some_and(|s| s.contains("Diagnostic filter cleared")),
        "expected status-band notice clearing ephemeral slice, got {:?}",
        win.app.operation_said()
    );
    assert!(
        win.app.chart_doc().grid_view().condition.is_none(),
        "ephemeral diagnostic slice must never leak into the persisted grid view"
    );
    win.key(egui::Key::Escape);

    // 2. Click Right Unmatched (read-only diagnostic sub-grid over `countries`).
    let right_tab_rect = win
        .app
        .join_grid_tabs_drawn()
        .expect("tabs drew")
        .tabs
        .iter()
        .find(|(tab, _, _)| *tab == JoinGridTab::RightUnmatched)
        .map(|(_, _, r)| *r)
        .expect("Right Unmatched tab drew");
    win.click(right_tab_rect.center());
    win.frame(Vec::new());
    assert!(
        win.app.is_join_subgrid_readonly(),
        "Right Unmatched on LEFT JOIN must enter read-only diagnostic sub-grid mode"
    );
    let tabs_drawn = win.app.join_grid_tabs_drawn().expect("tabs drew");
    assert!(tabs_drawn.read_only_subgrid);
    assert!(
        tabs_drawn
            .banner_buttons
            .iter()
            .any(|(label, _)| label.contains("Open countries in Grid")),
        "expected Open countries in Grid button on read-only banner, got {:?}",
        tabs_drawn.banner_buttons
    );

    // Attempting Grid shaping operation is refused with explicit status notice.
    let filter_spec = brightfield_shell::operation_ui::by_verb("filter-rows-at-cursor")
        .expect("filter-rows operation spec");
    let started_op =
        win.app
            .start_operation_spec(&win.ctx.clone(), filter_spec, filter_spec.starts[0], None);
    win.frame(Vec::new());
    assert!(
        !started_op,
        "filter-rows must be refused while a read-only diagnostic sub-grid is active"
    );
    assert!(
        win.app
            .operation_said()
            .is_some_and(|s| s.contains("read-only")),
        "expected read-only refusal notice on status band, got {:?}",
        win.app.operation_said()
    );

    // Attempting Chart creation is also refused with explicit status notice.
    let opened_chart = win.verb(brightfield_keys::activity::SHOW_CHART);
    assert!(
        !opened_chart,
        "Chart creation must be refused while a read-only diagnostic sub-grid is active"
    );
    assert!(
        win.app
            .operation_said()
            .is_some_and(|s| s.contains("read-only")),
        "expected read-only refusal notice on Chart attempt, got {:?}",
        win.app.operation_said()
    );
}

#[test]
fn committed_join_with_unmatched_or_fanout_displays_spine_warning_mark() {
    let dir = fresh_dir("spine-warning");
    write_orders_countries_folder(&dir, false);
    let mut win = TestWin::open_model_folder(&dir);

    // Materialise the join (which has 2 unmatched left rows: XX, ZZ) and return to Model view.
    assert!(
        win.app.open_model_in_grid(
            &win.ctx.clone(),
            &Selection::Relationship("orders_countries".into())
        ),
        "unmatched model join opens"
    );
    let _ = win.verb(brightfield_keys::activity::SHOW_GRID);
    let step_name = win.app.model_grid_table().expect("step open").to_string();
    assert!(win.app.back_to_model());

    // Wait for background Spine probe to populate row.marks on the join step.
    let warned = win.wait_until(Duration::from_secs(60), |app| {
        app.model_spine_rows().is_some_and(|rows| {
            rows.iter().any(|r| {
                r.label.eq_ignore_ascii_case(&step_name)
                    && r.marks
                        .iter()
                        .any(|m| m.contains("unmatched") || m.contains("multiplication"))
            })
        })
    });
    assert!(
        warned,
        "expected Spine warning mark on committed join row {step_name}, rows={:?}",
        win.app.model_spine_rows()
    );
}

#[test]
fn reopening_hand_edited_materialised_join_sql_preserves_file_untouched() {
    let dir = fresh_dir("hand-edited-sql");
    write_orders_countries_folder(&dir, true);
    let mut win = TestWin::open_model_folder(&dir);
    let proto_dir = win.app.model_pane().unwrap().protocol.dir.clone();

    assert!(
        win.app.open_model_in_grid(
            &win.ctx.clone(),
            &Selection::Relationship("orders_countries".into())
        ),
        "model join materialises"
    );
    let step_name = win.app.model_grid_table().expect("step name").to_string();
    assert!(win.app.back_to_model());

    // Replace the materialised join SQL file with custom hand-edited SQL (no brightfield header).
    let manifest = arc::spec::Manifest::load(&proto_dir).expect("load manifest");
    let step = manifest
        .top_level_steps()
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(&step_name))
        .expect("join step in manifest");
    let sql_path = proto_dir.join(step.sql.as_deref().expect("sql step path"));
    let custom_sql = format!(
        "-- hand-authored join override\nCREATE OR REPLACE TABLE \"{step_name}\" AS\nSELECT o.order_id, o.amount, c.country_name FROM orders AS o LEFT JOIN countries AS c ON o.country_code = c.code WHERE o.amount >= 200;\n"
    );
    std::fs::write(&sql_path, &custom_sql).expect("write hand-edited sql");

    // Reopen from Model view: must leave hand-edited SQL completely untouched.
    assert!(
        win.app.open_model_in_grid(
            &win.ctx.clone(),
            &Selection::Relationship("orders_countries".into())
        ),
        "reopening hand-edited join succeeds"
    );
    let after = std::fs::read_to_string(&sql_path).expect("read sql after reopen");
    assert_eq!(
        after, custom_sql,
        "hand-edited materialised join SQL must never be overwritten on reopen"
    );
}

#[test]
fn reopening_stale_materialised_join_with_column_drop_asks_for_confirmation() {
    let dir = fresh_dir("stale-schema-guard");
    write_orders_countries_folder(&dir, true);
    let mut win = TestWin::open_model_folder(&dir);
    let proto_dir = win.app.model_pane().unwrap().protocol.dir.clone();

    // 1. Materialise orders_countries (LEFT JOIN including `countries_region` / `region`).
    let model_before = win.app.model_pane().unwrap().model.clone();
    let cfg = JoinCommitConfig::from_relationship(&model_before.relationships[0]);
    let (updated_model, res) = materialise_model_join(
        &runner(),
        &proto_dir,
        &model_before,
        "orders_countries",
        &cfg,
    )
    .expect("materialise initial join");
    win.app
        .model_pane_mut()
        .unwrap()
        .adopt_model_update(updated_model)
        .expect("adopt updated model");
    let step_name = res.step_name;

    // 2. Record a downstream step that reads `region` (from countries) off the join step.
    let manifest = arc::spec::Manifest::load(&proto_dir).expect("load manifest");
    let join_sql_path = proto_dir.join(
        manifest
            .top_level_steps()
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(&step_name))
            .and_then(|s| s.sql.as_deref())
            .expect("join sql path"),
    );
    let original_sql = std::fs::read_to_string(&join_sql_path).expect("read original join sql");
    let downstream_sql = format!(
        "CREATE OR REPLACE TABLE regional_totals AS\nSELECT countries_region, SUM(amount) AS total_amount FROM \"{step_name}\" GROUP BY countries_region;\n"
    );
    operation::record_sql(&runner(), &proto_dir, &downstream_sql, "regional_totals")
        .expect("record downstream step reading countries_region");

    // 3. Change the relationship in Model view to `semi` (which drops right-side `region`).
    let cur_model = win.app.model_pane().unwrap().model.clone();
    let rel = &cur_model.relationships[0];
    let updated = apply(
        &cur_model,
        &Edit::UpdateJoinMeta(Box::new(JoinMetaUpdate {
            relationship: rel.name.clone(),
            join_kind: Some(JoinKind::Semi.as_str().to_string()),
            prefix: rel.meta.prefix.clone(),
            materialised_step: rel.meta.materialised_step.clone(),
            left_clean_step: rel.meta.left_clean_step.clone(),
            right_clean_step: rel.meta.right_clean_step.clone(),
            key_cleaning: rel.meta.key_cleaning.clone(),
        })),
    )
    .expect("update join kind to semi");
    win.app
        .model_pane_mut()
        .unwrap()
        .adopt_model_update(updated)
        .expect("save semi kind");

    // 4. Reopen from Model view: must NOT overwrite silently; must surface schema warning!
    let opened = win.app.open_model_in_grid(
        &win.ctx.clone(),
        &Selection::Relationship("orders_countries".into()),
    );
    assert!(
        !opened,
        "reopening a stale join that drops a downstream-read column must wait for confirmation"
    );
    let after_sql = std::fs::read_to_string(&join_sql_path).expect("read join sql");
    assert_eq!(
        after_sql, original_sql,
        "schema-breaking reopen must leave existing join SQL intact until confirmed"
    );
    win.frame(Vec::new());
    let wb = win
        .app
        .join_workbench_drawn()
        .expect("Model view Join Profile workbench drew with schema warning");
    let warning = wb
        .schema_warning_bar
        .as_deref()
        .expect("expected inline schema_warning_bar naming dropped column and downstream step");
    assert!(
        warning.contains("regional_totals"),
        "schema warning should name affected step regional_totals: {warning}"
    );
}

#[test]
fn kept_cleaned_grid_join_previews_before_save() {
    let orders_csv = concat!(
        "order_id,country_code,amount\n",
        "1,au,100\n",
        "2,gb,200\n",
        "3,au,300\n",
    );
    let countries_csv = concat!(
        "country_code,country_name\n",
        "AU,Australia\n",
        "GB,United Kingdom\n",
    );
    let mut win = OpWindow::on_inline_csv_prepared("orders.csv", orders_csv, |dir| {
        let opened = data_file::open(&dir.join("orders.csv").to_string_lossy()).expect("open");
        opened.protocol.save_to(dir).expect("save");
        std::fs::write(dir.join("countries.csv"), countries_csv).expect("write countries");
        let req = StepRequest {
            long_name: "read-file".to_string(),
            on: None,
            reads: Vec::new(),
            args: vec![("path".to_string(), "./countries.csv".to_string())],
        };
        operation::record_step(&runner(), dir, "countries", &req).expect("record countries");
    });

    win.cursor_on("country_code");
    for _ in 0..600 {
        win.press("&");
        if win.app.spine_pick().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    let deadline = Instant::now() + Duration::from_secs(60);
    while win
        .app
        .spine_pick()
        .is_some_and(|p| p.candidates().iter().any(|c| c.columns.is_none()))
    {
        assert!(Instant::now() < deadline, "spine pick columns never loaded");
        std::thread::sleep(Duration::from_millis(5));
        win.run(Vec::new());
    }
    win.settle();
    win.key(egui::Key::Enter);
    win.settle_reads();
    // Explicitly enter a key condition if ranker found zero exact-case overlap.
    if win.making().is_some_and(|d| {
        d.value("using").is_none_or(|v| v.trim().is_empty())
            && d.value("condition").is_none_or(|v| v.trim().is_empty())
    }) {
        win.click_text("Advanced SQL");
        win.settle();
        let rect = win
            .ctx
            .read_response(egui::Id::new(
                brightfield_shell::operation_ui::join_tables::CONDITION_FIELD,
            ))
            .expect("condition field drew")
            .rect;
        win.click(rect.center());
        win.type_text("orders.country_code = countries.country_code");
        win.settle_reads();
    }

    // Expand the workbench height slightly so Quick Normalise chips are visible
    // inside Column 1's scroll viewport, then click Ignore case.
    let wb_rect = win.app.join_workbench_drawn().expect("workbench drew").rect;
    let bottom_handle = egui::pos2(wb_rect.center().x, wb_rect.bottom() - 2.0);
    win.run(vec![
        egui::Event::PointerMoved(bottom_handle),
        egui::Event::PointerButton {
            pos: bottom_handle,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        },
    ]);
    let dragged_down = egui::pos2(bottom_handle.x, bottom_handle.y + 110.0);
    win.run(vec![egui::Event::PointerMoved(dragged_down)]);
    win.run(vec![egui::Event::PointerButton {
        pos: dragged_down,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    win.settle();

    let drawn = win.app.join_workbench_drawn().expect("workbench drew");
    let chip_rect = drawn
        .normalise_chips
        .iter()
        .find(|(label, _)| label.contains("Ignore case"))
        .map(|(_, r)| *r)
        .unwrap_or_else(|| {
            panic!(
                "Ignore case normalise chip drew; rect={:?}, chips={:?}",
                drawn.rect, drawn.normalise_chips
            )
        });
    win.click(chip_rect.center());
    win.settle_reads();
    win.wait_for_preview();

    // Keep with Enter WITHOUT saving (Cmd+S); the kept step must still preview cleanly.
    win.key(egui::Key::Enter);
    assert_eq!(win.kept().len(), 1, "cleaned join draft should be kept");
    assert!(
        win.kept()[0].join_config.is_some(),
        "kept cleaned join must preserve KeptJoinStep metadata"
    );
    win.wait_for_preview();
    let cols = win.preview_columns();
    assert!(
        cols.iter().any(|c| c.contains("country_name")),
        "kept cleaned join preview must expose right-side columns before Save, got {cols:?}"
    );
}

#[test]
fn running_protocol_refreshes_committed_join_workbench_profile() {
    let dir = fresh_dir("run-refreshes-profile");
    write_orders_countries_folder(&dir, false);
    let mut win = TestWin::open_model_folder(&dir);
    let proto_dir = win.app.model_pane().unwrap().protocol.dir.clone();

    // Materialise join (starts with 2 unmatched rows: XX, ZZ) and open in Grid view.
    assert!(
        win.app.open_model_in_grid(
            &win.ctx.clone(),
            &Selection::Relationship("orders_countries".into())
        ),
        "unmatched model join opens"
    );
    let step_name = win.app.model_grid_table().expect("step name").to_string();
    let _ = win.verb(brightfield_keys::activity::SHOW_GRID);
    let initial_ready = win.wait_until(Duration::from_secs(60), |app| {
        app.join_workbench_drawn()
            .is_some_and(|d| d.left_unmatched_keys.iter().any(|k| k == "XX" || k == "ZZ"))
    });
    assert!(
        initial_ready,
        "initial committed join profile should report unmatched keys XX/ZZ"
    );

    // Fix orders.csv so every key matches countries.csv, then run the Protocol.
    let clean_orders = concat!(
        "order_id,country_code,amount\n",
        "1,AU,100\n",
        "2,GB,200\n",
        "3,JP,300\n",
        "4,AU,400\n",
    );
    std::fs::write(dir.join("orders.csv"), clean_orders).expect("write clean orders.csv");
    assert!(win.app.back_to_model());
    let _ = win.verb(brightfield_shell::window::RUN_PROTOCOL);
    win.frame(Vec::new());
    // Reopen the committed join step in Grid view and verify cache invalidated
    // and profile refreshed to 100% matched with zero unmatched keys.
    assert!(
        win.app
            .open_model_in_grid(&win.ctx.clone(), &Selection::Dataset(step_name)),
        "reopen committed join step after run"
    );
    let _ = win.verb(brightfield_keys::activity::SHOW_GRID);
    let refreshed = win.wait_until(Duration::from_secs(60), |app| {
        app.join_strip_text()
            .is_some_and(|text| text.contains("100%") && text.contains("matched"))
            || app
                .join_workbench_drawn()
                .is_some_and(|d| d.verification_badge.is_some() && d.left_unmatched_keys.is_empty())
    });
    assert!(
        refreshed,
        "running Protocol in {} must invalidate join profile cache and refresh to 100% matched; drawn={:?}",
        proto_dir.display(),
        win.app.join_workbench_drawn()
    );
}

#[test]
fn saving_cleaned_grid_join_with_corrupt_model_yaml_records_once_clears_draft_and_warns() {
    let orders_csv = concat!(
        "order_id,country_code,amount\n",
        "1,AU,100\n",
        "2,GB,200\n",
        "3,jp,300\n",
    );
    let countries_csv = concat!(
        "country_code,country_name\n",
        "AU,Australia\n",
        "GB,United Kingdom\n",
        "JP,Japan\n",
    );
    let mut win = OpWindow::on_inline_csv_prepared("orders.csv", orders_csv, |dir| {
        let opened = data_file::open(&dir.join("orders.csv").to_string_lossy()).expect("open");
        opened.protocol.save_to(dir).expect("save");
        std::fs::write(dir.join("countries.csv"), countries_csv).expect("write countries");
        let req = StepRequest {
            long_name: "read-file".to_string(),
            on: None,
            reads: Vec::new(),
            args: vec![("path".to_string(), "./countries.csv".to_string())],
        };
        operation::record_step(&runner(), dir, "countries", &req).expect("record countries");
        // Write an invalid model.ossie.yaml so post-record model sync fails.
        std::fs::write(dir.join("model.ossie.yaml"), ":\n  - [\n")
            .expect("write corrupt model.ossie.yaml");
    })
    .with_height(1200.0);

    win.cursor_on("country_code");
    for _ in 0..600 {
        win.press("&");
        if win.app.spine_pick().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    let deadline = Instant::now() + Duration::from_secs(60);
    while win
        .app
        .spine_pick()
        .is_some_and(|p| p.candidates().iter().any(|c| c.columns.is_none()))
    {
        assert!(Instant::now() < deadline, "spine pick columns never loaded");
        std::thread::sleep(Duration::from_millis(5));
        win.run(Vec::new());
    }
    win.settle();
    win.key(egui::Key::Enter);
    win.settle_reads();
    win.wait_for_preview();

    let wb_rect = win.app.join_workbench_drawn().expect("workbench drew").rect;
    let bottom_handle = egui::pos2(wb_rect.center().x, wb_rect.bottom() - 2.0);
    win.run(vec![
        egui::Event::PointerMoved(bottom_handle),
        egui::Event::PointerButton {
            pos: bottom_handle,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        },
    ]);
    let dragged_down = egui::pos2(bottom_handle.x, bottom_handle.y + 110.0);
    win.run(vec![egui::Event::PointerMoved(dragged_down)]);
    win.run(vec![egui::Event::PointerButton {
        pos: dragged_down,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    win.settle();

    let drawn = win.app.join_workbench_drawn().expect("workbench drew");
    let chip_rect = drawn
        .normalise_chips
        .iter()
        .find(|(label, _)| label.contains("Ignore case"))
        .map(|(_, r)| *r)
        .unwrap_or_else(|| {
            panic!(
                "Ignore case normalise chip drew; rect={:?}, title={:?}, chips={:?}, making={:?}",
                drawn.rect,
                drawn.title,
                drawn.normalise_chips,
                win.making().map(|d| (
                    d.value("using").map(str::to_string),
                    d.value("condition").map(str::to_string),
                ))
            )
        });
    win.click(chip_rect.center());
    win.settle_reads();
    win.wait_for_preview();

    // Keep the cleaned join draft, then Save (Cmd+S).
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "cleaned join draft kept");
    let kept_cfg = &kept[0]
        .join_config
        .as_ref()
        .expect("kept cleaned join carries join_config")
        .config;
    assert_eq!(
        kept_cfg.left_columns,
        vec!["country_code"],
        "kept join config left_columns: {kept_cfg:?}"
    );
    assert!(
        !win.app.chart_doc().pending_in_order().is_empty(),
        "draft is pending before Save"
    );

    let saved_manifest = win
        .save()
        .expect("Save succeeds even with corrupt model.ossie.yaml");
    assert!(
        saved_manifest
            .parent()
            .expect("manifest parent")
            .join("model.ossie.yaml")
            .is_file(),
        "corrupt model.ossie.yaml must exist alongside {}",
        saved_manifest.display()
    );
    win.settle();

    // Pending draft is cleared after recording the steps.
    assert!(
        win.app.chart_doc().pending_in_order().is_empty(),
        "pending draft must clear even when model.ossie.yaml sync fails"
    );
    // Warning notification is raised for the model sync failure.
    assert!(
        win.app.notifications().iter().any(|n| {
            n.severity == meridian_egui::Severity::Warning
                && n.title == "Could not update model.ossie.yaml"
        }),
        "expected non-fatal Warning notification for model.ossie.yaml sync failure; got: {:?}",
        win.app
            .notifications()
            .iter()
            .map(|n| (&n.severity, &n.title, &n.body))
            .collect::<Vec<_>>()
    );

    let proto_dir = win.dir().to_path_buf();
    let steps_after_first: Vec<String> = arc::spec::Manifest::load(&proto_dir)
        .expect("manifest after first save")
        .top_level_steps()
        .iter()
        .map(|s| s.name.clone())
        .collect();
    assert!(
        steps_after_first.iter().any(|n| n.contains("_clean")),
        "clean step recorded once: {steps_after_first:?}"
    );
    assert!(
        steps_after_first.iter().any(|n| n.contains("_joined_")),
        "join step recorded once: {steps_after_first:?}"
    );

    // A second Save leaves the recorded step list unchanged without adding duplicate clean steps.
    win.save().expect("second Save succeeds cleanly");
    win.settle();
    let steps_after_second: Vec<String> = arc::spec::Manifest::load(&proto_dir)
        .expect("manifest after second save")
        .top_level_steps()
        .iter()
        .map(|s| s.name.clone())
        .collect();
    assert_eq!(
        steps_after_second, steps_after_first,
        "second Save must not record duplicate steps"
    );
}
