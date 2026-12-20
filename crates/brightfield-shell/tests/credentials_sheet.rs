//! End-to-end tests for the Credentials sheet UI, entry points, and Share dialog secret notice.
//!
//! All tests inject [`MemorySecretStore`] via [`MeridianApp::with_credentials_vault`] so zero
//! real macOS Keychain items are ever read or written.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use brightfield_shell::credentials_sheet::{
    AddSingleTarget, CredentialsAction, PREFERENCES_MANAGE_LABEL, TITLE,
};
use brightfield_shell::design::Mode;
use brightfield_shell::secrets::{
    CredentialUpdate, CredentialsVault, GroupTemplate, MemorySecretStore,
};
use brightfield_shell::share_dialog::KEYCHAIN_SECRET_DETAIL;
use brightfield_shell::share_protocol::{self, Credential};
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp, OPEN_CREDENTIALS, SHARE_PROTOCOL};
use zeroize::Zeroizing;

use crate::support::harness::{press, runner};
use crate::support::scenes;

/// A fresh scratch folder inside `scenes::scratch()` for one test.
fn fixture_dir(stem: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let dir = scenes::scratch().join("input").join(format!(
        "credentials-sheet-{stem}-{}-{nanos}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create fixture dir");
    dir
}

fn write_file(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent dirs");
    }
    std::fs::write(path, bytes).expect("write fixture file");
}

struct TestWindow {
    ctx: egui::Context,
    app: MeridianApp,
    frame_text: Vec<String>,
    frame_rects: Vec<(egui::Rect, String)>,
}

impl TestWindow {
    fn open(
        vault: CredentialsVault,
        protocol_dir: Option<&Path>,
        exports: Option<PathBuf>,
    ) -> Self {
        let mut app =
            MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
                .running_with(Some(runner()))
                .with_credentials_vault(vault)
                .keeping_history(Some(brightfield_protocol::HistoryStore::At(
                    scenes::scratch().join("versions"),
                )));
        if let Some(exports_dir) = exports {
            app = app.exporting_files_to(exports_dir);
        }
        let mut win = Self {
            ctx: egui::Context::default(),
            app,
            frame_text: Vec::new(),
            frame_rects: Vec::new(),
        };
        win.frame();
        if let Some(dir) = protocol_dir {
            brightfield_shell::trust::Store::current()
                .trust(dir)
                .expect("trust fixture protocol");
            win.app
                .open_queue()
                .push(brightfield_shell::open_queue::OpenRequest::Path(
                    dir.to_path_buf(),
                ));
            for _ in 0..8 {
                win.frame();
                if win.app.held_protocol_dir().is_some() {
                    break;
                }
            }
            win.frame();
        }
        win
    }

    fn frame(&mut self) {
        self.frame_with(Vec::new());
    }

    fn frame_with(&mut self, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 820.0),
            )),
            events,
            ..Default::default()
        };
        let out = self.ctx.run_ui(raw, |ui| {
            self.app.draw(ui);
        });
        let mut texts = Vec::new();
        let mut rects = Vec::new();
        for clipped in &out.shapes {
            collect_shape_text(&clipped.shape, &mut texts, &mut rects);
        }
        self.frame_text = texts;
        self.frame_rects = rects;
    }

    fn shows(&self, needle: &str) -> bool {
        self.frame_text.iter().any(|t| t.contains(needle))
    }

    fn click(&mut self, pos: egui::Pos2) {
        self.frame_with(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        self.frame();
    }

    fn escape(&mut self) {
        self.frame_with(vec![press(egui::Key::Escape, egui::Modifiers::NONE)]);
        self.frame();
    }

    /// Find the drawn rect of `exact` that appears closest below `heading`.
    fn rect_below(&self, heading: &str, exact: &str) -> egui::Rect {
        let heading_rect = self
            .frame_rects
            .iter()
            .find(|(_, text)| text == heading)
            .map(|(rect, _)| *rect)
            .unwrap_or_else(|| panic!("expected heading {heading:?}; drew: {:?}", self.frame_text));
        self.frame_rects
            .iter()
            .filter(|(rect, text)| text == exact && rect.top() >= heading_rect.top() - 2.0)
            .min_by(|(a, _), (b, _)| a.top().total_cmp(&b.top()))
            .map(|(rect, _)| *rect)
            .unwrap_or_else(|| {
                panic!(
                    "expected label {exact:?} below {heading:?}; drew: {:?}",
                    self.frame_text
                )
            })
    }
}

