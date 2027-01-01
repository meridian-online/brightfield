//! What a mark asks of the frame it is drawn in: a `clip` of its own, and the
//! margins it needs round the plot.

use indexmap::IndexMap;

use super::{
    margins_beside, plot_clip, read_axes_settings, resolve_projection, resolve_written_margins,
    AxesSettings, AxisSettings, PlotClip, SideMargins,
};
use crate::ast::{Component, Mark, ParamNode, PlotNode, SpecValue, ValueOrParamRef};
use crate::vocab::MarkKind;

/// The options that say how a mark meets the plot's frame.
pub const MARK_FRAME_KEYS: [&str; 6] = [
    "clip",
    "margin",
    "marginTop",
    "marginRight",
    "marginBottom",
    "marginLeft",
];

/// Whether a mark of `kind` has the options of [`MARK_FRAME_KEYS`] read. The
/// specialist marks do not.
#[must_use]
pub fn mark_kind_meets_the_frame(kind: MarkKind) -> bool {
    !matches!(
        kind,
        MarkKind::Image
            | MarkKind::DenseLine
            | MarkKind::RasterTile
            | MarkKind::WaffleX
            | MarkKind::WaffleY
            | MarkKind::Voronoi
            | MarkKind::VoronoiMesh
            | MarkKind::DelaunayLink
            | MarkKind::DelaunayMesh
            | MarkKind::Hull
            | MarkKind::Sphere
            | MarkKind::Graticule
            | MarkKind::Hexgrid
            | MarkKind::Hexagon
            | MarkKind::Vector
            | MarkKind::VectorX
            | MarkKind::VectorY
            | MarkKind::Spike
    )
}

fn option<'a>(
    mark: &'a Mark,
    params: &'a IndexMap<String, ParamNode>,
    key: &str,
) -> Option<&'a SpecValue> {
    match mark.options.get(key)? {
        ValueOrParamRef::Value(value) => Some(value),
        ValueOrParamRef::Param(param) => match params.get(&param.0)? {
            ParamNode::Value(value) => Some(value),
            _ => None,
        },
    }
}

/// A mark's own `clip`, which stands over its plot's. `None` where it is unwritten.
#[must_use]
pub fn resolve_mark_clip(mark: &Mark, params: &IndexMap<String, ParamNode>) -> Option<PlotClip> {
    mark_kind_meets_the_frame(mark.kind)
        .then(|| option(mark, params, "clip").and_then(plot_clip))
        .flatten()
}

