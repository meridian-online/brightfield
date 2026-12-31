//! Draws one axis along one edge of a frame: its line, tick marks, tick labels
//! and title. An `axis*` mark is drawn here, and so is a plot's own axis where
//! the plot writes settings that move any of them.

use std::cell::RefCell;

use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::{
    FrameEdge, LabelAnchor, LineAnchor, NumberOrColumn, TextAnchorWord,
};
use kurbo::{Affine, Point, Rect, Stroke};
use peniko::Color;
use vello::Scene;

use super::placed::{titled_with_arrow, AxisPlace, Hang};
use crate::axis::{
    axis_kind, ellipsize, fit_axis_title, plan_x_axis_labels, plan_y_axis_labels_at,
    stroke_axis_and_ticks, AxisKind, AxisTargets, Tick, XTickLayout, DESCENT, LINE_REACH,
    TITLE_GAP,
};
use crate::channel::{AxisMarkOptions, Channel, ChannelMap};
use crate::ink::ChartInk;
use crate::mark::scale_alpha;
use crate::mark::text::{font_spec, line_offsets};
use crate::paint::Paint;
use crate::scale::Scale;
use crate::text::{
    draw_text_styled, layout_lines, measure_width_styled, FontSpec, StyledText, TextAnchor,
    LABEL_SIZE, TITLE_SIZE,
};

/// Default stroke width for explicit axis lines and tick marks (matches `axis.rs`).
const AXIS_STROKE_WIDTH: f64 = 1.0;

/// Default halo stroke width when `textStroke` is set without `textStrokeWidth`.
const DEFAULT_TEXT_STROKE_WIDTH: f64 = 4.0;

/// The room a title running along the side of a y axis takes from its labels.
const TITLE_COLUMN: f64 = TITLE_SIZE as f64 * (1.0 + DESCENT);

/// The colours, face and offsets an axis is drawn with.
#[derive(Clone, Copy)]
pub(crate) struct AxisLook<'a> {
    pub options: &'a AxisMarkOptions,
    pub channel_map: &'a ChannelMap,
    pub batch: &'a RecordBatch,
    pub ink: ChartInk,
}

/// Whose axis is drawn, which settles what is left to it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AxisOwner {
    /// The plot's own, whose names are cut to the room beside the frame and
    /// whose title stands at the chart's edge.
    Plot,
    /// An `axisX` or `axisY` mark's.
    Mark,
    /// An `axisFx` or `axisFy` mark's, which names the panels.
    FacetMark,
}

/// One axis to draw.
pub(crate) struct AxisDrawing<'a> {
    pub place: AxisPlace<'a>,
    pub look: AxisLook<'a>,
    pub owner: AxisOwner,
    pub scale: Option<&'a Scale>,
    pub ticks: &'a [Tick],
    /// Whether to draw the line, the ticks and their labels.
    pub draws_ticks: bool,
    /// The title to draw, before its arrow.
    pub title: Option<&'a str>,
    /// Whether a title runs along the axis outside its labels, whoever draws it.
    pub titled: bool,
    /// The pixels kept clear at each end of the title's row.
    pub title_reserves: (f64, f64),
    /// The width of the whole tile, which an x label is kept inside.
    pub tile_width: f64,
    /// Where the text and the box of each tick label drawn are kept.
    pub label_boxes: Option<&'a LabelBoxes>,
}

/// The tick labels an axis drew, each with the box it is in.
pub(crate) type LabelBoxes = RefCell<Vec<(String, Rect)>>;

/// The colours an axis's parts are drawn in, its own or the theme's.
struct AxisInks {
    line: Color,
    tick: Color,
    label: Color,
    title: Color,
}

impl AxisLook<'_> {
    fn inks(&self, paint: &Paint) -> AxisInks {
        let own = |channel| {
            self.channel_map
                .colour_in(channel, self.ink)
                .or_else(|| self.options.color_in(self.ink))
        };
        let (stroke, fill) = (own(Channel::Stroke), own(Channel::Fill));
        AxisInks {
            line: stroke.unwrap_or(self.ink.axis),
            tick: stroke.unwrap_or(self.ink.tick),
            label: paint.fill_colour(fill.unwrap_or(self.ink.label), 0),
            title: paint.fill_colour(fill.unwrap_or(self.ink.title), 0),
        }
    }
}

