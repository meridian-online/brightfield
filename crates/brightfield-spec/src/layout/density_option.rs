//! Which values the density marks, and the two marks drawn on the same grid of
//! cells, take for the options that size, smooth, measure and stack them.
//!
//! The parser names a value one of them does not take, and the query and the
//! drawing then read the mark as if the option were not written.

use indexmap::IndexMap;

use super::{
    density::DENSITY_WORD, density_groups, read_sort_spec, RowSelect, SortSpec, StackOrder,
};
use crate::ast::{Mark, ParamNode, SpecValue, ValueOrParamRef};
use crate::transform::{names_a_column, takes_aggregate};
use crate::vocab::{css_colour_keyword_rgb, is_colour_literal, MarkKind};

/// The words a grid's `interpolate` takes that fill its empty cells from the
/// ones that hold rows.
pub const FILLING_WORDS: [&str; 3] = ["nearest", "barycentric", "random-walk"];

/// Whether a mark of `kind` takes `value` for its option `key`. `None` for an
/// option that is not judged here, and for a `$param`, whose own value is.
///
/// A `denseLine` and a `rasterTile` take odd values the densities do not, such as
/// a `pixelSize` of 0, which is one cell.
#[must_use]
pub fn density_option_takes(kind: MarkKind, key: &str, value: &SpecValue) -> Option<bool> {
    use MarkKind as M;
    let curve = matches!(kind, M::DensityX | M::DensityY);
    let field = matches!(kind, M::Raster | M::Heatmap | M::Contour | M::Density);
    let tiled = matches!(kind, M::DenseLine | M::RasterTile);
    let number = || match value {
        #[allow(clippy::cast_precision_loss)]
        SpecValue::Integer(n) => Some(*n as f64),
        SpecValue::Float(n) if n.is_finite() => Some(*n),
        _ => None,
    };
    if matches!(value, SpecValue::Param(_)) {
        return None;
    }
    let unset = matches!(value, SpecValue::Null);
    let switch = unset || matches!(value, SpecValue::Bool(_));
    let word =
        |known: &[&str]| matches!(value, SpecValue::String(word) if known.contains(&word.as_str()));
    let shapes: &[&str] = match kind {
        M::Density => &["dot", "circle", "hexagon", "cell"],
        M::Hexbin => &["dot", "circle", "hexagon"],
        M::DensityX => &["areaX", "lineX", "dot", "dotX", "circle", "hexagon"],
        M::DensityY => &["areaY", "lineY", "dot", "dotY", "circle", "hexagon"],
        _ => &[],
    };
    Some(match key {
        "type" if !shapes.is_empty() => word(shapes),
        "bandwidth" if curve || field || tiled => unset || number().is_some_and(|n| n >= 0.0),
        "pad" | "pixelSize" if tiled => unset || number().is_some(),
        "width" | "height" if tiled => switch || number().is_some(),
        "pad" if field => unset || number().is_some_and(|n| n >= 0.0),
        "pixelSize" | "width" | "height" if field => unset || number().is_some_and(|n| n > 0.0),
        "interpolate" if field || kind == M::RasterTile => {
            let lower = match value {
                SpecValue::String(word) => word.to_ascii_lowercase(),
                _ => String::new(),
            };
            unset
                || ["none", "linear"].contains(&lower.as_str())
                || (field && FILLING_WORDS.contains(&lower.as_str()))
        }
        "normalize" if curve => switch || word(&["none", "sum", "max"]),
        "normalize" if kind == M::DenseLine => switch || number().is_some(),
        "stack" if curve => switch,
        "bins" | "thresholds" if curve || field => unset || number().is_some_and(|n| n >= 1.0),
        "origin" if kind == M::RasterTile => match value {
            // Each end is read on its own, and one that is no number is 0.
            SpecValue::Array(ends) => ends.iter().take(2).any(|end| match end {
                SpecValue::Integer(_) | SpecValue::Param(_) => true,
                SpecValue::Float(n) => n.is_finite(),
                _ => false,
            }),
            _ => unset,
        },
        _ => return None,
    })
}

