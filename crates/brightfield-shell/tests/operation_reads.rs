//! A draft read as it is edited: arc's model for it, asked for in a folder
//! that is thrown away, and run on a preview connection kept open.
//!
//! arc is the `brightfield-shell` binary cargo built for this suite, and the
//! rows are a copy of the housing sample in a folder of the test's own.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::support::harness::runner;
use brightfield_engine::FileReader;
use brightfield_shell::data_file;
use brightfield_shell::data_grid::{use_own_preview_gate_on_this_thread, PREVIEW_ROWS};
use brightfield_shell::operation::{self, StepRequest};
use brightfield_shell::operation_ui::draft::draft_model;
use brightfield_shell::operation_ui::reads::DraftReads;
use brightfield_shell::typed_sql::TypedSource;

/// The table the sample's load makes.
const ROOT: &str = "california_housing_sample";

/// A directory of this test's own, removed when the test ends.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bf-operation-reads-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp directory for the fixture");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    /// A copy of the housing sample in this folder.
    fn sample(&self) -> PathBuf {
        let data = self.0.join("california_housing_sample.csv");
        std::fs::write(&data, include_bytes!("data/california_housing_sample.csv"))
            .expect("the sample writes");
        data
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn request(long_name: &str, other: &[&str], args: &[(&str, &str)]) -> StepRequest {
    StepRequest {
        long_name: long_name.to_string(),
        on: (long_name != "read-file").then(|| ROOT.to_string()),
        reads: other
            .iter()
            .map(|t| ("other".to_string(), (*t).to_string()))
            .collect(),
        args: args
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
    }
}

fn hide() -> StepRequest {
    request("hide-column", &[], &[("column", "house_age")])
}

fn rename(to: &str) -> StepRequest {
    request(
        "rename-column",
        &[],
        &[("column", "median_income"), ("to", to)],
    )
}

fn limit(count: &str) -> StepRequest {
    request("limit-rows", &[], &[("count", count)])
}

fn source(dir: &TempDir) -> TypedSource {
    use_own_preview_gate_on_this_thread();
    TypedSource {
        data: dir.sample(),
        reader: FileReader::Csv,
        root_table: ROOT.into(),
        steps: Vec::new(),
        order: None,
        runner: Some(runner()),
        shown: Default::default(),
        casts: Vec::new(),
        file_roots: Vec::new(),
        load_extensions: Vec::new(),
        extensions: Default::default(),
    }
}

fn reads(dir: &TempDir) -> DraftReads {
    DraftReads::start(source(dir), vec![ROOT.to_string()], || {})
}

/// Poll until the request as it stands is answered or refused.
fn settle(reads: &mut DraftReads) {
    let until = Instant::now() + Duration::from_secs(120);
    loop {
        reads.poll();
        if reads.settled() {
            return;
        }
        assert!(Instant::now() < until, "the draft was never answered");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn arg<'a>(request: &'a StepRequest, key: &str) -> Option<&'a str> {
    request
        .args
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

/// The model arc writes for `request` as the step `name` in a Protocol saved
/// over the sample, with a second table `by_age` recorded in it.
fn recorded_model(name: &str, request: &StepRequest) -> String {
    let dir = TempDir::new("recorded");
    let data = dir.sample();
    let opened = data_file::open(&data.to_string_lossy()).expect("the sample opens");
    opened
        .protocol
        .save_to(dir.path())
        .expect("the Protocol saves");
    operation::record_sql(
        &runner(),
        dir.path(),
        &format!("SELECT house_age, count(*) AS n FROM {ROOT} GROUP BY house_age"),
        "by_age",
    )
    .expect("arc records by_age");
    operation::record_step(&runner(), dir.path(), name, request)
        .unwrap_or_else(|e| panic!("arc records {name}: {e}"));
    let text = std::fs::read_to_string(dir.path().join("arcform.yaml")).expect("the manifest");
    let manifest = brightfield_protocol::parse_manifest_str(&text).expect("the manifest parses");
    let step = manifest
        .top_level_steps()
        .iter()
        .find(|s| s.name == name)
        .expect("the step is in the manifest");
    std::fs::read_to_string(dir.path().join(step.sql.as_ref().expect("a sql step")))
        .expect("the model reads")
}

#[test]
fn a_drafts_model_is_what_arc_records_in_the_protocol() {
    let join = request("join-tables", &["by_age"], &[("using", "house_age")]);
    let read = request("read-file", &[], &[("path", "https://example.com/x.csv")]);
    for (name, request) in [
        ("h", hide()),
        ("r", rename("my income")),
        ("j", join),
        ("f", read),
    ] {
        let draft = draft_model(&runner(), name, &request)
            .unwrap_or_else(|e| panic!("arc drafts {name}: {e}"));
        assert_eq!(draft.model, recorded_model(name, &request), "{name}");
    }
    // arc's notes come with the draft, and its refusal in its own words.
    let read = request("read-file", &[], &[("path", "https://example.com/x.csv")]);
    let draft = draft_model(&runner(), "f", &read).expect("arc drafts f");
    assert!(
        draft.notes[0].contains("is read live at each run"),
        "{:?}",
        draft.notes
    );
    let err = draft_model(&runner(), "l", &limit("ten")).expect_err("ten is no whole number");
    assert!(err.contains("is an integer, not \"ten\""), "{err}");
}

#[test]
fn an_edit_is_read_with_no_pause() {
    let dir = TempDir::new("no-pause");
    let mut reads = reads(&dir);
    assert_eq!(reads.reads_started(), 0);
    reads.edit("h", hide());
    // No further call is made on the reads: no tick and no wait for the text
    // to rest. The worker starts the read on its own.
    let until = Instant::now() + Duration::from_secs(120);
    while reads.reads_started() == 0 {
        assert!(Instant::now() < until, "the read never started");
        std::thread::sleep(Duration::from_millis(2));
    }
    settle(&mut reads);
    let answer = reads.current().expect("the draft is answered");
    assert_eq!(answer.request, hide());
    assert_eq!(answer.name, "h");
    assert_eq!(answer.page.rows.len() as u64, PREVIEW_ROWS.min(answer.rows));
    assert_eq!(answer.rows, answer.rows_in);
    assert!(answer.rows > 0);
    assert!(answer.page.columns.iter().all(|c| c.name != "house_age"));
    assert!(answer.missing.iter().all(|(c, _)| c != "house_age"));
    assert!(answer.unread.is_none());
    assert!(!reads.faded());

    // The same request again is not read again.
    let started = reads.reads_started();
    reads.edit("h", hide());
    assert!(reads.settled());
    assert_eq!(reads.reads_started(), started);
}

#[test]
fn an_answer_for_text_since_changed_is_never_shown() {
    let dir = TempDir::new("changed");
    let mut reads = reads(&dir);
    reads.edit("r", rename("a"));
    reads.edit("r", rename("ab"));
    let until = Instant::now() + Duration::from_secs(120);
    loop {
        reads.poll();
        // Whatever frame this is, an answer shown as current is for `ab`.
        for answer in [reads.current(), reads.shown()].into_iter().flatten() {
            assert_eq!(arg(&answer.request, "to"), Some("ab"));
        }
        if reads.settled() {
            break;
        }
        assert!(Instant::now() < until, "the draft was never answered");
        std::thread::sleep(Duration::from_millis(2));
    }
    let answer = reads.current().expect("the draft is answered");
    assert!(answer.page.columns.iter().any(|c| c.name == "ab"));
    assert!(
        answer.model.model.contains("TO ab"),
        "{}",
        answer.model.model
    );
}

#[test]
fn the_last_edit_of_a_burst_is_always_read() {
    let dir = TempDir::new("burst");
    let mut reads = reads(&dir);
    for n in 1..=10 {
        reads.edit("l", limit(&n.to_string()));
    }
    settle(&mut reads);
    let answer = reads.current().expect("the tenth edit is answered");
    assert_eq!(arg(&answer.request, "count"), Some("10"));
    assert_eq!(answer.rows, 10);
    // The worker read the newest waiting each time it came back, and not each
    // of the ten.
    assert!(reads.reads_started() < 10, "{}", reads.reads_started());
}

#[test]
fn a_refused_edit_keeps_the_last_good_rows_faded() {
    let dir = TempDir::new("refused");
    let mut reads = reads(&dir);
    reads.edit("l", limit("5"));
    settle(&mut reads);
    assert_eq!(reads.current().map(|a| a.rows), Some(5));
    assert!(!reads.faded());

    // arc refuses.
    reads.edit("l", limit("ten"));
    settle(&mut reads);
    let why = reads.refusal().expect("arc refuses ten");
    assert!(why.contains("is an integer, not \"ten\""), "{why}");
    assert!(reads.current().is_none());
    assert_eq!(reads.shown().map(|a| a.rows), Some(5));
    assert!(reads.faded());

    // DuckDB refuses: arc writes the model, and a value will not take the type.
    let cast = request(
        "cast-column",
        &[],
        &[("column", "median_income"), ("type", "DATE")],
    );
    reads.edit("l", cast);
    settle(&mut reads);
    let why = reads.refusal().expect("DuckDB refuses the cast");
    assert!(!why.is_empty());
    assert!(reads.current().is_none());
    assert_eq!(reads.shown().map(|a| a.rows), Some(5));
    assert!(reads.faded());

    // A good edit after it is shown, and no longer faded.
    reads.edit("l", limit("3"));
    settle(&mut reads);
    assert_eq!(reads.current().map(|a| a.rows), Some(3));
    assert!(reads.refusal().is_none());
    assert!(!reads.faded());
}

#[test]
fn a_preview_too_large_still_answers_with_arcs_model() {
    let dir = TempDir::new("too-large");
    let mut reads = DraftReads::start_under(source(&dir), vec![ROOT.to_string()], 1, || {});
    reads.edit("h", hide());
    settle(&mut reads);
    let answer = reads.current().expect("the draft is answered");
    assert_eq!(answer.model.model, recorded_model("h", &hide()));
    assert!(answer.page.rows.is_empty());
    let unread = answer.unread.as_deref().expect("it says why no rows");
    assert!(unread.contains("too large to preview"), "{unread}");
    assert!(reads.refusal().is_none());
}

#[test]
fn a_draft_that_reads_a_file_answers_with_arcs_model_and_says_when_it_is_read() {
    use brightfield_shell::operation_ui::reads::READ_WHEN_KEPT;
    let dir = TempDir::new("read-file");
    let mut reads = DraftReads::start(source(&dir), Vec::new(), || {});
    let local = request("read-file", &[], &[("path", "extra.csv")]);
    reads.edit("extra", local.clone());
    settle(&mut reads);
    let answer = reads.current().expect("the draft is answered");
    assert_eq!(answer.model.model, recorded_model("extra", &local));
    assert!(answer.page.rows.is_empty());
    assert_eq!(answer.unread.as_deref(), Some(READ_WHEN_KEPT));

    let remote = request("read-file", &[], &[("path", "https://example.com/x.csv")]);
    reads.edit("extra", remote);
    settle(&mut reads);
    let answer = reads.current().expect("the draft is answered");
    assert_eq!(
        answer.unread.as_deref(),
        Some(
            "Brightfield previews a local CSV, Parquet, or JSON file; Run reads https://example.com/x.csv."
        )
    );
    assert!(reads.refusal().is_none());
}

#[test]
fn dropping_the_reads_ends_the_work_under_way() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    let dir = TempDir::new("dropped");
    let woken = Arc::new(AtomicUsize::new(0));
    let counter = woken.clone();
    let mut first = DraftReads::start(source(&dir), vec![ROOT.to_string()], move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    first.edit("h", hide());
    drop(first);
    // A second draft's reads share the first's gate, and are answered: the
    // first let go of it.
    let mut second = reads(&dir);
    second.edit("h", hide());
    settle(&mut second);
    assert!(second.current().is_some());
    // The first asked arc for no model and sent no answer.
    assert_eq!(woken.load(Ordering::SeqCst), 0);
}

#[test]
fn standalone_generate_rows_and_create_table_preview_past_an_oversized_root_file() {
    let dir = TempDir::new("standalone-oversized");
    // Limit = 1 byte refuses the root CSV file, yet standalone ops that read
    // no table still preview cleanly on a fresh shut-and-locked connection.
    let mut reads = DraftReads::start_under(source(&dir), Vec::new(), 1, || {});
    let series = StepRequest {
        long_name: "generate-rows".to_string(),
        on: None,
        reads: Vec::new(),
        args: vec![
            ("mode".to_string(), "series".to_string()),
            ("start".to_string(), "1".to_string()),
            ("stop".to_string(), "5".to_string()),
        ],
    };
    reads.edit("table_generated_series", series);
    settle(&mut reads);
    let answer = reads
        .current()
        .expect("generate-rows answers past oversized root");
    assert!(answer.unread.is_none(), "{:?}", answer.unread);
    assert_eq!(answer.rows, 5);
    assert_eq!(answer.page.columns.len(), 1);

    let create_table = StepRequest {
        long_name: "manage-ddl".to_string(),
        on: None,
        reads: Vec::new(),
        args: vec![
            ("action".to_string(), "create_table".to_string()),
            (
                "columns".to_string(),
                "[{\"name\":\"id\",\"type\":\"INTEGER\"}]".to_string(),
            ),
        ],
    };
    reads.edit("table_ddl_create_table", create_table);
    settle(&mut reads);
    let answer = reads
        .current()
        .expect("create_table answers past oversized root");
    assert!(answer.unread.is_none(), "{:?}", answer.unread);
    assert_eq!(answer.rows, 0);
    assert_eq!(answer.page.columns.len(), 1);
    assert_eq!(answer.page.columns[0].name, "id");
}

#[cfg(unix)]
fn write_stub_arc(dir: &Path, name: &str, body: &str) -> brightfield_shell::run::Runner {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write stub arc");
    let mut perms = std::fs::metadata(&path).expect("stat stub").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&path, perms).expect("chmod stub");
    brightfield_shell::run::Runner::at(path)
}

/// A draft edit whose `DraftModel.extensions` grows from `[]` to a newly
/// required extension reopens `WarmPreview` with that extension loaded before
/// lock, while subsequent edits that add no new extension reuse the warm
/// connection with zero reopen cost.
#[cfg(unix)]
#[test]
fn draft_reads_reopens_warm_preview_when_draft_extensions_grow() {
    let dir = TempDir::new("warm-reopen-extensions");
    let data = dir.path().join("items.csv");
    std::fs::write(&data, "v\n1\n2\n").expect("write initial csv");

    // Stub `arc` handling `operation record`: writes a plain SQL step when
    // `mode=plain`, and declares `extensions: [parquet]` with `LOAD parquet;`
    // when `mode=ext` (using statically linked `parquet` so the test runs
    // deterministically offline).
    let script = "#!/usr/bin/env python3\n\
import json, os, sys\n\
args = sys.argv[1:]\n\
assert args[:2] == ['operation', 'record'], f'unexpected args: {args}'\n\
step_name = args[args.index('--name') + 1]\n\
mode = 'plain'\n\
for i, a in enumerate(args):\n\
\x20   if a == '--arg' and i + 1 < len(args) and args[i + 1].startswith('mode='):\n\
\x20       mode = args[i + 1].split('=', 1)[1]\n\
os.makedirs('models', exist_ok=True)\n\
model_path = f'models/{step_name}.sql'\n\
if mode == 'ext':\n\
\x20   sql = f'LOAD parquet;\\nCREATE OR REPLACE TABLE \"{step_name}\" AS SELECT count(*) AS n FROM items;\\n'\n\
\x20   ext_yaml = '    extensions:\\n      - parquet\\n'\n\
else:\n\
\x20   sql = f'CREATE OR REPLACE TABLE \"{step_name}\" AS SELECT count(*) AS n FROM items;\\n'\n\
\x20   ext_yaml = ''\n\
with open(model_path, 'w') as f:\n\
\x20   f.write(sql)\n\
with open('arcform.yaml', 'a') as f:\n\
\x20   f.write(f'  - name: {step_name}\\n    sql: {model_path}\\n{ext_yaml}')\n\
print(json.dumps({'notes': []}), flush=True)\n";
    let stub = write_stub_arc(dir.path(), "stub-arc", script);

    use_own_preview_gate_on_this_thread();
    let src = TypedSource {
        data: data.clone(),
        reader: FileReader::Csv,
        root_table: "items".into(),
        steps: Vec::new(),
        order: None,
        runner: Some(stub),
        shown: Default::default(),
        casts: Vec::new(),
        file_roots: Vec::new(),
        load_extensions: Vec::new(),
        extensions: brightfield_shell::extensions_ensure::PreviewExtensionConfig {
            protocol_trusted: true,
            edition: brightfield_shell::edition::Edition::Full,
            coordinator: brightfield_shell::extensions_ensure::ExtensionEnsureCoordinator::new(),
            ..Default::default()
        },
    };
    let mut reads = DraftReads::start(src, vec!["items".to_string()], || {});

    let make_req = |mode: &str, tag: &str| StepRequest {
        long_name: "derive-column".to_string(),
        on: Some("items".to_string()),
        reads: Vec::new(),
        args: vec![
            ("mode".to_string(), mode.to_string()),
            ("tag".to_string(), tag.to_string()),
        ],
    };

    // Edit 1 (extensions: []): opens WarmPreview with 2 rows.
    reads.edit("step_a", make_req("plain", "1"));
    settle(&mut reads);
    let ans1 = reads.current().expect("edit 1 answered");
    assert!(ans1.model.extensions.is_empty());
    assert_eq!(ans1.page.rows[0][0].full(), "2");

    // Rewrite CSV on disk to 4 rows.
    std::fs::write(&data, "v\n1\n2\n3\n4\n").expect("rewrite csv to 4 rows");

    // Edit 2 (still extensions: []): reuses WarmPreview without reopening (still sees 2 rows).
    reads.edit("step_a", make_req("plain", "2"));
    settle(&mut reads);
    let ans2 = reads.current().expect("edit 2 answered");
    assert!(ans2.model.extensions.is_empty());
    assert_eq!(
        ans2.page.rows[0][0].full(),
        "2",
        "edit without new extensions must reuse the existing WarmPreview"
    );

    // Edit 3 (extensions grow from [] to ["parquet"]): WarmPreview must reopen
    // with `parquet` loaded, picking up the 4 rows on disk and returning rows cleanly.
    reads.edit("step_a", make_req("ext", "3"));
    settle(&mut reads);
    let ans3 = reads
        .current()
        .unwrap_or_else(|| panic!("edit 3 refused: {:?}", reads.refusal()));
    assert_eq!(ans3.model.extensions, vec!["parquet".to_string()]);
    assert_eq!(
        ans3.page.rows[0][0].full(),
        "4",
        "growing DraftModel.extensions must reopen WarmPreview"
    );

    // Rewrite CSV on disk to 6 rows; Edit 4 keeps ["parquet"] -> zero reopen cost (still 4 rows).
    std::fs::write(&data, "v\n1\n2\n3\n4\n5\n6\n").expect("rewrite csv to 6 rows");
    reads.edit("step_a", make_req("ext", "4"));
    settle(&mut reads);
    let ans4 = reads.current().expect("edit 4 answered");
    assert_eq!(
        ans4.page.rows[0][0].full(),
        "4",
        "edit keeping already-loaded extensions must reuse WarmPreview"
    );
}

/// When a draft edit adds a missing extension in a trusted Studio Protocol,
/// `DraftReads` streams `"Installing <ext>…"` via `status()`, surfaces a
/// structured `arc extensions ensure` refusal calmly in `refusal()`, and
/// recovers cleanly on a subsequent edit that drops the extension. Untrusted
/// Protocols and `Edition::Managed` refuse without invoking `arc extensions ensure`.
#[cfg(unix)]
#[test]
fn draft_reads_streams_ensure_status_surfaces_refusals_and_guards_untrusted_and_managed() {
    // Isolate HOME so `fts` is guaranteed absent locally even when cached on
    // the host machine. Nextest runs every test in its own process.
    let dir = TempDir::new("draft-ensure-status");
    let fake_home = dir.path().join("home");
    std::fs::create_dir_all(&fake_home).expect("create fake home");
    std::env::set_var("HOME", &fake_home);

    let data = dir.path().join("items.csv");
    std::fs::write(&data, "v\n1\n2\n").expect("write csv");
    let ensure_invoked = dir.path().join("ensure_invoked.txt");
    let release_gate = dir.path().join("release.flag");

    let script = format!(
        "#!/usr/bin/env python3\n\
import json, os, sys, time\n\
args = sys.argv[1:]\n\
if args[:2] == ['operation', 'record']:\n\
\x20   step_name = args[args.index('--name') + 1]\n\
\x20   mode = 'plain'\n\
\x20   for i, a in enumerate(args):\n\
\x20       if a == '--arg' and i + 1 < len(args) and args[i + 1].startswith('mode='):\n\
\x20           mode = args[i + 1].split('=', 1)[1]\n\
\x20   os.makedirs('models', exist_ok=True)\n\
\x20   model_path = f'models/{{step_name}}.sql'\n\
\x20   if mode == 'fts':\n\
\x20       sql = f'LOAD fts;\\nCREATE OR REPLACE TABLE \"{{step_name}}\" AS SELECT stem(\\'running\\', \\'english\\') AS s FROM items;\\n'\n\
\x20       ext_yaml = '    extensions:\\n      - fts\\n'\n\
\x20   else:\n\
\x20       sql = f'CREATE OR REPLACE TABLE \"{{step_name}}\" AS SELECT count(*) AS n FROM items;\\n'\n\
\x20       ext_yaml = ''\n\
\x20   with open(model_path, 'w') as f:\n\
\x20       f.write(sql)\n\
\x20   with open('arcform.yaml', 'a') as f:\n\
\x20       f.write(f'  - name: {{step_name}}\\n    sql: {{model_path}}\\n{{ext_yaml}}')\n\
\x20   print(json.dumps({{'notes': []}}), flush=True)\n\
elif args[:2] == ['extensions', 'ensure']:\n\
\x20   with open({inv:?}, 'a') as f:\n\
\x20       f.write(' '.join(args) + '\\n')\n\
\x20   print(json.dumps({{'event':'installing','extension':'fts','source':'core'}}), flush=True)\n\
\x20   deadline = time.time() + 60\n\
\x20   while not os.path.exists({gate:?}) and time.time() < deadline:\n\
\x20       time.sleep(0.02)\n\
\x20   print(json.dumps({{'event':'refused','extension':'fts','code':'offline_missing','message':'DuckDB extension fts is not installed and offline mode forbids downloads.'}}), flush=True)\n\
\x20   print(json.dumps({{'event':'done','ok':False}}), flush=True)\n\
\x20   sys.exit(1)\n\
else:\n\
\x20   sys.exit(2)\n",
        inv = ensure_invoked.to_string_lossy(),
        gate = release_gate.to_string_lossy(),
    );
    let stub = write_stub_arc(dir.path(), "stub-arc", &script);

    let make_req = |mode: &str| StepRequest {
        long_name: "derive-column".to_string(),
        on: Some("items".to_string()),
        reads: Vec::new(),
        args: vec![("mode".to_string(), mode.to_string())],
    };

    // 1. Untrusted Protocol must refuse without ever invoking `extensions ensure`.
    use_own_preview_gate_on_this_thread();
    let untrusted_src = TypedSource {
        data: data.clone(),
        reader: FileReader::Csv,
        root_table: "items".into(),
        steps: Vec::new(),
        order: None,
        runner: Some(stub.clone()),
        shown: Default::default(),
        casts: Vec::new(),
        file_roots: Vec::new(),
        load_extensions: Vec::new(),
        extensions: brightfield_shell::extensions_ensure::PreviewExtensionConfig {
            protocol_trusted: false,
            edition: brightfield_shell::edition::Edition::Full,
            coordinator: brightfield_shell::extensions_ensure::ExtensionEnsureCoordinator::new(),
            ..Default::default()
        },
    };
    let mut untrusted_reads = DraftReads::start(untrusted_src, vec!["items".to_string()], || {});
    untrusted_reads.edit("step_u", make_req("fts"));
    settle(&mut untrusted_reads);
    assert!(
        untrusted_reads
            .refusal()
            .is_some_and(|r| r.contains("not trusted")),
        "expected untrusted refusal, got: {:?}",
        untrusted_reads.refusal()
    );
    assert!(
        !ensure_invoked.exists(),
        "untrusted Protocol must never invoke arc extensions ensure"
    );
    drop(untrusted_reads);

    // 2. Managed edition must refuse without ever invoking `extensions ensure`.
    let managed_src = TypedSource {
        data: data.clone(),
        reader: FileReader::Csv,
        root_table: "items".into(),
        steps: Vec::new(),
        order: None,
        runner: Some(stub.clone()),
        shown: Default::default(),
        casts: Vec::new(),
        file_roots: Vec::new(),
        load_extensions: Vec::new(),
        extensions: brightfield_shell::extensions_ensure::PreviewExtensionConfig {
            protocol_trusted: true,
            edition: brightfield_shell::edition::Edition::Managed,
            coordinator: brightfield_shell::extensions_ensure::ExtensionEnsureCoordinator::new(),
            ..Default::default()
        },
    };
    let mut managed_reads = DraftReads::start(managed_src, vec!["items".to_string()], || {});
    managed_reads.edit("step_m", make_req("fts"));
    settle(&mut managed_reads);
    assert!(
        managed_reads
            .refusal()
            .is_some_and(|r| r.contains("built into")),
        "expected managed built-in refusal, got: {:?}",
        managed_reads.refusal()
    );
    assert!(
        !ensure_invoked.exists(),
        "managed edition must never invoke arc extensions ensure"
    );
    drop(managed_reads);

    // 3. Trusted Studio Protocol invokes `extensions ensure`, streams
    //    `"Installing fts…"` status, surfaces structured refusal cleanly, and
    //    recovers on the next plain edit.
    let trusted_src = TypedSource {
        data,
        reader: FileReader::Csv,
        root_table: "items".into(),
        steps: Vec::new(),
        order: None,
        runner: Some(stub),
        shown: Default::default(),
        casts: Vec::new(),
        file_roots: Vec::new(),
        load_extensions: Vec::new(),
        extensions: brightfield_shell::extensions_ensure::PreviewExtensionConfig {
            protocol_trusted: true,
            edition: brightfield_shell::edition::Edition::Full,
            coordinator: brightfield_shell::extensions_ensure::ExtensionEnsureCoordinator::new(),
            ..Default::default()
        },
    };
    let mut reads = DraftReads::start(trusted_src, vec!["items".to_string()], || {});
    reads.edit("step_t", make_req("fts"));

    let deadline = Instant::now() + brightfield_engine::PREVIEW_DEADLINE;
    let mut saw_installing = false;
    while Instant::now() < deadline {
        reads.poll();
        if reads.status() == Some("Installing fts\u{2026}") {
            saw_installing = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        saw_installing,
        "expected Installing fts status, got status={:?}, refusal={:?}",
        reads.status(),
        reads.refusal()
    );

    std::fs::write(&release_gate, "go").expect("release gate");
    settle(&mut reads);
    assert_eq!(reads.status(), None, "status clears once settled");
    assert_eq!(
        reads.refusal(),
        Some("DuckDB extension fts is not installed and offline mode forbids downloads.")
    );

    // Next edit drops `fts`: Warm::Closed recovers cleanly and returns rows.
    reads.edit("step_t", make_req("plain"));
    settle(&mut reads);
    let recovered = reads
        .current()
        .unwrap_or_else(|| panic!("recovery edit refused: {:?}", reads.refusal()));
    assert_eq!(recovered.page.rows[0][0].full(), "2");
    drop(reads);

    // 4. When the initial warm open blocks on an extension install, making
    //    multiple edits keeps the warm-up `"Installing fts…"` status visible
    //    until the initial open finishes, and a transient initial extension
    //    refusal keeps `Warm::Closed` so later edits retry instead of sticking
    //    in `Warm::Refused`.
    let retry_count = dir.path().join("initial_retry_count.txt");
    let initial_release = dir.path().join("initial_release.flag");
    let retry_script = format!(
        "#!/usr/bin/env python3\n\
import json, os, sys, time\n\
args = sys.argv[1:]\n\
if args[:2] == ['operation', 'record']:\n\
\x20   step_name = args[args.index('--name') + 1]\n\
\x20   os.makedirs('models', exist_ok=True)\n\
\x20   model_path = f'models/{{step_name}}.sql'\n\
\x20   with open(model_path, 'w') as f:\n\
\x20       f.write(f'CREATE OR REPLACE TABLE \"{{step_name}}\" AS SELECT count(*) AS n FROM items;\\n')\n\
\x20   with open('arcform.yaml', 'a') as f:\n\
\x20       f.write(f'  - name: {{step_name}}\\n    sql: {{model_path}}\\n')\n\
\x20   print(json.dumps({{'notes': []}}), flush=True)\n\
elif args[:2] == ['extensions', 'ensure']:\n\
\x20   n = 1\n\
\x20   if os.path.exists({cnt:?}):\n\
\x20       n = int(open({cnt:?}).read().strip()) + 1\n\
\x20   open({cnt:?}, 'w').write(str(n))\n\
\x20   print(json.dumps({{'event':'installing','extension':'fts','source':'core'}}), flush=True)\n\
\x20   if n == 1:\n\
\x20       deadline = time.time() + 60\n\
\x20       while not os.path.exists({rel:?}) and time.time() < deadline:\n\
\x20           time.sleep(0.01)\n\
\x20   msg = f'DuckDB extension fts attempt {{n}} offline.'\n\
\x20   print(json.dumps({{'event':'refused','extension':'fts','code':'offline_missing','message':msg}}), flush=True)\n\
\x20   print(json.dumps({{'event':'done','ok':False}}), flush=True)\n\
\x20   sys.exit(1)\n\
else:\n\
\x20   sys.exit(2)\n",
        cnt = retry_count.to_string_lossy(),
        rel = initial_release.to_string_lossy(),
    );
    let retry_stub = write_stub_arc(dir.path(), "stub-retry", &retry_script);
    let upstream_ext_src = TypedSource {
        data: dir.path().join("items.csv"),
        reader: FileReader::Csv,
        root_table: "items".into(),
        steps: Vec::new(),
        order: None,
        runner: Some(retry_stub),
        shown: Default::default(),
        casts: Vec::new(),
        file_roots: Vec::new(),
        load_extensions: vec!["fts".into()],
        extensions: brightfield_shell::extensions_ensure::PreviewExtensionConfig {
            protocol_trusted: true,
            edition: brightfield_shell::edition::Edition::Full,
            coordinator: brightfield_shell::extensions_ensure::ExtensionEnsureCoordinator::new(),
            ..Default::default()
        },
    };
    let mut initial_fail_reads =
        DraftReads::start(upstream_ext_src, vec!["items".to_string()], || {});
    let warm_deadline = Instant::now() + brightfield_engine::PREVIEW_DEADLINE;
    while initial_fail_reads.status() != Some("Installing fts\u{2026}") {
        initial_fail_reads.poll();
        assert!(
            Instant::now() < warm_deadline,
            "initial warm open never streamed Installing fts status"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    // Making two edits while the initial warm open is blocked must keep the
    // warm-up install status visible.
    initial_fail_reads.edit("step_a", make_req("plain"));
    initial_fail_reads.edit("step_b", make_req("plain"));
    initial_fail_reads.poll();
    assert_eq!(
        initial_fail_reads.status(),
        Some("Installing fts\u{2026}"),
        "initial warm-up status must remain visible across multiple edits"
    );
    std::fs::write(&initial_release, "go").expect("release initial open");
    settle(&mut initial_fail_reads);
    assert_eq!(
        initial_fail_reads.status(),
        None,
        "warm-up status clears once an answer arrives"
    );
    let first_refusal = initial_fail_reads
        .refusal()
        .expect("first settled edit refuses while offline")
        .to_string();
    initial_fail_reads.edit("step_c", make_req("plain"));
    settle(&mut initial_fail_reads);
    let second_refusal = initial_fail_reads
        .refusal()
        .expect("next edit retries while still offline")
        .to_string();
    assert_ne!(
        first_refusal, second_refusal,
        "draft must retry after initial extension refusal instead of sticking in Warm::Refused"
    );
}
