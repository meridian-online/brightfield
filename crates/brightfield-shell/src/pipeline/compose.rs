//! Dashboard composition from executed mark batches, scale resolution, and axis checks.

use std::collections::HashSet;

use arrow::record_batch::RecordBatch;
use brightfield_conformance::{CheckRule, Diagnostic, LoadDiagnostics};
use brightfield_engine::error::EngineError;
use brightfield_engine::facts::MarkFacts;
use brightfield_engine::{assemble_batches, Session};
use brightfield_render::axis::{
    axis_kind, axis_scale_word, tick_count_applies, tick_format_applies, tick_format_crosses_axis,
    AxisKind, PlotAxes,
};
use brightfield_render::channel::{Channel, ChannelMap};
use brightfield_render::facet::{missing_split_column, FacetGrid, MeasuredFacets};
use brightfield_render::ink::ChartInk;
use brightfield_render::inset::{resolve_insets_for_marks, DEFAULT_SCALE_INSET};
use brightfield_render::layout::{margin_floors_fit, ChartLayout, Margins};
use brightfield_render::mark::{
    default_renderers_scaled, feeds_colour_ramp, find_renderer, zero_baseline_channel_for,
    HighlightState, MarkRenderer,
};
use brightfield_render::past_ends::{
    mark_counts_rows_past, render_rows_past, rows_past_band_margins, x_count_baseline, PastEnds,
};
use brightfield_render::sample_notice::{sample_band_margins, SampleFact};
use brightfield_render::sample_policy;
use brightfield_render::scale::{
    is_harbour_palette, is_own_diverging_range, written_domain_applies, written_ends_apply,
    ColourOverride, ColourScale, Scale, ScaleSet, SequentialScheme,
};
use brightfield_render::scene::{
    at_axis_ends, axes_of_numbers, axis_ends_apply, axis_keys_apply, colour_categories_apply,
    colour_log_quantile_applies, colour_override_applies, colour_reverse_applies, complete_ramps,
    compose_dashboard, draw_plot_with_counting, layer_has_rows_to_draw,
    plot_axis_parts_with_rows_past, resolve_pinned_scales_and_rows_past, small_charts,
    unrestorable_under_sampling, why_drew_nothing, AxisParts, ChartData, DrawnPlot, PlotOptions,
    RampExtent, UnsampledDomains,
};
use brightfield_render::{grow_margins_at, resolve_titles};
use brightfield_spec::analysis::{
    build_brushable_bindings, build_pan_zoom_bindings, computed_axis_column, rows_page,
    ChannelField, ComponentPath,
};
use brightfield_spec::ast::{Mark, MarkData, PlotNode, SpecValue};
use brightfield_spec::edit::{colour_legend_placement, LegendPlacement};
use brightfield_spec::layout::{
    chart_label, collect_plot_nodes, data_domains_in, grid_switch, literal_attribute,
    param_held_axis_warnings, param_held_colour_warnings, placed_concat_titles_with,
    placed_plots_with, read_axes_settings, read_domains_in, read_facet_settings,
    resolve_axis_ends_in, resolve_axis_reverse_in, resolve_colour_range, resolve_colour_reverse,
    resolve_colour_scheme_name, resolve_fixed_domains, resolve_plot_insets,
    resolve_plot_stack_offset, resolve_projection_insets, AxesSettings, AxisEnds, AxisFormat,
    AxisReverse, AxisSide, AxisTicks, DomainReading, DomainReadings, FrameEdge, PlotAxis, Rect,
    StackOffset, TickCounts, TickFormats, PLOT_TITLE_BAND,
};
use brightfield_spec::vocab::{LegendChannel, MarkKind};
use brightfield_spec::{ParseWarning, Spec};
use brightfield_sql::emit::{collect_marks_with_paths, plan_for_mark, plan_returns_rows};
use brightfield_sql::ir::SampleRate;
use brightfield_sql::{collect_marks, collect_plot_groups, plot_of_each_mark};
use vello::Scene;

use super::density_notes::density_notes;
use super::frame_shape::FrameShape;
use super::handles::{computed_labels, hover_layer, shape_layer, PlotHandle};
use super::highlight::{mark_highlight, plot_highlight_style};
use super::live::{PlotPins, PlotPlacement, ViewExtents};
use super::ramp_notes::inert_ramp_settings;
use super::scale_notes::{inert_facet_settings, inert_frame_settings, inert_scale_settings};
use super::tips::{answers_for_itself, idle_readouts, TipLayer, TipPlot};
use super::{
    interval_controls, param_controls, unkeyed_outline_fault, AxisBound, ComposeTimings, Composed,
    GestureBinding, MarkFault, PanZoomBinding, TileTiming,
};
use crate::design::Mode;
use crate::pick::{DrawnMark, Pick};

/// How an Arrow column type writes its brushed interval bounds.
pub(super) fn axis_bound_from_type(dt: &arrow::datatypes::DataType) -> AxisBound {
    use arrow::datatypes::DataType;
    match dt {
        DataType::Date32 | DataType::Date64 => AxisBound::Time { zoned: false },
        DataType::Timestamp(_, zone) => AxisBound::Time {
            zoned: zone.is_some(),
        },
        _ => AxisBound::Number,
    }
}

/// The item index `i` of `{plot_path}/plot[{i}]/...`, matching the order
/// `brightfield_spec::analysis::interactor_channels` walks a plot's items.
fn plot_item_index(plot_path: &str, child_path: &str) -> Option<usize> {
    let rest = child_path.strip_prefix(plot_path)?.strip_prefix("/plot[")?;
    let end = rest.find(']')?;
    rest[..end].parse().ok()
}

/// Sort key placing marks before `at` nearest-first, then marks from `at`
/// onward nearest-first, and unparsed indices last.
fn interactor_mark_order(at: Option<usize>, mark: Option<usize>) -> (u8, usize) {
    match (at, mark) {
        (Some(at), Some(m)) if m < at => (0, at - m),
        (Some(at), Some(m)) => (1, m - at),
        (_, Some(m)) => (2, m),
        (_, None) => (3, 0),
    }
}

/// **Whether `spec` is a page of rows alone** ([`rows_page`]): the dashboard
/// written for a table with no column to chart
/// ([`crate::dashboard::Dashboard::to_spec`]). It composes as a blank page. A
/// page that does lay out a plot and draws none of its marks is a failure, and
/// says so.
pub(crate) fn page_has_no_charts(spec: &Spec) -> bool {
    rows_page(spec).is_some()
}

/// **The rate a session will run at when nobody named one.**
///
/// This is the driver the sampling mechanism shipped without. `--force-sample`
/// is a switch someone has to already know to reach for.
///
/// Answered from [`brightfield_engine::Session::drawn_primitive_estimate`] —
/// counted before any mark is executed — and decided by
/// [`sample_policy::sample_exponent`], which owns the ceiling and the choice of
/// modulus.
///
/// `None` for a spec that draws complete, and `None` when the estimate cannot
/// be taken: a session that cannot count its own rows has no basis to sample,
/// and drawing complete is what this driver replaced.
pub(super) fn automatic_sample(session: &Session) -> Option<SampleRate> {
    let estimate = match session.drawn_primitive_estimate() {
        Ok(n) => n,
        Err(e) => {
            eprintln!("warning: cannot estimate drawn primitives, drawing complete: {e}");
            return None;
        }
    };
    let exponent = sample_policy::sample_exponent(estimate)?;
    let rate = SampleRate::from_exponent(exponent);
    if rate.is_none() {
        eprintln!(
            "warning: {estimate} drawn primitives needs a 1-in-2^{exponent} sample, which is \
             past the largest representable rate — drawing complete"
        );
    }
    rate
}

/// The rate to run at: the caller's if they named one, otherwise
/// [`automatic_sample`]'s.
///
/// An explicit `--force-sample` outranks the policy in both directions — it is
/// how one spec is rendered complete and sampled over the same rows for
/// comparison, and a policy that overrode it would take that away.
pub(super) fn resolved_sample(
    session: &Session,
    explicit: Option<SampleRate>,
) -> Option<SampleRate> {
    match explicit {
        Some(rate) => Some(rate),
        None => automatic_sample(session),
    }
}

/// The unsampled facts for every mark, or `None` per mark when the session is
/// not sampling.
///
/// No query at all for a mark the rate did not reach, which is what keeps an
/// unsampled chart's query count byte-unchanged by this feature's existence.
pub(super) fn unsampled_facts(session: &mut Session, marks: usize) -> Vec<Option<MarkFacts>> {
    (0..marks)
        .map(|i| match session.unsampled_mark_facts(i) {
            None => None,
            Some(Ok(f)) => Some(f),
            Some(Err(e)) => {
                // A failed facts query must not take the picture down with it:
                // the chart still draws, it just cannot say what it is a
                // sample of, and says so by not claiming.
                eprintln!("warning: unsampled facts for mark {i}: {e}");
                None
            }
        })
        .collect()
}

/// Which marks still summarise rows their plot's frame excludes, by flat mark
/// index.
///
/// Read off [`brightfield_engine::Session::declined_navigation`] — the ONE
/// detection, resolved against the very plan the emitter ran — and gathered
/// here beside [`unsampled_facts`] for the same reason that one is: the live
/// re-present after a gesture takes this path too, so a fact gathered only on
/// the first paint would be silently dropped by the first drag.
///
/// Costs nothing on an unnavigated dashboard: `declined_navigation` returns
/// empty for any plot with no extent in force, without planning a thing.
pub(super) fn marks_beyond_frame(session: &Session, spec: &Spec, marks: usize) -> Vec<bool> {
    let mut out = vec![false; marks];
    for group in collect_plot_groups(spec) {
        for declined in session.declined_navigation(&group.plot_path) {
            if let Some(slot) = out.get_mut(declined.index) {
                *slot = true;
            }
        }
    }
    out
}

pub(super) fn active_marks_for_placements(
    spec: &Spec,
    placements: &[PlotPlacement],
) -> HashSet<usize> {
    let groups = collect_plot_groups(spec);
    let plot_nodes = collect_plot_nodes(spec);
    let mut active = HashSet::new();
    for (pi, (path, _)) in plot_nodes.iter().enumerate() {
        if placements.get(pi).copied() == Some(PlotPlacement::Skip) {
            continue;
        }
        if let Some(group) = groups.iter().find(|g| g.plot_path == *path) {
            active.extend(group.mark_indices.iter().copied());
        }
    }
    active
}

fn skipped_plot_handle(
    plot_path: &str,
    mark_indices: &[usize],
    kinds: &[MarkKind],
    channel_maps: &[ChannelMap],
    ink: ChartInk,
) -> PlotHandle {
    let plot_marks: Vec<MarkKind> = mark_indices.iter().map(|&mi| kinds[mi]).collect();
    let x_column = mark_indices
        .iter()
        .find_map(|&mi| channel_maps.get(mi).and_then(|c| c.get(Channel::X)))
        .map(str::to_string);
    let y_column = mark_indices
        .iter()
        .find_map(|&mi| channel_maps.get(mi).and_then(|c| c.get(Channel::Y)))
        .map(str::to_string);
    PlotHandle {
        path: plot_path.to_string(),
        rect: Rect::new(-1.0, -1.0, 0.0, 0.0),
        scales: ScaleSet::in_ink(ink),
        layout: ChartLayout::new(0.0, 0.0),
        marks: plot_marks,
        gestures: Vec::new(),
        pan_zoom: Vec::new(),
        committed_rect: None,
        x_column,
        y_column,
        group_column: None,
        stack_offset: StackOffset::default(),
        sample: None,
        rows_past: PastEnds::default(),
        hover: None,
        undrawn_splits: Vec::new(),
        tips: Vec::new(),
        navigated_empty: false,
        fill_column: None,
        column_labels: Vec::new(),
        legend_declared: false,
        legend_label: brightfield_spec::layout::AxisTitle::Derive,
        legend_below: None,
        legend_right: None,
        legends: crate::legend::PlotLegends::default(),
        axes: PlotAxes::default(),
        title_box: None,
        y_tick_label_boxes: Vec::new(),
        bar_label_boxes: Vec::new(),
        shapes: None,
    }
}

/// Count distinct non-null categories on `Channel::Y` when the plot's y-axis
/// is a categorical band axis; returns `0` for continuous or absent y-axes.
fn band_y_category_count(chart_data: &[ChartData<'_>]) -> usize {
    let pairs: Vec<(&arrow::record_batch::RecordBatch, &ChannelMap)> = chart_data
        .iter()
        .map(|d| (d.batch, d.channel_map))
        .collect();
    if brightfield_render::scale::positional_axis_class(&pairs, Channel::Y)
        != Some(brightfield_render::scale::AxisClass::Band)
    {
        return 0;
    }
    let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for (batch, map) in pairs {
        let Some(col) = map.get(Channel::Y) else {
            continue;
        };
        if let Some(vals) = super::handles::text_column(batch, col) {
            for v in vals.into_iter().flatten() {
                seen.insert(v);
            }
        }
    }
    seen.len()
}

/// Read-only inputs shared by one-shot and live dashboard composition.
pub(super) struct ComposeInputs<'a> {
    pub(super) facts: &'a [Option<MarkFacts>],
    pub(super) extents: &'a ViewExtents,
    pub(super) beyond_frame: &'a [bool],
    pub(super) viewport: Rect,
    pub(super) mode: Mode,
    /// The live session, for a mark's column types when its query drew no
    /// rows to infer them from (`None` when a caller has no session).
    pub(super) session: Option<&'a Session>,
    pub(super) plot_placements: Option<&'a [PlotPlacement]>,
    pub(super) mark_query_ms: &'a [f64],
    /// The pictures read so far, for the `image` marks.
    pub(super) pictures: std::sync::Arc<brightfield_render::mark::Pictures>,
    /// From [`rows_without_selection`]: what a mark in a plot its selection
    /// emptied draws without that selection. The plot takes its scales, its
    /// margins and its legend from these rows and draws none of them.
    pub(super) unselected: &'a [Option<Unselected>],
}

