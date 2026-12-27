//! The places above the spine and the title band's place fields: the open
//! places' keys and verbs, bringing them into line with the documents and
//! the canvas, their tabs, and the Protocol's name and Location fields, which
//! the title band's name opens at the band's right end.

use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing};

use crate::design::Mode;
use crate::protocol::ui_font;

use super::{consume_token, display_name, CanvasHolds, Leaving, MeridianApp, Move};

/// Which of the title band's two place fields is open for typing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceField {
    /// The Protocol's name, which is its folder's name.
    Name,
    /// The folder the Protocol's folder is in.
    Location,
}

/// A place field open for typing: which one, what it holds, and whether it is still to take the
/// keyboard, which it does on the frame after it opens.
#[derive(Debug, Clone)]
pub(super) struct PlaceEdit {
    pub(super) field: PlaceField,
    pub(super) text: String,
    pub(super) focus: bool,
}

/// Which place-navigation verb a click on open place `target` corresponds to,
/// when moving one step from `current` in a list of `len` places.
pub(super) fn place_move_verb(
    current: Option<usize>,
    target: usize,
    len: usize,
) -> Option<&'static str> {
    let cur = current?;
    if len <= 1 || cur == target {
        return None;
    }
    if (cur + 1) % len == target {
        Some(brightfield_keys::places::NEXT_PLACE)
    } else if (cur + len - 1) % len == target {
        Some(brightfield_keys::places::PREV_PLACE)
    } else {
        None
    }
}

/// Where the title band drew the open Protocol's place on the last frame
/// ([`MeridianApp::title_place_rects`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TitlePlaceRects {
    /// The Protocol's name, the field F2 and a press on the band's name open: `None` when the
    /// window is too narrow to draw it beside the subject.
    pub name: Option<egui::Rect>,
    /// The folder it is kept in, the field a click opens to move it: `None` when the window is
    /// too narrow, which gives this field up before the name.
    pub location: Option<egui::Rect>,
    /// The Location field's Choose… button, while that field is open.
    pub choose: Option<egui::Rect>,
}

/// What the title band's place fields did on a frame: where the name and the Location were
/// drawn, which one a click opened, and the rename or move typed into one and entered.
pub(super) struct PlaceDrawn {
    /// The name's and the Location's rects, each `None` when it did not fit.
    pub(super) rects: (Option<egui::Rect>, Option<egui::Rect>),
    pub(super) opened: Option<PlaceField>,
    pub(super) entered: Option<Move>,
    /// Whether the Location field's Choose… button was clicked.
    pub(super) choose: bool,
    /// Where it was drawn, while the Location field is open.
    pub(super) choose_rect: Option<egui::Rect>,
}

/// How wide the Location field's Choose… button is.
const CHOOSE_WIDTH: f32 = 72.0;

/// The narrowest an open place field is squeezed to before the closed field beside it is given
/// up to make room.
const PLACE_FIELD_MIN_WIDTH: f32 = 96.0;

/// The narrowest an open place field is drawn at all, once it is alone in the band.
const PLACE_FIELD_FLOOR: f32 = 32.0;

/// How far the ground the open fields stand on reaches past them on either side.
pub(super) const PLACE_GROUND_PAD: f32 = spacing::SPACE_3;

