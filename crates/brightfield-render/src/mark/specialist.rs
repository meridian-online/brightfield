//! What the specialist marks (vectors, images, waffles, the Delaunay family)
//! share: the options only they read, where a row is placed, and the ink it is
//! painted in.

use std::collections::HashMap;
use std::sync::Arc;

use arrow::record_batch::RecordBatch;
use brightfield_spec::ast::{Mark, ParamNode, SpecValue, ValueOrParamRef};
use brightfield_spec::layout::{density_option_takes, grid_defaults, GridDefaults};
use brightfield_spec::vocab::MarkKind;
use indexmap::IndexMap;
use kurbo::{Affine, BezPath, Cap, Join, Rect, Stroke};
use peniko::Color;
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::paint::{Paint, Picture};
use crate::scale::{ColourScale, Scale, ScaleSet, SequentialScheme};

use super::density_curve::HeldCurves;
use super::dot::{fit_to_frame, DotRenderer};
use super::image::Pictures;
use super::pixel_grid::HeldGrids;
use super::{
    apply_highlight, column_as_f64, position_keys, resolve_position, scale_alpha, CategoryColumn,
    HighlightState,
};

/// The options these marks read that no [`Channel`] carries.
const OPTIONS: &[&str] = &[
    "anchor",
    "bandwidth",
    "curve",
    "filter",
    "frameAnchor",
    "gap",
    "height",
    "imageRendering",
    "interpolate",
    "length",
    "marker",
    "markerEnd",
    "markerMid",
    "markerStart",
    "multiple",
    "normalize",
    "offset",
    "order",
    "pad",
    "pixelSize",
    "preserveAspectRatio",
    "r",
    "reverse",
    "rotate",
    "round",
    "rx",
    "ry",
    "select",
    "shape",
    "sort",
    "src",
    "stack",
    "symbol",
    "tension",
    "type",
    "unit",
    "width",
    "z",
];

/// The options a specialist mark wrote, each `$param` already replaced by the
/// value it holds.
#[derive(Debug, Clone, Default)]
pub struct SpecialistOptions {
    values: HashMap<&'static str, SpecValue>,
    /// The options given through a `$param` that holds nothing they take. The
    /// query cannot tell them from the others, so the mark is still drawn as
    /// one that writes them, by its own defaults.
    empty: Vec<&'static str>,
    length_unit: Option<f64>,
    length_in_pixels: bool,
    plot_has_scheme: bool,
    pictures: Option<Arc<Pictures>>,
    grid: Option<GridDefaults>,
    held: HeldGrids,
    held_curves: HeldCurves,
}

/// Whether marks of `kind` read [`SpecialistOptions`]: the specialist marks, and
/// the densities, whose cells and curves the same options size.
#[must_use]
pub fn reads_specialist_options(kind: MarkKind) -> bool {
    use MarkKind as M;
    is_specialist(kind)
        || matches!(
            kind,
            M::Raster
                | M::Heatmap
                | M::Contour
                | M::Density
                | M::DensityX
                | M::DensityY
                | M::Hexbin
        )
}

/// Whether marks of `kind` are drawn from [`SpecialistOptions`] alone.
#[must_use]
pub fn is_specialist(kind: MarkKind) -> bool {
    use MarkKind as M;
    matches!(
        kind,
        M::WaffleX
            | M::WaffleY
            | M::Vector
            | M::VectorX
            | M::VectorY
            | M::Spike
            | M::Image
            | M::Voronoi
            | M::VoronoiMesh
            | M::DelaunayMesh
            | M::DelaunayLink
            | M::Hull
            | M::Hexagon
            | M::DenseLine
            | M::RasterTile
            | M::Sphere
            | M::Graticule
    )
}