/// What a mark in a plot its selection emptied draws without that selection.
#[derive(Clone)]
pub(super) struct Unselected {
    rows: RecordBatch,
    /// What `rows` is a sample of, when the session samples the mark.
    facts: Option<MarkFacts>,
}

/// Whether `batches`, the answer to the query of a mark of `kind`, describe no
/// source rows. A fitted line answers one row whatever it is fitted to, and
/// over no rows the extents in it are null
/// (the fitted line in
/// `a_brush_that_holds_no_rows_leaves_every_kind_of_chart_its_frame`). So does
/// a mark placed by aggregates alone, whose place is then null.
fn describes_no_rows(kind: MarkKind, batches: &[RecordBatch]) -> bool {
    let fitted = matches!(kind, MarkKind::RegressionX | MarkKind::RegressionY);
    let unplaced = |batch: &RecordBatch| {
        batch.num_rows() == 1
            && ["x", "x1", "x2", "y", "y1", "y2"].iter().any(|axis| {
                batch
                    .column_by_name(&brightfield_spec::transform::computed_column(axis))
                    .is_some_and(|at| at.null_count() == 1)
            })
    };
    batches.iter().all(|batch| {
        batch.num_rows() == 0
            || unplaced(batch)
            || fitted
                && batch
                    .column_by_name("x_min")
                    .is_some_and(|least| least.null_count() == least.len())
    })
}

/// Whether `mark` is a decorative backdrop or literal annotation (countries
/// map backdrop, `hexgrid` mesh, `frame` border, a globe's outline and lines,
/// or inline-row mark carried on `data: [...]`) that keeps returning rows even
/// when every source-backed data mark on the same plot has been emptied by a
/// selection or navigation viewport.
fn is_frame_backdrop(mark: &Mark) -> bool {
    super::is_countries_backdrop(mark)
        || matches!(
            mark.kind,
            MarkKind::Hexgrid
                | MarkKind::Frame
                | MarkKind::AxisX
                | MarkKind::AxisY
                | MarkKind::AxisFx
                | MarkKind::AxisFy
                | MarkKind::GridX
                | MarkKind::GridY
                | MarkKind::GridFx
                | MarkKind::GridFy
                | MarkKind::Sphere
                | MarkKind::Graticule
        )
        || matches!(mark.data, Some(MarkData::Inline(_)))
}

/// For each mark, what it draws without its selection, where that selection is
/// what left its plot's data marks with no rows. `None` where the plot has
/// rows, is not composed, or its source has no rows either.
///
/// A mark the engine refused draws nothing with or without the selection, and
/// backdrops, `hexgrid`, `frame`, `sphere`, `graticule` and inline-row
/// annotation marks carry no filtered table rows, so none of them keeps a plot
/// from counting as emptied (`a_brush_that_holds_no_rows_leaves_every_kind_of_chart_its_frame`).
///
/// A plot with no rows has no values to place its axes by, so these stand in
/// for them. The query is most often the one the page first drew, which the
/// session still holds.
pub(super) fn rows_without_selection(
    session: &mut Session,
    spec: &Spec,
    results: &[Result<Vec<RecordBatch>, EngineError>],
    plot_placements: Option<&[PlotPlacement]>,
) -> Vec<Option<Unselected>> {
    let marks = collect_marks(spec);
    let mut unselected: Vec<Option<Unselected>> = vec![None; results.len()];
    for (plot, group) in collect_plot_groups(spec).iter().enumerate() {
        if plot_placements.and_then(|p| p.get(plot)) == Some(&PlotPlacement::Skip) {
            continue;
        }
        let answered: Vec<(usize, &Vec<RecordBatch>)> = group
            .mark_indices
            .iter()
            .filter(|&&mi| !is_frame_backdrop(marks[mi]))
            .filter_map(|&mi| Some((mi, results.get(mi)?.as_ref().ok()?)))
            .collect();
        if !answered
            .iter()
            .all(|&(mi, batches)| describes_no_rows(marks[mi].kind, batches))
        {
            continue;
        }
        for (mi, _) in answered {
            let batches = match session.execute_mark_unselected(mi) {
                None => continue,
                Some(Ok(batches)) => batches,
                Some(Err(e)) => {
                    eprintln!("warning: rows of mark {mi} without its selection: {e}");
                    continue;
                }
            };
            if describes_no_rows(marks[mi].kind, &batches) {
                continue;
            }
            let Ok(Some(rows)) = assemble_batches(batches) else {
                continue;
            };
            let facts = match session.unselected_mark_facts(mi) {
                None => None,
                Some(Ok(facts)) => Some(facts),
                Some(Err(e)) => {
                    eprintln!("warning: unsampled facts for mark {mi} without its selection: {e}");
                    None
                }
            };
            unselected[mi] = Some(Unselected { rows, facts });
        }
    }
    unselected
}

