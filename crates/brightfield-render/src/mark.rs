//! `MarkRenderer` trait, highlight and opacity helpers, renderer registry, and
//! child modules for each mark kind.
//!
//! Each renderer consumes a `RecordBatch` + `ChannelMap` + `ScaleSet` and
//! produces Vello scene fragments (fill/stroke operations).

use arrow::array::{Array, Float64Array, StringArray, TimestampMicrosecondArray, UInt32Array};
use arrow::compute::take_record_batch;
use arrow::datatypes::{DataType, TimeUnit};
use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::NumberOrColumn;
use brightfield_spec::vocab::MarkKind;
use kurbo::{Line, Rect};
use peniko::Color;
use vello::Scene;

use crate::channel::{Channel, ChannelMap, OpacityRanges};
use crate::ink::ChartInk;
use crate::layout::Insets;
use crate::scale::{
    apply_colour_override, ColourOverride, ColourScale, Scale, ScaleSet, SequentialScheme,
};

mod area;
mod arrow_mark;
mod axis_mark;
mod bar;
mod cell;
mod conic;
mod contour;
mod delaunay;
mod density;
mod density_curve;
mod dot;
mod drawn;
mod errorbar;
mod fit;
mod frame;
mod geo;
mod globe;
mod grid_field;
mod grid_groups;
mod grid_interpolate;
mod grid_order;
mod grid_smooth;
mod heatmap;
mod hexbin;
mod hexgrid;
mod image;
mod line;
mod link;
mod outline;
mod pixel_grid;
mod projection;
mod raster;
mod rect;
mod regression;
mod rule;
mod series;
mod specialist;
mod stack;
mod text;
mod tick;
mod tip_rows;
mod vector;
mod waffle;

pub(crate) use area::stacked_area_extent;
pub use area::{AreaAxis, AreaRenderer};
pub use arrow_mark::ArrowRenderer;
pub(crate) use axis_mark::{
    facet_ticks, format_band_tick_label, plot_axis_ticks, render_axis_geometry,
    render_axis_mark_on_panel, render_axis_mark_title_only, render_facet_axis_mark,
    render_facet_grid_mark, resolve_axis_anchor, titled_with_arrow, AxisDrawing, AxisLook,
    AxisOwner, AxisPlace, LabelBoxes, MarkTitle, PanelChoice,
};
pub use axis_mark::{interval_cuts_axis, interval_cuts_names, AxisMarkRenderer, ExplicitAxisKind};
pub(crate) use bar::stacked_extent;
pub use bar::{plan_bar_x_labels, BarAxis, BarRenderer, PlacedBarXLabel, BAR_LABEL_SIZE};
pub use brightfield_spec::vocab::is_picture_address;
pub use cell::{CellAxis, CellRenderer};
pub use conic::{Conic, ConicKind};
pub use contour::ContourRenderer;
pub use delaunay::{DelaunayKind, DelaunayRenderer};
pub use density::{Density1DRenderer, Density2DRenderer, DensityAxis};
pub use dot::{DotAxis, DotRenderer};
pub use drawn::{band_keys, elements, row_points, row_points_for};
pub use errorbar::{ErrorbarAxis, ErrorbarRenderer};
pub use fit::shapes_frame;
pub use frame::FrameRenderer;
pub use geo::{
    graticule, graticule_at, graticule_label, graticule_step, GeoExtent, GeoFeatures, GeoRenderer,
    GraticuleKind, GraticuleLine, PlotGraticule, MIN_EXTENT_DEGREES,
};
pub(crate) use globe::fit_map;
pub(crate) use globe::sphere_path;
pub use globe::{globe_frame, graticule_every_ten, sphere_outline, GlobeRenderer};
pub use grid_groups::{groups_drawn_together, work_done, MOST_GROUPS};
pub use grid_order::sort_reads_a_point;
pub use heatmap::HeatmapRenderer;
pub use hexbin::HexbinRenderer;
pub use hexgrid::HexgridRenderer;
pub use image::{picture_sources, Fit, ImageRenderer, Picture, Pictures};
pub use line::{LineAxis, LineRenderer};
pub use link::LinkRenderer;
pub(crate) use pixel_grid::grid_end_field;
pub use pixel_grid::{cells_are_named, density_grids, DensityGrid, PixelGridRenderer};
pub use projection::{Projection, MERCATOR_CLIP_LAT};
pub use raster::RasterRenderer;
pub use rect::{RectKind, RectRenderer};
pub use regression::RegressionRenderer;
pub use rule::{RuleAxis, RuleRenderer};
pub use specialist::{is_specialist, reads_specialist_options, Colouring, SpecialistOptions};
pub use text::{TextAxis, TextAxisRenderer, TextRenderer};
pub use tick::{TickAxis, TickRenderer};
pub use tip_rows::TipRows;
pub use vector::{
    hexagon, length_unit, vector_placement, HexagonRenderer, VectorRenderer, VectorShape,
};
pub use waffle::{waffle_outline, WaffleGrid, WaffleRenderer};

use geo::aspect_fit_domains;
pub(crate) use geo::geo_projected_bbox;
use hexgrid::DEFAULT_HEX_BIN_WIDTH;
pub use outline::mark_is_filled;
use outline::RampedStroke;
pub(crate) use text::{column_as_labels, number_labels};

/// The `otherwise` override a highlight applies to its NON-matching
/// (deemphasised) rows — the flat Mosaic `Highlight` surface. Every
/// field is optional; an all-`None` style falls back to the Mosaic default
/// (`opacity` 0.2). `opacity`/`fill_opacity` SCALE the resolved alpha; `fill`
/// REPLACES the resolved RGB. `stroke`/`stroke_opacity` are modelled for corpus
/// fidelity but unimplemented at the render site (no fill-vs-stroke
/// discriminator, no driving fixture).
#[derive(Clone, Debug, Default)]
pub struct HighlightStyle {
    /// Element-opacity multiplier for deemphasised rows (Mosaic default 0.2).
    pub opacity: Option<f64>,
    /// Literal fill colour replacing the resolved RGB (e.g. `#ccc`).
    pub fill: Option<Color>,
    /// Fill-alpha multiplier for deemphasised rows.
    pub fill_opacity: Option<f64>,
    /// Modelled, unimplemented in v1.
    pub stroke: Option<Color>,
    /// Modelled, unimplemented in v1.
    pub stroke_opacity: Option<f64>,
}

impl From<&brightfield_spec::analysis::HighlightStyle> for HighlightStyle {
    /// Resolve a spec-side highlight `otherwise` style (CSS colour strings)
    /// into the render style (parsed `Color`s). Shared by app assembly
    /// AND the command-log mark rebuild, so a re-queried mark dims
    /// identically after a structural edit / undo (a rebuild that dropped this
    /// silently killed highlight dimming).
    fn from(style: &brightfield_spec::analysis::HighlightStyle) -> Self {
        let colour = |written: &Option<String>| {
            written
                .as_deref()
                .and_then(parse_colour_literal)
                .filter(|colour| colour.components[3] > 0.0)
        };
        HighlightStyle {
            opacity: style.opacity,
            fill: colour(&style.fill),
            fill_opacity: style.fill_opacity,
            stroke: colour(&style.stroke),
            stroke_opacity: style.stroke_opacity,
        }
    }
}

/// Default deemphasis alpha multiplier when a highlight carries no override
/// fields: Mosaic's `opacity` default for the non-matching set, shared with
/// `meridian_design::viz::DEEMPHASIS_ALPHA`.
const DEFAULT_DIMMED_ALPHA: f32 = meridian_design::viz::DEEMPHASIS_ALPHA;

/// Highlight state for per-row dim/emphasis rendering.
///
/// When active, rows where `predicate(row_index)` returns `true` render
/// untouched (the SELECTED set keeps its normal appearance); rows where it
/// returns `false` are deemphasised per `otherwise` — the Mosaic `highlight`
/// semantics.
pub struct HighlightState {
    /// Predicate: returns `true` for rows that should render untouched.
    pub predicate: Box<dyn Fn(usize) -> bool + Send + Sync>,
    /// The override applied to non-matching (deemphasised) rows.
    pub otherwise: HighlightStyle,
}

/// Reserved column carrying the per-GROUP selected part in the mark's own
/// additive measure (row count for `count`, conditional sum for `sum`), as
/// emitted by `brightfield-sql`'s `SELECTED_COUNT_COLUMN`. The two literals
/// must agree; the same duplication `__bf_count` already carries across this
/// boundary, and for the same reason: this crate does not depend on
/// `brightfield-sql`.
const SELECTED_COUNT_COLUMN: &str = "__bf_selected_count";

/// Build a per-row [`HighlightState`] from a re-queried batch's reserved
/// membership column and the mark's resolved `otherwise` style. Returns `None`
/// when the batch carries neither — the at-rest / empty-selection case, so every
/// row renders normally — or when the column it does carry has the wrong type.
///
/// Two forms, one for each shape a query can come back in.
///
/// * [`brightfield_spec::analysis::SELECTED_COLUMN`], a per-row boolean, for a
///   mark whose rows are rows. The booleans are copied into an owned `Vec` the
///   predicate closure captures, so the returned state is self-contained
///   (`Send + Sync + 'static`). A NULL membership (a predicate over a NULL
///   column) reads as not-selected → deemphasised, matching Mosaic (only rows
///   the predicate proves in stay lit).
/// * The private `SELECTED_COUNT_COLUMN`, a per-group count, for a mark whose
///   rows are groups. There is no whole element to keep lit here — a group is
///   selected in PART — so every group reads as non-matching and the mark is
///   deemphasised whole, which is Mosaic's `highlight` reading of a group. What
///   this state adds over the batch alone is the author's `otherwise`: a
///   renderer that can draw a part of its own shape reads the counts straight
///   off the batch either way.
#[must_use]
pub fn build_highlight_state(
    batch: &RecordBatch,
    style: &HighlightStyle,
) -> Option<HighlightState> {
    use arrow::array::BooleanArray;
    if let Ok(idx) = batch
        .schema()
        .index_of(brightfield_spec::analysis::SELECTED_COLUMN)
    {
        let col = batch.column(idx).as_any().downcast_ref::<BooleanArray>()?;
        let selected: Vec<bool> = (0..col.len())
            .map(|i| !col.is_null(i) && col.value(i))
            .collect();
        return Some(HighlightState {
            predicate: Box::new(move |row| selected.get(row).copied().unwrap_or(false)),
            otherwise: style.clone(),
        });
    }
    batch.schema().index_of(SELECTED_COUNT_COLUMN).ok()?;
    Some(HighlightState {
        predicate: Box::new(|_| false),
        otherwise: style.clone(),
    })
}

/// The per-group selected part a batch carries (row count for `count`,
/// conditional sum for `sum`), read once. Returns `None` when the column is
/// absent (row-level marks, marks at rest, and non-additive aggregates whose
/// highlight is withheld).
///
/// Read off the BATCH rather than off a [`HighlightState`], the way `__bf_count`
/// and the hexbin geometry columns are: the column is projected only under a
/// live highlight, so its presence is the signal, and a renderer handed the
/// batch can act on it whether or not the caller also resolved the author's
/// deemphasis style.
fn selected_counts(batch: &RecordBatch) -> Option<Vec<Option<f64>>> {
    column_as_f64(batch, SELECTED_COUNT_COLUMN)
}

/// The ink for the part of a bar the selection did NOT account for: the mark's
/// own colour, deemphasised.
///
/// Takes the author's `otherwise` when the render call was handed a
/// [`HighlightState`], and the module default when it was not — the same default
/// [`apply_highlight`] applies to a non-matching row of a per-row mark.
fn remainder_ink(ink: Color, row: usize, highlight: Option<&HighlightState>) -> Color {
    match highlight {
        Some(_) => apply_highlight(ink, row, highlight),
        None => deemphasise(ink, &HighlightStyle::default()),
    }
}

/// The fraction of row `row`'s group the selection accounts for, given the
/// group's own drawn value: returns `None` when the selected-part column is
/// absent, this group's entry is missing, either value is non-finite or zero,
/// or the selected part has the opposite sign to the drawn bar.
///
/// Handles both positive and negative additive bars (e.g. a negative `sum`
/// whose selected subset is also negative). Clamped to `[0, 1]` so an overdraw
/// never runs past the bar's tip (including when mixed-sign rows make a
/// selected subset sum exceed the group's net total).
fn selected_fraction_of(counts: Option<&Vec<Option<f64>>>, row: usize, total: f64) -> Option<f64> {
    let selected = (*counts?.get(row)?)?;
    let same_sign = (total > 0.0 && selected > 0.0) || (total < 0.0 && selected < 0.0);
    (same_sign && total.is_finite() && selected.is_finite()).then(|| (selected / total).min(1.0))
}

/// Floor on the pixel extent of a part-of-whole overdraw that stands for a
/// non-empty selection.
///
/// A sub-pixel rectangle rasterises as partial coverage, so a selection small
/// enough fades toward invisible — and invisible is the reading that means no
/// selection at all, which is the confusion this treatment exists to remove. A
/// floor makes a tiny selection a hairline instead.
const MIN_SELECTED_EXTENT_PX: f64 = 0.25;

/// The far edge of the part-of-whole overdraw: `fraction` of the way from a
/// bar's baseline at `base` to its tip at `tip`, in pixels.
///
/// Floored at [`MIN_SELECTED_EXTENT_PX`] in the direction the bar grows, and
/// never past `tip` — a bar that is itself sub-pixel gets its whole extent
/// rather than an overdraw longer than the bar it is part of.
fn selected_tip(base: f64, tip: f64, fraction: f64) -> f64 {
    let span = tip - base;
    let drawn = span * fraction;
    let floor = MIN_SELECTED_EXTENT_PX.min(span.abs());
    if drawn.abs() >= floor {
        base + drawn
    } else {
        base + floor.copysign(span)
    }
}

/// Parse a CSS hex colour (`#rgb`, `#rgba`, `#rrggbb`, or `#rrggbbaa`) into a
/// [`Color`]. `None` for any other form (a named colour, `none`, or malformed
/// hex) — the caller then leaves the resolved colour's RGB untouched. Alpha
/// defaults to opaque when not given.
///
/// The four accepted lengths are exactly the four
/// `brightfield_spec::vocab::is_colour_literal` recognises. They have to match:
/// a form classified as a colour but not parseable here is a spec the chart
/// silently draws in the wrong ink.
#[must_use]
pub fn parse_css_hex(s: &str) -> Option<Color> {
    let hex = s.trim().strip_prefix('#')?;
    let to = |b: &[u8]| -> Option<f32> {
        let s = std::str::from_utf8(b).ok()?;
        Some(u8::from_str_radix(s, 16).ok()? as f32 / 255.0)
    };
    // A single hex nibble in `#rgb` expands to two identical nibbles (`c` → `cc`),
    // i.e. the byte value `nibble * 17` (0x11).
    let dup = |c: u8| -> Option<f32> {
        let s = std::str::from_utf8(std::slice::from_ref(&c)).ok()?;
        Some(u8::from_str_radix(s, 16).ok()? as f32 * 17.0 / 255.0)
    };
    let b = hex.as_bytes();
    match b.len() {
        3 => Some(Color::new([dup(b[0])?, dup(b[1])?, dup(b[2])?, 1.0])),
        4 => Some(Color::new([dup(b[0])?, dup(b[1])?, dup(b[2])?, dup(b[3])?])),
        6 => Some(Color::new([
            to(&b[0..2])?,
            to(&b[2..4])?,
            to(&b[4..6])?,
            1.0,
        ])),
        8 => Some(Color::new([
            to(&b[0..2])?,
            to(&b[2..4])?,
            to(&b[4..6])?,
            to(&b[6..8])?,
        ])),
        _ => None,
    }
}

/// Resolve a colour-channel **constant** — what a spec means by
/// `fill: steelblue`, `fill: '#ccc'` or `stroke: none` — into the ink to paint.
///
/// Hex first (this crate's own parser), then the CSS keyword table in
/// `brightfield-spec`, which is the same table
/// [`brightfield_spec::vocab::is_colour_literal`] classifies against — so a
/// string classified as a colour and a string paintable as one cannot drift
/// apart in the keyword direction.
///
/// `None` means **recognised but not resolvable here**, and the caller keeps
/// whatever default it had. Two forms land there deliberately:
///
/// - `currentColor`, which names an inherited text colour from a CSS cascade
///   this renderer does not have.
/// - functional notation — `rgb(…)`, `hsl(…)`, `lab(…)` — which
///   `is_colour_literal` accepts by shape (so a binned rect binding one is
///   correctly read as carrying no groups) and nothing here parses.
///
/// Both are gaps, not decisions, and a spec that writes one gets the default
/// mark ink rather than an invented colour.
#[must_use]
pub fn parse_colour_literal(s: &str) -> Option<Color> {
    if let Some(c) = parse_css_hex(s) {
        return Some(c);
    }
    let [r, g, b, a] = brightfield_spec::vocab::css_colour_keyword_rgb(s)?;
    Some(Color::new([
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
        f32::from(a) / 255.0,
    ]))
}

/// Whether `s` is `var(--plot-background)`, Observable Plot's name for the page
/// behind a plot, which a colour channel paints in the surface of the theme
/// drawn ([`ChannelMap::colour_in`]). Spaces are not significant.
#[must_use]
pub fn names_plot_background(s: &str) -> bool {
    let compact: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    compact == "var(--plot-background)"
}

/// Interpolation state for an animated mark frame: the previous frame's pixel
/// positions and the blend factor (`0.0` = previous, `1.0` = current).
#[derive(Clone, Copy, Debug)]
pub struct Interpolation<'a> {
    /// Pixel `(x, y)` pairs from the previous frame.
    pub prev_positions: &'a [(f64, f64)],
    /// Interpolation factor (`0.0` = previous, `1.0` = current).
    pub t: f64,
}

