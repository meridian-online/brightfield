//! Dot mark renderer (`dot`).

use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::{FrameAnchor, NumberOrColumn, Symbol, SymbolOrColumn};
use kurbo::{Affine, Circle};
use peniko::Color;
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::paint::Paint;
use crate::scale::{
    diverging_stops, merge_linear_scale, ColourScale, Scale, ScaleSet, SequentialScheme,
};
use crate::symbol::symbol_path;

use super::outline::{augment_stroke_ramp, is_filled, ring_stroke, Outline};
use super::stack::{column_is_temporal, snap_interval, widen_interval_axis};
use super::{
    apply_highlight, aspect_fit_domains, column_as_f64, position_keys, resolve_position,
    FillColour, HighlightState, Interpolation, MarkRenderer, Projection, DOT_RADIUS,
};

/// Orientation mode of a [`DotRenderer`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DotAxis {
    /// Both `x` and `y` positional (`dot`, `circle`).
    #[default]
    Xy,
    /// `x` primary; `y` defaults to `frameAnchor` (or `middle`) (`dotX`).
    X,
    /// `y` primary; `x` defaults to `frameAnchor` (or `middle`) (`dotY`).
    Y,
}

/// One placed dot, shared by [`DotRenderer`] and `drawn::dots` so rendering
/// and pointer hit-testing agree on every row's position, radius, shape, and
/// rotation.
pub(super) struct PlacedDot {
    pub row: usize,
    pub x: f64,
    pub y: f64,
    pub r: f64,
    pub symbol: Symbol,
    pub rotate_deg: f64,
}

/// Resolved symbol source for a dot mark.
pub(super) enum DotSymbol<'a> {
    Constant(Symbol),
    Scaled {
        keys: Vec<Option<String>>,
        scale: &'a Scale,
    },
}

impl<'a> DotSymbol<'a> {
    pub(super) fn of(
        scales: &'a ScaleSet,
        channel_map: &ChannelMap,
        batch: &RecordBatch,
        circle_only: bool,
    ) -> Self {
        if circle_only {
            return Self::Constant(Symbol::Circle);
        }
        if let Some(SymbolOrColumn::Constant(symbol)) = channel_map.style().symbol {
            return Self::Constant(symbol);
        }
        if let Some(col) = channel_map.get(Channel::Symbol) {
            if let (Some(keys), Some(scale @ Scale::Symbol { .. })) =
                (symbol_keys(batch, col), scales.get(Channel::Symbol))
            {
                return Self::Scaled { keys, scale };
            }
        }
        Self::Constant(Symbol::Circle)
    }

    pub(super) fn at(&self, row: usize) -> Option<Symbol> {
        match self {
            Self::Constant(symbol) => Some(*symbol),
            Self::Scaled { keys, scale } => {
                let key = keys.get(row)?.as_deref()?;
                Some(scale.map_symbol(key).unwrap_or(Symbol::Circle))
            }
        }
    }
}

/// Read a symbol column into the string spellings `distinct_categories` emits.
fn symbol_keys(batch: &RecordBatch, col_name: &str) -> Option<Vec<Option<String>>> {
    use arrow::array::{Array, BooleanArray, Date32Array, StringArray};
    use arrow::datatypes::DataType;

    let col = batch.column(batch.schema().index_of(col_name).ok()?);
    match col.data_type() {
        DataType::Utf8 => {
            let arr = col.as_any().downcast_ref::<StringArray>()?;
            Some(
                (0..arr.len())
                    .map(|i| (!arr.is_null(i)).then(|| arr.value(i).to_string()))
                    .collect(),
            )
        }
        DataType::Boolean => {
            let arr = col.as_any().downcast_ref::<BooleanArray>()?;
            Some(
                (0..arr.len())
                    .map(|i| (!arr.is_null(i)).then(|| arr.value(i).to_string()))
                    .collect(),
            )
        }
        DataType::Date32 => {
            let arr = col.as_any().downcast_ref::<Date32Array>()?;
            Some(
                (0..arr.len())
                    .map(|i| arr.value_as_date(i).map(|d| d.to_string()))
                    .collect(),
            )
        }
        _ => {
            let values = column_as_f64(batch, col_name)?;
            Some(
                values
                    .into_iter()
                    .map(|v| v.filter(|n| n.is_finite()).map(|n| (n + 0.0).to_string()))
                    .collect(),
            )
        }
    }
}

/// Resolved rotation angle in clockwise degrees for a dot mark.
pub(super) enum DotRotate {
    Constant(f64),
    Column(Vec<Option<f64>>),
}

impl DotRotate {
    pub(super) fn of(channel_map: &ChannelMap, batch: &RecordBatch) -> Self {
        match &channel_map.style().rotate {
            Some(NumberOrColumn::Number(deg)) if deg.is_finite() => Self::Constant(*deg),
            Some(NumberOrColumn::Column(col)) => {
                column_as_f64(batch, col).map_or(Self::Constant(0.0), Self::Column)
            }
            _ => Self::Constant(0.0),
        }
    }

    pub(super) fn at(&self, row: usize) -> f64 {
        let deg = match self {
            Self::Constant(deg) => *deg,
            Self::Column(values) => values.get(row).copied().flatten().unwrap_or(0.0),
        };
        if deg.is_finite() {
            deg
        } else {
            0.0
        }
    }
}

