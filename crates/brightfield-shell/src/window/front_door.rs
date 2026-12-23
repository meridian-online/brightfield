//! The front door: what the window draws while nothing is open. Its measures
//! and words, the Datasets cards and the Protocols section's Recents and tree
//! of the Protocols folder, a row's rename, the door's navigator body, and the
//! records a test reads the door back through.

use std::path::PathBuf;

use brightfield_workbench::{chrome, PaneKey, Recent, Request, RunState};
use meridian_design::{radius, semantic, spacing};
use meridian_egui::{NotificationId, Picker, Severity, Toast};

use crate::overlays::HelpSheet;
use crate::protocol::{mono_font, ui_font};

use super::protocol_folder::{Move, DOOR_RENAME_UNDER_A_RUN, MOVE_PROTOCOL_BANNER, OPEN_WRITING};
use super::{
    display_name, now_secs, plural, remembered_id, MeridianApp, ModelDoc, Overlay, PlaceEdit,
    PlaceField,
};

// ---------------------------------------------------------------------------
// The front door's own measures.
// ---------------------------------------------------------------------------

/// The line under the Welcome heading.
///
/// The product's own voice — chosen copy, no longer the neutral placeholder
/// this slot shipped with. Changing these words is a copy decision, not a
/// refactor.
pub const TAGLINE: &str = "Watch insight assemble.";

/// What the Start zone promises an opened data file becomes.
///
/// Every clause is a claim about behaviour, not a description of a screen: the
/// table is the Data pane reading the file's own rows, and *a chart for every
/// column it can draw one for* is [`crate::dashboard::Dashboard::of`]'s walk —
/// a tile per column, plus the columns it declines and why.
///
/// **The format names are copy, and nothing pins them to the list.** What this
/// build opens is [`crate::data_file::OPENABLE_EXTENSIONS`], and `--help` is
/// held to every spelling on it by
/// `the_help_names_every_extension_this_build_opens` — this sentence is not.
/// Whether the door should name each spelling or keep the format names a
/// reader recognises is the copy decision below, not a defect to close here.
///
/// It read *a first look drawn from it* until the generator shipped. That was
/// true of the single chart this route used to draw and understates a
/// dashboard of one tile per column, on the one screen that describes the
/// feature to a stranger. `the_door_promises_what_the_generator_draws` in
/// `tests/scripted_open.rs` runs the generator over a real table and holds
/// this sentence to what came back, so a build whose generator stopped
/// drawing a tile per column reddens rather than going on promising one.
///
/// Changing these words is a copy decision, not a refactor — as [`TAGLINE`].
pub const OPEN_FILE_PROMISE: &str = "A CSV, Parquet or Excel file, a folder of them, or a DuckDB \
                                     or SQLite database on this machine. One table opens as a \
                                     table you can read and a chart for every column it can draw \
                                     one for; several open as a model of how they relate. \
                                     Nothing is uploaded.";

/// The front door's content column, in logical points: **every** shipped
/// start's card and the gaps between them, so the Datasets row sets the
/// measure and everything above it aligns to the gallery.
///
/// Derived from [`crate::starts::STARTS`] rather than written as a number,
/// because the number was four and the set is five: at a hard-coded
/// four-card column the fifth card wrapped to a second row, the Protocols
/// section below it fell past the bottom of the default window, and the
/// section that is empty on every first launch was invisible on every first
/// launch. `a_first_run_populates_datasets_and_states_what_protocols_will_hold`
/// is what holds it on screen — it fails if the set grows past what one row of
/// the default window can hold, which is a decision about the door rather than
/// something for this constant to absorb silently.
pub(super) const DOOR_COLUMN_WIDTH: f32 = {
    let cards = crate::starts::on_door_count();
    let by_cards = cards as f32 * CARD_WIDTH + (cards - 1) as f32 * spacing::SECTION_GAP;
    // The other thing the column has to hold is a Protocols row, whose three
    // fields are placed against its two edges and a fixed measure between:
    // narrower than this and the run state runs into the time. Taking the
    // wider of the two is what lets the Datasets set shrink — which it did,
    // when the generated starts left the door — without the section below it
    // collapsing as a side effect nobody was looking at.
    let by_rows = PROTOCOL_ROW_NAME_WIDTH + DOOR_ROW_TAIL;
    if by_cards > by_rows {
        by_cards
    } else {
        by_rows
    }
};

/// What the door leaves between its column and its sheet's left and right
/// edges, where the window is too narrow for the column to stand centred with
/// room to spare.
///
/// Less than [`chrome::view_padding`], which it keeps above and below: at the
/// default window the Datasets row takes the sheet's whole width but this, and
/// a wider padding wrapped the sixth card to a second row.
pub(super) const DOOR_SIDE_PADDING: f32 = spacing::SPACE_2;

/// What the door's navigator rail opens at, outer, in logical points: the
/// navigator's own default, or what the default window has left once the
/// door's column, its side padding and the gaps round its sheet are taken out,
/// whichever is less.
///
/// The door's row of cards is sized to stand on one row of the default window
/// ([`DOOR_COLUMN_WIDTH`]), and the rail beside it holds two lines of words, so
/// the rail is what gives way. [`spacing::SPACE_1`] is kept spare, so the row's
/// last card is not laid out against the exact edge.
/// `the_doors_datasets_row_is_one_row_and_all_of_it_is_on_screen` holds it.
pub const DOOR_NAVIGATOR_WIDTH: f32 = {
    let door = DOOR_COLUMN_WIDTH
        + 2.0 * DOOR_SIDE_PADDING
        + spacing::SPACE_1
        + chrome::sheet_inset()
        + chrome::region_gap();
    let left = brightfield_workbench::persist::DEFAULT_WINDOW_SIZE[0] - door;
    if left < brightfield_workbench::arrangement::NAVIGATOR_RAIL_WIDTH {
        left
    } else {
        brightfield_workbench::arrangement::NAVIGATOR_RAIL_WIDTH
    }
};

