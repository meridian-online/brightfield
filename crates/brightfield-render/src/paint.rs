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
use crate::mark::{column_as_f64, MarkOpacity};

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
            fill_opacity: MarkOpacity::of_option(style.fill_opacity.as_ref(), ranges.fill, batch),
            stroke_opacity: MarkOpacity::of_option(
                style.stroke_opacity.as_ref(),
                ranges.stroke,
                batch,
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

    /// `colour` on what goes with `row`'s shape: a line's marker, a bar's label.
    /// The mark's `opacity` covers it, and `fillOpacity` and `strokeOpacity` the
    /// shape alone.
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
        let fill = fill.filter(is_seen);
        let stroke = stroke.filter(|(colour, width)| *width > 0.0 && is_seen(colour));
        if fill.is_none() && stroke.is_none() {
            return;
        }
        if let Some(blend) = self.blend {
            // The layer is clipped to what the shape can cover.
            let reach = if let Some((_, width)) = stroke {
                width * self.stroke.miter_limit.max(1.0)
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
                    ..self.stroke.clone()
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
        let blend = self.blend.take();
        if let Some(blend) = blend {
            scene.push_layer(Fill::NonZero, blend, 1.0, self.place, &bounds);
        }
        Picture {
            layered: blend.is_some(),
        }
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
