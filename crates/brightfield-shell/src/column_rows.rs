//! **Chart rows for the grid's columns view**: a sortable heading strip above
//! rows that carry each column's compact receipt, histogram tile area,
//! scale-mapped value strip, quartile ladder, and optional scale note.

use brightfield_engine::{ColumnMoments, ColumnProfile, Distribution};
use brightfield_render::scale::Scale;
use brightfield_spec::layout::{ScaleType, DEFAULT_MARGIN_LEFT};
use brightfield_workbench::chrome;
use brightfield_workbench::persist::{GridSort, SortField};
use meridian_design::{semantic, spacing, typography};

use crate::column_header::{column_header_frame, ColumnHeaderFrame, GridDensity};
use crate::design::Mode;
use crate::grid_scale::Resolved;
use crate::receipt::{
    draw_receipt, draw_receipt_titled, receipt_extent, ReceiptDrawn, RECEIPT_WIDTH,
};
use crate::text_ink;
use crate::type_glyph::Glyph;

/// Height of the value strip drawn directly beneath a row's histogram, in
/// logical points.
pub const STRIP_HEIGHT: f32 = 9.0;

/// Height of the quartile ladder drawn directly beneath the value strip, in
/// logical points.
pub const LADDER_HEIGHT: f32 = 11.0;

/// Gap between the value strip and quartile ladder, in logical points.
const LADDER_GAP: f32 = 2.0;

/// Breathing space below the quartile ladder above the row divider, in logical
/// points.
const ROW_BOTTOM_PAD: f32 = 2.0;

/// Total vertical height reserved beneath the tile inside a chart row.
pub const UNDER_TILE_HEIGHT: f32 = STRIP_HEIGHT + LADDER_GAP + LADDER_HEIGHT + ROW_BOTTOM_PAD;

/// Height of the sortable heading strip drawn above the rows or list lines, in
/// logical points.
pub const HEADING_HEIGHT: f32 = 22.0;

/// Minimum width a side-by-side histogram tile keeps before [`draw_chart_row`]
/// stacks the receipt above the tile area.
pub const MIN_TILE_WIDTH: f32 = 160.0;

/// Default heading fields shown over the column list and chart rows, in order.
pub const SORT_FIELDS: [SortField; 5] = [
    SortField::Index,
    SortField::Name,
    SortField::Valid,
    SortField::Median,
    SortField::Range,
];

/// The lowercase heading label for `field`, matching the design spec and the
/// persisted spelling.
#[must_use]
pub const fn heading_label(field: SortField) -> &'static str {
    match field {
        SortField::Index => "index",
        SortField::Name => "name",
        SortField::Valid => "valid",
        SortField::Median => "median",
        SortField::Range => "range",
        SortField::Distinct => "distinct",
    }
}

pub(crate) fn heading_hover(field: SortField) -> &'static str {
    match field {
        SortField::Index => "Sort by source order (index)",
        SortField::Name => "Sort by column name",
        SortField::Valid => "Sort by valid share",
        SortField::Median => "Sort by median (top value for text)",
        SortField::Range => "Sort by range minimum (top value for text)",
        SortField::Distinct => "Sort by distinct count",
    }
}

fn field_weight(field: SortField) -> f32 {
    match field {
        SortField::Index => 0.12,
        SortField::Name => 0.34,
        SortField::Valid => 0.16,
        SortField::Median => 0.19,
        SortField::Range | SortField::Distinct => 0.19,
    }
}

/// What [`draw_heading_strip_recorded`] painted and made clickable this frame,
/// in window-space logical points.
#[derive(Clone, Debug, PartialEq)]
pub struct HeadingStripDrawn {
    /// Outer rectangle of the heading strip.
    pub rect: egui::Rect,
    /// Clickable heading slot rects paired with their [`SortField`], in draw
    /// order.
    pub headings: Vec<(SortField, egui::Rect)>,
    /// Active sort reflected by the strip on this frame.
    pub sort: GridSort,
}

/// Geometry of a single chart row's interior regions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowSlots {
    /// Full row rectangle.
    pub row: egui::Rect,
    /// Box reserved for the compact numbers receipt.
    pub receipt: egui::Rect,
    /// Box reserved for the column's histogram / chart tile (or empty tile place).
    pub tile: egui::Rect,
    /// Box reserved for the scale-mapped value strip beneath [`Self::tile`].
    pub strip: egui::Rect,
    /// Box reserved for the quartile ladder beneath [`Self::strip`].
    pub ladder: egui::Rect,
    /// Whether the receipt sits above the tile rather than beside it.
    pub stacked: bool,
}

