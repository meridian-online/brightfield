//! End-to-end window tests for the production `convert_charset@1`
//! (`shape.columns.binary`) and `encrypt_column@1` (`shape.columns.hash_mask`)
//! operator forms, including palette discovery, compact charset selection,
//! local secrets key selection and explicit per-Protocol bindings, Edit step,
//! and real `arc run` execution.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use brightfield_shell::credentials_sheet::{AddSingleTarget, CredentialEditor, CredentialsAction};
use brightfield_shell::data_grid::{use_own_preview_gate_on_this_thread, GridCursor};
use brightfield_shell::design::Mode;
use brightfield_shell::open_queue::OpenRequest;
use brightfield_shell::operator_form::OperatorFormMode;
use brightfield_shell::operator_ui::encrypt_column::DEFAULT_KEY_ENV;
use brightfield_shell::protocol::OFFLINE_VAR;
use brightfield_shell::run::Runner;
use brightfield_shell::secrets::{CredentialsVault, MemorySecretStore, SecretStore};
use brightfield_shell::secrets_picker::{MANAGE_CREDENTIALS, NEW_SECRET};
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_shell::{protocols_dir, startup};
use zeroize::Zeroizing;

use crate::support::agent_protocol;
use crate::support::harness::{collect_text, press, runner};

const DESCRIBE_PATIENCE: Duration = Duration::from_secs(120);
const RUN_PATIENCE: Duration = Duration::from_secs(120);

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        agent_protocol::arc_stores();
        let root = std::env::temp_dir().join(format!("bf-op-col-forms-{}", std::process::id()));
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

    fn text_pos(&self, needle: &str) -> Option<egui::Pos2> {
        self.last_text
            .iter()
            .find(|(_, text)| text == needle)
            .map(|(pos, _)| *pos + egui::vec2(12.0, 6.0))
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.run(Vec::new());
        }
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
                "operator form did not open within {DESCRIBE_PATIENCE:?}; said={:?}",
                self.app.operation_said()
            );
            std::thread::sleep(Duration::from_millis(20));
            self.run(Vec::new());
        }
        self.settle();
    }

    fn wait_for_run(&mut self) {
        let start = Instant::now();
        while self.app.run_in_progress() || self.app.secret_work_pending() {
            assert!(
                start.elapsed() < RUN_PATIENCE,
                "protocol run did not finish within {RUN_PATIENCE:?}"
            );
            std::thread::sleep(Duration::from_millis(25));
            self.run(Vec::new());
        }
        self.settle();
    }

    fn cmd_s(&mut self) {
        self.run(vec![press(egui::Key::S, egui::Modifiers::COMMAND)]);
        self.settle();
    }
}

/// Locate the DuckDB database written by `arc run` for the Protocol in `dir`.
fn find_protocol_db(dir: &Path) -> PathBuf {
    let manifest = arc::spec::Manifest::load(dir).expect("manifest loads");
    let expected = manifest.db_path(dir).expect("manifest db_path");
    assert!(
        expected.is_file(),
        "expected DuckDB at {}",
        expected.display()
    );
    expected
}