/// The open Protocol's place, at the right end of `rect` in the title band: its name and the
/// folder it is in, one open for typing and the other drawn as a link that opens it. The folder is
/// named by its last part and its whole path is the tooltip, so a picture of the band is not a
/// picture of one Mac's folders. Enter in a field enters it, and Esc or a click elsewhere closes
/// it unchanged. The band draws them only while one is open.
///
/// They stand on a ground of the raised tone, laid under them once their widths are known: a
/// field's outline is too faint against the frame to be found there.
///
/// An open field and its Choose… button are a grid row tall, centred in `rect`, so they keep the
/// height they had in the shorter band they used to sit in.
///
/// Nothing is drawn left of `rect`, which starts after the subject, so on a narrow window the
/// fields never cover the mark and never take its clicks. When they do not fit, an open field is
/// squeezed first, then a closed Location is given up, then a closed name; an open field alone is
/// squeezed to what is left, and closed when even that is too little.
pub(super) fn place_band_ui(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    dir: &std::path::Path,
    edit: &mut Option<PlaceEdit>,
    mode: Mode,
) -> PlaceDrawn {
    let sem = semantic(mode.is_dark());
    let field_band = egui::Rect::from_center_size(
        rect.center(),
        egui::vec2(rect.width(), spacing::ROW_GRID.min(rect.height())),
    );
    // The ground is painted under the fields, in a slot taken before any of them is drawn.
    let ground = ui.painter().add(egui::Shape::Noop);
    let rect = rect.shrink2(egui::vec2(PLACE_GROUND_PAD, 0.0));
    let mut right = rect.right();
    let parent = dir.parent();
    let fields = [
        (
            PlaceField::Location,
            "Location",
            parent.map_or_else(String::new, display_name),
            parent.map_or_else(String::new, |p| p.display().to_string()),
        ),
        (
            PlaceField::Name,
            "Name",
            display_name(dir),
            "Rename the Protocol and its folder".to_string(),
        ),
    ];
    // Measure both fields before drawing either, so what does not fit is known first.
    struct Laid {
        field: PlaceField,
        about: String,
        label: std::sync::Arc<egui::Galley>,
        value: std::sync::Arc<egui::Galley>,
        editing: bool,
        value_width: f32,
        choose_width: f32,
        shown: bool,
    }
    impl Laid {
        fn width(&self) -> f32 {
            self.label.size().x + spacing::SPACE_2 + self.value_width + self.choose_width
        }
    }
    let mut laid: Vec<Laid> = fields
        .into_iter()
        .map(|(field, label, value, about)| {
            let label = ui.painter().layout_no_wrap(
                label.to_owned(),
                ui_font(),
                chrome::colour(sem.text.muted),
            );
            let value =
                ui.painter()
                    .layout_no_wrap(value, ui_font(), chrome::colour(sem.text.secondary));
            let editing = edit.as_ref().is_some_and(|e| e.field == field);
            let value_width = if editing {
                match field {
                    PlaceField::Name => NAME_FIELD_EDIT_WIDTH,
                    PlaceField::Location => 320.0,
                }
            } else {
                value.size().x
            };
            // The Location field's Choose… button, beside it while it is open.
            let choose_width = if editing && field == PlaceField::Location {
                CHOOSE_WIDTH + spacing::SPACE_2
            } else {
                0.0
            };
            Laid {
                field,
                about,
                label,
                value,
                editing,
                value_width,
                choose_width,
                shown: true,
            }
        })
        .collect();
    let room = rect.width().max(0.0);
    let needed = |laid: &[Laid]| {
        let shown: Vec<f32> = laid.iter().filter(|l| l.shown).map(Laid::width).collect();
        shown.iter().sum::<f32>() + spacing::SPACE_6 * shown.len().saturating_sub(1) as f32
    };
    // An open field gives up width first, down to a usable floor.
    let over = needed(&laid) - room;
    if over > 0.0 {
        if let Some(open) = laid.iter_mut().find(|l| l.editing) {
            open.value_width = (open.value_width - over).max(PLACE_FIELD_MIN_WIDTH);
        }
    }
    // Then a closed field goes, the Location before the name.
    for field in [PlaceField::Location, PlaceField::Name] {
        if needed(&laid) > room {
            if let Some(closed) = laid.iter_mut().find(|l| l.field == field && !l.editing) {
                closed.shown = false;
            }
        }
    }
    // An open field alone takes what is left, or closes when that is too little to type in.
    let mut closed = false;
    let over = needed(&laid) - room;
    if over > 0.0 {
        if let Some(open) = laid.iter_mut().find(|l| l.shown && l.editing) {
            open.value_width -= over;
            if open.value_width < PLACE_FIELD_FLOOR {
                open.shown = false;
                closed = true;
            }
        }
    }

    let mut rects = [None; 2];
    let mut opened = None;
    let mut entered = None;
    let mut choose = false;
    let mut choose_drawn = None;
    for (at, laid) in laid.into_iter().enumerate() {
        if !laid.shown {
            continue;
        }
        let width = laid.width();
        let Laid {
            field,
            about,
            label: label_galley,
            value: value_galley,
            editing,
            value_width,
            choose_width,
            ..
        } = laid;
        let left = right - width;
        let y = rect.center().y;
        let whole = egui::Rect::from_min_max(
            egui::pos2(left, rect.top()),
            egui::pos2(right, rect.bottom()),
        );
        rects[at] = Some(whole);
        ui.painter().galley(
            egui::pos2(left, y - label_galley.size().y / 2.0),
            label_galley.clone(),
            chrome::colour(sem.text.muted),
        );
        let value_left = left + label_galley.size().x + spacing::SPACE_2;
        let choose_rect = (choose_width > 0.0).then(|| {
            egui::Rect::from_min_size(
                egui::pos2(
                    value_left + value_width + spacing::SPACE_2,
                    field_band.top(),
                ),
                egui::vec2(CHOOSE_WIDTH, field_band.height()),
            )
        });
        if let Some(at) = choose_rect {
            choose_drawn = Some(at);
        }
        if editing {
            let id = ui.id().with(("title-place-field", at));
            let field_rect = egui::Rect::from_min_size(
                egui::pos2(value_left, field_band.top()),
                egui::vec2(value_width, field_band.height()),
            );
            let open = edit.as_mut().expect("the field being edited");
            let output = egui::TextEdit::singleline(&mut open.text)
                .id(id)
                .font(ui_font())
                .desired_width(value_width)
                .show(&mut ui.new_child(egui::UiBuilder::new().max_rect(field_rect)));
            if open.focus {
                open.focus = false;
                output.response.request_focus();
                let mut state = output.state;
                state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::two(
                        egui::text::CCursor::new(0),
                        egui::text::CCursor::new(open.text.chars().count()),
                    )));
                state.store(ui.ctx(), id);
            } else if output.response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
            {
                entered = Some(match field {
                    PlaceField::Name => Move::Rename(open.text.clone()),
                    PlaceField::Location => Move::Relocate(crate::rename::resolve_location(
                        &open.text,
                        dir.parent().unwrap_or(dir),
                    )),
                });
                closed = true;
            } else if !output.response.has_focus() && !ui.input(|i| i.pointer.any_down()) {
                // Esc, or a press anywhere else, took the keyboard from the field. A press
                // takes it as it lands, and the fields stay until it is let go: they are drawn
                // only while one is open, and a press on Choose… or on the other field's link
                // needs its control still there for the click to land on.
                closed = true;
            }
            if let Some(at) = choose_rect {
                let button = ui.put(
                    at,
                    egui::Button::new(egui::RichText::new("Choose…").font(ui_font())),
                );
                if button.clicked() {
                    choose = true;
                    closed = true;
                }
            }
        } else {
            let at_value = egui::pos2(value_left, y - value_galley.size().y / 2.0);
            let hit = egui::Rect::from_min_size(at_value, value_galley.size());
            let response = ui
                .interact(hit, ui.id().with(("title-place", at)), egui::Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(about);
            if response.hovered() {
                ui.painter().line_segment(
                    [hit.left_bottom(), hit.right_bottom()],
                    egui::Stroke::new(1.0, chrome::colour(sem.text.secondary)),
                );
            }
            ui.painter()
                .galley(at_value, value_galley, chrome::colour(sem.text.secondary));
            if response.clicked() {
                opened = Some(field);
            }
        }
        right = left - spacing::SPACE_6;
    }
    if let Some(left) = rects
        .iter()
        .flatten()
        .map(egui::Rect::left)
        .reduce(f32::min)
    {
        let sem = semantic(mode.is_dark());
        ui.painter().set(
            ground,
            egui::epaint::RectShape::filled(
                egui::Rect::from_min_max(
                    egui::pos2(left - PLACE_GROUND_PAD, field_band.top() - spacing::SPACE_1),
                    egui::pos2(
                        rect.right() + PLACE_GROUND_PAD,
                        field_band.bottom() + spacing::SPACE_1,
                    ),
                ),
                meridian_design::radius::CONTROL,
                chrome::colour(sem.surfaces.raised),
            ),
        );
    }
    if closed {
        *edit = None;
    }
    PlaceDrawn {
        rects: (rects[1], rects[0]),
        opened,
        entered,
        choose,
        choose_rect: choose_drawn,
    }
}