/// Trait for per-mark-family rendering.
///
/// Each implementation produces Vello scene fragments from Arrow data
/// mapped through scales.
pub trait MarkRenderer {
    /// Render the mark into the given scene.
    ///
    /// When `highlight` is `Some`, matching rows render untouched;
    /// non-matching rows are deemphasised per the highlight's `otherwise` style.
    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        highlight: Option<&HighlightState>,
    );

    /// Render the mark knowing its query could **not** be narrowed to the
    /// plot's frame — it still summarises rows that are off screen.
    ///
    /// A navigated plot filters the marks whose plans can carry a bound; a
    /// scalar aggregate with no grouping key beneath it cannot, so it returns
    /// the byte-identical row it returned at full extent and its drawing is
    /// clipped at the frame edge. What a reader then sees is a fit that looks
    /// exactly like a fit over the visible points. The panel says otherwise in
    /// a sentence, but a screenshot carries the picture and drops the sentence,
    /// and the picture is what people keep. So the difference has to be in the
    /// data ink.
    ///
    /// **The default is deliberately `render` unchanged, and that is a hazard
    /// worth naming.** Most marks are row-level: they rescope, this is never
    /// called for them, and inventing a treatment they would never wear is
    /// worse than nothing. But it means a mark that *should* distinguish itself
    /// and does not looks perfectly healthy from here. The obligation travels
    /// with the mark: if a summarising mark is added — and `declined` names
    /// mark kinds, not just this one — it owes an override, and the test that
    /// holds this one (`the_unrescoped_fit_is_dashed_in_the_exported_picture`)
    /// is the shape to copy.
    fn render_beyond_frame(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        highlight: Option<&HighlightState>,
    ) {
        self.render(scene, batch, channel_map, scales, highlight);
    }

    /// Render with interpolation between previous and current positions.
    ///
    /// `interpolation.prev_positions` are pixel `(x, y)` pairs from the previous
    /// frame and `interpolation.t` is the blend factor (`0.0` = prev, `1.0` =
    /// current). Default implementation forwards to `render()`, ignoring
    /// interpolation.
    fn render_interpolated(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        _interpolation: Interpolation<'_>,
        highlight: Option<&HighlightState>,
    ) {
        self.render(scene, batch, channel_map, scales, highlight);
    }

    /// The channel whose value-axis domain must include zero for this mark to
    /// render correctly — e.g. bars baseline at zero, so a domain of [10, 30]
    /// would otherwise place the baseline far below the plot. `None` for marks
    /// that don't need a zero baseline. The scene builder extends the named
    /// scale's domain to include 0 before rendering.
    fn zero_baseline_channel(&self) -> Option<Channel> {
        None
    }

    /// Like [`Self::zero_baseline_channel`], but aware of the mark's bindings
    /// (for example `areaY` skips the zero baseline when either `y1` or `y2` is
    /// given, `rectY` skips it when both `y1` and `y2` are given or when
    /// `interval` spans the value axis, and `barY` skips it when `interval` is
    /// given; symmetrically on `x` for `areaX`, `rectX`, and `barX`).
    fn zero_baseline_channel_for_map(&self, _channel_map: &ChannelMap) -> Option<Channel> {
        self.zero_baseline_channel()
    }

    /// Plot-wide series rank for a stacked mark on a faceted plot, computed
    /// once from the full batch before `Layer::draw` splits rows per panel so
    /// each panel stacks series in the same order as scale inference
    /// (`faceted_draw_plot_shares_plot_wide_series_order_and_matches_wiggle_domain`).
    fn plot_stack_series_rank(
        &self,
        _batch: &RecordBatch,
        _channel_map: &ChannelMap,
    ) -> Option<std::collections::HashMap<Option<String>, usize>> {
        None
    }

    /// The colour channels this mark builds a ramp under when the channel names
    /// a number column: `stroke` for a line, and `fill` and `stroke` for a dot or a
    /// vector. Empty for a mark that takes no ramp from its own columns, whose
    /// numbers therefore do not move the ends of a ramp it shares a plot with.
    ///
    /// A sampled plot asks it to know which ramps its sampled marks feed
    /// ([`crate::scene::complete_ramps`]).
    fn ramp_channels(&self) -> &'static [Channel] {
        &[]
    }

    /// [`MarkRenderer::ramp_channels`] under `channel_map`, for a mark whose
    /// options add to them: a line or a link has a `fill` ramp once a
    /// `fillOpacity` fills its shape
    /// (`a_renderer_names_the_channels_it_builds_a_ramp_under`).
    fn ramp_channels_for_map(&self, _channel_map: &ChannelMap) -> &'static [Channel] {
        self.ramp_channels()
    }

    /// How far, in pixels, this mark's drawing reaches past the place its row
    /// stands at, on each side it is moved towards. The plot's inset keeps that
    /// room at each end of a continuous axis, so the figure over the tallest bar
    /// is inside the frame the marks are clipped at. Zero for a mark drawn where
    /// its row stands, which the default inset has room for.
    fn reach(&self, _batch: &RecordBatch, _channel_map: &ChannelMap) -> Insets {
        Insets::default()
    }

    /// Contribute positional scales this mark needs but that generic column
    /// inference can't supply from the executed batch. The scene builders call
    /// this once per mark after `infer_scales`/`infer_scales_multi`, before
    /// rendering, passing the plot-area pixel ranges.
    ///
    /// Most marks need nothing here — their x/y bind to inferable columns, so
    /// the default is a no-op. Statistical marks transform their data, leaving a
    /// positional axis with no inferable column:
    ///   - regression emits only coefficients, so its x/y domains come from the
    ///     emitted `x_min`/`x_max`/`y_min`/`y_max` extents;
    ///   - 1D density has no data column on the perpendicular "density" axis.
    fn augment_scales(
        &self,
        _scales: &mut ScaleSet,
        _batch: &RecordBatch,
        _channel_map: &ChannelMap,
        _x_range: (f64, f64),
        _y_range: (f64, f64),
    ) {
    }

    /// Whether this mark suppresses the plot frame — the grid, axes, and tick
    /// labels. A mark drawing through a map projection reads as a map rather
    /// than as a cartesian plot, and its plot draws a graticule behind it
    /// ([`PlotGraticule`]), so a second set of hairlines at a different spacing
    /// is two grids over one picture. Defaults to `false` (mirrors
    /// [`Self::zero_baseline_channel`]: zero impact on existing renderers); the
    /// scene builders skip the frame when any entry returns `true`.
    ///
    /// It takes the mark's [`ChannelMap`] because outside `geo` the answer is a
    /// property of the MARK rather than of the renderer: one `DotRenderer` draws
    /// both a scatter, which needs its axes, and a point map, which does not,
    /// and the plot projection the channel map carries is what distinguishes
    /// them — `a_projected_dot_mark_draws_no_axis_labels` drives both cases.
    fn suppresses_frame(&self, _channel_map: &ChannelMap) -> bool {
        false
    }

    /// Whether this mark's geometry is clipped to the plot's inner area.
    /// Defaults to `true`. `FrameRenderer` returns `false` so its border along
    /// the plot edges is not cut in half by the mark clip.
    fn clips_to_plot(&self) -> bool {
        true
    }

    /// Which part of the globe this mark draws, for the two that draw one. The
    /// plot that holds it shows the projection's whole frame
    /// ([`globe_frame`]), and a [`GlobeMark::Graticule`] takes the place of the
    /// graticule a projected plot draws by itself.
    fn globe(&self) -> Option<GlobeMark> {
        None
    }
}

/// The marks drawn from a projection alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlobeMark {
    /// `sphere`: the outline of the globe.
    Outline,
    /// `graticule`: its lines of longitude and latitude.
    Graticule,
}

/// The channel whose value-axis domain must include zero for `kind`
/// (`barY`/`areaY`/`rectY` on `Y`, `barX`/`areaX`/`rectX` on `X`).
///
/// Shared between the mark renderers, composition-time checks, and the
/// builder's shelf so all three agree on which mark kinds carry a zero
/// baseline and on which axis.
#[must_use]
pub fn zero_baseline_channel_for(kind: MarkKind) -> Option<Channel> {
    match kind {
        MarkKind::BarY | MarkKind::WaffleY | MarkKind::AreaY | MarkKind::RectY => Some(Channel::Y),
        MarkKind::BarX | MarkKind::WaffleX | MarkKind::AreaX | MarkKind::RectX => Some(Channel::X),
        _ => None,
    }
}

/// Default dot radius in pixels.
pub const DOT_RADIUS: f64 = 4.0;

// The default mark colour — Meridian Harbour slot 1 blue, replacing the former
// Tableau10 blue `#4e79a7` (which an old comment mislabelled CSS steelblue; CSS
// steelblue is `#4682b4` — neither survives here) — is
// [`ChartInk::mark_default`], and the NULL ink is [`ChartInk::null`]. Both are
// read off the scale set a renderer is already handed, so a mark draws the mode
// the plot is in without a single `MarkRenderer` signature moving.
//
// NULL ink is a warm gray deliberately below the series chroma floor, so a NULL
// can never impersonate a scheme colour (it used to fall through to the default
// at full opacity and read as a HIGH value on light-anchored schemes). Reserved
// for genuine NULLs — every other fallthrough (no fill channel, no colour
// scale, unmapped category) keeps the default mark colour.

/// Default line stroke width.
const LINE_STROKE_WIDTH: f64 = 2.0;

/// The dash rhythm a mark wears when its query could not be narrowed to the
/// plot's frame: **6 px of ink, 4 px of gap**.
///
/// Neither number is chosen here. Both are named steps off the design system's
/// spacing ladder — `SPACE_3`, the icon-to-label gap, and `SPACE_2`, the base
/// unit — which is that ladder's whole purpose: a consumer that needs a length
/// picks a rung instead of inventing a fifth value. The rhythm is a texture and
/// not a colour, so it takes no colour token; see [`dash_polyline`] for why the
/// treatment is texture rather than hue.
const BEYOND_FRAME_DASH: f64 = meridian_design::spacing::SPACE_3 as f64;

/// The gap between dashes — see [`BEYOND_FRAME_DASH`].
const BEYOND_FRAME_GAP: f64 = meridian_design::spacing::SPACE_2 as f64;

/// The alpha a confidence band is drawn at — its fill, and its edge when that
/// edge is drawn.
///
/// One constant for both because they are one mark. The band is a WEAKER
/// statement than the fit it surrounds and has to stay weaker: it covers far
/// more of the plot, and an edge at the fit's own opacity would out-shout the
/// fit and read as a second, thicker pair of fitted lines.
///
/// Holding the edge here also keeps the band out of the measure
/// `the_unrescoped_fit_is_dashed_in_the_exported_picture` counts runs with.
/// That test asks whether the FIT is dashed and admits only pixels near full
/// mark colour; at this alpha the band composites nowhere near it, so the
/// measure still sees the fit alone. The hazard is worth naming precisely,
/// because it is not a failing test: that assertion is a lower bound on runs,
/// so an edge drawn at full opacity would be counted, the test would go on
/// PASSING, and it would quietly stop holding the thing it is named for.
const BAND_ALPHA: f32 = 0.20;

/// Cut a pixel-space polyline into the drawn runs of a dash pattern.
///
/// # Why a dash, and not desaturation or an end-cap
///
/// The job is to make a mark that could not rescope tell a reader so **in the
/// picture**, without them reading a word. Three treatments were on the table.
///
/// *Desaturation* is the one the design system argues against. `colour.md`'s
/// rules are rules about identity: colour follows the entity, never its rank,
/// and a filter that changes what is on screen must not repaint the survivors.
/// Fading a series off its assigned palette slot is exactly that repaint, and
/// it walks the mark toward `null_ink`, the one grey the system reserves for
/// "this value is NULL". The fit is not null and its colour has not changed
/// meaning. Desaturation also fails on its own terms: it is only visible beside
/// something at full chroma, and a lone fit line has no such neighbour in
/// frame.
///
/// *An end-cap or fade where the mark's true domain leaves the frame* is the
/// most literal statement — "my data continues past here" — and it is the one
/// this cannot do yet, for a reason worth writing down rather than rediscover-
/// ing. The wired signal (`NavigationFilterPass::declined`) names the AXIS
/// COLUMNS the extent could not be pushed into. It does not say which SIDE the
/// mark's data runs off, and deriving that from the batch would stand a second,
/// independent detection beside the first — two answers to one question is how
/// they drift apart. A cap also has to overcome its own ambiguity: a marker at
/// the frame edge reads about as easily as "the data stops here", which is the
/// opposite of the message.
///
/// *A dash* asks nothing of the colour channel. It invents no token, cannot
/// collide with a reserved status hue or with a second series in a grouped
/// regression, and needs no reference in frame to be read. It survives what a
/// screenshot survives — greyscale, colour-vision deficiency, and being scaled
/// down in someone's slide deck — which matters here more than usual, because
/// the whole premise of this treatment is that the picture travels and the
/// sentence beside it does not. It is also unspent: nothing else in this
/// renderer draws a dashed anything, so the vocabulary is free.
///
/// # What it does
///
/// Walks arc length across the whole polyline, so the rhythm is continuous over
/// segment joins rather than restarting at each one — a phase reset per segment
/// would bunch the dashes wherever the sampling happens to be dense.
fn dash_polyline(points: &[(f64, f64)], on: f64, off: f64) -> Vec<Line> {
    let mut out = Vec::new();
    if on <= 0.0 || off <= 0.0 {
        return out;
    }
    let period = on + off;
    let mut travelled = 0.0f64;
    for w in points.windows(2) {
        let (x0, y0) = w[0];
        let (x1, y1) = w[1];
        let len = (x1 - x0).hypot(y1 - y0);
        // NaN or a zero-length segment contributes nothing and must not enter
        // the walk; written as an inclusion so a NaN falls out rather than
        // through.
        if !(len.is_finite() && len > 0.0) {
            continue;
        }
        let mut s = 0.0f64;
        while s < len {
            let phase = (travelled + s) % period;
            // A floor on the step, so a run that rounds to nothing cannot spin
            // here. At 1e-6 px it is far below anything that reaches a pixel.
            let step = if phase < on {
                let run = (on - phase).min(len - s).max(1e-6);
                let (a, b) = (s / len, (s + run).min(len) / len);
                out.push(Line::new(
                    kurbo::Point::new(x0 + (x1 - x0) * a, y0 + (y1 - y0) * a),
                    kurbo::Point::new(x0 + (x1 - x0) * b, y0 + (y1 - y0) * b),
                ));
                run
            } else {
                (period - phase).min(len - s).max(1e-6)
            };
            s += step;
        }
        travelled += len;
    }
    out
}

/// Reserved output-column name the density lowerers emit for the per-bin
/// occupancy count. Kept distinct from any user column so a density positional
/// channel bound to a column literally named `count` can't collide with it (the
/// bin centre is aliased to the channel column name). Must match the alias in
/// brightfield-sql's `build_density_1d`/`build_density_2d`.
const DENSITY_COUNT_COL: &str = "__bf_count";

// ---------------------------------------------------------------------------
// Helpers: extract f64 values from columns regardless of source type
// ---------------------------------------------------------------------------

pub(crate) fn column_as_f64(batch: &RecordBatch, col_name: &str) -> Option<Vec<Option<f64>>> {
    let idx = batch.schema().index_of(col_name).ok()?;
    array_as_f64(batch.column(idx).as_ref())
}

/// Whether a mark can build a colour ramp from this column: the renderer reads
/// it as numbers, so a text or boolean column is `false` and feeds no ramp.
#[must_use]
pub fn feeds_colour_ramp(batch: &RecordBatch, col_name: &str) -> bool {
    column_as_f64(batch, col_name).is_some()
}

/// [`column_as_f64`] over an array already in hand.
pub(crate) fn array_as_f64(col: &dyn Array) -> Option<Vec<Option<f64>>> {
    use arrow::array::{
        Float32Array, Int16Array, Int32Array, Int8Array, UInt16Array, UInt32Array, UInt64Array,
        UInt8Array,
    };

    macro_rules! cast_numeric {
        ($arr_ty:ty) => {{
            let arr = col.as_any().downcast_ref::<$arr_ty>()?;
            Some(
                (0..arr.len())
                    .map(|i| {
                        if arr.is_null(i) {
                            None
                        } else {
                            Some(arr.value(i) as f64)
                        }
                    })
                    .collect(),
            )
        }};
    }

    match col.data_type() {
        DataType::Float64 => cast_numeric!(Float64Array),
        DataType::Float32 => cast_numeric!(Float32Array),
        DataType::Decimal128(..) => crate::scale::decimal_column_as_f64(col),
        DataType::Int64 => cast_numeric!(arrow::array::Int64Array),
        DataType::Int32 => cast_numeric!(Int32Array),
        DataType::Int16 => cast_numeric!(Int16Array),
        DataType::Int8 => cast_numeric!(Int8Array),
        DataType::UInt64 => cast_numeric!(UInt64Array),
        DataType::UInt32 => cast_numeric!(UInt32Array),
        DataType::UInt16 => cast_numeric!(UInt16Array),
        DataType::UInt8 => cast_numeric!(UInt8Array),
        DataType::Date32 => {
            let arr = col.as_any().downcast_ref::<arrow::array::Date32Array>()?;
            Some(
                (0..arr.len())
                    .map(|i| {
                        if arr.is_null(i) {
                            None
                        } else {
                            crate::scale::date32_to_micros(arr.value(i)).map(|us| us as f64)
                        }
                    })
                    .collect(),
            )
        }
        DataType::Timestamp(TimeUnit::Microsecond, _) => cast_numeric!(TimestampMicrosecondArray),
        _ => None,
    }
}

/// One column's values as the strings a band scale, a colour scale or a text
/// mark reads them by.
///
/// **`Date32` answers here as well as `Utf8`**, in the ISO spelling
/// `Scale::Band` collects its categories in. A `DATE` reaches this crate as
/// `Date32` and every band a mark draws is keyed by string, so without this arm
/// a date column bound to a band axis returned `None` here, the band scale was
/// never built, and the mark returned before laying down a single fill — a
/// plot with axes, gridlines and **no bars**, at exit 0. That is the failure
/// `tests/bar_orientation.rs` was written for, arriving by a different door.
fn column_as_string(batch: &RecordBatch, col_name: &str) -> Option<Vec<Option<String>>> {
    let idx = batch.schema().index_of(col_name).ok()?;
    let col = batch.column(idx);
    if let DataType::Date32 = col.data_type() {
        let arr = col.as_any().downcast_ref::<arrow::array::Date32Array>()?;
        return Some(
            (0..arr.len())
                .map(|i| {
                    if arr.is_null(i) {
                        None
                    } else {
                        arr.value_as_date(i).map(|d| d.to_string())
                    }
                })
                .collect(),
        );
    }
    if let DataType::Boolean = col.data_type() {
        let arr = col.as_any().downcast_ref::<arrow::array::BooleanArray>()?;
        return Some(
            (0..arr.len())
                .map(|i| (!arr.is_null(i)).then(|| arr.value(i).to_string()))
                .collect(),
        );
    }
    if !matches!(col.data_type(), DataType::Utf8) {
        return None;
    }
    let arr = col.as_any().downcast_ref::<StringArray>().unwrap();
    Some(
        (0..arr.len())
            .map(|i| {
                if arr.is_null(i) {
                    None
                } else {
                    Some(arr.value(i).to_string())
                }
            })
            .collect(),
    )
}

/// The strings a positional channel finds its band by.
///
/// On a band scale, [`column_as_labels`]: a band over a number column names
/// its categories as that function writes the numbers, so a bar, a cell, a
/// line or a text over the same column finds its band by the same spelling.
/// A number whose own spelling names no band is found by its value instead
/// (`band_categories_by_value`): two layers at different number types, an
/// `INTEGER` 3 and a `DECIMAL` 3.0, share the one band scale inference made
/// for the value. On any other scale, the column's own strings, which only a
/// band reads; a number column is not written out for a scale that places it
/// by value.
fn position_keys(
    batch: &RecordBatch,
    col_name: &str,
    scale: &Scale,
) -> Option<Vec<Option<String>>> {
    let Scale::Band { categories, .. } = scale else {
        return column_as_string(batch, col_name);
    };
    if let Some(strings) = column_as_string(batch, col_name) {
        return Some(strings);
    }
    let labels = column_as_labels(batch, col_name)?;
    let Some(values) = column_as_f64(batch, col_name) else {
        return Some(labels);
    };
    let named: std::collections::HashSet<&str> = categories.iter().map(String::as_str).collect();
    let mut by_value: Option<std::collections::HashMap<u64, &String>> = None;
    Some(
        labels
            .into_iter()
            .zip(values)
            .map(|(label, value)| {
                let label = label?;
                if named.contains(label.as_str()) {
                    return Some(label);
                }
                let by_value = by_value.get_or_insert_with(|| band_categories_by_value(categories));
                by_value.get(&value_key(value?)).map(|c| (*c).clone())
            })
            .collect(),
    )
}

