//! End-to-end window tests for the `image_embed@1` operator form:
//!
//! 1. Against arc's real built-in catalogue and an empty asset store: found
//!    from the palette by arc's words (`CLIP`), kept, saved (automatically
//!    pinning `clip-vit-b32` under top-level `packs:`), surfaces the missing
//!    pack banner naming `CLIP ViT-B/32 image encoder` and its size, asks
//!    before downloading on Run, and leaves the store untouched on Cancel.
//! 2. Against a local fixture catalogue serving a tiny ONNX channel-averages
//!    model from `127.0.0.1`: found from the palette, kept, saved with the
//!    pinned test revision, downloads the pack through the window's asset gate,
//!    runs `image_embed@1` over real PNG files via `tract-onnx`, and verifies
//!    the resulting `FLOAT[]` vectors in the Protocol's DuckDB database.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use brightfield_shell::asset_confirm::AssetConfirmAction;
use brightfield_shell::data_grid::{use_own_preview_gate_on_this_thread, GridCursor};
use brightfield_shell::design::Mode;
use brightfield_shell::operator_form::OperatorFormMode;
use brightfield_shell::operator_ui::image_embed::MODEL_NOTE;
use brightfield_shell::protocol::OFFLINE_VAR;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_shell::{protocols_dir, startup};
use image::{Rgb, RgbImage};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::support::agent_protocol;
use crate::support::harness::{collect_text, press, runner};

const PATIENCE: Duration = Duration::from_secs(180);
const ASSETS_DIR_VAR: &str = "ARCFORM_ASSETS_DIR";
const ASSETS_CATALOGUE_VAR: &str = "ARCFORM_ASSETS_CATALOGUE";

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        agent_protocol::arc_stores();
        let root = std::env::temp_dir().join(format!("bf-op-image-embed-{}", std::process::id()));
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

    fn saw(&self, needle: &str) -> bool {
        self.last_text.iter().any(|(_, text)| text.contains(needle))
    }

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
}

fn data_file(root: &Path, file: &str, text: &str) -> (PathBuf, PathBuf) {
    let folder = root.join("data");
    std::fs::create_dir_all(&folder).expect("data dir");
    let path = folder.join(file);
    std::fs::write(&path, text).expect("the data file");
    (folder, path)
}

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

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Protobuf length-delimited field helper for the synthetic ONNX test model.
fn pb_field(number: u8, bytes: &[u8]) -> Vec<u8> {
    assert!(bytes.len() < 1 << 14);
    let mut out = vec![(number << 3) | 2];
    if bytes.len() < 128 {
        out.push(bytes.len() as u8);
    } else {
        out.push((bytes.len() & 127) as u8 | 128);
        out.push((bytes.len() >> 7) as u8);
    }
    out.extend(bytes);
    out
}

/// Tiny valid ONNX model (GlobalAveragePool + Flatten) outputting 3-element
/// channel-average vectors for `[1, 3, 224, 224]` input tensors.
fn channel_averages_onnx() -> Vec<u8> {
    let node = |input: &str, output: &str, op: &str| {
        [
            pb_field(1, input.as_bytes()),
            pb_field(2, output.as_bytes()),
            pb_field(4, op.as_bytes()),
        ]
        .concat()
    };
    let tensor = |name: &str, dims: &[u8]| {
        let shape: Vec<u8> = dims.iter().flat_map(|d| pb_field(1, &[8, *d])).collect();
        let of_floats = [vec![8, 1], pb_field(2, &shape)].concat();
        [
            pb_field(1, name.as_bytes()),
            pb_field(2, &pb_field(1, &of_floats)),
        ]
        .concat()
    };
    let graph = [
        pb_field(1, &node("pixel_values", "averages", "GlobalAveragePool")),
        pb_field(1, &node("averages", "image_embeds", "Flatten")),
        pb_field(2, b"channel_averages"),
        pb_field(11, &tensor("pixel_values", &[1, 3, 1, 1])),
        pb_field(12, &tensor("image_embeds", &[1, 3])),
    ]
    .concat();
    [vec![8, 8], pb_field(7, &graph), pb_field(8, &[16, 13])].concat()
}

