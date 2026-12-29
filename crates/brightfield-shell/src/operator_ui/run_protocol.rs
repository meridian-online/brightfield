//! Declarative window slot for `run_protocol@1`, the operator that runs
//! another Protocol and brings back what it declares.
//!
//! The other Protocol says what it takes and gives in its own file: the
//! parameters a run can be started with, the files it is handed, and the
//! files it hands back. arc holds a step to those only when the run starts.
//! So the slot reads the other Protocol's file when the step names a folder
//! that holds one, draws a row for each thing it declares in place of a table
//! of names typed from memory, and reports before the step is kept what arc
//! would refuse at Run. A Protocol the form cannot read, such as one named in
//! the registry, is left to the shared form's table and raises no fault here.
//! The form asks for a folder's path and offers no registry name, since the
//! arc Brightfield runs Protocols with refuses to run a Protocol from the
//! registry.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use brightfield_workbench::{chrome, Tone};
use meridian_design::{semantic, spacing};

use crate::beyond_edition::names_the_registry;
use crate::operator_form::field_id;
use crate::protocol::{mono_font, ui_font};

use super::script::{draw_label, draw_label_saying};
use super::{
    slug_step_name, OperatorBegin, OperatorDraft, OperatorFieldCx, OperatorStart, OperatorUi, Stage,
};

/// The most folders the `protocol` field offers.
const MAX_FOLDERS: usize = 64;
/// The most entries read from the Protocol's folder, and from the folder it
/// sits in, when looking for folders that hold a Protocol.
const MAX_ENTRIES: usize = 1000;
/// Height of the scrolling list the folder chips are drawn in once there are
/// more than [`CHIPS_BEFORE_SCROLL`], so the fields beneath stay in reach.
const CHIPS_MAX_HEIGHT: f32 = 96.0;
/// The most folder chips drawn without a scrolling list.
const CHIPS_BEFORE_SCROLL: usize = 6;
/// Height of the scrolling list a field's declared rows are drawn in once
/// there are more than [`ROWS_BEFORE_SCROLL`].
const ROWS_MAX_HEIGHT: f32 = 168.0;
/// The most declared rows a field draws without a scrolling list.
const ROWS_BEFORE_SCROLL: usize = 5;
/// How long the `protocol` field draws the folders of one look before looking
/// again.
const FOLDERS_KEPT_FOR: Duration = Duration::from_secs(2);
/// The folders in a Protocol's folder that hold what a run makes.
const SKIPPED_FOLDERS: [&str; 2] = ["build", "db"];
/// The most readings of another Protocol's file kept at once.
const MAX_READINGS: usize = 32;

/// The folders that hold a Protocol file, as the references a step names them
/// by.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProtocolFolders {
    /// `./name` for each such folder in the Protocol's folder, then `../name`
    /// for each beside it, each group in name order.
    pub references: Vec<String>,
    /// Whether a bound stopped the look with entries unread, so that there
    /// may be folders this does not list.
    pub cut_short: bool,
    /// Whether the Protocol's own folder could not be read, so that the
    /// folders in it are not listed.
    pub unread_inside: bool,
    /// Whether the folder the Protocol's folder sits in could not be read, so
    /// that the folders beside it are not listed. The Mac App Store edition is
    /// let into the Protocol's folder and not into the one around it.
    pub unread_beside: bool,
}

/// The folders in `folder` that hold a Protocol file, by name, in name order,
/// reading at most `max_entries` of its entries, and whether entries were left
/// unread. `leave_out` is a folder's name that is not offered. `None` when
/// `folder` could not be read, which is not the same as holding no Protocol.
fn folders_holding_a_protocol(
    folder: &Path,
    max_entries: usize,
    leave_out: impl Fn(&str) -> bool,
) -> Option<(Vec<String>, bool)> {
    let mut read = std::fs::read_dir(folder).ok()?;
    let mut names = Vec::new();
    let mut taken = 0;
    while taken < max_entries {
        let Some(entry) = read.next() else {
            break;
        };
        taken += 1;
        let Ok(entry) = entry else {
            continue;
        };
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        // A link is not followed: `file_type` reads the entry itself.
        if !entry.file_type().is_ok_and(|kind| kind.is_dir())
            || name.starts_with('.')
            || leave_out(&name)
        {
            continue;
        }
        if entry.path().join(arc::spec::MANIFEST_FILENAME).is_file() {
            names.push(name);
        }
    }
    let cut_short = taken == max_entries && read.next().is_some();
    names.sort();
    Some((names, cut_short))
}

/// The folders in the Protocol's folder `dir`, and beside it, that hold a
/// Protocol file. `build/` and `db/` in `dir`, folders whose names start with
/// a dot, and `dir` itself are left out. Each of the two folders is read up to
/// `MAX_ENTRIES` entries, and the list stops at `MAX_FOLDERS`.
#[must_use]
pub fn protocol_folders(dir: &Path) -> ProtocolFolders {
    protocol_folders_within(dir, MAX_ENTRIES)
}

/// [`protocol_folders`], reading at most `max_entries` entries of each folder.
fn protocol_folders_within(dir: &Path, max_entries: usize) -> ProtocolFolders {
    let inside =
        folders_holding_a_protocol(dir, max_entries, |name| SKIPPED_FOLDERS.contains(&name));
    let mut found = ProtocolFolders {
        unread_inside: inside.is_none(),
        ..ProtocolFolders::default()
    };
    if let Some((inside, inside_cut)) = inside {
        found.references = inside.into_iter().map(|n| format!("./{n}")).collect();
        found.cut_short = inside_cut;
    }
    let Ok(resolved) = dir.canonicalize() else {
        // Where the folder sits is not known, so what is beside it is not read.
        found.unread_beside = true;
        return found;
    };
    // The folder's own name, as the folder it sits in lists it.
    let own = resolved
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string);
    if let Some(parent) = resolved.parent() {
        match folders_holding_a_protocol(parent, max_entries, |name| own.as_deref() == Some(name)) {
            Some((beside, beside_cut)) => {
                found
                    .references
                    .extend(beside.into_iter().map(|n| format!("../{n}")));
                found.cut_short |= beside_cut;
            }
            None => found.unread_beside = true,
        }
    }
    if found.references.len() > MAX_FOLDERS {
        found.references.truncate(MAX_FOLDERS);
        found.cut_short = true;
    }
    found
}

/// One look for the folders around a Protocol's folder, and when it was made.
struct Look {
    dir: PathBuf,
    at: Instant,
    found: ProtocolFolders,
}

/// The last look the `protocol` field drew from.
static LAST_LOOK: Mutex<Option<Look>> = Mutex::new(None);

/// [`protocol_folders`], from the last look around the same folder while that
/// look is newer than [`FOLDERS_KEPT_FOR`], so drawing the field does not read
/// the folders on each frame.
fn protocol_folders_for_drawing(dir: &Path) -> ProtocolFolders {
    let mut last = LAST_LOOK.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(look) = last.as_ref() {
        if look.dir == dir && look.at.elapsed() < FOLDERS_KEPT_FOR {
            return look.found.clone();
        }
    }
    let found = protocol_folders(dir);
    *last = Some(Look {
        dir: dir.to_path_buf(),
        at: Instant::now(),
        found: found.clone(),
    });
    found
}