/// Compute the interior geometry of a chart row filling `rect`.
///
/// Places the receipt beside the tile area when `rect.width()` holds both
/// [`RECEIPT_WIDTH`] and [`MIN_TILE_WIDTH`], and stacks the receipt above the
/// tile area in narrower panes such as the side list.
#[must_use]
pub fn row_slots(rect: egui::Rect) -> RowSlots {
    let stacked = rect.width() < RECEIPT_WIDTH + MIN_TILE_WIDTH;
    if stacked {
        let receipt_h = receipt_extent().min(rect.height()).max(0.0);
        let receipt = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), receipt_h));
        let below_top = (receipt.bottom()).min(rect.bottom());
        let avail_h = (rect.bottom() - below_top).max(0.0);
        let tile_h = (avail_h - UNDER_TILE_HEIGHT).max(1.0).min(avail_h);
        let tile = egui::Rect::from_min_size(
            egui::pos2(rect.left(), below_top),
            egui::vec2(rect.width(), tile_h),
        );
        let strip_top = tile.bottom().min(rect.bottom());
        let strip_bottom = (strip_top + STRIP_HEIGHT).min(rect.bottom());
        let strip = egui::Rect::from_min_max(
            egui::pos2(tile.left(), strip_top),
            egui::pos2(tile.right(), strip_bottom),
        );
        let ladder_top = (strip_bottom + LADDER_GAP).min(rect.bottom());
        let ladder_bottom = (ladder_top + LADDER_HEIGHT).min(rect.bottom());
        let ladder = egui::Rect::from_min_max(
            egui::pos2(tile.left(), ladder_top),
            egui::pos2(tile.right(), ladder_bottom),
        );
        RowSlots {
            row: rect,
            receipt,
            tile,
            strip,
            ladder,
            stacked: true,
        }
    } else {
        let receipt_w = rect.width().min(RECEIPT_WIDTH);
        let receipt = egui::Rect::from_min_size(rect.min, egui::vec2(receipt_w, rect.height()));
        let tile_left = receipt.right();
        let tile_w = (rect.right() - tile_left).max(0.0);
        let tile_h = (rect.height() - UNDER_TILE_HEIGHT)
            .max(1.0)
            .min(rect.height());
        let tile = egui::Rect::from_min_size(
            egui::pos2(tile_left, rect.top()),
            egui::vec2(tile_w, tile_h),
        );
        let strip_top = tile.bottom().min(rect.bottom());
        let strip_bottom = (strip_top + STRIP_HEIGHT).min(rect.bottom());
        let strip = egui::Rect::from_min_max(
            egui::pos2(tile.left(), strip_top),
            egui::pos2(tile.right(), strip_bottom),
        );
        let ladder_top = (strip_bottom + LADDER_GAP).min(rect.bottom());
        let ladder_bottom = (ladder_top + LADDER_HEIGHT).min(rect.bottom());
        let ladder = egui::Rect::from_min_max(
            egui::pos2(tile.left(), ladder_top),
            egui::pos2(tile.right(), ladder_bottom),
        );
        RowSlots {
            row: rect,
            receipt,
            tile,
            strip,
            ladder,
            stacked: false,
        }
    }
}

/// Height needed for a chart row at `width`, switching to stacked height below
/// `RECEIPT_WIDTH + MIN_TILE_WIDTH`.
#[must_use]
pub fn row_height_for_width(width: f32) -> f32 {
    if width < RECEIPT_WIDTH + MIN_TILE_WIDTH {
        receipt_extent() + crate::dashboard::MIN_COLUMN_TILE_HEIGHT + UNDER_TILE_HEIGHT
    } else {
        crate::dashboard::MIN_ROW_HEIGHT
    }
}

/// Width of the tile area inside a chart row of outer width `width`.
#[must_use]
pub fn tile_width_for_width(width: f32) -> f32 {
    if width < RECEIPT_WIDTH + MIN_TILE_WIDTH {
        width.max(1.0)
    } else {
        (width - RECEIPT_WIDTH).max(1.0)
    }
}

/// Exact tile height inside a chart row of outer width `width`.
#[must_use]
pub fn tile_height_for_width(width: f32) -> f32 {
    let row_h = row_height_for_width(width);
    row_slots(egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(width.max(1.0), row_h),
    ))
    .tile
    .height()
    .max(1.0)
}

/// Vertical scroll reach (in logical points) for `row_count` fixed chart rows
/// beneath the heading strip inside an area of size `(width, height)`.
#[must_use]
pub fn scroll_reach(width: f32, height: f32, row_count: usize) -> f32 {
    #[allow(clippy::cast_precision_loss)]
    let stack = row_count as f32 * row_height_for_width(width);
    let rows_area_h = (height - HEADING_HEIGHT).max(0.0);
    (stack - rows_area_h).max(0.0)
}

/// Recorded geometry of the painted value strip.
#[derive(Clone, Debug, PartialEq)]
pub struct ValueStripDrawn {
    /// Bounding rectangle of the strip.
    pub rect: egui::Rect,
    /// Number of non-empty rug buckets painted.
    pub ticks: usize,
    /// Resolved alpha per painted tick, in bucket order.
    pub alphas: Vec<f32>,
}

/// Recorded geometry of the painted quartile ladder.
#[derive(Clone, Debug, PartialEq)]
pub struct QuartileLadderDrawn {
    /// Bounding rectangle of the ladder.
    pub rect: egui::Rect,
    /// Mapped x coordinate of `p5`.
    pub p5_x: Option<f32>,
    /// Mapped x coordinate of `p25`.
    pub p25_x: Option<f32>,
    /// Mapped x coordinate of `median`.
    pub median_x: Option<f32>,
    /// Mapped x coordinate of `p75`.
    pub p75_x: Option<f32>,
    /// Mapped x coordinate of `p95`.
    pub p95_x: Option<f32>,
    /// Rectangle of the `p5`..`p95` whisker line, when both ends exist.
    pub whisker_rect: Option<egui::Rect>,
    /// Rectangle of the `p25`..`p75` interquartile bar, when both ends exist.
    pub box_rect: Option<egui::Rect>,
    /// Rectangle of the `median` notch.
    pub median_rect: Option<egui::Rect>,
}

/// Geometry recorded by [`draw_chart_row`] and [`draw_chart_row_with`], in
/// window-space logical points.
#[derive(Clone, Debug, PartialEq)]
pub struct ChartRowDrawn {
    /// Column name.
    pub column: String,
    /// Outer row rectangle.
    pub row_rect: egui::Rect,
    /// Receipt rectangle.
    pub receipt_rect: egui::Rect,
    /// Tile rectangle (populated or empty placeholder).
    pub tile_rect: egui::Rect,
    /// Drawn receipt details.
    pub receipt: ReceiptDrawn,
    /// Drawn value strip, when the column carries numeric moments.
    pub value_strip: Option<ValueStripDrawn>,
    /// Drawn quartile ladder, when the column carries numeric moments.
    pub quartile_ladder: Option<QuartileLadderDrawn>,
    /// Scale note text and ink box when [`Resolved::note`] is `Some`.
    pub scale_note: Option<(String, egui::Rect)>,
    /// Omission reason when the column has no generated tile.
    pub omission: Option<String>,
    /// Whether the receipt stacked above the tile.
    pub stacked: bool,
}

