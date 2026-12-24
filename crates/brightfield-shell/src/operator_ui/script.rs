//! Declarative window slots for the three operators that run a script the
//! Protocol carries: `uv@1` (Python), `bun@1` (JavaScript and TypeScript) and
//! `uvr@1` (R).
//!
//! Each pins its script by the SHA-256 of the file's bytes, which arc checks
//! against the file only when the step runs. So the slots share two field
//! widgets and a check of their own: `script` offers the files of the
//! language in the Protocol's folder, `sha256` is filled from the chosen file
//! and says whether it still matches it, and a script that is not there or a
//! digest that no longer matches is a fault before the step is kept. Every
//! other key is drawn by the shared form.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use brightfield_workbench::{chrome, Tone};
use meridian_design::{semantic, spacing};
use sha2::{Digest, Sha256};

use crate::operator_form::field_id;
use crate::protocol::{mono_font, ui_font};

use super::{
    slug_step_name, OperatorBegin, OperatorDraft, OperatorFieldCx, OperatorStart, OperatorUi, Stage,
};

/// The most script files the `script` field offers.
const MAX_FILES: usize = 64;
/// The most folder entries one walk reads before it stops.
const MAX_ENTRIES: usize = 4000;
/// How many folders deep a walk goes beneath the Protocol's folder.
const MAX_DEPTH: usize = 6;
/// Height of the scrolling list the script chips are drawn in once there are
/// more than [`CHIPS_BEFORE_SCROLL`], so the fields beneath stay in reach.
const CHIPS_MAX_HEIGHT: f32 = 96.0;
/// The most script chips drawn without a scrolling list.
const CHIPS_BEFORE_SCROLL: usize = 6;
/// How long the `script` field draws the files of one walk before walking the
/// folder again.
const WALK_KEPT_FOR: Duration = Duration::from_secs(2);
/// The folders at the top of a Protocol's folder that hold what a run makes.
const SKIPPED_FOLDERS: [&str; 2] = ["build", "db"];

/// The file endings the operator `op_name` runs, as arc reads them: Bun picks
/// JavaScript or TypeScript by the ending, in lower case.
fn endings(op_name: &str) -> &'static [&'static str] {
    match op_name {
        "bun" => &["js", "mjs", "cjs", "jsx", "ts", "mts", "cts", "tsx"],
        "uvr" => &["R", "r"],
        _ => &["py"],
    }
}

/// The words the `script` field uses for the files of the operator `op_name`.
fn files_noun(op_name: &str) -> &'static str {
    match op_name {
        "bun" => "JavaScript or TypeScript files",
        "uvr" => "R scripts",
        _ => "Python scripts",
    }
}

/// The files under `dir` that end in one of `endings`, as paths relative to
/// `dir` with `/` between their parts, in name order. `build/` and `db/` at
/// the top, and every folder whose name starts with a dot, are left out, and
/// the walk stops at [`MAX_FILES`] files, [`MAX_ENTRIES`] entries or
/// [`MAX_DEPTH`] folders down.
#[must_use]
pub fn script_files(dir: &Path, endings: &[&str]) -> Vec<String> {
    fn walk(
        folder: &Path,
        relative: &str,
        depth: usize,
        endings: &[&str],
        entries_left: &mut usize,
        out: &mut Vec<String>,
    ) {
        let Ok(read) = std::fs::read_dir(folder) else {
            return;
        };
        let mut entries: Vec<(String, bool)> = read
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name().to_str()?.to_string();
                // A link is not followed: `file_type` reads the entry itself.
                let kind = entry.file_type().ok()?;
                (kind.is_dir() || kind.is_file()).then_some((name, kind.is_dir()))
            })
            .collect();
        entries.sort();
        for (name, is_dir) in entries {
            if out.len() >= MAX_FILES || *entries_left == 0 {
                return;
            }
            *entries_left -= 1;
            let path = if relative.is_empty() {
                name.clone()
            } else {
                format!("{relative}/{name}")
            };
            if is_dir {
                let skipped = name.starts_with('.')
                    || (depth == 0 && SKIPPED_FOLDERS.contains(&name.as_str()));
                if !skipped && depth < MAX_DEPTH {
                    walk(
                        &folder.join(&name),
                        &path,
                        depth + 1,
                        endings,
                        entries_left,
                        out,
                    );
                }
            } else if Path::new(&name)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| endings.contains(&e))
            {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    let mut entries_left = MAX_ENTRIES;
    walk(dir, "", 0, endings, &mut entries_left, &mut out);
    out
}

