//! End-to-end window tests for the matching and standardising operator forms:
//! `standardise_contact@1`, `reconcile@1`, `parse_international_address@1` and
//! `splink@1`. Each is found from the palette by one of arc's own words for it,
//! kept, saved through arc and run.
//!
//! The runs are real `arc` calls through this suite's runner. `reconcile` asks a
//! service the test serves on `127.0.0.1`. The international form's run stops at
//! the Download confirmation sheet, against arc's own catalogue and an empty
//! asset store, so nothing is downloaded here; the two tests that need the
//! network (libpostal's real model, and Splink through `uv`) are `#[ignore]`d
//! and listed in `scripts/nightly-network.sh`.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use brightfield_shell::asset_confirm::AssetConfirmAction;
use brightfield_shell::data_grid::{use_own_preview_gate_on_this_thread, GridCursor};
use brightfield_shell::design::Mode;
use brightfield_shell::operator_form::OperatorFormMode;
use brightfield_shell::operator_ui::parse_international_address::MODEL_NOTE;
use brightfield_shell::protocol::OFFLINE_VAR;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_shell::{protocols_dir, startup};
use serde_json::{json, Value};

use crate::support::agent_protocol;
use crate::support::harness::{collect_text, press, runner};

/// How long arc's description, a preflight or a run may take before a test calls it hung: a
/// debug build of this binary starting several times on a loaded machine.
const PATIENCE: Duration = Duration::from_secs(180);

/// The variable arc reads its asset store's folder from.
const ASSETS_DIR_VAR: &str = "ARCFORM_ASSETS_DIR";
/// The variable that points arc at a catalogue other than its own.
const ASSETS_CATALOGUE_VAR: &str = "ARCFORM_ASSETS_CATALOGUE";

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        agent_protocol::arc_stores();
        let root = std::env::temp_dir().join(format!("bf-op-matching-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("scratch root");
        root
    })
}

static ENV_LOCK: Mutex<()> = Mutex::new(());

