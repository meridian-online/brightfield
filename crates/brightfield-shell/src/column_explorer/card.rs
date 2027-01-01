//! The explorer's open cards: a type-tinted header over a numeric,
//! temporal or categorical body, or over words where the column has no
//! picture.

use brightfield_engine::profile::{TemporalDistribution, BIN_RESOLUTION, DISPLAY_BINS};
use brightfield_engine::{ColumnMoments, NumericRebin, RebinScale};
use brightfield_spec::layout::ScaleType;
use brightfield_workbench::chrome;
use meridian_design::colour::Rgba;
use meridian_design::{control, spacing};

use crate::column_header::{column_header_frame, thousands, GridDensity};
use crate::column_mark::{
    category_label_bar_fill, ColumnInks, ColumnMarkDrawn, MarkPaint, MarkShape,
};
use crate::explorer_filter::{
    numeric_range_path, temporal_range_path, RangeFilter, CLEAR_COLUMN_FILTER, RUN_TO_BRUSH,
};
use crate::grid_scale::GridScale;
use crate::receipt::{receipt_lines, share_text};
use crate::text_ink;

use super::row::{display_bins, shape_of, Shape};
use super::words::{count_text, plain_dashes, span_words, value_label, NULL_LABEL};
use super::{
    figure_font, is_known_sentinel, name_font, paint, rebin_scale, resolved_scale,
    ColumnExplorerDrawn, ColumnExplorerState, ExplorerAction, ExplorerColumn, ExplorerFilter,
    ExplorerInput, Palette, RebinState, INSET_X,
};

/// The most values a categorical card lists before the rest fold into `Other`.
const CATEGORY_VALUES: usize = 10;

/// One line of a card's text.
const LINE: f32 = 15.0;

/// The header strip: three lines and their insets.
const HEADER_HEIGHT: f32 = spacing::SPACE_2 + 3.0 * LINE + spacing::SPACE_2;

/// The gap between the header and the body, and between the body's parts.
const BODY_GAP: f32 = spacing::SPACE_3;

/// The space under the last part of a card.
const BOTTOM: f32 = spacing::SPACE_4;

/// The scale switch's row.
const SWITCH_HEIGHT: f32 = control::HEIGHT_XS;

/// The line under the switch that says what the picture is drawn on.
const NOTE_HEIGHT: f32 = 14.0;

/// A numeric card's histogram.
const NUMERIC_PLOT: f32 = 56.0;

/// A temporal card's histogram.
const TEMPORAL_PLOT: f32 = 48.0;

/// The gap above the rug and above the ladder.
const STRIP_GAP: f32 = 2.0;

/// The rug's height.
const RUG_HEIGHT: f32 = 8.0;

/// The quartile ladder's height.
const LADDER_HEIGHT: f32 = 11.0;

/// One row of statistics.
const STAT_HEIGHT: f32 = 15.0;

/// One value row of a categorical card.
const VALUE_HEIGHT: f32 = 18.0;

/// The narrowest a numeric statistic's cell is laid out at, which sets how
/// many share a row.
const NUMERIC_STAT_MIN: f32 = 96.0;

/// The narrowest a temporal statistic's cell is laid out at.
const TEMPORAL_STAT_MIN: f32 = 140.0;

/// The widest percentage a value row prints, which sizes its column.
const WIDEST_SHARE: &str = "99.9%";

/// The statistics a numeric card states, in its order, by the receipt's
/// names for them.
const NUMERIC_STATS: [&str; 9] = [
    "min", "max", "p5", "p25", "median", "p75", "p95", "mean", "sd",
];

/// The quantiles a temporal card states, by the receipt's names, and the
/// words the card states them under.
const TEMPORAL_STATS: [(&str, &str); 7] = [
    ("min", "earliest"),
    ("max", "latest"),
    ("p5", "p5"),
    ("p25", "p25"),
    ("median", "median"),
    ("p75", "p75"),
    ("p95", "p95"),
];

/// What a numeric card's histogram is drawn from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picture {
    /// The profile's own bins, on a linear axis.
    Linear,
    /// The column binned again on this scale.
    Rebinned(RebinScale),
}

/// Where the quartile ladder put each quantile, in window space.
#[derive(Clone, Debug, PartialEq)]
pub struct LadderDrawn {
    /// The ladder's row.
    pub rect: egui::Rect,
    /// The 5th percentile's x.
    pub p5_x: Option<f32>,
    /// The lower quartile's x.
    pub p25_x: Option<f32>,
    /// The median's x.
    pub median_x: Option<f32>,
    /// The upper quartile's x.
    pub p75_x: Option<f32>,
    /// The 95th percentile's x.
    pub p95_x: Option<f32>,
}

/// What a numeric card drew.
#[derive(Clone, Debug, PartialEq)]
pub struct NumericCardDrawn {
    /// The scale switch's words, each with the scale it picks.
    pub switch: Vec<(GridScale, egui::Rect)>,
    /// The scale the switch underlined.
    pub marked: GridScale,
    /// The scale the reader chose.
    pub chosen: GridScale,
    /// The scale that choice resolved to for this column.
    pub resolved: ScaleType,
    /// What the histogram was drawn from.
    pub picture: Picture,
    /// The line under the switch, when there is one.
    pub note: Option<String>,
    /// The histogram's plot.
    pub histogram: egui::Rect,
    /// One rect per bin, in order, an empty one included at no height.
    pub bars: Vec<egui::Rect>,
    /// The range the reader brushed, over the plot, when the column holds one.
    pub brush: Option<egui::Rect>,
    /// The x of the dashed zero line, where the range spans zero.
    pub zero_line: Option<f32>,
    /// The y of each horizontal gridline.
    pub gridlines: Vec<f32>,
    /// The rug's row.
    pub rug: egui::Rect,
    /// How many rug columns were inked.
    pub rug_ticks: usize,
    /// The quartile ladder.
    pub ladder: LadderDrawn,
    /// The statistics, by name, as printed.
    pub stats: Vec<(&'static str, String)>,
}

/// What a temporal card drew.
#[derive(Clone, Debug, PartialEq)]
pub struct TemporalCardDrawn {
    /// The histogram's plot.
    pub histogram: egui::Rect,
    /// One rect per bin, in order.
    pub bars: Vec<egui::Rect>,
    /// The range the reader brushed, over the plot, when the column holds one.
    pub brush: Option<egui::Rect>,
    /// The span between the earliest and the latest value, in words.
    pub span: String,
    /// The quantiles, by name, as printed.
    pub stats: Vec<(&'static str, String)>,
}

/// What one value row of a categorical card counts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CategoryValue {
    /// Rows holding this value.
    Value(String),
    /// The non-null rows no listed value holds, across this many values.
    Other {
        /// How many distinct values they hold.
        values: u64,
    },
    /// Rows that are SQL NULL.
    Null,
}

/// One value row of a categorical card as drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct CategoryRowDrawn {
    /// What the row counts.
    pub value: CategoryValue,
    /// Its label, as drawn uncut.
    pub label: String,
    /// The rows it counts.
    pub count: u64,
    /// Its share of the rows, as drawn.
    pub share: String,
    /// The whole row.
    pub rect: egui::Rect,
    /// Its proportional bar.
    pub bar: egui::Rect,
    /// Whether the value is a literal missing-value string, tinted.
    pub sentinel: bool,
    /// Whether the value is chosen in the column's filter.
    pub selected: bool,
    /// Whether a click on the row changes the filter.
    pub clickable: bool,
}

/// A card's body.
#[derive(Clone, Debug, PartialEq)]
pub enum CardParts {
    /// A numeric column's.
    Numeric(NumericCardDrawn),
    /// A date, time or timestamp column's.
    Temporal(TemporalCardDrawn),
    /// A text, categorical or boolean column's value rows.
    Categorical(Vec<CategoryRowDrawn>),
    /// Why the column has no picture.
    Words(String),
}

/// A card's header strip as drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct CardHeaderDrawn {
    /// The strip.
    pub rect: egui::Rect,
    /// The shared column mark painted on the header's title row.
    pub mark: ColumnMarkDrawn,
    /// The column's whole name.
    pub name: String,
    /// Its FineType leaf and storage type.
    pub types: String,
    /// Its distinct count.
    pub distinct: String,
    /// Its valid, null and failed counts.
    pub counts: String,
}