/// Resolve every drawable dot in `batch` to its pixel centre, radius, symbol
/// shape, and rotation angle, in drawing order (descending radius when `r` is
/// mapped from a column).
pub(super) fn placed_dots(
    axis: DotAxis,
    circle_only: bool,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<PlacedDot>> {
    enum AxisPos<'a> {
        Column {
            scale: &'a Scale,
            nums: Option<Vec<Option<f64>>>,
            keys: Option<Vec<Option<String>>>,
            is_time: bool,
        },
        Literal(f64),
        Frame(f64),
    }

    let frame = scales.plot_frame().or_else(|| {
        let xs = scales.get(Channel::X)?;
        let ys = scales.get(Channel::Y)?;
        Some((
            xs.range_start().min(xs.range_end()),
            xs.range_start().max(xs.range_end()),
            ys.range_start().min(ys.range_end()),
            ys.range_start().max(ys.range_end()),
        ))
    });
    let frame_anchor = channel_map.frame_anchor();
    let interval = channel_map.style().interval.as_ref();

    let x_source = if let Some(col) = channel_map.get(Channel::X) {
        let scale = scales.get(Channel::X)?;
        AxisPos::Column {
            scale,
            nums: column_as_f64(batch, col),
            keys: position_keys(batch, col, scale),
            is_time: column_is_temporal(batch, col),
        }
    } else if let Some(lit) = channel_map.literal(Channel::X) {
        let scale = scales.get(Channel::X)?;
        let snapped = if axis == DotAxis::Y {
            interval.map_or(Some(lit), |iv| {
                snap_interval(lit, false, iv).map(|(lo, hi)| f64::midpoint(lo, hi))
            })?
        } else {
            lit
        };
        AxisPos::Literal(scale.map_f64(snapped))
    } else {
        let anchor = frame_anchor.or((axis == DotAxis::Y).then_some(FrameAnchor::Middle))?;
        let (left, right, _, _) = frame?;
        let px = match anchor {
            FrameAnchor::Left | FrameAnchor::TopLeft | FrameAnchor::BottomLeft => left,
            FrameAnchor::Right | FrameAnchor::TopRight | FrameAnchor::BottomRight => right,
            FrameAnchor::Middle | FrameAnchor::Top | FrameAnchor::Bottom => {
                f64::midpoint(left, right)
            }
        };
        AxisPos::Frame(px)
    };

    let y_source = if let Some(col) = channel_map.get(Channel::Y) {
        let scale = scales.get(Channel::Y)?;
        AxisPos::Column {
            scale,
            nums: column_as_f64(batch, col),
            keys: position_keys(batch, col, scale),
            is_time: column_is_temporal(batch, col),
        }
    } else if let Some(lit) = channel_map.literal(Channel::Y) {
        let scale = scales.get(Channel::Y)?;
        let snapped = if axis == DotAxis::X {
            interval.map_or(Some(lit), |iv| {
                snap_interval(lit, false, iv).map(|(lo, hi)| f64::midpoint(lo, hi))
            })?
        } else {
            lit
        };
        AxisPos::Literal(scale.map_f64(snapped))
    } else {
        let anchor = frame_anchor.or((axis == DotAxis::X).then_some(FrameAnchor::Middle))?;
        let (_, _, top, bottom) = frame?;
        let py = match anchor {
            FrameAnchor::Top | FrameAnchor::TopLeft | FrameAnchor::TopRight => top,
            FrameAnchor::Bottom | FrameAnchor::BottomLeft | FrameAnchor::BottomRight => bottom,
            FrameAnchor::Middle | FrameAnchor::Left | FrameAnchor::Right => {
                f64::midpoint(top, bottom)
            }
        };
        AxisPos::Frame(py)
    };

    let radius = DotRadius::of(scales, channel_map, batch);
    let symbols = DotSymbol::of(scales, channel_map, batch, circle_only);
    let rotate = DotRotate::of(channel_map, batch);
    let projection = channel_map.projection();

    let mut draw_order: Vec<(usize, f64)> = (0..batch.num_rows())
        .filter_map(|i| Some((i, radius.radius(i)?)))
        .collect();
    let style = channel_map.style();
    if radius.is_channel() && style.sort.is_none() && !style.reverse {
        // Observable Plot sorts data-driven bubbles by descending radius so
        // smaller circles are drawn on top and not occluded by larger ones,
        // unless the mark writes an order of its own.
        draw_order.sort_by(|a, b| b.1.total_cmp(&a.1));
    }

    let mut out = Vec::with_capacity(draw_order.len());
    for (row, r) in draw_order {
        let Some(symbol) = symbols.at(row) else {
            continue;
        };
        let (px, py) = match (&x_source, &y_source) {
            (
                AxisPos::Column {
                    scale: xs,
                    nums: x_nums,
                    keys: x_keys,
                    is_time: x_time,
                },
                AxisPos::Column {
                    scale: ys,
                    nums: y_nums,
                    keys: y_keys,
                    is_time: y_time,
                },
            ) => {
                let mut xf = x_nums.as_ref().and_then(|v| v[row]);
                let xs_key = x_keys.as_ref().and_then(|v| v[row].as_deref());
                let mut yf = y_nums.as_ref().and_then(|v| v[row]);
                let ys_key = y_keys.as_ref().and_then(|v| v[row].as_deref());
                if axis == DotAxis::X {
                    if let (Some(iv), Some(v)) = (interval, yf) {
                        yf = snap_interval(v, *y_time, iv).map(|(lo, hi)| f64::midpoint(lo, hi));
                    }
                } else if axis == DotAxis::Y {
                    if let (Some(iv), Some(v)) = (interval, xf) {
                        xf = snap_interval(v, *x_time, iv).map(|(lo, hi)| f64::midpoint(lo, hi));
                    }
                }
                let Some(pos) = dot_position(projection, xs, ys, xf, xs_key, yf, ys_key) else {
                    continue;
                };
                pos
            }
            _ => {
                let px = match &x_source {
                    AxisPos::Column {
                        scale,
                        nums,
                        keys,
                        is_time,
                    } => {
                        let mut xf = nums.as_ref().and_then(|v| v[row]);
                        if axis == DotAxis::Y {
                            if let (Some(iv), Some(v)) = (interval, xf) {
                                xf = snap_interval(v, *is_time, iv)
                                    .map(|(lo, hi)| f64::midpoint(lo, hi));
                            }
                        }
                        let Some(p) = resolve_position(
                            scale,
                            xf,
                            keys.as_ref().and_then(|v| v[row].as_deref()),
                        ) else {
                            continue;
                        };
                        p
                    }
                    AxisPos::Literal(p) | AxisPos::Frame(p) => *p,
                };
                let py = match &y_source {
                    AxisPos::Column {
                        scale,
                        nums,
                        keys,
                        is_time,
                    } => {
                        let mut yf = nums.as_ref().and_then(|v| v[row]);
                        if axis == DotAxis::X {
                            if let (Some(iv), Some(v)) = (interval, yf) {
                                yf = snap_interval(v, *is_time, iv)
                                    .map(|(lo, hi)| f64::midpoint(lo, hi));
                            }
                        }
                        let Some(p) = resolve_position(
                            scale,
                            yf,
                            keys.as_ref().and_then(|v| v[row].as_deref()),
                        ) else {
                            continue;
                        };
                        p
                    }
                    AxisPos::Literal(p) | AxisPos::Frame(p) => *p,
                };
                (px, py)
            }
        };
        if !(px.is_finite() && py.is_finite()) {
            continue;
        }
        out.push(PlacedDot {
            row,
            x: px,
            y: py,
            r,
            symbol,
            rotate_deg: rotate.at(row),
        });
    }
    Some(out)
}

/// Transform a non-circle dot symbol path to pixel position `(x, y)` with
/// clockwise rotation `rotate_deg`.
pub(super) fn placed_symbol_path(
    symbol: Symbol,
    r: f64,
    x: f64,
    y: f64,
    rotate_deg: f64,
) -> kurbo::BezPath {
    let mut path = symbol_path(symbol, r);
    let xform = if rotate_deg != 0.0 {
        Affine::translate((x, y)) * Affine::rotate(rotate_deg.to_radians())
    } else {
        Affine::translate((x, y))
    };
    path.apply_affine(xform);
    path
}

/// Resolved radius source for a `dot` mark: constant pixel radius or a numeric
/// column mapped through [`Scale::Sqrt`]. When a column-valued `r` cannot be
/// read as numbers or has no `Channel::R` scale (for example a text column, a
/// missing column, or an unaggregated `{count:}`), falls back to `DOT_RADIUS`
/// so the layer still draws instead of disappearing.
pub(super) enum DotRadius<'a> {
    Constant(f64),
    Scaled {
        values: Vec<Option<f64>>,
        scale: &'a Scale,
    },
}

