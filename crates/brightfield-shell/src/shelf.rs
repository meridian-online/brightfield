//! The shelf band: one cell for the mark and one for each channel the mark
//! takes, naming the column on it and the key that reaches it.
//!
//! **The cells come from the channels the plot's mark takes** (mark, x, y and
//! fill), and not from the chart kind's slots, whose roles on the generated map
//! are `lon` and `lat`. So the band reads the same over the map and over the dot
//! plot the map becomes when x takes a column that is not a coordinate:
//! [`ShelfChannels::of_plot`] reads a plot, and
//! `the_band_reads_the_same_over_the_map_and_over_the_dot_plot_it_becomes`
//! holds both.
//!
//! **This module draws the band and answers it; it does not place it.** A
//! caller hands [`ShelfBand::show`] a `Ui` the band's width and gets back the
//! rectangles it drew and whether a cell was clicked. The window carves the
//! band's [`BAND_HEIGHT`] out of a pane and routes keys to
//! [`ShelfBand::feed_events`] while the shelf holds focus.
//!
//! # What a cell says
//!
//! Its key as a keycap, the channel's name as a word over the column's name
//! (or the mark's name on the mark cell), and a chevron on the word's line
//! promising the list that opens under the cell. The word *preview* stands beside
//! the word while the column or mark is a preview, and a channel with no column reads
//! *add a column*. A column's name longer than the room it has ends in an ellipsis,
//! and the cell keeps its width, which [`channel::cell_widths`] takes from the
//! band's width alone.
//!
//! **A cell marks what is set on its channel.** A dot follows the word while any
//! one of the channel's settings rows is the analyst's, and the scale's name
//! follows it (`x axis · log`) while the scale is not linear: log or symlog, or
//! the band and time that an axis of names or of dates draws, which leave no
//! dot since they are brightfield's own. The band is handed
//! the rows by [`ShelfBand::set_settings`]; a band handed none, and a plot that
//! sets nothing, draw the cell as it was drawn before there were marks.
//!
//! # Colour
//!
//! Each cell's ground is its channel's hue at the design system's tint
//! strength, and the open cell adds a bar in that hue along its foot. Every label
//! is in a text ink: a hue marks a kind of data, and a hue on the lettering
//! would be a second mark for the same thing. Which hue a channel takes is
//! [`channel::hue`]'s.
//!
//! # Keys
//!
//! The keys are the registry's, in its Shelf context: `m` `x` `y` `c` go to a
//! cell, `h` `l` (and the arrows) move to the cell beside and stop at the
//! mark's cell on the left and at colour on the right, `Tab` turns the list of x,
//! y or colour between its columns, its settings and what is set on the chart,
//! and `Esc` leaves the open cell.
//! The keycap a cell prints is read from the registry's binding for
//! the verb that goes to it, so a key moved there moves on the band.
//! `the_cell_keys_printed_on_the_band_are_the_registrys` holds it. The list of
//! columns that opens under a cell, its query, `j` `k` and `Enter` belong to
//! the list, and the band returns `false` for them, as
//! `a_key_with_a_modifier_and_the_lists_keys_are_not_the_bands` holds.
//!
//! # A value brightfield cannot draw
//!
//! A row the file sets to a value brightfield cannot draw, or that does not
//! apply to the axis as it is drawn, carries the warning triangle in the dot's
//! place, and so does its channel's cell. `yScale: sqrt` reads `sqrt` in full
//! ink, set, and the foot says the axis draws linear; `yZero: true` on a log axis
//! stays muted with its reason and takes the triangle too. Putting the value or
//! the scale back takes both marks away ([`SettingRow::warns`]).
//!
//! # Colour's settings
//!
//! Colour's head rows are scheme, scale, legend and reverse; domain, pivot and
//! steps are reached by typing their names. Each row reads auto until it is set
//! and carries a dot once it is, and a reset (`⌫`, or a click on the dot) puts
//! it back. A row that does not apply is drawn muted with its reason, and with
//! nothing on colour every row but scheme and reverse is muted and writes
//! nothing.
//!
//! **Where brightfield's default differs from Mosaic's, the file names it.**
//! Choosing diverging writes the pivot and choosing steps writes the count at
//! once, because Mosaic's pivot is 0 and its steps are rounded thresholds; a
//! reset on pivot or steps writes the auto value back rather than taking the
//! key out. A row tells a set value from the default by comparing values at
//! the precision it displays. The auto pivot is zero where the column crosses
//! zero and its median otherwise, read from the table's load-time profile so
//! it does not move under a sweep.
//!
//! The scheme is picked by eye from a strip of ramps. On diverging the auto
//! scheme is brightfield's blue-red pair, written as a `colorRange` of its
//! light theme's three stops since Mosaic has no scheme of that name
//! (DEV-0009). An analyst's own `colorRange` is drawn in place of any scheme,
//! reads as *custom*, and no automatic write removes it.
//!
//! The domain row steps between auto and fixed (`colorDomain: Fixed`, read as
//! a pin, DEV-0016) and takes two typed ends. Putting a different column on
//! colour takes out a set domain, writes a diverging pivot again for the new
//! column, and, for a column of names, takes out the scale the shelf wrote for
//! a ramp. A scale or domain the shelf does not offer, such as `symlog` or a
//! `$param`, reads on its row as the file's, set and muted, and the row writes
//! nothing over it.
//!
//! The legend row places the legend at the right (a legend item in the plot),
//! below it (a `vconcat` of the plot and a `legend: color`), or nowhere, and
//! reads the placement the file holds; a file with no legend node draws none.
//! While colour's list is open, a ring in colour's hue is drawn round the
//! legend, cut back so it stays out of the plot's data area. The legend is a
//! block, so it gets a ring where an axis gets a bar.

use std::sync::OnceLock;

use brightfield_keys::dispatch::{resolution_table, DispatchContext, ResolutionTable};
use brightfield_keys::registry::{keymap_bindings, registry, BindingContext};
use brightfield_render::axis::{axis_kind, tick_count_applies, top_tick_text, AxisKind};
use brightfield_render::channel::Channel;
use brightfield_render::past_ends::{grouped as grouped_count, EndCounts, PastEnds};
use brightfield_render::scale::{log_ends_refused, ramp_at, Scale, ScaleSet, SequentialScheme};
use brightfield_render::scene::{
    axis_ends_apply, axis_keys_apply, axis_reverse_applies, colour_reverse_applies,
};
use brightfield_spec::ast::{Mark, ParamNode, PlotNode, Spec, SpecValue, ValueOrParamRef};
use brightfield_spec::edit::colour_legend_placement;
use brightfield_spec::layout::{
    colour_domain, read_colour_scale, read_plot_scales_in, read_tick_format, resolve_axis_ends,
    resolve_axis_reverse, resolve_axis_titles, resolve_colour_pivot, resolve_colour_range,
    resolve_colour_reverse, resolve_colour_scale_diverging, resolve_colour_scale_quantize,
    resolve_colour_scheme_name, resolve_colour_steps, resolve_grid_lines, resolve_tick_counts,
    tick_count_target, AxisTitle, ColourDomain, ColourScaleReading, ScaleReading, ScaleType,
    TickFormatReading, DEFAULT_COLOUR_STEPS, DEFAULT_TICK_COUNT, MAX_COLOUR_STEPS, MAX_TICK_COUNT,
};
use brightfield_spec::layout::{read_domains_in, DomainReading};
use brightfield_spec::number_format::NumberFormat;
use brightfield_spec::vocab::{is_colour_literal, MarkKind};
use brightfield_workbench::channel::{self, ShelfChannel, BAND_HEIGHT};
use brightfield_workbench::chrome;
use meridian_design::{control, radius, semantic, spacing, typography, Elevation};
use meridian_egui::{icons, key_chip};

use brightfield_engine::ColumnMoments;

use crate::column_header::{column_header_frame, draw_rug_in, GridDensity, RugDrawn};
use crate::design::Mode;
use crate::protocol::{caption, caption_font, ui_font};
use crate::shelf_edit::{column_of, marks_of, primary_mark, reads_selection};
pub use crate::shelf_edit::{default_marks, offer_marks, ListMark, UNIMPLEMENTED_MARK_REASON};
use crate::text_ink::{self, TwoEndedRow};

/// What a channel with no column reads.
pub const ADD_A_COLUMN: &str = "add a column";

/// The word that stands beside a column being previewed.
pub const PREVIEW: &str = "preview";

/// What a channel bound to something other than a plain column reads: an
/// aggregate, a transform, an expression or a param.
pub const AN_EXPRESSION: &str = "an expression";

/// The channel a colour column is bound through, as a spec writes it.
const COLOUR_KEY: &str = "fill";

/// The room a cell keeps between its edge and its contents.
const PAD: f32 = spacing::SPACE_4;

/// The gap between a cell's keycap and its words.
const KEY_GAP: f32 = spacing::SPACE_3;

/// The gap between the channel's word and the one above the column's name.
const LINE_GAP: f32 = spacing::SPACE_1;

/// The inset of the hairline between two cells from the band's top and foot.
const RULE_INSET: f32 = spacing::SPACE_4;

/// What one channel of the plot's mark is bound to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Binding {
    /// The mark binds nothing to the channel.
    Unset,
    /// A plain column, by name.
    Column(String),
    /// Something that is not a plain column: an aggregate, a transform, an
    /// expression or a param.
    Expression,
}

/// What the plot's mark takes on each of the band's channels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShelfChannels {
    /// The mark's kind, as a spec writes it: `dot`.
    pub mark: String,
    /// What x is bound to.
    pub x: Binding,
    /// What y is bound to.
    pub y: Binding,
    /// What colour, written `fill`, is bound to.
    pub colour: Binding,
}

impl ShelfChannels {
    /// The channels `plot`'s marks take, or `None` when it has no mark.
    ///
    /// The mark is the kind of the first mark that binds x or y, or of the
    /// first mark when none does, so a map's countries drawn behind its points
    /// do not name the map's mark. x and y are read from the first mark
    /// that binds them, as [`crate::shelf_edit::put_column`] moves each mark
    /// that binds the channel. Colour is read where
    /// [`crate::shelf_edit::put_colour`] writes it: the first mark that reads
    /// through a selection, or the first mark when no mark does, so the map's
    /// ghost layer, which takes a literal ink and no column, is not the layer
    /// the cell reads: `colour_is_read_from_the_layer_the_shelf_writes_it_on`.
    #[must_use]
    pub fn of_plot(plot: &PlotNode) -> Option<Self> {
        let marks = marks_of(plot);
        let first = marks.first()?;
        let bound = |channel: &str, among: &[&Mark]| {
            among
                .iter()
                .find(|m| m.options.contains_key(channel))
                .map_or(Binding::Unset, |m| binding(m, channel))
        };
        let highlighted: Vec<&Mark> = marks
            .iter()
            .copied()
            .filter(|m| reads_selection(m))
            .collect();
        let painted: &[&Mark] = if highlighted.is_empty() {
            &marks[..1]
        } else {
            &highlighted
        };
        let positioned = primary_mark(plot).unwrap_or(first);
        Some(Self {
            mark: positioned.kind.wire_name().to_string(),
            x: bound("x", &marks),
            y: bound("y", &marks),
            colour: bound(COLOUR_KEY, painted),
        })
    }

    /// What `channel`'s cell names, as the band words it with no preview up:
    /// the mark's kind, the column, [`AN_EXPRESSION`], or [`ADD_A_COLUMN`] for
    /// a channel the mark leaves unbound. The second value says the channel is
    /// empty.
    #[must_use]
    pub fn says(&self, channel: ShelfChannel) -> (String, bool) {
        match self.binding(channel) {
            None => (self.mark.clone(), false),
            Some(Binding::Column(name)) => (name.clone(), false),
            Some(Binding::Expression) => (AN_EXPRESSION.to_string(), false),
            Some(Binding::Unset) => (ADD_A_COLUMN.to_string(), true),
        }
    }

    /// What `channel` is bound to. The mark's cell holds the mark's kind and
    /// not a column, so it has no binding.
    fn binding(&self, channel: ShelfChannel) -> Option<&Binding> {
        match channel {
            ShelfChannel::Mark => None,
            ShelfChannel::X => Some(&self.x),
            ShelfChannel::Y => Some(&self.y),
            ShelfChannel::Colour => Some(&self.colour),
        }
    }
}

/// How `mark` binds `channel`: a plain column name, or something else.
///
/// **A colour written as a literal is no column.** The spec language writes
/// `fill: steelblue` and `fill: weather` in one slot, and the string decides
/// which: the renderer binds a literal as the mark's constant ink and anything
/// else as a column. The map's ghost layer carries one, so reading it as a
/// column would put a hex code in the colour cell. The cell reads as empty, as
/// a channel with no column does.
fn binding(mark: &Mark, channel: &str) -> Binding {
    match column_of(mark, channel) {
        Some(name) if channel == COLOUR_KEY && is_colour_literal(name) => Binding::Unset,
        Some(name) => Binding::Column(name.to_string()),
        None => match mark.options.get(channel) {
            None | Some(ValueOrParamRef::Value(SpecValue::Null)) => Binding::Unset,
            Some(_) => Binding::Expression,
        },
    }
}

/// What a band drew in one frame.
#[derive(Clone, Debug)]
pub struct BandDrawn {
    /// The whole band.
    pub rect: egui::Rect,
    /// Each cell, in [`ShelfChannel::ALL`] order.
    pub cells: [egui::Rect; 4],
    /// The cell a click landed on this frame, which is also the cell now open.
    pub clicked: Option<ShelfChannel>,
    /// Where each cell drew the warning triangle, in [`ShelfChannel::ALL`]
    /// order: on a cell one of whose rows warns, where its word leaves the room.
    pub warnings: [Option<egui::Rect>; 4],
}

/// The band's state: what the plot's mark takes, which cell is open and which
/// column is being previewed.
#[derive(Clone, Debug)]
pub struct ShelfBand {
    /// The verbs a key performed since the window last took them.
    keys_answered: Vec<&'static str>,
    channels: ShelfChannels,
    active: Option<ShelfChannel>,
    preview: Option<(ShelfChannel, String)>,
    /// What the axes' and colour's settings read, which a cell marks: a dot while
    /// any of its channel's rows is set, and the scale's name while it is not
    /// linear.
    settings: ChannelSettings,
}

impl ShelfBand {
    /// A band over `channels` with no cell open.
    #[must_use]
    pub fn new(channels: ShelfChannels) -> Self {
        Self {
            keys_answered: Vec::new(),
            channels,
            active: None,
            preview: None,
            settings: ChannelSettings::default(),
        }
    }

    /// Hand the band what the settings of x, y and colour read, as the plot's spec
    /// changes.
    /// A band handed none, or a plot that sets nothing, draws its cells with no
    /// mark on them.
    pub fn set_settings(&mut self, settings: ChannelSettings) {
        self.settings = settings;
    }

    /// What the plot's mark takes, as the band says it.
    #[must_use]
    pub fn channels(&self) -> &ShelfChannels {
        &self.channels
    }

    /// Replace what the plot's mark takes, as the plot's spec changes, and keep
    /// the open cell and the preview where they are.
    pub fn set_channels(&mut self, channels: ShelfChannels) {
        self.channels = channels;
    }

    /// The open cell, if any.
    #[must_use]
    pub fn active(&self) -> Option<ShelfChannel> {
        self.active
    }

    /// The column being previewed, and the channel it is previewed on.
    #[must_use]
    pub fn preview(&self) -> Option<(ShelfChannel, &str)> {
        self.preview.as_ref().map(|(c, name)| (*c, name.as_str()))
    }

    /// Open `channel`'s cell. A preview belongs to the cell it was made in, so
    /// opening another cell drops it.
    pub fn activate(&mut self, channel: ShelfChannel) {
        if self.active != Some(channel) {
            self.preview = None;
        }
        self.active = Some(channel);
    }

    /// Leave the open cell, and the preview made in it.
    pub fn leave(&mut self) {
        self.active = None;
        self.preview = None;
    }

    /// Show `column` on `channel`'s cell as a preview: its name, with the word
    /// *preview* beside it, until the preview is dropped or the cell is left.
    pub fn set_preview(&mut self, channel: ShelfChannel, column: impl Into<String>) {
        self.preview = Some((channel, column.into()));
    }

    /// Drop the preview and show what the plot's mark takes.
    pub fn clear_preview(&mut self) {
        self.preview = None;
    }

    /// Answer the registry's Shelf-context verb `verb`, and say whether the band
    /// answers it.
    ///
    /// The four `go-to-…-cell` verbs open a cell. `move-shelf-left` and
    /// `move-shelf-right` open the cell beside the open one, and stop at the
    /// mark's cell and at colour; with no cell open they open none.
    /// `back-out-of-shelf` leaves the open cell. The list's verbs are not the
    /// band's and return `false`.
    ///
    /// `Esc` here takes the band back in one step. The steps the list adds
    /// (a value not kept, then the query, then the list) are the list's to take
    /// before the key reaches the band.
    pub fn dispatch(&mut self, verb: &str) -> bool {
        match verb {
            "go-to-mark-cell" => self.activate(ShelfChannel::Mark),
            "go-to-x-cell" => self.activate(ShelfChannel::X),
            "go-to-y-cell" => self.activate(ShelfChannel::Y),
            "go-to-colour-cell" => self.activate(ShelfChannel::Colour),
            "move-shelf-left" => self.step(-1),
            "move-shelf-right" => self.step(1),
            "back-out-of-shelf" => self.leave(),
            _ => return false,
        }
        true
    }

    /// Open the cell `by` places from the open one, where there is one.
    fn step(&mut self, by: isize) {
        let Some(open) = self.active else { return };
        let to = open.index().checked_add_signed(by);
        if let Some(next) = to.and_then(|i| ShelfChannel::ALL.get(i)) {
            self.activate(*next);
        }
    }

    /// Answer a key press in the Shelf context, and say whether the band
    /// answers it.
    ///
    /// The key is resolved through the registry's dispatch table, in the
    /// context where a shelf holds focus, to the verbs bound to it there. A key
    /// with a modifier held, and a key the Shelf context does not bind to a verb
    /// the band answers, return `false`.
    pub fn press(&mut self, key: egui::Key, modifiers: egui::Modifiers) -> bool {
        if !modifiers.is_none() {
            return false;
        }
        let Some(token) = key_token(key) else {
            return false;
        };
        let answered = shelf_keys()
            .resolves(token, DispatchContext::ShelfFocused)
            .into_iter()
            .find(|verb| self.dispatch(verb));
        self.keys_answered.extend(answered);
        answered.is_some()
    }

    /// The verbs a key performed on the band since this was last called.
    pub fn take_keys_answered(&mut self) -> Vec<&'static str> {
        std::mem::take(&mut self.keys_answered)
    }

    /// [`ShelfBand::press`] for each key press among `events`, in order, and
    /// whether the band answered any.
    pub fn feed_events(&mut self, events: &[egui::Event]) -> bool {
        let mut answered = false;
        for event in events {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            {
                answered |= self.press(*key, *modifiers);
            }
        }
        answered
    }

    /// What `channel`'s cell says: the word over the column, the column (or what
    /// stands for none), whether the column is a preview and whether the
    /// channel holds no column.
    fn words(&self, channel: ShelfChannel) -> CellWords {
        let word = channel.word();
        let rows = self.settings.rows(channel);
        let set = rows.iter().any(|row| row.set);
        let warns = rows.iter().any(SettingRow::warns);
        let scale = rows
            .iter()
            .find(|row| row.name == SCALE_ROW && row.value != ScaleType::Linear.wire_name())
            .map(|row| row.value.clone());
        if let Some((on, column)) = &self.preview {
            if *on == channel {
                return CellWords {
                    word,
                    value: column.clone(),
                    previewed: true,
                    empty: false,
                    set,
                    warns,
                    scale,
                };
            }
        }
        let (value, empty) = self.channels.says(channel);
        CellWords {
            word,
            value,
            previewed: false,
            empty,
            set,
            warns,
            scale,
        }
    }

    /// Draw the band into `ui`, which it takes the whole width of, and answer a
    /// click on a cell by opening it.
    ///
    /// The band is [`BAND_HEIGHT`] high and its cells are
    /// [`channel::cell_widths`] wide. The Meridian theme has to be applied to
    /// `ui`'s context, for the keycap's tokens and the faces.
    pub fn show(&mut self, ui: &mut egui::Ui, mode: Mode) -> BandDrawn {
        let sem = semantic(mode.is_dark());
        let (band, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), BAND_HEIGHT),
            egui::Sense::hover(),
        );
        let widths = channel::cell_widths(band.width());
        let mut left = band.left();
        let mut cells = [band; 4];
        for (slot, width) in cells.iter_mut().zip(widths) {
            *slot = egui::Rect::from_min_max(
                egui::pos2(left, band.top()),
                egui::pos2(left + width, band.bottom()),
            );
            left += width;
        }

        let painter = ui.painter().clone();
        painter.rect_filled(band, 0.0, chrome::colour(sem.surfaces.header));

        let mut clicked = None;
        let mut warnings = [None; 4];
        for channel in ShelfChannel::ALL {
            let cell = cells[channel.index()];
            let response = ui.interact(
                cell,
                ui.id().with(("shelf-cell", channel.index())),
                egui::Sense::click(),
            );
            let words = self.words(channel);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    true,
                    format!("{}: {}", words.word, words.value),
                )
            });
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if response.clicked() {
                clicked = Some(channel);
            }

            if response.hovered() {
                painter.rect_filled(cell, 0.0, chrome::colour(sem.rows.hover_background));
            }
            painter.rect_filled(cell, 0.0, chrome::colour(channel::tint(channel, mode)));
            if channel.index() > 0 {
                painter.line_segment(
                    [
                        egui::pos2(cell.left(), band.top() + RULE_INSET),
                        egui::pos2(cell.left(), band.bottom() - RULE_INSET),
                    ],
                    egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
                );
            }
            warnings[channel.index()] = paint_words(ui, &painter, cell, channel, &words, mode);
        }

        // The hairline under the band, and over it the bar of the open cell, so
        // the bar is the last thing drawn at the foot.
        painter.line_segment(
            [
                egui::pos2(band.left(), band.bottom() - 0.5),
                egui::pos2(band.right(), band.bottom() - 0.5),
            ],
            egui::Stroke::new(1.0, chrome::colour(sem.borders.divider)),
        );
        if let Some(channel) = clicked {
            self.activate(channel);
        }
        if let Some(open) = self.active {
            let cell = cells[open.index()];
            let bar = egui::Rect::from_min_max(
                egui::pos2(cell.left(), cell.bottom() - control::TAB_BAR_WIDTH),
                cell.right_bottom(),
            );
            painter.rect_filled(bar, 0.0, chrome::colour(channel::hue(open, mode)));
        }

        BandDrawn {
            rect: band,
            cells,
            clicked,
            warnings,
        }
    }
}

/// What one cell says.
struct CellWords {
    word: &'static str,
    value: String,
    previewed: bool,
    empty: bool,
    /// Whether any of the channel's settings rows is the analyst's, which the
    /// cell marks with a dot after its word.
    set: bool,
    /// Whether any of the channel's settings rows warns, which the cell marks
    /// with the warning triangle in the dot's place.
    warns: bool,
    /// The scale's name, where the channel's scale is not linear, which the cell
    /// reads after its word.
    scale: Option<String>,
}

/// Paint one cell's contents: the keycap, the channel's word over the column's
/// or mark's name, the chevron on the word's line and, where it fits, *preview*. The word
/// reads `x · log` while the scale is not linear, and a dot follows it while a
/// value of the channel is set, or the warning triangle while one of its rows
/// warns. Answers where the triangle was drawn.
fn paint_words(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    cell: egui::Rect,
    channel: ShelfChannel,
    words: &CellWords,
    mode: Mode,
) -> Option<egui::Rect> {
    let sem = semantic(mode.is_dark());
    let muted = chrome::colour(sem.text.muted);
    let value_ink = chrome::colour(if words.empty {
        sem.text.muted
    } else if words.previewed {
        sem.text.secondary
    } else {
        sem.text.primary
    });

    // The keycap, centred on the band's midline.
    let inner = egui::Rect::from_min_max(
        egui::pos2(cell.left() + PAD, cell.top()),
        egui::pos2(cell.right() - PAD, cell.bottom()),
    );
    let mut keycap = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let chip = key_chip(&mut keycap, cell_key(channel)).rect;
    let text_left = chip.right() + KEY_GAP;

    let label_font = egui::FontId::monospace(typography::UI_SIZE - 2.5);
    let value_font = ui_font();
    let probe = |font: &egui::FontId| {
        painter
            .layout_no_wrap("x".to_owned(), font.clone(), muted)
            .size()
            .y
    };
    let (label_h, value_h) = (probe(&label_font), probe(&value_font));
    let block_top = cell.center().y - (label_h + LINE_GAP + value_h) / 2.0;
    let label_cy = block_top + label_h / 2.0;

    // The chevron, on the word's line at the cell's trailing edge.
    let chevron = egui::Rect::from_center_size(
        egui::pos2(cell.right() - PAD - control::ICON_SM / 2.0, label_cy),
        egui::vec2(control::ICON_SM, control::ICON_SM),
    );
    icons::CHEVRON_DOWN.paint(painter, chevron, muted);
    let label_right = chevron.left() - spacing::SPACE_2;

    // The channel's word, in a text ink and not in the channel's hue, and the
    // scale's name after it where the scale is not linear.
    // The trailing mark, the dot of a value set or the triangle of a row that
    // warns, is what the cell exists to show, and the row beside it can say the
    // word again: so the word is cut to leave the mark its room, wherever the
    // cell has the room for the mark beside the keycap and chevron at all.
    let mark_room = if words.warns {
        spacing::SPACE_3 + WARNING_BOX
    } else if words.set {
        spacing::SPACE_3 + 2.0 * MARKER_RADIUS
    } else {
        0.0
    };
    let available = (label_right - text_left).max(0.0);
    let reserved = if available >= mark_room {
        mark_room
    } else {
        0.0
    };
    let room = available - reserved;
    let said = match &words.scale {
        Some(scale) => format!("{} \u{b7} {scale}", words.word),
        None => words.word.to_owned(),
    };
    // A word with no room for even its ellipsis is left out, so the mark is not
    // drawn over it.
    let ellipsis = painter
        .layout_no_wrap("\u{2026}".to_owned(), label_font.clone(), muted)
        .size()
        .x;
    let word_width = if reserved > 0.0 && room < ellipsis {
        0.0
    } else {
        let word = text_ink::fit(painter, &said, label_font.clone(), room, muted);
        let width = word.size().x;
        painter.galley(egui::pos2(text_left, block_top), word, muted);
        width
    };

    // The dot of a value set, or the warning triangle of a row that warns, where
    // the word leaves the room for it.
    let mut label_used = text_left + word_width;
    let mut warning = None;
    if words.warns {
        let left = label_used + spacing::SPACE_3;
        if left + WARNING_BOX <= label_right {
            let at = egui::Rect::from_min_size(
                egui::pos2(left, label_cy - WARNING_BOX / 2.0),
                egui::Vec2::splat(WARNING_BOX),
            );
            icons::ALERT_TRIANGLE.paint(painter, at, warning_ink());
            label_used = at.right();
            warning = Some(at);
        }
    } else if words.set {
        let centre = label_used + spacing::SPACE_3 + MARKER_RADIUS;
        if centre + MARKER_RADIUS <= label_right {
            let dot = chrome::colour(sem.text.primary);
            painter.circle_filled(egui::pos2(centre, label_cy), MARKER_RADIUS, dot);
            label_used = centre + MARKER_RADIUS;
        }
    }

    // *preview*, where the word and the dot leave the room for it.
    if words.previewed {
        let preview = painter.layout_no_wrap(PREVIEW.to_owned(), label_font, muted);
        let at = label_right - preview.size().x;
        if at >= label_used + spacing::SPACE_3 {
            painter.galley(egui::pos2(at, block_top), preview, muted);
        }
    }

    // The column's name, cut with an ellipsis where the cell has no more room.
    let room = (cell.right() - PAD - text_left).max(0.0);
    let value = text_ink::fit(painter, &words.value, value_font, room, value_ink);
    painter.galley(
        egui::pos2(text_left, block_top + label_h + LINE_GAP),
        value,
        value_ink,
    );
    warning
}

/// The key a cell prints: the registry's binding, in its Shelf context, for the
/// verb that goes to the cell.
#[must_use]
pub fn cell_key(channel: ShelfChannel) -> &'static str {
    let verb = match channel {
        ShelfChannel::Mark => "go-to-mark-cell",
        ShelfChannel::X => "go-to-x-cell",
        ShelfChannel::Y => "go-to-y-cell",
        ShelfChannel::Colour => "go-to-colour-cell",
    };
    shelf_keys()
        .rows()
        .iter()
        .find(|b| b.context == BindingContext::Shelf && b.longname == verb)
        .map_or("?", |b| b.keystrokes)
}

