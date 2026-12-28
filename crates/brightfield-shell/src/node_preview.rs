//! **A node no run has reached is run on its own, as a preview.** What such a
//! run does is decided here: a plain run of the Protocol in its own folder,
//! or, when the run would fetch a source over the network, a **sample**: the
//! Protocol copied to a scratch folder, the first [`SAMPLE_ROWS`] rows of each
//! such source written where its fetch would write the whole of it, the fetch
//! steps taken out of the copy's manifest, and the copy run. The Protocol's
//! own folder gets no fetched file and no run record from a sample.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use crate::run::Runner;
use crate::starts::is_fetch_op;

/// How many rows of a fetched source a sample reads.
pub const SAMPLE_ROWS: u64 = 1_000;

/// What the pane says while a preview runs; `{label}` is the node's.
pub const RUNNING_PREVIEW: &str = "Running the Protocol to show {label}\u{2026}";

/// What the grid of a sampled node says; `{source}` names what was sampled.
pub const SAMPLE_NOTE: &str = "A sample: the first 1,000 rows of {source}.";

/// The control that runs the whole Protocol in place of a sample.
pub const RUN_IN_FULL: &str = "Run in full";

/// What the pane says of a fetched source that is not rows a sample can read;
/// `{source}` names it.
pub const NOT_SAMPLEABLE: &str =
    "{source} is not rows Brightfield can sample; a full run fetches it.";

/// The arc operators that read over the network: those arc's operator
/// catalogue marks as ingress (`Operator::ingress` in arc, at the revision
/// `Cargo.toml` pins). That mark is private to arc, so the names are kept
/// here. At that revision they are the operators arc describes a web source
/// key for (`arc::spec::OperatorRoles::sources`), which
/// `the_network_operators_are_those_arc_names_a_web_source_for` holds this
/// list to, so a bump of arc that adds one fails that test until it is added.
pub const NETWORK_OPS: &[&str] = &[
    "http_fetch",
    "opendal_fetch",
    "opendal_list",
    "html_link_discover",
    "dlt",
    "lake_descriptor",
    "reconcile",
];

/// The `with:` keys a network operator's address is read from, in the order
/// they are tried: `url` (`http_fetch`, `html_link_discover`), `from`
/// (`opendal_fetch`, `opendal_list`), `service` (`reconcile`) and `catalog`
/// (`lake_descriptor`). A `dlt` step's address is nested, and it is called by
/// its step's name.
const ADDRESS_KEYS: [&str; 4] = ["url", "from", "service", "catalog"];

/// The operators of [`NETWORK_OPS`] that a run in the Protocol's folder reads
/// over the network again, whatever is on disk: arc runs a store's listing on
/// every run (`Operator::always_runs` in arc, at the pinned revision), so the
/// file one wrote last time does not stand in for it
/// (`a_store_listing_whose_file_is_on_disk_is_still_not_run`). arc runs a
/// `lake_descriptor` on every run too, but a preview in the Protocol's folder
/// leaves that step out as one that publishes a file, so there its file on
/// disk does stand in
/// (`a_lake_descriptor_whose_file_is_on_disk_runs_in_the_folder`). A preview
/// in a scratch copy would run the step, so a node that needs one is not run
/// in a copy (`a_node_on_a_lake_descriptor_is_not_run_in_a_copy`).
const READS_EVERY_RUN: &[&str] = &["opendal_list"];

/// Whether the `op:` reference `op` (`name` or `name@<version>`) names an
/// operator that reads over the network ([`NETWORK_OPS`]).
#[must_use]
pub fn is_network_op(op: &str) -> bool {
    let name = op.split_once('@').map_or(op, |(name, _)| name);
    NETWORK_OPS.contains(&name)
}

/// The file endings of the rows a sample can read, each with the DuckDB reader
/// that reads it.
const SAMPLEABLE: &[(&str, &str)] = &[
    ("csv", "read_csv_auto"),
    ("tsv", "read_csv_auto"),
    ("parquet", "read_parquet"),
    ("json", "read_json_auto"),
    ("ndjson", "read_json_auto"),
];

/// How a node no run has reached is run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewPlan {
    /// The Protocol runs in its own folder, as it does when a fetch's file is
    /// on disk (`a_fetch_whose_file_is_on_disk_runs_in_the_folder`) and does
    /// not when a store's listing is
    /// (`a_store_listing_whose_file_is_on_disk_is_still_not_run`).
    Run,
    /// The Protocol runs in a scratch copy with these URLs read as samples.
    Sample { fetches: Vec<String> },
    /// The node needs no source read over the network, but the Protocol has
    /// steps that would read one in full, steps arc generated that write a
    /// file, or a block or `wait:` step the node does not need (which the
    /// pinned arc reads but does not execute yet). It runs in a scratch copy
    /// without them, so its rows are whole, no network fetch runs, and no file
    /// is written for the analyst
    /// (`preview_plan_for_an_inner_step_checks_its_enclosing_blocks_server_condition`).
    Isolated,
    /// A source the node needs is read over the network in a way a sample
    /// cannot read, so only a full run shows the node. `source` is its URL,
    /// or its step's name when it names no URL.
    CannotSample { source: String },
    /// A step the node stands on reaches a server connection whose tables have
    /// not landed in the Protocol's database, so only a full run shows it.
    ReadsServer { connection: String },
}

/// **What a node stands on**: the steps that make it and everything upstream
/// of it, and the files among its ancestors, read off the Protocol's graph.
/// A step it does not stand on is no reason to sample, and is left out of a
/// sample's copy.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Upstream {
    steps: BTreeSet<String>,
    files: BTreeSet<String>,
}

/// `path` without a leading `./`, as a manifest and the graph may each spell
/// one file.
fn plain(path: &str) -> &str {
    path.trim_start_matches("./")
}

impl Upstream {
    /// The node stands on `steps` and on the files `files` name.
    pub fn new(
        steps: impl IntoIterator<Item = String>,
        files: impl IntoIterator<Item = String>,
    ) -> Self {
        Self {
            steps: steps.into_iter().collect(),
            files: files.into_iter().map(|f| plain(&f).to_string()).collect(),
        }
    }

