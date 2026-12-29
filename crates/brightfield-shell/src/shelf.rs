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
//! **A label and a size have a cell while the mark can use one**: a `text`
//! mark's band ends in a label cell and a `dot`'s in a size cell
//! ([`ShelfChannels::cells`]), and their keys, `t` and `s`, answer while the
//! cell is drawn. A preview of another mark leaves the cells as they are.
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
//! band's width and how many cells it has. A label or a size cell with nothing
//! on it and its list closed is a small one, its key and its word alone, so the
//! columns on the other cells keep the room; it takes a full share as its list
//! opens, and keeps it once a column is chosen.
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
//! Channel names carry no hue: cells sit on the neutral header surface, the
//! open cell adds a bar along its foot in the design system's focus/tab ink
//! (`tabs.active_bar`), and each cell bound to a column displays that column's
//! shared [`crate::column_mark::ColumnMark`] chip (glyph, name, and kind
//! colours).
//!
//! # Keys
//!
//! The keys are the registry's, in its Shelf context: `m` `x` `y` `c` go to a
//! cell, as `t` and `s` do where the mark has a label or a size cell, `h` `l`
//! (and the arrows) move to the cell beside and stop at the mark's cell on the
//! left and at the last cell on the right, `Tab` turns a cell's
//! list between its columns or marks, its settings and what is set on the chart,
//! as a click on one of those words does, and `Esc` leaves the open cell.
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
//! # A summary
//!
//! An axis drawn as one figure a group says which after its column, `wind,
//! average`, and a name too long for the cell is cut before the summary is. The
//! summary row, first in the axis's settings, changes it. The row is there
//! where the mark can draw a summary, which leaves out an axis of names, a map
//! and a mark split by colour (`crate::shelf_edit::axis_summary`).
//!
//! # The mark's settings
//!
//! The mark's rows are size and opacity, listed as soon as `Tab` turns to the
//! settings and narrowed by typing a name. Size is a dot's radius in pixels,
//! written as the mark's `r`, and is muted with its reason on any other mark;
//! opacity is written as the mark's `opacity`. Both are options of the marks the
//! cell stands for, so on a chart of several layers they are the open layer's,
//! and a ghost layer takes them with the layer highlighted over it. A size of one
//! column is the size cell's, and the row says so. Any other size or
//! opacity the file binds to a column or a `$param` reads as the file's own and
//! is left as written.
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
//! once, because Mosaic's pivot is 0 and its steps are rounded thresholds; quantile
//! writes its count too, nine unless one is typed, and log has none; a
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
//! a ramp. A quantile scale is cut from the rows, so its domain row takes no
//! typed ends, and a log scale's takes none at or below zero; ends the file
//! holds that the scale cannot use are kept and the row says so. Quantile and
//! log are offered where a dot or a choropleth is drawn, the marks that draw
//! them. A scale or domain the shelf does not offer, such as `symlog` or a
//! `$param`, reads on its row as the file's, set and muted, and the row writes
//! nothing over it.
//!
//! The legend row places the legend at the right (a legend item in the plot),
//! below it (a `vconcat` of the plot and a `legend: color`), or nowhere, and
//! reads the placement the file holds; a file with no legend node draws none.
//! While colour's list is open, a focus ring is drawn round the legend, cut
//! back so it stays out of the plot's data area. The legend is a block, so it
//! gets a ring where an axis gets a bar.

mod card;
mod list;
mod list_ui;
mod settings;

use std::sync::OnceLock;

use brightfield_keys::dispatch::{resolution_table, DispatchContext, ResolutionTable};
use brightfield_keys::registry::{keymap_bindings, registry, BindingContext};
use brightfield_spec::ast::{AggregateFunc, Mark, PlotNode, SpecValue, ValueOrParamRef};
use brightfield_spec::layout::ScaleType;
use brightfield_spec::vocab::{is_colour_literal, MarkKind};
use brightfield_workbench::channel::{self, ShelfChannel, BAND_HEIGHT};
use brightfield_workbench::chrome;
use meridian_design::{control, semantic, spacing, typography};
use meridian_egui::{icons, key_chip};

