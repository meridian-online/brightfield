//! **A plot's `fx` and `fy` settings place, order and name its small charts.**
//!
//! Where the panels stand is compared with what Observable Plot drew
//! (`data/plot_reference/facets.json`). What the settings draw beside them is
//! read back off the scene: each run of glyphs by its place, and each path by
//! the points it is made of.

use std::sync::Arc;

use arrow::array::{Float64Array, StringArray};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;
use brightfield_render::channel::ChannelMap;
use brightfield_render::facet::{FacetGrid, FacetValues, HeldPanels, MeasuredFacets};
use brightfield_render::ink::ChartInk;
use brightfield_render::layout::{ChartLayout, Margins};
use brightfield_render::mark::{default_renderers, find_renderer};
use brightfield_render::scale::{ColourOverride, PinnedDomains};
use brightfield_render::scene::{
    draw_plot, small_charts, ChartData, PlotOptions, UnsampledDomains,
};
use brightfield_render::title::ResolvedTitles;
use brightfield_spec::ast::PlotNode;
use brightfield_spec::layout::{
    collect_plot_nodes, read_axes_settings, read_facet_settings, resolve_fixed_domains, AxisEnds,
    AxisReverse, FixedDomains,
};
use brightfield_spec::{parse_spec, Format, Spec};
use serde_json::Value;

/// One row for each of `keys`, at a place of its own: `j` is `p` in the first
/// half of them and `q` in the rest.
fn rows(keys: &[&str]) -> RecordBatch {
    let places: Vec<f64> = (0..keys.len()).map(|i| i as f64).collect();
    let schema = Schema::new(vec![
        Field::new("x", DataType::Float64, true),
        Field::new("y", DataType::Float64, true),
        Field::new("k", DataType::Utf8, true),
        Field::new("j", DataType::Utf8, true),
    ]);
    let halves: Vec<&str> = (0..keys.len())
        .map(|i| if i * 2 < keys.len() { "p" } else { "q" })
        .collect();
    RecordBatch::try_new(
        Arc::new(schema),
        vec![
            Arc::new(Float64Array::from(places.clone())),
            Arc::new(Float64Array::from(places)),
            Arc::new(StringArray::from(keys.to_vec())),
            Arc::new(StringArray::from(halves)),
        ],
    )
    .expect("a batch")
}

fn spec(marks: &str, attrs: &str) -> Spec {
    let yaml =
        format!("data: {{ t: {{ file: t.csv }} }}\nplot:\n{marks}width: 400\nheight: 300\n{attrs}");
    parse_spec(&yaml, Format::Yaml)
        .expect("the spec parses")
        .spec
}

const ACROSS: &str = "- { mark: dot, data: { from: t }, x: x, y: y, fx: k }\n";
const DOWN: &str = "- { mark: dot, data: { from: t }, x: x, y: y, fy: k }\n";

/// Where a run of glyphs starts, with the angle it is turned by.
type Run = (f64, f64, f64);

struct Drawn {
    grid: FacetGrid,
    /// Each run of glyphs.
    runs: Vec<Run>,
    /// Every point of every path.
    points: Vec<(f64, f64)>,
    values: FacetValues,
}

impl Drawn {
    /// The runs whose start is above the panels, below them, or beside them.
    fn above(&self) -> Vec<Run> {
        let top = self.grid.panel_rect(0, 0).y0;
        self.runs.iter().copied().filter(|r| r.1 < top).collect()
    }

    /// The upright lines at `x`, by where they start and end.
    fn uprights(&self, x: f64) -> Vec<(f64, f64)> {
        self.points
            .windows(2)
            .filter(|p| (p[0].0 - x).abs() < 0.01 && (p[1].0 - x).abs() < 0.01)
            .map(|p| (p[0].1.min(p[1].1), p[0].1.max(p[1].1)))
            .collect()
    }

    fn middle(&self, column: usize) -> f64 {
        self.grid.panel_rect(column, 0).center().x
    }
}

