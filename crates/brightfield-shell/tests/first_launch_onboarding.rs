//! Cold-launch onboarding state-machine regression tests: cold launch stays completely modal-free
//! in both Full and managed Mac App Store editions. The default-app offer waits until after the
//! explorer opens their first file, and on the managed edition the Protocols-folder Save sheet
//! defers until first Save or New Protocol while dropped/opened raw data files stage inside the
//! app container. Whenever a folder-grant sheet opens while an onboarding modal is open, they
//! never stack.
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
use brightfield_shell::node_activity::NodeActivity;
use brightfield_shell::open_queue::{OpenQueue, OpenRequest};
use brightfield_shell::overlays::CloseAnswer;
use brightfield_shell::protocols_dir;
use brightfield_shell::run::Runner;
use brightfield_shell::telemetry::{self, ConsentState, Telemetry, TelemetryConfig};
use brightfield_shell::window::{
    Boot, Leaving, MeridianApp, FOLDER_GONE_BANNER, NO_PROTOCOLS_FOLDER_BANNER,
};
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
        for sub in ["config", "history", "db", "chosen", "home", "input"] {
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
    let _ = std::fs::remove_dir_all(protocols_dir::staging_root());
    guard
}

fn make_csv(case: &str, file_name: &str) -> PathBuf {
    let dir = scratch().join("input").join(case);
    std::fs::create_dir_all(&dir).expect("an input folder");
    let csv = dir.join(file_name);
    std::fs::write(&csv, "id,value\n1,10\n2,20\n3,30\n").expect("a sample CSV");
    // Simulate macOS granting a dropped or Open-panel-selected file.
    if managed() {
        brightfield_shell::grants::store()
            .grant(&dir)
            .expect("the dropped input folder is granted");
    }
    csv
}

fn runner() -> Runner {
    Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))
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

