//! `waffleX` and `waffleY`: a bar made of square cells, each standing for the
//! same quantity.

use arrow::record_batch::RecordBatch;
use kurbo::{Affine, BezPath, Rect, RoundedRect, RoundedRectRadii, Shape};
use peniko::Fill;
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::paint::Paint;
use crate::scale::{Scale, ScaleSet};

use super::bar::{bar_spans, BarAxis};
use super::rect::merge_ends;
use super::specialist::{frame, Colouring, Defaults, Ink, RowShape};
use super::{
    column_as_f64, position_keys, scale_alpha, selected_counts, selected_fraction_of,
    HighlightState, MarkRenderer, DEFAULT_DIMMED_ALPHA,
};

/// The most cells one bar draws one by one. Past it the cells are far smaller
/// than a pixel, and the bar is filled whole at the share of it they cover.
const MOST_CELLS: f64 = 40_000.0;

/// A waffle is filled, with no outline, where its file does not say.
const DEFAULTS: Defaults = Defaults {
    fill: Some(true),
    stroke: false,
    round: false,
    stroke_width: 1.0,
    fill_opacity: 1.0,
    stroke_opacity: 1.0,
};

/// How a waffle's cells are laid out, in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaffleGrid {
    /// How many cells stand side by side across the bar.
    pub columns: f64,
    /// A cell's size across the bar, its gap included.
    pub across: f64,
    /// A cell's size along the bar, its gap included.
    pub along: f64,
}

impl WaffleGrid {
    /// The grid of a bar `width` pixels wide whose cells each stand for `cell`
    /// pixels of its length: `multiple` cells across, or as many as make them
    /// closest to square.
    #[must_use]
    pub fn new(width: f64, cell: f64, multiple: Option<f64>) -> Self {
        let columns = multiple.map_or_else(
            || (width / cell).sqrt().floor().max(1.0),
            |m| m.floor().max(1.0),
        );
        Self {
            columns,
            across: (width / columns).min(cell * columns),
            along: cell * columns,
        }
    }
}

/// The outline of cells `from` to `to` of a waffle `columns` wide, in cells:
/// `(across, along)`. A cell counted in part is cut along the bar.
#[must_use]
pub fn waffle_outline(from: f64, to: f64, columns: f64) -> Vec<(f64, f64)> {
    if to < from {
        return waffle_outline(to, from, columns);
    }
    if from < 0.0 {
        // Counted from a whole number of rows further back, then moved up.
        let rows = (-from / columns).ceil();
        return waffle_outline(from + rows * columns, to + rows * columns, columns)
            .into_iter()
            .map(|(x, y)| (x, y - rows))
            .collect();
    }
    let (in_row1, in_row2) = (from % columns, to % columns);
    let (x1f, x1c) = (in_row1.floor(), in_row1.ceil());
    let (x2f, x2c) = (in_row2.floor(), in_row2.ceil());
    let (y1f, y1c) = ((from / columns).floor(), (from / columns).ceil());
    let (y2f, y2c) = ((to / columns).floor(), (to / columns).ceil());
    let mut out = Vec::with_capacity(12);
    if y2c > y1c {
        out.push((0.0, y1c));
    }
    out.extend([(x1f, y1c), (x1f, y1f + from % 1.0), (x1c, y1f + from % 1.0)]);
    if in_row1 <= columns - 1.0 {
        out.push((x1c, y1f));
        if y2f > y1f {
            out.push((columns, y1f));
        }
    }
    if y2f > y1f {
        out.push((columns, y2f));
    }
    out.extend([(x2c, y2f), (x2c, y2f + to % 1.0), (x2f, y2f + to % 1.0)]);
    if in_row2 >= 1.0 {
        out.push((x2f, y2c));
        if y2c > y1c {
            out.push((0.0, y2c));
        }
    }
    out
}

/// Draws waffles.
pub struct WaffleRenderer {
    /// `Y` for `waffleY`, whose bars stand; `X` for `waffleX`, whose bars lie.
    pub axis: BarAxis,
    /// The plot's colours.
    pub colouring: Colouring,
}

/// The size of a scale's pixels for one unit of its data.
fn pixels_per_unit(scale: &Scale) -> Option<f64> {
    let span = scale.domain_max()? - scale.domain_min()?;
    let pixels = scale.range_end() - scale.range_start();
    (span != 0.0).then(|| (pixels / span).abs())
}

