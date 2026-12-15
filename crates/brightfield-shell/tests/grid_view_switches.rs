//! **The spine's grid view carries the same header switches as the
//! dashboard's grid pane.**
//!
//! For both the opening table and a ran step's table, the grid view's header
//! draws `rows · list · charts` in both `Rows` and `List`/`Charts`, and
//! `auto · linear · log · symlog` in `List`/`Charts`. Clicking the painted words
//! switches layout and scale without writing anything to the Protocol folder or
//! colliding with breadcrumbs, activity controls, state notes, size notes, or
//! the `N of M columns` readout.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::support::harness::{button, runner};
use brightfield_engine::RowsView;
use brightfield_protocol::layout::Flow;
use brightfield_render::channel::Channel;
use brightfield_render::scale::Scale;
use brightfield_shell::app::{GridLayout, GridScale};
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::{NodeView, SpineRole};
use brightfield_shell::spine::SpineState;
use brightfield_shell::starts;
use brightfield_shell::startup::default_layout;
use brightfield_shell::text_ink;
use brightfield_shell::window::{Boot, MeridianApp};

const FILTER_STEP: &str = "california_housing_filtered_by_house_age";
const FILTER_CONDITION: &str = "house_age > 28";
const SORT_STEP: &str = "california_housing_sorted_by_median_income";
const SORT_ORDER: &str = "median_income DESC";
const PATIENCE: Duration = Duration::from_secs(180);

const DEFAULT_SCREEN: egui::Rect = egui::Rect {
    min: egui::Pos2::ZERO,
    max: egui::pos2(1440.0, 900.0),
};

const LAYOUT_WORDS: [&str; 3] = ["rows", "list", "charts"];
const SCALE_WORDS: [&str; 4] = ["auto", "linear", "log", "symlog"];

fn hermetic_home() {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-grid-switches-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols"] {
            std::fs::create_dir_all(root.join(sub)).expect("a scratch folder");
        }
        std::env::set_var(
            brightfield_shell::startup::CONFIG_DIR_VAR,
            root.join("config"),
        );
        std::env::set_var(
            brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR,
            root.join("protocols"),
        );
        std::env::set_var("ARCFORM_HISTORY_DIR", root.join("history"));
        std::env::set_var("ARCFORM_DB_DIR", root.join("db"));
        root
    });
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bf-grid-view-switches-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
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

fn collect_text(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
    match shape {
        egui::Shape::Text(text) => out.push((
            text.galley.text().to_owned(),
            egui::Rect::from_min_size(text.pos, text.galley.size()),
        )),
        egui::Shape::Vec(shapes) => {
            for shape in shapes {
                collect_text(shape, out);
            }
        }
        _ => {}
    }
}

struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
    texts: Vec<(String, egui::Rect)>,
}