/// The key that hands keyboard focus from the canvas to the shelf band: the
/// registry's Workspace binding for `set-channel`.
#[must_use]
pub fn enter_key() -> &'static str {
    shelf_keys()
        .rows()
        .iter()
        .find(|b| b.context == BindingContext::Workspace && b.longname == "set-channel")
        .map_or("?", |b| b.keystrokes)
}

/// The key that turns an open shelf list between its columns, settings and set
/// tabs: the registry's Shelf binding for `turn-shelf-list`, formatted for a
/// keycap.
#[must_use]
pub fn turn_list_key() -> &'static str {
    let raw = shelf_keys()
        .rows()
        .iter()
        .find(|b| b.context == BindingContext::Shelf && b.longname == "turn-shelf-list")
        .map_or("?", |b| b.keystrokes);
    if raw == "tab" {
        "Tab"
    } else {
        raw
    }
}

/// The registry's bindings, projected into the table that resolves a keystroke
/// in a dispatch context. Built once: the registry is data.
fn shelf_keys() -> &'static ResolutionTable {
    static TABLE: OnceLock<ResolutionTable> = OnceLock::new();
    TABLE.get_or_init(|| resolution_table(&keymap_bindings(&registry())))
}

/// The registry's keystroke for an egui key the Shelf context binds, with no
/// modifier held: the band's and the list's.
fn key_token(key: egui::Key) -> Option<&'static str> {
    use egui::Key;
    Some(match key {
        Key::M => "m",
        Key::X => "x",
        Key::Y => "y",
        Key::C => "c",
        Key::H => "h",
        Key::J => "j",
        Key::K => "k",
        Key::L => "l",
        Key::U => "u",
        Key::Slash => "/",
        Key::ArrowLeft => "left",
        Key::ArrowRight => "right",
        Key::ArrowUp => "up",
        Key::ArrowDown => "down",
        Key::Enter => "enter",
        Key::Escape => "escape",
        Key::Tab => "tab",
        Key::Backspace => "backspace",
        _ => return None,
    })
}

/// The registry's keystroke for a key with the command held, which the Shelf
/// context binds where a bare letter would be typed: `cmd-z`.
fn chord_token(key: egui::Key, modifiers: egui::Modifiers) -> Option<&'static str> {
    (key == egui::Key::Z && modifiers.command && !modifiers.shift && !modifiers.alt)
        .then_some("cmd-z")
}

/// Whether `key`, with `modifiers` held, is the registry's `undo` in the Shelf
/// context: `u`, or `⌘Z`. The band's keys and the list's both resolve it, so a
/// key moved in the registry moves here.
#[must_use]
pub fn undoes(key: egui::Key, modifiers: egui::Modifiers) -> bool {
    let token = if modifiers.is_none() {
        key_token(key)
    } else {
        chord_token(key, modifiers)
    };
    token.is_some_and(|t| {
        shelf_keys()
            .resolves(t, DispatchContext::ShelfFocused)
            .contains(&UNDO)
    })
}

/// The registry's verb that takes back the last kept column.
pub const UNDO: &str = "undo";

// ---------------------------------------------------------------------------
// The settings list: the rows of an axis or of colour, read from the plot.
// ---------------------------------------------------------------------------

/// The word a row carries while its value is brightfield's own.
pub const AUTO: &str = "auto";

/// What a title row reads where the axis draws no title: the file suppresses
/// it, or the channel holds no column to name it from.
pub const NO_TITLE: &str = "none";

/// The name of the title row.
pub const TITLE_ROW: &str = "title";

/// The name of the scale row.
pub const SCALE_ROW: &str = "scale";

/// The name of the format row.
pub const FORMAT_ROW: &str = "format";

/// The name of the range row.
pub const RANGE_ROW: &str = "range";

/// The foot's sentence for the range row.
const RANGE_SAYS: &str = "The two numbers the axis runs between, which auto leaves to the rows.";

/// Why the range row does not apply to an axis of names.
const RANGE_NAMES: &str = "an axis of names has no ends to set";

/// Why the range row does not apply to an axis of dates, whose reader is not cut.
const RANGE_DATES: &str = "a range on a date axis is not read yet";

/// What the refusal of a range through zero on a log axis begins with.
pub const LOG_CANNOT: &str = "a log axis cannot include zero or cross it";

/// **The two ends of a range**, low first and finite by construction, so the
/// equality the row model derives is total.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ends {
    /// The low end.
    pub lo: f64,
    /// The high end, above the low.
    pub hi: f64,
}

// `Ends::new` admits finite numbers alone, so no end is NaN and `==` is reflexive.
impl Eq for Ends {}

impl Ends {
    /// The ends `lo` and `hi`, where both are finite and the low is below the high.
    #[must_use]
    pub fn new(lo: f64, hi: f64) -> Option<Self> {
        (lo.is_finite() && hi.is_finite() && lo < hi).then_some(Self { lo, hi })
    }
}

/// A finite number a row writes: a pivot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Number(f64);

// `Number::new` admits finite numbers alone, so `==` is reflexive.
impl Eq for Number {}

impl Number {
    /// `n`, where it is finite.
    #[must_use]
    pub fn new(n: f64) -> Option<Self> {
        n.is_finite().then_some(Self(n))
    }

    /// The number.
    #[must_use]
    pub fn get(self) -> f64 {
        self.0
    }
}

/// What a step on colour's scale row writes: the scale, with the parameter it
/// carries named in the file, since Mosaic's own pivot is 0 and its steps are
/// rounded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ColourScaleWrite {
    /// One ramp: `colorScale`, `colorPivot` and `colorN` come out.
    Linear,
    /// Diverging about `pivot`, or about the chart's own pivot where it is
    /// `None` because brightfield knows of no auto pivot.
    Diverging { pivot: Option<Number> },
    /// Stepped in `count` colours.
    Steps { count: usize },
}

/// An end as the row writes it: no trailing zeros, and no exponent.
#[must_use]
pub fn end_text(n: f64) -> String {
    let fixed = format!("{n:.10}");
    let trimmed = fixed.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-" || trimmed == "-0" {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

/// The two ends as the row reads them: `0 \u{2013} 100`.
fn ends_text(ends: Ends) -> String {
    format!("{} \u{2013} {}", end_text(ends.lo), end_text(ends.hi))
}

/// **What a range field holds, read as an end**: a finite number, or the sentence
/// that says why the row refuses it.
///
/// # Errors
///
/// The sentence the row prints under itself.
pub fn end_number(text: &str) -> Result<f64, String> {
    let typed = text.trim();
    typed
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .ok_or_else(|| {
            let takes = "a range takes numbers";
            if typed.is_empty() {
                return takes.to_string();
            }
            let quoted: String = typed.chars().take(QUOTED_AT_MOST).collect();
            let more = if typed.chars().count() > QUOTED_AT_MOST {
                "\u{2026}"
            } else {
                ""
            };
            format!("{takes}, and \"{quoted}{more}\" is not one")
        })
}

/// The sentence for a low end a log axis cannot draw.
fn log_refusal(lo: f64) -> String {
    format!("{LOG_CANNOT}, and {} is not above zero", end_text(lo))
}

/// What only the range row knows: the ends the axis was drawn over, the ends the
/// file sets, whether the axis is a log scale, and how many rows lie past each
/// fixed end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RangeFacts {
    /// The plot attribute the row writes: `xDomain`.
    pub key: &'static str,
    /// The ends the axis was drawn over, where a scale has been drawn that has
    /// two numbers for them.
    pub drawn: Option<Ends>,
    /// The ends the file sets for the axis.
    pub set: Option<Ends>,
    /// Whether the axis is a log scale, which takes no ends through zero.
    pub log: bool,
    /// How many rows lie past each fixed end of the axis, matching the counts
    /// drawn at the axis's ends.
    pub past: EndCounts,
}

impl RangeFacts {
    /// Why the ends the file sets cannot be drawn, where the axis is a log scale
    /// and they reach zero: the row says so and the axis runs over its rows.
    #[must_use]
    pub fn flag(&self) -> Option<String> {
        let set = self.set?;
        (self.log && log_ends_refused(set.lo))
            .then(|| format!("{LOG_CANNOT}, so {} is not drawn", ends_text(set)))
    }

    /// The foot's opening sentence saying how many rows the picture does not
    /// show when the file's fixed ends leave rows out; `None` when no row falls
    /// past either end.
    #[must_use]
    pub fn past_note(&self) -> Option<String> {
        let (lo_n, hi_n) = (self.past.low, self.past.high);
        if lo_n == 0 && hi_n == 0 {
            return None;
        }
        let rows = |n: u64| if n == 1 { "row" } else { "rows" };
        let (lo_end, hi_end) = self
            .set
            .map(|ends| (end_text(ends.lo), end_text(ends.hi)))
            .unwrap_or_else(|| ("the low end".to_string(), "the high end".to_string()));
        Some(match (lo_n > 0, hi_n > 0) {
            (true, false) => format!(
                "{} {} below {lo_end}, not shown.",
                grouped_count(lo_n),
                rows(lo_n),
            ),
            (false, true) => format!(
                "{} {} above {hi_end}, not shown.",
                grouped_count(hi_n),
                rows(hi_n),
            ),
            (true, true) => format!(
                "{} rows not shown ({} below {lo_end}, {} above {hi_end}).",
                grouped_count(self.past.total()),
                grouped_count(lo_n),
                grouped_count(hi_n),
            ),
            (false, false) => unreachable!(),
        })
    }
}

/// The two numbers an axis was drawn over, for a scale that has them.
fn drawn_ends(scale: &Scale) -> Option<Ends> {
    match scale {
        Scale::Linear {
            domain_min,
            domain_max,
            ..
        }
        | Scale::Log {
            domain_min,
            domain_max,
            ..
        }
        | Scale::Symlog {
            domain_min,
            domain_max,
            ..
        } => Ends::new(*domain_min, *domain_max),
        _ => None,
    }
}

/// The name of the ticks row, which is found by typing it.
pub const TICKS_ROW: &str = "ticks";

/// The name of the grid row, which is found by typing it.
pub const GRID_ROW: &str = "grid";

/// The name of the zero row, which is found by typing it.
pub const ZERO_ROW: &str = "zero";

/// The name of the reverse row, which is found by typing it on an axis and is a
/// head row on colour.
pub const REVERSE_ROW: &str = "reverse";
/// The name of colour's legend row, a head row.
pub const LEGEND_ROW: &str = "legend";
/// Where the legend row steps the legend, in the order `l` steps them.
pub const LEGEND_STEPS: [&str; 3] = ["right", "below", "none"];
const LEGEND_SAYS: &str = "Where the chart's colour legend is drawn: at its right, \
    below it, or not at all. Auto is right.";

/// The name of colour's scheme row.
pub const SCHEME_ROW: &str = "scheme";

/// The name of colour's pivot row, found by typing it.
pub const PIVOT_ROW: &str = "pivot";

/// The name of colour's steps row, found by typing it.
pub const STEPS_ROW: &str = "steps";

/// The name of colour's domain row, found by typing it.
pub const DOMAIN_ROW: &str = "domain";

/// The domain row's word for `colorDomain: Fixed`.
pub const FIXED_DOMAIN: &str = "fixed";

/// The foot's sentence for colour's domain row.
const DOMAIN_SAYS: &str = "The two values the colours run between. Auto fits \
    the rows drawn, so a sweep elsewhere re-fits them; fixed holds the first draw's.";

/// Why the domain row does not apply to a colour of names.
const DOMAIN_NAMES: &str = "a colour of names has no ends to set";

/// The values colour's scale row steps through, in the order `l` steps them.
/// `steps` is Mosaic's `quantize`.
pub const COLOUR_SCALE_STEPS: [&str; 3] = ["linear", "diverging", "steps"];

/// What the scheme row reads on a diverging scale that names no scheme: the
/// pair brightfield draws, which a file holds as its three colours.
pub const OWN_PAIR: &str = "blue-red";

/// What the scheme row reads where the file writes colours of the analyst's own
/// as `colorRange`: the chart draws those in place of any scheme.
pub const CUSTOM_RANGE: &str = "custom";

/// The colours of an analyst's own `colorRange` on `plot`: two or more that the
/// renderer reads as colours, and not brightfield's diverging pair. The renderer
/// draws such a range in place of any scheme, on every scale. `None` where the
/// plot writes no range, writes the pair, or writes one the renderer does not
/// draw.
#[must_use]
pub fn own_colour_range(spec: &Spec, plot: &PlotNode) -> Option<Vec<[f32; 4]>> {
    drawn_colour_range(spec, plot)
        .filter(|colours| !brightfield_render::scale::is_own_diverging_range(colours))
}

/// The colours of any `colorRange` on `plot` the renderer draws: two or more
/// that it reads as colours, brightfield's pair included. A stepped scale over
/// them draws one step per colour and leaves `colorN` unread.
fn drawn_colour_range(spec: &Spec, plot: &PlotNode) -> Option<Vec<[f32; 4]>> {
    let colours = resolve_colour_range(plot, &spec.params)?
        .into_iter()
        .map(|name| brightfield_render::mark::parse_colour_literal(name).map(|c| c.components))
        .collect::<Option<Vec<[f32; 4]>>>()?;
    (colours.len() >= 2).then_some(colours)
}

/// The schemes colour's scheme row offers on a diverging scale: brightfield's pair,
/// which is its auto, and Mosaic's `rdbu`.
#[must_use]
pub fn diverging_strip() -> [&'static str; 2] {
    [OWN_PAIR, "rdbu"]
}

/// A pivot as the scale row displays it: four significant figures, no fewer
/// than the whole part, no trailing zeros. Two pivots that display the same are
/// the same to the row.
#[must_use]
pub fn pivot_text(n: f64) -> String {
    if n == 0.0 || !n.is_finite() {
        return "0".to_string();
    }
    let places = (3.0 - n.abs().log10().floor()).clamp(0.0, 10.0);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let fixed = format!("{n:.*}", places as usize);
    let trimmed = if fixed.contains('.') {
        fixed.trim_end_matches('0').trim_end_matches('.')
    } else {
        fixed.as_str()
    };
    if trimmed == "-0" || trimmed.is_empty() {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

/// The foot's sentence for colour's scale row.
const COLOUR_SCALE_SAYS: &str = "How values map onto colours: along one ramp, \
    diverging either side of a pivot, or cut into steps. Auto is linear.";

/// The foot's sentence for colour's pivot row.
const PIVOT_SAYS: &str = "The value at the middle of a diverging scale. Auto is \
    0 where the column crosses it, else the column's median.";

/// The foot's sentence for colour's steps row.
const STEPS_SAYS: &str = "How many colours a stepped scale cuts the values into. Auto is 5.";

/// Why the pivot row does not apply to a scale that is not diverging.
const PIVOT_OFF: &str = "pivot applies to a diverging scale";

/// Why the steps row does not apply to a scale that is not stepped.
const STEPS_OFF: &str = "steps applies to a stepped scale";

/// Why the scale row does not apply to a colour that paints names.
const SCALE_NAMES: &str = "a colour of names has no scale to choose";

/// What a switch row reads while the key is on.
pub const ON: &str = "on";

/// What a switch row reads while the key is off.
pub const OFF: &str = "off";

/// The foot's sentence for the ticks row.
const TICKS_SAYS: &str = "About how many ticks the axis draws, which auto leaves to its own step.";

/// The foot's sentence for the grid row.
const GRID_SAYS: &str = "Whether a line crosses the plot at each tick, which auto draws.";

/// The foot's sentence for the zero row.
const ZERO_SAYS: &str = "Whether the axis reaches zero, which auto leaves to the data.";

/// The foot's sentence for the reverse row.
const REVERSE_SAYS: &str = "Whether the axis runs from high to low, which auto runs low to high.";

/// The foot's sentence for colour's scheme row.
const SCHEME_SAYS: &str = "The ramp a number's colour runs along, which auto draws as viridis.";

/// The foot's sentence for colour's scheme row over colours of the analyst's own.
const SCHEME_CUSTOM_SAYS: &str =
    "The colours the file writes for the ramp, drawn in place of a scheme. Choosing a scheme replaces them.";

/// The foot's sentence for colour's scheme row on a diverging scale.
const SCHEME_DIVERGING_SAYS: &str =
    "The colours a diverging scale runs through, which auto draws as brightfield's blue and red.";

/// The foot's sentence for colour's reverse row.
const COLOUR_REVERSE_SAYS: &str =
    "Whether colour runs the other way, a ramp from its far end and names from the last, which auto does not.";

/// Why the scheme row does not apply to a colour that paints names.
const SCHEME_NAMES: &str =
    "a column of names takes the categorical set, which has no ramp to choose";

/// Why the legend row does not apply to a plot with nothing on colour.
const LEGEND_UNBOUND: &str = "nothing is on colour, so there is no legend to place";

/// Why the scale row does not apply to a plot with nothing on colour.
const SCALE_UNBOUND: &str = "nothing is on colour, so there is no scale to set";

/// Why the domain row does not apply to a plot with nothing on colour.
const DOMAIN_UNBOUND: &str = "nothing is on colour, so there are no ends to set";

/// Why the scale row leaves a scale the file writes that the shelf does not
/// offer, such as `log`, `quantile` or a `$param`. A word no renderer here
/// draws, such as `symlog`, is left as written too, and the row warns by its
/// [`SettingRow::drawn_instead`].
const SCALE_THE_FILES: &str =
    "the file writes this scale itself, and the shelf leaves it as written";

/// Why the domain row leaves a domain the file writes that the shelf does not
/// offer, such as a `$param`.
const DOMAIN_THE_FILES: &str =
    "the file writes this domain itself, and the shelf leaves it as written";

/// The reasons of a row the shelf leaves as the file writes it: such a row is
/// muted, and warns where the chart cannot draw the file's word
/// ([`SettingRow::warns`]), as
/// `a_scale_or_domain_the_shelf_does_not_offer_reads_as_the_files` holds.
const LEFT_AS_WRITTEN: [&str; 2] = [SCALE_THE_FILES, DOMAIN_THE_FILES];

/// A colour key's value the file writes as a word the shelf neither offers nor
/// writes: a `colorScale` other than linear, diverging or quantize, or a
/// `colorDomain` word other than `Fixed`, a `$param` included. The rows read it
/// as the file's and write nothing over it.
fn files_own_word(value: Option<&SpecValue>, offered: &[&str]) -> Option<String> {
    match value {
        Some(SpecValue::String(word)) if !offered.contains(&word.as_str()) => Some(word.clone()),
        Some(SpecValue::Param(param)) => Some(format!("${}", param.0)),
        _ => None,
    }
}

/// Why the pivot row does not apply to a plot with nothing on colour.
const PIVOT_UNBOUND: &str = "nothing is on colour, so there is no pivot to set";

/// Why the steps row does not apply to a stepped scale over colours the file
/// writes, which give one step each.
const STEPS_OWN_COLOURS: &str = "the file's own colours set the count";

/// Why the steps row does not apply to a plot with nothing on colour.
const STEPS_UNBOUND: &str = "nothing is on colour, so there are no steps to set";

/// Why colour's reverse row does not apply to a chart that draws no dot.
const COLOUR_REVERSE_DOTS: &str =
    "only a dot's colour runs the other way, and this chart draws none";

/// The schemes colour's scheme row offers and steps through, in the order
/// `SequentialScheme::ALL` visits them, less the diverging one, which is a
/// pivot's colour and not a ramp to choose
/// (`the_strip_is_the_renderers_schemes_but_the_diverging_one`).
#[must_use]
pub fn scheme_strip() -> Vec<SequentialScheme> {
    SequentialScheme::ALL
        .into_iter()
        .filter(|scheme| *scheme != SequentialScheme::Rdbu)
        .collect()
}

/// **What the pivot field holds, read as a pivot**: a finite number, or the
/// sentence that says why the row refuses it.
///
/// # Errors
///
/// The sentence the row prints under itself.
pub fn pivot_number(text: &str) -> Result<Number, String> {
    let typed = text.trim();
    typed
        .parse::<f64>()
        .ok()
        .and_then(Number::new)
        .ok_or_else(|| format!("a pivot is a number, and {} is not one", quoted_back(typed)))
}

/// **What the steps field holds, read as a count of steps**: a whole number from
/// 2 to [`MAX_COLOUR_STEPS`], or the sentence that says why the row refuses it.
///
/// # Errors
///
/// The sentence the row prints under itself.
pub fn steps_count(text: &str) -> Result<usize, String> {
    let typed = text.trim();
    let n: usize = typed.parse().map_err(|_| {
        format!(
            "steps is a whole number, and {} is not one",
            quoted_back(typed)
        )
    })?;
    if (2..=MAX_COLOUR_STEPS).contains(&n) {
        Ok(n)
    } else {
        Err(format!("steps is 2 to {MAX_COLOUR_STEPS}, and {n} is not"))
    }
}

/// What a refused entry is quoted back as: whole, or cut to
/// [`QUOTED_AT_MOST`] characters with an ellipsis.
fn quoted_back(typed: &str) -> String {
    if typed.is_empty() {
        return "nothing".to_string();
    }
    if typed.chars().count() > QUOTED_AT_MOST {
        let cut: String = typed.chars().take(QUOTED_AT_MOST).collect();
        format!("{cut}\u{2026}")
    } else {
        typed.to_string()
    }
}

/// What the scale row reads after its word, fullest first: the pivot of a
/// diverging scale, `about 3.47`, or the count of a stepped one, `\u{b7} 5`. A
/// pivot gives way to the bare number where the row is too narrow for both the
/// word and the chips. The domain row's auto value also takes the ends the
/// colours were drawn over, `\u{b7} 0 \u{2013} 10`, muted.
fn scale_parameter(row: &SettingRow) -> Option<Vec<String>> {
    if row.reason.is_some() {
        return None;
    }
    if row.name == DOMAIN_ROW {
        // An auto domain shows the ends the colours were drawn over.
        let drawn = row.range.as_ref()?.drawn?;
        return (row.value == AUTO).then(|| vec![format!("\u{b7} {}", ends_text(drawn))]);
    }
    if row.name == FORMAT_ROW {
        // An auto format shows the specifier the rule chose, and a default one
        // offers it.
        let rule = row.format.as_ref()?.rule.as_ref()?;
        return matches!(row.value.as_str(), AUTO | DEFAULT_FORMAT)
            .then(|| vec![format!("\u{b7} {rule}")]);
    }
    if row.name != SCALE_ROW {
        return None;
    }
    let facts = row.colour.as_ref()?;
    match row.value.as_str() {
        "diverging" => facts.pivot.map(|p| {
            let n = pivot_text(p);
            vec![format!("about {n}"), n]
        }),
        "steps" => facts.count.map(|n| vec![format!("\u{b7} {n}")]),
        _ => None,
    }
}

/// The foot's sentence for the title row: what it does, and the rule for its
/// default.
const TITLE_SAYS: &str = "The words along the axis, which auto takes from the column's name.";

/// What the title row's field says when `Enter` finds no text typed in it.
pub const TITLE_NEEDS_TEXT: &str = "a title needs text";

/// The longest stretch of a refused count the sentence quotes back.
const QUOTED_AT_MOST: usize = 16;

/// **What the ticks row's field holds, read as a count**: a whole number the
/// spec's own reader takes as a target
/// ([`brightfield_spec::layout::tick_count_target`]), or the sentence that says
/// why the row refuses it.
///
/// The judge is the reader's, not a range typed here, so a count the field keeps
/// is a count the plot draws at: `0`, `2.5`, `abc` and a count past
/// [`MAX_TICK_COUNT`] are refused for the one reason, that the axis cannot aim its
/// ticks at them, and `the_field_and_the_reader_agree_over_what_is_a_count` asks
/// both sides about each count from zero past the ceiling.
///
/// # Errors
///
/// The sentence the row prints under itself.
pub fn ticks_count(text: &str) -> Result<usize, String> {
    let typed = text.trim();
    let count = typed.parse::<usize>().ok().filter(|n| {
        i64::try_from(*n).is_ok_and(|n| tick_count_target(&SpecValue::Integer(n)).is_some())
    });
    count.ok_or_else(|| {
        let takes = format!("ticks takes a whole number from 1 to {MAX_TICK_COUNT}");
        if typed.is_empty() {
            return takes;
        }
        let quoted: String = typed.chars().take(QUOTED_AT_MOST).collect();
        let more = if typed.chars().count() > QUOTED_AT_MOST {
            "\u{2026}"
        } else {
            ""
        };
        format!("{takes}, and \"{quoted}{more}\" is not one")
    })
}

/// The foot's sentence for the scale row.
const SCALE_SAYS: &str = "How values are spaced along the axis, which auto draws linear.";

/// The foot's sentence for the scale row of an axis of names, which the chart
/// draws as a band scale.
const SCALE_SAYS_BAND: &str =
    "How values are spaced along the axis, which auto draws band for names.";

/// The foot's sentence for the scale row of a banded axis of days (such as a
/// bar or cell over a `DATE` column).
const SCALE_SAYS_BAND_DAYS: &str =
    "How values are spaced along the axis, which auto draws band for days.";

/// The foot's sentence for the scale row of an axis of dates, which the chart
/// draws as a time scale.
const SCALE_SAYS_TIME: &str =
    "How values are spaced along the axis, which auto draws time for dates.";

/// What the scale row reads on an axis of names, which the chart draws as a
/// band scale.
pub const BAND_SCALE: &str = "band";

/// What the scale row reads on an axis of dates, which the chart draws as a time
/// scale.
pub const TIME_SCALE: &str = "time";

/// The foot's sentence for the format row.
const FORMAT_SAYS: &str =
    "How a tick's number or date is written, which auto takes from the column's type and default leaves to the axis's own tick text.";

/// What the format row reads while its specifier is no preset's: the one the
/// field holds, or a file's.
pub const CUSTOM_FORMAT: &str = "custom";

/// What the format row reads while the file holds no specifier, so the axis
/// prints its own tick text.
pub const DEFAULT_FORMAT: &str = "default";

/// The presets the format row steps through, in the order `l` steps them, and
/// the specifier each writes. `default` takes the key out and writes no specifier.
/// `auto` has no fixed one in this table either, because its specifier is the rule's for the
/// row's own column ([`FormatFacts::rule`]), so [`SettingRow::step_to`] resolves
/// it per row. Custom is last and has no specifier of its own: it is the field's.
///
/// Number writes `,f` and currency `$,f`, because with no type d3-format takes
/// one significant digit from the step and a population axis would print
/// `1e+4`; short is `~s` and percent `%`.
pub const FORMAT_PRESETS: [(&str, Option<&str>); 7] = [
    (DEFAULT_FORMAT, None),
    (AUTO, None),
    ("number", Some(",f")),
    ("short", Some("~s")),
    ("percent", Some("%")),
    ("currency", Some("$,f")),
    (CUSTOM_FORMAT, None),
];

/// The preset a specifier written to the file reads as: its name where a preset
/// writes exactly it, and custom where none does.
#[must_use]
pub fn format_preset(specifier: &str) -> &'static str {
    FORMAT_PRESETS
        .iter()
        .find(|(_, writes)| *writes == Some(specifier))
        .map_or(CUSTOM_FORMAT, |(name, _)| *name)
}

/// The presets a row with `rule` steps through, in order. `auto` is there only
/// where the rule gives a specifier, and a preset that writes the rule's own
/// specifier is left out, since stepping onto it is the same step as `auto`.
fn reachable_presets(rule: Option<&str>) -> Vec<(&'static str, Option<&'static str>)> {
    FORMAT_PRESETS
        .iter()
        .copied()
        .filter(|(name, writes)| {
            if *name == AUTO {
                rule.is_some()
            } else {
                writes.is_none() || *writes != rule
            }
        })
        .collect()
}

/// The names of the presets, as the foot lists them: `default, auto, number, ...`.
fn format_preset_names(rule: Option<&str>) -> String {
    reachable_presets(rule)
        .into_iter()
        .map(|(name, _)| name)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The letters a specifier's type may be, spaced as a sentence names them.
fn type_letters() -> String {
    NumberFormat::TYPE_LETTERS
        .chars()
        .map(String::from)
        .collect::<Vec<_>>()
        .join(" ")
}

/// What the format row's field says under the row while it is open.
const FORMAT_FIELD_SAYS: &str =
    "A d3-format specifier of your own, such as $,.2f or ~s. Enter keeps it.";

/// **What the format row's field holds, read as a specifier**: the text as d3-format
/// reads it, or the sentence that says why the row refuses it.
///
/// The judge is the spec's own, so a specifier the field keeps is one the axis
/// draws: [`NumberFormat::parse`] says whether the text is a specifier, and
/// [`NumberFormat::names_its_type`] whether its type is a letter d3-format names,
/// which the reader does not ask because it draws an unknown letter as `.12~g`.
/// `the_field_refuses_what_the_reader_takes_exactly_at_a_type_no_format_names`
/// asks both about each letter.
///
/// # Errors
///
/// The sentence the row prints under itself.
pub fn format_specifier(text: &str) -> Result<String, String> {
    let letters = type_letters();
    let takes = format!("a format takes a d3-format specifier, whose type is one of {letters}");
    if text.is_empty() {
        return Err(takes);
    }
    let quoted: String = text.chars().take(QUOTED_AT_MOST).collect();
    let more = if text.chars().count() > QUOTED_AT_MOST {
        "\u{2026}"
    } else {
        ""
    };
    match NumberFormat::parse(text) {
        None => Err(format!("\"{quoted}{more}\" is not a specifier; {takes}")),
        Some(format) if !format.names_its_type() => Err(format!(
            "\"{quoted}{more}\" ends in a type d3-format does not name; it takes {letters}"
        )),
        Some(_) => Ok(text.to_string()),
    }
}

/// The plot attribute each axis's tick format is written under, which
/// [`brightfield_spec::layout::resolve_tick_formats`] reads. The row reads the
/// same key through the same judge, and
/// `a_format_row_agrees_with_the_reader_over_what_is_a_format` holds the two
/// together.
const TICK_FORMAT_KEYS: [(ShelfChannel, &str); 2] = [
    (ShelfChannel::X, "xTickFormat"),
    (ShelfChannel::Y, "yTickFormat"),
];

/// How a settings row takes a value, which the cards that set one read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingKind {
    /// One of a short list, stepped through by `h` and `l`: scale, format.
    Enumerated,
    /// Text typed into the row, in a field `Enter` opens: title and ticks. The
    /// format is enumerated and opens the same field behind its presets.
    Typed,
}

/// What a settings row is set to by a step or a `⌫`, in the terms the row reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingValue {
    /// A scale's wire name: `log`.
    Word(String),
    /// A switch: grid, zero or reverse.
    Switch(bool),
    /// A count of ticks.
    Count(usize),
    /// Text typed into a row: the title's words.
    Text(String),
    /// The two ends of a range, low first.
    Ends(Ends),
    /// Colour's scale, with the pivot or count it carries.
    ColourScale(ColourScaleWrite),
    /// A number typed into a row: a pivot.
    Number(Number),
    /// Back to brightfield's own: the key comes out of the file. Colour's scheme
    /// row is the exception, since brightfield's default there is not Mosaic's:
    /// the window answers it by naming viridis, and with no edit where the plot
    /// names no scheme
    /// (`backspace_names_viridis_only_where_a_scheme_is_named_and_takes_reverse_out`).
    Auto,
}