/// Stand-in for the Mac's asynchronous Protocols-folder Save sheet: records each sheet raised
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
            "{stage}: default-app modal must never open while a folder-grant sheet is active"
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
/// - the default-app modal never opens while a folder-grant sheet is active;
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
fn cold_launch_is_modal_free_then_first_file_open_offers_default_app_and_save_defers_folder_grant()
{
    let _clean = clean_first_launch();
    let config = scratch().join("config");
    let panel = LateProtocolsPanel::default();
    let queue = OpenQueue::awaiting_launch();
    let csv = make_csv("cold-launch-flow", "airports.csv");

    let app = MeridianApp::headless(Boot::empty(), Mode::Light)
        .opening_from(queue.clone())
        .running_with(Some(runner()))
        .offering_default_app(true)
        .with_telemetry(make_telemetry(&config))
        .asking_protocols_folder_by_panel_with(panel.raiser());

    let (mut harness, _frames) = build_harness(app, Some(panel.clone()));
    assert_onboarding_invariants(&harness, Some(&panel), "frame 1 before launch finishes");
    step_checked(&mut harness, Some(&panel), 2, "before launch finishes");

    // Cold launch must stay completely modal-free and sheet-free on both editions.
    assert!(
        panel.raised().is_empty(),
        "cold launch must not raise the Protocols-folder sheet"
    );
    assert_eq!(
        harness.state().open_overlay(),
        None,
        "cold launch must open zero modals"
    );
    assert!(harness.state().front_door_is_live());

    // macOS finishes launching: still zero modals and zero sheets; non-blocking telemetry card sits
    // calmly on the front door.
    queue.mark_launched();
    step_checked(&mut harness, Some(&panel), 4, "after mark_launched");
    assert!(
        panel.raised().is_empty(),
        "finishing cold launch must not raise the Protocols-folder sheet"
    );
    assert_eq!(
        harness.state().open_overlay(),
        None,
        "cold launch must keep zero modals after launch completes"
    );
    assert_eq!(
        active_onboarding_prompts(&harness, Some(&panel)),
        vec!["telemetry-card"],
        "non-blocking front-door telemetry card appears calmly on cold launch"
    );

    // Answer the front-door telemetry card.
    harness.get_by_label(telemetry::ui::DONT_SEND_LABEL).click();
    step_checked(&mut harness, Some(&panel), 3, "after declining telemetry");
    assert!(active_onboarding_prompts(&harness, Some(&panel)).is_empty());
    assert_eq!(
        harness.state().telemetry().consent_state(),
        ConsentState::Disabled
    );

    // Drop/open the explorer's first raw CSV file.
    queue.push(OpenRequest::Path(csv));
    step_checked(
        &mut harness,
        Some(&panel),
        4,
        "after opening first raw data file",
    );
    assert!(
        !harness.state().front_door_is_live(),
        "the opened file replaces the front door"
    );
    assert!(
        harness.query_by_label("Opened airports.csv").is_some(),
        "opening airports.csv from the welcome screen should toast the source CSV filename"
    );
    assert!(
        harness.query_by_label("Opened airports.parquet").is_none(),
        "opening airports.csv must not toast the internal .parquet staging copy"
    );
    assert!(
        panel.raised().is_empty(),
        "opening a raw data file must not raise the Protocols-folder sheet"
    );
    if managed() {
        let staged = harness
            .state()
            .staged_protocol_dir()
            .expect("managed edition stages raw file in app container");
        assert!(
            protocols_dir::is_staged(&staged),
            "staged Protocol sits inside the container staging root: {}",
            staged.display()
        );
        assert_eq!(protocols_dir::granted_root(), None);
    } else {
        assert_eq!(harness.state().staged_protocol_dir(), None);
    }

    // Default-app modal now opens cleanly after the first file opens, with zero stacked sheets.
    assert_eq!(
        active_onboarding_prompts(&harness, Some(&panel)),
        vec!["default-app-modal"],
        "default-app modal opens cleanly after first file open"
    );
    harness.get_by_label(DEFAULT_APP_TITLE);

    // Dismiss default-app modal with Esc (Not now).
    harness.key_press(egui::Key::Escape);
    step_checked(
        &mut harness,
        Some(&panel),
        3,
        "after dismissing default-app modal",
    );
    assert_eq!(harness.state().default_app_asks(), 0);
    assert!(active_onboarding_prompts(&harness, Some(&panel)).is_empty());

    // Edit the grid view, then trigger Save (Cmd+S).
    harness
        .state_mut()
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("value >= 20".to_string()),
            order: None,
        });
    step_checked(&mut harness, Some(&panel), 1, "after grid filter edit");
    assert!(harness.state().carries_unsaved_mark());

    let ctx = harness.ctx.clone();
    harness.state_mut().save_protocol(&ctx);
    step_checked(&mut harness, Some(&panel), 3, "after first Save");

    if managed() {
        let staged_before = harness
            .state()
            .staged_protocol_dir()
            .expect("stays staged while Protocols-folder sheet is up");
        assert_eq!(
            panel.raised(),
            vec![(protocols_dir::documents(), "Protocols".to_string())],
            "first Save raises the Protocols Save sheet on Documents"
        );
        assert_eq!(
            active_onboarding_prompts(&harness, Some(&panel)),
            vec!["protocols-folder-sheet"]
        );

        // Cancelling keeps the Protocol staged with edits intact and raises the info banner.
        panel.answer_last(None);
        step_checked(&mut harness, Some(&panel), 3, "after cancelling Save sheet");
        assert!(
            harness
                .state()
                .notifications()
                .iter()
                .any(|n| n.id == meridian_egui::NotificationId::new(NO_PROTOCOLS_FOLDER_BANNER)),
            "cancelling Save raises the no-Protocols-folder banner"
        );
        assert_eq!(
            harness.state().staged_protocol_dir(),
            Some(staged_before.clone())
        );
        assert!(harness.state().carries_unsaved_mark());

        // Trigger Save again and grant the Protocols folder.
        let ctx = harness.ctx.clone();
        harness.state_mut().save_protocol(&ctx);
        step_checked(&mut harness, Some(&panel), 2, "second Save opens sheet");
        let chosen = scratch()
            .join("chosen")
            .join("deferred-save")
            .join("Protocols");
        panel.answer_last(Some(chosen.clone()));
        step_checked(
            &mut harness,
            Some(&panel),
            4,
            "after granting Protocols folder on Save",
        );

        assert_eq!(protocols_dir::granted_root(), Some(chosen.clone()));
        assert_eq!(
            harness.state().staged_protocol_dir(),
            None,
            "Protocol is promoted out of staging once saved"
        );
        let persisted = harness
            .state()
            .held_protocol_dir()
            .expect("Protocol stays open at its new persistent folder");
        assert_eq!(persisted.parent(), Some(chosen.as_path()));
        assert!(persisted.join("arcform.yaml").is_file());
        assert!(!staged_before.exists(), "staged folder moved cleanly");
        assert!(
            !harness.state().carries_unsaved_mark(),
            "unsaved filter edit was recorded on Save"
        );
        assert!(
            !harness
                .state()
                .notifications()
                .iter()
                .any(|n| n.id == meridian_egui::NotificationId::new(NO_PROTOCOLS_FOLDER_BANNER)),
            "no-Protocols-folder banner clears once granted"
        );
    } else {
        assert!(panel.raised().is_empty(), "full edition asks for no folder");
        assert!(!harness.state().carries_unsaved_mark());
    }

    harness.state_mut().shutdown_telemetry();
}

