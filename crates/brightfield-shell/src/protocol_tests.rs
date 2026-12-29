//! Running a Protocol's `tests.yaml` through `arc test` and reading its
//! declared tests and results for the console's Tests pane.
//!
//! `arc test` owns every validation and execution rule. Brightfield spawns it
//! through the same [`crate::run::arc_command`] path `Run` uses, passes
//! `--junit` to a temporary file for structured pass/fail outcomes and
//! failure details, and reads `name` and `risk` from `tests.yaml` so passing
//! tests display the risk they guard alongside failing ones.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::SystemTime;

use crate::edition::{Capability, Edition};
use crate::run::{arc_command, folders_of, refusal_for_run, Runner};

/// The file beside `arcform.yaml` that holds a Protocol's tests.
pub const TESTS_FILENAME: &str = "tests.yaml";

/// One test declared in `tests.yaml`, as read for display before and after a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeclaredTest {
    /// The test's name.
    pub name: String,
    /// One-line description of the risk this test guards.
    pub risk: String,
    /// Deterministic digest of this test's YAML definition, used to invalidate
    /// cached pass/fail results when the test is edited.
    pub fingerprint: u64,
}

/// What reading `<dir>/tests.yaml` produced.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DeclaredTests {
    /// No `tests.yaml` file sits in the Protocol's folder (or no folder exists).
    #[default]
    Missing,
    /// `tests.yaml` exists and parsed as a list of test entries.
    Loaded(Vec<DeclaredTest>),
    /// `tests.yaml` exists but could not be read or parsed as a YAML list.
    Invalid(String),
}

impl DeclaredTests {
    /// Whether a `tests.yaml` file is present (valid or invalid).
    #[must_use]
    pub const fn file_exists(&self) -> bool {
        !matches!(self, Self::Missing)
    }

    /// The declared tests when loaded, or an empty slice otherwise.
    #[must_use]
    pub fn list(&self) -> &[DeclaredTest] {
        match self {
            Self::Loaded(tests) => tests,
            Self::Missing | Self::Invalid(_) => &[],
        }
    }
}

/// Outcome of a single Protocol test.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TestOutcome {
    /// Declared in `tests.yaml` and not run in this session yet.
    NotRun,
    /// `arc test` reported the test passed.
    Passed,
    /// `arc test` reported the test failed, with what happened.
    Failed {
        /// Multi-line explanation from `arc test` of what happened.
        what: String,
    },
}

/// One row shown in the console's Tests pane.
#[derive(Clone, Debug, PartialEq)]
pub struct TestCaseResult {
    /// Test name.
    pub name: String,
    /// Risk this test guards (from `tests.yaml` or the JUnit failure message).
    pub risk: String,
    /// Current pass/fail/not-run outcome.
    pub outcome: TestOutcome,
    /// Elapsed runtime in seconds when the test has run.
    pub seconds: Option<f64>,
}

/// Finished output of one `arc test` invocation.
#[derive(Clone, Debug, PartialEq)]
pub struct TestsRunFinished {
    /// The Protocol folder tested.
    pub dir: PathBuf,
    /// Single test name when only one test was run; `None` for all tests.
    pub only: Option<String>,
    /// Per-test outcomes parsed from JUnit XML and enriched with `risk`.
    pub results: Vec<TestCaseResult>,
    /// Per-test YAML definition fingerprints read right before `arc test`
    /// started, so a test edited while `arc test` is in flight stays `NotRun`
    /// when the stale run lands.
    pub tested_fingerprints: BTreeMap<String, u64>,
    /// Digest of `arcform.yaml`, referenced step files, and test fixtures read
    /// right before `arc test` started, so editing the Protocol invalidates
    /// cached pass/fail results.
    pub tested_protocol_fingerprint: u64,
    /// Top-level error when `arc test` refused to run or wrote no JUnit file.
    pub error: Option<String>,
    /// Combined stdout and stderr output from `arc test`.
    pub log: String,
    /// Whether `arc test` exited with status 0.
    pub succeeded: bool,
}

/// Per-Protocol state kept for the console's Tests pane.
#[derive(Clone, Debug)]
pub struct ProtocolTestsState {
    /// Protocol folder this state describes.
    pub dir: Option<PathBuf>,
    /// Last observed `(mtime, len)` of `<dir>/tests.yaml`.
    file_stat: Option<(Option<SystemTime>, u64)>,
    /// Last observed `(path, mtime, len)` snapshot of `arcform.yaml`, step
    /// files, and fixtures watched for Protocol-wide invalidation.
    protocol_stat: Vec<(PathBuf, Option<SystemTime>, u64)>,
    /// Current content digest of `arcform.yaml`, step files, and fixtures.
    protocol_fingerprint: u64,
    /// Declared tests read from `<dir>/tests.yaml`.
    pub declared: DeclaredTests,
    /// Whether a test run is currently in progress for this folder.
    pub running: bool,
    /// Results from runs in this session, keyed by test name alongside the
    /// `(test_fingerprint, protocol_fingerprint)` pair that was tested.
    results_by_name: BTreeMap<String, (u64, u64, TestCaseResult)>,
    /// Ordering of results from the last run when `tests.yaml` is invalid or
    /// tests were renamed during a run.
    last_order: Vec<String>,
    /// Top-level refusal or setup error from the last run, if any.
    pub last_error: Option<String>,
    /// Whether at least one test run has finished for this folder.
    pub has_run: bool,
    /// Whether `Run tests` can start right now, or the plain sentence explaining why not.
    pub run_availability: Result<(), String>,
}

impl Default for ProtocolTestsState {
    fn default() -> Self {
        Self {
            dir: None,
            file_stat: None,
            protocol_stat: Vec::new(),
            protocol_fingerprint: 0,
            declared: DeclaredTests::Missing,
            running: false,
            results_by_name: BTreeMap::new(),
            last_order: Vec::new(),
            last_error: None,
            has_run: false,
            run_availability: Err("This Protocol has no tests.yaml file.".to_string()),
        }
    }
}

impl ProtocolTestsState {
    /// Clear all cached test state (on document swap).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Sync the state with the open Protocol's `dir` and re-read `tests.yaml`
    /// or Protocol input digests whenever the folder, `tests.yaml`,
    /// `arcform.yaml`, step files, or fixtures changed.
    pub fn sync_dir(&mut self, dir: Option<&Path>) {
        let same_dir = self.dir.as_deref() == dir;
        if !same_dir {
            self.reset();
            self.dir = dir.map(Path::to_path_buf);
        }
        let Some(dir) = dir else {
            return;
        };
        let path = dir.join(TESTS_FILENAME);
        let stat = std::fs::metadata(&path)
            .ok()
            .map(|m| (m.modified().ok(), m.len()));
        let tests_changed = !same_dir || stat != self.file_stat;
        if tests_changed {
            self.file_stat = stat;
            self.declared = read_declared_tests(dir);
        }

        let protocol_changed =
            !same_dir || tests_changed || protocol_stat_changed(&self.protocol_stat);
        if protocol_changed {
            let (fp, next_stat) = protocol_inputs_fingerprint(dir);
            self.protocol_fingerprint = fp;
            self.protocol_stat = next_stat;
        }

        if same_dir && (tests_changed || protocol_changed) {
            self.prune_stale_results();
        }
    }

