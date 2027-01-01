//! End-to-end tests for `StepPane`: vertical split layout, live DuckDB preview
//! with fade-don't-clear errors, CTE cursor/chip preview, `Cmd+S` rewrite and
//! two-writer conflict handling, `Run` auto-save and non-blocking DB lock
//! handoff, `Cmd+W` and `Leaving` lifecycles, untrusted read-only mode, `op:`
//! and `check:` views, and unsaved `TypedStep` recording.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use brightfield_engine::ProtocolDbGate;
use brightfield_protocol::layout::Flow;
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::{Pick, SpineRole};
use brightfield_shell::run::Runner;
use brightfield_shell::window::{Boot, CanvasHolds, MeridianApp, StepPreviewStatus, TrustScope};
use brightfield_shell::{own_files, protocols_dir, run_params, startup, trust};
use brightfield_workbench::arrangement::INSPECTOR_RAIL;

static ENV_LOCK: Mutex<()> = Mutex::new(());

/// Wait budget for async step-pane preview workers to settle. Hosted macOS
/// runners running parallel nextest processes can exceed 10 s on a cold
/// preview; returning early as soon as the predicate holds costs nothing on
/// fast machines.
const PREVIEW_WAIT: Duration = Duration::from_secs(30);

fn scratch_root() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-step-pane-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols", "work"] {
            std::fs::create_dir_all(root.join(sub)).expect("mkdir");
        }
        std::env::set_var(startup::CONFIG_DIR_VAR, root.join("config"));
        std::env::set_var(protocols_dir::PROTOCOLS_DIR_VAR, root.join("protocols"));
        std::env::set_var("ARCFORM_HISTORY_DIR", root.join("history"));
        std::env::set_var("ARCFORM_DB_DIR", root.join("db"));
        root
    })
}

fn isolate(name: &str) -> (MutexGuard<'static, ()>, PathBuf) {
    let guard = ENV_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let root = scratch_root();
    std::env::set_var(startup::CONFIG_DIR_VAR, root.join("config"));
    std::env::set_var(protocols_dir::PROTOCOLS_DIR_VAR, root.join("protocols"));
    std::env::set_var("ARCFORM_HISTORY_DIR", root.join("history"));
    std::env::set_var("ARCFORM_DB_DIR", root.join("db"));
    let dir = root.join("work").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir test dir");
    (guard, dir)
}

fn runner() -> Runner {
    Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))
}

struct TestWin {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
    drawn: Vec<(egui::Rect, String)>,
    time: f64,
}

