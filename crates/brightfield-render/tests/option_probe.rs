//! **A mark option said to be read changes what is drawn or what is asked of
//! the data.**
//!
//! For each drawn mark, a small chart is run through DuckDB and drawn with and
//! without each option `mark_option_support` calls read. When the scene does
//! not differ, the option is being passed over in silence and the test fails,
//! so a name cannot be marked as read to quieten a warning. The options that
//! split a chart into panels are drawn as a whole plot, panels and all.
//!
//! The readout under the pointer is the window's, so the options it alone reads
//! are left to `brightfield-shell`'s own probe.

use std::collections::BTreeSet;
use std::sync::Arc;

use brightfield_engine::{concat_batches, Engine, RecordBatch};
use brightfield_render::channel::ChannelMap;
use brightfield_render::facet::{FacetGrid, FacetValues, MeasuredFacets};
use brightfield_render::ink::ChartInk;
use brightfield_render::layout::{ChartLayout, Margins};
use brightfield_render::mark::{default_renderers, find_renderer, MarkRenderer, Picture, Pictures};
use brightfield_render::scale::{infer_scales_multi, ColourOverride, PinnedDomains};
use brightfield_render::scene::{draw_plot, ChartData, PlotOptions, UnsampledDomains};
use brightfield_render::title::ResolvedTitles;
use brightfield_spec::analysis::analyse_spec;
use brightfield_spec::layout::{
    idle_density_options, resolve_plot_margins_in, AxesSettings, AxisEnds, AxisReverse,
    CURVE_OPTION_KEYS, FACET_OPTION_KEYS, GRID_OPTION_KEYS, READOUT_OPTION_KEYS,
};
use brightfield_spec::support::{mark_option_support, Support, SCHEMA_MARK_OPTIONS};
use brightfield_spec::vocab::MarkKind;
use brightfield_spec::{parse_spec, Format, ImplStatus};
use brightfield_sql::{collect_marks, plot_of_each_mark};
use vello::Scene;
use vello_encoding::Patch;

/// Options with nothing to act on, on a mark that has no such part. Observable
/// Plot takes them there and draws no difference either.
fn acts_on_nothing(mark: &str, key: &str) -> bool {
    let strokes_only = matches!(
        mark,
        "ruleX"
            | "ruleY"
            | "tickX"
            | "tickY"
            | "errorbarX"
            | "errorbarY"
            | "arrow"
            | "hexgrid"
            | "gridX"
            | "gridY"
            | "gridFx"
            | "gridFy"
    );
    // Drawn as one picture, which has no edge to stroke.
    let picture = matches!(mark, "heatmap" | "raster");
    let regression = matches!(mark, "regressionX" | "regressionY");
    // A line's ends and corners show only where it has some.
    let no_corners = matches!(
        mark,
        "ruleX"
            | "ruleY"
            | "tickX"
            | "tickY"
            | "errorbarX"
            | "errorbarY"
            | "dot"
            | "dotX"
            | "dotY"
            | "circle"
            | "axisX"
            | "axisY"
            | "axisFx"
            | "axisFy"
            | "gridX"
            | "gridY"
            | "gridFx"
            | "gridFy"
    );
    let closed = !matches!(
        mark,
        "ruleX"
            | "ruleY"
            | "tickX"
            | "tickY"
            | "errorbarX"
            | "errorbarY"
            | "line"
            | "lineX"
            | "lineY"
            | "link"
            | "arrow"
            | "contour"
            | "regressionX"
            | "regressionY"
            | "axisX"
            | "axisY"
            | "axisFx"
            | "axisFy"
            | "gridX"
            | "gridY"
            | "gridFx"
            | "gridFy"
    );
    // Lines, the least of which cross at their ends and not at corners.
    let mesh = matches!(mark, "voronoiMesh" | "delaunayMesh" | "delaunayLink");
    match key {
        // A circle is rotationally symmetric, so `rotate` has no visible effect.
        "rotate" => mark == "circle",
        // Series/grouping metadata with no visual effect on ungrouped points or labels.
        "z" => matches!(
            mark,
            "dot" | "dotX" | "dotY" | "circle" | "text" | "textX" | "textY"
        ),
        // Which way a browser fetches tiles ahead of a pan.
        "dim" => true,
        "fill" | "fillOpacity" if strokes_only => true,
        // A 2-point tick, rule, or error bar has no middle vertex for
        // `markerMid`, and a 2-point link has no interior control point for
        // `tension`.
        "markerMid" => matches!(
            mark,
            "tickX"
                | "tickY"
                | "ruleX"
                | "ruleY"
                | "errorbarX"
                | "errorbarY"
                | "gridX"
                | "gridY"
                | "gridFx"
                | "gridFy"
        ),
        "tension" => mark == "link",
        // The column makes the axis a rule crosses from end to end, so another
        // column there leaves the rule where it was. Facet axis and grid marks
        // take their tick positions from the plot's `fx`/`fy` grid rather than
        // from `x`/`y`.
        "y" => matches!(
            mark,
            "ruleX" | "gridX" | "gridFx" | "gridFy" | "axisX" | "axisFx" | "axisFy"
        ),
        "x" => matches!(
            mark,
            "ruleY" | "gridY" | "gridFx" | "gridFy" | "axisY" | "axisFx" | "axisFy"
        ),
        // A fill and a stroke on one shape are what the order is about.
        "paintOrder" => {
            strokes_only
                || picture
                || regression
                || matches!(
                    mark,
                    "line"
                        | "lineX"
                        | "lineY"
                        | "link"
                        | "contour"
                        | "axisX"
                        | "axisY"
                        | "axisFx"
                        | "axisFy"
                )
        }
        // Mosaic colours a regression's line and its band by `stroke`.
        "fill" if regression => true,
        "stroke" if picture => true,
        key if picture && key.starts_with("stroke") => true,
        "strokeLinejoin" | "strokeMiterlimit" => no_corners || regression || mesh,
        "strokeLinecap" => closed,
        _ => false,
    }
}

const DATA: &str = "data:
  t:
    - { a: 1, b: 4, c: p, d: u, n: 1, m: 0.2 }
    - { a: 2, b: 7, c: q, d: u, n: 2, m: 0.9 }
    - { a: 3, b: 5, c: p, d: v, n: 3, m: 0.4 }
    - { a: 5, b: 9, c: q, d: v, n: 4, m: 0.6 }
    - { a: 6, b: 2, c: p, d: w, n: 5, m: 0.8 }
    - { a: 8, b: 6, c: q, d: w, n: 6, m: 0.3 }
";

/// Rows of a place and of two places, for a `geo` mark's `r`.
const PLACES: &str = r#"data:
  t:
    - { n: 2, outline: '{"type":"Point","coordinates":[0,0]}' }
    - { n: 5, outline: '{"type":"MultiPoint","coordinates":[[10,10],[4,8]]}' }
"#;

/// The same rows for a `geo` mark, which draws shapes in place of points: two
/// that overlap in part, under each of two names.
const SHAPES: &str = r#"data:
  t:
    - { a: 1, b: 4, c: p, d: u, n: 1, m: 0.2, outline: '{"type":"Polygon","coordinates":[[[0,0],[9,0],[9,9],[0,0]]]}', shape: '{"type":"Polygon","coordinates":[[[0,0],[9,0],[0,9],[0,0]]]}' }
    - { a: 2, b: 7, c: q, d: v, n: 2, m: 0.9, outline: '{"type":"Polygon","coordinates":[[[5,0],[20,0],[20,9],[5,0]]]}', shape: '{"type":"Polygon","coordinates":[[[5,0],[20,0],[5,9],[5,0]]]}' }
