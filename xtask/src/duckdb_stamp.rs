//! Whether the managed DuckDB build on disk is the one the current inputs make.
//!
//! A cold build is 30 to 90 minutes, so the nightly keeps its output between
//! runs and rebuilds only when an input moved. The inputs are the files
//! `managed-duckdb.yml` and `store.yml` key their `duckdb-managed-` caches on.
//! The stamp is a hash of them, written beside the build once it succeeds and
//! removed before a rebuild starts, so a build that died half way is never
//! taken for a current one.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The stamp's file name inside the build directory.
const STAMP: &str = "inputs.hash";

/// Individual files that decide what the managed DuckDB build produces.
/// `managed-duckdb.yml` and `store.yml` hash these paths (alongside
/// [`INPUT_DIRS`]) for their `duckdb-managed-` cache keys.
const INPUT_FILES: &[&str] = &[
    "scripts/build-duckdb.sh",
    "packaging/finetype-pin.env",
    "deny.toml",
];

/// Directories whose files, at any depth, decide what the managed DuckDB build
/// produces. Each directory appears as `<dir>/**` in the workflow cache keys.
const INPUT_DIRS: &[&str] = &["scripts/duckdb-managed"];

fn collect(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    for entry in entries {
        let path = entry
            .map_err(|e| format!("cannot read {}: {e}", dir.display()))?
            .path();
        if path.is_dir() {
            collect(&path, out)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

/// A hash of the build's input files under `root`: their paths, sorted, and
/// their bytes. It is stable between runs of one toolchain, which is all a
/// stamp read back by the same binary needs.
pub fn inputs_hash(root: &Path) -> Result<String, String> {
    let mut files: Vec<PathBuf> = INPUT_FILES.iter().map(|f| root.join(f)).collect();
    for dir in INPUT_DIRS {
        collect(&root.join(dir), &mut files)?;
    }
    files.sort();
    let mut hasher = DefaultHasher::new();
    for path in &files {
        let bytes = fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let relative = path.strip_prefix(root).unwrap_or(path);
        relative.to_string_lossy().hash(&mut hasher);
        bytes.hash(&mut hasher);
    }
    Ok(format!("{:016x}", hasher.finish()))
}

/// Whether `dir` holds a stamp equal to `hash`.
pub fn build_is_current(dir: &Path, hash: &str) -> bool {
    fs::read_to_string(dir.join(STAMP)).is_ok_and(|stamp| stamp.trim() == hash)
}

/// Write the stamp for a build that has just succeeded.
pub fn record_build(dir: &Path, hash: &str) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let path = dir.join(STAMP);
    fs::write(&path, format!("{hash}\n"))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// Remove the stamp before a rebuild starts. No stamp is not an error.
pub fn forget_build(dir: &Path) -> Result<(), String> {
    let path = dir.join(STAMP);
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("cannot remove {}: {e}", path.display())),
    }
}

/// What a managed DuckDB build is used for once made. The rest of its folder
/// is the sources and intermediate files it was built from.
const OUTPUTS: &[&str] = &["bin", "lib", "include", "licenses", "sizes.txt"];

/// Copy the outputs of the build in `from` into `to`, and stamp them, when
/// `from` was built from the inputs `hash` stands for; false when it was not.
/// The owner of `from` may rebuild it meanwhile. It removes its stamp before
/// it starts, so a stamp that still matches once the copy is made says the
/// files copied were the finished build's.
pub fn copy_build(from: &Path, to: &Path, hash: &str) -> Result<bool, String> {
    if !build_is_current(from, hash) {
        return Ok(false);
    }
    forget_build(to)?;
    fs::create_dir_all(to).map_err(|e| format!("cannot create {}: {e}", to.display()))?;
    for name in OUTPUTS {
        let old = to.join(name);
        let removed = if old.is_dir() {
            fs::remove_dir_all(&old)
        } else {
            fs::remove_file(&old)
        };
        if let Err(e) = removed {
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(format!("cannot remove {}: {e}", old.display()));
            }
        }
        // `cp`, which keeps links, modes and times.
        let copied = Command::new("cp")
            .arg("-Rp")
            .arg(from.join(name))
            .arg(to)
            .status()
            .map_err(|e| format!("could not start cp: {e}"))?;
        if !copied.success() {
            return Err(format!("cp of {} failed", from.join(name).display()));
        }
    }
    if !build_is_current(from, hash) {
        return Err(format!("{} was rebuilt during the copy", from.display()));
    }
    record_build(to, hash)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn tree(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("xtask-stamp-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("scripts/duckdb-managed")).unwrap();
        fs::create_dir_all(root.join("packaging")).unwrap();
        fs::write(root.join("scripts/build-duckdb.sh"), "build").unwrap();
        fs::write(root.join("scripts/duckdb-managed/x"), "one").unwrap();
        fs::write(root.join("packaging/finetype-pin.env"), "pin").unwrap();
        fs::write(root.join("deny.toml"), "policy").unwrap();
        fs::write(root.join("README"), "unrelated").unwrap();
        root
    }

    fn expected_workflow_patterns() -> BTreeSet<String> {
        INPUT_FILES
            .iter()
            .map(|f| (*f).to_owned())
            .chain(INPUT_DIRS.iter().map(|d| format!("{d}/**")))
            .collect()
    }

    /// Strip a trailing YAML comment (`#` outside quotes and preceded by
    /// whitespace or at the start of the value).
    fn strip_yaml_comment(value: &str) -> &str {
        let mut in_single = false;
        let mut in_double = false;
        let mut prev_space = true;
        for (idx, ch) in value.char_indices() {
            match ch {
                '\'' if !in_double => in_single = !in_single,
                '"' if !in_single => in_double = !in_double,
                '#' if !in_single && !in_double && prev_space => return &value[..idx],
                _ => {}
            }
            prev_space = ch.is_whitespace();
        }
        value
    }

    /// Unwrap one pair of matching single or double quotes around a YAML scalar.
    fn unwrap_yaml_quotes(value: &str) -> &str {
        if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\'')))
        {
            &value[1..value.len() - 1]
        } else {
            value
        }
    }

    /// Parse comma-separated quoted string arguments inside `hashFiles(...)`.
    fn parse_hash_files_args(args: &str, line_no: usize) -> Result<Vec<String>, String> {
        let mut parts = Vec::new();
        let mut in_single = false;
        let mut in_double = false;
        let mut start = 0;
        for (idx, ch) in args.char_indices() {
            match ch {
                '\'' if !in_double => in_single = !in_single,
                '"' if !in_single => in_double = !in_double,
                ',' if !in_single && !in_double => {
                    parts.push(&args[start..idx]);
                    start = idx + 1;
                }
                _ => {}
            }
        }
        if in_single || in_double {
            return Err(format!(
                "line {line_no}: unterminated quote in hashFiles({args})"
            ));
        }
        parts.push(&args[start..]);

        let mut out = Vec::new();
        for part in parts {
            let trimmed = part.trim();
            let quoted = (trimmed.starts_with('\'') && trimmed.ends_with('\''))
                || (trimmed.starts_with('"') && trimmed.ends_with('"'));
            if !quoted || trimmed.len() < 3 {
                return Err(format!(
                    "line {line_no}: expected a non-empty quoted path in hashFiles({args}), found `{trimmed}`"
                ));
            }
            out.push(trimmed[1..trimmed.len() - 1].to_owned());
        }
        Ok(out)
    }

    /// Collect `key: duckdb-managed-...` entries in `workflow_text` and parse
    /// the path patterns passed to their `hashFiles(...)` call(s) (held by
    /// `the_cache_key_parser_rejects_drift_and_malformed_keys`).
    fn managed_duckdb_cache_keys(workflow_text: &str) -> Result<Vec<(usize, Vec<String>)>, String> {
        let mut found = Vec::new();
        for (idx, raw) in workflow_text.lines().enumerate() {
            let line_no = idx + 1;
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let rest = trimmed
                .strip_prefix("- ")
                .map(str::trim_start)
                .unwrap_or(trimmed);
            let Some(after_key) = rest.strip_prefix("key:") else {
                continue;
            };
            let value = unwrap_yaml_quotes(strip_yaml_comment(after_key).trim());
            let Some(mut tail) = value.strip_prefix("duckdb-managed-") else {
                continue;
            };
            let mut paths = Vec::new();
            while let Some(pos) = tail.find("hashFiles(") {
                let after_call = &tail[pos + "hashFiles(".len()..];
                let mut in_single = false;
                let mut in_double = false;
                let mut close = None;
                for (i, ch) in after_call.char_indices() {
                    match ch {
                        '\'' if !in_double => in_single = !in_single,
                        '"' if !in_single => in_double = !in_double,
                        ')' if !in_single && !in_double => {
                            close = Some(i);
                            break;
                        }
                        _ => {}
                    }
                }
                let Some(end) = close else {
                    return Err(format!(
                        "line {line_no}: unclosed hashFiles(...) in cache key `{value}`"
                    ));
                };
                paths.extend(parse_hash_files_args(&after_call[..end], line_no)?);
                tail = &after_call[end + 1..];
            }
            if paths.is_empty() {
                return Err(format!(
                    "line {line_no}: duckdb-managed cache key `{value}` has no hashFiles(...) call"
                ));
            }
            found.push((line_no, paths));
        }
        Ok(found)
    }

    fn verify_cache_key_patterns(paths: &[String]) -> Result<(), String> {
        let actual: BTreeSet<String> = paths.iter().cloned().collect();
        if actual.len() != paths.len() {
            return Err(format!("duplicate path in cache key: {paths:?}"));
        }
        let expected = expected_workflow_patterns();
        if actual != expected {
            let missing: Vec<&String> = expected.difference(&actual).collect();
            let extra: Vec<&String> = actual.difference(&expected).collect();
            return Err(format!(
                "cache key paths do not match INPUT_FILES / INPUT_DIRS (missing: {missing:?}, extra: {extra:?})"
            ));
        }
        Ok(())
    }

    #[test]
    fn the_hash_changes_when_an_input_changes_and_not_otherwise() {
        let root = tree("hash");
        let first = inputs_hash(&root).unwrap();
        assert_eq!(first, inputs_hash(&root).unwrap());
        fs::write(root.join("scripts/duckdb-managed/x"), "two").unwrap();
        let second = inputs_hash(&root).unwrap();
        assert_ne!(first, second);
        fs::write(root.join("README"), "edited").unwrap();
        assert_eq!(second, inputs_hash(&root).unwrap());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_hash_changes_when_deny_toml_or_any_input_file_changes() {
        let root = tree("deny-toml");
        let mut previous = inputs_hash(&root).unwrap();
        for file in INPUT_FILES {
            fs::write(root.join(file), format!("edited-{file}")).unwrap();
            let next = inputs_hash(&root).unwrap();
            assert_ne!(
                previous, next,
                "changing {file} must change the managed DuckDB inputs hash"
            );
            previous = next;
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_repository_inputs_exist_and_hash() {
        let root = crate::repo_root();
        let hash = inputs_hash(&root).expect("all INPUT_FILES and INPUT_DIRS exist in repo");
        assert_eq!(hash.len(), 16);
    }

    #[test]
    fn every_managed_duckdb_workflow_cache_key_matches_the_stamp_inputs() {
        let root = crate::repo_root();
        let workflows = crate::workflows::read_all(&root).expect("workflows read");
        let mut checked = BTreeSet::new();
        for workflow in &workflows {
            let keys = managed_duckdb_cache_keys(&workflow.text)
                .unwrap_or_else(|e| panic!("{}: {e}", workflow.path));
            if keys.is_empty() {
                continue;
            }
            checked.insert(workflow.path.clone());
            for (line_no, paths) in keys {
                verify_cache_key_patterns(&paths)
                    .unwrap_or_else(|e| panic!("{}:{line_no}: {e}", workflow.path));
            }
        }
        for required in [
            ".github/workflows/managed-duckdb.yml",
            ".github/workflows/store.yml",
        ] {
            assert!(
                checked.contains(required),
                "expected a duckdb-managed- cache key in {required}; checked {checked:?}"
            );
        }
    }

    #[test]
    fn the_cache_key_parser_rejects_drift_and_malformed_keys() {
        let missing_deny = "\
          # key: duckdb-managed-commented-out
          key: duckdb-managed-${{ hashFiles('scripts/build-duckdb.sh', 'scripts/duckdb-managed/**', 'packaging/finetype-pin.env') }}
          restore-keys: duckdb-managed-
        ";
        let keys = managed_duckdb_cache_keys(missing_deny).unwrap();
        assert_eq!(keys.len(), 1);
        let err = verify_cache_key_patterns(&keys[0].1).unwrap_err();
        assert!(err.contains("deny.toml"), "{err}");

        let extra_path = "\
          key: \"duckdb-managed-${{ hashFiles('scripts/build-duckdb.sh', 'scripts/duckdb-managed/**', 'packaging/finetype-pin.env', 'deny.toml', 'Cargo.toml') }}\" # comment
        ";
        let keys = managed_duckdb_cache_keys(extra_path).unwrap();
        let err = verify_cache_key_patterns(&keys[0].1).unwrap_err();
        assert!(err.contains("Cargo.toml"), "{err}");

        let duplicate = "\
          key: duckdb-managed-${{ hashFiles('scripts/build-duckdb.sh', 'scripts/duckdb-managed/**', 'packaging/finetype-pin.env', 'deny.toml', 'deny.toml') }}
        ";
        let keys = managed_duckdb_cache_keys(duplicate).unwrap();
        let err = verify_cache_key_patterns(&keys[0].1).unwrap_err();
        assert!(err.contains("duplicate"), "{err}");

        let no_hash_files = "key: duckdb-managed-static-v1\n";
        assert!(managed_duckdb_cache_keys(no_hash_files).is_err());

        let unquoted = "key: duckdb-managed-${{ hashFiles(deny.toml) }}\n";
        assert!(managed_duckdb_cache_keys(unquoted).is_err());
    }

    #[test]
    fn managed_duckdb_gate_paths_cover_every_stamp_input() {
        for pattern in expected_workflow_patterns() {
            assert!(
                crate::gate::MANAGED_DUCKDB_PATHS.contains(&pattern.as_str()),
                "gate::MANAGED_DUCKDB_PATHS is missing stamp input `{pattern}`"
            );
        }
    }

    /// A finished build in `dir`, each output holding `text`, stamped `hash`.
    fn built(dir: &Path, text: &str, hash: &str) {
        for name in ["bin", "lib", "include", "licenses"] {
            fs::create_dir_all(dir.join(name)).unwrap();
            fs::write(dir.join(name).join(text), text).unwrap();
        }
        fs::write(dir.join("sizes.txt"), text).unwrap();
        record_build(dir, hash).unwrap();
    }

    #[test]
    fn a_kept_build_is_copied_only_when_its_inputs_match() {
        let root = tree("copy");
        let (kept, own) = (root.join("kept"), root.join("own"));
        built(&kept, "new", "h");
        built(&own, "old", "older");

        assert_eq!(copy_build(&kept, &own, "other"), Ok(false));
        assert!(build_is_current(&own, "older"), "left as it was");

        assert_eq!(copy_build(&kept, &own, "h"), Ok(true));
        assert!(build_is_current(&own, "h"));
        assert_eq!(fs::read_to_string(own.join("lib/new")).unwrap(), "new");
        assert!(!own.join("lib/old").exists(), "nothing of the old build");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_copy_that_fails_leaves_no_stamp() {
        let root = tree("copy-fails");
        let (kept, own) = (root.join("kept"), root.join("own"));
        built(&kept, "new", "h");
        built(&own, "old", "older");
        fs::remove_dir_all(kept.join("licenses")).unwrap();
        assert!(copy_build(&kept, &own, "h").is_err());
        assert!(!build_is_current(&own, "h") && !build_is_current(&own, "older"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_recorded_build_is_current_until_the_hash_moves() {
        let dir = tree("current");
        let out = dir.join("out");
        fs::create_dir_all(&out).unwrap();
        assert!(!build_is_current(&out, "h"));
        record_build(&out, "h").unwrap();
        assert!(build_is_current(&out, "h"));
        assert!(!build_is_current(&out, "other"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn starting_a_rebuild_forgets_the_old_stamp() {
        let dir = tree("forget");
        let out = dir.join("out");
        record_build(&out, "h").unwrap();
        forget_build(&out).unwrap();
        assert!(!build_is_current(&out, "h"));
        forget_build(&out).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }
}