impl TestWin {
    fn new() -> Self {
        Self {
            app: MeridianApp::headless(Boot::empty(), Mode::Light).running_with(Some(runner())),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0)),
            drawn: Vec::new(),
            time: 0.0,
        }
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.time += 1.0 / 60.0;
        let modifiers = events
            .iter()
            .find_map(|e| match e {
                egui::Event::Key { modifiers, .. } => Some(*modifiers),
                _ => None,
            })
            .unwrap_or_default();
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            time: Some(self.time),
            modifiers,
            events,
            ..Default::default()
        };
        let app = &mut self.app;
        let out = self.ctx.run_ui(raw, |ui| app.draw(ui));
        self.drawn.clear();
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut self.drawn);
        }
    }

    fn settle(&mut self) {
        self.frame(Vec::new());
        self.frame(Vec::new());
    }

    fn wait_until<F: FnMut(&Self) -> bool>(&mut self, timeout: Duration, mut pred: F) -> bool {
        let start = Instant::now();
        while start.elapsed() < timeout {
            self.frame(Vec::new());
            if pred(self) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    fn click(&mut self, at: egui::Pos2) {
        let btn = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(vec![egui::Event::PointerMoved(at)]);
        self.frame(vec![btn(true)]);
        self.frame(vec![btn(false)]);
        self.settle();
    }

    fn chord(&mut self, modifiers: egui::Modifiers, key: egui::Key) {
        self.frame(vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }]);
        self.settle();
    }

    fn expand_spine(&mut self) {
        if self.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
            self.chord(
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                egui::Key::B,
            );
        }
    }

    fn click_step_row(&mut self, step: &str) {
        self.expand_spine();
        self.settle();
        let row = self
            .app
            .spine_rows()
            .iter()
            .find(|r| r.matches_step(step))
            .cloned()
            .unwrap_or_else(|| panic!("no spine step row for {step}"));
        let target = row
            .step_rect
            .unwrap_or_else(|| panic!("no step open target for {step}: {row:?}"));
        self.click(target.center());
    }

    fn open_inspector_rail(&mut self) {
        if self.app.rail_is_collapsed(INSPECTOR_RAIL) {
            let chevron = self
                .app
                .rail_collapse_rect(INSPECTOR_RAIL)
                .expect("closed inspector rail has a chevron");
            self.click(chevron.center());
        }
    }

    fn type_into(&mut self, id: egui::Id, text: &str) {
        let field = self
            .ctx
            .read_response(id)
            .unwrap_or_else(|| panic!("field {id:?} is not drawn: {:?}", self.drawn));
        self.click(field.rect.center());
        self.chord(egui::Modifiers::COMMAND, egui::Key::A);
        self.frame(vec![if text.is_empty() {
            egui::Event::Key {
                key: egui::Key::Backspace,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }
        } else {
            egui::Event::Text(text.to_owned())
        }]);
        self.settle();
    }

    fn run_protocol_and_wait(&mut self) {
        let ctx = self.ctx.clone();
        assert!(
            self.app.run_protocol(&ctx),
            "run_protocol refused: {:?}",
            self.app.operation_said()
        );
        let finished = self.wait_until(Duration::from_secs(60), |w| !w.app.run_in_progress());
        assert!(finished, "protocol run did not finish in time");
        self.settle();
    }

    fn open_trusted(&mut self, dir: &Path) {
        trust::Store::current().trust(dir).expect("trust dir");
        self.app
            .open_protocol_path(&self.ctx, &dir.to_string_lossy());
        self.settle();
        self.settle();
    }

    fn open_untrusted(&mut self, dir: &Path) {
        self.app
            .open_protocol_path(&self.ctx, &dir.to_string_lossy());
        self.settle();
        self.settle();
    }

    fn has_drawn_containing(&self, needle: &str) -> bool {
        self.drawn.iter().any(|(_, text)| text.contains(needle))
    }

    fn said(&self) -> String {
        self.app
            .notifications()
            .iter()
            .map(|n| format!("{}: {}", n.title, n.body.clone().unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

fn collect_text(shape: &egui::epaint::Shape, into: &mut Vec<(egui::Rect, String)>) {
    match shape {
        egui::epaint::Shape::Text(t) => into.push((
            t.galley.rect.translate(t.pos.to_vec2()),
            t.galley.text().to_string(),
        )),
        egui::epaint::Shape::Vec(shapes) => {
            for s in shapes {
                collect_text(s, into);
            }
        }
        _ => {}
    }
}

fn write_file(dir: &Path, rel: &str, body: &str) {
    let path = dir.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("mkdir parent");
    }
    std::fs::write(path, body).expect("write file");
}

fn seed_duckdb(db_path: &Path, sql: &str) {
    let conn = duckdb::Connection::open(db_path).expect("open duckdb");
    conn.execute_batch(sql).expect("seed duckdb");
}

fn run_arc_now(dir: &Path) {
    let finished = brightfield_shell::run::Run::begin(&runner(), dir, || {}).wait();
    assert!(finished.succeeded, "arc run failed:\n{}", finished.log);
}

#[test]
fn clicking_sql_step_opens_live_split_and_edits_preview_without_flashing_on_syntax_error() {
    let (_g, dir) = isolate("live_split_and_syntax_error");
    write_file(&dir, "prices.csv", "price,beds\n10,1\n20,2\n30,3\n40,4\n");
    write_file(
        &dir,
        "arcform.yaml",
        "name: prices_live\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         steps:\n  \
         - name: load\n    \
           sql: models/load.sql\n    \
           produces:\n      \
           - prices\n  \
         - name: high_prices\n    \
           sql: models/high_prices.sql\n    \
           depends_on:\n      \
           - load\n    \
           produces:\n      \
           - high_prices\n",
    );
    write_file(
        &dir,
        "models/load.sql",
        "CREATE OR REPLACE TABLE prices AS SELECT * FROM read_csv('./prices.csv');\n",
    );
    let initial_sql = "CREATE OR REPLACE TABLE high_prices AS\nSELECT price, beds FROM prices;\n";
    write_file(&dir, "models/high_prices.sql", initial_sql);
    seed_duckdb(
        &dir.join("local.duckdb"),
        "CREATE TABLE prices AS SELECT * FROM (VALUES (10, 1), (20, 2), (30, 3), (40, 4)) t(price, beds);",
    );

    let mut win = TestWin::new();
    win.open_trusted(&dir);
    win.click_step_row("high_prices");
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Step {
            step: "high_prices".to_owned()
        }
    );
    assert_eq!(
        win.app
            .step_sql_buffer("high_prices")
            .map(|b| b.current.as_str()),
        Some(initial_sql)
    );
    let ready = win.wait_until(PREVIEW_WAIT, |w| {
        matches!(w.app.step_pane_snapshot().status, StepPreviewStatus::Ready)
    });
    assert!(
        ready,
        "preview did not become ready: {:?}",
        win.app.step_pane_snapshot()
    );
    let snap = win.app.step_pane_snapshot();
    assert_eq!(snap.preview_rows, 4);
    assert!(snap.has_statistics_band);
    assert!(win.has_drawn_containing("What it makes") && snap.status_lead.contains("4 rows"));

    // Valid edit updates row count live.
    let filtered = "CREATE OR REPLACE TABLE high_prices AS\nSELECT price, beds FROM prices WHERE price >= 30;\n";
    win.app.set_step_sql_text(&win.ctx, "high_prices", filtered);
    let updated = win.wait_until(PREVIEW_WAIT, |w| {
        let s = w.app.step_pane_snapshot();
        matches!(s.status, StepPreviewStatus::Ready) && s.preview_rows == 2
    });
    assert!(
        updated,
        "live preview did not update to 2 rows: {:?}",
        win.app.step_pane_snapshot()
    );

    // Invalid mid-edit SQL keeps last valid rows visible (faded) beneath one error line.
    win.app.set_step_sql_text(
        &win.ctx,
        "high_prices",
        "CREATE OR REPLACE TABLE high_prices AS SELECT FROM prices WHERE ;",
    );
    let errored = win.wait_until(PREVIEW_WAIT, |w| {
        matches!(
            w.app.step_pane_snapshot().status,
            StepPreviewStatus::ErrorStaleRows(_)
        )
    });
    assert!(
        errored,
        "expected stale-rows error state: {:?}",
        win.app.step_pane_snapshot()
    );
    let snap = win.app.step_pane_snapshot();
    assert_eq!(snap.preview_rows, 2, "last valid rows must remain visible");
    assert!(
        snap.preview_is_stale_faded,
        "stale rows must be marked faded"
    );
    assert!(snap.error_line.is_some(), "inline error line must appear");
}

#[test]
fn cte_cursor_and_chips_preview_active_cte_and_restore_final_select() {
    let (_g, dir) = isolate("cte_cursor_and_chips");
    write_file(
        &dir,
        "arcform.yaml",
        "name: cte_proto\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         steps:\n  \
         - name: load\n    \
           sql: models/load.sql\n    \
           produces:\n      \
           - raw_items\n  \
         - name: rollup\n    \
           sql: models/rollup.sql\n    \
           depends_on:\n      \
           - load\n    \
           produces:\n      \
           - summary\n",
    );
    write_file(
        &dir,
        "models/load.sql",
        "CREATE OR REPLACE TABLE raw_items AS SELECT 1 AS id;\n",
    );
    let cte_sql = "CREATE OR REPLACE TABLE summary AS\n\
                   WITH filtered AS (\n  \
                     SELECT id, grp FROM raw_items WHERE id >= 2\n\
                   ),\n\
                   counted AS (\n  \
                     SELECT grp, count(*) AS n FROM filtered GROUP BY grp\n\
                   )\n\
                   SELECT * FROM counted;\n";
    write_file(&dir, "models/rollup.sql", cte_sql);
    seed_duckdb(
        &dir.join("local.duckdb"),
        "CREATE TABLE raw_items AS SELECT * FROM (VALUES (1, 'a'), (2, 'a'), (3, 'b')) t(id, grp);",
    );

    let mut win = TestWin::new();
    win.open_trusted(&dir);
    win.click_step_row("rollup");
    let ready = win.wait_until(PREVIEW_WAIT, |w| {
        let s = w.app.step_pane_snapshot();
        matches!(s.status, StepPreviewStatus::Ready) && s.ctes.len() == 2
    });
    assert!(
        ready,
        "CTE chips not discovered: {:?}",
        win.app.step_pane_snapshot()
    );
    assert_eq!(win.app.step_pane_snapshot().preview_rows, 2);

    // Move cursor into `filtered` body without clicking a chip and verify preview follows.
    let filtered_body = cte_sql
        .find("SELECT id, grp")
        .expect("filtered body byte offset");
    win.app
        .set_step_cursor_byte(&win.ctx, "rollup", filtered_body);
    let cursor_cte_ready = win.wait_until(PREVIEW_WAIT, |w| {
        let s = w.app.step_pane_snapshot();
        s.active_cte.as_deref() == Some("filtered")
            && matches!(s.status, StepPreviewStatus::Ready)
            && s.preview_columns.iter().any(|c| c == "id")
    });
    assert!(
        cursor_cte_ready,
        "cursor move did not preview filtered CTE: {:?}",
        win.app.step_pane_snapshot()
    );
    assert!(
        win.app
            .step_pane_snapshot()
            .status_lead
            .contains("filtered"),
        "status lead must name the cursor-active CTE"
    );

    // Click `final SELECT` chip and verify final output returns.
    let final_chip = win
        .app
        .step_pane_snapshot()
        .final_chip
        .expect("final SELECT chip drawn");
    win.click(final_chip.center());
    let final_ready = win.wait_until(PREVIEW_WAIT, |w| {
        let s = w.app.step_pane_snapshot();
        s.active_cte.is_none()
            && matches!(s.status, StepPreviewStatus::Ready)
            && s.preview_columns.iter().any(|c| c == "n")
    });
    assert!(
        final_ready,
        "did not restore final SELECT: {:?}",
        win.app.step_pane_snapshot()
    );

    // Click `filtered` chip and verify active CTE preview and status lead.
    let filtered_chip = win
        .app
        .step_pane_snapshot()
        .cte_chips
        .iter()
        .find(|(name, _)| name == "filtered")
        .map(|(_, r)| *r)
        .expect("filtered chip drawn");
    win.click(filtered_chip.center());
    let cte_ready = win.wait_until(PREVIEW_WAIT, |w| {
        let s = w.app.step_pane_snapshot();
        s.active_cte.as_deref() == Some("filtered")
            && matches!(s.status, StepPreviewStatus::Ready)
            && s.preview_columns.iter().any(|c| c == "id")
    });
    assert!(
        cte_ready,
        "did not preview filtered CTE: {:?}",
        win.app.step_pane_snapshot()
    );
    assert!(
        win.app
            .step_pane_snapshot()
            .status_lead
            .contains("filtered"),
        "status lead must name the active CTE"
    );

    // Click `final SELECT` chip again and verify final output returns.
    let final_chip = win
        .app
        .step_pane_snapshot()
        .final_chip
        .expect("final SELECT chip drawn");
    win.click(final_chip.center());
    let final_ready = win.wait_until(PREVIEW_WAIT, |w| {
        let s = w.app.step_pane_snapshot();
        s.active_cte.is_none()
            && matches!(s.status, StepPreviewStatus::Ready)
            && s.preview_columns.iter().any(|c| c == "n")
    });
    assert!(
        final_ready,
        "did not restore final SELECT: {:?}",
        win.app.step_pane_snapshot()
    );
}

#[test]
fn cmd_s_rewrites_sql_check_and_measure_steps_and_handles_two_writer_conflict() {
    let (_g, dir) = isolate("cmd_s_rewrite_and_conflict");
    write_file(&dir, "prices.csv", "price\n10\n20\n30\n");
    write_file(
        &dir,
        "arcform.yaml",
        "name: rewrite_proto\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         steps:\n  \
         - name: load\n    \
           sql: models/load.sql\n    \
           produces:\n      \
           - prices\n  \
         - name: chk_positive\n    \
           check: checks/positive.sql\n    \
           risk: price must be positive\n    \
           depends_on:\n      \
           - load\n  \
         - name: meas_avg\n    \
           measure: measures/avg.sql\n    \
           depends_on:\n      \
           - load\n",
    );
    write_file(
        &dir,
        "models/load.sql",
        "CREATE OR REPLACE TABLE prices AS SELECT * FROM read_csv('./prices.csv');\n",
    );
    write_file(
        &dir,
        "checks/positive.sql",
        "SELECT * FROM prices WHERE price < 0;\n",
    );
    write_file(
        &dir,
        "measures/avg.sql",
        "SELECT avg(price) AS avg_price FROM prices;\n",
    );
    run_arc_now(&dir);

    let mut win = TestWin::new();
    win.open_trusted(&dir);
    win.click_step_row("load");
    let new_sql = "CREATE OR REPLACE TABLE prices AS SELECT price FROM read_csv('./prices.csv');\n";
    let new_chk = "SELECT * FROM prices WHERE price <= 0;\n";
    let new_meas = "SELECT max(price) AS max_price FROM prices;\n";
    win.app.set_step_sql_text(&win.ctx, "load", new_sql);
    win.click_step_row("chk_positive");
    win.app.set_step_sql_text(&win.ctx, "chk_positive", new_chk);
    win.click_step_row("meas_avg");
    win.app.set_step_sql_text(&win.ctx, "meas_avg", new_meas);
    win.settle();

    // Spine marks dirty step rows as unsaved and highlights the active row.
    let meas_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Step && r.label == "meas_avg")
        .expect("meas_avg spine row");
    assert!(
        meas_row.on_canvas.is_some(),
        "active step row must be marked on_canvas"
    );
    assert!(
        meas_row.kind.contains("unsaved"),
        "dirty step row must show unsaved mark, got {:?}",
        meas_row.kind
    );
    let load_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.matches_step("load"))
        .expect("load spine row");
    assert!(
        load_row.kind.contains("unsaved"),
        "dirty non-active step row must show unsaved mark, got {:?}",
        load_row.kind
    );

    win.chord(egui::Modifiers::COMMAND, egui::Key::S);
    assert_eq!(
        std::fs::read_to_string(dir.join("models/load.sql")).unwrap(),
        new_sql
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("checks/positive.sql")).unwrap(),
        new_chk
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("measures/avg.sql")).unwrap(),
        new_meas
    );
    assert!(!win.app.has_dirty_step_sql());
    let meas_row_after = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Step && r.label == "meas_avg")
        .expect("meas_avg spine row after Cmd+S");
    assert!(
        meas_row_after.on_canvas.is_some(),
        "active step row must stay on_canvas after Cmd+S"
    );
    assert!(
        !meas_row_after.kind.contains("unsaved"),
        "unsaved mark must clear on meas_avg after Cmd+S, got {:?}",
        meas_row_after.kind
    );
    let load_row_after = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.matches_step("load"))
        .expect("load spine row after Cmd+S");
    assert!(
        !load_row_after.kind.contains("unsaved"),
        "unsaved mark must clear on load after Cmd+S, got {:?}",
        load_row_after.kind
    );
    assert_eq!(
        win.app.protocol_model().pick(),
        Some(&Pick::Step("meas_avg".to_owned())),
        "Pick::Step must stay active after Cmd+S so Inspector keeps StepFacts"
    );
    assert!(
        !win.has_drawn_containing("Nothing selected"),
        "Inspector must never fall back to Nothing selected after Cmd+S"
    );

    // Partial failure: `load` saves cleanly before `meas_avg` hits a conflict.
    // `load` must still land on disk, clear dirty, and mark its edit overlay stale.
    let partial_load =
        "CREATE OR REPLACE TABLE prices AS SELECT price AS price FROM read_csv('./prices.csv');\n";
    let edited = "SELECT min(price) AS min_price FROM prices;\n";
    let external = "SELECT count(*) AS n FROM prices;\n";
    win.app.set_step_sql_text(&win.ctx, "load", partial_load);
    win.app.set_step_sql_text(&win.ctx, "meas_avg", edited);
    write_file(&dir, "measures/avg.sql", external);

    win.chord(egui::Modifiers::COMMAND, egui::Key::S);
    assert_eq!(
        std::fs::read_to_string(dir.join("models/load.sql")).unwrap(),
        partial_load,
        "already-saved step must remain written on partial failure"
    );
    assert!(
        !win.app.step_sql_buffer("load").unwrap().dirty,
        "already-saved step buffer must be clean after partial failure"
    );
    assert!(
        win.app.protocol_model().step_stale_state("load").is_some(),
        "EditOverlay must mark already-saved step stale even when a later step conflicted"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("measures/avg.sql")).unwrap(),
        external,
        "first Cmd+S must leave external edit untouched"
    );
    assert!(win.app.step_sql_buffer("meas_avg").unwrap().conflict_armed);
    assert!(win.app.step_pane_snapshot().conflict_notice.is_some());

    // Editing after conflict disarms the overwrite guard.
    let re_edited = "SELECT sum(price) AS total_price FROM prices;\n";
    win.app.set_step_sql_text(&win.ctx, "meas_avg", re_edited);
    assert!(
        !win.app.step_sql_buffer("meas_avg").unwrap().conflict_armed,
        "editing after conflict must clear conflict_armed"
    );
    assert!(win.app.step_pane_snapshot().conflict_notice.is_none());

    // Re-arm conflict with first Cmd+S.
    win.chord(egui::Modifiers::COMMAND, egui::Key::S);
    assert!(win.app.step_sql_buffer("meas_avg").unwrap().conflict_armed);
    assert_eq!(
        std::fs::read_to_string(dir.join("measures/avg.sql")).unwrap(),
        external
    );

    // Run aborts while conflict is armed.
    assert!(!win.app.run_protocol(&win.ctx));

    // Second consecutive Cmd+S overwrites disk.
    win.chord(egui::Modifiers::COMMAND, egui::Key::S);
    assert_eq!(
        std::fs::read_to_string(dir.join("measures/avg.sql")).unwrap(),
        re_edited
    );
    assert!(!win.app.step_sql_buffer("meas_avg").unwrap().conflict_armed);

    // Reload from disk restores disk bytes and clears dirty.
    win.app
        .set_step_sql_text(&win.ctx, "meas_avg", "SELECT 1 AS discarded;\n");
    write_file(&dir, "measures/avg.sql", external);
    let reload_rect = win
        .app
        .step_pane_snapshot()
        .reload_button
        .expect("Reload from disk button");
    win.click(reload_rect.center());
    assert_eq!(
        win.app.step_sql_buffer("meas_avg").unwrap().current,
        external
    );
    assert!(!win.app.step_sql_buffer("meas_avg").unwrap().dirty);
}