/// How wide the Protocol's name field opens while it is being edited.
const NAME_FIELD_EDIT_WIDTH: f32 = 200.0;

/// How wide the title band draws the Protocol's name field for the folder `dir`: its label and
/// its value, or the width it opens at while it is being edited.
pub(super) fn name_field_width(ui: &egui::Ui, dir: &std::path::Path, editing: bool) -> f32 {
    let label = ui
        .painter()
        .layout_no_wrap("Name".to_owned(), ui_font(), egui::Color32::PLACEHOLDER)
        .size()
        .x;
    let value = if editing {
        NAME_FIELD_EDIT_WIDTH
    } else {
        ui.painter()
            .layout_no_wrap(display_name(dir), ui_font(), egui::Color32::PLACEHOLDER)
            .size()
            .x
    };
    label + spacing::SPACE_2 + value
}

impl MeridianApp {
    /// Perform the place verb whose key was pressed this frame, as
    /// [`Self::activity_keys`] does the activities'. Command-key chords
    /// (`⌘W`, `⇧⌘]`, `⇧⌘[`) fire even while a text field or focused control
    /// holds the keyboard, as `⌘O`, `⌘P` and `⇧⌘P` do; bare bindings still
    /// yield to typing.
    pub(super) fn place_keys(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() {
            return;
        }
        let typing = ctx.egui_wants_keyboard_input();
        for (token, longname) in self.place_bindings {
            if token.is_some_and(|t| (!typing || t.starts_with("cmd-")) && consume_token(ctx, t))
                && !self.refuse_key(ctx, longname)
            {
                self.answered(longname);
                self.perform_place_verb(ctx, longname);
            }
        }
    }

