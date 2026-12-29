//! Paints a mark's shapes as its options ask: the one place opacity, stroke
//! width, dashes, blending, paint order and `dx`/`dy` become ink.
//!
//! A renderer works out a shape and its colours and hands them here, so an
//! option acts on each kind of mark the same way.

use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::{BlendMode, LineCap, LineJoin, MarkStyle, NumberOrColumn};
use kurbo::{Affine, Cap, Join, Rect, Shape, Stroke};
use peniko::{Color, Compose, Fill, Mix};
use vello::Scene;

use crate::channel::ChannelMap;
use crate::mark::{column_as_f64, scale_alpha, MarkOpacity};
use crate::marker::{Marker, MarkerShape};

/// A number for each row, or one for them all.
enum RowNumber {
    Constant(f64),
    Column(Vec<Option<f64>>),
}

impl RowNumber {
    fn of(option: Option<&NumberOrColumn>, batch: &RecordBatch) -> Option<Self> {
        Some(match option? {
            NumberOrColumn::Number(number) => Self::Constant(*number),
            NumberOrColumn::Column(column) => Self::Column(column_as_f64(batch, column)?),
        })
    }

    /// The number at `row`, or `None` where the column is empty.
    fn at(&self, row: usize) -> Option<f64> {
        match self {
            Self::Constant(number) => Some(*number),
            Self::Column(values) => values.get(row).copied().flatten().filter(|v| v.is_finite()),
        }
    }
}

/// A mark's paint options read over one batch, ready for its rows.
pub(crate) struct Paint {
    opacity: MarkOpacity,
    fill_opacity: MarkOpacity,
    stroke_opacity: MarkOpacity,
    /// What `fillOpacity` and `strokeOpacity` are where one number sets them.
    group_opacity: (f32, f32),
    width: Option<RowNumber>,
    stroke: Stroke,
    /// The colour mixing asked for, when it is not the usual one.
    blend: Option<peniko::BlendMode>,
    stroke_first: bool,
    place: Affine,
}

/// A picture being painted as one.
#[must_use]
pub(crate) struct Picture {
    layered: bool,
}

impl Paint {
    /// The paint for `channel_map`'s mark over `batch`. `stroke` is the
    /// renderer's own line, kept unless the mark sets its own.
    pub(crate) fn of(channel_map: &ChannelMap, batch: &RecordBatch, stroke: Stroke) -> Self {
        let style = channel_map.style();
        let ranges = channel_map.opacity_ranges();
        Self {
            opacity: MarkOpacity::of(channel_map, batch),
            fill_opacity: MarkOpacity::of_option(
                style.fill_opacity.as_ref(),
                ranges.fill,
                channel_map.opacity_scale(),
                batch,
            ),
            stroke_opacity: MarkOpacity::of_option(
                style.stroke_opacity.as_ref(),
                ranges.stroke,
                channel_map.opacity_scale(),
                batch,
            ),
            group_opacity: (
                one_number(style.fill_opacity.as_ref()),
                one_number(style.stroke_opacity.as_ref()),
            ),
            width: RowNumber::of(style.stroke_width.as_ref(), batch),
            stroke: styled_stroke(style, stroke),
            blend: style.blend.map(blend),
            stroke_first: style.stroke_first.unwrap_or(false),
            place: Affine::translate((style.dx, style.dy)),
        }
    }

    /// The width `row`'s line is drawn at: 0 where a column of widths holds
    /// none for it.
    pub(crate) fn width(&self, row: usize) -> f64 {
        self.width.as_ref().map_or(self.stroke.width, |width| {
            width.at(row).unwrap_or(0.0).max(0.0)
        })
    }

    /// The styled stroke configuration (caps, joins, miter limit, dashes).
    pub(crate) fn stroke_style(&self) -> &Stroke {
        &self.stroke
    }

    /// The resolved blend mode, when set.
    pub(crate) fn blend(&self) -> Option<peniko::BlendMode> {
        self.blend
    }

    /// Whether `paintOrder` draws the stroke behind the fill.
    pub(crate) fn stroke_first(&self) -> bool {
        self.stroke_first
    }

    /// `colour` as `row`'s fill.
    pub(crate) fn fill_colour(&self, colour: Color, row: usize) -> Color {
        self.fill_opacity
            .apply(self.opacity.apply(colour, row), row)
    }

    /// `colour` as `row`'s stroke.
    pub(crate) fn stroke_colour(&self, colour: Color, row: usize) -> Color {
        self.stroke_opacity
            .apply(self.opacity.apply(colour, row), row)
    }

