//! Highlighted SQL code editor surface with active-clause wash, expression
//! highlight, line-number gutter, full-contrast read-only treatment, and scoped
//! SQL completions popup for live query inspection.

use std::ops::Range;

use brightfield_engine::{
    complete_sql_for_cursor, lex_sql, CompletionKind, CursorAnalysis, SqlCompletionItem, SqlToken,
    SqlTokenKind, WarmSchema,
};
use brightfield_workbench::chrome;
use meridian_design::{control, radius, scales, semantic, spacing, typography, Elevation, Rgba};

use crate::column_mark::{ColumnMark, ColumnMarkDrawn, ColumnMarkIndex, MarkPaint, MarkShape};
use crate::design::{to_color32, Mode};
use crate::editor::{treatment, Access};

/// Maximum number of completion rows shown in the floating popup at once.
pub(crate) const MAX_VISIBLE_COMPLETIONS: usize = 12;

/// Minimum width of the scoped SQL completions popup in logical points.
const POPUP_MIN_WIDTH: f32 = 220.0;

/// Maximum width of the scoped SQL completions popup in logical points.
pub(crate) const POPUP_MAX_WIDTH: f32 = 380.0;

/// Persistent UI state for one step's SQL editor surface.
#[derive(Clone, Debug, Default)]
pub struct StepEditorState {
    /// Whether the scoped SQL completions popup is currently visible.
    pub completion_open: bool,
    /// Highlighted row index inside [`Self::completions`].
    pub completion_selected: usize,
    /// Current ranked completion items matching the cursor scope.
    pub completions: Vec<SqlCompletionItem>,
    /// Cursor byte offset where Escape suppressed auto-opening completions.
    pub completion_suppressed_cursor: Option<usize>,
    /// Last observed primary cursor offset in UTF-8 bytes.
    pub cursor_byte: usize,
    /// Last observed primary cursor offset in Unicode scalar values.
    pub cursor_char: usize,
    /// Screen rect of the caret during the last rendered frame.
    pub last_cursor_rect: Option<egui::Rect>,
    /// When set, move the `TextEdit` caret to this byte offset on the next frame.
    pub pending_cursor_byte: Option<usize>,
    /// When true, request keyboard focus on the next rendered frame.
    pub force_focus: bool,
    /// Byte span in the SQL text that an accepted completion replaces.
    pub active_prefix_span: Range<usize>,
    /// Snapshot of the SQL text against which `active_prefix_span` and
    /// `completions` were computed, preventing stale replacements.
    pub popup_text: String,
    /// Drawn hit rects for visible completion rows (in popup display order).
    pub completion_item_rects: Vec<egui::Rect>,
    /// Last rendered popup bounding rect, used to dismiss on outside click.
    pub last_popup_rect: Option<egui::Rect>,
    /// Last observed SQL buffer text, used to detect edits and reset suppression.
    pub last_text: String,
    /// Last observed prefix length at the cursor.
    pub last_prefix_len: usize,
    /// Set when an edit occurs before a matching cursor analysis arrives so the
    /// popup opens once the worker replies instead of staying closed.
    pub pending_auto_open: bool,
    /// Set when `Ctrl+Space` is pressed before a matching cursor analysis
    /// arrives so the popup opens once the worker replies.
    pub pending_manual_open: bool,
}

/// Inputs for one rendered frame of [`draw_step_sql_editor`].
pub struct StepEditorInput<'a> {
    /// Stable egui ID salt for this step editor.
    pub id_salt: &'a str,
    /// Live SQL buffer edited in place when `access == Access::Editable`.
    pub text: &'a mut String,
    /// Editable vs full-contrast selectable read-only treatment.
    pub access: Access,
    /// The width kept clear at the trailing end of the foot, for a control the
    /// caller draws there.
    pub foot_trailing: f32,
    /// Light or dark theme mode.
    pub mode: Mode,
    /// Lexed SQL tokens from the latest script snapshot.
    pub tokens: &'a [SqlToken],
    /// Byte span of the active `SELECT` clause for pale focus wash.
    pub active_select_span: Option<Range<usize>>,
    /// Byte span of the active AST expression under the cursor.
    pub active_expr_span: Option<Range<usize>>,
    /// Introspected schema (or static fallback) for scoped SQL completions.
    pub schema: Option<&'a WarmSchema>,
    /// Cursor analysis from the latest script snapshot.
    pub analysis: Option<&'a CursorAnalysis>,
    /// Whether SQL completions popup is enabled for this frame.
    pub completions_available: bool,
    /// Table column marks for kind-coloured SQL tokens, completions, and the
    /// referenced-columns chip strip.
    pub column_marks: Option<&'a ColumnMarkIndex>,
}

/// Outcome reported by one rendered frame of [`draw_step_sql_editor`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StepEditorOutcome {
    /// True when the SQL text changed this frame (typing or completion insert).
    pub changed: bool,
    /// True when the cursor moved without a text edit.
    pub cursor_changed: bool,
    /// Primary cursor position in UTF-8 bytes at end of frame.
    pub cursor_byte: usize,
    /// True when the SQL `TextEdit` holds keyboard focus.
    pub focused: bool,
    /// True when `Cmd+Return` was pressed while focused in the editor.
    pub run_requested: bool,
    /// Label of the completion inserted this frame, if any.
    pub completion_accepted: Option<String>,
    /// Shared column mark chips drawn for columns referenced in the SQL text.
    pub column_marks: Vec<ColumnMarkDrawn>,
}

/// Palette resolved from Meridian semantic tokens and 12-step scales.
struct SqlInks {
    plain: Rgba,
    keyword: Rgba,
    string: Rgba,
    number: Rgba,
    comment: Rgba,
    operator: Rgba,
    select_wash: Rgba,
    expr_wash: Rgba,
}

fn sql_inks(dark: bool) -> SqlInks {
    let sem = semantic(dark);
    let (maritime, green, amber) = if dark {
        (
            scales::MARITIME_DARK,
            scales::GREEN_DARK,
            scales::AMBER_DARK,
        )
    } else {
        (
            scales::MARITIME_LIGHT,
            scales::GREEN_LIGHT,
            scales::AMBER_LIGHT,
        )
    };
    SqlInks {
        plain: sem.text.primary,
        keyword: maritime[10],
        string: green[10],
        number: amber[10],
        comment: sem.text.muted,
        operator: sem.text.secondary,
        select_wash: maritime[2],
        expr_wash: amber[2],
    }
}

impl SqlInks {
    fn for_kind(&self, kind: SqlTokenKind) -> Rgba {
        match kind {
            SqlTokenKind::Keyword => self.keyword,
            SqlTokenKind::String | SqlTokenKind::DollarString => self.string,
            SqlTokenKind::Number => self.number,
            SqlTokenKind::LineComment | SqlTokenKind::BlockComment => self.comment,
            SqlTokenKind::Operator | SqlTokenKind::Punct => self.operator,
            SqlTokenKind::Identifier | SqlTokenKind::QuotedIdentifier => self.plain,
        }
    }
}

/// Build an egui [`egui::text::LayoutJob`] highlighting `sql` with Meridian
/// semantic tokens, optional `active_select_span` focus wash, and optional
/// `active_expr_span` warm highlight.
#[must_use]
pub fn sql_layout_job(
    sql: &str,
    tokens: &[SqlToken],
    active_select_span: Option<&Range<usize>>,
    active_expr_span: Option<&Range<usize>>,
    font: egui::FontId,
    dark: bool,
) -> egui::text::LayoutJob {
    sql_layout_job_with_marks(
        sql,
        tokens,
        active_select_span,
        active_expr_span,
        None,
        font,
        dark,
    )
}

