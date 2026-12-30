//! The explorer's list: which rows the scroll shows, and each closed row's
//! glyph, name, picture, summary and share of rows not valid.

use brightfield_engine::profile::{TemporalDistribution, DISPLAY_BINS};
use brightfield_engine::{ColumnMoments, Distribution, TopValue};
use brightfield_workbench::chrome;
use meridian_design::semantic::ColumnKind;
use meridian_design::{control, spacing};

use crate::column_mark::{
    top_share_remainder_fill, ColumnInks, ColumnMarkDrawn, MarkPaint, MarkShape,
};
use crate::design::Mode;
use crate::receipt::fitted_temporal_bounds;
use crate::text_ink;

use super::words::{
    compact_count, not_valid_share, plain_dashes, range_summary, span_words, value_label, ALL_VALID,
};
use super::{
    card, clear_focus_memory, figure_font, is_known_sentinel, last_focused_id, listed, name_font,
    paint, ColumnExplorerDrawn, ColumnExplorerState, ExplorerAction, ExplorerColumn, ExplorerInput,
    Palette, INSET_X, NO_MATCH, ROW_HEIGHT,
};

/// The gap between a row's slots.
const SLOT_GAP: f32 = spacing::SPACE_2;

/// The gap after the glyph.
const GLYPH_GAP: f32 = spacing::SPACE_3;

/// The height of a proportion bar or a constant's fill in a closed row.
const BAR_HEIGHT: f32 = 8.0;

/// The widest share a row prints, which sizes the share slot so a share is
/// never clipped.
const WIDEST_SHARE: &str = "99.9%";

/// The leading value's share of the rows at or above which a closed row
/// draws it, one in twenty.
const TOP_SHARE_FROM: u64 = 20;

/// What a closed row draws in its picture's place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisualKind {
    /// Twenty-four bins of a numeric column's values.
    NumericHistogram,
    /// Twenty-four bins of a date, time or timestamp column's span.
    TemporalHistogram,
    /// The leading value's share of the rows, beside the rest.
    TopShare,
    /// A fill as long as the column's distinct values are a share of its
    /// non-null rows.
    Cardinality,
    /// A full-width fill: every non-null row holds one value.
    Constant,
    /// One value from the column, in words.
    Example,
    /// No picture: the summary's words say why.
    Words,
}

/// One closed row as a frame drew it, in window space.
#[derive(Clone, Debug, PartialEq)]
pub struct RowDrawn {
    /// The column's name.
    pub column: String,
    /// The shared column mark drawn at the row's leading edge.
    pub mark: ColumnMarkDrawn,
    /// The row's widget id, which takes the keyboard's focus.
    pub id: egui::Id,
    /// The whole row.
    pub rect: egui::Rect,
    /// The glyph's slot.
    pub glyph_rect: egui::Rect,
    /// The FineType label the glyph and the share were chosen by, when the
    /// column has one.
    pub label: Option<String>,
    /// The name's slot.
    pub name_rect: egui::Rect,
    /// The picture's slot.
    pub visual_rect: egui::Rect,
    /// The summary's slot.
    pub summary_rect: egui::Rect,
    /// The share's slot.
    pub share_rect: egui::Rect,
    /// Where the share's text drew, inside [`Self::share_rect`].
    pub share_ink: egui::Rect,
    /// What the picture is.
    pub visual: VisualKind,
    /// How many marks the picture drew: bars with a count, fills, or a line
    /// of words.
    pub visual_marks: usize,
    /// The summary's text.
    pub summary: String,
    /// The share of rows not valid, as drawn.
    pub share: String,
    /// Whether the leading value is a literal missing-value string, tinted.
    pub sentinel: bool,
    /// The example value drawn in the picture's place.
    pub example: Option<String>,
    /// What hovering the row said, under the pointer's place this frame.
    pub hover: Option<String>,
    /// Whether the row's card was open this frame.
    pub open: bool,
    /// Whether the column holds a filter, marked at the row's leading edge.
    pub filtered: bool,
}