#[test]
fn run_auto_saves_dirty_sql_or_aborts_on_refusal_and_hands_off_db_lock() {
    let (_g, dir) = isolate("run_autosave_and_db_lock");
    write_file(&dir, "items.csv", "id,val\n1,10\n2,20\n");
    write_file(
        &dir,
        "arcform.yaml",
        "name: run_handoff\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         steps:\n  \
         - name: load\n    \
           sql: models/load.sql\n    \
           produces:\n      \
           - items\n  \
         - name: doubled\n    \
           sql: models/doubled.sql\n    \
           depends_on:\n      \
           - load\n    \
           produces:\n      \
           - items_doubled\n",
    );
    write_file(
        &dir,
        "models/load.sql",
        "CREATE OR REPLACE TABLE items AS SELECT * FROM read_csv('./items.csv');\n",
    );
    write_file(
        &dir,
        "models/doubled.sql",
        "CREATE OR REPLACE TABLE items_doubled AS SELECT id, val * 2 AS val2 FROM items;\n",
    );
    run_arc_now(&dir);
    let db_path = dir.join("local.duckdb");

    let mut win = TestWin::new();
    win.open_trusted(&dir);
    win.click_step_row("doubled");
    let ready = win.wait_until(PREVIEW_WAIT, |w| {
        matches!(w.app.step_pane_snapshot().status, StepPreviewStatus::Ready)
    });
    assert!(ready);

    // Edit valid SQL without pressing Cmd+S, then Run.
    let tripled =
        "CREATE OR REPLACE TABLE items_doubled AS SELECT id, val * 3 AS val3 FROM items;\n";
    win.app.set_step_sql_text(&win.ctx, "doubled", tripled);
    assert!(win.app.run_protocol(&win.ctx));
    assert_eq!(
        std::fs::read_to_string(dir.join("models/doubled.sql")).unwrap(),
        tripled,
        "Run must auto-save dirty SQL before spawning arc"
    );
    let landed = win.wait_until(Duration::from_secs(20), |w| !w.app.run_in_progress());
    assert!(landed, "run did not finish: {}", win.said());
    assert!(!ProtocolDbGate::for_db(&db_path).is_run_active());
    assert_eq!(
        win.app.protocol_model().pick(),
        Some(&Pick::Step("doubled".to_owned()))
    );
    win.settle();
    let doubled_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.matches_step("doubled"))
        .expect("doubled spine row after run");
    assert!(
        doubled_row.on_canvas.is_some(),
        "spine row for doubled must remain marked after run lands"
    );

    // `own_files::run_preview` succeeds while StepPane preview is open and resets gate.
    assert!(own_files::run_preview(&dir, &runner()).is_ok());
    assert!(!ProtocolDbGate::for_db(&db_path).is_run_active());

    // Add an unrun downstream step and trigger a concurrent node preview run
    // while StepPane holds a warm preview connection.
    write_file(
        &dir,
        "arcform.yaml",
        "name: run_handoff\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         steps:\n  \
         - name: load\n    \
           sql: models/load.sql\n    \
           produces:\n      \
           - items\n  \
         - name: doubled\n    \
           sql: models/doubled.sql\n    \
           depends_on:\n      \
           - load\n    \
           produces:\n      \
           - items_doubled\n  \
         - name: extra\n    \
           sql: models/extra.sql\n    \
           depends_on:\n      \
           - load\n    \
           produces:\n      \
           - items_extra\n",
    );
    write_file(
        &dir,
        "models/extra.sql",
        "CREATE OR REPLACE TABLE items_extra AS SELECT id, val + 1 AS val_plus FROM items;\n",
    );
    win.open_trusted(&dir);
    // Open a ran table first so `model.source()` is established (matching how
    // `node_preview_run` triggers previews when clicking an unrun table row).
    win.expand_spine();
    win.settle();
    let items_asset = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "items")
        .cloned()
        .expect("items spine asset row");
    win.click(items_asset.rect.center());
    win.click_step_row("doubled");
    let re_ready = win.wait_until(PREVIEW_WAIT, |w| {
        matches!(w.app.step_pane_snapshot().status, StepPreviewStatus::Ready)
    });
    assert!(
        re_ready,
        "StepPane preview did not reopen after manifest update: {:?}",
        win.app.step_pane_snapshot()
    );
    let extra_asset = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "items_extra")
        .cloned()
        .expect("items_extra spine asset row");
    win.click(extra_asset.rect.center());
    let mut saw_preview_running = win.app.node_preview_running();
    let preview_done = win.wait_until(Duration::from_secs(20), |w| {
        saw_preview_running |= w.app.node_preview_running();
        !w.app.node_preview_running() && w.app.protocol_model().step_ran("extra")
    });
    assert!(
        preview_done,
        "concurrent node preview run did not finish and record extra (saw_running={saw_preview_running}, said={})",
        win.said()
    );
    assert!(
        win.app.protocol_model().step_ran("extra"),
        "extra step must be recorded as run by the concurrent node preview"
    );
    {
        let cfg = duckdb::Config::default()
            .access_mode(duckdb::AccessMode::ReadOnly)
            .expect("readonly duckdb config");
        let conn = duckdb::Connection::open_with_flags(&db_path, cfg).expect("open db readonly");
        let extra_rows: i64 = conn
            .query_row("SELECT count(*) FROM items_extra", [], |r| r.get(0))
            .expect("count items_extra");
        assert_eq!(
            extra_rows, 2,
            "concurrent node preview must create items_extra"
        );
    }
    assert!(!ProtocolDbGate::for_db(&db_path).is_run_active());
    assert!(
        !win.said().to_lowercase().contains("lock"),
        "unexpected lock error during concurrent node preview run: {}",
        win.said()
    );
    win.click_step_row("doubled");
    let back_ready = win.wait_until(PREVIEW_WAIT, |w| {
        matches!(w.app.step_pane_snapshot().status, StepPreviewStatus::Ready)
    });
    assert!(
        back_ready,
        "StepPane did not recover after node preview run"
    );

    // Holding `own_files::protocol_database_lock(dir)` causes StepPane needing a fresh
    // connection to report RunInProgress promptly without blocking on the lock.
    {
        let _held = own_files::protocol_database_lock(&dir);
        win.app.set_step_sql_text(
            &win.ctx,
            "doubled",
            "CREATE OR REPLACE TABLE items_doubled AS SELECT * FROM read_csv('./items.csv');\n",
        );
        win.app.step_pane_trigger_preview_now(&win.ctx, "doubled");
        let saw_busy = win.wait_until(Duration::from_secs(3), |w| {
            matches!(
                w.app.step_pane_snapshot().status,
                StepPreviewStatus::RunInProgress
            )
        });
        assert!(
            saw_busy,
            "expected RunInProgress without blocking: {:?}",
            win.app.step_pane_snapshot()
        );
    }
    // The preview comes once the lock is free, without being asked for again.
    let after_reader = win.wait_until(PREVIEW_WAIT, |w| {
        matches!(w.app.step_pane_snapshot().status, StepPreviewStatus::Ready)
    });
    assert!(after_reader, "{:?}", win.app.step_pane_snapshot());

    // Swapping documents while a run is in flight releases the DB gate cleanly once done.
    let swap_dir = scratch_root().join("work/run_swap_target");
    let _ = std::fs::remove_dir_all(&swap_dir);
    std::fs::create_dir_all(&swap_dir).expect("mkdir swap");
    write_file(
        &swap_dir,
        "arcform.yaml",
        "name: swap_target\n\
         engine: duckdb\n\
         db: other.duckdb\n\
         steps:\n  \
         - name: seed\n    \
           sql: models/seed.sql\n    \
           produces:\n      \
           - t_other\n",
    );
    write_file(
        &swap_dir,
        "models/seed.sql",
        "CREATE OR REPLACE TABLE t_other AS SELECT 1 AS k;\n",
    );
    win.app.set_step_sql_text(&win.ctx, "doubled", tripled);
    assert!(win.app.run_protocol(&win.ctx));
    win.open_trusted(&swap_dir);
    let gate_released = win.wait_until(Duration::from_secs(20), |_| {
        !ProtocolDbGate::for_db(&db_path).is_run_active()
    });
    assert!(
        gate_released,
        "DB gate must return to false after document swap during in-flight run"
    );

    // Return to `dir` and verify broken SQL aborts Run and focuses offending step.
    win.open_trusted(&dir);
    win.click_step_row("doubled");
    win.app
        .set_step_sql_text(&win.ctx, "doubled", "SELECT FROM WHERE ;");
    assert!(
        !win.app.run_protocol(&win.ctx),
        "Run must abort on broken SQL"
    );
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Step {
            step: "doubled".to_owned()
        }
    );
    assert!(win.app.step_pane_snapshot().save_error.is_some());

    // Secrets preflight sheet leaves `is_run_active()` false until `launch_run` spawns arc.
    let (_g2, sdir) = ((), scratch_root().join("work/run_secrets_gate"));
    let _ = std::fs::remove_dir_all(&sdir);
    std::fs::create_dir_all(&sdir).expect("mkdir");
    write_file(
        &sdir,
        "arcform.yaml",
        "name: secret_gate\n\
         engine: duckdb\n\
         db: secret.duckdb\n\
         secrets:\n  \
         API_TOKEN:\n    \
           description: test token\n\
         steps:\n  \
         - name: load\n    \
           sql: models/load.sql\n    \
           produces:\n      \
           - t\n",
    );
    write_file(
        &sdir,
        "models/load.sql",
        "CREATE OR REPLACE TABLE t AS SELECT 1 AS x;\n",
    );
    let mut swin = TestWin::new();
    swin.open_trusted(&sdir);
    let _ = swin.app.run_protocol(&swin.ctx);
    swin.settle();
    assert!(
        !ProtocolDbGate::for_db(&sdir.join("secret.duckdb")).is_run_active(),
        "is_run_active must stay false while waiting on Secrets sheet"
    );
    swin.chord(egui::Modifiers::NONE, egui::Key::Escape);
    assert!(
        !ProtocolDbGate::for_db(&sdir.join("secret.duckdb")).is_run_active(),
        "is_run_active must stay false after cancelling Secrets sheet"
    );
}

