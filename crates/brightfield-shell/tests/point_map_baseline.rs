//! **A committed baseline, in both themes, for a table whose columns are a
//! coordinate pair** — the AC4 half of `point-map-kind`. The structural half
//! mirrors `tests/dashboard_baseline.rs`, which explains at length why the
//! choice table runs ahead of the photograph: an image diff reddens on a font
//! bump exactly as loudly as on a moved tile choice, and a reviewer holding
//! one red baseline cannot tell which of those happened.
//!
//! The map draws the bundled countries behind its points, as it does over a
//! file whose Protocol holds them: the open is handed a copy of a Protocol's
//! countries table, made by the same calls an own file's open makes, in a
//! scratch folder of this file's. The picture is the flat open's, so it moves
//! only where the countries do; a Protocol's spine would carry a run's time.
//!
//! Regenerate with: `UPDATE_SNAPSHOTS=1 cargo +1.95.0 test -p brightfield-shell
//! --test gpu point_map_baseline::`.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use brightfield_shell::boundaries::{add_countries, backdrop_copy};
use brightfield_shell::capture::capture_png;
use brightfield_shell::dashboard::{ChosenBy, Dashboard};
use brightfield_shell::data_file::OpenOptions;
use brightfield_shell::design::Mode;
use brightfield_shell::run::{arc_with_args, Runner};
use brightfield_shell::window::Boot;
use brightfield_shell::{chart_kinds, data_file};

/// Device pixels per logical point — `tests/dashboard_baseline.rs`'s scale.
const SCALE: f32 = 1.0;

/// The committed table: a coordinate pair named so the column-name tier of
/// `dashboard::coordinate_pair` finds it (a `cargo test` binary carries no
/// FineType bundle, so the label tier never fires here — the same reason
/// `tests/dashboard_baseline.rs` documents for its own fixture), plus one
/// ordinary measure so the baseline also proves a coordinate pair does not
/// swallow every numeric column in the file.
///
/// Three columns, four tiles: the pair's joint map, and then one histogram per
/// column — the two coordinates' included.
fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/point_map_baseline.csv")
}

/// A Parquet copy of a Protocol's countries table, made once: a scratch
/// Protocol given the bundled countries and run, then copied as the open of an
/// own file copies them.
fn countries() -> &'static Path {
    static COPY: OnceLock<PathBuf> = OnceLock::new();
    COPY.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "point_map_baseline_countries_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["history", "db"] {
            std::fs::create_dir_all(root.join(sub)).expect("a scratch folder");
        }
        std::env::set_var("ARCFORM_HISTORY_DIR", root.join("history"));
        std::env::set_var("ARCFORM_DB_DIR", root.join("db"));
        let runner = Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"));
        let init = arc_with_args(&runner, &root, &["init", "map"]);
        assert!(init.succeeded, "arc init: {}", init.stderr);
        let dir = root.join("map");
        add_countries(&runner, &dir).expect("the countries are added");
        let run = arc_with_args(&runner, &dir, &["run"]);
        assert!(run.succeeded, "the run: {}{}", run.stdout, run.stderr);
        backdrop_copy(&dir).expect("the countries are copied")
    })
}

/// Held by each test for its whole length. Every open writes the generated
/// spec to the same scratch file, and a window watching that file says in its
/// status bar that the spec changed on disk when another test's open rewrites
/// it, which would put that line in the picture.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn one_at_a_time() -> MutexGuard<'static, ()> {
    ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The open every test here makes, its map drawing the countries.
fn options() -> OpenOptions {
    OpenOptions {
        countries: Some(countries().to_path_buf()),
        ..OpenOptions::default()
    }
}

/// The fixture, opened.
fn opened() -> data_file::OpenedFile {
    let path = fixture();
    let chosen = path.to_str().expect("utf-8 fixture path");
    data_file::open_traced(chosen, &options())
        .unwrap_or_else(|e| panic!("open {}: {e}", path.display()))
        .0
}

/// The window over the fixture.
fn boot() -> Boot {
    let path = fixture();
    let chosen = path.to_str().expect("utf-8 fixture path");
    Boot::data_file_with(chosen, &options())
        .unwrap_or_else(|e| panic!("open {}: {e}", path.display()))
}

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(&dir).ok();
    dir.join(format!("{name}.capture.png"))
}

