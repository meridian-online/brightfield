//! The front door: what the window draws while nothing is open. On the left,
//! straight on the frame, the ways in and the analyst's own Protocols; on the
//! right, on sheets, one real dataset drawn live over a row of chart tiles.
//! Its measures and words, a Protocol row's rename, and the records a test
//! reads the door back through.

use std::path::PathBuf;

use brightfield_workbench::{chrome, PaneKey, Recent, Request, RunState};
use meridian_design::{radius, semantic, spacing};
use meridian_egui::{NotificationId, Severity, Toast};

use crate::protocol::ui_font;

use super::protocol_folder::{Move, DOOR_RENAME_UNDER_A_RUN, MOVE_PROTOCOL_BANNER, OPEN_WRITING};
use super::{
    display_name, now_secs, plural, remembered_id, MeridianApp, ModelDoc, PlaceEdit, PlaceField,
};

// ---------------------------------------------------------------------------
// The front door's own measures.
// ---------------------------------------------------------------------------

/// The line under the Welcome heading: what opens here, and where it is read.
///
/// One plain line, and the only one the door says about files. The format
/// names are the ones a reader recognises; what this build opens is
/// [`crate::data_file::OPENABLE_EXTENSIONS`], and `--help` names each of them.
pub const DROP_LINE: &str = "Drop a CSV, Parquet, Excel, DuckDB, or SQLite file or folder to \
                             inspect tables and charts locally.";

/// What the door says at its foot.
pub const NOTHING_UPLOADED: &str = "Nothing is uploaded.";

/// The door's filled button: the picker for a file, a folder or a database.
pub const OPEN_A_FILE: &str = "Open a file";

/// The door's button for a new, empty Protocol.
const NEW_PROTOCOL_LABEL: &str = "New Protocol";

/// How much of the window's width the door's charts take; the rest is the
/// column of ways in beside them.
const CHARTS_SHARE: f32 = 0.58;

/// The widest the column of ways in is drawn, in points. A wider window gives
/// the rest to the charts.
const WAYS_IN_MAX_WIDTH: f32 = 640.0;

/// The widest a line of the ways in is set, in points.
const WAYS_IN_MEASURE: f32 = 520.0;

/// The window width under which the ways in take a narrower margin.
const ROOMY_WIDTH: f32 = 1200.0;

/// The size of the door's one large word, Welcome.
const WELCOME_SIZE: f32 = 34.0;

/// The mark's side on the front door, above the greeting.
const DOOR_MARK_SIDE: f32 = 54.0;

/// The widest a page the canvas draws with nothing on it sets its words, in points.
pub(super) const EMPTY_CANVAS_WIDTH: f32 = 1016.0;

/// The words over the analyst's own Protocols, once there are some.
pub const PROTOCOLS_SECTION: &str = "Pick up where you left off";

/// The words over the same place on a first run, when nothing is under them yet.
pub const PROTOCOLS_SECTION_EMPTY: &str = "Your Protocols";

/// The name of the document's navigator rail when it has no pane to name it.
pub(super) const NAVIGATOR_NAME: &str = "Protocol";

/// What stands in the place of the analyst's own Protocols on a first run: a
/// place that is empty on every first launch says what will fill it.
pub const PROTOCOLS_EMPTY_TITLE: &str = "Nothing here yet.";

/// The line under [`PROTOCOLS_EMPTY_TITLE`]: what puts something there.
pub const PROTOCOLS_EMPTY_BODY: &str =
    "What you open is listed here. A Protocol is what an analysis is saved as.";

/// One Protocols row's minimum height, in logical points. A name that wraps
/// makes its row taller, so no line of it is clipped.
const PROTOCOL_ROW_HEIGHT: f32 = spacing::ROW_PREVIEW;

/// The room a row's small spine has, in points, whatever it draws, so the
/// names beside it line up.
const SMALL_SPINE_WIDTH: f32 = 56.0;

/// The most marks a small spine draws. A Protocol of more steps than this
/// shows them in this many runs of neighbours, each marked by the step in it
/// that most needs attention.
const SMALL_SPINE_MARKS: usize = 6;

/// The radius of a small spine's mark, in points.
const SMALL_SPINE_RADIUS: f32 = 3.5;

/// The room between a tile's edge and what it holds, in points.
const TILE_INSET: f32 = spacing::SPACE_4;

/// A tile's picture, its width over its height: the shipped pictures' own.
const TILE_PICTURE_SHAPE: f32 = 1.6;

/// A readout as long as any a tile draws while its data arrives.
const LONGEST_READOUT: &str = "888.8 MB of 888.8 MB";

/// A tile's words, laid out for its width.
struct TileWords {
    /// The width they were laid out for.
    width: f32,
    title: std::sync::Arc<egui::Galley>,
    line: std::sync::Arc<egui::Galley>,
    /// What is said under the line, for a start read over the network.
    foot: Option<std::sync::Arc<egui::Galley>>,
    /// The height kept for the foot, whatever it says now.
    foot_room: f32,
}

impl TileWords {
    fn height(&self) -> f32 {
        let foot = if self.foot_room > 0.0 {
            spacing::SPACE_1 + self.foot_room
        } else {
            0.0
        };
        self.title.size().y + spacing::SPACE_1 + self.line.size().y + foot
    }
}

/// The least room a row's name is given before its words give way.
const ROW_NAME_FLOOR: f32 = 96.0;

/// One row the front door's Protocols section drew, with the text it drew.
///
/// Read back through [`MeridianApp::front_door_rows`]. Each string here is
/// taken off the galley the row laid out at that position — the text that
/// galley was built from, so at the one site that builds a row it is not one
/// field while the paint at that position is another. The type does not
/// enforce that; the single call site is what makes it true. A row built from the right record and painted from the
/// wrong field differs here, which is the defect this type can see and the
/// record cannot.
/// `what_open_start_records_is_what_the_opened_document_says` reads the name
/// back this way.
///
/// What it deliberately does not carry is how much of a galley the row's clip
/// rect let through: that is a matter of pixels, and the door's committed
/// baselines are what hold it.
#[derive(Clone, Debug, PartialEq)]
pub struct DoorRow {
    /// The start id a click on this row reopens: the same id the tile for the
    /// same subject raises, which is what makes the two routes one.
    pub id: String,
    /// The Protocol's name, as drawn.
    pub name: String,
    /// How it stands, as drawn at the row's right: *ran today*, *changed since
    /// it last ran*. See [`row_words`].
    pub state: String,
    /// The marks of its small spine, in the order they were drawn.
    pub spine: Vec<RunState>,
    /// Where the row was laid out, in window-space logical points — where a
    /// test aims the click.
    pub rect: egui::Rect,
    /// Whether the row is in the tree of the Protocols folder rather than in Recents.
    pub in_tree: bool,
}

/// The empty Protocols section: what will fill it, in two lines on the frame.
fn door_empty_protocols(ui: &mut egui::Ui, sem: &semantic::Semantic) {
    ui.label(
        egui::RichText::new(PROTOCOLS_EMPTY_TITLE)
            .font(ui_font())
            .color(chrome::colour(sem.text.primary)),
    );
    ui.add_space(spacing::SPACE_1);
    ui.label(
        egui::RichText::new(PROTOCOLS_EMPTY_BODY)
            .font(ui_font())
            .color(chrome::colour(sem.text.secondary)),
    );
}

/// The characters a galley actually placed, in order.
///
/// [`egui::Galley::text`] answers with the job's source string, which survives
/// truncation intact — so a field clipped to its room reads back at its full
/// length through it. The glyphs are what reached the screen.
fn drawn_glyphs(galley: &egui::Galley) -> String {
    galley
        .rows
        .iter()
        .flat_map(|row| row.glyphs.iter().map(|glyph| glyph.chr))
        .collect()
}

/// `size` points of the titles' weight, or of the body family on a context the
/// design system's fonts were not installed on.
fn title_font(ui: &egui::Ui, size: f32) -> egui::FontId {
    let semibold = egui::FontFamily::Name("Inter-SemiBold".into());
    let family = if ui.fonts(|f| f.families().contains(&semibold)) {
        semibold
    } else {
        egui::FontFamily::Proportional
    };
    egui::FontId::new(size, family)
}