/// Whether a `denseLine` or a `rasterTile` takes `value` for `key` from a
/// `$param`, whose text DuckDB reads as a number or a switch where a word in the
/// file is neither. `None` for the options where it makes no difference.
fn tile_takes_held(kind: MarkKind, key: &str, value: &SpecValue) -> Option<bool> {
    let number = |word: &str| word.trim().parse::<f64>().is_ok_and(f64::is_finite);
    let own = || density_option_takes(kind, key, value);
    match (kind, key) {
        (MarkKind::DenseLine | MarkKind::RasterTile, "width" | "height" | "pad") => match value {
            SpecValue::String(word) => Some(number(word)),
            _ => own(),
        },
        (MarkKind::DenseLine, "normalize") => match value {
            SpecValue::String(word) => {
                const SWITCHES: [&str; 10] =
                    ["true", "false", "t", "f", "yes", "no", "y", "n", "1", "0"];
                Some(number(word) || SWITCHES.contains(&word.to_ascii_lowercase().as_str()))
            }
            _ => own(),
        },
        (MarkKind::RasterTile, "origin") => match value {
            SpecValue::Array(ends) => {
                let plain = |end: &SpecValue| match end {
                    SpecValue::Integer(_) | SpecValue::Bool(_) => true,
                    SpecValue::Float(n) => n.is_finite(),
                    _ => false,
                };
                let spelled =
                    |end: &SpecValue| matches!(end, SpecValue::String(word) if number(word));
                // DuckDB makes no list of a number and a word that spells none.
                let word = |end: &SpecValue| match end {
                    SpecValue::String(_) => !spelled(end),
                    SpecValue::Float(n) => !n.is_finite(),
                    _ => false,
                };
                let listed = !(ends.iter().any(plain) && ends.iter().any(word));
                let read = ends.iter().take(2).any(|end| plain(end) || spelled(end));
                Some(listed && read)
            }
            _ => own(),
        },
        _ => None,
    }
}

/// What `mark` holds under `key`, read through `params`. `None` for an option
/// that is not written, or whose `$param` holds no value.
#[must_use]
pub fn held_option<'a>(
    mark: &'a Mark,
    key: &str,
    params: &'a IndexMap<String, ParamNode>,
) -> Option<&'a SpecValue> {
    match mark.options.get(key)? {
        ValueOrParamRef::Param(p) | ValueOrParamRef::Value(SpecValue::Param(p)) => {
            match params.get(&p.0)? {
                ParamNode::Value(value) => Some(value),
                _ => None,
            }
        }
        ValueOrParamRef::Value(value) => Some(value),
    }
}

/// Whether `key` is the number of cells a density of `kind` counts its rows into.
fn counts_cells(kind: MarkKind, key: &str) -> bool {
    let density = matches!(kind, MarkKind::DensityX | MarkKind::DensityY)
        || super::grid_defaults(kind).is_some();
    density && (key == "bins" || (key == "thresholds" && kind != MarkKind::Contour))
}

/// Whether `mark` holds under `key` a value it does not take, written out or held
/// by a `$param`. A number of cells is read as a written number only, so a
/// `$param` there is one; a contour's `thresholds` counts its levels.
#[must_use]
pub fn density_option_is_refused(
    mark: &Mark,
    key: &str,
    params: &IndexMap<String, ParamNode>,
) -> bool {
    let named = matches!(
        mark.options.get(key),
        Some(ValueOrParamRef::Param(_) | ValueOrParamRef::Value(SpecValue::Param(_)))
    );
    if named && counts_cells(mark.kind, key) {
        return true;
    }
    held_option(mark, key, params).is_some_and(|value| {
        let held = named.then(|| tile_takes_held(mark.kind, key, value));
        let takes = held.flatten();
        takes.or_else(|| density_option_takes(mark.kind, key, value)) == Some(false)
    })
}

