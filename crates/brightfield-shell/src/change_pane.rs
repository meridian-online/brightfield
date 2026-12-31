//! **The Inspector's Change section**: what the part of the chart that was
//! clicked could become, each with a small picture of this chart changed that
//! way.
//!
//! The section holds a row of the chart's parts, a search box over everything
//! that can be done to the chart, and the list. The pointer resting on a row,
//! or the arrow keys, draw it on the chart itself as a preview; a click or
//! Enter keeps it. A row that needs a value opens a field in its place, and
//! what is typed is previewed as it is typed.
//!
//! The pane keeps what the reader is doing and says what was asked for as an
//! [`Asked`]. The window acts on it, since the chart, its table and the rail
//! are the window's.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use brightfield_engine::ColumnProfile;
use brightfield_render::canvas_host::{Color, PixelSize};
use brightfield_spec::ast::Spec;
use brightfield_workbench::{chrome, ItemId, PaneKey};
use meridian_design::{semantic, spacing};

use crate::canvas::EguiCanvasHost;
use crate::design::Mode;
use crate::four_square::{CellJob, FourSquareWorker, InFlight, Picture, PictureOf, StepThumbnail};
use crate::outcomes::{Outcome, Part};
use crate::pictures::PictureStore;
use crate::pipeline::{AxisPart, PlotPlacement};
use crate::protocol::ui_font;

/// The size a row's picture is drawn at.
const PICTURE: egui::Vec2 = egui::vec2(104.0, 68.0);

/// How much larger than [`PICTURE`] a chart is composed before it is scaled
/// into it: an axis keeps its shape and the marks keep their room.
const COMPOSED: f32 = 3.0;

/// How many pictures are held as textures at a time: more than a rail as tall
/// as a large display shows rows.
const SLOTS: usize = 24;

/// The keys the section's two fields hold on to. egui would otherwise take the
/// focus from a field on Esc or Tab before the window sees the key, and
/// [`ChangePane::keys`] reads both.
const HELD: egui::EventFilter = egui::EventFilter {
    tab: true,
    horizontal_arrows: true,
    vertical_arrows: true,
    escape: true,
};

/// What the reader asked for in the section this frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    /// Draw this outcome on the chart.
    Preview(String),
    /// Draw this outcome with the value typed so far.
    PreviewTyped(String, String),
    /// Put the chart back as it is kept.
    PutBack,
    /// Keep this outcome.
    Keep(String),
    /// Keep this outcome with the value typed.
    KeepTyped(String, String),
    /// Close the section.
    Close,
}

/// An outcome waiting for a value.
#[derive(Clone, Debug)]
struct Asking {
    id: String,
    text: String,
    /// Why the value was not taken.
    refused: Option<String>,
}

/// A picture as the canvas host last rastered it.
#[derive(Clone, Copy)]
struct Raster {
    dev: PixelSize,
    dark: bool,
    drawn: u64,
    texture: egui::TextureId,
}

/// One outcome's picture.
struct Held {
    picture: Picture,
    /// Counts every picture landed, so a texture slot knows a new one.
    drawn: u64,
    /// The live chart's picture-store revision when this thumbnail was composed.
    pictures_rev: u64,
}

/// Where the last frame drew the section's controls, for a test to click.
#[derive(Clone, Debug, Default)]
pub struct ChangeDrawn {
    /// The parts, with the rect of each.
    pub parts: Vec<(Part, egui::Rect)>,
    /// The search box.
    pub search: Option<egui::Rect>,
    /// The rows in view: the outcome's id, its label and its rect.
    pub rows: Vec<(String, String, egui::Rect)>,
    /// The field a value is typed in.
    pub field: Option<egui::Rect>,
}

/// What the outcomes listed were read from: a change to any of it reads them
/// again.
struct ReadFrom {
    spec: Spec,
    part: Part,
    lead: Option<AxisPart>,
    /// The layer of the chart the shelf is on, which the outcomes change.
    layer: usize,
}