/// What a column's profile lets the explorer draw of it.
#[derive(Clone, Copy, Debug)]
pub(super) enum Shape<'p> {
    /// The table has no rows.
    NoRows,
    /// A nested or binary column, which has no picture.
    Storage,
    /// Every row is null.
    AllNull,
    /// Every non-null row holds one value.
    Constant,
    /// A numeric column's moments and counted shape.
    Numeric(&'p ColumnMoments),
    /// A temporal column's binned span.
    Temporal(&'p TemporalDistribution),
    /// A temporal column with no finite span to bin.
    TemporalUnbinned,
    /// A leading value holding at least one row in twenty.
    TopShare(&'p TopValue),
    /// Many values, none leading.
    Cardinality,
}

/// Whether `storage` is a nested or binary DuckDB type, whose values the
/// profile does not count.
pub(super) fn is_nested_or_binary(storage: &str) -> bool {
    let upper = storage.trim().to_ascii_uppercase();
    if upper.ends_with(']') {
        return true;
    }
    let base = upper.split('(').next().unwrap_or(&upper).trim();
    matches!(
        base,
        "BLOB" | "BYTEA" | "BIT" | "BITSTRING" | "STRUCT" | "MAP" | "LIST" | "UNION" | "ARRAY"
    )
}

/// What `column`'s profile lets the explorer draw of it.
pub(super) fn shape_of<'p>(column: &ExplorerColumn<'p>) -> Shape<'p> {
    let p = column.profile;
    if column.rows() == 0 {
        return Shape::NoRows;
    }
    if is_nested_or_binary(&column.storage) {
        return Shape::Storage;
    }
    if p.non_null == 0 {
        return Shape::AllNull;
    }
    let one_value = p.distinct == 1
        || p.moments
            .as_ref()
            .is_some_and(|m| m.distinct == 1 || m.span() == 0.0)
        || (p.temporal.is_some() && p.min.is_some() && p.min == p.max);
    if one_value {
        return Shape::Constant;
    }
    if let Some(moments) = &p.moments {
        return Shape::Numeric(moments);
    }
    if let Some(temporal) = &p.temporal {
        return temporal
            .distribution
            .as_ref()
            .map_or(Shape::TemporalUnbinned, Shape::Temporal);
    }
    match p.top_values.first() {
        Some(top) if top.count.saturating_mul(TOP_SHARE_FROM) >= column.rows() => {
            Shape::TopShare(top)
        }
        _ => Shape::Cardinality,
    }
}

/// The value every non-null row of a constant column holds, as text.
pub(super) fn constant_value(column: &ExplorerColumn<'_>) -> Option<String> {
    let p = column.profile;
    p.top_values
        .first()
        .map(|t| t.value.clone())
        .or_else(|| p.top.clone())
        .or_else(|| p.min.clone())
        .or_else(|| p.example.clone())
}

/// A numeric column's values in [`DISPLAY_BINS`] equal bins across its range:
/// one per value folded by where it falls, or the counted bins folded.
pub(super) fn display_bins(moments: &ColumnMoments) -> Vec<u64> {
    match &moments.distribution {
        Distribution::Values(values) => {
            let mut out = vec![0u64; DISPLAY_BINS];
            for (v, n) in values {
                let at = ((moments.position_of(*v) * DISPLAY_BINS as f64) as usize)
                    .min(DISPLAY_BINS - 1);
                out[at] = out[at].saturating_add(*n);
            }
            out
        }
        Distribution::Bins(_) => match moments.bars() {
            brightfield_engine::Bars::Binned(bins) => bins,
            brightfield_engine::Bars::PerValue(_) => vec![0; DISPLAY_BINS],
        },
    }
}

/// The slots of a closed row in `rect`, left to right, with `share_w` kept
/// for the share.
#[derive(Clone, Copy, Debug)]
struct Slots {
    glyph: egui::Rect,
    name: egui::Rect,
    visual: egui::Rect,
    summary: egui::Rect,
    share: egui::Rect,
}

fn slots(rect: egui::Rect, share_w: f32) -> Slots {
    let inner = rect.shrink2(egui::vec2(INSET_X, 0.0));
    let w = inner.width();
    let summary_w = (w * 0.28).clamp(60.0, 92.0);
    let visual_w = (w * 0.18).clamp(28.0, 84.0);
    let y = |l: f32, r: f32| {
        egui::Rect::from_min_max(egui::pos2(l, rect.top()), egui::pos2(r, rect.bottom()))
    };
    let share = y(inner.right() - share_w, inner.right());
    let summary = y(share.left() - SLOT_GAP - summary_w, share.left() - SLOT_GAP);
    let visual = y(
        summary.left() - SLOT_GAP - visual_w,
        summary.left() - SLOT_GAP,
    );
    let glyph = egui::Rect::from_center_size(
        egui::pos2(inner.left() + control::ICON_SM / 2.0, rect.center().y),
        egui::vec2(control::ICON_SM, control::ICON_SM),
    );
    let name = y(glyph.right() + GLYPH_GAP, visual.left() - SLOT_GAP);
    Slots {
        glyph,
        name,
        visual,
        summary,
        share,
    }
}

