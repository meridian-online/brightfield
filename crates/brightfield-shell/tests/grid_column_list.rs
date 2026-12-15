//! **List mode in the grid's columns view**: one 30-point line per column with
//! a brushable sparkline, click-to-open chart rows, off-screen tile skipping on
//! wide tables, omitted-column hover reasons, and text column summaries.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::support::harness::{button, housing};
use brightfield_protocol::layout::Flow;
use brightfield_render::scale::Scale;
use brightfield_shell::app::{ChartDoc, GridLayout, GridScale, SortField};
use brightfield_shell::column_list::{self, LINE_HEIGHT};
use brightfield_shell::column_rows::HEADING_HEIGHT;
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::{NodeView, SpineRole};
use brightfield_shell::run::Runner;
use brightfield_shell::starts;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp, SIDE_LIST_FROM, SIDE_LIST_WIDTH};

const TRANSPOSED_SCREEN: egui::Rect = egui::Rect {
    min: egui::Pos2::ZERO,
    max: egui::pos2(1440.0, 1344.0),
};

const DEFAULT_SCREEN: egui::Rect = egui::Rect {
    min: egui::Pos2::ZERO,
    max: egui::pos2(1440.0, 900.0),
};

fn hermetic_home() {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-col-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols"] {
            std::fs::create_dir_all(root.join(sub)).expect("scratch subdir");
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
            "bf-grid-col-list-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn housing_csv() -> PathBuf {
    housing()
}

fn housing_tile_order() -> Vec<String> {
    let text = std::fs::read_to_string(housing_csv()).expect("housing csv reads");
    text.lines()
        .next()
        .expect("housing csv header")
        .split(',')
        .map(|col| col.trim().to_owned())
        .collect()
}

fn collect_texts(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
    match shape {
        egui::Shape::Text(text) => out.push((
            text.galley.text().to_owned(),
            egui::Rect::from_min_size(text.pos, text.galley.size()),
        )),
        egui::Shape::Vec(shapes) => {
            for s in shapes {
                collect_texts(s, out);
            }
        }
        _ => {}
    }
}

struct Live {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
}

impl Live {
    fn open_path(path: &Path, screen: egui::Rect) -> Self {
        hermetic_home();
        let chosen = path.to_str().expect("utf-8 path");
        let boot =
            Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
        let mut live = Self {
            app: MeridianApp::headless(boot, Mode::Light),
            ctx: egui::Context::default(),
            screen,
        };
        live.settle();
        // Switch from the calm Grid opening to the split dashboard with the
        // inspector rail collapsed so the grid pane sits beside the hero.
        live.app.open_queue().ask_verb("show-chart");
        if !live
            .app
            .rail_is_collapsed(brightfield_workbench::arrangement::INSPECTOR_RAIL)
        {
            live.app.open_queue().ask_verb("toggle-inspector-rail");
        }
        live.settle();
        live
    }

    fn open_housing(screen: egui::Rect) -> Self {
        Self::open_path(&housing(), screen)
    }

    fn reopen_protocol(manifest: &Path, screen: egui::Rect) -> Self {
        hermetic_home();
        let boot =
            Boot::open(&manifest.to_string_lossy(), Flow::Vertical, None).expect("protocol opens");
        let runner = Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"));
        let mut live = Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
                .running_with(Some(runner)),
            ctx: egui::Context::default(),
            screen,
        };
        live.settle();
        live
    }

    fn run_shapes(&mut self, frames: Vec<Vec<egui::Event>>) -> Vec<egui::epaint::ClippedShape> {
        let mut last = Vec::new();
        for events in frames {
            let raw = egui::RawInput {
                screen_rect: Some(self.screen),
                events,
                ..Default::default()
            };
            let output = self.ctx.run_ui(raw, |ui| {
                self.app.draw(ui);
            });
            last = output.shapes;
        }
        last
    }

    fn settle(&mut self) {
        self.run_shapes(vec![Vec::new(); 8]);
    }

    fn doc(&self) -> &ChartDoc {
        self.app.chart_doc()
    }

    fn click(&mut self, at: egui::Pos2) {
        self.run_shapes(vec![
            vec![egui::Event::PointerMoved(at)],
            vec![egui::Event::PointerMoved(at), button(at, true)],
            vec![egui::Event::PointerMoved(at), button(at, false)],
        ]);
        self.settle();
    }

    fn throw(&mut self, layout: GridLayout) {
        let switch = self
            .doc()
            .grid_layout_switch
            .clone()
            .expect("grid pane drew layout switch");
        let at = switch
            .states
            .iter()
            .find(|(state, _)| *state == layout)
            .unwrap_or_else(|| panic!("layout switch has no {layout:?}"))
            .1
            .center();
        self.click(at);
    }

    fn throw_scale(&mut self, scale: GridScale) {
        let switch = self
            .doc()
            .grid_scale_switch
            .clone()
            .expect("grid pane drew scale switch");
        let at = switch
            .states
            .iter()
            .find(|(state, _)| *state == scale)
            .unwrap_or_else(|| panic!("scale switch has no {scale:?}"))
            .1
            .center();
        self.click(at);
    }

    fn duckdb_execute_count(&mut self) -> usize {
        self.app
            .chart_doc_mut()
            .live_coordinator()
            .expect("live coordinator")
            .session()
            .duckdb_execute_count()
    }

    fn brush(&mut self, plot_rect: egui::Rect, from: f32, to: f32) {
        let y = plot_rect.center().y;
        let start = egui::pos2(egui::lerp(plot_rect.left()..=plot_rect.right(), from), y);
        let end = egui::pos2(egui::lerp(plot_rect.left()..=plot_rect.right(), to), y);
        self.run_shapes(vec![
            vec![egui::Event::PointerMoved(start)],
            vec![egui::Event::PointerMoved(start), button(start, true)],
            vec![egui::Event::PointerMoved(end)],
            vec![egui::Event::PointerMoved(end), button(end, false)],
        ]);
        self.settle();
    }

    fn scroll_at(&mut self, over: egui::Pos2, delta_y: f32, steps: usize) {
        self.run_shapes(vec![vec![egui::Event::PointerMoved(over)]]);
        for _ in 0..steps {
            self.run_shapes(vec![vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, delta_y),
                modifiers: egui::Modifiers::default(),
                phase: egui::TouchPhase::Move,
            }]]);
        }
        self.settle();
    }

    fn scroll_grid_pane(&mut self, delta_y: f32, steps: usize) {
        let grid_body = self
            .app
            .canvas_panes()
            .pane("grid")
            .expect("grid pane")
            .body;
        self.scroll_at(grid_body.center(), delta_y, steps);
    }

    fn expand_spine(&mut self) {
        if self.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
            self.app.open_queue().ask_verb("cycle-spine-width");
            self.settle();
        }
    }

    fn click_first_grid(&mut self) {
        self.expand_spine();
        let rows = self.app.spine_rows().to_vec();
        let grid = rows
            .iter()
            .find(|r| r.role == SpineRole::View && r.label == "grid")
            .expect("spine has a grid view row");
        self.click(grid.rect.center());
    }

    fn click_grid_under(&mut self, node_name: &str) {
        self.expand_spine();
        let rows = self.app.spine_rows().to_vec();
        let idx = rows
            .iter()
            .position(|r| r.role == SpineRole::Asset && r.label == node_name)
            .unwrap_or_else(|| panic!("spine has no node {node_name:?}"));
        let grid = rows
            .get(idx + 1)
            .filter(|r| r.role == SpineRole::View && r.label == "grid")
            .unwrap_or_else(|| panic!("no grid child under {node_name:?}"));
        self.click(grid.rect.center());
        let deadline = Instant::now() + Duration::from_secs(60);
        while self.doc().grid_preview().is_some_and(|p| p.is_reading()) {
            assert!(Instant::now() < deadline, "preview never arrived");
            std::thread::sleep(Duration::from_millis(5));
            self.run_shapes(vec![Vec::new()]);
        }
        self.settle();
    }

    fn list(&self) -> &column_list::ColumnListDrawn {
        self.doc()
            .column_list_drawn
            .as_ref()
            .expect("grid drew column list")
    }

    fn line_of(&self, column: &str) -> column_list::ListLineDrawn {
        self.list()
            .lines
            .iter()
            .find(|l| l.column == column)
            .unwrap_or_else(|| panic!("no list line for {column:?}"))
            .clone()
    }

    fn plot_index_of(&self, column: &str) -> usize {
        self.doc()
            .composed
            .plots
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, p)| p.x_column.as_deref() == Some(column))
            .map(|(i, _)| i)
            .unwrap_or_else(|| panic!("no plot for {column:?}"))
    }

    fn hover_texts(&mut self, at: egui::Pos2) -> Vec<String> {
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            self.ctx
                .style_mut_of(theme, |style| style.interaction.tooltip_delay = 0.0);
        }
        self.run_shapes(vec![vec![egui::Event::PointerMoved(at)]]);
        self.run_shapes(vec![Vec::new(); 8]);
        assert!(
            self.ctx.input(|i| i.pointer.is_still()),
            "pointer did not settle to still after 8 idle frames at {at:?}"
        );
        let shapes = self.run_shapes(vec![Vec::new()]);
        let mut texts = Vec::new();
        for clipped in &shapes {
            collect_texts(&clipped.shape, &mut texts);
        }
        texts.into_iter().map(|(t, _)| t).collect()
    }
}

