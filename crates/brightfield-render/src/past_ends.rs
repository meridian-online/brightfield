//! Counting the rows that lie past an axis end the file fixed, and saying so at
//! that end.
//!
//! A plot whose file writes `xDomain: [0, 100]` draws its x axis from 0 to 100
//! whatever its rows span, and a dot at 150 is clipped at the frame and drawn
//! nowhere. Without a count the reader cannot tell a picture that holds every
//! row from one with a hundred off the end. So each end of a fixed axis that
//! rows fell past carries a mark in the warning ink and the number of those
//! rows, outside the data area: a triangle pointing past the end, and the count
//! beside it.
//!
//! # Where it is drawn
//!
//! In the axis's title row: the x counts on the x title's baseline, lower where
//! tick or label settings put that row lower ([`x_count_baseline`]), at the plot's left
//! and right edges, and the y counts in the y title's column,
//! rotated as the title is, at the plot's top and bottom edges. The title is
//! centred on its axis and the counts sit at its ends, so the two share the row
//! without overlapping (`crate::axis`).
//! An axis whose title is suppressed has no row there, and
//! [`rows_past_band_margins`] reserves one for it, the band a title would take,
//! when that axis has a non-zero count to draw
//! (`a_band_is_reserved_only_for_an_untitled_axis_with_a_count`); an axis with
//! no title and no count reserves no band.
//!
//! # Which rows are counted
//!
//! The rows of the marks the caller hands in, read from each mark's own batch
//! on the channel the axis draws: a value below the axis's low end is counted
//! at that end, and one above its high end at the other. A null or a NaN is not
//! past either end. A mark whose batch holds bins, groups or summary rows has
//! no rows to count, and the caller leaves it out: the shell hands in the dot
//! marks whose plan returns rows one for one
//! (`brightfield_sql::emit::plan_returns_rows`).
//!
//! The count is of the rows the plot then draws: after a brush on another tile
//! filters this plot, it counts what is left, and under a sample it counts the
//! sample, which the sampling notice below the plot says the picture is.

use brightfield_spec::layout::{AxisSettings, FrameEdge};
use brightfield_spec::vocab::MarkKind;
use kurbo::{Affine, BezPath, Point, Rect};
use peniko::{Color, Fill};
use vello::Scene;

use crate::axis::{x_title_baseline, PlotAxes, DESCENT, Y_TITLE_X};
use crate::channel::Channel;
use crate::ink::ChartInk;
use crate::layout::{ChartLayout, Margins};
use crate::mark::column_as_f64;
use crate::sample_notice::NOTICE_BAND;
use crate::scale::{Scale, ScaleSet};
use crate::scene::ChartData;
use crate::text::{
    draw_text, draw_text_rotated, measure_width, TextAnchor, LABEL_SIZE, TITLE_SIZE,
};
use crate::title::{ResolvedTitles, TITLE_BAND};

/// Which positional axes hold the ends the file wrote as two numbers.
///
/// For the margins, this is what the file says; for the count, it is what the
/// draw held: an axis the reader has panned or zoomed, or one whose scale two
/// numbers do not fix (a date axis, an axis of names), is not held, and draws
/// no count (`crate::scene::written_ends_held`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FixedEnds {
    /// The x axis's ends are the file's.
    pub x: bool,
    /// The y axis's ends are the file's.
    pub y: bool,
}

impl FixedEnds {
    /// Neither axis is fixed by the file.
    #[must_use]
    pub fn is_empty(self) -> bool {
        !self.x && !self.y
    }
}

/// How many rows lie past each end of one axis.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EndCounts {
    /// Rows whose value is below the axis's low end.
    pub low: u64,
    /// Rows whose value is above the axis's high end.
    pub high: u64,
}

impl EndCounts {
    /// No row lies past either end.
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.low == 0 && self.high == 0
    }

    /// Total rows past both ends combined.
    #[must_use]
    pub fn total(self) -> u64 {
        self.low.saturating_add(self.high)
    }
}

/// How many rows lie past each end of each positional axis the file fixed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PastEnds {
    /// The x axis's ends.
    pub x: EndCounts,
    /// The y axis's ends.
    pub y: EndCounts,
}

impl PastEnds {
    /// No row lies past any end.
    #[must_use]
    pub fn is_empty(self) -> bool {
        self == Self::default()
    }
}

