//! How a plot is split into small multiples: Mosaic's `fx` and `fy` mark
//! options, read once here for the parser, the SQL lowerers, the renderer and
//! the window alike.
//!
//! `fx: region` on a mark draws one panel per region side by side, and `fy`
//! stacks panels top to bottom. A mark on the same plot that names neither is
//! drawn whole in every panel, and so is one that writes `facet: null`.

use super::{resolve_projection, FrameEdge};
use crate::ast::{Component, Mark, PlotNode, SpecValue, ValueOrParamRef};
use crate::vocab::{ImplStatus, MarkKind};

/// The mark options that split a plot into panels, and the one that keeps a
/// mark out of the split.
pub const FACET_OPTION_KEYS: [&str; 3] = ["fx", "fy", "facet"];

/// The columns one mark is split by: `fx` across, `fy` down.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MarkFacets {
    /// The column whose values are the panels from left to right.
    pub fx: Option<String>,
    /// The column whose values are the panels from top to bottom.
    pub fy: Option<String>,
}

impl MarkFacets {
    /// Whether the mark names neither column, so it is drawn whole in every
    /// panel.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.fx.is_none() && self.fy.is_none()
    }

    /// Whether they are values a `frame` writes, each returned as a column of its
    /// one row, and not columns of a table.
    #[must_use]
    pub fn are_written(&self) -> bool {
        [("fx", &self.fx), ("fy", &self.fy)]
            .iter()
            .any(|(key, column)| column.as_deref() == Some(written_panel_column(key).as_str()))
    }

    /// The columns named, `fx` first, each once.
    #[must_use]
    pub fn columns(&self) -> Vec<&str> {
        let mut out: Vec<&str> = self.fx.as_deref().into_iter().collect();
        out.extend(
            self.fy
                .as_deref()
                .filter(|fy| self.fx.as_deref() != Some(fy)),
        );
        out
    }
}

/// Which panels a mark is drawn in: its `facetAnchor:`. A mark that writes none
/// is drawn in each panel its rows are in, or in every panel when it is not
/// split, and an axis mark along the edge its axis is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FacetAnchor {
    /// `null`: the panels that hold a split mark's rows.
    Filled,
    /// The panels along these edges of the grid: one edge, or the two that meet
    /// in a corner.
    Along(FrameEdge, Option<FrameEdge>),
    /// `top-empty` and its like: the panels that hold rows and have the grid's
    /// edge or an empty panel on this side.
    Facing(FrameEdge),
    /// The panels that hold no rows.
    Empty,
}

impl FacetAnchor {
    /// The anchor `value` writes, or `None` for a value that is not one.
    #[must_use]
    pub fn read(value: &SpecValue) -> Option<Self> {
        let word = match value {
            SpecValue::Null => return Some(Self::Filled),
            SpecValue::String(word) => word.trim().to_ascii_lowercase(),
            _ => return None,
        };
        let edge = FrameEdge::from_wire;
        Some(match word.split_once('-') {
            None if word == "empty" => Self::Empty,
            None => Self::Along(edge(&word)?, None),
            Some((side, "empty")) => Self::Facing(edge(side)?),
            Some((down @ ("top" | "bottom"), across @ ("left" | "right"))) => {
                Self::Along(edge(down)?, edge(across))
            }
            Some(_) => return None,
        })
    }

    /// Whether the mark is drawn in the panel at `at` (its column, then its row)
    /// of a grid of `size`, where `filled` says which panels hold rows.
    pub fn takes(
        self,
        at: (usize, usize),
        size: (usize, usize),
        filled: impl Fn(usize, usize) -> bool,
    ) -> bool {
        let (column, row) = at;
        // The panel on a side, or `None` where the grid ends there.
        let beside = |edge| match edge {
            FrameEdge::Top => row.checked_sub(1).map(|row| (column, row)),
            FrameEdge::Bottom => (row + 1 < size.1).then_some((column, row + 1)),
            FrameEdge::Left => column.checked_sub(1).map(|column| (column, row)),
            FrameEdge::Right => (column + 1 < size.0).then_some((column + 1, row)),
        };
        match self {
            Self::Filled => filled(column, row),
            Self::Empty => !filled(column, row),
            Self::Along(edge, other) => {
                beside(edge).is_none() && other.is_none_or(|edge| beside(edge).is_none())
            }
            Self::Facing(edge) => {
                filled(column, row) && beside(edge).is_none_or(|(c, r)| !filled(c, r))
            }
        }
    }
}

/// Whether a plot holding a mark of this kind is never drawn as panels: the
/// mark is laid out in the whole plot's pixels.
fn keeps_plot_whole(kind: MarkKind) -> bool {
    matches!(kind, MarkKind::Geo | MarkKind::Hexbin | MarkKind::Hexgrid)
}

