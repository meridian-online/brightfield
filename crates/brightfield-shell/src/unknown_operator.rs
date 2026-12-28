//! Reading a Protocol with a step whose operator this Brightfield does not know.
//!
//! arc refuses a manifest whole when one of its `op:` steps names an operator outside the catalog
//! of the arc this workspace pins, or a version of one that arc does not have: a Protocol written
//! for a newer arc. Refused whole, the analyst sees nothing of it. Brightfield reads it instead,
//! and opens it restricted, naming the step ([`crate::beyond_edition::Reason::UnknownOperator`]):
//! its spine, steps and SQL are drawn, and Run is refused
//! (`a_trusted_protocol_with_an_unknown_operator_opens_restricted_with_its_spine`).
//!
//! To read it, each such step is handed to arc as a stand-in arc does know: a `command:` step that
//! keeps the step's name, `depends_on:` and `produces:`, and runs nothing, since a Protocol holding
//! it never runs. The stand-in is taken back out of what arc answers: the manifest's step has its
//! `op:` and `with:` again, and the reading's step is an operator step whose operator arc does not
//! know. What the step itself reads and makes is said by its operator, which this arc cannot ask,
//! so the spine draws only what its `depends_on:` and `produces:` declare.
//!
//! [`read_protocol`] hands arc a copy of the manifest in a scratch folder, as arc reads a Protocol
//! from a folder, with pipeline steps' SQL files named by their path in the Protocol's own folder
//! and in-folder hook SQL files copied to the same relative path under the scratch folder
//! (`stage_hook_sql`), because arc refuses a hook SQL path outside the folder it reads.

use std::path::Path;

use arc::spec::{
    AssetReading, Error, Manifest, OperatorRef, ProtocolReading, ReadOptions, Step, StepKind,
    MANIFEST_FILENAME,
};
use serde_yaml::{Mapping, Value};

/// The manifest keys that hold a lifecycle hook, each one step.
const HOOKS: &[&str] = &["on_init", "on_success", "on_failure", "on_exit"];

/// The step keys that make a step something other than an operator step.
const OTHER_KINDS: &[&str] = &["sql", "command", "check", "measure", "wait", "steps"];

/// The step keys that name a SQL file in the Protocol's folder.
const SQL_KEYS: &[&str] = &["sql", "check", "measure"];

/// A step whose operator this Brightfield's arc does not know.
#[derive(Debug, Clone, PartialEq)]
struct Unknown {
    /// The step's name.
    step: String,
    /// Its `op:`, as written: a name, or `name@<version>`.
    op: String,
    /// Its `with:` block, if it has one.
    with: Option<Value>,
}

/// Whether the arc this workspace pins knows the operator `op_ref` names, at the version it asks
/// for: whether a step naming it would load. A malformed reference, or a `with:` block the
/// operator does not take, is not a question of a newer arc, so it counts as known and arc
/// refuses it in its own words.
#[must_use]
pub fn is_known(op_ref: &str) -> bool {
    let mut step = Mapping::new();
    step.insert("name".into(), "probe".into());
    step.insert("op".into(), op_ref.into());
    let mut manifest = Mapping::new();
    manifest.insert("name".into(), "probe".into());
    manifest.insert("steps".into(), Value::Sequence(vec![Value::Mapping(step)]));
    let Ok(text) = serde_yaml::to_string(&Value::Mapping(manifest)) else {
        return true;
    };
    match Manifest::from_yaml_str(&text) {
        Ok(_) => true,
        Err(e) => {
            let said = e.to_string();
            !(said.contains("unknown operator")
                || said.contains("not satisfied by installed version"))
        }
    }
}

/// arc's manifest of the Protocol in `dir`, read past each step whose operator arc does not know:
/// [`Manifest::load`] for any other manifest, and for one with such steps, the manifest with those
/// steps as written.
///
/// # Errors
///
/// As [`Manifest::load`], for a manifest arc refuses for a reason other than an operator it does
/// not know, said as arc says it.
pub fn load_manifest(dir: &Path) -> arc::spec::Result<Manifest> {
    let refused = match Manifest::load(dir) {
        Ok(manifest) => return Ok(manifest),
        Err(e) => e,
    };
    let Some((raw, unknown)) = stand_in_text(dir) else {
        return Err(refused);
    };
    let text = serde_yaml::to_string(&raw).map_err(Error::from)?;
    let mut manifest = Manifest::from_yaml_str(&text)?;
    put_back(&mut manifest, &unknown);
    Ok(manifest)
}