/// Whether a mark of `kind` counts its rows past a fixed axis end: the dots,
/// `dot`, `dotX`, `dotY` and `circle`, which draw one mark per row.
///
/// The kind is half the judgement. A dot whose channels aggregate or bin draws
/// one mark per group, so its caller also asks whether the mark's plan returns
/// rows. Every other kind draws no count in this build: a binned, raster or
/// aggregating kind because its batch holds no rows to count, and a line, a
/// text, a rule or a tick, which do draw rows, because the count was built for
/// the dot and the others wait on a change of their own. `deviations.yaml`
/// records the list.
#[must_use]
pub fn mark_counts_rows_past(kind: MarkKind) -> bool {
    matches!(
        kind,
        MarkKind::Dot | MarkKind::DotX | MarkKind::DotY | MarkKind::Circle
    )
}

/// The length of the triangle along its axis, in logical pixels.
const MARK_LENGTH: f64 = 6.0;
/// Half the triangle's width across its axis.
const MARK_HALF_WIDTH: f64 = 3.5;
/// The space between the triangle and the number.
const MARK_GAP: f64 = 3.0;
/// How far the middle of the count's figures sits from its baseline: half the
/// cap height of the label face at [`LABEL_SIZE`], so the triangle is centred
/// on the figures.
const FIGURE_MIDDLE: f64 = 4.0;
/// Minimum clear gap (in logical pixels) between an out-of-range count and the
/// axis title sharing its row.
const COUNT_TITLE_GAP: f64 = 8.0;

/// Pixel span one end's count reserves along its axis (triangle, gap, formatted
/// count, and clear gutter beside the title). Returns `0.0` when `n == 0`.
pub(crate) fn count_reserve(n: u64) -> f64 {
    if n == 0 {
        0.0
    } else {
        MARK_LENGTH + MARK_GAP + measure_width(&grouped(n), LABEL_SIZE) + COUNT_TITLE_GAP
    }
}

/// Pixel spans reserved at `(start, end)` of an axis's title row for its
/// out-of-range counts, ordered in screen coordinates: `(left, right)` on x and
/// `(top, bottom)` on y.
pub(crate) fn axis_count_reserves(scale: &Scale, counts: EndCounts, is_x: bool) -> (f64, f64) {
    if counts.is_empty() {
        return (0.0, 0.0);
    }
    if is_x {
        let low_at_left = scale.range_start() <= scale.range_end();
        let (left, right) = if low_at_left {
            (counts.low, counts.high)
        } else {
            (counts.high, counts.low)
        };
        (count_reserve(left), count_reserve(right))
    } else {
        let low_at_bottom = scale.range_start() >= scale.range_end();
        let (top, bottom) = if low_at_bottom {
            (counts.high, counts.low)
        } else {
            (counts.low, counts.high)
        };
        (count_reserve(top), count_reserve(bottom))
    }
}

