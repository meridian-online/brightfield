//! **Paste a table**: ⌘V while no text field has the keyboard, or the command
//! chosen from a menu, the ribbon or the palette, reads the clipboard's text as
//! a table and shows it over the window: its name, how it was read and its
//! first rows. Add writes it into the Protocol's folder as a CSV file and adds
//! the file as a source, through the open queue, so a new chart not yet saved
//! is asked about first. The file is written only once the add goes ahead, and
//! taken away again when the add is refused, so no answer leaves a file no
//! source reads.

use std::sync::Arc;

use meridian_egui::{ModalChrome, ModalLayer};

use super::{chrome, MeridianApp, Severity, Toast};
use crate::paste_table::{file_stem, PastedTable, Separator, DEFAULT_NAME, NO_TEXT, PASTE_TABLE};

/// How many of the table's first rows the sheet shows.
const ROWS_SHOWN: usize = 8;

/// The widest a shown value draws before it is cut, in points.
const VALUE_WIDTH: f32 = 180.0;

/// How many frames a paste asked of the platform is waited for. The text
/// arrives on the next frame; a clipboard with none sends nothing at all.
const FRAMES_WAITED: u8 = 4;

/// The sheet: the table read, and the name its file is given.
#[derive(Debug)]
pub(super) struct PasteTableSheet {
    /// The table, as the choices on the sheet read it.
    table: PastedTable,
    /// The name being typed.
    name: String,
    /// Why the last name was refused, said under the field.
    refused: Option<String>,
    /// Whether the name takes the keyboard on its next frame.
    focus: bool,
}

/// Take the text of a paste out of this frame's events, if one came.
fn take_paste(ctx: &egui::Context) -> Option<String> {
    ctx.input_mut(|i| {
        let at = i
            .events
            .iter()
            .position(|e| matches!(e, egui::Event::Paste(_)))?;
        match i.events.remove(at) {
            egui::Event::Paste(text) => Some(text),
            _ => None,
        }
    })
}

impl MeridianApp {
    /// ⌘V, or the text of a paste [`Self::ask_for_paste`] asked for. The
    /// platform turns ⌘V into the clipboard's text before a frame sees it, so
    /// the text is what is taken; a bare ⌘V key asks for the text. A text field
    /// with the keyboard, or a value typed in place, keeps its paste.
    pub(super) fn paste_table_key(&mut self, ctx: &egui::Context) {
        if let Some(left) = self.paste_awaited {
            if let Some(text) = take_paste(ctx) {
                self.paste_awaited = None;
                self.open_paste_table(ctx, &text);
                return;
            }
            self.paste_awaited = left.checked_sub(1);
            if self.paste_awaited.is_none() {
                self.toasts
                    .push(Toast::new(Severity::Info, NO_TEXT.to_owned()));
            }
            ctx.request_repaint();
            return;
        }
        if self.overlay.is_some()
            || ctx.egui_wants_keyboard_input()
            || self.field_in_place_takes_typing()
            || self.shelf_takes_typing()
        {
            return;
        }
        let text = take_paste(ctx);
        let key = text.is_none()
            && self
                .paste_table_binding
                .is_some_and(|token| super::consume_token(ctx, token));
        if (text.is_none() && !key) || self.refuse_key(ctx, PASTE_TABLE) {
            return;
        }
        self.answered(PASTE_TABLE);
        match text {
            Some(text) => self.open_paste_table(ctx, &text),
            None => self.ask_for_paste(ctx),
        }
    }

    /// Ask the platform for the clipboard's text, which arrives as a paste on
    /// a later frame: how a click reads the clipboard.
    pub(super) fn ask_for_paste(&mut self, ctx: &egui::Context) {
        self.paste_awaited = Some(FRAMES_WAITED);
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
        ctx.request_repaint();
    }

    /// **Show `text` as a table to add**, or say why it is none.
    fn open_paste_table(&mut self, ctx: &egui::Context, text: &str) {
        match PastedTable::read(text) {
            Ok(table) => {
                self.overlay = Some(super::Overlay::PasteTable(Box::new(PasteTableSheet {
                    table,
                    name: DEFAULT_NAME.to_owned(),
                    refused: None,
                    focus: true,
                })));
            }
            Err(why) => self.toasts.push(Toast::new(Severity::Info, why)),
        }
        ctx.request_repaint();
    }

    /// The table the open sheet shows, its columns and rows: a test hook.
    #[must_use]
    pub fn pasted_table(&self) -> Option<&PastedTable> {
        match &self.overlay {
            Some(super::Overlay::PasteTable(sheet)) => Some(&sheet.table),
            _ => None,
        }
    }

    /// **Draw the sheet** and carry out its answer: Enter or Add adds the
    /// table, keeping the sheet open with the reason when its name is refused,
    /// and Esc or the backdrop cancels. Answers whether it closes.
    pub(super) fn paste_table_ui(
        &mut self,
        ctx: &egui::Context,
        sheet: &mut PasteTableSheet,
    ) -> bool {
        let enter = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        let chrome = ModalChrome::new()
            .title("Paste a table")
            .enter_hint("add")
            .esc_hint("cancel");
        let shown = ModalLayer::show(ctx, "bf-overlay-paste-table", &chrome, |ui| {
            paste_table_body(ui, sheet)
        });
        let (clicked, field) = shown.inner;
        let let_go = |ctx: &egui::Context| {
            if let Some(focused) = ctx.memory(egui::Memory::focused) {
                ctx.memory_mut(|m| m.surrender_focus(focused));
            }
        };
        if enter || clicked {
            return match file_stem(&sheet.name) {
                Ok(name) => {
                    let_go(ctx);
                    self.open_queue
                        .push(crate::open_queue::OpenRequest::AddPasted(
                            Arc::new(sheet.table.clone()),
                            name,
                        ));
                    ctx.request_repaint();
                    true
                }
                Err(why) => {
                    sheet.refused = Some(why);
                    ctx.memory_mut(|m| m.request_focus(field));
                    ctx.request_repaint();
                    false
                }
            };
        }
        if shown.dismissed {
            let_go(ctx);
        }
        shown.dismissed
    }

