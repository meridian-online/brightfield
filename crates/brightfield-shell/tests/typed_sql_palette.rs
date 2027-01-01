//! **SQL typed on the chart palette's query line**: text that reads as a
//! statement turns the palette into the statement form, a card with no scrim
//! that stands where the palette stood, and the grid previews the statement's rows
//! once the text has rested.
//!
//! The window is handed the `brightfield-shell` binary cargo built for this
//! suite as its runner, so what arc makes of a statement is arc's own answer.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::support::harness::{collect_text, press, runner};
use brightfield_shell::data_grid::{use_own_preview_gate_on_this_thread, TYPED_NO_ROWS};
use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::compose_spec_in_mode;
use brightfield_shell::starts;
use brightfield_shell::startup::default_layout;
use brightfield_shell::typed_sql::REFUSAL_PAUSE;
use brightfield_shell::window::{Boot, MeridianApp};

/// A directory of this test's own. The window over it hands back a
/// [`Removed`] for it, so the directory lasts as long as that does, though the
/// `TempDir` itself is dropped at the end of the statement that made it.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bf-typed-sql-palette-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp directory for the fixture");
        Self(dir)
    }
}

/// Removes its directory when the test ends.
struct Removed(PathBuf);

impl Drop for Removed {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The filled rects of `shape`, with their fill.
fn collect_rects(shape: &egui::Shape, out: &mut Vec<(egui::Rect, egui::Color32)>) {
    match shape {
        egui::Shape::Rect(rect) => out.push((rect.rect, rect.fill)),
        egui::Shape::Vec(shapes) => {
            for shape in shapes {
                collect_rects(shape, out);
            }
        }
        _ => {}
    }
}

/// Each text `shape` paints with how opaque its most opaque glyph is.
fn collect_alphas(shape: &egui::Shape, out: &mut Vec<(String, u8)>) {
    match shape {
        egui::Shape::Text(text) => {
            let alpha = text
                .galley
                .rows
                .iter()
                .flat_map(|row| &row.row.visuals.mesh.vertices)
                .map(|v| match text.override_text_color {
                    Some(ink) => ink.a(),
                    None if v.color == egui::Color32::PLACEHOLDER => text.fallback_color.a(),
                    None => v.color.a(),
                })
                .max()
                .unwrap_or(0);
            out.push((text.galley.text().to_owned(), alpha));
        }
        egui::Shape::Vec(shapes) => {
            for shape in shapes {
                collect_alphas(shape, out);
            }
        }
        _ => {}
    }
}

/// A headless window.
struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
    texts: Vec<(egui::Pos2, String)>,
    rects: Vec<(egui::Rect, egui::Color32)>,
    alphas: Vec<(String, u8)>,
    /// The egui clock, a second on per frame, so a layer that fades in is
    /// drawn whole by the frame after it opens, as a person sees it.
    time: f64,
}