    /// How many open places are currently listed (for the model when it holds
    /// the window, otherwise the Protocol).
    pub(super) fn place_count(&self) -> usize {
        match self.model.as_ref() {
            Some(model) => model.places.places().len(),
            None => self.places.places().len(),
        }
    }

    /// **Walk or close the open places** by the verb `verb` names. Answers
    /// whether the verb was the window's to take: it is wherever it is
    /// available, even where closing the last place, or walking a list of one,
    /// leaves the list as it was.
    pub(super) fn perform_place_verb(&mut self, ctx: &egui::Context, verb: &str) -> bool {
        use brightfield_keys::places::{CLOSE_PLACE, NEXT_PLACE, PREV_PLACE};
        if !matches!(
            self.availability_of(verb),
            Some(brightfield_keys::Availability::Available)
        ) {
            return false;
        }
        if let Some(model) = self.model.as_ref() {
            let mut places = model.places.clone();
            match verb {
                NEXT_PLACE => {
                    places.go_next();
                }
                PREV_PLACE => {
                    places.go_prev();
                }
                CLOSE_PLACE => {
                    if let Some(current) = places.current() {
                        self.close_model_place(ctx, current);
                    }
                    ctx.request_repaint();
                    return true;
                }
                _ => return false,
            }
            if let Some(index) = places.current() {
                self.go_to_model_place(ctx, index);
            }
            ctx.request_repaint();
            return true;
        }
        match verb {
            NEXT_PLACE => {
                self.places.go_next();
                self.show_current_place();
            }
            PREV_PLACE => {
                self.places.go_prev();
                self.show_current_place();
            }
            CLOSE_PLACE => {
                if let Some(current) = self.places.current() {
                    self.close_place(ctx, current);
                }
            }
            _ => return false,
        }
        // Taken even when the list did not move, as ⌘W on the last place is:
        // the key is the window's, and passing it on would close the window.
        ctx.request_repaint();
        true
    }

    /// **Bring the open place at `index` back**: its node, in its activity.
    pub(super) fn go_to_place(&mut self, ctx: &egui::Context, index: usize) {
        if self.model.is_some() {
            self.go_to_model_place(ctx, index);
        } else if self.places.go(index).is_some() {
            self.show_current_place();
        }
    }