    /// Force an immediate re-read of `tests.yaml` and Protocol inputs from disk
    /// (e.g. after saving `tests.yaml` or step SQL), invalidating cached results
    /// whose test definition or Protocol inputs changed.
    pub fn reload_file(&mut self) {
        let Some(dir) = self.dir.clone() else {
            return;
        };
        let path = dir.join(TESTS_FILENAME);
        self.file_stat = std::fs::metadata(&path)
            .ok()
            .map(|m| (m.modified().ok(), m.len()));
        self.declared = read_declared_tests(&dir);
        let (fp, next_stat) = protocol_inputs_fingerprint(&dir);
        self.protocol_fingerprint = fp;
        self.protocol_stat = next_stat;
        self.prune_stale_results();
    }

    /// Drop cached results for tests removed from `tests.yaml`, whose YAML
    /// definition changed, or whose underlying Protocol inputs changed since
    /// they last ran, and clear stale setup errors.
    fn prune_stale_results(&mut self) {
        self.last_error = None;
        let current: BTreeMap<&str, u64> = self
            .declared
            .list()
            .iter()
            .map(|t| (t.name.as_str(), t.fingerprint))
            .collect();
        let cur_proto = self.protocol_fingerprint;
        self.results_by_name.retain(|name, (test_fp, proto_fp, _)| {
            *proto_fp == cur_proto && current.get(name.as_str()).is_some_and(|cur| cur == test_fp)
        });
        self.last_order
            .retain(|name| self.results_by_name.contains_key(name));
    }

    /// Record the outcome of a finished `arc test` run for this folder.
    pub fn apply_finished(&mut self, finished: TestsRunFinished) {
        self.running = false;
        self.has_run = true;
        self.last_error = finished.error;
        if finished.only.is_none() {
            self.results_by_name.clear();
            self.last_order.clear();
        }
        let proto_fp = finished.tested_protocol_fingerprint;
        for result in finished.results {
            if !self.last_order.contains(&result.name) {
                self.last_order.push(result.name.clone());
            }
            let fp = finished
                .tested_fingerprints
                .get(result.name.as_str())
                .copied()
                .unwrap_or(0);
            self.results_by_name
                .insert(result.name.clone(), (fp, proto_fp, result));
        }
    }

    /// Rows to display in the Tests pane, in `tests.yaml` order.
    #[must_use]
    pub fn rows(&self) -> Vec<TestCaseResult> {
        let declared = self.declared.list();
        let cur_proto = self.protocol_fingerprint;
        if !declared.is_empty() {
            return declared
                .iter()
                .map(|test| {
                    if let Some((fp, proto_fp, ran)) = self.results_by_name.get(&test.name) {
                        if *fp == test.fingerprint && *proto_fp == cur_proto {
                            return TestCaseResult {
                                name: test.name.clone(),
                                risk: if test.risk.is_empty() {
                                    ran.risk.clone()
                                } else {
                                    test.risk.clone()
                                },
                                outcome: ran.outcome.clone(),
                                seconds: ran.seconds,
                            };
                        }
                    }
                    TestCaseResult {
                        name: test.name.clone(),
                        risk: test.risk.clone(),
                        outcome: TestOutcome::NotRun,
                        seconds: None,
                    }
                })
                .collect();
        }
        self.last_order
            .iter()
            .filter_map(|name| {
                self.results_by_name
                    .get(name)
                    .filter(|(_, proto_fp, _)| *proto_fp == cur_proto)
                    .map(|(_, _, r)| r.clone())
            })
            .collect()
    }

    /// `(passed, failed, not_run)` counts across [`Self::rows`].
    #[must_use]
    pub fn counts(&self) -> (usize, usize, usize) {
        let mut passed = 0;
        let mut failed = 0;
        let mut not_run = 0;
        for row in self.rows() {
            match row.outcome {
                TestOutcome::Passed => passed += 1,
                TestOutcome::Failed { .. } => failed += 1,
                TestOutcome::NotRun => not_run += 1,
            }
        }
        (passed, failed, not_run)
    }
}

/// Read `name` and `risk` for each entry in `<dir>/tests.yaml`.
///
/// Validation of fixtures, breaks, expectations, and checks stays with
/// `arc test`; this reader only extracts display metadata so passing tests
/// show their `risk:` line and tests appear before the first run.
#[must_use]
pub fn read_declared_tests(dir: &Path) -> DeclaredTests {
    let path = dir.join(TESTS_FILENAME);
    if !path.is_file() {
        return DeclaredTests::Missing;
    }
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) => return DeclaredTests::Invalid(format!("Could not read {TESTS_FILENAME}: {e}")),
    };
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return DeclaredTests::Loaded(Vec::new());
    }
    let value: serde_yaml::Value = match serde_yaml::from_str(&text) {
        Ok(value) => value,
        Err(e) => return DeclaredTests::Invalid(format!("{TESTS_FILENAME}: {e}")),
    };
    let Some(seq) = value.as_sequence() else {
        return DeclaredTests::Invalid(format!("{TESTS_FILENAME} must be a YAML list of tests."));
    };
    let mut out = Vec::with_capacity(seq.len());
    for entry in seq {
        let Some(map) = entry.as_mapping() else {
            return DeclaredTests::Invalid(format!(
                "Each entry in {TESTS_FILENAME} must be a mapping."
            ));
        };
        let name = map
            .get(serde_yaml::Value::String("name".to_string()))
            .and_then(serde_yaml::Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        if name.is_empty() {
            continue;
        }
        let risk = map
            .get(serde_yaml::Value::String("risk".to_string()))
            .and_then(serde_yaml::Value::as_str)
            .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
            .unwrap_or_default();
        let fingerprint = fingerprint_yaml_entry(entry);
        out.push(DeclaredTest {
            name,
            risk,
            fingerprint,
        });
    }
    DeclaredTests::Loaded(out)
}

/// Deterministic FNV-1a digest of one YAML test entry so editing a test's
/// `checks:`, `fixtures:`, `break:`, or `expect:` invalidates its cached result.
fn fingerprint_yaml_entry(entry: &serde_yaml::Value) -> u64 {
    let serialized = serde_yaml::to_string(entry).unwrap_or_default();
    fnv1a_bytes(0xcbf2_9ce4_8422_2325, serialized.as_bytes())
}