fn serve_model_once(body: Vec<u8>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind local model server");
    let url = format!("http://{}/model.onnx", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    url
}

#[test]
fn image_vectors_pin_clip_pack_and_ask_before_downloading() {
    let (_held, root) = isolate("image_embed_confirm");
    let assets = root.join("assets");
    let (folder, csv) = data_file(
        &root,
        "photos.csv",
        "id,image_path\n1,img/red.png\n2,img/blue.png\n",
    );
    let mut win = Window::over(&csv, &root.join("history"), 1);

    win.open_form_from_palette("CLIP", "image_embed@1");
    assert_eq!(win.draft_text("input").as_deref(), Some("photos"));
    assert_eq!(win.draft_text("output").as_deref(), Some("photos_vectors"));
    assert_eq!(win.draft_text("column").as_deref(), Some("image_path"));
    win.settle();
    assert!(
        win.saw("CLIP ViT-B/32"),
        "the form says what the step needs: {MODEL_NOTE}"
    );

    let manifest_text = win.keep_and_save(&folder);
    assert!(
        manifest_text.contains("op: image_embed@1"),
        "saved manifest holds the step:\n{manifest_text}"
    );
    let manifest = arc::spec::Manifest::load(&folder).expect("saved manifest loads with pack pin");
    assert!(
        manifest.packs.contains_key("clip-vit-b32"),
        "Save pinned clip-vit-b32 under packs:\n{manifest_text}"
    );
    // The pre-pin manifest is recorded in Protocol history so Step back can reach it.
    let history = brightfield_protocol::HistoryStore::At(root.join("history"))
        .open()
        .expect("history store opens");
    let entries = history.entries(&folder).expect("history lists");
    assert!(
        entries.iter().any(|entry| {
            history
                .read(&folder, &entry.id)
                .ok()
                .is_some_and(|text| !text.contains("packs:"))
        }),
        "history must keep the pre-pin manifest without packs: ({} entries)",
        entries.len()
    );

    // Once saved, the band over the canvas names the CLIP pack and its size.
    win.until("the saved step's pack check", |app| {
        !app.asset_work_pending() && app.missing_packs_banner().is_some()
    });
    let banner = win.app.missing_packs_banner().expect("the band is up");
    assert!(
        banner.contains("CLIP ViT-B/32 image encoder"),
        "the band names the pack as arc's catalogue does: {banner}"
    );
    assert!(
        banner.contains("MB") || banner.contains("GB"),
        "the band says how large the download is: {banner}"
    );
    assert_eq!(win.app.open_overlay(), None, "saving raises no sheet");

    // Run asks before downloading the 352 MB model.
    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "Run is taken");
    win.until("the confirmation sheet", |app| {
        app.open_overlay() == Some("asset-confirm")
    });
    let sheet = win.app.asset_confirm_sheet().expect("the sheet is open");
    assert_eq!(sheet.packs.len(), 1, "one pack: {:?}", sheet.packs);
    let pack = &sheet.packs[0];
    assert_eq!(pack.pack_id, "clip-vit-b32");
    assert_eq!(pack.name, "CLIP ViT-B/32 image encoder");
    assert!(
        pack.download_bytes > 300_000_000,
        "download is ~352 MB: {}",
        pack.download_bytes
    );
    assert!(
        pack.steps
            .iter()
            .any(|step| step.contains("photos_vectors")),
        "the sheet names the step that reads it: {:?}",
        pack.steps
    );
    assert_eq!(sheet.assets_root, assets);

    // Cancel downloads nothing and leaves the Protocol unrun with the banner back.
    win.app
        .answer_asset_confirm(&ctx, AssetConfirmAction::Cancel);
    win.until("the sheet to close", |app| {
        app.open_overlay().is_none() && !app.asset_work_pending() && !app.run_in_progress()
    });
    assert!(
        !assets.join("packs").join("clip-vit-b32").exists(),
        "nothing was downloaded"
    );
    assert!(
        win.app.missing_packs_banner().is_some(),
        "the band is back after Cancel"
    );

    // Preview runs over the other tables still succeed with the pack absent.
    assert_eq!(
        brightfield_shell::own_files::run_preview(&folder, &runner()),
        Ok(())
    );
    assert_eq!(rows(&folder, "SELECT count(*) FROM photos"), ["2"]);
}

