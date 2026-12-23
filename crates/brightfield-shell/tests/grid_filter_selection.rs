//! **A filter typed in a dashboard's grid filters the dashboard's charts.**
//!
//! Brushing a chart already narrows the grid. These tests hold the other
//! direction: a condition applied to the grid through
//! `ChartDoc::apply_grid_view` is published into the document's crossfilter
//! selection, so every chart narrows to the rows the grid shows, an empty
//! match draws the charts' empty state rather than an error banner, and
//! clearing the condition puts the whole table back.
//!
//! Driven over California Housing, written from the committed copy of its
//! source the way `tests/region_gate.rs` writes it, so nothing here reaches
//! the network.

use crate::support::shipped_protocol;

use brightfield_engine::coordinator::Interaction;
use brightfield_engine::RowsView;
use brightfield_engine::SqlPredicate;
use brightfield_shell::app::GRID_CONTRIBUTOR;
use brightfield_shell::data_file;
use brightfield_shell::pipeline::RowCount;
use brightfield_shell::starts::{self, Opened};
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::layout::{PlotAxis, ScaleType};
use brightfield_workbench::channel::ShelfChannel;

const WHOLE_TABLE: u64 = 20_640;

/// The generated dashboard's one selection.
const SEL: &str = brightfield_shell::dashboard::SELECTION;

fn grid() -> ComponentPath {
    ComponentPath(GRID_CONTRIBUTOR.to_string())
}

/// The data file the California Housing start writes, as a path, under a config
/// directory named after this target: `CARGO_TARGET_TMPDIR` is one folder for
/// every test target in the crate, and two targets in processes running at once
/// must not write or remove each other's start files. `region_gate.rs` says
/// which two did.
fn housing_file() -> std::path::PathBuf {
    std::env::set_var(
        brightfield_shell::startup::CONFIG_DIR_VAR,
        std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join("grid_filter_selection")
            .join("config"),
    );
    let data = starts::find(starts::CALIFORNIA_HOUSING)
        .and_then(|start| start.data.as_ref())
        .expect("California Housing is a data start");
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/houses.zip");
    let fetched = brightfield_shell::remote::Fetched::stand_in(&[(data.url, &source)])
        .expect("stand in for the archive");
    match starts::load_with(starts::CALIFORNIA_HOUSING, fetched).expect("write the data file") {
        Opened::File(path) => path,
        _ => panic!("California Housing opens as a data file"),
    }
}

/// How many rows of `path` meet `condition`, asked of DuckDB directly.
fn rows_meeting(path: &std::path::Path, condition: &str) -> u64 {
    let conn = duckdb::Connection::open_in_memory().expect("open DuckDB");
    let n: i64 = conn
        .query_row(
            &format!("SELECT count(*) FROM read_parquet(?) WHERE {condition}"),
            [path.display().to_string()],
            |row| row.get(0),
        )
        .expect("count the matching rows");
    u64::try_from(n).expect("a count is not negative")
}

fn open() -> (std::path::PathBuf, brightfield_shell::app::ChartDoc) {
    let path = housing_file();
    let opened = data_file::open(path.to_str().expect("utf-8 path")).expect("open the data file");
    let mut doc = brightfield_shell::app::ChartDoc::headless(opened.composed);
    doc.attach_live(opened.live);
    (path, doc)
}

fn view(condition: &str) -> RowsView {
    RowsView {
        condition: Some(condition.into()),
        ..RowsView::default()
    }
}

fn charts_hold(doc: &brightfield_shell::app::ChartDoc) -> u64 {
    doc.composed
        .rows
        .as_ref()
        .map(|RowCount { selected, .. }| *selected)
        .expect("the map tile reports its rows")
}

#[test]
fn a_typed_filter_in_the_grid_filters_the_dashboards_charts() {
    let (path, mut doc) = open();
    assert_eq!(charts_hold(&doc), WHOLE_TABLE, "the dashboard opens whole");
    let want = rows_meeting(&path, "housing_median_age > 28");
    assert!(0 < want && want < WHOLE_TABLE, "the condition must narrow");

    doc.apply_grid_view(view("housing_median_age > 28"));

    assert_eq!(
        charts_hold(&doc),
        want,
        "the map still counts the rows the grid filtered out"
    );
    assert!(
        doc.chart_fault().is_none(),
        "a filter that binds is no fault"
    );
}