fn draw(marks: &str, attrs: &str, keys: &[&str], held: &HeldPanels) -> Drawn {
    let spec = spec(marks, attrs);
    let plot: &PlotNode = collect_plot_nodes(&spec)[0].1;
    let batch = rows(keys);
    let registry = default_renderers();
    let marks = brightfield_sql::collect_marks(&spec);
    let maps: Vec<ChannelMap> = marks
        .iter()
        .map(|mark| ChannelMap::from_mark_in_spec(mark, Some(plot), &spec.params))
        .collect();
    let entries = |layout: ChartLayout| -> Vec<ChartData<'_>> {
        maps.iter()
            .zip(&marks)
            .map(|(channel_map, mark)| ChartData {
                batch: &batch,
                channel_map,
                renderer: find_renderer(&registry, mark.kind).expect("a renderer"),
                layout,
                view_extent: None,
                highlight: None,
                sample: None,
                beyond_frame: false,
            })
            .collect()
    };
    let axes = read_axes_settings(plot, &spec.params);
    let base = ChartLayout::new(400.0, 300.0);
    let values = small_charts(
        &entries(base).iter().collect::<Vec<_>>(),
        &MeasuredFacets::default(),
        read_facet_settings(plot, &spec.params),
        held,
        &axes,
    )
    .expect("the plot is split");
    let layout =
        ChartLayout::with_margins(400.0, 300.0, values.grow_margins(Margins::default(), 400.0));
    let grid = FacetGrid::new(values.clone(), layout);
    let entries = entries(grid.panel_layout(0, 0));
    let options = PlotOptions {
        draw_inline_legend: false,
        titles: &ResolvedTitles::default(),
        domains: &UnsampledDomains::default(),
        pins: &PinnedDomains::default(),
        axes: &axes,
        clip: None,
        axis_ends: AxisEnds::default(),
        axis_reverse: AxisReverse::default(),
        colour_override: &ColourOverride::default(),
        colour_reverse: false,
        ink: ChartInk::LIGHT,
        strip_chrome: false,
        facets: Some(&grid),
    };
    let drawn = draw_plot(&entries.iter().collect::<Vec<_>>(), &options);
    let encoding = drawn.scene.encoding();
    let runs = encoding
        .resources
        .glyph_runs
        .iter()
        .map(|run| {
            let [a, b, c, d] = run.transform.matrix;
            let [x, y] = run.transform.translation;
            // The first glyph's own place, on the text's baseline.
            let first = encoding.resources.glyphs[run.glyphs.clone()].first();
            let (gx, gy) = first.map_or((0.0, 0.0), |glyph| (glyph.x, glyph.y));
            let turn = f64::from(b).atan2(f64::from(a)).to_degrees();
            (
                f64::from(x + a * gx + c * gy),
                f64::from(y + b * gx + d * gy),
                turn,
            )
        })
        .collect();
    let points = encoding
        .path_data
        .chunks_exact(2)
        .map(|p| {
            (
                f64::from(f32::from_bits(p[0])),
                f64::from(f32::from_bits(p[1])),
            )
        })
        .collect();
    Drawn {
        grid,
        runs,
        points,
        values,
    }
}

fn split(marks: &str, attrs: &str) -> Drawn {
    draw(marks, attrs, &["a", "b", "c"], &HeldPanels::default())
}