impl Window {
    fn over(boot: Boot) -> Self {
        hermetic_home();
        let mut win = Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
                .running_with(Some(runner())),
            ctx: egui::Context::default(),
            screen: DEFAULT_SCREEN,
            texts: Vec::new(),
        };
        win.settle();
        win
    }

    fn run(&mut self, events: Vec<Vec<egui::Event>>) {
        for frame in events {
            let raw = egui::RawInput {
                screen_rect: Some(self.screen),
                events: frame,
                ..Default::default()
            };
            let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
            let mut texts = Vec::new();
            for clipped in &out.shapes {
                collect_text(&clipped.shape, &mut texts);
            }
            self.texts = texts;
        }
    }

    fn settle(&mut self) {
        self.run(vec![Vec::new(), Vec::new(), Vec::new()]);
    }

    fn collision_report(&mut self, what: &str) -> Option<String> {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            ..Default::default()
        };
        let ctx = self.ctx.clone();
        let mut report = None;
        let _ = self.ctx.run_ui(raw, |ui| {
            self.app.draw(ui);
            report = text_ink::collision_report(&ctx, what);
        });
        report
    }

    fn header_collisions(&mut self) -> Vec<String> {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            ..Default::default()
        };
        let ctx = self.ctx.clone();
        let mut drawn = Vec::new();
        let _ = self.ctx.run_ui(raw, |ui| {
            self.app.draw(ui);
            drawn = text_ink::frame_text(&ctx);
        });
        let header = self.grid_header().expand(1.0);
        text_ink::collisions(&drawn)
            .into_iter()
            .filter(|c| header.intersects(c.overlap))
            .map(|c| c.to_string())
            .collect()
    }

    fn click_at(&mut self, at: egui::Pos2) {
        self.run(vec![
            vec![egui::Event::PointerMoved(at)],
            vec![egui::Event::PointerMoved(at), button(at, true)],
            vec![egui::Event::PointerMoved(at), button(at, false)],
        ]);
        self.settle();
    }

    fn run_to_completion(&mut self) {
        assert!(self.app.run_protocol(&self.ctx), "the run did not start");
        let deadline = Instant::now() + PATIENCE;
        while self.app.run_outstanding() {
            assert!(Instant::now() < deadline, "the run did not land");
            self.run(vec![Vec::new()]);
            std::thread::sleep(Duration::from_millis(5));
        }
        self.settle();
    }

    fn click_grid_under(&mut self, node: &str) {
        let rows = self.app.spine_rows().to_vec();
        let at = rows
            .iter()
            .position(|row| row.role == SpineRole::Asset && row.label == node)
            .unwrap_or_else(|| {
                let drawn: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
                panic!("the rail drew no asset row labelled {node:?}: {drawn:?}")
            });
        let grid = rows
            .get(at + 1)
            .filter(|row| row.role == SpineRole::View && row.label == "grid")
            .unwrap_or_else(|| panic!("no grid row stands under {node:?}"));
        self.click_at(grid.rect.center());
        let deadline = Instant::now() + Duration::from_secs(60);
        while self
            .app
            .chart_doc()
            .grid_preview()
            .is_some_and(|p| p.is_reading())
        {
            assert!(Instant::now() < deadline, "the preview never arrived");
            std::thread::sleep(Duration::from_millis(5));
            self.run(vec![Vec::new()]);
        }
        self.settle();
    }

    fn grid_header(&self) -> egui::Rect {
        self.app
            .canvas_panes()
            .pane("grid")
            .expect("the grid view drew a grid pane")
            .header
    }

    fn header_texts(&self) -> Vec<(String, egui::Rect)> {
        let header = self.grid_header().expand(1.0);
        self.texts
            .iter()
            .filter(|(_, rect)| header.contains_rect(*rect))
            .cloned()
            .collect()
    }

    fn header_word_rect(&self, word: &str) -> egui::Rect {
        let in_header = self.header_texts();
        let matches: Vec<egui::Rect> = in_header
            .iter()
            .filter(|(text, _)| text == word)
            .map(|(_, rect)| *rect)
            .collect();
        assert_eq!(
            matches.len(),
            1,
            "expected {word:?} once in grid view header {:?}; found {in_header:?}",
            self.grid_header()
        );
        matches[0]
    }

    fn click_header_word(&mut self, word: &str) {
        let rect = self.header_word_rect(word);
        self.click_at(rect.center());
    }

    fn x_scale_of(&self, column: &str) -> Scale {
        let doc = self.app.chart_doc();
        let idx = doc
            .tile_columns()
            .iter()
            .position(|c| c.column == column)
            .unwrap_or_else(|| panic!("missing tile column {column:?}"));
        doc.composed.plots[idx]
            .scales
            .get(Channel::X)
            .unwrap_or_else(|| panic!("missing x scale for {column:?}"))
            .clone()
    }
}

fn saved_housing_folder(root: &TempDir, condition: Option<&str>, order: Option<&str>) -> PathBuf {
    hermetic_home();
    let folder = root.0.join("data");
    std::fs::create_dir_all(&folder).expect("the data file's folder");
    let data = folder.join(starts::HOUSING_FILE);
    std::fs::write(&data, include_bytes!("data/california_housing.parquet"))
        .expect("the housing file writes");
    let boot = Boot::data_file(&data.to_string_lossy()).expect("the housing file opens");
    let mut win = Window::over(boot);
    win.app.chart_doc_mut().apply_grid_view(RowsView {
        condition: condition.map(str::to_owned),
        order: order.map(str::to_owned),
    });
    win.settle();
    win.app
        .save_protocol(&win.ctx)
        .expect("the window has a Protocol to save")
        .expect("the Save records");
    folder
}

fn reopen(folder: &Path) -> Window {
    hermetic_home();
    let manifest = folder.join("arcform.yaml").to_string_lossy().into_owned();
    let boot = Boot::open(&manifest, Flow::Vertical, None).expect("the folder opens");
    Window::over(boot)
}

fn files_under(root: &Path) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.insert(path);
            }
        }
    }
    out
}

fn assert_layout_words_present(win: &Window, context: &str) {
    let in_header = win.header_texts();
    for word in LAYOUT_WORDS {
        assert_eq!(
            in_header.iter().filter(|(t, _)| t == word).count(),
            1,
            "{context}: expected layout switch word {word:?} once in header; got {in_header:?}"
        );
    }
}