/// What a Protocols row needs to the right of its name: the run state, the
/// gap between the two, and the relative time set against the column's right
/// edge.
///
/// The two measures are the widest string each field ever draws, in the mono
/// face they draw in: `RunState::label`'s longest is *stale · upstream
/// edited* and `relative_time`'s is a day count. They are stated here rather
/// than measured, because the door's column is a `const` read before any
/// frame exists and there is no painter to measure with — and
/// `the_longest_run_state_and_time_fit_the_doors_row` is the test that turns
/// a wrong figure red instead of leaving it to a reader of the screen.
const DOOR_ROW_TAIL: f32 = DOOR_ROW_STATE_WIDTH + spacing::SPACE_7 + DOOR_ROW_WHEN_WIDTH;

/// Room for the widest run-state label.
const DOOR_ROW_STATE_WIDTH: f32 = 180.0;

/// Room for the widest relative time.
const DOOR_ROW_WHEN_WIDTH: f32 = 84.0;

/// The mark's side on the front door, beside the greeting.
///
/// Set against the greeting and the tagline together rather than against the
/// heading alone — see the cluster in `MeridianApp::front_door_ui`.
const DOOR_MARK_SIDE: f32 = spacing::SPACE_9;

/// The curated section's heading: the datasets chosen for this build.
///
/// One of the door's two section names. The pair replaces the door's earlier
/// *Explore* and *Continue*, and the argument those had — verbs invite,
/// container nouns file, so spend the inviting verb on real data — stands as
/// reasoning and loses on the facts: these sections hold the product's own
/// primitives, Datasets and Protocols, and a screen naming one thing while the
/// product names another is the harder thing to unpick later.
pub const DATASETS_SECTION: &str = "Datasets";

/// The analyst's own section's heading — the other of the two.
pub const PROTOCOLS_SECTION: &str = "Protocols";

/// What the Datasets heading says about itself, beside it.
pub const DATASETS_NOTE: &str = "curated for this build";

/// What the Protocols heading says about itself on a **first run**, when the
/// section below it is empty and has to state what it will hold rather than
/// hold it.
pub const PROTOCOLS_NOTE_EMPTY: &str = "your own work, once there is some";

/// What the Protocols heading says once there is something under it.
pub const PROTOCOLS_NOTE: &str = "pick up where you left off";

/// What the door's navigator rail calls itself on its strip.
///
/// The region's own noun rather than a pane title: with no document open
/// there is no pane, and the rail is standing to say what will be in it.
pub const NAVIGATOR_DOOR_NAME: &str = "Protocol";

/// The door navigator's first line: that there is no Protocol yet.
pub const NAVIGATOR_DOOR_TITLE: &str = "No Protocol yet.";

/// The door navigator's second line: what will be in the rail, in the order
/// the rail will list it, so the shape is learned before there is one to read.
pub const NAVIGATOR_DOOR_BODY: &str =
    "Open a data file and its spine stands here: the file, the step that read it, \
     the table, and the table's views.";

/// The empty Protocols section's own words — the first-run half of the door,
/// and the case the whole front door exists for: a section that is empty on
/// every first launch has to say what will fill it, or it reads as a feature
/// that is broken rather than one you have not used.
pub const PROTOCOLS_EMPTY_TITLE: &str = "Nothing here yet.";

/// The line under [`PROTOCOLS_EMPTY_TITLE`]: what to do about it, and what
/// the thing it produces is called.
///
/// The first clause is what this build does — taking a Datasets card records
/// it and the row appears here — and the second is the model it is naming,
/// which [`the Protocol being the container of record`] settles. Both halves
/// matter: an empty state that only names the concept teaches nothing about
/// the next click.
///
/// [`the Protocol being the container of record`]: crate::starts
pub const PROTOCOLS_EMPTY_BODY: &str =
    "Opening a Dataset above puts it here. A Protocol is what an analysis is saved as.";

/// What a Datasets card promises its click lands on, at the card's foot: the
/// door's standing promise that a starter opens onto a rendered result rather
/// than onto an instrument to fill in.
///
/// It is on the cards and not on the Protocols rows, and the asymmetry is the
/// point: a card has to say what the thing becomes when you take it, and a row
/// already *is* the thing. The promise the two sections share is not a
/// sentence printed twice but the route — both raise the same
/// [`Request::Open`] into the same private `MeridianApp::open_start`, which is
/// what `either_route_to_the_same_subject_leaves_the_same_window` holds. That
/// test walks the shipped starts and skips the one
/// [`crate::starts::Start::remote`] declares — taking its card reads an
/// `https://` source, which a hermetic suite cannot do — so what carries the
/// claim is the starts this binary opens on its own, and the remote one is
/// outside it.
pub const DOOR_ENTRY_PROMISE: &str = "opens on a rendered result";

/// One Protocols row's minimum height, in logical points — the preview row of
/// the density ladder, which is what a single-line row carrying a name, a
/// state and a time needs to stay readable at the door's type size. Multi-line
/// wrapped names expand the row height so no line is clipped vertically.
const PROTOCOL_ROW_HEIGHT: f32 = spacing::ROW_PREVIEW;

/// Minimum front-door column width required to place the inline telemetry
/// opt-in card beside the Welcome and Start controls rather than stacked below
/// Start. Keeping the card beside Welcome and Start on standard desktop widths
/// prevents it from pushing the bottom Protocols section onto the window edge.
const TELEMETRY_BESIDE_MIN_WIDTH: f32 = 820.0;

/// How much of a Protocols row the name gets before the run state starts.
///
/// A fixed measure rather than a proportion of the column, so the three
/// columns line up down the section whatever the names are; a name longer than
/// this wraps onto additional lines and grows the row's vertical height rather
/// than pushing the state sideways or clipping vertically.
const PROTOCOL_ROW_NAME_WIDTH: f32 = 260.0;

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
    /// The start id a click on this row reopens — the same id a Datasets card
    /// for the same subject raises, which is what makes the two routes one.
    pub id: String,
    /// The Protocol's name, as drawn.
    pub name: String,
    /// Its run state, as drawn — [`RunState::label`]'s words rather than a
    /// second vocabulary coined here.
    ///
    /// [`RunState::label`]: brightfield_workbench::RunState::label
    pub state: String,
    /// When it was last opened, as drawn: *2m ago*, *yesterday*, *4 days ago*.
    pub when: String,
    /// Where the row was laid out, in window-space logical points — where a
    /// test aims the click.
    pub rect: egui::Rect,
    /// Whether the row is in the tree of the Protocols folder rather than in Recents.
    pub in_tree: bool,
}

