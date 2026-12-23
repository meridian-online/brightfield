//! **What the generator chose for a table it had never met** — held twice over
//! one committed file: as the kind each column was given, by name, and as the
//! picture those choices compose into.
//!
//! # Why both, and why the structural half leads
//!
//! The picture is the product: it is what a reader is shown when they hand
//! Brightfield a data file. But an image diff reddens on a font bump and a
//! colour-token change exactly as loudly as on a moved tile choice, so a
//! reviewer holding one red baseline cannot tell which of those happened — and
//! the cheapest response to an image that "just moved" is to re-record it. The
//! choice table below is what makes the other failure legible: it names the
//! column, the kind and what decided the kind, so a moved choice fails with a
//! sentence instead of with pixels.
//!
//! [`assert_choices`] therefore runs **before** `image_snapshot` inside the
//! pixel test as well as in its own. Under `UPDATE_SNAPSHOTS=1` a snapshot call
//! writes whatever it was handed, so a guard sitting behind one would author a
//! baseline of a dashboard whose choices had already moved and complain about
//! it afterwards — the ordering `tests/surfaces.rs` records for its scripted
//! captures, here for the same reason.
//!
//! # How the dashboard reaches a capture: no second path
//!
//! `brightfield-shot` takes `--spec`, and this dashboard arrives by opening a
//! **data file**. The two were already reconciled: `Boot::open_sampled`
//! classifies a path naming a data file first and hands it to
//! [`Boot::data_file`], so `brightfield-shot --spec table.csv --out out.png`
//! renders this same picture through this same code today — the classification
//! step being what `a_path_on_the_command_line_opens_as_the_generated_dashboard`
//! holds, in `tests/scripted_open.rs`. What is photographed
//! here is that boot, run through [`brightfield_shell::capture::capture_png`] —
//! the crate's own headless path, which is what the shot binary runs and what
//! the live window runs — with the resulting image handed to
//! `egui_kittest::image_snapshot`. So the comparison, the `kittest.toml`
//! thresholds and the regeneration workflow are the sheet tier's, and the
//! diff is perceptual rather than byte-exact: a byte-exact dashboard baseline
//! would fail on text antialiasing and be switched off inside a week.
//!
//! Regenerate the baseline with: `UPDATE_SNAPSHOTS=1 cargo +1.95.0 test -p
//! brightfield-shell --test gpu dashboard_baseline::`.
//!
//! Thresholds come from `kittest.toml` at the workspace root — read the policy
//! comment there before reaching for a per-test override. This baseline was
//! recorded at the repo floor and needs none.
//!
//! # Why the DuckDB type is what decides here
//!
//! `LoadOptions::packaged` looks for a FineType bundle beside the running
//! executable, and a `cargo test` binary has none beside it, so each column of
//! the fixture arrives carrying `SemanticType::NotAsked` and its storage type
//! takes the decision. That is asserted rather than assumed: [`EXPECTED`]
//! carries what decided each tile, so a run in which a bundle *is* present
//! fails naming the label it found instead of quietly photographing a
//! different dashboard.
//!
//! # This tier needs a GPU
//!
//! The capture rasterises through a real wgpu adapter, like `tests/snapshot.rs`
//! and `tests/surfaces.rs`, and there is deliberately no skip switch here
//! either — an env-var opt-out would render "no GPU here" as a passing test.

use std::path::PathBuf;

use crate::support::harness::capture_path as scratch;
use brightfield_render::channel::Channel;
use brightfield_shell::capture::{capture_png, capture_vello_only};
use brightfield_shell::dashboard::{self, ChosenBy, Dashboard, Omission};
use brightfield_shell::design::Mode;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_shell::{chart_kinds, data_file, ranked_bars};
use brightfield_workbench::registry::ChartKindId;

/// Device pixels per logical point for this baseline.
///
/// `tests/surfaces.rs`'s scale, for the reason recorded there: the perceptual
/// gate is a per-pixel delta rather than a per-image one, so a lower raster
/// buys no slack — it just stores less of it.
const SCALE: f32 = 1.0;

/// The committed table the dashboard under test is generated from.
///
/// Four columns picked so the walk has a different answer for each: a `DATE`, a
/// `VARCHAR` of four regions, a `BIGINT` of readings, and a sensor id holding
/// one distinct value. Addressed from the crate root so the test does not
/// depend on the shell's working directory.
fn fixture() -> PathBuf {
    own_copy("dashboard_baseline.csv")
}

/// **The table the committed picture is of**: nine numeric columns named and
/// ordered as California Housing's are, two of them a coordinate pair.
///
/// A committed **sample**, not the dataset — the real Parquet is 16,640 rows
/// and belongs in `open-analytics` rather than in this repo's test data. What
/// it shares with the real file is everything the picture depends on: the nine
/// columns in file order, a coordinate pair among them so the generator draws
/// a map, and a tile for every one of the nine — the pair's two included, each
/// beside the joint map.
///
/// The choice table above stays on [`fixture`], whose four columns are four
/// different shapes and answer a different question — which kind each *type*
/// earns. This one answers what the first screen looks like, which is a
/// question about a file with a map in it.
fn housing() -> PathBuf {
    own_copy("california_housing_sample.csv")
}

/// **[`housing`] again, as a Parquet whose fractional columns are `DECIMAL`**:
/// `median_income` at scale 4, `median_house_value` at scale 3, and the other
/// five at scale 2, each cast from the CSV's own text rather than from the
/// doubles DuckDB parses that text to. `house_age` and `population` stay
/// `BIGINT`.
///
/// Built with DuckDB from the committed CSV:
///
/// ```sql
/// COPY (SELECT CAST(median_income AS DECIMAL(9,4)) AS median_income, …
///       FROM read_csv('california_housing_sample.csv', all_varchar = true))
/// TO 'california_housing_decimal.parquet' (FORMAT parquet, COMPRESSION zstd);
/// ```
fn housing_decimal() -> PathBuf {
    own_copy("california_housing_decimal.parquet")
}