fn fnv1a_bytes(mut hash: u64, bytes: &[u8]) -> u64 {
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Fast per-frame stat check: returns `true` if any previously watched file's
/// `(mtime, len)` changed or disappeared.
fn protocol_stat_changed(watched: &[(PathBuf, Option<SystemTime>, u64)]) -> bool {
    if watched.is_empty() {
        return true;
    }
    watched.iter().any(|(path, prev_mtime, prev_len)| {
        let cur = std::fs::metadata(path)
            .ok()
            .map(|m| (m.modified().ok(), m.len()));
        cur != Some((*prev_mtime, *prev_len))
    })
}

/// Collect relative input file paths that affect `arc test`: `arcform.yaml`,
/// step SQL/check/measure/script/input files named under `steps:` (excluding
/// `db:`, output keys such as `out:`/`dest:`/`dictionary:`/`schema:`/`lineage:`,
/// and anything under `build/`), local source files (`own_files::source_files`
/// and `data/`), `tests.yaml` `fixtures:` / `measure_history:`, and files under
/// `models/` and `fixtures/`. `tests.yaml` itself is excluded because each test
/// carries its own per-entry fingerprint.
fn collect_protocol_input_paths(dir: &Path) -> Vec<PathBuf> {
    let mut set = std::collections::BTreeSet::new();
    let manifest_path = dir.join(arc::spec::MANIFEST_FILENAME);
    if manifest_path.is_file() {
        set.insert(manifest_path.clone());
        if let Ok(text) = std::fs::read_to_string(&manifest_path) {
            if let Ok(val) = serde_yaml::from_str::<serde_yaml::Value>(&text) {
                collect_manifest_input_files(dir, &val, &mut set);
            }
        }
    }
    if let Some(sources) = crate::own_files::source_files(dir) {
        let working_db = arc::spec::protocol_db_path(dir).ok();
        let working_db_canon = working_db.as_deref().and_then(|p| p.canonicalize().ok());
        for src in sources {
            let resolved = if src.is_absolute() {
                src
            } else {
                dir.join(&src)
            };
            if !resolved.is_file() {
                continue;
            }
            let in_generated_subdir = resolved.strip_prefix(dir).ok().is_some_and(|rel| {
                let first = rel
                    .components()
                    .next()
                    .and_then(|c| c.as_os_str().to_str())
                    .unwrap_or("");
                matches!(first, "build" | ".arc")
            });
            let is_working_db = working_db.as_deref() == Some(resolved.as_path())
                || (working_db_canon.is_some() && resolved.canonicalize().ok() == working_db_canon);
            if !in_generated_subdir && !is_working_db {
                set.insert(resolved);
            }
        }
    }
    let tests_path = dir.join(TESTS_FILENAME);
    if let Ok(text) = std::fs::read_to_string(&tests_path) {
        if let Ok(val) = serde_yaml::from_str::<serde_yaml::Value>(&text) {
            if let Some(seq) = val.as_sequence() {
                for entry in seq {
                    for key in ["fixtures", "measure_history"] {
                        if let Some(val) = entry.get(key) {
                            collect_yaml_local_files(dir, val, &mut set);
                        }
                    }
                }
            }
        }
    }
    for subdir in ["models", "fixtures", "data"] {
        collect_dir_files(&dir.join(subdir), 3, &mut set);
    }
    set.remove(&tests_path);
    set.into_iter().collect()
}

/// Whether `key` inside an operator `with:` mapping names an output destination
/// rather than an input file read by the step.
fn is_operator_output_key(key: &str) -> bool {
    matches!(
        key,
        "out"
            | "output"
            | "dest"
            | "destination"
            | "dictionary"
            | "schema"
            | "lineage"
            | "descriptor_out"
            | "db"
            | "database"
            | "to"
            | "target"
            | "report"
            | "html"
            | "pdf"
    )
}

/// Whether `rel` names a generated build artefact or working database file that
/// `arc test` leaves out of its temporary copy and that an ordinary Run writes.
fn is_generated_or_db_path(rel: &str) -> bool {
    let trimmed = rel.trim().trim_start_matches("./");
    let first = trimmed.split(['/', '\\']).next().unwrap_or("");
    if matches!(first, "build" | ".arc") {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.ends_with(".duckdb") || lower.ends_with(".db") || lower.ends_with(".wal")
}

/// Walk `arcform.yaml`'s `steps:` tree (recursing into nested `steps:` blocks)
/// and collect only local input files (`sql`, `check`, `measure`, `script`,
/// `code`, and non-output `with:` file paths such as `parquet`, `path`,
/// `overrides`, `template`), leaving out `db:`, target `db:`, `build/`, and
/// output keys written by operators (`out`, `dest`, `dictionary`, `schema`,
/// `lineage`, etc.).
fn collect_manifest_input_files(
    dir: &Path,
    value: &serde_yaml::Value,
    out: &mut std::collections::BTreeSet<PathBuf>,
) {
    let Some(map) = value.as_mapping() else {
        return;
    };
    let Some(steps) = map
        .get(serde_yaml::Value::String("steps".to_string()))
        .and_then(serde_yaml::Value::as_sequence)
    else {
        return;
    };
    for step in steps {
        let Some(step_map) = step.as_mapping() else {
            continue;
        };
        for key in ["sql", "check", "measure", "script", "code"] {
            if let Some(v) = step_map.get(serde_yaml::Value::String(key.to_string())) {
                collect_yaml_local_files(dir, v, out);
            }
        }
        if let Some(with_map) = step_map
            .get(serde_yaml::Value::String("with".to_string()))
            .and_then(serde_yaml::Value::as_mapping)
        {
            for (k, v) in with_map {
                let Some(key_str) = k.as_str() else {
                    continue;
                };
                if !is_operator_output_key(key_str) {
                    collect_yaml_local_files(dir, v, out);
                }
            }
        }
        // Recurse into block / foreach nested `steps:`.
        if step_map.contains_key(serde_yaml::Value::String("steps".to_string())) {
            collect_manifest_input_files(dir, step, out);
        }
    }
}

fn collect_yaml_local_files(
    dir: &Path,
    value: &serde_yaml::Value,
    out: &mut std::collections::BTreeSet<PathBuf>,
) {
    match value {
        serde_yaml::Value::String(s) => {
            let trimmed = s.trim();
            if !trimmed.is_empty()
                && !trimmed.contains('\n')
                && !trimmed.contains("://")
                && trimmed.len() <= 260
                && !is_generated_or_db_path(trimmed)
            {
                let candidate = dir.join(trimmed);
                if candidate.is_file() {
                    out.insert(candidate);
                }
            }
        }
        serde_yaml::Value::Sequence(seq) => {
            for item in seq {
                collect_yaml_local_files(dir, item, out);
            }
        }
        serde_yaml::Value::Mapping(map) => {
            for (_, v) in map {
                collect_yaml_local_files(dir, v, out);
            }
        }
        _ => {}
    }
}

fn collect_dir_files(dir: &Path, depth: usize, out: &mut std::collections::BTreeSet<PathBuf>) {
    if depth == 0 || !dir.is_dir() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_default();
            if !is_generated_or_db_path(&name) {
                out.insert(path);
            }
        } else if path.is_dir() {
            collect_dir_files(&path, depth - 1, out);
        }
    }
}

/// Deterministic content digest and stat snapshot of `arcform.yaml`, step SQL/check
/// files, and declared test fixtures inside `dir`.
fn protocol_inputs_fingerprint(dir: &Path) -> (u64, Vec<(PathBuf, Option<SystemTime>, u64)>) {
    let paths = collect_protocol_input_paths(dir);
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut stats = Vec::with_capacity(paths.len());
    for path in paths {
        let rel = path
            .strip_prefix(dir)
            .unwrap_or(path.as_path())
            .to_string_lossy();
        hash = fnv1a_bytes(hash, rel.as_bytes());
        hash = fnv1a_bytes(hash, &[0]);
        if let Ok(meta) = std::fs::metadata(&path) {
            let mtime = meta.modified().ok();
            let len = meta.len();
            stats.push((path.clone(), mtime, len));
            // Hash file bytes for reasonable text/fixture files; fall back to
            // `(mtime, len)` for large data files so large CSVs/Parquets stay fast.
            if len <= 2 * 1024 * 1024 {
                if let Ok(bytes) = std::fs::read(&path) {
                    hash = fnv1a_bytes(hash, &bytes);
                }
            } else {
                hash = fnv1a_bytes(hash, &len.to_le_bytes());
                if let Some(secs) = mtime
                    .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                {
                    hash = fnv1a_bytes(hash, &secs.to_le_bytes());
                }
            }
        }
        hash = fnv1a_bytes(hash, &[0xff]);
    }
    (hash, stats)
}