#[test]
fn image_vectors_download_fixture_model_and_run_end_to_end() {
    let (_held, root) = isolate("image_embed_run");

    // Serve a tiny 3-channel average ONNX model via a local fixture catalogue.
    let model = channel_averages_onnx();
    let file_sha = sha256_hex(&model);
    let pack_sha = sha256_hex(format!("model.onnx\0{file_sha}\n").as_bytes());
    let model_url = serve_model_once(model.clone());
    let catalogue_path = root.join("catalogue.json");
    let catalogue = json!([{
        "id": "clip-vit-b32",
        "name": "Channel averages test model",
        "description": "Local test ONNX model",
        "operators": ["image_embed"],
        "policy": "pinned",
        "revisions": [{
            "rev": "test",
            "released_at": "2026-01-01",
            "source": { "Files": [{
                "rel_path": "model.onnx",
                "url": model_url,
                "sha256": file_sha,
                "download_bytes": model.len(),
            }]},
            "pack_sha256": pack_sha,
            "licence": "MIT",
            "attribution_url": "https://example.invalid/model",
        }],
    }]);
    std::fs::write(&catalogue_path, catalogue.to_string()).expect("write catalogue");
    std::env::set_var(ASSETS_CATALOGUE_VAR, &catalogue_path);

    let (folder, csv) = data_file(
        &root,
        "photos.csv",
        "id,image_path\n1,img/red.png\n2,\n3,img/blue.png\n",
    );
    std::fs::create_dir_all(folder.join("img")).expect("img dir");
    RgbImage::from_pixel(32, 32, Rgb([255, 0, 0]))
        .save(folder.join("img/red.png"))
        .expect("write red.png");
    RgbImage::from_pixel(32, 32, Rgb([0, 0, 255]))
        .save(folder.join("img/blue.png"))
        .expect("write blue.png");

    let mut win = Window::over(&csv, &root.join("history"), 1);
    win.open_form_from_palette("Turn images into vectors", "image_embed@1");
    let manifest_text = win.keep_and_save(&folder);
    assert!(
        manifest_text.contains("op: image_embed@1"),
        "{manifest_text}"
    );
    let manifest = arc::spec::Manifest::load(&folder).expect("saved manifest loads");
    let pin = manifest
        .packs
        .get("clip-vit-b32")
        .expect("Save pinned clip-vit-b32 from active catalogue");
    assert_eq!(pin.rev, "test");
    assert_eq!(pin.sha256, pack_sha);

    // Run downloads the small test pack automatically and executes image_embed@1.
    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "Run is taken");
    win.until("the run to finish", |app| {
        !app.run_in_progress() && !app.secret_work_pending() && !app.asset_work_pending()
    });

    let got = rows(
        &folder,
        "SELECT id, typeof(embedding), coalesce(len(embedding)::VARCHAR, '-') \
         FROM photos_vectors ORDER BY id",
    );
    assert_eq!(
        got,
        vec![
            "1|FLOAT[]|3".to_string(),
            "2|FLOAT[]|-".to_string(),
            "3|FLOAT[]|3".to_string(),
        ]
    );
}