/// Build an egui [`egui::text::LayoutJob`] highlighting `sql` with Meridian
/// semantic tokens, optional `active_select_span` focus wash, optional
/// `active_expr_span` warm highlight, and kind-coloured column references from
/// `column_marks`.
#[must_use]
pub fn sql_layout_job_with_marks(
    sql: &str,
    tokens: &[SqlToken],
    active_select_span: Option<&Range<usize>>,
    active_expr_span: Option<&Range<usize>>,
    column_marks: Option<&ColumnMarkIndex>,
    font: egui::FontId,
    dark: bool,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let inks = sql_inks(dark);
    if sql.is_empty() {
        return egui::text::LayoutJob::single_section(
            String::new(),
            egui::TextFormat::simple(font, to_color32(inks.plain)),
        );
    }
    let mode = if dark { Mode::Dark } else { Mode::Light };
    let owned_tokens;
    let tok_slice = if tokens_valid_for(sql, tokens) {
        tokens
    } else {
        owned_tokens = lex_sql(sql);
        &owned_tokens
    };
    let col_tokens = column_marks
        .filter(|m| !m.is_empty())
        .map(|m| m.sql_column_tokens(sql, tok_slice))
        .unwrap_or_default();

    let clamp = |b: usize| clamp_char_boundary(sql, b);
    let select = active_select_span
        .map(|r| clamp(r.start)..clamp(r.end))
        .filter(|r| r.start < r.end);
    let expr = active_expr_span
        .map(|r| clamp(r.start)..clamp(r.end))
        .filter(|r| r.start < r.end);

    // Collect every byte boundary where syntax ink or background wash may change.
    let mut bounds = Vec::with_capacity(tok_slice.len() * 2 + 6);
    bounds.push(0);
    bounds.push(sql.len());
    for tok in tok_slice {
        bounds.push(clamp(tok.span.start));
        bounds.push(clamp(tok.span.end));
    }
    if let Some(r) = &select {
        bounds.push(r.start);
        bounds.push(r.end);
    }
    if let Some(r) = &expr {
        bounds.push(r.start);
        bounds.push(r.end);
    }
    bounds.sort_unstable();
    bounds.dedup();

    let mut tok_idx = 0usize;
    let mut col_idx = 0usize;
    for pair in bounds.windows(2) {
        let start = pair[0];
        let end = pair[1];
        if start >= end {
            continue;
        }
        while tok_idx < tok_slice.len() && tok_slice[tok_idx].span.end <= start {
            tok_idx += 1;
        }
        while col_idx < col_tokens.len() && col_tokens[col_idx].0.end <= start {
            col_idx += 1;
        }
        let col_mark = col_tokens
            .get(col_idx)
            .filter(|(span, _)| span.start <= start && end <= span.end)
            .map(|(_, mark)| *mark);
        let (fg_color, underline) = if let Some(mark) = col_mark {
            let col_inks = mark.inks(mode);
            (
                chrome::colour(col_inks.text),
                egui::Stroke::new(1.0, chrome::colour(col_inks.bar)),
            )
        } else {
            let fg = tok_slice
                .get(tok_idx)
                .filter(|t| t.span.start <= start && start < t.span.end)
                .map_or(inks.plain, |t| inks.for_kind(t.kind));
            (to_color32(fg), egui::Stroke::NONE)
        };
        let in_expr = expr
            .as_ref()
            .is_some_and(|r| r.start <= start && end <= r.end);
        let in_select = select
            .as_ref()
            .is_some_and(|r| r.start <= start && end <= r.end);
        let mut format = egui::TextFormat::simple(font.clone(), fg_color);
        format.underline = underline;
        if in_expr {
            format.background = to_color32(inks.expr_wash);
        } else if in_select {
            format.background = to_color32(inks.select_wash);
        }
        job.append(&sql[start..end], 0.0, format);
    }
    job
}

fn tokens_valid_for(sql: &str, tokens: &[SqlToken]) -> bool {
    if tokens.is_empty() {
        return sql.trim().is_empty();
    }
    let mut prev_end = 0usize;
    for tok in tokens {
        if tok.span.start < prev_end
            || tok.span.end > sql.len()
            || !sql.is_char_boundary(tok.span.start)
            || !sql.is_char_boundary(tok.span.end)
        {
            return false;
        }
        prev_end = tok.span.end;
    }
    true
}

fn clamp_char_boundary(text: &str, byte: usize) -> usize {
    let mut idx = byte.min(text.len());
    while idx > 0 && !text.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn byte_to_char(text: &str, byte: usize) -> usize {
    let clamped = clamp_char_boundary(text, byte);
    text[..clamped].chars().count()
}

fn char_to_byte(text: &str, char_idx: usize) -> usize {
    text.char_indices()
        .nth(char_idx)
        .map_or(text.len(), |(b, _)| b)
}

fn line_col_from_byte(text: &str, byte: usize) -> (usize, usize) {
    let clamped = clamp_char_boundary(text, byte);
    let mut line = 1usize;
    let mut col = 1usize;
    for ch in text[..clamped].chars() {
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}

/// Compute ranked SQL completions for `analysis` and `schema` at the active
/// prefix span in `sql`.
#[must_use]
pub fn completions_for_state(
    analysis: &CursorAnalysis,
    sql: &str,
    schema: &WarmSchema,
) -> Vec<SqlCompletionItem> {
    let start = clamp_char_boundary(sql, analysis.prefix_span.start);
    let end = clamp_char_boundary(sql, analysis.prefix_span.end);
    let prefix = if start <= end { &sql[start..end] } else { "" };
    complete_sql_for_cursor(analysis, prefix, schema)
}

fn completion_kind_tag(kind: CompletionKind) -> &'static str {
    match kind {
        CompletionKind::Table => "table",
        CompletionKind::Cte => "cte",
        CompletionKind::Column => "col",
        CompletionKind::Function => "fn",
        CompletionKind::Keyword => "kw",
    }
}

fn accept_completion(
    state: &mut StepEditorState,
    text: &mut String,
    index: usize,
) -> Option<String> {
    if !state.popup_text.is_empty() && state.popup_text != *text {
        state.completion_open = false;
        return None;
    }
    let item = state.completions.get(index)?.clone();
    let cur = clamp_char_boundary(text, state.cursor_byte);
    let raw_start = state.active_prefix_span.start;
    let raw_end = state.active_prefix_span.end;
    if raw_start > raw_end
        || raw_end > text.len()
        || !text.is_char_boundary(raw_start)
        || !text.is_char_boundary(raw_end)
        || raw_end != cur
    {
        state.completion_open = false;
        return None;
    }
    let replace_range = raw_start..raw_end;
    let inserted = item.insert_text();
    let insert_end = replace_range.start + inserted.len();
    text.replace_range(replace_range, &inserted);
    state.cursor_byte = insert_end;
    state.cursor_char = byte_to_char(text, insert_end);
    state.pending_cursor_byte = Some(insert_end);
    state.completion_open = false;
    state.completion_selected = 0;
    state.completion_suppressed_cursor = None;
    state.last_text = text.clone();
    state.popup_text.clear();
    state.pending_auto_open = false;
    state.pending_manual_open = false;
    Some(item.label)
}

fn editor_widget_id(id_salt: &str) -> egui::Id {
    egui::Id::new(("step-sql-edit", id_salt))
}

/// Intercept `Cmd+Enter`, `Ctrl+Space`, and active completion popup navigation
/// keys before `TextEdit` consumes them.
fn intercept_editor_keys(
    ui: &egui::Ui,
    state: &mut StepEditorState,
    input: &mut StepEditorInput<'_>,
    outcome: &mut StepEditorOutcome,
) -> bool {
    if input.access != Access::Editable {
        return false;
    }
    let edit_id = editor_widget_id(input.id_salt);
    let has_focus = state.force_focus || ui.ctx().memory(|m| m.has_focus(edit_id));
    if !has_focus {
        return false;
    }
    let mut manual_open = false;
    if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)) {
        outcome.run_requested = true;
    }
    if input.completions_available
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::Space))
    {
        state.completion_suppressed_cursor = None;
        manual_open = true;
    }
    if state.completion_open && !state.completions.is_empty() {
        let len = state.completions.len().min(MAX_VISIBLE_COMPLETIONS);
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)) {
            state.completion_selected = (state.completion_selected + 1) % len;
        } else if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
            state.completion_selected = if state.completion_selected == 0 {
                len - 1
            } else {
                state.completion_selected - 1
            };
        } else if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            state.completion_open = false;
            state.pending_auto_open = false;
            state.pending_manual_open = false;
            state.completion_suppressed_cursor = Some(state.cursor_byte);
        } else if ui.input_mut(|i| {
            i.consume_key(egui::Modifiers::NONE, egui::Key::Tab)
                || (!i.modifiers.command
                    && !i.modifiers.ctrl
                    && !i.modifiers.alt
                    && i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
        }) {
            let pick = state.completion_selected.min(len.saturating_sub(1));
            if let Some(label) = accept_completion(state, input.text, pick) {
                outcome.changed = true;
                outcome.completion_accepted = Some(label);
                outcome.cursor_byte = state.cursor_byte;
            }
        }
    }
    manual_open
}

