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
//! keeps it before a removal deletes it, so each file can be put back
//! ([`text_at`]).
//!
//! **A version's SQL is what it last held**, just before the next version. A
//! step's SQL can be rewritten with no change to `arcform.yaml`, which records
//! no version, so the SQL as the version began would leave that edit in none.
//!
//! **A step back can be undone.** What it replaces is recorded first, SQL and
//! steps, and the Protocol stepped back to is recorded as a version after it.

use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use arc::spec::{HistoryEntry, MANIFEST_FILENAME};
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

/// How long before a version its own writes of a step's SQL may land: arc
/// rewrites the SQL first and the step's settings straight after.
const ONE_WRITE: Duration = Duration::from_secs(1);

/// How long after a version its own SQL may be recorded: a step back records
/// what it put back straight after the version.
const OWN_SQL: Duration = Duration::from_millis(50);

/// When a version stops being the Protocol: the version after it, or `None` for
/// the newest, which still is.
struct Until {
    /// The Protocol text the next version holds.
    next: String,
    /// When the next version was recorded.
    at: SystemTime,
    /// The versions after, oldest first, the next one among them.
    later: Vec<(SystemTime, String)>,
}

impl Until {
    /// What ends the version at `entries[i]`.
    fn of(
        history: &LocalHistory,
        dir: &Path,
        entries: &[HistoryEntry],
        i: usize,
    ) -> Result<Option<Self>, String> {
        let mut later = Vec::new();
        for entry in &entries[i + 1..] {
            let text = history.read(dir, &entry.id).map_err(|e| e.to_string())?;
            later.push((entry.at, text));
        }
        Ok(later
            .first()
            .cloned()
            .map(|(at, next)| Self { next, at, later }))
    }

    /// When the version's `step` stops reading `inside` as the version has it.
    /// A write that changes the step's settings too is the next version's, and
    /// what was written as the version `began` is its own.
    fn ends(&self, text: &str, step: &str, began: SystemTime) -> SystemTime {
        let settings = |text: &str| {
            let mut manifest: Value = serde_yaml::from_str(text).ok()?;
            take_steps(&mut manifest)
                .into_iter()
                .find_map(|(name, settings)| (name == step).then_some(settings))
        };
        match (settings(text), settings(&self.next)) {
            (Some(was), Some(is)) if was != is => {
                let write = self.at.checked_sub(ONE_WRITE).unwrap_or(self.at);
                write.max(began + OWN_SQL).min(self.at)
            }
            _ => self.at,
        }
    }

    /// When a later version stops naming the SQL file `inside`, if one does.
    fn gone(&self, inside: &Path) -> Option<Gone> {
        let named = |text: &str| sql_files(text).iter().any(|(_, file)| file == inside);
        let i = self.later.iter().position(|(_, text)| !named(text))?;
        Some(Gone {
            at: self.later[i].0,
            again: self.later[i..].iter().any(|(_, text)| named(text)),
        })
    }

    /// The steps `text` holds, other than `step`, that the next version does not.
    fn dropped(&self, text: &str, step: &str) -> Vec<String> {
        let next = step_names(&self.next).unwrap_or_default();
        step_names(text)
            .unwrap_or_default()
            .into_iter()
            .filter(|name| name != step && !next.contains(name))
            .collect()
    }
}

/// When the versions after one stopped naming a SQL file.
struct Gone {
    /// The first version that does not name it.
    at: SystemTime,
    /// Whether one after that names it again: a file there now is another
    /// step's.
    again: bool,
}

/// Whether `sql` reads the table `name`, as a word of it.
fn reads(sql: &str, name: &str) -> bool {
    let part = |c: char| c.is_alphanumeric() || c == '_';
    sql.match_indices(name)
        .any(|(at, _)| !sql[..at].ends_with(part) && !sql[at + name.len()..].starts_with(part))
}

/// The SQL `file` held from `since` to `until`, newest first, that reads the
/// step `name`: what a step ran with before it was rewritten to do without a
/// step the next version drops.
fn read_before(
    history: &LocalHistory,
    file: &Path,
    since: SystemTime,
    until: SystemTime,
    name: &str,
) -> Option<String> {
    let entries = history.entries_for_file(file).ok()?;
    entries
        .iter()
        .rev()
        .filter(|e| e.at >= since && e.at <= until)
        .filter_map(|e| history.read_for_file(file, &e.id).ok())
        .find(|sql| reads(sql, name))
}

