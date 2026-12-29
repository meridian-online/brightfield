//! Rendering for the shelf list, tabs, settings rows, colour ramp strip, and foot hints.

use brightfield_render::past_ends::grouped as grouped_count;
use brightfield_render::scale::{ramp_at, SequentialScheme};
use brightfield_workbench::channel::ShelfChannel;
use brightfield_workbench::chrome;
use meridian_design::{control, semantic, spacing, typography};
use meridian_egui::{icons, key_chip};

use super::list::{ColumnList, End, ListReport, ListTab};
use super::settings::{
    format_preset_names, reachable_presets, scale_parameter, scheme_strip, ChannelSettings,
    FormatFacts, FormatPreferenceOffer, RangeFacts, RowEdit, RowStep, SettingRow, SettingValue,
    AUTO, CUSTOM_FORMAT, CUSTOM_RANGE, FORMAT_FIELD_SAYS, FORMAT_ROW, OWN_PAIR, PIVOT_ROW,
    SCALE_ROW, SCHEME_ROW, STEPS_ROW,
};
use crate::column_header::{column_header_frame, draw_rug_in_colour, GridDensity, RugDrawn};
use crate::column_mark::{ColumnMark, ColumnMarkDrawn, MarkPaint, MarkShape};
use crate::design::Mode;
use crate::protocol::{caption, caption_font, ui_font};
use crate::text_ink::{self, TwoEndedRow};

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
    /// The shared column mark painted on a column row (`None` on mark-list rows).
    pub mark: Option<ColumnMarkDrawn>,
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
    /// The bar under the word, in the focus/tab ink, on the open tab alone.
    pub bar: Option<egui::Rect>,
}