impl<'a> DotRadius<'a> {
    pub(super) fn of(scales: &'a ScaleSet, channel_map: &ChannelMap, batch: &RecordBatch) -> Self {
        if let Some(col) = channel_map.get(Channel::R) {
            if let (Some(values), Some(scale)) = (column_as_f64(batch, col), scales.get(Channel::R))
            {
                return Self::Scaled { values, scale };
            }
            return Self::Constant(DOT_RADIUS);
        }
        if let Some(r) = channel_map.literal(Channel::R) {
            return Self::Constant(r);
        }
        Self::Constant(DOT_RADIUS)
    }

    pub(super) fn radius(&self, row: usize) -> Option<f64> {
        let r = match self {
            Self::Constant(r) => *r,
            Self::Scaled { values, scale } => {
                let v = values.get(row).copied().flatten()?;
                if !v.is_finite() {
                    return None;
                }
                scale.map_f64(v)
            }
        };
        (r.is_finite() && r > 0.0).then_some(r)
    }

    pub(super) fn is_channel(&self) -> bool {
        matches!(self, Self::Scaled { .. })
    }
}

// ---------------------------------------------------------------------------
// DotRenderer
// ---------------------------------------------------------------------------

/// The pixel position of one dot — through the mark's projection when it has
/// one, and through the scale directly when it does not.
///
/// A projected dot reads its two coordinate columns as NUMBERS rather than as
/// strings: a longitude is not a category, and `resolve_position`'s band lookup
/// has no work to do on a projected axis. `None` means the row does not draw —
/// either a coordinate is missing, or the projection has no position for it (see
/// [`Projection::project`]).
pub(super) fn dot_position(
    projection: Option<Projection>,
    x_scale: &Scale,
    y_scale: &Scale,
    xf: Option<f64>,
    xs: Option<&str>,
    yf: Option<f64>,
    ys: Option<&str>,
) -> Option<(f64, f64)> {
    if let Some(projection) = projection {
        let (u, v) = projection.project(xf?, yf?)?;
        return Some((x_scale.map_f64(u), y_scale.map_f64(v)));
    }
    Some((
        resolve_position(x_scale, xf, xs)?,
        resolve_position(y_scale, yf, ys)?,
    ))
}

/// A dot's number fill, read once per draw: the column's values beside the
/// [`Scale::Sequential`], [`Scale::Diverging`] or [`Scale::Quantized`] they map
/// through.
///
/// `None` from [`NumberFill::of`] answers a fill that is not a number column on a
/// ramp — a colour literal, a string column, no fill channel — and those
/// keep [`FillColour`], which painted them before a dot had a ramp. A fill
/// scale reaches here when [`DotRenderer::augment_scales`] (or a co-rendered
/// mark) left it a `Sequential`, so a `Time` scale under a timestamp fill, or a
/// `Colour` scale under a string one, stays on the path it was on.
struct NumberFill<'a> {
    ramp: &'a Scale,
    values: Vec<Option<f64>>,
    null: Color,
}

impl<'a> NumberFill<'a> {
    fn of(scales: &'a ScaleSet, channel_map: &ChannelMap, batch: &RecordBatch) -> Option<Self> {
        // A colour literal is answered before any column is read, exactly as
        // `FillColour` orders it: a ghost layer's grey is not a column.
        if channel_map.colour(Channel::Fill).is_some() {
            return None;
        }
        let column = channel_map.get(Channel::Fill)?;
        let ramp = scales.get(Channel::Fill).filter(|scale| {
            matches!(
                scale,
                Scale::Sequential { .. }
                    | Scale::Diverging { .. }
                    | Scale::Quantized { .. }
                    | Scale::LogSequential { .. }
                    | Scale::Ramp(_)
                    | Scale::Quantile { .. }
            )
        })?;
        Some(Self {
            ramp,
            values: column_as_f64(batch, column)?,
            null: scales.ink().null,
        })
    }

    /// The colour of `row`: its value along the ramp, or the null ink when the
    /// value is NULL — never a colour the ramp could produce, which would read
    /// as a data value.
    fn colour(&self, row: usize) -> Color {
        match self.values.get(row).copied().flatten() {
            Some(value) => Color::new(self.ramp.map_continuous(value)),
            None => self.null,
        }
    }
}

impl DotRenderer {
    /// Build the fill ramp for a number-column fill.
    ///
    /// Generic column inference types a number fill `Linear`, which the dot's
    /// paint does not read, so — as [`super::CellRenderer::augment_scales`] does for its own
    /// fill — the `Linear` is REPLACED with a `Sequential`, running `[min, max]`
    /// of the rows drawn. A `Sequential` already in the set (a co-rendered
    /// mark's, or this mark's own earlier call, since a plot runs this once per
    /// layer and again after a navigation) has its domain unioned and keeps its
    /// stops. The other kinds of fill scale stay as they are: a categorical
    /// `Colour`, a `Time`, and the absence of one for a layer whose fill is a
    /// colour literal — the ghost of a two-layer tile — so that layer's call
    /// cannot undo the ramp another layer's column built.
    ///
    /// The ramp's stops are `scheme`'s: the plot's `colorScheme` as
    /// [`crate::mark::configured_renderer`] carried it into the renderer, and
    /// viridis for a dot built without one.
    pub(super) fn augment_fill_ramp(
        scheme: SequentialScheme,
        colour_scale: ColourScale,
        scales: &mut ScaleSet,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
    ) {
        if channel_map.colour(Channel::Fill).is_some() {
            return;
        }
        let Some(column) = channel_map.get(Channel::Fill) else {
            return;
        };
        // A string fill reads as None here, leaving the Colour path untouched.
        let Some(values) = column_as_f64(batch, column) else {
            return;
        };
        let lo = values
            .iter()
            .flatten()
            .cloned()
            .fold(f64::INFINITY, f64::min);
        let hi = values
            .iter()
            .flatten()
            .cloned()
            .fold(f64::NEG_INFINITY, f64::max);
        if !(lo.is_finite() && hi.is_finite()) {
            return;
        }
        if let ColourScale::Diverging {
            pivot,
            scheme: written,
            ends,
        } = colour_scale
        {
            let drawn: Vec<f64> = values.iter().flatten().copied().collect();
            let stops = diverging_stops(written, &scales.ink());
            let Some(fresh) = ends.scale(&drawn, pivot, stops) else {
                return;
            };
            // Another layer's ramp, or this mark's own earlier call, keeps its
            // pivot and stops and has its domain widened about that pivot.
            let ramp = match scales.get(Channel::Fill) {
                Some(existing @ Scale::Diverging { .. }) => ends.widened(existing, &fresh),
                Some(Scale::Linear { .. }) | None => fresh,
                Some(_) => return,
            };
            scales.insert(Channel::Fill, ramp);
            return;
        }
        // A log or quantile ramp is built from the rows drawn, widened over any
        // earlier layer's ramp of its own kind; a ramp of the other kind another
        // layer built stays.
        let earlier = scales.get(Channel::Fill);
        if let Some(fresh) = number_ramp_for(colour_scale, &values, scheme.stops(), earlier) {
            match earlier {
                Some(Scale::Linear { .. }) | None => scales.insert(Channel::Fill, fresh),
                Some(existing)
                    if std::mem::discriminant(existing) == std::mem::discriminant(&fresh) =>
                {
                    scales.insert(Channel::Fill, fresh);
                }
                Some(_) => {}
            }
            return;
        }
        // The rows' own ends, as Mosaic draws a ramp: a legend whose low end is
        // zero for a column that never reaches it spends part of its colours on
        // values no row holds.
        let (d0, d1) = (lo, hi);

        let ramp = match scales.get(Channel::Fill) {
            Some(Scale::Sequential {
                domain_min,
                domain_max,
                stops,
            }) => Scale::Sequential {
                domain_min: domain_min.min(d0),
                domain_max: domain_max.max(d1),
                stops: stops.clone(),
            },
            Some(Scale::Linear { .. }) | None => Scale::Sequential {
                domain_min: d0,
                domain_max: d1,
                stops: scheme.stops(),
            },
            Some(_) => return,
        };
        scales.insert(Channel::Fill, ramp);
    }
}