fn assert_scale_words_absent(win: &Window, context: &str) {
    let in_header = win.header_texts();
    for word in SCALE_WORDS {
        assert_eq!(
            in_header.iter().filter(|(t, _)| t == word).count(),
            0,
            "{context}: unexpected scale word {word:?} in rows header; got {in_header:?}"
        );
    }
    assert!(
        win.app.chart_doc().grid_scale_switch.is_none(),
        "{context}: rows layout kept a grid_scale_switch record"
    );
}

fn assert_scale_words_present_and_ordered(win: &Window, context: &str) {
    let in_header = win.header_texts();
    for word in SCALE_WORDS {
        assert_eq!(
            in_header.iter().filter(|(t, _)| t == word).count(),
            1,
            "{context}: expected scale switch word {word:?} once in header; got {in_header:?}"
        );
    }
    let scale_right = SCALE_WORDS
        .iter()
        .map(|w| win.header_word_rect(w).right())
        .reduce(f32::max)
        .expect("scale words");
    let layout_left = LAYOUT_WORDS
        .iter()
        .map(|w| win.header_word_rect(w).left())
        .reduce(f32::min)
        .expect("layout words");
    let layout_right = LAYOUT_WORDS
        .iter()
        .map(|w| win.header_word_rect(w).right())
        .reduce(f32::max)
        .expect("layout words");
    assert!(
        scale_right < layout_left,
        "{context}: scale switch ({scale_right}) overlaps layout switch ({layout_left})"
    );
    let pane_header = win.app.pane_header().expect("pane header drawn");
    if let Some(leading_end) = pane_header.leading_end() {
        let scale_left = SCALE_WORDS
            .iter()
            .map(|w| win.header_word_rect(w).left())
            .reduce(f32::min)
            .expect("scale words");
        assert!(
            leading_end < scale_left,
            "{context}: leading header ({leading_end}) touches scale switch ({scale_left})"
        );
    }
    if let Some(size_note) = pane_header.size_note {
        assert!(
            layout_right < size_note.left(),
            "{context}: layout switch ({layout_right}) touches size note ({:?})",
            size_note
        );
    }
}

fn assert_no_collisions(win: &mut Window, context: &str) {
    assert_eq!(
        win.collision_report(context),
        None,
        "{context}: overlapping text in frame"
    );
}