/// A scratch folder for `test` with the window's configuration, Protocols and asset store
/// pointed inside it. The asset store starts empty and arc reads its own catalogue.
#[must_use = "the environment isolation guard must live for the whole test"]
fn isolate(test: &str) -> (MutexGuard<'static, ()>, PathBuf) {
    let held = ENV_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let root = scratch().join(test);
    let _ = std::fs::remove_dir_all(&root);
    for sub in ["config", "protocols", "history", "assets"] {
        std::fs::create_dir_all(root.join(sub)).expect("a scratch folder");
    }
    std::env::set_var(startup::CONFIG_DIR_VAR, root.join("config"));
    std::env::set_var(protocols_dir::PROTOCOLS_DIR_VAR, root.join("protocols"));
    std::env::set_var(ASSETS_DIR_VAR, root.join("assets"));
    std::env::remove_var(ASSETS_CATALOGUE_VAR);
    std::env::remove_var("ARCFORM_AUTO_DOWNLOAD_MAX_BYTES");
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
    /// A window over the data file `csv`, with the grid's cursor on column `col`.
    fn over(csv: &Path, history: &Path, col: usize) -> Self {
        use_own_preview_gate_on_this_thread();
        let boot = Boot::data_file(&csv.to_string_lossy()).expect("the data file opens");
        let app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
            .running_with(Some(runner()))
            .keeping_history(Some(brightfield_protocol::HistoryStore::At(
                history.to_path_buf(),
            )));
        let mut win = Self {
            app,
            ctx: egui::Context::default(),
            time: 0.0,
            last_text: Vec::new(),
        };
        win.settle();
        win.app.chart_doc_mut().grid_cursor = Some(GridCursor { row: 0, col });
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
        for _ in 0..4 {
            self.run(Vec::new());
        }
    }

    /// Whether the last frame drew text holding `needle`.
    fn saw(&self, needle: &str) -> bool {
        self.last_text.iter().any(|(_, text)| text.contains(needle))
    }

    /// Frames until `done`, failing with `what` after [`PATIENCE`].
    fn until(&mut self, what: &str, mut done: impl FnMut(&MeridianApp) -> bool) {
        let start = Instant::now();
        while !done(&self.app) {
            assert!(
                start.elapsed() < PATIENCE,
                "{what} did not come within {PATIENCE:?}; said={:?}",
                self.app.operation_said()
            );
            std::thread::sleep(Duration::from_millis(20));
            self.run(Vec::new());
        }
        self.settle();
    }

    /// Opens the palette, types `words` and takes the first row, then waits for the operator
    /// form `op_ref` to open.
    fn open_form_from_palette(&mut self, words: &str, op_ref: &str) {
        self.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
        self.settle();
        assert_eq!(self.app.open_overlay(), Some("palette"));
        self.run(vec![egui::Event::Text(words.to_string())]);
        self.settle();
        self.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
        self.until("the operator form", |app| app.making_operator().is_some());
        let making = self.app.making_operator().expect("the form is open");
        assert_eq!(making.mode, OperatorFormMode::Create);
        assert_eq!(
            making.draft.op_ref, op_ref,
            "the palette's first row for {words:?}"
        );
    }

    /// The open draft's text value under `key`.
    fn draft_text(&self, key: &str) -> Option<String> {
        self.app
            .making_operator()
            .expect("the form is open")
            .draft
            .with
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// Sets the open draft's `key` and checks the draft again, as an edit in the form does.
    fn set(&mut self, key: &str, value: Value) {
        let making = self.app.making_operator_mut().expect("the form is open");
        making.draft.with.insert(key.to_string(), value);
        making.revalidate();
    }

    fn can_keep(&self) -> bool {
        self.app
            .making_operator()
            .expect("the form is open")
            .can_keep()
    }

    /// Enter keeps the draft, then Cmd+S saves it; the manifest's text is returned.
    fn keep_and_save(&mut self, folder: &Path) -> String {
        let making = self.app.making_operator().expect("the form is open");
        assert!(
            making.can_keep(),
            "the draft must pass before Enter: {:?}",
            making.first_fault()
        );
        self.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
        self.settle();
        assert!(
            self.app.making_operator().is_none(),
            "Enter keeps the draft and closes the form"
        );
        self.run(vec![press(egui::Key::S, egui::Modifiers::COMMAND)]);
        self.settle();
        std::fs::read_to_string(folder.join(arc::spec::MANIFEST_FILENAME))
            .expect("Save writes arcform.yaml")
    }

    /// Runs the Protocol and waits for the run to end.
    fn run_protocol(&mut self) {
        let ctx = self.ctx.clone();
        assert!(self.app.run_protocol(&ctx), "Run is taken");
        self.until("the run to end", |app| {
            !app.run_in_progress() && !app.secret_work_pending() && !app.asset_work_pending()
        });
    }
}

/// A `data` folder under `root` holding `file` with `text`: the folder and the file's path.
fn data_file(root: &Path, file: &str, text: &str) -> (PathBuf, PathBuf) {
    let folder = root.join("data");
    std::fs::create_dir_all(&folder).expect("data dir");
    let path = folder.join(file);
    std::fs::write(&path, text).expect("the data file");
    (folder, path)
}

/// Each row of `sql` over the Protocol's database as its columns joined with `|`, a NULL as `-`.
fn rows(folder: &Path, sql: &str) -> Vec<String> {
    let manifest = arc::spec::Manifest::load(folder).expect("the manifest loads");
    let db = manifest
        .db_path(folder)
        .expect("the manifest names a database");
    assert!(db.is_file(), "the run wrote {}", db.display());
    let conn = duckdb::Connection::open(&db).expect("the Protocol's database opens");
    let mut stmt = conn
        .prepare(&format!(
            "SELECT concat_ws('|', *COLUMNS(lambda c: true)) FROM \
             (SELECT coalesce(COLUMNS(*)::VARCHAR, '-') FROM ({sql}))"
        ))
        .expect("the query prepares");
    stmt.query_map([], |row| row.get(0))
        .expect("the query runs")
        .map(|row| row.expect("a row"))
        .collect()
}

#[test]
fn names_and_phone_numbers_are_found_kept_saved_and_run() {
    let (_held, root) = isolate("standardise_contact");
    let (folder, csv) = data_file(
        &root,
        "people.csv",
        "id,full_name,phone\n\
         1,DR. JOHN QUINCY PUBLIC JR.,(02) 9374 4000\n\
         2,\"van der Berg, Anna\",+44 20 7031 3000\n\
         3,12345,call me\n",
    );
    let mut win = Window::over(&csv, &root.join("history"), 0);

    win.open_form_from_palette("E.164", "standardise_contact@1");
    assert_eq!(win.draft_text("input").as_deref(), Some("people"));
    assert_eq!(win.draft_text("output").as_deref(), Some("people_contacts"));
    assert_eq!(win.draft_text("name_column").as_deref(), Some("full_name"));
    assert_eq!(win.draft_text("phone_column").as_deref(), Some("phone"));
    assert_eq!(win.draft_text("phone_region"), None, "no region is assumed");
    assert!(win.can_keep(), "the proposed columns pass arc's check");

    // A region arc does not know is refused; Australia's is taken.
    win.set("phone_region", json!("Atlantis"));
    assert!(!win.can_keep(), "an unknown region must not keep");
    win.set("phone_region", json!("AU"));

    let manifest = win.keep_and_save(&folder);
    assert!(
        manifest.contains("op: standardise_contact@1")
            && manifest.contains("name_column: full_name")
            && manifest.contains("phone_region: AU"),
        "{manifest}"
    );

    win.run_protocol();
    assert_eq!(
        rows(
            &folder,
            "SELECT id, name_title, name_given, name_family, phone_e164, phone_valid \
             FROM people_contacts ORDER BY id"
        ),
        [
            "1|Dr.|John|Public|+61293744000|true",
            "2|-|Anna|van der Berg|+442070313000|true",
            "3|-|-|-|-|false",
        ]
    );
}

/// One request the stub service received: its path and the queries it carried.
struct Asked {
    path: String,
    queries: Value,
}

/// A reconciliation service on this machine, answering each batch from [`known`].
struct Service {
    url: String,
    host: String,
    asked: Arc<Mutex<Vec<Asked>>>,
}

/// `text` with `application/x-www-form-urlencoded` escapes undone.
fn form_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'+' => out.push(b' '),
            b'%' if at + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[at + 1..at + 3]).expect("two hex digits");
                out.push(u8::from_str_radix(hex, 16).expect("a percent escape"));
                at += 2;
            }
            other => out.push(other),
        }
        at += 1;
    }
    String::from_utf8(out).expect("the form is UTF-8")
}

