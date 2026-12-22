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
use std::process::Command;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use crate::support::harness::capture_path as scratch;
use brightfield_shell::boundaries::{add_countries, backdrop_copy};
use brightfield_shell::capture::capture_png;
use brightfield_shell::dashboard::{ChosenBy, Dashboard};
use brightfield_shell::data_file::OpenOptions;
use brightfield_shell::design::Mode;
use brightfield_shell::run::{arc_with_args, Runner};
use brightfield_shell::window::{Boot, CanvasHolds, MeridianApp};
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
        countries: data_file::CountriesBackdrop::File(countries().to_path_buf()),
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

/// The frames that switch a single-file drop from its calm Grid opening onto
/// its generated Chart dashboard (`show-chart`, `Cmd+Alt+C`) and let the plots
/// settle.
fn show_chart_script() -> Vec<Vec<egui::Event>> {
    vec![
        vec![egui::Event::Key {
            key: egui::Key::C,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND | egui::Modifiers::ALT,
        }],
        Vec::new(),
        Vec::new(),
        Vec::new(),
    ]
}

/// Confirm that [`show_chart_script`] puts the generated point-map dashboard
/// on the canvas before any snapshot is taken, so `UPDATE_SNAPSHOTS=1` cannot
/// silently photograph the Grid instead of the map.
fn assert_dashboard_is_what_is_being_photographed() {
    let mut app = MeridianApp::headless(boot(), Mode::Light);
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1662.0, 916.0));
    for _ in 0..3 {
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| app.draw(ui),
        );
    }
    for events in show_chart_script() {
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            },
            |ui| app.draw(ui),
        );
    }
    assert!(
        matches!(app.canvas_holds(), CanvasHolds::Dashboard { .. }),
        "point_map baseline script did not land on the generated dashboard: {:?}",
        app.canvas_holds()
    );
    assert!(
        app.canvas_panes().panes.iter().any(|p| p.name == "map"),
        "point_map baseline canvas drew no map pane: {:?}",
        app.canvas_panes().panes
    );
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

    assert_dashboard_is_what_is_being_photographed();
    std::env::remove_var(brightfield_shell::devtools::DEVTOOLS_VAR);
    let out = scratch("point_map_light");
    let (w, h) = capture_png(boot(), Mode::Light, SCALE, &out, show_chart_script())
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

    assert_dashboard_is_what_is_being_photographed();
    std::env::remove_var(brightfield_shell::devtools::DEVTOOLS_VAR);
    let out = scratch("point_map_dark");
    let (w, h) = capture_png(boot(), Mode::Dark, SCALE, &out, show_chart_script())
        .unwrap_or_else(|e| panic!("capture point_map_dark: {e}"));
    assert!(w > 0 && h > 0, "point_map_dark: empty capture");

    let image = image::open(&out)
        .unwrap_or_else(|e| panic!("read capture {}: {e}", out.display()))
        .to_rgba8();
    egui_kittest::image_snapshot(&image, "point_map_dark");
}