/// [`load_manifest`] of manifest text not on disk, such as an archive's before it is unpacked:
/// [`Manifest::from_yaml_str`], read past each step whose operator arc does not know.
///
/// # Errors
///
/// As [`Manifest::from_yaml_str`], for a manifest arc refuses for a reason other than an operator
/// it does not know.
pub fn manifest_from_text(text: &str) -> arc::spec::Result<Manifest> {
    let refused = match Manifest::from_yaml_str(text) {
        Ok(manifest) => return Ok(manifest),
        Err(e) => e,
    };
    let Some((raw, unknown)) = stand_in(text) else {
        return Err(refused);
    };
    let stood_in = serde_yaml::to_string(&raw).map_err(Error::from)?;
    let mut manifest = Manifest::from_yaml_str(&stood_in)?;
    put_back(&mut manifest, &unknown);
    Ok(manifest)
}

/// [`arc::spec::read_protocol`] of the Protocol in `dir`, read past each step whose operator arc
/// does not know: such a step reads as an operator step whose operator is not known, declaring
/// what its `depends_on:` and `produces:` say.
///
/// # Errors
///
/// As [`arc::spec::read_protocol`], for a Protocol arc refuses for a reason other than an operator
/// it does not know, and when the scratch folder the manifest is read from cannot be written.
pub fn read_protocol(dir: &Path, options: &ReadOptions) -> arc::spec::Result<ProtocolReading> {
    let refused = match arc::spec::read_protocol(dir, options) {
        Ok(reading) => return Ok(reading),
        Err(e) => e,
    };
    let Some((mut raw, unknown)) = stand_in_text(dir) else {
        return Err(refused);
    };
    let scratch = tempfile::tempdir().map_err(|source| Error::FileRead {
        path: std::env::temp_dir(),
        source,
    })?;
    let pointed = point_sql_at(&mut raw, dir, scratch.path());
    let text = serde_yaml::to_string(&raw).map_err(Error::from)?;
    let copy = scratch.path().join(MANIFEST_FILENAME);
    std::fs::write(&copy, text).map_err(|source| Error::FileRead { path: copy, source })?;
    // arc names a SQL file it could not read by the path it was given: put back the path in the
    // Protocol's folder, which the spine matches its warnings on, and an open's refusal names.
    let as_written = |text: &mut String| {
        for (path, file) in &pointed {
            *text = text.replace(path.as_str(), file);
        }
    };
    let mut reading = arc::spec::read_protocol(scratch.path(), options).map_err(|e| match e {
        Error::SqlReader(mut said) => {
            as_written(&mut said);
            Error::SqlReader(said)
        }
        // A check or measure whose file is not one query is refused naming the file.
        Error::ManifestValidation(mut said) => {
            as_written(&mut said);
            Error::ManifestValidation(said)
        }
        other => other,
    })?;
    reading.warnings.iter_mut().for_each(as_written);
    for statement in reading
        .steps
        .iter_mut()
        .flat_map(|s| s.statements.iter_mut())
    {
        if let Some(unread) = statement.unread.as_mut() {
            as_written(unread);
        }
    }
    for step in &mut reading.steps {
        let Some(u) = unknown.iter().find(|u| u.step == step.name) else {
            continue;
        };
        if step.kind != StepKind::Hook {
            step.kind = StepKind::Op;
        }
        // A step that names no version reads as `?`, as the spine names one elsewhere.
        let (name, version) = u.op.split_once('@').unwrap_or((u.op.as_str(), "?"));
        let bare = name.trim();
        let ver = version.trim();
        // A fallback no operator reaches at the pinned arc, whose catalogue holds every operator it
        // describes: one arc describes at v1 but leaves out of its catalogue (`!is_known(bare)`)
        // would still wire its reads, writes, and web sources from that description. A future
        // version of an operator arc knows (`is_known(bare)`) stays unknown.
        let described = (!is_known(bare) && is_v1_constraint(ver))
            .then(|| brightfield_protocol::graph::operator_step_assets(&u.op, u.with.as_ref()))
            .flatten();
        if let Some(assets) = described {
            let push_unique = |list: &mut Vec<String>, item: String| {
                if !list.contains(&item) {
                    list.push(item);
                }
            };
            let record_asset =
                |list: &mut Vec<AssetReading>, name: &str, kind: &str, creator: Option<&str>| {
                    if let Some(existing) = list.iter_mut().find(|a| a.name == name) {
                        if let Some(c) = creator {
                            if !existing.created_by.iter().any(|s| s == c) {
                                existing.created_by.push(c.to_string());
                            }
                        }
                    } else {
                        list.push(AssetReading {
                            name: name.to_string(),
                            as_written: None,
                            kind: kind.to_string(),
                            created_by: creator.map(|c| vec![c.to_string()]).unwrap_or_default(),
                            changed_by: Vec::new(),
                        });
                    }
                };
            for source in assets.sources {
                push_unique(&mut step.sources, source);
            }
            for file in assets.read_files {
                let lower = file.to_lowercase();
                push_unique(&mut step.reads, lower.clone());
                record_asset(&mut reading.assets, &lower, "file", None);
            }
            for table in assets.read_tables {
                let lower = table.to_lowercase();
                push_unique(&mut step.reads, lower.clone());
                record_asset(&mut reading.assets, &lower, "source", None);
            }
            for file in assets.write_files {
                let lower = file.to_lowercase();
                push_unique(&mut step.creates, lower.clone());
                record_asset(&mut reading.assets, &lower, "file", Some(&step.name));
            }
            for table in assets.write_tables {
                let lower = table.to_lowercase();
                push_unique(&mut step.creates, lower.clone());
                record_asset(&mut reading.assets, &lower, "table", Some(&step.name));
            }
            step.reads.sort();
            step.creates.sort();
            step.sources.sort();
            reading.assets.sort_by(|a, b| a.name.cmp(&b.name));
            step.operator = Some(OperatorRef {
                name: bare.to_string(),
                version: ver.to_string(),
                known: true,
            });
        } else {
            step.operator = Some(OperatorRef {
                name: bare.to_string(),
                version: ver.to_string(),
                known: false,
            });
        }
    }
    Ok(reading)
}