/// Additional context passed when drawing a chart row inside a live grid pane.
pub struct ChartRowContext<'a> {
    /// Whole-table profile for this column.
    pub column: &'a ColumnProfile,
    /// Optional qualified heading (e.g. `revenue · £`).
    pub heading: Option<&'a str>,
    /// Column type glyph.
    pub glyph: Glyph,
    /// Resolved x-scale decision and optional scale note.
    pub resolved: &'a Resolved,
    /// Composed x scale from the column's [`crate::pipeline::PlotHandle`],
    /// when available, so the value strip and quartile ladder align with the
    /// plotted bins.
    pub plot_x_scale: Option<&'a Scale>,
    /// Plot x-axis left margin offset inside the tile when `plot_x_scale` is
    /// present, used to keep any top-right scale note clear of y ticks.
    pub plot_x_start: Option<f32>,
    /// Display divisor applied by the tile's bin expression (`1.0` when raw).
    pub divisor: f64,
    /// Generator omission reason when this column has no tile (`None` when a
    /// tile is drawn).
    pub omission: Option<&'a str>,
    /// Whether to draw static preview histogram bars from [`Self::column`]
    /// when no live crossfilter tile backs the row.
    pub static_bars: bool,
}

/// Draw the sortable heading strip across `rect` and return any clicked field.
pub fn draw_heading_strip(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    fields: &[SortField],
    sort: GridSort,
    mode: Mode,
) -> Option<SortField> {
    draw_heading_strip_recorded(ui, rect, fields, sort, mode).1
}

/// Draw the sortable heading strip across `rect`, returning both its recorded
/// geometry and any clicked [`SortField`].
pub fn draw_heading_strip_recorded(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    fields: &[SortField],
    sort: GridSort,
    mode: Mode,
) -> (HeadingStripDrawn, Option<SortField>) {
    let mut drawn = HeadingStripDrawn {
        rect,
        headings: Vec::new(),
        sort,
    };
    if rect.width() <= 0.0 || rect.height() <= 0.0 || fields.is_empty() {
        return (drawn, None);
    }

    let sem = semantic(mode.is_dark());
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 0.0, chrome::colour(sem.rows.header_background));
    painter.line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        egui::Stroke::new(1.0, chrome::colour(sem.rows.row_border)),
    );

    let inner = rect.shrink2(egui::vec2(spacing::SPACE_4, 0.0));
    if inner.width() <= 0.0 {
        return (drawn, None);
    }

    let font = egui::FontId::proportional(typography::UI_SIZE - 1.0);
    let arrow_gap = spacing::SPACE_1;
    let slot_gap = spacing::SPACE_1;
    let arrow_w = painter
        .layout_no_wrap(
            "\u{2191}".to_owned(),
            font.clone(),
            egui::Color32::PLACEHOLDER,
        )
        .size()
        .x;
    let label_widths: Vec<f32> = fields
        .iter()
        .map(|f| {
            painter
                .layout_no_wrap(
                    heading_label(*f).to_owned(),
                    font.clone(),
                    egui::Color32::PLACEHOLDER,
                )
                .size()
                .x
        })
        .collect();
    let min_widths: Vec<f32> = label_widths
        .iter()
        .map(|w| *w + arrow_gap + arrow_w + 2.0)
        .collect();

    #[allow(clippy::cast_precision_loss)]
    let gaps_total = slot_gap * fields.len().saturating_sub(1) as f32;
    let avail = (inner.width() - gaps_total).max(0.0);
    let min_sum: f32 = min_widths.iter().sum();

    let widths: Vec<f32> = if min_sum <= avail {
        let extra = avail - min_sum;
        let weight_sum: f32 = fields
            .iter()
            .map(|f| field_weight(*f))
            .sum::<f32>()
            .max(f32::EPSILON);
        fields
            .iter()
            .zip(&min_widths)
            .map(|(f, min_w)| *min_w + extra * (field_weight(*f) / weight_sum))
            .collect()
    } else if min_sum > 0.0 {
        min_widths.iter().map(|w| avail * (*w / min_sum)).collect()
    } else {
        #[allow(clippy::cast_precision_loss)]
        let each = avail / fields.len() as f32;
        vec![each; fields.len()]
    };

    let mut clicked = None;
    let mut x = inner.left();
    let clip = ui.clip_rect().intersect(rect);
    for (idx, (&field, &slot_w)) in fields.iter().zip(&widths).enumerate() {
        let slot = egui::Rect::from_min_size(
            egui::pos2(x, rect.top()),
            egui::vec2(slot_w.max(0.0), rect.height()),
        );
        x += slot_w + slot_gap;

        let hit = slot.intersect(clip);
        if hit.width() <= 0.0 || hit.height() <= 0.0 {
            continue;
        }
        let response = ui
            .interact(
                hit,
                ui.id().with(("column-heading", idx, heading_label(field))),
                egui::Sense::click(),
            )
            .on_hover_text(heading_hover(field));
        if response.has_focus() {
            meridian_egui::widgets::focus_ring_for(ui, &response);
        }
        if response.clicked() {
            clicked = Some(field);
        }

        let is_active = sort.field == field;
        let ink = if is_active {
            chrome::colour(sem.text.primary)
        } else if response.hovered() {
            chrome::colour(sem.text.secondary)
        } else {
            chrome::colour(sem.text.muted)
        };

        let arrow_reserve = if is_active { arrow_w + arrow_gap } else { 0.0 };
        let text_room = (slot.width() - arrow_reserve).max(0.0);
        if text_room > 0.0 {
            let galley =
                text_ink::fit(&painter, heading_label(field), font.clone(), text_room, ink);
            let pos = egui::pos2(slot.left(), slot.center().y - galley.size().y / 2.0);
            let label_right = pos.x + galley.size().x;
            painter.galley(pos, galley, ink);

            if is_active {
                let arrow = if sort.descending {
                    "\u{2193}"
                } else {
                    "\u{2191}"
                };
                let arrow_pos_x = label_right + arrow_gap;
                if arrow_pos_x + arrow_w <= slot.right() + 0.5 {
                    let agalley = painter.layout_no_wrap(arrow.to_owned(), font.clone(), ink);
                    let apos = egui::pos2(arrow_pos_x, slot.center().y - agalley.size().y / 2.0);
                    painter.galley(apos, agalley, ink);
                }
            }
        }

        drawn.headings.push((field, hit));
    }

    (drawn, clicked)
}

