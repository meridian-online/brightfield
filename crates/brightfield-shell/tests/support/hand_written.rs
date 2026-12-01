//! Hand-written Protocol fixtures in each shape the open standard names.
//!
//! Committed under `tests/data/hand-written/<shape>/`, each reading only files
//! inside its own folder. [`fixture`] copies one shape into a fresh temporary
//! directory so a test can trust, run or edit it without writing into the tree.

#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};

/// The eight shapes that arc loads cleanly (every fixture except [`REFUSED`]).
pub const STANDARD_SHAPES: &[&str] = &[
    "several_statements",
    "op_fetch_and_export",
    "command_declared",
    "command_undeclared_between",
    "explicit_empty",
    "create_then_upsert",
    "two_creators",
    "change_before_create",
];

/// The shape whose step order arc refuses: a step reads a table only a later
/// step creates.
pub const REFUSED: &str = "refused";

/// Every committed hand-written fixture shape.
pub const ALL_SHAPES: &[&str] = &[
    "several_statements",
    "op_fetch_and_export",
    "command_declared",
    "command_undeclared_between",
    "explicit_empty",
    "create_then_upsert",
    "two_creators",
    "change_before_create",
    "refused",
];

/// Path to the committed fixture directory for `shape`.
pub fn fixture_dir(shape: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/hand-written")
        .join(shape)
}

/// Copy `shape` into a fresh temporary directory so a test never writes into
/// the committed tree.
pub fn fixture(shape: &str) -> tempfile::TempDir {
    let src = fixture_dir(shape);
    assert!(
        src.is_dir(),
        "unknown hand-written fixture '{shape}' (expected directory at {})",
        src.display()
    );
    let dest = tempfile::TempDir::new().expect("a temporary directory for the fixture");
    copy_dir_all(&src, dest.path());
    dest
}

fn copy_dir_all(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap_or_else(|e| panic!("create directory {}: {e}", dst.display()));
    let mut entries: Vec<_> = fs::read_dir(src)
        .unwrap_or_else(|e| panic!("read directory {}: {e}", src.display()))
        .map(|entry| entry.unwrap_or_else(|e| panic!("directory entry in {}: {e}", src.display())))
        .collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let file_type = entry
            .file_type()
            .unwrap_or_else(|e| panic!("file type of {}: {e}", from.display()));
        if file_type.is_dir() {
            copy_dir_all(&from, &to);
        } else if file_type.is_file() {
            fs::copy(&from, &to)
                .unwrap_or_else(|e| panic!("copy {} to {}: {e}", from.display(), to.display()));
        } else {
            panic!("unexpected non-file entry in fixture: {}", from.display());
        }
    }
}