#[test]
fn new_protocol_from_cold_launch_triggers_deferred_folder_grant_without_opening_default_app() {
    let _clean = clean_first_launch();
    let config = scratch().join("config");
    let panel = LateProtocolsPanel::default();

    let app = MeridianApp::headless(Boot::empty(), Mode::Light)
        .offering_default_app(true)
        .with_telemetry(make_telemetry(&config))
        .asking_protocols_folder_by_panel_with(panel.raiser());

    let (mut harness, _frames) = build_harness(app, Some(panel.clone()));
    step_checked(&mut harness, Some(&panel), 3, "cold launch");
    assert!(panel.raised().is_empty());
    assert_eq!(harness.state().open_overlay(), None);
    assert_eq!(
        active_onboarding_prompts(&harness, Some(&panel)),
        vec!["telemetry-card"]
    );

    // Clicking New Protocol… on the front door triggers the deferred folder grant on managed.
    harness.get_by_label("New Protocol\u{2026}").click();
    step_checked(&mut harness, Some(&panel), 3, "after clicking New Protocol");

    if managed() {
        assert_eq!(
            panel.raised(),
            vec![(protocols_dir::documents(), "Protocols".to_string())],
            "New Protocol raises the Protocols Save sheet on Documents"
        );
        assert_eq!(
            active_onboarding_prompts(&harness, Some(&panel)),
            vec!["protocols-folder-sheet"],
            "telemetry card yields while the folder sheet is active"
        );

        // Cancel leaves the door open and keeps default-app deferred (no file opened yet).
        panel.answer_last(None);
        step_checked(
            &mut harness,
            Some(&panel),
            3,
            "after cancelling New Protocol",
        );
        assert_eq!(harness.state().open_overlay(), None);
        assert!(harness
            .state()
            .notifications()
            .iter()
            .any(|n| n.id == meridian_egui::NotificationId::new(NO_PROTOCOLS_FOLDER_BANNER)));

        // Click New Protocol… again and grant the folder.
        harness.get_by_label("New Protocol\u{2026}").click();
        step_checked(&mut harness, Some(&panel), 2, "second New Protocol");
        let chosen = scratch()
            .join("chosen")
            .join("deferred-new-protocol")
            .join("Protocols");
        panel.answer_last(Some(chosen.clone()));
        step_checked(
            &mut harness,
            Some(&panel),
            3,
            "after granting folder for New Protocol",
        );
        assert_eq!(protocols_dir::granted_root(), Some(chosen));
    } else {
        assert!(panel.raised().is_empty());
    }

    assert_eq!(
        harness.state().open_overlay(),
        Some("new-protocol"),
        "New Protocol sheet opens once the Protocols folder is available"
    );
    // Closing the New Protocol sheet still must not trigger default-app because no file was opened.
    harness.key_press(egui::Key::Escape);
    step_checked(
        &mut harness,
        Some(&panel),
        3,
        "after closing New Protocol sheet",
    );
    assert_eq!(
        harness.state().open_overlay(),
        None,
        "default-app stays deferred until a file is opened"
    );

    harness.state_mut().shutdown_telemetry();
}

#[test]
fn default_app_modal_yields_when_a_folder_grant_sheet_opens_and_returns_after() {
    let _clean = clean_first_launch();
    let config = scratch().join("config");
    let panel = LateProtocolsPanel::default();
    let csv = make_csv("yield-flow", "quakes.csv");

    let app = MeridianApp::headless(Boot::empty(), Mode::Light)
        .running_with(Some(runner()))
        .offering_default_app(true)
        .with_telemetry(make_telemetry(&config))
        .asking_protocols_folder_by_panel_with(panel.raiser());

    let (mut harness, _frames) = build_harness(app, Some(panel.clone()));
    step_checked(&mut harness, Some(&panel), 2, "cold launch");
    assert_eq!(harness.state().open_overlay(), None);
    assert!(panel.raised().is_empty());

    // Open a first raw file so the default-app modal opens cleanly.
    harness.state().open_queue().push(OpenRequest::Path(csv));
    step_checked(&mut harness, Some(&panel), 4, "after first file open");
    assert_eq!(
        active_onboarding_prompts(&harness, Some(&panel)),
        vec!["default-app-modal"]
    );

    if !managed() {
        harness.key_press(egui::Key::Enter);
        step_checked(&mut harness, Some(&panel), 3, "after accepting default-app");
        assert_eq!(harness.state().default_app_asks(), 1);
        harness.state_mut().shutdown_telemetry();
        return;
    }

    // Triggering Save on the staged Protocol while default-app is open requires the Protocols
    // folder sheet: default-app must yield rather than staying underneath the native sheet.
    let ctx = harness.ctx.clone();
    harness.state_mut().save_protocol(&ctx);
    step_checked(
        &mut harness,
        Some(&panel),
        3,
        "while deferred Save folder-grant sheet is active",
    );
    assert_eq!(
        active_onboarding_prompts(&harness, Some(&panel)),
        vec!["protocols-folder-sheet"],
        "default-app must yield while a folder-grant sheet is active"
    );

    // Once that sheet closes, default-app resumes cleanly.
    panel.answer_last(None);
    step_checked(
        &mut harness,
        Some(&panel),
        3,
        "after cancelling Save folder-grant sheet",
    );
    assert_eq!(
        active_onboarding_prompts(&harness, Some(&panel)),
        vec!["default-app-modal"],
        "default-app resumes once the folder-grant sheet closes"
    );

    // Accept default-app with Enter.
    harness.key_press(egui::Key::Enter);
    step_checked(&mut harness, Some(&panel), 3, "after accepting default-app");
    assert_eq!(harness.state().default_app_asks(), 1);
    assert!(active_onboarding_prompts(&harness, Some(&panel)).is_empty());

    harness.state_mut().shutdown_telemetry();
}