/// One write a settings row asked for: which row of which axis, and to what.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowEdit {
    /// The axis the row belongs to.
    pub channel: ShelfChannel,
    /// The row's name: `scale`.
    pub row: &'static str,
    /// What the row is set to.
    pub value: SettingValue,
}

/// The scale names a scale row steps through, in the order `l` steps them.
pub const SCALE_STEPS: [&str; 3] = ["linear", "log", "symlog"];

/// The plot attribute `row` of `axis` is written under, as Mosaic spells it, for
/// the rows a step, a typed value or a `⌫` writes: title, scale, format, ticks,
/// grid, zero and reverse of an axis, and scheme and reverse of colour.
#[must_use]
pub fn row_key(axis: ShelfChannel, row: &str) -> Option<&'static str> {
    let x = match axis {
        ShelfChannel::X => true,
        ShelfChannel::Y => false,
        ShelfChannel::Colour => {
            return match row {
                SCHEME_ROW => Some("colorScheme"),
                REVERSE_ROW => Some("colorReverse"),
                PIVOT_ROW => Some("colorPivot"),
                STEPS_ROW => Some("colorN"),
                DOMAIN_ROW => Some("colorDomain"),
                _ => None,
            }
        }
        ShelfChannel::Mark => return None,
    };
    Some(match (row, x) {
        (TITLE_ROW, true) => "xLabel",
        (TITLE_ROW, false) => "yLabel",
        (FORMAT_ROW, true) => "xTickFormat",
        (FORMAT_ROW, false) => "yTickFormat",
        (SCALE_ROW, true) => "xScale",
        (SCALE_ROW, false) => "yScale",
        (RANGE_ROW, true) => "xDomain",
        (RANGE_ROW, false) => "yDomain",
        (TICKS_ROW, true) => "xTicks",
        (TICKS_ROW, false) => "yTicks",
        (GRID_ROW, true) => "xGrid",
        (GRID_ROW, false) => "yGrid",
        (ZERO_ROW, true) => "xZero",
        (ZERO_ROW, false) => "yZero",
        (REVERSE_ROW, true) => "xReverse",
        (REVERSE_ROW, false) => "yReverse",
        _ => return None,
    })
}

/// brightfield's own value for `row`, as the plot attribute holds it: the value
/// a row reads *auto* at. `None` for a row with no attribute of the kind a step
/// or a `⌫` writes.
#[must_use]
pub fn row_default(row: &str) -> Option<SpecValue> {
    Some(match row {
        SCALE_ROW => SpecValue::String("linear".to_string()),
        // Mosaic's own, no format: the axis draws its own tick text.
        FORMAT_ROW | RANGE_ROW | DOMAIN_ROW => SpecValue::Null,
        // No value of the scheme is the one a file leaves out: brightfield's
        // default is not Mosaic's, so a saved file names viridis, and a default
        // no value equals is what makes every scheme written by name.
        SCHEME_ROW => SpecValue::Null,
        // A pivot is always written by name, as the scheme is.
        PIVOT_ROW => SpecValue::Null,
        STEPS_ROW => SpecValue::Integer(5),
        TICKS_ROW => SpecValue::Integer(i64::try_from(DEFAULT_TICK_COUNT).unwrap_or(5)),
        GRID_ROW => SpecValue::Bool(true),
        ZERO_ROW | REVERSE_ROW => SpecValue::Bool(false),
        _ => return None,
    })
}

/// What a step of `h` or `l` does to a row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowStep {
    /// Write this value.
    Set(SettingValue),
    /// Open the row's field on the specifier it reads: the step landed on the
    /// format's custom, which has no value of its own to write.
    Field,
}

impl SettingRow {
    /// Whether the row carries the warning mark, and its channel's cell with it:
    /// the file sets a value brightfield cannot draw, or sets one that does not
    /// apply to the axis as it is drawn, such as `yZero: true` on a log axis.
    /// Putting the value or the scale back takes the mark away.
    ///
    /// A row muted only because the shelf leaves the file's own word as written
    /// (`colorScale: log`, a `$param`) does not warn: the chart draws what the
    /// file asks, and the shelf just does not offer that word. One whose word the
    /// chart cannot draw (`colorScale: symlog`) warns by its `drawn_instead`.
    #[must_use]
    pub fn warns(&self) -> bool {
        self.drawn_instead.is_some()
            || (self.set
                && self
                    .reason
                    .as_deref()
                    .is_some_and(|reason| !LEFT_AS_WRITTEN.contains(&reason)))
    }

    /// Whether `h` and `l` step this row's value: a scale, a format or a switch
    /// that applies to the axis. The ticks and the title take typed text, which
    /// `Enter` opens a field for ([`RowField`]), and so does the format, behind its
    /// presets. A scale row that reads band or
    /// time does not step: the chart draws those two for names and dates, and
    /// the three it steps through are for numbers.
    #[must_use]
    pub fn steps(&self) -> bool {
        self.reason.is_none()
            && match self.name {
                SCALE_ROW if self.colour.is_some() => {
                    COLOUR_SCALE_STEPS.contains(&self.value.as_str())
                }
                SCALE_ROW => {
                    SCALE_STEPS.contains(&self.value.as_str()) || self.drawn_instead.is_some()
                }
                FORMAT_ROW | GRID_ROW | ZERO_ROW | REVERSE_ROW | SCHEME_ROW | LEGEND_ROW => true,
                DOMAIN_ROW => matches!(self.value.as_str(), AUTO | FIXED_DOMAIN),
                _ => false,
            }
    }

    /// Whether `Enter` opens a field on this row: the rows that take typed text,
    /// the format, which takes it behind its presets, and colour's scale row on
    /// a diverging or stepped scale, which takes its pivot or count.
    #[must_use]
    pub fn takes_field(&self) -> bool {
        self.reason.is_none()
            && (self.kind == SettingKind::Typed
                || self.name == FORMAT_ROW
                || (self.name == SCALE_ROW
                    && self
                        .colour
                        .as_ref()
                        .is_some_and(|f| match self.value.as_str() {
                            "diverging" => true,
                            // Colours the file writes set a stepped scale's count.
                            "steps" => f.count.is_some(),
                            _ => false,
                        })))
    }

    /// What one step `by` from the row's own does, or `None` where the row does
    /// not step or stands at the end of its values. The format steps through its
    /// presets: `default` takes the key out, `auto` writes the rule's specifier
    /// where the column has one, the next four write their own, and a step that
    /// lands on custom opens the field.
    #[must_use]
    pub fn step_to(&self, by: isize) -> Option<RowStep> {
        if self.name != FORMAT_ROW {
            return self.stepped(by).map(RowStep::Set);
        }
        if !self.steps() {
            return None;
        }
        let rule = self.format.as_ref().and_then(|facts| facts.rule.as_deref());
        let presets = reachable_presets(rule);
        let at = presets.iter().position(|(name, _)| *name == self.value)?;
        let next = at.checked_add_signed(by).filter(|n| *n < presets.len())?;
        Some(match presets[next] {
            (AUTO, _) => RowStep::Set(SettingValue::Text(rule?.to_string())),
            (_, Some(writes)) => RowStep::Set(SettingValue::Text(writes.to_string())),
            (CUSTOM_FORMAT, None) => RowStep::Field,
            (_, None) => RowStep::Set(SettingValue::Auto),
        })
    }

    /// The value one step `by` from the row's own, or `None` where the row does
    /// not step or stands at the end of its values. A switch turns over.
    #[must_use]
    pub fn stepped(&self, by: isize) -> Option<SettingValue> {
        if !self.steps() || self.name == FORMAT_ROW {
            return None;
        }
        if self.name == DOMAIN_ROW {
            return match (self.value.as_str(), by.signum()) {
                (AUTO, 1) => Some(SettingValue::Word(FIXED_DOMAIN.to_string())),
                (FIXED_DOMAIN, -1) => Some(SettingValue::Auto),
                _ => None,
            };
        }
        if self.name == LEGEND_ROW {
            let at = LEGEND_STEPS.iter().position(|w| *w == self.value)?;
            let next = at
                .checked_add_signed(by)
                .filter(|n| *n < LEGEND_STEPS.len())?;
            return Some(SettingValue::Word(LEGEND_STEPS[next].to_string()));
        }
        if self.name == SCALE_ROW && self.colour.is_some() {
            let at = COLOUR_SCALE_STEPS.iter().position(|w| *w == self.value)?;
            let next = at
                .checked_add_signed(by)
                .filter(|n| *n < COLOUR_SCALE_STEPS.len())?;
            let facts = self.colour.as_ref()?;
            return Some(SettingValue::ColourScale(match COLOUR_SCALE_STEPS[next] {
                "diverging" => ColourScaleWrite::Diverging {
                    pivot: facts.auto_pivot.and_then(Number::new),
                },
                "steps" => ColourScaleWrite::Steps {
                    count: DEFAULT_COLOUR_STEPS,
                },
                _ => ColourScaleWrite::Linear,
            }));
        }
        if self.name == SCALE_ROW && self.drawn_instead.is_some() {
            // A name this build cannot draw stands before the first step: `l`
            // reaches linear, and `h` has nowhere to go.
            return (by > 0).then(|| SettingValue::Word(SCALE_STEPS[0].to_string()));
        }
        if self.name == SCALE_ROW {
            let at = SCALE_STEPS.iter().position(|w| *w == self.value)?;
            let next = at
                .checked_add_signed(by)
                .filter(|n| *n < SCALE_STEPS.len())?;
            return Some(SettingValue::Word(SCALE_STEPS[next].to_string()));
        }
        if self.name == SCHEME_ROW && self.value == CUSTOM_RANGE {
            // Custom colours stand off the strip: on a diverging scale between
            // the pair and `rdbu`, as a scheme off its strip does, and on the
            // others before the strip's first, which `l` reaches.
            let diverging = self.colour.as_ref().is_some_and(|f| f.diverging);
            return Some(match (diverging, by > 0) {
                (true, true) => SettingValue::Word(diverging_strip()[1].to_string()),
                (true, false) => SettingValue::Auto,
                (false, true) => SettingValue::Word(scheme_strip()[0].wire_name().to_string()),
                (false, false) => return None,
            });
        }
        if self.name == SCHEME_ROW && self.colour.as_ref().is_some_and(|f| f.diverging) {
            // Along the two a diverging scale offers; the first is auto.
            let strip = diverging_strip();
            // A scheme off the strip stands before `rdbu`: `l` reaches it, and
            // `h` goes back to the pair.
            let next = match strip.iter().position(|w| *w == self.value) {
                Some(at) => *strip.get(at.checked_add_signed(by)?)?,
                None if by > 0 => strip[1],
                None => strip[0],
            };
            return Some(if next == OWN_PAIR {
                SettingValue::Auto
            } else {
                SettingValue::Word(next.to_string())
            });
        }
        if self.name == SCHEME_ROW {
            // Along the order the renderer visits the schemes in, stopping at
            // the ends of the strip. A scheme off the strip (rdbu, which a file
            // may name) steps from where it stands in that order.
            let at = SequentialScheme::ALL
                .iter()
                .position(|s| s.wire_name() == self.value)?;
            let next = SequentialScheme::ALL.get(at.checked_add_signed(by)?)?;
            return scheme_strip()
                .contains(next)
                .then(|| SettingValue::Word(next.wire_name().to_string()));
        }
        Some(SettingValue::Switch(self.value != ON))
    }

    /// Whether the scale row's pivot or count is the analyst's: it differs from
    /// brightfield's own. Compared at the precision the row displays, so a median
    /// written back to the file reads auto.
    #[must_use]
    pub fn parameter_set(&self) -> bool {
        let Some(facts) = &self.colour else {
            return false;
        };
        match self.value.as_str() {
            "diverging" => facts.pivot_set(),
            "steps" => facts.steps_set(),
            _ => false,
        }
    }
}

/// brightfield's auto pivot for a column: 0 where its values cross zero, else
/// its median. Read from the whole table's profile, so a sweep on another tile
/// does not move it.
#[must_use]
pub fn auto_pivot(moments: &ColumnMoments) -> f64 {
    if moments.min < 0.0 && moments.max > 0.0 {
        0.0
    } else {
        moments.median
    }
}

/// One row of a channel's settings list: what it is called, what it reads, and
/// whether the value is the analyst's.
///
/// **The row model every settings card inherits.** A row has a name, a value
/// text, whether it is set, a reason when it does not apply, and a kind. A
/// value is *set* when it differs from brightfield's own, by value and not by
/// whether the file wrote it, so `yScale: linear` is written and reads *auto*.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingRow {
    /// The row's name: `title`.
    pub name: &'static str,
    /// What the row reads: the value as the analyst would say it.
    pub value: String,
    /// Whether the value differs from brightfield's own.
    pub set: bool,
    /// Why the row does not apply to the chart as it is, where it does not.
    /// The judges are the render crate's own and are asked, not re-derived:
    /// `axis_ends_apply` for zero, `tick_count_applies` for ticks,
    /// `axis_reverse_applies` for reverse, and `axis_keys_apply` for ticks, grid
    /// and zero under a map projection, and the range row's own reasons on an axis
    /// of dates, an axis of names and a map. The title, scale and format rows apply
    /// to an axis of any kind, so none carries one.
    pub reason: Option<String>,
    /// Whether the row is listed only where the query names it: ticks, grid,
    /// zero and reverse. A head row is listed with no query as well.
    pub by_name: bool,
    /// How the row takes a value.
    pub kind: SettingKind,
    /// The one sentence the list's foot reads under the cursor: what the row
    /// does, and the rule for its default.
    pub says: &'static str,
    /// The key the value is read from where the axis's own key is absent and a
    /// key for both axes stands in for it: `grid` for a row of the grid. The
    /// foot says so, and `⌫` on the row cannot take it out, since it is not the
    /// axis's own.
    pub from: Option<&'static str>,
    /// What only the format row knows: the key it writes, the specifier the file
    /// holds, and the sample. `None` on the title, ticks, grid, zero and reverse
    /// rows and on the scale row.
    pub format: Option<FormatFacts>,
    /// What only the range row knows. `None` on the title, scale, format, ticks,
    /// grid, zero and reverse rows.
    pub range: Option<RangeFacts>,
    /// What colour's scale, pivot and steps rows carry, which the rows
    /// of the axes leave `None`.
    pub colour: Option<ColourScaleFacts>,
    /// What the chart draws in place of the value the row reads, where the
    /// value is one the file sets and brightfield cannot draw: `yScale: sqrt`
    /// reads `sqrt` and draws `linear`. The row and its cell carry the warning
    /// mark, and the foot says what is drawn instead. `None` where the chart
    /// draws what the row reads.
    pub drawn_instead: Option<&'static str>,
}

/// What only colour's scale, pivot and steps rows know.
#[derive(Clone, Debug, PartialEq)]
pub struct ColourScaleFacts {
    /// The pivot the file writes, else the one the chart drew. `None` off diverging.
    pub pivot: Option<f64>,
    /// brightfield's auto pivot for the column, from its load-time profile. On a
    /// diverging scale whose file writes no pivot it is the pivot the chart drew,
    /// so that file reads auto. `None` where neither is known.
    pub auto_pivot: Option<f64>,
    /// The count the file writes, else the default. `None` off steps, and on a
    /// stepped scale over colours the file writes, whose count they set.
    pub count: Option<usize>,
    /// Whether the scale is diverging, which the scheme row offers its own two
    /// schemes for.
    pub diverging: bool,
    /// The colours of the analyst's own `colorRange`, which the chart draws in
    /// place of any scheme and the scheme row reads as custom. `None` where the
    /// file writes brightfield's pair or no range.
    pub range: Option<Vec<[f32; 4]>>,
}

// Pivots and colours are finite where present, so `==` is reflexive.
impl Eq for ColourScaleFacts {}

impl ColourScaleFacts {
    /// Whether the pivot differs from auto at the precision the row shows it.
    #[must_use]
    pub fn pivot_set(&self) -> bool {
        match (self.pivot, self.auto_pivot) {
            (Some(pivot), Some(auto)) => pivot_text(pivot) != pivot_text(auto),
            _ => false,
        }
    }

    /// Whether the count differs from brightfield's five. `None` counts, a
    /// scale off steps or one whose colours set the count, are not set.
    #[must_use]
    pub fn steps_set(&self) -> bool {
        self.count
            .is_some_and(|count| count != DEFAULT_COLOUR_STEPS)
    }
}

/// What the format row carries beyond its value, read from the plot and the scale
/// the chart was drawn against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormatFacts {
    /// The plot attribute the row writes: `xTickFormat`.
    pub key: &'static str,
    /// The specifier the file holds for the axis, where it names a format the
    /// axis reads. The row's value is the preset it equals, or custom.
    pub specifier: Option<String>,
    /// The specifier the rule gives this axis's column from its type, which a
    /// file holding exactly it reads as `auto`, and which a file holding none
    /// shows as a suggestion. `None` for an unlabelled column, or until
    /// [`ChannelSettings::with_rule_formats`] has been told.
    pub rule: Option<String>,
    /// What the axis's largest drawn tick prints as under the row's format, drawn
    /// in muted ink beside the value. `None` where no scale has been drawn, or the
    /// axis draws no text a number format sets.
    pub sample: Option<String>,
}

/// The settings rows of the channels that have any: x, y and colour. The mark's
/// are not built, so it has no rows, and `Tab` leaves its list on its columns.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChannelSettings {
    x: Vec<SettingRow>,
    y: Vec<SettingRow>,
    colour: Vec<SettingRow>,
}

impl ChannelSettings {
    /// The rows of `plot`'s two axes, with `channels` saying what each axis
    /// holds and `spec` the params a lifted scale name resolves through. `path`
    /// is where `plot` stands in `spec`, which colour's legend row reads its
    /// placement by.
    ///
    /// Each value is the resolved one: the title is the resolver's
    /// override, suppression or derivation, the scale is the type the plot
    /// resolves to (and a name this build cannot draw reads as the file writes
    /// it, with the linear it is drawn as in [`SettingRow::drawn_instead`]), and
    /// the format is the one the judge reads.
    ///
    /// **No scale has been drawn here, so no judge speaks**: a by-name row
    /// carries no reason, and an axis of names or dates reads the type the plot
    /// resolves to. A window hands the scales its chart was drawn against to
    /// [`Self::of_plot_drawn`], which reads such an axis as band or time.
    #[must_use]
    pub fn of_plot(spec: &Spec, plot: &PlotNode, path: &str, channels: &ShelfChannels) -> Self {
        Self::of_plot_drawn(spec, plot, path, channels, &ScaleSet::new())
    }

    /// [`Self::of_plot`] with the scales `plot` was drawn against, which the
    /// render crate's judges are asked of: a row that does not apply to the axis
    /// those scales draw carries the reason.
    #[must_use]
    pub fn of_plot_drawn(
        spec: &Spec,
        plot: &PlotNode,
        path: &str,
        channels: &ShelfChannels,
        drawn: &ScaleSet,
    ) -> Self {
        Self::build(spec, plot, path, channels, drawn, None, None)
    }

    /// [`Self::of_plot_drawn`] with the marks `plot` drew, which colour's
    /// reverse row is judged by: the render crate's `colour_reverse_applies`
    /// says whether a dot is among them. **Without the marks no judge speaks**
    /// and the row carries no reason, as the axes' by-name rows carry none while
    /// nothing has been drawn.
    #[must_use]
    pub fn of_plot_marked(
        spec: &Spec,
        plot: &PlotNode,
        path: &str,
        channels: &ShelfChannels,
        drawn: &ScaleSet,
        marks: &[MarkKind],
    ) -> Self {
        Self::build(spec, plot, path, channels, drawn, Some(marks), None)
    }

    /// [`Self::of_plot_marked`] with the load-time profile of colour's column,
    /// which the scale row's auto pivot is read from. Without it the auto pivot
    /// is the one the chart drew.
    #[must_use]
    pub fn of_plot_profiled(
        spec: &Spec,
        plot: &PlotNode,
        path: &str,
        channels: &ShelfChannels,
        drawn: &ScaleSet,
        marks: &[MarkKind],
        moments: Option<&ColumnMoments>,
    ) -> Self {
        Self::build(spec, plot, path, channels, drawn, Some(marks), moments)
    }

    fn build(
        spec: &Spec,
        plot: &PlotNode,
        path: &str,
        channels: &ShelfChannels,
        drawn: &ScaleSet,
        marks: Option<&[MarkKind]>,
        moments: Option<&ColumnMoments>,
    ) -> Self {
        let titles = resolve_axis_titles(plot);
        let scales = read_plot_scales_in(plot, &spec.params);
        let domains = read_domains_in(plot, &spec.params);
        Self {
            x: axis_rows(
                plot,
                ShelfChannel::X,
                &titles.x,
                &scales.x,
                &channels.x,
                drawn,
                &domains.x,
            ),
            y: axis_rows(
                plot,
                ShelfChannel::Y,
                &titles.y,
                &scales.y,
                &channels.y,
                drawn,
                &domains.y,
            ),
            colour: colour_rows(
                spec,
                plot,
                path,
                channels.colour != Binding::Unset,
                drawn,
                marks,
                moments,
            ),
        }
    }

    /// These rows with the format each axis's column gets from its type
    /// (`x` and `y`, the rule's tick format, `None` for a column the rule gives
    /// no format). A format row whose file holds exactly that specifier reads
    /// `auto`, and every format row carries it for `auto` to write and for the
    /// row to suggest. A saved chart is not rewritten: its row reads `auto` only
    /// while the rule still gives what it holds.
    #[must_use]
    pub fn with_rule_formats(mut self, x: Option<&str>, y: Option<&str>) -> Self {
        for (rows, rule) in [(&mut self.x, x), (&mut self.y, y)] {
            let Some(row) = rows.iter_mut().find(|row| row.name == FORMAT_ROW) else {
                continue;
            };
            let Some(facts) = row.format.as_mut() else {
                continue;
            };
            facts.rule = rule.map(str::to_string);
            if rule.is_some() && facts.specifier.as_deref() == rule {
                row.value = AUTO.to_string();
                row.set = false;
            }
        }
        self
    }

    /// These rows with the counts of rows falling past each axis's fixed ends,
    /// read from the composed plot.
    #[must_use]
    pub fn with_rows_past(mut self, past: PastEnds) -> Self {
        self.set_rows_past(past);
        self
    }

    /// Update each axis's range row with the latest out-of-range counts from a
    /// re-composed plot (such as after a brush or zoom).
    pub fn set_rows_past(&mut self, past: PastEnds) {
        for (rows, counts) in [(&mut self.x, past.x), (&mut self.y, past.y)] {
            if let Some(facts) = rows
                .iter_mut()
                .find(|row| row.name == RANGE_ROW)
                .and_then(|row| row.range.as_mut())
            {
                facts.past = counts;
            }
        }
    }

    /// Every channel that has a settings list, in the order the band draws
    /// them: x, y, colour.
    pub const CHANNELS: [ShelfChannel; 3] =
        [ShelfChannel::X, ShelfChannel::Y, ShelfChannel::Colour];

    /// `channel`'s rows, in the order the list draws them. Empty for a channel
    /// with no settings list.
    #[must_use]
    pub fn rows(&self, channel: ShelfChannel) -> &[SettingRow] {
        match channel {
            ShelfChannel::X => &self.x,
            ShelfChannel::Y => &self.y,
            ShelfChannel::Colour => &self.colour,
            ShelfChannel::Mark => &[],
        }
    }

    /// How many settings are set across the chart.
    #[must_use]
    pub fn set_count(&self) -> usize {
        Self::CHANNELS
            .into_iter()
            .map(|ch| self.rows(ch).iter().filter(|r| r.set).count())
            .sum()
    }

    /// The channels that hold settings, `open` first and the others in the
    /// band's order behind it.
    #[must_use]
    pub fn set_channels(open: ShelfChannel) -> Vec<ShelfChannel> {
        let mut order = Vec::with_capacity(Self::CHANNELS.len());
        if Self::CHANNELS.contains(&open) {
            order.push(open);
        }
        for ch in Self::CHANNELS {
            if ch != open {
                order.push(ch);
            }
        }
        order
    }
}

