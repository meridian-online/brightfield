//! Drawing helpers for an operator step's values, ranges, choices and roles.
//!
//! Consumes [`StepValues`] answered by `arc step describe` and renders each
//! parameter from its schema shape alone:
//!
//! - a read-only range bar where both limits are known (logarithmic when the
//!   lower limit is above zero and the upper limit is more than 100 times it,
//!   otherwise straight), with end words above end numbers and end words
//!   dropped first when a narrow rail cannot fit both;
//! - a row of read-only choice chips for an `enum` parameter, the value in
//!   force filled;
//! - a plain row otherwise, with lists and nested objects indented beneath
//!   their key.
//!
//! Wired into the inspector's Step section through [`crate::protocol::StepValuesView`]
//! and [`crate::operation::StepDescriptions`].

use brightfield_workbench::chrome;
use brightfield_workbench::subject::Tone;
use meridian_design::{control, radius, semantic, spacing};

use crate::column_header::thousands;
use crate::design::Mode;
use crate::operation::{Bound, RoleGiven, StepValue, StepValues};
use crate::protocol::{mono_font, ui_font};
use crate::text_ink::{self, TwoEndedRow};

/// Tag shown beside a value the step explicitly sets in `with:`.
pub const SET: &str = "set";

/// Tag shown beside a value left at arc's default (or bounded default).
pub const DEFAULT: &str = "default";

/// Tag shown beside an optional value or role with neither a set value nor a default.
pub const NOT_SET: &str = "not set";

/// Label for the disclosure control that expands the remainder of a value's description.
const MORE_LABEL: &str = "More";

/// Clear horizontal gap kept between the two ends of a bar's word row and number row.
///
/// Sized at `spacing::SPACE_3` (8 pt), which clears `text_ink::MIN_OVERLAP`,
/// verified by the compile-time assertion below.
const END_GAP: f32 = spacing::SPACE_3;
const _: () = assert!(END_GAP >= text_ink::MIN_OVERLAP);

/// Height of the read-only range bar's allocation, enclosing the track and its vertical mark.
const BAR_ROW_HEIGHT: f32 = 12.0;

/// Thickness of the range bar's horizontal track.
const TRACK_HEIGHT: f32 = spacing::SPACE_1;

/// Width and height of the range bar's vertical readout mark (not a draggable handle).
const MARK_WIDTH: f32 = 2.5;
const MARK_HEIGHT: f32 = 10.0;

/// Width reserved for the disclosure triangle beside [`MORE_LABEL`].
const DISCLOSURE_GLYPH_WIDTH: f32 = 8.0;

/// Maximum nesting depth rendered for recursive JSON objects and arrays.
const MAX_JSON_DEPTH: usize = 8;

/// Note shown when a data-dependent bound cannot be counted until `writer` runs.
#[must_use]
pub fn known_once(writer: &str) -> String {
    format!("known once {writer} runs")
}

/// Note shown when a data-dependent bound exists on disk but `writer` is stale.
#[must_use]
pub fn may_change(writer: &str) -> String {
    format!("may change once {writer} runs")
}

/// The scale a range bar plots its value on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scale {
    /// Linear across `[lower, upper]`.
    Straight,
    /// Logarithmic across `[lower, upper]` (used when `lower > 0` and `upper > 100 * lower`).
    Log,
}

/// How [`draw_step_values`] draws one [`StepValue`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drawn {
    /// A read-only range bar from `lower` to `upper` on `scale`.
    Bar {
        /// The lower limit of the range.
        lower: f64,
        /// The upper limit of the range (the smaller of the data bound and the
        /// schema upper limit when both are known, otherwise whichever one is known).
        upper: f64,
        /// Whether the bar's axis is linear or logarithmic.
        scale: Scale,
    },
    /// A row of read-only option chips for an `enum` parameter.
    Choices,
    /// A plain key/value row (with nested lists and objects indented beneath).
    Row,
}

/// Choose the scale for a bar spanning `lower..=upper`.
///
/// Logarithmic when `lower > 0.0` and `upper > lower * 100.0`, otherwise straight.
#[must_use]
pub fn bar_scale(lower: f64, upper: f64) -> Scale {
    if lower.is_finite() && upper.is_finite() && lower > 0.0 && upper > lower * 100.0 {
        Scale::Log
    } else {
        Scale::Straight
    }
}

/// Position of `value` along `lower..=upper` on `scale`, clamped to `0.0..=1.0`.
///
/// A value past the upper limit clamps to `1.0` so its mark sits pinned at the
/// bar's far end.
#[must_use]
pub fn mark_at(value: f64, lower: f64, upper: f64, scale: Scale) -> f32 {
    if !lower.is_finite() || !upper.is_finite() || value.is_nan() {
        return 0.0;
    }
    if upper <= lower {
        return if value > upper { 1.0 } else { 0.0 };
    }
    if value <= lower {
        return 0.0;
    }
    if value >= upper {
        return 1.0;
    }
    let ratio = match scale {
        Scale::Straight => (value - lower) / (upper - lower),
        Scale::Log if lower > 0.0 => (value.ln() - lower.ln()) / (upper.ln() - lower.ln()),
        Scale::Log => (value - lower) / (upper - lower),
    };
    #[allow(clippy::cast_possible_truncation)]
    let clamped = ratio.clamp(0.0, 1.0) as f32;
    clamped
}