#[test]
fn convert_charset_from_palette_validates_keeps_saves_and_runs_end_to_end() {
    let (_held, root) = isolate("convert_charset_e2e");
    let folder = root.join("data");
    std::fs::create_dir_all(&folder).expect("data dir");
    let csv = folder.join("notes.csv");
    std::fs::write(&csv, "id,note\n1,caf\u{00e9}\n2,hello\n").expect("notes.csv");

    let boot = Boot::data_file(&csv.to_string_lossy()).expect("open notes.csv");
    let mut win = Window::over(boot, &root.join("history"), runner(), None);
    // Focus column 1 ("note") in the grid.
    win.app.chart_doc_mut().grid_cursor = Some(GridCursor { row: 0, col: 1 });
    win.settle();

    // Open palette, search by alias "iconv", and confirm.
    win.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
    win.settle();
    assert_eq!(win.app.open_overlay(), Some("palette"));
    win.run(vec![egui::Event::Text("iconv".to_string())]);
    win.settle();
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.wait_for_operator_form();

    {
        let making = win
            .app
            .making_operator()
            .expect("convert_charset form open");
        assert_eq!(making.mode, OperatorFormMode::Create);
        assert_eq!(making.draft.op_ref, "convert_charset@1");
        assert_eq!(
            making
                .draft
                .with
                .get("input")
                .and_then(serde_json::Value::as_str),
            Some("notes")
        );
        assert_eq!(
            making
                .draft
                .with
                .get("column")
                .and_then(serde_json::Value::as_str),
            Some("note")
        );
        assert_eq!(
            making
                .draft
                .with
                .get("output")
                .and_then(serde_json::Value::as_str),
            Some("notes_charset")
        );
        assert!(
            making.can_keep(),
            "seeded convert_charset draft must pass live validation: {:?}",
            making.first_fault()
        );
    }

    // Large 38-item WHATWG charset enum must render as a compact drop-down, not
    // a 38-chip wall (tail encodings like iso-8859-16 are not painted inline).
    assert!(
        !win.last_text.iter().any(|(_, t)| t == "iso-8859-16"),
        "charset enum should use compact ComboBox rather than painting 38 chips inline"
    );

    // Setting output == input must be refused live by check_operator_with.
    {
        let making = win.app.making_operator_mut().expect("form open");
        making.draft.with.insert(
            "output".to_string(),
            serde_json::Value::String("notes".to_string()),
        );
        making.revalidate();
        assert!(!making.can_keep(), "output matching input must block Keep");
    }

    // Configure UTF-8 -> Windows-1252 transcoding into a new column `note_bytes`.
    {
        let making = win.app.making_operator_mut().expect("form open");
        making.draft.with.insert(
            "output".to_string(),
            serde_json::Value::String("notes_win1252".to_string()),
        );
        making.draft.with.insert(
            "as".to_string(),
            serde_json::Value::String("note_bytes".to_string()),
        );
        making.draft.with.insert(
            "to".to_string(),
            serde_json::Value::String("windows-1252".to_string()),
        );
        making.draft.with.insert(
            "on_error".to_string(),
            serde_json::Value::String("fail".to_string()),
        );
        making.revalidate();
        assert!(
            making.can_keep(),
            "configured convert_charset must pass: {:?}",
            making.first_fault()
        );
    }

    // Keep on Enter, save on Cmd+S, and verify arcform.yaml.
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.settle();
    assert!(win.app.making_operator().is_none());
    win.cmd_s();

    let manifest = std::fs::read_to_string(folder.join(arc::spec::MANIFEST_FILENAME))
        .expect("arcform.yaml written");
    assert!(
        manifest.contains("op: convert_charset@1"),
        "manifest must record convert_charset@1:\n{manifest}"
    );
    assert!(
        manifest.contains("to: windows-1252") && manifest.contains("as: note_bytes"),
        "manifest must record to and as:\n{manifest}"
    );

    // Run the Protocol end-to-end and verify DuckDB holds Windows-1252 bytes.
    let ctx = win.ctx.clone();
    win.app.run_protocol(&ctx);
    win.wait_for_run();

    let db = find_protocol_db(&folder);
    let conn = duckdb::Connection::open(&db).expect("open protocol duckdb");
    let mut stmt = conn
        .prepare("SELECT note_bytes FROM notes_win1252 ORDER BY id")
        .expect("query notes_win1252");
    let rows: Vec<Vec<u8>> = stmt
        .query_map([], |r| r.get::<_, Vec<u8>>(0))
        .expect("read rows")
        .map(|r| r.expect("row bytes"))
        .collect();
    assert_eq!(rows, vec![b"caf\xe9".to_vec(), b"hello".to_vec()]);
}

