//! A Protocol whose steps read secrets: the window says calmly on open what nothing supplies,
//! asks on Run only for the secrets of the steps that would run, defers previews that would run
//! a secret-bearing step, and keeps a form's pick as a name in `arcform.yaml` and an explicit
//! binding in `credentials.json`.
//!
//! Every window here is given a [`MemorySecretStore`] vault, so no test reads or writes the
//! developer's Keychain. Runs are real `arc` calls through the suite's runner; the secrets are
//! DuckDB HTTP and R2 secrets whose `CREATE TEMP SECRET` needs no network.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use brightfield_keys::Availability;
use brightfield_shell::credentials_sheet::MANAGE_LABEL;
use brightfield_shell::data_file::{self, Opened};
use brightfield_shell::design::Mode;
use brightfield_shell::model_pane::MODEL_RUN_NEEDS_SECRETS;
use brightfield_shell::secret_check::NEEDS_SECRETS_PREVIEW;
use brightfield_shell::secrets::{CredentialsVault, GroupTemplate, MemorySecretStore};
use brightfield_shell::secrets_picker::{
    record_picks, CredentialGroupPicker, PickerAction, SecretPicker,
};
use brightfield_shell::secrets_run_sheet::{
    Mode as SupplyMode, SecretsRunAction, CONFIGURE_AND_RUN,
};
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp, RUN_PROTOCOL};
use zeroize::Zeroizing;

use crate::support::harness::{press, runner};
use crate::support::scenes;

/// How long a check and a run may take together before a test calls it hung.
const PATIENCE: Duration = Duration::from_secs(180);

/// A fresh Protocol folder holding `manifest` and `files`.
fn protocol(stem: &str, manifest: &str, files: &[(&str, &str)]) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let dir = scenes::scratch().join("input").join(format!(
        "secrets-flow-{stem}-{}-{nanos}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).expect("a folder");
    std::fs::write(dir.join("arcform.yaml"), manifest).expect("the manifest");
    for (rel, text) in files {
        std::fs::write(dir.join(rel), text).expect("a file");
    }
    std::fs::canonicalize(&dir).expect("the folder resolves")
}

/// A Protocol whose `fetch` step reads the HTTP secret `api`, its bearer token named `token`,
/// and whose `tally` step reads what `fetch` made.
fn http_protocol(stem: &str, token: &str) -> PathBuf {
    let manifest = format!(
        "name: secrets_flow\nengine: duckdb\ndb: local.duckdb\nsecrets:\n  api:\n    type: http\n    scope: \"http://127.0.0.1:9/\"\n    env:\n      bearer_token: {token}\nsteps:\n  - name: fetch\n    sql: models/fetch.sql\n    secrets: [api]\n  - name: tally\n    sql: models/tally.sql\n"
    );
    protocol(
        stem,
        &manifest,
        &[
            (
                "models/fetch.sql",
                "CREATE OR REPLACE TABLE fetched AS SELECT 1 AS id;\n",
            ),
            (
                "models/tally.sql",
                "CREATE OR REPLACE TABLE tally AS SELECT * FROM fetched;\n",
            ),
        ],
    )
}

/// The rows of `table` in the Protocol's database, or `None` when it does not hold it.
fn rows_of(dir: &Path, table: &str) -> Option<i64> {
    let conn = duckdb::Connection::open(dir.join("local.duckdb")).ok()?;
    conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
        row.get(0)
    })
    .ok()
}

/// The run records under `dir`.
fn records(dir: &Path) -> Vec<PathBuf> {
    brightfield_shell::run::record_paths_newest_first(dir)
}

/// A vault over `store`, in memory.
fn vault(store: &Arc<MemorySecretStore>) -> CredentialsVault {
    CredentialsVault::in_memory(
        Arc::clone(store) as Arc<dyn brightfield_shell::secrets::SecretStore>
    )
}

/// A headless window given the suite's runner and `vault`.
struct Window {
    ctx: egui::Context,
    app: MeridianApp,
    text: Vec<String>,
    accesskit: Vec<egui::accesskit::Node>,
}

impl Window {
    fn new(vault: CredentialsVault) -> Self {
        let app = MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
            .running_with(Some(runner()))
            .with_credentials_vault(vault)
            .keeping_history(Some(brightfield_protocol::HistoryStore::At(
                scenes::scratch().join("versions"),
            )));
        let mut win = Self {
            ctx: egui::Context::default(),
            app,
            text: Vec::new(),
            accesskit: Vec::new(),
        };
        win.frame();
        win
    }

    /// Publish the accesskit tree from the next frame on.
    fn read_accesskit(&mut self) {
        self.ctx.enable_accesskit();
    }

    /// Find the accesskit button node labelled `label` from the last drawn frame.
    fn accesskit_button(&self, label: &str) -> Option<&egui::accesskit::Node> {
        self.accesskit.iter().find(|node| {
            node.role() == egui::accesskit::Role::Button && node.label() == Some(label)
        })
    }