/// **Panels stand where Observable Plot puts them, in its order**, for each
/// padding, alignment, rounding, range, inset, reversal and list of values.
#[test]
fn panels_stand_where_observable_plot_puts_them() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/plot_reference/facets.json"
    );
    let text = std::fs::read_to_string(path).expect("the reference is readable");
    let cases: Value = serde_json::from_str(&text).expect("the reference is JSON");
    let outer = ChartLayout::with_margins(
        300.0,
        200.0,
        Margins {
            top: 20.0,
            right: 20.0,
            bottom: 30.0,
            left: 40.0,
        },
    );
    let mut checked = 0;
    for (written, case) in cases.as_object().expect("a map of cases") {
        let mut json: Value = serde_json::from_str(written).expect("a case's settings");
        if json.as_object().is_some_and(serde_json::Map::is_empty) {
            continue; // A plot that writes nothing keeps Brightfield's own gaps.
        }
        let side = if case.get("fx").is_some() { "fx" } else { "fy" };
        json["width"] = 300.into();
        json["height"] = 200.into();
        json["data"] = serde_json::json!({"t": {"file": "t.csv"}});
        json["plot"] = serde_json::json!([
            {"mark": "dot", "data": {"from": "t"}, "x": "x", "y": "y", side: "k"}
        ]);
        let parsed = parse_spec(&json.to_string(), Format::Json).expect("the case parses");
        let plot = collect_plot_nodes(&parsed.spec)[0].1;
        let marks = brightfield_sql::collect_marks(&parsed.spec);
        let map = ChannelMap::from_mark_in_spec(marks[0], Some(plot), &parsed.spec.params);
        let batch = rows(&["a", "b", "c"]);
        let values = FacetValues::settled(
            [(&batch, map.facets())],
            &MeasuredFacets::default(),
            read_facet_settings(plot, &parsed.spec.params),
            &HeldPanels::default(),
        )
        .expect("the plot is split");
        let grid = FacetGrid::new(values, outer);
        let ours: Vec<(String, f64, f64)> = if side == "fx" {
            grid.column_names()
                .into_iter()
                .enumerate()
                .map(|(i, name)| (name.to_string(), grid.panel_rect(i, 0)))
                .map(|(name, rect)| (name, rect.x0, rect.width()))
                .collect()
        } else {
            grid.row_names()
                .into_iter()
                .enumerate()
                .map(|(i, name)| (name.to_string(), grid.panel_rect(0, i)))
                .map(|(name, rect)| (name, rect.y0, rect.height()))
                .collect()
        };
        let mut theirs: Vec<(String, f64, f64)> = case[side]["panels"]
            .as_array()
            .expect("panels")
            .iter()
            .map(|p| {
                let number = |i: usize| p[i].as_f64().expect("a number");
                (
                    p[0].as_str().expect("a name").to_string(),
                    number(1),
                    number(2),
                )
            })
            .collect();
        theirs.sort_by(|a, b| a.1.total_cmp(&b.1));
        assert_eq!(ours.len(), theirs.len(), "{written}");
        for (a, b) in ours.iter().zip(&theirs) {
            assert!(
                a.0 == b.0 && (a.1 - b.1).abs() < 1e-6 && (a.2 - b.2).abs() < 1e-6,
                "{written}: {ours:?}, and Plot {theirs:?}"
            );
        }
        checked += 1;
    }
    assert!(checked > 20, "{checked} cases");
}