/// Decide how `value` is drawn from its schema shape and worked data bound.
///
/// A bar's upper limit is `bound.at_most` when known, capped by `range.upper`
/// when the schema also declares one, else `range.upper`.
#[must_use]
pub fn drawn_as(value: &StepValue) -> Drawn {
    if !value.choices.is_empty() {
        return Drawn::Choices;
    }
    if let Some(range) = value.range {
        #[allow(clippy::cast_precision_loss)]
        let bound_upper = value
            .bound
            .as_ref()
            .and_then(|b| b.at_most)
            .map(|n| n as f64);
        let upper = match (bound_upper, range.upper) {
            (Some(bound_max), Some(schema_max)) => Some(bound_max.min(schema_max)),
            (Some(bound_max), None) => Some(bound_max),
            (None, schema_max) => schema_max,
        };
        if let Some(upper) = upper {
            if range.lower.is_finite() && upper.is_finite() && upper >= range.lower {
                return Drawn::Bar {
                    lower: range.lower,
                    upper,
                    scale: bar_scale(range.lower, upper),
                };
            }
        }
    }
    Drawn::Row
}

/// Draw an operator step's values, reads and writes into `ui`.
pub fn draw_step_values(ui: &mut egui::Ui, values: &StepValues, mode: Mode) {
    if !values.values.is_empty() {
        ui.add_space(spacing::SPACE_4);
        subheading(ui, "Values", mode);
        for value in &values.values {
            ui.add_space(spacing::SPACE_3);
            ui.push_id(&value.key, |ui| {
                draw_value(ui, &values.step, value, mode);
            });
        }
    }

    if !values.reads.is_empty() {
        ui.add_space(spacing::SPACE_4);
        subheading(ui, "Reads", mode);
        for role in &values.reads {
            ui.add_space(spacing::SPACE_2);
            draw_role(ui, role, mode);
        }
    }

    if !values.writes.is_empty() {
        ui.add_space(spacing::SPACE_4);
        subheading(ui, "Writes", mode);
        for role in &values.writes {
            ui.add_space(spacing::SPACE_2);
            draw_role(ui, role, mode);
        }
    }
}

/// A muted uppercase subheading matching the inspector's other sections.
fn subheading(ui: &mut egui::Ui, text: &str, mode: Mode) {
    let sem = semantic(mode.is_dark());
    ui.label(
        egui::RichText::new(text.to_uppercase())
            .font(ui_font())
            .color(chrome::colour(sem.text.muted)),
    );
}

/// Draw one parameter value: its key and tag, its shape (bar, choice chips, or
/// plain row), any bound note or past-bound refusal, and its description.
fn draw_value(ui: &mut egui::Ui, step: &str, value: &StepValue, mode: Mode) {
    let sem = semantic(mode.is_dark());
    let is_set = value.set.is_some();
    let is_past_bound = value.past_bound.is_some();
    let drawn = drawn_as(value);

    let key_ink = chrome::colour(if is_set {
        sem.text.primary
    } else {
        sem.text.muted
    });
    let (tag, tag_ink) = if is_set {
        (SET, chrome::colour(sem.text.secondary))
    } else if value.in_force.is_some() {
        (DEFAULT, chrome::colour(sem.text.muted))
    } else {
        (NOT_SET, chrome::colour(sem.text.muted))
    };
    let val_ink = if is_past_bound {
        chrome::tone_colour(Tone::Warning, mode)
    } else if is_set {
        chrome::colour(sem.text.primary)
    } else {
        chrome::colour(sem.text.secondary)
    };

    // Header row: key, optional compact readout for a bar, and set/default/not-set tag.
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new(&value.key)
                .font(ui_font())
                .color(key_ink),
        );
        if matches!(drawn, Drawn::Bar { .. }) {
            if let Some(in_force) = &value.in_force {
                ui.label(
                    egui::RichText::new(format_json_scalar(in_force))
                        .font(mono_font())
                        .color(val_ink),
                );
            }
        }
        ui.label(egui::RichText::new(tag).font(ui_font()).color(tag_ink));
    });

    match drawn {
        Drawn::Bar {
            lower,
            upper,
            scale,
        } => {
            ui.add_space(spacing::SPACE_1);
            draw_bar(ui, value, lower, upper, scale, mode);
        }
        Drawn::Choices => {
            ui.add_space(spacing::SPACE_1);
            draw_choices(ui, value, mode);
        }
        Drawn::Row => {
            if let Some(in_force) = &value.in_force {
                ui.add_space(spacing::SPACE_1);
                draw_json_value(ui, in_force, val_ink, mode, 0);
            }
        }
    }

    if let Some(bound) = &value.bound {
        draw_bound_note(ui, bound, mode);
    }

    if let Some(sentence) = &value.past_bound {
        ui.add_space(spacing::SPACE_1);
        ui.label(
            egui::RichText::new(sentence)
                .font(ui_font())
                .color(chrome::tone_colour(Tone::Warning, mode)),
        );
    }

    if !value.sentence.is_empty() {
        ui.add_space(spacing::SPACE_1);
        ui.label(
            egui::RichText::new(&value.sentence)
                .font(ui_font())
                .color(chrome::colour(sem.text.secondary)),
        );
    }

    if let Some(more) = value.more.as_deref().filter(|m| !m.is_empty()) {
        draw_more_disclosure(ui, step, &value.key, more, mode);
    }
}