/// **The tile choice, as a table** — `tests/dashboard_baseline.rs`'s device,
/// over a fixture where the choice is a pair rather than four singles.
fn assert_choices(dash: &Dashboard) {
    let tiles = dash.tiles();
    let drawn: Vec<(&str, &str)> = tiles
        .iter()
        .map(|t| (t.column(), t.kind().as_str()))
        .collect();
    assert_eq!(
        drawn,
        vec![
            ("longitude", chart_kinds::POINT_MAP.as_str()),
            ("longitude", chart_kinds::BINNED_HISTOGRAM.as_str()),
            ("latitude", chart_kinds::BINNED_HISTOGRAM.as_str()),
            ("reading", chart_kinds::BINNED_HISTOGRAM.as_str()),
        ],
        "the fixture has three columns and a coordinate pair among them, so \
         this dashboard should hold the pair's joint map and a histogram for \
         every column — it holds {drawn:?}"
    );

    let map = &tiles[0];
    assert_eq!(
        map.kind(),
        chart_kinds::POINT_MAP,
        "the first tile is not the point map — the generator's tile choices \
         have moved"
    );
    assert_eq!(map.column(), "longitude", "the map's primary column moved");
    assert_eq!(
        map.paired_column(),
        Some("latitude"),
        "the map's paired column moved"
    );
    match map.chosen_by() {
        ChosenBy::CoordinatePair { latitude, rule } => {
            assert_eq!(latitude, "latitude");
            assert_eq!(
                *rule, "name",
                "a test binary carries no FineType bundle, so the pair should \
                 have been found by column name, not by label"
            );
        }
        other => panic!("the map tile's chosen_by moved: {other:?}"),
    }

    let reading = &tiles[3];
    assert_eq!(reading.column(), "reading");
    assert_eq!(
        reading.kind(),
        chart_kinds::BINNED_HISTOGRAM,
        "the third column's tile choice moved"
    );

    assert!(
        dash.omitted().is_empty(),
        "a column was left out of this dashboard: {:?}",
        dash.omitted()
    );
}

/// **The structural claim**, on its own — so a reader of a red pixel test
/// finds this line first and knows whether the choice or only the ink moved.
#[test]
fn the_joint_map_and_a_histogram_per_column_are_the_tiles_this_table_earns() {
    let _serial = one_at_a_time();
    assert_choices(&opened().dashboard);
}

/// **The generated dashboard for a coordinate pair, as pixels — light.**
#[test]
fn the_point_map_dashboard_light_baseline() {
    let _serial = one_at_a_time();

    let opened = opened();
    assert_choices(&opened.dashboard);
    let spec = opened.dashboard.to_spec();
    assert!(
        spec.contains("mark: geo") && spec.contains("iso_a3 <> 'ATA'"),
        "the map draws no countries, or keeps Antarctica for points far north of it, so the \
         picture below is not of the map this change draws\n{spec}"
    );
    assert_eq!(
        opened.composed.plots.len(),
        opened.dashboard.tiles().len(),
        "the walk chose {} tiles and the composition placed {} plots, so the \
         image below is not a picture of those choices",
        opened.dashboard.tiles().len(),
        opened.composed.plots.len()
    );
    drop(opened);

    std::env::remove_var(brightfield_shell::devtools::DEVTOOLS_VAR);
    let out = scratch("point_map_light");
    let (w, h) = capture_png(boot(), Mode::Light, SCALE, &out, Vec::new())
        .unwrap_or_else(|e| panic!("capture point_map_light: {e}"));
    assert!(w > 0 && h > 0, "point_map_light: empty capture");

    let image = image::open(&out)
        .unwrap_or_else(|e| panic!("read capture {}: {e}", out.display()))
        .to_rgba8();
    egui_kittest::image_snapshot(&image, "point_map_light");
}

/// **The same dashboard in dark.**
#[test]
fn the_point_map_dashboard_dark_baseline() {
    let _serial = one_at_a_time();

    std::env::remove_var(brightfield_shell::devtools::DEVTOOLS_VAR);
    let out = scratch("point_map_dark");
    let (w, h) = capture_png(boot(), Mode::Dark, SCALE, &out, Vec::new())
        .unwrap_or_else(|e| panic!("capture point_map_dark: {e}"));
    assert!(w > 0 && h > 0, "point_map_dark: empty capture");

    let image = image::open(&out)
        .unwrap_or_else(|e| panic!("read capture {}: {e}", out.display()))
        .to_rgba8();
    egui_kittest::image_snapshot(&image, "point_map_dark");
}