/// Build the composited dashboard from a spec and its per-mark execution
/// results. Shared by the one-shot [`super::compose()`] path and the live
/// [`LiveDashboard`](super::LiveDashboard) re-query seam, so a re-composite after an interaction takes
/// the identical layout and scene path as the first paint.
///
/// `pins` is the one piece of state that must survive between compositions:
/// a `Domain: Fixed` axis is pinned to the scales its FIRST composition drew
/// against, so this reads a plot's pin from the store before drawing and
/// captures it back afterwards. A caller with nowhere to keep the store passes
/// a fresh one — a composition that is never repeated cannot observe a pin, so
/// the one-shot path is unaffected by construction.
pub(super) fn compose_from_results(
    spec: &Spec,
    results: Vec<Result<Vec<RecordBatch>, EngineError>>,
    inputs: &ComposeInputs<'_>,
    pins: &mut PlotPins,
    // The plots the last composition drew a legend at the right of, read as
    // this one's first guess and written with its answer; `None` guesses from
    // the file. See `LiveDashboard::right_legends`.
    right_legends: &mut Option<Vec<crate::legend::RightBand>>,
) -> Result<Composed, String> {
    let ComposeInputs {
        facts,
        extents,
        beyond_frame,
        viewport,
        mode,
        session,
        plot_placements,
        mark_query_ms,
        ref pictures,
        unselected,
    } = *inputs;
    // One canvas for the whole composition, resolved once here: every plot's
    // scene and the page they are placed on take the same answer, so a plot
    // cannot end up a different mode from the dashboard behind it.
    let ink = ChartInk::for_mode(mode.is_dark());
    let marks = collect_marks(spec);
    // The plot each mark sits in — the only thing a plot-level attribute needs
    // to reach the mark drawing under it. `projectionType` is that attribute.
    let mark_plots = plot_of_each_mark(spec);
    let mut batches: Vec<Option<RecordBatch>> = Vec::with_capacity(marks.len());
    let mut channel_maps: Vec<ChannelMap> = Vec::with_capacity(marks.len());
    let mut kinds = Vec::with_capacity(marks.len());
    let mut mark_faults: Vec<MarkFault> = Vec::new();
    // What each plot's axis instructions meet once its scales exist: tick formats
    // that sit on an axis of the other kind ([`crossed_tick_formats`]), and axis
    // instructions the axis they meet does not act on
    // ([`inert_axis_instructions`]).
    let mut composed_warnings: Vec<ParseWarning> = Vec::new();
    let mut composed_checks: Vec<Diagnostic> = Vec::new();
    for (i, result) in results.into_iter().enumerate() {
        // Assemble EVERY materialised chunk into the one batch this mark draws,
        // not just the first ~2048-row chunk. A row-per-mark chart wider than one
        // chunk must draw all its rows; taking `bs.into_iter().next()` silently
        // dropped the rest. Assembly failure is a loud, NAMED error, surfaced
        // here rather than masked by drawing a partial batch.
        let batch = match result {
            Ok(bs) => assemble_batches(bs).map_err(|e| format!("mark {i}: {e}"))?,
            Err(e) => {
                // Kept out of the picture, and no longer kept quiet: the fault
                // rides out on the composition so the window can say which
                // mark the engine refused and why. See [`Composed::mark_faults`].
                eprintln!("warning: skipping mark {i}: {e}");
                let own = unkeyed_outline_fault(marks[i], &spec.params, session, &e.to_string());
                mark_faults.push(MarkFault {
                    mark: i,
                    own: own.is_some(),
                    message: own.unwrap_or_else(|| e.to_string()),
                });
                None
            }
        };
        batches.push(batch);
        let drawn = session.map_or(std::borrow::Cow::Borrowed(marks[i]), |session| {
            session.mark_drawn(marks[i])
        });
        let mut channels = ChannelMap::from_mark_in_spec(
            &drawn,
            mark_plots.get(i).copied().flatten(),
            &spec.params,
        );
        if marks[i].kind == brightfield_spec::vocab::MarkKind::Image {
            channels.set_pictures(std::sync::Arc::clone(pictures));
        }
        channel_maps.push(channels);
        kinds.push(marks[i].kind);
    }
    // Whether ANYTHING in this composition actually drew a row — the gate the
    // empty-under-navigation fallback below reads before it keeps a plot
    // placed on nothing. A composition with no real content anywhere (a
    // single-plot spec panned or zoomed past its own data, say) must still
    // fail with "No marks rendered successfully" and let the caller roll the
    // gesture back, exactly as before: `a_settled_gesture_that_drew_nothing_rolls_the_query_store_back`
    // (`tests/navigation_extent.rs`) is a single plot navigated to empty and
    // depends on that failure to know to restore the picture it had. It is
    // only a plot alongside OTHER plots that still drew something for which
    // staying placed, empty, keeps `plots`/`groups` at one index apiece.
    //
    // A generated dashboard, which carries placements, is the exception: its
    // hero is composed alone, its tiles skipped and never queried, and the
    // hero keeps its place on nothing, axes drawn, as it did when tiles drew
    // beside it (`a_navigated_map_with_no_data_beneath_it_stays_placed`).
    //
    // A plot its selection emptied is placed too, on the scales of the rows it
    // would otherwise draw, so it counts as something drawn.
    let any_real_batch = plot_placements.is_some()
        || batches.iter().any(Option::is_some)
        || unselected.iter().any(Option::is_some);

    let concat_title_height = |title: &str, width: f64| {
        let lines = brightfield_render::axis::heading_lines(
            title,
            brightfield_render::axis::plot_title_width(width),
        )
        .lines
        .len();
        PLOT_TITLE_BAND
            + brightfield_render::axis::HEADING_LINE_HEIGHT * (lines.saturating_sub(1) as f64)
    };
    let placed = placed_plots_with(spec, viewport, &concat_title_height);
    let concat_titles = if plot_placements.is_none() {
        placed_concat_titles_with(spec, viewport, &concat_title_height)
    } else {
        Vec::new()
    };
    let groups = collect_plot_groups(spec);
    let plot_nodes = collect_plot_nodes(spec);
    let standalone_legends = brightfield_spec::layout::collect_legend_nodes(spec);
    let brushable = session.map_or_else(
        || build_brushable_bindings(spec),
        Session::brushable_bindings,
    );
    let pan_zoom_all =
        session.map_or_else(|| build_pan_zoom_bindings(spec), Session::pan_zoom_bindings);
    let mark_paths: Vec<String> = collect_marks_with_paths(spec)
        .into_iter()
        .map(|(_, path)| path)
        .collect();

    // **The plots that give up the right of their box to a legend.** A legend
    // at a plot's right stands beside that plot and nowhere else, so the plot
    // is drawn in its box less the band ([`crate::legend::carve_right`]) and
    // the band is recorded on its handle. Whether a plot draws one is known
    // only once its scales exist, so the plots are drawn against what the file
    // says, and drawn again when the scales disagree: a legend item over a plot
    // with nothing on colour draws no legend and gives up no room, and a
    // standalone legend with no `for:` falls to the one plot whose scales call
    // for it. The band is as wide as the legend it holds
    // ([`crate::legend::right_legend_bands`]). For a legend that writes no
    // `width:`, `tickSize:` or side margin, a list of categories takes at
    // least the default block width, a number legend the width of its values,
    // and either widens up to [`crate::legend::MAX_BLOCK_WIDTH`] for a wider
    // title. A legend's own `width:` is its block's width, and a `tickSize:`
    // or a side margin adds to the block. The width is known once the scales
    // are, so the first guess from the file is the default list band and the
    // second pass narrows or widens it to match. Carving
    // changes neither a plot's colour scale nor what the file declares, so the
    // second pass draws what the first one found. The first
    // guess is the last composition's answer when there is one, so a plot the
    // file and the scales disagree about is drawn twice once, not on every
    // re-present; and a number legend's band does not shrink while its column
    // stays the same ([`crate::legend::right_legend_bands`]), so a brush that moves
    // its domain does not move the plot on each update.
    let mini_only = plot_placements.is_some_and(|ps| {
        ps.contains(&PlotPlacement::MiniHero) && !ps.contains(&PlotPlacement::Hero)
    });
    let mut carved: Vec<crate::legend::RightBand> = if mini_only {
        Vec::new()
    } else {
        right_legends.clone().unwrap_or_else(|| {
            placed
                .iter()
                .filter(|p| colour_legend_placement(spec, &p.path) == LegendPlacement::Right)
                .map(|p| crate::legend::RightBand {
                    path: p.path.clone(),
                    name: None,
                    measured: false,
                    width: crate::legend::right_band_width(),
                })
                .collect()
        })
    };
    let mut passes = 0;
    let (placements, plots, per_tile) = loop {
        // How many small charts fit depends on the width this pass gives a plot,
        // so what an earlier pass found is not said.
        composed_warnings.clear();
        composed_checks.clear();
        passes += 1;
        // Own each plot's scene; place them below.
        let mut placements: Vec<(f64, f64, Scene)> = Vec::new();
        let mut plots: Vec<PlotHandle> = Vec::new();
        let mut per_tile: Vec<TileTiming> = Vec::new();
        for (plot_idx, plot) in placed.iter().enumerate() {
            let placement = plot_placements.and_then(|ps| ps.get(plot_idx).copied());
            let Some(group) = groups.iter().find(|g| g.plot_path == plot.path) else {
                continue;
            };
            if placement == Some(PlotPlacement::Skip) {
                plots.push(skipped_plot_handle(
                    &plot.path,
                    &group.mark_indices,
                    &kinds,
                    &channel_maps,
                    ink,
                ));
                per_tile.push(TileTiming {
                    tile_id: plot.path.clone(),
                    query_ms: 0.0,
                    compose_ms: 0.0,
                    total_ms: 0.0,
                });
                continue;
            }
            let is_mini = placement == Some(PlotPlacement::MiniHero);
            let plot_started = std::time::Instant::now();
            let (rect, legend_right) = if is_mini {
                (Rect::new(0.0, 0.0, viewport.width, viewport.height), None)
            } else {
                match carved.iter().find(|band| band.path == plot.path) {
                    Some(carve) => {
                        let (rect, band) = crate::legend::carve_right(plot.rect, carve.width);
                        (rect, Some(band))
                    }
                    None => (plot.rect, None),
                }
            };

            // The extent this plot is navigated to, if any — read from the ONE
            // store the engine also filters on, so the axes and the numbers cannot
            // describe different ranges.
            let plot_extent = extents.get(&plot.path);

            // The renderers this plot draws through: the marks `configured_renderer`
            // names take the plot's `colorScheme`. The name is read from the spec
            // this composition draws, so a plot redrawn after a gesture, or after
            // the param its `colorScheme` names was written, draws in the scheme
            // it names now. A name no renderer draws, and no name, draw the
            // default ramp. Both lookups below read this one registry, the
            // empty-under-navigation fallback included.
            //
            // A plot's `colorScale` and `colorPivot` ride the same route: read from
            // the spec this composition draws, so a param that holds either is read
            // as it stands now, and handed to the dot renderers and the geo
            // renderer beside the scheme. `diverging`, `log` and `quantile` are
            // named here; the dots read all three, and a geo mark reads `log` and
            // `quantile`. Any other name draws the linear ramp, and the parser has
            // said so. The scheme the plot WROTE is kept
            // apart from the one it draws, because a diverging scale with no scheme
            // is the design system's blue-red pair and not the sequential default.
            let plot_node = plot_nodes
                .iter()
                .find(|(p, _)| *p == plot.path)
                .map(|(_, node)| node);
            let written_scheme = plot_node
                .and_then(|node| resolve_colour_scheme_name(node, &spec.params))
                .and_then(SequentialScheme::from_wire);
            let scheme = written_scheme.unwrap_or_default();
            let colour_scale = plot_node.map_or_else(ColourScale::default, |node| {
                ColourScale::of_plot(node, &spec.params)
            });
            let registry = default_renderers_scaled(scheme, colour_scale);

            // Which rows of each mark the plot's highlight leaves lit, held here
            // because `chart_data` borrows them.
            let dimmed = plot_node.and_then(|node| plot_highlight_style(node));
            let highlights: Vec<Option<HighlightState>> = group
                .mark_indices
                .iter()
                .map(|&mi| {
                    let rows = batches.get(mi).and_then(Option::as_ref)?;
                    mark_highlight(marks[mi], rows, dimmed.as_ref())
                })
                .collect();

            // Backs `chart_data` in the empty-under-navigation fallback below —
            // declared here, ahead of `chart_data`, so it outlives the borrows
            // `chart_data` takes of it (Rust drops locals in reverse declaration
            // order, and a `ChartData` is exactly as long-lived as the `&Scene`
            // built from it needs).
            let mut synthetic_batches: Vec<RecordBatch> = Vec::new();
            // Stands in for a layer of `chart_data` whose rows are there to settle
            // the frame, once it is settled.
            let mut frame_only: Vec<Option<RecordBatch>> = Vec::new();
            let mut chart_data: Vec<ChartData<'_>> = Vec::new();
            // Set by the empty-under-navigation fallback below, and there alone,
            // once it has actually populated `chart_data` rather than merely
            // attempted to — see [`PlotHandle::navigated_empty`].
            let mut navigated_empty = false;
            let mut plot_marks: Vec<MarkKind> = Vec::new();
            let mut plot_domains = UnsampledDomains::default();
            // Index for index with `chart_data`: each colour channel a sampled
            // mark names a number column on, with that column's unsampled ends.
            let mut ramp_ends: Vec<Vec<(Channel, Option<RampExtent>)>> = Vec::new();
            let mut measured_facets = MeasuredFacets::default();
            let mut plot_x_column: Option<String> = None;
            let mut plot_y_column: Option<String> = None;
            let mut plot_group_column: Option<String> = None;
            let mut plot_fill_column: Option<String> = None;
            let mut plot_stroke_column: Option<String> = None;
            let mut plot_column_labels: Vec<(String, String)> = Vec::new();
            // The marks this plot DREW, in draw order — the candidates a hover can
            // read. A mark the engine refused is not on screen, so a pointer
            // cannot be resting on it, and offering it here would hand a reader a
            // row from a layer they cannot see.
            let mut drawn: Vec<usize> = Vec::new();
            for (place, &mi) in group.mark_indices.iter().enumerate() {
                let without_selection = unselected.get(mi).and_then(Option::as_ref);
                let Some(batch) = without_selection
                    .map(|unselected| &unselected.rows)
                    .or_else(|| batches.get(mi).and_then(Option::as_ref))
                else {
                    continue;
                };
                // The frame's domains are those of the rows it is settled by;
                // the notice counts the rows the selection holds.
                let selected_facts = facts.get(mi).and_then(Option::as_ref);
                let mark_facts = without_selection
                    .map_or(selected_facts, |unselected| unselected.facts.as_ref());
                let renderer: &dyn MarkRenderer = match find_renderer(&registry, kinds[mi]) {
                    Some(r) => r,
                    None => {
                        eprintln!("warning: no renderer for mark {mi} — skipping");
                        continue;
                    }
                };
                plot_marks.push(kinds[mi]);
                drawn.push(mi);
                // An opacity option is no channel of the map, so the name a
                // legend over a calculated one prints is read from the file.
                let opacity_labels = ["opacity", "fillOpacity", "strokeOpacity"]
                    .into_iter()
                    .filter_map(|option| {
                        brightfield_spec::transform::channel_output(marks[mi], option)
                    })
                    .filter(|output| output.column != output.label)
                    .map(|output| (output.column, output.label));
                for labelled in computed_labels(&channel_maps[mi])
                    .into_iter()
                    .chain(opacity_labels)
                {
                    if !plot_column_labels
                        .iter()
                        .any(|(column, _)| *column == labelled.0)
                    {
                        plot_column_labels.push(labelled);
                    }
                }
                if plot_x_column.is_none() {
                    plot_x_column = channel_maps[mi].get(Channel::X).map(str::to_string);
                }
                if plot_y_column.is_none() {
                    plot_y_column = channel_maps[mi].get(Channel::Y).map(str::to_string);
                }
                if plot_group_column.is_none() {
                    plot_group_column = channel_maps[mi].stacked_group().map(str::to_string);
                }
                if plot_fill_column.is_none() {
                    plot_fill_column = channel_maps[mi].get(Channel::Fill).map(str::to_string);
                }
                if plot_stroke_column.is_none() {
                    plot_stroke_column = channel_maps[mi].get(Channel::Stroke).map(str::to_string);
                }
                // A mark is sampled exactly when the session produced unsampled
                // facts for it; `drawn` is what actually arrived, `of` is what the
                // same query returns without the clause.
                let sample = selected_facts.map(|f| SampleFact {
                    drawn: if without_selection.is_some() {
                        0
                    } else {
                        batch.num_rows() as u64
                    },
                    of: f.rows,
                });
                let at = ramp_ends.len();
                ramp_ends.push(Vec::new());
                if let Some(f) = mark_facts {
                    // Unioned across the plot's marks for the reason the categories
                    // below are, and it bites harder here: the colour channel has a
                    // containment test that refuses a domain it cannot trust, and
                    // the positional one has none, so one mark's extent installed
                    // over the plot clips its siblings out of the frame entirely.
                    for (channel, measured) in [(Channel::X, f.x_domain), (Channel::Y, f.y_domain)]
                    {
                        if let Some(measured) = measured {
                            plot_domains.merge_extent(channel, measured);
                        }
                    }
                    // Keyed by the channel's Mosaic wire name on the way out of the
                    // engine, which owns no view vocabulary. Unioned across the
                    // plot's marks, because the scale this is checked against is: a
                    // plot draws one scale per channel and its drawn domain is the
                    // union of what its marks drew, so the measured set has to be
                    // the union of what its marks measured or the comparison is
                    // between two differently-assembled lists.
                    for (wire, cats) in &f.categories {
                        let Some(channel) = Channel::from_wire(wire) else {
                            continue;
                        };
                        plot_domains.merge_categories(channel, cats);
                    }
                    for (side, values) in &f.facet_values {
                        let held = match side.as_str() {
                            "fx" => &mut measured_facets.fx,
                            _ => &mut measured_facets.fy,
                        };
                        held.push(values.clone());
                    }
                    // The band channels' unsampled ORDER, keyed and unioned the
                    // same way, and kept apart from the sets above because it is a
                    // different quantity: a band scale reads the order, a colour
                    // scale reads only the membership.
                    for (wire, cats) in &f.band_categories {
                        let Some(channel) = Channel::from_wire(wire) else {
                            continue;
                        };
                        plot_domains.merge_band_categories(channel, cats);
                    }
                    // Each number column this mark puts on a colour ramp, with
                    // its unsampled ends when they were measured. A text or
                    // boolean column feeds no ramp, whatever ramp a sibling put
                    // on the channel.
                    ramp_ends[at] = renderer
                        .ramp_channels_for_map(&channel_maps[mi])
                        .iter()
                        .copied()
                        .filter(|&c| {
                            channel_maps[mi].colour(c).is_none()
                                && channel_maps[mi]
                                    .get(c)
                                    .is_some_and(|column| feeds_colour_ramp(batch, column))
                        })
                        .map(|channel| {
                            let ends = f
                                .ramp_extents
                                .iter()
                                .find(|(wire, _)| wire == channel.wire_name())
                                .map(|(_, extent)| RampExtent {
                                    min: extent.min,
                                    max: extent.max,
                                    least_positive: extent.least_positive,
                                });
                            (channel, ends)
                        })
                        .collect();
                }
                frame_only.push(without_selection.map(|unselected| unselected.rows.slice(0, 0)));
                chart_data.push(ChartData {
                    batch,
                    channel_map: &channel_maps[mi],
                    renderer,
                    layout: ChartLayout::new(rect.width, rect.height),
                    view_extent: plot_extent,
                    highlight: highlights[place].as_ref(),
                    sample,
                    beyond_frame: beyond_frame.get(mi).copied().unwrap_or(false),
                });
            }
            let has_non_backdrop = group
                .mark_indices
                .iter()
                .any(|&mi| !is_frame_backdrop(marks[mi]));
            let non_backdrop_drawn = drawn.iter().any(|&mi| !is_frame_backdrop(marks[mi]));
            if chart_data.is_empty() || (has_non_backdrop && !non_backdrop_drawn) {
                // A plot whose data marks each queried clean and came back with no
                // rows — no engine refusal touched this group (`mark_faults`
                // carries no entry for any of its marks) — keeps its frame when
                // either a navigated extent is in force or a grid mark in the
                // plot declared explicit numeric `xDomain`/`yDomain` ends that
                // left zero rows (`standalone_raster_emptied_by_written_domain_keeps_frame_and_scales`).
                // A countries backdrop (`geo` over the bundled countries source)
                // still returns polygons when the data marks return zero rows,
                // so a map whose non-backdrop marks came back empty takes this
                // same path while keeping the drawn backdrop underneath. An
                // unnavigated plot with no explicit grid domain and no marks to
                // draw keeps today's behaviour (dropped below), because there
                // is no held frame for it to stay honest about.
                let no_faults = !group
                    .mark_indices
                    .iter()
                    .any(|mi| mark_faults.iter().any(|f| f.mark == *mi));
                let grid_has_written_domains = plot_node.is_some_and(|node| {
                    let domains = read_domains_in(node, &spec.params);
                    (domains.x.ends().is_some() || domains.y.ends().is_some())
                        && group.mark_indices.iter().any(|&mi| {
                            matches!(
                                marks[mi].kind,
                                MarkKind::Density
                                    | MarkKind::DensityX
                                    | MarkKind::DensityY
                                    | MarkKind::Raster
                                    | MarkKind::Heatmap
                                    | MarkKind::Contour
                                    | MarkKind::DenseLine
                                    | MarkKind::RasterTile
                            )
                        })
                });
                if let (true, Some(session)) = (
                    ((plot_extent.is_some() && any_real_batch)
                        || (plot_extent.is_none() && grid_has_written_domains))
                        && no_faults,
                    session,
                ) {
                    // Fetch each missing mark's real column types first, with no
                    // `ChartData` borrowing `synthetic_batches` yet — the second
                    // pass below is what turns them into entries, once this
                    // plot's own missing marks have a home apiece. A schema miss
                    // on any of them (the source has since vanished, say)
                    // abandons the synthetic fallback rather than drawing one
                    // layer's axes and not the other's.
                    let missing_marks: Vec<usize> = group
                        .mark_indices
                        .iter()
                        .copied()
                        .filter(|mi| !drawn.contains(mi))
                        .collect();
                    let renderers: Vec<(usize, &(dyn MarkRenderer + Send + Sync))> = missing_marks
                        .iter()
                        .filter_map(|&mi| find_renderer(&registry, kinds[mi]).map(|r| (mi, r)))
                        .collect();
                    if renderers.len() == missing_marks.len() {
                        for &(mi, _) in &renderers {
                            if let Ok(schema) = session.mark_schema(mi) {
                                synthetic_batches.push(RecordBatch::new_empty(schema));
                            }
                        }
                        if synthetic_batches.len() == renderers.len() {
                            for (k, &(mi, renderer)) in renderers.iter().enumerate() {
                                plot_marks.push(kinds[mi]);
                                drawn.push(mi);
                                if plot_x_column.is_none() {
                                    plot_x_column =
                                        channel_maps[mi].get(Channel::X).map(str::to_string);
                                }
                                if plot_y_column.is_none() {
                                    plot_y_column =
                                        channel_maps[mi].get(Channel::Y).map(str::to_string);
                                }
                                if plot_group_column.is_none() {
                                    plot_group_column =
                                        channel_maps[mi].stacked_group().map(str::to_string);
                                }
                                if plot_fill_column.is_none() {
                                    plot_fill_column =
                                        channel_maps[mi].get(Channel::Fill).map(str::to_string);
                                }
                                if plot_stroke_column.is_none() {
                                    plot_stroke_column =
                                        channel_maps[mi].get(Channel::Stroke).map(str::to_string);
                                }
                                chart_data.push(ChartData {
                                    batch: &synthetic_batches[k],
                                    channel_map: &channel_maps[mi],
                                    renderer,
                                    layout: ChartLayout::new(rect.width, rect.height),
                                    view_extent: plot_extent,
                                    highlight: None,
                                    // Zero rows either way, and no sampling
                                    // clause dropped any of them — the frame is
                                    // empty because the reader navigated it there.
                                    sample: None,
                                    beyond_frame: beyond_frame.get(mi).copied().unwrap_or(false),
                                });
                            }
                            navigated_empty = plot_extent.is_some();
                        } else {
                            synthetic_batches.clear();
                        }
                    }
                }
                if chart_data.is_empty() {
                    let query_ms: f64 = group
                        .mark_indices
                        .iter()
                        .map(|&mi| mark_query_ms.get(mi).copied().unwrap_or(0.0))
                        .sum();
                    per_tile.push(TileTiming {
                        tile_id: plot.path.clone(),
                        query_ms,
                        compose_ms: 0.0,
                        total_ms: query_ms,
                    });
                    continue;
                }
            }

            plot_domains.ramps = complete_ramps(&chart_data, &ramp_ends);

            // Axis + plot titles, then grow the margins to reserve their band.
            // Mini-map previews strip titles, axes, and notice bands in favour
            // of a compact 4 pt inset around the data area.
            let title_maps: Vec<&ChannelMap> = chart_data.iter().map(|d| d.channel_map).collect();
            let numbers = axes_of_numbers(&chart_data.iter().collect::<Vec<_>>());
            let mut titles = if is_mini {
                brightfield_render::title::ResolvedTitles::default()
            } else {
                plot_nodes
                    .iter()
                    .find(|(p, _)| *p == plot.path)
                    .map(|(_, node)| resolve_titles(node, &title_maps, numbers))
                    .unwrap_or_default()
            };
            drop(title_maps);
            // The side each axis stands on, its ticks and label, the margins the
            // file declares and the frame's shape and clip.
            let shape = FrameShape::of(
                plot_nodes
                    .iter()
                    .find(|(p, _)| *p == plot.path)
                    .map(|(_, node)| *node),
                spec,
                &chart_data,
            );
            {
                let layers: Vec<&ChartData<'_>> = chart_data.iter().collect();
                titles = shape.titles(titles, &layers);
            }

            // Axis insets so edge marks render whole inside the frame clip.
            let explicit_insets = plot_nodes
                .iter()
                .find(|(p, _)| *p == plot.path)
                .map(|(_, node)| {
                    resolve_projection_insets(node, &spec.params, resolve_plot_insets(node))
                })
                .unwrap_or_default();
            let inset_entries: Vec<_> = chart_data
                .iter()
                .map(|d| (d.batch, d.channel_map, d.renderer))
                .collect();
            let insets =
                resolve_insets_for_marks(explicit_insets, &inset_entries, DEFAULT_SCALE_INSET);
            drop(inset_entries);

            // Three bands, reserved the same way: one for the axis titles, one for
            // the sampling notice, and the title row an untitled axis's count of
            // the rows past its fixed ends is drawn in. Growing the margin is what
            // makes the device removable later without disturbing anything else's
            // geometry.
            // What this plot's spec asked to hold still, and what it is holding
            // still so far. The pin is READ before the draw and CAPTURED after, so
            // the first composition draws against its own inference (there is
            // nothing to hold to yet) and every later one draws against that.
            let fixed = plot_nodes
                .iter()
                .find(|(p, _)| *p == plot.path)
                .map(|(_, node)| resolve_fixed_domains(node))
                .unwrap_or_default();
            let held_pins = pins.get(&plot.path).cloned().unwrap_or_default();
            // The ends the spec wrote as two numbers, read from the spec this
            // composition draws so a param that holds them is read as it stands
            // now. They are laid over what the plot holds and are not stored with
            // it: the next composition reads them again.
            let written_ends = plot_nodes
                .iter()
                .find(|(p, _)| *p == plot.path)
                .map(|(_, node)| read_domains_in(node, &spec.params))
                .unwrap_or_default();
            // A scale over numbers is pinned in the data's own, and a percent
            // axis is written in percent.
            let data_ends = plot_nodes
                .iter()
                .find(|(p, _)| *p == plot.path)
                .map(|(_, node)| data_domains_in(node, &spec.params))
                .unwrap_or_default();
            let plot_pins = held_pins
                .clone()
                .with_written_ends(&written_ends, &data_ends);

            // Which of this plot's marks count their rows past an end the file
            // fixed, index for index with `chart_data`: a dot whose plan returns
            // rows one for one. A dot that aggregates or bins draws a mark per
            // group, and the emitter's plan is what says so.
            let counts_rows: Vec<bool> = drawn
                .iter()
                .zip(&plot_marks)
                .map(|(&mi, &kind)| {
                    unselected.get(mi).is_none_or(Option::is_none)
                        && mark_counts_rows_past(kind)
                        && plan_for_mark(spec, mi, None, None, None)
                            .is_ok_and(|p| plan_returns_rows(&p))
                })
                .collect();
            let plot_sample = chart_data.iter().find_map(|d| d.sample);
            // The values a plot whose marks name `fx` or `fy` is split by, read
            // before the margins are settled because their names take some.
            let facet_settings = plot_nodes
                .iter()
                .find(|(p, _)| *p == plot.path)
                .map(|(_, node)| read_facet_settings(node, &spec.params))
                .unwrap_or_default();
            let split = small_charts(
                &chart_data.iter().collect::<Vec<_>>(),
                &measured_facets,
                facet_settings,
                &held_pins.panels,
                &shape.axes,
            );
            // The rows of `fx` names above the panels and below them.
            let (names_above, names_below) = split.as_ref().map_or((0.0, 0.0), |values| {
                (values.names_height(), values.names_below())
            });
            let band_y_count = band_y_category_count(&chart_data)
                * split.as_ref().map_or(1, |values| values.counts().1);
            // What the top margin may not be squeezed below: the heading, and
            // under it the names and an x axis the plot puts on top. The second is
            // that of a category axis, which sets a name level with its top row,
            // so its labels need clearance above the frame that a number axis's do
            // not.
            let heading = titles
                .plot
                .as_deref()
                .map(|title| brightfield_render::axis::heading_text_height(title, rect.width));
            let top_floors_with = |x_title: bool| {
                let above = shape.above(x_title, names_above);
                heading.map_or((above, above.max(6.0)), |heading| {
                    (above + heading, above + heading + 2.0)
                })
            };
            let fit_top_floor_with = |x_title: bool| {
                let (number, band) = top_floors_with(x_title);
                if band_y_count > 0 {
                    band
                } else {
                    number
                }
            };
            // An x title is drawn whole or not at all. The margins' spare goes
            // first; a tile still too short for the title beside its heading,
            // tick labels and data area draws without it, since the title
            // stands at a fixed distance below the frame and would be cut. It
            // goes too where a category axis can name every row only without it.
            let bottom_floor_with = |x_title: bool| {
                let below = x_title && shape.axes.x.side != Some(AxisSide::At(FrameEdge::Top));
                shape.below(below, names_below, plot_sample.is_some())
            };
            let every_row_named_with = |x_title: bool| {
                rect.height - fit_top_floor_with(x_title) - bottom_floor_with(x_title)
                    >= band_y_count as f64 * brightfield_render::axis::MIN_Y_LABEL_PITCH
            };
            let costs_a_row_its_name =
                band_y_count > 0 && !every_row_named_with(true) && every_row_named_with(false);
            if titles.x.is_some()
                && (costs_a_row_its_name
                    || !margin_floors_fit(
                        rect.height,
                        fit_top_floor_with(true),
                        bottom_floor_with(true),
                    ))
            {
                titles.x = None;
            }
            let base_bottom_floor = bottom_floor_with(titles.x.is_some());
            let fit_top_floor = fit_top_floor_with(titles.x.is_some());
            let (_, band_top_floor) = top_floors_with(titles.x.is_some());
            let base_margins = if is_mini {
                Margins {
                    top: 4.0,
                    right: 4.0,
                    bottom: 4.0,
                    left: 4.0,
                }
                .fit_in(rect.width, rect.height, 0.0, 0.0)
            } else {
                sample_band_margins(
                    {
                        let declared = shape.margins();
                        let named = split
                            .as_ref()
                            .map_or(declared, |values| values.grow_margins(declared, rect.width));
                        grow_margins_at(named, &titles, &shape.axes, rect.width)
                    },
                    plot_sample.is_some(),
                )
                .fit_in(rect.width, rect.height, fit_top_floor, base_bottom_floor)
                .fit_band_y(
                    rect.height,
                    band_y_count,
                    band_top_floor,
                    base_bottom_floor,
                )
            };
            let mut base_layout = ChartLayout::with_margins(rect.width, rect.height, base_margins);
            base_layout.insets = insets.fit_in(base_layout.plot_width(), base_layout.plot_height());
            for d in &mut chart_data {
                d.layout = base_layout;
            }
            // An untitled axis with written ends and a counting mark can grow
            // `base_margins` for an out-of-range count. Titled plots skip this
            // pre-pass and infer scales once inside `draw_plot_with_counting`;
            // untitled plots whose count is zero reuse the inferred scales
            // directly because `base_layout` does not move.
            let beside_counts = titles.beside_counts(&shape.axes);
            let untitled_fixed = !is_mini
                && counts_rows.contains(&true)
                && ((beside_counts.x.is_none() && plot_pins.x_written.is_some())
                    || (beside_counts.y.is_none() && plot_pins.y_written.is_some()));
            let (margins, pre_pinned) = if untitled_fixed {
                let (scales, past) = {
                    let refs: Vec<&ChartData<'_>> = chart_data.iter().collect();
                    resolve_pinned_scales_and_rows_past(
                        &refs,
                        &counts_rows,
                        &plot_domains,
                        &plot_pins,
                        ink,
                    )
                };
                let grown_bottom_floor = shape.below(
                    beside_counts.x.is_some() || !past.x.is_empty(),
                    names_below,
                    plot_sample.is_some(),
                );
                let grown = rows_past_band_margins(base_margins, &beside_counts, past)
                    .fit_in(rect.width, rect.height, fit_top_floor, grown_bottom_floor)
                    .fit_band_y(
                        rect.height,
                        band_y_count,
                        band_top_floor,
                        grown_bottom_floor,
                    );
                let unchanged = (grown.bottom - base_margins.bottom).abs() < f64::EPSILON
                    && (grown.left - base_margins.left).abs() < f64::EPSILON;
                (grown, unchanged.then_some((scales, past)))
            } else {
                (base_margins, None)
            };
            let layout = if pre_pinned.is_some() || !untitled_fixed {
                base_layout
            } else {
                let mut grown_layout = ChartLayout::with_margins(rect.width, rect.height, margins);
                grown_layout.insets =
                    insets.fit_in(grown_layout.plot_width(), grown_layout.plot_height());
                for d in &mut chart_data {
                    d.layout = grown_layout;
                }
                grown_layout
            };
            // A split plot infers its scales over its first panel, so every
            // layer carries that panel's layout and the grid the whole plot's.
            // Scales the pre-pass inferred over the whole plot are not reused.
            let mut layout = layout;
            let mut panels = split.clone().map(|values| FacetGrid::new(values, layout));
            let mut pre_pinned = pre_pinned.filter(|_| panels.is_none());
            if let Some(grid) = &panels {
                for d in &mut chart_data {
                    d.layout = grid.panel_layout(0, 0);
                }
            }
            // Where this plot's spec asked each positional axis to start and end:
            // `xZero`, `xNice`, `yZero`, `yNice`. A plot that asks for none carries
            // its axes no further than its data and its marks take them, as before
            // these keys were read.
            let axis_ends = plot_nodes
                .iter()
                .find(|(p, _)| *p == plot.path)
                .map(|(_, node)| resolve_axis_ends_in(node, &spec.params))
                .unwrap_or_default();

            // An aspect ratio is read against the scales, their ends carried as the
            // axes are, so the frame takes its shape once they are known and they
            // are read again over it.
            if shape.has_aspect() && !is_mini {
                let (scales, _) = {
                    let refs: Vec<&ChartData<'_>> = chart_data.iter().collect();
                    resolve_pinned_scales_and_rows_past(
                        &refs,
                        &counts_rows,
                        &plot_domains,
                        &plot_pins,
                        ink,
                    )
                };
                let asked = shape.axes.tick_counts();
                let counts = panels
                    .as_ref()
                    .map_or(asked, |grid| grid.tick_counts(asked));
                let scales = at_axis_ends(scales, axis_ends, &plot_pins, counts, &chart_data[0]);
                if let Some(shaped) = shape.shaped(&layout, panels.as_ref(), &scales) {
                    layout = shaped;
                    panels = split.clone().map(|values| FacetGrid::new(values, layout));
                    pre_pinned = None;
                    let first = panels
                        .as_ref()
                        .map_or(layout, |grid| grid.panel_layout(0, 0));
                    for d in &mut chart_data {
                        d.layout = first;
                    }
                }
            }
            // The frame is settled, so a layer its selection emptied gives up
            // the rows the frame was read from, and its scales are read first.
            let pre_pinned = if frame_only.iter().any(Option::is_some) {
                let settled = {
                    let refs: Vec<&ChartData<'_>> = chart_data.iter().collect();
                    resolve_pinned_scales_and_rows_past(
                        &refs,
                        &counts_rows,
                        &plot_domains,
                        &plot_pins,
                        ink,
                    )
                };
                for (d, none) in chart_data.iter_mut().zip(&frame_only) {
                    if let Some(none) = none {
                        d.batch = none;
                    }
                }
                Some(settled)
            } else {
                pre_pinned
            };
            // A title is the plot's heading, set across the plot's whole width,
            // the band at its right included, and wrapped onto a second line
            // when it is wider than that; so the band at a titled plot's right
            // starts under the heading's lines rather than beside them, where
            // its legend would cover the end of a long title.
            let legend_right = match legend_right {
                Some(band) if titles.plot.is_some() => {
                    Some(crate::legend::below_title(band, layout.plot_y_start()))
                }
                band => band,
            };

            // What the axes drawn below settle for their ticks, for the checks and
            // the readouts that word a value as its axis does.
            let tick_counts = TickCounts {
                x: shape.axes.x.tick_target(layout.plot_width()),
                y: shape.axes.y.tick_target(layout.plot_height()),
            };
            let tick_formats = shape.axes.tick_formats();

            // Which way this plot's spec asked each positional axis to run —
            // `xReverse`, `yReverse`. A plot that asks for neither draws x from the
            // left edge to the right and y from the bottom to the top, as before
            // these keys were read. The scales this builds are the ones the plot
            // handle keeps, so the brush inverts a pixel through the axis as drawn.
            let axis_reverse = plot_nodes
                .iter()
                .find(|(p, _)| *p == plot.path)
                .map(|(_, node)| resolve_axis_reverse_in(node, &spec.params))
                .unwrap_or_default();

            // Whether this plot's spec asked its colour to run the other way —
            // `colorReverse`, read from the spec this composition draws so a param
            // that holds it is read as it stands now.
            // `colour_reverse_applies` says which marks turn it, and a plot of other
            // marks keeps the ramp it draws today.
            let colour_reverse = plot_node
                .is_some_and(|node| resolve_colour_reverse(node, &spec.params))
                && colour_reverse_applies(&plot_marks);

            // The ends and colours the plot's spec wrote for its colour —
            // `colorDomain` and `colorRange` — and the steps it cuts the ramp into,
            // `colorScale: quantize` with `colorN`, read from the spec this
            // composition draws so a param that holds any of them is read as it
            // stands now. `colour_override_applies` says which marks take all of them;
            // a cell, a heatmap or a raster keeps the ramp it draws today
            // (`a_cell_a_heatmap_and_a_raster_keep_their_ramp`). The marks
            // `colour_categories_apply` names take the categories and colours the
            // plot writes for a categorical colour scale and leave a fill ramp's
            // ends and colours alone (`a_line_with_a_written_colour_range_draws_it`); a line split
            // by a number stroke column takes them all on its stroke ramp.
            let colour_override = plot_node
                .and_then(|node| {
                    let coloured = crate::shelf::coloured_marks_of(node, Some(&plot_marks));
                    if colour_override_applies(&coloured) {
                        Some(ColourOverride::of_plot(node, &spec.params))
                    } else {
                        let written = ColourOverride::of_plot(node, &spec.params);
                        let bends = colour_log_quantile_applies(&coloured);
                        if colour_categories_apply(&plot_marks) {
                            let mut written = written.categorical_only();
                            written.bends_fill = bends;
                            Some(written)
                        } else {
                            bends.then(|| written.bending_only())
                        }
                    }
                })
                .unwrap_or_default();

            let refs: Vec<&ChartData<'_>> = chart_data.iter().collect();
            // `draw_inline_legend = false`: the legend is NOT baked into the data
            // scene. The shell draws it as a native margin panel outside the plot
            // rect, from the scales returned here — one legend per chart, one
            // source of truth, and no in-plot swatch block a margin copy could
            // drift from or that could sit on top of the marks.
            let DrawnPlot {
                mut scene,
                scales,
                blank,
                rows_past,
                split_axes,
            } = draw_plot_with_counting(
                &refs,
                &counts_rows,
                &PlotOptions {
                    draw_inline_legend: false,
                    titles: &titles,
                    domains: &plot_domains,
                    pins: &plot_pins,
                    axes: &shape.axes,
                    clip: shape.clip,
                    axis_ends,
                    axis_reverse,
                    colour_override: &colour_override,
                    colour_reverse,
                    ink,
                    strip_chrome: is_mini,
                    facets: panels.as_ref(),
                },
                pre_pinned,
            );
            // A layer that had rows and put no ink down leaves a plot with axes
            // and nothing in them unless it is named; the note says which mark
            // and why, on the tile and on an export's stderr alike.
            let blank_layers: Vec<ParseWarning> = blank
                .iter()
                .filter(|&&k| layer_has_rows_to_draw(refs[k]))
                // A picture still being read, or left out, has a note of its own.
                .filter(|&&k| {
                    plot_marks[k] != brightfield_spec::vocab::MarkKind::Image
                        || !crate::pictures::lacks_one(refs[k].batch, refs[k].channel_map, pictures)
                })
                .map(|&k| ParseWarning::MarkDrewNothing {
                    mark: plot_marks[k].wire_name().to_string(),
                    reason: why_drew_nothing(refs[k], &scales, plot_marks[k]),
                })
                .collect();
            let density_notes = {
                let chart = plot_nodes
                    .iter()
                    .position(|(path, _)| *path == plot.path)
                    .and_then(|i| chart_label(i, plot_nodes.len(), plot_nodes[i].1));
                density_notes(chart.as_deref(), &refs, &plot_marks, &scales)
            };
            // Where the axes just drawn put their title, labels and line, taken
            // from the routine that drew them and kept on the plot's handle.
            let AxisParts {
                axes,
                y_labels: y_tick_label_boxes,
            } = if is_mini {
                AxisParts::default()
            } else if let Some(axes) = split_axes {
                AxisParts {
                    axes,
                    ..Default::default()
                }
            } else {
                plot_axis_parts_with_rows_past(&refs, &titles, &shape.axes, &scales, rows_past)
            };
            if !is_mini {
                let sampled = plot_sample.is_some();
                let row = x_count_baseline(&layout, &shape.axes.x, &axes, sampled);
                render_rows_past(&mut scene, &layout, &scales, rows_past, row, ink);
            }
            // The boxes are planned from the plot's scales, which place one panel
            // of a split plot, so a split plot reports none.
            let bar_label_boxes: Vec<(String, kurbo::Rect)> = chart_data
                .iter()
                .zip(&plot_marks)
                .filter(|(d, &kind)| {
                    panels.is_none() && kind == MarkKind::BarX && d.channel_map.label().is_some()
                })
                .flat_map(|(d, _)| {
                    brightfield_render::mark::plan_bar_x_labels(
                        d.batch,
                        d.channel_map,
                        &scales,
                        d.highlight,
                    )
                    .into_iter()
                    .map(|l| (l.text, l.rect))
                })
                .collect();
            let drawn_schemas: Vec<_> = chart_data.iter().map(|d| d.batch.schema()).collect();
            drop(refs);
            let draws_bands = [Channel::X, Channel::Y]
                .map(|c| chart_data.iter().any(|d| d.channel_map.wants_band(c)));
            drop(chart_data);

            if let Some(index) = plot_nodes.iter().position(|(p, _)| *p == plot.path) {
                let node = plot_nodes[index].1;
                // The chart as a reader knows it, for the axis warnings and
                // the chart quality checks alike.
                let chart = chart_label(index, plot_nodes.len(), node);
                // A key given through a `$param` that holds a value its judge
                // refuses is named as the same value written in the file is;
                // the parser could not, having no value to judge.
                let mut found = param_held_axis_warnings(node, &spec.params);
                found.extend(param_held_colour_warnings(node, &spec.params));
                found.extend(repeated_colours(&scales, &colour_override));
                found.extend(blank_layers.iter().cloned());
                found.extend(density_notes);
                found.extend(
                    panels
                        .as_ref()
                        .filter(|_| !is_mini)
                        .and_then(FacetGrid::left_out)
                        .map(|(drawn, total)| ParseWarning::SmallChartsLeftOut { drawn, total }),
                );
                found.extend(crossed_tick_formats(node, spec, &tick_formats, &scales));
                found.extend(inert_axis_instructions(
                    chart.as_deref(),
                    node,
                    spec,
                    &PlotAxisSettings {
                        ends: axis_ends,
                        axes: &read_axes_settings(node, &spec.params),
                        reverse: axis_reverse,
                        written: &written_ends,
                    },
                    &scales,
                ));
                found.extend(inert_scale_settings(
                    chart.as_deref(),
                    node,
                    spec,
                    &scales,
                    draws_bands,
                ));
                found.extend(inert_ramp_settings(
                    chart.as_deref(),
                    node,
                    spec,
                    &scales,
                    &colour_override,
                    [LegendChannel::Color, LegendChannel::Opacity].map(|channel| {
                        crate::legend::could_govern(Some(node), &standalone_legends, channel)
                    }),
                ));
                found.extend(inert_frame_settings(chart.as_deref(), node, spec, &scales));
                found.extend(inert_facet_settings(
                    chart.as_deref(),
                    node,
                    spec,
                    &scales,
                    panels.as_ref().filter(|_| !is_mini),
                ));
                for warning in found {
                    if !composed_warnings.contains(&warning) {
                        composed_warnings.push(warning);
                    }
                }
                for check in
                    zero_baseline_checks(chart.as_deref(), &plot_marks, &written_ends, &scales)
                        .into_iter()
                        .chain(red_green_palette_checks(
                            chart.as_deref(),
                            node,
                            spec,
                            &colour_override,
                            &scales,
                        ))
                {
                    if !composed_checks.contains(&check) {
                        composed_checks.push(check);
                    }
                }
            }

            if !fixed.is_empty() {
                let mut held = held_pins;
                held.capture(&scales, fixed);
                if let Some(values) = &split {
                    held.panels.capture(values, fixed);
                }
                pins.insert(plot.path.clone(), held);
            }

            // REFUSE rather than draw a confidently wrong picture. A sampled plot
            // whose scale set carries a channel `apply_unsampled_domains` cannot
            // restore renders a value in a different place, or a different colour,
            // than the complete one — under a notice that tells the reader rows
            // were dropped and not that any value moved. Checked here because here is where the scales exist — one
            // seam covering `--force-sample` on `brightfield-shot`, on the live
            // window, and every re-present after a gesture, rather than three
            // argument parsers each remembering.
            //
            // The list this reads is derived from the scales and the domains, so it
            // narrows on its own as restorations become available rather than being
            // edited: a colour channel whose set `plot_domains` carries is no longer
            // in it.
            if plot_sample.is_some() {
                let unrestorable = unrestorable_under_sampling(&scales, &plot_domains);
                let opacity_columns =
                    opacity_options_from_columns(drawn.iter().map(|&mi| &channel_maps[mi]));
                if !unrestorable.is_empty() || !opacity_columns.is_empty() {
                    let mut names: Vec<&str> =
                        unrestorable.iter().map(|(c, _)| c.wire_name()).collect();
                    let mut faults: Vec<String> = unrestorable
                        .iter()
                        .map(|(c, why)| format!("{} is {}", c.wire_name(), why.reason()))
                        .collect();
                    for option in opacity_columns {
                        names.push(option);
                        faults.push(format!(
                            "{option} is an opacity column anchored to the drawn rows, which a \
                             sample would rescale unless the plot writes opacityDomain"
                        ));
                    }
                    let names = names.join(", ");
                    return Err(format!(
                        "refusing to sample plot {}: {}. The sampled render would place or colour \
                     the same value differently from the complete one, and the sampling notice \
                     would not say so. Drop {names} from this plot, or bind {names} to a column \
                     whose domain the unsampled query can put back.",
                        plot.path,
                        faults.join("; "),
                    ));
                }
            }

            placements.push((rect.x, rect.y, scene));

            let drawn_mark = |path: &ComponentPath| {
                let mi = mark_paths.iter().position(|p| *p == path.0)?;
                Some(DrawnMark {
                    kind: marks[mi].kind,
                    rows: batches[mi].clone().filter(|_| drawn.contains(&mi))?,
                    channels: channel_maps[mi].clone(),
                })
            };
            let axis_bound = |interactor_path: &str,
                              channel: Channel,
                              field: Option<&ChannelField>| {
                let Some(field) = field else {
                    return AxisBound::Number;
                };
                // What each mark's rows hold the field under.
                let column = |mi: usize| {
                    computed_axis_column(marks[mi], channel.wire_name(), field)
                        .unwrap_or_else(|| field.name().to_string())
                };
                let at = plot_item_index(&plot.path, interactor_path);
                let mut order: Vec<usize> = (0..drawn.len()).collect();
                order.sort_by_key(|&k| {
                    interactor_mark_order(at, plot_item_index(&plot.path, &mark_paths[drawn[k]]))
                });
                for &k in &order {
                    let col = column(drawn[k]);
                    if channel_maps[drawn[k]].get(channel) == Some(col.as_str()) {
                        if let Ok(f) = drawn_schemas[k].field_with_name(&col) {
                            return axis_bound_from_type(f.data_type());
                        }
                    }
                }
                for &k in &order {
                    if let Ok(f) = drawn_schemas[k].field_with_name(&column(drawn[k])) {
                        return axis_bound_from_type(f.data_type());
                    }
                }
                if let Some(session) = session {
                    let mut undrawn: Vec<usize> = group
                        .mark_indices
                        .iter()
                        .copied()
                        .filter(|mi| {
                            !drawn.contains(mi)
                                && channel_maps[*mi].get(channel) == Some(column(*mi).as_str())
                        })
                        .collect();
                    undrawn.sort_by_key(|&mi| {
                        interactor_mark_order(at, plot_item_index(&plot.path, &mark_paths[mi]))
                    });
                    for mi in undrawn {
                        if let Ok(schema) = session.mark_schema(mi) {
                            if let Ok(f) = schema.field_with_name(&column(mi)) {
                                return axis_bound_from_type(f.data_type());
                            }
                        }
                    }
                }
                AxisBound::Number
            };
            let gestures = brushable
                .iter()
                .filter(|b| b.parent_plot.0 == plot.path)
                .map(|b| GestureBinding {
                    selection: b.selection.clone(),
                    contributor: b.contributor.clone(),
                    kind: b.kind,
                    x_field: b.channels.x.clone(),
                    y_field: b.channels.y.clone(),
                    x_bound: axis_bound(&b.interactor_path.0, Channel::X, b.channels.x.as_ref()),
                    y_bound: axis_bound(&b.interactor_path.0, Channel::Y, b.channels.y.as_ref()),
                    pick: b.pick.as_ref().map(|source| Pick {
                        mark: drawn_mark(&source.mark),
                        behind: source.behind.iter().filter_map(drawn_mark).collect(),
                        source: source.clone(),
                    }),
                })
                .collect();
            let pan_zoom: Vec<PanZoomBinding> = pan_zoom_all
                .iter()
                .filter(|b| b.parent_plot.0 == plot.path)
                .map(|b| PanZoomBinding {
                    contributor: b.contributor.clone(),
                    axes: b.axes,
                    zoom: b.zoom,
                    x_selection: b.x_selection.clone(),
                    y_selection: b.y_selection.clone(),
                    x_field: b.x_field.clone(),
                    y_field: b.y_field.clone(),
                    x_bound: axis_bound(&b.interactor_path.0, Channel::X, b.x_field.as_ref()),
                    y_bound: axis_bound(&b.interactor_path.0, Channel::Y, b.y_field.as_ref()),
                    plot_x_column: b.plot_x_column.clone(),
                    plot_y_column: b.plot_y_column.clone(),
                })
                .collect();
            let (undrawn_splits, on_screen): (Vec<usize>, Vec<usize>) =
                drawn.iter().partition(|&&mi| {
                    batches[mi].as_ref().is_some_and(|batch| {
                        missing_split_column(batch, channel_maps[mi].facets()).is_some()
                    })
                });
            let hover_marks: Vec<usize> = on_screen
                .iter()
                .copied()
                .filter(|&mi| {
                    batches[mi].as_ref().is_some_and(|batch| {
                        brightfield_render::mark::mark_draws_any_row(batch, &channel_maps[mi])
                    })
                })
                .collect();
            // The plot's own readout is of a mark that says nothing of one.
            let speaking: Vec<usize> = hover_marks
                .iter()
                .copied()
                .filter(|&mi| {
                    !batches[mi]
                        .as_ref()
                        .is_some_and(|rows| answers_for_itself(marks[mi], rows, &spec.params))
                })
                .collect();
            // A readout inverts the pointer through the plot's scales, which on a
            // split plot place its first panel only.
            let hover = (!scales.is_split())
                .then(|| {
                    hover_layer(
                        &group.mark_indices,
                        &speaking,
                        &marks,
                        &channel_maps,
                        &scales,
                        tick_counts,
                        &tick_formats,
                    )
                })
                .flatten();
            let lacks = |mark: &Mark, column: &str| {
                matches!(&mark.data, Some(MarkData::From { source, .. })
                    if session.is_some_and(|session| session.lacks_readout(source, column)))
            };
            let tip_plot = TipPlot {
                panels: panels.as_ref(),
                lacks: &lacks,
                node: plot_node.copied(),
                params: &spec.params,
                scales: &scales,
                tick_counts,
                tick_formats: &tick_formats,
                told: hover
                    .as_ref()
                    .filter(|hover| !hover.tooltip_channels.is_empty())
                    .map(|hover| hover.mark),
            };
            let asked: Vec<(&Mark, &RecordBatch)> = hover_marks
                .iter()
                .filter_map(|&mi| Some((marks[mi], batches[mi].as_ref()?)))
                .collect();
            let chart_name = plot_nodes
                .iter()
                .position(|(path, _)| *path == plot.path)
                .and_then(|index| chart_label(index, plot_nodes.len(), plot_nodes[index].1));
            for note in idle_readouts(chart_name.as_deref(), &asked, &tip_plot) {
                if !composed_warnings.contains(&note) {
                    composed_warnings.push(note);
                }
            }
            let tips: Vec<TipLayer> = hover_marks
                .iter()
                .filter_map(|&mi| {
                    TipLayer::of(
                        mi,
                        marks[mi],
                        batches[mi].as_ref()?,
                        &channel_maps[mi],
                        &tip_plot,
                    )
                })
                .collect();
            let shapes = shape_layer(
                &drawn,
                &marks,
                &batches,
                &channel_maps,
                &scales,
                &spec.params,
                session,
            );
            // A map keeps its shape, so in a box taller than it needs it sits
            // lower than the box's top, and the band at its right starts level
            // with it rather than alone above it.
            let legend_right = match (legend_right, crate::legend::map_top(&scales)) {
                (Some(band), Some(top)) => {
                    let below = band.y - rect.y;
                    Some(crate::legend::below_title(band, top - below))
                }
                (band, _) => band,
            };
            // What the rows drawn say of the opacity and symbol channels, for
            // a legend over either: the first opacity column and the values it
            // is clear and solid at, and the values of the symbol column when
            // a mark's rows hold it. Read only for a plot the file could put
            // such a legend on, so a page without one reads no rows for it. A
            // plot its selection emptied is read without that selection, as
            // its marks are, so its legends stay where they were.
            let legend_on = |channel| {
                crate::legend::could_govern(plot_node.copied(), &standalone_legends, channel)
            };
            let legend_rows = |mi: usize| {
                unselected
                    .get(mi)
                    .and_then(Option::as_ref)
                    .map(|unselected| &unselected.rows)
                    .or_else(|| batches.get(mi).and_then(Option::as_ref))
            };
            let opacity_data = legend_on(brightfield_spec::vocab::LegendChannel::Opacity)
                .then(|| {
                    drawn.iter().find_map(|&mi| {
                        let (column, _) =
                            brightfield_render::mark::opacity_legend_column(&channel_maps[mi])?;
                        let batch = legend_rows(mi)?;
                        let ends =
                            brightfield_render::mark::opacity_extent(&channel_maps[mi], batch)?;
                        Some((column.to_string(), ends))
                    })
                })
                .flatten();
            let symbol_data = plot_node
                .filter(|_| legend_on(brightfield_spec::vocab::LegendChannel::Symbol))
                .and_then(|node| {
                    brightfield_spec::analysis::plot_legend_column(
                        node,
                        brightfield_spec::vocab::LegendChannel::Symbol,
                    )
                })
                .and_then(|column| {
                    drawn.iter().find_map(|&mi| {
                        let batch = legend_rows(mi)?;
                        brightfield_render::mark::distinct_categories(batch, &column)
                    })
                });
            plots.push(PlotHandle {
                path: plot.path.clone(),
                rect,
                scales,
                layout,
                marks: plot_marks,
                gestures,
                pan_zoom,
                x_column: plot_x_column,
                y_column: plot_y_column,
                group_column: plot_group_column,
                // The legend scale is the plot's fill scale, or its stroke scale
                // when no mark fills, so the name follows the same order.
                fill_column: plot_fill_column.or(plot_stroke_column),
                column_labels: plot_column_labels,
                stack_offset: plot_nodes
                    .iter()
                    .find(|(p, _)| *p == plot.path)
                    .map(|(_, node)| resolve_plot_stack_offset(node))
                    .unwrap_or_default(),
                sample: plot_sample,
                rows_past,
                hover,
                undrawn_splits,
                tips,
                shapes,
                navigated_empty,
                // Set by `ink_committed_selections` alone — a one-shot
                // composition has no session to hold a selection and does not
                // call it, so it stays `None` here.
                committed_rect: None,
                legend_declared: false,
                legend_label: brightfield_spec::layout::AxisTitle::Derive,
                legend_below: None,
                legend_right,
                legends: crate::legend::PlotLegends {
                    opacity_data,
                    symbol_data,
                    ..Default::default()
                },
                axes,
                title_box: titles
                    .plot
                    .as_deref()
                    .map(|title| brightfield_render::axis::plot_title_box(title, rect.width)),
                y_tick_label_boxes,
                bar_label_boxes,
            });
            let compose_ms = plot_started.elapsed().as_secs_f64() * 1000.0;
            let query_ms: f64 = group
                .mark_indices
                .iter()
                .map(|&mi| mark_query_ms.get(mi).copied().unwrap_or(0.0))
                .sum();
            per_tile.push(TileTiming {
                tile_id: plot.path.clone(),
                query_ms,
                compose_ms,
                total_ms: query_ms + compose_ms,
            });
        }
        if mini_only {
            break (placements, plots, per_tile);
        }
        crate::legend::declare_legends(spec, viewport, &concat_title_height, mode, &mut plots);
        let drawn = crate::legend::right_legend_bands(&plots, &carved);
        if crate::legend::same_carving(&drawn, &carved) || passes == 2 {
            *right_legends = Some(drawn);
            break (placements, plots, per_tile);
        }
        carved = drawn;
    };

    let any_active = plot_placements.is_none_or(|ps| ps.iter().any(|p| *p != PlotPlacement::Skip));
    let page_inputs =
        brightfield_spec::layout::placed_inputs_with(spec, viewport, &concat_title_height);
    let inputs_only = collect_marks(spec).is_empty() && !page_inputs.is_empty();
    // The legends of plots that hold no mark, which stand on the page in boxes
    // of their own. A page that draws one is not a page that drew nothing.
    let page_legends = if plot_placements.is_none() {
        crate::legend::page_legends(spec, viewport, &concat_title_height, mode)
    } else {
        Vec::new()
    };
    let no_charts = page_has_no_charts(spec) || inputs_only || !page_legends.is_empty();
    if placements.is_empty() && any_active && !no_charts {
        // Carry the reasons out with the failure. When EVERY mark is refused
        // there is no composition to hang [`Composed::mark_faults`] on, and
        // this is exactly the case where the reasons matter most — a bare "No
        // marks rendered successfully" is the sentence a user got instead of
        // DuckDB naming the column it could not bind.
        return Err(if mark_faults.is_empty() {
            "No marks rendered successfully".to_string()
        } else {
            format!(
                "No marks rendered successfully. {}",
                mark_faults
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; ")
            )
        });
    }

    let (width, height) = if plot_placements.is_some() || no_charts {
        let w = plots
            .iter()
            .filter(|p| p.rect.width > 0.0 && p.rect.height > 0.0)
            .map(|p| p.rect.x + p.rect.width)
            .chain(page_inputs.iter().map(|i| i.rect.x + i.rect.width))
            .chain(page_legends.iter().map(|l| l.rect.x + l.rect.width))
            .fold(1.0_f64, f64::max)
            .ceil() as u32;
        let h = plots
            .iter()
            .filter(|p| p.rect.width > 0.0 && p.rect.height > 0.0)
            .map(|p| p.rect.y + p.rect.height)
            .chain(page_inputs.iter().map(|i| i.rect.y + i.rect.height))
            .chain(page_legends.iter().map(|l| l.rect.y + l.rect.height))
            .fold(1.0_f64, f64::max)
            .ceil() as u32;
        (w, h)
    } else {
        let w = placed
            .iter()
            .map(|p| p.rect.x + p.rect.width)
            .chain(page_inputs.iter().map(|i| i.rect.x + i.rect.width))
            .chain(page_legends.iter().map(|l| l.rect.x + l.rect.width))
            .chain(concat_titles.iter().map(|ct| ct.rect.x + ct.rect.width))
            .fold(0.0_f64, f64::max)
            .ceil() as u32;
        let h = placed
            .iter()
            .map(|p| p.rect.y + p.rect.height)
            .chain(page_inputs.iter().map(|i| i.rect.y + i.rect.height))
            .chain(page_legends.iter().map(|l| l.rect.y + l.rect.height))
            .chain(concat_titles.iter().map(|ct| ct.rect.y + ct.rect.height))
            .fold(0.0_f64, f64::max)
            .ceil() as u32;
        (w, h)
    };

    let refs2: Vec<(f64, f64, &Scene)> = placements.iter().map(|(x, y, s)| (*x, *y, s)).collect();
    let mut scene = compose_dashboard(f64::from(width), f64::from(height), &refs2, ink);
    for ct in &concat_titles {
        brightfield_render::axis::render_heading_at(
            &mut scene,
            ct.rect.x,
            ct.rect.y,
            brightfield_render::axis::plot_title_width(ct.rect.width),
            &ct.title,
            ink,
        );
    }

    let tile_0_internal_ms = per_tile.first().map_or(0.0, |t| t.total_ms);
    let (worst_tile_ms, worst_tile_id) = per_tile
        .iter()
        .max_by(|a, b| a.total_ms.total_cmp(&b.total_ms))
        .map_or_else(|| (0.0, String::new()), |t| (t.total_ms, t.tile_id.clone()));
    let timings = ComposeTimings {
        tile_0_internal_ms,
        worst_tile_ms,
        worst_tile_id,
        per_tile,
        duckdb_query_ms: 0.0,
        compose_ms: 0.0,
    };

    let title = spec.meta.as_ref().and_then(|m| m.title.clone());
    let description = spec.meta.as_ref().and_then(|m| m.description.clone());
    Ok(Composed {
        scene,
        bare: None,
        width,
        height,
        title,
        description,
        plots,
        params: param_controls(spec, inputs.session),
        intervals: interval_controls(spec, inputs.session),
        page_inputs,
        // Attached by the load path, which is the only place that holds the
        // ParseOutput. `compose_from_results` is also reached on every
        // re-present after an interaction, where re-deriving diagnostics from
        // the spec alone would silently lose the parse warnings. What is set here
        // is what this composition found itself, which `with_diagnostics` keeps
        // when the load's are put beside it (`a_repaint_says_a_crossed_format_once`).
        diagnostics: LoadDiagnostics::from_composition_with_checks(
            &composed_warnings,
            composed_checks,
        ),
        // Live-queried this very composition — no materialised run output is
        // being previewed, so no currency claim is made (or owed). A caller
        // previewing run output annotates with `with_run_state`, ingesting
        // from the run's contract.
        run_state: None,
        mark_faults,
        page_legends,
        // Attached by a live dashboard, which holds the selections.
        legend_acts: Vec::new(),
        mode,
        // Attached by the caller with `with_row_count`, at the call site
        // that still holds the `Session` a count is read from —
        // `compose_from_results` runs after `execute_all`, over batches
        // already fetched, and has no session to query.
        rows: None,
        timings,
    })
}