#[test]
fn cmd_w_keeps_dirty_sql_across_in_place_reload_and_document_swap_clears() {
    let (_g, dir_a) = isolate("swap_proto_a");
    let dir_b = scratch_root().join("work/swap_proto_b");
    let _ = std::fs::remove_dir_all(&dir_b);
    std::fs::create_dir_all(&dir_b).expect("mkdir b");

    let manifest = "name: proto_a\n\
                    engine: duckdb\n\
                    db: local.duckdb\n\
                    steps:\n  \
                    - name: load\n    \
                      sql: models/load.sql\n    \
                      produces:\n      \
                      - t_a\n";
    let sql_a = "CREATE OR REPLACE TABLE t_a AS SELECT 1 AS a;\n";
    write_file(&dir_a, "arcform.yaml", manifest);
    write_file(&dir_a, "models/load.sql", sql_a);
    seed_duckdb(
        &dir_a.join("local.duckdb"),
        "CREATE TABLE t_a AS SELECT 1 AS a;",
    );

    let sql_b = "CREATE OR REPLACE TABLE t_b AS SELECT 2 AS b;\n";
    write_file(
        &dir_b,
        "arcform.yaml",
        "name: proto_b\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         steps:\n  \
         - name: load\n    \
           sql: models/load.sql\n    \
           produces:\n      \
           - t_b\n",
    );
    write_file(&dir_b, "models/load.sql", sql_b);
    seed_duckdb(
        &dir_b.join("local.duckdb"),
        "CREATE TABLE t_b AS SELECT 2 AS b;",
    );

    let mut win = TestWin::new();
    win.open_trusted(&dir_a);
    win.click_step_row("load");
    let dirty_a = "CREATE OR REPLACE TABLE t_a AS SELECT 999 AS a;\n";
    win.app.set_step_sql_text(&win.ctx, "load", dirty_a);

    // Cmd+W closes Step tab silently while keeping dirty SQL in memory.
    win.chord(egui::Modifiers::COMMAND, egui::Key::W);
    assert!(win.app.has_dirty_step_sql());
    assert_eq!(
        win.app.step_sql_buffer("load").map(|b| b.current.as_str()),
        Some(dirty_a)
    );

    // Clicking another table in the same Protocol preserves the dirty SQL buffer.
    let t_a_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "t_a")
        .cloned()
        .expect("t_a asset row");
    win.click(t_a_row.rect.center());
    assert!(
        win.app.has_dirty_step_sql(),
        "dirty step SQL buffer must survive same-Protocol table navigation"
    );
    assert_eq!(
        win.app.step_sql_buffer("load").map(|b| b.current.as_str()),
        Some(dirty_a)
    );

    // Re-click the step row and assert dirty SQL edit survived.
    win.click_step_row("load");
    assert_eq!(
        win.app.step_sql_buffer("load").map(|b| b.current.as_str()),
        Some(dirty_a)
    );

    // Home triggers Leaving guard when SQL buffer is dirty, and CloseWithoutSaving
    // writes nothing to chart Versions history.
    let history_before = list_files_recursive(&scratch_root().join("history"));
    win.app
        .leave(&win.ctx, brightfield_shell::window::Leaving::Home);
    assert!(win.app.close_question().is_some());
    win.app.answer_close_question(
        &win.ctx,
        brightfield_shell::overlays::CloseAnswer::CloseWithoutSaving,
    );
    win.settle();
    assert!(!win.app.has_dirty_step_sql());
    let history_after = list_files_recursive(&scratch_root().join("history"));
    assert_eq!(
        history_after, history_before,
        "CloseWithoutSaving must write nothing to chart Versions history"
    );

    // Open Protocol A, dirty `load`, then swap to Protocol B (also with step `load`).
    win.open_trusted(&dir_a);
    win.click_step_row("load");
    win.app.set_step_sql_text(&win.ctx, "load", dirty_a);
    win.open_trusted(&dir_b);
    win.click_step_row("load");
    assert_eq!(
        win.app.step_sql_buffer("load").map(|b| b.current.as_str()),
        Some(sql_b),
        "second Protocol must show its own SQL with zero leaked buffers"
    );
    assert!(!win.app.has_dirty_step_sql());
}

/// The same hold for a Protocol the window started on: the first change of
/// documents in it is not a change of Protocol.
#[test]
fn unsaved_sql_outlives_a_table_click_in_a_protocol_the_window_started_on() {
    let (_g, dir) = isolate("started_proto");
    write_file(
        &dir,
        "arcform.yaml",
        "name: started\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         steps:\n  \
         - name: load\n    \
           sql: models/load.sql\n    \
           produces:\n      \
           - t_a\n",
    );
    write_file(
        &dir,
        "models/load.sql",
        "CREATE OR REPLACE TABLE t_a AS SELECT 1 AS a;\n",
    );
    seed_duckdb(
        &dir.join("local.duckdb"),
        "CREATE TABLE t_a AS SELECT 1 AS a;",
    );
    trust::Store::current().trust(&dir).expect("trust dir");
    let manifest = dir.join("arcform.yaml");
    let boot = Boot::open(&manifest.to_string_lossy(), Flow::Vertical, None).expect("it opens");
    let mut win = TestWin::new();
    win.app = MeridianApp::headless(boot, Mode::Light).running_with(Some(runner()));
    win.settle();
    win.click_step_row("load");
    let typed = "CREATE OR REPLACE TABLE t_a AS SELECT 999 AS a;\n";
    win.app.set_step_sql_text(&win.ctx, "load", typed);

    let table = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "t_a")
        .cloned()
        .expect("t_a asset row");
    win.click(table.rect.center());
    win.settle();
    assert_eq!(
        win.app.step_sql_buffer("load").map(|b| b.current.as_str()),
        Some(typed)
    );
}

