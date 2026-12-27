//! **The statement form**: the card the chart palette becomes when the text on
//! its query line reads as SQL ([`crate::overlays::is_statement`]).
//!
//! The palette is a modal layer over a scrim, and a statement is typed to be
//! read against the rows the grid shows, so the form is drawn by brightfield
//! in an area of its own with no scrim: the page stays as bright as it was and
//! the grid around the card stays readable while its rows follow the text.
//! The form stands where the palette stood, as wide as it and with its top
//! where the palette's was, so the card does not move as the text on its
//! query line becomes a statement. It holds the statement in a monospace field that grows a line at a time,
//! the one row under it saying what keeping the statement would make, and the
//! hints for its two keys.

use egui::{Key, Modifiers, RichText};
use meridian_design::{control, semantic, spacing, typography};
use meridian_egui::{key_chip, overlay_frame, Anchor, MeridianUi as _, ModalChrome, Popover};

use crate::column_mark::{ColumnMark, ColumnMarkDrawn, ColumnMarkIndex, MarkPaint, MarkShape};
use crate::design::Mode;
use crate::step_editor::{
    paint_completion_row, sql_layout_job_with_marks, MAX_VISIBLE_COMPLETIONS, POPUP_MAX_WIDTH,
};
use crate::typed_sql::{CaretFocus, NamesOffered, TypedReads};

/// What the card asks of the statement's reader as it draws: the names that
/// fit at the caret, and what to mark there.
pub trait StatementHelp {
    /// The names that fit at byte `caret` of `text`, and whether they were
    /// asked for with Ctrl+Space.
    fn names_at(&mut self, text: &str, caret: usize, asked: bool) -> Option<NamesOffered>;
    /// The query and the expression or name to mark at byte `caret` of
    /// `text`.
    fn focus_at(&mut self, text: &str, caret: usize) -> Option<CaretFocus>;
}

impl StatementHelp for Option<TypedReads> {
    fn names_at(&mut self, text: &str, caret: usize, asked: bool) -> Option<NamesOffered> {
        self.as_mut()?.names_at(text, caret, asked)
    }

    fn focus_at(&mut self, text: &str, caret: usize) -> Option<CaretFocus> {
        self.as_mut()?.focus_at(text, caret)
    }
}

impl StatementHelp for Option<Box<TypedReads>> {
    fn names_at(&mut self, text: &str, caret: usize, asked: bool) -> Option<NamesOffered> {
        self.as_deref_mut()?.names_at(text, caret, asked)
    }

    fn focus_at(&mut self, text: &str, caret: usize) -> Option<CaretFocus> {
        self.as_deref_mut()?.focus_at(text, caret)
    }
}

/// The area the card is drawn in, which is also how the frame names it.
pub const STATEMENT_CARD_ID: &str = "bf-overlay-statement";

/// What the row under the statement says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypedSaid {
    /// Keeping the statement would filter the rows of `table`, keeping
    /// `rows` of them when they have been counted.
    Filter {
        /// The table the filter reads.
        table: String,
        /// How many rows the condition keeps, once counted.
        rows: Option<u64>,
        /// Why the grid shows none of those rows, when reading them was
        /// refused.
        refused: Option<String>,
    },
    /// Keeping the statement would make a step of its own.
    SqlStep,
    /// Keeping the statement would take the place of the held step, under
    /// this, its name.
    Replaces(String),
    /// The statement as it stands was refused, for this reason.
    Refused(String),
}

impl TypedSaid {
    /// The row's words.
    #[must_use]
    pub fn line(&self) -> String {
        use brightfield_model::profile_model::thousands;
        match self {
            Self::Filter {
                table,
                rows,
                refused,
            } => {
                let mut line = format!("filter-rows on {table}");
                if let Some(rows) = rows {
                    line.push_str(&format!(" \u{b7} {} rows", thousands(*rows)));
                }
                if let Some(why) = refused {
                    line.push_str(&format!(" \u{b7} not shown in the grid: {why}"));
                }
                line
            }
            Self::SqlStep => "a SQL step".to_string(),
            Self::Replaces(name) => format!("replaces {name}"),
            Self::Refused(reason) => reason.clone(),
        }
    }
}