/// What the `protocol` field says under its name, in place of arc's
/// description of it, which offers a name from the registry.
pub const PROTOCOL_ASKS: &str =
    "The folder of the Protocol to run, as a path from this Protocol's folder that starts ./ or ../.";

/// What the form says under a reference arc reads as a name in the registry:
/// `namespace/name`, with or without `@revision` ([`names_the_registry`]). The
/// arc Brightfield runs Protocols with refuses to run one, so the note asks for
/// a folder's path. It is a note and not a fault, so a step holding such a
/// reference still keeps
/// (`a_protocol_from_the_registry_is_given_its_names_in_the_shared_table`).
pub const FROM_THE_REGISTRY: &str = "A Protocol from the registry cannot be run yet, and this form cannot list its parameters, inputs and outputs. Type a folder's path, such as ../shared.";

/// What the form says under a reference that is neither a folder's path nor a
/// name in the registry, such as a bare `shared` or a path from the root, which
/// arc refuses as written.
pub const NOT_A_FOLDERS_PATH: &str =
    "Start the path with ./ or ../, such as ../shared, so that it names a folder from this Protocol's folder.";

/// What the `protocol` field says in place of its chips when a look found no
/// folder holding a Protocol.
fn no_folders_sentence(cut_short: bool) -> &'static str {
    if cut_short {
        "Brightfield found no Protocol in the folders it read here, and there are more than it reads. Type the Protocol's path, such as ../shared."
    } else {
        "No folder in this Protocol's folder, or beside it, holds a Protocol yet. Type a folder's path, such as ../shared."
    }
}

/// What the `protocol` field says when a look could not read a folder, which
/// is not a look that found no Protocol there. `None` when both folders read.
fn unread_sentence(inside: bool, beside: bool) -> Option<&'static str> {
    match (inside, beside) {
        (false, false) => None,
        (false, true) => Some(
            "Brightfield could not read the folder this Protocol's folder sits in, so the Protocols beside it are not listed. Type the Protocol's path, such as ../shared.",
        ),
        (true, false) => Some(
            "Brightfield could not read this Protocol's folder, so the Protocols in it are not listed. Type the Protocol's path, such as ./shared.",
        ),
        (true, true) => Some(
            "Brightfield could not read this Protocol's folder or the folder it sits in, so no Protocol is listed. Type the Protocol's path, such as ../shared.",
        ),
    }
}

/// One file or folder another Protocol is handed when it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildInput {
    /// The name the step hands it under.
    pub slot: String,
    /// Whether a run is refused without it.
    pub required: bool,
    /// Whether it is a folder, where a file is the usual.
    pub folder: bool,
}

/// What another Protocol's file declares that a step running it can set.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Child {
    /// The Protocol's name, as its file gives it.
    pub name: String,
    /// Each parameter, with its default when it has one.
    pub params: Vec<(String, Option<String>)>,
    /// Each file or folder it is handed.
    pub inputs: Vec<ChildInput>,
    /// Each path it hands back, as its file writes it.
    pub outputs: Vec<String>,
    /// Whether it lists a file of settings that arc reads in the run it starts
    /// for a step (`read_in_the_run`). A parameter may take its value from
    /// such a file.
    pub reads_settings_file: bool,
    /// The folder its file was read from.
    pub dir: PathBuf,
}

/// One reading of another Protocol's file, with the file's modified time and
/// length when it was read. `child` is `None` for a file that did not parse.
struct ChildReading {
    modified: Option<SystemTime>,
    len: u64,
    child: Option<Child>,
}

/// The last reading of each Protocol file a step has named, by the file's path.
static READINGS: Mutex<BTreeMap<PathBuf, ChildReading>> = Mutex::new(BTreeMap::new());

/// The folder a local reference names from the Protocol's folder `dir`: one
/// that starts `./` or `../`, as arc reads a reference. A registry reference,
/// and a blank or padded one, name no folder.
fn local_folder(dir: &Path, reference: &str) -> Option<PathBuf> {
    let rest = reference
        .strip_prefix("./")
        .or_else(|| reference.strip_prefix("../"))?;
    (reference.trim() == reference && !rest.trim().is_empty()).then(|| dir.join(reference))
}

/// Whether arc reads the settings file a Protocol lists at `path` in the run
/// it starts for a step. That run is made in a copy of the Protocol's folder,
/// and the copy leaves out `build/`, `.git/` and a path with a part that
/// starts `.env`. A path that leaves the folder names nothing in the copy.
fn read_in_the_run(path: &str) -> bool {
    let path = path.trim();
    if path.starts_with('/') || Path::new(path).is_absolute() {
        return false;
    }
    let parts: Vec<&str> = path
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    !parts.is_empty()
        && !matches!(parts[0], "build" | ".git")
        && !parts
            .iter()
            .any(|part| *part == ".." || part.starts_with(".env"))
}

/// What a Protocol file's text declares. The text is parsed into arc's own
/// shape for a Protocol file without arc's validation of it, as arc does when
/// it resolves a step's reference before a run.
fn parse_child(text: &str) -> Option<Child> {
    let manifest: arc::spec::Manifest = serde_yaml::from_str(text).ok()?;
    Some(Child {
        name: manifest.name.clone(),
        params: manifest
            .params
            .iter()
            .map(|(name, param)| (name.clone(), param.default.clone()))
            .collect(),
        inputs: manifest
            .inputs
            .iter()
            .map(|(slot, spec)| ChildInput {
                slot: slot.clone(),
                required: spec.required,
                folder: spec.kind == arc::spec::InputKind::Directory,
            })
            .collect(),
        outputs: manifest.outputs.clone(),
        reads_settings_file: manifest.dotenv.iter().any(|path| read_in_the_run(path)),
        dir: PathBuf::new(),
    })
}

/// What the Protocol a step names by `reference` declares, or `None` when the
/// reference is not a local folder whose Protocol file reads.
///
/// The file's text is read again only when its modified time or length has
/// changed since the last reading, so asking on each frame costs one `stat`.
#[must_use]
pub fn read_child(dir: &Path, reference: &str) -> Option<Child> {
    let folder = local_folder(dir, reference)?;
    let path = folder.join(arc::spec::MANIFEST_FILENAME);
    let meta = std::fs::metadata(&path)
        .ok()
        .filter(std::fs::Metadata::is_file)?;
    let modified = meta.modified().ok();
    let len = meta.len();
    let mut readings = READINGS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(reading) = readings.get(&path) {
        if reading.modified == modified && reading.len == len {
            return reading.child.clone();
        }
    }
    let child = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| parse_child(&text))
        .map(|child| Child {
            dir: folder,
            ..child
        });
    if readings.len() >= MAX_READINGS && !readings.contains_key(&path) {
        readings.clear();
    }
    readings.insert(
        path,
        ChildReading {
            modified,
            len,
            child: child.clone(),
        },
    );
    child
}

fn text_of<'a>(draft: &'a OperatorDraft, key: &str) -> &'a str {
    draft
        .with
        .get(key)
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
}

