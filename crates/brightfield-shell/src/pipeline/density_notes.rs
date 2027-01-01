//! Notes for what a density leaves undone that only its rows tell: values that
//! split it past the number it draws apart, and options that do nothing to cells
//! coloured by a name.

use brightfield_render::mark::{cells_are_named, groups_drawn_together, MOST_GROUPS};
use brightfield_render::scale::ScaleSet;
use brightfield_render::scene::ChartData;
use brightfield_spec::vocab::MarkKind;
use brightfield_spec::ParseWarning;

/// The notes for the densities among `layers`, whose kinds are `kinds`, drawn on
/// `scales`.
pub(super) fn density_notes(
    layers: &[&ChartData<'_>],
    kinds: &[MarkKind],
    scales: &ScaleSet,
) -> Vec<ParseWarning> {
    let mut out = Vec::new();
    for (layer, &kind) in layers.iter().zip(kinds) {
        let mark = kind.wire_name().to_string();
        if let Some((own, total)) =
            groups_drawn_together(kind, layer.batch, layer.channel_map, scales)
        {
            let curve = matches!(kind, MarkKind::DensityX | MarkKind::DensityY);
            out.push(ParseWarning::GroupsDrawnTogether {
                mark: mark.clone(),
                own,
                total,
                cells: !curve && own + 1 < MOST_GROUPS,
            });
        }
        if cells_are_named(layer.batch) {
            for key in ["bandwidth", "interpolate"] {
                if layer.channel_map.specialist().asks(key) {
                    out.push(ParseWarning::FrameSettingUnused {
                        attribute: key.to_string(),
                        plot: None,
                        because: format!("on a `{mark}` whose cells are coloured by a name"),
                    });
                }
            }
        }
    }
    out
}