"#;

/// The channels a mark needs to draw something.
fn channels(mark: &str) -> &'static str {
    match mark {
        "area" => "x1: a, x2: n, y1: b, y2: m",
        "barX" => "x: b, y: c",
        "barY" => "x: c, y: b",
        "cell" => "x: c, y: d",
        "cellX" => "x: c",
        "cellY" => "y: d",
        "rect" => "x1: a, x2: n, y1: b, y2: m",
        "rectX" => "x: b, y1: a, y2: n",
        "rectY" => "y: b, x1: a, x2: n",
        "ruleX" => "x: a, y: b",
        "ruleY" => "x: a, y: b",
        "tickX" => "x: a, y: c",
        "tickY" => "x: c, y: b",
        "errorbarX" => "x: a, y: c",
        "errorbarY" => "x: c, y: b",
        "link" | "arrow" => "x1: a, y1: b, x2: n, y2: m",
        "frame" => "",
        "text" | "textX" | "textY" => "x: a, y: b, text: lbl",
        "densityY" => "x: a",
        "densityX" => "y: a",
        "geo" => "geometry: outline",
        "waffleX" => "x: b, y: c",
        "waffleY" => "x: c, y: b",
        "image" => "x: a, y: b, src: c",
        "sphere" | "graticule" | "axisFx" | "axisFy" | "gridFx" | "gridFy" => "",
        _ => "x: a, y: b",
    }
}

/// What an option needs beside it before it can show.
fn beside(key: &str) -> &'static str {
    match key {
        "strokeDashoffset" => "strokeDasharray: '6 4', strokeWidth: 3",
        "strokeMiterlimit" => "strokeLinejoin: miter, strokeWidth: 6",
        "strokeLinejoin" | "strokeLinecap" | "paintOrder" => "strokeWidth: 6",
        "tension" => "curve: cardinal",
        "markerStart" | "markerMid" | "markerEnd" => "marker: dot",
        "sweep" => "bend: 20",
        "order" | "reverse" => "z: d",
        "facet" => "fx: d",
        "facetAnchor" => "split: over",
        "preserveAspectRatio" => "width: 40, height: 10",
        "weight" => "pixelSize: 20",
        "round" => "unit: 1.5",
        "lineHeight" | "textOverflow" => "lineWidth: 3",
        "textStrokeOpacity" | "textStrokeWidth" => "textStroke: white",
        "labelAnchor" | "labelArrow" | "labelOffset" => "label: 'Axis Title'",
        _ => "",
    }
}

/// Values to try an option at. One that shows is enough.
fn values(key: &str) -> &'static [&'static str] {
    match key {
        "fill" | "stroke" => &["orange", "c", "n", "{ avg: m }"],
        "opacity" | "fillOpacity" | "strokeOpacity" => &["0.4"],
        "strokeWidth" => &["5"],
        "strokeDasharray" => &["'5 3'"],
        "strokeDashoffset" => &["3"],
        "strokeLinecap" => &["square", "butt"],
        "strokeLinejoin" => &["bevel", "round"],
        "strokeMiterlimit" => &["1", "9"],
        "mixBlendMode" => &["multiply"],
        "paintOrder" => &["stroke"],
        "dx" | "dy" | "inset" | "insetTop" | "insetRight" | "insetBottom" | "insetLeft"
        | "insetStart" | "insetEnd" => &["4"],
        "rx" | "ry" => &["6"],
        "bend" => &["true", "30"],
        "sweep" => &["-x", "-1"],
        "headAngle" => &["30"],
        "headLength" => &["16"],
        "offset" => &["normalize", "center", "wiggle"],
        "order" => &["value", "sum", "appearance", "inside-out", "z"],
        "reverse" => &["true"],
        "interval" => &["2", "3"],
        "curve" => &["step"],
        "tension" => &["0.8"],
        "marker" | "markerStart" | "markerMid" | "markerEnd" => &["arrow", "none"],
        "z" => &["c", "m"],
        "r" => &["9", "n"],
        "fontSize" => &["20"],
        "x" | "y" => &["n", "d"],
        "x1" | "y1" | "x2" | "y2" => &["m", "a", "b"],
        "text" => &["d"],
        "geometry" => &["shape"],
        "sort" => &[
            "{ y: '-x' }",
            "{ x: '-y' }",
            "{ channel: '-x' }",
            "'-n'",
            "'-value'",
        ],
        "filterBy" => &["$p"],
        "thresholds" => &["3"],
        "bins" => &["4"],
        "binWidth" => &["50"],
        "type" => &["pointy", "circle", "cell", "lineX", "lineY"],
        "label" => &["value", "percent", "'Axis Title'"],
        "fx" | "fy" => &["d"],
        "facet" => &["null"],
        "clip" => &["false", "true"],
        "facetAnchor" => &["left", "top"],
        "filter" => &["{ sql: a % 2 = 1 }", "{ sql: c = 'p' }"],
        "frameAnchor" => &["top-left", "bottom-right"],
        "length" | "width" | "height" => &["30"],
        "rotate" => &["45"],
        "shape" => &["arrow", "spike"],
        "anchor" => &["top", "bottom", "left", "right", "start", "end"],
        "color" => &["orange"],
        "ticks" => &["2", "[1, 5]"],
        "tickSize" => &["0", "12"],
        "tickPadding" => &["14"],
        "tickRotate" => &["45"],
        "tickSpacing" => &["20", "120"],
        "tickFormat" => &["'.2f'", "'%'"],
        "labelAnchor" => &["left", "right", "top", "bottom", "center"],
        "labelArrow" => &["up", "right", "down", "left", "true"],
        "labelOffset" => &["60"],
        "textStroke" => &["white", "orange"],
        "textStrokeOpacity" => &["0.4"],
        "textStrokeWidth" => &["2", "8"],
        "src" => &["d"],
        "preserveAspectRatio" => &["none"],
        "imageRendering" => &["pixelated"],
        "interpolate" => &["linear", "none"],
        "pixelSize" | "bandwidth" => &["8"],
        "unit" => &["0.5"],
        "multiple" => &["2", "5"],
        "normalize" => &["false", "max"],
        "stack" => &["true"],
        "origin" => &["[5, 5]"],
        "symbol" => &["star", "c"],
        "lineAnchor" => &["bottom", "top"],
        "textAnchor" => &["start", "end"],
        "lineHeight" => &["2"],
        "lineWidth" => &["3"],
        "textOverflow" => &["ellipsis", "clip"],
        "monospace" => &["true"],
        "fontWeight" => &["bold"],
        "fontStyle" => &["italic"],
        "ci" => &["0.5", "0.99"],
        "precision" => &["40", "2"],
        "select" => &["first", "last"],
        _ => &["3", "n", "true"],
    }
}

/// A mark's rows, what its channels read and what draws it.
type Layer<'a> = (&'a RecordBatch, &'a ChannelMap, &'a dyn MarkRenderer);

