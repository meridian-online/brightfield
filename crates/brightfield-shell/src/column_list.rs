//! **Column list mode for the grid's columns view**: one compact 30-point
//! line per column carrying sequence index, type glyph, name, a bare
//! brushable sparkline (the column's shared tile, or an omission box with the
//! reason on hover), valid share, median (top value for text), and range
//! (distinct count for text). Clicking a line outside its live sparkline
//! opens that column's full chart row directly beneath it. The `example`
//! switch sits directly above the sparkline column in the aligned heading
//! strip and puts one value from each column in place of its sparkline.

use std::collections::{BTreeMap, BTreeSet};

use brightfield_engine::ColumnProfile;
use brightfield_render::scale::Scale;
use brightfield_spec::layout::ScaleType;
use brightfield_workbench::chrome;
use brightfield_workbench::persist::{GridScale, GridSort, SortField};
use meridian_design::{control, radius, semantic, spacing, typography};

use crate::column_header::{column_header_frame, GridDensity};
use crate::column_rows::{
    draw_chart_row_with, draw_static_histogram_bars, heading_hover, heading_label,
    row_height_for_width, row_slots, ChartRowContext, ChartRowDrawn, HeadingStripDrawn,
    HEADING_HEIGHT, SORT_FIELDS,
};
use crate::design::Mode;
use crate::grid_scale::{resolve, Resolved};
use crate::receipt::list_summary;
use crate::text_ink;
use crate::type_glyph::Glyph;

/// Height of a single column line in the column list, in logical points.
pub const LINE_HEIGHT: f32 = 30.0;

const SPARK_HEIGHT: f32 = 22.0;

/// The `example` switch's word at the heading strip's trailing end.
pub const EXAMPLE_LABEL: &str = "example";

/// The heading strip must be this wide before it gives room to the `example`
/// switch in the sparkline column header, keeping narrow strips uncluttered.
const EXAMPLE_SWITCH_FROM: f32 = 260.0;

fn examples_id() -> egui::Id {
    egui::Id::new("column-list-show-example")
}

/// Whether the column lists show each column's example value in place of its
/// sparkline. One choice for the window, held for the session and never saved,
/// as a list's open lines are.
#[must_use]
pub fn showing_examples(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(examples_id()).unwrap_or(false))
}

/// Whether a list whose heading strip is `heading` shows example values:
/// the window's choice, where the strip has room for the switch that turns it
/// off. A narrower list keeps its sparklines, so it never shows examples it
/// gives no way out of.
#[must_use]
pub fn shows_examples_in(ctx: &egui::Context, heading: egui::Rect) -> bool {
    heading.width() >= EXAMPLE_SWITCH_FROM && showing_examples(ctx)
}

/// Set whether the column lists show example values in place of sparklines.
pub fn set_showing_examples(ctx: &egui::Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(examples_id(), on));
}
const LINE_FONT_SIZE: f32 = typography::UI_SIZE - 1.0;

/// Per-column tile metadata indexed by column name for [`draw_column_list`].
#[derive(Clone, Debug)]
pub struct TileEntry<'a> {
    /// 1-based sequence index in the source table (`None` uses `column_index + 1`).
    pub source_index: Option<usize>,
    /// Index of the column's plot in [`crate::app::ChartDoc::composed`], if a
    /// live tile was generated for it.
    pub plot_index: Option<usize>,
    /// Qualified heading (for example `revenue · £`), when different from name.
    pub heading: Option<&'a str>,
    /// Column type glyph override (`None` falls back via [`crate::type_glyph::glyph_for`]).
    pub glyph: Option<Glyph>,
    /// Whether the tile is a binned histogram subject to the pane scale switch.
    pub is_histogram: bool,
    /// Composed x scale from the column's live plot handle, when available.
    pub plot_x_scale: Option<&'a Scale>,
    /// Left plot margin offset inside the open row tile, when available.
    pub plot_x_start: Option<f32>,
    /// Display divisor applied by the tile's bin expression (`1.0` when raw).
    pub divisor: f64,
    /// Generator omission reason when this column has no tile.
    pub omission: Option<&'a str>,
    /// Whether to draw static preview histogram bars when no live tile backs
    /// this column.
    pub static_bars: bool,
}

impl Default for TileEntry<'_> {
    fn default() -> Self {
        Self {
            source_index: None,
            plot_index: None,
            heading: None,
            glyph: None,
            is_histogram: false,
            plot_x_scale: None,
            plot_x_start: None,
            divisor: 1.0,
            omission: None,
            static_bars: false,
        }
    }
}

/// Mapping from column names to tile metadata and generator omissions.
#[derive(Clone, Debug, Default)]
pub struct TileIndex<'a> {
    entries: BTreeMap<String, TileEntry<'a>>,
}

impl<'a> TileIndex<'a> {
    /// Empty tile index.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Record tile metadata or omission for `column`.
    pub fn insert(&mut self, column: impl Into<String>, entry: TileEntry<'a>) {
        self.entries.insert(column.into(), entry);
    }

    /// Look up tile metadata for `column`.
    #[must_use]
    pub fn get(&self, column: &str) -> Option<&TileEntry<'a>> {
        self.entries.get(column)
    }
}

/// Geometry of a single 30-point column line inside `line_rect`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineSlots {
    /// Full 30-point row rectangle.
    pub line: egui::Rect,
    /// Sequence index column.
    pub index: egui::Rect,
    /// Type glyph column.
    pub glyph: egui::Rect,
    /// Column name slot.
    pub name: egui::Rect,
    /// Bare sparkline or empty omission placeholder box.
    pub spark: egui::Rect,
    /// Valid share readout.
    pub valid: egui::Rect,
    /// Median readout (or most frequent value for text columns).
    pub median: egui::Rect,
    /// Range readout (or distinct count for text columns).
    pub range: egui::Rect,
}

