//! A chart edit written into the chart file's own text.
//!
//! brightfield changes a chart by applying a [`ChartEdit`] to the parsed
//! [`Spec`]. [`serialise_spec`]
//! writes a whole spec afresh and keeps no comment, so it cannot put an edit
//! into a file an analyst has read or written in. [`write_chart_edit`] writes
//! the same edit into the text the spec was parsed from, as a change to one
//! line, and the bytes around it — the header comment, the comment on each
//! tile, an analyst's own notes — come back as they were
//! (`a_scale_switch_on_a_generated_tile_adds_one_line_inside_its_plot`).
//!
//! **The splice is arcform's.** [`arc::spec::apply_yaml_edits`] is the one
//! format-preserving YAML writer in the estate, and this module does not edit
//! YAML itself: it maps the edit to a path and a value and hands both over. The path
//! comes from [`plot_route`], which walks the same tree the reducer walks.
//!
//! **What is written.** The [`ChartEdit`] kinds listed here, each as a change
//! to the lines it names and no other:
//!
//! - A [`ChartEdit::SetPlotAttribute`], the edit the scale and normalise
//!   switches make. When the plot's mapping carries the key, the value's bytes
//!   are replaced and a comment after it on the line stays; when it does not,
//!   one `key: value` line is added after the plot's last attribute.
//! - A [`ChartEdit::SetChannel`], the edit the shelf makes on each layer it
//!   moves. When the mark carries the channel as a column name, the name inside
//!   the value is rewritten, so the value keeps the quotes it was written in
//!   (`x: 'longitude'` becomes `x: 'median_income'`); a value the rewrite
//!   cannot place, or one that is not a column name, is replaced in the
//!   whole-spec serialiser's spelling. A mark without the channel gains one
//!   line after its last key.
//! - A [`ChartEdit::AddColourLegend`], the edit the shelf makes when a column
//!   goes on colour. One `- legend: color` line is added after the last item of
//!   the plot's list, indented as the list's own items are, and above a
//!   comment that closes the list. A plot that already holds the item
//!   is the spec as it was, so the text comes back unchanged. The indent is
//!   read from arcform: a throwaway key is added to the last item, the line it
//!   lands on says how far in the item's keys sit, and the item goes two
//!   columns short of that. A list whose items are written in flow style gives
//!   no such line, and is refused; so is a list whose item the `- ` is not two
//!   columns wide for, because the text then reads back as another chart.
//! - A [`ChartEdit::RemoveColourLegend`], the edit that takes the item the one
//!   above wrote back out. Each colour legend item of the plot's list is taken
//!   out with arcform's delete of a list item, which removes the item's own
//!   lines and the blank lines that followed it; a comment flush above it,
//!   which arcform's rule of comment ownership would take too, is written
//!   back in its place, and the lines around it stay as they were. A plot that holds none is the spec as it was, so the text comes
//!   back unchanged. Written back with [`ChartEdit::AddColourLegend`] the item
//!   lands after the list's last item, so it returns to its place when it was
//!   the last.
//! - A [`ChartEdit::PlaceColourLegend`], the edit that moves a plot's colour
//!   legend between its right, a band under it, and nowhere. Below is the
//!   plot's keys nested under a `vconcat:` at their place by arcform's nest,
//!   the plot given a `name:` when it had none, and a `legend: color` whose
//!   `for:` names it appended to the `vconcat`; out from below is the legend
//!   deleted and, when that leaves the plot alone in the `vconcat`, the plot's
//!   lines lifted back into its place by arcform's lift. The nest and the lift
//!   move each line with its comments, so a comment above a mark or at the end
//!   of its line stays with it
//!   (`each_legend_move_on_a_plot_in_a_concat_keeps_the_files_comments`). The
//!   legend each move writes is the one the reducer made, in the whole-spec
//!   serialiser's spelling; a comment on the legend's own lines is not kept,
//!   and a comment flush above a legend a move takes out is. It stays where
//!   the legend was, so after a lift it follows the plot's lines and can come
//!   to head the next entry of a concat
//!   (`taking_a_legend_out_from_either_place_keeps_the_comment_above_it`).
//!   Between right and none the move is the item edits' splice.
//! - A [`ChartEdit::RemovePlotAttribute`], the edit that takes a map's
//!   projection out, and the edit each settings-list reset makes. The key's
//!   line is taken out and every comment stays. By arcform's rule of comment
//!   ownership a comment flush above the line is that line's header and goes
//!   with it, so the writer puts it back: the comment is the analyst's text,
//!   and a reset is a statement about one value, not about their note
//!   (`a_comment_flush_above_a_removed_line_stays_and_so_do_the_rest`). Kept
//!   where the line was, the comment then sits flush above the next key, and
//!   by the same rule heads it: a value set again lands after the mapping's
//!   last key, not back under the comment.
//!
//! - A [`ChartEdit::ChangeMarkType`], the edit the shelf's mark cell makes on
//!   each layer it retypes. The mark's `mark:` value is rewritten in place,
//!   keeping its quotes and any comment beside it, with the whole-spec
//!   serialiser's spelling as fallback.
//!
//! - A [`ChartEdit::SetMarkOption`] and a [`ChartEdit::RemoveMarkOption`], the
//!   edits the mark's size and opacity rows make on each layer they set. They
//!   are the plot attribute edits' splices, made in the mark's own mapping, so
//!   a comment on or above the line stays
//!   (`a_mark_option_is_set_replaced_and_taken_out_and_the_comments_stay`).
//!
//! - A [`ChartEdit::SetMarkSource`], the edit that points a mark at another
//!   table (`data: { from: <table> }`). `from:` is rewritten in place for both
//!   flow and block mappings, keeping `filterBy` and surrounding comments
//!   (`setting_a_marks_source_rewrites_from_in_place`).
//!
//! - A [`ChartEdit::TurnSelections`], the edit that goes with bars turned on
//!   their side. The `select:` value of each interactor that reads one axis is
//!   rewritten in place, as a retyped mark's is, and so are the channels one
//!   names under `channels:` and the options a pan or zoom holds for each axis
//!   (`turning_a_pan_takes_its_axes_options_with_it`)
//!   (`turning_the_selections_rewrites_each_one_in_place`).
//!
//! Add mark is refused by kind until it has a writer of its own.
//!
//! The splices are arcform's, so a placement move nests and lifts lines rather
//! than writing them: `SpecEdit::Nest` and `SpecEdit::Lift`, at the arcform
//! revision the workspace pins.
//!
//! **One gesture is several edits, written one at a time.** The shelf's edit
//! on the generated map is a set channel on each of its two dot layers, a
//! removal of its projection, and (when the map carries a countries backdrop)
//! removal of that leading `geo` mark; Save places each into the text the one
//! before it left. An added line lands after the last line of its mapping, so
//! an attribute taken out and put back returns to its place when it was the
//! mapping's last; on a backdrop-free map that round trip is byte-identical,
//! and when a countries backdrop is re-inserted at mark 0 the hero's `plot:`
//! list is rewritten while the restored text parses to the exact generated
//! spec and leaves the surrounding sections verbatim
//! (`putting_longitude_back_on_x_gives_the_text_the_generator_wrote`).
//!
//! **What is promised.** The text returned parses to exactly the spec
//! [`apply_for_fresh_load`] makes of the parsed input. That is checked before
//! the text is returned, so a value the splice cannot place the way the parser
//! reads it back is a refusal and not a file. The reducer is the fresh-load
//! one and not [`apply`](brightfield_spec::edit::apply) because Save writes the
//! edits the page was already drawn with, and a page loaded afresh draws an
//! axis title that changes: [`apply`](brightfield_spec::edit::apply)'s chrome
//! refusals belong to a reload from disk, which this text is not. An edit with
//! no target is refused here for the reducer's reason, and an edit that leaves
//! the spec as it was returns the input unchanged.

use std::fmt;