/// **`facetAnchor` draws a mark in the panels Observable Plot draws it in**, on
/// three panels by two with rows in four of them.
#[test]
fn a_mark_is_drawn_in_the_panels_its_anchor_takes() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/plot_reference/facet_anchors.json"
    );
    let text = std::fs::read_to_string(path).expect("the reference is readable");
    let cases: Value = serde_json::from_str(&text).expect("the reference is JSON");
    let bare = "xAxis: null\nyAxis: null\nfxAxis: null\nfyAxis: null\n";
    let keys = ["a", "b", "b", "c"];
    let with = |mark: &str| {
        let marks =
            format!("- {{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: k, fy: j }}\n- {mark}\n");
        draw(&marks, bare, &keys, &HeldPanels::default())
    };
    // A frame's corner, which nothing else has a point at.
    let corners = |drawn: &Drawn| {
        let panel = drawn.grid.panel_rect(0, 0);
        let near = |p: &&(f64, f64)| {
            (p.0 - panel.x0 - 3.0).abs() < 0.01 && (p.1 - panel.y0 - 3.0).abs() < 0.01
        };
        drawn.points.iter().filter(near).count()
    };
    let one = corners(&with("{ mark: frame, inset: 3, facetAnchor: top-left }"));
    assert!(one > 0);
    assert_eq!(corners(&with("{ mark: frame, inset: 3 }")), 6 * one);
    let mut checked = 0;
    for (word, case) in cases.as_object().expect("a map of cases") {
        let word = word.trim_matches('"');
        let panels = |mark: &str| -> Vec<(usize, usize)> {
            let of = |p: &Value| {
                (
                    p[0].as_u64().unwrap() as usize,
                    p[1].as_u64().unwrap() as usize,
                )
            };
            case[mark]
                .as_array()
                .expect("panels")
                .iter()
                .map(of)
                .collect()
        };
        let frame = with(&format!("{{ mark: frame, inset: 3, facetAnchor: {word} }}"));
        assert_eq!(
            corners(&frame),
            panels("frame").len() * one,
            "frame: {word}"
        );

        let axis = with(&format!("{{ mark: axisX, ticks: 2, facetAnchor: {word} }}"));
        let mut drawn: Vec<(usize, usize)> = Vec::new();
        for run in &axis.runs {
            for (row, column) in (0..2).flat_map(|row| (0..3).map(move |column| (row, column))) {
                let panel = axis.grid.panel_rect(column, row);
                if (panel.x0 - 12.0..panel.x1 + 6.0).contains(&run.0)
                    && (panel.y1..panel.y1 + 24.0).contains(&run.1)
                    && !drawn.contains(&(column, row))
                {
                    drawn.push((column, row));
                }
            }
        }
        drawn.sort_by_key(|&(column, row)| (row, column));
        assert_eq!(drawn, panels("axisX"), "axisX: {word}");
        checked += 1;
    }
    assert_eq!(checked, 14);
}

/// **An axis mark's own rows fill panels as a dot's do, and a chart with no rows
/// in any panel has no empty one**, both as Observable Plot has it.
#[test]
fn which_panels_are_empty_is_observable_plots() {
    let corners = |marks: &str, attrs: &str, keys: &[&str]| {
        let bare = format!("xAxis: null\nyAxis: null\nfxAxis: null\nfyAxis: null\n{attrs}");
        let marks = format!(
            "- {{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: k, fy: j }}\n{marks}\
             - {{ mark: frame, inset: 3, facetAnchor: empty }}\n"
        );
        let drawn = draw(&marks, &bare, keys, &HeldPanels::default());
        let panel = drawn.grid.panel_rect(0, 0);
        let near = |p: &&(f64, f64)| {
            (p.0 - panel.x0 - 3.0).abs() < 0.01 && (p.1 - panel.y0 - 3.0).abs() < 0.01
        };
        drawn.points.iter().filter(near).count()
    };
    let keys = ["a", "b", "b", "c"];
    assert!(corners("", "", &keys) > 0);
    let axis = "- { mark: axisFx, data: { from: t }, fx: k }\n";
    assert_eq!(corners(axis, "", &keys), 0);
    let listed = "fxDomain: [a, b]\nfyDomain: [p, q]\n";
    assert!(corners("", listed, &["a"]) > 0);
    assert_eq!(corners("", listed, &[]), 0);
}