#[test]
fn untrusted_protocol_step_pane_is_read_only_with_no_preview_or_save() {
    let (_g, dir) = isolate("untrusted_step_pane");
    let sql = "CREATE OR REPLACE TABLE t AS SELECT 42 AS answer;\n";
    write_file(
        &dir,
        "arcform.yaml",
        "name: untrusted_proto\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         steps:\n  \
         - name: load\n    \
           sql: models/load.sql\n    \
           produces:\n      \
           - t\n",
    );
    write_file(&dir, "models/load.sql", sql);
    seed_duckdb(
        &dir.join("local.duckdb"),
        "CREATE TABLE t AS SELECT 42 AS answer;",
    );

    let mut win = TestWin::new();
    win.open_untrusted(&dir);
    assert!(win.app.restricted().is_some());
    win.click_step_row("load");
    let snap = win.app.step_pane_snapshot();
    assert!(snap.is_read_only);
    assert_eq!(snap.status, StepPreviewStatus::NeedsTrust);
    assert!(!win.app.step_pane_has_warm_preview());
    assert!(
        win.has_drawn_containing("Trust this Protocol in the banner over the canvas to preview"),
        "expected 'trust' notice in drawn frame"
    );
    assert!(
        matches!(
            win.app.availability_of("save-protocol"),
            Some(brightfield_keys::Availability::Missing(ref msg))
                if msg.to_lowercase().contains("trust")
        ),
        "SAVE_PROTOCOL must be disabled with trust message on untrusted Protocol, got {:?}",
        win.app.availability_of("save-protocol")
    );

    // Trusting keeps StepPane open with Pick::Step restored and turns writable + live preview on.
    assert!(win.app.trust_restricted(&win.ctx, TrustScope::Protocol));
    win.settle();
    assert!(win.app.restricted().is_none());
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Step {
            step: "load".to_owned()
        }
    );
    assert_eq!(
        win.app.protocol_model().pick(),
        Some(&Pick::Step("load".to_owned()))
    );
    assert!(!win.app.step_pane_snapshot().is_read_only);
    win.app.set_step_sql_text(
        &win.ctx,
        "load",
        "CREATE OR REPLACE TABLE t AS SELECT 43 AS answer;\n",
    );
    assert_eq!(
        win.app.availability_of("save-protocol"),
        Some(brightfield_keys::Availability::Available),
        "SAVE_PROTOCOL must become available after trusting and editing"
    );
    let ready = win.wait_until(PREVIEW_WAIT, |w| {
        matches!(w.app.step_pane_snapshot().status, StepPreviewStatus::Ready)
    });
    assert!(
        ready,
        "live preview did not start after trust: {:?}",
        win.app.step_pane_snapshot()
    );
}

#[test]
fn operator_step_renders_step_values_and_output_grid_and_check_zero_rows_passes() {
    let (_g, dir) = isolate("op_and_check_step");
    write_file(&dir, "items.csv", "id,val,name\n1,10,alpha\n2,20,beta\n");
    write_file(
        &dir,
        "arcform.yaml",
        "name: op_check_proto\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         steps:\n  \
         - name: load\n    \
           sql: models/load.sql\n    \
           produces:\n      \
           - items\n  \
         - name: convert_items\n    \
           op: convert_charset@1\n    \
           depends_on:\n      \
           - load\n    \
           produces:\n      \
           - items_utf8\n    \
           with:\n      \
             input: items\n      \
             output: items_utf8\n      \
             column: name\n      \
             from: utf-8\n      \
             to: utf-8\n  \
         - name: chk_ok\n    \
           check: checks/ok.sql\n    \
           risk: val must be non-negative\n    \
           depends_on:\n      \
           - load\n",
    );
    write_file(
        &dir,
        "models/load.sql",
        "CREATE OR REPLACE TABLE items AS SELECT * FROM read_csv('./items.csv');\n",
    );
    write_file(
        &dir,
        "checks/ok.sql",
        "SELECT * FROM items WHERE val < 0;\n",
    );
    run_arc_now(&dir);

    let mut win = TestWin::new();
    win.open_trusted(&dir);
    win.click_step_row("convert_items");
    let snap = win.app.step_pane_snapshot();
    assert!(snap.is_op_step);
    let values_ready = win.wait_until(PREVIEW_WAIT, |w| {
        matches!(
            w.app.step_values_view(),
            Some(brightfield_shell::protocol::StepValuesView::Ready(_))
        )
    });
    assert!(
        values_ready,
        "op step_values did not become Ready: {:?}",
        win.app.step_values_view()
    );
    let grid_ready = win.wait_until(PREVIEW_WAIT, |w| {
        let s = w.app.step_pane_snapshot();
        matches!(s.status, StepPreviewStatus::Ready)
            && s.preview_rows == 2
            && s.preview_columns.iter().any(|c| c == "name")
    });
    assert!(
        grid_ready,
        "op output grid did not render 2 rows with name column: {:?}",
        win.app.step_pane_snapshot()
    );

    win.click_step_row("chk_ok");
    let ready = win.wait_until(PREVIEW_WAIT, |w| {
        let s = w.app.step_pane_snapshot();
        s.is_check_step && matches!(s.status, StepPreviewStatus::Ready)
    });
    assert!(
        ready,
        "check preview not ready: {:?}",
        win.app.step_pane_snapshot()
    );
    assert_eq!(
        win.app.step_pane_snapshot().check_pass_line.as_deref(),
        Some("0 failing rows \u{b7} check passes")
    );
}

#[test]
fn typed_step_opens_editable_in_step_pane_and_records_on_save() {
    let (_g, dir) = isolate("typed_step_save");
    write_file(&dir, "prices.csv", "price,beds\n10,1\n20,2\n30,3\n");
    write_file(
        &dir,
        "arcform.yaml",
        "name: typed_proto\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         steps:\n  \
         - name: load\n    \
           sql: models/load.sql\n    \
           produces:\n      \
           - prices\n",
    );
    write_file(
        &dir,
        "models/load.sql",
        "CREATE OR REPLACE TABLE prices AS SELECT * FROM read_csv('./prices.csv');\n",
    );
    run_arc_now(&dir);

    let mut win = TestWin::new();
    win.open_trusted(&dir);
    let typed = brightfield_shell::typed_sql::TypedStep {
        name: "expensive".to_owned(),
        statement: "SELECT price FROM prices WHERE price >= 20".to_owned(),
        reads: vec!["prices".to_owned()],
        rows: None,
        operation: None,
        check: None,
        patch: None,
        operator: None,
        join_config: None,
        command: None,
        destination: None,
        extensions: Vec::new(),
    };
    win.app.keep_typed_step_for_test(typed);
    win.click_step_row("expensive");
    let edited = "SELECT price FROM prices WHERE price >= 30";
    win.app.set_step_sql_text(&win.ctx, "expensive", edited);
    win.chord(egui::Modifiers::COMMAND, egui::Key::S);
    let manifest = std::fs::read_to_string(dir.join("arcform.yaml")).unwrap();
    assert!(
        manifest.contains("expensive"),
        "expected arc sql record to write expensive step into manifest:\n{manifest}"
    );
    let sql_rel = step_sql_path_in_manifest(&manifest, "expensive")
        .expect("sql path for recorded expensive step");
    let written_sql = std::fs::read_to_string(dir.join(&sql_rel)).unwrap();
    assert!(
        written_sql.contains("price >= 30"),
        "expected edited SQL in {sql_rel}, got:\n{written_sql}"
    );
    assert!(
        !written_sql.contains("price >= 20"),
        "stale unedited SQL must not remain in {sql_rel}:\n{written_sql}"
    );
    assert!(!win.app.has_dirty_step_sql());
}

#[test]
fn missing_upstream_fires_when_db_exists_without_table_and_when_db_deleted() {
    let (_g, dir) = isolate("missing_upstream_db_states");
    write_file(
        &dir,
        "arcform.yaml",
        "name: missing_upstream_proto\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         steps:\n  \
         - name: load\n    \
           sql: models/load.sql\n    \
           produces:\n      \
           - prices\n  \
         - name: enrich\n    \
           sql: models/enrich.sql\n    \
           depends_on:\n      \
           - load\n    \
           produces:\n      \
           - enriched\n  \
         - name: report\n    \
           sql: models/report.sql\n    \
           depends_on:\n      \
           - enrich\n    \
           produces:\n      \
           - reported\n",
    );
    write_file(
        &dir,
        "models/load.sql",
        "CREATE OR REPLACE TABLE prices AS SELECT 10 AS price;\n",
    );
    write_file(
        &dir,
        "models/enrich.sql",
        "CREATE OR REPLACE TABLE enriched AS SELECT price * 2 AS doubled FROM prices;\n",
    );
    write_file(
        &dir,
        "models/report.sql",
        "CREATE OR REPLACE TABLE reported AS SELECT doubled FROM enriched;\n",
    );
    // `local.duckdb` exists and holds `prices`, while `enrich` has never run.
    let db_path = dir.join("local.duckdb");
    seed_duckdb(&db_path, "CREATE TABLE prices AS SELECT 10 AS price;");

    let mut win = TestWin::new();
    win.open_trusted(&dir);
    win.click_step_row("report");
    let saw_missing = win.wait_until(PREVIEW_WAIT, |w| {
        matches!(
            w.app.step_pane_snapshot().status,
            StepPreviewStatus::MissingUpstream(ref steps) if steps == &vec!["enrich".to_owned()]
        )
    });
    assert!(
        saw_missing,
        "expected MissingUpstream([\"enrich\"]) when DB exists without upstream table, got {:?}",
        win.app.step_pane_snapshot()
    );
    assert!(
        win.has_drawn_containing("enrich must run before this step can be previewed. Choose Run."),
        "expected calm notice naming enrich"
    );

    // Deleting `local.duckdb` externally after an earlier ready preview still reports MissingUpstream.
    win.click_step_row("enrich");
    let enrich_ready = win.wait_until(PREVIEW_WAIT, |w| {
        matches!(w.app.step_pane_snapshot().status, StepPreviewStatus::Ready)
    });
    assert!(
        enrich_ready,
        "enrich did not preview Ready: {:?}",
        win.app.step_pane_snapshot()
    );
    std::fs::remove_file(&db_path).expect("delete local.duckdb");
    win.app.step_pane_trigger_preview_now(&win.ctx, "enrich");
    let saw_deleted_missing = win.wait_until(PREVIEW_WAIT, |w| {
        matches!(
            w.app.step_pane_snapshot().status,
            StepPreviewStatus::MissingUpstream(ref steps) if steps == &vec!["load".to_owned()]
        )
    });
    assert!(
        saw_deleted_missing,
        "expected MissingUpstream([\"load\"]) after external DB deletion, got {:?}",
        win.app.step_pane_snapshot()
    );
}