/// The ramp a plot's `colorScale` builds from the number column it draws: the
/// logarithmic one or the quantile one, over `stops`. `None` for the scales that
/// are not built from the rows (linear, diverging), which keep their own paths.
pub(super) fn number_ramp_for(
    colour_scale: ColourScale,
    values: &[Option<f64>],
    stops: Vec<[f32; 4]>,
    earlier: Option<&Scale>,
) -> Option<Scale> {
    let drawn: Vec<f64> = values.iter().flatten().copied().collect();
    match colour_scale {
        ColourScale::Log => {
            Scale::log_sequential(&drawn, stops).map(|fresh| fresh.log_widened_over(earlier))
        }
        ColourScale::Quantile { steps } => Scale::quantile_over(&drawn, earlier, &stops, steps),
        ColourScale::Linear | ColourScale::Diverging { .. } => None,
    }
}

/// Renders dot/scatter marks as circles at x/y positions.
///
/// **A number column on `fill` is painted along a sequential ramp**, and
/// [`crate::scale::Scale::Sequential`] under the fill channel is what the shell's
/// legend reads, so the ramp and its legend are one scale. A string column
/// paints by category and a colour literal is that colour, as before.
#[derive(Debug, Clone, Copy, Default)]
pub struct DotRenderer {
    /// The continuous colour scheme a number-column fill is painted along
    /// (default viridis): the plot's `colorScheme`, carried by
    /// [`super::configured_renderer`] as a cell's is.
    pub scheme: SequentialScheme,
    /// How the ramp is scaled: the plot's `colorScale`. A diverging dot paints a
    /// number column about a pivot, as [`crate::scale::diverging_scale`] builds
    /// it, and the other mark kinds keep the ramp they draw whatever this says.
    pub colour_scale: ColourScale,
    /// Axis orientation (`dot` / `circle` = `Xy`, `dotX` = `X`, `dotY` = `Y`).
    pub axis: DotAxis,
    /// Always draw circles regardless of any `symbol:` option (`circle` mark).
    pub circle_only: bool,
}

/// Widen a mark's linear X and Y domains so a unit is as long on both, for a
/// mark that asked for equal aspect or is drawn through a projection. Any other
/// mark's are left alone.
pub(super) fn fit_to_frame(
    scales: &mut ScaleSet,
    channel_map: &ChannelMap,
    x_range: (f64, f64),
    y_range: (f64, f64),
) {
    // A projected mark aspect-fits for the same reason an equal-aspect one
    // does, and by the same arithmetic: the difference is the UNITS its
    // domains are already in, which `infer_scales` decided — degrees for an
    // equal-aspect mark, the projection's planar units for a projected one
    // (`project_positional_domains`). Neither may be true of the other, and
    // `ChannelMap::equal_aspect` is what guarantees it: it answers `false`
    // whenever a projection is set, so a mark that wrote both takes this
    // branch once, through the projection, rather than widening degrees
    // against projected units.
    if !(channel_map.equal_aspect() || channel_map.projection().is_some()) {
        return;
    }
    let (
        Some(Scale::Linear {
            domain_min: x0,
            domain_max: x1,
            ..
        }),
        Some(Scale::Linear {
            domain_min: y0,
            domain_max: y1,
            ..
        }),
    ) = (scales.get(Channel::X), scales.get(Channel::Y))
    else {
        // No linear pair to fit — a table with nothing bound on one axis
        // draws nothing either way, and there is no bbox to widen.
        return;
    };
    let bbox = (*x0, *x1, *y0, *y1);
    let ((nx0, nx1), (ny0, ny1)) = aspect_fit_domains(bbox, x_range, y_range);
    merge_linear_scale(scales, Channel::X, nx0, nx1, x_range);
    merge_linear_scale(scales, Channel::Y, ny0, ny1, y_range);
}

