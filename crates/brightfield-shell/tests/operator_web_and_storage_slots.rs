//! End-to-end window tests for the six web, REST API, and cloud-storage
//! operator forms (`http_fetch`, `html_link_discover`, `dlt`, `opendal_fetch`,
//! `opendal_list`, and `opendal_put`): palette discovery, Destination modal
//! remote start for `opendal_put`, Keychain secret & credential-set picking
//! with explicit per-Protocol bindings, keep, save, and offline loopback
//! `arc run` execution.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use brightfield_shell::data_grid::{use_own_preview_gate_on_this_thread, GridCursor};
use brightfield_shell::design::Mode;
use brightfield_shell::operator_ui::http_fetch;
use brightfield_shell::protocol::OFFLINE_VAR;
use brightfield_shell::run::Runner;
use brightfield_shell::secrets::{CredentialsVault, GroupTemplate, MemorySecretStore, SecretStore};
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_shell::{protocols_dir, startup};

use crate::support::agent_protocol;
use crate::support::harness::{collect_text, press, runner};

const DESCRIBE_PATIENCE: Duration = Duration::from_secs(120);
const RUN_PATIENCE: Duration = Duration::from_secs(120);

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        agent_protocol::arc_stores();
        let root = std::env::temp_dir().join(format!("bf-op-web-storage-{}", std::process::id()));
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
                egui::vec2(1440.0, 2200.0),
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

    fn palette_confirm(&mut self, query: &str) {
        self.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
        self.settle();
        assert_eq!(self.app.open_overlay(), Some("palette"));
        self.run(vec![egui::Event::Text(query.to_string())]);
        self.settle();
        self.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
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

    fn wait_for_overlay(&mut self, name: &str) {
        let start = Instant::now();
        while self.app.open_overlay() != Some(name) {
            assert!(
                start.elapsed() < DESCRIBE_PATIENCE,
                "overlay {name:?} did not open within {DESCRIBE_PATIENCE:?}; overlay={:?} said={:?}",
                self.app.open_overlay(),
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

struct RawHttpRequest {
    method: String,
    target: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

/// Read one HTTP/1.1 request head + body (supporting `Content-Length` and
/// `Transfer-Encoding: chunked`) from `stream`.
fn read_http_request(reader: &mut BufReader<std::net::TcpStream>) -> Option<RawHttpRequest> {
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).ok()? == 0 {
        return None;
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();

    let mut headers = BTreeMap::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let mut body = Vec::new();
    if headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    {
        loop {
            let mut size_line = String::new();
            if reader.read_line(&mut size_line).ok()? == 0 {
                break;
            }
            let hex = size_line.split(';').next().unwrap_or("").trim();
            let size = usize::from_str_radix(hex, 16).unwrap_or(0);
            if size == 0 {
                let mut trailer = String::new();
                let _ = reader.read_line(&mut trailer);
                break;
            }
            let mut chunk = vec![0u8; size];
            reader.read_exact(&mut chunk).ok()?;
            body.extend_from_slice(&chunk);
            let mut crlf = [0u8; 2];
            let _ = reader.read_exact(&mut crlf);
        }
    } else if let Some(len) = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
    {
        body.resize(len, 0);
        if len > 0 {
            reader.read_exact(&mut body).ok()?;
        }
    }

    Some(RawHttpRequest {
        method,
        target,
        headers,
        body,
    })
}

#[derive(Clone, Debug)]
struct RecordedHttpRequest {
    method: String,
    target: String,
    headers: BTreeMap<String, String>,
    body: String,
}

/// Start an offline loopback HTTP server serving GET CSV, POST API (checking
/// `Authorization`), and an HTML index page for `html_link_discover`.
fn spawn_web_server() -> (String, Arc<Mutex<Vec<RecordedHttpRequest>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback web server");
    let base = format!("http://{}", listener.local_addr().expect("local addr"));
    let log = Arc::new(Mutex::new(Vec::new()));
    let log_bg = Arc::clone(&log);

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
            let Some(RawHttpRequest {
                method,
                target,
                headers,
                body: body_bytes,
            }) = read_http_request(&mut reader)
            else {
                continue;
            };
            let body_str = String::from_utf8_lossy(&body_bytes).into_owned();
            log_bg.lock().unwrap().push(RecordedHttpRequest {
                method: method.clone(),
                target: target.clone(),
                headers: headers.clone(),
                body: body_str.clone(),
            });

            let (status, content_type, reply) = match (method.as_str(), target.as_str()) {
                ("GET", "/data/prices.csv") => (
                    "200 OK",
                    "text/csv",
                    "item,price\napple,3\npear,5\n".to_string(),
                ),
                ("POST", "/api/submit") => {
                    if headers.get("authorization").map(String::as_str)
                        == Some("Bearer secret-web-token-99")
                        && body_str == r#"{"query":"all"}"#
                    {
                        (
                            "200 OK",
                            "application/json",
                            r#"{"accepted":true,"rows":2}"#.to_string(),
                        )
                    } else {
                        ("401 Unauthorized", "text/plain", "unauthorized".to_string())
                    }
                }
                ("GET", "/index.html") => (
                    "200 OK",
                    "text/html",
                    r#"<html><body>
                        <a href="/files/report-2026.csv">2026</a>
                        <a href="/files/notes.txt">Notes</a>
                        <a href="/files/report-2025.csv">2025</a>
                    </body></html>"#
                        .to_string(),
                ),
                _ => ("404 Not Found", "text/plain", "not found".to_string()),
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
        }
    });

    (base, log)
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

struct S3ServerHandle {
    endpoint: String,
    objects: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    auth_headers: Arc<Mutex<Vec<String>>>,
}

/// Start an offline in-memory S3-compatible loopback server supporting `PUT`,
/// `HEAD`, `GET`, and `ListObjectsV2` (`list-type=2`) over path-style URLs.
fn spawn_s3_server() -> S3ServerHandle {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback s3 server");
    let endpoint = format!("http://{}", listener.local_addr().expect("local addr"));
    let objects: Arc<Mutex<BTreeMap<String, Vec<u8>>>> = Arc::new(Mutex::new(BTreeMap::new()));
    let auth_headers: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let objects_bg = Arc::clone(&objects);
    let auth_bg = Arc::clone(&auth_headers);

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
            let Some(RawHttpRequest {
                method,
                target,
                headers,
                body,
            }) = read_http_request(&mut reader)
            else {
                continue;
            };
            if let Some(auth) = headers.get("authorization") {
                auth_bg.lock().unwrap().push(auth.clone());
            }

            let (raw_path, query) = target.split_once('?').unwrap_or((&target, ""));
            let trimmed = raw_path.trim_start_matches('/');
            let (bucket, key) = trimmed.split_once('/').unwrap_or((trimmed, ""));
            let full_key = format!("{bucket}/{key}");

            match method.as_str() {
                "PUT" if !key.is_empty() => {
                    objects_bg.lock().unwrap().insert(full_key, body);
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nETag: \"deadbeef\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                }
                "HEAD" if !key.is_empty() => {
                    let guard = objects_bg.lock().unwrap();
                    if let Some(data) = guard.get(&full_key) {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nETag: \"deadbeef\"\r\nContent-Length: {}\r\n\
                             Last-Modified: Sat, 26 Dec 2026 00:00:00 GMT\r\nConnection: close\r\n\r\n",
                            data.len()
                        );
                    } else {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                    }
                }
                "GET" if query.contains("list-type=2") => {
                    let prefix = query
                        .split('&')
                        .find_map(|kv| kv.strip_prefix("prefix="))
                        .map(percent_decode)
                        .unwrap_or_default();
                    let guard = objects_bg.lock().unwrap();
                    let bucket_prefix = format!("{bucket}/");
                    let mut contents = String::new();
                    let mut count = 0usize;
                    for (k, data) in guard.iter() {
                        let Some(rel) = k.strip_prefix(&bucket_prefix) else {
                            continue;
                        };
                        if !rel.starts_with(&prefix) {
                            continue;
                        }
                        count += 1;
                        contents.push_str(&format!(
                            "<Contents><Key>{rel}</Key>\
                             <LastModified>2026-12-26T00:00:00.000Z</LastModified>\
                             <ETag>\"deadbeef\"</ETag><Size>{}</Size></Contents>",
                            data.len()
                        ));
                    }
                    let xml = format!(
                        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
                         <ListBucketResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
                         <Name>{bucket}</Name><Prefix>{prefix}</Prefix>\
                         <KeyCount>{count}</KeyCount><MaxKeys>1000</MaxKeys>\
                         <IsTruncated>false</IsTruncated>{contents}</ListBucketResult>"
                    );
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/xml\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{xml}",
                        xml.len()
                    );
                }
                "GET" if !key.is_empty() => {
                    let guard = objects_bg.lock().unwrap();
                    if let Some(data) = guard.get(&full_key) {
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nETag: \"deadbeef\"\r\nContent-Length: {}\r\n\
                             Connection: close\r\n\r\n",
                            data.len()
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(data);
                    } else {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                    }
                }
                _ => {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                }
            }
        }
    });

    S3ServerHandle {
        endpoint,
        objects,
        auth_headers,
    }
}