#[test]
fn a_typed_filter_that_matches_nothing_draws_the_charts_empty_not_an_error() {
    let (path, mut doc) = open();
    assert_eq!(rows_meeting(&path, "housing_median_age > 280"), 0);

    doc.apply_grid_view(view("housing_median_age > 280"));

    assert_eq!(
        charts_hold(&doc),
        0,
        "no row matches, so the map holds none"
    );
    assert!(
        doc.chart_fault().is_none(),
        "an empty match raised a banner: {:?}",
        doc.chart_fault().map(|f| (f.title, f.detail))
    );
}

#[test]
fn clearing_the_typed_filter_restores_the_charts() {
    let (_path, mut doc) = open();
    doc.apply_grid_view(view("housing_median_age > 28"));
    assert!(charts_hold(&doc) < WHOLE_TABLE);

    doc.apply_grid_view(RowsView::default());

    assert_eq!(charts_hold(&doc), WHOLE_TABLE);
    assert!(
        doc.held_clause(SEL, &grid()).is_none(),
        "the grid's clause is still held after its condition was cleared"
    );
}

/// Recording the grid's condition as a step empties the grid's where field,
/// and the charts follow it.
#[test]
fn recording_the_grid_condition_lets_the_charts_follow_the_empty_where_field() {
    let (_path, mut doc) = open();
    doc.apply_grid_view(view("housing_median_age > 28"));
    assert!(charts_hold(&doc) < WHOLE_TABLE);

    doc.mark_grid_condition_recorded("kept_step".to_string());

    assert_eq!(charts_hold(&doc), WHOLE_TABLE, "the charts stayed filtered");
    assert!(doc.held_clause(SEL, &grid()).is_none());
}

/// A rebuilt page starts with an empty session; the grid still shows its
/// condition, so the charts must still be narrowed.
#[test]
fn a_rebuilt_page_keeps_the_charts_narrowed_to_what_the_grid_shows() {
    let (path, mut doc) = open();
    let want = rows_meeting(&path, "housing_median_age > 28");
    doc.apply_grid_view(view("housing_median_age > 28"));

    assert!(
        doc.set_plot_scale(0, PlotAxis::Y, ScaleType::Log),
        "the rebuild-triggering change was refused"
    );

    assert_eq!(
        charts_hold(&doc),
        want,
        "the rebuild dropped the grid's clause"
    );
}

/// A grid-only filter is not a selection somebody made, so the grid's foot
/// does not say the rows are under one.
#[test]
fn a_grid_only_filter_is_not_counted_as_a_selection() {
    let (_path, mut doc) = open();
    doc.apply_grid_view(view("housing_median_age > 28"));
    assert!(
        !doc.live_dashboard().expect("live").rows_narrowed(),
        "the grid's own clause was counted as a selection"
    );
}

fn brush_hero(doc: &mut brightfield_shell::app::ChartDoc) {
    let hero = ComponentPath(doc.composed.plots[0].path.clone());
    assert!(doc.apply_interaction(Interaction::Select {
        name: SEL.to_string(),
        contributor: hero,
        predicate: SqlPredicate::Interval {
            column: "median_income".to_string(),
            lo: brightfield_sql::ir::ScalarValue::Float(2.0),
            hi: brightfield_sql::ir::ScalarValue::Float(4.0),
            meta: None,
        },
    }));
}

const BRUSH: &str = "median_income >= 2.0 AND median_income <= 4.0";

/// Clear-selection retracts the brush and leaves the grid's filter; clearing
/// the grid leaves the brush.
#[test]
fn the_brush_and_the_grid_filter_are_cleared_each_by_its_own_owner() {
    let (path, mut doc) = open();
    brush_hero(&mut doc);
    doc.apply_grid_view(view("housing_median_age > 28"));
    assert_eq!(
        charts_hold(&doc),
        rows_meeting(&path, &format!("({BRUSH}) AND housing_median_age > 28"))
    );

    doc.clear_selection();
    assert_eq!(
        charts_hold(&doc),
        rows_meeting(&path, "housing_median_age > 28"),
        "clear-selection took the grid's filter with the brush"
    );

    brush_hero(&mut doc);
    doc.apply_grid_view(RowsView::default());
    assert_eq!(
        charts_hold(&doc),
        rows_meeting(&path, BRUSH),
        "clearing the grid took the brush with it"
    );
}