fn should_auto_open(sql: &str, cursor_byte: usize, prefix_span: &Range<usize>) -> bool {
    let prefix_len = prefix_span.end.saturating_sub(prefix_span.start);
    if prefix_len >= 1 {
        return true;
    }
    let cur = clamp_char_boundary(sql, cursor_byte);
    sql[..cur].ends_with('.')
}

/// Render the step SQL editor with line-number gutter, highlighting, read-only
/// treatment, keyboard interception, and scoped SQL completions popup.
pub fn draw_step_sql_editor(
    ui: &mut egui::Ui,
    state: &mut StepEditorState,
    mut input: StepEditorInput<'_>,
) -> StepEditorOutcome {
    let dark = input.mode.is_dark();
    let treat = treatment(input.access, dark);
    let foot_h = control::binding(spacing::ROW_DENSE).row;
    let avail = ui.available_rect_before_wrap();
    let referenced_marks: Vec<ColumnMark> = input
        .column_marks
        .map(|m| {
            m.referenced_in_sql(input.text)
                .into_iter()
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let editor_rect = egui::Rect::from_min_max(
        avail.min,
        egui::pos2(avail.max.x, (avail.max.y - foot_h).max(avail.min.y)),
    );
    let foot_rect = egui::Rect::from_min_max(egui::pos2(avail.min.x, editor_rect.max.y), avail.max);

    let mut outcome = StepEditorOutcome::default();
    let manual_open = intercept_editor_keys(ui, state, &mut input, &mut outcome);

    ui.painter()
        .rect_filled(avail, radius::PANEL, to_color32(treat.background));

    let inner_rect = editor_rect.shrink(spacing::SPACE_3);
    let mut inner = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    inner.shrink_clip_rect(inner_rect);

    let font = egui::TextStyle::Monospace.resolve(inner.style());
    let row_h = inner.text_style_height(&egui::TextStyle::Monospace);
    let tokens_owned = if tokens_valid_for(input.text, input.tokens) {
        input.tokens.to_vec()
    } else {
        lex_sql(input.text)
    };
    let active_select = input.active_select_span.clone();
    let active_expr = input.active_expr_span.clone();
    let edit_id = editor_widget_id(input.id_salt);
    let prev_cursor_byte = state.cursor_byte;

    // Detect pointer interaction inside the previous frame's popup rect before
    // `TextEdit` runs so clicking a completion row neither jumps the caret nor
    // dismisses the popup before release fires.
    let pointer_in_popup = state.completion_open
        && state.last_popup_rect.is_some_and(|popup| {
            ui.input(|i| {
                (i.pointer.primary_down()
                    || i.pointer.button_pressed(egui::PointerButton::Primary)
                    || i.pointer.button_released(egui::PointerButton::Primary))
                    && i.pointer
                        .interact_pos()
                        .or_else(|| i.pointer.hover_pos())
                        .is_some_and(|p| popup.contains(p))
            })
        });

    let scroll_out = egui::ScrollArea::both()
        .id_salt((input.id_salt, "scroll"))
        .auto_shrink([false, false])
        .show(&mut inner, |ui| {
            let sem = semantic(dark);
            let n_lines = input.text.split('\n').count().max(1);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = spacing::CONTROL_GAP;

                // Right-aligned line-number gutter, matching `editor.rs`.
                let digits = n_lines.to_string().len();
                let char_w = ui.ctx().fonts_mut(|f| f.glyph_width(&font, '0'));
                let gutter_size = egui::vec2(digits as f32 * char_w, row_h * n_lines as f32);
                let (gutter_rect, _) = ui.allocate_exact_size(gutter_size, egui::Sense::hover());
                let painter = ui.painter();
                for i in 0..n_lines {
                    let y = gutter_rect.min.y + (i as f32 + 0.5) * row_h;
                    painter.text(
                        egui::pos2(gutter_rect.max.x, y),
                        egui::Align2::RIGHT_CENTER,
                        i + 1,
                        font.clone(),
                        to_color32(sem.text.muted),
                    );
                }

                let hl_font = font.clone();
                let hl_tokens = tokens_owned.clone();
                let hl_select = active_select.clone();
                let hl_expr = active_expr.clone();
                let hl_marks = input.column_marks.cloned();
                let mut layouter = move |ui: &egui::Ui, buf: &dyn egui::TextBuffer, _wrap: f32| {
                    let job = sql_layout_job_with_marks(
                        buf.as_str(),
                        &hl_tokens,
                        hl_select.as_ref(),
                        hl_expr.as_ref(),
                        hl_marks.as_ref(),
                        hl_font.clone(),
                        dark,
                    );
                    ui.fonts_mut(|f| f.layout_job(job))
                };

                let output = match input.access {
                    Access::Editable => egui::TextEdit::multiline(input.text)
                        .font(font.clone())
                        .margin(egui::Margin::ZERO)
                        .frame(egui::Frame::NONE)
                        .desired_width(f32::INFINITY)
                        .lock_focus(true)
                        .id(edit_id)
                        .layouter(&mut layouter)
                        .show(ui),
                    Access::ReadOnly => {
                        // Full-contrast immutable text buffer so selection and copy stay live.
                        let mut view: &str = input.text.as_str();
                        egui::TextEdit::multiline(&mut view)
                            .font(font.clone())
                            .margin(egui::Margin::ZERO)
                            .frame(egui::Frame::NONE)
                            .desired_width(f32::INFINITY)
                            .lock_focus(true)
                            .id(edit_id)
                            .layouter(&mut layouter)
                            .show(ui)
                    }
                };

                if state.force_focus {
                    state.force_focus = false;
                    output.response.request_focus();
                }

                if let Some(target_byte) = state.pending_cursor_byte.take() {
                    let target_char = byte_to_char(input.text, target_byte);
                    let mut te_state = output.state.clone();
                    te_state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::one(
                            egui::text::CCursor::new(target_char),
                        )));
                    te_state.store(ui.ctx(), edit_id);
                    state.cursor_char = target_char;
                    state.cursor_byte = char_to_byte(input.text, target_char);
                } else if pointer_in_popup {
                    // Keep the caret where completion started so a click on the
                    // floating popup does not jump the caret underneath it.
                    let mut te_state = output.state.clone();
                    te_state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::one(
                            egui::text::CCursor::new(state.cursor_char),
                        )));
                    te_state.store(ui.ctx(), edit_id);
                } else if let Some(range) = output.cursor_range {
                    let c = range.primary.index.0;
                    state.cursor_char = c;
                    state.cursor_byte = char_to_byte(input.text, c);
                }

                if let Some(range) = output.cursor_range {
                    let pos = output
                        .galley
                        .pos_from_cursor(range.primary)
                        .translate(output.galley_pos.to_vec2());
                    state.last_cursor_rect = Some(pos);
                }

                outcome.changed |= input.access == Access::Editable && output.response.changed();
                outcome.focused =
                    output.response.has_focus() || ui.ctx().memory(|m| m.has_focus(edit_id));
            });
        });
    let _ = scroll_out;

    outcome.cursor_byte = state.cursor_byte;
    let text_changed_from_prev = *input.text != state.last_text;
    if outcome.changed || text_changed_from_prev {
        state.completion_suppressed_cursor = None;
        state.last_text = input.text.clone();
        if outcome.completion_accepted.is_none() {
            state.pending_auto_open = true;
        }
    } else if state.cursor_byte != prev_cursor_byte {
        outcome.cursor_changed = true;
        state.pending_auto_open = false;
        state.pending_manual_open = false;
        if state.completion_suppressed_cursor != Some(state.cursor_byte) {
            state.completion_suppressed_cursor = None;
        }
    }
    if manual_open {
        state.pending_manual_open = true;
    }
    if outcome.completion_accepted.is_some() {
        state.pending_auto_open = false;
        state.pending_manual_open = false;
    }

    // Refresh scoped SQL completions when available and editable.
    state.completion_item_rects.clear();
    let prev_popup_rect = state.last_popup_rect.take();
    if input.access == Access::Editable
        && input.completions_available
        && (outcome.focused || pointer_in_popup)
        && outcome.completion_accepted.is_none()
    {
        if let (Some(analysis), Some(schema)) = (input.analysis, input.schema) {
            let analysis_matches_cursor =
                clamp_char_boundary(input.text, analysis.prefix_span.end) == state.cursor_byte;
            let auto = should_auto_open(input.text, state.cursor_byte, &analysis.prefix_span);
            let suppressed = state.completion_suppressed_cursor == Some(state.cursor_byte);
            if analysis_matches_cursor {
                let effective_manual = manual_open || state.pending_manual_open;
                let want_open = effective_manual
                    || (auto
                        && !suppressed
                        && (outcome.changed || state.completion_open || state.pending_auto_open));
                state.pending_auto_open = false;
                state.pending_manual_open = false;
                if want_open {
                    state.completions = completions_for_state(analysis, input.text, schema);
                    state.active_prefix_span = analysis.prefix_span.clone();
                    state.popup_text = input.text.clone();
                    state.last_prefix_len = analysis
                        .prefix_span
                        .end
                        .saturating_sub(analysis.prefix_span.start);
                    if state.completions.is_empty() {
                        state.completion_open = false;
                        state.completion_selected = 0;
                    } else {
                        state.completion_open = true;
                        let visible = state.completions.len().min(MAX_VISIBLE_COMPLETIONS);
                        state.completion_selected = state.completion_selected.min(visible - 1);
                    }
                } else if !auto && !effective_manual && !pointer_in_popup {
                    state.completion_open = false;
                }
            } else if !pointer_in_popup {
                // Keep pending open flags until matching worker analysis arrives.
                state.completion_open = false;
            }
        } else if !pointer_in_popup {
            // Keep pending open flags until matching worker analysis arrives.
            state.completion_open = false;
        }
    } else if !outcome.focused && !pointer_in_popup {
        state.completion_open = false;
        state.pending_auto_open = false;
        state.pending_manual_open = false;
    } else if input.access != Access::Editable || !input.completions_available {
        state.pending_auto_open = false;
        state.pending_manual_open = false;
    }

    if state.completion_open && !state.completions.is_empty() {
        let completion_qualifier_table = input.analysis.and_then(|a| match &a.completion_scope {
            brightfield_engine::CompletionScope::QualifiedColumn { qualifier } => Some(
                a.aliases
                    .get(&qualifier.to_ascii_lowercase())
                    .map_or(qualifier.as_str(), String::as_str),
            ),
            _ => None,
        });
        state.last_popup_rect = prev_popup_rect;
        if let Some(accepted) = draw_completions_popup(
            ui,
            editor_rect,
            edit_id,
            state,
            input.text,
            input.column_marks,
            completion_qualifier_table,
            input.mode,
        ) {
            outcome.changed = true;
            outcome.completion_accepted = Some(accepted);
            outcome.cursor_byte = state.cursor_byte;
            outcome.focused = true;
            state.force_focus = true;
            ui.ctx().memory_mut(|m| m.request_focus(edit_id));
        } else if pointer_in_popup {
            ui.ctx().memory_mut(|m| m.request_focus(edit_id));
        }
    }

    let mut chips = foot_rect;
    chips.max.x = (chips.max.x - input.foot_trailing).max(chips.min.x);
    chips.max.x = draw_foot_note(
        ui,
        chips,
        input.text,
        &treat,
        state,
        outcome.focused,
        input.mode,
    );
    outcome.column_marks = draw_referenced_columns(ui, chips, &referenced_marks, input.mode);
    ui.advance_cursor_after_rect(avail);
    outcome
}