impl SpecialistOptions {
    /// The options `mark` wrote, read through `params`. A `$param` that holds
    /// no value, and a value the mark does not take, read as an option that was
    /// not written.
    #[must_use]
    pub fn of(mark: &Mark, params: &IndexMap<String, ParamNode>) -> Self {
        let takes = |key: &str, value: &SpecValue| {
            density_option_takes(mark.kind, key, value) != Some(false)
        };
        let mut empty = Vec::new();
        let values = OPTIONS
            .iter()
            .filter_map(|&key| {
                // The parser lifts a `$param` to `ValueOrParamRef::Param` for
                // the keys it lists, and holds it as a value for the others.
                let value = match mark.options.get(key)? {
                    // A calculated option is a column of the mark's own rows.
                    ValueOrParamRef::Value(SpecValue::Transform(_)) => {
                        let column = brightfield_spec::transform::computed_column(key);
                        return Some((key, SpecValue::String(column)));
                    }
                    ValueOrParamRef::Param(p) | ValueOrParamRef::Value(SpecValue::Param(p)) => {
                        match params.get(&p.0) {
                            Some(ParamNode::Value(v)) if takes(key, v) => v,
                            _ => {
                                empty.push(key);
                                return None;
                            }
                        }
                    }
                    ValueOrParamRef::Value(v) => v,
                };
                takes(key, value).then(|| (key, value.clone()))
            })
            .collect();
        Self {
            values,
            empty,
            length_unit: None,
            length_in_pixels: false,
            plot_has_scheme: false,
            pictures: None,
            grid: grid_defaults(mark.kind),
            held: HeldGrids::default(),
            held_curves: HeldCurves::default(),
        }
    }

    /// What a `raster`, `heatmap`, `contour` or `density` takes for a grid
    /// option it does not write. `None` for any other mark.
    pub(super) fn grid(&self) -> Option<GridDefaults> {
        self.grid
    }

    /// The grids worked out for this mark's scales and not drawn yet.
    pub(super) fn held(&self) -> &HeldGrids {
        &self.held
    }

    /// The curves worked out for this mark.
    pub(super) fn held_curves(&self) -> &HeldCurves {
        &self.held_curves
    }

    /// What the option holds.
    pub(super) fn value(&self, key: &str) -> Option<&SpecValue> {
        self.values.get(key)
    }

    /// Whether the option was written with a value the mark takes, or through a
    /// `$param`, whatever that holds.
    pub(super) fn wrote(&self, key: &str) -> bool {
        self.values.contains_key(key) || self.empty.contains(&key)
    }

    /// Whether `key` was written to do something: with a value the mark takes that
    /// is not zero, `none` or nothing. Nor is `linear` one: beside a summary of
    /// each cell's rows, `idle_density_options` names it from the file alone.
    #[must_use]
    pub fn asks(&self, key: &str) -> bool {
        self.values.get(key).is_some_and(|value| match value {
            SpecValue::Null | SpecValue::Integer(0) => false,
            SpecValue::Float(n) => *n != 0.0,
            SpecValue::String(word) => !["none", "linear"]
                .iter()
                .any(|idle| word.eq_ignore_ascii_case(idle)),
            _ => true,
        })
    }

    /// The smoothing in pixels: the one written, or the mark's own.
    pub(super) fn bandwidth(&self) -> f64 {
        self.number("bandwidth")
            .unwrap_or_else(|| self.grid.map_or(0.0, |grid| grid.bandwidth))
    }

    /// Each option written that these marks read, with its value.
    pub fn written(&self) -> impl Iterator<Item = (&'static str, &SpecValue)> {
        self.values.iter().map(|(key, value)| (*key, value))
    }

    /// Hand an `image` mark the pictures read so far.
    pub fn set_pictures(&mut self, pictures: Arc<Pictures>) {
        self.pictures = Some(pictures);
    }

    /// The pictures an `image` mark draws from.
    pub(super) fn pictures(&self) -> Option<&Pictures> {
        self.pictures.as_deref()
    }

    /// Say whether the mark's plot writes `lengthScale: identity`, so a `length`
    /// column holds pixels.
    pub fn set_length_in_pixels(&mut self, on: bool) {
        self.length_in_pixels = on;
    }

    /// Whether a `length` column holds pixels.
    pub(super) fn length_in_pixels(&self) -> bool {
        self.length_in_pixels
    }

    /// Say whether the mark's plot names a `colorScheme`.
    pub fn set_plot_has_scheme(&mut self, has: bool) {
        self.plot_has_scheme = has;
    }

    /// Whether the mark's plot names a `colorScheme`.
    pub(super) fn plot_has_scheme(&self) -> bool {
        self.plot_has_scheme
    }

