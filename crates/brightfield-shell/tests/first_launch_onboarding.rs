//! First-launch onboarding state-machine regression tests: in the managed edition, the initial
//! Protocols-folder grant sheet, the default-app modal, and the front-door usage-telemetry card
//! are sequenced so at most one onboarding prompt is presented at a time, and the default-app
//! modal never opens while the initial folder-grant sheet is active.
//!
//! Runs in both editions' builds:
//!
//! ```text
//! cargo nextest run -p brightfield-shell --features managed-edition --test managed first_launch_onboarding::
//! cargo nextest run -p brightfield-shell --test managed first_launch_onboarding::
//! ```

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use brightfield_shell::ask_grant::PanelAnswer;
use brightfield_shell::design::Mode;
use brightfield_shell::edition::{self, Edition};
use brightfield_shell::open_queue::OpenQueue;
use brightfield_shell::protocols_dir;
use brightfield_shell::telemetry::{self, ConsentState, Telemetry, TelemetryConfig};
use brightfield_shell::window::{Boot, MeridianApp, NO_PROTOCOLS_FOLDER_BANNER};
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;

const SCREEN_SIZE: egui::Vec2 = egui::vec2(1440.0, 900.0);
const DEFAULT_APP_TITLE: &str = "Make Brightfield the default app?";

fn managed() -> bool {
    edition::current() == Edition::Managed
}

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root =
            std::env::temp_dir().join(format!("bf-first-launch-onboarding-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "chosen", "home"] {
            std::fs::create_dir_all(root.join(sub)).expect("a scratch folder");
        }
        let root = std::fs::canonicalize(&root).expect("the scratch folder resolves");
        std::env::set_var(
            brightfield_shell::startup::CONFIG_DIR_VAR,
            root.join("config"),
        );
        std::env::remove_var(protocols_dir::PROTOCOLS_DIR_VAR);
        std::env::set_var("HOME", root.join("home"));
        std::env::set_var("ARCFORM_HISTORY_DIR", root.join("history"));
        std::env::set_var("ARCFORM_DB_DIR", root.join("db"));
        root
    })
}

fn clean_first_launch() -> MutexGuard<'static, ()> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let guard = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let config = scratch().join("config");
    let _ = std::fs::remove_file(config.join(protocols_dir::PREFERENCES_FILE));
    let _ = std::fs::remove_dir_all(config.join("telemetry"));
    guard
}

fn make_telemetry(config_dir: &Path) -> Telemetry {
    Telemetry::open(TelemetryConfig {
        config_dir: config_dir.to_path_buf(),
        api_key: None,
        host: "http://127.0.0.1:9".to_string(),
        app_version: "0.1.9".to_string(),
        edition: if managed() { "store" } else { "full" },
        arch: "aarch64",
        region: Some("AU".to_string()),
        managed_off: false,
        request_timeout_secs: 2,
        poll_interval: Duration::from_secs(60),
    })
}

struct RaisedProtocolsPanel {
    on: PathBuf,
    proposed: String,
    answer: PanelAnswer,
    open: bool,
}

/// Stand-in for the Mac's asynchronous Protocols-folder Save sheet: records every sheet raised
/// and stays active across frames until [`Self::answer_last`] resolves it.
#[derive(Clone, Default)]
struct LateProtocolsPanel {
    raised: Arc<Mutex<Vec<RaisedProtocolsPanel>>>,
}

impl LateProtocolsPanel {
    fn raiser(&self) -> Box<brightfield_shell::ask_grant::ProtocolsPanelAsker> {
        let panel = self.clone();
        Box::new(move |on: &Path, proposed: &str| {
            let answer = PanelAnswer::default();
            panel
                .raised
                .lock()
                .expect("panel log")
                .push(RaisedProtocolsPanel {
                    on: on.to_path_buf(),
                    proposed: proposed.to_string(),
                    answer: answer.clone(),
                    open: true,
                });
            answer
        })
    }