use arc::spec::{apply_yaml_edits, PathPart, SpecEdit};
use brightfield_spec::ast::{Interactor, ValueOrParamRef};
use brightfield_spec::edit::{
    apply_for_fresh_load, colour_legend_item_indices, colour_legends_below, concat_has_title,
    mark_item_index, plan_unnamed_colour_legend_removal, plot_at_path, plot_route,
    unnamed_colour_legends_for, ChartEdit, LegendPlacement, RefuseReason, StandaloneRemovalStep,
};
use brightfield_spec::layout::collect_legend_nodes;
use brightfield_spec::vocab::InteractorKind;
use brightfield_spec::{
    parse_spec, serialise_spec, serialise_value, Component, Format, Spec, SpecValue,
};

/// Why [`write_chart_edit`] returned no text. Each variant's [`fmt::Display`]
/// is the reason a surface shows.
#[derive(Debug, Clone, PartialEq)]
pub enum ChartTextRefusal {
    /// An edit of a kind that has no text writer yet: change mark type and add
    /// mark.
    UnwrittenKind {
        /// The edit's kind, as [`ChartEdit::kind_name`] spells it.
        kind: &'static str,
    },
    /// The text does not parse as a chart, so the plot cannot be found in it.
    Unparsed {
        /// The parser's error.
        detail: String,
    },
    /// The edit names a plot the text does not hold.
    NoSuchPlot {
        /// The plot path the edit names.
        plot: String,
    },
    /// The edit targets a plot that comes from a `chart:` layout entry, whose
    /// text lives in its own chart file rather than in this dashboard.
    NamedChart {
        /// The plot path the edit names.
        plot: String,
        /// The saved chart named at that entry.
        chart: String,
    },
    /// Moving a colour legend on a dashboard that holds both `chart:` entries
    /// and a standalone `legend: color` without `for:` is refused because the
    /// file alone cannot tell whether a named chart also encodes colour.
    AmbiguousColourLegend {
        /// The plot path the edit names.
        plot: String,
    },
    /// [`apply_for_fresh_load`] refuses the edit on the parsed text.
    Refused {
        /// The reducer's reason.
        reason: RefuseReason,
    },
    /// The value has no one-line spelling, and the edit is written as one
    /// line: an array that holds a mapping or a nested array, or a value YAML
    /// spells over several lines.
    ValueNotOneLine {
        /// The attribute or channel key.
        key: String,
    },
    /// The plot takes the attribute a removal names from `plotDefaults:`, so
    /// the plot's own mapping has no line to take out.
    Inherited {
        /// The attribute key.
        key: String,
    },
    /// arcform's splice refused the edit.
    Splice {
        /// arcform's error.
        detail: String,
    },
    /// The spliced text parses to a chart other than the one
    /// [`apply_for_fresh_load`] makes.
    ReadsBackDifferently {
        /// The attribute or channel key the edit wrote.
        key: String,
    },
}

impl fmt::Display for ChartTextRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChartTextRefusal::UnwrittenKind { kind } => write!(
                f,
                "a {kind} edit is not yet written into the chart file's text"
            ),
            ChartTextRefusal::Unparsed { detail } => {
                write!(f, "the chart file does not parse: {detail}")
            }
            ChartTextRefusal::NoSuchPlot { plot } => {
                write!(f, "the chart file holds no plot at {plot}")
            }
            ChartTextRefusal::NamedChart { plot, chart } => write!(
                f,
                "the plot at {plot} comes from the saved chart {chart}, so it has no text of its own in this dashboard"
            ),
            ChartTextRefusal::AmbiguousColourLegend { plot } => write!(
                f,
                "the dashboard names saved charts beside a standalone colour legend without for:, so moving the colour legend of {plot} is refused"
            ),
            ChartTextRefusal::Refused { reason } => f.write_str(reason.clone().reason()),
            ChartTextRefusal::ValueNotOneLine { key } => {
                write!(f, "the value for {key} does not fit on one line")
            }
            ChartTextRefusal::Inherited { key } => write!(
                f,
                "the plot takes {key} from plotDefaults:, so it has no line of its own to take out"
            ),
            ChartTextRefusal::Splice { detail } => {
                write!(f, "the edit could not be spliced into the text: {detail}")
            }
            ChartTextRefusal::ReadsBackDifferently { key } => write!(
                f,
                "the text written for {key} reads back as a different chart"
            ),
        }
    }
}

impl std::error::Error for ChartTextRefusal {}

