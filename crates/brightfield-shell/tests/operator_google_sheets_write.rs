//! End-to-end window tests for `google_sheets_write@1`: palette discovery,
//! defaults, shared Keychain secret picker, staging `New secret…` without
//! binding before Save, Save writing `credentials_env` rather than secret
//! values into `arcform.yaml`, Edit step rebinding, and post-Run Inspector
//! remote summary with Copy URI.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use brightfield_shell::credentials_sheet::{AddSingleTarget, CredentialEditor, CredentialsAction};
use brightfield_shell::data_grid::{use_own_preview_gate_on_this_thread, GridCursor};
use brightfield_shell::design::Mode;
use brightfield_shell::operator_form::OperatorFormMode;
use brightfield_shell::operator_ui::secret_env::GOOGLE_SHEETS_DEFAULT_CREDENTIALS_ENV;
use brightfield_shell::protocol::{SinkOutputTarget, COPY_URI, OFFLINE_VAR, REVEAL_IN_FINDER};
use brightfield_shell::run::Runner;
use brightfield_shell::secrets::{CredentialsVault, MemorySecretStore, SecretStore};
use brightfield_shell::secrets_picker::NEW_SECRET;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_shell::{protocols_dir, startup};
use zeroize::Zeroizing;

use crate::support::agent_protocol;
use crate::support::harness::{collect_text, press, runner};

const DESCRIBE_PATIENCE: Duration = Duration::from_secs(120);

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        agent_protocol::arc_stores();
        let root = std::env::temp_dir().join(format!("bf-op-gsheets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("scratch root");
        root
    })
}

static ENV_LOCK: Mutex<()> = Mutex::new(());

#[must_use = "the environment isolation guard must live for the whole test"]
fn isolate(test: &str) -> (MutexGuard<'static, ()>, PathBuf) {
    let held = ENV_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let root = scratch().join(test);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("config")).expect("config dir");
    std::fs::create_dir_all(root.join("protocols")).expect("protocols dir");
    std::fs::create_dir_all(root.join("history")).expect("history dir");
    std::env::set_var(startup::CONFIG_DIR_VAR, root.join("config"));
    std::env::set_var(protocols_dir::PROTOCOLS_DIR_VAR, root.join("protocols"));
    std::env::remove_var(OFFLINE_VAR);
    (held, root)
}

struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    time: f64,
    last_text: Vec<(egui::Pos2, String)>,
}

impl Window {
    fn over(boot: Boot, history: &Path, runner: Runner, vault: Option<CredentialsVault>) -> Self {
        use_own_preview_gate_on_this_thread();
        let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
            .running_with(Some(runner))
            .keeping_history(Some(brightfield_protocol::HistoryStore::At(
                history.to_path_buf(),
            )));
        if let Some(v) = vault {
            app = app.with_credentials_vault(v);
        }
        let mut win = Self {
            app,
            ctx: egui::Context::default(),
            time: 0.0,
            last_text: Vec::new(),
        };
        win.settle();
        win
    }

    fn run(&mut self, events: Vec<egui::Event>) {
        self.time += 1.0;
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
            time: Some(self.time),
            modifiers,
            events,
            ..Default::default()
        };
        let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        let mut texts = Vec::new();
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut texts);
        }
        self.last_text = texts;
    }

    fn settle(&mut self) {
        for _ in 0..8 {
            self.run(Vec::new());
        }
    }

    fn text_pos(&self, needle: &str) -> Option<egui::Pos2> {
        self.last_text
            .iter()
            .find(|(_, text)| text == needle)
            .map(|(pos, _)| *pos + egui::vec2(12.0, 6.0))
    }

    fn click(&mut self, at: egui::Pos2) {
        let btn = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        self.run(vec![egui::Event::PointerMoved(at), btn(true), btn(false)]);
        self.settle();
    }

    fn wait_for_operator_form(&mut self) {
        let start = Instant::now();
        while self.app.making_operator().is_none() {
            assert!(
                start.elapsed() < DESCRIBE_PATIENCE,
                "timed out waiting for operator form; said={:?}",
                self.app.operation_said()
            );
            std::thread::sleep(Duration::from_millis(20));
            self.run(Vec::new());
        }
        self.settle();
    }

    fn cmd_s(&mut self) {
        self.run(vec![press(egui::Key::S, egui::Modifiers::COMMAND)]);
        let start = Instant::now();
        while self.app.making_operator().is_some() {
            assert!(
                start.elapsed() < DESCRIBE_PATIENCE,
                "timed out waiting for operator save; said={:?}",
                self.app.operation_said()
            );
            std::thread::sleep(Duration::from_millis(20));
            self.run(Vec::new());
        }
        self.settle();
    }

    fn show_inspector(&mut self) {
        if !self.last_text.iter().any(|(_, t)| t == "Columns")
            && !self.last_text.iter().any(|(_, t)| t == "STEP")
        {
            self.app.open_queue().ask_verb("toggle-inspector-rail");
            self.settle();
        }
        if self.last_text.iter().any(|(_, t)| t == "Columns") {
            if let Some(pos) = self.text_pos("Inspector") {
                self.click(pos);
            }
        }
    }
}