/// One walk of a Protocol's folder for an operator's files, and when it was made.
struct Walk {
    dir: PathBuf,
    op_name: String,
    at: Instant,
    files: Vec<String>,
}

/// The last walk the `script` field drew from.
static LAST_WALK: Mutex<Option<Walk>> = Mutex::new(None);

/// [`script_files`] for the operator `op_name`, walked again only once the
/// last walk of the same folder is older than [`WALK_KEPT_FOR`], so drawing
/// the field does not read the folder on every frame.
fn script_files_for_drawing(dir: &Path, op_name: &str) -> Vec<String> {
    let mut last = LAST_WALK.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(walk) = last.as_ref() {
        if walk.dir == dir && walk.op_name == op_name && walk.at.elapsed() < WALK_KEPT_FOR {
            return walk.files.clone();
        }
    }
    let files = script_files(dir, endings(op_name));
    *last = Some(Walk {
        dir: dir.to_path_buf(),
        op_name: op_name.to_string(),
        at: Instant::now(),
        files: files.clone(),
    });
    files
}

/// The digest read from one file, and the file's modified time and length when
/// it was read.
struct DigestReading {
    modified: Option<SystemTime>,
    len: u64,
    digest: String,
}

/// The most digest readings kept at once.
const MAX_READINGS: usize = 32;

/// The last digest read from each script, by the file's path.
static READINGS: Mutex<BTreeMap<PathBuf, DigestReading>> = Mutex::new(BTreeMap::new());

/// The SHA-256 of the file at `path`, as the lower-case hex arc compares a
/// step's `sha256:` with, or `None` when `path` is not a file that can be read.
///
/// The file's bytes are read again only when its modified time or length has
/// changed since the last reading, so asking on every frame costs one `stat`.
#[must_use]
pub fn file_digest(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path)
        .ok()
        .filter(std::fs::Metadata::is_file)?;
    let modified = meta.modified().ok();
    let len = meta.len();
    let mut readings = READINGS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(reading) = readings.get(path) {
        if reading.modified == modified && reading.len == len {
            return Some(reading.digest.clone());
        }
    }
    let bytes = std::fs::read(path).ok()?;
    let digest = format!("{:x}", Sha256::digest(&bytes));
    if readings.len() >= MAX_READINGS && !readings.contains_key(path) {
        readings.clear();
    }
    readings.insert(
        path.to_path_buf(),
        DigestReading {
            modified,
            len,
            digest: digest.clone(),
        },
    );
    Some(digest)
}

/// What the Protocol's folder holds at a draft's `script`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ScriptOnDisk {
    /// The draft names no script.
    Blank,
    /// No file is at the path.
    Missing,
    /// A file is there and cannot be read.
    Unreadable,
    /// The file, with the digest of its bytes.
    File(String),
}

fn script_on_disk(dir: &Path, script: &str) -> ScriptOnDisk {
    let script = script.trim();
    if script.is_empty() {
        return ScriptOnDisk::Blank;
    }
    let path = dir.join(script);
    if !path.is_file() {
        return ScriptOnDisk::Missing;
    }
    file_digest(&path).map_or(ScriptOnDisk::Unreadable, ScriptOnDisk::File)
}

fn text_of<'a>(draft: &'a OperatorDraft, key: &str) -> &'a str {
    draft
        .with
        .get(key)
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
}

