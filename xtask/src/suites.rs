//! That every test file of `brightfield-shell` is in a suite.
//!
//! The crate's integration tests build as a few executables, the suites,
//! where cargo would otherwise build each file in `tests/` as its own: the
//! manifest sets `autotests = false` and declares each suite as a `[[test]]`
//! whose root file names its test files with `mod` lines. The cost of that is
//! silence: a file no root names is not compiled, and its tests never run.
//! This reads the manifest, the folder and the roots, and reports each file
//! left out, named twice, or named and missing.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::shard::suite_files;

/// A suite as the manifest declares it: its target name and its root file,
/// from the crate's folder.
#[derive(Debug, PartialEq)]
pub struct Declared {
    pub name: String,
    pub path: String,
}

/// The `[[test]]` entries of a manifest, each with its `name` and `path`. The
/// reader is line-based: a table runs from its `[[test]]` line to the next
/// line that opens a table.
pub fn declared(manifest: &str) -> Vec<Declared> {
    let value = |line: &str, key: &str| -> Option<String> {
        let rest = line
            .trim()
            .strip_prefix(key)?
            .trim_start()
            .strip_prefix('=')?;
        Some(rest.trim().trim_matches('"').to_owned())
    };
    let mut found = Vec::new();
    let mut inside = false;
    let (mut name, mut path) = (None, None);
    for line in manifest.lines().chain(["[end]"]) {
        if line.trim_start().starts_with('[') {
            if let (true, Some(name), Some(path)) = (inside, name.take(), path.take()) {
                found.push(Declared { name, path });
            }
            inside = line.trim() == "[[test]]";
            continue;
        }
        if inside {
            name = value(line, "name").or(name);
            path = value(line, "path").or(path);
        }
    }
    found
}

/// True when the manifest turns cargo's own discovery of `tests/*.rs` off.
pub fn autotests_off(manifest: &str) -> bool {
    manifest
        .lines()
        .any(|line| line.split_whitespace().collect::<String>() == "autotests=false")
}