/// The columns of [`housing_decimal`] DuckDB types `DECIMAL`, sorted by name.
const HOUSING_DECIMAL_COLUMNS: &[&str] = &[
    "avg_bedrooms",
    "avg_occupancy",
    "avg_rooms",
    "latitude",
    "longitude",
    "median_house_value",
    "median_income",
];

/// The tiles [`housing`] earns, in the order the composition places them: the
/// pair's joint map first, then every one of the file's nine columns in the
/// file's own order — the two coordinates among them, each with the histogram
/// every other column gets, which
/// [`the_generated_dashboard_light_baseline`] reads back through
/// [`assert_housing`] before it photographs anything.
///
/// `longitude` appears twice on purpose. The first is the map, which the
/// generator names for the pair's longitude column; the second is that
/// column's own histogram, standing where the file declares it.
const HOUSING_PLOTS: &[&str] = &[
    "longitude",
    "median_income",
    "house_age",
    "avg_rooms",
    "avg_bedrooms",
    "population",
    "avg_occupancy",
    "latitude",
    "longitude",
    "median_house_value",
];

/// **The structural half of the picture below**: the map is the hero, its pair
/// is the two coordinate columns, and every column of the file — the two
/// coordinates included — stacks beside it in file order.
///
/// Runs ahead of `image_snapshot` for the reason [`assert_choices`] does, and
/// it is the assertion that makes a red baseline legible: a photograph of a
/// dashboard whose hero had moved and one of a dashboard whose font had moved
/// differ by the same kind of pixel diff.
fn assert_housing(dash: &Dashboard) {
    let drawn: Vec<&str> = dash.plot_order().iter().map(|t| t.column()).collect();
    assert_eq!(
        drawn,
        HOUSING_PLOTS.to_vec(),
        "the tiles this picture is of, or the order the composition places \
         them in, have moved. The first is the hero the map pane holds and \
         the rest are the column beside it."
    );
    let hero = &dash.plot_order()[0];
    assert_eq!(
        hero.kind(),
        chart_kinds::POINT_MAP,
        "the hero is not the point map, so the map pane is holding something \
         else and the picture below is not the first screen"
    );
    assert_eq!(
        hero.paired_column(),
        Some("latitude"),
        "the map's paired column moved"
    );
    assert_eq!(
        dash.column_tiles().len(),
        HOUSING_PLOTS.len() - 1,
        "the column holds {} tiles rather than one per column of the file, \
         the pair's joint map being the hero and standing outside it",
        dash.column_tiles().len()
    );
    assert!(
        dash.omitted().is_empty(),
        "a column was left out of this dashboard: {:?}",
        dash.omitted()
    );
}

/// **The calling test's own copy** of the committed file `name` under
/// `tests/data`, in a directory named after the test, so no two tests open one
/// file.
///
/// Opening a data file writes the spec generated for it to a path keyed by the
/// file's own path, and the window watches that spec. When every test opened
/// the committed file, cargo's default test threads had two windows writing
/// and watching one spec at once: each saw the other's write, and the status
/// line of the picture read "spec changed on disk" where the baseline has the
/// row count. A copy at a path of the test's own gives it a spec of its own.
/// The file keeps its name, which is all the window shows of the path.
///
/// The directory is named after the thread, which libtest names after the test
/// it runs. The bytes are written only when the copy is missing or differs, so
/// a test that opens the file twice does not touch it under a window still
/// watching it.
fn own_copy(name: &str) -> PathBuf {
    let committed = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name);
    let bytes =
        std::fs::read(&committed).unwrap_or_else(|e| panic!("read {}: {e}", committed.display()));
    let thread = std::thread::current();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("dashboard_baseline")
        .join(thread.name().unwrap_or("main").replace("::", "-"));
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("make {}: {e}", dir.display()));
    let copy = dir.join(name);
    if std::fs::read(&copy).ok().as_deref() != Some(bytes.as_slice()) {
        std::fs::write(&copy, &bytes).unwrap_or_else(|e| panic!("write {}: {e}", copy.display()));
    }
    copy
}

/// **The tile choice, as a table**: which kind each column of the fixture was
/// given, by name, and the DuckDB type that decided it — in the table's own
/// column order, which is the order the dashboard reads in.
///
/// This is the assertion the committed image cannot make. Two kinds can ink
/// similarly at one tile size, and a reader comparing photographs would not
/// see the swap; a reader of a failure naming `region: ranked-category-bars`
/// against `region: binned-histogram` cannot miss it.
const EXPECTED: &[(&str, ChartKindId, &str)] = &[
    ("day", chart_kinds::COUNTS_OVER_TIME, "DATE"),
    ("region", ranked_bars::KIND_ID, "VARCHAR"),
    ("reading", chart_kinds::BINNED_HISTOGRAM, "BIGINT"),
];

/// The column of the fixture that earns no tile, and why: one distinct value,
/// whose histogram is one bar and whose ranking is one row.
///
/// Pinned beside the tiles because a column vanishing from a generated
/// analysis is indistinguishable from a bug in the generator, and the picture
/// alone cannot tell the reader which — the omission is written into the
/// emitted spec's comment block, not drawn.
const OMITTED_COLUMN: &str = "sensor";

/// The declaration order of the kinds a lone column can fill.
///
/// [`dashboard::single_column_kinds`] answers in the registry's own order and
/// the chooser takes the first kind that accepts the field, so this list *is*
/// the preference between two applicable kinds. The three kinds declare
/// disjoint slot types today, so reordering them moves no tile in this fixture
/// — which is why the order is pinned here rather than left to the choice
/// table: a reorder is a change to the tiebreak, and this assertion is what
/// reports it.
const PREFERENCE: &[ChartKindId] = &[
    chart_kinds::BINNED_HISTOGRAM,
    chart_kinds::COUNTS_OVER_TIME,
    ranked_bars::KIND_ID,
];

/// [`EXPECTED`] as the lines [`chosen_lines`] produces, so a failure prints two
/// readable lists rather than two debug dumps.
fn expected_lines() -> Vec<String> {
    EXPECTED
        .iter()
        .map(|(column, kind, type_name)| format!("{column}: {kind} (from {type_name})"))
        .collect()
}