#[test]
fn encrypt_column_secret_picker_cancels_cleanly_saves_binding_and_runs_with_secrets_stdin() {
    let (_held, root) = isolate("encrypt_column_e2e");
    let folder = root.join("data");
    std::fs::create_dir_all(&folder).expect("data dir");
    let csv = folder.join("customers.csv");
    std::fs::write(&csv, "id,email\n1,alice@example.com\n2,bob@example.com\n")
        .expect("customers.csv");

    let secret_plaintext = "super-secret-pii-key-123456";
    let store: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    let index_path = root.join("config").join("credentials.json");
    let mut vault =
        CredentialsVault::load(index_path.clone(), Arc::clone(&store)).expect("credentials vault");
    let _other = vault
        .add_single(
            "Other Key",
            Some("OTHER_KEY".to_string()),
            "another-secret-value-0000",
        )
        .expect("add other");
    let pii_entry = vault
        .add_single(
            "PII Key",
            Some("PII_ENCRYPTION_KEY".to_string()),
            secret_plaintext,
        )
        .expect("add pii key");

    let boot = Boot::data_file(&csv.to_string_lossy()).expect("open customers.csv");
    let mut win = Window::over(boot, &root.join("history"), runner(), Some(vault));
    win.app.chart_doc_mut().grid_cursor = Some(GridCursor { row: 0, col: 1 });
    win.settle();

    // Open palette, search by RFC 5297 alias "AES-256-SIV", and confirm.
    win.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
    win.settle();
    win.run(vec![egui::Event::Text("AES-256-SIV".to_string())]);
    win.settle();
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.wait_for_operator_form();

    {
        let making = win.app.making_operator().expect("encrypt_column form open");
        assert_eq!(making.draft.op_ref, "encrypt_column@1");
        assert_eq!(
            making
                .draft
                .with
                .get("input")
                .and_then(serde_json::Value::as_str),
            Some("customers")
        );
        assert_eq!(
            making
                .draft
                .with
                .get("column")
                .and_then(serde_json::Value::as_str),
            Some("email")
        );
        assert_eq!(
            making
                .draft
                .with
                .get("output")
                .and_then(serde_json::Value::as_str),
            Some("customers_encrypted")
        );
        assert_eq!(
            making
                .draft
                .with
                .get("key_env")
                .and_then(serde_json::Value::as_str),
            Some(DEFAULT_KEY_ENV)
        );
        assert!(making.can_keep());
    }
    // `plaintext_type` stays hidden while mode is encrypt, while sibling `encoding`
    // and secret picker actions are rendered (proving absence is not viewport clipping).
    assert!(
        win.last_text.iter().any(|(_, t)| t == "encoding"),
        "encoding field must be rendered in encrypt mode"
    );
    assert!(
        !win.last_text.iter().any(|(_, t)| t == "plaintext_type"),
        "plaintext_type should stay hidden in encrypt mode"
    );
    assert!(win.text_pos(NEW_SECRET).is_some());
    assert!(win.text_pos(MANAGE_CREDENTIALS).is_some());

    // Click saved secret "PII Key (PII_ENCRYPTION_KEY)" -> adopts suggested_env and stages pick
    // without mutating credentials.json yet.
    let chip_pos = win
        .text_pos("PII Key (PII_ENCRYPTION_KEY)")
        .expect("saved secret chip rendered");
    win.click(chip_pos);

    {
        let making = win.app.making_operator().expect("form open");
        assert_eq!(
            making
                .draft
                .with
                .get("key_env")
                .and_then(serde_json::Value::as_str),
            Some("PII_ENCRYPTION_KEY")
        );
        assert_eq!(
            making
                .secret_picks
                .get("key_env")
                .map(|p| (p.env_var.as_str(), p.entry_id.as_str())),
            Some(("PII_ENCRYPTION_KEY", pii_entry.id.as_str()))
        );
    }
    assert!(
        win.last_text
            .iter()
            .any(|(_, t)| t.contains("Will bind to Keychain: PII Key on save")),
        "status should report pending binding: {:?}",
        win.last_text
    );
    assert!(
        win.app
            .credentials_vault()
            .bindings_for_protocol(&folder)
            .is_none(),
        "clicking a secret chip must not bind before Save"
    );

    // Esc cancels without mutating credentials.json or keeping any step.
    win.run(vec![press(egui::Key::Escape, egui::Modifiers::NONE)]);
    win.settle();
    assert!(win.app.making_operator().is_none());
    assert!(win.app.chart_doc().typed_steps().is_empty());
    assert!(
        win.app
            .credentials_vault()
            .bindings_for_protocol(&folder)
            .is_none(),
        "cancelling form must leave credentials.json unchanged"
    );

    // Reopen, pick PII Key, set hex encoding + output column `email_enc`, keep on Enter, then Cmd+S.
    let ctx = win.ctx.clone();
    assert!(win.app.start_operator("op-encrypt-column", &ctx));
    win.wait_for_operator_form();
    let chip_pos = win
        .text_pos("PII Key (PII_ENCRYPTION_KEY)")
        .expect("saved secret chip rendered");
    win.click(chip_pos);
    {
        let making = win.app.making_operator_mut().expect("form open");
        making.draft.with.insert(
            "as".to_string(),
            serde_json::Value::String("email_enc".to_string()),
        );
        making.draft.with.insert(
            "encoding".to_string(),
            serde_json::Value::String("hex".to_string()),
        );
        making.revalidate();
        assert!(making.can_keep());
    }

    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.settle();
    assert!(win.app.making_operator().is_none());
    assert_eq!(win.app.chart_doc().typed_steps().len(), 1);
    assert!(
        win.app
            .credentials_vault()
            .bindings_for_protocol(&folder)
            .is_none(),
        "keeping an unsaved step must not write credentials.json before Save"
    );

    win.cmd_s();

    let manifest = std::fs::read_to_string(folder.join(arc::spec::MANIFEST_FILENAME))
        .expect("arcform.yaml written");
    assert!(
        manifest.contains("op: encrypt_column@1")
            && manifest.contains("key_env: PII_ENCRYPTION_KEY")
            && manifest.contains("encoding: hex"),
        "manifest must record encrypt_column@1 with logical env var name:\n{manifest}"
    );
    assert!(
        !manifest.contains(secret_plaintext),
        "secret value must never appear in arcform.yaml"
    );

    // Explicit per-Protocol binding is now saved in credentials.json.
    let bindings = win
        .app
        .credentials_vault()
        .bindings_for_protocol(&folder)
        .expect("explicit Protocol binding persisted on Save");
    assert_eq!(
        bindings
            .get("PII_ENCRYPTION_KEY")
            .map(|b| b.entry_id.as_str()),
        Some(pii_entry.id.as_str())
    );
    let raw_index = std::fs::read_to_string(&index_path).expect("credentials.json on disk");
    assert!(
        !raw_index.contains(secret_plaintext),
        "secret value must never appear in credentials.json"
    );

    // Run end-to-end: bound secret resolves via --secrets-stdin without raising the missing-secrets sheet.
    let ctx = win.ctx.clone();
    win.app.run_protocol(&ctx);
    win.wait_for_run();
    assert!(
        win.app.secrets_run_sheet().is_none(),
        "already-bound secret should not raise Secrets for this run"
    );

    let db = find_protocol_db(&folder);
    let conn = duckdb::Connection::open(&db).expect("open protocol duckdb");
    let mut stmt = conn
        .prepare("SELECT email, email_enc FROM customers_encrypted ORDER BY id")
        .expect("query customers_encrypted");
    let rows: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .expect("read rows")
        .map(|r| r.expect("row"))
        .collect();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].0, "alice@example.com");
    assert_ne!(rows[0].1, "alice@example.com");
    assert!(
        rows[0].1.len() >= 32 && rows[0].1.chars().all(|c| c.is_ascii_hexdigit()),
        "expected hex AES-256-SIV ciphertext, got {:?}",
        rows[0].1
    );
    assert_ne!(rows[0].1, rows[1].1);
}

