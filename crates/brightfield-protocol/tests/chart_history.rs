//! A chart file's versions joined with its Protocol's version log: who made
//! each version, and whether its text is on this machine.
//!
//! The log (`protocol-versions.jsonl`) travels with the Protocol's folder and the
//! store's snapshots do not, so the list is the union of the two. The store is
//! pointed at a temporary folder, so no test reads or writes the home
//! directory.

use std::fs;
use std::path::{Path, PathBuf};

use arc::spec::{MANIFEST_FILENAME, VERSIONS_FILENAME};
use brightfield_protocol::chart_history::{HistoryKind, HistoryWay, LocalHistory, Who};
use brightfield_protocol::{ChartVersions, HistoryStore, VersionChange};

/// A Protocol folder with a `panels/` folder, and a store beside it, removed
/// when it drops.
struct Protocol {
    root: PathBuf,
    dir: PathBuf,
    store: HistoryStore,
}

impl Protocol {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("bf-chart-history-{}-{seq}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("protocol");
        fs::create_dir_all(dir.join("panels")).expect("the panels folder");
        fs::write(dir.join(MANIFEST_FILENAME), "name: p\nsteps: []\n").expect("the manifest");
        let store = HistoryStore::At(root.join("store"));
        Self {
            dir: fs::canonicalize(&dir).expect("the folder canonicalises"),
            root,
            store,
        }
    }

    fn panel(&self) -> PathBuf {
        self.dir.join("panels").join("chart.yaml")
    }

    /// One Save, as the window makes it.
    fn save(&self, text: &str) {
        let file = self.panel();
        let replaced = fs::read_to_string(&file).ok();
        let versions = ChartVersions::begin(&self.store, &file, replaced.as_deref());
        fs::write(&file, text).expect("write chart");
        versions.finish(text).expect("version recorded");
    }

    fn log(&self) -> PathBuf {
        self.dir.join(VERSIONS_FILENAME)
    }
}