/// Whether `mark` writes `key` with a value it takes, as far as the file alone
/// says: a `$param` counts, whatever it holds.
pub(super) fn writes(mark: &Mark, key: &str) -> bool {
    match mark.options.get(key) {
        None => false,
        Some(ValueOrParamRef::Param(_) | ValueOrParamRef::Value(SpecValue::Param(_))) => true,
        Some(ValueOrParamRef::Value(value)) => {
            density_option_takes(mark.kind, key, value) != Some(false)
        }
    }
}

/// The options written on a density mark, a hexbin or a line, each with a value it takes, that the
/// rest of the mark leaves with nothing to do, and why.
#[must_use]
pub fn idle_density_options(
    mark: &Mark,
    params: &IndexMap<String, ParamNode>,
) -> Vec<(&'static str, &'static str)> {
    let held = |key: &str| {
        held_option(mark, key, params)
            .filter(|_| !density_option_is_refused(mark, key, params))
            .filter(|value| !matches!(value, SpecValue::Null))
    };
    if matches!(mark.kind, MarkKind::DensityX | MarkKind::DensityY) {
        return idle_curve_options(mark, &held);
    }
    let mut idle = Vec::new();
    let word = |key: &str| match held(key) {
        Some(SpecValue::String(word)) => Some(word.as_str()),
        _ => None,
    };
    let drawn_as = word("type");
    if matches!(mark.kind, MarkKind::Density | MarkKind::Hexbin) {
        // The query is split by the columns the file names itself.
        for key in ["z", "r", "rotate", "symbol"] {
            let written = matches!(
                mark.options.get(key),
                Some(ValueOrParamRef::Value(SpecValue::String(_)))
            );
            // `density` is the word for each cell's own, and no column.
            let own = |name: &str| mark.kind == MarkKind::Density && name == DENSITY_WORD;
            let column = |name: &str| names_a_column(key, name) && !(key == "r" && own(name));
            if !written && word(key).is_some_and(column) {
                idle.push((key, "by a param that names a column"));
            }
        }
    }
    match mark.kind {
        MarkKind::Density if drawn_as == Some("cell") => {
            for key in ["r", "rotate", "symbol"] {
                if held(key).is_some() {
                    idle.push((key, "on a density drawn as cells"));
                }
            }
        }
        MarkKind::Density
            if matches!(drawn_as, Some("circle" | "hexagon")) && held("symbol").is_some() =>
        {
            idle.push(("symbol", "on a density drawn as circles or hexagons"));
        }
        MarkKind::Contour
            if matches!(
                held("sort").and_then(read_sort_spec),
                Some(by) if is_a_place(&by, mark)
            ) =>
        {
            idle.push(("sort", "by a place on x or y, which a contour has none of"));
        }
        MarkKind::AxisFx | MarkKind::AxisFy | MarkKind::GridFx | MarkKind::GridFy
            if mark.data.is_none() =>
        {
            for key in ["title", "tip", "channels"] {
                if held(key).is_some() {
                    idle.push((key, "on the names of small charts with no `data`"));
                }
            }
        }
        MarkKind::Hexbin if drawn_as != Some("dot") && held("symbol").is_some() => {
            idle.push(("symbol", "on a `hexbin` whose `type` is not `dot`"));
        }
        // A contour has no one place on x or y to be picked by.
        MarkKind::Contour
            if word("select")
                .and_then(RowSelect::from_wire)
                .is_some_and(|by| !matches!(by, RowSelect::First | RowSelect::Last)) =>
        {
            idle.push((
                "select",
                "by a place on x or y, which a contour has none of",
            ));
        }
        MarkKind::Line | MarkKind::LineX | MarkKind::LineY | MarkKind::Link
            if held("fillOpacity").is_some() && mark.options.get("fill").is_none() =>
        {
            idle.push(("fillOpacity", "on a line with no `fill`"));
        }
        MarkKind::Line | MarkKind::LineX | MarkKind::LineY | MarkKind::Link => {
            idle.extend(
                dropped_fill(mark, held("fillOpacity").is_some()).map(|because| ("fill", because)),
            );
        }
        _ => {}
    }
    if super::grid_defaults(mark.kind).is_none()
        && !matches!(mark.kind, MarkKind::DenseLine | MarkKind::RasterTile)
    {
        return idle;
    }
    if held("pixelSize").is_some() && held("width").is_some() && held("height").is_some() {
        idle.push(("pixelSize", "beside a `width` and a `height`"));
    }
    if super::density_in_pixels(mark) {
        for key in ["bins", "thresholds"] {
            if counts_cells(mark.kind, key) && held(key).is_some() {
                idle.push((key, "on a density whose cells are sized in pixels"));
            }
        }
    }
    let summed = matches!(mark.kind, MarkKind::Raster | MarkKind::Heatmap)
        && match mark.options.get("fill") {
            Some(ValueOrParamRef::Value(SpecValue::Aggregate { column, .. })) => column.is_some(),
            Some(ValueOrParamRef::Value(SpecValue::Transform(t))) => t.expr.aggregates(),
            _ => false,
        };
    let linear = matches!(held("interpolate"),
        Some(SpecValue::String(word)) if word.eq_ignore_ascii_case("linear"));
    if summed && linear {
        let because = "as `linear` on cells coloured by a summary of their rows";
        idle.push(("interpolate", because));
    }
    idle
}