/// How many of `batch`'s rows have a place on the `x` and `y` the mark binds
/// columns to, as [`resolve_position`] places them: a value on a continuous
/// scale, a band its key names on a band scale. `crate::scene::why_drew_nothing`
/// asks it of a blank line, to tell rows that never placed from series too
/// short to join (`a_line_that_drew_nothing_says_whether_it_placed_any_row`).
pub(crate) fn rows_placed(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> usize {
    let axes: Vec<_> = [Channel::X, Channel::Y]
        .into_iter()
        .filter_map(|ch| {
            let col = channel_map.get(ch)?;
            let scale = scales.get(ch)?;
            Some((
                scale,
                column_as_f64(batch, col),
                position_keys(batch, col, scale),
            ))
        })
        .collect();
    (0..batch.num_rows())
        .filter(|&i| {
            axes.iter().all(|(scale, nums, keys)| {
                resolve_position(
                    scale,
                    nums.as_ref().and_then(|v| v[i]),
                    keys.as_ref().and_then(|v| v[i].as_deref()),
                )
                .is_some_and(f64::is_finite)
            })
        })
        .count()
}

/// A band's categories keyed by the number each reads as, for the ones that
/// read as a number.
fn band_categories_by_value(categories: &[String]) -> std::collections::HashMap<u64, &String> {
    categories
        .iter()
        .filter_map(|c| Some((value_key(c.parse::<f64>().ok()?), c)))
        .collect()
}

/// A number as a map key: its bits, with a negative zero read as zero.
fn value_key(value: f64) -> u64 {
    if value == 0.0 {
        0.0_f64.to_bits()
    } else {
        value.to_bits()
    }
}

/// Resolve the pixel position for a value given a channel's scale.
fn resolve_position(scale: &Scale, value_f64: Option<f64>, value_str: Option<&str>) -> Option<f64> {
    match scale {
        Scale::Linear { .. }
        | Scale::Log { .. }
        | Scale::Symlog { .. }
        | Scale::Pow { .. }
        | Scale::Time { .. } => value_f64.map(|v| scale.map_f64(v)),
        Scale::Band { .. } => value_str.and_then(|s| scale.map_category(s)),
        // Colour ramps (categorical, sequential, diverging or stepped) don't position on an axis.
        Scale::Colour { .. }
        | Scale::Sequential { .. }
        | Scale::Diverging { .. }
        | Scale::Quantized { .. }
        | Scale::LogSequential { .. }
        | Scale::Ramp(_)
        | Scale::Quantile { .. }
        | Scale::Sqrt { .. }
        | Scale::Symbol { .. } => None,
    }
}

/// Category-to-colour lookup prepared once per batch.
///
/// Small palettes or small batches scan [`Scale::map_colour`] directly without
/// allocating; larger categorical scales build a hash table once so per-row
/// lookups stay O(1).
enum ColourLookup<'a> {
    Scale(&'a Scale),
    Map(std::collections::HashMap<&'a str, Color>),
}

impl<'a> ColourLookup<'a> {
    fn of(scale: &'a Scale, num_rows: usize) -> Option<Self> {
        let Scale::Colour {
            categories,
            palette,
        } = scale
        else {
            return None;
        };
        if palette.is_empty() {
            return None;
        }
        if categories.len() <= 8 || num_rows <= 16 {
            Some(Self::Scale(scale))
        } else {
            let map = scale
                .colour_lookup()?
                .into_iter()
                .map(|(cat, rgba)| (cat, Color::new(rgba)))
                .collect();
            Some(Self::Map(map))
        }
    }

    fn get(&self, category: &str) -> Option<Color> {
        match self {
            Self::Scale(scale) => scale.map_colour(category).map(Color::new),
            Self::Map(map) => map.get(category).copied(),
        }
    }
}

/// A batch column downcast once for per-row categorical colour lookup.
///
/// Matches [`column_as_string`]'s supported column types (`Utf8`, `Boolean`,
/// `Date32`) without materialising a `Vec<Option<String>>` for the batch.
enum CategoryColumn<'a> {
    Utf8 {
        array: &'a StringArray,
        lookup: ColourLookup<'a>,
    },
    Boolean {
        array: &'a arrow::array::BooleanArray,
        when_true: Option<Color>,
        when_false: Option<Color>,
    },
    Date32 {
        array: &'a arrow::array::Date32Array,
        lookup: ColourLookup<'a>,
    },
}

impl<'a> CategoryColumn<'a> {
    fn of(scale: &'a Scale, col: &'a dyn Array) -> Option<Self> {
        match col.data_type() {
            DataType::Utf8 => {
                let array = col.as_any().downcast_ref::<StringArray>()?;
                let lookup = ColourLookup::of(scale, array.len())?;
                Some(Self::Utf8 { array, lookup })
            }
            DataType::Boolean => {
                let array = col.as_any().downcast_ref::<arrow::array::BooleanArray>()?;
                if !matches!(scale, Scale::Colour { .. }) {
                    return None;
                }
                Some(Self::Boolean {
                    array,
                    when_true: scale.map_colour("true").map(Color::new),
                    when_false: scale.map_colour("false").map(Color::new),
                })
            }
            DataType::Date32 => {
                let array = col.as_any().downcast_ref::<arrow::array::Date32Array>()?;
                let lookup = ColourLookup::of(scale, array.len())?;
                Some(Self::Date32 { array, lookup })
            }
            _ => None,
        }
    }

    /// Resolve the colour for a valid (non-null, in-bounds) `row`.
    fn colour(&self, row: usize) -> Option<Color> {
        match self {
            Self::Utf8 { array, lookup } => lookup.get(array.value(row)),
            Self::Boolean {
                array,
                when_true,
                when_false,
            } => {
                if array.value(row) {
                    *when_true
                } else {
                    *when_false
                }
            }
            Self::Date32 { array, lookup } => array
                .value_as_date(row)
                .and_then(|d| lookup.get(&d.to_string())),
        }
    }
}

/// Resolved `fill` colour source for one batch, built once before a mark's row
/// loop.
///
/// A `fill` bound to a colour CONSTANT (`fill: steelblue`, `fill: '#ccc'`) is
/// that colour for every row, and is checked first because it is not a column
/// and there is nothing per-row to look up. A bound fill whose value is
/// genuinely NULL at this row renders [`ChartInk::null`] rather than
/// [`ChartInk::mark_default`], which would impersonate a data value; the other
/// fallthroughs (no fill channel, no colour scale, unmapped category) keep the
/// default mark colour.
enum FillColour<'a> {
    Constant(Color),
    Column {
        column: &'a dyn Array,
        categories: Option<CategoryColumn<'a>>,
        null: Color,
        default: Color,
    },
}

impl<'a> FillColour<'a> {
    fn of(scales: &'a ScaleSet, channel_map: &ChannelMap, batch: &'a RecordBatch) -> Self {
        let ink = scales.ink();
        if let Some(constant) = channel_map.colour_in(Channel::Fill, ink) {
            return Self::Constant(constant);
        }
        let Some(fill_col) = channel_map.get(Channel::Fill) else {
            return Self::Constant(ink.mark_default);
        };
        let Ok(idx) = batch.schema().index_of(fill_col) else {
            return Self::Constant(ink.mark_default);
        };
        let column = batch.column(idx).as_ref();
        let categories = scales
            .get(Channel::Fill)
            .and_then(|scale| CategoryColumn::of(scale, column));
        Self::Column {
            column,
            categories,
            null: ink.null,
            default: ink.mark_default,
        }
    }

    fn resolve(&self, row: usize) -> Color {
        match self {
            Self::Constant(colour) => *colour,
            Self::Column {
                column,
                categories,
                null,
                default,
            } => {
                if row >= column.len() {
                    return *default;
                }
                if column.is_null(row) {
                    return *null;
                }
                categories
                    .as_ref()
                    .and_then(|cats| cats.colour(row))
                    .unwrap_or(*default)
            }
        }
    }
}

/// The constant ink a mark's spec named, if it named one — `stroke` first, then
/// `fill`, then [`ChartInk::mark_default`].
///
/// This is the *whole* colour story for the marks that draw one shape in one
/// colour and have no per-row colour path at all: line, rule and contour. Each of those hard-coded [`ChartInk::mark_default`] before, which is
/// correct only for a spec that names no colour — and silently wrong for one
/// that does.
///
/// `stroke` outranks `fill` because these marks are drawn with a stroke; a spec
/// that sets both is naming the outline with the more specific channel.
/// Column-bound colour channels are deliberately NOT consulted here: mapping a
/// column to a stroke is a per-row question, these renderers emit one path, and
/// answering it from row 0 would be a guess wearing the clothes of a scale.
fn constant_ink(channel_map: &ChannelMap, ink: ChartInk) -> Color {
    channel_map
        .colour_in(Channel::Stroke, ink)
        .or_else(|| {
            // `fill: none` asks for no fill, and not for a line of no colour.
            let fill = channel_map.colour_in(Channel::Fill, ink);
            fill.filter(|colour| colour.components[3] > 0.0)
        })
        .unwrap_or(ink.mark_default)
}

/// Apply a highlight's deemphasis to a resolved colour.
///
/// If highlight is active and the predicate returns `false` for this row
/// (non-matching), the `otherwise` override is applied: `fill` replaces the RGB,
/// `opacity`/`fill_opacity` scale the alpha, and — when the style carries NO
/// deemphasis field at all — the Mosaic default (alpha × 0.2) is used. A
/// matching row (predicate `true`) and the no-highlight case are returned
/// unchanged.
fn apply_highlight(colour: Color, row: usize, highlight: Option<&HighlightState>) -> Color {
    match highlight {
        Some(hs) if !(hs.predicate)(row) => deemphasise(colour, &hs.otherwise),
        _ => colour,
    }
}

/// Resolve the deemphasised colour for a non-matching row per an `otherwise`
/// style: `fill` replaces RGB; `opacity` and `fill_opacity` multiply the alpha;
/// with no field set, the Mosaic default alpha × 0.2 applies.
fn deemphasise(colour: Color, style: &HighlightStyle) -> Color {
    let [r, g, b, a] = colour.components;
    // fill replaces the RGB, keeping the resolved alpha as the starting point.
    let (r, g, b) = match style.fill {
        Some(f) => {
            let [fr, fg, fb, _] = f.components;
            (fr, fg, fb)
        }
        None => (r, g, b),
    };
    // opacity / fillOpacity scale the alpha (SVG semantics); if the author gave
    // no deemphasis field at all, fall back to the Mosaic default multiplier.
    let mut alpha = a;
    let mut any = false;
    if let Some(op) = style.opacity {
        alpha *= op as f32;
        any = true;
    }
    if let Some(fo) = style.fill_opacity {
        alpha *= fo as f32;
        any = true;
    }
    if style.fill.is_some() {
        any = true;
    }
    if !any {
        alpha *= DEFAULT_DIMMED_ALPHA;
    }
    Color::new([r, g, b, alpha])
}

/// Multiply a colour's alpha channel by `factor` (clamped to `[0, 1]`).
pub(crate) fn scale_alpha(colour: Color, factor: f32) -> Color {
    let [r, g, b, a] = colour.components;
    Color::new([r, g, b, a * factor.clamp(0.0, 1.0)])
}

/// The values `raw` is clear and solid at: 0 to 1 when its values lie there, as
/// Observable Plot reads them literally, and otherwise 0 (or a negative least
/// value) to its largest. `None` when it holds no number.
fn opacity_range(raw: &[Option<f64>]) -> Option<(f64, f64)> {
    let (min, max) = raw.iter().flatten().filter(|v| v.is_finite()).fold(
        None,
        |held: Option<(f64, f64)>, &v| {
            let (min, max) = held.unwrap_or((v, v));
            Some((min.min(v), max.max(v)))
        },
    )?;
    Some(if min >= 0.0 && max <= 1.0 {
        (0.0, 1.0)
    } else {
        (min.min(0.0), max)
    })
}

/// The two values a column of opacities is clear and solid at on a plot whose
/// opacity scale is `scale` and writes no `opacityDomain`, read from `raw`, the
/// column's values: [`opacity_range`], and for a scale that runs along the
/// logarithm the smallest value above zero and the largest, as a colour scale
/// on the logarithm reads its ends. With no value above zero there is no
/// logarithm to run along, and the ends are [`opacity_range`]'s.
fn opacity_ends(scale: &crate::opacity::OpacityScale, raw: &[Option<f64>]) -> Option<(f64, f64)> {
    if scale.is_log() {
        let positive = raw
            .iter()
            .flatten()
            .filter(|v| v.is_finite() && **v > 0.0)
            .fold(None, |held: Option<(f64, f64)>, &v| {
                let (min, max) = held.unwrap_or((v, v));
                Some((min.min(v), max.max(v)))
            });
        if positive.is_some() {
            return positive;
        }
    }
    opacity_range(raw)
}

/// `channel_map` with the range of each opacity column over `batch` held, for a
/// layer whose rows are drawn a panel at a time or narrowed by a mark filter.
/// Preserves any range already held on `channel_map` (such as a faceted plot's
/// full-batch range when filtering a single panel).
pub(crate) fn hold_opacity_ranges(channel_map: &ChannelMap, batch: &RecordBatch) -> ChannelMap {
    let range = |column: Option<&str>| {
        opacity_ends(channel_map.opacity_scale(), &column_as_f64(batch, column?)?)
    };
    let option = |option: &Option<NumberOrColumn>| range(option.as_ref()?.column());
    let style = channel_map.style();
    let held = channel_map.opacity_ranges();
    let ranges = OpacityRanges {
        all: held.all.or_else(|| range(channel_map.opacity_column())),
        fill: held.fill.or_else(|| option(&style.fill_opacity)),
        stroke: held.stroke.or_else(|| option(&style.stroke_opacity)),
    };
    let mut held = channel_map.clone();
    held.set_opacity_ranges(ranges);
    held.specialist_mut().hold_length(batch);
    held
}

/// The column a legend over the opacity of `channel_map`'s mark reads, with the
/// range the map holds for it: the mark's `opacity:` column, or failing one its
/// `fillOpacity:` column, or failing that its `strokeOpacity:` column. The
/// three are drawn through the plot's one opacity scale.
#[must_use]
pub fn opacity_legend_column(channel_map: &ChannelMap) -> Option<(&str, Option<(f64, f64)>)> {
    let style = channel_map.style();
    let held = channel_map.opacity_ranges();
    let fill = style.fill_opacity.as_ref().and_then(NumberOrColumn::column);
    let stroke = style
        .stroke_opacity
        .as_ref()
        .and_then(NumberOrColumn::column);
    None.or_else(|| Some((channel_map.opacity_column()?, held.all)))
        .or_else(|| Some((fill?, held.fill)))
        .or_else(|| Some((stroke?, held.stroke)))
}

/// The two values the opacity column of `channel_map`
/// ([`opacity_legend_column`]) is clear and solid at over `batch`, as a mark
/// drawn from them reads it: the range the map holds, or the one its rows
/// give. `None` for a mark with no opacity column, or one that holds no
/// number. What a legend over the plot's opacity shows.
#[must_use]
pub fn opacity_extent(channel_map: &ChannelMap, batch: &RecordBatch) -> Option<(f64, f64)> {
    let (column, held) = opacity_legend_column(channel_map)?;
    held.or_else(|| {
        column_as_f64(batch, column).and_then(|raw| opacity_ends(channel_map.opacity_scale(), &raw))
    })
}

/// How solid each row of `batch` is drawn by the opacity column of
/// `channel_map` ([`opacity_legend_column`]), 0 to 1: the factor a renderer
/// multiplies a row's alpha by. A row with no number has `None` and is drawn
/// clear. `None` for a mark with no opacity column, or one that does not read
/// as numbers.
#[must_use]
pub fn opacity_alphas(channel_map: &ChannelMap, batch: &RecordBatch) -> Option<Vec<Option<f32>>> {
    let (column, held) = opacity_legend_column(channel_map)?;
    match MarkOpacity::of_column(column, held, channel_map.opacity_scale(), batch) {
        MarkOpacity::Column(alphas) => Some(alphas),
        MarkOpacity::None | MarkOpacity::Constant(_) => None,
    }
}

/// The different values `column` holds over `batch`, as text. Text, and true
/// or false written as `true` and `false`, is in the order a colour scale
/// lists its categories ([`crate::scale::order_categories`]), dates are oldest
/// first, and numbers are lowest first, each written as a `symbolDomain` entry
/// of that value is (`4` for a whole number, `4.5` otherwise). `None` when the
/// batch has no such column, or the column is of another kind.
///
/// A column of text is read in place, so a name is copied once however many
/// rows hold it.
#[must_use]
pub fn distinct_categories(batch: &RecordBatch, column: &str) -> Option<Vec<String>> {
    use std::collections::BTreeSet;
    let col = batch.column(batch.schema().index_of(column).ok()?);
    match col.data_type() {
        DataType::Utf8 => {
            let text = col.as_any().downcast_ref::<StringArray>()?;
            let distinct: BTreeSet<&str> = text.iter().flatten().collect();
            let mut names: Vec<String> = distinct.into_iter().map(str::to_string).collect();
            crate::scale::order_categories(&mut names);
            Some(names)
        }
        DataType::Boolean => {
            let flags = col.as_any().downcast_ref::<arrow::array::BooleanArray>()?;
            let distinct: BTreeSet<bool> = flags.iter().flatten().collect();
            let mut names: Vec<String> = distinct.into_iter().map(|b| b.to_string()).collect();
            crate::scale::order_categories(&mut names);
            Some(names)
        }
        DataType::Date32 => {
            let days = col.as_any().downcast_ref::<arrow::array::Date32Array>()?;
            let distinct: BTreeSet<i32> = days.iter().flatten().collect();
            Some(crate::scale::sorted_day_categories(distinct))
        }
        _ => {
            // Adding zero folds a negative zero into zero.
            let mut values: Vec<f64> = array_as_f64(col.as_ref())?
                .into_iter()
                .flatten()
                .filter(|v| v.is_finite())
                .map(|v| v + 0.0)
                .collect();
            values.sort_by(f64::total_cmp);
            values.dedup();
            Some(values.into_iter().map(|v| v.to_string()).collect())
        }
    }
}

/// Outcome of applying a mark's own `filter:` column to a batch before drawing.
pub(crate) enum MarkFilterRows<'a> {
    /// No `filter:` option (or every row passed); draw `batch` as-is.
    Unfiltered,
    /// The `filter:` column is absent from `batch`; draw nothing.
    MissingColumn(&'a str),
    /// Subset of rows where the `filter:` column is truthy, paired with each
    /// kept row's original index in `batch`.
    Filtered {
        batch: RecordBatch,
        rows: Vec<usize>,
    },
}

/// Per-row Observable Plot truthiness of `column` in `batch`, or `None` when
/// `batch` has no column by that name.
///
/// Matches JavaScript `Boolean(v)` semantics used by Observable Plot's `filter`
/// channel: `null`, `false`, `0`, `-0.0`, `NaN`, and `""` are falsy; all other
/// non-null values are truthy.
pub(crate) fn row_filter_mask(batch: &RecordBatch, column: &str) -> Option<Vec<bool>> {
    let idx = batch.schema().index_of(column).ok()?;
    Some(array_truthiness(batch.column(idx).as_ref()))
}

fn array_truthiness(col: &dyn Array) -> Vec<bool> {
    use arrow::array::{
        BooleanArray, Decimal128Array, Decimal256Array, Float32Array, Int16Array, Int32Array,
        Int64Array, Int8Array, LargeStringArray, StringViewArray, UInt16Array, UInt32Array,
        UInt64Array, UInt8Array,
    };

    let len = col.len();
    macro_rules! truthy {
        ($ty:ty, $pred:expr) => {{
            if let Some(arr) = col.as_any().downcast_ref::<$ty>() {
                return (0..len)
                    .map(|i| !arr.is_null(i) && ($pred)(arr.value(i)))
                    .collect();
            }
        }};
    }
    match col.data_type() {
        DataType::Null => vec![false; len],
        DataType::Boolean => {
            truthy!(BooleanArray, |v: bool| v);
            vec![false; len]
        }
        DataType::Int8 => {
            truthy!(Int8Array, |v: i8| v != 0);
            vec![false; len]
        }
        DataType::Int16 => {
            truthy!(Int16Array, |v: i16| v != 0);
            vec![false; len]
        }
        DataType::Int32 => {
            truthy!(Int32Array, |v: i32| v != 0);
            vec![false; len]
        }
        DataType::Int64 => {
            truthy!(Int64Array, |v: i64| v != 0);
            vec![false; len]
        }
        DataType::UInt8 => {
            truthy!(UInt8Array, |v: u8| v != 0);
            vec![false; len]
        }
        DataType::UInt16 => {
            truthy!(UInt16Array, |v: u16| v != 0);
            vec![false; len]
        }
        DataType::UInt32 => {
            truthy!(UInt32Array, |v: u32| v != 0);
            vec![false; len]
        }
        DataType::UInt64 => {
            truthy!(UInt64Array, |v: u64| v != 0);
            vec![false; len]
        }
        DataType::Float16 => {
            if let Ok(casted) = arrow::compute::cast(col, &DataType::Float64) {
                array_truthiness(casted.as_ref())
            } else {
                (0..len).map(|i| !col.is_null(i)).collect()
            }
        }
        DataType::Float32 => {
            truthy!(Float32Array, |v: f32| v != 0.0 && !v.is_nan());
            vec![false; len]
        }
        DataType::Float64 => {
            truthy!(Float64Array, |v: f64| v != 0.0 && !v.is_nan());
            vec![false; len]
        }
        DataType::Decimal128(_, _) => {
            truthy!(Decimal128Array, |v: i128| v != 0);
            vec![false; len]
        }
        DataType::Decimal256(_, _) => {
            truthy!(Decimal256Array, |v: arrow::datatypes::i256| {
                v != arrow::datatypes::i256::ZERO
            });
            vec![false; len]
        }
        DataType::Utf8 => {
            truthy!(StringArray, |v: &str| !v.is_empty());
            vec![false; len]
        }
        DataType::LargeUtf8 => {
            truthy!(LargeStringArray, |v: &str| !v.is_empty());
            vec![false; len]
        }
        DataType::Utf8View => {
            truthy!(StringViewArray, |v: &str| !v.is_empty());
            vec![false; len]
        }
        DataType::Dictionary(_, value_type) => {
            if let Ok(casted) = arrow::compute::cast(col, value_type) {
                array_truthiness(casted.as_ref())
            } else {
                (0..len).map(|i| !col.is_null(i)).collect()
            }
        }
        _ => (0..len).map(|i| !col.is_null(i)).collect(),
    }
}

