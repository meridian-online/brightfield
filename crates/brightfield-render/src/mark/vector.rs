//! `vector`, `vectorX`, `vectorY` and `spike`: an arrow or a spike at each row,
//! turned and sized by it; and `hexagon`, a dot in the shape of one.

use arrow::record_batch::RecordBatch;
use kurbo::{Affine, BezPath};
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::scale::ScaleSet;

use super::specialist::{places, Colouring, Defaults, Ink, Numbers, RowShape};
use super::{column_as_f64, HighlightState, MarkRenderer};

/// Half the width of a vector's head or a spike's base, in pixels, when `r` is
/// not written. An arrow's head is in proportion to its length: at this radius
/// its wings are a fifth of it.
const RADIUS: f64 = 3.5;

/// A vector's length in pixels when `length` is not written, and that of the
/// middle row when it names a column.
const LENGTH: f64 = 12.0;

/// The longest a row of a `length` column is drawn, in pixels.
const LONGEST: f64 = 60.0;

/// What is drawn at each row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VectorShape {
    /// A line with an open head at its end.
    Arrow,
    /// A triangle on a flat base, its base left open.
    Spike,
}

impl VectorShape {
    /// The shape pointing up from the origin, `length` long.
    #[must_use]
    pub fn path(self, length: f64, r: f64) -> BezPath {
        let mut path = BezPath::new();
        match self {
            Self::Arrow => {
                let wing = length * r / (RADIUS * 5.0);
                path.move_to((0.0, 0.0));
                path.line_to((0.0, -length));
                path.move_to((-wing, wing - length));
                path.line_to((0.0, -length));
                path.line_to((wing, wing - length));
            }
            Self::Spike => {
                path.move_to((-r, 0.0));
                path.line_to((0.0, -length));
                path.line_to((r, 0.0));
            }
        }
        path
    }
}

/// How many pixels long one unit of a `length` column is: the middle value is
/// [`LENGTH`] long, and the unit is shortened when the greatest would pass
/// [`LONGEST`]. This is Observable Plot's default length scale. `None` for a
/// column with no number in it.
#[must_use]
pub fn length_unit(values: &[Option<f64>]) -> Option<f64> {
    let mut sizes: Vec<f64> = values
        .iter()
        .flatten()
        .filter(|v| v.is_finite())
        .map(|v| v.abs())
        .collect();
    sizes.sort_by(f64::total_cmp);
    let n = sizes.len();
    let middle = match n {
        0 => return None,
        n if n % 2 == 1 => sizes[n / 2],
        n => (sizes[n / 2 - 1] + sizes[n / 2]) / 2.0,
    };
    // The greatest by sign and not by size, as Plot takes it: a length below
    // zero may be drawn past the longest.
    let greatest = values
        .iter()
        .flatten()
        .copied()
        .filter(|v| v.is_finite())
        .fold(0.0, f64::max);
    // A column that is mostly zeros has no middle to measure by, so its
    // greatest value takes the longest length.
    let mut unit = if middle > 0.0 {
        LENGTH / middle
    } else {
        f64::INFINITY
    };
    if greatest * unit > LONGEST {
        unit = LONGEST / greatest;
    }
    unit.is_finite().then_some(unit)
}

/// Where a shape `length` long is drawn: turned clockwise by `degrees` about
/// `place`, which its `anchor` names the start, the middle or the end of.
#[must_use]
pub fn vector_placement(place: (f64, f64), degrees: f64, anchor: &str, length: f64) -> Affine {
    let back = match anchor {
        "start" => 0.0,
        "end" => length,
        _ => length / 2.0,
    };
    Affine::translate(place) * Affine::rotate(degrees.to_radians()) * Affine::translate((0.0, back))
}

/// Draws [`VectorShape`]s.
pub struct VectorRenderer {
    /// Whether the mark is a `spike`, whose shape, anchor and ink differ from a
    /// vector's where the file does not write them.
    pub spike: bool,
    /// The plot's colours.
    pub colouring: Colouring,
}

impl MarkRenderer for VectorRenderer {
    fn ramp_channels(&self) -> &'static [Channel] {
        Colouring::RAMPS
    }

    fn augment_scales(
        &self,
        scales: &mut ScaleSet,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        x_range: (f64, f64),
        y_range: (f64, f64),
    ) {
        self.colouring
            .augment(scales, batch, channel_map, x_range, y_range);
    }

    fn suppresses_frame(&self, channel_map: &ChannelMap) -> bool {
        channel_map.projection().is_some()
    }

    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        highlight: Option<&HighlightState>,
    ) {
        let ink = Ink::of(
            batch,
            channel_map,
            scales,
            highlight,
            &Defaults {
                fill: Some(self.spike),
                stroke: true,
                round: true,
                stroke_width: if self.spike { 1.0 } else { 1.5 },
                fill_opacity: if self.spike { 0.3 } else { 1.0 },
                stroke_opacity: 1.0,
            },
        );
        for shape in vectors(self.spike, batch, channel_map, scales).1 {
            ink.paint(scene, &shape.path, shape.at, shape.row);
        }
    }
}