fn plot_bins(doc: &mut ChartDoc, plot: usize, column: &str) -> Vec<(f64, f64)> {
    use duckdb::arrow::array::{Array, Float64Array};
    use duckdb::arrow::compute::cast;
    use duckdb::arrow::datatypes::DataType;

    let before: usize = doc.composed.plots[..plot]
        .iter()
        .map(|p| p.marks.len())
        .sum();
    let marks: Vec<usize> = (before..before + doc.composed.plots[plot].marks.len()).collect();
    let session = doc.live_coordinator().expect("live session").session_mut();
    let mut bins = Vec::new();
    for mark in marks {
        let batches = session.execute_mark(mark).expect("mark executes");
        for batch in batches {
            let (Ok(x_idx), Ok(count_idx)) = (
                batch.schema().index_of(column),
                batch.schema().index_of("__bf_count"),
            ) else {
                continue;
            };
            let xs = cast(batch.column(x_idx), &DataType::Float64).expect("x f64");
            let ys = cast(batch.column(count_idx), &DataType::Float64).expect("y f64");
            let xs = xs.as_any().downcast_ref::<Float64Array>().unwrap();
            let ys = ys.as_any().downcast_ref::<Float64Array>().unwrap();
            for row in 0..batch.num_rows() {
                if !xs.is_null(row) && !ys.is_null(row) {
                    bins.push((xs.value(row), ys.value(row)));
                }
            }
        }
    }
    bins
}

fn fixture_column(column: &str) -> Vec<f64> {
    let text = std::fs::read_to_string(housing_csv()).expect("csv reads");
    let mut lines = text.lines();
    let header: Vec<&str> = lines.next().expect("header").split(',').collect();
    let at = header
        .iter()
        .position(|name| *name == column)
        .expect("column present");
    lines
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            line.split(',')
                .nth(at)
                .expect("cell")
                .parse::<f64>()
                .expect("f64")
        })
        .collect()
}