/// Compute horizontal slots inside one `LINE_HEIGHT` line at `line_rect`'s width.
#[must_use]
pub fn line_slots(line_rect: egui::Rect) -> LineSlots {
    let inner = line_rect.shrink2(egui::vec2(spacing::SPACE_4, 0.0));
    let narrow = inner.width() < 420.0;
    let gap = if narrow { 3.0_f32 } else { spacing::SPACE_2 };
    let avail = (inner.width() - 6.0 * gap).max(0.0);

    let index_w = (if narrow { 23.0_f32 } else { 28.0_f32 }).min(avail * 0.085);
    let glyph_w = (if narrow { 13.0_f32 } else { 15.0_f32 }).min(avail * 0.05);
    let valid_w = (if narrow { 41.0_f32 } else { 48.0_f32 }).min(avail * 0.16);
    let spark_w = if narrow {
        58.0
    } else {
        (avail * 0.19).clamp(80.0, 148.0)
    }
    .min((avail - index_w - glyph_w - valid_w).max(0.0));

    let remaining = (avail - index_w - glyph_w - valid_w - spark_w).max(0.0);
    let name_w = (remaining * 0.35).max(36.0).min(remaining);
    let stat_rem = (remaining - name_w).max(0.0);
    let median_w = stat_rem * 0.40;
    let range_w = (stat_rem - median_w).max(0.0);

    let y0 = line_rect.top();
    let h = line_rect.height().max(0.0);
    let mut x = inner.left();
    let mut take = |w: f32| {
        let r = egui::Rect::from_min_size(egui::pos2(x, y0), egui::vec2(w.max(0.0), h));
        x += w.max(0.0) + gap;
        r
    };

    let index = take(index_w);
    let glyph = take(glyph_w);
    let name = take(name_w);
    let spark_outer = take(spark_w);
    let spark_h = SPARK_HEIGHT.min((h - 4.0).max(1.0)).max(0.0);
    let spark_y = line_rect.center().y - spark_h * 0.5;
    let spark = egui::Rect::from_min_size(
        egui::pos2(spark_outer.left(), spark_y),
        egui::vec2(spark_outer.width(), spark_h),
    );
    let valid = take(valid_w);
    let median = take(median_w);
    let range = take(range_w);

    LineSlots {
        line: line_rect,
        index,
        glyph,
        name,
        spark,
        valid,
        median,
        range,
    }
}

/// Vertical layout item planned before painting so the chart composer knows
/// which tiles are visible and whether each appears as a bare sparkline or a
/// full open chart row.
#[derive(Clone, Debug, PartialEq)]
pub struct PlannedListItem {
    /// Index into `columns`.
    pub column_index: usize,
    /// Sequence position (`0..order.len()`).
    pub order_position: usize,
    /// Column name.
    pub column: String,
    /// Outer 30-point line rectangle.
    pub line_rect: egui::Rect,
    /// Interior line slot rectangles.
    pub slots: LineSlots,
    /// Whether this line is currently expanded into its chart row.
    pub open: bool,
    /// Expanded chart row rectangle when `open` is true.
    pub open_row_rect: Option<egui::Rect>,
    /// Tile rectangle inside `open_row_rect` when `open` is true.
    pub open_tile_rect: Option<egui::Rect>,
    /// Whether the 30-point line visibly intersects the scrollable list area.
    pub line_visible: bool,
    /// Whether the expanded chart row visibly intersects the scrollable list area.
    pub open_row_visible: bool,
}

/// Complete planned vertical layout of the column list for a frame.
#[derive(Clone, Debug, PartialEq)]
pub struct ListPlan {
    /// Top heading strip rectangle.
    pub heading_rect: egui::Rect,
    /// Scrollable list viewport rectangle below `heading_rect`.
    pub list_area: egui::Rect,
    /// Planned entries in `order`.
    pub items: Vec<PlannedListItem>,
    /// Total stacked height of all lines and open chart rows.
    pub total_height: f32,
    /// Vertical scroll reach below the heading strip.
    pub scroll_reach: f32,
    /// Whether closed lines show the column's example value in place of its
    /// sparkline, so no sparkline tile is placed in them. Set from
    /// [`shows_examples_in`] by the caller; [`plan_list_layout`] leaves it off.
    pub examples: bool,
}

fn strictly_intersects(a: egui::Rect, b: egui::Rect) -> bool {
    let hit = a.intersect(b);
    hit.width() > 1.0 && hit.height() > 1.0
}

/// Compute the vertical layout and visibility of every line (and any open
/// chart row beneath it) in `order` inside `rect` at vertical `scroll`.
#[must_use]
pub fn plan_list_layout(
    rect: egui::Rect,
    columns: &[ColumnProfile],
    order: &[usize],
    open: &BTreeSet<String>,
    scroll: f32,
) -> ListPlan {
    let heading_h = HEADING_HEIGHT.min(rect.height().max(0.0));
    let heading_rect =
        egui::Rect::from_min_size(rect.min, egui::vec2(rect.width().max(0.0), heading_h));
    let list_area = egui::Rect::from_min_max(
        egui::pos2(rect.left(), heading_rect.bottom()),
        egui::pos2(
            rect.right().max(rect.left()),
            rect.bottom().max(heading_rect.bottom()),
        ),
    );
    let width = list_area.width().max(0.0);
    let row_h = row_height_for_width(width);

    let mut items = Vec::with_capacity(order.len());
    let mut cursor = 0.0_f32;
    for (order_pos, &col_idx) in order.iter().enumerate() {
        let Some(profile) = columns.get(col_idx) else {
            continue;
        };
        let line_top = list_area.top() + cursor - scroll;
        let line_rect = egui::Rect::from_min_size(
            egui::pos2(list_area.left(), line_top),
            egui::vec2(width, LINE_HEIGHT),
        );
        let slots = line_slots(line_rect);
        let is_open = open.contains(&profile.name);
        cursor += LINE_HEIGHT;

        let (open_row_rect, open_tile_rect, open_row_visible) = if is_open {
            let row_rect = egui::Rect::from_min_size(
                egui::pos2(list_area.left(), line_rect.bottom()),
                egui::vec2(width, row_h),
            );
            let tile_rect = row_slots(row_rect).tile;
            cursor += row_h;
            let row_vis = strictly_intersects(row_rect, list_area);
            (Some(row_rect), Some(tile_rect), row_vis)
        } else {
            (None, None, false)
        };

        let line_visible = strictly_intersects(line_rect, list_area);
        items.push(PlannedListItem {
            column_index: col_idx,
            order_position: order_pos,
            column: profile.name.clone(),
            line_rect,
            slots,
            open: is_open,
            open_row_rect,
            open_tile_rect,
            line_visible,
            open_row_visible,
        });
    }

    let scroll_reach = (cursor - list_area.height()).max(0.0);
    ListPlan {
        heading_rect,
        list_area,
        items,
        total_height: cursor,
        scroll_reach,
        examples: false,
    }
}