#[test]
fn close_question_save_and_close_on_staged_protocol_defers_folder_grant_and_persists() {
    let _clean = clean_first_launch();
    let panel = LateProtocolsPanel::default();
    let csv = make_csv("save-and-close", "readings.csv");

    let app = MeridianApp::headless(Boot::empty(), Mode::Light)
        .running_with(Some(runner()))
        .asking_protocols_folder_by_panel_with(panel.raiser());

    let (mut harness, _frames) = build_harness(app, Some(panel.clone()));
    step_checked(&mut harness, Some(&panel), 2, "cold launch");

    harness.state().open_queue().push(OpenRequest::Path(csv));
    step_checked(&mut harness, Some(&panel), 4, "after opening CSV");

    // Commit a first run on the Protocol so it is no longer a casual un-run
    // file drop, then make a further unsaved grid edit so going Home asks the
    // close question.
    harness
        .state_mut()
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("value >= 0".to_string()),
            order: None,
        });
    step_checked(&mut harness, Some(&panel), 1, "after initial filter");
    let ctx = harness.ctx.clone();
    assert!(
        harness.state_mut().run_protocol(&ctx),
        "initial Run starts on staged Protocol"
    );
    for _ in 0..120 {
        step_checked(&mut harness, Some(&panel), 1, "waiting for initial run");
        if !harness.state().run_in_progress() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!harness.state().run_in_progress(), "initial run landed");

    // Make an unsaved edit so going Home opens the close question.
    harness
        .state_mut()
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("value > 10".to_string()),
            order: None,
        });
    step_checked(&mut harness, Some(&panel), 1, "after grid edit");

    let ctx = harness.ctx.clone();
    harness.state_mut().leave(&ctx, Leaving::Home);
    step_checked(&mut harness, Some(&panel), 2, "close question opens");
    assert_eq!(harness.state().open_overlay(), Some("close-question"));

    let ctx = harness.ctx.clone();
    harness
        .state_mut()
        .answer_close_question(&ctx, CloseAnswer::SaveAndClose);
    step_checked(&mut harness, Some(&panel), 3, "after Save and close");

    if managed() {
        assert_eq!(
            active_onboarding_prompts(&harness, Some(&panel)),
            vec!["protocols-folder-sheet"],
            "Save and close on a staged Protocol opens the Protocols-folder sheet alone"
        );
        assert_eq!(
            harness.state().open_overlay(),
            None,
            "close question closes before the native sheet opens"
        );
        let chosen = scratch()
            .join("chosen")
            .join("save-and-close")
            .join("Protocols");
        panel.answer_last(Some(chosen.clone()));
        step_checked(
            &mut harness,
            Some(&panel),
            4,
            "after granting folder on Save and close",
        );
        assert!(
            harness.state().front_door_is_live(),
            "returns to front door once saved and promoted"
        );
        assert_eq!(
            harness.state().layout().reopen_protocol,
            None,
            "returning to the door clears launch-restore even after promoting a staged Protocol"
        );
        let persisted = chosen.join("readings");
        assert!(
            persisted.join("arcform.yaml").is_file(),
            "promoted Protocol lives in the chosen Protocols folder"
        );
        let manifest =
            std::fs::read_to_string(persisted.join("arcform.yaml")).expect("manifest reads");
        assert!(
            manifest.contains("value > 10")
                || std::fs::read_dir(persisted.join("models"))
                    .expect("models dir")
                    .flatten()
                    .any(|e| std::fs::read_to_string(e.path())
                        .unwrap_or_default()
                        .contains("value > 10")),
            "the grid filter edit was saved before promotion"
        );
    } else {
        assert!(panel.raised().is_empty());
        assert!(harness.state().front_door_is_live());
    }
}