/// Draw a fixed chart row into `rect`, writing the laid-out histogram box into
/// `tile_rect_out`.
///
/// Lays out `receipt | tile area` (or stacks the receipt above the tile area
/// when narrower than `RECEIPT_WIDTH + MIN_TILE_WIDTH`), paints the compact
/// numbers receipt, and beneath the tile area paints the value strip and
/// quartile ladder mapped through `resolved`.
pub fn draw_chart_row(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    column: &ColumnProfile,
    tile_rect_out: &mut egui::Rect,
    resolved: &Resolved,
    mode: Mode,
) -> ChartRowDrawn {
    let ctx = ChartRowContext {
        column,
        heading: None,
        glyph: crate::type_glyph::glyph_for(&column.semantic, &column.type_name, None, false),
        resolved,
        plot_x_scale: None,
        plot_x_start: None,
        divisor: 1.0,
        omission: None,
        static_bars: false,
    };
    draw_chart_row_with(ui, rect, &ctx, tile_rect_out, mode)
}

/// Draw a chart row using rich live-tile context (`heading`, `glyph`, composed
/// [`Scale`], representation `divisor`, and optional omission reason).
pub fn draw_chart_row_with(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    ctx: &ChartRowContext<'_>,
    tile_rect_out: &mut egui::Rect,
    mode: Mode,
) -> ChartRowDrawn {
    let slots = row_slots(rect);
    *tile_rect_out = slots.tile;

    let frame = column_header_frame(GridDensity::Row, mode);
    let compact_frame = column_header_frame(GridDensity::Compact, mode);
    let sem = semantic(mode.is_dark());
    let painter = ui.painter();

    // Row dividers: bottom hairline across the full row, and vertical separator
    // between receipt and tile when side-by-side.
    painter.line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        egui::Stroke::new(1.0, frame.rule),
    );
    if !slots.stacked {
        painter.line_segment(
            [slots.receipt.right_top(), slots.receipt.right_bottom()],
            egui::Stroke::new(1.0, frame.separator),
        );
    } else {
        painter.line_segment(
            [slots.receipt.left_bottom(), slots.receipt.right_bottom()],
            egui::Stroke::new(1.0, frame.separator),
        );
    }

    // 1. Receipt.
    let receipt = match ctx.heading {
        Some(heading) => {
            draw_receipt_titled(painter, slots.receipt, ctx.column, heading, ctx.glyph, mode)
        }
        None => draw_receipt(painter, slots.receipt, ctx.column, ctx.glyph, mode),
    };

    // 2. Empty tile placeholder & omission tooltip when the generator declined a chart.
    let omission = ctx.omission.map(str::to_owned);
    if let Some(reason) = ctx.omission {
        let box_rect = slots.tile.shrink(spacing::SPACE_2);
        if box_rect.width() > 2.0 && box_rect.height() > 2.0 {
            painter.rect_stroke(
                box_rect,
                meridian_design::radius::CONTROL,
                egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
                egui::StrokeKind::Inside,
            );
        }
        let hit = slots.tile.intersect(ui.clip_rect());
        if hit.width() > 0.0 && hit.height() > 0.0 {
            ui.interact(
                hit,
                ui.id().with(("empty-chart-tile", &ctx.column.name)),
                egui::Sense::hover(),
            )
            .on_hover_text(reason);
        }
    } else if ctx.static_bars {
        draw_static_tile_preview(
            painter,
            slots.tile,
            ctx.column.moments.as_ref(),
            ctx.resolved,
            &frame,
            mode,
        );
    }

    // 3. Value strip and quartile ladder under the tile area for numeric columns.
    let (value_strip, quartile_ladder) = if let Some(moments) = ctx.column.moments.as_ref() {
        let mapper = ScaleMapper::new(
            slots.tile,
            moments,
            ctx.resolved,
            ctx.plot_x_scale,
            ctx.divisor,
        );
        let strip = draw_value_strip(painter, slots.strip, moments, &mapper, &compact_frame);
        let ladder = draw_quartile_ladder(painter, slots.ladder, moments, &mapper, &frame, mode);
        (strip, ladder)
    } else {
        (None, None)
    };

    // 4. Scale note (`"log x"` or `"linear: has zeros or negatives"`) in the
    // top-right margin of the tile area, clear of y ticks and the receipt.
    let scale_note = ctx.resolved.note.and_then(|note| {
        let left_margin = ctx
            .plot_x_start
            .unwrap_or(DEFAULT_MARGIN_LEFT as f32)
            .max(0.0);
        let min_x = (slots.tile.left() + left_margin).min(slots.tile.right());
        let max_x = (slots.tile.right() - spacing::SPACE_2).max(min_x);
        let avail = (max_x - min_x).max(0.0);
        if avail <= 0.0 || slots.tile.height() <= typography::CHART_LABEL_SIZE {
            return None;
        }
        let font = egui::FontId::proportional(typography::CHART_LABEL_SIZE);
        let ink = chrome::colour(sem.text.secondary);
        let galley = text_ink::fit(painter, note, font, avail, ink);
        let pos = egui::pos2(max_x - galley.size().x, slots.tile.top() + 2.0);
        let ink_rect = egui::Rect::from_min_size(pos, galley.size());
        painter.galley(pos, galley, ink);
        Some((note.to_owned(), ink_rect))
    });

    ChartRowDrawn {
        column: ctx.column.name.clone(),
        row_rect: rect,
        receipt_rect: slots.receipt,
        tile_rect: slots.tile,
        receipt,
        value_strip,
        quartile_ladder,
        scale_note,
        omission,
        stacked: slots.stacked,
    }
}