/// What the generator actually chose, one line per tile: the column, the kind,
/// and what decided the kind.
fn chosen_lines(dash: &Dashboard) -> Vec<String> {
    dash.tiles()
        .iter()
        .map(|tile| {
            let because = match tile.chosen_by() {
                ChosenBy::Storage { type_name } => format!("from {type_name}"),
                ChosenBy::Meaning { label, role } => {
                    format!("from the label {label}, read as {role:?}")
                }
                ChosenBy::CoordinatePair { latitude, rule } => {
                    format!("paired with {latitude} by its {rule}")
                }
            };
            format!("{}: {} ({because})", tile.column(), tile.kind())
        })
        .collect()
}

/// **The structural half of this baseline**: the kind each column was given, by
/// name, and the column that was given none.
///
/// Called by the pixel test before it photographs anything, and asserted on its
/// own below.
fn assert_choices(dash: &Dashboard) {
    assert_eq!(
        chosen_lines(dash),
        expected_lines(),
        "the generator's tile choices for {} have moved. Left is what it chose \
         on this run; right is what the committed baseline image was recorded \
         against. A different kind for a column is a different dashboard, \
         however similar the two ink at this size — re-recording the image \
         without reading this line is the failure this assertion exists to \
         stop.",
        fixture().display()
    );

    let omitted: Vec<&str> = dash.omitted().iter().map(|o| o.column.as_str()).collect();
    assert_eq!(
        omitted,
        vec![OMITTED_COLUMN],
        "a different set of columns was left out of the dashboard for {}, and \
         an omission is invisible in the picture — it is written into the \
         emitted spec's comment block and nowhere else",
        fixture().display()
    );
    let left = &dash.omitted()[0];
    assert!(
        matches!(left.because, Omission::OneValue),
        "{OMITTED_COLUMN} was left out for {:?} rather than for holding one \
         distinct value, so the fixture no longer exercises the rule it was \
         written to exercise",
        left.because
    );
}