#[test]
fn leaving_a_staged_protocol_after_run_asks_close_question_and_discard_cleans_staging() {
    let _clean = clean_first_launch();
    let panel = LateProtocolsPanel::default();
    let csv = make_csv("staged-run-leave", "events.csv");

    let app = MeridianApp::headless(Boot::empty(), Mode::Light)
        .running_with(Some(runner()))
        .asking_protocols_folder_by_panel_with(panel.raiser());

    let (mut harness, _frames) = build_harness(app, Some(panel.clone()));
    step_checked(&mut harness, Some(&panel), 2, "cold launch");

    harness.state().open_queue().push(OpenRequest::Path(csv));
    step_checked(&mut harness, Some(&panel), 4, "after opening CSV");

    if !managed() {
        return;
    }
    let staged = harness
        .state()
        .staged_protocol_dir()
        .expect("managed edition stages raw file");
    assert!(staged.is_dir());

    // Keep a filter edit and Run it so pending edits are recorded into the staged manifest and
    // carries_unsaved_mark() clears.
    harness
        .state_mut()
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("value >= 20".to_string()),
            order: None,
        });
    let ctx = harness.ctx.clone();
    assert!(harness.state_mut().run_protocol(&ctx));
    for _ in 0..80 {
        step_checked(&mut harness, Some(&panel), 1, "waiting for run");
        if !harness.state().run_outstanding() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!harness.state().run_outstanding(), "run finished");
    assert!(
        !harness.state().carries_unsaved_mark(),
        "Run recorded the pending edit into the staged manifest"
    );

    // Going Home must still ask the close question because the staged Protocol has not been saved
    // to a Protocols folder yet.
    let ctx = harness.ctx.clone();
    harness.state_mut().leave(&ctx, Leaving::Home);
    step_checked(
        &mut harness,
        Some(&panel),
        2,
        "Home over ran staged Protocol opens close question",
    );
    assert_eq!(harness.state().open_overlay(), Some("close-question"));
    let question = harness
        .state()
        .close_question()
        .expect("close question present");
    assert!(
        question
            .edits
            .iter()
            .any(|line| line.contains("Protocols folder")),
        "close question explains the Protocol is not saved yet: {:?}",
        question.edits
    );

    // Choosing Close without saving returns Home and removes the abandoned staged folder.
    let ctx = harness.ctx.clone();
    harness
        .state_mut()
        .answer_close_question(&ctx, CloseAnswer::CloseWithoutSaving);
    step_checked(
        &mut harness,
        Some(&panel),
        3,
        "after discarding staged Protocol",
    );
    assert!(harness.state().front_door_is_live());
    assert!(
        !staged.exists(),
        "abandoned staged folder was cleaned up on discard: {}",
        staged.display()
    );
}

