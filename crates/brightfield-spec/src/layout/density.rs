//! Which density marks measure their cells and their smoothing in pixels, as
//! Mosaic does, and which keep the grid of a hundred cells they draw when a
//! file says nothing about either.
//!
//! The query and the drawing both ask here, so a mark is never counted one way
//! and drawn the other.

use super::density_option::writes;
use super::filter::group_filter_column;
use crate::ast::{Mark, SpecValue, ValueOrParamRef};
use crate::transform::names_a_column;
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
/// Those from `curve` to `symbol` are read by the area, the line or the dots it is
/// drawn as, and the last four choose among the curve's points and order them.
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
    "filter",
    "sort",
    "reverse",
    "select",
];

/// How many places a curve smoothed in pixels is worked out at, and how many cells
/// its rows are counted into: the number its file writes, or as many as Mosaic's.
#[must_use]
pub fn curve_bins(mark: &Mark) -> i64 {
    let written = |key| {
        let count = match mark.options.get(key) {
            Some(ValueOrParamRef::Value(SpecValue::Integer(n))) => *n,
            #[allow(clippy::cast_possible_truncation)]
            Some(ValueOrParamRef::Value(SpecValue::Float(n))) => *n as i64,
            _ => return None,
        };
        (count > 0).then_some(count)
    };
    written("thresholds")
        .or_else(|| written("bins"))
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
/// curve of its own: what its `fill` and its `stroke` name, its `z`, which is a
/// column even where it spells a colour, its `filter`, and what sizes, turns and
/// shapes the dots of a two-way density. The column a curve is over splits it into
/// nothing that could be smoothed, so it is no group of one
/// (`a_curve_is_not_split_by_the_column_it_is_over`).
#[must_use]
pub fn density_groups(mark: &Mark) -> Vec<&str> {
    let channels: &[&str] = match mark.kind {
        // A picture has no edge to colour.
        MarkKind::Raster | MarkKind::Heatmap => &["fill"],
        MarkKind::Contour => &["fill", "stroke", "filter"],
        MarkKind::Density => &["fill", "stroke", "z", "r", "rotate", "symbol", "filter"],
        MarkKind::DensityX | MarkKind::DensityY => &["fill", "stroke", "z", "filter"],
        _ => &[],
    };
    let along = match mark.kind {
        MarkKind::DensityX => mark.options.get("y"),
        MarkKind::DensityY => mark.options.get("x"),
        _ => None,
    };
    let over = |name: &String| {
        matches!(along,
            Some(ValueOrParamRef::Value(SpecValue::String(column))) if column == name)
    };
    let mut groups = Vec::new();
    for key in channels {
        if let Some(ValueOrParamRef::Value(SpecValue::String(name))) = mark.options.get(*key) {
            let constant = match *key {
                "z" | "filter" => false,
                "r" | "rotate" | "symbol" => name == DENSITY_WORD || !names_a_column(key, name),
                _ => name == DENSITY_WORD || is_colour_literal(name),
            };
            if !name.is_empty() && !constant && !over(name) && !groups.contains(&name.as_str()) {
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
    let worked_out = ["fill", "stroke", "z", "r", "rotate", "symbol"]
        .iter()
        .any(|key| {
            matches!(mark.options.get(*key),
            Some(ValueOrParamRef::Value(SpecValue::Transform(t))) if !t.expr.aggregates())
                && match *key {
                    "fill" => true,
                    "stroke" => !matches!(mark.kind, MarkKind::Raster | MarkKind::Heatmap),
                    "z" => is_curve(mark.kind) || mark.kind == MarkKind::Density,
                    _ => mark.kind == MarkKind::Density,
                }
        });
    summed
        || worked_out
        || group_filter_column(mark).is_some()
        || keys.iter().any(|key| writes(mark, key))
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

    /// The column a curve is over is no group of it, and one on its other axis is.
    #[test]
    fn a_curve_is_not_split_by_the_column_it_is_over() {
        for option in ["fill", "stroke", "z", "filter"] {
            for (kind, along, other) in [("densityY", "a", "b"), ("densityX", "b", "a")] {
                let groups = |column: &str| {
                    let mark = mark(&format!("mark: {kind}, {option}: {column}"));
                    density_groups(&mark).len()
                };
                assert_eq!((groups(along), groups(other)), (0, 1), "{kind} {option}");
            }
        }
        assert!(!density_in_pixels(&mark("mark: densityY, fill: a")));
        assert_eq!(density_groups(&mark("mark: density, fill: a")), ["a"]);
    }

    /// A count the mark does not take leaves the other one written to be read.
    #[test]
    fn a_curve_reads_its_bins_past_a_refused_count() {
        let counted = |options: &str| {
            let text = format!(
                "plot:\n- {{ mark: densityY, data: {{ from: t }}, x: a, bandwidth: 20{options} }}\n"
            );
            let spec = crate::parse_spec(&text, crate::Format::Yaml)
                .expect("parses")
                .spec;
            let Some(crate::Component::Plot(plot)) = &spec.root else {
                panic!("a plot");
            };
            let crate::Component::Mark(mark) = &plot.items[0] else {
                panic!("a mark");
            };
            curve_bins(mark)
        };
        assert_eq!(counted(", thresholds: 0, bins: 200"), 200);
        assert_eq!(counted(", thresholds: 50, bins: 200"), 50);
        assert_eq!(counted(", thresholds: 0"), 1024);
        assert_eq!(counted(", bins: 9000"), MOST_CURVE_BINS);
    }
}