#[test]
fn image_vectors_rollback_pack_pin_when_record_is_refused() {
    let (_held, root) = isolate("image_embed_rollback");
    let (folder, csv) = data_file(
        &root,
        "photos.csv",
        "id,image_path\n1,img/red.png\n2,img/blue.png\n",
    );
    let mut win = Window::over(&csv, &root.join("history"), 1);

    // Save the initial data-file Protocol first (no `packs:` entry yet), then
    // keep an image_embed@1 step (`photos_vectors_image_path`).
    win.run(vec![press(egui::Key::S, egui::Modifiers::COMMAND)]);
    win.settle();
    let manifest_path = folder.join(arc::spec::MANIFEST_FILENAME);
    assert!(manifest_path.is_file(), "initial Save wrote arcform.yaml");

    win.open_form_from_palette("CLIP", "image_embed@1");
    let step_name = win
        .app
        .making_operator()
        .expect("form open")
        .draft
        .step_name
        .clone();
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.settle();
    assert!(win.app.making_operator().is_none(), "Enter keeps the step");

    // Append a colliding step of the same name directly to `arcform.yaml` (in
    // the exact multi-line shape `arc sql record` writes, which `save_to`
    // accepts as a generated/SQL step so Save proceeds into `record_pending`
    // -> `ensure_operator_pack_pins` -> `record_operator`, where arc refuses
    // the duplicate step name *after* the `clip-vit-b32` pin is written).
    std::fs::create_dir_all(folder.join("models")).expect("models dir");
    std::fs::write(
        folder.join("models/02_collide.sql"),
        format!("CREATE OR REPLACE TABLE \"{step_name}\" AS\nSELECT 1 AS x\n"),
    )
    .expect("write colliding sql");
    let base_manifest = std::fs::read_to_string(&manifest_path).expect("read initial manifest");
    assert!(
        !base_manifest.contains("packs:"),
        "initial manifest has no packs: pin:\n{base_manifest}"
    );
    let colliding =
        format!("{base_manifest}  - name: {step_name}\n    sql: models/02_collide.sql\n");
    std::fs::write(&manifest_path, &colliding).expect("write colliding manifest");
    arc::spec::Manifest::load(&folder).expect("colliding manifest is valid before Save");

    // Trigger Save: `ensure_operator_pack_pins` pins `clip-vit-b32`, then
    // `arc operator record` refuses the duplicate step name, so Save must
    // restore `arcform.yaml` verbatim, leave no phantom `packs:` entry in
    // history, surface arc's duplicate-step refusal, and leave the kept step
    // pending.
    win.run(vec![press(egui::Key::S, egui::Modifiers::COMMAND)]);
    win.settle();

    assert!(
        !win.saw("not overwriting it"),
        "Save must have passed save_to and reached record_operator"
    );
    assert!(
        win.saw("Could not record the operator step") && win.saw("duplicate step name"),
        "refusal banner must report Could not record the operator step with arc's duplicate step name error"
    );
    let after = std::fs::read_to_string(&manifest_path).expect("read manifest after refused save");
    assert_eq!(
        after, colliding,
        "refused Save must restore arcform.yaml verbatim with no leftover packs: pin"
    );
    let history = brightfield_protocol::HistoryStore::At(root.join("history"))
        .open()
        .expect("history store opens");
    let entries = history.entries(&folder).expect("history lists");
    let newest = entries
        .last()
        .and_then(|e| history.read(&folder, &e.id).ok())
        .expect("newest history entry reads");
    assert_eq!(
        newest, colliding,
        "newest history entry after rollback must match arcform.yaml on disk (no phantom packs: pin)"
    );
    assert!(
        entries.iter().all(|e| {
            history
                .read(&folder, &e.id)
                .ok()
                .is_none_or(|text| !text.contains("packs:"))
        }),
        "no history entry may hold a phantom packs: pin from a refused Save"
    );
    assert!(
        win.app
            .chart_doc()
            .typed_steps()
            .iter()
            .any(|s| s.name == step_name),
        "refused Save must leave the kept step pending"
    );
}