/// One open card as a frame drew it.
#[derive(Clone, Debug, PartialEq)]
pub struct CardDrawn {
    /// The column's name.
    pub column: String,
    /// The whole card.
    pub rect: egui::Rect,
    /// Its header strip.
    pub header: CardHeaderDrawn,
    /// Its body.
    pub parts: CardParts,
    /// The line under the body saying why its values take no click, over
    /// rows that will take one once their step has run.
    pub filter_note: Option<String>,
    /// The lowest y any of its parts reached, which
    /// `at_the_rail_s_narrowest_nothing_overlaps_or_clips_to_nothing` holds
    /// to never below [`Self::rect`]'s bottom.
    pub content_bottom: f32,
    /// Reference-join summary lines rendered inside this open card, if any.
    pub reference_joins: Vec<String>,
    /// Clickable Join buttons rendered for reference joins inside this open card.
    pub reference_join_buttons: Vec<(String, egui::Rect)>,
}

/// What a card's body draws, read off the column's shape.
enum Body<'p> {
    Numeric(&'p ColumnMoments),
    Temporal(Option<&'p TemporalDistribution>),
    Categorical,
    Words(String),
}

fn body_of<'p>(column: &ExplorerColumn<'p>) -> Body<'p> {
    let p = column.profile;
    match shape_of(column) {
        Shape::NoRows => Body::Words("The table has no rows".to_owned()),
        Shape::AllNull => Body::Words("Every row is null".to_owned()),
        Shape::Storage => Body::Words(format!("{} values have no picture", column.storage)),
        Shape::TemporalUnbinned => {
            let (lo, hi) = crate::receipt::range_text(p);
            Body::Words(plain_dashes(&format!("From {lo} to {hi}")))
        }
        Shape::Numeric(m) => Body::Numeric(m),
        Shape::Temporal(d) => Body::Temporal(Some(d)),
        Shape::Constant => match (&p.moments, &p.temporal) {
            (Some(m), _) => Body::Numeric(m),
            (_, Some(q)) => Body::Temporal(q.distribution.as_ref()),
            _ => Body::Categorical,
        },
        Shape::TopShare(_) | Shape::Cardinality => Body::Categorical,
    }
}

/// How many statistics cells share a row in `content` points.
fn stat_columns(content: f32, cell_min: f32) -> usize {
    let fit = (content / cell_min).floor().max(1.0) as usize;
    fit.min(3)
}

fn stat_rows_height(count: usize, columns: usize) -> f32 {
    count.div_ceil(columns.max(1)) as f32 * STAT_HEIGHT
}

/// One value row a categorical card lists.
struct Listed {
    value: CategoryValue,
    label: String,
    /// The rows it counts; `None` for a chosen value the profile did not
    /// list, whose rows are among `Other`'s.
    count: Option<u64>,
    sentinel: bool,
}

/// The value rows a categorical card lists: each top value, any value the
/// reader chose that is not among them, the rest as one row, then the nulls.
fn category_rows(column: &ExplorerColumn<'_>, filter: &ExplorerFilter<'_>) -> Vec<Listed> {
    let p = column.profile;
    let tops = &p.top_values[..p.top_values.len().min(CATEGORY_VALUES)];
    let mut rows: Vec<Listed> = tops
        .iter()
        .map(|t| Listed {
            value: CategoryValue::Value(t.value.clone()),
            label: value_label(&t.value),
            count: Some(t.count),
            sentinel: is_known_sentinel(&t.value),
        })
        .collect();
    // A chosen value stays on the card while it is chosen, so it can be let
    // go, even once the other filters push it out of the leading ten.
    let chosen = filter
        .state
        .and_then(|state| state.values_of(column.name()));
    for value in chosen.into_iter().flatten().flatten() {
        if !tops.iter().any(|t| t.value == *value) {
            rows.push(Listed {
                value: CategoryValue::Value(value.clone()),
                label: value_label(value),
                count: None,
                sentinel: is_known_sentinel(value),
            });
        }
    }
    let listed: u64 = tops.iter().map(|t| t.count).sum();
    let rest = p.non_null.saturating_sub(listed);
    if rest > 0 {
        let values = p
            .distinct
            .min(p.non_null)
            .saturating_sub(tops.len() as u64)
            .max(1)
            .min(rest);
        let noun = if values == 1 { "value" } else { "values" };
        rows.push(Listed {
            value: CategoryValue::Other { values },
            label: format!(
                "Other ({} {noun})",
                count_text(values, p.distinct_approximate)
            ),
            count: Some(rest),
            sentinel: false,
        });
    }
    if p.nulls > 0 || filter.holds(column.name(), None) {
        rows.push(Listed {
            value: CategoryValue::Null,
            label: NULL_LABEL.to_owned(),
            count: Some(p.nulls),
            sentinel: false,
        });
    }
    rows
}

/// What a card's line under its body says of the filter.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FilterNote {
    /// The step must run before the card's values take a click.
    RunToBrush,
    /// The column holds a filter its card has no value or histogram left to
    /// let go of, the other conditions leaving it no rows or only nulls: the
    /// line itself lets it go.
    Clear,
}

/// The line under `column`'s card, when it carries one.
fn filter_note(column: &ExplorerColumn<'_>, filter: &ExplorerFilter<'_>) -> Option<FilterNote> {
    let words = matches!(body_of(column), Body::Words(_));
    if filter.refusal == Some(RUN_TO_BRUSH) && !words {
        Some(FilterNote::RunToBrush)
    } else if words && filter.refusal.is_none() && filter.filters(column.name()) {
        Some(FilterNote::Clear)
    } else {
        None
    }
}

/// Maximum number of reference-join offers rendered inside one open column card.
const MAX_CARD_REF_JOINS: usize = 3;

/// Fixed vertical height of one reference-join item inside an open column card:
/// title, matched column + share, columns gained + licence/size, and Join button.
const CARD_REF_ITEM_HEIGHT: f32 = 3.0 * LINE + control::HEIGHT_XS + spacing::SPACE_2;

fn ref_joins_block_height(items: &[crate::reference_joins::ReferenceSuggestionItem]) -> f32 {
    if items.is_empty() {
        return 0.0;
    }
    let shown = items.len().min(MAX_CARD_REF_JOINS);
    let overflow = usize::from(items.len() > MAX_CARD_REF_JOINS) as f32 * LINE;
    BODY_GAP + LINE + spacing::SPACE_1 + shown as f32 * CARD_REF_ITEM_HEIGHT + overflow
}

/// Whether `column`'s card draws a histogram, which a taller card grows.
pub(super) fn has_histogram(column: &ExplorerColumn<'_>) -> bool {
    matches!(body_of(column), Body::Numeric(_) | Body::Temporal(_))
}

/// How tall `column`'s card is at `width`, from arithmetic alone, its
/// histogram drawn `taller` points over its resting height.
pub(super) fn height(
    column: &ExplorerColumn<'_>,
    width: f32,
    filter: &ExplorerFilter<'_>,
    reference_joins: &[crate::reference_joins::ReferenceSuggestionItem],
    taller: f32,
) -> f32 {
    let content = (width - 2.0 * INSET_X).max(1.0);
    let body = match body_of(column) {
        Body::Numeric(_) => {
            SWITCH_HEIGHT
                + NOTE_HEIGHT
                + NUMERIC_PLOT
                + taller
                + STRIP_GAP
                + RUG_HEIGHT
                + STRIP_GAP
                + LADDER_HEIGHT
                + BODY_GAP
                + stat_rows_height(NUMERIC_STATS.len(), stat_columns(content, NUMERIC_STAT_MIN))
        }
        Body::Temporal(..) => {
            TEMPORAL_PLOT
                + taller
                + STRIP_GAP
                + LINE
                + BODY_GAP
                + stat_rows_height(
                    TEMPORAL_STATS.len(),
                    stat_columns(content, TEMPORAL_STAT_MIN),
                )
        }
        Body::Categorical => category_rows(column, filter).len() as f32 * VALUE_HEIGHT,
        Body::Words(_) => LINE,
    };
    let note = if filter_note(column, filter).is_some() {
        NOTE_HEIGHT
    } else {
        0.0
    };
    let refs_h = ref_joins_block_height(reference_joins);
    HEADER_HEIGHT + BODY_GAP + body + note + refs_h + BOTTOM
}