/// Whether the `sort` of a mark that draws its rows apart names a column of
/// `batch`, or a channel drawn from one. True for a mark with no such `sort`.
#[must_use]
pub fn sort_reads_a_column(batch: &RecordBatch, channel_map: &ChannelMap) -> bool {
    use brightfield_spec::layout::SortSpec;
    !channel_map.orders_rows().0
        || matches!(channel_map.style().sort, Some(SortSpec::None))
        || stack::RowSortKeys::of(batch, channel_map).is_some()
}

/// Whether `batch` has at least one row that passes `channel_map`'s own
/// `filter:` option (using the same predicate `render_entry` draws with).
/// Returns `false` for an empty batch, a missing filter column, or a filter
/// that evaluates falsy on every row.
#[must_use]
pub fn mark_draws_any_row(batch: &RecordBatch, channel_map: &ChannelMap) -> bool {
    if batch.num_rows() == 0 {
        return false;
    }
    match filter_rows_for_mark(batch, channel_map) {
        MarkFilterRows::Unfiltered => true,
        MarkFilterRows::MissingColumn(_) => false,
        MarkFilterRows::Filtered { rows, .. } => !rows.is_empty(),
    }
}

/// Filter `batch` to the rows passing `channel_map`'s own `filter:` column, put
/// them in the order its `sort` and `reverse` ask for where the mark draws its
/// rows apart ([`ChannelMap::orders_rows`]), and then apply mark-level `select:`
/// (`first`, `last`, `minX`, `maxX`, `minY`, `maxY`) per series/facet group,
/// keeping the original row indices for highlight remapping and element picking.
pub(crate) fn filter_rows_for_mark<'a>(
    batch: &'a RecordBatch,
    channel_map: &'a ChannelMap,
) -> MarkFilterRows<'a> {
    let base_rows: Option<Vec<usize>> = match channel_map.filter_column() {
        Some(col) => {
            let Some(mask) = row_filter_mask(batch, col) else {
                return MarkFilterRows::MissingColumn(col);
            };
            let rows: Vec<usize> = mask
                .iter()
                .enumerate()
                .filter_map(|(i, &keep)| keep.then_some(i))
                .collect();
            Some(rows)
        }
        None => None,
    };
    let select = channel_map.row_select();
    let (sorts, reverses) = channel_map.orders_rows();
    if base_rows.is_none() && select.is_none() && !sorts && !reverses {
        return MarkFilterRows::Unfiltered;
    }
    // Filtered, then sorted, then reversed, then picked from, as in Observable Plot.
    let mut rows = base_rows.unwrap_or_else(|| (0..batch.num_rows()).collect());
    if let Some(keys) = sorts
        .then(|| stack::RowSortKeys::of(batch, channel_map))
        .flatten()
    {
        rows.sort_by(|&a, &b| keys.cmp_rows(a, b));
    }
    if reverses {
        rows.reverse();
    }
    if let Some(select) = select {
        rows = select_row_indices(batch, channel_map, &rows, select);
    }
    if rows.iter().copied().eq(0..batch.num_rows()) {
        return MarkFilterRows::Unfiltered;
    }
    if rows.is_empty() {
        return MarkFilterRows::Filtered {
            batch: RecordBatch::new_empty(batch.schema()),
            rows,
        };
    }
    let indices = UInt32Array::from_iter_values(rows.iter().map(|&i| i as u32));
    match take_record_batch(batch, &indices) {
        Ok(filtered) => MarkFilterRows::Filtered {
            batch: filtered,
            rows,
        },
        Err(_) => match channel_map.filter_column() {
            Some(col) => MarkFilterRows::MissingColumn(col),
            None => MarkFilterRows::Unfiltered,
        },
    }
}

/// Apply `select` over `candidates`, keeping one row per `(facet, series)`
/// group in the order `candidates` has them.
pub(crate) fn select_row_indices(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    candidates: &[usize],
    select: brightfield_spec::layout::RowSelect,
) -> Vec<usize> {
    use brightfield_spec::layout::RowSelect;
    use std::collections::BTreeMap;

    if candidates.is_empty() {
        return Vec::new();
    }
    let facets = channel_map.facets();
    let series_col = series::series_column(channel_map, Channel::Fill)
        .or_else(|| series::series_column(channel_map, Channel::Stroke));
    let mut group_cols: Vec<Option<Vec<Option<String>>>> = Vec::new();
    for col in facets.columns() {
        group_cols.push(column_as_labels(batch, col));
    }
    if let Some(col) = series_col {
        if !facets.columns().contains(&col) {
            group_cols.push(column_as_labels(batch, col));
        }
    }
    // An axis mark draws its ticks one apart from another, and a line or an area
    // orders its points itself, so the order `sort` and `reverse` put their rows in
    // shows here only in which of them is first or last.
    let mut ordered = candidates.to_vec();
    let axis = channel_map.axis_mark().is_some();
    let (sorts, reverses) = channel_map.orders_points();
    if let Some(keys) = (axis || sorts)
        .then(|| stack::RowSortKeys::of(batch, channel_map))
        .flatten()
    {
        ordered.sort_by(|&a, &b| keys.cmp_rows(a, b));
    }
    if reverses || (axis && channel_map.style().reverse) {
        ordered.reverse();
    }
    let mut groups: BTreeMap<Vec<Option<String>>, Vec<usize>> = BTreeMap::new();
    for row in ordered {
        let key: Vec<Option<String>> = group_cols
            .iter()
            .map(|col| col.as_ref().and_then(|vals| vals[row].clone()))
            .collect();
        groups.entry(key).or_default().push(row);
    }

    let order_col = match select {
        RowSelect::First | RowSelect::Last => None,
        RowSelect::MinX | RowSelect::MaxX => channel_map
            .get(Channel::X)
            .or_else(|| channel_map.get(Channel::X1)),
        RowSelect::MinY | RowSelect::MaxY => channel_map
            .get(Channel::Y)
            .or_else(|| channel_map.get(Channel::Y1)),
    };
    let nums = order_col.and_then(|col| column_as_f64(batch, col));
    let labels = order_col
        .filter(|_| nums.is_none())
        .and_then(|col| column_as_labels(batch, col));
    let want_max = matches!(select, RowSelect::MaxX | RowSelect::MaxY);

    let mut chosen = std::collections::HashSet::with_capacity(groups.len());
    for rows in groups.into_values() {
        let picked = match select {
            RowSelect::First => rows.first().copied(),
            RowSelect::Last => rows.last().copied(),
            RowSelect::MinX | RowSelect::MaxX | RowSelect::MinY | RowSelect::MaxY => {
                if let Some(ref vals) = nums {
                    let mut best: Option<(usize, f64)> = None;
                    for &row in &rows {
                        let Some(v) = vals[row].filter(|v| v.is_finite()) else {
                            continue;
                        };
                        let better = match best {
                            None => true,
                            Some((_, cur)) => {
                                if want_max {
                                    v > cur
                                } else {
                                    v < cur
                                }
                            }
                        };
                        if better {
                            best = Some((row, v));
                        }
                    }
                    best.map(|(row, _)| row)
                } else if let Some(ref vals) = labels {
                    let mut best: Option<(usize, &str)> = None;
                    for &row in &rows {
                        let Some(v) = vals[row].as_deref() else {
                            continue;
                        };
                        let better = match best {
                            None => true,
                            Some((_, cur)) => {
                                if want_max {
                                    v > cur
                                } else {
                                    v < cur
                                }
                            }
                        };
                        if better {
                            best = Some((row, v));
                        }
                    }
                    best.map(|(row, _)| row)
                } else {
                    None
                }
            }
        };
        if let Some(row) = picked {
            chosen.insert(row);
        }
    }
    candidates
        .iter()
        .copied()
        .filter(|row| chosen.contains(row))
        .collect()
}

/// Resolved mark-level `opacity` option: absent, constant in `[0, 1]`, or a
/// per-row numeric data column mapped to `[0, 1]`.
pub(crate) enum MarkOpacity {
    None,
    Constant(f32),
    Column(Vec<Option<f32>>),
}

impl MarkOpacity {
    pub(crate) fn of(channel_map: &ChannelMap, batch: &RecordBatch) -> Self {
        if let Some(op) = channel_map.opacity() {
            return Self::Constant(op.clamp(0.0, 1.0) as f32);
        }
        channel_map.opacity_column().map_or(Self::None, |col| {
            Self::of_column(
                col,
                channel_map.opacity_ranges().all,
                channel_map.opacity_scale(),
                batch,
            )
        })
    }

    /// [`Self::of`] for `fillOpacity:` or `strokeOpacity:`. `range` is the one
    /// its column is held to, if it is held to one, and `scale` the plot's
    /// opacity scale, which the three options share.
    pub(crate) fn of_option(
        option: Option<&NumberOrColumn>,
        range: Option<(f64, f64)>,
        scale: &crate::opacity::OpacityScale,
        batch: &RecordBatch,
    ) -> Self {
        match option {
            None => Self::None,
            Some(NumberOrColumn::Number(op)) => Self::Constant(op.clamp(0.0, 1.0) as f32),
            Some(NumberOrColumn::Column(col)) => Self::of_column(col, range, scale, batch),
        }
    }

    fn of_column(
        col: &str,
        range: Option<(f64, f64)>,
        written: &crate::opacity::OpacityScale,
        batch: &RecordBatch,
    ) -> Self {
        let Some(raw) = column_as_f64(batch, col) else {
            return Self::None;
        };
        let Some((lo, hi)) = range.or_else(|| opacity_ends(written, &raw)) else {
            return Self::Column(vec![None; raw.len()]);
        };
        // A plot that writes opacities or a form of its own for the scale is
        // read through that scale, which its legend is drawn from too.
        if !written.is_plain() {
            let scale = written.over((lo, hi), [0.0, 0.0, 0.0, 1.0]);
            return Self::Column(
                raw.into_iter()
                    .map(|v| {
                        v.filter(|x| x.is_finite())
                            .map(|x| scale.map_continuous(x)[3])
                    })
                    .collect(),
            );
        }
        let span = hi - lo;
        Self::Column(
            raw.into_iter()
                .map(|v| {
                    v.filter(|x| x.is_finite()).map(|x| {
                        if span.abs() < f64::EPSILON {
                            1.0_f32
                        } else {
                            ((x - lo) / span).clamp(0.0, 1.0) as f32
                        }
                    })
                })
                .collect(),
        )
    }

    pub(crate) fn apply(&self, colour: Color, row: usize) -> Color {
        match self {
            Self::None => colour,
            Self::Constant(op) => scale_alpha(colour, *op),
            Self::Column(vals) => {
                let op = vals.get(row).copied().flatten().unwrap_or(0.0);
                scale_alpha(colour, op)
            }
        }
    }
}

/// Resolve `(left, top, right, bottom)` pixel insets from `channel_map`.
pub(super) fn mark_side_insets(channel_map: &ChannelMap) -> (f64, f64, f64, f64) {
    channel_map
        .style()
        .side_insets(channel_map.inset().unwrap_or(0.0))
}

/// Resolve `(rx, ry)` corner radii from `channel_map`.
pub(super) fn rect_radii(channel_map: &ChannelMap) -> (Option<f64>, Option<f64>) {
    let style = channel_map.style();
    (style.rx, style.ry)
}

/// Order a rectangle's edges and apply `(left, top, right, bottom)` pixel
/// insets (shrinking for positive inset, expanding for negative). Returns
/// `None` when either dimension collapses to non-positive extent.
#[allow(clippy::float_equality_without_abs)]
pub(super) fn inset_rect_sides(
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    (left_in, top_in, right_in, bottom_in): (f64, f64, f64, f64),
) -> Option<Rect> {
    let (left, right) = (x0.min(x1) + left_in, x0.max(x1) - right_in);
    let (top, bottom) = (y0.min(y1) + top_in, y0.max(y1) - bottom_in);
    if (right - left) < f64::EPSILON || (bottom - top) < f64::EPSILON {
        return None;
    }
    Some(Rect::new(left, top, right, bottom))
}

/// Resolve SVG-style `(rx, ry)` corner radii clamped to `rect`'s half-extents.
/// Returns `None` when no positive rounding applies.
fn resolved_radii(rect: Rect, rx: Option<f64>, ry: Option<f64>) -> Option<(f64, f64)> {
    let (rx, ry) = match (rx, ry) {
        (None, None) => return None,
        (Some(r), None) | (None, Some(r)) => (r, r),
        (Some(rx), Some(ry)) => (rx, ry),
    };
    let rx = rx.clamp(0.0, rect.width() / 2.0);
    let ry = ry.clamp(0.0, rect.height() / 2.0);
    (rx > 0.0 && ry > 0.0).then_some((rx, ry))
}

/// Build an elliptical rounded-rectangle path when `rx != ry`.
fn elliptical_rounded_rect(rect: Rect, rx: f64, ry: f64) -> kurbo::BezPath {
    use kurbo::{Affine, RoundedRect, RoundedRectRadii, Shape};
    let stretch = ry / rx;
    let flat = Rect::new(rect.x0, rect.y0 / stretch, rect.x1, rect.y1 / stretch);
    let round = RoundedRect::from_rect(flat, RoundedRectRadii::from_single_radius(rx));
    Affine::scale_non_uniform(1.0, stretch) * round.to_path(0.05)
}

/// Paint `rect` through `paint.draw`, applying corner rounding when `rx`/`ry`
/// are positive and painting `rect` directly otherwise.
pub(super) fn draw_rect_shape(
    paint: &crate::paint::Paint,
    scene: &mut Scene,
    row: usize,
    rect: Rect,
    (rx, ry): (Option<f64>, Option<f64>),
    (fill, stroke): (Option<Color>, Option<Color>),
) {
    match resolved_radii(rect, rx, ry) {
        None => paint.draw(scene, row, &rect, fill, stroke),
        Some((rx, ry)) if (rx - ry).abs() < 1e-9 => {
            let round = kurbo::RoundedRect::from_rect(
                rect,
                kurbo::RoundedRectRadii::from_single_radius(rx),
            );
            paint.draw(scene, row, &round, fill, stroke);
        }
        Some((rx, ry)) => {
            let path = elliptical_rounded_rect(rect, rx, ry);
            paint.draw(scene, row, &path, fill, stroke);
        }
    }
}

/// Paint `rect` through `paint.draw_inked`, applying corner rounding when
/// `rx`/`ry` are positive and painting `rect` directly otherwise.
pub(super) fn draw_rect_inked(
    paint: &crate::paint::Paint,
    scene: &mut Scene,
    rect: Rect,
    (rx, ry): (Option<f64>, Option<f64>),
    fill: Option<Color>,
    stroke: Option<(Color, f64)>,
) {
    match resolved_radii(rect, rx, ry) {
        None => paint.draw_inked(scene, &rect, fill, stroke),
        Some((rx, ry)) if (rx - ry).abs() < 1e-9 => {
            let round = kurbo::RoundedRect::from_rect(
                rect,
                kurbo::RoundedRectRadii::from_single_radius(rx),
            );
            paint.draw_inked(scene, &round, fill, stroke);
        }
        Some((rx, ry)) => {
            let path = elliptical_rounded_rect(rect, rx, ry);
            paint.draw_inked(scene, &path, fill, stroke);
        }
    }
}

/// Outline of `rect` for pointer picking, matching [`draw_rect_shape`].
pub(super) fn rounded_rect_outline(
    rect: Rect,
    (rx, ry): (Option<f64>, Option<f64>),
) -> crate::pick::Outline {
    match resolved_radii(rect, rx, ry) {
        None => crate::pick::Outline::Box(rect),
        Some((rx, ry)) if (rx - ry).abs() < 1e-9 => {
            use kurbo::{RoundedRect, RoundedRectRadii, Shape};
            let round = RoundedRect::from_rect(rect, RoundedRectRadii::from_single_radius(rx));
            crate::pick::Outline::Filled(round.to_path(0.05))
        }
        Some((rx, ry)) => crate::pick::Outline::Filled(elliptical_rounded_rect(rect, rx, ry)),
    }
}

/// Resolved `stroke` colour source for one batch — checks the `stroke` channel
/// first, falling back to [`FillColour`], then default. A `stroke` bound to a
/// colour CONSTANT wins outright, for the reason [`FillColour`] checks its own
/// constant first.
enum StrokeColour<'a> {
    Constant(Color),
    Column {
        stroke_column: &'a dyn Array,
        stroke_categories: CategoryColumn<'a>,
        fallback: FillColour<'a>,
    },
    Fallback(FillColour<'a>),
}

impl<'a> StrokeColour<'a> {
    fn of(scales: &'a ScaleSet, channel_map: &ChannelMap, batch: &'a RecordBatch) -> Self {
        if let Some(constant) = channel_map.colour_in(Channel::Stroke, scales.ink()) {
            return Self::Constant(constant);
        }
        let fallback = FillColour::of(scales, channel_map, batch);
        let Some(stroke_col) = channel_map.get(Channel::Stroke) else {
            return Self::Fallback(fallback);
        };
        let Some(stroke_scale) = scales.get(Channel::Stroke) else {
            return Self::Fallback(fallback);
        };
        let Ok(idx) = batch.schema().index_of(stroke_col) else {
            return Self::Fallback(fallback);
        };
        let stroke_column = batch.column(idx).as_ref();
        let Some(stroke_categories) = CategoryColumn::of(stroke_scale, stroke_column) else {
            return Self::Fallback(fallback);
        };
        Self::Column {
            stroke_column,
            stroke_categories,
            fallback,
        }
    }

    fn resolve(&self, row: usize) -> Color {
        match self {
            Self::Constant(colour) => *colour,
            Self::Column {
                stroke_column,
                stroke_categories,
                fallback,
            } => {
                if row < stroke_column.len() && !stroke_column.is_null(row) {
                    if let Some(colour) = stroke_categories.colour(row) {
                        return colour;
                    }
                }
                fallback.resolve(row)
            }
            Self::Fallback(fallback) => fallback.resolve(row),
        }
    }
}

// ---------------------------------------------------------------------------
// Renderer registry
// ---------------------------------------------------------------------------