/// In the managed App Sandbox edition, `arc test` creates each test's temporary
/// copy as a hidden sibling directory beside `dir` (`<parent>/.<folder>.arc-test-*`).
/// Return a plain refusal sentence when `edition` requires folder grants and
/// `dir`'s parent directory is not covered by a grant.
#[must_use]
pub(crate) fn parent_grant_refusal_for(
    edition: Edition,
    dir: &Path,
    parent_needs_grant: impl FnOnce(&Path) -> bool,
) -> Option<String> {
    if edition.allows(Capability::UngrantedPaths) {
        return None;
    }
    let parent = dir.parent()?;
    if !parent_needs_grant(parent) {
        return None;
    }
    Some(format!(
        "Run tests needs access to {} so Brightfield can make a temporary test copy beside this \
         Protocol. Move the Protocol into your Protocols folder, or allow access to {}.",
        parent.display(),
        parent.display()
    ))
}

/// Keep sandbox folder grants active for `dir`, its sources, the Protocols root,
/// and `dir`'s parent folder (where `arc test` creates its temporary sibling copy).
fn hold_for_tests(dir: &Path) -> crate::grants::GrantHold<'static> {
    let mut folders = folders_of(dir);
    if let Some(parent) = dir.parent() {
        let parent_buf = parent.to_path_buf();
        if !folders.contains(&parent_buf) {
            folders.push(parent_buf);
        }
    }
    crate::grants::store().hold(&folders)
}

/// A background `arc test` invocation, polled once per frame by the window.
pub struct TestsRun {
    dir: PathBuf,
    outcome: Receiver<TestsRunFinished>,
    done: bool,
}

impl TestsRun {
    /// Spawn `arc test` for `dir` (all tests, or only `only`) on a worker thread.
    #[must_use]
    pub fn begin(
        runner: &Runner,
        dir: &Path,
        only: Option<String>,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let program = runner.program().to_path_buf();
        let dir_owned = dir.to_path_buf();
        let dir_for_thread = dir_owned.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let finished = run_to_completion(&program, &dir_for_thread, only);
            let _ = tx.send(finished);
            wake();
        });
        Self {
            dir: dir_owned,
            outcome: rx,
            done: false,
        }
    }

    /// The Protocol folder being tested.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Take the finished result once available without blocking.
    pub fn try_take(&mut self) -> Option<TestsRunFinished> {
        if self.done {
            return None;
        }
        match self.outcome.try_recv() {
            Ok(finished) => {
                self.done = true;
                Some(finished)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.done = true;
                Some(TestsRunFinished {
                    dir: self.dir.clone(),
                    only: None,
                    results: Vec::new(),
                    tested_fingerprints: BTreeMap::new(),
                    tested_protocol_fingerprint: 0,
                    error: Some("The test worker stopped before returning results.".to_string()),
                    log: String::new(),
                    succeeded: false,
                })
            }
        }
    }

    /// Block until `arc test` completes and return the result.
    #[must_use]
    pub fn wait(mut self) -> TestsRunFinished {
        self.done = true;
        self.outcome.recv().unwrap_or_else(|_| TestsRunFinished {
            dir: self.dir.clone(),
            only: None,
            results: Vec::new(),
            tested_fingerprints: BTreeMap::new(),
            tested_protocol_fingerprint: 0,
            error: Some("The test worker stopped before returning results.".to_string()),
            log: String::new(),
            succeeded: false,
        })
    }
}

/// Whether `arcform.yaml` in `dir` declares any operator step (`op:`), recursively
/// across nested `steps:` blocks and `hooks:`. Only operator steps can need a
/// downloaded asset pack, so SQL/check/command Protocols skip asset preflight.
fn manifest_names_an_operator(dir: &Path) -> bool {
    fn has_op_in_steps(value: &serde_yaml::Value) -> bool {
        let Some(steps) = value.get("steps").and_then(serde_yaml::Value::as_sequence) else {
            return false;
        };
        steps.iter().any(|step| {
            step.get("op").is_some() || (step.get("steps").is_some() && has_op_in_steps(step))
        })
    }
    let Ok(text) = std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME)) else {
        return false;
    };
    let Ok(val) = serde_yaml::from_str::<serde_yaml::Value>(&text) else {
        return false;
    };
    if has_op_in_steps(&val) {
        return true;
    }
    val.get("hooks")
        .and_then(serde_yaml::Value::as_mapping)
        .is_some_and(|hooks| hooks.values().any(|hook| hook.get("op").is_some()))
}

/// Format a refusal sentence when `arc assets list --protocol <dir> --json`
/// reports any pack used by `dir` as missing, corrupt, unknown-pin, or lacking
/// its pinned revision, or if asset inspection itself fails (fail-closed), so
/// `arc test` (which has no `--no-download-assets` flag and runs every step
/// from scratch without `build/`) never downloads packs unseen.
fn missing_packs_refusal(program: &Path, dir: &Path) -> Option<String> {
    use crate::assets::{AssetsListJob, OperatorPackStatus, ProtocolPinState};

    if !manifest_names_an_operator(dir) || arc::spec::Manifest::load(dir).is_err() {
        return None;
    }
    let runner = Runner::at(program);
    let summary = match AssetsListJob::begin(&runner, Some(dir), || {}).wait() {
        Ok(summary) => summary,
        Err(why) => {
            return Some(format!(
                "Could not verify downloaded asset packs before running tests: {why}"
            ));
        }
    };
    let mut names: Vec<String> = Vec::new();
    for pack in &summary.operator_packs {
        let Some(pin) = pack.protocol_pin_status.as_ref() else {
            continue;
        };
        if !pin.used {
            continue;
        }
        let unavailable = matches!(
            pack.status,
            OperatorPackStatus::NotDownloaded | OperatorPackStatus::Corrupt
        ) || matches!(pin.state, ProtocolPinState::PinnedUnknown)
            || (pin.pinned_rev.is_some() && !pin.pinned_installed);
        if unavailable {
            names.push(if pack.name.is_empty() {
                pack.id.clone()
            } else {
                pack.name.clone()
            });
        }
    }
    if names.is_empty() {
        return None;
    }
    names.sort();
    names.dedup();
    let list = names.join(", ");
    Some(format!(
        "Tests need downloaded asset packs that are not installed yet ({list}). Run this Protocol \
         or open Downloaded assets to install them before running tests."
    ))
}