/// **An `axisFx` or `gridFx` mark is anchored by its column and row**: a name
/// and a line for each panel that is taken.
#[test]
fn a_facet_axis_and_grid_are_anchored() {
    let keys = ["a", "b", "b", "c"];
    let bare = "xAxis: null\nyAxis: null\nfyAxis: null\nxGrid: false\n";
    let with = |mark: &str| {
        let marks =
            format!("- {{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: k, fy: j }}\n- {mark}\n");
        draw(&marks, bare, &keys, &HeldPanels::default())
    };
    let plain = with("{ mark: axisFx }");
    let top = plain.grid.panel_rect(0, 0).y0;
    let low = plain.grid.panel_rect(0, 1).y0;
    assert_eq!(plain.runs.len(), 3);
    assert!(plain.runs.iter().all(|run| run.1 < top));
    let bottom = with("{ mark: axisFx, facetAnchor: bottom }");
    assert_eq!(bottom.runs.len(), 3);
    assert!(
        bottom.runs.iter().all(|r| r.1 > top && r.1 < low),
        "{:?}",
        bottom.runs
    );
    assert_eq!(with("{ mark: axisFx, facetAnchor: null }").runs.len(), 4);
    assert_eq!(
        with("{ mark: axisFx, facetAnchor: top-left }").runs.len(),
        1
    );

    // Its title is where the title of the same axis along the whole grid is.
    for mark in ["axisFx", "axisFy"] {
        let title = |anchor: &str| {
            let with = |label: &str| {
                let mark = format!("{{ mark: {mark}{label}, facetAnchor: {anchor} }}");
                with(&mark.replace(", facetAnchor: unset", "")).runs
            };
            let untitled = with("");
            let mut runs = with(", label: Region");
            runs.retain(|run| !untitled.contains(run));
            runs
        };
        let whole = title("unset");
        assert_eq!(whole.len(), 1, "{mark}: {whole:?}");
        assert_eq!(title("null"), whole, "{mark}");
    }

    let panel = |row| {
        let rect = plain.grid.panel_rect(1, row);
        (rect.y0, rect.y1)
    };
    // Whether a mark draws a line through the middle column from `span.0` to
    // `span.1`.
    let lines = |mark: &str, span: (f64, f64)| {
        let drawn = with(mark);
        let near = |a: f64, b: f64| (a - b).abs() < 0.01;
        let lines = drawn.uprights(drawn.middle(1));
        lines
            .iter()
            .any(|&l| near(l.0, span.0) && near(l.1, span.1))
    };
    let whole = (panel(0).0, panel(1).1);
    for (mark, expected) in [
        ("{ mark: gridFx }", [true, false, false]),
        ("{ mark: gridFx, facetAnchor: null }", [false, true, true]),
        ("{ mark: gridFx, facetAnchor: top }", [false, true, false]),
    ] {
        let drawn = [whole, panel(0), panel(1)].map(|span| lines(mark, span));
        assert_eq!(drawn, expected, "{mark}: the whole grid, then each row");
    }
}

#[test]
fn a_facet_margin_is_the_least_room_round_the_panels() {
    let plain = split(ACROSS, "");
    let wide = split(ACROSS, "facetMargin: 70\nfacetMarginLeft: 90\n");
    let first = wide.grid.panel_rect(0, 0);
    let last = wide.grid.panel_rect(2, 0);
    assert_eq!((first.x0, first.y0), (90.0, 70.0));
    assert!((last.x1 - 330.0).abs() < 1e-9 && (last.y1 - 230.0).abs() < 1e-9);
    // A margin no wider than the one there moves nothing.
    let narrow = split(ACROSS, "facetMargin: 1\n");
    assert_eq!(narrow.grid.panel_rect(1, 0), plain.grid.panel_rect(1, 0));
}

/// **The names go where `fxAxis` and `fyAxis` say, clear of the axis there, and
/// nowhere when they are hidden.**
#[test]
fn names_stand_on_the_side_written() {
    let plain = split(ACROSS, "");
    assert_eq!(plain.above().len(), 3, "{:?}", plain.runs);
    let count = plain.runs.len();
    let hidden = split(ACROSS, "fxAxis: null\n");
    assert_eq!((hidden.above().len(), hidden.runs.len()), (0, count - 3));
    assert!(hidden.grid.panel_rect(0, 0).y0 <= plain.grid.panel_rect(0, 0).y0);

    let below = split(ACROSS, "fxAxis: bottom\n");
    assert_eq!((below.above().len(), below.runs.len()), (0, count));
    let mut depths: Vec<f64> = below.runs.iter().map(|r| r.1).collect();
    depths.sort_by(f64::total_cmp);
    let [ticks, names] = [depths[count - 4], depths[count - 3]];
    assert!(names - ticks >= 11.0, "names clear the x axis: {depths:?}");
    assert!(depths[count - 1] < 300.0, "and stay on the chart");

    let both = split(ACROSS, "fxAxis: both\n");
    assert_eq!((both.above().len(), both.runs.len()), (3, count + 3));

    let right = split(DOWN, "");
    let left = split(DOWN, "fyAxis: left\n");
    let past = |d: &Drawn| {
        let end = d.grid.panel_rect(0, 0).x1;
        d.runs.iter().filter(|r| r.0 > end).count()
    };
    assert_eq!((past(&right), past(&left)), (3, 0));
    assert!(left.runs.iter().all(|r| r.0 >= 0.0), "{:?}", left.runs);
}

