//! Committed light and dark GPU baselines for `StepPane` (SQL split editor,
//! CTE chips, active clause wash, and live output grid with
//! `PREVIEW_STATISTICS`) and the Protocol graph with a step picked via `s`
//! (`AssetInk` part-node and edge highlights).
//!
//! Each test asserts structural and state facts before taking its snapshot so
//! a red baseline separates a moved fact from moved pixels.
//!
//! Regenerate on the Apple M5 Max reference machine with:
//! `UPDATE_SNAPSHOTS=1 cargo +1.95.0 nextest run -p brightfield-shell --test gpu
//! --test-threads 1 -E 'test(/^step_pane_baseline::/)'`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use brightfield_protocol::layout::Flow;
use brightfield_render::asset_scene::{render_asset_graph_with_marks, AssetInk, GraphMarks};
use brightfield_shell::capture::{capture_png_awaiting, WindowCapture};
use brightfield_shell::data_grid::PREVIEW_STATISTICS;
use brightfield_shell::design::Mode;
use brightfield_shell::inspector::Section;
use brightfield_shell::protocol::load_protocol_through_arc;
use brightfield_shell::run::Runner;
use brightfield_shell::spine::SpineWidth;
use brightfield_shell::window::{Boot, CanvasHolds, MeridianApp, StepPreviewStatus};
use brightfield_shell::{startup, trust};
use brightfield_workbench::arrangement::INSPECTOR_RAIL;
use vello::Scene;

const SCALE: f32 = 1.0;
const WINDOW: (f32, f32) = (1440.0, 900.0);

fn runner() -> Runner {
    Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))
}

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("step_pane_baseline");
    std::fs::create_dir_all(&dir).ok();
    dir.join(format!("{name}.capture.png"))
}

fn write_file(dir: &Path, rel: &str, body: &str) {
    let path = dir.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent folder");
    }
    std::fs::write(path, body).expect("write fixture file");
}

fn seed_duckdb(db_path: &Path, sql: &str) {
    let conn = duckdb::Connection::open(db_path).expect("open DuckDB");
    conn.execute_batch(sql).expect("seed DuckDB tables");
}

fn isolate_config(root: &Path) {
    let cfg = root.join("config");
    std::fs::create_dir_all(&cfg).expect("create isolated config folder");
    std::env::set_var(startup::CONFIG_DIR_VAR, &cfg);
}

fn create_sql_split_fixture(name: &str) -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::Builder::new()
        .prefix(&format!("bf-spb-{name}-"))
        .tempdir()
        .expect("temp folder");
    isolate_config(temp.path());
    let dir = temp.path().join("proto");
    std::fs::create_dir_all(&dir).expect("create protocol folder");
    write_file(
        &dir,
        "arcform.yaml",
        "name: regional_sales\n\
         engine: duckdb\n\
         db: local.duckdb\n\
         steps:\n  \
         - name: load\n    \
           description: Load raw sales rows for regional aggregation\n    \
           sql: models/load.sql\n    \
           produces:\n      \
           - raw_items\n  \
         - name: rollup\n    \
           description: Summarise high-value orders by region\n    \
           sql: models/rollup.sql\n    \
           depends_on:\n      \
           - load\n    \
           produces:\n      \
           - summary\n  \
         - name: flagged\n    \
           description: Select top regions for reporting\n    \
           sql: models/flagged.sql\n    \
           depends_on:\n      \
           - rollup\n    \
           produces:\n      \
           - top_regions\n",
    );
    write_file(
        &dir,
        "models/load.sql",
        "CREATE OR REPLACE TABLE raw_items AS\n\
         SELECT id, region, amount\n\
         FROM (VALUES (1, 'north', 120), (2, 'north', 180), (3, 'south', 95), \
         (4, 'west', 240), (5, 'south', 155), (6, 'east', 310)) t(id, region, amount);\n",
    );
    write_file(
        &dir,
        "models/rollup.sql",
        "CREATE OR REPLACE TABLE summary AS\n\
         WITH regional AS (\n  \
           SELECT region, id, amount\n  \
           FROM raw_items\n  \
           WHERE amount >= 100\n\
         ),\n\
         totals AS (\n  \
           SELECT region, count(*) AS orders, sum(amount) AS total_amount\n  \
           FROM regional\n  \
           GROUP BY region\n\
         )\n\
         SELECT region, orders, total_amount\n\
         FROM totals\n\
         ORDER BY total_amount DESC;\n",
    );
    write_file(
        &dir,
        "models/flagged.sql",
        "CREATE OR REPLACE TABLE top_regions AS\n\
         SELECT region, total_amount\n\
         FROM summary\n\
         WHERE total_amount >= 200;\n",
    );
    seed_duckdb(
        &dir.join("local.duckdb"),
        "CREATE TABLE raw_items AS SELECT * FROM (VALUES \
         (1, 'north', 120), (2, 'north', 180), (3, 'south', 95), \
         (4, 'west', 240), (5, 'south', 155), (6, 'east', 310)) t(id, region, amount);\n\
         CREATE TABLE summary AS SELECT region, count(*) AS orders, sum(amount) AS total_amount \
         FROM raw_items WHERE amount >= 100 GROUP BY region ORDER BY total_amount DESC;\n\
         CREATE TABLE top_regions AS SELECT region, total_amount FROM summary WHERE total_amount >= 200;\n",
    );
    trust::Store::current().trust(&dir).expect("trust fixture");
    (temp, dir)
}