use crate::column_mark::{ColumnMark, ColumnMarkDrawn, ColumnMarkIndex, MarkPaint, MarkShape};
use crate::design::Mode;
use crate::protocol::ui_font;
use crate::shelf_edit::{
    column_name_of, mark_cell_marks, marks_of, positioned_mark, primary_mark, reads_selection,
    shelf_layers, summary_word, LABEL_KEY, SIZE_KEY,
};
pub use crate::shelf_edit::{
    default_marks, offer_marks, offer_marks_for_layer, ListMark, ShelfLayer,
    DRAWN_FROM_A_FILE_REASON, UNIMPLEMENTED_MARK_REASON,
};
use crate::text_ink;
pub use card::{
    card_placement, floating_card_frame, CardDrawn, CardPlacement, CARD_MIN_LIST_HEIGHT, CARD_WIDTH,
};
pub use list::{
    ColumnList, ColumnListRequest, End, EndFields, ListColumn, ListReport, ListTab, RowField,
};
pub use list_ui::{
    foot_sentence, ListDrawn, ListRowDrawn, SchemeDrawn, SetGroupDrawn, SettingRowDrawn, TabDrawn,
    TabsDrawn, MARK_QUERY_PLACEHOLDER, NOTHING_SET, NOW_TAG, QUERY_PLACEHOLDER,
};
use list_ui::{warning_ink, MARKER_RADIUS, WARNING_BOX};
pub use settings::{
    auto_pivot, diverging_strip, end_number, end_text, format_preset, format_specifier,
    opacity_number, own_colour_range, pivot_number, pivot_text, row_default, row_key, scheme_strip,
    size_number, steps_count, ticks_count, ChannelSettings, ColourScaleFacts, ColourScaleWrite,
    Ends, FormatFacts, FormatPreferenceOffer, Number, RangeFacts, RowEdit, RowStep, SettingKind,
    SettingRow, SettingValue, AUTO, BAND_SCALE, COLOUR_SCALE_STEPS, CUSTOM_FORMAT, CUSTOM_RANGE,
    DEFAULT_FORMAT, DOMAIN_ROW, FIXED_DOMAIN, FORMAT_PRESETS, FORMAT_ROW, GRID_ROW, LEGEND_ROW,
    LEGEND_STEPS, LOG_CANNOT, MAX_DOT_SIZE, NO_TITLE, OFF, ON, OPACITY_ROW, OWN_PAIR, PIVOT_ROW,
    RANGE_ROW, REVERSE_ROW, SCALE_ROW, SCALE_STEPS, SCHEME_ROW, SIZE_ROW, STEPS_ROW, SUMMARY_ROW,
    TICKS_ROW, TIME_SCALE, TITLE_NEEDS_TEXT, TITLE_ROW, ZERO_ROW,
};
pub(crate) use settings::{
    coloured_marks_of, drawn_colour_range, log_refusal, mark_option_is_the_files,
    mark_reads_colour_data,
};

/// What a channel with no column reads.
pub const ADD_A_COLUMN: &str = "add a column";

/// The word that stands beside a column being previewed.
pub const PREVIEW: &str = "preview";

/// What a channel bound to something other than a column or a summary of one
/// reads: a transform, an expression or a param.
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
    /// One figure a group (`{ avg: wind }`).
    Summary {
        /// The figure.
        func: AggregateFunc,
        /// The column it is of, `None` for a count of rows.
        column: Option<String>,
    },
    /// Something that is neither a plain column nor a summary: a transform, an
    /// expression or a param.
    Expression,
}

/// What a count of rows reads in place of a column's name: `rows, count`.
pub const ROWS: &str = "rows";

impl Binding {
    /// The column held, plainly or through a summary.
    #[must_use]
    pub fn column(&self) -> Option<&str> {
        match self {
            Self::Column(name) => Some(name),
            Self::Summary { column, .. } => column.as_deref(),
            Self::Unset | Self::Expression => None,
        }
    }

    /// The title brightfield draws on an axis that holds this and names none.
    pub(crate) fn derived_title(&self) -> Option<&str> {
        match self {
            Self::Summary {
                func: AggregateFunc::Count,
                ..
            } => Some("Count"),
            _ => self.column(),
        }
    }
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
    /// The channel the mark's kind has to itself, and what it is bound to: a
    /// `text` mark's label, a `dot`'s size, and none on any other kind.
    pub own: Option<(ShelfChannel, Binding)>,
}

impl ShelfChannels {
    /// The channels `plot`'s marks take, or `None` when it has no mark.
    ///
    /// The mark is the kind of the first mark that binds x or y and reads
    /// through a selection, of the first that binds either when none does, or of
    /// the first mark when no mark binds one, so neither a map's countries nor
    /// the ghost drawn behind its selected rows names the map's mark. x and y
    /// are read from that mark, which is the one a summary is written on, or
    /// from the first mark that binds the axis where that one does not.
    /// Colour is read where
    /// [`crate::shelf_edit::put_colour`] writes it: the first mark that reads
    /// through a selection, or the first mark when no mark does, so the map's
    /// ghost layer, which takes a literal ink and no column, is not the layer
    /// the cell reads: `colour_is_read_from_the_layer_the_shelf_writes_it_on`.
    #[must_use]
    pub fn of_plot(plot: &PlotNode) -> Option<Self> {
        Self::of_plot_layer(plot, 0)
    }

    /// The channels of `layer_index` in [`shelf_layers`] on `plot`, or `None`
    /// when `plot` has no marks.
    #[must_use]
    pub fn of_plot_layer(plot: &PlotNode, layer_index: usize) -> Option<Self> {
        let marks = marks_of(plot);
        let first = marks.first()?;
        let layers = shelf_layers(plot);
        let bound = |channel: &str, among: &[&Mark]| {
            among
                .iter()
                .find(|m| m.options.contains_key(channel))
                .map_or(Binding::Unset, |m| binding(m, channel))
        };
        let axis = |channel: &str, among: &[&Mark]| {
            positioned_mark(among)
                .filter(|m| m.options.contains_key(channel))
                .map_or_else(|| bound(channel, among), |m| binding(m, channel))
        };
        if layers.len() <= 1 && layer_index == 0 {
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
            return Some(Self {
                mark: positioned.kind.wire_name().to_string(),
                x: axis("x", &marks),
                y: axis("y", &marks),
                colour: bound(COLOUR_KEY, painted),
                own: own_channel(plot, layer_index),
            });
        }
        let layer = layers.get(layer_index).or_else(|| layers.first())?;
        let layer_marks: Vec<&Mark> = layer
            .mark_ordinals
            .iter()
            .filter_map(|&ord| marks.get(ord).copied())
            .collect();
        if layer_marks.is_empty() {
            return None;
        }
        let highlighted: Vec<&Mark> = layer_marks
            .iter()
            .copied()
            .filter(|m| reads_selection(m))
            .collect();
        let painted: &[&Mark] = if highlighted.is_empty() {
            &layer_marks[..1]
        } else {
            &highlighted
        };
        Some(Self {
            mark: layer.kind.wire_name().to_string(),
            x: axis("x", &layer_marks),
            y: axis("y", &layer_marks),
            colour: bound(COLOUR_KEY, painted),
            own: own_channel(plot, layer_index),
        })
    }