/// Compute vertical scroll reach for a list viewport of `size` points without
/// allocating per-line items.
#[must_use]
pub(crate) fn list_scroll_reach(
    size: egui::Vec2,
    columns: &[ColumnProfile],
    order: &[usize],
    open: &BTreeSet<String>,
) -> f32 {
    let width = size.x.max(0.0);
    let height = size.y.max(0.0);
    let heading_h = HEADING_HEIGHT.min(height);
    let list_h = (height - heading_h).max(0.0);
    let row_h = row_height_for_width(width);
    let mut cursor = 0.0_f32;
    for &col_idx in order {
        let Some(profile) = columns.get(col_idx) else {
            continue;
        };
        cursor += LINE_HEIGHT;
        if open.contains(&profile.name) {
            cursor += row_h;
        }
    }
    (cursor - list_h).max(0.0)
}

/// Recorded geometry of a single painted 30-point column line.
#[derive(Clone, Debug, PartialEq)]
pub struct ListLineDrawn {
    /// Column name.
    pub column: String,
    /// 1-based source sequence index shown in the leading column.
    pub index: usize,
    /// Full 30-point line rectangle.
    pub line_rect: egui::Rect,
    /// Clipped visible portion of [`Self::line_rect`] inside the list viewport.
    pub visible_rect: egui::Rect,
    /// Index text box.
    pub index_rect: egui::Rect,
    /// Type glyph box.
    pub glyph_rect: egui::Rect,
    /// Tabler icon name of the painted type glyph.
    pub glyph: Glyph,
    /// Name text box.
    pub name_rect: egui::Rect,
    /// Sparkline (or empty omission placeholder) box.
    pub spark_rect: egui::Rect,
    /// Valid share text box.
    pub valid_rect: egui::Rect,
    /// Median (or top value) text box.
    pub median_rect: egui::Rect,
    /// Range (or distinct count) text box.
    pub range_rect: egui::Rect,
    /// Formatted valid share string.
    pub valid_text: String,
    /// Formatted median or top string.
    pub median_text: String,
    /// Formatted range or distinct string.
    pub range_text: String,
    /// Whether this line was open during the frame.
    pub open: bool,
    /// Generator omission reason when this column has no tile.
    pub omission: Option<String>,
    /// The example value drawn in the sparkline's place, when the list shows
    /// examples and the column has one.
    pub example: Option<String>,
}

/// Complete painted record of the column list for assertions and hit inspection.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnListDrawn {
    /// Sortable heading strip drawn above the list.
    pub heading: HeadingStripDrawn,
    /// Visible column lines drawn during the frame.
    pub lines: Vec<ListLineDrawn>,
    /// Expanded chart rows drawn beneath open lines during the frame.
    pub open_rows: Vec<ChartRowDrawn>,
    /// Column names whose live tile was drawn on screen during the frame.
    pub tiles_drawn: Vec<String>,
    /// The `example` switch's box, when the heading strip had room for it.
    pub example_switch: Option<egui::Rect>,
    /// Whether the lines showed example values in place of sparklines.
    pub examples: bool,
}

/// Outcome returned by [`draw_column_list`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListOutcome {
    /// Heading field clicked this frame to change sort order, if any.
    pub clicked_sort: Option<SortField>,
    /// Column names whose live tile was drawn on screen this frame.
    pub tiles_drawn: Vec<String>,
    /// Whether the `example` switch was clicked this frame. The click has
    /// already flipped [`showing_examples`]; the next frame draws it.
    pub toggled_examples: bool,
}

/// Full outcome returned by [`draw_column_list_at`], combining [`ListOutcome`]
/// with the painted geometry in [`ColumnListDrawn`].
#[derive(Clone, Debug, PartialEq)]
pub struct ListDraw {
    /// Summary outcome matching [`draw_column_list`].
    pub outcome: ListOutcome,
    /// Detailed geometry record for every painted line, open row, and heading.
    pub drawn: ColumnListDrawn,
}

fn paint_fitted_text(
    painter: &egui::Painter,
    slot: egui::Rect,
    text: &str,
    font: egui::FontId,
    ink: egui::Color32,
    right_align: bool,
) {
    if slot.width() <= 1.0 || slot.height() <= 1.0 || text.is_empty() {
        return;
    }
    let galley = text_ink::fit(painter, text, font, slot.width(), ink);
    let x = if right_align {
        (slot.right() - galley.size().x).max(slot.left())
    } else {
        slot.left()
    };
    let y = slot.center().y - galley.size().y * 0.5;
    painter.galley(egui::pos2(x, y), galley, ink);
}

fn draw_open_spark_indicator(painter: &egui::Painter, rect: egui::Rect, mode: Mode) {
    let sem = semantic(mode.is_dark());
    painter.rect_stroke(
        rect,
        radius::CONTROL,
        egui::Stroke::new(1.0, chrome::colour(sem.borders.control)),
        egui::StrokeKind::Inside,
    );
    let mid = rect.center();
    let dx = 4.0_f32.min(rect.width() * 0.2);
    let dy = 2.5_f32.min(rect.height() * 0.25);
    let ink = chrome::colour(sem.text.secondary);
    let stroke = egui::Stroke::new(1.25, ink);
    painter.line_segment(
        [
            egui::pos2(mid.x - dx, mid.y - dy * 0.5),
            egui::pos2(mid.x, mid.y + dy * 0.7),
        ],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(mid.x, mid.y + dy * 0.7),
            egui::pos2(mid.x + dx, mid.y - dy * 0.5),
        ],
        stroke,
    );
}