impl Service {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a local service");
        let host = listener.local_addr().expect("a local address").to_string();
        let url = format!("http://{host}/reconcile");
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&asked);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().expect("clone the stream"));
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() {
                    continue;
                }
                let path = line.split(' ').nth(1).unwrap_or_default().to_string();
                let mut headers = HashMap::new();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).is_err() {
                        break;
                    }
                    let Some((name, value)) = line.trim_end().split_once(": ") else {
                        break;
                    };
                    headers.insert(name.to_ascii_lowercase(), value.to_string());
                }
                let length: usize = headers
                    .get("content-length")
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0);
                let mut body = vec![0; length];
                if reader.read_exact(&mut body).is_err() {
                    continue;
                }
                let body = String::from_utf8_lossy(&body).into_owned();
                let queries = body
                    .split('&')
                    .filter_map(|pair| pair.split_once('='))
                    .find(|(key, _)| *key == "queries")
                    .map(|(_, value)| form_decode(value))
                    .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                    .unwrap_or(Value::Null);
                let reply = known(&queries).to_string();
                seen.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(Asked { path, queries });
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{reply}",
                    reply.len()
                );
            }
        });
        Self { url, host, asked }
    }
}

/// What the stub knows: an outright match, a tie, and nothing.
fn known(queries: &Value) -> Value {
    let candidate = |id: &str, name: &str, score: f64| {
        json!({ "id": id, "name": name, "score": score, "match": false,
                "type": [{ "id": "Q66344", "name": "central bank" }] })
    };
    let Some(queries) = queries.as_object() else {
        return json!({});
    };
    queries
        .iter()
        .map(|(key, query)| {
            let result = match query["query"].as_str().unwrap_or_default() {
                "Bundesbank" => json!([
                    candidate("Q2", "Bundesbank building", 71.0),
                    candidate("Q1", "Deutsche Bundesbank", 98.5),
                ]),
                "First Bank" => json!([
                    candidate("Q4", "First Bank", 100.0),
                    candidate("Q5", "First Bank", 100.0),
                ]),
                _ => json!([]),
            };
            (key.clone(), json!({ "result": result }))
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

#[test]
fn a_column_is_matched_to_a_reference_service_found_kept_saved_and_run() {
    let (_held, root) = isolate("reconcile");
    let (folder, csv) = data_file(
        &root,
        "banks.csv",
        "id,bank\n1,Bundesbank\n2,First Bank\n3,Zzqq\n",
    );
    let service = Service::start();
    let mut win = Window::over(&csv, &root.join("history"), 1);

    win.open_form_from_palette("Wikidata", "reconcile@1");
    assert_eq!(win.draft_text("input").as_deref(), Some("banks"));
    assert_eq!(win.draft_text("column").as_deref(), Some("bank"));
    assert_eq!(win.draft_text("output").as_deref(), Some("banks_matched"));
    assert_eq!(win.draft_text("service"), None, "no service is proposed");
    assert!(
        !win.can_keep(),
        "a draft with no service and no threshold must not keep"
    );
    win.settle();
    assert!(
        win.saw("Sends the values of bank to the service named below."),
        "the note names the column before a service is given"
    );

    win.set("service", json!(service.url));
    win.set("threshold", json!(90));
    win.settle();
    assert!(
        win.saw(&format!("Sends the values of bank to {}.", service.host)),
        "the note names the host the values go to"
    );
    assert!(
        service
            .asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty(),
        "the form asks the service nothing"
    );

    let manifest = win.keep_and_save(&folder);
    assert!(
        manifest.contains("op: reconcile@1") && manifest.contains(&service.url),
        "{manifest}"
    );
    assert!(
        service
            .asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty(),
        "keeping and saving ask the service nothing"
    );

    // A preview run, as the window makes for a table no run has reached, leaves the step
    // to Run: it sends nothing and makes no table of matches.
    brightfield_shell::own_files::run_preview(&folder, &runner()).expect("the preview runs");
    assert!(
        service
            .asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty(),
        "a preview run asks the service nothing"
    );
    assert_eq!(
        rows(
            &folder,
            "SELECT count(*) FROM information_schema.tables WHERE table_name = 'banks_matched'"
        ),
        ["0"]
    );

    win.run_protocol();
    assert_eq!(
        rows(
            &folder,
            "SELECT id, match_status, match_id, match_name FROM banks_matched ORDER BY id"
        ),
        [
            "1|matched|Q1|Deutsche Bundesbank",
            "2|review|Q4|First Bank",
            "3|none|-|-",
        ]
    );
    let asked = service.asked.lock().unwrap_or_else(PoisonError::into_inner);
    assert!(!asked.is_empty(), "the run asked the service");
    let mut values: Vec<String> = asked
        .iter()
        .inspect(|request| assert_eq!(request.path, "/reconcile"))
        .filter_map(|request| request.queries.as_object())
        .flat_map(|queries| queries.values())
        .filter_map(|query| query["query"].as_str().map(str::to_string))
        .collect();
    values.sort();
    assert_eq!(values, ["Bundesbank", "First Bank", "Zzqq"]);
}

/// A data file of addresses from three countries, one to a line.
const ADDRESSES: &str = "id,address\n\
     1,\"781 Franklin Ave Crown Heights Brooklyn NY 11216 USA\"\n\
     2,\"Quatre vingt douze Ave des Champs-Élysées, 75008 Paris, France\"\n\
     3,\"221B Baker Street, London NW1 6XE, United Kingdom\"\n";

/// Opens the addresses, finds the form by `libpostal`, keeps and saves it.
fn saved_international_form(root: &Path) -> (PathBuf, Window) {
    let (folder, csv) = data_file(root, "suppliers.csv", ADDRESSES);
    let mut win = Window::over(&csv, &root.join("history"), 1);
    win.open_form_from_palette("libpostal", "parse_international_address@1");
    assert_eq!(win.draft_text("input").as_deref(), Some("suppliers"));
    assert_eq!(win.draft_text("column").as_deref(), Some("address"));
    assert_eq!(
        win.draft_text("output").as_deref(),
        Some("suppliers_addressed")
    );
    win.settle();
    assert!(
        win.saw("Needs the libpostal address model"),
        "the form says what the step needs: {MODEL_NOTE}"
    );
    let manifest = win.keep_and_save(&folder);
    assert!(
        manifest.contains("op: parse_international_address@1"),
        "{manifest}"
    );
    (folder, win)
}

#[test]
fn international_addresses_say_what_a_run_downloads_before_it_starts() {
    let (_held, root) = isolate("parse_international_address");
    let assets = root.join("assets");
    let (folder, mut win) = saved_international_form(&root);

    // Once saved, the band over the canvas names the pack and its download size.
    win.until("the saved step's pack check", |app| {
        !app.asset_work_pending() && app.missing_packs_banner().is_some()
    });
    let banner = win.app.missing_packs_banner().expect("the band is up");
    assert!(
        banner.contains("International addresses (libpostal)"),
        "the band names the pack as arc's catalogue does: {banner}"
    );
    assert!(
        banner.contains("MB") || banner.contains("GB"),
        "the band says how large the download is: {banner}"
    );
    assert_eq!(win.app.open_overlay(), None, "saving raises no sheet");

    // Run asks before anything is downloaded.
    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "Run is taken");
    win.until("the confirmation sheet", |app| {
        app.open_overlay() == Some("asset-confirm")
    });
    let sheet = win.app.asset_confirm_sheet().expect("the sheet is open");
    assert_eq!(sheet.packs.len(), 1, "one pack: {:?}", sheet.packs);
    let pack = &sheet.packs[0];
    assert_eq!(pack.pack_id, "libpostal");
    assert_eq!(pack.name, "International addresses (libpostal)");
    assert!(
        pack.download_bytes > 500_000_000,
        "a download of hundreds of megabytes: {}",
        pack.download_bytes
    );
    assert!(
        pack.unpacked_bytes > pack.download_bytes,
        "it takes more room unpacked: {} over {}",
        pack.unpacked_bytes,
        pack.download_bytes
    );
    assert!(
        pack.steps
            .iter()
            .any(|step| step.contains("suppliers_addressed")),
        "the sheet names the step that reads it: {:?}",
        pack.steps
    );
    assert_eq!(sheet.assets_root, assets);
    win.run(Vec::new());
    for words in ["International addresses (libpostal)", "Download & run"] {
        assert!(win.saw(words), "the sheet says {words}");
    }

    // Cancel downloads nothing and leaves the Protocol unrun.
    win.app
        .answer_asset_confirm(&ctx, AssetConfirmAction::Cancel);
    win.until("the sheet to close", |app| {
        app.open_overlay().is_none() && !app.asset_work_pending() && !app.run_in_progress()
    });
    assert!(
        !assets.join("packs").join("libpostal").exists(),
        "nothing was downloaded"
    );
    let manifest = arc::spec::Manifest::load(&folder).expect("the manifest loads");
    let db = manifest
        .db_path(&folder)
        .expect("the manifest names a database");
    let made = db.is_file()
        && duckdb::Connection::open(&db)
            .and_then(|conn| {
                conn.query_row(
                    "SELECT count(*) FROM information_schema.tables \
                     WHERE table_name = 'suppliers_addressed'",
                    [],
                    |row| row.get::<_, i64>(0),
                )
            })
            .is_ok_and(|n| n > 0);
    assert!(!made, "the step did not run");
    assert!(
        win.app.missing_packs_banner().is_some(),
        "the band is back after Cancel"
    );

    // The Protocol still opens, and its previews still run, with the step saved and the
    // pack absent: a preview leaves the step to Run, where arc would refuse the whole run.
    assert_eq!(
        brightfield_shell::own_files::run_preview_for_open(&folder, &runner()),
        Ok(None),
        "the open's preview runs over the other tables"
    );
    assert_eq!(
        brightfield_shell::own_files::run_preview(&folder, &runner()),
        Ok(())
    );
    assert_eq!(rows(&folder, "SELECT count(*) FROM suppliers"), ["3"]);
    assert!(
        !assets.join("packs").join("libpostal").exists(),
        "a preview downloads nothing"
    );
}

/// Runs the saved international address step with libpostal's real model, read from the store
/// `ARCFORM_ASSETS_DIR` names, or arc's own store when it is unset.
///
/// It downloads nothing: with the pack absent, Run raises the confirmation sheet and this test
/// fails saying so. Install the pack first (`arc assets pull libpostal`, 763 MB), then run
/// `cargo nextest run -p brightfield-shell --test shell --run-ignored only
/// operator_matching_forms::international_addresses_run_with_the_real_model`.
/// `scripts/nightly-network.sh` does both each night.
#[test]
#[ignore = "needs the libpostal pack installed; scripts/nightly-network.sh runs it"]
fn international_addresses_run_with_the_real_model() {
    let store = std::env::var_os(ASSETS_DIR_VAR);
    let (_held, root) = isolate("parse_international_address_real");
    // `isolate` points arc at an empty store; this test reads the real one.
    match &store {
        Some(dir) => std::env::set_var(ASSETS_DIR_VAR, dir),
        None => std::env::remove_var(ASSETS_DIR_VAR),
    }
    let (folder, mut win) = saved_international_form(&root);

    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "Run is taken");
    win.until("the run to end or the sheet to ask", |app| {
        app.open_overlay() == Some("asset-confirm")
            || (!app.run_in_progress() && !app.asset_work_pending() && !app.run_outstanding())
    });
    assert_ne!(
        win.app.open_overlay(),
        Some("asset-confirm"),
        "the libpostal pack is not installed in {:?}: run `arc assets pull libpostal` first",
        store
    );
    // libpostal labels Brooklyn a district of a city this address does not name, so the first
    // row's city is empty and its borough is in `address_city_district`.
    assert_eq!(
        rows(
            &folder,
            "SELECT id, address_city_district, address_city, address_postcode, address_country \
             FROM suppliers_addressed ORDER BY id"
        ),
        [
            "1|brooklyn|-|11216|usa",
            "2|-|paris|75008|france",
            "3|-|london|nw1 6xe|united kingdom",
        ]
    );
    std::env::set_var(ASSETS_DIR_VAR, root.join("assets"));
}

/// A Splink settings file that blocks on postcode and compares names, taking its `m` and `u`
/// probabilities as given.
///
/// The prior is one match in ten pairs, odds of 1 to 9. Names that agree multiply the odds by
/// 0.9 / 0.05 = 18, which makes them 2 to 1: a probability of 2/3, over the form's threshold of
/// 0.5. Names that differ multiply them by 0.1 / 0.95, a probability of about 0.01, under it.
const SPLINK_MODEL: &str = r#"{
  "link_type": "link_only",
  "unique_id_column_name": "unique_id",
  "probability_two_random_records_match": 0.1,
  "blocking_rules_to_generate_predictions": ["l.postcode = r.postcode"],
  "comparisons": [{
    "output_column_name": "name",
    "comparison_levels": [
      {"sql_condition": "\"name_l\" IS NULL OR \"name_r\" IS NULL", "is_null_level": true},
      {"sql_condition": "\"name_l\" = \"name_r\"", "m_probability": 0.9, "u_probability": 0.05},
      {"sql_condition": "ELSE", "m_probability": 0.1, "u_probability": 0.95}
    ]
  }]
}"#;