/// Build the default renderer registry mapping mark kinds to renderers.
///
/// This replaces the silent `_ => DotRenderer` fallback the retired gpui
/// shell once carried. Unknown / unimplemented mark kinds return
/// `None` from `find_renderer` so the caller can decide what to do
/// (typically: skip the mark and log a tracing event).
///
/// TODO(card-runtime-reactivity): downstream registry will own per-mark
/// lifecycle and re-render policy; for now this is a stateless lookup.
pub fn default_renderers() -> Vec<(MarkKind, Box<dyn MarkRenderer + Send + Sync>)> {
    let mut renderers: Vec<(MarkKind, Box<dyn MarkRenderer + Send + Sync>)> = vec![
        (MarkKind::Dot, Box::new(DotRenderer::default())),
        (
            MarkKind::DotX,
            Box::new(DotRenderer {
                axis: DotAxis::X,
                ..DotRenderer::default()
            }),
        ),
        (
            MarkKind::DotY,
            Box::new(DotRenderer {
                axis: DotAxis::Y,
                ..DotRenderer::default()
            }),
        ),
        (
            MarkKind::Circle,
            Box::new(DotRenderer {
                circle_only: true,
                ..DotRenderer::default()
            }),
        ),
        (
            MarkKind::Line,
            Box::new(LineRenderer {
                axis: LineAxis::Y,
                scheme: Default::default(),
            }),
        ),
        (
            MarkKind::LineX,
            Box::new(LineRenderer {
                axis: LineAxis::X,
                scheme: Default::default(),
            }),
        ),
        (
            MarkKind::LineY,
            Box::new(LineRenderer {
                axis: LineAxis::Y,
                scheme: Default::default(),
            }),
        ),
        (MarkKind::Text, Box::new(TextRenderer)),
        (
            MarkKind::TextX,
            Box::new(TextAxisRenderer { axis: TextAxis::X }),
        ),
        (
            MarkKind::TextY,
            Box::new(TextAxisRenderer { axis: TextAxis::Y }),
        ),
        (
            MarkKind::DensityX,
            Box::new(Density1DRenderer {
                axis: DensityAxis::Y,
                scheme: SequentialScheme::default(),
            }),
        ),
        (
            MarkKind::DensityY,
            Box::new(Density1DRenderer {
                axis: DensityAxis::X,
                scheme: SequentialScheme::default(),
            }),
        ),
        (MarkKind::Density, Box::new(Density2DRenderer::default())),
        (MarkKind::Raster, Box::new(RasterRenderer::default())),
        (MarkKind::Heatmap, Box::new(HeatmapRenderer::default())),
        (MarkKind::Cell, Box::new(CellRenderer::default())),
        (
            MarkKind::CellX,
            Box::new(CellRenderer {
                axis: CellAxis::X,
                scheme: Default::default(),
            }),
        ),
        (
            MarkKind::CellY,
            Box::new(CellRenderer {
                axis: CellAxis::Y,
                scheme: Default::default(),
            }),
        ),
        (MarkKind::Contour, Box::new(ContourRenderer::default())),
        (MarkKind::Hexbin, Box::new(HexbinRenderer::default())),
        (MarkKind::Hexgrid, Box::new(HexgridRenderer::default())),
        (MarkKind::Frame, Box::new(FrameRenderer)),
        (
            MarkKind::AxisX,
            Box::new(AxisMarkRenderer {
                kind: ExplicitAxisKind::AxisX,
            }),
        ),
        (
            MarkKind::AxisY,
            Box::new(AxisMarkRenderer {
                kind: ExplicitAxisKind::AxisY,
            }),
        ),
        (
            MarkKind::AxisFx,
            Box::new(AxisMarkRenderer {
                kind: ExplicitAxisKind::AxisFx,
            }),
        ),
        (
            MarkKind::AxisFy,
            Box::new(AxisMarkRenderer {
                kind: ExplicitAxisKind::AxisFy,
            }),
        ),
        (
            MarkKind::GridX,
            Box::new(AxisMarkRenderer {
                kind: ExplicitAxisKind::GridX,
            }),
        ),
        (
            MarkKind::GridY,
            Box::new(AxisMarkRenderer {
                kind: ExplicitAxisKind::GridY,
            }),
        ),
        (
            MarkKind::GridFx,
            Box::new(AxisMarkRenderer {
                kind: ExplicitAxisKind::GridFx,
            }),
        ),
        (
            MarkKind::GridFy,
            Box::new(AxisMarkRenderer {
                kind: ExplicitAxisKind::GridFy,
            }),
        ),
        (
            MarkKind::RegressionY,
            Box::new(RegressionRenderer::default()),
        ),
        (
            MarkKind::RegressionX,
            Box::new(RegressionRenderer::default()),
        ),
        // Geo — projected GeoJSON basemap / choropleth. Its projection comes off
        // the mark's `ChannelMap`, so the registry default carries that
        // behaviour and the colour scheme is what `configured_renderer` adds.
        (MarkKind::Geo, Box::new(GeoRenderer::default())),
    ];
    renderers.extend(SHAPES.into_iter().filter_map(|kind| {
        shape_renderer(kind, SequentialScheme::default()).map(|renderer| (kind, renderer))
    }));
    renderers.extend(specialist_renderers(Colouring::default()));
    renderers
}

/// The specialist marks' renderers, in the plot's colours.
fn specialist_renderers(
    colouring: Colouring,
) -> impl Iterator<Item = (MarkKind, Box<dyn MarkRenderer + Send + Sync>)> {
    MarkKind::all()
        .iter()
        .filter_map(move |&kind| Some((kind, specialist_renderer(kind, colouring)?)))
}

/// The renderer of a specialist mark, or `None` for any other kind.
fn specialist_renderer(
    kind: MarkKind,
    colouring: Colouring,
) -> Option<Box<dyn MarkRenderer + Send + Sync>> {
    let delaunay = |kind| {
        Some(Box::new(DelaunayRenderer { kind, colouring }) as Box<dyn MarkRenderer + Send + Sync>)
    };
    match kind {
        MarkKind::WaffleX => Some(Box::new(WaffleRenderer {
            axis: BarAxis::X,
            colouring,
        })),
        MarkKind::WaffleY => Some(Box::new(WaffleRenderer {
            axis: BarAxis::Y,
            colouring,
        })),
        MarkKind::Vector | MarkKind::VectorX | MarkKind::VectorY | MarkKind::Spike => {
            Some(Box::new(VectorRenderer {
                spike: kind == MarkKind::Spike,
                colouring,
            }))
        }
        MarkKind::Hexagon => Some(Box::new(HexagonRenderer { colouring })),
        MarkKind::Image => Some(Box::new(ImageRenderer)),
        MarkKind::Sphere | MarkKind::Graticule => Some(Box::new(GlobeRenderer {
            graticule: kind == MarkKind::Graticule,
        })),
        MarkKind::DenseLine | MarkKind::RasterTile => Some(Box::new(PixelGridRenderer {
            colouring,
            gaps: false,
        })),
        MarkKind::Voronoi => delaunay(DelaunayKind::Voronoi),
        MarkKind::VoronoiMesh => delaunay(DelaunayKind::VoronoiMesh),
        MarkKind::DelaunayMesh => delaunay(DelaunayKind::DelaunayMesh),
        MarkKind::DelaunayLink => delaunay(DelaunayKind::DelaunayLink),
        MarkKind::Hull => delaunay(DelaunayKind::Hull),
        _ => None,
    }
}

/// The marks [`shape_renderer`] draws.
const SHAPES: [MarkKind; 16] = [
    MarkKind::BarX,
    MarkKind::BarY,
    MarkKind::Area,
    MarkKind::AreaY,
    MarkKind::AreaX,
    MarkKind::RuleX,
    MarkKind::RuleY,
    MarkKind::TickX,
    MarkKind::TickY,
    MarkKind::ErrorbarX,
    MarkKind::ErrorbarY,
    MarkKind::Link,
    MarkKind::Arrow,
    MarkKind::Rect,
    MarkKind::RectX,
    MarkKind::RectY,
];

/// The renderer of a bar, an area, a rule, a tick, an error bar, a link, an
/// arrow or a rect, whose number `stroke` column is coloured on a ramp in
/// `scheme`. `None` for any other mark.
fn shape_renderer(
    kind: MarkKind,
    scheme: SequentialScheme,
) -> Option<Box<dyn MarkRenderer + Send + Sync>> {
    let bar = |axis| RampedStroke::boxed(BarRenderer { axis }, scheme);
    let area = |axis| RampedStroke::boxed(AreaRenderer { axis }, scheme);
    let rule = |axis| RampedStroke::boxed(RuleRenderer { axis }, scheme);
    let tick = |axis| RampedStroke::boxed(TickRenderer { axis }, scheme);
    let errorbar = |axis| RampedStroke::boxed(ErrorbarRenderer { axis }, scheme);
    let rect = |kind| RampedStroke::boxed(RectRenderer { kind }, scheme);
    Some(match kind {
        MarkKind::BarX => bar(BarAxis::X),
        MarkKind::BarY => bar(BarAxis::Y),
        MarkKind::Area => area(AreaAxis::Both),
        MarkKind::AreaY => area(AreaAxis::Y),
        MarkKind::AreaX => area(AreaAxis::X),
        MarkKind::RuleX => rule(RuleAxis::X),
        MarkKind::RuleY => rule(RuleAxis::Y),
        MarkKind::TickX => tick(TickAxis::X),
        MarkKind::TickY => tick(TickAxis::Y),
        MarkKind::ErrorbarX => errorbar(ErrorbarAxis::X),
        MarkKind::ErrorbarY => errorbar(ErrorbarAxis::Y),
        MarkKind::Link => RampedStroke::boxed_line(LinkRenderer, scheme),
        MarkKind::Arrow => RampedStroke::boxed(ArrowRenderer, scheme),
        MarkKind::Rect => rect(RectKind::Xy),
        MarkKind::RectX => rect(RectKind::X),
        MarkKind::RectY => rect(RectKind::Y),
        _ => return None,
    })
}

/// Build the scheme/attribute-configured renderer for a ramp-fill or contour
/// mark, or `None` for a mark that renders through the shared registry
/// ([`default_renderers`]) unchanged.
///
/// The ONE construction site both the app's first render and the cross-filter
/// coordinator's live rebuild dispatch through (renderer seam):
/// raster/heatmap/cell/hexbin, the dot and line families, and the
/// bars, areas, rules and rects carry the plot's `colorScheme`, heatmap/contour
/// carry the mark's `bandwidth`, contour carries its iso-level `thresholds`,
/// hexgrid carries its `binWidth`, and geo carries the `colorScheme` for a
/// choropleth ramp. A mark rebuilt through the same configured renderer its
/// first render used keeps its scheme, bandwidth, thresholds and binWidth across
/// every gesture. The match must stay identical to the app-assembly resolution
/// that feeds it.
///
/// **A projection is deliberately not among these.** It rides on the
/// [`ChannelMap`], which a rebuild path constructs from the mark and its plot —
/// held for the count-changing rebuild by
/// `geo_projection_survives_count_changing_rebuild` — so it cannot
/// be dropped by a rebuild that forgets to thread it, which is what a colour
/// cycle over a geo choropleth used to do, reverting an Albers
/// basemap to the plate carrée until restart.
pub fn configured_renderer(
    kind: MarkKind,
    scheme: SequentialScheme,
    bandwidth: Option<f64>,
    thresholds: Option<usize>,
    bin_width: Option<f64>,
) -> Option<Box<dyn MarkRenderer + Send + Sync>> {
    match kind {
        MarkKind::Dot => Some(Box::new(DotRenderer {
            scheme,
            colour_scale: ColourScale::default(),
            axis: DotAxis::Xy,
            circle_only: false,
        })),
        MarkKind::DotX => Some(Box::new(DotRenderer {
            scheme,
            colour_scale: ColourScale::default(),
            axis: DotAxis::X,
            circle_only: false,
        })),
        MarkKind::DotY => Some(Box::new(DotRenderer {
            scheme,
            colour_scale: ColourScale::default(),
            axis: DotAxis::Y,
            circle_only: false,
        })),
        MarkKind::Circle => Some(Box::new(DotRenderer {
            scheme,
            colour_scale: ColourScale::default(),
            axis: DotAxis::Xy,
            circle_only: true,
        })),
        MarkKind::Line | MarkKind::LineY => Some(Box::new(LineRenderer {
            axis: LineAxis::Y,
            scheme,
        })),
        MarkKind::LineX => Some(Box::new(LineRenderer {
            axis: LineAxis::X,
            scheme,
        })),
        MarkKind::Raster => Some(Box::new(RasterRenderer { scheme })),
        MarkKind::Heatmap => Some(Box::new(HeatmapRenderer { scheme, bandwidth })),
        MarkKind::Cell => Some(Box::new(CellRenderer {
            axis: CellAxis::Both,
            scheme,
        })),
        MarkKind::CellX => Some(Box::new(CellRenderer {
            axis: CellAxis::X,
            scheme,
        })),
        MarkKind::CellY => Some(Box::new(CellRenderer {
            axis: CellAxis::Y,
            scheme,
        })),
        MarkKind::Hexbin => Some(Box::new(HexbinRenderer { scheme })),
        MarkKind::Hexgrid => Some(Box::new(HexgridRenderer {
            bin_width: bin_width.unwrap_or(DEFAULT_HEX_BIN_WIDTH),
        })),
        MarkKind::DensityX => Some(Box::new(Density1DRenderer {
            axis: DensityAxis::Y,
            scheme,
        })),
        MarkKind::DensityY => Some(Box::new(Density1DRenderer {
            axis: DensityAxis::X,
            scheme,
        })),
        MarkKind::Density => Some(Box::new(Density2DRenderer { scheme })),
        MarkKind::Contour => Some(Box::new(ContourRenderer {
            thresholds,
            bandwidth,
            scheme,
        })),
        MarkKind::Geo => Some(Box::new(GeoRenderer {
            scheme,
            colour_scale: ColourScale::Linear,
        })),
        _ => shape_renderer(kind, scheme).or_else(|| {
            specialist_renderer(
                kind,
                Colouring {
                    scheme,
                    colour_scale: ColourScale::default(),
                },
            )
        }),
    }
}

/// [`default_renderers`], with the marks [`configured_renderer`] names built at
/// `scheme` — the registry a plot draws through when its `colorScheme` names
/// one of the built-in schemes ([`SequentialScheme::ALL`]).
///
/// A kind [`configured_renderer`] builds is built there, with no `bandwidth`,
/// `thresholds` or `binWidth`: the shell does not read those attributes, and
/// each such renderer is what the registry's default is when they are absent.
/// Every other kind keeps its registry renderer. At [`SequentialScheme::default`]
/// the result draws what [`default_renderers`] draws.
#[must_use]
pub fn default_renderers_at(
    scheme: SequentialScheme,
) -> Vec<(MarkKind, Box<dyn MarkRenderer + Send + Sync>)> {
    default_renderers()
        .into_iter()
        .map(|(kind, default)| {
            let renderer = configured_renderer(kind, scheme, None, None, None).unwrap_or(default);
            (kind, renderer)
        })
        .collect()
}

/// [`default_renderers_at`], with the dot family also told how the plot scales
/// its colour — the plot's `colorScale`, and with it the pivot and the scheme the
/// plot wrote, which [`ColourScale::Diverging`] carries.
///
/// A plot that draws `Linear` gets what [`default_renderers_at`] gives, byte for
/// byte. Only the dot kinds, a choropleth and the specialist marks read the scale: a raster, a heatmap,
/// a cell and a hexbin keep the ramp they draw today under a diverging, log or
/// quantile scale, and a choropleth reads the log and the quantile scale only.
#[must_use]
pub fn default_renderers_scaled(
    scheme: SequentialScheme,
    colour_scale: ColourScale,
) -> Vec<(MarkKind, Box<dyn MarkRenderer + Send + Sync>)> {
    default_renderers()
        .into_iter()
        .map(|(kind, default)| {
            let renderer: Box<dyn MarkRenderer + Send + Sync> = match kind {
                MarkKind::Dot => Box::new(DotRenderer {
                    scheme,
                    colour_scale,
                    axis: DotAxis::Xy,
                    circle_only: false,
                }),
                MarkKind::DotX => Box::new(DotRenderer {
                    scheme,
                    colour_scale,
                    axis: DotAxis::X,
                    circle_only: false,
                }),
                MarkKind::DotY => Box::new(DotRenderer {
                    scheme,
                    colour_scale,
                    axis: DotAxis::Y,
                    circle_only: false,
                }),
                MarkKind::Circle => Box::new(DotRenderer {
                    scheme,
                    colour_scale,
                    axis: DotAxis::Xy,
                    circle_only: true,
                }),
                // A choropleth reads the two scales built from its rows, and
                // keeps its own ramp under the rest.
                MarkKind::Geo => Box::new(GeoRenderer {
                    scheme,
                    colour_scale,
                }),
                _ => specialist_renderer(
                    kind,
                    Colouring {
                        scheme,
                        colour_scale,
                    },
                )
                .or_else(|| configured_renderer(kind, scheme, None, None, None))
                .unwrap_or(default),
            };
            (kind, renderer)
        })
        .collect()
}

/// Wrap a mark's renderer to apply a plot-level explicit
/// `colorDomain`/`colorRange` override (card: design phase 4 PR B — the
/// parsed-but-ignored consumption chore). Pure delegation, except
/// `augment_scales` re-applies [`apply_colour_override`] AFTER the inner
/// mark's augment — so the author's explicit domain/range wins over both
/// column inference and the density-family ramp builders, on the first render
/// AND on every live rebuild (the wrapper rides `MarkInput.renderer_override`
/// like `configured_renderer`'s output).
///
/// The shell's composition does not wrap its renderers in this. It applies the
/// plot's override in the scene build ([`crate::scene::build_multi_mark_scene_pinned`]),
/// after a sampled plot's categories are put back, which this wrapper's
/// `augment_scales` runs before and so cannot win over.
///
/// KNOWN in-session limitation (documented, matches the cycled-scheme
/// precedent): the verbs that REBUILD a renderer override from scratch — the
/// transient `c` colour-cycle and a command-log mark retype — reconstruct
/// through `configured_renderer` and drop this wrapper until restart.
pub struct ColourOverrideRenderer {
    /// The wrapped renderer (the mark's configured or registry-default one).
    pub inner: Box<dyn MarkRenderer + Send + Sync>,
    /// The plot's resolved explicit colour override.
    pub override_: ColourOverride,
}

impl MarkRenderer for ColourOverrideRenderer {
    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        highlight: Option<&HighlightState>,
    ) {
        self.inner
            .render(scene, batch, channel_map, scales, highlight);
    }

    fn render_interpolated(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        interpolation: Interpolation<'_>,
        highlight: Option<&HighlightState>,
    ) {
        self.inner
            .render_interpolated(scene, batch, channel_map, scales, interpolation, highlight);
    }

    fn zero_baseline_channel(&self) -> Option<Channel> {
        self.inner.zero_baseline_channel()
    }

    fn zero_baseline_channel_for_map(&self, channel_map: &ChannelMap) -> Option<Channel> {
        self.inner.zero_baseline_channel_for_map(channel_map)
    }

    fn plot_stack_series_rank(
        &self,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
    ) -> Option<std::collections::HashMap<Option<String>, usize>> {
        self.inner.plot_stack_series_rank(batch, channel_map)
    }

    fn ramp_channels(&self) -> &'static [Channel] {
        self.inner.ramp_channels()
    }

    fn ramp_channels_for_map(&self, channel_map: &ChannelMap) -> &'static [Channel] {
        self.inner.ramp_channels_for_map(channel_map)
    }

    fn reach(&self, batch: &RecordBatch, channel_map: &ChannelMap) -> Insets {
        self.inner.reach(batch, channel_map)
    }

    fn augment_scales(
        &self,
        scales: &mut ScaleSet,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        x_range: (f64, f64),
        y_range: (f64, f64),
    ) {
        self.inner
            .augment_scales(scales, batch, channel_map, x_range, y_range);
        apply_colour_override(scales, &self.override_);
    }

    fn suppresses_frame(&self, channel_map: &ChannelMap) -> bool {
        self.inner.suppresses_frame(channel_map)
    }

    fn clips_to_plot(&self) -> bool {
        self.inner.clips_to_plot()
    }

    fn globe(&self) -> Option<GlobeMark> {
        self.inner.globe()
    }
}

/// An OWNED registry-default renderer for `kind` (the boxed twin of
/// [`find_renderer`]) — for callers that must wrap a mark that has no
/// configured renderer, e.g. [`ColourOverrideRenderer`] around a plain dot.
#[must_use]
pub fn owned_default_renderer(kind: MarkKind) -> Option<Box<dyn MarkRenderer + Send + Sync>> {
    default_renderers()
        .into_iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, r)| r)
}

/// Look up a renderer for a mark kind.
///
/// Returns `None` for kinds with no registered renderer — caller should
/// log and skip rather than silently falling back to a default.
pub fn find_renderer(
    registry: &[(MarkKind, Box<dyn MarkRenderer + Send + Sync>)],
    kind: MarkKind,
) -> Option<&(dyn MarkRenderer + Send + Sync)> {
    registry
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, r)| r.as_ref())
}

