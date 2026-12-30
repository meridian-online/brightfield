//! Scene builder — orchestrates data -> scales -> marks + axes + legend
//! into a single vello::Scene.

mod facet;
mod tuned;

use arrow::array::ArrayRef;
use arrow::datatypes::DataType;
use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::{
    AxisEnd, AxisEnds, AxisReverse, GridLines, TickCounts, TickFormats,
};
use brightfield_spec::vocab::MarkKind;
use kurbo::{Affine, BezPath, Circle, Rect, RoundedRect, Stroke};
use peniko::Fill;
use vello::Scene;

use crate::axis::{
    axis_kind, compute_ticks, compute_ticks_formatted, nice_linear_domain, render_plot_title,
    render_x_axis, render_x_axis_with_reserves, render_y_axis_with_options,
    render_y_axis_with_reserves, y_title_right_edge, y_title_top_bound, AxisKind, PlotAxes,
    YAxisOptions,
};
use crate::channel::{AxisMarkKind, Channel, ChannelMap, ImplicitAxisState};
use crate::facet::{missing_split_column, FacetGrid};
use crate::grid::{render_x_grid, render_y_grid};
use crate::ink::ChartInk;
use crate::layout::ChartLayout;
use crate::legend::render_colour_legend;
use crate::mark::{render_axis_mark_on_panel, HighlightState, MarkRenderer};
use crate::past_ends::{axis_count_reserves, count_rows_past, PastEnds};
use crate::sample_notice::{render_sample_notice, SampleFact};
use crate::scale::{
    apply_colour_override, apply_colour_pin, apply_pinned_domains, as_scale_type, infer_scales_in,
    infer_scales_multi_in, log_ends_refused, order_categories, written_ends_apply, ColourOverride,
    PinnedDomain, PinnedDomains, Scale, ScaleSet, ViewExtent,
};
use crate::title::ResolvedTitles;
use tuned::apply_axis_tuning;

/// Fill the full chart area with the mode's chart surface
/// ([`ChartInk::background`]). Must be the first geometry added to the scene so
/// grid, marks, axes and legend composite on top.
///
/// Without it the scene renders onto transparency, which a PNG export shows as
/// a black/checkerboard backdrop and which makes a working chart look broken.
/// It used to be a `const` bound to `chrome::INK_LIGHT.surface`, which is why a
/// dark window held a white slab exactly the size of the chart.
fn render_background(scene: &mut Scene, layout: &ChartLayout, ink: ChartInk) {
    let rect = Rect::new(0.0, 0.0, layout.width, layout.height);
    scene.fill(Fill::NonZero, Affine::IDENTITY, ink.background, None, &rect);
}

/// Input data for building a chart scene.
pub struct ChartData<'a> {
    /// The Arrow record batch containing the data.
    pub batch: &'a RecordBatch,
    /// The channel map (encoding channels -> column names).
    pub channel_map: &'a ChannelMap,
    /// The mark renderer to use.
    pub renderer: &'a dyn MarkRenderer,
    /// Chart layout (dimensions and margins).
    pub layout: ChartLayout,
    /// Optional view extent override for pan/zoom navigation.
    /// When `Some`, scale domains are overridden to the specified range.
    /// When `None`, the full data-inferred domain is used.
    pub view_extent: Option<&'a ViewExtent>,
    /// Optional highlight state for per-row dim/emphasis.
    /// When `Some`, matching rows render at full alpha; non-matching rows are dimmed.
    pub highlight: Option<&'a HighlightState>,
    /// `Some` when this mark's rows came back through a pushed-down sample —
    /// what was drawn, and what it was drawn out of.
    ///
    /// Its only job here is to make the plot say so: a plot with any sampled
    /// entry draws [`render_sample_notice`] into its own scene.
    ///
    /// Any path that rebuilds a `ChartData` after a gesture owes it forward.
    /// Dropping it there would erase the notice on the first brush and leave a
    /// sampled picture looking complete — which is the failure this whole
    /// mechanism exists to prevent, so it is worth stating as an obligation
    /// rather than an implementation detail. `LiveDashboard::present` is the
    /// one path that does so today, and a test drives a brush through it.
    pub sample: Option<SampleFact>,
    /// `true` when the plot's navigation extent could **not** be pushed into
    /// this mark's query — it is still drawn from the whole column while the
    /// frame around it says otherwise.
    ///
    /// The mark then makes a quantitative claim about rows that are not on
    /// screen, and its drawing, clipped at the frame edge, looks exactly like
    /// one that rescoped. Setting this makes the renderer say so in ink; see
    /// [`MarkRenderer::render_beyond_frame`].
    ///
    /// The fact comes from `Session::declined_navigation` — the one detection,
    /// resolved against the very plan the emitter ran. It is deliberately never
    /// re-derived here from the batch's own extents: a second answer to the
    /// same question is how two answers start disagreeing.
    pub beyond_frame: bool,
}

/// Draw one mark layer, on whichever of the renderer's two entry points its
/// relationship to the frame calls for.
///
/// One function rather than an `if` at each of the two builders, so a third
/// builder cannot quietly acquire the un-navigated behaviour for both cases.
fn render_entry(scene: &mut Scene, entry: &ChartData<'_>, scales: &ScaleSet) {
    // A mark the plot's projection leaves undrawable draws nothing at all. Its
    // columns are degrees and these axes are in the projection's planar units,
    // so placing it would lay a second coordinate system over the first — a
    // wrong picture rather than a missing one, and a reader has no way to tell.
    // `ParseWarning::MarkCannotProject` is what says so out loud. The guard is
    // here, in the one function both scene builders draw a layer through, for
    // the reason the `beyond_frame` branch below is: a third builder cannot
    // quietly acquire the wrong half.
    if entry.channel_map.mark_projection().is_undrawable() {
        return;
    }
    // Drawn whole, a layer split by a column its data lacks would read as one
    // the file left out of the split. Blank, it is named by `why_drew_nothing`.
    if missing_split_column(entry.batch, entry.channel_map.facets()).is_some() {
        return;
    }
    let mut draw =
        |batch: &RecordBatch, channel_map: &ChannelMap, highlight: Option<&HighlightState>| {
            if entry.beyond_frame {
                entry
                    .renderer
                    .render_beyond_frame(scene, batch, channel_map, scales, highlight);
            } else {
                entry
                    .renderer
                    .render(scene, batch, channel_map, scales, highlight);
            }
        };
    match crate::mark::filter_rows_for_mark(entry.batch, entry.channel_map) {
        crate::mark::MarkFilterRows::Unfiltered => {
            draw(entry.batch, entry.channel_map, entry.highlight);
        }
        crate::mark::MarkFilterRows::MissingColumn(_) => {}
        crate::mark::MarkFilterRows::Filtered { batch, rows } => {
            if rows.is_empty() {
                return;
            }
            // Hold the opacity column's range over every row before dropping
            // filtered-out rows, so scales still cover every row.
            let channel_map = crate::mark::hold_opacity_ranges(entry.channel_map, entry.batch);
            let remapped = channel_map.with_rows(&rows);
            let channel_map = remapped.as_ref().unwrap_or(&channel_map);
            let highlight = entry.highlight.map(|held| {
                let lit: Vec<bool> = rows.iter().map(|&row| (held.predicate)(row)).collect();
                HighlightState {
                    predicate: Box::new(move |i| lit.get(i).copied().unwrap_or(true)),
                    otherwise: held.otherwise.clone(),
                }
            });
            draw(&batch, channel_map, highlight.as_ref());
        }
    }
}

/// Build a complete chart scene from data and configuration.
///
/// Orchestrates: infer scales -> render grid -> render marks -> render axes -> render legend.
/// Returns the scene and the inferred scales (for interaction coordinate mapping).
/// Override a scale's domain with the given min/max values.
/// Only applies to continuous scales. Band and Colour are returned unchanged, as
/// is a log scale over ends that reach zero, where it has no place.
fn override_scale_domain(scale: &Scale, new_min: f64, new_max: f64) -> Scale {
    match scale {
        Scale::Log { .. } if log_ends_refused(new_min) => scale.clone(),
        Scale::Time {
            range_start,
            range_end,
            tuning,
            ..
        } => Scale::Time {
            domain_min_us: new_min as i64,
            domain_max_us: new_max as i64,
            range_start: *range_start,
            range_end: *range_end,
            tuning: *tuning,
        },
        // Band and Colour scales are not navigable: the domain is unchanged.
        other => other.with_number_domain(new_min, new_max),
    }
}

/// Plot-area rectangle in pixel coordinates, used to clip mark geometry so it
/// can't spill onto the axes or margins.
fn plot_area_rect(layout: &ChartLayout) -> Rect {
    Rect::new(
        layout.plot_x_start(),
        layout.plot_y_start(),
        layout.plot_x_end(),
        layout.plot_y_end(),
    )
}

/// Extend a linear or power scale's domain to include zero, so e.g. bars
/// baseline on the axis instead of extrapolating off the plot. Any other scale
/// is unchanged.
fn extend_domain_to_zero(scale: &Scale) -> Scale {
    match (scale, scale.number_domain()) {
        (Scale::Linear { .. } | Scale::Pow { .. }, Some((lo, hi))) => {
            scale.with_number_domain(lo.min(0.0), hi.max(0.0))
        }
        _ => scale.clone(),
    }
}

/// Build a chart scene from one mark, on `ink`'s canvas.
///
/// The ink is a parameter of the PLOT rather than a field of [`ChartData`], and
/// that is deliberate: a `ChartData` is one mark layer, several of them share
/// one plot, and a per-layer mode is a state in which two marks in the same
/// frame could disagree about which mode they are in. There is exactly one
/// answer per plot, so it is passed once per plot.
pub fn build_chart_scene(data: &ChartData<'_>, ink: ChartInk) -> (Scene, ScaleSet) {
    let mut scene = Scene::new();
    render_background(&mut scene, &data.layout, ink);

    let mut scales = infer_scales_in(
        data.batch,
        data.channel_map,
        data.layout.x_range(),
        data.layout.y_range(),
        ink,
    );
    // Record the un-inset plot frame so `frameAnchor` labels stay aligned with
    // the plot frame rather than shifting inward with scale insets.
    scales.set_plot_frame((
        data.layout.plot_x_start(),
        data.layout.plot_x_end(),
        data.layout.plot_y_start(),
        data.layout.plot_y_end(),
    ));
    scales.set_tile_width(data.layout.width);
    if let Some(extent) = data.view_extent {
        scales.set_view_extent_axes(extent.x.is_some(), extent.y.is_some());
    }

    // Let the mark contribute positional scales generic column inference can't
    // supply (regression's x/y extents, 1D-density's perpendicular axis). A mark
    // the projection leaves undrawable contributes no domain, for the reason
    // `render_entry` above declines to draw it.
    if !data.channel_map.mark_projection().is_undrawable() {
        data.renderer.augment_scales(
            &mut scales,
            data.batch,
            data.channel_map,
            data.layout.x_range(),
            data.layout.y_range(),
        );
    }
    show_the_globe(&mut scales, &[data]);
    apply_axis_tuning(&mut scales, &[data]);

    // Anchor the value axis at zero for marks that need it (e.g. bars), so the
    // baseline lands on the axis rather than extrapolating off the plot. Applied
    // before any view-extent override so an explicit pan/zoom still wins.
    if let Some(ch) = data
        .renderer
        .zero_baseline_channel_for_map(data.channel_map)
    {
        if let Some(scale) = scales.get(ch) {
            let zeroed = extend_domain_to_zero(scale);
            scales.insert(ch, zeroed);
        }
    }

    // Apply view extent override for pan/zoom navigation.
    if let Some(extent) = data.view_extent {
        if let Some((x_min, x_max)) = extent.x {
            if let Some(x_scale) = scales.get(Channel::X) {
                let overridden = override_scale_domain(x_scale, x_min, x_max);
                scales.insert(Channel::X, overridden);
            }
        }
        if let Some((y_min, y_max)) = extent.y {
            if let Some(y_scale) = scales.get(Channel::Y) {
                let overridden = override_scale_domain(y_scale, y_min, y_max);
                scales.insert(Channel::Y, overridden);
            }
        }
        if extent.x.is_some() || extent.y.is_some() {
            scales.set_navigated_axes(extent.x.is_some(), extent.y.is_some());
        }
    }

    // A frame-suppressing mark (geo) drops the grid + axes (geo).
    let suppress_frame = data.renderer.suppresses_frame(data.channel_map);

    // Grid lines (behind marks).
    if !suppress_frame {
        if let Some(x_scale) = scales.get(Channel::X) {
            let x_ticks = compute_ticks(x_scale, 5);
            render_x_grid(&mut scene, &data.layout, &x_ticks, ink);
        }
        if let Some(y_scale) = scales.get(Channel::Y) {
            let y_ticks = compute_ticks(y_scale, 5);
            render_y_grid(&mut scene, &data.layout, &y_ticks, ink);
        }
    }

    // A projected plot's graticule, as `draw_multi_mark_scene` draws it.
    let graticule = plot_graticule(&scales, &[data]);

    // Marks, clipped to the plot area (or the full chart rect for frame-anchored
    // annotations and `frame` marks whose border sits on the plot edge).
    let mark_clip = if data.channel_map.frame_anchor().is_some() || !data.renderer.clips_to_plot() {
        Rect::new(0.0, 0.0, data.layout.width, data.layout.height)
    } else {
        plot_area_rect(&data.layout)
    };
    scene.push_clip_layer(Fill::NonZero, Affine::IDENTITY, &mark_clip);
    if let Some((graticule, true)) = &graticule {
        graticule.stroke(&mut scene, ink.grid);
    }
    render_entry(&mut scene, data, &scales);
    scene.pop_layer();

    // Axes (on top of grid/marks). The legacy single-mark path carries no
    // titles — the titled path is the multi-mark builder below.
    if !suppress_frame {
        if let Some(x_scale) = scales.get(Channel::X) {
            let x_ticks = compute_ticks(x_scale, 5);
            render_x_axis(&mut scene, &data.layout, &x_ticks, None, ink);
        }
        if let Some(y_scale) = scales.get(Channel::Y) {
            let y_ticks = compute_ticks(y_scale, 5);
            render_y_axis_with_reserves(
                &mut scene,
                &data.layout,
                &y_ticks,
                None,
                (0.0, 0.0),
                axis_kind(y_scale) == Some(AxisKind::Category),
                ink,
            );
        }
    }
    if let Some((graticule, _)) = &graticule {
        let (meridians, parallels) = graticule.edge_ticks();
        crate::axis::render_graticule_labels(&mut scene, &data.layout, &meridians, &parallels, ink);
    }

    // Colour legend (a line coloured by `stroke` has no fill scale).
    if let Some(fill_scale) = scales
        .get(Channel::Fill)
        .or_else(|| scales.get(Channel::Stroke))
    {
        render_colour_legend(&mut scene, &data.layout, fill_scale, ink);
    }

    (scene, scales)
}

/// Build a scene from multiple marks sharing a single set of scales.
///
/// Calls `infer_scales_multi` to union domains across all entries, renders grid
/// once, then each mark renderer, then axes and legend. Returns `(Scene, ScaleSet)`.
/// The existing `build_chart_scene()` is unchanged.
///
/// `draw_inline_legend` controls the plot's own colour legend in its top-right
/// corner. Pass `false` when a standalone `legend:` node has relocated it to a
/// separate layout rect, so the same scale isn't drawn twice.
pub fn build_multi_mark_scene(
    entries: &[&ChartData<'_>],
    draw_inline_legend: bool,
    titles: &ResolvedTitles,
) -> (Scene, ScaleSet) {
    build_multi_mark_scene_with_domains(
        entries,
        draw_inline_legend,
        titles,
        &UnsampledDomains::default(),
        ChartInk::LIGHT,
    )
}

/// The domains a plot's data covers when nothing is sampled away.
///
/// A domain is otherwise inferred by walking the DRAWN batch, so a sampled plot
/// infers a different one. On a continuous axis that means a narrower one: the
/// ticks move, and because a brush inverts through those same scales, the same
/// drag on a sampled plot would dispatch a different interval to every other
/// plot than on a complete one. On a colour scale it means a shorter category
/// list, and since a palette slot is a category's index in that list, a
/// category the sample dropped altogether re-colours every category after it.
///
/// Restoring both removes the wrong reasons a sampled picture might look
/// different — the judgement wanted is whether the sampling TREATMENT reads,
/// not whether the axes moved or the legend was recoloured.
///
/// A channel with nothing here has no domain to restore, and does not fall
/// through to a best-effort render: [`unrestorable_under_sampling`] refuses it,
/// because the picture it would produce is wrong in a way the sampling notice
/// does not describe.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UnsampledDomains {
    /// The x channel's unsampled `(min, max)`.
    pub x: Option<(f64, f64)>,
    /// The y channel's unsampled `(min, max)`.
    pub y: Option<(f64, f64)>,
    /// The unsampled category set of each colour-bearing channel whose column
    /// holds strings, unioned across the plot's marks by
    /// [`UnsampledDomains::merge_categories`]. The ORDER here is not read:
    /// [`order_categories`] decides it, so a restored list and an inferred one
    /// are built by one rule.
    pub categories: Vec<(Channel, Vec<String>)>,
    /// The unsampled category ORDER of each channel carrying a band scale,
    /// unioned across the plot's marks by
    /// [`UnsampledDomains::merge_band_categories`]. Here the order IS the
    /// measurement: a band scale gives each category a slot by its index, so
    /// the list is where the marks are, and [`order_categories`] is not applied
    /// to it — see that function for why a band domain is not sorted.
    pub band_categories: Vec<(Channel, Vec<String>)>,
    /// Each colour channel a sampled mark names a number column on, with the
    /// ramp the complete render draws there ([`complete_ramps`]). `None` when
    /// that ramp is not known from the marks' ends: one of them was not
    /// measured, or the ramp is of a kind its ends do not settle.
    ///
    /// A channel with no entry is fed by no sampled mark. A hexbin counts all
    /// of the rows whatever rate the dots beside it are drawn at, so its ramp
    /// is the complete render's as it stands.
    pub ramps: Vec<(Channel, Option<RampDomain>)>,
}

/// The ends of a colour ramp's number column over the unsampled rows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RampExtent {
    /// The smallest value.
    pub min: f64,
    /// The largest value.
    pub max: f64,
    /// The smallest value above zero, where a [`Scale::LogSequential`] starts.
    pub least_positive: Option<f64>,
}

/// The kind and domain of the ramp a complete render draws.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RampDomain {
    /// A [`Scale::Sequential`], or the steps cut from one.
    Linear {
        /// The low end.
        min: f64,
        /// The high end.
        max: f64,
    },
    /// A [`Scale::LogSequential`]. Both ends are zero for a column with no
    /// positive value, the empty domain [`Scale::log_sequential`] gives it.
    Log {
        /// The low end: the smallest positive value.
        min: f64,
        /// The high end.
        max: f64,
    },
}

impl RampDomain {
    /// The domain of a drawn ramp, for the two kinds its rows' ends settle.
    fn of(scale: &Scale) -> Option<Self> {
        match scale {
            Scale::Sequential {
                domain_min,
                domain_max,
                ..
            } => Some(Self::Linear {
                min: *domain_min,
                max: *domain_max,
            }),
            Scale::LogSequential {
                domain_min,
                domain_max,
                ..
            } => Some(Self::Log {
                min: *domain_min,
                max: *domain_max,
            }),
            _ => None,
        }
    }
}

/// The ramps a plot's complete render draws, for [`UnsampledDomains::ramps`].
///
/// `measured` runs beside `entries`: for a sampled mark, each colour channel it
/// names a number column on, with the column's unsampled ends.
///
/// The plot's own scale inference is run again with each such mark's rows
/// replaced by their ends. Layers join, keep or replace a ramp by their order
/// and kind (a hexbin draws a linear ramp over logarithmic dots, and dots leave
/// a hexbin's ramp alone when theirs is logarithmic), so widening the drawn
/// ramp by every sampled mark's ends would move one the mark never fed.
/// A panned or zoomed plot runs its layers over the scales twice, so the view
/// is carried through too.
#[must_use]
pub fn complete_ramps(
    entries: &[ChartData<'_>],
    measured: &[Vec<(Channel, Option<RampExtent>)>],
) -> Vec<(Channel, Option<RampDomain>)> {
    let mut fed: Vec<(Channel, bool)> = Vec::new();
    for (channel, extent) in measured.iter().flatten() {
        match fed.iter_mut().find(|(c, _)| c == channel) {
            Some((_, known)) => *known &= extent.is_some(),
            None => fed.push((*channel, extent.is_some())),
        }
    }
    if fed.is_empty() || entries.is_empty() {
        return Vec::new();
    }
    let ends: Vec<Option<RecordBatch>> = entries
        .iter()
        .enumerate()
        .map(|(i, entry)| {
            let schema = entry.batch.schema();
            let mut columns: Vec<(&str, ArrayRef)> = Vec::new();
            for (channel, extent) in measured.get(i)? {
                let Some((column, extent)) = entry.channel_map.get(*channel).zip(*extent) else {
                    continue;
                };
                // A fill and a stroke may name one column.
                if columns.iter().any(|(name, _)| *name == column) {
                    continue;
                }
                let kind = schema.field_with_name(column).ok()?.data_type();
                columns.push((column, extent.as_rows(kind)));
            }
            if columns.is_empty() {
                return None;
            }
            RecordBatch::try_from_iter(columns).ok()
        })
        .collect();
    let stand_ins: Vec<ChartData<'_>> = entries
        .iter()
        .zip(&ends)
        .map(|(entry, ends)| ChartData {
            batch: ends.as_ref().unwrap_or(entry.batch),
            channel_map: entry.channel_map,
            renderer: entry.renderer,
            layout: entry.layout,
            view_extent: entry.view_extent,
            highlight: None,
            sample: None,
            beyond_frame: false,
        })
        .collect();
    let scales = infer_multi_mark_scales(&stand_ins.iter().collect::<Vec<_>>(), ChartInk::LIGHT);
    fed.into_iter()
        .map(|(channel, known)| {
            let ramp = scales.get(channel).filter(|_| known);
            (channel, ramp.and_then(RampDomain::of))
        })
        .collect()
}

impl RampExtent {
    /// The ends as three rows of a number column, standing in for one of type
    /// `kind`, so two columns of one mark stand side by side.
    ///
    /// Scale inference reads no `FLOAT`, `TINYINT` or unsigned column, though a
    /// mark still draws a ramp from one. A raster listed before that mark finds
    /// the channel empty and puts its counts in the ramp. So those columns' ends
    /// stay in a type inference does not read either. Each conversion is exact,
    /// since the ends are values of the column.
    fn as_rows(self, kind: &DataType) -> ArrayRef {
        use arrow::array::{Float32Array, Float64Array, Int8Array, UInt64Array};
        use std::sync::Arc;
        let ends = [self.min, self.max, self.least_positive.unwrap_or(self.max)].into_iter();
        match kind {
            DataType::Float32 => Arc::new(Float32Array::from_iter_values(ends.map(|v| v as f32))),
            DataType::Int8 => Arc::new(Int8Array::from_iter_values(ends.map(|v| v as i8))),
            DataType::UInt8 | DataType::UInt16 | DataType::UInt32 | DataType::UInt64 => {
                Arc::new(UInt64Array::from_iter_values(ends.map(|v| v as u64)))
            }
            _ => Arc::new(Float64Array::from_iter_values(ends)),
        }
    }
}

impl UnsampledDomains {
    /// What is known of this channel's ramp: `None` when no sampled mark names
    /// a number column on it, `Some(None)` when one does and the complete
    /// render's ramp is not known.
    #[must_use]
    pub fn ramp_for(&self, channel: Channel) -> Option<Option<RampDomain>> {
        self.ramps
            .iter()
            .find(|(c, _)| *c == channel)
            .map(|(_, ramp)| *ramp)
    }

    /// This channel's unsampled category set, if one was measured.
    #[must_use]
    pub fn categories_for(&self, channel: Channel) -> Option<&[String]> {
        self.categories
            .iter()
            .find(|(c, _)| *c == channel)
            .map(|(_, cats)| cats.as_slice())
    }

    /// This channel's unsampled category order, if one was measured.
    #[must_use]
    pub fn band_categories_for(&self, channel: Channel) -> Option<&[String]> {
        self.band_categories
            .iter()
            .find(|(c, _)| *c == channel)
            .map(|(_, cats)| cats.as_slice())
    }

    /// Fold one mark's measured positional extent for `channel` into this
    /// plot's, as the union of the two.
    ///
    /// The same argument [`Self::merge_categories`] makes for a category list,
    /// on the pair of numbers a continuous axis carries. `infer_scales_multi` →
    /// `union_scales` unions the DRAWN extents across the plot's marks, so a
    /// measured domain that stopped at whichever mark answered first is a
    /// different quantity from the one [`apply_unsampled_domains`] widens
    /// against — and on the positional channel there is no containment test to
    /// notice, so the narrow answer is installed over the whole plot and the
    /// marks outside it are clipped away.
    ///
    /// `Channel::X` and `Channel::Y` are the only channels with a slot here;
    /// anything else is ignored, because a plot's positional domains are the
    /// two this struct carries.
    pub fn merge_extent(&mut self, channel: Channel, measured: (f64, f64)) {
        let slot = match channel {
            Channel::X => &mut self.x,
            Channel::Y => &mut self.y,
            _ => return,
        };
        *slot = Some(match *slot {
            Some((lo, hi)) => (lo.min(measured.0), hi.max(measured.1)),
            None => measured,
        });
    }

    /// Fold one mark's measured category set for `channel` into this plot's.
    ///
    /// A UNION, because the drawn domain the plot's scale carries is the union
    /// across its marks (`infer_scales_multi` → `union_scales`), and the
    /// private helper behind [`apply_unsampled_domains`] compares the two.
    /// Keeping one mark's answer for the channel leaves the measured set short
    /// of a sibling mark's categories — and a sibling category that a sample
    /// drops shrinks the drawn union back INSIDE that short set, where the
    /// containment test passes and installs a domain the complete render does
    /// not have.
    ///
    /// Duplicates are dropped rather than appended: a category's palette slot
    /// is its index, and two marks naming the same class are one class.
    pub fn merge_categories(&mut self, channel: Channel, measured: &[String]) {
        if !self.categories.iter().any(|(c, _)| *c == channel) {
            self.categories.push((channel, Vec::new()));
        }
        let Some((_, slot)) = self.categories.iter_mut().find(|(c, _)| *c == channel) else {
            return;
        };
        for cat in measured {
            if !slot.contains(cat) {
                slot.push(cat.clone());
            }
        }
    }

    /// Fold one mark's measured category order for `channel` into this plot's.
    ///
    /// Append-if-unseen, which is `union_scales`' own rule for merging two band
    /// scales — the plot's drawn band domain is built that way across its
    /// marks, so the measured order has to be built that way too or the two
    /// lists are assembled by different rules and the containment test compares
    /// unlike things.
    pub fn merge_band_categories(&mut self, channel: Channel, measured: &[String]) {
        if !self.band_categories.iter().any(|(c, _)| *c == channel) {
            self.band_categories.push((channel, Vec::new()));
        }
        let Some((_, slot)) = self.band_categories.iter_mut().find(|(c, _)| *c == channel) else {
            return;
        };
        for cat in measured {
            if !slot.contains(cat) {
                slot.push(cat.clone());
            }
        }
    }
}

/// The category list a colour channel's scale should hold once the sample is
/// accounted for, or `None` when this channel cannot be put back.
///
/// One function, so the restoration and the refusal cannot disagree:
/// [`apply_unsampled_domains`] installs exactly what this returns, and
/// [`unrestorable_under_sampling`] refuses exactly the colour channels for
/// which it returns `None`. Asked again of an already-restored scale it returns
/// the same list, which is what lets the refusal be checked after the
/// restoration has run.
///
/// The measured set has to CONTAIN what was drawn. A sample is a subset of the
/// rows, so it cannot legitimately carry a category the whole table does not;
/// where that happens the two renders would disagree, which is the thing being
/// prevented rather than a case to paper over.
fn restored_colour_categories(
    scale: &Scale,
    domains: &UnsampledDomains,
    channel: Channel,
) -> Option<Vec<String>> {
    let Scale::Colour { categories, .. } = scale else {
        return None;
    };
    let measured = domains.categories_for(channel)?;
    if !categories.iter().all(|c| measured.contains(c)) {
        return None;
    }
    let mut restored = measured.to_vec();
    order_categories(&mut restored);
    Some(restored)
}

/// The category list a band channel's scale should hold once the sample is
/// accounted for, or `None` when this channel cannot be put back.
///
/// [`restored_colour_categories`]' counterpart, and one function for the same
/// reason: [`apply_unsampled_domains`] installs exactly what this returns and
/// [`unrestorable_under_sampling`] refuses exactly the band channels for which
/// it returns `None`, so the restoration and the refusal cannot disagree. Asked
/// again of an already-restored scale it returns the same list.
///
/// The measured list is installed AS MEASURED. That is the difference from the
/// colour case and it is the point: what a band scale needs back is not the set
/// but the order the unsampled rows arrive in, because a category's index in
/// this list is the slot it occupies along the axis. Sorting it here would
/// discard an author's `ORDER BY` — see [`order_categories`], which is scoped
/// to colour for that reason.
///
/// The same containment test as the colour case, for the same reason: a sample
/// is a subset of the rows, so a drawn category the whole table does not carry
/// means the two lists did not come from one query.
fn restored_band_categories(
    scale: &Scale,
    domains: &UnsampledDomains,
    channel: Channel,
) -> Option<Vec<String>> {
    let Scale::Band { categories, .. } = scale else {
        return None;
    };
    let measured = domains.band_categories_for(channel)?;
    if !categories.iter().all(|c| measured.contains(c)) {
        return None;
    }
    Some(measured.to_vec())
}

/// The ramp a colour channel's scale should run once the sample is accounted
/// for, or `None` for a scale that is not a ramp or whose complete ramp is not
/// known.
///
/// The domain is replaced and not widened: a sample that dropped a column's
/// positive values draws a logarithmic ramp with the empty domain `(0, 0)`,
/// which is no part of the complete one. The kind is taken with the domain, so
/// the two cannot disagree. Run before a stepped scale is cut from the ramp, so
/// the steps divide the restored domain.
fn restored_ramp(scale: &Scale, domains: &UnsampledDomains, channel: Channel) -> Option<Scale> {
    let (Scale::Sequential { stops, .. } | Scale::LogSequential { stops, .. }) = scale else {
        return None;
    };
    let stops = stops.clone();
    Some(match domains.ramp_for(channel)?? {
        RampDomain::Linear { min, max } => Scale::Sequential {
            domain_min: min,
            domain_max: max,
            stops,
        },
        RampDomain::Log { min, max } => Scale::LogSequential {
            domain_min: min,
            domain_max: max,
            stops,
        },
    })
}

/// Resolved options for composing a multi-mark plot scene: legend placement,
/// titles, held domains, axis ticks, gridlines, ends, reversal, colour
/// overrides, and theme ink.
#[derive(Clone, Debug)]
pub struct PlotOptions<'a> {
    /// Whether the colour legend is drawn inline inside the plot.
    pub draw_inline_legend: bool,
    /// Resolved x, y, and plot titles.
    pub titles: &'a ResolvedTitles,
    /// Unsampled domains restored from a full-table pass.
    pub domains: &'a UnsampledDomains,
    /// Fixed positional and colour domains held across filter gestures.
    pub pins: &'a PinnedDomains,
    /// Target tick counts for x and y axes.
    pub tick_counts: TickCounts,
    /// Tick label formats for x and y axes.
    pub tick_formats: &'a TickFormats,
    /// Gridline switches for x and y axes.
    pub grid: GridLines,
    /// Axis zero and round-end requests.
    pub axis_ends: AxisEnds,
    /// Axis direction reversal flags.
    pub axis_reverse: AxisReverse,
    /// Explicit `colorDomain` / `colorRange` override.
    pub colour_override: &'a ColourOverride,
    /// Whether to reverse the colour scale.
    pub colour_reverse: bool,
    /// Theme ink palette.
    pub ink: ChartInk,
    /// Omit axes, gridlines, graticule, titles, inline legends, and sample
    /// notices (used for compact mini-map previews) while preserving all mark
    /// layers including geographic backdrops.
    pub strip_chrome: bool,
    /// The panels of a plot split into small multiples; `None` for any other.
    /// The entries of a split plot carry its first panel's layout
    /// ([`FacetGrid::panel_layout`]), which is what its scales are inferred
    /// over, and the grid carries the whole plot's.
    pub facets: Option<&'a FacetGrid>,
}

