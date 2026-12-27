//! `export-png` and `export-data`: the shipped binary, run with no window,
//! writes the picture of a chart, dashboard or panel, or the rows it reads,
//! from a Protocol that has run.
//!
//! The Protocols are real runs, as in `tests/protocol_panels.rs`: the CO2
//! fixture copied into a directory of the test's own and run by `arc`.

use crate::support::agent_protocol;

use std::path::Path;
use std::process::{Command, Output};

use agent_protocol::{copied_fixture, ran_fixture, run_protocol};
use brightfield_render::ink::ChartInk;
use brightfield_shell::capture::render_export;
use brightfield_shell::design::Mode;
use brightfield_shell::legend::{right_blocks, LegendSpec};
use brightfield_shell::protocol_panels::load;
use brightfield_spec::layout::Rect;
use calamine::{Data, Reader};
use meridian_design::control::ICON_XS;

const LINE: &str = "co2_per_capita_since_1990";
const CHANGE: &str = "co2_per_capita_change_pct";

fn export(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_brightfield-shell"))
        .args(args)
        .output()
        .expect("the binary runs")
}

fn path_arg(p: &Path) -> &str {
    p.to_str().expect("a UTF-8 path")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn code(out: &Output) -> i32 {
    out.status.code().expect("the binary exited")
}

#[test]
fn png_of_a_panel() {
    let ran = ran_fixture("co2-per-capita");
    let out = export(&["export-png", path_arg(&ran.dir), LINE]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let png = ran.dir.join("exports").join(format!("{LINE}.png"));
    assert_eq!(stdout(&out).trim(), png.display().to_string());

    let mut panels = load(&ran.dir, Rect::zero()).expect("the Protocol opens");
    let index = panels
        .tiles
        .iter()
        .position(|t| t.file == Path::new(&format!("panels/{LINE}.yaml")))
        .expect("the line panel");
    let composed = panels.tiles.remove(index).outcome.expect("it draws");
    let (w, h) = (composed.width, composed.height);
    assert_eq!((w, h), (760, 440), "the panel declares its size");
    let want = render_export(&composed, 2.0).expect("renders");

    let got = image::open(&png).expect("a PNG").to_rgba8();
    assert_eq!(got.dimensions(), (w * 2, h * 2));
    assert_eq!(got.dimensions(), want.dimensions());
    assert!(got.as_raw() == want.as_raw(), "the pixels differ");
}

/// The rows of swatches down the legend at the right of the panel `name`'s
/// export, as the colour of each run of rows that wear one of its entries'
/// colours, in order from the top, with whether something is drawn beside it.
fn legend_swatches(dir: &Path, name: &str, png: &Path, scale: f32) -> (Vec<[u8; 3]>, Vec<[u8; 3]>) {
    let mut panels = load(dir, Rect::zero()).expect("the Protocol opens");
    let index = panels
        .tiles
        .iter()
        .position(|t| t.file == Path::new(&format!("panels/{name}.yaml")))
        .expect("the panel");
    let composed = panels.tiles.remove(index).outcome.expect("it draws");
    let blocks = right_blocks(&composed);
    assert_eq!(blocks.len(), 1, "one legend at the plot's right");
    let (_, legend, band) = &blocks[0];
    let LegendSpec::Categorical { entries } = legend else {
        panic!("a categorical legend: {legend:?}");
    };
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let wanted: Vec<[u8; 3]> = entries
        .iter()
        .map(|e| [q(e.colour[0]), q(e.colour[1]), q(e.colour[2])])
        .collect();

    let image = image::open(png).expect("a PNG").to_rgba8();
    let x = ((band.x as f32 + ICON_XS / 2.0) * scale).round() as u32;
    let label_x = ((band.x as f32 + ICON_XS + 8.0) * scale).round() as u32;
    let top = (band.y as f32 * scale).round() as u32;
    let bottom = (((band.y + band.height) as f32) * scale).round() as u32;
    let near =
        |p: &image::Rgba<u8>, c: [u8; 3]| p[3] > 250 && (0..3).all(|k| p[k].abs_diff(c[k]) <= 3);
    let mut runs: Vec<[u8; 3]> = Vec::new();
    let mut previous: Option<[u8; 3]> = None;
    for y in top..bottom.min(image.height()) {
        let p = image.get_pixel(x, y);
        let hit = wanted.iter().copied().find(|c| near(p, *c));
        if let Some(c) = hit {
            if previous != Some(c) {
                runs.push(c);
                // Each swatch has its label beside it: some pixel there that
                // is not the background the band stands on.
                let background = *image.get_pixel(label_x + 60, y.saturating_sub(4));
                let labelled = (y..(y + (ICON_XS * scale) as u32).min(image.height())).any(|ly| {
                    (label_x..(label_x + (40.0 * scale) as u32).min(image.width())).any(|lx| {
                        image
                            .get_pixel(lx, ly)
                            .0
                            .iter()
                            .zip(background.0.iter())
                            .any(|(a, b)| a.abs_diff(*b) > 40)
                    })
                });
                assert!(labelled, "the swatch at row {y} has no label beside it");
            }
        }
        previous = hit;
    }
    (runs, wanted)
}

#[test]
fn png_of_a_panel_draws_its_legend_where_the_window_does() {
    let ran = ran_fixture("co2-per-capita");
    // The line's nine countries are seven names and one "Other".
    for (name, count) in [(LINE, 8), (CHANGE, 3)] {
        let out = export(&["export-png", path_arg(&ran.dir), name]);
        assert_eq!(code(&out), 0, "{}", stderr(&out));
        let png = ran.dir.join("exports").join(format!("{name}.png"));
        let (runs, wanted) = legend_swatches(&ran.dir, name, &png, 2.0);
        assert_eq!(wanted.len(), count, "{name}: the legend's entries");
        assert_eq!(
            runs, wanted,
            "{name}: one swatch per entry, in its colour, in order"
        );
    }
}

#[test]
fn png_of_a_panel_whose_colours_repeat_warns_and_still_succeeds() {
    let ran = ran_fixture("co2-per-capita");
    let out = export(&["export-png", path_arg(&ran.dir), LINE]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(
        stderr(&out).contains(&format!(
            "panels/{LINE}.yaml: 9 series share 8 colours, so the last 2 are grouped as "
        )),
        "{}",
        stderr(&out)
    );
}

#[test]
fn png_of_a_panel_with_an_option_nothing_draws_says_so_and_still_succeeds() {
    let ran = ran_fixture("co2-per-capita");
    std::fs::write(
        ran.dir.join("panels/labelled.yaml"),
        "plot:\n  - mark: text\n    data: { from: co2_per_capita_change }\n    \
         x: change_pct\n    y: country\n    text: change_pct\n    rotate: -10\n",
    )
    .expect("the panel writes");
    let out = export(&["export-png", path_arg(&ran.dir), "labelled"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(
        ran.dir.join("exports/labelled.png").is_file(),
        "the panel still draws"
    );
    assert_eq!(
        stderr(&out),
        "panels/labelled.yaml: The `rotate` option on `text` is not supported yet, so it had no \
         effect.\n"
    );
}

#[test]
fn png_of_a_panel_whose_mark_draws_nothing_says_why_and_still_succeeds() {
    let ran = ran_fixture("co2-per-capita");
    // A bar's band axis on a scale the file wrote linear: it has rows and no
    // band to stand them in.
    std::fs::write(
        ran.dir.join("panels/blank.yaml"),
        "plot:\n  - mark: barY\n    data: { from: co2_per_capita_change }\n    \
         x: change_pct\n    y: change_pct\nxScale: linear\n",
    )
    .expect("the panel writes");
    let out = export(&["export-png", path_arg(&ran.dir), "blank"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(ran.dir.join("exports/blank.png").is_file());
    assert_eq!(
        stderr(&out),
        "panels/blank.yaml: The `barY` layer drew nothing: its horizontal position (`x`) is a \
         number column on a linear scale, but this layer needs categories there.\n"
    );
}

#[test]
fn png_of_a_panel_that_fits_the_palette_says_nothing() {
    let ran = ran_fixture("co2-per-capita");
    let out = export(&[
        "export-png",
        path_arg(&ran.dir),
        "co2_per_capita_change_pct",
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert_eq!(stderr(&out), "");
}

#[test]
fn png_takes_a_scale_and_an_out_path() {
    let ran = ran_fixture("co2-per-capita");
    let to = ran.dir.join("elsewhere").join("one.png");
    let out = export(&[
        "export-png",
        path_arg(&ran.dir.join("arcform.yaml")),
        &format!("panels/{LINE}.yaml"),
        "--scale",
        "1",
        "--out",
        path_arg(&to),
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let got = image::open(&to).expect("a PNG");
    let panels = load(&ran.dir, Rect::zero()).expect("opens");
    let composed = panels
        .tiles
        .iter()
        .find_map(|t| {
            t.outcome
                .as_ref()
                .ok()
                .filter(|_| t.file.ends_with(format!("{LINE}.yaml")))
        })
        .expect("the line panel");
    assert_eq!(
        (got.width(), got.height()),
        (composed.width, composed.height)
    );
}

/// Copy the fixture's panel `name` into `charts/<to>.yaml`.
fn panel_as_chart(dir: &Path, name: &str, to: &str) {
    std::fs::create_dir_all(dir.join("charts")).expect("a charts folder");
    std::fs::copy(
        dir.join("panels").join(format!("{name}.yaml")),
        dir.join("charts").join(format!("{to}.yaml")),
    )
    .expect("the panel copies");
}

#[test]
fn png_of_a_chart_draws_as_the_same_spec_does_as_a_panel() {
    let ran = ran_fixture("co2-per-capita");
    panel_as_chart(&ran.dir, CHANGE, "change");

    let out = export(&["export-png", path_arg(&ran.dir), "change"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let chart_png = ran.dir.join("exports").join("change.png");
    assert_eq!(stdout(&out).trim(), chart_png.display().to_string());

    let panel_png = ran.dir.join("exports").join(format!("{CHANGE}.png"));
    let out = export(&["export-png", path_arg(&ran.dir), CHANGE]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));

    let chart = image::open(&chart_png).expect("a PNG").to_rgba8();
    let panel = image::open(&panel_png).expect("a PNG").to_rgba8();
    assert_eq!(chart.dimensions(), panel.dimensions());
    assert!(chart.as_raw() == panel.as_raw(), "the pixels differ");
}

#[test]
fn png_of_a_dashboard_draws_the_charts_it_names() {
    let ran = ran_fixture("co2-per-capita");
    panel_as_chart(&ran.dir, CHANGE, "change");
    panel_as_chart(&ran.dir, LINE, "line");
    std::fs::create_dir_all(ran.dir.join("dashboards")).expect("a dashboards folder");
    std::fs::write(
        ran.dir.join("dashboards/overview.yaml"),
        "title: Overview\nhconcat:\n  - chart: change\n  - chart: line\n",
    )
    .expect("the dashboard");

    let to = ran.dir.join("overview.png");
    let out = export(&[
        "export-png",
        path_arg(&ran.dir),
        "dashboards/overview.yaml",
        "--scale",
        "1",
        "--out",
        path_arg(&to),
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let dashboard = image::open(&to).expect("a PNG");

    let line = export(&[
        "export-png",
        path_arg(&ran.dir),
        "charts/line",
        "--scale",
        "1",
    ]);
    assert_eq!(code(&line), 0, "{}", stderr(&line));
    let line = image::open(ran.dir.join("exports/line.png")).expect("a PNG");
    assert!(
        dashboard.width() > line.width(),
        "the dashboard sets two charts side by side: {} wide, one chart {}",
        dashboard.width(),
        line.width()
    );
}

/// The chart surface `--theme dark` or `--theme light` draws on.
fn surface(dark: bool) -> image::Rgba<u8> {
    let c = ChartInk::for_mode(dark).background.to_rgba8();
    image::Rgba([c.r, c.g, c.b, c.a])
}

/// Run `export-png` on `name` with `theme`'s arguments, into a file of its own.
fn png_in_theme(dir: &Path, name: &str, theme: &[&str]) -> image::RgbaImage {
    let file = format!("{}-{}.png", name.replace('/', "-"), theme.join(""));
    let to = dir.join(file);
    let mut args = vec!["export-png", path_arg(dir), name, "--out", path_arg(&to)];
    args.extend_from_slice(theme);
    let out = export(&args);
    assert_eq!(code(&out), 0, "{name} {theme:?}: {}", stderr(&out));
    image::open(&to).expect("a PNG").to_rgba8()
}

#[test]
fn png_of_a_panel_in_the_dark_theme_is_the_window_s_dark_panel() {
    let ran = ran_fixture("co2-per-capita");
    let mut panels = load(&ran.dir, Rect::zero()).expect("the Protocol opens");
    panels.compose_tiles_at(Rect::zero(), Mode::Dark);
    let index = panels
        .tiles
        .iter()
        .position(|t| t.file == Path::new(&format!("panels/{LINE}.yaml")))
        .expect("the line panel");
    let composed = panels.tiles.remove(index).outcome.expect("it draws");
    assert_eq!(composed.mode, Mode::Dark);
    let want = render_export(&composed, 2.0).expect("renders");

    let got = png_in_theme(&ran.dir, LINE, &["--theme", "dark"]);
    assert_eq!(got.dimensions(), want.dimensions());
    assert!(got.as_raw() == want.as_raw(), "the pixels differ");
}

#[test]
fn png_of_each_kind_draws_in_the_theme_asked_for_and_light_by_default() {
    let ran = ran_fixture("co2-per-capita");
    panel_as_chart(&ran.dir, CHANGE, "change");
    panel_as_chart(&ran.dir, LINE, "line");
    std::fs::create_dir_all(ran.dir.join("dashboards")).expect("a dashboards folder");
    std::fs::write(
        ran.dir.join("dashboards/overview.yaml"),
        "title: Overview\nhconcat:\n  - chart: change\n  - chart: line\n",
    )
    .expect("the dashboard");
    assert_ne!(surface(true), surface(false));

    let panel = format!("panels/{LINE}");
    for name in [panel.as_str(), "charts/line", "dashboards/overview"] {
        let dark = png_in_theme(&ran.dir, name, &["--theme", "dark"]);
        let light = png_in_theme(&ran.dir, name, &["--theme", "light"]);
        let default = png_in_theme(&ran.dir, name, &[]);
        assert!(default == light, "{name}: the default is light");
        assert_eq!(dark.dimensions(), light.dimensions(), "{name}");
        let count = |image: &image::RgbaImage, of: image::Rgba<u8>| {
            image.pixels().filter(|p| **p == of).count()
        };
        let half = (dark.width() * dark.height()) as usize / 2;
        assert!(count(&dark, surface(true)) > half, "{name}: a dark surface");
        assert_eq!(count(&dark, surface(false)), 0, "{name}: no light surface");
        assert!(count(&light, surface(false)) > half, "{name}: a light one");
    }
}

#[test]
fn a_theme_that_is_not_light_or_dark_is_a_usage_error() {
    for (args, says) in [
        (
            vec!["export-png", "proto", "x", "--theme", "system"],
            "--theme is light or dark, not system",
        ),
        (
            vec!["export-png", "proto", "x", "--theme"],
            "--theme needs light or dark",
        ),
        (
            vec!["export-data", "proto", "x", "--theme", "dark"],
            "unknown option --theme",
        ),
    ] {
        let out = export(&args);
        assert_eq!(code(&out), 2, "{args:?}: {}", stderr(&out));
        assert!(stderr(&out).contains(says), "{args:?}: {}", stderr(&out));
    }
}

#[test]
fn png_of_a_name_two_folders_hold_asks_for_its_folder() {
    let ran = ran_fixture("co2-per-capita");
    panel_as_chart(&ran.dir, CHANGE, CHANGE);

    let out = export(&["export-png", path_arg(&ran.dir), CHANGE]);
    assert_eq!(code(&out), 1);
    let err = stderr(&out);
    assert!(
        err.contains(&format!("charts/{CHANGE}.yaml"))
            && err.contains(&format!("panels/{CHANGE}.yaml")),
        "{err}"
    );

    for named in [format!("charts/{CHANGE}"), format!("panels/{CHANGE}.yaml")] {
        let out = export(&["export-png", path_arg(&ran.dir), &named]);
        assert_eq!(code(&out), 0, "{named}: {}", stderr(&out));
    }
}

#[test]
fn png_of_an_unknown_name_lists_charts_and_panels() {
    let ran = ran_fixture("co2-per-capita");
    panel_as_chart(&ran.dir, CHANGE, "change");
    let out = export(&["export-png", path_arg(&ran.dir), "charts/no_such_chart"]);
    assert_eq!(code(&out), 1);
    let err = stderr(&out);
    assert!(
        err.contains("charts/no_such_chart") && err.contains("charts/change"),
        "{err}"
    );
    assert!(err.contains(&format!("panels/{LINE}")), "{err}");
}

#[test]
fn png_of_a_folder_that_is_not_a_protocol_says_so() {
    let tmp = tempfile::tempdir().expect("a temp directory");
    let out = export(&["export-png", path_arg(tmp.path()), LINE]);
    assert_eq!(code(&out), 1);
    let err = stderr(&out);
    assert!(err.contains("is not a Protocol"), "{err}");
}

#[test]
fn data_of_a_panel() {
    let ran = ran_fixture("co2-per-capita");
    let out = export(&["export-data", path_arg(&ran.dir), CHANGE]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let csv = ran.dir.join("exports").join("co2_per_capita_change.csv");
    assert_eq!(stdout(&out).trim(), csv.display().to_string());
    let text = std::fs::read_to_string(&csv).expect("the CSV");
    assert_eq!(text.lines().count(), 10, "a header and 9 rows:\n{text}");
}

/// Write `text` to `<folder>/<name>.yaml` in the Protocol at `dir`.
fn write_yaml(dir: &Path, folder: &str, name: &str, text: &str) {
    std::fs::create_dir_all(dir.join(folder)).expect("the folder");
    std::fs::write(dir.join(folder).join(format!("{name}.yaml")), text).expect("the file");
}

#[test]
fn data_of_a_chart_in_a_protocol_with_no_panels() {
    let ran = ran_fixture("co2-per-capita");
    panel_as_chart(&ran.dir, CHANGE, "change");
    std::fs::remove_dir_all(ran.dir.join("panels")).expect("no panels");

    for name in [
        "change",
        "change.yaml",
        "charts/change",
        "charts/change.yaml",
    ] {
        let csv = ran.dir.join("exports").join("co2_per_capita_change.csv");
        let _ = std::fs::remove_file(&csv);
        let out = export(&["export-data", path_arg(&ran.dir), name]);
        assert_eq!(code(&out), 0, "{name}: {}", stderr(&out));
        assert_eq!(stdout(&out).trim(), csv.display().to_string(), "{name}");
        let text = std::fs::read_to_string(&csv).expect("the CSV");
        assert_eq!(text.lines().count(), 10, "a header and 9 rows:\n{text}");
    }
}

#[test]
fn data_of_a_dashboard_writes_each_table_its_charts_read() {
    let ran = ran_fixture("co2-per-capita");
    panel_as_chart(&ran.dir, CHANGE, "change");
    panel_as_chart(&ran.dir, LINE, "line");
    write_yaml(
        &ran.dir,
        "dashboards",
        "overview",
        "title: Overview\nhconcat:\n  - chart: change\n  - chart: line\n",
    );

    let folder = ran.dir.join("rows");
    let out = export(&[
        "export-data",
        path_arg(&ran.dir),
        "overview",
        "--out",
        path_arg(&folder),
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));

    // What each chart writes by itself is what the dashboard wrote for it.
    let mut alone = Vec::new();
    for chart in ["charts/change", "charts/line"] {
        let out = export(&["export-data", path_arg(&ran.dir), chart]);
        assert_eq!(code(&out), 0, "{chart}: {}", stderr(&out));
        for path in stdout(&out).lines() {
            let path = Path::new(path);
            let name = path.file_name().expect("a file name");
            assert_eq!(
                std::fs::read(path).expect("the chart's rows"),
                std::fs::read(folder.join(name)).expect("the dashboard's rows"),
            );
            alone.push(folder.join(name).display().to_string());
        }
    }
    alone.sort();
    alone.dedup();
    assert_eq!(alone.len(), 2, "the two charts read different tables");
    let mut written: Vec<String> = stdout(&out).lines().map(str::to_string).collect();
    written.sort();
    assert_eq!(written, alone);
}

#[test]
fn data_of_a_chart_that_does_not_draw_still_exports() {
    let ran = ran_fixture("co2-per-capita");
    panel_as_chart(&ran.dir, CHANGE, "change");
    let file = ran.dir.join("charts/change.yaml");
    let text = std::fs::read_to_string(&file).expect("the chart");
    std::fs::write(&file, text.replace("mark: barX", "mark: waffleY")).expect("edits");

    let png = export(&["export-png", path_arg(&ran.dir), "change"]);
    assert_eq!(code(&png), 1);
    let out = export(&["export-data", path_arg(&ran.dir), "change"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert_eq!(stderr(&out), "");
}

#[test]
fn data_of_a_chart_or_its_dashboard_refuses_a_missing_table_or_column() {
    let ran = ran_fixture("co2-per-capita");
    panel_as_chart(&ran.dir, CHANGE, "change");
    write_yaml(
        &ran.dir,
        "dashboards",
        "overview",
        "vconcat:\n  - chart: change\n",
    );
    let file = ran.dir.join("charts/change.yaml");
    let text = std::fs::read_to_string(&file).expect("the chart");
    for (from, to, says) in [
        (
            "x: change_pct",
            "x: change_percent",
            "reads the column change_percent",
        ),
        (
            "from: co2_per_capita_change",
            "from: no_such_table",
            "reads the table no_such_table",
        ),
    ] {
        std::fs::write(&file, text.replace(from, to)).expect("edits");
        for name in ["charts/change", "dashboards/overview"] {
            let out = export(&["export-data", path_arg(&ran.dir), name]);
            assert_eq!(code(&out), 1, "{name}");
            let err = stderr(&out);
            assert!(err.contains("charts/change.yaml: "), "{name}: {err}");
            assert!(err.contains(says), "{name}: {err}");
            assert!(stdout(&out).is_empty());
        }
    }
    assert!(!ran.dir.join("exports").exists(), "nothing was written");
}

#[test]
fn data_of_a_query_over_a_missing_table_writes_nothing() {
    let ran = ran_fixture("co2-per-capita");
    let queried = "data:\n  q: SELECT * FROM no_such_table\nplot:\n  - mark: barX\n    \
                   data: { from: q }\n    x: change_pct\n    y: country\n";
    panel_as_chart(&ran.dir, CHANGE, "change");
    write_yaml(&ran.dir, "charts", "queried", queried);
    let both = "vconcat:\n  - chart: change\n  - chart: queried\n";
    write_yaml(&ran.dir, "dashboards", "overview", both);
    // A panel that reads a table that is there and queries one that is not.
    let panel = "data:\n  q: SELECT * FROM no_such_table\nplot:\n  - mark: barX\n    \
                 data: { from: co2_per_capita_change }\n    x: change_pct\n    y: country\n  \
                 - mark: barX\n    data: { from: q }\n    x: change_pct\n    y: country\n";
    write_yaml(&ran.dir, "panels", "mixed", panel);

    for name in ["dashboards/overview", "panels/mixed"] {
        let out = export(&["export-data", path_arg(&ran.dir), name]);
        assert_eq!(code(&out), 1, "{name}");
        let err = stderr(&out);
        assert!(
            err.contains(&format!("{name}.yaml: ")) && err.contains("no_such_table"),
            "{name}: {err}"
        );
        assert!(stdout(&out).is_empty(), "{name}");
        assert!(
            !ran.dir.join("exports").exists(),
            "{name}: nothing was written"
        );
    }
}

#[test]
fn data_of_a_dashboard_naming_a_chart_with_no_file_fails() {
    let ran = ran_fixture("co2-per-capita");
    panel_as_chart(&ran.dir, CHANGE, "change");
    write_yaml(
        &ran.dir,
        "dashboards",
        "overview",
        "vconcat:\n  - chart: change\n  - chart: gone\n",
    );
    let out = export(&["export-data", path_arg(&ran.dir), "overview"]);
    assert_eq!(code(&out), 1);
    let err = stderr(&out);
    assert!(err.contains("names the chart gone"), "{err}");
    assert!(!ran.dir.join("exports").exists(), "nothing was written");
}

#[test]
fn data_of_a_dashboard_whose_own_data_a_chart_reads_exports() {
    let ran = ran_fixture("co2-per-capita");
    write_yaml(
        &ran.dir,
        "charts",
        "shared",
        "plot:\n  - mark: barX\n    data: { from: shared_rows }\n    x: change_pct\n    y: country\n",
    );
    write_yaml(
        &ran.dir,
        "dashboards",
        "overview",
        "data:\n  shared_rows: SELECT * FROM co2_per_capita_change\nvconcat:\n  - chart: shared\n",
    );
    let out = export(&["export-data", path_arg(&ran.dir), "overview"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let csv = ran.dir.join("exports").join("co2_per_capita_change.csv");
    assert_eq!(stdout(&out).trim(), csv.display().to_string());
}

#[test]
fn data_of_a_name_two_folders_hold_or_none_does_says_which_there_are() {
    let ran = ran_fixture("co2-per-capita");
    panel_as_chart(&ran.dir, CHANGE, CHANGE);
    let out = export(&["export-data", path_arg(&ran.dir), CHANGE]);
    assert_eq!(code(&out), 1);
    let err = stderr(&out);
    assert!(
        err.contains(&format!("charts/{CHANGE}.yaml"))
            && err.contains(&format!("panels/{CHANGE}.yaml")),
        "{err}"
    );

    let out = export(&["export-data", path_arg(&ran.dir), "no_such"]);
    assert_eq!(code(&out), 1);
    let err = stderr(&out);
    assert!(
        err.contains(&format!("charts/{CHANGE}")) && err.contains(&format!("panels/{LINE}")),
        "{err}"
    );
}

#[test]
fn data_of_a_chart_in_a_protocol_that_has_not_run_says_so() {
    let fixture = copied_fixture("co2-per-capita");
    panel_as_chart(&fixture.dir, CHANGE, "change");
    let out = export(&["export-data", path_arg(&fixture.dir), "change"]);
    assert_eq!(code(&out), 1);
    assert!(stderr(&out).contains("has not run yet"), "{}", stderr(&out));
}

#[test]
fn data_into_a_folder_named_with_a_trailing_separator() {
    let ran = ran_fixture("co2-per-capita");
    let folder = ran.dir.join("rows");
    let out_arg = format!("{}{}", folder.display(), std::path::MAIN_SEPARATOR);
    let out = export(&["export-data", path_arg(&ran.dir), CHANGE, "--out", &out_arg]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let csv = folder.join("co2_per_capita_change.csv");
    assert!(
        csv.is_file(),
        "a trailing separator names a folder to write into: {}",
        stdout(&out)
    );
}

#[test]
fn parquet_data() {
    let ran = ran_fixture("co2-per-capita");
    let out = export(&[
        "export-data",
        path_arg(&ran.dir),
        CHANGE,
        "--format",
        "parquet",
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let file = ran
        .dir
        .join("exports")
        .join("co2_per_capita_change.parquet");
    let conn = duckdb::Connection::open_in_memory().expect("DuckDB");
    let rows: i64 = conn
        .query_row(
            &format!("SELECT count(*) FROM read_parquet('{}')", file.display()),
            [],
            |r| r.get(0),
        )
        .expect("DuckDB reads it back");
    assert_eq!(rows, 9);
}

#[test]
fn unknown_panel_fails() {
    let ran = ran_fixture("co2-per-capita");
    let out = export(&["export-png", path_arg(&ran.dir), "no_such_panel"]);
    assert_eq!(code(&out), 1);
    let err = stderr(&out);
    assert!(err.contains("no_such_panel"), "{err}");
    assert!(err.contains(LINE) && err.contains(CHANGE), "{err}");
}

#[test]
fn data_of_a_panel_with_an_unsupported_mark_still_exports() {
    let ran = ran_fixture("co2-per-capita");
    let file = ran.dir.join(format!("panels/{CHANGE}.yaml"));
    let text = std::fs::read_to_string(&file).expect("the panel");
    std::fs::write(&file, text.replace("mark: barX", "mark: waffleY")).expect("edits");

    let png = export(&["export-png", path_arg(&ran.dir), CHANGE]);
    assert_eq!(code(&png), 1);
    assert!(stderr(&png).contains("waffleY"), "{}", stderr(&png));

    let out = export(&["export-data", path_arg(&ran.dir), CHANGE]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert_eq!(stderr(&out), "");
    let csv = ran.dir.join("exports").join("co2_per_capita_change.csv");
    assert_eq!(stdout(&out).trim(), csv.display().to_string());
    let rows = std::fs::read_to_string(&csv).expect("the CSV");
    assert_eq!(rows.lines().count(), 10, "a header and 9 rows:\n{rows}");
}

#[test]
fn data_of_a_panel_that_fails_to_compose_still_exports() {
    let ran = ran_fixture("co2-per-capita");
    std::fs::write(
        ran.dir.join("panels/overrun_margin.yaml"),
        "width: 640\nmarginLeft: 700\nplot:\n  - mark: barX\n    \
         data: { from: co2_per_capita_change }\n    x: change_pct\n    y: country\n",
    )
    .expect("the panel writes");

    let png = export(&["export-png", path_arg(&ran.dir), "overrun_margin"]);
    assert_eq!(code(&png), 1);
    assert!(stderr(&png).contains("marginLeft"), "{}", stderr(&png));

    let out = export(&["export-data", path_arg(&ran.dir), "overrun_margin"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert_eq!(stderr(&out), "");
    let csv = ran.dir.join("exports").join("co2_per_capita_change.csv");
    assert_eq!(stdout(&out).trim(), csv.display().to_string());
    let rows = std::fs::read_to_string(&csv).expect("the CSV");
    assert_eq!(rows.lines().count(), 10, "a header and 9 rows:\n{rows}");
}

#[test]
fn data_of_a_panel_with_an_unsupported_mark_still_refuses_missing_table_or_column() {
    let ran = ran_fixture("co2-per-capita");
    let file = ran.dir.join(format!("panels/{CHANGE}.yaml"));
    let original = std::fs::read_to_string(&file).expect("the panel");

    std::fs::write(
        &file,
        original
            .replace("mark: barX", "mark: waffleY")
            .replace("x: change_pct", "x: change_percent"),
    )
    .expect("edits");
    let missing_col = export(&["export-data", path_arg(&ran.dir), CHANGE]);
    assert_eq!(code(&missing_col), 1);
    assert!(
        stderr(&missing_col).contains("change_percent"),
        "{}",
        stderr(&missing_col)
    );
    assert!(stdout(&missing_col).is_empty());

    std::fs::write(
        &file,
        original
            .replace("mark: barX", "mark: waffleY")
            .replace("from: co2_per_capita_change", "from: no_such_table"),
    )
    .expect("edits");
    let missing_table = export(&["export-data", path_arg(&ran.dir), CHANGE]);
    assert_eq!(code(&missing_table), 1);
    assert!(
        stderr(&missing_table).contains("no_such_table"),
        "{}",
        stderr(&missing_table)
    );
    assert!(stdout(&missing_table).is_empty());

    std::fs::write(&file, "plot: [ { mark: dot\n").expect("edits");
    let unreadable = export(&["export-data", path_arg(&ran.dir), CHANGE]);
    assert_eq!(code(&unreadable), 1);
    assert!(
        stderr(&unreadable).contains(&format!("panels/{CHANGE}.yaml:")),
        "{}",
        stderr(&unreadable)
    );
    assert!(stdout(&unreadable).is_empty());
}

/// **`export-data` refuses a missing column on a `$param`-backed panel, chart,
/// and dashboard naming that chart**, writing nothing.
#[test]
fn export_data_refuses_missing_column_on_param_table_panel_chart_and_dashboard() {
    let ran = ran_fixture("co2-per-capita");
    let bad_spec = "\
params:
  data: co2_per_capita_change
plot:
  - mark: barX
    data: { from: $data }
    x: change_percent
    y: country
";
    std::fs::write(ran.dir.join("panels/param_bad_panel.yaml"), bad_spec).expect("panel");
    std::fs::create_dir_all(ran.dir.join("charts")).expect("charts");
    std::fs::write(ran.dir.join("charts/param_bad_chart.yaml"), bad_spec).expect("chart");
    std::fs::create_dir_all(ran.dir.join("dashboards")).expect("dashboards");
    std::fs::write(
        ran.dir.join("dashboards/param_bad_dash.yaml"),
        "hconcat:\n  - chart: param_bad_chart\n",
    )
    .expect("dashboard");

    for (name, expected_file) in [
        ("param_bad_panel", "panels/param_bad_panel.yaml"),
        ("param_bad_chart", "charts/param_bad_chart.yaml"),
        ("param_bad_dash", "charts/param_bad_chart.yaml"),
    ] {
        let out_dir = tempfile::tempdir().expect("out dir");
        let out_arg = out_dir.path().to_string_lossy().into_owned();
        let out = export(&["export-data", path_arg(&ran.dir), name, "--out", &out_arg]);
        assert_eq!(code(&out), 1, "{name}: stderr={}", stderr(&out));
        assert!(
            stderr(&out).contains(expected_file) && stderr(&out).contains("change_percent"),
            "{name}: {}",
            stderr(&out)
        );
        assert!(stdout(&out).is_empty(), "{name}: {}", stdout(&out));
        assert!(
            std::fs::read_dir(out_dir.path())
                .expect("read out dir")
                .next()
                .is_none(),
            "{name}: export-data must write nothing on refusal"
        );
    }
}

#[test]
fn broken_panel_fails() {
    let ran = ran_fixture("co2-per-capita");
    let file = ran.dir.join(format!("panels/{CHANGE}.yaml"));
    let text = std::fs::read_to_string(&file).expect("the panel");
    std::fs::write(&file, text.replace("x: change_pct", "x: change_percent")).expect("edits");
    for args in [
        ["export-png", path_arg(&ran.dir), CHANGE],
        ["export-data", path_arg(&ran.dir), CHANGE],
    ] {
        let out = export(&args);
        assert_eq!(code(&out), 1);
        assert!(
            stderr(&out).contains(&format!(
                "panels/{CHANGE}.yaml: This chart reads the column change_percent from"
            )),
            "{}",
            stderr(&out)
        );
        assert!(stdout(&out).is_empty());
    }
}

#[test]
fn unrun_protocol_fails() {
    let fixture = copied_fixture("co2-per-capita");
    let out = export(&["export-png", path_arg(&fixture.dir), LINE]);
    assert_eq!(code(&out), 1);
    assert!(stderr(&out).contains("has not run yet"), "{}", stderr(&out));
}

#[test]
fn usage_errors_exit_2() {
    for args in [
        &["export-png"][..],
        &["export-png", "somewhere"],
        &["export-data", "somewhere", "p", "--format", "tsv"],
        &["export-png", "somewhere", "p", "--scale", "0"],
        &["export-png", "somewhere", "p", "--bogus"],
    ] {
        let out = export(args);
        assert_eq!(code(&out), 2, "{args:?}: {}", stderr(&out));
        assert!(!stderr(&out).is_empty());
    }
}

#[test]
fn help_lists_the_exports() {
    let out = export(&["--help"]);
    assert_eq!(code(&out), 0);
    let help = stdout(&out);
    for name in ["export-pdf", "export-png", "export-data"] {
        assert!(help.contains(name), "{name} is missing:\n{help}");
    }
}

/// Whether `ext` can be installed and loaded here; prints the reason when it cannot.
fn extension_available(ext: &str) -> bool {
    let conn = duckdb::Connection::open_in_memory().expect("DuckDB");
    let sql = if brightfield_engine::Extensions::linked().installs() {
        format!("INSTALL {ext}; LOAD {ext};")
    } else {
        format!("LOAD {ext};")
    };
    match conn.execute_batch(&sql) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("skipping: the {ext} extension is neither installed nor reachable: {e}");
            false
        }
    }
}

#[test]
fn export_data_writes_an_excel_workbook_whose_dates_are_dates() {
    if !extension_available("excel") {
        return;
    }
    let tmp = tempfile::Builder::new()
        .prefix("bf-export-xlsx-")
        .tempdir()
        .expect("a temp dir");
    let dir = tmp.path().join("ledger");
    std::fs::create_dir_all(dir.join("models")).expect("models dir");
    std::fs::create_dir_all(dir.join("panels")).expect("panels dir");
    std::fs::write(
        dir.join("arcform.yaml"),
        "name: ledger\nengine: duckdb\nengine_version: '>=1.0'\nsteps:\n  - name: ledger\n    sql: models/ledger.sql\n",
    )
    .expect("manifest");
    std::fs::write(
        dir.join("models/ledger.sql"),
        "CREATE OR REPLACE TABLE ledger AS\n\
         SELECT\n\
           DATE '2026-03-15' AS booked_on,\n\
           TIMESTAMP '2026-03-15 14:30:00' AS recorded_at,\n\
           CAST(123.45 AS DECIMAL(10, 2)) AS amount,\n\
           'widget' AS item;\n",
    )
    .expect("sql");
    std::fs::write(
        dir.join("panels/ledger.yaml"),
        "plot:\n  - mark: barX\n    data: { from: ledger }\n    x: amount\n    y: item\n",
    )
    .expect("panel");
    run_protocol(&dir);

    let out = export(&["export-data", path_arg(&dir), "ledger", "--format", "xlsx"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let xlsx = dir.join("exports").join("ledger.xlsx");
    assert_eq!(stdout(&out).trim(), xlsx.display().to_string());

    let mut book = calamine::open_workbook_auto(&xlsx).expect("a valid Excel workbook");
    let sheet = book
        .sheet_names()
        .first()
        .cloned()
        .expect("at least one sheet");
    let range = book.worksheet_range(&sheet).expect("the sheet reads");
    let rows: Vec<&[Data]> = range.rows().collect();
    assert_eq!(rows.len(), 2, "a header row and one data row: {rows:?}");
    assert_eq!(
        rows[0],
        &[
            Data::String("booked_on".to_string()),
            Data::String("recorded_at".to_string()),
            Data::String("amount".to_string()),
            Data::String("item".to_string()),
        ]
    );
    match &rows[1][0] {
        Data::DateTime(dt) => {
            let (y, m, d, ..) = dt.to_ymd_hms_milli();
            assert_eq!((y, m, d), (2026, 3, 15), "date cell: {dt:?}");
        }
        Data::DateTimeIso(s) => {
            assert!(s.starts_with("2026-03-15"), "date cell: {s}");
        }
        other => panic!("expected booked_on to be an Excel date, got {other:?}"),
    }
    match &rows[1][1] {
        Data::DateTime(dt) => {
            let (y, m, d, hh, mm, ss, _) = dt.to_ymd_hms_milli();
            assert_eq!(
                (y, m, d, hh, mm, ss),
                (2026, 3, 15, 14, 30, 0),
                "timestamp cell: {dt:?}"
            );
        }
        Data::DateTimeIso(s) => {
            assert!(s.starts_with("2026-03-15T14:30:00"), "timestamp cell: {s}");
        }
        other => panic!("expected recorded_at to be an Excel datetime, got {other:?}"),
    }
    match &rows[1][2] {
        Data::Float(v) => {
            assert!((*v - 123.45).abs() < 1e-9, "decimal cell: {v}");
        }
        other => panic!("expected amount to be a numeric float cell, got {other:?}"),
    }
    assert_eq!(rows[1][3], Data::String("widget".to_string()));
}