#[test]
fn google_sheets_write_palette_secret_picker_save_edit_and_remote_summary() {
    let (_held, root) = isolate("google_sheets_write_e2e");
    let folder = root.join("sales");
    std::fs::create_dir_all(&folder).expect("data dir");
    let csv = folder.join("orders.csv");
    std::fs::write(&csv, "id,amount\n1,10\n2,20\n").expect("orders.csv");

    let store: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    let index_path = root.join("config").join("credentials.json");
    let mut vault = CredentialsVault::load(index_path.clone(), Arc::clone(&store)).expect("vault");
    let secret_plaintext = r#"{"type":"service_account","private_key":"test-only-key"}"#;
    let sa_entry = vault
        .add_single(
            "Team Sheets SA",
            Some(GOOGLE_SHEETS_DEFAULT_CREDENTIALS_ENV.to_string()),
            secret_plaintext,
        )
        .expect("add Team Sheets SA");
    let alt_entry = vault
        .add_single(
            "Alt Sheets Token",
            Some("ALT_SHEETS_KEY".to_string()),
            "ya29.test-alt-token",
        )
        .expect("add Alt Sheets Token");

    let boot = Boot::data_file(&csv.to_string_lossy()).expect("open orders.csv");
    let mut win = Window::over(boot, &root.join("history"), runner(), Some(vault));
    win.app.chart_doc_mut().grid_cursor = Some(GridCursor { row: 0, col: 0 });
    win.settle();

    // Start from command palette.
    win.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
    assert_eq!(win.app.open_overlay(), Some("palette"));
    win.settle();
    win.run(vec![egui::Event::Text("Google Sheets".to_string())]);
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.wait_for_operator_form();

    {
        let making = win.app.making_operator().expect("form open");
        assert_eq!(making.draft.op_name, "google_sheets_write");
        assert_eq!(making.draft.op_ref, "google_sheets_write@1");
        assert_eq!(
            making
                .draft
                .with
                .get("input")
                .and_then(serde_json::Value::as_str),
            Some("orders")
        );
        assert_eq!(
            making
                .draft
                .with
                .get("sheet")
                .and_then(serde_json::Value::as_str),
            Some("orders")
        );
        assert_eq!(
            making
                .draft
                .with
                .get("credentials_env")
                .and_then(serde_json::Value::as_str),
            Some(GOOGLE_SHEETS_DEFAULT_CREDENTIALS_ENV)
        );
        assert!(!making.draft.with.contains_key("spreadsheet"));
        assert_eq!(making.draft.step_name, "publish_orders_sheet");
    }

    // Enter is refused while `spreadsheet` is missing.
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.settle();
    assert!(
        win.app.making_operator().is_some(),
        "Keep must not accept missing spreadsheet"
    );

    // Pick saved Keychain credential and supply spreadsheet URL.
    let chip = win
        .text_pos("Team Sheets SA (GOOGLE_SHEETS_KEY)")
        .expect("Team Sheets SA chip drawn");
    win.click(chip);
    let spreadsheet_url =
        "https://docs.google.com/spreadsheets/d/1AbCdEfGhIjKlMnOpQrStUvWxYz/edit#gid=0";
    {
        let making = win.app.making_operator_mut().expect("form open");
        making.draft.with.insert(
            "spreadsheet".to_string(),
            serde_json::json!(spreadsheet_url),
        );
        making.revalidate();
    }
    win.settle();

    // Keep stages the step in memory; credentials.json stays untouched until Save.
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.settle();
    assert!(win.app.making_operator().is_none());
    assert!(
        win.app
            .credentials_vault()
            .bindings_for_protocol(&folder)
            .is_none(),
        "keeping must not persist credentials.json before Save"
    );

    win.cmd_s();

    let manifest = std::fs::read_to_string(folder.join(arc::spec::MANIFEST_FILENAME))
        .expect("arcform.yaml written");
    assert!(
        manifest.contains("op: google_sheets_write@1")
            && manifest.contains("credentials_env: GOOGLE_SHEETS_KEY")
            && manifest.contains("sheet: orders"),
        "manifest must record google_sheets_write@1:\n{manifest}"
    );
    assert!(
        !manifest.contains(secret_plaintext),
        "secret plaintext must never appear in arcform.yaml"
    );
    let bindings = win
        .app
        .credentials_vault()
        .bindings_for_protocol(&folder)
        .expect("explicit Protocol binding persisted on Save");
    assert_eq!(
        bindings
            .get(GOOGLE_SHEETS_DEFAULT_CREDENTIALS_ENV)
            .map(|b| b.entry_id.as_str()),
        Some(sa_entry.id.as_str())
    );
    let raw_index = std::fs::read_to_string(&index_path).expect("credentials.json");
    assert!(!raw_index.contains(secret_plaintext));

    // Edit step in place: reflects existing binding, updates sheet and rebinds secret.
    let ctx = win.ctx.clone();
    assert!(
        win.app
            .start_edit_operator_step("publish_orders_sheet", &ctx),
        "Edit step should open: {:?}",
        win.app.operation_said()
    );
    win.wait_for_operator_form();
    assert!(
        win.last_text
            .iter()
            .any(|(_, t)| t.contains("Bound to Keychain: Team Sheets SA")),
        "Edit step must show existing binding: {:?}",
        win.last_text
    );
    {
        let making = win.app.making_operator_mut().expect("edit form open");
        assert_eq!(making.mode, OperatorFormMode::Edit);
        making
            .draft
            .with
            .insert("sheet".to_string(), serde_json::json!("Summary"));
        making.revalidate();
    }
    win.settle();
    let alt_chip = win
        .text_pos("Alt Sheets Token (ALT_SHEETS_KEY)")
        .expect("Alt Sheets Token chip drawn");
    win.click(alt_chip);
    win.cmd_s();

    let updated = std::fs::read_to_string(folder.join(arc::spec::MANIFEST_FILENAME))
        .expect("updated manifest");
    assert!(
        updated.contains("sheet: Summary") && updated.contains("credentials_env: ALT_SHEETS_KEY"),
        "updated manifest must reflect edited sheet and env var:\n{updated}"
    );
    let rebound = win
        .app
        .credentials_vault()
        .bindings_for_protocol(&folder)
        .expect("rebound Protocol credentials");
    assert_eq!(
        rebound.get("ALT_SHEETS_KEY").map(|b| b.entry_id.as_str()),
        Some(alt_entry.id.as_str())
    );

    // Post-Run Inspector summary for a recorded google_sheets_write remote asset
    // shows the remote URL and Copy URI (not Reveal in Finder).
    let remote_uri =
        "https://docs.google.com/spreadsheets/d/1AbCdEfGhIjKlMnOpQrStUvWxYz/edit#Summary";
    let contract_json = format!(
        r#"{{
  "contract_version": "b5/1",
  "run": {{
    "run_id": "run-gsheets-1",
    "attempt_id": "run-gsheets-1",
    "protocol": {{ "name": "sales" }},
    "started_at": "2026-12-26T00:00:00Z",
    "finished_at": "2026-12-26T00:00:01Z",
    "outcome": "success"
  }},
  "steps": [
    {{
      "name": "publish_orders_sheet",
      "kind": "op",
      "description": "Publish orders to Google Sheets",
      "op_ref": {{ "name": "google_sheets_write", "version_resolved": "1.0.0" }},
      "status": {{ "state": "success" }}
    }}
  ],
  "assets": [
    {{
      "id": "remote:{remote_uri}",
      "kind": "remote",
      "name": "{remote_uri}",
      "path": null,
      "bytes": null,
      "row_count": null,
      "content_hash": null,
      "produced_by": "publish_orders_sheet",
      "consumed_by": []
    }}
  ]
}}"#
    );
    let inputs = brightfield_shell::protocol::load_contract_str(contract_json.as_bytes())
        .expect("remote contract loads");
    let remote_boot = Boot::protocol(inputs, brightfield_protocol::layout::Flow::Vertical, None);
    let mut remote_win = Window::over(remote_boot, &root.join("history"), runner(), None);
    remote_win
        .app
        .protocol_model_mut()
        .select_step("publish_orders_sheet".to_string());
    remote_win.settle();
    remote_win.show_inspector();

    let summary = remote_win
        .app
        .inspected_sink_output()
        .expect("remote post-Run summary")
        .clone();
    assert_eq!(summary.step, "publish_orders_sheet");
    assert_eq!(
        summary.target,
        SinkOutputTarget::Remote {
            uri: remote_uri.to_string(),
        }
    );
    assert!(remote_win.text_pos(COPY_URI).is_some());
    assert!(remote_win.text_pos(REVEAL_IN_FINDER).is_none());
    let copy_pos = remote_win.text_pos(COPY_URI).expect("Copy URI button");
    remote_win.click(copy_pos);
    assert_eq!(remote_win.app.last_copied_uri(), Some(remote_uri));
}