impl Window {
    /// The window's documents read their previews behind a gate of this
    /// test's own, so no test here waits behind another's reads.
    fn over(app: MeridianApp) -> Self {
        let mut win = Self {
            app,
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0)),
            texts: Vec::new(),
            rects: Vec::new(),
            alphas: Vec::new(),
            time: 0.0,
        };
        win.settle();
        win
    }

    /// A window over the housing file's bytes, written into `root`'s `data`
    /// folder, and what removes `root` once dropped.
    fn housing(root: &TempDir) -> (Self, Removed) {
        use_own_preview_gate_on_this_thread();
        let folder = root.0.join("data");
        std::fs::create_dir_all(&folder).expect("the data file's folder");
        let data = folder.join(starts::HOUSING_FILE);
        std::fs::write(&data, include_bytes!("data/california_housing.parquet"))
            .expect("the housing file writes");
        let boot = Boot::data_file(&data.to_string_lossy()).expect("the housing file opens");
        let history: &Path = &root.0.join("history");
        let app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
            .running_with(Some(runner()))
            .keeping_history(Some(brightfield_protocol::HistoryStore::At(
                history.to_path_buf(),
            )));
        (Self::over(app), Removed(root.0.clone()))
    }

    /// A window over a chart spec, booted as `surfaces.rs` boots one: no data
    /// file, so no Protocol to save.
    fn over_chart_spec(path: &str) -> Self {
        use_own_preview_gate_on_this_thread();
        let spec = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path);
        let composed =
            compose_spec_in_mode(spec.to_str().expect("utf-8 fixture path"), Mode::Light)
                .unwrap_or_else(|e| panic!("compose {}: {e}", spec.display()));
        Self::over(MeridianApp::headless_with_layout(
            Boot::charts(composed),
            default_layout(),
            Mode::Light,
        ))
    }

    fn run(&mut self, events: Vec<egui::Event>) {
        self.time += 1.0;
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        let mut texts = Vec::new();
        let mut rects = Vec::new();
        let mut alphas = Vec::new();
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut texts);
            collect_rects(&clipped.shape, &mut rects);
            collect_alphas(&clipped.shape, &mut alphas);
        }
        self.alphas = alphas;
        self.texts = texts;
        self.rects = rects;
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    /// How opaque the last frame painted `text`, where it painted it
    /// faintest: 255 is whole.
    fn text_alpha(&self, text: &str) -> u8 {
        self.alphas
            .iter()
            .filter(|(t, _)| t == text)
            .map(|(_, alpha)| *alpha)
            .min()
            .unwrap_or_else(|| panic!("the frame did not paint {text:?}"))
    }

    fn drew(&self, text: &str) -> bool {
        self.texts.iter().any(|(_, t)| t.contains(text))
    }

    fn key(&mut self, key: egui::Key) {
        self.run(vec![press(key, egui::Modifiers::NONE)]);
        self.settle();
    }

    /// Type `text` as a keyboard does: the text a keystroke makes.
    fn type_text(&mut self, text: &str) {
        self.run(vec![egui::Event::Text(text.to_owned())]);
        self.settle();
    }

    fn click(&mut self, at: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.run(vec![egui::Event::PointerMoved(at)]);
        self.run(vec![button(true), button(false)]);
        self.settle();
    }

    /// Select everything in the field that holds the keyboard, and erase it.
    fn erase_all(&mut self) {
        self.run(vec![press(egui::Key::A, egui::Modifiers::COMMAND)]);
        self.run(vec![press(egui::Key::Backspace, egui::Modifiers::NONE)]);
        self.settle();
    }

    /// Where egui drew the palette's card on the last frame.
    fn palette_rect(&self) -> egui::Rect {
        self.ctx
            .memory(|m| m.area_rect(egui::Id::new("bf-overlay-palette")))
            .expect("the palette drew its card")
    }

    /// Whether the statement form's card stands with its top left within a
    /// pixel of `at`, as wide as `width` within a pixel.
    fn card_stands_at(&self, at: egui::Pos2, width: f32) -> bool {
        let card = self.app.typed_card_rect().expect("the form drew its card");
        (card.min - at).length() <= 1.0 && (card.width() - width).abs() <= 1.0
    }

    /// Whether the last frame painted a rect over the whole screen in either
    /// theme's scrim ink: the backdrop a modal layer dims the page with.
    fn painted_a_scrim(&self) -> bool {
        let scrims = [false, true].map(|dark| {
            meridian_egui::theme::to_color32(meridian_design::semantic(dark).surfaces.scrim)
        });
        self.rects
            .iter()
            .any(|(rect, fill)| rect.contains_rect(self.screen) && scrims.contains(fill))
    }

    /// The text of each cell of `column` in the preview the grid holds.
    fn preview_cells(&self, column: &str) -> Vec<String> {
        let page = self
            .app
            .chart_doc()
            .grid_preview()
            .and_then(|p| p.page())
            .expect("the grid holds a preview page");
        let at = page
            .columns
            .iter()
            .position(|c| c.name == column)
            .unwrap_or_else(|| panic!("the preview has no column {column}"));
        page.rows
            .iter()
            .map(|row| row[at].full().to_owned())
            .collect()
    }
}