fn collect_shape_text(
    shape: &egui::epaint::Shape,
    texts: &mut Vec<String>,
    rects: &mut Vec<(egui::Rect, String)>,
) {
    match shape {
        egui::epaint::Shape::Text(text) => {
            let s = text.galley.text().to_string();
            let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
            rects.push((rect, s.clone()));
            texts.push(s);
        }
        egui::epaint::Shape::Vec(list) => {
            for item in list {
                collect_shape_text(item, texts, rects);
            }
        }
        _ => {}
    }
}

fn make_secrets_protocol(dir: &Path) {
    write_file(
        &dir.join("models/01_fetch.sql"),
        b"CREATE OR REPLACE TABLE fetched AS SELECT 1 AS id;\n",
    );
    write_file(
        &dir.join("models/02_summarise.sql"),
        b"CREATE OR REPLACE TABLE summary AS SELECT id FROM fetched;\n",
    );
    write_file(&dir.join(".env"), b"LOCAL_TOKEN=from-dotenv-value\n");
    let manifest = "\
name: secret_flow
engine: duckdb
dotenv:
  - .env
secrets:
  openai:
    type: ai
    provider: openai
    env:
      api_key: OPENAI_API_KEY
  private_lake:
    type: s3
    region: us-west-2
    env:
      key_id: LAKE_KEY_ID
      secret: LAKE_SECRET
steps:
  - name: fetch
    sql: models/01_fetch.sql
    secrets:
      - private_lake
  - name: summarise
    sql: models/02_summarise.sql
    secrets:
      - openai
  - name: push_note
    command: echo ok
    secrets:
      - LOCAL_TOKEN
";
    write_file(&dir.join(arc::spec::MANIFEST_FILENAME), manifest.as_bytes());
}

#[test]
fn credentials_sheet_opens_from_all_entry_points() {
    let dir = fixture_dir("entry-points");
    let store = Arc::new(MemorySecretStore::new());
    let index_path = dir.join("credentials.json");
    let mut vault = CredentialsVault::load(index_path, Arc::clone(&store) as _).expect("vault");
    vault
        .add_single(
            "OpenAI personal",
            Some("OPENAI_API_KEY".into()),
            "sk-demo-12345",
        )
        .expect("seed entry");

    let mut win = TestWindow::open(vault, None, None);

    // 1. Preferences (`Cmd+,`) shows saved credential count and Manage… opens Credentials sheet.
    win.app.open_preferences();
    win.frame();
    win.frame();
    assert_eq!(win.app.open_overlay(), Some("preferences"));
    assert!(
        win.shows(TITLE) && win.shows("1 saved credential") && win.shows(PREFERENCES_MANAGE_LABEL),
        "Preferences must show Credentials count and Manage…; drew: {:?}",
        win.frame_text
    );
    let manage_rect = win.rect_below(TITLE, PREFERENCES_MANAGE_LABEL);
    win.click(manage_rect.center());
    assert_eq!(
        win.app.open_overlay(),
        Some("credentials"),
        "Clicking Preferences Credentials Manage… must open Credentials sheet"
    );
    win.escape();
    assert_eq!(win.app.open_overlay(), None);

    // 2. Command palette verb `open-credentials`.
    win.app.open_queue().ask_verb(OPEN_CREDENTIALS);
    win.frame();
    assert_eq!(
        win.app.open_overlay(),
        Some("credentials"),
        "Command palette verb open-credentials must open Credentials sheet"
    );
    win.escape();
    assert_eq!(win.app.open_overlay(), None);

    // 3. macOS App menu via `OpenQueue::ask_credentials()`.
    win.app.open_queue().ask_credentials();
    win.frame();
    assert_eq!(
        win.app.open_overlay(),
        Some("credentials"),
        "OpenQueue::ask_credentials() must open Credentials sheet"
    );
    win.escape();
    assert_eq!(win.app.open_overlay(), None);

    // 4. Programmatic sheet entry hooks (plain open and Add-secret pre-seeded open).
    win.app.open_credentials(&win.ctx);
    win.frame();
    assert_eq!(win.app.open_overlay(), Some("credentials"));
    win.escape();
    assert_eq!(win.app.open_overlay(), None);

    win.app
        .open_credentials_adding_single(&win.ctx, Some("OPENAI_API_KEY".into()));
    win.frame();
    assert_eq!(win.app.open_overlay(), Some("credentials"));
    assert!(
        win.shows("Add secret"),
        "open_credentials_adding_single must open Add secret form; drew: {:?}",
        win.frame_text
    );
    win.escape();
    assert_eq!(win.app.open_overlay(), None);

    // Opening the sheet across all entry points never read any secret values from Keychain.
    assert_eq!(
        store.get_count(),
        0,
        "opening Credentials sheet must never read secret values from Keychain"
    );
}