/// Whether `ver` matches the v1 operator descriptions arc publishes (`?`, `1`, `1.0`, `1.0.0`,
/// or a caret/tilde/exact pin on 1.0.0).
fn is_v1_constraint(ver: &str) -> bool {
    let bare = ver.trim_start_matches(['^', '~', '=']).trim();
    matches!(bare, "?" | "" | "1" | "1.0" | "1.0.0")
}

/// The manifest in `dir` with each step whose operator arc does not know made a stand-in, and those
/// steps, or `None` when it has no such step, or does not read as YAML.
fn stand_in_text(dir: &Path) -> Option<(Value, Vec<Unknown>)> {
    let text = std::fs::read_to_string(dir.join(MANIFEST_FILENAME)).ok()?;
    stand_in(&text)
}

/// [`stand_in_text`] of the manifest `text`.
fn stand_in(text: &str) -> Option<(Value, Vec<Unknown>)> {
    let mut raw: Value = serde_yaml::from_str(text).ok()?;
    let mut unknown = Vec::new();
    for step in steps_mut(&mut raw) {
        if let Some(u) = stand_in_step(step) {
            unknown.push(u);
        }
    }
    (!unknown.is_empty()).then_some((raw, unknown))
}

/// Every step of the manifest `raw`, its steps and then its hooks, as YAML mappings.
fn steps_mut(raw: &mut Value) -> Vec<&mut Mapping> {
    let (mut steps, hooks) = parts_mut(raw);
    steps.extend(hooks);
    steps
}

/// Collect every leaf step mapping from a YAML `steps:` sequence, descending into blocks.
fn collect_step_mappings<'a>(seq: &'a mut [Value], out: &mut Vec<&'a mut Mapping>) {
    for item in seq {
        let Some(map) = item.as_mapping_mut() else {
            continue;
        };
        if map.contains_key("steps") {
            if let Some(Value::Sequence(inner)) = map.get_mut("steps") {
                collect_step_mappings(inner, out);
            }
        } else {
            out.push(map);
        }
    }
}

/// The pipeline steps of the manifest `raw` (descending into blocks), and its hooks, as YAML mappings.
fn parts_mut(raw: &mut Value) -> (Vec<&mut Mapping>, Vec<&mut Mapping>) {
    let Some(top) = raw.as_mapping_mut() else {
        return (Vec::new(), Vec::new());
    };
    let mut steps = None;
    let mut hooks = None;
    for (key, value) in top.iter_mut() {
        match key.as_str() {
            Some("steps") => steps = Some(value),
            Some("hooks") => hooks = Some(value),
            _ => {}
        }
    }
    let mut leaf_steps = Vec::new();
    if let Some(seq) = steps.and_then(Value::as_sequence_mut) {
        collect_step_mappings(seq, &mut leaf_steps);
    }
    let mut found = Vec::new();
    if let Some(hooks) = hooks.and_then(Value::as_mapping_mut) {
        for (key, value) in hooks.iter_mut() {
            if key.as_str().is_some_and(|k| HOOKS.contains(&k)) {
                if let Some(step) = value.as_mapping_mut() {
                    found.push(step);
                }
            }
        }
    }
    (leaf_steps, found)
}