#[test]
fn http_fetch_get_post_with_secret_header_and_html_link_discover_run_end_to_end() {
    let (_held, root) = isolate("web_fetch_and_discover_e2e");
    let folder = root.join("data");
    std::fs::create_dir_all(&folder).expect("data dir");
    let csv = folder.join("seed.csv");
    std::fs::write(&csv, "id\n1\n").expect("seed.csv");

    let (base_url, requests) = spawn_web_server();

    let secret_plaintext = "secret-web-token-99";
    let store: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    let index_path = root.join("config").join("credentials.json");
    let mut vault =
        CredentialsVault::load(index_path.clone(), Arc::clone(&store)).expect("credentials vault");
    let token_entry = vault
        .add_single(
            "Web API Token",
            Some("WEB_API_TOKEN".to_string()),
            secret_plaintext,
        )
        .expect("add single secret");

    let boot = Boot::data_file(&csv.to_string_lossy()).expect("open seed.csv");
    let mut win = Window::over(boot, &root.join("history"), runner(), Some(vault));
    win.app.chart_doc_mut().grid_cursor = Some(GridCursor { row: 0, col: 0 });
    win.settle();

    // 1. Start `http_fetch` from the command palette for a GET download.
    win.palette_confirm("http_fetch");
    win.wait_for_operator_form();
    {
        let making = win.app.making_operator_mut().expect("http_fetch form");
        assert_eq!(making.draft.op_ref, "http_fetch@1");
        making.draft.with.insert(
            "url".to_string(),
            serde_json::json!(format!("{base_url}/data/prices.csv")),
        );
        making
            .draft
            .with
            .insert("out".to_string(), serde_json::json!("raw/prices.csv"));
        making.revalidate();
        assert!(making.can_keep(), "{:?}", making.first_fault());
    }
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::COMMAND)]);
    win.settle();
    assert!(win.app.making_operator().is_none());

    // Save the GET step so starting a second `http_fetch` creates a new POST step
    // rather than reopening the unsaved GET step in front for correction.
    win.cmd_s();

    // 2. Start `html_link_discover` from the palette by its plain-English title.
    win.palette_confirm("Discover links");
    win.wait_for_operator_form();
    {
        let making = win
            .app
            .making_operator_mut()
            .expect("html_link_discover form");
        assert_eq!(making.draft.op_ref, "html_link_discover@1");
        making.draft.with.insert(
            "url".to_string(),
            serde_json::json!(format!("{base_url}/index.html")),
        );
        making
            .draft
            .with
            .insert("pattern".to_string(), serde_json::json!(r"\.csv$"));
        making
            .draft
            .with
            .insert("out".to_string(), serde_json::json!("raw/csv_links.txt"));
        making.revalidate();
        assert!(making.can_keep(), "{:?}", making.first_fault());
    }
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::COMMAND)]);
    win.settle();
    assert!(win.app.making_operator().is_none());

    // 3. Start `http_fetch` again for a POST request with inline body and bound `headers_env`.
    win.palette_confirm("http_fetch");
    win.wait_for_operator_form();
    {
        let making = win.app.making_operator_mut().expect("http_fetch POST form");
        making.draft.step_name = "post_submit".to_string();
        making.draft.with.insert(
            "url".to_string(),
            serde_json::json!(format!("{base_url}/api/submit")),
        );
        http_fetch::set_method(&mut making.draft, "POST");
        making
            .draft
            .with
            .insert("body".to_string(), serde_json::json!(r#"{"query":"all"}"#));
        making.draft.with.insert(
            "headers".to_string(),
            serde_json::json!({ "Content-Type": "application/json" }),
        );
        making
            .draft
            .with
            .insert("out".to_string(), serde_json::json!("raw/submit.json"));
        making.revalidate();
    }
    win.settle();
    // Click "+ Add secret header" and pick the saved "Web API Token (WEB_API_TOKEN)" chip.
    let add_hdr = win
        .text_pos("+ Add secret header")
        .expect("+ Add secret header button rendered");
    win.click(add_hdr);
    let token_chip = win
        .text_pos("Web API Token (WEB_API_TOKEN)")
        .expect("saved single secret chip rendered in headers_env");
    win.click(token_chip);
    {
        let making = win.app.making_operator().expect("http_fetch POST form");
        assert!(making.can_keep(), "{:?}", making.first_fault());
        assert_eq!(
            making
                .secret_picks
                .get("headers_env.Authorization")
                .map(|p| (p.env_var.as_str(), p.entry_id.as_str())),
            Some(("WEB_API_TOKEN", token_entry.id.as_str()))
        );
    }
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::COMMAND)]);
    win.settle();
    assert!(win.app.making_operator().is_none());

    // Save all three steps to arcform.yaml + explicit Keychain binding in credentials.json.
    win.cmd_s();
    let manifest = std::fs::read_to_string(folder.join(arc::spec::MANIFEST_FILENAME))
        .expect("arcform.yaml written");
    assert!(manifest.contains("op: http_fetch@1"), "{manifest}");
    assert!(manifest.contains("op: html_link_discover@1"), "{manifest}");
    assert!(manifest.contains("WEB_API_TOKEN"), "{manifest}");
    assert!(
        !manifest.contains(secret_plaintext),
        "secret plaintext must never enter arcform.yaml"
    );
    let raw_index = std::fs::read_to_string(&index_path).expect("credentials.json written");
    assert!(!raw_index.contains(secret_plaintext));
    let bindings = win
        .app
        .credentials_vault()
        .bindings_for_protocol(&folder)
        .expect("protocol bindings persisted");
    assert_eq!(
        bindings.get("WEB_API_TOKEN").map(|b| b.entry_id.as_str()),
        Some(token_entry.id.as_str())
    );

    // Run end to end against the loopback server with `--secrets-stdin`.
    let ctx = win.ctx.clone();
    win.app.run_protocol(&ctx);
    win.wait_for_run();
    assert!(
        win.app.secrets_run_sheet().is_none(),
        "bound WEB_API_TOKEN should not trigger missing-secrets sheet"
    );

    assert_eq!(
        std::fs::read_to_string(folder.join("raw/prices.csv")).expect("GET output written"),
        "item,price\napple,3\npear,5\n"
    );
    assert_eq!(
        std::fs::read_to_string(folder.join("raw/submit.json")).expect("POST output written"),
        r#"{"accepted":true,"rows":2}"#
    );
    let links =
        std::fs::read_to_string(folder.join("raw/csv_links.txt")).expect("discovered links file");
    assert!(
        links.contains("/files/report-2026.csv")
            && links.contains("/files/report-2025.csv")
            && !links.contains("notes.txt"),
        "unexpected discovered links:\n{links}"
    );

    let recorded = requests.lock().unwrap();
    assert!(
        recorded.iter().any(|r| r.method == "POST"
            && r.target == "/api/submit"
            && r.headers.get("authorization").map(String::as_str)
                == Some("Bearer secret-web-token-99")
            && r.body == r#"{"query":"all"}"#),
        "loopback server did not receive authenticated POST: {recorded:?}"
    );
}