#[test]
fn credentials_sheet_manages_single_and_grouped_entries_and_explicit_bindings() {
    let root = fixture_dir("manage-and-bind");
    let proto_dir = root.join("proto");
    make_secrets_protocol(&proto_dir);
    let yaml_path = proto_dir.join(arc::spec::MANIFEST_FILENAME);
    let yaml_before = std::fs::read(&yaml_path).expect("read yaml before");

    let store = Arc::new(MemorySecretStore::new());
    let index_path = root.join("credentials.json");
    let vault = CredentialsVault::load(index_path.clone(), Arc::clone(&store) as _).expect("vault");

    let mut win = TestWindow::open(vault, Some(&proto_dir), None);
    win.app.open_credentials(&win.ctx);
    win.frame();
    win.frame();

    assert_eq!(win.app.open_overlay(), Some("credentials"));
    assert_eq!(
        store.get_count(),
        0,
        "opening sheet over secret-bearing Protocol must make zero SecretStore::get calls"
    );
    assert!(
        win.shows("This Protocol")
            && win.shows("Saved credentials")
            && win.shows("OPENAI_API_KEY")
            && win.shows("LAKE_KEY_ID")
            && win.shows("LAKE_SECRET")
            && win.shows("LOCAL_TOKEN")
            && win.shows(".env")
            && win.shows("Missing"),
        "sheet must show This Protocol declared secrets with statuses; drew: {:?}",
        win.frame_text
    );

    // 1. Add a single secret and an S3/R2 grouped credential set.
    let secret_val = "sk-live-openai-secret-987654321";
    win.app.perform_credentials_action(
        &win.ctx,
        CredentialsAction::AddSingle {
            label: "OpenAI personal".into(),
            suggested_env: Some("OPENAI_API_KEY".into()),
            value: Zeroizing::new(secret_val.into()),
            target: AddSingleTarget::None,
        },
    );
    let mut group_slots = BTreeMap::new();
    group_slots.insert("key_id".into(), Zeroizing::new("AKIA-TEST-KEY-ID".into()));
    group_slots.insert(
        "secret".into(),
        Zeroizing::new("r2-super-secret-value-555".into()),
    );
    win.app.perform_credentials_action(
        &win.ctx,
        CredentialsAction::AddGroup {
            label: "Work R2".into(),
            template: GroupTemplate::S3R2,
            slot_values: group_slots,
        },
    );
    win.frame();

    // Values are masked / never drawn in the list, and credentials.json holds zero secret values.
    assert!(
        win.shows("OpenAI personal") && win.shows("Work R2") && win.shows("S3 / R2"),
        "saved credentials list must show newly created entries; drew: {:?}",
        win.frame_text
    );
    assert!(
        !win.shows(secret_val) && !win.shows("r2-super-secret-value-555"),
        "secret values must never be drawn in the credential list"
    );
    let index_json = std::fs::read_to_string(&index_path).expect("read credentials.json");
    assert!(!index_json.contains(secret_val));
    assert!(!index_json.contains("r2-super-secret-value-555"));
    assert!(!index_json.contains("AKIA-TEST-KEY-ID"));

    let openai_id = win
        .app
        .credentials_vault()
        .entries()
        .iter()
        .find(|e| e.label == "OpenAI personal")
        .expect("OpenAI entry")
        .id
        .clone();
    let r2_id = win
        .app
        .credentials_vault()
        .entries()
        .iter()
        .find(|e| e.label == "Work R2")
        .expect("Work R2 entry")
        .id
        .clone();

    // 2. Explicit bindings: before binding, status is still Missing (never matched by name alone).
    assert!(
        !win.shows("Keychain: OpenAI personal"),
        "unbound credential must not show as bound by env-var match alone"
    );
    win.app.perform_credentials_action(
        &win.ctx,
        CredentialsAction::BindProtocolVar {
            protocol_dir: proto_dir.clone(),
            env_var: "OPENAI_API_KEY".into(),
            entry_id: openai_id.clone(),
            slot: None,
        },
    );
    win.app.perform_credentials_action(
        &win.ctx,
        CredentialsAction::BindProtocolVar {
            protocol_dir: proto_dir.clone(),
            env_var: "LAKE_SECRET".into(),
            entry_id: r2_id.clone(),
            slot: Some("secret".into()),
        },
    );
    win.frame();
    assert!(
        win.shows("Keychain: OpenAI personal") && win.shows("Keychain: Work R2 (secret)"),
        "bound variables must display Keychain status; drew: {:?}",
        win.frame_text
    );

    // 3. Unbind LAKE_SECRET and verify it returns to Missing.
    win.app.perform_credentials_action(
        &win.ctx,
        CredentialsAction::UnbindProtocolVar {
            protocol_dir: proto_dir.clone(),
            env_var: "LAKE_SECRET".into(),
        },
    );
    win.frame();
    assert!(
        !win.shows("Keychain: Work R2 (secret)"),
        "unbound variable must no longer display Keychain status"
    );

    // 4. Edit + explicit Reveal toggle: opening Edit makes zero get() calls; Reveal calls get() once.
    let openai_entry = win
        .app
        .credentials_vault()
        .entry(&openai_id)
        .expect("entry")
        .clone();
    win.app
        .credentials_sheet_mut()
        .expect("sheet")
        .begin_edit(&openai_entry);
    win.frame();
    assert_eq!(
        store.get_count(),
        0,
        "opening Edit must keep value masked and perform zero Keychain reads"
    );
    assert!(
        !win.shows(secret_val),
        "Edit form must mask the secret value by default"
    );
    win.app.perform_credentials_action(
        &win.ctx,
        CredentialsAction::RevealSecret {
            entry_id: openai_id.clone(),
            slot: None,
        },
    );
    win.frame();
    assert_eq!(
        store.get_count(),
        1,
        "explicit Reveal must read the stored value once from SecretStore"
    );
    assert!(
        win.shows(secret_val),
        "revealed secret must be visible in the edit field; drew: {:?}",
        win.frame_text
    );

    // Update label via Update action.
    win.app.perform_credentials_action(
        &win.ctx,
        CredentialsAction::Update {
            entry_id: openai_id.clone(),
            update: CredentialUpdate {
                label: Some("OpenAI work".into()),
                ..CredentialUpdate::default()
            },
        },
    );
    win.frame();
    assert!(
        win.shows("Keychain: OpenAI work"),
        "renaming/updating entry must preserve existing Protocol binding; drew: {:?}",
        win.frame_text
    );

    // 5. Delete confirmation when bound: first RequestDelete arms inline confirmation without deleting.
    win.app.perform_credentials_action(
        &win.ctx,
        CredentialsAction::RequestDelete {
            entry_id: openai_id.clone(),
        },
    );
    win.frame();
    assert!(
        win.app.credentials_vault().entry(&openai_id).is_some(),
        "bound entry must not delete without confirmation"
    );
    assert!(
        win.shows("Delete anyway"),
        "deleting a bound entry must show inline confirmation; drew: {:?}",
        win.frame_text
    );

    // Confirming deletion deletes the entry and cleans up its dangling binding.
    win.app.perform_credentials_action(
        &win.ctx,
        CredentialsAction::ConfirmDelete {
            entry_id: openai_id.clone(),
        },
    );
    win.frame();
    assert!(win.app.credentials_vault().entry(&openai_id).is_none());
    assert!(
        win.app
            .credentials_vault()
            .bindings_for_protocol(&proto_dir)
            .is_none(),
        "deleting a bound entry must remove its dangling Protocol binding"
    );

    // Unbound entry deletes immediately on RequestDelete.
    win.app.perform_credentials_action(
        &win.ctx,
        CredentialsAction::RequestDelete {
            entry_id: r2_id.clone(),
        },
    );
    win.frame();
    assert!(win.app.credentials_vault().entry(&r2_id).is_none());

    // 6. `arcform.yaml` is completely untouched throughout every Credentials operation.
    let yaml_after = std::fs::read(&yaml_path).expect("read yaml after");
    assert_eq!(
        yaml_before, yaml_after,
        "Credentials sheet must never modify arcform.yaml"
    );
}