impl MarkRenderer for WaffleRenderer {
    fn ramp_channels(&self) -> &'static [Channel] {
        Colouring::RAMPS
    }

    fn zero_baseline_channel(&self) -> Option<Channel> {
        Some(match self.axis {
            BarAxis::Y => Channel::Y,
            BarAxis::X => Channel::X,
        })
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
        // A zoom has set the axes, which the ends would widen back.
        if !scales.navigated() {
            merge_ends(scales, batch, channel_map, x_range, y_range);
        }
    }

    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        highlight: Option<&HighlightState>,
    ) {
        let Some(waffles) = Waffles::of(self.axis, batch, channel_map, scales) else {
            return;
        };
        let options = channel_map.specialist();
        let look = CellLook {
            gap: options.number("gap").unwrap_or(1.0),
            rx: options.number("rx"),
            ry: options.number("ry"),
        };
        let mut ink = Ink::of(batch, channel_map, scales, highlight, &DEFAULTS);
        let picture = ink.begin_picture(scene, waffles.reach());
        let selected = selected_counts(batch);
        let lit = selected
            .is_some()
            .then(|| Ink::of(batch, channel_map, scales, None, &DEFAULTS).within_picture());
        for (row, bar) in waffles.bars.iter().enumerate() {
            let Some(WaffleBar { edge, from, to }) = *bar else {
                continue;
            };
            let outline = |from: f64, to: f64| waffles.outline(edge, from, to);
            let Some(lit) = &lit else {
                outline(from, to).draw(scene, &ink, row, &look, 1.0);
                continue;
            };
            // Part of each group is selected: the whole is drawn faint, and the
            // selected cells over it.
            let faint = if highlight.is_some() {
                1.0
            } else {
                DEFAULT_DIMMED_ALPHA
            };
            outline(from, to).draw(scene, &ink, row, &look, faint);
            if let Some(share) = selected_fraction_of(selected.as_ref(), row, to - from) {
                outline(from, from + (to - from) * share).draw(scene, lit, row, &look, 1.0);
            }
        }
        Paint::end_picture(scene, picture);
    }
}

/// Where one row's bar of cells starts across its band, and the values it runs
/// between.
#[derive(Clone, Copy)]
struct WaffleBar {
    edge: f64,
    from: f64,
    to: f64,
}

/// Every bar of a waffle, placed, and the grid their cells sit on.
struct Waffles {
    axis: BarAxis,
    grid: WaffleGrid,
    baseline: f64,
    unit: f64,
    round: bool,
    bars: Vec<Option<WaffleBar>>,
}

impl Waffles {
    fn of(
        axis: BarAxis,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
    ) -> Option<Self> {
        let (band, value, ends) = match axis {
            BarAxis::Y => (Channel::X, Channel::Y, [Channel::Y1, Channel::Y2]),
            BarAxis::X => (Channel::Y, Channel::X, [Channel::X1, Channel::X2]),
        };
        let (frame, value_scale) = (frame(scales)?, scales.get(value)?);
        // With no band the waffle runs the width of the frame.
        let bands = channel_map.get(band).zip(scales.get(band));
        let (names, width) = match bands {
            // A y axis runs up the page, so its bands have a width below zero.
            Some((column, scale)) => (
                position_keys(batch, column, scale)?,
                scale.band_width()?.abs(),
            ),
            None => (
                vec![Some(String::new()); batch.num_rows()],
                match axis {
                    BarAxis::Y => frame.width(),
                    BarAxis::X => frame.height(),
                },
            ),
        };
        let middle = |name: &str| match bands {
            Some((_, scale)) => scale.map_category(name),
            None => Some(match axis {
                BarAxis::Y => frame.center().x,
                BarAxis::X => frame.center().y,
            }),
        };
        let column = |channel: Channel| {
            channel_map
                .get(channel)
                .and_then(|name| column_as_f64(batch, name))
        };
        // Two written ends, or the value's own stack.
        let spans: Vec<Option<(f64, f64)>> = match (column(ends[0]), column(ends[1]), column(value))
        {
            (Some(from), Some(to), _) => from
                .into_iter()
                .zip(to)
                .map(|(from, to)| Some((from?, to?)))
                .collect(),
            (_, _, Some(values)) => bar_spans(&names, &values, channel_map.bar_stack().is_some())
                .into_iter()
                .map(|span| span.map(|s| (s.from, s.to)))
                .collect(),
            _ => return None,
        };
        let options = channel_map.specialist();
        let unit = options.number("unit").unwrap_or(1.0).max(0.0);
        let cell = pixels_per_unit(value_scale)
            .map(|scale| unit * scale)
            .filter(|cell| cell.is_finite() && *cell > 0.0)?;
        let grid = WaffleGrid::new(width, cell, options.number("multiple"));
        let bars = names
            .iter()
            .zip(spans)
            .map(|(name, span)| {
                let ((from, to), middle) = (span?, middle(name.as_deref()?)?);
                let edge = middle - grid.columns * grid.across / 2.0;
                Some(WaffleBar { edge, from, to })
            })
            .collect();
        Some(Self {
            axis,
            grid,
            baseline: value_scale.map_f64(0.0),
            unit,
            round: options.is_on("round"),
            bars,
        })
    }

    /// A box round every bar.
    fn reach(&self) -> Rect {
        self.bars
            .iter()
            .flatten()
            .map(|bar| self.outline(bar.edge, bar.from, bar.to).path())
            .filter(|path| !path.elements().is_empty())
            .map(|path| path.bounding_box())
            .reduce(|all, bar| all.union(bar))
            .unwrap_or_default()
    }