/// The note a plot owes when its categorical colour scale has more categories
/// than the palette has colours: the categories past the palette's next-to-last
/// colour share its last one, under one "Other". A plot that writes its own `colorRange` chose its
/// colours and gets no note (`an_explicit_colour_range_carries_no_note`). Fill and stroke are judged alike, and a plot that
/// colours both over the same categories gets the one note, as the caller keeps
/// a warning once.
fn repeated_colours(scales: &ScaleSet, written: &ColourOverride) -> Vec<ParseWarning> {
    if written.range.is_some() {
        return Vec::new();
    }
    [Channel::Fill, Channel::Stroke]
        .into_iter()
        .filter_map(|channel| match scales.get(channel)? {
            Scale::Colour {
                categories,
                palette,
            } if categories.len() > palette.len() => Some(ParseWarning::ColoursRepeat {
                categories: categories.len(),
                palette: palette.len(),
            }),
            _ => None,
        })
        .collect()
}

/// The warnings for a plot's tick formats that sit on an axis of the other kind:
/// a number format on a date axis, a date format on a number axis. A format of
/// either kind on an axis of names is no kind's to cross and is named by
/// [`inert_axis_instructions`], through [`tick_format_applies`].
///
/// Known here, where the data has typed the scales, and asked of
/// [`tick_format_crosses_axis`], the same judge the axis draws through, so a
/// format the axis drops for its kind is named here
/// (`a_format_of_the_other_kind_is_named_and_the_axis_draws_its_default_text`).
/// The axis then draws its default text, which is what the warning says.
fn crossed_tick_formats(
    node: &PlotNode,
    spec: &Spec,
    formats: &TickFormats,
    scales: &ScaleSet,
) -> Vec<ParseWarning> {
    // A plot with a map projection has no axis to cross: its x and y are planar
    // units, and a tick format on it is named once, by
    // [`inert_axis_instructions`], as an instruction the map drops.
    if !axis_keys_apply(scales) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (key, channel, format) in [
        ("xTickFormat", Channel::X, &formats.x),
        ("yTickFormat", Channel::Y, &formats.y),
    ] {
        let (Some(format), Some(scale)) = (format, scales.get(channel)) else {
            continue;
        };
        if !tick_format_crosses_axis(scale, format) {
            continue;
        }
        let Some(SpecValue::String(value)) = literal_attribute(node, &spec.params, key) else {
            continue;
        };
        out.push(ParseWarning::TickFormatOnWrongAxis {
            attribute: key.to_string(),
            value: value.clone(),
            format: match format {
                AxisFormat::Number(_) => "number",
                AxisFormat::Date(_) => "date",
            }
            .to_string(),
            axis: axis_kind(scale)
                .map_or("positional", AxisKind::word)
                .to_string(),
        });
    }
    out
}

