//! How a plot is split into small multiples: Mosaic's `fx` and `fy` mark
//! options, read once here for the parser, the SQL lowerers, the renderer and
//! the window alike.
//!
//! `fx: region` on a mark draws one panel per region side by side, and `fy`
//! stacks panels top to bottom. A mark on the same plot that names neither is
//! drawn whole in every panel, and so is one that writes `facet: null`.

use super::resolve_projection;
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

/// Whether marks of this kind can be split: the ones whose query returns the
/// column they are split by, as a row's own value or as a group.
///
/// The density family, the regressions and the hexbin each reduce their rows
/// to a grid or a fit before anything is drawn, with no column left to split
/// by. A map is one projection fitted to the whole plot.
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
                && matches!(m.kind, MarkKind::Geo | MarkKind::Hexbin | MarkKind::Hexgrid))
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