fn exercise_grid_switches_for(win: &mut Window, node: &str) {
    win.click_grid_under(node);
    assert_eq!(
        win.app.canvas_holds().view(),
        Some(NodeView::Grid),
        "{node}: clicking grid did not put NodeView::Grid on canvas"
    );
    assert!(
        win.app.chart_doc().grid_preview().is_none(),
        "{node}: expected held table rather than preview"
    );

    // Rows mode: layout switch (`rows · list · charts`) is drawn; scale switch is absent.
    assert_eq!(win.app.drawn_grid_layout(), GridLayout::Rows);
    assert_layout_words_present(win, &format!("{node} rows"));
    assert_scale_words_absent(win, &format!("{node} rows"));
    if let Some(size_note) = win.app.pane_header().and_then(|h| h.size_note) {
        let layout_right = LAYOUT_WORDS
            .iter()
            .map(|w| win.header_word_rect(w).right())
            .reduce(f32::max)
            .expect("layout words");
        assert!(
            layout_right < size_note.left(),
            "{node} rows: layout switch ({layout_right}) touches size_note ({size_note:?})"
        );
    }
    assert_no_collisions(win, &format!("{node} rows"));

    // Click "list" in the header -> switches to List, draws both layout and scale switches.
    win.click_header_word("list");
    assert_eq!(win.app.grid_layout(), GridLayout::List);
    assert_eq!(win.app.drawn_grid_layout(), GridLayout::List);
    assert_layout_words_present(win, &format!("{node} list"));
    assert_scale_words_present_and_ordered(win, &format!("{node} list"));
    assert_no_collisions(win, &format!("{node} list"));

    // Verify scale words work in List mode as well.
    for (word, expected_scale) in [
        ("log", GridScale::Log),
        ("symlog", GridScale::Symlog),
        ("linear", GridScale::Linear),
        ("auto", GridScale::Auto),
    ] {
        win.click_header_word(word);
        assert_eq!(
            win.app.grid_scale(),
            expected_scale,
            "{node} list: clicking {word:?} did not switch grid_scale"
        );
        match expected_scale {
            GridScale::Log => assert!(matches!(win.x_scale_of("median_income"), Scale::Log { .. })),
            GridScale::Symlog => {
                assert!(matches!(
                    win.x_scale_of("median_income"),
                    Scale::Symlog { .. }
                ));
            }
            GridScale::Linear => {
                assert!(matches!(
                    win.x_scale_of("median_income"),
                    Scale::Linear { .. }
                ));
            }
            GridScale::Auto => {}
        }
        assert_no_collisions(win, &format!("{node} list scale={word}"));
    }

    // Click "charts" in the header -> switches to Charts, keeps both switches.
    win.click_header_word("charts");
    assert_eq!(win.app.grid_layout(), GridLayout::Charts);
    assert_eq!(win.app.drawn_grid_layout(), GridLayout::Charts);
    assert!(
        !win.app.chart_doc().transposed_rows.is_empty(),
        "{node} charts: transposed rows were not drawn"
    );
    assert_layout_words_present(win, &format!("{node} charts"));
    assert_scale_words_present_and_ordered(win, &format!("{node} charts"));
    assert_no_collisions(win, &format!("{node} charts"));

    for (word, expected_scale) in [
        ("linear", GridScale::Linear),
        ("log", GridScale::Log),
        ("symlog", GridScale::Symlog),
        ("auto", GridScale::Auto),
    ] {
        win.click_header_word(word);
        assert_eq!(
            win.app.grid_scale(),
            expected_scale,
            "{node} charts: clicking {word:?} did not switch grid_scale"
        );
        match expected_scale {
            GridScale::Linear => {
                assert!(matches!(
                    win.x_scale_of("median_income"),
                    Scale::Linear { .. }
                ));
            }
            GridScale::Log => assert!(matches!(win.x_scale_of("median_income"), Scale::Log { .. })),
            GridScale::Symlog => {
                assert!(matches!(
                    win.x_scale_of("median_income"),
                    Scale::Symlog { .. }
                ));
            }
            GridScale::Auto => {}
        }
        assert_no_collisions(win, &format!("{node} charts scale={word}"));
    }

    // Click "rows" in the header -> returns to Rows, hides scale switch.
    win.click_header_word("rows");
    assert_eq!(win.app.grid_layout(), GridLayout::Rows);
    assert_eq!(win.app.drawn_grid_layout(), GridLayout::Rows);
    assert_layout_words_present(win, &format!("{node} back to rows"));
    assert_scale_words_absent(win, &format!("{node} back to rows"));
    assert_no_collisions(win, &format!("{node} back to rows"));
}

#[test]
fn the_grid_view_header_offers_the_same_switches_as_the_dashboards_grid() {
    let root = TempDir::new("both-tables");
    let folder = saved_housing_folder(&root, Some(FILTER_CONDITION), None);
    let mut win = reopen(&folder);
    win.run_to_completion();

    let opening_table = "california_housing";
    let before_files = files_under(&folder);

    exercise_grid_switches_for(&mut win, opening_table);
    exercise_grid_switches_for(&mut win, FILTER_STEP);

    assert!(
        !win.app.carries_unsaved_mark(),
        "toggling view switches dirtied the document"
    );
    assert_eq!(
        files_under(&folder),
        before_files,
        "toggling view switches wrote files into the Protocol folder"
    );
}

#[test]
fn the_grid_view_header_switches_stay_clear_of_crumbs_and_notes_when_narrow_or_stale() {
    let root = TempDir::new("narrow-stale");
    let folder = saved_housing_folder(&root, Some(FILTER_CONDITION), Some(SORT_ORDER));
    let mut win = reopen(&folder);
    win.run_to_completion();

    // Edit the upstream filter step so the downstream sort step is stale while its table remains.
    let filter_model = std::fs::read_dir(folder.join("models"))
        .expect("models directory")
        .flatten()
        .map(|e| e.path())
        .find(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains(FILTER_CONDITION)))
        .expect("filter step model file");
    let old_sql = std::fs::read_to_string(&filter_model).expect("filter model reads");
    std::fs::write(
        &filter_model,
        old_sql.replace(FILTER_CONDITION, "house_age > 35"),
    )
    .expect("upstream edit writes");

    let mut win = reopen(&folder);
    let spine_step = win
        .app
        .protocol_model()
        .spine()
        .into_iter()
        .find(|row| row.role == SpineRole::Step && row.label == SORT_STEP)
        .expect("spine row for sort step");
    assert_eq!(spine_step.state, Some(SpineState::Stale));

    win.click_grid_under(SORT_STEP);

    // At 1440px, stale state words and switches both appear without collision.
    assert!(
        win.header_texts().iter().any(|(t, _)| t.contains("stale")),
        "stale state note missing in rows header: {:?}",
        win.header_texts()
    );
    assert_layout_words_present(&win, "stale rows 1440");
    assert_no_collisions(&mut win, "stale rows 1440");

    // Across narrower widths in Rows, List, and Charts, no header text ever collides.
    for layout in [GridLayout::Rows, GridLayout::List, GridLayout::Charts] {
        win.app.set_grid_layout(layout);
        for width in [1440.0, 1280.0, 1000.0, 800.0, 620.0] {
            win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 900.0));
            win.settle();
            let header_hits = win.header_collisions();
            assert!(
                header_hits.is_empty(),
                "stale {layout:?} width={width}: header text overlaps: {header_hits:?}"
            );
            if width >= 800.0 {
                assert_no_collisions(&mut win, &format!("stale {layout:?} width={width}"));
            }
        }
    }
}