#[test]
fn encrypt_column_new_secret_opens_credentials_and_edit_step_rebinds_and_reveals_plaintext_type() {
    let (_held, root) = isolate("encrypt_column_edit_and_new_secret");
    let folder = root.join("data");
    std::fs::create_dir_all(&folder).expect("data dir");
    let csv = folder.join("customers.csv");
    std::fs::write(&csv, "id,email\n1,alice@example.com\n2,bob@example.com\n")
        .expect("customers.csv");

    let store: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    let index_path = root.join("config").join("credentials.json");
    let mut vault = CredentialsVault::load(index_path, Arc::clone(&store)).expect("vault");
    let key_a = vault
        .add_single(
            "Key A",
            Some("KEY_A".to_string()),
            "key-a-secret-value-123456",
        )
        .expect("add key A");
    let key_b = vault
        .add_single(
            "Key B",
            Some("KEY_B".to_string()),
            "key-b-secret-value-654321",
        )
        .expect("add key B");

    let boot = Boot::data_file(&csv.to_string_lossy()).expect("open customers.csv");
    let mut win = Window::over(boot, &root.join("history"), runner(), Some(vault));
    win.app.chart_doc_mut().grid_cursor = Some(GridCursor { row: 0, col: 1 });
    win.settle();

    let ctx = win.ctx.clone();
    assert!(win.app.start_operator("op-encrypt-column", &ctx));
    win.wait_for_operator_form();

    // Clicking "New secret…" opens the Credentials sheet while keeping the operator form open.
    let new_pos = win.text_pos(NEW_SECRET).expect("New secret button");
    win.click(new_pos);
    assert_eq!(win.app.open_overlay(), Some("credentials"));
    assert!(
        win.app.making_operator().is_some(),
        "opening Credentials sheet must leave operator form open behind it"
    );
    // Close Credentials sheet with Esc; operator form remains open.
    win.run(vec![press(egui::Key::Escape, egui::Modifiers::NONE)]);
    win.settle();
    assert_eq!(win.app.open_overlay(), None);
    assert!(win.app.making_operator().is_some());

    // Pick Key A, keep, and save.
    let key_a_pos = win.text_pos("Key A (KEY_A)").expect("Key A chip");
    win.click(key_a_pos);
    let step_name = win
        .app
        .making_operator()
        .expect("form open")
        .draft
        .step_name
        .clone();
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.settle();
    win.cmd_s();

    assert_eq!(
        win.app
            .credentials_vault()
            .bindings_for_protocol(&folder)
            .and_then(|b| b.get("KEY_A"))
            .map(|b| b.entry_id.as_str()),
        Some(key_a.id.as_str())
    );

    // Open Edit step on the saved encrypt_column step.
    let ctx = win.ctx.clone();
    assert!(
        win.app.start_edit_operator_step(&step_name, &ctx),
        "Edit step should open: {:?}",
        win.app.operation_said()
    );
    win.wait_for_operator_form();
    assert!(
        win.last_text
            .iter()
            .any(|(_, t)| t.contains("Bound to Keychain: Key A")),
        "Edit step must reflect existing Keychain binding: {:?}",
        win.last_text
    );

    // Switch mode to decrypt -> `plaintext_type` becomes visible; rebind KEY_A to Key B.
    {
        let making = win.app.making_operator_mut().expect("edit form open");
        assert_eq!(making.mode, OperatorFormMode::Edit);
        making.draft.with.insert(
            "mode".to_string(),
            serde_json::Value::String("decrypt".to_string()),
        );
        making.revalidate();
    }
    win.settle();
    assert!(
        win.last_text.iter().any(|(_, t)| t == "plaintext_type"),
        "switching mode to decrypt must reveal plaintext_type"
    );

    let key_b_pos = win.text_pos("Key B (KEY_B)").expect("Key B chip");
    win.click(key_b_pos);
    // Custom key_env ("KEY_A") is preserved and staged to rebind to Key B.
    assert_eq!(
        win.app
            .making_operator()
            .expect("edit form open")
            .draft
            .with
            .get("key_env")
            .and_then(serde_json::Value::as_str),
        Some("KEY_A")
    );
    win.cmd_s();

    assert!(win.app.making_operator().is_none());
    let manifest = std::fs::read_to_string(folder.join(arc::spec::MANIFEST_FILENAME))
        .expect("arcform.yaml readable");
    assert!(
        manifest.contains("mode: decrypt"),
        "Edit step save must write mode: decrypt:\n{manifest}"
    );
    assert_eq!(
        win.app
            .credentials_vault()
            .bindings_for_protocol(&folder)
            .and_then(|b| b.get("KEY_A"))
            .map(|b| b.entry_id.as_str()),
        Some(key_b.id.as_str()),
        "Edit step save must persist the updated explicit Keychain binding"
    );
}