    /// Close the open place at `index`; the canvas shows the place that is
    /// current after it. The last place is kept.
    pub(super) fn close_place(&mut self, ctx: &egui::Context, index: usize) {
        if self.model.is_some() {
            self.close_model_place(ctx, index);
            return;
        }
        // A draft's place closes with the draft. A draft holding its own work
        // (a picked cell, a column on the shelf) or an edited YAML buffer
        // routes through `leave(Leaving::CloseDraft)` so that work is kept in
        // Versions before closing; the table's own work stays live on the
        // chart put back.
        let draft = matches!(
            self.places.places().get(index),
            Some(crate::spine::Place::Draft { .. })
        );
        if draft && self.places.places().len() > 1 {
            if self.draft_holds_work() {
                self.leave(ctx, Leaving::CloseDraft);
                return;
            }
            self.drop_the_draft();
        } else if self.places.places().len() > 1
            && self.places.current() == Some(index)
            && self.has_evictable_chart_or_editor_work()
        {
            let mut after = self.places.clone();
            if let Some(closing) = after.close(index) {
                let model = &self.protocol.doc.model;
                let replaces = match after.current_place() {
                    Some(crate::spine::Place::Chart { node, table }) => {
                        model.held_chart() != Some(node)
                            || model.table() != Some(table)
                            || self.charts.draft.is_some()
                    }
                    Some(crate::spine::Place::Grid(table)) => {
                        model.table() != Some(table) || self.grid_needs_table_session(table)
                    }
                    _ => false,
                };
                if replaces {
                    self.leave(ctx, Leaving::ClosePlace(closing));
                    return;
                }
            }
        }
        if self.places.close(index).is_some() {
            self.show_current_place();
        }
    }

    /// Close the place of the draft the close question was asked for, once
    /// the draft is saved or dropped. The place current after it is shown,
    /// its chart opened when the chart document holds another, as after a
    /// Save that made the draft a saved chart of its own.
    pub(super) fn close_the_draft_place(&mut self, ctx: &egui::Context) {
        if self.places.places().len() < 2 {
            return;
        }
        let at = self
            .places
            .places()
            .iter()
            .position(|p| matches!(p, crate::spine::Place::Draft { .. }));
        let Some(at) = at else {
            return;
        };
        self.close_place_at_after_leaving(ctx, at);
    }

    /// Close `closing` once the close question is answered and open the place
    /// that becomes current after it.
    pub(super) fn close_place_after_leaving(
        &mut self,
        ctx: &egui::Context,
        closing: &crate::spine::Place,
    ) {
        if self.places.places().len() < 2 {
            return;
        }
        let Some(at) = self.places.places().iter().position(|p| p == closing) else {
            return;
        };
        self.close_place_at_after_leaving(ctx, at);
    }

    /// Close the place at `at` after the close question has settled unsaved
    /// work, opening its successor chart when needed without retrying a failed
    /// file on the next frame.
    fn close_place_at_after_leaving(&mut self, ctx: &egui::Context, at: usize) {
        if self.places.close(at).is_none() {
            return;
        }
        match self.places.current_place().map(crate::spine::Place::holds) {
            Some(CanvasHolds::Dashboard { node, table })
                if self.protocol.doc.model.held_chart() != Some(&node)
                    || self.protocol.doc.model.table() != Some(&table) =>
            {
                if self.open_chart_now(ctx, &node, &table) {
                    return;
                }
                if self.node_preview.pane_of(&table).is_none() {
                    self.restore_settled_canvas();
                    return;
                }
            }
            Some(CanvasHolds::View {
                node,
                view: crate::protocol::NodeView::Grid,
            }) if self.protocol.doc.model.table() != Some(&node)
                || self.grid_needs_table_session(&node) =>
            {
                self.focus_now(ctx, &node, crate::node_activity::NodeActivity::Grid);
                if self.protocol.doc.model.table() == Some(&node)
                    && !self.grid_needs_table_session(&node)
                {
                    return;
                }
            }
            _ => {}
        }
        self.show_current_place();
    }