/// The rows of colour: the head rows scheme, scale, legend and reverse, in that
/// order, each reading *auto* or the value the plot sets.
///
/// The scheme reads the name the resolver gives, and a name this build cannot
/// draw, like none, reads viridis, which is what the plot draws. It is the
/// analyst's when it is any other. **It does not apply to a colour that paints
/// names**, which the chart draws as a categorical scale with no ramp, so the
/// row is muted with its reason while the fill scale drawn is one. Reverse
/// reads the switch the resolver gives and applies to a colour of either kind,
/// reversing a ramp or the order of the categories; the render crate's
/// `colour_reverse_applies` says it does not when no dot is among `marks`, and
/// no judge speaks while `marks` are not handed in.
fn colour_rows(
    spec: &Spec,
    plot: &PlotNode,
    path: &str,
    bound: bool,
    drawn: &ScaleSet,
    marks: Option<&[MarkKind]>,
    moments: Option<&ColumnMoments>,
) -> Vec<SettingRow> {
    let scheme = resolve_colour_scheme_name(plot, &spec.params)
        .and_then(SequentialScheme::from_wire)
        .unwrap_or_default();
    let reverse = resolve_colour_reverse(plot, &spec.params);
    let names = matches!(drawn.get(Channel::Fill), Some(Scale::Colour { .. }));
    let row = |name, value, set, says, reason| SettingRow {
        name,
        value,
        set,
        reason,
        by_name: false,
        kind: SettingKind::Enumerated,
        says,
        from: None,
        format: None,
        range: None,
        colour: None,
        drawn_instead: None,
    };
    // A plot with nothing on colour has no scale, domain, pivot or steps to set:
    // those rows are muted with the reason, before any other they would give.
    let unbound = |reason: &str| (!bound).then(|| reason.to_string());
    let diverging = resolve_colour_scale_diverging(plot, &spec.params);
    let quantize = resolve_colour_scale_quantize(plot, &spec.params);
    let drawn_pivot = match drawn.get(Channel::Fill) {
        Some(Scale::Diverging { pivot, .. }) => Some(*pivot),
        _ => None,
    };
    let written_pivot = resolve_colour_pivot(plot, &spec.params);
    let facts = ColourScaleFacts {
        pivot: diverging.then(|| written_pivot.or(drawn_pivot)).flatten(),
        // A file that writes no pivot leaves the chart to pick its own, so the
        // pivot it drew is the auto one: nothing in the file is the analyst's
        // beyond the scale.
        auto_pivot: if diverging && written_pivot.is_none() {
            drawn_pivot.or_else(|| moments.map(auto_pivot))
        } else {
            moments.map(auto_pivot).or(drawn_pivot)
        },
        // Colours the file writes set a stepped scale's count, so there is no
        // count to show, compare or type.
        count: (quantize && drawn_colour_range(spec, plot).is_none())
            .then(|| resolve_colour_steps(plot, &spec.params).unwrap_or(DEFAULT_COLOUR_STEPS)),
        diverging,
        range: own_colour_range(spec, plot),
    };
    // With nothing on colour the file's scale and domain keys draw nothing, and
    // the muted rows offer no way to clear them: those rows read their auto,
    // unset, as the legend row does.
    let files_scale = files_own_word(
        plot.attributes.get("colorScale"),
        &["linear", "diverging", "quantize"],
    );
    let scale_word = if !bound {
        "linear"
    } else if let Some(word) = files_scale.as_deref() {
        word
    } else if diverging {
        "diverging"
    } else if quantize {
        "steps"
    } else {
        "linear"
    };
    // A word the file writes that no renderer here draws, such as `symlog`,
    // draws the linear ramp: the row keeps the file's word and warns. A `$param`
    // is judged by the value it holds now.
    let undrawn = bound
        && files_scale.is_some()
        && plot
            .attributes
            .get("colorScale")
            .map(|value| match value {
                SpecValue::Param(param) => match spec.params.get(&param.0) {
                    Some(ParamNode::Value(held)) => held,
                    _ => value,
                },
                _ => value,
            })
            .is_some_and(|value| read_colour_scale(value) == ColourScaleReading::Unknown);
    let scale = SettingRow {
        colour: Some(facts.clone()),
        drawn_instead: undrawn.then_some("linear"),
        ..row(
            SCALE_ROW,
            scale_word.to_string(),
            scale_word != "linear",
            COLOUR_SCALE_SAYS,
            unbound(SCALE_UNBOUND)
                .or_else(|| files_scale.as_ref().map(|_| SCALE_THE_FILES.to_string()))
                .or_else(|| names.then(|| SCALE_NAMES.to_string())),
        )
    };
    // Each parameter row is set by its own value on its own scale, so a muted
    // row never shows the other's dot. The scale is the one the file resolves
    // to, a `$param`'s included, and with nothing on colour neither is set.
    let pivot_set = bound && diverging && facts.pivot_set();
    // Over colours of the analyst's own, the chart draws one step per colour
    // and leaves `colorN` unread, so the steps row has no count to set.
    let own_steps = quantize && facts.count.is_none();
    let steps_set = bound && quantize && !own_steps && facts.steps_set();
    let pivot = SettingRow {
        by_name: true,
        kind: SettingKind::Typed,
        colour: Some(facts.clone()),
        ..row(
            PIVOT_ROW,
            facts.pivot.map(pivot_text).unwrap_or_default(),
            pivot_set,
            PIVOT_SAYS,
            unbound(PIVOT_UNBOUND).or_else(|| (!diverging).then(|| PIVOT_OFF.to_string())),
        )
    };
    let steps = SettingRow {
        by_name: true,
        kind: SettingKind::Typed,
        colour: Some(facts.clone()),
        ..row(
            STEPS_ROW,
            facts.count.map(|n| n.to_string()).unwrap_or_default(),
            steps_set,
            STEPS_SAYS,
            unbound(STEPS_UNBOUND)
                .or_else(|| (!quantize).then(|| STEPS_OFF.to_string()))
                .or_else(|| own_steps.then(|| STEPS_OWN_COLOURS.to_string())),
        )
    };
    // Colours of the analyst's own are drawn in place of any scheme, on every
    // scale, so the row reads them as custom, set. A diverging scale with no
    // scheme is drawn in brightfield's pair, which is its auto; one that names a
    // scheme reads it, and `rdbu` is the one the strip offers.
    let scheme_row = if facts.range.is_some() {
        SettingRow {
            colour: Some(facts.clone()),
            ..row(
                SCHEME_ROW,
                CUSTOM_RANGE.to_string(),
                true,
                SCHEME_CUSTOM_SAYS,
                names.then(|| SCHEME_NAMES.to_string()),
            )
        }
    } else if diverging {
        let named =
            resolve_colour_scheme_name(plot, &spec.params).and_then(SequentialScheme::from_wire);
        SettingRow {
            colour: Some(facts.clone()),
            ..row(
                SCHEME_ROW,
                named
                    .map_or(OWN_PAIR, SequentialScheme::wire_name)
                    .to_string(),
                named.is_some(),
                SCHEME_DIVERGING_SAYS,
                names.then(|| SCHEME_NAMES.to_string()),
            )
        }
    } else {
        row(
            SCHEME_ROW,
            scheme.wire_name().to_string(),
            scheme != SequentialScheme::default(),
            SCHEME_SAYS,
            names.then(|| SCHEME_NAMES.to_string()),
        )
    };
    let fixed = matches!(
        plot.attributes.get("colorDomain"),
        Some(SpecValue::String(word)) if word == "Fixed"
    );
    let files_domain = files_own_word(plot.attributes.get("colorDomain"), &["Fixed"]);
    let set_ends = match plot.attributes.get("colorDomain").and_then(colour_domain) {
        Some(ColourDomain::Ends(lo, hi)) => Ends::new(lo, hi),
        _ => None,
    };
    let drawn_ends = match drawn.get(Channel::Fill) {
        Some(
            Scale::Sequential {
                domain_min,
                domain_max,
                ..
            }
            | Scale::Diverging {
                domain_min,
                domain_max,
                ..
            }
            | Scale::Quantized {
                domain_min,
                domain_max,
                ..
            },
        ) => Ends::new(*domain_min, *domain_max),
        _ => None,
    };
    let domain = SettingRow {
        by_name: true,
        kind: SettingKind::Typed,
        range: Some(RangeFacts {
            key: "colorDomain",
            drawn: drawn_ends,
            set: set_ends,
            log: false,
            past: EndCounts::default(),
        }),
        ..row(
            DOMAIN_ROW,
            match (bound, fixed, set_ends, &files_domain) {
                (true, true, _, _) => FIXED_DOMAIN.to_string(),
                (true, false, Some(ends), _) => ends_text(ends),
                (true, false, None, Some(word)) => word.clone(),
                _ => AUTO.to_string(),
            },
            bound && (fixed || set_ends.is_some() || files_domain.is_some()),
            DOMAIN_SAYS,
            unbound(DOMAIN_UNBOUND)
                .or_else(|| files_domain.as_ref().map(|_| DOMAIN_THE_FILES.to_string()))
                .or_else(|| names.then(|| DOMAIN_NAMES.to_string())),
        )
    };
    // A plot that paints nothing by colour has no legend to place: the row reads
    // the auto it would be given, muted, and writes nothing.
    let placed = if bound {
        colour_legend_placement(spec, path).wire_name()
    } else {
        LEGEND_STEPS[0]
    };
    vec![
        scheme_row,
        scale,
        row(
            LEGEND_ROW,
            placed.to_string(),
            placed != LEGEND_STEPS[0],
            LEGEND_SAYS,
            (!bound).then(|| LEGEND_UNBOUND.to_string()),
        ),
        row(
            REVERSE_ROW,
            if reverse { ON } else { OFF }.to_string(),
            reverse,
            COLOUR_REVERSE_SAYS,
            marks
                .is_some_and(|marks| !colour_reverse_applies(marks))
                .then(|| COLOUR_REVERSE_DOTS.to_string()),
        ),
        pivot,
        steps,
        domain,
    ]
}

/// The rows of one axis: the head rows, title, scale, range and format, in that
/// order, and the four found by name, ticks, grid, zero and reverse, behind them.
fn axis_rows(
    plot: &PlotNode,
    axis: ShelfChannel,
    title: &AxisTitle,
    reading: &ScaleReading,
    binding: &Binding,
    drawn: &ScaleSet,
    domain: &DomainReading,
) -> Vec<SettingRow> {
    // brightfield's own title is the name of the column the axis holds.
    let derived = match binding {
        Binding::Column(name) => Some(name.as_str()),
        Binding::Unset | Binding::Expression => None,
    };
    let (title_value, title_set) = match title {
        AxisTitle::Derive => (derived.unwrap_or(NO_TITLE).to_string(), false),
        AxisTitle::Override(text) => (text.clone(), derived != Some(text.as_str())),
        AxisTitle::Suppress => (NO_TITLE.to_string(), derived.is_some()),
    };
    let format_key = TICK_FORMAT_KEYS
        .iter()
        .find(|(channel, _)| *channel == axis)
        .map(|(_, key)| *key);
    let written = format_key.and_then(|key| plot.attributes.get(key));
    // The format the file names and the axis reads, and the specifier it names
    // it by: a preset's name where a preset writes exactly it, and custom where
    // none does, a date format included.
    let (format_value, format_set, format_read, specifier) =
        match (written.map(read_tick_format), written) {
            (Some(TickFormatReading::Format(read)), Some(SpecValue::String(text))) => (
                format_preset(text).to_string(),
                true,
                Some(read),
                Some(text.clone()),
            ),
            _ => (DEFAULT_FORMAT.to_string(), false, None, None),
        };
    let row = |name, value, set, kind, says| SettingRow {
        name,
        value,
        set,
        reason: None,
        by_name: false,
        kind,
        says,
        from: None,
        format: None,
        range: None,
        colour: None,
        drawn_instead: None,
    };
    // The scale the chart draws: band for names and time for dates, which are
    // brightfield's own choice and so leave the row unset, and otherwise the
    // type the plot resolves to.
    let scale = reading.scale();
    let channel = if axis == ShelfChannel::X {
        Channel::X
    } else {
        Channel::Y
    };
    let (scale_value, scale_says) = match drawn.get(channel) {
        Some(named @ Scale::Band { .. }) if matches!(axis_kind(named), Some(AxisKind::Date)) => {
            (BAND_SCALE, SCALE_SAYS_BAND_DAYS)
        }
        Some(Scale::Band { .. }) => (BAND_SCALE, SCALE_SAYS_BAND),
        Some(Scale::Time { .. }) => (TIME_SCALE, SCALE_SAYS_TIME),
        _ => (scale.wire_name(), SCALE_SAYS),
    };
    // The range: the file's two ends, or the ends the axis was drawn over, which
    // an axis of names, an axis of dates and a map do not take.
    let scale_drawn = drawn.get(channel);
    let set_ends = match domain {
        DomainReading::Ends { lo, hi, .. } => Ends::new(*lo, *hi),
        _ => None,
    };
    let range_from = match domain {
        DomainReading::Ends {
            key: "xyDomain", ..
        } => Some("xyDomain"),
        _ => None,
    };
    let range_reason = if axis_keys_apply(drawn) {
        match scale_drawn {
            Some(named @ Scale::Band { .. })
                if matches!(axis_kind(named), Some(AxisKind::Date)) =>
            {
                Some(RANGE_DATES.to_string())
            }
            Some(Scale::Band { .. }) => Some(RANGE_NAMES.to_string()),
            Some(Scale::Time { .. }) => Some(RANGE_DATES.to_string()),
            _ => None,
        }
    } else {
        Some(PROJECTED.to_string())
    };
    let drawn_over = scale_drawn.and_then(drawn_ends);
    let range_row = SettingRow {
        reason: range_reason,
        from: range_from,
        range: Some(RangeFacts {
            key: row_key(axis, RANGE_ROW).unwrap_or("xDomain"),
            drawn: drawn_over,
            set: set_ends,
            log: matches!(scale_drawn, Some(Scale::Log { .. }))
                || (scale_drawn.is_none() && scale == ScaleType::Log),
            past: EndCounts::default(),
        }),
        ..row(
            RANGE_ROW,
            set_ends.or(drawn_over).map_or_else(String::new, ends_text),
            set_ends.is_some(),
            SettingKind::Typed,
            RANGE_SAYS,
        )
    };
    let mut rows = vec![
        row(
            TITLE_ROW,
            title_value,
            title_set,
            SettingKind::Typed,
            TITLE_SAYS,
        ),
        // A name the file sets and this build cannot draw reads as the file
        // writes it, set, with the linear it is drawn as said beside it. An axis
        // of names or dates draws its own scale whatever the file names, as it
        // does for log, so the row reads that scale.
        match reading.undrawn() {
            Some(name) if scale_value == scale.wire_name() => SettingRow {
                drawn_instead: Some(scale_value),
                ..row(
                    SCALE_ROW,
                    name.to_string(),
                    true,
                    SettingKind::Enumerated,
                    scale_says,
                )
            },
            _ => row(
                SCALE_ROW,
                scale_value.to_string(),
                scale != ScaleType::Linear,
                SettingKind::Enumerated,
                scale_says,
            ),
        },
        range_row,
        SettingRow {
            format: format_key.map(|key| FormatFacts {
                key,
                specifier,
                rule: None,
                // The axis's own top tick, which the same call the chart was
                // drawn through reads off the scale it was drawn against: no
                // scale drawn, no sample.
                sample: drawn.get(channel).and_then(|scale| {
                    let target = resolve_tick_counts(plot);
                    let target = if axis == ShelfChannel::X {
                        target.x_target()
                    } else {
                        target.y_target()
                    };
                    top_tick_text(scale, target, format_read.as_ref())
                }),
            }),
            ..row(
                FORMAT_ROW,
                format_value,
                format_set,
                SettingKind::Enumerated,
                FORMAT_SAYS,
            )
        },
    ];
    rows.extend(by_name_rows(plot, axis, drawn));
    rows
}

/// The rows found by name on one axis: ticks, grid, zero and reverse, each
/// reading *auto* or the value the plot sets, and carrying the reason where the
/// render crate's judge says the key does not apply to the axis `drawn` holds.
fn by_name_rows(plot: &PlotNode, axis: ShelfChannel, drawn: &ScaleSet) -> [SettingRow; 4] {
    let x = axis == ShelfChannel::X;
    let channel = if x { Channel::X } else { Channel::Y };
    let scale = drawn.get(channel);
    let projected = !axis_keys_apply(drawn);

    let ticks = {
        let asked = resolve_tick_counts(plot);
        if x {
            asked.x
        } else {
            asked.y
        }
    };
    let grid = {
        let lines = resolve_grid_lines(plot);
        if x {
            lines.x
        } else {
            lines.y
        }
    };
    let zero = {
        let ends = resolve_axis_ends(plot);
        if x {
            ends.x.zero
        } else {
            ends.y.zero
        }
    };
    let reverse = {
        let turned = resolve_axis_reverse(plot);
        if x {
            turned.x
        } else {
            turned.y
        }
    };
    let word = |on: bool| if on { ON } else { OFF }.to_string();
    let row = |name, value, set, kind, says, reason| SettingRow {
        name,
        value,
        set,
        reason,
        by_name: true,
        kind,
        says,
        from: None,
        format: None,
        range: None,
        colour: None,
        drawn_instead: None,
    };
    let grid_key = if x { "xGrid" } else { "yGrid" };
    let grid_from = (!plot.attributes.contains_key(grid_key)
        && plot.attributes.contains_key("grid"))
    .then_some("grid");

    let ticks_reason = if projected {
        Some(PROJECTED.to_string())
    } else {
        scale
            .filter(|scale| !tick_count_applies(scale))
            .map(ticks_reason)
    };
    let zero_reason = if projected {
        Some(PROJECTED.to_string())
    } else {
        scale
            .filter(|scale| !axis_ends_apply(scale))
            .map(zero_reason)
    };
    [
        row(
            TICKS_ROW,
            ticks.unwrap_or(DEFAULT_TICK_COUNT).to_string(),
            ticks.is_some_and(|count| count != DEFAULT_TICK_COUNT),
            SettingKind::Typed,
            TICKS_SAYS,
            ticks_reason,
        ),
        SettingRow {
            from: grid_from,
            format: None,
            ..row(
                GRID_ROW,
                word(grid),
                !grid,
                SettingKind::Enumerated,
                GRID_SAYS,
                projected.then(|| PROJECTED.to_string()),
            )
        },
        row(
            ZERO_ROW,
            word(zero),
            zero,
            SettingKind::Enumerated,
            ZERO_SAYS,
            zero_reason,
        ),
        row(
            REVERSE_ROW,
            word(reverse),
            reverse,
            SettingKind::Enumerated,
            REVERSE_SAYS,
            (!axis_reverse_applies(drawn)).then(|| PROJECTED.to_string()),
        ),
    ]
}

/// The reason a key does not apply under a map projection, which every key of
/// the four shares: the plot's x and y are the projection's, and there is no
/// axis to set.
const PROJECTED: &str = "a map's x and y are its projection, which has no axis to set";

/// What the axis `scale` is, said with its article: the words a reason names the
/// axis it does not apply to by.
fn axis_phrase(scale: &Scale) -> &'static str {
    match scale {
        Scale::Log { .. } => "a log axis",
        Scale::Symlog { .. } => "a symlog axis",
        Scale::Time { .. } => "a time axis",
        Scale::Band { .. } => match axis_kind(scale) {
            Some(AxisKind::Date) => "an axis of days",
            _ => "an axis of names",
        },
        _ => "this axis",
    }
}

/// Why a tick count does not aim the ticks of `scale`, an axis
/// `tick_count_applies` has judged one it does not reach: a band has a tick for
/// each category, and a log or symlog axis one for each decade.
fn ticks_reason(scale: &Scale) -> String {
    let phrase = axis_phrase(scale);
    match scale {
        Scale::Band { .. } => {
            format!("{phrase} has a tick for each, which a count does not change")
        }
        Scale::Log { .. } | Scale::Symlog { .. } => {
            format!("{phrase} ticks at each decade, which a count does not change")
        }
        _ => format!("{phrase} does not tick to a count"),
    }
}

/// Why zero does not move the ends of `scale`, an axis `axis_ends_apply` has
/// judged one it does not: a linear axis's alone.
fn zero_reason(scale: &Scale) -> String {
    format!(
        "only a linear axis reaches zero, and this is {}",
        axis_phrase(scale)
    )
}

// ---------------------------------------------------------------------------
// The column list.
// ---------------------------------------------------------------------------

/// One column of the table, as the list offers it.
#[derive(Clone, Debug, PartialEq)]
pub struct ListColumn {
    /// The column's name.
    pub name: String,
    /// What the row says at its trailing end: the column's type — unless
    /// [`Self::moments`] is held, which the row draws a rug of in its place.
    pub kind: String,
    /// The numbers behind the column's spread, from the same profile the grid
    /// head's rug is drawn from. `Some` for a column the engine defines moments
    /// over, which is a numeric column with a value in it; `None` for any other,
    /// whose row keeps its type.
    pub moments: Option<ColumnMoments>,
}

/// What the window asks the list to open on.
#[derive(Clone, Debug)]
pub struct ColumnListRequest {
    /// The tile the cell belongs to, as the heading names it.
    pub tile: String,
    /// The channel whose list opens.
    pub channel: ShelfChannel,
    /// What each channel of the tile's mark is bound to, so the cursor opens on
    /// the column the channel holds and a switch of channel finds the next one's.
    pub channels: ShelfChannels,
    /// The table's columns, in the table's order.
    pub columns: Vec<ListColumn>,
}

/// What a key or a click decided, for the window to act on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListReport {
    /// The cursor moved to this column — by a key, or by the pointer moving
    /// over its row — which the chart draws as a preview.
    Moved(String),
    /// `Enter`, or a click on its row, kept this column.
    Kept(String),
    /// `Esc` with the query empty: the reader backs out of the list.
    BackedOut,
    /// A channel's letter named this channel, and the list moved onto it.
    GoTo(ShelfChannel),
    /// `h` or `l` named the channel beside, and the list stays open on it.
    Beside(ShelfChannel),
    /// `u`, or `⌘Z` from the query: take back the last kept column, which is
    /// the window's to do, as the kept columns are the window's.
    Undo,
    /// `Tab` turned the list to this tab. A column the cursor was previewing
    /// belongs to the columns, so the window backs it out when the list turns
    /// to the settings; turning back, the list reports the column its cursor
    /// lands on as it does when the query moves it.
    Turned(ListTab),
    /// A settings row was stepped, by `h` `l` or a click on its value, set to a
    /// value typed into its field and kept by `Enter`, or put back to auto by
    /// `⌫`: the window writes it to the plot.
    Set(RowEdit),
    /// A typed row's field holds a value the chart can draw: draw it, without
    /// keeping it. `None` takes the preview back, because the field was dropped,
    /// emptied, or holds a value the row refuses.
    Preview(Option<RowEdit>),
    /// The range row refused a range the axis cannot draw, and the field stays
    /// open: the window drops any preview, while the status band derives its
    /// refusal line each frame from the open field.
    Refused(String),
}

/// Which of its three states a channel's list is in: the table's columns, the
/// channel's settings, or every setting set on the chart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListTab {
    /// The table's columns, offered to the channel.
    Columns,
    /// The channel's settings rows.
    Settings,
    /// Every value set on the chart, under its channel's name, the open
    /// channel's first.
    Set,
}

impl ListTab {
    /// The word the tab strip prints for this tab. On [`Self::Set`] the strip
    /// follows the word with the count of set rows across the chart.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Columns => "columns",
            Self::Settings => "settings",
            Self::Set => "set",
        }
    }
}

/// **A typed settings row's field while it is open**: the title's words or the
/// tick count, being typed.
///
/// The field opens on `Enter` with the row's value selected, so the first thing
/// typed replaces it and `⌫` clears it. While it is open it has the keys, as the
/// query line does: a letter is text, `Enter` keeps the value, `Esc` drops it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowField {
    /// The row the field is on: `title` or `ticks`.
    pub row: &'static str,
    /// What has been typed.
    pub text: String,
    /// Whether the whole text is selected, which the first key typed replaces.
    pub selected: bool,
    /// The sentence the row prints under itself while the field holds a value
    /// the row refuses, in words.
    pub refusal: Option<String>,
    /// The range row's second field. `None` on a row that holds one field.
    pub ends: Option<EndFields>,
}

/// Which end of a range the open field is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// The low end, which opens first.
    Low,
    /// The high end, which `Enter` on the low moves to.
    High,
}

/// **The range row's two fields**: [`RowField::text`] holds the end under the
/// caret, and this holds the text of the other, so both are drawn side by side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndFields {
    /// The end the caret is in.
    pub on: End,
    /// What the other field holds.
    pub other: String,
}

/// The list of a channel's columns, with a query line.
///
/// Two states say who has the keys. While the rows have them, a letter is a
/// verb: `j` `k` move the cursor, `h` `l` and the channel letters go to another
/// channel, `/` gives the keys to the query. While the query has them, a letter
/// is text, and `Enter`, `Esc`, `Backspace` and the up and down arrows act as
/// keys: `a_letter_typed_in_the_query_is_text_and_not_a_verb` holds it.
/// The rows hold no query: leaving the query clears it.
#[derive(Clone, Debug)]
pub struct ColumnList {
    /// The verbs a key performed since the model last took them.
    keys_answered: Vec<&'static str>,
    tile: String,
    channel: ShelfChannel,
    channels: ShelfChannels,
    columns: Vec<ListColumn>,
    /// Every Mosaic mark, with why a greyed-out one cannot draw on the current
    /// plot. Populated with [`default_marks`] until [`Self::set_marks`] hands
    /// in the plot's own assessment.
    marks: Vec<ListMark>,
    query: String,
    querying: bool,
    /// The row under the cursor, as an index into `columns` (or `marks` when
    /// `channel == ShelfChannel::Mark`).
    cursor: Option<usize>,
    /// The cursor moved, so the next frame scrolls its row into view.
    scroll: bool,
    /// Which list is showing: the columns, the channel's settings, or every
    /// setting set on the chart.
    tab: ListTab,
    /// What the settings of x, y and colour read, handed in by the window, which
    /// holds the plot. Empty until [`Self::set_settings`], and then a channel with no
    /// rows has no settings tab.
    settings: ChannelSettings,
    /// The settings row under the cursor, as an index into the channel's rows.
    row: Option<usize>,
    /// The set row under the cursor on [`ListTab::Set`], as `(channel, index)`
    /// into that channel's rows.
    set_row: Option<(ShelfChannel, usize)>,
    /// A row kept visible on [`ListTab::Set`] after a step or scheme pick put
    /// it back to auto, so a second `h` or `l` acts on that row rather than
    /// jumping to whichever row shifted into its slot
    /// (`stepping_a_set_row_to_auto_keeps_it_under_the_cursor_until_moved`).
    set_pinned: Option<(ShelfChannel, &'static str)>,
    /// The open field of a typed row, which has the keys while it is open.
    field: Option<RowField>,
    /// The channel that owns the row whose field is open.
    field_channel: Option<ShelfChannel>,
}

impl ColumnList {
    /// A list open on `request`'s channel, the cursor on the column it holds.
    #[must_use]
    pub fn new(request: ColumnListRequest) -> Self {
        let mut list = Self {
            keys_answered: Vec::new(),
            tile: request.tile,
            channel: request.channel,
            channels: request.channels,
            columns: request.columns,
            marks: default_marks(),
            query: String::new(),
            querying: false,
            cursor: None,
            scroll: true,
            tab: ListTab::Columns,
            settings: ChannelSettings::default(),
            row: None,
            set_row: None,
            set_pinned: None,
            field: None,
            field_channel: None,
        };
        list.cursor = list.held();
        list
    }

    /// Hand the list every Mosaic mark judged against the plot on the shelf.
    /// When the list is on the mark cell with nothing typed, the cursor moves
    /// to the mark the plot holds now; with a query typed, the cursor stays on
    /// the same mark kind across reordering.
    pub fn set_marks(&mut self, marks: Vec<ListMark>) {
        let prev_kind = self
            .is_marks()
            .then(|| self.cursor.and_then(|i| self.marks.get(i)).map(|m| m.kind))
            .flatten();
        self.marks = marks;
        if self.is_marks() {
            if self.query.is_empty() {
                self.cursor = self.held();
                self.scroll = true;
            } else {
                self.cursor = prev_kind
                    .and_then(|k| self.marks.iter().position(|m| m.kind == k))
                    .or_else(|| {
                        let (order, matched) = self.order();
                        (matched > 0).then(|| order[0])
                    });
            }
        }
    }

    /// The marks offered on the mark cell's list, in their default order.
    #[must_use]
    pub fn marks(&self) -> &[ListMark] {
        &self.marks
    }

    /// Whether the list is open on the mark cell rather than a column channel.
    fn is_marks(&self) -> bool {
        self.channel == ShelfChannel::Mark
    }

    /// Hand the list what the settings of x, y and colour read. The cursor's row stays where
    /// it is, as an index, and moves to the first row if the rows are fewer. On the set tab,
    /// the cursor stays on the same `(channel, row)` if still set, else lands on the same
    /// visual position among the remaining set rows (or clears to `None` once the list empties,
    /// as `window_set_tab_lists_resets_and_undoes_across_channels` checks).
    pub fn set_settings(&mut self, settings: ChannelSettings) {
        let prev_set_order = self.set_order();
        let prev_set_pos = self
            .set_row
            .and_then(|cur| prev_set_order.iter().position(|item| *item == cur));
        let prev_set_target = self
            .set_row
            .and_then(|(ch, i)| self.settings.rows(ch).get(i).map(|r| (ch, r.name)));
        self.settings = settings;
        let rows = self.settings.rows(self.channel).len();
        if self.tab != ListTab::Columns && rows == 0 {
            self.tab = ListTab::Columns;
        }
        if self.tab != ListTab::Set {
            self.set_pinned = None;
        }
        self.row = self.row.filter(|r| *r < rows);
        if self.tab == ListTab::Settings && self.row.is_none() {
            self.row = self.setting_order().first().copied();
        }
        let new_set_order = self.set_order();
        self.set_row = prev_set_target
            .and_then(|(ch, name)| {
                new_set_order
                    .iter()
                    .copied()
                    .find(|&(c, i)| c == ch && self.settings.rows(c)[i].name == name)
            })
            .or_else(|| {
                prev_set_pos
                    .filter(|_| !new_set_order.is_empty())
                    .map(|pos| new_set_order[pos.min(new_set_order.len() - 1)])
            })
            .or_else(|| new_set_order.first().copied());
        if self.field.is_some() && self.active_setting().is_none() {
            self.field = None;
            self.field_channel = None;
        }
    }

    /// Update the out-of-range row counts held on the x and y range rows
    /// without disturbing the list's tab, cursor, or open field.
    pub fn set_rows_past(&mut self, past: PastEnds) {
        self.settings.set_rows_past(past);
    }