fn marks_alone(layers: &[Layer], layout: ChartLayout) -> Scene {
    let entries: Vec<_> = layers.iter().map(|&(batch, map, _)| (batch, map)).collect();
    let (across, down) = (layout.x_range(), layout.y_range());
    let mut scales = infer_scales_multi(&entries, across, down);
    let mut scene = Scene::new();
    for &(batch, map, renderer) in layers {
        renderer.augment_scales(&mut scales, batch, map, across, down);
        renderer.render(&mut scene, batch, map, &scales, None);
    }
    scene
}

fn whole_plot(layers: &[Layer], layout: ChartLayout) -> Scene {
    let columns = layers.iter().map(|&(batch, map, _)| (batch, map.facets()));
    let grid = FacetValues::of(columns, &MeasuredFacets::default())
        .map(|values| FacetGrid::new(values, layout));
    let panel = grid.as_ref().map_or(layout, |grid| grid.panel_layout(0, 0));
    let entries: Vec<ChartData> = layers
        .iter()
        .map(|&(batch, channel_map, renderer)| ChartData {
            batch,
            channel_map,
            renderer,
            layout: panel,
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        })
        .collect();
    let options = PlotOptions {
        draw_inline_legend: false,
        titles: &ResolvedTitles::default(),
        domains: &UnsampledDomains::default(),
        pins: &PinnedDomains::default(),
        axes: &AxesSettings::default(),
        clip: None,
        axis_ends: AxisEnds::default(),
        axis_reverse: AxisReverse::default(),
        colour_override: &ColourOverride::default(),
        colour_reverse: false,
        ink: ChartInk::default(),
        strip_chrome: true,
        facets: grid.as_ref(),
    };
    draw_plot(&entries.iter().collect::<Vec<_>>(), &options).scene
}

/// What a chart drew: its mark alone, or with `split` the whole plot, in the
/// panels its facet columns split it into if it has any.
fn drawn(spec: &str, split: bool) -> Option<String> {
    let parsed = parse_spec(spec, Format::Yaml).ok()?;
    let analysis = analyse_spec(&parsed.spec).ok()?;
    let engine = Engine::new();
    let mut session = engine
        .load_spec(parsed.spec.clone(), analysis, None)
        .ok()?
        .session;
    let batches: Vec<RecordBatch> = session
        .execute_all()
        .into_iter()
        .map(|result| result.ok().and_then(concat_batches))
        .collect::<Option<_>>()?;
    let marks = collect_marks(&parsed.spec);
    let plots = plot_of_each_mark(&parsed.spec);
    let maps: Vec<ChannelMap> = marks
        .iter()
        .zip(&plots)
        .map(|(mark, plot)| {
            let mut map = ChannelMap::from_mark_in_spec(mark, *plot, &parsed.spec.params);
            map.specialist_mut().set_pictures(pictures());
            map
        })
        .collect();
    let margins = plots
        .iter()
        .flatten()
        .next()
        .map_or_else(brightfield_spec::layout::SideMargins::default, |plot| {
            resolve_plot_margins_in(plot, &parsed.spec.params)
        });
    let margins = Margins::default().with_declared(margins);
    let layout = ChartLayout::with_margins(320.0, 240.0, margins);
    let registry = default_renderers();
    let renderers: Vec<&dyn MarkRenderer> = marks
        .iter()
        .map(|mark| Some(find_renderer(&registry, mark.kind)? as &dyn MarkRenderer))
        .collect::<Option<_>>()?;
    let layers: Vec<Layer> = batches
        .iter()
        .zip(&maps)
        .zip(renderers)
        .map(|((batch, map), renderer)| (batch, map, renderer))
        .collect();
    // The plot fits a globe to its frame, and facet axis/grid marks only draw
    // against a faceted grid built by `whole_plot`.
    let needs_whole_plot = |kind| {
        matches!(
            kind,
            MarkKind::Sphere
                | MarkKind::Graticule
                | MarkKind::AxisFx
                | MarkKind::AxisFy
                | MarkKind::GridFx
                | MarkKind::GridFy
        )
    };
    let scene = if split || marks.iter().any(|mark| needs_whole_plot(mark.kind)) {
        whole_plot(&layers, layout)
    } else {
        marks_alone(&layers, layout)
    };
    let encoding = scene.encoding();
    let glyphs: Vec<_> = encoding
        .resources
        .glyphs
        .iter()
        .map(|g| (g.id, g.x.to_bits(), g.y.to_bits()))
        .collect();
    let runs: Vec<_> = encoding
        .resources
        .glyph_runs
        .iter()
        .map(|run| format!("{} {:?}", run.font_size, run.transform))
        .collect();
    let images: Vec<_> = encoding
        .resources
        .patches
        .iter()
        .filter_map(|patch| match patch {
            Patch::Image { image, .. } => Some(image.data.data()),
            _ => None,
        })
        .collect();
    Some(format!(
        "{:?} {:?} {:?} {:?} {:?} {:?} {glyphs:?} {runs:?} {images:?}",
        encoding.path_tags.iter().map(|t| t.0).collect::<Vec<_>>(),
        encoding.path_data,
        encoding.draw_tags.iter().map(|t| t.0).collect::<Vec<_>>(),
        encoding.draw_data,
        encoding.transforms,
        encoding.styles,
    ))
}

/// A picture for each name an `image` mark's `src` finds in the rows: a dark
/// one and, for every other, a light one, each twice as wide as it is high.
fn pictures() -> Arc<Pictures> {
    let mut pictures = Pictures::default();
    for (at, name) in ["p", "q", "u", "v", "w"].into_iter().enumerate() {
        let ink = if at % 2 == 0 { 40 } else { 200 };
        pictures.insert(name, Picture::new(2, 1, vec![ink; 8]));
    }
    Arc::new(pictures)
}

/// Stacked inline data with repeated positions per series so `order`, `reverse`,
/// and `offset` visibly reorder or rescale stacked marks.
const STACK_DATA: &str = "data:
  t:
    - { a: 1, b: 4, c: p, d: u, n: 1, m: 0.2 }
    - { a: 1, b: 7, c: q, d: v, n: 2, m: 0.9 }
    - { a: 2, b: 5, c: p, d: u, n: 3, m: 0.4 }
    - { a: 2, b: 2, c: q, d: v, n: 4, m: 0.6 }
    - { a: 3, b: 9, c: p, d: u, n: 5, m: 0.8 }
    - { a: 3, b: 3, c: q, d: v, n: 6, m: 0.3 }
";

/// Multi-word text fixtures so `lineWidth`, `lineHeight`, and `textOverflow`
/// visibly wrap, space, and truncate labels.
const TEXT_DATA: &str = "data:
  t:
    - { a: 1, b: 4, c: p, d: u, n: 1, m: 0.2, lbl: 'alpha beta gamma' }
    - { a: 2, b: 7, c: q, d: u, n: 2, m: 0.9, lbl: 'delta epsilon' }
    - { a: 3, b: 5, c: p, d: v, n: 3, m: 0.4, lbl: 'zeta eta theta' }
    - { a: 5, b: 9, c: q, d: v, n: 4, m: 0.6, lbl: 'iota kappa' }
    - { a: 6, b: 2, c: p, d: w, n: 5, m: 0.8, lbl: 'lambda mu nu' }
    - { a: 8, b: 6, c: q, d: w, n: 6, m: 0.3, lbl: 'xi omicron pi' }
";