fn committed_interval(doc: &ChartDoc, column: &str) -> (f64, f64) {
    let clause = doc.selection_sql().expect("brush committed a selection");
    assert!(
        clause.contains(column),
        "committed clause {clause:?} omits {column:?}"
    );
    let bounds: Vec<f64> = clause
        .split(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == ',')
        .filter_map(|token| token.parse::<f64>().ok())
        .collect();
    assert_eq!(bounds.len(), 2, "expected interval in {clause:?}");
    (bounds[0].min(bounds[1]), bounds[0].max(bounds[1]))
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

#[test]
fn the_list_draws_a_30_point_line_per_column() {
    let mut live = Live::open_housing(TRANSPOSED_SCREEN);
    live.throw(GridLayout::List);

    assert_eq!(live.app.drawn_grid_layout(), GridLayout::List);
    let list = live.list().clone();
    let names: Vec<&str> = list.lines.iter().map(|l| l.column.as_str()).collect();
    assert_eq!(names, housing_tile_order());
    assert!(list.open_rows.is_empty());

    assert!(
        (list.heading.rect.height() - HEADING_HEIGHT).abs() < 0.5,
        "heading strip height {} != {HEADING_HEIGHT}",
        list.heading.rect.height()
    );
    let fields: Vec<SortField> = list.heading.headings.iter().map(|(f, _)| *f).collect();
    assert_eq!(
        fields,
        vec![
            SortField::Index,
            SortField::Name,
            SortField::Valid,
            SortField::Median,
            SortField::Range,
        ]
    );

    for (i, line) in list.lines.iter().enumerate() {
        assert_eq!(
            line.index,
            i + 1,
            "{} had sequence index {}",
            line.column,
            line.index
        );
        assert!(
            (line.line_rect.height() - LINE_HEIGHT).abs() < 0.5,
            "{} line height {} != {LINE_HEIGHT}",
            line.column,
            line.line_rect.height()
        );
        assert!(line.spark_rect.width() > 20.0 && line.spark_rect.height() > 10.0);
        assert!(!line.valid_text.is_empty());
        assert!(!line.median_text.is_empty());
        assert!(!line.range_text.is_empty());
    }

    let tops: Vec<f32> = list.lines.iter().map(|l| l.line_rect.top()).collect();
    assert!(tops
        .windows(2)
        .all(|w| (w[1] - w[0] - LINE_HEIGHT).abs() < 0.5));
    assert_eq!(list.tiles_drawn, housing_tile_order());

    live.run_shapes(vec![Vec::new()]);
    assert_eq!(
        brightfield_shell::text_ink::collision_report(&live.ctx, "list mode housing"),
        None
    );
}

#[test]
fn a_click_opens_the_columns_chart_row_and_a_second_closes_it() {
    let mut live = Live::open_housing(TRANSPOSED_SCREEN);
    live.throw(GridLayout::List);

    let income_line = live.line_of("median_income");
    let value_line_before = live.line_of("median_house_value");
    assert!(live.list().open_rows.is_empty());

    // First click on the line outside its sparkline opens its chart row beneath it.
    live.click(income_line.name_rect.center());
    let list_one_open = live.list().clone();
    assert_eq!(list_one_open.open_rows.len(), 1);
    let opened = &list_one_open.open_rows[0];
    assert_eq!(opened.column, "median_income");
    let income_after = live.line_of("median_income");
    assert!(income_after.open);
    assert!(
        (opened.row_rect.top() - income_after.line_rect.bottom()).abs() < 1.0,
        "chart row top {} should sit directly beneath line bottom {}",
        opened.row_rect.top(),
        income_after.line_rect.bottom()
    );
    let value_after = live.line_of("median_house_value");
    assert!(
        value_after.line_rect.top() > value_line_before.line_rect.top() + 80.0,
        "opening median_income did not shift subsequent lines down"
    );

    let plot_idx = live.plot_index_of("median_income");
    let plot_rects = live.app.composed_plot_rects();
    assert_eq!(plot_rects[plot_idx], opened.tile_rect);
    assert!(live.doc().composed.plots[plot_idx].axes.x.is_some());

    // Clicking another line keeps both open at once.
    let pop_line = live.line_of("population");
    live.click(pop_line.name_rect.center());
    let list_two_open = live.list().clone();
    assert_eq!(list_two_open.open_rows.len(), 2);
    let open_names: Vec<&str> = list_two_open
        .open_rows
        .iter()
        .map(|r| r.column.as_str())
        .collect();
    assert_eq!(open_names, vec!["median_income", "population"]);

    assert_eq!(
        brightfield_shell::text_ink::collision_report(&live.ctx, "list mode two open rows"),
        None
    );

    // Second click on median_income closes it while leaving population open.
    let income_open_line = live.line_of("median_income");
    live.click(income_open_line.name_rect.center());
    let list_after_close = live.list().clone();
    assert_eq!(list_after_close.open_rows.len(), 1);
    assert_eq!(list_after_close.open_rows[0].column, "population");
    assert!(!live.line_of("median_income").open);
    assert!(live.line_of("population").open);
}

#[test]
fn a_brush_on_a_sparkline_narrows_the_other_sparklines() {
    let mut live = Live::open_housing(TRANSPOSED_SCREEN);
    live.throw(GridLayout::List);

    let income = live.line_of("median_income");
    let pop_plot = live.plot_index_of("population");
    let ghost_before = plot_bins(live.app.chart_doc_mut(), pop_plot, "population");
    let subset_before: f64 = ghost_before.iter().map(|(_, c)| c).sum::<f64>() / 2.0;
    assert!((subset_before - 240.0).abs() < f64::EPSILON);

    // Drag across median_income's bare sparkline.
    live.brush(income.spark_rect, 0.30, 0.62);

    assert!(
        live.list().open_rows.is_empty(),
        "brushing a sparkline must not toggle the line open"
    );

    let (lo, hi) = committed_interval(live.doc(), "median_income");
    let values = fixture_column("median_income");
    let inside = values.iter().filter(|v| (lo..=hi).contains(v)).count();
    assert!(inside > 0 && inside < 240);

    assert_eq!(
        live.doc().composed.rows,
        Some(brightfield_shell::pipeline::RowCount {
            selected: inside as u64,
            total: 240,
        })
    );

    let after = plot_bins(live.app.chart_doc_mut(), pop_plot, "population");
    let total_after: f64 = after.iter().map(|(_, c)| c).sum();
    #[allow(clippy::cast_precision_loss)]
    let expected = 240.0 + inside as f64;
    assert!((total_after - expected).abs() < f64::EPSILON);
    assert_ne!(after, ghost_before);
}

#[test]
fn the_sparkline_and_the_open_row_share_bins_and_scale() {
    let dir = TempDir::new("spark-open-same-tile");
    let csv = dir.0.join("skewed.csv");
    let mut body = String::from("baseline,skewed,other\n");
    for i in 0..80 {
        let base = 10.0 + f64::from(i);
        let skewed = match i {
            78 => 5000.0,
            79 => 10000.0,
            _ => 1.0 + f64::from(i % 4),
        };
        let other = 20.0 + f64::from(i % 10);
        body.push_str(&format!("{base:.1},{skewed:.1},{other:.1}\n"));
    }
    std::fs::write(&csv, body).expect("csv writes");

    let mut live = Live::open_path(&csv, TRANSPOSED_SCREEN);
    live.throw(GridLayout::List);

    let skewed_line = live.line_of("skewed");
    let plot_idx = live.plot_index_of("skewed");
    let spark_scale = live.doc().composed.plots[plot_idx]
        .scales
        .get(brightfield_render::channel::Channel::X)
        .expect("sparkline x scale")
        .clone();
    assert!(
        matches!(spark_scale, Scale::Log { .. }),
        "expected log scale under auto for skewed column, got {spark_scale:?}"
    );
    let spark_bins = plot_bins(live.app.chart_doc_mut(), plot_idx, "skewed");

    // Brush another column so both closed sparkline and open row observe the same filter.
    let other_line = live.line_of("other");
    live.brush(other_line.spark_rect, 0.25, 0.70);
    let filtered_spark_bins = plot_bins(live.app.chart_doc_mut(), plot_idx, "skewed");
    assert_ne!(filtered_spark_bins, spark_bins);

    // Open `skewed` and assert identical plot index, bins, and resolved scale.
    live.click(skewed_line.name_rect.center());
    let opened = live
        .list()
        .open_rows
        .iter()
        .find(|r| r.column == "skewed")
        .expect("skewed row open")
        .clone();
    assert_eq!(live.app.composed_plot_rects()[plot_idx], opened.tile_rect);

    let open_scale = live.doc().composed.plots[plot_idx]
        .scales
        .get(brightfield_render::channel::Channel::X)
        .expect("open row x scale")
        .clone();
    assert!(matches!(open_scale, Scale::Log { .. }));
    assert_eq!(
        (spark_scale.domain_min(), spark_scale.domain_max()),
        (open_scale.domain_min(), open_scale.domain_max()),
        "sparkline and open row scale domains diverged"
    );
    let open_bins = plot_bins(live.app.chart_doc_mut(), plot_idx, "skewed");
    assert_eq!(open_bins, filtered_spark_bins);
}

fn write_wide_300_csv(dir: &Path) -> PathBuf {
    let csv = dir.join("wide300.csv");
    let cols = 300usize;
    let rows = 40usize;
    let mut text = String::new();
    for c in 0..cols {
        if c > 0 {
            text.push(',');
        }
        text.push_str(&format!("col_{c:03}"));
    }
    text.push('\n');
    for r in 0..rows {
        for c in 0..cols {
            if c > 0 {
                text.push(',');
            }
            let val = ((r + c * 3) % 25) + 1;
            text.push_str(&format!("{val}"));
        }
        text.push('\n');
    }
    std::fs::write(&csv, text).expect("wide csv writes");
    csv
}

#[test]
fn a_wide_table_queries_only_the_lines_on_screen() {
    let dir = TempDir::new("wide-300");
    let csv = write_wide_300_csv(&dir.0);

    let mut live = Live::open_path(&csv, DEFAULT_SCREEN);
    live.throw(GridLayout::List);

    let list_initial = live.list().clone();
    assert!(
        list_initial.tiles_drawn.len() > 5 && list_initial.tiles_drawn.len() < 45,
        "expected only viewport-visible lines on 900pt screen, got {}",
        list_initial.tiles_drawn.len()
    );

    let visible_names: Vec<String> = list_initial
        .lines
        .iter()
        .filter(|l| l.line_rect.intersects(DEFAULT_SCREEN))
        .map(|l| l.column.clone())
        .collect();
    assert_eq!(
        list_initial.tiles_drawn.len(),
        visible_names.len(),
        "tiles_drawn should match visible lines on screen"
    );

    let target = live.line_of(&list_initial.tiles_drawn[1]);
    live.app
        .chart_doc_mut()
        .live_coordinator()
        .expect("live coordinator")
        .session_mut()
        .clear_executed_sql();
    let execs_before = live.duckdb_execute_count();

    live.brush(target.spark_rect, 0.25, 0.70);

    let execs_after = live.duckdb_execute_count();
    let delta = execs_after - execs_before;
    let mark_queries = live
        .app
        .chart_doc_mut()
        .live_coordinator()
        .expect("live coordinator")
        .session()
        .executed_sql()
        .len();
    assert!(delta > 0, "brush should re-query visible sibling tiles");
    assert!(
        mark_queries <= list_initial.tiles_drawn.len(),
        "brush executed {mark_queries} mark queries when only {} tiles are on screen",
        list_initial.tiles_drawn.len()
    );
    // Releasing the brush with the pointer resting on the brushed sparkline
    // also fires one uncached histogram-bin hover query at the release point.
    assert!(
        delta <= list_initial.tiles_drawn.len() + 1,
        "brush executed {delta} total queries when only {} tiles are on screen",
        list_initial.tiles_drawn.len()
    );

    // Scroll down into the middle of the 300 columns and brush again.
    live.scroll_grid_pane(-300.0, 6);
    let scrolled_list = live.list().clone();
    assert_ne!(
        scrolled_list.tiles_drawn, list_initial.tiles_drawn,
        "scrolling down did not advance visible columns"
    );
    let scrolled_target = live.line_of(&scrolled_list.tiles_drawn[1]);
    live.app
        .chart_doc_mut()
        .live_coordinator()
        .expect("live coordinator")
        .session_mut()
        .clear_executed_sql();
    let execs_before_scrolled = live.duckdb_execute_count();
    live.brush(scrolled_target.spark_rect, 0.20, 0.65);
    let execs_after_scrolled = live.duckdb_execute_count();
    let scrolled_delta = execs_after_scrolled - execs_before_scrolled;
    let scrolled_mark_queries = live
        .app
        .chart_doc_mut()
        .live_coordinator()
        .expect("live coordinator")
        .session()
        .executed_sql()
        .len();
    assert!(scrolled_delta > 0);
    assert!(
        scrolled_mark_queries <= scrolled_list.tiles_drawn.len(),
        "scrolled brush executed {scrolled_mark_queries} mark queries vs {} visible tiles",
        scrolled_list.tiles_drawn.len()
    );
    assert!(
        scrolled_delta <= scrolled_list.tiles_drawn.len() + 1,
        "scrolled brush executed {scrolled_delta} total queries vs {} visible tiles",
        scrolled_list.tiles_drawn.len()
    );
}

#[test]
fn a_wide_table_scale_and_layout_switch_with_brush_queries_only_visible_tiles() {
    let dir = TempDir::new("wide-300-reload");
    let csv = write_wide_300_csv(&dir.0);

    let mut live = Live::open_path(&csv, DEFAULT_SCREEN);
    live.throw(GridLayout::List);

    let list_initial = live.list().clone();
    let visible = list_initial.tiles_drawn.len();
    assert!(visible > 5 && visible < 45);

    let target = live.line_of(&list_initial.tiles_drawn[1]);
    live.brush(target.spark_rect, 0.25, 0.70);
    assert!(
        !live
            .app
            .chart_doc_mut()
            .live_coordinator()
            .expect("live coordinator")
            .session()
            .current_selections()
            .is_empty(),
        "brush should hold an active selection before scale and layout switches"
    );

    // Switching scales on a 300-column table with an active brush must reload
    // state without re-executing off-screen subscribers.
    let before_log = live.duckdb_execute_count();
    live.throw_scale(GridScale::Log);
    let log_delta = live.duckdb_execute_count() - before_log;
    assert!(
        log_delta > 0 && log_delta <= visible * 2 + 4,
        "switching to log scale executed {log_delta} queries for {visible} visible tiles"
    );

    let before_linear = live.duckdb_execute_count();
    live.throw_scale(GridScale::Linear);
    let linear_delta = live.duckdb_execute_count() - before_linear;
    assert!(
        linear_delta > 0 && linear_delta <= visible * 2 + 4,
        "switching to linear scale executed {linear_delta} queries for {visible} visible tiles"
    );

    // Switching to NodeView::Grid triggers set_column_stack(true) and sync_grid_scales
    // while keeping the brush active.
    let before_node_grid = live.duckdb_execute_count();
    live.click_first_grid();
    let node_visible = live.list().tiles_drawn.len();
    let node_grid_delta = live.duckdb_execute_count() - before_node_grid;
    assert!(
        node_grid_delta > 0 && node_grid_delta <= node_visible * 4 + 8,
        "entering NodeView::Grid executed {node_grid_delta} queries for {node_visible} visible tiles"
    );

    // Explicitly toggling column stack under an active brush must stay scoped
    // to the visible tiles on screen.
    let before_unstack = live.duckdb_execute_count();
    assert!(live.app.chart_doc_mut().set_column_stack(false));
    let unstack_delta = live.duckdb_execute_count() - before_unstack;
    assert!(
        unstack_delta > 0 && unstack_delta <= node_visible * 2 + 4,
        "set_column_stack(false) executed {unstack_delta} queries for {node_visible} visible tiles"
    );

    let before_restack = live.duckdb_execute_count();
    assert!(live.app.chart_doc_mut().set_column_stack(true));
    let restack_delta = live.duckdb_execute_count() - before_restack;
    assert!(
        restack_delta > 0 && restack_delta <= node_visible * 2 + 4,
        "set_column_stack(true) executed {restack_delta} queries for {node_visible} visible tiles"
    );

    // Switching layout to Rows clears grid scale overrides via reload_preserving_state.
    let before_rows = live.duckdb_execute_count();
    live.throw(GridLayout::Rows);
    let rows_delta = live.duckdb_execute_count() - before_rows;
    assert!(
        rows_delta <= node_visible * 2 + 4,
        "switching to Rows executed {rows_delta} queries for {node_visible} visible tiles"
    );

    assert!(
        !live
            .app
            .chart_doc_mut()
            .live_coordinator()
            .expect("live coordinator")
            .session()
            .current_selections()
            .is_empty(),
        "selection must remain preserved across scale and layout reloads"
    );
}

#[test]
fn a_column_with_no_tile_draws_its_line_with_the_reason_on_hover() {
    let dir = TempDir::new("omitted-columns");
    let csv = dir.0.join("mixed.csv");
    let mut text = String::from("measure_a,measure_b,all_null,one_value\n");
    for i in 0..40 {
        let a = 1.0 + f64::from(i);
        let b = 100.0 + f64::from(i * 2);
        text.push_str(&format!("{a:.1},{b:.1},,42\n"));
    }
    std::fs::write(&csv, text).expect("mixed csv writes");

    let mut live = Live::open_path(&csv, TRANSPOSED_SCREEN);
    live.throw(GridLayout::List);

    let list = live.list().clone();
    assert!(!list.tiles_drawn.iter().any(|c| c == "all_null"));
    assert!(!list.tiles_drawn.iter().any(|c| c == "one_value"));

    let null_line = live.line_of("all_null");
    let one_line = live.line_of("one_value");
    let null_reason = null_line
        .omission
        .as_deref()
        .expect("all_null carries omission reason");
    let one_reason = one_line
        .omission
        .as_deref()
        .expect("one_value carries omission reason");
    assert!(!null_reason.is_empty());
    assert!(!one_reason.is_empty());

    let hover_null = live.hover_texts(null_line.spark_rect.center());
    assert!(
        hover_null.iter().any(|t| t.contains(null_reason)),
        "hover over all_null sparkline place {:?} lacked {null_reason:?}",
        hover_null
    );

    let hover_one = live.hover_texts(one_line.spark_rect.center());
    assert!(
        hover_one.iter().any(|t| t.contains(one_reason)),
        "hover over one_value sparkline place {:?} lacked {one_reason:?}",
        hover_one
    );

    // Clicking an omitted line still opens its chart row cleanly.
    live.click(one_line.name_rect.center());
    let opened = live
        .list()
        .open_rows
        .iter()
        .find(|r| r.column == "one_value")
        .expect("omitted column chart row opens");
    assert_eq!(opened.omission.as_deref(), Some(one_reason));
}

#[test]
fn a_text_column_shows_its_top_value_and_distinct_count() {
    let dir = TempDir::new("text-column");
    let csv = dir.0.join("categorical.csv");
    let mut text = String::from("measure_a,measure_b,category\n");
    for i in 0..40 {
        let a = 10.0 + f64::from(i);
        let b = 200.0 + f64::from(i * 3);
        let cat = if i < 24 {
            "harbour"
        } else if i < 34 {
            "cliff"
        } else {
            "marsh"
        };
        text.push_str(&format!("{a:.1},{b:.1},{cat}\n"));
    }
    std::fs::write(&csv, text).expect("categorical csv writes");

    let mut live = Live::open_path(&csv, TRANSPOSED_SCREEN);
    live.throw(GridLayout::List);

    let cat_line = live.line_of("category");
    assert_eq!(cat_line.median_text, "harbour");
    assert_eq!(cat_line.range_text, "3");

    let shapes = live.run_shapes(vec![Vec::new()]);
    let mut painted = Vec::new();
    for s in &shapes {
        collect_texts(&s.shape, &mut painted);
    }
    assert!(
        painted
            .iter()
            .any(|(t, r)| t == "harbour" && cat_line.line_rect.intersects(*r)),
        "top value 'harbour' not painted in category line"
    );
    assert!(
        painted
            .iter()
            .any(|(t, r)| t == "3" && cat_line.line_rect.intersects(*r)),
        "distinct count '3' not painted in category line"
    );
    assert_eq!(
        brightfield_shell::text_ink::collision_report(&live.ctx, "text column list line"),
        None
    );
}

#[test]
fn the_example_switch_shows_a_value_in_place_of_each_sparkline() {
    let dir = TempDir::new("example-values");
    let csv = dir.0.join("shore.csv");
    let mut text = String::from("measure_a,measure_b,place,one_value\n");
    for i in 0..40 {
        let a = 1.5 + f64::from(i);
        let b = 100.0 + f64::from(i * 2);
        // The first row's place is empty, so its example is the first value
        // the scan reaches after it.
        let place = match i {
            0 => "",
            1 => "harbour",
            _ if i % 2 == 0 => "cliff",
            _ => "marsh",
        };
        text.push_str(&format!("{a:.1},{b:.1},{place},42\n"));
    }
    std::fs::write(&csv, text).expect("shore csv writes");

    let mut live = Live::open_path(&csv, TRANSPOSED_SCREEN);
    live.throw(GridLayout::List);
    assert!(!live.list().examples, "a list opens on its sparklines");
    assert!(live.list().tiles_drawn.iter().any(|c| c == "measure_a"));
    let switch = live
        .list()
        .example_switch
        .expect("a wide list draws the example switch");
    let spark_rect = live.line_of("measure_a").spark_rect;
    let name_heading = live
        .list()
        .heading
        .headings
        .iter()
        .find(|(f, _)| *f == SortField::Name)
        .expect("Name heading")
        .1;
    let valid_heading = live
        .list()
        .heading
        .headings
        .iter()
        .find(|(f, _)| *f == SortField::Valid)
        .expect("Valid heading")
        .1;
    assert!(
        switch.left() >= spark_rect.left() - 0.5
            && switch.right() <= spark_rect.right() + 0.5
            && switch.left() >= name_heading.right()
            && switch.right() <= valid_heading.left(),
        "the example switch sits inside the sparkline column between name and valid"
    );

    live.click(switch.center());
    let list = live.list().clone();
    assert!(list.examples, "the switch turns examples on");
    assert!(
        list.tiles_drawn.is_empty(),
        "no sparkline is drawn while examples show: {:?}",
        list.tiles_drawn
    );
    let plot = live.plot_index_of("measure_a");
    assert_eq!(
        live.doc().rehomed_plots.get(plot).copied().flatten(),
        None,
        "measure_a's tile is not placed in its line"
    );
    let a = live.line_of("measure_a");
    let place = live.line_of("place");
    let one = live.line_of("one_value");
    assert_eq!(a.example.as_deref(), Some("1.5"));
    assert_eq!(place.example.as_deref(), Some("harbour"));
    // A column with no tile still has a value to show.
    assert_eq!(one.example.as_deref(), Some("42"));

    let shapes = live.run_shapes(vec![Vec::new()]);
    let mut painted = Vec::new();
    for s in &shapes {
        collect_texts(&s.shape, &mut painted);
    }
    for line in [&a, &place, &one] {
        let value = line.example.as_deref().expect("example");
        assert!(
            painted
                .iter()
                .any(|(t, r)| t == value && line.spark_rect.intersects(*r)),
            "{value:?} not painted in {}'s sparkline place",
            line.column
        );
    }
    assert_eq!(
        brightfield_shell::text_ink::collision_report(&live.ctx, "example values"),
        None
    );

    // A line still opens its chart row, which keeps the column's histogram.
    live.click(a.name_rect.center());
    assert!(live
        .list()
        .open_rows
        .iter()
        .any(|r| r.column == "measure_a"));
    assert!(live.list().tiles_drawn.iter().any(|c| c == "measure_a"));
    live.click(a.name_rect.center());

    // The side list beside the rows follows the same choice.
    live.throw(GridLayout::Rows);
    live.screen = WIDE_SPLIT_SCREEN;
    live.settle();
    assert!(live.list().examples, "the side list shows examples too");
    assert_eq!(live.line_of("place").example.as_deref(), Some("harbour"));

    // Back in the list, a second click brings the sparklines back.
    live.screen = TRANSPOSED_SCREEN;
    live.settle();
    live.throw(GridLayout::List);
    let switch = live.list().example_switch.expect("switch");
    live.click(switch.center());
    assert!(!live.list().examples);
    assert!(live.line_of("measure_a").example.is_none());
    assert!(live.list().tiles_drawn.iter().any(|c| c == "measure_a"));
}

#[test]
fn a_fresh_documents_columns_view_opens_on_the_list() {
    hermetic_home();
    let root = TempDir::new("fresh-opens-list");
    let data_dir = root.0.join("data");
    std::fs::create_dir_all(&data_dir).expect("data dir");
    let data = data_dir.join(starts::HOUSING_FILE);
    std::fs::write(&data, include_bytes!("data/california_housing.parquet")).expect("writes");

    // 1. Fresh data file opens on Rows; columns view's first option in the switch is List.
    let mut live = Live::open_path(&data, DEFAULT_SCREEN);
    assert_eq!(live.app.grid_layout(), GridLayout::Rows);
    assert_eq!(live.app.drawn_grid_layout(), GridLayout::Rows);
    let switch = live
        .doc()
        .grid_layout_switch
        .clone()
        .expect("grid layout switch");
    let words: Vec<&str> = switch.states.iter().map(|(s, _)| s.word()).collect();
    assert_eq!(words, vec!["rows", "list", "charts"]);

    let first_columns = switch
        .states
        .iter()
        .find(|(s, _)| s.is_columns())
        .map(|(s, _)| *s)
        .expect("columns state");
    assert_eq!(first_columns, GridLayout::List);

    // 2. Saved fresh Protocol with a ran step opens on Rows in NodeView::Grid and
    // lands on List when entering columns view, without writing into the Protocol folder.
    let manifest = live
        .app
        .save_protocol(&live.ctx)
        .expect("protocol to save")
        .expect("protocol saved");
    let folder = manifest.parent().expect("protocol folder").to_path_buf();

    live.throw(first_columns);
    assert_eq!(live.app.grid_layout(), GridLayout::List);
    assert_eq!(live.app.drawn_grid_layout(), GridLayout::List);
    assert!(!live.list().lines.is_empty());

    let mut proto_live = Live::reopen_protocol(&manifest, TRANSPOSED_SCREEN);
    assert!(proto_live.app.run_protocol(&proto_live.ctx));
    let deadline = Instant::now() + Duration::from_secs(60);
    while proto_live.app.run_outstanding() {
        assert!(Instant::now() < deadline, "run timed out");
        std::thread::sleep(Duration::from_millis(20));
        proto_live.run_shapes(vec![Vec::new()]);
    }
    proto_live.settle();
    let before = files_under(&folder);

    proto_live.click_grid_under("california_housing");
    assert_eq!(proto_live.app.canvas_holds().view(), Some(NodeView::Grid));
    assert_eq!(proto_live.app.grid_layout(), GridLayout::Rows);
    proto_live.throw(GridLayout::List);
    assert_eq!(proto_live.app.grid_layout(), GridLayout::List);
    assert_eq!(proto_live.app.drawn_grid_layout(), GridLayout::List);
    assert_eq!(proto_live.list().lines.len(), 9);
    assert_eq!(files_under(&folder), before);
}

#[test]
fn an_authored_and_versioned_dashboard_with_over_24_plots_composes_all_plots() {
    use brightfield_protocol::chart_history::LocalHistory;
    use brightfield_protocol::HistoryStore;
    use brightfield_workbench::arrangement::LEDGER_RAIL;
    use std::fmt::Write as _;

    hermetic_home();
    let dir = TempDir::new("over-24-authored-versioned");

    // 1. Authored multi-plot dashboard with 26 plots (`tile_columns().is_empty()`).
    let authored_path = dir.0.join("authored_26.yaml");
    let data_rel = housing_csv();
    let cols = [
        "longitude",
        "latitude",
        "house_age",
        "avg_rooms",
        "avg_bedrooms",
        "population",
        "median_income",
        "median_house_value",
    ];
    let mut yaml = format!(
        "data:\n  housing:\n    file: \"{}\"\nvconcat:\n",
        data_rel.display()
    );
    for row in 0..5 {
        yaml.push_str("  - hconcat:\n");
        let count = if row < 4 { 5 } else { 6 };
        for col in 0..count {
            let idx = row * 5 + col;
            let field = cols[idx % cols.len()];
            let _ = writeln!(
                yaml,
                "      - plot:\n          - mark: rectY\n            data: {{ from: housing }}\n            x: {{ bin: {field} }}\n            y: {{ count: }}\n        width: 240\n        height: 180"
            );
        }
    }
    std::fs::write(&authored_path, yaml).expect("authored spec writes");

    let authored_boot =
        Boot::open(&authored_path.to_string_lossy(), Flow::Vertical, None).expect("authored opens");
    let mut authored = Live {
        app: MeridianApp::headless(authored_boot, Mode::Light),
        ctx: egui::Context::default(),
        screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1400.0)),
    };
    authored.settle();

    assert!(authored.doc().tile_columns().is_empty());
    assert_eq!(authored.doc().composed.plots.len(), 26);
    for (i, plot) in authored.doc().composed.plots.iter().enumerate() {
        assert!(
            plot.rect.width > 1.0 && plot.rect.height > 1.0,
            "authored plot {i} truncated to zero rect: {:?}",
            plot.rect
        );
    }

    // 2. Saved version (`version_shown.is_some()`) on a 26-column generated dashboard.
    let folder = dir.0.join("wide-versions");
    std::fs::create_dir_all(&folder).expect("wide folder");
    let wide_csv = folder.join("wide_26.csv");
    let mut csv = String::new();
    for c in 0..26 {
        if c > 0 {
            csv.push(',');
        }
        let _ = write!(csv, "c{c:02}");
    }
    csv.push('\n');
    for r in 0..40 {
        for c in 0..26 {
            if c > 0 {
                csv.push(',');
            }
            let val = f64::from((r * (c + 3) + c * 7) % 100) + f64::from(r) * 0.5;
            let _ = write!(csv, "{val:.1}");
        }
        csv.push('\n');
    }
    std::fs::write(&wide_csv, csv).expect("wide csv writes");

    let history_root = dir.0.join(".arcform").join("history");
    let wide_boot = Boot::data_file(&wide_csv.to_string_lossy()).expect("wide data opens");
    let mut versioned = Live {
        app: MeridianApp::headless(wide_boot, Mode::Light)
            .keeping_history(Some(HistoryStore::At(history_root.clone()))),
        ctx: egui::Context::default(),
        screen: TRANSPOSED_SCREEN,
    };
    versioned.settle();
    versioned.app.open_queue().ask_verb("show-chart");
    if !versioned
        .app
        .rail_is_collapsed(brightfield_workbench::arrangement::INSPECTOR_RAIL)
    {
        versioned.app.open_queue().ask_verb("toggle-inspector-rail");
    }
    versioned.settle();

    let manifest = versioned
        .app
        .save_protocol(&versioned.ctx)
        .expect("protocol saves")
        .expect("manifest path");
    let chart_file = manifest
        .parent()
        .expect("protocol folder")
        .join("dashboards")
        .join("wide_26.yaml");
    let saved_yaml = std::fs::read_to_string(&chart_file).expect("saved dashboard reads");
    let previous_yaml = saved_yaml.replacen("c00", "c00 prior", 1);
    LocalHistory::at_root(&history_root)
        .record_checkpoint_for_file(&chart_file, &previous_yaml)
        .expect("version records");
    versioned.app.chart_doc_mut().versions_mut().invalidate();

    let versions_tab = versioned
        .app
        .rail_name_rect(LEDGER_RAIL, 2)
        .expect("Versions tab rect")
        .center();
    versioned.click(versions_tab);
    let versions_panel = versioned
        .app
        .region_rect(LEDGER_RAIL)
        .expect("ledger rail rect")
        .center();
    versioned.click(versions_panel);
    assert!(versioned.app.chart_doc_mut().move_version_cursor(true));
    assert!(versioned.doc().shown_version().is_some());
    versioned.settle();
    assert!(
        versioned.doc().shown_version().is_some(),
        "Versions focus should keep version preview active across frames"
    );

    assert_eq!(versioned.doc().composed.plots.len(), 26);
    for (i, plot) in versioned.doc().composed.plots.iter().enumerate() {
        assert!(
            plot.rect.width > 1.0 && plot.rect.height > 1.0,
            "versioned plot {i} in Rows truncated to zero rect: {:?}",
            plot.rect
        );
    }

    // Leave version preview, switch to List, then focus Versions and preview the version in List mode.
    versioned.app.chart_doc_mut().return_to_now();
    versioned.settle();
    versioned.throw(GridLayout::List);
    let versions_panel = versioned
        .app
        .region_rect(LEDGER_RAIL)
        .expect("ledger rail rect")
        .center();
    versioned.click(versions_panel);
    assert!(versioned.app.chart_doc_mut().move_version_cursor(true));
    versioned.settle();
    assert!(versioned.doc().shown_version().is_some());

    assert_eq!(versioned.doc().composed.plots.len(), 26);
    for (i, plot) in versioned.doc().composed.plots.iter().enumerate() {
        assert!(
            plot.rect.width > 1.0 && plot.rect.height > 1.0,
            "versioned plot {i} in List truncated to zero rect: {:?}",
            plot.rect
        );
    }
    assert!(
        !versioned.doc().rehomed_plots.is_empty(),
        "versioned List view should keep rehomed_plots active"
    );
    let visible_lines = versioned.list().lines.clone();
    assert!(!visible_lines.is_empty());
    for line in &visible_lines {
        let plot_idx = versioned.plot_index_of(&line.column);
        assert_eq!(
            versioned
                .doc()
                .rehomed_plots
                .get(plot_idx)
                .copied()
                .flatten(),
            Some(line.spark_rect),
            "versioned List plot {} should re-home into its sparkline slot",
            line.column
        );
    }
}