/// Run `arc test` synchronously to completion and parse its JUnit XML report.
fn run_to_completion(program: &Path, dir: &Path, only: Option<String>) -> TestsRunFinished {
    if let Some(reason) = refusal_for_run(dir) {
        return TestsRunFinished {
            dir: dir.to_path_buf(),
            only,
            results: Vec::new(),
            tested_fingerprints: BTreeMap::new(),
            tested_protocol_fingerprint: 0,
            error: Some(reason.clone()),
            log: reason,
            succeeded: false,
        };
    }

    if let Some(reason) = missing_packs_refusal(program, dir) {
        return TestsRunFinished {
            dir: dir.to_path_buf(),
            only,
            results: Vec::new(),
            tested_fingerprints: BTreeMap::new(),
            tested_protocol_fingerprint: 0,
            error: Some(reason.clone()),
            log: reason,
            succeeded: false,
        };
    }

    let declared = read_declared_tests(dir);
    let declared_risks: BTreeMap<String, String> = declared
        .list()
        .iter()
        .map(|t| (t.name.clone(), t.risk.clone()))
        .collect();
    let tested_fingerprints: BTreeMap<String, u64> = declared
        .list()
        .iter()
        .map(|t| (t.name.clone(), t.fingerprint))
        .collect();
    let (tested_protocol_fingerprint, _) = protocol_inputs_fingerprint(dir);

    let scratch = match tempfile::tempdir() {
        Ok(tmp) => tmp,
        Err(e) => {
            let msg = format!("Could not create a temporary folder for test results: {e}");
            return TestsRunFinished {
                dir: dir.to_path_buf(),
                only,
                results: Vec::new(),
                tested_fingerprints: BTreeMap::new(),
                tested_protocol_fingerprint,
                error: Some(msg.clone()),
                log: msg,
                succeeded: false,
            };
        }
    };
    let junit_path = scratch.path().join("junit.xml");
    let mut args: Vec<std::ffi::OsString> = vec![
        "test".into(),
        "--dir".into(),
        dir.as_os_str().to_os_string(),
        "--junit".into(),
        junit_path.as_os_str().to_os_string(),
    ];
    if let Some(name) = &only {
        args.push(name.into());
    }

    let _hold = hold_for_tests(dir);
    let output = match arc_command(program, dir, &args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
    {
        Ok(output) => output,
        Err(e) => {
            let msg = format!("Could not start Brightfield's engine to run tests: {e}");
            return TestsRunFinished {
                dir: dir.to_path_buf(),
                only,
                results: Vec::new(),
                tested_fingerprints: BTreeMap::new(),
                tested_protocol_fingerprint,
                error: Some(msg.clone()),
                log: msg,
                succeeded: false,
            };
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let log = match (stdout.trim().is_empty(), stderr.trim().is_empty()) {
        (false, false) => format!("{stdout}\n{stderr}"),
        (false, true) => stdout.into_owned(),
        (true, false) => stderr.into_owned(),
        (true, true) => String::new(),
    };
    let succeeded = output.status.success();

    if let Ok(xml) = std::fs::read_to_string(&junit_path) {
        match parse_junit_xml(&xml) {
            Ok(cases) => {
                let results = cases
                    .into_iter()
                    .map(|case| {
                        let risk = declared_risks
                            .get(&case.name)
                            .filter(|r| !r.is_empty())
                            .cloned()
                            .or(case.failure_risk)
                            .unwrap_or_default();
                        let outcome = match case.failure_what {
                            Some(what) => TestOutcome::Failed { what },
                            None => TestOutcome::Passed,
                        };
                        TestCaseResult {
                            name: case.name,
                            risk,
                            outcome,
                            seconds: case.seconds,
                        }
                    })
                    .collect();
                return TestsRunFinished {
                    dir: dir.to_path_buf(),
                    only,
                    results,
                    tested_fingerprints,
                    tested_protocol_fingerprint,
                    error: None,
                    log,
                    succeeded,
                };
            }
            Err(parse_err) => {
                return TestsRunFinished {
                    dir: dir.to_path_buf(),
                    only,
                    results: Vec::new(),
                    tested_fingerprints: BTreeMap::new(),
                    tested_protocol_fingerprint,
                    error: Some(format!("Could not read test results: {parse_err}")),
                    log,
                    succeeded: false,
                };
            }
        }
    }

    let error = if succeeded {
        None
    } else {
        let trimmed = log.trim();
        let message = if trimmed.is_empty() {
            "The test run stopped without writing results.".to_string()
        } else {
            trimmed
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        };
        Some(message)
    };

    TestsRunFinished {
        dir: dir.to_path_buf(),
        only,
        results: Vec::new(),
        tested_fingerprints: BTreeMap::new(),
        tested_protocol_fingerprint,
        error,
        log,
        succeeded,
    }
}

/// One `<testcase>` parsed from `arc test --junit`.
#[derive(Clone, Debug, PartialEq)]
struct JunitCase {
    name: String,
    seconds: Option<f64>,
    failure_risk: Option<String>,
    failure_what: Option<String>,
}

/// Parse the JUnit XML emitted by `arc test --junit`.
///
/// Handles both self-closing `<testcase .../>` (passed) and
/// `<testcase ...><failure message="risk: ...">...</failure></testcase>`
/// (failed), unescaping all XML entities and character references in both
/// attribute values and element bodies.
fn parse_junit_xml(xml: &str) -> Result<Vec<JunitCase>, String> {
    let mut cases = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<testcase") {
        rest = &rest[start + "<testcase".len()..];
        // Ensure we matched `<testcase` as a tag name, not `<testcases`.
        if rest
            .chars()
            .next()
            .is_some_and(|c| !c.is_ascii_whitespace() && c != '/' && c != '>')
        {
            continue;
        }
        let (attrs_raw, self_closing, after_open) = split_opening_tag(rest)
            .ok_or_else(|| "unterminated <testcase> tag in JUnit XML".to_string())?;
        let attrs = parse_xml_attrs(attrs_raw)?;
        let name = attrs
            .get("name")
            .cloned()
            .ok_or_else(|| "<testcase> missing name attribute".to_string())?;
        let seconds = attrs.get("time").and_then(|t| t.parse::<f64>().ok());

        if self_closing {
            cases.push(JunitCase {
                name,
                seconds,
                failure_risk: None,
                failure_what: None,
            });
            rest = after_open;
            continue;
        }

        let end_tag = "</testcase>";
        let close_pos = after_open
            .find(end_tag)
            .ok_or_else(|| "missing </testcase> closing tag in JUnit XML".to_string())?;
        let body = &after_open[..close_pos];
        rest = &after_open[close_pos + end_tag.len()..];

        let (failure_risk, failure_what) = parse_failure_element(body)?;
        cases.push(JunitCase {
            name,
            seconds,
            failure_risk,
            failure_what,
        });
    }
    Ok(cases)
}

/// Parse an optional `<failure message="...">...</failure>` inside a `<testcase>` body.
fn parse_failure_element(body: &str) -> Result<(Option<String>, Option<String>), String> {
    let Some(start) = body.find("<failure") else {
        return Ok((None, None));
    };
    let after = &body[start + "<failure".len()..];
    let (attrs_raw, self_closing, after_open) = split_opening_tag(after)
        .ok_or_else(|| "unterminated <failure> tag in JUnit XML".to_string())?;
    let attrs = parse_xml_attrs(attrs_raw)?;
    let risk = attrs
        .get("message")
        .map(|msg| msg.strip_prefix("risk: ").unwrap_or(msg).to_string());
    let what = if self_closing {
        String::new()
    } else {
        let close = after_open
            .find("</failure>")
            .ok_or_else(|| "missing </failure> closing tag in JUnit XML".to_string())?;
        unescape_xml(&after_open[..close])
    };
    Ok((risk, Some(what)))
}

/// Split the remainder of an opening tag (after `<tagname`) into `(attrs, self_closing, rest)`,
/// respecting quoted attribute values that may contain `>` or `/`.
fn split_opening_tag(input: &str) -> Option<(&str, bool, &str)> {
    let bytes = input.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
            }
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'>' => {
                    let before = &input[..i];
                    let trimmed = before.trim_end();
                    if let Some(attrs) = trimmed.strip_suffix('/') {
                        return Some((attrs, true, &input[i + 1..]));
                    }
                    return Some((before, false, &input[i + 1..]));
                }
                _ => {}
            },
        }
        i += 1;
    }
    None
}