#[test]
fn save_and_close_on_staged_protocol_reopens_synchronously_for_add_source_and_focus_on_worker() {
    let _clean = clean_first_launch();
    if !managed() {
        return;
    }

    // Part A: AddSource over a drafted staged Protocol promotes and adds the second CSV cleanly.
    let panel = LateProtocolsPanel::default();
    let first_csv = make_csv("add-source-first", "orders.csv");
    let second_csv = make_csv("add-source-second", "customers.csv");
    std::fs::write(&second_csv, "id,city\n1,Sydney\n2,Melbourne\n").expect("second CSV");

    let app = MeridianApp::headless(Boot::empty(), Mode::Light)
        .running_with(Some(runner()))
        .asking_protocols_folder_by_panel_with(panel.raiser());

    let (mut harness, _frames) = build_harness(app, Some(panel.clone()));
    step_checked(&mut harness, Some(&panel), 2, "cold launch");
    harness
        .state()
        .open_queue()
        .push(OpenRequest::Path(first_csv));
    step_checked(&mut harness, Some(&panel), 4, "first CSV staged");
    assert!(harness.state().staged_protocol_dir().is_some());

    // Edit grid view so AddSource opens the close question.
    harness
        .state_mut()
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("value >= 10".to_string()),
            order: None,
        });
    harness
        .state()
        .open_queue()
        .push(OpenRequest::AddSource(second_csv));
    step_checked(
        &mut harness,
        Some(&panel),
        2,
        "AddSource opens close question",
    );
    assert_eq!(harness.state().open_overlay(), Some("close-question"));

    let ctx = harness.ctx.clone();
    harness
        .state_mut()
        .answer_close_question(&ctx, CloseAnswer::SaveAndClose);
    step_checked(
        &mut harness,
        Some(&panel),
        3,
        "Save and close triggers Protocols-folder sheet",
    );
    assert_eq!(
        active_onboarding_prompts(&harness, Some(&panel)),
        vec!["protocols-folder-sheet"]
    );

    let chosen = scratch()
        .join("chosen")
        .join("add-source-promoted")
        .join("Protocols");
    panel.answer_last(Some(chosen.clone()));
    step_checked(
        &mut harness,
        Some(&panel),
        4,
        "after granting folder for AddSource",
    );
    assert!(
        !harness
            .state()
            .notifications()
            .iter()
            .any(|n| n.id == meridian_egui::NotificationId::new(FOLDER_GONE_BANNER)),
        "AddSource must not hit folder-gone after promotion"
    );
    let persisted = harness
        .state()
        .held_protocol_dir()
        .expect("promoted Protocol stays open");
    assert_eq!(persisted.parent(), Some(chosen.as_path()));
    let manifest =
        std::fs::read_to_string(persisted.join("arcform.yaml")).expect("promoted manifest");
    assert!(
        manifest.contains("customers"),
        "second source was added into the promoted Protocol:\n{manifest}"
    );

    // Part B: With opens running on a worker, Save and close before Focus promotes synchronously
    // and lands on the focused target node rather than losing it to an emptied worker window.
    let _ = std::fs::remove_file(
        scratch()
            .join("config")
            .join(protocols_dir::PREFERENCES_FILE),
    );
    let _ = std::fs::remove_dir_all(protocols_dir::staging_root());
    let panel_b = LateProtocolsPanel::default();
    let focus_csv = make_csv("worker-focus", "metrics.csv");
    let focus_history = scratch().join("focus-history");
    let app_b = MeridianApp::headless(Boot::empty(), Mode::Light)
        .opening_protocols_on_a_worker()
        .running_with(Some(runner()))
        .keeping_history(Some(brightfield_protocol::HistoryStore::At(focus_history)))
        .asking_protocols_folder_by_panel_with(panel_b.raiser());

    let (mut harness_b, _frames_b) = build_harness(app_b, Some(panel_b.clone()));
    step_checked(&mut harness_b, Some(&panel_b), 2, "worker cold launch");
    harness_b
        .state()
        .open_queue()
        .push(OpenRequest::Path(focus_csv));
    for _ in 0..80 {
        step_checked(&mut harness_b, Some(&panel_b), 1, "waiting for worker open");
        if harness_b.state().staged_protocol_dir().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        harness_b.state().staged_protocol_dir().is_some(),
        "worker opened staged Protocol"
    );

    let target_node = harness_b
        .state()
        .protocol_doc()
        .model
        .node_of_step_table("raw_metrics")
        .cloned()
        .expect("raw_metrics node exists");

    // Internal navigation (`Leaving::Focus`) over an unsaved grid filter does
    // not raise a blocking modal, while `Leaving::Reload` prompts the close
    // question and promotes the staged Protocol synchronously in place.
    harness_b
        .state_mut()
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("value >= 20".to_string()),
            order: None,
        });
    let ctx_b = harness_b.ctx.clone();
    harness_b.state_mut().leave(
        &ctx_b,
        Leaving::Focus {
            node: target_node.clone(),
            then: NodeActivity::Grid,
        },
    );
    step_checked(
        &mut harness_b,
        Some(&panel_b),
        2,
        "Focus over drafted staged Protocol moves without blocking",
    );
    assert_eq!(harness_b.state().open_overlay(), None);

    harness_b
        .state_mut()
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("value >= 20".to_string()),
            order: None,
        });
    let ctx_b = harness_b.ctx.clone();
    harness_b.state_mut().leave(&ctx_b, Leaving::Reload);
    step_checked(
        &mut harness_b,
        Some(&panel_b),
        2,
        "Reload over drafted staged Protocol opens close question",
    );
    assert_eq!(harness_b.state().open_overlay(), Some("close-question"));

    let ctx_b = harness_b.ctx.clone();
    harness_b
        .state_mut()
        .answer_close_question(&ctx_b, CloseAnswer::SaveAndClose);
    step_checked(
        &mut harness_b,
        Some(&panel_b),
        2,
        "Save and close before Reload raises folder sheet",
    );
    let chosen_b = scratch()
        .join("chosen")
        .join("worker-focus-promoted")
        .join("Protocols");
    panel_b.answer_last(Some(chosen_b.clone()));
    step_checked(
        &mut harness_b,
        Some(&panel_b),
        4,
        "after granting folder before Reload",
    );
    assert!(
        !harness_b.state().front_door_is_live(),
        "window stayed on the promoted Protocol rather than emptying to the door"
    );
    assert_eq!(
        harness_b
            .state()
            .held_protocol_dir()
            .and_then(|d| d.parent().map(Path::to_path_buf)),
        Some(chosen_b),
        "Protocol promoted into chosen folder"
    );
}