    fn raised(&self) -> Vec<(PathBuf, String)> {
        self.raised
            .lock()
            .expect("panel log")
            .iter()
            .map(|entry| (entry.on.clone(), entry.proposed.clone()))
            .collect()
    }

    fn has_unanswered_sheet(&self) -> bool {
        self.raised
            .lock()
            .expect("panel log")
            .iter()
            .any(|entry| entry.open)
    }

    fn answer_last(&self, chosen: Option<PathBuf>) {
        let mut raised = self.raised.lock().expect("panel log");
        let entry = raised.last_mut().expect("a Protocols panel was raised");
        assert!(entry.open, "the last Protocols panel was already answered");
        entry.open = false;
        entry.answer.give(chosen);
    }
}

/// Snapshot of which onboarding prompts are active at the end of one frame.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FramePrompts {
    folder_active: bool,
    default_app_open: bool,
    telemetry_shown: bool,
}

impl FramePrompts {
    fn from_app(app: &MeridianApp, panel: Option<&LateProtocolsPanel>) -> Self {
        Self {
            folder_active: app.protocols_folder_panel_active()
                || panel.is_some_and(LateProtocolsPanel::has_unanswered_sheet),
            default_app_open: app.open_overlay() == Some("default-app"),
            telemetry_shown: app.door_telemetry_rects().is_some(),
        }
    }

    fn active_names(&self) -> Vec<&'static str> {
        let mut active = Vec::new();
        if self.folder_active {
            active.push("protocols-folder-sheet");
        }
        if self.default_app_open {
            active.push("default-app-modal");
        }
        if self.telemetry_shown {
            active.push("telemetry-card");
        }
        active
    }

    fn assert_invariants(&self, stage: &str) {
        let active = self.active_names();
        assert!(
            active.len() <= 1,
            "{stage}: expected at most one onboarding prompt at a time, got {active:?}"
        );
        assert!(
            !(self.folder_active && self.default_app_open),
            "{stage}: default-app modal must never open while the initial folder-grant sheet is active"
        );
    }
}

/// Names every onboarding prompt currently presented on this frame.
fn active_onboarding_prompts(
    harness: &Harness<'_, MeridianApp>,
    panel: Option<&LateProtocolsPanel>,
) -> Vec<&'static str> {
    FramePrompts::from_app(harness.state(), panel).active_names()
}

/// Asserts the onboarding state-machine invariants on the current frame:
/// - at most one onboarding prompt is presented at a time;
/// - the default-app modal never opens while the initial folder-grant sheet is active;
/// - the AccessKit UI tree agrees with the state-machine visibility of the default-app modal and
///   telemetry card.
fn assert_onboarding_invariants(
    harness: &Harness<'_, MeridianApp>,
    panel: Option<&LateProtocolsPanel>,
    stage: &str,
) {
    let prompts = FramePrompts::from_app(harness.state(), panel);
    prompts.assert_invariants(stage);

    let default_app_in_tree = harness.query_by_label(DEFAULT_APP_TITLE).is_some();
    assert_eq!(
        default_app_in_tree, prompts.default_app_open,
        "{stage}: default-app modal accessibility presence must match overlay state"
    );
    let telemetry_in_tree = harness
        .query_by_label(telemetry::ui::CARD_HEADING)
        .is_some();
    assert_eq!(
        telemetry_in_tree, prompts.telemetry_shown,
        "{stage}: telemetry card accessibility presence must match front-door card state"
    );
}

fn step_checked(
    harness: &mut Harness<'_, MeridianApp>,
    panel: Option<&LateProtocolsPanel>,
    frames: usize,
    stage: &str,
) {
    for _ in 0..frames {
        harness.step();
        assert_onboarding_invariants(harness, panel, stage);
    }
}