/// A chart of one `mark` with `options`, each written as `key: value`. A later
/// one takes the place of an earlier one with its key.
fn chart(mark: &str, options: &[(&str, &str)]) -> String {
    let mut kept: Vec<(&str, &str)> = Vec::new();
    for &(key, value) in options {
        match kept.iter_mut().find(|(k, _)| *k == key) {
            Some(earlier) => earlier.1 = value,
            None => kept.push((key, value)),
        }
    }
    // Three options of the probe's own: a mark written with no `data`, one on a
    // plot that two frames split into two columns and two rows, and a map of
    // points and not of shapes.
    let mut own = |name: &str| {
        let at = kept.iter().position(|(key, _)| *key == name);
        at.map(|at| kept.remove(at)).is_some()
    };
    let (dataless, split_over) = (own("dataless"), own("split"));
    let places = own("places");
    let written: String = kept
        .iter()
        .map(|(key, value)| format!("    {key}: {value}\n"))
        .collect();
    let uses_stack_data = matches!(mark, "area" | "areaX" | "areaY")
        && kept
            .iter()
            .any(|(k, _)| matches!(*k, "offset" | "order" | "reverse"));
    let data = if places {
        PLACES
    } else if mark == "geo" {
        SHAPES
    } else if matches!(
        mark,
        "text" | "textX" | "textY" | "axisX" | "axisY" | "axisFx" | "axisFy"
    ) {
        TEXT_DATA
    } else if uses_stack_data {
        STACK_DATA
    } else {
        DATA
    };
    // A globe is drawn through a projection, and only there.
    let plot = if matches!(mark, "sphere" | "graticule") {
        "projectionType: orthographic\n"
    } else {
        ""
    };
    // Facet axis and grid marks only draw on a faceted plot; supply a sibling
    // `dot` with matching `fx` or `fy` facets (using multi-word `lbl` when
    // probing text wrapping/overflow/weight on facet axes).
    let sibling = if matches!(mark, "axisFx" | "axisFy" | "gridFx" | "gridFy") {
        let multi_word = matches!(mark, "axisFx" | "axisFy")
            && kept.iter().any(|(k, _)| {
                matches!(
                    *k,
                    "lineWidth" | "lineHeight" | "textOverflow" | "fontWeight"
                )
            });
        // A probe that gives the mark rows of its own splits both by one column.
        let shared = kept
            .iter()
            .any(|&(k, v)| matches!(k, "fx" | "fy") && v == "c");
        let facet_col = if multi_word {
            "lbl"
        } else if shared {
            "c"
        } else if matches!(mark, "axisFx" | "gridFx") {
            "a"
        } else {
            "b"
        };
        let facet_ch = if matches!(mark, "axisFx" | "gridFx") {
            "fx"
        } else {
            "fy"
        };
        format!("  - {{ mark: dot, data: {{ from: t }}, x: a, y: b, {facet_ch}: {facet_col} }}\n")
    } else if dataless {
        // Its ticks are along the axis of another mark's rows.
        "  - { mark: dot, data: { from: t }, x: a, y: b }\n".to_string()
    } else {
        String::new()
    };
    let frames = if split_over {
        "  - { mark: frame, fx: u, fy: p }\n  - { mark: frame, fx: v, fy: q }\n"
    } else {
        ""
    };
    let from = if dataless {
        ""
    } else {
        "    data: { from: t }\n"
    };
    format!("params:\n  p: {{ select: single }}\n{data}plot:\n{sibling}{frames}  - mark: {mark}\n{from}{written}{plot}")
}

fn pairs(written: &'static str) -> Vec<(&'static str, &'static str)> {
    written
        .split(", ")
        .filter_map(|pair| pair.split_once(": "))
        .collect()
}