fn protocol_boot(dir: &Path) -> Boot {
    let inputs = load_protocol_through_arc(dir, None)
        .unwrap_or_else(|e| panic!("load protocol {}: {e}", dir.display()));
    Boot::protocol(inputs, Flow::Vertical, None)
}

fn click_event(at: egui::Pos2) -> Vec<egui::Event> {
    let btn = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    vec![egui::Event::PointerMoved(at), btn(true), btn(false)]
}

fn key_event(modifiers: egui::Modifiers, key: egui::Key) -> Vec<egui::Event> {
    vec![egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }]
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

struct Probe {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
    drawn: Vec<(egui::Rect, String)>,
    time: f64,
}

impl Probe {
    fn open(dir: &Path, mode: Mode) -> Self {
        let mut p = Self {
            app: MeridianApp::headless(protocol_boot(dir), mode).running_with(Some(runner())),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(WINDOW.0, WINDOW.1)),
            drawn: Vec::new(),
            time: 0.0,
        };
        p.settle();
        p
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.time += 1.0 / 60.0;
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            time: Some(self.time),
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
        self.frame(Vec::new());
    }

    fn expand_spine(&mut self) -> Vec<Vec<egui::Event>> {
        let mut script = Vec::new();
        if self.app.spine_width() == SpineWidth::Thin {
            let chord = key_event(
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                egui::Key::B,
            );
            self.frame(chord.clone());
            self.settle();
            script.push(chord);
            script.push(Vec::new());
            script.push(Vec::new());
        }
        script
    }

    fn wait_until(&mut self, timeout: Duration, mut pred: impl FnMut(&Self) -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < timeout {
            self.frame(Vec::new());
            if pred(self) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        false
    }
}