/// The height the editor needs to show the whole of `sql` with its foot.
#[must_use]
pub fn step_sql_height(ui: &egui::Ui, sql: &str) -> f32 {
    let rows = sql.trim_end().split('\n').count().max(1) as f32;
    let row = ui.text_style_height(&egui::TextStyle::Monospace);
    2.0f32.mul_add(spacing::SPACE_3, rows * row) + control::binding(spacing::ROW_DENSE).row
}

/// Paint the columns the SQL names as column mark chips, along the foot of the
/// editor.
fn draw_referenced_columns(
    ui: &egui::Ui,
    rect: egui::Rect,
    marks: &[ColumnMark],
    mode: Mode,
) -> Vec<ColumnMarkDrawn> {
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let b = control::binding(spacing::ROW_DENSE);
    let font = egui::FontId::proportional(typography::UI_SIZE - 1.0);
    let paint_params = MarkPaint::new(font.clone(), control::ICON_XS, MarkShape::Chip, mode);
    let min_chip = ColumnMark::min_chip_width(&painter, &font, control::ICON_XS);
    let right = rect.right() - b.pad_x;
    let mut x = rect.left() + b.pad_x;
    let mut drawn = Vec::with_capacity(marks.len());
    for (idx, mark) in marks.iter().enumerate() {
        if idx > 0 {
            x += spacing::SPACE_1;
        }
        let room = (right - x).max(0.0);
        if room < min_chip {
            break;
        }
        let slot = egui::Rect::from_min_max(
            egui::pos2(x, rect.top() + 2.0),
            egui::pos2(right, rect.bottom() - 2.0),
        );
        let chip = mark.paint(&painter, slot, &paint_params);
        x = chip.rect.right();
        drawn.push(chip);
    }
    drawn
}