/// What one frame of the card asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardEvent {
    /// Cmd+Enter: keep the statement.
    Keep,
    /// Esc: close the form and keep nothing.
    Close,
    /// The text stopped being a statement, so it is a search again.
    Searching,
}

/// The statement being typed, and what the card needs to draw it again.
#[derive(Clone, Debug)]
pub struct StatementCard {
    text: String,
    replacing: Option<String>,
    /// Whether the next frame gives the field the keyboard, with the caret at
    /// the end of the text, or the whole text selected when it is `held`.
    focus: bool,
    /// Whether the form opened holding a kept statement, which it opens
    /// selected, so typing replaces it and an arrow key puts the caret at an
    /// end of it.
    held: bool,
    /// The card's height less the field's, as the last frame drew it: what
    /// the field's room is worked out from.
    chrome_height: f32,
    rect: Option<egui::Rect>,
    names: NameList,
    /// What the field marks, and the text it was worked out for: the query
    /// the caret is in washed, and the expression or name under it boxed.
    marked: Option<(String, CaretFocus)>,
    /// Known table columns for kind-coloured SQL tokens, completions, and
    /// referenced-column chips.
    column_marks: ColumnMarkIndex,
    /// Shared column mark chips drawn on the last frame for referenced columns.
    drawn_marks: Vec<ColumnMarkDrawn>,
}

/// The list of names at the caret.
#[derive(Clone, Debug, Default)]
struct NameList {
    /// Whether names are wanted: from an edit or Ctrl+Space until one is
    /// taken, the list is closed or the caret moves.
    wanted: bool,
    /// Whether Ctrl+Space asked for them.
    asked: bool,
    /// What the last frame listed, for the text as it stood at its end.
    listed: Option<NamesOffered>,
    /// The row Enter takes.
    chosen: usize,
    /// The caret's byte in the text and where it was drawn, as last seen.
    caret: Option<(usize, egui::Rect)>,
    /// Each drawn row's rect, in order.
    rows: Vec<egui::Rect>,
}

impl NameList {
    /// How many rows are drawn of those listed.
    fn len(&self) -> usize {
        self.listed
            .as_ref()
            .map_or(0, |l| l.items.len().min(MAX_VISIBLE_COMPLETIONS))
    }

    fn close(&mut self) {
        self.wanted = false;
        self.asked = false;
        self.listed = None;
        self.chosen = 0;
        self.rows.clear();
    }
}

impl StatementCard {
    /// A form holding `text`, the caret at its end, over the step named
    /// `replacing` when the statement is to take that step's place.
    #[must_use]
    pub fn new(text: String, replacing: Option<String>) -> Self {
        Self {
            text,
            replacing,
            focus: true,
            held: false,
            chrome_height: spacing::SPACE_9 * 2.0,
            rect: None,
            names: NameList::default(),
            marked: None,
            column_marks: ColumnMarkIndex::new(),
            drawn_marks: Vec::new(),
        }
    }

    /// Hand the card the table's [`ColumnMarkIndex`] for SQL syntax marking,
    /// completions, and referenced-column chips.
    pub fn set_column_marks(&mut self, marks: ColumnMarkIndex) {
        self.column_marks = marks;
    }

    /// Shared column mark chips drawn on the last frame for columns referenced
    /// in the statement.
    #[must_use]
    pub fn column_marks(&self) -> &[ColumnMarkDrawn] {
        &self.drawn_marks
    }

    /// A form holding the kept statement `statement` of the step `name`, all
    /// of it selected, to take that step's place when kept, or to make the
    /// step after it when what is kept reads that step's table.
    #[must_use]
    pub fn held(statement: String, name: String) -> Self {
        Self {
            held: true,
            ..Self::new(statement, Some(name))
        }
    }

    /// The statement as it stands.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The step the statement is to take the place of, when there is one.
    #[must_use]
    pub fn replacing(&self) -> Option<&str> {
        self.replacing.as_deref()
    }

    /// Where the card was drawn on the last frame, its rule included and its
    /// shadow not.
    #[must_use]
    pub const fn rect(&self) -> Option<egui::Rect> {
        self.rect
    }

