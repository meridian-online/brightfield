//! **A chart its selection leaves with no rows keeps its place**, with the
//! axes, panels and legend it draws without that selection, and no marks.
//!
//! Each case reads the emptied plot against the same plot before the
//! selection, so an axis that came from anywhere but the unfiltered rows, or a
//! mark drawn from them, fails.

use brightfield_engine::coordinator::Interaction;
use brightfield_engine::SqlPredicate;
use brightfield_render::channel::Channel;
use brightfield_render::mark::count_scene_paths;
use brightfield_shell::legend::LegendSpec;
use brightfield_shell::pipeline::{Composed, LiveDashboard};
use brightfield_spec::analysis::ComponentPath;
use brightfield_sql::ir::ScalarValue;

/// A scatter to brush, and beside it the plot under test. `SELECTION` is the
/// selection's own settings and `DETAIL` the second plot's marks.
const PAGE: &str = r"
params:
  brush: { SELECTION }
data:
  readings:
    - { site: Alder, temp: 2,  load: 30, wing: east }
    - { site: Birch, temp: 6,  load: 18, wing: west }
    - { site: Cedar, temp: 10, load: 45, wing: east }
    - { site: Elm,   temp: 18, load: 12, wing: west }
hconcat:
  - plot:
      - mark: dot
        data: { from: readings }
        x: temp
        y: load
      - select: intervalX
        as: $brush
    width: 320
    height: 240
  - plot:
DETAIL
    width: 320
    height: 240
";

const DOTS: &str = r"
      - mark: dot
        data: { from: readings, filterBy: $brush }
        x: temp
        y: load
";

fn page(selection: &str, detail: &str) -> LiveDashboard {
    let source = PAGE
        .replace("SELECTION", selection)
        .replace("DETAIL", detail.trim_matches('\n'));
    LiveDashboard::load_str(&source, None).expect("the page loads")
}

/// Brush `temp` from the first plot, or from `root/menu` on a page of one.
fn brush(live: &mut LiveDashboard, from: &str, lo: f64, hi: f64) -> Result<Composed, String> {
    live.apply(Interaction::Select {
        name: "brush".to_string(),
        contributor: ComponentPath(from.to_string()),
        predicate: SqlPredicate::Interval {
            column: "temp".to_string(),
            lo: ScalarValue::Float(lo),
            hi: ScalarValue::Float(hi),
            meta: None,
        },
    })
}

/// The page's ink. A brush draws its band in as many paths wherever it sits,
/// so two brushed pages differ by their marks alone.
fn paths(composed: &Composed) -> usize {
    count_scene_paths(&composed.scene)
}

/// Every row of `temp`.
const EVERY_ROW: (f64, f64) = (0.0, 20.0);

/// Between two rows of `temp`, so the brush holds none.
const BETWEEN_ROWS: (f64, f64) = (11.0, 12.0);

