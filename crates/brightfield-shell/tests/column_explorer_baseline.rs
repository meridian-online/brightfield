//! **The right rail's Columns tab, as pixels**: the list with every row
//! closed, and the list with one card open for each body a card draws (a
//! numeric histogram, a temporal histogram, categorical value rows, and the
//! words a card says in place of a picture), in light and dark.
//!
//! Each picture is of the rail alone, cropped from the whole window at
//! [`WINDOW`] with the grid of `tests/data/column_explorer_baseline.csv` on
//! the canvas. The fixture holds a date, twelve regions (two rows without
//! one, so the region card draws ten values, an `Other` row and a `NULL` row,
//! as [`a_categorical_card_light_baseline`] asserts), a
//! reading whose range spans zero, a constant sensor id, and `notes`, which
//! is empty on every row.
//!
//! The facts come first: each test settles the same window without a GPU,
//! clicks the same row, and asserts which tab is on show, which rows were
//! drawn and which card body opened, before the capture is taken. So a red
//! picture over green facts is a move of ink alone.
//!
//! Regenerate with `UPDATE_SNAPSHOTS=1 cargo nextest run -p brightfield-shell
//! --test gpu --test-threads 1 column_explorer_baseline::`.

use std::path::PathBuf;

use crate::support::harness::{capture_path, click_at};
use brightfield_shell::column_explorer::{CardParts, CategoryValue, Picture};
use brightfield_shell::design::Mode;
use brightfield_shell::window::{Boot, MeridianApp, RightRailTab};
use brightfield_workbench::arrangement::INSPECTOR_RAIL;

/// The window the rail is cropped from, in logical points.
const WINDOW: (f32, f32) = (1440.0, 900.0);

/// The fixture's columns, in the file's order.
const COLUMNS: [&str; 5] = ["day", "region", "reading", "sensor", "notes"];

/// Which card body a baseline opens, by the column whose row it clicks.
#[derive(Clone, Copy, Debug)]
enum Open {
    Closed,
    Numeric,
    Temporal,
    Categorical,
    Words,
}

impl Open {
    fn column(self) -> Option<&'static str> {
        match self {
            Self::Closed => None,
            Self::Numeric => Some("reading"),
            Self::Temporal => Some("day"),
            Self::Categorical => Some("region"),
            Self::Words => Some("notes"),
        }
    }
}

/// A copy of the fixture at a path of the test's own, so two tests at once
/// never open the same file.
fn fixture() -> PathBuf {
    let name = "column_explorer_baseline.csv";
    let committed = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name);
    let bytes =
        std::fs::read(&committed).unwrap_or_else(|e| panic!("read {}: {e}", committed.display()));
    let thread = std::thread::current();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("column_explorer_baseline")
        .join(thread.name().unwrap_or("main").replace("::", "-"));
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("make {}: {e}", dir.display()));
    let copy = dir.join(name);
    if std::fs::read(&copy).ok().as_deref() != Some(bytes.as_slice()) {
        std::fs::write(&copy, &bytes).unwrap_or_else(|e| panic!("write {}: {e}", copy.display()));
    }
    copy
}

fn boot() -> Boot {
    let path = fixture();
    Boot::data_file(&path.to_string_lossy())
        .unwrap_or_else(|e| panic!("open {}: {e}", path.display()))
}

/// Puts the grid on the canvas and leaves the shelf band undrawn, as the
/// capture does.
fn prepare(app: &mut MeridianApp) {
    app.set_shelf_band_drawn(false);
    app.open_queue().ask_verb("show-grid");
}

/// Whether the Columns tab has drawn its rows over the whole table, and
/// whatever card is open has drawn its body.
fn settled(app: &MeridianApp) -> bool {
    if app.grid_rows_profile_under_way() {
        return false;
    }
    let Some(drawn) = app.column_explorer_drawn() else {
        return false;
    };
    let open = &app.column_explorer_state().open;
    !drawn.rows.is_empty()
        && drawn.rebins_wanted.is_empty()
        && open
            .iter()
            .all(|column| drawn.cards.iter().any(|card| &card.column == column))
}