    /// **Turn the list to the channel's settings with the cursor on `row`**, as
    /// `Tab` and then `j` for each row down would: a click on a part of the
    /// axis lands on the row that part belongs to. The query and an open field
    /// are dropped, because the rows it narrowed to are not the ones the click
    /// asked for. Says whether the channel has a settings row of that name; a
    /// channel without one stays on the tab it was on.
    pub fn open_on_row(&mut self, row: &str) -> bool {
        let Some(at) = self.settings().iter().position(|r| r.name == row) else {
            return false;
        };
        self.query.clear();
        self.querying = false;
        self.field = None;
        self.field_channel = None;
        self.set_pinned = None;
        self.tab = ListTab::Settings;
        self.row = Some(at);
        self.scroll = true;
        true
    }

    /// The tab the list is on.
    #[must_use]
    pub fn tab(&self) -> ListTab {
        self.tab
    }

    /// The channel's settings rows, in the channel's order.
    #[must_use]
    pub fn settings(&self) -> &[SettingRow] {
        self.settings.rows(self.channel)
    }

    /// The channel and settings row under the cursor, on either the settings
    /// tab or the set tab.
    fn active_setting(&self) -> Option<(ShelfChannel, &SettingRow)> {
        match self.tab {
            ListTab::Set => self
                .set_row
                .and_then(|(ch, i)| self.settings.rows(ch).get(i).map(|r| (ch, r))),
            ListTab::Settings | ListTab::Columns => self
                .row
                .and_then(|i| self.settings().get(i).map(|r| (self.channel, r))),
        }
    }

    /// The settings row under the cursor, on either the settings tab or the set
    /// tab.
    #[must_use]
    pub fn setting_cursor(&self) -> Option<&SettingRow> {
        self.active_setting().map(|(_, row)| row)
    }

    /// The channel of the settings row under the cursor, on either the settings
    /// tab or the set tab.
    #[must_use]
    pub fn setting_cursor_channel(&self) -> Option<ShelfChannel> {
        self.active_setting().map(|(ch, _)| ch)
    }

    /// Whether the list has a settings tab: the channel has rows to show.
    fn has_settings(&self) -> bool {
        !self.settings().is_empty()
    }

    /// The settings rows in the order the list draws them, as indices into
    /// [`Self::settings`]: with no query the channel's head rows in the
    /// channel's order, and with one the rows, found by name or not, whose name
    /// begins with the letters, then those that hold them. A row the query does
    /// not match is not drawn, as it is a name being looked for among a handful
    /// and not a column among a table's.
    fn setting_order(&self) -> Vec<usize> {
        let rows = self.settings();
        let all: Vec<usize> = (0..rows.len()).collect();
        if self.query.is_empty() {
            return all.into_iter().filter(|i| !rows[*i].by_name).collect();
        }
        let named = |i: &usize| rows[*i].name.to_lowercase();
        let mut order: Vec<usize> = all
            .iter()
            .copied()
            .filter(|i| named(i).starts_with(&self.query))
            .collect();
        order.extend(
            all.iter()
                .copied()
                .filter(|i| !named(i).starts_with(&self.query) && named(i).contains(&self.query)),
        );
        order
    }

    /// The set rows across the chart in the order [`ListTab::Set`] draws them:
    /// grouped under their channels with the open channel first and the others
    /// in the band's order, narrowed by the query when one is typed. A row
    /// pinned by a step to auto stays in place until the cursor moves off it.
    fn set_order(&self) -> Vec<(ShelfChannel, usize)> {
        let mut order = Vec::new();
        for channel in ChannelSettings::set_channels(self.channel) {
            let rows = self.settings.rows(channel);
            let set_indices: Vec<usize> = (0..rows.len())
                .filter(|&i| rows[i].set || self.set_pinned == Some((channel, rows[i].name)))
                .collect();
            if self.query.is_empty() {
                order.extend(set_indices.into_iter().map(|i| (channel, i)));
            } else {
                let named = |i: &usize| rows[*i].name.to_lowercase();
                order.extend(
                    set_indices
                        .iter()
                        .copied()
                        .filter(|i| named(i).starts_with(&self.query))
                        .map(|i| (channel, i)),
                );
                order.extend(
                    set_indices
                        .iter()
                        .copied()
                        .filter(|i| {
                            !named(i).starts_with(&self.query) && named(i).contains(&self.query)
                        })
                        .map(|i| (channel, i)),
                );
            }
        }
        order
    }

    /// The channel the list is on.
    #[must_use]
    pub fn channel(&self) -> ShelfChannel {
        self.channel
    }

    /// The tile the heading names.
    #[must_use]
    pub fn tile(&self) -> &str {
        &self.tile
    }

    /// What has been typed.
    #[must_use]
    pub fn query(&self) -> &str {
        &self.query
    }

    /// Whether the query has the keys.
    #[must_use]
    pub fn querying(&self) -> bool {
        self.querying
    }

    /// The open field of a typed settings row, with what has been typed in it.
    #[must_use]
    pub fn field(&self) -> Option<&RowField> {
        self.field.as_ref()
    }

    /// Whether text typed is taken as text: the query has the keys, or a typed
    /// row's field is open. The window leaves every key of such a frame to the
    /// list.
    #[must_use]
    pub fn typing(&self) -> bool {
        self.querying || self.field.is_some()
    }

    /// The channels the plot now binds, after an edit the list did not make
    /// — a column kept taken back. With nothing typed the cursor goes to the
    /// column its channel holds now; a query typed keeps the cursor where the
    /// query put it. Reports nothing: the page is already drawn from the
    /// channels the list was handed.
    pub fn rebind(&mut self, channels: ShelfChannels) {
        self.channels = channels;
        if self.query.is_empty() {
            self.cursor = self.held();
            self.scroll = true;
        }
    }

    /// The channels the plot now binds after a keep landed late, and the
    /// settings and marks read from them, as [`Self::rebind`],
    /// [`Self::set_settings`] and [`Self::set_marks`] take them. A cursor
    /// resting on the row the list held, with no query, goes to the row it
    /// holds now, as [`Self::rebind`] puts it; one the reader moved off it
    /// stays where it is, on the mark cell on the same mark kind, since moving
    /// it would undo the move.
    pub fn rehold(
        &mut self,
        channels: ShelfChannels,
        settings: Option<ChannelSettings>,
        marks: Option<Vec<ListMark>>,
    ) {
        let on_held = self.query.is_empty() && self.cursor == self.held();
        let cursor = self.cursor;
        let mark = self
            .is_marks()
            .then(|| self.cursor.and_then(|i| self.marks.get(i)).map(|m| m.kind))
            .flatten();
        self.channels = channels;
        if let Some(settings) = settings {
            self.set_settings(settings);
        }
        if let Some(marks) = marks {
            self.set_marks(marks);
        }
        if on_held {
            self.cursor = self.held();
            self.scroll = true;
        } else if self.is_marks() {
            self.cursor = mark
                .and_then(|k| self.marks.iter().position(|m| m.kind == k))
                .or(self.cursor);
        } else {
            self.cursor = cursor;
        }
    }

    /// The column (or mark, on the mark cell) under the cursor.
    #[must_use]
    pub fn cursor(&self) -> Option<&str> {
        if self.is_marks() {
            self.cursor
                .and_then(|i| self.marks.get(i))
                .map(|m| m.kind.wire_name())
        } else {
            self.cursor
                .and_then(|i| self.columns.get(i))
                .map(|c| c.name.as_str())
        }
    }

    /// The column (or mark, on the mark cell) the list's channel holds: the
    /// row the list marks as held, which may differ from the cursor's.
    #[must_use]
    pub fn held_name(&self) -> Option<&str> {
        let i = self.held()?;
        if self.is_marks() {
            self.marks.get(i).map(|m| m.kind.wire_name())
        } else {
            self.columns.get(i).map(|c| c.name.as_str())
        }
    }

    /// The columns (or marks, on the mark cell) in the order the list draws
    /// them: those the query matches, then the rest. With no query it is the
    /// table's order (or, for marks, available marks ahead of greyed-out ones).
    #[must_use]
    pub fn display(&self) -> Vec<&str> {
        if self.is_marks() {
            self.order()
                .0
                .into_iter()
                .map(|i| self.marks[i].kind.wire_name())
                .collect()
        } else {
            self.order()
                .0
                .into_iter()
                .map(|i| self.columns[i].name.as_str())
                .collect()
        }
    }

    /// The index of the column (or mark) the list's channel holds.
    fn held(&self) -> Option<usize> {
        if self.is_marks() {
            return self
                .marks
                .iter()
                .position(|m| m.kind.wire_name() == self.channels.mark);
        }
        let Some(Binding::Column(name)) = self.channels.binding(self.channel) else {
            return None;
        };
        self.columns.iter().position(|c| &c.name == name)
    }

    /// The columns (or marks) in drawing order, and how many of them the query
    /// matched.
    ///
    /// A name that begins with the letters leads one that only contains them,
    /// and every item is listed: one the query does not match is below the
    /// divider, not gone.
    fn order(&self) -> (Vec<usize>, usize) {
        let len = if self.is_marks() {
            self.marks.len()
        } else {
            self.columns.len()
        };
        if self.query.is_empty() {
            return ((0..len).collect(), 0);
        }
        let named = |i: &usize| -> String {
            if self.is_marks() {
                self.marks[*i].kind.wire_name().to_lowercase()
            } else {
                self.columns[*i].name.to_lowercase()
            }
        };
        let all: Vec<usize> = (0..len).collect();
        let mut order: Vec<usize> = all
            .iter()
            .copied()
            .filter(|i| named(i).starts_with(&self.query))
            .collect();
        order.extend(
            all.iter()
                .copied()
                .filter(|i| !named(i).starts_with(&self.query) && named(i).contains(&self.query)),
        );
        let matched = order.len();
        order.extend(
            all.iter()
                .copied()
                .filter(|i| !named(i).contains(&self.query)),
        );
        (order, matched)
    }

    /// Put the cursor on `to`, and report the choice when it is a new one.
    ///
    /// On the mark cell, landing on an available mark previews it; landing on a
    /// greyed-out mark drops any standing preview so the chart stays drawn as
    /// kept while the reader inspects why the mark cannot draw.
    fn land(&mut self, to: Option<usize>, out: &mut Vec<ListReport>) {
        if self.cursor == to {
            return;
        }
        self.cursor = to;
        self.scroll = true;
        if let Some(i) = to {
            if self.is_marks() {
                if let Some(mark) = self.marks.get(i) {
                    if mark.available() {
                        out.push(ListReport::Moved(mark.kind.wire_name().to_string()));
                    } else {
                        out.push(ListReport::Preview(None));
                    }
                }
            } else {
                out.push(ListReport::Moved(self.columns[i].name.clone()));
            }
        }
    }

    /// Move the cursor `by` rows through the rows as drawn, and stop at the ends.
    /// On the settings and set tabs the cursor moves and nothing is reported: a
    /// settings row has no column to preview.
    fn step(&mut self, by: isize, out: &mut Vec<ListReport>) {
        match self.tab {
            ListTab::Settings => {
                self.step_setting(by);
                return;
            }
            ListTab::Set => {
                self.step_set(by);
                return;
            }
            ListTab::Columns => {}
        }
        let (order, _) = self.order();
        let Some(last) = order.len().checked_sub(1) else {
            return;
        };
        let at = self.cursor.and_then(|c| order.iter().position(|i| *i == c));
        let next = match at {
            None if by > 0 => 0,
            None => last,
            Some(i) => i.saturating_add_signed(by).min(last),
        };
        self.land(Some(order[next]), out);
    }

    /// Move the settings cursor `by` rows through the rows as drawn, and stop at
    /// the ends.
    fn step_setting(&mut self, by: isize) {
        let order = self.setting_order();
        let Some(last) = order.len().checked_sub(1) else {
            return;
        };
        let at = self.row.and_then(|r| order.iter().position(|i| *i == r));
        let next = match at {
            None if by > 0 => 0,
            None => last,
            Some(i) => i.saturating_add_signed(by).min(last),
        };
        self.row = Some(order[next]);
        self.scroll = true;
    }

    /// Move the set tab's cursor `by` rows through the set rows as drawn, and
    /// stop at the ends. Leaving a row pinned after a step to auto drops its
    /// pin so it leaves the list cleanly.
    fn step_set(&mut self, by: isize) {
        let order = self.set_order();
        let Some(last) = order.len().checked_sub(1) else {
            return;
        };
        let at = self
            .set_row
            .and_then(|r| order.iter().position(|i| *i == r));
        let next = match at {
            None if by > 0 => 0,
            None => last,
            Some(i) => i.saturating_add_signed(by).min(last),
        };
        let target = order[next];
        if self.set_row != Some(target) {
            let (ch, i) = target;
            if self.set_pinned != Some((ch, self.settings.rows(ch)[i].name)) {
                self.set_pinned = None;
            }
        }
        self.set_row = Some(target);
        self.scroll = true;
    }

    /// `Tab`: turn the list from the channel's columns to its settings, to
    /// the chart's set rows, and back to its columns
    /// (`tab_turns_the_x_list_to_its_settings_and_tab_again_turns_it_back`).
    ///
    /// A channel with no settings rows — the mark's, and any channel the list was
    /// handed none for — stays on its columns. The query is kept across each turn
    /// and narrows the rows of the tab it turns to. Turning away from the columns
    /// reports [`ListReport::Turned`], so the window backs out a preview that
    /// belongs to the columns; turning back, the cursor goes where the columns'
    /// own rule puts it (the column the channel holds, or the best match for a
    /// query still typed), and a column that is not the held one is reported as
    /// a move, so the chart previews it again.
    fn turn(&mut self, out: &mut Vec<ListReport>) {
        self.set_pinned = None;
        match self.tab {
            ListTab::Columns if self.has_settings() => {
                self.tab = ListTab::Settings;
                self.row = self.setting_order().first().copied();
                self.scroll = true;
                out.push(ListReport::Turned(ListTab::Settings));
            }
            ListTab::Columns => {}
            ListTab::Settings => {
                self.tab = ListTab::Set;
                self.set_row = self.set_order().first().copied();
                self.scroll = true;
                out.push(ListReport::Turned(ListTab::Set));
            }
            ListTab::Set => {
                self.tab = ListTab::Columns;
                self.cursor = self.held();
                self.scroll = true;
                out.push(ListReport::Turned(ListTab::Columns));
                self.requery(out);
            }
        }
    }

    /// The query changed: the cursor goes to the best match, and with an empty
    /// query back to the column the channel holds.
    fn requery(&mut self, out: &mut Vec<ListReport>) {
        match self.tab {
            ListTab::Settings => {
                self.row = self.setting_order().first().copied();
                self.scroll = true;
                return;
            }
            ListTab::Set => {
                self.set_pinned = None;
                self.set_row = self.set_order().first().copied();
                self.scroll = true;
                return;
            }
            ListTab::Columns => {}
        }
        let to = if self.query.is_empty() {
            self.held()
        } else {
            let (order, matched) = self.order();
            (matched > 0).then(|| order[0])
        };
        self.land(to, out);
    }

    /// `Enter`, or a click on a row: keep the row under the cursor. A greyed-out
    /// mark on the mark cell cannot be kept and reports nothing.
    fn keep(&mut self, out: &mut Vec<ListReport>) {
        // On a settings or set row `Enter` sets no value of its own, since a step
        // is kept as it is made; it ends the query's typing and leaves the rows it
        // narrowed to, so `h` `l` and `⌫` reach the row it found. With no query
        // typing it opens the field of a row that takes typed text.
        if matches!(self.tab, ListTab::Settings | ListTab::Set) {
            if !std::mem::take(&mut self.querying) {
                self.open_field();
            }
            return;
        }
        if self.is_marks() {
            if let Some(mark) = self.cursor.and_then(|i| self.marks.get(i)) {
                if mark.available() {
                    out.push(ListReport::Kept(mark.kind.wire_name().to_string()));
                    self.querying = false;
                }
            }
            return;
        }
        if let Some(name) = self.cursor() {
            out.push(ListReport::Kept(name.to_string()));
            self.querying = false;
        }
    }

    /// `Enter` on a row that takes typed text and applies to the axis: open its
    /// field on the value the row reads, selected. A title the axis does not draw
    /// opens on brightfield's own, the column's name, or on nothing where the
    /// channel holds no column to name it from.
    fn open_field(&mut self) {
        let Some((channel, row)) = self.active_setting() else {
            return;
        };
        if !row.takes_field() {
            return;
        }
        if row.range.is_some() {
            // Both ends open at once, on the ends the axis runs over, with the low
            // selected.
            let shown = row
                .range
                .as_ref()
                .and_then(|facts| facts.set.or(facts.drawn));
            let (low, high) = shown.map_or_else(
                || (String::new(), String::new()),
                |ends| (end_text(ends.lo), end_text(ends.hi)),
            );
            self.field = Some(RowField {
                row: row.name,
                selected: !low.is_empty(),
                text: low,
                refusal: None,
                ends: Some(EndFields {
                    on: End::Low,
                    other: high,
                }),
            });
            self.field_channel = Some(channel);
            return;
        }
        if row.name == SCALE_ROW {
            // A diverging or stepped scale opens on its parameter, which the
            // field keeps under the pivot's or the steps' own name.
            if let Some(facts) = &row.colour {
                let diverging = row.value == "diverging";
                let text = if diverging {
                    facts.pivot.map(end_text).unwrap_or_default()
                } else {
                    facts.count.map(|n| n.to_string()).unwrap_or_default()
                };
                self.field = Some(RowField {
                    row: if diverging { PIVOT_ROW } else { STEPS_ROW },
                    selected: !text.is_empty(),
                    text,
                    refusal: None,
                    ends: None,
                });
                self.field_channel = Some(channel);
                return;
            }
        }
        let text = if row.name == FORMAT_ROW {
            // The specifier the file holds, which every preset is one of; auto
            // holds none, so its field opens empty.
            row.format
                .as_ref()
                .and_then(|facts| facts.specifier.clone())
                .unwrap_or_default()
        } else if row.name == PIVOT_ROW {
            // The pivot the file holds, as the scale row opens on: the row
            // displays four figures, and keeping that would round the file's.
            row.colour
                .as_ref()
                .and_then(|f| f.pivot)
                .map(end_text)
                .unwrap_or_default()
        } else if row.name == TITLE_ROW && row.value == NO_TITLE {
            match self.channels.binding(channel) {
                Some(Binding::Column(name)) => name.clone(),
                _ => String::new(),
            }
        } else {
            row.value.clone()
        };
        self.field = Some(RowField {
            row: row.name,
            selected: !text.is_empty(),
            text,
            refusal: None,
            ends: None,
        });
        self.field_channel = Some(channel);
    }

    /// What the open field holds, as the edit it would keep: the title's trimmed
    /// words, or the count. `Err` carries the sentence for a value the row
    /// refuses, and `Ok(None)` a field with no text in it to keep.
    fn field_edit(&self) -> Result<Option<RowEdit>, String> {
        let Some(field) = &self.field else {
            return Ok(None);
        };
        let value = match field.row {
            TITLE_ROW => {
                let words = field.text.trim();
                if words.is_empty() {
                    return Ok(None);
                }
                SettingValue::Text(words.to_string())
            }
            FORMAT_ROW => {
                if field.text.is_empty() {
                    return Ok(None);
                }
                SettingValue::Text(format_specifier(&field.text)?)
            }
            RANGE_ROW | DOMAIN_ROW => return self.range_edit(),
            PIVOT_ROW => {
                if field.text.trim().is_empty() {
                    return Ok(None);
                }
                SettingValue::Number(pivot_number(&field.text)?)
            }
            STEPS_ROW => {
                if field.text.trim().is_empty() {
                    return Ok(None);
                }
                SettingValue::Count(steps_count(&field.text)?)
            }
            _ => {
                if field.text.trim().is_empty() {
                    return Ok(None);
                }
                SettingValue::Count(ticks_count(&field.text)?)
            }
        };
        Ok(Some(RowEdit {
            channel: self.field_channel.unwrap_or(self.channel),
            row: field.row,
            value,
        }))
    }

    /// What the range row's two fields hold, as the edit they would keep: the two
    /// ends, low first. `Err` is the sentence for an end the row refuses: not a
    /// number, a high end at or below the low, or an end a log axis cannot draw.
    /// A low end typed above the high is no edit and no refusal, since the high is
    /// asked next.
    fn range_edit(&self) -> Result<Option<RowEdit>, String> {
        let Some(field) = &self.field else {
            return Ok(None);
        };
        let Some(fields) = &field.ends else {
            return Ok(None);
        };
        if field.text.trim().is_empty() {
            return Ok(None);
        }
        let typed = end_number(&field.text)?;
        let other = end_number(&fields.other).ok();
        let log = self
            .setting_cursor()
            .and_then(|row| row.range.as_ref())
            .is_some_and(|facts| facts.log);
        let (lo, hi) = match fields.on {
            End::Low => {
                if log && log_ends_refused(typed) {
                    return Err(log_refusal(typed));
                }
                (Some(typed), other)
            }
            End::High => (other, Some(typed)),
        };
        let (Some(lo), Some(hi)) = (lo, hi) else {
            return Ok(None);
        };
        if fields.on == End::High && hi <= lo {
            return Err(format!(
                "the high end must be above the low end, and {} is not above {}",
                end_text(hi),
                end_text(lo)
            ));
        }
        if log && log_ends_refused(lo) {
            return Err(log_refusal(lo));
        }
        Ok(Ends::new(lo, hi).map(|ends| RowEdit {
            channel: self.field_channel.unwrap_or(self.channel),
            row: field.row,
            value: SettingValue::Ends(ends),
        }))
    }

    /// `Enter` in the range row's low field: keep the low as typed and move to the
    /// high, with the drawn high selected. A low that is no number, or that a log
    /// axis cannot draw, is refused under the row and the field stays on it.
    fn keep_low(&mut self, out: &mut Vec<ListReport>) {
        let log = self
            .setting_cursor()
            .and_then(|row| row.range.as_ref())
            .is_some_and(|facts| facts.log);
        let Some(field) = self.field.as_mut() else {
            return;
        };
        let low = match end_number(&field.text) {
            Ok(low) => low,
            Err(sentence) => {
                field.refusal = Some(sentence);
                return;
            }
        };
        if log && log_ends_refused(low) {
            let sentence = log_refusal(low);
            field.refusal = Some(sentence.clone());
            out.push(ListReport::Refused(sentence));
            return;
        }
        if let Some(fields) = field.ends.as_mut() {
            let high = std::mem::replace(&mut fields.other, field.text.clone());
            fields.on = End::High;
            field.selected = !high.is_empty();
            field.text = high;
            field.refusal = None;
        }
        out.push(ListReport::Preview(self.field_edit().ok().flatten()));
    }

    /// The field's text changed: say what the chart should draw, and what the row
    /// refuses. A value the row keeps is previewed on the axis as it is typed; a
    /// value it refuses, or nothing, takes the preview back so the axis reads as
    /// before. A title emptied on the way to its replacement is not refused
    /// until `Enter`; a count that is not one is refused as it is typed.
    fn refresh_field(&mut self, out: &mut Vec<ListReport>) {
        let edit = self.field_edit();
        if let Some(field) = self.field.as_mut() {
            field.refusal = edit.as_ref().err().cloned();
        }
        out.push(ListReport::Preview(edit.ok().flatten()));
    }

    /// `Enter` in the open field: keep a value the row takes, and refuse the rest
    /// under the row, leaving the field open.
    fn keep_field(&mut self, out: &mut Vec<ListReport>) {
        if self
            .field
            .as_ref()
            .and_then(|f| f.ends.as_ref())
            .is_some_and(|fields| fields.on == End::Low)
        {
            self.keep_low(out);
            return;
        }
        match self.field_edit() {
            Ok(Some(edit)) => {
                self.field = None;
                self.field_channel = None;
                self.set_pinned = None;
                out.push(ListReport::Set(edit));
            }
            Ok(None) => {
                let sentence = match self.field.as_ref().map(|f| f.row) {
                    Some(TITLE_ROW) => TITLE_NEEDS_TEXT.to_string(),
                    Some(FORMAT_ROW) => format_specifier("").unwrap_err(),
                    Some(RANGE_ROW | DOMAIN_ROW) => end_number("").unwrap_err(),
                    Some(PIVOT_ROW) => pivot_number("").unwrap_err(),
                    Some(STEPS_ROW) => steps_count("").unwrap_err(),
                    _ => ticks_count("").unwrap_err(),
                };
                if let Some(field) = self.field.as_mut() {
                    field.refusal = Some(sentence);
                }
            }
            Err(sentence) => {
                if sentence.starts_with(LOG_CANNOT) {
                    out.push(ListReport::Refused(sentence.clone()));
                }
                if let Some(field) = self.field.as_mut() {
                    field.refusal = Some(sentence);
                }
            }
        }
    }

    /// A key press while the field has the keys. `Enter` keeps, `Esc` drops the
    /// field and the preview with it, `⌫` clears a selection and then takes the
    /// last letter; every other key is left to the text it types.
    fn field_press(
        &mut self,
        key: egui::Key,
        modifiers: egui::Modifiers,
        out: &mut Vec<ListReport>,
    ) {
        if !modifiers.is_none() {
            return;
        }
        match key {
            egui::Key::Enter => self.keep_field(out),
            egui::Key::Escape => {
                self.field = None;
                self.field_channel = None;
                out.push(ListReport::Preview(None));
            }
            egui::Key::Backspace => {
                if let Some(field) = self.field.as_mut() {
                    if std::mem::take(&mut field.selected) {
                        field.text.clear();
                    } else {
                        field.text.pop();
                    }
                }
                self.refresh_field(out);
            }
            _ => {}
        }
    }

    /// Text typed while the field has the keys: the first of it replaces a
    /// selection.
    fn field_type(&mut self, text: &str, out: &mut Vec<ListReport>) {
        if let Some(field) = self.field.as_mut() {
            if std::mem::take(&mut field.selected) {
                field.text.clear();
            }
            field.text.extend(text.chars().filter(|c| !c.is_control()));
        }
        self.refresh_field(out);
    }

    /// `h` or `l` on the settings or set tab: step the row under the cursor `by`
    /// values and report the write. A row that does not apply, one that takes
    /// typed text, and a scale at the end of its values report nothing.
    fn step_row(&mut self, by: isize, out: &mut Vec<ListReport>) {
        let Some((channel, row)) = self.active_setting() else {
            return;
        };
        let (name, step) = (row.name, row.step_to(by));
        match step {
            Some(RowStep::Set(value)) => {
                if self.tab == ListTab::Set {
                    self.set_pinned = Some((channel, name));
                }
                out.push(ListReport::Set(RowEdit {
                    channel,
                    row: name,
                    value,
                }));
            }
            Some(RowStep::Field) => self.open_field(),
            None => {}
        }
    }

    /// `⌫` on the settings or set tab: put the row under the cursor back to
    /// auto. A row that does not apply reports nothing.
    fn row_to_auto(&mut self, out: &mut Vec<ListReport>) {
        if let Some(edit) = self
            .active_setting()
            .and_then(|(channel, row)| self.auto_edit_for(channel, row))
        {
            if self.tab == ListTab::Set {
                self.set_pinned = None;
                // If the row was already pinned at auto (so the write is a
                // no-op on the spec), drop it from the cursor right away.
                if self.active_setting().is_some_and(|(_, r)| !r.set) {
                    self.set_row = self.set_order().first().copied();
                }
            }
            out.push(ListReport::Set(edit));
        }
    }

    /// The edit that puts `row` on `channel` back to auto, or `None` where the
    /// row does not apply or has no key to write.
    fn auto_edit_for(&self, channel: ShelfChannel, row: &SettingRow) -> Option<RowEdit> {
        // Colour's scale row has no key of its own: it takes three out, and the
        // window answers it by writing linear. Its legend row has none either,
        // and the window answers it by placing the legend at the right.
        let writes = row_key(channel, row.name).is_some()
            || (channel == ShelfChannel::Colour && matches!(row.name, SCALE_ROW | LEGEND_ROW));
        if row.reason.is_some() || !writes {
            return None;
        }
        // The pivot and the count are written as soon as their scale is chosen,
        // since Mosaic's defaults differ from brightfield's, so their auto is
        // auto's value written by name rather than the key taken out.
        let value = match (channel, row.name) {
            (ShelfChannel::Colour, PIVOT_ROW) => SettingValue::Number(
                row.colour
                    .as_ref()
                    .and_then(|facts| facts.auto_pivot)
                    .and_then(Number::new)?,
            ),
            (ShelfChannel::Colour, STEPS_ROW) => SettingValue::Count(DEFAULT_COLOUR_STEPS),
            // A format the column's type chose is put back by writing it, so the
            // row reads auto and the type's format is kept; with none to write,
            // the key comes out.
            (_, FORMAT_ROW) => row
                .format
                .as_ref()
                .and_then(|facts| facts.rule.clone())
                .map_or(SettingValue::Auto, SettingValue::Text),
            _ => SettingValue::Auto,
        };
        Some(RowEdit {
            channel,
            row: row.name,
            value,
        })
    }