/// **Which kind each column of a table this build has never met is given** —
/// the choice, per column, by name.
///
/// The claim the committed image cannot carry on its own, and the one that has
/// to fail legibly: a semantic-type change, a new kind whose required slot a
/// lone column happens to fill, or a registry reordering each move these
/// answers, and this is the assertion that says which column moved and to what.
///
/// A column of each of three kinds, so the fixture says something about the
/// choosing rather than about one type: a date counted over time, a category
/// ranked, a measure binned — and a fourth column given nothing.
#[test]
fn each_column_of_the_table_gets_the_tile_its_type_earns() {
    let path = fixture();
    let chosen = path.to_str().expect("utf-8 fixture path");
    let opened = data_file::open(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    assert_choices(&opened.dashboard);
}

/// **The preference between two applicable kinds is the registry's declaration
/// order**, and that order is here rather than only in the registry.
///
/// [`dashboard::single_column_kinds`] filters the registry to the kinds one
/// column can fill and keeps the registry's order; the chooser takes the first
/// of them that accepts the field. Swapping two declarations is therefore a
/// change to which picture a column gets — and, with the slot types the three
/// kinds declare today, a change that moves no pixel and no tile, so the choice
/// table above would stay green through it.
#[test]
fn the_preference_between_applicable_kinds_is_the_registrys_declaration_order() {
    let declared: Vec<&str> = dashboard::single_column_kinds()
        .iter()
        .map(|kind| kind.id.as_str())
        .collect();
    let pinned: Vec<&str> = PREFERENCE.iter().map(|id| id.as_str()).collect();
    assert_eq!(
        declared, pinned,
        "the kinds a lone column can fill are declared in a different order \
         than the dashboard baseline was recorded against. That order is the \
         preference — the chooser takes the first kind whose slots accept the \
         column's field — so a swap here changes which picture a column gets \
         wherever two kinds accept one field type."
    );
}

/// The frames that switch a raw single-file window from its calm Grid opening
/// onto its live generated Dashboard (`show-chart`, `Cmd+Alt+C`), followed by
/// settle frames so the pane group and its header switches are laid out.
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

/// The frames that expand the navigator spine from `Thin` to `List`
/// (`cycle-spine-width`, `Cmd+Shift+B`) and let its rows settle.
fn expand_the_spine() -> Vec<Vec<egui::Event>> {
    vec![
        vec![egui::Event::Key {
            key: egui::Key::B,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        }],
        Vec::new(),
        Vec::new(),
        Vec::new(),
    ]
}

/// **The dashboard generated for a data file, as pixels** — the composed
/// picture a reader is shown for a table nobody wrote a spec for.
///
/// The boot is [`Boot::data_file`]'s, which is the boot the front door's picker
/// builds and the boot `brightfield-shot --spec table.csv` builds; the capture
/// is the crate's own headless path. The table is [`housing`] — the dashboard
/// is a picture of a file with a map in it. The dashboard that chose the tiles is
/// asked for separately, because a `Boot` carries the composed document rather
/// than the walk that produced it.
///
/// The tile CHOICES are mode-independent — they are read off column types, not
/// off ink — so [`assert_housing`] runs here and the dark twin below inherits
/// its verdict rather than restating it. What the pair holds that neither half
/// can alone is that the ink moves and nothing else does.
#[test]
fn the_generated_dashboard_light_baseline() {
    let script = show_chart_script();
    assert_one_grid_per_frame(&script);
    let path = housing();
    let chosen = path.to_str().expect("utf-8 fixture path");

    // The structural guard, ahead of the photograph, for the reason in this
    // file's header: `UPDATE_SNAPSHOTS=1` writes whatever `image_snapshot` is
    // handed.
    let opened = data_file::open(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    assert_housing(&opened.dashboard);
    assert_eq!(
        opened.composed.plots.len(),
        HOUSING_PLOTS.len(),
        "the walk chose {} tiles and the composition placed {} plots, so the \
         image below is not a picture of those choices",
        HOUSING_PLOTS.len(),
        opened.composed.plots.len()
    );
    drop(opened);

    // Hermetic capture: keep `BRIGHTFIELD_DEVTOOLS` from baking the top bar's
    // renderer string into a regenerated golden, as `tests/surfaces.rs` does.
    std::env::remove_var(brightfield_shell::devtools::DEVTOOLS_VAR);
    let boot = Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let out = scratch("dashboard_light");
    let (w, h) = capture_png(boot, Mode::Light, SCALE, &out, script)
        .unwrap_or_else(|e| panic!("capture dashboard_light: {e}"));
    assert!(w > 0 && h > 0, "dashboard_light: empty capture");

    // PNG is lossless, so reading the capture back is pixel-exact; the file on
    // disk is the way `capture_png` hands its result over.
    let image = image::open(&out)
        .unwrap_or_else(|e| panic!("read capture {}: {e}", out.display()))
        .to_rgba8();
    egui_kittest::image_snapshot(&image, "dashboard_light");
}

/// Device-pixel count of exactly `token` in `image`.
///
/// Exact, not perceptual: an interior pixel of a filled rect is the fill
/// colour, and the two surface tokens under test differ by far more than any
/// rounding in the Rgba8Unorm round-trip. A tolerance here would let the defect
/// through under the name of robustness.
fn pixels_of(image: &image::RgbaImage, token: meridian_design::colour::Rgba) -> usize {
    let want = [
        (token.r * 255.0).round() as u8,
        (token.g * 255.0).round() as u8,
        (token.b * 255.0).round() as u8,
    ];
    image
        .pixels()
        .filter(|p| p.0[0] == want[0] && p.0[1] == want[1] && p.0[2] == want[2])
        .count()
}

/// **The same generated dashboard in dark** — and, held in the same test, the
/// claim the picture is here to make: **not one pixel of it is the light chart
/// surface.**
///
/// The image half is the baseline; the pixel half is what makes a red baseline
/// legible. A dark window whose chart pane is a white slab differs from this
/// golden in tens of thousands of pixels and a reviewer reading a perceptual
/// diff cannot tell that from a font bump — so the surface count is asserted by
/// name, ahead of the photograph, for the reason [`assert_choices`] runs ahead
/// of it.
///
/// This dashboard reaches dark through a path the light twin does not exercise:
/// [`Boot::data_file`] composes before anything knows the mode, and
/// `ChartDoc::set_mode` re-presents through the live session it left behind on
/// the first frame that names one. So this is also the regression test for that
/// seam — remove it and the capture goes back to photographing a light
/// composition inside a dark window.
#[test]
fn the_generated_dashboard_dark_baseline() {
    let script = show_chart_script();
    assert_one_grid_per_frame(&script);
    let path = housing();
    let chosen = path.to_str().expect("utf-8 fixture path");

    std::env::remove_var(brightfield_shell::devtools::DEVTOOLS_VAR);
    let boot = Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let out = scratch("dashboard_dark");
    let (w, h) = capture_png(boot, Mode::Dark, SCALE, &out, script)
        .unwrap_or_else(|e| panic!("capture dashboard_dark: {e}"));
    assert!(w > 0 && h > 0, "dashboard_dark: empty capture");

    let image = image::open(&out)
        .unwrap_or_else(|e| panic!("read capture {}: {e}", out.display()))
        .to_rgba8();

    let light = pixels_of(&image, meridian_design::chrome::INK_LIGHT.surface);
    assert_eq!(
        light, 0,
        "{light} pixels of this dark dashboard are the LIGHT chart surface \
         (#fcfcfb). That colour has one source — the plot background — so this \
         window is drawing a white slab exactly where the analyst is reading."
    );
    let dark = pixels_of(&image, meridian_design::chrome::INK_DARK.surface);
    assert!(
        dark > 0,
        "no pixel of this dark dashboard is the dark chart surface (#161413), \
         so the plot background is neither of the two colours it can be and \
         the assertion above is passing for the wrong reason"
    );

    egui_kittest::image_snapshot(&image, "dashboard_dark");
}

/// **A data file whose columns are `DECIMAL` opens as the dashboard its
/// `DOUBLE` twin opens as**, scale for scale and pixel for pixel.
///
/// [`housing_decimal`] is [`housing`] with seven of its nine columns stored as
/// `DECIMAL`, and the CSV is its `DOUBLE` twin: DuckDB reads each CSV value as
/// the double the `DECIMAL` casts to. So the generator makes the same choices,
/// which [`assert_housing`] holds, and every plot of the composition must carry
/// the scales and draw the pixels the CSV's plot does. The hero map reads its
/// two `DECIMAL` coordinates through brightfield-render's `Decimal128` arms;
/// with those arms gone its scales come back empty and its dots undrawn.
///
/// The composed scene is compared rather than the window, because the window's
/// rails print each column's type and the file's name, which are what differ.
#[test]
fn a_decimal_data_file_draws_the_dashboard_its_double_twin_draws() {
    let open = |path: PathBuf| {
        let chosen = path.to_str().expect("utf-8 fixture path").to_owned();
        data_file::open(&chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()))
    };
    let decimal = open(housing_decimal());
    let double = open(housing());

    let mut stored_decimal: Vec<&str> = decimal
        .dashboard
        .tiles()
        .iter()
        .filter(|t| {
            matches!(t.chosen_by(), ChosenBy::Storage { type_name } if type_name.starts_with("DECIMAL"))
        })
        .map(|t| t.column())
        .collect();
    stored_decimal.sort_unstable();
    assert_eq!(
        stored_decimal, HOUSING_DECIMAL_COLUMNS,
        "fixture check: these are the columns whose tiles DuckDB's DECIMAL type \
         decided, so the file no longer carries the DECIMAL columns this test \
         is about"
    );
    assert_housing(&decimal.dashboard);
    assert_eq!(
        decimal.composed.plots.len(),
        double.composed.plots.len(),
        "the DECIMAL file composed a different count of plots"
    );

    for (i, (d, f)) in decimal
        .composed
        .plots
        .iter()
        .zip(&double.composed.plots)
        .enumerate()
    {
        let column = decimal.dashboard.plot_order()[i].column();
        for &channel in Channel::all() {
            assert_eq!(
                format!("{:?}", d.scales.get(channel)),
                format!("{:?}", f.scales.get(channel)),
                "plot {i} ({column}): the DECIMAL file's {channel:?} scale must \
                 be its DOUBLE twin's"
            );
        }
        assert_eq!(
            d.scales.geo_extent(),
            f.scales.geo_extent(),
            "plot {i} ({column}): the DECIMAL file's map extent must be its \
             DOUBLE twin's"
        );
    }

    let (decimal_png, double_png) = (scratch("decimal_twin"), scratch("double_twin"));
    capture_vello_only(decimal.composed, SCALE, &decimal_png)
        .unwrap_or_else(|e| panic!("capture the DECIMAL dashboard: {e}"));
    capture_vello_only(double.composed, SCALE, &double_png)
        .unwrap_or_else(|e| panic!("capture the DOUBLE dashboard: {e}"));
    let read = |png: &PathBuf| {
        image::open(png)
            .unwrap_or_else(|e| panic!("read capture {}: {e}", png.display()))
            .to_rgba8()
    };
    let (decimal_img, double_img) = (read(&decimal_png), read(&double_png));
    assert_eq!(decimal_img.dimensions(), double_img.dimensions());
    let differing = decimal_img
        .pixels()
        .zip(double_img.pixels())
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(
        differing,
        0,
        "the DECIMAL file's dashboard differs from its DOUBLE twin's in \
         {differing} pixels; see {} and {}",
        decimal_png.display(),
        double_png.display()
    );
}

/// The window the pane-group capture below is taken in, the size the
/// composition was drawn at.
const SHORT_WINDOW: (f32, f32) = (1440.0, 900.0);

/// A settled headless window over [`housing`] at `size`, for reading the pane
/// rects the capture below is measured against.
///
/// The layout is the one the capture runs: `MeridianApp::headless` differs from
/// the device path in the raster alone — the canvas pane reserves the same box
/// and paints nothing into it — which is the property `tests/canvas_pane_group.rs`
/// is built on.
fn pane_rects(size: (f32, f32)) -> (Vec<brightfield_shell::window::CanvasPane>, egui::Pos2) {
    let path = housing();
    let chosen = path.to_str().expect("utf-8 fixture path");
    let boot = Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let mut app = brightfield_shell::window::MeridianApp::headless(boot, Mode::Light);
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(size.0, size.1),
        )),
        ..Default::default()
    };
    for _ in 0..3 {
        let _ = ctx.run_ui(raw.clone(), |ui| app.draw(ui));
    }
    for events in show_chart_script() {
        let mut input = raw.clone();
        input.events = events;
        let _ = ctx.run_ui(input, |ui| app.draw(ui));
    }
    // The control that reopens the ledger rail, read before it is clicked and
    // returned for the capture to aim at. A data file opens as a one-step
    // Protocol, so the rail opens closed to its strip; reopening it puts the
    // window in the state a reader who opened the ledger would see.
    let control = app
        .rail_collapse_rect(brightfield_workbench::arrangement::LEDGER_RAIL)
        .expect("the collapsed ledger drew the control that reopens it")
        .center();
    for events in reopen_the_ledger(control) {
        let mut input = raw.clone();
        input.events = events;
        let _ = ctx.run_ui(input, |ui| app.draw(ui));
    }
    (app.canvas_panes().panes.clone(), control)
}