#[test]
fn the_split_dashboards_grid_reserves_header_room_for_its_layout_switch_at_narrow_widths() {
    use brightfield_workbench::arrangement::NAVIGATOR_RAIL;

    let root = TempDir::new("split-narrow");
    let folder = root.0.join("data");
    std::fs::create_dir_all(&folder).expect("the data file's folder");
    let data = folder.join("california_housing_narrow_split_fixture.csv");
    std::fs::write(&data, include_bytes!("data/california_housing_sample.csv"))
        .expect("the sample housing file writes");

    let boot = Boot::data_file(&data.to_string_lossy()).expect("the housing file opens");
    let mut win = Window::over(boot);
    // Switch from the calm Grid opening to the split dashboard with the
    // navigator rail open and the inspector rail collapsed.
    win.app.open_queue().ask_verb("show-chart");
    if win.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
        win.app.open_queue().ask_verb("cycle-spine-width");
    }
    if !win
        .app
        .rail_is_collapsed(brightfield_workbench::arrangement::INSPECTOR_RAIL)
    {
        win.app.open_queue().ask_verb("toggle-inspector-rail");
    }
    win.settle();
    assert!(
        win.app.split_is_open(),
        "data file switches to split dashboard"
    );
    assert_eq!(win.app.drawn_grid_layout(), GridLayout::Rows);

    // At 1200x900 with the navigator rail open, the split grid pane is ~460-480pt wide;
    // with a long node crumb and the activity switcher, the layout switch must
    // still fit without overlapping header text.
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 900.0));
    win.settle();
    let grid_pane = win
        .app
        .canvas_panes()
        .pane("grid")
        .expect("split dashboard drew a grid pane");
    assert!(
        (400.0..=620.0).contains(&grid_pane.rect.width()),
        "expected a ~460-560pt split grid pane at 1200px, got {}",
        grid_pane.rect.width()
    );
    assert!(
        win.app.chart_doc().grid_layout_switch.is_some(),
        "split grid pane at 1200px dropped grid_layout_switch: header={:?}",
        win.header_texts()
    );
    assert_layout_words_present(&win, "split narrow 1200");
    assert!(
        win.header_collisions().is_empty(),
        "split narrow 1200 header collisions: {:?}",
        win.header_collisions()
    );
    assert_no_collisions(&mut win, "split narrow 1200");

    // Also test a 1000x900 window with the navigator rail collapsed (~470pt split grid pane).
    let collapse = win
        .app
        .rail_collapse_rect(NAVIGATOR_RAIL)
        .expect("navigator collapse control");
    win.click_at(collapse.center());
    assert!(
        win.app.rail_is_collapsed(NAVIGATOR_RAIL),
        "navigator rail did not collapse"
    );
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 900.0));
    win.settle();
    let narrow_grid = win
        .app
        .canvas_panes()
        .pane("grid")
        .expect("1000px split drew a grid pane");
    assert!(
        (400.0..=600.0).contains(&narrow_grid.rect.width()),
        "expected ~470pt split grid pane at 1000px, got {}",
        narrow_grid.rect.width()
    );
    assert!(
        win.app.chart_doc().grid_layout_switch.is_some(),
        "1000px split grid pane dropped grid_layout_switch: header={:?}",
        win.header_texts()
    );
    assert_layout_words_present(&win, "split narrow 1000");
    assert!(
        win.header_collisions().is_empty(),
        "split narrow 1000 header collisions: {:?}",
        win.header_collisions()
    );
    assert_no_collisions(&mut win, "split narrow 1000");
}