/// One frame of the headless window at `size`.
fn frame_at(
    ctx: &egui::Context,
    app: &mut MeridianApp,
    size: (f32, f32),
    events: Vec<egui::Event>,
) {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(size.0, size.1),
        )),
        events,
        ..Default::default()
    };
    let _ = ctx.run_ui(raw, |ui| app.draw(ui));
}

/// One frame of the headless window at [`WINDOW`].
fn frame(ctx: &egui::Context, app: &mut MeridianApp, events: Vec<egui::Event>) {
    frame_at(ctx, app, WINDOW, events);
}

/// Frames with no input at `size` until [`settled`] holds.
fn settle_at(ctx: &egui::Context, app: &mut MeridianApp, size: (f32, f32)) {
    let started = std::time::Instant::now();
    loop {
        frame_at(ctx, app, size, Vec::new());
        if settled(app) {
            break;
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "the Columns tab never settled at {size:?}: said {:?}",
            app.column_explorer_said()
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    for _ in 0..3 {
        frame_at(ctx, app, size, Vec::new());
    }
}

/// Frames with no input until [`settled`] holds.
fn settle(ctx: &egui::Context, app: &mut MeridianApp) {
    settle_at(ctx, app, WINDOW);
}

/// The script the capture runs for `open`: a click on its row, or nothing.
/// Read off a settled headless window, then checked by driving that window
/// through it and asserting what it drew; returns the script and the rail's
/// rect.
fn script_and_facts(open: Open) -> (Vec<Vec<egui::Event>>, egui::Rect) {
    let mut app = MeridianApp::headless_with_layout(
        boot(),
        brightfield_shell::startup::default_layout(),
        Mode::Light,
    );
    prepare(&mut app);
    let ctx = egui::Context::default();
    settle(&ctx, &mut app);

    assert_eq!(
        app.right_rail_tab(),
        RightRailTab::Columns,
        "the grid did not put the rail on Columns"
    );
    assert!(!app.rail_is_collapsed(INSPECTOR_RAIL), "the rail is shut");
    let drawn = app.column_explorer_drawn().expect("the explorer drew");
    let rows: Vec<&str> = drawn.rows.iter().map(|row| row.column.as_str()).collect();
    assert_eq!(rows, COLUMNS, "the Columns tab drew other rows");
    assert!(drawn.cards.is_empty(), "a card was open before any click");

    let mut script = Vec::new();
    if let Some(column) = open.column() {
        let at = drawn
            .rows
            .iter()
            .find(|row| row.column == column)
            .expect("a row for the column")
            .name_rect
            .center();
        script.push(click_at(at));
        frame(&ctx, &mut app, click_at(at));
        settle(&ctx, &mut app);
        let drawn = app.column_explorer_drawn().expect("the explorer drew");
        assert_eq!(drawn.cards.len(), 1, "one card is open");
        let card = &drawn.cards[0];
        assert_eq!(card.column, column);
        match (open, &card.parts) {
            (Open::Numeric, CardParts::Numeric(numeric)) => {
                assert_eq!(numeric.picture, Picture::Linear, "{numeric:?}");
                assert!(!numeric.bars.is_empty(), "the histogram drew no bars");
                assert!(numeric.zero_line.is_some(), "the range spans zero");
            }
            (Open::Categorical, CardParts::Categorical(rows)) => {
                let values: Vec<&CategoryValue> = rows.iter().map(|row| &row.value).collect();
                assert_eq!(values.len(), 12, "{values:?}");
                assert_eq!(
                    values[10],
                    &CategoryValue::Other { values: 2 },
                    "{values:?}"
                );
                assert_eq!(values[11], &CategoryValue::Null, "{values:?}");
            }
            (Open::Temporal, CardParts::Temporal(_)) => {}
            (Open::Words, CardParts::Words(words)) => {
                assert_eq!(words, "Every row is null");
            }
            (open, parts) => panic!("{column} opened {parts:?}, not a {open:?} card"),
        }
    }
    let rail = app
        .drawn_regions()
        .iter()
        .find(|(id, _)| *id == INSPECTOR_RAIL)
        .map(|(_, rect)| *rect)
        .expect("the window drew the right rail");
    (script, rail)
}

/// The rail, with `open`'s card open, in `mode`, as pixels.
fn capture(open: Open, mode: Mode, name: &str) -> image::RgbaImage {
    let (mut script, rail) = script_and_facts(open);
    script.extend([Vec::new(), Vec::new(), Vec::new()]);
    let out = capture_path(name);
    let (w, h) = brightfield_shell::capture::capture_png_awaiting(
        brightfield_shell::capture::WindowCapture {
            boot: boot(),
            layout: brightfield_shell::startup::default_layout(),
            mode,
            scale: 1.0,
            size: WINDOW,
            out: &out,
            script,
        },
        prepare,
        settled,
    )
    .unwrap_or_else(|e| panic!("capture {name}: {e}"));
    assert!(w > 0 && h > 0, "{name}: empty capture");
    let whole = image::open(&out)
        .unwrap_or_else(|e| panic!("read capture {}: {e}", out.display()))
        .to_rgba8();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (x, y, cw, ch) = (
        rail.min.x.round() as u32,
        rail.min.y.round() as u32,
        rail.width().round() as u32,
        rail.height().round() as u32,
    );
    image::imageops::crop_imm(&whole, x, y, cw.min(w - x), ch.min(h - y)).to_image()
}

#[test]
fn the_closed_list_light_baseline() {
    let image = capture(Open::Closed, Mode::Light, "column_explorer_closed_light");
    egui_kittest::image_snapshot(&image, "column_explorer_closed_light");
}

#[test]
fn the_closed_list_dark_baseline() {
    let image = capture(Open::Closed, Mode::Dark, "column_explorer_closed_dark");
    egui_kittest::image_snapshot(&image, "column_explorer_closed_dark");
}

#[test]
fn a_numeric_card_light_baseline() {
    let image = capture(Open::Numeric, Mode::Light, "column_explorer_numeric_light");
    egui_kittest::image_snapshot(&image, "column_explorer_numeric_light");
}

#[test]
fn a_numeric_card_dark_baseline() {
    let image = capture(Open::Numeric, Mode::Dark, "column_explorer_numeric_dark");
    egui_kittest::image_snapshot(&image, "column_explorer_numeric_dark");
}

#[test]
fn a_temporal_card_light_baseline() {
    let image = capture(
        Open::Temporal,
        Mode::Light,
        "column_explorer_temporal_light",
    );
    egui_kittest::image_snapshot(&image, "column_explorer_temporal_light");
}

#[test]
fn a_temporal_card_dark_baseline() {
    let image = capture(Open::Temporal, Mode::Dark, "column_explorer_temporal_dark");
    egui_kittest::image_snapshot(&image, "column_explorer_temporal_dark");
}

#[test]
fn a_categorical_card_light_baseline() {
    let image = capture(
        Open::Categorical,
        Mode::Light,
        "column_explorer_categorical_light",
    );
    egui_kittest::image_snapshot(&image, "column_explorer_categorical_light");
}

#[test]
fn a_categorical_card_dark_baseline() {
    let image = capture(
        Open::Categorical,
        Mode::Dark,
        "column_explorer_categorical_dark",
    );
    egui_kittest::image_snapshot(&image, "column_explorer_categorical_dark");
}

#[test]
fn a_card_in_words_light_baseline() {
    let image = capture(Open::Words, Mode::Light, "column_explorer_words_light");
    egui_kittest::image_snapshot(&image, "column_explorer_words_light");
}

#[test]
fn a_card_in_words_dark_baseline() {
    let image = capture(Open::Words, Mode::Dark, "column_explorer_words_dark");
    egui_kittest::image_snapshot(&image, "column_explorer_words_dark");
}

/// Write a mixed-type airports-style CSV for real-pixel capture verification:
/// untiled numeric `id`, numeric measures, constant text and numeric columns,
/// high-cardinality text, and an all-null column.
fn mixed_explorer_fixture(name: &str) -> (tempfile::TempDir, PathBuf) {
    use std::fmt::Write as _;

    let dir = tempfile::tempdir().expect("tempdir for mixed explorer fixture");
    let csv = dir.path().join(name);
    let mut body = String::from(
        "id,elevation_ft,latitude_deg,longitude_deg,const_region,const_flag,airport_name,\
         unused_notes\n",
    );
    for i in 1..=60usize {
        let elev = if i % 10 == 0 {
            String::new()
        } else {
            format!("{}", (i * 37) % 4500)
        };
        let lat = -38.0 + (i as f64) * 0.21;
        let lon = 115.0 + (i as f64) * 0.31;
        let _ = writeln!(body, "{i},{elev},{lat:.4},{lon:.4},AU,1,Airport {i:03},");
    }
    std::fs::write(&csv, body).expect("write mixed explorer fixture");
    (dir, csv)
}

/// Alpha-composite `fg` over opaque `bg` into 8-bit RGB, matching what the
/// shell paints for translucent design tokens over the rail ground.
fn blend_over(fg: meridian_design::colour::Rgba, bg: meridian_design::colour::Rgba) -> [u8; 3] {
    let a = fg.a.clamp(0.0, 1.0);
    let mix = |f: f32, b: f32| ((f * a + b * (1.0 - a)).clamp(0.0, 1.0) * 255.0).round() as u8;
    [mix(fg.r, bg.r), mix(fg.g, bg.g), mix(fg.b, bg.b)]
}

/// Count pixels in `rect` (in logical points at `scale == 1.0`) whose RGB
/// differs noticeably from `ground`, confirming real visual marks or glyphs
/// were rasterised rather than a blank box.
fn non_ground_pixels(image: &image::RgbaImage, rect: egui::Rect, ground: [u8; 3]) -> usize {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let x0 = (rect.min.x.floor().max(0.0) as u32).min(image.width());
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let y0 = (rect.min.y.floor().max(0.0) as u32).min(image.height());
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let x1 = (rect.max.x.ceil().max(0.0) as u32).min(image.width());
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let y1 = (rect.max.y.ceil().max(0.0) as u32).min(image.height());
    let mut count = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            let p = image.get_pixel(x, y);
            let diff = u16::from(p[0].abs_diff(ground[0]))
                + u16::from(p[1].abs_diff(ground[1]))
                + u16::from(p[2].abs_diff(ground[2]));
            if diff > 12 {
                count += 1;
            }
        }
    }
    count
}