#[test]
fn opening_another_file_over_staged_protocol_on_worker_asks_close_question_once() {
    let _clean = clean_first_launch();
    if !managed() {
        return;
    }

    let first_csv = make_csv("worker-replace-1", "alpha.csv");
    let second_csv = make_csv("worker-replace-2", "beta.csv");
    let third_csv = make_csv("worker-replace-3", "gamma.csv");
    let panel = LateProtocolsPanel::default();

    let app = MeridianApp::headless(Boot::empty(), Mode::Light)
        .opening_protocols_on_a_worker()
        .running_with(Some(runner()))
        .asking_protocols_folder_by_panel_with(panel.raiser());

    let (mut harness, _frames) = build_harness(app, Some(panel.clone()));
    step_checked(&mut harness, Some(&panel), 2, "worker cold launch");

    // Stage alpha.csv on a worker.
    harness
        .state()
        .open_queue()
        .push(OpenRequest::Path(first_csv));
    for _ in 0..400 {
        step_checked(&mut harness, Some(&panel), 1, "waiting for alpha open");
        if harness.state().staged_protocol_dir().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let alpha_staged = harness
        .state()
        .staged_protocol_dir()
        .expect("alpha staged in container");

    // 1. Open beta.csv over staged alpha.csv -> asks close question once; Close without saving
    //    discards alpha and lands beta on the worker with no second close question.
    harness
        .state()
        .open_queue()
        .push(OpenRequest::Path(second_csv));
    step_checked(&mut harness, Some(&panel), 2, "beta opens close question");
    assert_eq!(harness.state().open_overlay(), Some("close-question"));

    let ctx = harness.ctx.clone();
    harness
        .state_mut()
        .answer_close_question(&ctx, CloseAnswer::CloseWithoutSaving);
    for _ in 0..400 {
        step_checked(
            &mut harness,
            Some(&panel),
            1,
            "waiting for beta open after discard",
        );
        assert_ne!(
            harness.state().open_overlay(),
            Some("close-question"),
            "Close without saving must not trigger a second close question when beta lands"
        );
        if harness
            .state()
            .staged_protocol_dir()
            .is_some_and(|dir| dir != alpha_staged)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        !alpha_staged.exists(),
        "discarded alpha staging folder was deleted"
    );
    let beta_staged = harness
        .state()
        .staged_protocol_dir()
        .expect("beta landed staged in container");
    assert!(beta_staged.ends_with("beta"));

    // 2. Open gamma.csv over staged beta.csv -> asks close question once; Save and close grants
    //    the Protocols folder, promotes beta, and lands gamma in the granted folder with no
    //    second close question.
    harness
        .state()
        .open_queue()
        .push(OpenRequest::Path(third_csv));
    step_checked(&mut harness, Some(&panel), 2, "gamma opens close question");
    assert_eq!(harness.state().open_overlay(), Some("close-question"));

    let ctx = harness.ctx.clone();
    harness
        .state_mut()
        .answer_close_question(&ctx, CloseAnswer::SaveAndClose);
    step_checked(
        &mut harness,
        Some(&panel),
        2,
        "Save and close raises Protocols-folder sheet",
    );
    let chosen = scratch()
        .join("chosen")
        .join("worker-replace-saved")
        .join("Protocols");
    panel.answer_last(Some(chosen.clone()));
    for _ in 0..400 {
        step_checked(
            &mut harness,
            Some(&panel),
            1,
            "waiting for gamma open after Save and close",
        );
        assert_ne!(
            harness.state().open_overlay(),
            Some("close-question"),
            "Save and close must not trigger a second close question when gamma lands"
        );
        if harness
            .state()
            .held_protocol_dir()
            .is_some_and(|dir| dir.ends_with("gamma"))
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        chosen.join("beta").join("arcform.yaml").is_file(),
        "beta was promoted into the chosen Protocols folder"
    );
    let gamma_dir = harness
        .state()
        .held_protocol_dir()
        .expect("gamma landed open");
    assert_eq!(
        gamma_dir.parent(),
        Some(chosen.as_path()),
        "gamma opened directly in the newly granted Protocols folder"
    );
    assert_eq!(harness.state().staged_protocol_dir(), None);
}

fn click_pos(harness: &mut Harness<'_, MeridianApp>, pos: egui::Pos2) {
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(pos));
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    harness.step();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    harness.step();
}