    /// `Esc`: clear the query first, and with the query empty, back out of the
    /// list: `esc_with_the_query_empty_reports_backing_out`.
    fn back(&mut self, out: &mut Vec<ListReport>) {
        if self.querying || !self.query.is_empty() {
            self.querying = false;
            self.query.clear();
            self.requery(out);
        } else {
            out.push(ListReport::BackedOut);
        }
    }

    /// Name `to`, and move the list onto it.
    fn go_to(&mut self, to: ShelfChannel, beside: bool, out: &mut Vec<ListReport>) {
        if to == self.channel {
            return;
        }
        self.channel = to;
        self.query.clear();
        self.querying = false;
        self.cursor = self.held();
        self.scroll = true;
        // The tab is kept where the channel has it: x's settings or set tab to
        // y's, and to colour's; a channel the list holds no rows for (the mark's)
        // is left on its items.
        match self.tab {
            ListTab::Settings => {
                if self.has_settings() {
                    self.row = self.setting_order().first().copied();
                } else {
                    self.tab = ListTab::Columns;
                }
            }
            ListTab::Set => {
                self.set_pinned = None;
                if self.has_settings() {
                    self.set_row = self.set_order().first().copied();
                } else {
                    self.tab = ListTab::Columns;
                }
            }
            ListTab::Columns => {}
        }
        out.push(if beside {
            ListReport::Beside(to)
        } else {
            ListReport::GoTo(to)
        });
    }

    /// The channel `by` places from this one, where there is one.
    fn go_beside(&mut self, by: isize, out: &mut Vec<ListReport>) {
        let to = self
            .channel
            .index()
            .checked_add_signed(by)
            .and_then(|i| ShelfChannel::ALL.get(i));
        if let Some(to) = to {
            self.go_to(*to, true, out);
        }
    }

    /// Answer the registry's Shelf-context verb `verb`, and say whether the list
    /// answers it.
    fn dispatch(&mut self, verb: &str, out: &mut Vec<ListReport>) -> bool {
        match verb {
            "move-shelf-next-row" => self.step(1, out),
            "move-shelf-prev-row" => self.step(-1, out),
            // On a settings or set row `h` and `l` step the value, and on the
            // columns they name the channel beside.
            "move-shelf-left" if matches!(self.tab, ListTab::Settings | ListTab::Set) => {
                self.step_row(-1, out);
            }
            "move-shelf-right" if matches!(self.tab, ListTab::Settings | ListTab::Set) => {
                self.step_row(1, out);
            }
            "move-shelf-left" => self.go_beside(-1, out),
            "move-shelf-right" => self.go_beside(1, out),
            "set-shelf-setting-to-auto"
                if !matches!(self.tab, ListTab::Settings | ListTab::Set) =>
            {
                return false;
            }
            "set-shelf-setting-to-auto" => self.row_to_auto(out),
            "narrow-shelf-list" => self.querying = true,
            "turn-shelf-list" => self.turn(out),
            "keep-shelf-choice" => self.keep(out),
            "back-out-of-shelf" => self.back(out),
            "go-to-mark-cell" => self.go_to(ShelfChannel::Mark, false, out),
            "go-to-x-cell" => self.go_to(ShelfChannel::X, false, out),
            "go-to-y-cell" => self.go_to(ShelfChannel::Y, false, out),
            "go-to-colour-cell" => self.go_to(ShelfChannel::Colour, false, out),
            UNDO => out.push(ListReport::Undo),
            _ => return false,
        }
        true
    }

    /// Resolve `key` through the registry's Shelf context and answer the first
    /// verb the list takes.
    fn resolve(&mut self, key: egui::Key, out: &mut Vec<ListReport>) {
        if let Some(token) = key_token(key) {
            self.resolve_token(token, out);
        }
    }

    /// Answer the first verb the list takes that the registry's Shelf context
    /// binds to `token`.
    fn resolve_token(&mut self, token: &str, out: &mut Vec<ListReport>) {
        for verb in shelf_keys().resolves(token, DispatchContext::ShelfFocused) {
            if self.dispatch(verb, out) {
                self.keys_answered.push(verb);
                return;
            }
        }
    }

    /// The verbs a key performed on the list since this was last called.
    pub fn take_keys_answered(&mut self) -> Vec<&'static str> {
        std::mem::take(&mut self.keys_answered)
    }

    /// A key press. With the command held it is a chord the registry binds
    /// where a bare letter would be typed, and acts from the query too; with no
    /// modifier, while the query has the keys, a letter is text, so the registry
    /// is asked only about the keys that are not one.
    fn press(&mut self, key: egui::Key, modifiers: egui::Modifiers, out: &mut Vec<ListReport>) {
        if self.field.is_some() {
            self.field_press(key, modifiers, out);
            return;
        }
        if let Some(token) = chord_token(key, modifiers) {
            self.resolve_token(token, out);
            return;
        }
        if !modifiers.is_none() {
            return;
        }
        if !self.querying {
            self.resolve(key, out);
            return;
        }
        match key {
            egui::Key::Backspace => {
                if self.query.pop().is_none() {
                    self.querying = false;
                }
                self.requery(out);
            }
            egui::Key::Enter
            | egui::Key::Escape
            | egui::Key::ArrowUp
            | egui::Key::ArrowDown
            | egui::Key::Tab => self.resolve(key, out),
            // The arrows step a settings or set row from the query, where `h`
            // and `l` are text.
            egui::Key::ArrowLeft | egui::Key::ArrowRight
                if matches!(self.tab, ListTab::Settings | ListTab::Set) =>
            {
                self.resolve(key, out);
            }
            _ => {}
        }
    }

    /// Text typed while the query has the keys.
    fn type_text(&mut self, text: &str, out: &mut Vec<ListReport>) {
        for ch in text.chars().filter(|c| !c.is_control()) {
            self.query.extend(ch.to_lowercase());
        }
        self.requery(out);
    }

    /// Take the events a frame brought, in order, and report what they did.
    ///
    /// A key press goes through the registry while the rows have the keys. Text
    /// goes to the query while the query has them, and is dropped otherwise, so
    /// the letter that named a channel is not also typed. The one text that is
    /// not dropped is `/`, for a keyboard whose slash needs a modifier and so
    /// arrives as text alone. The `/` text that follows the `/` key press in one
    /// frame is the same keystroke and is not typed into the query it opened.
    pub fn feed_events(&mut self, events: &[egui::Event]) -> Vec<ListReport> {
        let mut out = Vec::new();
        let mut opened_by_key = false;
        // Whether the last key was the `l` that stepped onto the format's custom
        // and opened its field: the `l` text that follows it in the frame is the
        // same keystroke and is not typed into the field it opened.
        let mut stepped_into_field = false;
        for event in events {
            match event {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    let (was, had_field) = (self.querying, self.field.is_some());
                    self.press(*key, *modifiers, &mut out);
                    opened_by_key = !was && self.querying;
                    stepped_into_field = !had_field && self.field.is_some() && *key == egui::Key::L;
                }
                egui::Event::Text(text) if self.field.is_some() => {
                    if std::mem::take(&mut stepped_into_field) && text == "l" {
                        continue;
                    }
                    self.field_type(text, &mut out);
                }
                egui::Event::Text(text) if self.querying => {
                    if std::mem::take(&mut opened_by_key) && text == "/" {
                        continue;
                    }
                    self.type_text(text, &mut out);
                }
                egui::Event::Text(text) if text == "/" => self.querying = true,
                _ => {}
            }
        }
        out
    }
}

/// What the list drew above its rows, handed to the page that draws them.
struct SettingsHead {
    heading: egui::Rect,
    heading_text: String,
    heading_name: egui::Rect,
    tabs: Option<TabsDrawn>,
    query: egui::Rect,
}

/// What stands between the two words of the tab strip.
const TAB_SEPARATOR: &str = "\u{b7}";

/// One row of the list as it was drawn.
#[derive(Clone, Debug)]
pub struct ListRowDrawn {
    /// The column's name.
    pub column: String,
    /// What the row said at its trailing end. `None` on a row that drew a rug
    /// there instead.
    pub kind: Option<String>,
    /// The whole row.
    pub rect: egui::Rect,
    /// Where the name's ink was laid out.
    pub name_rect: egui::Rect,
    /// Where the type's ink was laid out, `None` where [`Self::kind`] is.
    pub kind_rect: Option<egui::Rect>,
    /// The rug the row drew in the type's place, `None` on a row that kept its
    /// type.
    pub rug: Option<RugDrawn>,
    /// The bar down the row's leading edge, on the row under the cursor.
    pub bar: Option<egui::Rect>,
    /// Whether the row is greyed out and cannot be kept (a mark the current
    /// shelf's columns, types or projection cannot draw).
    pub disabled: bool,
}

/// What the list drew in one frame.
#[derive(Clone, Debug)]
pub struct ListDrawn {
    /// The whole section, from the heading to the foot.
    pub rect: egui::Rect,
    /// The heading's row.
    pub heading: egui::Rect,
    /// What the heading read.
    pub heading_text: String,
    /// Where the heading's ink was laid out.
    pub heading_name: egui::Rect,
    /// The query line.
    pub query: egui::Rect,
    /// Each column, in the order drawn.
    pub rows: Vec<ListRowDrawn>,
    /// The divider between the matches and the rest, with a query typed.
    pub divider: Option<egui::Rect>,
    /// The foot, where the keys of the state the list is in are printed.
    pub foot: egui::Rect,
    /// What a click decided this frame.
    pub reports: Vec<ListReport>,
    /// The tab the list drew.
    pub tab: ListTab,
    /// The tab strip under the heading. `None` where the channel has no
    /// settings to turn to, so no tab would name something `Tab` can reach.
    pub tabs: Option<TabsDrawn>,
    /// Each settings row, in the order drawn. Empty on the columns tab.
    pub settings: Vec<SettingRowDrawn>,
    /// Each channel heading on the set tab, in the order drawn. Empty on the
    /// columns and settings tabs.
    pub groups: Vec<SetGroupDrawn>,
    /// The rule after the head rows, which a query typed takes away. `None` on
    /// the columns and set tabs.
    pub rule: Option<egui::Rect>,
    /// The foot's sentence for the row under the cursor, where the ink was
    /// laid out. `None` on the columns tab, and with no row under the cursor.
    pub sentence: Option<egui::Rect>,
}

/// One channel's heading on the set tab, as it was drawn.
#[derive(Clone, Debug)]
pub struct SetGroupDrawn {
    /// The channel whose set rows follow this heading.
    pub channel: ShelfChannel,
    /// The heading's row.
    pub rect: egui::Rect,
    /// Where the channel's name was laid out.
    pub name_rect: egui::Rect,
}

/// One tab of the strip as it was drawn.
#[derive(Clone, Debug)]
pub struct TabDrawn {
    /// Which tab the word names.
    pub tab: ListTab,
    /// Where the word's ink was laid out.
    pub word: egui::Rect,
    /// The bar under the word, in the channel's hue, on the open tab alone.
    pub bar: Option<egui::Rect>,
}

/// The tab strip as it was drawn.
#[derive(Clone, Debug)]
pub struct TabsDrawn {
    /// The strip's row, from the list's edge to its edge.
    pub rect: egui::Rect,
    /// Each tab, in the order drawn.
    pub tabs: Vec<TabDrawn>,
}

/// One settings row as it was drawn.
#[derive(Clone, Debug)]
pub struct SettingRowDrawn {
    /// The channel this settings row belongs to.
    pub channel: ShelfChannel,
    /// The row's name.
    pub name: &'static str,
    /// The whole row.
    pub rect: egui::Rect,
    /// Where the name's ink was laid out.
    pub name_rect: egui::Rect,
    /// Where the value's ink was laid out.
    pub value_rect: egui::Rect,
    /// The marker at the trailing end: a hollow ring while the value is
    /// brightfield's own, a filled dot while it is the analyst's, and the
    /// warning triangle while the row warns ([`SettingRow::warns`]).
    pub marker: egui::Rect,
    /// Whether the marker drawn is the warning triangle.
    pub warns: bool,
    /// Where the word *auto* was laid out, on a row whose value is
    /// brightfield's own.
    pub auto_rect: Option<egui::Rect>,
    /// Where the reason was laid out, under the line, on a row that does not
    /// apply to the axis; or the refusal, on a row whose open field holds a
    /// value the row refuses.
    pub reason_rect: Option<egui::Rect>,
    /// The sunken field the row's value is typed into, on the row whose field is
    /// open.
    pub field: Option<egui::Rect>,
    /// Where the format row's sample was drawn, beside its value, in muted ink,
    /// where the room the chips and the word *auto* leave holds it.
    pub sample_rect: Option<egui::Rect>,
    /// Where the range row's low-end out-of-range count was drawn, beside the
    /// low end, in the warning ink.
    pub past_low_rect: Option<egui::Rect>,
    /// Where the range row's high-end out-of-range count was drawn, beside the
    /// high end, in the warning ink.
    pub past_high_rect: Option<egui::Rect>,
    /// The bar down the row's leading edge, on the row under the cursor.
    pub bar: Option<egui::Rect>,
    /// Where the `←` and `→` chips were drawn, on the row under the cursor or
    /// the pointer where the row steps.
    pub chips: Option<[egui::Rect; 2]>,
    /// The part of the row a click steps: from the value's leading edge to the
    /// marker.
    pub value_zone: egui::Rect,
    /// The ramp painted before the scheme's name, on the scheme row where it
    /// applies.
    pub ramp: Option<egui::Rect>,
    /// The schemes the strip under the scheme row offers, in the order drawn,
    /// while the cursor is on the row. Empty on every other row.
    pub schemes: Vec<SchemeDrawn>,
}

/// One scheme of the strip under colour's scheme row as it was drawn.
#[derive(Clone, Debug)]
pub struct SchemeDrawn {
    /// The scheme the ramp and the name stand for. `None` for brightfield's own
    /// diverging pair, which is no scheme of the renderer's.
    pub scheme: Option<SequentialScheme>,
    /// The word the name reads, which a click on the ramp or the name writes.
    pub word: &'static str,
    /// The ramp painted.
    pub ramp: egui::Rect,
    /// Where the scheme's name was laid out.
    pub name: egui::Rect,
    /// The ring in colour's hue round the ramp, on the scheme the plot is drawn
    /// in and on no other.
    pub ring: Option<egui::Rect>,
}

/// How wide the ramp painted for a scheme is, and how many strips it is sampled
/// into: one for each point.
const RAMP_WIDTH: f32 = 28.0;

/// How high the ramp painted for a scheme is.
const RAMP_HEIGHT: f32 = 10.0;

/// How far the ring stands off a ramp, and how thick it is.
const RING_GAP: f32 = 1.5;
const RING_WIDTH: f32 = 1.5;

/// Paint `scheme`'s ramp into `rect`, its low end at the left: one flat strip
/// for each point of the width, each sampled along the scheme's stops, so the
/// first strip is the first stop and the last is the last, exactly. A mesh and
/// not a run of rectangles, so no seam shows between the strips.
fn paint_ramp(painter: &egui::Painter, rect: egui::Rect, stops: &[[f32; 4]]) {
    let strips = rect.width().round().max(2.0) as usize;
    let step = rect.width() / strips as f32;
    let mut mesh = egui::Mesh::default();
    for i in 0..strips {
        let left = rect.left() + step * i as f32;
        let strip = egui::Rect::from_min_max(
            egui::pos2(left, rect.top()),
            egui::pos2(left + step, rect.bottom()),
        );
        mesh.add_colored_rect(
            strip,
            crate::legend::chart_ink(ramp_at(stops, i as f64 / (strips - 1) as f64)),
        );
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// One scheme the strip under the scheme row offers: the word it reads, and the
/// renderer's scheme behind it where it is one.
#[derive(Clone, Copy, PartialEq)]
struct StripEntry {
    word: &'static str,
    scheme: Option<SequentialScheme>,
}

impl StripEntry {
    fn of(scheme: SequentialScheme) -> Self {
        Self {
            word: scheme.wire_name(),
            scheme: Some(scheme),
        }
    }

    /// brightfield's diverging pair.
    const OWN: Self = Self {
        word: OWN_PAIR,
        scheme: None,
    };

    /// Colours of the analyst's own, which the row paints from the file and the
    /// strip does not offer.
    const CUSTOM: Self = Self {
        word: CUSTOM_RANGE,
        scheme: None,
    };

    /// The stops the ramp is painted along, in `mode`: the pair's middle is the
    /// theme's.
    fn stops(self, mode: Mode) -> Vec<[f32; 4]> {
        match self.scheme {
            Some(scheme) => scheme.stops(),
            None => brightfield_render::scale::diverging_stops(
                None,
                &brightfield_render::ink::ChartInk::for_mode(mode.is_dark()),
            ),
        }
    }
}

/// The entries the strip offers: the four sequential schemes, or on a diverging
/// scale the pair and `rdbu`.
fn strip_entries(diverging: bool) -> Vec<StripEntry> {
    if diverging {
        vec![StripEntry::OWN, StripEntry::of(SequentialScheme::Rdbu)]
    } else {
        scheme_strip().into_iter().map(StripEntry::of).collect()
    }
}

/// One scheme of the strip, laid out: where its ramp and its name stand from the
/// strip's top left.
struct StripItem {
    entry: StripEntry,
    ramp_at: egui::Vec2,
    name_at: egui::Vec2,
    name: std::sync::Arc<egui::Galley>,
}

/// The strip laid out: each scheme as a ramp and its name, wrapped onto more
/// lines where the room is narrow, and the height it takes.
struct StripLayout {
    items: Vec<StripItem>,
    height: f32,
}

/// Lay `schemes` out as a ramp and a name each, in `room` points, with the ink
/// `ink` gives each name. An item that does not fit the line it is on begins the
/// next, so a rail as narrow as the list's least shows one scheme on a line.
fn layout_strip(
    painter: &egui::Painter,
    schemes: &[StripEntry],
    room: f32,
    ink: impl Fn(StripEntry) -> egui::Color32,
) -> StripLayout {
    // The ring stands off the ramp by this much on every side.
    let ring = RING_GAP + RING_WIDTH;
    let mut items = Vec::with_capacity(schemes.len());
    let (mut x, mut y, mut tall) = (0.0_f32, 0.0_f32, 0.0_f32);
    for &entry in schemes {
        let name = painter.layout_no_wrap(entry.word.to_string(), ui_font(), ink(entry));
        let wide = ring + RAMP_WIDTH + spacing::SPACE_2 + name.size().x;
        let high = name.size().y.max(RAMP_HEIGHT + 2.0 * ring);
        if x > 0.0 && x + wide > room {
            x = 0.0;
            y += tall + spacing::SPACE_1;
            tall = 0.0;
        }
        let middle = y + high / 2.0;
        items.push(StripItem {
            entry,
            ramp_at: egui::vec2(x + ring, middle - RAMP_HEIGHT / 2.0),
            name_at: egui::vec2(
                x + ring + RAMP_WIDTH + spacing::SPACE_2,
                middle - name.size().y / 2.0,
            ),
            name,
        });
        x += wide + spacing::SPACE_4;
        tall = tall.max(high);
    }
    StripLayout {
        items,
        height: y + tall,
    }
}

/// How wide the rug is on a numeric column's row, at the trailing end. The
/// rail is 160 wide at least, and what this leaves the name is what a name is
/// fitted to.
const LIST_RUG_WIDTH: f32 = 64.0;

/// What the query line says before anything is typed on a column list.
pub const QUERY_PLACEHOLDER: &str = "search columns";

/// What the query line says before anything is typed on the mark list.
pub const MARK_QUERY_PLACEHOLDER: &str = "search marks";

/// What the mark list prints beside the mark the plot currently holds.
pub const NOW_TAG: &str = "now";

/// The keys the foot prints while the rows have the keys.
const ROW_HINTS: [(&str, &str); 5] = [
    ("/", "search"),
    ("j k", "move"),
    ("h l", "channel"),
    ("Enter", "keep"),
    ("Esc", "back"),
];

/// What the set tab reads when no setting is set on the chart.
pub const NOTHING_SET: &str = "nothing set on this chart";

/// The keys the foot prints on the settings.
const SETTINGS_HINTS: [(&str, &str); 4] = [
    ("/", "search"),
    ("j k", "move"),
    ("Tab", "set"),
    ("Esc", "back"),
];

/// The keys the foot prints on the set tab when at least one setting is set.
const SET_HINTS: [(&str, &str); 5] = [
    ("/", "search"),
    ("j k", "move"),
    ("\u{232b}", "auto"),
    ("Tab", "columns"),
    ("Esc", "back"),
];

/// The keys the foot prints on the set tab when nothing is set on the chart.
const SET_EMPTY_HINTS: [(&str, &str); 2] = [("Tab", "columns"), ("Esc", "back")];

/// The keys the foot prints while a typed row's field is open.
const FIELD_HINTS: [(&str, &str); 2] = [("Enter", "keep"), ("Esc", "drop")];

/// The key the columns' foot adds where the channel has settings to turn to.
const TURN_HINT: (&str, &str) = ("Tab", "settings");

/// The radius of the marker at a settings row's trailing end.
const MARKER_RADIUS: f32 = 3.0;

/// The width and height of the box the marker sits in.
const MARKER_BOX: f32 = 2.0 * MARKER_RADIUS;

/// The side of the box the warning triangle sits in, on a row or a cell that
/// warns.
const WARNING_BOX: f32 = control::ICON_XS;

/// The ink of the warning triangle: the design system's warning status.
fn warning_ink() -> egui::Color32 {
    chrome::colour(meridian_design::viz::STATUS.warning)
}

/// The warning ink for text on a settings row: the design system's amber step
/// 11 in `mode`, matching `ChartInk::warning` on the axis and clearing 4.5:1
/// text contrast on both the light and dark surfaces.
fn warning_text_ink(mode: Mode) -> egui::Color32 {
    chrome::colour(if mode.is_dark() {
        meridian_design::scales::AMBER_DARK[10]
    } else {
        meridian_design::scales::AMBER_LIGHT[10]
    })
}

/// Dimensions of the triangle beside each out-of-range count on the range row,
/// mirroring the axis's own `◂ n` and `n ▸` markers.
const PAST_TRI_LENGTH: f32 = 5.0;
const PAST_TRI_HALF_HEIGHT: f32 = 3.0;
const PAST_TRI_GAP: f32 = 2.0;
/// Minimum room reserved for the range row's own `lo – hi` value before a count
/// is omitted on an unusually narrow container.
const PAST_VALUE_MIN: f32 = 24.0;

fn paint_past_triangle(
    painter: &egui::Painter,
    tip_x: f32,
    base_x: f32,
    cy: f32,
    ink: egui::Color32,
) {
    painter.add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(tip_x, cy),
            egui::pos2(base_x, cy - PAST_TRI_HALF_HEIGHT),
            egui::pos2(base_x, cy + PAST_TRI_HALF_HEIGHT),
        ],
        ink,
        egui::Stroke::NONE,
    ));
}

/// The height of the bar under the open tab.
const TAB_BAR: f32 = 2.0;

/// The keys the foot prints while the query has them.
const QUERY_HINTS: [(&str, &str); 3] = [
    ("\u{2191}\u{2193}", "move"),
    ("Enter", "keep"),
    ("Esc", "clear"),
];