#[test]
fn a_statement_on_the_query_line_turns_the_palette_into_the_statement_form() {
    let (mut win, _f) = Window::housing(&TempDir::new("form"));
    win.key(egui::Key::Space);
    win.type_text("selection");
    assert_eq!(win.app.typed_statement(), None);
    assert!(win
        .app
        .open_palette_rows()
        .contains(&"clear-selection".to_string()));
    win.erase_all();
    win.type_text("  SELECT");
    assert_eq!(win.app.typed_statement(), Some("  SELECT"));
    assert_eq!(win.app.open_overlay(), Some("palette"));
    win.erase_all();
    win.type_text("clear");
    assert_eq!(win.app.typed_statement(), None);
}

#[test]
fn enter_adds_a_line_and_the_card_grows_down_to_the_foot_of_the_window() {
    let (mut win, _f) = Window::housing(&TempDir::new("lines"));
    win.key(egui::Key::Space);
    win.type_text("select *");
    let one = win.app.typed_card_rect().unwrap();
    win.key(egui::Key::Enter);
    win.type_text("from california_housing");
    assert_eq!(
        win.app.typed_statement(),
        Some("select *\nfrom california_housing")
    );
    let two = win.app.typed_card_rect().unwrap();
    assert!(two.height() > one.height());
    assert_eq!(two.min, one.min, "the card moved as it grew");
    for _ in 0..80 {
        win.key(egui::Key::Enter);
    }
    let tallest = win.app.typed_card_rect().unwrap();
    assert_eq!(tallest.min, one.min, "the card moved as it grew");
    assert!(win.screen.contains_rect(tallest));
    assert!(tallest.bottom() > win.screen.bottom() - 40.0);
}

#[test]
fn the_card_stands_where_the_palette_stood_with_no_scrim() {
    let (mut win, _f) = Window::housing(&TempDir::new("scrim"));
    win.key(egui::Key::Space);
    // The palette is a modal layer, so its frame paints the scrim: what tells
    // this check from one that could never see a scrim at all.
    assert!(win.painted_a_scrim(), "the palette dims the page");
    let palette = win.palette_rect();
    // The palette's own place moves as its rows narrow to the typed text;
    // the form stands where the palette opened.
    win.type_text("sel");
    win.type_text("ect * from california_housing");
    assert!(
        win.card_stands_at(palette.min, palette.width()),
        "the card {:?} moved from the palette's place {palette:?}",
        win.app.typed_card_rect()
    );
    assert!(
        !win.painted_a_scrim(),
        "a rect over the whole screen in the scrim ink was painted"
    );
}

#[test]
fn a_form_that_turns_back_into_the_search_and_into_a_form_again_stays_put() {
    let (mut win, _f) = Window::housing(&TempDir::new("stays"));
    win.key(egui::Key::Space);
    let palette = win.palette_rect();
    win.type_text("select");
    assert!(win.card_stands_at(palette.min, palette.width()));
    win.erase_all();
    win.type_text("clear");
    assert_eq!(win.app.typed_statement(), None);
    win.erase_all();
    win.type_text("select 1");
    assert!(win.card_stands_at(palette.min, palette.width()));
}

#[test]
fn the_grid_previews_the_statement_after_a_pause() {
    let (mut win, _f) = Window::housing(&TempDir::new("preview"));
    win.key(egui::Key::Space);
    win.type_text("select * from california_housing order by median_income desc");
    assert!(win.app.finish_typed_reads(Duration::from_secs(60)));
    win.settle();
    assert_eq!(win.preview_cells("median_income")[0], "15.0001");
    assert_eq!(win.app.typed_said().as_deref(), Some("a SQL step"));
    assert!(win.drew("Grid \u{b7} california_housing_sql"));
}