/// Maps raw whole-table values into window-space x coordinates aligned with
/// the tile's x scale.
struct ScaleMapper {
    tile_left: f32,
    x_min: f32,
    x_max: f32,
    scale: Scale,
    divisor: f64,
}

impl ScaleMapper {
    fn new(
        tile_rect: egui::Rect,
        moments: &ColumnMoments,
        resolved: &Resolved,
        plot_x_scale: Option<&Scale>,
        divisor: f64,
    ) -> Self {
        let divisor = if divisor.is_finite() && divisor != 0.0 {
            divisor
        } else {
            1.0
        };
        if let Some(scale) = plot_x_scale.and_then(numeric_scale_copy) {
            let (r0, r1) = scale_pixel_range(&scale);
            #[allow(clippy::cast_possible_truncation)]
            let x_min = tile_rect.left() + r0.min(r1) as f32;
            #[allow(clippy::cast_possible_truncation)]
            let x_max = tile_rect.left() + r0.max(r1) as f32;
            return Self {
                tile_left: tile_rect.left(),
                x_min,
                x_max,
                scale,
                divisor,
            };
        }

        let r0 = 0.0;
        let r1 = f64::from(tile_rect.width().max(1.0));
        let lo = moments.min / divisor;
        let hi = moments.max / divisor;
        let scale = match resolved.scale {
            ScaleType::Linear => Scale::Linear {
                domain_min: lo,
                domain_max: hi,
                range_start: r0,
                range_end: r1,
            },
            ScaleType::Log => Scale::Log {
                domain_min: lo,
                domain_max: hi,
                range_start: r0,
                range_end: r1,
            },
            ScaleType::Symlog => Scale::Symlog {
                domain_min: lo,
                domain_max: hi,
                range_start: r0,
                range_end: r1,
            },
        };
        Self {
            tile_left: tile_rect.left(),
            x_min: tile_rect.left(),
            x_max: tile_rect.right().max(tile_rect.left() + 1.0),
            scale,
            divisor,
        }
    }

    fn map(&self, raw_value: f64) -> Option<f32> {
        if !raw_value.is_finite() {
            return None;
        }
        #[allow(clippy::cast_possible_truncation)]
        let mapped = self.tile_left + self.scale.map_f64(raw_value / self.divisor) as f32;
        mapped
            .is_finite()
            .then(|| mapped.clamp(self.x_min, self.x_max))
    }
}

fn numeric_scale_copy(scale: &Scale) -> Option<Scale> {
    match scale {
        Scale::Linear { .. } | Scale::Log { .. } | Scale::Symlog { .. } => Some(scale.clone()),
        _ => None,
    }
}

fn scale_pixel_range(scale: &Scale) -> (f64, f64) {
    match scale {
        Scale::Linear {
            range_start,
            range_end,
            ..
        }
        | Scale::Log {
            range_start,
            range_end,
            ..
        }
        | Scale::Symlog {
            range_start,
            range_end,
            ..
        } => (*range_start, *range_end),
        _ => (0.0, 0.0),
    }
}

fn draw_value_strip(
    painter: &egui::Painter,
    strip: egui::Rect,
    moments: &ColumnMoments,
    mapper: &ScaleMapper,
    frame: &ColumnHeaderFrame,
) -> Option<ValueStripDrawn> {
    if strip.width() <= 0.0
        || strip.height() <= 0.0
        || !moments.min.is_finite()
        || !moments.max.is_finite()
    {
        return None;
    }

    let x_span = (mapper.x_max - mapper.x_min).max(1.0);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let columns = (x_span.floor() as usize).clamp(1, 512);
    let counts = moments.rug(columns);
    #[allow(clippy::cast_precision_loss)]
    let peak = counts.iter().copied().max().unwrap_or(1).max(1) as f32;
    let data_span = moments.span();

    let mut alphas = Vec::with_capacity(counts.len());
    let mut ticks = 0usize;

    if data_span <= 0.0 {
        if let Some(x) = mapper.map(moments.min) {
            if counts.iter().any(|&c| c > 0) {
                let left = (x - 0.5).clamp(mapper.x_min, (mapper.x_max - 1.0).max(mapper.x_min));
                let right = (left + 1.0).min(mapper.x_max);
                painter.rect_filled(
                    egui::Rect::from_min_max(
                        egui::pos2(left, strip.top()),
                        egui::pos2(right, strip.bottom()),
                    ),
                    0.0,
                    frame.rug_ink(1.0),
                );
                ticks = 1;
                alphas.push(frame.rug_alpha(1.0));
            }
        }
    } else {
        for (k, n) in counts.iter().enumerate() {
            if *n == 0 {
                alphas.push(0.0);
                continue;
            }
            #[allow(clippy::cast_precision_loss)]
            let share = *n as f32 / peak;
            let alpha = frame.rug_alpha(share);
            #[allow(clippy::cast_precision_loss)]
            let v0 = moments.min + data_span * (k as f64 / columns as f64);
            #[allow(clippy::cast_precision_loss)]
            let v1 = moments.min + data_span * ((k + 1) as f64 / columns as f64);
            let (Some(a), Some(b)) = (mapper.map(v0), mapper.map(v1)) else {
                alphas.push(0.0);
                continue;
            };
            let lo = a.min(b);
            let hi = a.max(b).max(lo + 1.0).min(mapper.x_max);
            let lo = lo.min((hi - 1.0).max(mapper.x_min)).max(mapper.x_min);
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(lo, strip.top()),
                    egui::pos2(hi, strip.bottom()),
                ),
                0.0,
                frame.rug_ink(share),
            );
            ticks += 1;
            alphas.push(alpha);
        }
    }

    Some(ValueStripDrawn {
        rect: strip,
        ticks,
        alphas,
    })
}