/// Whether a mark of this kind can be drawn on a plot that is split, and so
/// have a [`FacetAnchor`]. The globe and its lines need a map projection, which
/// a split plot has none of.
#[must_use]
pub fn mark_kind_takes_facet_anchor(kind: MarkKind) -> bool {
    kind.status() == ImplStatus::Implemented
        && !keeps_plot_whole(kind)
        && !matches!(kind, MarkKind::Sphere | MarkKind::Graticule)
}

/// Whether marks of this kind can be split: the ones whose query returns the
/// column they are split by, as a row's own value or as a group. A `frame` has
/// no rows, and its `fx` and `fy` name the panel it is drawn in.
///
/// The density family and the hexbin each reduce their rows to a grid before
/// anything is drawn, with no column left to split by. A map is one projection
/// fitted to the whole plot.
#[must_use]
pub fn mark_kind_splits(kind: MarkKind) -> bool {
    matches!(
        kind,
        MarkKind::Dot
            | MarkKind::DotX
            | MarkKind::DotY
            | MarkKind::Circle
            | MarkKind::Line
            | MarkKind::LineX
            | MarkKind::LineY
            | MarkKind::Area
            | MarkKind::AreaX
            | MarkKind::AreaY
            | MarkKind::BarX
            | MarkKind::BarY
            | MarkKind::Cell
            | MarkKind::CellX
            | MarkKind::CellY
            | MarkKind::Rect
            | MarkKind::RectX
            | MarkKind::RectY
            | MarkKind::RuleX
            | MarkKind::RuleY
            | MarkKind::TickX
            | MarkKind::TickY
            | MarkKind::Link
            | MarkKind::Arrow
            | MarkKind::ErrorbarX
            | MarkKind::ErrorbarY
            | MarkKind::Text
            | MarkKind::TextX
            | MarkKind::TextY
            | MarkKind::WaffleX
            | MarkKind::WaffleY
            | MarkKind::Hexagon
            | MarkKind::Vector
            | MarkKind::VectorX
            | MarkKind::VectorY
            | MarkKind::Spike
            | MarkKind::Voronoi
            | MarkKind::VoronoiMesh
            | MarkKind::DelaunayMesh
            | MarkKind::DelaunayLink
            | MarkKind::Hull
            | MarkKind::RegressionX
            | MarkKind::RegressionY
            | MarkKind::Frame
            | MarkKind::AxisX
            | MarkKind::AxisY
            | MarkKind::AxisFx
            | MarkKind::AxisFy
            | MarkKind::GridX
            | MarkKind::GridY
            | MarkKind::GridFx
            | MarkKind::GridFy
    )
}

/// Whether `plot` can be drawn as panels: it names no map projection,
/// and holds no layer that is laid out in the whole plot's pixels (a map, or a
/// hexagon mesh, whose cells are cut to the plot's size before it is drawn).
#[must_use]
pub fn plot_can_split(plot: &PlotNode) -> bool {
    resolve_projection(plot).is_none()
        && !plot.items.iter().any(|item| {
            matches!(item, Component::Mark(m) if m.status == ImplStatus::Implemented
                && keeps_plot_whole(m.kind))
        })
}

/// The columns `mark` is split by inside `plot`; empty for a mark or a plot
/// that is not split.
#[must_use]
pub fn resolve_mark_facets(mark: &Mark, plot: &PlotNode) -> MarkFacets {
    if plot_can_split(plot) {
        named_mark_facets(mark)
    } else {
        MarkFacets::default()
    }
}

/// The columns `mark` asks to be split by, whether or not its plot can be:
/// empty for a kind that is not split and for a mark that switches it off.
pub(crate) fn named_mark_facets(mark: &Mark) -> MarkFacets {
    if !mark_kind_splits(mark.kind) || mark.options.get("facet").is_some_and(switches_facets_off) {
        return MarkFacets::default();
    }
    let column = |key: &str| match mark.options.get(key) {
        // A frame names a value, which its query returns as a column.
        Some(ValueOrParamRef::Value(value)) if mark.kind == MarkKind::Frame => {
            names_a_panel(value).then(|| written_panel_column(key))
        }
        Some(ValueOrParamRef::Value(SpecValue::String(c))) if !c.is_empty() => Some(c.clone()),
        Some(ValueOrParamRef::Value(SpecValue::Transform(t))) if !t.expr.aggregates() => {
            Some(crate::transform::computed_column(key))
        }
        _ => None,
    };
    MarkFacets {
        fx: column("fx"),
        fy: column("fy"),
    }
}

/// The column a `frame`'s `fx` or `fy` value is returned under, apart from a
/// transform's, which is of the rows of a table.
fn written_panel_column(key: &str) -> String {
    format!("{}_panel", crate::transform::computed_column(key))
}

/// Whether `value`, the `fx` or `fy` of a `frame`, is a value a panel can be of.
pub(crate) fn names_a_panel(value: &SpecValue) -> bool {
    match value {
        SpecValue::String(name) => !name.is_empty(),
        SpecValue::Integer(_) | SpecValue::Bool(_) => true,
        SpecValue::Float(number) => number.is_finite(),
        _ => false,
    }
}