fn build_harness(
    app: MeridianApp,
    panel: Option<LateProtocolsPanel>,
) -> (Harness<'static, MeridianApp>, Arc<Mutex<Vec<FramePrompts>>>) {
    let frames = Arc::new(Mutex::new(Vec::new()));
    let recorded = frames.clone();
    let harness = Harness::builder()
        .with_size(SCREEN_SIZE)
        .with_pixels_per_point(1.0)
        .build_ui_state(
            move |ui, app: &mut MeridianApp| {
                app.draw(ui);
                let snapshot = FramePrompts::from_app(app, panel.as_ref());
                let mut log = recorded.lock().expect("frame log");
                let frame_no = log.len() + 1;
                snapshot.assert_invariants(&format!("draw frame {frame_no}"));
                log.push(snapshot);
            },
            app,
        );
    (harness, frames)
}

#[test]
fn managed_first_launch_sequences_folder_grant_default_app_and_telemetry() {
    let _clean = clean_first_launch();
    let config = scratch().join("config");
    let panel = LateProtocolsPanel::default();
    let queue = OpenQueue::awaiting_launch();

    let app = MeridianApp::headless(Boot::empty(), Mode::Light)
        .opening_from(queue.clone())
        .offering_default_app(true)
        .with_telemetry(make_telemetry(&config))
        .asking_protocols_folder_by_panel_with(panel.raiser());

    let (mut harness, _frames) = build_harness(app, Some(panel.clone()));
    assert_onboarding_invariants(&harness, Some(&panel), "frame 1 before launch finishes");
    step_checked(&mut harness, Some(&panel), 2, "before launch finishes");

    if managed() {
        assert_eq!(
            panel.raised(),
            vec![(protocols_dir::documents(), "Protocols".to_string())],
            "managed first launch raises the Protocols Save sheet on Documents"
        );
        assert_eq!(
            active_onboarding_prompts(&harness, Some(&panel)),
            vec!["protocols-folder-sheet"]
        );
    } else {
        assert!(panel.raised().is_empty(), "full edition asks for no folder");
        assert!(
            active_onboarding_prompts(&harness, Some(&panel)).is_empty(),
            "full edition waits for launch finish before showing default-app modal"
        );
    }

    // macOS finishes launching while the initial folder-grant sheet is still up.
    queue.mark_launched();
    step_checked(
        &mut harness,
        Some(&panel),
        4,
        "after mark_launched while folder sheet is active",
    );

    if managed() {
        assert_eq!(
            active_onboarding_prompts(&harness, Some(&panel)),
            vec!["protocols-folder-sheet"],
            "default-app modal and telemetry card must stay held while the folder sheet is active"
        );

        // Save the Protocols folder in the native sheet.
        let chosen = scratch()
            .join("chosen")
            .join("sequenced-save")
            .join("Protocols");
        panel.answer_last(Some(chosen.clone()));
        step_checked(
            &mut harness,
            Some(&panel),
            3,
            "after saving Protocols folder",
        );
        assert_eq!(protocols_dir::granted_root(), Some(chosen));
    }

    // Next onboarding stage: default-app modal alone.
    assert_eq!(
        active_onboarding_prompts(&harness, Some(&panel)),
        vec!["default-app-modal"],
        "default-app modal opens once the folder-grant sheet finishes"
    );
    harness.get_by_label(DEFAULT_APP_TITLE);

    // Dismiss default-app modal with Not now (Esc).
    harness.key_press(egui::Key::Escape);
    step_checked(
        &mut harness,
        Some(&panel),
        3,
        "after dismissing default-app modal",
    );
    assert_eq!(harness.state().default_app_asks(), 0);

    // Final onboarding stage: non-blocking front-door usage-telemetry card alone.
    assert_eq!(
        active_onboarding_prompts(&harness, Some(&panel)),
        vec!["telemetry-card"],
        "telemetry card appears only after the default-app modal is answered"
    );
    harness.get_by_label(telemetry::ui::CARD_HEADING);

    // Answer the telemetry card so all onboarding prompts finish.
    harness.get_by_label(telemetry::ui::DONT_SEND_LABEL).click();
    step_checked(&mut harness, Some(&panel), 3, "after declining telemetry");
    assert!(
        active_onboarding_prompts(&harness, Some(&panel)).is_empty(),
        "no onboarding prompt remains once all prompts are answered"
    );
    assert_eq!(
        harness.state().telemetry().consent_state(),
        ConsentState::Disabled
    );

    harness.state_mut().shutdown_telemetry();
}