impl ColumnList {
    /// Draw the list into `ui`, which it takes the whole width of, and answer
    /// the pointer: moving over a row moves the cursor there, which the chart
    /// draws as a preview, and a click on a row keeps it. The pointer and the
    /// keys move one cursor, so the two routes end on the same rows.
    ///
    /// The Meridian theme has to be applied to `ui`'s context, for the key
    /// chips' tokens and the faces. The row under the cursor wears a bar in the
    /// channel's hue, [`control::ROW_BAR_WIDTH`] wide, and the foot prints `/`
    /// while the rows have the keys and not while the query has them:
    /// `the_foot_prints_slash_while_the_rows_have_the_keys_and_not_while_the_query_has_them`.
    pub fn show(&mut self, ui: &mut egui::Ui, mode: Mode) -> ListDrawn {
        let sem = semantic(mode.is_dark());
        let b = control::binding(spacing::ROW_DENSE);
        let painter = ui.painter().clone();
        let width = ui.available_width();
        let muted = chrome::colour(sem.text.muted);
        let primary = chrome::colour(sem.text.primary);

        // The heading names the channel and the tile.
        let (heading, _) = ui.allocate_exact_size(egui::vec2(width, b.row), egui::Sense::hover());
        let heading_text = caption(&[
            "OUTLINE",
            &format!("{} of {}", self.channel.word(), self.tile),
        ]);
        let galley = text_ink::fit(
            &painter,
            &heading_text,
            caption_font(),
            width - 2.0 * spacing::SPACE_4,
            muted,
        );
        let heading_name = egui::Rect::from_min_size(
            egui::pos2(
                heading.left() + spacing::SPACE_4,
                heading.center().y - galley.size().y / 2.0,
            ),
            galley.size(),
        );
        painter.galley(heading_name.min, galley, muted);

        // The tab strip, where the channel has settings to turn to.
        let tabs = self.has_settings().then(|| self.show_tabs(ui, mode));

        // The query line: a sunken field, ruled under in the focus ink while it
        // has the keys.
        let (line, _) =
            ui.allocate_exact_size(egui::vec2(width, spacing::ROW_GRID), egui::Sense::hover());
        let field = line.shrink2(egui::vec2(spacing::SPACE_3, 2.0));
        painter.rect_filled(field, 0.0, chrome::colour(sem.surfaces.sunken));
        let (rule, rule_ink) = if self.querying {
            (2.0, sem.borders.focus)
        } else {
            (1.0, sem.borders.control)
        };
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(field.left(), field.bottom() - rule),
                field.right_bottom(),
            ),
            0.0,
            chrome::colour(rule_ink),
        );
        let text_left = field.left() + spacing::SPACE_3;
        let room = field.right() - spacing::SPACE_3 - text_left;
        if self.query.is_empty() && !self.querying {
            let placeholder = if self.is_marks() {
                MARK_QUERY_PLACEHOLDER
            } else {
                QUERY_PLACEHOLDER
            };
            let hint = text_ink::fit(&painter, placeholder, caption_font(), room, muted);
            let at = egui::pos2(text_left, field.center().y - hint.size().y / 2.0);
            painter.galley(at, hint, muted);
        } else {
            let typed = text_ink::fit(&painter, &self.query, caption_font(), room, primary);
            let at = egui::pos2(text_left, field.center().y - typed.size().y / 2.0);
            let (typed_right, typed_height) = (at.x + typed.size().x, typed.size().y);
            painter.galley(at, typed, primary);
            if self.querying {
                painter.line_segment(
                    [
                        egui::pos2(typed_right + 1.0, at.y),
                        egui::pos2(typed_right + 1.0, at.y + typed_height),
                    ],
                    egui::Stroke::new(1.0, primary),
                );
            }
        }

        if matches!(self.tab, ListTab::Settings | ListTab::Set) {
            return self.show_settings_or_set(
                ui,
                mode,
                SettingsHead {
                    heading,
                    heading_text,
                    heading_name,
                    tabs,
                    query: line,
                },
            );
        }

        if self.is_marks() {
            return self.show_marks(
                ui,
                mode,
                SettingsHead {
                    heading,
                    heading_text,
                    heading_name,
                    tabs,
                    query: line,
                },
            );
        }

        // The rows: the matches, a divider, the rest.
        let (order, matched) = self.order();
        let searching = !self.query.is_empty();
        if searching && matched == 0 {
            let (note, _) = ui.allocate_exact_size(egui::vec2(width, b.row), egui::Sense::hover());
            let text = format!("no column's name holds \"{}\"", self.query);
            let galley = text_ink::fit(
                &painter,
                &text,
                caption_font(),
                width - 2.0 * spacing::SPACE_4,
                muted,
            );
            let at = egui::pos2(
                note.left() + spacing::SPACE_4,
                note.center().y - galley.size().y / 2.0,
            );
            painter.galley(at, galley, muted);
        }
        let hue = chrome::colour(channel::hue(self.channel, mode));
        // The grid head's compact band, whose rug a numeric row draws.
        let rug_frame = column_header_frame(GridDensity::Compact, mode);
        let mut rows = Vec::with_capacity(order.len());
        let mut divider = None;
        let mut clicked = None;
        let mut pointed = None;
        // The pointer moves the cursor only while it moves: a list scrolled
        // under a pointer standing still, or a key pressed with the pointer
        // resting on a row, leaves the cursor where the keys put it.
        let moving = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
        for (n, &i) in order.iter().enumerate() {
            if searching && n == matched {
                let gap = 2.0 * spacing::SPACE_2 + 1.0;
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(width, gap), egui::Sense::hover());
                painter.line_segment(
                    [
                        egui::pos2(rect.left() + spacing::SPACE_4, rect.center().y),
                        egui::pos2(rect.right() - spacing::SPACE_4, rect.center().y),
                    ],
                    egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
                );
                divider = Some(rect);
            }
            let column = &self.columns[i];
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(width, b.row), egui::Sense::click());
            let on = self.cursor == Some(i);
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::SelectableLabel,
                    true,
                    on,
                    column.name.clone(),
                )
            });
            let mut bar = None;
            if on {
                painter.rect_filled(rect, 0.0, chrome::colour(sem.rows.cursor_background));
                let strip = egui::Rect::from_min_max(
                    rect.left_top(),
                    egui::pos2(rect.left() + control::ROW_BAR_WIDTH, rect.bottom()),
                );
                painter.rect_filled(strip, 0.0, hue);
                bar = Some(strip);
                if self.scroll {
                    ui.scroll_to_rect(rect, None);
                }
            } else if response.hovered() {
                painter.rect_filled(rect, 0.0, chrome::colour(sem.rows.hover_background));
            }
            // The columns list's guard. `open_field` runs from the settings
            // tab, so `self.field` is unset here; the guard that keeps the
            // pointer off an open field is the settings list's, in
            // `show_settings`.
            if self.field.is_none() {
                if response.clicked() {
                    clicked = Some(i);
                } else if moving && response.hovered() {
                    pointed = Some(i);
                }
            }
            let content = egui::Rect::from_min_max(
                egui::pos2(rect.left() + b.pad_x + spacing::SPACE_4, rect.top()),
                egui::pos2(rect.right() - b.pad_x, rect.bottom()),
            );
            // A column the engine measured draws its spread where its type
            // would stand, and the name is fitted to what the rug leaves. A
            // column it did not measure draws its type, as the list did before
            // it drew rugs.
            let (name_rect, kind, kind_rect, rug) = if let Some(moments) = column.moments.as_ref() {
                let rug_cell = egui::Rect::from_min_max(
                    egui::pos2(content.right() - LIST_RUG_WIDTH, content.top()),
                    content.right_bottom(),
                );
                let rug = draw_rug_in(&painter, rug_cell, moments, &rug_frame);
                let room = rug_cell.left() - spacing::SPACE_3 - content.left();
                let galley = text_ink::fit(&painter, &column.name, ui_font(), room, primary);
                let at = egui::Rect::from_min_size(
                    egui::pos2(content.left(), content.center().y - galley.size().y / 2.0),
                    galley.size(),
                );
                painter.galley(at.min, galley, primary);
                (at, None, None, Some(rug))
            } else {
                let ends = text_ink::row_ends(
                    &painter,
                    content,
                    &TwoEndedRow {
                        leading: &column.name,
                        trailing: &column.kind,
                        font: ui_font(),
                        gap: spacing::SPACE_3,
                        leading_ink: primary,
                        trailing_ink: muted,
                    },
                );
                (
                    ends.leading,
                    Some(column.kind.clone()),
                    Some(ends.trailing),
                    None,
                )
            };
            rows.push(ListRowDrawn {
                column: column.name.clone(),
                kind,
                rect,
                name_rect,
                kind_rect,
                rug,
                bar,
                disabled: false,
            });
        }
        self.scroll = false;

        let (foot, _) = self.show_foot(ui, mode, None);
        let rect =
            egui::Rect::from_min_max(heading.min, egui::pos2(heading.right(), foot.bottom()));
        painter.rect_stroke(
            rect,
            0.0,
            egui::Stroke::new(1.0, chrome::colour(sem.borders.focus)),
            egui::StrokeKind::Inside,
        );

        let mut reports = Vec::new();
        if let Some(i) = clicked {
            self.land(Some(i), &mut reports);
            self.keep(&mut reports);
        } else if pointed.is_some() {
            self.land(pointed, &mut reports);
        }
        ListDrawn {
            rect,
            heading,
            heading_text,
            heading_name,
            query: line,
            rows,
            divider,
            foot,
            reports,
            tab: ListTab::Columns,
            tabs,
            settings: Vec::new(),
            groups: Vec::new(),
            rule: None,
            sentence: None,
        }
    }

    /// The mark list: every Mosaic mark, available marks ahead of greyed-out
    /// ones with a subtle divider between them, and the cursor's greyed-out
    /// reason printed in the foot.
    fn show_marks(&mut self, ui: &mut egui::Ui, mode: Mode, head: SettingsHead) -> ListDrawn {
        let sem = semantic(mode.is_dark());
        let b = control::binding(spacing::ROW_DENSE);
        let painter = ui.painter().clone();
        let width = ui.available_width();
        let muted = chrome::colour(sem.text.muted);
        let primary = chrome::colour(sem.text.primary);

        let (order, matched) = self.order();
        let searching = !self.query.is_empty();
        if searching && matched == 0 {
            let (note, _) = ui.allocate_exact_size(egui::vec2(width, b.row), egui::Sense::hover());
            let text = format!("no mark's name holds \"{}\"", self.query);
            let galley = text_ink::fit(
                &painter,
                &text,
                caption_font(),
                width - 2.0 * spacing::SPACE_4,
                muted,
            );
            let at = egui::pos2(
                note.left() + spacing::SPACE_4,
                note.center().y - galley.size().y / 2.0,
            );
            painter.galley(at, galley, muted);
        }
        let hue = chrome::colour(channel::hue(self.channel, mode));
        let mut rows = Vec::with_capacity(order.len());
        let mut divider = None;
        let mut clicked = None;
        let mut pointed = None;
        let moving = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
        let first_unavailable = (!searching)
            .then(|| {
                order
                    .iter()
                    .position(|&i| !self.marks[i].available())
                    .filter(|&n| n > 0)
            })
            .flatten();

        for (n, &i) in order.iter().enumerate() {
            let draw_divider = (searching && n == matched) || first_unavailable == Some(n);
            if draw_divider {
                let gap = 2.0 * spacing::SPACE_2 + 1.0;
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(width, gap), egui::Sense::hover());
                painter.line_segment(
                    [
                        egui::pos2(rect.left() + spacing::SPACE_4, rect.center().y),
                        egui::pos2(rect.right() - spacing::SPACE_4, rect.center().y),
                    ],
                    egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
                );
                divider = Some(rect);
            }
            let mark = &self.marks[i];
            let wire = mark.kind.wire_name();
            let available = mark.available();
            let is_current = wire == self.channels.mark;
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(width, b.row), egui::Sense::click());
            let on = self.cursor == Some(i);
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::SelectableLabel,
                    available,
                    on,
                    wire.to_string(),
                )
            });
            let mut bar = None;
            if on {
                painter.rect_filled(rect, 0.0, chrome::colour(sem.rows.cursor_background));
                let strip = egui::Rect::from_min_max(
                    rect.left_top(),
                    egui::pos2(rect.left() + control::ROW_BAR_WIDTH, rect.bottom()),
                );
                painter.rect_filled(strip, 0.0, hue);
                bar = Some(strip);
                if self.scroll {
                    ui.scroll_to_rect(rect, None);
                }
            } else if response.hovered() {
                painter.rect_filled(rect, 0.0, chrome::colour(sem.rows.hover_background));
            }
            if self.field.is_none() {
                if response.clicked() {
                    clicked = Some(i);
                } else if moving && response.hovered() {
                    pointed = Some(i);
                }
            }
            let content = egui::Rect::from_min_max(
                egui::pos2(rect.left() + b.pad_x + spacing::SPACE_4, rect.top()),
                egui::pos2(rect.right() - b.pad_x, rect.bottom()),
            );
            let leading_ink = if available { primary } else { muted };
            let trailing = if is_current {
                Some(NOW_TAG)
            } else {
                mark.reason.as_deref()
            };
            let (name_rect, kind, kind_rect) = if let Some(trailing) = trailing {
                let ends = text_ink::row_ends(
                    &painter,
                    content,
                    &TwoEndedRow {
                        leading: wire,
                        trailing,
                        font: ui_font(),
                        gap: spacing::SPACE_3,
                        leading_ink,
                        trailing_ink: muted,
                    },
                );
                (
                    ends.leading,
                    Some(trailing.to_string()),
                    Some(ends.trailing),
                )
            } else {
                let galley = text_ink::fit(&painter, wire, ui_font(), content.width(), leading_ink);
                let at = egui::Rect::from_min_size(
                    egui::pos2(content.left(), content.center().y - galley.size().y / 2.0),
                    galley.size(),
                );
                painter.galley(at.min, galley, leading_ink);
                (at, None, None)
            };
            rows.push(ListRowDrawn {
                column: wire.to_string(),
                kind,
                rect,
                name_rect,
                kind_rect,
                rug: None,
                bar,
                disabled: !available,
            });
        }
        self.scroll = false;

        let cursor_sentence = self
            .cursor
            .and_then(|i| self.marks.get(i))
            .and_then(|m| m.reason.as_deref())
            .map(sentence_case);
        let (foot, said) = self.show_foot(ui, mode, cursor_sentence.as_deref());
        let rect = egui::Rect::from_min_max(
            head.heading.min,
            egui::pos2(head.heading.right(), foot.bottom()),
        );
        painter.rect_stroke(
            rect,
            0.0,
            egui::Stroke::new(1.0, chrome::colour(sem.borders.focus)),
            egui::StrokeKind::Inside,
        );

        let mut reports = Vec::new();
        if let Some(i) = clicked {
            self.land(Some(i), &mut reports);
            self.keep(&mut reports);
        } else if pointed.is_some() {
            self.land(pointed, &mut reports);
        }
        ListDrawn {
            rect,
            heading: head.heading,
            heading_text: head.heading_text,
            heading_name: head.heading_name,
            query: head.query,
            rows,
            divider,
            foot,
            reports,
            tab: ListTab::Columns,
            tabs: head.tabs,
            settings: Vec::new(),
            groups: Vec::new(),
            rule: None,
            sentence: said,
        }
    }

    /// The tab strip: *columns · settings · set N*, the open tab's word in the
    /// text ink over a bar in the channel's hue, the others in a quieter ink,
    /// all over one rule. It takes no pointer: `Tab` turns the list, and a strip
    /// that took the pointer would be a control that took the keyboard with it.
    fn show_tabs(&self, ui: &mut egui::Ui, mode: Mode) -> TabsDrawn {
        let sem = semantic(mode.is_dark());
        let painter = ui.painter().clone();
        let width = ui.available_width();
        let (strip, _) =
            ui.allocate_exact_size(egui::vec2(width, spacing::ROW_GRID), egui::Sense::hover());
        painter.line_segment(
            [
                egui::pos2(strip.left(), strip.bottom() - 0.5),
                egui::pos2(strip.right(), strip.bottom() - 0.5),
            ],
            egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
        );
        let hue = chrome::colour(channel::hue(self.channel, mode));
        let primary = chrome::colour(sem.text.primary);
        let secondary = chrome::colour(sem.text.secondary);
        let muted = chrome::colour(sem.text.muted);
        let set_count = self.settings.set_count();
        let dot = painter.layout_no_wrap(TAB_SEPARATOR.to_string(), ui_font(), muted);
        let texts: [(ListTab, String, egui::Color32); 3] =
            [ListTab::Columns, ListTab::Settings, ListTab::Set].map(|tab| {
                let open = tab == self.tab;
                let ink = if open { primary } else { secondary };
                let text = match tab {
                    ListTab::Set => format!("{} {set_count}", tab.word()),
                    _ => tab.word().to_string(),
                };
                (tab, text, ink)
            });
        let full: Vec<_> = texts
            .iter()
            .map(|(_, text, ink)| painter.layout_no_wrap(text.clone(), ui_font(), *ink))
            .collect();
        let words_width: f32 = full.iter().map(|g| g.size().x).sum::<f32>() + 2.0 * dot.size().x;
        let wide_avail = (strip.width() - 2.0 * spacing::SPACE_4).max(0.0);
        let (inset, gap, galleys) = if words_width + 4.0 * spacing::SPACE_3 <= wide_avail {
            (spacing::SPACE_4, spacing::SPACE_3, full)
        } else if words_width + 4.0 * spacing::SPACE_1 <= wide_avail {
            let gap = ((wide_avail - words_width) / 4.0).clamp(spacing::SPACE_1, spacing::SPACE_3);
            (spacing::SPACE_4, gap, full)
        } else {
            // At the narrowest rail width (160 pt) with a two-digit set count,
            // tighten the side inset first so each word fits whole, and if
            // still tight, elide the earlier words so the set count stays
            // readable (`three_tab_strip_fits_at_narrow_rail_width`).
            let tight_inset = spacing::SPACE_2;
            let tight_avail = (strip.width() - 2.0 * tight_inset).max(0.0);
            let gap = ((tight_avail - words_width) / 4.0).clamp(spacing::SPACE_1, spacing::SPACE_3);
            if words_width + 4.0 * gap <= tight_avail {
                (tight_inset, gap, full)
            } else {
                let fixed = full[2].size().x + 2.0 * dot.size().x + 4.0 * spacing::SPACE_1;
                let share = ((tight_avail - fixed) / 2.0).max(0.0);
                let fitted = vec![
                    text_ink::fit(&painter, &texts[0].1, ui_font(), share, texts[0].2),
                    text_ink::fit(&painter, &texts[1].1, ui_font(), share, texts[1].2),
                    full[2].clone(),
                ];
                (tight_inset, spacing::SPACE_1, fitted)
            }
        };
        let clipped = painter.with_clip_rect(strip);
        let mut x = strip.left() + inset;
        let mut tabs = Vec::with_capacity(texts.len());
        for (n, ((tab, _, ink), galley)) in texts.into_iter().zip(galleys).enumerate() {
            if n > 0 {
                x += gap;
                let at = egui::pos2(x, strip.center().y - dot.size().y / 2.0);
                x += dot.size().x + gap;
                clipped.galley(at, dot.clone(), muted);
            }
            let open = tab == self.tab;
            let word = egui::Rect::from_min_size(
                egui::pos2(x, strip.center().y - galley.size().y / 2.0),
                galley.size(),
            );
            clipped.galley(word.min, galley, ink);
            let bar = open.then(|| {
                let bar = egui::Rect::from_min_max(
                    egui::pos2(
                        (word.left() - spacing::SPACE_2).max(strip.left()),
                        strip.bottom() - TAB_BAR,
                    ),
                    egui::pos2(
                        (word.right() + spacing::SPACE_2).min(strip.right()),
                        strip.bottom(),
                    ),
                );
                clipped.rect_filled(bar, 0.0, hue);
                bar
            });
            tabs.push(TabDrawn { tab, word, bar });
            x = word.right();
        }
        TabsDrawn { rect: strip, tabs }
    }

    /// The settings page or the chart-wide set page: each row reads its name,
    /// its value and the marker that says whether the value is brightfield's
    /// own, with the foot's sentence for the row under the cursor and the keys.
    ///
    /// **A row reads its name, its value and a marker.** A value that is
    /// brightfield's own is in muted ink, with the word *auto* and a hollow ring;
    /// one that differs is in the text ink, with a filled dot. A click or the
    /// pointer over a row moves the cursor; a click on a stepping row's value
    /// steps it, and one on the dot of a row that applies puts it back to auto,
    /// as `⌫` does.
    ///
    /// **On [`ListTab::Set`] the chart's set rows are grouped under their
    /// channels' names, the open channel's first**
    /// (`set_rows_are_grouped_under_channel_names_with_open_channel_first`),
    /// each row rendered as it reads in its own channel's list and wearing its
    /// channel's hue. With an empty set list, the view reads [`NOTHING_SET`]
    /// (`empty_chart_shows_set_0_and_nothing_set_on_this_chart`).
    ///
    /// **A row that does not apply to the axis is in muted ink throughout**, set
    /// or not, and says why on a line of its own under the name and the value. A
    /// row found by name appears on [`ListTab::Settings`] when the query names it
    /// (`typing_a_name_lists_its_row_and_each_reads_auto_while_the_plot_sets_nothing`),
    /// and on [`ListTab::Set`] whenever it is set.
    fn show_settings_or_set(
        &mut self,
        ui: &mut egui::Ui,
        mode: Mode,
        head: SettingsHead,
    ) -> ListDrawn {
        let sem = semantic(mode.is_dark());
        let b = control::binding(spacing::ROW_DENSE);
        let painter = ui.painter().clone();
        let width = ui.available_width();
        let muted = chrome::colour(sem.text.muted);
        let primary = chrome::colour(sem.text.primary);
        let is_set_tab = self.tab == ListTab::Set;
        let order: Vec<(ShelfChannel, usize)> = if is_set_tab {
            self.set_order()
        } else {
            self.setting_order()
                .into_iter()
                .map(|i| (self.channel, i))
                .collect()
        };

        if order.is_empty() {
            let (note, _) = ui.allocate_exact_size(egui::vec2(width, b.row), egui::Sense::hover());
            let text = if is_set_tab && self.settings.set_count() == 0 {
                NOTHING_SET.to_string()
            } else {
                format!("no setting has \"{}\" in its name", self.query)
            };
            let galley = text_ink::fit(
                &painter,
                &text,
                caption_font(),
                width - 2.0 * spacing::SPACE_4,
                muted,
            );
            let at = egui::pos2(
                note.left() + spacing::SPACE_4,
                note.center().y - galley.size().y / 2.0,
            );
            painter.galley(at, galley, muted);
        }

        // The names share a column as wide as the longest of the channel's (or
        // the chart's on the set tab), those found by name included, so the
        // values stand in one line whichever rows a query or a reset leaves.
        let name_column = if is_set_tab {
            ChannelSettings::CHANNELS
                .into_iter()
                .flat_map(|ch| self.settings.rows(ch).iter())
                .map(|r| {
                    painter
                        .layout_no_wrap(r.name.to_string(), ui_font(), primary)
                        .size()
                        .x
                })
                .fold(0.0_f32, f32::max)
        } else {
            self.settings()
                .iter()
                .map(|r| {
                    painter
                        .layout_no_wrap(r.name.to_string(), ui_font(), primary)
                        .size()
                        .x
                })
                .fold(0.0_f32, f32::max)
        };
        let moving = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
        // What one chip of the `←` `→` pair measures, laid out unseen, so the pair
        // is placed at the row's trailing edge before it is drawn.
        let chip = {
            let at = egui::Rect::from_min_size(ui.max_rect().min, egui::vec2(1000.0, 1000.0));
            let mut unseen = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(at)
                    .layout(egui::Layout::left_to_right(egui::Align::Center))
                    .invisible(),
            );
            key_chip(&mut unseen, "\u{2190}").rect.size()
        };
        let mut drawn = Vec::with_capacity(order.len());
        let mut groups = Vec::new();
        let mut prev_channel: Option<ShelfChannel> = None;
        let mut clicked: Option<(ShelfChannel, usize)> = None;
        let mut pointed: Option<(ShelfChannel, usize)> = None;
        let mut stepped: Option<(ShelfChannel, usize, isize)> = None;
        // The row whose dot a click landed on, which the click puts back to auto.
        let mut reset: Option<(ShelfChannel, usize)> = None;
        // The ramp of the strip a click landed on, with the row it belongs to.
        let mut picked: Option<(ShelfChannel, usize, &'static str)> = None;
        for &(row_channel, i) in &order {
            if is_set_tab && prev_channel != Some(row_channel) {
                if prev_channel.is_some() {
                    let gap = 2.0 * spacing::SPACE_2 + 1.0;
                    let (sep, _) =
                        ui.allocate_exact_size(egui::vec2(width, gap), egui::Sense::hover());
                    painter.line_segment(
                        [
                            egui::pos2(sep.left() + spacing::SPACE_4, sep.center().y),
                            egui::pos2(sep.right() - spacing::SPACE_4, sep.center().y),
                        ],
                        egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
                    );
                }
                let (group_rect, _) =
                    ui.allocate_exact_size(egui::vec2(width, b.row), egui::Sense::hover());
                let group_galley = text_ink::fit(
                    &painter,
                    row_channel.word(),
                    caption_font(),
                    width - 2.0 * spacing::SPACE_4,
                    muted,
                );
                let group_name = egui::Rect::from_min_size(
                    egui::pos2(
                        group_rect.left() + spacing::SPACE_4,
                        group_rect.center().y - group_galley.size().y / 2.0,
                    ),
                    group_galley.size(),
                );
                painter.galley(group_name.min, group_galley, muted);
                groups.push(SetGroupDrawn {
                    channel: row_channel,
                    rect: group_rect,
                    name_rect: group_name,
                });
                prev_channel = Some(row_channel);
            }
            let row = &self.settings.rows(row_channel)[i];
            let hue = chrome::colour(channel::hue(row_channel, mode));
            let on = if is_set_tab {
                self.set_row == Some((row_channel, i))
            } else {
                self.row == Some(i)
            };
            // The field of a typed row, open on this row.
            // The scale row's field names the parameter it keeps.
            let field = self.field.as_ref().filter(|f| {
                on && self.field_channel == Some(row_channel)
                    && (f.row == row.name
                        || (row.name == SCALE_ROW && matches!(f.row, PIVOT_ROW | STEPS_ROW)))
            });
            // A row that does not apply says why on a line of its own under the
            // name and the value, in the room the row's content leaves; a row
            // whose field holds a value it refuses says so there, in full ink.
            let refusal = field.and_then(|f| f.refusal.clone());
            let said_in = if refusal.is_some() { primary } else { muted };
            let reason = refusal
                .or_else(|| row.reason.clone())
                .or_else(|| row.range.as_ref().and_then(RangeFacts::flag))
                .map(|text| {
                    painter.layout(
                        text,
                        caption_font(),
                        said_in,
                        width - 2.0 * spacing::SPACE_4 - 2.0 * b.pad_x,
                    )
                });
            let reason_height = reason
                .as_ref()
                .map_or(0.0, |g| g.size().y + spacing::SPACE_2);
            // The scheme the scheme row reads, where it applies: drawn as a ramp
            // before its name. While the cursor is on the row, a second line
            // offers each scheme as a ramp and its name, laid out before the row
            // is allocated so the row is as high as the strip needs.
            let diverging = row.colour.as_ref().is_some_and(|f| f.diverging);
            let offered = strip_entries(diverging);
            let scheme = (row.name == SCHEME_ROW && row.reason.is_none())
                .then(|| {
                    if row.value == OWN_PAIR {
                        Some(StripEntry::OWN)
                    } else if row.value == CUSTOM_RANGE {
                        Some(StripEntry::CUSTOM)
                    } else {
                        SequentialScheme::from_wire(&row.value).map(StripEntry::of)
                    }
                })
                .flatten();
            let offer = scheme
                .filter(|_| on && self.field.is_none())
                .map(|current| {
                    let room = width - 2.0 * (b.pad_x + spacing::SPACE_4);
                    let ink = |entry| {
                        if entry == current {
                            primary
                        } else {
                            chrome::colour(sem.text.secondary)
                        }
                    };
                    (current, layout_strip(&painter, &offered, room, ink))
                });
            let offer_height = offer
                .as_ref()
                .map_or(0.0, |(_, layout)| layout.height + 2.0 * spacing::SPACE_2);
            let (rect, response) = ui.allocate_exact_size(
                egui::vec2(width, b.row + reason_height + offer_height),
                egui::Sense::click(),
            );
            let line = egui::Rect::from_min_size(rect.min, egui::vec2(width, b.row));
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::SelectableLabel,
                    true,
                    on,
                    row.name.to_string(),
                )
            });
            let mut bar = None;
            if on {
                painter.rect_filled(rect, 0.0, chrome::colour(sem.rows.cursor_background));
                let strip = egui::Rect::from_min_max(
                    rect.left_top(),
                    egui::pos2(rect.left() + control::ROW_BAR_WIDTH, rect.bottom()),
                );
                painter.rect_filled(strip, 0.0, hue);
                bar = Some(strip);
                if self.scroll {
                    ui.scroll_to_rect(rect, None);
                }
            } else if response.hovered() {
                painter.rect_filled(rect, 0.0, chrome::colour(sem.rows.hover_background));
            }
            // The settings list's own guard: while a title, ticks or format
            // field is open, the pointer does not move the cursor off the
            // field's row, which would hide the field while its text still
            // took keys. The value click below carries the same condition for
            // a step.
            if self.field.is_none() {
                if response.clicked() {
                    clicked = Some((row_channel, i));
                } else if moving && response.hovered() {
                    pointed = Some((row_channel, i));
                }
            }
            let content = egui::Rect::from_min_max(
                egui::pos2(rect.left() + b.pad_x + spacing::SPACE_4, rect.top()),
                egui::pos2(rect.right() - b.pad_x, rect.bottom()),
            );

            // The marker at the trailing end. A row that does not apply is in
            // muted ink throughout, set or not, and says so by its reason. A row
            // that warns takes the warning triangle in the dot's place.
            let applies = row.reason.is_none();
            let warns = row.warns();
            let box_side = if warns { WARNING_BOX } else { MARKER_BOX };
            let centre = egui::pos2(content.right() - box_side / 2.0, line.center().y);
            let marker = egui::Rect::from_center_size(centre, egui::Vec2::splat(box_side));
            if warns {
                icons::ALERT_TRIANGLE.paint(&painter, marker, warning_ink());
            } else if row.set {
                painter.circle_filled(centre, MARKER_RADIUS, if applies { primary } else { muted });
            } else {
                painter.circle_stroke(
                    centre,
                    MARKER_RADIUS,
                    egui::Stroke::new(1.0, chrome::colour(sem.borders.default_)),
                );
            }
            let mut right = marker.left() - spacing::SPACE_3;

            // The `←` `→` chips, on the row under the cursor or the pointer where
            // `h` and `l` step it: at the trailing edge, beside the marker.
            // A format that reads custom draws none, as the frames draw it: the
            // room goes to its sample, and the foot says what `h` and `l` do.
            let own_specifier = row.name == FORMAT_ROW && row.value == CUSTOM_FORMAT;
            let chips =
                (row.steps() && field.is_none() && !own_specifier && (on || response.hovered()))
                    .then(|| {
                        let gap = spacing::SPACE_2;
                        let size = egui::vec2(2.0 * chip.x + gap, chip.y);
                        let at = egui::Rect::from_min_size(
                            egui::pos2(right - size.x, line.center().y - size.y / 2.0),
                            size,
                        );
                        let mut pair = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(at)
                                .layout(egui::Layout::left_to_right(egui::Align::Center)),
                        );
                        pair.spacing_mut().item_spacing.x = gap;
                        let back = key_chip(&mut pair, "\u{2190}").rect;
                        let forward = key_chip(&mut pair, "\u{2192}").rect;
                        right = back.left() - spacing::SPACE_3;
                        [back, forward]
                    });
            let value_zone = egui::Rect::from_min_max(
                egui::pos2(content.left() + name_column + spacing::SPACE_3, rect.top()),
                egui::pos2(marker.left(), line.bottom()),
            );
            // A click on the dot of a set row that applies does what `⌫` does.
            if response.clicked() && row.set && applies && self.field.is_none() {
                let at = response.interact_pointer_pos();
                if at.is_some_and(|p| marker.contains(p)) {
                    reset = Some((row_channel, i));
                }
            }
            if response.clicked() && row.steps() && self.field.is_none() {
                let at = response.interact_pointer_pos();
                if at.is_some_and(|p| value_zone.contains(p)) {
                    let back = at.is_some_and(|p| chips.is_some_and(|[back, _]| back.contains(p)));
                    stepped = Some((row_channel, i, if back { -1 } else { 1 }));
                }
            }
            // The strip is placed under the line, in the room the row grew by.
            let strip_origin = egui::pos2(content.left(), line.bottom() + spacing::SPACE_2);
            let ramps: Vec<SchemeDrawn> = offer
                .as_ref()
                .map(|(current, layout)| {
                    layout
                        .items
                        .iter()
                        .map(|item| {
                            let ramp = egui::Rect::from_min_size(
                                strip_origin + item.ramp_at,
                                egui::vec2(RAMP_WIDTH, RAMP_HEIGHT),
                            );
                            paint_ramp(&painter, ramp, &item.entry.stops(mode));
                            let name = egui::Rect::from_min_size(
                                strip_origin + item.name_at,
                                item.name.size(),
                            );
                            painter.galley(name.min, item.name.clone(), primary);
                            let ring = (item.entry == *current).then(|| {
                                let ring = ramp.expand(RING_GAP + RING_WIDTH);
                                painter.rect_stroke(
                                    ring,
                                    0.0,
                                    egui::Stroke::new(RING_WIDTH, hue),
                                    egui::StrokeKind::Inside,
                                );
                                ring
                            });
                            SchemeDrawn {
                                scheme: item.entry.scheme,
                                word: item.entry.word,
                                ramp,
                                name,
                                ring,
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();
            if response.clicked() && self.field.is_none() {
                let at = response.interact_pointer_pos();
                picked = at.and_then(|p| {
                    ramps
                        .iter()
                        .find(|r| r.ramp.union(r.name).expand(RING_GAP).contains(p))
                        .map(|r| (row_channel, i, r.word))
                });
            }

            // The word *auto*, where the value is brightfield's own.
            // The format row's value says auto or default itself.
            let auto_rect = (!row.set && field.is_none() && row.name != FORMAT_ROW).then(|| {
                let galley = painter.layout_no_wrap(AUTO.to_string(), caption_font(), muted);
                let at = egui::Rect::from_min_size(
                    egui::pos2(
                        right - galley.size().x,
                        line.center().y - galley.size().y / 2.0,
                    ),
                    galley.size(),
                );
                painter.galley(at.min, galley, muted);
                right = at.left() - spacing::SPACE_3;
                at
            });

            // The name, then the value in what room is left.
            let name_ink = if applies { primary } else { muted };
            let name_galley = painter.layout_no_wrap(row.name.to_string(), ui_font(), name_ink);
            let name_rect = egui::Rect::from_min_size(
                egui::pos2(content.left(), line.center().y - name_galley.size().y / 2.0),
                name_galley.size(),
            );
            painter.galley(name_rect.min, name_galley, name_ink);
            let value_left = content.left() + name_column + spacing::SPACE_3;
            let ink = if row.set && applies { primary } else { muted };
            // Where the parameter after the value ends, if one was drawn.
            let mut parameter_right = None;
            let mut past_low_rect = None;
            let mut past_high_rect = None;
            let (value_rect, field_rect) = if let Some(open) = field {
                // A field: a sunken ground ruled under in the focus ink, the text in
                // full ink with the selection's wash behind it while the whole is
                // selected, and the caret after it. The range row draws two, low and
                // high, with the dash between, and the caret in the one that has the
                // keys.
                // The scale row keeps its word, and the field takes the place of
                // the parameter after it.
                let word = (row.name == SCALE_ROW).then(|| {
                    let galley = painter.layout_no_wrap(row.value.clone(), ui_font(), ink);
                    let at = egui::Rect::from_min_size(
                        egui::pos2(value_left, line.center().y - galley.size().y / 2.0),
                        galley.size(),
                    );
                    painter.galley(at.min, galley, ink);
                    at
                });
                let ground = egui::Rect::from_min_max(
                    egui::pos2(
                        word.map_or(value_left - spacing::SPACE_2, |w| {
                            w.right() + spacing::SPACE_2
                        }),
                        line.top() + 2.0,
                    ),
                    egui::pos2(right, line.bottom() - 2.0),
                );
                let paint = |ground: egui::Rect, text: &str, selected: bool, active: bool| {
                    painter.rect_filled(ground, 0.0, chrome::colour(sem.surfaces.sunken));
                    let left = ground.left() + spacing::SPACE_2;
                    let room = (ground.right() - spacing::SPACE_2 - left).max(0.0);
                    let typed = text_ink::fit(&painter, text, ui_font(), room, primary);
                    let at = egui::Rect::from_min_size(
                        egui::pos2(left, line.center().y - typed.size().y / 2.0),
                        typed.size(),
                    );
                    if active && selected && !text.is_empty() {
                        painter.rect_filled(
                            at.expand2(egui::vec2(1.0, 1.0)),
                            0.0,
                            chrome::colour(sem.editor.selection),
                        );
                    }
                    painter.galley(at.min, typed, primary);
                    if active {
                        painter.line_segment(
                            [
                                egui::pos2(at.right() + 1.0, at.top()),
                                egui::pos2(at.right() + 1.0, at.bottom()),
                            ],
                            egui::Stroke::new(1.0, chrome::colour(sem.editor.caret)),
                        );
                        // The rule goes on last, over the selection's wash.
                        painter.rect_filled(
                            egui::Rect::from_min_max(
                                egui::pos2(ground.left(), ground.bottom() - 2.0),
                                ground.right_bottom(),
                            ),
                            0.0,
                            chrome::colour(sem.borders.focus),
                        );
                    }
                    at
                };
                let at = if let Some(fields) = &open.ends {
                    let dash = painter.layout_no_wrap("\u{2013}".to_string(), ui_font(), muted);
                    let half =
                        ((ground.width() - dash.size().x - 2.0 * spacing::SPACE_2) / 2.0).max(0.0);
                    let low_ground = egui::Rect::from_min_max(
                        ground.left_top(),
                        egui::pos2(ground.left() + half, ground.bottom()),
                    );
                    let high_ground = egui::Rect::from_min_max(
                        egui::pos2(ground.right() - half, ground.top()),
                        ground.right_bottom(),
                    );
                    let dash_at = egui::pos2(
                        ground.center().x - dash.size().x / 2.0,
                        line.center().y - dash.size().y / 2.0,
                    );
                    painter.galley(dash_at, dash, muted);
                    let on_low = fields.on == End::Low;
                    let (low_text, high_text) = if on_low {
                        (open.text.as_str(), fields.other.as_str())
                    } else {
                        (fields.other.as_str(), open.text.as_str())
                    };
                    let low_at = paint(low_ground, low_text, open.selected, on_low);
                    let high_at = paint(high_ground, high_text, open.selected, !on_low);
                    if on_low {
                        low_at
                    } else {
                        high_at
                    }
                } else {
                    paint(ground, &open.text, open.selected, true)
                };
                (word.unwrap_or(at), Some(ground))
            } else {
                // The scheme row paints its ramp before the name.
                let text_left =
                    scheme.map_or(value_left, |_| value_left + RAMP_WIDTH + spacing::SPACE_2);
                let past = (row.set && applies)
                    .then(|| row.range.as_ref().map(|f| f.past))
                    .flatten()
                    .unwrap_or_default();
                let warn_ink = warning_text_ink(mode);
                let low_galley = (past.low > 0).then(|| {
                    painter.layout_no_wrap(grouped_count(past.low), caption_font(), warn_ink)
                });
                let high_galley = (past.high > 0).then(|| {
                    painter.layout_no_wrap(grouped_count(past.high), caption_font(), warn_ink)
                });
                let low_take = low_galley.as_ref().map_or(0.0, |g| {
                    PAST_TRI_LENGTH + PAST_TRI_GAP + g.size().x + spacing::SPACE_2
                });
                let high_take = high_galley.as_ref().map_or(0.0, |g| {
                    spacing::SPACE_2 + g.size().x + PAST_TRI_GAP + PAST_TRI_LENGTH
                });
                let avail = (right - text_left).max(0.0);
                let (show_low, show_high) = if low_take + high_take + PAST_VALUE_MIN <= avail {
                    (low_galley.is_some(), high_galley.is_some())
                } else if low_galley.is_some() && low_take + PAST_VALUE_MIN <= avail {
                    (true, false)
                } else if high_galley.is_some() && high_take + PAST_VALUE_MIN <= avail {
                    (false, true)
                } else {
                    (false, false)
                };
                let reserved_low = if show_low { low_take } else { 0.0 };
                let reserved_high = if show_high { high_take } else { 0.0 };
                let cy = line.center().y;
                if show_low {
                    if let Some(galley) = low_galley {
                        paint_past_triangle(
                            &painter,
                            text_left,
                            text_left + PAST_TRI_LENGTH,
                            cy,
                            warn_ink,
                        );
                        let text_at = egui::pos2(
                            text_left + PAST_TRI_LENGTH + PAST_TRI_GAP,
                            cy - galley.size().y / 2.0,
                        );
                        let g_size = galley.size();
                        painter.galley(text_at, galley, warn_ink);
                        past_low_rect = Some(egui::Rect::from_min_max(
                            egui::pos2(text_left, text_at.y.min(cy - PAST_TRI_HALF_HEIGHT)),
                            egui::pos2(
                                text_at.x + g_size.x,
                                (text_at.y + g_size.y).max(cy + PAST_TRI_HALF_HEIGHT),
                            ),
                        ));
                    }
                }
                let val_left = text_left + reserved_low;
                let val_room = (right - val_left - reserved_high).max(0.0);
                let value = text_ink::fit(&painter, &row.value, ui_font(), val_room, ink);
                let at = egui::Rect::from_min_size(
                    egui::pos2(val_left, cy - value.size().y / 2.0),
                    value.size(),
                );
                painter.galley(at.min, value, ink);
                if show_high {
                    if let Some(galley) = high_galley {
                        let start_x = at.right() + spacing::SPACE_2;
                        let text_at = egui::pos2(start_x, cy - galley.size().y / 2.0);
                        let g_size = galley.size();
                        painter.galley(text_at, galley, warn_ink);
                        let base_x = start_x + g_size.x + PAST_TRI_GAP;
                        let tip_x = base_x + PAST_TRI_LENGTH;
                        paint_past_triangle(&painter, tip_x, base_x, cy, warn_ink);
                        past_high_rect = Some(egui::Rect::from_min_max(
                            egui::pos2(start_x, text_at.y.min(cy - PAST_TRI_HALF_HEIGHT)),
                            egui::pos2(
                                tip_x,
                                (text_at.y + g_size.y).max(cy + PAST_TRI_HALF_HEIGHT),
                            ),
                        ));
                    }
                }
                // The scale row's parameter after its word, muted while it is
                // brightfield's own, and left out where it does not fit whole.
                // The domain row's auto value takes its drawn ends here too.
                if let Some(texts) = scale_parameter(row) {
                    let left = at.right() + spacing::SPACE_2;
                    let ink = if row.parameter_set() { primary } else { muted };
                    let galley = texts
                        .into_iter()
                        .map(|text| painter.layout_no_wrap(text, ui_font(), ink))
                        .find(|galley| galley.size().x <= right - left);
                    if let Some(galley) = galley {
                        let place = egui::pos2(left, line.center().y - galley.size().y / 2.0);
                        parameter_right = Some(place.x + galley.size().x);
                        painter.galley(place, galley, ink);
                    }
                }
                (at, None)
            };
            let ramp = scheme.map(|scheme| {
                let at = egui::Rect::from_min_size(
                    egui::pos2(value_left, line.center().y - RAMP_HEIGHT / 2.0),
                    egui::vec2(RAMP_WIDTH, RAMP_HEIGHT),
                );
                // Custom colours are painted as the file writes them.
                let custom = row.colour.as_ref().and_then(|f| f.range.clone());
                paint_ramp(&painter, at, &custom.unwrap_or_else(|| scheme.stops(mode)));
                at
            });
            // The format's sample, muted, after the value. It gives way to the
            // chips and the word *auto*, which have taken their room off `right`,
            // and is left out where it does not fit whole: a clipped sample reads
            // as a different number.
            let sample_rect = row
                .format
                .as_ref()
                .and_then(|facts| facts.sample.as_ref())
                .filter(|_| field_rect.is_none())
                .and_then(|text| {
                    let left = parameter_right.unwrap_or(value_rect.right()) + spacing::SPACE_3;
                    let galley = painter.layout_no_wrap(text.clone(), caption_font(), muted);
                    (galley.size().x <= right - left).then(|| {
                        let at = egui::Rect::from_min_size(
                            egui::pos2(left, line.center().y - galley.size().y / 2.0),
                            galley.size(),
                        );
                        painter.galley(at.min, galley, muted);
                        at
                    })
                });
            let reason_rect = reason.map(|galley| {
                let at = egui::Rect::from_min_size(
                    egui::pos2(content.left(), line.bottom()),
                    galley.size(),
                );
                painter.galley(at.min, galley, said_in);
                at
            });
            drawn.push(SettingRowDrawn {
                channel: row_channel,
                name: row.name,
                rect,
                name_rect,
                value_rect,
                marker,
                warns,
                auto_rect,
                reason_rect,
                field: field_rect,
                sample_rect,
                past_low_rect,
                past_high_rect,
                bar,
                chips,
                value_zone,
                ramp,
                schemes: ramps,
            });
        }
        self.scroll = false;

        // A rule follows the head rows on the settings tab. A query typed takes
        // it away: what is left is what was looked for, and nothing follows it.
        // The set tab lists every set row directly, so it draws no trailing rule.
        let rule = (!is_set_tab && self.query.is_empty()).then(|| {
            let gap = 2.0 * spacing::SPACE_2 + 1.0;
            let (rect, _) = ui.allocate_exact_size(egui::vec2(width, gap), egui::Sense::hover());
            painter.line_segment(
                [
                    egui::pos2(rect.left() + spacing::SPACE_4, rect.center().y),
                    egui::pos2(rect.right() - spacing::SPACE_4, rect.center().y),
                ],
                egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
            );
            rect
        });

        let sentence = self.setting_cursor().map(|row| {
            let typing = self.field.as_ref().is_some_and(|f| f.row == row.name);
            if typing && row.name == FORMAT_ROW {
                FORMAT_FIELD_SAYS.to_string()
            } else {
                foot_sentence(row)
            }
        });
        let (foot, said) = self.show_foot(ui, mode, sentence.as_deref());
        let rect = egui::Rect::from_min_max(
            head.heading.min,
            egui::pos2(head.heading.right(), foot.bottom()),
        );
        painter.rect_stroke(
            rect,
            0.0,
            egui::Stroke::new(1.0, chrome::colour(sem.borders.focus)),
            egui::StrokeKind::Inside,
        );

        // The pointer moves the cursor and a click leaves it there; a click on
        // the value of a row that steps does what `l` does, the chip of `←`
        // what `h` does, and the dot of a set row what `⌫` does.
        if let Some((ch, i)) = clicked.or(pointed) {
            if is_set_tab {
                if self.set_row != Some((ch, i)) {
                    let row_name = self.settings.rows(ch)[i].name;
                    if self.set_pinned != Some((ch, row_name)) {
                        self.set_pinned = None;
                    }
                    self.set_row = Some((ch, i));
                    self.scroll = true;
                }
            } else if self.row != Some(i) {
                self.row = Some(i);
                self.scroll = true;
            }
        }
        let mut reports = Vec::new();
        if let Some(edit) =
            reset.and_then(|(ch, i)| self.auto_edit_for(ch, &self.settings.rows(ch)[i]))
        {
            if is_set_tab {
                self.set_pinned = None;
            }
            reports.push(ListReport::Set(edit));
        } else if let Some((ch, i, word)) = picked {
            let row_name = self.settings.rows(ch)[i].name;
            if is_set_tab {
                self.set_pinned = Some((ch, row_name));
            }
            reports.push(ListReport::Set(RowEdit {
                channel: ch,
                row: row_name,
                // The pair is brightfield's own, which `⌫` also goes back to.
                value: if word == OWN_PAIR {
                    SettingValue::Auto
                } else {
                    SettingValue::Word(word.to_string())
                },
            }));
        } else if let Some((ch, i, by)) = stepped {
            let row = &self.settings.rows(ch)[i];
            match row.step_to(by) {
                Some(RowStep::Set(value)) => {
                    let row_name = row.name;
                    if is_set_tab {
                        self.set_pinned = Some((ch, row_name));
                    }
                    reports.push(ListReport::Set(RowEdit {
                        channel: ch,
                        row: row_name,
                        value,
                    }));
                }
                Some(RowStep::Field) => self.open_field(),
                None => {}
            }
        }
        ListDrawn {
            rect,
            heading: head.heading,
            heading_text: head.heading_text,
            heading_name: head.heading_name,
            query: head.query,
            rows: Vec::new(),
            divider: None,
            foot,
            reports,
            tab: self.tab,
            tabs: head.tabs,
            settings: drawn,
            groups,
            rule,
            sentence: said,
        }
    }

    /// The foot: a key chip and a word for each key the state the list is in
    /// answers, a pair to a unit and wrapped between pairs to the width.
    ///
    /// On the settings the foot opens with `sentence`, the one line of what the
    /// row under the cursor does and the rule for its default, and returns where
    /// its ink was laid out.
    fn show_foot(
        &self,
        ui: &mut egui::Ui,
        mode: Mode,
        sentence: Option<&str>,
    ) -> (egui::Rect, Option<egui::Rect>) {
        let sem = semantic(mode.is_dark());
        let muted = chrome::colour(sem.text.muted);
        let mut columns_pairs = ROW_HINTS.to_vec();
        if self.has_settings() {
            // Before `Esc`, the last key of the columns' foot.
            columns_pairs.insert(columns_pairs.len() - 1, TURN_HINT);
        }
        let pairs: &[(&str, &str)] = if self.field.is_some() {
            &FIELD_HINTS
        } else if self.querying {
            &QUERY_HINTS
        } else if self.tab == ListTab::Settings {
            &SETTINGS_HINTS
        } else if self.tab == ListTab::Set {
            if self.settings.set_count() > 0 || self.set_pinned.is_some() {
                &SET_HINTS
            } else {
                &SET_EMPTY_HINTS
            }
        } else {
            &columns_pairs
        };
        let avail = ui.available_rect_before_wrap();
        let room = avail.width() - 2.0 * spacing::SPACE_4;
        let row_height = ui.spacing().interact_size.y;
        let widths: Vec<f32> = pairs
            .iter()
            .map(|(key, word)| hint_width(ui, key, word, muted))
            .collect();

        let mut rows: Vec<Vec<usize>> = vec![Vec::new()];
        let mut used = 0.0;
        for (i, width) in widths.iter().enumerate() {
            let row = rows.last_mut().expect("a row");
            let next = if row.is_empty() {
                *width
            } else {
                used + spacing::SPACE_4 + *width
            };
            if !row.is_empty() && next > room {
                rows.push(vec![i]);
                used = *width;
            } else {
                row.push(i);
                used = next;
            }
        }

        let mut top = avail.top() + spacing::SPACE_3;
        let said = sentence.map(|text| {
            let ink = chrome::colour(sem.text.secondary);
            let galley = ui.painter().layout(text.to_owned(), ui_font(), ink, room);
            let at = egui::Rect::from_min_size(
                egui::pos2(avail.left() + spacing::SPACE_4, top),
                galley.size(),
            );
            ui.painter().galley(at.min, galley, ink);
            top = at.bottom() + spacing::SPACE_3;
            at
        });
        for row in rows {
            let at = egui::Rect::from_min_size(
                egui::pos2(avail.left() + spacing::SPACE_4, top),
                egui::vec2(room, row_height),
            );
            let mut line = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(at)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            line.spacing_mut().item_spacing.x = spacing::SPACE_3;
            for (n, i) in row.into_iter().enumerate() {
                if n > 0 {
                    line.add_space(spacing::SPACE_4 - spacing::SPACE_3);
                }
                hint(&mut line, pairs[i].0, pairs[i].1, muted);
            }
            top += row_height + spacing::SPACE_2;
        }
        let foot = egui::Rect::from_min_max(avail.min, egui::pos2(avail.right(), top));
        ui.allocate_rect(foot, egui::Sense::hover());
        (foot, said)
    }
}

/// Capitalise `reason` and end it with a full stop for the foot's sentence.
fn sentence_case(reason: &str) -> String {
    let mut chars = reason.chars();
    let first = chars.next().map(|c| c.to_uppercase().to_string());
    format!("{}{}.", first.unwrap_or_default(), chars.as_str())
}

/// What the foot reads under the cursor's row: what the chart draws in place
/// of a value it cannot draw, the reason the row does not apply where it
/// carries one, else what the row does, with the key it is read
/// from where that is not the axis's own.
#[must_use]
pub fn foot_sentence(row: &SettingRow) -> String {
    if let Some(drawn) = row.drawn_instead {
        return format!(
            "The file sets {}, which brightfield cannot draw, so the chart draws {drawn}. {}",
            row.value, row.says
        );
    }
    if let Some(reason) = &row.reason {
        return sentence_case(reason);
    }
    if let Some(facts) = &row.format {
        return format_foot(row, facts);
    }
    let foot = match row.from {
        Some(from) => format!("Read from {from}, which sets both axes. {}", row.says),
        None => row.says.to_string(),
    };
    if row.set {
        if let Some(note) = row.range.as_ref().and_then(RangeFacts::past_note) {
            return format!("{note} {foot}");
        }
    }
    foot
}

/// What the foot reads on the format row: its sentence, the presets it steps
/// through, the specifier the file gets, and for a specifier no preset writes, what
/// `h` and `l` would do to it.
fn format_foot(row: &SettingRow, facts: &FormatFacts) -> String {
    let mut foot = format!(
        "{} Takes: {}.",
        row.says,
        format_preset_names(facts.rule.as_deref())
    );
    let Some(specifier) = &facts.specifier else {
        return foot;
    };
    foot.push_str(&format!(" Writes {}: \"{specifier}\".", facts.key));
    if row.value == CUSTOM_FORMAT {
        let presets = reachable_presets(facts.rule.as_deref());
        let before = presets[presets.len() - 2].0;
        foot.push_str(&format!(
            " h leaves \"{specifier}\" for {before}, l has nowhere to go; u takes the change back."
        ));
    }
    foot
}

/// One key of the foot: its chip, and the word for what it does.
fn hint(ui: &mut egui::Ui, key: &str, word: &str, ink: egui::Color32) {
    key_chip(ui, key);
    ui.add(
        egui::Label::new(
            egui::RichText::new(word)
                .font(egui::FontId::monospace(typography::UI_SIZE - 2.5))
                .color(ink),
        )
        .selectable(false),
    );
}

/// How wide [`hint`] is, laid out unseen: a chip's width is the design
/// system's, and the foot breaks its rows on it rather than on a guess.
fn hint_width(ui: &mut egui::Ui, key: &str, word: &str, ink: egui::Color32) -> f32 {
    let at = egui::Rect::from_min_size(ui.max_rect().min, egui::vec2(1000.0, 1000.0));
    let mut unseen = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(at)
            .layout(egui::Layout::left_to_right(egui::Align::Center))
            .invisible(),
    );
    unseen.spacing_mut().item_spacing.x = spacing::SPACE_3;
    hint(&mut unseen, key, word, ink);
    unseen.min_rect().width()
}

// ---------------------------------------------------------------------------
// The list as a card, for a window whose navigator rail is shut
// ---------------------------------------------------------------------------

/// How wide the card is, rule to rule.
pub const CARD_WIDTH: f32 = 320.0;

/// The card's rule, one pixel in the default border ink.
const CARD_RULE: f32 = 1.0;

/// How far the card's foot, its rule included, stands from the window's when the
/// list is longer than the room under the cell: the design system's `SPACE_4`.
const CARD_MARGIN: f32 = spacing::SPACE_4;

/// The frame of a floating card: the workbench's overlay fill, a one-pixel rule
/// in the default border ink, the corner the control radius names, and the
/// shadow [`Elevation::Overlay`] declares, which has no blur.
///
/// Read off the design system rather than typed here, so a change to what an
/// overlay looks like moves the card with the rest of the chrome. It carries no
/// inner margin: the card's contents are the list's, which pads its own rows.
pub fn floating_card_frame(mode: Mode) -> egui::Frame {
    let dark = mode.is_dark();
    let mut frame = chrome::overlay_frame(mode)
        .inner_margin(egui::Margin::ZERO)
        .stroke(egui::Stroke::new(
            CARD_RULE,
            chrome::colour(semantic(dark).borders.default_),
        ))
        .corner_radius(radius::CONTROL);
    if let Some(shadow) = Elevation::Overlay.shadow(dark) {
        frame = frame.shadow(egui::epaint::Shadow {
            offset: [shadow.x as i8, shadow.y as i8],
            blur: shadow.blur as u8,
            spread: 0,
            color: chrome::colour(shadow.colour),
        });
    }
    frame
}

/// What the card drew in one frame.
#[derive(Clone, Debug)]
pub struct CardDrawn {
    /// The whole card, its rule included and its shadow not.
    pub rect: egui::Rect,
    /// The cell the card hangs from, as the band drew it.
    pub cell: egui::Rect,
    /// The list inside it, as the Outline would have drawn it. Its
    /// [`ListDrawn::reports`] are empty: the card hands them on, as the Outline
    /// does, to be acted on with the keys' on the next frame.
    pub list: ListDrawn,
}

impl ColumnList {
    /// **Draw the list as a card hung from `cell`**, the band's cell for the
    /// list's channel: the list the Outline draws, with its heading, query line,
    /// rows and keys, in [`CARD_WIDTH`], over whatever is under it. It takes no
    /// layout space, and its height is the list's up to the room the window has
    /// under the cell, where the rows scroll.
    ///
    /// This is for a window whose navigator rail is shut, where the Outline that
    /// would draw the list is not drawn. The keys are the list's own either way
    /// ([`Self::feed_events`]); what the card adds is the place they act on.
    ///
    /// **A press and release outside the card back out of the list**, as `Esc`
    /// does with the query empty: [`ListReport::BackedOut`] is among the
    /// reports. That is a press anywhere but on the card, the cell it hangs
    /// from included; a click on another cell is the band's, which opens that
    /// cell's list in its place.
    pub fn show_card(&mut self, ctx: &egui::Context, cell: egui::Rect, mode: Mode) -> CardDrawn {
        let frame = floating_card_frame(mode);
        // The frame draws its rule on the card's top and foot outside the list's
        // height, so the list is given that much less.
        let room =
            (ctx.content_rect().bottom() - cell.bottom() - CARD_MARGIN - 2.0 * CARD_RULE).max(0.0);
        let shown = egui::Area::new(egui::Id::new("shelf-column-card"))
            .order(egui::Order::Foreground)
            .fixed_pos(cell.left_bottom())
            .constrain(true)
            .fade_in(false)
            .show(ctx, |ui| {
                frame.show(ui, |ui| {
                    ui.set_width(CARD_WIDTH - 2.0 * CARD_RULE);
                    egui::ScrollArea::vertical()
                        .max_height(room)
                        .auto_shrink([false, true])
                        .show(ui, |ui| self.show(ui, mode))
                        .inner
                })
            });
        let card = shown.inner;
        let mut list = card.inner;
        let rect = card.response.rect;
        let outside = ctx.input(|i| {
            i.pointer.primary_clicked()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|at| !rect.contains(at))
        });
        if outside {
            list.reports.push(ListReport::BackedOut);
        }
        CardDrawn { rect, cell, list }
    }
}