#[test]
fn a_filter_of_the_loaded_table_says_how_many_rows_it_keeps() {
    let (mut win, _f) = Window::housing(&TempDir::new("filter"));
    win.key(egui::Key::Space);
    win.type_text("select * from california_housing where house_age > 28");
    assert!(win.app.finish_typed_reads(Duration::from_secs(60)));
    win.settle();
    assert_eq!(
        win.app.typed_said().as_deref(),
        Some("filter-rows on california_housing \u{b7} 8,831 rows")
    );
}

#[test]
fn the_filter_row_names_the_loaded_table_as_it_loaded() {
    let (mut win, _f) = Window::housing(&TempDir::new("spelling"));
    win.key(egui::Key::Space);
    win.type_text("select * from California_Housing where house_age > 28");
    assert!(win.app.finish_typed_reads(Duration::from_secs(60)));
    win.settle();
    assert_eq!(
        win.app.typed_said().as_deref(),
        Some("filter-rows on california_housing \u{b7} 8,831 rows")
    );
}

#[test]
fn a_click_on_the_grid_beside_the_card_leaves_the_keys_with_the_statement() {
    let (mut win, _f) = Window::housing(&TempDir::new("click"));
    win.key(egui::Key::Space);
    win.type_text("select *");
    let grid = win.app.canvas_panes().pane("grid").unwrap().rect;
    win.click(grid.center());
    win.type_text(" from california_housing");
    assert_eq!(
        win.app.typed_statement(),
        Some("select * from california_housing")
    );
}

#[test]
fn a_refused_statement_keeps_the_last_rows_and_shows_duckdbs_reason() {
    let (mut win, _f) = Window::housing(&TempDir::new("refused"));
    win.key(egui::Key::Space);
    win.type_text("select * from california_housing order by median_income desc");
    win.app.finish_typed_reads(Duration::from_secs(60));
    win.settle();
    win.type_text(" nonsense nonsense");
    win.app.finish_typed_reads(Duration::from_secs(60));
    win.settle();
    assert_eq!(win.preview_cells("median_income")[0], "15.0001");
    assert!(
        win.app.typed_said().unwrap().contains("rror"),
        "DuckDB's words are shown"
    );
}

/// An edit stops the read under way even when it returns to text already
/// answered, so the held read of the text in between never lands and the grid
/// keeps previewing the text on the line.
#[test]
fn an_edit_back_to_answered_text_stops_the_read_in_between() {
    let (mut win, _f) = Window::housing(&TempDir::new("back"));
    win.key(egui::Key::Space);
    win.type_text("select * from california_housing order by median_income desc");
    assert!(win.app.finish_typed_reads(Duration::from_secs(60)));
    win.settle();
    assert_eq!(win.preview_cells("median_income")[0], "15.0001");
    win.app.chart_doc().hold_preview_reads(true);
    for _ in 0.." desc".len() {
        win.key(egui::Key::Backspace);
    }
    assert_eq!(
        win.app.typed_statement(),
        Some("select * from california_housing order by median_income")
    );
    let before = win.app.typed_reads_superseded().unwrap();
    win.app.finish_typed_reads(Duration::from_millis(100));
    win.type_text(" desc");
    assert_eq!(
        win.app.typed_reads_superseded(),
        Some(before + 1),
        "going back to the answered text stops the read in between"
    );
    win.app.chart_doc().hold_preview_reads(false);
    std::thread::sleep(Duration::from_secs(2));
    win.settle();
    assert_eq!(win.preview_cells("median_income")[0], "15.0001");
    assert_eq!(win.app.typed_said().as_deref(), Some("a SQL step"));
}