fn write_parquet(path: &Path, values: &str) {
    std::fs::create_dir_all(path.parent().expect("a parent folder")).expect("the folder");
    let conn = duckdb::Connection::open_in_memory().expect("an in-memory database");
    conn.execute_batch(&format!(
        "CREATE TABLE t AS SELECT * FROM (VALUES {values}) v(unique_id, name, postcode);\
         COPY t TO '{}' (FORMAT parquet)",
        path.display()
    ))
    .expect("the Parquet file is written");
}

/// Opens a Protocol holding two Parquet inputs and a model file, finds the Splink form from the
/// palette, fills it, and keeps and saves it.
fn saved_splink_form(root: &Path) -> (PathBuf, Window) {
    let (folder, csv) = data_file(root, "people.csv", "id,name\n1,ann\n2,bob\n");
    write_parquet(
        &folder.join("build/left.parquet"),
        "(1, 'ann', 'x'), (2, 'bob', 'y')",
    );
    write_parquet(
        &folder.join("build/right.parquet"),
        "(10, 'ann', 'x'), (20, 'zed', 'z'), (30, 'cat', 'x')",
    );
    std::fs::create_dir_all(folder.join("models")).expect("models dir");
    std::fs::write(folder.join("models/match.json"), SPLINK_MODEL).expect("the model file");
    let mut win = Window::over(&csv, &root.join("history"), 0);

    win.open_form_from_palette("Score record pairs with Splink", "splink@1");
    {
        let making = win.app.making_operator().expect("the form is open");
        assert_eq!(
            making.draft.with.get("inputs"),
            Some(&json!([{ "role": "", "path": "" }])),
            "the form opens on one empty input"
        );
        assert_eq!(making.draft.step_name, "score_pairs");
    }
    assert_eq!(
        win.draft_text("out").as_deref(),
        Some("build/matches.parquet")
    );
    assert!(!win.can_keep(), "an input with no path must not keep");
    win.settle();
    for words in ["inputs", "model", "threshold_match_probability"] {
        assert!(win.saw(words), "the form draws {words}");
    }

    win.set(
        "inputs",
        json!([
            { "role": "left", "path": "build/left.parquet" },
            { "role": "right", "path": "build/right.parquet" },
        ]),
    );
    win.set("model", json!("models/match.json"));
    win.set("threshold_match_probability", json!(0.5));
    assert!(win.can_keep(), "the filled draft passes arc's check");

    // arc takes one threshold or the other. Its refusal names no field, so the form says it
    // below the fields.
    win.set("threshold_match_weight", json!(2.0));
    assert!(!win.can_keep(), "both thresholds set must not keep");
    let unmatched = win
        .app
        .making_operator()
        .expect("the form is open")
        .unmatched_faults();
    assert!(
        unmatched.iter().any(|fault| fault.contains("threshold")),
        "arc's refusal is among the faults that name no field: {unmatched:?}"
    );
    win.settle();
    assert!(
        unmatched.iter().any(|fault| win.saw(fault)),
        "the refusal is drawn: {unmatched:?}"
    );
    {
        let making = win.app.making_operator_mut().expect("the form is open");
        making.draft.with.remove("threshold_match_weight");
        making.revalidate();
    }

    let manifest = win.keep_and_save(&folder);
    assert!(
        manifest.contains("op: splink@1")
            && manifest.contains("role: left")
            && manifest.contains("path: build/right.parquet")
            && manifest.contains("model: models/match.json")
            && manifest.contains("threshold_match_probability: 0.5")
            && manifest.contains("out: build/matches.parquet"),
        "{manifest}"
    );
    assert!(
        !manifest.contains("threshold_match_weight"),
        "the cleared threshold is not saved:\n{manifest}"
    );
    (folder, win)
}