fn draw_quartile_ladder(
    painter: &egui::Painter,
    ladder: egui::Rect,
    moments: &ColumnMoments,
    mapper: &ScaleMapper,
    frame: &ColumnHeaderFrame,
    mode: Mode,
) -> Option<QuartileLadderDrawn> {
    if ladder.width() <= 0.0 || ladder.height() <= 0.0 {
        return None;
    }

    let p5_x = moments.p5.and_then(|v| mapper.map(v));
    let p25_x = moments.lower_quartile.and_then(|v| mapper.map(v));
    let median_x = mapper.map(moments.median);
    let p75_x = moments.upper_quartile.and_then(|v| mapper.map(v));
    let p95_x = moments.p95.and_then(|v| mapper.map(v));

    if p5_x.is_none() && p25_x.is_none() && median_x.is_none() && p75_x.is_none() && p95_x.is_none()
    {
        return None;
    }

    let sem = semantic(mode.is_dark());
    let cy = ladder.center().y;

    let whisker_rect = match (p5_x, p95_x) {
        (Some(a), Some(b)) => {
            let (lo, hi) = (a.min(b), a.max(b));
            painter.line_segment(
                [egui::pos2(lo, cy), egui::pos2(hi, cy)],
                egui::Stroke::new(1.5, chrome::colour(sem.text.muted)),
            );
            Some(egui::Rect::from_min_max(
                egui::pos2(lo, cy - 0.75),
                egui::pos2(hi, cy + 0.75),
            ))
        }
        _ => None,
    };

    let box_rect = match (p25_x, p75_x) {
        (Some(a), Some(b)) => {
            let lo = a.min(b);
            let hi = a.max(b).max(lo + 1.0).min(mapper.x_max);
            let lo = lo.min((hi - 1.0).max(mapper.x_min));
            let half = ((ladder.height() - 5.0) / 2.0).max(2.0);
            let rect =
                egui::Rect::from_min_max(egui::pos2(lo, cy - half), egui::pos2(hi, cy + half));
            // The box is a data mark, and data marks stay square.
            painter.rect_filled(rect, meridian_design::radius::NONE, frame.valid);
            Some(rect)
        }
        _ => None,
    };

    let median_rect = median_x.map(|mx| {
        let lo = (mx - 1.0).max(mapper.x_min);
        let hi = (lo + 2.0).min(mapper.x_max);
        let rect = egui::Rect::from_min_max(
            egui::pos2(lo, ladder.top() + 1.0),
            egui::pos2(hi, ladder.bottom() - 1.0),
        );
        painter.rect_filled(rect, 0.0, chrome::colour(sem.text.primary));
        rect
    });

    Some(QuartileLadderDrawn {
        rect: ladder,
        p5_x,
        p25_x,
        median_x,
        p75_x,
        p95_x,
        whisker_rect,
        box_rect,
        median_rect,
    })
}

/// Draw static preview histogram bars inside `plot` directly from `moments`
/// under `resolved`, without a live crossfilter tile.
pub(crate) fn draw_static_histogram_bars(
    painter: &egui::Painter,
    plot: egui::Rect,
    moments: &ColumnMoments,
    resolved: &Resolved,
    frame: &ColumnHeaderFrame,
) -> Vec<egui::Rect> {
    if plot.width() <= 1.0
        || plot.height() <= 1.0
        || !moments.min.is_finite()
        || !moments.max.is_finite()
        || moments.span() <= 0.0
    {
        return Vec::new();
    }

    let mapper = ScaleMapper::new(plot, moments, resolved, None, 1.0);
    let x_span = (mapper.x_max - mapper.x_min).max(1.0);
    let mut out = Vec::new();

    match &moments.distribution {
        Distribution::Values(values) => {
            if values.is_empty() {
                return out;
            }
            #[allow(clippy::cast_precision_loss)]
            let peak = values.iter().map(|(_, n)| *n).max().unwrap_or(1).max(1) as f32;
            #[allow(clippy::cast_precision_loss)]
            let slot_w = (plot.width() / values.len().max(1) as f32).max(1.0);
            let bar_w = (slot_w - 0.5).max(1.0).min(plot.width());
            for &(v, n) in values {
                if n == 0 {
                    continue;
                }
                let Some(mapped_x) = mapper.map(v) else {
                    continue;
                };
                let t = ((mapped_x - mapper.x_min) / x_span).clamp(0.0, 1.0);
                let left = t.mul_add(plot.width() - bar_w, plot.left());
                #[allow(clippy::cast_precision_loss)]
                let h = (plot.height() * (n as f32 / peak)).max(1.0);
                let rect = egui::Rect::from_min_max(
                    egui::pos2(left, (plot.bottom() - h).max(plot.top())),
                    egui::pos2((left + bar_w).min(plot.right()), plot.bottom()),
                );
                painter.rect_filled(rect, 0.0, frame.bar);
                out.push(rect);
            }
        }
        Distribution::Bins(bins) => {
            let bin_count = brightfield_engine::profile::DISPLAY_BINS;
            let mut counts = vec![0u64; bin_count];
            let span = moments.span();
            let total_src = bins.len().max(1);
            for (k, &n) in bins.iter().enumerate() {
                if n == 0 {
                    continue;
                }
                #[allow(clippy::cast_precision_loss)]
                let vm = moments.min + span * ((k as f64 + 0.5) / total_src as f64);
                let Some(mapped_x) = mapper.map(vm) else {
                    continue;
                };
                let t = ((mapped_x - mapper.x_min) / x_span).clamp(0.0, 1.0);
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    clippy::cast_precision_loss
                )]
                let at = ((t * bin_count as f32) as usize).min(bin_count - 1);
                counts[at] = counts[at].saturating_add(n);
            }
            #[allow(clippy::cast_precision_loss)]
            let peak = counts.iter().copied().max().unwrap_or(1).max(1) as f32;
            #[allow(clippy::cast_precision_loss)]
            let width = plot.width() / bin_count as f32;
            for (b, &n) in counts.iter().enumerate() {
                if n == 0 {
                    continue;
                }
                #[allow(clippy::cast_precision_loss)]
                let h = (plot.height() * (n as f32 / peak)).max(1.0);
                #[allow(clippy::cast_precision_loss)]
                let left = (b as f32).mul_add(width, plot.left());
                let rect = egui::Rect::from_min_max(
                    egui::pos2(left + 0.5, (plot.bottom() - h).max(plot.top())),
                    egui::pos2((left + width - 0.5).max(left + 0.5), plot.bottom()),
                );
                painter.rect_filled(rect, 0.0, frame.bar);
                out.push(rect);
            }
        }
    }

    out
}