/// Draw `axis` and say where its parts are.
pub(crate) fn render_axis_geometry(scene: &mut Scene, axis: &AxisDrawing<'_>) -> AxisTargets {
    let place = &axis.place;
    let look = &axis.look;
    let paint = Paint::of(look.channel_map, look.batch, Stroke::new(AXIS_STROKE_WIDTH));
    let inks = look.inks(&paint);
    let labels = if axis.draws_ticks {
        if place.tick_size() != 0.0 || place.draws_line() {
            let marks = (place.tick_size() != 0.0).then_some(axis.ticks);
            stroke_axis_and_ticks(
                scene,
                place.line(),
                marks
                    .into_iter()
                    .flatten()
                    .map(|tick| place.tick(tick.position)),
                |s, line| {
                    if place.draws_line() {
                        paint.stroke(s, 0, line, inks.line);
                    }
                },
                |s, line| paint.stroke(s, 0, line, inks.tick),
            );
        }
        draw_labels(scene, axis, &paint, inks.label)
    } else {
        None
    };
    let title = axis
        .title
        .filter(|title| !title.is_empty())
        .and_then(|title| draw_title(scene, axis, title, &paint, inks.title));
    let inner = place.at() - place.outward() * LINE_REACH;
    let outer = place.at() + place.outward() * place.tick_size().max(0.0);
    let line = place.line();
    AxisTargets {
        title,
        labels,
        line: if place.across() {
            Rect::new(line.p0.x, inner.min(outer), line.p1.x, inner.max(outer))
        } else {
            Rect::new(inner.min(outer), line.p0.y, inner.max(outer), line.p1.y)
        },
    }
}