/// What a Protocols row says of itself at its right.
///
/// A Protocol whose record says when it ran says that, and one opened from a
/// shipped start, which keeps no record of its own, says when it was opened.
/// What needs doing comes before when: a changed or a failed Protocol says so
/// and not how long ago.
#[must_use]
pub fn row_words(run: RunState, ran_at: Option<u64>, opened_at: Option<u64>, now: u64) -> String {
    match run {
        RunState::Fresh => match (ran_at, opened_at) {
            (Some(ran), _) => format!("ran {}", relative_time(now, ran)),
            (None, Some(opened)) => format!("opened {}", relative_time(now, opened)),
            (None, None) => "ran".to_string(),
        },
        RunState::StaleOwnEdit | RunState::StaleUpstream => "changed since it last ran".to_string(),
        RunState::Failed => "its last run failed".to_string(),
        RunState::Previewed => "previewed, not run".to_string(),
        RunState::NeverRun => "not run yet".to_string(),
    }
}

/// How much a step's state asks for attention, least first: which of several
/// neighbouring steps one mark of a small spine stands for.
const fn urgency(run: RunState) -> u8 {
    match run {
        RunState::Fresh => 0,
        RunState::Previewed | RunState::NeverRun => 1,
        RunState::StaleOwnEdit | RunState::StaleUpstream => 2,
        RunState::Failed => 3,
    }
}

/// The marks a small spine draws for `steps`: one each up to
/// [`SMALL_SPINE_MARKS`], and past that the steps shared out among that many. A Protocol whose steps
/// cannot be read, or that has none, has one mark for the whole of it, `run`.
fn small_spine(steps: &[RunState], run: RunState) -> Vec<RunState> {
    if steps.is_empty() {
        return vec![run];
    }
    let marks = steps.len().min(SMALL_SPINE_MARKS);
    (0..marks)
        .filter_map(|i| {
            let from = i * steps.len() / marks;
            let to = (i + 1) * steps.len() / marks;
            steps[from..to].iter().copied().max_by_key(|s| urgency(*s))
        })
        .collect()
}

/// How far in a tree row at `depth` starts in a column `width` points wide: its
/// folder's indent, short of the point where its name and its words would no
/// longer have [`ROW_NAME_FLOOR`] each and would be drawn over one another.
fn row_indent(depth: usize, width: f32) -> f32 {
    let needed = SMALL_SPINE_WIDTH + 2.0 * (ROW_NAME_FLOOR + spacing::SPACE_5);
    tree_indent(depth).min((width - needed).max(0.0))
}

/// Paint a row's small spine: its marks on one line from `left`, a ring for a
/// step not run and a disc for one that has.
fn paint_small_spine(
    painter: &egui::Painter,
    left: egui::Pos2,
    marks: &[RunState],
    mode: crate::design::Mode,
) {
    let sem = semantic(mode.is_dark());
    let gap = if marks.len() > 1 {
        ((SMALL_SPINE_WIDTH - 2.0 * SMALL_SPINE_RADIUS) / (marks.len() - 1) as f32)
            .min(spacing::SPACE_6)
    } else {
        0.0
    };
    let centre = |i: usize| left + egui::vec2(SMALL_SPINE_RADIUS + i as f32 * gap, 0.0);
    let line = egui::Stroke::new(1.0, chrome::colour(sem.text.muted));
    for i in 1..marks.len() {
        painter.line_segment(
            [
                centre(i - 1) + egui::vec2(SMALL_SPINE_RADIUS, 0.0),
                centre(i) - egui::vec2(SMALL_SPINE_RADIUS, 0.0),
            ],
            line,
        );
    }
    for (i, mark) in marks.iter().enumerate() {
        let ink = chrome::tone_colour(mark.tone(), mode);
        match mark {
            RunState::NeverRun | RunState::Previewed => {
                painter.circle_stroke(
                    centre(i),
                    SMALL_SPINE_RADIUS - 0.75,
                    egui::Stroke::new(1.5, chrome::colour(sem.text.muted)),
                );
            }
            _ => {
                painter.circle_filled(centre(i), SMALL_SPINE_RADIUS, ink);
            }
        }
    }
}

/// How long ago `then` was, from `now`, in the words a Protocols row draws:
/// *just now*, *17m ago*, *5h ago*, *yesterday*, *4 days ago*, *3 weeks ago*,
/// *2 months ago*.
///
/// **`now` is a parameter, not a call.** A relative time computed from the
/// process clock inside the draw path cannot be pinned by a committed
/// baseline, and a golden that photographs a moving string is a gate that
/// flaps. The door reads [`now_secs`] once per frame and hands it down; a
/// test hands down whatever it likes.
///
/// A `then` in the future — a clock that went backwards between two launches,
/// which is ordinary on a machine that has just synchronised — saturates to
/// *just now* rather than underflowing.
///
/// The buckets are exclusive upper bounds in seconds: 60, 3,600, 86,400, then
/// two days, seven days, thirty days. `the_relative_time_says_what_it_means`
/// walks every boundary either side.
fn relative_time(now: u64, then: u64) -> String {
    const MINUTE: u64 = 60;
    const HOUR: u64 = 60 * MINUTE;
    const DAY: u64 = 24 * HOUR;
    const WEEK: u64 = 7 * DAY;
    const MONTH: u64 = 30 * DAY;
    let ago = now.saturating_sub(then);
    match ago {
        _ if ago < MINUTE => "just now".to_string(),
        _ if ago < HOUR => format!("{}m ago", ago / MINUTE),
        _ if ago < DAY => format!("{}h ago", ago / HOUR),
        _ if ago < 2 * DAY => "yesterday".to_string(),
        _ if ago < WEEK => format!("{} days ago", ago / DAY),
        _ if ago < MONTH => format!("{} ago", plural((ago / WEEK) as usize, "week", "weeks")),
        _ => format!("{} ago", plural((ago / MONTH) as usize, "month", "months")),
    }
}

/// The front door's row for the own-files Protocol in `dir`, under `id`: named for its folder,
/// and opened when its model file last changed. Its run state is read from its run records when
/// the door draws it.
fn own_protocol_recent(dir: &std::path::Path, id: String) -> Recent {
    let opened_at = std::fs::metadata(dir.join(crate::discovery::MODEL_FILE))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    Recent {
        id,
        name: dir
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        run: RunState::NeverRun,
        grid_sort: Default::default(),
        opened_at,
    }
}

/// The words over the door's tree of the Protocols folder, drawn when recent Protocols are drawn
/// above it.
pub const TREE_HEADING: &str = "In the Protocols folder";

/// One line of the door's tree, flattened for drawing: a group's name, or a Protocol, each with
/// how many groups deep it is.
#[derive(Clone, Debug)]
enum TreeLine {
    Group { depth: usize, name: String },
    Protocol { depth: usize, dir: PathBuf },
}

/// Flatten `nodes`, the tree under `parent`, into `out` depth first, leaving out what is no
/// longer on disk: a group whose folder has gone, with all it held, and a Protocol whose folder or
/// manifest has gone. A stat per line, so a folder deleted or moved in the Finder loses its row on
/// the next frame without the tree being read again.
fn tree_lines(
    nodes: &[crate::door_tree::Node],
    parent: &std::path::Path,
    depth: usize,
    out: &mut Vec<TreeLine>,
) {
    for node in nodes {
        match node {
            crate::door_tree::Node::Group { name, children } => {
                let path = parent.join(name);
                if !path.is_dir() {
                    continue;
                }
                out.push(TreeLine::Group {
                    depth,
                    name: name.clone(),
                });
                tree_lines(children, &path, depth + 1, out);
            }
            crate::door_tree::Node::Protocol { dir, .. } => {
                if dir.join(arc::spec::MANIFEST_FILENAME).is_file() {
                    out.push(TreeLine::Protocol {
                        depth,
                        dir: dir.clone(),
                    });
                }
            }
        }
    }
}

/// How far a line of the tree `depth` groups deep is set in from the column's edge.
fn tree_indent(depth: usize) -> f32 {
    depth as f32 * spacing::SPACE_6
}

/// `at` in seconds since the epoch.
fn seconds(at: Option<std::time::SystemTime>) -> Option<u64> {
    at.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
}