    /// Hold the scale of a `length` column to every row of `batch`, for a layer
    /// drawn a panel at a time, so a length means the same in each.
    pub(super) fn hold_length(&mut self, batch: &RecordBatch) {
        if let Some(Numbers::Column(values)) = self.numbers("length", batch) {
            self.length_unit = super::vector::length_unit(&values);
        }
    }

    /// The scale [`Self::hold_length`] held, if any.
    pub(super) fn held_length_unit(&self) -> Option<f64> {
        self.length_unit
    }

    /// The option as a constant number.
    pub(super) fn number(&self, key: &str) -> Option<f64> {
        match self.values.get(key)? {
            #[allow(clippy::cast_precision_loss)]
            SpecValue::Integer(i) => Some(*i as f64),
            SpecValue::Float(f) if f.is_finite() => Some(*f),
            _ => None,
        }
    }

    /// The option as a word: a keyword, a column's name or an address.
    pub(super) fn text(&self, key: &str) -> Option<&str> {
        match self.values.get(key)? {
            SpecValue::String(s) => Some(s),
            _ => None,
        }
    }

    /// Whether the option is written `true`.
    pub(super) fn is_on(&self, key: &str) -> bool {
        matches!(self.values.get(key), Some(SpecValue::Bool(true)))
    }

    /// The option as a number for each row: a constant or a column of `batch`.
    /// `None` when it is not written, or names no number column.
    pub(super) fn numbers(&self, key: &str, batch: &RecordBatch) -> Option<Numbers> {
        self.number(key)
            .map(Numbers::Constant)
            .or_else(|| column_as_f64(batch, self.text(key)?).map(Numbers::Column))
    }
}

/// A number for each row.
pub(super) enum Numbers {
    Constant(f64),
    Column(Vec<Option<f64>>),
}

impl Numbers {
    /// The number at `row`; `None` where a column is empty there.
    pub(super) fn at(&self, row: usize) -> Option<f64> {
        match self {
            Self::Constant(v) => Some(*v),
            Self::Column(v) => v.get(row).copied().flatten().filter(|v| v.is_finite()),
        }
    }
}

/// The rectangle the plot's x and y axes run over: its frame. An axis with no
/// scale, because no layer names a column on it, takes the plot's own pixels.
/// `None` when there are neither.
pub(super) fn frame(scales: &ScaleSet) -> Option<Rect> {
    let plot = scales.plot_frame();
    let run = |channel: Channel, own: Option<(f64, f64)>| scales.axis_run(channel).or(own);
    let (x0, x1) = run(Channel::X, plot.map(|(left, right, _, _)| (left, right)))?;
    let (y0, y1) = run(Channel::Y, plot.map(|(_, _, top, bottom)| (bottom, top)))?;
    Some(Rect::from_points((x0, y0), (x1, y1)))
}

/// The point of `frame` a `frameAnchor` names; its middle when none is written.
pub(super) fn frame_anchor(frame: Rect, anchor: Option<&str>) -> (f64, f64) {
    let anchor = anchor.unwrap_or("middle").to_ascii_lowercase();
    let x = if anchor.ends_with("left") {
        frame.x0
    } else if anchor.ends_with("right") {
        frame.x1
    } else {
        frame.center().x
    };
    let y = if anchor.starts_with("top") {
        frame.y0
    } else if anchor.starts_with("bottom") {
        frame.y1
    } else {
        frame.center().y
    };
    (x, y)
}

/// A shape a mark draws for a row: its outline and where that is put. The mark
/// paints it and a click is tested against it, so the two are one list.
pub(super) struct RowShape {
    pub row: usize,
    pub path: BezPath,
    pub at: Affine,
}

impl RowShape {
    /// The outline in the plot's pixels.
    pub(super) fn placed(&self) -> BezPath {
        self.at * self.path.clone()
    }
}

