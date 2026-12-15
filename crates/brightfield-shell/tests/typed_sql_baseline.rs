//! **Typed SQL as pixels, in both themes.**
//!
//! The palette pair is the statement form over the housing file: the card
//! with no scrim, standing where the palette opened, and the grid previewing the
//! statement's first page under the preview label, with the column band of
//! the statement's own rows. The spine pair is the same
//! statement kept with Cmd+Enter: its step and table at the foot of the
//! Protocol with the not-recorded dot, and its table in the grid.
//!
//! The statement is read on a worker, so the capture waits after each frame
//! until the read has answered, so Cmd+Enter is pressed after the answer
//! (`capture::capture_png_awaiting`). The statement ends in an `ORDER BY`, so
//! its first page is the same on every read.
//!
//! Regenerate with `UPDATE_SNAPSHOTS=1 cargo test -p brightfield-shell --test shell
//! typed_sql_baseline::`.

use std::path::PathBuf;
use std::time::Duration;

use brightfield_shell::design::Mode;
use brightfield_shell::protocol::NOT_RECORDED;
use brightfield_shell::starts;
use brightfield_shell::window::{Boot, MeridianApp};

use crate::support::gpu_jitter;
use crate::support::harness::press;

/// The window's size: the accepted frame's.
const WINDOW: (f32, f32) = (1440.0, 900.0);

/// The statement, typed a line at a time with Enter between the lines.
const LINES: [&str; 4] = [
    "select house_age, count(*) as n",
    "from california_housing",
    "group by house_age",
    "order by house_age",
];