/// The options on `mark` that change nothing.
fn passed_over(mark: &str, options: &[&'static str]) -> Vec<String> {
    let mut base = pairs(channels(mark));
    base.extend([("fill", "steelblue"), ("stroke", "black")]);
    assert!(
        drawn(&chart(mark, &base), false).is_some(),
        "`{mark}` does not draw"
    );
    options
        .iter()
        .copied()
        .filter(|key| mark_option_support(mark, key) == Support::Read)
        .filter(|key| !READOUT_OPTION_KEYS.contains(key) && !acts_on_nothing(mark, key))
        .filter(|&key| {
            let mut with = base.clone();
            // A line named a fill and no stroke is drawn in the fill's colour.
            if key == "fill" {
                with.retain(|(name, _)| *name != "stroke");
            }
            if key == "color" {
                with.retain(|(name, _)| !matches!(*name, "fill" | "stroke"));
            }
            // A label with a place on both axes has no use for the frame.
            if key == "frameAnchor" && !matches!(mark, "axisX" | "axisY" | "axisFx" | "axisFy") {
                with.retain(|(name, _)| !matches!(*name, "x" | "y"));
            }
            // On axis marks, pair each inset side with the matching anchor edge
            // and use multi-word band labels when probing wrapping/overflow/weight.
            if matches!(mark, "axisX" | "axisY" | "axisFx" | "axisFy") {
                match key {
                    "insetTop" => with.push(("anchor", "top")),
                    "insetBottom" => with.push(("anchor", "bottom")),
                    "insetLeft" => with.push(("anchor", "left")),
                    "insetRight" => with.push(("anchor", "right")),
                    "lineWidth" | "lineHeight" | "textOverflow" | "fontWeight"
                        if matches!(mark, "axisX" | "axisY") =>
                    {
                        let ch = if mark == "axisX" { "x" } else { "y" };
                        with.retain(|(name, _)| *name != ch);
                        with.push((ch, "lbl"));
                    }
                    _ => {}
                }
            }
            // On facet grid marks, `anchor` chooses which edge a single-bound
            // gridline attaches to (`y` on `gridFx`, `x` on `gridFy`).
            if key == "anchor" && mark == "gridFx" {
                with.push(("y", "b"));
            } else if key == "anchor" && mark == "gridFy" {
                with.push(("x", "a"));
            }
            // Facet axes default to `tickSize: 0`; enable ticks when probing
            // stroke options so ticks/domain line are present to compare.
            if matches!(mark, "axisFx" | "axisFy")
                && matches!(
                    key,
                    "stroke"
                        | "strokeOpacity"
                        | "strokeWidth"
                        | "strokeDasharray"
                        | "strokeDashoffset"
                        | "strokeLinecap"
                )
            {
                with.push(("tickSize", "5"));
            }
            // A link or arrow with both x1 and x2 set has no fallback for `x`
            // (and symmetrically for `y`).
            if matches!(mark, "link" | "arrow" | "area") {
                if key == "x" {
                    with.retain(|(name, _)| *name != "x2");
                } else if key == "y" {
                    with.retain(|(name, _)| *name != "y2");
                }
            }
            // On `bar*` / `rect*`, `z` alone only splits series; pair it with
            // `order: z` so grouping affects segment stacking order.
            if matches!(mark, "barX" | "barY" | "rect" | "rectX" | "rectY") && key == "z" {
                with.push(("order", "z"));
            }
            // Bare `area` with explicit x1/x2/y1/y2 ignores stack options and
            // has no bare `x` channel for `{ channel: '-x' }`; switch to
            // single-value `y: b` over `x: a` so offset/order/reverse/sort
            // exercise stacking and row sorting.
            if mark == "area" && matches!(key, "offset" | "order" | "reverse" | "sort") {
                with.retain(|(name, _)| !matches!(*name, "x1" | "x2" | "y1" | "y2"));
                with.push(("x", "a"));
                with.push(("y", "b"));
            }
            // `areaX` has `y` as its along axis; pair `offset`/`order`/`reverse`
            // with `x: b, y: a` so `STACK_DATA` stacks two series at each `y`.
            if mark == "areaX" && matches!(key, "offset" | "order" | "reverse") {
                with.push(("x", "b"));
                with.push(("y", "a"));
            }
            // `rect` / `rectX` / `rectY` with `interval` expand a single
            // positional channel instead of pre-specified end pairs.
            if key == "interval" {
                match mark {
                    "rect" => {
                        with.retain(|(name, _)| !matches!(*name, "x1" | "x2" | "y1" | "y2"));
                        with.push(("x", "a"));
                        with.push(("y", "b"));
                    }
                    "rectY" => {
                        with.retain(|(name, _)| !matches!(*name, "x1" | "x2"));
                        with.push(("x", "a"));
                    }
                    "rectX" => {
                        with.retain(|(name, _)| !matches!(*name, "y1" | "y2"));
                        with.push(("y", "a"));
                    }
                    _ => {}
                }
            }
            // `rectX` / `rectY` with `order` / `reverse` / `z` need rows sharing
            // an interval bucket so stacking order changes pixel positions.
            if matches!(mark, "rectX" | "rectY")
                && matches!(key, "offset" | "order" | "reverse" | "z")
            {
                with.retain(|(name, _)| !matches!(*name, "x1" | "x2" | "y1" | "y2"));
                if mark == "rectY" {
                    with.push(("x1", "0"));
                    with.push(("x2", "1"));
                    with.push(("y", "b"));
                } else {
                    with.push(("y1", "0"));
                    with.push(("y2", "1"));
                    with.push(("x", "b"));
                }
            }
            // `rect` with `offset` / `order` / `reverse` / `z`: use `y` value
            // stacking over a shared x interval.
            if mark == "rect" && matches!(key, "offset" | "order" | "reverse" | "z") {
                with.retain(|(name, _)| !matches!(*name, "y1" | "y2"));
                with.push(("x1", "0"));
                with.push(("x2", "1"));
                with.push(("y", "b"));
            }
            // A straight 2-point link has no interior vertex or corner; a step
            // curve has both.
            if mark == "link"
                && matches!(
                    key,
                    "strokeLinejoin" | "strokeMiterlimit" | "markerMid" | "fillOpacity"
                )
            {
                with.push(("curve", "step"));
            }
            // A default dot is a circle, which is rotationally symmetric; use a
            // triangle so `rotate` visibly turns the symbol.
            if matches!(mark, "dot" | "dotX" | "dotY") && key == "rotate" {
                with.push(("symbol", "triangle"));
            }
            // An axis's ticks are counted, spaced or at an interval where no row
            // places them, and are put in order and in series for `select` to pick from.
            let axis_or_grid = mark.starts_with("axis") || mark.starts_with("grid");
            if axis_or_grid && matches!(key, "interval" | "ticks" | "tickSpacing") {
                with.retain(|(name, _)| !matches!(*name, "x" | "y"));
                with.push(("dataless", "true"));
            }
            if axis_or_grid && matches!(key, "sort" | "reverse" | "z") {
                with.push(("select", "last"));
            }
            // A facet axis or grid mark reads the panels its rows name, each of
            // `c`'s two holding several of them.
            let own = match mark {
                "axisFx" | "gridFx" => Some(("fx", "c")),
                "axisFy" | "gridFy" => Some(("fy", "c")),
                _ => None,
            };
            if matches!(
                key,
                "filter" | "select" | "sort" | "reverse" | "z" | "text" | "facet"
            ) {
                with.extend(own);
            }
            // Which of a panel's rows is picked shows in the text of its name.
            if own.is_some()
                && mark.starts_with("axis")
                && matches!(key, "select" | "sort" | "reverse" | "z")
            {
                with.push(("text", "lbl"));
            }
            // A frame names a panel by its value.
            if mark == "frame" && matches!(key, "fx" | "fy" | "facet") {
                with.push(("split", "over"));
            }
            with.extend(pairs(beside(key)));
            // A density that writes one option of its grid or its curve is drawn
            // as Mosaic's, so it is one already here, and the option alone
            // makes the difference.
            match mark {
                "raster" | "heatmap" | "contour" | "density" if GRID_OPTION_KEYS.contains(&key) => {
                    with.push(if key == "pixelSize" {
                        ("pad", "1")
                    } else {
                        ("pixelSize", "9")
                    });
                }
                "densityX" | "densityY" if CURVE_OPTION_KEYS.contains(&key) => {
                    with.push(if key == "bandwidth" {
                        ("normalize", "false")
                    } else {
                        ("bandwidth", "40")
                    });
                    if matches!(key, "stack" | "offset" | "normalize" | "order") {
                        with.push(("fill", "c"));
                    }
                    if matches!(key, "offset" | "order") {
                        with.push(("stack", "true"));
                    }
                    // Each is read by the shape the curve is drawn as.
                    if key.starts_with("marker") {
                        with.push(("type", if mark == "densityX" { "lineX" } else { "lineY" }));
                    }
                    if matches!(key, "r" | "rotate" | "symbol") {
                        with.push(("type", if mark == "densityX" { "dotX" } else { "dotY" }));
                    }
                    if key == "rotate" {
                        with.push(("symbol", "triangle"));
                    }
                }
                // The options of its dots, and the ones that hide, order and pick
                // them, are tried on the grid they are read with.
                "density" | "contour"
                    if matches!(
                        key,
                        "r" | "rotate" | "symbol" | "z" | "filter" | "sort" | "reverse" | "select"
                    ) =>
                {
                    with.retain(|(name, _)| *name != "z");
                    with.push(("pixelSize", "9"));
                    if key == "rotate" {
                        with.push(("symbol", "triangle"));
                    }
                }
                "hexbin" if key == "z" => with.push(("binWidth", "300")),
                "hexbin" if key == "symbol" => with.push(("type", "dot")),
                "geo" if key == "r" => with.push(("places", "true")),
                // Lines have no area to fill.
                "contour" if key == "fillOpacity" => with.push(("fill", "density")),
                _ => {}
            }
            // In series of one row each, the pick has nothing to choose between,
            // and an error bar has no length.
            if (own.is_some() || mark.starts_with("errorbar")) && key == "reverse" {
                with.retain(|(name, _)| *name != "z");
            }
            if mark == "frame" && key == "facet" {
                with.push(("fx", "u"));
            }
            // The plot drops the rows a `filter` or `select` leaves out, and puts
            // the rest in order, before the mark is asked to draw them.
            let split = FACET_OPTION_KEYS.contains(&key)
                || matches!(
                    key,
                    "filter" | "select" | "sort" | "reverse" | "facetAnchor" | "clip"
                )
                || (axis_or_grid && key == "z");
            let tried = match (mark, key) {
                ("frame", "fx") => &["u"][..],
                ("frame", "fy") => &["p"][..],
                _ => values(key),
            };
            let without = drawn(&chart(mark, &with), split).unwrap_or_default();
            !tried.iter().any(|&value| {
                let mut set = with.clone();
                set.push((key, value));
                drawn(&chart(mark, &set), split).is_some_and(|scene| scene != without)
            })
        })
        .map(|key| format!("{mark}: {key}"))
        .collect()
}

#[test]
fn each_option_said_to_be_read_changes_the_chart() {
    let drawn_marks: Vec<_> = SCHEMA_MARK_OPTIONS
        .iter()
        .filter(|(mark, _)| {
            MarkKind::from_wire(mark).is_some_and(|k| k.status() == ImplStatus::Implemented)
        })
        .collect();
    assert!(drawn_marks.len() >= 23, "{} marks", drawn_marks.len());
    let silent: BTreeSet<String> = std::thread::scope(|scope| {
        let threads: Vec<_> = drawn_marks
            .chunks(drawn_marks.len().div_ceil(4))
            .map(|marks| {
                scope.spawn(move || {
                    marks
                        .iter()
                        .flat_map(|(mark, options)| passed_over(mark, options))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        threads
            .into_iter()
            .flat_map(|thread| thread.join().expect("a probe panicked"))
            .collect()
    });
    assert!(
        silent.is_empty(),
        "said to be read, and changing nothing:\n{}",
        silent.into_iter().collect::<Vec<_>>().join("\n")
    );
}

/// An opacity, a stroke width, a series or a specialist mark's own option worked
/// out from an expression, or from a group of rows, draws as one read from a column does.
#[test]
fn a_calculated_paint_option_changes_the_chart() {
    for (mark, key, value) in [
        ("dot", "opacity", "{ sql: m / 2 }"),
        ("dot", "fillOpacity", "{ sql: m / 2 }"),
        ("dot", "strokeOpacity", "{ sql: m / 2 }"),
        ("dot", "strokeWidth", "{ sql: m * 9 }"),
        ("line", "z", "{ sql: upper(c) }"),
        ("areaY", "z", "{ sql: upper(c) }"),
        ("dot", "fillOpacity", "{ avg: m }"),
        ("dot", "strokeWidth", "{ sum: n }"),
        ("vector", "length", "{ sql: m * 9 }"),
        ("vector", "rotate", "{ sql: m * 90 }"),
        ("hexagon", "r", "{ sql: m * 9 }"),
        ("hull", "z", "{ sql: upper(c) }"),
        ("delaunayMesh", "z", "{ sql: upper(c) }"),
        ("denseLine", "z", "{ sql: upper(c) }"),
        ("rasterTile", "weight", "{ sql: m * 9 }"),
    ] {
        let mut options = pairs("x: a, y: b, fill: steelblue, stroke: black");
        let without = drawn(&chart(mark, &options), false).expect("it draws");
        options.push((key, value));
        let with = drawn(&chart(mark, &options), false);
        assert!(
            with.is_some_and(|scene| scene != without),
            "{mark} {key}: {value}"
        );
    }
}

/// A width in pixels on a mark that groups its rows is a width, and no column to
/// group by.
#[test]
fn a_width_in_pixels_draws_on_a_grouped_mark() {
    let mut options = pairs("x: c, y: b, fill: steelblue, stroke: black");
    options.push(("opacity", "{ avg: m }"));
    let without = drawn(&chart("dot", &options), false).expect("it draws");
    options.push(("strokeWidth", "5px"));
    let with = drawn(&chart("dot", &options), false).expect("it draws");
    assert_ne!(with, without);
}

/// A `fill` on a line is the line's colour, and fills the shape the line makes
/// where a `fillOpacity` stands beside it. Observable Plot then draws no line
/// unless a `stroke` asks for one.
#[test]
fn a_fill_opacity_on_a_line_fills_its_shape() {
    for (mark, more) in [
        ("line", ""),
        ("lineX", ""),
        ("lineY", ""),
        ("link", ", curve: step"),
    ] {
        let count = |written: &'static str| {
            let set: Vec<_> = pairs(channels(mark))
                .into_iter()
                .chain(pairs(written))
                .chain(pairs(more.trim_start_matches(", ")))
                .collect();
            drawn(&chart(mark, &set), false).expect("it draws")
        };
        let (line, shape) = (
            count("fill: orange"),
            count("fill: orange, fillOpacity: 0.4"),
        );
        let both = count("fill: orange, fillOpacity: 0.4, stroke: black");
        assert_ne!(line, shape, "{mark}");
        assert!(
            both.len() > shape.len(),
            "{mark}: the line is drawn as well"
        );
        // Nothing is filled without a colour to fill it with.
        let black = count("stroke: black");
        assert_eq!(count("stroke: black, fillOpacity: 0.4"), black, "{mark}");
        let none = count("stroke: black, fill: none, fillOpacity: 0.4");
        assert_eq!(none, black, "{mark}");
    }
    // A column splits the shapes as a `stroke` splits the lines.
    let of = |fill: &'static str| {
        let mut set = pairs("x: a, y: b, fillOpacity: 0.4");
        set.push(("fill", fill));
        drawn(&chart("line", &set), false).expect("it draws")
    };
    assert_ne!(of("c"), of("orange"));
    assert_ne!(of("n"), of("c"));
}

/// With no `fillOpacity` a line has one colour: its `stroke`, or a `fill` with no
/// `stroke` beside it. A link takes that from a column and a line does not, and
/// where a `stroke` column holds no value the `fill` stands in for it.
#[test]
fn a_line_that_fills_no_shape_wears_one_colour() {
    for mark in ["line", "lineX", "lineY", "link"] {
        let draw = |written: &'static str| {
            let mut set = pairs(channels(mark));
            set.extend(pairs(written));
            drawn(&chart(mark, &set), false).expect("it draws")
        };
        let plain = draw("");
        assert_ne!(draw("fill: orange"), plain, "{mark}");
        assert_eq!(draw("fill: none"), plain, "{mark}");
        for stroke in ["stroke: black", "stroke: c"] {
            let beside = |fill: &str| {
                let written: &'static str = format!("{stroke}, fill: {fill}").leak();
                draw(written)
            };
            assert_eq!(beside("orange"), draw(stroke), "{mark} {stroke}");
            assert_eq!(beside("d"), draw(stroke), "{mark} {stroke}");
        }
        assert_eq!(draw("fill: c") == plain, mark != "link", "{mark}");
        let gaps = |fill: &str| {
            let mut set = pairs(channels(mark));
            set.push(("stroke", "c"));
            let spec = chart(mark, &set)
                .replace("c: p", "c: null")
                .replace("stroke: c", &format!("stroke: c{fill}"));
            drawn(&spec, false).expect("it draws")
        };
        assert_ne!(gaps("\n    fill: orange"), gaps(""), "{mark}");
        // A row with no stroke of its own and no fill has no ink at all.
        assert_ne!(gaps("\n    fill: none"), gaps(""), "{mark}");
    }
}

/// A note says a line's `fill` is not used just where the chart is the same
/// without it, however its `stroke` is written. One with no opacity asks for no
/// ink, so it draws what `none` does and has no note either.
#[test]
fn a_fill_is_said_to_be_unused_where_a_line_is_the_same_without_it() {
    let strokes = [
        "",
        "black",
        "'#333'",
        "none",
        "currentColor",
        "'rgb(1, 2, 3)'",
        "$ink",
        "var(--plot-background)",
        "c",
        "{ sql: upper(c) }",
    ];
    let fills = [
        "orange",
        "'#f80'",
        "'rgb(9, 8, 7)'",
        "$ink",
        "c",
        "{ sql: upper(c) }",
    ];
    for mark in ["line", "lineX", "lineY", "link"] {
        for stroke in strokes {
            for opacity in ["", "0.4"] {
                let spec = |fill: &str| {
                    let set: String =
                        [("stroke", stroke), ("fillOpacity", opacity), ("fill", fill)]
                            .iter()
                            .filter(|(_, value)| !value.is_empty())
                            .map(|(key, value)| format!("\n    {key}: {value}"))
                            .collect();
                    // `insetTop` is a place to write the rest in.
                    let mut base = pairs(channels(mark));
                    base.push(("insetTop", "0"));
                    chart(mark, &base)
                        .replacen("params:\n", "params:\n  ink: orange\n", 1)
                        .replace("\n    insetTop: 0", &set)
                };
                let read = |fill: &str| {
                    let spec = spec(fill);
                    let parsed = parse_spec(&spec, Format::Yaml).expect("parses").spec;
                    let marks = collect_marks(&parsed);
                    let said = idle_density_options(marks[0], &parsed.params)
                        .iter()
                        .any(|(key, _)| *key == "fill");
                    (said, drawn(&spec, false).expect("it draws"))
                };
                let (_, without) = read("");
                for fill in fills {
                    let (said, drawing) = read(fill);
                    let same = drawing == without;
                    assert_eq!(said, same, "{mark} {stroke} {opacity} {fill}");
                }
                let none = read("none");
                assert!(!none.0, "{mark} {stroke} {opacity}");
                for clear in ["'#0000'", "'#ff000000'"] {
                    let found = read(clear);
                    assert!(found == none, "{mark} {stroke} {opacity} {clear}");
                }
            }
        }
    }
}

/// `fill: none` leaves a mark that draws lines in the colour it has without it.
#[test]
fn no_fill_on_a_mark_drawn_as_lines_leaves_its_lines() {
    for mark in [
        "line",
        "link",
        "arrow",
        "ruleX",
        "ruleY",
        "tickX",
        "tickY",
        "errorbarX",
        "errorbarY",
        "contour",
    ] {
        let mut set = pairs(channels(mark));
        let plain = drawn(&chart(mark, &set), false).expect("it draws");
        set.push(("fill", "none"));
        let found = drawn(&chart(mark, &set), false).expect("it draws");
        assert_eq!(found, plain, "{mark}");
    }
}

/// A density with no cells sized in pixels draws its dots as its `r`, `rotate`,
/// `symbol`, `sort`, `reverse` and `select` ask too.
#[test]
fn a_density_on_its_default_grid_draws_the_dots_it_is_asked_for() {
    let draw = |written: &'static str| {
        let mut set = pairs("x: a, y: b, fill: red");
        set.extend(pairs(written));
        drawn(&chart("density", &set), false).expect("it draws")
    };
    let plain = draw("");
    let dots = |scene: &str| {
        let tags = scene.split(']').next().expect("the path's tags");
        // A path ends in a tag of its own, which vello writes as 16.
        tags.split(", ").filter(|tag| *tag == "16").count()
    };
    assert!(dots(&plain) > 1);
    for asked in [
        "r: 9",
        "r: 9, symbol: star",
        "r: 9, symbol: star, rotate: 45",
        "sort: '-a'",
        "reverse: true",
    ] {
        let found = draw(asked);
        assert_ne!(found, plain, "{asked}");
        assert_eq!(dots(&found), dots(&plain), "{asked}");
    }
    assert_ne!(draw("r: 9, symbol: star"), draw("r: 9"));
    assert_ne!(
        draw("r: 9, symbol: star, rotate: 45"),
        draw("r: 9, symbol: star")
    );
    assert_ne!(draw("sort: a"), draw("sort: '-a'"));
    assert_eq!(draw("sort: a, reverse: true").len(), plain.len());
    assert_eq!(dots(&draw("select: first")), 1);
    assert_ne!(draw("select: first"), draw("select: last"));
}

/// The points of a smoothed grid are hidden by their group's filter, and sized
/// against the densest point of them all, hidden or not. `select` keeps one.
#[test]
fn a_grids_points_are_hidden_sized_and_picked() {
    let row = |a: i32, b: i32, keep: bool, times: usize| {
        format!("    - {{ a: {a}, b: {b}, keep: {keep} }}\n").repeat(times)
    };
    // The kept rows reach each end, so leaving the others out moves no cell.
    let kept = [(1, 1, 1), (9, 9, 2), (5, 5, 3)].map(|(a, b, n)| row(a, b, true, n));
    let hidden = row(3, 7, false, 12);
    let draw = |rows: &str, extra: &str| {
        let spec = format!(
            "data:\n  t:\n{rows}plot:\n  - {{ mark: density, data: {{ from: t }}, x: a, y: b, \
             fill: red, bandwidth: 0, pixelSize: 40, symbol: star{extra} }}\nrRange: [0, 16]\n"
        );
        drawn(&spec, false).expect("it draws")
    };
    let (kept, all) = (kept.concat(), format!("{}{hidden}", kept.concat()));
    // Where the points are, which is the path data, whatever their strength.
    let places = |scene: &str| scene.split(']').take(2).collect::<String>();
    let filtered = draw(&all, ", filter: keep");
    assert_eq!(places(&filtered), places(&draw(&kept, "")));
    assert_ne!(draw(&all, ""), draw(&kept, ""));
    let sized = places(&draw(&all, ", filter: keep, r: density"));
    let alone = places(&draw(&kept, ", r: density"));
    assert_ne!(sized, alone, "sized against the hidden");
    let (first, last) = (
        draw(&kept, ", select: first"),
        draw(&kept, ", select: last"),
    );
    assert_ne!(first, last);
    let tags = |scene: &str| scene.split(']').next().map(str::to_string);
    assert_eq!(tags(&first), tags(&last), "one point each");
    assert!(first.len() < draw(&kept, "").len());
}

/// A hexagon's `r` is a count or a summary of its own rows, and the dots drawn in
/// place of hexagons take a shape and a turn.
#[test]
fn a_hexbin_sizes_its_shapes_by_a_summary() {
    let draw = |extra: &'static str| {
        let set: Vec<_> = pairs("x: a, y: b, fill: red, binWidth: 60");
        let spec =
            chart("hexbin", &set).replace("binWidth: 60", &format!("binWidth: 60\n    {extra}"));
        drawn(&spec, false).expect("it draws")
    };
    let plain = draw("");
    let sizes = ["r: { count: }", "r: { avg: a }", "r: { max: b }"].map(draw);
    for (at, size) in sizes.iter().enumerate() {
        assert_ne!(*size, plain);
        assert!(sizes[..at].iter().all(|other| other != size), "{at}");
    }

    // Three hexagons far apart, of 1, 4 and 9 rows whose `v` is 9, 4 and 1.
    let rows: String = [(1, 1, 1, 9), (5, 5, 4, 4), (9, 9, 9, 1)]
        .iter()
        .map(|(a, b, n, v)| format!("    - {{ a: {a}, b: {b}, v: {v} }}\n").repeat(*n))
        .collect();
    let radii = |r: &str| {
        let spec = format!(
            "data:\n  t:\n{rows}plot:\n  - {{ mark: hexbin, data: {{ from: t }}, x: a, y: b, \
             fill: red, binWidth: 40, r: {r} }}\nrRange: [0, 12]\n"
        );
        let scene = drawn(&spec, false).expect("it draws");
        let data = scene
            .split('[')
            .nth(2)
            .and_then(|rest| rest.split(']').next());
        let places: Vec<f32> = data
            .expect("the path's points")
            .split(", ")
            .map(|bits| f32::from_bits(bits.parse().expect("a number")))
            .collect();
        // Six corners and the first again, of two places each. One is as wide as
        // two of its radii.
        places
            .chunks(14)
            .map(|corners| {
                let across = || corners.iter().step_by(2).copied();
                let wide = across().fold(f32::MIN, f32::max) - across().fold(f32::MAX, f32::min);
                (f64::from(wide) / 2.0 * 100.0).round() / 100.0
            })
            .collect::<Vec<_>>()
    };
    // The area goes by the value, and the largest is drawn first.
    for summary in ["{ count: }", "{ avg: v }", "{ max: v }"] {
        assert_eq!(radii(summary), [12.0, 8.0, 4.0], "{summary}");
    }
    assert_eq!(radii("{ sum: v }"), [12.0, 9.0, 9.0]);
}

