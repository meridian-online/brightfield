//! End-to-end window tests for Protocol canvas idle flow dots, the optional
//! ambient background field preference, focus gating, and reduced-motion
//! stillness.

use std::path::PathBuf;

use brightfield_protocol::layout::Flow;
use brightfield_shell::design::Mode;
use brightfield_shell::preferences::{load_ambient_field_from, PreferencesAction};
use brightfield_shell::protocol::load_protocol_offline;
use brightfield_shell::window::{Boot, MeridianApp};

fn edgar_boot() -> Boot {
    let spec = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/protocol/edgar_gleif/arcform.yaml");
    let inputs = load_protocol_offline(spec.to_str().expect("utf-8 fixture path"))
        .unwrap_or_else(|e| panic!("load {}: {e}", spec.display()));
    Boot::protocol(inputs, Flow::Vertical, None)
}

fn run_frame(
    ctx: &egui::Context,
    app: &mut MeridianApp,
    focused: bool,
    time_secs: f64,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    let mut raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 860.0),
        )),
        focused,
        time: Some(time_secs),
        events,
        ..Default::default()
    };
    let id = raw.viewport_id;
    raw.viewports.entry(id).or_default().focused = Some(focused);
    ctx.run_ui(raw, |ui| app.draw(ui))
}

fn settle_frame(
    ctx: &egui::Context,
    app: &mut MeridianApp,
    focused: bool,
    start_time_secs: f64,
) -> egui::FullOutput {
    let mut out = run_frame(ctx, app, focused, start_time_secs, Vec::new());
    for step in 1..=10 {
        if !repaint_delay(&out).is_zero() {
            return out;
        }
        out = run_frame(
            ctx,
            app,
            focused,
            start_time_secs + step as f64 * 0.05,
            Vec::new(),
        );
    }
    out
}

fn repaint_delay(out: &egui::FullOutput) -> std::time::Duration {
    out.viewport_output
        .values()
        .map(|v| v.repaint_delay)
        .min()
        .unwrap_or(std::time::Duration::MAX)
}

/// On an idle focused Protocol canvas with reduced motion off, moving dots draw
/// on the visible edges, the ambient field stays off by default, and a delayed
/// repaint (not an immediate 0ms repaint) is scheduled.
#[test]
fn idle_protocol_canvas_draws_flow_dots_and_defaults_ambient_field_off() {
    let mut app = MeridianApp::headless(edgar_boot(), Mode::Light);
    app.set_reduce_motion_override(Some(false));
    let ctx = egui::Context::default();

    assert!(!app.ambient_field(), "ambient field must default off");

    let out = settle_frame(&ctx, &mut app, true, 0.0);

    assert!(
        app.canvas_flow_dots_drawn() > 0,
        "focused idle Protocol canvas must paint flow dots along visible edges"
    );
    assert_eq!(
        app.canvas_ambient_segments_drawn(),
        0,
        "ambient field must draw nothing while its preference is off"
    );
    assert!(app.canvas_motion_requested_repaint());
    let delay = repaint_delay(&out);
    assert!(
        !delay.is_zero() && delay < std::time::Duration::from_millis(100),
        "idle canvas motion must schedule a delayed repaint (got {delay:?})"
    );
}

/// Losing window focus stops both dot drawing and the animation repaint loop so
/// an unfocused window idles at zero frames per second.
#[test]
fn unfocused_window_stops_protocol_canvas_motion_and_repaints() {
    let mut app = MeridianApp::headless(edgar_boot(), Mode::Light);
    app.set_reduce_motion_override(Some(false));
    app.set_ambient_field(true);
    let ctx = egui::Context::default();

    let _ = run_frame(&ctx, &mut app, true, 0.0, Vec::new());
    let focused_out = run_frame(&ctx, &mut app, true, 0.5, Vec::new());
    assert!(app.canvas_flow_dots_drawn() > 0);
    assert!(app.canvas_ambient_segments_drawn() > 0);
    assert!(app.canvas_motion_requested_repaint());
    assert!(repaint_delay(&focused_out) < std::time::Duration::from_millis(100));

    // A worker that reads the steps asks for one frame as it ends.
    let unfocused_out = settle_frame(&ctx, &mut app, false, 1.0);
    assert_eq!(
        app.canvas_flow_dots_drawn(),
        0,
        "unfocused window must not draw moving flow dots"
    );
    assert!(
        !app.canvas_motion_requested_repaint(),
        "unfocused window must not request animation repaints"
    );
    assert_eq!(
        repaint_delay(&unfocused_out),
        std::time::Duration::MAX,
        "unfocused window must return to idle with no pending repaint"
    );
}

/// Reduced motion stops both edge-dot motion and ambient-field animation,
/// leaving static arrowheads and zero scheduled repaints.
#[test]
fn reduced_motion_stops_dots_and_ambient_animation() {
    let mut app = MeridianApp::headless(edgar_boot(), Mode::Dark);
    app.set_ambient_field(true);
    app.set_reduce_motion_override(Some(true));
    let ctx = egui::Context::default();

    let out = settle_frame(&ctx, &mut app, true, 0.0);

    assert_eq!(
        app.canvas_flow_dots_drawn(),
        0,
        "reduced motion must omit moving edge dots, leaving static arrowheads"
    );
    assert!(
        !app.canvas_motion_requested_repaint(),
        "reduced motion must not schedule animation repaints"
    );
    assert_eq!(
        repaint_delay(&out),
        std::time::Duration::MAX,
        "reduced motion must stay completely idle"
    );
}