fn draw_omitted_spark_box(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    spark_rect: egui::Rect,
    clip: egui::Rect,
    column: &str,
    reason: &str,
    mode: Mode,
) -> bool {
    let sem = semantic(mode.is_dark());
    if spark_rect.width() > 2.0 && spark_rect.height() > 2.0 {
        painter.rect_stroke(
            spark_rect,
            radius::CONTROL,
            egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
            egui::StrokeKind::Inside,
        );
    }
    let hit = spark_rect.intersect(clip);
    if hit.width() > 0.0 && hit.height() > 0.0 {
        let response = ui
            .interact(
                hit,
                ui.id().with(("list-omitted-spark", column)),
                egui::Sense::click(),
            )
            .on_hover_text(reason);
        return response.clicked();
    }
    false
}

/// Register click handlers on the leading and trailing regions of a column line
/// surrounding `spark_rect`, returning `(hovered, clicked)` without intercepting
/// pointer events inside `spark_rect`.
fn sense_line_edges(
    ui: &mut egui::Ui,
    line_rect: egui::Rect,
    spark_rect: egui::Rect,
    clip: egui::Rect,
    column: &str,
) -> (bool, bool) {
    let mut hovered = false;
    let mut clicked = false;
    for (tag, edge) in [
        (
            "list-line-left",
            egui::Rect::from_min_max(
                line_rect.min,
                egui::pos2(spark_rect.left(), line_rect.bottom()),
            ),
        ),
        (
            "list-line-right",
            egui::Rect::from_min_max(
                egui::pos2(spark_rect.right(), line_rect.top()),
                line_rect.max,
            ),
        ),
    ] {
        let hit = edge.intersect(clip);
        if hit.width() > 0.0 && hit.height() > 0.0 {
            let resp = ui.interact(hit, ui.id().with((tag, column)), egui::Sense::click());
            hovered |= resp.hovered();
            clicked |= resp.clicked();
        }
    }
    (hovered, clicked)
}

/// Compute the `example` switch rectangle centred inside `spark_slot` when the
/// heading strip is wide enough to show it.
fn example_switch_rect(
    ui: &egui::Ui,
    strip: egui::Rect,
    spark_slot: egui::Rect,
) -> Option<egui::Rect> {
    if strip.width() < EXAMPLE_SWITCH_FROM || strip.height() <= 0.0 || spark_slot.width() <= 2.0 {
        return None;
    }
    let font = egui::FontId::proportional(typography::UI_SIZE - 1.0);
    let label_w = ui
        .painter()
        .layout_no_wrap(EXAMPLE_LABEL.to_owned(), font, egui::Color32::PLACEHOLDER)
        .size()
        .x;
    let box_w = (label_w + 2.0 * spacing::SPACE_2).min(spark_slot.width());
    let cx = spark_slot.center().x;
    Some(egui::Rect::from_min_max(
        egui::pos2(cx - box_w * 0.5, strip.top() + 3.0),
        egui::pos2(cx + box_w * 0.5, strip.bottom() - 3.0),
    ))
}

/// Paint the `example` switch in `switch`, filled while `on`, and return
/// `(visible_hit_rect, clicked)`.
fn draw_example_switch(
    ui: &mut egui::Ui,
    strip: egui::Rect,
    switch: egui::Rect,
    on: bool,
    mode: Mode,
) -> (Option<egui::Rect>, bool) {
    let hit = switch.intersect(ui.clip_rect().intersect(strip));
    if hit.width() <= 0.0 || hit.height() <= 0.0 {
        return (None, false);
    }
    let response = ui
        .interact(
            hit,
            ui.id().with("column-list-example"),
            egui::Sense::click(),
        )
        .on_hover_text(if on {
            "Show each column's sparkline"
        } else {
            "Show one value from each column in place of its sparkline"
        });
    if response.has_focus() {
        meridian_egui::widgets::focus_ring_for(ui, &response);
    }
    let sem = semantic(mode.is_dark());
    let painter = ui.painter().with_clip_rect(strip);
    if on {
        painter.rect_filled(
            switch,
            radius::CONTROL,
            chrome::colour(sem.rows.hover_background),
        );
        painter.rect_stroke(
            switch,
            radius::CONTROL,
            egui::Stroke::new(1.0, chrome::colour(sem.borders.control)),
            egui::StrokeKind::Inside,
        );
    }
    let ink = if on {
        chrome::colour(sem.text.primary)
    } else if response.hovered() {
        chrome::colour(sem.text.secondary)
    } else {
        chrome::colour(sem.text.muted)
    };
    let font = egui::FontId::proportional(typography::UI_SIZE - 1.0);
    let galley = text_ink::fit(&painter, EXAMPLE_LABEL, font, switch.width(), ink);
    let pos = switch.center() - galley.size() * 0.5;
    painter.galley(pos, galley, ink);
    (Some(hit), response.clicked())
}

/// Draw the column list's sortable heading strip aligned to [`line_slots`],
/// placing the `example` toggle switch directly over the sparkline column (or
/// leaving that column as an empty spacer on narrow strips).
fn draw_list_heading_strip(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    sort: GridSort,
    examples: bool,
    mode: Mode,
) -> (
    HeadingStripDrawn,
    Option<SortField>,
    Option<egui::Rect>,
    bool,
) {
    let mut drawn = HeadingStripDrawn {
        rect,
        headings: Vec::new(),
        sort,
    };
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return (drawn, None, None, false);
    }

    let sem = semantic(mode.is_dark());
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 0.0, chrome::colour(sem.rows.header_background));
    painter.line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        egui::Stroke::new(1.0, chrome::colour(sem.rows.row_border)),
    );

    let slots = line_slots(rect);
    let index_slot = egui::Rect::from_min_max(
        egui::pos2(slots.index.left(), rect.top()),
        egui::pos2(slots.glyph.right(), rect.bottom()),
    );
    let heading_slots: [(SortField, egui::Rect, bool); 5] = [
        (SortField::Index, index_slot, false),
        (SortField::Name, slots.name, false),
        (SortField::Valid, slots.valid, true),
        (SortField::Median, slots.median, true),
        (SortField::Range, slots.range, true),
    ];

    let font = egui::FontId::proportional(typography::UI_SIZE - 1.0);
    let arrow_gap = spacing::SPACE_1;
    let arrow_w = painter
        .layout_no_wrap(
            "\u{2191}".to_owned(),
            font.clone(),
            egui::Color32::PLACEHOLDER,
        )
        .size()
        .x;

    let clip = ui.clip_rect().intersect(rect);
    let mut clicked = None;
    for (idx, (field, slot, right_align)) in heading_slots.into_iter().enumerate() {
        debug_assert_eq!(field, SORT_FIELDS[idx]);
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
            let label_w = galley.size().x;
            let total_w = label_w + arrow_reserve;
            let label_x = if right_align {
                (slot.right() - total_w).max(slot.left())
            } else {
                slot.left()
            };
            let pos = egui::pos2(label_x, slot.center().y - galley.size().y / 2.0);
            painter.galley(pos, galley, ink);

            if is_active {
                let arrow = if sort.descending {
                    "\u{2193}"
                } else {
                    "\u{2191}"
                };
                let arrow_pos_x = label_x + label_w + arrow_gap;
                if arrow_pos_x + arrow_w <= slot.right() + 0.5 {
                    let agalley = painter.layout_no_wrap(arrow.to_owned(), font.clone(), ink);
                    let apos = egui::pos2(arrow_pos_x, slot.center().y - agalley.size().y / 2.0);
                    painter.galley(apos, agalley, ink);
                }
            }
        }

        drawn.headings.push((field, hit));
    }

    let (example_switch, toggled_examples) = example_switch_rect(ui, rect, slots.spark)
        .map_or((None, false), |switch| {
            draw_example_switch(ui, rect, switch, examples, mode)
        });

    (drawn, clicked, example_switch, toggled_examples)
}