    /// The channels the band has a cell for, in the order it draws them: the
    /// four every mark has, and the one this mark has to itself. The one list
    /// the band's cells, its keys and the open list's keys are read from.
    #[must_use]
    pub fn cells(&self) -> Vec<ShelfChannel> {
        ShelfChannel::STANDING
            .into_iter()
            .chain(self.own.as_ref().map(|(channel, _)| *channel))
            .collect()
    }

    /// What `channel`'s cell names, as the band words it with no preview up:
    /// the mark's kind, the column, [`AN_EXPRESSION`], or [`ADD_A_COLUMN`] for
    /// a channel the mark leaves unbound. The second value says the channel is
    /// empty.
    #[must_use]
    pub fn says(&self, channel: ShelfChannel) -> (String, bool) {
        match self.binding(channel) {
            None if channel != ShelfChannel::Mark => (ADD_A_COLUMN.to_string(), true),
            None => (self.mark.clone(), false),
            Some(Binding::Column(name)) => (name.clone(), false),
            Some(Binding::Summary { func, column }) => (
                format!(
                    "{}, {}",
                    column.as_deref().unwrap_or(ROWS),
                    summary_word(*func)
                ),
                false,
            ),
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
            ShelfChannel::Label | ShelfChannel::Size => self
                .own
                .as_ref()
                .filter(|(own, _)| *own == channel)
                .map(|(_, binding)| binding),
        }
    }
}

/// The channel the mark of `layer_index` on `plot` has to itself, and what it is
/// bound to, read from the mark highlighted over a ghost where there is one. A
/// size of one number is the mark's setting and not a column, so the cell reads
/// as empty.
fn own_channel(plot: &PlotNode, layer_index: usize) -> Option<(ShelfChannel, Binding)> {
    let (kind, ordinals) = mark_cell_marks(plot, layer_index)?;
    let (channel, key) = match kind {
        MarkKind::Text => (ShelfChannel::Label, LABEL_KEY),
        MarkKind::Dot => (ShelfChannel::Size, SIZE_KEY),
        _ => return None,
    };
    let marks = marks_of(plot);
    let mut of_kind = ordinals
        .iter()
        .map(|&i| marks[i])
        .filter(|m| m.kind == kind);
    let first = of_kind.next()?;
    let mark = std::iter::once(first)
        .chain(of_kind)
        .find(|m| reads_selection(m))
        .unwrap_or(first);
    let bound = if channel == ShelfChannel::Size && !mark_option_is_the_files(mark, key) {
        Binding::Unset
    } else {
        binding(mark, key)
    };
    Some((channel, bound))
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
    match column_name_of(mark, channel) {
        Some(name) if channel == COLOUR_KEY && is_colour_literal(&name) => Binding::Unset,
        Some(name) => Binding::Column(name),
        None => match mark.options.get(channel) {
            None | Some(ValueOrParamRef::Value(SpecValue::Null)) => Binding::Unset,
            Some(ValueOrParamRef::Value(SpecValue::Aggregate { func, column }))
                if channel != COLOUR_KEY =>
            {
                Binding::Summary {
                    func: *func,
                    column: column.clone(),
                }
            }
            Some(ValueOrParamRef::Value(SpecValue::Transform(computed)))
                if channel != COLOUR_KEY =>
            {
                match computed.as_aggregate_struct_field() {
                    Some((func, _, label)) => Binding::Summary {
                        func,
                        column: Some(label),
                    },
                    None => Binding::Expression,
                }
            }
            Some(_) => Binding::Expression,
        },
    }
}

/// Height in logical points of the shelf's layer strip drawn above the
/// channel band when a chart has multiple layers or can add one.
pub const LAYER_STRIP_HEIGHT: f32 = 26.0;

/// What the shelf's layer strip drew in one frame.
#[derive(Clone, Debug)]
pub struct LayerStripDrawn {
    /// The whole layer strip rectangle.
    pub rect: egui::Rect,
    /// Clickable rectangles of each layer chip drawn, in layer order.
    pub layers: Vec<egui::Rect>,
    /// The layer chip clicked this frame, if any.
    pub clicked_layer: Option<usize>,
    /// The layer whose remove (`×`) button was clicked this frame, if any.
    pub remove_layer: Option<usize>,
    /// The `+ Add layer` button rectangle, when drawn.
    pub add_layer: Option<egui::Rect>,
    /// Whether `+ Add layer` was clicked this frame.
    pub add_layer_clicked: bool,
}