/// Draw the tick labels, and give the box that holds them.
fn draw_labels(
    scene: &mut Scene,
    axis: &AxisDrawing<'_>,
    paint: &Paint,
    fill: Color,
) -> Option<Rect> {
    let AxisDrawing { place, look, .. } = axis;
    let (settings, options) = (place.settings, look.options);
    let style = look.channel_map.style();
    let size = look.channel_map.font_size().unwrap_or(LABEL_SIZE);
    let font = font_spec(look.channel_map);
    let line_height = style.line_height.unwrap_or(1.0) * f64::from(size);
    let halo = Stroke::new(
        options
            .text_stroke_width
            .unwrap_or(DEFAULT_TEXT_STROKE_WIDTH),
    );
    let halo = options.text_stroke_in(look.ink).map(|colour| {
        let opacity = options.text_stroke_opacity.unwrap_or(1.0).clamp(0.0, 1.0) as f32;
        (scale_alpha(colour, opacity), &halo)
    });
    let stroke_first = style.stroke_first.unwrap_or(halo.is_some());

    let default = place.label_hang();
    let hang = Hang {
        anchor: match style.text_anchor {
            Some(TextAnchorWord::Start) => TextAnchor::Start,
            Some(TextAnchorWord::Middle) => TextAnchor::Middle,
            Some(TextAnchorWord::End) => TextAnchor::End,
            None => default.anchor,
        },
        line: style.line_anchor.unwrap_or(default.line),
        rotate: default.rotate
            + match &style.rotate {
                Some(NumberOrColumn::Number(turn)) if turn.is_finite() => *turn,
                _ => 0.0,
            },
    };
    let mut held: Option<Rect> = None;
    let mut draw =
        |lines: &[String], offsets: &[f64], (x, y): (f64, f64), size: f32, hang: Hang| {
            draw_text_styled(
                scene,
                &StyledText {
                    lines,
                    line_offsets: offsets,
                    x,
                    y,
                    size,
                    anchor: hang.anchor,
                    font,
                    rotate_deg: hang.rotate,
                    fill: Some(fill),
                    stroke: halo,
                    stroke_first,
                    blend: paint.blend(),
                },
            );
            let width = lines
                .iter()
                .map(|line| measure_width_styled(line, size, font))
                .fold(0.0_f64, f64::max);
            let drawn = text_box((x, y), hang, width, f64::from(size), offsets);
            held = Some(held.map_or(drawn, |held| held.union(drawn)));
            if let Some(boxes) = axis.label_boxes {
                boxes.borrow_mut().push((lines.join(" "), drawn));
            }
        };

    let listed = settings
        .ticks
        .as_ref()
        .is_some_and(|_| settings.tick_count().is_none());
    let plain = !listed
        && axis.owner != AxisOwner::FacetMark
        && hang.rotate == 0.0
        && style.line_width.is_none()
        && style.line_anchor.is_none()
        && font == FontSpec::default();
    let out = place.at() + place.outward() * place.label_offset();
    let mut each = |tick: &Tick, at: (f64, f64), hang: Hang| {
        if tick.label.is_empty() {
            return;
        }
        let lines = layout_lines(
            &tick.label,
            size,
            font,
            style.line_width,
            style.text_overflow,
        );
        let offsets = line_offsets(
            lines.len(),
            f64::from(size),
            line_height,
            Some(hang.line),
            None,
            false,
        );
        draw(&lines, &offsets, at, size, hang);
    };

    if place.across() {
        let y = out + style.dy;
        let planned = plain
            && style.text_anchor.is_none()
            && (size - LABEL_SIZE).abs() < f32::EPSILON
            && style.dx == 0.0;
        if !planned {
            for tick in axis.ticks {
                each(tick, (tick.position + style.dx, y), hang);
            }
            return held;
        }
        match plan_x_axis_labels(axis.ticks, size, axis.tile_width, turned_label_room(axis)) {
            XTickLayout::Horizontal(placed) => {
                for (tick, centre) in placed {
                    each(tick, (centre, y), hang);
                }
            }
            XTickLayout::Rotated(placed) => {
                let anchor = if place.edge == FrameEdge::Top {
                    TextAnchor::Start
                } else {
                    TextAnchor::End
                };
                for (tick, pivot) in placed {
                    let turned = Hang {
                        anchor,
                        line: LineAnchor::Middle,
                        rotate: -90.0,
                    };
                    each(tick, (pivot, y), turned);
                }
            }
            XTickLayout::Solo { tick, centre } => each(tick, (centre, y), hang),
            XTickLayout::Empty => {}
        }
        return held;
    }

    let x = out + style.dx;
    if !plain {
        for tick in axis.ticks {
            each(tick, (x, tick.position + style.dy), hang);
        }
        return held;
    }
    // A name is cut to the room beside the frame; a number is drawn whole.
    let names =
        axis.owner == AxisOwner::Plot && axis.scale.and_then(axis_kind) == Some(AxisKind::Category);
    let kept = if axis.titled { TITLE_COLUMN } else { 2.0 };
    let room = match place.edge {
        FrameEdge::Right => place.outer.x1 - kept - x,
        _ => x - place.outer.x0 - kept,
    };
    for label in plan_y_axis_labels_at(axis.ticks, x, x - room.max(0.0), size, names) {
        draw(
            &[label.label],
            &[0.0],
            (x, label.baseline + style.dy),
            label.size,
            hang,
        );
    }
    held
}

/// The room below or above an x axis for labels turned on end where they do not
/// fit side by side. A mark's labels are thinned to one instead.
fn turned_label_room(axis: &AxisDrawing<'_>) -> f64 {
    let place = &axis.place;
    if axis.owner != AxisOwner::Plot {
        return 0.0;
    }
    let edge = if place.edge == FrameEdge::Top {
        place.at() - place.outer.y0
    } else {
        place.outer.y1 - place.at()
    };
    let title = if axis.titled {
        TITLE_COLUMN + TITLE_GAP
    } else {
        0.0
    };
    (edge - place.label_offset() - title).max(0.0)
}