    /// **Bring the model's open place at `index` back**: the pane, or the
    /// rows it names in the grid. It goes the model's own ways, back to the
    /// pane and on to the rows, so unsaved edits in the grid hold it as they
    /// hold a click on the spine, and then the list stays as it was.
    fn go_to_model_place(&mut self, ctx: &egui::Context, index: usize) {
        let Some(place) = self
            .model
            .as_ref()
            .and_then(|m| m.places.places().get(index).cloned())
        else {
            return;
        };
        self.show_model_place(ctx, &place);
    }

    /// Close the model's open place at `index`. Closing the current place
    /// shows the one that is current after it first, and closes it only once
    /// the canvas has left it: a grid with unsaved edits keeps both, and rows
    /// that fail to open after the way back leave the pane on the canvas and
    /// the place closed.
    fn close_model_place(&mut self, ctx: &egui::Context, index: usize) {
        let Some(model) = self.model.as_ref() else {
            return;
        };
        let shown = model.places.current();
        let mut after = model.places.clone();
        let Some(closed) = after.close(index) else {
            return;
        };
        if shown == Some(index) {
            let Some(next) = after.current_place().cloned() else {
                return;
            };
            let moved = self.show_model_place(ctx, &next);
            let still = self
                .model
                .as_ref()
                .is_some_and(|m| m.place_shown(&self.canvas_holds) == closed);
            if !moved && still {
                return;
            }
        }
        if let Some(model) = self.model.as_mut() {
            let current = model.place_shown(&self.canvas_holds);
            model.places = after;
            model.places.open(current);
        }
    }

    /// **Put `place` on the canvas over the model**, answering whether it is
    /// shown: back to the pane for the model, and on to the rows for a table
    /// or a join, from the pane. A step opens over whichever grid is there, and
    /// the rows it opened over come back as they were left.
    /// Unsaved edits in the grid hold the way back, as they hold a click on
    /// the spine.
    fn show_model_place(&mut self, ctx: &egui::Context, place: &crate::spine::ModelPlace) -> bool {
        use crate::spine::ModelPlace;
        use brightfield_render::model_scene::Selection;
        let Some(model) = self.model.as_ref() else {
            return false;
        };
        if model.place_shown(&self.canvas_holds) == *place {
            return true;
        }
        if let ModelPlace::Step(step) = place {
            let shown = self.open_model_step(ctx, step);
            self.sync_places();
            return shown;
        }
        if self.back_to_rows_behind_step(ctx, place) {
            self.sync_places();
            return true;
        }
        if self.model_behind_grid() && !self.back_to_model() {
            return false;
        }
        let shown = match place {
            ModelPlace::Model | ModelPlace::Step(_) => true,
            ModelPlace::Table(name) => {
                self.open_model_in_grid(ctx, &Selection::Dataset(name.clone()))
            }
            ModelPlace::Join(name) => {
                self.open_model_in_grid(ctx, &Selection::Relationship(name.clone()))
            }
        };
        self.sync_places();
        shown
    }

    /// Put the current place on the canvas, as a click on its spine row
    /// would: a grid of the held table leaves the ledger, and the graph
    /// records what it was reached from, so its chip still leads back.
    fn show_current_place(&mut self) {
        let Some(place) = self.places.current_place().cloned() else {
            return;
        };
        let holds = place.holds();
        if holds == self.canvas_holds {
            return;
        }
        match &holds {
            CanvasHolds::Graph => {
                if matches!(
                    self.canvas_holds,
                    CanvasHolds::View { .. }
                        | CanvasHolds::Dashboard { .. }
                        | CanvasHolds::Draft { .. }
                        | CanvasHolds::Report { .. }
                        | CanvasHolds::Step { .. }
                ) || (self.tiles.is_some() && matches!(self.canvas_holds, CanvasHolds::Chart))
                {
                    self.graph_reached_from = Some(self.canvas_holds.clone());
                }
            }
            CanvasHolds::View { .. }
            | CanvasHolds::Dashboard { .. }
            | CanvasHolds::Draft { .. }
            | CanvasHolds::Report { .. }
            | CanvasHolds::Step { .. }
            | CanvasHolds::Chart => {
                // Clear `graph_reached_from` when the canvas already holds the
                // target; an unheld table or chart clears it once the move or
                // chart open completes, so cancelling back to the graph still
                // finds where the graph was reached from.
                if self.canvas_is_held(&holds) {
                    self.graph_reached_from = None;
                }
            }
        }
        if matches!(holds, CanvasHolds::Report { .. } | CanvasHolds::Step { .. })
            && !self.deselect_panel_tile_cleanly()
        {
            return;
        }
        if matches!(holds, CanvasHolds::View { .. })
            && self.tiles.is_some()
            && !self.prepare_leave_panel_for_grid()
        {
            return;
        }
        if let CanvasHolds::Step { step } = &holds {
            self.protocol.doc.model.select_step(step.clone());
        }
        self.canvas_holds = holds;
    }