/// Draw `column`'s card into `rect`, its histogram `taller` points over its
/// resting height.
pub(super) fn draw_card(
    ui: &mut egui::Ui,
    (rect, taller): (egui::Rect, f32),
    column: &ExplorerColumn<'_>,
    input: &ExplorerInput<'_, '_>,
    state: &mut ColumnExplorerState,
    palette: &Palette,
    drawn: &mut ColumnExplorerDrawn,
) -> CardDrawn {
    let clip = rect.intersect(ui.clip_rect());
    let painter = ui.painter().with_clip_rect(clip);
    let header_rect = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), HEADER_HEIGHT));
    let header = draw_header(&painter, header_rect, column, palette);
    painter.line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        egui::Stroke::new(control::HAIRLINE, paint(palette.hairline)),
    );
    let noted = filter_note(column, &input.filter);
    let note_h = if noted.is_some() { NOTE_HEIGHT } else { 0.0 };
    let ref_items = input.reference_joins_for(column.name());
    let refs_h = ref_joins_block_height(ref_items);
    let body = egui::Rect::from_min_max(
        egui::pos2(rect.left() + INSET_X, header_rect.bottom() + BODY_GAP),
        egui::pos2(
            rect.right() - INSET_X,
            rect.bottom() - BOTTOM - note_h - refs_h,
        ),
    );
    let parts = match body_of(column) {
        Body::Numeric(m) => {
            let mut ctx = NumericCtx {
                ui,
                clip,
                column,
                input,
                state,
                palette,
                drawn,
            };
            CardParts::Numeric(draw_numeric(&mut ctx, body, taller, m))
        }
        Body::Temporal(d) => CardParts::Temporal(draw_temporal(
            ui,
            BodyArea { clip, body, taller },
            column,
            d,
            &input.filter,
            palette,
            drawn,
        )),
        Body::Categorical => CardParts::Categorical(draw_categories(
            ui,
            clip,
            body,
            column,
            &input.filter,
            palette,
            drawn,
        )),
        Body::Words(words) => {
            let galley = text_ink::fit(
                &painter,
                &words,
                figure_font(),
                body.width(),
                paint(palette.secondary),
            );
            painter.galley(body.min, galley, paint(palette.secondary));
            CardParts::Words(words)
        }
    };
    let filter_note = noted.map(|note| {
        let row = egui::Rect::from_min_size(
            egui::pos2(body.left(), body.bottom()),
            egui::vec2(body.width(), NOTE_HEIGHT),
        );
        let (said, ink) = match note {
            FilterNote::RunToBrush => (RUN_TO_BRUSH, palette.secondary),
            FilterNote::Clear => (CLEAR_COLUMN_FILTER, palette.primary),
        };
        let hit = row.intersect(clip);
        if note == FilterNote::Clear && hit.width() > 0.0 && hit.height() > 0.0 {
            let name = format!("Stop filtering by {}", column.name());
            let response = ui
                .interact(
                    hit,
                    egui::Id::new(("column-explorer-clear-column", column.name())),
                    egui::Sense::click(),
                )
                .on_hover_text(name.clone());
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name.clone())
            });
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if response.hovered() || response.has_focus() {
                painter.rect_filled(row, 0.0, paint(palette.hover));
            }
            meridian_egui::widgets::focus_ring_for(ui, &response);
            if response.clicked() {
                drawn.action = Some(ExplorerAction::ClearColumnFilter(column.name().to_owned()));
            }
            drawn
                .controls
                .push(chrome::NamedControl::labelled(hit, name));
        }
        let galley = text_ink::fit(&painter, said, figure_font(), row.width(), paint(ink));
        painter.galley(
            egui::pos2(row.left(), row.center().y - galley.size().y / 2.0),
            galley,
            paint(ink),
        );
        said.to_owned()
    });
    let mut ref_lines = Vec::new();
    let mut ref_buttons = Vec::new();
    let mut content_bottom = parts_bottom(&parts, body) + note_h;
    if !ref_items.is_empty() {
        let mut y = body.bottom() + note_h + BODY_GAP;
        let heading = "REFERENCE JOINS";
        let head_galley = text_ink::fit(
            &painter,
            heading,
            figure_font(),
            body.width(),
            paint(palette.secondary),
        );
        painter.galley(
            egui::pos2(body.left(), y),
            head_galley,
            paint(palette.secondary),
        );
        y += LINE + spacing::SPACE_1;

        let shown = ref_items.len().min(MAX_CARD_REF_JOINS);
        for (idx, item) in ref_items.iter().take(shown).enumerate() {
            let s = &item.suggestion;
            let title_text = format!("{} \u{b7} {}", s.dataset_title, s.grade.label());
            let line1 = format!(
                "{} \u{b7} {}",
                item.matched_column_line(),
                s.match_share_line()
            );
            let line2 = format!(
                "{} \u{b7} {}",
                s.columns_gained_line(3),
                item.licence_and_size_line()
            );
            for (text, colour) in [
                (&title_text, palette.primary),
                (&line1, palette.secondary),
                (&line2, palette.secondary),
            ] {
                let galley =
                    text_ink::fit(&painter, text, figure_font(), body.width(), paint(colour));
                painter.galley(egui::pos2(body.left(), y), galley, paint(colour));
                y += LINE;
            }
            ref_lines.push(title_text);
            ref_lines.push(line1);
            ref_lines.push(line2);

            let btn_rect = egui::Rect::from_min_size(
                egui::pos2(body.left(), y),
                egui::vec2(body.width().min(130.0), control::HEIGHT_XS),
            );
            if item.already_joined {
                let galley = text_ink::fit(
                    &painter,
                    "Already joined",
                    figure_font(),
                    btn_rect.width(),
                    paint(palette.secondary),
                );
                painter.galley(btn_rect.min, galley, paint(palette.secondary));
                ref_lines.push("Already joined".to_string());
            } else {
                let btn_label = if crate::reference_joins::needs_download_confirmation(s) {
                    "Download & join"
                } else {
                    "Join"
                };
                let hit = btn_rect.intersect(clip);
                let enabled = item.unavailable.is_none();
                let ink = if enabled {
                    palette.primary
                } else {
                    palette.secondary
                };
                painter.rect_stroke(
                    btn_rect,
                    3.0,
                    egui::Stroke::new(control::HAIRLINE, paint(palette.hairline)),
                    egui::StrokeKind::Inside,
                );
                let galley = text_ink::fit(
                    &painter,
                    btn_label,
                    figure_font(),
                    (btn_rect.width() - 8.0).max(1.0),
                    paint(ink),
                );
                painter.galley(
                    egui::pos2(
                        btn_rect.left() + 4.0,
                        btn_rect.center().y - galley.size().y / 2.0,
                    ),
                    galley,
                    paint(ink),
                );
                if hit.width() > 0.0 && hit.height() > 0.0 {
                    let ctrl_name = format!("{btn_label} {}", s.dataset_id);
                    let resp = ui.interact(
                        hit,
                        egui::Id::new(("col-card-ref-join", column.name(), idx)),
                        egui::Sense::click(),
                    );
                    let resp = if let Some(why) = &item.unavailable {
                        resp.on_hover_text(why.as_str())
                    } else {
                        resp.on_hover_text(s.verification.tooltip())
                    };
                    if enabled && resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if enabled && resp.clicked() {
                        drawn.action = Some(ExplorerAction::AcceptReferenceJoin(Box::new(
                            item.into_request(),
                        )));
                    }
                    drawn
                        .controls
                        .push(chrome::NamedControl::labelled(hit, ctrl_name.clone()));
                    ref_buttons.push((ctrl_name, hit));
                }
            }
            y += control::HEIGHT_XS + spacing::SPACE_2;
        }
        if ref_items.len() > MAX_CARD_REF_JOINS {
            let more = format!(
                "+{} more in {}",
                ref_items.len() - MAX_CARD_REF_JOINS,
                crate::window::DETAILS_TAB,
            );
            let galley = text_ink::fit(
                &painter,
                &more,
                figure_font(),
                body.width(),
                paint(palette.secondary),
            );
            painter.galley(egui::pos2(body.left(), y), galley, paint(palette.secondary));
            ref_lines.push(more);
            y += LINE;
        }
        content_bottom = y;
    }
    CardDrawn {
        column: column.name().to_owned(),
        rect,
        header,
        content_bottom,
        parts,
        filter_note,
        reference_joins: ref_lines,
        reference_join_buttons: ref_buttons,
    }
}

/// The lowest y a card's body drew at inside `body`.
fn parts_bottom(parts: &CardParts, body: egui::Rect) -> f32 {
    match parts {
        CardParts::Numeric(n) => stats_bottom(
            n.ladder.rect.bottom() + BODY_GAP,
            body.width(),
            n.stats.len(),
            NUMERIC_STAT_MIN,
        ),
        CardParts::Temporal(t) => stats_bottom(
            t.histogram.bottom() + STRIP_GAP + LINE + BODY_GAP,
            body.width(),
            t.stats.len(),
            TEMPORAL_STAT_MIN,
        ),
        CardParts::Categorical(rows) => rows.last().map_or(body.top(), |r| r.rect.bottom()),
        CardParts::Words(_) => body.top() + LINE,
    }
}