/// Regression check through the real `brightfield-shot` binary over a global
/// point map with a countries backdrop and regions enabled: adding a
/// single-letter `dst = 'U'` category over Africa and a disjoint numeric
/// `utc_offset` range over Eurasia must render byte-identically to the same
/// map without those columns, while differing from `regions: off` so the
/// assertion cannot pass vacuously if regions were not drawn.
#[test]
fn brightfield_shot_point_map_regions_omit_unrelated_codes_and_numeric_ranges() {
    let _serial = one_at_a_time();

    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("point_map_regions_shot_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create shot scratch dir");

    let countries_parquet = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("assets/boundaries/countries_110m.parquet")
        .canonicalize()
        .expect("bundled countries parquet exists");

    let mut noisy_csv = String::from("id,country,latitude,longitude,utc_offset,dst\n");
    let mut clean_csv = String::from("id,country,latitude,longitude\n");
    let mut id = 1_u32;
    let mut push_cluster =
        |lon0: f64, lat0: f64, countries: &[&str], utc_range: (f64, f64), dst: &str| {
            for i in 0..80_u32 {
                let lon = lon0 + f64::from(i % 10) * 1.2;
                let lat = lat0 + f64::from(i / 10) * 1.2;
                let country = countries[(i as usize) % countries.len()];
                let utc = utc_range.0 + (utc_range.1 - utc_range.0) * (f64::from(i % 8) / 7.0);
                noisy_csv.push_str(&format!(
                    "{id},{country},{lat:.2},{lon:.2},{utc:.1},{dst}\n"
                ));
                clean_csv.push_str(&format!("{id},{country},{lat:.2},{lon:.2}\n"));
                id += 1;
            }
        };
    push_cluster(-104.0, 34.0, &["United States"], (-8.0, -5.0), "A");
    push_cluster(-56.0, -20.0, &["Brazil"], (-5.0, -3.0), "S");
    push_cluster(
        14.0,
        -10.0,
        &["Nigeria", "Kenya", "Egypt", "Morocco", "Ghana"],
        (0.0, 2.0),
        "U",
    );
    push_cluster(
        68.0,
        36.0,
        &["France", "Germany", "India", "China", "Japan"],
        (4.0, 10.0),
        "E",
    );

    let noisy_csv_path = dir.join("noisy.csv");
    let clean_csv_path = dir.join("clean.csv");
    std::fs::write(&noisy_csv_path, noisy_csv).expect("write noisy csv");
    std::fs::write(&clean_csv_path, clean_csv).expect("write clean csv");

    let write_spec = |name: &str, csv_path: &Path, regions_off: bool| {
        let extra = if regions_off { "regions: off\n" } else { "" };
        let spec = format!(
            "data:\n  countries:\n    query: \"SELECT iso_a3, iso_a2, name, continent, geom::VARCHAR AS geom FROM '{}'\"\n  points:\n    file: '{}'\nplot:\n  - mark: geo\n    data: {{ from: countries, filter: \"iso_a3 <> 'ATA'\" }}\n    fill: \"#7f7a7530\"\n    stroke: \"var(--plot-background)\"\n    strokeWidth: 0.5\n  - mark: dot\n    data: {{ from: points }}\n    x: longitude\n    y: latitude\n    fill: \"#1f77b4\"\nprojectionType: equirectangular\nxDomain: [-180, 180]\nyDomain: [-60, 85]\nwidth: 960\nheight: 540\n{extra}",
            countries_parquet.display(),
            csv_path.display(),
        );
        // One file name in a folder each: the rails name the open file, and the
        // captures below are compared whole.
        let folder = dir.join(name);
        std::fs::create_dir_all(&folder).expect("create the spec's folder");
        let path = folder.join("map.yaml");
        std::fs::write(&path, spec).expect("write spec");
        path
    };

    let noisy_spec = write_spec("noisy", &noisy_csv_path, false);
    let clean_spec = write_spec("clean", &clean_csv_path, false);
    let off_spec = write_spec("off", &clean_csv_path, true);

    let shot_bin = PathBuf::from(
        std::env::var("CARGO_BIN_EXE_brightfield-shot").expect("cargo exposes brightfield-shot"),
    );
    let run_shot = |spec: &Path, out_name: &str| -> Vec<u8> {
        let out = dir.join(out_name);
        let output = Command::new(&shot_bin)
            .args(["--spec"])
            .arg(spec)
            .args(["--scale", "1.0", "--theme", "light", "--out"])
            .arg(&out)
            .output()
            .expect("brightfield-shot runs");
        assert!(
            output.status.success(),
            "brightfield-shot failed on {}:\nstdout: {}\nstderr: {}",
            spec.display(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        let img = image::open(&out).expect("valid PNG written by brightfield-shot");
        assert!(img.width() > 0 && img.height() > 0, "non-empty PNG");
        img.to_rgba8().into_raw()
    };

    let noisy_px = run_shot(&noisy_spec, "noisy.png");
    let clean_px = run_shot(&clean_spec, "clean.png");
    let off_px = run_shot(&off_spec, "off.png");

    assert_ne!(
        noisy_px, off_px,
        "regions must visibly render on the global point map so the check below is not vacuous"
    );
    assert_eq!(
        noisy_px, clean_px,
        "adding dst='U' and disjoint utc_offset values must not paint any leaked region labels onto the point map"
    );
}

/// Render check on a multi-column geographic CSV opened with default options:
/// turning dense regions off (`regions: off`) must still render visible
/// bundled land and country backdrop pixels behind the points in both light and
/// dark themes (verified against a borderless control with
/// `CountriesBackdrop::None`), while preserving the top inferred identity
/// tooltip channels.
#[test]
fn bundled_land_and_country_backdrop_borders_stay_visible_with_regions_off() {
    let _serial = one_at_a_time();

    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "point_map_backdrop_regions_off_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let csv = dir.join("global_airports.csv");
    let mut text = String::from("id,name,city,country,iata,latitude,longitude,altitude\n");
    let hubs = [
        (
            "New York Hub",
            "New York",
            "United States",
            "JFK",
            40.64,
            -73.78,
            13,
        ),
        (
            "London Hub",
            "London",
            "United Kingdom",
            "LHR",
            51.47,
            -0.45,
            83,
        ),
        ("Nairobi Hub", "Nairobi", "Kenya", "NBO", -1.32, 36.93, 5330),
        ("Tokyo Hub", "Tokyo", "Japan", "HND", 35.55, 139.78, 35),
        (
            "Sydney Hub",
            "Sydney",
            "Australia",
            "SYD",
            -33.95,
            151.18,
            21,
        ),
        (
            "Sao Paulo Hub",
            "Sao Paulo",
            "Brazil",
            "GRU",
            -23.43,
            -46.47,
            2459,
        ),
    ];
    for (i, (name, city, country, iata, lat, lon, alt)) in hubs.iter().enumerate() {
        use std::fmt::Write as _;
        let _ = writeln!(
            text,
            "{},{name},{city},{country},{iata},{lat},{lon},{alt}",
            i + 1
        );
    }
    std::fs::write(&csv, text).expect("write global airports CSV");
    let chosen = csv.to_str().expect("utf-8 csv path");

    // Verify default open wires both the bundled countries backdrop and
    // inferred identity tooltip channels even without a Protocol folder.
    let opened = data_file::open(chosen).expect("open global CSV with defaults");
    let hero = &opened.composed.plots[0];
    assert!(
        hero.marks.contains(&brightfield_spec::MarkKind::Geo),
        "default geo point map must include bundled countries backdrop: {:?}",
        hero.marks
    );
    let hover = hero.hover.as_ref().expect("hero map offers hover layer");
    assert_eq!(
        hover.tooltip_channels,
        vec![
            ("name".to_string(), "name".to_string()),
            ("city".to_string(), "city".to_string()),
            ("country".to_string(), "country".to_string()),
        ]
    );
    drop(opened);

    let render_with = |mode: Mode, with_backdrop: bool, tag: &str| -> Vec<u8> {
        let opts = if with_backdrop {
            OpenOptions::default()
        } else {
            OpenOptions {
                countries: data_file::CountriesBackdrop::None,
                ..OpenOptions::default()
            }
        };
        let boot = Boot::data_file_with(chosen, &opts).expect("boot geo CSV");
        let out = dir.join(format!("{tag}.png"));
        let (w, h) = brightfield_shell::capture::capture_png_staged(
            brightfield_shell::capture::WindowCapture {
                boot,
                layout: brightfield_shell::startup::default_layout(),
                mode,
                scale: SCALE,
                size: (1280.0, 800.0),
                out: &out,
                script: show_chart_script(),
            },
            |_| {},
            |app| {
                assert!(
                    app.chart_doc_mut().set_plot_regions(0, false),
                    "regions turn off cleanly"
                );
                let marks = &app.chart_doc().composed.plots[0].marks;
                assert_eq!(
                    marks.contains(&brightfield_spec::MarkKind::Geo),
                    with_backdrop,
                    "backdrop mark presence mismatch for with_backdrop={with_backdrop}: {marks:?}"
                );
            },
        )
        .expect("capture png");
        assert!(w > 0 && h > 0, "non-empty render");
        image::open(&out)
            .expect("read rendered PNG")
            .to_rgba8()
            .into_raw()
    };

    for (mode, name) in [(Mode::Light, "light"), (Mode::Dark, "dark")] {
        let with_borders = render_with(mode, true, &format!("with_backdrop_{name}"));
        let without_borders = render_with(mode, false, &format!("without_backdrop_{name}"));
        let diff_pixels = with_borders
            .chunks_exact(4)
            .zip(without_borders.chunks_exact(4))
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            diff_pixels > 5_000,
            "{name}: bundled land/country backdrop borders must visibly paint behind the \
             point map with regions turned off (only {diff_pixels} differing pixels against \
             borderless control)"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}