/// Paint one completion row in `row_rect`: its kind, its name and its detail,
/// over the selected row's ground when it is `selected`.
pub(crate) fn paint_completion_row(
    painter: &egui::Painter,
    row_rect: egui::Rect,
    item: &SqlCompletionItem,
    selected: bool,
    column_marks: Option<&ColumnMarkIndex>,
    qualifier_table: Option<&str>,
    mode: Mode,
) {
    let sem = semantic(mode.is_dark());
    let ui_font = egui::FontId::proportional(typography::UI_SIZE);
    let mono_font = egui::FontId::monospace(typography::UI_SIZE - 1.0);
    if selected {
        painter.rect_filled(
            row_rect,
            radius::CONTROL,
            to_color32(sem.rows.selected_background),
        );
    }
    let kind_rect = painter.text(
        egui::pos2(row_rect.left() + spacing::SPACE_2, row_rect.center().y),
        egui::Align2::LEFT_CENTER,
        completion_kind_tag(item.kind),
        mono_font.clone(),
        to_color32(sem.text.muted),
    );
    let detail_left = if let Some(detail) = &item.detail {
        let d = painter.text(
            egui::pos2(row_rect.right() - spacing::SPACE_2, row_rect.center().y),
            egui::Align2::RIGHT_CENTER,
            detail,
            mono_font.clone(),
            to_color32(sem.text.muted),
        );
        d.left() - spacing::SPACE_2
    } else {
        row_rect.right() - spacing::SPACE_2
    };
    let label_left = kind_rect.right() + spacing::SPACE_2;
    let label_room = egui::Rect::from_min_max(
        egui::pos2(label_left, row_rect.top()),
        egui::pos2(detail_left.max(label_left), row_rect.bottom()),
    );
    if item.kind == CompletionKind::Column {
        let resolved = column_marks.and_then(|m| {
            m.resolve_completion(&item.label, qualifier_table, item.detail.as_deref())
        });
        if let Some(mark) = resolved {
            let paint_params = MarkPaint::new(ui_font, control::ICON_XS, MarkShape::Inline, mode);
            let _ = mark.with_label(item.label.clone()).paint(
                &painter.with_clip_rect(label_room),
                label_room,
                &paint_params,
            );
            return;
        }
    }
    painter.with_clip_rect(label_room).text(
        egui::pos2(label_left, row_rect.center().y),
        egui::Align2::LEFT_CENTER,
        &item.label,
        ui_font,
        to_color32(sem.text.primary),
    );
}

/// Draw the scoped SQL completions popup under the caret's line, or over it
/// where there is no room under, without taking keyboard focus from the editor
/// `TextEdit`. It is placed against the window rather than the editor, which is
/// only as tall as a short step's lines, and takes the clicks on it from what
/// it hangs over.
#[allow(clippy::too_many_arguments)]
fn draw_completions_popup(
    ui: &mut egui::Ui,
    editor_rect: egui::Rect,
    edit_id: egui::Id,
    state: &mut StepEditorState,
    text: &mut String,
    column_marks: Option<&ColumnMarkIndex>,
    qualifier_table: Option<&str>,
    mode: Mode,
) -> Option<String> {
    let dark = mode.is_dark();
    let sem = semantic(dark);
    let visible = state.completions.len().min(MAX_VISIBLE_COMPLETIONS);
    let row_h = control::binding(spacing::ROW_DENSE).row;
    let pad = spacing::SPACE_2;
    let popup_h = row_h * (visible as f32) + pad * 2.0;
    let popup_w = (editor_rect.width() - spacing::SPACE_4).clamp(
        POPUP_MIN_WIDTH.min(editor_rect.width()),
        POPUP_MAX_WIDTH.max(POPUP_MIN_WIDTH.min(editor_rect.width())),
    );
    let anchor = state.last_cursor_rect.unwrap_or_else(|| {
        egui::Rect::from_min_size(editor_rect.left_top(), egui::vec2(1.0, row_h))
    });
    let max_x = (editor_rect.right() - popup_w).max(editor_rect.left());
    let x = anchor.left().clamp(editor_rect.left(), max_x);
    let below_y = anchor.bottom() + spacing::SPACE_1;
    let window = ui.ctx().content_rect();
    let y = if below_y + popup_h <= window.bottom() {
        below_y
    } else {
        (anchor.top() - popup_h - spacing::SPACE_1).max(window.top())
    };
    let popup_rect = egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(popup_w, popup_h));
    state.last_popup_rect = Some(popup_rect);

    let pointer = ui.input(|i| i.pointer.hover_pos());
    let clicked_pos = ui.input(|i| {
        i.pointer
            .button_released(egui::PointerButton::Primary)
            .then(|| i.pointer.interact_pos())
            .flatten()
    });
    let mut accepted_idx = None;

    egui::Popup::new(
        edit_id.with("step-sql-completions"),
        ui.ctx().clone(),
        popup_rect.min,
        ui.layer_id(),
    )
    .align_alternatives(&[])
    .gap(0.0)
    .frame(egui::Frame::NONE)
    .width(popup_rect.width())
    .show(|ui| {
        ui.allocate_rect(popup_rect, egui::Sense::hover());
        if let Some(shadow) = Elevation::Overlay.shadow(dark) {
            ui.painter().add(
                egui::epaint::Shadow {
                    offset: [shadow.x.round() as i8, shadow.y.round() as i8],
                    blur: shadow.blur.round() as u8,
                    spread: 0,
                    color: chrome::colour(shadow.colour),
                }
                .as_shape(popup_rect, radius::PANEL),
            );
        }
        ui.painter()
            .rect_filled(popup_rect, radius::PANEL, to_color32(sem.surfaces.overlay));
        ui.painter().rect_stroke(
            popup_rect,
            radius::PANEL,
            egui::Stroke::new(
                meridian_design::elevation::SURFACE_RING,
                to_color32(meridian_design::elevation::overlay(dark).ring),
            ),
            egui::StrokeKind::Inside,
        );

        for idx in 0..visible {
            let item = &state.completions[idx];
            let row_rect = egui::Rect::from_min_size(
                egui::pos2(
                    popup_rect.left() + pad,
                    popup_rect.top() + pad + idx as f32 * row_h,
                ),
                egui::vec2(popup_rect.width() - pad * 2.0, row_h),
            );
            state.completion_item_rects.push(row_rect);
            let row_resp = ui.interact(
                row_rect,
                edit_id.with(("step-sql-cmp-row", idx)),
                egui::Sense::CLICK,
            );
            if row_resp.hovered() || pointer.is_some_and(|p| row_rect.contains(p)) {
                state.completion_selected = idx;
            }
            paint_completion_row(
                ui.painter(),
                row_rect,
                item,
                idx == state.completion_selected,
                column_marks,
                qualifier_table,
                mode,
            );
            if row_resp.clicked() || clicked_pos.is_some_and(|p| row_rect.contains(p)) {
                accepted_idx = Some(idx);
            }
        }
    });

    if let Some(idx) = accepted_idx {
        return accept_completion(state, text, idx);
    }
    if clicked_pos.is_some_and(|p| !popup_rect.contains(p)) {
        state.completion_open = false;
    }
    None
}