/// The frames that reopen a collapsed ledger rail by clicking `control` — one
/// to put the pointer there, one carrying the press and release, and three to
/// settle the panel egui reads back on the frame after.
fn reopen_the_ledger(control: egui::Pos2) -> Vec<Vec<egui::Event>> {
    let button = |pressed| egui::Event::PointerButton {
        pos: control,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    vec![
        vec![egui::Event::PointerMoved(control)],
        vec![button(true), button(false)],
        Vec::new(),
        Vec::new(),
        Vec::new(),
    ]
}

/// **The page stays inside the panes it is drawn in**, held over a capture
/// at 1440 by 900 of the split dashboard: the hero, and the grid beside it at
/// the canvas's full height.
///
/// Two claims: the frame's tone still shows round each pane's sheet, in the
/// gap between the two and under each one's rounded foot, and no pixel of the
/// marks' own ink lands outside a pane's content rect.
#[test]
fn the_pane_group_clips_the_page_to_the_panes_it_is_drawn_in() {
    let (panes, ledger_control) = pane_rects(SHORT_WINDOW);
    assert_eq!(
        panes.len(),
        2,
        "the canvas drew {} panes at {SHORT_WINDOW:?}, so the rects below are \
         not the pane group's",
        panes.len()
    );
    let bodies: Vec<egui::Rect> = panes.iter().map(|p| p.body).collect();

    // Two empty frames close the script: a resizable panel's reported size is
    // read back on the frame after.
    let mut script = show_chart_script();
    script.extend(reopen_the_ledger(ledger_control));
    script.extend([Vec::new(), Vec::new()]);
    let still = capture_short(script, "dashboard_pane_group_still");

    // The ground round each sheet survives the page laid out in it. This is
    // the one the mark ink cannot see: what the page paints past a pane's
    // content rect is its BACKGROUND, and the chart surface and a sheet are
    // the same token, so inside the sheet the loss shows nowhere. It shows
    // where the sheet ends and the frame's tone begins.
    //
    // With the clip in place the two sheets stand a gap apart with the
    // frame's tone between them, and each keeps its rounded foot over the
    // frame's tone below. Without the clip the page is laid out across the
    // union of the two panes' content rects and painted from the hero pane's
    // origin, so it reaches out of the hero's sheet and paints the gap, or
    // the ground under the hero's foot, in the sheet's tone.
    let sem = meridian_design::semantic(false);
    let (frame, raised) = (sem.surfaces.frame, sem.surfaces.raised);
    assert_ne!(
        frame, raised,
        "the two tones are one, so this reads nothing"
    );
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let px = |points: f32| (points * SCALE).round() as u32;
    let tone_in = |x: std::ops::Range<u32>, y: std::ops::Range<u32>, token| {
        let mut all = 0usize;
        let mut hit = 0usize;
        for py in y {
            for px in x.clone() {
                if px < still.width() && py < still.height() {
                    all += 1;
                    hit += usize::from(is_token(still.get_pixel(px, py), token));
                }
            }
        }
        (hit, all)
    };
    let (first, second) = (&panes[0], &panes[1]);
    let (left, right) = if first.rect.left() <= second.rect.left() {
        (first, second)
    } else {
        (second, first)
    };
    let (top, bottom) = if first.rect.top() <= second.rect.top() {
        (first, second)
    } else {
        (second, first)
    };
    // The gap between the two sheets, a device pixel in from each, over the
    // extent the two share.
    let (gap_x, gap_y) = if right.rect.left() - left.rect.right() >= 1.0 {
        (
            px(left.rect.right()) + 1..px(right.rect.left()) - 1,
            px(left.rect.top().max(right.rect.top()))
                ..px(left.rect.bottom().min(right.rect.bottom())),
        )
    } else {
        (
            px(top.rect.left().max(bottom.rect.left()))
                ..px(top.rect.right().min(bottom.rect.right())),
            px(top.rect.bottom()) + 1..px(bottom.rect.top()) - 1,
        )
    };
    let (hit, all) = tone_in(gap_x.clone(), gap_y.clone(), frame);
    assert!(
        all > 0,
        "the two panes {:?} and {:?} stand no gap apart, so there is no ground \
         between them to paint over and this claim is empty",
        first.rect,
        second.rect
    );
    assert_eq!(
        hit,
        all,
        "{} of the {all} device pixels in the gap between the two sheets \
         (x {gap_x:?}, y {gap_y:?}) are not the frame's tone: the page is \
         painting past the pane it is drawn in",
        all - hit
    );
    for pane in &panes {
        // The row a device pixel under the sheet's foot, between its corners.
        let under = px(pane.rect.bottom()) + 1;
        let corner = px(meridian_design::radius::PANEL);
        let across = px(pane.rect.left()) + corner..px(pane.rect.right()) - corner;
        let (hit, all) = tone_in(across, under..under + 1, frame);
        assert!(
            all > 0 && hit == all,
            "{} of the {all} device pixels under the {} pane's foot are not \
             the frame's tone: the page is painting past the pane's sheet",
            all - hit,
            pane.name
        );
        // The foot's two corners are rounded: the device pixel at each is not
        // the sheet's tone, which stands between them a little way up.
        for x in [px(pane.rect.left()), px(pane.rect.right()) - 1] {
            let (hit, _) = tone_in(x..x + 1, under - 2..under - 1, raised);
            assert_eq!(
                hit, 0,
                "the {} pane's foot is square at device x {x}: a fill has \
                 covered the sheet's rounded corner",
                pane.name
            );
        }
        let mid = px(pane.rect.center().x);
        let (hit, _) = tone_in(mid..mid + 1, under - 4..under - 3, raised);
        assert_eq!(
            hit, 1,
            "the {} pane's sheet does not reach its own foot",
            pane.name
        );
    }

    for (name, image) in [("still", &still)] {
        let mut ink = 0usize;
        let mut stray: Vec<(u32, u32)> = Vec::new();
        for (x, y, p) in image.enumerate_pixels() {
            if !is_mark_ink(p) {
                continue;
            }
            #[allow(clippy::cast_precision_loss)]
            let at = egui::pos2(x as f32 / SCALE, y as f32 / SCALE);
            if bodies.iter().any(|body| body.expand(1.0).contains(at)) {
                ink += 1;
            } else {
                stray.push((x, y));
            }
        }
        assert!(
            ink > 0,
            "not one pixel of the {name} capture is the marks' own ink, so the \
             count below is passing for the wrong reason — the picture did not \
             draw"
        );
        assert!(
            stray.is_empty(),
            "{} device pixels of the marks' own ink landed outside both panes' \
             content rects {bodies:?} in the {name} capture — the first five \
             at {:?}. The page is painting where no picture is drawn.",
            stray.len(),
            &stray[..stray.len().min(5)]
        );
    }
}

/// [`housing`] captured at [`SHORT_WINDOW`] under `script`, read back as
/// pixels.
fn capture_short(script: Vec<Vec<egui::Event>>, name: &str) -> image::RgbaImage {
    let path = housing();
    let chosen = path.to_str().expect("utf-8 fixture path");
    std::env::remove_var(brightfield_shell::devtools::DEVTOOLS_VAR);
    let boot = Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let out = scratch(name);
    let (w, h) = brightfield_shell::capture::capture_png_at(
        boot,
        Mode::Light,
        SCALE,
        SHORT_WINDOW,
        &out,
        script,
    )
    .unwrap_or_else(|e| panic!("capture {name}: {e}"));
    assert!(w > 0 && h > 0, "{name}: empty capture");
    image::open(&out)
        .unwrap_or_else(|e| panic!("read capture {}: {e}", out.display()))
        .to_rgba8()
}

/// Whether `p` is the first series colour of the chart palette — the ink every
/// mark of this dashboard is drawn in.
///
/// The right ink to count for a clip: it has exactly one source in the window.
/// The chart *surface* would be the wrong one — a pane's own frame is filled
/// with the same token, so a page painting over a pane's inset would be
/// invisible to it: the surface colour is already down there, below the panes'
/// content rects, with the clip in place. The mark ink is not, and that is the
/// assertion — `stray.is_empty()` in
/// [`the_pane_group_clips_the_page_to_the_panes_it_is_drawn_in`].
///
/// Exact rather than perceptual, for the reason [`pixels_of`] gives: a mark's
/// interior is the flat fill, and antialiasing at its edge produces neighbours
/// this deliberately does not count.
fn is_mark_ink(p: &image::Rgba<u8>) -> bool {
    is_token(p, meridian_design::viz::CATEGORICAL_LIGHT[0])
}

/// Whether `p` is exactly `token`, alpha ignored.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn is_token(p: &image::Rgba<u8>, token: meridian_design::colour::Rgba) -> bool {
    p.0[0] == (token.r * 255.0).round() as u8
        && p.0[1] == (token.g * 255.0).round() as u8
        && p.0[2] == (token.b * 255.0).round() as u8
}