/// One gallery card's outer width.
///
/// Sized so the door's six cards and their five gaps lie on one row of the
/// door's content column at the default 1280-point window. That column is
/// not the window: the door's navigator rail, the gaps round the door's sheet
/// and [`DOOR_SIDE_PADDING`] come off it, and [`DOOR_NAVIGATOR_WIDTH`] is
/// worked out so that what is left holds `6 × 156 + 5 × 16 = 1016` with 2
/// points spare. A wider card narrows that rail, down to its floor.
/// `the_doors_datasets_row_is_one_row_and_all_of_it_is_on_screen` is what
/// holds it.
const CARD_WIDTH: f32 = 156.0;

/// The thumbnail's drawn height: the card's width less its two insets, at the
/// shipped thumbnails' own 16:10. Derived from [`CARD_WIDTH`] so the ratio
/// holds whenever the width changes.
const CARD_IMAGE_HEIGHT: f32 = (CARD_WIDTH - 2.0 * spacing::SPACE_2) / 1.6;

/// One gallery card's outer height: the image and its insets, room for a
/// three-line label and a five-line summary, and two grid rows at the foot for
/// [`DOOR_ENTRY_PROMISE`], which wraps to two lines at the card's measure. A
/// label that wraps past that is clipped by the card's own rect rather than
/// pushing the gallery apart.
const CARD_HEIGHT: f32 = 220.0 + 2.0 * spacing::ROW_GRID;

/// One front-door zone heading: the settled name, set apart from the zone's
/// content by weight and tone rather than by size — the door has exactly one
/// large word on it, and it is Welcome.
fn door_zone_heading(ui: &mut egui::Ui, name: &str, sem: &semantic::Semantic) {
    ui.add_space(spacing::SECTION_GAP);
    ui.label(
        egui::RichText::new(name)
            .font(ui_font())
            .strong()
            .color(chrome::colour(sem.text.secondary)),
    );
    ui.add_space(spacing::SPACE_2);
}

/// The empty Protocols section: a bordered box saying what will fill it.
///
/// A box rather than two bare lines, because the section has to read as
/// *present and empty* rather than as the page having stopped — the whole
/// point of drawing the heading on a first run at all.
fn door_empty_protocols(ui: &mut egui::Ui, width: f32, sem: &semantic::Semantic) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(width, EMPTY_PROTOCOLS_HEIGHT),
        egui::Sense::hover(),
    );
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_stroke(
        rect,
        radius::CONTROL,
        egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
        egui::StrokeKind::Inside,
    );
    let left = rect.min.x + spacing::SPACE_5;
    let wrap = width - 2.0 * spacing::SPACE_5;
    let title = painter.layout(
        PROTOCOLS_EMPTY_TITLE.to_string(),
        ui_font(),
        chrome::colour(sem.text.primary),
        wrap,
    );
    let title_pos = egui::pos2(left, rect.min.y + spacing::SPACE_5);
    painter.galley(title_pos, title.clone(), chrome::colour(sem.text.primary));
    let body = painter.layout(
        PROTOCOLS_EMPTY_BODY.to_string(),
        egui::TextStyle::Small.resolve(ui.style()),
        chrome::colour(sem.text.secondary),
        wrap,
    );
    painter.galley(
        egui::pos2(left, title_pos.y + title.size().y + spacing::SPACE_3),
        body,
        chrome::colour(sem.text.secondary),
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

/// The door navigator's body: the two lines, set at the rail's top rather
/// than centred in it.
///
/// Top-set because the rail is a list everywhere else in this window and a
/// list starts at the top; a centred block would read as a placeholder for the
/// rail rather than as the rail with nothing in it yet.
pub(super) fn door_empty_navigator(ui: &egui::Ui, rect: egui::Rect, sem: &semantic::Semantic) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter().with_clip_rect(rect);
    let left = rect.min.x + spacing::SPACE_5;
    let wrap = (rect.width() - 2.0 * spacing::SPACE_5).max(0.0);
    let title = painter.layout(
        NAVIGATOR_DOOR_TITLE.to_string(),
        ui_font(),
        chrome::colour(sem.text.primary),
        wrap,
    );
    let title_pos = egui::pos2(left, rect.min.y + spacing::SPACE_5);
    painter.galley(title_pos, title.clone(), chrome::colour(sem.text.primary));
    let body = painter.layout(
        NAVIGATOR_DOOR_BODY.to_string(),
        egui::TextStyle::Small.resolve(ui.style()),
        chrome::colour(sem.text.muted),
        wrap,
    );
    painter.galley(
        egui::pos2(left, title_pos.y + title.size().y + spacing::SPACE_3),
        body,
        chrome::colour(sem.text.muted),
    );
}

/// The empty Protocols box's height: two lines and the padding around them,
/// stated as the arithmetic rather than as a tuned number so a change to
/// either term is a visible edit here.
const EMPTY_PROTOCOLS_HEIGHT: f32 = 2.0 * spacing::SPACE_5 + 2.0 * spacing::ROW_GRID;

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

/// The words over the door's Recents, drawn when the tree is drawn beneath them.
pub const RECENTS_HEADING: &str = "Recent";

/// The words over the door's tree of the Protocols folder, drawn when Recents are drawn above it.
pub const TREE_HEADING: &str = "In the Protocols folder";