#[test]
fn protocols_folder_sheet_is_strictly_modal_and_ignores_welcome_hits() {
    let _clean = clean_first_launch();
    if !managed() {
        return;
    }

    let panel = LateProtocolsPanel::default();
    let app = MeridianApp::headless(Boot::empty(), Mode::Light)
        .running_with(Some(runner()))
        .asking_protocols_folder_by_panel_with(panel.raiser());

    let (mut harness, _frames) = build_harness(app, Some(panel.clone()));
    step_checked(&mut harness, Some(&panel), 2, "welcome screen ready");
    assert!(harness.state().front_door_is_live());

    let card_rect = harness
        .state()
        .front_door_card_rect(brightfield_shell::starts::PALMER_PENGUINS)
        .expect("Palmer Penguins dataset card is drawn on Welcome");
    let open_file_rect = harness
        .state()
        .front_door_open_file_rect()
        .expect("Open file button is drawn on Welcome");
    let new_protocol_rect = harness
        .state()
        .front_door_new_protocol_rect()
        .expect("New Protocol button is drawn on Welcome");

    // Clicking New Protocol raises the Protocols-folder Save sheet on the managed edition.
    click_pos(&mut harness, new_protocol_rect.center());
    step_checked(
        &mut harness,
        Some(&panel),
        2,
        "Protocols-folder sheet opened from New Protocol",
    );
    assert!(
        harness.state().protocols_folder_panel_active(),
        "Protocols-folder sheet must be active"
    );
    assert!(panel.has_unanswered_sheet());
    assert_eq!(panel.raised().len(), 1);
    assert!(
        harness
            .state()
            .menu_rows()
            .iter()
            .find(|row| row.longname == "open")
            .is_some_and(|row| row.missing.is_some()),
        "menu commands must report greyed under an active folder-grant sheet"
    );

    // While the sheet is open, clicks on the Welcome curated dataset card and Open file button,
    // as well as keyboard shortcuts, must be completely ignored and must not dismiss the sheet.
    click_pos(&mut harness, card_rect.center());
    click_pos(&mut harness, open_file_rect.center());
    harness.input_mut().events.push(egui::Event::Key {
        key: egui::Key::Space,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    harness.input_mut().events.push(egui::Event::Key {
        key: egui::Key::O,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    });
    step_checked(
        &mut harness,
        Some(&panel),
        2,
        "after outside pointer and keyboard hits while sheet is open",
    );

    assert!(
        harness.state().protocols_folder_panel_active(),
        "clicking outside on Welcome must not dismiss the Protocols-folder sheet"
    );
    assert!(
        panel.has_unanswered_sheet(),
        "the native Protocols-folder sheet must remain unanswered"
    );
    assert!(
        harness.state().front_door_is_live(),
        "clicking a curated dataset card behind the sheet must not open it"
    );
    assert_eq!(harness.state().held_protocol_dir(), None);
    assert_eq!(harness.state().staged_protocol_dir(), None);
    assert_eq!(
        harness.state().open_overlay(),
        None,
        "keyboard shortcuts behind the sheet must not open an overlay"
    );
    assert_eq!(
        harness.state().picker_asks(),
        0,
        "clicking Open file or pressing Cmd+O behind the sheet must not raise a file picker"
    );

    // Cancelling the sheet restores interactivity on the Welcome screen.
    panel.answer_last(None);
    step_checked(
        &mut harness,
        Some(&panel),
        2,
        "after cancelling Protocols-folder sheet",
    );
    assert!(!harness.state().protocols_folder_panel_active());
    assert!(harness.state().front_door_is_live());
    assert!(
        harness
            .state()
            .notifications()
            .iter()
            .any(|n| n.id == meridian_egui::NotificationId::new(NO_PROTOCOLS_FOLDER_BANNER)),
        "cancelling raises the No Protocols folder banner"
    );

    // Prove the card click helper genuinely activates the Welcome card once the sheet closes.
    let card_rect_after = harness
        .state()
        .front_door_card_rect(brightfield_shell::starts::PALMER_PENGUINS)
        .expect("Palmer Penguins dataset card is still drawn on Welcome");
    click_pos(&mut harness, card_rect_after.center());
    step_checked(
        &mut harness,
        Some(&panel),
        2,
        "after clicking Palmer Penguins card with no sheet open",
    );
    assert!(
        !harness.state().front_door_is_live(),
        "once the Protocols-folder sheet is dismissed, clicking the Welcome card must open the dataset"
    );
}