/// The Protocol folder a door row's id names, when it names a Protocol's `arcform.yaml` on disk:
/// the folder whose run records the row's run state is read from. A shipped start's id names none.
pub(super) fn protocol_dir_of(id: &str) -> Option<PathBuf> {
    if crate::starts::find(id).is_some() {
        return None;
    }
    let path = std::path::Path::new(id);
    (path
        .file_name()
        .is_some_and(|n| n == arc::spec::MANIFEST_FILENAME)
        && path.is_file())
    .then(|| path.parent().map(std::path::Path::to_path_buf))
    .flatten()
}

/// The words over the tree of the Protocols folder: quieter than the section's own heading, which
/// they sit under.
fn door_part_heading(ui: &mut egui::Ui, name: &str, sem: &semantic::Semantic) {
    ui.label(
        egui::RichText::new(name)
            .text_style(egui::TextStyle::Small)
            .color(chrome::colour(sem.text.muted)),
    );
    ui.add_space(spacing::SPACE_2);
}

/// One group of the door's tree: a folder's glyph and its name, set in by its depth. Not
/// clickable: organising Protocols is the Finder's, and the door shows what it holds.
fn door_group_row(
    ui: &mut egui::Ui,
    width: f32,
    depth: usize,
    name: &str,
    sem: &semantic::Semantic,
) {
    let ink = chrome::colour(sem.text.secondary);
    let left_offset = spacing::SPACE_4 + tree_indent(depth);
    let glyph = spacing::SPACE_6;
    let text = ui.painter().layout(
        name.to_string(),
        ui_font(),
        ink,
        (width - left_offset - glyph - spacing::ICON_LABEL_GAP).max(spacing::SPACE_9),
    );
    let row_height = PROTOCOL_ROW_HEIGHT.max(text.size().y + 2.0 * spacing::SPACE_2);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, row_height), egui::Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter().with_clip_rect(rect);
    let left = rect.min.x + left_offset;
    let mid = rect.center().y;
    if let Some(folder) = meridian_egui::Icon::by_name("folder") {
        folder.paint(
            &painter,
            egui::Rect::from_min_size(
                egui::pos2(left, mid - glyph / 2.0),
                egui::vec2(glyph, glyph),
            ),
            ink,
        );
    }
    painter.galley(
        egui::pos2(
            left + glyph + spacing::ICON_LABEL_GAP,
            mid - text.size().y / 2.0,
        ),
        text,
        ink,
    );
}

/// The Protocol folder a front-door row's id names, when it names one the window would rename: an
/// own-files Protocol on disk, of one source or of a model, as the title band's name field
/// renames. A row is remembered by the Protocol's `arcform.yaml`, or by its folder.
pub(super) fn door_row_dir(id: &str) -> Option<PathBuf> {
    let path = std::path::Path::new(id);
    let dir = if path
        .file_name()
        .is_some_and(|n| n == arc::spec::MANIFEST_FILENAME)
    {
        path.parent()?
    } else {
        path
    };
    (crate::own_files::own_protocol_dir(dir).is_some()
        || crate::own_files::one_source_protocol_dir(dir).is_some()
        || crate::own_files::empty_protocol_dir(dir).is_some())
    .then(|| dir.to_path_buf())
}

/// Whether a recorded recent is something this build can reopen — the filter
/// that keeps the front door from drawing a row whose click does nothing.
///
/// Two ways it can be: a shipped starting point this binary still carries, or a
/// saved Protocol still on disk. A start id this build no longer ships and a
/// file that has been deleted or moved both fail it, and a shorter list is a
/// better answer than a dead row.
pub(super) fn reopenable(id: &str) -> bool {
    crate::starts::find(id).is_some() || std::path::Path::new(id).is_file()
}

/// The column the door's sections are drawn in.
#[derive(Clone, Copy)]
struct DoorColumn<'a> {
    /// The column's width, in logical points.
    width: f32,
    /// The colours of the window's theme.
    sem: &'a semantic::Semantic,
    /// The time the frame reads, in seconds since the epoch.
    now: u64,
}

/// One Protocols row to draw: what it reopens, and how it stands.
struct RowToDraw {
    recent: Recent,
    /// What its row says of itself.
    words: String,
    /// The state of each of its steps, in run order.
    steps: Vec<RunState>,
}

/// Which Start controls were clicked on the current front-door frame.
#[derive(Default)]
struct DoorStartClicks {
    open_file: bool,
    new_protocol: bool,
    open_help: bool,
}

impl MeridianApp {
    /// Whether the next frame this window draws is the front door: nothing
    /// open in either document, so the window's answer is an invitation rather
    /// than a set of empty instruments.
    ///
    /// Not a mode and not a setting — a fact about the documents, recomputed
    /// every frame, which is why the door needs no dismissal: it is
    /// outcompeted by content the moment either document has any.
    #[must_use]
    pub fn front_door_is_live(&self) -> bool {
        self.charts.doc.is_empty()
            && !self.protocol.doc.model.has_assets()
            && self.tiles.is_none()
            && !self.model.as_deref().is_some_and(ModelDoc::shown)
            && self.empty_protocol.is_none()
            // A restricted Protocol is open even with no steps or panels to draw: its band says
            // what it is and offers Trust.
            && self.restricted.is_none()
    }

    /// The rect the front door drew the gallery card for the start `id` at,
    /// in the last frame this window drew.
    ///
    /// `None` when the door did not draw — which is the morph's other half,
    /// so a test that asserts the door is *gone* asks this too. Recorded for
    /// the reason [`MeridianApp::affordance_rect`] records pane buttons: the
    /// test that proves a card opens something has to click it where it was
    /// actually laid out.
    #[must_use]
    pub fn front_door_card_rect(&self, id: &str) -> Option<egui::Rect> {
        self.door_cards
            .iter()
            .find(|(card, _)| *card == id)
            .map(|(_, r)| *r)
    }

    /// What the front door drew at the foot of the tile for the start `id`,
    /// in the last frame this window drew.
    ///
    /// A start that opens over the network has a foot
    /// (`a_tile_that_opens_over_the_network_says_so`): [`REMOTE_MARK`] at rest, and the fetch readout while it opens. They are the glyphs the
    /// painter was handed, so a readout that was computed and not drawn is not
    /// reported here as though it had been.
    ///
    /// [`REMOTE_MARK`]: crate::starts::REMOTE_MARK
    #[must_use]
    pub fn front_door_card_foot(&self, id: &str) -> Option<&str> {
        self.door_card_feet
            .iter()
            .find(|(card, _)| *card == id)
            .map(|(_, text)| text.as_str())
    }