/// Where `count` statistics laid out from `top` across `width` end.
fn stats_bottom(top: f32, width: f32, count: usize, cell_min: f32) -> f32 {
    top + stat_rows_height(count, stat_columns(width, cell_min))
}

fn draw_header(
    painter: &egui::Painter,
    strip: egui::Rect,
    column: &ExplorerColumn<'_>,
    palette: &Palette,
) -> CardHeaderDrawn {
    let inks = column.mark.inks(palette.mode);
    let wash = inks.wash.unwrap_or(palette.neutral_header);
    painter.rect_filled(strip, 0.0, paint(wash));
    let p = column.profile;
    let types = match &column.leaf {
        Some(leaf) => format!("{leaf} \u{b7} {}", column.storage),
        None => column.storage.clone(),
    };
    let distinct = format!(
        "{} distinct",
        count_text(p.distinct.min(p.non_null), p.distinct_approximate)
    );
    let invalid = column.invalid.min(p.non_null);
    let counts = format!(
        "valid {} \u{b7} null {} \u{b7} failed {}",
        thousands(p.non_null - invalid),
        thousands(p.nulls),
        thousands(invalid)
    );
    let line = |k: f32| {
        egui::Rect::from_min_size(
            egui::pos2(
                strip.left() + INSET_X,
                k.mul_add(LINE, strip.top() + spacing::SPACE_2),
            ),
            egui::vec2(strip.width() - 2.0 * INSET_X, LINE),
        )
    };
    let name = line(0.0);
    let mark = column.mark.paint(
        painter,
        name,
        &MarkPaint::new(
            name_font(),
            control::ICON_XS,
            MarkShape::Inline,
            palette.mode,
        ),
    );
    text_ink::row_ends(
        painter,
        line(1.0),
        &text_ink::TwoEndedRow {
            leading: &types,
            trailing: &distinct,
            font: figure_font(),
            gap: spacing::SPACE_4,
            leading_ink: paint(palette.secondary),
            trailing_ink: paint(palette.secondary),
        },
    );
    let third = line(2.0);
    let galley = text_ink::fit(
        painter,
        &counts,
        figure_font(),
        third.width(),
        paint(palette.secondary),
    );
    painter.galley(
        egui::pos2(third.left(), third.center().y - galley.size().y / 2.0),
        galley,
        paint(palette.secondary),
    );
    CardHeaderDrawn {
        rect: strip,
        mark,
        name: column.heading.clone(),
        types,
        distinct,
        counts,
    }
}

/// Where a value falls across a numeric card's plot, `0.0..=1.0`.
enum Mapper<'a> {
    Linear(&'a ColumnMoments),
    Rebinned(&'a NumericRebin),
}

impl Mapper<'_> {
    fn t(&self, v: f64) -> Option<f64> {
        if !v.is_finite() {
            return None;
        }
        match self {
            Self::Linear(m) => Some(m.position_of(v)),
            Self::Rebinned(r) => r.position_of(v),
        }
    }

    fn x(&self, plot: egui::Rect, v: f64) -> Option<f32> {
        self.t(v).map(|t| plot.left() + plot.width() * t as f32)
    }
}

/// What a histogram's brush asked for this frame.
enum Brushing {
    /// Nothing.
    Idle,
    /// The reader holds, or has just let go of, a drag across these bins,
    /// first to last.
    Bins(usize, usize),
    /// A click with no drag.
    Clicked,
}

/// **Take a drag or a click on a histogram's `plot`.** A drag selects whole
/// bins, from the one the press landed in to the one under the pointer, so
/// the range kept is one the bars show; a click is reported for the caller to
/// let the column's range go. With `refusal` the plot takes no click and says
/// why on hover.
fn brush_plot(
    ui: &egui::Ui,
    plot: egui::Rect,
    clip: egui::Rect,
    column: &str,
    refusal: Option<&'static str>,
    brushed: bool,
    drawn: &mut ColumnExplorerDrawn,
) -> Brushing {
    let hit = plot.intersect(clip);
    if hit.width() <= 0.0 || hit.height() <= 0.0 || plot.width() <= 0.0 {
        return Brushing::Idle;
    }
    let id = egui::Id::new(("column-explorer-brush", column));
    if let Some(why) = refusal {
        ui.interact(hit, id, egui::Sense::hover())
            .on_hover_text(why);
        return Brushing::Idle;
    }
    let name = format!("Brush a range of {column}");
    let response = ui
        .interact(hit, id, egui::Sense::click_and_drag())
        .on_hover_text(if brushed {
            "Drag to brush another range, or click to let this one go"
        } else {
            "Drag to keep the rows in a range"
        });
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, name.clone()));
    drawn
        .controls
        .push(chrome::NamedControl::labelled(hit, name.clone()));
    let bin_at = |x: f32| {
        let t = ((x - plot.left()) / plot.width()).clamp(0.0, 1.0);
        ((t * DISPLAY_BINS as f32) as usize).min(DISPLAY_BINS - 1)
    };
    if response.drag_started() {
        let origin = ui
            .input(|i| i.pointer.press_origin())
            .or_else(|| response.interact_pointer_pos());
        if let Some(origin) = origin {
            ui.data_mut(|d| d.insert_temp(id, bin_at(origin.x)));
        }
    }
    let anchor: Option<usize> = ui.data(|d| d.get_temp(id));
    let mut out = Brushing::Idle;
    if response.dragged() || response.drag_stopped() {
        let pointer = response
            .interact_pointer_pos()
            .or_else(|| ui.input(|i| i.pointer.latest_pos()));
        if let (Some(anchor), Some(pointer)) = (anchor, pointer) {
            let at = bin_at(pointer.x);
            out = Brushing::Bins(anchor.min(at), anchor.max(at));
        }
    }
    if response.drag_stopped() {
        ui.data_mut(|d| d.remove::<usize>(id));
    }
    if response.clicked() {
        out = Brushing::Clicked;
    }
    out
}

/// Act on a brush: a range that is not the one held becomes the column's, and
/// a click lets a held one go.
fn take_brush(
    brushing: &Brushing,
    column: &str,
    struct_path: &[String],
    held: Option<&RangeFilter>,
    range_of: impl FnOnce(usize, usize) -> Option<RangeFilter>,
    drawn: &mut ColumnExplorerDrawn,
) {
    match brushing {
        Brushing::Idle => {}
        Brushing::Bins(first, last) => {
            if let Some(range) = range_of(*first, *last) {
                if held.map(|h| h.sql.as_str()) != Some(range.sql.as_str()) {
                    drawn.action = Some(ExplorerAction::BrushRange {
                        column: column.to_owned(),
                        struct_path: struct_path.to_vec(),
                        range,
                    });
                }
            }
        }
        Brushing::Clicked => {
            if held.is_some() {
                drawn.action = Some(ExplorerAction::ClearColumnFilter(column.to_owned()));
            }
        }
    }
}

/// Paint a brushed range over `plot` between two fractions of its width, and
/// say where.
fn paint_brush(
    painter: &egui::Painter,
    plot: egui::Rect,
    from: f64,
    to: f64,
    palette: &Palette,
) -> Option<egui::Rect> {
    // A range that lies wholly to one side of the picture covers none of
    // its bins, so nothing is painted for it.
    let (lo, hi) = (from.min(to), from.max(to));
    if hi < 0.0 || lo > 1.0 || lo.is_nan() || hi.is_nan() {
        return None;
    }
    let x = |t: f64| plot.left() + plot.width() * t.clamp(0.0, 1.0) as f32;
    // At least a point wide, and inside the plot at its right edge.
    let left = x(lo).min(plot.right() - 1.0).max(plot.left());
    let band = egui::Rect::from_min_max(
        egui::pos2(left, plot.top()),
        egui::pos2(x(hi).max(left + 1.0), plot.bottom()),
    );
    painter.rect_filled(band, 0.0, paint(palette.filter_wash));
    for edge in [band.left(), band.right()] {
        painter.line_segment(
            [
                egui::pos2(edge, plot.top()),
                egui::pos2(edge, plot.bottom()),
            ],
            egui::Stroke::new(1.0, paint(palette.filter_bar)),
        );
    }
    Some(band)
}

/// How far under a `log` picture's first edge a range starts, as a share of
/// the edge: wider than the rounding of the edge, and far narrower than a
/// bin.
const LOG_EDGE_SLACK: f64 = 1e-9;