#[test]
fn cancelling_initial_folder_grant_with_launch_ready_never_stacks_default_app() {
    let _clean = clean_first_launch();
    let config = scratch().join("config");
    let panel = LateProtocolsPanel::default();

    // Headless default OpenQueue already has `has_launched() == true` on frame 1, exercising the
    // frame-1 race where default-app is immediately eligible before front_door_ui runs.
    let app = MeridianApp::headless(Boot::empty(), Mode::Light)
        .offering_default_app(true)
        .with_telemetry(make_telemetry(&config))
        .asking_protocols_folder_by_panel_with(panel.raiser());

    let (mut harness, _frames) = build_harness(app, Some(panel.clone()));
    assert_onboarding_invariants(&harness, Some(&panel), "frame 1 with launch already ready");
    step_checked(
        &mut harness,
        Some(&panel),
        3,
        "while folder sheet stays open",
    );

    if managed() {
        assert_eq!(
            active_onboarding_prompts(&harness, Some(&panel)),
            vec!["protocols-folder-sheet"],
            "frame 1 must present only the folder-grant sheet, never default-app underneath it"
        );

        // Cancel the Protocols Save sheet.
        panel.answer_last(None);
        step_checked(
            &mut harness,
            Some(&panel),
            3,
            "after cancelling Protocols folder",
        );
        assert!(
            harness
                .state()
                .notifications()
                .iter()
                .any(|n| n.id == meridian_egui::NotificationId::new(NO_PROTOCOLS_FOLDER_BANNER)),
            "cancelling still raises the no-Protocols-folder banner"
        );
    }

    assert_eq!(
        active_onboarding_prompts(&harness, Some(&panel)),
        vec!["default-app-modal"],
        "default-app modal opens after cancelling the folder sheet"
    );

    // Accept default-app modal with Enter.
    harness.key_press(egui::Key::Enter);
    step_checked(
        &mut harness,
        Some(&panel),
        3,
        "after accepting default-app modal",
    );
    assert_eq!(harness.state().default_app_asks(), 1);

    assert_eq!(
        active_onboarding_prompts(&harness, Some(&panel)),
        vec!["telemetry-card"],
        "telemetry card opens after default-app modal settles"
    );

    harness
        .get_by_label(telemetry::ui::SEND_USAGE_LABEL)
        .click();
    step_checked(&mut harness, Some(&panel), 3, "after accepting telemetry");
    assert!(active_onboarding_prompts(&harness, Some(&panel)).is_empty());
    assert_eq!(
        harness.state().telemetry().consent_state(),
        ConsentState::Enabled
    );

    harness.state_mut().shutdown_telemetry();
}