/// The quiet words at the trailing end of the editor's foot: that the SQL is
/// read-only, or where the cursor is while the editor has the keys. Answers
/// where they begin.
fn draw_foot_note(
    ui: &egui::Ui,
    rect: egui::Rect,
    text: &str,
    treat: &crate::editor::SurfaceTreatment,
    state: &StepEditorState,
    focused: bool,
    mode: Mode,
) -> f32 {
    let sem = semantic(mode.is_dark());
    let right = rect.right() - control::binding(spacing::ROW_DENSE).pad_x;
    let note = match treat.badge {
        Some(badge) => badge.to_owned(),
        None if focused => {
            let (line, col) = line_col_from_byte(text, state.cursor_byte);
            format!("Ln {line}, Col {col}")
        }
        None => return rect.right(),
    };
    let drawn = ui.painter().text(
        egui::pos2(right, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        note,
        egui::FontId::proportional(typography::UI_SIZE),
        to_color32(sem.text.muted),
    );
    drawn.left() - spacing::CONTROL_GAP
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_engine::analyse_cursor;
    use duckdb::Connection;

    fn test_schema() -> WarmSchema {
        WarmSchema {
            tables: vec![
                (
                    "prices".to_owned(),
                    vec![
                        ("price".to_owned(), "BIGINT".to_owned()),
                        ("beds".to_owned(), "INTEGER".to_owned()),
                    ],
                ),
                (
                    "regions".to_owned(),
                    vec![("region_name".to_owned(), "VARCHAR".to_owned())],
                ),
            ],
            functions: vec!["coalesce".to_owned(), "count".to_owned()],
        }
    }

    #[test]
    fn sql_layout_job_applies_token_inks_and_active_clause_wash() {
        let sql = "SELECT price FROM prices -- note\nWHERE price > 10";
        let tokens = lex_sql(sql);
        let select_span = 0..24;
        let expr_span = 7..12;
        let font = egui::FontId::monospace(12.0);
        let job = sql_layout_job(
            sql,
            &tokens,
            Some(&select_span),
            Some(&expr_span),
            font,
            false,
        );
        assert_eq!(job.text, sql);
        assert!(
            job.sections.len() >= 5,
            "expected distinct syntax-highlighted sections, got {}",
            job.sections.len()
        );
        let select_sec = job
            .sections
            .iter()
            .find(|s| s.byte_range.start == egui::text::ByteIndex(0))
            .expect("SELECT section");
        let comment_start = sql.find("--").unwrap();
        let comment_sec = job
            .sections
            .iter()
            .find(|s| s.byte_range.start == egui::text::ByteIndex(comment_start))
            .expect("comment section");
        assert_ne!(
            select_sec.format.color, comment_sec.format.color,
            "keywords and comments must use distinct semantic inks"
        );
        assert_ne!(
            select_sec.format.background,
            egui::Color32::TRANSPARENT,
            "active_select_span must paint a focus wash"
        );
        let expr_sec = job
            .sections
            .iter()
            .find(|s| s.byte_range.start == egui::text::ByteIndex(7))
            .expect("expr section");
        assert_ne!(
            expr_sec.format.background, select_sec.format.background,
            "active_expr_span must stand out from the active_select_span wash"
        );
    }

    #[test]
    fn completions_include_ctes_in_table_ref_and_resolve_aliases() {
        let conn = Connection::open_in_memory().expect("duckdb");
        let schema = test_schema();

        let cte_sql = "WITH high AS (SELECT price FROM prices) SELECT * FROM h";
        let analysis = analyse_cursor(&conn, cte_sql, cte_sql.len());
        let items = completions_for_state(&analysis, cte_sql, &schema);
        assert!(
            items.iter().any(|i| i.label == "high"),
            "TableRef completions must include visible CTEs: {items:?}"
        );

        let alias_sql = "SELECT p.pr FROM prices AS p";
        let cursor = alias_sql.find("p.pr").unwrap() + 4;
        let analysis = analyse_cursor(&conn, alias_sql, cursor);
        let items = completions_for_state(&analysis, alias_sql, &schema);
        assert!(
            items
                .iter()
                .any(|i| i.label == "price" && i.detail.as_deref() == Some("BIGINT")),
            "QualifiedColumn completions must resolve table alias to columns and types: {items:?}"
        );
    }

    #[test]
    fn read_only_treatment_renders_selectable_surface_and_ignores_edits() {
        let ctx = egui::Context::default();
        crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);
        let mut state = StepEditorState::default();
        let mut sql = "SELECT price FROM prices;".to_owned();
        let tokens = lex_sql(&sql);
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            let out = draw_step_sql_editor(
                ui,
                &mut state,
                StepEditorInput {
                    id_salt: "ro-test",
                    text: &mut sql,
                    access: Access::ReadOnly,
                    foot_trailing: 0.0,
                    mode: Mode::Light,
                    tokens: &tokens,
                    active_select_span: None,
                    active_expr_span: None,
                    schema: None,
                    analysis: None,
                    completions_available: false,
                    column_marks: None,
                },
            );
            assert!(!out.changed);
        });
        assert_eq!(treatment(Access::ReadOnly, false).badge, Some("read-only"));
        let raw = egui::RawInput {
            events: vec![egui::Event::Text("DROP TABLE prices".to_owned())],
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| {
            let out = draw_step_sql_editor(
                ui,
                &mut state,
                StepEditorInput {
                    id_salt: "ro-test",
                    text: &mut sql,
                    access: Access::ReadOnly,
                    foot_trailing: 0.0,
                    mode: Mode::Light,
                    tokens: &tokens,
                    active_select_span: None,
                    active_expr_span: None,
                    schema: None,
                    analysis: None,
                    completions_available: false,
                    column_marks: None,
                },
            );
            assert!(!out.changed);
        });
        assert_eq!(sql, "SELECT price FROM prices;");
    }

    #[test]
    fn completions_popup_handles_keyboard_navigation_accept_and_esc() {
        let ctx = egui::Context::default();
        crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);
        let conn = Connection::open_in_memory().expect("duckdb");
        let schema = test_schema();
        let mut sql = "SELECT p FROM prices".to_owned();
        let tokens = lex_sql(&sql);
        let analysis = analyse_cursor(&conn, &sql, 8);
        let mut state = StepEditorState {
            completion_open: true,
            completion_selected: 0,
            completions: completions_for_state(&analysis, &sql, &schema),
            cursor_byte: 8,
            cursor_char: 8,
            pending_cursor_byte: Some(8),
            force_focus: true,
            active_prefix_span: analysis.prefix_span.clone(),
            popup_text: sql.clone(),
            last_text: sql.clone(),
            ..Default::default()
        };
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 400.0));
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                draw_step_sql_editor(
                    ui,
                    &mut state,
                    StepEditorInput {
                        id_salt: "cmp-test",
                        text: &mut sql,
                        access: Access::Editable,
                        foot_trailing: 0.0,
                        mode: Mode::Light,
                        tokens: &tokens,
                        active_select_span: None,
                        active_expr_span: None,
                        schema: Some(&schema),
                        analysis: Some(&analysis),
                        completions_available: true,
                        column_marks: None,
                    },
                );
            },
        );
        assert!(state.completion_open);
        assert!(state.completions.len() >= 2);
        let raw_down = egui::RawInput {
            screen_rect: Some(screen),
            events: vec![egui::Event::Key {
                key: egui::Key::ArrowDown,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let _ = ctx.run_ui(raw_down, |ui| {
            draw_step_sql_editor(
                ui,
                &mut state,
                StepEditorInput {
                    id_salt: "cmp-test",
                    text: &mut sql,
                    access: Access::Editable,
                    foot_trailing: 0.0,
                    mode: Mode::Light,
                    tokens: &tokens,
                    active_select_span: None,
                    active_expr_span: None,
                    schema: Some(&schema),
                    analysis: Some(&analysis),
                    completions_available: true,
                    column_marks: None,
                },
            );
        });
        assert_eq!(state.completion_selected, 1);
        assert!(
            state.completion_open,
            "popup closed on ArrowDown: cursor_byte={} prefix_span={:?}",
            state.cursor_byte, state.active_prefix_span,
        );
        let picked = state.completions[1].label.clone();
        let raw_tab = egui::RawInput {
            screen_rect: Some(screen),
            events: vec![egui::Event::Key {
                key: egui::Key::Tab,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut accepted = None;
        let _ = ctx.run_ui(raw_tab, |ui| {
            let out = draw_step_sql_editor(
                ui,
                &mut state,
                StepEditorInput {
                    id_salt: "cmp-test",
                    text: &mut sql,
                    access: Access::Editable,
                    foot_trailing: 0.0,
                    mode: Mode::Light,
                    tokens: &tokens,
                    active_select_span: None,
                    active_expr_span: None,
                    schema: Some(&schema),
                    analysis: Some(&analysis),
                    completions_available: true,
                    column_marks: None,
                },
            );
            accepted = out.completion_accepted;
        });
        assert_eq!(
            accepted.as_deref(),
            Some(picked.as_str()),
            "cursor_byte={} prefix_span={:?} open={} popup_text={:?} sql={:?}",
            state.cursor_byte,
            state.active_prefix_span,
            state.completion_open,
            state.popup_text,
            sql,
        );
        assert!(!state.completion_open);
        assert!(sql.contains(&picked));
    }

    #[test]
    fn cmd_enter_in_editor_requests_run_without_inserting_newline() {
        let ctx = egui::Context::default();
        crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);
        let mut sql = "SELECT 1".to_owned();
        let tokens = lex_sql(&sql);
        let mut state = StepEditorState {
            force_focus: true,
            ..Default::default()
        };
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 400.0));
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                draw_step_sql_editor(
                    ui,
                    &mut state,
                    StepEditorInput {
                        id_salt: "run-test",
                        text: &mut sql,
                        access: Access::Editable,
                        foot_trailing: 0.0,
                        mode: Mode::Light,
                        tokens: &tokens,
                        active_select_span: None,
                        active_expr_span: None,
                        schema: None,
                        analysis: None,
                        completions_available: false,
                        column_marks: None,
                    },
                );
            },
        );
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            events: vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }],
            ..Default::default()
        };
        let mut run_req = false;
        let _ = ctx.run_ui(raw, |ui| {
            let out = draw_step_sql_editor(
                ui,
                &mut state,
                StepEditorInput {
                    id_salt: "run-test",
                    text: &mut sql,
                    access: Access::Editable,
                    foot_trailing: 0.0,
                    mode: Mode::Light,
                    tokens: &tokens,
                    active_select_span: None,
                    active_expr_span: None,
                    schema: None,
                    analysis: None,
                    completions_available: false,
                    column_marks: None,
                },
            );
            run_req = out.run_requested;
        });
        assert!(run_req, "Cmd+Enter must emit run_requested");
        assert!(!sql.contains('\n'), "Cmd+Enter must not insert a newline");
    }

    #[test]
    fn stale_analysis_cannot_corrupt_text_on_completion_accept() {
        let mut sql = "SELECT price + 1 FROM prices".to_owned();
        let mut state = StepEditorState {
            completion_open: true,
            completion_selected: 0,
            completions: vec![SqlCompletionItem {
                label: "price".to_owned(),
                kind: CompletionKind::Column,
                detail: Some("BIGINT".to_owned()),
            }],
            cursor_byte: 8,
            active_prefix_span: 7..8,
            popup_text: "SELECT p FROM prices".to_owned(),
            last_text: sql.clone(),
            ..Default::default()
        };
        assert_eq!(accept_completion(&mut state, &mut sql, 0), None);
        assert_eq!(sql, "SELECT price + 1 FROM prices");
        assert!(!state.completion_open);

        // Even with empty popup_text, mismatched prefix_span.end must refuse.
        state.completion_open = true;
        state.popup_text.clear();
        state.cursor_byte = 12;
        state.active_prefix_span = 7..8;
        assert_eq!(accept_completion(&mut state, &mut sql, 0), None);
        assert_eq!(sql, "SELECT price + 1 FROM prices");
    }

    /// A short step's SQL stands on a sheet as tall as its lines, so the popup
    /// hangs over what is under the sheet, off the line being typed, and a
    /// click on one of its rows there is the popup's alone.
    #[test]
    fn a_short_steps_popup_leaves_the_typed_line_clear_and_keeps_its_clicks() {
        let ctx = egui::Context::default();
        crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);
        let conn = Connection::open_in_memory().expect("duckdb");
        let mut schema = test_schema();
        for n in 0..MAX_VISIBLE_COMPLETIONS {
            schema.tables[0]
                .1
                .push((format!("price_{n}"), "BIGINT".to_owned()));
        }
        let mut sql = "SELECT p\nFROM prices".to_owned();
        let tokens = lex_sql(&sql);
        let analysis = analyse_cursor(&conn, &sql, 8);
        let mut state = StepEditorState {
            completion_open: true,
            completions: completions_for_state(&analysis, &sql, &schema),
            cursor_byte: 8,
            cursor_char: 8,
            pending_cursor_byte: Some(8),
            force_focus: true,
            active_prefix_span: analysis.prefix_span.clone(),
            popup_text: sql.clone(),
            last_text: sql.clone(),
            ..Default::default()
        };
        assert!(state.completions.len() >= MAX_VISIBLE_COMPLETIONS);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(960.0, 640.0));
        let sheet = egui::Rect::from_min_size(egui::pos2(0.0, 80.0), egui::vec2(600.0, 90.0));
        let under = egui::Rect::from_min_max(sheet.left_bottom(), egui::pos2(600.0, 640.0));
        let (mut accepted, mut under_clicked) = (None, false);
        let mut frame = |state: &mut StepEditorState, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |ui| {
                let mut top = ui.new_child(egui::UiBuilder::new().max_rect(sheet));
                let out = draw_step_sql_editor(
                    &mut top,
                    state,
                    StepEditorInput {
                        id_salt: "short-step-test",
                        text: &mut sql,
                        access: Access::Editable,
                        foot_trailing: 0.0,
                        mode: Mode::Light,
                        tokens: &tokens,
                        active_select_span: None,
                        active_expr_span: None,
                        schema: Some(&schema),
                        analysis: Some(&analysis),
                        completions_available: true,
                        column_marks: None,
                    },
                );
                if out.completion_accepted.is_some() {
                    accepted = out.completion_accepted;
                }
                let grid = ui.interact(under, ui.id().with("under"), egui::Sense::click());
                under_clicked |= grid.clicked() || grid.is_pointer_button_down_on();
            });
        };
        for _ in 0..3 {
            frame(&mut state, Vec::new());
        }
        let popup = state.last_popup_rect.expect("the popup is open");
        let caret = state.last_cursor_rect.expect("the caret is drawn");
        assert!(!popup.intersects(caret), "{popup:?} covers {caret:?}");
        assert!(screen.contains_rect(popup), "{popup:?}");
        let last = MAX_VISIBLE_COMPLETIONS - 1;
        let at = state.completion_item_rects[last].center();
        assert!(under.contains(at), "the last row hangs over what is below");
        let picked = state.completions[last].label.clone();
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut state, vec![egui::Event::PointerMoved(at)]);
        frame(&mut state, vec![button(true)]);
        frame(&mut state, vec![button(false)]);
        assert_eq!(accepted.as_deref(), Some(picked.as_str()));
        assert!(!under_clicked, "the click reached what is under the popup");
    }

    #[test]
    fn mouse_click_on_completion_row_accepts_and_keeps_focus() {
        let ctx = egui::Context::default();
        crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);
        let conn = Connection::open_in_memory().expect("duckdb");
        let schema = test_schema();
        let mut sql = "SELECT p FROM prices".to_owned();
        let tokens = lex_sql(&sql);
        let analysis = analyse_cursor(&conn, &sql, 8);
        let mut state = StepEditorState {
            completion_open: true,
            completion_selected: 0,
            completions: completions_for_state(&analysis, &sql, &schema),
            cursor_byte: 8,
            cursor_char: 8,
            pending_cursor_byte: Some(8),
            force_focus: true,
            active_prefix_span: analysis.prefix_span.clone(),
            popup_text: sql.clone(),
            last_text: sql.clone(),
            ..Default::default()
        };
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 400.0));
        // Frame 1 focuses editor and paints popup rows.
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                draw_step_sql_editor(
                    ui,
                    &mut state,
                    StepEditorInput {
                        id_salt: "click-cmp-test",
                        text: &mut sql,
                        access: Access::Editable,
                        foot_trailing: 0.0,
                        mode: Mode::Light,
                        tokens: &tokens,
                        active_select_span: None,
                        active_expr_span: None,
                        schema: Some(&schema),
                        analysis: Some(&analysis),
                        completions_available: true,
                        column_marks: None,
                    },
                );
            },
        );
        assert!(state.completion_open);
        assert!(state.completion_item_rects.len() >= 2);
        let target = state.completion_item_rects[1].center();
        let picked = state.completions[1].label.clone();

        // Move, press, release on row 1.
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events: vec![egui::Event::PointerMoved(target)],
                ..Default::default()
            },
            |ui| {
                draw_step_sql_editor(
                    ui,
                    &mut state,
                    StepEditorInput {
                        id_salt: "click-cmp-test",
                        text: &mut sql,
                        access: Access::Editable,
                        foot_trailing: 0.0,
                        mode: Mode::Light,
                        tokens: &tokens,
                        active_select_span: None,
                        active_expr_span: None,
                        schema: Some(&schema),
                        analysis: Some(&analysis),
                        completions_available: true,
                        column_marks: None,
                    },
                );
            },
        );
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events: vec![egui::Event::PointerButton {
                    pos: target,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                draw_step_sql_editor(
                    ui,
                    &mut state,
                    StepEditorInput {
                        id_salt: "click-cmp-test",
                        text: &mut sql,
                        access: Access::Editable,
                        foot_trailing: 0.0,
                        mode: Mode::Light,
                        tokens: &tokens,
                        active_select_span: None,
                        active_expr_span: None,
                        schema: Some(&schema),
                        analysis: Some(&analysis),
                        completions_available: true,
                        column_marks: None,
                    },
                );
            },
        );
        assert!(
            state.completion_open,
            "popup must stay open across primary press before release"
        );
        let mut accepted = None;
        let mut focused_after = false;
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events: vec![egui::Event::PointerButton {
                    pos: target,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                let out = draw_step_sql_editor(
                    ui,
                    &mut state,
                    StepEditorInput {
                        id_salt: "click-cmp-test",
                        text: &mut sql,
                        access: Access::Editable,
                        foot_trailing: 0.0,
                        mode: Mode::Light,
                        tokens: &tokens,
                        active_select_span: None,
                        active_expr_span: None,
                        schema: Some(&schema),
                        analysis: Some(&analysis),
                        completions_available: true,
                        column_marks: None,
                    },
                );
                accepted = out.completion_accepted;
                focused_after = out.focused;
            },
        );
        assert_eq!(
            accepted.as_deref(),
            Some(picked.as_str()),
            "cursor_byte={} prefix_span={:?} open={} popup_text={:?} sql={:?}",
            state.cursor_byte,
            state.active_prefix_span,
            state.completion_open,
            state.popup_text,
            sql,
        );
        assert!(!state.completion_open);
        assert!(focused_after, "editor must regain focus after clicking row");
        assert!(sql.contains(&picked));
    }

    #[test]
    fn typing_with_none_analysis_opens_popup_when_fresh_analysis_arrives() {
        let ctx = egui::Context::default();
        crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);
        let conn = Connection::open_in_memory().expect("duckdb");
        let schema = test_schema();
        let mut sql = "SELECT  FROM prices".to_owned();
        let mut tokens = lex_sql(&sql);
        let mut state = StepEditorState {
            cursor_byte: 7,
            cursor_char: 7,
            pending_cursor_byte: Some(7),
            force_focus: true,
            last_text: sql.clone(),
            ..Default::default()
        };
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 400.0));

        // Frame 0 focuses the editor at byte 7.
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                draw_step_sql_editor(
                    ui,
                    &mut state,
                    StepEditorInput {
                        id_salt: "pending-open-test",
                        text: &mut sql,
                        access: Access::Editable,
                        foot_trailing: 0.0,
                        mode: Mode::Light,
                        tokens: &tokens,
                        active_select_span: None,
                        active_expr_span: None,
                        schema: Some(&schema),
                        analysis: None,
                        completions_available: true,
                        column_marks: None,
                    },
                );
            },
        );

        // Frame 1 types 'p' while analysis is None (stale analysis gated out).
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events: vec![egui::Event::Text("p".to_owned())],
                ..Default::default()
            },
            |ui| {
                let out = draw_step_sql_editor(
                    ui,
                    &mut state,
                    StepEditorInput {
                        id_salt: "pending-open-test",
                        text: &mut sql,
                        access: Access::Editable,
                        foot_trailing: 0.0,
                        mode: Mode::Light,
                        tokens: &tokens,
                        active_select_span: None,
                        active_expr_span: None,
                        schema: Some(&schema),
                        analysis: None,
                        completions_available: true,
                        column_marks: None,
                    },
                );
                assert!(out.changed, "typing 'p' must change editor text");
            },
        );
        assert_eq!(sql, "SELECT p FROM prices");
        assert!(
            !state.completion_open,
            "popup must remain closed while analysis is None"
        );
        assert!(
            state.pending_auto_open,
            "typing before analysis arrives must arm pending_auto_open"
        );

        // Frame 2 delivers matching analysis with outcome.changed == false.
        tokens = lex_sql(&sql);
        let analysis = analyse_cursor(&conn, &sql, state.cursor_byte);
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                let out = draw_step_sql_editor(
                    ui,
                    &mut state,
                    StepEditorInput {
                        id_salt: "pending-open-test",
                        text: &mut sql,
                        access: Access::Editable,
                        foot_trailing: 0.0,
                        mode: Mode::Light,
                        tokens: &tokens,
                        active_select_span: None,
                        active_expr_span: None,
                        schema: Some(&schema),
                        analysis: Some(&analysis),
                        completions_available: true,
                        column_marks: None,
                    },
                );
                assert!(!out.changed);
            },
        );
        assert!(
            state.completion_open,
            "popup must auto-open when fresh matching analysis arrives"
        );
        assert!(!state.pending_auto_open);
        assert!(!state.completions.is_empty());
    }

    #[test]
    fn sql_layout_job_and_editor_paint_shared_column_marks() {
        use meridian_design::semantic::ColumnKind;

        let mut marks = ColumnMarkIndex::new();
        marks.insert(ColumnMark::from_storage("price", "DOUBLE"));
        marks.insert(ColumnMark::from_storage("city", "VARCHAR"));
        let sql = "SELECT price, city FROM sales WHERE price > 10";
        let tokens = lex_sql(sql);
        let job = sql_layout_job_with_marks(
            sql,
            &tokens,
            None,
            None,
            Some(&marks),
            egui::FontId::monospace(12.0),
            false,
        );
        let price_inks = marks.get("price").expect("price").inks(Mode::Light);
        let city_inks = marks.get("city").expect("city").inks(Mode::Light);
        let section_for = |word: &str| {
            job.sections
                .iter()
                .find(|s| &job.text[s.byte_range.start.0..s.byte_range.end.0] == word)
                .unwrap_or_else(|| panic!("missing section for {word:?}"))
        };
        let price_sec = section_for("price");
        assert_eq!(price_sec.format.color, chrome::colour(price_inks.text));
        assert_eq!(
            price_sec.format.underline,
            egui::Stroke::new(1.0, chrome::colour(price_inks.bar))
        );
        let city_sec = section_for("city");
        assert_eq!(city_sec.format.color, chrome::colour(city_inks.text));
        assert_eq!(
            city_sec.format.underline,
            egui::Stroke::new(1.0, chrome::colour(city_inks.bar))
        );
        // Keywords keep no column underline.
        assert_eq!(section_for("SELECT").format.underline, egui::Stroke::NONE);

        let ctx = egui::Context::default();
        crate::apply_theme_without_unaligned_marker(&ctx, Mode::Light);
        let mut state = StepEditorState::default();
        let mut buf = sql.to_owned();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 220.0));
        let mut drawn_marks = Vec::new();
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                let out = draw_step_sql_editor(
                    ui,
                    &mut state,
                    StepEditorInput {
                        id_salt: "col-marks-test",
                        text: &mut buf,
                        access: Access::Editable,
                        foot_trailing: 0.0,
                        mode: Mode::Light,
                        tokens: &tokens,
                        active_select_span: None,
                        active_expr_span: None,
                        schema: None,
                        analysis: None,
                        completions_available: false,
                        column_marks: Some(&marks),
                    },
                );
                drawn_marks = out.column_marks;
            },
        );
        let names: Vec<&str> = drawn_marks.iter().map(|m| m.column.as_str()).collect();
        assert_eq!(names, vec!["price", "city"]);
        assert_eq!(drawn_marks[0].kind, Some(ColumnKind::Number));
        assert_eq!(drawn_marks[1].kind, Some(ColumnKind::Words));
    }
}