/// Return the number of path-producing draw operations in a scene
/// (for testing).
///
/// Reads `vello_encoding::Encoding::n_paths`, which is incremented once per
/// `Scene::fill` and once per `Scene::stroke` call. So a regression mark
/// that emits one fill (the CI band) and one stroke (the fit line) reports
/// `count_scene_paths == 2`. Density2D in a 3×3 grid reports `count_scene_paths
/// >= 9` (one circle fill per cell). A renderer that early-returns and
/// produces no geometry reports `0`.
///
/// This does NOT distinguish fills from strokes — vello's encoding routes
/// both through `n_paths`. Tests that need to assert "fill exists AND
/// stroke exists" can pair this with a `path_tags` length check or split
/// the rendering into separate scenes.
pub fn count_scene_paths(scene: &Scene) -> usize {
    scene.encoding().n_paths as usize
}

/// Return the number of positioned glyphs in a scene (for testing text marks).
///
/// Glyphs are encoded into `resources.glyphs`, NOT through `n_paths`, so a text
/// mark reports `count_scene_paths == 0` but a non-zero `count_scene_glyphs`.
pub fn count_scene_glyphs(scene: &Scene) -> usize {
    scene.encoding().resources.glyphs.len()
}

/// Backward-compatible alias for the historical stub name. Despite "fills"
/// in the name, this counts any path-producing draw op (fill OR stroke).
/// Prefer [`count_scene_paths`] in new code.
#[deprecated(note = "use count_scene_paths — counts fills+strokes, not just fills")]
pub fn count_scene_fills(scene: &Scene) -> usize {
    count_scene_paths(scene)
}

#[cfg(test)]
mod tests {
    use super::hexbin::{HEX_DX_COL, HEX_DY_COL};
    use super::*;
    use crate::channel::{Channel, ChannelMap};
    use crate::scale::{infer_scales, Scale};
    use arrow::array::{ArrayRef, Float64Array, StringArray};
    use arrow::datatypes::{DataType, Field, Schema};
    use arrow::record_batch::RecordBatch;
    use std::sync::Arc;

    /// An `INTEGER` layer and a `DECIMAL(4,1)` layer on one number band: one
    /// band per value, named by the first spelling met, and both layers find
    /// the same slot for 3.
    #[test]
    fn layers_at_two_number_types_share_one_band_per_value() {
        let ints = RecordBatch::try_new(
            Arc::new(Schema::new(vec![Field::new("m", DataType::Int32, false)])),
            vec![Arc::new(arrow::array::Int32Array::from(vec![1, 3]))],
        )
        .unwrap();
        let decimals = RecordBatch::try_new(
            Arc::new(Schema::new(vec![Field::new(
                "m",
                DataType::Decimal128(4, 1),
                false,
            )])),
            vec![Arc::new(
                arrow::array::Decimal128Array::from(vec![30_i128, 20])
                    .with_precision_and_scale(4, 1)
                    .unwrap(),
            )],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "m".to_string());
        cm.set_wants_band(Channel::X);
        let scales = crate::scale::infer_scales_multi(
            &[(&ints, &cm), (&decimals, &cm)],
            (0.0, 300.0),
            (0.0, 100.0),
        );
        let band = scales.get(Channel::X).expect("an x scale");
        let Scale::Band { categories, .. } = band else {
            panic!("a band: {band:?}");
        };
        assert_eq!(categories, &["1", "2.0", "3"]);
        let int_keys = position_keys(&ints, "m", band).unwrap();
        let dec_keys = position_keys(&decimals, "m", band).unwrap();
        assert_eq!(int_keys, [Some("1".into()), Some("3".into())]);
        assert_eq!(
            dec_keys,
            [Some("3".into()), Some("2.0".into())],
            "the DECIMAL 3.0 finds the band its value already has"
        );
    }

    #[test]
    fn line_and_area_space_irregular_dates_by_real_calendar_intervals() {
        use arrow::array::Date32Array;
        // Gaps of 1 day, 3 days (weekend), 1 day: total span = 5 days, matching
        // numeric positions [0, 1, 4, 5] and differing from even spacing [0, 1, 2, 3].
        let days = vec![19_726, 19_727, 19_730, 19_731];
        let values = vec![10.0, 20.0, 30.0, 40.0];
        let date_batch = RecordBatch::try_new(
            Arc::new(Schema::new(vec![
                Field::new("d", DataType::Date32, false),
                Field::new("v", DataType::Float64, false),
            ])),
            vec![
                Arc::new(Date32Array::from(days)),
                Arc::new(Float64Array::from(values.clone())),
            ],
        )
        .unwrap();
        let make_num_batch = |xs: Vec<f64>| {
            RecordBatch::try_new(
                Arc::new(Schema::new(vec![
                    Field::new("d", DataType::Float64, false),
                    Field::new("v", DataType::Float64, false),
                ])),
                vec![
                    Arc::new(Float64Array::from(xs)),
                    Arc::new(Float64Array::from(values.clone())),
                ],
            )
            .unwrap()
        };
        let proportional = make_num_batch(vec![0.0, 1.0, 4.0, 5.0]);
        let even = make_num_batch(vec![0.0, 1.0, 2.0, 3.0]);

        let mut cm_y = ChannelMap::new();
        cm_y.insert(Channel::X, "d".to_string());
        cm_y.insert(Channel::Y, "v".to_string());
        let scales_y = infer_scales(&date_batch, &cm_y, (0.0, 500.0), (200.0, 0.0));
        assert!(matches!(scales_y.get(Channel::X), Some(Scale::Time { .. })));

        let draw = |renderer: &dyn MarkRenderer, batch: &RecordBatch, cm: &ChannelMap, xr, yr| {
            let scales = infer_scales(batch, cm, xr, yr);
            let mut scene = Scene::new();
            renderer.render(&mut scene, batch, cm, &scales, None);
            (
                count_scene_paths(&scene),
                scene.encoding().path_data.clone(),
            )
        };

        // lineY and areaY draw the exact same paths as [0, 1, 4, 5], not [0, 1, 2, 3].
        let line_y = LineRenderer {
            axis: LineAxis::Y,
            scheme: Default::default(),
        };
        let (n, got) = draw(&line_y, &date_batch, &cm_y, (0.0, 500.0), (200.0, 0.0));
        assert_eq!(n, 1);
        assert_eq!(
            got,
            draw(&line_y, &proportional, &cm_y, (0.0, 500.0), (200.0, 0.0)).1
        );
        assert_ne!(
            got,
            draw(&line_y, &even, &cm_y, (0.0, 500.0), (200.0, 0.0)).1
        );

        let area_y = AreaRenderer { axis: AreaAxis::Y };
        let (n, got) = draw(&area_y, &date_batch, &cm_y, (0.0, 500.0), (200.0, 0.0));
        assert_eq!(n, 1);
        assert_eq!(
            got,
            draw(&area_y, &proportional, &cm_y, (0.0, 500.0), (200.0, 0.0)).1
        );
        assert_ne!(
            got,
            draw(&area_y, &even, &cm_y, (0.0, 500.0), (200.0, 0.0)).1
        );

        // Horizontal counterparts (lineX / areaX) space y by real day intervals too.
        let mut cm_x = ChannelMap::new();
        cm_x.insert(Channel::X, "v".to_string());
        cm_x.insert(Channel::Y, "d".to_string());
        let scales_x = infer_scales(&date_batch, &cm_x, (0.0, 200.0), (500.0, 0.0));
        assert!(matches!(scales_x.get(Channel::Y), Some(Scale::Time { .. })));

        let line_x = LineRenderer {
            axis: LineAxis::X,
            scheme: Default::default(),
        };
        let (n, got) = draw(&line_x, &date_batch, &cm_x, (0.0, 200.0), (500.0, 0.0));
        assert_eq!(n, 1);
        assert_eq!(
            got,
            draw(&line_x, &proportional, &cm_x, (0.0, 200.0), (500.0, 0.0)).1
        );

        let area_x = AreaRenderer { axis: AreaAxis::X };
        let (n, got) = draw(&area_x, &date_batch, &cm_x, (0.0, 200.0), (500.0, 0.0));
        assert_eq!(n, 1);
        assert_eq!(
            got,
            draw(&area_x, &proportional, &cm_x, (0.0, 200.0), (500.0, 0.0)).1
        );
        assert_ne!(
            got,
            draw(&area_x, &even, &cm_x, (0.0, 200.0), (500.0, 0.0)).1
        );

        // An area given a Band scale (e.g. shared with a bar) draws nothing.
        let mut band_cm = cm_y.clone();
        band_cm.set_wants_band(Channel::X);
        let band_scales = infer_scales(&date_batch, &band_cm, (0.0, 500.0), (200.0, 0.0));
        assert!(matches!(
            band_scales.get(Channel::X),
            Some(Scale::Band { .. })
        ));
        let mut blank_area = Scene::new();
        area_y.render(&mut blank_area, &date_batch, &cm_y, &band_scales, None);
        assert_eq!(count_scene_paths(&blank_area), 0);
    }

    // --- HighlightState ---

    #[test]
    fn highlight_state_predicate() {
        let hs = HighlightState {
            predicate: Box::new(|row| row == 1),
            otherwise: HighlightStyle {
                opacity: Some(0.15),
                ..Default::default()
            },
        };
        assert!(!(hs.predicate)(0), "row 0 should not match");
        assert!((hs.predicate)(1), "row 1 should match");
        assert!(!(hs.predicate)(2), "row 2 should not match");
        assert!((hs.otherwise.opacity.unwrap() - 0.15).abs() < f64::EPSILON);
    }