// ---------------------------------------------------------------------------
// A time axis at a dashboard tile's real width
// ---------------------------------------------------------------------------

/// The `day` column's real dates, walked off the composed dashboard's own
/// resolved `Scale::Band` for [`fixture`] rather than typed a second time —
/// a change to the fixture's dates cannot leave this test checking a set the
/// picture no longer draws.
fn fixture_day_categories(composed: &brightfield_shell::pipeline::Composed) -> Vec<String> {
    let day_plot = composed
        .plots
        .iter()
        .find(|p| p.x_column.as_deref() == Some("day"))
        .expect("fixture check: the day column earns a tile with x: day");
    match day_plot.scales.get(brightfield_render::channel::Channel::X) {
        Some(brightfield_render::scale::Scale::Band { categories, .. }) => categories.clone(),
        other => panic!("fixture check: day's x scale is not a band scale: {other:?}"),
    }
}

/// A `day`-axis rendered in isolation at `width`, over `categories` — the same
/// [`brightfield_render::axis::compute_ticks`] / `render_x_axis` path a
/// counts_over_time tile's own scene draws its x axis through, at
/// [`brightfield_render::layout::ChartLayout`]'s own inset-adjusted x range.
fn day_axis_scene(
    categories: &[String],
    width: f64,
) -> (vello::Scene, Vec<brightfield_render::axis::Tick>) {
    let layout = brightfield_render::layout::ChartLayout::new(width, 300.0);
    let (range_start, range_end) = layout.x_range();
    let scale = brightfield_render::scale::Scale::Band {
        categories: categories.to_vec(),
        range_start,
        range_end,
        padding: 0.1,
    };
    let ticks = brightfield_render::axis::compute_ticks(&scale, 5);
    let mut scene = vello::Scene::new();
    brightfield_render::axis::render_x_axis(
        &mut scene,
        &layout,
        &ticks,
        None,
        brightfield_render::ink::ChartInk::LIGHT,
    );
    (scene, ticks)
}