/// **The text `file` held at `at`**, as far as the store tells, or `None` when
/// the store does not hold it. With `gone`, no version names the file from then,
/// and what is recorded since is not its. The file may still be there, since arc
/// takes a step out and leaves its SQL: that is its text when the store holds
/// none and no later step has taken the name.
///
/// The store records what a write replaces and what it writes. So the first
/// entry from `at` is, when it is a text replaced, the text held at `at`;
/// otherwise it is the newest one recorded before. With no entry from `at` the
/// file has not been written since, and it holds the text itself (`now`); a file
/// since deleted held the last text recorded.
fn text_at(
    history: &LocalHistory,
    file: &Path,
    at: SystemTime,
    gone: Option<&Gone>,
    now: Option<&str>,
) -> Result<Option<String>, String> {
    let on_disk = now.filter(|_| gone.is_none_or(|gone| !gone.again));
    let now = now.filter(|_| gone.is_none());
    let mut entries = match history.entries_for_file(file) {
        Ok(entries) => entries,
        // Its folder is gone, so the store cannot say which file it is.
        Err(_) if now.is_none() => return Ok(on_disk.map(str::to_owned)),
        Err(e) => return Err(e.to_string()),
    };
    entries.retain(|e| gone.is_none_or(|gone| e.at <= gone.at));
    let entry = match entries.iter().position(|e| e.at >= at) {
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
        None => Ok(on_disk.map(str::to_owned)),
    }
}