    /// Whether the node needs the step `step`, which writes `out`. Knowing
    /// nothing of the node, it needs every step.
    pub(crate) fn needs(&self, step: &str, out: Option<&str>) -> bool {
        if self.steps.is_empty() && self.files.is_empty() {
            return true;
        }
        self.steps.contains(step) || out.is_some_and(|out| self.files.contains(plain(out)))
    }

    /// `self` widened to include any enclosing block whose inner step is needed
    /// (along with its sibling inner steps, which travel with the block) and,
    /// when `reading` is provided, steps that produce assets read by a needed
    /// block's condition, list, or kept siblings.
    pub(crate) fn with_enclosing_blocks(
        &self,
        dir: &Path,
        manifest: &arc::spec::Manifest,
        reading: Option<&arc::spec::ProtocolReading>,
    ) -> Self {
        if self.steps.is_empty() && self.files.is_empty() {
            return self.clone();
        }
        let mut widened = self.clone();
        let add_block = |widened: &mut Self, block: &arc::spec::Step| -> bool {
            let mut changed = widened.steps.insert(block.name.clone());
            for child in block.steps.as_deref().unwrap_or(&[]) {
                changed |= widened.steps.insert(child.name.clone());
            }
            changed
        };
        for block in manifest.blocks() {
            let inner_needed =
                widened.steps.contains(&block.name)
                    || block.steps.as_deref().unwrap_or(&[]).iter().any(|child| {
                        widened.needs(&child.name, file_written(dir, child).as_deref())
                    });
            if inner_needed {
                add_block(&mut widened, block);
            }
        }
        if let Some(reading) = reading {
            loop {
                let mut added = false;
                let needed_reads: BTreeSet<&str> = reading
                    .steps
                    .iter()
                    .filter(|s| {
                        s.kind != arc::spec::StepKind::Hook && widened.steps.contains(&s.name)
                    })
                    .flat_map(|s| s.reads.iter().chain(&s.changes).map(String::as_str))
                    .collect();
                for s in &reading.steps {
                    if s.kind == arc::spec::StepKind::Hook || widened.steps.contains(&s.name) {
                        continue;
                    }
                    if s.creates
                        .iter()
                        .chain(&s.changes)
                        .any(|asset| needed_reads.contains(asset.as_str()))
                    {
                        widened.steps.insert(s.name.clone());
                        if let Some(block) = manifest.block_of(&s.name) {
                            add_block(&mut widened, block);
                        }
                        added = true;
                    }
                }
                if !added {
                    break;
                }
            }
        }
        widened
    }
}

/// A step of a manifest that a run would read over the network for: one whose
/// file is not on disk, or one arc runs on each run ([`READS_EVERY_RUN`]).
struct NetworkStep {
    /// Its step name.
    name: String,
    /// What a pane calls its source: its URL, or its name.
    source: String,
    /// Where it writes, when its `with:` says.
    out: Option<String>,
    /// Whether a sample can read it: an `http_fetch` of rows to a file outside a block.
    sampleable: bool,
}

/// The file a step writes, by its `with:`: `out`, or `to` as `opendal_fetch`
/// names it.
pub(crate) fn written_by(step: &arc::spec::Step) -> Option<String> {
    let with = step.with.as_ref()?;
    with.get("out")
        .or_else(|| with.get("to"))
        .and_then(serde_yaml::Value::as_str)
        .map(str::to_string)
}

/// Where the step `step` of the Protocol in `dir` writes a file, when it is
/// one arc generated that does ([`crate::generated::is_sink_model`]): `None`
/// for another step, and an inner `None` for a destination that is an
/// expression.
fn exported_by(dir: &Path, step: &arc::spec::Step) -> Option<Option<String>> {
    use brightfield_engine::extensions::{statement_kinds, StatementKind};
    let model = std::fs::read_to_string(dir.join(step.sql.as_deref()?)).ok()?;
    if !model.starts_with(crate::generated::HEADER) || !crate::generated::is_sink_model(&model) {
        return None;
    }
    statement_kinds(&model)
        .into_iter()
        .find_map(|kind| match kind {
            StatementKind::CopyTo(to) => Some(to),
            _ => None,
        })
}

/// The file the step `step` of the Protocol in `dir` writes: what its `with:`
/// names ([`written_by`]), or where the SQL arc generated for it copies to.
/// What a sample's copy keeps and what is checked for secrets first both read
/// it, so the copy runs no step the check passed over
/// (`an_export_a_sample_runs_for_its_file_is_checked_for_secrets`).
pub(crate) fn file_written(dir: &Path, step: &arc::spec::Step) -> Option<String> {
    written_by(step).or_else(|| exported_by(dir, step).flatten())
}

/// The steps of `manifest`, run in `dir`, that the node standing on `needs`
/// needs and that a run would read over the network for: each whose file is
/// not on disk, and each arc runs on each run ([`READS_EVERY_RUN`]).
fn network_steps(dir: &Path, manifest: &arc::spec::Manifest, needs: &Upstream) -> Vec<NetworkStep> {
    manifest
        .leaves()
        .into_iter()
        .filter_map(|step| {
            let block_needed = manifest
                .block_of(&step.name)
                .is_some_and(|block| needs.needs(&block.name, None));
            if let Some(url) = step.wait.as_ref().and_then(|w| w.r#for.url.as_deref()) {
                if !needs.needs(&step.name, None) && !block_needed {
                    return None;
                }
                return Some(NetworkStep {
                    name: step.name.clone(),
                    source: url.to_string(),
                    out: None,
                    sampleable: false,
                });
            }
            // A nested Protocol that sends rows waits for a full run as a network
            // operator does.
            let nested = step
                .with
                .as_ref()
                .and_then(|with| with.get("protocol"))
                .and_then(serde_yaml::Value::as_str);
            let op = step.op.as_deref().filter(|op| {
                is_network_op(op) || crate::preview_writes::sends_rows(dir, op, nested)
            })?;
            let out = written_by(step);
            if !needs.needs(&step.name, out.as_deref()) && !block_needed {
                return None;
            }
            // arc skips a fetch whose file is there, and runs a listing all the same.
            let reads_again = READS_EVERY_RUN.contains(&op.split_once('@').map_or(op, |(n, _)| n));
            if !reads_again && out.as_deref().is_some_and(|out| dir.join(out).exists()) {
                return None;
            }
            let url = step
                .with
                .as_ref()
                .and_then(|with| ADDRESS_KEYS.iter().find_map(|key| with.get(*key)))
                .and_then(serde_yaml::Value::as_str)
                .map(str::to_string);
            // A fetch inside a block (list, condition or retry) is never sampled over
            // the network: only a full run evaluates the block and fetches its sources.
            let in_block = manifest.block_of(&step.name).is_some();
            let sampleable = !in_block
                && is_fetch_op(op)
                && out.is_some()
                && url.as_deref().and_then(reader_of).is_some();
            Some(NetworkStep {
                name: step.name.clone(),
                source: url.unwrap_or_else(|| step.name.clone()),
                out,
                sampleable,
            })
        })
        .collect()
}