#[test]
fn share_dialog_lists_declared_secrets_as_staying_in_keychain() {
    let root = fixture_dir("share-secrets");
    let proto_dir = root.join("proto");
    let exports_dir = root.join("exports");
    std::fs::create_dir_all(&exports_dir).expect("exports dir");

    let dotenv_secret = "dotenv-secret-token-never-in-zip-444";
    let keychain_secret = "keychain-secret-token-never-in-zip-777";

    write_file(
        &proto_dir.join("data/sales.csv"),
        b"region,amount\nNorth,120\nSouth,85\n",
    );
    write_file(
        &proto_dir.join("models/01_sales.sql"),
        b"CREATE OR REPLACE TABLE sales AS SELECT * FROM read_csv('data/sales.csv');\n",
    );
    write_file(
        &proto_dir.join(".env"),
        format!("DOTENV_ONLY_SECRET={dotenv_secret}\n").as_bytes(),
    );
    let manifest = "\
name: shared_secrets
engine: duckdb
dotenv:
  - .env
secrets:
  api:
    type: bearer
    env:
      token: MY_API_TOKEN
steps:
  - name: sales
    sql: models/01_sales.sql
  - name: ping
    command: test -n \"$MY_API_TOKEN\" && echo ready
    secrets:
      - MY_API_TOKEN
";
    write_file(
        &proto_dir.join(arc::spec::MANIFEST_FILENAME),
        manifest.as_bytes(),
    );

    // Plan directly classifies both `.env` and declared `MY_API_TOKEN`, with zero blockers.
    let plan = share_protocol::plan(&proto_dir).expect("share plan");
    assert_eq!(
        plan.blocker(),
        None,
        "declared secrets must not block Share"
    );
    assert!(
        plan.credentials
            .contains(&Credential::Stays(".env".to_string())),
        "plan should keep .env as Stays: {:?}",
        plan.credentials
    );
    assert!(
        plan.credentials.contains(&Credential::KeychainDeclared {
            env_var: "MY_API_TOKEN".to_string(),
        }),
        "plan should list declared secret MY_API_TOKEN: {:?}",
        plan.credentials
    );

    // Seed Keychain vault with an explicit binding to confirm secret values never enter the zip.
    let store = Arc::new(MemorySecretStore::new());
    let mut vault = CredentialsVault::load(root.join("credentials.json"), Arc::clone(&store) as _)
        .expect("vault");
    let entry = vault
        .add_single("API token", Some("MY_API_TOKEN".into()), keychain_secret)
        .expect("add secret");
    vault
        .bind_protocol_var(&proto_dir, "MY_API_TOKEN", &entry.id, None)
        .expect("bind");

    let mut win = TestWindow::open(vault, Some(&proto_dir), Some(exports_dir.clone()));

    // Run Protocol so Save is enabled in the Share dialog.
    win.app.open_queue().ask_verb("run-protocol");
    win.frame();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while win.app.run_in_progress() {
        assert!(std::time::Instant::now() < deadline, "run hung");
        std::thread::sleep(std::time::Duration::from_millis(10));
        win.frame();
    }
    win.frame();

    // Open Share dialog.
    win.app.open_queue().ask_verb(SHARE_PROTOCOL);
    win.frame();
    win.frame();
    assert_eq!(win.app.open_overlay(), Some("share-protocol"));
    assert!(
        win.shows("MY_API_TOKEN") && win.shows(KEYCHAIN_SECRET_DETAIL),
        "Share dialog must show declared secret with Keychain notice; drew: {:?}",
        win.frame_text
    );
    assert!(
        win.shows(".env") && win.shows("stays here: credentials"),
        "Share dialog must also keep the .env notice; drew: {:?}",
        win.frame_text
    );

    // Save the archive and verify secret names travel in arcform.yaml while values stay out.
    let drawn = win
        .app
        .share_dialog_drawn()
        .expect("Share dialog drawn state");
    let save_rect = drawn.save_rect.expect("Save button rect");
    assert_eq!(drawn.save_unavailable, None);
    win.click(save_rect.center());

    let archive_path = exports_dir.join("shared_secrets.zip");
    assert!(
        archive_path.is_file(),
        "expected shared archive at {}",
        archive_path.display()
    );

    let file = std::fs::File::open(&archive_path).expect("open archive");
    let mut zip = zip::ZipArchive::new(file).expect("read zip");
    let mut saw_manifest = false;
    for i in 0..zip.len() {
        let mut item = zip.by_index(i).expect("zip entry");
        let name = item.name().to_string();
        assert!(
            !name.ends_with(".env") && !name.ends_with("credentials.json"),
            "archive must not include .env or credentials.json: {name}"
        );
        let mut bytes = Vec::new();
        item.read_to_end(&mut bytes).expect("read zip entry");
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            !text.contains(dotenv_secret),
            "dotenv secret value leaked into {name}"
        );
        assert!(
            !text.contains(keychain_secret),
            "Keychain secret value leaked into {name}"
        );
        if name.ends_with("arcform.yaml") {
            saw_manifest = true;
            assert!(
                text.contains("MY_API_TOKEN"),
                "arcform.yaml should retain the declared env-var name"
            );
        }
    }
    assert!(saw_manifest, "archive must contain arcform.yaml");
}

