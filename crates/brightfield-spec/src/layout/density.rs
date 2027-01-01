//! Which density marks measure their cells and their smoothing in pixels, as
//! Mosaic does, and which keep the grid of a hundred cells they draw when a
//! file says nothing about either.
//!
//! The query and the drawing both ask here, so a mark is never counted one way
//! and drawn the other.

use super::StackOrder;
use crate::ast::{Mark, SpecValue, ValueOrParamRef};
use crate::vocab::{is_colour_literal, MarkKind};

/// The word that asks for a cell's density where a column's name would go.
pub const DENSITY_WORD: &str = "density";

/// The options of a two-way density mark that size its cells in pixels or say
/// how rows are shared among them. Writing any of them gives the mark Mosaic's
/// own grid.
pub const GRID_OPTION_KEYS: &[&str] = &[
    "bandwidth",
    "height",
    "interpolate",
    "pad",
    "pixelSize",
    "width",
];

/// The options of `densityX` and `densityY` that ask for Mosaic's own curve: one
/// smoothed in pixels and measured in rows, where the mark's own fills the plot.
/// Those from `curve` on are read by the area, the line or the dots it is drawn as.
pub const CURVE_OPTION_KEYS: &[&str] = &[
    "bandwidth",
    "normalize",
    "offset",
    "stack",
    "type",
    "z",
    "curve",
    "tension",
    "order",
    "marker",
    "markerStart",
    "markerMid",
    "markerEnd",
    "r",
    "rotate",
    "symbol",
];

/// The options written on a `densityX` or a `densityY` that the shape its `type`
/// names passes over, each with why.
#[must_use]
pub fn idle_curve_options(mark: &Mark) -> Vec<(&'static str, &'static str)> {
    if !is_curve(mark.kind) {
        return Vec::new();
    }
    let drawn_as = match mark.options.get("type") {
        Some(ValueOrParamRef::Value(SpecValue::String(shape))) => shape.as_str(),
        _ => "area",
    };
    let (line, area) = (drawn_as.starts_with("line"), drawn_as.starts_with("area"));
    let stacked = area
        && matches!(
            mark.options.get("stack"),
            Some(ValueOrParamRef::Value(SpecValue::Bool(true)) | ValueOrParamRef::Param(_))
        );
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
        "order" if !stacked => Some("on a density that does not stack"),
        "order" if strange => Some("by a column that does not split the density"),
        _ => None,
    };
    CURVE_OPTION_KEYS
        .iter()
        .filter(|key| {
            !matches!(
                mark.options.get(**key),
                None | Some(ValueOrParamRef::Value(SpecValue::Null))
            )
        })
        .filter_map(|&key| Some((key, idle(key)?)))
        .collect()
}

/// How many places a curve smoothed in pixels is worked out at, and how many cells
/// its rows are counted into: the number its file writes, or as many as Mosaic's.
#[must_use]
pub fn curve_bins(mark: &Mark) -> i64 {
    let written = |key| match mark.options.get(key) {
        Some(ValueOrParamRef::Value(SpecValue::Integer(n))) => Some(*n),
        #[allow(clippy::cast_possible_truncation)]
        Some(ValueOrParamRef::Value(SpecValue::Float(n))) => Some(*n as i64),
        _ => None,
    };
    written("thresholds")
        .or_else(|| written("bins"))
        .filter(|n| *n > 0)
        .map_or(1024, |n| n.clamp(2, MOST_CURVE_BINS))
}

/// The most places a curve is worked out at, well past the pixels of any plot.
const MOST_CURVE_BINS: i64 = 4096;

/// What a two-way density mark takes for a grid option it does not write.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridDefaults {
    /// The smoothing, as the standard deviation of a Gaussian in pixels.
    pub bandwidth: f64,
    /// The side of a cell in pixels.
    pub pixel_size: f64,
    /// How many cells fewer than the grid has an axis is measured by.
    pub pad: f64,
    /// Whether a row is shared among the four cells nearest it.
    pub linear: bool,
}

/// Mosaic's grid defaults for `kind`, or `None` for a mark that is not a two-way
/// density.
#[must_use]
pub fn grid_defaults(kind: MarkKind) -> Option<GridDefaults> {
    let smoothed = GridDefaults {
        bandwidth: 20.0,
        pixel_size: 2.0,
        pad: 1.0,
        linear: true,
    };
    match kind {
        MarkKind::Raster => Some(GridDefaults {
            bandwidth: 0.0,
            pixel_size: 1.0,
            pad: 1.0,
            linear: false,
        }),
        MarkKind::Heatmap | MarkKind::Contour => Some(smoothed),
        MarkKind::Density => Some(GridDefaults {
            pad: 0.0,
            ..smoothed
        }),
        _ => None,
    }
}

