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
use brightfield_spec::axis_vocabulary::READ_AXIS_ATTRIBUTES;
use brightfield_spec::layout::{
    collect_plot_nodes, is_facet_setting, read_axes_settings, read_facet_settings,
    resolve_fixed_domains, AxisEnds, AxisReverse, FixedDomains,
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
    /// How many glyphs are drawn.
    letters: usize,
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
        letters: encoding.resources.glyphs.len(),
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

        // A dot split as the first mark's are, larger so its points are its own.
        // The points are drawn a panel at a time, in the order of the rows.
        let marked = |anchor: &str| {
            let drawn = with(&format!(
                "{{ mark: dot, data: {{ from: t }}, x: x, y: y, fx: k, fy: j, r: 9{anchor} }}"
            ));
            let mut plain = with("{ mark: frame, facetAnchor: empty, strokeOpacity: 0 }").points;
            let mut own = drawn.points;
            own.retain(|point| match plain.iter().position(|p| p == point) {
                Some(at) => {
                    plain.swap_remove(at);
                    false
                }
                None => true,
            });
            own
        };
        let every = marked("");
        let each = every.len() / 4;
        assert!(each > 0 && every.len() == 4 * each);
        let filled = [(0, 0), (1, 0), (1, 1), (2, 1)];
        let expected: Vec<(f64, f64)> = filled
            .iter()
            .zip(every.chunks(each))
            .filter(|(at, _)| panels("dot").contains(at))
            .flat_map(|(_, points)| points.to_vec())
            .collect();
        let anchored = marked(&format!(", facetAnchor: {word}"));
        assert_eq!(anchored, expected, "dot: {word}");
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
    let free = draw(ACROSS, "", &["b", "z"], &HeldPanels::default());
    assert_eq!(free.grid.column_names(), ["b", "z"]);
    // What is held is the first draw's, whatever is drawn since.
    let before = held.clone();
    held.capture(&free.values, fixed);
    assert_eq!(held, before);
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

/// **A spacing, an inset or a range that leaves the panels too small to read is
/// not used, and none puts a panel past the chart's edge.**
#[test]
fn no_spacing_puts_a_panel_off_the_chart_or_makes_it_too_small() {
    for (marks, prefix, length, least) in [(ACROSS, "fx", 400.0, 40.0), (DOWN, "fy", 300.0, 30.0)] {
        let ends = |attrs: &str| {
            let drawn = split(marks, attrs);
            let (columns, rows) = drawn.grid.drawn();
            let end = |i| {
                let (at, last) = if prefix == "fx" {
                    ((i, 0), columns)
                } else {
                    ((0, i), rows)
                };
                let rect = drawn.grid.panel_rect(at.0, at.1);
                let span = if prefix == "fx" {
                    (rect.x0, rect.x1)
                } else {
                    (rect.y0, rect.y1)
                };
                (i < last).then_some(span)
            };
            (0..).map_while(end).collect::<Vec<_>>()
        };
        let plain = ends("");
        assert_eq!(plain.len(), 3);
        for unused in [
            "PaddingOuter: 100",
            "PaddingInner: 1",
            "Padding: 400",
            "Inset: 5000",
            "Inset: 1.0e+308",
            "Range: [0, 5]",
        ] {
            assert_eq!(
                ends(&format!("{prefix}{unused}\n")),
                plain,
                "{prefix}{unused}"
            );
        }
        // A range written backwards turns the panels round only where it is used.
        for (range, names) in [
            ("[5, 0]", ["1", "2", "3"]),
            ("[900, 800]", ["1", "2", "3"]),
            ("[280, 20]", ["3", "2", "1"]),
        ] {
            let drawn = draw(
                marks,
                &format!("{prefix}Range: {range}\n"),
                &["1", "2", "3"],
                &HeldPanels::default(),
            );
            let held = if prefix == "fx" {
                drawn.grid.column_names()
            } else {
                drawn.grid.row_names()
            };
            assert_eq!(held, names, "{prefix}Range: {range}");
        }
        for held in [
            "Inset: -500",
            "Inset: -1.0e+308",
            "PaddingOuter: -1",
            "PaddingOuter: -100",
            "PaddingInner: -5",
            "PaddingOuter: 2.5",
        ] {
            let spans = ends(&format!("{prefix}{held}\n"));
            let fits =
                |&(a, b): &(f64, f64)| a >= -0.01 && b <= length + 0.01 && b - a >= least - 0.01;
            assert!(
                !spans.is_empty() && spans.iter().all(fits),
                "{prefix}{held}: {spans:?}"
            );
        }
    }
}

/// **Each setting of small charts moves what it names, by what it says**, on the
/// columns and on the rows. A setting read with no case here fails the test.
#[test]
fn each_setting_moves_what_it_names() {
    // Two pictures, before the setting is written and after, and the side.
    type Check = fn(&Drawn, &Drawn, bool) -> bool;
    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.01
    }
    fn panels(d: &Drawn, across: bool) -> Vec<(f64, f64)> {
        let (columns, rows) = d.grid.drawn();
        if across {
            let rects = (0..columns).map(|i| d.grid.panel_rect(i, 0));
            rects.map(|r| (r.x0, r.x1)).collect()
        } else {
            let rects = (0..rows).map(|i| d.grid.panel_rect(0, i));
            rects.map(|r| (r.y0, r.y1)).collect()
        }
    }
    /// The names and any title: how far out each is, and its place along.
    fn outside(d: &Drawn, across: bool) -> Vec<(f64, f64, f64)> {
        let first = d.grid.panel_rect(0, 0);
        let mut out: Vec<_> = if across {
            let above = d.runs.iter().filter(|r| r.1 < first.y0);
            above.map(|r| (first.y0 - r.1, r.0, r.2)).collect()
        } else {
            let right = d.runs.iter().filter(|r| r.0 > first.x1);
            right.map(|r| (r.0 - first.x1, r.1, r.2)).collect()
        };
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out
    }
    fn ends(d: &Drawn, across: bool) -> (f64, f64) {
        let panels = panels(d, across);
        (panels[0].0, panels[panels.len() - 1].1)
    }
    /// The share of a step that is the gap between two panels.
    fn gap(d: &Drawn, across: bool) -> f64 {
        let panels = panels(d, across);
        (panels[1].0 - panels[0].1) / (panels[1].0 - panels[0].0)
    }
    fn names(d: &Drawn, across: bool) -> Vec<&str> {
        if across {
            d.grid.column_names()
        } else {
            d.grid.row_names()
        }
    }
    /// How many panels have a line along the middle, from end to end.
    fn lines(d: &Drawn, across: bool) -> usize {
        let (columns, rows) = d.grid.drawn();
        let whole = d
            .grid
            .panel_rect(0, 0)
            .union(d.grid.panel_rect(columns - 1, rows - 1));
        let through = |&(a, b): &(f64, f64)| {
            let middle = (a + b) / 2.0;
            d.points.windows(2).any(|p| {
                let (along, from, to, span) = if across {
                    ((p[0].0, p[1].0), p[0].1, p[1].1, (whole.y0, whole.y1))
                } else {
                    ((p[0].1, p[1].1), p[0].0, p[1].0, (whole.x0, whole.x1))
                };
                near(along.0, middle)
                    && near(along.1, middle)
                    && near(from.min(to), span.0)
                    && near(from.max(to), span.1)
            })
        };
        panels(d, across).iter().filter(|p| through(p)).count()
    }
    fn edges(d: &Drawn) -> [f64; 4] {
        let (columns, rows) = d.grid.drawn();
        let whole = d
            .grid
            .panel_rect(0, 0)
            .union(d.grid.panel_rect(columns - 1, rows - 1));
        [whole.y0, 400.0 - whole.x1, 300.0 - whole.y1, whole.x0]
    }
    /// The margins that move, by side from the top round: to 80, and no other.
    fn margins(a: &Drawn, b: &Drawn, moved: [bool; 4]) -> bool {
        let (before, after) = (edges(a), edges(b));
        (0..4).all(|i| near(after[i], if moved[i] { 80.0 } else { before[i] }))
    }
    const LABEL: Check = |a, b, s| outside(a, s).len() == 3 && outside(b, s).len() == 4;
    const GRID: Check = |a, b, s| lines(a, s) == 0 && lines(b, s) == 3;
    const BEFORE: Check = |a, b, s| {
        let (a, b) = (ends(a, s), ends(b, s));
        near(b.0 - a.0, 15.0) && near(b.1, a.1)
    };
    const AFTER: Check = |a, b, s| {
        let (a, b) = (ends(a, s), ends(b, s));
        near(a.1 - b.1, 15.0) && near(b.0, a.0)
    };
    // The ending of a setting, what is written before it, its value, and what it
    // does.
    let sided: [(&str, &str, &str, Check); 24] = [
        ("Align", "@PaddingOuter: 1", "0", |a, b, s| {
            let plain = split(if s { ACROSS } else { DOWN }, "");
            near(ends(b, s).0, ends(&plain, s).0) && ends(a, s).0 > ends(b, s).0 + 10.0
        }),
        ("Axis", "", "SIDE", |a, b, s| {
            (outside(a, s).len(), outside(b, s).len()) == (3, 0) && a.runs.len() == b.runs.len()
        }),
        ("Domain", "", "[3, 1]", |_, b, s| names(b, s) == ["3", "1"]),
        ("Grid", "", "true", GRID),
        ("Inset", "", "15", |a, b, s| {
            let (a, b) = (ends(a, s), ends(b, s));
            near(b.0 - a.0, 15.0) && near(a.1 - b.1, 15.0)
        }),
        ("InsetLeft", "", "15", BEFORE),
        ("InsetTop", "", "15", BEFORE),
        ("InsetRight", "", "15", AFTER),
        ("InsetBottom", "", "15", AFTER),
        ("Label", "", "Region", LABEL),
        ("LabelAnchor", "@Label: Region", "START", |a, b, _| {
            // The title is the one run that moves, by more than its own height.
            let only = |d: &Drawn, other: &Drawn| {
                let held = |run: &&(f64, f64, f64)| !other.runs.contains(run);
                d.runs.iter().filter(held).copied().collect::<Vec<_>>()
            };
            match (only(a, b).as_slice(), only(b, a).as_slice()) {
                ([from], [to]) => (from.0 - to.0).hypot(from.1 - to.1) > 40.0,
                _ => false,
            }
        }),
        (
            "LabelOffset",
            "@Label: Region\n@LabelOffset: 40",
            "60",
            |a, b, s| near(outside(b, s)[3].0 - outside(a, s)[3].0, 20.0),
        ),
        ("Padding", "", "0.3", |_, b, s| near(gap(b, s), 0.3)),
        ("PaddingInner", "", "0.3", |_, b, s| near(gap(b, s), 0.3)),
        ("PaddingOuter", "@PaddingInner: 0.1", "0.5", |a, b, s| {
            let step = panels(b, s)[1].0 - panels(b, s)[0].0;
            near(ends(b, s).0 - ends(a, s).0, step * 0.5)
        }),
        ("Range", "", "[100, 250]", |_, b, s| {
            near(ends(b, s).0, 100.0) && near(ends(b, s).1, 250.0)
        }),
        ("Reverse", "", "true", |_, b, s| {
            names(b, s) == ["3", "2", "1"]
        }),
        ("Round", "@Padding: 0.13", "true", |a, b, s| {
            let whole = |d| {
                panels(d, s)
                    .iter()
                    .all(|p| near(p.0.fract(), 0.0) && near(p.1.fract(), 0.0))
            };
            !whole(a) && whole(b)
        }),
        // `1` becomes `1.000`, on each of three names.
        ("TickFormat", "", "'.3f'", |a, b, _| {
            b.letters == a.letters + 12
        }),
        ("TickPadding", "@TickPadding: 10", "30", |a, b, s| {
            let depths = outside(a, s).into_iter().zip(outside(b, s));
            depths.count() == 3 && near(outside(b, s)[0].0 - outside(a, s)[0].0, 20.0)
        }),
        ("TickRotate", "", "90", |_, b, s| {
            outside(b, s).len() == 3 && outside(b, s).iter().all(|r| near(r.2.abs(), 90.0))
        }),
        (
            "TickSize",
            "@TickPadding: 3\n@TickSize: 4",
            "12",
            |a, b, s| near(outside(b, s)[0].0 - outside(a, s)[0].0, 8.0),
        ),
        ("TickSpacing", "", "400", |_, b, s| outside(b, s).len() == 1),
        ("Ticks", "", "[2]", |a, b, s| {
            outside(b, s).len() == 1 && outside(a, s).contains(&outside(b, s)[0])
        }),
    ];
    let shared: [(&str, &str, &str, Check); 7] = [
        ("facetGrid", "", "true", GRID),
        ("facetLabel", "", "Region", LABEL),
        ("facetMargin", "", "80", |a, b, _| margins(a, b, [true; 4])),
        ("facetMarginTop", "", "80", |a, b, _| {
            margins(a, b, [true, false, false, false])
        }),
        ("facetMarginRight", "", "80", |a, b, _| {
            margins(a, b, [false, true, false, false])
        }),
        ("facetMarginBottom", "", "80", |a, b, _| {
            margins(a, b, [false, false, true, false])
        }),
        ("facetMarginLeft", "", "80", |a, b, _| {
            margins(a, b, [false, false, false, true])
        }),
    ];
    let mut left: Vec<&str> = READ_AXIS_ATTRIBUTES
        .iter()
        .copied()
        .chain(shared.iter().map(|case| case.0))
        .filter(|key| is_facet_setting(key))
        .collect();
    for (prefix, marks, across) in [("fx", ACROSS, true), ("fy", DOWN, false)] {
        let of_side = sided
            .iter()
            .map(|&(ending, base, value, check)| (format!("{prefix}{ending}"), base, value, check));
        let of_both = shared
            .iter()
            .map(|&(key, base, value, check)| (key.to_string(), base, value, check));
        for (key, base, value, check) in of_side.chain(of_both) {
            let known = READ_AXIS_ATTRIBUTES.contains(&key.as_str()) || key.starts_with("facet");
            if !known {
                continue; // `fxInsetTop` and the like are no settings.
            }
            left.retain(|name| *name != key);
            let value = match (value, across) {
                ("SIDE", true) => "bottom",
                ("SIDE", false) => "left",
                ("START", true) => "left",
                ("START", false) => "top",
                (value, _) => value,
            };
            let base = format!(
                "xGrid: false\nyGrid: false\n{}\n",
                base.replace('@', prefix)
            );
            // A setting written twice is its last value.
            let kept: String = base
                .lines()
                .filter(|line| !line.starts_with(&format!("{key}:")))
                .map(|line| format!("{line}\n"))
                .collect();
            let with = |attrs: &str| draw(marks, attrs, &["1", "2", "3"], &HeldPanels::default());
            let (before, after) = (with(&base), with(&format!("{kept}{key}: {value}\n")));
            assert!(
                check(&before, &after, across),
                "{key}: {value}, panels {:?} then {:?}, names {:?} then {:?}",
                panels(&before, across),
                panels(&after, across),
                outside(&before, across),
                outside(&after, across)
            );
        }
    }
    assert!(left.is_empty(), "read, and drawn by no case: {left:?}");
}

/// **`fxGrid` keeps the plot's own `fxTickSpacing` and `fxTicks` where an
/// `axisFx` mark draws the names.**
#[test]
fn gridlines_are_thinned_beside_a_facet_axis_mark() {
    let marks = format!("{ACROSS}- {{ mark: axisFx }}\n");
    let lines = |attrs: &str| {
        let drawn = split(&marks, &format!("xGrid: false\nfxGrid: true\n{attrs}"));
        let panel = drawn.grid.panel_rect(0, 0);
        let whole = |l: &(f64, f64)| l.0 <= panel.y0 + 0.01 && l.1 >= panel.y1 - 0.01;
        let through = |&column: &usize| drawn.uprights(drawn.middle(column)).iter().any(whole);
        (0..3).filter(through).count()
    };
    assert_eq!(lines(""), 3);
    assert_eq!(lines("fxTicks: 1\n"), 1);
    assert_eq!(lines("fxTickSpacing: 400\n"), 1);
}