#[test]
fn unpaired_hero_column_preserves_true_source_sequence_indices() {
    let dir = TempDir::new("unpaired-hero-seq");
    let csv = dir.0.join("unpaired.csv");
    let mut text = String::from("lead_const,hero_metric,third_metric,fourth_category\n");
    for i in 0..40 {
        let hero = 10.0 + f64::from(i) * 1.5;
        let third = 500.0 + f64::from(i * 4);
        let fourth = match i % 4 {
            0 => "north",
            1 => "south",
            2 => "east",
            _ => "west",
        };
        text.push_str(&format!("constant,{hero:.1},{third:.1},{fourth}\n"));
    }
    std::fs::write(&csv, text).expect("unpaired csv writes");

    let mut live = Live::open_path(&csv, TRANSPOSED_SCREEN);
    live.throw(GridLayout::List);

    let list = live.list().clone();
    let names: Vec<&str> = list.lines.iter().map(|l| l.column.as_str()).collect();
    let indices: Vec<usize> = list.lines.iter().map(|l| l.index).collect();
    assert_eq!(names, vec!["lead_const", "third_metric", "fourth_category"]);
    assert_eq!(indices, vec![1, 3, 4]);

    let shapes = live.run_shapes(vec![Vec::new()]);
    let mut painted = Vec::new();
    for s in &shapes {
        collect_texts(&s.shape, &mut painted);
    }
    for (line, expected) in list.lines.iter().zip(["1", "3", "4"]) {
        assert!(
            painted
                .iter()
                .any(|(t, r)| t == expected && line.index_rect.intersects(*r)),
            "expected painted index {expected:?} in {:?} for {}",
            line.index_rect,
            line.column
        );
    }
}