/// Whether `sort` goes by where a thing is on x or y: by the channel, or by the
/// column `mark` reads there.
fn is_a_place(sort: &SortSpec, mark: &Mark) -> bool {
    match sort {
        SortSpec::None => false,
        SortSpec::Channel { channel, .. } => matches!(channel.as_str(), "x" | "y"),
        SortSpec::Column { name, .. } => ["x", "y"].iter().any(|key| {
            matches!(
                mark.options.get(*key),
                Some(ValueOrParamRef::Value(SpecValue::String(column))) if column == name
            )
        }),
    }
}

/// What a line or a link has for a colour under one key.
enum WrittenInk {
    /// Nothing, or a word that asks for no ink.
    Unset,
    /// `currentColor`, which is passed over as if the key were not written.
    Inherited,
    /// A colour in a form that is not read, such as `rgb(1, 2, 3)`.
    Unread,
    /// A `$param`, which no colour is read from.
    Param,
    Colour,
    Column,
}

/// Whether `word` is a colour in hex digits with no opacity at all.
fn is_clear_hex(word: &str) -> bool {
    word.strip_prefix('#').is_some_and(|hex| {
        (hex.len() == 4 && hex.ends_with('0')) || (hex.len() == 8 && hex.ends_with("00"))
    })
}

/// What `mark` has for a colour under `key`, where `none`, or a `fill` with no
/// opacity, is no ink.
fn written_ink(mark: &Mark, key: &str) -> WrittenInk {
    let value = match mark.options.get(key) {
        None | Some(ValueOrParamRef::Value(SpecValue::Null)) => return WrittenInk::Unset,
        Some(ValueOrParamRef::Param(_) | ValueOrParamRef::Value(SpecValue::Param(_))) => {
            return WrittenInk::Param;
        }
        Some(ValueOrParamRef::Value(value)) => value,
    };
    match value {
        SpecValue::String(written) => {
            let page = written.split_whitespace().collect::<String>() == "var(--plot-background)";
            let word = written.trim().to_ascii_lowercase();
            match word.as_str() {
                "none" | "transparent" => WrittenInk::Unset,
                // A clear `stroke` still outranks the `fill`, and draws no line.
                word if key == "fill" && is_clear_hex(word) => WrittenInk::Unset,
                "currentcolor" => WrittenInk::Inherited,
                word if !is_colour_literal(word) => WrittenInk::Column,
                word if word.starts_with('#') || page || css_colour_keyword_rgb(word).is_some() => {
                    WrittenInk::Colour
                }
                _ => WrittenInk::Unread,
            }
        }
        // A summary the mark is not grouped for has a note of its own.
        SpecValue::Transform(t) if t.expr.aggregates() && !takes_aggregate(mark.kind, key) => {
            WrittenInk::Unset
        }
        SpecValue::Transform(_) | SpecValue::Aggregate { .. } => WrittenInk::Column,
        _ => WrittenInk::Unset,
    }
}