/// The sides of a margin, as `(key, which side it is)`.
type Side = (&'static str, fn(&mut SideMargins) -> &mut Option<f64>);

const SIDES: [Side; 4] = [
    ("marginTop", |sides| &mut sides.top),
    ("marginRight", |sides| &mut sides.right),
    ("marginBottom", |sides| &mut sides.bottom),
    ("marginLeft", |sides| &mut sides.left),
];

fn marks(plot: &PlotNode) -> impl Iterator<Item = &Mark> {
    plot.items.iter().filter_map(|item| match item {
        Component::Mark(mark) if mark_kind_meets_the_frame(mark.kind) => Some(mark),
        _ => None,
    })
}

/// The margin `mark` asks for under `key`, or under its `margin`.
fn asked(mark: &Mark, params: &IndexMap<String, ParamNode>, key: &str) -> Option<f64> {
    let pixels = |key| match option(mark, params, key)? {
        #[allow(clippy::cast_precision_loss)]
        SpecValue::Integer(n) => Some(*n as f64),
        SpecValue::Float(n) => n.is_finite().then_some(*n),
        _ => None,
    };
    pixels(key).or_else(|| pixels("margin"))
}

/// `axis` without what places its parts, where a mark draws it in the plot's
/// stead with options of its own: the frame keeps no room for a part not drawn.
/// Its ticks, their format and its gridlines are still the plot's.
#[must_use]
pub fn left_to_a_mark(axis: AxisSettings, marked: bool) -> AxisSettings {
    if !marked || axis.side.is_some() {
        return axis;
    }
    AxisSettings {
        tick_size: None,
        tick_padding: None,
        tick_rotate: None,
        line: None,
        label_anchor: None,
        label_arrow: None,
        label_offset: None,
        ..axis
    }
}

/// The plot's default margins, each of them a side's floor: the room its axes
/// need, which on a map is none, and less where a mark draws one.
fn default_margins(plot: &PlotNode, params: &IndexMap<String, ParamNode>) -> SideMargins {
    let has = |is: fn(MarkKind) -> bool| {
        plot.items
            .iter()
            .any(|item| matches!(item, Component::Mark(mark) if is(mark.kind)))
    };
    let map = resolve_projection(plot).is_some() && has(MarkKind::draws_through_a_projection);
    let axes = if map {
        AxesSettings::default()
    } else {
        let axes = read_axes_settings(plot, params);
        AxesSettings {
            x: left_to_a_mark(axes.x, has(|kind| kind == MarkKind::AxisX)),
            y: left_to_a_mark(axes.y, has(|kind| kind == MarkKind::AxisY)),
        }
    };
    let beside = margins_beside(&axes);
    SideMargins {
        left: Some(beside.left),
        right: Some(beside.right),
        top: Some(beside.top),
        bottom: Some(beside.bottom),
    }
}

/// `written`, with each side the plot leaves alone widened to the most any of its
/// marks asks for. A side no mark asks more of than its default stays unwritten.
pub(super) fn widened_by_marks(
    written: SideMargins,
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
) -> SideMargins {
    let mut sides = written;
    for (key, side) in SIDES {
        let most = marks(plot).filter_map(|mark| asked(mark, params, key));
        let Some(most) = most.reduce(f64::max) else {
            continue;
        };
        let default = *side(&mut default_margins(plot, params));
        let side = side(&mut sides);
        if side.is_none() && Some(most) > default {
            *side = Some(most);
        }
    }
    sides
}

/// The margins written on `plot`'s marks that change nothing, as the key and why.
/// A `margin` is named only where no side of it acts.
#[must_use]
pub fn idle_mark_margins(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
) -> Vec<(&'static str, &'static str)> {
    let mut written = resolve_written_margins(plot, params);
    let mut drawn = widened_by_marks(written, plot, params);
    let mut default = default_margins(plot, params);
    let mut out = Vec::new();
    for mark in marks(plot) {
        let mut why = |key: &str| {
            let (_, side) = SIDES.iter().find(|(own, _)| *own == key)?;
            let asks = asked(mark, params, key)?;
            if side(&mut written).is_some() {
                return Some("on a mark in a chart that sets its own margin");
            }
            (Some(asks) < side(&mut drawn).or(*side(&mut default)))
                .then_some("on a mark in a chart with a wider margin")
        };
        let has = |key: &str| matches!(mark.options.get(key), Some(value) if !is_null(value));
        for (key, _) in SIDES.iter().filter(|(key, _)| has(key)) {
            out.extend(why(key).map(|why| (*key, why)));
        }
        if has("margin") {
            let whys: Option<Vec<_>> = SIDES
                .iter()
                .filter(|(key, _)| !has(key))
                .map(|(key, _)| why(key))
                .collect();
            let why = whys.map(|whys| whys.first().copied());
            out.extend(why.flatten().map(|why| ("margin", why)));
        }
    }
    out.dedup();
    out
}

fn is_null(value: &ValueOrParamRef<SpecValue>) -> bool {
    matches!(value, ValueOrParamRef::Value(SpecValue::Null))
}

#[cfg(test)]
mod tests {
    use super::super::resolve_plot_margins_in;
    use super::*;
    use crate::{parse_spec, Format};

    fn with_plot<T>(
        marks: &str,
        attributes: &str,
        read: impl Fn(&PlotNode, &IndexMap<String, ParamNode>) -> T,
    ) -> T {
        let text = format!("params: {{ wide: 70, off: false }}\nplot:\n{marks}{attributes}");
        let out = parse_spec(&text, Format::Yaml).expect("the spec parses");
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        let Some(Component::Plot(plot)) = &out.spec.root else {
            panic!("a plot")
        };
        read(plot, &out.spec.params)
    }

    const DOT: &str = "- { mark: dot, data: { from: t }, x: a, y: b";

    #[test]
    fn the_most_a_mark_asks_for_widens_the_side_the_plot_leaves_alone() {
        let marks = format!(
            "{DOT}, marginLeft: 60, margin: 50 }}\n{DOT}, marginLeft: $wide, marginTop: 5 }}\n"
        );
        let sides = with_plot(&marks, "marginRight: 3\n", resolve_plot_margins_in);
        assert_eq!(
            sides,
            SideMargins {
                left: Some(70.0),
                right: Some(3.0),
                top: Some(50.0),
                bottom: Some(50.0),
            }
        );
        // Less than the default asks for nothing.
        let marks = format!("{DOT}, margin: 5 }}\n");
        let sides = with_plot(&marks, "", resolve_plot_margins_in);
        assert_eq!(sides, SideMargins::default());
    }

    /// The room a mark's margin is measured against is what the plot's axes take:
    /// none for a long tick of an axis that a mark draws, or of a map.
    #[test]
    fn an_axis_the_plot_does_not_draw_is_no_floor_for_a_marks_margin() {
        let bottom = |marks: &str, attributes: &str| {
            let text = format!("xTickSize: 40\n{attributes}");
            let sides = with_plot(marks, &text, resolve_plot_margins_in);
            let idle = with_plot(marks, &text, idle_mark_margins);
            (sides.bottom, idle.len())
        };
        let dot = format!("{DOT}, marginBottom: 45 }}\n");
        assert_eq!(bottom(&dot, ""), (None, 1));
        let axis = format!("{dot}- {{ mark: axisX }}\n");
        assert_eq!(bottom(&axis, ""), (Some(45.0), 0));
        assert_eq!(bottom(&dot, "projectionType: mercator\n"), (Some(45.0), 0));
    }

    #[test]
    fn a_margin_that_changes_nothing_is_named() {
        let idle = |options: &str, plot: &str| {
            with_plot(&format!("{DOT}, {options} }}\n"), plot, idle_mark_margins)
        };
        assert!(idle("marginLeft: 90", "").is_empty());
        assert!(idle("margin: 35", "").is_empty());
        assert_eq!(idle("margin: 5", "")[0].0, "margin");
        assert_eq!(idle("marginTop: 5", "")[0].0, "marginTop");
        assert_eq!(
            idle("marginLeft: 90", "marginLeft: 50\n"),
            [(
                "marginLeft",
                "on a mark in a chart that sets its own margin"
            )]
        );
        assert!(idle("margin: 90", "marginLeft: 50\n").is_empty());
    }

    #[test]
    fn a_marks_clip_is_read_as_a_plots_is() {
        for (written, clip) in [
            ("true", Some(PlotClip::Frame)),
            ("frame", Some(PlotClip::Frame)),
            ("null", Some(PlotClip::Off)),
            ("$off", Some(PlotClip::Off)),
            ("sphere", Some(PlotClip::Sphere)),
        ] {
            let marks = format!("{DOT}, clip: {written} }}\n");
            let read = with_plot(&marks, "", |plot, params| {
                resolve_mark_clip(super::marks(plot).next().expect("a mark"), params)
            });
            assert_eq!(read, clip, "{written}");
        }
    }
}