/// Borrowed table profiles, tile metadata, and view settings shared by
/// [`draw_column_list`], [`draw_column_list_at`], and `draw_column_list_planned`.
pub struct ColumnListView<'a, 't> {
    /// Profiles of the table's columns.
    pub columns: &'a [ColumnProfile],
    /// Per-column tile metadata and omissions indexed by column name.
    pub tiles: &'a TileIndex<'t>,
    /// Active sort column and direction for the heading strip.
    pub sort: GridSort,
    /// Active scale choice for numeric histograms.
    pub scale: GridScale,
    /// Whether live sparklines accept brush drags.
    pub brush_enabled: bool,
    /// Light or dark theme mode.
    pub mode: Mode,
}

/// Draw the sortable heading strip and scrollable column list at `scroll`
/// inside `rect`, returning both [`ListOutcome`] and [`ColumnListDrawn`].
pub fn draw_column_list_at(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    view: &ColumnListView<'_, '_>,
    order: &[usize],
    open: &mut BTreeSet<String>,
    scroll: f32,
) -> ListDraw {
    let mut plan = plan_list_layout(rect, view.columns, order, open, scroll);
    plan.examples = shows_examples_in(ui.ctx(), plan.heading_rect);
    draw_column_list_planned(ui, &plan, view, open)
}