/// A Protocol whose `doubled` step reads `items`, made already, open on
/// `doubled` with its preview ready. Answers the window and the database.
fn open_on_doubled(dir: &Path) -> (TestWin, PathBuf) {
    write_file(
        dir,
        "arcform.yaml",
        "name: writer_wait\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         steps:\n  \
         - name: load\n    \
           sql: models/load.sql\n    \
           produces:\n      \
           - items\n  \
         - name: doubled\n    \
           sql: models/doubled.sql\n    \
           depends_on:\n      \
           - load\n    \
           produces:\n      \
           - items_doubled\n",
    );
    write_file(
        dir,
        "models/load.sql",
        "CREATE OR REPLACE TABLE items AS SELECT 10 AS val;\n",
    );
    write_file(
        dir,
        "models/doubled.sql",
        "CREATE OR REPLACE TABLE items_doubled AS SELECT val * 2 AS val2 FROM items;\n",
    );
    let db = dir.join("local.duckdb");
    seed_duckdb(&db, "CREATE TABLE items AS SELECT 10 AS val;");
    let mut win = TestWin::new();
    win.open_trusted(dir);
    win.click_step_row("doubled");
    let ready = win.wait_until(PREVIEW_WAIT, |w| {
        matches!(w.app.step_pane_snapshot().status, StepPreviewStatus::Ready)
    });
    assert!(ready, "{:?}", win.app.step_pane_snapshot());
    (win, db)
}

/// Edit `doubled` so its preview opens the database again: it reads a file.
fn ask_for_a_fresh_open(win: &mut TestWin, dir: &Path) {
    write_file(dir, "more.csv", "val\n1\n2\n");
    win.app.set_step_sql_text(
        &win.ctx,
        "doubled",
        "CREATE OR REPLACE TABLE items_doubled AS \
         SELECT i.val FROM items i, read_csv('./more.csv') m;\n",
    );
    win.app.step_pane_trigger_preview_now(&win.ctx, "doubled");
}

/// Renaming a Protocol and dropping a table left out of its model hold the
/// run's gate while they write, and no run lands to ask for the preview again.
#[test]
fn a_preview_refused_by_a_write_that_is_no_run_comes_once_the_write_ends() {
    let (_g, dir) = isolate("write_that_is_no_run");
    let (mut win, db) = open_on_doubled(&dir);

    let writing = ProtocolDbGate::for_db(&db).begin_run_guard();
    ask_for_a_fresh_open(&mut win, &dir);
    let refused = win.wait_until(PREVIEW_WAIT, |w| {
        matches!(
            w.app.step_pane_snapshot().status,
            StepPreviewStatus::RunInProgress
        )
    });
    assert!(refused, "{:?}", win.app.step_pane_snapshot());
    drop(writing);

    let came = win.wait_until(PREVIEW_WAIT, |w| {
        matches!(w.app.step_pane_snapshot().status, StepPreviewStatus::Ready)
    });
    assert!(came, "{:?}", win.app.step_pane_snapshot());
}

/// A write that starts while the preview is opening the database stops that
/// preview, whether the write is still going when the preview notices or over.
#[test]
fn a_preview_stopped_by_a_write_is_asked_for_again() {
    for over_when_noticed in [false, true] {
        let (_g, dir) = isolate("stopped_by_a_write");
        let (mut win, db) = open_on_doubled(&dir);
        let gate = ProtocolDbGate::for_db(&db);

        // The preview waits at the attach, past its first look at the gate.
        let attaching = gate.lock_attach();
        ask_for_a_fresh_open(&mut win, &dir);
        std::thread::sleep(Duration::from_secs(1));
        assert!(
            matches!(
                win.app.step_pane_snapshot().status,
                StepPreviewStatus::Pending
            ),
            "{:?}",
            win.app.step_pane_snapshot()
        );
        // The write signals the preview to stop, then waits at the attach too.
        let writer = std::thread::spawn({
            let gate = std::sync::Arc::clone(&gate);
            move || gate.begin_run()
        });
        while !gate.is_run_active() {
            std::thread::sleep(Duration::from_millis(1));
        }
        std::thread::sleep(Duration::from_millis(200));
        if over_when_noticed {
            gate.end_run();
        }
        drop(attaching);
        writer.join().expect("the write has the database");
        if !over_when_noticed {
            let refused = win.wait_until(PREVIEW_WAIT, |w| {
                matches!(
                    w.app.step_pane_snapshot().status,
                    StepPreviewStatus::RunInProgress
                )
            });
            assert!(refused, "{:?}", win.app.step_pane_snapshot());
            gate.end_run();
        }

        let came = win.wait_until(PREVIEW_WAIT, |w| {
            matches!(w.app.step_pane_snapshot().status, StepPreviewStatus::Ready)
        });
        assert!(
            came,
            "over when noticed: {over_when_noticed}, {:?}",
            win.app.step_pane_snapshot()
        );
    }
}

#[test]
fn parameterised_step_substitutes_manifest_param_default() {
    let (_g, dir) = isolate("param_default");
    write_file(
        &dir,
        "arcform.yaml",
        "name: param_proto\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         params:\n  \
           greeting:\n    \
             default: hello-preview\n\
         steps:\n  \
         - name: greet\n    \
           sql: models/greet.sql\n    \
           produces:\n      \
           - greeted\n",
    );
    write_file(
        &dir,
        "models/greet.sql",
        "CREATE OR REPLACE TABLE greeted AS SELECT getenv('ARC_PARAM_GREETING') AS msg;\n",
    );

    let mut win = TestWin::new();
    win.open_trusted(&dir);
    win.click_step_row("greet");
    let ready = win.wait_until(PREVIEW_WAIT, |w| {
        matches!(w.app.step_pane_snapshot().status, StepPreviewStatus::Ready)
    });
    assert!(
        ready,
        "parameterised step did not preview Ready: {:?}",
        win.app.step_pane_snapshot()
    );
    let snap = win.app.step_pane_snapshot();
    assert_eq!(snap.preview_rows, 1);
    assert_eq!(
        snap.preview_cell_sample,
        vec![vec!["hello-preview".to_owned()]]
    );
}

#[test]
fn step_pane_preview_follows_run_parameters_typed_in_inspector() {
    let (_g, dir) = isolate("param_inspector_live");
    write_file(
        &dir,
        "arcform.yaml",
        "name: param_live\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         params:\n  \
           region:\n    \
             default: north\n\
         steps:\n  \
         - name: seed\n    \
           sql: models/seed.sql\n    \
           produces:\n      \
           - sales\n  \
         - name: picked\n    \
           sql: models/picked.sql\n    \
           depends_on:\n      \
           - seed\n    \
           produces:\n      \
           - picked\n",
    );
    write_file(
        &dir,
        "models/seed.sql",
        "CREATE OR REPLACE TABLE sales AS\n\
         SELECT * FROM (VALUES ('north', 10), ('north', 20), ('south', 99)) t(region, amount);\n",
    );
    write_file(
        &dir,
        "models/picked.sql",
        "CREATE OR REPLACE TABLE picked AS\n\
         SELECT region, amount FROM sales\n\
         WHERE region = getenv('ARC_PARAM_REGION')\n\
         ORDER BY amount;\n",
    );

    // Run once with the manifest default (`region=north`) so the last run
    // records `region=north` and the upstream table `sales` exists in DuckDB.
    run_arc_now(&dir);

    let mut win = TestWin::new();
    win.open_trusted(&dir);
    let settled = win.wait_until(Duration::from_secs(60), |w| !w.app.run_in_progress());
    assert!(settled, "initial protocol open did not finish in time");
    win.open_inspector_rail();
    win.click_step_row("picked");

    let north_rows = vec![
        vec!["north".to_owned(), "10".to_owned()],
        vec!["north".to_owned(), "20".to_owned()],
    ];
    let south_rows = vec![vec!["south".to_owned(), "99".to_owned()]];

    let ready_north = win.wait_until(Duration::from_secs(60), |w| {
        let s = w.app.step_pane_snapshot();
        matches!(s.status, StepPreviewStatus::Ready) && s.preview_cell_sample == north_rows
    });
    assert!(
        ready_north,
        "initial step preview did not show north rows: {:?}",
        win.app.step_pane_snapshot()
    );

    // Type `south` in the Inspector's Run parameters field while `StepPane` is
    // open: the preview must re-run with `ARC_PARAM_REGION=south` without
    // needing a Protocol Run.
    win.type_into(run_params::field_id("region"), "south");
    let ready_south = win.wait_until(Duration::from_secs(60), |w| {
        let s = w.app.step_pane_snapshot();
        matches!(s.status, StepPreviewStatus::Ready) && s.preview_cell_sample == south_rows
    });
    assert!(
        ready_south,
        "typing south in Run parameters did not refresh step preview: {:?}",
        win.app.step_pane_snapshot()
    );

    // Run the Protocol with `south` so the last run records `region=south`
    // (`cli`), then clear the field back to empty: preview must revert to
    // `north` (the manifest default that the next Run will use).
    win.run_protocol_and_wait();
    win.open_inspector_rail();
    win.type_into(run_params::field_id("region"), "");
    let reverted_north = win.wait_until(Duration::from_secs(60), |w| {
        let s = w.app.step_pane_snapshot();
        matches!(s.status, StepPreviewStatus::Ready) && s.preview_cell_sample == north_rows
    });
    assert!(
        reverted_north,
        "clearing Run parameters after a cli run did not revert step preview to default: {:?}",
        win.app.step_pane_snapshot()
    );

    // Leave `StepPane` for the Graph, type `south` while away, then return to
    // the same step: `StepPane` must re-query and show `south` rather than
    // keeping `north`'s stale rows.
    win.chord(egui::Modifiers::COMMAND, egui::Key::W);
    assert!(
        !matches!(win.app.canvas_holds(), CanvasHolds::Step { .. }),
        "expected Cmd+W to leave StepPane: {:?}",
        win.app.canvas_holds()
    );
    win.open_inspector_rail();
    win.type_into(run_params::field_id("region"), "south");
    win.click_step_row("picked");
    let refreshed_after_return = win.wait_until(Duration::from_secs(60), |w| {
        let s = w.app.step_pane_snapshot();
        matches!(s.status, StepPreviewStatus::Ready) && s.preview_cell_sample == south_rows
    });
    assert!(
        refreshed_after_return,
        "returning to StepPane after editing Run parameters off-pane did not refresh preview: {:?}",
        win.app.step_pane_snapshot()
    );

    // Clean process-wide param store for this temp directory.
    run_params::give(&dir, "region", "");
}