    /// `colour` on what goes with `row`'s shape, a line's marker or a bar's
    /// label, with the mark's `opacity` on it. [`Paint::draw_marker`] adds what
    /// a marker takes of `fillOpacity` and `strokeOpacity`; a label takes
    /// neither.
    pub(crate) fn marker_colour(&self, colour: Color, row: usize) -> Color {
        self.opacity.apply(colour, row)
    }

    /// Fill `shape`, stroke it, or both, for `row`.
    pub(crate) fn draw(
        &self,
        scene: &mut Scene,
        row: usize,
        shape: &impl Shape,
        fill: Option<Color>,
        stroke: Option<Color>,
    ) {
        self.draw_inked(
            scene,
            shape,
            fill.map(|colour| self.fill_colour(colour, row)),
            stroke.map(|colour| (self.stroke_colour(colour, row), self.width(row))),
        );
    }

    /// Fill `shape`, stroke it at a width, or both, in colours that already
    /// have the row's opacities on them.
    pub(crate) fn draw_inked(
        &self,
        scene: &mut Scene,
        shape: &impl Shape,
        fill: Option<Color>,
        stroke: Option<(Color, f64)>,
    ) {
        self.draw_lined(scene, shape, fill, stroke, &self.stroke);
    }

    /// Paint `marker`, filled and outlined in `fill` and `stroke`, which have
    /// the row's `opacity` on them. The opacity one number sets for the mark's
    /// fills or strokes covers the marker's too, and a column of them the
    /// line's alone, as an SVG marker takes them from the group around it.
    pub(crate) fn draw_marker(
        &self,
        scene: &mut Scene,
        marker: &MarkerShape,
        fill: Option<Color>,
        stroke: Option<Color>,
    ) {
        let line = self.marker_stroke(marker);
        self.draw_lined(
            scene,
            &marker.path,
            fill.map(|colour| scale_alpha(colour, self.group_opacity.0)),
            stroke.map(|colour| (scale_alpha(colour, self.group_opacity.1), line.width)),
            &line,
        );
    }

    /// The stroke `marker` is outlined with: the mark's own, dashes included,
    /// in the marker's units. An arrow is round whatever the line is. A
    /// tick is as wide as the line, within the 6 by 6 units an SVG marker cuts
    /// it to: its ends are flat, and it is no wider than it is long.
    fn marker_stroke(&self, marker: &MarkerShape) -> Stroke {
        let mut line = self.stroke.clone();
        for dash in &mut line.dash_pattern {
            *dash *= marker.scale;
        }
        line.dash_offset *= marker.scale;
        line.width = marker.stroke.map_or(0.0, |(_, width)| width);
        match marker.marker {
            Marker::Arrow | Marker::ArrowReverse => {
                line = line.with_caps(Cap::Round).with_join(Join::Round);
            }
            Marker::Tick | Marker::TickX | Marker::TickY => {
                let of_mark = match self.width {
                    Some(RowNumber::Column(_)) => 1.0,
                    _ => self.stroke.width,
                };
                line = line.with_caps(Cap::Butt);
                line.width = of_mark.min(TICK_LENGTH) * marker.scale;
            }
            Marker::Dot | Marker::CircleFill | Marker::CircleStroke => {}
        }
        line
    }

    /// [`Paint::draw_inked`] with the line options of `line`.
    fn draw_lined(
        &self,
        scene: &mut Scene,
        shape: &impl Shape,
        fill: Option<Color>,
        stroke: Option<(Color, f64)>,
        line: &Stroke,
    ) {
        let fill = fill.filter(is_seen);
        let stroke = stroke.filter(|(colour, width)| *width > 0.0 && is_seen(colour));
        if fill.is_none() && stroke.is_none() {
            return;
        }
        if let Some(blend) = self.blend {
            // The layer is clipped to what the shape can cover.
            let reach = if let Some((_, width)) = stroke {
                width * line.miter_limit.max(1.0)
            } else {
                1.0
            };
            let bounds = shape.bounding_box().inflate(reach, reach);
            scene.push_layer(Fill::NonZero, blend, 1.0, self.place, &bounds);
        }
        let draw_fill = |scene: &mut Scene| {
            if let Some(colour) = fill {
                scene.fill(Fill::NonZero, self.place, colour, None, shape);
            }
        };
        let draw_stroke = |scene: &mut Scene| {
            if let Some((colour, width)) = stroke {
                let line = Stroke {
                    width,
                    ..line.clone()
                };
                scene.stroke(&line, self.place, colour, None, shape);
            }
        };
        if self.stroke_first {
            draw_stroke(scene);
            draw_fill(scene);
        } else {
            draw_fill(scene);
            draw_stroke(scene);
        }
        if self.blend.is_some() {
            scene.pop_layer();
        }
    }