const WIDE_SPLIT_SCREEN: egui::Rect = egui::Rect {
    min: egui::Pos2::ZERO,
    max: egui::pos2(2200.0, 900.0),
};

#[test]
fn a_wide_rows_pane_draws_the_list_beside_the_rows() {
    // 1. Wide split dashboard (`grid_body.width() >= 900.0`) draws both the rows table and
    // the 340pt side list along the trailing edge, and clicking a line opens a stacked chart row.
    let mut live = Live::open_housing(WIDE_SPLIT_SCREEN);
    assert_eq!(live.app.drawn_grid_layout(), GridLayout::Rows);
    let grid_pane = *live
        .app
        .canvas_panes()
        .pane("grid")
        .expect("split dashboard drew grid pane");
    assert!(
        grid_pane.body.width() >= 900.0,
        "expected wide grid body >= 900pt, got {}",
        grid_pane.body.width()
    );

    let table = live
        .doc()
        .grid_drawn()
        .expect("wide rows pane drew the table")
        .clone();
    assert_eq!(table.rows, 240);
    assert!(
        live.doc().grid_scale_switch.is_none(),
        "Rows layout must not draw the scale switch in the pane header"
    );

    let list = live.list().clone();
    let list_names: Vec<&str> = list.lines.iter().map(|l| l.column.as_str()).collect();
    assert_eq!(list_names, housing_tile_order());
    assert!(
        (list.heading.rect.width() - 340.0).abs() < 1.0,
        "expected 340pt side list width, got {}",
        list.heading.rect.width()
    );
    assert!(
        (list.heading.rect.right() - grid_pane.body.right()).abs() < 1.0,
        "side list right {} should align with grid body right {}",
        list.heading.rect.right(),
        grid_pane.body.right()
    );
    for (_, cell_rect, clip_rect) in &table.header_cells {
        let visible = cell_rect.intersect(*clip_rect);
        assert!(
            visible.right() <= list.heading.rect.left() + 1.0,
            "rows header cell visible {visible:?} (cell {cell_rect:?}, clip {clip_rect:?}) overlapped side list {:?}",
            list.heading.rect
        );
    }
    if table.some_column_is_off_screen() {
        let (_, note) = live
            .app
            .canvas_panes()
            .rows_note
            .clone()
            .expect("off-screen columns should produce rows_note");
        assert_eq!(
            note,
            format!("{} of {} columns", table.on_screen(), table.columns)
        );
    }

    live.run_shapes(vec![Vec::new()]);
    assert_eq!(
        brightfield_shell::text_ink::collision_report(&live.ctx, "wide split rows with side list"),
        None
    );

    // Clicking a line in the side list opens its chart row inline with receipt stacked above tile.
    let income_line = live.line_of("median_income");
    live.click(income_line.name_rect.center());
    let opened = live
        .list()
        .open_rows
        .first()
        .expect("clicking side list line opened chart row")
        .clone();
    assert_eq!(opened.column, "median_income");
    assert!(
        opened.stacked,
        "340pt side list chart row must stack receipt above tile"
    );
    assert!(
        opened.receipt_rect.bottom() <= opened.tile_rect.top() + 0.5,
        "stacked receipt {:?} should sit above tile {:?}",
        opened.receipt_rect,
        opened.tile_rect
    );
    let plot_idx = live.plot_index_of("median_income");
    assert_eq!(live.app.composed_plot_rects()[plot_idx], opened.tile_rect);
    assert_eq!(
        brightfield_shell::text_ink::collision_report(&live.ctx, "wide split rows open row"),
        None
    );

    // Second click closes it again.
    let income_open = live.line_of("median_income");
    live.click(income_open.name_rect.center());
    assert!(live.list().open_rows.is_empty());

    // 2. Spine NodeView::Grid at 1440x900 also has `body.width() >= 900.0` and draws the side list,
    // including independent wheel scrolling between the rows table and the side list.
    let dir = TempDir::new("wide-grid-scroll");
    let csv = dir.0.join("tall_and_wide.csv");
    let cols = 40usize;
    let rows = 60usize;
    let mut text = String::new();
    for c in 0..cols {
        if c > 0 {
            text.push(',');
        }
        text.push_str(&format!("col_{c:02}"));
    }
    text.push('\n');
    for r in 0..rows {
        for c in 0..cols {
            if c > 0 {
                text.push(',');
            }
            let val = ((r + c * 3) % 30) + 1;
            text.push_str(&format!("{val}"));
        }
        text.push('\n');
    }
    std::fs::write(&csv, text).expect("tall_and_wide csv writes");

    let mut grid_live = Live::open_path(&csv, DEFAULT_SCREEN);
    grid_live.click_first_grid();
    assert_eq!(grid_live.app.canvas_holds().view(), Some(NodeView::Grid));
    assert_eq!(grid_live.app.drawn_grid_layout(), GridLayout::Rows);

    let node_pane = *grid_live
        .app
        .canvas_panes()
        .pane("grid")
        .expect("NodeView::Grid drew grid pane");
    assert!(node_pane.body.width() >= 900.0);
    let node_table_before = grid_live
        .doc()
        .grid_drawn()
        .expect("NodeView::Grid drew rows table")
        .clone();
    let node_list_before = grid_live.list().clone();
    assert!((node_list_before.heading.rect.width() - 340.0).abs() < 1.0);
    assert_eq!(node_list_before.lines[0].column, "col_00");
    assert_eq!(
        brightfield_shell::text_ink::collision_report(&grid_live.ctx, "NodeView::Grid side list"),
        None
    );

    // Opening col_00 in NodeView::Grid stacks receipt above tile cleanly.
    let first_line = grid_live.line_of("col_00");
    grid_live.click(first_line.name_rect.center());
    let first_open = grid_live
        .list()
        .open_rows
        .first()
        .expect("col_00 chart row opened")
        .clone();
    assert!(first_open.stacked);
    grid_live.click(grid_live.line_of("col_00").name_rect.center());

    // Wheel over the side list scrolls the side list without scrolling the rows table.
    let list_before_tiles = grid_live.list().tiles_drawn.clone();
    let min_row_before = node_table_before
        .row_cells
        .iter()
        .map(|(r, ..)| *r)
        .min()
        .unwrap_or(0);
    let side_center = egui::pos2(
        node_list_before.heading.rect.center().x,
        node_pane.body.center().y,
    );
    grid_live.scroll_at(side_center, -240.0, 5);
    assert_ne!(
        grid_live.list().tiles_drawn,
        list_before_tiles,
        "wheel over side list did not scroll side list"
    );
    let min_row_after_side_wheel = grid_live
        .doc()
        .grid_drawn()
        .expect("rows")
        .row_cells
        .iter()
        .map(|(r, ..)| *r)
        .min()
        .unwrap_or(0);
    assert_eq!(
        min_row_after_side_wheel, min_row_before,
        "wheel over side list scrolled the rows table beside it"
    );

    // Wheel over the rows table scrolls the rows table without scrolling the side list.
    let list_after_side_wheel = grid_live.list().tiles_drawn.clone();
    let rows_center = egui::pos2(
        egui::lerp(
            node_pane.body.left()..=node_list_before.heading.rect.left(),
            0.5,
        ),
        node_pane.body.center().y,
    );
    grid_live.scroll_at(rows_center, -300.0, 6);
    assert_eq!(
        grid_live.list().tiles_drawn,
        list_after_side_wheel,
        "wheel over rows table moved the side list"
    );
    let max_row_after_rows_wheel = grid_live
        .doc()
        .grid_drawn()
        .expect("rows")
        .row_cells
        .iter()
        .map(|(r, ..)| *r)
        .max()
        .unwrap_or(0);
    assert!(
        max_row_after_rows_wheel > 15,
        "wheel over rows table did not advance rows (max row = {max_row_after_rows_wheel})"
    );
}

