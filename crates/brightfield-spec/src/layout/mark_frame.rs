//! What a mark asks of the frame it is drawn in: a `clip` of its own.

use indexmap::IndexMap;

use super::{held_option, plot_clip, PlotClip};
use crate::ast::{Mark, ParamNode};
use crate::vocab::MarkKind;

/// Whether a mark of `kind` has its own `clip` read. The specialist
/// marks do not.
#[must_use]
pub fn mark_kind_clips(kind: MarkKind) -> bool {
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

/// A mark's own `clip`, which stands over its plot's. `None` where it is unwritten.
#[must_use]
pub fn resolve_mark_clip(mark: &Mark, params: &IndexMap<String, ParamNode>) -> Option<PlotClip> {
    mark_kind_clips(mark.kind)
        .then(|| held_option(mark, "clip", params).and_then(plot_clip))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Component;
    use crate::{parse_spec, Format};

    #[test]
    fn a_marks_clip_is_read_as_a_plots_is() {
        for (written, clip) in [
            ("true", Some(PlotClip::Frame)),
            ("frame", Some(PlotClip::Frame)),
            ("null", Some(PlotClip::Off)),
            ("$off", Some(PlotClip::Off)),
            ("sphere", Some(PlotClip::Sphere)),
        ] {
            let text = format!(
                "params: {{ off: false }}\nplot:\n\
                 - {{ mark: dot, data: {{ from: t }}, x: a, y: b, clip: {written} }}\n"
            );
            let out = parse_spec(&text, Format::Yaml).expect("the spec parses");
            assert!(out.warnings.is_empty(), "{:?}", out.warnings);
            let Some(Component::Plot(plot)) = &out.spec.root else {
                panic!("a plot")
            };
            let Some(Component::Mark(mark)) = plot.items.first() else {
                panic!("a mark")
            };
            assert_eq!(resolve_mark_clip(mark, &out.spec.params), clip, "{written}");
        }
    }
}