/// `text` with `edit` written into it as a change to the lines it names, or
/// why not.
///
/// See the module docs for what is written and what is promised. Nothing is
/// read or written on disk: the caller owns the file.
pub fn write_chart_edit(text: &str, edit: &ChartEdit) -> Result<String, ChartTextRefusal> {
    let (plot, key) = match edit {
        ChartEdit::SetPlotAttribute { plot, key, .. }
        | ChartEdit::RemovePlotAttribute { plot, key }
        | ChartEdit::SetMarkOption { plot, key, .. }
        | ChartEdit::RemoveMarkOption { plot, key, .. } => (plot, key.as_str()),
        ChartEdit::SetChannel { plot, channel, .. } => (plot, channel.as_str()),
        ChartEdit::SetMarkSource { plot, .. } => (plot, "from"),
        ChartEdit::ChangeMarkType { plot, .. } => (plot, "mark"),
        ChartEdit::TurnSelections { plot } => (plot, "select"),
        ChartEdit::AddColourLegend { plot }
        | ChartEdit::RemoveColourLegend { plot }
        | ChartEdit::PlaceColourLegend { plot, .. } => (plot, LEGEND_KEY),
        ChartEdit::RemoveMark { plot, .. } | ChartEdit::InsertMark { plot, .. } => {
            (plot, PLOT_LIST_KEY)
        }
        ChartEdit::AddMark { .. } => {
            return Err(ChartTextRefusal::UnwrittenKind {
                kind: edit.kind_name(),
            })
        }
    };
    let parsed_doc = parse_for_edit(text)?;
    if let Some(chart) = named_chart_covering(&parsed_doc.named_charts, &plot.0) {
        return Err(ChartTextRefusal::NamedChart {
            plot: plot.0.clone(),
            chart: chart.to_string(),
        });
    }
    if matches!(edit, ChartEdit::PlaceColourLegend { .. })
        && !parsed_doc.named_charts.is_empty()
        && has_unnamed_colour_legend(&parsed_doc.spec)
    {
        return Err(ChartTextRefusal::AmbiguousColourLegend {
            plot: plot.0.clone(),
        });
    }
    let parsed = parsed_doc.spec;
    let mut edited = parsed.clone();
    apply_for_fresh_load(&mut edited, edit).map_err(|reason| match reason {
        RefuseReason::PlotNotFound => ChartTextRefusal::NoSuchPlot {
            plot: plot.0.clone(),
        },
        reason => ChartTextRefusal::Refused { reason },
    })?;
    if edited == parsed {
        return Ok(text.to_string());
    }
    let route: Vec<PathPart> = plot_route(&parsed, &plot.0)
        .ok_or_else(|| ChartTextRefusal::NoSuchPlot {
            plot: plot.0.clone(),
        })?
        .into_iter()
        .flat_map(|(concat, index)| [PathPart::from(concat), PathPart::from(index)])
        .collect();

    // The splices to try, in order, each a batch applied in sequence; the
    // first whose text reads back as the edited spec is the one written.
    let splices = match edit {
        ChartEdit::SetPlotAttribute { key, value, .. } => {
            let spelled = one_line(key, value)?;
            vec![vec![set_key(text, route, key, spelled)]]
        }
        ChartEdit::RemovePlotAttribute { key, .. } => {
            if current_value(text, &route, key).is_none() {
                return Err(ChartTextRefusal::Inherited { key: key.clone() });
            }
            let mut path = route;
            path.push(PathPart::from(key.as_str()));
            vec![vec![SpecEdit::Delete { path }]]
        }
        ChartEdit::SetMarkOption {
            mark_ordinal,
            key,
            value,
            ..
        } => {
            let index = plot_at_path(&parsed, &plot.0)
                .and_then(|p| mark_item_index(p, *mark_ordinal))
                .ok_or(ChartTextRefusal::Refused {
                    reason: RefuseReason::NoSuchMark,
                })?;
            let mut mark = route;
            mark.extend([PathPart::from(PLOT_LIST_KEY), PathPart::from(index)]);
            let spelled = one_line(key, value)?;
            vec![vec![set_key(text, mark, key, spelled)]]
        }
        ChartEdit::RemoveMarkOption {
            mark_ordinal, key, ..
        } => {
            let index = plot_at_path(&parsed, &plot.0)
                .and_then(|p| mark_item_index(p, *mark_ordinal))
                .ok_or(ChartTextRefusal::Refused {
                    reason: RefuseReason::NoSuchMark,
                })?;
            let mut path = route;
            path.extend([
                PathPart::from(PLOT_LIST_KEY),
                PathPart::from(index),
                PathPart::from(key.as_str()),
            ]);
            vec![vec![SpecEdit::Delete { path }]]
        }
        ChartEdit::SetChannel {
            mark_ordinal,
            channel,
            column,
            ..
        } => {
            let index = plot_at_path(&parsed, &plot.0)
                .and_then(|p| mark_item_index(p, *mark_ordinal))
                .ok_or(ChartTextRefusal::Refused {
                    reason: RefuseReason::NoSuchMark,
                })?;
            let mut mark = route;
            mark.extend([PathPart::from("plot"), PathPart::from(index)]);
            let spelled = one_line(channel, &SpecValue::String(column.clone()))?;
            let mut splices = Vec::with_capacity(2);
            // The column's name rewritten inside the value keeps the value's
            // quotes; the serialiser's spelling is what a value the rewrite
            // cannot place falls back to.
            if let Some(serde_yaml::Value::String(from)) = current_value(text, &mark, channel) {
                let mut path = mark.clone();
                path.push(PathPart::from(channel.as_str()));
                splices.push(vec![SpecEdit::RewriteFragment {
                    path,
                    from,
                    to: column.clone(),
                }]);
            }
            splices.push(vec![set_key(text, mark, channel, spelled)]);
            splices
        }
        ChartEdit::SetMarkSource {
            mark_ordinal,
            source,
            ..
        } => {
            let index = plot_at_path(&parsed, &plot.0)
                .and_then(|p| mark_item_index(p, *mark_ordinal))
                .ok_or(ChartTextRefusal::Refused {
                    reason: RefuseReason::NoSuchMark,
                })?;
            let mut mark = route;
            mark.extend([PathPart::from(PLOT_LIST_KEY), PathPart::from(index)]);
            let mut data_path = mark.clone();
            data_path.push(PathPart::from("data"));
            let mut splices = Vec::with_capacity(3);
            if let Some(serde_yaml::Value::String(from)) = current_value(text, &data_path, "from") {
                let mut from_path = data_path.clone();
                from_path.push(PathPart::from("from"));
                splices.push(vec![SpecEdit::RewriteFragment {
                    path: from_path,
                    from,
                    to: source.clone(),
                }]);
            }
            if let Ok(spelled) = one_line("from", &SpecValue::String(source.clone())) {
                splices.push(vec![set_key(text, data_path, "from", spelled)]);
            }
            if let Some(Component::Mark(edited_mark)) =
                plot_at_path(&edited, &plot.0).and_then(|p| p.items.get(index))
            {
                if let Some(brightfield_spec::ast::MarkData::From {
                    source: s,
                    filter_by,
                    extras,
                }) = &edited_mark.data
                {
                    let mut map = extras.clone();
                    map.shift_insert(0, "from".to_string(), SpecValue::String(s.clone()));
                    if let Some(fb) = filter_by {
                        map.shift_insert(1, "filterBy".to_string(), SpecValue::Param(fb.clone()));
                    }
                    if let Ok(spelled) = one_line("data", &SpecValue::Object(map)) {
                        splices.push(vec![set_key(text, mark, "data", spelled)]);
                    }
                }
            }
            splices
        }
        ChartEdit::AddColourLegend { .. } => {
            vec![vec![append_legend_item(
                text,
                &parsed,
                &plot.0,
                route,
                COLOUR_LEGEND_ITEM,
            )?]]
        }
        ChartEdit::RemoveColourLegend { .. } => {
            vec![delete_legend_items(&parsed, &plot.0, route)]
        }
        ChartEdit::PlaceColourLegend { at, .. } => {
            let written = place_colour_legend(text, &parsed, &edited, edit, route, *at)?;
            return if reads_back_as(&written, &edited, &parsed_doc.named_charts, false) {
                Ok(written)
            } else {
                Err(ChartTextRefusal::ReadsBackDifferently {
                    key: key.to_string(),
                })
            };
        }
        ChartEdit::RemoveMark { mark_ordinal, .. } => {
            let index = plot_at_path(&parsed, &plot.0)
                .and_then(|p| mark_item_index(p, *mark_ordinal))
                .ok_or(ChartTextRefusal::Refused {
                    reason: RefuseReason::NoSuchMark,
                })?;
            let mut path = route;
            path.extend([PathPart::from(PLOT_LIST_KEY), PathPart::from(index)]);
            // The comment above a mark is about the mark, so it goes with it:
            // the delete is arcform's own, which takes the comment flush above
            // the element, and not `apply_keeping_headers`.
            let written = apply_yaml_edits(text, &[SpecEdit::Delete { path }]).map_err(|e| {
                ChartTextRefusal::Splice {
                    detail: e.to_string(),
                }
            })?;
            return if reads_back_as(&written, &edited, &parsed_doc.named_charts, true) {
                Ok(written)
            } else {
                Err(ChartTextRefusal::ReadsBackDifferently {
                    key: key.to_string(),
                })
            };
        }
        ChartEdit::InsertMark { mark, .. } => {
            let mut splices = Vec::with_capacity(2);
            if let Some(appended) = plot_at_path(&parsed, &plot.0)
                .zip(plot_at_path(&edited, &plot.0))
                .filter(|(before, after)| {
                    after.items.len() == before.items.len() + 1
                        && after.items[..before.items.len()] == before.items[..]
                })
                .and_then(|_| {
                    let item = component_text(Component::Mark((**mark).clone())).ok()?;
                    append_legend_item(text, &parsed, &plot.0, route.clone(), &item).ok()
                })
            {
                splices.push(vec![appended]);
            }
            splices.push(vec![rewrite_plot_list(
                text, &parsed, &edited, &plot.0, route,
            )?]);
            splices
        }
        ChartEdit::ChangeMarkType {
            mark_ordinal,
            new_kind,
            ..
        } => {
            let index = plot_at_path(&parsed, &plot.0)
                .and_then(|p| mark_item_index(p, *mark_ordinal))
                .ok_or(ChartTextRefusal::Refused {
                    reason: RefuseReason::NoSuchMark,
                })?;
            let mut mark = route;
            mark.extend([PathPart::from("plot"), PathPart::from(index)]);
            let wire = new_kind.wire_name().to_string();
            let spelled = one_line("mark", &SpecValue::String(wire.clone()))?;
            let mut splices = Vec::with_capacity(2);
            if let Some(serde_yaml::Value::String(from)) = current_value(text, &mark, "mark") {
                let mut path = mark.clone();
                path.push(PathPart::from("mark"));
                splices.push(vec![SpecEdit::RewriteFragment {
                    path,
                    from,
                    to: wire,
                }]);
            }
            splices.push(vec![set_key(text, mark, "mark", spelled)]);
            splices
        }
        ChartEdit::TurnSelections { .. } => {
            let items = plot_at_path(&parsed, &plot.0).map_or(&[][..], |p| p.items.as_slice());
            let (mut in_place, mut rewritten) = (Vec::new(), Vec::new());
            for (index, item) in items.iter().enumerate() {
                let Component::Interactor(interactor) = item else {
                    continue;
                };
                let Some(turned) = interactor.turned() else {
                    continue;
                };
                let mut item = route.clone();
                item.extend([PathPart::from(PLOT_LIST_KEY), PathPart::from(index)]);
                if let Some(ValueOrParamRef::Value(channels)) = turned
                    .options
                    .get("channels")
                    .filter(|named| interactor.options.get("channels") != Some(*named))
                {
                    let spelled = one_line("channels", channels)?;
                    let named = set_key(text, item.clone(), "channels", spelled);
                    in_place.extend(channels_in_place(&item, interactor, channels));
                    rewritten.push(named);
                }
                if interactor.kind.pans() {
                    in_place.extend(turned_axis_options(text, &item, interactor));
                    rewritten.push(turned_whole(text, &item, &turned)?);
                    if let Some(select) = kind_in_place(&item, interactor.kind, turned.kind) {
                        in_place.push(select);
                    }
                    continue;
                }
                if turned.kind == interactor.kind {
                    continue;
                }
                let wire = turned.kind.wire_name().to_string();
                let spelled = one_line("select", &SpecValue::String(wire))?;
                in_place.extend(kind_in_place(&item, interactor.kind, turned.kind));
                rewritten.push(set_key(text, item, "select", spelled));
            }
            vec![in_place, rewritten]
        }
        ChartEdit::AddMark { .. } => {
            return Err(ChartTextRefusal::UnwrittenKind {
                kind: edit.kind_name(),
            })
        }
    };

    let mut refusal = ChartTextRefusal::ReadsBackDifferently {
        key: key.to_string(),
    };
    for splice in splices {
        match apply_keeping_headers(text, &splice) {
            Ok(written) => {
                if reads_back_as(&written, &edited, &parsed_doc.named_charts, true) {
                    return Ok(written);
                }
                refusal = ChartTextRefusal::ReadsBackDifferently {
                    key: key.to_string(),
                };
            }
            Err(e) => refusal = e,
        }
    }
    Err(refusal)
}