#[test]
fn google_sheets_write_new_secret_does_not_bind_before_save_and_cancels_cleanly() {
    let (_held, root) = isolate("google_sheets_write_new_secret_cancel");
    let folder = root.join("sales");
    std::fs::create_dir_all(&folder).expect("data dir");
    let csv = folder.join("orders.csv");
    std::fs::write(&csv, "id,amount\n1,10\n2,20\n").expect("orders.csv");

    let store: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    let index_path = root.join("config").join("credentials.json");
    let vault = CredentialsVault::load(index_path, Arc::clone(&store)).expect("vault");

    let boot = Boot::data_file(&csv.to_string_lossy()).expect("open orders.csv");
    let mut win = Window::over(boot, &root.join("history"), runner(), Some(vault));
    win.app.chart_doc_mut().grid_cursor = Some(GridCursor { row: 0, col: 0 });
    win.settle();

    let ctx = win.ctx.clone();
    assert!(win.app.start_operator("op-google-sheets-write", &ctx));
    win.wait_for_operator_form();

    let new_pos = win.text_pos(NEW_SECRET).expect("New secret button");
    win.click(new_pos);
    assert_eq!(win.app.open_overlay(), Some("credentials"));
    let target = match win.app.credentials_sheet().and_then(|s| s.editor.as_ref()) {
        Some(CredentialEditor::AddSingle { target, .. }) => target.clone(),
        other => panic!("expected AddSingle editor, got {other:?}"),
    };
    assert_eq!(target, AddSingleTarget::StageOperatorPick);

    let ctx = win.ctx.clone();
    win.app.perform_credentials_action(
        &ctx,
        CredentialsAction::AddSingle {
            label: "Fresh Sheets Key".to_string(),
            suggested_env: Some("FRESH_SHEETS_KEY".to_string()),
            value: Zeroizing::new("fresh-google-sa-key".to_string()),
            target: AddSingleTarget::StageOperatorPick,
        },
    );
    win.settle();

    // Close Credentials sheet; form has FRESH_SHEETS_KEY staged in memory,
    // while credentials.json has zero Protocol bindings.
    win.run(vec![press(egui::Key::Escape, egui::Modifiers::NONE)]);
    win.settle();
    assert_eq!(win.app.open_overlay(), None);
    {
        let making = win.app.making_operator().expect("form remains open");
        assert_eq!(
            making
                .draft
                .with
                .get("credentials_env")
                .and_then(serde_json::Value::as_str),
            Some("FRESH_SHEETS_KEY")
        );
        assert!(making.secret_picks.contains_key("credentials_env"));
    }
    assert!(
        win.app
            .credentials_vault()
            .bindings_for_protocol(&folder)
            .is_none(),
        "staging a new secret must not bind before Save"
    );

    // Cancel the operator form with Esc; credentials.json stays unbound.
    win.run(vec![press(egui::Key::Escape, egui::Modifiers::NONE)]);
    win.settle();
    assert!(win.app.making_operator().is_none());
    assert!(win
        .app
        .credentials_vault()
        .bindings_for_protocol(&folder)
        .is_none());
}