/// Count, for each axis `fixed` names, the rows of `entries` past that axis's
/// ends as `scales` draws them.
///
/// An axis `fixed` does not name counts nothing, and so does one whose scale
/// has no numeric domain. Each entry is read on the channel the axis draws; an
/// entry that maps no column there adds nothing to that axis.
#[must_use]
pub fn count_rows_past(
    entries: &[&ChartData<'_>],
    scales: &ScaleSet,
    fixed: FixedEnds,
) -> PastEnds {
    let axis = |on: bool, channel: Channel| {
        if !on {
            return EndCounts::default();
        }
        scales
            .get(channel)
            .map(|scale| count_axis(entries, scale, channel))
            .unwrap_or_default()
    };
    PastEnds {
        x: axis(fixed.x, Channel::X),
        y: axis(fixed.y, Channel::Y),
    }
}

fn count_axis(entries: &[&ChartData<'_>], scale: &Scale, channel: Channel) -> EndCounts {
    let (Some(lo), Some(hi)) = (scale.domain_min(), scale.domain_max()) else {
        return EndCounts::default();
    };
    let mut counts = EndCounts::default();
    for entry in entries {
        let filtered_storage =
            match crate::mark::filter_rows_for_mark(entry.batch, entry.channel_map) {
                crate::mark::MarkFilterRows::Unfiltered => None,
                crate::mark::MarkFilterRows::MissingColumn(_) => continue,
                crate::mark::MarkFilterRows::Filtered { batch, rows } => {
                    if rows.is_empty() {
                        continue;
                    }
                    Some(batch)
                }
            };
        let batch = filtered_storage.as_ref().unwrap_or(entry.batch);
        let Some(column) = entry.channel_map.get(channel) else {
            continue;
        };
        let Some(values) = column_as_f64(batch, column) else {
            continue;
        };
        for value in values.into_iter().flatten() {
            if value < lo {
                counts.low += 1;
            } else if value > hi {
                counts.high += 1;
            }
        }
    }
    counts
}

/// Grow `margins` to reserve the title row an axis's counts are drawn in, for
/// each axis in `counts` that has a non-zero count and no title to share.
///
/// An axis with no title and no count reserves no band.
#[must_use]
pub fn rows_past_band_margins(
    margins: Margins,
    titles: &ResolvedTitles,
    counts: PastEnds,
) -> Margins {
    let band = |needed: bool| if needed { TITLE_BAND } else { 0.0 };
    Margins {
        bottom: margins.bottom + band(!counts.x.is_empty() && titles.x.is_none()),
        left: margins.left + band(!counts.y.is_empty() && titles.y.is_none()),
        ..margins
    }
}

/// Draw each non-zero count in `counts` at the end of its axis the rows fell
/// past, in the warning ink, outside the data area.
///
/// The low end of an axis is wherever its scale puts its low value, so on an
/// axis that runs from high to low the low end's count is drawn at the right,
/// or at the top. With no row past an end, nothing is drawn there. `x_row` is the
/// baseline of the x counts ([`x_count_baseline`]).
pub fn render_rows_past(
    scene: &mut Scene,
    layout: &ChartLayout,
    scales: &ScaleSet,
    counts: PastEnds,
    x_row: f64,
    ink: ChartInk,
) {
    if let Some(scale) = scales.get(Channel::X) {
        let low_at_left = scale.range_start() <= scale.range_end();
        for (n, low) in [(counts.x.low, true), (counts.x.high, false)] {
            if n > 0 {
                draw_x_count(scene, layout, x_row, n, low == low_at_left, ink.warning);
            }
        }
    }
    if let Some(scale) = scales.get(Channel::Y) {
        let low_at_bottom = scale.range_start() >= scale.range_end();
        for (n, low) in [(counts.y.low, true), (counts.y.high, false)] {
            if n > 0 {
                draw_y_count(scene, layout, n, low == low_at_bottom, ink.warning);
            }
        }
    }
}

/// The baseline the counts past x's ends are drawn on: the x title's. An axis
/// whose settings push its labels out, turn them or place its title moves the
/// row with them. Whatever the axis, the row stays above `layout`'s foot, or
/// above the notice of a `sampled` plot.
#[must_use]
pub fn x_count_baseline(
    layout: &ChartLayout,
    axis: &AxisSettings,
    drawn: &PlotAxes,
    sampled: bool,
) -> f64 {
    let usual = x_title_baseline(layout);
    let notice = if sampled { NOTICE_BAND } else { 0.0 };
    let foot = layout.height - notice - f64::from(LABEL_SIZE) * DESCENT;
    let below = axis.edges(FrameEdge::Bottom).contains(&FrameEdge::Bottom);
    let turned = axis.tick_rotate.is_some();
    let placed = axis.label_anchor.is_some() || axis.label_offset.is_some();
    if !below || !(turned || placed || axis.reach() != 0.0) {
        return usual.min(foot);
    }
    let under = |part: &Rect| part.y0 >= layout.plot_y_end();
    let title = drawn.x.and_then(|x| x.title).filter(under);
    let title = title.map_or(usual, |title| title.y1 - f64::from(TITLE_SIZE) * DESCENT);
    let labels = drawn.x.and_then(|x| x.labels).filter(|_| turned);
    let labels = labels.map_or(usual, |labels| labels.y1 + f64::from(LABEL_SIZE));
    (usual + axis.reach()).max(title).max(labels).min(foot)
}

/// One x count on `baseline`, at the plot's left or right edge: `◂ n` at the
/// left and `n ▸` at the right, the triangle's point on the edge.
fn draw_x_count(
    scene: &mut Scene,
    layout: &ChartLayout,
    baseline: f64,
    n: u64,
    at_left: bool,
    ink: Color,
) {
    let middle = baseline - FIGURE_MIDDLE;
    let (edge, inward) = if at_left {
        (layout.plot_x_start(), 1.0)
    } else {
        (layout.plot_x_end(), -1.0)
    };
    let base = edge + inward * MARK_LENGTH;
    triangle(
        scene,
        Point::new(edge, middle),
        Point::new(base, middle - MARK_HALF_WIDTH),
        Point::new(base, middle + MARK_HALF_WIDTH),
        ink,
    );
    let (at, anchor) = if at_left {
        (base + MARK_GAP, TextAnchor::Start)
    } else {
        (base - MARK_GAP, TextAnchor::End)
    };
    draw_text(scene, &grouped(n), at, baseline, LABEL_SIZE, ink, anchor);
}

/// One y count, in the y title's column and rotated as the title is, at the
/// plot's top or bottom edge, the triangle's point on the edge.
fn draw_y_count(scene: &mut Scene, layout: &ChartLayout, n: u64, at_bottom: bool, ink: Color) {
    // The rotated figures stand to the left of their baseline, so their middle
    // is that far left of the title's baseline x.
    let middle = Y_TITLE_X - FIGURE_MIDDLE;
    let (edge, inward) = if at_bottom {
        (layout.plot_y_end(), -1.0)
    } else {
        (layout.plot_y_start(), 1.0)
    };
    let base = edge + inward * MARK_LENGTH;
    triangle(
        scene,
        Point::new(middle, edge),
        Point::new(middle - MARK_HALF_WIDTH, base),
        Point::new(middle + MARK_HALF_WIDTH, base),
        ink,
    );
    // The run reads bottom to top: at the bottom edge it starts above the
    // triangle and runs up, and at the top edge it ends below the triangle.
    let (at, anchor) = if at_bottom {
        (base - MARK_GAP, TextAnchor::Start)
    } else {
        (base + MARK_GAP, TextAnchor::End)
    };
    draw_text_rotated(scene, &grouped(n), Y_TITLE_X, at, LABEL_SIZE, ink, anchor);
}

fn triangle(scene: &mut Scene, tip: Point, a: Point, b: Point, ink: Color) {
    let mut path = BezPath::new();
    path.move_to(tip);
    path.line_to(a);
    path.line_to(b);
    path.close_path();
    scene.fill(Fill::NonZero, Affine::IDENTITY, ink, None, &path);
}

/// `n` with its thousands grouped by commas: `1,234,567`.
#[must_use]
pub fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_count_groups_its_thousands() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(7), "7");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1_000), "1,000");
        assert_eq!(grouped(12_345), "12,345");
        assert_eq!(grouped(1_234_567), "1,234,567");
    }

    /// The band is reserved only where an untitled axis has a count to draw:
    /// a titled axis shares its title's band, and an untitled axis with no
    /// count keeps its margin as it is.
    #[test]
    fn a_band_is_reserved_only_for_an_untitled_axis_with_a_count() {
        let base = Margins::default();
        let titled = ResolvedTitles {
            x: Some("a".into()),
            y: Some("b".into()),
            plot: None,
        };
        let untitled = ResolvedTitles::default();
        let both = PastEnds {
            x: EndCounts { low: 0, high: 1 },
            y: EndCounts { low: 2, high: 0 },
        };

        let kept = rows_past_band_margins(base, &titled, both);
        assert_eq!((kept.bottom, kept.left), (base.bottom, base.left));

        let grown = rows_past_band_margins(base, &untitled, both);
        assert_eq!(grown.bottom, base.bottom + TITLE_BAND);
        assert_eq!(grown.left, base.left + TITLE_BAND);
        assert_eq!((grown.top, grown.right), (base.top, base.right));

        let only_x = rows_past_band_margins(
            base,
            &untitled,
            PastEnds {
                x: EndCounts { low: 1, high: 0 },
                y: EndCounts::default(),
            },
        );
        assert_eq!(only_x.bottom, base.bottom + TITLE_BAND);
        assert_eq!(only_x.left, base.left);

        let none = rows_past_band_margins(base, &untitled, PastEnds::default());
        assert_eq!((none.bottom, none.left), (base.bottom, base.left));
    }

    #[test]
    fn null_nan_and_on_the_end_values_count_at_neither_end() {
        use std::sync::Arc;

        use arrow::array::Float64Array;
        use arrow::datatypes::{DataType, Field, Schema};
        use arrow::record_batch::RecordBatch;

        use crate::channel::ChannelMap;
        use crate::mark::DotRenderer;
        use crate::scale::Scale;

        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, true),
            Field::new("y", DataType::Float64, true),
        ]));
        let xs = Float64Array::from(vec![
            Some(-1.0),
            Some(0.0),
            Some(50.0),
            Some(100.0),
            Some(101.0),
            None,
            Some(f64::NAN),
        ]);
        let ys = Float64Array::from(vec![
            Some(10.0),
            Some(20.0),
            Some(30.0),
            Some(40.0),
            Some(50.0),
            Some(60.0),
            Some(70.0),
        ]);
        let batch = RecordBatch::try_new(schema, vec![Arc::new(xs), Arc::new(ys)]).expect("batch");
        let mut map = ChannelMap::new();
        map.insert(Channel::X, "x".to_string());
        map.insert(Channel::Y, "y".to_string());
        let renderer = DotRenderer::default();
        let entry = ChartData {
            batch: &batch,
            channel_map: &map,
            renderer: &renderer,
            layout: ChartLayout::new(400.0, 300.0),
            highlight: None,
            view_extent: None,
            sample: None,
            beyond_frame: false,
        };
        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 100.0,
                range_start: 0.0,
                range_end: 300.0,
                tuning: Default::default(),
            },
        );
        let past = count_rows_past(&[&entry], &scales, FixedEnds { x: true, y: false });
        assert_eq!(past.x, EndCounts { low: 1, high: 1 });
        assert_eq!(past.y, EndCounts::default());
    }

    #[test]
    fn filtered_out_rows_are_not_counted_past_fixed_ends() {
        use crate::channel::ChannelMap;
        use crate::layout::ChartLayout;
        use crate::mark::DotRenderer;
        use arrow::array::{BooleanArray, Float64Array};
        use arrow::datatypes::{DataType, Field, Schema};
        use arrow::record_batch::RecordBatch;
        use std::sync::Arc;
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
            Field::new("keep", DataType::Boolean, false),
        ]));
        // Row 0 (-10) is filtered out; row 2 (200) is kept.
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![-10.0, 50.0, 200.0])),
                Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0])),
                Arc::new(BooleanArray::from(vec![false, true, true])),
            ],
        )
        .expect("batch");
        let mut map = ChannelMap::new();
        map.insert(Channel::X, "x".to_string());
        map.insert(Channel::Y, "y".to_string());
        map.set_filter_column("keep".to_string());
        let renderer = DotRenderer::default();
        let entry = ChartData {
            batch: &batch,
            channel_map: &map,
            renderer: &renderer,
            layout: ChartLayout::new(400.0, 300.0),
            highlight: None,
            view_extent: None,
            sample: None,
            beyond_frame: false,
        };
        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 100.0,
                range_start: 0.0,
                range_end: 300.0,
                tuning: Default::default(),
            },
        );
        let past = count_rows_past(&[&entry], &scales, FixedEnds { x: true, y: false });
        assert_eq!(past.x, EndCounts { low: 0, high: 1 });

        // Missing filter column draws nothing and counts nothing.
        let mut missing = map.clone();
        missing.set_filter_column("absent".to_string());
        let missing_entry = ChartData {
            channel_map: &missing,
            ..entry
        };
        let past_missing =
            count_rows_past(&[&missing_entry], &scales, FixedEnds { x: true, y: false });
        assert_eq!(past_missing.x, EndCounts::default());
    }

    #[test]
    fn count_rows_past_ignores_rows_dropped_by_row_select() {
        use std::sync::Arc;

        use arrow::array::{ArrayRef, Float64Array};
        use arrow::record_batch::RecordBatch;

        use crate::channel::ChannelMap;
        use crate::mark::DotRenderer;

        let batch = RecordBatch::try_from_iter([
            (
                "x",
                Arc::new(Float64Array::from(vec![-20.0, 50.0, 150.0])) as ArrayRef,
            ),
            ("y", Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0]))),
        ])
        .expect("batch");
        let mut map = ChannelMap::new();
        map.insert(Channel::X, "x".to_string());
        map.insert(Channel::Y, "y".to_string());
        map.set_row_select(Some(brightfield_spec::layout::RowSelect::MaxX));
        let renderer = DotRenderer::default();
        let entry = ChartData {
            batch: &batch,
            channel_map: &map,
            renderer: &renderer,
            layout: ChartLayout::new(400.0, 300.0),
            highlight: None,
            view_extent: None,
            sample: None,
            beyond_frame: false,
        };
        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 100.0,
                range_start: 0.0,
                range_end: 300.0,
                tuning: Default::default(),
            },
        );
        // `select: maxX` keeps only x = 150, dropping x = -20.
        let past = count_rows_past(&[&entry], &scales, FixedEnds { x: true, y: false });
        assert_eq!(past.x, EndCounts { low: 0, high: 1 });
    }
}