/// The plot axis a scale channel is.
fn plot_axis(channel: Channel) -> PlotAxis {
    match channel {
        Channel::X => PlotAxis::X,
        _ => PlotAxis::Y,
    }
}

/// Resolved per-plot axis instructions checked against drawn scales.
struct PlotAxisSettings<'a> {
    ends: AxisEnds,
    axes: &'a AxesSettings,
    reverse: AxisReverse,
    written: &'a DomainReadings,
}

/// The warnings for a plot's axis instructions that the axis they meet does not
/// act on: `xZero`, `xNice` or `xTicks` (and the `y` of each) on an axis that
/// does not follow it, `xTickFormat` (and `yTickFormat`) of either kind on an
/// axis of names, and any x or y axis instruction (`xZero`, `xNice`, `xTicks`,
/// `xTickFormat`, `xGrid`, `xReverse`, the bare `grid`) on a plot with a map
/// projection, whose x and y are no axis.
///
/// Known here, where the data has typed the scales, and asked of the judges the
/// draw goes through ([`axis_ends_apply`], [`tick_count_applies`],
/// [`tick_format_applies`], [`axis_keys_apply`]), so an instruction the draw
/// drops is an instruction that was named
/// (`an_instruction_an_axis_takes_none_of_is_named_and_the_plot_draws_without_it`,
/// `a_tick_format_on_an_axis_of_names_is_named_and_the_names_are_drawn`,
/// `a_projected_plots_axis_keys_are_named_and_the_map_draws_without_them`).
/// A key set to `false`, or to a value the resolvers read as no request, is no
/// instruction and says nothing. A plot with a projection says each key once,
/// as changing nothing on a plot with a map projection, and says nothing of the
/// kind of axis the key landed on, since there is none.
fn inert_axis_instructions(
    plot: Option<&str>,
    node: &PlotNode,
    spec: &Spec,
    settings: &PlotAxisSettings<'_>,
    scales: &ScaleSet,
) -> Vec<ParseWarning> {
    let projected = !axis_keys_apply(scales);
    let PlotAxisSettings {
        ends,
        axes,
        reverse,
        written,
    } = *settings;
    // A list of ticks is drawn on any axis and is named only under a projection,
    // where there is none.
    let ticks_asked = |ticks: &Option<AxisTicks>| match ticks {
        Some(AxisTicks::Count(_)) => true,
        Some(AxisTicks::Values(_)) => projected,
        None => false,
    };
    // `grid` and `xGrid` are no instruction unless they ask for gridlines.
    let grid_asked =
        |key: &str| literal_attribute(node, &spec.params, key).and_then(grid_switch) == Some(true);
    let mut out = Vec::new();
    // A listed domain this plot's axis does not take, named once however many
    // axes `xyDomain` landed it on, as the spec's own refusal is.
    let mut unread_lists: Vec<(&str, &str)> = Vec::new();
    for (channel, zero, nice, ticks, format, grid, reversed) in [
        (
            Channel::X,
            ("xZero", ends.x.zero),
            ("xNice", ends.x.nice),
            ("xTicks", ticks_asked(&axes.x.ticks)),
            ("xTickFormat", axes.x.tick_format.is_some()),
            ("xGrid", grid_asked("xGrid")),
            ("xReverse", reverse.x),
        ),
        (
            Channel::Y,
            ("yZero", ends.y.zero),
            ("yNice", ends.y.nice),
            ("yTicks", ticks_asked(&axes.y.ticks)),
            ("yTickFormat", axes.y.tick_format.is_some()),
            ("yGrid", grid_asked("yGrid")),
            ("yReverse", reverse.y),
        ),
    ] {
        // A list of categories orders a band and nothing else: on any other
        // axis it is a domain that is not two numbers, and is named as one. An
        // axis with no scale (a layer that drew no rows) has no kind to judge
        // it against, and says nothing, as two numbers there do.
        if let (DomainReading::Categories { key, value, .. }, Some(scale)) =
            (written.axis(plot_axis(channel)), scales.get(channel))
        {
            let taken =
                !projected && written_domain_applies(written.axis(plot_axis(channel)), scale);
            if !taken && !unread_lists.contains(&(*key, value.as_str())) {
                unread_lists.push((key, value));
                out.push(ParseWarning::UnreadAxisEnds {
                    attribute: (*key).to_string(),
                    value: value.clone(),
                    plot: plot.map(str::to_string),
                });
            }
        }
        if projected {
            for (key, set) in [zero, nice, ticks, format, grid, reversed] {
                if set {
                    out.push(ParseWarning::AxisAttributeUnderProjection {
                        attribute: key.to_string(),
                        plot: plot.map(str::to_string),
                    });
                }
            }
        } else if let Some((scale, axis)) = scales
            .get(channel)
            .and_then(|scale| Some((scale, axis_scale_word(scale)?)))
        {
            // Two numbers written as this axis's ends: they fix a linear, log
            // or symlog axis, and on any other kind they have no effect, which
            // is named as `xZero` is on the same axis. Where they do fix the
            // ends, `xZero` and `xNice` have no effect beside them.
            let ends_fixed = match written.axis(plot_axis(channel)) {
                reading @ DomainReading::Ends { key, lo, hi } => {
                    // Two numbers on a band of numbers are its two categories,
                    // which fix no ends for `xZero` or `xNice` to yield to.
                    if !written_domain_applies(reading, scale) {
                        out.push(ParseWarning::AxisAttributeOnWrongAxis {
                            attribute: (*key).to_string(),
                            plot: plot.map(str::to_string),
                            axis: axis.to_string(),
                        });
                    }
                    // A log axis takes no ends through zero, which the draw leaves
                    // through the same judge: the axis runs over its rows.
                    let applies = written_ends_apply(scale);
                    let refused = applies
                        && matches!(scale, brightfield_render::scale::Scale::Log { .. })
                        && brightfield_render::scale::log_ends_refused(*lo);
                    if refused {
                        out.push(ParseWarning::AxisEndsThroughZeroOnLog {
                            attribute: (*key).to_string(),
                            value: format!("[{lo}, {hi}]"),
                            plot: plot.map(str::to_string),
                        });
                    }
                    applies && !refused
                }
                DomainReading::Absent
                | DomainReading::Refused { .. }
                | DomainReading::Categories { .. } => false,
            };
            for (key, set, applies) in [
                (zero.0, zero.1, axis_ends_apply(scale)),
                (nice.0, nice.1, axis_ends_apply(scale)),
                (ticks.0, ticks.1, tick_count_applies(scale)),
                (format.0, format.1, tick_format_applies(scale)),
            ] {
                if !set {
                    continue;
                }
                if ends_fixed && matches!(key, "xZero" | "xNice" | "yZero" | "yNice") {
                    out.push(ParseWarning::AxisEndsOnFixedAxis {
                        attribute: key.to_string(),
                        plot: plot.map(str::to_string),
                    });
                } else if !applies {
                    out.push(ParseWarning::AxisAttributeOnWrongAxis {
                        attribute: key.to_string(),
                        plot: plot.map(str::to_string),
                        axis: axis.to_string(),
                    });
                }
            }
        }
    }
    if projected && grid_asked("grid") {
        out.push(ParseWarning::AxisAttributeUnderProjection {
            attribute: "grid".to_string(),
            plot: plot.map(str::to_string),
        });
    }
    out
}