/// The stable egui widget id of `column`'s row.
pub(super) fn row_id(column: &str) -> egui::Id {
    egui::Id::new(("column-explorer-row", column))
}

/// The scroll offset in `0.0..=reach` that keeps a row spanning `top..bottom`
/// fully inside a viewport of height `view_h`, leaving `scroll` unchanged when
/// it already fits. If the viewport is shorter than the row, aligns the row's
/// top edge.
fn scroll_into_view(scroll: f32, top: f32, bottom: f32, view_h: f32, reach: f32) -> f32 {
    let next = if top < scroll {
        top
    } else if bottom > scroll + view_h {
        (bottom - view_h).min(top)
    } else {
        scroll
    };
    next.clamp(0.0, reach)
}

/// Consume bare (no modifiers) `ArrowDown` and `ArrowUp` presses in this
/// frame's input events, returning whether any was consumed and the net step
/// (`+1` per down, `-1` per up).
fn consume_vertical_arrows(ctx: &egui::Context) -> (bool, isize) {
    let mut pressed = false;
    let mut delta: isize = 0;
    ctx.input_mut(|i| {
        i.events.retain(|event| match event {
            egui::Event::Key {
                key: egui::Key::ArrowDown,
                pressed: true,
                modifiers,
                ..
            } if modifiers.matches_exact(egui::Modifiers::NONE) => {
                pressed = true;
                delta = delta.saturating_add(1);
                false
            }
            egui::Event::Key {
                key: egui::Key::ArrowUp,
                pressed: true,
                modifiers,
                ..
            } if modifiers.matches_exact(egui::Modifiers::NONE) => {
                pressed = true;
                delta = delta.saturating_sub(1);
                false
            }
            _ => true,
        });
    });
    (pressed, delta)
}

/// Draw the rows the filter keeps, in the sort's order, inside a scroll area
/// over `list`, and the open cards beneath their rows.
/// The most a leading card's histogram grows over its resting height, so one
/// card alone on a tall rail stays a chart and not a wall of bars.
const MOST_TALLER: f32 = 160.0;

/// The most a leading card's histogram gives up so that every leading card
/// shows whole.
const MOST_SHORTER: f32 = 16.0;