#[test]
fn a_brush_that_holds_no_rows_leaves_every_kind_of_chart_its_frame() {
    let cases = [
        ("dot", DOTS),
        (
            "coloured dot",
            r"
      - mark: dot
        data: { from: readings, filterBy: $brush }
        x: temp
        y: load
        fill: wing
      - legend: color
",
        ),
        (
            "line",
            r"
      - mark: lineY
        data: { from: readings, filterBy: $brush }
        x: temp
        y: load
",
        ),
        (
            "bar",
            r"
      - mark: barY
        data: { from: readings, filterBy: $brush }
        x: site
        y: load
",
        ),
        (
            "histogram",
            r"
      - mark: rectY
        data: { from: readings, filterBy: $brush }
        x: { bin: load }
        y: { count: }
",
        ),
        (
            "small multiples",
            r"
      - mark: dot
        data: { from: readings, filterBy: $brush }
        x: temp
        y: load
        fx: wing
",
        ),
        (
            "two layers",
            r"
      - mark: lineY
        data: { from: readings, filterBy: $brush }
        x: temp
        y: load
      - mark: dot
        data: { from: readings, filterBy: $brush }
        x: temp
        y: load
",
        ),
    ];
    for (name, detail) in cases {
        let mut live = page("select: crossfilter", detail);
        let whole = live.present().expect("the page draws");
        assert_eq!(whole.plots.len(), 2, "{name}: both plots draw at rest");

        let (lo, hi) = EVERY_ROW;
        let held = brush(&mut live, "root/hconcat[0]", lo, hi).expect("the page draws");
        let (lo, hi) = BETWEEN_ROWS;
        let emptied = brush(&mut live, "root/hconcat[0]", lo, hi).expect("the page draws");
        assert_eq!(
            emptied.plots.len(),
            2,
            "{name}: the emptied chart was dropped"
        );
        let (before, after) = (&whole.plots[1], &emptied.plots[1]);
        assert!(
            before.scales.get(Channel::X).is_some() && before.scales.get(Channel::Y).is_some(),
            "{name}: the chart has axes to keep"
        );
        for channel in [Channel::X, Channel::Y, Channel::Fill] {
            assert_eq!(
                format!("{:?}", after.scales.get(channel)),
                format!("{:?}", before.scales.get(channel)),
                "{name}: {channel:?} moved"
            );
        }
        assert_eq!(after.rect, before.rect, "{name}: the chart moved");
        assert_eq!(
            LegendSpec::of_plot(after),
            LegendSpec::of_plot(before),
            "{name}: the legend changed"
        );
        assert!(
            paths(&emptied) < paths(&held),
            "{name}: rows outside the brush were drawn"
        );

        let restored = live
            .apply(Interaction::ClearSelect {
                name: "brush".to_string(),
                contributor: ComponentPath("root/hconcat[0]".to_string()),
            })
            .expect("the page draws");
        assert_eq!(
            paths(&restored),
            paths(&whole),
            "{name}: the marks came back"
        );
    }
}

/// The scatter's four dots, and nothing else, leave the page.
#[test]
fn an_emptied_scatter_loses_its_dots_and_nothing_else() {
    let mut live = page("select: crossfilter", DOTS);
    let (lo, hi) = EVERY_ROW;
    let held = brush(&mut live, "root/hconcat[0]", lo, hi).expect("the page draws");
    let (lo, hi) = BETWEEN_ROWS;
    let emptied = brush(&mut live, "root/hconcat[0]", lo, hi).expect("the page draws");
    assert_eq!(paths(&held) - paths(&emptied), 4);
}

/// A chart alone on its page is not a page that failed to draw.
#[test]
fn a_page_of_one_chart_keeps_it() {
    let source = r"
params:
  brush: { select: intersect }
data:
  readings:
    - { temp: 2, load: 30 }
    - { temp: 18, load: 12 }
plot:
  - mark: dot
    data: { from: readings, filterBy: $brush }
    x: temp
    y: load
";
    let mut live = LiveDashboard::load_str(source, None).expect("the page loads");
    live.present().expect("the page draws");
    let (lo, hi) = BETWEEN_ROWS;
    let emptied = brush(&mut live, "root/menu", lo, hi).expect("the page still draws");
    assert_eq!(emptied.plots.len(), 1);
}

/// The selection is not what empties a chart whose table has no rows, so there
/// is no frame to stand in and the chart is left off, as it is with no brush.
#[test]
fn a_chart_over_a_table_with_no_rows_is_still_left_off() {
    let source = r#"
params:
  brush: { select: crossfilter }
data:
  readings:
    - { temp: 2, load: 30 }
  none: { query: "SELECT 1.0 AS temp, 2.0 AS load WHERE false" }
hconcat:
  - plot:
      - mark: dot
        data: { from: readings }
        x: temp
        y: load
      - select: intervalX
        as: $brush
  - plot:
      - mark: dot
        data: { from: none, filterBy: $brush }
        x: temp
        y: load
"#;
    let mut live = LiveDashboard::load_str(source, None).expect("the page loads");
    assert_eq!(live.present().expect("the page draws").plots.len(), 1);
    let emptied = brush(&mut live, "root/hconcat[0]", 0.0, 5.0).expect("the page draws");
    assert_eq!(emptied.plots.len(), 1);
}

/// A selection written `empty: true` holds no rows until something is
/// selected, and the chart it filters is on the page from the start.
#[test]
fn a_page_whose_selection_starts_empty_composes_both_plots() {
    let mut live = page("select: intersect, empty: true", DOTS);
    let composed = live.present().expect("the page draws");
    assert_eq!(composed.plots.len(), 2);
    for channel in [Channel::X, Channel::Y] {
        assert!(composed.plots[1].scales.get(channel).is_some());
    }
}