#[test]
fn external_db_and_local_csv_updates_invalidate_warm_preview() {
    let (_g, dir) = isolate("external_invalidation");
    write_file(
        &dir,
        "arcform.yaml",
        "name: ext_inval_proto\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         steps:\n  \
         - name: seed\n    \
           sql: models/seed.sql\n    \
           produces:\n      \
           - seed_tbl\n  \
         - name: read_both\n    \
           sql: models/read_both.sql\n    \
           depends_on:\n      \
           - seed\n    \
           produces:\n      \
           - combined\n",
    );
    write_file(&dir, "items.csv", "label\nalpha\n");
    write_file(
        &dir,
        "models/seed.sql",
        "CREATE OR REPLACE TABLE seed_tbl AS SELECT 1 AS id;\n",
    );
    write_file(
        &dir,
        "models/read_both.sql",
        "CREATE OR REPLACE TABLE combined AS \
         SELECT s.id, c.label FROM seed_tbl s, read_csv('./items.csv') c;\n",
    );
    let db_path = dir.join("local.duckdb");
    seed_duckdb(&db_path, "CREATE TABLE seed_tbl AS SELECT 10 AS id;");

    let mut win = TestWin::new();
    win.open_trusted(&dir);
    win.click_step_row("read_both");
    let first_ready = win.wait_until(PREVIEW_WAIT, |w| {
        let s = w.app.step_pane_snapshot();
        matches!(s.status, StepPreviewStatus::Ready)
            && s.preview_cell_sample == vec![vec!["10".to_owned(), "alpha".to_owned()]]
    });
    assert!(
        first_ready,
        "initial preview did not match seeded DB + CSV: {:?}",
        win.app.step_pane_snapshot()
    );

    // Update the referenced local CSV on disk and re-ask without reopening the Protocol.
    std::thread::sleep(Duration::from_millis(20));
    write_file(&dir, "items.csv", "label\nbeta-updated\n");
    win.app.step_pane_trigger_preview_now(&win.ctx, "read_both");
    let csv_updated = win.wait_until(PREVIEW_WAIT, |w| {
        let s = w.app.step_pane_snapshot();
        matches!(s.status, StepPreviewStatus::Ready)
            && s.preview_cell_sample == vec![vec!["10".to_owned(), "beta-updated".to_owned()]]
    });
    assert!(
        csv_updated,
        "local CSV update did not invalidate WarmPreview: {:?}",
        win.app.step_pane_snapshot()
    );

    // Update local.duckdb externally and re-ask without bumping snap_revision.
    std::thread::sleep(Duration::from_millis(20));
    {
        let conn = duckdb::Connection::open(&db_path).expect("open external duckdb");
        conn.execute_batch("CREATE OR REPLACE TABLE seed_tbl AS SELECT 2025 AS id; CHECKPOINT;")
            .expect("external update");
    }
    win.app.step_pane_trigger_preview_now(&win.ctx, "read_both");
    let db_updated = win.wait_until(PREVIEW_WAIT, |w| {
        let s = w.app.step_pane_snapshot();
        matches!(s.status, StepPreviewStatus::Ready)
            && s.preview_cell_sample == vec![vec!["2025".to_owned(), "beta-updated".to_owned()]]
    });
    assert!(
        db_updated,
        "external DB update did not invalidate WarmPreview: {:?}",
        win.app.step_pane_snapshot()
    );
}

/// Saving a step's SQL keeps the reader's choice while the Protocol still has
/// it, and drops it with the source the edit stopped reading.
#[test]
fn a_step_edit_that_drops_the_chosen_source_leaves_nothing_chosen() {
    let (_g, dir) = isolate("edit_drops_chosen_source");
    write_file(
        &dir,
        "arcform.yaml",
        "name: chosen_source\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         steps:\n  \
         - name: load\n    \
           sql: models/load.sql\n    \
           produces:\n      \
           - items\n",
    );
    write_file(&dir, "items.csv", "val\n10\n");
    write_file(&dir, "others.csv", "val\n20\n");
    let reading = |rows: &str, file: &str| {
        format!("CREATE OR REPLACE TABLE items AS SELECT {rows} FROM read_csv('./{file}');\n")
    };
    write_file(&dir, "models/load.sql", &reading("val", "items.csv"));

    let mut win = TestWin::new();
    win.open_trusted(&dir);
    win.click_step_row("load");
    win.settle();
    let source = |win: &TestWin, file: &str| {
        let graph = win.app.protocol_model().displayed_graph();
        let mut nodes = graph.nodes.values();
        nodes.find(|n| n.label.contains(file)).map(|n| n.id.clone())
    };
    for (sql, kept) in [
        (reading("val + 1 AS val", "items.csv"), true),
        (reading("val", "others.csv"), false),
    ] {
        let chosen = source(&win, "items.csv").expect("the source is drawn");
        win.app.protocol_model_mut().select_id(chosen);
        win.app.set_step_sql_text(&win.ctx, "load", &sql);
        win.chord(egui::Modifiers::COMMAND, egui::Key::S);
        assert!(!win.app.has_dirty_step_sql(), "the edit did not save");
        assert_eq!(source(&win, "items.csv").is_some(), kept);
        assert_eq!(win.app.protocol_model().has_choice(), kept, "{sql}");
    }
}

#[test]
fn run_in_progress_transitions_to_ready_automatically_when_run_lands() {
    let (_g, dir) = isolate("run_auto_reask");
    write_file(
        &dir,
        "arcform.yaml",
        "name: auto_reask_proto\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         steps:\n  \
         - name: load\n    \
           sql: models/load.sql\n    \
           produces:\n      \
           - items\n  \
         - name: doubled\n    \
           sql: models/doubled.sql\n    \
           depends_on:\n      \
           - load\n    \
           produces:\n      \
           - items_doubled\n",
    );
    write_file(&dir, "items.csv", "val\n10\n");
    write_file(
        &dir,
        "models/load.sql",
        "CREATE OR REPLACE TABLE items AS SELECT val FROM read_csv('./items.csv');\n",
    );
    write_file(
        &dir,
        "models/doubled.sql",
        "CREATE OR REPLACE TABLE items_doubled AS SELECT val * 2 AS out_val FROM items;\n",
    );
    let db_path = dir.join("local.duckdb");
    seed_duckdb(&db_path, "CREATE TABLE items AS SELECT 10 AS val;");

    let mut win = TestWin::new();
    win.open_trusted(&dir);
    win.click_step_row("doubled");
    let first_ready = win.wait_until(PREVIEW_WAIT, |w| {
        let s = w.app.step_pane_snapshot();
        matches!(s.status, StepPreviewStatus::Ready)
            && s.preview_cell_sample == vec![vec!["20".to_owned()]]
    });
    assert!(
        first_ready,
        "initial preview did not show 20: {:?}",
        win.app.step_pane_snapshot()
    );

    // Update source CSV, start a run, trigger an immediate preview while the run
    // holds the DB gate so StepPane enters RunInProgress, then pump frames with
    // no further user input until the landing run re-asks automatically.
    write_file(&dir, "items.csv", "val\n50\n");
    assert!(win.app.run_protocol(&win.ctx));
    win.app.step_pane_trigger_preview_now(&win.ctx, "doubled");
    let saw_busy = win.wait_until(Duration::from_secs(5), |w| {
        matches!(
            w.app.step_pane_snapshot().status,
            StepPreviewStatus::RunInProgress
        )
    });
    assert!(
        saw_busy
            || matches!(
                win.app.step_pane_snapshot().status,
                // The run may not have taken the database when the preview asked, or may have
                // landed just now, with the ask that follows it still out.
                StepPreviewStatus::Ready | StepPreviewStatus::Pending
            ),
        "unexpected status during run: {:?}",
        win.app.step_pane_snapshot()
    );

    let auto_ready = win.wait_until(Duration::from_secs(20), |w| {
        let s = w.app.step_pane_snapshot();
        matches!(s.status, StepPreviewStatus::Ready)
            && s.preview_cell_sample == vec![vec!["100".to_owned()]]
    });
    assert!(
        auto_ready,
        "StepPane did not automatically transition to Ready with new rows after run landed: {:?}",
        win.app.step_pane_snapshot()
    );
    // The landing put the step on the canvas back, which the reader did not
    // choose again, so the graph is in full ink when they go back to it.
    let model = win.app.protocol_model();
    assert_eq!(model.pick(), Some(&Pick::Step("doubled".to_owned())));
    assert!(!model.has_choice(), "a run landing chose a step");
}

/// A step's rows are read again after a run that landed behind another view.
#[test]
fn a_run_that_lands_behind_the_graph_refreshes_the_step_on_return() {
    let (_g, dir) = isolate("run_behind_graph");
    write_file(
        &dir,
        "arcform.yaml",
        "name: behind_graph\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         steps:\n  \
         - name: load\n    \
           sql: models/load.sql\n  \
         - name: doubled\n    \
           sql: models/doubled.sql\n",
    );
    write_file(&dir, "items.csv", "val\n10\n");
    write_file(
        &dir,
        "models/load.sql",
        "CREATE OR REPLACE TABLE items AS SELECT val FROM read_csv('./items.csv');\n",
    );
    write_file(
        &dir,
        "models/doubled.sql",
        "CREATE OR REPLACE TABLE items_doubled AS SELECT val * 2 AS out_val FROM items;\n",
    );
    run_arc_now(&dir);

    let shows = |w: &TestWin, value: &str| {
        let s = w.app.step_pane_snapshot();
        matches!(s.status, StepPreviewStatus::Ready)
            && s.preview_cell_sample == vec![vec![value.to_owned()]]
    };
    let mut win = TestWin::new();
    win.open_trusted(&dir);
    win.click_step_row("doubled");
    assert!(
        win.wait_until(PREVIEW_WAIT, |w| shows(w, "20")),
        "the first preview: {:?}",
        win.app.step_pane_snapshot()
    );

    write_file(&dir, "items.csv", "val\n50\n");
    assert!(win.app.run_protocol(&win.ctx));
    let graph = win.app.spine_rows()[0].chip.expect("the graph's control");
    win.click(graph.rect.center());
    assert!(win.app.graph_on_canvas());
    let db = dir.join("local.duckdb");
    let landed = win.wait_until(Duration::from_secs(30), |w| {
        !w.app.run_in_progress() && !ProtocolDbGate::for_db(&db).is_run_active()
    });
    assert!(landed, "the run did not land");

    win.click_step_row("doubled");
    assert!(
        win.wait_until(PREVIEW_WAIT, |w| shows(w, "100")),
        "the step kept its rows from before the run: {:?}",
        win.app.step_pane_snapshot()
    );
}