    /// **Bring the open places into line with the documents and the canvas.**
    ///
    /// Run at the head of each frame, after the canvas's latch. Leaving the
    /// Protocol closes every place, and a place whose node the documents no
    /// longer have is closed. Then the place the canvas shows is opened, which
    /// adds it once and makes it current. While the places are not shown
    /// ([`Self::places_shown`]) no place is opened, and the list stands.
    pub(super) fn sync_places(&mut self) {
        if self.front_door_is_live() {
            self.places.clear();
            self.teaching = None;
            return;
        }
        // The model's places are its own, and stand while the model does. Rebuild the spine
        // first when a save or run invalidated it so derived step tables stay retained in
        // Open Places while still dropping tables genuinely removed from the Protocol.
        if let Some(model) = self.model.as_mut() {
            let _ = model.spine(&mut self.protocol.doc.model.fold_state, &[]);
            let mut kept = std::mem::take(&mut model.places);
            kept.retain(|place| model.has_place(place));
            kept.open(model.place_shown(&self.canvas_holds));
            model.places = kept;
            return;
        }
        let model = &self.protocol.doc.model;
        let draft = self.charts.draft.as_ref();
        self.places.retain(|place| match place {
            crate::spine::Place::Graph => model.has_assets(),
            crate::spine::Place::Grid(node) => model.is_viewable(node),
            // A chart's place stays while its node is a chart of the graph, held
            // or not: a click on it moves the window back to it.
            crate::spine::Place::Chart { node, .. } => model.is_chart_node(node),
            // A draft's stays while the document holds it.
            crate::spine::Place::Draft { table } => draft.is_some_and(|d| &d.table == table),
            crate::spine::Place::Report(node) => model.is_report_node(node),
            crate::spine::Place::Step(step) => model.knows_step(step),
        });
        if !self.places_shown() {
            return;
        }
        if let Some(place) = crate::spine::Place::of(&self.canvas_holds) {
            self.places.open(place);
        }
    }

    /// **Whether the open places are drawn above the spine**, and so whether
    /// their keys are offered. Not on the front door, and not while the panel
    /// gallery or an open panel tile holds the canvas, since a tile is no
    /// place. When a panel-tile Protocol leaves the panel view for its
    /// workflow graph, a standalone table Grid, or a Report preview, open
    /// places show above the spine; while the window holds the model the list
    /// drawn is the model's own (`ModelDoc::places`).
    pub(super) fn places_shown(&self) -> bool {
        !self.front_door_is_live()
            && (self.tiles.is_none() || !matches!(self.canvas_holds, CanvasHolds::Chart))
    }

    /// **Whether the window holds a table of the Protocol's own**: not on the
    /// front door, not over panel tiles, and the model does not hold the window.
    pub(super) fn holds_protocol_tables(&self) -> bool {
        !self.front_door_is_live() && self.tiles.is_none() && self.model.is_none()
    }