/// The shape a vector mark draws, and one of them for each row it places.
pub(super) fn vectors(
    spike: bool,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> (VectorShape, Vec<RowShape>) {
    let options = channel_map.specialist();
    let shape = match options.text("shape") {
        Some("arrow") => VectorShape::Arrow,
        Some("spike") => VectorShape::Spike,
        _ if spike => VectorShape::Spike,
        _ => VectorShape::Arrow,
    };
    let anchor = options
        .text("anchor")
        .unwrap_or(if spike { "start" } else { "middle" });
    let r = channel_map.literal(Channel::R).unwrap_or(RADIUS);
    let length = match options.numbers("length", batch) {
        Some(Numbers::Column(values)) if !options.length_in_pixels() => {
            let unit = options.held_length_unit().or_else(|| length_unit(&values));
            Numbers::Column(values.into_iter().map(|v| Some(v? * unit?)).collect())
        }
        Some(constant) => constant,
        None => Numbers::Constant(LENGTH),
    };
    let rotate = options
        .numbers("rotate", batch)
        .unwrap_or(Numbers::Constant(0.0));
    let drawn = places(batch, channel_map, scales)
        .into_iter()
        .enumerate()
        .filter_map(|(row, place)| {
            let length = length.at(row)?;
            Some(RowShape {
                row,
                path: shape.path(length, r),
                at: vector_placement(place?, rotate.at(row)?, anchor, length),
            })
        })
        .collect();
    (shape, drawn)
}

/// The hexagon Observable Plot draws for a dot of radius `r`, standing on a
/// corner, its flat sides `r` from the middle.
#[must_use]
pub fn hexagon(r: f64) -> BezPath {
    let tall = r * 2.0 / 3.0_f64.sqrt();
    let mut path = BezPath::new();
    path.move_to((0.0, tall));
    for corner in [
        (r, tall / 2.0),
        (r, -tall / 2.0),
        (0.0, -tall),
        (-r, -tall / 2.0),
        (-r, tall / 2.0),
    ] {
        path.line_to(corner);
    }
    path.close_path();
    path
}

/// Draws the `hexagon` mark: a dot whose shape is [`hexagon`].
pub struct HexagonRenderer {
    /// The plot's colours.
    pub colouring: Colouring,
}

/// A hexagon's radius in pixels when `r` is not written, as a Plot dot's is.
const HEXAGON_RADIUS: f64 = 3.0;

impl MarkRenderer for HexagonRenderer {
    fn ramp_channels(&self) -> &'static [Channel] {
        Colouring::RAMPS
    }

    fn augment_scales(
        &self,
        scales: &mut ScaleSet,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        x_range: (f64, f64),
        y_range: (f64, f64),
    ) {
        self.colouring
            .augment(scales, batch, channel_map, x_range, y_range);
    }

    fn suppresses_frame(&self, channel_map: &ChannelMap) -> bool {
        channel_map.projection().is_some()
    }

    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        highlight: Option<&HighlightState>,
    ) {
        let ink = Ink::of(
            batch,
            channel_map,
            scales,
            highlight,
            &Defaults {
                fill: Some(false),
                stroke: true,
                round: false,
                stroke_width: 1.5,
                fill_opacity: 1.0,
                stroke_opacity: 1.0,
            },
        );
        for shape in hexagons(batch, channel_map, scales) {
            ink.paint(scene, &shape.path, shape.at, shape.row);
        }
    }
}

/// The hexagon of each row that has one, in the order they are drawn.
pub(super) fn hexagons(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Vec<RowShape> {
    let radii = match (channel_map.get(Channel::R), scales.get(Channel::R)) {
        (Some(column), Some(scale)) => Numbers::Column(
            column_as_f64(batch, column)
                .unwrap_or_default()
                .into_iter()
                .map(|v| v.map(|v| scale.map_f64(v)))
                .collect(),
        ),
        _ => Numbers::Constant(channel_map.literal(Channel::R).unwrap_or(HEXAGON_RADIUS)),
    };
    let turn = channel_map
        .specialist()
        .numbers("rotate", batch)
        .unwrap_or(Numbers::Constant(0.0));
    let mut drawn: Vec<(usize, (f64, f64), f64)> = places(batch, channel_map, scales)
        .into_iter()
        .enumerate()
        .filter_map(|(row, place)| Some((row, place?, radii.at(row).filter(|r| *r > 0.0)?)))
        .collect();
    if matches!(radii, Numbers::Column(_)) {
        // The largest first, so a small one is not hidden under it.
        drawn.sort_by(|a, b| b.2.total_cmp(&a.2));
    }
    drawn
        .into_iter()
        .filter_map(|(row, place, r)| {
            Some(RowShape {
                row,
                path: hexagon(r),
                at: Affine::translate(place) * Affine::rotate(turn.at(row)?.to_radians()),
            })
        })
        .collect()
}