/// Draw the shelf's layer strip: one chip per editable layer (`<table> · <mark>`)
/// with a remove control on the active layer when more than one layer exists,
/// and a trailing `+ Add layer` button when `can_add` is true.
///
/// The trailing `+ Add layer` control reserves its width first so it stays
/// reachable on narrow panes; any layer chip that would clip past the remaining
/// room is omitted without registering an off-screen hit rect.
pub fn draw_layer_strip(
    ui: &mut egui::Ui,
    layers: &[ShelfLayer],
    active: usize,
    can_add: bool,
    mode: Mode,
) -> LayerStripDrawn {
    let sem = semantic(mode.is_dark());
    let (strip, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), LAYER_STRIP_HEIGHT),
        egui::Sense::hover(),
    );
    let painter = ui.painter().clone();
    painter.rect_filled(strip, 0.0, chrome::colour(sem.surfaces.header));
    painter.line_segment(
        [
            egui::pos2(strip.left(), strip.bottom() - 0.5),
            egui::pos2(strip.right(), strip.bottom() - 0.5),
        ],
        egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
    );

    let font = egui::FontId::proportional(typography::UI_SIZE - 1.0);
    let caption_font = egui::FontId::monospace(typography::UI_SIZE - 2.5);
    let primary = chrome::colour(sem.text.primary);
    let secondary = chrome::colour(sem.text.secondary);
    let muted = chrome::colour(sem.text.muted);
    let focus_ink = chrome::colour(sem.borders.focus);
    let chip_pad_x = spacing::SPACE_3;
    let chip_gap = spacing::SPACE_2;

    // Reserve room at the trailing edge for `+ Add layer` when available.
    let mut add_layer = None;
    let mut add_layer_clicked = false;
    let mut chips_right = strip.right() - PAD;
    if can_add {
        let add_galley = painter.layout_no_wrap("+ Add layer".to_string(), font.clone(), primary);
        let add_w = add_galley.size().x + 2.0 * chip_pad_x;
        let add_left = (strip.right() - PAD - add_w).max(strip.left() + PAD);
        if add_left + add_w <= strip.right() - PAD + 0.5 {
            let add_rect = egui::Rect::from_min_max(
                egui::pos2(add_left, strip.top() + 3.0),
                egui::pos2(strip.right() - PAD, strip.bottom() - 3.0),
            );
            let resp = ui.interact(
                add_rect,
                ui.id().with("shelf-add-layer"),
                egui::Sense::click(),
            );
            resp.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Add layer")
            });
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                painter.rect_filled(add_rect, 0.0, chrome::colour(sem.rows.hover_background));
            }
            painter.rect_stroke(
                add_rect,
                0.0,
                egui::Stroke::new(1.0, chrome::colour(sem.borders.control)),
                egui::StrokeKind::Inside,
            );
            let text_pos = egui::pos2(
                add_rect.left() + chip_pad_x,
                add_rect.center().y - add_galley.size().y / 2.0,
            );
            painter.galley(text_pos, add_galley, primary);
            if resp.clicked() {
                add_layer_clicked = true;
            }
            add_layer = Some(add_rect);
            chips_right = add_rect.left() - spacing::SPACE_3;
        }
    }

    let mut x = strip.left() + PAD;
    let lead_galley = painter.layout_no_wrap("LAYERS".to_string(), caption_font, muted);
    if x + lead_galley.size().x + spacing::SPACE_3 <= chips_right {
        painter.galley(
            egui::pos2(x, strip.center().y - lead_galley.size().y / 2.0),
            lead_galley.clone(),
            muted,
        );
        x += lead_galley.size().x + spacing::SPACE_3;
    }

    let mut drawn_layers = Vec::with_capacity(layers.len());
    let mut clicked_layer = None;
    let mut remove_layer = None;
    let removable = layers.len() > 1;
    let remove_w = 16.0;

    for (index, layer) in layers.iter().enumerate() {
        let is_active = index == active;
        let label = match &layer.table {
            Some(table) => format!("{table} \u{b7} {}", layer.kind.wire_name()),
            None => format!("layer {} \u{b7} {}", index + 1, layer.kind.wire_name()),
        };
        let ink = if is_active { primary } else { secondary };
        let show_remove = removable && is_active;
        let extra_remove = if show_remove {
            spacing::SPACE_1 + remove_w
        } else {
            0.0
        };
        let avail = (chips_right - x).max(0.0);
        if avail < 28.0 + extra_remove {
            break;
        }
        let max_text = (avail - 2.0 * chip_pad_x - extra_remove).max(0.0);
        let galley = text_ink::fit(&painter, &label, font.clone(), max_text, ink);
        let chip_w = (galley.size().x + 2.0 * chip_pad_x + extra_remove).min(avail);
        let chip_rect = egui::Rect::from_min_max(
            egui::pos2(x, strip.top() + 2.0),
            egui::pos2(x + chip_w, strip.bottom() - 2.0),
        );

        let (select_rect, remove_rect) = if show_remove {
            let rem = egui::Rect::from_min_max(
                egui::pos2(chip_rect.right() - remove_w - 2.0, chip_rect.top()),
                egui::pos2(chip_rect.right() - 2.0, chip_rect.bottom()),
            );
            let sel = egui::Rect::from_min_max(
                chip_rect.left_top(),
                egui::pos2(rem.left(), chip_rect.bottom()),
            );
            (sel, Some(rem))
        } else {
            (chip_rect, None)
        };

        let resp = ui.interact(
            select_rect,
            ui.id().with(("shelf-layer", index)),
            egui::Sense::click(),
        );
        resp.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Button, true, is_active, label.clone())
        });
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if is_active {
            painter.rect_filled(chip_rect, 0.0, chrome::colour(sem.rows.cursor_background));
            let bar = egui::Rect::from_min_max(
                egui::pos2(chip_rect.left(), chip_rect.bottom() - 2.0),
                chip_rect.right_bottom(),
            );
            painter.rect_filled(bar, 0.0, focus_ink);
        } else if resp.hovered() {
            painter.rect_filled(chip_rect, 0.0, chrome::colour(sem.rows.hover_background));
        }
        let text_pos = egui::pos2(
            chip_rect.left() + chip_pad_x,
            chip_rect.center().y - galley.size().y / 2.0,
        );
        painter.galley(text_pos, galley, ink);
        if resp.clicked() {
            clicked_layer = Some(index);
        }

        if let Some(rem) = remove_rect {
            let rem_resp = ui.interact(
                rem,
                ui.id().with(("shelf-layer-remove", index)),
                egui::Sense::click(),
            );
            rem_resp.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    true,
                    format!("Remove layer {label}"),
                )
            });
            if rem_resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                painter.rect_filled(rem, 0.0, chrome::colour(sem.rows.hover_background));
            }
            let x_galley = painter.layout_no_wrap("\u{d7}".to_string(), font.clone(), muted);
            painter.galley(
                egui::pos2(
                    rem.center().x - x_galley.size().x / 2.0,
                    rem.center().y - x_galley.size().y / 2.0,
                ),
                x_galley,
                muted,
            );
            if rem_resp.clicked() {
                remove_layer = Some(index);
            }
        }

        drawn_layers.push(chip_rect);
        x = chip_rect.right() + chip_gap;
    }

    LayerStripDrawn {
        rect: strip,
        layers: drawn_layers,
        clicked_layer,
        remove_layer,
        add_layer,
        add_layer_clicked,
    }
}