/// Matches each horizontal glyph run in `scene` back to whichever `ticks`
/// entry its draw position (`TextAnchor::Middle`, `render_x_axis`'s own
/// anchor) is nearest, then asserts no two runs' `[x, x + width]` intervals
/// intersect — the width read with `measure_width`, the shaping
/// `render_x_axis` measured it with, rather than estimated from the run's raw
/// glyph count. A run whose transform carries a quarter turn is skipped: a
/// rotated axis is a different claim, made in `brightfield-render`'s own
/// `axis` tests.
fn assert_no_tick_label_overlap(
    scene: &vello::Scene,
    ticks: &[brightfield_render::axis::Tick],
    size: f32,
) {
    let candidates: Vec<(f64, &str)> = ticks
        .iter()
        .map(|t| {
            (
                t.position - brightfield_render::text::measure_width(&t.label, size) / 2.0,
                t.label.as_str(),
            )
        })
        .collect();
    let mut spans: Vec<(f64, f64)> = Vec::new();
    for run in &scene.encoding().resources.glyph_runs {
        let m = run.transform.matrix;
        let rotated = m[0].abs() < 1e-3 && m[3].abs() < 1e-3;
        if rotated {
            continue;
        }
        let x0 = f64::from(run.transform.translation[0]);
        let (_, label) = candidates
            .iter()
            .min_by(|a, b| (a.0 - x0).abs().partial_cmp(&(b.0 - x0).abs()).unwrap())
            .expect("fixture check: at least one candidate tick");
        spans.push((
            x0,
            x0 + brightfield_render::text::measure_width(label, size),
        ));
    }
    spans.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    for pair in spans.windows(2) {
        assert!(
            pair[0].1 <= pair[1].0,
            "two drawn tick labels overlap: {pair:?} (all spans: {spans:?})"
        );
    }
}

/// **The same axis, at 240 and at 720 points wide** — so the claim above is a
/// rule about the render path rather than a fact about today's one measured
/// column width.
#[test]
fn the_time_axis_does_not_collide_at_240_or_720_points() {
    let path = fixture();
    let chosen = path.to_str().expect("utf-8 fixture path");
    let opened = data_file::open(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let categories = fixture_day_categories(&opened.composed);

    for width in [240.0_f64, 720.0_f64] {
        let (scene, ticks) = day_axis_scene(&categories, width);
        assert_no_tick_label_overlap(&scene, &ticks, brightfield_render::text::LABEL_SIZE);
    }
}

// ---------------------------------------------------------------------------
// The grid as the canvas's view of the node — the full column header band.
// ---------------------------------------------------------------------------

/// Where the navigator rail drew its `grid` row at [`SHORT_WINDOW`] — the
/// point the captures below click.
///
/// Read off a settled headless window rather than typed, for the reason
/// [`pane_rects`] reads the ledger control off one: a click at a coordinate
/// that missed would photograph the dashboard again and the pair below would
/// pin the wrong picture. Read in light mode and used for both captures,
/// because the rail's layout does not depend on the mode — the assertion in
/// each test that the grid took the canvas is what says the click landed.
fn grid_row_centre() -> egui::Pos2 {
    let path = housing();
    let chosen = path.to_str().expect("utf-8 fixture path");
    let boot = Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let mut app = brightfield_shell::window::MeridianApp::headless(boot, Mode::Light);
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(SHORT_WINDOW.0, SHORT_WINDOW.1),
        )),
        ..Default::default()
    };
    for _ in 0..3 {
        let _ = ctx.run_ui(raw.clone(), |ui| app.draw(ui));
    }
    for events in expand_the_spine() {
        let mut input = raw.clone();
        input.events = events;
        let _ = ctx.run_ui(input, |ui| app.draw(ui));
    }
    let rows = app.spine_rows().to_vec();
    rows.iter()
        .find(|row| {
            row.role == brightfield_shell::protocol::SpineRole::Asset
                && row.label == "california_housing_sample"
        })
        .unwrap_or_else(|| {
            let drawn: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
            panic!(
                "the navigator rail drew no `california_housing_sample` asset row; it drew {drawn:?}"
            )
        })
        .rect
        .center()
}