    /// The open places as their tabs name them, top to bottom: the node's
    /// name and its activity, which is current, and whether it holds an
    /// unsaved draft. Empty while the places are not shown
    /// ([`Self::places_shown`]).
    pub(super) fn place_tabs(&self) -> Vec<crate::protocol::PlaceTab> {
        if !self.places_shown() {
            return Vec::new();
        }
        let unsaved = self.charts.doc.has_unsaved_work();
        if let Some(held) = self.model.as_ref() {
            // The model's tab carries the dot while the pane holds a draft, the
            // rows' tab while the grid's dashboard holds unsaved edits, a step
            // in front of it or not, and a step's while its own SQL does.
            let draft = self.model_draft_unsaved();
            let current = held.places.current();
            return held
                .places
                .places()
                .iter()
                .enumerate()
                .map(|(i, place)| crate::protocol::PlaceTab {
                    node: place.node().to_owned(),
                    activity: place.activity(),
                    current: current == Some(i),
                    dirty: match place {
                        crate::spine::ModelPlace::Model => draft,
                        crate::spine::ModelPlace::Step(step) => self.step_pane.is_step_dirty(step),
                        rows => unsaved && *rows == held.place_behind_a_step(),
                    },
                })
                .collect();
        }
        let model = &self.protocol.doc.model;
        let current = self.places.current();
        let draft = self.charts.draft.as_ref();
        self.places
            .places()
            .iter()
            .enumerate()
            .map(|(i, place)| crate::protocol::PlaceTab {
                node: match (place, place.node()) {
                    // A draft's tab names the draft, not the table it reads.
                    (crate::spine::Place::Draft { .. }, _) => {
                        draft.map_or_else(String::new, |d| d.name.clone())
                    }
                    (crate::spine::Place::Step(step), _) => step.clone(),
                    (_, Some(node)) => model.label_of(node).unwrap_or(node.as_str()).to_owned(),
                    (_, None) => "Protocol".to_owned(),
                },
                activity: place.activity(),
                current: current == Some(i),
                // The edits are the draft's while the document holds one, and
                // otherwise belong only to the held chart over the held table.
                dirty: match place {
                    crate::spine::Place::Chart { node, table } => {
                        unsaved
                            && draft.is_none()
                            && model.held_chart() == Some(node)
                            && model.table() == Some(table)
                    }
                    crate::spine::Place::Draft { .. } => draft.is_some_and(|d| d.picked),
                    crate::spine::Place::Step(step) => self.step_pane.is_step_dirty(step),
                    _ => false,
                },
            })
            .collect()
    }

    /// Where the open places were drawn on the last frame, top to bottom — a
    /// test hook, for the reason [`Self::spine_rows`] is.
    #[must_use]
    pub fn places_drawn(&self) -> &[crate::protocol::PlaceDrawn] {
        &self.protocol.doc.places_drawn
    }

    /// The open places, top to bottom, and which is current — a test hook.
    #[must_use]
    pub const fn open_places(&self) -> &crate::spine::OpenPlaces {
        &self.places
    }

    /// The model's open places, while the window holds the model — a test
    /// hook.
    #[must_use]
    pub fn open_model_places(&self) -> Option<&crate::spine::OpenPlaces<crate::spine::ModelPlace>> {
        self.model.as_ref().map(|m| &m.places)
    }

    /// Which of the title band's place fields is open for typing — a test hook.
    #[must_use]
    pub fn place_field(&self) -> Option<PlaceField> {
        self.place_edit.as_ref().map(|e| e.field)
    }

    /// Where the title band drew the Protocol's name and Location fields on the last frame, and
    /// the Location field's Choose… button while that field is open: `None` on a frame that drew
    /// no Protocol's place, as the front door does.
    #[must_use]
    pub fn title_place_rects(&self) -> Option<TitlePlaceRects> {
        self.place_rects.map(|(name, location)| TitlePlaceRects {
            name,
            location,
            choose: self.choose_rect,
        })
    }

    /// Open the field `field` for typing, holding what it names now.
    pub(super) fn open_place_field(&mut self, field: PlaceField) {
        let Some(dir) = self.open_protocol_dir() else {
            return;
        };
        let text = match field {
            PlaceField::Name => display_name(&dir),
            PlaceField::Location => dir
                .parent()
                .map_or_else(String::new, |p| p.to_string_lossy().into_owned()),
        };
        self.place_edit = Some(PlaceEdit {
            field,
            text,
            focus: true,
        });
    }
}