/// Sentinel prefix written into the stand-in `hspace` value that replaces each
/// `chart: <name>` layout entry while parsing a dashboard file for editing or
/// version diffing. Distinguishes a named chart entry from any numeric spacer
/// and distinguishes one chart name from another during the read-back check.
const CHART_STANDIN_PREFIX: &str = "bf-named-chart:";

/// A chart or dashboard file parsed for editing or diffing, with any
/// `chart: <name>` layout entries replaced by stand-in components so the
/// Mosaic parser reads every inline plot at its real component path.
pub(crate) struct ParsedForEdit {
    pub(crate) spec: Spec,
    /// `(component_path, chart_name)` for each `chart: <name>` entry found
    /// inside `hconcat:` or `vconcat:`, in document order.
    pub(crate) named_charts: Vec<(String, String)>,
}

/// Parse `text` as a chart spec, substituting stand-in spacers for any
/// `chart: <name>` layout entries inside `hconcat:` or `vconcat:` so inline
/// plots beside them keep their exact component paths.
pub(crate) fn parse_for_edit(text: &str) -> Result<ParsedForEdit, ChartTextRefusal> {
    if let Ok(mut doc) = serde_yaml::from_str::<serde_yaml::Value>(text) {
        if doc.is_mapping() {
            let mut named_charts = Vec::new();
            replace_named_charts_for_parse(&mut doc, "root", &mut named_charts);
            if !named_charts.is_empty() {
                // A dashboard with a bare `data:` or `params:` section relies
                // on its named charts to populate those mappings; give the
                // parser empty mappings so the inline plots still parse.
                if let Some(root) = doc.as_mapping_mut() {
                    for section in ["data", "params"] {
                        if let Some(entry) = root.get_mut(section) {
                            if entry.is_null() {
                                *entry = serde_yaml::Value::Mapping(serde_yaml::Mapping::new());
                            }
                        }
                    }
                }
                let standin =
                    serde_yaml::to_string(&doc).map_err(|e| ChartTextRefusal::Unparsed {
                        detail: e.to_string(),
                    })?;
                let spec = parse_spec(&standin, Format::Yaml)
                    .map_err(|e| ChartTextRefusal::Unparsed {
                        detail: e.to_string(),
                    })?
                    .spec;
                return Ok(ParsedForEdit { spec, named_charts });
            }
        }
    }
    let spec = parse_spec(text, Format::Yaml)
        .map_err(|e| ChartTextRefusal::Unparsed {
            detail: e.to_string(),
        })?
        .spec;
    Ok(ParsedForEdit {
        spec,
        named_charts: Vec::new(),
    })
}

fn replace_named_charts_for_parse(
    node: &mut serde_yaml::Value,
    path: &str,
    named_charts: &mut Vec<(String, String)>,
) {
    if path != "root" {
        if let Some(name) = node.get("chart").and_then(serde_yaml::Value::as_str) {
            let name = name.to_string();
            named_charts.push((path.to_string(), name.clone()));
            let mut standin = serde_yaml::Mapping::new();
            standin.insert(
                serde_yaml::Value::from("hspace"),
                serde_yaml::Value::from(format!("{CHART_STANDIN_PREFIX}{name}")),
            );
            *node = serde_yaml::Value::Mapping(standin);
            return;
        }
    }
    for key in ["hconcat", "vconcat"] {
        if let Some(list) = node
            .get_mut(key)
            .and_then(serde_yaml::Value::as_sequence_mut)
        {
            for (i, child) in list.iter_mut().enumerate() {
                replace_named_charts_for_parse(child, &format!("{path}/{key}[{i}]"), named_charts);
            }
        }
    }
}

/// Whether `spec` holds a standalone `legend: color` node with no `for:`.
fn has_unnamed_colour_legend(spec: &Spec) -> bool {
    collect_legend_nodes(spec).into_iter().any(|(_, legend)| {
        legend.channel == brightfield_spec::vocab::LegendChannel::Color
            && !legend.options.contains_key("for")
    })
}

/// The chart name if `plot_path` is at or inside any `chart:` entry recorded
/// in `named_charts`.
fn named_chart_covering<'a>(
    named_charts: &'a [(String, String)],
    plot_path: &str,
) -> Option<&'a str> {
    named_charts.iter().find_map(|(entry_path, chart_name)| {
        (plot_path == entry_path
            || plot_path
                .strip_prefix(entry_path.as_str())
                .is_some_and(|rest| rest.starts_with('/')))
        .then_some(chart_name.as_str())
    })
}

/// Whether `written` parses back to `expected` with every `chart:` entry
/// preserved. When `check_paths` is `true`, each entry must also keep its exact
/// component path; `PlaceColourLegend` passes `false` because deleting a
/// sibling legend can shift a later entry's index while `after.spec == *expected`
/// verifies its new position in the tree.
fn reads_back_as(
    written: &str,
    expected: &Spec,
    expected_charts: &[(String, String)],
    check_paths: bool,
) -> bool {
    let Ok(after) = parse_for_edit(written) else {
        return false;
    };
    if after.spec != *expected {
        let wanted = as_written(expected);
        if wanted.is_none() || wanted != as_written(&after.spec) {
            return false;
        }
    }
    if check_paths {
        after.named_charts == expected_charts
    } else {
        after.named_charts.len() == expected_charts.len()
            && after
                .named_charts
                .iter()
                .zip(expected_charts)
                .all(|((_, a), (_, b))| a == b)
    }
}

/// `spec` as its own file would read back, or `None` where it cannot be written.
///
/// Whether `y: { count: }` is a summary depends on the mark's other keys, so an
/// edit to one of those can leave `spec` holding a summary, or a plain map, that
/// the same text parses the other way: a histogram whose x takes a plain column,
/// until its mark is changed too. The written text is right in either case.
///
/// Both sides of a comparison go through here, since the serialiser spells some
/// things its own way: the `meridian` scheme as its colours, and `mean` as `avg`.
fn as_written(spec: &Spec) -> Option<Spec> {
    let mut value = serde_yaml::to_value(spec).ok()?;
    spell_mean_as_avg(&mut value);
    let text = serde_yaml::to_string(&value).ok()?;
    parse_for_edit(&text).ok().map(|doc| doc.spec)
}

