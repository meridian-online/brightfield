//! The first flat open of a process prunes the column records of lone files that have gone, on a
//! thread the open does not wait for.
//!
//! One test, since the prune runs once per process: a record planted after another test's open
//! would never meet it.

// The test holds the prune with a named pipe.
#![cfg(unix)]

use std::sync::mpsc;
use std::time::{Duration, Instant};

use brightfield_shell::column_record::{self, SourceRecord, SourceStamp};
use brightfield_shell::data_file::{self, OpenOptions};

/// Far longer than either step takes, so only a step that never happens reaches it.
const LIMIT: Duration = Duration::from_secs(60);

/// One record is a named pipe, which holds the prune until the test writes to it, so an open that
/// waited for the prune would not finish.
#[test]
fn the_first_flat_open_prunes_a_gone_files_record_without_waiting() {
    let root = tempfile::tempdir().unwrap();
    std::env::set_var(
        brightfield_shell::startup::CONFIG_DIR_VAR,
        root.path().join("config"),
    );
    let datasets = brightfield_shell::starts::datasets_dir();
    assert!(datasets.starts_with(root.path()), "{}", datasets.display());

    let input = root.path().join("input");
    std::fs::create_dir_all(&input).unwrap();
    let opened = input.join("opened.csv");
    std::fs::write(&opened, "region,units\nNorth,3\nSouth,5\n").unwrap();
    let stale = datasets.join("records").join("stale");
    let record = SourceRecord {
        source: Some(SourceStamp {
            size: 1,
            modified: 1,
            path: Some(input.join("deleted.csv")),
        }),
        ..SourceRecord::default()
    };
    column_record::write_record(&stale.join("datapackage.json"), "source", &record).unwrap();
    assert!(stale.exists());

    let held = datasets.join("records").join("held");
    std::fs::create_dir_all(&held).unwrap();
    let pipe = held.join("datapackage.json");
    let made = std::process::Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .expect("mkfifo runs");
    assert!(made.success(), "the pipe is made");

    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        let options = OpenOptions {
            type_source: None,
            ..OpenOptions::default()
        };
        let answer = data_file::open_traced(&opened.to_string_lossy(), &options).map(|_| ());
        let _ = done.send(answer);
    });
    finished
        .recv_timeout(LIMIT)
        .expect("the open finishes while the prune is held")
        .expect("the file opens");

    // Opening the pipe to write waits for the prune to be reading it, so this also shows the prune
    // was still held after the open finished.
    let (wrote, released) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = wrote.send(std::fs::write(&pipe, "{}"));
    });
    released
        .recv_timeout(LIMIT)
        .expect("the prune reads the held record")
        .expect("the pipe is written");
    let deadline = Instant::now() + LIMIT;
    while stale.exists() {
        assert!(
            Instant::now() < deadline,
            "the gone file's record was not pruned"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