/// Count pixels in `rect` (in logical points at `scale == 1.0`) whose RGB
/// matches `target` within a small anti-aliasing tolerance, confirming the
/// expected semantic bar or histogram ink rather than a hairline or border.
fn matching_pixels(image: &image::RgbaImage, rect: egui::Rect, target: [u8; 3]) -> usize {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let x0 = (rect.min.x.floor().max(0.0) as u32).min(image.width());
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let y0 = (rect.min.y.floor().max(0.0) as u32).min(image.height());
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let x1 = (rect.max.x.ceil().max(0.0) as u32).min(image.width());
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let y1 = (rect.max.y.ceil().max(0.0) as u32).min(image.height());
    let mut count = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            let p = image.get_pixel(x, y);
            let diff = u16::from(p[0].abs_diff(target[0]))
                + u16::from(p[1].abs_diff(target[1]))
                + u16::from(p[2].abs_diff(target[2]));
            if diff <= 18 {
                count += 1;
            }
        }
    }
    count
}

/// Verify through both the real `brightfield-shot` binary and a `1440x900` GPU
/// capture that numeric columns (including untiled `id`) paint histogram ink,
/// constant and high-cardinality text columns paint compact single-line
/// visuals without blank boxes, and the active table pane title renders across
/// its full width rather than collapsing to `'...'`.
#[test]
fn brightfield_shot_columns_tab_renders_histograms_compact_rows_and_legible_title() {
    use brightfield_shell::column_explorer::{VisualKind, ROW_HEIGHT};
    use meridian_design::semantic;

    let (dir, csv) = mixed_explorer_fixture("airports_explorer.csv");
    let config = dir.path().join("config");
    let protocols = dir.path().join("protocols");
    std::fs::create_dir_all(&config).expect("config dir");
    std::fs::create_dir_all(&protocols).expect("protocols dir");

    let sem = semantic(false);
    let shade = sem.column_shading;
    // The rail and the pane's header band both stand on a sheet, so the
    // ground under each is the sheet's raised tone.
    let sheet = sem.surfaces.raised;
    let ground_rgb = blend_over(sheet, sheet);
    let header_rgb = blend_over(sheet, sheet);
    let numeric_hist_rgb = blend_over(shade.numeric_bar_stroke, sheet);
    let numeric_fill_rgb = blend_over(shade.numeric_bar_fill, sheet);
    let categorical_fill_rgb = blend_over(shade.categorical_bar_fill, sheet);

    let measure = |size: (f32, f32)| {
        let boot = Boot::data_file(&csv.to_string_lossy()).expect("open fixture");
        let mut app = MeridianApp::headless_with_layout(
            boot,
            brightfield_shell::startup::default_layout(),
            Mode::Light,
        );
        app.set_shelf_band_drawn(false);
        let ctx = egui::Context::default();
        settle_at(&ctx, &mut app, size);
        let id_fact = app
            .chart_doc()
            .column_facts()
            .get("id")
            .cloned()
            .expect("id column facts");
        assert!(
            id_fact.tile.is_none(),
            "vacuity guard: sequential id must be untiled ({id_fact:?})"
        );
        let header = app.pane_header().expect("pane header drew").clone();
        let explorer = app.column_explorer_drawn().expect("explorer drew").clone();
        (header, explorer)
    };

    let check_pixels =
        |label: &str,
         image: &image::RgbaImage,
         header: &brightfield_workbench::chrome::HeaderDrawn,
         explorer: &brightfield_shell::column_explorer::ColumnExplorerDrawn| {
            let (crumb_text, crumb_rect) =
                header.crumbs.last().expect("pane header drew table crumb");
            assert_eq!(crumb_text, "airports_explorer", "{label}");
            assert!(
                crumb_rect.width() > 60.0,
                "{label}: pane title rect {crumb_rect:?} is too narrow to be legible"
            );
            let mid = crumb_rect.center().x;
            let left_half =
                egui::Rect::from_min_max(crumb_rect.min, egui::pos2(mid, crumb_rect.max.y));
            let right_half =
                egui::Rect::from_min_max(egui::pos2(mid, crumb_rect.min.y), crumb_rect.max);
            assert!(
                non_ground_pixels(image, left_half, header_rgb) > 10
                    && non_ground_pixels(image, right_half, header_rgb) > 10,
                "{label}: active table title must paint ink across its full width, not collapse to '...'"
            );

            // Inset inside a histogram slot, excluding both the row's bottom
            // hairline (`rect.bottom()`) and the histogram's own baseline
            // (`rect.bottom() - 5.0`).
            let hist_interior = |rect: egui::Rect| rect.shrink2(egui::vec2(2.0, 6.0));
            // Inset inside an 8 pt centred bar (`BAR_HEIGHT`, spanning
            // `center.y ± 4.0`), staying strictly above `Cardinality`'s bottom
            // hairline at `center.y + 4.0` so the sample reads bar fill pixels.
            let bar_interior = |rect: egui::Rect| {
                egui::Rect::from_center_size(
                    rect.center(),
                    egui::vec2((rect.width() - 4.0).max(1.0), 5.0),
                )
            };

            // Vacuity guard: the all-null row paints no marks inside its visual
            // slot, so its inset interior must have zero non-ground pixels.
            let null_row = explorer
                .rows
                .iter()
                .find(|r| r.column == "unused_notes")
                .unwrap_or_else(|| panic!("{label}: missing row for unused_notes"));
            assert_eq!(null_row.visual, VisualKind::Words);
            let null_interior_ink =
                non_ground_pixels(image, hist_interior(null_row.visual_rect), ground_rgb);
            assert_eq!(
                null_interior_ink, 0,
                "{label}: vacuity guard failed - unpainted visual interior had {null_interior_ink} non-ground pixels"
            );
            assert!(
                non_ground_pixels(image, null_row.summary_rect, ground_rgb) > 10,
                "{label}: all-null summary must paint legible text ink"
            );

            for (col, kind, expected_rgb, use_bar_interior) in [
                ("id", VisualKind::NumericHistogram, numeric_hist_rgb, false),
                (
                    "elevation_ft",
                    VisualKind::NumericHistogram,
                    numeric_hist_rgb,
                    false,
                ),
                (
                    "const_region",
                    VisualKind::Constant,
                    categorical_fill_rgb,
                    true,
                ),
                ("const_flag", VisualKind::Constant, numeric_fill_rgb, true),
                (
                    "airport_name",
                    VisualKind::Cardinality,
                    categorical_fill_rgb,
                    true,
                ),
            ] {
                let row = explorer
                    .rows
                    .iter()
                    .find(|r| r.column == col)
                    .unwrap_or_else(|| panic!("{label}: missing row for {col}"));
                assert_eq!(row.visual, kind, "{label}: {col} visual kind");
                assert!(
                    (row.rect.height() - ROW_HEIGHT).abs() < 0.5,
                    "{label}: {col} must render at compact ROW_HEIGHT"
                );
                let interior = if use_bar_interior {
                    bar_interior(row.visual_rect)
                } else {
                    hist_interior(row.visual_rect)
                };
                let ink = matching_pixels(image, interior, expected_rgb);
                assert!(
                    ink > 20,
                    "{label}: {col} visual interior {interior:?} rendered only {ink} pixels matching expected fill {expected_rgb:?} (blank box)"
                );
            }
        };

    // 1. Real `brightfield-shot` binary over the mixed CSV.
    let shot_boot = Boot::data_file(&csv.to_string_lossy()).expect("open fixture for shot size");
    let shot_size = shot_boot.window_size();
    let (shot_header, shot_explorer) = measure(shot_size);
    let shot_out = dir.path().join("brightfield_shot_columns.png");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_brightfield-shot"))
        .args([
            "--spec",
            csv.to_str().expect("utf-8 csv path"),
            "--scale",
            "1",
            "--theme",
            "light",
            "--out",
            shot_out.to_str().expect("utf-8 out path"),
        ])
        .env(brightfield_shell::startup::CONFIG_DIR_VAR, &config)
        .env(
            brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR,
            &protocols,
        )
        .env_remove(brightfield_shell::devtools::DEVTOOLS_VAR)
        .output()
        .expect("run brightfield-shot");
    assert!(
        output.status.success(),
        "brightfield-shot failed ({}):\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let shot_img = image::open(&shot_out)
        .expect("read brightfield-shot PNG")
        .to_rgba8();
    check_pixels("brightfield-shot", &shot_img, &shot_header, &shot_explorer);

    // 2. Exact 1440x900 GPU capture through the same offscreen capture path.
    let (header_1440, explorer_1440) = measure(WINDOW);
    let out_1440 = capture_path("column_explorer_mixed_1440x900");
    let (w, h) = brightfield_shell::capture::capture_png_awaiting(
        brightfield_shell::capture::WindowCapture {
            boot: Boot::data_file(&csv.to_string_lossy()).expect("open fixture at 1440x900"),
            layout: brightfield_shell::startup::default_layout(),
            mode: Mode::Light,
            scale: 1.0,
            size: WINDOW,
            out: &out_1440,
            script: vec![Vec::new(), Vec::new(), Vec::new()],
        },
        |app| app.set_shelf_band_drawn(false),
        settled,
    )
    .expect("capture 1440x900 mixed columns PNG");
    assert_eq!((w, h), (1440, 900));
    let img_1440 = image::open(&out_1440)
        .expect("read 1440x900 capture PNG")
        .to_rgba8();
    check_pixels("1440x900 capture", &img_1440, &header_1440, &explorer_1440);
}