/// The range bins `first..=last` of a numeric histogram span: the profile's
/// equal bins across its range, or the re-binned picture's own edges. `None`
/// for a column of one value, which has no range to brush.
///
/// A re-binned picture's edges come back through the scale's inverse, so its
/// outer two are a rounding away from the column's extremes. A range that
/// starts on the first bin or ends on the last takes the column's own
/// extreme there, so the rows equal to it are kept as the bars count them,
/// or the edge itself where that is the wider: the moments may be an older
/// read's than the picture, over fewer rows. A
/// `log` picture of a column with rows at or below zero starts just under
/// its first edge instead: no value above zero lies below the smallest one,
/// and the rows the picture leaves out stay out.
pub(super) fn numeric_bins_range(
    column: &str,
    struct_path: &[String],
    moments: &ColumnMoments,
    rebin: Option<&NumericRebin>,
    first: usize,
    last: usize,
) -> Option<RangeFilter> {
    let closed = last + 1 >= DISPLAY_BINS;
    let (lo, hi) = match rebin {
        Some(r) => {
            if r.t_max.partial_cmp(&r.t_min) != Some(std::cmp::Ordering::Greater) {
                return None;
            }
            let lo = if first > 0 {
                r.edges[first]
            } else if r.scale == RebinScale::Log && moments.min <= 0.0 {
                r.edges[0] * (1.0 - LOG_EDGE_SLACK)
            } else {
                moments.min.min(r.edges[0])
            };
            let hi = if closed {
                moments.max.max(r.edges[DISPLAY_BINS])
            } else {
                r.edges[last + 1]
            };
            (lo, hi)
        }
        None => {
            let span = moments.max - moments.min;
            if span.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
                return None;
            }
            let edge = |i: usize| moments.min + span * (i as f64 / DISPLAY_BINS as f64);
            (
                edge(first),
                if closed { moments.max } else { edge(last + 1) },
            )
        }
    };
    (lo.is_finite() && hi.is_finite() && hi >= lo)
        .then(|| numeric_range_path(column, struct_path, lo, hi, closed))
}

/// What a numeric card needs beyond its rect: the frame's ui and record, the
/// column, the input and the reader's state.
struct NumericCtx<'u, 'c, 'i, 'a, 'r> {
    ui: &'u mut egui::Ui,
    clip: egui::Rect,
    column: &'c ExplorerColumn<'c>,
    input: &'i ExplorerInput<'a, 'r>,
    state: &'u mut ColumnExplorerState,
    palette: &'u Palette,
    drawn: &'u mut ColumnExplorerDrawn,
}

const fn scale_word(scale: RebinScale) -> &'static str {
    match scale {
        RebinScale::Log => "log",
        RebinScale::Symlog => "symlog",
    }
}

fn scale_hover(scale: GridScale) -> &'static str {
    match scale {
        GridScale::Auto => "Draw a skewed positive column on a log scale, others on a linear one",
        GridScale::Linear => "Draw this column on a linear scale",
        GridScale::Log => "Draw this column on a log scale",
        GridScale::Symlog => "Draw this column on a symmetric log scale",
    }
}

fn draw_numeric(
    ctx: &mut NumericCtx<'_, '_, '_, '_, '_>,
    body: egui::Rect,
    taller: f32,
    moments: &ColumnMoments,
) -> NumericCardDrawn {
    let name = ctx.column.name().to_owned();
    let palette = *ctx.palette;
    let switch_row = egui::Rect::from_min_size(body.min, egui::vec2(body.width(), SWITCH_HEIGHT));
    let (switch, marked) = draw_scale_switch(ctx, switch_row);

    let chosen = ctx.state.scale_of(&name);
    let resolved = resolved_scale(ctx.column, chosen);
    let mut note = resolved.note.map(str::to_owned);
    let mut rebin = None;
    if let Some(scale) = rebin_scale(resolved.scale) {
        let word = scale_word(scale);
        match (ctx.input.rebin_of)(&name, scale) {
            RebinState::None => {
                ctx.drawn.rebins_wanted.push((name.clone(), scale));
                note = Some(format!("Reading the column on a {word} scale\u{2026}"));
            }
            RebinState::Pending => {
                note = Some(format!("Reading the column on a {word} scale\u{2026}"));
            }
            RebinState::Failed(reason) => {
                note = Some(format!("Could not read the {word} scale: {reason}"));
            }
            RebinState::Ready(r) if r.is_empty() => {
                note = Some(format!("No rows to draw on a {word} scale"));
            }
            RebinState::Ready(r) => {
                if r.excluded_non_positive > 0 {
                    note = Some(format!(
                        "{} rows at or below zero left out",
                        thousands(r.excluded_non_positive)
                    ));
                }
                rebin = Some(r);
            }
        }
    }
    let (mapper, counts, picture) = match rebin {
        Some(r) => (
            Mapper::Rebinned(r),
            r.bins.to_vec(),
            Picture::Rebinned(r.scale),
        ),
        None => (
            Mapper::Linear(moments),
            display_bins(moments),
            Picture::Linear,
        ),
    };

    let painter = ctx.ui.painter().with_clip_rect(ctx.clip);
    let note_row = egui::Rect::from_min_size(
        egui::pos2(body.left(), switch_row.bottom()),
        egui::vec2(body.width(), NOTE_HEIGHT),
    );
    if let Some(text) = &note {
        let galley = text_ink::fit(
            &painter,
            text,
            figure_font(),
            note_row.width(),
            paint(palette.secondary),
        );
        painter.galley(
            egui::pos2(note_row.left(), note_row.center().y - galley.size().y / 2.0),
            galley,
            paint(palette.secondary),
        );
    }

    let plot = egui::Rect::from_min_size(
        egui::pos2(body.left(), note_row.bottom()),
        egui::vec2(body.width(), NUMERIC_PLOT + taller),
    );
    let gridlines = draw_gridlines(&painter, plot, &palette);
    let held = ctx.input.filter.range_of(&name).cloned();
    // A picture of one value has no range to drag across, so it offers no
    // brush; a range it still holds from before takes the click that lets
    // it go.
    let ranged = rebin.map_or_else(|| moments.max > moments.min, |r| r.t_max > r.t_min);
    if ranged || held.is_some() {
        let brushing = brush_plot(
            &*ctx.ui,
            plot,
            ctx.clip,
            &name,
            ctx.input.filter.refusal,
            held.is_some(),
            ctx.drawn,
        );
        take_brush(
            &brushing,
            &name,
            &ctx.column.profile.struct_path,
            held.as_ref(),
            |first, last| {
                numeric_bins_range(
                    &name,
                    &ctx.column.profile.struct_path,
                    moments,
                    rebin,
                    first,
                    last,
                )
            },
            ctx.drawn,
        );
    }
    // A range whose upper bound the scale cannot place, one at or below
    // zero on a `log` picture, covers none of the bins drawn: no brush is
    // painted. One that only starts below the scale is painted from its
    // left edge.
    // The values the picture spans; a range wholly to one side of them
    // covers none of its bins.
    let (shown_lo, shown_hi) = rebin.map_or((moments.min, moments.max), |r| {
        (
            r.edges[0].min(moments.min),
            r.edges[DISPLAY_BINS].max(moments.max),
        )
    });
    let reaches = |range: &RangeFilter| range.hi >= shown_lo && range.lo <= shown_hi;
    let brush = held
        .as_ref()
        .filter(|range| ranged && reaches(range))
        .and_then(|range| {
            let hi = mapper.t(range.hi)?;
            paint_brush(
                &painter,
                plot,
                mapper.t(range.lo).unwrap_or(0.0),
                hi,
                &palette,
            )
        });
    let bar_fill = ctx.column.mark.inks(ctx.input.mode).bar;
    let bar_stroke = ColumnInks::bar_stroke(ctx.column.mark.kind, ctx.input.mode);
    let bars = step_histogram(&painter, plot, &counts, bar_fill, bar_stroke);
    let spans_zero = moments.min < 0.0 && moments.max > 0.0;
    let zero_line = spans_zero.then(|| mapper.x(plot, 0.0)).flatten();
    if let Some(x) = zero_line {
        painter.extend(egui::Shape::dashed_line(
            &[egui::pos2(x, plot.top()), egui::pos2(x, plot.bottom())],
            egui::Stroke::new(control::HAIRLINE, paint(palette.secondary)),
            3.0,
            2.0,
        ));
    }

    let rug = egui::Rect::from_min_size(
        egui::pos2(body.left(), plot.bottom() + STRIP_GAP),
        egui::vec2(body.width(), RUG_HEIGHT),
    );
    let rug_ticks = draw_rug(&painter, rug, moments, &mapper, ctx.input.mode, bar_fill);
    let ladder_row = egui::Rect::from_min_size(
        egui::pos2(body.left(), rug.bottom() + STRIP_GAP),
        egui::vec2(body.width(), LADDER_HEIGHT),
    );
    let ladder = draw_ladder(
        &painter,
        ladder_row,
        plot,
        moments,
        &mapper,
        &palette,
        ctx.column.mark.kind,
    );

    let lines = receipt_lines(ctx.column.profile);
    let stats: Vec<(&'static str, String)> = NUMERIC_STATS
        .iter()
        .map(|label| {
            let value = lines
                .iter()
                .find(|(l, _)| l == label)
                .map_or_else(String::new, |(_, v)| plain_dashes(v));
            (*label, value)
        })
        .collect();
    let stats_rect = egui::Rect::from_min_max(
        egui::pos2(body.left(), ladder_row.bottom() + BODY_GAP),
        body.max,
    );
    draw_stats(&painter, stats_rect, &stats, NUMERIC_STAT_MIN, &palette);

    NumericCardDrawn {
        switch,
        marked,
        chosen,
        resolved: resolved.scale,
        picture,
        note,
        histogram: plot,
        bars,
        brush,
        zero_line,
        gridlines,
        rug,
        rug_ticks,
        ladder,
        stats,
    }
}

/// The `auto · linear · log · symlog` switch, left to right in `row`, and the
/// scale it underlined.
///
/// Every word takes its click before any is painted, so the frame a scale is
/// picked on underlines the scale the histogram under it is drawn at.
fn draw_scale_switch(
    ctx: &mut NumericCtx<'_, '_, '_, '_, '_>,
    row: egui::Rect,
) -> (Vec<(GridScale, egui::Rect)>, GridScale) {
    let palette = *ctx.palette;
    let painter = ctx.ui.painter().with_clip_rect(ctx.clip);
    let mut words = Vec::with_capacity(GridScale::ALL.len());
    let mut x = row.left();
    let gap = spacing::SPACE_4;
    for (i, scale) in GridScale::ALL.into_iter().enumerate() {
        if i > 0 {
            painter.circle_filled(
                egui::pos2(x + gap / 2.0, row.center().y),
                1.0,
                paint(palette.secondary),
            );
            x += gap;
        }
        let word = scale.word();
        let w = painter
            .layout_no_wrap(word.to_owned(), figure_font(), egui::Color32::PLACEHOLDER)
            .size()
            .x;
        let rect = egui::Rect::from_min_size(
            egui::pos2(x, row.top()),
            egui::vec2(w.min((row.right() - x).max(0.0)), row.height()),
        );
        x = rect.right();
        let hit = rect.intersect(ctx.clip);
        if hit.width() <= 0.0 || hit.height() <= 0.0 {
            continue;
        }
        let response = ctx
            .ui
            .interact(
                hit,
                egui::Id::new(("column-explorer-scale", ctx.column.name(), word)),
                egui::Sense::click(),
            )
            .on_hover_text(scale_hover(scale));
        if response.clicked() {
            ctx.state.scale.insert(ctx.column.name().to_owned(), scale);
        }
        words.push((scale, rect, hit, response));
    }
    let chosen = ctx.state.scale_of(ctx.column.name());
    let mut out = Vec::with_capacity(words.len());
    for (scale, rect, hit, response) in words {
        let word = scale.word();
        let active = scale == chosen;
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Button, true, active, word)
        });
        let ink = if active {
            palette.primary
        } else {
            palette.secondary
        };
        let galley = text_ink::fit(&painter, word, figure_font(), rect.width(), paint(ink));
        painter.galley(
            egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0),
            galley,
            paint(ink),
        );
        if active {
            painter.line_segment(
                [
                    egui::pos2(rect.left(), rect.bottom() - 1.0),
                    egui::pos2(rect.right(), rect.bottom() - 1.0),
                ],
                egui::Stroke::new(control::HAIRLINE, paint(palette.primary)),
            );
        }
        meridian_egui::widgets::focus_ring_for(ctx.ui, &response);
        ctx.drawn
            .controls
            .push(chrome::NamedControl::labelled(hit, word));
        out.push((scale, hit));
    }
    (out, chosen)
}