pub(super) fn draw_list(
    ui: &mut egui::Ui,
    list: egui::Rect,
    input: &ExplorerInput<'_, '_>,
    state: &mut ColumnExplorerState,
    palette: &Palette,
    drawn: &mut ColumnExplorerDrawn,
) {
    let order = listed(input.columns, state);
    drawn.matched = order.len();
    if list.height() <= 0.0 || list.width() <= 0.0 {
        clear_focus_memory(ui.ctx());
        return;
    }
    if order.is_empty() {
        if !input.columns.is_empty() {
            let painter = ui.painter().with_clip_rect(list.intersect(ui.clip_rect()));
            let at = egui::Rect::from_min_size(
                egui::pos2(list.left() + INSET_X, list.top() + spacing::SPACE_4),
                egui::vec2(list.width() - 2.0 * INSET_X, ROW_HEIGHT),
            );
            let galley = text_ink::fit(
                &painter,
                NO_MATCH,
                figure_font(),
                at.width(),
                paint(palette.secondary),
            );
            let rect = egui::Rect::from_min_size(at.min, galley.size());
            painter.galley(at.min, galley, paint(palette.secondary));
            drawn.no_match = Some(rect);
        }
        state.scroll = 0.0;
        drawn.scroll = 0.0;
        clear_focus_memory(ui.ctx());
        return;
    }

    // Each item's top and height, from arithmetic alone: nothing is laid out
    // for an item the scroll leaves off screen.
    let width = list.width();
    let height_of = |column: &ExplorerColumn<'_>, taller: f32| {
        if !state.open.contains(column.name()) {
            return 0.0;
        }
        card::height(
            column,
            width,
            &input.filter,
            input.reference_joins_for(column.name()),
            taller,
        )
    };
    // The leading cards share what the list has left once each stands at its
    // resting height, so on a tall rail their pictures fill it.
    let grows = |column: &ExplorerColumn<'_>| {
        state.leading.iter().any(|name| name == column.name())
            && state.open.contains(column.name())
            && card::has_histogram(column)
    };
    let growing = order.iter().filter(|&&i| grows(&input.columns[i])).count();
    let taller = if growing == 0 {
        0.0
    } else {
        let resting: f32 = order
            .iter()
            .map(|&i| &input.columns[i])
            .filter(|column| state.leading.iter().any(|name| name == column.name()))
            .map(|column| ROW_HEIGHT + height_of(column, 0.0))
            .sum();
        let share = ((list.height() - resting) / growing as f32).floor();
        // A little short, they give up a few points each so that all of them
        // show whole; further short, the list scrolls and they stay readable.
        if share < -MOST_SHORTER {
            0.0
        } else {
            share.min(MOST_TALLER)
        }
    };
    let mut tops = Vec::with_capacity(order.len());
    let mut y = 0.0f32;
    for &i in &order {
        let column = &input.columns[i];
        let taller = if grows(column) { taller } else { 0.0 };
        let card_h = height_of(column, taller);
        tops.push((y, card_h, taller));
        y += ROW_HEIGHT + card_h;
    }
    let total = y;
    drawn.content_height = total;
    let reach = (total - list.height()).max(0.0);
    state.scroll = state.scroll.clamp(0.0, reach);

    let row_pos = |id: egui::Id| -> Option<usize> {
        order
            .iter()
            .position(|&i| row_id(input.columns[i].name()) == id)
    };
    let last_focused = ui
        .ctx()
        .data(|d| d.get_temp::<Option<egui::Id>>(last_focused_id()))
        .flatten();
    let focused_before = ui.ctx().memory(|m| m.focused());
    let mut active_focus = focused_before;

    if let Some(pos) = focused_before.and_then(row_pos) {
        let can_take_keys = input.takes_keys
            && ui.is_enabled()
            && ui.ctx().memory(|m| m.is_above_modal_layer(ui.layer_id()));
        let (arrow_pressed, delta) = if can_take_keys {
            consume_vertical_arrows(ui.ctx())
        } else {
            (false, 0)
        };
        if arrow_pressed {
            let target = pos.saturating_add_signed(delta).min(order.len() - 1);
            let target_id = row_id(input.columns[order[target]].name());
            ui.ctx().memory_mut(|m| {
                // Cancel egui's built-in spatial arrow movement so focus never
                // jumps into an open card or out of the list at its ends.
                m.move_focus(egui::FocusDirection::None);
                m.request_focus(target_id);
            });
            let top = tops[target].0;
            state.scroll =
                scroll_into_view(state.scroll, top, top + ROW_HEIGHT, list.height(), reach);
            active_focus = Some(target_id);
        } else if focused_before != last_focused {
            // Focus just landed on a row (e.g. via Shift+Tab or request_focus):
            // bring it into view before laying out the viewport so even an
            // off-screen row is drawn and keeps focus on this frame.
            let top = tops[pos].0;
            state.scroll =
                scroll_into_view(state.scroll, top, top + ROW_HEIGHT, list.height(), reach);
        }
    }

    let examples = drawn.examples;
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("column-explorer-list")
            .max_rect(list)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.set_clip_rect(list.intersect(ui.clip_rect()));
    // A floating bar takes no width from the rows, so a card is drawn at the
    // width its height was worked out for.
    child.spacing_mut().scroll = egui::style::ScrollStyle::floating();
    let output = egui::ScrollArea::vertical()
        .id_salt("column-explorer-rows")
        .auto_shrink([false, false])
        .vertical_scroll_offset(state.scroll)
        .show_viewport(&mut child, |ui, viewport| {
            ui.set_min_height(total);
            let origin = ui.max_rect().min;
            let row_w = ui.max_rect().width();
            for (k, &i) in order.iter().enumerate() {
                let (top, card_h, taller) = tops[k];
                if top + ROW_HEIGHT + card_h < viewport.top() || top > viewport.bottom() {
                    continue;
                }
                let column = &input.columns[i];
                let open = state.open.contains(column.name());
                let rect = egui::Rect::from_min_size(
                    origin + egui::vec2(0.0, top),
                    egui::vec2(row_w, ROW_HEIGHT),
                );
                if top + ROW_HEIGHT >= viewport.top() {
                    let filtered = input.filter.filters(column.name());
                    let stands = RowState {
                        open,
                        examples,
                        filtered,
                    };
                    let row = draw_row(ui, rect, column, stands, palette, drawn);
                    if let Some(row) = row {
                        drawn.rows.push(row);
                    }
                }
                if open && top + ROW_HEIGHT <= viewport.bottom() {
                    let card_rect = egui::Rect::from_min_size(
                        egui::pos2(rect.left(), rect.bottom()),
                        egui::vec2(row_w, card_h),
                    );
                    let card = card::draw_card(
                        ui,
                        (card_rect, taller),
                        column,
                        input,
                        state,
                        palette,
                        drawn,
                    );
                    drawn.cards.push(card);
                }
            }
        });
    state.scroll = output.state.offset.y;

    // If Tab or AccessKit moved focus onto a partially-clipped row during this
    // pass, scroll it fully into view on the next frame.
    let focused_after = ui.ctx().memory(|m| m.focused());
    if focused_after != active_focus {
        if let Some(pos) = focused_after.and_then(row_pos) {
            let top = tops[pos].0;
            let scrolled =
                scroll_into_view(state.scroll, top, top + ROW_HEIGHT, list.height(), reach);
            if (scrolled - state.scroll).abs() > f32::EPSILON {
                state.scroll = scrolled;
                ui.ctx().request_repaint();
            }
        }
    }
    if focused_after.is_some() {
        ui.ctx().data_mut(|d| {
            d.insert_temp(last_focused_id(), focused_after);
        });
    } else {
        clear_focus_memory(ui.ctx());
    }
    drawn.scroll = state.scroll;

    // A toggle lands after the frame's rows, so the frame that drew the
    // click draws the list as the click found it.
    if let Some(ExplorerAction::SelectColumn(name)) = &drawn.action {
        if !state.open.remove(name) {
            state.open.insert(name.clone());
        }
    }
}