/// **Tick marks, a gap and a turn move the names, and the panels make room.**
#[test]
fn a_tick_length_a_gap_and_a_turn_move_the_names() {
    let plain = split(ACROSS, "");
    let ticked = split(ACROSS, "fxTickSize: 12\n");
    let top = ticked.grid.panel_rect(0, 0).y0;
    for column in 0..3 {
        let ticks = ticked.uprights(ticked.middle(column));
        let drawn = |t: &(f64, f64)| (t.0 - (top - 12.0)).abs() < 0.01 && (t.1 - top).abs() < 0.01;
        assert!(ticks.iter().any(drawn), "column {column}: {ticks:?}");
    }
    assert!(top > plain.grid.panel_rect(0, 0).y0);

    let far = split(ACROSS, "fxTickPadding: 30\n");
    let gap = |d: &Drawn| d.grid.panel_rect(0, 0).y0 - d.above()[0].1;
    assert!(
        (gap(&far) - gap(&ticked)).abs() > 10.0,
        "{} {}",
        gap(&far),
        gap(&ticked)
    );
    assert!(far.above().iter().all(|r| r.1 > 0.0));

    let turned = split(ACROSS, "fxTickRotate: -90\n");
    assert!(
        turned.above().iter().all(|r| (r.2 + 90.0).abs() < 0.01),
        "{:?}",
        turned.above()
    );
    let sideways = split(DOWN, "fyTickRotate: 90\n");
    let quarter = |r: &&(f64, f64, f64)| (r.2 - 90.0).abs() < 0.01;
    assert_eq!(sideways.runs.iter().filter(quarter).count(), 3);
}

#[test]
fn ticks_and_their_format_choose_and_spell_the_names() {
    let few = split(ACROSS, "fxTicks: [a, c]\n");
    assert_eq!(few.above().len(), 2);
    assert_eq!(split(ACROSS, "fxTicks: 1\n").above().len(), 1);
    assert_eq!(split(ACROSS, "fxTickSpacing: 400\n").above().len(), 1);
    // `1` in the format is wider than `1` alone.
    let keys = ["1", "2", "3"];
    let names = |attrs: &str| draw(ACROSS, attrs, &keys, &HeldPanels::default()).above()[0].0;
    assert!(names("fxTickFormat: '.3f'\n") < names("") - 5.0);
}

/// **A title is drawn outside the names, where `fxLabelAnchor` and
/// `fxLabelOffset` put it, and `facetLabel` stands for both sides.**
#[test]
fn a_title_is_drawn_beside_the_names() {
    let plain = split(ACROSS, "");
    let titled = split(ACROSS, "fxLabel: Region\n");
    assert_eq!(titled.above().len(), 4, "{:?}", titled.above());
    let shared = split(ACROSS, "facetLabel: Region\n");
    assert_eq!(shared.runs, titled.runs);
    // The names' own row, and a band for the title over it.
    assert_eq!(plain.grid.panel_rect(0, 0).y0, 20.0);
    assert_eq!(titled.grid.panel_rect(0, 0).y0, 38.0);
    let title = |d: &Drawn| {
        let runs = d.above();
        let highest = |a: &Run, b: &Run| a.1.total_cmp(&b.1);
        runs.into_iter().min_by(highest).expect("a title")
    };
    // Inside the chart, and over the names.
    let names = titled.above().iter().map(|r| r.1).fold(0.0, f64::max);
    let (top, size) = (title(&titled).1, 12.0);
    assert!(top > size * 0.7 && top < names - 11.0, "{top} {names}");
    // Beside the rows it stands outside the names too.
    let down = split(DOWN, "fyLabel: Region\n");
    let right = down.grid.panel_rect(0, 0).x1;
    let beside = down.runs.iter().copied().filter(|r| r.0 > right);
    let (titles, names): (Vec<Run>, Vec<Run>) = beside.partition(|r| r.2.abs() > 80.0);
    assert_eq!((titles.len(), names.len()), (1, 3), "{titles:?} {names:?}");
    assert!(titles[0].0 < 400.0, "{titles:?}");
    assert!(
        names.iter().all(|name| titles[0].0 - size > name.0 + 6.0),
        "{titles:?} {names:?}"
    );
    let left = split(ACROSS, "fxLabel: Region\nfxLabelAnchor: left\n");
    assert!(title(&left).0 < 5.0 && title(&titled).0 > 100.0);
    let near = split(ACROSS, "fxLabel: Region\nfxLabelOffset: 20\n");
    assert!(title(&near).1 > title(&titled).1 + 5.0);
}