/// Where each row is placed, in pixels, through the plot's projection when it
/// has one. A channel the mark does not write sits at its `frameAnchor`. `None`
/// for a row with no place: a missing value, or a coordinate the projection
/// does not show. `dx` and `dy` move what is drawn there, and are the painter's.
pub(super) fn places(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Vec<Option<(f64, f64)>> {
    let rows = batch.num_rows();
    let Some(frame) = frame(scales) else {
        return vec![None; rows];
    };
    let anchor = frame_anchor(frame, channel_map.specialist().text("frameAnchor"));
    let x = Place::of(Channel::X, anchor.0, batch, channel_map, scales);
    let y = Place::of(Channel::Y, anchor.1, batch, channel_map, scales);
    (0..rows)
        .map(|i| {
            let (px, py) = match (channel_map.projection(), x.raw(i), y.raw(i)) {
                (Some(projection), Some(lon), Some(lat)) => {
                    let (u, v) = projection.project(lon, lat)?;
                    (
                        scales.get(Channel::X)?.map_f64(u),
                        scales.get(Channel::Y)?.map_f64(v),
                    )
                }
                _ => (x.pixel(i)?, y.pixel(i)?),
            };
            (px.is_finite() && py.is_finite()).then_some((px, py))
        })
        .collect()
}

/// Where one axis puts each row.
enum Place<'a> {
    Fixed(f64),
    Literal(f64, &'a Scale),
    Column {
        scale: &'a Scale,
        numbers: Option<Vec<Option<f64>>>,
        names: Option<Vec<Option<String>>>,
    },
    Nowhere,
}

impl<'a> Place<'a> {
    fn of(
        channel: Channel,
        anchor: f64,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &'a ScaleSet,
    ) -> Self {
        let scale = scales.get(channel);
        match (
            channel_map.get(channel),
            channel_map.literal(channel),
            scale,
        ) {
            (Some(column), _, Some(scale)) => Self::Column {
                scale,
                numbers: column_as_f64(batch, column),
                names: position_keys(batch, column, scale),
            },
            (None, Some(v), Some(scale)) => Self::Literal(v, scale),
            (None, None, _) => Self::Fixed(anchor),
            _ => Self::Nowhere,
        }
    }

    fn raw(&self, row: usize) -> Option<f64> {
        match self {
            Self::Literal(v, _) => Some(*v),
            Self::Column { numbers, .. } => numbers.as_ref()?.get(row).copied().flatten(),
            Self::Fixed(_) | Self::Nowhere => None,
        }
    }

    fn pixel(&self, row: usize) -> Option<f64> {
        match self {
            Self::Fixed(v) => Some(*v),
            Self::Literal(v, scale) => resolve_position(scale, Some(*v), None),
            Self::Column { scale, names, .. } => resolve_position(
                scale,
                self.raw(row),
                names.as_ref().and_then(|v| v[row].as_deref()),
            ),
            Self::Nowhere => None,
        }
    }
}

/// The rows of each `z` group that have a place, groups in the order their
/// first row comes; one group of all of them when `z` names no column.
pub(super) fn groups(
    batch: &RecordBatch,
    z: Option<&str>,
    places: &[Option<(f64, f64)>],
) -> Vec<Vec<usize>> {
    let keys = z.and_then(|column| super::column_as_labels(batch, column));
    let mut order: HashMap<Option<&str>, usize> = HashMap::new();
    let mut out: Vec<Vec<usize>> = Vec::new();
    for row in (0..places.len()).filter(|&i| places[i].is_some()) {
        let key = keys.as_ref().and_then(|k| k[row].as_deref());
        let group = *order.entry(key).or_insert_with(|| {
            out.push(Vec::new());
            out.len() - 1
        });
        out[group].push(row);
    }
    out
}

/// What a mark is painted in when its file does not say.
pub(super) struct Defaults {
    /// Whether it is filled; `None` for a mark that takes no fill, even
    /// when its file writes one.
    pub fill: Option<bool>,
    /// Whether it is outlined.
    pub stroke: bool,
    /// Whether its lines have round ends and corners.
    pub round: bool,
    pub stroke_width: f64,
    pub fill_opacity: f64,
    pub stroke_opacity: f64,
}

/// One of a mark's two colours, for each row.
enum Source<'a> {
    Constant(Color),
    Ramp {
        scale: &'a Scale,
        values: Vec<Option<f64>>,
        null: Color,
    },
    Names {
        column: &'a dyn arrow::array::Array,
        colours: CategoryColumn<'a>,
        null: Color,
        other: Color,
    },
}