/// Toggling the ambient-field preference in Preferences enables and disables
/// the background layer and persists cleanly to `preferences.json`.
#[test]
fn preferences_action_toggles_and_persists_ambient_field() {
    let tmp = std::env::temp_dir().join(format!("bf-ambient-pref-window-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).expect("config dir");
    std::env::set_var(brightfield_shell::startup::CONFIG_DIR_VAR, &tmp);

    let mut app = MeridianApp::headless(edgar_boot(), Mode::Light).persisting_appearance();
    app.set_reduce_motion_override(Some(false));
    let ctx = egui::Context::default();

    let _ = run_frame(&ctx, &mut app, true, 0.0, Vec::new());
    assert!(!app.ambient_field());
    assert_eq!(app.canvas_ambient_segments_drawn(), 0);

    app.perform_preferences_action(&ctx, PreferencesAction::SetAmbientField(true));
    let _ = run_frame(&ctx, &mut app, true, 0.5, Vec::new());
    assert!(app.ambient_field());
    assert!(
        app.canvas_ambient_segments_drawn() > 0,
        "enabling ambient field must draw background segments behind the graph"
    );

    let prefs_file = tmp.join(brightfield_shell::protocols_dir::PREFERENCES_FILE);
    assert!(
        load_ambient_field_from(&prefs_file),
        "turning ambient field on must persist true to preferences.json"
    );

    app.perform_preferences_action(&ctx, PreferencesAction::SetAmbientField(false));
    let _ = run_frame(&ctx, &mut app, true, 1.0, Vec::new());
    assert!(!app.ambient_field());
    assert_eq!(app.canvas_ambient_segments_drawn(), 0);
    assert!(!load_ambient_field_from(&prefs_file));

    let _ = std::fs::remove_dir_all(&tmp);
}

/// Leaving the graph canvas for the Steps sheet clears per-frame motion
/// counters and stops requesting canvas animation repaints.
#[test]
fn steps_sheet_clears_canvas_motion_and_stops_repaints() {
    let mut app = MeridianApp::headless(edgar_boot(), Mode::Light);
    app.set_reduce_motion_override(Some(false));
    let ctx = egui::Context::default();

    let _ = run_frame(&ctx, &mut app, true, 0.0, Vec::new());
    let _ = run_frame(&ctx, &mut app, true, 0.25, Vec::new());
    assert!(app.canvas_flow_dots_drawn() > 0);
    assert!(app.canvas_motion_requested_repaint());

    let shift_s = vec![
        egui::Event::Key {
            key: egui::Key::S,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers {
                shift: true,
                ..Default::default()
            },
        },
        egui::Event::Key {
            key: egui::Key::S,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: egui::Modifiers {
                shift: true,
                ..Default::default()
            },
        },
    ];
    let _ = run_frame(&ctx, &mut app, true, 0.5, shift_s);
    let settled = settle_frame(&ctx, &mut app, true, 0.75);

    assert_eq!(app.canvas_flow_dots_drawn(), 0);
    assert!(!app.canvas_motion_requested_repaint());
    assert_eq!(repaint_delay(&settled), std::time::Duration::MAX);
}

/// On a single-edge Protocol graph, the animation repaint loop stays alive even
/// on a frame where that sole edge's dot passes through its `alpha <= 0.01`
/// wrap-around fade-out zone and paints zero circles.
#[test]
fn single_edge_protocol_keeps_repainting_across_dot_fade_dead_zone() {
    use brightfield_render::asset_scene::motion::{
        edge_period_secs, edge_phase_offset, orthogonal_polyline, polyline_length,
    };

    let dir = std::env::temp_dir().join(format!("bf-one-edge-motion-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).expect("models dir");
    std::fs::write(
        dir.join("arcform.yaml"),
        "\
name: one_edge
steps:
  - name: build
    sql: models/out.sql
",
    )
    .expect("write manifest");
    std::fs::write(
        dir.join("models/out.sql"),
        "CREATE OR REPLACE TABLE out_tbl AS SELECT * FROM read_csv('in.csv');\n",
    )
    .expect("write sql");
    let manifest_path = dir.join("arcform.yaml");
    let inputs = load_protocol_offline(manifest_path.to_str().expect("utf-8 path"))
        .expect("load one-edge protocol");
    let mut app = MeridianApp::headless(Boot::protocol(inputs, Flow::Vertical, None), Mode::Light);
    app.set_reduce_motion_override(Some(false));
    let ctx = egui::Context::default();

    let _ = settle_frame(&ctx, &mut app, true, 0.0);
    let layout = app.protocol_model().layout().clone();
    assert_eq!(
        layout.lanes.len(),
        1,
        "fixture should have exactly one edge"
    );
    let route = &layout.lanes[0];
    let length = polyline_length(&orthogonal_polyline(&route.points, layout.flow));
    let period = edge_period_secs(length);
    let phase = edge_phase_offset(&route.from, &route.to);
    // Choose the exact wrap-around timestamp where `u = 0.0`, so `alpha = 0.0`
    // and zero dots are painted on this frame.
    let dead_zone_t = (1.0 - phase) * period;

    app.set_canvas_motion_time(Some(dead_zone_t));
    let out = run_frame(&ctx, &mut app, true, dead_zone_t, Vec::new());
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        app.canvas_flow_dots_drawn(),
        0,
        "at wrap-around u=0.0 the sole dot is faded out and paints zero circles"
    );
    assert!(
        app.canvas_motion_requested_repaint(),
        "animation repaint loop must stay armed across the fade-out dead zone"
    );
    assert!(
        repaint_delay(&out) < std::time::Duration::from_millis(100),
        "expected active delayed repaint across dead zone, got {:?}",
        repaint_delay(&out)
    );
}