#[test]
fn a_narrow_rows_pane_draws_rows_alone() {
    assert!((SIDE_LIST_FROM - 900.0).abs() < f32::EPSILON);
    assert!((SIDE_LIST_WIDTH - 340.0).abs() < f32::EPSILON);

    let mut live = Live::open_housing(DEFAULT_SCREEN);
    assert_eq!(live.app.drawn_grid_layout(), GridLayout::Rows);

    let grid_pane = live
        .app
        .canvas_panes()
        .pane("grid")
        .expect("first screen drew grid pane");
    assert!(
        grid_pane.body.width() < SIDE_LIST_FROM,
        "default split grid body should be < {SIDE_LIST_FROM}pt, got {}",
        grid_pane.body.width()
    );
    assert!(live.doc().grid_drawn().is_some());
    assert!(
        live.doc().column_list_drawn.is_none(),
        "narrow rows pane must not draw the side list"
    );
    assert!(live.doc().column_heading_strip.is_none());
    assert!(live.doc().grid_scale_switch.is_none());

    // Narrow NodeView::Grid below SIDE_LIST_FROM also draws rows alone without side list.
    live.click_first_grid();
    live.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1050.0, 900.0));
    live.settle();
    let narrow_node_pane = live
        .app
        .canvas_panes()
        .pane("grid")
        .expect("narrow NodeView::Grid drew grid pane");
    assert!(
        narrow_node_pane.body.width() < SIDE_LIST_FROM,
        "narrow NodeView::Grid body should be < {SIDE_LIST_FROM}pt, got {}",
        narrow_node_pane.body.width()
    );
    assert!(live.doc().grid_drawn().is_some());
    assert!(
        live.doc().column_list_drawn.is_none(),
        "narrow NodeView::Grid must not draw the side list"
    );
}

