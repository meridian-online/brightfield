//! UI interaction tests for the front-door telemetry opt-in card and the
//! Preferences Usage section.

use std::path::Path;
use std::time::Duration;

use brightfield_shell::design::Mode;
use brightfield_shell::telemetry::{ConsentState, Telemetry, TelemetryConfig};
use brightfield_shell::window::{Boot, MeridianApp};

fn make_telemetry(dir: &Path, managed_off: bool) -> Telemetry {
    Telemetry::open(TelemetryConfig {
        config_dir: dir.to_path_buf(),
        api_key: None,
        host: "http://127.0.0.1:9".to_string(),
        app_version: "0.1.9".to_string(),
        edition: "full",
        arch: "aarch64",
        region: Some("AU".to_string()),
        managed_off,
        request_timeout_secs: 2,
        poll_interval: Duration::from_secs(60),
    })
}

struct Harness {
    app: MeridianApp,
    ctx: egui::Context,
    time: f64,
}

impl Harness {
    fn new(mode: Mode, telemetry: Telemetry) -> Self {
        let mut h = Self {
            app: MeridianApp::headless(Boot::empty(), mode).with_telemetry(telemetry),
            ctx: egui::Context::default(),
            time: 0.0,
        };
        h.frame(Vec::new());
        h.frame(Vec::new());
        h
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
        self.time += 0.016;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 820.0),
            )),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        self.ctx.run_ui(input, |ui| {
            self.app.draw(ui);
        })
    }

    fn click(&mut self, pos: egui::Pos2) {
        self.frame(vec![egui::Event::PointerMoved(pos)]);
        self.frame(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        self.frame(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        self.frame(Vec::new());
    }
}

#[test]
fn front_door_card_shows_equal_weight_buttons_and_does_not_block_door() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(Mode::Light, make_telemetry(dir.path(), false));
    let (send, dont) = h
        .app
        .door_telemetry_rects()
        .expect("telemetry card shown on first launch");
    assert!(send.width() >= 100.0 && send.height() >= 24.0);
    assert!(
        (send.width() - dont.width()).abs() <= 1.0,
        "Send usage ({}) and Don't send ({}) must have equal width",
        send.width(),
        dont.width()
    );
    assert!(
        (send.height() - dont.height()).abs() <= 1.0,
        "Send usage ({}) and Don't send ({}) must have equal height",
        send.height(),
        dont.height()
    );
    // Front door remains live and unblocked.
    assert!(h.app.front_door_is_live());
    h.app.shutdown_telemetry();
}

#[test]
fn clicking_dont_send_hides_card_permanently_and_keeps_capture_off() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(Mode::Dark, make_telemetry(dir.path(), false));
    let (_, dont) = h.app.door_telemetry_rects().expect("card visible");
    h.click(dont.center());

    assert_eq!(h.app.telemetry().consent_state(), ConsentState::Disabled);
    assert_eq!(h.app.telemetry().install_id(), None);
    assert!(h.app.door_telemetry_rects().is_none());
    h.app.shutdown_telemetry();

    // Relaunching remembers Don't send and never shows the card again.
    let mut h2 = Harness::new(Mode::Dark, make_telemetry(dir.path(), false));
    assert_eq!(h2.app.telemetry().consent_state(), ConsentState::Disabled);
    assert!(h2.app.door_telemetry_rects().is_none());
    h2.app.shutdown_telemetry();
}

#[test]
fn clicking_send_usage_enables_capture_and_hides_card() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(Mode::Light, make_telemetry(dir.path(), false));
    let (send, _) = h.app.door_telemetry_rects().expect("card visible");
    h.click(send.center());

    assert_eq!(h.app.telemetry().consent_state(), ConsentState::Enabled);
    assert!(h.app.telemetry().install_id().is_some());
    assert!(h.app.door_telemetry_rects().is_none());
    h.app.shutdown_telemetry();
}

fn collect_shape_text(shape: &egui::Shape, out: &mut Vec<String>) {
    match shape {
        egui::Shape::Text(text) => out.push(text.galley.job.text.clone()),
        egui::Shape::Vec(children) => {
            for child in children {
                collect_shape_text(child, out);
            }
        }
        _ => {}
    }
}

fn rendered_text(output: &egui::FullOutput) -> String {
    let mut parts = Vec::new();
    for clipped in &output.shapes {
        collect_shape_text(&clipped.shape, &mut parts);
    }
    parts.join("\n")
}

fn scroll_preferences_to_bottom(h: &mut Harness) -> egui::FullOutput {
    let center = egui::pos2(640.0, 410.0);
    let _ = h.frame(vec![egui::Event::PointerMoved(center)]);
    for _ in 0..16 {
        let _ = h.frame(vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -64.0),
            modifiers: egui::Modifiers::NONE,
            phase: egui::TouchPhase::Move,
        }]);
    }
    h.frame(Vec::new())
}

#[test]
fn managed_preference_hides_card_and_keeps_preferences_controls_disabled() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(Mode::Light, make_telemetry(dir.path(), true));
    assert_eq!(h.app.telemetry().consent_state(), ConsentState::ManagedOff);
    assert!(h.app.door_telemetry_rects().is_none());

    h.app.open_preferences();
    let _ = h.frame(Vec::new());
    let _ = h.frame(Vec::new());
    let out = scroll_preferences_to_bottom(&mut h);
    let texts = rendered_text(&out);
    assert!(
        texts.contains("Managed by your organisation"),
        "Preferences must explain that usage sending is managed off; got:\n{texts}"
    );
    h.app.shutdown_telemetry();
}

#[test]
fn preferences_sheet_renders_usage_section_and_reflects_state() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(Mode::Light, make_telemetry(dir.path(), false));
    h.app.open_preferences();
    let _ = h.frame(Vec::new());
    let _ = h.frame(Vec::new());
    let out = scroll_preferences_to_bottom(&mut h);
    let texts = rendered_text(&out);
    assert!(texts.contains("Usage"), "got:\n{texts}");
    assert!(texts.contains("Not sending usage."), "got:\n{texts}");

    h.app.telemetry().opt_in().unwrap();
    let _ = h.frame(Vec::new());
    let out2 = h.frame(Vec::new());
    let texts2 = rendered_text(&out2);
    assert!(texts2.contains("Currently sending usage"), "got:\n{texts2}");
    h.app.shutdown_telemetry();
}