#[test]
fn splink_is_found_filled_kept_and_saved() {
    let (_held, root) = isolate("splink");
    let (folder, _win) = saved_splink_form(&root);
    arc::spec::Manifest::load(&folder).expect("arc loads what Save wrote");
    let saved = std::fs::read_to_string(folder.join(arc::spec::MANIFEST_FILENAME)).unwrap();
    assert!(
        saved.contains("name: score_pairs"),
        "the saved manifest holds the step:\n{saved}"
    );
}

/// Runs the saved Splink step for real: arc starts `uv`, which resolves Splink from the
/// network on first use. Run it with `cargo nextest run -p brightfield-shell --test shell
/// --run-ignored only operator_matching_forms::splink_runs_and_writes_the_scored_pairs`;
/// `scripts/nightly-network.sh` runs it each night.
#[test]
#[ignore = "needs `uv` and resolves Splink from the network; scripts/nightly-network.sh runs it"]
fn splink_runs_and_writes_the_scored_pairs() {
    let uv = std::process::Command::new("uv")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success());
    assert!(uv, "`uv` must be on PATH to run Splink");
    let (_held, root) = isolate("splink_run");
    let (folder, mut win) = saved_splink_form(&root);

    win.run_protocol();
    let out = folder.join("build/matches.parquet");
    assert!(out.is_file(), "the run wrote {}", out.display());
    let conn = duckdb::Connection::open_in_memory().expect("an in-memory database");
    let pairs: Vec<(i64, i64, f64)> = conn
        .prepare(&format!(
            "SELECT unique_id_l, unique_id_r, match_probability FROM read_parquet('{}') \
             ORDER BY unique_id_l, unique_id_r",
            out.display()
        ))
        .expect("the query prepares")
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .expect("the query runs")
        .map(|row| row.expect("a pair"))
        .collect();
    // Two pairs share a postcode. The threshold keeps the one whose names agree and drops
    // `(1, 30)`, whose names differ.
    let [(1, 10, probability)] = pairs[..] else {
        panic!("one pair is kept, (1, 10): {pairs:?}");
    };
    assert!(
        (probability - 2.0 / 3.0).abs() < 1e-6,
        "the pair is scored from the model's own figures: {probability}"
    );
}