/// Format an axis end for check copy: trim trailing `.0` on whole numbers.
fn format_check_end(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{v:.0}")
    } else {
        format!("{v}")
    }
}

/// Format an RGBA colour as `#rrggbb` when a written colour string is absent.
fn rgba_hex(c: [f32; 4]) -> String {
    let ch = |v: f32| -> u8 { (v.clamp(0.0, 1.0) * 255.0).round() as u8 };
    format!("#{:02x}{:02x}{:02x}", ch(c[0]), ch(c[1]), ch(c[2]))
}

/// Strong-evidence chart quality check: a zero-baseline mark (`barX`/`barY`,
/// `areaX`/`areaY`, `rectX`/`rectY`) drawn with `log`/`symlog` or a fixed
/// numeric domain omitting zero on its value axis.
///
/// Inspects the resolved scale kind and spec-written `DomainReadings`, so pan
/// and zoom gestures on a bar chart do not raise this check
/// (`pan_or_zoom_on_a_bar_chart_does_not_raise_zero_baseline_check`).
///
/// `chart` is the chart's label from `chart_label`, and `None` for a file's
/// one unnamed chart, which the line calls "This chart". The line names the
/// axis as a reader sees it, calls the marks on it bars or filled areas as
/// [`BaselineShape`] reads them, and gives a remedy in the chart shelf; the
/// key it is about stays in the diagnostic's `wire_name`.
fn zero_baseline_checks(
    chart: Option<&str>,
    plot_marks: &[MarkKind],
    written: &DomainReadings,
    scales: &ScaleSet,
) -> Vec<Diagnostic> {
    if !axis_keys_apply(scales) {
        return Vec::new();
    }
    let checks_x = plot_marks
        .iter()
        .any(|&kind| zero_baseline_channel_for(kind) == Some(Channel::X));
    let checks_y = plot_marks
        .iter()
        .any(|&kind| zero_baseline_channel_for(kind) == Some(Channel::Y));
    let mut out = Vec::new();
    for (channel, scale_key, applies) in [
        (Channel::X, "xScale", checks_x),
        (Channel::Y, "yScale", checks_y),
    ] {
        if !applies {
            continue;
        }
        let Some(scale) = scales.get(channel) else {
            continue;
        };
        let bent = match scale {
            Scale::Log { .. } => Some("log"),
            Scale::Symlog { .. } => Some("symlog"),
            Scale::Pow { tuning, .. } if tuning.exponent != 1.0 => Some("power"),
            _ => None,
        };
        match bent {
            Some(word) => {
                out.push(Diagnostic::check(
                    CheckRule::ZeroBaseline,
                    "plot",
                    scale_key,
                    format!(
                        "{} uses a {word} scale on its {} axis, where {} cannot be compared \
                         proportionally. Switch the axis scale to linear in the chart shelf.",
                        chart.unwrap_or("This chart"),
                        axis_side(channel),
                        BaselineShape::on(plot_marks, channel).compared(),
                    ),
                ));
            }
            None => {
                if let reading @ DomainReading::Ends { key, lo, hi } =
                    written.axis(plot_axis(channel))
                {
                    if written_domain_applies(reading, scale) && written_ends_apply(scale) {
                        let (min, max) = (lo.min(*hi), lo.max(*hi));
                        if min > 0.0 || max < 0.0 {
                            // The end nearest zero is the one a bar is cut at:
                            // the start of a range above zero and the end of
                            // one below it.
                            let (verb, end) = if max < 0.0 {
                                ("ends", max)
                            } else {
                                ("starts", min)
                            };
                            let side = axis_side(channel);
                            let opening = match chart {
                                Some(name) => format!("{name} {verb} its {side} axis"),
                                None => format!("This chart's {side} axis {verb}"),
                            };
                            let extent = BaselineShape::on(plot_marks, channel).extent(channel);
                            out.push(Diagnostic::check(
                                CheckRule::ZeroBaseline,
                                "plot",
                                *key,
                                format!(
                                    "{opening} at {} instead of 0, which can exaggerate \
                                     differences in {extent}. Clear the axis range in the chart \
                                     shelf to include zero.",
                                    format_check_end(end),
                                ),
                            ));
                        }
                    }
                }
            }
        }
    }
    out
}