/// The sentence under `sha256` when the digest is not the file's.
fn stale_sentence(script: &str) -> String {
    format!("{script} has changed since this digest was taken")
}

/// The faults arc would refuse the step for only when it runs: a `script` that
/// names no file in the Protocol's folder, under `script`, and a `sha256` that
/// is not the digest of that file, under `sha256`. A blank `script` or
/// `sha256` is left to arc's own check, and nothing is checked while the
/// Protocol's folder is not known.
#[must_use]
pub fn check(draft: &OperatorDraft, protocol_dir: Option<&Path>) -> Vec<(String, String)> {
    let Some(dir) = protocol_dir else {
        return Vec::new();
    };
    let script = text_of(draft, "script").trim();
    match script_on_disk(dir, script) {
        ScriptOnDisk::Blank => Vec::new(),
        ScriptOnDisk::Missing => vec![(
            "script".to_string(),
            format!("This Protocol's folder has no file at {script}."),
        )],
        ScriptOnDisk::Unreadable => vec![(
            "script".to_string(),
            format!("Brightfield cannot read {script}."),
        )],
        ScriptOnDisk::File(digest) => {
            let pinned = text_of(draft, "sha256").trim();
            if pinned.is_empty() || pinned == digest {
                Vec::new()
            } else {
                vec![("sha256".to_string(), stale_sentence(script))]
            }
        }
    }
}

/// Set the draft's `script` to `script`. The digest follows the script when it
/// was following it already, which is when `sha256` is blank or is the digest
/// of the file the draft named until now: it becomes the new file's digest, or
/// blank when `script` names no file. A digest that was not the last file's is
/// left as it is, for the check to report.
pub fn choose_script(draft: &mut OperatorDraft, dir: &Path, script: &str) {
    let pinned = text_of(draft, "sha256").trim().to_string();
    let follows = pinned.is_empty()
        || script_on_disk(dir, text_of(draft, "script")) == ScriptOnDisk::File(pinned);
    if script.is_empty() {
        draft.with.remove("script");
    } else {
        draft.with.insert(
            "script".to_string(),
            serde_json::Value::String(script.to_string()),
        );
    }
    if follows {
        match script_on_disk(dir, script) {
            ScriptOnDisk::File(digest) => {
                draft
                    .with
                    .insert("sha256".to_string(), serde_json::Value::String(digest));
            }
            _ => {
                draft.with.remove("sha256");
            }
        }
    }
}

/// Set the draft's `sha256` to the digest of the file its `script` names.
/// Returns whether there was such a file.
pub fn use_the_files_digest(draft: &mut OperatorDraft, dir: &Path) -> bool {
    match script_on_disk(dir, text_of(draft, "script")) {
        ScriptOnDisk::File(digest) => {
            draft
                .with
                .insert("sha256".to_string(), serde_json::Value::String(digest));
            true
        }
        _ => false,
    }
}

/// The first file of the operator's language under the Protocol's folder, with
/// its digest. Reads, produces and R's version are left for the explorer.
fn defaults(begin: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    let mut with = BTreeMap::new();
    let Some(dir) = begin.protocol_dir else {
        return with;
    };
    let files = script_files(dir, endings(&begin.description.long_name));
    if let Some(first) = files.first() {
        with.insert(
            "script".to_string(),
            serde_json::Value::String(first.clone()),
        );
        if let Some(digest) = file_digest(&dir.join(first)) {
            with.insert("sha256".to_string(), serde_json::Value::String(digest));
        }
    }
    with
}

/// `run_<script's name without its ending>`, or `run_script` before a script
/// is chosen.
fn step_name(draft: &OperatorDraft) -> String {
    let stem = Path::new(text_of(draft, "script").trim())
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("script");
    slug_step_name(&format!("run_{stem}"))
}