    #[test]
    fn highlight_state_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        // This won't compile if HighlightState's predicate isn't Send+Sync
        assert_send_sync::<Box<dyn Fn(usize) -> bool + Send + Sync>>();
    }

    // --- conditional encoding (highlight) ---

    /// an empty `otherwise` style deemphasises to the Mosaic default
    /// alpha × 0.2; a matching row is untouched.
    #[test]
    fn deemphasise_default_alpha() {
        let base = Color::new([0.3, 0.5, 0.7, 1.0]);
        let out = deemphasise(base, &HighlightStyle::default());
        let [r, g, b, a] = out.components;
        assert!((r - 0.3).abs() < 1e-6 && (g - 0.5).abs() < 1e-6 && (b - 0.7).abs() < 1e-6);
        assert!((a - 0.2).abs() < 1e-6, "default deemphasis is alpha × 0.2");
    }

    /// The different values of a column are listed once each: numbers lowest
    /// first and written as a `symbolDomain` entry is, text in the order a
    /// colour scale lists it, with a null left out.
    #[test]
    fn distinct_categories_lists_numbers_as_well_as_text() {
        use arrow::array::{BooleanArray, Int32Array};
        let batch = RecordBatch::try_new(
            Arc::new(Schema::new(vec![
                Field::new("cylinders", DataType::Int32, true),
                Field::new("ratio", DataType::Float64, true),
                Field::new("origin", DataType::Utf8, true),
                Field::new("sold", DataType::Boolean, true),
            ])),
            vec![
                Arc::new(Int32Array::from(vec![
                    Some(8),
                    Some(4),
                    None,
                    Some(10),
                    Some(4),
                ])),
                Arc::new(Float64Array::from(vec![
                    Some(2.5),
                    Some(-1.0),
                    Some(2.5),
                    None,
                    Some(4.0),
                ])),
                Arc::new(StringArray::from(vec![
                    Some("USA"),
                    Some("Europe"),
                    Some("USA"),
                    None,
                    Some("Japan"),
                ])),
                Arc::new(BooleanArray::from(vec![
                    Some(true),
                    Some(false),
                    Some(true),
                    None,
                    Some(true),
                ])),
            ],
        )
        .unwrap();
        let listed = |column: &str| distinct_categories(&batch, column);
        assert_eq!(listed("cylinders").unwrap(), ["4", "8", "10"]);
        assert_eq!(listed("ratio").unwrap(), ["-1", "2.5", "4"]);
        assert_eq!(listed("origin").unwrap(), ["Europe", "Japan", "USA"]);
        assert_eq!(listed("sold").unwrap(), ["false", "true"]);
        assert_eq!(listed("absent"), None);
    }

    /// `opacity` scales the resolved alpha (splom's `opacity: 0.1`).
    #[test]
    fn deemphasise_opacity_scales_alpha() {
        let base = Color::new([0.3, 0.5, 0.7, 1.0]);
        let style = HighlightStyle {
            opacity: Some(0.1),
            ..Default::default()
        };
        let a = deemphasise(base, &style).components[3];
        assert!((a - 0.1).abs() < 1e-6);
    }

    /// `fill` replaces the RGB and `fillOpacity` sets the alpha
    /// (weather's `fill: '#ccc', fillOpacity: 0.2`).
    #[test]
    fn deemphasise_fill_and_fill_opacity() {
        let base = Color::new([0.3, 0.5, 0.7, 1.0]);
        let ccc = parse_css_hex("#ccc").unwrap();
        let style = HighlightStyle {
            fill: Some(ccc),
            fill_opacity: Some(0.2),
            ..Default::default()
        };
        let out = deemphasise(base, &style);
        let [r, g, b, a] = out.components;
        assert!(
            (r - 0.8).abs() < 1e-2 && (g - 0.8).abs() < 1e-2 && (b - 0.8).abs() < 1e-2,
            "#ccc grey"
        );
        assert!((a - 0.2).abs() < 1e-6, "fillOpacity sets alpha");
    }

    /// A selection too small to fill a pixel is still DRAWN. The floor is what
    /// separates "almost none of this bar" from "none of it", which are
    /// different answers and must not look the same.
    ///
    /// The extents below are written as literals rather than read off
    /// `MIN_SELECTED_EXTENT_PX`: a test that takes its expectation from the
    /// constant it is checking passes at every value of it, including zero.
    #[test]
    fn a_sub_pixel_selection_is_a_hairline_not_nothing() {
        // A 200px bar growing upward (pixel y decreases), one row in a thousand
        // selected: 0.2px of extent before any floor.
        let (base, tip) = (300.0, 100.0);
        let edge = selected_tip(base, tip, 0.001);
        assert!(
            edge < base,
            "the part grows the way the bar does: {edge} is not above {base}"
        );
        assert!(
            (base - edge) >= 0.25,
            "a non-empty selection is drawn at least a quarter of a pixel: {}px",
            base - edge
        );
        // A bar shorter than that gets its own extent, never more.
        let short = selected_tip(300.0, 299.9, 0.001);
        assert!(
            (299.9..=300.0).contains(&short),
            "the part never runs past the bar it is part of: {short}"
        );
        // A downward bar (a negative value) floors downward.
        let down = selected_tip(100.0, 300.0, 0.001);
        assert!(
            down - 100.0 >= 0.25,
            "the floor follows the bar's direction: {down}"
        );
        // Above the floor the fraction is honoured exactly.
        let half = selected_tip(300.0, 100.0, 0.5);
        assert!(
            (half - 200.0).abs() < 1e-9,
            "half a 200px bar is 100px: {half}"
        );
    }

    /// The fraction is a proportion of the group's own drawn value, clamped to
    /// the bar. No count, a zero count, or a group with nothing to be a
    /// fraction of yields nothing to draw.
    #[test]
    fn selected_fraction_is_a_proportion_of_the_group() {
        let counts = vec![Some(3.0), Some(0.0), None, Some(9.0)];
        assert_eq!(selected_fraction_of(Some(&counts), 0, 12.0), Some(0.25));
        assert_eq!(selected_fraction_of(Some(&counts), 1, 12.0), None);
        assert_eq!(selected_fraction_of(Some(&counts), 2, 12.0), None);
        assert_eq!(selected_fraction_of(Some(&counts), 3, 0.0), None);
        // A count exceeding the drawn total cannot make a part longer than its
        // whole.
        assert_eq!(selected_fraction_of(Some(&counts), 3, 4.0), Some(1.0));
        assert_eq!(selected_fraction_of(None, 0, 12.0), None);
        assert_eq!(selected_fraction_of(Some(&counts), 9, 12.0), None);

        // Negative additive bars (e.g. a negative sum whose selected rows are
        // also negative) compute the same proportion; opposite signs and
        // non-finite values yield no overdraw.
        let signed = vec![
            Some(-40.0),
            Some(-100.0),
            Some(-10.0),
            Some(10.0),
            Some(f64::NAN),
        ];
        assert_eq!(selected_fraction_of(Some(&signed), 0, -100.0), Some(0.4));
        assert_eq!(selected_fraction_of(Some(&signed), 1, -100.0), Some(1.0));
        assert_eq!(selected_fraction_of(Some(&signed), 2, 100.0), None);
        assert_eq!(selected_fraction_of(Some(&signed), 3, -100.0), None);
        assert_eq!(selected_fraction_of(Some(&signed), 4, 100.0), None);
    }

    /// Both `BarRenderer` and `RectRenderer` draw the selected part over the
    /// whole for negative sums too (through the shared `selected_fraction_of`
    /// and `selected_tip` helpers).
    #[test]
    fn bar_and_rect_renderers_draw_selected_parts_for_negative_sums() {
        let bar_schema = Arc::new(Schema::new(vec![
            Field::new("category", DataType::Utf8, false),
            Field::new("amount", DataType::Float64, false),
            Field::new(SELECTED_COUNT_COLUMN, DataType::Float64, true),
        ]));
        let bar_rows = |selected: Vec<Option<f64>>| {
            RecordBatch::try_new(
                bar_schema.clone(),
                vec![
                    Arc::new(StringArray::from(vec!["a", "b"])),
                    Arc::new(Float64Array::from(vec![-100.0, -200.0])),
                    Arc::new(Float64Array::from(selected)),
                ],
            )
            .unwrap()
        };
        let mut bar_cm = ChannelMap::new();
        bar_cm.insert(Channel::Y, "category".to_string());
        bar_cm.insert(Channel::X, "amount".to_string());
        let bar_renderer = BarRenderer { axis: BarAxis::X };
        let bar_tags = |batch: &RecordBatch| {
            let scales = infer_scales(batch, &bar_cm, (40.0, 600.0), (450.0, 20.0));
            let mut scene = Scene::new();
            bar_renderer.render(&mut scene, batch, &bar_cm, &scales, None);
            scene.encoding().path_tags.len()
        };
        assert!(
            bar_tags(&bar_rows(vec![Some(-100.0), Some(-50.0)]))
                > bar_tags(&bar_rows(vec![Some(0.0), Some(0.0)])),
            "BarRenderer must overdraw negative selected sums"
        );

        let rect_schema = Arc::new(Schema::new(vec![
            Field::new("x1", DataType::Float64, false),
            Field::new("x2", DataType::Float64, false),
            Field::new("amount", DataType::Float64, false),
            Field::new(SELECTED_COUNT_COLUMN, DataType::Float64, true),
        ]));
        let rect_rows = |selected: Vec<Option<f64>>| {
            RecordBatch::try_new(
                rect_schema.clone(),
                vec![
                    Arc::new(Float64Array::from(vec![0.0, 10.0])),
                    Arc::new(Float64Array::from(vec![10.0, 20.0])),
                    Arc::new(Float64Array::from(vec![-100.0, -200.0])),
                    Arc::new(Float64Array::from(selected)),
                ],
            )
            .unwrap()
        };
        let mut rect_cm = ChannelMap::new();
        rect_cm.insert(Channel::X1, "x1".to_string());
        rect_cm.insert(Channel::X2, "x2".to_string());
        rect_cm.insert(Channel::Y, "amount".to_string());
        let rect_renderer = RectRenderer { kind: RectKind::Y };
        let rect_tags = |batch: &RecordBatch| {
            let mut scales = infer_scales(batch, &rect_cm, (40.0, 600.0), (450.0, 20.0));
            rect_renderer.augment_scales(
                &mut scales,
                batch,
                &rect_cm,
                (40.0, 600.0),
                (450.0, 20.0),
            );
            let mut scene = Scene::new();
            rect_renderer.render(&mut scene, batch, &rect_cm, &scales, None);
            scene.encoding().path_tags.len()
        };
        assert!(
            rect_tags(&rect_rows(vec![Some(-100.0), Some(-50.0)]))
                > rect_tags(&rect_rows(vec![Some(0.0), Some(0.0)])),
            "RectRenderer must overdraw negative selected sums"
        );
    }

    /// a matching row (predicate true) is returned unchanged.
    #[test]
    fn apply_highlight_matching_row_untouched() {
        let base = Color::new([0.3, 0.5, 0.7, 1.0]);
        let hs = HighlightState {
            predicate: Box::new(|row| row == 0),
            otherwise: HighlightStyle {
                opacity: Some(0.1),
                ..Default::default()
            },
        };
        // Row 0 matches → untouched; row 1 does not → dimmed.
        assert_eq!(apply_highlight(base, 0, Some(&hs)).components[3], 1.0);
        assert!((apply_highlight(base, 1, Some(&hs)).components[3] - 0.1).abs() < 1e-6);
        // No highlight → untouched.
        assert_eq!(apply_highlight(base, 1, None).components[3], 1.0);
    }

    #[test]
    fn ce_parse_css_hex_forms() {
        assert_eq!(
            parse_css_hex("#000000").unwrap().components,
            [0.0, 0.0, 0.0, 1.0]
        );
        assert_eq!(
            parse_css_hex("#ffffff").unwrap().components,
            [1.0, 1.0, 1.0, 1.0]
        );
        // #ccc expands to #cccccc = 0xcc/255.
        let g = 0xCC as f32 / 255.0;
        assert_eq!(parse_css_hex("#ccc").unwrap().components, [g, g, g, 1.0]);
        assert!(parse_css_hex("none").is_none());
        assert!(parse_css_hex("#gg").is_none());
    }

    /// `build_highlight_state` reads the reserved `__bf_selected`
    /// boolean and drives a per-row dim — and the CI-covered end of the feature:
    /// a scene rendered WITH a non-trivial membership differs (some rows dimmed)
    /// from the same scene rendered without highlight.
    #[test]
    fn membership_column_drives_dim() {
        use arrow::array::BooleanArray;
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
            Field::new(
                brightfield_spec::analysis::SELECTED_COLUMN,
                DataType::Boolean,
                false,
            ),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0])),
                // Only row 0 is selected; rows 1 and 2 dim.
                Arc::new(BooleanArray::from(vec![true, false, false])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));

        let style = HighlightStyle {
            opacity: Some(0.1),
            ..Default::default()
        };
        let hs = build_highlight_state(&batch, &style).expect("membership column present");
        assert!((hs.predicate)(0), "row 0 selected");
        assert!(!(hs.predicate)(1), "row 1 not selected");

        let draw_of = |highlight: Option<&HighlightState>| {
            let mut scene = Scene::new();
            DotRenderer::default().render(&mut scene, &batch, &cm, &scales, highlight);
            scene.encoding().draw_data.clone()
        };
        // The dimmed scene's paint data must differ from the undimmed one.
        assert_ne!(
            draw_of(Some(&hs)),
            draw_of(None),
            "a non-trivial __bf_selected must visibly dim the non-matching rows"
        );

        // An all-true membership (empty-selection edge) leaves every row lit — a
        // batch with no membership column yields no state at all.
        let no_col_schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        let no_col = RecordBatch::try_new(
            no_col_schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0])),
                Arc::new(Float64Array::from(vec![10.0])),
            ],
        )
        .unwrap();
        assert!(
            build_highlight_state(&no_col, &style).is_none(),
            "no __bf_selected column → no highlight state (at-rest look)"
        );
    }

    /// Pack a peniko colour exactly as vello encodes a solid fill into
    /// `draw_data` (premultiplied little-endian RGBA8), so a test can compare a
    /// rendered fill against an expected colour byte-for-byte.
    pub(super) fn packed(colour: [f32; 4]) -> u32 {
        Color::new(colour).premultiply().to_rgba8().to_u32()
    }

    /// A ramp's low end is the column's smallest value, as Mosaic draws it, and
    /// not zero: a column of 2 to 10 runs its ramp from 2.
    #[test]
    fn a_non_negative_fill_ramp_starts_at_the_columns_minimum() {
        let schema = Arc::new(Schema::new(vec![Field::new("v", DataType::Float64, false)]));
        let batch = RecordBatch::try_new(
            schema,
            vec![Arc::new(Float64Array::from(vec![2.0, 6.0, 10.0]))],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::Fill, "v".to_string());
        let mut scales = ScaleSet::new();
        DotRenderer::augment_fill_ramp(
            SequentialScheme::Viridis,
            ColourScale::Linear,
            &mut scales,
            &batch,
            &cm,
        );
        match scales.get(Channel::Fill) {
            Some(Scale::Sequential {
                domain_min,
                domain_max,
                ..
            }) => assert_eq!((*domain_min, *domain_max), (2.0, 10.0)),
            other => panic!("a number fill builds a ramp, got {other:?}"),
        }
    }

    /// **The dash is intermittent, it inks about six pixels in every ten, and
    /// its rhythm survives a segment join.**
    ///
    /// Asserted on total drawn LENGTH, not on a count of segments: a "dash"
    /// that emitted a hundred runs butted end to end would satisfy a count and
    /// look exactly like a solid line.
    ///
    /// The polyline is deliberately sampled at 7 px against a 10 px period, so
    /// the phase does not line up with the joins. Under a walker that reset its
    /// phase at each segment — the natural wrong implementation — every dash
    /// would start at a join and none would continue across one, which is what
    /// the last assertion catches.
    #[test]
    fn a_dash_draws_gaps_and_carries_its_rhythm_across_joins() {
        let pts: Vec<(f64, f64)> = (0..=10).map(|i| (f64::from(i) * 7.0, 50.0)).collect();
        let runs = dash_polyline(&pts, BEYOND_FRAME_DASH, BEYOND_FRAME_GAP);
        let inked: f64 = runs.iter().map(|l| (l.p1 - l.p0).hypot()).sum();
        let total = 70.0;

        assert!(!runs.is_empty(), "a dashed 70 px run drew nothing");
        assert!(
            (inked / total - 0.6).abs() < 0.08,
            "a 6-on/4-off dash inked {:.0}% of the path, expected about 60% — a pattern \
             that inks all of it is a solid line with extra steps in it",
            inked / total * 100.0
        );

        let joined = runs
            .windows(2)
            .filter(|w| (w[0].p1.x - w[1].p0.x).abs() < 1e-6)
            .count();
        assert!(
            joined > 0,
            "no dash continued across a segment join, so the phase is being reset at each \
             one — the dashes would bunch wherever the sampling happens to be dense"
        );
    }

    #[test]
    fn default_renderers_finds_density_and_regression() {
        let registry = default_renderers();
        assert!(find_renderer(&registry, MarkKind::Dot).is_some());
        assert!(find_renderer(&registry, MarkKind::BarX).is_some());
        assert!(find_renderer(&registry, MarkKind::Line).is_some());
        assert!(find_renderer(&registry, MarkKind::Density).is_some());
        assert!(find_renderer(&registry, MarkKind::DensityX).is_some());
        assert!(find_renderer(&registry, MarkKind::DensityY).is_some());
        assert!(find_renderer(&registry, MarkKind::RegressionX).is_some());
        assert!(find_renderer(&registry, MarkKind::RegressionY).is_some());
        // Heatmap is registered as of the density-marks instalment.
        assert!(find_renderer(&registry, MarkKind::Heatmap).is_some());
        // Hexbin is registered as of the hexbin follow-up.
        assert!(find_renderer(&registry, MarkKind::Hexbin).is_some());
        // Geo is registered as of the geo mark.
        assert!(find_renderer(&registry, MarkKind::Geo).is_some());
        // Unimplemented kinds should return None (no silent fallback). Rule is
        // the always-unimplemented census stand-in (geo's former role).
        assert!(find_renderer(&registry, MarkKind::Rule).is_none());
    }

    /// Every renderer that turns a number column into a ramp says so, and no
    /// other does: a sampled plot restores and judges ramps by the answer, so a
    /// mark left out would draw colours a sample had moved.
    #[test]
    fn a_renderer_names_the_channels_it_builds_a_ramp_under() {
        let schema = Arc::new(Schema::new(
            ["x", "y", "v"]
                .map(|name| Field::new(name, DataType::Float64, false))
                .to_vec(),
        ));
        let column = || Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0])) as _;
        let batch = RecordBatch::try_new(schema, vec![column(), column(), column()]).unwrap();
        let mut named = 0;
        for (kind, renderer) in default_renderers() {
            for (channel, filled) in [
                (Channel::Fill, false),
                (Channel::Stroke, false),
                (Channel::Fill, true),
            ] {
                let mut cm = ChannelMap::new();
                cm.insert(Channel::X, "x".to_string());
                cm.insert(Channel::Y, "y".to_string());
                cm.insert(channel, "v".to_string());
                if filled {
                    cm.set_style(brightfield_spec::layout::MarkStyle {
                        fill_opacity: Some(brightfield_spec::layout::NumberOrColumn::Number(0.4)),
                        ..Default::default()
                    });
                }
                let mut scales = infer_scales(&batch, &cm, (0.0, 100.0), (100.0, 0.0));
                renderer.augment_scales(&mut scales, &batch, &cm, (0.0, 100.0), (100.0, 0.0));
                let built = matches!(scales.get(channel), Some(Scale::Sequential { .. }));
                assert_eq!(
                    built,
                    renderer.ramp_channels_for_map(&cm).contains(&channel),
                    "{kind:?} on {channel:?}, filled: {filled}"
                );
                named += usize::from(built);
            }
        }
        assert!(
            named > 0,
            "no renderer built a ramp, so nothing was compared"
        );
    }

    /// A stack split into small charts is ordered over the whole mark, by the
    /// renderer a chart is drawn with: `A` adds up to 11 and `B` to 7, though `B`
    /// is the greater in the second small chart.
    #[test]
    fn a_registered_renderer_orders_a_split_stack_over_the_whole_mark() {
        let numbers = |values: [f64; 4]| Arc::new(Float64Array::from(values.to_vec())) as ArrayRef;
        let words = |values: [&str; 4]| Arc::new(StringArray::from(values.to_vec())) as ArrayRef;
        let batch = RecordBatch::try_from_iter([
            ("cat", words(["K"; 4])),
            ("lo", numbers([0.0; 4])),
            ("hi", numbers([1.0; 4])),
            ("v", numbers([10.0, 2.0, 1.0, 5.0])),
            ("s", words(["A", "B", "A", "B"])),
            ("p", words(["R1", "R1", "R2", "R2"])),
        ])
        .expect("the rows");
        let registry = default_renderers();
        for (kind, channels) in [
            (MarkKind::BarY, "x: cat, y: v"),
            (MarkKind::BarX, "y: cat, x: v"),
            (MarkKind::AreaY, "x: lo, y: v"),
            (MarkKind::AreaX, "y: lo, x: v"),
            (MarkKind::RectY, "x1: lo, x2: hi, y: v"),
            (MarkKind::RectX, "y1: lo, y2: hi, x: v"),
        ] {
            let text = format!(
                "plot:\n- {{ mark: {kind}, data: {{ from: t }}, {channels}, fill: s, fx: p, order: sum }}\n"
            );
            let spec = brightfield_spec::parse_spec(&text, brightfield_spec::Format::Yaml)
                .expect("parses")
                .spec;
            let Some(brightfield_spec::ast::Component::Plot(plot)) = &spec.root else {
                panic!("a plot");
            };
            let brightfield_spec::ast::Component::Mark(mark) = &plot.items[0] else {
                panic!("a mark");
            };
            let map = ChannelMap::from_mark_in_spec(mark, Some(plot), &spec.params);
            let configured =
                configured_renderer(kind, SequentialScheme::default(), None, None, None)
                    .expect("a renderer");
            let registered = find_renderer(&registry, kind).expect("a renderer");
            let whole = [
                registered.plot_stack_series_rank(&batch, &map),
                configured.plot_stack_series_rank(&batch, &map),
            ];
            for rank in whole {
                let rank = rank.unwrap_or_else(|| panic!("{kind} has no order"));
                let place = |name: &str| rank[&Some(name.to_string())];
                assert!(place("B") < place("A"), "{kind}: {rank:?}");
            }
        }
    }

    #[test]
    fn zero_baseline_channel_for_matches_every_registered_renderer() {
        for (kind, renderer) in default_renderers() {
            assert_eq!(
                zero_baseline_channel_for(kind),
                renderer.zero_baseline_channel(),
                "{kind:?} disagreed with its renderer's zero_baseline_channel"
            );
        }
        assert_eq!(zero_baseline_channel_for(MarkKind::BarY), Some(Channel::Y));
        assert_eq!(zero_baseline_channel_for(MarkKind::BarX), Some(Channel::X));
        assert_eq!(zero_baseline_channel_for(MarkKind::AreaY), Some(Channel::Y));
        assert_eq!(zero_baseline_channel_for(MarkKind::AreaX), Some(Channel::X));
        assert_eq!(zero_baseline_channel_for(MarkKind::RectY), Some(Channel::Y));
        assert_eq!(zero_baseline_channel_for(MarkKind::RectX), Some(Channel::X));
        assert_eq!(zero_baseline_channel_for(MarkKind::Rect), None);
        assert_eq!(zero_baseline_channel_for(MarkKind::Dot), None);
        assert_eq!(zero_baseline_channel_for(MarkKind::Line), None);
    }

    // -----------------------------------------------------------------------
    // design phase 4 PR B — NULL ink: a genuinely-NULL fill value renders the
    // reserved warm-gray ChartInk::LIGHT.null, never a scheme colour and never the default
    // mark colour (the NULL-reads-as-high bug, booked as the
    // NULL-numeric-fill chore).
    // -----------------------------------------------------------------------

    /// The old Tableau10 blue the bug used to paint NULL cells with — pinned
    /// here so the regression assertions can prove it is gone.
    const OLD_STEELBLUE: [f32; 4] = [0.306, 0.475, 0.655, 1.0];

    #[test]
    fn dsb_null_numeric_fill_renders_null_ink_on_cell() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Utf8, false),
            Field::new("y", DataType::Utf8, false),
            Field::new("v", DataType::Float64, true),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(vec!["a", "b"])),
                Arc::new(StringArray::from(vec!["u", "u"])),
                Arc::new(Float64Array::from(vec![Some(10.0), None])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        cm.insert(Channel::Fill, "v".to_string());

        let (xr, yr) = ((40.0, 600.0), (450.0, 20.0));
        let mut scales = infer_scales(&batch, &cm, xr, yr);
        let renderer = CellRenderer::default();
        renderer.augment_scales(&mut scales, &batch, &cm, xr, yr);
        let ramp = scales.get(Channel::Fill).expect("fill ramp built");
        let ramp_at_10 = ramp.map_continuous(10.0);

        let mut scene = Scene::new();
        renderer.render(&mut scene, &batch, &cm, &scales, None);
        let drawn: std::collections::HashSet<u32> =
            scene.encoding().draw_data.iter().copied().collect();
        assert_eq!(
            drawn,
            std::collections::HashSet::from([
                packed(ramp_at_10),
                packed(ChartInk::LIGHT.null.components),
            ]),
            "the valued cell samples the ramp; the NULL cell renders NULL ink"
        );
        assert!(
            !drawn.contains(&packed(OLD_STEELBLUE)),
            "the NULL cell no longer paints the old steelblue default"
        );
        assert!(
            !drawn.contains(&packed(ChartInk::LIGHT.mark_default.components)),
            "the NULL cell does not read as the default mark colour either"
        );
    }

    #[test]
    fn dsb_null_categorical_fill_renders_null_ink_on_dot() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
            Field::new("cat", DataType::Utf8, true),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0, 2.0])),
                Arc::new(Float64Array::from(vec![1.0, 2.0])),
                Arc::new(StringArray::from(vec![Some("a"), None])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        cm.insert(Channel::Fill, "cat".to_string());

        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        let slot1 = scales
            .get(Channel::Fill)
            .and_then(|s| s.map_colour("a"))
            .expect("categorical fill scale built");

        let mut scene = Scene::new();
        DotRenderer::default().render(&mut scene, &batch, &cm, &scales, None);
        let drawn: std::collections::HashSet<u32> =
            scene.encoding().draw_data.iter().copied().collect();
        assert_eq!(
            drawn,
            std::collections::HashSet::from([
                packed(slot1),
                packed(ChartInk::LIGHT.null.components)
            ]),
            "the categorised dot takes its palette slot; the NULL-category dot renders NULL ink"
        );
    }

    #[test]
    fn dsb_null_fill_renders_null_ink_on_hexbin() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
            Field::new("m", DataType::Float64, true),
            Field::new(HEX_DX_COL, DataType::Float64, false),
            Field::new(HEX_DY_COL, DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![0.0, 10.0])),
                Arc::new(Float64Array::from(vec![0.0, 10.0])),
                Arc::new(Float64Array::from(vec![Some(5.0), None])),
                Arc::new(Float64Array::from(vec![1.0, 1.0])),
                Arc::new(Float64Array::from(vec![1.0, 1.0])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        cm.insert(Channel::Fill, "m".to_string());

        let (xr, yr) = ((40.0, 600.0), (450.0, 20.0));
        let mut scales = infer_scales(&batch, &cm, xr, yr);
        let renderer = HexbinRenderer::default();
        renderer.augment_scales(&mut scales, &batch, &cm, xr, yr);

        let mut scene = Scene::new();
        renderer.render(&mut scene, &batch, &cm, &scales, None);
        let drawn: std::collections::HashSet<u32> =
            scene.encoding().draw_data.iter().copied().collect();
        assert!(
            drawn.contains(&packed(ChartInk::LIGHT.null.components)),
            "the NULL-metric hex renders NULL ink"
        );
        assert!(
            !drawn.contains(&packed(ChartInk::LIGHT.mark_default.components))
                && !drawn.contains(&packed(OLD_STEELBLUE)),
            "the NULL-metric hex renders neither the default mark colour nor old steelblue"
        );
    }

    /// Negative control: a mark with NO fill channel keeps the default mark
    /// colour — NULL ink is reserved for a bound fill whose VALUE is NULL.
    #[test]
    fn dsb_no_fill_channel_keeps_default_colour() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0])),
                Arc::new(Float64Array::from(vec![2.0])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        let mut scene = Scene::new();
        DotRenderer::default().render(&mut scene, &batch, &cm, &scales, None);
        let drawn: std::collections::HashSet<u32> =
            scene.encoding().draw_data.iter().copied().collect();
        assert_eq!(
            drawn,
            std::collections::HashSet::from([packed(ChartInk::LIGHT.mark_default.components)]),
            "no fill channel → the (Harbour slot 1) default mark colour, not NULL ink"
        );
    }

    /// **A `DECIMAL` column reads as the values of its `DOUBLE` twin**, so a
    /// dot or line mark places each row where the cast column would. Without
    /// the arm every row's position resolves to nothing and the axis draws
    /// with no marks under it.
    #[test]
    fn a_decimal_column_reads_as_the_values_of_its_double_twin() {
        let batch = crate::scale::decimal_twin_batch();
        let twin = column_as_f64(&batch, "f");
        assert!(twin.is_some(), "fixture check: the DOUBLE twin reads");
        assert_eq!(column_as_f64(&batch, "d"), twin);
    }

    #[test]
    fn fill_colour_handles_utf8_boolean_date32_null_and_bounds() {
        use arrow::array::{BooleanArray, Date32Array};

        let schema = Arc::new(Schema::new(vec![
            Field::new("cat", DataType::Utf8, true),
            Field::new("flag", DataType::Boolean, true),
            Field::new("day", DataType::Date32, true),
            Field::new("num", DataType::Float64, true),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(vec![Some("a"), Some("unmapped"), None])),
                Arc::new(BooleanArray::from(vec![Some(true), Some(false), None])),
                Arc::new(Date32Array::from(vec![Some(0), Some(1), None])),
                Arc::new(Float64Array::from(vec![Some(1.0), None, Some(3.0)])),
            ],
        )
        .unwrap();

        let palette = vec![[0.1, 0.2, 0.3, 1.0], [0.4, 0.5, 0.6, 1.0]];

        // Utf8: mapped category, unmapped category -> default, NULL -> null ink, out of bounds -> default.
        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::Fill,
            Scale::Colour {
                categories: vec!["a".into()],
                palette: palette.clone(),
            },
        );
        let mut cm = ChannelMap::new();
        cm.insert(Channel::Fill, "cat".to_string());
        let fc = FillColour::of(&scales, &cm, &batch);
        assert_eq!(fc.resolve(0), Color::new(palette[0]));
        assert_eq!(fc.resolve(1), ChartInk::LIGHT.mark_default);
        assert_eq!(fc.resolve(2), ChartInk::LIGHT.null);
        assert_eq!(fc.resolve(99), ChartInk::LIGHT.mark_default);

        // Boolean: true, false, NULL.
        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::Fill,
            Scale::Colour {
                categories: vec!["true".into(), "false".into()],
                palette: palette.clone(),
            },
        );
        let mut cm = ChannelMap::new();
        cm.insert(Channel::Fill, "flag".to_string());
        let fc = FillColour::of(&scales, &cm, &batch);
        assert_eq!(fc.resolve(0), Color::new(palette[0]));
        assert_eq!(fc.resolve(1), Color::new(palette[1]));
        assert_eq!(fc.resolve(2), ChartInk::LIGHT.null);

        // Date32: 1970-01-01 (day 0), 1970-01-02 (day 1), NULL.
        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::Fill,
            Scale::Colour {
                categories: vec!["1970-01-01".into(), "1970-01-02".into()],
                palette: palette.clone(),
            },
        );
        let mut cm = ChannelMap::new();
        cm.insert(Channel::Fill, "day".to_string());
        let fc = FillColour::of(&scales, &cm, &batch);
        assert_eq!(fc.resolve(0), Color::new(palette[0]));
        assert_eq!(fc.resolve(1), Color::new(palette[1]));
        assert_eq!(fc.resolve(2), ChartInk::LIGHT.null);

        // Numeric column without a categorical ramp: non-null -> default, NULL -> null ink.
        let scales = ScaleSet::new();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::Fill, "num".to_string());
        let fc = FillColour::of(&scales, &cm, &batch);
        assert_eq!(fc.resolve(0), ChartInk::LIGHT.mark_default);
        assert_eq!(fc.resolve(1), ChartInk::LIGHT.null);

        // Empty palette never panics and falls back to default / null ink.
        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::Fill,
            Scale::Colour {
                categories: vec!["a".into()],
                palette: Vec::new(),
            },
        );
        let mut cm = ChannelMap::new();
        cm.insert(Channel::Fill, "cat".to_string());
        let fc = FillColour::of(&scales, &cm, &batch);
        assert_eq!(fc.resolve(0), ChartInk::LIGHT.mark_default);
        assert_eq!(fc.resolve(2), ChartInk::LIGHT.null);
    }

    #[test]
    fn colour_lookup_matches_scale_map_colour_across_large_palettes() {
        // More than 8 categories + more than 16 rows exercises ColourLookup::Map,
        // including Harbour overflow folding and first-occurrence semantics on duplicates.
        let categories: Vec<String> = (0..12)
            .map(|i| format!("cat_{i}"))
            .chain(std::iter::once("cat_0".to_string()))
            .collect();

        // Harbour-sized palette (folds past slot 7) and a custom cycling palette.
        let harbour = Scale::Colour {
            categories: categories.clone(),
            palette: ChartInk::LIGHT.categorical.to_vec(),
        };
        let custom = Scale::Colour {
            categories: categories.clone(),
            palette: vec![
                [0.9, 0.1, 0.1, 1.0],
                [0.1, 0.9, 0.1, 1.0],
                [0.1, 0.1, 0.9, 1.0],
            ],
        };

        for scale in [&harbour, &custom] {
            let lookup = ColourLookup::of(scale, 100).expect("lookup built");
            assert!(
                matches!(lookup, ColourLookup::Map(_)),
                "13 categories and 100 rows should use the hash lookup"
            );
            for cat in &categories {
                assert_eq!(
                    lookup.get(cat),
                    scale.map_colour(cat).map(Color::new),
                    "lookup disagreed with map_colour on {cat}"
                );
            }
            assert_eq!(lookup.get("missing"), None);
        }
    }

    #[test]
    fn stroke_colour_falls_back_to_fill_colour_on_null_or_unmapped_stroke() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("s", DataType::Utf8, true),
            Field::new("f", DataType::Utf8, true),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(vec![Some("s1"), None, Some("unknown")])),
                Arc::new(StringArray::from(vec![Some("f1"), Some("f1"), None])),
            ],
        )
        .unwrap();

        let s_col = [0.9, 0.2, 0.1, 1.0];
        let f_col = [0.1, 0.3, 0.8, 1.0];
        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::Stroke,
            Scale::Colour {
                categories: vec!["s1".into()],
                palette: vec![s_col],
            },
        );
        scales.insert(
            Channel::Fill,
            Scale::Colour {
                categories: vec!["f1".into()],
                palette: vec![f_col],
            },
        );
        let mut cm = ChannelMap::new();
        cm.insert(Channel::Stroke, "s".to_string());
        cm.insert(Channel::Fill, "f".to_string());

        let sc = StrokeColour::of(&scales, &cm, &batch);
        assert_eq!(sc.resolve(0), Color::new(s_col));
        assert_eq!(sc.resolve(1), Color::new(f_col));
        assert_eq!(sc.resolve(2), ChartInk::LIGHT.null);
    }

    #[test]
    fn dot_renderer_categorical_fill_renders_every_row_colour() {
        // Exercises the full DotRenderer categorical fill path over a realistic
        // map-sized batch (8,000 rows, 10 categories + NULL) in both render and
        // render_interpolated.
        let n = 8_000usize;
        let xs: Vec<f64> = (0..n).map(|i| (i % 100) as f64).collect();
        let ys: Vec<f64> = (0..n).map(|i| (i / 100) as f64).collect();
        let cats: Vec<Option<String>> = (0..n)
            .map(|i| {
                if i % 97 == 0 {
                    None
                } else {
                    Some(format!("type_{}", i % 10))
                }
            })
            .collect();
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
            Field::new("cat", DataType::Utf8, true),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(xs)),
                Arc::new(Float64Array::from(ys)),
                Arc::new(StringArray::from(cats)),
            ],
        )
        .unwrap();

        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        cm.insert(Channel::Fill, "cat".to_string());
        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));

        let mut expected_colours: std::collections::HashSet<u32> =
            std::collections::HashSet::from([packed(ChartInk::LIGHT.null.components)]);
        for k in 0..10 {
            let rgba = scales
                .get(Channel::Fill)
                .and_then(|s| s.map_colour(&format!("type_{k}")))
                .expect("category mapped");
            expected_colours.insert(packed(rgba));
        }

        let renderer = DotRenderer::default();
        let mut scene = Scene::new();
        renderer.render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(count_scene_paths(&scene), n);
        let drawn: std::collections::HashSet<u32> =
            scene.encoding().draw_data.iter().copied().collect();
        assert_eq!(drawn, expected_colours);

        let prev = vec![(0.0, 0.0); n];
        let mut interp_scene = Scene::new();
        renderer.render_interpolated(
            &mut interp_scene,
            &batch,
            &cm,
            &scales,
            Interpolation {
                prev_positions: &prev,
                t: 0.5,
            },
            None,
        );
        assert_eq!(count_scene_paths(&interp_scene), n);
        let interp_drawn: std::collections::HashSet<u32> =
            interp_scene.encoding().draw_data.iter().copied().collect();
        assert_eq!(interp_drawn, expected_colours);
    }

    #[test]
    fn row_filter_mask_follows_observable_plot_truthiness() {
        use arrow::array::{
            BooleanArray, Decimal128Array, Float64Array, Int64Array, NullArray, StringArray,
        };
        let schema = Arc::new(Schema::new(vec![
            Field::new("b", DataType::Boolean, true),
            Field::new("i", DataType::Int64, true),
            Field::new("f", DataType::Float64, true),
            Field::new("s", DataType::Utf8, true),
            Field::new("d", DataType::Decimal128(10, 2), true),
            Field::new("n", DataType::Null, true),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(BooleanArray::from(vec![
                    Some(true),
                    Some(false),
                    None,
                    Some(true),
                    Some(false),
                ])),
                Arc::new(Int64Array::from(vec![
                    Some(1),
                    Some(0),
                    None,
                    Some(-3),
                    Some(0),
                ])),
                Arc::new(Float64Array::from(vec![
                    Some(1.5),
                    Some(0.0),
                    Some(-0.0),
                    Some(f64::NAN),
                    Some(f64::INFINITY),
                ])),
                Arc::new(StringArray::from(vec![
                    Some("ok"),
                    Some(""),
                    None,
                    Some("0"),
                    Some(" "),
                ])),
                Arc::new(
                    Decimal128Array::from(vec![Some(100), Some(0), None, Some(-1), Some(0)])
                        .with_precision_and_scale(10, 2)
                        .expect("decimal"),
                ),
                Arc::new(NullArray::new(5)),
            ],
        )
        .expect("batch");

        assert_eq!(
            row_filter_mask(&batch, "b"),
            Some(vec![true, false, false, true, false])
        );
        assert_eq!(
            row_filter_mask(&batch, "i"),
            Some(vec![true, false, false, true, false])
        );
        assert_eq!(
            row_filter_mask(&batch, "f"),
            Some(vec![true, false, false, false, true])
        );
        assert_eq!(
            row_filter_mask(&batch, "s"),
            Some(vec![true, false, false, true, true])
        );
        assert_eq!(
            row_filter_mask(&batch, "d"),
            Some(vec![true, false, false, true, false])
        );
        assert_eq!(
            row_filter_mask(&batch, "n"),
            Some(vec![false, false, false, false, false])
        );
        assert_eq!(row_filter_mask(&batch, "missing"), None);
    }

    #[test]
    fn mark_filter_draws_only_matching_rows_while_scales_cover_every_row() {
        use crate::layout::ChartLayout;
        use crate::scene::{
            build_chart_scene, layer_has_rows_to_draw, why_drew_nothing, ChartData,
        };
        use arrow::array::{BooleanArray, Float64Array, StringArray};

        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
            Field::new("label", DataType::Utf8, false),
            Field::new("keep", DataType::Boolean, true),
        ]));
        // Row 0 (x=0, y=0) and row 3 (x=100, y=50) are filtered out; only row 1 ("AA")
        // and row 2 ("BBB") pass. Axes must still cover [0, 100] and [0, 50].
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![0.0, 25.0, 75.0, 100.0])),
                Arc::new(Float64Array::from(vec![0.0, 10.0, 40.0, 50.0])),
                Arc::new(StringArray::from(vec!["SKIP1", "AA", "BBB", "SKIP2"])),
                Arc::new(BooleanArray::from(vec![
                    Some(false),
                    Some(true),
                    Some(true),
                    None,
                ])),
            ],
        )
        .expect("batch");

        let mut unfiltered_cm = ChannelMap::new();
        unfiltered_cm.insert(Channel::X, "x".to_string());
        unfiltered_cm.insert(Channel::Y, "y".to_string());
        unfiltered_cm.insert(Channel::Text, "label".to_string());

        let mut filtered_cm = unfiltered_cm.clone();
        filtered_cm.set_filter_column("keep".to_string());

        let layout = ChartLayout::new(400.0, 300.0);
        fn make_entry<'a>(
            batch: &'a RecordBatch,
            cm: &'a ChannelMap,
            layout: ChartLayout,
        ) -> ChartData<'a> {
            ChartData {
                batch,
                channel_map: cm,
                renderer: &TextRenderer,
                layout,
                view_extent: None,
                highlight: None,
                sample: None,
                beyond_frame: false,
            }
        }

        let (unfiltered_scene, unfiltered_scales) =
            build_chart_scene(&make_entry(&batch, &unfiltered_cm, layout), ChartInk::LIGHT);
        let (filtered_scene, filtered_scales) =
            build_chart_scene(&make_entry(&batch, &filtered_cm, layout), ChartInk::LIGHT);

        // Scales still cover the full [0, 100] x [0, 50] range of every row.
        assert_eq!(
            filtered_scales.get(Channel::X).and_then(Scale::domain_min),
            Some(0.0)
        );
        assert_eq!(
            filtered_scales.get(Channel::X).and_then(Scale::domain_max),
            Some(100.0)
        );
        assert_eq!(
            filtered_scales.get(Channel::Y).and_then(Scale::domain_min),
            Some(0.0)
        );
        assert_eq!(
            filtered_scales.get(Channel::Y).and_then(Scale::domain_max),
            Some(50.0)
        );
        assert_eq!(
            filtered_scales.get(Channel::X).and_then(Scale::domain_min),
            unfiltered_scales
                .get(Channel::X)
                .and_then(Scale::domain_min)
        );
        assert_eq!(
            filtered_scales.get(Channel::X).and_then(Scale::domain_max),
            unfiltered_scales
                .get(Channel::X)
                .and_then(Scale::domain_max)
        );

        // Unfiltered drew "SKIP1"+"AA"+"BBB"+"SKIP2" = 15 label glyphs (plus axis glyphs);
        // filtered drops "SKIP1"+"SKIP2" = 10 glyphs, leaving exact difference of 10.
        let unfiltered_glyphs = count_scene_glyphs(&unfiltered_scene);
        let filtered_glyphs = count_scene_glyphs(&filtered_scene);
        assert_eq!(
            unfiltered_glyphs - filtered_glyphs,
            10,
            "filtered-out labels SKIP1 and SKIP2 must not be drawn"
        );

        // Pickable elements and nearest points keep only rows 1 and 2, with original row indices.
        let elems = elements(MarkKind::Text, &batch, &filtered_cm, &filtered_scales);
        let elem_rows: Vec<usize> = elems.iter().map(|e| e.row).collect();
        assert_eq!(elem_rows, vec![1, 2]);
        let points = row_points(&batch, &filtered_cm, &filtered_scales);
        assert!(points[0].is_none());
        assert!(points[1].is_some());
        assert!(points[2].is_some());
        assert!(points[3].is_none());

        // Missing filter column fails closed and reports itself.
        let mut missing_cm = unfiltered_cm.clone();
        missing_cm.set_filter_column("nonexistent".to_string());
        let missing_entry = make_entry(&batch, &missing_cm, layout);
        assert!(layer_has_rows_to_draw(&missing_entry));
        assert!(
            why_drew_nothing(&missing_entry, &filtered_scales, MarkKind::Text)
                .contains("nonexistent")
        );
        assert!(elements(MarkKind::Text, &batch, &missing_cm, &filtered_scales).is_empty());

        // Valid filter that matches zero rows draws nothing and does not warn as blank.
        let all_false = RecordBatch::try_new(
            batch.schema(),
            vec![
                batch.column(0).clone(),
                batch.column(1).clone(),
                batch.column(2).clone(),
                Arc::new(BooleanArray::from(vec![false, false, false, false])),
            ],
        )
        .expect("all_false");
        let empty_entry = ChartData {
            batch: &all_false,
            channel_map: &filtered_cm,
            renderer: &TextRenderer,
            layout,
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        assert!(!layer_has_rows_to_draw(&empty_entry));
        assert!(elements(MarkKind::Text, &all_false, &filtered_cm, &filtered_scales).is_empty());
    }

    #[test]
    fn colour_override_renderer_delegates_zero_baseline_channel_for_map() {
        let wrapped = ColourOverrideRenderer {
            inner: Box::new(AreaRenderer { axis: AreaAxis::Y }),
            override_: ColourOverride::default(),
        };
        let mut plain = ChannelMap::new();
        plain.insert(Channel::X, "x".into());
        plain.insert(Channel::Y, "y".into());
        assert_eq!(
            wrapped.zero_baseline_channel_for_map(&plain),
            Some(Channel::Y)
        );
        let mut bounded = plain;
        bounded.insert(Channel::Y1, "y1".into());
        assert_eq!(wrapped.zero_baseline_channel_for_map(&bounded), None);
    }

    /// The rows a mark draws are filtered, sorted, reversed and then picked from,
    /// and the last of them is on top.
    #[test]
    fn rows_are_drawn_in_the_order_their_mark_asks_for() {
        use brightfield_spec::parse::{parse_spec, Format};
        use brightfield_sql::collect_marks;

        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("n", DataType::Float64, true),
            Field::new("keep", DataType::Boolean, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0, 4.0])),
                Arc::new(Float64Array::from(vec![
                    Some(7.0),
                    Some(3.0),
                    None,
                    Some(5.0),
                ])),
                Arc::new(arrow::array::BooleanArray::from(vec![
                    true, true, true, false,
                ])),
            ],
        )
        .expect("batch");
        let drawn = |mark: &str, options: &str| {
            let text =
                format!("plot:\n  - {{ mark: {mark}, data: {{ from: t }}, x: x, {options} }}\n");
            let spec = parse_spec(&text, Format::Yaml).expect("parses").spec;
            let map = ChannelMap::from_mark(collect_marks(&spec)[0]);
            match filter_rows_for_mark(&batch, &map) {
                MarkFilterRows::Filtered { rows, .. } => rows,
                _ => vec![0, 1, 2, 3],
            }
        };
        for (options, rows) in [
            ("dx: 1", vec![0, 1, 2, 3]),
            ("sort: n", vec![1, 3, 0, 2]),
            ("sort: { channel: '-x' }", vec![3, 2, 1, 0]),
            ("reverse: true", vec![3, 2, 1, 0]),
            ("sort: n, reverse: true", vec![2, 0, 3, 1]),
            ("sort: '-n'", vec![0, 3, 1, 2]),
            ("sort: '-n', select: first", vec![0]),
            ("sort: n, select: first", vec![1]),
            ("sort: n, reverse: true, select: last", vec![1]),
            ("sort: n, filter: keep", vec![1, 0, 2]),
            ("sort: absent", vec![0, 1, 2, 3]),
        ] {
            assert_eq!(drawn("dot", options), rows, "{options}");
        }
        // A line orders its points itself, and one is picked by that order.
        assert_eq!(drawn("line", "y: n, sort: n"), [0, 1, 2, 3]);
        assert_eq!(drawn("line", "y: n, sort: n, select: first"), [1]);
        // So does an area, whose `reverse` is of its stack.
        assert_eq!(drawn("areaY", "y: n, sort: '-x', select: first"), [3]);
        assert_eq!(drawn("areaY", "y: n, reverse: true, select: first"), [0]);
    }

    #[test]
    fn select_row_indices_prefers_fill_over_stroke_and_respects_z_null() {
        use brightfield_spec::layout::RowSelect;
        use brightfield_spec::parse::{parse_spec, Format};
        use brightfield_sql::collect_marks;

        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("species", DataType::Utf8, false),
            Field::new("sex", DataType::Utf8, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0, 4.0])),
                Arc::new(StringArray::from(vec!["A", "B", "C", "A"])),
                Arc::new(StringArray::from(vec!["M", "M", "F", "F"])),
            ],
        )
        .expect("batch");
        let candidates = [0, 1, 2, 3];

        // Distinct `fill` (3 groups: A, B, C) and `stroke` (2 groups: M, F):
        // `fill` wins over `stroke`, picking last row per `species` (1, 2, 3).
        let both_spec = parse_spec(
            "plot:\n  - { mark: dot, data: { from: t }, x: x, fill: species, stroke: sex, select: last }\n",
            Format::Yaml,
        )
        .expect("parses")
        .spec;
        let both_cm = ChannelMap::from_mark(collect_marks(&both_spec)[0]);
        assert_eq!(
            select_row_indices(&batch, &both_cm, &candidates, RowSelect::Last),
            vec![1, 2, 3]
        );

        // Stroke-only still groups by `stroke` (last per `sex`: 1, 3).
        let stroke_spec = parse_spec(
            "plot:\n  - { mark: dot, data: { from: t }, x: x, stroke: sex, select: last }\n",
            Format::Yaml,
        )
        .expect("parses")
        .spec;
        let stroke_cm = ChannelMap::from_mark(collect_marks(&stroke_spec)[0]);
        assert_eq!(
            select_row_indices(&batch, &stroke_cm, &candidates, RowSelect::Last),
            vec![1, 3]
        );

        // `z: null` keeps all rows in one group (last overall: 3).
        let z_null_spec = parse_spec(
            "plot:\n  - { mark: dot, data: { from: t }, x: x, fill: species, stroke: sex, z: null, select: last }\n",
            Format::Yaml,
        )
        .expect("parses")
        .spec;
        let z_null_cm = ChannelMap::from_mark(collect_marks(&z_null_spec)[0]);
        assert_eq!(
            select_row_indices(&batch, &z_null_cm, &candidates, RowSelect::Last),
            vec![3]
        );
    }
}