/// The open Change section.
pub struct ChangePane {
    part: Part,
    /// The part of the axis that was clicked, whose outcomes lead.
    lead: Option<AxisPart>,
    query: String,
    cursor: Option<String>,
    asking: Option<Asking>,
    /// What the chart could become: the part's, or everything while a search
    /// is typed. Read from [`Self::read_from`].
    listed: Vec<Outcome>,
    everything: Vec<Outcome>,
    read_from: Option<ReadFrom>,
    /// The profile of the table the outcomes were read against.
    table: Vec<ColumnProfile>,
    /// Why outcomes that add a Protocol step cannot act on this Protocol (for
    /// example untrusted, restricted, read-only, or no Protocol), or `None`
    /// when steps can be added.
    step_refusal: Option<String>,
    pictures: BTreeMap<String, Held>,
    pictured_in: Mode,
    pictures_revision: u64,
    pictures_asked_at: Option<Instant>,
    picture_batches: u64,
    in_flight: Option<(InFlight, Vec<String>, u64)>,
    generation: u64,
    wanted: Vec<String>,
    slots: Vec<Option<(String, Raster)>>,
    take_focus: bool,
    in_view: bool,
    bring_cursor: bool,
    pointer_was: Option<egui::Pos2>,
    pointed_at: Option<String>,
    asked: Vec<Asked>,
    drawn: ChangeDrawn,
}

/// The id of the search box, which holds the section's keys.
#[must_use]
pub fn search_id() -> egui::Id {
    egui::Id::new("change-section-search")
}

/// The id of the field a value is typed in.
#[must_use]
pub fn field_id() -> egui::Id {
    egui::Id::new("change-section-field")
}

/// Thumbnail inputs for one outcome row in [`ChangePane::make_pictures`].
pub(crate) struct OutcomePictureInput {
    pub(crate) id: String,
    pub(crate) spec: Option<Spec>,
    pub(crate) waiting_step: Option<Box<StepThumbnail>>,
}

impl ChangePane {
    /// The section opened on `part`. `take_focus` gives the search box the
    /// keys, which a press the chart also used for a selection does not.
    #[must_use]
    pub fn new(part: Part, lead: Option<AxisPart>, take_focus: bool) -> Self {
        Self {
            part,
            lead,
            query: String::new(),
            cursor: None,
            asking: None,
            listed: Vec::new(),
            everything: Vec::new(),
            read_from: None,
            table: Vec::new(),
            step_refusal: None,
            pictures: BTreeMap::new(),
            pictured_in: Mode::Light,
            pictures_revision: 0,
            pictures_asked_at: None,
            picture_batches: 0,
            in_flight: None,
            generation: 0,
            wanted: Vec::new(),
            slots: (0..SLOTS).map(|_| None).collect(),
            take_focus,
            in_view: true,
            bring_cursor: false,
            pointer_was: None,
            pointed_at: None,
            asked: Vec::new(),
            drawn: ChangeDrawn::default(),
        }
    }

    /// Turn the open section to `part`, as another click on the chart does.
    pub fn go_to(&mut self, part: Part, lead: Option<AxisPart>, take_focus: bool) {
        self.part = part;
        self.lead = lead;
        self.query.clear();
        self.cursor = None;
        self.asking = None;
        self.take_focus |= take_focus;
        self.in_view = true;
    }

    /// The part the section is on.
    #[must_use]
    pub const fn part(&self) -> Part {
        self.part
    }

    /// The outcome the cursor is on.
    #[must_use]
    pub fn cursor(&self) -> Option<&str> {
        self.cursor.as_deref()
    }

    /// Where the last frame drew the section's controls.
    #[must_use]
    pub const fn drawn(&self) -> &ChangeDrawn {
        &self.drawn
    }

    /// The outcomes the section lists now, top to bottom.
    pub fn shown(&self) -> impl Iterator<Item = &Outcome> {
        let searching = !self.query.trim().is_empty();
        let from = if searching {
            &self.everything
        } else {
            &self.listed
        };
        from.iter()
            .filter(move |o| !searching || o.matches(&self.query))
    }

    /// The outcome called `id`.
    #[must_use]
    pub fn outcome(&self, id: &str) -> Option<&Outcome> {
        self.listed
            .iter()
            .chain(&self.everything)
            .find(|o| o.id == id)
    }

    /// The profile the outcomes were read against.
    #[must_use]
    pub fn table(&self) -> &[ColumnProfile] {
        &self.table
    }

    /// The picture of the outcome called `id`, once it is drawn (a test hook).
    #[must_use]
    pub fn picture_of(&self, id: &str) -> Option<&crate::pipeline::Composed> {
        self.pictures.get(id)?.picture.as_ref().ok()
    }

    /// How many thumbnail composition batches have been started (a test hook).
    #[must_use]
    pub const fn picture_batches_started(&self) -> u64 {
        self.picture_batches
    }

    /// How many outcomes have a picture.
    #[must_use]
    pub fn pictures_ready(&self) -> usize {
        self.pictures.values().filter(|h| h.picture.is_ok()).count()
    }