fn capture_step_pane_split(mode: Mode, name: &str) -> image::RgbaImage {
    let (_temp, dir) = create_sql_split_fixture(name);

    // Probe geometry and assert structural facts before taking the snapshot.
    let mut probe = Probe::open(&dir, mode);
    let mut script = probe.expand_spine();
    let rollup_row = probe
        .app
        .spine_rows()
        .iter()
        .find(|r| r.matches_step("rollup"))
        .cloned()
        .expect("rollup step row in List spine");
    let rollup_pos = rollup_row
        .step_rect
        .expect("rollup step open target in List spine")
        .center();

    probe.frame(click_event(rollup_pos));
    let opened = probe.wait_until(Duration::from_secs(20), |p| {
        let s = p.app.step_pane_snapshot();
        matches!(s.status, StepPreviewStatus::Ready) && s.ctes.len() == 2
    });
    assert!(
        opened,
        "{name}: StepPane did not reach Ready with 2 CTEs: {:?}",
        probe.app.step_pane_snapshot()
    );

    let regional_chip = probe
        .app
        .step_pane_snapshot()
        .cte_chips
        .iter()
        .find(|(cte, _)| cte == "regional")
        .map(|(_, rect)| *rect)
        .expect("regional CTE chip rect");
    let regional_pos = regional_chip.center();

    probe.frame(click_event(regional_pos));
    let cte_ready = probe.wait_until(Duration::from_secs(10), |p| {
        let s = p.app.step_pane_snapshot();
        s.active_cte.as_deref() == Some("regional")
            && matches!(s.status, StepPreviewStatus::Ready)
            && s.has_statistics_band
    });
    assert!(
        cte_ready,
        "{name}: regional CTE preview did not settle with statistics band: {:?}",
        probe.app.step_pane_snapshot()
    );
    let snap = probe.app.step_pane_snapshot();
    assert_eq!(
        probe.app.canvas_holds(),
        &CanvasHolds::Step {
            step: "rollup".to_owned()
        }
    );
    assert!(
        !snap.is_read_only,
        "{name}: fixture step should be writable"
    );
    assert_eq!(snap.ctes, vec!["regional".to_owned(), "totals".to_owned()]);
    assert_eq!(snap.active_cte.as_deref(), Some("regional"));
    assert_eq!(
        snap.preview_rows, 5,
        "{name}: regional filters out row 3 (95)"
    );
    assert!(snap.has_statistics_band, "{name}: expected statistics band");
    assert!(
        probe
            .drawn
            .iter()
            .any(|(_, t)| t.contains(PREVIEW_STATISTICS)),
        "{name}: expected {PREVIEW_STATISTICS:?} drawn in StepPane"
    );
    drop(probe);

    // Phase 0: wait for initial `rollup` preview with both CTE chips.
    // Phase 1: hover `regional` chip for one frame.
    // Phase 2: press primary button on `regional` chip.
    // Phase 3: release primary button and wait for `regional` preview.
    let regional_btn = |pressed| egui::Event::PointerButton {
        pos: regional_pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    script.push(Vec::new());
    script.push(click_event(rollup_pos));
    script.push(vec![egui::Event::PointerMoved(regional_pos)]);
    script.push(vec![regional_btn(true)]);
    script.push(vec![regional_btn(false)]);
    let phase = AtomicU8::new(0);
    let out = scratch(name);
    let (w, h) = capture_png_awaiting(
        WindowCapture {
            boot: protocol_boot(&dir),
            layout: startup::default_layout(),
            mode,
            scale: SCALE,
            size: WINDOW,
            out: &out,
            script,
        },
        |app| app.set_runner(Some(runner())),
        |app| {
            let p = phase.load(Ordering::Relaxed);
            let s = app.step_pane_snapshot();
            match p {
                0 => {
                    if !matches!(app.canvas_holds(), CanvasHolds::Step { .. }) {
                        return true;
                    }
                    if matches!(s.status, StepPreviewStatus::Ready) && s.ctes.len() == 2 {
                        phase.store(1, Ordering::Relaxed);
                        return true;
                    }
                    false
                }
                1 => {
                    phase.store(2, Ordering::Relaxed);
                    true
                }
                2 => {
                    phase.store(3, Ordering::Relaxed);
                    true
                }
                3 => {
                    if s.active_cte.as_deref() == Some("regional")
                        && matches!(s.status, StepPreviewStatus::Ready)
                        && s.has_statistics_band
                    {
                        phase.store(4, Ordering::Relaxed);
                        return true;
                    }
                    false
                }
                _ => true,
            }
        },
    )
    .unwrap_or_else(|e| panic!("capture {name}: {e}"));
    assert!(w > 0 && h > 0, "{name}: empty capture");
    assert_eq!(
        phase.load(Ordering::Relaxed),
        4,
        "{name}: capture finished before regional CTE preview settled"
    );
    image::open(&out)
        .unwrap_or_else(|e| panic!("read capture {}: {e}", out.display()))
        .to_rgba8()
}

fn count_packed(data: &[u32], pixel: u32) -> usize {
    data.iter().filter(|&&word| word == pixel).count()
}

fn pack_color(c: vello::peniko::Color) -> u32 {
    c.premultiply().to_rgba8().to_u32()
}

fn capture_graph_picked_step(mode: Mode, name: &str) -> image::RgbaImage {
    let (_temp, dir) = create_sql_split_fixture(name);

    let mut probe = Probe::open(&dir, mode);
    let mut script = probe.expand_spine();
    assert_eq!(
        probe.app.canvas_holds(),
        &CanvasHolds::Graph,
        "{name}: multi-step fixture opens on Graph"
    );

    // Move focus onto `summary` via `j` on the Graph canvas, then press `s`.
    let summary_id = probe
        .app
        .protocol_model()
        .displayed_graph()
        .nodes
        .iter()
        .find(|(_, node)| node.label == "summary")
        .map(|(id, _)| id.clone())
        .expect("summary node in displayed graph");
    let mut nav_keys = Vec::new();
    let j_key = key_event(egui::Modifiers::NONE, egui::Key::J);
    for _ in 0..8 {
        if probe.app.protocol_model().selected() == Some(&summary_id) {
            break;
        }
        probe.frame(j_key.clone());
        probe.settle();
        nav_keys.push(j_key.clone());
        nav_keys.push(Vec::new());
    }
    assert_eq!(
        probe.app.protocol_model().selected(),
        Some(&summary_id),
        "{name}: navigating with j should land on summary"
    );
    let pick_key = key_event(egui::Modifiers::NONE, egui::Key::S);
    probe.frame(pick_key.clone());
    probe.settle();

    assert_eq!(
        probe.app.canvas_holds(),
        &CanvasHolds::Graph,
        "{name}: pressing s keeps the Graph on canvas"
    );
    assert_eq!(
        probe.app.protocol_model().picked_step().map(String::as_str),
        Some("rollup"),
        "{name}: pressing s on summary picks its producing step rollup"
    );
    assert_eq!(
        probe
            .app
            .inspector_sections()
            .iter()
            .find(|(sec, _)| *sec == Section::Step),
        Some(&(Section::Step, true)),
        "{name}: picking a step unfolds Section::Step: {:?}",
        probe.app.inspector_sections()
    );
    let inspector_rect = probe
        .app
        .region_rect(INSPECTOR_RAIL)
        .expect("inspector rail rect");
    let inspector_texts: Vec<String> = probe
        .drawn
        .iter()
        .filter(|(rect, _)| inspector_rect.contains(rect.center()))
        .map(|(_, t)| t.clone())
        .collect();
    for want in ["rollup", "READS", "raw_items", "WRITES", "summary"] {
        assert!(
            inspector_texts.iter().any(|t| t == want),
            "{name}: missing {want:?} in Inspector Step facts: {inspector_texts:?}"
        );
    }

    // Confirm part nodes and edges resolve to AssetInk highlight colours.
    let model = probe.app.protocol_model();
    let graph = model.displayed_graph();
    let layout = model.layout();
    let picked = "rollup".to_owned();
    let empty_status = BTreeMap::new();
    let empty_marks = BTreeMap::new();
    let mut rest_scene = Scene::new();
    render_asset_graph_with_marks(
        &mut rest_scene,
        layout,
        graph,
        &GraphMarks {
            status: &empty_status,
            marks: &empty_marks,
            showing: None,
            picked_step: None,
            filter_matches: None,
            row_counts: None,
            cte_measurements: None,
            warning_badges: None,
            path: None,
        },
        mode.is_dark(),
    );
    let mut picked_scene = Scene::new();
    render_asset_graph_with_marks(
        &mut picked_scene,
        layout,
        graph,
        &GraphMarks {
            status: &empty_status,
            marks: &empty_marks,
            showing: None,
            picked_step: Some(&picked),
            filter_matches: None,
            row_counts: None,
            cte_measurements: None,
            warning_badges: None,
            path: None,
        },
        mode.is_dark(),
    );
    let palette = AssetInk::for_mode(mode.is_dark());
    let part_plane_px = pack_color(palette.part_plane(palette.node_fill));
    let part_border_px = pack_color(palette.part_border());
    let pick_edge_px = pack_color(palette.pick_edge());
    assert_eq!(
        count_packed(&rest_scene.encoding().draw_data, part_plane_px),
        0,
        "{name}: rest graph carries no part_plane fill"
    );
    assert!(
        count_packed(&picked_scene.encoding().draw_data, part_plane_px) >= 2,
        "{name}: raw_items and summary must carry part_plane fill"
    );
    assert!(
        count_packed(&picked_scene.encoding().draw_data, part_border_px) >= 2,
        "{name}: picked part nodes must carry part_border stroke"
    );
    assert!(
        count_packed(&picked_scene.encoding().draw_data, pick_edge_px)
            > count_packed(&rest_scene.encoding().draw_data, pick_edge_px),
        "{name}: picked step edge must carry pick_edge ink"
    );

    let unpicked_script = script.clone();
    script.extend(nav_keys);
    script.push(pick_key);
    script.push(Vec::new());

    let out = scratch(name);
    let (w, h) = capture_png_awaiting(
        WindowCapture {
            boot: protocol_boot(&dir),
            layout: startup::default_layout(),
            mode,
            scale: SCALE,
            size: WINDOW,
            out: &out,
            script,
        },
        |app| app.set_runner(Some(runner())),
        |_| true,
    )
    .unwrap_or_else(|e| panic!("capture {name}: {e}"));
    assert!(w > 0 && h > 0, "{name}: empty capture");
    let picked_img = image::open(&out)
        .unwrap_or_else(|e| panic!("read capture {}: {e}", out.display()))
        .to_rgba8();

    let ref_out = scratch(&format!("{name}_unpicked"));
    let _ = capture_png_awaiting(
        WindowCapture {
            boot: protocol_boot(&dir),
            layout: startup::default_layout(),
            mode,
            scale: SCALE,
            size: WINDOW,
            out: &ref_out,
            script: unpicked_script,
        },
        |app| app.set_runner(Some(runner())),
        |_| true,
    )
    .unwrap_or_else(|e| panic!("capture {name} unpicked reference: {e}"));
    let unpicked_img = image::open(&ref_out)
        .unwrap_or_else(|e| panic!("read reference {}: {e}", ref_out.display()))
        .to_rgba8();
    assert_ne!(
        picked_img.as_raw(),
        unpicked_img.as_raw(),
        "{name}: pressing s did not change the rendered graph pixels"
    );
    picked_img
}

#[test]
fn step_pane_sql_split_light_and_dark_baselines() {
    let light = capture_step_pane_split(Mode::Light, "step_pane_sql_split_light");
    crate::support::gpu_jitter::image_snapshot(&light, "step_pane_sql_split_light");

    let dark = capture_step_pane_split(Mode::Dark, "step_pane_sql_split_dark");
    crate::support::gpu_jitter::image_snapshot(&dark, "step_pane_sql_split_dark");
}

#[test]
fn graph_picked_step_light_and_dark_baselines() {
    let light = capture_graph_picked_step(Mode::Light, "graph_picked_step_light");
    crate::support::gpu_jitter::image_snapshot(&light, "graph_picked_step_light");

    let dark = capture_graph_picked_step(Mode::Dark, "graph_picked_step_dark");
    crate::support::gpu_jitter::image_snapshot(&dark, "graph_picked_step_dark");
}