    /// The headings the last frame's front door drew over the analyst's own
    /// Protocols, and where each landed.
    ///
    /// Empty on a frame the door did not draw — the same answer
    /// [`MeridianApp::front_door_card_rect`] gives, and for the same reason:
    /// a test asserting the door is gone asks this too.
    #[must_use]
    pub fn front_door_sections(&self) -> &[(&'static str, egui::Rect)] {
        &self.door_sections
    }

    /// The rows the last frame's front door drew in its Protocols section,
    /// most recent first.
    ///
    /// The strings are the galleys' own, not the [`Recent`] fields the row
    /// was built from: a row painted from the wrong field, or labelled by
    /// recomputing a run state the door has no business computing, differs
    /// here.
    #[must_use]
    pub fn front_door_rows(&self) -> &[DoorRow] {
        &self.door_rows
    }

    /// The rect of the front door's keyboard-help control, when the last
    /// frame drew the door.
    #[must_use]
    pub fn front_door_help_rect(&self) -> Option<egui::Rect> {
        self.door_help
    }

    /// The rect of the front door's open-a-data-file control, when the last
    /// frame drew the door.
    ///
    /// `None` on a frame the door did not draw, exactly as
    /// [`MeridianApp::front_door_card_rect`] answers — the door's controls are
    /// its own, not the window's.
    #[must_use]
    pub fn front_door_open_file_rect(&self) -> Option<egui::Rect> {
        self.door_open_file
    }

    /// Where the front door drew New Protocol on the last frame, when it drew the door.
    #[must_use]
    pub fn front_door_new_protocol_rect(&self) -> Option<egui::Rect> {
        self.door_new_protocol
    }

    /// The front-door row whose name is open for typing, by its id — a test hook.
    #[must_use]
    pub fn door_rename_row(&self) -> Option<&str> {
        self.door_rename_id.as_deref()
    }

    /// Button rectangles `(Send usage, Don't send)` of the front-door telemetry
    /// card on the most recent frame, or `None` when the card was not drawn.
    pub fn door_telemetry_rects(&self) -> Option<(egui::Rect, egui::Rect)> {
        self.door_telemetry_rects
    }

    /// Open the name field on the front-door row `id`, of the tree or of Recents, when it names a
    /// Protocol on disk.
    pub(super) fn open_door_rename(&mut self, id: &str, in_tree: bool) {
        let Some(dir) = door_row_dir(id) else {
            return;
        };
        self.door_rename = Some(PlaceEdit {
            field: PlaceField::Name,
            text: display_name(&dir),
            focus: true,
        });
        self.door_rename_id = Some(id.to_string());
        self.door_rename_in_tree = in_tree;
    }

    /// Rename the Protocol the front-door row `id` names to `name`, and point its row at the new
    /// folder. A refused name says why in a banner.
    ///
    /// The row's Protocol is not renamed under a run, which writes into its folder. The door holds
    /// no Protocol behind it, so the rename opens nothing
    /// (`a_door_row_of_the_protocol_left_for_home_renames_it_and_stays_on_the_door`).
    pub(super) fn rename_door_row(&mut self, ctx: &egui::Context, id: &str, name: &str) {
        let Some(dir) = door_row_dir(id) else {
            return;
        };
        let to = Move::Rename(name.to_string());
        if self.run_outstanding() || self.open_writing() {
            let why = if self.run_outstanding() {
                DOOR_RENAME_UNDER_A_RUN
            } else {
                OPEN_WRITING
            };
            self.say_not_moved(&to, why.to_string());
            ctx.request_repaint();
            return;
        }
        let canonical = dir.canonicalize().ok();
        match crate::rename::rename_with(&dir, name, &crate::rename::FolderOps::system()) {
            Ok(moved) => {
                self.layout.live_mut().repoint(&dir, &moved.to);
                let mut from_dirs: Vec<&std::path::Path> = vec![dir.as_path()];
                if let Some(canonical) = canonical.as_deref().filter(|c| *c != dir.as_path()) {
                    self.layout.live_mut().repoint(canonical, &moved.to);
                    from_dirs.push(canonical);
                }
                self.repoint_protocol_secret_bindings(&from_dirs, &moved.to);
                // The tree names the folder by its old name until it is read again.
                self.forget_door_listing();
                self.notifications
                    .dismiss(NotificationId::new(MOVE_PROTOCOL_BANNER));
                self.say_not_followed(&to, &moved.warnings);
            }
            Err(why) => self.say_not_moved(&Move::Rename(name.to_string()), why),
        }
        ctx.request_repaint();
    }

    /// Forget the door's tree and the run states its rows read, so the next door frame reads
    /// them from disk again.
    pub(super) fn forget_door_listing(&mut self) {
        self.door_tree = None;
        self.door_runs.clear();
    }

    /// What the door reads of the Protocol in `dir`: read the first time a row asks after the door
    /// was shown, and kept while it stays shown.
    fn door_reading(&mut self, dir: &std::path::Path) -> crate::door_tree::Reading {
        self.door_runs
            .entry(dir.to_path_buf())
            .or_insert_with(|| crate::door_tree::door_state(dir))
            .clone()
    }

    /// The row the door draws for `recent`.
    ///
    /// A row naming a Protocol on disk says what its newest run record says now, rather than what
    /// was remembered when it was last opened or saved: a run that landed since, with no save
    /// after it, is what the row is for. Staleness the window recorded is kept while no whole run
    /// has been recorded since it was remembered: an edit saved after the run is still not run,
    /// though the run's record says fresh.
    fn recent_row(&mut self, mut recent: Recent, now: u64) -> RowToDraw {
        let Some(dir) = protocol_dir_of(&recent.id) else {
            let steps = crate::starts::find(&recent.id)
                .and_then(|start| start.protocol.as_ref())
                .and_then(crate::starts::ShippedProtocol::manifest)
                .map(|manifest| crate::door_tree::steps_as(manifest, recent.run))
                .unwrap_or_default();
            return RowToDraw {
                words: row_words(recent.run, None, Some(recent.opened_at), now),
                recent,
                steps,
            };
        };
        let mut read = self.door_reading(&dir);
        let ran_at = seconds(read.ran_at);
        if recent.run.is_stale() && ran_at.is_none_or(|ran| recent.opened_at >= ran) {
            if read.steps.iter().all(|s| *s == RunState::Fresh) {
                if let Some(last) = read.steps.last_mut() {
                    *last = recent.run;
                }
            }
        } else {
            recent.run = read.run;
        }
        RowToDraw {
            words: row_words(recent.run, ran_at, Some(recent.opened_at), now),
            recent,
            steps: read.steps,
        }
    }

    /// The front door's live map, for a test and for a capture that waits on it.
    #[must_use]
    pub fn front_door_map(&self) -> &crate::door_map::DoorMap {
        &self.door_map
    }

    /// Whether the front door is drawn and its map is still being composed. A
    /// map under way when the door is left is not waited for, since nothing
    /// draws it.
    #[must_use]
    pub fn front_door_map_awaited(&self) -> bool {
        self.front_door_is_live() && self.door_map.is_pending()
    }

    // -----------------------------------------------------------------------
    // The front door
    // -----------------------------------------------------------------------

    /// Draw the front door over the whole of `ui`: what the window shows when
    /// nothing is open anywhere, in place of a dock of empty instruments.
    ///
    /// Two halves. The left one stands straight on the frame and holds the
    /// ways in and the analyst's own Protocols. The right one is sheets: the
    /// earthquakes of a year drawn live, the first thing seen, over a row of
    /// chart tiles, one for each other start the door offers.
    ///
    /// There is no dismissal because there is nothing to dismiss: content
    /// replaces the door, and the door comes back only when the window is
    /// emptied.
    ///
    /// Everything a click does here goes out through `requests` as the same
    /// [`Request::Open`] an empty pane's button raises, into the same
    /// [`MeridianApp::open_start`]. The door owns no route of its own, so a
    /// Protocols row and the tile for the same subject leave the window in the
    /// same state.
    pub(super) fn front_door_ui(&mut self, ui: &mut egui::Ui, requests: &mut Vec<Request>) {
        // Cold launch stays modal-free in both editions: the managed edition defers asking where
        // the Protocols folder is until first Save or New Protocol, staging opened raw data files
        // inside the app container until then. A folder chosen on an earlier launch that is now
        // out of reach is reported with a non-modal banner so the explorer knows why it is
        // unavailable.
        if !self.protocols_folder_asked {
            self.protocols_folder_asked = true;
            if crate::protocols_dir::granted_root().is_none() {
                if let Some(dir) = crate::protocols_dir::out_of_reach() {
                    self.raise_protocols_out_of_reach(&dir, None);
                    ui.ctx().request_repaint();
                }
            }
        }
        self.door_cards.clear();
        self.door_card_feet.clear();
        self.door_sections.clear();
        self.door_rows.clear();
        self.door_open_protocol = None;
        self.door_hovered = None;
        self.door_help = None;
        self.door_open_file = None;
        self.door_new_protocol = None;
        self.door_telemetry_rects = None;
        self.affordances.clear();
        self.ensure_door_thumbs(ui.ctx());

        let whole = ui.max_rect();
        let charts = (whole.width() * CHARTS_SHARE).max(whole.width() - WAYS_IN_MAX_WIDTH);
        let split = (whole.max.x - charts).round();
        let ways_in = whole.with_max_x(split);
        ui.scope_builder(egui::UiBuilder::new().max_rect(ways_in), |ui| {
            self.door_ways_in(ui, whole.width() >= ROOMY_WIDTH, requests);
        });
        let margin = chrome::sheet_margin(chrome::WindowSides::RIGHT.at_the_foot());
        self.door_charts(ui, whole.with_min_x(split) - margin, requests);
    }

    /// The rows the door draws: the recents this build can reopen, the
    /// Protocols made from the analyst's own files after them, and the lines
    /// of the Protocols folder's tree.
    fn door_listing(&mut self, now: u64) -> (Vec<RowToDraw>, Vec<TreeLine>) {
        // A recent naming a start this binary no longer ships would draw a row whose click does
        // nothing, which is worse than a shorter list.
        let mut recents: Vec<Recent> = self
            .layout
            .live()
            .recents
            .iter()
            .filter(|r| reopenable(&r.id))
            .cloned()
            .collect();
        for dir in crate::own_files::listed() {
            let id = remembered_id(&dir.join(arc::spec::MANIFEST_FILENAME).to_string_lossy());
            if recents.iter().any(|r| r.id == id) {
                continue;
            }
            recents.push(own_protocol_recent(&dir, id));
        }
        let rows = recents
            .into_iter()
            .map(|recent| self.recent_row(recent, now))
            .collect();
        // The tree is read on the first door frame after the door was hidden. A Protocol whose
        // folder has gone since, deleted or moved in the Finder, loses its row on this frame
        // without the whole tree being read again.
        let root = crate::protocols_dir::root_now();
        let tree = self
            .door_tree
            .get_or_insert_with(|| crate::door_tree::read(&root))
            .clone();
        let mut lines = Vec::new();
        tree_lines(&tree, &root, 0, &mut lines);
        (rows, lines)
    }

    /// The door's left half: the greeting, the buttons, the usage card while
    /// it is unanswered, and the analyst's own Protocols, scrolling together
    /// over the line at the door's foot.
    fn door_ways_in(&mut self, ui: &mut egui::Ui, roomy: bool, requests: &mut Vec<Request>) {
        let sem = semantic(self.mode.is_dark());
        let now = now_secs();
        let (rows, tree) = self.door_listing(now);
        let area = ui.max_rect();
        let side = if roomy {
            spacing::SPACE_9 + spacing::SPACE_5
        } else {
            spacing::SPACE_7
        };

        let foot = area.with_min_y(area.max.y - spacing::BAND_HEIGHT);
        ui.painter().with_clip_rect(foot).text(
            egui::pos2(foot.min.x + spacing::SPACE_5, foot.center().y),
            egui::Align2::LEFT_CENTER,
            NOTHING_UPLOADED,
            ui_font(),
            chrome::colour(sem.text.secondary),
        );

        let mut clicks = DoorStartClicks::default();
        let list = area.with_max_y(foot.min.y);
        ui.scope_builder(egui::UiBuilder::new().max_rect(list), |ui| {
            egui::ScrollArea::vertical()
                .id_salt("bf-front-door")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let width = (ui.available_width() - 2.0 * side).min(WAYS_IN_MEASURE);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.add_space(side);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(spacing::CONTROL_GAP, 0.0);
                            ui.set_width(width);
                            ui.add_space(
                                (area.height() * 0.08)
                                    .clamp(spacing::SPACE_6, spacing::SPACE_9 + spacing::SPACE_7),
                            );
                            clicks = self.door_greeting(ui, sem);
                            let asking_folder = clicks.new_protocol
                                && crate::protocols_dir::granted_root().is_none()
                                && self.can_ask_protocols_folder();
                            if self.telemetry.shows_front_door_card()
                                && !self.onboarding_prompt_blocks_telemetry_card()
                                && !asking_folder
                            {
                                ui.add_space(spacing::PANE_GAP);
                                self.draw_door_telemetry_card(ui, width);
                            }
                            ui.add_space(spacing::SPACE_8);
                            let column = DoorColumn { width, sem, now };
                            self.protocols_section(ui, column, &rows, &tree, requests);
                            ui.add_space(spacing::SECTION_GAP);
                        });
                    });
                });
        });

        if clicks.open_help {
            self.open_help(ui.ctx());
        }
        if clicks.new_protocol {
            self.ask_new_protocol();
        }
        // Latched, not acted on: the dialog blocks on the operating system and
        // the `Ui` borrow is still live here. `draw` takes it after the frame. Set, never
        // cleared, here: Cmd+O may have asked earlier in the same frame.
        if clicks.open_file {
            self.pick_requested = true;
        }
    }

    /// The mark, the greeting and its one line, and the three buttons.
    ///
    /// Open a file is the window's one filled button here, with its key beside
    /// it. The other two are quiet and name their keys on a hover, as any
    /// control at rest does.
    fn door_greeting(&mut self, ui: &mut egui::Ui, sem: &semantic::Semantic) -> DoorStartClicks {
        let mut clicks = DoorStartClicks::default();
        let (mark_rect, _) = ui.allocate_exact_size(
            egui::vec2(DOOR_MARK_SIDE, DOOR_MARK_SIDE),
            egui::Sense::hover(),
        );
        crate::brand::paint(
            ui.painter(),
            self.mark.as_ref(),
            mark_rect,
            chrome::colour(sem.text.primary),
        );
        ui.add_space(spacing::SPACE_6);
        ui.label(
            egui::RichText::new("Welcome")
                .font(title_font(ui, WELCOME_SIZE))
                .color(chrome::colour(sem.text.primary)),
        );
        ui.add_space(spacing::SPACE_3);
        ui.label(
            egui::RichText::new(DROP_LINE)
                .font(egui::FontId::proportional(
                    meridian_design::typography::CARD_TITLE_SIZE,
                ))
                .color(chrome::colour(sem.text.secondary)),
        );
        ui.add_space(spacing::SPACE_6);

        let key = crate::inspector::command_key;
        let (open_key, new_key) = (key("open"), key("new-protocol"));
        let help_key = self.overlay_keys.help;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(spacing::CONTROL_GAP, spacing::CONTROL_GAP);
            let mut open = meridian_egui::Button::new(OPEN_A_FILE);
            if self.filled_button() == super::Filled::OpenFile {
                open = open.weight(meridian_egui::Weight::Primary);
            }
            if let Some(key) = open_key.as_deref() {
                open = open.keystroke(key);
            }
            let open = meridian_egui::button(ui, open);
            self.door_open_file = Some(open.response.rect);
            clicks.open_file = open.clicked;

            let quiet = |ui: &mut egui::Ui, name: &str, key: Option<&str>| {
                let drawn = meridian_egui::button(
                    ui,
                    meridian_egui::Button::new(name)
                        .weight(meridian_egui::Weight::Quiet)
                        .on_frame(),
                );
                if let Some(key) = key {
                    drawn
                        .response
                        .clone()
                        .on_hover_text(format!("{name}  {key}"));
                }
                (drawn.response.rect, drawn.clicked)
            };
            // New Protocol asks where, then makes an empty Protocol there: a
            // deliberate make, unlike an open, which makes its Protocol in the
            // Protocols folder and asks nothing.
            let (rect, clicked) = quiet(ui, NEW_PROTOCOL_LABEL, new_key.as_deref());
            self.door_new_protocol = Some(rect);
            clicks.new_protocol = clicked;
            // The button says the name of the sheet it opens.
            let (rect, clicked) = quiet(ui, super::KEYS_SHEET_TITLE, help_key);
            self.door_help = Some(rect);
            clicks.open_help = clicked;
        });
        clicks
    }

    /// Draw the non-blocking usage telemetry opt-in card and apply its action.
    fn draw_door_telemetry_card(&mut self, ui: &mut egui::Ui, width: f32) {
        let card = crate::telemetry::ui::front_door_card(ui, width);
        self.door_telemetry_rects = Some((card.send_rect, card.dont_send_rect));
        match card.action {
            Some(crate::telemetry::ui::TelemetryCardAction::SendUsage) => {
                if let Err(why) = self.telemetry.opt_in() {
                    self.toasts.push(Toast::new(
                        Severity::Warning,
                        format!("Could not save usage setting: {why}"),
                    ));
                }
                ui.ctx().request_repaint();
            }
            Some(crate::telemetry::ui::TelemetryCardAction::DontSend) => {
                if let Err(why) = self.telemetry.decline() {
                    self.toasts.push(Toast::new(
                        Severity::Warning,
                        format!("Could not save usage setting: {why}"),
                    ));
                }
                ui.ctx().request_repaint();
            }
            Some(crate::telemetry::ui::TelemetryCardAction::SeeWhatsSent) => {
                ui.ctx()
                    .open_url(egui::OpenUrl::new_tab(crate::telemetry::TELEMETRY_DOCS_URL));
            }
            None => {}
        }
    }

    /// The analyst's own Protocols: the recent ones, most recent first, and
    /// then the tree of the Protocols folder, its groups nested. On a first
    /// run, what will be listed.
    ///
    /// The empty arm is the state this place is in on every first launch of
    /// every install, so it is drawn as deliberately as the populated one.
    fn protocols_section(
        &mut self,
        ui: &mut egui::Ui,
        column: DoorColumn<'_>,
        rows: &[RowToDraw],
        tree: &[TreeLine],
        requests: &mut Vec<Request>,
    ) {
        let sem = column.sem;
        let empty = rows.is_empty() && tree.is_empty();
        let name = if empty {
            PROTOCOLS_SECTION_EMPTY
        } else {
            PROTOCOLS_SECTION
        };
        let heading = ui.label(
            egui::RichText::new(name)
                .font(title_font(ui, meridian_design::typography::CARD_TITLE_SIZE))
                .color(chrome::colour(sem.text.primary)),
        );
        self.door_sections.push((name, heading.rect));
        ui.add_space(spacing::SPACE_4);
        if empty {
            door_empty_protocols(ui, sem);
            return;
        }
        for row in rows {
            self.door_row(ui, column, row, None, requests);
        }
        if !rows.is_empty() && !tree.is_empty() {
            ui.add_space(spacing::SPACE_5);
            door_part_heading(ui, TREE_HEADING, sem);
        }
        for line in tree {
            match line {
                TreeLine::Group { depth, name } => {
                    door_group_row(ui, column.width, *depth, name, sem);
                }
                TreeLine::Protocol { depth, dir } => {
                    let read = self.door_reading(dir);
                    let id =
                        remembered_id(&dir.join(arc::spec::MANIFEST_FILENAME).to_string_lossy());
                    let row = RowToDraw {
                        words: row_words(read.run, seconds(read.ran_at), None, column.now),
                        steps: read.steps,
                        recent: Recent {
                            id,
                            name: display_name(dir),
                            run: read.run,
                            grid_sort: Default::default(),
                            opened_at: 0,
                        },
                    };
                    self.door_row(ui, column, &row, Some(*depth), requests);
                }
            }
        }
    }

    /// One Protocols row: its small spine, its name and how it stands, the
    /// whole row clickable, raising the same [`Request::Open`] the tile for
    /// the same subject raises.
    ///
    /// `depth` is `None` for a recent row, and for a row of the tree how many
    /// groups deep its Protocol is: the row is indented that far.
    fn door_row(
        &mut self,
        ui: &mut egui::Ui,
        column: DoorColumn<'_>,
        row: &RowToDraw,
        depth: Option<usize>,
        requests: &mut Vec<Request>,
    ) {
        let DoorColumn { width, sem, .. } = column;
        let recent = &row.recent;
        let in_tree = depth.is_some();
        let indent = depth.map_or(0.0, |depth| row_indent(depth, width));
        let name_left = indent + SMALL_SPINE_WIDTH + spacing::SPACE_5;
        // Laid out ahead of the row's rect and of the visibility test: a name that wraps makes its
        // row taller, and a row scrolled out of sight still answers
        // [`MeridianApp::front_door_rows`] with the text it would put on screen.
        //
        // The words come first, on one line, and the name takes all the room they leave. In a
        // column too narrow for both, the words are the ones cut.
        let ink = chrome::colour(sem.text.primary);
        let quiet = chrome::colour(sem.text.secondary);
        let mut job = egui::text::LayoutJob::single_section(
            row.words.clone(),
            egui::TextFormat::simple(ui_font(), quiet),
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(
            (width - name_left - ROW_NAME_FLOOR - spacing::SPACE_5).max(ROW_NAME_FLOOR),
        );
        let words = ui.painter().layout_job(job);
        let name_width =
            (width - name_left - words.size().x - spacing::SPACE_5).max(ROW_NAME_FLOOR);
        let name = ui.painter().layout(
            recent.name.clone(),
            egui::FontId::proportional(meridian_design::typography::CARD_TITLE_SIZE),
            ink,
            name_width,
        );
        let row_height = PROTOCOL_ROW_HEIGHT.max(name.size().y + 2.0 * spacing::SPACE_2);
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, row_height), egui::Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                true,
                format!("{}, {}", recent.name, row.words),
            )
        });
        let spine = small_spine(&row.steps, row.recent.run);
        // Off the galleys' glyphs, not off `row`: what a test reads back is what the painter was
        // handed, and words cut short read back cut short.
        self.door_rows.push(DoorRow {
            id: recent.id.clone(),
            name: drawn_glyphs(&name),
            state: drawn_glyphs(&words),
            spine: spine.clone(),
            rect,
            in_tree,
        });
        if response.hovered() {
            self.door_hovered = Some((recent.id.clone(), in_tree));
        }
        // A row naming a Protocol on disk is renamed from its context menu, or by F2 while the
        // pointer is over it; its name is then a field until Enter or Esc.
        let renaming = self.door_rename_id.as_deref() == Some(recent.id.as_str())
            && self.door_rename_in_tree == in_tree;
        if door_row_dir(&recent.id).is_some() {
            let mut rename = false;
            response.context_menu(|ui| {
                if ui.button("Rename…").clicked() {
                    rename = true;
                    ui.close();
                }
            });
            if rename {
                self.open_door_rename(&recent.id, in_tree);
            }
        }
        if ui.is_rect_visible(rect) {
            // The fill reaches past the text at both ends, so the text itself keeps the column's
            // edges.
            let ground = rect.expand2(egui::vec2(spacing::SPACE_4, 0.0));
            if response.hovered() {
                ui.painter().rect_filled(
                    ground,
                    radius::CONTROL,
                    chrome::colour(door_row_hover(sem)),
                );
            }
            let mid = rect.center().y;
            let painter = ui
                .painter()
                .with_clip_rect(ground.intersect(ui.clip_rect()));
            paint_small_spine(
                &painter,
                egui::pos2(rect.min.x + indent, mid),
                &spine,
                self.mode,
            );
            if !renaming {
                painter.galley(
                    egui::pos2(rect.min.x + name_left, mid - name.size().y / 2.0),
                    name,
                    ink,
                );
            }
            painter.galley(
                egui::pos2(rect.max.x - words.size().x, mid - words.size().y / 2.0),
                words,
                quiet,
            );
        }
        if renaming {
            let field = egui::Rect::from_min_size(
                egui::pos2(rect.min.x + name_left - spacing::SPACE_4, rect.min.y),
                egui::vec2(name_width + spacing::SPACE_4, rect.height()),
            );
            self.door_rename_field(ui, field, &recent.id);
        }
        if response.clicked() && !renaming {
            // Two kinds of row, because there are two kinds of thing a window can have been. A
            // shipped start raises the same static id the tile beside it raises. A saved Protocol
            // is a path, which is neither static nor a start, so it is latched for after the frame
            // as the file picker is. The listing has already dropped a recent that is neither.
            if let Some(start) = crate::starts::find(&recent.id) {
                requests.push(Request::Open(start.id));
            } else {
                self.door_open_protocol =
                    Some((recent.id.clone(), crate::telemetry::events::OpenHow::Recent));
            }
        }
    }

    /// The name field over the front-door row `id` at `rect`, while it is being renamed: Enter
    /// latches the rename for after the frame, and Esc or a click elsewhere closes it unchanged.
    fn door_rename_field(&mut self, ui: &mut egui::Ui, rect: egui::Rect, id: &str) {
        let Some(open) = self.door_rename.as_mut() else {
            return;
        };
        let field_height = PROTOCOL_ROW_HEIGHT.min(rect.height()) - spacing::SPACE_1 * 2.0;
        let field = egui::Rect::from_min_size(
            egui::pos2(
                rect.min.x + spacing::SPACE_2,
                rect.center().y - field_height / 2.0,
            ),
            egui::vec2(rect.width() - 2.0 * spacing::SPACE_2, field_height),
        );
        let text_id = ui.id().with(("door-rename", id));
        let output = egui::TextEdit::singleline(&mut open.text)
            .id(text_id)
            .font(ui_font())
            .desired_width(field.width())
            .show(&mut ui.new_child(egui::UiBuilder::new().max_rect(field)));
        if open.focus {
            open.focus = false;
            output.response.request_focus();
        } else if output.response.lost_focus() {
            if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                self.door_renamed = Some((id.to_string(), open.text.clone()));
            }
            self.door_rename = None;
            self.door_rename_id = None;
        }
    }

    /// The door's right half, over `area`: the live map on its sheet, and the
    /// tiles in one row under it.
    ///
    /// The tiles are as tall as their words need at the width they have, and
    /// the map takes the rest.
    fn door_charts(&mut self, ui: &mut egui::Ui, area: egui::Rect, requests: &mut Vec<Request>) {
        if area.width() <= 0.0 || area.height() <= 0.0 {
            return;
        }
        let gap = chrome::region_gap();
        let led_by = crate::starts::USGS_EARTHQUAKES;
        let tiles: Vec<_> = crate::starts::on_door()
            .filter(|start| start.id != led_by)
            .collect();
        let count = tiles.len().max(1) as f32;
        let tile_width = ((area.width() - gap * (count - 1.0)) / count).floor();
        let laid: Vec<TileWords> = tiles
            .iter()
            .map(|start| self.tile_words(ui, start, tile_width - 2.0 * TILE_INSET))
            .collect();
        let words = laid.iter().map(TileWords::height).fold(0.0, f32::max);
        let picture = (tile_width - 2.0 * TILE_INSET) / TILE_PICTURE_SHAPE;
        let tile_height = (TILE_INSET + picture + spacing::SPACE_4 + words + TILE_INSET).ceil();
        let row = area.with_min_y((area.max.y - tile_height).max(area.min.y));

        if let Some(start) = crate::starts::find(led_by) {
            let sheet = area.with_max_y((row.min.y - gap).max(area.min.y));
            self.door_lead(ui, start, sheet, requests);
        }
        for (i, (start, words)) in tiles.into_iter().zip(laid).enumerate() {
            let left = row.min.x + i as f32 * (tile_width + gap);
            // The last tile takes what rounding left, so its edge is the map's.
            let right = if i + 1 == count as usize {
                row.max.x
            } else {
                left + tile_width
            };
            let rect =
                egui::Rect::from_min_max(egui::pos2(left, row.min.y), egui::pos2(right, row.max.y));
            self.door_tile(ui, start, rect, words, requests);
        }
    }

    /// The door's large view: the earthquakes start, its map drawn live.
    ///
    /// Until the first map lands its place is empty, and where one cannot be
    /// drawn, in a window with no canvas or after a failure, the start's
    /// committed picture stands there.
    fn door_lead(
        &mut self,
        ui: &mut egui::Ui,
        start: &'static crate::starts::Start,
        sheet: egui::Rect,
        requests: &mut Vec<Request>,
    ) {
        let sem = semantic(self.mode.is_dark());
        let response = self.door_sheet(ui, start, sheet, requests);
        let words = start.door_words();
        let painter = ui.painter().with_clip_rect(sheet);
        let wrap = (sheet.width() - 2.0 * spacing::SPACE_6).max(0.0);
        let title = painter.layout(
            words.title.to_string(),
            title_font(ui, meridian_design::typography::TITLE_SIZE),
            chrome::colour(sem.text.primary),
            wrap,
        );
        let line = painter.layout(
            words.line.to_string(),
            ui_font(),
            chrome::colour(sem.text.secondary),
            wrap,
        );
        let at = sheet.min + egui::vec2(spacing::SPACE_6, spacing::SPACE_5);
        let line_at = at + egui::vec2(0.0, title.size().y + spacing::SPACE_1);
        let head = line_at.y + line.size().y + spacing::SPACE_5;
        painter.galley(at, title, chrome::colour(sem.text.primary));
        painter.galley(line_at, line, chrome::colour(sem.text.secondary));

        let map = sheet.with_min_y(head.min(sheet.max.y));
        if map.height() > 0.0 && map.width() > 0.0 {
            let mode = self.mode;
            let live = self.charts.doc.canvas_host().is_some();
            let drawn =
                self.door_map
                    .texture(ui.ctx(), self.charts.doc.canvas_host(), map.size(), mode);
            // The sheet's foot is rounded, and so is what meets it.
            let round = chrome::sheet_foot_corners();
            if let Some((id, part)) = drawn {
                painter.add(
                    egui::epaint::RectShape::filled(map, round, egui::Color32::WHITE)
                        .with_texture(id, part),
                );
            } else if !live || self.door_map.has_failed() {
                if let Some(picture) = self.door_thumb(start.id) {
                    let part = crate::door_map::covering(picture.size_vec2(), map.size());
                    painter.add(
                        egui::epaint::RectShape::filled(map, round, egui::Color32::WHITE)
                            .with_texture(picture.id(), part),
                    );
                }
            }
        }
        self.door_sheet_edge(ui, sheet, &response);
    }

    /// One tile under the map: the start's chart, its name and what the chart
    /// shows, and for a start read over the network, that it is.
    fn door_tile(
        &mut self,
        ui: &mut egui::Ui,
        start: &'static crate::starts::Start,
        rect: egui::Rect,
        words: TileWords,
        requests: &mut Vec<Request>,
    ) {
        let sem = semantic(self.mode.is_dark());
        let response = self.door_sheet(ui, start, rect, requests);
        // Off the galley's glyphs rather than off the string it was made from,
        // for the reason `door_row` records its fields that way.
        if let Some(foot) = &words.foot {
            self.door_card_feet.push((start.id, drawn_glyphs(foot)));
        }
        let painter = ui.painter().with_clip_rect(rect);
        let inside = rect.shrink(TILE_INSET);
        // The picture is the width the words were laid out for, which on the
        // last tile is less than its room by what rounding left, so the words
        // of every tile start on one line.
        let picture = egui::Rect::from_min_size(
            inside.min,
            egui::vec2(words.width, words.width / TILE_PICTURE_SHAPE),
        );
        if let Some(thumb) = self.door_thumb(start.id) {
            painter.image(
                thumb.id(),
                picture,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        }
        let ink = chrome::colour(sem.text.primary);
        let quiet = chrome::colour(sem.text.secondary);
        let mut at = egui::pos2(inside.min.x, picture.max.y + spacing::SPACE_4);
        let title_height = words.title.size().y;
        painter.galley(at, words.title, ink);
        at.y += title_height + spacing::SPACE_1;
        let line_height = words.line.size().y;
        painter.galley(at, words.line, quiet);
        at.y += line_height + spacing::SPACE_1;
        if let Some(foot) = words.foot {
            painter.galley(at, foot, quiet);
        }
        self.door_sheet_edge(ui, rect, &response);
    }

    /// The words of `start`'s tile, laid out `wrap` points wide.
    ///
    /// The foot is the one line on the door that is about the window rather
    /// than about the start: while the start is being fetched it says how much
    /// has arrived. Its room is what the longest readout takes, so the tiles
    /// and the map over them keep their size while a readout counts up.
    fn tile_words(
        &self,
        ui: &egui::Ui,
        start: &'static crate::starts::Start,
        wrap: f32,
    ) -> TileWords {
        let sem = semantic(self.mode.is_dark());
        let quiet = chrome::colour(sem.text.secondary);
        let small = egui::FontId::proportional(meridian_design::typography::CHART_LABEL_SIZE);
        let words = start.door_words();
        let lay =
            |text: String, font: egui::FontId, ink| ui.painter().layout(text, font, ink, wrap);
        let fetching = self
            .fetching
            .as_ref()
            .filter(|pending| pending.id == start.id)
            .and_then(|pending| pending.fetch.as_ref())
            .map(crate::remote::Fetch::readout);
        let foot = start
            .remote
            .then(|| fetching.unwrap_or_else(|| crate::starts::REMOTE_MARK.to_string()));
        TileWords {
            width: wrap,
            title: lay(
                words.title.to_string(),
                ui_font(),
                chrome::colour(sem.text.primary),
            ),
            line: lay(words.line.to_string(), small.clone(), quiet),
            foot_room: if start.remote {
                lay(LONGEST_READOUT.to_string(), small.clone(), quiet)
                    .size()
                    .y
            } else {
                0.0
            },
            foot: foot.map(|foot| lay(foot, small, quiet)),
        }
    }

    /// Paint a start's sheet and take its click, recording where it was drawn.
    ///
    /// It is also recorded under the pane its start fills in
    /// [`Self::affordances`], when it is the start that pane's own empty state
    /// would offer, so [`MeridianApp::affordance_rect`] keeps one answer
    /// wherever the way in was drawn.
    fn door_sheet(
        &mut self,
        ui: &egui::Ui,
        start: &'static crate::starts::Start,
        rect: egui::Rect,
        requests: &mut Vec<Request>,
    ) -> egui::Response {
        let response = ui.interact(
            rect,
            ui.id().with(("front-door-start", start.id)),
            egui::Sense::click(),
        );
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, start.label));
        chrome::sheet(ui.painter(), rect, self.mode);
        self.door_cards.push((start.id, rect));
        if crate::starts::for_pane(start.fills).map(|s| s.id) == Some(start.id) {
            self.affordances.push((PaneKey::new(start.fills), rect));
        }
        if response.clicked() {
            requests.push(Request::Open(start.id));
        }
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    }

    /// Outline a start's sheet while the pointer is over it or the keyboard is
    /// on it, over whatever was painted on it. At rest it has no outline, as
    /// no sheet has.
    fn door_sheet_edge(&self, ui: &egui::Ui, rect: egui::Rect, response: &egui::Response) {
        let sem = semantic(self.mode.is_dark());
        let edge = if response.has_focus() {
            sem.borders.focus
        } else if response.hovered() {
            sem.borders.strong
        } else {
            return;
        };
        ui.painter().rect_stroke(
            rect,
            radius::PANEL,
            egui::Stroke::new(1.0, chrome::colour(edge)),
            egui::StrokeKind::Inside,
        );
    }

    /// The committed picture of the start `id`, in the window's theme.
    fn door_thumb(&self, id: &str) -> Option<&egui::TextureHandle> {
        self.door_thumbs
            .iter()
            .find(|(start, _)| *start == id)
            .map(|(_, texture)| texture)
    }

    /// Decode the shipped thumbnails into textures for the active [`Self::mode`],
    /// re-decoding whenever the mode switches at runtime.
    ///
    /// Bytes that will not decode are a build defect the thumbnail
    /// regeneration test exists to catch — a card without its picture is the
    /// honest degradation here, not a reason to take the door down.
    ///
    /// Picks each start's thumbnail for `self.mode` — see
    /// [`crate::starts::Start::thumbnail_for`] — rather than the light one
    /// unconditionally.
    fn ensure_door_thumbs(&mut self, ctx: &egui::Context) {
        if self.door_thumbs_mode == Some(self.mode) && !self.door_thumbs.is_empty() {
            return;
        }
        self.door_thumbs.clear();
        let suffix = if self.mode.is_dark() { "dark" } else { "light" };
        for start in crate::starts::on_door() {
            let Ok(decoded) = image::load_from_memory(start.thumbnail_for(self.mode)) else {
                debug_assert!(false, "{}'s shipped thumbnail is not decodable", start.id);
                continue;
            };
            let rgba = decoded.to_rgba8();
            let size = [rgba.width() as usize, rgba.height() as usize];
            let pixels = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
            let tex = ctx.load_texture(
                format!("bf-door-thumb-{}-{suffix}", start.id),
                pixels,
                egui::TextureOptions::LINEAR,
            );
            self.door_thumbs.push((start.id, tex));
        }
        self.door_thumbs_mode = Some(self.mode);
    }
}