    /// Whether the list was read from `layer` of `spec` for the part the
    /// section is on.
    #[must_use]
    pub fn reads(&self, spec: &Spec, layer: usize) -> bool {
        self.reads_the_part()
            && self
                .read_from
                .as_ref()
                .is_some_and(|r| r.layer == layer && r.spec == *spec)
    }

    /// Whether the list is of the part the section is on.
    fn reads_the_part(&self) -> bool {
        self.read_from
            .as_ref()
            .is_some_and(|r| r.part == self.part && r.lead == self.lead)
    }

    /// Give the section the keys, on the part and the search it is on. An open
    /// field takes them, brought into view where its row was scrolled away.
    pub fn take_keys(&mut self) {
        self.take_focus = true;
        self.bring_cursor |= self.asking.is_some();
        self.in_view = true;
    }

    /// Let go of the outcome the cursor or an open field is on. Returns whether
    /// there was one.
    fn let_go(&mut self) -> bool {
        let held = self.cursor.take().is_some();
        self.asking.take().is_some() || held
    }

    /// Whether the section was in view in the last frame.
    #[must_use]
    pub const fn in_view(&self) -> bool {
        self.in_view
    }

    /// Say whether the section is in view. Out of view it holds no key, wants
    /// no picture and is on no outcome. Returns whether it was on one.
    pub fn set_in_view(&mut self, ctx: &egui::Context, in_view: bool) -> bool {
        self.in_view = in_view;
        if in_view {
            return false;
        }
        self.take_focus = false;
        self.wanted.clear();
        ctx.memory_mut(|m| {
            m.surrender_focus(search_id());
            m.surrender_focus(field_id());
        });
        self.let_go()
    }

    /// Turn the list to another `layer` of the chart. What the reader was on,
    /// and what was asked for in the last frame, was the old layer's.
    pub fn on_layer(&mut self, layer: usize) {
        if self.read_from.as_ref().is_some_and(|r| r.layer != layer) {
            self.let_go();
            self.asked.retain(|asked| *asked == Asked::Close);
            self.read_from = None;
        }
    }

    /// Take the outcomes read from `layer` of `spec`: the part's own, and
    /// everything for the search. A picture is of the chart it was made from, so
    /// a changed chart's are drawn again.
    pub fn take_outcomes(
        &mut self,
        spec: Spec,
        layer: usize,
        mut listed: Vec<Outcome>,
        everything: Vec<Outcome>,
        table: Vec<ColumnProfile>,
    ) {
        if let Some(lead) = self.lead {
            listed.sort_by_key(|o| !leads(lead, &o.id));
        }
        if self
            .read_from
            .as_ref()
            .is_none_or(|r| r.layer != layer || r.spec != spec)
        {
            self.pictures.clear();
            self.in_flight = None;
        }
        self.read_from = Some(ReadFrom {
            spec,
            part: self.part,
            lead: self.lead,
            layer,
        });
        self.listed = listed;
        self.everything = everything;
        self.table = table;
        let gone = self.cursor.as_ref().is_some_and(|id| !self.shows(id));
        if gone {
            self.cursor = None;
        }
        // A field goes with its row, as when a step back takes it off the list
        // or gives it a name the search does not find, and with it what was
        // typed and drawn.
        let unasked = self
            .asking
            .as_ref()
            .is_some_and(|asking| !self.shows(&asking.id));
        if unasked {
            self.asking = None;
            self.asked.push(Asked::PutBack);
        }
    }

    /// What was asked for since the last call.
    pub fn take_asked(&mut self) -> Vec<Asked> {
        std::mem::take(&mut self.asked)
    }

    /// Say why a typed value was not taken, under its field.
    pub fn refuse(&mut self, why: String) {
        if let Some(asking) = self.asking.as_mut() {
            asking.refused = Some(why);
        }
    }

    /// The value typed was kept: the field closes and the list has the keys.
    pub fn kept(&mut self) {
        self.asking = None;
        self.cursor = None;
        self.take_focus = true;
    }

    /// Close the field a value was typed in, if one is open, as [`Self::kept`]
    /// does.
    pub fn close_field(&mut self) {
        if self.asking.is_some() {
            self.kept();
        }
    }

    /// Whether the section has the keyboard: its search box or its field.
    #[must_use]
    pub fn has_keys(&self, ctx: &egui::Context) -> bool {
        self.take_focus || ctx.memory(|m| m.has_focus(search_id()) || m.has_focus(field_id()))
    }