#[test]
fn encrypt_column_rejects_literal_secret_in_key_env() {
    let (_held, root) = isolate("encrypt_column_invalid_key_env");
    let folder = root.join("data");
    std::fs::create_dir_all(&folder).expect("data dir");
    let csv = folder.join("customers.csv");
    std::fs::write(&csv, "id,email\n1,alice@example.com\n2,bob@example.com\n")
        .expect("customers.csv");

    let boot = Boot::data_file(&csv.to_string_lossy()).expect("open customers.csv");
    let mut win = Window::over(boot, &root.join("history"), runner(), None);
    win.app.chart_doc_mut().grid_cursor = Some(GridCursor { row: 0, col: 1 });
    win.settle();

    let ctx = win.ctx.clone();
    assert!(win.app.start_operator("op-encrypt-column", &ctx));
    win.wait_for_operator_form();

    {
        let making = win.app.making_operator_mut().expect("form open");
        making.draft.with.insert(
            "key_env".to_string(),
            serde_json::Value::String("sk-literal-secret-value".to_string()),
        );
        making.revalidate();
        assert!(
            !making.can_keep(),
            "literal secret string in key_env must be refused live"
        );
        assert!(!making.faults_for_path("key_env").is_empty());
    }
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.settle();
    assert!(
        win.app.making_operator().is_some(),
        "Enter on invalid key_env must keep form open"
    );
}

