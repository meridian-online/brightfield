//! **The one way the window writes a manifest key that is not an operation's.**
//!
//! arc records operations, operators and SQL as whole steps, each through its
//! own command. Everything else a manifest holds (a step's retry, a
//! `command:` step, a hook) is written here, as a list of arc's own edits.
//! arc splices each into the file's bytes, so comments, key order and quoting
//! outside the edit are kept, checks the result with the loader `arc run`
//! uses, and writes it whole or not at all. The state it replaces is kept in
//! the Protocol's history, and one [`write()`] is one version however many
//! edits it holds.
//!
//! This calls arc's library rather than `arc edit-protocol`, which takes one
//! edit a call: a retry of two keys would be two versions, and a refusal of
//! the second would leave the first written.

use std::path::Path;

use arc::spec::{PathPart, SpecEdit};
use brightfield_protocol::HistoryStore;

/// The path of `keys` in the step named `step`. arc finds the step by its name
/// in the text it edits, so a step another writer moved is still the one edited.
#[must_use]
pub fn step_path(step: &str, keys: &[&str]) -> Vec<PathPart> {
    step_path_in(None, step, keys)
}

/// The path of `keys` in the step named `step`, nested under `block` when
/// `block` is `Some` (`steps[name=<block>].steps[name=<step>].<keys>`).
#[must_use]
pub fn step_path_in(block: Option<&str>, step: &str, keys: &[&str]) -> Vec<PathPart> {
    let mut path = match block {
        Some(block) => vec![
            PathPart::from("steps"),
            PathPart::Named(block.to_string()),
            PathPart::from("steps"),
            PathPart::Named(step.to_string()),
        ],
        None => vec![PathPart::from("steps"), PathPart::Named(step.to_string())],
    };
    path.extend(keys.iter().map(|key| PathPart::from(*key)));
    path
}

/// **Apply `edits` to the Protocol in `dir`**, in order, as one write, keeping
/// the state it replaces in `history`. `None` keeps no version, as in a window
/// that was given no history. No edits write nothing. Runs nothing.
///
/// # Errors
///
/// arc's refusal, or why the history could not be opened. The file is then as
/// it was.
pub fn write(dir: &Path, edits: &[SpecEdit], history: Option<&HistoryStore>) -> Result<(), String> {
    if edits.is_empty() {
        return Ok(());
    }
    let _hold = crate::run::hold_for(dir);
    match history {
        Some(store) => {
            let snap = brightfield_protocol::protocol_history::ProtocolSnapshot::begin(store, dir);
            let history = store.open().map_err(|e| e.to_string())?;
            let res = arc::spec::edit_spec_with_history(dir, edits, &history);
            if res.is_ok() {
                snap.finish();
            }
            res
        }
        None => arc::spec::edit_spec(dir, edits),
    }
    .map(drop)
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = "# hand-written\nname: m\nengine: duckdb\nsteps:\n  # makes t\n  - name: t\n    sql: models/t.sql # the model\n";

    fn protocol() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(dir.path().join("arcform.yaml"), MANIFEST).expect("manifest writes");
        dir
    }

    fn text(dir: &Path) -> String {
        std::fs::read_to_string(dir.join("arcform.yaml")).expect("manifest reads")
    }

    #[test]
    fn a_command_step_and_a_hook_are_one_version_and_keep_the_rest_of_the_file() {
        let dir = protocol();
        let store = HistoryStore::At(dir.path().join("history"));
        let edits = [
            SpecEdit::Append {
                path: vec!["steps".into()],
                item: "  - name: tidy\n    command: echo tidy\n".to_string(),
            },
            SpecEdit::Add {
                path: Vec::new(),
                key: "hooks".to_string(),
                value: String::new(),
            },
            SpecEdit::Add {
                path: vec!["hooks".into()],
                key: "on_failure".to_string(),
                value: "{name: tell, command: echo failed}".to_string(),
            },
        ];
        write(dir.path(), &edits, Some(&store)).expect("arc takes the edits");

        let after = text(dir.path());
        assert!(
            after.starts_with(MANIFEST.trim_end()),
            "what stood before is kept byte for byte: {after}"
        );
        let manifest = brightfield_protocol::parse_manifest_str(&after).expect("loads");
        assert_eq!(
            manifest.top_level_steps()[1].command.as_deref(),
            Some("echo tidy")
        );
        assert_eq!(
            manifest
                .hooks
                .on_failure
                .and_then(|step| step.command)
                .as_deref(),
            Some("echo failed")
        );

        let history = store.open().expect("history opens");
        let versions = history.entries(dir.path()).expect("history lists");
        assert_eq!(
            versions.len(),
            2,
            "the state replaced and the state written"
        );
    }

    #[test]
    fn a_refused_edit_writes_none_of_them() {
        let dir = protocol();
        let edits = [
            SpecEdit::Add {
                path: step_path("t", &[]),
                key: "timeout_sec".to_string(),
                value: "5".to_string(),
            },
            SpecEdit::Delete {
                path: step_path("no_such_step", &[]),
            },
        ];
        let why = write(dir.path(), &edits, None).expect_err("no such step");
        assert!(why.contains("no_such_step"), "{why}");
        assert_eq!(text(dir.path()), MANIFEST);
    }
}