/// Half-typed text is refused as soon as it is read, and the row under it says
/// why only once the text has rested, so the reasons do not flicker between
/// keys.
#[test]
fn a_refusal_waits_for_the_text_to_rest_before_the_row_says_it() {
    let (mut win, _f) = Window::housing(&TempDir::new("refusal-rests"));
    win.app.set_typed_pause(Duration::ZERO);
    win.key(egui::Key::Space);
    let typed = Instant::now();
    win.type_text("select * from california_housing where");
    let until = typed + Duration::from_secs(60);
    while win.app.typed_said().is_none() {
        assert!(Instant::now() < until, "the row never said why");
        std::thread::sleep(Duration::from_millis(5));
        win.settle();
    }
    assert!(typed.elapsed() >= REFUSAL_PAUSE, "{:?}", typed.elapsed());
    let said = win.app.typed_said().expect("the row says why");
    assert!(said.contains("syntax error"), "{said}");
}

#[test]
fn esc_while_a_read_is_in_flight_drops_its_answer() {
    let (mut win, _f) = Window::housing(&TempDir::new("esc"));
    win.app.chart_doc().hold_preview_reads(true);
    win.key(egui::Key::Space);
    win.type_text("select * from california_housing order by house_age");
    win.app.finish_typed_reads(Duration::from_millis(100));
    win.key(egui::Key::Escape);
    win.app.chart_doc().hold_preview_reads(false);
    std::thread::sleep(Duration::from_secs(2));
    win.settle();
    assert_eq!(win.app.open_overlay(), None);
    assert!(win.app.chart_doc().grid_preview().is_none());
    assert!(!win.app.carries_unsaved_mark());
}

#[test]
fn a_window_without_a_data_file_reads_select_as_a_search() {
    let mut win = Window::over_chart_spec("examples/dashboard.yaml");
    win.key(egui::Key::Space);
    win.type_text("select");
    assert_eq!(win.app.typed_statement(), None);
}

#[test]
fn the_typed_grid_title_stays_clear_of_the_next_control_in_a_narrow_window() {
    let (mut win, _f) = Window::housing(&TempDir::new("narrow-title"));
    // Switch from the calm Grid opening to the dashboard split view with the
    // inspector rail collapsed so the grid pane sits beside the chart.
    win.app.open_queue().ask_verb("show-chart");
    win.app.open_queue().ask_verb("split-canvas");
    if !win
        .app
        .rail_is_collapsed(brightfield_workbench::arrangement::INSPECTOR_RAIL)
    {
        win.app.open_queue().ask_verb("toggle-inspector-rail");
    }
    win.settle();
    win.key(egui::Key::Space);
    win.type_text("select * from california_housing order by median_income desc");
    assert!(win.app.finish_typed_reads(Duration::from_secs(60)));
    win.settle();
    let mut neighbours = 0;
    for width in [1000.0, 900.0, 800.0, 700.0, 640.0, 600.0] {
        win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 900.0));
        win.settle();
        let raw = egui::RawInput {
            screen_rect: Some(win.screen),
            time: Some(win.time + 1.0),
            ..Default::default()
        };
        let out = win.ctx.run_ui(raw, |ui| win.app.draw(ui));
        let texts = brightfield_shell::text_ink::flattened_text(&out.shapes);
        let header = win
            .app
            .canvas_panes()
            .pane("grid")
            .expect("the grid pane is drawn beside the chart")
            .header;
        let title = texts
            .iter()
            .find(|t| t.text.starts_with("Grid \u{b7}") && header.intersects(t.ink))
            .unwrap_or_else(|| panic!("width={width}: the grid pane's title was not drawn"));
        assert!(
            title.ink.right() <= header.right(),
            "width={width}: the title {:?} at {:?} runs out of its header {header:?}",
            title.text,
            title.ink
        );
        // The next thing the header draws after the title, the count of the
        // columns on screen at its trailing end, starts where the title has
        // stopped, or is left out where there is no room for both.
        let next: Vec<_> = texts
            .iter()
            .filter(|t| {
                header.intersects(t.ink)
                    && t.ink.left() > title.ink.left()
                    && !t.text.starts_with("Grid \u{b7}")
            })
            .collect();
        for other in &next {
            assert!(
                title.ink.right() < other.ink.left(),
                "width={width}: the title {:?} at {:?} runs under {:?} at {:?}",
                title.text,
                title.ink,
                other.text,
                other.ink
            );
        }
        neighbours += next.len();
    }
    assert!(
        neighbours > 0,
        "the header drew nothing after the title at any width, so the title met nothing"
    );
}