/// The tab strip as it was drawn.
#[derive(Clone, Debug)]
pub struct TabsDrawn {
    /// The strip's row, from the list's edge to its edge.
    pub rect: egui::Rect,
    /// Each tab, in the order drawn.
    pub tabs: Vec<TabDrawn>,
    /// The tab whose word was clicked this frame. The list is on it from the
    /// next frame.
    pub clicked: Option<ListTab>,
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
    /// Where the inline "Use as `<column>`'s format" action was drawn beneath
    /// the format row, when offered and visible within the clip rect.
    pub prefer_rect: Option<egui::Rect>,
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
    /// The focus ring (`borders.focus`) round the ramp, on the scheme the plot
    /// is drawn in and on no other.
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
pub(super) const MARKER_RADIUS: f32 = 3.0;

/// The width and height of the box the marker sits in.
const MARKER_BOX: f32 = 2.0 * MARKER_RADIUS;

/// The side of the box the warning triangle sits in, on a row or a cell that
/// warns.
pub(super) const WARNING_BOX: f32 = control::ICON_XS;

/// The ink of the warning triangle: the design system's warning status.
pub(super) fn warning_ink() -> egui::Color32 {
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
    /// keys move one cursor, so the two routes end on the same rows. A click on
    /// a word of the tab strip turns the list to that tab, as `Tab` does
    /// (`a_click_on_each_word_of_the_strip_turns_the_list_to_it`).
    ///
    /// The Meridian theme has to be applied to `ui`'s context, for the key
    /// chips' tokens and the faces. The row under the cursor wears a bar in
    /// `rows.cursor_bar`, [`control::ROW_BAR_WIDTH`] wide, and the foot prints `/`
    /// while the rows have the keys and not while the query has them:
    /// `the_foot_prints_slash_while_the_rows_have_the_keys_and_not_while_the_query_has_them`.
    pub fn show(&mut self, ui: &mut egui::Ui, mode: Mode) -> ListDrawn {
        self.show_inner(ui, mode, true)
    }

    /// Draw the list inside a floating card whose own frame paints the outer
    /// surface ring and panel corners (omitting the standalone square focus
    /// border).
    pub(super) fn show_in_card(&mut self, ui: &mut egui::Ui, mode: Mode) -> ListDrawn {
        self.show_inner(ui, mode, false)
    }

    fn show_inner(&mut self, ui: &mut egui::Ui, mode: Mode, draw_border: bool) -> ListDrawn {
        let mut drawn = self.show_tab(ui, mode, draw_border);
        // Turned once the frame is drawn, so the strip and the rows under it
        // are the same tab's.
        if let Some(tab) = drawn.tabs.as_ref().and_then(|tabs| tabs.clicked) {
            self.turn_to(tab, &mut drawn.reports);
        }
        drawn
    }

    /// Draw the list on the tab it is on.
    fn show_tab(&mut self, ui: &mut egui::Ui, mode: Mode, draw_border: bool) -> ListDrawn {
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
                draw_border,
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
                draw_border,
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
        let cursor_bar_ink = chrome::colour(sem.rows.cursor_bar);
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
                painter.rect_filled(strip, 0.0, cursor_bar_ink);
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
            let col_mark = self
                .column_marks
                .get(&column.name)
                .cloned()
                .unwrap_or_else(|| ColumnMark::from_storage(&column.name, &column.kind));
            let mark_paint = MarkPaint::new(ui_font(), control::ICON_XS, MarkShape::Inline, mode);
            // A column the engine measured draws its spread where its type
            // would stand, and the mark is fitted to what the rug leaves. A
            // column it did not measure draws its type beside the mark.
            let (mark_drawn, name_rect, kind, kind_rect, rug) =
                if let Some(moments) = column.moments.as_ref() {
                    let rug_cell = egui::Rect::from_min_max(
                        egui::pos2(content.right() - LIST_RUG_WIDTH, content.top()),
                        content.right_bottom(),
                    );
                    let rug = draw_rug_in_colour(
                        &painter,
                        rug_cell,
                        moments,
                        &rug_frame,
                        col_mark.inks(mode).bar,
                    );
                    let room = (rug_cell.left() - spacing::SPACE_3 - content.left()).max(0.0);
                    let slot =
                        egui::Rect::from_min_size(content.min, egui::vec2(room, content.height()));
                    let drawn_mark = col_mark.paint(&painter, slot, &mark_paint);
                    let nr = drawn_mark.name_rect;
                    (drawn_mark, nr, None, None, Some(rug))
                } else {
                    let kind_galley = text_ink::fit(
                        &painter,
                        &column.kind,
                        ui_font(),
                        (content.width() * 0.45).max(0.0),
                        muted,
                    );
                    let kind_pos = egui::pos2(
                        content.right() - kind_galley.size().x,
                        content.center().y - kind_galley.size().y / 2.0,
                    );
                    let kind_rect = egui::Rect::from_min_size(kind_pos, kind_galley.size());
                    let room = (kind_rect.left() - spacing::SPACE_3 - content.left()).max(0.0);
                    let slot =
                        egui::Rect::from_min_size(content.min, egui::vec2(room, content.height()));
                    let drawn_mark = col_mark.paint(&painter, slot, &mark_paint);
                    painter.galley(kind_pos, kind_galley, muted);
                    let nr = drawn_mark.name_rect;
                    (
                        drawn_mark,
                        nr,
                        Some(column.kind.clone()),
                        Some(kind_rect),
                        None,
                    )
                };
            rows.push(ListRowDrawn {
                column: column.name.clone(),
                mark: Some(mark_drawn),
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
        if draw_border {
            painter.rect_stroke(
                rect,
                0.0,
                egui::Stroke::new(1.0, chrome::colour(sem.borders.focus)),
                egui::StrokeKind::Inside,
            );
        }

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
    fn show_marks(
        &mut self,
        ui: &mut egui::Ui,
        mode: Mode,
        head: SettingsHead,
        draw_border: bool,
    ) -> ListDrawn {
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
        let cursor_bar_ink = chrome::colour(sem.rows.cursor_bar);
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
                painter.rect_filled(strip, 0.0, cursor_bar_ink);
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
                mark: None,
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
        if draw_border {
            painter.rect_stroke(
                rect,
                0.0,
                egui::Stroke::new(1.0, chrome::colour(sem.borders.focus)),
                egui::StrokeKind::Inside,
            );
        }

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
    /// text ink over a bar in `tabs.active_bar`, the others in a quieter ink,
    /// all over one rule. A click on a word turns the list to it, and the word
    /// under the pointer is in the text ink. The words take clicks and never the
    /// keyboard's focus, so the list keeps its keys after one. While a row's
    /// field is open a click on a word leaves the list on its tab
    /// (`a_click_on_a_word_of_the_strip_with_a_field_open_turns_nothing`).
    fn show_tabs(&self, ui: &mut egui::Ui, mode: Mode) -> TabsDrawn {
        let sem = semantic(mode.is_dark());
        let painter = ui.painter().clone();
        let width = ui.available_width();
        let (strip, strip_response) =
            ui.allocate_exact_size(egui::vec2(width, spacing::ROW_GRID), egui::Sense::hover());
        let strip_id = strip_response.id;
        painter.line_segment(
            [
                egui::pos2(strip.left(), strip.bottom() - 0.5),
                egui::pos2(strip.right(), strip.bottom() - 0.5),
            ],
            egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
        );
        let tab_bar_ink = chrome::colour(sem.tabs.active_bar);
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
                    ListTab::Columns => self.items_word().to_string(),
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
        let mut clicked = None;
        for (n, ((tab, text, ink), galley)) in texts.into_iter().zip(galleys).enumerate() {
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
            // The strip's height, and half the way to the separators.
            let hit = egui::Rect::from_min_max(
                egui::pos2(word.left() - gap / 2.0, strip.top()),
                egui::pos2(word.right() + gap / 2.0, strip.bottom()),
            )
            .intersect(strip);
            let takes_pointer = self.field.is_none();
            let sense = if takes_pointer {
                egui::Sense::CLICK
            } else {
                egui::Sense::hover()
            };
            let response = ui.interact(hit, strip_id.with(tab.word()), sense);
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::SelectableLabel,
                    takes_pointer,
                    open,
                    text.clone(),
                )
            });
            if takes_pointer && response.clicked() {
                clicked = Some(tab);
            }
            if takes_pointer && !open && response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                clipped.galley_with_override_text_color(word.min, galley, primary);
            } else {
                clipped.galley(word.min, galley, ink);
            }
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
                clipped.rect_filled(bar, 0.0, tab_bar_ink);
                bar
            });
            tabs.push(TabDrawn { tab, word, bar });
            x = word.right();
        }
        TabsDrawn {
            rect: strip,
            tabs,
            clicked,
        }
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
    /// each row rendered as it reads in its own channel's list and wearing
    /// `rows.cursor_bar` under the cursor. With an empty set list, the view reads [`NOTHING_SET`]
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
        draw_border: bool,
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
        // The column-preference offer a click landed on beneath the format row.
        let mut preferred: Option<FormatPreferenceOffer> = None;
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
            let cursor_bar_ink = chrome::colour(sem.rows.cursor_bar);
            let focus_ring_ink = chrome::colour(sem.borders.focus);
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
            let prefer_galley = (self.field.is_none() && reason.is_none())
                .then(|| {
                    row.format
                        .as_ref()
                        .and_then(|facts| facts.prefer_offer.as_ref())
                })
                .flatten()
                .map(|offer| {
                    let room = (width - 2.0 * (b.pad_x + spacing::SPACE_4)).max(0.0);
                    let galley = text_ink::fit(
                        &painter,
                        &offer.label(),
                        caption_font(),
                        room,
                        chrome::colour(sem.text.secondary),
                    );
                    (offer.clone(), galley)
                });
            let prefer_height = prefer_galley.as_ref().map_or(0.0, |(_, g)| {
                g.size().y + spacing::SPACE_1 + spacing::SPACE_2
            });
            let (rect, response) = ui.allocate_exact_size(
                egui::vec2(width, b.row + reason_height + offer_height + prefer_height),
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
                painter.rect_filled(strip, 0.0, cursor_bar_ink);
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
                                    egui::Stroke::new(RING_WIDTH, focus_ring_ink),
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
            let prefer_rect = prefer_galley.and_then(|(offer, galley)| {
                let top = line.bottom() + spacing::SPACE_1;
                let text_rect =
                    egui::Rect::from_min_size(egui::pos2(content.left(), top), galley.size());
                let visible_text = text_rect.intersect(ui.clip_rect());
                let is_visible = !visible_text.is_negative()
                    && visible_text.width() > 0.0
                    && visible_text.height() > 0.0;
                let hit = egui::Rect::from_min_max(
                    egui::pos2(content.left(), line.bottom()),
                    egui::pos2(text_rect.right().min(content.right()), rect.bottom()),
                );
                let visible_hit = hit.intersect(ui.clip_rect());
                let pointer = ui.input(|i| i.pointer.hover_pos());
                let hovered = is_visible
                    && response.hovered()
                    && pointer.is_some_and(|p| visible_hit.contains(p));
                let link_ink = if hovered {
                    primary
                } else {
                    chrome::colour(sem.text.secondary)
                };
                let rule_ink = if hovered {
                    primary
                } else {
                    chrome::colour(sem.borders.default_)
                };
                if hovered {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                painter.galley_with_override_text_color(text_rect.min, galley, link_ink);
                let underline_y = text_rect.bottom() + 0.5;
                painter.line_segment(
                    [
                        egui::pos2(text_rect.left(), underline_y),
                        egui::pos2(text_rect.right(), underline_y),
                    ],
                    egui::Stroke::new(1.0, rule_ink),
                );
                if is_visible && response.clicked() {
                    let at = response.interact_pointer_pos();
                    if at.is_some_and(|p| visible_hit.contains(p)) {
                        preferred = Some(offer);
                    }
                }
                is_visible.then_some(visible_text)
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
                prefer_rect,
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
        if draw_border {
            painter.rect_stroke(
                rect,
                0.0,
                egui::Stroke::new(1.0, chrome::colour(sem.borders.focus)),
                egui::StrokeKind::Inside,
            );
        }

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
        if let Some(offer) = preferred {
            if is_set_tab {
                self.set_pinned = None;
            }
            reports.push(ListReport::PreferFormat(offer));
        } else if let Some(edit) =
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

    /// What the list's first tab is called: the mark's cell lists marks.
    fn items_word(&self) -> &'static str {
        if self.is_marks() {
            "marks"
        } else {
            ListTab::Columns.word()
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
        // `Tab` on the set tab goes back to the marks on the mark's cell.
        let to_items = |hints: &[(&'static str, &'static str)]| {
            hints
                .iter()
                .map(|&(key, word)| match key {
                    "Tab" => (key, self.items_word()),
                    _ => (key, word),
                })
                .collect::<Vec<_>>()
        };
        let set_pairs = to_items(&SET_HINTS);
        let set_empty_pairs = to_items(&SET_EMPTY_HINTS);
        let pairs: &[(&str, &str)] = if self.field.is_some() {
            &FIELD_HINTS
        } else if self.querying {
            &QUERY_HINTS
        } else if self.tab == ListTab::Settings {
            &SETTINGS_HINTS
        } else if self.tab == ListTab::Set {
            if self.settings.set_count() > 0 || self.set_pinned.is_some() {
                &set_pairs
            } else {
                &set_empty_pairs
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
        // Another mark draws a scale this chart's marks do not.
        let who = if row.colour.as_ref().is_some_and(|facts| facts.undrawn_here) {
            "this chart"
        } else {
            "Brightfield"
        };
        return format!(
            "The file sets {}, which {who} cannot draw, so the chart draws {drawn}. {}",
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