/// Draw the sortable heading strip and scrollable column list from a
/// precomputed [`ListPlan`], returning [`ListOutcome`] and [`ColumnListDrawn`].
pub(crate) fn draw_column_list_planned(
    ui: &mut egui::Ui,
    plan: &ListPlan,
    view: &ColumnListView<'_, '_>,
    open: &mut BTreeSet<String>,
) -> ListDraw {
    let ColumnListView {
        columns,
        tiles,
        sort,
        scale,
        brush_enabled,
        mode,
    } = *view;
    let examples = plan.examples;
    let (heading, clicked_sort, example_switch, toggled_examples) =
        draw_list_heading_strip(ui, plan.heading_rect, sort, examples, mode);
    if toggled_examples {
        set_showing_examples(ui.ctx(), !examples);
        ui.ctx().request_repaint();
    }

    let mut drawn_lines = Vec::new();
    let mut drawn_open_rows = Vec::new();
    let mut tiles_drawn = Vec::new();

    if plan.list_area.width() <= 0.0 || plan.list_area.height() <= 0.0 {
        return ListDraw {
            outcome: ListOutcome {
                clicked_sort,
                tiles_drawn: Vec::new(),
                toggled_examples,
            },
            drawn: ColumnListDrawn {
                heading,
                lines: Vec::new(),
                open_rows: Vec::new(),
                tiles_drawn: Vec::new(),
                example_switch,
                examples,
            },
        };
    }

    let sem = semantic(mode.is_dark());
    let frame = column_header_frame(GridDensity::Row, mode);
    let font = egui::FontId::proportional(LINE_FONT_SIZE);
    let mut rows_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(plan.list_area)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    rows_ui.shrink_clip_rect(plan.list_area);
    let clip = rows_ui.clip_rect();

    let mut toggle_column: Option<String> = None;

    for item in &plan.items {
        let Some(profile) = columns.get(item.column_index) else {
            continue;
        };
        if !item.line_visible && !item.open_row_visible {
            continue;
        }

        let entry = tiles.get(&profile.name);
        let omission = entry.and_then(|e| e.omission);
        let has_tile = entry.and_then(|e| e.plot_index).is_some() && omission.is_none();
        let static_bars = entry.is_some_and(|e| e.static_bars) && omission.is_none() && !has_tile;
        let is_histogram = entry.is_some_and(|e| e.is_histogram);
        let resolved = if (has_tile || static_bars) && is_histogram {
            resolve(scale, profile.moments.as_ref())
        } else {
            Resolved {
                scale: ScaleType::Linear,
                note: None,
            }
        };
        let glyph = entry.and_then(|e| e.glyph).unwrap_or_else(|| {
            crate::type_glyph::glyph_for(&profile.semantic, &profile.type_name, None, false)
        });
        let heading_label = entry.and_then(|e| e.heading).unwrap_or(&profile.name);

        if item.line_visible {
            let line_painter = rows_ui
                .painter()
                .with_clip_rect(item.line_rect.intersect(clip));
            let line_hit = item.line_rect.intersect(clip);
            let live_spark = brush_enabled && has_tile && !item.open && !examples;
            let example = if examples && !item.open {
                profile.example.as_deref()
            } else {
                None
            };

            let mut hovered = false;
            if live_spark {
                let (h, c) = sense_line_edges(
                    &mut rows_ui,
                    item.line_rect,
                    item.slots.spark,
                    clip,
                    &profile.name,
                );
                hovered |= h;
                if c {
                    toggle_column = Some(profile.name.clone());
                }
            } else if line_hit.width() > 0.0 && line_hit.height() > 0.0 {
                if let Some(reason) = omission.filter(|_| !examples) {
                    let (h, c) = sense_line_edges(
                        &mut rows_ui,
                        item.line_rect,
                        item.slots.spark,
                        clip,
                        &profile.name,
                    );
                    hovered |= h;
                    if c || draw_omitted_spark_box(
                        &mut rows_ui,
                        &line_painter,
                        item.slots.spark,
                        clip,
                        &profile.name,
                        reason,
                        mode,
                    ) {
                        toggle_column = Some(profile.name.clone());
                    }
                } else {
                    let mut resp = rows_ui.interact(
                        line_hit,
                        rows_ui.id().with(("list-line", &profile.name)),
                        egui::Sense::click(),
                    );
                    if let Some(value) = example {
                        resp = resp.on_hover_text(value);
                    }
                    hovered |= resp.hovered();
                    if resp.clicked() {
                        toggle_column = Some(profile.name.clone());
                    }
                }
            }

            if hovered && !item.open {
                let hover_fill = chrome::colour(sem.rows.hover_background);
                if live_spark {
                    let left = egui::Rect::from_min_max(
                        item.line_rect.min,
                        egui::pos2(item.slots.spark.left(), item.line_rect.bottom()),
                    );
                    let right = egui::Rect::from_min_max(
                        egui::pos2(item.slots.spark.right(), item.line_rect.top()),
                        item.line_rect.max,
                    );
                    line_painter.rect_filled(left, 0.0, hover_fill);
                    line_painter.rect_filled(right, 0.0, hover_fill);
                } else {
                    line_painter.rect_filled(item.line_rect, 0.0, hover_fill);
                }
            }
            line_painter.line_segment(
                [item.line_rect.left_bottom(), item.line_rect.right_bottom()],
                egui::Stroke::new(1.0, frame.rule),
            );

            let (valid_text, median_text, range_text) = list_summary(profile);
            let muted_ink = chrome::colour(sem.text.muted);
            let secondary_ink = chrome::colour(sem.text.secondary);
            let primary_ink = chrome::colour(sem.text.primary);
            let numeric_like = profile.moments.is_some() || profile.temporal.is_some();

            let sequence_index = entry
                .and_then(|e| e.source_index)
                .unwrap_or(item.column_index + 1);
            let index_text = format!("{sequence_index}");
            paint_fitted_text(
                &line_painter,
                item.slots.index,
                &index_text,
                font.clone(),
                muted_ink,
                true,
            );
            let icon_size = control::ICON_XS
                .min(item.slots.glyph.width())
                .min(item.slots.glyph.height())
                .max(0.0);
            let glyph_rect = egui::Rect::from_center_size(
                item.slots.glyph.center(),
                egui::vec2(icon_size, icon_size),
            );
            if icon_size > 0.0 {
                glyph.paint(&line_painter, glyph_rect, secondary_ink);
            }
            paint_fitted_text(
                &line_painter,
                item.slots.name,
                heading_label,
                font.clone(),
                primary_ink,
                false,
            );

            if item.open {
                draw_open_spark_indicator(&line_painter, item.slots.spark, mode);
            } else if examples {
                if let Some(value) = example {
                    paint_fitted_text(
                        &line_painter,
                        item.slots.spark,
                        value,
                        font.clone(),
                        primary_ink,
                        false,
                    );
                }
            } else if omission.is_none()
                && (has_tile || static_bars)
                && item.slots.spark.width() > 2.0
                && item.slots.spark.height() > 2.0
            {
                line_painter.rect_stroke(
                    item.slots.spark,
                    radius::CONTROL,
                    egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
                    egui::StrokeKind::Inside,
                );
                if static_bars {
                    if let Some(moments) = profile.moments.as_ref() {
                        let spark_plot = item.slots.spark.shrink2(egui::vec2(1.0, 2.0));
                        draw_static_histogram_bars(
                            &line_painter,
                            spark_plot,
                            moments,
                            &resolved,
                            &frame,
                        );
                    }
                }
            }

            paint_fitted_text(
                &line_painter,
                item.slots.valid,
                &valid_text,
                font.clone(),
                secondary_ink,
                true,
            );
            paint_fitted_text(
                &line_painter,
                item.slots.median,
                &median_text,
                font.clone(),
                primary_ink,
                numeric_like,
            );
            paint_fitted_text(
                &line_painter,
                item.slots.range,
                &range_text,
                font.clone(),
                secondary_ink,
                true,
            );

            drawn_lines.push(ListLineDrawn {
                column: profile.name.clone(),
                index: sequence_index,
                line_rect: item.line_rect,
                visible_rect: line_hit,
                index_rect: item.slots.index,
                glyph_rect,
                glyph,
                name_rect: item.slots.name,
                spark_rect: item.slots.spark,
                valid_rect: item.slots.valid,
                median_rect: item.slots.median,
                range_rect: item.slots.range,
                valid_text,
                median_text,
                range_text,
                open: item.open,
                omission: omission.map(str::to_owned),
                example: example.map(str::to_owned),
            });
        }

        if has_tile
            && ((item.open && item.open_row_visible)
                || (!item.open && item.line_visible && !examples))
        {
            tiles_drawn.push(profile.name.clone());
        }

        if item.open && item.open_row_visible {
            if let Some(open_row_rect) = item.open_row_rect {
                let mut tile_rect_out = egui::Rect::NOTHING;
                let row_ctx = ChartRowContext {
                    column: profile,
                    heading: entry.and_then(|e| e.heading),
                    glyph,
                    resolved: &resolved,
                    plot_x_scale: entry.and_then(|e| e.plot_x_scale),
                    plot_x_start: if static_bars {
                        Some(spacing::SPACE_2)
                    } else {
                        entry.and_then(|e| e.plot_x_start)
                    },
                    divisor: entry.map_or(1.0, |e| e.divisor),
                    omission,
                    static_bars,
                };
                let row_drawn = draw_chart_row_with(
                    &mut rows_ui,
                    open_row_rect,
                    &row_ctx,
                    &mut tile_rect_out,
                    mode,
                );
                drawn_open_rows.push(row_drawn);
            }
        }
    }

    if let Some(col) = toggle_column {
        if !open.remove(&col) {
            open.insert(col);
        }
    }

    ListDraw {
        outcome: ListOutcome {
            clicked_sort,
            tiles_drawn: tiles_drawn.clone(),
            toggled_examples,
        },
        drawn: ColumnListDrawn {
            heading,
            lines: drawn_lines,
            open_rows: drawn_open_rows,
            tiles_drawn,
            example_switch,
            examples,
        },
    }
}