/// What a zero-baseline check line calls the marks that measure from zero on
/// one axis: bars (`barX`/`barY` and the `rectX`/`rectY` of a histogram),
/// filled areas (`areaX`/`areaY`), or both when a chart layers them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BaselineShape {
    Bars,
    Areas,
    Both,
}

impl BaselineShape {
    /// The shape of the marks in `plot_marks` whose value axis is `channel`.
    fn on(plot_marks: &[MarkKind], channel: Channel) -> Self {
        let (mut bars, mut areas) = (false, false);
        for &kind in plot_marks {
            if zero_baseline_channel_for(kind) == Some(channel) {
                if matches!(kind, MarkKind::AreaX | MarkKind::AreaY) {
                    areas = true;
                } else {
                    bars = true;
                }
            }
        }
        match (bars, areas) {
            (true, true) => Self::Both,
            (false, true) => Self::Areas,
            _ => Self::Bars,
        }
    }

    /// What a non-linear scale leaves a reader unable to compare.
    fn compared(self) -> &'static str {
        match self {
            Self::Bars => "bar lengths",
            Self::Areas => "filled areas",
            Self::Both => "bars and filled areas",
        }
    }

    /// What a range without zero exaggerates, measured along `channel`.
    fn extent(self, channel: Channel) -> &'static str {
        match (self, channel == Channel::X) {
            (Self::Bars, true) => "bar length",
            (Self::Bars, false) => "bar height",
            (Self::Areas, true) => "the filled area's width",
            (Self::Areas, false) => "the filled area's height",
            (Self::Both, _) => "the size of the bars and filled areas",
        }
    }
}