/// Whether the grid draws the step preview's rows faded.
fn faded(win: &Window) -> bool {
    win.app
        .chart_doc()
        .grid_preview()
        .expect("the grid holds a preview")
        .is_faded()
}

/// **A refusal fades the last good rows**, and they stay faded while more
/// refused text is typed and read, rather than flicker at each pause. A return
/// to the rows' own statement draws them whole.
#[test]
fn a_refused_statement_fades_the_last_rows_until_the_line_returns_to_theirs() {
    let (mut win, _f) = Window::housing(&TempDir::new("fade"));
    win.key(egui::Key::Space);
    win.type_text("select * from california_housing order by median_income desc");
    assert!(win.app.finish_typed_reads(Duration::from_secs(60)));
    win.settle();
    assert!(!faded(&win), "the statement's own rows are drawn whole");
    let whole = win.text_alpha("house_age");

    win.app.chart_doc().hold_preview_reads(true);
    win.type_text(" x");
    assert!(!faded(&win), "an edit not yet refused fades nothing");
    win.app.chart_doc().hold_preview_reads(false);
    assert!(win.app.finish_typed_reads(Duration::from_secs(60)));
    win.settle();
    assert!(faded(&win), "said {:?}", win.app.typed_said());
    assert!(
        win.text_alpha("house_age") < whole,
        "the column's name is no fainter than it was"
    );

    win.app.chart_doc().hold_preview_reads(true);
    win.type_text(" y");
    assert!(faded(&win), "an edit of refused text leaves the rows faded");
    win.app.chart_doc().hold_preview_reads(false);
    assert!(win.app.finish_typed_reads(Duration::from_secs(60)));
    win.settle();
    assert!(faded(&win));

    for _ in 0.." x y".len() {
        win.key(egui::Key::Backspace);
    }
    assert!(!faded(&win), "back at the statement the rows are of");
    assert_eq!(win.text_alpha("house_age"), whole);
}

/// The rows a typed filter keeps, which the loaded table's own grid previews,
/// fade as a step's preview does while the statement as it stands is refused,
/// and are whole again once it reads.
#[test]
fn a_refused_statement_fades_the_rows_of_the_last_typed_filter() {
    let (mut win, _f) = Window::housing(&TempDir::new("fade-filter"));
    win.key(egui::Key::Space);
    win.type_text("select * from california_housing where house_age > 28");
    assert!(win.app.finish_typed_reads(Duration::from_secs(60)));
    win.settle();
    assert!(!win.app.chart_doc().typed_where_faded());
    let whole = win.text_alpha("house_age");
    win.type_text(" and");
    assert!(win.app.finish_typed_reads(Duration::from_secs(60)));
    win.settle();
    assert!(win.app.chart_doc().typed_where_faded());
    assert!(
        win.text_alpha("house_age") < whole,
        "the column's name is no fainter than it was"
    );
    assert_eq!(
        win.app.chart_doc().grid_drawn().unwrap().rows,
        8_831,
        "the last good rows stay"
    );
    win.type_text(" house_age > 50");
    assert!(win.app.finish_typed_reads(Duration::from_secs(60)));
    win.settle();
    assert!(!win.app.chart_doc().typed_where_faded());
    assert_eq!(win.text_alpha("house_age"), whole);
}