/// Whether `kind` is a curve over one axis.
fn is_curve(kind: MarkKind) -> bool {
    matches!(kind, MarkKind::DensityX | MarkKind::DensityY)
}

/// The columns that split a density mark into groups, each with a grid or a
/// curve of its own: what its `fill` and its `stroke` name, and a curve's `z`,
/// which is a column even where it spells a colour.
#[must_use]
pub fn density_groups(mark: &Mark) -> Vec<&str> {
    let channels: &[&str] = match mark.kind {
        // A picture has no edge to colour.
        MarkKind::Raster | MarkKind::Heatmap => &["fill"],
        MarkKind::Contour | MarkKind::Density => &["fill", "stroke"],
        MarkKind::DensityX | MarkKind::DensityY => &["fill", "stroke", "z"],
        _ => &[],
    };
    let mut groups = Vec::new();
    for key in channels {
        if let Some(ValueOrParamRef::Value(SpecValue::String(name))) = mark.options.get(*key) {
            let colour = *key != "z" && (name == DENSITY_WORD || is_colour_literal(name));
            if !name.is_empty() && !colour && !groups.contains(&name.as_str()) {
                groups.push(name.as_str());
            }
        }
    }
    groups
}

/// Whether the density mark `mark` is counted and smoothed in pixels, by
/// Mosaic's defaults for whatever it does not write. `false` for every other
/// kind of mark, and for a density that writes nothing about either.
#[must_use]
pub fn density_in_pixels(mark: &Mark) -> bool {
    let keys = if is_curve(mark.kind) {
        CURVE_OPTION_KEYS
    } else if grid_defaults(mark.kind).is_some() {
        GRID_OPTION_KEYS
    } else {
        return false;
    };
    // The heatmap's own grid counts rows and nothing else, so a value summed in
    // each cell takes Mosaic's.
    let summed = mark.kind == MarkKind::Heatmap
        && match mark.options.get("fill") {
            Some(ValueOrParamRef::Value(SpecValue::Aggregate { column, .. })) => column.is_some(),
            Some(ValueOrParamRef::Value(SpecValue::Transform(t))) => t.expr.aggregates(),
            _ => false,
        };
    // A column worked out from each row splits the mark as one of the table does.
    let worked_out = ["fill", "stroke", "z"].iter().any(|key| {
        matches!(mark.options.get(*key),
            Some(ValueOrParamRef::Value(SpecValue::Transform(t))) if !t.expr.aggregates())
            && (*key != "z" || is_curve(mark.kind))
            && !(*key == "stroke" && matches!(mark.kind, MarkKind::Raster | MarkKind::Heatmap))
    });
    summed
        || worked_out
        || keys.iter().any(|key| mark.options.contains_key(*key))
        || !density_groups(mark).is_empty()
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
            idle_curve_options(&mark(&format!("mark: densityY, {options}")))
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
        assert!(idle("stack: true, order: value, curve: step").is_empty());
        assert!(idle_curve_options(&mark("mark: dot, marker: dot")).is_empty());
    }

    #[test]
    fn a_density_is_measured_in_pixels_once_it_writes_a_grid_option_or_a_group() {
        for plain in [
            "mark: raster",
            "mark: raster, bins: 20, fill: { avg: v }",
            "mark: raster, fill: steelblue",
            "mark: heatmap, fill: density",
            "mark: heatmap, fill: { count: }",
            "mark: contour, thresholds: 5, stroke: white",
            "mark: density, type: cell",
            "mark: densityY, fill: '#888'",
            "mark: dot, fill: species",
            "mark: rasterTile, pixelSize: 2",
        ] {
            assert!(!density_in_pixels(&mark(plain)), "{plain}");
        }
        for measured in [
            "mark: raster, pixelSize: 4",
            "mark: raster, fill: species",
            "mark: raster, fill: { sql: upper(species) }",
            "mark: heatmap, bandwidth: 7",
            "mark: heatmap, fill: { sum: v }",
            "mark: contour, stroke: species",
            "mark: density, width: 20",
            "mark: densityY, bandwidth: 20",
            "mark: densityX, type: lineX",
            "mark: densityY, fill: species",
        ] {
            assert!(density_in_pixels(&mark(measured)), "{measured}");
        }
    }

    #[test]
    fn a_column_named_twice_is_one_group() {
        let both = mark("mark: density, width: 20, fill: species, stroke: species");
        assert_eq!(density_groups(&both), ["species"]);
        let two = mark("mark: contour, fill: species, stroke: island");
        assert_eq!(density_groups(&two), ["species", "island"]);
        assert!(density_groups(&mark("mark: raster, stroke: species")).is_empty());
        let named_as_a_colour = mark("mark: densityY, fill: gold, z: gold");
        assert_eq!(density_groups(&named_as_a_colour), ["gold"]);
        assert!(density_groups(&mark("mark: densityY, fill: gold")).is_empty());
    }
}