/// Two hairlines across `plot` at a third and two thirds of its height, and
/// its baseline. Returns the gridlines' y.
fn draw_gridlines(painter: &egui::Painter, plot: egui::Rect, palette: &Palette) -> Vec<f32> {
    let stroke = egui::Stroke::new(control::HAIRLINE, paint(palette.hairline));
    let ys = vec![
        plot.top() + plot.height() / 3.0,
        plot.top() + 2.0 * plot.height() / 3.0,
    ];
    for y in &ys {
        painter.line_segment(
            [egui::pos2(plot.left(), *y), egui::pos2(plot.right(), *y)],
            stroke,
        );
    }
    painter.line_segment([plot.left_bottom(), plot.right_bottom()], stroke);
    ys
}

/// Equal bars for `counts` across `plot`, filled, with one outline stepping
/// along their tops. Returns one rect per bar.
fn step_histogram(
    painter: &egui::Painter,
    plot: egui::Rect,
    counts: &[u64],
    fill: Rgba,
    stroke: Rgba,
) -> Vec<egui::Rect> {
    let bars = step_bars(plot, counts);
    for rect in &bars {
        if rect.height() > 0.0 {
            painter.rect_filled(*rect, 0.0, paint(fill));
        }
    }
    painter.add(egui::Shape::line(
        step_outline(plot, counts),
        egui::Stroke::new(control::HAIRLINE, paint(stroke)),
    ));
    bars
}

/// One rect per count across `plot`, each as tall as its share of the
/// busiest, an empty one at no height and any other at least a pixel. Each
/// bar's right edge is the next bar's left edge exactly, and the last ends on
/// the plot's right.
pub(super) fn step_bars(plot: egui::Rect, counts: &[u64]) -> Vec<egui::Rect> {
    let peak = counts.iter().copied().max().unwrap_or(0).max(1);
    let n = counts.len().max(1);
    let edge = |i: usize| {
        if i == n {
            plot.right()
        } else {
            plot.left() + plot.width() * i as f32 / n as f32
        }
    };
    counts
        .iter()
        .enumerate()
        .map(|(i, count)| {
            let h = if *count == 0 {
                0.0
            } else {
                (plot.height() * (*count as f32 / peak as f32)).max(1.0)
            };
            egui::Rect::from_min_max(
                egui::pos2(edge(i), plot.bottom() - h),
                egui::pos2(edge(i + 1), plot.bottom()),
            )
        })
        .collect()
}

/// The outline along the tops of [`step_bars`], from the plot's bottom left
/// to its bottom right. It holds no point twice in a row and no point midway
/// along a straight run, so equal neighbours, empty bars and an empty first
/// or last bar draw one clean line: the line tessellator draws a repeated
/// point, or a turn of no angle, as a blob.
pub(super) fn step_outline(plot: egui::Rect, counts: &[u64]) -> Vec<egui::Pos2> {
    let mut outline: Vec<egui::Pos2> = Vec::with_capacity(counts.len() * 2 + 2);
    let mut push = |p: egui::Pos2| {
        if outline.last() == Some(&p) {
            return;
        }
        if let [.., a, b] = outline.as_slice() {
            let along_x = a.y == b.y && b.y == p.y;
            let along_y = a.x == b.x && b.x == p.x;
            if along_x || along_y {
                outline.pop();
            }
        }
        outline.push(p);
    };
    push(plot.left_bottom());
    for rect in step_bars(plot, counts) {
        push(rect.left_top());
        push(rect.right_top());
    }
    push(plot.right_bottom());
    outline
}