/// Text that is no longer a statement is a search, and the grid gives up the
/// rows, faded or not.
#[test]
fn text_that_stops_being_a_statement_gives_the_grid_its_own_rows_back() {
    let (mut win, _f) = Window::housing(&TempDir::new("not-a-query"));
    win.key(egui::Key::Space);
    win.type_text("select house_age from california_housing limit 1");
    assert!(win.app.finish_typed_reads(Duration::from_secs(60)));
    win.type_text(" x y");
    assert!(win.app.finish_typed_reads(Duration::from_secs(60)));
    win.settle();
    assert!(faded(&win));
    win.erase_all();
    assert_eq!(win.app.typed_statement(), None);
    assert!(win.app.chart_doc().grid_preview().is_none());
}

/// A statement that returns nothing says so under the grid's header and clear
/// of the form, for a step's preview and for a filter of the loaded table.
#[test]
fn a_statement_that_returns_no_rows_says_so() {
    for statement in [
        "select house_age, count(*) as n from california_housing \
         where house_age > 9000 group by house_age",
        "select * from california_housing where house_age > 9000",
    ] {
        let (mut win, _f) = Window::housing(&TempDir::new("no-rows"));
        win.key(egui::Key::Space);
        win.type_text(statement);
        assert!(win.app.finish_typed_reads(Duration::from_secs(60)));
        win.settle();
        let said: Vec<egui::Pos2> = win
            .texts
            .iter()
            .filter(|(_, t)| t == TYPED_NO_ROWS)
            .map(|(at, _)| *at)
            .collect();
        assert_eq!(said.len(), 1, "{statement}: {said:?}");
        let grid = win.app.canvas_panes().pane("grid").unwrap().rect;
        let card = win.app.typed_card_rect().unwrap();
        assert!(grid.contains(said[0]), "{statement}: {said:?} in {grid:?}");
        assert!(
            !card.contains(said[0]),
            "{statement}: {said:?} is under the form at {card:?}"
        );
        assert!(!win.drew("0 rows match the grid's condition."));
    }
}

/// Beside a chart the grid starts under the form, which grows down over the
/// grid's header as lines are added: the message then stands below the form.
#[test]
fn the_no_rows_message_stands_below_a_form_that_would_cover_it() {
    let (mut win, _f) = Window::housing(&TempDir::new("no-rows-split"));
    win.app.open_queue().ask_verb("show-chart");
    win.app.open_queue().ask_verb("split-canvas");
    win.settle();
    win.key(egui::Key::Space);
    for line in [
        "select",
        "house_age,",
        "count(*) as n",
        "from california_housing",
        "where house_age > 9000",
        "group by",
        "house_age",
        "order by",
        "house_age",
    ] {
        win.type_text(line);
        win.key(egui::Key::Enter);
    }
    assert!(win.app.finish_typed_reads(Duration::from_secs(60)));
    win.settle();
    let raw = egui::RawInput {
        screen_rect: Some(win.screen),
        time: Some(win.time + 1.0),
        ..Default::default()
    };
    let out = win.ctx.run_ui(raw, |ui| win.app.draw(ui));
    let said = brightfield_shell::text_ink::flattened_text(&out.shapes)
        .into_iter()
        .find(|t| t.text == TYPED_NO_ROWS)
        .expect("the grid says there are no rows");
    let grid = win.app.canvas_panes().pane("grid").unwrap().rect;
    let card = win.app.typed_card_rect().unwrap();
    assert!(
        said.ink.x_range().intersects(card.x_range()),
        "the form {card:?} does not stand over the grid's leading edge {:?}, so \
         this asks nothing",
        said.ink
    );
    assert!(!said.ink.intersects(card), "{:?} under {card:?}", said.ink);
    assert!(grid.contains_rect(said.ink), "{:?} in {grid:?}", said.ink);
}
