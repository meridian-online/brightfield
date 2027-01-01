//! Notes for the scale, axis and frame settings a plot writes and nothing in it
//! acts on.

use brightfield_render::axis::{axis_scale_word, tick_count_applies};
use brightfield_render::channel::{Channel, ChannelMap};
use brightfield_render::facet::{FacetGrid, Refused};
use brightfield_render::mark::{interval_cuts_axis, interval_cuts_names, shapes_frame, Projection};
use brightfield_render::scale::{Scale, ScaleSet};
use brightfield_render::scene::{axis_keys_apply, height_over_width, sphere_clip_applies};
use brightfield_spec::ast::{Component, Mark, MarkData, PlotNode, SpecValue, ValueOrParamRef};
use brightfield_spec::layout::{
    idle_density_options, idle_mark_margins, is_facet_setting, literal_attribute, plot_is_split,
    plot_setting_needs, read_axes_settings, read_facet_settings, read_scale_settings,
    refused_setting_warning, resolve_mark_clip, resolve_mark_facets, resolve_plot_clip_in,
    resolve_projection, resolve_projection_domain, resolve_projection_parallels,
    scale_setting_needs, takes_parallels, AxisSide, LabelArrow, MarkFacets, MarkStyle, PlotClip,
    ScaleReading, ScaleType, PROJECTION_INSET_KEYS, PROJECTION_SHAPE_KEYS,
};
use brightfield_spec::support::{mark_option_support, plot_attribute_support, Support};
use brightfield_spec::vocab::MarkKind;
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
        // The axis's own key asks for something, whatever the plot's asks.
        let own = |ending: &str| {
            literal_attribute(node, &spec.params, &format!("{prefix}{ending}")).is_some_and(
                |value| {
                    !matches!(value, SpecValue::Null)
                        && scale_setting_needs(ending, value).is_none()
                },
            )
        };
        let scale = scales.get(channel);
        let band = matches!(scale, Some(Scale::Band { .. }));
        let number = scale.is_some_and(|s| s.number_type().is_some());
        let sqrt = settings.scale == ScaleReading::Set(ScaleType::Sqrt);
        let log = matches!(scale, Some(Scale::Log { .. }));
        let symlog = matches!(scale, Some(Scale::Symlog { .. }));
        let power = matches!(scale, Some(Scale::Pow { .. })) && !sqrt;
        for (ending, written, applies) in [
            ("Range", settings.range.is_some(), true),
            ("Clamp", settings.clamp, !band),
            ("Round", settings.round, true),
            ("Percent", settings.percent, number),
            ("Base", settings.base.is_some(), log),
            ("Constant", settings.constant.is_some(), symlog),
            ("Exponent", settings.exponent.is_some(), power),
            ("Padding", own("Padding"), band),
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
            ("Align", own("Align"), band),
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
    // The plot's own `padding` and `align` stand for both axes and for the
    // columns and rows of small charts, so they are named where none of those is
    // a line of bands.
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
        } else if spaced.iter().all(|(band, _)| !band) && !plot_is_split(node) {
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

/// The warnings for a plot's axis and frame settings that it does not act on:
/// the settings of an axis on a map, which has no axis, those that place an axis
/// an `axisX` or `axisY` mark draws in its stead, a tick spacing on an axis
/// that does not follow a count of ticks, an `aspectRatio` beside a written
/// height or over scales it cannot compare, `clip: sphere` with no globe, and a
/// map's inset on a chart with no projection.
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
    let unused = |attribute: &str, because: String| ParseWarning::FrameSettingUnused {
        attribute: attribute.to_string(),
        plot: plot.map(str::to_string),
        because,
    };
    let marked = |kind| has_mark(node, kind);
    let shown = |side: Option<AxisSide>| side.is_some_and(|side| side != AxisSide::Hidden);
    let mut out = Vec::new();
    for (prefix, axis, channel, mark) in [
        ("x", &axes.x, Channel::X, MarkKind::AxisX),
        ("y", &axes.y, Channel::Y, MarkKind::AxisY),
    ] {
        let own = |ending: &str| node.attributes.contains_key(&format!("{prefix}{ending}"));
        let placing = [
            ("TickSize", axis.tick_size.is_some()),
            ("TickPadding", axis.tick_padding.is_some()),
            ("TickRotate", axis.tick_rotate.is_some()),
            ("Line", axis.line == Some(true)),
            ("LabelAnchor", axis.label_anchor.is_some()),
            (
                "LabelArrow",
                axis.label_arrow
                    .is_some_and(|arrow| arrow != LabelArrow::None),
            ),
            ("LabelOffset", axis.label_offset.is_some()),
        ];
        if projected {
            let shown_or_spaced = [
                ("Axis", shown(axis.side) && own("Axis")),
                ("TickSpacing", axis.tick_spacing.is_some()),
            ];
            for (ending, written) in shown_or_spaced.into_iter().chain(placing) {
                if written {
                    out.push(on_a_map(format!("{prefix}{ending}")));
                }
            }
            continue;
        }
        // The mark draws the axis in the plot's place, with options of its own.
        if axis.side.is_none() && marked(mark) {
            for (ending, written) in placing {
                if written {
                    let because = format!("where an `{}` mark draws the axis", mark.wire_name());
                    out.push(unused(&format!("{prefix}{ending}"), because));
                }
            }
        }
        if let Some(word) = scales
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
    let round = node.items.iter().any(|item| {
        matches!(item, Component::Mark(mark)
            if resolve_mark_clip(mark, &spec.params) == Some(PlotClip::Sphere))
    });
    if round && !sphere_clip_applies(scales) {
        let because = "as `sphere` on a mark in a chart that draws no globe".to_string();
        out.push(unused("clip", because));
    }
    for (key, because) in idle_mark_margins(node, &spec.params) {
        out.push(unused(key, because.to_string()));
    }
    for item in &node.items {
        let Component::Mark(mark) = item else {
            continue;
        };
        for (key, because) in idle_density_options(mark, &spec.params) {
            out.push(unused(key, because.to_string()));
        }
    }
    let asks = |key: &str| {
        literal_attribute(node, &spec.params, key).is_some_and(|value| {
            !matches!(value, SpecValue::Null) && plot_setting_needs(key, value).is_none()
        })
    };
    if let Some(projection) = resolve_projection(node) {
        let projection = Projection::from(projection);
        if asks("projectionParallels") {
            let because = if !takes_parallels(node) {
                Some("on a projection that is not conic")
            } else {
                match resolve_projection_parallels(node, &spec.params) {
                    None => Some("with a parallel that is not a number"),
                    Some(pair) => projection
                        .at_parallels(pair)
                        .is_none()
                        .then_some("with a pair that gives the map no size"),
                }
            };
            out.extend(because.map(|why| unused("projectionParallels", why.to_string())));
        }
        let drawn = scales.projection().unwrap_or(projection);
        if resolve_projection_domain(node, &spec.params)
            .is_some_and(|shapes| shapes_frame(drawn, &shapes).is_none())
        {
            let because = "with an area that has no extent on this map".to_string();
            out.push(unused("projectionDomain", because));
        }
    } else {
        for key in PROJECTION_INSET_KEYS
            .into_iter()
            .chain(PROJECTION_SHAPE_KEYS)
        {
            if asks(key) {
                let because = "on a chart with no map projection".to_string();
                out.push(unused(key, because));
            }
        }
    }
    out
}

/// The marks that draw an axis's ticks or its gridlines.
const DRAWN_ALONG_AN_AXIS: [MarkKind; 8] = [
    MarkKind::AxisX,
    MarkKind::AxisY,
    MarkKind::AxisFx,
    MarkKind::AxisFy,
    MarkKind::GridX,
    MarkKind::GridY,
    MarkKind::GridFx,
    MarkKind::GridFy,
];

fn has_mark(node: &PlotNode, kind: MarkKind) -> bool {
    let is_kind = |item: &Component| matches!(item, Component::Mark(mark) if mark.kind == kind);
    node.items.iter().any(is_kind)
}

/// The notes for a plot's settings for its small charts that are not acted on:
/// one on a chart that is not split, those of a side it is not split along,
/// those of names an `axisFx` or `axisFy` mark draws, and the place of a title
/// that is not written. A setting written as `null` or `false` is passed by.
///
/// `grid` is where the panels stand, on a chart split and drawn at its own size:
/// an inset, a range or a padding it was laid out without is named. A mark's
/// `facetAnchor` on a chart that is not split is named as well, and so are the
/// options [`inert_axis_mark_options`] finds.
pub(super) fn inert_facet_settings(
    plot: Option<&str>,
    node: &PlotNode,
    spec: &Spec,
    scales: &ScaleSet,
    grid: Option<&FacetGrid>,
) -> Vec<ParseWarning> {
    let unused = |attribute: &str, because: String| ParseWarning::FrameSettingUnused {
        attribute: attribute.to_string(),
        plot: plot.map(str::to_string),
        because,
    };
    let asks = |key: &str| {
        literal_attribute(node, &spec.params, key).is_some_and(|value| {
            // A value the setting does not take has a note of its own.
            !matches!(value, SpecValue::Null | SpecValue::Bool(false))
                && refused_setting_warning(key, value).is_none()
                && (!key.ends_with("Label") || matches!(value, SpecValue::String(_)))
        }) && plot_attribute_support(key) == Support::Read
    };
    let split = |side: fn(&MarkFacets) -> bool| {
        node.items.iter().any(
            |item| matches!(item, Component::Mark(mark) if side(&resolve_mark_facets(mark, node))),
        )
    };
    let (across, down) = (split(|f| f.fx.is_some()), split(|f| f.fy.is_some()));
    let settings = read_facet_settings(node, &spec.params);
    let mut out = Vec::new();
    for key in node
        .attributes
        .keys()
        .filter(|key| is_facet_setting(key) && asks(key))
    {
        let (split, side, mark, missing) = if key.starts_with("fx") {
            (across, &settings.x, MarkKind::AxisFx, "columns")
        } else if key.starts_with("fy") {
            (down, &settings.y, MarkKind::AxisFy, "rows")
        } else {
            if !across && !down {
                out.push(unused(key, "on a chart with no small charts".to_string()));
            }
            continue;
        };
        if !split {
            let because = if across || down {
                format!("on small charts with no {missing}")
            } else {
                "on a chart with no small charts".to_string()
            };
            out.push(unused(key, because));
            continue;
        }
        let placing = match &key[2..] {
            "TickSize" | "TickPadding" | "TickRotate" | "TickFormat" | "Label" | "LabelAnchor"
            | "LabelOffset" => true,
            // The gridlines follow the plot's own ticks, whoever draws the names.
            "Ticks" | "TickSpacing" => !side.draws_grid(),
            _ => false,
        };
        if placing && side.axis.side.is_none() && has_mark(node, mark) {
            let because = format!("where an `{}` mark draws the axis", mark.wire_name());
            out.push(unused(key, because));
        } else if key[2..].starts_with("Label") && key.len() > 7 && side.title().is_none() {
            let label = format!("without `{}Label`", &key[..2]);
            out.push(unused(key, label));
        }
    }
    if let Some(grid) = grid {
        let (columns, rows) = grid.refused();
        let columns = ("fx", ["InsetLeft", "InsetRight"], columns);
        let rows = ("fy", ["InsetTop", "InsetBottom"], rows);
        for (prefix, [before, after], Refused { ends, spacing }) in [columns, rows] {
            let own = |ending: &str| format!("{prefix}{ending}");
            let ranged = asks(&own("Range"));
            let insets = [own("Inset"), own(before), own(after)];
            // An inner padding stands in for the one both gaps are read from.
            let whole = (!asks(&own("PaddingInner"))).then_some(("Padding", "padding"));
            let shared = whole.into_iter().chain([("Align", "align")]);
            let of_the_plot = |(ending, plots): (&str, &str)| match own(ending) {
                key if asks(&key) => key,
                _ => plots.to_string(),
            };
            let spacings: Vec<String> = ["PaddingInner", "PaddingOuter", "Round"]
                .map(own)
                .into_iter()
                .chain(shared.map(of_the_plot))
                .collect();
            let written = [(ends && ranged, vec![own("Range")])]
                .into_iter()
                .chain([(ends && !ranged, insets.to_vec())])
                .chain([(spacing, spacings)])
                .filter(|(refused, _)| *refused)
                .flat_map(|(_, keys)| keys)
                .filter(|key| asks(key));
            out.extend(
                written.map(|key| unused(&key, "where the small charts would not fit".to_string())),
            );
        }
    }
    if !across && !down {
        let anchored = |item: &Component| matches!(item, Component::Mark(mark) if option_is_read(mark, "facetAnchor"));
        let anchors = node.items.iter().filter(|item| anchored(item));
        out.extend(
            anchors.map(|_| unused("facetAnchor", "on a chart with no small charts".to_string())),
        );
    }
    out.extend(inert_axis_mark_options(plot, node, spec, scales, grid));
    out
}

/// Whether `mark` writes the option `key`, and Brightfield reads it there.
fn option_is_read(mark: &Mark, key: &str) -> bool {
    mark.options.get(key).is_some_and(|value| {
        !matches!(value, ValueOrParamRef::Value(SpecValue::Null))
            && mark_option_support(mark.kind.wire_name(), key) == Support::Read
    })
}

/// The notes for the options of a plot's axis and grid marks that leave its ticks
/// as they are: a pick among rows a mark has none of, ticks and an interval where
/// its rows place them, an interval beside `ticks` or with no steps on the axis,
/// and a column of texts where the rows place none.
fn inert_axis_mark_options(
    plot: Option<&str>,
    node: &PlotNode,
    spec: &Spec,
    scales: &ScaleSet,
    grid: Option<&FacetGrid>,
) -> Vec<ParseWarning> {
    let mut out = Vec::new();
    for item in &node.items {
        let Component::Mark(mark) = item else {
            continue;
        };
        if !DRAWN_ALONG_AN_AXIS.contains(&mark.kind) {
            continue;
        }
        let written = |key: &str| option_is_read(mark, key);
        let mut idle = |key: &str, because: &str| {
            out.push(ParseWarning::FrameSettingUnused {
                attribute: key.to_string(),
                plot: plot.map(str::to_string),
                because: because.to_string(),
            });
        };
        let listed = mark.data.as_ref().is_some_and(MarkData::lists_values);
        let no_data = match &mark.data {
            Some(MarkData::Inline(items)) => items.is_empty(),
            data => data.is_none(),
        };
        let along = mark.kind.wire_name()[4..].to_ascii_lowercase();
        // Whether a column of the mark's rows is where its ticks are.
        let bound =
            |channel| ChannelMap::from_mark_in_spec(mark, Some(node), &spec.params).has(channel);
        let facets = || resolve_mark_facets(mark, node);
        // A mark that writes its own `x` or `y` takes no tick from a list of values.
        let placed_by_list = listed
            && match (along.as_str(), mark.options.get(&along)) {
                ("x", Some(ValueOrParamRef::Param(_))) => bound(Channel::X),
                ("y", Some(ValueOrParamRef::Param(_))) => bound(Channel::Y),
                ("x" | "y", Some(_)) => false,
                _ => true,
            };
        let placed_by_rows = !listed
            && !no_data
            && match along.as_str() {
                "x" => bound(Channel::X),
                "y" => bound(Channel::Y),
                "fx" => facets().fx.is_some(),
                _ => facets().fy.is_some(),
            };
        if no_data {
            for key in ["select", "sort", "reverse", "z"] {
                if written(key) {
                    idle(key, "on an axis or grid mark with no `data`");
                }
            }
        }
        if placed_by_list || placed_by_rows {
            for key in ["ticks", "tickSpacing", "interval"] {
                if written(key) {
                    idle(key, "on an axis or grid mark with `data`");
                }
            }
        } else if let Some(interval) = MarkStyle::of(mark, &spec.params).interval {
            let cuts = match along.as_str() {
                "x" => scales
                    .get(Channel::X)
                    .map(|s| interval_cuts_axis(s, &interval)),
                "y" => scales
                    .get(Channel::Y)
                    .map(|s| interval_cuts_axis(s, &interval)),
                "fx" => grid.map(|g| interval_cuts_names(g.column_names(), &interval)),
                _ => grid.map(|g| interval_cuts_names(g.row_names(), &interval)),
            };
            if written("ticks") {
                idle("interval", "beside `ticks`");
            } else if cuts == Some(false) {
                idle("interval", "where the axis has no such steps");
            }
        }
        let texts = match mark.options.get("text") {
            Some(ValueOrParamRef::Value(value)) => {
                matches!(value, SpecValue::String(_) | SpecValue::Transform(_))
            }
            _ => false,
        };
        if texts && written("text") && !placed_by_rows {
            let because = if listed {
                "on an axis mark whose `data` is a list of values"
            } else {
                "on an axis mark whose rows place no ticks"
            };
            idle("text", because);
        }
    }
    out
}