/// Why the `fill` of a line or a link is passed over, where it is. Without a
/// `fillOpacity` there is no shape to fill, and the line has its `stroke`'s
/// colour before its `fill`'s.
fn dropped_fill(mark: &Mark, fills: bool) -> Option<&'static str> {
    let column = match written_ink(mark, "fill") {
        WrittenInk::Unset => return None,
        WrittenInk::Param => return Some("through a param on a line"),
        WrittenInk::Unread => return Some("as a colour that is neither a name nor hex digits"),
        WrittenInk::Inherited if fills => return Some("as `currentColor` on a line"),
        WrittenInk::Colour | WrittenInk::Column if fills => return None,
        WrittenInk::Column => true,
        WrittenInk::Inherited | WrittenInk::Colour => false,
    };
    // A `stroke` that says to draw no line outranks the `fill` too.
    let clear = matches!(
        mark.options.get("stroke"),
        Some(ValueOrParamRef::Value(SpecValue::String(word)))
            if matches!(word.trim().to_ascii_lowercase().as_str(), "none" | "transparent")
    );
    match written_ink(mark, "stroke") {
        WrittenInk::Column => Some(
            "on a line with no `fillOpacity`, except where the column its `stroke` reads is empty",
        ),
        stroke if clear || matches!(stroke, WrittenInk::Colour) => {
            Some("beside a `stroke` on a line with no `fillOpacity`")
        }
        _ if column && mark.kind != MarkKind::Link => {
            Some("by a column on a line with no `fillOpacity`")
        }
        _ => None,
    }
}