/// The fill under a hovered row of the door's Protocol list, which is the row F2 renames. The list
/// stands straight on the frame, so it is the tone a control on the frame takes under the pointer.
fn door_row_hover(sem: &semantic::Semantic) -> meridian_design::colour::Rgba {
    sem.surfaces.frame_hover
}

#[cfg(test)]
mod tests {
    use super::{
        relative_time, row_indent, small_spine, tree_indent, ROW_NAME_FLOOR, SMALL_SPINE_MARKS,
        SMALL_SPINE_WIDTH,
    };
    use brightfield_workbench::RunState;
    use meridian_design::spacing;

    /// A small spine marks each step of a short Protocol, and of a long one no more than it has
    /// room for, with a failed step never hidden among the ones that ran.
    #[test]
    fn a_small_spine_keeps_the_step_that_needs_attention() {
        let short = [RunState::Fresh, RunState::StaleOwnEdit];
        assert_eq!(small_spine(&short, RunState::StaleOwnEdit), short);
        assert_eq!(small_spine(&[], RunState::Failed), [RunState::Failed]);
        for failed in 0..40 {
            let mut steps = vec![RunState::Fresh; 40];
            steps[failed] = RunState::Failed;
            let marks = small_spine(&steps, RunState::Failed);
            assert_eq!(marks.len(), SMALL_SPINE_MARKS);
            assert_eq!(
                marks.iter().filter(|m| **m == RunState::Failed).count(),
                1,
                "step {failed} of 40 failed: {marks:?}"
            );
        }
    }