#[test]
fn sync_folder_grant_stand_in_does_not_open_default_app_on_first_frame() {
    let _clean = clean_first_launch();
    let config = scratch().join("config");
    let chosen = scratch()
        .join("chosen")
        .join("sync-first-frame")
        .join("Protocols");
    let asked = Arc::new(Mutex::new(0usize));
    let count = asked.clone();
    let answer = chosen.clone();

    let app = MeridianApp::headless(Boot::empty(), Mode::Light)
        .offering_default_app(true)
        .with_telemetry(make_telemetry(&config))
        .asking_protocols_folder_with(Box::new(move |_on: &Path, _proposed: &str| {
            *count.lock().expect("ask count") += 1;
            Some(answer.clone())
        }));

    let (mut harness, frames) = build_harness(app, None);
    assert_onboarding_invariants(
        &harness,
        None,
        "initial frames with sync Protocols stand-in",
    );

    if managed() {
        assert_eq!(*asked.lock().expect("ask count"), 1);
        let trace = frames.lock().expect("frame log").clone();
        assert!(
            !trace.is_empty(),
            "build_ui_state should have drawn at least frame 1"
        );
        assert!(
            !trace[0].default_app_open,
            "default-app modal must not open on frame 1 when the initial folder-grant ran: {:?}",
            trace[0]
        );
        assert!(
            !trace[0].telemetry_shown,
            "telemetry card must stay hidden on frame 1: {:?}",
            trace[0]
        );
        // Step once more if build_ui_state only ran frame 1, so frame 2 raises default-app.
        if harness.state().open_overlay().is_none() {
            step_checked(&mut harness, None, 1, "frame 2 after sync folder-grant");
        }
    }

    assert_eq!(
        active_onboarding_prompts(&harness, None),
        vec!["default-app-modal"]
    );

    harness.key_press(egui::Key::Escape);
    step_checked(&mut harness, None, 2, "after dismissing default-app modal");
    assert_eq!(
        active_onboarding_prompts(&harness, None),
        vec!["telemetry-card"]
    );

    harness.state_mut().shutdown_telemetry();
}

#[test]
fn default_app_modal_yields_when_a_folder_grant_sheet_opens_and_returns_after() {
    let _clean = clean_first_launch();
    let config = scratch().join("config");
    let panel = LateProtocolsPanel::default();

    let app = MeridianApp::headless(Boot::empty(), Mode::Light)
        .offering_default_app(true)
        .with_telemetry(make_telemetry(&config))
        .asking_protocols_folder_by_panel_with(panel.raiser());

    let (mut harness, _frames) = build_harness(app, Some(panel.clone()));
    assert_onboarding_invariants(&harness, Some(&panel), "initial launch");
    step_checked(&mut harness, Some(&panel), 2, "initial settle");

    if !managed() {
        assert_eq!(
            active_onboarding_prompts(&harness, Some(&panel)),
            vec!["default-app-modal"]
        );
        harness.state_mut().shutdown_telemetry();
        return;
    }

    // Cancel the initial folder-grant sheet so default-app opens.
    panel.answer_last(None);
    step_checked(
        &mut harness,
        Some(&panel),
        3,
        "after cancelling initial sheet",
    );
    assert_eq!(
        active_onboarding_prompts(&harness, Some(&panel)),
        vec!["default-app-modal"]
    );

    // Asking for New Protocol while default-app is open requires the Protocols folder sheet:
    // default-app must yield rather than staying underneath the native sheet.
    harness.state_mut().ask_new_protocol();
    step_checked(
        &mut harness,
        Some(&panel),
        3,
        "while second folder-grant sheet is active",
    );
    assert_eq!(
        active_onboarding_prompts(&harness, Some(&panel)),
        vec!["protocols-folder-sheet"],
        "default-app must yield while a folder-grant sheet is active"
    );

    // Once that sheet finishes, default-app resumes cleanly and telemetry still waits for it.
    panel.answer_last(None);
    step_checked(&mut harness, Some(&panel), 3, "after second sheet cancels");
    assert_eq!(
        active_onboarding_prompts(&harness, Some(&panel)),
        vec!["default-app-modal"],
        "default-app resumes once the folder-grant sheet closes"
    );

    harness.key_press(egui::Key::Escape);
    step_checked(
        &mut harness,
        Some(&panel),
        3,
        "after dismissing default-app",
    );
    assert_eq!(
        active_onboarding_prompts(&harness, Some(&panel)),
        vec!["telemetry-card"]
    );

    harness.state_mut().shutdown_telemetry();
}