/// A turn or a size written as text is that number, and splits nothing.
#[test]
fn a_number_written_as_text_is_no_column() {
    for (mark, key, number, text) in [
        ("density", "rotate", "45", "'45'"),
        ("hexbin", "rotate", "45", "'45'"),
        ("dot", "r", "6", "'6'"),
        ("density", "r", "6", "'6'"),
        ("hexbin", "r", "6", "'6'"),
    ] {
        let of = |value: &'static str| {
            let mut set = pairs("x: a, y: b, type: dot, symbol: triangle");
            set.push((key, value));
            drawn(&chart(mark, &set), false).expect("it draws")
        };
        assert_eq!(of(text), of(number), "{mark} {key}");
        let held = |value: &str| {
            let mut set = pairs("x: a, y: b, type: dot, symbol: triangle");
            set.push((key, "$held"));
            let held = format!("params:\n  held: {value}\n");
            let spec = chart(mark, &set).replacen("params:\n", &held, 1);
            drawn(&spec, false).expect("it draws")
        };
        assert_eq!(held(text), of(number), "{mark} {key} by a param");
    }
}

/// A place whose colour and size are each a summary is sized by its own, and a
/// plain column sizes places that are summed up for their colour.
#[test]
fn a_summed_up_place_keeps_its_size() {
    let place = |lon: i32, pop: i32, times: usize| {
        let row = format!(
            "    - {{ a: {lon}, pop: {pop}, geom: '{{\"type\":\"Point\",\"coordinates\":[{lon},0]}}' }}\n"
        );
        row.repeat(times)
    };
    let rows = [place(0, 90, 1), place(20, 20, 9)].concat();
    let of = |extra: &str| {
        let spec = format!(
            "data:\n  t:\n{rows}plot:\n  - {{ mark: geo, data: {{ from: t }}, {extra} }}\n"
        );
        drawn(&spec, false).expect("it draws")
    };
    let plain = of("fill: { avg: a }");
    let sizes = ["{ count: }", "pop", "{ max: a }", "{ sum: pop }"]
        .map(|r| of(&format!("fill: {{ avg: a }}, r: {r}")));
    for (at, size) in sizes.iter().enumerate() {
        assert_ne!(*size, plain, "{at}");
        assert!(sizes[..at].iter().all(|other| other != size), "{at}");
    }
}