/// **`fxGrid` draws a line through the middle of each column, `facetGrid` for
/// both sides, and `grid` neither.**
#[test]
fn gridlines_run_through_the_middle_of_the_panels() {
    let through = |d: &Drawn| {
        let panel = d.grid.panel_rect(0, 0);
        (0..3)
            .filter(|&column| {
                let whole = |l: &(f64, f64)| l.0 <= panel.y0 + 0.01 && l.1 >= panel.y1 - 0.01;
                d.uprights(d.middle(column)).iter().any(whole)
            })
            .count()
    };
    assert_eq!(through(&split(ACROSS, "xGrid: false\ngrid: false\n")), 0);
    assert_eq!(through(&split(ACROSS, "xGrid: false\nfxGrid: true\n")), 3);
    assert_eq!(
        through(&split(ACROSS, "xGrid: false\nfacetGrid: true\n")),
        3
    );
}

/// **A fixed domain keeps the panels of the first draw when a filter empties
/// them, a new value gets none, and a plot that fixes nothing follows its rows.**
#[test]
fn a_fixed_domain_keeps_its_panels() {
    let attrs = "fxDomain: Fixed\nfxReverse: true\n";
    let first = split(ACROSS, attrs);
    assert_eq!(first.grid.column_names(), ["c", "b", "a"]);
    let spec = spec(ACROSS, attrs);
    let fixed = resolve_fixed_domains(collect_plot_nodes(&spec)[0].1);
    let mut held = HeldPanels::default();
    held.capture(&first.values, FixedDomains::default());
    assert_eq!(held, HeldPanels::default(), "nothing is held unasked");
    held.capture(&first.values, fixed);

    let later = draw(ACROSS, attrs, &["b", "z"], &held);
    assert_eq!(later.grid.column_names(), ["c", "b", "a"]);
    assert_eq!(later.grid.panel_rect(1, 0), first.grid.panel_rect(1, 0));
    let emptied = draw(ACROSS, attrs, &[], &held);
    assert_eq!(emptied.grid.column_names(), ["c", "b", "a"]);
    // What is held is the first draw's, whatever is drawn since.
    let before = held.clone();
    held.capture(&later.values, fixed);
    assert_eq!(held, before);

    let free = draw(ACROSS, "", &["b", "z"], &HeldPanels::default());
    assert_eq!(free.grid.column_names(), ["b", "z"]);
}

/// **A list of values gives the panels: one listed twice has one panel, and rows
/// of a value left out are not drawn.**
#[test]
fn a_listed_domain_gives_the_panels() {
    let listed = split(ACROSS, "fxDomain: [c, q, a, c]\n");
    assert_eq!(listed.grid.column_names(), ["c", "q", "a"]);
    let numbers = draw(
        ACROSS,
        "fxDomain: [3, 1]\n",
        &["1", "2", "3"],
        &HeldPanels::default(),
    );
    assert_eq!(numbers.grid.column_names(), ["3", "1"]);
    assert_eq!(numbers.grid.drawn(), (2, 1));
}