/// The side of the chart a positional channel's axis runs along, as a reader
/// names it.
fn axis_side(channel: Channel) -> &'static str {
    if channel == Channel::X {
        "horizontal"
    } else {
        "vertical"
    }
}

/// Strong-evidence chart quality check: an analyst-supplied `colorRange` that
/// fails Machado 2009 protan/deutan colour-vision simulation below
/// [`meridian_design::validate::CVD_TARGET`].
///
/// Exempts plots with no custom `colorRange`, Brightfield's Harbour categorical
/// palette (light or dark), and Brightfield's own blue-red diverging pair.
/// Categorical (`Scale::Colour`) and stepped (`Scale::Quantized`) scales test
/// every adjacent pair plus every pair among the first four colours (matching
/// the house palette gate); continuous and diverging ramps test their outer
/// endpoints so smooth multi-stop ramps never false-alarm. Emits at most one
/// finding per plot naming the worst failing pair by its places in the palette
/// and its colours. A ramp's remedy is the chart shelf's scheme row. A colour
/// that paints names has no remedy there, since the shelf marks that row as
/// not applying to it, so its line says to change one of the two colours or
/// remove the custom colours and names the key the file writes them under.
/// `chart` is as [`zero_baseline_checks`] takes it.
fn red_green_palette_checks(
    chart: Option<&str>,
    node: &PlotNode,
    spec: &Spec,
    colour_override: &ColourOverride,
    scales: &ScaleSet,
) -> Vec<Diagnostic> {
    let Some(range) = colour_override.range.as_deref() else {
        return Vec::new();
    };
    if range.len() < 2 || is_harbour_palette(range) || is_own_diverging_range(range) {
        return Vec::new();
    }

    // Match the exact channels and scale kinds where `apply_colour_override`
    // actually draws `colour_override.range`: Fill first, falling back to Stroke.
    let mut discrete: Option<bool> = None;
    let mut paints_names = false;
    for ch in [Channel::Fill, Channel::Stroke] {
        let Some(scale) = scales.get(ch) else {
            continue;
        };
        let ignored_ramp = colour_override.categorical_only && ch == Channel::Fill;
        match scale {
            Scale::Colour { .. } => {
                discrete = Some(true);
                paints_names = true;
                break;
            }
            Scale::Quantized { .. } if !ignored_ramp => {
                discrete = Some(true);
                break;
            }
            Scale::Sequential { .. }
            | Scale::LogSequential { .. }
            | Scale::Ramp(_)
            | Scale::Diverging { .. }
            | Scale::Quantile { .. }
                if !ignored_ramp =>
            {
                discrete = Some(false);
                break;
            }
            _ => {}
        }
    }
    let Some(is_discrete) = discrete else {
        return Vec::new();
    };

    let rgbas: Vec<meridian_design::Rgba> = range
        .iter()
        .map(|c| meridian_design::Rgba::new(c[0], c[1], c[2], c[3]))
        .collect();
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    if is_discrete {
        for i in 0..rgbas.len() - 1 {
            pairs.push((i, i + 1));
        }
        let first_four = rgbas.len().min(4);
        for i in 0..first_four {
            for j in i + 1..first_four {
                if !pairs.contains(&(i, j)) {
                    pairs.push((i, j));
                }
            }
        }
    } else {
        pairs.push((0, rgbas.len() - 1));
    }

    let mut worst: Option<(usize, usize, f64)> = None;
    for (i, j) in pairs {
        let d = meridian_design::validate::delta_e_cvd(rgbas[i], rgbas[j]);
        if d < meridian_design::validate::CVD_TARGET && worst.is_none_or(|(_, _, prev)| d < prev) {
            worst = Some((i, j, d));
        }
    }
    let Some((i, j, _)) = worst else {
        return Vec::new();
    };

    let names = resolve_colour_range(node, &spec.params);
    let label_at = |idx: usize| -> String {
        names
            .as_ref()
            .and_then(|ns| ns.get(idx))
            .map(|s| (*s).to_string())
            .unwrap_or_else(|| rgba_hex(range[idx]))
    };
    let remedy = if paints_names {
        "Change one of them, or remove the custom colours (`colorRange`) from the chart's file \
         to use Brightfield's default colours."
    } else {
        "Pick a colour-blind-safe palette in the chart shelf."
    };
    vec![Diagnostic::check(
        CheckRule::RedGreenPalette,
        "plot",
        "colorRange",
        format!(
            "{} {} ({}) and {} ({}) look too similar with red-green colour blindness. {remedy}",
            match chart {
                Some(name) => format!("In {name}, colours"),
                None => "Colours".to_string(),
            },
            i + 1,
            label_at(i),
            j + 1,
            label_at(j),
        ),
    )]
}

/// The opacity options `maps` read from a column and scale to the range of the
/// rows drawn, by their names in the file: a sample would move each. A plot
/// that writes `opacityDomain` holds its options to those two ends and is
/// left out, as
/// `sampling_an_opacity_column_is_refused_unless_the_plot_writes_its_ends`
/// holds.
fn opacity_options_from_columns<'a>(
    maps: impl Iterator<Item = &'a ChannelMap> + Clone,
) -> Vec<&'static str> {
    let from_column = |option: &Option<brightfield_spec::layout::NumberOrColumn>| {
        option.as_ref().is_some_and(|o| o.column().is_some())
    };
    let maps = maps.filter(|map| map.opacity_scale().domain().is_none());
    let mut options = Vec::new();
    if maps.clone().any(|map| map.opacity_column().is_some()) {
        options.push("opacity");
    }
    if maps
        .clone()
        .any(|map| from_column(&map.style().fill_opacity))
    {
        options.push("fillOpacity");
    }
    if maps
        .clone()
        .any(|map| from_column(&map.style().stroke_opacity))
    {
        options.push("strokeOpacity");
    }
    options
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use brightfield_spec::{parse_spec, Format};

    // --- Drawing every materialised chunk (the row-per-mark fix) -----------

    /// A one-mark dot spec whose inline data is irrelevant — these tests feed
    /// the execution results directly, so `compose_from_results` never queries.
    pub(in crate::pipeline) const DOT_SPEC: &str = r#"
data:
  t:
    - { x: 0, y: 0 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;

    fn xy_batch(xs: Vec<f64>, ys: Vec<f64>) -> RecordBatch {
        use arrow::array::Float64Array;
        use arrow::datatypes::{DataType, Field, Schema};
        use std::sync::Arc;
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(xs)),
                Arc::new(Float64Array::from(ys)),
            ],
        )
        .unwrap()
    }

    /// Two chunks that, between them, span more than one DuckDB vector
    /// (>2048 rows). The FIRST chunk already carries the domain endpoints (0
    /// and 100 on both axes), so the inferred scales — and therefore the grid
    /// and axis ink — are byte-identical whether the composite sees only the
    /// first chunk or both. That pins every non-mark path constant, so a
    /// path-count DIFFERENCE between the two composites is exactly the extra
    /// dots drawn.
    fn two_chunk_dot_results(
        first_rows: usize,
        second_rows: usize,
    ) -> (Vec<Result<Vec<RecordBatch>, EngineError>>, usize) {
        let first_x: Vec<f64> = (0..first_rows).map(|i| (i % 101) as f64).collect();
        let first_y: Vec<f64> = (0..first_rows).map(|i| (i % 101) as f64).collect();
        let first = xy_batch(first_x, first_y);
        // Second chunk stays strictly inside [0, 100] so it cannot widen the
        // domain — every value is the midpoint.
        let second = xy_batch(vec![50.0; second_rows], vec![50.0; second_rows]);
        let total = first_rows + second_rows;
        (vec![Ok(vec![first, second])], total)
    }

    /// A row-per-mark chart over more than one ~2048-row chunk draws EVERY
    /// materialised row, not just the first chunk. Proven two ways: the whole
    /// materialisation composites to strictly more mark ink than the first
    /// chunk alone, by exactly the dropped-row count; and chunking is
    /// invisible — one 3052-row batch draws identically to 2000 + 1052.
    #[test]
    fn a_chart_over_2048_rows_draws_every_materialised_row() {
        use brightfield_render::mark::count_scene_paths;
        let spec = parse_spec(DOT_SPEC, Format::Yaml).expect("parse").spec;

        let first_rows = 2000;
        let second_rows = 1052;
        let materialised = first_rows + second_rows;
        assert!(
            materialised > 2048,
            "the fixture must exceed one DuckDB vector"
        );

        // The whole materialisation vs the first chunk only (what the old code
        // drew). Domains are pinned equal, so the frame ink is identical and
        // the path-count delta is purely the extra dots.
        let (full_results, total) = two_chunk_dot_results(first_rows, second_rows);
        assert_eq!(total, materialised);
        let extents = ViewExtents::new();
        let inputs = ComposeInputs {
            facts: &[],
            extents: &extents,
            beyond_frame: &[],
            viewport: Rect::zero(),
            mode: Mode::Light,
            session: None,
            plot_placements: None,
            mark_query_ms: &[],
            pictures: Default::default(),
            unselected: &[],
        };
        let full = compose_from_results(
            &spec,
            full_results,
            &inputs,
            &mut PlotPins::new(),
            &mut None,
        )
        .expect("compose full");

        let first_only: Vec<Result<Vec<RecordBatch>, EngineError>> = vec![Ok(vec![xy_batch(
            (0..first_rows).map(|i| (i % 101) as f64).collect(),
            (0..first_rows).map(|i| (i % 101) as f64).collect(),
        )])];
        let first =
            compose_from_results(&spec, first_only, &inputs, &mut PlotPins::new(), &mut None)
                .expect("compose first");

        let drawn_delta = count_scene_paths(&full.scene) - count_scene_paths(&first.scene);
        assert_eq!(
            drawn_delta, second_rows,
            "the composite drew exactly the rows the first-chunk cap used to drop"
        );

        // Chunking is invisible: one batch of all rows draws the same as two.
        let single: Vec<Result<Vec<RecordBatch>, EngineError>> = vec![Ok(vec![xy_batch(
            (0..materialised).map(|i| (i % 101) as f64).collect(),
            (0..materialised).map(|i| (i % 101) as f64).collect(),
        )])];
        let single = compose_from_results(&spec, single, &inputs, &mut PlotPins::new(), &mut None)
            .expect("compose single");
        assert_eq!(
            count_scene_paths(&full.scene),
            count_scene_paths(&single.scene),
            "a chart draws the same whether its rows arrive in one chunk or many"
        );
    }

    /// Hitting a real assembly limit — a mark's chunks whose schemas disagree —
    /// fails the compose loudly, by NAME, naming the mark, instead of silently
    /// drawing only the first chunk.
    #[test]
    fn an_unassemblable_mark_fails_loudly_by_name() {
        use arrow::array::{Float64Array, Int64Array};
        use arrow::datatypes::{DataType, Field, Schema};
        use std::sync::Arc;
        let parsed = parse_spec(DOT_SPEC, Format::Yaml).expect("parse");
        let spec = parsed.spec;

        let int_schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Int64, false),
            Field::new("y", DataType::Int64, false),
        ]));
        let a = RecordBatch::try_new(
            int_schema,
            vec![
                Arc::new(Int64Array::from(vec![1_i64, 2])),
                Arc::new(Int64Array::from(vec![1_i64, 2])),
            ],
        )
        .unwrap();
        // Same column names, a different x type — the chunks cannot concatenate.
        let drift_schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Int64, false),
        ]));
        let b = RecordBatch::try_new(
            drift_schema,
            vec![
                Arc::new(Float64Array::from(vec![3.0_f64])),
                Arc::new(Int64Array::from(vec![3_i64])),
            ],
        )
        .unwrap();

        let results: Vec<Result<Vec<RecordBatch>, EngineError>> = vec![Ok(vec![a, b])];
        // `.err()` rather than `.expect_err()` — `Composed` is deliberately not
        // `Debug` (it holds a Vello scene), so we inspect the error side directly.
        let extents = ViewExtents::new();
        let err = compose_from_results(
            &spec,
            results,
            &ComposeInputs {
                facts: &[],
                extents: &extents,
                beyond_frame: &[],
                viewport: Rect::zero(),
                mode: Mode::Light,
                session: None,
                plot_placements: None,
                mark_query_ms: &[],
                pictures: Default::default(),
                unselected: &[],
            },
            &mut PlotPins::new(),
            &mut None,
        )
        .err()
        .expect("must fail loudly");
        assert!(err.contains("mark 0"), "the failure names the mark: {err}");
        assert!(
            err.contains("batch-assembly limit"),
            "the failure names the limit: {err}"
        );
    }
}