/// Write each `{ mean: column }` in `value` as `{ avg: column }`, the same
/// summary, which the parser has already done where it read one as a summary.
fn spell_mean_as_avg(value: &mut serde_yaml::Value) {
    match value {
        serde_yaml::Value::Mapping(map) => {
            if map.len() == 1 {
                if let Some(column) = map.remove("mean") {
                    map.insert("avg".into(), column);
                }
            }
            map.values_mut().for_each(spell_mean_as_avg);
        }
        serde_yaml::Value::Sequence(items) => items.iter_mut().for_each(spell_mean_as_avg),
        _ => {}
    }
}

/// The key a plot's list of marks and other items is written under.
const PLOT_LIST_KEY: &str = "plot";

/// The splice that writes the `plot:` list of the plot at `route`, which is
/// `plot_path` in `parsed`, as it stands in `edited`: each item spelled as the
/// serialiser spells it, indented as the list's own items are.
///
/// A mark put in among the others has no splice of its own: arcform appends to
/// a list and does not insert into one. So the whole list is written again,
/// and its items lose the spelling and the comments the file gave them.
fn rewrite_plot_list(
    text: &str,
    parsed: &Spec,
    edited: &Spec,
    plot_path: &str,
    route: Vec<PathPart>,
) -> Result<SpecEdit, ChartTextRefusal> {
    let no_list = || ChartTextRefusal::Splice {
        detail: "the plot has no list of items to write".to_string(),
    };
    let last = plot_at_path(parsed, plot_path)
        .and_then(|p| p.items.len().checked_sub(1))
        .ok_or_else(no_list)?;
    let items = plot_at_path(edited, plot_path)
        .ok_or_else(no_list)?
        .items
        .clone();
    let mut list = route;
    list.push(PathPart::from(PLOT_LIST_KEY));
    let indent = item_indent(text, &list, last)?;
    let mut value = String::new();
    for item in items {
        value.push('\n');
        value.push_str(&dashed(&indent, &component_text(item)?));
    }
    Ok(SpecEdit::Replace { path: list, value })
}

/// The splice that appends `item`, the text after an item's `- `, to the
/// `plot:` list of the plot at `route`, which is `plot_path` in `parsed`,
/// indented as the list's own items are. Its later lines, if it has any, are
/// indented two columns past the `- `.
fn append_legend_item(
    text: &str,
    parsed: &Spec,
    plot_path: &str,
    route: Vec<PathPart>,
    item: &str,
) -> Result<SpecEdit, ChartTextRefusal> {
    let last = plot_at_path(parsed, plot_path)
        .and_then(|p| p.items.len().checked_sub(1))
        .ok_or_else(|| ChartTextRefusal::Splice {
            detail: "the plot's list has no item to place a legend after".to_string(),
        })?;
    let mut list = route;
    list.push(PathPart::from("plot"));
    let indent = item_indent(text, &list, last)?;
    Ok(SpecEdit::Append {
        path: list,
        item: dashed(&indent, item),
    })
}