    /// Start painting a mark that is one picture, such as a raster's cells, so
    /// that it blends with what is under it once and not cell by cell. `bounds`
    /// covers the picture. End it with [`Paint::end_picture`].
    pub(crate) fn begin_picture(&mut self, scene: &mut Scene, bounds: Rect) -> Picture {
        let picture = self.begin_layer(scene, bounds);
        self.blend = None;
        picture
    }

    /// This paint for use inside a picture already begun, which does the
    /// blending.
    pub(crate) fn within_picture(mut self) -> Self {
        self.blend = None;
        self
    }

    /// Start one of several pictures a mark draws, each blended with what is
    /// under it. `bounds` covers it. End it with [`Paint::end_picture`].
    pub(crate) fn begin_layer(&self, scene: &mut Scene, bounds: Rect) -> Picture {
        if let Some(blend) = self.blend {
            scene.push_layer(Fill::NonZero, blend, 1.0, self.place, &bounds);
        }
        Picture {
            layered: self.blend.is_some(),
        }
    }

    /// The move `dx` and `dy` ask for.
    pub(crate) fn place(&self) -> Affine {
        self.place
    }

    /// End what [`Paint::begin_picture`] started.
    pub(crate) fn end_picture(scene: &mut Scene, picture: Picture) {
        if picture.layered {
            scene.pop_layer();
        }
    }

    /// Fill `shape` for `row`.
    pub(crate) fn fill(&self, scene: &mut Scene, row: usize, shape: &impl Shape, colour: Color) {
        self.draw(scene, row, shape, Some(colour), None);
    }

    /// Stroke `shape` for `row`.
    pub(crate) fn stroke(&self, scene: &mut Scene, row: usize, shape: &impl Shape, colour: Color) {
        self.draw(scene, row, shape, None, Some(colour));
    }
}

/// How long a tick marker is, in its own units.
const TICK_LENGTH: f64 = 6.0;

/// The opacity `option` sets for the whole mark, or 1 where it sets none.
fn one_number(option: Option<&NumberOrColumn>) -> f32 {
    option
        .and_then(NumberOrColumn::number)
        .map_or(1.0, |number| number.clamp(0.0, 1.0) as f32)
}

fn is_seen(colour: &Color) -> bool {
    colour.components[3] > 0.0
}

/// `stroke` with the line options `style` sets.
fn styled_stroke(style: &MarkStyle, mut stroke: Stroke) -> Stroke {
    if let Some(NumberOrColumn::Number(width)) = style.stroke_width {
        stroke.width = width.max(0.0);
    }
    if let Some(cap) = style.line_cap {
        stroke = stroke.with_caps(match cap {
            LineCap::Butt => Cap::Butt,
            LineCap::Round => Cap::Round,
            LineCap::Square => Cap::Square,
        });
    }
    if let Some(join) = style.line_join {
        stroke = stroke.with_join(match join {
            LineJoin::Bevel => Join::Bevel,
            LineJoin::Miter => Join::Miter,
            LineJoin::Round => Join::Round,
        });
    }
    if let Some(limit) = style.miter_limit {
        stroke = stroke.with_miter_limit(limit);
    }
    if let Some(dashes) = &style.dashes {
        // An offset counts round the pattern, so one below zero is the same
        // place counted from its start.
        let period = dashes.iter().sum::<f64>();
        let offset = if period > 0.0 {
            style.dash_offset.rem_euclid(period)
        } else {
            0.0
        };
        stroke = stroke.with_dashes(offset, dashes.iter().copied());
    }
    stroke
}