#[test]
fn a_brush_on_the_side_list_narrows_the_rows_beside_it() {
    let mut live = Live::open_housing(WIDE_SPLIT_SCREEN);
    assert_eq!(live.app.drawn_grid_layout(), GridLayout::Rows);
    assert_eq!(live.doc().grid_drawn().expect("rows").rows, 240);

    let income = live.line_of("median_income");
    live.brush(income.spark_rect, 0.30, 0.62);

    assert!(
        live.list().open_rows.is_empty(),
        "brushing side-list sparkline must not toggle line open"
    );
    let (lo, hi) = committed_interval(live.doc(), "median_income");
    let values = fixture_column("median_income");
    let inside = values.iter().filter(|v| (lo..=hi).contains(v)).count();
    assert!(inside > 0 && inside < 240);

    assert_eq!(
        live.doc().grid_drawn().expect("narrowed rows").rows,
        inside as u64,
        "rows beside side list did not narrow to selected count"
    );
    assert_eq!(
        live.doc().composed.rows,
        Some(brightfield_shell::pipeline::RowCount {
            selected: inside as u64,
            total: 240,
        })
    );

    // Also test brushing the side list in spine NodeView::Grid (1440x900).
    let mut node_live = Live::open_housing(DEFAULT_SCREEN);
    node_live.click_first_grid();
    assert_eq!(node_live.app.canvas_holds().view(), Some(NodeView::Grid));
    assert_eq!(node_live.app.drawn_grid_layout(), GridLayout::Rows);
    assert_eq!(node_live.doc().grid_drawn().expect("node rows").rows, 240);

    let node_income = node_live.line_of("median_income");
    node_live.brush(node_income.spark_rect, 0.30, 0.62);
    let (n_lo, n_hi) = committed_interval(node_live.doc(), "median_income");
    let n_inside = values.iter().filter(|v| (n_lo..=n_hi).contains(v)).count();
    assert!(n_inside > 0 && n_inside < 240);
    assert_eq!(
        node_live
            .doc()
            .grid_drawn()
            .expect("narrowed node rows")
            .rows,
        n_inside as u64,
        "NodeView::Grid rows beside side list did not narrow to selected count"
    );
}

#[test]
fn the_side_list_follows_the_documents_sort() {
    let mut live = Live::open_housing(WIDE_SPLIT_SCREEN);
    assert_eq!(live.app.drawn_grid_layout(), GridLayout::Rows);

    let initial: Vec<&str> = live
        .list()
        .lines
        .iter()
        .map(|l| l.column.as_str())
        .collect();
    assert_eq!(initial, housing_tile_order());

    // Click `name` heading directly on the side list -> updates document sort and side list order.
    let name_heading = live
        .list()
        .heading
        .headings
        .iter()
        .find(|(f, _)| *f == SortField::Name)
        .expect("Name heading")
        .1;
    live.click(name_heading.center());
    assert_eq!(
        live.app.grid_sort(),
        brightfield_shell::app::GridSort {
            field: SortField::Name,
            descending: false,
        }
    );

    let mut expected_alpha = housing_tile_order();
    expected_alpha.sort_by_key(|c| c.to_ascii_lowercase());
    let side_after_name: Vec<String> = live.list().lines.iter().map(|l| l.column.clone()).collect();
    assert_eq!(side_after_name, expected_alpha);

    // Switch to List mode -> keeps the same document sort, then sort by Median there.
    live.throw(GridLayout::List);
    assert_eq!(
        live.app.grid_sort(),
        brightfield_shell::app::GridSort {
            field: SortField::Name,
            descending: false,
        }
    );
    let median_heading = live
        .list()
        .heading
        .headings
        .iter()
        .find(|(f, _)| *f == SortField::Median)
        .expect("Median heading")
        .1;
    live.click(median_heading.center());
    let list_median_order: Vec<String> =
        live.list().lines.iter().map(|l| l.column.clone()).collect();
    assert_ne!(list_median_order, expected_alpha);

    // Switch back to Rows -> side list follows the document's new Median sort.
    live.throw(GridLayout::Rows);
    let side_median_order: Vec<String> =
        live.list().lines.iter().map(|l| l.column.clone()).collect();
    assert_eq!(side_median_order, list_median_order);

    // Also verify the side list shares the document's scale choice (`GridScale::Linear`).
    let dir = TempDir::new("side-list-scale");
    let csv = dir.0.join("skewed_side.csv");
    let mut body = String::from("baseline,skewed,other\n");
    for i in 0..80 {
        let base = 10.0 + f64::from(i);
        let skewed = match i {
            78 => 5000.0,
            79 => 10000.0,
            _ => 1.0 + f64::from(i % 4),
        };
        let other = 20.0 + f64::from(i % 10);
        body.push_str(&format!("{base:.1},{skewed:.1},{other:.1}\n"));
    }
    std::fs::write(&csv, body).expect("skewed_side csv writes");

    let mut scale_live = Live::open_path(&csv, WIDE_SPLIT_SCREEN);
    assert_eq!(scale_live.app.drawn_grid_layout(), GridLayout::Rows);
    let skewed_plot = scale_live.plot_index_of("skewed");
    assert!(
        matches!(
            scale_live.doc().composed.plots[skewed_plot]
                .scales
                .get(brightfield_render::channel::Channel::X),
            Some(Scale::Log { .. })
        ),
        "side list under Auto should resolve skewed column to Log"
    );

    // Switch to List, pick Linear, then return to Rows -> side list shares Linear.
    scale_live.throw(GridLayout::List);
    let linear_rect = scale_live
        .doc()
        .grid_scale_switch
        .as_ref()
        .expect("List header drew scale switch")
        .states
        .iter()
        .find(|(s, _)| *s == brightfield_shell::app::GridScale::Linear)
        .expect("linear option")
        .1;
    scale_live.click(linear_rect.center());
    scale_live.throw(GridLayout::Rows);
    assert_eq!(
        scale_live.app.grid_scale(),
        brightfield_shell::app::GridScale::Linear
    );
    assert!(
        matches!(
            scale_live.doc().composed.plots[skewed_plot]
                .scales
                .get(brightfield_render::channel::Channel::X),
            Some(Scale::Linear { .. })
        ),
        "side list did not share the document's remembered Linear scale"
    );
}