/// Draw a read-only range bar with its end words (above) and end numbers (below).
///
/// The bar uses [`egui::Sense::empty()`] so it senses neither drag nor hover
/// (`bar_senses_neither_hover_nor_drag`). End words are omitted when both do
/// not fit across the available width with at least [`END_GAP`] between them;
/// the end numbers render through [`text_ink::row_ends`]
/// (`narrow_bar_drops_end_words_before_numbers`).
fn draw_bar(
    ui: &mut egui::Ui,
    value: &StepValue,
    lower: f64,
    upper: f64,
    scale: Scale,
    mode: Mode,
) {
    let sem = semantic(mode.is_dark());
    let is_set = value.set.is_some();
    let is_past_bound = value.past_bound.is_some();
    let width = ui.available_width().max(0.0);

    // 1. Track and vertical readout mark.
    let (bar_rect, _) =
        ui.allocate_exact_size(egui::vec2(width, BAR_ROW_HEIGHT), egui::Sense::empty());
    if width > 0.0 {
        let painter = ui.painter();
        let track = egui::Rect::from_min_size(
            egui::pos2(bar_rect.left(), bar_rect.center().y - TRACK_HEIGHT / 2.0),
            egui::vec2(bar_rect.width(), TRACK_HEIGHT),
        );
        // The track, its fill and the readout mark are a bar and its mark: square,
        // as the design system keeps bars and data marks, whatever a chip rounds by.
        painter.rect_filled(track, radius::NONE, chrome::colour(sem.borders.default_));

        if let Some(num) = value.in_force.as_ref().and_then(serde_json::Value::as_f64) {
            let t = mark_at(num, lower, upper, scale);
            let fill_ink = if is_past_bound {
                chrome::tone_colour(Tone::Warning, mode)
            } else if is_set {
                chrome::mark_colour(mode)
            } else {
                chrome::colour(sem.text.muted)
            };
            let mark_ink = if is_past_bound {
                chrome::tone_colour(Tone::Warning, mode)
            } else if is_set {
                chrome::colour(sem.text.primary)
            } else {
                chrome::colour(sem.text.secondary)
            };
            let fill_w = (t * track.width()).clamp(0.0, track.width());
            if fill_w > 0.0 {
                let filled = egui::Rect::from_min_size(track.min, egui::vec2(fill_w, TRACK_HEIGHT));
                painter.rect_filled(filled, radius::NONE, fill_ink);
            }
            let max_left = (track.right() - MARK_WIDTH).max(track.left());
            let mark_left = (track.left() + t * (track.width() - MARK_WIDTH).max(0.0))
                .clamp(track.left(), max_left);
            let mark_rect = egui::Rect::from_min_size(
                egui::pos2(mark_left, bar_rect.center().y - MARK_HEIGHT / 2.0),
                egui::vec2(MARK_WIDTH.min(track.width()), MARK_HEIGHT),
            );
            painter.rect_filled(mark_rect, radius::NONE, mark_ink);
        }
    }

    let muted = chrome::colour(sem.text.muted);

    // 2. End words (`x-ends`), above the end numbers and dropped first when too narrow.
    if let Some((low_word, high_word)) = &value.ends {
        let low_galley = ui
            .painter()
            .layout_no_wrap(low_word.clone(), ui_font(), muted);
        let high_galley = ui
            .painter()
            .layout_no_wrap(high_word.clone(), ui_font(), muted);
        if low_galley.size().x + END_GAP + high_galley.size().x <= width {
            let row_h = low_galley.size().y.max(high_galley.size().y);
            let (words_rect, _) =
                ui.allocate_exact_size(egui::vec2(width, row_h), egui::Sense::empty());
            let painter = ui.painter();
            painter.galley(
                egui::pos2(
                    words_rect.left(),
                    words_rect.center().y - low_galley.size().y / 2.0,
                ),
                low_galley,
                muted,
            );
            painter.galley(
                egui::pos2(
                    words_rect.right() - high_galley.size().x,
                    words_rect.center().y - high_galley.size().y / 2.0,
                ),
                high_galley,
                muted,
            );
        }
    }

    // 3. End numbers, fitted through `text_ink::row_ends`.
    let lo_text = format_limit(lower);
    let hi_text = format_limit(upper);
    let num_h = ui
        .painter()
        .layout_no_wrap("0".to_owned(), mono_font(), muted)
        .size()
        .y;
    let (nums_rect, _) = ui.allocate_exact_size(egui::vec2(width, num_h), egui::Sense::empty());
    if width > 0.0 {
        let hi_ink = if is_past_bound {
            chrome::tone_colour(Tone::Warning, mode)
        } else {
            muted
        };
        let painter = ui.painter();
        text_ink::row_ends(
            painter,
            nums_rect,
            &TwoEndedRow {
                leading: &lo_text,
                trailing: &hi_text,
                font: mono_font(),
                gap: END_GAP,
                leading_ink: muted,
                trailing_ink: hi_ink,
            },
        );
    }
}