#[cfg(test)]
mod paint_words_tests {
    use super::*;

    /// Whether the cell's trailing mark is drawn for a cell `width` wide: the
    /// dot among the shapes of a set channel, or the triangle `paint_words`
    /// answers for one that warns.
    fn mark_drawn(width: f32, set: bool, warns: bool, scale: Option<&str>) -> bool {
        let ctx = egui::Context::default();
        let mut triangle = None;
        let out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let painter = ui.painter().clone();
            let cell = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(width, 40.0));
            let words = CellWords {
                word: "colour",
                value: "a long column name".to_owned(),
                previewed: false,
                empty: false,
                set,
                warns,
                scale: scale.map(str::to_owned),
            };
            triangle = paint_words(ui, &painter, cell, ShelfChannel::Colour, &words, Mode::Dark);
        });
        if warns {
            return triangle.is_some();
        }
        out.shapes.iter().any(|clipped| {
            matches!(&clipped.shape, egui::Shape::Circle(c) if (c.radius - MARKER_RADIUS).abs() < 1e-3)
        })
    }

    /// The narrowest whole width, from 40 up, at which the mark is drawn.
    fn narrowest(set: bool, warns: bool, scale: Option<&str>) -> f32 {
        (40..400)
            .map(|w| w as f32)
            .find(|w| mark_drawn(*w, set, warns, scale))
            .expect("the mark is drawn at some width")
    }

    #[test]
    fn a_set_channel_keeps_its_dot_wherever_the_cell_has_room_for_it() {
        let narrowest = narrowest(true, false, None);
        // Wherever the dot fits at all it is drawn, however the word is cut.
        for width in (narrowest as i32..300).map(|w| w as f32) {
            assert!(
                mark_drawn(width, true, false, None),
                "dot missing at {width}"
            );
        }
        // The word and the dot together need more than 88, so a cell the word
        // used to crowd the dot out of is covered.
        assert!(narrowest < 88.0, "narrowest {narrowest}");
        assert!(
            !mark_drawn(200.0, false, false, None),
            "an unset channel draws no dot"
        );
    }

    #[test]
    fn a_warning_triangle_and_a_scaled_word_keep_their_marks_too() {
        for scale in [None, Some("sqrt")] {
            let narrowest = narrowest(false, true, scale);
            // The word and the triangle together need more than 88.
            assert!(narrowest < 88.0, "narrowest {narrowest} for {scale:?}");
            for width in (narrowest as i32..300).map(|w| w as f32) {
                assert!(
                    mark_drawn(width, false, true, scale),
                    "triangle missing at {width}"
                );
            }
        }
    }
}