/// The rug: each of the profile's fine buckets placed by `mapper`, so it
/// shares the bars' x, and each column of the rug inked by its share of the
/// busiest as the grid's header inks its rug. Returns how many columns were
/// inked.
fn draw_rug(
    painter: &egui::Painter,
    rug: egui::Rect,
    moments: &ColumnMoments,
    mapper: &Mapper<'_>,
    mode: crate::design::Mode,
    base_colour: Rgba,
) -> usize {
    let columns = rug.width().floor().max(1.0) as usize;
    let fine = moments.rug(BIN_RESOLUTION);
    let mut placed = vec![0u64; columns];
    for (k, n) in fine.iter().enumerate() {
        if *n == 0 {
            continue;
        }
        let v = moments
            .span()
            .mul_add((k as f64 + 0.5) / BIN_RESOLUTION as f64, moments.min);
        let Some(t) = mapper.t(v) else {
            continue;
        };
        let at = ((t * columns as f64) as usize).min(columns - 1);
        placed[at] = placed[at].saturating_add(*n);
    }
    let frame = column_header_frame(GridDensity::Compact, mode);
    let peak = placed.iter().copied().max().unwrap_or(1).max(1) as f32;
    let mut ticks = 0;
    for (k, n) in placed.iter().enumerate() {
        if *n == 0 {
            continue;
        }
        let share = *n as f32 / peak;
        let left = rug.left() + k as f32;
        let alpha = frame.rug_alpha(share);
        let ink = paint(Rgba::new(
            base_colour.r,
            base_colour.g,
            base_colour.b,
            alpha,
        ));
        painter.rect_filled(
            egui::Rect::from_min_size(egui::pos2(left, rug.top()), egui::vec2(1.0, rug.height())),
            0.0,
            ink,
        );
        ticks += 1;
    }
    ticks
}

/// The quartile ladder: a whisker from the 5th to the 95th percentile, a box
/// over the quartiles and a notch at the median, on the bars' x.
fn draw_ladder(
    painter: &egui::Painter,
    row: egui::Rect,
    plot: egui::Rect,
    moments: &ColumnMoments,
    mapper: &Mapper<'_>,
    palette: &Palette,
    kind: Option<meridian_design::semantic::ColumnKind>,
) -> LadderDrawn {
    let bar_fill = ColumnInks::of(kind, palette.mode).bar;
    let bar_stroke = ColumnInks::bar_stroke(kind, palette.mode);
    let x = |v: Option<f64>| v.and_then(|v| mapper.x(plot, v));
    let p5_x = x(moments.p5);
    let p25_x = x(moments.lower_quartile);
    let median_x = x(Some(moments.median));
    let p75_x = x(moments.upper_quartile);
    let p95_x = x(moments.p95);
    let cy = row.center().y;
    if let (Some(a), Some(b)) = (p5_x, p95_x) {
        painter.line_segment(
            [egui::pos2(a, cy), egui::pos2(b, cy)],
            egui::Stroke::new(control::HAIRLINE, paint(palette.secondary)),
        );
    }
    if let (Some(a), Some(b)) = (p25_x, p75_x) {
        let box_rect = egui::Rect::from_min_max(
            egui::pos2(a.min(b), row.top() + 2.0),
            egui::pos2(a.max(b).max(a.min(b) + 1.0), row.bottom() - 2.0),
        );
        painter.rect_filled(box_rect, 0.0, paint(bar_fill));
        painter.rect_stroke(
            box_rect,
            0.0,
            egui::Stroke::new(control::HAIRLINE, paint(bar_stroke)),
            egui::StrokeKind::Inside,
        );
    }
    if let Some(m) = median_x {
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(m - 1.0, row.top()),
                egui::pos2(m + 1.0, row.bottom()),
            ),
            0.0,
            paint(palette.primary),
        );
    }
    LadderDrawn {
        rect: row,
        p5_x,
        p25_x,
        median_x,
        p75_x,
        p95_x,
    }
}