/// **How to run the Protocol in `dir`, whose manifest is `manifest`, to show
/// a node no run has reached that stands on `needs`**: decided from the steps
/// it needs that reach a server database or that a run would read over the
/// network for, a file not on disk or a step arc runs on each run. A server
/// step whose tables have not landed in the Protocol's
/// database returns [`PreviewPlan::ReadsServer`] instead of running as a
/// preview (`the_pane_names_the_database_and_says_to_click_run`). An
/// `http_fetch` whose URL ends, query string ignored, in a form of rows is
/// sampled; any other such step can only be run in full. A Protocol with such
/// steps the node does not need runs without them, in a copy, and so does one
/// with a step arc generated that writes a file: only the analyst's Run writes
/// it (`a_protocol_with_an_export_previews_its_other_tables_without_writing_it`),
/// or one holding a block or `wait:` step the node does not need
/// (`preview_plan_for_an_inner_step_checks_its_enclosing_blocks_server_condition`).
#[must_use]
pub fn preview_plan(dir: &Path, manifest: &arc::spec::Manifest, needs: &Upstream) -> PreviewPlan {
    let has_server = crate::preview_connections::has_server_connection(manifest);
    let reading = if has_server || manifest.blocks().next().is_some() {
        Some(
            arc::spec::read_protocol(
                dir,
                &arc::spec::ReadOptions {
                    duckdb: crate::run::reading_duckdb(),
                },
            )
            .unwrap_or_else(|_| arc::spec::ProtocolReading {
                name: manifest.name.clone(),
                steps: Vec::new(),
                assets: Vec::new(),
                warnings: Vec::new(),
                connections: Vec::new(),
            }),
        )
    } else {
        None
    };
    let widened = needs.with_enclosing_blocks(dir, manifest, reading.as_ref());
    let needs = &widened;

    let mut landed_server: Option<String> = None;
    if has_server {
        let reading = reading.as_ref().expect("reading loaded for server check");
        let landed = arc::spec::protocol_db_path(dir)
            .ok()
            .and_then(|db| crate::preview_connections::landed_relations(&db).ok())
            .unwrap_or_default();
        for step in manifest.in_run_order() {
            let block_needed = manifest
                .block_of(&step.name)
                .is_some_and(|block| needs.needs(&block.name, None));
            if !needs.needs(&step.name, file_written(dir, step).as_deref()) && !block_needed {
                continue;
            }
            let sql = crate::preview_connections::step_sql_text(dir, step);
            let Some(connection) =
                crate::preview_connections::server_reached(manifest, reading, step, sql.as_deref())
            else {
                continue;
            };
            let creates: &[String] = reading
                .steps
                .iter()
                .find(|s| s.name == step.name && s.kind != arc::spec::StepKind::Hook)
                .map_or(&[], |s| s.creates.as_slice());
            let all_landed = !creates.is_empty()
                && creates
                    .iter()
                    .all(|table| crate::preview_connections::is_landed(&landed, table));
            if !all_landed {
                return PreviewPlan::ReadsServer { connection };
            }
            if landed_server.is_none() {
                landed_server = Some(connection);
            }
        }
    }

    let mut fetches = Vec::new();
    for step in network_steps(dir, manifest, needs) {
        if !step.sampleable {
            return PreviewPlan::CannotSample {
                source: step.source,
            };
        }
        fetches.push(step.source);
    }
    // A Protocol holding a block or wait that this node does not need runs in
    // a scratch copy so `sample_run` drops the unneeded block/wait instead of
    // handing it to `arc run`, which does not execute blocks or waits yet.
    let has_unneeded_block_or_wait = manifest
        .in_run_order()
        .into_iter()
        .any(|step| (step.is_block() || step.wait.is_some()) && !needs.needs(&step.name, None));
    let plan = if !fetches.is_empty() {
        PreviewPlan::Sample { fetches }
    } else if !has_unneeded_block_or_wait
        && network_steps(dir, manifest, &Upstream::default()).is_empty()
        && !manifest
            .leaves()
            .into_iter()
            .any(|step| exported_by(dir, step).is_some())
    {
        PreviewPlan::Run
    } else {
        PreviewPlan::Isolated
    };
    // A scratch copy keeps a lake descriptor step the node needs, and arc runs
    // it there: the copy leaves `build/` behind and has no file of the step's
    // to stand in. So a node that needs one is not run in a copy.
    if let (Some(source), PreviewPlan::Sample { .. } | PreviewPlan::Isolated) =
        (needed_descriptor(manifest, needs), &plan)
    {
        return PreviewPlan::CannotSample { source };
    }
    // A scratch copy starts with an empty database, so a node depending on
    // rows already landed by a server step cannot run inside a scratch copy.
    if let (Some(connection), PreviewPlan::Sample { .. } | PreviewPlan::Isolated) =
        (landed_server, &plan)
    {
        return PreviewPlan::ReadsServer { connection };
    }
    plan
}

/// The catalogue of the first `lake_descriptor` step of `manifest` the node
/// standing on `needs` needs, or the step's name for a step with no catalogue.
fn needed_descriptor(manifest: &arc::spec::Manifest, needs: &Upstream) -> Option<String> {
    manifest.leaves().into_iter().find_map(|step| {
        let op = step.op.as_deref()?;
        let block_needed = manifest
            .block_of(&step.name)
            .is_some_and(|block| needs.needs(&block.name, None));
        if op.split_once('@').map_or(op, |(name, _)| name) != "lake_descriptor"
            || (!needs.needs(&step.name, written_by(step).as_deref()) && !block_needed)
        {
            return None;
        }
        let catalog = step
            .with
            .as_ref()
            .and_then(|with| with.get("catalog"))
            .and_then(serde_yaml::Value::as_str);
        Some(catalog.map_or_else(|| step.name.clone(), str::to_string))
    })
}