/// Paint static preview histogram bars (or a subtle empty box for non-numeric
/// columns) inside a chart row's tile region.
fn draw_static_tile_preview(
    painter: &egui::Painter,
    tile: egui::Rect,
    moments: Option<&ColumnMoments>,
    resolved: &Resolved,
    frame: &ColumnHeaderFrame,
    mode: Mode,
) {
    if tile.width() <= 2.0 || tile.height() <= 2.0 {
        return;
    }
    if let Some(moments) = moments {
        let top_pad = if resolved.note.is_some() {
            typography::CHART_LABEL_SIZE + spacing::SPACE_2
        } else {
            spacing::SPACE_2
        };
        let plot = egui::Rect::from_min_max(
            egui::pos2(tile.left(), (tile.top() + top_pad).min(tile.bottom())),
            egui::pos2(tile.right(), (tile.bottom() - 1.0).max(tile.top())),
        );
        draw_static_histogram_bars(painter, plot, moments, resolved, frame);
        painter.line_segment(
            [tile.left_bottom(), tile.right_bottom()],
            egui::Stroke::new(1.0, frame.rule),
        );
    } else {
        let sem = semantic(mode.is_dark());
        let box_rect = tile.shrink(spacing::SPACE_2);
        if box_rect.width() > 2.0 && box_rect.height() > 2.0 {
            painter.rect_stroke(
                box_rect,
                meridian_design::radius::CONTROL,
                egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
                egui::StrokeKind::Inside,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_engine::{Distribution, SemanticType};
    use brightfield_workbench::persist::GridScale;

    fn numeric_column(name: &str, min: f64, max: f64, skew: f64) -> ColumnProfile {
        let span = max - min;
        ColumnProfile {
            name: name.to_owned(),
            type_name: "DOUBLE".to_owned(),
            non_null: 100,
            nulls: 0,
            distinct: 100,
            min: Some(min.to_string()),
            max: Some(max.to_string()),
            semantic: SemanticType::NotAsked,
            temporal: None,
            top: None,
            example: None,
            moments: Some(ColumnMoments {
                mean: min + span * 0.4,
                median: min + span * 0.35,
                p5: Some(min + span * 0.05),
                lower_quartile: Some(min + span * 0.25),
                upper_quartile: Some(min + span * 0.75),
                p95: Some(min + span * 0.95),
                skew: Some(skew),
                sd: Some(span * 0.2),
                distinct: 100,
                min,
                max,
                distribution: Distribution::Bins(vec![10, 30, 50, 10]),
            }),
            distinct_approximate: false,
            top_values: Vec::new(),
        }
    }

    #[test]
    fn heading_strip_draws_all_fields_and_returns_clicked_field() {
        let ctx = egui::Context::default();
        crate::design::apply(&ctx, Mode::Light);

        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, HEADING_HEIGHT));
        let sort = GridSort {
            field: SortField::Name,
            descending: false,
        };
        let mut drawn = HeadingStripDrawn {
            rect: egui::Rect::NOTHING,
            headings: Vec::new(),
            sort,
        };
        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            },
            |ui| {
                let (d, clicked) =
                    draw_heading_strip_recorded(ui, rect, &SORT_FIELDS, sort, Mode::Light);
                drawn = d;
                assert_eq!(clicked, None);
            },
        );
        assert_eq!(
            drawn.headings.iter().map(|(f, _)| *f).collect::<Vec<_>>(),
            SORT_FIELDS.to_vec()
        );
        let texts = text_ink::flattened_text(&out.shapes);
        for word in ["index", "name", "valid", "median", "range"] {
            assert!(
                texts.iter().any(|t| t.text == word),
                "missing {word}: {texts:?}"
            );
        }
        assert!(
            texts.iter().any(|t| t.text == "\u{2191}"),
            "missing ascending arrow: {texts:?}"
        );
        assert!(text_ink::collisions(&texts).is_empty());

        let median_at = drawn
            .headings
            .iter()
            .find(|(f, _)| *f == SortField::Median)
            .unwrap()
            .1
            .center();
        let mut clicked = None;
        for events in [
            vec![egui::Event::PointerMoved(median_at)],
            vec![
                egui::Event::PointerMoved(median_at),
                egui::Event::PointerButton {
                    pos: median_at,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::default(),
                },
            ],
            vec![
                egui::Event::PointerMoved(median_at),
                egui::Event::PointerButton {
                    pos: median_at,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::default(),
                },
            ],
        ] {
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(rect),
                    events,
                    ..Default::default()
                },
                |ui| {
                    if let Some(f) = draw_heading_strip(ui, rect, &SORT_FIELDS, sort, Mode::Light) {
                        clicked = Some(f);
                    }
                },
            );
        }
        assert_eq!(clicked, Some(SortField::Median));
    }

    #[test]
    fn value_strip_and_quartile_ladder_map_through_linear_log_and_symlog_scales() {
        let ctx = egui::Context::default();
        crate::design::apply(&ctx, Mode::Light);

        let col = numeric_column("pop", 1.0, 1000.0, 4.2);
        let moments = col.moments.as_ref().unwrap();
        let row_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 128.0));

        for (chosen, expected_scale) in [
            (GridScale::Linear, ScaleType::Linear),
            (GridScale::Auto, ScaleType::Log),
            (GridScale::Symlog, ScaleType::Symlog),
        ] {
            let resolved = crate::grid_scale::resolve(chosen, Some(moments));
            assert_eq!(resolved.scale, expected_scale);

            let mut tile_rect = egui::Rect::NOTHING;
            let mut row_drawn = None;
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(row_rect),
                    ..Default::default()
                },
                |ui| {
                    row_drawn = Some(draw_chart_row(
                        ui,
                        row_rect,
                        &col,
                        &mut tile_rect,
                        &resolved,
                        Mode::Light,
                    ));
                },
            );
            let drawn = row_drawn.unwrap();
            assert_eq!(drawn.tile_rect, tile_rect);
            assert!(!drawn.stacked);
            let strip = drawn.value_strip.expect("value strip");
            assert!(strip.ticks > 0);
            assert!((strip.rect.height() - STRIP_HEIGHT).abs() < f32::EPSILON);

            let ladder = drawn.quartile_ladder.expect("quartile ladder");
            assert!((ladder.rect.height() - LADDER_HEIGHT).abs() < f32::EPSILON);
            let mapper = ScaleMapper::new(tile_rect, moments, &resolved, None, 1.0);
            assert!((ladder.p5_x.unwrap() - mapper.map(moments.p5.unwrap()).unwrap()).abs() < 0.01);
            assert!(
                (ladder.p25_x.unwrap() - mapper.map(moments.lower_quartile.unwrap()).unwrap())
                    .abs()
                    < 0.01
            );
            assert!((ladder.median_x.unwrap() - mapper.map(moments.median).unwrap()).abs() < 0.01);
            assert!(
                (ladder.p75_x.unwrap() - mapper.map(moments.upper_quartile.unwrap()).unwrap())
                    .abs()
                    < 0.01
            );
            assert!(
                (ladder.p95_x.unwrap() - mapper.map(moments.p95.unwrap()).unwrap()).abs() < 0.01
            );
        }
    }

    #[test]
    fn scale_note_paints_without_text_collision() {
        let ctx = egui::Context::default();
        crate::design::apply(&ctx, Mode::Light);

        let skewed = numeric_column("pop", 1.0, 1000.0, 4.2);
        let neg = numeric_column("lon", -124.0, -114.0, 0.2);
        let row_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 128.0));

        for (col, grid_scale, want_note) in [
            (&skewed, GridScale::Auto, "log x"),
            (&neg, GridScale::Log, "linear: has zeros or negatives"),
        ] {
            let resolved = crate::grid_scale::resolve(grid_scale, col.moments.as_ref());
            let mut tile_rect = egui::Rect::NOTHING;
            let mut drawn = None;
            let out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(row_rect),
                    ..Default::default()
                },
                |ui| {
                    drawn = Some(draw_chart_row(
                        ui,
                        row_rect,
                        col,
                        &mut tile_rect,
                        &resolved,
                        Mode::Light,
                    ));
                },
            );
            let drawn = drawn.unwrap();
            let (note, rect) = drawn.scale_note.expect("scale note drawn");
            assert_eq!(note, want_note);
            assert!(row_rect.contains_rect(rect));
            let texts = text_ink::flattened_text(&out.shapes);
            assert!(text_ink::collisions(&texts).is_empty(), "{texts:?}");
        }
    }

    #[test]
    fn narrow_row_stacks_receipt_above_tile_and_handles_omitted_columns() {
        let ctx = egui::Context::default();
        crate::design::apply(&ctx, Mode::Light);

        let empty = ColumnProfile {
            name: "all_null".to_owned(),
            type_name: "VARCHAR".to_owned(),
            non_null: 0,
            nulls: 50,
            distinct: 0,
            min: None,
            max: None,
            semantic: SemanticType::NotAsked,
            temporal: None,
            top: None,
            example: None,
            moments: None,
            distinct_approximate: false,
            top_values: Vec::new(),
        };
        let narrow = egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(340.0, row_height_for_width(340.0)),
        );
        let resolved = crate::grid_scale::resolve(GridScale::Auto, None);
        let mut tile_rect = egui::Rect::NOTHING;
        let mut drawn = None;
        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(narrow),
                ..Default::default()
            },
            |ui| {
                let row_ctx = ChartRowContext {
                    column: &empty,
                    heading: None,
                    glyph: crate::type_glyph::glyph_for(
                        &empty.semantic,
                        &empty.type_name,
                        None,
                        false,
                    ),
                    resolved: &resolved,
                    plot_x_scale: None,
                    plot_x_start: None,
                    divisor: 1.0,
                    omission: Some("no tile — no values at all"),
                    static_bars: false,
                };
                drawn = Some(draw_chart_row_with(
                    ui,
                    narrow,
                    &row_ctx,
                    &mut tile_rect,
                    Mode::Light,
                ));
            },
        );
        let drawn = drawn.unwrap();
        assert!(drawn.stacked);
        assert!(drawn.receipt_rect.bottom() <= drawn.tile_rect.top() + 0.5);
        assert!(drawn.value_strip.is_none());
        assert!(drawn.quartile_ladder.is_none());
        assert_eq!(
            drawn.omission.as_deref(),
            Some("no tile — no values at all")
        );
        let texts = text_ink::flattened_text(&out.shapes);
        assert!(text_ink::collisions(&texts).is_empty());
    }
}