/// Make `step` a stand-in when its operator is one arc does not know, and answer what it was.
fn stand_in_step(step: &mut Mapping) -> Option<Unknown> {
    let op = step.get("op").and_then(Value::as_str)?.to_string();
    // A step that is something else as well is refused by arc whatever its operator, in its words.
    if is_known(&op) || OTHER_KINDS.iter().any(|k| step.contains_key(*k)) {
        return None;
    }
    let name = step.get("name").and_then(Value::as_str)?.to_string();
    step.remove("op");
    let with = step.remove("with");
    step.insert("command".into(), "true".into());
    Some(Unknown {
        step: name,
        op,
        with,
    })
}

/// Name each SQL file of the manifest `raw`'s steps by its path in `dir`, so arc reads it from
/// there, and stage each hook's in `scratch`, the folder arc reads the manifest from
/// ([`stage_hook_sql`]). Answer each path given with the file as written, longest path first.
fn point_sql_at(raw: &mut Value, dir: &Path, scratch: &Path) -> Vec<(String, String)> {
    let (steps, hooks) = parts_mut(raw);
    let mut pointed = Vec::new();
    for step in steps {
        for key in SQL_KEYS {
            if let Some(Value::String(file)) = step.get_mut(*key) {
                let path = dir.join(&*file).to_string_lossy().into_owned();
                pointed.push((path.clone(), std::mem::replace(file, path)));
            }
        }
    }
    pointed.extend(stage_hook_sql(hooks, dir, scratch));
    // A path that begins another is put back after it, so it does not cut the longer one short.
    pointed.sort_by_key(|(path, _)| std::cmp::Reverse(path.len()));
    pointed
}

/// Copy the SQL file of each of `hooks`, a manifest's hooks whose files are in `dir`, to the same
/// path under `scratch`, where arc reads the manifest from: arc reads a hook's SQL only from
/// inside the folder it reads. A path arc would refuse in `dir`, one that leaves it by name or
/// is a link out of it, is named by its path in `dir` instead, so arc refuses it there too; a
/// file that is not there, or cannot be read, is left for arc to warn of. Answer each path so named with the file as
/// written.
pub(crate) fn stage_hook_sql(
    hooks: Vec<&mut Mapping>,
    dir: &Path,
    scratch: &Path,
) -> Vec<(String, String)> {
    let mut pointed = Vec::new();
    for hook in hooks {
        let Some(Value::String(file)) = hook.get_mut("sql") else {
            continue;
        };
        let rel = Path::new(file.as_str());
        let by_name = rel.is_relative()
            && !rel
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir));
        let source = dir.join(rel);
        let staged = by_name
            && match (source.canonicalize(), dir.canonicalize()) {
                (Ok(found), Ok(folder)) if found.starts_with(&folder) => {
                    // A file that cannot be copied is not there to arc, which warns
                    // of it by the path as written, as it would in `dir`.
                    let copy = scratch.join(rel);
                    if copy
                        .parent()
                        .is_none_or(|parent| std::fs::create_dir_all(parent).is_ok())
                    {
                        let _ = std::fs::copy(&found, &copy);
                    }
                    true
                }
                (Ok(_), _) => false,
                // Not there: arc says so by the path as written.
                (Err(_), _) => true,
            };
        if !staged {
            let path = source.to_string_lossy().into_owned();
            pointed.push((path.clone(), std::mem::replace(file, path)));
        }
    }
    pointed
}