    /// The names listed at the caret on the last frame, in order, each with
    /// where its row was drawn: a test hook.
    #[must_use]
    pub fn names_listed(&self) -> Vec<(String, egui::Rect)> {
        let items = self.names.listed.iter().flat_map(|l| &l.items);
        items
            .map(|item| item.label.clone())
            .zip(self.names.rows.iter().copied())
            .collect()
    }

    /// The byte of the text the caret was at on the last frame the field had
    /// the keyboard.
    #[must_use]
    pub fn caret(&self) -> Option<usize> {
        self.names.caret.map(|(byte, _)| byte)
    }

    /// What the field marked on the last frame: the text it was worked out
    /// for, and the query washed and the expression boxed in it — a test hook.
    #[must_use]
    pub const fn marked(&self) -> Option<&(String, CaretFocus)> {
        self.marked.as_ref()
    }

    /// Take the keys the list of names answers while it is drawn. A key that
    /// arrives with text is left alone: the list was made before that text.
    fn names_take_keys(&mut self, ctx: &egui::Context, field: egui::Id) {
        let count = self.names.len();
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Space)) {
            self.names.wanted = true;
            self.names.asked = true;
        }
        if count == 0 {
            return;
        }
        let key = ctx.input_mut(|i| {
            let typed = i.events.iter().any(|e| matches!(e, egui::Event::Text(_)));
            if typed || i.modifiers.any() {
                return None;
            }
            [
                Key::ArrowDown,
                Key::ArrowUp,
                Key::Enter,
                Key::Tab,
                Key::Escape,
            ]
            .into_iter()
            .find(|key| i.consume_key(Modifiers::NONE, *key))
        });
        match key {
            Some(Key::ArrowDown) => self.names.chosen = (self.names.chosen + 1) % count,
            Some(Key::ArrowUp) => self.names.chosen = (self.names.chosen + count - 1) % count,
            Some(Key::Enter | Key::Tab) => self.take_name(ctx, field, self.names.chosen),
            Some(_) => self.names.close(),
            None => {}
        }
    }

    /// Put the listed name `at` in place of the word being typed, with the
    /// caret after it, and close the list.
    fn take_name(&mut self, ctx: &egui::Context, field: egui::Id, at: usize) {
        let Some(listed) = self.names.listed.take() else {
            return;
        };
        self.names.close();
        let Some(item) = listed.items.get(at) else {
            return;
        };
        if self.text.get(listed.span.clone()).is_none() {
            return;
        }
        let name = item.insert_text();
        let end = listed.span.start + name.len();
        self.text.replace_range(listed.span, &name);
        if let Some((byte, _)) = &mut self.names.caret {
            *byte = end;
        }
        let caret = egui::text::CCursor::new(self.text[..end].chars().count());
        let mut state = egui::TextEdit::load_state(ctx, field).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(caret)));
        egui::TextEdit::store_state(ctx, field, state);
        ctx.memory_mut(|m| m.request_focus(field));
        ctx.request_repaint();
    }

    /// Ask `offer` for the names that fit at the caret and list them under it,
    /// taking the one clicked. `edited` is whether this frame typed into the
    /// field, and `caret` the byte its caret is at, where that is drawn and
    /// whether text is selected, while the field has the keyboard.
    fn list_names(
        &mut self,
        ctx: &egui::Context,
        field: egui::Id,
        edited: bool,
        caret: Option<(usize, egui::Rect, bool)>,
        offer: &mut dyn FnMut(&str, usize, bool) -> Option<NamesOffered>,
    ) {
        if let Some((byte, at, selected)) = caret {
            let moved = self.names.caret.is_some_and(|(before, _)| before != byte);
            if selected || (moved && !edited) {
                self.names.close();
            } else if edited {
                self.names.wanted = true;
                self.names.asked = false;
            }
            self.names.caret = Some((byte, at));
        }
        // A press on the list takes the keyboard from the field for a frame,
        // so the caret is then where it was last seen.
        let Some((byte, at)) = self.names.caret else {
            return;
        };
        let listed = self
            .names
            .wanted
            .then(|| offer(&self.text, byte, self.names.asked))
            .flatten();
        if listed != self.names.listed {
            self.names.chosen = 0;
            self.names.listed = listed;
        }
        self.names.rows.clear();
        let Some(listed) = &self.names.listed else {
            return;
        };
        // Tab, the arrows and Esc are the list's while it is drawn, so egui
        // does not move or drop the keyboard on them.
        ctx.memory_mut(|m| {
            m.set_focus_lock_filter(
                field,
                egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            );
        });
        let mode = if ctx.global_style().visuals.dark_mode {
            Mode::Dark
        } else {
            Mode::Light
        };
        let row = meridian_design::control::binding(spacing::ROW_DENSE).row;
        let width = POPUP_MAX_WIDTH.min(ctx.content_rect().width());
        let moved = ctx.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
        let (rows, chosen) = (&mut self.names.rows, &mut self.names.chosen);
        let mut clicked = None;
        let shown = Popover::show(ctx, "statement-names", at, Anchor::Below, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::same(spacing::SPACE_2 as i8))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (n, item) in listed
                        .items
                        .iter()
                        .take(MAX_VISIBLE_COMPLETIONS)
                        .enumerate()
                    {
                        let size = egui::vec2(width - 2.0 * spacing::SPACE_2, row);
                        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::CLICK);
                        rows.push(rect);
                        // A pointer lying still under the list as it opens
                        // chooses nothing.
                        if moved && response.hovered() {
                            *chosen = n;
                        }
                        if response.clicked() {
                            clicked = Some(n);
                        }
                        let marks_ref =
                            (!self.column_marks.is_empty()).then_some(&self.column_marks);
                        paint_completion_row(
                            ui.painter(),
                            rect,
                            item,
                            n == *chosen,
                            marks_ref,
                            listed.qualifier_table.as_deref(),
                            mode,
                        );
                    }
                });
        });
        if let Some(n) = clicked {
            self.take_name(ctx, field, n);
        } else if shown.dismissed {
            self.names.close();
        }
    }

    /// **Draw the card at the top left of `place`**, as wide as `place` and
    /// growing no taller than it, with `said` in the row under the field.
    /// Cmd+Enter and Esc are taken before the field draws, so neither reaches
    /// it. `help` answers the names that fit at a byte of the text, and
    /// whether they were asked for; the names it gives are listed at the
    /// caret, and Esc closes that list before it closes the form. It also
    /// answers what to mark at the caret: the query the caret is in is
    /// washed and the expression or name under it boxed, over the syntax's
    /// own ink.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        place: egui::Rect,
        said: Option<&TypedSaid>,
        help: &mut dyn StatementHelp,
    ) -> Option<CardEvent> {
        let id = egui::Id::new(STATEMENT_CARD_ID);
        let field = id.with("statement");
        let keep = ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
        self.names_take_keys(ctx, field);
        let close = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        if close {
            return Some(CardEvent::Close);
        }
        // The caret goes to the end of the text (a held statement is
        // selected whole instead), and the field is asked for
        // the keyboard, until the field first has it: on the frame the palette
        // turns into this form, the palette's modal layer still holds the
        // keyboard. After that the field asks again whenever nothing holds the
        // keyboard, so a click on the grid beside the card, which has no scrim
        // to catch it, does not leave the keys going nowhere.
        if self.focus {
            let mut state = egui::TextEdit::load_state(ctx, field).unwrap_or_default();
            let end = egui::text::CCursor::new(self.text.chars().count());
            let range = if self.held {
                egui::text::CCursorRange::two(egui::text::CCursor::new(0), end)
            } else {
                egui::text::CCursorRange::one(end)
            };
            state.cursor.set_char_range(Some(range));
            egui::TextEdit::store_state(ctx, field, state);
        }
        if self.focus || ctx.memory(|m| m.focused().is_none()) {
            ctx.memory_mut(|m| m.request_focus(field));
        }
        // Marked from where the caret stands before this frame's keys move
        // it; a frame whose keys change the text marks nothing until the next.
        let caret_now = egui::TextEdit::load_state(ctx, field)
            .and_then(|state| state.cursor.char_range())
            .map(|range| {
                self.text
                    .char_indices()
                    .nth(range.primary.index.0)
                    .map_or(self.text.len(), |(byte, _)| byte)
            })
            .or_else(|| self.caret());
        if let Some(caret) = caret_now {
            if let Some(focus) = help.focus_at(&self.text, caret) {
                self.marked = Some((self.text.clone(), focus));
            }
        }
        let marked = self.marked.clone();
        let marks_for_job = (!self.column_marks.is_empty()).then(|| self.column_marks.clone());
        let referenced_marks: Vec<ColumnMark> = self
            .column_marks
            .referenced_in_sql(&self.text)
            .into_iter()
            .cloned()
            .collect();
        self.drawn_marks.clear();
        let mut drawn_marks = Vec::new();
        let width = place.width().max(0.0);
        let tallest = place.height().max(0.0);
        let field_room = (tallest - self.chrome_height).max(0.0);
        let chrome = ModalChrome::new().title("SQL").without_esc_hint();
        let mut field_height = 0.0;
        let mut edited = false;
        let mut caret = None;
        let shown = egui::Area::new(egui::Id::new(STATEMENT_CARD_ID))
            .order(egui::Order::Foreground)
            .fixed_pos(place.min)
            .constrain(false)
            .fade_in(false)
            .show(ctx, |ui| {
                overlay_frame(ui, &chrome, |ui| {
                    let t = ui.tokens();
                    let muted = meridian_egui::theme::to_color32(
                        semantic(ui.visuals().dark_mode).text.muted,
                    );
                    // The chrome sets the card to a width rung; the form is as
                    // wide as the place it stands in instead, which is the
                    // palette's width.
                    let inner = width - 2.0 * (t.modal_padding + 1.0);
                    ui.set_width(inner.max(0.0));
                    ui.set_max_height(tallest);
                    let scrolled = egui::ScrollArea::vertical()
                        .id_salt(id.with("scroll"))
                        .max_height(field_room)
                        .auto_shrink([false, true])
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            let dark = ui.visuals().dark_mode;
                            let font = egui::TextStyle::Monospace.resolve(ui.style());
                            let mut layouter =
                                |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
                                    let job = marked_job(
                                        buf.as_str(),
                                        marked.as_ref(),
                                        marks_for_job.as_ref(),
                                        &font,
                                        dark,
                                        wrap,
                                    );
                                    ui.fonts_mut(|f| f.layout_job(job))
                                };
                            egui::TextEdit::multiline(&mut self.text)
                                .id(field)
                                .font(egui::TextStyle::Monospace)
                                .desired_rows(1)
                                .desired_width(f32::INFINITY)
                                .layouter(&mut layouter)
                                .show(ui)
                        });
                    let output = scrolled.inner;
                    if output.response.has_focus() {
                        self.focus = false;
                    }
                    edited = output.response.changed();
                    caret = output.cursor_range.map(|c| {
                        let drawn = output
                            .galley
                            .pos_from_cursor(c.primary)
                            .translate(output.galley_pos.to_vec2());
                        let byte = self
                            .text
                            .char_indices()
                            .nth(c.primary.index.0)
                            .map_or(self.text.len(), |(byte, _)| byte);
                        (byte, drawn, !c.is_empty())
                    });
                    field_height = scrolled.inner_rect.height();
                    if !referenced_marks.is_empty() {
                        ui.add_space(t.space[1]);
                        let mode = if ui.visuals().dark_mode {
                            Mode::Dark
                        } else {
                            Mode::Light
                        };
                        let chip_font = egui::FontId::proportional(typography::UI_SIZE - 1.0);
                        let (strip_rect, _) = ui.allocate_exact_size(
                            egui::vec2(inner.max(0.0), 20.0),
                            egui::Sense::hover(),
                        );
                        let painter = ui
                            .painter()
                            .with_clip_rect(strip_rect.intersect(ui.clip_rect()));
                        let paint_params = MarkPaint::new(
                            chip_font.clone(),
                            control::ICON_XS,
                            MarkShape::Chip,
                            mode,
                        );
                        let min_chip =
                            ColumnMark::min_chip_width(&painter, &chip_font, control::ICON_XS);
                        let mut x = strip_rect.left();
                        for (idx, mark) in referenced_marks.iter().enumerate() {
                            if idx > 0 {
                                x += spacing::SPACE_1;
                            }
                            let room = (strip_rect.right() - x).max(0.0);
                            if room < min_chip {
                                break;
                            }
                            let slot = egui::Rect::from_min_max(
                                egui::pos2(x, strip_rect.top()),
                                egui::pos2(strip_rect.right(), strip_rect.bottom()),
                            );
                            let chip = mark.paint(&painter, slot, &paint_params);
                            x = chip.rect.right();
                            drawn_marks.push(chip);
                        }
                    }
                    ui.add_space(t.section_gap);
                    let line = said.map(TypedSaid::line).unwrap_or_default();
                    ui.add(egui::Label::new(RichText::new(line).small().color(muted)).wrap());
                    ui.add_space(t.section_gap);
                    // A row as tall as its chips: a right-to-left layout would
                    // take the card's whole remaining height as its own.
                    ui.horizontal(|ui| {
                        for (i, (key, verb)) in [("\u{2318}\u{21a9}", "keep"), ("esc", "close")]
                            .into_iter()
                            .enumerate()
                        {
                            if i > 0 {
                                ui.add_space(t.control_gap);
                            }
                            key_chip(ui, key);
                            ui.add_space(t.space[1]);
                            ui.label(RichText::new(verb).small().color(muted));
                        }
                    });
                });
            });
        let rect = shown.response.rect;
        self.rect = Some(rect);
        self.drawn_marks = drawn_marks;
        self.chrome_height = (rect.height() - field_height).max(0.0);
        self.list_names(ctx, field, edited, caret, &mut |text, caret, asked| {
            help.names_at(text, caret, asked)
        });
        if keep {
            return Some(CardEvent::Keep);
        }
        (!crate::overlays::is_statement(&self.text)).then_some(CardEvent::Searching)
    }
}