/// Parse XML attributes (`key="value"` or `key='value'`) into a map with unescaped values.
fn parse_xml_attrs(mut raw: &str) -> Result<BTreeMap<String, String>, String> {
    let mut attrs = BTreeMap::new();
    loop {
        raw = raw.trim_start();
        if raw.is_empty() {
            break;
        }
        let eq = raw
            .find('=')
            .ok_or_else(|| format!("malformed XML attribute near `{raw}`"))?;
        let key = raw[..eq].trim();
        raw = raw[eq + 1..].trim_start();
        let quote = raw
            .chars()
            .next()
            .filter(|c| *c == '"' || *c == '\'')
            .ok_or_else(|| format!("expected quoted XML attribute value for `{key}`"))?;
        raw = &raw[quote.len_utf8()..];
        let end = raw
            .find(quote)
            .ok_or_else(|| format!("unterminated XML attribute value for `{key}`"))?;
        let val = unescape_xml(&raw[..end]);
        attrs.insert(key.to_string(), val);
        raw = &raw[end + quote.len_utf8()..];
    }
    Ok(attrs)
}

/// Unescape XML predefined entities and numeric character references (`&#10;`, `&#x0A;`).
fn unescape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp + 1..];
        let Some(semi) = rest.find(';') else {
            out.push('&');
            continue;
        };
        let entity = &rest[..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                u32::from_str_radix(&entity[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            _ if entity.starts_with('#') => {
                entity[1..].parse::<u32>().ok().and_then(char::from_u32)
            }
            _ => None,
        };
        if let Some(ch) = decoded {
            out.push(ch);
            rest = &rest[semi + 1..];
        } else {
            out.push('&');
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_junit_passed_and_failed_cases_with_escaped_entities() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<testsuites>
  <testsuite name="a&amp;b" tests="2" failures="1" time="1.750">
    <testcase classname="a&amp;b" name="clean_run" time="1.250"/>
    <testcase classname="a&amp;b" name="say &quot;hi&quot; &lt;now&gt;" time="0.500">
      <failure message="risk: r &amp; &lt;s&gt;&#10;line2">it&apos;s &quot;bad&quot; &amp; &lt;worse&gt;
  row 1 | null</failure>
    </testcase>
  </testsuite>
</testsuites>
"#;
        let cases = parse_junit_xml(xml).expect("JUnit parses");
        assert_eq!(cases.len(), 2);
        assert_eq!(cases[0].name, "clean_run");
        assert_eq!(cases[0].seconds, Some(1.25));
        assert_eq!(cases[0].failure_risk, None);
        assert_eq!(cases[0].failure_what, None);

        assert_eq!(cases[1].name, "say \"hi\" <now>");
        assert_eq!(cases[1].seconds, Some(0.5));
        assert_eq!(cases[1].failure_risk.as_deref(), Some("r & <s>\nline2"));
        assert_eq!(
            cases[1].failure_what.as_deref(),
            Some("it's \"bad\" & <worse>\n  row 1 | null")
        );
    }

    #[test]
    fn reads_declared_tests_and_normalises_multiline_risk() {
        let tmp = tempfile::tempdir().expect("tempdir");
        assert_eq!(read_declared_tests(tmp.path()), DeclaredTests::Missing);

        std::fs::write(
            tmp.path().join(TESTS_FILENAME),
            r#"
- name: happy_path
  risk: >
    Published totals drop negative rows
    without warning.
  fixtures:
    load: fixtures/orders.csv
- name: catches_null_id
  risk: Null IDs slip into the final table
  expect:
    fails_with: null_id
"#,
        )
        .expect("write tests.yaml");

        let DeclaredTests::Loaded(tests) = read_declared_tests(tmp.path()) else {
            panic!("expected Loaded tests");
        };
        assert_eq!(tests.len(), 2);
        assert_eq!(tests[0].name, "happy_path");
        assert_eq!(
            tests[0].risk,
            "Published totals drop negative rows without warning."
        );
        assert_eq!(tests[1].name, "catches_null_id");
        assert_eq!(tests[1].risk, "Null IDs slip into the final table");
    }

    fn fingerprints_of(state: &ProtocolTestsState) -> BTreeMap<String, u64> {
        state
            .declared
            .list()
            .iter()
            .map(|t| (t.name.clone(), t.fingerprint))
            .collect()
    }

    #[test]
    fn editing_a_tests_definition_invalidates_only_that_tests_result() {
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            tmp.path().join(TESTS_FILENAME),
            "- name: a\n  risk: risk a\n  checks:\n    - SELECT 1 WHERE 1 = 0\n\
             - name: b\n  risk: risk b\n  checks:\n    - SELECT 1 WHERE 1 = 0\n",
        )
        .expect("write");

        let mut state = ProtocolTestsState::default();
        state.sync_dir(Some(tmp.path()));
        let tested_fingerprints = fingerprints_of(&state);
        let tested_protocol_fingerprint = state.protocol_fingerprint;
        state.apply_finished(TestsRunFinished {
            dir: tmp.path().to_path_buf(),
            only: None,
            results: vec![
                TestCaseResult {
                    name: "a".to_string(),
                    risk: "risk a".to_string(),
                    outcome: TestOutcome::Passed,
                    seconds: Some(0.1),
                },
                TestCaseResult {
                    name: "b".to_string(),
                    risk: "risk b".to_string(),
                    outcome: TestOutcome::Passed,
                    seconds: Some(0.1),
                },
            ],
            tested_fingerprints,
            tested_protocol_fingerprint,
            error: None,
            log: String::new(),
            succeeded: true,
        });
        assert_eq!(state.counts(), (2, 0, 0));

        // Change only `b`'s check SQL and reload.
        std::fs::write(
            tmp.path().join(TESTS_FILENAME),
            "- name: a\n  risk: risk a\n  checks:\n    - SELECT 1 WHERE 1 = 0\n\
             - name: b\n  risk: risk b\n  checks:\n    - SELECT 1 WHERE 1 = 1\n",
        )
        .expect("rewrite");
        state.reload_file();

        assert_eq!(state.counts(), (1, 0, 1));
        let rows = state.rows();
        assert_eq!(rows[0].outcome, TestOutcome::Passed);
        assert_eq!(rows[1].outcome, TestOutcome::NotRun);
    }

    #[test]
    fn editing_step_sql_invalidates_all_cached_test_results() {
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(tmp.path().join("models")).expect("models");
        std::fs::write(
            tmp.path().join(arc::spec::MANIFEST_FILENAME),
            "name: p\nengine: duckdb\nsteps:\n  - name: s\n    sql: models/s.sql\n",
        )
        .expect("manifest");
        std::fs::write(tmp.path().join("models/s.sql"), "SELECT 1 AS n;\n").expect("sql");
        std::fs::write(
            tmp.path().join(TESTS_FILENAME),
            "- name: a\n  risk: risk a\n  checks:\n    - SELECT 1 WHERE 1 = 0\n",
        )
        .expect("tests");

        let mut state = ProtocolTestsState::default();
        state.sync_dir(Some(tmp.path()));
        let tested_fingerprints = fingerprints_of(&state);
        let tested_protocol_fingerprint = state.protocol_fingerprint;
        state.apply_finished(TestsRunFinished {
            dir: tmp.path().to_path_buf(),
            only: None,
            results: vec![TestCaseResult {
                name: "a".to_string(),
                risk: "risk a".to_string(),
                outcome: TestOutcome::Passed,
                seconds: Some(0.1),
            }],
            tested_fingerprints,
            tested_protocol_fingerprint,
            error: None,
            log: String::new(),
            succeeded: true,
        });
        assert_eq!(state.counts(), (1, 0, 0));

        // Edit step SQL without touching tests.yaml: cached pass must return to NotRun.
        std::fs::write(tmp.path().join("models/s.sql"), "SELECT -1 AS n;\n").expect("rewrite sql");
        state.sync_dir(Some(tmp.path()));
        assert_eq!(state.counts(), (0, 0, 1));
        assert_eq!(state.rows()[0].outcome, TestOutcome::NotRun);
    }

    #[test]
    fn writing_db_and_operator_outputs_does_not_invalidate_cached_test_results() {
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(tmp.path().join("models")).expect("models");
        std::fs::create_dir_all(tmp.path().join("build")).expect("build");
        std::fs::create_dir_all(tmp.path().join("exports")).expect("exports");
        std::fs::write(tmp.path().join("build/x.duckdb"), b"initial-db").expect("db");
        std::fs::write(tmp.path().join("exports/out.parquet"), b"initial-out").expect("out");
        std::fs::write(
            tmp.path().join(arc::spec::MANIFEST_FILENAME),
            "name: p\nengine: duckdb\ndb: build/x.duckdb\nsteps:\n  - name: s\n    sql: models/s.sql\n  - name: export\n    op: parquet_export@1\n    with:\n      input: s\n      out: exports/out.parquet\n",
        )
        .expect("manifest");
        std::fs::write(tmp.path().join("models/s.sql"), "SELECT 1 AS n;\n").expect("sql");
        std::fs::write(
            tmp.path().join(TESTS_FILENAME),
            "- name: a\n  risk: risk a\n  checks:\n    - SELECT 1 WHERE 1 = 0\n",
        )
        .expect("tests");

        let mut state = ProtocolTestsState::default();
        state.sync_dir(Some(tmp.path()));
        let tested_fingerprints = fingerprints_of(&state);
        let tested_protocol_fingerprint = state.protocol_fingerprint;
        state.apply_finished(TestsRunFinished {
            dir: tmp.path().to_path_buf(),
            only: None,
            results: vec![TestCaseResult {
                name: "a".to_string(),
                risk: "risk a".to_string(),
                outcome: TestOutcome::Passed,
                seconds: Some(0.1),
            }],
            tested_fingerprints,
            tested_protocol_fingerprint,
            error: None,
            log: String::new(),
            succeeded: true,
        });
        assert_eq!(state.counts(), (1, 0, 0));

        // Simulate an ordinary Run rewriting `db:` and an operator output file.
        std::fs::write(tmp.path().join("build/x.duckdb"), b"updated-db-bytes").expect("rewrite db");
        std::fs::write(tmp.path().join("exports/out.parquet"), b"updated-out-bytes")
            .expect("rewrite out");
        state.sync_dir(Some(tmp.path()));
        assert_eq!(
            state.counts(),
            (1, 0, 0),
            "rewriting db: or operator outputs must not invalidate cached test results"
        );
        assert_eq!(state.rows()[0].outcome, TestOutcome::Passed);
    }

    #[test]
    fn editing_source_data_file_invalidates_cached_test_results() {
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(tmp.path().join("models")).expect("models");
        std::fs::create_dir_all(tmp.path().join("data")).expect("data");
        std::fs::write(tmp.path().join("data/orders.csv"), "id,amount\n1,10\n").expect("csv");
        std::fs::write(
            tmp.path().join(arc::spec::MANIFEST_FILENAME),
            "name: p\nengine: duckdb\nsteps:\n  - name: s\n    sql: models/s.sql\n",
        )
        .expect("manifest");
        std::fs::write(
            tmp.path().join("models/s.sql"),
            "CREATE OR REPLACE TABLE orders AS SELECT * FROM read_csv_auto('data/orders.csv');\n",
        )
        .expect("sql");
        std::fs::write(
            tmp.path().join(TESTS_FILENAME),
            "- name: a\n  risk: risk a\n  checks:\n    - SELECT 1 FROM orders WHERE amount < 0\n",
        )
        .expect("tests");

        let mut state = ProtocolTestsState::default();
        state.sync_dir(Some(tmp.path()));
        let tested_fingerprints = fingerprints_of(&state);
        let tested_protocol_fingerprint = state.protocol_fingerprint;
        state.apply_finished(TestsRunFinished {
            dir: tmp.path().to_path_buf(),
            only: None,
            results: vec![TestCaseResult {
                name: "a".to_string(),
                risk: "risk a".to_string(),
                outcome: TestOutcome::Passed,
                seconds: Some(0.1),
            }],
            tested_fingerprints,
            tested_protocol_fingerprint,
            error: None,
            log: String::new(),
            succeeded: true,
        });
        assert_eq!(state.counts(), (1, 0, 0));

        // Rewrite `data/orders.csv`: cached pass must return to NotRun.
        std::fs::write(tmp.path().join("data/orders.csv"), "id,amount\n1,-5\n").expect("rewrite");
        state.sync_dir(Some(tmp.path()));
        assert_eq!(state.counts(), (0, 0, 1));
        assert_eq!(state.rows()[0].outcome, TestOutcome::NotRun);
    }

    #[test]
    fn relative_and_database_source_files_invalidate_cached_test_results() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = root.path().join("proto");
        let external_db = root.path().join("warehouse.duckdb");
        std::fs::create_dir_all(dir.join("inputs")).expect("inputs");
        std::fs::write(dir.join("inputs/rel.csv"), "id\n1\n").expect("rel csv");
        std::fs::write(&external_db, b"v1-db-bytes").expect("external db");
        std::fs::write(
            dir.join(arc::spec::MANIFEST_FILENAME),
            "name: p\nengine: duckdb\nsteps: []\n",
        )
        .expect("manifest");
        std::fs::write(
            dir.join(".sources.json"),
            format!(
                r#"{{"dir":".","tables":[{{"name":"rel","file":"inputs/rel.csv","part":null,"schema":null,"reader":"csv"}},{{"name":"ext","file":{},"part":"t","schema":"main","reader":"duckdb_table"}}],"skipped":[]}}"#,
                serde_json::to_string(&external_db).expect("json path")
            ),
        )
        .expect("sources.json");
        assert_eq!(
            crate::own_files::source_files(&dir).map(|v| v.len()),
            Some(2),
            "test fixture .sources.json must parse both source files"
        );
        std::fs::write(
            dir.join(TESTS_FILENAME),
            "- name: a\n  risk: risk a\n  checks:\n    - SELECT 1 WHERE 1 = 0\n",
        )
        .expect("tests");

        let mut state = ProtocolTestsState::default();
        state.sync_dir(Some(&dir));
        let mark_passed = |state: &mut ProtocolTestsState| {
            let tested_fingerprints = fingerprints_of(state);
            let tested_protocol_fingerprint = state.protocol_fingerprint;
            state.apply_finished(TestsRunFinished {
                dir: dir.clone(),
                only: None,
                results: vec![TestCaseResult {
                    name: "a".to_string(),
                    risk: "risk a".to_string(),
                    outcome: TestOutcome::Passed,
                    seconds: Some(0.1),
                }],
                tested_fingerprints,
                tested_protocol_fingerprint,
                error: None,
                log: String::new(),
                succeeded: true,
            });
        };

        // Editing the relative source file referenced in .sources.json invalidates the pass.
        mark_passed(&mut state);
        assert_eq!(state.counts(), (1, 0, 0));
        std::fs::write(dir.join("inputs/rel.csv"), "id\n1\n2\n").expect("rewrite rel csv");
        state.sync_dir(Some(&dir));
        assert_eq!(state.counts(), (0, 0, 1));

        // Editing an external .duckdb analyst source file also invalidates the pass.
        mark_passed(&mut state);
        assert_eq!(state.counts(), (1, 0, 0));
        std::fs::write(&external_db, b"v2-db-bytes-changed").expect("rewrite external db");
        state.sync_dir(Some(&dir));
        assert_eq!(state.counts(), (0, 0, 1));
    }

    #[test]
    fn editing_a_test_while_a_run_is_in_flight_shows_not_run_when_old_run_lands() {
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            tmp.path().join(TESTS_FILENAME),
            "- name: a\n  risk: risk a\n  checks:\n    - SELECT 1 WHERE 1 = 0\n\
             - name: b\n  risk: risk b\n  checks:\n    - SELECT 1 WHERE 1 = 0\n",
        )
        .expect("write");

        let mut state = ProtocolTestsState::default();
        state.sync_dir(Some(tmp.path()));
        // Capture fingerprints from when `arc test` started.
        let started_fingerprints = fingerprints_of(&state);
        let started_proto_fp = state.protocol_fingerprint;

        // User edits `b` and saves while `arc test` is still running.
        std::fs::write(
            tmp.path().join(TESTS_FILENAME),
            "- name: a\n  risk: risk a\n  checks:\n    - SELECT 1 WHERE 1 = 0\n\
             - name: b\n  risk: risk b\n  checks:\n    - SELECT 1 WHERE 1 = 1\n",
        )
        .expect("rewrite mid-run");
        state.reload_file();

        // The older `arc test` finishes and reports results from the earlier definitions.
        state.apply_finished(TestsRunFinished {
            dir: tmp.path().to_path_buf(),
            only: None,
            results: vec![
                TestCaseResult {
                    name: "a".to_string(),
                    risk: "risk a".to_string(),
                    outcome: TestOutcome::Passed,
                    seconds: Some(0.1),
                },
                TestCaseResult {
                    name: "b".to_string(),
                    risk: "risk b".to_string(),
                    outcome: TestOutcome::Passed,
                    seconds: Some(0.1),
                },
            ],
            tested_fingerprints: started_fingerprints,
            tested_protocol_fingerprint: started_proto_fp,
            error: None,
            log: String::new(),
            succeeded: true,
        });

        assert_eq!(state.counts(), (1, 0, 1));
        let rows = state.rows();
        assert_eq!(rows[0].outcome, TestOutcome::Passed);
        assert_eq!(rows[1].outcome, TestOutcome::NotRun);
    }

    #[test]
    fn managed_edition_requires_parent_folder_grant_and_full_edition_does_not() {
        let dir = Path::new("/tmp/outside/my_protocol");
        assert_eq!(
            parent_grant_refusal_for(Edition::Full, dir, |_| true),
            None,
            "full edition never refuses on sandbox parent grant"
        );
        assert_eq!(
            parent_grant_refusal_for(Edition::Managed, dir, |_| false),
            None,
            "managed edition allows Protocols whose parent folder is granted"
        );
        let refused = parent_grant_refusal_for(Edition::Managed, dir, |_| true)
            .expect("managed edition must refuse when parent folder lacks a grant");
        assert!(refused.contains("/tmp/outside"), "{refused}");
        assert!(refused.contains("Protocols folder"), "{refused}");
    }

    #[test]
    fn invalid_tests_yaml_reports_invalid_state() {
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::write(tmp.path().join(TESTS_FILENAME), "not: a: valid: [yaml").expect("write");
        assert!(matches!(
            read_declared_tests(tmp.path()),
            DeclaredTests::Invalid(_)
        ));

        std::fs::write(tmp.path().join(TESTS_FILENAME), "name: not_a_list\n").expect("write");
        assert!(matches!(
            read_declared_tests(tmp.path()),
            DeclaredTests::Invalid(_)
        ));
    }

    #[test]
    fn state_merges_single_test_rerun_without_discarding_other_results() {
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            tmp.path().join(TESTS_FILENAME),
            "- name: a\n  risk: risk a\n- name: b\n  risk: risk b\n",
        )
        .expect("write");

        let mut state = ProtocolTestsState::default();
        state.sync_dir(Some(tmp.path()));
        assert_eq!(state.counts(), (0, 0, 2));
        let tested_fingerprints = fingerprints_of(&state);
        let tested_protocol_fingerprint = state.protocol_fingerprint;

        state.apply_finished(TestsRunFinished {
            dir: tmp.path().to_path_buf(),
            only: None,
            results: vec![
                TestCaseResult {
                    name: "a".to_string(),
                    risk: "risk a".to_string(),
                    outcome: TestOutcome::Passed,
                    seconds: Some(0.2),
                },
                TestCaseResult {
                    name: "b".to_string(),
                    risk: "risk b".to_string(),
                    outcome: TestOutcome::Failed {
                        what: "check 1 returned 2 rows".to_string(),
                    },
                    seconds: Some(0.3),
                },
            ],
            tested_fingerprints: tested_fingerprints.clone(),
            tested_protocol_fingerprint,
            error: None,
            log: String::new(),
            succeeded: false,
        });
        assert_eq!(state.counts(), (1, 1, 0));

        // Re-running only `b` updates `b` while preserving `a`'s pass result.
        state.apply_finished(TestsRunFinished {
            dir: tmp.path().to_path_buf(),
            only: Some("b".to_string()),
            results: vec![TestCaseResult {
                name: "b".to_string(),
                risk: "risk b".to_string(),
                outcome: TestOutcome::Passed,
                seconds: Some(0.15),
            }],
            tested_fingerprints,
            tested_protocol_fingerprint,
            error: None,
            log: String::new(),
            succeeded: true,
        });
        assert_eq!(state.counts(), (2, 0, 0));
    }
}