/// The probe can fail: an option nothing reads leaves the chart as it was.
#[test]
fn an_option_nothing_reads_leaves_the_chart_as_it_was() {
    let mut options = pairs("x: a, y: b, fill: steelblue");
    let plain = drawn(&chart("dot", &options), false).expect("it draws");
    options.push(("bend", "40"));
    assert_eq!(drawn(&chart("dot", &options), false), Some(plain));
}

/// A raster that sizes its cells in pixels paints one named by a category in
/// that category's colour.
#[test]
fn a_raster_sized_in_pixels_paints_a_cell_in_its_names_colour() {
    let draw = |fill: &'static str| {
        let mut options = pairs("x: a, y: b, pixelSize: 40");
        options.push(("fill", fill));
        drawn(&chart("raster", &options), false).expect("it draws")
    };
    let named = draw("{ mode: c }");
    assert_ne!(named, draw("{ mode: d }"));
    assert_ne!(named, draw("steelblue"));
}

/// Counting a cell's rows on `fill` is the density a grid is drawn by already,
/// and a number there splits it into groups told apart by their colours.
#[test]
fn a_count_on_fill_is_the_density_and_a_number_splits_it() {
    for mark in ["raster", "heatmap"] {
        let draw = |fill: Option<&'static str>| {
            let mut options = pairs("x: a, y: b, pixelSize: 40, bandwidth: 0");
            options.extend(fill.map(|fill| ("fill", fill)));
            drawn(&chart(mark, &options), false).expect("it draws")
        };
        assert_eq!(draw(Some("{ count: }")), draw(None), "{mark}");
        let split = draw(Some("n"));
        assert_ne!(split, draw(None), "{mark}");
        assert_ne!(split, draw(Some("a")), "{mark}");
    }
}

