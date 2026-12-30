//! Notes for the scale settings a plot writes and its axes do not act on.

use brightfield_render::axis::axis_scale_word;
use brightfield_render::channel::Channel;
use brightfield_render::scale::{Scale, ScaleSet};
use brightfield_render::scene::axis_keys_apply;
use brightfield_spec::ast::{PlotNode, SpecValue};
use brightfield_spec::layout::{
    literal_attribute, read_scale_settings, scale_setting_needs, ScaleReading, ScaleType,
};
use brightfield_spec::{ParseWarning, Spec};

/// The warnings for a plot's scale settings that the axis they meet does not
/// act on: a base off a log axis, a constant off a symlog one, an exponent off a
/// power one or beside `sqrt`, a clamp or a percent on an axis of names, and the
/// spacing of bands on an axis that has none. On a plot with a map projection
/// each setting is named once, since there is no axis to set.
///
/// `bands` says whether a mark of the plot draws bands on x, and on y: an axis
/// of names without one is an axis of points, which has no inner padding.
pub(super) fn inert_scale_settings(
    plot: Option<&str>,
    node: &PlotNode,
    spec: &Spec,
    scales: &ScaleSet,
    bands: [bool; 2],
) -> Vec<ParseWarning> {
    let projected = !axis_keys_apply(scales);
    let mut out = Vec::new();
    let mut spaced = Vec::new();
    for (prefix, channel, draws_bands) in [("x", Channel::X, bands[0]), ("y", Channel::Y, bands[1])]
    {
        let settings = read_scale_settings(node, &spec.params, prefix);
        let own = |ending: &str| node.attributes.contains_key(&format!("{prefix}{ending}"));
        let scale = scales.get(channel);
        let band = matches!(scale, Some(Scale::Band { .. }));
        let number = scale.is_some_and(|s| s.number_type().is_some());
        let sqrt = settings.scale == ScaleReading::Set(ScaleType::Sqrt);
        let log = matches!(scale, Some(Scale::Log { .. }));
        let symlog = matches!(scale, Some(Scale::Symlog { .. }));
        let power = matches!(scale, Some(Scale::Pow { .. })) && !sqrt;
        let padding = settings.padding.is_some() && own("Padding");
        for (ending, written, applies) in [
            ("Range", settings.range.is_some(), true),
            ("Clamp", settings.clamp, !band),
            ("Round", settings.round, true),
            ("Percent", settings.percent, number),
            ("Base", settings.base.is_some(), log),
            ("Constant", settings.constant.is_some(), symlog),
            ("Exponent", settings.exponent.is_some(), power),
            ("Padding", padding, band),
            (
                "PaddingInner",
                settings.padding_inner.is_some(),
                band && draws_bands,
            ),
            (
                "PaddingOuter",
                settings.padding_outer.is_some(),
                band && draws_bands,
            ),
            ("Align", settings.align.is_some() && own("Align"), band),
        ] {
            let attribute = format!("{prefix}{ending}");
            if !written {
                continue;
            }
            if projected {
                out.push(ParseWarning::AxisAttributeUnderProjection {
                    attribute,
                    plot: plot.map(str::to_string),
                });
            } else if let Some(word) = scale.and_then(axis_scale_word).filter(|_| !applies) {
                let axis = match ending {
                    "PaddingInner" | "PaddingOuter" if band => "point",
                    "Exponent" if sqrt => "sqrt",
                    _ => word,
                };
                out.push(ParseWarning::AxisAttributeOnWrongAxis {
                    attribute,
                    plot: plot.map(str::to_string),
                    axis: axis.to_string(),
                });
            }
        }
        spaced.push((band, scale.and_then(axis_scale_word)));
    }
    // The plot's own `padding` and `align` stand for both axes, so they are
    // named only where neither has bands.
    for (key, setting) in [("padding", "Padding"), ("align", "Align")] {
        let written = literal_attribute(node, &spec.params, key).is_some_and(|value| {
            !matches!(value, SpecValue::Null) && scale_setting_needs(setting, value).is_none()
        });
        if !written {
            continue;
        }
        if projected {
            out.push(ParseWarning::AxisAttributeUnderProjection {
                attribute: key.to_string(),
                plot: plot.map(str::to_string),
            });
        } else if spaced.iter().all(|(band, _)| !band) {
            if let Some(word) = spaced.iter().find_map(|(_, word)| *word) {
                out.push(ParseWarning::AxisAttributeOnWrongAxis {
                    attribute: key.to_string(),
                    plot: plot.map(str::to_string),
                    axis: word.to_string(),
                });
            }
        }
    }
    out
}