/// What a closed row's summary and picture say of its column, before any
/// width is known.
struct Said {
    visual: VisualKind,
    summary: String,
    /// The summary's last word, which the row keeps whole where the summary
    /// does not fit: a leading value's share gives way to no long value.
    kept: Option<String>,
    sentinel: bool,
    hover: Option<String>,
}

fn said(column: &ExplorerColumn<'_>, shape: Shape<'_>) -> Said {
    let plain = |visual, summary: String| Said {
        visual,
        summary,
        kept: None,
        sentinel: false,
        hover: None,
    };
    match shape {
        Shape::NoRows => plain(VisualKind::Words, "no rows".to_owned()),
        Shape::AllNull => plain(VisualKind::Words, "all null".to_owned()),
        Shape::Storage => plain(VisualKind::Words, column.storage.clone()),
        Shape::Constant => Said {
            visual: VisualKind::Constant,
            summary: "1 const".to_owned(),
            kept: None,
            sentinel: false,
            hover: constant_value(column).map(|v| format!("Every value is {}", value_label(&v))),
        },
        Shape::Numeric(m) => plain(
            VisualKind::NumericHistogram,
            range_summary(m.min, m.max, &column.representation),
        ),
        Shape::Temporal(..) => plain(VisualKind::TemporalHistogram, String::new()),
        Shape::TemporalUnbinned => {
            let (lo, hi) = crate::receipt::range_text(column.profile);
            plain(VisualKind::Words, plain_dashes(&format!("{lo}..{hi}")))
        }
        Shape::TopShare(top) => {
            let share = crate::receipt::share_text(top.count, column.rows());
            Said {
                visual: VisualKind::TopShare,
                summary: format!("{} {share}", value_label(&top.value)),
                kept: Some(share),
                sentinel: is_known_sentinel(&top.value),
                hover: Some(format!(
                    "{}: {} of {} rows",
                    value_label(&top.value),
                    crate::column_header::thousands(top.count),
                    crate::column_header::thousands(column.rows())
                )),
            }
        }
        Shape::Cardinality => plain(
            VisualKind::Cardinality,
            compact_count(
                column.profile.distinct.min(column.profile.non_null),
                column.profile.distinct_approximate,
            ),
        ),
    }
}