#[test]
fn dlt_from_palette_binds_bearer_keychain_secret_and_saves_cleanly() {
    let (_held, root) = isolate("dlt_auth_binding_e2e");
    let folder = root.join("data");
    std::fs::create_dir_all(&folder).expect("data dir");
    let csv = folder.join("seed.csv");
    std::fs::write(&csv, "id\n1\n").expect("seed.csv");

    let secret_plaintext = "dlt-bearer-super-secret-42";
    let store: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    let index_path = root.join("config").join("credentials.json");
    let mut vault =
        CredentialsVault::load(index_path.clone(), Arc::clone(&store)).expect("credentials vault");
    let api_entry = vault
        .add_single(
            "Orders API Token",
            Some("ORDERS_API_TOKEN".to_string()),
            secret_plaintext,
        )
        .expect("add api token");

    let boot = Boot::data_file(&csv.to_string_lossy()).expect("open seed.csv");
    let mut win = Window::over(boot, &root.join("history"), runner(), Some(vault));
    win.app.chart_doc_mut().grid_cursor = Some(GridCursor { row: 0, col: 0 });
    win.settle();

    // Open `dlt` from the command palette.
    win.palette_confirm("op-dlt");
    win.wait_for_operator_form();
    assert_eq!(
        win.app.making_operator().expect("dlt form").draft.op_ref,
        "dlt@1"
    );

    // Click "Insert example" for `source`, pick "Bearer" auth, then click saved secret chip.
    let insert_pos = win
        .text_pos("Insert example")
        .expect("Insert example button rendered");
    win.click(insert_pos);
    let bearer_pos = win.text_pos("Bearer").expect("Bearer auth chip rendered");
    win.click(bearer_pos);
    let secret_pos = win
        .text_pos("Orders API Token (ORDERS_API_TOKEN)")
        .expect("saved single secret chip rendered in dlt auth");
    win.click(secret_pos);

    {
        let making = win.app.making_operator().expect("dlt form");
        assert!(making.can_keep(), "{:?}", making.first_fault());
        assert_eq!(
            making
                .draft
                .with
                .get("auth")
                .and_then(|a| a.get("type"))
                .and_then(serde_json::Value::as_str),
            Some("bearer")
        );
        assert_eq!(
            making
                .draft
                .with
                .get("auth")
                .and_then(|a| a.get("token_env"))
                .and_then(serde_json::Value::as_str),
            Some("ORDERS_API_TOKEN")
        );
        assert_eq!(
            making
                .secret_picks
                .get("auth.token_env")
                .map(|p| (p.env_var.as_str(), p.entry_id.as_str())),
            Some(("ORDERS_API_TOKEN", api_entry.id.as_str()))
        );
    }

    // Keep with Cmd+Enter, then Save with Cmd+S.
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::COMMAND)]);
    win.settle();
    assert!(win.app.making_operator().is_none());

    win.cmd_s();
    let manifest = std::fs::read_to_string(folder.join(arc::spec::MANIFEST_FILENAME))
        .expect("arcform.yaml written");
    assert!(
        manifest.contains("op: dlt@1")
            && manifest.contains("type: bearer")
            && manifest.contains("token_env: ORDERS_API_TOKEN"),
        "unexpected dlt manifest:\n{manifest}"
    );
    assert!(
        !manifest.contains(secret_plaintext),
        "secret plaintext must never enter arcform.yaml"
    );

    let bindings = win
        .app
        .credentials_vault()
        .bindings_for_protocol(&folder)
        .expect("protocol bindings persisted");
    assert_eq!(
        bindings
            .get("ORDERS_API_TOKEN")
            .map(|b| b.entry_id.as_str()),
        Some(api_entry.id.as_str())
    );
    let raw_index = std::fs::read_to_string(&index_path).expect("credentials.json written");
    assert!(!raw_index.contains(secret_plaintext));
}