/// A directory of this test's own, removed when the test ends.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "bf-typed-sql-baseline-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp directory for the fixture");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `space`, then the statement typed with Enter between its lines, and, when
/// `keep`, Cmd+Enter.
fn script(keep: bool) -> Vec<Vec<egui::Event>> {
    let mut frames = vec![vec![press(egui::Key::Space, egui::Modifiers::NONE)]];
    for (i, line) in LINES.iter().enumerate() {
        if i > 0 {
            frames.push(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
        }
        frames.push(vec![egui::Event::Text((*line).to_owned())]);
    }
    if keep {
        frames.push(vec![press(egui::Key::Enter, egui::Modifiers::COMMAND)]);
        let mut cmd_shift = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
        if cfg!(target_os = "macos") {
            cmd_shift |= egui::Modifiers::MAC_CMD;
        }
        frames.push(vec![press(egui::Key::B, cmd_shift)]);
        frames.push(Vec::new());
    }
    frames
}

/// Whether the window has nothing on a worker that the picture waits for:
/// the statement on the form has been answered and its rows profiled for the
/// grid's column band, each kept statement's rows have been counted, the grid's preview has been read, and the columns of
/// the table the inspector describes have been read.
fn settled(app: &MeridianApp) -> bool {
    if app.typed_statement().is_some() {
        return app.typed_said().is_some() && !app.typed_profile_pending();
    }
    app.chart_doc()
        .typed_steps()
        .iter()
        .all(|s| s.rows.is_some())
        && app
            .chart_doc()
            .grid_preview()
            .is_none_or(|p| !p.is_reading())
        // Once the canvas holds the kept step's table, the inspector
        // describes it and asks for its columns as it draws it: the picture
        // waits for them, not for whichever of the reading line or the
        // columns a frame drew.
        && !app.inspector_awaits_columns()
}

/// What the last frame drew, noted for the guards.
#[derive(Default)]
struct Seen {
    card: Option<egui::Rect>,
    unrecorded: bool,
    statement: Option<String>,
    outline_columns: Vec<(String, Option<String>)>,
}

/// Capture the window over the housing file after [`script`] in `mode`.
fn capture(mode: Mode, name: &str, keep: bool) -> (image::RgbaImage, Seen) {
    let root = TempDir::new(name);
    let data = root.0.join(starts::HOUSING_FILE);
    std::fs::write(&data, include_bytes!("data/california_housing.parquet"))
        .expect("the housing file writes");
    let boot = Boot::data_file(data.to_str().expect("utf-8 path"))
        .unwrap_or_else(|e| panic!("open {}: {e}", data.display()));

    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.capture.png"));
    std::fs::create_dir_all(out.parent().expect("a parent")).expect("the capture's folder");
    let mut seen = Seen::default();
    let (w, h) = brightfield_shell::capture::capture_png_awaiting(
        brightfield_shell::capture::WindowCapture {
            boot,
            layout: brightfield_shell::startup::default_layout(),
            mode,
            scale: 1.0,
            size: WINDOW,
            out: &out,
            script: script(keep),
        },
        |app| app.set_typed_pause(Duration::ZERO),
        |app| {
            seen = Seen {
                card: app.typed_card_rect(),
                unrecorded: app.spine_rows().iter().any(|r| r.kind == NOT_RECORDED),
                statement: app.typed_statement().map(str::to_owned),
                outline_columns: app
                    .protocol_model()
                    .column_rows()
                    .into_iter()
                    .map(|row| (row.label, row.note))
                    .collect(),
            };
            settled(app)
        },
    )
    .unwrap_or_else(|e| panic!("capture {name}: {e}"));
    assert!(w > 0 && h > 0, "{name}: empty capture");
    let image = image::open(&out)
        .unwrap_or_else(|e| panic!("read capture {}: {e}", out.display()))
        .to_rgba8();
    (image, seen)
}

/// The statement form, guarded before its snapshot: under
/// `UPDATE_SNAPSHOTS=1` a snapshot writes whatever it is handed, so a guard
/// behind it would author a golden of the wrong window. `hosted_pixels` is
/// the failed-pixel count a hosted run measured for this surface, allowed on
/// the hosted runner alone (see `support/gpu_jitter.rs`).
fn palette_surface(mode: Mode, name: &str, hosted_pixels: usize) {
    let (image, seen) = capture(mode, name, false);
    assert_eq!(
        seen.statement.as_deref(),
        Some(LINES.join("\n").as_str()),
        "{name}: the statement form does not hold the statement"
    );
    let card = seen.card.expect("the statement form drew its card");
    assert!(
        (card.center().x - WINDOW.0 / 2.0).abs() <= 1.0,
        "{name}: the card {card:?} is not centred across the window, where the palette opened"
    );
    let options = gpu_jitter::options(egui_kittest::SnapshotOptions::default(), hosted_pixels);
    egui_kittest::image_snapshot_options(&image, name, &options);
}

/// The kept statement, guarded before its snapshot as [`palette_surface`] is.
fn spine_surface(mode: Mode, name: &str) {
    let (image, seen) = capture(mode, name, true);
    assert_eq!(seen.statement, None, "{name}: the statement was not kept");
    assert!(
        seen.unrecorded,
        "{name}: no spine row says it is not recorded"
    );
    assert_eq!(
        seen.outline_columns,
        vec![
            ("house_age".to_owned(), Some("DOUBLE".to_owned())),
            ("n".to_owned(), Some("BIGINT".to_owned())),
        ],
        "{name}: the Outline does not list the kept statement's columns with their types"
    );
    egui_kittest::image_snapshot(&image, name);
}

#[test]
fn typed_sql_palette_light_surface() {
    palette_surface(Mode::Light, "typed_sql_palette_light", 0);
}

#[test]
fn typed_sql_palette_dark_surface() {
    // The hosted macOS runner's paravirtual GPU rounds 2 pixels of this
    // surface differently from the reference Mac (hosted run 43995385670).
    palette_surface(Mode::Dark, "typed_sql_palette_dark", 2);
}

#[test]
fn typed_sql_spine_light_surface() {
    spine_surface(Mode::Light, "typed_sql_spine_light");
}

#[test]
fn typed_sql_spine_dark_surface() {
    spine_surface(Mode::Dark, "typed_sql_spine_dark");
}