    /// However deep a Protocol is filed, its row leaves room for its name and its words side by
    /// side, and a shallow one keeps its folder's indent.
    #[test]
    fn a_deep_row_keeps_room_for_its_name_and_its_words() {
        for width in [300.0, 418.0, 485.0] {
            for depth in 0..=16 {
                let name_left = row_indent(depth, width) + SMALL_SPINE_WIDTH + spacing::SPACE_5;
                let room = width - name_left;
                assert!(
                    room >= 2.0 * ROW_NAME_FLOOR + spacing::SPACE_5,
                    "depth {depth} in {width} points leaves {room}"
                );
            }
            assert_eq!(row_indent(1, width), tree_indent(1));
        }
    }

    /// A hovered row of the door's list shows against the frame it stands on, in light and in
    /// dark.
    #[test]
    fn a_hovered_door_row_shows_against_the_frame() {
        for dark in [false, true] {
            let sem = meridian_design::semantic(dark);
            assert_ne!(
                super::door_row_hover(sem),
                sem.surfaces.frame,
                "dark: {dark}"
            );
        }
    }

    /// Every bucket of a Protocols row's relative time, walked from both
    /// sides of every boundary.
    ///
    /// The boundaries are where this goes wrong: an inclusive `<=` at the day
    /// mark turns *23h ago* into *yesterday* an hour early, and nothing on a
    /// door row makes that visible. The pairs below are the second either
    /// side of each edge, so an off-by-one in any comparison changes exactly
    /// one of them.
    #[test]
    fn the_relative_time_says_what_it_means() {
        const MINUTE: u64 = 60;
        const HOUR: u64 = 60 * MINUTE;
        const DAY: u64 = 24 * HOUR;
        // A fixed "now" well past every bucket, so no case saturates.
        let now = 400 * DAY;
        let cases: [(u64, &str); 16] = [
            (0, "just now"),
            (MINUTE - 1, "just now"),
            (MINUTE, "1m ago"),
            (2 * MINUTE + 30, "2m ago"),
            (HOUR - 1, "59m ago"),
            (HOUR, "1h ago"),
            (DAY - 1, "23h ago"),
            (DAY, "yesterday"),
            (2 * DAY - 1, "yesterday"),
            (2 * DAY, "2 days ago"),
            (7 * DAY - 1, "6 days ago"),
            (7 * DAY, "1 week ago"),
            (14 * DAY, "2 weeks ago"),
            (30 * DAY - 1, "4 weeks ago"),
            (30 * DAY, "1 month ago"),
            (400 * DAY, "13 months ago"),
        ];
        for (ago, said) in cases {
            assert_eq!(
                relative_time(now, now - ago),
                said,
                "{ago}s ago should read {said:?}"
            );
        }
        // A clock that went backwards between two launches — ordinary on a
        // machine that has just synchronised — reads as the present rather
        // than underflowing.
        assert_eq!(relative_time(now, now + 10 * DAY), "just now");
    }
}