impl<'a> Source<'a> {
    /// The colour written on `channel`, or `None` when it is not written or is
    /// written as `none`.
    fn of(
        channel: Channel,
        batch: &'a RecordBatch,
        channel_map: &ChannelMap,
        scales: &'a ScaleSet,
    ) -> Option<Self> {
        let ink = scales.ink();
        if let Some(colour) = channel_map.colour_in(channel, ink) {
            return (colour.components[3] > 0.0).then_some(Self::Constant(colour));
        }
        let name = channel_map.get(channel)?;
        let (Some(scale), Ok(at)) = (scales.get(channel), batch.schema().index_of(name)) else {
            return Some(Self::Constant(ink.mark_default));
        };
        let column = batch.column(at).as_ref();
        if let Some(colours) = CategoryColumn::of(scale, column) {
            return Some(Self::Names {
                column,
                colours,
                null: ink.null,
                other: ink.mark_default,
            });
        }
        Some(match column_as_f64(batch, name) {
            Some(values) => Self::Ramp {
                scale,
                values,
                null: ink.null,
            },
            None => Self::Constant(ink.mark_default),
        })
    }

    fn at(&self, row: usize) -> Color {
        match self {
            Self::Constant(colour) => *colour,
            Self::Ramp {
                scale,
                values,
                null,
            } => values
                .get(row)
                .copied()
                .flatten()
                .map_or(*null, |v| Color::new(scale.map_continuous(v))),
            Self::Names {
                column,
                colours,
                null,
                other,
            } => {
                if column.is_null(row) {
                    *null
                } else {
                    colours.colour(row).unwrap_or(*other)
                }
            }
        }
    }
}

/// The ink of a specialist mark: its fill and its outline, row by row.
pub(super) struct Ink<'a> {
    fill: Option<Source<'a>>,
    stroke: Option<Source<'a>>,
    /// How solid the mark is where the file does not say.
    fill_opacity: f32,
    stroke_opacity: f32,
    paint: Paint,
    highlight: Option<&'a HighlightState>,
}

impl<'a> Ink<'a> {
    /// As Observable Plot paints: a mark outlined by default loses its outline
    /// when the file writes a fill, and one filled by default loses its fill
    /// when the file writes an outline.
    pub(super) fn of(
        batch: &'a RecordBatch,
        channel_map: &ChannelMap,
        scales: &'a ScaleSet,
        highlight: Option<&'a HighlightState>,
        defaults: &Defaults,
    ) -> Self {
        let style = channel_map.style();
        let written = |channel: Channel| {
            channel_map.has(channel) || channel_map.colour_in(channel, scales.ink()).is_some()
        };
        let mut fill = defaults
            .fill
            .and_then(|_| Source::of(Channel::Fill, batch, channel_map, scales));
        let mut stroke = Source::of(Channel::Stroke, batch, channel_map, scales);
        let default = || Some(Source::Constant(scales.ink().mark_default));
        let (filled, outlined) = (fill.is_some(), stroke.is_some());
        let filled_by_default = defaults.fill == Some(true);
        if filled_by_default && !written(Channel::Fill) && (defaults.stroke || !outlined) {
            fill = default();
        }
        if defaults.stroke && !written(Channel::Stroke) && (filled_by_default || !filled) {
            stroke = default();
        }
        // A line with square corners is cut off at them, as Plot's miter limit
        // of 1 cuts it.
        let line = Stroke::new(defaults.stroke_width);
        let line = if defaults.round {
            line.with_caps(Cap::Round).with_join(Join::Round)
        } else {
            line.with_caps(Cap::Butt)
                .with_join(Join::Miter)
                .with_miter_limit(1.0)
        };
        #[allow(clippy::cast_possible_truncation)]
        let unless_written =
            |written: bool, default: f64| if written { 1.0 } else { default as f32 };
        Self {
            fill,
            stroke,
            fill_opacity: unless_written(style.fill_opacity.is_some(), defaults.fill_opacity),
            stroke_opacity: unless_written(style.stroke_opacity.is_some(), defaults.stroke_opacity),
            paint: Paint::of(channel_map, batch, line),
            highlight,
        }
    }

    fn colour(&self, source: &Source<'_>, solid: f32, row: usize) -> Color {
        scale_alpha(apply_highlight(source.at(row), row, self.highlight), solid)
    }