/// The path of `url`, its query string and fragment taken off.
fn url_path(url: &str) -> &str {
    let end = url.find(['?', '#']).unwrap_or(url.len());
    &url[..end]
}

/// The DuckDB reader for the rows at `url`, by its file ending; `None` when
/// they are not rows a sample can read.
fn reader_of(url: &str) -> Option<&'static str> {
    let (_, ending) = url_path(url).rsplit_once('.')?;
    let ending = ending.to_ascii_lowercase();
    SAMPLEABLE
        .iter()
        .find(|(known, _)| *known == ending)
        .map(|(_, reader)| *reader)
}

/// What a pane calls the source at `url`: the last part of its path, or the
/// URL when its path has none.
#[must_use]
pub fn source_name(url: &str) -> String {
    let path = url_path(url);
    let after_host = path
        .split_once("://")
        .map_or(path, |(_, rest)| rest)
        .split_once('/')
        .map(|(_, path)| path.trim_end_matches('/'));
    after_host
        .and_then(|path| path.rsplit('/').next())
        .filter(|name| !name.is_empty())
        .map_or_else(|| url.to_string(), str::to_string)
}

/// [`SAMPLE_NOTE`] for the sources at `urls`.
#[must_use]
pub fn sample_note(urls: &[String]) -> String {
    let names: Vec<String> = urls.iter().map(|url| source_name(url)).collect();
    SAMPLE_NOTE.replace("{source}", &names.join(", "))
}

/// [`NOT_SAMPLEABLE`] for the source at `url`.
#[must_use]
pub fn not_sampleable(url: &str) -> String {
    NOT_SAMPLEABLE.replace("{source}", &source_name(url))
}

/// [`RUNNING_PREVIEW`] for the node labelled `label`.
#[must_use]
pub fn running_preview(label: &str) -> String {
    RUNNING_PREVIEW.replace("{label}", label)
}

/// `text` as a SQL string literal.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// The `COPY` options that write rows to `out` in the form its file ending
/// names, or else in the form of the source at `url`.
fn copy_options(out: &str, url: &str) -> &'static str {
    let ending = |path: &str| {
        path.rsplit_once('.')
            .map(|(_, ending)| ending.to_ascii_lowercase())
    };
    let form = ending(out)
        .filter(|e| SAMPLEABLE.iter().any(|(known, _)| known == e))
        .or_else(|| ending(url_path(url)))
        .unwrap_or_default();
    match form.as_str() {
        "parquet" => "(FORMAT PARQUET)",
        "tsv" => "(FORMAT CSV, HEADER, DELIMITER '\t')",
        "json" => "(FORMAT JSON, ARRAY true)",
        "ndjson" => "(FORMAT JSON)",
        _ => "(FORMAT CSV, HEADER)",
    }
}

/// Write the first [`SAMPLE_ROWS`] rows at `url` to `out`, through DuckDB.
fn write_sample(conn: &duckdb::Connection, url: &str, out: &Path) -> Result<(), String> {
    let reader = reader_of(url).ok_or_else(|| not_sampleable(url))?;
    let out_text = out.to_string_lossy();
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    conn.execute_batch(&format!(
        "COPY (SELECT * FROM {reader}({}) LIMIT {SAMPLE_ROWS}) TO {} {}",
        quoted(url),
        quoted(&out_text),
        copy_options(&out_text, url)
    ))
    .map_err(|e| e.to_string())
}

/// Whether SQL that writes to `to` writes inside the folder it runs in. DuckDB
/// reads a leading `~` as the home folder, and `file:/` and `s3://` as
/// addresses, none of which the path's parts show.
pub(crate) fn writes_inside(to: &str) -> bool {
    !to.contains(':') && !to.starts_with('~') && stays_inside(to)
}

/// Whether the relative path `rel` stays inside the folder it is read
/// against: not absolute, and never climbing above it.
fn stays_inside(rel: &str) -> bool {
    let mut depth = 0_usize;
    for part in Path::new(rel).components() {
        match part {
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::ParentDir => match depth.checked_sub(1) {
                Some(up) => depth = up,
                None => return false,
            },
            Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    true
}

/// The folders at the top of a Protocol a sample's copy leaves out: arc's
/// runs, the window's own copies of rows, and a repository's history.
const NOT_COPIED: &[&str] = &["build", ".git", crate::model_inspector::GRID_DIR];

/// Copy the folder `from` into `to`, leaving out [`NOT_COPIED`] at its top and
/// each path in `skip`. A link is not followed into a folder.
pub(crate) fn copy_folder(
    from: &Path,
    to: &Path,
    skip: &[PathBuf],
    top: bool,
) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        let path = entry.path();
        if (top && NOT_COPIED.iter().any(|left| name == *left)) || skip.contains(&path) {
            continue;
        }
        let kind = std::fs::symlink_metadata(&path)?.file_type();
        if kind.is_symlink() {
            // A link to a file is copied as the file; a link to a folder, or
            // to nothing, is left out.
            if std::fs::metadata(&path).is_ok_and(|meta| meta.is_file()) {
                std::fs::copy(&path, to.join(&name))?;
            }
        } else if kind.is_dir() {
            copy_folder(&path, &to.join(&name), skip, false)?;
        } else {
            std::fs::copy(&path, to.join(&name))?;
        }
    }
    Ok(())
}

