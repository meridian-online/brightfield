//! **The parameters a Protocol declares, and the values its next run is given.**
//!
//! A manifest's `params:` names values a run can be started with. The
//! inspector's Run parameters section draws a field for each, and every `arc`
//! call that runs the Protocol, or asks what a run of it would do, passes what
//! the fields hold as `--param`.
//!
//! **The values are kept by folder, for the process**, and not on the window.
//! Run is one of several ways a Protocol is run (opening, reloading and saving
//! a model each run it too), and they all write one database. If one of them
//! ran without the values, it would make the tables again from the defaults
//! while the fields said otherwise. So [`crate::run::Run`] reads them here for
//! the folder it runs, whoever asked. They are not written to the Protocol:
//! its defaults are its author's, and a value is for this sitting.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing};

use crate::design::Mode;
use crate::protocol::ui_font;

/// The values of one Protocol's parameters, by name.
type Values = BTreeMap<String, String>;

static GIVEN: Mutex<BTreeMap<PathBuf, Values>> = Mutex::new(BTreeMap::new());

fn given_by_folder() -> MutexGuard<'static, BTreeMap<PathBuf, Values>> {
    GIVEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One folder under one name, however its path was spelled.
fn key(dir: &Path) -> PathBuf {
    dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf())
}

/// The values given for the Protocol in `dir`.
#[must_use]
pub fn given(dir: &Path) -> BTreeMap<String, String> {
    given_by_folder()
        .get(&key(dir))
        .cloned()
        .unwrap_or_default()
}

/// Give the parameter `name` of the Protocol in `dir` the value `value` for its
/// next runs. An empty value takes it back, so the run uses the default.
pub fn give(dir: &Path, name: &str, value: &str) {
    let mut folders = given_by_folder();
    let values = folders.entry(key(dir)).or_default();
    if value.is_empty() {
        values.remove(name);
    } else {
        values.insert(name.to_string(), value.to_string());
    }
}

/// `--param NAME=VALUE` for each value given for the Protocol in `dir`.
#[must_use]
pub fn args(dir: &Path) -> Vec<String> {
    given(dir)
        .into_iter()
        .flat_map(|(name, value)| ["--param".to_string(), format!("{name}={value}")])
        .collect()
}

/// The values of a Protocol lent to a copy of its folder, until this drops.
#[must_use = "the copy has the values only while this is held"]
pub struct Lent(PathBuf);

/// **Give the copy at `copy` the values of the Protocol in `dir`**, for a
/// preview that runs a scratch copy and must run it as the Protocol would run.
pub fn lend(dir: &Path, copy: &Path) -> Lent {
    let values = given(dir);
    let copy = key(copy);
    given_by_folder().insert(copy.clone(), values);
    Lent(copy)
}

impl Drop for Lent {
    fn drop(&mut self) {
        given_by_folder().remove(&self.0);
    }
}

/// One declared parameter, as the section draws it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParamField {
    /// Its name in the manifest.
    pub name: String,
    /// Its default, or `None` when it declares no default.
    pub default: Option<String>,
    /// The value given for the next run, empty for none.
    pub value: String,
    /// The value the last recorded run used.
    pub last: Option<String>,
}

/// A change to a field: the parameter's name and the text it now holds.
pub type ParamEdit = (String, String);

/// The id of the field for the parameter `name`.
#[must_use]
pub fn field_id(name: &str) -> egui::Id {
    egui::Id::new(("run-parameter", name))
}

/// What a parameter's field says beneath it.
fn note(field: &ParamField) -> String {
    let unset = match &field.default {
        Some(_) => "Leave empty to use the Protocol's own value.",
        None => "A run needs a value, here or in the Protocol's .env file.",
    };
    match &field.last {
        Some(last) => format!("{unset} The last run used {last}."),
        None => unset.to_string(),
    }
}

/// Draw a field for each of `fields`, and answer the one typed in this frame.
pub fn draw(ui: &mut egui::Ui, fields: &[ParamField], mode: Mode) -> Option<ParamEdit> {
    let sem = semantic(mode.is_dark());
    let muted = chrome::colour(sem.text.muted);
    let mut edit = None;
    for (at, field) in fields.iter().enumerate() {
        if at > 0 {
            ui.add_space(spacing::SPACE_4);
        }
        ui.label(
            egui::RichText::new(&field.name)
                .font(ui_font())
                .color(chrome::colour(sem.text.secondary)),
        );
        let mut value = field.value.clone();
        let hint = field.default.as_deref().unwrap_or("Needs a value");
        let typed = egui::TextEdit::singleline(&mut value)
            .id(field_id(&field.name))
            .font(ui_font())
            .text_color(chrome::colour(sem.text.primary))
            .hint_text(hint.to_owned())
            .desired_width(f32::INFINITY)
            .show(ui)
            .response
            .changed();
        if typed {
            edit = Some((field.name.clone(), value));
        }
        ui.label(
            egui::RichText::new(note(field))
                .font(ui_font())
                .color(muted),
        );
    }
    edit
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_kept_for_its_folder_and_an_empty_one_takes_it_back() {
        let one = tempfile::tempdir().expect("temp dir");
        let other = tempfile::tempdir().expect("temp dir");
        give(one.path(), "region", "south = east");
        give(one.path(), "year", "2024");
        assert_eq!(
            args(one.path()),
            ["--param", "region=south = east", "--param", "year=2024"]
        );
        assert!(args(other.path()).is_empty(), "another folder has none");

        give(one.path(), "region", "");
        assert_eq!(args(one.path()), ["--param", "year=2024"]);
    }

    #[test]
    fn a_copy_has_the_values_only_while_they_are_lent() {
        let protocol = tempfile::tempdir().expect("temp dir");
        let copy = tempfile::tempdir().expect("temp dir");
        give(protocol.path(), "region", "south");
        let lent = lend(protocol.path(), copy.path());
        assert_eq!(args(copy.path()), ["--param", "region=south"]);
        drop(lent);
        assert!(args(copy.path()).is_empty());
        assert_eq!(args(protocol.path()), ["--param", "region=south"]);
    }
}