/// The options written on a `densityX` or a `densityY` that the shape its `type`
/// names passes over, each with why.
fn idle_curve_options<'a>(
    mark: &Mark,
    held: &impl Fn(&str) -> Option<&'a SpecValue>,
) -> Vec<(&'static str, &'static str)> {
    let drawn_as = match held("type") {
        Some(SpecValue::String(shape)) => shape.as_str(),
        _ => "area",
    };
    let (line, area) = (drawn_as.starts_with("line"), drawn_as.starts_with("area"));
    let stacked = area && matches!(held("stack"), Some(SpecValue::Bool(true)));
    let round = matches!(drawn_as, "circle" | "hexagon");
    let order = match mark.options.get("order") {
        Some(ValueOrParamRef::Value(SpecValue::String(word))) => StackOrder::from_wire(word),
        _ => None,
    };
    let groups = density_groups(mark);
    let strange = order
        .as_ref()
        .and_then(StackOrder::column)
        .is_some_and(|column| !groups.contains(&column));
    let idle = |key: &str| match key {
        "curve" | "tension" if !(line || area) => Some("on a density drawn as dots"),
        "marker" | "markerStart" | "markerMid" | "markerEnd" if !line => {
            Some("on a density not drawn as a line")
        }
        "r" | "rotate" | "symbol" if line || area => Some("on a density not drawn as dots"),
        "symbol" if round => Some("on a density drawn as circles or hexagons"),
        "offset" | "order" if !stacked => Some("on a density that does not stack"),
        "order" if strange => Some("by a column that does not split the density"),
        "stack" if held("stack") == Some(&SpecValue::Bool(true)) && !area => {
            Some("on a density not drawn as an area")
        }
        _ => None,
    };
    super::CURVE_OPTION_KEYS
        .iter()
        .filter(|key| held(key).is_some())
        .filter_map(|&key| Some((key, idle(key)?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Component;
    use crate::parse::{parse_spec, Format};

    fn mark(yaml: &str) -> Mark {
        let spec = format!("plot:\n- {{ data: {{ from: t }}, x: a, y: b, {yaml} }}\n");
        let parsed = parse_spec(&spec, Format::Yaml).expect("parses").spec;
        let Some(Component::Plot(plot)) = parsed.root else {
            panic!("a plot");
        };
        match plot.items.into_iter().next() {
            Some(Component::Mark(mark)) => mark,
            other => panic!("a mark, not {other:?}"),
        }
    }

    #[test]
    fn a_density_names_the_options_the_shape_it_is_drawn_as_passes_over() {
        let idle = |options: &str| -> Vec<&str> {
            idle_density_options(
                &mark(&format!("mark: densityY, {options}")),
                &IndexMap::new(),
            )
            .into_iter()
            .map(|(key, _)| key)
            .collect()
        };
        assert_eq!(idle("marker: dot, r: 3"), ["marker", "r"]);
        assert_eq!(idle("type: lineY, marker: dot, symbol: star"), ["symbol"]);
        assert_eq!(idle("type: dot, curve: step, r: 3"), ["curve"]);
        assert_eq!(idle("type: circle, symbol: star"), ["symbol"]);
        assert_eq!(idle("type: hexagon, symbol: star, r: 3"), ["symbol"]);
        assert_eq!(idle("order: value"), ["order"]);
        assert_eq!(idle("stack: true, z: c, order: d"), ["order"]);
        assert!(idle("stack: true, z: c, order: '-c'").is_empty());
        assert_eq!(idle("offset: normalize, z: c"), ["offset"]);
        assert_eq!(idle("stack: false, offset: center"), ["offset"]);
        assert!(idle("stack: true, offset: center").is_empty());
        assert_eq!(idle("type: lineY, stack: true"), ["stack"]);
        assert!(idle("stack: true, order: value, curve: step").is_empty());
        assert!(idle_density_options(&mark("mark: dot, marker: dot"), &IndexMap::new()).is_empty());
    }

    /// What a `$param` holds settles what the options beside it do.
    #[test]
    fn an_idle_option_is_judged_by_what_the_params_hold() {
        let idle = |stack: SpecValue, shape: &str| {
            let params = IndexMap::from([
                ("s".to_string(), ParamNode::Value(stack)),
                (
                    "t".to_string(),
                    ParamNode::Value(SpecValue::String(shape.to_string())),
                ),
            ]);
            let mark = mark("mark: densityY, type: $t, stack: $s, offset: normalize, r: 3");
            idle_density_options(&mark, &params)
                .into_iter()
                .map(|(key, _)| key)
                .collect::<Vec<_>>()
        };
        assert_eq!(idle(SpecValue::Bool(true), "areaY"), ["r"]);
        assert_eq!(idle(SpecValue::Bool(false), "areaY"), ["offset", "r"]);
        assert_eq!(idle(SpecValue::Bool(true), "dot"), ["offset", "stack"]);
    }

    #[test]
    fn a_grid_names_the_options_its_others_leave_with_nothing_to_do() {
        let idle = |options: &str| idle_density_options(&mark(options), &IndexMap::new());
        let keys = |options: &str| idle(options).into_iter().map(|i| i.0).collect::<Vec<_>>();
        let sized = "mark: heatmap, pixelSize: 3, width: 20";
        assert!(keys(sized).is_empty());
        assert_eq!(keys(&format!("{sized}, height: 20")), ["pixelSize"]);
        let summed = "mark: heatmap, fill: { sum: v }, interpolate";
        assert_eq!(keys(&format!("{summed}: linear")), ["interpolate"]);
        assert!(keys(&format!("{summed}: nearest")).is_empty());
        assert!(keys("mark: heatmap, interpolate: linear").is_empty());
        for counted in ["raster, bins: 20", "heatmap, thresholds: 20"] {
            assert!(keys(&format!("mark: {counted}")).is_empty(), "{counted}");
        }
        assert_eq!(keys("mark: raster, bins: 20, fill: species"), ["bins"]);
        assert_eq!(keys("mark: heatmap, bins: 20, bandwidth: 5"), ["bins"]);
        let levels = "mark: contour, thresholds: 6, bins: 20, bandwidth: 5";
        assert_eq!(keys(levels), ["bins"]);
    }

    /// A line that fills no shape has one place for a colour, so a `fill` beside a
    /// `stroke`, or one that names a column where the line takes none, is named.
    #[test]
    fn a_fill_a_line_does_not_take_is_named() {
        let keys = |kind: &str, options: &str| {
            let mark = mark(&format!("mark: {kind}, {options}"));
            let found = idle_density_options(&mark, &IndexMap::new());
            found.into_iter().map(|i| i.0).collect::<Vec<_>>()
        };
        for kind in ["line", "lineX", "lineY", "link"] {
            for dropped in [
                "fill: orange, stroke: black",
                "fill: orange, stroke: c",
                "fill: $ink",
                "fill: $ink, fillOpacity: 0.4",
                "fill: 'rgb(1, 2, 3)'",
                "fill: currentColor, fillOpacity: 0.4",
                "fill: orange, stroke: none",
                "fill: orange, stroke: black, fillOpacity: null",
            ] {
                assert_eq!(keys(kind, dropped), ["fill"], "{kind}: {dropped}");
            }
            for used in [
                "fill: orange",
                "fill: currentColor",
                "fill: orange, stroke: null",
                "fill: orange, stroke: $ink",
                "fill: orange, stroke: currentColor",
                "fill: orange, stroke: 'rgb(1, 2, 3)'",
                "fill: none, stroke: black",
                "fill: '#0000', stroke: black",
                "fill: '#ff000000', stroke: c",
                "fill: null, stroke: black",
                "fill: orange, stroke: black, fillOpacity: 0.4",
                "fill: c, fillOpacity: 0.4",
            ] {
                assert!(keys(kind, used).is_empty(), "{kind}: {used}");
            }
            let column: &[&str] = if kind == "link" { &[] } else { &["fill"] };
            assert_eq!(keys(kind, "fill: c"), column, "{kind}");
            assert_eq!(keys(kind, "fill: { sql: upper(c) }"), column, "{kind}");
        }
    }

    /// A contour has no place on x or y to be put in order by, whether its `sort`
    /// names the channel or the column there.
    #[test]
    fn a_contour_sorted_by_a_place_is_named() {
        let keys = |options: &str| {
            let found = idle_density_options(&mark(options), &IndexMap::new());
            found.into_iter().map(|i| i.0).collect::<Vec<_>>()
        };
        for by in ["a", "b", "'-a'", "{ channel: x }", "{ channel: '-y' }"] {
            assert_eq!(
                keys(&format!("mark: contour, sort: {by}")),
                ["sort"],
                "{by}"
            );
            assert!(
                keys(&format!("mark: density, sort: {by}")).is_empty(),
                "{by}"
            );
        }
        for by in ["value", "density", "c"] {
            assert!(keys(&format!("mark: contour, z: c, sort: {by}")).is_empty());
        }
    }

    /// An option with a value it does not take is as good as not written, so it
    /// does not choose the grid either.
    #[test]
    fn a_refused_value_does_not_choose_the_grid() {
        use crate::layout::density_in_pixels;
        for refused in [
            "mark: heatmap, interpolate: cubic",
            "mark: contour, pixelSize: big",
            "mark: densityY, normalize: z",
            "mark: densityY, bandwidth: -2",
        ] {
            assert!(!density_in_pixels(&mark(refused)), "{refused}");
        }
        assert!(density_in_pixels(&mark("mark: heatmap, interpolate: $how")));
    }
}