/// The field's layout of `text`: the syntax's ink, with the query and the
/// expression `marked` washed when `marked` was worked out for `text`,
/// wrapped at `wrap`.
fn marked_job(
    text: &str,
    marked: Option<&(String, CaretFocus)>,
    column_marks: Option<&ColumnMarkIndex>,
    font: &egui::FontId,
    dark: bool,
    wrap: f32,
) -> egui::text::LayoutJob {
    let mut job = if text.is_empty() {
        // An empty job lays out no row, so the caret would have no height.
        let ink = ui_ink(dark);
        egui::text::LayoutJob::single_section(
            String::new(),
            egui::TextFormat::simple(font.clone(), ink),
        )
    } else {
        let (clause, token) = match marked {
            Some((for_text, focus)) if for_text == text => {
                (focus.clause.as_ref(), focus.token.as_ref())
            }
            _ => (None, None),
        };
        sql_layout_job_with_marks(text, &[], clause, token, column_marks, font.clone(), dark)
    };
    job.wrap.max_width = wrap;
    job
}

/// The ink of plain text in the field.
fn ui_ink(dark: bool) -> egui::Color32 {
    meridian_egui::theme::to_color32(semantic(dark).text.primary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_row_under_the_statement_says_what_keeping_it_makes() {
        let filter = |rows| TypedSaid::Filter {
            table: "california_housing".to_string(),
            rows,
            refused: None,
        };
        assert_eq!(
            filter(Some(8_831)).line(),
            "filter-rows on california_housing \u{b7} 8,831 rows"
        );
        assert_eq!(filter(None).line(), "filter-rows on california_housing");
        assert_eq!(
            TypedSaid::Filter {
                table: "california_housing".to_string(),
                rows: Some(8_831),
                refused: Some("too slow".to_string()),
            }
            .line(),
            "filter-rows on california_housing \u{b7} 8,831 rows \u{b7} not shown in the grid: too slow"
        );
        assert_eq!(TypedSaid::SqlStep.line(), "a SQL step");
        assert_eq!(
            TypedSaid::Replaces("california_housing_sql".to_string()).line(),
            "replaces california_housing_sql"
        );
        assert_eq!(
            TypedSaid::Refused("Parser Error: syntax error".to_string()).line(),
            "Parser Error: syntax error"
        );
    }
}