    /// **Write `table` into the open Protocol's folder as `name`'s CSV file and
    /// add it as a source.** The file goes again when the add is refused, here or on
    /// the worker that runs it ([`Self::add_sources_writing`]).
    pub(super) fn add_pasted(
        &mut self,
        ctx: &egui::Context,
        table: &PastedTable,
        name: &str,
        how: crate::telemetry::events::OpenHow,
    ) {
        let taking = (!self.front_door_is_live())
            .then(|| self.protocol_taking_sources().map(|p| p.dir.clone()))
            .flatten();
        let Some(dir) = taking else {
            self.say_sources_refused(ctx);
            return;
        };
        if self.refuse_if_the_folder_is_gone(ctx) {
            return;
        }
        let file = match table.write_into(&dir, name) {
            Ok(file) => file,
            Err(why) => {
                self.say_open_failed(ctx, name, why);
                return;
            }
        };
        if !self.add_sources_writing(ctx, std::slice::from_ref(&file), None, how, true) {
            let _ = std::fs::remove_file(&file);
        }
    }
}

/// `1 row`, `12 rows`.
fn counted(count: usize, one: &str) -> String {
    let s = if count == 1 { "" } else { "s" };
    format!("{} {one}{s}", crate::column_header::thousands(count as u64))
}

/// The sheet's body. Answers whether Add was clicked, and the name field's id.
fn paste_table_body(ui: &mut egui::Ui, sheet: &mut PasteTableSheet) -> (bool, egui::Id) {
    use meridian_egui::MeridianUi as _;
    let gap = ui.tokens().section_gap;
    let sem = meridian_design::semantic(ui.visuals().dark_mode);
    let secondary = chrome::colour(sem.text.secondary);
    let quiet = |text: String| egui::RichText::new(text).color(secondary);
    let table = &sheet.table;
    ui.label(quiet(format!(
        "{} and {} from the clipboard, kept as a CSV file in the Protocol's folder.",
        counted(table.columns().len(), "column"),
        counted(table.rows().len(), "row"),
    )));
    ui.add_space(gap);
    let field = ui
        .horizontal(|ui| {
            ui.label("Name");
            ui.add(egui::TextEdit::singleline(&mut sheet.name).id_salt("bf-paste-table-name"))
        })
        .inner;
    if sheet.focus {
        sheet.focus = false;
        // The offered name is selected whole, so typing replaces it.
        let mut state = egui::TextEdit::load_state(ui.ctx(), field.id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(sheet.name.chars().count()),
            )));
        egui::TextEdit::store_state(ui.ctx(), field.id, state);
        field.request_focus();
    }
    if field.changed() {
        sheet.refused = None;
    }
    if let Some(why) = &sheet.refused {
        ui.label(quiet(why.clone()));
    }
    ui.add_space(gap);
    ui.horizontal_wrapped(|ui| {
        ui.label("Values split by");
        for separator in Separator::ALL {
            let on = sheet.table.separator() == separator;
            if ui.selectable_label(on, separator.label()).clicked() && !on {
                sheet.table.set_separator(separator);
            }
        }
    });
    let mut names_first = sheet.table.names_first();
    if ui
        .checkbox(&mut names_first, "The first row holds the column names")
        .changed()
    {
        sheet.table.set_names_first(names_first);
    }
    ui.add_space(gap);
    // The rows scroll sideways within the card and stop at a share of the
    // window's height, so Add stays on screen whatever was copied.
    let most_height = (ui.ctx().content_rect().height() * 0.35).max(96.0);
    egui::ScrollArea::both()
        .id_salt("bf-paste-table-rows")
        .max_height(most_height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            egui::Grid::new("bf-paste-table-grid")
                .striped(true)
                .show(ui, |ui| {
                    let cell = |ui: &mut egui::Ui, text: egui::RichText| {
                        ui.scope(|ui| {
                            ui.set_max_width(VALUE_WIDTH);
                            ui.add(egui::Label::new(text).truncate());
                        });
                    };
                    for name in sheet.table.columns() {
                        cell(ui, egui::RichText::new(name).strong());
                    }
                    ui.end_row();
                    for row in sheet.table.rows().iter().take(ROWS_SHOWN) {
                        for value in row {
                            // A break in a value would make its row taller.
                            cell(ui, egui::RichText::new(value.replace('\n', " ")));
                        }
                        ui.end_row();
                    }
                });
        });
    let more = sheet.table.rows().len().saturating_sub(ROWS_SHOWN);
    if more > 0 {
        ui.label(quiet(format!("and {} more", counted(more, "row"))));
    }
    ui.add_space(gap);
    (ui.button("Add").clicked(), field.id)
}