/// Note shown for a data bound: why it is missing when uncounted, or that it
/// may change when its writer is stale.
fn draw_bound_note(ui: &mut egui::Ui, bound: &Bound, mode: Mode) {
    let note = if bound.at_most.is_none() {
        if bound.writer_stale != Some(false) {
            match (&bound.writer, &bound.reason) {
                (Some(writer), _) => Some(known_once(writer)),
                (None, Some(reason)) if !reason.is_empty() => Some(reason.clone()),
                (None, _) => None,
            }
        } else {
            bound
                .reason
                .as_deref()
                .filter(|r| !r.is_empty())
                .map(str::to_string)
        }
    } else if bound.writer_stale == Some(true) {
        bound.writer.as_deref().map(may_change)
    } else {
        None
    };
    if let Some(note) = note {
        let sem = semantic(mode.is_dark());
        ui.add_space(spacing::SPACE_1);
        ui.label(
            egui::RichText::new(note)
                .font(ui_font())
                .color(chrome::colour(sem.text.muted)),
        );
    }
}

/// Draw an `enum` parameter's options as read-only chips, with the option in force filled.
fn draw_choices(ui: &mut egui::Ui, value: &StepValue, mode: Mode) {
    let active = value.in_force.as_ref().and_then(serde_json::Value::as_str);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(spacing::SPACE_2, spacing::SPACE_1);
        for option in &value.choices {
            let filled = active == Some(option.as_str());
            let w = chrome::chip_width(ui, option, ui_font());
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(w, control::HEIGHT_XS), egui::Sense::empty());
            chrome::chip(
                ui,
                rect,
                option,
                ui_font(),
                filled,
                egui::Sense::empty(),
                mode,
            );
        }
    });
}

/// Draw a plain scalar, list, or nested object value, indenting composite entries beneath their key.
fn draw_json_value(
    ui: &mut egui::Ui,
    value: &serde_json::Value,
    ink: egui::Color32,
    mode: Mode,
    depth: usize,
) {
    let sem = semantic(mode.is_dark());
    let muted = chrome::colour(sem.text.muted);
    match value {
        serde_json::Value::Array(items) if depth < MAX_JSON_DEPTH => {
            if items.is_empty() {
                ui.label(egui::RichText::new("[]").font(mono_font()).color(muted));
                return;
            }
            ui.indent(("step-value-list", depth), |ui| {
                for (index, item) in items.iter().enumerate() {
                    ui.push_id(index, |ui| {
                        draw_json_value(ui, item, ink, mode, depth + 1);
                    });
                }
            });
        }
        serde_json::Value::Object(map) if depth < MAX_JSON_DEPTH => {
            if map.is_empty() {
                ui.label(egui::RichText::new("{}").font(mono_font()).color(muted));
                return;
            }
            ui.indent(("step-value-object", depth), |ui| {
                for (k, v) in map {
                    ui.push_id(k, |ui| {
                        if is_composite(v) {
                            ui.label(egui::RichText::new(k).font(ui_font()).color(muted));
                            draw_json_value(ui, v, ink, mode, depth + 1);
                        } else {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(egui::RichText::new(k).font(ui_font()).color(muted));
                                ui.label(
                                    egui::RichText::new(format_json_scalar(v))
                                        .font(mono_font())
                                        .color(ink),
                                );
                            });
                        }
                    });
                }
            });
        }
        other => {
            ui.label(
                egui::RichText::new(format_json_scalar(other))
                    .font(mono_font())
                    .color(ink),
            );
        }
    }
}

/// Draw one role under Reads or Writes, showing [`NOT_SET`] when left out.
fn draw_role(ui: &mut egui::Ui, role: &RoleGiven, mode: Mode) {
    let sem = semantic(mode.is_dark());
    let muted = chrome::colour(sem.text.muted);
    let primary = chrome::colour(sem.text.primary);

    match &role.given {
        None => {
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new(&role.name).font(ui_font()).color(muted));
                ui.label(egui::RichText::new(NOT_SET).font(ui_font()).color(muted));
            });
        }
        Some(serde_json::Value::Array(items)) if items.iter().all(|v| !is_composite(v)) => {
            let joined = if items.is_empty() {
                "[]".to_string()
            } else {
                items
                    .iter()
                    .map(format_json_scalar)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new(&role.name).font(ui_font()).color(muted));
                ui.label(egui::RichText::new(joined).font(mono_font()).color(primary));
            });
        }
        Some(v) if is_composite(v) => {
            ui.label(egui::RichText::new(&role.name).font(ui_font()).color(muted));
            draw_json_value(ui, v, primary, mode, 0);
        }
        Some(v) => {
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new(&role.name).font(ui_font()).color(muted));
                ui.label(
                    egui::RichText::new(format_json_scalar(v))
                        .font(mono_font())
                        .color(primary),
                );
            });
        }
    }
}