/// Label and value pairs in rows of as many cells as fit, each label at its
/// cell's left and its value at its right.
fn draw_stats(
    painter: &egui::Painter,
    area: egui::Rect,
    stats: &[(&'static str, String)],
    cell_min: f32,
    palette: &Palette,
) {
    let columns = stat_columns(area.width(), cell_min);
    let gap = spacing::SPACE_5;
    let cell_w = (area.width() - gap * (columns - 1) as f32) / columns as f32;
    for (i, (label, value)) in stats.iter().enumerate() {
        let cell = egui::Rect::from_min_size(
            egui::pos2(
                area.left() + (cell_w + gap) * (i % columns) as f32,
                area.top() + STAT_HEIGHT * (i / columns) as f32,
            ),
            egui::vec2(cell_w, STAT_HEIGHT),
        );
        text_ink::row_ends(
            painter,
            cell,
            &text_ink::TwoEndedRow {
                leading: label,
                trailing: value,
                font: figure_font(),
                gap: spacing::SPACE_3,
                leading_ink: paint(palette.secondary),
                trailing_ink: paint(palette.primary),
            },
        );
    }
}

/// Where a card's body is drawn: its rect, and the part of the rail the
/// scroll leaves on screen.
#[derive(Clone, Copy)]
struct BodyArea {
    clip: egui::Rect,
    body: egui::Rect,
    /// What the histogram is drawn over its resting height.
    taller: f32,
}

fn draw_temporal(
    ui: &egui::Ui,
    BodyArea { clip, body, taller }: BodyArea,
    column: &ExplorerColumn<'_>,
    distribution: Option<&TemporalDistribution>,
    filter: &ExplorerFilter<'_>,
    palette: &Palette,
    drawn: &mut ColumnExplorerDrawn,
) -> TemporalCardDrawn {
    let painter = &ui.painter().with_clip_rect(clip);
    let plot =
        egui::Rect::from_min_size(body.min, egui::vec2(body.width(), TEMPORAL_PLOT + taller));
    draw_gridlines(painter, plot, palette);
    let held = filter.range_of(column.name()).cloned();
    let mut brush = None;
    if let Some(d) = distribution.filter(|d| d.max_us > d.min_us) {
        let span = i128::from(d.max_us) - i128::from(d.min_us);
        let brushing = brush_plot(
            ui,
            plot,
            clip,
            column.name(),
            filter.refusal,
            held.is_some(),
            drawn,
        );
        take_brush(
            &brushing,
            column.name(),
            &column.profile.struct_path,
            held.as_ref(),
            |first, last| {
                let closed = last + 1 >= DISPLAY_BINS;
                let edge = |i: usize| {
                    (i128::from(d.min_us) + span * i as i128 / DISPLAY_BINS as i128) as i64
                };
                let hi = if closed { d.max_us } else { edge(last + 1) };
                Some(temporal_range_path(
                    column.name(),
                    &column.profile.struct_path,
                    &column.storage,
                    edge(first),
                    hi,
                    closed,
                ))
            },
            drawn,
        );
        let t = |us: f64| (us - d.min_us as f64) / span as f64;
        brush = held
            .as_ref()
            .and_then(|range| paint_brush(painter, plot, t(range.lo), t(range.hi), palette));
    } else if held.is_some() {
        // A picture with no span has nothing to drag across, but a range it
        // still holds from before takes the click that lets it go.
        let brushing = brush_plot(ui, plot, clip, column.name(), filter.refusal, true, drawn);
        take_brush(
            &brushing,
            column.name(),
            &column.profile.struct_path,
            held.as_ref(),
            |_, _| None,
            drawn,
        );
    }
    let bar_fill = column.mark.inks(palette.mode).bar;
    let bar_stroke = ColumnInks::bar_stroke(column.mark.kind, palette.mode);
    let bars = distribution.map_or_else(Vec::new, |d| {
        step_histogram(painter, plot, &d.bins, bar_fill, bar_stroke)
    });
    debug_assert!(bars.is_empty() || bars.len() == DISPLAY_BINS);
    let span = distribution.map_or_else(
        || crate::resample::span_micros(column.profile).map_or_else(String::new, span_words),
        |d| span_words(i128::from(d.max_us) - i128::from(d.min_us)),
    );
    let span_row = egui::Rect::from_min_size(
        egui::pos2(body.left(), plot.bottom() + STRIP_GAP),
        egui::vec2(body.width(), LINE),
    );
    if !span.is_empty() {
        let text = format!("Spans {span}");
        let galley = text_ink::fit(
            painter,
            &text,
            figure_font(),
            span_row.width(),
            paint(palette.secondary),
        );
        painter.galley(
            egui::pos2(span_row.left(), span_row.center().y - galley.size().y / 2.0),
            galley,
            paint(palette.secondary),
        );
    }
    let lines = receipt_lines(column.profile);
    let stats: Vec<(&'static str, String)> = TEMPORAL_STATS
        .iter()
        .map(|(key, word)| {
            let value = lines
                .iter()
                .find(|(l, _)| l == key)
                .map_or_else(String::new, |(_, v)| plain_dashes(v));
            (*word, value)
        })
        .collect();
    let stats_rect = egui::Rect::from_min_max(
        egui::pos2(body.left(), span_row.bottom() + BODY_GAP),
        body.max,
    );
    draw_stats(painter, stats_rect, &stats, TEMPORAL_STAT_MIN, palette);
    TemporalCardDrawn {
        histogram: plot,
        bars,
        brush,
        span,
        stats,
    }
}

/// What a SQL NULL row says of itself on hover.
const NULL_ROW_HOVER: &str = "Rows with no value (SQL NULL)";

fn draw_categories(
    ui: &mut egui::Ui,
    clip: egui::Rect,
    body: egui::Rect,
    column: &ExplorerColumn<'_>,
    filter: &ExplorerFilter<'_>,
    palette: &Palette,
    drawn: &mut ColumnExplorerDrawn,
) -> Vec<CategoryRowDrawn> {
    let filtered = filter.filters(column.name());
    let painter = ui.painter().with_clip_rect(clip);
    let rows_total = column.rows();
    let measure = |text: &str| {
        painter
            .layout_no_wrap(text.to_owned(), figure_font(), egui::Color32::PLACEHOLDER)
            .size()
            .x
            + 1.0
    };
    let share_w = measure(WIDEST_SHARE);
    let count_w = measure(&thousands(rows_total));
    let gap = spacing::SPACE_3;
    let mut out = Vec::new();
    for (i, listed) in category_rows(column, filter).into_iter().enumerate() {
        let Listed {
            value,
            label,
            count: counted,
            sentinel,
        } = listed;
        let count = counted.unwrap_or(0);
        let rect = egui::Rect::from_min_size(
            egui::pos2(body.left(), body.top() + VALUE_HEIGHT * i as f32),
            egui::vec2(body.width(), VALUE_HEIGHT - 1.0),
        );
        let fraction = if rows_total == 0 {
            0.0
        } else {
            (count as f32 / rows_total as f32).clamp(0.0, 1.0)
        };
        let bar = egui::Rect::from_min_size(
            rect.min,
            egui::vec2((rect.width() * fraction).max(1.0), rect.height()),
        );
        // What a click on the row chooses: the value, or SQL NULL. The rows
        // no listed value holds are not one value, so `Other` takes no click.
        let choice = match &value {
            CategoryValue::Value(v) => Some(Some(v.clone())),
            CategoryValue::Null => Some(None),
            CategoryValue::Other { .. } => None,
        };
        let selected = choice
            .as_ref()
            .is_some_and(|c| filter.holds(column.name(), c.as_deref()));
        let row_hit = rect.intersect(clip);
        let mut clickable = false;
        // One widget answers the pointer over a value's row, so its hover
        // carries what the label's own would say: the whole value, or that
        // the row is SQL NULL, beside what a click does or why it does none.
        let mut answered = false;
        if let Some(choice) = choice.filter(|_| row_hit.width() > 0.0 && row_hit.height() > 0.0) {
            answered = true;
            let id = egui::Id::new(("column-explorer-value-row", column.name(), i));
            let said = if matches!(value, CategoryValue::Null) {
                NULL_ROW_HOVER
            } else {
                label.as_str()
            };
            if let Some(why) = filter.refusal {
                ui.interact(row_hit, id, egui::Sense::hover())
                    .on_hover_text(format!("{said}\n{why}"));
            } else {
                clickable = true;
                let name = if selected {
                    format!("Stop filtering {} by {label}", column.name())
                } else {
                    format!("Filter {} to {label}", column.name())
                };
                let hover = if matches!(value, CategoryValue::Null) {
                    format!("{name}\n{NULL_ROW_HOVER}")
                } else {
                    name.clone()
                };
                let response = ui
                    .interact(row_hit, id, egui::Sense::click())
                    .on_hover_text(hover);
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::Checkbox,
                        true,
                        selected,
                        name.clone(),
                    )
                });
                if response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if response.hovered() || response.has_focus() {
                    painter.rect_filled(rect, 0.0, paint(palette.hover));
                }
                meridian_egui::widgets::focus_ring_for(ui, &response);
                if response.clicked() {
                    drawn.action = Some(ExplorerAction::ToggleValue {
                        column: column.name().to_owned(),
                        struct_path: column.profile.struct_path.clone(),
                        value: choice,
                    });
                }
                drawn
                    .controls
                    .push(chrome::NamedControl::labelled(row_hit, name));
            }
        }
        if selected {
            painter.rect_filled(rect, 0.0, paint(palette.filter_wash));
        }
        // Beside a chosen value the others are quietened, not hidden: they
        // are what the chosen one is compared with, and each is a click away.
        let quiet = filtered && !selected;
        let dim = |c: Rgba| {
            let colour = paint(c);
            if quiet {
                colour.gamma_multiply(0.45)
            } else {
                colour
            }
        };
        match &value {
            CategoryValue::Other { .. } => {
                hatch(&painter, bar.intersect(clip), palette.other_hatch);
            }
            CategoryValue::Null => {
                painter.rect_filled(bar, 0.0, dim(palette.other_hatch));
            }
            CategoryValue::Value(_) => {
                let fill = if sentinel {
                    palette.sentinel_fill
                } else {
                    category_label_bar_fill(column.mark.kind, palette.mode)
                };
                painter.rect_filled(bar, 0.0, dim(fill));
            }
        }
        if selected {
            let mark = egui::Rect::from_min_size(rect.min, egui::vec2(2.0, rect.height()));
            painter.rect_filled(mark, 0.0, paint(palette.filter_bar));
        }
        let share = if counted.is_some() {
            share_text(count, rows_total)
        } else {
            String::new()
        };
        let share_slot = egui::Rect::from_min_max(
            egui::pos2(rect.right() - share_w - spacing::SPACE_2, rect.top()),
            egui::pos2(rect.right() - spacing::SPACE_2, rect.bottom()),
        );
        let count_slot = egui::Rect::from_min_max(
            egui::pos2(share_slot.left() - gap - count_w, rect.top()),
            egui::pos2(share_slot.left() - gap, rect.bottom()),
        );
        let label_slot = egui::Rect::from_min_max(
            egui::pos2(rect.left() + spacing::SPACE_2, rect.top()),
            egui::pos2(count_slot.left() - gap, rect.bottom()),
        );
        let right = |text: &str, slot: egui::Rect, ink: Rgba| {
            let galley = painter.layout_no_wrap(text.to_owned(), figure_font(), paint(ink));
            painter.galley(
                egui::pos2(
                    slot.right() - galley.size().x,
                    slot.center().y - galley.size().y / 2.0,
                ),
                galley,
                paint(ink),
            );
        };
        if counted.is_some() {
            let count_ink = if quiet {
                palette.secondary
            } else {
                palette.primary
            };
            right(&thousands(count), count_slot, count_ink);
            right(&share, share_slot, palette.secondary);
        }
        let label_ink = match (&value, sentinel) {
            _ if quiet => palette.secondary,
            (CategoryValue::Value(_), true) => palette.sentinel_ink,
            (CategoryValue::Value(_), false) => palette.primary,
            _ => palette.secondary,
        };
        let galley = text_ink::fit(
            &painter,
            &label,
            figure_font(),
            label_slot.width(),
            paint(label_ink),
        );
        let cut = galley.elided;
        painter.galley(
            egui::pos2(
                label_slot.left(),
                label_slot.center().y - galley.size().y / 2.0,
            ),
            galley,
            paint(label_ink),
        );
        let hover = match &value {
            _ if answered => None,
            CategoryValue::Null => Some(NULL_ROW_HOVER.to_owned()),
            _ if cut => Some(label.clone()),
            _ => None,
        };
        let hit = label_slot.intersect(clip);
        if let Some(text) = hover {
            if hit.width() > 0.0 && hit.height() > 0.0 {
                ui.interact(
                    hit,
                    egui::Id::new(("column-explorer-value", column.name(), i)),
                    egui::Sense::hover(),
                )
                .on_hover_text(text);
            }
        }
        out.push(CategoryRowDrawn {
            value,
            label,
            count,
            share,
            rect,
            bar,
            sentinel,
            selected,
            clickable,
        });
    }
    out
}

/// Diagonal hatching across `rect`, for the rows no listed value holds.
fn hatch(painter: &egui::Painter, rect: egui::Rect, ink: Rgba) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let painter = painter.with_clip_rect(rect);
    let stroke = egui::Stroke::new(control::HAIRLINE, paint(ink));
    let step = spacing::SPACE_2;
    let mut x = rect.left() - rect.height();
    while x < rect.right() {
        painter.line_segment(
            [
                egui::pos2(x, rect.bottom()),
                egui::pos2(x + rect.height(), rect.top()),
            ],
            stroke,
        );
        x += step;
    }
}