/// **Run the Protocol in `dir` as a sample for a node standing on `needs`**,
/// in a copy of it made under `scratch`, and answer that copy's folder, whose
/// database holds the run.
///
/// The copy leaves out `build/`, `.git/`, the window's copies of rows and the
/// Protocol's database. Each `http_fetch` the node needs whose file is not on
/// disk has the first [`SAMPLE_ROWS`] rows of its URL written, through
/// DuckDB, where it would write the whole file. Those steps, and each step the
/// node does not stand on, are taken out of the copy's manifest with arc's
/// format-preserving edit; then `runner` runs the copy.
///
/// # Errors
///
/// The manifest does not load or needs a source a sample cannot read; a
/// sampled file, a file a needed step exports or the Protocol's database is
/// outside its folder, so the copy would write it; the copy cannot be made; a source refuses, or its rows do
/// not read; arc does not run the copy to the end. Each says why in a
/// sentence a pane can show.
pub fn sample_run(
    dir: &Path,
    runner: &Runner,
    scratch: &Path,
    needs: &Upstream,
) -> Result<PathBuf, String> {
    let manifest = arc::spec::Manifest::load(dir).map_err(|e| e.to_string())?;
    let block_reading = (manifest.blocks().next().is_some()).then(|| {
        arc::spec::read_protocol(
            dir,
            &arc::spec::ReadOptions {
                duckdb: crate::run::reading_duckdb(),
            },
        )
        .ok()
    });
    let widened = needs.with_enclosing_blocks(
        dir,
        &manifest,
        block_reading.as_ref().and_then(Option::as_ref),
    );
    let needs = &widened;
    let fetches = network_steps(dir, &manifest, needs);
    if let Some(step) = fetches.iter().find(|step| !step.sampleable) {
        return Err(not_sampleable(&step.source));
    }
    // A path the copy's run would write outside the copy is the Protocol's own
    // file, or another's: the sample writes none of them.
    if let Some(db) = manifest.db.as_deref().filter(|db| !stays_inside(db)) {
        return Err(format!(
            "The Protocol's database, {db}, is outside its folder, so a sample would \
             write it. A full run shows this node."
        ));
    }
    for out in fetches.iter().filter_map(|step| step.out.as_deref()) {
        if !stays_inside(out) {
            return Err(format!(
                "{out} is outside the Protocol's folder, so a sample would write it. A \
                 full run shows this node."
            ));
        }
    }
    // A file the node reads that another step exports is written in the copy,
    // and so has to be one of the folder's own.
    for step in manifest.leaves() {
        let Some(to) = exported_by(dir, step) else {
            continue;
        };
        let inside = to.as_deref().is_some_and(writes_inside);
        if !inside && needs.needs(&step.name, to.as_deref()) {
            return Err(format!(
                "{} writes outside the Protocol's folder, so a preview does not run it. A \
                 full run shows this node.",
                step.name
            ));
        }
    }
    // Needed network steps whose output file is already on disk (such as under
    // `build/`, which `copy_folder` skips) are copied into the scratch folder
    // and removed from its manifest so the preview does not re-fetch them
    // (`preview_plan_for_an_inner_step_checks_its_enclosing_blocks_server_condition`).
    let on_disk_fetches: Vec<(&str, String)> = manifest
        .leaves()
        .into_iter()
        .filter_map(|step| {
            let block_needed = manifest
                .block_of(&step.name)
                .is_some_and(|block| needs.needs(&block.name, None));
            let nested = step
                .with
                .as_ref()
                .and_then(|with| with.get("protocol"))
                .and_then(serde_yaml::Value::as_str);
            let op = step.op.as_deref().filter(|op| {
                is_network_op(op) || crate::preview_writes::sends_rows(dir, op, nested)
            })?;
            let reads_again = READS_EVERY_RUN.contains(&op.split_once('@').map_or(op, |(n, _)| n));
            if reads_again {
                return None;
            }
            let out = written_by(step)?;
            if !needs.needs(&step.name, Some(&out)) && !block_needed {
                return None;
            }
            dir.join(&out).exists().then_some((step.name.as_str(), out))
        })
        .collect();
    for (_, out) in &on_disk_fetches {
        if !stays_inside(out) {
            return Err(format!(
                "{out} is outside the Protocol's folder, so a sample would write it. A \
                 full run shows this node."
            ));
        }
    }
    let name = dir
        .file_name()
        .map_or_else(|| "protocol".into(), std::ffi::OsStr::to_os_string);
    let folder = scratch.join(name);
    let skip: Vec<PathBuf> = manifest
        .db
        .as_deref()
        .map(|db| vec![dir.join(db), dir.join(format!("{db}.wal"))])
        .unwrap_or_default();
    copy_folder(dir, &folder, &skip, true)
        .map_err(|e| format!("could not copy the Protocol to sample it: {e}"))?;

    if !on_disk_fetches.is_empty() {
        let canon_dir = dir.canonicalize().ok();
        for (_, out) in &on_disk_fetches {
            let src = dir.join(out);
            let dst = folder.join(out);
            if dst.exists() {
                continue;
            }
            if std::fs::symlink_metadata(&src)
                .ok()
                .is_some_and(|m| m.file_type().is_symlink())
            {
                return Err(format!(
                    "{out} links outside the Protocol's folder, so a preview does not copy it."
                ));
            }
            if let (Some(base), Ok(resolved)) = (canon_dir.as_ref(), src.canonicalize()) {
                if !resolved.starts_with(base) {
                    return Err(format!(
                        "{out} is outside the Protocol's folder, so a preview does not copy it."
                    ));
                }
            }
            if src.is_dir() {
                copy_folder(&src, &dst, &[], false)
                    .map_err(|e| format!("could not copy {out} for preview: {e}"))?;
            } else {
                if let Some(parent) = dst.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| format!("could not prepare folder for {out}: {e}"))?;
                }
                std::fs::copy(&src, &dst)
                    .map_err(|e| format!("could not copy {out} for preview: {e}"))?;
            }
        }
    }

    if !fetches.is_empty() {
        let ua = crate::user_agent::brightfield_user_agent();
        let conn = brightfield_engine::open_in_memory_with_user_agent(
            duckdb::Config::default(),
            Some(&ua),
        )
        .map_err(|e| e.to_string())?;
        // The bundled DuckDB installs the reader of web addresses as it is
        // first needed; the managed edition's has it built in.
        let httpfs = if brightfield_engine::Extensions::linked().installs() {
            "INSTALL httpfs; LOAD httpfs;"
        } else {
            "LOAD httpfs;"
        };
        conn.execute_batch(httpfs)
            .map_err(|e| format!("could not read over the network to sample: {e}"))?;
        for step in &fetches {
            let out = step.out.as_deref().unwrap_or_default();
            write_sample(&conn, &step.source, &folder.join(out))
                .map_err(|e| format!("{} could not be sampled: {e}", source_name(&step.source)))?;
        }
    }
    // Last first, so each index still names its step or block.
    let sampled: BTreeSet<&str> = fetches
        .iter()
        .map(|step| step.name.as_str())
        .chain(on_disk_fetches.iter().map(|(name, _)| *name))
        .collect();
    let mut edits: Vec<arc::spec::SpecEdit> = Vec::new();
    // top level: builds SpecEdit::Delete indices for unneeded top-level steps and blocks in the copy.
    for (at, step) in manifest.top_level_steps().iter().enumerate().rev() {
        if let Some(inner) = step.steps.as_ref() {
            let block_needed = needs.needs(&step.name, None);
            let keep_inner: Vec<bool> = inner
                .iter()
                .map(|child| {
                    !sampled.contains(child.name.as_str())
                        && (block_needed
                            || needs.needs(&child.name, file_written(dir, child).as_deref()))
                })
                .collect();
            if !keep_inner.iter().any(|k| *k) {
                edits.push(arc::spec::SpecEdit::Delete {
                    path: vec![
                        arc::spec::PathPart::Key("steps".to_string()),
                        arc::spec::PathPart::Index(at),
                    ],
                });
            } else {
                for (inner_at, keep) in keep_inner.into_iter().enumerate().rev() {
                    if !keep {
                        edits.push(arc::spec::SpecEdit::Delete {
                            path: vec![
                                arc::spec::PathPart::Key("steps".to_string()),
                                arc::spec::PathPart::Index(at),
                                arc::spec::PathPart::Key("steps".to_string()),
                                arc::spec::PathPart::Index(inner_at),
                            ],
                        });
                    }
                }
            }
        } else if sampled.contains(step.name.as_str())
            || !needs.needs(&step.name, file_written(dir, step).as_deref())
        {
            edits.push(arc::spec::SpecEdit::Delete {
                path: vec![
                    arc::spec::PathPart::Key("steps".to_string()),
                    arc::spec::PathPart::Index(at),
                ],
            });
        }
    }
    if !edits.is_empty() {
        arc::spec::edit_spec(&folder, &edits)
            .map_err(|e| format!("Could not take steps out of the sampled copy: {e}"))?;
    }
    // Never leave a server connection or writable local connection in the
    // sampled copy's manifest.
    if crate::preview_connections::has_server_connection(&manifest)
        || crate::preview_connections::has_writable_local_connection(&manifest)
    {
        let copy_manifest_path = folder.join(arc::spec::MANIFEST_FILENAME);
        let text = std::fs::read_to_string(&copy_manifest_path)
            .map_err(|e| format!("Could not read the sampled copy's manifest: {e}"))?;
        let mut raw: serde_yaml::Value = serde_yaml::from_str(&text)
            .map_err(|e| format!("Could not parse the sampled copy's manifest: {e}"))?;
        let reading = arc::spec::read_protocol(
            &folder,
            &arc::spec::ReadOptions {
                duckdb: crate::run::reading_duckdb(),
            },
        )
        .unwrap_or_else(|_| arc::spec::ProtocolReading {
            name: manifest.name.clone(),
            steps: Vec::new(),
            assets: Vec::new(),
            warnings: Vec::new(),
            connections: Vec::new(),
        });
        if let Some(hooks) = raw
            .get_mut("hooks")
            .and_then(serde_yaml::Value::as_mapping_mut)
        {
            for (hook_key, hook_step) in [
                ("on_init", manifest.hooks.on_init.as_ref()),
                ("on_success", manifest.hooks.on_success.as_ref()),
                ("on_failure", manifest.hooks.on_failure.as_ref()),
                ("on_exit", manifest.hooks.on_exit.as_ref()),
            ] {
                if let Some(hook_step) = hook_step {
                    let sql = crate::preview_connections::step_sql_text(&folder, hook_step);
                    if crate::preview_connections::server_reached(
                        &manifest,
                        &reading,
                        hook_step,
                        sql.as_deref(),
                    )
                    .is_some()
                        || crate::preview_connections::hook_written_to(
                            &manifest,
                            &reading,
                            hook_key,
                            hook_step,
                            sql.as_deref(),
                        )
                        .is_some()
                    {
                        hooks.remove(hook_key);
                    }
                }
            }
        }
        crate::preview_connections::without_servers(&mut raw);
        let updated = serde_yaml::to_string(&raw)
            .map_err(|e| format!("Could not write the sampled copy's manifest: {e}"))?;
        std::fs::write(&copy_manifest_path, updated)
            .map_err(|e| format!("Could not write the sampled copy's manifest: {e}"))?;
    }

    // A step the node needs may write outside the copy, so the copy's run leaves
    // that writing out (`a_sample_writes_no_file_outside_its_copy`).
    let _values = crate::run_params::lend(dir, &folder);
    let finished = crate::preview_writes::run_in_a_copy(&folder, runner);
    if finished.succeeded {
        Ok(folder)
    } else {
        Err(format!(
            "The sampled run did not finish: {}",
            crate::window::error_words(&finished.log)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(text: &str) -> arc::spec::Manifest {
        arc::spec::Manifest::from_yaml_str(text).expect("the manifest loads")
    }

    fn fetching(url: &str) -> String {
        format!(
            "name: p\nsteps:\n  - name: fetch\n    op: http_fetch@1\n    with:\n      \
             url: {url}\n      out: raw/x.data\n"
        )
    }

    #[test]
    fn a_protocol_that_fetches_nothing_runs_in_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let m = manifest("name: p\nsteps:\n  - name: a\n    sql: models/a.sql\n");
        assert_eq!(
            preview_plan(dir.path(), &m, &Upstream::default()),
            PreviewPlan::Run
        );
    }

    #[test]
    fn a_fetch_of_rows_is_sampled_whatever_its_query_string() {
        let dir = tempfile::tempdir().unwrap();
        for url in [
            "https://h/x.csv",
            "https://h/x.TSV",
            "https://h/x.parquet?v=2",
            "https://h/x.json#top",
            "https://h/x.ndjson",
        ] {
            assert_eq!(
                preview_plan(dir.path(), &manifest(&fetching(url)), &Upstream::default()),
                PreviewPlan::Sample {
                    fetches: vec![url.to_string()]
                },
                "{url}"
            );
        }
    }

    #[test]
    fn a_fetch_that_is_not_rows_cannot_be_sampled() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            preview_plan(
                dir.path(),
                &manifest(&fetching("https://h/x.zip?csv")),
                &Upstream::default()
            ),
            PreviewPlan::CannotSample {
                source: "https://h/x.zip?csv".to_string()
            }
        );
        assert_eq!(
            not_sampleable("https://h/x.zip?csv"),
            "x.zip is not rows Brightfield can sample; a full run fetches it."
        );
    }

    #[test]
    fn a_fetch_whose_file_is_on_disk_runs_in_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("raw")).unwrap();
        std::fs::write(dir.path().join("raw/x.data"), "a\n1\n").unwrap();
        let m = manifest(&fetching("https://h/x.zip"));
        assert_eq!(
            preview_plan(dir.path(), &m, &Upstream::default()),
            PreviewPlan::Run
        );
    }

    #[test]
    fn a_fetch_the_node_does_not_stand_on_is_no_reason_to_sample() {
        let dir = tempfile::tempdir().unwrap();
        let m = manifest(&format!(
            "{}  - name: a\n    sql: models/a.sql\n",
            fetching("https://h/x.zip")
        ));
        let needs = Upstream::new(["a".to_string()], Vec::new());
        assert_eq!(preview_plan(dir.path(), &m, &needs), PreviewPlan::Isolated);
        let needs = Upstream::new(["a".to_string()], ["./raw/x.data".to_string()]);
        assert_eq!(
            preview_plan(dir.path(), &m, &needs),
            PreviewPlan::CannotSample {
                source: "https://h/x.zip".to_string()
            }
        );
    }

    #[test]
    fn another_network_operator_cannot_be_sampled() {
        let dir = tempfile::tempdir().unwrap();
        let m = manifest(
            "name: p\nsteps:\n  - name: get\n    op: html_link_discover@1\n    with:\n      \
             url: https://h/list.csv\n      pattern: x\n      out: raw/links.csv\n",
        );
        // Its URL ends in rows, and still it is not sampled: a sample stands in
        // for an `http_fetch`, which writes the file it reads.
        assert_eq!(
            preview_plan(dir.path(), &m, &Upstream::default()),
            PreviewPlan::CannotSample {
                source: "https://h/list.csv".to_string()
            }
        );
        assert!(is_network_op("dlt@1"));
        assert!(is_network_op("reconcile@1"));
        assert!(!is_network_op("parquet_export"));
    }

    /// A listing of a store names its address under `from` and a file under `to`, and a
    /// reconciliation names neither: each reads over the network, and neither is sampled.
    #[test]
    fn a_store_listing_and_a_reconciliation_are_not_run_by_a_preview() {
        let dir = tempfile::tempdir().unwrap();
        let m = manifest(
            "name: p\nsteps:\n  - name: listing\n    op: opendal_list@1\n    with:\n      \
             from: s3://bucket/raw/\n      to: raw/listing.parquet\n",
        );
        assert_eq!(
            preview_plan(dir.path(), &m, &Upstream::default()),
            PreviewPlan::CannotSample {
                source: "s3://bucket/raw/".to_string()
            }
        );
        let m = manifest(
            "name: p\nsteps:\n  - name: match_banks\n    op: reconcile@1\n    with:\n      \
             input: banks\n      output: banks_matched\n      candidates: bank_candidates\n      \
             column: bank_name\n      service: https://h/api\n      threshold: 90\n",
        );
        assert_eq!(
            preview_plan(dir.path(), &m, &Upstream::default()),
            PreviewPlan::CannotSample {
                source: "https://h/api".to_string()
            }
        );
    }

    /// arc lists a store on every run, so the listing a run left on disk is no reason to run
    /// in the folder: a node that stands on it is not sampled, and one that does not is run
    /// apart from it.
    #[test]
    fn a_store_listing_whose_file_is_on_disk_is_still_not_run() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("raw")).unwrap();
        std::fs::write(dir.path().join("raw/listing.parquet"), "").unwrap();
        let m = manifest(
            "name: p\nsteps:\n  - name: listing\n    op: opendal_list@1\n    with:\n      \
             from: s3://bucket/raw/\n      to: raw/listing.parquet\n  \
             - name: a\n    sql: models/a.sql\n",
        );
        assert_eq!(
            preview_plan(dir.path(), &m, &Upstream::default()),
            PreviewPlan::CannotSample {
                source: "s3://bucket/raw/".to_string()
            }
        );
        let needs = Upstream::new(["a".to_string()], Vec::new());
        assert_eq!(preview_plan(dir.path(), &m, &needs), PreviewPlan::Isolated);
    }

    #[test]
    fn a_lake_descriptor_whose_file_is_on_disk_runs_in_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("build")).unwrap();
        std::fs::write(dir.path().join("build/fips.json"), "{}").unwrap();
        let m = manifest(
            "name: p\nsteps:\n  - name: describe\n    op: lake_descriptor@1\n    with:\n      \
             catalog: https://h/open.ducklake\n      table: census.fips\n      \
             out: build/fips.json\n  \
             - name: a\n    sql: models/a.sql\n",
        );
        assert_eq!(
            preview_plan(dir.path(), &m, &Upstream::default()),
            PreviewPlan::Run
        );
        let needs = Upstream::new(["a".to_string()], Vec::new());
        assert_eq!(preview_plan(dir.path(), &m, &needs), PreviewPlan::Run);
    }

    #[test]
    fn a_node_on_a_lake_descriptor_is_not_run_in_a_copy() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("build")).unwrap();
        std::fs::write(dir.path().join("build/fips.json"), "{}").unwrap();
        // The listing the node does not need makes the plan a copy.
        let m = manifest(
            "name: p\nsteps:\n  - name: listing\n    op: opendal_list@1\n    with:\n      \
             from: s3://bucket/raw/\n      to: raw/listing.parquet\n  \
             - name: describe\n    op: lake_descriptor@1\n    with:\n      \
             catalog: https://h/open.ducklake\n      table: census.fips\n      \
             out: build/fips.json\n  \
             - name: a\n    sql: models/a.sql\n",
        );
        let on_the_descriptor = Upstream::new(["describe".to_string()], Vec::new());
        assert_eq!(
            preview_plan(dir.path(), &m, &on_the_descriptor),
            PreviewPlan::CannotSample {
                source: "https://h/open.ducklake".to_string()
            }
        );
        let elsewhere = Upstream::new(["a".to_string()], Vec::new());
        assert_eq!(
            preview_plan(dir.path(), &m, &elsewhere),
            PreviewPlan::Isolated
        );
    }

    #[test]
    fn a_listing_or_a_reference_service_cannot_be_sampled() {
        let dir = tempfile::tempdir().unwrap();
        let rest = "  - name: a\n    sql: models/a.sql\n";
        let listing = manifest(&format!(
            "name: p\nsteps:\n  - name: list\n    op: opendal_list@1\n    with:\n      \
             from: s3://example-bucket/raw/\n      to: raw/files.parquet\n{rest}"
        ));
        let matching = manifest(&format!(
            "name: p\nsteps:\n  - name: match\n    op: reconcile@1\n    with:\n      \
             input: names\n      output: matched\n      column: name\n      \
             service: https://h/reconcile\n      threshold: 90\n{rest}"
        ));
        let describing = manifest(&format!(
            "name: p\nsteps:\n  - name: describe\n    op: lake_descriptor@1\n    with:\n      \
             catalog: https://h/open.ducklake\n      table: census.fips\n      \
             out: build/fips.json\n{rest}"
        ));
        for (m, step, source) in [
            (&listing, "list", "s3://example-bucket/raw/"),
            (&matching, "match", "https://h/reconcile"),
            (&describing, "describe", "https://h/open.ducklake"),
        ] {
            // Upstream of the node, the step is one a sample cannot stand in for.
            let needs = Upstream::new(["a".to_string(), step.to_string()], Vec::new());
            assert_eq!(
                preview_plan(dir.path(), m, &needs),
                PreviewPlan::CannotSample {
                    source: source.to_string()
                },
                "{step}"
            );
            // Unrelated to the node, it is left out of a copy the preview runs in.
            let needs = Upstream::new(["a".to_string()], Vec::new());
            assert_eq!(
                preview_plan(dir.path(), m, &needs),
                PreviewPlan::Isolated,
                "{step}"
            );
        }
    }

    #[test]
    fn a_lake_described_from_a_file_is_still_a_network_step() {
        // arc reads the published copy over the network whatever the catalogue is.
        let dir = tempfile::tempdir().unwrap();
        let local = manifest(
            "name: p\nsteps:\n  - name: describe\n    op: lake_descriptor@1\n    with:\n      \
             catalog: ducklake:build/lake/open.ducklake\n      table: census.fips\n      \
             out: build/fips.json\n  - name: a\n    sql: models/a.sql\n",
        );
        let needs = Upstream::new(["a".to_string(), "describe".to_string()], Vec::new());
        assert_eq!(
            preview_plan(dir.path(), &local, &needs),
            PreviewPlan::CannotSample {
                source: "ducklake:build/lake/open.ducklake".to_string()
            }
        );
    }

    #[test]
    fn the_network_operators_are_those_arc_names_a_web_source_for() {
        let catalogue = arc::spec::operator_catalog_names();
        for name in &catalogue {
            let sources = arc::spec::operator_roles(name)
                .unwrap_or_else(|| panic!("arc describes {name}"))
                .sources;
            assert_eq!(
                !sources.is_empty(),
                NETWORK_OPS.contains(name),
                "{name} fetches from {sources:?}"
            );
        }
        for name in NETWORK_OPS {
            assert!(catalogue.contains(name), "{name}");
        }
    }

    #[test]
    fn a_path_climbing_out_of_the_folder_does_not_stay_inside() {
        assert!(stays_inside("raw/x.csv"));
        assert!(stays_inside("./raw/../x.csv"));
        assert!(!stays_inside("../x.csv"));
        assert!(!stays_inside("raw/../../x.csv"));
        assert!(!stays_inside("/tmp/x.csv"));
    }

    #[test]
    fn the_copy_leaves_out_history_runs_the_database_and_linked_folders() {
        let from = tempfile::tempdir().unwrap();
        let to = tempfile::tempdir().unwrap();
        for dir in ["build", ".git", "models", "elsewhere"] {
            std::fs::create_dir_all(from.path().join(dir)).unwrap();
        }
        std::fs::write(from.path().join("models/a.sql"), "x").unwrap();
        std::fs::write(from.path().join("local.duckdb"), "db").unwrap();
        std::fs::write(from.path().join("elsewhere/b.txt"), "b").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(from.path().join("elsewhere"), from.path().join("link"))
            .unwrap();
        let skip = vec![from.path().join("local.duckdb")];
        copy_folder(from.path(), to.path(), &skip, true).unwrap();
        assert!(to.path().join("models/a.sql").is_file());
        for left in ["build", ".git", "local.duckdb", "link"] {
            assert!(!to.path().join(left).exists(), "{left} was copied");
        }
    }

    #[test]
    fn the_copy_names_its_sources_by_their_file() {
        assert_eq!(
            sample_note(&["https://h/a/sales.csv?x=1".to_string()]),
            "A sample: the first 1,000 rows of sales.csv."
        );
        assert_eq!(source_name("https://h/"), "https://h/");
        assert_eq!(
            running_preview("bands"),
            "Running the Protocol to show bands\u{2026}"
        );
    }

    #[test]
    fn a_sample_is_written_in_the_form_its_file_names() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("rows.csv");
        let mut csv = String::from("id\n");
        for i in 0..2_500 {
            csv.push_str(&format!("{i}\n"));
        }
        std::fs::write(&source, csv).unwrap();
        let conn = duckdb::Connection::open_in_memory().unwrap();
        let out = dir.path().join("raw/out.parquet");
        write_sample(&conn, &source.to_string_lossy(), &out).unwrap();
        let rows: i64 = conn
            .query_row(
                &format!(
                    "SELECT count(*) FROM read_parquet({})",
                    quoted(&out.to_string_lossy())
                ),
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(rows, 1_000);
    }
}