    /// The cells between two values of the bar that starts at `edge`.
    fn outline(&self, edge: f64, from: f64, to: f64) -> Waffle {
        let count = |v: f64| {
            let cells = v / self.unit;
            if self.round {
                (cells + 0.5).floor()
            } else {
                cells
            }
        };
        Waffle {
            axis: self.axis,
            grid: self.grid,
            origin: match self.axis {
                BarAxis::Y => (edge, self.baseline),
                BarAxis::X => (self.baseline, edge),
            },
            corners: waffle_outline(count(from), count(to), self.grid.columns),
        }
    }
}

/// The outline of each row's cells.
pub(super) fn waffle_shapes(
    axis: BarAxis,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<RowShape>> {
    let waffles = Waffles::of(axis, batch, channel_map, scales)?;
    let shape = |(row, bar): (usize, &Option<WaffleBar>)| {
        let bar = (*bar)?;
        Some(RowShape {
            row,
            path: waffles.outline(bar.edge, bar.from, bar.to).path(),
            at: Affine::IDENTITY,
        })
    };
    Some(waffles.bars.iter().enumerate().filter_map(shape).collect())
}

/// How each cell looks inside its square.
struct CellLook {
    gap: f64,
    rx: Option<f64>,
    ry: Option<f64>,
}

/// One bar of cells, placed.
struct Waffle {
    axis: BarAxis,
    grid: WaffleGrid,
    origin: (f64, f64),
    corners: Vec<(f64, f64)>,
}

impl Waffle {
    /// The place of `(across, along)`, counted in cells. A waffle grows up or to
    /// the right whichever way its axis runs, as Plot's does.
    fn at(&self, (across, along): (f64, f64)) -> (f64, f64) {
        let (across, along) = (across * self.grid.across, along * self.grid.along);
        match self.axis {
            BarAxis::Y => (self.origin.0 + across, self.origin.1 - along),
            BarAxis::X => (self.origin.0 + along, self.origin.1 + across),
        }
    }

    fn path(&self) -> BezPath {
        let mut outline = BezPath::new();
        for (i, &corner) in self.corners.iter().enumerate() {
            if i == 0 {
                outline.move_to(self.at(corner));
            } else {
                outline.line_to(self.at(corner));
            }
        }
        outline.close_path();
        outline
    }

    fn draw(&self, scene: &mut Scene, ink: &Ink<'_>, row: usize, look: &CellLook, alpha: f32) {
        let outline = self.path();
        let along = self.corners.iter().map(|c| c.1);
        let first = along.clone().fold(f64::INFINITY, f64::min).floor();
        let last = along.fold(f64::NEG_INFINITY, f64::max).ceil();
        if last <= first {
            return;
        }
        if (last - first) * self.grid.columns > MOST_CELLS {
            let share = |size: f64| ((size - look.gap) / size).clamp(0.0, 1.0);
            #[allow(clippy::cast_possible_truncation)]
            let covered = (share(self.grid.across) * share(self.grid.along)) as f32;
            if let Some(colour) = ink.fill(row) {
                let colour = scale_alpha(colour, covered * alpha);
                scene.fill(Fill::NonZero, ink.place(), colour, None, &outline);
            }
            return;
        }
        let mut cells = BezPath::new();
        #[allow(clippy::cast_possible_truncation)]
        for along in first as i64..last as i64 {
            for across in 0..self.grid.columns as i64 {
                #[allow(clippy::cast_precision_loss)]
                let (across, along) = (across as f64, along as f64);
                let square = Rect::from_points(
                    self.at((across, along)),
                    self.at((across + 1.0, along + 1.0)),
                )
                .inset(-look.gap / 2.0);
                if square.width() > 0.0 && square.height() > 0.0 {
                    look.push(&mut cells, square);
                }
            }
        }
        scene.push_layer(
            Fill::NonZero,
            peniko::Mix::Normal,
            alpha,
            ink.place(),
            &outline,
        );
        ink.paint(scene, &cells, Affine::IDENTITY, row);
        scene.pop_layer();
    }
}

impl CellLook {
    fn push(&self, cells: &mut BezPath, square: Rect) {
        // Either radius stands for both when one is written, as in SVG.
        let (rx, ry) = match (self.rx, self.ry) {
            (None, None) => return cells.extend(square.path_elements(0.1)),
            (Some(r), None) | (None, Some(r)) => (r, r),
            (Some(rx), Some(ry)) => (rx, ry),
        };
        let rx = rx.clamp(0.0, square.width() / 2.0);
        let ry = ry.clamp(0.0, square.height() / 2.0);
        if rx <= 0.0 || ry <= 0.0 {
            return cells.extend(square.path_elements(0.1));
        }
        // A circular corner on a square stretched along y, put back.
        let stretch = ry / rx;
        let flat = Rect::new(
            square.x0,
            square.y0 / stretch,
            square.x1,
            square.y1 / stretch,
        );
        let round = RoundedRect::from_rect(flat, RoundedRectRadii::from_single_radius(rx));
        cells.extend(
            (Affine::scale_non_uniform(1.0, stretch) * round.to_path(0.05))
                .elements()
                .iter()
                .copied(),
        );
    }
}