/// Clickable disclosure under a parameter's first sentence that reveals `more`.
fn draw_more_disclosure(ui: &mut egui::Ui, step: &str, key: &str, more: &str, mode: Mode) {
    let sem = semantic(mode.is_dark());
    let id = ui.make_persistent_id(("step-value-more", step, key));
    let mut open = ui.data_mut(|d| d.get_temp::<bool>(id).unwrap_or(false));

    let muted = chrome::colour(sem.text.muted);
    let label_galley = ui
        .painter()
        .layout_no_wrap(MORE_LABEL.to_owned(), ui_font(), muted);
    let size = egui::vec2(
        DISCLOSURE_GLYPH_WIDTH + spacing::SPACE_1 + label_galley.size().x,
        label_galley.size().y.max(control::HEIGHT_XS),
    );
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if response.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }

    let ink = if response.hovered() {
        chrome::colour(sem.text.primary)
    } else {
        muted
    };
    let painter = ui.painter();
    let cx = rect.left() + DISCLOSURE_GLYPH_WIDTH / 2.0;
    let cy = rect.center().y;
    let r = 3.0;
    let triangle = if open {
        vec![
            egui::pos2(cx - r, cy - r * 0.6),
            egui::pos2(cx + r, cy - r * 0.6),
            egui::pos2(cx, cy + r * 0.8),
        ]
    } else {
        vec![
            egui::pos2(cx - r * 0.6, cy - r),
            egui::pos2(cx + r * 0.8, cy),
            egui::pos2(cx - r * 0.6, cy + r),
        ]
    };
    painter.add(egui::Shape::convex_polygon(
        triangle,
        ink,
        egui::Stroke::NONE,
    ));
    let text_galley = painter.layout_no_wrap(MORE_LABEL.to_owned(), ui_font(), ink);
    painter.galley(
        egui::pos2(
            rect.left() + DISCLOSURE_GLYPH_WIDTH + spacing::SPACE_1,
            rect.center().y - text_galley.size().y / 2.0,
        ),
        text_galley,
        ink,
    );

    if open {
        ui.add_space(spacing::SPACE_1);
        ui.label(
            egui::RichText::new(more)
                .font(ui_font())
                .color(chrome::colour(sem.text.secondary)),
        );
    }
}

fn is_composite(value: &serde_json::Value) -> bool {
    matches!(
        value,
        serde_json::Value::Array(_) | serde_json::Value::Object(_)
    )
}

/// Format a bar's numeric end limit: whole numbers with thousands separators,
/// fractional numbers in shortest form.
fn format_limit(v: f64) -> String {
    if !v.is_finite() {
        return v.to_string();
    }
    if v.fract() == 0.0 && v.abs() < 1e15 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let whole = v.abs() as u64;
        if v < 0.0 && whole > 0 {
            format!("-{}", thousands(whole))
        } else {
            thousands(whole)
        }
    } else {
        format!("{v}")
    }
}