impl Drop for Protocol {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn append(log: &Path, line: &str) {
    let mut text = fs::read_to_string(log).unwrap_or_default();
    text.push_str(line);
    text.push('\n');
    fs::write(log, text).expect("the log writes");
}

#[test]
fn a_store_entry_missing_from_the_log_is_listed() {
    let protocol = Protocol::new();
    protocol.save("plot: []\n");
    // An older arc kept the snapshot and wrote no log.
    fs::remove_file(protocol.log()).expect("the save wrote a log line");

    let list = protocol
        .store
        .versions(&protocol.panel())
        .expect("the list");
    assert_eq!(list.versions.len(), 1, "{:#?}", list.versions);
    let version = &list.versions[0];
    assert_eq!(
        version.who,
        Who::Brightfield,
        "who is read from the store's way"
    );
    assert!(version.on_this_machine);
}

#[test]
fn a_version_only_the_log_names_is_listed_as_not_on_this_machine() {
    let protocol = Protocol::new();
    append(
        &protocol.log(),
        r#"{"at":"2026-10-16T21:15:21.622Z","file":"panels/chart.yaml","kind":"save","interface":"mcp","version":"1792185321622-000-save"}"#,
    );
    append(
        &protocol.log(),
        r#"{"at":"2026-10-16T21:15:22.000Z","file":"panels/other.yaml","kind":"save","interface":"mcp","version":"1792185322000-000-save"}"#,
    );

    let list = protocol
        .store
        .versions(&protocol.panel())
        .expect("the list");
    assert_eq!(
        list.versions.len(),
        1,
        "only this panel's line: {:#?}",
        list.versions
    );
    let version = &list.versions[0];
    assert_eq!(version.id, "1792185321622-000-save");
    assert_eq!(version.who, Who::ArcMcp);
    assert_eq!(version.kind, HistoryKind::Save);
    assert!(!version.on_this_machine);
    assert_eq!(version.bytes, 0, "the store holds no text of it");
    assert_eq!(version.change, VersionChange::NoPredecessor);
    assert_eq!(
        version
            .at
            .duration_since(std::time::UNIX_EPOCH)
            .expect("after the epoch")
            .as_millis(),
        1_792_185_321_622
    );
}

#[test]
fn a_save_here_is_listed_once_newest_first_after_the_logs_older_version() {
    let protocol = Protocol::new();
    append(
        &protocol.log(),
        r#"{"at":"2026-10-16T21:15:21.622Z","file":"panels/chart.yaml","kind":"save","interface":"terminal","version":"1792185321622-000-save"}"#,
    );
    protocol.save("plot: []\n");

    let list = protocol
        .store
        .versions(&protocol.panel())
        .expect("the list");
    let who: Vec<(&Who, bool)> = list
        .versions
        .iter()
        .map(|v| (&v.who, v.on_this_machine))
        .collect();
    assert_eq!(
        who,
        [(&Who::Brightfield, true), (&Who::ArcCommandLine, false)],
        "{:#?}",
        list.versions
    );
    let (here, elsewhere) = (&list.versions[0], &list.versions[1]);
    assert_eq!(
        here.change,
        VersionChange::PredecessorNotHere,
        "the save here has no text of the version before it to compare with"
    );
    assert_eq!(elsewhere.change, VersionChange::NoPredecessor);
    assert_eq!(elsewhere.bytes, 0);
}

#[test]
fn an_unreadable_log_lists_the_stores_versions() {
    let protocol = Protocol::new();
    protocol.save("plot: []\n");
    // Not UTF-8, so the log does not read as text.
    fs::write(protocol.log(), [0xff, 0xfe, b'\n']).expect("the log writes");

    let list = protocol
        .store
        .versions(&protocol.panel())
        .expect("the store's versions are listed");
    assert_eq!(list.versions.len(), 1, "{:#?}", list.versions);
    assert!(list.versions[0].on_this_machine);
    assert_eq!(list.versions[0].who, Who::Brightfield);
}

/// arc itself records a version of a panel in a nested folder, of the
/// Protocol's `arcform.yaml`, and of an `arcform.yaml` not yet written in a
/// folder inside the Protocol's (whose log is its own folder's, not the outer
/// Protocol's), through its own public history, into a store of its own. Brightfield finds each under the same file, from a store that
/// lacks it and from arc's own: the guard on the rules Brightfield mirrors to
/// find a file's log and its name there.
#[test]
fn arc_s_own_records_are_found_under_the_same_file() {
    let protocol = Protocol::new();
    let nested = protocol.dir.join("panels").join("deep").join("chart.yaml");
    fs::create_dir_all(nested.parent().expect("a folder")).expect("the nested folder");
    let manifest = protocol.dir.join(MANIFEST_FILENAME);
    let unwritten = protocol.dir.join("fresh").join(MANIFEST_FILENAME);
    fs::create_dir_all(unwritten.parent().expect("a folder")).expect("the fresh folder");
    let arc_root = protocol.root.join("arc-store");
    let arc = LocalHistory::at_root(&arc_root).reached_by(HistoryWay::MCP);

    for (file, text) in [
        (&nested, "plot: []\n"),
        (&manifest, "name: p\nsteps: []\n# edited\n"),
        (&unwritten, "name: fresh\nsteps: []\n"),
    ] {
        let entry = arc
            .record_save_for_file(file, text)
            .expect("arc records the version")
            .expect("a new entry");
        for (store, here) in [
            (protocol.store.clone(), false),
            (HistoryStore::At(arc_root.clone()), true),
        ] {
            let list = store.versions(file).expect("the list");
            let found = list
                .versions
                .iter()
                .find(|v| v.id == entry.id)
                .unwrap_or_else(|| {
                    panic!(
                        "{} lists no {}: {:#?}",
                        file.display(),
                        entry.id,
                        list.versions
                    )
                });
            assert_eq!(found.who, Who::ArcMcp, "{}", file.display());
            assert_eq!(found.on_this_machine, here, "{}", file.display());
        }
    }
}

#[test]
fn the_interface_word_names_who() {
    assert_eq!(Who::from_interface(Some("brightfield")), Who::Brightfield);
    assert_eq!(Who::from_interface(Some("terminal")), Who::ArcCommandLine);
    assert_eq!(Who::from_interface(Some("mcp")), Who::ArcMcp);
    assert_eq!(
        Who::from_interface(Some("notebook")),
        Who::Other("notebook".to_string())
    );
    assert_eq!(Who::from_interface(None), Who::Unknown);
}

#[test]
fn moving_a_chart_moves_its_snapshots_and_log_entries_and_leaves_the_old_path_empty() {
    let protocol = Protocol::new();
    let charts = protocol.dir.join("charts");
    fs::create_dir_all(&charts).expect("charts dir");
    let old = charts.join("a.yaml");
    let other = charts.join("b.yaml");
    let new = charts.join("spread.yaml");

    let save_at = |file: &Path, text: &str| {
        let replaced = fs::read_to_string(file).ok();
        let versions = ChartVersions::begin(&protocol.store, file, replaced.as_deref());
        fs::write(file, text).expect("write chart");
        versions.finish(text).expect("version recorded");
    };
    save_at(&old, "plot:\n  - mark: dot\n    x: a\n    y: b\n");
    save_at(&old, "plot:\n  - mark: bar\n    x: a\n    y: c\n");
    save_at(&other, "plot:\n  - mark: line\n    x: d\n    y: e\n");
    // Also include a remote-machine log-only entry for `old` and an older `arcform-log.txt` entry.
    append(
        &protocol.log(),
        r#"{"at":"2026-10-16T21:15:21.622Z","file":"charts/a.yaml","kind":"save","interface":"mcp","version":"1792185321622-000-save"}"#,
    );
    append(
        &protocol.dir.join("arcform-log.txt"),
        r#"{"at":"2026-10-15T10:00:00.000Z","file":"charts/a.yaml","kind":"save","interface":"terminal","version":"1792058400000-000-save"}"#,
    );

    let before = protocol.store.versions(&old).expect("old versions");
    assert_eq!(before.versions.len(), 4, "{:#?}", before.versions);
    let before_texts: Vec<Option<String>> = before
        .versions
        .iter()
        .map(|v| {
            v.on_this_machine
                .then(|| protocol.store.read_version(&old, &v.id).expect("read old"))
        })
        .collect();
    let other_before = protocol.store.versions(&other).expect("other versions");

    fs::rename(&old, &new).expect("rename file");
    protocol
        .store
        .move_file(&old, &new)
        .expect("move version history");

    let after = protocol.store.versions(&new).expect("new versions");
    let after_ids: Vec<&str> = after.versions.iter().map(|v| v.id.as_str()).collect();
    let before_ids: Vec<&str> = before.versions.iter().map(|v| v.id.as_str()).collect();
    assert_eq!(after_ids, before_ids, "same versions in same order");
    let after_texts: Vec<Option<String>> = after
        .versions
        .iter()
        .map(|v| {
            v.on_this_machine
                .then(|| protocol.store.read_version(&new, &v.id).expect("read new"))
        })
        .collect();
    assert_eq!(after_texts, before_texts, "exact snapshot texts preserved");

    let old_after = protocol.store.versions(&old).expect("old path lists");
    assert!(
        old_after.versions.is_empty(),
        "old path has no leftover history: {:#?}",
        old_after.versions
    );

    let other_after = protocol.store.versions(&other).expect("other unchanged");
    assert_eq!(other_after.versions, other_before.versions);

    // Renaming the whole Protocol folder afterwards still lets arc adopt the renamed chart's history.
    let moved_proto = protocol.root.join("protocol-moved");
    fs::rename(&protocol.dir, &moved_proto).expect("rename protocol folder");
    let moved_chart = moved_proto.join("charts").join("spread.yaml");
    let adopted = protocol
        .store
        .versions(&moved_chart)
        .expect("adopted versions");
    let adopted_ids: Vec<&str> = adopted.versions.iter().map(|v| v.id.as_str()).collect();
    assert_eq!(adopted_ids, before_ids);
    for (v, expected) in adopted.versions.iter().zip(&before_texts) {
        if let Some(expected) = expected {
            assert_eq!(
                protocol
                    .store
                    .read_version(&moved_chart, &v.id)
                    .expect("adopted text"),
                *expected
            );
        }
    }
}

#[test]
fn moving_a_chart_after_a_protocol_folder_move_adopts_before_moving() {
    let protocol = Protocol::new();
    let charts = protocol.dir.join("charts");
    fs::create_dir_all(&charts).expect("charts dir");
    let orig = charts.join("a.yaml");
    let versions = ChartVersions::begin(&protocol.store, &orig, None);
    fs::write(&orig, "plot:\n  - mark: dot\n    x: a\n    y: b\n").expect("write");
    versions
        .finish("plot:\n  - mark: dot\n    x: a\n    y: b\n")
        .expect("record");

    // Rename the Protocol folder without opening or reading `a.yaml` history first.
    let moved_proto = protocol.root.join("protocol-renamed");
    fs::rename(&protocol.dir, &moved_proto).expect("rename protocol");
    let moved_old = moved_proto.join("charts").join("a.yaml");
    let moved_new = moved_proto.join("charts").join("b.yaml");
    fs::rename(&moved_old, &moved_new).expect("rename chart");

    protocol
        .store
        .move_file(&moved_old, &moved_new)
        .expect("adopts then moves");

    let list = protocol.store.versions(&moved_new).expect("list new");
    assert_eq!(list.versions.len(), 1, "{:#?}", list.versions);
    assert!(list.versions[0].on_this_machine);
    assert_eq!(
        protocol
            .store
            .read_version(&moved_new, &list.versions[0].id)
            .expect("read"),
        "plot:\n  - mark: dot\n    x: a\n    y: b\n"
    );
}

#[test]
fn moving_a_chart_onto_a_path_with_existing_history_merges_and_cleans_old_key() {
    let protocol = Protocol::new();
    let charts = protocol.dir.join("charts");
    fs::create_dir_all(&charts).expect("charts dir");
    let old = charts.join("a.yaml");
    let target = charts.join("b.yaml");

    let save_at = |file: &Path, text: &str| {
        let replaced = fs::read_to_string(file).ok();
        let versions = ChartVersions::begin(&protocol.store, file, replaced.as_deref());
        fs::write(file, text).expect("write chart");
        versions.finish(text).expect("version recorded");
    };
    save_at(&target, "plot:\n  - mark: bar\n    x: old_b\n");
    fs::remove_file(&target).expect("delete b");
    save_at(&old, "plot:\n  - mark: dot\n    x: from_a\n");

    fs::rename(&old, &target).expect("rename a -> b");
    protocol.store.move_file(&old, &target).expect("merge move");

    let list = protocol.store.versions(&target).expect("merged list");
    assert_eq!(list.versions.len(), 2, "{:#?}", list.versions);
    assert!(list.versions.iter().all(|v| v.on_this_machine));
    let texts: Vec<String> = list
        .versions
        .iter()
        .map(|v| protocol.store.read_version(&target, &v.id).expect("read"))
        .collect();
    assert!(texts.iter().any(|t| t.contains("from_a")), "{texts:?}");
    assert!(texts.iter().any(|t| t.contains("old_b")), "{texts:?}");
    assert!(protocol
        .store
        .versions(&old)
        .expect("old empty")
        .versions
        .is_empty());
}

#[test]
fn moving_without_a_local_store_still_rewrites_the_version_log() {
    let protocol = Protocol::new();
    let charts = protocol.dir.join("charts");
    fs::create_dir_all(&charts).expect("charts dir");
    let old = charts.join("a.yaml");
    let new = charts.join("b.yaml");
    fs::write(&new, "plot: []\n").expect("write");
    append(
        &protocol.log(),
        r#"{"at":"2026-10-16T21:15:21.622Z","file":"charts/a.yaml","kind":"save","interface":"brightfield","version":"1792185321622-000-save"}"#,
    );

    brightfield_protocol::move_file_versions(None, &old, &new).expect("rewrites log");

    let text = fs::read_to_string(protocol.log()).expect("log");
    assert!(text.contains(r#""file":"charts/b.yaml""#), "{text}");
    assert!(!text.contains(r#""file":"charts/a.yaml""#), "{text}");
}

#[test]
fn a_blocked_store_move_leaves_the_version_log_untouched() {
    let protocol = Protocol::new();
    let charts = protocol.dir.join("charts");
    fs::create_dir_all(&charts).expect("charts dir");
    let old = charts.join("a.yaml");
    let new = charts.join("b.yaml");

    let versions = ChartVersions::begin(&protocol.store, &old, None);
    fs::write(&old, "plot: []\n").expect("write");
    versions.finish("plot: []\n").expect("record");

    // Block the target key directory with a regular file in the store.
    let store_root = match &protocol.store {
        HistoryStore::At(root) => root.clone(),
        HistoryStore::Arcform => unreachable!(),
    };
    let blocker = {
        let local = LocalHistory::at_root(&store_root);
        let _ = local.record_save_for_file(&new, "plot: [x]\n");
        // Find the key dir created for `new` and replace it with a regular file.
        let new_canonical = fs::canonicalize(&charts).unwrap().join("b.yaml");
        fs::read_dir(&store_root)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| {
                fs::read_to_string(p.join("spec-path"))
                    .is_ok_and(|s| s.trim() == new_canonical.display().to_string())
            })
            .expect("found new key dir")
    };
    fs::remove_dir_all(&blocker).expect("remove dir");
    fs::write(&blocker, "not a directory\n").expect("block with file");

    fs::rename(&old, &new).expect("rename file");
    let err = protocol
        .store
        .move_file(&old, &new)
        .expect_err("blocked target dir fails");
    assert!(err.reason().contains("not a folder"), "{err}");

    // The log still names `charts/a.yaml` so snapshots and log stay aligned.
    let log = fs::read_to_string(protocol.log()).expect("log");
    assert!(log.contains(r#""file":"charts/a.yaml""#), "{log}");
}