/// A refused gesture, then a good pick under a grid filter: the page drawn is
/// new and the fault belonged to the last one.
#[test]
fn a_good_pick_under_a_grid_filter_clears_the_last_refusal() {
    let (_path, mut doc) = open();
    doc.apply_grid_view(view("housing_median_age > 28"));
    assert!(!doc.preview_shelf_column(0, ShelfChannel::X, "no_such_column", &[]));
    assert!(doc.chart_fault().is_some(), "the refusal left no fault");

    assert!(doc.set_plot_scale(0, PlotAxis::Y, ScaleType::Log));

    assert!(
        doc.chart_fault().is_none(),
        "the old refusal is still over the new page"
    );
}

/// The same with no grid filter: nothing is published after the rebuild, so
/// the rebuild itself must clear the refusal.
#[test]
fn a_good_pick_with_no_grid_filter_clears_the_last_refusal() {
    let (_path, mut doc) = open();
    assert!(!doc.preview_shelf_column(0, ShelfChannel::X, "no_such_column", &[]));
    assert!(doc.chart_fault().is_some(), "the refusal left no fault");

    assert!(doc.set_plot_scale(0, PlotAxis::Y, ScaleType::Log));

    assert!(
        doc.chart_fault().is_none(),
        "the old refusal is still over the new page"
    );
}

// ---------------------------------------------------------------------------
// How many times a rebuilt page composes
// ---------------------------------------------------------------------------

/// Two linked plots over eight rows, `fixed` a line of the first plot's
/// attributes.
fn linked_page(fixed: &str) -> brightfield_shell::app::ChartDoc {
    let source = format!(
        r"
params:
  sel: {{ select: crossfilter }}
data:
  t:
    - {{ x: 1, y: 10 }}
    - {{ x: 2, y: 20 }}
    - {{ x: 3, y: 30 }}
    - {{ x: 4, y: 40 }}
    - {{ x: 5, y: 50 }}
    - {{ x: 6, y: 60 }}
    - {{ x: 7, y: 70 }}
    - {{ x: 8, y: 80 }}
vconcat:
- plot:
  - mark: dot
    data: {{ from: t, filterBy: $sel }}
    x: x
    y: y
  {fixed}
- plot:
  - mark: line
    data: {{ from: t, filterBy: $sel }}
    x: x
    y: y
"
    );
    let mut live = brightfield_shell::pipeline::LiveDashboard::load_str(&source, None)
        .expect("the page loads");
    let composed = live.present().expect("the page draws");
    let mut doc = brightfield_shell::app::ChartDoc::headless(composed);
    doc.attach_live(live);
    doc
}

/// How many pages the session behind `doc` has composed, and how many queries
/// it has run.
fn work(doc: &brightfield_shell::app::ChartDoc) -> (usize, usize) {
    let live = doc.live_dashboard().expect("live");
    (live.composes(), live.executes())
}

/// The x domain the first plot is held at.
fn pinned_x(
    doc: &brightfield_shell::app::ChartDoc,
) -> Option<brightfield_render::scale::PinnedDomain> {
    let path = &doc.composed.plots[0].path;
    doc.live_dashboard()
        .expect("live")
        .pins()
        .get(path)
        .and_then(|pin| pin.x.clone())
}

/// A page rebuilt under a typed grid filter composes once, already narrowed,
/// and runs no more queries than the same rebuild with no filter.
#[test]
fn a_rebuild_under_a_grid_filter_composes_once() {
    let mut plain = linked_page("");
    assert!(plain.set_plot_scale(0, PlotAxis::Y, ScaleType::Log));
    let unfiltered = work(&plain);
    assert_eq!(unfiltered.0, 1, "a rebuild with no filter composes once");

    let mut doc = linked_page("");
    doc.apply_grid_view(view("x > 5"));
    assert!(doc.set_plot_scale(0, PlotAxis::Y, ScaleType::Log));

    assert_eq!(mark_rows(&mut doc, 0), 3, "the rebuild dropped the filter");
    assert!(doc.held_clause(SEL, &grid()).is_some());
    assert_eq!(
        doc.live_dashboard().expect("live").composes(),
        1,
        "the filter was published over a page already drawn"
    );

    // Counted again on a page `mark_rows` has not queried.
    let mut doc = linked_page("");
    doc.apply_grid_view(view("x > 5"));
    assert!(doc.set_plot_scale(0, PlotAxis::Y, ScaleType::Log));
    assert_eq!(work(&doc), unfiltered);
}