/// Whether `plot` is drawn as panels: one of its drawn marks is split.
#[must_use]
pub fn plot_is_split(plot: &PlotNode) -> bool {
    plot.items.iter().any(|item| {
        matches!(item, Component::Mark(m) if m.status == ImplStatus::Implemented
            && !resolve_mark_facets(m, plot).is_empty())
    })
}

/// `facet: null` and `facet: false`, which draw a mark whole in every panel
/// whatever columns it names.
fn switches_facets_off(option: &ValueOrParamRef<SpecValue>) -> bool {
    matches!(
        option,
        ValueOrParamRef::Value(SpecValue::Null | SpecValue::Bool(false))
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::{parse_spec, Format};

    /// Three columns by two rows, with rows in four of the six panels:
    /// `X X .` over `. X X`.
    fn held(column: usize, row: usize) -> bool {
        matches!((column, row), (0 | 1, 0) | (1 | 2, 1))
    }

    /// The panels each word takes, as Observable Plot draws them.
    #[test]
    fn each_facet_anchor_takes_its_own_panels() {
        for (word, panels) in [
            ("top", ["XXX", "..."]),
            ("bottom", ["...", "XXX"]),
            ("left", ["X..", "X.."]),
            ("right", ["..X", "..X"]),
            ("top-left", ["X..", "..."]),
            ("bottom-right", ["...", "..X"]),
            ("top-empty", ["XX.", "..X"]),
            ("bottom-empty", ["X..", ".XX"]),
            ("left-empty", ["X..", ".X."]),
            ("right-empty", [".X.", "..X"]),
            ("empty", ["..X", "X.."]),
        ] {
            let anchor = FacetAnchor::read(&SpecValue::String(word.to_string())).expect(word);
            let drawn: Vec<String> = (0..2)
                .map(|row| {
                    let takes = |column| anchor.takes((column, row), (3, 2), held);
                    (0..3).map(|c| if takes(c) { 'X' } else { '.' }).collect()
                })
                .collect();
            assert_eq!(drawn, panels, "{word}");
        }
        assert_eq!(
            FacetAnchor::read(&SpecValue::Null),
            Some(FacetAnchor::Filled)
        );
        for word in ["middle", "left-top", "top-", "empty-top", ""] {
            assert_eq!(
                FacetAnchor::read(&SpecValue::String(word.to_string())),
                None,
                "{word}"
            );
        }
    }

    fn plot(yaml: &str) -> PlotNode {
        let spec = parse_spec(yaml, Format::Yaml).expect("parses").spec;
        match spec.root {
            Some(Component::Plot(p)) => p,
            other => panic!("a plot, got {other:?}"),
        }
    }

    fn facets(yaml: &str) -> Vec<MarkFacets> {
        let plot = plot(yaml);
        plot.items
            .iter()
            .filter_map(|item| match item {
                Component::Mark(m) => Some(resolve_mark_facets(m, &plot)),
                _ => None,
            })
            .collect()
    }

    fn named(fx: Option<&str>, fy: Option<&str>) -> MarkFacets {
        MarkFacets {
            fx: fx.map(str::to_string),
            fy: fy.map(str::to_string),
        }
    }

    #[test]
    fn a_mark_names_its_columns_and_a_switched_off_one_names_none() {
        let read = facets(
            "plot:\n- { mark: dot, data: { from: t }, x: a, y: b, fx: sex, fy: species }\n\
             - { mark: dot, data: { from: t }, x: a, y: b }\n\
             - { mark: dot, data: { from: t }, x: a, y: b, fx: sex, facet: null }\n\
             - { mark: dot, data: { from: t }, x: a, y: b, fx: sex, facet: false }\n\
             - { mark: dot, data: { from: t }, x: a, y: b, fx: sex, facet: auto }\n",
        );
        assert_eq!(
            read,
            [
                named(Some("sex"), Some("species")),
                named(None, None),
                named(None, None),
                named(None, None),
                named(Some("sex"), None),
            ]
        );
    }

    #[test]
    fn a_map_and_a_hexagon_mesh_keep_the_whole_plot() {
        let dot = "- { mark: dot, data: { from: t }, x: a, y: b, fx: sex }\n";
        assert!(plot_is_split(&plot(&format!("plot:\n{dot}"))));
        assert!(!plot_is_split(&plot(&format!(
            "plot:\n{dot}projectionType: mercator\n"
        ))));
        assert!(!plot_is_split(&plot(&format!(
            "plot:\n{dot}- {{ mark: hexbin, data: {{ from: t }}, x: a, y: b }}\n"
        ))));
    }

    #[test]
    fn one_column_on_both_sides_is_listed_once() {
        assert_eq!(named(Some("a"), Some("a")).columns(), ["a"]);
        assert_eq!(named(Some("a"), Some("b")).columns(), ["a", "b"]);
    }
}