/// Curves split by a number stack in the number's order, and a `z` in the order
/// its groups come, however many there are.
#[test]
fn a_stack_of_curves_goes_by_its_groups_own_values() {
    let rows: String = (1..=12)
        .map(|i| {
            let more = format!("        - {{ a: {i}, month: {i}, name: m{i:02} }}\n");
            more.repeat(i % 5 + 1)
        })
        .collect();
    let of = |split: &str, order: &str| {
        let text = format!(
            "data:\n    t:\n{rows}plot:\n  - {{ mark: densityY, data: {{ from: t }}, x: a, \
             z: {split}, stack: true, order: {order} }}\n"
        );
        drawn(&text, true).expect("the curves are drawn")
    };
    let expected = of("name", "name");
    assert_eq!(of("month", "month"), expected);
    assert_eq!(of("month", "z"), expected);
    assert_ne!(of("month", "'-month'"), expected);

    // A `z` beside a colour column is the one the stack goes by.
    let rows: String = (1..=6)
        .map(|i| {
            let more = format!(
                "        - {{ a: {i}, place: {}, part: q{} }}\n",
                7 - i,
                i % 2
            );
            more.repeat(i % 5 + 1)
        })
        .collect();
    let of = |order: &str| {
        let text = format!(
            "data:\n    t:\n{rows}plot:\n  - {{ mark: densityY, data: {{ from: t }}, x: a, \
             fill: part, z: place, stack: true, order: {order} }}\n"
        );
        drawn(&text, true).expect("the curves are drawn")
    };
    assert_eq!(of("z"), of("place"));
    assert_eq!(of("'-z'"), of("'-place'"));
    assert_ne!(of("z"), of("part"));
}

/// A curve drawn as circles is circles, whatever symbol is asked for.
#[test]
fn a_curve_of_circles_takes_no_symbol() {
    let of = |shape: &str, symbol: &str| {
        let set = [("x", "a"), ("type", shape), ("symbol", symbol)];
        drawn(&chart("densityY", &set), true)
    };
    let plain = of("circle", "circle");
    assert!(plain.is_some());
    assert_eq!(of("circle", "star"), plain);
    assert_ne!(of("dot", "star"), plain);
}
