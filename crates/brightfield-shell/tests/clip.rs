//! **The clip of the first hour is recorded by the real window**, over the
//! committed California Housing sample: a file dropped on the front door, its
//! dashboard, a brush and a copied chart.
//!
//! The recording checks its own beats and stops with an error when one did not
//! happen, so what is held here is that every beat happens today, that the
//! frames are pictures that change from beat to beat, and that a file nothing
//! can open is an error and not a clip. The frames go to a sink; the
//! encoder is held apart, over frames of its own.
//!
//! No FineType bundle sits beside a test binary, so the columns name no types
//! here; `brightfield-shot --clip` refuses to record without one.

use std::path::{Path, PathBuf};

use crate::support::harness::{housing, runner};
use brightfield_shell::clip::{
    own_folders, record_first_hour, Beat, ClipCapture, ClipReport, VideoWriter,
};
use brightfield_shell::design::Mode;

/// A folder of this test's own for everything a recording writes. Each test
/// has a process of its own under cargo-nextest, so the variables are this
/// one's.
fn own_home(name: &str) -> PathBuf {
    let home = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("clip-{name}"));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).expect("the test's own folder");
    for (name, folder) in own_folders(&home) {
        std::env::set_var(name, folder);
    }
    home
}

fn record(
    file: &Path,
    home: &Path,
    sink: impl FnMut(&image::RgbaImage) -> Result<(), String>,
) -> Result<ClipReport, String> {
    record_first_hour(
        ClipCapture {
            file,
            mode: Mode::Light,
            scale: 1.0,
            size: (1440.0, 900.0),
            runner: runner(),
            home: home.to_path_buf(),
        },
        sink,
    )
}

#[test]
fn the_clip_reaches_all_four_beats_and_each_draws_something_new() {
    let home = own_home("beats");
    let mut frames: Vec<image::RgbaImage> = Vec::new();
    let mut count = 0usize;
    // One frame in ten is enough to compare the beats by, and holds the
    // memory of the run down.
    let report = record(&housing(), &home, |frame| {
        if count.is_multiple_of(10) {
            frames.push(frame.clone());
        }
        count += 1;
        Ok(())
    })
    .expect("the first hour records");

    assert_eq!(report.frames, count);
    // arc made the file's database in the recording's folder, and so not in
    // the home folder's.
    assert!(
        std::fs::read_dir(home.join("db")).is_ok_and(|mut found| found.next().is_some()),
        "the recording's folder holds no database"
    );
    let beats: Vec<Beat> = report.beats.iter().map(|(beat, _)| *beat).collect();
    assert_eq!(
        beats,
        [Beat::Open, Beat::Dashboard, Beat::Brush, Beat::Copy]
    );
    assert!(report.plots > 1, "{report:?}");
    let (before, after) = report.rows;
    assert_eq!(before, 240, "the sample's rows: {report:?}");
    assert!(0 < after && after < before, "{report:?}");

    // The last frame before each beat ends, one against the next.
    let ends: Vec<usize> = report.beats[1..]
        .iter()
        .map(|(_, start)| start - 1)
        .chain([report.frames - 1])
        .collect();
    for pair in ends.windows(2) {
        let (a, b) = (&frames[pair[0] / 10], &frames[pair[1] / 10]);
        assert_eq!(a.dimensions(), (1440, 900));
        let moved = a.pixels().zip(b.pixels()).filter(|(a, b)| a != b).count();
        assert!(
            moved > 1_000,
            "two beats end on the same picture: {moved} pixels differ at frames {pair:?}"
        );
    }
}

#[test]
fn a_file_that_does_not_open_is_an_error_naming_the_beat() {
    let home = own_home("refused");
    let refused = record(&home.join("absent.csv"), &home, |_| Ok(()))
        .expect_err("a clip was recorded of a file that is not there");
    assert!(refused.contains("open beat"), "{refused}");
}

/// Needs `ffmpeg`, which the machines that run this suite have.
#[test]
fn an_unfinished_encode_leaves_the_clip_that_was_there() {
    let home = own_home("unfinished");
    let out = home.join("clip.mp4");
    std::fs::write(&out, "the last good clip").expect("the earlier clip writes");
    let frame = image::RgbaImage::new(64, 48);

    let mut stopped = VideoWriter::create(&out, (64, 48)).expect("ffmpeg starts");
    stopped.frame(&frame).expect("a frame is taken");
    drop(stopped);
    assert_eq!(std::fs::read(&out).expect("reads"), b"the last good clip");

    let mut finished = VideoWriter::create(&out, (64, 48)).expect("ffmpeg starts");
    finished.frame(&frame).expect("a frame is taken");
    finished.finish().expect("the clip is written");
    let written = std::fs::read(&out).expect("reads");
    assert_eq!(&written[4..8], b"ftyp", "the clip is not an MP4");
    let left: Vec<_> = std::fs::read_dir(&home)
        .expect("lists")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert_eq!(left, ["clip.mp4"], "a part-written file stayed behind");
}
