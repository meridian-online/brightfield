//! Tests of the store the vendored `libduckdb-sys` keeps its finished DuckDB
//! builds in (`vendor/libduckdb-sys/bundled_cache.rs`, and
//! `docs/shared-duckdb-build.md`).
//!
//! That file is part of a build script, and a path dependency's tests are not
//! the workspace's, so nothing would run tests written beside it. It uses only
//! `std` and `sha2`, so it is included here by path and tested with no DuckDB
//! compile.

#[path = "../../vendor/libduckdb-sys/bundled_cache.rs"]
mod bundled_cache;

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

use bundled_cache::{
    include_search_list, lock, lookup, prune, push_inherited, relative_to_source, store,
    store_root, stored_time, Recipe, INHERITED, MAX_AGE,
};

const LIBRARIES: [&str; 2] = ["libduckdb.a", "libduckdb_static_extension_autoregister.a"];

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("duckdb-store-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A build's output directory holding both libraries, each with `content`.
fn built(base: &Path, name: &str, content: &str) -> Vec<PathBuf> {
    let out = base.join(name);
    fs::create_dir_all(&out).unwrap();
    LIBRARIES
        .iter()
        .map(|library| {
            let path = out.join(library);
            fs::write(&path, content).unwrap();
            path
        })
        .collect()
}

fn paths(built: &[PathBuf]) -> Vec<&Path> {
    built.iter().map(PathBuf::as_path).collect()
}

/// The parts a real recipe has, each replaceable by `change`.
fn recipe(change: Option<(&str, &str)>) -> Recipe {
    let mut recipe = Recipe::new();
    for (label, value) in [
        ("source", "archive bytes"),
        ("build script", "fn main() {}"),
        ("version", "1.20001.0"),
        ("files", "duckdb/a.cpp\nduckdb/b.cpp"),
        ("compiler", "/usr/bin/c++"),
        ("arguments", "-O0\n-std=c++17\n-DNDEBUG"),
        ("compiler version", "clang 21.0.0"),
        ("target", "aarch64-apple-darwin"),
    ] {
        let value = match change {
            Some((changed, new)) if changed == label => new,
            _ => value,
        };
        recipe.push(label, value.as_bytes());
    }
    recipe
}

#[test]
fn a_change_to_any_one_part_changes_the_key() {
    let unchanged = recipe(None).key();
    assert_eq!(unchanged, recipe(None).key());
    assert_eq!(unchanged.len(), 64);
    for (label, new) in [
        ("source", "other archive bytes"),
        ("build script", "fn main() { }"),
        ("version", "1.20002.0"),
        (
            "files",
            "duckdb/a.cpp\nduckdb/b.cpp\nduckdb/extension/json.cpp",
        ),
        ("compiler", "/opt/bin/c++"),
        ("arguments", "-O3\n-std=c++17\n-DNDEBUG"),
        ("compiler version", "clang 21.0.1"),
        ("target", "x86_64-apple-darwin"),
    ] {
        assert_ne!(unchanged, recipe(Some((label, new))).key(), "{label}");
    }
}

#[test]
fn parts_do_not_run_together() {
    let mut joined = Recipe::new();
    joined.push("a", b"bc");
    let mut split = Recipe::new();
    split.push("ab", b"c");
    assert_ne!(joined.key(), split.key());

    let mut one = Recipe::new();
    one.push("a", b"xy");
    let mut two = Recipe::new();
    two.push("a", b"x");
    two.push("", b"y");
    assert_ne!(one.key(), two.key());
}

#[test]
fn the_recipe_text_names_a_small_part_and_hashes_a_large_one() {
    let mut recipe = Recipe::new();
    recipe.push("arguments", b"-O0");
    recipe.push("source", &vec![0xff; 20_000]);
    let text = recipe.text();
    assert!(text.contains("== arguments\n-O0\n"), "{text}");
    assert!(text.contains("== source\nsha256 "), "{text}");
    assert!(text.contains(" of 20000 bytes"), "{text}");
}

#[test]
fn two_checkouts_make_one_key_from_the_same_arguments() {
    let key_in = |checkout: &str| {
        let source = Path::new(checkout).join("target/duckdb-sources/0123456789abcdef");
        let include = format!("-I{}", source.join("duckdb/src/include").display());
        let mut recipe = Recipe::new();
        recipe.push(
            "arguments",
            relative_to_source(&include, &source).as_bytes(),
        );
        (recipe.key(), recipe.text().to_owned())
    };
    let (first, text) = key_in("/work/first");
    assert_eq!(first, key_in("/elsewhere/second").0);
    assert!(text.contains("-I<src>/duckdb/src/include"), "{text}");

    // A path outside the unpacked source is left alone, so it still tells two
    // checkouts apart.
    let source = Path::new("/work/first/target/duckdb-sources/0123456789abcdef");
    assert_eq!(
        relative_to_source("-I/work/first/include", source),
        "-I/work/first/include"
    );
}

#[test]
fn a_variable_the_compiler_reads_for_itself_changes_the_key() {
    let key_with = |set: Option<(&str, &str)>| {
        let mut recipe = Recipe::new();
        push_inherited(&mut recipe, |name| match set {
            Some((variable, value)) if variable == name => Some(value.into()),
            _ => None,
        });
        recipe.key()
    };
    let none = key_with(None);
    assert_eq!(none, key_with(None));
    assert_eq!(none, key_with(Some(("NOT_READ_BY_A_COMPILER", "x"))));
    let mut keys = vec![none];
    for variable in INHERITED {
        keys.push(key_with(Some((variable, "/some/where"))));
        // Set to nothing is not unset: an empty SDKROOT is still read.
        keys.push(key_with(Some((variable, ""))));
    }
    keys.push(key_with(Some(("SDKROOT", "/some/where/else"))));
    let distinct: std::collections::HashSet<_> = keys.iter().collect();
    assert_eq!(distinct.len(), keys.len());
}

#[test]
fn the_header_search_list_leaves_out_the_directory_the_compiler_ran_in() {
    let printed = |ran_in: &str| {
        format!(
            "Apple clang version 21.0.0\n \"/usr/bin/clang\" -cc1 -fdebug-compilation-dir={ran_in}\n\
             #include \"...\" search starts here:\n#include <...> search starts here:\n \
             /usr/local/include\n /Library/SDKs/MacOSX.sdk/usr/include\nEnd of search list.\n\
             # 1 \"/dev/null\"\n"
        )
    };
    let list = include_search_list(&printed("/work/first")).unwrap();
    assert_eq!(
        list,
        "/usr/local/include\n/Library/SDKs/MacOSX.sdk/usr/include"
    );
    assert_eq!(
        include_search_list(&printed("/elsewhere/second")).unwrap(),
        list
    );
    assert_eq!(include_search_list("clang: error: no input files"), None);
    assert_eq!(
        include_search_list("#include <...> search starts here:\n /usr/include\n"),
        None
    );
}

#[test]
fn the_gate_turns_off_the_variable_the_build_script_reads() {
    assert_eq!(crate::isolate::DUCKDB_STORE_SETTING, bundled_cache::SETTING);
    let off = Some(OsStr::new("off"));
    assert_eq!(
        store_root(off, None, Some(OsStr::new("/Users/someone")), true),
        None
    );
}

#[test]
fn where_the_store_is() {
    let os = |text: &'static str| Some(OsStr::new(text));
    let home = os("/Users/someone");
    let default = Some(PathBuf::from(
        "/Users/someone/.cache/meridian/brightfield/duckdb-bundled",
    ));
    assert_eq!(store_root(None, None, home, true), default);
    // An empty `CI` is not a hosted run.
    assert_eq!(store_root(None, os(""), home, true), default);
    assert_eq!(
        store_root(os("/named/store"), None, home, true),
        Some("/named/store".into())
    );
    // A directory someone named is used under `CI` too.
    assert_eq!(
        store_root(os("/named/store"), os("true"), home, true),
        Some("/named/store".into())
    );

    for off in ["off", "0", ""] {
        assert_eq!(store_root(os(off), None, home, true), None, "{off:?}");
    }
    assert_eq!(store_root(None, os("true"), home, true), None);
    assert_eq!(store_root(None, None, None, true), None);
    assert_eq!(store_root(None, None, home, false), None);
    assert_eq!(store_root(os("/named/store"), None, home, false), None);
    // A relative directory would be a different place for each crate's build.
    assert_eq!(store_root(os("relative/store"), None, home, true), None);
    assert_eq!(store_root(None, None, os("relative-home"), true), None);
}

#[test]
fn a_stored_build_is_found_with_its_bytes_and_its_recipe() {
    let base = scratch("found");
    let root = base.join("store");
    assert_eq!(lookup(&root, "key", &LIBRARIES), None);

    let libraries = built(&base, "out", "first");
    let entry = store(&root, "key", "the recipe", &paths(&libraries)).unwrap();
    assert_eq!(entry, root.join("key"));
    assert_eq!(lookup(&root, "key", &LIBRARIES), Some(entry.clone()));
    assert_eq!(lookup(&root, "other", &LIBRARIES), None);
    for library in LIBRARIES {
        assert_eq!(fs::read_to_string(entry.join(library)).unwrap(), "first");
    }
    assert_eq!(
        fs::read_to_string(entry.join("recipe.txt")).unwrap(),
        "the recipe"
    );
    // Older than any build's start, so cargo never takes a watched library
    // for one that changed since the build script last ran.
    for library in LIBRARIES {
        assert_eq!(
            fs::metadata(entry.join(library))
                .unwrap()
                .modified()
                .unwrap(),
            stored_time()
        );
    }
    // Nothing is left beside the entry.
    let left: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(left, ["key"]);
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn an_entry_that_is_not_whole_is_not_found_and_is_replaced() {
    let base = scratch("not-whole");
    let root = base.join("store");
    let libraries = built(&base, "out", "whole");

    // No marker: what a copy that died half way would be, had it been made in place.
    let entry = store(&root, "key", "", &paths(&libraries)).unwrap();
    fs::remove_file(entry.join(".complete")).unwrap();
    assert_eq!(lookup(&root, "key", &LIBRARIES), None);
    store(&root, "key", "", &paths(&libraries)).unwrap();
    assert!(lookup(&root, "key", &LIBRARIES).is_some());

    // A library missing, which a build that needs both must not link.
    fs::remove_file(entry.join(LIBRARIES[1])).unwrap();
    assert_eq!(lookup(&root, "key", &LIBRARIES), None);
    assert!(lookup(&root, "key", &LIBRARIES[..1]).is_some());
    store(&root, "key", "", &paths(&libraries)).unwrap();
    assert_eq!(
        fs::read_to_string(entry.join(LIBRARIES[1])).unwrap(),
        "whole"
    );
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn a_second_store_keeps_the_first_entry() {
    let base = scratch("second");
    let root = base.join("store");
    let first = built(&base, "first", "first");
    let second = built(&base, "second", "second");
    let entry = store(&root, "key", "", &paths(&first)).unwrap();
    assert_eq!(store(&root, "key", "", &paths(&second)).unwrap(), entry);
    assert_eq!(
        fs::read_to_string(entry.join(LIBRARIES[0])).unwrap(),
        "first"
    );
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn stores_at_once_leave_one_whole_entry() {
    let base = scratch("at-once");
    let root = base.join("store");
    let contents = ["a", "b", "c", "d", "e", "f", "g", "h"];
    let outputs: Vec<_> = contents.iter().map(|c| built(&base, c, c)).collect();
    std::thread::scope(|scope| {
        for libraries in &outputs {
            let root = &root;
            scope.spawn(move || store(root, "key", "", &paths(libraries)).unwrap());
        }
    });
    let entry = lookup(&root, "key", &LIBRARIES).unwrap();
    // Both libraries are one build's, never one from each.
    let first = fs::read_to_string(entry.join(LIBRARIES[0])).unwrap();
    assert!(contents.contains(&first.as_str()));
    assert_eq!(fs::read_to_string(entry.join(LIBRARIES[1])).unwrap(), first);
    let left: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(left, ["key"]);
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn a_second_build_waits_for_the_first_and_then_finds_its_entry() {
    let base = scratch("waits");
    let root = base.join("store");
    let libraries = built(&base, "out", "first");
    let held = lock(&root, "key").unwrap();
    let (found, finding) = mpsc::channel();
    std::thread::scope(|scope| {
        let root = &root;
        scope.spawn(move || {
            let _held = lock(root, "key").unwrap();
            found.send(lookup(root, "key", &LIBRARIES)).unwrap();
        });
        // The second build is still waiting for the lock.
        assert!(finding.recv_timeout(Duration::from_millis(300)).is_err());
        // Another key's lock is not this one's.
        drop(lock(root, "other").unwrap());
        let entry = store(root, "key", "", &paths(&libraries)).unwrap();
        drop(held);
        assert_eq!(
            finding.recv_timeout(Duration::from_secs(30)).unwrap(),
            Some(entry)
        );
    });
    fs::remove_dir_all(&base).unwrap();
}

/// Every name in `root` but the lock files', sorted.
fn names(root: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(root)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().into_string().unwrap())
        .filter(|name| !name.ends_with(".lock"))
        .collect();
    names.sort();
    names
}

/// A name shaped like an entry's: 64 of one lowercase hex digit.
fn key_of(digit: &str) -> String {
    digit.repeat(64)
}

/// Prune until no key in `gone` has an entry, for up to ten seconds. Tests beside this
/// one start child processes, and a child holds a copy of every open lock file
/// between its fork and its exec, so a lock just dropped can stay taken for a
/// moment. A prune leaves a locked entry for the next one to remove.
fn prune_until_gone(root: &Path, keep: &str, gone: &[&String], now: SystemTime) {
    let deadline = Instant::now() + Duration::from_secs(10);
    prune(root, keep, MAX_AGE, now);
    while gone.iter().any(|key| root.join(key).exists()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
        prune(root, keep, MAX_AGE, now);
    }
}

#[test]
fn pruning_removes_only_what_no_build_has_linked_for_the_age() {
    let base = scratch("prune");
    let root = base.join("store");
    let libraries = built(&base, "out", "x");
    // Named so that they sort in this order.
    let [linked_since, new, old, old_held, old_kept] = ["1", "2", "a", "b", "c"].map(key_of);
    for key in [&linked_since, &new, &old, &old_held, &old_kept] {
        store(&root, key, "", &paths(&libraries)).unwrap();
        drop(lock(&root, key).unwrap());
    }
    fs::create_dir_all(root.join(".staging-1-0")).unwrap();

    // Nothing is old yet.
    let now = SystemTime::now();
    prune(&root, &new, MAX_AGE, now);
    assert_eq!(
        names(&root),
        [
            ".staging-1-0",
            &linked_since,
            &new,
            &old,
            &old_held,
            &old_kept
        ]
    );

    // Thirty-one days on, one entry has been linked again.
    let later = now + MAX_AGE + Duration::from_secs(24 * 60 * 60);
    let used = fs::File::options()
        .write(true)
        .open(root.join(&linked_since).join(".used"))
        .unwrap();
    used.set_modified(later).unwrap();
    // A build is looking another one up at this moment.
    let held = lock(&root, &old_held).unwrap();
    prune_until_gone(&root, &old_kept, &[&new, &old], later);
    assert_eq!(names(&root), [linked_since.as_str(), &old_held, &old_kept]);
    // A lock file is left, so a build waiting on one is still excluded.
    assert!(root.join(format!("{old}.lock")).is_file());

    // Once that build is done with it and it is still unused, it goes.
    drop(held);
    let used = fs::File::options()
        .write(true)
        .open(root.join(&old_held).join(".used"))
        .unwrap();
    used.set_modified(now).unwrap();
    prune_until_gone(&root, &old_kept, &[&old_held], later);
    assert_eq!(names(&root), [linked_since.as_str(), &old_kept]);
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn pruning_leaves_what_the_store_did_not_make() {
    let base = scratch("prune-others");
    let root = base.join("store");
    let libraries = built(&base, "out", "x");
    let [kept, old] = ["1", "a"].map(key_of);
    for key in [&kept, &old] {
        store(&root, key, "", &paths(&libraries)).unwrap();
    }
    let mut others = vec![
        "someone-elses".to_owned(),
        // Near an entry's name, but not one the store gives.
        "b".repeat(63),
        "B".repeat(64),
        "g".repeat(64),
        // An entry's name, as another content-addressed cache may use, with
        // none of the store's own files in it.
        key_of("c"),
        // Near a staging directory's name.
        ".staging-area".to_owned(),
        ".staging-1".to_owned(),
        ".staging-1-x".to_owned(),
    ];
    for other in &others {
        fs::create_dir_all(root.join(other)).unwrap();
        fs::write(root.join(other).join("theirs"), other).unwrap();
    }
    // A file of the store's in it does not make a folder the store's.
    fs::write(root.join("someone-elses/.used"), "").unwrap();

    let later = SystemTime::now() + MAX_AGE + Duration::from_secs(24 * 60 * 60);
    prune(&root, &kept, MAX_AGE, later);

    for other in &others {
        assert_eq!(
            fs::read_to_string(root.join(other).join("theirs")).ok(),
            Some(other.clone())
        );
        assert!(!root.join(format!("{other}.lock")).exists(), "{other}");
    }
    // The old entry went, so this run did prune.
    others.push(kept);
    others.sort();
    assert_eq!(names(&root), others);
    fs::remove_dir_all(&base).unwrap();
}