/// One line of the door's tree, flattened for drawing: a group's name, or a Protocol, each with
/// how many groups deep it is.
#[derive(Clone, Debug)]
enum TreeLine {
    Group {
        depth: usize,
        name: String,
    },
    Protocol {
        depth: usize,
        dir: PathBuf,
        run: RunState,
    },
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
                        run: RunState::NeverRun,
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

/// How many Protocols the door's tree `nodes` holds, in every group.
pub(super) fn count_protocols(nodes: &[crate::door_tree::Node]) -> usize {
    nodes
        .iter()
        .map(|node| match node {
            crate::door_tree::Node::Group { children, .. } => count_protocols(children),
            crate::door_tree::Node::Protocol { .. } => 1,
        })
        .sum()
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

/// The words over one half of the door's Protocols section, Recents or the tree: quieter than the
/// section's own heading, which they sit under.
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
            && !self.model.as_ref().is_some_and(ModelDoc::shown)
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

    /// What the front door drew at the foot of the card for the start `id`,
    /// in the last frame this window drew.
    ///
    /// [`DOOR_ENTRY_PROMISE`] for a card at rest, and the fetch readout for a
    /// card whose start is opening over the network — the glyphs the painter
    /// was handed, so a readout that was computed and not drawn is not
    /// reported here as though it had been.
    #[must_use]
    pub fn front_door_card_foot(&self, id: &str) -> Option<&str> {
        self.door_card_feet
            .iter()
            .find(|(card, _)| *card == id)
            .map(|(_, text)| text.as_str())
    }

    /// Which sections the last frame's front door drew, in the order it drew
    /// them, and where each heading landed.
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

    /// The run state the door draws for the Protocol in `dir`, its newest whole run's, and when
    /// that run was recorded in seconds since the epoch: read the first time a row asks after the
    /// door was shown, and kept while it stays shown.
    fn door_run_state(&mut self, dir: &std::path::Path) -> (RunState, Option<u64>) {
        *self.door_runs.entry(dir.to_path_buf()).or_insert_with(|| {
            let (state, ran_at) = crate::door_tree::door_state(dir);
            let ran_at = ran_at
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs());
            (state, ran_at)
        })
    }

    // -----------------------------------------------------------------------
    // The front door
    // -----------------------------------------------------------------------

    /// Draw the front door into the central panel: what the window shows when
    /// nothing is open anywhere, in place of a dock of empty instruments.
    ///
    /// **Welcome**, the **Start** verb spine, and then two sections:
    /// [`DATASETS_SECTION`] — the curated starts this build ships — and
    /// [`PROTOCOLS_SECTION`] — the analyst's own recent work, drawn from
    /// [`SavedLayout::recents`]. The greeting never flips; the morph is in
    /// which section leads and what is under the Protocols heading. There is
    /// no dismissal anywhere because there is nothing to dismiss: content
    /// outcompetes the door, and the door comes back only when the window is
    /// emptied.
    ///
    /// **The empty half is the one that matters.** A first launch has no
    /// recents, which is the blank state the front door exists to prevent, so
    /// the section is drawn *present and speaking* rather than omitted —
    /// [`PROTOCOLS_EMPTY_TITLE`] and [`PROTOCOLS_EMPTY_BODY`]. A section that
    /// appears once it has content and not before teaches a stranger nothing
    /// about what the product saves.
    /// `a_first_run_populates_datasets_and_states_what_protocols_will_hold`
    /// is what holds the heading and both sentences on a first-run frame.
    ///
    /// Everything a click does here goes out through `requests` as the same
    /// [`Request::Open`] an empty pane's button raises, into the same
    /// [`MeridianApp::open_start`]. The door owns no route of its own, and
    /// that is what makes a Protocols row and the Datasets card for the same
    /// subject leave the window in the same state rather than in two states a
    /// test can tell apart.
    ///
    /// [`SavedLayout::recents`]: brightfield_workbench::SavedLayout::recents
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
        self.affordances.clear();
        self.ensure_door_thumbs(ui.ctx());

        let sem = semantic(self.mode.is_dark());
        let help_key = self.overlay_keys.help;
        // Cloned out before the closure below borrows `self` mutably — a
        // `TextureHandle` is a refcounted name, so this is a bump rather than
        // a copy of the raster.
        let mark = self.mark.clone();
        // The rows this door will draw, read out of the layout before the
        // closure below borrows `self` mutably — and filtered to what this
        // build can reopen. A recent naming a start this binary no longer
        // ships would draw a row whose click does nothing, which is worse
        // than a shorter list.
        let mut recents: Vec<Recent> = self
            .layout
            .live()
            .recents
            .iter()
            .filter(|r| reopenable(&r.id))
            .cloned()
            .collect();
        // The Protocols made from the analyst's own files, after the recents, each reopening
        // into the model pane over the model its folder holds.
        for dir in crate::own_files::listed() {
            let id = remembered_id(&dir.join(arc::spec::MANIFEST_FILENAME).to_string_lossy());
            if recents.iter().any(|r| r.id == id) {
                continue;
            }
            recents.push(own_protocol_recent(&dir, id));
        }
        // A row naming a Protocol on disk says what its newest run record says now, rather than
        // what was remembered when it was last opened or saved: a run that landed since, with no
        // save after it, is what the row is for.
        //
        // Staleness the window recorded is kept while no whole run has been recorded since it was
        // remembered: an edit saved after the run is still not run, though the run's record says
        // fresh.
        for recent in &mut recents {
            if let Some(dir) = protocol_dir_of(&recent.id) {
                let (read, ran_at) = self.door_run_state(&dir);
                let still_stale =
                    recent.run.is_stale() && ran_at.is_none_or(|ran| recent.opened_at >= ran);
                if !still_stale {
                    recent.run = read;
                }
            }
        }
        // The tree of the Protocols folder, read on the first door frame after the door was
        // hidden. A Protocol whose folder has gone since, deleted or moved in the Finder, loses
        // its row on this frame without the whole tree being read again.
        let root = crate::protocols_dir::root_now();
        let tree = self
            .door_tree
            .get_or_insert_with(|| crate::door_tree::read(&root))
            .clone();
        let mut lines = Vec::new();
        tree_lines(&tree, &root, 0, &mut lines);
        let tree: Vec<TreeLine> = lines
            .into_iter()
            .map(|line| match line {
                TreeLine::Protocol { depth, dir, .. } => {
                    let (run, _) = self.door_run_state(&dir);
                    TreeLine::Protocol { depth, dir, run }
                }
                group => group,
            })
            .collect();
        let now = now_secs();
        let mut open_help = false;
        let mut open_file = false;
        let mut new_protocol = false;