    /// **Take the keys that move through the section**, ahead of the fields
    /// that hold the keyboard: the arrows, Enter, Esc and Tab. Letters are left
    /// to the field.
    pub fn keys(&mut self, ctx: &egui::Context) {
        if !self.has_keys(ctx) {
            return;
        }
        let pressed = |key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
        let (down, up) = (pressed(egui::Key::ArrowDown), pressed(egui::Key::ArrowUp));
        let (enter, escape) = (pressed(egui::Key::Enter), pressed(egui::Key::Escape));
        // Shift+Tab is read first: a key asked for with no modifiers is also
        // answered by the same key with Shift.
        let back = ctx.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, egui::Key::Tab));
        let tab = pressed(egui::Key::Tab);
        if tab || back {
            // egui moves focus on Tab before any widget runs, so that is
            // withdrawn, as the shelf withdraws it.
            ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        }
        if let Some(asking) = &self.asking {
            if enter {
                self.asked
                    .push(Asked::KeepTyped(asking.id.clone(), asking.text.clone()));
            } else if escape {
                self.asking = None;
                self.take_focus = true;
                self.asked.push(Asked::PutBack);
            }
            return;
        }
        if escape {
            self.asked.push(Asked::Close);
            return;
        }
        if tab || back {
            let at = Part::ALL.iter().position(|p| *p == self.part).unwrap_or(0);
            let step = if back { Part::ALL.len() - 1 } else { 1 };
            self.asked.push(Asked::PutBack);
            self.go_to(Part::ALL[(at + step) % Part::ALL.len()], None, true);
            return;
        }
        if down || up {
            let ids: Vec<String> = self.shown().map(|o| o.id.clone()).collect();
            let at = self
                .cursor
                .as_ref()
                .and_then(|held| ids.iter().position(|id| id == held));
            let next = match (at, down) {
                (None, true) => 0,
                (None, false) => ids.len().saturating_sub(1),
                (Some(i), true) => (i + 1).min(ids.len().saturating_sub(1)),
                (Some(i), false) => i.saturating_sub(1),
            };
            if let Some(id) = ids.get(next).cloned() {
                self.bring_cursor = true;
                self.go_on(id);
            }
        } else if enter {
            // A search with one thing in mind is answered by its first row.
            let id = self
                .cursor
                .clone()
                .or_else(|| (!self.query.trim().is_empty()).then(|| self.first_shown())?);
            if let Some(id) = id {
                self.pick(&id);
            }
        }
    }

    /// Whether the outcome `id` is on the list as it is searched now.
    fn shows(&self, id: &str) -> bool {
        self.shown().any(|o| o.id == id)
    }

    fn first_shown(&self) -> Option<String> {
        self.shown().next().map(|o| o.id.clone())
    }

    /// Update why outcomes that add a Protocol step are greyed out, or `None`
    /// when the current Protocol accepts new steps.
    pub fn set_step_refusal(&mut self, refusal: Option<String>) {
        if self.step_refusal != refusal {
            self.step_refusal = refusal;
            if self.step_refusal.is_none() {
                // Step outcomes previously skipped may now compose pictures.
                let listed = &self.listed;
                let everything = &self.everything;
                self.pictures.retain(|id, _| {
                    !listed
                        .iter()
                        .chain(everything)
                        .find(|o| o.id == *id)
                        .is_some_and(Outcome::adds_step)
                });
            }
        }
    }

    /// Why `outcome` is greyed out and cannot act, or `None` when it is live.
    #[must_use]
    pub fn outcome_refused(&self, outcome: &Outcome) -> Option<&str> {
        if outcome.adds_step() {
            self.step_refusal.as_deref()
        } else {
            None
        }
    }

    /// Put the cursor on `id` and draw it on the chart, or put the chart back
    /// for one that needs a value first or is refused.
    fn go_on(&mut self, id: String) {
        if self.cursor.as_ref() == Some(&id) {
            return;
        }
        let writes = self
            .outcome(&id)
            .is_some_and(|o| o.change().is_some() && self.outcome_refused(o).is_none());
        self.asked.push(if writes {
            Asked::Preview(id.clone())
        } else {
            Asked::PutBack
        });
        self.cursor = Some(id);
    }

    /// Keep `id`, or open its field. A field already open closes, and what was
    /// typed in it comes off the chart. Refused outcomes do nothing.
    fn pick(&mut self, id: &str) {
        if self
            .outcome(id)
            .is_some_and(|o| self.outcome_refused(o).is_some())
        {
            return;
        }
        if self.asking.take().is_some() {
            self.asked.push(Asked::PutBack);
        }
        let asks = self.outcome(id).is_some_and(|o| o.ask().is_some());
        if asks {
            self.cursor = Some(id.to_string());
            self.asking = Some(Asking {
                id: id.to_string(),
                text: String::new(),
                refused: None,
            });
            self.take_focus = true;
            // Its row may be scrolled away, and the field is drawn in it.
            self.bring_cursor = true;
        } else {
            self.asked.push(Asked::Keep(id.to_string()));
        }
    }

    /// The canvas slots the pictures are rastered into, for the sweep that
    /// frees the slots of panes that have gone.
    pub fn raster_keys(&self) -> impl Iterator<Item = PaneKey> + '_ {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.is_some())
            .map(|(i, _)| slot_key(i))
    }

    fn poll(&mut self) {
        let Some((in_flight, ids, batch_rev)) = self.in_flight.as_mut() else {
            return;
        };
        let batch_rev = *batch_rev;
        let mut over = false;
        loop {
            match in_flight.rx.try_recv() {
                Ok(landed) => {
                    in_flight.remaining = in_flight.remaining.saturating_sub(1);
                    if let Some(id) = ids.get(landed.index) {
                        self.generation += 1;
                        self.pictures.insert(
                            id.clone(),
                            Held {
                                picture: landed.picture,
                                drawn: self.generation,
                                pictures_rev: batch_rev,
                            },
                        );
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    over = true;
                    break;
                }
            }
        }
        if over || in_flight.remaining == 0 {
            let asked = self.in_flight.take().map(|(_, ids, _)| ids);
            self.leave_unpictured(asked.unwrap_or_default(), batch_rev);
        }
    }

    /// Record a blank entry for those of `ids` without a picture at
    /// `pictures_rev`, so they are not re-queued on later frames. Any earlier
    /// thumbnail stays drawn.
    fn leave_unpictured(&mut self, ids: Vec<String>, pictures_rev: u64) {
        for id in ids {
            self.pictures
                .entry(id)
                .and_modify(|h| h.pictures_rev = pictures_rev)
                .or_insert_with(|| Held {
                    picture: Err(String::new()),
                    drawn: 0,
                    pictures_rev,
                });
        }
    }

    /// The outcomes in view with no picture at the current picture revision, in
    /// the order they are listed. Empty while a batch for that revision covers them.
    #[must_use]
    pub fn unpictured(&self) -> Vec<String> {
        let making = self
            .in_flight
            .as_ref()
            .filter(|(_, _, rev)| *rev == self.pictures_revision)
            .map(|(_, ids, _)| ids.as_slice());
        let missing: Vec<String> = self
            .wanted
            .iter()
            .filter(|id| {
                self.pictures
                    .get(*id)
                    .is_none_or(|h| h.pictures_rev != self.pictures_revision)
            })
            .cloned()
            .collect();
        let covered = missing
            .iter()
            .all(|id| making.is_some_and(|ids| ids.contains(id)));
        if covered {
            Vec::new()
        } else {
            missing
        }
    }

    /// Advance the target picture revision when the live chart's picture store
    /// owes a redraw (pending pictures have finished or `REDRAW` has elapsed
    /// since the last batch) and no thumbnail batch is currently in flight.
    /// Already-drawn thumbnails stay visible until their replacements land.
    pub fn on_pictures_store(&mut self, store: &PictureStore, ctx: &egui::Context) {
        if self.in_flight.is_some() {
            return;
        }
        let rev = store.revision();
        if rev == self.pictures_revision {
            return;
        }
        match self.pictures_asked_at {
            None => {
                self.pictures_revision = rev;
            }
            Some(since) if store.owes_a_redraw(self.pictures_revision, since) => {
                self.pictures_revision = rev;
            }
            Some(since) => {
                let wait = crate::pictures::REDRAW.saturating_sub(since.elapsed());
                ctx.request_repaint_after(wait);
            }
        }
    }

    /// Ask `worker` for the picture of each of `charts`, in order: of the plots
    /// `placements` names, or the whole page without it, with relative files
    /// under `dir` and landed pictures from `pictures` at `pictures_rev`.
    pub(crate) fn make_pictures(
        &mut self,
        charts: Vec<OutcomePictureInput>,
        (dir, placements, pictures, pictures_rev): (
            Option<PathBuf>,
            Option<Vec<PlotPlacement>>,
            Option<PictureStore>,
            u64,
        ),
        mode: Mode,
        worker: &FourSquareWorker,
        ctx: &egui::Context,
    ) {
        self.pictures_revision = pictures_rev;
        let mut ids = Vec::new();
        let mut jobs = Vec::new();
        let size = PICTURE * COMPOSED;
        for OutcomePictureInput {
            id,
            spec,
            waiting_step,
        } in charts
        {
            let Some(spec) = spec else {
                // Nothing to draw: say so once, and do not ask again.
                self.pictures.insert(
                    id,
                    Held {
                        picture: Err(String::new()),
                        drawn: 0,
                        pictures_rev,
                    },
                );
                continue;
            };
            jobs.push(CellJob {
                index: ids.len(),
                source: PictureOf::Spec {
                    spec: Box::new(spec),
                    dir: dir.clone(),
                    placements: placements.clone(),
                    pictures: pictures.clone(),
                    waiting_step,
                },
                viewport: brightfield_spec::layout::Rect::new(
                    0.0,
                    0.0,
                    f64::from(size.x),
                    f64::from(size.y),
                ),
            });
            ids.push(id);
        }
        if jobs.is_empty() {
            return;
        }
        self.pictures_asked_at = Some(Instant::now());
        // A window with no thread to draw on lists the outcomes in words.
        match worker.compose(self.generation, jobs, mode, ctx) {
            Ok(in_flight) => {
                self.picture_batches += 1;
                self.in_flight = Some((in_flight, ids, pictures_rev));
            }
            Err(_) => self.leave_unpictured(ids, pictures_rev),
        }
    }

    /// Draw the section into `ui`, `room` tall.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        room: f32,
        mode: Mode,
        mut host: Option<&mut EguiCanvasHost>,
    ) {
        if self.pictured_in != mode {
            self.pictured_in = mode;
            self.pictures.clear();
            self.in_flight = None;
        }
        self.poll();
        self.drawn = ChangeDrawn::default();
        let sem = semantic(mode.is_dark());
        let top = ui.cursor().min.y;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = spacing::SPACE_2;
            for part in Part::ALL {
                let words = egui::RichText::new(short_name(part)).font(ui_font());
                let chip = ui.selectable_label(part == self.part, words);
                self.drawn.parts.push((part, chip.rect));
                if chip.clicked() && part != self.part {
                    self.asked.push(Asked::PutBack);
                    self.go_to(part, None, true);
                }
            }
        });
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.query)
                .id(search_id())
                .desired_width(f32::INFINITY)
                .font(ui_font())
                .hint_text("Search everything you can change"),
        );
        hold_keys(&search);
        self.drawn.search = Some(search.rect);
        // A field left for the search closes: Enter and the arrows are the
        // search's, and its row may no longer be listed.
        if search.changed() || (search.gained_focus() && self.asking.is_some()) {
            self.let_go();
            self.asked.push(Asked::PutBack);
        }
        if self.take_focus && self.asking.is_none() {
            search.request_focus();
            self.take_focus = false;
        }
        let left = (room - (ui.cursor().min.y - top)).max(0.0);
        let rows: Vec<Outcome> = self.shown().cloned().collect();
        if rows.is_empty() {
            ui.label(
                egui::RichText::new("Nothing matches. Try another word.")
                    .font(ui_font())
                    .color(chrome::colour(sem.text.muted)),
            );
        }
        let mut wanted = Vec::new();
        let mut pointed = None;
        let bringing = self.bring_cursor;
        egui::ScrollArea::vertical()
            .id_salt(("change-section", self.part, self.query.is_empty()))
            .max_height(left)
            .min_scrolled_height(0.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for outcome in &rows {
                    let row = self.row(ui, outcome, mode, host.as_deref_mut(), wanted.len());
                    let Some(response) = row else {
                        continue;
                    };
                    wanted.push(outcome.id.clone());
                    if response.hovered() {
                        pointed = Some(outcome.id.clone());
                    }
                    if response.clicked() {
                        self.pick(&outcome.id);
                    }
                }
            });
        self.wanted = wanted;
        // With no room for the list there is no field to give the keys to.
        if left <= 0.0 && self.asking.is_some() {
            self.take_focus = false;
        }
        // A field opened by a click in this frame is brought into view and
        // given the keys in the next. One a frame has tried to bring is left to
        // the list's own scrolling, which asks for its frames.
        let opened = self.bring_cursor && !bringing;
        self.bring_cursor = opened;
        // The pointer takes the cursor when it moves, and not when the list
        // scrolls under it for the arrows.
        let at = ui.ctx().pointer_hover_pos();
        let moved = at != self.pointer_was;
        self.pointer_was = at;
        if moved && self.asking.is_none() && pointed != self.pointed_at {
            match &pointed {
                Some(id) => self.go_on(id.clone()),
                None if self.cursor == self.pointed_at => {
                    self.cursor = None;
                    self.asked.push(Asked::PutBack);
                }
                None => {}
            }
        }
        if moved {
            self.pointed_at = pointed;
        }
        // The window acts on what was asked for, reads the outcomes and starts
        // the pictures ahead of this in a frame, so each waits for the next.
        if !self.asked.is_empty()
            || (self.take_focus && (self.asking.is_none() || opened))
            || !self.reads_the_part()
            || !self.unpictured().is_empty()
        {
            ui.ctx().request_repaint();
        }
    }

    /// Draw one row, its picture beside its words, or keep its room where it is
    /// scrolled out of view, in which case there is no response.
    fn row(
        &mut self,
        ui: &mut egui::Ui,
        outcome: &Outcome,
        mode: Mode,
        host: Option<&mut EguiCanvasHost>,
        slot: usize,
    ) -> Option<egui::Response> {
        let sem = semantic(mode.is_dark());
        let asking = self.asking.as_ref().is_some_and(|a| a.id == outcome.id);
        let refused = self.outcome_refused(outcome).map(str::to_string);
        let subline = refused
            .as_deref()
            .or_else(|| outcome.step_note())
            .map(str::to_string);
        let pictured = outcome.change().is_some() && refused.is_none();
        let words_left = if pictured {
            PICTURE.x + spacing::SPACE_4
        } else {
            0.0
        };
        let width = ui.available_width();
        let label_colour = if refused.is_some() {
            chrome::colour(sem.text.muted)
        } else {
            chrome::colour(sem.text.primary)
        };
        let mut job = egui::text::LayoutJob::default();
        job.wrap.max_width = (width - words_left - spacing::SPACE_4).max(1.0);
        job.append(
            &outcome.label,
            0.0,
            egui::TextFormat::simple(ui_font(), label_colour),
        );
        if let Some(note) = &subline {
            job.append(
                &format!("\n{note}"),
                0.0,
                egui::TextFormat::simple(
                    egui::FontId::proportional(11.0),
                    chrome::colour(sem.text.muted),
                ),
            );
        }
        let galley = ui.painter().layout_job(job);
        let words = galley.size().y + 2.0 * spacing::SPACE_3;
        let height = if pictured {
            words.max(PICTURE.y + spacing::SPACE_2)
        } else {
            words
        };
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                refused.is_none(),
                outcome.label.clone(),
            )
        });
        let on = self.cursor.as_ref() == Some(&outcome.id);
        if (on || asking) && self.bring_cursor {
            ui.scroll_to_rect(rect, None);
        }
        if !ui.is_rect_visible(rect) {
            return None;
        }
        self.drawn
            .rows
            .push((outcome.id.clone(), outcome.label.clone(), rect));
        if on {
            ui.painter().rect_filled(
                rect,
                meridian_design::radius::CONTROL,
                chrome::colour(sem.surfaces.sunken),
            );
        }
        if pictured {
            let frame = egui::Rect::from_min_size(
                egui::pos2(rect.min.x, rect.center().y - PICTURE.y / 2.0),
                PICTURE,
            );
            self.picture(ui, frame, &outcome.id, mode, host, slot);
        }
        ui.painter().galley(
            egui::pos2(
                rect.min.x + words_left + spacing::SPACE_2,
                rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            label_colour,
        );
        if asking {
            self.field(ui, outcome, mode);
        }
        if refused.is_some() {
            Some(response)
        } else {
            Some(response.on_hover_cursor(egui::CursorIcon::PointingHand))
        }
    }

    /// The field under a row that needs a value.
    fn field(&mut self, ui: &mut egui::Ui, outcome: &Outcome, mode: Mode) {
        let Some(asking) = self.asking.as_mut() else {
            return;
        };
        let hint = outcome.ask().map_or("", crate::outcomes::Ask::hint);
        let field = ui.add(
            egui::TextEdit::singleline(&mut asking.text)
                .id(field_id())
                .desired_width(f32::INFINITY)
                .font(ui_font())
                .hint_text(hint),
        );
        hold_keys(&field);
        self.drawn.field = Some(field.rect);
        if self.take_focus {
            field.request_focus();
            field.scroll_to_me(None);
            self.take_focus = false;
        }
        if field.changed() {
            asking.refused = None;
            self.asked
                .push(Asked::PreviewTyped(asking.id.clone(), asking.text.clone()));
        }
        if let Some(why) = &asking.refused {
            let sem = semantic(mode.is_dark());
            ui.label(
                egui::RichText::new(why)
                    .font(ui_font())
                    .color(chrome::colour(sem.text.secondary)),
            );
        }
    }

    /// Draw `id`'s picture into `frame`, through texture slot `slot`.
    fn picture(
        &mut self,
        ui: &egui::Ui,
        frame: egui::Rect,
        id: &str,
        mode: Mode,
        host: Option<&mut EguiCanvasHost>,
        slot: usize,
    ) {
        let sem = semantic(mode.is_dark());
        ui.painter().rect_stroke(
            frame,
            meridian_design::radius::CONTROL,
            egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
            egui::StrokeKind::Inside,
        );
        let Some(Held {
            picture: Ok(composed),
            drawn,
            ..
        }) = self.pictures.get(id)
        else {
            return;
        };
        let (Some(host), true) = (host, slot < SLOTS) else {
            return;
        };
        let ppp = ui.ctx().pixels_per_point();
        let made = egui::vec2(composed.width.max(1) as f32, composed.height.max(1) as f32);
        let fit = (frame.width() / made.x).min(frame.height() / made.y);
        let size = made * fit;
        let dev = PixelSize {
            width: (size.x * ppp).round().max(1.0) as u32,
            height: (size.y * ppp).round().max(1.0) as u32,
        };
        let held = self.slots[slot]
            .as_ref()
            .filter(|(of, r)| {
                of == id && r.dev == dev && r.dark == mode.is_dark() && r.drawn == *drawn
            })
            .map(|(_, r)| *r);
        let raster = held.unwrap_or_else(|| {
            let mut scaled = vello::Scene::new();
            scaled.append(
                &composed.scene,
                Some(kurbo::Affine::scale(f64::from(fit * ppp))),
            );
            let texture = host.present_keyed(
                slot_key(slot),
                &scaled,
                dev,
                Color::from_token(sem.surfaces.raised),
            );
            Raster {
                dev,
                dark: mode.is_dark(),
                drawn: *drawn,
                texture,
            }
        });
        self.slots[slot] = Some((id.to_string(), raster));
        ui.painter().image(
            raster.texture,
            egui::Rect::from_center_size(frame.center(), size),
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    }
}