/// A temporal row's summary: its fitted range where it fits `room`, else
/// its span.
fn temporal_summary(
    painter: &egui::Painter,
    column: &ExplorerColumn<'_>,
    distribution: &TemporalDistribution,
    room: f32,
) -> String {
    let p = column.profile;
    if let (Some(min), Some(max)) = (p.min.as_deref(), p.max.as_deref()) {
        let (lo, hi) = fitted_temporal_bounds(min, max);
        let range = format!("{lo}..{hi}");
        let w = painter
            .layout_no_wrap(range.clone(), figure_font(), egui::Color32::PLACEHOLDER)
            .size()
            .x;
        if w <= room {
            return range;
        }
    }
    span_words(i128::from(distribution.max_us) - i128::from(distribution.min_us))
}

/// How a closed row stands: whether its card is open, whether it shows an
/// example in place of its picture, and whether the explorer filters its
/// column.
#[derive(Clone, Copy)]
struct RowState {
    open: bool,
    examples: bool,
    filtered: bool,
}

/// Draw one closed row into `rect`, or nothing where the scroll clips it
/// whole.
fn draw_row(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    column: &ExplorerColumn<'_>,
    RowState {
        open,
        examples,
        filtered,
    }: RowState,
    palette: &Palette,
    drawn: &mut ColumnExplorerDrawn,
) -> Option<RowDrawn> {
    let hit = rect.intersect(ui.clip_rect());
    if hit.width() <= 0.0 || hit.height() <= 0.0 {
        return None;
    }
    let painter = ui.painter().with_clip_rect(hit);
    let share_w = painter
        .layout_no_wrap(
            WIDEST_SHARE.to_owned(),
            figure_font(),
            egui::Color32::PLACEHOLDER,
        )
        .size()
        .x
        + 1.0;
    let s = slots(rect, share_w);
    let shape = shape_of(column);
    let mut say = said(column, shape);
    if let Shape::Temporal(d) = shape {
        say.summary = temporal_summary(&painter, column, d, s.summary.width());
    }
    let example = if examples && !matches!(say.visual, VisualKind::Words) {
        column.profile.example.clone()
    } else {
        None
    };
    if example.is_some() {
        say.visual = VisualKind::Example;
    }

    let id = row_id(column.name());
    let response = ui.interact(hit, id, egui::Sense::click());
    if response.has_focus() {
        // Keep egui's built-in vertical arrow focus search off focused rows so
        // `draw_list` owns Up/Down navigation (and so arrows under an overlay
        // cannot move row focus behind a modal).
        ui.ctx().memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    vertical_arrows: true,
                    ..Default::default()
                },
            );
        });
    }
    let name_text = column.heading.clone();
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, true, open, name_text.clone())
    });
    if response.hovered() || response.has_focus() {
        painter.rect_filled(rect, 0.0, paint(palette.hover));
    }
    if filtered {
        let mark = egui::Rect::from_min_size(rect.min, egui::vec2(2.0, rect.height()));
        painter.rect_filled(mark, 0.0, paint(palette.filter_bar));
    }
    painter.line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        egui::Stroke::new(control::HAIRLINE, paint(palette.hairline)),
    );

    let lead_slot = egui::Rect::from_min_max(
        egui::pos2(s.glyph.left(), rect.top()),
        egui::pos2(s.name.right().max(s.glyph.left()), rect.bottom()),
    );
    let full_name_w = painter
        .layout_no_wrap(
            column.heading.clone(),
            name_font(),
            egui::Color32::PLACEHOLDER,
        )
        .size()
        .x;
    let name_cut = full_name_w > s.name.width();
    let mark_drawn = column.mark.paint(
        &painter,
        lead_slot,
        &MarkPaint::new(
            name_font(),
            control::ICON_SM,
            MarkShape::Inline,
            palette.mode,
        ),
    );

    let mut example_cut = false;
    let marks = match (&example, shape) {
        (Some(value), _) => {
            let galley = text_ink::fit(
                &painter,
                &value_label(value),
                figure_font(),
                s.visual.width(),
                paint(palette.secondary),
            );
            example_cut = galley.elided;
            painter.galley(
                egui::pos2(s.visual.left(), s.visual.center().y - galley.size().y / 2.0),
                galley,
                paint(palette.secondary),
            );
            1
        }
        (None, shape) => draw_visual(&painter, s.visual, column, shape, palette),
    };

    let summary_ink = if say.sentinel {
        palette.sentinel_ink
    } else {
        palette.secondary
    };
    let room = s.summary.width();
    let whole = painter.layout_no_wrap(say.summary.clone(), figure_font(), paint(summary_ink));
    let mut right = s.summary.right();
    let lead = match &say.kept {
        Some(kept) if whole.size().x > room => {
            let tail =
                painter.layout_no_wrap(format!(" {kept}"), figure_font(), paint(summary_ink));
            let tail_w = tail.size().x;
            painter.galley(
                egui::pos2(right - tail_w, s.summary.center().y - tail.size().y / 2.0),
                tail,
                paint(summary_ink),
            );
            right -= tail_w;
            let head = &say.summary[..say.summary.len() - kept.len() - 1];
            text_ink::fit(
                &painter,
                head,
                figure_font(),
                room - tail_w,
                paint(summary_ink),
            )
        }
        _ => text_ink::fit(
            &painter,
            &say.summary,
            figure_font(),
            room,
            paint(summary_ink),
        ),
    };
    painter.galley(
        egui::pos2(
            right - lead.size().x,
            s.summary.center().y - lead.size().y / 2.0,
        ),
        lead,
        paint(summary_ink),
    );

    let share = not_valid_share(
        column.rows(),
        column.profile.nulls,
        column.invalid.min(column.profile.non_null),
    );
    let share_ink = if share == ALL_VALID {
        palette.secondary
    } else {
        palette.primary
    };
    let share_galley = painter.layout_no_wrap(share.clone(), figure_font(), paint(share_ink));
    let share_at = egui::Rect::from_min_size(
        egui::pos2(
            s.share.right() - share_galley.size().x,
            s.share.center().y - share_galley.size().y / 2.0,
        ),
        share_galley.size(),
    );
    painter.galley(share_at.min, share_galley, paint(share_ink));

    // One widget for the row, so hovering a part of it says what that part
    // stands for.
    let pointer = ui.ctx().pointer_hover_pos();
    let in_slot = |r: egui::Rect| pointer.is_some_and(|p| r.contains(p));
    let hover = if in_slot(s.glyph.expand(spacing::SPACE_1)) {
        Some(column.type_hover())
    } else if in_slot(s.name) && name_cut {
        Some(column.heading.clone())
    } else if let (Some(value), true) = (&example, in_slot(s.visual)) {
        // The picture's own words would describe what the example hides.
        example_cut.then(|| value_label(value))
    } else if in_slot(s.visual) || in_slot(s.summary) {
        say.hover.clone()
    } else {
        None
    };
    let response = match hover.clone() {
        Some(text) => response.on_hover_text(text),
        None => response,
    };
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    meridian_egui::widgets::focus_ring_for(ui, &response);
    if response.clicked() {
        drawn.action = Some(ExplorerAction::SelectColumn(column.name().to_owned()));
    }
    drawn
        .controls
        .push(chrome::NamedControl::labelled(hit, column.heading.clone()));

    Some(RowDrawn {
        column: column.name().to_owned(),
        mark: mark_drawn,
        id,
        rect,
        glyph_rect: s.glyph,
        label: column.label.clone(),
        name_rect: s.name,
        visual_rect: s.visual,
        summary_rect: s.summary,
        share_rect: s.share,
        share_ink: share_at,
        visual: say.visual,
        visual_marks: marks,
        summary: say.summary,
        share,
        sentinel: say.sentinel,
        example,
        hover,
        open,
        filtered,
    })
}

