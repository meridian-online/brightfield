//! Notes for the scale, axis and frame settings a plot writes and nothing in it
//! acts on.

use brightfield_render::axis::{axis_scale_word, tick_count_applies};
use brightfield_render::channel::Channel;
use brightfield_render::scale::{Scale, ScaleSet};
use brightfield_render::scene::{axis_keys_apply, height_over_width, sphere_clip_applies};
use brightfield_spec::ast::{PlotNode, SpecValue};
use brightfield_spec::layout::{
    literal_attribute, plot_setting_needs, read_axes_settings, read_scale_settings,
    resolve_plot_clip_in, scale_setting_needs, AxisSide, PlotClip, ScaleReading, ScaleType,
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

/// The warnings for a plot's axis and frame settings that nothing in it acts on:
/// every setting of an axis on a map, which has none, a tick spacing on an axis
/// that does not follow a count of ticks, an `aspectRatio` beside a written
/// height or over scales it cannot compare, and `clip: sphere` with no globe.
pub(super) fn inert_frame_settings(
    plot: Option<&str>,
    node: &PlotNode,
    spec: &Spec,
    scales: &ScaleSet,
) -> Vec<ParseWarning> {
    let axes = read_axes_settings(node, &spec.params);
    let projected = !axis_keys_apply(scales);
    let on_a_map = |attribute: String| ParseWarning::AxisAttributeUnderProjection {
        attribute,
        plot: plot.map(str::to_string),
    };
    let shown = |side: Option<AxisSide>| side.is_some_and(|side| side != AxisSide::Hidden);
    let mut out = Vec::new();
    for (prefix, axis, channel) in [("x", &axes.x, Channel::X), ("y", &axes.y, Channel::Y)] {
        let own = |ending: &str| node.attributes.contains_key(&format!("{prefix}{ending}"));
        if projected {
            for (ending, written) in [
                ("Axis", shown(axis.side) && own("Axis")),
                ("TickSpacing", axis.tick_spacing.is_some()),
                ("TickSize", axis.tick_size.is_some()),
                ("TickPadding", axis.tick_padding.is_some()),
                ("TickRotate", axis.tick_rotate.is_some()),
                ("Line", axis.line == Some(true)),
                ("LabelAnchor", axis.label_anchor.is_some()),
                ("LabelArrow", axis.label_arrow.is_some()),
                ("LabelOffset", axis.label_offset.is_some()),
            ] {
                if written {
                    out.push(on_a_map(format!("{prefix}{ending}")));
                }
            }
        } else if let Some(word) = scales
            .get(channel)
            .filter(|scale| axis.tick_spacing.is_some() && !tick_count_applies(scale))
            .and_then(axis_scale_word)
        {
            out.push(ParseWarning::AxisAttributeOnWrongAxis {
                attribute: format!("{prefix}TickSpacing"),
                plot: plot.map(str::to_string),
                axis: word.to_string(),
            });
        }
    }
    let whole = literal_attribute(node, &spec.params, "axis");
    let asked = whole.is_some_and(|value| {
        !matches!(value, SpecValue::Null | SpecValue::Bool(false))
            && plot_setting_needs("axis", value).is_none()
    });
    if projected && asked {
        out.push(on_a_map("axis".to_string()));
    }

    let unused = |attribute: &str, because: String| ParseWarning::FrameSettingUnused {
        attribute: attribute.to_string(),
        plot: plot.map(str::to_string),
        because,
    };
    let ratio = literal_attribute(node, &spec.params, "aspectRatio").is_some_and(|value| {
        !matches!(value, SpecValue::Null | SpecValue::Bool(false))
            && plot_setting_needs("aspectRatio", value).is_none()
    });
    if ratio {
        if projected {
            out.push(unused("aspectRatio", "on a map".to_string()));
        } else if node.attributes.contains_key("height") {
            let because = "on a chart that sets its height".to_string();
            out.push(unused("aspectRatio", because));
        } else if height_over_width(scales, 1.0).is_none() {
            let because = "with the scales this chart draws".to_string();
            out.push(unused("aspectRatio", because));
        }
    }
    if resolve_plot_clip_in(node, &spec.params) == Some(PlotClip::Sphere)
        && !sphere_clip_applies(scales)
    {
        let because = "as `sphere` on a chart that draws no globe".to_string();
        out.push(unused("clip", because));
    }
    out
}