#[test]
fn encrypt_column_new_secret_does_not_bind_before_save_and_cancels_cleanly() {
    let (_held, root) = isolate("encrypt_column_new_secret_cancel");
    let folder = root.join("data");
    std::fs::create_dir_all(&folder).expect("data dir");
    let csv = folder.join("customers.csv");
    std::fs::write(&csv, "id,email\n1,alice@example.com\n2,bob@example.com\n")
        .expect("customers.csv");

    let store: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    let index_path = root.join("config").join("credentials.json");
    let vault = CredentialsVault::load(index_path, Arc::clone(&store)).expect("vault");

    let boot = Boot::data_file(&csv.to_string_lossy()).expect("open customers.csv");
    let mut win = Window::over(boot, &root.join("history"), runner(), Some(vault));
    win.app.chart_doc_mut().grid_cursor = Some(GridCursor { row: 0, col: 1 });
    win.settle();

    let ctx = win.ctx.clone();
    assert!(win.app.start_operator("op-encrypt-column", &ctx));
    win.wait_for_operator_form();

    // Click "New secret…" -> opens AddSingle targeting StageOperatorPick (not BindProtocol).
    let new_pos = win.text_pos(NEW_SECRET).expect("New secret button");
    win.click(new_pos);
    assert_eq!(win.app.open_overlay(), Some("credentials"));
    let target = match win.app.credentials_sheet().and_then(|s| s.editor.as_ref()) {
        Some(CredentialEditor::AddSingle { target, .. }) => target.clone(),
        other => panic!("expected AddSingle editor, got {other:?}"),
    };
    assert_eq!(
        target,
        AddSingleTarget::StageOperatorPick,
        "New secret from an unsaved operator form must target StageOperatorPick rather than BindProtocol"
    );

    // Submit the new secret with a user-edited suggested env var (PII_NEW_KEY).
    let ctx = win.ctx.clone();
    win.app.perform_credentials_action(
        &ctx,
        CredentialsAction::AddSingle {
            label: "Fresh PII Key".to_string(),
            suggested_env: Some("PII_NEW_KEY".to_string()),
            value: Zeroizing::new("fresh-secret-key-0123456789".to_string()),
            target: AddSingleTarget::StageOperatorPick,
        },
    );
    win.settle();
    let fresh_id = win
        .app
        .credentials_vault()
        .entries()
        .iter()
        .find(|e| e.label == "Fresh PII Key")
        .expect("Fresh PII Key saved")
        .id
        .clone();

    // Adding an unrelated single secret via Manage credentials / Saved credentials
    // (AddSingleTarget::None) while encrypt_column is open must leave the form untouched.
    let ctx = win.ctx.clone();
    win.app.perform_credentials_action(
        &ctx,
        CredentialsAction::AddSingle {
            label: "Unrelated API Key".to_string(),
            suggested_env: Some("UNRELATED_API_KEY".to_string()),
            value: Zeroizing::new("unrelated-secret-0123456789".to_string()),
            target: AddSingleTarget::None,
        },
    );
    win.settle();

    // Close Credentials sheet with Esc; operator form stays open with PII_NEW_KEY staged in memory,
    // while credentials.json has zero Protocol bindings yet.
    win.run(vec![press(egui::Key::Escape, egui::Modifiers::NONE)]);
    win.settle();
    assert_eq!(win.app.open_overlay(), None);
    assert!(
        win.app
            .credentials_vault()
            .bindings_for_protocol(&folder)
            .is_none(),
        "saving a new secret from New secret… must not write protocol_bindings before Save"
    );
    {
        let making = win.app.making_operator().expect("operator form still open");
        assert_eq!(
            making
                .draft
                .with
                .get("key_env")
                .and_then(serde_json::Value::as_str),
            Some("PII_NEW_KEY"),
            "open encrypt_column form should adopt the newly created secret's edited suggested_env"
        );
        assert_eq!(
            making
                .secret_picks
                .get("key_env")
                .map(|p| (p.env_var.as_str(), p.entry_id.as_str())),
            Some(("PII_NEW_KEY", fresh_id.as_str())),
            "unrelated AddSingleTarget::None secret must not overwrite the staged pick"
        );
    }

    // Cancel the operator form with Esc -> credentials.json still has no Protocol binding.
    win.run(vec![press(egui::Key::Escape, egui::Modifiers::NONE)]);
    win.settle();
    assert!(win.app.making_operator().is_none());
    assert!(
        win.app
            .credentials_vault()
            .bindings_for_protocol(&folder)
            .is_none(),
        "cancelling the operator form after New secret… must leave protocol_bindings empty"
    );
}

