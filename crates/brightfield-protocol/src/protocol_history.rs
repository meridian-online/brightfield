//! **A Protocol's own versions**: what changed in its steps between two of
//! them, and putting the folder back to one.
//!
//! arc keeps each version of `arcform.yaml` in the same store as a chart's, so
//! [`HistoryStore::versions`] lists them; this module says what a version did to
//! the steps ([`steps_changed`]) and steps the Protocol back
//! ([`HistoryStore::step_protocol_back`]).
//!
//! **A step's SQL goes back with it.** `arcform.yaml` names a step's SQL file and
//! does not hold it, so an older version read against today's files could name a
//! file since deleted, or run a statement since rewritten. The store keeps a
//! file's text each time arc rewrites it, and [`HistoryStore::keep_step_sql`]
//! keeps it before a removal deletes it, so each file is put back as it stood
//! when the version was recorded ([`text_at`]).
//!
//! **Nothing is lost by a step back.** What it replaces is recorded first, the
//! steps before the SQL, so stepping back again to that version undoes it.

use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use arc::spec::MANIFEST_FILENAME;
use serde_yaml::Value;

use crate::chart_history::{HistoryKind, HistoryStore, LocalHistory};

/// How a step changed between two versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepMove {
    /// It is in the newer only.
    Added,
    /// It is in the older only.
    Removed,
    /// It is in both and reads differently.
    Changed,
}

/// What changed from the Protocol text `before` to `after`: each step added or
/// changed in the newer's order, then those removed, and whether anything else
/// in the file reads differently. `None` when either text does not read.
#[must_use]
pub fn steps_changed(before: &str, after: &str) -> Option<(Vec<(String, StepMove)>, bool)> {
    let mut old: Value = serde_yaml::from_str(before).ok()?;
    let mut new: Value = serde_yaml::from_str(after).ok()?;
    let (was, is) = (take_steps(&mut old), take_steps(&mut new));
    let mut moves = Vec::new();
    for (name, step) in &is {
        match was.iter().find(|(n, _)| n == name) {
            None => moves.push((name.clone(), StepMove::Added)),
            Some((_, old)) if old != step => moves.push((name.clone(), StepMove::Changed)),
            Some(_) => {}
        }
    }
    for (name, _) in &was {
        if !is.iter().any(|(n, _)| n == name) {
            moves.push((name.clone(), StepMove::Removed));
        }
    }
    let kept = |of: &[(String, Value)], among: &[(String, Value)]| -> Vec<String> {
        of.iter()
            .map(|(name, _)| name.clone())
            .filter(|name| among.iter().any(|(n, _)| n == name))
            .collect()
    };
    let reordered = kept(&was, &is) != kept(&is, &was);
    Some((moves, old != new || reordered))
}

/// `manifest`'s steps by name, taken out of it.
fn take_steps(manifest: &mut Value) -> Vec<(String, Value)> {
    let steps = manifest
        .as_mapping_mut()
        .and_then(|map| map.remove("steps"))
        .and_then(|steps| steps.as_sequence().cloned())
        .unwrap_or_default();
    steps
        .into_iter()
        .map(|step| {
            let name = step.get("name").and_then(Value::as_str).unwrap_or_default();
            (name.to_owned(), step)
        })
        .collect()
}

/// The names of the steps in the Protocol text `text`, in order, or `None` when
/// it does not read.
#[must_use]
pub fn step_names(text: &str) -> Option<Vec<String>> {
    let mut manifest: Value = serde_yaml::from_str(text).ok()?;
    Some(
        take_steps(&mut manifest)
            .into_iter()
            .map(|(name, _)| name)
            .collect(),
    )
}