#[test]
fn opendal_put_fetch_and_list_round_trip_offline_against_loopback_s3() {
    let (_held, root) = isolate("opendal_s3_roundtrip_e2e");
    let folder = root.join("data");
    std::fs::create_dir_all(folder.join("exports")).expect("exports dir");
    let csv = folder.join("seed.csv");
    std::fs::write(&csv, "id\n1\n").expect("seed.csv");
    let payload_bytes = b"sku,qty\nA1,10\nB2,25\n";
    std::fs::write(folder.join("exports/shipment.csv"), payload_bytes).expect("shipment.csv");

    let S3ServerHandle {
        endpoint,
        objects,
        auth_headers,
    } = spawn_s3_server();

    let key_id_val = "AKIA-TEST-LOOPBACK-KEY";
    let secret_val = "super-secret-s3-key-value-777";
    let store: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    let index_path = root.join("config").join("credentials.json");
    let mut vault =
        CredentialsVault::load(index_path.clone(), Arc::clone(&store)).expect("credentials vault");
    let s3_group = vault
        .add_group(
            "Local S3",
            GroupTemplate::S3R2,
            &BTreeMap::from([
                ("key_id".to_string(), key_id_val.to_string()),
                ("secret".to_string(), secret_val.to_string()),
                ("region".to_string(), "us-east-1".to_string()),
                ("endpoint".to_string(), endpoint.clone()),
            ]),
        )
        .expect("add S3 credential group");

    let boot = Boot::data_file(&csv.to_string_lossy()).expect("open seed.csv");
    let mut win = Window::over(boot, &root.join("history"), runner(), Some(vault));
    win.app.chart_doc_mut().grid_cursor = Some(GridCursor { row: 0, col: 0 });
    win.settle();

    // 1. Start `opendal_put` from the palette -> opens the shared Destination modal on Remote.
    win.palette_confirm("op-opendal-put");
    win.wait_for_overlay("destination");

    // In the Remote destination modal, set the S3 URI and pick the saved "Local S3" credential set,
    // then click Continue to open the pre-filled `opendal_put` form.
    {
        let modal = win
            .app
            .destination_modal_mut()
            .expect("remote destination modal open");
        assert_eq!(
            modal.layer(),
            brightfield_shell::destination_picker::StorageLayer::Remote
        );
        modal.set_remote("s3://warehouse/published/", "shipment.csv");
        modal.pick_credential(Some(s3_group.id.clone()));
    }
    win.settle();
    let cont_pos = win
        .text_pos("Continue")
        .expect("Continue button in destination modal");
    win.click(cont_pos);
    win.wait_for_operator_form();

    {
        let making = win.app.making_operator_mut().expect("opendal_put form");
        assert_eq!(making.draft.op_ref, "opendal_put@1");
        assert_eq!(
            making
                .draft
                .with
                .get("to")
                .and_then(serde_json::Value::as_str),
            Some("s3://warehouse/published/shipment.csv")
        );
        assert_eq!(
            making
                .draft
                .with
                .get("credential")
                .and_then(|c| c.get("type"))
                .and_then(serde_json::Value::as_str),
            Some("s3")
        );
        assert!(
            making.secret_picks.contains_key("credential.env.key_id")
                && making.secret_picks.contains_key("credential.env.secret")
                && making.secret_picks.contains_key("credential.env.endpoint"),
            "Destination modal credential choice must stage group secret picks: {:?}",
            making.secret_picks
        );
        making.draft.with.insert(
            "from".to_string(),
            serde_json::json!("exports/shipment.csv"),
        );
        making.revalidate();
        assert!(making.can_keep(), "{:?}", making.first_fault());
    }
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::COMMAND)]);
    win.settle();
    assert!(win.app.making_operator().is_none());

    // 2. Start `opendal_list` from the palette, pick "Local S3" chip, keep.
    win.palette_confirm("op-opendal-list");
    win.wait_for_operator_form();
    {
        let making = win.app.making_operator_mut().expect("opendal_list form");
        assert_eq!(making.draft.op_ref, "opendal_list@1");
        making.draft.with.insert(
            "from".to_string(),
            serde_json::json!("s3://warehouse/published/"),
        );
        making.draft.with.insert(
            "to".to_string(),
            serde_json::json!("raw/listed_files.parquet"),
        );
        making.revalidate();
    }
    win.settle();
    // Click "S3 *" or "S3" credential type chip, then click saved "Local S3" group chip.
    let s3_chip = win
        .text_pos("S3 *")
        .or_else(|| win.text_pos("S3"))
        .expect("S3 credential chip rendered");
    win.click(s3_chip);
    let group_chip = win
        .text_pos("Local S3")
        .expect("Local S3 group chip rendered");
    win.click(group_chip);
    {
        let making = win.app.making_operator().expect("opendal_list form");
        assert!(making.can_keep(), "{:?}", making.first_fault());
    }
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::COMMAND)]);
    win.settle();
    assert!(win.app.making_operator().is_none());

    // 3. Start `opendal_fetch` from the palette, pick "Local S3" chip, keep.
    win.palette_confirm("op-opendal-fetch");
    win.wait_for_operator_form();
    {
        let making = win.app.making_operator_mut().expect("opendal_fetch form");
        assert_eq!(making.draft.op_ref, "opendal_fetch@1");
        making.draft.with.insert(
            "from".to_string(),
            serde_json::json!("s3://warehouse/published/shipment.csv"),
        );
        making.draft.with.insert(
            "to".to_string(),
            serde_json::json!("raw/downloaded_shipment.csv"),
        );
        making.revalidate();
    }
    win.settle();
    let s3_chip = win
        .text_pos("S3 *")
        .or_else(|| win.text_pos("S3"))
        .expect("S3 credential chip rendered");
    win.click(s3_chip);
    let group_chip = win
        .text_pos("Local S3")
        .expect("Local S3 group chip rendered");
    win.click(group_chip);
    {
        let making = win.app.making_operator().expect("opendal_fetch form");
        assert!(making.can_keep(), "{:?}", making.first_fault());
    }
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::COMMAND)]);
    win.settle();
    assert!(win.app.making_operator().is_none());

    // Save all three steps -> arcform.yaml + explicit group slot bindings in credentials.json.
    win.cmd_s();
    let manifest = std::fs::read_to_string(folder.join(arc::spec::MANIFEST_FILENAME))
        .expect("arcform.yaml written");
    assert!(manifest.contains("op: opendal_put@1"), "{manifest}");
    assert!(manifest.contains("op: opendal_list@1"), "{manifest}");
    assert!(manifest.contains("op: opendal_fetch@1"), "{manifest}");
    assert!(
        !manifest.contains(secret_val) && !manifest.contains(key_id_val),
        "secret values must never appear in arcform.yaml"
    );
    let raw_index = std::fs::read_to_string(&index_path).expect("credentials.json written");
    assert!(!raw_index.contains(secret_val) && !raw_index.contains(key_id_val));

    // Run end to end: opendal_put uploads -> opendal_list lists into Parquet -> opendal_fetch downloads.
    let ctx = win.ctx.clone();
    win.app.run_protocol(&ctx);
    win.wait_for_run();
    assert!(
        win.app.secrets_run_sheet().is_none(),
        "bound S3 credential set should not trigger missing-secrets sheet"
    );

    // 1. Verify uploaded object in the loopback S3 server.
    assert_eq!(
        objects
            .lock()
            .unwrap()
            .get("warehouse/published/shipment.csv")
            .map(Vec::as_slice),
        Some(payload_bytes.as_slice()),
        "opendal_put must upload the file byte for byte"
    );
    // 2. Verify downloaded object from opendal_fetch matches byte for byte.
    assert_eq!(
        std::fs::read(folder.join("raw/downloaded_shipment.csv"))
            .expect("opendal_fetch wrote downloaded file"),
        payload_bytes
    );
    // 3. Verify opendal_list wrote a Parquet file containing the uploaded object's row.
    let parquet_path = folder.join("raw/listed_files.parquet");
    assert!(
        parquet_path.is_file(),
        "opendal_list must write listed_files.parquet"
    );
    let conn = duckdb::Connection::open_in_memory().expect("duckdb");
    let (path_col, size_col): (String, i64) = conn
        .query_row(
            &format!(
                "SELECT path, size FROM read_parquet('{}')",
                parquet_path.display()
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("read listed parquet row");
    assert_eq!(path_col, "published/shipment.csv");
    assert_eq!(size_col, i64::try_from(payload_bytes.len()).unwrap());

    // 4. Verify S3 requests were signed with the key injected via `--secrets-stdin`.
    assert!(
        auth_headers
            .lock()
            .unwrap()
            .iter()
            .any(|h| h.contains(key_id_val)),
        "expected S3 SigV4 Authorization header carrying {key_id_val}"
    );
}