    /// Open the Protocol in `dir`, trusting it first when `trusted`.
    fn open(&mut self, dir: &Path, trusted: bool) {
        if trusted {
            brightfield_shell::trust::Store::current()
                .trust(dir)
                .expect("trust the fixture");
        }
        self.app
            .open_queue()
            .push(brightfield_shell::open_queue::OpenRequest::Path(
                dir.to_path_buf(),
            ));
        for _ in 0..12 {
            self.frame();
            if self.app.held_protocol_dir().as_deref() == Some(dir) {
                break;
            }
        }
        self.frame();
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
        let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        self.text.clear();
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut self.text);
        }
        if let Some(update) = out.platform_output.accesskit_update {
            self.accesskit = update.nodes.into_iter().map(|(_, node)| node).collect();
        }
    }

    fn escape(&mut self) {
        self.frame_with(vec![press(egui::Key::Escape, egui::Modifiers::NONE)]);
        self.frame();
    }

    fn shows(&self, needle: &str) -> bool {
        self.text.iter().any(|t| t.contains(needle))
    }

    /// Draw frames until `done` holds, failing after [`PATIENCE`].
    fn until(&mut self, what: &str, mut done: impl FnMut(&MeridianApp) -> bool) {
        let start = Instant::now();
        loop {
            self.frame();
            if done(&self.app) {
                return;
            }
            assert!(
                start.elapsed() < PATIENCE,
                "timed out waiting for {what}; notifications: {:?}",
                self.app
                    .notifications()
                    .iter()
                    .map(|n| format!("{}: {}", n.title, n.body.clone().unwrap_or_default()))
                    .collect::<Vec<_>>()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Press Run and wait until it has either started and landed or raised the sheet.
    fn run(&mut self) {
        assert!(self.app.run_protocol(&self.ctx), "Run was refused");
        self.until("the run to land or ask", |app| {
            app.secrets_run_sheet().is_some()
                || (!app.secret_work_pending()
                    && !app.asset_work_pending()
                    && !app.run_outstanding())
        });
    }

    /// Answer the sheet with `action` and wait for what it starts to land.
    fn answer(&mut self, action: SecretsRunAction) {
        self.app.answer_secrets_for_run(&self.ctx, action);
        self.until("the answered run to land", |app| {
            !app.secret_work_pending() && !app.asset_work_pending() && !app.run_outstanding()
        });
    }
}

fn collect_text(shape: &egui::epaint::Shape, out: &mut Vec<String>) {
    match shape {
        egui::epaint::Shape::Text(text) => out.push(text.galley.text().to_string()),
        egui::epaint::Shape::Vec(list) => {
            for s in list {
                collect_text(s, out);
            }
        }
        _ => {}
    }
}

#[test]
fn calm_open_shows_banner_without_reading_keychain_or_popping_modal() {
    let token = "BF_FLOW_OPEN_TOKEN";
    let dir = http_protocol("open", token);
    let store = Arc::new(MemorySecretStore::new());
    let mut vault = vault(&store);
    // A saved secret suggesting the same name is never used without an explicit binding.
    vault
        .add_single(
            "Look-alike",
            Some(token.to_string()),
            "lookalike-value-1234",
        )
        .expect("save a secret");
    store.reset_get_count();
    let mut win = Window::new(vault);
    win.open(&dir, true);
    win.frame();

    assert!(win.app.restricted().is_none(), "the Protocol opens trusted");
    assert_eq!(
        win.app.missing_secrets_banner().as_deref(),
        Some(format!("Needs a secret ({token})").as_str()),
        "the banner names what nothing supplies"
    );
    assert_eq!(win.app.open_overlay(), None, "opening raises no sheet");
    assert_eq!(store.get_count(), 0, "opening reads no Keychain value");
    assert!(
        win.shows(&format!("Needs a secret ({token})")),
        "the banner is drawn"
    );
    assert!(
        win.shows(CONFIGURE_AND_RUN),
        "the banner offers Configure & run"
    );
    assert!(
        win.shows(MANAGE_LABEL),
        "the banner offers Manage credentials"
    );
    assert!(records(&dir).is_empty(), "opening runs nothing");

    // A restricted Protocol is not checked until it is trusted.
    let untrusted = http_protocol("open-untrusted", "BF_FLOW_UNTRUSTED_TOKEN");
    win.open(&untrusted, false);
    win.frame();
    assert!(
        win.app.restricted().is_some(),
        "the second Protocol opens restricted"
    );
    assert_eq!(win.app.missing_secrets_banner(), None);
    assert!(
        !win.shows("Needs a secret"),
        "no secret banner over a restricted Protocol"
    );
    assert_eq!(store.get_count(), 0);
}

#[test]
fn run_gate_prompts_only_for_runnable_stale_steps_and_supports_bind_save_or_once() {
    let token = "BF_FLOW_GATE_TOKEN";
    let dir = http_protocol("gate", token);
    let store = Arc::new(MemorySecretStore::new());
    let mut win = Window::new(vault(&store));
    win.open(&dir, true);

    // Run asks, and Esc lets it go unrun without touching the Keychain.
    win.run();
    let sheet = win
        .app
        .secrets_run_sheet()
        .expect("Run raises Secrets for this run");
    assert_eq!(sheet.env_vars(), vec![token.to_string()]);
    win.escape();
    win.frame();
    assert!(
        win.app.secrets_run_sheet().is_none(),
        "Esc closes the sheet"
    );
    assert!(!win.app.run_outstanding() && !win.app.secret_work_pending());
    assert!(records(&dir).is_empty(), "a cancelled run runs nothing");
    assert_eq!(store.get_count(), 0);

    // Use once: the run goes on with the value in memory only, and nothing is saved.
    win.run();
    let row = win
        .app
        .secrets_run_sheet_mut()
        .and_then(|sheet| sheet.row_mut(token))
        .expect("the sheet asks for the token");
    row.mode = SupplyMode::Once;
    row.value = Zeroizing::new("once-only-token-5501".to_string());
    win.answer(SecretsRunAction::ContinueAndRun);
    assert_eq!(
        rows_of(&dir, "tally"),
        Some(1),
        "the run went on with the value"
    );
    assert!(
        win.app.credentials_vault().entries().is_empty(),
        "Use once saves nothing"
    );
    assert!(win
        .app
        .credentials_vault()
        .bindings_for_protocol(&dir)
        .is_none());
    for record in records(&dir) {
        let text = std::fs::read_to_string(&record).unwrap_or_default();
        assert!(
            !text.contains("once-only-token-5501"),
            "a run record holds the value"
        );
    }

    // Editing only the downstream step: `fetch` is fresh, so the run asks for nothing.
    std::fs::write(
        dir.join("models/tally.sql"),
        "CREATE OR REPLACE TABLE tally AS SELECT *, 2 AS two FROM fetched;\n",
    )
    .unwrap();
    let before = records(&dir).len();
    win.run();
    assert!(
        win.app.secrets_run_sheet().is_none(),
        "a fresh upstream secret step asks nothing"
    );
    assert_eq!(records(&dir).len(), before + 1, "the run went ahead");

    // Editing the step that reads the secret: Run asks again; Save new keeps it and binds it.
    std::fs::write(
        dir.join("models/fetch.sql"),
        "CREATE OR REPLACE TABLE fetched AS SELECT 2 AS id;\n",
    )
    .unwrap();
    win.run();
    let row = win
        .app
        .secrets_run_sheet_mut()
        .and_then(|sheet| sheet.row_mut(token))
        .expect("a stale secret step asks again");
    row.mode = SupplyMode::SaveNew;
    row.label = "Flow API".to_string();
    row.value = Zeroizing::new("saved-token-value-7788".to_string());
    win.answer(SecretsRunAction::ContinueAndRun);
    let vault = win.app.credentials_vault();
    let entry = vault
        .entries()
        .iter()
        .find(|e| e.label == "Flow API")
        .expect("Save new saved the secret");
    let binding = vault
        .bindings_for_protocol(&dir)
        .and_then(|b| b.get(token))
        .expect("Save new bound it to this Protocol");
    assert_eq!(binding.entry_id, entry.id);
    assert!(
        store.get_count() >= 1,
        "the run read the bound value at launch"
    );
    assert!(
        std::fs::read_to_string(dir.join("arcform.yaml"))
            .unwrap()
            .find("saved-token-value-7788")
            .is_none(),
        "the manifest never holds a value"
    );

    // Bound now: the next stale run asks nothing.
    std::fs::write(
        dir.join("models/fetch.sql"),
        "CREATE OR REPLACE TABLE fetched AS SELECT 3 AS id;\n",
    )
    .unwrap();
    let before = records(&dir).len();
    win.run();
    assert!(
        win.app.secrets_run_sheet().is_none(),
        "a bound secret asks nothing"
    );
    assert_eq!(records(&dir).len(), before + 1);
    assert_eq!(
        win.app.missing_secrets_banner(),
        None,
        "nothing is missing now"
    );
}

#[test]
fn run_gate_groups_sibling_slots_and_binds_a_saved_set_in_one_click() {
    let (key, secret) = ("BF_FLOW_R2_KEY", "BF_FLOW_R2_SECRET");
    let manifest = format!(
        "name: r2_flow\nengine: duckdb\ndb: local.duckdb\nsecrets:\n  lake:\n    type: r2\n    account_id: example-account\n    env:\n      key_id: {key}\n      secret: {secret}\nsteps:\n  - name: list\n    sql: models/list.sql\n    secrets: [lake]\n"
    );
    let dir = protocol(
        "r2",
        &manifest,
        &[(
            "models/list.sql",
            "CREATE OR REPLACE TABLE listed AS SELECT 1 AS n;\n",
        )],
    );
    let store = Arc::new(MemorySecretStore::new());
    let mut vault = vault(&store);
    let set = vault
        .add_group(
            "Work R2",
            GroupTemplate::S3R2,
            &BTreeMap::from([
                ("key_id".to_string(), "example-key-id-01".to_string()),
                ("secret".to_string(), "example-secret-01".to_string()),
            ]),
        )
        .expect("save a set");
    let mut win = Window::new(vault);
    win.open(&dir, true);
    win.run();
    let sheet = win.app.secrets_run_sheet().expect("the run asks");
    let grouped = sheet
        .groups
        .iter()
        .find(|g| g.rows.len() == 2)
        .expect("the key id and secret are drawn together");
    let hint = grouped.hint.clone().expect("a shared hint");
    let bound = win.app.bind_secrets_run_group(&hint, &set.id);
    assert!(bound, "the saved set binds the group in one click");
    assert!(win.app.secrets_run_sheet().unwrap().is_complete());
    win.answer(SecretsRunAction::ContinueAndRun);
    assert_eq!(
        rows_of(&dir, "listed"),
        Some(1),
        "the run went on with the set"
    );
    let bindings = win
        .app
        .credentials_vault()
        .bindings_for_protocol(&dir)
        .expect("the bindings were recorded");
    assert_eq!(bindings[key].slot.as_deref(), Some("key_id"));
    assert_eq!(bindings[secret].slot.as_deref(), Some("secret"));
}

#[test]
fn background_previews_and_model_edits_defer_on_secret_bearing_steps() {
    // A node no run reached, standing on a step that reads a secret: the preview waits for Run.
    let dir = scenes::scratch()
        .join("input")
        .join(format!("secrets-preview-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::write(dir.join("prices.csv"), "price,beds\n10,1\n20,2\n").unwrap();
    let manifest = "name: prices\nengine: duckdb\ndb: local.duckdb\nsecrets:\n  api:\n    type: http\n    scope: \"http://127.0.0.1:9/\"\n    env:\n      bearer_token: BF_FLOW_PREVIEW_TOKEN\nsteps:\n  - name: load\n    sql: models/load.sql\n    depends_on:\n      - './prices.csv'\n    produces:\n      - prices\n  - name: bands\n    sql: models/bands.sql\n    secrets: [api]\n    produces:\n      - price_bands\n";
    let models = [
        (
            "models/load.sql",
            "CREATE OR REPLACE TABLE prices AS SELECT * FROM read_csv('./prices.csv');\n",
        ),
        (
            "models/bands.sql",
            "CREATE OR REPLACE TABLE price_bands AS SELECT 'low' AS band, 7001 AS total;\n",
        ),
    ];
    std::fs::write(dir.join("arcform.yaml"), manifest).unwrap();
    for (rel, text) in models {
        std::fs::write(dir.join(rel), text).unwrap();
    }
    let data = dir.join("prices.csv");
    let mut boot = Boot::data_file(&data.to_string_lossy()).expect("the file opens");
    let mut inputs = brightfield_shell::protocol::load_protocol_str(manifest, &models)
        .unwrap_or_else(|e| panic!("the manifest loads: {e}"));
    let table = boot.protocol.table.clone().expect("the file holds a table");
    inputs.hold_table(table);
    inputs.columns = std::mem::take(&mut boot.protocol.columns);
    inputs.tiles = std::mem::take(&mut boot.protocol.tiles);
    inputs.source = boot.protocol.source.take();
    boot.protocol = inputs;
    let mut win = scenes::Window::open(boot);
    scenes::click_grid_under(&mut win, "price_bands");
    let deadline = Instant::now() + PATIENCE;
    while !win
        .drawn
        .iter()
        .any(|(_, t)| t.contains(NEEDS_SECRETS_PREVIEW))
    {
        assert!(
            Instant::now() < deadline,
            "the pane never said it needs secrets: {:?}",
            win.drawn.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>()
        );
        std::thread::sleep(Duration::from_millis(20));
        win.settle();
    }
    assert!(!win.app.node_preview_running());
    assert!(
        records(&dir).is_empty(),
        "no preview ran the step that reads a secret"
    );

    // The preview path a model edit and an own-files load take defers the same way.
    let own = http_protocol("own-files", "BF_FLOW_OWN_TOKEN");
    let refused = brightfield_shell::own_files::run_preview(&own, &runner());
    assert_eq!(refused, Err(NEEDS_SECRETS_PREVIEW.to_string()));
    assert!(records(&own).is_empty(), "the deferred preview ran nothing");

    // A Protocol that declares no secret previews as before.
    let plain = protocol(
        "plain",
        "name: plain\nengine: duckdb\ndb: local.duckdb\nsteps:\n  - name: one\n    sql: models/one.sql\n",
        &[("models/one.sql", "CREATE OR REPLACE TABLE one AS SELECT 1 AS n;\n")],
    );
    brightfield_shell::own_files::run_preview(&plain, &runner()).expect("a plain preview runs");
    assert_eq!(rows_of(&plain, "one"), Some(1));
}

#[test]
fn secret_picker_writes_env_var_name_to_yaml_and_records_explicit_binding() {
    let dir = http_protocol("picker", "BF_FLOW_OLD_NAME");
    let history = brightfield_protocol::HistoryStore::At(scenes::scratch().join("versions"))
        .open()
        .expect("a history");
    let store = Arc::new(MemorySecretStore::new());
    let mut vault = vault(&store);
    let single = vault
        .add_single(
            "Picked token",
            Some("BF_FLOW_PICKED".into()),
            "picked-secret-value-1",
        )
        .expect("save");
    store.reset_get_count();

    // A single secret: the form writes the name it picked.
    let mut picker = SecretPicker::new("BF_FLOW_PICKED", None);
    assert_eq!(picker.candidates(&vault)[0].0, single.id.as_str());
    let PickerAction::Picked(picks) = picker.pick(&single.id) else {
        panic!("a pick");
    };
    let path = |parts: &[&str]| {
        parts
            .iter()
            .map(|p| arc::spec::PathPart::Key((*p).to_string()))
            .collect::<Vec<_>>()
    };
    let edits = vec![arc::spec::SpecEdit::Replace {
        path: path(&["secrets", "api", "env", "bearer_token"]),
        value: "BF_FLOW_PICKED".to_string(),
    }];
    record_picks(&dir, &history, &edits, &picks, &mut vault).expect("the pick is kept");
    let yaml = std::fs::read_to_string(dir.join("arcform.yaml")).unwrap();
    assert!(
        yaml.contains("bearer_token: BF_FLOW_PICKED"),
        "the name is written: {yaml}"
    );
    assert!(
        !yaml.contains("picked-secret-value-1"),
        "no value is written"
    );
    let binding = &vault.bindings_for_protocol(&dir).expect("bound")["BF_FLOW_PICKED"];
    assert_eq!(binding.entry_id, single.id);
    assert_eq!(binding.slot, None);
    assert_eq!(store.get_count(), 0, "a pick reads no value");

    // A credential set: one pick per slot, each its own name.
    let set = vault
        .add_group(
            "Lake",
            GroupTemplate::S3R2,
            &BTreeMap::from([
                ("key_id".to_string(), "lake-key-01".to_string()),
                ("secret".to_string(), "lake-secret-01".to_string()),
            ]),
        )
        .expect("save a set");
    let r2 = protocol(
        "picker-r2",
        "name: r2_pick\nengine: duckdb\nsecrets:\n  lake:\n    type: r2\n    account_id: acct\n    env:\n      key_id: OLD_KEY\n      secret: OLD_SECRET\nsteps:\n  - name: list\n    sql: models/list.sql\n    secrets: [lake]\n",
        &[("models/list.sql", "CREATE OR REPLACE TABLE listed AS SELECT 1 AS n;\n")],
    );
    let mut group = CredentialGroupPicker::new(
        GroupTemplate::S3R2,
        vec![
            ("key_id".to_string(), "LAKE_KEY_ID".to_string()),
            ("secret".to_string(), "LAKE_SECRET".to_string()),
        ],
    );
    assert_eq!(group.candidates(&vault), vec![(set.id.as_str(), "Lake")]);
    let PickerAction::Picked(picks) = group.pick(&set.id) else {
        panic!("a pick");
    };
    let edits = vec![
        arc::spec::SpecEdit::Replace {
            path: path(&["secrets", "lake", "env", "key_id"]),
            value: "LAKE_KEY_ID".to_string(),
        },
        arc::spec::SpecEdit::Replace {
            path: path(&["secrets", "lake", "env", "secret"]),
            value: "LAKE_SECRET".to_string(),
        },
    ];
    record_picks(&r2, &history, &edits, &picks, &mut vault).expect("the set is kept");
    let yaml = std::fs::read_to_string(r2.join("arcform.yaml")).unwrap();
    assert!(yaml.contains("key_id: LAKE_KEY_ID") && yaml.contains("secret: LAKE_SECRET"));
    let bindings = vault.bindings_for_protocol(&r2).expect("bound");
    assert_eq!(bindings["LAKE_KEY_ID"].slot.as_deref(), Some("key_id"));
    assert_eq!(bindings["LAKE_SECRET"].slot.as_deref(), Some("secret"));
    assert!(
        !history.entries(&r2).unwrap_or_default().is_empty(),
        "the spec write went through the history"
    );
}

#[test]
fn adding_a_key_to_dotenv_clears_the_banner_without_reopening() {
    let token = "BF_FLOW_DOTENV_TOKEN";
    let dir = http_protocol("dotenv", token);
    let manifest = std::fs::read_to_string(dir.join("arcform.yaml")).unwrap();
    std::fs::write(
        dir.join("arcform.yaml"),
        format!("{manifest}dotenv: [.env]\n"),
    )
    .unwrap();
    std::fs::write(dir.join(".env"), "# nothing yet\n").unwrap();
    let mut win = Window::new(vault(&Arc::new(MemorySecretStore::new())));
    win.open(&dir, true);
    win.frame();
    assert!(
        win.app.missing_secrets_banner().is_some(),
        "the token is missing"
    );

    std::fs::write(dir.join(".env"), format!("{token}=from-dotenv-value-42\n")).unwrap();
    win.frame();
    assert_eq!(
        win.app.missing_secrets_banner(),
        None,
        "a key added to .env clears the banner"
    );
}

#[test]
fn a_failed_continue_keeps_saved_rows_as_bindings_and_retries_without_duplicates() {
    let (first, second) = ("BF_FLOW_RETRY_FIRST", "BF_FLOW_RETRY_SECOND");
    let manifest = format!(
        "name: retry_flow\nengine: duckdb\ndb: local.duckdb\nsecrets:\n  one:\n    type: http\n    scope: \"http://127.0.0.1:9/one/\"\n    env:\n      bearer_token: {first}\n  two:\n    type: http\n    scope: \"http://127.0.0.1:9/two/\"\n    env:\n      bearer_token: {second}\nsteps:\n  - name: a\n    sql: models/a.sql\n    secrets: [one]\n  - name: b\n    sql: models/b.sql\n    secrets: [two]\n"
    );
    let dir = protocol(
        "retry",
        &manifest,
        &[
            (
                "models/a.sql",
                "CREATE OR REPLACE TABLE a AS SELECT 1 AS n;\n",
            ),
            (
                "models/b.sql",
                "CREATE OR REPLACE TABLE b AS SELECT 2 AS n;\n",
            ),
        ],
    );
    let mut win = Window::new(vault(&Arc::new(MemorySecretStore::new())));
    win.open(&dir, true);
    win.run();
    {
        let sheet = win.app.secrets_run_sheet_mut().expect("the run asks");
        let row = sheet.row_mut(first).expect("the first secret");
        row.mode = SupplyMode::SaveNew;
        row.label = "First".to_string();
        row.value = Zeroizing::new("first-value-123456".to_string());
        // A saved credential that has since gone: binding it fails after the first row saved.
        let row = sheet.row_mut(second).expect("the second secret");
        row.picked = Some(brightfield_shell::secrets_run_sheet::Picked {
            entry_id: "gone".to_string(),
            slot: None,
            label: "Gone".to_string(),
        });
    }
    win.app
        .answer_secrets_for_run(&win.ctx, SecretsRunAction::ContinueAndRun);
    win.frame();
    let sheet = win
        .app
        .secrets_run_sheet()
        .expect("a failed write keeps the sheet open");
    assert!(sheet.error.is_some(), "the sheet says why");
    let kept = sheet.rows().find(|r| r.env_var == first).unwrap();
    assert_eq!(
        kept.mode,
        SupplyMode::Bind,
        "the saved row binds what it saved"
    );
    assert_eq!(win.app.credentials_vault().entries().len(), 1);

    let row = win
        .app
        .secrets_run_sheet_mut()
        .and_then(|s| s.row_mut(second))
        .unwrap();
    row.mode = SupplyMode::Once;
    row.value = Zeroizing::new("second-value-654321".to_string());
    win.answer(SecretsRunAction::ContinueAndRun);
    assert_eq!(rows_of(&dir, "b"), Some(1), "the retry ran");
    assert_eq!(
        win.app.credentials_vault().entries().len(),
        1,
        "the retry saved no second copy"
    );
}

#[test]
fn an_own_files_protocol_reading_a_secret_still_reopens() {
    let dir = http_protocol("reopen", "BF_FLOW_REOPEN_TOKEN");
    assert_eq!(
        brightfield_shell::own_files::run_preview_for_open(&dir, &runner()),
        Ok(None),
        "the open goes on over the tables the last run made"
    );
    assert!(records(&dir).is_empty(), "nothing ran");
}

/// Build a two-table own-files model Protocol with an extra `enrich` SQL step that reads `token`.
fn own_files_model_with_secret_step(stem: &str, token: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let input = scenes::scratch().join("input").join(format!(
        "secrets-model-{stem}-{}-{nanos}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&input);
    std::fs::create_dir_all(&input).expect("an input folder");
    std::fs::write(input.join("customers.csv"), "id,name\n1,Ada\n2,Bo\n3,Cy\n")
        .expect("customers fixture");
    std::fs::write(input.join("orders.csv"), "id,customer_id\n10,1\n11,2\n")
        .expect("orders fixture");

    let Opened::Model(own) = data_file::open_any(&input, &runner()).expect("the folder opens")
    else {
        panic!("two CSV files open as an own-files model Protocol");
    };
    let dir = std::fs::canonicalize(&own.dir).expect("the Protocol folder resolves");
    // Add a secret and a step that reads it to the own-files Protocol's manifest.
    std::fs::write(
        dir.join("models/enrich.sql"),
        "CREATE OR REPLACE TABLE enriched AS SELECT 1 AS id;\n",
    )
    .expect("write secret-bearing step SQL");
    let manifest_path = dir.join("arcform.yaml");
    let mut manifest: serde_yaml::Value = serde_yaml::from_str(
        &std::fs::read_to_string(&manifest_path).expect("read own-files manifest"),
    )
    .expect("parse own-files manifest");
    manifest["secrets"] = serde_yaml::from_str(&format!(
        "api:\n  type: http\n  scope: \"http://127.0.0.1:9/\"\n  env:\n    bearer_token: {token}\n"
    ))
    .expect("parse secrets block");
    manifest["steps"]
        .as_sequence_mut()
        .expect("manifest holds steps")
        .push(
            serde_yaml::from_str("name: enrich\nsql: models/enrich.sql\nsecrets: [api]\n")
                .expect("parse enrich step"),
        );
    std::fs::write(
        &manifest_path,
        serde_yaml::to_string(&manifest).expect("serialise updated manifest"),
    )
    .expect("write updated manifest");
    dir
}

#[test]
fn model_pane_greys_every_run_route_with_reason_and_keeps_manage_credentials() {
    let token = "BF_FLOW_MODEL_BANNER_TOKEN";
    let dir = own_files_model_with_secret_step("banner", token);

    let store = Arc::new(MemorySecretStore::new());
    let mut win = Window::new(vault(&store));
    win.read_accesskit();
    win.open(&dir, true);
    win.until("the own-files Protocol to open in the model pane", |app| {
        app.model_pane().is_some()
    });
    win.frame();
    win.until("the model runnable-secrets check to settle", |app| {
        !app.model_secrets_check_pending()
    });
    win.frame();

    assert_eq!(
        win.app.missing_secrets_banner().as_deref(),
        Some(format!("Needs a secret ({token})").as_str()),
        "the banner names the missing secret in the model pane"
    );
    let configure = win
        .accesskit_button(CONFIGURE_AND_RUN)
        .expect("the banner draws Configure & run");
    assert!(
        configure.is_disabled(),
        "Configure & run is greyed while the model pane is shown"
    );
    assert_eq!(
        configure.description(),
        Some(MODEL_RUN_NEEDS_SECRETS),
        "Configure & run carries MODEL_RUN_NEEDS_SECRETS as its refusal reason"
    );
    let manage = win
        .accesskit_button(MANAGE_LABEL)
        .expect("the banner draws Manage credentials");
    assert!(
        !manage.is_disabled(),
        "Manage credentials remains available in the model pane"
    );

    // The title band and the menus read this one value, so it greys them with the banner's
    // sentence; the Run key is refused with it too.
    assert_eq!(
        win.app.availability_of(RUN_PROTOCOL),
        Some(Availability::Missing(MODEL_RUN_NEEDS_SECRETS.to_string())),
        "Run is greyed on every route while the model pane is shown"
    );
    win.frame_with(vec![press(egui::Key::Enter, egui::Modifiers::COMMAND)]);
    win.frame();
    assert_eq!(
        win.app.ribbon_reason().map(|r| r.longname),
        Some(RUN_PROTOCOL),
        "the Run key says why rather than running"
    );
    win.escape();

    // Opening a table from the model in the grid hands Run back to the secret run gate, so
    // Configure & run becomes available again, and going back to the model pane greys it again.
    assert!(
        win.app.open_model_in_grid(
            &win.ctx,
            &brightfield_render::model_scene::Selection::Dataset("customers".to_string()),
        ),
        "open customers in the grid"
    );
    win.frame();
    let configure_in_grid = win
        .accesskit_button(CONFIGURE_AND_RUN)
        .expect("the banner still draws Configure & run in the grid view");
    assert!(
        !configure_in_grid.is_disabled(),
        "Configure & run is enabled once the grid holds a table and Run uses the secret gate"
    );

    assert_eq!(
        win.app.availability_of(RUN_PROTOCOL),
        Some(Availability::Available),
        "Run can act once the grid holds a table"
    );

    assert!(win.app.back_to_model(), "return to the model pane");
    win.frame();
    win.until("the model runnable-secrets check to settle again", |app| {
        !app.model_secrets_check_pending()
    });
    win.frame();
    let configure_back = win
        .accesskit_button(CONFIGURE_AND_RUN)
        .expect("the banner draws Configure & run back in the model pane");
    assert!(
        configure_back.is_disabled(),
        "Configure & run is greyed again after returning to the model pane"
    );
    assert_eq!(
        configure_back.description(),
        Some(MODEL_RUN_NEEDS_SECRETS),
        "the refusal reason returns with the model pane"
    );
    assert_eq!(
        win.app.availability_of(RUN_PROTOCOL),
        Some(Availability::Missing(MODEL_RUN_NEEDS_SECRETS.to_string())),
        "Run is greyed again with the model pane"
    );
}

#[test]
fn model_pane_greys_run_when_runnable_secret_is_supplied_and_enables_once_grid_run_makes_it_fresh()
{
    let token = "BF_FLOW_MODEL_SUPPLIED_TOKEN";
    let dir = own_files_model_with_secret_step("supplied", token);

    let store = Arc::new(MemorySecretStore::new());
    let mut v = vault(&store);
    let entry = v
        .add_single("Model API", Some(token.to_string()), "suppl1ed-secret-val")
        .expect("save bound secret");
    v.bind_protocol_var(&dir, token, &entry.id, None)
        .expect("bind secret to own-files Protocol");

    let mut win = Window::new(v);
    win.open(&dir, true);
    win.until("the own-files Protocol to open in the model pane", |app| {
        app.model_pane().is_some()
    });
    win.frame();
    win.until("the model runnable-secrets check to settle", |app| {
        !app.model_secrets_check_pending()
    });
    win.frame();

    assert_eq!(
        win.app.missing_secrets_banner(),
        None,
        "every secret is bound, so the missing-secrets banner is absent"
    );
    assert_eq!(
        win.app.availability_of(RUN_PROTOCOL),
        Some(Availability::Missing(MODEL_RUN_NEEDS_SECRETS.to_string())),
        "Run still greys on every route while the secret-bearing step would run"
    );
    win.frame_with(vec![press(egui::Key::Enter, egui::Modifiers::COMMAND)]);
    win.frame();
    assert_eq!(
        win.app.ribbon_reason().map(|r| r.longname),
        Some(RUN_PROTOCOL),
        "pressing Cmd+Enter refuses Run with the model secret reason rather than starting it"
    );
    win.escape();

    // Opening a table in the grid hands Run to the secret run gate, which injects the bound
    // secret and runs the Protocol, leaving the secret-bearing step fresh.
    assert!(
        win.app.open_model_in_grid(
            &win.ctx,
            &brightfield_render::model_scene::Selection::Dataset("customers".to_string()),
        ),
        "open customers in the grid"
    );
    win.frame();
    assert_eq!(
        win.app.availability_of(RUN_PROTOCOL),
        Some(Availability::Available),
        "Run is available from the grid"
    );
    assert!(win.app.run_protocol(&win.ctx), "grid Run starts");
    win.until("the grid Run to finish", |app| {
        !app.secret_work_pending() && !app.asset_work_pending() && !app.run_outstanding()
    });
    win.frame();

    // Returning to the model pane re-checks freshness: the secret-bearing step is now fresh, so
    // Run becomes available in the model window and runs cleanly.
    assert!(win.app.back_to_model(), "return to the model pane");
    win.frame();
    win.until(
        "the model runnable-secrets check to settle after the grid run",
        |app| !app.model_secrets_check_pending(),
    );
    win.frame();
    assert_eq!(
        win.app.availability_of(RUN_PROTOCOL),
        Some(Availability::Available),
        "Run is available in the model pane once the secret-bearing step is fresh"
    );
    assert!(
        win.app.run_protocol(&win.ctx),
        "Run in the model pane succeeds when the secret-bearing step is fresh"
    );
    assert!(
        win.app.model_pane_run().is_some(),
        "the model pane recorded the run"
    );
}

#[test]
fn model_pane_enables_run_when_unsupplied_secret_step_is_fresh_and_greys_when_step_becomes_stale() {
    let token = "BF_FLOW_MODEL_FRESH_TOKEN";
    let dir = own_files_model_with_secret_step("fresh", token);

    // Run once with a one-time secret so the `enrich` step is recorded fresh in `_arcform_state`
    // while `token` remains unsupplied in the vault, environment, and `.env`.
    let mut once = BTreeMap::new();
    once.insert(token.to_string(), "once-only-fresh-val".to_string());
    let seeded =
        brightfield_shell::run::Run::begin_with_secrets(&runner(), &dir, once, || {}).wait();
    assert!(
        seeded.succeeded,
        "initial seeded run must succeed so enrich is fresh:\n{}",
        seeded.log
    );

    let store = Arc::new(MemorySecretStore::new());
    let mut win = Window::new(vault(&store));
    win.read_accesskit();
    win.open(&dir, true);
    win.until("the own-files Protocol to open in the model pane", |app| {
        app.model_pane().is_some()
    });
    win.frame();
    win.until("the model runnable-secrets check to settle", |app| {
        !app.model_secrets_check_pending()
    });
    win.frame();

    assert_eq!(
        win.app.missing_secrets_banner().as_deref(),
        Some(format!("Needs a secret ({token})").as_str()),
        "the banner still reports the unsupplied secret"
    );
    assert_eq!(
        win.app.availability_of(RUN_PROTOCOL),
        Some(Availability::Available),
        "Run is available in the model pane because the secret-bearing step is fresh"
    );
    let configure = win
        .accesskit_button(CONFIGURE_AND_RUN)
        .expect("the banner draws Configure & run");
    assert!(
        !configure.is_disabled(),
        "Configure & run is enabled while the unsupplied secret's step is fresh"
    );
    assert!(
        win.app.run_protocol(&win.ctx),
        "model Run succeeds while the unsupplied secret's step is fresh"
    );
    assert!(
        win.app.model_pane_run().is_some(),
        "the model pane recorded the run over the fresh secret step"
    );

    // Editing the secret-bearing step makes it stale again; the cached check re-runs and greys
    // Run on every route (including the banner's Configure & run).
    std::fs::write(
        dir.join("models/enrich.sql"),
        "CREATE OR REPLACE TABLE enriched AS SELECT 2 AS id;\n-- modified to make step stale\n",
    )
    .expect("edit secret-bearing step SQL");
    win.frame();
    win.until(
        "the model runnable-secrets check to settle after editing the secret step",
        |app| !app.model_secrets_check_pending(),
    );
    win.frame();

    assert_eq!(
        win.app.availability_of(RUN_PROTOCOL),
        Some(Availability::Missing(MODEL_RUN_NEEDS_SECRETS.to_string())),
        "Run greys again once the edited secret-bearing step would run"
    );
    let configure_stale = win
        .accesskit_button(CONFIGURE_AND_RUN)
        .expect("the banner draws Configure & run after the step becomes stale");
    assert!(
        configure_stale.is_disabled(),
        "Configure & run is greyed again once the secret-bearing step is stale"
    );
    assert_eq!(
        configure_stale.description(),
        Some(MODEL_RUN_NEEDS_SECRETS),
        "Configure & run carries MODEL_RUN_NEEDS_SECRETS once the step is stale"
    );
}

#[test]
fn model_pane_held_untrusted_spawns_no_runnable_secret_check() {
    let token = "BF_FLOW_MODEL_UNTRUSTED_TOKEN";
    let dir = own_files_model_with_secret_step("untrusted", token);

    let store = Arc::new(MemorySecretStore::new());
    let mut win = Window::new(vault(&store));
    win.open(&dir, true);
    win.until("the own-files Protocol to open in the model pane", |app| {
        app.model_pane().is_some()
    });
    win.frame();
    win.until(
        "the initial model runnable-secrets check to settle",
        |app| !app.model_secrets_check_pending(),
    );
    win.frame();

    // Hold an unsaved Ossie file draft, revoke trust, and keep editing so `self.restricted` stays
    // `None` while `held_untrusted()` is `Some(dir)`.
    {
        let pane = win.app.model_pane_mut().expect("model pane is open");
        let draft = format!("# unsaved draft\n{}", pane.file_text());
        pane.set_file_draft(draft);
    }
    let ctx = win.ctx.clone();
    assert!(
        win.app.untrust_open_protocol(&ctx),
        "revoking trust on an open model Protocol with an unsaved draft asks first"
    );
    win.frame();
    // Dismiss the close question (Keep editing) so the window stays on the untrusted model pane.
    win.escape();
    win.frame();
    assert!(
        win.app.restricted().is_none(),
        "keeping the unsaved draft leaves the model pane open rather than reopening restricted"
    );

    // Editing a watched SQL file must not spawn `arc secrets check --runnable` once trust has been
    // revoked in place, and Run must carry the untrusted refusal rather than MODEL_RUN_NEEDS_SECRETS.
    std::fs::write(
        dir.join("models/enrich.sql"),
        "CREATE OR REPLACE TABLE enriched AS SELECT 99 AS id;\n-- untrusted edit\n",
    )
    .expect("edit secret-bearing step SQL");
    win.frame();
    assert!(
        !win.app.model_secrets_check_pending(),
        "an untrusted model Protocol must not start a runnable-secrets worker"
    );
    assert_ne!(
        win.app.availability_of(RUN_PROTOCOL),
        Some(Availability::Missing(MODEL_RUN_NEEDS_SECRETS.to_string())),
        "Run must grey for lack of trust rather than MODEL_RUN_NEEDS_SECRETS"
    );
    assert!(
        matches!(
            win.app.availability_of(RUN_PROTOCOL),
            Some(Availability::Missing(_))
        ),
        "Run remains greyed while untrusted"
    );
}