/// The same for a preview whose page loads on the shelf's worker, and a filter
/// changed while it loads is the one the landed page is drawn under.
#[test]
fn a_worker_preview_under_a_grid_filter_composes_once() {
    let land = |doc: &mut brightfield_shell::app::ChartDoc| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !doc.poll_shelf_load() {
            assert!(std::time::Instant::now() < deadline, "no page landed");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    let mut doc = linked_page("");
    doc.set_shelf_pages_on_a_worker(true);
    doc.apply_grid_view(view("x > 5"));
    assert!(doc.preview_shelf_mark(0, brightfield_spec::vocab::MarkKind::Line, &[]));
    land(&mut doc);
    assert_eq!(work(&doc).0, 1, "the landed page was composed again");
    assert_eq!(mark_rows(&mut doc, 0), 3);

    assert!(doc.preview_shelf_mark(0, brightfield_spec::vocab::MarkKind::AreaY, &[]));
    doc.apply_grid_view(view("x > 6"));
    land(&mut doc);
    assert_eq!(
        mark_rows(&mut doc, 0),
        2,
        "the page kept the filter it was asked for under"
    );

    assert!(doc.preview_shelf_mark(0, brightfield_spec::vocab::MarkKind::Line, &[]));
    doc.apply_grid_view(RowsView::default());
    land(&mut doc);
    assert_eq!(mark_rows(&mut doc, 0), 8, "a cleared filter came back");
    assert!(doc.held_clause(SEL, &grid()).is_none());
}

/// `xDomain: Fixed` holds the axis at what the plot's first composite drew. A
/// rebuild under a filter still takes it from the whole table, so clearing the
/// filter does not leave the axis cut to the rows it kept.
#[test]
fn a_rebuild_under_a_grid_filter_keeps_a_fixed_axis_on_the_whole_table() {
    let mut plain = linked_page("xDomain: Fixed");
    assert!(plain.set_plot_scale(0, PlotAxis::Y, ScaleType::Log));
    let whole = pinned_x(&plain);
    assert!(whole.is_some(), "a fixed axis is pinned");

    let mut doc = linked_page("xDomain: Fixed");
    doc.apply_grid_view(view("x > 5"));
    assert!(doc.set_plot_scale(0, PlotAxis::Y, ScaleType::Log));

    assert_eq!(pinned_x(&doc), whole, "the axis was fixed to the filter");
    assert_eq!(mark_rows(&mut doc, 0), 3, "the rebuild dropped the filter");
}

/// A condition the engine refuses does not refuse the edit made under it: the
/// rebuilt page is drawn whole and the refusal is the filter's.
#[test]
fn a_rebuild_under_a_refused_grid_filter_still_draws_the_page() {
    let mut doc = linked_page("");
    doc.apply_grid_view(view("no_such_column > 5"));
    assert!(doc.chart_fault().is_some(), "the condition was not refused");

    assert!(
        doc.set_plot_scale(0, PlotAxis::Y, ScaleType::Log),
        "the filter's refusal refused the edit"
    );

    assert!(doc.chart_fault().is_some(), "the refusal went unsaid");
    assert!(!doc.composed.plots.is_empty(), "no page is drawn");
}

// ---------------------------------------------------------------------------
// The Palmer Penguins panel
// ---------------------------------------------------------------------------

/// The rows of mark `mark`'s step at the current selection state, at the
/// plot's audience: counted before any aggregation, so a binned bar counts
/// the rows it bins, not its bins.
fn mark_rows(doc: &mut brightfield_shell::app::ChartDoc, mark: usize) -> u64 {
    doc.live_coordinator()
        .expect("a live document")
        .session()
        .step_rows_count(mark, brightfield_sql::emit::RowsAudience::Plot)
        .expect("the mark counts")
}

/// The sum of the count column mark `mark` of `doc` draws: how many rows a
/// binned `count` mark stacks up across its bins.
fn counted(doc: &mut brightfield_shell::app::ChartDoc, mark: usize) -> f64 {
    use arrow::array::{Array, Float64Array};
    doc.live_coordinator()
        .expect("a live document")
        .chart_rows(mark)
        .expect("the mark queries")
        .iter()
        .map(|batch| {
            let column = batch
                .column_by_name("__bf_count")
                .expect("a count mark draws a count column");
            let counts = column
                .as_any()
                .downcast_ref::<Float64Array>()
                .expect("the count is a double");
            (0..counts.len())
                .filter(|&i| counts.is_valid(i))
                .map(|i| counts.value(i))
                .sum::<f64>()
        })
        .sum()
}

/// **A filter typed in the Palmer Penguins panel's grid narrows its scatter
/// and its histogram, and leaves their grey ghost layers whole.** The panel's
/// story rests on comparing the penguins picked against all of them, so a
/// typed `species = 'Gentoo'` must take the coloured points and the coloured
/// bars down to the Gentoo rows while the grey layers behind them keep every
/// penguin.
///
/// Booted through the start's own boot, which runs its bundled Protocol and
/// opens its panel beside its grid, as a click on its card does.
#[test]
fn a_typed_grid_filter_narrows_the_penguins_panel_and_keeps_its_ghosts_whole() {
    std::env::set_var(
        brightfield_shell::startup::CONFIG_DIR_VAR,
        std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join("grid_filter_selection")
            .join("config"),
    );
    let csv = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/starts/palmer-penguins/data/penguins.csv"),
    )
    .expect("the bundled penguins");
    let every = u64::try_from(csv.lines().skip(1).count()).expect("a count");
    let gentoo = u64::try_from(
        csv.lines()
            .skip(1)
            .filter(|line| line.split(',').next() == Some("Gentoo"))
            .count(),
    )
    .expect("a count");
    assert!(0 < gentoo && gentoo < every, "the condition must narrow");

    let start = starts::find(starts::PALMER_PENGUINS).expect("Palmer Penguins ships");
    let boot = shipped_protocol::boot_offline(start).expect("the Penguins start boots");
    let mut app = brightfield_shell::window::MeridianApp::headless_with_layout(
        boot,
        brightfield_shell::startup::default_layout(),
        brightfield_shell::design::Mode::Light,
    );
    let doc = app.chart_doc_mut();
    // The panel's marks in spec order: the scatter's grey layer and its
    // filtered layer, then the histogram's.
    let (scatter_ghost, scatter, histogram_ghost, histogram) = (0, 1, 2, 3);
    for mark in [scatter_ghost, scatter, histogram_ghost, histogram] {
        assert_eq!(mark_rows(doc, mark), every, "mark {mark} opens narrowed");
    }
    let ghost_bars = counted(doc, histogram_ghost);
    assert_eq!(
        counted(doc, histogram),
        ghost_bars,
        "the histogram opens narrowed"
    );

    doc.apply_grid_view(view("species = 'Gentoo'"));

    assert!(
        doc.chart_fault().is_none(),
        "a filter that binds is no fault"
    );
    assert_eq!(
        mark_rows(doc, scatter),
        gentoo,
        "the scatter still draws penguins the grid filtered out"
    );
    assert_eq!(
        mark_rows(doc, histogram),
        gentoo,
        "the histogram still counts penguins the grid filtered out"
    );
    assert!(
        counted(doc, histogram) < ghost_bars,
        "the histogram's bars did not come down"
    );
    assert_eq!(
        mark_rows(doc, scatter_ghost),
        every,
        "the scatter's grey layer narrowed with the filter"
    );
    assert_eq!(
        mark_rows(doc, histogram_ghost),
        every,
        "the histogram's grey layer narrowed with the filter"
    );
    assert_eq!(
        counted(doc, histogram_ghost),
        ghost_bars,
        "the histogram's grey bars moved with the filter"
    );
}