/// The frames that expand the navigator spine and click its `grid` row, then
/// three to settle.
fn open_the_grid_view(at: egui::Pos2) -> Vec<Vec<egui::Event>> {
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    let mut script = expand_the_spine();
    script.extend([
        vec![egui::Event::PointerMoved(at)],
        vec![button(true), button(false)],
        Vec::new(),
        Vec::new(),
        Vec::new(),
    ]);
    script
}

/// The structural guard the two captures below run first.
///
/// `UPDATE_SNAPSHOTS=1` writes whatever `image_snapshot` is handed, so a
/// regeneration of a window whose click missed the grid row would commit a
/// photograph of the dashboard under the grid view's name, and each later run
/// would agree with it. This settles the same window under the same script and
/// says what the frame holds: the grid on the canvas as one pane, and a full
/// band over the fixture's nine columns.
fn assert_grid_view_is_what_is_being_photographed(at: egui::Pos2) {
    let path = housing();
    let chosen = path.to_str().expect("utf-8 fixture path");
    let boot = Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let mut app = brightfield_shell::window::MeridianApp::headless(boot, Mode::Light);
    let ctx = egui::Context::default();
    let screen =
        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(SHORT_WINDOW.0, SHORT_WINDOW.1));
    for _ in 0..3 {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| app.draw(ui));
    }
    for events in open_the_grid_view(at) {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| app.draw(ui));
    }
    let panes: Vec<&str> = app.canvas_panes().panes.iter().map(|p| p.name).collect();
    assert_eq!(
        panes,
        vec!["grid"],
        "the click at {at:?} did not put the grid on the canvas — the capture \
         below would photograph whatever is there instead"
    );
    let drawn = app
        .chart_doc()
        .grid_drawn()
        .cloned()
        .expect("the grid pane laid a table out");
    assert_eq!(
        drawn.columns, HOUSING_COLUMN_COUNT,
        "the grid is of a table with {} columns, not the {HOUSING_COLUMN_COUNT} \
         this pair is photographed over",
        drawn.columns
    );
    assert!(
        drawn.band.iter().all(|cell| cell.density
            == brightfield_shell::column_header::GridDensity::Compact
            && cell.distinct.is_some()),
        "the band in the frame being photographed is not the compact one: {:?}",
        drawn.band
    );
}

/// How many columns the housing fixture has.
const HOUSING_COLUMN_COUNT: usize = 9;

/// **The grid as the canvas's view of the table, as pixels** — the full column
/// header band over the file's nine columns, at 1440 by 900.
///
/// The companion to [`the_generated_dashboard_light_baseline`], which
/// photographs the same file with the grid as a quarter of the canvas and the
/// band at its compact density. Between them the pair pins both densities, and
/// each reddens when the rows its own density draws go missing.
#[test]
fn the_grid_view_light_baseline() {
    let at = grid_row_centre();
    assert_grid_view_is_what_is_being_photographed(at);
    assert_one_grid_per_frame(&open_the_grid_view(at));
    let image = capture_grid_view(Mode::Light, at, "grid_view_light");
    egui_kittest::image_snapshot(&image, "grid_view_light");
}

/// **The dark twin of [`the_grid_view_light_baseline`]** — the same frame, the
/// same script, the ink moved.
#[test]
fn the_grid_view_dark_baseline() {
    let at = grid_row_centre();
    assert_grid_view_is_what_is_being_photographed(at);
    assert_one_grid_per_frame(&open_the_grid_view(at));
    let image = capture_grid_view(Mode::Dark, at, "grid_view_dark");
    egui_kittest::image_snapshot(&image, "grid_view_dark");
}

/// [`housing`] at [`SHORT_WINDOW`] with the grid put on the canvas, read back
/// as pixels.
fn capture_grid_view(mode: Mode, at: egui::Pos2, name: &str) -> image::RgbaImage {
    let path = housing();
    let chosen = path.to_str().expect("utf-8 fixture path");
    std::env::remove_var(brightfield_shell::devtools::DEVTOOLS_VAR);
    let boot = Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let out = scratch(name);
    let (w, h) = brightfield_shell::capture::capture_png_at(
        boot,
        mode,
        SCALE,
        SHORT_WINDOW,
        &out,
        open_the_grid_view(at),
    )
    .unwrap_or_else(|e| panic!("capture {name}: {e}"));
    assert!(w > 0 && h > 0, "{name}: empty capture");
    image::open(&out)
        .unwrap_or_else(|e| panic!("read capture {}: {e}", out.display()))
        .to_rgba8()
}

// ---------------------------------------------------------------------------
// One grid per frame
// ---------------------------------------------------------------------------

/// **One table filed per frame** — the guard the dashboard and grid-view
/// baselines run ahead of their photographs.
///
/// A photograph cannot see a second grid drawn under the first. So the guard
/// settles [`housing`] under the photograph's own `script` and counts the
/// tables that frame filed: a frame that draws the grid twice files two and
/// fails here, before any picture is taken.
fn assert_one_grid_per_frame(script: &[Vec<egui::Event>]) {
    let path = housing();
    let chosen = path.to_str().expect("utf-8 fixture path");
    let boot = Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let mut app = MeridianApp::headless(boot, Mode::Light);
    let ctx = egui::Context::default();
    let screen =
        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(SHORT_WINDOW.0, SHORT_WINDOW.1));
    let run = |app: &mut MeridianApp, events: Vec<egui::Event>| {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| app.draw(ui));
    };
    let settle = |app: &mut MeridianApp, script: &[Vec<egui::Event>]| {
        for events in std::iter::once(Vec::new())
            .chain(script.iter().cloned())
            .chain(std::iter::repeat_n(Vec::new(), 3))
        {
            run(app, events);
        }
    };
    let filed = |app: &MeridianApp, when: &str| {
        let n = app.chart_doc().tables_filed();
        assert_eq!(
            n, 1,
            "{when}, the frame filed {n} tables — the grid drew more than once"
        );
    };
    settle(&mut app, script);
    filed(&app, "at the photographed state");
}