fn blend(mode: BlendMode) -> peniko::BlendMode {
    let mix = match mode {
        BlendMode::Multiply => Mix::Multiply,
        BlendMode::Screen => Mix::Screen,
        BlendMode::Overlay => Mix::Overlay,
        BlendMode::Darken => Mix::Darken,
        BlendMode::Lighten => Mix::Lighten,
        BlendMode::ColorDodge => Mix::ColorDodge,
        BlendMode::ColorBurn => Mix::ColorBurn,
        BlendMode::HardLight => Mix::HardLight,
        BlendMode::SoftLight => Mix::SoftLight,
        BlendMode::Difference => Mix::Difference,
        BlendMode::Exclusion => Mix::Exclusion,
        BlendMode::Hue => Mix::Hue,
        BlendMode::Saturation => Mix::Saturation,
        BlendMode::Color => Mix::Color,
        BlendMode::Luminosity => Mix::Luminosity,
        BlendMode::PlusLighter => return Compose::PlusLighter.into(),
    };
    mix.into()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{ArrayRef, Float64Array};

    use super::*;
    use crate::mark::hold_opacity_ranges;
    use crate::marker::{marker_shape, Position, Vertex};

    /// A marker takes the line options of the line it is on, as Observable Plot
    /// 0.6.17 draws them: its SVG markers sit in the group that carries them.
    #[test]
    fn a_marker_is_outlined_with_its_lines_options_in_its_own_units() {
        let batch = RecordBatch::try_from_iter([(
            "w",
            Arc::new(Float64Array::from(vec![1.0])) as ArrayRef,
        )])
        .expect("a batch");
        let mut map = ChannelMap::new();
        let style = MarkStyle {
            stroke_width: Some(NumberOrColumn::Number(3.0)),
            stroke_opacity: Some(NumberOrColumn::Number(0.5)),
            fill_opacity: Some(NumberOrColumn::Column("w".to_string())),
            dashes: Some(vec![4.0, 2.0]),
            line_cap: Some(LineCap::Round),
            ..MarkStyle::default()
        };
        map.set_style(style.clone());
        let paint = Paint::of(&map, &batch, Stroke::new(1.5));
        assert_eq!(paint.group_opacity, (1.0, 0.5));
        let outlined = |marker| {
            let vertex = Vertex {
                at: kurbo::Point::ZERO,
                angle: 0.0,
                position: Position::End,
            };
            paint.marker_stroke(&marker_shape(marker, &vertex, 3.0))
        };
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;

        let circle = outlined(Marker::CircleStroke);
        assert!(near(circle.width, 1.5 * 0.667 * 3.0), "{circle:?}");
        assert!(
            near(circle.dash_pattern[0], 4.0 * 0.667 * 3.0),
            "{circle:?}"
        );
        assert_eq!(circle.start_cap, Cap::Round);
        assert_eq!(outlined(Marker::Arrow).start_cap, Cap::Round);
        // An SVG marker cuts what it holds to its box, so a tick is flat ended
        // on a round line, and on a wide one no wider than the box.
        let tick = outlined(Marker::Tick);
        assert!(near(tick.width, 9.0));
        assert_eq!((tick.start_cap, tick.end_cap), (Cap::Butt, Cap::Butt));
        map.set_style(MarkStyle {
            stroke_width: Some(NumberOrColumn::Number(8.0)),
            ..style
        });
        let wide = Paint::of(&map, &batch, Stroke::new(1.5));
        let vertex = Vertex {
            at: kurbo::Point::ZERO,
            angle: 0.0,
            position: Position::End,
        };
        let tick = wide.marker_stroke(&marker_shape(Marker::Tick, &vertex, 8.0));
        assert!(near(tick.width, 6.0 * 8.0), "{tick:?}");
    }

    /// A layer split into panels holds each opacity option to the range of its
    /// own column over the whole layer, so a value is as solid in one panel as
    /// in another.
    #[test]
    fn each_opacity_column_is_held_to_its_own_range_across_panels() {
        let numbers = |values: [f64; 2]| Arc::new(Float64Array::from(values.to_vec())) as ArrayRef;
        let layer = RecordBatch::try_from_iter([
            ("pop", numbers([10.0, 100.0])),
            ("share", numbers([2.0, 4.0])),
        ])
        .expect("a batch");
        let mut map = ChannelMap::new();
        map.set_opacity_column("share".to_string());
        map.set_style(MarkStyle {
            fill_opacity: Some(NumberOrColumn::Column("pop".to_string())),
            ..MarkStyle::default()
        });
        let held = hold_opacity_ranges(&map, &layer);
        let solid = |panel: usize| {
            let paint = Paint::of(&held, &layer.slice(panel, 1), Stroke::new(1.0));
            let ink = Color::new([0.0, 0.0, 0.0, 1.0]);
            paint.fill_colour(ink, 0).components[3]
        };
        assert!((solid(0) - 0.1 * 0.5).abs() < 1e-6, "{}", solid(0));
        assert!((solid(1) - 1.0).abs() < 1e-6, "{}", solid(1));
    }
}
