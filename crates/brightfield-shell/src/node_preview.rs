//! **A node no run has reached is run on its own, as a preview.** What such a
//! run does is decided here: a plain run of the Protocol in its own folder,
//! or, when the run would fetch a source over the network, a **sample**: the
//! Protocol copied to a scratch folder, the first [`SAMPLE_ROWS`] rows of each
//! such source written where its fetch would write the whole of it, the fetch
//! steps taken out of the copy's manifest, and the copy run. The Protocol's
//! own folder gets no fetched file and no run record from a sample.

use std::path::{Path, PathBuf};

use crate::run::{Finished, Run, Runner};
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
    /// The Protocol runs in its own folder: no step it runs fetches a source
    /// that is not on disk already.
    Run,
    /// The Protocol runs in a scratch copy with these URLs read as samples.
    Sample { fetches: Vec<String> },
    /// A fetched source is not rows a sample can read, so only a full run
    /// shows the node. `source` is its URL.
    CannotSample { source: String },
}

/// A fetch step of a manifest whose file is not on disk yet.
struct Unfetched {
    /// Its index among the manifest's steps.
    at: usize,
    url: String,
    out: String,
}

/// The fetch steps of `manifest`, run in `dir`, whose `out` is not on disk.
fn unfetched(dir: &Path, manifest: &arc::spec::Manifest) -> Vec<Unfetched> {
    manifest
        .steps
        .iter()
        .enumerate()
        .filter(|(_, step)| step.op.as_deref().is_some_and(is_fetch_op))
        .filter_map(|(at, step)| {
            let with = step.with.as_ref()?;
            let url = with.get("url")?.as_str()?.to_string();
            let out = with.get("out")?.as_str()?.to_string();
            (!dir.join(&out).exists()).then_some(Unfetched { at, url, out })
        })
        .collect()
}

/// **How to run the Protocol in `dir`, whose manifest is `manifest`, to show
/// a node no run has reached**: decided from its fetch steps whose files are
/// not on disk, by the file ending of each one's URL, any query string
/// ignored.
#[must_use]
pub fn preview_plan(dir: &Path, manifest: &arc::spec::Manifest) -> PreviewPlan {
    let mut fetches = Vec::new();
    for fetch in unfetched(dir, manifest) {
        if reader_of(&fetch.url).is_none() {
            return PreviewPlan::CannotSample { source: fetch.url };
        }
        fetches.push(fetch.url);
    }
    if fetches.is_empty() {
        PreviewPlan::Run
    } else {
        PreviewPlan::Sample { fetches }
    }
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
/// names, the form of the source at `url` when it names none this knows.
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

/// Copy the folder `from` into `to`, leaving out its top-level `build/`, where
/// arc keeps its runs, and the window's own folder of rows.
fn copy_folder(from: &Path, to: &Path, top: bool) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        if top && (name == "build" || name == crate::model_inspector::GRID_DIR) {
            continue;
        }
        let path = entry.path();
        if std::fs::metadata(&path)?.is_dir() {
            copy_folder(&path, &to.join(&name), false)?;
        } else {
            std::fs::copy(&path, to.join(&name))?;
        }
    }
    Ok(())
}

/// **Run the Protocol in `dir` as a sample**, in a copy of it made under
/// `scratch`, and answer that copy's folder, whose database holds the run.
///
/// The copy leaves out `build/`. Each fetch step whose file is not on disk
/// has the first [`SAMPLE_ROWS`] rows of its URL written, through DuckDB,
/// where it would write the whole file, and is taken out of the copy's
/// manifest with arc's format-preserving edit; then `runner` runs the copy.
///
/// # Errors
///
/// The manifest does not load or names a source a sample cannot read; the
/// copy cannot be made; a source refuses, or its rows do not read; arc does
/// not run the copy to the end. Each says why in a sentence a pane can show.
pub fn sample_run(dir: &Path, runner: &Runner, scratch: &Path) -> Result<PathBuf, String> {
    let manifest = arc::spec::Manifest::load(dir).map_err(|e| e.to_string())?;
    let fetches = unfetched(dir, &manifest);
    if let Some(fetch) = fetches.iter().find(|f| reader_of(&f.url).is_none()) {
        return Err(not_sampleable(&fetch.url));
    }
    let name = dir
        .file_name()
        .map_or_else(|| "protocol".into(), std::ffi::OsStr::to_os_string);
    let folder = scratch.join(name);
    copy_folder(dir, &folder, true)
        .map_err(|e| format!("could not copy the Protocol to sample it: {e}"))?;

    if !fetches.is_empty() {
        let conn = duckdb::Connection::open_in_memory().map_err(|e| e.to_string())?;
        // The bundled DuckDB installs the reader of web addresses as it is
        // first needed; the managed edition's has it built in.
        let httpfs = if brightfield_engine::Extensions::linked().installs() {
            "INSTALL httpfs; LOAD httpfs;"
        } else {
            "LOAD httpfs;"
        };
        conn.execute_batch(httpfs)
            .map_err(|e| format!("could not read over the network to sample: {e}"))?;
        for fetch in &fetches {
            write_sample(&conn, &fetch.url, &folder.join(&fetch.out))
                .map_err(|e| format!("{} could not be sampled: {e}", source_name(&fetch.url)))?;
        }
        // Last first, so each index still names its step.
        let edits: Vec<arc::spec::SpecEdit> = fetches
            .iter()
            .rev()
            .map(|fetch| arc::spec::SpecEdit::Delete {
                path: vec![
                    arc::spec::PathPart::Key("steps".to_string()),
                    arc::spec::PathPart::Index(fetch.at),
                ],
            })
            .collect();
        arc::spec::edit_spec(&folder, &edits)
            .map_err(|e| format!("could not take the fetches out of the sampled copy: {e}"))?;
    }

    let finished: Finished = Run::begin(runner, &folder, || {}).wait();
    if finished.succeeded {
        Ok(folder)
    } else {
        Err(format!(
            "The sampled run did not finish: {}",
            crate::window::first_error_line(&finished.log)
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
        assert_eq!(preview_plan(dir.path(), &m), PreviewPlan::Run);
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
                preview_plan(dir.path(), &manifest(&fetching(url))),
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
            preview_plan(dir.path(), &manifest(&fetching("https://h/x.zip?csv"))),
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
        assert_eq!(preview_plan(dir.path(), &m), PreviewPlan::Run);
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