/// Format a scalar JSON value for display without surrounding quotes.
fn format_json_scalar(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Null => NOT_SET.to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => {
            if let Some(u) = n.as_u64() {
                thousands(u)
            } else if let Some(i) = n.as_i64() {
                if i < 0 {
                    format!("-{}", thousands(i.unsigned_abs()))
                } else {
                    thousands(i.unsigned_abs())
                }
            } else if let Some(f) = n.as_f64() {
                format_limit(f)
            } else {
                n.to_string()
            }
        }
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::operation::{Bound, Range, RoleGiven};
    use crate::text_ink;

    fn sample_neighbors(at_most: Option<u64>) -> StepValue {
        StepValue {
            key: "neighbors".to_string(),
            sentence: "Number of nearby points each point looks at.".to_string(),
            more: Some(
                "Smaller values focus on local clusters; larger values preserve broad layout."
                    .to_string(),
            ),
            set: None,
            in_force: Some(json!(15)),
            range: Some(Range {
                lower: 2.0,
                upper: None,
                upper_exclusive: false,
            }),
            choices: Vec::new(),
            ends: Some(("local".to_string(), "global".to_string())),
            bound: Some(Bound {
                at_most,
                rows: at_most.map(|n| n + 1),
                path: "build/in.parquet".to_string(),
                writer: Some("write_input".to_string()),
                writer_stale: Some(at_most.is_none()),
                reason: at_most
                    .is_none()
                    .then(|| "build/in.parquet does not exist yet".to_string()),
            }),
            past_bound: None,
        }
    }

    fn sample_min_dist() -> StepValue {
        StepValue {
            key: "min_dist".to_string(),
            sentence: "How tightly points may pack together.".to_string(),
            more: None,
            set: None,
            in_force: Some(json!(0.1)),
            range: Some(Range {
                lower: 0.0,
                upper: Some(1.0),
                upper_exclusive: true,
            }),
            choices: Vec::new(),
            ends: Some(("packed".to_string(), "spread".to_string())),
            bound: None,
            past_bound: None,
        }
    }

    fn sample_metric() -> StepValue {
        StepValue {
            key: "metric".to_string(),
            sentence: "Distance measure between rows.".to_string(),
            more: None,
            set: Some(json!("cosine")),
            in_force: Some(json!("cosine")),
            range: None,
            choices: vec!["euclidean".to_string(), "cosine".to_string()],
            ends: None,
            bound: None,
            past_bound: None,
        }
    }

    fn sample_umap_values() -> StepValues {
        StepValues {
            step: "project".to_string(),
            operator: "umap_project".to_string(),
            summary: "Project numeric columns to two dimensions with UMAP.".to_string(),
            values: vec![
                sample_neighbors(Some(47)),
                sample_min_dist(),
                sample_metric(),
            ],
            reads: vec![
                RoleGiven {
                    name: "input".to_string(),
                    kind: "file".to_string(),
                    required: true,
                    given: Some(json!("build/in.parquet")),
                },
                RoleGiven {
                    name: "columns".to_string(),
                    kind: "column".to_string(),
                    required: true,
                    given: Some(json!(["x", "y"])),
                },
                RoleGiven {
                    name: "fit".to_string(),
                    kind: "file".to_string(),
                    required: false,
                    given: None,
                },
            ],
            writes: vec![
                RoleGiven {
                    name: "out".to_string(),
                    kind: "file".to_string(),
                    required: true,
                    given: Some(json!("build/out.parquet")),
                },
                RoleGiven {
                    name: "fit".to_string(),
                    kind: "file".to_string(),
                    required: false,
                    given: None,
                },
            ],
        }
    }

    fn run_frame_with_events(
        ctx: &egui::Context,
        width: f32,
        mode: Mode,
        values: &StepValues,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        crate::apply_theme_without_unaligned_marker(ctx, mode);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 900.0),
            )),
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                draw_step_values(ui, values, mode);
            });
        })
    }

    fn run_frame(
        ctx: &egui::Context,
        width: f32,
        mode: Mode,
        values: &StepValues,
    ) -> egui::FullOutput {
        run_frame_with_events(ctx, width, mode, values, Vec::new())
    }

    #[test]
    fn bar_scale_picks_log_only_above_zero_and_over_hundred_times() {
        assert_eq!(bar_scale(2.0, 47.0), Scale::Straight);
        assert_eq!(bar_scale(2.0, 26_528.0), Scale::Log);
        assert_eq!(bar_scale(0.0, 1.0), Scale::Straight);
        assert_eq!(bar_scale(2.0, 200.0), Scale::Straight);
        assert_eq!(bar_scale(2.0, 200.1), Scale::Log);
        assert_eq!(bar_scale(-1.0, 1000.0), Scale::Straight);
    }

    #[test]
    fn mark_at_clamps_and_maps_straight_and_log() {
        assert_eq!(mark_at(48.0, 2.0, 47.0, Scale::Straight), 1.0);
        assert_eq!(mark_at(2.0, 2.0, 47.0, Scale::Straight), 0.0);
        assert_eq!(mark_at(1.0, 2.0, 47.0, Scale::Straight), 0.0);
        let mid_log = mark_at(20.0, 2.0, 200.0, Scale::Log);
        assert!((mid_log - 0.5).abs() < 1e-5, "expected 0.5, got {mid_log}");
    }

    #[test]
    fn drawn_as_classifies_bars_choices_and_rows() {
        assert_eq!(
            drawn_as(&sample_neighbors(Some(47))),
            Drawn::Bar {
                lower: 2.0,
                upper: 47.0,
                scale: Scale::Straight,
            }
        );
        assert_eq!(
            drawn_as(&sample_neighbors(Some(26_528))),
            Drawn::Bar {
                lower: 2.0,
                upper: 26_528.0,
                scale: Scale::Log,
            }
        );
        assert_eq!(drawn_as(&sample_neighbors(None)), Drawn::Row);
        assert_eq!(drawn_as(&sample_metric()), Drawn::Choices);

        let list_value = StepValue {
            key: "rules".to_string(),
            sentence: "Blocking rules.".to_string(),
            more: None,
            set: Some(json!(["l.zip = r.zip", "l.name = r.name"])),
            in_force: Some(json!(["l.zip = r.zip", "l.name = r.name"])),
            range: None,
            choices: Vec::new(),
            ends: None,
            bound: None,
            past_bound: None,
        };
        assert_eq!(drawn_as(&list_value), Drawn::Row);

        assert_eq!(
            drawn_as(&sample_min_dist()),
            Drawn::Bar {
                lower: 0.0,
                upper: 1.0,
                scale: Scale::Straight,
            }
        );

        // When both schema maximum and data bound exist, take the tighter limit.
        let mut capped = sample_neighbors(Some(26_528));
        capped.range = Some(Range {
            lower: 2.0,
            upper: Some(200.0),
            upper_exclusive: false,
        });
        assert_eq!(
            drawn_as(&capped),
            Drawn::Bar {
                lower: 2.0,
                upper: 200.0,
                scale: Scale::Straight,
            }
        );
        let mut tightened = sample_neighbors(Some(47));
        tightened.range = Some(Range {
            lower: 2.0,
            upper: Some(200.0),
            upper_exclusive: false,
        });
        assert_eq!(
            drawn_as(&tightened),
            Drawn::Bar {
                lower: 2.0,
                upper: 47.0,
                scale: Scale::Straight,
            }
        );
    }

    #[test]
    fn draw_umap_values_has_no_text_collisions_at_default_and_min_widths() {
        let values = sample_umap_values();
        for mode in [Mode::Light, Mode::Dark] {
            for width in [280.0, 200.0, 164.0] {
                let ctx = egui::Context::default();
                let out = run_frame(&ctx, width, mode, &values);
                let drawn = text_ink::flattened_text(&out.shapes);
                let collisions = text_ink::collisions(&drawn);
                assert!(
                    collisions.is_empty(),
                    "collisions in {mode:?} at width {width}: {collisions:#?}"
                );
                let texts: Vec<&str> = drawn.iter().map(|t| t.text.as_str()).collect();
                assert!(texts.contains(&"neighbors"), "{texts:?}");
                assert!(texts.contains(&"min_dist"), "{texts:?}");
                assert!(texts.contains(&"metric"), "{texts:?}");
                assert!(texts.contains(&"2"), "{texts:?}");
                assert!(texts.contains(&"47"), "{texts:?}");
                assert!(texts.contains(&"local"), "{texts:?}");
                assert!(texts.contains(&"global"), "{texts:?}");
                assert!(texts.contains(&"euclidean"), "{texts:?}");
                assert!(texts.contains(&"cosine"), "{texts:?}");
                assert!(texts.contains(&SET), "{texts:?}");
                assert!(texts.contains(&DEFAULT), "{texts:?}");
                assert!(texts.contains(&NOT_SET), "{texts:?}");

                // Parameter order matches StepValues::values.
                let pos_neighbors = texts.iter().position(|t| *t == "neighbors").unwrap();
                let pos_min_dist = texts.iter().position(|t| *t == "min_dist").unwrap();
                let pos_metric = texts.iter().position(|t| *t == "metric").unwrap();
                assert!(pos_neighbors < pos_min_dist && pos_min_dist < pos_metric);
            }
        }
    }

    #[test]
    fn narrow_bar_drops_end_words_before_numbers() {
        let mut values = sample_umap_values();
        values.values = vec![StepValue {
            ends: Some((
                "tightly local neighbourhood".to_string(),
                "broad global structure".to_string(),
            )),
            ..sample_neighbors(Some(47))
        }];
        let ctx = egui::Context::default();
        // Narrow enough that the long end words cannot sit beside each other,
        // while `2` and `47` still fit cleanly.
        let out = run_frame(&ctx, 160.0, Mode::Light, &values);
        let drawn = text_ink::flattened_text(&out.shapes);
        let collisions = text_ink::collisions(&drawn);
        assert!(collisions.is_empty(), "collisions: {collisions:#?}");
        let texts: Vec<&str> = drawn.iter().map(|t| t.text.as_str()).collect();
        assert!(
            !texts.contains(&"tightly local neighbourhood")
                && !texts.contains(&"broad global structure"),
            "end words should drop when too narrow: {texts:?}"
        );
        assert!(texts.contains(&"2") && texts.contains(&"47"), "{texts:?}");
    }

    #[test]
    fn bound_notes_and_past_bound_render_expected_sentences() {
        // Unbuilt input -> known once <writer> runs.
        let mut unbuilt = sample_umap_values();
        unbuilt.values = vec![sample_neighbors(None)];
        let ctx = egui::Context::default();
        let out = run_frame(&ctx, 260.0, Mode::Light, &unbuilt);
        let drawn = text_ink::flattened_text(&out.shapes);
        assert!(text_ink::collisions(&drawn).is_empty());
        let texts: Vec<String> = drawn.into_iter().map(|t| t.text).collect();
        assert!(
            texts.iter().any(|t| t.contains(&known_once("write_input"))),
            "{texts:?}"
        );

        // Uncounted bound with a clean writer -> show arc's reason, not "known once".
        let mut clean_uncounted = sample_umap_values();
        let mut v = sample_neighbors(None);
        if let Some(bound) = v.bound.as_mut() {
            bound.writer_stale = Some(false);
            bound.reason = Some("build/in*.parquet is a glob and cannot be counted".to_string());
        }
        clean_uncounted.values = vec![v];
        let ctx = egui::Context::default();
        let out = run_frame(&ctx, 260.0, Mode::Light, &clean_uncounted);
        let drawn = text_ink::flattened_text(&out.shapes);
        assert!(text_ink::collisions(&drawn).is_empty());
        let joined_clean: String = drawn
            .iter()
            .map(|t| t.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            joined_clean.contains("is a glob and cannot be counted"),
            "{joined_clean}"
        );
        assert!(
            !joined_clean.contains(&known_once("write_input")),
            "should not tell the reader to run a clean writer: {joined_clean}"
        );

        // Stale writer -> may change once <writer> runs.
        let mut stale = sample_umap_values();
        if let Some(bound) = stale.values[0].bound.as_mut() {
            bound.writer_stale = Some(true);
        }
        let ctx = egui::Context::default();
        let out = run_frame(&ctx, 260.0, Mode::Light, &stale);
        let drawn = text_ink::flattened_text(&out.shapes);
        assert!(text_ink::collisions(&drawn).is_empty());
        let texts: Vec<String> = drawn.into_iter().map(|t| t.text).collect();
        assert!(
            texts.iter().any(|t| t.contains(&may_change("write_input"))),
            "{texts:?}"
        );

        // Past bound -> arc's refusal sentence is drawn.
        let mut past = sample_umap_values();
        past.values[0].set = Some(json!(48));
        past.values[0].in_force = Some(json!(48));
        past.values[0].past_bound =
            Some("umap_project: neighbors (48) must be less than the input's 48 rows".to_string());
        let ctx = egui::Context::default();
        let out = run_frame(&ctx, 260.0, Mode::Light, &past);
        let drawn = text_ink::flattened_text(&out.shapes);
        assert!(text_ink::collisions(&drawn).is_empty());
        let joined: String = drawn
            .iter()
            .map(|t| t.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            joined.contains("must be less than the input's 48 rows"),
            "{joined}"
        );
    }

    #[test]
    fn more_disclosure_opens_and_closes_on_click() {
        let values = sample_umap_values();
        let ctx = egui::Context::default();

        // First pass: collapsed by default, remainder hidden.
        let out = run_frame(&ctx, 260.0, Mode::Light, &values);
        let drawn = text_ink::flattened_text(&out.shapes);
        let more_pos = drawn
            .iter()
            .find(|t| t.text == MORE_LABEL)
            .expect("More disclosure should be drawn")
            .ink
            .center();
        let joined: String = drawn
            .iter()
            .map(|t| t.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            !joined.contains("local clusters"),
            "remainder should be hidden while collapsed: {joined}"
        );

        // Click on "More": remainder appears on the next pass.
        let click_at = |pos: egui::Pos2| {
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
        };
        let _ = run_frame_with_events(&ctx, 260.0, Mode::Light, &values, click_at(more_pos));
        let out_open = run_frame(&ctx, 260.0, Mode::Light, &values);
        let drawn_open = text_ink::flattened_text(&out_open.shapes);
        assert!(text_ink::collisions(&drawn_open).is_empty());
        let joined_open: String = drawn_open
            .iter()
            .map(|t| t.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            joined_open.contains("local clusters"),
            "remainder should appear after clicking More: {joined_open}"
        );

        // Second click on "More": remainder folds back away.
        let more_pos_open = drawn_open
            .iter()
            .find(|t| t.text == MORE_LABEL)
            .expect("More disclosure remains visible while open")
            .ink
            .center();
        let _ = run_frame_with_events(&ctx, 260.0, Mode::Light, &values, click_at(more_pos_open));
        let out_closed = run_frame(&ctx, 260.0, Mode::Light, &values);
        let drawn_closed = text_ink::flattened_text(&out_closed.shapes);
        let joined_closed: String = drawn_closed
            .iter()
            .map(|t| t.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            !joined_closed.contains("local clusters"),
            "remainder should hide after clicking More again: {joined_closed}"
        );
    }

    #[test]
    fn bar_senses_neither_hover_nor_drag() {
        let mut values = sample_umap_values();
        values.values = vec![sample_neighbors(Some(26_528))];
        let ctx = egui::Context::default();
        let out = run_frame(&ctx, 260.0, Mode::Light, &values);
        let drawn = text_ink::flattened_text(&out.shapes);
        let key_y = drawn
            .iter()
            .find(|t| t.text == "neighbors")
            .unwrap()
            .ink
            .bottom();
        let local_y = drawn.iter().find(|t| t.text == "local").unwrap().ink.top();
        let bar_mid = egui::pos2(100.0, (key_y + local_y) / 2.0);
        let drag_events = vec![
            egui::Event::PointerMoved(bar_mid),
            egui::Event::PointerButton {
                pos: bar_mid,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerMoved(egui::pos2(bar_mid.x + 40.0, bar_mid.y)),
        ];
        let out_after = run_frame_with_events(&ctx, 260.0, Mode::Light, &values, drag_events);
        assert_eq!(
            out_after.platform_output.cursor_icon,
            egui::CursorIcon::Default
        );
        assert!(!ctx.egui_is_using_pointer());
        let texts: Vec<&str> = drawn.iter().map(|t| t.text.as_str()).collect();
        assert!(texts.contains(&"26,528"), "{texts:?}");
    }

    #[test]
    fn nested_list_and_object_values_render_without_collisions() {
        let values = StepValues {
            step: "resolve".to_string(),
            operator: "splink_resolve".to_string(),
            summary: "Link records.".to_string(),
            values: vec![
                StepValue {
                    key: "blocking_rules".to_string(),
                    sentence: "SQL predicates for candidate pairs.".to_string(),
                    more: None,
                    set: Some(json!(["l.zip = r.zip", "l.surname = r.surname"])),
                    in_force: Some(json!(["l.zip = r.zip", "l.surname = r.surname"])),
                    range: None,
                    choices: Vec::new(),
                    ends: None,
                    bound: None,
                    past_bound: None,
                },
                StepValue {
                    key: "em".to_string(),
                    sentence: "Expectation-maximisation settings.".to_string(),
                    more: None,
                    set: Some(json!({ "max_iterations": 25, "tolerance": 0.0001 })),
                    in_force: Some(json!({ "max_iterations": 25, "tolerance": 0.0001 })),
                    range: None,
                    choices: Vec::new(),
                    ends: None,
                    bound: None,
                    past_bound: None,
                },
                StepValue {
                    key: "seed".to_string(),
                    sentence: "Optional random seed.".to_string(),
                    more: None,
                    set: None,
                    in_force: None,
                    range: None,
                    choices: Vec::new(),
                    ends: None,
                    bound: None,
                    past_bound: None,
                },
            ],
            reads: Vec::new(),
            writes: Vec::new(),
        };

        let ctx = egui::Context::default();
        let out = run_frame(&ctx, 200.0, Mode::Light, &values);
        let drawn = text_ink::flattened_text(&out.shapes);
        let collisions = text_ink::collisions(&drawn);
        assert!(collisions.is_empty(), "collisions: {collisions:#?}");
        let texts: Vec<&str> = drawn.iter().map(|t| t.text.as_str()).collect();
        assert!(texts.contains(&"blocking_rules"), "{texts:?}");
        assert!(texts.contains(&"l.zip = r.zip"), "{texts:?}");
        assert!(texts.contains(&"max_iterations"), "{texts:?}");
        assert!(texts.contains(&"25"), "{texts:?}");
        assert!(texts.contains(&"seed"), "{texts:?}");
        assert!(texts.contains(&NOT_SET), "{texts:?}");
    }
}