#[test]
fn degraded_vault_keeps_load_error_visible_and_refuses_mutations() {
    let store = Arc::new(MemorySecretStore::new());
    let vault = CredentialsVault::in_memory(Arc::clone(&store) as _);
    let mut win = TestWindow::open(vault, None, None);
    win.app = win
        .app
        .with_credentials_load_error(Some("corrupt credentials.json at line 1".into()));

    win.app.open_credentials(&win.ctx);
    win.frame();
    win.frame();
    assert!(
        win.shows("Credentials index could not be loaded")
            && win.shows("corrupt credentials.json at line 1"),
        "degraded vault must show persistent load error banner; drew: {:?}",
        win.frame_text
    );

    // Attempting to add a secret while degraded must refuse, write zero Keychain items, and keep
    // the startup load error visible on screen.
    win.app.perform_credentials_action(
        &win.ctx,
        CredentialsAction::AddSingle {
            label: "Orphaned".into(),
            suggested_env: None,
            value: Zeroizing::new("secret-must-not-write".into()),
            target: AddSingleTarget::None,
        },
    );
    win.frame();
    win.frame();
    assert_eq!(
        store.len(),
        0,
        "degraded vault must never write orphaned Keychain items"
    );
    assert!(
        win.app.credentials_vault().entries().is_empty(),
        "degraded vault must not mutate entries"
    );
    assert!(
        win.shows("Credentials index could not be loaded")
            && win.shows("corrupt credentials.json at line 1"),
        "startup load error must stay visible after a refused action; drew: {:?}",
        win.frame_text
    );
}