/// The key's name, `required` beside it when it is, and arc's description.
fn draw_label(key: &str, cx: &OperatorFieldCx<'_>, ui: &mut egui::Ui) {
    let sem = semantic(cx.mode.is_dark());
    let font = ui_font();
    let muted = chrome::colour(sem.text.muted);
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new(key)
                .font(font.clone())
                .color(chrome::colour(sem.text.primary)),
        );
        if cx.required {
            ui.label(
                egui::RichText::new("required")
                    .font(font.clone())
                    .color(muted),
            );
        }
    });
    if let Some(desc) = cx
        .schema
        .get("description")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|d| !d.is_empty())
    {
        ui.label(egui::RichText::new(desc).font(font).color(muted));
    }
}

fn draw_fault(cx: &OperatorFieldCx<'_>, ui: &mut egui::Ui) {
    if let Some(fault) = cx.fault {
        ui.label(
            egui::RichText::new(fault)
                .font(ui_font())
                .color(chrome::tone_colour(Tone::Critical, cx.mode)),
        );
    }
}

/// The `script` field: a line for the path, and a chip for each file of the
/// operator's language in the Protocol's folder.
fn draw_script(dir: &Path, cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) {
    let sem = semantic(cx.mode.is_dark());
    let font = ui_font();
    draw_label("script", cx, ui);

    let current = text_of(cx.draft, "script").to_string();
    let mut chosen: Option<String> = None;

    let mut text = current.clone();
    egui::TextEdit::singleline(&mut text)
        .id(field_id("script"))
        .font(mono_font())
        .text_color(chrome::colour(sem.text.primary))
        .hint_text("The script's path in this Protocol's folder")
        .desired_width(f32::INFINITY)
        .show(ui);
    if text != current {
        chosen = Some(text);
    }

    let files = script_files_for_drawing(dir, &cx.draft.op_name);
    ui.add_space(spacing::SPACE_1);
    if files.is_empty() {
        ui.label(
            egui::RichText::new(format!(
                "This Protocol's folder holds no {} yet. Add yours to the folder to choose it here.",
                files_noun(&cx.draft.op_name)
            ))
            .font(font.clone())
            .color(chrome::colour(sem.text.muted)),
        );
    } else {
        let draw_chips = |ui: &mut egui::Ui, chosen: &mut Option<String>| {
            ui.horizontal_wrapped(|ui| {
                for file in &files {
                    let label = egui::RichText::new(file).font(font.clone());
                    if chrome::selectable_row(ui, *file == current.trim(), label).clicked() {
                        *chosen = Some(file.clone());
                    }
                }
            });
        };
        if files.len() > CHIPS_BEFORE_SCROLL {
            egui::ScrollArea::vertical()
                .id_salt("script-step-file-chips")
                .max_height(CHIPS_MAX_HEIGHT)
                .auto_shrink([false, true])
                .show(ui, |ui| draw_chips(ui, &mut chosen));
        } else {
            draw_chips(ui, &mut chosen);
        }
    }

    if let Some(script) = chosen {
        choose_script(cx.draft, dir, &script);
        cx.changed = true;
    }
    draw_fault(cx, ui);
}

/// The `sha256` field: the digest, which is not typed, and beneath it whether
/// it is the digest of the script as the file is now, with a button that takes
/// the file's digest when it is not.
fn draw_sha256(dir: &Path, cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) {
    let sem = semantic(cx.mode.is_dark());
    let font = ui_font();
    let muted = chrome::colour(sem.text.muted);
    draw_label("sha256", cx, ui);

    let pinned = text_of(cx.draft, "sha256").trim().to_string();
    let script = text_of(cx.draft, "script").trim().to_string();
    let on_disk = script_on_disk(dir, &script);

    if pinned.is_empty() {
        if !matches!(on_disk, ScriptOnDisk::File(_)) {
            ui.label(
                egui::RichText::new("Filled in when you choose a script.")
                    .font(font.clone())
                    .color(muted),
            );
        }
    } else {
        ui.add(
            egui::Label::new(
                egui::RichText::new(&pinned)
                    .font(mono_font())
                    .color(chrome::colour(sem.text.secondary)),
            )
            .wrap(),
        );
    }

    match &on_disk {
        ScriptOnDisk::File(digest) if *digest == pinned => {
            ui.label(
                egui::RichText::new(format!("Matches {script}"))
                    .font(font.clone())
                    .color(chrome::tone_colour(Tone::Good, cx.mode)),
            );
        }
        _ => draw_fault(cx, ui),
    }
    // Offered exactly when the file can be read and the digest is not its own,
    // which is when pressing it changes the draft.
    if matches!(&on_disk, ScriptOnDisk::File(digest) if *digest != pinned)
        && ui
            .button(egui::RichText::new("Use the file's digest").font(font))
            .clicked()
        && use_the_files_digest(cx.draft, dir)
    {
        cx.changed = true;
    }
}