/// Give each stand-in step of `manifest` its operator and `with:` block again.
fn put_back(manifest: &mut Manifest, unknown: &[Unknown]) {
    let restore = |step: &mut Step| {
        if let Some(u) = unknown.iter().find(|u| u.step == step.name) {
            step.command = None;
            step.op = Some(u.op.clone());
            step.with.clone_from(&u.with);
        }
    };
    // top level: restores stand-in operators on both top-level and nested block steps in place.
    for step in manifest.top_level_steps_mut() {
        if let Some(inner) = step.steps.as_mut() {
            inner.iter_mut().for_each(restore);
        } else {
            restore(step);
        }
    }
    let hooks = &mut manifest.hooks;
    [
        &mut hooks.on_init,
        &mut hooks.on_success,
        &mut hooks.on_failure,
        &mut hooks.on_exit,
    ]
    .into_iter()
    .flatten()
    .for_each(restore);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_operator_of_the_catalog_is_known_and_one_from_a_newer_arc_is_not() {
        assert!(is_known("parquet_export"));
        assert!(is_known("dlt@1"));
        assert!(!is_known("geocode"));
        assert!(!is_known("dlt@99"));
        // A malformed version is refused by arc in its own words.
        assert!(is_known("dlt@not-a-version"));
    }

    #[test]
    fn a_manifest_with_only_known_operators_needs_no_stand_in() {
        assert_eq!(
            stand_in("name: p\nsteps:\n  - name: a\n    sql: a.sql\n"),
            None
        );
        assert_eq!(stand_in("not: [valid"), None);
    }

    #[test]
    fn a_step_with_an_unknown_operator_and_a_command_is_left_for_arc_to_refuse() {
        let text = "name: p\nsteps:\n  - name: a\n    op: geocode@1\n    command: echo\n";
        assert_eq!(stand_in(text), None);
        let refused = manifest_from_text(text).expect_err("arc refuses a step of two kinds");
        assert!(refused.to_string().contains("exactly one"), "{refused}");
    }

    #[test]
    fn a_hook_with_an_unknown_operator_is_stood_in_too() {
        let (raw, unknown) = stand_in(
            "name: p\nsteps:\n  - name: a\n    sql: a.sql\nhooks:\n  on_exit:\n    name: tell\n    op: notify@1\n    with:\n      to: me\n",
        )
        .expect("the hook is stood in");
        assert_eq!(unknown.len(), 1);
        assert_eq!(unknown[0].step, "tell");
        assert_eq!(unknown[0].op, "notify@1");
        let text = serde_yaml::to_string(&raw).expect("it writes");
        let mut manifest = Manifest::from_yaml_str(&text).expect("arc reads the stand-in");
        put_back(&mut manifest, &unknown);
        let hook = manifest.hooks.on_exit.expect("the hook is kept");
        assert_eq!(hook.op.as_deref(), Some("notify@1"));
        assert_eq!(hook.command, None);
        assert!(hook.with.is_some());
    }

    /// A Protocol with an operator arc does not know and a `sql:` hook opens restricted: arc reads
    /// a hook's SQL only from inside the folder it reads, so the hook's file is staged there.
    #[test]
    fn a_protocol_with_an_unknown_operator_and_a_sql_hook_is_read() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("sql")).unwrap();
        std::fs::write(
            dir.path().join("sql/init.sql"),
            "CREATE OR REPLACE TABLE seen AS SELECT 1 AS n;",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("sql/a.sql"),
            "CREATE OR REPLACE TABLE a AS SELECT 1 AS n;",
        )
        .unwrap();
        std::fs::write(
            dir.path().join(MANIFEST_FILENAME),
            "name: p\nhooks:\n  on_init:\n    name: init\n    sql: sql/init.sql\nsteps:\n  - name: a\n    \
             sql: sql/a.sql\n  - name: g\n    op: geocode@1\n",
        )
        .unwrap();
        let options = ReadOptions {
            duckdb: crate::run::reading_duckdb(),
        };
        assert!(
            arc::spec::read_protocol(dir.path(), &options).is_err(),
            "arc alone refuses it"
        );
        let reading = read_protocol(dir.path(), &options).expect("it is read past the operator");
        let hook = reading
            .steps
            .iter()
            .find(|step| step.kind == StepKind::Hook)
            .expect("the hook is read");
        assert_eq!(hook.creates, vec!["seen".to_string()]);

        // A hook file inside the folder that cannot be read is warned of, as arc does.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let init = dir.path().join("sql/init.sql");
            std::fs::set_permissions(&init, std::fs::Permissions::from_mode(0o000)).unwrap();
            let unreadable = read_protocol(dir.path(), &options);
            std::fs::set_permissions(&init, std::fs::Permissions::from_mode(0o644)).unwrap();
            let unreadable = unreadable.expect("an unreadable hook file is warned of");
            assert!(
                unreadable
                    .warnings
                    .iter()
                    .any(|w| w.contains("sql/init.sql")),
                "{:?}",
                unreadable.warnings
            );
        }

        // A hook whose file leaves the folder is still refused.
        std::fs::write(
            dir.path().join(MANIFEST_FILENAME),
            "name: p\nhooks:\n  on_init:\n    name: init\n    sql: ../init.sql\nsteps:\n  - name: g\n    \
             op: geocode@1\n",
        )
        .unwrap();
        let refused = read_protocol(dir.path(), &options).expect_err("a hook outside is refused");
        assert!(refused.to_string().contains("outside"), "{refused}");
    }
}