/// Only a check's own query says it passes: a CTE inside it with no rows does not.
#[test]
fn an_empty_cte_inside_a_check_does_not_read_as_the_check_passing() {
    let (_g, dir) = isolate("check_empty_cte");
    write_file(
        &dir,
        "arcform.yaml",
        "name: check_cte\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         steps:\n  \
         - name: load\n    \
           sql: models/load.sql\n  \
         - name: chk\n    \
           check: checks/chk.sql\n    \
           risk: there must be a candidate\n    \
           depends_on:\n      \
           - load\n",
    );
    write_file(
        &dir,
        "models/load.sql",
        "CREATE OR REPLACE TABLE items AS SELECT 1 AS id;\n",
    );
    write_file(
        &dir,
        "checks/chk.sql",
        "WITH candidates AS (SELECT id FROM items WHERE id > 5)\n\
         SELECT 1 AS missing WHERE NOT EXISTS (SELECT * FROM candidates);\n",
    );
    seed_duckdb(
        &dir.join("local.duckdb"),
        "CREATE TABLE items AS SELECT 1 AS id;",
    );

    let mut win = TestWin::new();
    win.open_trusted(&dir);
    win.click_step_row("chk");
    assert!(
        win.wait_until(PREVIEW_WAIT, |w| {
            let s = w.app.step_pane_snapshot();
            matches!(s.status, StepPreviewStatus::Ready) && s.preview_rows == 1
        }),
        "the check's failing row: {:?}",
        win.app.step_pane_snapshot()
    );
    let chip = win
        .app
        .step_pane_snapshot()
        .cte_chips
        .iter()
        .find(|(name, _)| name == "candidates")
        .map(|(_, rect)| *rect)
        .expect("the CTE's chip");
    win.click(chip.center());
    assert!(
        win.wait_until(PREVIEW_WAIT, |w| {
            let s = w.app.step_pane_snapshot();
            s.active_cte.as_deref() == Some("candidates")
                && matches!(s.status, StepPreviewStatus::Ready)
                && s.preview_rows == 0
        }),
        "the CTE's rows: {:?}",
        win.app.step_pane_snapshot()
    );
    win.settle();
    let snap = win.app.step_pane_snapshot();
    assert_eq!(snap.check_pass_line, None);
    assert!(!snap.status_lead.contains("passes"), "{}", snap.status_lead);

    // Typing over the SQL leaves the CTE's rows up until the next preview.
    let sql = snap.buffer.expect("the check's SQL").current;
    win.app
        .set_step_sql_text(&win.ctx, "chk", &format!("{sql}-- typed\n"));
    let typed = win.app.step_pane_snapshot();
    assert_eq!(typed.check_pass_line, None);
    assert!(
        !typed.status_lead.contains("passes"),
        "{}",
        typed.status_lead
    );
    win.frame(Vec::new());
    assert!(
        win.has_drawn_containing("What candidates makes"),
        "{}",
        win.said()
    );
    assert!(!win.has_drawn_containing("check passes"), "{}", win.said());
}

#[test]
fn upstream_create_view_step_previews_ready_without_missing_upstream() {
    let (_g, dir) = isolate("upstream_view_ready");
    write_file(
        &dir,
        "arcform.yaml",
        "name: view_proto\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         steps:\n  \
         - name: load\n    \
           sql: models/load.sql\n    \
           produces:\n      \
           - base_items\n  \
         - name: make_view\n    \
           sql: models/make_view.sql\n    \
           depends_on:\n      \
           - load\n    \
           produces:\n      \
           - big_items\n  \
         - name: summarise\n    \
           sql: models/summarise.sql\n    \
           depends_on:\n      \
           - make_view\n    \
           produces:\n      \
           - summary\n",
    );
    write_file(
        &dir,
        "models/load.sql",
        "CREATE OR REPLACE TABLE base_items AS SELECT 1 AS id, 30 AS amount;\n",
    );
    write_file(
        &dir,
        "models/make_view.sql",
        "CREATE OR REPLACE VIEW big_items AS SELECT id, amount FROM base_items WHERE amount >= 10;\n",
    );
    write_file(
        &dir,
        "models/summarise.sql",
        "CREATE OR REPLACE TABLE summary AS SELECT amount * 3 AS tripled FROM big_items;\n",
    );

    let mut win = TestWin::new();
    win.open_trusted(&dir);
    assert!(win.app.run_protocol(&win.ctx));
    let ran = win.wait_until(Duration::from_secs(60), |w| !w.app.run_outstanding());
    assert!(ran, "view_proto run did not finish");

    win.click_step_row("summarise");
    let ready = win.wait_until(PREVIEW_WAIT, |w| {
        let s = w.app.step_pane_snapshot();
        matches!(s.status, StepPreviewStatus::Ready)
            && s.preview_cell_sample == vec![vec!["90".to_owned()]]
    });
    assert!(
        ready,
        "downstream step reading upstream CREATE VIEW did not preview Ready: {:?}",
        win.app.step_pane_snapshot()
    );
}

#[test]
fn vanished_manifest_and_dropped_typed_step_buffers_are_pruned() {
    let (_g, dir) = isolate("vanished_step_buffers");
    write_file(&dir, "prices.csv", "price\n10\n20\n");
    write_file(
        &dir,
        "arcform.yaml",
        "name: vanish_proto\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         steps:\n  \
         - name: load\n    \
           sql: models/load.sql\n    \
           produces:\n      \
           - prices\n  \
         - name: extra\n    \
           sql: models/extra.sql\n    \
           depends_on:\n      \
           - load\n    \
           produces:\n      \
           - extra_tbl\n",
    );
    write_file(
        &dir,
        "models/load.sql",
        "CREATE OR REPLACE TABLE prices AS SELECT * FROM read_csv('./prices.csv');\n",
    );
    write_file(
        &dir,
        "models/extra.sql",
        "CREATE OR REPLACE TABLE extra_tbl AS SELECT price * 2 AS p FROM prices;\n",
    );
    run_arc_now(&dir);

    let mut win = TestWin::new();
    win.open_trusted(&dir);

    // Dirty a manifest step, remove it from arcform.yaml on disk, and reload.
    win.click_step_row("extra");
    win.app.set_step_sql_text(
        &win.ctx,
        "extra",
        "CREATE OR REPLACE TABLE extra_tbl AS SELECT price * 9 AS p FROM prices;\n",
    );
    assert!(win.app.has_dirty_step_sql());
    write_file(
        &dir,
        "arcform.yaml",
        "name: vanish_proto\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         steps:\n  \
         - name: load\n    \
           sql: models/load.sql\n    \
           produces:\n      \
           - prices\n",
    );
    win.app.open_protocol_path(&win.ctx, &dir.to_string_lossy());
    win.settle();
    assert!(
        win.app.step_sql_buffer("extra").is_none(),
        "removed manifest step buffer must be pruned on reload"
    );
    assert!(
        !win.app.has_dirty_step_sql(),
        "dirty flag must clear once removed step is pruned"
    );

    // Cmd+S and Run must proceed cleanly with no error for the removed step.
    win.chord(egui::Modifiers::COMMAND, egui::Key::S);
    assert!(
        !win.said().contains("extra"),
        "Cmd+S must not try to rewrite removed step: {}",
        win.said()
    );
    assert!(
        win.app.run_protocol(&win.ctx),
        "Run must not abort because of a vanished dirty step"
    );
    let ran = win.wait_until(Duration::from_secs(60), |w| !w.app.run_outstanding());
    assert!(ran, "vanish_proto run did not finish");

    // Dirty a pending TypedStep, peel it off via Step back, and assert Cmd+S
    // does not resurrect it into arcform.yaml.
    let typed = brightfield_shell::typed_sql::TypedStep {
        name: "discarded_step".to_owned(),
        statement: "SELECT price FROM prices WHERE price > 10".to_owned(),
        reads: vec!["prices".to_owned()],
        rows: None,
        operation: None,
        check: None,
        patch: None,
        operator: None,
        join_config: None,
        command: None,
        destination: None,
        extensions: Vec::new(),
    };
    win.app.keep_typed_step_for_test(typed);
    win.click_step_row("discarded_step");
    win.app.set_step_sql_text(
        &win.ctx,
        "discarded_step",
        "SELECT price FROM prices WHERE price > 15",
    );
    assert!(win.app.has_dirty_step_sql());
    assert!(win.app.step_back(&win.ctx));
    win.settle();
    assert!(
        win.app.step_sql_buffer("discarded_step").is_none(),
        "dropped pending TypedStep buffer must be pruned"
    );
    assert!(!win.app.has_dirty_step_sql());
    win.chord(egui::Modifiers::COMMAND, egui::Key::S);
    let manifest = std::fs::read_to_string(dir.join("arcform.yaml")).expect("read manifest");
    assert!(
        !manifest.contains("discarded_step"),
        "Cmd+S must not resurrect dropped pending TypedStep:\n{manifest}"
    );
}

fn step_sql_path_in_manifest(manifest: &str, step_name: &str) -> Option<String> {
    let mut in_step = false;
    for line in manifest.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("- name:") {
            in_step = rest.trim().trim_matches('"').trim_matches('\'') == step_name;
            continue;
        }
        if in_step {
            if let Some(rest) = trimmed.strip_prefix("sql:") {
                return Some(rest.trim().trim_matches('"').trim_matches('\'').to_owned());
            }
        }
    }
    None
}

fn list_files_recursive(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(list_files_recursive(&path));
        } else {
            out.push(path);
        }
    }
    out.sort();
    out
}