/// [`build_multi_mark_scene`] with the positional domains a sampled plot must
/// keep — see [`UnsampledDomains`]. Applied AFTER inference and before any ink
/// is laid down, so ticks, gridlines, mark positions and the pixel↔data
/// inversion a gesture uses all agree on one domain.
pub fn build_multi_mark_scene_with_domains(
    entries: &[&ChartData<'_>],
    draw_inline_legend: bool,
    titles: &ResolvedTitles,
    domains: &UnsampledDomains,
    ink: ChartInk,
) -> (Scene, ScaleSet) {
    let pins = PinnedDomains::default();
    let tick_formats = TickFormats::default();
    let colour_override = ColourOverride::default();
    let opts = PlotOptions {
        draw_inline_legend,
        titles,
        domains,
        pins: &pins,
        tick_counts: TickCounts::default(),
        tick_formats: &tick_formats,
        grid: GridLines::default(),
        axis_ends: AxisEnds::default(),
        axis_reverse: AxisReverse::default(),
        colour_override: &colour_override,
        colour_reverse: false,
        ink,
        strip_chrome: false,
        facets: None,
    };
    build_multi_mark_scene_pinned(entries, &opts)
}

/// [`build_multi_mark_scene_with_domains`] with the positional domains this
/// plot's spec asked to hold still — see [`PinnedDomains`] — the target
/// tick count and tick format each positional axis asked for — see
/// [`TickCounts`] and [`TickFormats`] — whether each axis draws its
/// gridlines — see [`GridLines`] — whether each axis is carried to zero or to
/// round ends — see [`AxisEnds`] — and whether each axis runs from high to low
/// — see [`AxisReverse`].
///
/// The pin lands AFTER inference and after [`apply_unsampled_domains`], so the
/// author's instruction outranks both what the drawn rows imply and what a
/// sample restoration put back. It lands BEFORE nothing: the reader's own
/// navigation gesture is applied inside the inference, and an axis the reader
/// has navigated is dropped from the pin here rather than overwritten, so a
/// pinned plot pans and zooms like an unpinned one. A filter is the dashboard
/// moving; a pan is the reader moving, and only the first is what `Fixed`
/// declines. `tick_counts`, `tick_formats` and `grid` carry no domain and land
/// at the draw step below, alongside the pinned or unpinned scales they draw
/// against.
///
/// `axis_ends` lands after the pin, in Observable Plot's order: zero first, then
/// round ends, on the domain the scale holds whether it inferred that domain or
/// the spec fixed it. An axis whose ends the file wrote as two numbers is the
/// exception: those ends stay as written, and its request is dropped
/// (`ends_left_to_written_pins`, which is private). A pin is captured from the scales this function returns,
/// so a fixed domain is held with its ends already carried, and applying the
/// same ends to it again leaves it as it is.
///
/// `axis_reverse` lands last, on the scales the ends and the pin have settled:
/// it moves where the domain lands on the screen and no value in it, so a pin
/// captured from the scales this function returns holds the same domain
/// whichever way the axis runs, and a plot composed again starts from a fresh
/// inference and reverses it again.
///
/// `colour_reverse` lands after [`apply_unsampled_domains`], and that order is
/// the point: a sampled plot has its categories put back in their own order
/// there, so a reversal made any earlier would be undone. The caller passes the
/// plot's `colorReverse` already judged by [`colour_reverse_applies`].
///
/// An empty `pins` reproduces [`build_multi_mark_scene_with_domains`] scale for
/// scale — [`apply_pinned_domains`] writes nothing without a pin to write.
///
/// A default `tick_counts` draws the count each call site drew before this
/// parameter existed — see [`brightfield_spec::layout::DEFAULT_TICK_COUNT`] —
/// a default `tick_formats` draws the text they drew, and a default `grid`
/// draws the gridlines on both axes, as they drew.
pub fn build_multi_mark_scene_pinned(
    entries: &[&ChartData<'_>],
    opts: &PlotOptions<'_>,
) -> (Scene, ScaleSet) {
    let drawn = draw_plot(entries, opts);
    (drawn.scene, drawn.scales)
}

/// One plot drawn by [`draw_plot`]: its scene, the scales it drew against, and
/// which of its layers laid down no ink.
pub struct DrawnPlot {
    /// The plot's scene.
    pub scene: Scene,
    /// The scales the marks were drawn against.
    pub scales: ScaleSet,
    /// The index into the entries of each layer that put nothing into the
    /// scene: no bar, no cell, no point. Whether the layer had rows to draw is
    /// the caller's to judge; [`why_drew_nothing`] says why one that had did
    /// not.
    pub blank: Vec<usize>,
    /// Rows lying past each fixed positional axis end, counted over the layers
    /// the caller marked as counting.
    pub rows_past: PastEnds,
    /// Where a split plot's axes are, over all its panels. `None` for a plot
    /// that is not split, whose axes [`plot_axis_targets_with_rows_past`]
    /// reports.
    pub split_axes: Option<PlotAxes>,
}

/// [`build_multi_mark_scene_pinned`], keeping which layers laid down no ink.
///
/// A layer's ink is counted as the draw commands it added to the scene, so
/// asking costs nothing beyond the drawing itself.
pub fn draw_plot(entries: &[&ChartData<'_>], opts: &PlotOptions<'_>) -> DrawnPlot {
    draw_plot_with_counting(entries, &[], opts, None)
}

/// Infer positional scales, apply unsampled domains and active pins, and count
/// rows of `counts_rows` layers past each held written end.
///
/// Returned alongside the pinned [`ScaleSet`] so a caller sizing margins for an
/// untitled axis can reuse the scales directly when margins do not change,
/// avoiding a second batch scan.
#[must_use]
pub fn resolve_pinned_scales_and_rows_past(
    entries: &[&ChartData<'_>],
    counts_rows: &[bool],
    domains: &UnsampledDomains,
    pins: &PinnedDomains,
    ink: ChartInk,
) -> (ScaleSet, PastEnds) {
    if entries.is_empty() {
        return (ScaleSet::in_ink(ink), PastEnds::default());
    }
    let mut scales = infer_multi_mark_scales(entries, ink);
    apply_unsampled_domains(
        &mut scales,
        &domains_yielding_to_navigation(domains, entries[0]),
    );
    let active_pins = pins_yielding_to_navigation(pins, entries[0]);
    apply_pinned_domains(&mut scales, &active_pins);
    seed_written_empty_scales(&mut scales, entries, &active_pins);
    let rows_past = count_for_scales(entries, counts_rows, pins, &scales);
    (scales, rows_past)
}

/// The field that says what `channel`'s axis is made of: `col`, or for a pixel
/// grid, whose rows are cells, the axis's end that each of them carries.
fn axis_field<'a>(
    schema: &'a arrow::datatypes::Schema,
    channel: Channel,
    col: &str,
) -> Option<&'a arrow::datatypes::Field> {
    schema
        .field_with_name(col)
        .ok()
        .or_else(|| crate::mark::grid_end_field(schema, channel))
}

/// When an empty batch (e.g. a raster emptied by explicit `xDomain` /
/// `yDomain`, or a plot with `Fixed` domains panned past its rows) inferred no
/// positional scale on a pinned axis, seed the positional scale from the pin so
/// the plot keeps its axes, scale kind, and frame.
fn seed_written_empty_scales(
    scales: &mut ScaleSet,
    entries: &[&ChartData<'_>],
    pins: &PinnedDomains,
) {
    let Some(first) = entries.first() else {
        return;
    };
    if !axis_keys_apply(scales) {
        return;
    }
    let layout = &first.layout;
    for (channel, pin, range) in [
        (Channel::X, &pins.x, layout.x_range()),
        (Channel::Y, &pins.y, layout.y_range()),
    ] {
        if scales.get(channel).is_some() {
            continue;
        }
        let Some(pin) = pin else {
            continue;
        };
        let entry = entries.iter().find(|e| e.channel_map.has(channel));
        let explicit_axis_or_grid = entry.is_none()
            && entries.iter().any(|e| {
                e.channel_map.axis_mark().is_some_and(|am| match channel {
                    Channel::X => matches!(am.kind, AxisMarkKind::AxisX | AxisMarkKind::GridX),
                    Channel::Y => matches!(am.kind, AxisMarkKind::AxisY | AxisMarkKind::GridY),
                    _ => false,
                })
            });
        if entry.is_none() && !explicit_axis_or_grid {
            continue;
        }
        match pin {
            PinnedDomain::Linear(lo, hi) => {
                if entries.iter().any(|e| e.channel_map.wants_band(channel)) {
                    continue;
                }
                let numeric_column = match entry {
                    Some(entry) => match entry.channel_map.get(channel) {
                        Some(col) => axis_field(&entry.batch.schema(), channel, col)
                            .is_some_and(|f| f.data_type().is_numeric()),
                        None => entry.channel_map.literal(channel).is_some(),
                    },
                    None => true,
                };
                if !numeric_column {
                    continue;
                }
                let scale_type = entry.unwrap_or(first).channel_map.scale_type_for(channel);
                if scale_type == brightfield_spec::layout::ScaleType::Log && log_ends_refused(*lo) {
                    continue;
                }
                scales.insert(
                    channel,
                    as_scale_type(
                        Scale::Linear {
                            domain_min: *lo,
                            domain_max: *hi,
                            range_start: range.0,
                            range_end: range.1,
                            tuning: crate::scale::Tuning::PLAIN,
                        },
                        scale_type,
                    ),
                );
            }
            PinnedDomain::Time(lo, hi) => {
                let temporal_column = match entry {
                    Some(entry) => entry.channel_map.get(channel).is_some_and(|col| {
                        axis_field(&entry.batch.schema(), channel, col).is_some_and(|f| {
                            matches!(
                                f.data_type(),
                                arrow::datatypes::DataType::Timestamp(_, _)
                                    | arrow::datatypes::DataType::Date32
                                    | arrow::datatypes::DataType::Date64
                            )
                        })
                    }),
                    None => true,
                };
                if !temporal_column {
                    continue;
                }
                scales.insert(
                    channel,
                    Scale::Time {
                        domain_min_us: *lo,
                        domain_max_us: *hi,
                        range_start: range.0,
                        range_end: range.1,
                        tuning: crate::scale::Tuning::PLAIN,
                    },
                );
            }
            PinnedDomain::Band(categories) if !categories.is_empty() => {
                let wants_band = entries.iter().any(|e| e.channel_map.wants_band(channel));
                let band_column = match entry {
                    Some(entry) => entry.channel_map.get(channel).is_some_and(|col| {
                        entry.batch.schema().field_with_name(col).is_ok_and(|f| {
                            let dt = f.data_type();
                            matches!(
                                dt,
                                arrow::datatypes::DataType::Utf8
                                    | arrow::datatypes::DataType::LargeUtf8
                                    | arrow::datatypes::DataType::Utf8View
                                    | arrow::datatypes::DataType::Boolean
                            ) || (wants_band
                                && (matches!(dt, arrow::datatypes::DataType::Date32)
                                    || dt.is_numeric()))
                        })
                    }),
                    None => true,
                };
                if !band_column {
                    continue;
                }
                scales.insert(
                    channel,
                    Scale::Band {
                        categories: categories.clone(),
                        range_start: range.0,
                        range_end: range.1,
                        padding: 0.1,
                        spacing: None,
                    },
                );
            }
            PinnedDomain::Band(_) => {}
        }
    }
    apply_axis_tuning(scales, entries);
}

fn count_for_scales(
    entries: &[&ChartData<'_>],
    counts_rows: &[bool],
    pins: &PinnedDomains,
    scales: &ScaleSet,
) -> PastEnds {
    if (pins.x_written.is_none() && pins.y_written.is_none()) || !counts_rows.contains(&true) {
        return PastEnds::default();
    }
    let counted: Vec<&ChartData<'_>> = entries
        .iter()
        .zip(counts_rows)
        .filter_map(|(entry, &counts)| counts.then_some(*entry))
        .collect();
    let held = written_ends_held(pins, entries, scales);
    count_rows_past(&counted, scales, held)
}

/// [`draw_plot`] counting out-of-range rows from the single
/// scale inference pass (or reusing `pre_pinned` when margins did not move), so
/// axis titles share their row with the counts without inferring scales twice.
pub fn draw_plot_with_counting(
    entries: &[&ChartData<'_>],
    counts_rows: &[bool],
    opts: &PlotOptions<'_>,
    pre_pinned: Option<(ScaleSet, PastEnds)>,
) -> DrawnPlot {
    if entries.is_empty() {
        return DrawnPlot {
            scene: Scene::new(),
            scales: ScaleSet::in_ink(opts.ink),
            blank: Vec::new(),
            rows_past: PastEnds::default(),
            split_axes: None,
        };
    }
    let active_pins = pins_yielding_to_navigation(opts.pins, entries[0]);
    let (mut scales, rows_past) = match pre_pinned {
        Some(pair) => pair,
        None => {
            let mut scales = infer_multi_mark_scales(entries, opts.ink);
            apply_unsampled_domains(
                &mut scales,
                &domains_yielding_to_navigation(opts.domains, entries[0]),
            );
            apply_pinned_domains(&mut scales, &active_pins);
            seed_written_empty_scales(&mut scales, entries, &active_pins);
            let rows_past = count_for_scales(entries, counts_rows, opts.pins, &scales);
            (scales, rows_past)
        }
    };
    let axis_ends = ends_left_to_written_pins(opts.axis_ends, &active_pins, &scales);
    let tick_counts = opts
        .facets
        .map_or(opts.tick_counts, |grid| grid.tick_counts(opts.tick_counts));
    apply_axis_ends(&mut scales, axis_ends, tick_counts, entries[0]);
    apply_axis_reverse(&mut scales, opts.axis_reverse);
    // After `apply_unsampled_domains`, which puts a sampled plot's categories
    // back in their own order, so the file's domain and colours win there as they
    // do on a complete plot; and before the reversal, which turns what the file
    // wrote.
    // The colour pin goes in first: a file holds `Fixed` or two ends under
    // `colorDomain`, not both at once, so the pin and the override's written
    // domain do not compete, and the steps the override cuts then divide the
    // pinned domain.
    apply_colour_pin(&mut scales, &active_pins);
    apply_colour_override(&mut scales, opts.colour_override);
    apply_colour_reverse(&mut scales, opts.colour_reverse);
    let frame = FrameOptions {
        draw_inline_legend: opts.draw_inline_legend,
        titles: opts.titles,
        tick_counts,
        tick_formats: opts.tick_formats,
        grid: opts.grid,
        rows_past,
        has_sample_notice: entries.iter().any(|e| e.sample.is_some()),
        strip_chrome: opts.strip_chrome,
    };
    if let Some(grid) = opts.facets {
        scales.set_split();
        let drawn = facet::draw_grid(entries, &frame, &scales, grid);
        return DrawnPlot {
            scene: drawn.scene,
            scales,
            blank: drawn.blank,
            rows_past,
            split_axes: Some(drawn.axes),
        };
    }
    let (scene, blank) = draw_multi_mark_scene(entries, &frame, &scales);
    DrawnPlot {
        scene,
        scales,
        blank,
        rows_past,
        split_axes: None,
    }
}

/// Whether a plot's x and y axis instructions have an axis to act on: not when
/// the plot has a map projection, whose x and y are the projection's planar
/// units and no axis. `xZero` and `xNice` would move the map's extent were they
/// not guarded by this judge, and `xTicks`, `xTickFormat` and `xGrid` (the bare `grid`, and the
/// `y` of each) have no frame to act on, because a plot with a projection draws
/// a graticule where the frame would be.
///
/// It is the judge `apply_axis_ends` and `apply_axis_reverse` (private
/// functions) draw through and the composition warns through, so an instruction
/// the plot drops is an instruction that was named.
#[must_use]
pub fn axis_keys_apply(scales: &ScaleSet) -> bool {
    scales.projection().is_none()
}

/// Whether a plot's `xReverse` / `yReverse` can turn its axes: not when the
/// plot has a map projection, whose x and y are the projection's planar units.
/// [`axis_keys_apply`] is that judgement, and `apply_axis_reverse` draws
/// through this name for it.
#[must_use]
pub fn axis_reverse_applies(scales: &ScaleSet) -> bool {
    axis_keys_apply(scales)
}

/// Whether a plot's `colorDomain`, `colorRange` and `colorScale: quantize` with
/// `colorN` set its colour scale: when a dot, a hexbin or a specialist mark that
/// builds its colours by a dot's rule ([`colour_reverse_applies`] lists them) is
/// among the marks the plot drew.
///
/// Those marks build their fill ramps, and the keys set the ends and the
/// colours of what they built, and cut the ramp into steps. A raster, a
/// heatmap and a cell keep the ramp they draw today under these keys, so a plot
/// with none of those kinds draws as a file without them. A plot that mixes one
/// that builds its ramp with one of those shares one colour scale between them, and
/// their request sets the shared scale, as [`colour_reverse_applies`] says of
/// `colorReverse`.
///
/// A plot with neither can still have `colorDomain` and `colorRange` set the
/// categories and colours of a categorical colour scale, which
/// [`colour_categories_apply`] judges; this judges the whole set of keys.
///
/// It is the judge the composition asks before it reads the keys from the plot.
#[must_use]
pub fn colour_override_applies(marks: &[MarkKind]) -> bool {
    colour_reverse_applies(marks) || marks.contains(&MarkKind::Hexbin)
}

/// Whether a plot's `colorDomain` and `colorRange` set its **categorical** colour
/// scale: when the plot drew a line, an area, a bar, a rectangle, a cell, text, a
/// `denseLine` or a `rasterTile`.
///
/// These marks take their categories from a `stroke` or `fill` column, and an
/// author who writes the colours (one for the series that matters, grey for the
/// rest) means them. They take no ramp from the keys: a cell's number fill keeps
/// the ramp it draws, as [`colour_override_applies`] says, so the composition
/// reads only the categorical half for them
/// (`a_cell_a_heatmap_and_a_raster_keep_their_ramp`).
#[must_use]
pub fn colour_categories_apply(marks: &[MarkKind]) -> bool {
    marks.iter().any(|kind| {
        matches!(
            kind,
            MarkKind::Area
                | MarkKind::AreaY
                | MarkKind::AreaX
                | MarkKind::BarY
                | MarkKind::BarX
                | MarkKind::Cell
                | MarkKind::CellX
                | MarkKind::CellY
                | MarkKind::Line
                | MarkKind::LineX
                | MarkKind::LineY
                | MarkKind::Link
                | MarkKind::Arrow
                | MarkKind::TickX
                | MarkKind::TickY
                | MarkKind::ErrorbarX
                | MarkKind::ErrorbarY
                | MarkKind::Rect
                | MarkKind::RectX
                | MarkKind::RectY
                | MarkKind::Text
                | MarkKind::TextX
                | MarkKind::TextY
                | MarkKind::DenseLine
                | MarkKind::RasterTile
        )
    })
}

/// Whether a plot's `colorReverse` runs its colour the other way: when a dot is
/// among the marks the plot drew, or a specialist mark that builds its colours
/// by a dot's rule.
///
/// A dot builds its fill ramp and its categories from the scheme the plot names,
/// and the key reverses what it built. A raster, a heatmap, a cell and a hexbin
/// keep the ramp they draw today under this key, so a plot with none of the dot
/// kinds draws as a file without the key draws. A plot that mixes a dot with one
/// of those shares one colour scale between them, and the dot's request turns
/// the shared scale, since a legend cannot show the ramp both ways.
///
/// It is the judge `apply_colour_reverse` draws through (a private function) and
/// the composition asks, so what the plot reverses is what was asked of it.
#[must_use]
pub fn colour_reverse_applies(marks: &[MarkKind]) -> bool {
    marks.iter().any(|kind| {
        matches!(
            kind,
            MarkKind::Dot
                | MarkKind::DotX
                | MarkKind::DotY
                | MarkKind::Circle
                | MarkKind::Hexagon
                | MarkKind::WaffleX
                | MarkKind::WaffleY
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
    })
}

/// Whether a plot's `colorScale: diverging` sets its colour scale: when a dot
/// is among `marks`, or a specialist mark that builds its colours by a dot's
/// rule ([`colour_reverse_applies`] lists them). A choropleth, a hexbin, a
/// raster, a heatmap and a cell keep their linear ramp under `diverging`.
///
/// A `denseLine` or a `rasterTile` draws the scale too, along its density.
///
/// It is the judge an editor asks before it offers `diverging`, of the marks
/// whose fill reads data: a dot in a literal ink builds no ramp.
#[must_use]
pub fn colour_diverging_applies(marks: &[MarkKind]) -> bool {
    colour_reverse_applies(marks) || colours_a_pixel_grid(marks)
}

/// Whether a mark whose cells are coloured along their density is among `marks`.
/// Its ramp is made as a dot's is, at the plot's `colorScale`.
fn colours_a_pixel_grid(marks: &[MarkKind]) -> bool {
    marks
        .iter()
        .any(|kind| matches!(kind, MarkKind::DenseLine | MarkKind::RasterTile))
}

/// Whether a plot's `colorScale: quantize` (stepped colours) sets its colour
/// scale: when a dot, a hexbin or a specialist mark that builds its colours by a
/// dot's rule is among `marks`, the marks whose fill ramp
/// `apply_colour_override` cuts into [`Scale::Quantized`] and whose renderers
/// paint it. A choropleth, a raster, a heatmap and a cell keep their linear
/// ramp under `quantize`.
///
/// It is the judge an editor asks before it offers `steps`, of the marks whose
/// fill reads data: a dot in a literal ink builds no ramp.
#[must_use]
pub fn colour_steps_applies(marks: &[MarkKind]) -> bool {
    colour_override_applies(marks)
}

/// Whether a plot's `colorScale: log` and `colorScale: quantile` set its colour
/// scale: when a dot, a choropleth or a specialist mark that builds its colours
/// by a dot's rule is among `marks`. A hexbin, a raster and a cell draw their
/// linear ramp under either name.
///
/// A `denseLine` or a `rasterTile` draws both too, along its density.
///
/// It is the judge an editor asks before it offers the two, of the marks whose
/// fill reads data: a dot or a country in a literal ink builds no ramp.
#[must_use]
pub fn colour_log_quantile_applies(marks: &[MarkKind]) -> bool {
    colour_reverse_applies(marks) || marks.contains(&MarkKind::Geo) || colours_a_pixel_grid(marks)
}

/// Run each colour scale the other way, as the plot's `colorReverse: true`
/// asked: a ramp's stops from the far end, a category list from the last.
///
/// [`Scale::colour_reversed`] does the turn and the domain is left alone, so a
/// legend's ramp is flipped and its two ends read the values they read before.
/// It runs after [`apply_unsampled_domains`], which puts a sampled plot's
/// categories back in their own order, so a reversal made before it would be
/// undone on a sampled plot and held on a complete one.
///
/// Fill and stroke are the channels that map colour (`infer_scales_in` builds a
/// colour scale for each), and both are turned, so a mark that strokes by a
/// column wears the order a mark that fills by it wears.
fn apply_colour_reverse(scales: &mut ScaleSet, reverse: bool) {
    if !reverse {
        return;
    }
    for &channel in Channel::all() {
        let Some(scale) = scales.get(channel) else {
            continue;
        };
        let turned = scale.colour_reversed();
        scales.insert(channel, turned);
    }
}

/// Whether a plot's `xZero` / `xNice` / `yZero` / `yNice` can move the ends of
/// the axis `scale` draws: a linear or power axis's alone, since a log, symlog,
/// time or band axis's ends are not a linear step's to round or a zero's to
/// reach.
///
/// It is the judge `apply_axis_ends` draws through (a private function) and the
/// composition warns through.
#[must_use]
pub fn axis_ends_apply(scale: &Scale) -> bool {
    matches!(scale, Scale::Linear { .. } | Scale::Pow { .. })
}

/// Run each positional axis from its high end to its low end, as the plot's
/// spec asked — `xReverse` and `yReverse`.
///
/// The scale's pixel range is swapped ([`Scale::reversed`]) and the domain is
/// left alone. The marks, ticks, gridlines and hover reads, and the brush's
/// inverse, take the scale as it stands in the set this returns, so the
/// reversal is made in this one place. An axis the reader has navigated stays
/// reversed, since a pan or a zoom picks which values the axis covers and not
/// which way it runs.
///
/// A plot with a map projection is left as it is. Its x and y are the
/// projection's planar units, which Observable Plot does not offer a scale
/// option on, and the graticule and the brush's second inversion read the
/// projection against the pixel range. [`axis_reverse_applies`] is that
/// judgement, and the composition warns through it.
fn apply_axis_reverse(scales: &mut ScaleSet, reverse: AxisReverse) {
    if reverse.is_empty() || !axis_reverse_applies(scales) {
        return;
    }
    for (channel, on) in [(Channel::X, reverse.x), (Channel::Y, reverse.y)] {
        if !on {
            continue;
        }
        let Some(scale) = scales.get(channel) else {
            continue;
        };
        let flipped = scale.reversed();
        scales.insert(channel, flipped);
    }
}

/// Carry each linear positional axis to zero, then to round ends, as the plot's
/// spec asked — `xZero` and `xNice`, `yZero` and `yNice`.
///
/// `zero` widens a domain that stops short of zero to reach it, and leaves one
/// that holds zero as it is: a request cannot cut an axis off, which is why a
/// bar's value axis, already carried to zero by `zero_baseline_channel`, starts
/// at zero with `yZero: false` as it does with the key absent. `nice` widens each
/// end to the step the axis ticks at for this plot's target count. Zero goes
/// first, as in Observable Plot, so a domain carried to zero is rounded from zero.
///
/// An axis the reader has navigated is left where the reader put it, for the
/// reason [`pins_yielding_to_navigation`] drops a pin: rounding a zoomed frame
/// outward would undo the zoom. Log, symlog, time and band scales are left as
/// they are; their ends are not a linear step's to round.
///
/// A plot with a map projection is left as it is: its x and y are the
/// projection's planar units, so rounding or zeroing one widens the map's extent
/// and draws the map smaller than the same file draws it without the key.
/// [`axis_keys_apply`] is that judgement, and the composition warns through it.
fn apply_axis_ends(
    scales: &mut ScaleSet,
    ends: AxisEnds,
    tick_counts: TickCounts,
    entry: &ChartData<'_>,
) {
    if !axis_keys_apply(scales) {
        return;
    }
    let navigated = entry.view_extent;
    for (channel, end, target, reader_moved) in [
        (
            Channel::X,
            ends.x,
            tick_counts.x_target(),
            navigated.is_some_and(|extent| extent.x.is_some()),
        ),
        (
            Channel::Y,
            ends.y,
            tick_counts.y_target(),
            navigated.is_some_and(|extent| extent.y.is_some()),
        ),
    ] {
        if end.is_empty() || reader_moved {
            continue;
        }
        let Some(scale) = scales.get(channel) else {
            continue;
        };
        if !axis_ends_apply(scale) {
            continue;
        }
        let mut carried = scale.clone();
        if end.zero {
            carried = extend_domain_to_zero(&carried);
        }
        if end.nice {
            if let (Some(min), Some(max)) = (carried.domain_min(), carried.domain_max()) {
                let (lo, hi) = nice_linear_domain(min, max, target);
                carried = override_scale_domain(&carried, lo, hi);
            }
        }
        scales.insert(channel, carried);
    }
}

/// `domains` with every positional axis the reader has navigated dropped.
///
/// Same rule as [`pins_yielding_to_navigation`], for the same reason and at the
/// same seam: the view extent is already on the scale by the time
/// [`apply_unsampled_domains`] runs, and the extent is the reader's answer to
/// where the axis should be. Widening it out to the unsampled extent would
/// carry the frame past where they put it — a sibling mark the extent names no
/// column of keeps measuring its whole column, so the union reaches the far end
/// of data the reader has navigated away from.
///
/// Only the navigated axis yields. The other one is restored exactly as on an
/// unnavigated plot, so zooming x does not cost the plot its y domain.
/// [`UnsampledDomains::categories`] and [`UnsampledDomains::ramps`] are carried
/// through untouched: a colour domain is not an axis, and no gesture moves it.
/// [`UnsampledDomains::band_categories`] is carried through for a narrower
/// reason — a band axis IS an axis, but `override_scale_domain` returns a
/// [`Scale::Band`] unchanged, so no extent has moved one to yield to.
fn domains_yielding_to_navigation(
    domains: &UnsampledDomains,
    entry: &ChartData<'_>,
) -> UnsampledDomains {
    let Some(extent) = entry.view_extent else {
        return domains.clone();
    };
    UnsampledDomains {
        x: extent.x.is_none().then_some(domains.x).flatten(),
        y: extent.y.is_none().then_some(domains.y).flatten(),
        categories: domains.categories.clone(),
        band_categories: domains.band_categories.clone(),
        ramps: domains.ramps.clone(),
    }
}

/// `ends` with the request dropped for each axis whose ends the file wrote as
/// two numbers and the pin carried onto the axis: `xNice` or `xZero` beside an
/// `xDomain` of two numbers leaves the ends as written. An axis the pin did not
/// land on, a date axis or an axis of names, keeps its request, which that axis
/// then does not act on as it does without the domain.
/// [`written_ends_apply`] is the judge, and the composition warns through it.
fn ends_left_to_written_pins(ends: AxisEnds, pins: &PinnedDomains, scales: &ScaleSet) -> AxisEnds {
    let held = |written: bool, channel: Channel| {
        written && scales.get(channel).is_some_and(written_ends_apply)
    };
    AxisEnds {
        x: if held(pins.x_written.is_some(), Channel::X) {
            AxisEnd::default()
        } else {
            ends.x
        },
        y: if held(pins.y_written.is_some(), Channel::Y) {
            AxisEnd::default()
        } else {
            ends.y
        },
    }
}

/// Which positional axes the draw holds at the ends the file wrote as two
/// numbers: the axes [`build_multi_mark_scene_pinned`] fixed for `pins` and
/// `entries`, read off the `scales` it returned.
///
/// An axis is held when the file wrote its ends, the reader has not panned or
/// zoomed it (a navigated axis drops its pin, as the draw does), and its scale
/// is one two numbers fix ([`written_ends_apply`]); a plot with a map
/// projection holds neither ([`axis_keys_apply`]). These are the axes that
/// count the rows past their ends ([`crate::past_ends`]), so an axis a gesture
/// has taken over draws no count for rows its own frame leaves out.
#[must_use]
pub fn written_ends_held(
    pins: &PinnedDomains,
    entries: &[&ChartData<'_>],
    scales: &ScaleSet,
) -> crate::past_ends::FixedEnds {
    let Some(first) = entries.first() else {
        return crate::past_ends::FixedEnds::default();
    };
    if !axis_keys_apply(scales) {
        return crate::past_ends::FixedEnds::default();
    }
    let pins = pins_yielding_to_navigation(pins, first);
    let held = |written: bool, pin: &Option<crate::scale::PinnedDomain>, channel: Channel| {
        written
            && scales.get(channel).is_some_and(|scale| {
                written_ends_apply(scale)
                    && pin.as_ref().is_some_and(|p| p.applied_to(scale).is_some())
            })
    };
    crate::past_ends::FixedEnds {
        x: held(pins.x_written.is_some(), &pins.x, Channel::X),
        y: held(pins.y_written.is_some(), &pins.y, Channel::Y),
    }
}

/// `pins` with every axis the reader has navigated dropped. The colour pins stay:
/// navigation moves positions, not colours.
///
/// The view extent is already on the scale by the time a pin would be applied
/// (`infer_multi_mark_scales` ends with it), so re-domaining a navigated axis
/// onto its pin would silently undo the pan or zoom that produced it.
fn pins_yielding_to_navigation(pins: &PinnedDomains, entry: &ChartData<'_>) -> PinnedDomains {
    let Some(extent) = entry.view_extent else {
        return pins.clone();
    };
    PinnedDomains {
        x: extent.x.is_none().then(|| pins.x.clone()).flatten(),
        y: extent.y.is_none().then(|| pins.y.clone()).flatten(),
        x_written: pins.x_written.filter(|_| extent.x.is_none()),
        y_written: pins.y_written.filter(|_| extent.y.is_none()),
        colour: pins.colour.clone(),
        colour_names: pins.colour_names.clone(),
        stroke: pins.stroke.clone(),
    }
}

/// Put the scales back onto their unsampled domains, in place.
///
/// A continuous positional scale is WIDENED to cover the unsampled extent —
/// the union of what it already carries and what was measured. A colour scale's
/// category list is replaced by the unsampled set in [`order_categories`]'
/// order, and a band scale's by the unsampled order as measured. A linear or
/// logarithmic colour ramp takes the kind and domain [`complete_ramps`] found.
/// A scale kind not named there keeps what the drawn rows implied and is NOT restored here —
/// see [`unrestorable_under_sampling`], which is the refusal that keeps a plot
/// carrying one from being sampled at all.
///
/// The union is what makes this land on the complete render's domain rather
/// than near it. A complete plot's positional domain is the union over its
/// marks of each mark's full extent; for a sampled mark that is the measured
/// extent, and for a mark the rate never reached — an aggregating sibling, whose
/// rows are bins — it is the extent already on the scale, which no measurement
/// carries. Replacing instead of widening drops the second, and with it the
/// half-bin and KDE-tail widening `augment_scales` contributes and the zero
/// baseline a bar mark anchors.
pub fn apply_unsampled_domains(scales: &mut ScaleSet, domains: &UnsampledDomains) {
    for (channel, bound) in [(Channel::X, domains.x), (Channel::Y, domains.y)] {
        let Some((lo, hi)) = bound else { continue };
        let Some(scale) = scales.get(channel) else {
            continue;
        };
        if matches!(
            scale,
            Scale::Linear { .. } | Scale::Pow { .. } | Scale::Time { .. }
        ) {
            let lo = scale.domain_min().map_or(lo, |drawn| drawn.min(lo));
            let hi = scale.domain_max().map_or(hi, |drawn| drawn.max(hi));
            let widened = override_scale_domain(scale, lo, hi);
            scales.insert(channel, widened);
        }
    }

    for &channel in Channel::all() {
        let Some(scale) = scales.get(channel) else {
            continue;
        };
        let restored = match scale {
            Scale::Colour { palette, .. } => restored_colour_categories(scale, domains, channel)
                .map(|categories| Scale::Colour {
                    categories,
                    palette: palette.clone(),
                }),
            Scale::Band {
                range_start,
                range_end,
                padding,
                spacing,
                ..
            } => restored_band_categories(scale, domains, channel).map(|categories| Scale::Band {
                categories,
                range_start: *range_start,
                range_end: *range_end,
                padding: *padding,
                spacing: *spacing,
            }),
            _ => restored_ramp(scale, domains, channel),
        };
        if let Some(restored) = restored {
            scales.insert(channel, restored);
        }
    }
}

/// Why a channel's domain cannot be put back once its rows are sampled.
///
/// Carried out with the channel rather than reconstructed by the caller,
/// because a refusal that names the channel and then guesses at the mechanism
/// is a sentence a reader can act on and be wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unrestorable {
    /// A band scale whose unsampled category order was not measured — a channel
    /// bound to something other than a plain column, a measurement that failed,
    /// or one that came back missing a category the sample drew. Its order is
    /// where the marks ARE, so without that measurement there is nothing to put
    /// back.
    BandUnmeasured,
    /// A colour ramp, or the steps cut from one, that a sampled mark feeds and
    /// whose unsampled `(min, max)` was not measured: a channel bound to
    /// something other than a plain number column, or a measurement that
    /// failed. The same value would take a different colour in the two renders.
    RampUnmeasured,
    /// A quantile colour scale a sampled mark feeds. Its cuts are taken from
    /// every value and not from the two ends, so an extent does not put them
    /// back.
    QuantileCuts,
    /// A colour scale whose unsampled value set was not measured — a channel
    /// named as a literal colour or a `$param`, a measurement that failed, or
    /// one that came back missing a category the sample drew. Nothing changed
    /// for it, so the refusal that stood before the restoration existed stands.
    ColourUnmeasured,
    /// A square-root radius scale (`Channel::R`) anchored to the drawn rows'
    /// extent and positive first quartile — a sample would resize the bubbles
    /// (`sqrt_radius_scale_is_refused_under_sampling`).
    RadialAnchor,
    /// A symbol scale (`Channel::Symbol`) whose categories were inferred from
    /// the drawn rows rather than an explicit `symbolDomain` — a sample could
    /// drop or reorder categories and reassign shapes.
    SymbolAnchor,
}

impl Unrestorable {
    /// The clause a refusal puts after the channel's name.
    #[must_use]
    pub fn reason(self) -> &'static str {
        match self {
            Self::BandUnmeasured => {
                "a band scale whose unsampled category order was not measured, and its order is \
                 where the marks are"
            }
            Self::RampUnmeasured => {
                "a colour ramp over the drawn rows whose unsampled extent was not measured"
            }
            Self::QuantileCuts => {
                "a quantile colour scale cut from the drawn rows, which a sample would cut \
                 elsewhere"
            }
            Self::ColourUnmeasured => "a colour scale whose unsampled value set was not measured",
            Self::RadialAnchor => {
                "a square-root radius scale anchored to the drawn rows, which a sample would resize"
            }
            Self::SymbolAnchor => {
                "a symbol scale whose categories were inferred from the drawn rows, which a \
                 sample could drop or reorder"
            }
        }
    }
}

/// The channels of `scales` whose domain a sample would move and
/// [`apply_unsampled_domains`] cannot put back, each with its reason — empty
/// when the plot is safe to sample.
///
/// **This exists because the alternative is a confidently wrong picture.** A
/// categorical domain is a LIST and the palette slot a category gets is its
/// index in that list, so whatever decides the list decides the colours.
/// Inferred in first-appearance order over the drawn rows, the decider was the
/// scan — and a class drawn amber in the complete render came out teal in the
/// sampled one. That is not visible to the reader: the notice says rows were
/// dropped, and says nothing about the legend having been rewritten.
///
/// What each kind can be offered, and why they differ:
///
/// - [`Scale::Colour`] — restorable, and refused only when the restoration is
///   not on offer. [`order_categories`] takes the scan out of the ordering and
///   [`UnsampledDomains::categories`] carries the set the complete render would
///   have seen, so the sampled list and the complete one are the same list. A
///   channel with no measured set — a `$param` fill, a literal colour, a
///   non-string column, a query that failed — is still refused, because for it
///   nothing has changed.
/// - [`Scale::Band`] — restorable, and refused on the same terms. What it needs
///   back is the ORDER rather than the set, because a category's index in the
///   list is the slot it occupies along the axis and the query that produced
///   the rows may have ordered them deliberately. So the ordering rule that
///   fixes a colour scale is not applied here; the order is measured on the
///   unsampled rows and installed as measured, and
///   [`UnsampledDomains::band_categories`] carries it. A channel with no
///   measured order is still refused.
/// - [`Scale::Sequential`], [`Scale::LogSequential`] and the
///   [`Scale::Quantized`] steps cut from a ramp — restorable from the
///   unsampled `(min, max)` in [`UnsampledDomains::ramps`], and refused when a
///   sampled mark feeds the ramp and that was not measured. A ramp no sampled
///   mark feeds, such as the counts of a hexbin beside the sampled dots, is
///   over rows the sample never touched and is not refused.
/// - [`Scale::Quantile`] — refused when a sampled mark feeds it, because its
///   cuts are taken from the values between the ends as well as the ends.
/// - [`Scale::Diverging`] — neither restored nor refused: a sampled plot draws
///   it about the pivot and reach of the drawn rows.
///
/// Ask this of the scales [`apply_unsampled_domains`] has already run over. The
/// private helper both share answers the same for a restored scale as for the
/// scale it restored, so the two calls agree in either order.
#[must_use]
pub fn unrestorable_under_sampling(
    scales: &ScaleSet,
    domains: &UnsampledDomains,
) -> Vec<(Channel, Unrestorable)> {
    Channel::all()
        .iter()
        .copied()
        .filter_map(|c| match scales.get(c) {
            Some(scale @ Scale::Band { .. }) => restored_band_categories(scale, domains, c)
                .is_none()
                .then_some((c, Unrestorable::BandUnmeasured)),
            Some(
                Scale::Sequential { .. } | Scale::LogSequential { .. } | Scale::Quantized { .. },
            ) => (domains.ramp_for(c) == Some(None)).then_some((c, Unrestorable::RampUnmeasured)),
            Some(Scale::Quantile { .. }) => {
                domains.ramp_for(c).map(|_| (c, Unrestorable::QuantileCuts))
            }
            Some(scale @ Scale::Colour { .. }) => restored_colour_categories(scale, domains, c)
                .is_none()
                .then_some((c, Unrestorable::ColourUnmeasured)),
            Some(Scale::Sqrt {
                anchored_to_data: true,
                ..
            }) => Some((c, Unrestorable::RadialAnchor)),
            Some(Scale::Symbol {
                anchored_to_data: true,
                ..
            }) => Some((c, Unrestorable::SymbolAnchor)),
            _ => None,
        })
        .collect()
}

/// Infer the shared scale set for a multi-mark plot: `infer_scales_multi` to
/// union column domains, then each mark's `augment_scales` (regression extents,
/// 1D-density perpendicular axis, the density-family Fill Sequential and half-bin
/// widening), then the zero-baseline anchor, then the first entry's view extent —
/// and, for a plot asking for an equal-aspect frame, `augment_scales` again over
/// the navigated domain (see the note on that last step).
/// The inference half of [`build_multi_mark_scene`], extracted so a live rebuild
/// can re-infer FRESH scales from the current batches and fold them against the
/// launch set via [`crate::scale::anchor_scales`]. Callers guarantee `entries`
/// is non-empty.
fn infer_multi_mark_scales(entries: &[&ChartData<'_>], ink: ChartInk) -> ScaleSet {
    let layout = &entries[0].layout;

    // Collect (batch, channel_map) pairs for multi-scale inference.
    let pairs: Vec<(&RecordBatch, &ChannelMap)> =
        entries.iter().map(|d| (d.batch, d.channel_map)).collect();

    let mut scales = infer_scales_multi_in(&pairs, layout.x_range(), layout.y_range(), ink);
    apply_axis_tuning(&mut scales, entries);
    // Record the un-inset plot frame so `frameAnchor` labels stay aligned with
    // the plot frame rather than shifting inward with scale insets.
    scales.set_plot_frame((
        layout.plot_x_start(),
        layout.plot_x_end(),
        layout.plot_y_start(),
        layout.plot_y_end(),
    ));
    scales.set_tile_width(layout.width);
    if let Some(extent) = entries[0].view_extent {
        scales.set_view_extent_axes(extent.x.is_some(), extent.y.is_some());
    }

    // Let each mark contribute positional scales generic column inference can't
    // supply (regression's x/y extents, 1D-density's perpendicular axis).
    for entry in entries {
        if entry.channel_map.mark_projection().is_undrawable() {
            continue;
        }
        entry.renderer.augment_scales(
            &mut scales,
            entry.batch,
            entry.channel_map,
            layout.x_range(),
            layout.y_range(),
        );
    }

    show_the_globe(&mut scales, entries);

    // Anchor value axes at zero for any mark that needs it (e.g. bars).
    let mut zero_channels: Vec<Channel> = Vec::new();
    for entry in entries {
        if let Some(ch) = entry
            .renderer
            .zero_baseline_channel_for_map(entry.channel_map)
        {
            if !zero_channels.contains(&ch) {
                zero_channels.push(ch);
            }
        }
    }
    for ch in zero_channels {
        if let Some(scale) = scales.get(ch) {
            let zeroed = extend_domain_to_zero(scale);
            scales.insert(ch, zeroed);
        }
    }

    // Apply view extent from the first entry (shared navigation).
    if let Some(extent) = entries[0].view_extent {
        if let Some((x_min, x_max)) = extent.x {
            // A batch with no rows under this extent (a mark queried clean
            // and drew no rows — the empty-under-navigation fallback in
            // `brightfield_shell::pipeline::compose_from_results`) infers no
            // scale: `infer_column_scale` finds no value to read a domain
            // off, whether the batch is empty by navigation or by
            // construction. There is no existing scale to override in that
            // case; the navigated bounds ARE the domain instead, at the
            // plot's own pixel range — the same domain
            // `override_scale_domain` would have produced from a real one.
            let base = scales
                .get(Channel::X)
                .cloned()
                .unwrap_or_else(|| Scale::Linear {
                    domain_min: x_min,
                    domain_max: x_max,
                    range_start: layout.x_range().0,
                    range_end: layout.x_range().1,
                    tuning: crate::scale::Tuning::PLAIN,
                });
            let overridden = override_scale_domain(&base, x_min, x_max);
            scales.insert(Channel::X, overridden);
        }
        if let Some((y_min, y_max)) = extent.y {
            let base = scales
                .get(Channel::Y)
                .cloned()
                .unwrap_or_else(|| Scale::Linear {
                    domain_min: y_min,
                    domain_max: y_max,
                    range_start: layout.y_range().0,
                    range_end: layout.y_range().1,
                    tuning: crate::scale::Tuning::PLAIN,
                });
            let overridden = override_scale_domain(&base, y_min, y_max);
            scales.insert(Channel::Y, overridden);
        }

        // The override above writes the navigated (x_min, x_max) / (y_min,
        // y_max) verbatim, at the current pixel range, without regard to
        // aspect. For an equal-aspect mark (the point map's `aspectRatio: 1`)
        // that leaves the two axes' px-per-unit free to disagree the moment
        // the pane's pixel range stops matching the ratio the domain was fit
        // to — the case a resize AFTER a pan or zoom lands in: the domain the
        // analyst navigated to holds still (as it should — see
        // `DotRenderer::augment_scales`'s own doc), the pixel range follows
        // the new box, and the step that re-squares the two against each
        // other is this one, run again over the navigated frame rather than
        // skipped because a frame is already installed.
        //
        // Re-running `augment_scales` here re-fits THIS domain (now the
        // navigated one, already installed above) to the current pixel
        // range: a no-op for a mark that does not ask for equal aspect, per
        // `augment_scales_without_the_flag_leaves_scales_untouched`, and for
        // one that does, it widens the navigated domain's narrower axis just
        // enough to match the other's px-per-unit — the same fit
        // `DotRenderer::augment_scales` already computes at open, applied a
        // second time over the frame the analyst chose rather than over the
        // whole column. A navigation whose domain already matched the new
        // aspect — an unnavigated resize, or a resize back to the box the
        // extent was set at — comes out unchanged, since the fit of an
        // already-fit domain maps back to itself.
        scales.set_navigated_axes(extent.x.is_some(), extent.y.is_some());
        for entry in entries {
            if entry.channel_map.mark_projection().is_undrawable() {
                continue;
            }
            entry.renderer.augment_scales(
                &mut scales,
                entry.batch,
                entry.channel_map,
                layout.x_range(),
                layout.y_range(),
            );
        }
    }

    // Again, for a scale a mark brought itself and for the ranges the steps
    // above set from the layout.
    apply_axis_tuning(&mut scales, entries);
    scales
}

/// Give a plot that draws its globe (a `sphere` or a `graticule`) the frame the
/// projection has with no data on it, as Observable Plot gives every projected
/// plot, so the outline is in view whatever its other layers hold. A projected
/// plot with neither mark keeps the frame its data fits.
fn show_the_globe(scales: &mut ScaleSet, entries: &[&ChartData<'_>]) {
    let projection = entries
        .iter()
        .filter(|entry| entry.renderer.globe().is_some())
        .find_map(|entry| entry.channel_map.projection());
    if let (Some(projection), Some(entry)) = (projection, entries.first()) {
        crate::mark::fit_globe(
            scales,
            projection,
            entry.layout.x_range(),
            entry.layout.y_range(),
        );
    }
}

/// The graticule a projected plot draws and labels by itself, and whether it is
/// still to be drawn: a `graticule` mark among `entries` draws its own lines, and
/// takes the labels.
fn plot_graticule(
    scales: &ScaleSet,
    entries: &[&ChartData<'_>],
) -> Option<(crate::mark::PlotGraticule, bool)> {
    let graticule = crate::mark::PlotGraticule::of(scales)?;
    let marked = entries
        .iter()
        .any(|entry| entry.renderer.globe() == Some(crate::mark::GlobeMark::Graticule));
    Some(match scales.projection().filter(|_| marked) {
        Some(projection) => (graticule.every_ten(projection), false),
        None => (graticule, true),
    })
}

/// Which implicit axes and grids a plot draws after applying explicit `axis*`
/// and `grid*` mark suppression rules.
#[derive(Clone, Copy, Debug)]
struct ImplicitChrome {
    x_axis: bool,
    y_axis: bool,
    fx_axis: bool,
    fy_axis: bool,
    x_grid: bool,
    y_grid: bool,
}

fn implicit_chrome(entries: &[&ChartData<'_>], grid: GridLines) -> ImplicitChrome {
    let has_mark = |kind: AxisMarkKind| {
        entries
            .iter()
            .any(|e| e.channel_map.axis_mark().is_some_and(|am| am.kind == kind))
    };
    let overrides = entries
        .first()
        .map(|e| e.channel_map.plot_axis_overrides())
        .unwrap_or_default();
    let show_axis = |state: ImplicitAxisState, explicit_kind: AxisMarkKind| {
        if !has_mark(explicit_kind) {
            true
        } else {
            state == ImplicitAxisState::On
        }
    };
    let show_grid = |explicit: bool, default_on: bool, explicit_kind: AxisMarkKind| {
        default_on && (explicit || !has_mark(explicit_kind))
    };
    ImplicitChrome {
        x_axis: show_axis(overrides.x, AxisMarkKind::AxisX),
        y_axis: show_axis(overrides.y, AxisMarkKind::AxisY),
        fx_axis: show_axis(overrides.fx, AxisMarkKind::AxisFx),
        fy_axis: show_axis(overrides.fy, AxisMarkKind::AxisFy),
        x_grid: show_grid(overrides.x_grid_explicit, grid.x, AxisMarkKind::GridX),
        y_grid: show_grid(overrides.y_grid_explicit, grid.y, AxisMarkKind::GridY),
    }
}

/// Frame-drawing options shared across axis layout, gridlines, and multi-mark
/// scene composition.
#[derive(Clone, Copy, Debug)]
struct FrameOptions<'a> {
    draw_inline_legend: bool,
    titles: &'a ResolvedTitles,
    tick_counts: TickCounts,
    tick_formats: &'a TickFormats,
    grid: GridLines,
    rows_past: PastEnds,
    has_sample_notice: bool,
    strip_chrome: bool,
}

/// The top and bottom a y title is held between: below the plot's heading,
/// and above the sampling notice and any x title drawn under it.
fn y_title_bounds(
    layout: &ChartLayout,
    frame: &FrameOptions<'_>,
    x_title: Option<Rect>,
) -> (f64, f64) {
    let top = frame
        .titles
        .plot
        .as_deref()
        .map_or(0.0, |title| y_title_top_bound(title, layout.width));
    let mut bottom = if frame.has_sample_notice {
        (layout.height - crate::sample_notice::NOTICE_BAND).max(0.0)
    } else {
        layout.height
    };
    if let Some(x_title) = x_title.filter(|t| t.x0 <= y_title_right_edge() + 4.0) {
        bottom = bottom.min((x_title.y0 - 4.0).max(0.0));
    }
    (top, bottom)
}

/// Draw a plot's two positional axes into `scene` and say where their parts
/// are: the one routine the drawn scene and [`plot_axis_targets`] both run, so
/// what a pointer is told is an axis's title, labels and line is what was drawn.
fn draw_axes(
    scene: &mut Scene,
    layout: &ChartLayout,
    scales: &ScaleSet,
    frame: &FrameOptions<'_>,
    implicit: ImplicitChrome,
    ink: ChartInk,
) -> PlotAxes {
    let x = scales
        .get(Channel::X)
        .filter(|_| implicit.x_axis)
        .map(|x_scale| {
            let x_ticks = compute_ticks_formatted(
                x_scale,
                frame.tick_counts.x_target(),
                frame.tick_formats.x.as_ref(),
            );
            let reserves = axis_count_reserves(x_scale, frame.rows_past.x, true);
            render_x_axis_with_reserves(
                scene,
                layout,
                &x_ticks,
                frame.titles.x.as_deref(),
                reserves,
                ink,
            )
        });
    let y = scales
        .get(Channel::Y)
        .filter(|_| implicit.y_axis)
        .map(|y_scale| {
            let y_ticks = compute_ticks_formatted(
                y_scale,
                frame.tick_counts.y_target(),
                frame.tick_formats.y.as_ref(),
            );
            let reserves = axis_count_reserves(y_scale, frame.rows_past.y, false);
            render_y_axis_with_options(
                scene,
                layout,
                &y_ticks,
                YAxisOptions {
                    title: frame.titles.y.as_deref(),
                    title_reserves: reserves,
                    title_bounds: y_title_bounds(layout, frame, x.as_ref().and_then(|a| a.title)),
                    ellipsize_labels: axis_kind(y_scale) == Some(AxisKind::Category),
                },
                ink,
            )
        });
    PlotAxes { x, y }
}

/// **Where each part of a plot's axes is**, for the shell to aim a pointer at.
///
/// The extents are those of the axes [`build_multi_mark_scene_pinned`] draws
/// from the same `entries`, `titles`, `tick_counts`, `tick_formats` and `scales`:
/// this runs the routine that draws them into a scene it throws away, so a
/// label the draw thins, nudges, rotates or drops is reported as drawn. A plot
/// that draws no frame (a geo mark) draws no axis and reports none, and so does
/// a plot with no scale on a channel.
///
/// The rects are in the plot's own scene, the tile's top-left corner at the
/// origin.
#[must_use]
pub fn plot_axis_targets(
    entries: &[&ChartData<'_>],
    titles: &ResolvedTitles,
    tick_counts: TickCounts,
    tick_formats: &TickFormats,
    scales: &ScaleSet,
) -> PlotAxes {
    plot_axis_targets_with_rows_past(
        entries,
        titles,
        tick_counts,
        tick_formats,
        scales,
        PastEnds::default(),
    )
}

/// [`plot_axis_targets`] with the plot's out-of-range row counts, so an axis
/// title truncated or shifted to share its row with counts reports the rect it
/// was actually drawn in.
#[must_use]
pub fn plot_axis_targets_with_rows_past(
    entries: &[&ChartData<'_>],
    titles: &ResolvedTitles,
    tick_counts: TickCounts,
    tick_formats: &TickFormats,
    scales: &ScaleSet,
    rows_past: PastEnds,
) -> PlotAxes {
    let Some(first) = entries.first() else {
        return PlotAxes::default();
    };
    if entries
        .iter()
        .any(|e| e.renderer.suppresses_frame(e.channel_map))
    {
        return PlotAxes::default();
    }
    let frame = FrameOptions {
        draw_inline_legend: false,
        titles,
        tick_counts,
        tick_formats,
        grid: GridLines::default(),
        rows_past,
        has_sample_notice: entries.iter().any(|e| e.sample.is_some()),
        strip_chrome: false,
    };
    draw_axes(
        &mut Scene::new(),
        &first.layout,
        scales,
        &frame,
        implicit_chrome(entries, frame.grid),
        scales.ink(),
    )
}

/// Draw a multi-mark plot's background, grid, marks, axes, and inline legend
/// against an ALREADY-RESOLVED `scales`. The shared drawing half of
/// [`build_multi_mark_scene`] (which infers `scales` first) and
/// [`build_multi_mark_scene_anchored`] (which folds a fresh inference against a
/// launch set), so both render byte-identical geometry from the same scale set.
/// `frame.tick_counts` is the plot's `xTicks`/`yTicks` target for both the grid
/// and the axis below — one resolved value, so the two cannot disagree about
/// how many ticks this plot draws. `frame.tick_formats` is the plot's
/// `xTickFormat`/`yTickFormat`, which sets the axis's tick text and, through
/// the width of that text, which ticks the axis has room to label. `frame.grid`
/// is the plot's `grid`/`xGrid`/`yGrid`: it decides whether an axis draws the
/// gridlines behind the marks, and leaves the axis line, its tick marks and its
/// labels where they were. Callers guarantee `entries` is non-empty.
fn draw_multi_mark_scene(
    entries: &[&ChartData<'_>],
    frame: &FrameOptions<'_>,
    scales: &ScaleSet,
) -> (Scene, Vec<usize>) {
    let layout = &entries[0].layout;
    // One canvas per plot, read off the scale set the marks will draw against —
    // so the frame's chrome and the ink inside it cannot disagree about the mode.
    let ink = scales.ink();
    let mut scene = Scene::new();
    render_background(&mut scene, layout, ink);

    // A frame-suppressing mark (geo — it projects its own coordinate space and
    // reads as a map) or a stripped mini-map drops the grid + axes for the
    // whole plot while keeping all mark layers (including country backdrops).
    let suppress_frame = frame.strip_chrome
        || entries
            .iter()
            .any(|e| e.renderer.suppresses_frame(e.channel_map));

    let implicit = implicit_chrome(entries, frame.grid);
    // Grid lines (behind marks), on each axis the plot did not switch off or
    // supersede with an explicit grid mark.
    if !suppress_frame {
        if let Some(x_scale) = scales.get(Channel::X).filter(|_| implicit.x_grid) {
            let x_ticks = compute_ticks_formatted(
                x_scale,
                frame.tick_counts.x_target(),
                frame.tick_formats.x.as_ref(),
            );
            render_x_grid(&mut scene, layout, &x_ticks, ink);
        }
        if let Some(y_scale) = scales.get(Channel::Y).filter(|_| implicit.y_grid) {
            let y_ticks = compute_ticks_formatted(
                y_scale,
                frame.tick_counts.y_target(),
                frame.tick_formats.y.as_ref(),
            );
            render_y_grid(&mut scene, layout, &y_ticks, ink);
        }
    }

    // A projected plot's graticule: ONE per plot, stroked before any layer so
    // every layer's marks sit on it, and labelled below where the axes would be.
    let graticule = (!frame.strip_chrome)
        .then(|| plot_graticule(scales, entries))
        .flatten();

    // Render each mark layer. Ordinary marks (and any graticule) share a plot-
    // area clip; frame-anchored annotations (e.g. `frameAnchor: right, dx: 25`)
    // switch to the outer chart rect so outward offsets into declared margins
    // stay visible. An undrawable layer pushes no clip and emits no geometry.
    let plot_clip = plot_area_rect(layout);
    let chart_clip = Rect::new(0.0, 0.0, layout.width, layout.height);
    let mut active_clip: Option<bool> = None;
    let mut set_clip = |scene: &mut Scene, use_chart_clip: bool| {
        if active_clip != Some(use_chart_clip) {
            if active_clip.is_some() {
                scene.pop_layer();
            }
            let rect = if use_chart_clip {
                &chart_clip
            } else {
                &plot_clip
            };
            scene.push_clip_layer(Fill::NonZero, Affine::IDENTITY, rect);
            active_clip = Some(use_chart_clip);
        }
    };
    if let Some((graticule, true)) = &graticule {
        set_clip(&mut scene, false);
        graticule.stroke(&mut scene, ink.grid);
    }
    let mut blank = Vec::new();
    for (i, entry) in entries.iter().enumerate() {
        // A layer the plot's projection leaves undrawable is named by the
        // parser's `MarkCannotProject`, with the reason that is true; it is not
        // a layer that tried and drew nothing, and must emit no geometry.
        if entry.channel_map.mark_projection().is_undrawable() {
            continue;
        }
        // Facet axis and grid marks have no facet scale on an unsplit plot and
        // emit no geometry; mark them blank without pushing an empty clip.
        if entry
            .channel_map
            .axis_mark()
            .is_some_and(|am| am.kind.is_facet())
        {
            blank.push(i);
            continue;
        }
        set_clip(
            &mut scene,
            entry.channel_map.frame_anchor().is_some() || !entry.renderer.clips_to_plot(),
        );
        let before = scene.encoding().draw_tags.len();
        if let Some(am) = entry
            .channel_map
            .axis_mark()
            .filter(|am| matches!(am.kind, AxisMarkKind::AxisX | AxisMarkKind::AxisY))
        {
            let fallback = if frame.strip_chrome {
                None
            } else {
                match am.kind {
                    AxisMarkKind::AxisX if !implicit.x_axis => frame.titles.x.as_deref(),
                    AxisMarkKind::AxisY if !implicit.y_axis => frame.titles.y.as_deref(),
                    _ => None,
                }
            };
            render_axis_mark_on_panel(
                &mut scene,
                entry.batch,
                entry.channel_map,
                scales,
                am.kind,
                true,
                fallback,
            );
        } else {
            render_entry(&mut scene, entry, scales);
        }
        if scene.encoding().draw_tags.len() == before {
            blank.push(i);
        }
    }
    if active_clip.is_some() {
        scene.pop_layer();
    }

    // Axes (on top of marks), each carrying its resolved title (Derive already
    // resolved to a field name upstream; None = suppressed / underivable).
    if !suppress_frame {
        draw_axes(&mut scene, layout, scales, frame, implicit, ink);
    }
    if let Some((graticule, _)) = &graticule {
        let (meridians, parallels) = graticule.edge_ticks();
        crate::axis::render_graticule_labels(&mut scene, layout, &meridians, &parallels, ink);
    }

    draw_overlays(&mut scene, layout, entries, frame, scales);
    (scene, blank)
}

/// What a plot draws over its marks and axes: its title, an inline colour
/// legend and the sampling notice.
fn draw_overlays(
    scene: &mut Scene,
    layout: &ChartLayout,
    entries: &[&ChartData<'_>],
    frame: &FrameOptions<'_>,
    scales: &ScaleSet,
) {
    let ink = scales.ink();
    // Per-plot title, above the frame (the top margin has grown to make room).
    if !frame.strip_chrome {
        if let Some(plot_title) = frame.titles.plot.as_deref() {
            render_plot_title(scene, layout, plot_title, ink);
        }
    }

    // Colour legend — unless a standalone `legend:` node has relocated it.
    if frame.draw_inline_legend && !frame.strip_chrome {
        if let Some(fill_scale) = scales
            .get(Channel::Fill)
            .or_else(|| scales.get(Channel::Stroke))
        {
            render_colour_legend(scene, layout, fill_scale, ink);
        }
    }

    // The sampling notice, last, so nothing draws over it. PER PLOT, from this
    // plot's own entries — a dashboard may hold one sampled plot beside a
    // complete one, and a page-level device would mark the complete one too.
    if !frame.strip_chrome {
        if let Some(fact) = entries.iter().find_map(|e| e.sample) {
            render_sample_notice(scene, layout, fact);
        }
    }
}

/// Whether a blank layer had rows that should have drawn something, so
/// [`why_drew_nothing`] ought to report it.
///
/// A layer with zero rows in its batch (e.g. emptied by a crossfilter), or a
/// layer whose own `filter:` column validly evaluated to falsy on every row,
/// legitimately draws nothing. A layer whose `filter:` column is absent from
/// its batch still reports so the missing column is surfaced.
#[must_use]
pub fn layer_has_rows_to_draw(entry: &ChartData<'_>) -> bool {
    if entry.batch.num_rows() == 0 {
        return false;
    }
    match crate::mark::filter_rows_for_mark(entry.batch, entry.channel_map) {
        crate::mark::MarkFilterRows::Unfiltered | crate::mark::MarkFilterRows::MissingColumn(_) => {
            true
        }
        crate::mark::MarkFilterRows::Filtered { rows, .. } => !rows.is_empty(),
    }
}

/// Why a layer that had rows laid down no ink, in words, for the note its
/// plot shows: what it needed that its rows or its scales did not give it.
///
/// A fragment that follows the colon of the note's sentence, so it starts in
/// lower case and has no full stop. A position is named as a reader sees
/// it, with its key beside it. Asked of a layer [`DrawnPlot::blank`] names.
///
/// The first answer that holds is the one given:
///
/// - its `fx` or `fy` names a column its rows do not have;
/// - its `filter` names a column its rows do not have;
/// - a channel the mark draws as bands is on a scale with no bands (a written
///   `xScale` on a bar's band axis, say);
/// - a channel it binds names a column its rows do not have;
/// - a positional channel it binds has no scale;
/// - an area has a band axis (names, or a band another layer put on the axis),
///   which it does not draw on;
/// - a line or an area placed rows but had no series of two points to join;
/// - otherwise, no row held values it could place.
#[must_use]
pub fn why_drew_nothing(entry: &ChartData<'_>, scales: &ScaleSet, kind: MarkKind) -> String {
    let cm = entry.channel_map;
    if let Some((key, col)) = missing_split_column(entry.batch, cm.facets()) {
        return format!("its `{key}` uses the column `{col}`, which its data does not have");
    }
    let filtered_batch = match crate::mark::filter_rows_for_mark(entry.batch, cm) {
        crate::mark::MarkFilterRows::MissingColumn(col) => {
            return format!("its `filter` uses the column `{col}`, which its data does not have");
        }
        crate::mark::MarkFilterRows::Filtered { batch, .. } => Some(batch),
        crate::mark::MarkFilterRows::Unfiltered => None,
    };
    let drawn_batch = filtered_batch.as_ref().unwrap_or(entry.batch);
    for channel in crate::channel::band_channels_of(kind) {
        if !cm.has(channel) {
            continue;
        }
        let Some(scale) = scales.get(channel) else {
            continue;
        };
        if matches!(scale, Scale::Band { .. }) {
            continue;
        }
        let what = cm
            .get(channel)
            .and_then(|col| entry.batch.schema().index_of(col).ok())
            .map(|i| column_kind(entry.batch.schema().field(i).data_type()))
            .unwrap_or("a column");
        return format!(
            "its {} is {what} on {} scale, but this layer needs categories there",
            channel_words(channel),
            scale_kind(scale),
        );
    }
    for (channel, col) in cm.iter() {
        if entry.batch.schema().index_of(col).is_err() {
            return format!(
                "its {} uses the column `{col}`, which its data does not have",
                channel_words(*channel)
            );
        }
    }
    for channel in [Channel::X, Channel::Y] {
        if cm.has(channel) && scales.get(channel).is_none() {
            return format!("its {} has no axis to sit on", channel_words(channel));
        }
    }
    // An area reads its positions on a continuous or time scale, so it has no
    // place on a band axis (names, or a band a bar/cell put on the axis). Its
    // rows count as placed through the band all the same, which would send the
    // reason below astray.
    if matches!(kind, MarkKind::Area | MarkKind::AreaX | MarkKind::AreaY) {
        for channel in [Channel::X, Channel::Y] {
            if cm.has(channel) && matches!(scales.get(channel), Some(Scale::Band { .. })) {
                let what = cm
                    .get(channel)
                    .and_then(|col| entry.batch.schema().index_of(col).ok())
                    .map(|i| column_kind(entry.batch.schema().field(i).data_type()))
                    .unwrap_or("a column");
                return format!(
                    "its {} is {what} drawn as categories, and an area cannot be drawn across \
                     categories",
                    channel_words(channel)
                );
            }
        }
    }
    // A line or an area joins a series' points, and a series with one point
    // has nothing to join. When no row placed at all, the reason below is the
    // true one instead.
    let joined = match kind {
        MarkKind::Line | MarkKind::LineX | MarkKind::LineY => Some("a line"),
        MarkKind::Area | MarkKind::AreaX | MarkKind::AreaY => Some("an area"),
        _ => None,
    };
    if let Some(shape) = joined {
        if crate::mark::rows_placed(drawn_batch, cm, scales) > 0 {
            return format!("{shape} needs at least two points to join, and no series had two");
        }
    }
    match drawn_batch.num_rows() {
        0 => match entry.batch.num_rows() {
            1 => "its one row did not pass its `filter`".to_string(),
            rows => format!("none of its {rows} rows passed its `filter`"),
        },
        1 => "its one row had no values it could draw".to_string(),
        rows => format!("none of its {rows} rows had values it could draw"),
    }
}

/// A channel as [`why_drew_nothing`] names it: the position a reader sees,
/// with the key the file wrote beside it.
fn channel_words(channel: Channel) -> String {
    match channel {
        Channel::X => "horizontal position (`x`)".to_string(),
        Channel::Y => "vertical position (`y`)".to_string(),
        other => format!("`{}` setting", other.wire_name()),
    }
}

/// What a column holds, in the words [`why_drew_nothing`] names it by.
fn column_kind(data_type: &arrow::datatypes::DataType) -> &'static str {
    use arrow::datatypes::DataType;
    match data_type {
        DataType::Int8
        | DataType::Int16
        | DataType::Int32
        | DataType::Int64
        | DataType::UInt8
        | DataType::UInt16
        | DataType::UInt32
        | DataType::UInt64
        | DataType::Float32
        | DataType::Float64
        | DataType::Decimal128(..) => "a number column",
        DataType::Timestamp(..) => "a timestamp column",
        DataType::Date32 => "a date column",
        DataType::Utf8 => "a text column",
        _ => "a column",
    }
}

/// A scale's kind, with its article, as [`why_drew_nothing`] names it.
fn scale_kind(scale: &Scale) -> &'static str {
    match scale {
        Scale::Linear { .. } => "a linear",
        Scale::Log { .. } => "a log",
        Scale::Symlog { .. } => "a symlog",
        Scale::Pow { .. } => "a power",
        Scale::Time { .. } => "a time",
        Scale::Band { .. } => "a band",
        _ => "a colour",
    }
}

/// Launch-anchored sibling of [`build_multi_mark_scene`]: infers FRESH scales
/// from the current `entries`, folds them against the immutable `launch` set via
/// [`crate::scale::anchor_scales`] (widen-only), and draws against the result —
/// returning the scene AND the anchored scales it rendered against (the caller
/// stores them as the plot's displayed set so brush/click inversion matches what
/// is on screen).
///
/// The cross-filter coordinator rebuilds every gesture (brush, point click,
/// slider, legend click) through this. A subset filter yields exactly `launch`,
/// so axes, colour assignments, and ramp anchoring hold still — a gesture reads
/// as FILTERING, not redrawing. A gesture that REWRITES the query (a slider
/// changing a `$param`) can surface rows outside the launch domain; the anchor
/// widens to keep them on-plot instead of clipping them into invisibility.
/// Returns `(empty scene, launch.clone())` for empty `entries`.
///
/// Draws at [`brightfield_spec::layout::DEFAULT_TICK_COUNT`], in the axis's own
/// tick text, with gridlines on both axes — like [`PinnedDomains`], a plot's
/// `xTicks`/`yTicks`, `xTickFormat`/`yTickFormat`, `grid`/`xGrid`/`yGrid` and
/// `xZero`/`xNice`/`yZero`/`yNice` and `xReverse`/`yReverse` and `colorReverse`
/// requests reach the static composition [`build_multi_mark_scene_pinned`] draws
/// (`crates/brightfield-shell/src/pipeline/compose.rs`), not this live rebuild path;
/// the caller does not carry the request to hand in. The launch set it folds
/// against is inferred by [`build_multi_mark_scene`] without the request,
/// so after a gesture an axis that
/// asked for zero or round ends is drawn at the data's own, one that asked
/// to run from high to low runs the default way, and a colour that asked to run
/// the other way runs as it does without the key.
pub fn build_multi_mark_scene_anchored(
    entries: &[&ChartData<'_>],
    draw_inline_legend: bool,
    titles: &ResolvedTitles,
    launch: &ScaleSet,
) -> (Scene, ScaleSet) {
    if entries.is_empty() {
        return (Scene::new(), launch.clone());
    }
    let fresh = infer_multi_mark_scales(entries, launch.ink());
    let anchored = crate::scale::anchor_scales(launch, fresh);
    let tick_formats = TickFormats::default();
    let frame = FrameOptions {
        draw_inline_legend,
        titles,
        tick_counts: TickCounts::default(),
        tick_formats: &tick_formats,
        grid: GridLines::default(),
        rows_past: PastEnds::default(),
        has_sample_notice: entries.iter().any(|e| e.sample.is_some()),
        strip_chrome: false,
    };
    let (scene, _) = draw_multi_mark_scene(entries, &frame, &anchored);
    (scene, anchored)
}

/// Compose pre-rendered plot scenes into one dashboard scene.
///
/// Each plot scene is built independently by the caller (its own axes/grid/
/// legend, domains unioned only *within* the plot) via [`build_multi_mark_scene`]
/// against a [`ChartLayout`] sized to the plot; this places each at its
/// `(origin_x, origin_y)` over a white dashboard background so inter-plot gaps
/// aren't transparent.
///
/// The live window hosts one element per plot (so each keeps independent
/// interaction); this single-composite path is used for the headless/PNG render
/// and shares the same per-plot scenes.
pub fn compose_dashboard(
    width: f64,
    height: f64,
    plots: &[(f64, f64, &Scene)],
    ink: ChartInk,
) -> Scene {
    let mut scene = Scene::new();
    render_background(&mut scene, &ChartLayout::new(width, height), ink);
    for (origin_x, origin_y, plot_scene) in plots {
        scene.append(plot_scene, Some(Affine::translate((*origin_x, *origin_y))));
    }
    scene
}

/// Slider widget geometry. These were once one half of a twin pair with the
/// retired gpui shell's slider element; with that twin deleted, this is the
/// single authority. Its two inks are [`ChartInk::slider_track`] (the mode's
/// warm gray step 5) and [`ChartInk::slider_thumb`] (the focus ink).
const SLIDER_THUMB_RADIUS: f64 = 7.0;
const SLIDER_TRACK_THICKNESS: f64 = 4.0;

/// Draw a slider widget (rounded track + circular thumb) into `scene` at the
/// dashboard-space rect `(x, y, width, height)`, the thumb at `frac` (0..1) along
/// the track. `frac` is the value's normalised position (`(value-min)/(max-min)`),
/// matching the live element's `thumb_fraction`. Used by the headless PNG dump to
/// preview the resting widget.
pub fn render_slider(
    scene: &mut Scene,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    frac: f64,
    ink: ChartInk,
) {
    let inset = SLIDER_THUMB_RADIUS;
    let track_left = x + inset;
    let track_w = (width - inset * 2.0).max(0.0);
    let cy = y + height / 2.0;

    let track = RoundedRect::new(
        track_left,
        cy - SLIDER_TRACK_THICKNESS / 2.0,
        track_left + track_w,
        cy + SLIDER_TRACK_THICKNESS / 2.0,
        SLIDER_TRACK_THICKNESS / 2.0,
    );
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        ink.slider_track,
        None,
        &track,
    );

    let thumb_cx = track_left + track_w * frac.clamp(0.0, 1.0);
    let thumb = Circle::new((thumb_cx, cy), SLIDER_THUMB_RADIUS);
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        ink.slider_thumb,
        None,
        &thumb,
    );
}

// Menu-family widget geometry. Like the SLIDER_* set above, these were once one
// half of a twin pair with the retired gpui shell's menu element; with that twin
// deleted, this is the single authority. Its five inks are the ChartInk
// `widget_*` fields: fill = chart surface, border = warm gray step 5 (the
// slider-track gray), label = primary ink, affordance (chevron / ring outline) =
// muted ink, active (selected dot / check) = Maritime focus ink.
/// Widget label text size (px).
const WIDGET_TEXT_SIZE: f32 = 12.0;
/// Vertical offset from a row's centre to the label baseline at
/// `WIDGET_TEXT_SIZE` (approximately half the cap height).
const WIDGET_BASELINE_NUDGE: f64 = 4.0;

/// Draw a resting `style: menu` widget: a square box with the
/// current value's label and a downward chevron affordance. Used by the
/// headless PNG dump to preview the closed menu exactly as the window hosts
/// it (the render_slider convention).
pub fn render_menu(
    scene: &mut Scene,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    label: &str,
    ink: ChartInk,
) {
    let bx = Rect::new(x + 0.5, y + 0.5, x + width - 0.5, y + height - 0.5);
    scene.fill(Fill::NonZero, Affine::IDENTITY, ink.widget_fill, None, &bx);
    scene.stroke(
        &Stroke::new(1.0),
        Affine::IDENTITY,
        ink.widget_border,
        None,
        &bx,
    );
    let cy = y + height / 2.0;
    crate::text::draw_text(
        scene,
        label,
        x + 10.0,
        cy + WIDGET_BASELINE_NUDGE,
        WIDGET_TEXT_SIZE,
        ink.widget_label,
        crate::text::TextAnchor::Start,
    );
    // Chevron: a small downward triangle at the right edge.
    let (cx0, cx1) = (x + width - 18.0, x + width - 8.0);
    let mut chevron = BezPath::new();
    chevron.move_to((cx0, cy - 2.5));
    chevron.line_to((cx1, cy - 2.5));
    chevron.line_to(((cx0 + cx1) / 2.0, cy + 3.5));
    chevron.close_path();
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        ink.widget_affordance,
        None,
        &chevron,
    );
}

/// Draw a resting `style: radio` widget: one
/// [`brightfield_spec::layout::RADIO_ROW_HEIGHT`] row per option — ring +
/// filled-when-selected Maritime dot + label — inside the
/// `22·N + RADIO_CHROME_PAD` rect the layout reserved (the shared-constant
/// contract).
pub fn render_radio(
    scene: &mut Scene,
    x: f64,
    y: f64,
    _width: f64,
    labels: &[String],
    selected: Option<usize>,
    ink: ChartInk,
) {
    use brightfield_spec::layout::{RADIO_CHROME_PAD, RADIO_ROW_HEIGHT};
    for (i, label) in labels.iter().enumerate() {
        let cy = y + RADIO_CHROME_PAD / 2.0 + RADIO_ROW_HEIGHT * (i as f64 + 0.5);
        let ring = Circle::new((x + 10.0, cy), 6.0);
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            ink.widget_fill,
            None,
            &ring,
        );
        scene.stroke(
            &Stroke::new(1.0),
            Affine::IDENTITY,
            ink.widget_affordance,
            None,
            &ring,
        );
        if selected == Some(i) {
            let dot = Circle::new((x + 10.0, cy), 3.0);
            scene.fill(
                Fill::NonZero,
                Affine::IDENTITY,
                ink.widget_active,
                None,
                &dot,
            );
        }
        crate::text::draw_text(
            scene,
            label,
            x + 24.0,
            cy + WIDGET_BASELINE_NUDGE,
            WIDGET_TEXT_SIZE,
            ink.widget_label,
            crate::text::TextAnchor::Start,
        );
    }
}

/// Draw a resting `style: checkbox` widget: a square box with
/// a Maritime check glyph when checked, plus a label (the bound param's
/// name — widget `label:` rendering is its own polish item).
///
/// It takes no width. The box is a fixed-size square inset from `x` and the
/// label runs from its right edge, so the body ignored the reserved rect's
/// width; the parameter sat here as `_width` for symmetry with the sibling
/// widgets. Adding the canvas took the signature to eight parameters and
/// `clippy::too_many_arguments` reported it, so the argument the body ignored
/// went instead of the lint.
pub fn render_checkbox(
    scene: &mut Scene,
    x: f64,
    y: f64,
    height: f64,
    checked: bool,
    label: &str,
    ink: ChartInk,
) {
    let cy = y + height / 2.0;
    let (bx0, by0) = (x + 4.0, cy - 7.0);
    let bx = Rect::new(bx0, by0, bx0 + 14.0, by0 + 14.0);
    scene.fill(Fill::NonZero, Affine::IDENTITY, ink.widget_fill, None, &bx);
    scene.stroke(
        &Stroke::new(1.0),
        Affine::IDENTITY,
        ink.widget_border,
        None,
        &bx,
    );
    if checked {
        let mut check = BezPath::new();
        check.move_to((bx0 + 3.0, by0 + 7.5));
        check.line_to((bx0 + 6.0, by0 + 10.5));
        check.line_to((bx0 + 11.0, by0 + 3.5));
        scene.stroke(
            &Stroke::new(2.0),
            Affine::IDENTITY,
            ink.widget_active,
            None,
            &check,
        );
    }
    crate::text::draw_text(
        scene,
        label,
        bx0 + 22.0,
        cy + WIDGET_BASELINE_NUDGE,
        WIDGET_TEXT_SIZE,
        ink.widget_label,
        crate::text::TextAnchor::Start,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channel::{Channel, ChannelMap};
    use crate::layout::ChartLayout;
    use crate::mark::{BarAxis, BarRenderer, DotRenderer, GeoRenderer, LineRenderer};

    /// A line that placed one point is short of a series; one that placed
    /// none had no values it could place, and says that instead.
    #[test]
    fn a_line_that_drew_nothing_says_whether_it_placed_any_row() {
        use arrow::array::Float64Array;
        use arrow::datatypes::{DataType, Field, Schema};
        use std::sync::Arc;
        let batch_of = |y: Vec<Option<f64>>| {
            RecordBatch::try_new(
                Arc::new(Schema::new(vec![
                    Field::new("x", DataType::Float64, true),
                    Field::new("y", DataType::Float64, true),
                ])),
                vec![
                    Arc::new(Float64Array::from(vec![Some(1.0), Some(2.0)])),
                    Arc::new(Float64Array::from(y)),
                ],
            )
            .unwrap()
        };
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        let mut scales = ScaleSet::new();
        for ch in [Channel::X, Channel::Y] {
            scales.insert(
                ch,
                Scale::Linear {
                    domain_min: 0.0,
                    domain_max: 3.0,
                    range_start: 0.0,
                    range_end: 100.0,
                    tuning: Default::default(),
                },
            );
        }
        let renderer = LineRenderer {
            axis: crate::mark::LineAxis::Y,
            scheme: Default::default(),
        };
        let why = |batch: &RecordBatch| {
            let entry = ChartData {
                batch,
                channel_map: &cm,
                renderer: &renderer,
                layout: ChartLayout::new(100.0, 100.0),
                view_extent: None,
                highlight: None,
                sample: None,
                beyond_frame: false,
            };
            why_drew_nothing(&entry, &scales, MarkKind::LineY)
        };
        assert_eq!(
            why(&batch_of(vec![Some(1.0), None])),
            "a line needs at least two points to join, and no series had two"
        );
        assert_eq!(
            why(&batch_of(vec![None, None])),
            "none of its 2 rows had values it could draw"
        );
    }

    // render_slider draws exactly two shapes — the track
    // and the thumb — into the scene (headless proof the widget renders).
    #[test]
    fn render_slider_draws_track_and_thumb() {
        let mut scene = Scene::new();
        render_slider(&mut scene, 0.0, 400.0, 200.0, 32.0, 0.5, ChartInk::LIGHT);
        assert_eq!(
            crate::mark::count_scene_paths(&scene),
            2,
            "slider draws a track + a thumb"
        );
    }

    // the resting menu twin draws the box (fill +
    // border) + the chevron affordance, and real glyphs for the label.
    #[test]
    fn render_menu_draws_box_chevron_and_label() {
        let mut scene = Scene::new();
        render_menu(&mut scene, 0.0, 400.0, 200.0, 32.0, "east", ChartInk::LIGHT);
        assert_eq!(
            crate::mark::count_scene_paths(&scene),
            3,
            "box fill + box border + chevron"
        );
        assert_eq!(
            crate::mark::count_scene_glyphs(&scene),
            4,
            "the current-value label renders real glyphs"
        );
    }

    // the resting radio twin draws one 22px row per option —
    // ring (fill + outline) per row plus ONE filled dot on the selected row —
    // and label glyphs for every option.
    #[test]
    fn render_radio_draws_rows_and_selected_dot() {
        let labels: Vec<String> = ["circle", "square", "triangle"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut scene = Scene::new();
        render_radio(
            &mut scene,
            0.0,
            400.0,
            200.0,
            &labels,
            Some(1),
            ChartInk::LIGHT,
        );
        assert_eq!(
            crate::mark::count_scene_paths(&scene),
            3 * 2 + 1,
            "three rings (fill + outline) + one selected dot"
        );
        assert_eq!(
            crate::mark::count_scene_glyphs(&scene),
            "circlesquaretriangle".chars().count(),
            "every option label renders"
        );

        // No selection → no dot.
        let mut unselected = Scene::new();
        render_radio(
            &mut unselected,
            0.0,
            400.0,
            200.0,
            &labels,
            None,
            ChartInk::LIGHT,
        );
        assert_eq!(crate::mark::count_scene_paths(&unselected), 3 * 2);
    }

    // the checkbox twin draws box fill + border, PLUS the check
    // glyph exactly when checked; the label renders either way.
    #[test]
    fn render_checkbox_check_glyph_tracks_checked_state() {
        let mut checked = Scene::new();
        render_checkbox(
            &mut checked,
            0.0,
            400.0,
            32.0,
            true,
            "flag",
            ChartInk::LIGHT,
        );
        let mut unchecked = Scene::new();
        render_checkbox(
            &mut unchecked,
            0.0,
            400.0,
            32.0,
            false,
            "flag",
            ChartInk::LIGHT,
        );
        assert_eq!(
            crate::mark::count_scene_paths(&checked),
            3,
            "box fill + border + check stroke when checked"
        );
        assert_eq!(
            crate::mark::count_scene_paths(&unchecked),
            2,
            "no check stroke when unchecked"
        );
        assert_eq!(
            crate::mark::count_scene_glyphs(&checked),
            4,
            "the label renders"
        );
        assert_eq!(crate::mark::count_scene_glyphs(&unchecked), 4);
    }

    /// Curve segments (quadratic or cubic) in each path the scene encoded, in
    /// draw order. A rounded corner and a circle each cost curves; a box with
    /// square corners is four lines and costs none. Glyphs are runs in the
    /// scene's resources, not outlines in the path stream, so a label adds
    /// nothing here.
    ///
    /// Read closed shapes only. Vello closes an OPEN stroked path, such as the
    /// checkbox's check glyph, with one synthetic quadratic segment back to its
    /// start, so that path reports a curve though it has no corner to round.
    fn curves_per_path(scene: &Scene) -> Vec<usize> {
        // `vello_encoding::PathTag::PATH`, the marker that closes one path. It
        // is not re-exported by `vello`, and no segment tag carries its bit.
        const PATH_MARKER: u8 = 0x10;
        let mut per_path = Vec::new();
        let mut curves = 0;
        for tag in &scene.encoding().path_tags {
            if tag.0 & PATH_MARKER != 0 {
                per_path.push(curves);
                curves = 0;
            } else if tag.path_segment_type().0 >= 2 {
                curves += 1;
            }
        }
        per_path
    }

    // The slider is the positive control for `curves_per_path`, and the round
    // half of the widget set on purpose: its track keeps its round ends and its
    // thumb stays a circle, each read as its own path, because a total over both
    // would stay non-zero while either one went square.
    #[test]
    fn render_slider_track_and_thumb_stay_round() {
        let mut scene = Scene::new();
        render_slider(&mut scene, 0.0, 400.0, 200.0, 32.0, 0.5, ChartInk::LIGHT);
        let curves = curves_per_path(&scene);
        assert_eq!(curves.len(), 2, "a track and a thumb");
        assert!(curves[0] > 0, "the track has round ends: {curves:?}");
        assert!(curves[1] > 0, "the thumb is a circle: {curves:?}");
    }

    // The menu's box is square: its fill and its border, the first two of the
    // three paths it draws, carry no curve. The chevron is the third.
    #[test]
    fn render_menu_box_has_square_corners() {
        let mut scene = Scene::new();
        render_menu(&mut scene, 0.0, 400.0, 200.0, 32.0, "east", ChartInk::LIGHT);
        let curves = curves_per_path(&scene);
        assert_eq!(curves.len(), 3, "box fill, box border, chevron");
        assert_eq!(curves[..2], [0, 0], "the box is four straight lines");
    }

    // The checkbox's box is square whether or not the check is drawn over it:
    // its fill and its border, the first two paths, carry no curve. The check,
    // when there is one, is the third and is not read (see `curves_per_path`).
    #[test]
    fn render_checkbox_box_has_square_corners() {
        for (checked, paths) in [(false, 2), (true, 3)] {
            let mut scene = Scene::new();
            render_checkbox(
                &mut scene,
                0.0,
                400.0,
                32.0,
                checked,
                "flag",
                ChartInk::LIGHT,
            );
            let curves = curves_per_path(&scene);
            assert_eq!(curves.len(), paths, "checked={checked}");
            assert_eq!(
                curves[..2],
                [0, 0],
                "checked={checked}: the box is four straight lines"
            );
        }
    }
    use arrow::array::{Float64Array, StringArray, TimestampMicrosecondArray};
    use arrow::datatypes::{DataType, Field, Schema, TimeUnit};
    use arrow::record_batch::RecordBatch;
    use std::sync::Arc;

    /// **The restoration, asserted where the scales come out.** A sampled
    /// batch spans less than the rows it was drawn from, and a continuous
    /// domain is inferred by walking the batch, so without the override the
    /// axis narrows toward the interior. That is not a cosmetic difference: a
    /// brush inverts pixels through these same scales, so the same drag would
    /// dispatch a different data interval on a sampled plot than on a complete
    /// one.
    ///
    /// The control half matters as much as the treatment half — the SAME batch
    /// with no domains must still infer the narrow extent, or the assertion
    /// above would hold for a scene that never looked at the override at all.
    #[test]
    fn unsampled_domains_widen_the_scales_a_sampled_batch_would_narrow() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        // What a 1-in-N sample of a 0..100 field might leave behind.
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![40.0, 47.0, 55.0, 61.0])),
                Arc::new(Float64Array::from(vec![12.0, 19.0, 24.0, 30.0])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        let dot = DotRenderer::default();
        let data = ChartData {
            batch: &batch,
            channel_map: &cm,
            renderer: &dot,
            layout: ChartLayout::new(400.0, 300.0),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };

        let domain = |scales: &ScaleSet, ch: Channel| match scales.get(ch) {
            Some(Scale::Linear {
                domain_min,
                domain_max,
                ..
            }) => (*domain_min, *domain_max),
            other => panic!("expected a linear {ch:?} scale, got {other:?}"),
        };

        let (_, narrow) = build_multi_mark_scene(&[&data], false, &ResolvedTitles::default());
        let narrow_x = domain(&narrow, Channel::X);
        let narrow_y = domain(&narrow, Channel::Y);

        let (_, restored) = build_multi_mark_scene_with_domains(
            &[&data],
            false,
            &ResolvedTitles::default(),
            &UnsampledDomains {
                x: Some((0.0, 100.0)),
                y: Some((-5.0, 80.0)),
                ..UnsampledDomains::default()
            },
            ChartInk::LIGHT,
        );
        assert_eq!(
            domain(&restored, Channel::X),
            (0.0, 100.0),
            "the x scale must come out at the UNSAMPLED extent, not the drawn batch's"
        );
        assert_eq!(domain(&restored, Channel::Y), (-5.0, 80.0));

        // Control: without the override the same batch narrows, so the check
        // above is about the override and not about the fixture.
        assert!(
            narrow_x.0 > 0.0 && narrow_x.1 < 100.0,
            "fixture check: the drawn batch alone must infer a NARROWER x domain \
             than the unsampled one, got {narrow_x:?}"
        );
        assert!(
            narrow_y.0 > -5.0 && narrow_y.1 < 80.0,
            "fixture check: same for y, got {narrow_y:?}"
        );
    }

    // A fill-colour plot draws an inline legend by default; `draw_inline_legend =
    // false` suppresses it, so the scale isn't drawn twice when a standalone
    // `legend:` node has relocated it. (multi-view inc 6 — two-legend fix)
    #[test]
    fn build_multi_mark_scene_suppresses_inline_legend_when_asked() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
            Field::new("grp", DataType::Utf8, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0])),
                Arc::new(StringArray::from(vec!["a", "b", "c"])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        cm.insert(Channel::Fill, "grp".to_string());
        let dot = DotRenderer::default();
        let data = ChartData {
            batch: &batch,
            channel_map: &cm,
            renderer: &dot,
            layout: ChartLayout::new(400.0, 300.0),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let (with_legend, _) = build_multi_mark_scene(&[&data], true, &ResolvedTitles::default());
        let (without_legend, _) =
            build_multi_mark_scene(&[&data], false, &ResolvedTitles::default());
        let (n_with, n_without) = (
            crate::mark::count_scene_paths(&with_legend),
            crate::mark::count_scene_paths(&without_legend),
        );
        assert!(
            n_with > n_without,
            "suppressing the inline legend must drop its swatch/panel fills: {n_with} !> {n_without}"
        );
    }

    /// A plot's axes are reported from the routine that drew them: each part
    /// reported for a titled dot plot holds the runs the built scene drew, and a
    /// plot that draws no frame reports no axis at all.
    #[test]
    fn plot_axis_targets_reports_the_axes_the_scene_drew() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        let dot = DotRenderer::default();
        let data = ChartData {
            batch: &batch,
            channel_map: &cm,
            renderer: &dot,
            layout: ChartLayout::new(400.0, 300.0),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let titles = ResolvedTitles {
            x: Some("x".into()),
            y: Some("y".into()),
            plot: None,
        };
        let (scene, scales) = build_multi_mark_scene(&[&data], false, &titles);
        let axes = plot_axis_targets(
            &[&data],
            &titles,
            TickCounts::default(),
            &TickFormats::default(),
            &scales,
        );

        let (x, y) = (
            axes.x.expect("x drew an axis"),
            axes.y.expect("y drew an axis"),
        );
        let parts = [x.title, x.labels, y.title, y.labels];
        assert!(
            parts.iter().all(Option::is_some),
            "titled and labelled: {parts:?}"
        );
        let runs = &scene.encoding().resources.glyph_runs;
        assert!(!runs.is_empty(), "fixture check: the scene drew text");
        for run in runs {
            let at = kurbo::Point::new(
                f64::from(run.transform.translation[0]),
                f64::from(run.transform.translation[1]),
            );
            assert!(
                parts.iter().flatten().any(|r| r.contains(at)),
                "a run drawn from {at:?} is in no reported part: {parts:?}"
            );
        }
        let layout = &data.layout;
        assert_eq!(
            x.line.y1,
            layout.plot_y_end() + 5.0,
            "x's line ends at its labels"
        );
        assert_eq!(
            y.line.x1,
            layout.plot_x_start() + 8.0,
            "y's line reaches 8 px in"
        );
    }

    /// A plot that draws no frame draws no axis, and so reports none; the same
    /// layout with a cartesian mark reports both.
    #[test]
    fn a_plot_with_no_frame_reports_no_axis() {
        let square = r#"{"type":"Polygon","coordinates":[[[0,0],[10,0],[10,10],[0,10],[0,0]]]}"#;
        let geo_schema = Arc::new(Schema::new(vec![Field::new("geom", DataType::Utf8, true)]));
        let geo_batch =
            RecordBatch::try_new(geo_schema, vec![Arc::new(StringArray::from(vec![square]))])
                .unwrap();
        let geo_cm = ChannelMap::new();
        let geo = GeoRenderer::default();
        let geo_data = ChartData {
            batch: &geo_batch,
            channel_map: &geo_cm,
            renderer: &geo,
            layout: ChartLayout::new(400.0, 300.0),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let titles = ResolvedTitles::default();
        let (_, scales) = build_multi_mark_scene(&[&geo_data], false, &titles);
        let axes = plot_axis_targets(
            &[&geo_data],
            &titles,
            TickCounts::default(),
            &TickFormats::default(),
            &scales,
        );
        assert_eq!(axes, PlotAxes::default(), "a geo plot draws no axis");
        assert_eq!(
            plot_axis_targets(
                &[],
                &titles,
                TickCounts::default(),
                &TickFormats::default(),
                &ScaleSet::new(),
            ),
            PlotAxes::default(),
            "no entries, no axis"
        );
    }

    // a frame-suppressing mark (geo) drops the grid + axes for the
    // whole plot, so a geo basemap scene carries only the background + the
    // projected feature outline — no grid/axis ink — while a cartesian plot's
    // scene carries frame ink.
    #[test]
    fn frame_suppressed_for_geo_plot() {
        let square = r#"{"type":"Polygon","coordinates":[[[0,0],[10,0],[10,10],[0,10],[0,0]]]}"#;
        let geo_schema = Arc::new(Schema::new(vec![Field::new("geom", DataType::Utf8, true)]));
        let geo_batch =
            RecordBatch::try_new(geo_schema, vec![Arc::new(StringArray::from(vec![square]))])
                .unwrap();
        let geo_cm = ChannelMap::new(); // basemap — no fill channel
        let geo = GeoRenderer::default();
        let geo_data = ChartData {
            batch: &geo_batch,
            channel_map: &geo_cm,
            renderer: &geo,
            layout: ChartLayout::new(400.0, 300.0),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let (geo_scene, _) = build_multi_mark_scene(&[&geo_data], true, &ResolvedTitles::default());
        let geo_paths = crate::mark::count_scene_paths(&geo_scene);

        // Contrast: the SAME plot rect + a single cartesian mark carries grid +
        // two axis lines + tick ink — the frame the geo plot omits. A single dot
        // (one circle) isolates the difference to the frame gating.
        let xy_schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        let xy_batch = RecordBatch::try_new(
            xy_schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0])),
                Arc::new(Float64Array::from(vec![10.0])),
            ],
        )
        .unwrap();
        let mut xy_cm = ChannelMap::new();
        xy_cm.insert(Channel::X, "x".to_string());
        xy_cm.insert(Channel::Y, "y".to_string());
        let dot = DotRenderer::default();
        let dot_data = ChartData {
            batch: &xy_batch,
            channel_map: &xy_cm,
            renderer: &dot,
            layout: ChartLayout::new(400.0, 300.0),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let (dot_scene, _) = build_multi_mark_scene(&[&dot_data], true, &ResolvedTitles::default());
        // The geo plot (one outline, no frame) draws strictly fewer paths than a
        // one-mark cartesian plot (one circle + grid + axes) — the frame gating.
        assert!(
            crate::mark::count_scene_paths(&dot_scene) > geo_paths,
            "a framed cartesian plot carries grid + axis ink the geo plot omits"
        );
    }

    #[test]
    fn mvdash_dashboard_scene_composes_independent_plots() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        let dot = DotRenderer::default();
        let d0 = ChartData {
            batch: &batch,
            channel_map: &cm,
            renderer: &dot,
            layout: ChartLayout::new(300.0, 200.0),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let d1 = ChartData {
            batch: &batch,
            channel_map: &cm,
            renderer: &dot,
            layout: ChartLayout::new(300.0, 200.0),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };

        // Each plot's scene is built independently, then composited.
        let (s0, _) = build_multi_mark_scene(&[&d0], true, &ResolvedTitles::default());
        let (s1, _) = build_multi_mark_scene(&[&d1], true, &ResolvedTitles::default());

        let two = compose_dashboard(
            600.0,
            200.0,
            &[(0.0, 0.0, &s0), (300.0, 0.0, &s1)],
            ChartInk::LIGHT,
        );
        let one = compose_dashboard(600.0, 200.0, &[(0.0, 0.0, &s0)], ChartInk::LIGHT);
        assert!(
            two.encoding().path_tags.len() > one.encoding().path_tags.len(),
            "two composed plots produce more geometry than one"
        );

        // An empty dashboard still paints its background.
        let empty = compose_dashboard(600.0, 200.0, &[], ChartInk::LIGHT);
        assert!(
            !empty.encoding().path_tags.is_empty(),
            "dashboard background fills even with no plots"
        );
    }

    #[test]
    fn build_dot_chart_scene() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
            Field::new("colour", DataType::Utf8, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0, 4.0, 5.0])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 15.0, 25.0, 30.0])),
                Arc::new(StringArray::from(vec!["a", "b", "a", "b", "a"])),
            ],
        )
        .unwrap();

        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        cm.insert(Channel::Fill, "colour".to_string());

        let layout = ChartLayout::new(640.0, 480.0);
        let renderer = DotRenderer::default();

        let data = ChartData {
            batch: &batch,
            channel_map: &cm,
            renderer: &renderer,
            layout,
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };

        let (scene, scales) = build_chart_scene(&data, ChartInk::LIGHT);

        // Scene should be non-empty.
        let encoding = scene.encoding();
        assert!(
            !encoding.path_tags.is_empty(),
            "dot chart scene should have content"
        );

        // Scales should include x, y, and fill.
        assert!(scales.get(Channel::X).is_some(), "x scale should exist");
        assert!(scales.get(Channel::Y).is_some(), "y scale should exist");
        assert!(
            scales.get(Channel::Fill).is_some(),
            "fill scale should exist"
        );
    }

    #[test]
    fn build_bar_chart_scene() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("category", DataType::Utf8, false),
            Field::new("value", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(vec!["a", "b", "c"])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0])),
            ],
        )
        .unwrap();

        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "category".to_string());
        cm.insert(Channel::Y, "value".to_string());

        let layout = ChartLayout::new(640.0, 480.0);
        let renderer = BarRenderer { axis: BarAxis::Y };

        let data = ChartData {
            batch: &batch,
            channel_map: &cm,
            renderer: &renderer,
            layout,
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };

        let (scene, _scales) = build_chart_scene(&data, ChartInk::LIGHT);

        let encoding = scene.encoding();
        assert!(
            !encoding.path_tags.is_empty(),
            "bar chart scene should have content"
        );
    }

    #[test]
    fn gpu_bars_zero_baseline_anchors_value_axis() {
        // Bar values [10, 20, 30]: the y-domain must be extended to include 0 so
        // the baseline lands on the axis instead of extrapolating off the plot.
        let schema = Arc::new(Schema::new(vec![
            Field::new("category", DataType::Utf8, false),
            Field::new("value", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(vec!["a", "b", "c"])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "category".to_string());
        cm.insert(Channel::Y, "value".to_string());
        let data = ChartData {
            batch: &batch,
            channel_map: &cm,
            renderer: &BarRenderer { axis: BarAxis::Y },
            layout: ChartLayout::new(640.0, 480.0),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let (_scene, scales) = build_chart_scene(&data, ChartInk::LIGHT);
        let y = scales.get(Channel::Y).unwrap();
        assert!(
            (y.domain_min().unwrap() - 0.0).abs() < f64::EPSILON,
            "bar y-domain should start at 0, got {:?}",
            y.domain_min()
        );
        assert!((y.domain_max().unwrap() - 30.0).abs() < f64::EPSILON);
    }

    #[test]
    fn gpu_barx_zero_baseline_anchors_the_x_value_axis() {
        // The transpose of the test above, pinning the second of barX's three
        // symptoms. `zero_baseline_channel` used to answer Y for both
        // orientations, so for barX it named the BAND scale —
        // `extend_domain_to_zero` is a no-op on a Band, and the real value axis
        // (x) was left starting at the data minimum. Values [10, 20, 30] gave a
        // domain of [10, 30], so the bars' lengths meant nothing.
        let schema = Arc::new(Schema::new(vec![
            Field::new("category", DataType::Utf8, false),
            Field::new("value", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(vec!["a", "b", "c"])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "value".to_string());
        cm.insert(Channel::Y, "category".to_string());
        let data = ChartData {
            batch: &batch,
            channel_map: &cm,
            renderer: &BarRenderer { axis: BarAxis::X },
            layout: ChartLayout::new(640.0, 480.0),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let (_scene, scales) = build_chart_scene(&data, ChartInk::LIGHT);
        let x = scales.get(Channel::X).unwrap();
        assert!(
            (x.domain_min().unwrap() - 0.0).abs() < f64::EPSILON,
            "barX x-domain should start at 0, got {:?}",
            x.domain_min()
        );
        assert!((x.domain_max().unwrap() - 30.0).abs() < f64::EPSILON);
    }

    #[test]
    fn gpu_dots_do_not_zero_anchor() {
        // Dots keep their data-driven domain — no zero baseline.
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        let data = ChartData {
            batch: &batch,
            channel_map: &cm,
            renderer: &DotRenderer::default(),
            layout: ChartLayout::new(640.0, 480.0),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let (_scene, scales) = build_chart_scene(&data, ChartInk::LIGHT);
        let y = scales.get(Channel::Y).unwrap();
        assert!(
            (y.domain_min().unwrap() - 10.0).abs() < f64::EPSILON,
            "dot y-domain should be data-driven (10), not 0"
        );
    }

    #[test]
    fn build_line_chart_scene() {
        let schema = Arc::new(Schema::new(vec![
            Field::new(
                "ts",
                DataType::Timestamp(TimeUnit::Microsecond, None),
                false,
            ),
            Field::new("value", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(TimestampMicrosecondArray::from(vec![
                    1_000_000, 2_000_000, 3_000_000, 4_000_000,
                ])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 15.0, 25.0])),
            ],
        )
        .unwrap();

        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "ts".to_string());
        cm.insert(Channel::Y, "value".to_string());

        let layout = ChartLayout::new(640.0, 480.0);
        let renderer = LineRenderer {
            axis: crate::mark::LineAxis::Y,
            scheme: Default::default(),
        };

        let data = ChartData {
            batch: &batch,
            channel_map: &cm,
            renderer: &renderer,
            layout,
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };

        let (scene, _scales) = build_chart_scene(&data, ChartInk::LIGHT);

        let encoding = scene.encoding();
        assert!(
            !encoding.path_tags.is_empty(),
            "line chart scene should have content"
        );
    }

    #[test]
    fn view_extent_overrides_scale_domain() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0, 4.0, 5.0])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0, 40.0, 50.0])),
            ],
        )
        .unwrap();

        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());

        let layout = ChartLayout::new(640.0, 480.0);
        let renderer = DotRenderer::default();

        // Without view extent — full data domain.
        let data_full = ChartData {
            batch: &batch,
            channel_map: &cm,
            renderer: &renderer,
            layout,
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let (_scene, scales_full) = build_chart_scene(&data_full, ChartInk::LIGHT);
        let x_full = scales_full.get(Channel::X).unwrap();
        assert!((x_full.domain_min().unwrap() - 1.0).abs() < f64::EPSILON);
        assert!((x_full.domain_max().unwrap() - 5.0).abs() < f64::EPSILON);

        // With view extent — narrowed x domain.
        let extent = ViewExtent {
            x: Some((2.0, 4.0)),
            y: None,
        };
        let data_zoomed = ChartData {
            batch: &batch,
            channel_map: &cm,
            renderer: &renderer,
            layout,
            view_extent: Some(&extent),
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let (_scene, scales_zoomed) = build_chart_scene(&data_zoomed, ChartInk::LIGHT);
        let x_zoomed = scales_zoomed.get(Channel::X).unwrap();
        assert!((x_zoomed.domain_min().unwrap() - 2.0).abs() < f64::EPSILON);
        assert!((x_zoomed.domain_max().unwrap() - 4.0).abs() < f64::EPSILON);

        // Y should be unchanged.
        let y_zoomed = scales_zoomed.get(Channel::Y).unwrap();
        assert!((y_zoomed.domain_min().unwrap() - 10.0).abs() < f64::EPSILON);
        assert!((y_zoomed.domain_max().unwrap() - 50.0).abs() < f64::EPSILON);
    }

    // --- build_multi_mark_scene ---

    #[test]
    fn multi_mark_scene_dot_and_line() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        let batch1 = RecordBatch::try_new(
            schema.clone(),
            vec![
                Arc::new(Float64Array::from(vec![1.0, 3.0, 5.0])),
                Arc::new(Float64Array::from(vec![10.0, 30.0, 50.0])),
            ],
        )
        .unwrap();

        let batch2 = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![2.0, 4.0, 8.0])),
                Arc::new(Float64Array::from(vec![20.0, 40.0, 80.0])),
            ],
        )
        .unwrap();

        let mut cm1 = ChannelMap::new();
        cm1.insert(Channel::X, "x".to_string());
        cm1.insert(Channel::Y, "y".to_string());
        let mut cm2 = ChannelMap::new();
        cm2.insert(Channel::X, "x".to_string());
        cm2.insert(Channel::Y, "y".to_string());

        let layout = ChartLayout::new(640.0, 480.0);
        let dot_renderer = DotRenderer::default();
        let line_renderer = LineRenderer {
            axis: crate::mark::LineAxis::Y,
            scheme: Default::default(),
        };

        let data1 = ChartData {
            batch: &batch1,
            channel_map: &cm1,
            renderer: &dot_renderer,
            layout,
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let data2 = ChartData {
            batch: &batch2,
            channel_map: &cm2,
            renderer: &line_renderer,
            layout,
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };

        let (scene, scales) =
            build_multi_mark_scene(&[&data1, &data2], true, &ResolvedTitles::default());

        // Scene should be non-empty.
        let encoding = scene.encoding();
        assert!(
            !encoding.path_tags.is_empty(),
            "multi-mark scene should have content"
        );

        // Scales should span the union of both batches.
        let x = scales.get(Channel::X).expect("x scale should exist");
        assert!(
            (x.domain_min().unwrap() - 1.0).abs() < f64::EPSILON,
            "x min = union min"
        );
        assert!(
            (x.domain_max().unwrap() - 8.0).abs() < f64::EPSILON,
            "x max = union max"
        );

        let y = scales.get(Channel::Y).expect("y scale should exist");
        assert!(
            (y.domain_min().unwrap() - 10.0).abs() < f64::EPSILON,
            "y min = union min"
        );
        assert!(
            (y.domain_max().unwrap() - 80.0).abs() < f64::EPSILON,
            "y max = union max"
        );
    }

    #[test]
    fn multi_mark_scene_empty_entries() {
        let (scene, scales) = build_multi_mark_scene(&[], true, &ResolvedTitles::default());
        let encoding = scene.encoding();
        assert_eq!(encoding.path_tags.len(), 0, "empty entries => empty scene");
        assert!(scales.get(Channel::X).is_none());
    }

    #[test]
    fn titled_scene_carries_more_ink_and_anchored_reemits() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        let dot = DotRenderer::default();
        let data = ChartData {
            batch: &batch,
            channel_map: &cm,
            renderer: &dot,
            layout: ChartLayout::new(400.0, 300.0),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let titles = ResolvedTitles {
            x: Some("x".into()),
            y: Some("y".into()),
            plot: Some("Weather".into()),
        };

        // A titled scene carries strictly more glyph ink than an untitled one.
        let (untitled, launch) = build_multi_mark_scene(&[&data], true, &ResolvedTitles::default());
        let (titled, _) = build_multi_mark_scene(&[&data], true, &titles);
        assert!(
            titled.encoding().draw_tags.len() > untitled.encoding().draw_tags.len(),
            "titles add glyph ink to the assembled scene"
        );

        // A widen-only anchored rebuild re-emits the same titles.
        let (anch_untitled, _) =
            build_multi_mark_scene_anchored(&[&data], true, &ResolvedTitles::default(), &launch);
        let (anch_titled, _) = build_multi_mark_scene_anchored(&[&data], true, &titles, &launch);
        assert!(
            anch_titled.encoding().draw_tags.len() > anch_untitled.encoding().draw_tags.len(),
            "an anchored rebuild re-emits titles"
        );
    }

    /// **The gridlines and the axis tick marks follow one count, on each
    /// axis.** A tick is drawn twice — a gridline behind the marks and a tick
    /// mark on the axis in front of them — and both are computed from
    /// `TickCounts`. The shell's tests read the tick LABELS, which only the
    /// axis draws, so a grid that kept drawing the default count while the axis
    /// followed the request would pass all of them. Here the path segments each
    /// scene carries are compared instead. The marks and the axis line do not
    /// move with the count, and asking one axis for `10` rather than `2` on a 0
    /// to 100 domain adds eight ticks (three become eleven), so the scene gains
    /// eight gridlines AND eight tick marks. What one stroked line costs the
    /// encoder is measured on a lone line rather than assumed, and a grid left
    /// at the default would add half what is asserted.
    #[test]
    fn gridlines_and_tick_marks_follow_the_same_count() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![0.0, 100.0])),
                Arc::new(Float64Array::from(vec![0.0, 100.0])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        let dot = DotRenderer::default();
        let data = ChartData {
            batch: &batch,
            channel_map: &cm,
            renderer: &dot,
            layout: ChartLayout::new(600.0, 300.0),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let segments = |tick_counts: TickCounts| {
            let (scene, scales) = build_multi_mark_scene_pinned(
                &[&data],
                &PlotOptions {
                    draw_inline_legend: false,
                    titles: &ResolvedTitles::default(),
                    domains: &UnsampledDomains::default(),
                    pins: &PinnedDomains::default(),
                    tick_counts,
                    tick_formats: &TickFormats::default(),
                    grid: GridLines::default(),
                    axis_ends: AxisEnds::default(),
                    axis_reverse: AxisReverse::default(),
                    colour_override: &ColourOverride::default(),
                    colour_reverse: false,
                    ink: ChartInk::LIGHT,
                    strip_chrome: false,
                    facets: None,
                },
            );
            for channel in [Channel::X, Channel::Y] {
                let Some(Scale::Linear {
                    domain_min,
                    domain_max,
                    ..
                }) = scales.get(channel).cloned()
                else {
                    panic!("fixture check: {channel:?} should be a linear scale");
                };
                assert!(
                    domain_min.abs() < 1e-9 && (domain_max - 100.0).abs() < 1e-9,
                    "fixture check: {channel:?} should span [0, 100], spans \
                     [{domain_min}, {domain_max}]"
                );
            }
            scene.encoding().n_path_segments
        };

        let mut lone = Scene::new();
        lone.stroke(
            &Stroke::new(1.0),
            Affine::IDENTITY,
            ChartInk::LIGHT.grid,
            None,
            &kurbo::Line::new((0.0, 0.0), (10.0, 0.0)),
        );
        let per_line = lone.encoding().n_path_segments;
        assert!(per_line > 0, "fixture check: a stroked line has segments");

        for (axis, at) in [
            (
                "x",
                (|n| TickCounts {
                    x: Some(n),
                    y: None,
                }) as fn(usize) -> TickCounts,
            ),
            ("y", |n| TickCounts {
                x: None,
                y: Some(n),
            }),
        ] {
            let two = segments(at(2));
            let ten = segments(at(10));
            assert_eq!(
                ten - two,
                per_line * 2 * 8,
                "on the {axis} axis, eight more ticks are eight more gridlines AND eight \
                 more tick marks, at {per_line} segments a line; {two} segments at 2 and \
                 {ten} at 10"
            );
        }
    }

    /// **A plot draws gridlines on the axes its `GridLines` names: one rule at
    /// each tick, across the data area, under the marks.**
    ///
    /// The rules are read back out of the scene's path stream rather than
    /// counted. A scene is built once with no gridlines and once per switch
    /// combination, and the points the second holds that the first does not
    /// are the rules — the axis lines, tick marks and the mark itself are in
    /// both. That run is compared segment by segment with
    /// where the ticks the axis draws sit, so a rule at the wrong value, on
    /// the wrong axis or short of the data area fails here where a count of
    /// segments would pass.
    ///
    /// The two axes are given different tick counts (three x ticks, eleven y
    /// ticks on a 0 to 100 domain), so a switch wired to the other axis draws
    /// the wrong number of rules and is caught by the count alone.
    #[test]
    fn gridlines_draw_on_the_axes_asked_across_the_data_area_and_under_the_marks() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![0.0, 100.0, 30.0])),
                Arc::new(Float64Array::from(vec![0.0, 100.0, 70.0])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        let dot = DotRenderer::default();
        let data = ChartData {
            batch: &batch,
            channel_map: &cm,
            renderer: &dot,
            layout: ChartLayout::new(600.0, 300.0),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let counts = TickCounts {
            x: Some(2),
            y: Some(10),
        };
        let build = |grid: GridLines| {
            build_multi_mark_scene_pinned(
                &[&data],
                &PlotOptions {
                    draw_inline_legend: false,
                    titles: &ResolvedTitles::default(),
                    domains: &UnsampledDomains::default(),
                    pins: &PinnedDomains::default(),
                    tick_counts: counts,
                    tick_formats: &TickFormats::default(),
                    grid,
                    axis_ends: AxisEnds::default(),
                    axis_reverse: AxisReverse::default(),
                    colour_override: &ColourOverride::default(),
                    colour_reverse: false,
                    ink: ChartInk::LIGHT,
                    strip_chrome: false,
                    facets: None,
                },
            )
        };
        let points = |scene: &Scene| -> Vec<(f64, f64)> {
            scene
                .encoding()
                .path_data
                .chunks_exact(2)
                .map(|pair| {
                    (
                        f64::from(f32::from_bits(pair[0])),
                        f64::from(f32::from_bits(pair[1])),
                    )
                })
                .collect()
        };

        let (both_scene, scales) = build(GridLines { x: true, y: true });
        let none = points(&build(GridLines { x: false, y: false }).0);
        let both = points(&both_scene);

        let (x_scale, y_scale) = (
            scales.get(Channel::X).expect("x scale"),
            scales.get(Channel::Y).expect("y scale"),
        );
        let x_ticks = compute_ticks(x_scale, 2);
        let y_ticks = compute_ticks(y_scale, 10);
        assert_eq!(
            (x_ticks.len(), y_ticks.len()),
            (3, 11),
            "fixture check: 2 and 10 on a 0 to 100 domain give ticks at 0, 50, 100 and at the tens"
        );

        let layout = data.layout;
        let (left, right) = (layout.plot_x_start(), layout.plot_x_end());
        let (top, bottom) = (layout.plot_y_start(), layout.plot_y_end());
        let vertical = |x: f64| [(x, top), (x, bottom)];
        let horizontal = |y: f64| [(left, y), (right, y)];

        // A stroked line takes more than two points in the path stream, so what
        // the rules should encode to is measured by stroking them through the
        // encoder, as the grid does, rather than assumed. Runs are then compared
        // a rule at a time, each point rounded to a thousandth of a pixel and
        // the rules sorted, so the comparison holds the set of rules and not the
        // order the x and y sets are drawn in.
        let encoded = |rules: &[[(f64, f64); 2]]| -> Vec<(f64, f64)> {
            let mut scene = Scene::new();
            for rule in rules {
                scene.stroke(
                    &Stroke::new(0.5),
                    Affine::IDENTITY,
                    ChartInk::LIGHT.grid,
                    None,
                    &kurbo::Line::new(rule[0], rule[1]),
                );
            }
            points(&scene)
        };
        let per_rule = encoded(&[vertical(x_ticks[0].position)]).len();
        assert!(per_rule >= 2, "fixture check: a stroked line has points");
        let as_rules = |run: &[(f64, f64)]| -> Vec<Vec<(i64, i64)>> {
            assert_eq!(
                run.len() % per_rule,
                0,
                "a run of {} points is not a whole number of rules at {per_rule} points a rule",
                run.len()
            );
            let mut rules: Vec<Vec<(i64, i64)>> = run
                .chunks(per_rule)
                .map(|rule| {
                    rule.iter()
                        .map(|p| ((p.0 * 1000.0).round() as i64, (p.1 * 1000.0).round() as i64))
                        .collect()
                })
                .collect();
            rules.sort();
            rules
        };

        for (grid, label) in [
            (GridLines { x: true, y: true }, "both axes"),
            (GridLines { x: true, y: false }, "x only"),
            (GridLines { x: false, y: true }, "y only"),
            (GridLines { x: false, y: false }, "neither axis"),
        ] {
            let drawn = points(&build(grid).0);
            let added = drawn.len() - none.len();
            // Where the run sits: the earliest start after which the rest of the
            // scene is what it is without the rules. The common prefix alone can
            // overshoot, when a rule's first point is also the next point of
            // the scene without it.
            let common = drawn.iter().zip(&none).take_while(|(a, b)| a == b).count();
            let start = (0..=common)
                .find(|&at| drawn[at + added..] == none[at..])
                .unwrap_or_else(|| {
                    panic!(
                        "{label}: what the switches add is not one run of points with the rest \
                         of the scene unchanged"
                    )
                });

            let mut expected: Vec<[(f64, f64); 2]> = Vec::new();
            if grid.x {
                expected.extend(x_ticks.iter().map(|tick| vertical(tick.position)));
            }
            if grid.y {
                expected.extend(y_ticks.iter().map(|tick| horizontal(tick.position)));
            }
            assert_eq!(
                as_rules(&drawn[start..start + added]),
                as_rules(&encoded(&expected)),
                "{label}: one rule at each tick of an axis that draws, none on one that does \
                 not, each running the full data area at its tick"
            );

            // Under the marks: the dot's outline comes after the last rule.
            let dot_at = |scale: &Scale, value: f64| match scale {
                Scale::Linear {
                    domain_min,
                    domain_max,
                    ..
                } => {
                    let t = (value - domain_min) / (domain_max - domain_min);
                    scale.range_start() + t * (scale.range_end() - scale.range_start())
                }
                other => panic!("fixture check: expected a linear scale, got {other:?}"),
            };
            let centre = (dot_at(x_scale, 30.0), dot_at(y_scale, 70.0));
            let first_dot_point = drawn
                .iter()
                .position(|p| (p.0 - centre.0).hypot(p.1 - centre.1) < 12.0)
                .expect("the dot at (30, 70) is in the path stream");
            assert!(
                first_dot_point >= start + added,
                "{label}: the rules end at point {} and the first point of the dot is at {first_dot_point}; \
                 a rule drawn after the dot would sit on top of it",
                start + added
            );
        }

        // A plot that asks for nothing draws what it drew before the switches.
        let asked_for_nothing = points(&build(GridLines::default()).0);
        assert_eq!(asked_for_nothing, both, "the default is both axes");
    }

    #[test]
    fn build_chart_scene_with_highlight() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0])),
            ],
        )
        .unwrap();

        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());

        let layout = ChartLayout::new(640.0, 480.0);
        let renderer = DotRenderer::default();

        let hs = crate::mark::HighlightState {
            predicate: Box::new(|row| row == 1),
            otherwise: crate::mark::HighlightStyle {
                opacity: Some(0.15),
                ..Default::default()
            },
        };

        // With highlight
        let data = ChartData {
            batch: &batch,
            channel_map: &cm,
            renderer: &renderer,
            layout,
            view_extent: None,
            highlight: Some(&hs),
            sample: None,
            beyond_frame: false,
        };
        let (scene, _scales) = build_chart_scene(&data, ChartInk::LIGHT);
        let encoding = scene.encoding();
        assert!(
            !encoding.path_tags.is_empty(),
            "scene with highlight should have content"
        );

        // Without highlight (backward compat)
        let data_no_hl = ChartData {
            batch: &batch,
            channel_map: &cm,
            renderer: &renderer,
            layout,
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let (scene2, _) = build_chart_scene(&data_no_hl, ChartInk::LIGHT);
        let encoding2 = scene2.encoding();
        assert!(
            !encoding2.path_tags.is_empty(),
            "scene without highlight should also work"
        );
    }

    /// A colour scale over `cats`, in the order given.
    fn colour_scale(cats: &[&str]) -> Scale {
        Scale::Colour {
            categories: cats.iter().map(|c| (*c).to_string()).collect(),
            palette: vec![
                [1.0, 0.0, 0.0, 1.0],
                [0.0, 1.0, 0.0, 1.0],
                [0.0, 0.0, 1.0, 1.0],
            ],
        }
    }

    fn fill_categories(scales: &ScaleSet) -> Vec<String> {
        match scales.get(Channel::Fill) {
            Some(Scale::Colour { categories, .. }) => categories.clone(),
            other => panic!("expected a colour fill scale, got {other:?}"),
        }
    }

    /// The restoration puts back a category the sample dropped, and puts the
    /// list in the ordering rule's order rather than the measurement's.
    #[test]
    fn a_measured_set_restores_the_category_a_sample_dropped() {
        let mut scales = ScaleSet::new();
        scales.insert(Channel::Fill, colour_scale(&["b", "a"]));
        let domains = UnsampledDomains {
            categories: vec![(
                Channel::Fill,
                vec!["c".to_string(), "a".to_string(), "b".to_string()],
            )],
            ..UnsampledDomains::default()
        };

        apply_unsampled_domains(&mut scales, &domains);
        assert_eq!(
            fill_categories(&scales),
            vec!["a".to_string(), "b".to_string(), "c".to_string()],
            "the restored domain is the measured SET in the ordering rule's order — the \
             measurement's own order is not read"
        );
    }

    /// The refusal and the restoration read one function, so a channel that was
    /// restored is not refused and a channel that was not is.
    #[test]
    fn a_restored_colour_channel_is_no_longer_refused() {
        let mut scales = ScaleSet::new();
        scales.insert(Channel::Fill, colour_scale(&["b", "a"]));
        let domains = UnsampledDomains {
            categories: vec![(Channel::Fill, vec!["a".to_string(), "b".to_string()])],
            ..UnsampledDomains::default()
        };

        assert_eq!(
            unrestorable_under_sampling(&scales, &UnsampledDomains::default()),
            vec![(Channel::Fill, Unrestorable::ColourUnmeasured)],
            "with nothing measured there is nothing to put the domain back from"
        );
        apply_unsampled_domains(&mut scales, &domains);
        assert!(
            unrestorable_under_sampling(&scales, &domains).is_empty(),
            "a colour channel whose set was measured draws"
        );
    }

    /// A measurement that does not contain what was drawn restores nothing and
    /// refuses instead. Half a domain is the miscolour the refusal exists for.
    #[test]
    fn a_measured_set_missing_a_drawn_category_still_refuses() {
        let mut scales = ScaleSet::new();
        scales.insert(Channel::Fill, colour_scale(&["a", "b"]));
        let domains = UnsampledDomains {
            categories: vec![(Channel::Fill, vec!["a".to_string()])],
            ..UnsampledDomains::default()
        };

        apply_unsampled_domains(&mut scales, &domains);
        assert_eq!(
            fill_categories(&scales),
            vec!["a".to_string(), "b".to_string()],
            "an unusable measurement must leave the inferred domain alone"
        );
        assert_eq!(
            unrestorable_under_sampling(&scales, &domains),
            vec![(Channel::Fill, Unrestorable::ColourUnmeasured)]
        );
    }

    /// The scales one plot draws over `batch`'s `x` and `y` with `renderer`,
    /// against the domain the file wrote for x.
    fn drawn_with_x_domain(
        batch: &RecordBatch,
        renderer: &dyn crate::mark::MarkRenderer,
        band: bool,
        x: brightfield_spec::layout::DomainReading,
    ) -> ScaleSet {
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        if band {
            cm.set_wants_band(Channel::X);
        }
        let data = ChartData {
            batch,
            channel_map: &cm,
            renderer,
            layout: ChartLayout::new(600.0, 300.0),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let ends = brightfield_spec::layout::DomainReadings {
            x,
            y: brightfield_spec::layout::DomainReading::Absent,
        };
        let pins = PinnedDomains::default().with_written_ends(&ends, &ends);
        build_multi_mark_scene_pinned(
            &[&data],
            &PlotOptions {
                draw_inline_legend: false,
                titles: &ResolvedTitles::default(),
                domains: &UnsampledDomains::default(),
                pins: &pins,
                tick_counts: TickCounts::default(),
                tick_formats: &TickFormats::default(),
                grid: GridLines::default(),
                axis_ends: AxisEnds::default(),
                axis_reverse: AxisReverse::default(),
                colour_override: &ColourOverride::default(),
                colour_reverse: false,
                ink: ChartInk::LIGHT,
                strip_chrome: false,
                facets: None,
            },
        )
        .1
    }

    /// The years 2001 to 2024 with no row for 2009, one count each.
    fn years_but_2009() -> RecordBatch {
        use arrow::array::Int64Array;
        let years: Vec<i64> = (2001..=2024).filter(|y| *y != 2009).collect();
        let counts: Vec<i64> = years.iter().map(|y| y - 2000).collect();
        RecordBatch::try_new(
            Arc::new(Schema::new(vec![
                Field::new("x", DataType::Int64, false),
                Field::new("y", DataType::Int64, false),
            ])),
            vec![
                Arc::new(Int64Array::from(years)),
                Arc::new(Int64Array::from(counts)),
            ],
        )
        .unwrap()
    }

    /// **A listed domain orders the band.** A bar over a column of years,
    /// 2001 to 2024 with no row for 2009, drawn against a listed domain of
    /// every year: the band holds the 24 years in the file's order, 2009 among
    /// them as an empty slot, and each drawn year keeps the slot its place in
    /// the list gives it. The spec crate's test of the same name reads the
    /// list.
    #[test]
    fn a_listed_domain_orders_the_band() {
        use brightfield_spec::layout::DomainReading;
        let years: Vec<String> = (2001..=2024).map(|y| y.to_string()).collect();
        let batch = years_but_2009();
        let bar = BarRenderer { axis: BarAxis::Y };
        let unlisted = drawn_with_x_domain(&batch, &bar, true, DomainReading::Absent);
        assert!(
            !band_categories(&unlisted).contains(&"2009".to_string()),
            "fixture check: the rows alone leave 2009 out"
        );
        let mut listed_in_reverse = years.clone();
        listed_in_reverse.reverse();
        for order in [years.clone(), listed_in_reverse] {
            let scales = drawn_with_x_domain(
                &batch,
                &bar,
                true,
                DomainReading::Categories {
                    key: "xDomain",
                    values: order.clone(),
                    value: String::new(),
                },
            );
            assert_eq!(
                band_categories(&scales),
                order,
                "the band draws the file's order"
            );
        }
        // Two numbers on a band of numbers are its two categories.
        let two = drawn_with_x_domain(
            &batch,
            &bar,
            true,
            DomainReading::Ends {
                key: "xDomain",
                lo: 2023.0,
                hi: 2024.0,
            },
        );
        assert_eq!(band_categories(&two), vec!["2023", "2024"]);
    }

    /// **A listed domain on a linear axis is refused.** Dots over the same
    /// years draw a linear x axis, which a list of categories does not fix: the
    /// axis runs over its rows, as it does with no domain written. The shell's
    /// composition names the list with the warning a refused domain gets.
    #[test]
    fn a_listed_domain_on_a_linear_axis_is_refused() {
        use brightfield_spec::layout::DomainReading;
        let batch = years_but_2009();
        let dot = DotRenderer::default();
        let unset = drawn_with_x_domain(&batch, &dot, false, DomainReading::Absent);
        let listed = drawn_with_x_domain(
            &batch,
            &dot,
            false,
            DomainReading::Categories {
                key: "xDomain",
                values: vec!["2001".into(), "2005".into(), "2024".into()],
                value: "[2001, 2005, 2024]".into(),
            },
        );
        assert!(
            matches!(listed.get(Channel::X), Some(Scale::Linear { .. })),
            "{:?}",
            listed.get(Channel::X)
        );
        assert_eq!(
            listed.get(Channel::X).and_then(Scale::domain_min),
            unset.get(Channel::X).and_then(Scale::domain_min)
        );
        assert_eq!(
            listed.get(Channel::X).and_then(Scale::domain_max),
            unset.get(Channel::X).and_then(Scale::domain_max)
        );
        assert!(!crate::scale::written_domain_applies(
            &DomainReading::Categories {
                key: "xDomain",
                values: vec![],
                value: String::new(),
            },
            unset.get(Channel::X).unwrap()
        ));
    }

    /// A band scale to hang the band assertions on.
    fn band_scale(categories: &[&str]) -> Scale {
        Scale::Band {
            categories: categories.iter().map(|c| (*c).to_string()).collect(),
            range_start: 0.0,
            range_end: 100.0,
            padding: 0.1,
            spacing: None,
        }
    }

    /// The band channel's category list, in the order the axis will lay it out.
    fn band_categories(scales: &ScaleSet) -> Vec<String> {
        match scales.get(Channel::X) {
            Some(Scale::Band { categories, .. }) => categories.clone(),
            other => panic!("expected an x band scale, got {other:?}"),
        }
    }

    /// **A measured band order is installed AS MEASURED, not sorted.**
    ///
    /// The distinction the colour half does not have: a category's index in
    /// this list is the slot it takes along the axis, so the measured order is
    /// the answer and applying [`order_categories`] to it would discard the
    /// author's. A measurement in a non-alphabetical order is what tells the
    /// two apart.
    #[test]
    fn a_measured_band_order_is_installed_unsorted_and_lifts_the_refusal() {
        let mut scales = ScaleSet::new();
        scales.insert(Channel::X, band_scale(&["mike", "alpha"]));
        let domains = UnsampledDomains {
            band_categories: vec![(
                Channel::X,
                vec!["zulu".to_string(), "mike".to_string(), "alpha".to_string()],
            )],
            ..UnsampledDomains::default()
        };

        apply_unsampled_domains(&mut scales, &domains);
        assert_eq!(
            band_categories(&scales),
            vec!["zulu".to_string(), "mike".to_string(), "alpha".to_string()],
            "the axis must lay the categories out in the order the unsampled rows \
             produced them"
        );
        assert_eq!(
            unrestorable_under_sampling(&scales, &domains),
            vec![],
            "a band channel whose order was measured is no longer refused"
        );
    }

    /// The colour half's containment test, on the band half. A measurement that
    /// does not cover what was drawn did not come from the same query, and
    /// installing it would move a drawn category's bar.
    #[test]
    fn a_measured_band_order_missing_a_drawn_category_still_refuses() {
        let mut scales = ScaleSet::new();
        scales.insert(Channel::X, band_scale(&["a", "b"]));
        let domains = UnsampledDomains {
            band_categories: vec![(Channel::X, vec!["a".to_string()])],
            ..UnsampledDomains::default()
        };

        apply_unsampled_domains(&mut scales, &domains);
        assert_eq!(
            band_categories(&scales),
            vec!["a".to_string(), "b".to_string()],
            "an unusable measurement must leave the inferred domain alone"
        );
        assert_eq!(
            unrestorable_under_sampling(&scales, &domains),
            vec![(Channel::X, Unrestorable::BandUnmeasured)]
        );
    }

    /// An unmeasured band scale and an unmeasured ramp are refused, and each says
    /// which of the two it is. The colour SET is not a band measurement: it is
    /// read by [`restored_colour_categories`] and nothing else, so carrying one
    /// for the band channel lifts nothing.
    #[test]
    fn an_unmeasured_band_and_an_unmeasured_ramp_are_refused_with_their_own_reasons() {
        let mut scales = ScaleSet::new();
        scales.insert(Channel::X, band_scale(&["a", "b"]));
        scales.insert(
            Channel::Fill,
            Scale::Sequential {
                domain_min: 0.0,
                domain_max: 1.0,
                stops: vec![[0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0, 1.0]],
            },
        );
        let domains = UnsampledDomains {
            categories: vec![(Channel::X, vec!["a".to_string(), "b".to_string()])],
            ramps: vec![(Channel::Fill, None)],
            ..UnsampledDomains::default()
        };

        assert_eq!(
            unrestorable_under_sampling(&scales, &domains),
            vec![
                (Channel::X, Unrestorable::BandUnmeasured),
                (Channel::Fill, Unrestorable::RampUnmeasured),
            ],
            "a measured colour SET does not lift the band refusal, and a ramp a sampled \
             mark feeds needs its extent"
        );
    }

    /// The complete render's ramp is the union of its layers' ends, a layer
    /// without a measurement leaves it unknown whichever comes first, and a
    /// logarithmic ramp over a sample that dropped the positive values, whose
    /// domain is empty, is put back on the complete one.
    #[test]
    fn a_ramp_is_known_only_when_every_mark_feeding_it_is_measured() {
        let extent = |min, max, least_positive| {
            Some(RampExtent {
                min,
                max,
                least_positive,
            })
        };
        let drawn = RecordBatch::try_from_iter([(
            "v",
            std::sync::Arc::new(arrow::array::Float64Array::from(vec![-2.0, -1.0])) as _,
        )])
        .unwrap();
        let mut map = ChannelMap::new();
        map.insert(Channel::Fill, "v".to_string());
        let ramp = |colour_scale, measured: [Option<RampExtent>; 2]| {
            let dot = crate::mark::DotRenderer {
                colour_scale,
                ..Default::default()
            };
            let layers = [(); 2].map(|()| layer(&drawn, &map, &dot, None));
            let ramps = complete_ramps(&layers, &measured.map(|m| vec![(Channel::Fill, m)]));
            assert_eq!(ramps.len(), 1);
            ramps[0].1
        };
        let (a, b) = (extent(-3.0, 4.0, Some(2.0)), extent(1.0, 9.0, Some(1.0)));
        let linear = crate::scale::ColourScale::Linear;
        assert_eq!(
            ramp(linear, [a, b]),
            Some(RampDomain::Linear {
                min: -3.0,
                max: 9.0
            })
        );
        assert_eq!(ramp(linear, [a, None]), None);
        assert_eq!(ramp(linear, [None, b]), None);

        let log = Some(RampDomain::Log { min: 1.0, max: 9.0 });
        assert_eq!(ramp(crate::scale::ColourScale::Log, [a, b]), log);
        let domains = UnsampledDomains {
            ramps: vec![(Channel::Fill, log)],
            ..UnsampledDomains::default()
        };
        let stops = vec![[0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0, 1.0]];
        let sampled = Scale::log_sequential(&[-2.0, -1.0], stops).unwrap();
        assert_eq!(
            RampDomain::of(&sampled),
            Some(RampDomain::Log { min: 0.0, max: 0.0 })
        );
        assert!(matches!(
            restored_ramp(&sampled, &domains, Channel::Fill),
            Some(Scale::LogSequential { domain_min, domain_max, .. })
                if (domain_min, domain_max) == (1.0, 9.0)
        ));
        assert_eq!(UnsampledDomains::default().ramp_for(Channel::Fill), None);
    }

    /// Dots with a number on `fill` and another on `stroke` feed two ramps, each
    /// found from its own column's ends, and one whose ends were not measured
    /// does not hide the other.
    #[test]
    fn a_marks_fill_and_stroke_ramps_are_each_found_from_their_own_ends() {
        let column =
            |rows: Vec<f64>| std::sync::Arc::new(arrow::array::Float64Array::from(rows)) as _;
        let drawn = RecordBatch::try_from_iter([
            ("v", column(vec![4.0, 5.0])),
            ("w", column(vec![40.0, 50.0])),
        ])
        .unwrap();
        let mut map = ChannelMap::new();
        map.insert(Channel::Fill, "v".to_string());
        map.insert(Channel::Stroke, "w".to_string());
        let dot = crate::mark::DotRenderer::default();
        let ends = |min, max, least_positive| RampExtent {
            min,
            max,
            least_positive,
        };
        let (fill, stroke) = (ends(-2.0, -1.0, None), ends(10.0, 90.0, Some(10.0)));
        let ramps = |stroke| {
            complete_ramps(
                &[layer(&drawn, &map, &dot, None)],
                &[vec![(Channel::Fill, Some(fill)), (Channel::Stroke, stroke)]],
            )
        };
        let linear = |min, max| Some(RampDomain::Linear { min, max });
        assert_eq!(
            ramps(Some(stroke)),
            [
                (Channel::Fill, linear(-2.0, -1.0)),
                (Channel::Stroke, linear(10.0, 90.0))
            ]
        );
        assert_eq!(
            ramps(None),
            [(Channel::Fill, linear(-2.0, -1.0)), (Channel::Stroke, None)]
        );
    }

    /// A raster listed before dots leaves their ramp alone on a plot at rest and
    /// widens it to its counts on a navigated one, whose layers run twice. The
    /// ramp found from the dots' ends is the one inferred from their rows in
    /// both. Inference does not read a `FLOAT`, `TINYINT` or unsigned column, so
    /// over one the raster's counts are in the ramp at rest too.
    #[test]
    fn a_ramp_found_from_the_ends_follows_the_plots_navigation() {
        let column = |name: &str, rows: Vec<f64>, kind: &DataType| {
            let rows = arrow::array::Float64Array::from(rows);
            let rows = arrow::compute::cast(&rows, kind).unwrap();
            RecordBatch::try_from_iter([(name, rows)]).unwrap()
        };
        let counts = column("__bf_count", vec![1.0, 50.0], &DataType::Float64);
        let raster = crate::mark::RasterRenderer::default();
        let dot = crate::mark::DotRenderer::default();
        let (no_columns, mut fill) = (ChannelMap::new(), ChannelMap::new());
        fill.insert(Channel::Fill, "v".to_string());
        let view = ViewExtent {
            x: Some((0.0, 1.0)),
            y: None,
        };
        let ends = RampExtent {
            min: 10.0,
            max: 20.0,
            least_positive: Some(10.0),
        };
        for (kind, at_rest) in [
            (DataType::Float64, (10.0, 20.0)),
            (DataType::Int32, (10.0, 20.0)),
            (DataType::Float32, (1.0, 50.0)),
            (DataType::Int8, (1.0, 50.0)),
            (DataType::UInt8, (1.0, 50.0)),
            (DataType::UInt64, (1.0, 50.0)),
        ] {
            let rows = column("v", vec![10.0, 15.0, 20.0], &kind);
            let sampled = column("v", vec![15.0], &kind);
            for (view, min, max) in [(None, at_rest.0, at_rest.1), (Some(&view), 1.0, 50.0)] {
                let layers = |dots| {
                    [
                        layer(&counts, &no_columns, &raster, view),
                        layer(dots, &fill, &dot, view),
                    ]
                };
                let complete = layers(&rows);
                let scales =
                    infer_multi_mark_scales(&[&complete[0], &complete[1]], ChartInk::LIGHT);
                let drawn = scales.get(Channel::Fill).and_then(RampDomain::of);
                assert_eq!(drawn, Some(RampDomain::Linear { min, max }), "{kind}");
                assert_eq!(
                    complete_ramps(
                        &layers(&sampled),
                        &[vec![], vec![(Channel::Fill, Some(ends))]]
                    ),
                    vec![(Channel::Fill, drawn)],
                    "{kind}"
                );
            }
        }
    }

    /// A vector can put one number column on its fill and another on its stroke.
    /// Each ramp is put back to its own column's ends, and one that was not
    /// measured is unknown and leaves the other known.
    #[test]
    fn a_mark_with_two_ramps_has_each_put_back() {
        let numbers = |v: Vec<f64>| std::sync::Arc::new(arrow::array::Float64Array::from(v)) as _;
        let drawn = RecordBatch::try_from_iter([
            ("v", numbers(vec![4.0, 5.0])),
            ("w", numbers(vec![40.0, 50.0])),
        ])
        .unwrap();
        let mut map = ChannelMap::new();
        map.insert(Channel::Fill, "v".to_string());
        map.insert(Channel::Stroke, "w".to_string());
        let registry = crate::mark::default_renderers();
        let vector =
            crate::mark::find_renderer(&registry, brightfield_spec::vocab::MarkKind::Vector)
                .expect("a vector is drawn");
        assert_eq!(vector.ramp_channels(), [Channel::Fill, Channel::Stroke]);
        let ends = |min, max| {
            Some(RampExtent {
                min,
                max,
                least_positive: None,
            })
        };
        let ramps = |fill, stroke| {
            complete_ramps(
                &[layer(&drawn, &map, vector, None)],
                &[vec![(Channel::Fill, fill), (Channel::Stroke, stroke)]],
            )
        };
        let linear = |min, max| Some(RampDomain::Linear { min, max });
        assert_eq!(
            ramps(ends(-9.0, 9.0), ends(-90.0, 90.0)),
            [
                (Channel::Fill, linear(-9.0, 9.0)),
                (Channel::Stroke, linear(-90.0, 90.0))
            ]
        );
        assert_eq!(
            ramps(ends(-9.0, 9.0), None),
            [(Channel::Fill, linear(-9.0, 9.0)), (Channel::Stroke, None)]
        );
    }

    /// **The union across a plot's marks is built by the same rule the drawn
    /// domain is built by.** `union_scales` appends each band scale's unseen
    /// categories in mark order; so does the merge, or the containment test
    /// would compare two differently-assembled lists.
    #[test]
    fn merging_band_orders_appends_unseen_categories_in_mark_order() {
        let mut domains = UnsampledDomains::default();
        domains.merge_band_categories(Channel::X, &["zulu".to_string(), "mike".to_string()]);
        domains.merge_band_categories(Channel::X, &["mike".to_string(), "alpha".to_string()]);
        assert_eq!(
            domains.band_categories_for(Channel::X),
            Some(["zulu".to_string(), "mike".to_string(), "alpha".to_string()].as_slice()),
            "a category named by two marks is one category, and it keeps the slot the \
             first mark gave it"
        );
    }

    // --- a `geo` layer on a plot that names no projection ---

    /// A `geo` batch of one GeoJSON polygon per string, in the canonical
    /// `geom` column the renderer reads.
    fn geo_shapes(geoms: &[&str]) -> RecordBatch {
        use arrow::array::StringArray;
        use arrow::datatypes::{DataType, Field, Schema};
        use std::sync::Arc;
        RecordBatch::try_new(
            Arc::new(Schema::new(vec![Field::new("geom", DataType::Utf8, true)])),
            vec![Arc::new(StringArray::from(geoms.to_vec()))],
        )
        .unwrap()
    }

    /// An axis-aligned GeoJSON rectangle over `lon` and `lat`.
    fn rectangle(lon: (f64, f64), lat: (f64, f64)) -> String {
        let ((a, b), (c, d)) = (lon, lat);
        format!(
            r#"{{"type":"Polygon","coordinates":[[[{a},{c}],[{b},{c}],[{b},{d}],[{a},{d}],[{a},{c}]]]}}"#
        )
    }

    /// A batch of `longitude` / `latitude` points.
    fn quakes(points: &[(f64, f64)]) -> RecordBatch {
        use arrow::array::Float64Array;
        use arrow::datatypes::{DataType, Field, Schema};
        use std::sync::Arc;
        RecordBatch::try_new(
            Arc::new(Schema::new(vec![
                Field::new("longitude", DataType::Float64, false),
                Field::new("latitude", DataType::Float64, false),
            ])),
            vec![
                Arc::new(Float64Array::from(
                    points.iter().map(|p| p.0).collect::<Vec<_>>(),
                )),
                Arc::new(Float64Array::from(
                    points.iter().map(|p| p.1).collect::<Vec<_>>(),
                )),
            ],
        )
        .unwrap()
    }

    fn quake_channels() -> ChannelMap {
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "longitude".to_string());
        cm.insert(Channel::Y, "latitude".to_string());
        cm
    }

    /// The channel map `from_mark_in` gives a `geo` layer on a plot that names
    /// no projection, beside a layer that binds x and y or not.
    fn backdrop_channels(
        beside: bool,
        fixed: brightfield_spec::layout::FixedDomains,
    ) -> ChannelMap {
        let mut cm = ChannelMap::new();
        cm.set_projection(crate::channel::MarkProjection::of_resolved(
            MarkKind::Geo,
            None,
        ));
        cm.set_beside_cartesian_layers(beside);
        cm.set_fixed_domains(fixed);
        cm
    }

    fn layer<'a>(
        batch: &'a RecordBatch,
        channel_map: &'a ChannelMap,
        renderer: &'a dyn MarkRenderer,
        view_extent: Option<&'a ViewExtent>,
    ) -> ChartData<'a> {
        ChartData {
            batch,
            channel_map,
            renderer,
            layout: ChartLayout::new(640.0, 400.0),
            view_extent,
            highlight: None,
            sample: None,
            beyond_frame: false,
        }
    }

    fn compose(entries: &[&ChartData<'_>], pins: &PinnedDomains, reverse: AxisReverse) -> ScaleSet {
        build_multi_mark_scene_pinned(
            entries,
            &PlotOptions {
                draw_inline_legend: false,
                titles: &ResolvedTitles::default(),
                domains: &UnsampledDomains::default(),
                pins,
                tick_counts: TickCounts::default(),
                tick_formats: &TickFormats::default(),
                grid: GridLines { x: true, y: true },
                axis_ends: AxisEnds::default(),
                axis_reverse: reverse,
                colour_override: &ColourOverride::default(),
                colour_reverse: false,
                ink: ChartInk::LIGHT,
                strip_chrome: false,
                facets: None,
            },
        )
        .1
    }

    fn linear_domain(scales: &ScaleSet, channel: Channel) -> (f64, f64) {
        match scales.get(channel) {
            Some(Scale::Linear {
                domain_min,
                domain_max,
                ..
            }) => (*domain_min, *domain_max),
            other => panic!("a linear {channel:?} scale, got {other:?}"),
        }
    }

    /// Pixels per unit of domain along `channel`, unsigned.
    fn px_per_unit(scales: &ScaleSet, channel: Channel) -> f64 {
        let scale = scales.get(channel).expect("a positional scale");
        let (lo, hi) = linear_domain(scales, channel);
        ((scale.map_f64(hi) - scale.map_f64(lo)) / (hi - lo)).abs()
    }

    /// A grey countries layer behind a scatter of earthquakes, on a plot that
    /// names no projection, leaves the plot cartesian: it keeps its frame and
    /// axes, records no projection on its scales, the axis keys still apply
    /// (`xReverse` turns x), and the axes are the scatter's, whatever the
    /// backdrop's extent.
    #[test]
    fn a_geo_backdrop_beside_a_scatter_keeps_the_plot_cartesian() {
        let world = rectangle((-170.0, 170.0), (-55.0, 80.0));
        let shapes = geo_shapes(&[world.as_str()]);
        let backdrop = backdrop_channels(true, Default::default());
        let points = quakes(&[(-10.0, 40.0), (20.0, 60.0)]);
        let scatter = quake_channels();
        let (geo, dot) = (GeoRenderer::default(), DotRenderer::default());
        let entries = [
            &layer(&shapes, &backdrop, &geo, None),
            &layer(&points, &scatter, &dot, None),
        ];

        let scales = compose(&entries, &PinnedDomains::default(), AxisReverse::default());
        assert!(
            scales.projection().is_none(),
            "the plot names no projection"
        );
        assert!(
            axis_keys_apply(&scales),
            "the axis keys still have axes to act on"
        );
        let alone = compose(
            &[&layer(&points, &scatter, &dot, None)],
            &PinnedDomains::default(),
            AxisReverse::default(),
        );
        for channel in [Channel::X, Channel::Y] {
            assert_eq!(
                linear_domain(&scales, channel),
                linear_domain(&alone, channel),
                "{channel:?} is the scatter's domain: the backdrop sets no extent"
            );
        }
        let axes = plot_axis_targets(
            &entries,
            &ResolvedTitles::default(),
            TickCounts::default(),
            &TickFormats::default(),
            &scales,
        );
        assert!(axes.x.is_some() && axes.y.is_some(), "both axes are drawn");

        let reversed = compose(
            &entries,
            &PinnedDomains::default(),
            AxisReverse { x: true, y: false },
        );
        let x = reversed.get(Channel::X).unwrap();
        assert!(
            x.map_f64(-10.0) > x.map_f64(20.0),
            "xReverse draws the lowest longitude at the right"
        );
    }

    /// On a plot that names a projection, a countries layer behind the points
    /// draws through it but sets no extent: the map is framed on the points,
    /// as it is with no backdrop at all.
    #[test]
    fn a_geo_backdrop_on_a_projected_map_leaves_the_frame_to_the_points() {
        use brightfield_spec::layout::ResolvedProjection;
        let world = rectangle((-170.0, 170.0), (-55.0, 80.0));
        let shapes = geo_shapes(&[world.as_str()]);
        let mut backdrop = ChannelMap::new();
        backdrop.set_projection(crate::channel::MarkProjection::of_resolved(
            MarkKind::Geo,
            Some(ResolvedProjection::Equirectangular),
        ));
        backdrop.set_beside_cartesian_layers(true);
        let points = quakes(&[(-122.45, 37.74), (-122.38, 37.81)]);
        let mut scatter = quake_channels();
        scatter.set_projection(crate::channel::MarkProjection::of_resolved(
            MarkKind::Dot,
            Some(ResolvedProjection::Equirectangular),
        ));
        let (geo, dot) = (GeoRenderer::default(), DotRenderer::default());

        let alone = compose(
            &[&layer(&points, &scatter, &dot, None)],
            &PinnedDomains::default(),
            AxisReverse::default(),
        );
        let behind = compose(
            &[
                &layer(&shapes, &backdrop, &geo, None),
                &layer(&points, &scatter, &dot, None),
            ],
            &PinnedDomains::default(),
            AxisReverse::default(),
        );
        for channel in [Channel::X, Channel::Y] {
            assert_eq!(
                linear_domain(&behind, channel),
                linear_domain(&alone, channel),
                "{channel:?} is framed on the points, backdrop or not"
            );
        }
        let (x0, x1) = linear_domain(&behind, Channel::X);
        assert!(
            x0 > -123.0 && x1 < -121.8,
            "the frame is the points' few hundredths of a degree, padded: {x0}..{x1}"
        );
    }

    /// Under `xDomain: Fixed` and `yDomain: Fixed` the pin a plot captures from
    /// its first composition is the scatter's alone, so the backdrop moves no
    /// point; and a zoom installed over a backdrop is not widened back to it.
    #[test]
    fn a_geo_backdrop_leaves_fixed_axes_and_a_zoom_to_the_scatter() {
        use brightfield_spec::layout::FixedDomains;
        let world = rectangle((-170.0, 170.0), (-55.0, 80.0));
        let shapes = geo_shapes(&[world.as_str()]);
        let fixed = FixedDomains {
            x: true,
            y: true,
            colour: false,
        };
        let backdrop = backdrop_channels(true, fixed);
        let points = quakes(&[(-10.0, 40.0), (20.0, 60.0)]);
        let scatter = quake_channels();
        let (geo, dot) = (GeoRenderer::default(), DotRenderer::default());

        let alone = compose(
            &[&layer(&points, &scatter, &dot, None)],
            &PinnedDomains::default(),
            AxisReverse::default(),
        );
        let entries = [
            &layer(&shapes, &backdrop, &geo, None),
            &layer(&points, &scatter, &dot, None),
        ];
        let first = compose(&entries, &PinnedDomains::default(), AxisReverse::default());
        let mut pins = PinnedDomains::default();
        pins.capture(&first, fixed);
        let later = compose(&entries, &pins, AxisReverse::default());
        for channel in [Channel::X, Channel::Y] {
            assert_eq!(
                linear_domain(&later, channel),
                linear_domain(&alone, channel),
                "{channel:?} is the scatter's domain, backdrop or not"
            );
        }

        let unfixed = backdrop_channels(true, FixedDomains::default());
        let zoom = ViewExtent {
            x: Some((-5.0, 5.0)),
            y: Some((45.0, 55.0)),
        };
        let zoomed = compose(
            &[
                &layer(&shapes, &unfixed, &geo, Some(&zoom)),
                &layer(&points, &scatter, &dot, Some(&zoom)),
            ],
            &PinnedDomains::default(),
            AxisReverse::default(),
        );
        assert_eq!(linear_domain(&zoomed, Channel::X), (-5.0, 5.0));
        assert_eq!(linear_domain(&zoomed, Channel::Y), (45.0, 55.0));
    }

    /// A `geo` layer whose fill is bound to a column is the map's subject, not a
    /// backdrop: beside two dots close together on a projected plot it still
    /// frames the plot on its whole geometry. A plot of a grey backdrop and a
    /// data-filled layer with no dots is framed on its shapes.
    #[test]
    fn a_data_filled_geo_layer_frames_the_plot_beside_points() {
        use arrow::array::{Float64Array, StringArray};
        use arrow::datatypes::{DataType, Field, Schema};
        use brightfield_spec::layout::ResolvedProjection;
        use std::sync::Arc;
        let projected = |kind| {
            crate::channel::MarkProjection::of_resolved(
                kind,
                Some(ResolvedProjection::Equirectangular),
            )
        };
        let wide = rectangle((-60.0, 60.0), (-30.0, 50.0));
        let shapes = RecordBatch::try_new(
            Arc::new(Schema::new(vec![
                Field::new("geom", DataType::Utf8, true),
                Field::new("rate", DataType::Float64, true),
            ])),
            vec![
                Arc::new(StringArray::from(vec![wide.as_str()])),
                Arc::new(Float64Array::from(vec![3.0])),
            ],
        )
        .unwrap();
        let mut choropleth = ChannelMap::new();
        choropleth.insert(Channel::Fill, "rate".to_string());
        choropleth.set_projection(projected(MarkKind::Geo));
        choropleth.set_beside_cartesian_layers(true);
        let points = quakes(&[(1.0, 1.0), (1.01, 1.01)]);
        let mut scatter = quake_channels();
        scatter.set_projection(projected(MarkKind::Dot));
        let (geo, dot) = (GeoRenderer::default(), DotRenderer::default());

        let scales = compose(
            &[
                &layer(&shapes, &choropleth, &geo, None),
                &layer(&points, &scatter, &dot, None),
            ],
            &PinnedDomains::default(),
            AxisReverse::default(),
        );
        let (x0, x1) = linear_domain(&scales, Channel::X);
        let (y0, y1) = linear_domain(&scales, Channel::Y);
        assert!(
            x0 <= -60.0 && x1 >= 60.0 && y0 <= -30.0 && y1 >= 50.0,
            "the filled shapes are in the frame: x {x0}..{x1}, y {y0}..{y1}"
        );

        // A grey backdrop and a data-filled layer, no points: framed on the shapes.
        let world = rectangle((-170.0, 170.0), (-55.0, 80.0));
        let land = geo_shapes(&[world.as_str()]);
        let mut backdrop = ChannelMap::new();
        backdrop.insert_colour(
            Channel::Fill,
            crate::mark::parse_colour_literal("#7f7a7530").unwrap(),
        );
        backdrop.set_projection(projected(MarkKind::Geo));
        let mut alone = choropleth.clone();
        alone.set_beside_cartesian_layers(false);
        let scales = compose(
            &[
                &layer(&land, &backdrop, &geo, None),
                &layer(&shapes, &alone, &geo, None),
            ],
            &PinnedDomains::default(),
            AxisReverse::default(),
        );
        let (x0, x1) = linear_domain(&scales, Channel::X);
        assert!(
            x0 <= -60.0 && x1 >= 60.0,
            "the choropleth is framed on its shapes: x {x0}..{x1}"
        );

        // On a plot that names no projection the filled layer widens the axes
        // beside the points too.
        let mut cartesian = ChannelMap::new();
        cartesian.insert(Channel::Fill, "rate".to_string());
        cartesian.set_projection(crate::channel::MarkProjection::of_resolved(
            MarkKind::Geo,
            None,
        ));
        cartesian.set_beside_cartesian_layers(true);
        let scales = compose(
            &[
                &layer(&shapes, &cartesian, &geo, None),
                &layer(&points, &quake_channels(), &dot, None),
            ],
            &PinnedDomains::default(),
            AxisReverse::default(),
        );
        assert_eq!(linear_domain(&scales, Channel::X), (-60.0, 60.0));
        assert_eq!(linear_domain(&scales, Channel::Y), (-30.0, 50.0));
    }

    /// A `geo` layer whose fill is bound to a `$param` reads data through it, so
    /// it frames a projected plot beside points as a column-filled layer does.
    #[test]
    fn a_param_filled_geo_layer_frames_the_plot_beside_points() {
        use brightfield_spec::ast::{Mark, ParamRef, ValueOrParamRef};
        use brightfield_spec::layout::ResolvedProjection;
        use brightfield_spec::vocab::ImplStatus;
        let mut mark = Mark {
            kind: MarkKind::Geo,
            status: ImplStatus::Implemented,
            data: None,
            options: Default::default(),
        };
        mark.options.insert(
            "fill".to_string(),
            ValueOrParamRef::Param(ParamRef("metric".to_string())),
        );
        let mut geo_cm = ChannelMap::from_mark(&mark);
        geo_cm.set_projection(crate::channel::MarkProjection::of_resolved(
            MarkKind::Geo,
            Some(ResolvedProjection::Equirectangular),
        ));
        geo_cm.set_beside_cartesian_layers(true);
        let wide = rectangle((-60.0, 60.0), (-30.0, 50.0));
        let shapes = geo_shapes(&[wide.as_str()]);
        let points = quakes(&[(1.0, 1.0), (1.01, 1.01)]);
        let mut scatter = quake_channels();
        scatter.set_projection(crate::channel::MarkProjection::of_resolved(
            MarkKind::Dot,
            Some(ResolvedProjection::Equirectangular),
        ));
        let (geo, dot) = (GeoRenderer::default(), DotRenderer::default());
        let scales = compose(
            &[
                &layer(&shapes, &geo_cm, &geo, None),
                &layer(&points, &scatter, &dot, None),
            ],
            &PinnedDomains::default(),
            AxisReverse::default(),
        );
        let (x0, x1) = linear_domain(&scales, Channel::X);
        assert!(
            x0 <= -60.0 && x1 >= 60.0,
            "the param-filled shapes are in the frame: x {x0}..{x1}"
        );
    }

    /// Two `geo` layers with no scatter beside them are a map: they share one
    /// fit, at one px-per-degree on both axes, and each layer's shapes lie
    /// inside it.
    #[test]
    fn two_geo_layers_on_a_bare_plot_share_one_aspect_fit() {
        let (west, east) = (
            rectangle((0.0, 10.0), (0.0, 10.0)),
            rectangle((20.0, 60.0), (-5.0, 5.0)),
        );
        let (a, b) = (geo_shapes(&[west.as_str()]), geo_shapes(&[east.as_str()]));
        let map = backdrop_channels(false, Default::default());
        let geo = GeoRenderer::default();
        for order in [[&a, &b], [&b, &a]] {
            let scales = compose(
                &[
                    &layer(order[0], &map, &geo, None),
                    &layer(order[1], &map, &geo, None),
                ],
                &PinnedDomains::default(),
                AxisReverse::default(),
            );
            let (kx, ky) = (
                px_per_unit(&scales, Channel::X),
                px_per_unit(&scales, Channel::Y),
            );
            assert!((kx - ky).abs() < 1e-9, "px per degree x {kx} vs y {ky}");
            let ((x0, x1), (y0, y1)) = (
                linear_domain(&scales, Channel::X),
                linear_domain(&scales, Channel::Y),
            );
            assert!(x0 <= 0.0 && x1 >= 60.0 && y0 <= -5.0 && y1 >= 10.0);
        }
    }

    /// A lone `geo` layer re-fitted over a navigated frame fits that frame:
    /// one px-per-degree on both axes, centred on the frame and holding it,
    /// with the narrower axis widened rather than the whole shape put back.
    #[test]
    fn a_lone_geo_layer_navigated_keeps_an_equal_aspect() {
        let square = rectangle((0.0, 10.0), (0.0, 10.0));
        let shapes = geo_shapes(&[square.as_str()]);
        let map = backdrop_channels(false, Default::default());
        let geo = GeoRenderer::default();
        let pan = ViewExtent {
            x: Some((2.0, 30.0)),
            y: Some((1.0, 4.0)),
        };
        let scales = compose(
            &[&layer(&shapes, &map, &geo, Some(&pan))],
            &PinnedDomains::default(),
            AxisReverse::default(),
        );
        let (kx, ky) = (
            px_per_unit(&scales, Channel::X),
            px_per_unit(&scales, Channel::Y),
        );
        assert!((kx - ky).abs() < 1e-9, "px per degree x {kx} vs y {ky}");
        let ((x0, x1), (y0, y1)) = (
            linear_domain(&scales, Channel::X),
            linear_domain(&scales, Channel::Y),
        );
        assert!(
            x0 <= 2.0 && x1 >= 30.0 && y0 <= 1.0 && y1 >= 4.0,
            "holds the frame"
        );
        assert!(
            ((x0 + x1) / 2.0 - 16.0).abs() < 1e-9,
            "x centred on the frame"
        );
        assert!(
            ((y0 + y1) / 2.0 - 2.5).abs() < 1e-9,
            "y centred on the frame"
        );
        assert!(
            (x0, x1) == (2.0, 30.0) || (y0, y1) == (1.0, 4.0),
            "only the narrower axis widens: x {x0}..{x1}, y {y0}..{y1}"
        );
    }

    /// A zoom strictly inside a lone `geo` layer's shapes stays inside them,
    /// at one px-per-degree on both axes.
    #[test]
    fn a_lone_geo_layer_zoomed_inside_its_shapes_stays_there() {
        let square = rectangle((0.0, 10.0), (0.0, 10.0));
        let shapes = geo_shapes(&[square.as_str()]);
        let map = backdrop_channels(false, Default::default());
        let geo = GeoRenderer::default();
        let zoom = ViewExtent {
            x: Some((2.0, 4.0)),
            y: Some((2.0, 4.0)),
        };
        let scales = compose(
            &[&layer(&shapes, &map, &geo, Some(&zoom))],
            &PinnedDomains::default(),
            AxisReverse::default(),
        );
        let (kx, ky) = (
            px_per_unit(&scales, Channel::X),
            px_per_unit(&scales, Channel::Y),
        );
        assert!((kx - ky).abs() < 1e-9, "px per degree x {kx} vs y {ky}");
        for channel in [Channel::X, Channel::Y] {
            let (lo, hi) = linear_domain(&scales, channel);
            assert!(
                lo > 0.0 && hi < 10.0,
                "{channel:?} {lo}..{hi} lies inside the square"
            );
        }
    }

    /// A log fill a sampled mark feeds is refused only when its ends were not
    /// measured. A quantile fill is refused either way, since its cuts need
    /// every value.
    #[test]
    fn a_measured_log_fill_is_kept_and_a_quantile_fill_is_refused() {
        let values: Vec<f64> = (1..=20).map(f64::from).collect();
        let ramp = [[0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0, 1.0]];
        let refused = |scale: Scale, complete: Option<RampDomain>| {
            let mut scales = ScaleSet::new();
            scales.insert(Channel::Fill, scale);
            let domains = UnsampledDomains {
                ramps: vec![(Channel::Fill, complete)],
                ..UnsampledDomains::default()
            };
            unrestorable_under_sampling(&scales, &domains)
        };
        let measured = Some(RampDomain::Log {
            min: 1.0,
            max: 20.0,
        });
        let log = Scale::log_sequential(&values, ramp.to_vec()).unwrap();
        assert_eq!(refused(log.clone(), measured), vec![]);
        assert_eq!(
            refused(log, None),
            vec![(Channel::Fill, Unrestorable::RampUnmeasured)]
        );
        let quantile = Scale::quantile(&values, &ramp, 4).unwrap();
        for ends in [measured, None] {
            assert_eq!(
                refused(quantile.clone(), ends),
                vec![(Channel::Fill, Unrestorable::QuantileCuts)]
            );
        }
    }

    /// `frameAnchor` positions against the un-inset plot frame regardless of
    /// scale insets, and draws into declared plot margins without getting
    /// clipped at `plot_clip`.
    #[test]
    fn frame_anchor_uses_un_inset_plot_frame_and_escapes_plot_clip() {
        use crate::layout::{Insets, Margins};
        use crate::mark::TextRenderer;
        use brightfield_spec::layout::FrameAnchor;

        let batch = RecordBatch::try_new(
            Arc::new(Schema::new(vec![
                Field::new("sport", DataType::Utf8, false),
                Field::new("n", DataType::Utf8, false),
            ])),
            vec![
                Arc::new(StringArray::from(vec!["rowing"])),
                Arc::new(StringArray::from(vec!["42"])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::Y, "sport".to_string());
        cm.insert(Channel::Text, "n".to_string());
        cm.set_frame_anchor(FrameAnchor::Right);
        cm.set_dx(25.0);

        let mut layout = ChartLayout::new(300.0, 200.0);
        layout.margins = Margins {
            top: 20.0,
            right: 40.0,
            bottom: 20.0,
            left: 60.0,
        };
        layout.insets = Insets {
            top: 12.0,
            right: 18.0,
            bottom: 12.0,
            left: 14.0,
        };
        let renderer = TextRenderer;
        let entry = ChartData {
            batch: &batch,
            channel_map: &cm,
            renderer: &renderer,
            layout,
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let (scene, scales) = build_chart_scene(&entry, ChartInk::default());
        assert_eq!(
            scales.plot_frame(),
            Some((
                layout.plot_x_start(),
                layout.plot_x_end(),
                layout.plot_y_start(),
                layout.plot_y_end(),
            )),
            "plot_frame must record un-inset frame edges, not inset scale ranges"
        );
        // The single clip layer pushed for the frame-anchored text mark covers
        // the full chart rect (0..300) rather than clipping at plot_x_end (260).
        let enc = scene.encoding();
        assert!(
            enc.path_data
                .iter()
                .any(|&v| (f32::from_bits(v) - 300.0).abs() < 1e-3),
            "frame-anchored text clip must extend to full chart width 300.0"
        );
    }

    /// A pixel grid with no cells carries its axis's ends in place of the
    /// column, and keeps an axis of dates by them.
    #[test]
    fn an_empty_pixel_grid_keeps_its_pinned_axis_of_dates() {
        let seeded = |end: DataType| {
            let schema = Arc::new(Schema::new(vec![Field::new("__bf_grid_x0", end, true)]));
            let empty = RecordBatch::new_empty(schema);
            let mut cm = ChannelMap::new();
            cm.insert(Channel::X, "day".to_string());
            let renderer = crate::mark::RasterRenderer::default();
            let entry = ChartData {
                batch: &empty,
                channel_map: &cm,
                renderer: &renderer,
                layout: ChartLayout::new(300.0, 200.0),
                view_extent: None,
                highlight: None,
                sample: None,
                beyond_frame: false,
            };
            let pins = PinnedDomains {
                x: Some(PinnedDomain::Time(0, 86_400_000_000)),
                x_written: Some((0.0, 100.0)),
                ..PinnedDomains::default()
            };
            let mut scales = ScaleSet::new();
            seed_written_empty_scales(&mut scales, &[&entry], &pins);
            matches!(scales.get(Channel::X), Some(Scale::Time { .. }))
        };
        assert!(seeded(DataType::Date32));
        assert!(!seeded(DataType::Float64), "numbers are no axis of dates");
    }

    #[test]
    fn seed_written_empty_scales_skips_temporal_and_band_columns() {
        use crate::mark::RasterRenderer;
        use arrow::datatypes::TimeUnit;

        let schema = Arc::new(Schema::new(vec![
            Field::new(
                "ts",
                DataType::Timestamp(TimeUnit::Microsecond, None),
                false,
            ),
            Field::new("py", DataType::Float64, false),
            Field::new("__bf_count", DataType::Float64, false),
        ]));
        let empty = RecordBatch::new_empty(schema);
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "ts".to_string());
        cm.insert(Channel::Y, "py".to_string());
        let renderer = RasterRenderer::default();
        let entry = ChartData {
            batch: &empty,
            channel_map: &cm,
            renderer: &renderer,
            layout: ChartLayout::new(300.0, 200.0),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let pins = PinnedDomains {
            x: Some(PinnedDomain::Linear(0.0, 100.0)),
            y: Some(PinnedDomain::Linear(0.0, 50.0)),
            x_written: Some((0.0, 100.0)),
            y_written: Some((0.0, 50.0)),
            ..PinnedDomains::default()
        };
        let mut scales = ScaleSet::new();
        seed_written_empty_scales(&mut scales, &[&entry], &pins);
        assert!(
            scales.get(Channel::X).is_none(),
            "temporal x column must not be seeded with a numeric linear scale"
        );
        assert_eq!(
            scales.get(Channel::Y).and_then(|s| s.domain_max()),
            Some(50.0),
            "numeric y column is seeded from written yDomain"
        );

        // A written categorical domain (`PinnedDomain::Band`) must not seed a
        // `Scale::Band` onto a numeric or temporal axis, while still seeding a
        // categorical (`Utf8`) column.
        let band_pins = PinnedDomains {
            x: Some(PinnedDomain::Band(vec!["foo".into(), "bar".into()])),
            y: Some(PinnedDomain::Band(vec!["foo".into(), "bar".into()])),
            x_written: Some((0.0, 100.0)),
            y_written: Some((0.0, 50.0)),
            ..PinnedDomains::default()
        };
        let mut bogus_band = ScaleSet::new();
        seed_written_empty_scales(&mut bogus_band, &[&entry], &band_pins);
        assert!(
            bogus_band.get(Channel::X).is_none(),
            "temporal x column must not be seeded with Scale::Band"
        );
        assert!(
            bogus_band.get(Channel::Y).is_none(),
            "non-band numeric y column must not be seeded with Scale::Band"
        );
        let cat_schema = Arc::new(Schema::new(vec![
            Field::new("cat", DataType::Utf8, false),
            Field::new("py", DataType::Float64, false),
        ]));
        let cat_empty = RecordBatch::new_empty(cat_schema);
        let mut cat_cm = ChannelMap::new();
        cat_cm.insert(Channel::X, "cat".to_string());
        cat_cm.insert(Channel::Y, "py".to_string());
        let cat_entry = ChartData {
            batch: &cat_empty,
            channel_map: &cat_cm,
            renderer: &renderer,
            layout: ChartLayout::new(300.0, 200.0),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let mut cat_scales = ScaleSet::new();
        seed_written_empty_scales(&mut cat_scales, &[&cat_entry], &band_pins);
        assert!(
            matches!(cat_scales.get(Channel::X), Some(Scale::Band { .. })),
            "categorical Utf8 column must be seeded with Scale::Band"
        );
        assert!(
            cat_scales.get(Channel::Y).is_none(),
            "numeric y column beside categorical x must still reject Scale::Band"
        );

        // Multi-mark empty plot: a `line` followed by a `barY` (which wants a
        // band X scale) on a numeric column must NOT seed X as `Scale::Linear`,
        // nor seed a `Utf8` column.
        let yaml = r#"
data:
  t:
    - { k: 1, v: 10, name: a }
plot:
  - mark: lineY
    data: { from: t }
    x: k
    y: v
  - mark: barY
    data: { from: t }
    x: k
    y: v
"#;
        let spec = brightfield_spec::parse::parse_spec(yaml, brightfield_spec::parse::Format::Yaml)
            .expect("parses")
            .spec;
        let plot = match spec.root.as_ref().unwrap() {
            brightfield_spec::ast::Component::Plot(p) => p,
            _ => panic!("expected plot"),
        };
        let line_mark = match &plot.items[0] {
            brightfield_spec::ast::Component::Mark(m) => m,
            _ => panic!("expected line mark"),
        };
        let bar_mark = match &plot.items[1] {
            brightfield_spec::ast::Component::Mark(m) => m,
            _ => panic!("expected bar mark"),
        };
        let cm_line = ChannelMap::from_mark_in_spec(line_mark, Some(plot), &spec.params);
        let cm_bar = ChannelMap::from_mark_in_spec(bar_mark, Some(plot), &spec.params);
        assert!(!cm_line.wants_band(Channel::X));
        assert!(cm_bar.wants_band(Channel::X));
        let empty_kv = RecordBatch::new_empty(Arc::new(Schema::new(vec![
            Field::new("k", DataType::Float64, false),
            Field::new("v", DataType::Float64, false),
            Field::new("name", DataType::Utf8, false),
        ])));
        let line_renderer = crate::mark::LineRenderer {
            axis: crate::mark::LineAxis::Y,
            scheme: crate::scale::SequentialScheme::default(),
        };
        let bar_renderer = crate::mark::BarRenderer {
            axis: crate::mark::BarAxis::Y,
        };
        let e_line = ChartData {
            batch: &empty_kv,
            channel_map: &cm_line,
            renderer: &line_renderer,
            layout: ChartLayout::new(300.0, 200.0),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let e_bar = ChartData {
            batch: &empty_kv,
            channel_map: &cm_bar,
            renderer: &bar_renderer,
            layout: ChartLayout::new(300.0, 200.0),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let mut band_scales = ScaleSet::new();
        seed_written_empty_scales(&mut band_scales, &[&e_line, &e_bar], &pins);
        assert!(
            band_scales.get(Channel::X).is_none(),
            "shared X axis wanted as Band by trailing barY must stay unseeded"
        );
        assert_eq!(
            band_scales.get(Channel::Y).and_then(|s| s.domain_max()),
            Some(50.0),
            "numeric non-band Y axis still seeds"
        );

        let mut cm_utf8 = ChannelMap::new();
        cm_utf8.insert(Channel::X, "name".to_string());
        cm_utf8.insert(Channel::Y, "v".to_string());
        let e_utf8 = ChartData {
            batch: &empty_kv,
            channel_map: &cm_utf8,
            renderer: &line_renderer,
            layout: ChartLayout::new(300.0, 200.0),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let mut utf8_scales = ScaleSet::new();
        seed_written_empty_scales(&mut utf8_scales, &[&e_utf8], &pins);
        assert!(
            utf8_scales.get(Channel::X).is_none(),
            "Utf8 column must not be seeded as numeric Linear"
        );
    }

    #[test]
    fn navigated_written_domain_heatmap_keeps_bounded_grid_and_accurate_ramp() {
        use crate::mark::HeatmapRenderer;

        let yaml = r#"
data:
  pts:
    - { px: 10, py: 20 }
plot:
  - mark: heatmap
    data: { from: pts }
    x: px
    y: py
xDomain: [0, 100]
yDomain: [0, 100]
"#;
        let spec = brightfield_spec::parse::parse_spec(yaml, brightfield_spec::parse::Format::Yaml)
            .expect("parses")
            .spec;
        let plot = match spec.root.as_ref().unwrap() {
            brightfield_spec::ast::Component::Plot(p) => p,
            _ => panic!("expected plot"),
        };
        let mark = match &plot.items[0] {
            brightfield_spec::ast::Component::Mark(m) => m,
            _ => panic!("expected mark"),
        };
        let cm = ChannelMap::from_mark_in_spec(mark, Some(plot), &spec.params);
        assert_eq!(cm.grid_cell_size(), (Some(1.0), Some(1.0)));

        let make_batch = |xs: Vec<f64>, ys: Vec<f64>, cs: Vec<f64>| {
            let schema = Arc::new(Schema::new(vec![
                Field::new("px", DataType::Float64, false),
                Field::new("py", DataType::Float64, false),
                Field::new("__bf_count", DataType::Float64, false),
            ]));
            RecordBatch::try_new(
                schema,
                vec![
                    Arc::new(Float64Array::from(xs)),
                    Arc::new(Float64Array::from(ys)),
                    Arc::new(Float64Array::from(cs)),
                ],
            )
            .unwrap()
        };

        // (a) Zoomed OUT to [0, 10000] (batch binned at pitch 100.0): must NOT
        // divide 10,000 by un-navigated step 1.0 during pass 1 of infer_multi_mark_scales.
        let wide = make_batch(
            vec![50.0, 9950.0, 50.0, 9950.0],
            vec![50.0, 50.0, 9950.0, 9950.0],
            vec![2.0, 3.0, 4.0, 5.0],
        );
        let renderer = HeatmapRenderer::default();
        let wide_ext = ViewExtent {
            x: Some((0.0, 10_000.0)),
            y: Some((0.0, 10_000.0)),
        };
        let entry = ChartData {
            batch: &wide,
            channel_map: &cm,
            renderer: &renderer,
            layout: ChartLayout::new(300.0, 300.0),
            view_extent: Some(&wide_ext),
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let wide_scales = infer_multi_mark_scales(&[&entry], ChartInk::default());
        assert!(wide_scales.get(Channel::Fill).is_some());

        // (b) Zoomed IN to [40, 42] (batch binned at pitch 0.02): Fill domain_max
        // must match the true navigated KDE peak, not an inflated pass-1 merge.
        let fine = make_batch(
            vec![40.01, 40.03, 40.05, 40.01, 40.03, 40.05],
            vec![40.01, 40.01, 40.01, 40.03, 40.03, 40.03],
            vec![1.0, 5.0, 1.0, 2.0, 8.0, 2.0],
        );
        let fine_ext = ViewExtent {
            x: Some((40.0, 42.0)),
            y: Some((40.0, 42.0)),
        };
        let fine_entry = ChartData {
            batch: &fine,
            channel_map: &cm,
            renderer: &renderer,
            layout: ChartLayout::new(300.0, 300.0),
            view_extent: Some(&fine_ext),
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let fine_scales = infer_multi_mark_scales(&[&fine_entry], ChartInk::default());
        let mut cm_plain = ChannelMap::new();
        cm_plain.insert(Channel::X, "px".to_string());
        cm_plain.insert(Channel::Y, "py".to_string());
        let plain_entry = ChartData {
            batch: &fine,
            channel_map: &cm_plain,
            renderer: &renderer,
            layout: ChartLayout::new(300.0, 300.0),
            view_extent: Some(&fine_ext),
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let expected_max = infer_multi_mark_scales(&[&plain_entry], ChartInk::default())
            .get(Channel::Fill)
            .and_then(|s| s.domain_max())
            .expect("plain fill scale");
        let fill_max = fine_scales
            .get(Channel::Fill)
            .and_then(|s| s.domain_max())
            .expect("fill scale");
        assert!(
            (fill_max - expected_max).abs() < 1e-9,
            "zoomed-in heatmap Fill domain_max {fill_max} must match navigated KDE peak {expected_max}"
        );

        // (c) Single-axis navigation (X zoomed to [40, 42], Y unnavigated with
        // sparse centres 10.5 and 60.5): X uses its fine 0.02 batch step while
        // Y retains its declared 1.0 pitch (widening by ±0.5 to [10.0, 61.0],
        // not ±25.0 from `bin_step`).
        let sparse_y = make_batch(
            vec![40.01, 40.03, 40.01, 40.03],
            vec![10.5, 10.5, 60.5, 60.5],
            vec![1.0, 2.0, 3.0, 4.0],
        );
        let x_only_ext = ViewExtent {
            x: Some((40.0, 42.0)),
            y: None,
        };
        let x_only_entry = ChartData {
            batch: &sparse_y,
            channel_map: &cm,
            renderer: &renderer,
            layout: ChartLayout::new(300.0, 300.0),
            view_extent: Some(&x_only_ext),
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let x_only_scales = infer_multi_mark_scales(&[&x_only_entry], ChartInk::default());
        let y_scale = x_only_scales.get(Channel::Y).expect("y scale");
        assert!(
            (y_scale.domain_min().unwrap() - 10.0).abs() < 1e-6
                && (y_scale.domain_max().unwrap() - 61.0).abs() < 1e-6,
            "unnavigated Y axis must keep declared 1.0 pitch (±0.5 -> [10, 61]), got ({:?}, {:?})",
            y_scale.domain_min(),
            y_scale.domain_max()
        );
    }

    #[test]
    fn colour_categories_apply_includes_text_x_and_text_y() {
        assert!(colour_categories_apply(&[MarkKind::TextX]));
        assert!(colour_categories_apply(&[MarkKind::TextY]));
    }

    #[test]
    fn multi_element_literal_texts_remap_across_row_filtering_and_facet_splits() {
        use crate::facet::{FacetGrid, FacetValues, MeasuredFacets};
        use brightfield_spec::{parse_spec, Format};

        let glyph_ids = |scene: &Scene| -> Vec<u32> {
            scene
                .encoding()
                .resources
                .glyphs
                .iter()
                .map(|g| g.id)
                .collect()
        };
        let render_single = |label: &str, x: f64| {
            let batch = RecordBatch::try_from_iter([(
                "__bf_rule_value",
                Arc::new(Float64Array::from(vec![x])) as ArrayRef,
            )])
            .expect("batch");
            let mut cm = ChannelMap::new();
            cm.insert(Channel::X, "__bf_rule_value".into());
            cm.set_literal_texts(vec![Some(label.to_string())]);
            let renderer = crate::mark::TextAxisRenderer {
                axis: crate::mark::TextAxis::X,
            };
            let mut scales = ScaleSet::new();
            scales.set_plot_frame((0.0, 200.0, 20.0, 120.0));
            scales.insert(
                Channel::X,
                Scale::Linear {
                    domain_min: 0.0,
                    domain_max: 40.0,
                    range_start: 0.0,
                    range_end: 200.0,
                    tuning: Default::default(),
                },
            );
            let mut scene = Scene::new();
            let entry = ChartData {
                batch: &batch,
                channel_map: &cm,
                renderer: &renderer,
                layout: ChartLayout::new(200.0, 140.0),
                view_extent: None,
                highlight: None,
                sample: None,
                beyond_frame: false,
            };
            render_entry(&mut scene, &entry, &scales);
            scene
        };

        // 1. `{ mark: textX, data: [10, 20, 30], text: ['a', 'b', 'c'], select: last }`
        // must draw `'c'` (not `'a'`) at x = 30.
        let select_spec = parse_spec(
            "plot:\n  - mark: textX\n    data: [10, 20, 30]\n    text: ['a', 'b', 'c']\n    select: last\n",
            Format::Yaml,
        )
        .expect("parses")
        .spec;
        let select_marks = brightfield_sql::collect_marks(&select_spec);
        let select_plots = brightfield_sql::plot_of_each_mark(&select_spec);
        let select_cm =
            ChannelMap::from_mark_in_spec(select_marks[0], select_plots[0], &select_spec.params);
        let select_batch = RecordBatch::try_from_iter([(
            "__bf_rule_value",
            Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0])) as ArrayRef,
        )])
        .expect("batch");
        let renderer = crate::mark::TextAxisRenderer {
            axis: crate::mark::TextAxis::X,
        };
        let mut scales = ScaleSet::new();
        scales.set_plot_frame((0.0, 200.0, 20.0, 120.0));
        scales.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 40.0,
                range_start: 0.0,
                range_end: 200.0,
                tuning: Default::default(),
            },
        );
        let mut selected_scene = Scene::new();
        let entry = ChartData {
            batch: &select_batch,
            channel_map: &select_cm,
            renderer: &renderer,
            layout: ChartLayout::new(200.0, 140.0),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        render_entry(&mut selected_scene, &entry, &scales);

        let expected_c = render_single("c", 30.0);
        let wrong_a = render_single("a", 30.0);
        assert_eq!(glyph_ids(&selected_scene), glyph_ids(&expected_c));
        assert_ne!(glyph_ids(&selected_scene), glyph_ids(&wrong_a));
        let sel_tx = selected_scene.encoding().resources.glyph_runs[0].transform;
        let exp_tx = expected_c.encoding().resources.glyph_runs[0].transform;
        assert_eq!(sel_tx, exp_tx, "expected 'c' drawn at x = 30");

        // 2. A split faceted plot with multi-element `text: [...]` must pair each
        // panel's rows with their original labels rather than indexing from 0 in
        // every panel.
        let facet_spec = parse_spec(
            "data:\n  t: [{ x: 1, f: p }]\nplot:\n  - mark: textX\n    data: { from: t }\n    x: x\n    fx: f\n    text: ['a', 'b', 'c', 'd']\n",
            Format::Yaml,
        )
        .expect("parses")
        .spec;
        let facet_marks = brightfield_sql::collect_marks(&facet_spec);
        let facet_plots = brightfield_sql::plot_of_each_mark(&facet_spec);
        let facet_cm =
            ChannelMap::from_mark_in_spec(facet_marks[0], facet_plots[0], &facet_spec.params);
        let facet_batch = RecordBatch::try_from_iter([
            (
                "x",
                Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0, 35.0])) as ArrayRef,
            ),
            (
                "f",
                Arc::new(StringArray::from(vec!["p", "q", "p", "q"])) as ArrayRef,
            ),
        ])
        .expect("batch");
        let layout = ChartLayout::new(320.0, 200.0);
        let values = FacetValues::of(
            [(&facet_batch, facet_cm.facets())],
            &MeasuredFacets::default(),
        )
        .expect("faceted");
        let grid = FacetGrid::new(values, layout);
        let panel = grid.panel_layout(0, 0);
        let facet_entry = ChartData {
            batch: &facet_batch,
            channel_map: &facet_cm,
            renderer: &renderer,
            layout: panel,
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let options = PlotOptions {
            draw_inline_legend: false,
            titles: &ResolvedTitles::default(),
            domains: &UnsampledDomains::default(),
            pins: &PinnedDomains::default(),
            tick_counts: TickCounts::default(),
            tick_formats: &TickFormats::default(),
            grid: GridLines::default(),
            axis_ends: AxisEnds::default(),
            axis_reverse: AxisReverse::default(),
            colour_override: &ColourOverride::default(),
            colour_reverse: false,
            ink: ChartInk::default(),
            strip_chrome: true,
            facets: Some(&grid),
        };
        let drawn_scene = draw_plot(&[&facet_entry], &options).scene;
        let expected_ids: Vec<u32> = ["a", "c", "b", "d"]
            .into_iter()
            .flat_map(|lbl| glyph_ids(&render_single(lbl, 10.0)))
            .collect();
        let actual_ids = glyph_ids(&drawn_scene);
        assert_eq!(
            actual_ids, expected_ids,
            "panel p gets (a, c) and panel q gets (b, d)"
        );
    }
}