#[test]
fn table_list_view_at_1440x900_aligns_headers_keeps_validity_intact_and_sparklines_legible() {
    use brightfield_engine::SemanticType;
    use brightfield_render::mark::{count_scene_glyphs, count_scene_paths};
    use egui_kittest::Harness;

    hermetic_home();
    let dir = TempDir::new("list-view-1440x900");
    let csv = dir.0.join("airports_like.csv");
    let mut body =
        String::from("id,latitude,longitude,city,utc_offset,dst,__source_file,__source_part\n");
    let dst_codes = ["E", "A", "U", "S", "O", "Z", "N", "W"];
    for i in 0..500 {
        let id = i + 1;
        let lat = -45.0 + (f64::from(i % 90)) * 1.1;
        let lon = -160.0 + (f64::from(i % 160)) * 2.0;
        // 3 nulls in 500 rows -> 497/500 = 99.4% valid.
        let city = if i < 3 { "" } else { "Izmir" };
        // 23 nulls in 500 rows -> 477/500 = 95.4% valid.
        let utc = if i < 23 {
            String::new()
        } else {
            format!("{}", (i % 24) - 12)
        };
        let dst = dst_codes[i as usize % dst_codes.len()];
        let source_file = "/Users/analyst/datasets/airports.csv";
        // All-null provenance column (`__source_part` on a single CSV).
        body.push_str(&format!(
            "{id},{lat:.2},{lon:.2},{city},{utc},{dst},{source_file},\n"
        ));
    }
    std::fs::write(&csv, body).expect("airports_like csv writes");

    let mut boot = Boot::data_file(csv.to_str().expect("utf-8 path")).expect("csv boots");
    // Simulate FineType marking populated VARCHAR columns `dst` and
    // `__source_file` as `SemanticType::Unusable` (100% failed a misguessed
    // schema constraint): Brightfield falls back to storage type VARCHAR and
    // must report their non-null share (100%), not 0%.
    if let Some(source) = boot.protocol.source.as_mut() {
        for profile in &mut source.profiles {
            if matches!(profile.name.as_str(), "dst" | "__source_file") {
                profile.semantic = SemanticType::Unusable {
                    label: "geography.location.country_code".to_owned(),
                    confidence: 0.85,
                    checked: 500,
                    failed: 500,
                    first_failure: Some("not a country code".to_owned()),
                };
            }
        }
        boot.protocol.columns = source
            .profiles
            .iter()
            .map(brightfield_shell::one_step::facts_of_column)
            .collect();
    }

    // Open at 1440x900 and expand the inspector rail so the split grid pane
    // sits at the compact ~380pt width where validity percentages used to clip.
    let app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1440.0, 900.0))
        .with_pixels_per_point(1.0)
        .build_ui_state(|ui, app: &mut MeridianApp| app.draw(ui), app);
    for _ in 0..4 {
        harness.step();
    }
    let click_at = |harness: &mut Harness<'_, MeridianApp>, pos: egui::Pos2| {
        harness
            .input_mut()
            .events
            .push(egui::Event::PointerMoved(pos));
        harness.step();
        harness.input_mut().events.push(button(pos, true));
        harness.step();
        harness.input_mut().events.push(button(pos, false));
        for _ in 0..4 {
            harness.step();
        }
    };
    let inspector = brightfield_workbench::arrangement::INSPECTOR_RAIL;
    if harness.state().rail_is_collapsed(inspector) {
        let caret = harness
            .state()
            .rail_collapse_rect(inspector)
            .expect("inspector rail collapse toggle")
            .center();
        click_at(&mut harness, caret);
    }
    assert!(
        !harness.state().rail_is_collapsed(inspector),
        "inspector rail should be expanded for compact split-pane check"
    );

    // Switch the grid pane to List layout via the header switch.
    let list_btn = harness
        .state()
        .chart_doc()
        .grid_layout_switch
        .as_ref()
        .expect("grid layout switch")
        .states
        .iter()
        .find(|(s, _)| *s == GridLayout::List)
        .expect("list option")
        .1
        .center();
    click_at(&mut harness, list_btn);
    assert_eq!(harness.state().drawn_grid_layout(), GridLayout::List);

    // Capture painted shapes at 1440x900 so we can check actual rendered text
    // positions and verify zero ellipsis clipping on validity percentages.
    let ctx = harness.ctx.clone();
    let output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(DEFAULT_SCREEN),
            ..Default::default()
        },
        |ui| harness.state_mut().draw(ui),
    );
    let mut painted = Vec::new();
    for clipped in &output.shapes {
        collect_texts(&clipped.shape, &mut painted);
    }

    let doc = harness.state().chart_doc();
    let list = doc.column_list_drawn.as_ref().expect("list drawn");
    assert!(
        !list.lines.is_empty(),
        "1440x900 list view must draw column lines"
    );

    let line_by_name = |name: &str| {
        list.lines
            .iter()
            .find(|l| l.column == name)
            .unwrap_or_else(|| panic!("column {name:?} missing from list"))
    };
    let heading_of = |field: SortField| {
        list.heading
            .headings
            .iter()
            .find(|(f, _)| *f == field)
            .unwrap_or_else(|| panic!("heading {field:?} missing"))
            .1
    };

    // 1. Every column header aligns vertically with its corresponding cell column,
    //    and the `example` switch sits directly above the sparkline column.
    let sample_line = line_by_name("city");
    let index_h = heading_of(SortField::Index);
    let name_h = heading_of(SortField::Name);
    let valid_h = heading_of(SortField::Valid);
    let median_h = heading_of(SortField::Median);
    let range_h = heading_of(SortField::Range);
    let example_sw = list
        .example_switch
        .expect("1440x900 list view draws the example switch over the sparkline column");

    assert!(
        (index_h.left() - sample_line.index_rect.left()).abs() < 0.5
            && index_h.right() <= sample_line.name_rect.left(),
        "index heading {index_h:?} must align with index/glyph columns before {:?}",
        sample_line.name_rect
    );
    assert!(
        (name_h.left() - sample_line.name_rect.left()).abs() < 0.5
            && (name_h.right() - sample_line.name_rect.right()).abs() < 0.5,
        "name heading {name_h:?} must match name cell column {:?}",
        sample_line.name_rect
    );
    assert!(
        example_sw.left() >= sample_line.spark_rect.left() - 0.5
            && example_sw.right() <= sample_line.spark_rect.right() + 0.5
            && example_sw.left() >= name_h.right()
            && example_sw.right() <= valid_h.left(),
        "example switch {example_sw:?} must sit inside sparkline column {:?} between name and valid",
        sample_line.spark_rect
    );
    assert!(
        (valid_h.left() - sample_line.valid_rect.left()).abs() < 0.5
            && (valid_h.right() - sample_line.valid_rect.right()).abs() < 0.5,
        "valid heading {valid_h:?} must match valid cell column {:?}",
        sample_line.valid_rect
    );
    assert!(
        (median_h.left() - sample_line.median_rect.left()).abs() < 0.5
            && (median_h.right() - sample_line.median_rect.right()).abs() < 0.5,
        "median heading {median_h:?} must match median cell column {:?}",
        sample_line.median_rect
    );
    assert!(
        (range_h.left() - sample_line.range_rect.left()).abs() < 0.5
            && (range_h.right() - sample_line.range_rect.right()).abs() < 0.5,
        "range heading {range_h:?} must match range cell column {:?}",
        sample_line.range_rect
    );

    // Also verify the actual painted heading glyphs sit inside each column's
    // horizontal span (catching any right/left text-placement drift).
    for (word, col_rect) in [
        ("index", index_h),
        ("name", name_h),
        ("example", sample_line.spark_rect),
        ("valid", valid_h),
        ("median", median_h),
        ("range", range_h),
    ] {
        let found = painted.iter().find(|(t, r)| {
            t == word
                && list.heading.rect.intersects(*r)
                && r.left() >= col_rect.left() - 0.5
                && r.right() <= col_rect.right() + 0.5
        });
        assert!(
            found.is_some(),
            "painted heading {word:?} not aligned inside column {col_rect:?}; heading texts: {:?}",
            painted
                .iter()
                .filter(|(_, r)| list.heading.rect.intersects(*r))
                .collect::<Vec<_>>()
        );
    }

    // 2. Validity percentages render intact without ellipsis clipping (99.4%, 95.4%).
    for (col_name, expected) in [("city", "99.4%"), ("utc_offset", "95.4%")] {
        let line = line_by_name(col_name);
        assert_eq!(line.valid_text, expected);
        let valid_painted: Vec<&str> = painted
            .iter()
            .filter(|(_, r)| line.valid_rect.intersects(*r))
            .map(|(t, _)| t.as_str())
            .collect();
        assert!(
            valid_painted.contains(&expected),
            "{col_name} valid cell {:?} painted {:?} instead of intact {expected:?}",
            line.valid_rect,
            valid_painted
        );
        assert!(
            valid_painted
                .iter()
                .all(|t| !t.contains("...") && !t.contains('\u{2026}')),
            "{col_name} valid cell clipped with ellipsis: {valid_painted:?}"
        );
    }

    // 3. Populated text columns with Unusable FineType guesses report 100%
    //    valid (not 0%), while truly all-null columns still report 0%.
    for col_name in ["dst", "__source_file"] {
        let line = line_by_name(col_name);
        assert_eq!(
            line.valid_text, "100%",
            "populated text column {col_name:?} must report 100% valid, got {:?}",
            line.valid_text
        );
        assert!(
            painted
                .iter()
                .any(|(t, r)| t == "100%" && line.valid_rect.intersects(*r)),
            "populated text column {col_name:?} did not paint 100% in {:?}",
            line.valid_rect
        );
    }
    assert_eq!(
        line_by_name("__source_part").valid_text,
        "0%",
        "all-null column must still report 0% valid"
    );

    // 4. Categorical mini-charts draw bars with zero overlapping text labels
    //    inside compact sparkline cells, while opening the row restores labels.
    assert!(
        list.tiles_drawn.iter().any(|c| c == "dst"),
        "dst categorical column must draw a live sparkline tile: {:?}",
        list.tiles_drawn
    );
    let spark_paths = count_scene_paths(&doc.composed.scene);
    let spark_glyphs = count_scene_glyphs(&doc.composed.scene);

    // Toggle `example` on so no sparklines are composed, establishing the exact
    // hero-only baseline path and glyph counts for the same 1440x900 frame.
    let example_center = example_sw.center();
    click_at(&mut harness, example_center);
    let ex_doc = harness.state().chart_doc();
    let ex_list = ex_doc.column_list_drawn.as_ref().expect("examples list");
    assert!(
        ex_list.examples,
        "clicking example switch toggles examples on"
    );
    assert!(
        ex_list.tiles_drawn.is_empty(),
        "examples mode composes no sparkline tiles"
    );
    let base_paths = count_scene_paths(&ex_doc.composed.scene);
    let base_glyphs = count_scene_glyphs(&ex_doc.composed.scene);
    assert!(
        spark_paths >= base_paths + 8,
        "sparklines (including dst's 8 categorical bars) must draw bar paths: spark={spark_paths}, base={base_paths}"
    );
    assert_eq!(
        spark_glyphs, base_glyphs,
        "categorical sparklines must add zero text glyphs inside compact sparkline boxes (spark={spark_glyphs}, base={base_glyphs})"
    );

    // Toggle `example` back off and open `dst`'s full chart row: full mode
    // restores the categorical chart's axes and in-bar count labels, proving
    // the zero-glyph sparkline assertion above is non-vacuous.
    let example_center = ex_list
        .example_switch
        .expect("example switch visible")
        .center();
    click_at(&mut harness, example_center);
    let dst_click = harness
        .state()
        .chart_doc()
        .column_list_drawn
        .as_ref()
        .expect("list restored")
        .lines
        .iter()
        .find(|l| l.column == "dst")
        .expect("dst line")
        .name_rect
        .center();
    click_at(&mut harness, dst_click);
    let opened_doc = harness.state().chart_doc();
    let opened_list = opened_doc
        .column_list_drawn
        .as_ref()
        .expect("opened list drawn");
    assert!(
        opened_list.open_rows.iter().any(|r| r.column == "dst"),
        "clicking dst opens its full chart row"
    );
    assert!(
        count_scene_glyphs(&opened_doc.composed.scene) > base_glyphs,
        "opened dst chart row must restore text labels in full mode"
    );
    assert_eq!(
        brightfield_shell::text_ink::collision_report(&harness.ctx, "table list view 1440x900"),
        None
    );
}