/// Draw the title and give the box it is in, or draw nothing where there is no
/// room for any of it.
fn draw_title(
    scene: &mut Scene,
    axis: &AxisDrawing<'_>,
    title: &str,
    paint: &Paint,
    fill: Color,
) -> Option<Rect> {
    let AxisDrawing { place, look, .. } = axis;
    let across = place.across();
    let text = titled_with_arrow(title, place.settings, axis.scale, place.edge);
    let style = look.channel_map.style();
    let font = font_spec(look.channel_map);
    let size = f64::from(TITLE_SIZE);
    let measure = |text: &str| measure_width_styled(text, TITLE_SIZE, font);
    let mut pose = place.title_pose();
    let mut offset = line_offsets(1, size, size, Some(pose.hang.line), None, false)[0];
    let mut text = text;
    if axis.owner != AxisOwner::Plot && !place.settings.moves_label() {
        // A mark that says nothing of where its title goes has it just outside
        // its own labels.
        let label_size = look.channel_map.font_size().unwrap_or(LABEL_SIZE);
        let beyond = place.label_offset() + TITLE_GAP;
        let widest = || {
            axis.ticks
                .iter()
                .map(|tick| measure_width_styled(&tick.label, label_size, font))
                .fold(0.0_f64, f64::max)
        };
        offset = 0.0;
        if across {
            pose.y = place.at() + place.outward() * (beyond + f64::from(label_size) + size);
        } else {
            pose.x = place.at() + place.outward() * (beyond + widest() + size * (1.0 - DESCENT));
            // An arrow is chosen for a title that reads up the page.
            if place.edge == FrameEdge::Right && place.settings.label_arrow.is_none() {
                pose.hang.rotate = 90.0;
            }
        }
    } else if place.settings.label_anchor.unwrap_or(LabelAnchor::Center) == LabelAnchor::Center {
        let (from, to, bounds) = if across {
            let bounds = (place.outer.x0, place.outer.x1);
            (place.frame.x0, place.frame.x1, bounds)
        } else {
            let bounds = (place.outer.y0, place.outer.y1);
            (place.frame.y0, place.frame.y1, bounds)
        };
        let (fitted, centre, _) = fit_axis_title(&text, from, to, bounds, axis.title_reserves)?;
        text = fitted;
        if across {
            pose.x = centre;
        } else {
            pose.y = centre;
        }
    } else {
        // A count of the rows past an end stands at that end of the row below
        // the frame, and a title in that row stands between the two.
        let (mut from, mut to) = (place.outer.x0, place.outer.x1);
        if place.edge == FrameEdge::Bottom {
            let (left, right) = axis.title_reserves;
            if left > 0.0 {
                from = from.max(place.frame.x0 + left);
            }
            if right > 0.0 {
                to = to.min(place.frame.x1 - right);
            }
            if to <= from {
                return None;
            }
            pose.x = pose.x.clamp(from, to);
        }
        let room = match pose.hang.anchor {
            TextAnchor::Start => to - pose.x,
            _ => pose.x - from,
        };
        (text, _) = ellipsize(&text, room, measure)?;
    }
    let at = (pose.x + style.dx, pose.y + style.dy);
    let width = measure(&text);
    draw_text_styled(
        scene,
        &StyledText {
            lines: &[text],
            line_offsets: &[offset],
            x: at.0,
            y: at.1,
            size: TITLE_SIZE,
            anchor: pose.hang.anchor,
            font,
            rotate_deg: pose.hang.rotate,
            fill: Some(fill),
            stroke: None,
            stroke_first: false,
            blend: paint.blend(),
        },
    );
    Some(text_box(at, pose.hang, width, size, &[offset]))
}

/// The box round text that hangs from `at`, its lines at `offsets` below it.
fn text_box(at: (f64, f64), hang: Hang, width: f64, size: f64, offsets: &[f64]) -> Rect {
    let left = match hang.anchor {
        TextAnchor::Start => 0.0,
        TextAnchor::Middle => -width / 2.0,
        TextAnchor::End => -width,
    };
    let first = offsets.first().copied().unwrap_or(0.0);
    let last = offsets.last().copied().unwrap_or(0.0);
    let upright = Rect::new(left, first - size, left + width, last + size * DESCENT);
    let turn = Affine::rotate_about(hang.rotate.to_radians(), Point::ZERO);
    (Affine::translate(at) * turn).transform_rect_bbox(upright)
}