/// Keep [`HELD`]'s keys for `field` while it has the focus. The field sets its
/// own filter as it draws, so this is said after it.
pub(crate) fn hold_keys(field: &egui::Response) {
    if field.has_focus() {
        field
            .ctx
            .memory_mut(|m| m.set_focus_lock_filter(field.id, HELD));
    }
}

/// A part's name in the row of parts, where there is little room.
const fn short_name(part: Part) -> &'static str {
    match part {
        Part::Marks => "Marks",
        Part::X => "X axis",
        Part::Y => "Y axis",
        Part::Legend => "Legend",
        Part::Title => "Title",
        Part::Space => "Chart",
    }
}

/// Whether the outcome called `id` is one a click on `part` of an axis is
/// likely for: its title's words, its labels' format and count, or where its
/// line starts and ends.
fn leads(part: AxisPart, id: &str) -> bool {
    let name = id.split_once('-').map_or(id, |(_, name)| name);
    match part {
        AxisPart::Title => name == "title" || name.starts_with("column-"),
        AxisPart::Labels => {
            name.starts_with("format-") || name.starts_with("ticks-") || id == "turn"
        }
        AxisPart::Line => matches!(name, "zero" | "fit" | "ends" | "log" | "linear" | "reverse"),
    }
}

/// The canvas slot of the picture at `index`.
fn slot_key(index: usize) -> PaneKey {
    const KEYS: [&str; SLOTS] = [
        "change-0",
        "change-1",
        "change-2",
        "change-3",
        "change-4",
        "change-5",
        "change-6",
        "change-7",
        "change-8",
        "change-9",
        "change-10",
        "change-11",
        "change-12",
        "change-13",
        "change-14",
        "change-15",
        "change-16",
        "change-17",
        "change-18",
        "change-19",
        "change-20",
        "change-21",
        "change-22",
        "change-23",
    ];
    PaneKey::new(ItemId::new(KEYS[index]))
}