/// Draws `script` and `sha256` once the Protocol's folder is known. Without a
/// folder there is no file to read, and both fall through to the shared form.
fn field_widget(key: &str, cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) -> bool {
    let Some(dir) = cx.protocol_dir else {
        return false;
    };
    match key {
        "script" => {
            draw_script(dir, cx, ui);
            true
        }
        "sha256" => {
            draw_sha256(dir, cx, ui);
            true
        }
        _ => false,
    }
}

/// The `uv@1` operator slot: run a Python script.
pub static UV: OperatorUi = OperatorUi {
    op_name: "uv",
    op_ref: "uv@1",
    verb: "op-uv",
    stage: Stage::Shape,
    icon: "code",
    start: OperatorStart::Protocol,
    binding_specs: &[],
    defaults,
    field_widget: Some(field_widget),
    check: Some(check),
    full_edition: true,
    name_rule: step_name,
};

/// The `bun@1` operator slot: run a JavaScript or TypeScript script.
pub static BUN: OperatorUi = OperatorUi {
    op_name: "bun",
    op_ref: "bun@1",
    verb: "op-bun",
    stage: Stage::Shape,
    icon: "braces",
    start: OperatorStart::Protocol,
    binding_specs: &[],
    defaults,
    field_widget: Some(field_widget),
    check: Some(check),
    full_edition: true,
    name_rule: step_name,
};

/// The `uvr@1` operator slot: run an R script.
pub static UVR: OperatorUi = OperatorUi {
    op_name: "uvr",
    op_ref: "uvr@1",
    verb: "op-uvr",
    stage: Stage::Shape,
    icon: "code-dots",
    start: OperatorStart::Protocol,
    binding_specs: &[],
    defaults,
    field_widget: Some(field_widget),
    check: Some(check),
    full_edition: true,
    name_rule: step_name,
};

/// Slot reader for `uv@1`, registered in [`super::OPERATORS`].
#[must_use]
pub fn uv_slot() -> Option<&'static OperatorUi> {
    Some(&UV)
}

/// Slot reader for `bun@1`, registered in [`super::OPERATORS`].
#[must_use]
pub fn bun_slot() -> Option<&'static OperatorUi> {
    Some(&BUN)
}