    /// The colour `row` is filled in, or `None` for a mark with no fill.
    pub(super) fn fill(&self, row: usize) -> Option<Color> {
        let fill = self.colour(self.fill.as_ref()?, self.fill_opacity, row);
        Some(self.paint.fill_colour(fill, row))
    }

    /// The move `dx` and `dy` ask for.
    pub(super) fn place(&self) -> Affine {
        self.paint.place()
    }

    /// Paint what follows as one picture, blended once with what is under it.
    /// End it with [`Paint::end_picture`].
    pub(super) fn begin_picture(&mut self, scene: &mut Scene, bounds: Rect) -> Picture {
        self.paint.begin_picture(scene, bounds)
    }

    /// This ink for use inside a picture already begun, which does the blending.
    pub(super) fn within_picture(mut self) -> Self {
        self.paint = self.paint.within_picture();
        self
    }

    /// Paint `path` in the ink of `row`, its fill and its outline.
    pub(super) fn paint(&self, scene: &mut Scene, path: &BezPath, at: Affine, row: usize) {
        if path.elements().is_empty() {
            return;
        }
        let stroke = self.stroke.as_ref().map(|stroke| {
            let colour = self.colour(stroke, self.stroke_opacity, row);
            (self.paint.stroke_colour(colour, row), self.paint.width(row))
        });
        self.paint
            .draw_inked(scene, &(at * path.clone()), self.fill(row), stroke);
    }
}

/// The plot's colour scheme and scale, which each of these marks paints a
/// number column along.
#[derive(Debug, Clone, Copy, Default)]
pub struct Colouring {
    /// The plot's `colorScheme`.
    pub scheme: SequentialScheme,
    /// The plot's `colorScale`.
    pub colour_scale: ColourScale,
}

impl Colouring {
    /// The channels [`Self::augment`] builds a ramp under.
    pub(super) const RAMPS: &'static [Channel] = &[Channel::Fill, Channel::Stroke];

    /// Build the ramps a number column on `fill` or `stroke` is painted along,
    /// and fit a projected plot's axes to the shape of its frame, as a dot's
    /// are.
    pub(super) fn augment(
        self,
        scales: &mut ScaleSet,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        x_range: (f64, f64),
        y_range: (f64, f64),
    ) {
        let Self {
            scheme,
            colour_scale,
        } = self;
        DotRenderer::augment_fill_ramp(scheme, colour_scale, scales, batch, channel_map);
        fit_to_frame(scales, channel_map, x_range, y_range);
        let Some(column) = channel_map.get(Channel::Stroke) else {
            return;
        };
        // The dot's ramp is a fill's. The stroke's is made by the same rule, on
        // a set of its own whose fill is this stroke.
        let mut as_fill = ChannelMap::new();
        as_fill.insert(Channel::Fill, column.to_string());
        let mut own = ScaleSet::in_ink(scales.ink());
        if let Some(scale) = scales.get(Channel::Stroke) {
            own.insert(Channel::Fill, scale.clone());
        }
        DotRenderer::augment_fill_ramp(scheme, colour_scale, &mut own, batch, &as_fill);
        if let Some(scale) = own.get(Channel::Fill) {
            scales.insert(Channel::Stroke, scale.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SpecialistOptions, OPTIONS};
    use brightfield_spec::ast::{Component, SpecValue};
    use brightfield_spec::{parse_spec, Format};

    /// A menu or a slider bound to any of the options reaches the mark. The
    /// parser holds a `$param` in one of two places, by the option's name.
    #[test]
    fn a_param_is_read_on_each_option() {
        for key in OPTIONS {
            let text = format!(
                "params: {{ p: 7 }}\nplot:\n  - mark: vector\n    data: {{ from: t }}\n    \
                 {key}: $p\n"
            );
            let spec = parse_spec(&text, Format::Yaml)
                .expect("the chart parses")
                .spec;
            let Some(Component::Plot(plot)) = &spec.root else {
                panic!("a plot");
            };
            let Component::Mark(mark) = &plot.items[0] else {
                panic!("a mark");
            };
            let read = SpecialistOptions::of(mark, &spec.params);
            assert_eq!(read.values.get(key), Some(&SpecValue::Integer(7)), "{key}");
        }
    }
}