impl MarkRenderer for DotRenderer {
    fn ramp_channels(&self) -> &'static [Channel] {
        &[Channel::Fill, Channel::Stroke]
    }

    /// Build the fill ramp a number-column fill paints along
    /// (`DotRenderer::augment_fill_ramp`), then equal-aspect the X/Y domains
    /// when the mark asked for it
    /// ([`ChannelMap::equal_aspect`]) — the point-map's device, a `dot` with
    /// `aspectRatio: 1`, and a no-op on the X/Y domains for a `dot` mark that
    /// did not ask, scatter included — held by
    /// `augment_scales_without_the_flag_leaves_scales_untouched` in this
    /// module's own tests.
    ///
    /// Reuses `aspect_fit_domains`, the same equal-px-per-unit fit
    /// [`super::GeoRenderer::augment_scales`] computes from a projected geometry
    /// bbox — here the bbox is the domain generic column inference already
    /// wrote into `scales` before this runs, so no geometry parsing is
    /// needed. Widening is idempotent (a domain already fit to the pixel
    /// ranges maps back to itself, since its own `du`/`dv` already equal the
    /// pixel-range-implied span), so it does not matter that a two-layer tile
    /// (ghost + subset) calls this once per layer.
    fn augment_scales(
        &self,
        scales: &mut ScaleSet,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        x_range: (f64, f64),
        y_range: (f64, f64),
    ) {
        Self::augment_fill_ramp(self.scheme, self.colour_scale, scales, batch, channel_map);
        augment_stroke_ramp(self.scheme, scales, batch, channel_map);
        match self.axis {
            DotAxis::X => widen_interval_axis(scales, batch, channel_map, Channel::Y, y_range),
            DotAxis::Y => widen_interval_axis(scales, batch, channel_map, Channel::X, x_range),
            DotAxis::Xy => {}
        }
        fit_to_frame(scales, channel_map, x_range, y_range);
    }

    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        highlight: Option<&HighlightState>,
    ) {
        let Some(dots) = placed_dots(self.axis, self.circle_only, batch, channel_map, scales)
        else {
            return;
        };
        let fill = NumberFill::of(scales, channel_map, batch);
        let fill_colour = FillColour::of(scales, channel_map, batch);
        let paint = Paint::of(channel_map, batch, ring_stroke());
        let filled = is_filled(channel_map, scales);
        let outline = Outline::of(scales, channel_map, batch);
        for dot in dots {
            let i = dot.row;
            let colour = match &fill {
                Some(fill) => fill.colour(i),
                None => fill_colour.resolve(i),
            };
            if dot.symbol == Symbol::Circle {
                let circle = Circle::new((dot.x, dot.y), dot.r);
                paint.draw(
                    scene,
                    i,
                    &circle,
                    filled.then(|| apply_highlight(colour, i, highlight)),
                    outline
                        .as_ref()
                        .map(|stroke| apply_highlight(stroke.colour(i), i, highlight)),
                );
            } else {
                let path = placed_symbol_path(dot.symbol, dot.r, dot.x, dot.y, dot.rotate_deg);
                if dot.symbol.is_lines() {
                    let line_ink = outline.as_ref().map_or(colour, |stroke| stroke.colour(i));
                    paint.draw(
                        scene,
                        i,
                        &path,
                        None,
                        Some(apply_highlight(line_ink, i, highlight)),
                    );
                } else {
                    paint.draw(
                        scene,
                        i,
                        &path,
                        filled.then(|| apply_highlight(colour, i, highlight)),
                        outline
                            .as_ref()
                            .map(|stroke| apply_highlight(stroke.colour(i), i, highlight)),
                    );
                }
            }
        }
    }

    /// A PROJECTED dot mark suppresses the cartesian frame, exactly as
    /// [`super::GeoRenderer`] does and for the same reason: it is a map, and its plot
    /// draws a graticule behind the points instead ([`super::PlotGraticule`]), labelled
    /// at the plot area's edges where the tick labels sat. Leaving the frame on
    /// puts axis ticks at `compute_ticks`'s round numbers over meridians and
    /// parallels at multiples of the graticule's step, which is two grids at two
    /// spacings on one picture.
    ///
    /// An UNPROJECTED dot mark is a scatter and keeps its axes, which is what
    /// `a_projected_dot_mark_draws_no_axis_labels` holds the other half of.
    fn suppresses_frame(&self, channel_map: &ChannelMap) -> bool {
        channel_map.projection().is_some()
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
        let Some(dots) = placed_dots(self.axis, self.circle_only, batch, channel_map, scales)
        else {
            return;
        };
        let fill = NumberFill::of(scales, channel_map, batch);
        let fill_colour = FillColour::of(scales, channel_map, batch);
        let paint = Paint::of(channel_map, batch, ring_stroke());
        let filled = is_filled(channel_map, scales);
        let outline = Outline::of(scales, channel_map, batch);
        for dot in dots {
            let i = dot.row;
            // Lerp from prev to current
            let (px, py) = if let Some(&(prev_x, prev_y)) = interpolation.prev_positions.get(i) {
                let x = prev_x + (dot.x - prev_x) * interpolation.t;
                let y = prev_y + (dot.y - prev_y) * interpolation.t;
                (x, y)
            } else {
                (dot.x, dot.y)
            };
            let colour = match &fill {
                Some(fill) => fill.colour(i),
                None => fill_colour.resolve(i),
            };
            if dot.symbol == Symbol::Circle {
                let circle = Circle::new((px, py), dot.r);
                paint.draw(
                    scene,
                    i,
                    &circle,
                    filled.then(|| apply_highlight(colour, i, highlight)),
                    outline
                        .as_ref()
                        .map(|stroke| apply_highlight(stroke.colour(i), i, highlight)),
                );
            } else {
                let path = placed_symbol_path(dot.symbol, dot.r, px, py, dot.rotate_deg);
                if dot.symbol.is_lines() {
                    let line_ink = outline.as_ref().map_or(colour, |stroke| stroke.colour(i));
                    paint.draw(
                        scene,
                        i,
                        &path,
                        None,
                        Some(apply_highlight(line_ink, i, highlight)),
                    );
                } else {
                    paint.draw(
                        scene,
                        i,
                        &path,
                        filled.then(|| apply_highlight(colour, i, highlight)),
                        outline
                            .as_ref()
                            .map(|stroke| apply_highlight(stroke.colour(i), i, highlight)),
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{Float64Array, StringArray};
    use arrow::datatypes::{DataType, Field, Schema};
    use arrow::record_batch::RecordBatch;
    use vello::Scene;

    use crate::channel::{Channel, ChannelMap};
    use crate::scale::{infer_scales, ColourScale, Scale, ScaleSet, SequentialScheme};

    use super::super::{HighlightState, HighlightStyle, Interpolation};
    use super::{DotRenderer, MarkRenderer};

    #[test]
    fn dot_renderer_positions_circles() {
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

        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));

        let mut scene = Scene::new();
        let renderer = DotRenderer::default();
        renderer.render(&mut scene, &batch, &cm, &scales, None);

        // Scene should be non-empty after rendering 3 dots.
        // Vello's Scene encoding grows with each fill operation.
        let encoding = scene.encoding();
        assert!(
            !encoding.path_tags.is_empty(),
            "scene should have path tags after rendering 3 dots"
        );
    }

    #[test]
    fn dot_renderer_with_colour() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
            Field::new("species", DataType::Utf8, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0])),
                Arc::new(StringArray::from(vec!["a", "b", "a"])),
            ],
        )
        .unwrap();

        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        cm.insert(Channel::Fill, "species".to_string());

        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));

        let mut scene = Scene::new();
        let renderer = DotRenderer::default();
        renderer.render(&mut scene, &batch, &cm, &scales, None);

        let encoding = scene.encoding();
        assert!(
            !encoding.path_tags.is_empty(),
            "scene should have path tags after rendering 3 coloured dots"
        );
    }

    /// **`aspectRatio: 1` widens the narrower domain until both axes share one
    /// px-per-unit** — the same equal-px-per-unit fit
    /// `augment_scales_aspect_fits_and_suppresses_frame` measures for
    /// [`GeoRenderer`], read here off [`DotRenderer`] instead.
    ///
    /// `x` spans 10 units and `y` spans 1, over a SQUARE pixel range, so a plain
    /// column-inferred scale gives x ten times y's px-per-unit. The fit widens
    /// y's domain — the narrower fit — until the two slopes match, and leaves
    /// x's domain alone, since x was already the wider fit.
    #[test]
    fn augment_scales_equal_aspect_widens_the_narrower_axis() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![0.0, 10.0])),
                Arc::new(Float64Array::from(vec![0.0, 1.0])),
            ],
        )
        .unwrap();

        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        cm.set_equal_aspect(true);

        let (x_range, y_range) = ((0.0, 500.0), (500.0, 0.0));
        let mut scales = infer_scales(&batch, &cm, x_range, y_range);
        DotRenderer::default().augment_scales(&mut scales, &batch, &cm, x_range, y_range);

        let (
            Some(Scale::Linear {
                domain_min: x0,
                domain_max: x1,
                range_start: xr0,
                range_end: xr1,
                ..
            }),
            Some(Scale::Linear {
                domain_min: y0,
                domain_max: y1,
                range_start: yr0,
                range_end: yr1,
                ..
            }),
        ) = (scales.get(Channel::X), scales.get(Channel::Y))
        else {
            panic!("equal-aspect augment_scales must keep both x/y as Linear scales");
        };
        assert_eq!((*x0, *x1), (0.0, 10.0), "x was already the wider fit");
        let slope_x = (xr1 - xr0) / (x1 - x0);
        let slope_y = (yr1 - yr0) / (y1 - y0);
        assert!(
            (slope_x.abs() - slope_y.abs()).abs() < 1e-9,
            "equal px-per-unit: |{slope_x}| vs |{slope_y}|"
        );
        assert!(
            y1 - y0 > 1.0 + 1e-9,
            "y's domain (still {} wide) was not widened past its own data span",
            y1 - y0
        );
        // Centred on the data's own mean, not shifted toward one edge.
        assert!((*y0 + *y1 - 1.0).abs() < 1e-9, "y0={y0} y1={y1}");
    }

    /// **A `dot` mark that does not ask draws exactly as before** — the
    /// no-op half of the same feature, over the same fixture.
    #[test]
    fn augment_scales_without_the_flag_leaves_scales_untouched() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![0.0, 10.0])),
                Arc::new(Float64Array::from(vec![0.0, 1.0])),
            ],
        )
        .unwrap();

        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        assert!(!cm.equal_aspect(), "a plain dot mark asked for nothing");

        let (x_range, y_range) = ((0.0, 500.0), (500.0, 0.0));
        let before = infer_scales(&batch, &cm, x_range, y_range);
        let mut after = infer_scales(&batch, &cm, x_range, y_range);
        DotRenderer::default().augment_scales(&mut after, &batch, &cm, x_range, y_range);
        assert_eq!(
            (
                before.get(Channel::X).unwrap().domain_min(),
                before.get(Channel::X).unwrap().domain_max()
            ),
            (
                after.get(Channel::X).unwrap().domain_min(),
                after.get(Channel::X).unwrap().domain_max()
            ),
            "augment_scales moved the x domain of a mark that never asked for \
             an equal-aspect frame"
        );
        assert_eq!(
            (
                before.get(Channel::Y).unwrap().domain_min(),
                before.get(Channel::Y).unwrap().domain_max()
            ),
            (
                after.get(Channel::Y).unwrap().domain_min(),
                after.get(Channel::Y).unwrap().domain_max()
            ),
            "augment_scales moved the y domain of a mark that never asked for \
             an equal-aspect frame"
        );
    }

    #[test]
    fn dot_renderer_with_highlight() {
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

        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));

        let hs = HighlightState {
            predicate: Box::new(|row| row == 1),
            otherwise: HighlightStyle {
                opacity: Some(0.15),
                ..Default::default()
            },
        };

        let mut scene = Scene::new();
        let renderer = DotRenderer::default();
        renderer.render(&mut scene, &batch, &cm, &scales, Some(&hs));

        let encoding = scene.encoding();
        assert!(
            !encoding.path_tags.is_empty(),
            "dot scene with highlight should have content"
        );
    }

    // --- render_interpolated ---

    #[test]
    fn dot_render_interpolated_at_zero() {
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

        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));

        let prev_positions = vec![(100.0, 100.0), (200.0, 200.0), (300.0, 300.0)];

        let mut scene = Scene::new();
        let renderer = DotRenderer::default();
        renderer.render_interpolated(
            &mut scene,
            &batch,
            &cm,
            &scales,
            Interpolation {
                prev_positions: &prev_positions,
                t: 0.0,
            },
            None,
        );

        let encoding = scene.encoding();
        assert!(
            !encoding.path_tags.is_empty(),
            "interpolated scene at t=0 should have content"
        );
    }

    #[test]
    fn dot_render_interpolated_at_one() {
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

        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));

        let prev_positions = vec![(100.0, 100.0), (200.0, 200.0), (300.0, 300.0)];

        let mut scene = Scene::new();
        let renderer = DotRenderer::default();
        renderer.render_interpolated(
            &mut scene,
            &batch,
            &cm,
            &scales,
            Interpolation {
                prev_positions: &prev_positions,
                t: 1.0,
            },
            None,
        );

        let encoding = scene.encoding();
        assert!(
            !encoding.path_tags.is_empty(),
            "interpolated scene at t=1 should have content"
        );
    }

    // --- log and quantile ramps over more than one layer ---

    fn fill_batch(values: &[f64]) -> RecordBatch {
        use arrow::datatypes::{Field, Schema};
        let schema = std::sync::Arc::new(Schema::new(vec![Field::new(
            "v",
            arrow::datatypes::DataType::Float64,
            true,
        )]));
        RecordBatch::try_new(
            schema,
            vec![std::sync::Arc::new(arrow::array::Float64Array::from(
                values.to_vec(),
            ))],
        )
        .unwrap()
    }

    fn two_layer_fill(colour_scale: ColourScale, layers: &[&[f64]]) -> ScaleSet {
        let mut cm = ChannelMap::new();
        cm.insert(Channel::Fill, "v".to_string());
        let mut scales = ScaleSet::new();
        for values in layers {
            DotRenderer::augment_fill_ramp(
                SequentialScheme::Viridis,
                colour_scale,
                &mut scales,
                &fill_batch(values),
                &cm,
            );
        }
        scales
    }

    #[test]
    fn two_dot_layers_under_log_share_one_domain_over_both() {
        let scales = two_layer_fill(ColourScale::Log, &[&[1.0, 10.0], &[100.0, 1000.0]]);
        match scales.get(Channel::Fill) {
            Some(Scale::LogSequential {
                domain_min,
                domain_max,
                ..
            }) => assert_eq!((*domain_min, *domain_max), (1.0, 1000.0)),
            other => panic!("expected a log ramp, got {other:?}"),
        }
        // A layer with no positive value leaves the other's domain alone, in
        // either order.
        for layers in [
            [&[0.0, -2.0][..], &[5.0, 500.0][..]],
            [&[5.0, 500.0], &[0.0]],
        ] {
            let scales = two_layer_fill(ColourScale::Log, &layers);
            assert_eq!(
                scales.get(Channel::Fill).and_then(Scale::domain_min),
                Some(5.0)
            );
            assert_eq!(
                scales.get(Channel::Fill).and_then(Scale::domain_max),
                Some(500.0)
            );
        }
    }

    #[test]
    fn two_dot_layers_under_quantile_are_cut_over_both() {
        let low: Vec<f64> = (1..=45).map(f64::from).collect();
        let high: Vec<f64> = (46..=90).map(f64::from).collect();
        let scales = two_layer_fill(ColourScale::Quantile { steps: 9 }, &[&low, &high]);
        let scale = scales.get(Channel::Fill).expect("a fill scale");
        let mut counts = [0usize; 9];
        for v in low.iter().chain(&high) {
            counts[scale.step_of(*v).expect("a step")] += 1;
        }
        assert_eq!(counts, [10; 9]);
    }

    #[test]
    fn symbol_scale_maps_species_and_respects_filled_outlined_domain_and_range() {
        use brightfield_spec::ast::{Component, Mark};
        use brightfield_spec::layout::Symbol;
        use brightfield_spec::{parse_spec, Format};

        let first = |yaml: &str| {
            let parsed = parse_spec(yaml, Format::Yaml).expect("parse");
            let Some(Component::Plot(plot)) = parsed.spec.root else {
                panic!("expected plot");
            };
            let mark: Mark = match &plot.items[0] {
                Component::Mark(m) => m.clone(),
                _ => panic!("expected mark"),
            };
            ChannelMap::from_mark_in_spec(&mark, Some(&plot), &parsed.spec.params)
        };

        let batch = RecordBatch::try_from_iter([
            ("x", Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0])) as _),
            ("y", Arc::new(Float64Array::from(vec![4.0, 5.0, 6.0])) as _),
            (
                "species",
                Arc::new(StringArray::from(vec!["Gentoo", "Adelie", "Chinstrap"])) as _,
            ),
        ])
        .unwrap();

        let stroked_cm = first(
            "plot:\n  - mark: dot\n    data: { from: penguins }\n    x: x\n    y: y\n    stroke: species\n    symbol: species\n",
        );
        let stroked_scales = infer_scales(&batch, &stroked_cm, (0.0, 100.0), (100.0, 0.0));
        match stroked_scales.get(Channel::Symbol) {
            Some(Scale::Symbol {
                categories,
                range,
                filled,
                ..
            }) => {
                assert_eq!(categories, &["Adelie", "Chinstrap", "Gentoo"]);
                assert_eq!(range, &Symbol::OUTLINED);
                assert!(!filled);
            }
            other => panic!("expected outlined Scale::Symbol, got {other:?}"),
        }

        let filled_cm = first(
            "plot:\n  - mark: dot\n    data: { from: penguins }\n    x: x\n    y: y\n    fill: species\n    symbol: species\nsymbolDomain: [Gentoo, Adelie, Chinstrap]\nsymbolRange: [star, plus]\n",
        );
        let filled_scales = infer_scales(&batch, &filled_cm, (0.0, 100.0), (100.0, 0.0));
        assert_eq!(
            filled_scales
                .get(Channel::Symbol)
                .and_then(|s| s.map_symbol("Gentoo")),
            Some(Symbol::Star)
        );
        assert_eq!(
            filled_scales
                .get(Channel::Symbol)
                .and_then(|s| s.map_symbol("Adelie")),
            Some(Symbol::Plus)
        );
        assert_eq!(
            filled_scales
                .get(Channel::Symbol)
                .and_then(|s| s.map_symbol("Chinstrap")),
            Some(Symbol::Star)
        );

        let mut scene = Scene::new();
        DotRenderer::default().render(&mut scene, &batch, &filled_cm, &filled_scales, None);
        assert!(!scene.encoding().path_data.is_empty());

        // `circle` forces circles even if `symbol` is set.
        let circle_placed =
            super::placed_dots(super::DotAxis::Xy, true, &batch, &filled_cm, &filled_scales)
                .expect("placed");
        assert!(circle_placed.iter().all(|d| d.symbol == Symbol::Circle));
    }

    #[test]
    fn stroke_only_symbols_draw_with_fill_or_stroke() {
        use brightfield_spec::layout::{MarkStyle, Symbol, SymbolOrColumn};

        let batch = RecordBatch::try_from_iter([
            ("x", Arc::new(Float64Array::from(vec![5.0])) as _),
            ("y", Arc::new(Float64Array::from(vec![5.0])) as _),
        ])
        .unwrap();
        for sym in [Symbol::Asterisk, Symbol::Plus, Symbol::Times] {
            for (fill, stroke) in [
                (Some(peniko::Color::from_rgb8(0x46, 0x82, 0xb4)), None),
                (None, Some(peniko::Color::from_rgb8(0xdc, 0x14, 0x3c))),
                (
                    Some(peniko::Color::from_rgb8(0x46, 0x82, 0xb4)),
                    Some(peniko::Color::from_rgb8(0xdc, 0x14, 0x3c)),
                ),
            ] {
                let mut cm = ChannelMap::new();
                cm.insert(Channel::X, "x".into());
                cm.insert(Channel::Y, "y".into());
                if let Some(c) = fill {
                    cm.insert_colour(Channel::Fill, c);
                }
                if let Some(c) = stroke {
                    cm.insert_colour(Channel::Stroke, c);
                }
                cm.set_style(MarkStyle {
                    symbol: Some(SymbolOrColumn::Constant(sym)),
                    ..MarkStyle::default()
                });
                let scales = infer_scales(&batch, &cm, (0.0, 100.0), (100.0, 0.0));
                let mut scene = Scene::new();
                DotRenderer::default().render(&mut scene, &batch, &cm, &scales, None);
                assert!(!scene.encoding().path_data.is_empty(), "{sym:?}");
            }
        }
    }

    #[test]
    fn dot_x_and_dot_y_default_to_middle_and_snap_interval_and_rotate_column() {
        use arrow::array::Date32Array;
        use brightfield_spec::layout::{
            Interval, MarkStyle, NumberOrColumn, Symbol, SymbolOrColumn, TimeIntervalUnit,
        };

        let batch = RecordBatch::try_from_iter([
            ("x", Arc::new(Float64Array::from(vec![1.5, 3.8])) as _),
            ("y", Arc::new(Float64Array::from(vec![1.5, 3.8])) as _),
            ("deg", Arc::new(Float64Array::from(vec![15.0, 60.0])) as _),
        ])
        .unwrap();
        // `dotX` without `y` leaves `x` untouched and defaults `y` to frame middle (50).
        let mut cm_default = ChannelMap::new();
        cm_default.insert(Channel::X, "x".into());
        cm_default.set_style(MarkStyle {
            interval: Some(Interval::Number(2.0)),
            symbol: Some(SymbolOrColumn::Constant(Symbol::Triangle)),
            rotate: Some(NumberOrColumn::Column("deg".into())),
            ..MarkStyle::default()
        });
        let mut scales = infer_scales(&batch, &cm_default, (0.0, 100.0), (100.0, 0.0));
        scales.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 10.0,
                range_start: 0.0,
                range_end: 100.0,
                tuning: Default::default(),
            },
        );
        scales.insert(
            Channel::Y,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 10.0,
                range_start: 100.0,
                range_end: 0.0,
                tuning: Default::default(),
            },
        );
        scales.set_plot_frame((0.0, 100.0, 20.0, 80.0));

        let dots = super::placed_dots(super::DotAxis::X, false, &batch, &cm_default, &scales)
            .expect("dotX placed");
        assert_eq!(dots.len(), 2);
        assert!((dots[0].x - 15.0).abs() < 1e-6);
        assert!((dots[1].x - 38.0).abs() < 1e-6);
        assert!((dots[0].y - 50.0).abs() < 1e-6);
        assert_eq!((dots[0].rotate_deg, dots[1].rotate_deg), (15.0, 60.0));

        // `dotX` with `y` bound snaps `y` to the interval midpoint (1.5 -> 1.0, 3.8 -> 3.0)
        // and leaves `x` alone.
        let mut cm_x = cm_default.clone();
        cm_x.insert(Channel::Y, "y".into());
        let dots_x = super::placed_dots(super::DotAxis::X, false, &batch, &cm_x, &scales)
            .expect("dotX placed");
        assert!((dots_x[0].x - 15.0).abs() < 1e-6);
        assert!((dots_x[1].x - 38.0).abs() < 1e-6);
        assert!((dots_x[0].y - 90.0).abs() < 1e-6);
        assert!((dots_x[1].y - 70.0).abs() < 1e-6);

        // Literal `dotX` with `x: 3.7, y: 1.5, interval: 2` draws at `x = 3.7, y = 1.0`.
        let mut cm_lit = ChannelMap::new();
        cm_lit.insert_literal(Channel::X, 3.7);
        cm_lit.insert_literal(Channel::Y, 1.5);
        cm_lit.set_style(MarkStyle {
            interval: Some(Interval::Number(2.0)),
            ..MarkStyle::default()
        });
        let dots_lit = super::placed_dots(super::DotAxis::X, false, &batch, &cm_lit, &scales)
            .expect("literal dotX placed");
        assert!((dots_lit[0].x - 37.0).abs() < 1e-6);
        assert!((dots_lit[0].y - 90.0).abs() < 1e-6);

        // Temporal `y` on `dotX` with `interval: day` snaps `ts` to day midpoint without dropping dots.
        let day0 = 19_723; // 2024-01-01
        let day1 = 19_724; // 2024-01-02
        let us_per_day = 86_400_i64 * 1_000_000;
        let t_batch = RecordBatch::try_from_iter([
            ("amount", Arc::new(Float64Array::from(vec![3.0, 7.0])) as _),
            ("ts", Arc::new(Date32Array::from(vec![day0, day1])) as _),
        ])
        .unwrap();
        let mut cm_t = ChannelMap::new();
        cm_t.insert(Channel::X, "amount".into());
        cm_t.insert(Channel::Y, "ts".into());
        cm_t.set_style(MarkStyle {
            interval: Some(Interval::Time {
                unit: TimeIntervalUnit::Day,
                count: 1,
            }),
            ..MarkStyle::default()
        });
        let mut scales_t = ScaleSet::new();
        scales_t.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 10.0,
                range_start: 0.0,
                range_end: 100.0,
                tuning: Default::default(),
            },
        );
        scales_t.insert(
            Channel::Y,
            Scale::Time {
                domain_min_us: day0 as i64 * us_per_day,
                domain_max_us: (day1 + 1) as i64 * us_per_day,
                range_start: 100.0,
                range_end: 0.0,
                tuning: Default::default(),
            },
        );
        let dots_t = super::placed_dots(super::DotAxis::X, false, &t_batch, &cm_t, &scales_t)
            .expect("temporal dotX placed");
        assert_eq!(dots_t.len(), 2);
        assert!((dots_t[0].x - 30.0).abs() < 1e-6);
        assert!((dots_t[1].x - 70.0).abs() < 1e-6);
        // Noon on day 0 is 1/4 of the 2-day span (y = 75); noon on day 1 is 3/4 (y = 25).
        assert!((dots_t[0].y - 75.0).abs() < 1e-6);
        assert!((dots_t[1].y - 25.0).abs() < 1e-6);

        // `dotY` leaves `y` untouched and snaps `x` to the interval midpoint (1.5 -> 1.0, 3.8 -> 3.0).
        let mut cm_y = ChannelMap::new();
        cm_y.insert(Channel::X, "x".into());
        cm_y.insert(Channel::Y, "y".into());
        cm_y.set_style(MarkStyle {
            interval: Some(Interval::Number(2.0)),
            ..MarkStyle::default()
        });
        let mut scales_y = infer_scales(&batch, &cm_y, (10.0, 90.0), (100.0, 0.0));
        scales_y.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 10.0,
                range_start: 0.0,
                range_end: 100.0,
                tuning: Default::default(),
            },
        );
        scales_y.insert(
            Channel::Y,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 10.0,
                range_start: 100.0,
                range_end: 0.0,
                tuning: Default::default(),
            },
        );
        scales_y.set_plot_frame((10.0, 90.0, 0.0, 100.0));
        let dots_y = super::placed_dots(super::DotAxis::Y, false, &batch, &cm_y, &scales_y)
            .expect("dotY placed");
        assert!((dots_y[0].x - 10.0).abs() < 1e-6);
        assert!((dots_y[1].x - 30.0).abs() < 1e-6);
        assert!((dots_y[0].y - 85.0).abs() < 1e-6);
        assert!((dots_y[1].y - 62.0).abs() < 1e-6);
    }

    #[test]
    fn dot_x_and_dot_y_interval_widen_axis_domain_and_leave_xy_untouched() {
        use brightfield_spec::layout::{Interval, MarkStyle};

        let batch = RecordBatch::try_from_iter([
            (
                "x",
                Arc::new(Float64Array::from(vec![1.5, 3.8])) as arrow::array::ArrayRef,
            ),
            (
                "y",
                Arc::new(Float64Array::from(vec![1.5, 3.8])) as arrow::array::ArrayRef,
            ),
        ])
        .expect("batch");
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".into());
        cm.insert(Channel::Y, "y".into());
        cm.set_style(MarkStyle {
            interval: Some(Interval::Number(2.0)),
            ..MarkStyle::default()
        });
        let mut scales_x = infer_scales(&batch, &cm, (10.0, 110.0), (80.0, 20.0));
        scales_x.set_plot_frame((10.0, 110.0, 20.0, 80.0));
        super::DotRenderer {
            axis: super::DotAxis::X,
            ..super::DotRenderer::default()
        }
        .augment_scales(&mut scales_x, &batch, &cm, (10.0, 110.0), (80.0, 20.0));
        assert_eq!(scales_x.get(Channel::X).unwrap().domain_min(), Some(1.5));
        assert_eq!(scales_x.get(Channel::X).unwrap().domain_max(), Some(3.8));
        assert_eq!(scales_x.get(Channel::Y).unwrap().domain_min(), Some(0.0));
        assert_eq!(scales_x.get(Channel::Y).unwrap().domain_max(), Some(4.0));
        let dots_x = super::placed_dots(super::DotAxis::X, false, &batch, &cm, &scales_x)
            .expect("dotX placed");
        assert!(dots_x.iter().all(|d| (20.0..=80.0).contains(&d.y)));

        let mut scales_y = infer_scales(&batch, &cm, (10.0, 110.0), (80.0, 20.0));
        scales_y.set_plot_frame((10.0, 110.0, 20.0, 80.0));
        super::DotRenderer {
            axis: super::DotAxis::Y,
            ..super::DotRenderer::default()
        }
        .augment_scales(&mut scales_y, &batch, &cm, (10.0, 110.0), (80.0, 20.0));
        assert_eq!(scales_y.get(Channel::X).unwrap().domain_min(), Some(0.0));
        assert_eq!(scales_y.get(Channel::X).unwrap().domain_max(), Some(4.0));
        assert_eq!(scales_y.get(Channel::Y).unwrap().domain_min(), Some(1.5));
        assert_eq!(scales_y.get(Channel::Y).unwrap().domain_max(), Some(3.8));

        let mut scales_xy = infer_scales(&batch, &cm, (10.0, 110.0), (80.0, 20.0));
        super::DotRenderer::default().augment_scales(
            &mut scales_xy,
            &batch,
            &cm,
            (10.0, 110.0),
            (80.0, 20.0),
        );
        assert_eq!(scales_xy.get(Channel::X).unwrap().domain_min(), Some(1.5));
        assert_eq!(scales_xy.get(Channel::X).unwrap().domain_max(), Some(3.8));
        assert_eq!(scales_xy.get(Channel::Y).unwrap().domain_min(), Some(1.5));
        assert_eq!(scales_xy.get(Channel::Y).unwrap().domain_max(), Some(3.8));
    }
}