/// Each step's SQL file in the Protocol text `text`, with the step's name: only
/// files inside the folder, which are the Protocol's own.
fn sql_files(text: &str) -> Vec<(String, PathBuf)> {
    let Ok(mut manifest) = serde_yaml::from_str::<Value>(text) else {
        return Vec::new();
    };
    take_steps(&mut manifest)
        .into_iter()
        .flat_map(|(name, step)| {
            ["sql", "check", "measure"]
                .into_iter()
                .filter_map(|key| step.get(key).and_then(Value::as_str))
                .map(PathBuf::from)
                .filter(|file| {
                    file.components()
                        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
                })
                .map(|file| (name.clone(), file))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// **The text `file` held at `at`**, as far as the store tells, or `None` when
/// the store holds none of it.
///
/// The store records what a write replaces and what it writes. So the first
/// entry after `at` is, when it is a text replaced, the text held at `at`;
/// otherwise it is the newest one recorded by then. With no entry after `at` the
/// file has not been written since, and it holds the text itself (`now`); a file
/// since deleted held the last text recorded.
fn text_at(
    history: &LocalHistory,
    file: &Path,
    at: SystemTime,
    now: Option<&str>,
) -> Result<Option<String>, String> {
    let entries = match history.entries_for_file(file) {
        Ok(entries) => entries,
        // Its folder is gone, so the store cannot say which file it is.
        Err(_) if now.is_none() => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let after = entries
        .iter()
        .position(|e| e.at > at || (e.at == at && e.kind == HistoryKind::Checkpoint));
    let entry = match after {
        Some(i) if entries[i].kind == HistoryKind::Checkpoint => Some(&entries[i]),
        Some(i) => i.checked_sub(1).map(|i| &entries[i]),
        None if now.is_none() => entries.last(),
        None => None,
    };
    match entry {
        Some(entry) => history
            .read_for_file(file, &entry.id)
            .map(Some)
            .map_err(|e| e.to_string()),
        None => Ok(now.map(str::to_owned)),
    }
}

/// Write `text` as `file`, whole or not at all.
fn write_whole(file: &Path, text: &str) -> Result<(), String> {
    let said = |e: std::io::Error| format!("{} cannot be written: {e}", file.display());
    let mut aside = file.as_os_str().to_owned();
    aside.push(format!(".{}.tmp", std::process::id()));
    let aside = PathBuf::from(aside);
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).map_err(said)?;
    }
    std::fs::write(&aside, text)
        .and_then(|()| std::fs::rename(&aside, file))
        .map_err(|e| {
            let _ = std::fs::remove_file(&aside);
            said(e)
        })
}

impl HistoryStore {
    /// **Keep the SQL of the step `name`** of the Protocol in `dir`, ahead of a
    /// removal that deletes its file, so a step back can bring the step back
    /// whole. A step with no SQL file keeps nothing.
    ///
    /// # Errors
    ///
    /// Why the store could not keep it.
    pub fn keep_step_sql(&self, dir: &Path, name: &str) -> Result<(), String> {
        let Ok(manifest) = std::fs::read_to_string(dir.join(MANIFEST_FILENAME)) else {
            return Ok(());
        };
        let history = self.open().map_err(|e| e.reason().to_owned())?;
        for (_, file) in sql_files(&manifest).iter().filter(|(step, _)| step == name) {
            let file = dir.join(file);
            if let Ok(text) = std::fs::read_to_string(&file) {
                history
                    .record_checkpoint_for_file(&file, &text)
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    /// **Step the Protocol in `dir` back to its version `id`**: `arcform.yaml`
    /// as the version holds it, and each step's SQL file as it stood then.
    ///
    /// Everything is read and checked before anything is written. What is
    /// replaced is recorded as a version first, so this can be undone the same
    /// way. A SQL file only the replaced steps named is deleted, as removing its
    /// step deletes it.
    ///
    /// # Errors
    ///
    /// Why it was not stepped back, in a sentence: the version cannot be read or
    /// no longer loads, a step's SQL is no longer kept, or a file cannot be
    /// written.
    pub fn step_protocol_back(&self, dir: &Path, id: &str) -> Result<(), String> {
        let history = self.open().map_err(|e| e.reason().to_owned())?;
        let said = |e: arc::spec::Error| e.to_string();
        let entries = history.entries(dir).map_err(said)?;
        let at = entries
            .iter()
            .find(|entry| entry.id == id)
            .ok_or("This version's text is not kept on this machine.")?
            .at;
        let text = history.read(dir, id).map_err(said)?;
        crate::parse_manifest_str(&text)
            .map_err(|e| format!("This version's steps can no longer be read: {e}"))?;

        let mut writes: Vec<(PathBuf, Option<String>, String)> = Vec::new();
        for (step, inside) in sql_files(&text) {
            let file = dir.join(&inside);
            let now = std::fs::read_to_string(&file).ok();
            let then = text_at(&history, &file, at, now.as_deref())?.ok_or_else(|| {
                format!(
                    "The SQL of its step {step}, {}, is gone and no copy of it was kept.",
                    inside.display()
                )
            })?;
            if now.as_ref() != Some(&then) {
                writes.push((file, now, then));
            }
        }

        let manifest = dir.join(MANIFEST_FILENAME);
        let replaced = std::fs::read_to_string(&manifest)
            .map_err(|e| format!("{} cannot be read: {e}", manifest.display()))?;
        // The steps are recorded before any SQL is, so the SQL replaced here is
        // what a step back to them finds first after them.
        history.record_checkpoint(dir, &replaced).map_err(said)?;
        for (file, now, then) in &writes {
            if let Some(now) = now {
                history
                    .record_checkpoint_for_file(file, now)
                    .map_err(said)?;
            }
            write_whole(file, then)?;
            history
                .record_save_unmerged_for_file(file, then)
                .map_err(said)?;
        }
        history.restore(dir, id).map_err(said)?;

        let kept: Vec<PathBuf> = sql_files(&text).into_iter().map(|(_, f)| f).collect();
        for (_, inside) in sql_files(&replaced) {
            if kept.contains(&inside) {
                continue;
            }
            let file = dir.join(&inside);
            let Ok(now) = std::fs::read_to_string(&file) else {
                continue;
            };
            // One the store cannot keep is left where it is.
            if history.record_checkpoint_for_file(&file, &now).is_ok() {
                let _ = std::fs::remove_file(&file);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A Protocol's folder and a store of its own, removed at the end.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "bf-protocol-history-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(dir.join("p/models")).unwrap();
            Self(dir)
        }

        fn dir(&self) -> PathBuf {
            self.0.join("p")
        }

        fn store(&self) -> HistoryStore {
            HistoryStore::At(self.0.join("history"))
        }

        /// Write the Protocol as holding `steps`, and record it as a save.
        fn save(&self, steps: &[&str]) -> String {
            let text = manifest(steps);
            std::fs::write(self.dir().join(MANIFEST_FILENAME), &text).unwrap();
            let history = self.store().open().unwrap();
            let entry = history.record_save_unmerged(&self.dir(), &text).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(3));
            entry.expect("a version").id
        }

        fn sql(&self, step: &str) -> PathBuf {
            self.dir().join(format!("models/{step}.sql"))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn manifest(steps: &[&str]) -> String {
        let mut text = "name: orders\nengine: duckdb\nsteps:\n".to_owned();
        for step in steps {
            text.push_str(&format!("  - name: {step}\n    sql: models/{step}.sql\n"));
        }
        text
    }

    #[test]
    fn a_change_names_the_steps_added_changed_and_removed() {
        let (moves, beyond) =
            steps_changed(&manifest(&["a", "b"]), &manifest(&["a", "c"])).unwrap();
        assert_eq!(
            moves,
            [
                ("c".to_owned(), StepMove::Added),
                ("b".to_owned(), StepMove::Removed)
            ]
        );
        assert!(!beyond);
        let edited = manifest(&["a"]).replace("models/a.sql", "models/z.sql");
        let (moves, _) = steps_changed(&manifest(&["a"]), &edited).unwrap();
        assert_eq!(moves, [("a".to_owned(), StepMove::Changed)]);
        let (moves, beyond) =
            steps_changed(&manifest(&["a", "b"]), &manifest(&["b", "a"])).unwrap();
        assert!(moves.is_empty() && beyond, "a new order is a change");
    }

    #[test]
    fn a_removed_step_comes_back_with_its_sql_and_goes_again() {
        let s = Scratch::new();
        std::fs::write(s.sql("a"), "SELECT 1").unwrap();
        std::fs::write(s.sql("b"), "SELECT 2").unwrap();
        let both = s.save(&["a", "b"]);
        s.store().keep_step_sql(&s.dir(), "b").unwrap();
        let one = s.save(&["a"]);
        std::fs::remove_file(s.sql("b")).unwrap();

        s.store().step_protocol_back(&s.dir(), &both).unwrap();
        let now = std::fs::read_to_string(s.dir().join(MANIFEST_FILENAME)).unwrap();
        assert_eq!(now, manifest(&["a", "b"]));
        assert_eq!(std::fs::read_to_string(s.sql("b")).unwrap(), "SELECT 2");

        s.store().step_protocol_back(&s.dir(), &one).unwrap();
        let now = std::fs::read_to_string(s.dir().join(MANIFEST_FILENAME)).unwrap();
        assert_eq!(now, manifest(&["a"]));
        assert!(!s.sql("b").exists(), "a file no step names was left behind");
    }

    #[test]
    fn a_rewritten_steps_sql_goes_back_to_what_it_was_then_and_forward_again() {
        let s = Scratch::new();
        std::fs::write(s.sql("a"), "SELECT 1").unwrap();
        let first = s.save(&["a"]);
        let history = s.store().open().unwrap();
        history
            .record_checkpoint_for_file(&s.sql("a"), "SELECT 1")
            .unwrap();
        std::fs::write(s.sql("a"), "SELECT 10").unwrap();
        history
            .record_save_unmerged_for_file(&s.sql("a"), "SELECT 10")
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(3));
        std::fs::write(s.sql("b"), "SELECT 2").unwrap();
        let second = s.save(&["a", "b"]);

        s.store().step_protocol_back(&s.dir(), &first).unwrap();
        assert_eq!(std::fs::read_to_string(s.sql("a")).unwrap(), "SELECT 1");
        s.store().step_protocol_back(&s.dir(), &second).unwrap();
        assert_eq!(std::fs::read_to_string(s.sql("a")).unwrap(), "SELECT 10");
        assert_eq!(std::fs::read_to_string(s.sql("b")).unwrap(), "SELECT 2");
    }

    #[test]
    fn a_version_whose_sql_was_not_kept_is_refused_and_nothing_is_written() {
        let s = Scratch::new();
        std::fs::write(s.sql("a"), "SELECT 1").unwrap();
        std::fs::write(s.sql("b"), "SELECT 2").unwrap();
        let both = s.save(&["a", "b"]);
        s.save(&["a"]);
        std::fs::remove_file(s.sql("b")).unwrap();
        let why = s.store().step_protocol_back(&s.dir(), &both).unwrap_err();
        assert!(why.contains("step b"), "{why}");
        let now = std::fs::read_to_string(s.dir().join(MANIFEST_FILENAME)).unwrap();
        assert_eq!(now, manifest(&["a"]));
    }
}