/// What is wrong, one line each: `files` are the names of the `.rs` files in
/// `tests/`, without the extension, and `roots` each root file's text by its
/// path from the crate's folder.
pub fn problems(manifest: &str, files: &[String], roots: &BTreeMap<String, String>) -> Vec<String> {
    let mut problems = Vec::new();
    if !autotests_off(manifest) {
        problems.push(
            "Cargo.toml does not set `autotests = false`, so cargo builds every file in tests/ as an executable of its own beside the suites"
                .to_owned(),
        );
    }
    let suites = declared(manifest);
    if suites.is_empty() {
        problems.push("Cargo.toml declares no `[[test]]`, so no test file is built".to_owned());
    }
    let stem = |path: &str| -> Option<String> {
        Some(path.strip_prefix("tests/")?.strip_suffix(".rs")?.to_owned())
    };
    let mut named: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    let mut root_stems = Vec::new();
    for suite in &suites {
        let Some(text) = roots.get(&suite.path) else {
            problems.push(format!(
                "the `{}` suite's root file {} does not exist",
                suite.name, suite.path
            ));
            continue;
        };
        root_stems.extend(stem(&suite.path));
        for file in suite_files(text) {
            if !files.contains(&file) {
                problems.push(format!(
                    "{} names `mod {file};` and there is no tests/{file}.rs",
                    suite.path
                ));
            }
            named.entry(file).or_default().push(&suite.path);
        }
    }
    let root_list = suites
        .iter()
        .map(|suite| suite.path.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    for file in files {
        if root_stems.contains(file) {
            if let Some(by) = named.get(file) {
                problems.push(format!(
                    "tests/{file}.rs is a suite's root and {} names it as a test file",
                    by.join(" and ")
                ));
            }
            continue;
        }
        match named.get(file).map_or(&[][..], Vec::as_slice) {
            [] => problems.push(format!(
                "tests/{file}.rs is in no suite, so it is not compiled and its tests do not run: add `mod {file};` to one of {root_list} (each root's comment says which files it holds)"
            )),
            [_] => {}
            many => problems.push(format!(
                "tests/{file}.rs is named by {}, and a test file belongs to one suite",
                many.join(" and ")
            )),
        }
    }
    problems
}

/// Read the crate at `crate_dir` and report: `Ok` with a line saying what
/// was counted, or the problems.
pub fn check(crate_dir: &Path) -> Result<String, Vec<String>> {
    let read = |path: &Path| {
        fs::read_to_string(path).map_err(|e| vec![format!("cannot read {}: {e}", path.display())])
    };
    let manifest = read(&crate_dir.join("Cargo.toml"))?;
    let tests = crate_dir.join("tests");
    let entries =
        fs::read_dir(&tests).map_err(|e| vec![format!("cannot read {}: {e}", tests.display())])?;
    let mut files: Vec<String> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && path.extension().is_some_and(|e| e == "rs"))
        .filter_map(|path| Some(path.file_stem()?.to_str()?.to_owned()))
        .collect();
    files.sort();
    let mut roots = BTreeMap::new();
    for suite in declared(&manifest) {
        let path = crate_dir.join(&suite.path);
        if path.is_file() {
            roots.insert(suite.path, read(&path)?);
        }
    }
    let found = problems(&manifest, &files, &roots);
    if found.is_empty() {
        Ok(format!(
            "{} test file(s), each in exactly one of {} suite(s)",
            files.len() - roots.len(),
            roots.len()
        ))
    } else {
        Err(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = "[package]\nname = \"shell\"\nautotests = false\n\n[[bin]]\nname = \"tool\"\npath = \"src/bin/tool.rs\"\n\n[[test]]\nname = \"shell\"\npath = \"tests/shell.rs\"\n\n[[test]]\nname = \"gpu\"\npath = \"tests/gpu.rs\"\n\n[lints.rust]\nunsafe_code = \"deny\"\n";

    fn files(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    fn roots(shell: &str, gpu: &str) -> BTreeMap<String, String> {
        [
            ("tests/shell.rs".to_owned(), shell.to_owned()),
            ("tests/gpu.rs".to_owned(), gpu.to_owned()),
        ]
        .into()
    }

    #[test]
    fn the_manifests_test_tables_are_read_and_other_tables_are_not() {
        assert_eq!(
            declared(MANIFEST),
            [
                Declared {
                    name: "shell".to_owned(),
                    path: "tests/shell.rs".to_owned()
                },
                Declared {
                    name: "gpu".to_owned(),
                    path: "tests/gpu.rs".to_owned()
                },
            ]
        );
        assert!(autotests_off(MANIFEST));
        assert!(!autotests_off(
            "# autotests = false is not set\nautotests = true\n"
        ));
    }

    #[test]
    fn every_file_in_one_suite_is_no_problem() {
        let found = problems(
            MANIFEST,
            &files(&["console", "gpu", "ink", "shell"]),
            &roots("mod support;\nmod console;\n", "mod support;\nmod ink;\n"),
        );
        assert_eq!(found, Vec::<String>::new());
    }

    #[test]
    fn a_file_no_root_names_is_reported_with_where_to_add_it() {
        let found = problems(
            MANIFEST,
            &files(&["console", "gpu", "ink", "new_test", "shell"]),
            &roots("mod console;\n", "mod ink;\n"),
        );
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].contains("tests/new_test.rs is in no suite"),
            "{found:?}"
        );
        assert!(found[0].contains("add `mod new_test;` to one of tests/shell.rs, tests/gpu.rs"));
    }

    #[test]
    fn a_file_named_twice_a_missing_file_and_a_named_root_are_each_reported() {
        let found = problems(
            MANIFEST,
            &files(&["console", "gpu", "shell"]),
            &roots("mod console;\nmod gone;\nmod gpu;\n", "mod console;\n"),
        );
        let has = |part: &str| found.iter().any(|line| line.contains(part));
        assert!(
            has("tests/shell.rs names `mod gone;` and there is no tests/gone.rs"),
            "{found:?}"
        );
        assert!(
            has("tests/console.rs is named by tests/shell.rs and tests/gpu.rs"),
            "{found:?}"
        );
        assert!(
            has("tests/gpu.rs is a suite's root and tests/shell.rs names it"),
            "{found:?}"
        );
        assert_eq!(found.len(), 3, "{found:?}");
    }

    #[test]
    fn a_manifest_that_leaves_discovery_on_or_lacks_a_root_is_reported() {
        let on = MANIFEST.replace("autotests = false\n", "");
        let found = problems(
            &on,
            &files(&["console", "gpu", "ink", "shell"]),
            &roots("mod console;\n", "mod ink;\n"),
        );
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("autotests = false"));

        let mut one_root = roots("mod console;\n", "");
        one_root.remove("tests/gpu.rs");
        let found = problems(MANIFEST, &files(&["console", "shell"]), &one_root);
        assert!(
            found
                .iter()
                .any(|line| line.contains("root file tests/gpu.rs does not exist")),
            "{found:?}"
        );
    }
}