/// `item`, an item's text after its `- `, written as an item of a block list
/// whose dashes sit at `indent`.
fn dashed(indent: &str, item: &str) -> String {
    item.lines()
        .enumerate()
        .map(|(i, line)| match i {
            0 => format!("{indent}- {line}"),
            _ => format!("{indent}  {line}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The splices that take each colour legend item out of the `plot:` list of
/// the plot at `route`, which is `plot_path` in `parsed`.
fn delete_legend_items(parsed: &Spec, plot_path: &str, route: Vec<PathPart>) -> Vec<SpecEdit> {
    let items = plot_at_path(parsed, plot_path)
        .map(colour_legend_item_indices)
        .unwrap_or_default();
    let mut list = route;
    list.push(PathPart::from("plot"));
    // Last item first: each edit in a batch sees the text the one before it
    // left, so an item above the one being taken out has not moved when its
    // turn comes.
    items
        .into_iter()
        .rev()
        .map(|index| {
            let mut path = list.clone();
            path.push(PathPart::from(index));
            SpecEdit::Delete { path }
        })
        .collect()
}

/// `edits` applied to `text` one at a time, each [`SpecEdit::Delete`] keeping
/// the comment flush above the element it takes out.
///
/// arcform's delete takes that comment with the element, by its rule of comment
/// ownership. A removal here is a statement about one value, not about the
/// analyst's note, so the comment is written back where the element was. To
/// find it, the delete is also run over the text with each comment line made
/// unique: the comment lines that run takes out, from the first line it
/// changes, are the header.
fn apply_keeping_headers(text: &str, edits: &[SpecEdit]) -> Result<String, ChartTextRefusal> {
    let splice = |text: &str, edit: &SpecEdit| {
        apply_yaml_edits(text, std::slice::from_ref(edit)).map_err(|e| ChartTextRefusal::Splice {
            detail: e.to_string(),
        })
    };
    let mut text = text.to_string();
    for edit in edits {
        let written = splice(&text, edit)?;
        if !matches!(edit, SpecEdit::Delete { .. }) {
            text = written;
            continue;
        }
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        let probe: String = lines
            .iter()
            .enumerate()
            .map(|(i, line)| {
                let body = line.trim_end_matches(['\r', '\n']);
                let indent = &body[..body.len() - body.trim_start().len()];
                if body.trim_start().starts_with('#') {
                    format!("{indent}#~{i}{}", &line[body.len()..])
                } else {
                    (*line).to_string()
                }
            })
            .collect();
        let probed = splice(&probe, edit)?;
        let before: Vec<&str> = probe.split_inclusive('\n').collect();
        let after: Vec<&str> = probed.split_inclusive('\n').collect();
        let start = before
            .iter()
            .zip(&after)
            .take_while(|(a, b)| a == b)
            .count();
        let header = before[start..]
            .iter()
            .take_while(|line| line.trim_start().starts_with("#~") && !after.contains(line))
            .count();
        let at: usize = lines[..start].iter().map(|line| line.len()).sum();
        let kept: String = lines[start..start + header].concat();
        text = format!("{}{kept}{}", &written[..at], &written[at..]);
    }
    Ok(text)
}

/// The keys a chart file's root mapping holds for the spec rather than for its
/// root component — the keys the parser's root walk takes before it reads the
/// rest as the component (`parse/walk.rs`, `walk_spec`'s match).
const SPEC_KEYS: &[&str] = &["meta", "data", "params", "config", "plotDefaults"];

/// The key a below placement nests the plot's lines under.
const VCONCAT_KEY: &str = "vconcat";

/// Convert a component path (`"root"`, `"root/hconcat[0]/vconcat[1]"`) to its
/// YAML path steps.
fn component_route(path: &str) -> Vec<PathPart> {
    path.strip_prefix("root")
        .into_iter()
        .flat_map(|rest| rest.split('/').skip(1))
        .filter_map(|step| {
            let (key, rest) = step.split_once('[')?;
            let index: usize = rest.strip_suffix(']')?.parse().ok()?;
            Some([PathPart::from(key), PathPart::from(index)])
        })
        .flatten()
        .collect()
}

/// The length of the YAML sequence at `route`, if `route` resolves to one.
fn sequence_len(text: &str, route: &[PathPart]) -> Option<usize> {
    let mut node: serde_yaml::Value = serde_yaml::from_str(text).ok()?;
    for part in route {
        node = step_yaml(&node, part)?.clone();
    }
    node.as_sequence().map(Vec::len)
}

/// Apply each delete and lift step that removes a standalone colour legend with
/// no `for:` from `text`, keeping any comment flush above a deleted entry.
fn apply_standalone_removals(
    text: &str,
    steps: &[StandaloneRemovalStep],
) -> Result<String, ChartTextRefusal> {
    let mut current = text.to_string();
    for step in steps {
        match step {
            StandaloneRemovalStep::Delete { parent, key, index } => {
                let mut path = component_route(parent);
                path.push(PathPart::from(*key));
                path.push(PathPart::from(*index));
                current = apply_keeping_headers(&current, &[SpecEdit::Delete { path }])?;
            }
            StandaloneRemovalStep::Lift { parent, key } => {
                let path = component_route(parent);
                current = apply_yaml_edits(
                    &current,
                    &[SpecEdit::Lift {
                        path,
                        key: (*key).to_string(),
                    }],
                )
                .map_err(|e| ChartTextRefusal::Splice {
                    detail: e.to_string(),
                })?;
            }
        }
    }
    Ok(current)
}

/// [`ChartEdit::PlaceColourLegend`] written into `text`, which parses to
/// `parsed`; `edited` is the spec the reducer made of `parsed`, and `route` is
/// the plot's mapping.
///
/// The legend a move writes is the one in `edited`, spelled as the whole-spec
/// serialiser spells it, so each option the legend carries arrives as the
/// reducer carried it. A move between right and none without a standalone
/// legend is the item edit's splice.
///
/// - To below, each colour legend item of the plot's list is deleted and any
///   standalone colour legend with no `for:` belonging to the plot is deleted
///   (lifting any single-entry concat left behind), the plot is given its
///   `name:` when it had none, its keys are nested under a `vconcat:` at their
///   place with arcform's nest, and the legend is appended to the `vconcat`
///   after the plot. The nest keeps every moved line's comment.
/// - From below, each colour legend under the plot is deleted from the
///   `vconcat`, and when that leaves the plot alone in it, arcform's lift puts
///   the plot's lines in the `vconcat`'s place. The lift refuses a sequence of
///   two items, which is why the deletes come first. Any standalone colour
///   legend with no `for:` belonging to the plot is deleted and lifted too. To
///   right, the item is then appended to the plot's list; to none, any colour
///   legend item the plot still holds is deleted.
fn place_colour_legend(
    text: &str,
    parsed: &Spec,
    edited: &Spec,
    edit: &ChartEdit,
    route: Vec<PathPart>,
    at: LegendPlacement,
) -> Result<String, ChartTextRefusal> {
    let plot_path = edit.plot_path();
    let splice = |text: &str, edits: &[SpecEdit]| {
        apply_yaml_edits(text, edits).map_err(|e| ChartTextRefusal::Splice {
            detail: e.to_string(),
        })
    };
    match (colour_legends_below(parsed, plot_path), at) {
        (Some(_), LegendPlacement::Below) => Ok(text.to_string()),
        (None, LegendPlacement::Right) => splice(
            text,
            &[append_legend_item(
                text,
                parsed,
                plot_path,
                route,
                COLOUR_LEGEND_ITEM,
            )?],
        ),
        (None, LegendPlacement::None) => {
            let moved =
                apply_keeping_headers(text, &delete_legend_items(parsed, plot_path, route))?;
            let (steps, _) = plan_unnamed_colour_legend_removal(parsed, plot_path);
            if steps.is_empty() {
                Ok(moved)
            } else {
                apply_standalone_removals(&moved, &steps)
            }
        }
        (None, LegendPlacement::Below) => {
            let item_deletes = delete_legend_items(parsed, plot_path, route.clone());
            let (steps, after_removal) = plan_unnamed_colour_legend_removal(parsed, plot_path);
            let (base, route, mut edits) = if steps.is_empty() {
                (text.to_string(), route, item_deletes)
            } else {
                let without_items = if item_deletes.is_empty() {
                    text.to_string()
                } else {
                    splice(text, &item_deletes)?
                };
                let moved = apply_standalone_removals(&without_items, &steps)?;
                (moved, component_route(&after_removal), Vec::new())
            };
            let wrapped = format!("{after_removal}/vconcat[0]");
            let name_of = |spec: &Spec, path: &str| {
                plot_at_path(spec, path).and_then(|p| p.attributes.get("name").cloned())
            };
            let name = name_of(edited, &wrapped);
            let mut keys = mapping_keys(&base, &route);
            if name != name_of(parsed, plot_path) {
                let spelled = one_line("name", name.as_ref().unwrap_or(&SpecValue::Null))?;
                edits.push(set_key(&base, route.clone(), "name", spelled));
                if !keys.iter().any(|k| k == "name") {
                    keys.push("name".to_string());
                }
            }
            edits.push(SpecEdit::Nest {
                path: route.clone(),
                keys,
                under: VCONCAT_KEY.to_string(),
            });
            let nested = splice(&base, &edits)?;
            let legend = collect_legend_nodes(edited)
                .into_iter()
                .find(|(path, _)| *path == format!("{after_removal}/vconcat[1]"))
                .map(|(_, legend)| Component::Legend(legend.clone()))
                .ok_or_else(|| ChartTextRefusal::Splice {
                    detail: "the edit made no legend under the plot".to_string(),
                })?;
            let mut concat = route;
            concat.push(PathPart::from(VCONCAT_KEY));
            let indent = item_indent(&nested, &concat, 0)?;
            splice(
                &nested,
                &[SpecEdit::Append {
                    path: concat,
                    item: dashed(&indent, &component_text(legend)?),
                }],
            )
        }
        (Some(legends), LegendPlacement::Right | LegendPlacement::None) => {
            let parent = route[..route.len().saturating_sub(2)].to_vec();
            let mut concat = parent.clone();
            concat.push(PathPart::from(VCONCAT_KEY));
            let deletes: Vec<SpecEdit> = legends
                .iter()
                .rev()
                .map(|&index| {
                    let mut path = concat.clone();
                    path.push(PathPart::from(index));
                    SpecEdit::Delete { path }
                })
                .collect();
            let mut moved = apply_keeping_headers(text, &deletes)?;
            let parent_path = plot_path
                .rsplit_once('/')
                .map_or("root", |(parent_path, _)| parent_path);
            let (mut after, mut route) = if sequence_len(&moved, &concat) == Some(1)
                && !concat_has_title(parsed, parent_path)
            {
                moved = splice(
                    &moved,
                    &[SpecEdit::Lift {
                        path: parent.clone(),
                        key: VCONCAT_KEY.to_string(),
                    }],
                )?;
                (parent_path.to_string(), parent)
            } else {
                (plot_path.to_string(), route)
            };
            if !unnamed_colour_legends_for(parsed, plot_path).is_empty() {
                let post_below = parse_for_edit(&moved)?.spec;
                let (steps, final_after) = plan_unnamed_colour_legend_removal(&post_below, &after);
                if !steps.is_empty() {
                    moved = apply_standalone_removals(&moved, &steps)?;
                    route = component_route(&final_after);
                    after = final_after;
                }
            }
            if at == LegendPlacement::None {
                return apply_keeping_headers(
                    &moved,
                    &delete_legend_items(parsed, plot_path, route),
                );
            }
            let item = plot_at_path(edited, &after)
                .and_then(|p| p.items.last())
                .filter(|_| {
                    plot_at_path(parsed, plot_path)
                        .is_some_and(|p| colour_legend_item_indices(p).is_empty())
                });
            match item {
                Some(item) => {
                    let item = component_text(item.clone())?;
                    splice(
                        &moved,
                        &[append_legend_item(&moved, parsed, plot_path, route, &item)?],
                    )
                }
                None => Ok(moved),
            }
        }
    }
}

/// One step along `route` in a parsed YAML tree. A [`PathPart::Named`] step
/// resolves only when one sequence item carries that `name`, matching arc's own
/// refusal on a miss or duplicate
/// (`named_path_part_resolves_only_a_unique_match`).
fn step_yaml<'a>(node: &'a serde_yaml::Value, part: &PathPart) -> Option<&'a serde_yaml::Value> {
    match part {
        PathPart::Key(k) => node.get(k.as_str()),
        PathPart::Index(i) => node.get(*i),
        PathPart::Named(name) => {
            let mut matches = node.as_sequence()?.iter().filter(|item| {
                item.get("name").and_then(serde_yaml::Value::as_str) == Some(name.as_str())
            });
            let first = matches.next()?;
            matches.next().is_none().then_some(first)
        }
    }
}

/// The keys the mapping at `route` holds in `text`, in their order, but for the
/// spec's own keys when `route` is the document's root: the lines of the
/// component the mapping is.
fn mapping_keys(text: &str, route: &[PathPart]) -> Vec<String> {
    let Ok(mut node) = serde_yaml::from_str::<serde_yaml::Value>(text) else {
        return Vec::new();
    };
    for part in route {
        node = step_yaml(&node, part).cloned().unwrap_or_default();
    }
    node.as_mapping()
        .map(|m| {
            m.keys()
                .filter_map(serde_yaml::Value::as_str)
                .filter(|k| !route.is_empty() || !SPEC_KEYS.contains(k))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// `component` spelled as the whole-spec serialiser spells a root component:
/// its discriminator's line, then each option's, with no trailing newline.
fn component_text(component: Component) -> Result<String, ChartTextRefusal> {
    let spec = Spec {
        root: Some(component),
        ..Spec::default()
    };
    serialise_spec(&spec)
        .map(|text| text.trim_end().to_string())
        .map_err(|detail| ChartTextRefusal::Splice { detail })
}

/// The key a colour legend item is written under, the one a refusal names.
const LEGEND_KEY: &str = "legend";

/// The colour legend's item, as it is written after the `- `.
const COLOUR_LEGEND_ITEM: &str = "legend: color";

/// The key [`item_indent`] adds to an item to see where arcform puts it.
const INDENT_PROBE_KEY: &str = "indent_probe";

/// The leading spaces the items of the block list at `list` are written with,
/// where `last` is the index of the list's last item.
///
/// arcform indents a key it adds to a mapping like that mapping's other keys,
/// and for an item written `- mark: dot` those keys sit two columns past the
/// item's own `- `. So a probe key is added to the last item, the line it lands
/// on is read, and the probe is thrown away with the text it was added to.
/// arcform's own reader of this, `sequence_item_indent`, is not exported.
fn item_indent(text: &str, list: &[PathPart], last: usize) -> Result<String, ChartTextRefusal> {
    let mut item = list.to_vec();
    item.push(PathPart::from(last));
    let probed = apply_yaml_edits(
        text,
        &[SpecEdit::Add {
            path: item,
            key: INDENT_PROBE_KEY.to_string(),
            value: "0".to_string(),
        }],
    )
    .map_err(|e| ChartTextRefusal::Splice {
        detail: e.to_string(),
    })?;
    probed
        .lines()
        .find(|line| line.trim_start().starts_with(INDENT_PROBE_KEY))
        .and_then(|line| {
            let keys = line.len() - line.trim_start().len();
            keys.checked_sub(2).map(|items| " ".repeat(items))
        })
        .ok_or_else(|| ChartTextRefusal::Splice {
            detail: "the plot's items are not written as a block list of mappings".to_string(),
        })
}

/// The splice that writes `key: spelled` into the mapping at `route`: the
/// value replaced when the mapping carries the key, and one line added after
/// its last entry when it does not.
fn set_key(text: &str, route: Vec<PathPart>, key: &str, spelled: String) -> SpecEdit {
    match current_value(text, &route, key) {
        Some(current) => {
            let mut path = route;
            path.push(PathPart::from(key));
            // A bare `key:` has an empty value span right after the colon, and
            // the replacement has to bring its own separating space.
            let value = if current.is_null() {
                format!(" {spelled}")
            } else {
                spelled
            };
            SpecEdit::Replace { path, value }
        }
        None => SpecEdit::Add {
            path: route,
            key: key.to_string(),
            value: spelled,
        },
    }
}

/// `value` spelled as YAML on one line.
///
/// A scalar is spelled the way the whole-spec serialiser spells it. An array of
/// scalars is spelled in flow style, `[0, 100]`, with each string
/// double-quoted, `["#005389", "#f4f3f2"]`: the serialiser's block style spans
/// a line to an item, which is what a line-for-line splice cannot place. An
/// array that holds a mapping, a nested array or any other non-scalar value is
/// refused, because its flow spelling is not one the reader checks.
fn one_line(key: &str, value: &SpecValue) -> Result<String, ChartTextRefusal> {
    let not_one_line = || ChartTextRefusal::ValueNotOneLine {
        key: key.to_string(),
    };
    if let SpecValue::Array(items) = value {
        let spelled = items
            .iter()
            .map(|item| flow_scalar(item).ok_or_else(not_one_line))
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(format!("[{}]", spelled.join(", ")));
    }
    // A block mapping after `y: ` would not parse, so a summary is written in
    // braces, as Mosaic's own examples write one.
    if let SpecValue::Aggregate { func, column } = value {
        let of = match column {
            Some(name) => serialise_value(&SpecValue::String(name.clone()))
                .ok()
                .and_then(|s| s.strip_suffix('\n').map(str::to_string))
                .filter(|s| {
                    !s.contains('\n')
                        && (!s.contains([',', '{', '}', '[', ']']) || s.starts_with(['"', '\'']))
                })
                .or_else(|| flow_scalar(&SpecValue::String(name.clone())))
                .ok_or_else(not_one_line)?,
            None => String::new(),
        };
        return Ok(match of.as_str() {
            "" => format!("{{ {}: }}", func.wire_name()),
            of => format!("{{ {}: {of} }}", func.wire_name()),
        });
    }
    // A sort is a mapping too, and is written in braces for the same reason.
    if let SpecValue::Sort {
        channel,
        by,
        descending,
        limit,
    } = value
    {
        let sign = if *descending { "-" } else { "" };
        let limit = limit.map_or_else(String::new, |n| format!(", limit: {n}"));
        return Ok(format!("{{ {channel}: {sign}{by}{limit} }}"));
    }
    // A computed channel (such as `{ sql: '"category"."name"', label: "category.name" }`
    // or `{ avg: { sql: ... } }`) is written as a single-line flow mapping so
    // the line-by-line splice keeps valid YAML.
    if let SpecValue::Transform(computed) = value {
        return flow_value(&computed.written).ok_or_else(not_one_line);
    }
    let spelled = serialise_value(value).map_err(|_| not_one_line())?;
    match spelled.strip_suffix('\n') {
        Some(line) if !line.contains('\n') => Ok(line.to_string()),
        _ => Err(not_one_line()),
    }
}

/// Format a [`SpecValue`] (including nested mappings and arrays) as a single-line
/// YAML flow expression, or `None` when it cannot be represented on one line.
fn flow_value(item: &SpecValue) -> Option<String> {
    match item {
        SpecValue::Object(map) => {
            let mut entries = Vec::with_capacity(map.len());
            for (k, v) in map {
                let key = if !k.is_empty()
                    && k.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                {
                    k.clone()
                } else {
                    serde_json::to_string(k).ok()?
                };
                let val = flow_value(v)?;
                entries.push(format!("{key}: {val}"));
            }
            Some(format!("{{ {} }}", entries.join(", ")))
        }
        SpecValue::Array(items) => {
            let spelled = items.iter().map(flow_value).collect::<Option<Vec<_>>>()?;
            Some(format!("[{}]", spelled.join(", ")))
        }
        SpecValue::Transform(computed) => flow_value(&computed.written),
        other => flow_scalar(other),
    }
}

/// One item of a flow-style array, or `None` when the item is not a scalar.
///
/// A string is written double-quoted with JSON's escapes, which YAML reads the
/// same way, so a hex colour keeps the `#` that would otherwise start a
/// comment. The other scalars are spelled as the whole-spec serialiser spells
/// them.
fn flow_scalar(item: &SpecValue) -> Option<String> {
    match item {
        SpecValue::String(s) => serde_json::to_string(s).ok(),
        SpecValue::Null | SpecValue::Bool(_) | SpecValue::Integer(_) | SpecValue::Float(_) => {
            let spelled = serialise_value(item).ok()?;
            let line = spelled.strip_suffix('\n')?;
            (!line.contains('\n')).then(|| line.to_string())
        }
        _ => None,
    }
}

/// The rewrite of the kind an interactor is written with, or `None` where it
/// stays.
fn kind_in_place(item: &[PathPart], from: InteractorKind, to: InteractorKind) -> Option<SpecEdit> {
    let mut path = item.to_vec();
    path.push(PathPart::from("select"));
    (from != to).then(|| SpecEdit::RewriteFragment {
        path,
        from: from.wire_name().to_string(),
        to: to.wire_name().to_string(),
    })
}

/// A pan or zoom written again on one line as `turned`, for one whose keys
/// cannot be told apart from the text around them. A comment in it is lost.
fn turned_whole(
    text: &str,
    item: &[PathPart],
    turned: &Interactor,
) -> Result<SpecEdit, ChartTextRefusal> {
    let not_written = || ChartTextRefusal::ValueNotOneLine {
        key: "select".to_string(),
    };
    let mut held: serde_yaml::Value = serde_yaml::from_str(text).map_err(|_| not_written())?;
    for part in item {
        held = step_yaml(&held, part).ok_or_else(not_written)?.clone();
    }
    let mut written = serde_json::Map::new();
    for (key, value) in held.as_mapping().ok_or_else(not_written)? {
        let key = key.as_str().ok_or_else(not_written)?;
        let other = Interactor::AXIS_OPTIONS
            .iter()
            .find_map(|(x, y)| (key == *x).then_some(*y).or((key == *y).then_some(*x)));
        let mut value = serde_json::to_value(value).map_err(|_| not_written())?;
        if key == "select" {
            value = turned.kind.wire_name().into();
        } else if let (true, Some(ValueOrParamRef::Value(channels))) =
            (key == "channels", turned.options.get(key))
        {
            let spelled = serialise_value(channels).map_err(|_| not_written())?;
            value = serde_yaml::from_str(&spelled).map_err(|_| not_written())?;
        }
        written.insert(other.unwrap_or(key).to_string(), value);
    }
    Ok(SpecEdit::Replace {
        path: item.to_vec(),
        value: serde_json::Value::Object(written).to_string(),
    })
}

/// The edits that give a pan or zoom's options on each axis to the other: the
/// key renamed where it holds one of a pair, and the two values changed over
/// where it holds both, so a comment beside either stays.
fn turned_axis_options(text: &str, item: &[PathPart], interactor: &Interactor) -> Vec<SpecEdit> {
    if !interactor.kind.pans() {
        return Vec::new();
    }
    let route = item.to_vec();
    let held = |key: &str| {
        current_value(text, &route, key).map(|value| match value {
            // A param is written bare, as `$range`.
            serde_yaml::Value::String(s) if s.starts_with('$') => s,
            serde_yaml::Value::String(s) => serde_json::Value::String(s).to_string(),
            other => serde_yaml::to_string(&other)
                .unwrap_or_default()
                .trim_end()
                .to_string(),
        })
    };
    // A selection is sought with its key, since `x:` or `y:` alone also ends
    // another key such as `empty:`.
    let rename = |from: &str, to: &str, value: &str| {
        let value = if value.starts_with('$') {
            format!(" {value}")
        } else {
            String::new()
        };
        SpecEdit::RewriteFragment {
            path: route.clone(),
            from: format!("{from}:{value}"),
            to: format!("{to}:{value}"),
        }
    };
    Interactor::AXIS_OPTIONS
        .iter()
        .flat_map(|(x, y)| match (held(x), held(y)) {
            (Some(on_x), Some(on_y)) => vec![
                set_key(text, route.clone(), x, on_y),
                set_key(text, route.clone(), y, on_x),
            ],
            (Some(on_x), None) => vec![rename(x, y, &on_x)],
            (None, Some(on_y)) => vec![rename(y, x, &on_y)],
            (None, None) => Vec::new(),
        })
        .collect()
}

/// The rewrites that change each of `interactor`'s named channels for the one
/// at its place in `turned`, inside the quotes and list it is written in.
fn channels_in_place(
    item: &[PathPart],
    interactor: &Interactor,
    turned: &SpecValue,
) -> Vec<SpecEdit> {
    let rewrite = |at: Option<usize>, from: &SpecValue, to: &SpecValue| {
        let (SpecValue::String(from), SpecValue::String(to)) = (from, to) else {
            return None;
        };
        let mut path = item.to_vec();
        path.push(PathPart::from("channels"));
        path.extend(at.map(PathPart::from));
        (from != to).then(|| SpecEdit::RewriteFragment {
            path,
            from: from.clone(),
            to: to.clone(),
        })
    };
    match (interactor.options.get("channels"), turned) {
        (Some(ValueOrParamRef::Value(SpecValue::Array(from))), SpecValue::Array(to)) => from
            .iter()
            .zip(to)
            .enumerate()
            .filter_map(|(at, (from, to))| rewrite(Some(at), from, to))
            .collect(),
        (Some(ValueOrParamRef::Value(from)), to) => rewrite(None, from, to).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// The value `key` holds in the mapping at `route`, read from the text itself
/// rather than from the parsed spec — the spec fills a plot's unset keys from
/// `plotDefaults:`, and whether the line exists is a fact about the text.
fn current_value(text: &str, route: &[PathPart], key: &str) -> Option<serde_yaml::Value> {
    let mut node: serde_yaml::Value = serde_yaml::from_str(text).ok()?;
    for part in route {
        node = step_yaml(&node, part)?.clone();
    }
    node.get(key).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_spec::analysis::ComponentPath;

    /// A plot with its colour legend under it, in a `vconcat`.
    const BELOW: &str = "\
data:
  t: SELECT 1 AS a, 2 AS b
vconcat:
  - plot:
      - mark: dot   # the points
        data: { from: t }
        x: a
        fill: b
    name: scatter
  - legend: color
    for: scatter
";

    /// **A move to below, asked of a plot whose legend is already below, is
    /// answered with the text it was given, byte for byte.** [`write_chart_edit`]
    /// answers that move at its equal-spec return, before it calls
    /// [`place_colour_legend`], so this arm is read here by calling the
    /// function itself.
    #[test]
    fn the_already_below_arm_returns_the_text_it_was_given() {
        let parsed = parse_spec(BELOW, Format::Yaml).expect("parses").spec;
        let plot = "root/vconcat[0]";
        let edit = ChartEdit::PlaceColourLegend {
            plot: ComponentPath(plot.to_string()),
            at: LegendPlacement::Below,
        };
        let route: Vec<PathPart> = plot_route(&parsed, plot)
            .expect("the fixture holds the plot")
            .into_iter()
            .flat_map(|(concat, index)| [PathPart::from(concat), PathPart::from(index)])
            .collect();

        let written = place_colour_legend(
            BELOW,
            &parsed,
            &parsed,
            &edit,
            route,
            LegendPlacement::Below,
        )
        .expect("the arm answers");

        assert_eq!(written, BELOW);
    }

    #[test]
    fn named_path_part_resolves_only_a_unique_match() {
        let doc: serde_yaml::Value = serde_yaml::from_str(
            "steps:\n  - name: load\n    value: 1\n  - name: dup\n    value: 2\n  - name: dup\n    value: 3\n",
        )
        .expect("parses");
        let steps = step_yaml(&doc, &PathPart::from("steps")).expect("steps sequence");
        let load = step_yaml(steps, &PathPart::Named("load".to_string())).expect("unique match");
        assert_eq!(
            load.get("value").and_then(serde_yaml::Value::as_i64),
            Some(1)
        );
        assert!(step_yaml(steps, &PathPart::Named("missing".to_string())).is_none());
        assert!(step_yaml(steps, &PathPart::Named("dup".to_string())).is_none());
    }

    #[test]
    fn moving_below_legend_from_titled_vconcat_keeps_the_concat_and_its_title() {
        let titled_below = format!("title: Panel heading\n{BELOW}");
        let edit = ChartEdit::PlaceColourLegend {
            plot: ComponentPath("root/vconcat[0]".to_string()),
            at: LegendPlacement::Right,
        };
        let written = write_chart_edit(&titled_below, &edit)
            .expect("moving legend to right on a titled vconcat succeeds");
        assert!(written.contains("title: Panel heading"), "{written}");
        assert!(written.contains("vconcat:"), "{written}");
        let reparsed = parse_spec(&written, Format::Yaml).expect("reparses").spec;
        assert!(
            concat_has_title(&reparsed, "root"),
            "titled vconcat keeps its title after moving its legend"
        );
    }
}