/// The ink a closed row's histogram bars take for `kind` in `mode`: the kind's
/// stroke/bar ink so 1 to 3 px bars clear 3:1 on the rail's ground.
pub(super) fn histogram_ink(kind: Option<ColumnKind>, mode: Mode) -> meridian_design::colour::Rgba {
    ColumnInks::bar_stroke(kind, mode)
}

/// Paint a closed row's picture into `slot` and say how many marks it drew.
fn draw_visual(
    painter: &egui::Painter,
    slot: egui::Rect,
    column: &ExplorerColumn<'_>,
    shape: Shape<'_>,
    palette: &Palette,
) -> usize {
    let bar = egui::Rect::from_center_size(slot.center(), egui::vec2(slot.width(), BAR_HEIGHT));
    let p = column.profile;
    let kind = column.mark.kind;
    let inks = column.mark.inks(palette.mode);
    let soft_fill = top_share_remainder_fill(kind, palette.mode);
    let share = |n: u64, of: u64| -> f32 {
        if of == 0 {
            0.0
        } else {
            (n as f32 / of as f32).clamp(0.0, 1.0)
        }
    };
    let part = |from: f32, to: f32| {
        egui::Rect::from_min_max(
            egui::pos2(bar.left() + bar.width() * from, bar.top()),
            egui::pos2(bar.left() + bar.width() * to, bar.bottom()),
        )
    };
    match shape {
        Shape::NoRows | Shape::AllNull | Shape::Storage | Shape::TemporalUnbinned => 0,
        Shape::Constant => {
            let fill = if p.moments.is_some() || p.temporal.is_some() {
                inks.bar
            } else {
                soft_fill
            };
            painter.rect_filled(bar, 0.0, paint(fill));
            1
        }
        Shape::Numeric(moments) => {
            let plot = slot.shrink2(egui::vec2(0.0, spacing::SPACE_2 + 1.0));
            let marks = mini_histogram(
                painter,
                plot,
                &display_bins(moments),
                histogram_ink(kind, palette.mode),
                palette,
            );
            if moments.min < 0.0 && moments.max > 0.0 {
                let x = plot.left() + plot.width() * moments.position_of(0.0) as f32;
                painter.line_segment(
                    [egui::pos2(x, plot.top()), egui::pos2(x, plot.bottom())],
                    egui::Stroke::new(control::HAIRLINE, paint(palette.secondary)),
                );
            }
            marks
        }
        Shape::Temporal(distribution) => {
            let plot = slot.shrink2(egui::vec2(0.0, spacing::SPACE_2 + 1.0));
            mini_histogram(
                painter,
                plot,
                &distribution.bins,
                histogram_ink(kind, palette.mode),
                palette,
            )
        }
        Shape::TopShare(top) => {
            let rows = column.rows();
            let lead = share(top.count, rows).max(1.0 / bar.width().max(1.0));
            let kept = share(p.non_null, rows).max(lead);
            let lead_fill = if is_known_sentinel(&top.value) {
                palette.sentinel_fill
            } else {
                inks.bar
            };
            painter.rect_filled(part(0.0, lead), 0.0, paint(lead_fill));
            if kept > lead {
                painter.rect_filled(part(lead, kept), 0.0, paint(soft_fill));
                2
            } else {
                1
            }
        }
        Shape::Cardinality => {
            painter.line_segment(
                [bar.left_bottom(), bar.right_bottom()],
                egui::Stroke::new(control::HAIRLINE, paint(palette.hairline)),
            );
            let fill = share(p.distinct, p.non_null).max(1.0 / bar.width().max(1.0));
            painter.rect_filled(part(0.0, fill), 0.0, paint(soft_fill));
            1
        }
    }
}

/// Bars for `counts`, equal widths across `plot`, each as tall as its share
/// of the busiest, on a hairline baseline. Returns how many bars have a
/// count.
fn mini_histogram(
    painter: &egui::Painter,
    plot: egui::Rect,
    counts: &[u64],
    fill: meridian_design::colour::Rgba,
    palette: &Palette,
) -> usize {
    painter.line_segment(
        [plot.left_bottom(), plot.right_bottom()],
        egui::Stroke::new(control::HAIRLINE, paint(palette.hairline)),
    );
    let peak = counts.iter().copied().max().unwrap_or(0).max(1);
    let width = plot.width() / counts.len().max(1) as f32;
    let mut marks = 0;
    for (i, n) in counts.iter().enumerate() {
        if *n == 0 {
            continue;
        }
        let h = (plot.height() * (*n as f32 / peak as f32)).max(1.0);
        let left = plot.left() + width * i as f32;
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(left, plot.bottom() - h),
                egui::pos2((left + width - 0.5).max(left + 0.5), plot.bottom()),
            ),
            0.0,
            paint(fill),
        );
        marks += 1;
    }
    marks
}