/// Let the store's clock, which counts milliseconds, move on, so what is
/// recorded next is dated after what was recorded before.
fn next_moment() {
    std::thread::sleep(Duration::from_millis(2));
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
    /// replaced is recorded first and what is put back is recorded after it, so
    /// this can be undone the same way. A SQL file only the replaced steps named
    /// is deleted, as removing its step deletes it.
    ///
    /// # Errors
    ///
    /// Why it was not stepped back, in a sentence: the version cannot be read or
    /// no longer loads, a step's SQL is no longer kept, only the SQL differs from
    /// now, or a file cannot be written.
    pub fn step_protocol_back(&self, dir: &Path, id: &str) -> Result<(), String> {
        let history = self.open().map_err(|e| e.reason().to_owned())?;
        let said = |e: arc::spec::Error| e.to_string();
        let entries = history.entries(dir).map_err(said)?;
        let i = entries
            .iter()
            .position(|entry| entry.id == id)
            .ok_or("This version's text is not kept on this machine.")?;
        let text = history.read(dir, id).map_err(said)?;
        crate::parse_manifest_str(&text)
            .map_err(|e| format!("This version's steps can no longer be read: {e}"))?;
        let manifest = dir.join(MANIFEST_FILENAME);
        let replaced = std::fs::read_to_string(&manifest)
            .map_err(|e| format!("{} cannot be read: {e}", manifest.display()))?;
        let until = Until::of(&history, dir, &entries, i)?;

        let mut writes: Vec<(PathBuf, Option<String>, String)> = Vec::new();
        for (step, inside) in sql_files(&text) {
            let file = dir.join(&inside);
            let now = std::fs::read_to_string(&file).ok();
            let (at, gone) = match &until {
                Some(until) => (until.ends(&text, &step, entries[i].at), until.gone(&inside)),
                None => (SystemTime::now(), None),
            };
            let then = text_at(&history, &file, at, gone.as_ref(), now.as_deref())?;
            let mut then = then.ok_or_else(|| {
                format!(
                    "The SQL of its step {step}, {}, is gone and no copy of it was kept.",
                    inside.display()
                )
            })?;
            // SQL rewritten to do without a step the next version drops is that
            // version's, when it began with it: this one still has the step, and
            // read it.
            let mut dropped = until
                .as_ref()
                .map(|until| until.dropped(&text, &step))
                .unwrap_or_default();
            if let Some(until) = until.as_ref().filter(|_| !dropped.is_empty()) {
                let named = sql_files(&until.next).iter().any(|(_, f)| *f == inside);
                let began = until.at + OWN_SQL;
                if !named
                    || text_at(&history, &file, began, gone.as_ref(), now.as_deref())?.as_ref()
                        != Some(&then)
                {
                    dropped.clear();
                }
            }
            for name in dropped {
                if !reads(&then, &name) {
                    if let Some(sql) = read_before(&history, &file, entries[i].at, at, &name) {
                        then = sql;
                    }
                }
            }
            if now.as_ref() != Some(&then) {
                writes.push((file, now, then));
            }
        }
        // The store does not record a text the same as its newest, so the SQL
        // replaced here would be in no version.
        if text == replaced && writes.iter().any(|(_, now, _)| now.is_some()) {
            return Err(
                "Only the SQL differs between this version and now, so stepping back to it could not be undone."
                    .to_owned(),
            );
        }

        // What is replaced, all of it before the version put back.
        history.record_checkpoint(dir, &replaced).map_err(said)?;
        for (file, now, _) in &writes {
            if let Some(now) = now {
                history
                    .record_checkpoint_for_file(file, now)
                    .map_err(said)?;
            }
        }
        let kept: Vec<PathBuf> = sql_files(&text).into_iter().map(|(_, f)| f).collect();
        let mut dropped = Vec::new();
        for (_, inside) in sql_files(&replaced) {
            let file = dir.join(&inside);
            if kept.contains(&inside) || dropped.contains(&file) {
                continue;
            }
            let Ok(now) = std::fs::read_to_string(&file) else {
                continue;
            };
            // One the store cannot keep is left where it is.
            if history.record_checkpoint_for_file(&file, &now).is_ok() {
                dropped.push(file);
            }
        }
        next_moment();

        let put_back = |upto: usize| {
            for (file, now, _) in &writes[..upto] {
                let _ = match now {
                    Some(now) => write_whole(file, now),
                    None => std::fs::remove_file(file).map_err(|e| e.to_string()),
                };
            }
        };
        for (n, (file, _, then)) in writes.iter().enumerate() {
            if let Err(why) = write_whole(file, then) {
                put_back(n);
                return Err(why);
            }
        }
        if let Err(e) = history.restore(dir, id) {
            put_back(writes.len());
            return Err(said(e));
        }
        history.record_save_unmerged(dir, &text).map_err(said)?;
        next_moment();
        for (file, _, then) in &writes {
            history
                .record_save_unmerged_for_file(file, then)
                .map_err(said)?;
        }
        for file in dropped {
            let _ = std::fs::remove_file(file);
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

    /// Rewrite `step`'s SQL as arc does: what it replaces is recorded, then
    /// what it writes, and `arcform.yaml` is not touched.
    fn rewrite(s: &Scratch, step: &str, sql: &str) {
        let (file, history) = (s.sql(step), s.store().open().unwrap());
        let now = std::fs::read_to_string(&file).unwrap();
        history.record_checkpoint_for_file(&file, &now).unwrap();
        std::fs::write(&file, sql).unwrap();
        history.record_save_unmerged_for_file(&file, sql).unwrap();
        next_moment();
    }

    fn read(file: PathBuf) -> String {
        std::fs::read_to_string(file).unwrap()
    }

    #[test]
    fn a_rewritten_steps_sql_goes_back_to_what_it_was_then_and_forward_again() {
        let s = Scratch::new();
        std::fs::write(s.sql("a"), "SELECT 1").unwrap();
        let first = s.save(&["a"]);
        std::fs::write(s.sql("b"), "SELECT 2").unwrap();
        s.save(&["a", "b"]);
        rewrite(&s, "a", "SELECT 10");
        std::fs::write(s.sql("c"), "SELECT 3").unwrap();
        let third = s.save(&["a", "b", "c"]);

        s.store().step_protocol_back(&s.dir(), &first).unwrap();
        assert_eq!(read(s.sql("a")), "SELECT 1");
        s.store().step_protocol_back(&s.dir(), &third).unwrap();
        assert_eq!(read(s.sql("a")), "SELECT 10");
        assert_eq!(read(s.sql("b")), "SELECT 2");
        assert_eq!(read(s.sql("c")), "SELECT 3");
    }

    #[test]
    fn a_rewrite_with_no_version_of_its_own_survives_a_removal_and_a_step_back() {
        let s = Scratch::new();
        std::fs::write(s.sql("a"), "SELECT 1").unwrap();
        let one = s.save(&["a"]);
        std::fs::write(s.sql("b"), "SELECT 2").unwrap();
        let both = s.save(&["a", "b"]);
        rewrite(&s, "b", "SELECT 20");

        // Back past the step and forward again.
        s.store().step_protocol_back(&s.dir(), &one).unwrap();
        assert!(!s.sql("b").exists());
        s.store().step_protocol_back(&s.dir(), &both).unwrap();
        assert_eq!(read(s.sql("b")), "SELECT 20");

        // The step removed, and one of its name made since with other SQL.
        s.store().keep_step_sql(&s.dir(), "b").unwrap();
        next_moment();
        std::fs::remove_file(s.sql("b")).unwrap();
        s.save(&["a"]);
        std::fs::write(s.sql("b"), "SELECT 99").unwrap();
        s.save(&["a", "b"]);
        rewrite(&s, "b", "SELECT 100");
        s.store().step_protocol_back(&s.dir(), &both).unwrap_err();
        std::fs::write(s.sql("c"), "SELECT 3").unwrap();
        s.save(&["a", "b", "c"]);
        s.store().step_protocol_back(&s.dir(), &both).unwrap();
        assert_eq!(read(s.sql("b")), "SELECT 20", "another step's SQL");
    }

    #[test]
    fn a_rewrite_that_changes_the_steps_settings_is_the_next_versions() {
        let s = Scratch::new();
        // Each version changes the step's settings and its SQL in one write, well
        // within a second of the one before.
        let with = |extension: &str| {
            let text = format!("{}    extensions: [{extension}]\n", manifest(&["a"]));
            std::fs::write(s.dir().join(MANIFEST_FILENAME), &text).unwrap();
            let history = s.store().open().unwrap();
            let entry = history.record_save_unmerged(&s.dir(), &text).unwrap();
            std::thread::sleep(OWN_SQL * 2);
            entry.expect("a version").id
        };
        std::fs::write(s.sql("a"), "SELECT 1").unwrap();
        let first = s.save(&["a"]);
        std::thread::sleep(OWN_SQL * 2);
        rewrite(&s, "a", "SELECT 10");
        let second = with("spatial");
        rewrite(&s, "a", "SELECT 100");
        let third = with("excel");

        for (version, sql) in [
            (&second, "SELECT 10"),
            (&first, "SELECT 1"),
            (&third, "SELECT 100"),
            (&second, "SELECT 10"),
        ] {
            s.store().step_protocol_back(&s.dir(), version).unwrap();
            assert_eq!(read(s.sql("a")), sql);
        }
    }

    #[test]
    fn a_step_taken_out_with_its_sql_left_behind_comes_back_with_it() {
        let s = Scratch::new();
        std::fs::write(s.sql("a"), "SELECT 1").unwrap();
        std::fs::write(s.sql("b"), "SELECT 2").unwrap();
        let both = s.save(&["a", "b"]);
        s.save(&["a"]);
        s.store().step_protocol_back(&s.dir(), &both).unwrap();
        assert_eq!(read(s.sql("b")), "SELECT 2");
    }

    #[test]
    fn sql_rewritten_to_do_without_a_dropped_step_is_the_next_versions() {
        let s = Scratch::new();
        std::fs::write(s.sql("clean"), "SELECT trim(k) FROM raw").unwrap();
        std::fs::write(s.sql("joined"), "FROM clean JOIN raw_2").unwrap();
        let cleaned = s.save(&["clean", "joined"]);
        rewrite(&s, "joined", "FROM raw JOIN raw_2");
        s.store().keep_step_sql(&s.dir(), "clean").unwrap();
        next_moment();
        std::fs::remove_file(s.sql("clean")).unwrap();
        let plain = s.save(&["joined"]);

        s.store().step_protocol_back(&s.dir(), &cleaned).unwrap();
        assert_eq!(read(s.sql("joined")), "FROM clean JOIN raw_2");
        assert_eq!(read(s.sql("clean")), "SELECT trim(k) FROM raw");
        s.store().step_protocol_back(&s.dir(), &plain).unwrap();
        assert_eq!(read(s.sql("joined")), "FROM raw JOIN raw_2");
        assert!(reads("a.clean, x", "clean") && !reads("cleaned", "clean"));
    }

    #[test]
    fn an_edit_that_stops_reading_a_step_survives_a_step_back_past_that_step() {
        // The version stepped back to has no step `b`, then one with other SQL.
        for first_has_b in [false, true] {
            let s = Scratch::new();
            std::fs::write(s.sql("a"), "SELECT 1").unwrap();
            std::fs::write(s.sql("b"), "SELECT 0").unwrap();
            let first = s.save(if first_has_b { &["a", "b"] } else { &["a"] });
            std::thread::sleep(OWN_SQL * 2);
            std::fs::write(s.sql("x"), "SELECT 2").unwrap();
            rewrite(&s, "b", "FROM x");
            let second = s.save(&["a", "x", "b"]);
            std::thread::sleep(OWN_SQL * 2);
            rewrite(&s, "b", "FROM raw");
            for _ in 0..2 {
                s.store().step_protocol_back(&s.dir(), &first).unwrap();
                std::thread::sleep(OWN_SQL * 2);
                s.store().step_protocol_back(&s.dir(), &second).unwrap();
                assert_eq!(read(s.sql("b")), "FROM raw", "{first_has_b}");
                std::thread::sleep(OWN_SQL * 2);
            }
        }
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