/// Slot reader for `uvr@1`, registered in [`super::OPERATORS`].
#[must_use]
pub fn uvr_slot() -> Option<&'static OperatorUi> {
    Some(&UVR)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::OperatorDescription;

    fn described(op_name: &str) -> OperatorDescription {
        OperatorDescription {
            long_name: op_name.to_string(),
            kind: "operator".to_string(),
            stage: "shape".to_string(),
            version: "1".to_string(),
            title: String::new(),
            sentence: String::new(),
            aliases: Vec::new(),
            summary: String::new(),
            example: String::new(),
            reads: Vec::new(),
            writes: Vec::new(),
            with_schema: serde_json::json!({}),
            wraps: Vec::new(),
        }
    }

    fn folder() -> tempfile::TempDir {
        tempfile::tempdir().expect("a temporary folder")
    }

    fn write(dir: &Path, relative: &str, contents: &str) {
        let path = dir.join(relative);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("the folder");
        std::fs::write(path, contents).expect("the file");
    }

    fn sha256_of(contents: &str) -> String {
        format!("{:x}", Sha256::digest(contents.as_bytes()))
    }

    fn begun(op_name: &str, op_ref: &str, dir: &Path) -> OperatorDraft {
        let description = described(op_name);
        let begin = OperatorBegin {
            table: None,
            column: None,
            columns: &[],
            taken: &[],
            protocol_name: None,
            protocol_dir: Some(dir),
            description: &description,
        };
        let mut draft = OperatorDraft::empty(op_name, op_ref);
        draft.with = defaults(&begin);
        draft
    }

    fn arc_passes(draft: &OperatorDraft) -> Result<(), String> {
        let checked = arc::spec::check_operator_with(&draft.op_ref, &draft.with_object())
            .map_err(|e| e.to_string())?;
        if checked.valid {
            Ok(())
        } else {
            Err(format!("{:?}", checked.faults))
        }
    }

    #[test]
    fn the_walk_offers_each_languages_files_and_skips_what_a_run_makes() {
        let tmp = folder();
        let dir = tmp.path();
        for file in [
            "scripts/clean.py",
            "analysis.py",
            "scripts/deep/model.py",
            "build/made.py",
            "db/made.py",
            ".venv/lib/site.py",
            "scripts/build/kept.py",
            "scripts/tidy.R",
            "scripts/old.r",
            "web/fetch.ts",
            "web/fetch.mjs",
            "web/notes.md",
            "web/UPPER.TS",
        ] {
            write(dir, file, "x");
        }
        assert_eq!(
            script_files(dir, endings("uv")),
            vec![
                "analysis.py",
                "scripts/build/kept.py",
                "scripts/clean.py",
                "scripts/deep/model.py",
            ]
        );
        assert_eq!(
            script_files(dir, endings("uvr")),
            vec!["scripts/old.r", "scripts/tidy.R"]
        );
        assert_eq!(
            script_files(dir, endings("bun")),
            vec!["web/fetch.mjs", "web/fetch.ts"]
        );
    }

    #[test]
    fn the_walk_stops_at_its_cap_of_files() {
        let tmp = folder();
        for n in 0..(MAX_FILES + 5) {
            write(tmp.path(), &format!("s{n:03}.py"), "x");
        }
        let files = script_files(tmp.path(), endings("uv"));
        assert_eq!(files.len(), MAX_FILES);
        assert_eq!(files[0], "s000.py");
    }

    #[test]
    fn defaults_take_the_first_script_and_its_digest_and_pass_arcs_check() {
        let tmp = folder();
        let dir = tmp.path();
        write(dir, "scripts/clean.py", "print('clean')\n");
        write(dir, "scripts/zebra.py", "print('zebra')\n");
        write(dir, "scripts/tidy.R", "cat('tidy')\n");
        write(dir, "scripts/fetch.ts", "console.log('fetch')\n");

        for (op_name, op_ref, script, contents) in [
            ("uv", "uv@1", "scripts/clean.py", "print('clean')\n"),
            ("bun", "bun@1", "scripts/fetch.ts", "console.log('fetch')\n"),
            ("uvr", "uvr@1", "scripts/tidy.R", "cat('tidy')\n"),
        ] {
            let mut draft = begun(op_name, op_ref, dir);
            assert_eq!(text_of(&draft, "script"), script, "{op_name}");
            assert_eq!(text_of(&draft, "sha256"), sha256_of(contents), "{op_name}");
            assert!(!draft.with.contains_key("r"), "R's version is not guessed");
            assert!(
                arc_passes(&draft).is_err(),
                "{op_name}: arc asks for reads and produces"
            );
            draft
                .with
                .insert("reads".to_string(), serde_json::json!(["in.csv"]));
            draft
                .with
                .insert("produces".to_string(), serde_json::json!(["out/made.csv"]));
            if op_name == "uvr" {
                assert!(arc_passes(&draft).is_err(), "arc asks for R's version");
                draft
                    .with
                    .insert("r".to_string(), serde_json::json!("4.5.1"));
            }
            assert_eq!(arc_passes(&draft), Ok(()), "{op_name}");
            assert_eq!(check(&draft, Some(dir)), Vec::new(), "{op_name}");
        }
    }

    #[test]
    fn defaults_are_empty_in_a_folder_with_no_script_of_the_language() {
        let tmp = folder();
        write(tmp.path(), "scripts/tidy.R", "cat('tidy')\n");
        assert!(begun("uv", "uv@1", tmp.path()).with.is_empty());
        assert!(!begun("uvr", "uvr@1", tmp.path()).with.is_empty());
    }

    #[test]
    fn the_check_names_a_missing_script_under_script() {
        let tmp = folder();
        let dir = tmp.path();
        let mut draft = OperatorDraft::empty("uv", "uv@1");
        draft
            .with
            .insert("script".to_string(), serde_json::json!("scripts/gone.py"));
        draft
            .with
            .insert("sha256".to_string(), serde_json::json!("0".repeat(64)));
        assert_eq!(
            check(&draft, Some(dir)),
            vec![(
                "script".to_string(),
                "This Protocol's folder has no file at scripts/gone.py.".to_string()
            )]
        );
        // A folder is not a script.
        std::fs::create_dir_all(dir.join("scripts/gone.py")).expect("a folder");
        assert_eq!(check(&draft, Some(dir)).len(), 1);
        assert_eq!(check(&draft, Some(dir))[0].0, "script");
        // Nothing is checked without the Protocol's folder, or without a script.
        assert_eq!(check(&draft, None), Vec::new());
        draft.with.remove("script");
        assert_eq!(check(&draft, Some(dir)), Vec::new());
    }

    #[test]
    fn the_check_names_a_stale_digest_under_sha256_and_the_files_digest_clears_it() {
        let tmp = folder();
        let dir = tmp.path();
        write(dir, "scripts/clean.py", "print('clean')\n");
        let mut draft = begun("uv", "uv@1", dir);
        assert_eq!(check(&draft, Some(dir)), Vec::new());

        // A longer file, so the reading is taken again whatever the clock says.
        write(dir, "scripts/clean.py", "print('clean, and then more')\n");
        assert_eq!(
            check(&draft, Some(dir)),
            vec![(
                "sha256".to_string(),
                "scripts/clean.py has changed since this digest was taken".to_string()
            )]
        );
        // The digest is never changed on its own.
        assert_eq!(text_of(&draft, "sha256"), sha256_of("print('clean')\n"));

        assert!(use_the_files_digest(&mut draft, dir));
        assert_eq!(
            text_of(&draft, "sha256"),
            sha256_of("print('clean, and then more')\n")
        );
        assert_eq!(check(&draft, Some(dir)), Vec::new());

        // With no file to read there is no digest to take.
        draft
            .with
            .insert("script".to_string(), serde_json::json!("scripts/gone.py"));
        let before = draft.clone();
        assert!(!use_the_files_digest(&mut draft, dir));
        assert_eq!(draft, before);
    }

    #[test]
    fn choosing_a_script_moves_a_digest_that_followed_the_last_one_and_leaves_any_other() {
        let tmp = folder();
        let dir = tmp.path();
        write(dir, "a.py", "print('a')\n");
        write(dir, "b.py", "print('b')\n");
        let (digest_a, digest_b) = (sha256_of("print('a')\n"), sha256_of("print('b')\n"));

        // Blank: filled from the file.
        let mut draft = OperatorDraft::empty("uv", "uv@1");
        choose_script(&mut draft, dir, "a.py");
        assert_eq!(text_of(&draft, "script"), "a.py");
        assert_eq!(text_of(&draft, "sha256"), digest_a);

        // Held a.py's digest: follows to b.py.
        choose_script(&mut draft, dir, "b.py");
        assert_eq!(text_of(&draft, "sha256"), digest_b);

        // Typed towards a path that names no file yet: the digest that followed
        // is dropped, and filled again when the path names a file.
        choose_script(&mut draft, dir, "a.p");
        assert!(!draft.with.contains_key("sha256"));
        choose_script(&mut draft, dir, "a.py");
        assert_eq!(text_of(&draft, "sha256"), digest_a);

        // A digest that was not the last file's is kept, and reported.
        let other = "f".repeat(64);
        draft
            .with
            .insert("sha256".to_string(), serde_json::json!(other));
        choose_script(&mut draft, dir, "b.py");
        assert_eq!(text_of(&draft, "sha256"), other);
        assert_eq!(check(&draft, Some(dir)).len(), 1);
        assert_eq!(check(&draft, Some(dir))[0].0, "sha256");

        // Clearing the path removes the key, so arc's check asks for it.
        choose_script(&mut draft, dir, "");
        assert!(!draft.with.contains_key("script"));
    }

    #[test]
    fn a_digest_is_read_again_when_the_file_changes() {
        let tmp = folder();
        let path = tmp.path().join("a.py");
        std::fs::write(&path, "one").expect("write");
        assert_eq!(file_digest(&path), Some(sha256_of("one")));
        assert_eq!(file_digest(&path), Some(sha256_of("one")));
        std::fs::write(&path, "three").expect("write");
        assert_eq!(file_digest(&path), Some(sha256_of("three")));
        std::fs::remove_file(&path).expect("remove");
        assert_eq!(file_digest(&path), None);
        assert_eq!(file_digest(tmp.path()), None, "a folder has no digest");
    }

    #[test]
    fn the_step_is_named_for_its_script() {
        let mut draft = OperatorDraft::empty("uv", "uv@1");
        assert_eq!(step_name(&draft), "run_script");
        draft.with.insert(
            "script".to_string(),
            serde_json::json!("scripts/Clean Orders.py"),
        );
        assert_eq!(step_name(&draft), "run_clean_orders");
    }

    #[test]
    fn the_three_slots_start_on_a_protocol_in_shape_and_need_the_full_edition() {
        for (ui, op_name) in [(&UV, "uv"), (&BUN, "bun"), (&UVR, "uvr")] {
            assert_eq!(ui.op_name, op_name);
            assert_eq!(ui.op_ref, format!("{op_name}@1"));
            assert_eq!(ui.verb, format!("op-{op_name}"));
            assert_eq!(ui.stage, Stage::Shape);
            assert_eq!(ui.start, OperatorStart::Protocol);
            assert!(ui.full_edition);
            assert!(ui.check.is_some());
            assert!(arc::words::of(op_name).is_some(), "{op_name}");
        }
    }

    /// Bun's endings here are the ones arc's `bun@1` runs: a `script` with any
    /// other ending is refused by arc's own check, and each of these passes it.
    #[test]
    fn each_ending_offered_for_bun_is_one_arc_runs() {
        for ending in endings("bun") {
            let mut draft = OperatorDraft::empty("bun", "bun@1");
            draft.with.insert(
                "script".to_string(),
                serde_json::json!(format!("s.{ending}")),
            );
            draft
                .with
                .insert("sha256".to_string(), serde_json::json!("0".repeat(64)));
            draft
                .with
                .insert("reads".to_string(), serde_json::json!(["in.csv"]));
            draft
                .with
                .insert("produces".to_string(), serde_json::json!(["out.csv"]));
            assert_eq!(arc_passes(&draft), Ok(()), "{ending}");
        }
        let mut draft = OperatorDraft::empty("bun", "bun@1");
        draft
            .with
            .insert("script".to_string(), serde_json::json!("s.sh"));
        draft
            .with
            .insert("sha256".to_string(), serde_json::json!("0".repeat(64)));
        draft
            .with
            .insert("reads".to_string(), serde_json::json!(["in.csv"]));
        draft
            .with
            .insert("produces".to_string(), serde_json::json!(["out.csv"]));
        assert!(arc_passes(&draft).is_err());
    }
}