        egui::ScrollArea::vertical()
            .id_salt("bf-front-door")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let width = DOOR_COLUMN_WIDTH.min(ui.available_width());
                let pad = ((ui.available_width() - width) / 2.0).max(0.0);
                ui.horizontal(|ui| {
                    ui.add_space(pad);
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        ui.add_space(spacing::SECTION_GAP);

                        self.door_telemetry_rects = None;
                        let show_telemetry = self.telemetry.shows_front_door_card()
                            && !self.onboarding_prompt_blocks_telemetry_card();
                        let telemetry_beside =
                            show_telemetry && width >= TELEMETRY_BESIDE_MIN_WIDTH;

                        let mut start_clicks = DoorStartClicks::default();
                        if telemetry_beside {
                            let card_width = (width * 0.45).clamp(400.0, 460.0);
                            let left_width = (width - card_width - spacing::PANE_GAP).max(320.0);
                            ui.horizontal_top(|ui| {
                                let saved_spacing_x = ui.spacing().item_spacing.x;
                                ui.spacing_mut().item_spacing.x = 0.0;
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.x = saved_spacing_x;
                                    ui.set_width(left_width);
                                    start_clicks = self.draw_door_welcome_and_start(
                                        ui,
                                        mark.as_ref(),
                                        help_key,
                                        sem,
                                    );
                                });
                                let opening_protocols_sheet = start_clicks.new_protocol
                                    && crate::protocols_dir::granted_root().is_none()
                                    && self.can_ask_protocols_folder();
                                if !opening_protocols_sheet {
                                    ui.add_space(spacing::PANE_GAP);
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.x = saved_spacing_x;
                                        ui.set_width(card_width);
                                        self.draw_door_telemetry_card(ui, card_width);
                                    });
                                }
                            });
                        } else {
                            start_clicks =
                                self.draw_door_welcome_and_start(ui, mark.as_ref(), help_key, sem);
                            let opening_protocols_sheet = start_clicks.new_protocol
                                && crate::protocols_dir::granted_root().is_none()
                                && self.can_ask_protocols_folder();
                            if show_telemetry && !opening_protocols_sheet {
                                ui.add_space(spacing::SECTION_GAP);
                                self.draw_door_telemetry_card(ui, width);
                            }
                        }
                        open_file = start_clicks.open_file;
                        new_protocol = start_clicks.new_protocol;
                        open_help = start_clicks.open_help;

                        // The morph, and the whole of it: which section leads.
                        // A returning analyst's own work is what they came
                        // for, so it goes above the catalogue; a first run has
                        // nothing to lead with, so the catalogue carries the
                        // door and Protocols states what it will hold. The
                        // greeting above is the same either way: it does not
                        // flip to "Welcome back", which is a deliberate
                        // departure from the Zed precedent the rest of this
                        // door follows.
                        if recents.is_empty() && tree.is_empty() {
                            self.datasets_section(ui, width, sem, requests);
                            self.protocols_section(
                                ui,
                                DoorColumn { width, sem },
                                &recents,
                                &tree,
                                now,
                                requests,
                            );
                        } else {
                            self.protocols_section(
                                ui,
                                DoorColumn { width, sem },
                                &recents,
                                &tree,
                                now,
                                requests,
                            );
                            self.datasets_section(ui, width, sem, requests);
                        }
                        ui.add_space(spacing::SECTION_GAP);
                    });
                });
            });

        if open_help {
            self.overlay = Some(Overlay::Help(Picker::new(HelpSheet::new())));
        }
        if new_protocol {
            self.ask_new_protocol();
        }
        // Latched, not acted on: the dialog blocks on the operating system and
        // the `Ui` borrow is still live here. `draw` takes it after the frame. Set, never
        // cleared, here: Cmd+O may have asked earlier in the same frame.
        if open_file {
            self.pick_requested = true;
        }
    }

    /// Draw the Welcome cluster (mark, greeting, tagline) and the Start verb
    /// spine. Called full-width when no telemetry card shares the top band, or
    /// in the left column beside the telemetry card on wide viewports.
    fn draw_door_welcome_and_start(
        &mut self,
        ui: &mut egui::Ui,
        mark: Option<&egui::TextureHandle>,
        help_key: Option<&str>,
        sem: &semantic::Semantic,
    ) -> DoorStartClicks {
        let mut clicks = DoorStartClicks::default();
        // Welcome — invariant, whatever the sections below do
        // — with the mark to its left, on the baseline block
        // rather than above it: the greeting and the tagline
        // are one cluster and the mark is set against both,
        // which is what `DOOR_MARK_SIDE` is measured from.
        ui.horizontal(|ui| {
            let (mark_rect, _) = ui.allocate_exact_size(
                egui::vec2(DOOR_MARK_SIDE, DOOR_MARK_SIDE),
                egui::Sense::hover(),
            );
            crate::brand::paint(
                ui.painter(),
                mark,
                mark_rect,
                chrome::colour(sem.text.primary),
            );
            ui.add_space(spacing::SPACE_4);
            ui.vertical(|ui| {
                ui.label(
                    egui::RichText::new("Welcome")
                        .text_style(egui::TextStyle::Heading)
                        .color(chrome::colour(sem.text.primary)),
                );
                ui.add_space(spacing::SPACE_2);
                ui.label(
                    egui::RichText::new(TAGLINE)
                        .font(ui_font())
                        .color(chrome::colour(sem.text.muted)),
                );
            });
        });

        // Start — the verb spine. Only verbs that work from
        // here: the help sheet opens on any view, and its
        // keystroke is the registry's, printed rather than
        // claimed.
        //
        // **Open leads it**, and it is the one verb here that
        // does not open something this binary already carries.
        // Everything else on this door — every Datasets card,
        // every Protocols row — resolves to a start compiled
        // into the executable, which is a fine first click and
        // a poor second one: the product's own promise is that
        // you open a file and the picture is already there.
        // This control is the pointing route to that promise
        // and `names_a_data_file` is the typed one; both end in
        // `data_file::open_any` for a folder, workbook or
        // database, while the typed route opens a single flat
        // file with `data_file::open` directly, and neither is
        // the other's shorthand. It is deliberately NOT a
        // `Request::Open`, because that carries a `&'static
        // str` start id and a file the user chose is neither
        // static nor a start.
        door_zone_heading(ui, "Start", sem);
        let open = ui.button(egui::RichText::new("Open…").font(ui_font()));
        self.door_open_file = Some(open.rect);
        if open.clicked() {
            clicks.open_file = true;
        }
        ui.add_space(spacing::SPACE_2);
        ui.label(
            egui::RichText::new(OPEN_FILE_PROMISE)
                .font(ui_font())
                .color(chrome::colour(sem.text.secondary)),
        );
        ui.add_space(spacing::CONTROL_GAP);
        // New Protocol asks where, then makes an empty Protocol there: a
        // deliberate make, unlike an open, which makes its Protocol in the
        // Protocols folder and asks nothing.
        let new = ui.button(egui::RichText::new("New Protocol\u{2026}").font(ui_font()));
        self.door_new_protocol = Some(new.rect);
        if new.clicked() {
            clicks.new_protocol = true;
        }
        ui.add_space(spacing::CONTROL_GAP);
        let help_label = match help_key {
            Some(k) => format!("Keyboard help  {k}"),
            None => "Keyboard help".to_string(),
        };
        let help = ui.button(egui::RichText::new(help_label).font(ui_font()));
        self.door_help = Some(help.rect);
        if help.clicked() {
            clicks.open_help = true;
        }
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

    /// The Datasets section: the curated starts, as a wrapping row of cards.
    ///
    /// A card carries [`DOOR_ENTRY_PROMISE`] under its summary, which
    /// `a_first_run_populates_datasets_and_states_what_protocols_will_hold`
    /// reads back off a rendered first-run frame.
    fn datasets_section(
        &mut self,
        ui: &mut egui::Ui,
        width: f32,
        sem: &semantic::Semantic,
        requests: &mut Vec<Request>,
    ) {
        self.door_section_heading(ui, DATASETS_SECTION, DATASETS_NOTE, width, sem);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(spacing::SECTION_GAP, spacing::SECTION_GAP);
            for start in crate::starts::on_door() {
                self.door_card(ui, start, sem, requests);
            }
        });
    }

    /// The Protocols section: the analyst's own recent work, most recent
    /// first — or, on a first run, what it will hold.
    ///
    /// The empty arm is not a fallback. It is the state this section is in on
    /// every first launch of every install, so it is drawn as deliberately as
    /// the populated one, and the section's heading is present in both — a
    /// Protocols heading that is absent until there is something under it is
    /// the failure this arm exists to make impossible.
    ///
    /// Recents first, and then the tree of the Protocols folder, its groups nested and its
    /// Protocols as leaves. Each half is headed only when both are drawn, so a door with only
    /// recents reads as it did before the tree was there.
    fn protocols_section(
        &mut self,
        ui: &mut egui::Ui,
        column: DoorColumn<'_>,
        recents: &[Recent],
        tree: &[TreeLine],
        now: u64,
        requests: &mut Vec<Request>,
    ) {
        let DoorColumn { width, sem } = column;
        let note = if recents.is_empty() && tree.is_empty() {
            PROTOCOLS_NOTE_EMPTY
        } else {
            PROTOCOLS_NOTE
        };
        self.door_section_heading(ui, PROTOCOLS_SECTION, note, width, sem);
        if recents.is_empty() && tree.is_empty() {
            door_empty_protocols(ui, width, sem);
            return;
        }
        let headed = !recents.is_empty() && !tree.is_empty();
        if headed {
            door_part_heading(ui, RECENTS_HEADING, sem);
        }
        for recent in recents {
            self.door_row(ui, column, recent, now, None, requests);
        }
        if headed {
            ui.add_space(spacing::SPACE_4);
            door_part_heading(ui, TREE_HEADING, sem);
        }
        for line in tree {
            match line {
                TreeLine::Group { depth, name } => door_group_row(ui, width, *depth, name, sem),
                TreeLine::Protocol { depth, dir, run } => {
                    let recent = Recent {
                        id: remembered_id(
                            &dir.join(arc::spec::MANIFEST_FILENAME).to_string_lossy(),
                        ),
                        name: display_name(dir),
                        run: *run,
                        grid_sort: Default::default(),
                        opened_at: 0,
                    };
                    self.door_row(ui, column, &recent, now, Some(*depth), requests);
                }
            }
        }
    }

    /// One section heading: the noun, what it says about itself beside it, and
    /// a rule across the column.
    ///
    /// Records the heading's rect and its position in the draw order, which is
    /// what [`MeridianApp::front_door_sections`] answers — so *which sections
    /// the door drew, and in what order* is read off the frame rather than
    /// recomputed from the layout the frame was drawn from.
    fn door_section_heading(
        &mut self,
        ui: &mut egui::Ui,
        name: &'static str,
        note: &str,
        width: f32,
        sem: &semantic::Semantic,
    ) {
        ui.add_space(spacing::SECTION_GAP);
        let heading = ui
            .horizontal(|ui| {
                let label = ui.label(
                    egui::RichText::new(name)
                        .font(ui_font())
                        .color(chrome::colour(sem.text.primary)),
                );
                ui.add_space(spacing::SPACE_3);
                ui.label(
                    egui::RichText::new(note)
                        .text_style(egui::TextStyle::Small)
                        .color(chrome::colour(sem.text.muted)),
                );
                label.rect
            })
            .inner;
        self.door_sections.push((name, heading));
        ui.add_space(spacing::SPACE_2);
        let (rule, _) = ui.allocate_exact_size(egui::vec2(width, 1.0), egui::Sense::hover());
        ui.painter().hline(
            rule.x_range(),
            rule.center().y,
            (1.0, chrome::colour(sem.borders.subtle)),
        );
        ui.add_space(spacing::SPACE_4);
    }

    /// One Protocols row: the Protocol's name, the run state it was last seen
    /// in, and when that was — the whole row clickable, raising the same
    /// [`Request::Open`] its Datasets card raises.
    ///
    /// `depth` is `None` for a row of Recents, and for a row of the tree how many groups deep its
    /// Protocol is: the row is indented that far, and draws no time, since the tree says where a
    /// Protocol is rather than when it was opened.
    fn door_row(
        &mut self,
        ui: &mut egui::Ui,
        column: DoorColumn<'_>,
        recent: &Recent,
        now: u64,
        depth: Option<usize>,
        requests: &mut Vec<Request>,
    ) {
        let DoorColumn { width, sem } = column;
        let in_tree = depth.is_some();
        let indent = depth.map_or(0.0, tree_indent);
        // Laid out ahead of allocating the row rect and ahead of the visibility
        // test: multi-line Protocol names expand the row's height so no line is
        // clipped vertically, and a row scrolled past the bottom of the column
        // still answers [`MeridianApp::front_door_rows`] with the text it put
        // on screen. egui keys its galley cache on the layout job, so a row
        // nobody sees costs a lookup rather than fresh shaping after the first
        // frame.
        let tone = chrome::tone_colour(recent.run.tone(), self.mode);
        let name = ui.painter().layout(
            recent.name.clone(),
            ui_font(),
            chrome::colour(sem.text.primary),
            (PROTOCOL_ROW_NAME_WIDTH - spacing::SPACE_4 - indent).max(spacing::SPACE_9),
        );
        // The time is laid out first because it is the field set against the
        // right edge, and the run state between the two gets what is left.
        let when = ui.painter().layout_no_wrap(
            if in_tree {
                String::new()
            } else {
                relative_time(now, recent.opened_at)
            },
            mono_font(),
            chrome::colour(sem.text.muted),
        );
        // The run state in the reader's own comparison face, and in
        // `RunState::label`'s words rather than a second vocabulary coined
        // here — `a_door_with_recents_lists_every_one_of_them_most_recent_first`
        // compares this string against the enum's own label.
        //
        // Wrapped to the room between the name's fixed measure and the time
        // rather than to that measure again. The two were the same number
        // while the column was five cards wide and the difference never
        // showed; at a two-card column the longest state — the two-word one —
        // ran under the time and the row read as one string. A width derived
        // from the row is right at both.
        //
        // Truncated rather than wrapped. The state and time stay on one line
        // centred vertically inside the row, so `DOOR_ROW_STATE_WIDTH` makes
        // truncation unreachable for the labels this build has while stopping
        // any longer string from spilling sideways.
        let state_room = (width - PROTOCOL_ROW_NAME_WIDTH - when.size().x - spacing::SPACE_7)
            .max(spacing::SPACE_9);
        let mut job = egui::text::LayoutJob::single_section(
            recent.run.label().to_string(),
            egui::TextFormat::simple(mono_font(), tone),
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(state_room);
        let state = ui.painter().layout_job(job);
        let row_height = PROTOCOL_ROW_HEIGHT.max(name.size().y + 2.0 * spacing::SPACE_2);
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, row_height), egui::Sense::click());
        // Off the galleys, not off `recent` — which is what makes [`DoorRow`]'s
        // claim about itself true. The strings a test reads back are the ones
        // handed to the painter at these three positions, so painting one
        // field and recording another is a difference the read-back can see.
        //
        // Off the galleys' **glyphs**, not their source text: `Galley::text`
        // returns the job's string, which a truncated galley still holds in
        // full, so a record built from it reports a state the reader cannot
        // see. `the_longest_run_state_and_time_fit_the_doors_row` is the test
        // that turns a state too wide for its room red, and it can only do so
        // over what was drawn.
        self.door_rows.push(DoorRow {
            id: recent.id.clone(),
            name: drawn_glyphs(&name),
            state: drawn_glyphs(&state),
            when: drawn_glyphs(&when),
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
        if renaming {
            self.door_rename_field(ui, rect.with_min_x(rect.min.x + indent), &recent.id);
        }
        if ui.is_rect_visible(rect) {
            let painter = ui.painter().with_clip_rect(rect);
            if response.hovered() {
                painter.rect_filled(rect, radius::NONE, chrome::colour(door_row_hover(sem)));
            }
            let mid = rect.center().y;
            if !renaming {
                painter.galley(
                    egui::pos2(
                        rect.min.x + spacing::SPACE_4 + indent,
                        mid - name.size().y / 2.0,
                    ),
                    name,
                    chrome::colour(sem.text.primary),
                );
            }
            painter.galley(
                egui::pos2(
                    rect.min.x + PROTOCOL_ROW_NAME_WIDTH,
                    mid - state.size().y / 2.0,
                ),
                state,
                tone,
            );
            painter.galley(
                egui::pos2(
                    rect.max.x - spacing::SPACE_4 - when.size().x,
                    mid - when.size().y / 2.0,
                ),
                when,
                chrome::colour(sem.text.muted),
            );
        }
        if response.clicked() && !renaming {
            // Two kinds of row, because there are two kinds of thing a window
            // can have been. A shipped start is leaked into the request queue
            // as a `&'static str`, which is what `Request::Open` carries, and
            // raises the same static the card beside it raises —
            // `either_route_to_the_same_subject_leaves_the_same_window` walks
            // the shipped set and compares the two windows. A saved Protocol is
            // a path, which is neither static nor a start, so it is latched for
            // after the frame exactly as the file picker is; `Request::Open`
            // cannot carry it and widening that enum would be widening a
            // vocabulary the workbench publishes to every shell.
            //
            // The filter in `front_door_ui` has already dropped a recent that
            // is neither, so a row that is drawn is a row that reopens.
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
            egui::vec2(PROTOCOL_ROW_NAME_WIDTH - spacing::SPACE_4, field_height),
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

    /// One gallery card: the start's pre-rendered thumbnail, its label and
    /// its one-line summary, the whole card clickable.
    ///
    /// A card is also recorded under the pane its start fills in
    /// [`Self::affordances`] — on a door frame it *is* where the way in that
    /// fills that pane was drawn, so [`MeridianApp::affordance_rect`] keeps
    /// one answer across both arrangements of the same affordance.
    fn door_card(
        &mut self,
        ui: &mut egui::Ui,
        start: &'static crate::starts::Start,
        sem: &semantic::Semantic,
        requests: &mut Vec<Request>,
    ) {
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(CARD_WIDTH, CARD_HEIGHT), egui::Sense::click());
        // **The foot's words, decided before the card is drawn.** A card at
        // rest carries the promise; the card whose start is fetching carries
        // what has arrived, which is the one line on this surface that is
        // about the window rather than about the start. It replaces the
        // promise rather than being added under it: the card's height is
        // `CARD_HEIGHT`, two grid rows of which are this line wrapped, so a
        // third line here would draw over the card's summary — and
        // `no_two_texts_are_drawn_into_one_place` is what would say so.
        let foot = self
            .fetching
            .as_ref()
            .filter(|pending| pending.id == start.id)
            .and_then(|pending| pending.fetch.as_ref())
            .map_or_else(
                || DOOR_ENTRY_PROMISE.to_string(),
                crate::remote::Fetch::readout,
            );
        // Laid out ahead of the visibility test, for the reason `door_row`
        // lays its three galleys out there: a card scrolled past the bottom of
        // the column still has to answer
        // [`MeridianApp::front_door_card_foot`] with the text it put on the
        // screen, and a galley built inside the branch would leave that answer
        // to whichever string the push below happened to name.
        // Wrapped to the card's text measure, not laid out on one line: at six
        // cards to a row the measure is narrower than the promise, and an
        // unwrapped line is clipped mid-word by the card's own rect.
        let promise = ui.painter().layout(
            foot,
            egui::FontId::monospace(meridian_design::typography::CHART_LABEL_SIZE),
            chrome::colour(sem.text.muted),
            CARD_WIDTH - 2.0 * spacing::SPACE_4,
        );
        // Off the galley's glyphs rather than off `foot`, for the reason
        // `door_row` records its three fields that way: what is answered is
        // what the painter was handed at this position.
        self.door_card_feet.push((start.id, drawn_glyphs(&promise)));
        if ui.is_rect_visible(rect) {
            let painter = ui.painter().with_clip_rect(rect);
            painter.rect_filled(rect, radius::CONTROL, chrome::colour(sem.surfaces.raised));
            let edge = if response.hovered() {
                sem.borders.strong
            } else {
                sem.borders.subtle
            };
            painter.rect_stroke(
                rect,
                radius::CONTROL,
                egui::Stroke::new(1.0, chrome::colour(edge)),
                egui::StrokeKind::Inside,
            );

            let img_rect = egui::Rect::from_min_size(
                rect.min + egui::vec2(spacing::SPACE_2, spacing::SPACE_2),
                egui::vec2(CARD_WIDTH - 2.0 * spacing::SPACE_2, CARD_IMAGE_HEIGHT),
            );
            if let Some(tex) = self
                .door_thumbs
                .iter()
                .find(|(id, _)| *id == start.id)
                .map(|(_, t)| t.id())
            {
                painter.image(
                    tex,
                    img_rect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    egui::Color32::WHITE,
                );
            }

            let text_left = rect.min.x + spacing::SPACE_4;
            let wrap = CARD_WIDTH - 2.0 * spacing::SPACE_4;
            let title = painter.layout(
                start.label.to_string(),
                ui_font(),
                chrome::colour(sem.text.primary),
                wrap,
            );
            let title_pos = egui::pos2(text_left, img_rect.max.y + spacing::SPACE_4);
            painter.galley(title_pos, title.clone(), chrome::colour(sem.text.primary));
            let summary = painter.layout(
                start.summary.to_string(),
                egui::TextStyle::Small.resolve(ui.style()),
                chrome::colour(sem.text.muted),
                wrap,
            );
            painter.galley(
                egui::pos2(text_left, title_pos.y + title.size().y + spacing::SPACE_1),
                summary,
                chrome::colour(sem.text.muted),
            );
            // The promise, at the card's foot: one constant, shared with the
            // Protocols section, so a reader comparing the two sections is
            // comparing one sentence with itself.
            painter.galley(
                egui::pos2(text_left, rect.max.y - spacing::SPACE_4 - promise.size().y),
                promise,
                chrome::colour(sem.text.muted),
            );
        }

        self.door_cards.push((start.id, rect));
        // The card is recorded under the pane it fills when it is the one that
        // pane's own empty state would offer — `for_pane` hands an empty
        // pane the FIRST start that fills it, so a second start for the same
        // pane is on the gallery and not on that button.
        if crate::starts::for_pane(start.fills).map(|s| s.id) == Some(start.id) {
            self.affordances.push((PaneKey::new(start.fills), rect));
        }
        if response.clicked() {
            requests.push(Request::Open(start.id));
        }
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

/// The fill under a hovered row of the door's Protocol list, which is the row F2 renames. The
/// door stands on a sheet, so it is the tone a row on a sheet takes under the pointer.
fn door_row_hover(sem: &semantic::Semantic) -> meridian_design::colour::Rgba {
    sem.rows.hover_background
}

#[cfg(test)]
mod tests {
    use super::relative_time;

    /// A hovered row of the door's list shows against the sheet the door stands on, in light and
    /// in dark: the raised tone under it would be no fill at all.
    #[test]
    fn a_hovered_door_row_shows_against_the_sheet() {
        for dark in [false, true] {
            let sem = meridian_design::semantic(dark);
            assert_ne!(
                super::door_row_hover(sem),
                sem.surfaces.raised,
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