/// Draw the sortable column list inside `rect`, toggling clicked lines in `open`
/// and returning [`ListOutcome`].
pub fn draw_column_list(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    view: &ColumnListView<'_, '_>,
    order: &[usize],
    open: &mut BTreeSet<String>,
) -> ListOutcome {
    draw_column_list_at(ui, rect, view, order, open, 0.0).outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_engine::{ColumnMoments, Distribution, SemanticType};

    fn numeric_profile(name: &str, min: f64, median: f64, max: f64) -> ColumnProfile {
        ColumnProfile {
            name: name.to_owned(),
            type_name: "DOUBLE".to_owned(),
            non_null: 100,
            nulls: 0,
            distinct: 50,
            min: Some(format!("{min}")),
            max: Some(format!("{max}")),
            semantic: SemanticType::NotAsked,
            temporal: None,
            top: None,
            example: None,
            moments: Some(ColumnMoments {
                mean: median,
                median,
                upper_quartile: Some(median + (max - median) * 0.5),
                p5: Some(min),
                lower_quartile: Some(min + (median - min) * 0.5),
                p95: Some(max),
                skew: Some(0.4),
                sd: Some(2.0),
                distinct: 50,
                min,
                max,
                distribution: Distribution::Values(vec![(min, 10), (median, 20), (max, 10)]),
            }),
            distinct_approximate: false,
            top_values: Vec::new(),
        }
    }

    fn text_profile(name: &str, top: Option<&str>, distinct: u64) -> ColumnProfile {
        ColumnProfile {
            name: name.to_owned(),
            type_name: "VARCHAR".to_owned(),
            non_null: 80,
            nulls: 20,
            distinct,
            min: None,
            max: None,
            semantic: SemanticType::NotAsked,
            temporal: None,
            top: top.map(str::to_owned),
            example: None,
            moments: None,
            distinct_approximate: false,
            top_values: Vec::new(),
        }
    }

    fn click_events(pos: egui::Pos2) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    #[test]
    fn list_lines_measure_30_points_and_open_row_toggles_cleanly() {
        let cols = vec![
            numeric_profile("income", 0.5, 3.5, 15.0),
            text_profile("region", Some("coast"), 4),
        ];
        let mut tiles = TileIndex::new();
        tiles.insert(
            "income",
            TileEntry {
                plot_index: Some(1),
                glyph: Some(Glyph::Icon(meridian_egui::icons::HASH)),
                is_histogram: true,
                ..Default::default()
            },
        );
        tiles.insert(
            "region",
            TileEntry {
                omission: Some("one distinct value, so every picture of it is one bar"),
                glyph: Some(Glyph::Icon(meridian_egui::icons::LETTER_CASE)),
                ..Default::default()
            },
        );
        let order = [0, 1];
        let mut open = BTreeSet::new();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 480.0));
        let ctx = egui::Context::default();

        let view = ColumnListView {
            columns: &cols,
            tiles: &tiles,
            sort: GridSort::default(),
            scale: GridScale::Auto,
            brush_enabled: true,
            mode: Mode::Light,
        };
        let mut last = None;
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            },
            |ui| {
                last = Some(draw_column_list_at(ui, rect, &view, &order, &mut open, 0.0));
            },
        );
        let first = last.take().expect("drawn");
        assert_eq!(first.drawn.lines.len(), 2);
        assert_eq!(first.outcome.tiles_drawn, vec!["income".to_owned()]);
        for line in &first.drawn.lines {
            assert!((line.line_rect.height() - LINE_HEIGHT).abs() < 0.5);
        }
        assert_eq!(first.drawn.lines[1].median_text, "coast");
        assert_eq!(first.drawn.lines[1].range_text, "4");
        assert_eq!(text_ink::collision_report(&ctx, "column_list closed"), None);

        // Clicking inside live sparkline does NOT toggle `open`.
        for frame in click_events(first.drawn.lines[0].spark_rect.center()) {
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(rect),
                    events: vec![frame],
                    ..Default::default()
                },
                |ui| {
                    draw_column_list(ui, rect, &view, &order, &mut open);
                },
            );
        }
        assert!(open.is_empty(), "live sparkline click should not open line");

        // Clicking outside sparkline opens `income`'s chart row.
        for events in click_events(first.drawn.lines[0].name_rect.center())
            .into_iter()
            .map(|e| vec![e])
            .chain([Vec::new()])
        {
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(rect),
                    events,
                    ..Default::default()
                },
                |ui| {
                    last = Some(draw_column_list_at(ui, rect, &view, &order, &mut open, 0.0));
                },
            );
        }
        assert!(open.contains("income"));
        let opened = last.expect("open frame");
        assert_eq!(opened.drawn.open_rows.len(), 1);
        assert_eq!(opened.drawn.open_rows[0].column, "income");
        assert_eq!(text_ink::collision_report(&ctx, "column_list open"), None);
    }

    #[test]
    fn narrow_340pt_list_stacks_opened_chart_row_without_overlap() {
        let cols = vec![
            numeric_profile("median_income", 0.5, 3.53, 15.0),
            text_profile("ocean_proximity", Some("NEAR BAY"), 5),
        ];
        let mut tiles = TileIndex::new();
        tiles.insert(
            "median_income",
            TileEntry {
                plot_index: Some(1),
                glyph: Some(Glyph::Icon(meridian_egui::icons::HASH)),
                is_histogram: true,
                ..Default::default()
            },
        );
        tiles.insert(
            "ocean_proximity",
            TileEntry {
                plot_index: Some(2),
                glyph: Some(Glyph::Icon(meridian_egui::icons::LETTER_CASE)),
                ..Default::default()
            },
        );
        let order = [0, 1];
        let mut open = BTreeSet::from(["median_income".to_owned()]);
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(340.0, 500.0));
        let ctx = egui::Context::default();

        let mut drawn = None;
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            },
            |ui| {
                drawn = Some(draw_column_list_at(
                    ui,
                    rect,
                    &ColumnListView {
                        columns: &cols,
                        tiles: &tiles,
                        sort: GridSort::default(),
                        scale: GridScale::Auto,
                        brush_enabled: false,
                        mode: Mode::Light,
                    },
                    &order,
                    &mut open,
                    0.0,
                ));
            },
        );
        let drawn = drawn.expect("narrow drawn").drawn;
        assert_eq!(drawn.open_rows.len(), 1);
        assert!(drawn.open_rows[0].stacked);
        assert_eq!(
            text_ink::collision_report(&ctx, "column_list narrow 340pt"),
            None
        );
    }

    #[test]
    fn a_list_too_narrow_for_the_switch_keeps_its_sparklines() {
        let mut income = numeric_profile("income", 0.5, 3.5, 15.0);
        income.example = Some("8.3252".to_owned());
        let cols = vec![income];
        let mut tiles = TileIndex::new();
        tiles.insert(
            "income",
            TileEntry {
                plot_index: Some(1),
                is_histogram: true,
                ..Default::default()
            },
        );
        let ctx = egui::Context::default();
        set_showing_examples(&ctx, true);
        let draw_at = |width: f32| {
            let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 240.0));
            let mut open = BTreeSet::new();
            let mut last = None;
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(rect),
                    ..Default::default()
                },
                |ui| {
                    last = Some(draw_column_list_at(
                        ui,
                        rect,
                        &ColumnListView {
                            columns: &cols,
                            tiles: &tiles,
                            sort: GridSort::default(),
                            scale: GridScale::Auto,
                            brush_enabled: true,
                            mode: Mode::Light,
                        },
                        &[0],
                        &mut open,
                        0.0,
                    ));
                },
            );
            last.expect("drawn").drawn
        };

        let wide = draw_at(340.0);
        assert!(wide.example_switch.is_some());
        assert!(wide.examples);
        assert_eq!(wide.lines[0].example.as_deref(), Some("8.3252"));
        assert!(wide.tiles_drawn.is_empty());

        let narrow = draw_at(240.0);
        assert!(narrow.example_switch.is_none());
        assert!(!narrow.examples, "no switch, so no examples");
        assert_eq!(narrow.lines[0].example, None);
        assert_eq!(narrow.tiles_drawn, vec!["income".to_owned()]);
    }

    #[test]
    fn source_index_override_keeps_unshifted_sequence_numbers() {
        let cols = vec![
            numeric_profile("first", 1.0, 2.0, 3.0),
            numeric_profile("third", 10.0, 20.0, 30.0),
        ];
        let mut tiles = TileIndex::new();
        tiles.insert(
            "first",
            TileEntry {
                source_index: Some(1),
                plot_index: Some(1),
                glyph: Some(Glyph::Icon(meridian_egui::icons::HASH)),
                ..Default::default()
            },
        );
        tiles.insert(
            "third",
            TileEntry {
                source_index: Some(3),
                plot_index: Some(2),
                glyph: Some(Glyph::Icon(meridian_egui::icons::HASH)),
                ..Default::default()
            },
        );
        let order = [0, 1];
        let mut open = BTreeSet::new();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 320.0));
        let ctx = egui::Context::default();
        let mut drawn = None;
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            },
            |ui| {
                drawn = Some(draw_column_list_at(
                    ui,
                    rect,
                    &ColumnListView {
                        columns: &cols,
                        tiles: &tiles,
                        sort: GridSort::default(),
                        scale: GridScale::Auto,
                        brush_enabled: false,
                        mode: Mode::Light,
                    },
                    &order,
                    &mut open,
                    0.0,
                ));
            },
        );
        let drawn = drawn.expect("drawn").drawn;
        assert_eq!(drawn.lines.len(), 2);
        assert_eq!(drawn.lines[0].index, 1);
        assert_eq!(drawn.lines[1].index, 3);
    }

    #[test]
    fn default_tile_entry_resolves_finetype_glyph_and_paints_in_slot() {
        let mut dated = text_profile("opened_at", Some("2026-01-01"), 10);
        dated.semantic = brightfield_engine::SemanticType::Labelled {
            label: "datetime.date.iso".to_owned(),
            confidence: 0.99,
            check: brightfield_engine::semantic::ValueCheck::NoConstraint,
        };
        let mut unusable = numeric_profile("broken", 0.0, 1.0, 2.0);
        unusable.semantic = brightfield_engine::SemanticType::Unusable {
            label: "datetime.date.iso".to_owned(),
            confidence: 0.9,
            checked: 10,
            failed: 9,
            first_failure: None,
        };
        let plain = text_profile("note", Some("abc"), 3);
        let cols = vec![dated, unusable, plain];
        let tiles = TileIndex::new();
        let order = [0, 1, 2];
        let mut open = BTreeSet::new();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 240.0));
        let ctx = egui::Context::default();
        let mut drawn = None;
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            },
            |ui| {
                drawn = Some(draw_column_list_at(
                    ui,
                    rect,
                    &ColumnListView {
                        columns: &cols,
                        tiles: &tiles,
                        sort: GridSort::default(),
                        scale: GridScale::Auto,
                        brush_enabled: false,
                        mode: Mode::Light,
                    },
                    &order,
                    &mut open,
                    0.0,
                ));
            },
        );
        let drawn = drawn.expect("drawn").drawn;
        assert_eq!(
            drawn.lines[0].glyph,
            Glyph::Icon(meridian_egui::icons::CALENDAR)
        );
        assert_eq!(
            drawn.lines[1].glyph,
            Glyph::Icon(meridian_egui::icons::HASH)
        );
        assert_eq!(
            drawn.lines[2].glyph,
            Glyph::Icon(meridian_egui::icons::LETTER_CASE)
        );
        for line in &drawn.lines {
            assert!(line.glyph_rect.width() > 0.0);
            assert!(line.glyph_rect.right() <= line.name_rect.left());
        }
        assert_eq!(
            text_ink::collision_report(&ctx, "column_list default glyphs"),
            None
        );
    }
}