#[test]
fn staged_protocol_promotion_migrates_encrypt_column_secret_binding() {
    let (_held, root) = isolate("encrypt_column_staged_promotion");
    let target_protocols = root.join("protocols");
    let raw_dir = root.join("downloads");
    std::fs::create_dir_all(&raw_dir).expect("downloads dir");
    let csv = raw_dir.join("customers.csv");
    std::fs::write(&csv, "id,email\n1,alice@example.com\n2,bob@example.com\n")
        .expect("customers.csv");

    let store: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    let index_path = root.join("config").join("credentials.json");
    let mut vault = CredentialsVault::load(index_path.clone(), Arc::clone(&store)).expect("vault");
    let pii_entry = vault
        .add_single(
            "Staged PII Key",
            Some("STAGED_PII_KEY".to_string()),
            "staged-secret-key-0123456789",
        )
        .expect("add staged pii key");

    // Stage the own-files Protocol inside `protocols_dir::staging_root()` so
    // `staged_protocol_dir()` is active and `Cmd+S` exercises the real
    // `record_pending` -> `promote_staged_protocol` path.
    let staging_root = protocols_dir::staging_root();
    std::fs::create_dir_all(&staging_root).expect("staging root");
    std::env::set_var(protocols_dir::PROTOCOLS_DIR_VAR, &staging_root);

    let mut win = Window::over(Boot::empty(), &root.join("history"), runner(), Some(vault));
    win.app.open_queue().push(OpenRequest::Path(csv));
    win.settle();
    let staged_dir = win
        .app
        .staged_protocol_dir()
        .expect("Protocol created inside staging_root must be recognised as staged");
    let staged_canonical = staged_dir.canonicalize().expect("staged canonical");

    win.app.chart_doc_mut().grid_cursor = Some(GridCursor { row: 0, col: 1 });
    win.settle();

    let ctx = win.ctx.clone();
    assert!(win.app.start_operator("op-encrypt-column", &ctx));
    win.wait_for_operator_form();

    let chip_pos = win
        .text_pos("Staged PII Key (STAGED_PII_KEY)")
        .expect("saved secret chip rendered");
    win.click(chip_pos);

    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.settle();
    assert!(win.app.making_operator().is_none());

    // Point the granted Protocols folder at `target_protocols` so Cmd+S promotes
    // the staged Protocol out of `staging_root` into `target_protocols`.
    std::env::set_var(protocols_dir::PROTOCOLS_DIR_VAR, &target_protocols);
    win.cmd_s();

    let promoted_dir = target_protocols.join("customers");
    assert!(
        promoted_dir.join(arc::spec::MANIFEST_FILENAME).is_file(),
        "promoted Protocol manifest should exist at {}",
        promoted_dir.display()
    );
    assert!(
        win.app
            .credentials_vault()
            .bindings_for_protocol(&staged_dir)
            .is_none(),
        "temporary staging path must not retain orphaned secret bindings"
    );
    assert!(
        win.app
            .credentials_vault()
            .bindings_for_protocol(&staged_canonical)
            .is_none(),
        "canonical staging path must not retain orphaned secret bindings"
    );
    let promoted_bindings = win
        .app
        .credentials_vault()
        .bindings_for_protocol(&promoted_dir)
        .expect("promoted Protocol directory must carry migrated STAGED_PII_KEY binding");
    assert_eq!(
        promoted_bindings
            .get("STAGED_PII_KEY")
            .map(|b| b.entry_id.as_str()),
        Some(pii_entry.id.as_str())
    );

    // Reload credentials.json from disk to prove migration persisted.
    let reloaded = CredentialsVault::load(index_path, store).expect("reload vault");
    assert!(reloaded.bindings_for_protocol(&staged_canonical).is_none());
    assert_eq!(
        reloaded
            .bindings_for_protocol(&promoted_dir)
            .and_then(|b| b.get("STAGED_PII_KEY"))
            .map(|b| b.entry_id.as_str()),
        Some(pii_entry.id.as_str())
    );
}