/// What a band drew in one frame.
#[derive(Clone, Debug)]
pub struct BandDrawn {
    /// The whole band.
    pub rect: egui::Rect,
    /// The channel of each cell, in the order drawn ([`ShelfChannels::cells`]).
    pub channels: Vec<ShelfChannel>,
    /// Each cell, in the order of `channels`, which is by
    /// [`ShelfChannel::index`].
    pub cells: Vec<egui::Rect>,
    /// The cell a click landed on this frame, which is also the cell now open.
    pub clicked: Option<ShelfChannel>,
    /// Where each cell drew the warning triangle, in the order of `channels`:
    /// on a cell one of whose rows warns, where its word leaves the room.
    pub warnings: Vec<Option<egui::Rect>>,
    /// The shared column mark painted inside each cell, in the order of
    /// `channels` (`None` for the mark cell, empty channels, expressions, or
    /// columns absent from the band's mark index).
    pub column_marks: Vec<Option<ColumnMarkDrawn>>,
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
    /// Shared column marks for the layer's table, used to paint bound and
    /// previewed columns with the same glyph, colour, and chip shape as the
    /// grid and Column Explorer.
    column_marks: ColumnMarkIndex,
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
            column_marks: ColumnMarkIndex::new(),
        }
    }

    /// Hand the band the table's [`ColumnMarkIndex`] so cells holding a column
    /// paint its shared glyph, kind colour, and chip shape.
    pub fn set_column_marks(&mut self, marks: ColumnMarkIndex) {
        self.column_marks = marks;
    }

    /// Hand the band what the settings of the mark, x, y and colour read, as the
    /// plot's spec changes.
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
    /// the open cell and the preview where they are. A cell the mark no longer
    /// has cannot stay open, so the mark's opens in its place.
    pub fn set_channels(&mut self, channels: ShelfChannels) {
        self.channels = channels;
        if self
            .active
            .is_some_and(|open| !self.channels.cells().contains(&open))
        {
            self.activate(ShelfChannel::Mark);
        }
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
    /// The `go-to-…-cell` verbs open a cell the band draws, and do nothing for
    /// one it does not. `move-shelf-left` and
    /// `move-shelf-right` open the cell beside the open one, and stop at the
    /// mark's cell and at the last; with no cell open they open none.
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
            "go-to-label-cell" => return self.open(ShelfChannel::Label),
            "go-to-size-cell" => return self.open(ShelfChannel::Size),
            "move-shelf-left" => self.step(-1),
            "move-shelf-right" => self.step(1),
            "back-out-of-shelf" => self.leave(),
            _ => return false,
        }
        true
    }

    /// Open `channel`'s cell where the band draws one, and say whether it does.
    fn open(&mut self, channel: ShelfChannel) -> bool {
        let drawn = self.channels.cells().contains(&channel);
        if drawn {
            self.activate(channel);
        }
        drawn
    }

    /// Open the cell `by` places from the open one, where there is one.
    fn step(&mut self, by: isize) {
        let Some(open) = self.active else { return };
        let to = open.index().checked_add_signed(by);
        if let Some(next) = to.and_then(|i| self.channels.cells().get(i).copied()) {
            self.activate(next);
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
                // A settings row being typed previews no column, so the cell
                // keeps the name it has.
                // The channels are the page drawn's, so a previewed column drawn
                // as a summary says which.
                let drawn = self.channels.binding(channel);
                let says_it = matches!(drawn, Some(Binding::Summary { .. }))
                    && drawn.and_then(Binding::column) == Some(column);
                let (value, empty) = if column.is_empty() || says_it {
                    self.channels.says(channel)
                } else {
                    (column.clone(), false)
                };
                let tail = self.summary_tail(channel, &value);
                return CellWords {
                    word,
                    value,
                    tail,
                    previewed: true,
                    empty,
                    set,
                    warns,
                    scale,
                };
            }
        }
        let (value, empty) = self.channels.says(channel);
        let tail = self.summary_tail(channel, &value);
        CellWords {
            word,
            value,
            tail,
            previewed: false,
            empty,
            set,
            warns,
            scale,
        }
    }

    /// How many bytes at the end of `value`, what `channel`'s cell says, name the
    /// summary: `, average`.
    fn summary_tail(&self, channel: ShelfChannel, value: &str) -> usize {
        match self.channels.binding(channel) {
            Some(Binding::Summary { func, .. }) => {
                let tail = format!(", {}", summary_word(*func));
                if value.ends_with(&tail) {
                    tail.len()
                } else {
                    0
                }
            }
            _ => 0,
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
        let channels = self.channels.cells();
        let mut left = band.left();
        // Opened, the cell is full before its list previews a column, so the
        // cells stand still while the list's cursor moves.
        let last_small = self
            .channels
            .own
            .as_ref()
            .is_some_and(|(own, on)| *on == Binding::Unset && self.active != Some(*own));
        let cells: Vec<egui::Rect> = channel::cell_widths(band.width(), channels.len(), last_small)
            .into_iter()
            .map(|width| {
                let cell = egui::Rect::from_min_max(
                    egui::pos2(left, band.top()),
                    egui::pos2(left + width, band.bottom()),
                );
                left += width;
                cell
            })
            .collect();

        let painter = ui.painter().clone();
        painter.rect_filled(band, 0.0, chrome::colour(sem.surfaces.header));

        let mut clicked = None;
        let mut warnings = Vec::with_capacity(cells.len());
        let mut column_marks = Vec::with_capacity(cells.len());
        for (&channel, &cell) in channels.iter().zip(&cells) {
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
            if channel.index() > 0 {
                painter.line_segment(
                    [
                        egui::pos2(cell.left(), band.top() + RULE_INSET),
                        egui::pos2(cell.left(), band.bottom() - RULE_INSET),
                    ],
                    egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
                );
            }
            if last_small && channel.index() + 1 == channels.len() {
                paint_small(ui, &painter, cell, channel, words.word, mode);
                warnings.push(None);
                column_marks.push(None);
            } else {
                let bound_mark = self.cell_column_mark(channel, &words);
                let (warn, drawn_mark) =
                    paint_words(ui, &painter, cell, channel, &words, bound_mark, mode);
                warnings.push(warn);
                column_marks.push(drawn_mark);
            }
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
        if let Some((_open, cell)) = self
            .active
            .and_then(|open| Some((open, cells.get(open.index())?)))
        {
            let bar = egui::Rect::from_min_max(
                egui::pos2(cell.left(), cell.bottom() - control::TAB_BAR_WIDTH),
                cell.right_bottom(),
            );
            painter.rect_filled(bar, 0.0, chrome::colour(sem.tabs.active_bar));
        }

        BandDrawn {
            rect: band,
            channels,
            cells,
            clicked,
            warnings,
            column_marks,
        }
    }

    /// Resolve the [`ColumnMark`] for the column displayed in `channel`'s cell,
    /// if `channel` holds or previews a column known to [`Self::column_marks`].
    fn cell_column_mark(&self, channel: ShelfChannel, words: &CellWords) -> Option<&ColumnMark> {
        if channel == ShelfChannel::Mark || words.empty {
            return None;
        }
        let col_name = if words.previewed {
            if let Some((on, col)) = &self.preview {
                if *on == channel && !col.is_empty() {
                    Some(col.as_str())
                } else {
                    self.channels.binding(channel).and_then(Binding::column)
                }
            } else {
                self.channels.binding(channel).and_then(Binding::column)
            }
        } else {
            self.channels.binding(channel).and_then(Binding::column)
        }?;
        self.column_marks.get(col_name)
    }
}

/// What one cell says.
struct CellWords {
    word: &'static str,
    value: String,
    /// How many bytes of `value`'s end the cell keeps whole when it cuts the
    /// value to its room: the summary, which is always in sight.
    tail: usize,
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

/// Paint a cell with nothing on it that gives its room to the others: its keycap
/// and the channel's word, on the band's midline.
fn paint_small(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    cell: egui::Rect,
    channel: ShelfChannel,
    word: &str,
    mode: Mode,
) {
    let muted = chrome::colour(semantic(mode.is_dark()).text.muted);
    let mut keycap = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(cell.shrink2(egui::vec2(PAD, 0.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let left = key_chip(&mut keycap, cell_key(channel)).rect.right() + KEY_GAP;
    let font = egui::FontId::monospace(typography::UI_SIZE - 2.5);
    let room = (cell.right() - PAD / 2.0 - left).max(0.0);
    let said = text_ink::fit(painter, word, font, room, muted);
    let top = cell.center().y - said.size().y / 2.0;
    painter.galley(egui::pos2(left, top), said, muted);
}

/// Paint one cell's contents: the keycap, the channel's word over the column's
/// or mark's name, the chevron on the word's line and *preview*, beside the word or in its place
/// where only one of them fits. The word
/// reads `x · log` while the scale is not linear, and a dot follows it while a
/// value of the channel is set, or the warning triangle while one of its rows
/// warns. Answers where the triangle was drawn.
fn paint_words(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    cell: egui::Rect,
    channel: ShelfChannel,
    words: &CellWords,
    column_mark: Option<&ColumnMark>,
    mode: Mode,
) -> (Option<egui::Rect>, Option<ColumnMarkDrawn>) {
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
    // *preview* takes the word's place where the cell has room for only one of
    // them: the keycap says which cell this is, and nothing else says the column
    // is not kept.
    let width_of = |said: &str| {
        painter
            .layout_no_wrap(said.to_owned(), label_font.clone(), muted)
            .size()
            .x
    };
    let preview_width = width_of(PREVIEW);
    let heading = match &words.scale {
        Some(scale) => format!("{} \u{b7} {scale}", words.word),
        None => words.word.to_owned(),
    };
    let instead = words.previewed
        && preview_width <= room
        && width_of(&heading) + spacing::SPACE_3 + preview_width > room;
    let said = if instead { PREVIEW.to_owned() } else { heading };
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
    if words.previewed && !instead {
        let preview = painter.layout_no_wrap(PREVIEW.to_owned(), label_font, muted);
        let at = label_right - preview.size().x;
        if at >= label_used + spacing::SPACE_3 {
            painter.galley(egui::pos2(at, block_top), preview, muted);
        }
    }

    // The column's name, cut with an ellipsis where the cell has no more room,
    // and the summary after it, which gives up its own letters last. When the
    // cell holds a known column, paint it through the shared ColumnMark chip.
    let room = (cell.right() - PAD - text_left).max(0.0);
    let value_top = block_top + label_h + LINE_GAP;
    let (name, summary_str) = words.value.split_at(words.value.len() - words.tail);
    let fit = |said: &str, room: f32| {
        text_ink::fit(painter, said, value_font.clone(), room.max(0.0), value_ink)
    };
    let mut summary = (!summary_str.is_empty()).then(|| (summary_str, fit(summary_str, room)));
    let kept = summary.as_ref().map_or(0.0, |(_, g)| g.size().x);
    let mut drawn_mark = None;
    if let Some(mark) = column_mark {
        let chip_room = (room - kept).max(0.0);
        let min_chip = ColumnMark::min_chip_width(painter, &value_font, control::ICON_XS);
        if let Some((said, galley)) = &mut summary {
            if chip_room < min_chip {
                *galley = fit(said.trim_start_matches(", "), room);
                painter.galley(egui::pos2(text_left, value_top), galley.clone(), value_ink);
                return (warning, None);
            }
        }
        let row_h = value_h.max(control::ICON_XS) + 2.0;
        let slot = egui::Rect::from_min_size(
            egui::pos2(text_left, value_top + value_h / 2.0 - row_h / 2.0),
            egui::vec2(chip_room, row_h),
        );
        let mut paint_params =
            MarkPaint::new(value_font.clone(), control::ICON_XS, MarkShape::Chip, mode);
        if words.previewed {
            paint_params.text_override = Some(value_ink);
        }
        let rendered = mark.paint(painter, slot, &paint_params);
        let summary_left = rendered.rect.right();
        drawn_mark = Some(rendered);
        if let Some((_, summary_galley)) = summary {
            painter.galley(
                egui::pos2(summary_left, value_top),
                summary_galley,
                value_ink,
            );
        }
    } else {
        let mut name = fit(name, room - kept);
        // Where even the name's ellipsis would push the summary off the cell, the
        // summary stands alone, without the comma that joined them.
        if let Some((said, galley)) = &mut summary {
            if name.size().x + kept > room {
                name = fit("", room);
                *galley = fit(said.trim_start_matches(", "), room);
            }
        }
        let summary_left = text_left + name.size().x;
        painter.galley(egui::pos2(text_left, value_top), name, value_ink);
        if let Some((_, summary)) = summary {
            painter.galley(egui::pos2(summary_left, value_top), summary, value_ink);
        }
    }
    (warning, drawn_mark)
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
        ShelfChannel::Label => "go-to-label-cell",
        ShelfChannel::Size => "go-to-size-cell",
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
        Key::A => "a",
        Key::M => "m",
        Key::X => "x",
        Key::Y => "y",
        Key::C => "c",
        Key::S => "s",
        Key::T => "t",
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

/// Whether `event` presses the registry's key for [`ADD_LAYER`] in the Shelf
/// context.
#[must_use]
pub fn adds_a_layer(event: &egui::Event) -> bool {
    let egui::Event::Key {
        key,
        pressed: true,
        modifiers,
        ..
    } = event
    else {
        return false;
    };
    modifiers.is_none()
        && key_token(*key).is_some_and(|t| {
            shelf_keys()
                .resolves(t, DispatchContext::ShelfFocused)
                .contains(&ADD_LAYER)
        })
}

/// The registry's verb that opens the Add layer sheet.
pub const ADD_LAYER: &str = "add-shelf-layer";

/// The registry's verb that takes back the last kept column.
pub const UNDO: &str = "undo";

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
                tail: 0,
                previewed: false,
                empty: false,
                set,
                warns,
                scale: scale.map(str::to_owned),
            };
            triangle = paint_words(
                ui,
                &painter,
                cell,
                ShelfChannel::Colour,
                &words,
                None,
                Mode::Dark,
            )
            .0;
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

    /// A summarised number says its summary whole, and the column's name is
    /// what is cut where the cell has no room for both.
    #[test]
    fn a_long_column_name_is_cut_and_its_summary_is_not() {
        let col_mark =
            ColumnMark::from_storage("a_very_long_column_name_that_never_fits", "DOUBLE");
        for mark_opt in [None, Some(&col_mark)] {
            let ctx = egui::Context::default();
            let cell = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(170.0, 40.0));
            let out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let painter = ui.painter().clone();
                let summary = ", average";
                let words = CellWords {
                    word: "y",
                    value: format!("a_very_long_column_name_that_never_fits{summary}"),
                    tail: summary.len(),
                    previewed: false,
                    empty: false,
                    set: false,
                    warns: false,
                    scale: None,
                };
                let _ = paint_words(
                    ui,
                    &painter,
                    cell,
                    ShelfChannel::Y,
                    &words,
                    mark_opt,
                    Mode::Dark,
                );
            });
            let drawn = |start: &str| {
                out.shapes
                    .iter()
                    .find_map(|clipped| match &clipped.shape {
                        egui::Shape::Text(text) if text.galley.text().starts_with(start) => {
                            Some((text.galley.elided, text.pos.x, text.galley.size().x))
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("{start} is not drawn"))
            };
            let (name_cut, name_left, name_width) = drawn("a_very");
            let (summary_cut, left, width) = drawn(", average");
            assert!(name_cut, "the name fits, so this tests nothing");
            assert!(!summary_cut, "the summary is cut");
            assert!(name_left + name_width <= left + 0.5, "they overlap");
            assert!(
                left + width <= cell.right(),
                "the summary runs off the cell"
            );
        }
    }

    /// However narrow the cell, neither the name nor the summary leaves it, and
    /// the summary is there without an orphan leading comma.
    #[test]
    fn a_summary_stays_inside_a_cell_too_narrow_for_the_name() {
        let col_mark = ColumnMark::from_storage("wind", "DOUBLE");
        for mark_opt in [None, Some(&col_mark)] {
            for width in (100..240).step_by(4) {
                let ctx = egui::Context::default();
                let cell =
                    egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width as f32, 40.0));
                let summary = ", average";
                let mut drawn_mark = None;
                let out = ctx.run_ui(egui::RawInput::default(), |ui| {
                    let painter = ui.painter().clone();
                    let words = CellWords {
                        word: "y",
                        value: format!("wind{summary}"),
                        tail: summary.len(),
                        previewed: false,
                        empty: false,
                        set: false,
                        warns: false,
                        scale: None,
                    };
                    let (_, mark) = paint_words(
                        ui,
                        &painter,
                        cell,
                        ShelfChannel::Y,
                        &words,
                        mark_opt,
                        Mode::Dark,
                    );
                    drawn_mark = mark;
                });
                let mut said = String::new();
                for clipped in &out.shapes {
                    if let egui::Shape::Text(text) = &clipped.shape {
                        let right = text.pos.x + text.galley.size().x;
                        assert!(
                            right <= cell.right() - PAD + 0.5 || text.galley.text().is_empty(),
                            "{:?} runs to {right} in a cell {width} wide",
                            text.galley.text()
                        );
                        if drawn_mark.is_none() && mark_opt.is_some() {
                            assert!(
                                !text.galley.text().starts_with(", "),
                                "orphan leading comma when chip omitted at width {width}: {:?}",
                                text.galley.text()
                            );
                        }
                        said.push_str(text.galley.text());
                    }
                }
                assert!(said.contains("average"), "{width}: {said}");
            }
        }
    }

    #[test]
    fn a_previewed_column_chip_uses_muted_label_ink() {
        let col_mark = ColumnMark::from_storage("wind", "DOUBLE");
        let ctx = egui::Context::default();
        let cell = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200.0, 40.0));
        let mut drawn_mark = None;
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            let painter = ui.painter().clone();
            let words = CellWords {
                word: "y",
                value: "wind".to_owned(),
                tail: 0,
                previewed: true,
                empty: false,
                set: false,
                warns: false,
                scale: None,
            };
            drawn_mark = paint_words(
                ui,
                &painter,
                cell,
                ShelfChannel::Y,
                &words,
                Some(&col_mark),
                Mode::Light,
            )
            .1;
        });
        let drawn = drawn_mark.expect("previewed column draws a chip");
        assert_eq!(
            drawn.text_colour,
            chrome::colour(semantic(false).text.secondary)
        );
        assert_eq!(
            drawn.glyph_colour,
            chrome::colour(col_mark.inks(Mode::Light).bar)
        );
    }
}