/// The names and values a draft holds under the mapping `key`, in the
/// mapping's order. A value that is not text is given as its JSON.
fn entries(draft: &OperatorDraft, key: &str) -> Vec<(String, String)> {
    draft
        .with
        .get(key)
        .and_then(serde_json::Value::as_object)
        .map(|map| {
            map.iter()
                .map(|(name, value)| {
                    (
                        name.clone(),
                        value
                            .as_str()
                            .map_or_else(|| value.to_string(), str::to_string),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Set `name` to `value` in the draft's mapping `key`. An empty value takes
/// the name out, and a mapping left with no name is taken out of the draft,
/// so a row left blank writes nothing to the step.
pub fn set_entry(draft: &mut OperatorDraft, key: &str, name: &str, value: &str) {
    let mut map = draft
        .with
        .get(key)
        .and_then(serde_json::Value::as_object)
        .cloned()
        .unwrap_or_default();
    if value.is_empty() {
        map.remove(name);
    } else {
        map.insert(
            name.to_string(),
            serde_json::Value::String(value.to_string()),
        );
    }
    if map.is_empty() {
        draft.with.remove(key);
    } else {
        draft
            .with
            .insert(key.to_string(), serde_json::Value::Object(map));
    }
}

/// A path with its `.` parts, repeated `/` and closing `/` dropped, which is
/// how arc compares the output a step asks for with the ones declared.
fn plain_path(path: &str) -> String {
    path.trim()
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// Each declared output with its own path as the place it lands, which is
/// what a step brings back until the explorer says otherwise.
fn outputs_as_declared(child: &Child) -> serde_json::Map<String, serde_json::Value> {
    child
        .outputs
        .iter()
        .map(|path| (path.clone(), serde_json::Value::String(path.clone())))
        .collect()
}

/// Set the draft's `protocol` to `reference`, as typing in the field or
/// choosing a chip does. The outputs follow the Protocol when they were
/// following it already, which is when the draft holds none or holds each
/// output of the Protocol it named until now at its own path: they become the
/// new Protocol's outputs, each at its own path, or none when `reference`
/// names no Protocol the form can read. Outputs the explorer has changed are
/// left as they are, for the check to report.
pub fn choose_protocol(draft: &mut OperatorDraft, dir: &Path, reference: &str) {
    let held = draft
        .with
        .get("outputs")
        .and_then(serde_json::Value::as_object)
        .cloned()
        .unwrap_or_default();
    let followed = held.is_empty()
        || read_child(dir, text_of(draft, "protocol"))
            .is_some_and(|before| outputs_as_declared(&before) == held);
    if reference.is_empty() {
        draft.with.remove("protocol");
    } else {
        draft.with.insert(
            "protocol".to_string(),
            serde_json::Value::String(reference.to_string()),
        );
    }
    if followed {
        match read_child(dir, reference).map(|child| outputs_as_declared(&child)) {
            Some(outputs) if !outputs.is_empty() => {
                draft
                    .with
                    .insert("outputs".to_string(), serde_json::Value::Object(outputs));
            }
            _ => {
                draft.with.remove("outputs");
            }
        }
    }
}

/// One thing wrong with a row of a field that is drawn from what the other
/// Protocol declares.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RowFault {
    /// The field: `inputs`, `params` or `outputs`.
    key: &'static str,
    /// The row's name.
    name: String,
    /// What is wrong, for the explorer.
    sentence: String,
}

/// What arc would refuse in the draft when the run starts, given what the
/// Protocol it names declares: a required input with no path, a folder input
/// whose path does not end in `/`, a parameter with no default and no value,
/// a name under inputs, parameters or outputs that the Protocol does not
/// declare, and an output that lands as a file where the Protocol hands back a
/// folder, or as a folder where it hands back a file.
///
/// A parameter with no default raises no fault when the Protocol lists a
/// settings file arc reads in the run, since the value may be there. arc tells
/// a folder output from a file by what the run left, which the form cannot
/// see: it takes a declared path that ends in `/` for a folder, and one that
/// does not for a file where a file is there in the Protocol's own folder.
/// With nothing there yet, such a path may land either way.
fn row_faults(draft: &OperatorDraft, child: &Child) -> Vec<RowFault> {
    let mut faults = Vec::new();
    let named = &child.name;
    let filled = |held: &[(String, String)], name: &str| {
        held.iter()
            .any(|(n, value)| n == name && !value.trim().is_empty())
    };

    let inputs = entries(draft, "inputs");
    for input in &child.inputs {
        if input.required && !filled(&inputs, &input.slot) {
            let kind = if input.folder { "folder" } else { "file" };
            faults.push(RowFault {
                key: "inputs",
                name: input.slot.clone(),
                sentence: format!(
                    "The Protocol {named} needs a {kind} for its input {}.",
                    input.slot
                ),
            });
        }
    }
    for (name, path) in &inputs {
        let Some(input) = child.inputs.iter().find(|input| input.slot == *name) else {
            faults.push(RowFault {
                key: "inputs",
                name: name.clone(),
                sentence: format!("The Protocol {named} has no input called {name}."),
            });
            continue;
        };
        if input.folder && !path.trim().is_empty() && !path.trim().ends_with('/') {
            faults.push(RowFault {
                key: "inputs",
                name: name.clone(),
                sentence: format!(
                    "The Protocol {named} takes a folder for its input {name}. Add a / to the end of the path."
                ),
            });
        }
    }

    let params = entries(draft, "params");
    for (name, default) in &child.params {
        if default.is_none() && !child.reads_settings_file && !filled(&params, name) {
            faults.push(RowFault {
                key: "params",
                name: name.clone(),
                sentence: format!(
                    "The Protocol {named} needs a value for {name}, which has no default."
                ),
            });
        }
    }
    for (name, _) in &params {
        if !child.params.iter().any(|(declared, _)| declared == name) {
            faults.push(RowFault {
                key: "params",
                name: name.clone(),
                sentence: format!("The Protocol {named} has no parameter called {name}."),
            });
        }
    }

    for (name, lands) in entries(draft, "outputs") {
        let Some(declared) = child
            .outputs
            .iter()
            .find(|declared| plain_path(declared) == plain_path(&name))
        else {
            faults.push(RowFault {
                key: "outputs",
                name: name.clone(),
                sentence: format!("The Protocol {named} does not hand back {name}."),
            });
            continue;
        };
        if lands.trim().is_empty() {
            continue;
        }
        let lands_as_folder = lands.ends_with('/');
        let sentence = if declared.trim().ends_with('/') {
            (!lands_as_folder).then(|| {
                format!(
                    "The Protocol {named} hands back {name} as a folder. Add a / to the end of the place it lands."
                )
            })
        } else {
            // arc tells a file from a folder by what the run leaves, so the row is faulted
            // where the other Protocol's own folder holds a file at that path, and not where
            // it holds nothing yet. A stat, made when the row lands as a folder.
            (lands_as_folder && child.dir.join(plain_path(declared)).is_file()).then(|| {
                format!(
                    "The Protocol {named} hands back {name} as a file. Remove the / from the end of the place it lands."
                )
            })
        };
        if let Some(sentence) = sentence {
            // Named as the Protocol declares it, which is the row it is drawn
            // under, whatever spelling the step holds it by
            // (`an_outputs_fault_is_named_as_its_row_is`).
            faults.push(RowFault {
                key: "outputs",
                name: declared.clone(),
                sentence,
            });
        }
    }
    faults
}

/// The faults of `row_faults`, each under `inputs`, `params` or `outputs`,
/// which arc reports when the run starts and not when the step is recorded. A
/// reference the form cannot read (a registry one, or a folder with no Protocol
/// file that parses) raises no fault here, and the draft is not checked while
/// the Protocol's folder is not known.
#[must_use]
pub fn check(draft: &OperatorDraft, protocol_dir: Option<&Path>) -> Vec<(String, String)> {
    let Some(dir) = protocol_dir else {
        return Vec::new();
    };
    let Some(child) = read_child(dir, text_of(draft, "protocol")) else {
        return Vec::new();
    };
    row_faults(draft, &child)
        .into_iter()
        .map(|fault| (fault.key.to_string(), fault.sentence))
        .collect()
}

/// The form opens with no Protocol chosen: which one a step runs is the
/// explorer's choice, and the folders beside a Protocol are often unrelated
/// to it.
fn defaults(_: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    BTreeMap::new()
}

/// `run_<the folder a local reference ends in, or a registry reference's
/// name>`, or `run_protocol` before a Protocol is chosen.
fn step_name(draft: &OperatorDraft) -> String {
    let reference = text_of(draft, "protocol").trim();
    let without_revision = reference.split('@').next().unwrap_or(reference);
    let last = without_revision
        .split('/')
        .rfind(|part| !part.is_empty() && *part != "." && *part != "..")
        .unwrap_or("protocol");
    slug_step_name(&format!("run_{last}"))
}

/// The `protocol` field: a line for the reference, and a chip for each folder
/// in the Protocol's folder, or beside it, that holds a Protocol.
fn draw_protocol(dir: &Path, cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) {
    let sem = semantic(cx.mode.is_dark());
    let font = ui_font();
    let muted = chrome::colour(sem.text.muted);
    // The field's name and its required mark, with a sentence of this form's
    // in place of arc's description, which offers a name from the registry.
    draw_label_saying("protocol", Some(PROTOCOL_ASKS), cx, ui);

    let current = text_of(cx.draft, "protocol").to_string();
    let mut chosen: Option<String> = None;

    let mut text = current.clone();
    egui::TextEdit::singleline(&mut text)
        .id(field_id("protocol"))
        .font(mono_font())
        .text_color(chrome::colour(sem.text.primary))
        .hint_text("A folder's path, such as ../shared")
        .desired_width(f32::INFINITY)
        .show(ui);
    if text != current {
        chosen = Some(text);
    }

    let ProtocolFolders {
        references,
        cut_short,
        unread_inside,
        unread_beside,
    } = protocol_folders_for_drawing(dir);
    let unread = unread_sentence(unread_inside, unread_beside);
    ui.add_space(spacing::SPACE_1);
    if let Some(unread) = unread {
        // Said beside the chips too, since the folder that did read may hold
        // a Protocol.
        ui.label(egui::RichText::new(unread).font(font.clone()).color(muted));
    }
    if references.is_empty() {
        if unread.is_none() {
            ui.label(
                egui::RichText::new(no_folders_sentence(cut_short))
                    .font(font.clone())
                    .color(muted),
            );
        }
    } else {
        let draw_chips = |ui: &mut egui::Ui, chosen: &mut Option<String>| {
            ui.horizontal_wrapped(|ui| {
                for reference in &references {
                    let label = egui::RichText::new(reference).font(font.clone());
                    if chrome::selectable_row(ui, *reference == current.trim(), label).clicked() {
                        *chosen = Some(reference.clone());
                    }
                }
            });
        };
        if references.len() > CHIPS_BEFORE_SCROLL {
            egui::ScrollArea::vertical()
                .id_salt("run-protocol-folder-chips")
                .max_height(CHIPS_MAX_HEIGHT)
                .auto_shrink([false, true])
                .show(ui, |ui| draw_chips(ui, &mut chosen));
        } else {
            draw_chips(ui, &mut chosen);
        }
    }

    if let Some(reference) = chosen {
        choose_protocol(cx.draft, dir, &reference);
        cx.changed = true;
    }

    // Why the three fields that follow the Protocol are a table of names for
    // this reference and not a row for each thing it declares.
    let reference = text_of(cx.draft, "protocol").trim();
    if !reference.is_empty() && read_child(dir, reference).is_none() {
        let note = if local_folder(dir, reference).is_some() {
            format!(
                "Brightfield cannot read a Protocol at {reference}, so this form cannot list its parameters, inputs and outputs. Enter each by name."
            )
        } else if names_the_registry(reference) {
            FROM_THE_REGISTRY.to_string()
        } else {
            NOT_A_FOLDERS_PATH.to_string()
        };
        ui.label(egui::RichText::new(note).font(font).color(muted));
    }
    if let Some(fault) = cx.fault {
        ui.label(
            egui::RichText::new(fault)
                .font(ui_font())
                .color(chrome::tone_colour(Tone::Critical, cx.mode)),
        );
    }
}

/// One row of a field drawn from what the other Protocol declares.
struct Row {
    /// The name the value is written under.
    name: String,
    /// A word or two about the row, drawn beside its name.
    note: String,
    /// What the empty field says.
    hint: String,
    /// Whether the other Protocol declares the name. A name it does not
    /// declare is drawn with a way to remove it.
    declared: bool,
}

/// The rows of `key` for `child`: one for each name it declares, in its
/// file's order, then one for each name the draft holds that it does not.
fn rows(draft: &OperatorDraft, child: &Child, key: &str) -> Vec<Row> {
    let mut rows: Vec<Row> = match key {
        "params" => child
            .params
            .iter()
            .map(|(name, default)| Row {
                name: name.clone(),
                note: String::new(),
                hint: default
                    .clone()
                    .unwrap_or_else(|| "Needs a value".to_string()),
                declared: true,
            })
            .collect(),
        "inputs" => child
            .inputs
            .iter()
            .map(|input| Row {
                name: input.slot.clone(),
                note: match (input.folder, input.required) {
                    (false, true) => "file, required",
                    (false, false) => "file, optional",
                    (true, true) => "folder, required",
                    (true, false) => "folder, optional",
                }
                .to_string(),
                hint: if input.folder {
                    "A folder in this Protocol's folder, ending in /"
                } else {
                    "A file in this Protocol's folder"
                }
                .to_string(),
                declared: true,
            })
            .collect(),
        _ => child
            .outputs
            .iter()
            .map(|path| Row {
                name: path.clone(),
                note: String::new(),
                hint: "Not brought back".to_string(),
                declared: true,
            })
            .collect(),
    };
    for (name, _) in entries(draft, key) {
        let known = rows.iter().any(|row| {
            if key == "outputs" {
                plain_path(&row.name) == plain_path(&name)
            } else {
                row.name == name
            }
        });
        if !known {
            rows.push(Row {
                name,
                note: String::new(),
                hint: String::new(),
                declared: false,
            });
        }
    }
    rows
}

/// What a field with no row says: the other Protocol declares nothing for it.
fn no_rows_sentence(child: &Child, key: &str) -> String {
    let named = &child.name;
    match key {
        "params" => format!("The Protocol {named} has no parameters."),
        "inputs" => format!("The Protocol {named} takes no inputs."),
        _ => format!("The Protocol {named} hands back no outputs."),
    }
}

/// The value the draft holds for the row `name` of `key`. An output is found
/// under any spelling of its path that arc reads as the declared one.
fn held_under(draft: &OperatorDraft, key: &str, name: &str) -> Option<(String, String)> {
    entries(draft, key).into_iter().find(|(held, _)| {
        if key == "outputs" {
            plain_path(held) == plain_path(name)
        } else {
            held == name
        }
    })
}

/// `params`, `inputs` or `outputs` as a row for each name `child` declares.
fn draw_declared(
    key: &'static str,
    child: &Child,
    cx: &mut OperatorFieldCx<'_>,
    ui: &mut egui::Ui,
) {
    let sem = semantic(cx.mode.is_dark());
    let font = ui_font();
    let muted = chrome::colour(sem.text.muted);
    let critical = chrome::tone_colour(Tone::Critical, cx.mode);
    draw_label(key, cx, ui);

    let rows = rows(cx.draft, child, key);
    let faults: Vec<RowFault> = row_faults(cx.draft, child)
        .into_iter()
        .filter(|fault| fault.key == key)
        .collect();
    // Each edit of this frame: the name it is written under, and its value.
    let mut edits: Vec<(String, String)> = Vec::new();

    if rows.is_empty() {
        ui.label(
            egui::RichText::new(no_rows_sentence(child, key))
                .font(font.clone())
                .color(muted),
        );
    }
    let draw_rows = |ui: &mut egui::Ui, edits: &mut Vec<(String, String)>| {
        for row in &rows {
            let held = held_under(cx.draft, key, &row.name);
            let written_as = held
                .as_ref()
                .map_or_else(|| row.name.clone(), |(name, _)| name.clone());
            let before = held.map(|(_, value)| value).unwrap_or_default();
            let mut value = before.clone();
            let mut remove = false;
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(&row.name)
                        .font(mono_font())
                        .color(chrome::colour(sem.text.primary)),
                );
                if !row.note.is_empty() {
                    ui.label(
                        egui::RichText::new(&row.note)
                            .font(font.clone())
                            .color(muted),
                    );
                }
                if !row.declared
                    && ui
                        .button(egui::RichText::new("Remove").font(font.clone()))
                        .clicked()
                {
                    remove = true;
                }
            });
            egui::TextEdit::singleline(&mut value)
                .id(field_id(&format!("{key}.{}", row.name)))
                .font(mono_font())
                .text_color(chrome::colour(sem.text.primary))
                .hint_text(row.hint.as_str())
                .desired_width(f32::INFINITY)
                .show(ui);
            if remove {
                edits.push((written_as, String::new()));
            } else if value != before {
                edits.push((written_as, value));
            }
            for fault in faults.iter().filter(|fault| fault.name == row.name) {
                ui.label(
                    egui::RichText::new(&fault.sentence)
                        .font(font.clone())
                        .color(critical),
                );
            }
            ui.add_space(spacing::SPACE_1);
        }
    };
    if rows.len() > ROWS_BEFORE_SCROLL {
        egui::ScrollArea::vertical()
            .id_salt(("run-protocol-declared-rows", key))
            .max_height(ROWS_MAX_HEIGHT)
            .auto_shrink([false, true])
            .show(ui, |ui| draw_rows(ui, &mut edits));
    } else {
        draw_rows(ui, &mut edits);
    }

    // A fault of arc's own under this field, such as a path it does not take.
    if let Some(fault) = cx
        .fault
        .filter(|fault| !faults.iter().any(|row| row.sentence == *fault))
    {
        ui.label(egui::RichText::new(fault).font(font).color(critical));
    }

    for (name, value) in edits {
        set_entry(cx.draft, key, &name, &value);
        cx.changed = true;
    }
}

/// Draws `protocol` once the Protocol's folder is known, and `params`,
/// `inputs` and `outputs` when the Protocol the draft names can be read.
/// Otherwise the key falls through to the shared form.
fn field_widget(key: &str, cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) -> bool {
    let Some(dir) = cx.protocol_dir else {
        return false;
    };
    let declared_key = match key {
        "protocol" => {
            draw_protocol(dir, cx, ui);
            return true;
        }
        "params" => "params",
        "inputs" => "inputs",
        "outputs" => "outputs",
        _ => return false,
    };
    let Some(child) = read_child(dir, text_of(cx.draft, "protocol")) else {
        return false;
    };
    draw_declared(declared_key, &child, cx, ui);
    true
}

/// The `run_protocol@1` operator slot: run a reusable Protocol.
pub static UI: OperatorUi = OperatorUi {
    op_name: "run_protocol",
    op_ref: "run_protocol@1",
    verb: "op-run-protocol",
    stage: Stage::Shape,
    icon: "player-play",
    start: OperatorStart::Protocol,
    binding_specs: &[],
    defaults,
    field_widget: Some(field_widget),
    check: Some(check),
    full_edition: false,
    name_rule: step_name,
    follow: None,
    notes: None,
};

/// Slot reader for `run_protocol@1`, registered in [`super::OPERATORS`].
#[must_use]
pub fn slot() -> Option<&'static OperatorUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHILD: &str = "\
name: child_transform
params:
  tag:
    default: v0
  year: {}
inputs:
  src_csv:
    path: build/in.csv
  extras:
    path: build/extras/
    required: false
    kind: directory
outputs:
  - build/out.csv
  - build/parts/
steps:
  - name: load
    sql: models/load.sql
";

    fn folder() -> tempfile::TempDir {
        tempfile::tempdir().expect("a temporary folder")
    }

    fn write(dir: &Path, relative: &str, contents: &str) {
        let path = dir.join(relative);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("the folder");
        std::fs::write(path, contents).expect("the file");
    }

    /// A parent Protocol's folder at `<tmp>/parent` with the child beside it
    /// at `<tmp>/child`.
    fn parent_and_child(tmp: &Path) -> PathBuf {
        let parent = tmp.join("parent");
        write(&parent, "arcform.yaml", "name: parent\nsteps: []\n");
        write(&tmp.join("child"), "arcform.yaml", CHILD);
        parent
    }

    /// A draft that names the child and fills what it must be given.
    fn filled(dir: &Path) -> OperatorDraft {
        let mut draft = OperatorDraft::empty("run_protocol", "run_protocol@1");
        choose_protocol(&mut draft, dir, "../child");
        set_entry(&mut draft, "inputs", "src_csv", "data/in.csv");
        set_entry(&mut draft, "params", "year", "2026");
        draft
    }

    fn sentences(draft: &OperatorDraft, dir: &Path) -> Vec<(String, String)> {
        check(draft, Some(dir))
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
    fn a_registry_name_is_two_names_and_a_slash() {
        for reference in [
            "acme/shared",
            "acme/shared@v1.2.0",
            "acme/shared@release/2026",
        ] {
            assert!(names_the_registry(reference), "{reference}");
        }
        for reference in [
            "",
            "shared",
            "/work/shared",
            "./shared",
            "../shared",
            "a/b/c",
            "acme/",
            "/shared",
            "acme/shared@",
            " acme/shared",
        ] {
            assert!(!names_the_registry(reference), "{reference}");
        }
    }

    #[test]
    fn the_childs_parameters_inputs_and_outputs_are_read_from_its_file() {
        let tmp = folder();
        let parent = parent_and_child(tmp.path());
        let child = read_child(&parent, "../child").expect("the child reads");
        assert_eq!(child.name, "child_transform");
        assert_eq!(
            child.params,
            vec![
                ("tag".to_string(), Some("v0".to_string())),
                ("year".to_string(), None),
            ]
        );
        assert_eq!(
            child.inputs,
            vec![
                ChildInput {
                    slot: "src_csv".to_string(),
                    required: true,
                    folder: false,
                },
                ChildInput {
                    slot: "extras".to_string(),
                    required: false,
                    folder: true,
                },
            ]
        );
        assert_eq!(child.outputs, vec!["build/out.csv", "build/parts/"]);
    }

    #[test]
    fn a_reference_the_form_cannot_read_gives_no_child() {
        let tmp = folder();
        let parent = parent_and_child(tmp.path());
        for reference in [
            "",
            "acme/shared",
            "acme/shared@v1.2.0",
            "../missing",
            "child",
            " ../child",
            "../",
        ] {
            assert_eq!(read_child(&parent, reference), None, "{reference:?}");
        }
        // A folder whose Protocol file is not a Protocol file.
        write(&tmp.path().join("broken"), "arcform.yaml", "steps: [\n");
        assert_eq!(read_child(&parent, "../broken"), None);
    }

    #[test]
    fn the_child_is_read_again_when_its_file_changes() {
        let tmp = folder();
        let parent = parent_and_child(tmp.path());
        assert_eq!(
            read_child(&parent, "../child").map(|c| c.params.len()),
            Some(2)
        );
        // A longer file, so the reading is taken again whatever the clock says.
        write(
            &tmp.path().join("child"),
            "arcform.yaml",
            &CHILD.replace("  year: {}\n", "  year: {}\n  region:\n    default: all\n"),
        );
        assert_eq!(
            read_child(&parent, "../child").map(|c| c.params.len()),
            Some(3)
        );
        std::fs::remove_file(tmp.path().join("child/arcform.yaml")).expect("remove");
        assert_eq!(read_child(&parent, "../child"), None);
    }

    #[test]
    fn a_filled_draft_passes_arcs_check_and_the_slots() {
        let tmp = folder();
        let parent = parent_and_child(tmp.path());
        let draft = filled(&parent);
        assert_eq!(arc_passes(&draft), Ok(()));
        assert_eq!(sentences(&draft, &parent), Vec::new());
        // The outputs were filled with each declared path at its own place.
        assert_eq!(
            entries(&draft, "outputs"),
            vec![
                ("build/out.csv".to_string(), "build/out.csv".to_string()),
                ("build/parts/".to_string(), "build/parts/".to_string()),
            ]
        );
    }

    #[test]
    fn a_missing_required_input_and_a_parameter_with_no_default_are_faults() {
        let tmp = folder();
        let parent = parent_and_child(tmp.path());
        let mut draft = OperatorDraft::empty("run_protocol", "run_protocol@1");
        choose_protocol(&mut draft, &parent, "../child");
        assert_eq!(
            sentences(&draft, &parent),
            vec![
                (
                    "inputs".to_string(),
                    "The Protocol child_transform needs a file for its input src_csv.".to_string()
                ),
                (
                    "params".to_string(),
                    "The Protocol child_transform needs a value for year, which has no default."
                        .to_string()
                ),
            ]
        );
        // Each is cleared by its own row, and by nothing else.
        set_entry(&mut draft, "inputs", "src_csv", "data/in.csv");
        assert_eq!(sentences(&draft, &parent).len(), 1);
        assert_eq!(sentences(&draft, &parent)[0].0, "params");
        set_entry(&mut draft, "params", "year", "2026");
        assert_eq!(sentences(&draft, &parent), Vec::new());
        // A value of spaces is no value.
        set_entry(&mut draft, "params", "year", "  ");
        assert_eq!(sentences(&draft, &parent).len(), 1);
    }

    #[test]
    fn a_blank_optional_input_and_a_blank_parameter_with_a_default_are_not_faults() {
        let tmp = folder();
        let parent = parent_and_child(tmp.path());
        let draft = filled(&parent);
        // `extras` is optional and `tag` has a default: neither is in the draft.
        assert!(entries(&draft, "inputs").iter().all(|(n, _)| n != "extras"));
        assert!(entries(&draft, "params").iter().all(|(n, _)| n != "tag"));
        assert_eq!(sentences(&draft, &parent), Vec::new());
        // Emptying a row takes its name out of the step, and the last name
        // takes the mapping with it.
        let mut draft = draft;
        set_entry(&mut draft, "inputs", "extras", "data/extras/");
        set_entry(&mut draft, "inputs", "extras", "");
        assert_eq!(
            entries(&draft, "inputs"),
            vec![("src_csv".to_string(), "data/in.csv".to_string())]
        );
        set_entry(&mut draft, "inputs", "src_csv", "");
        assert!(!draft.with.contains_key("inputs"));
    }

    #[test]
    fn a_name_the_child_does_not_declare_is_a_fault_under_its_field() {
        let tmp = folder();
        let parent = parent_and_child(tmp.path());
        let mut draft = filled(&parent);
        set_entry(&mut draft, "inputs", "other_csv", "data/other.csv");
        set_entry(&mut draft, "params", "month", "12");
        set_entry(
            &mut draft,
            "outputs",
            "build/internal.csv",
            "build/internal.csv",
        );
        assert_eq!(
            sentences(&draft, &parent),
            vec![
                (
                    "inputs".to_string(),
                    "The Protocol child_transform has no input called other_csv.".to_string()
                ),
                (
                    "params".to_string(),
                    "The Protocol child_transform has no parameter called month.".to_string()
                ),
                (
                    "outputs".to_string(),
                    "The Protocol child_transform does not hand back build/internal.csv."
                        .to_string()
                ),
            ]
        );
        // The names are still in the draft and still drawn, each as a row the
        // child does not declare.
        for (key, name) in [
            ("inputs", "other_csv"),
            ("params", "month"),
            ("outputs", "build/internal.csv"),
        ] {
            let child = read_child(&parent, "../child").expect("the child reads");
            let row = rows(&draft, &child, key)
                .into_iter()
                .find(|row| row.name == name)
                .unwrap_or_else(|| panic!("a row for {name}"));
            assert!(!row.declared, "{name}");
        }
        // An output written another way arc reads as the declared one is not
        // a fault, and is the declared row's value.
        let mut draft = filled(&parent);
        set_entry(&mut draft, "outputs", "build/parts/", "");
        set_entry(&mut draft, "outputs", "./build/parts", "build/from_child/");
        assert_eq!(sentences(&draft, &parent), Vec::new());
        assert_eq!(
            held_under(&draft, "outputs", "build/parts/"),
            Some(("./build/parts".to_string(), "build/from_child/".to_string()))
        );
    }

    /// A child like [`CHILD`] with `extra` added at the top of its file.
    fn parent_and_child_with(tmp: &Path, extra: &str) -> PathBuf {
        let parent = parent_and_child(tmp);
        write(
            &tmp.join("child"),
            "arcform.yaml",
            &format!("{extra}{CHILD}"),
        );
        parent
    }

    #[test]
    fn a_parameter_a_settings_file_may_hold_is_not_a_fault() {
        for (path, read) in [
            ("config/run.env", true),
            ("./settings.env", true),
            (".env", false),
            (".env.local", false),
            ("config/.env", false),
            ("build/run.env", false),
            ("../shared.env", false),
            ("/etc/run.env", false),
            ("", false),
        ] {
            assert_eq!(read_in_the_run(path), read, "{path:?}");
        }
        // arc reads this file in the run it starts, so `year` may be set there.
        let tmp = folder();
        let parent = parent_and_child_with(tmp.path(), "dotenv: [config/run.env]\n");
        let mut draft = OperatorDraft::empty("run_protocol", "run_protocol@1");
        choose_protocol(&mut draft, &parent, "../child");
        set_entry(&mut draft, "inputs", "src_csv", "data/in.csv");
        assert_eq!(sentences(&draft, &parent), Vec::new());
        // arc leaves this one out of the run's folder, so the fault stays.
        let tmp = folder();
        let parent = parent_and_child_with(tmp.path(), "dotenv: [.env]\n");
        let mut draft = OperatorDraft::empty("run_protocol", "run_protocol@1");
        choose_protocol(&mut draft, &parent, "../child");
        set_entry(&mut draft, "inputs", "src_csv", "data/in.csv");
        assert_eq!(
            sentences(&draft, &parent),
            vec![(
                "params".to_string(),
                "The Protocol child_transform needs a value for year, which has no default."
                    .to_string()
            )]
        );
    }

    #[test]
    fn a_folder_written_without_its_slash_and_a_file_with_one_are_faults() {
        let tmp = folder();
        let parent = parent_and_child(tmp.path());
        let mut draft = filled(&parent);
        assert_eq!(sentences(&draft, &parent), Vec::new());

        // A folder input: arc refuses a path that does not end in `/`.
        set_entry(&mut draft, "inputs", "extras", "data/extras");
        assert_eq!(
            sentences(&draft, &parent),
            vec![(
                "inputs".to_string(),
                "The Protocol child_transform takes a folder for its input extras. Add a / to the end of the path."
                    .to_string()
            )]
        );
        set_entry(&mut draft, "inputs", "extras", "data/extras/");
        assert_eq!(sentences(&draft, &parent), Vec::new());
        // A file input is not asked for one.
        set_entry(&mut draft, "inputs", "src_csv", "data/in.csv");
        assert_eq!(sentences(&draft, &parent), Vec::new());

        // A folder the child hands back, landing as a file.
        set_entry(&mut draft, "outputs", "build/parts/", "build/from_child");
        assert_eq!(
            sentences(&draft, &parent),
            vec![(
                "outputs".to_string(),
                "The Protocol child_transform hands back build/parts/ as a folder. Add a / to the end of the place it lands."
                    .to_string()
            )]
        );
        set_entry(&mut draft, "outputs", "build/parts/", "build/from_child/");
        assert_eq!(sentences(&draft, &parent), Vec::new());

        // A path the child declares with no slash, landing as a folder. Before
        // the child has run in its own folder it is not known which it is, and
        // a folder must land with its slash, so the row is not faulted.
        set_entry(&mut draft, "outputs", "build/out.csv", "build/landed/");
        assert!(!tmp.path().join("child/build/out.csv").exists());
        assert_eq!(sentences(&draft, &parent), Vec::new());
        // A file the child hands back, landing as a folder.
        std::fs::create_dir_all(tmp.path().join("child/build")).expect("the folder");
        std::fs::write(tmp.path().join("child/build/out.csv"), "id\n1\n").expect("the file");
        assert_eq!(
            sentences(&draft, &parent),
            vec![(
                "outputs".to_string(),
                "The Protocol child_transform hands back build/out.csv as a file. Remove the / from the end of the place it lands."
                    .to_string()
            )]
        );
        // The row carries the fault, so it is drawn under that row.
        let child = read_child(&parent, "../child").expect("the child reads");
        assert!(row_faults(&draft, &child)
            .iter()
            .any(|fault| fault.key == "outputs" && fault.name == "build/out.csv"));
        // A path the child declares without a `/` that is a folder where the
        // child keeps it is one arc may hand back as a folder.
        std::fs::remove_file(tmp.path().join("child/build/out.csv")).expect("the file goes");
        std::fs::create_dir_all(tmp.path().join("child/build/out.csv")).expect("the folder");
        assert_eq!(sentences(&draft, &parent), Vec::new());
    }

    /// The form draws a fault under the row whose name it carries, and a
    /// declared output's row is named as the Protocol declares it.
    #[test]
    fn an_outputs_fault_is_named_as_its_row_is() {
        let tmp = folder();
        let dir = parent_and_child(tmp.path());
        let child = read_child(&dir, "../child").expect("the child reads");
        // The child declares `build/parts/`, and arc reads each of these as it.
        for spelling in ["build/parts", "./build/parts", "build//parts/"] {
            let mut draft = filled(&dir);
            draft.with.remove("outputs");
            set_entry(&mut draft, "outputs", spelling, "out/parts");
            let faults: Vec<RowFault> = row_faults(&draft, &child)
                .into_iter()
                .filter(|fault| fault.key == "outputs")
                .collect();
            assert_eq!(faults.len(), 1, "{spelling}: {faults:?}");
            assert_eq!(faults[0].name, "build/parts/", "{spelling}");
            let drawn_under: Vec<String> = rows(&draft, &child, "outputs")
                .into_iter()
                .filter(|row| row.name == faults[0].name)
                .map(|row| row.name)
                .collect();
            assert_eq!(drawn_under, vec!["build/parts/"], "{spelling}");
            assert!(!check(&draft, Some(&dir)).is_empty(), "{spelling}");
        }
    }

    /// A folder that could not be read is told from one that holds no
    /// Protocol, as the folder around a Protocol's is where the Mac App Store
    /// edition was let into the Protocol's folder alone.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_read_is_not_said_to_hold_no_protocol() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = folder();
        let around = tmp.path().join("around");
        let parent = parent_and_child(&around);
        // Searchable and not listable: the Protocol's folder is reached, and
        // the one it sits in cannot be read.
        let set = |mode: u32| {
            std::fs::set_permissions(&around, std::fs::Permissions::from_mode(mode))
                .expect("set the folder's permissions");
        };
        set(0o100);
        let found = protocol_folders(&parent);
        set(0o700);
        assert!(found.references.is_empty(), "{:?}", found.references);
        assert!(found.unread_beside);
        assert!(!found.unread_inside);
        let said = unread_sentence(found.unread_inside, found.unread_beside)
            .expect("a folder that was not read is said");
        assert!(said.contains("could not read the folder this Protocol's folder sits in"));
        assert!(said.contains("Type the Protocol's path"));
        assert!(!said.contains("holds a Protocol yet"));

        // Read, the same folders are listed and nothing is said.
        let found = protocol_folders(&parent);
        assert_eq!(found.references, vec!["../child"]);
        assert_eq!(
            unread_sentence(found.unread_inside, found.unread_beside),
            None
        );
        // A Protocol's folder that is not there is not one with no Protocol in it.
        let gone = protocol_folders(&around.join("gone"));
        assert!(gone.unread_inside && gone.unread_beside);
        assert!(unread_sentence(true, true).is_some_and(|s| s.contains("could not read")));
        assert!(unread_sentence(true, false).is_some_and(|s| s.contains("could not read")));
    }

    #[test]
    fn a_reference_the_form_cannot_read_raises_no_fault() {
        let tmp = folder();
        let parent = parent_and_child(tmp.path());
        for reference in ["acme/shared@v1.2.0", "../missing"] {
            let mut draft = OperatorDraft::empty("run_protocol", "run_protocol@1");
            choose_protocol(&mut draft, &parent, reference);
            set_entry(&mut draft, "params", "anything", "1");
            set_entry(&mut draft, "inputs", "any_slot", "data/in.csv");
            assert_eq!(sentences(&draft, &parent), Vec::new(), "{reference}");
            assert_eq!(arc_passes(&draft), Ok(()), "{reference}");
        }
        // Nor is anything checked without the Protocol's folder.
        let mut draft = OperatorDraft::empty("run_protocol", "run_protocol@1");
        choose_protocol(&mut draft, &parent, "../child");
        assert!(!sentences(&draft, &parent).is_empty());
        assert_eq!(check(&draft, None), Vec::new());
    }

    #[test]
    fn the_outputs_follow_the_chosen_protocol_until_they_are_changed() {
        let tmp = folder();
        let parent = parent_and_child(tmp.path());
        write(
            &tmp.path().join("other"),
            "arcform.yaml",
            "name: other\noutputs:\n  - build/other.csv\nsteps: []\n",
        );
        let mut draft = OperatorDraft::empty("run_protocol", "run_protocol@1");
        choose_protocol(&mut draft, &parent, "../child");
        assert_eq!(entries(&draft, "outputs").len(), 2);

        // Another Protocol: its outputs take the place of the last one's.
        choose_protocol(&mut draft, &parent, "../other");
        assert_eq!(
            entries(&draft, "outputs"),
            vec![("build/other.csv".to_string(), "build/other.csv".to_string())]
        );
        // A path half typed names no Protocol: the outputs that followed go.
        choose_protocol(&mut draft, &parent, "../oth");
        assert!(!draft.with.contains_key("outputs"));
        choose_protocol(&mut draft, &parent, "../other");
        assert_eq!(entries(&draft, "outputs").len(), 1);

        // A destination the explorer changed is kept, and reported when the
        // next Protocol does not hand that output back.
        set_entry(&mut draft, "outputs", "build/other.csv", "build/mine.csv");
        choose_protocol(&mut draft, &parent, "../child");
        assert_eq!(
            entries(&draft, "outputs"),
            vec![("build/other.csv".to_string(), "build/mine.csv".to_string())]
        );
        assert!(sentences(&draft, &parent)
            .iter()
            .any(|(key, _)| key == "outputs"));

        // Clearing the reference removes the key, so arc's check asks for it.
        choose_protocol(&mut draft, &parent, "");
        assert!(!draft.with.contains_key("protocol"));
        assert!(arc_passes(&draft).is_err());
    }

    #[test]
    fn the_folders_offered_are_those_inside_and_beside_that_hold_a_protocol() {
        let tmp = folder();
        let parent = parent_and_child(tmp.path());
        for file in [
            "parent/checks/arcform.yaml",
            "parent/alpha/arcform.yaml",
            "parent/build/arcform.yaml",
            "parent/db/arcform.yaml",
            "parent/.hidden/arcform.yaml",
            "parent/scripts/clean.py",
            "parent/checks/deeper/arcform.yaml",
            "shared/arcform.yaml",
            "notes/readme.md",
            ".cache/arcform.yaml",
        ] {
            write(tmp.path(), file, "name: x\nsteps: []\n");
        }
        let found = protocol_folders(&parent);
        assert_eq!(
            found.references,
            vec!["./alpha", "./checks", "../child", "../shared"]
        );
        assert!(!found.cut_short);
        // Each reference offered is one arc takes.
        for reference in &found.references {
            let mut draft = OperatorDraft::empty("run_protocol", "run_protocol@1");
            choose_protocol(&mut draft, &parent, reference);
            assert_eq!(arc_passes(&draft), Ok(()), "{reference}");
        }
    }

    #[test]
    fn a_look_cut_short_does_not_say_there_is_no_protocol() {
        let tmp = folder();
        let parent = tmp.path().join("parent");
        write(&parent, "arcform.yaml", "name: parent\nsteps: []\n");
        let bound = 8;
        for n in 0..(bound + 4) {
            write(&parent, &format!("data{n:02}/part.csv"), "x");
        }
        let found = protocol_folders_within(&parent, bound);
        assert!(found.references.is_empty());
        assert!(found.cut_short);
        assert!(!no_folders_sentence(found.cut_short).contains("holds a Protocol yet"));
        let found = protocol_folders(&parent);
        assert!(found.references.is_empty());
        assert!(!found.cut_short);
        assert!(no_folders_sentence(found.cut_short).contains("holds a Protocol yet"));
    }

    #[test]
    fn the_rows_are_the_childs_declarations_in_its_files_order() {
        let tmp = folder();
        let parent = parent_and_child(tmp.path());
        let child = read_child(&parent, "../child").expect("the child reads");
        let draft = filled(&parent);
        let names = |key: &str| -> Vec<(String, String, String)> {
            rows(&draft, &child, key)
                .into_iter()
                .map(|row| (row.name, row.note, row.hint))
                .collect()
        };
        assert_eq!(
            names("params"),
            vec![
                ("tag".to_string(), String::new(), "v0".to_string()),
                (
                    "year".to_string(),
                    String::new(),
                    "Needs a value".to_string()
                ),
            ]
        );
        assert_eq!(
            names("inputs"),
            vec![
                (
                    "src_csv".to_string(),
                    "file, required".to_string(),
                    "A file in this Protocol's folder".to_string()
                ),
                (
                    "extras".to_string(),
                    "folder, optional".to_string(),
                    "A folder in this Protocol's folder, ending in /".to_string()
                ),
            ]
        );
        assert_eq!(
            names("outputs")
                .into_iter()
                .map(|(name, _, _)| name)
                .collect::<Vec<_>>(),
            vec!["build/out.csv", "build/parts/"]
        );
        // A child that declares nothing for a field says so.
        let bare = Child {
            name: "bare".to_string(),
            ..Child::default()
        };
        assert!(rows(&draft, &bare, "params").iter().all(|r| !r.declared));
        let empty = OperatorDraft::empty("run_protocol", "run_protocol@1");
        assert!(rows(&empty, &bare, "inputs").is_empty());
        assert_eq!(
            no_rows_sentence(&bare, "inputs"),
            "The Protocol bare takes no inputs."
        );
    }

    #[test]
    fn the_step_is_named_for_the_protocol_it_runs() {
        let mut draft = OperatorDraft::empty("run_protocol", "run_protocol@1");
        assert_eq!(step_name(&draft), "run_protocol");
        for (reference, name) in [
            ("./checks", "run_checks"),
            ("../Shared Rules/", "run_shared_rules"),
            ("../", "run_protocol"),
            ("acme/hts_outline", "run_hts_outline"),
            ("acme/hts_outline@v1.2.0", "run_hts_outline"),
        ] {
            draft
                .with
                .insert("protocol".to_string(), serde_json::json!(reference));
            assert_eq!(step_name(&draft), name, "{reference}");
        }
    }

    #[test]
    fn the_slot_starts_on_a_protocol_in_shape_and_runs_in_either_edition() {
        assert_eq!(UI.op_name, "run_protocol");
        assert_eq!(UI.op_ref, "run_protocol@1");
        assert_eq!(UI.verb, "op-run-protocol");
        assert_eq!(UI.stage, Stage::Shape);
        assert_eq!(UI.start, OperatorStart::Protocol);
        assert!(!UI.full_edition);
        assert!(UI.check.is_some());
        assert!(arc::words::of("run_protocol").is_some());
        let description = crate::operation::OperatorDescription {
            long_name: "run_protocol".to_string(),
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
        };
        let tmp = folder();
        let parent = parent_and_child(tmp.path());
        let begin = OperatorBegin {
            table: None,
            column: None,
            columns: &[],
            facts: &[],
            taken: &[],
            protocol_name: None,
            protocol_dir: Some(&parent),
            description: &description,
        };
        assert!(defaults(&begin).is_empty(), "no Protocol is chosen for you");
    }
}
