//! The title band: the mark that goes home and opens the menus, the document's
//! name, which opens the Name and Location fields, the ribbon's tabs, Share
//! and Run, the progress readout that stands in Run's place while the Protocol's
//! run or a download that run waits on is under way, and left of Run beside a
//! download that holds no run back, and where the last frame drew each.

use brightfield_protocol::layout::Flow;
use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing};

use crate::design::Mode;
use crate::protocol::ui_font;

use super::places::{name_field_width, place_band_ui, PlaceDrawn, PLACE_GROUND_PAD};
use super::{Filled, MeridianApp, PlaceField, RENAME_PROTOCOL, RUN_PROTOCOL};

/// The mark's side in the title band, where it is the control that goes home.
///
/// One grid row, so the band's height is what decides it and the mark cannot
/// grow the chrome.
const TITLE_MARK_SIDE: f32 = spacing::ROW_GRID;

/// What the title band's home control is called.
///
/// The control draws the mark and no words, so this is its whole name and it
/// reaches a reader as hover text. A stranger reading the first screen has to
/// be able to name every control on it, which is why an icon-only control
/// carries its name here rather than relying on the picture.
pub const HOME_CONTROL_NAME: &str = "Home";

/// The name of the mark where it opens the menus: on a host with no menu bar.
pub const MENUS_CONTROL_NAME: &str = "Menus";

/// What a press on the document's name does, as its hover says beside the key that does the same.
pub const NAME_CONTROL_NAME: &str = "Rename or move";

/// The size the document's name is drawn at in the title band, in the titles' weight.
const TITLE_NAME_SIZE: f32 = 14.0;

/// The family the titles' weight is registered under by the design system's fonts.
const TITLE_NAME_FAMILY: &str = "Inter-SemiBold";

/// What one frame of the top bar was asked to do, and where it put the controls
/// that could ask.
#[derive(Default)]
pub(super) struct TopBar {
    /// Whether the flow toggle was pressed.
    pub(super) toggle_flow: bool,
    /// Whether the Home button was pressed — the return to the front door.
    pub(super) home: bool,
    /// The Home button's rect, when the band drew one — see
    /// [`MeridianApp::home_rect`]. `None` on the front door, which draws no
    /// Home button because it is already home.
    pub(super) home_rect: Option<egui::Rect>,
    /// The band's controls with their names, as drawn: Home by its hover
    /// text, and the flow toggle by its label on a frame that drew it.
    pub(super) controls: Vec<chrome::NamedControl>,
    /// The mark's rect, when the band drew it.
    pub(super) mark_rect: Option<egui::Rect>,
    /// What the menus the mark opens drew, on a host where it opens them.
    pub(super) menu_drawn: Vec<crate::menu_bar::DrawnRow>,
    /// The command chosen from those menus this frame.
    pub(super) menu_choice: Option<&'static str>,
    /// What the Protocol's name and Location fields did, on a frame that drew them: one on which
    /// they are open.
    pub(super) placed: Option<PlaceDrawn>,
    /// Where the document's name was drawn.
    pub(super) name_rect: Option<egui::Rect>,
    /// Whether the name was pressed to open the Name and Location fields.
    pub(super) name_clicked: bool,
    /// Run's rect, on a frame that drew it.
    pub(super) run_rect: Option<egui::Rect>,
    /// Whether Run was taken.
    pub(super) run: bool,
    /// The Share button's rect, on a frame that drew it.
    pub(super) share_rect: Option<egui::Rect>,
    /// Whether the Share button was taken.
    pub(super) share: bool,
    /// The progress readout's rect, on a frame that drew it: in Run's place or left of Run.
    pub(super) activity_rect: Option<egui::Rect>,
    /// Whether the progress readout was clicked.
    pub(super) activity: bool,
    /// Whether the readout's Cancel was pressed while packs download.
    pub(super) download_cancel: bool,
    /// The ribbon tab clicked this frame.
    pub(super) tab_clicked: Option<crate::ribbon::RibbonPick>,
    /// The ribbon tab double-clicked this frame.
    pub(super) tab_double_clicked: bool,
    /// Where the ribbon's tabs were drawn, on a frame that drew them.
    pub(super) tab_rects: Vec<(crate::ribbon::RibbonPick, egui::Rect)>,
    /// What the tabs said and how wide they drew, on a frame that drew them.
    pub(super) tabs_measured: Option<(String, f32)>,
    /// Whether the band had less room than the tabs take, so the last of them was cut.
    pub(super) tabs_cut: bool,
}

/// How wide the top bar's right-hand group would be if it drew: the renderer
/// line when developer diagnostics are on, and the flow toggle when the
/// protocol view supplies one. Either or both may be absent — an absent item
/// counts no width, and a group with nothing in it is not drawn at all.
///
/// Asked *before* the group is drawn, which is the whole point — a
/// right-to-left layout that does not fit overlaps what is already on the bar
/// instead of shrinking, and the thing already on the bar is the only way to
/// reach the other view. See [`MeridianApp::title_band`].
///
/// The one leading item spacing is included because egui inserts it when it
/// places the group, and `available_width` is measured before it exists.
fn right_group_width(ui: &egui::Ui, renderer: Option<&str>, toggle: Option<&str>) -> f32 {
    let spacing = ui.spacing().item_spacing.x;
    let mut wanted = 0.0;
    if let Some(renderer) = renderer {
        let mono = egui::TextStyle::Monospace.resolve(ui.style());
        wanted += spacing + text_width(ui, renderer, mono);
    }
    if let Some(label) = toggle {
        wanted += spacing + text_width(ui, label, ui_font()) + 2.0 * ui.spacing().button_padding.x;
    }
    wanted
}

/// What the title band's Run control says: its key, and why it cannot act when it cannot.
struct TitleRun {
    /// The key `run-protocol` is bound to, as the platform writes it.
    key: Option<String>,
    /// The sentence Run's unmet need declares; `None` while Run can act.
    reason: Option<String>,
    /// Whether this is the window's one filled button: drawn solid, with its key beside it.
    filled: bool,
}

/// One of the band's two commands at its right end, as [`title_command_ui`] draws it.
struct TitleCommand<'a> {
    label: &'a str,
    icon: &'a meridian_egui::icons::Icon,
    /// The id its reason is shown under while it is greyed and pointed at.
    reason_id: &'static str,
}

/// What the title band drew of Run.
struct TitleRunDrawn {
    rect: egui::Rect,
    clicked: bool,
}

/// The button `command` is drawn as in `state`: quiet on the frame, or solid with its key as the
/// window's filled button, and greyed where it cannot act.
fn title_command_button<'a>(
    command: &TitleCommand<'a>,
    state: &'a TitleRun,
) -> meridian_egui::Button<'a> {
    let mut button = meridian_egui::Button::new(command.label).icon(command.icon);
    button = if state.filled {
        button.weight(meridian_egui::Weight::Primary)
    } else {
        button.weight(meridian_egui::Weight::Quiet).on_frame()
    };
    if let (true, Some(key)) = (state.filled, state.key.as_deref()) {
        button = button.keystroke(key);
    }
    if let Some(reason) = state.reason.as_deref() {
        button = button.unavailable(reason);
    }
    button
}

/// The width `button` takes, from a pass that paints and senses nothing.
fn button_width(
    ui: &mut egui::Ui,
    at: egui::Rect,
    salt: &'static str,
    button: meridian_egui::Button<'_>,
) -> f32 {
    let mut sizing = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(salt)
            .max_rect(at)
            .sizing_pass()
            .invisible()
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    meridian_egui::button(&mut sizing, button)
        .response
        .rect
        .width()
}

/// Draw `command` at the right end of `at`. At rest it is quiet on the frame and shows no key:
/// its hover names the key. As the window's filled button it is solid with its key beside it.
/// Where it cannot act it is greyed, and its reason is shown under it while the pointer is on it.
fn title_command_ui(
    ui: &mut egui::Ui,
    at: egui::Rect,
    command: &TitleCommand<'_>,
    state: &TitleRun,
) -> TitleRunDrawn {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(at)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    let drawn = meridian_egui::button(&mut child, title_command_button(command, state));
    match (drawn.pointed_unavailable, state.reason.as_deref()) {
        (Some(anchor), Some(reason)) => {
            let _ = meridian_egui::Popover::show_reason(
                ui.ctx(),
                command.reason_id,
                anchor,
                reason,
                state.key.as_deref(),
            );
        }
        (_, Some(_)) => {}
        (_, None) => {
            let _ = meridian_egui::tooltip_for_action(
                drawn.response.clone(),
                command.label,
                state.key.as_deref(),
            );
        }
    }
    TitleRunDrawn {
        rect: drawn.response.rect,
        clicked: drawn.clicked,
    }
}

/// The font the document's name is drawn in: 14 points in the titles' weight, or the body family
/// at that size on a context the design system's fonts were not installed on.
fn title_name_font(ui: &egui::Ui) -> egui::FontId {
    let semibold = egui::FontFamily::Name(TITLE_NAME_FAMILY.into());
    let family = if ui.fonts(|f| f.families().contains(&semibold)) {
        semibold
    } else {
        egui::FontFamily::Proportional
    };
    egui::FontId::new(TITLE_NAME_SIZE, family)
}

/// What the title band drew of the document's name.
struct TitleNameDrawn {
    rect: egui::Rect,
    /// Whether a press on it asks for the Name and Location fields.
    opens: bool,
}

/// Draw the document's name where the band's cursor stands. With a Protocol to rename (`renames`
/// then holds the key the hover names beside [`NAME_CONTROL_NAME`]) it is a quiet button on the
/// frame; otherwise it is words alone. `open` says the fields it opens are open now, so that the press
/// which closes them, landing on the name, does not open them again.
fn title_name_ui(
    ui: &mut egui::Ui,
    title: &str,
    about: Option<String>,
    renames: Option<Option<&str>>,
    open: bool,
    sem: &meridian_design::semantic::Semantic,
) -> TitleNameDrawn {
    let galley = ui.painter().layout_no_wrap(
        title.to_owned(),
        title_name_font(ui),
        chrome::colour(sem.text.primary),
    );
    let size = egui::vec2(
        galley.size().x + 2.0 * spacing::SPACE_3,
        meridian_design::control::CHROME_MD,
    );
    let sense = if renames.is_some() {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let mut opens = false;
    if renames.is_some() {
        let fill = if response.is_pointer_button_down_on() {
            Some(sem.surfaces.frame_active)
        } else if response.hovered() {
            Some(sem.surfaces.frame_hover)
        } else {
            None
        };
        if let Some(fill) = fill {
            ui.painter()
                .rect_filled(rect, meridian_design::radius::CONTROL, chrome::colour(fill));
        }
        // A press that lands here while the fields are open closes them, as a press anywhere
        // outside them does, and its release is not a second request to open them.
        let closing = egui::Id::new("title-name-press-closes");
        if open && response.is_pointer_button_down_on() {
            ui.data_mut(|d| d.insert_temp(closing, true));
        }
        if response.clicked() {
            let was_closing = ui.data_mut(|d| d.remove_temp::<bool>(closing).unwrap_or(false));
            opens = !open && !was_closing;
        } else if !response.is_pointer_button_down_on() {
            ui.data_mut(|d| d.remove_temp::<bool>(closing));
        }
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), title)
        });
    }
    ui.painter().galley(
        egui::pos2(
            rect.left() + spacing::SPACE_3,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        chrome::colour(sem.text.primary),
    );
    let response = match renames {
        Some(key) => meridian_egui::tooltip_for_action(response, NAME_CONTROL_NAME, key),
        None => response,
    };
    if let Some(about) = about {
        let _ = response.on_hover_text(about);
    }
    TitleNameDrawn { rect, opens }
}

/// Fill the mark's cell with the frame's hover or pressed tone while the pointer is on it.
fn mark_ground(
    ui: &egui::Ui,
    rect: egui::Rect,
    response: &egui::Response,
    sem: &meridian_design::semantic::Semantic,
) {
    let fill = if response.is_pointer_button_down_on() {
        sem.surfaces.frame_active
    } else if response.hovered() {
        sem.surfaces.frame_hover
    } else {
        return;
    };
    ui.painter()
        .rect_filled(rect, meridian_design::radius::CONTROL, chrome::colour(fill));
}

/// What the title band's ribbon tabs say, read before the band draws.
struct TitleTabs {
    /// The tab selected.
    selected: crate::ribbon::RibbonPick,
    /// Whether the ribbon is collapsed to its tabs.
    collapsed: bool,
    /// The contextual tab's name, when the canvas holds something it is named for.
    contextual: Option<String>,
    /// The contextual tab's name without its node, where it names one: what the tab says on a
    /// band too narrow for the whole of it.
    contextual_short: Option<String>,
    /// Each stage tab's key, in [`brightfield_keys::ribbon::Stage::ALL`]'s order, and then the
    /// contextual tab's, where it fires.
    keys: [Option<String>; 5],
    /// Whether each tab's key is shown as a key tip on it.
    key_tips: bool,
}

impl TitleTabs {
    /// These tabs with the contextual tab named for what the canvas holds alone, as `Grid`,
    /// where it also names a node; `None` where it has no node's name to give up.
    fn without_the_node(&self) -> Option<Self> {
        let short = self.contextual_short.clone()?;
        Some(Self {
            selected: self.selected,
            collapsed: self.collapsed,
            contextual: Some(short),
            contextual_short: None,
            keys: self.keys.clone(),
            key_tips: self.key_tips,
        })
    }

    /// What the tabs say, as their width depends on it: the selected tab is drawn heavier.
    fn said(&self) -> String {
        format!(
            "{:?} {} {:?}",
            self.selected, self.collapsed, self.contextual
        )
    }
}

/// What the title band's ribbon tabs drew.
struct TitleTabsDrawn {
    /// Each tab, with its name and where it was drawn.
    tabs: Vec<(crate::ribbon::RibbonPick, String, egui::Rect)>,
    /// The tab clicked.
    clicked: Option<crate::ribbon::RibbonPick>,
    /// Whether a tab was double-clicked.
    double_clicked: bool,
    /// How wide the tabs drew, from the strip's left edge past the last tab.
    width: f32,
}

/// The contextual tab's name: what the canvas holds, then the node, as `Grid · ranking`.
fn contextual_label(context: brightfield_keys::ribbon::Context, node: &str) -> String {
    if node.is_empty() {
        context.label().to_owned()
    } else {
        format!("{} \u{b7} {node}", context.label())
    }
}

/// Draw the ribbon's tabs from `left` in the title band, `width` wide, on the band's foot so the
/// open tab meets the command row beneath it. With `measure` they are laid out in a pass that
/// paints and senses nothing, for the width they take.
fn title_tabs_ui(
    ui: &mut egui::Ui,
    band: egui::Rect,
    left: f32,
    width: f32,
    tabs: &TitleTabs,
    measure: bool,
) -> TitleTabsDrawn {
    use crate::ribbon::RibbonPick;
    use brightfield_keys::ribbon::Stage;
    use meridian_egui::{RibbonTab, RibbonTabs, TabPick};

    let stages: [RibbonTab<'_>; 4] = std::array::from_fn(|i| {
        let tab = RibbonTab::new(Stage::ALL[i].label());
        match &tabs.keys[i] {
            Some(key) => tab.keystroke(key),
            None => tab,
        }
    });
    let selected = match tabs.selected {
        RibbonPick::Stage(stage) => Stage::ALL
            .iter()
            .position(|s| *s == stage)
            .map(TabPick::Stage),
        RibbonPick::Context => tabs.contextual.is_some().then_some(TabPick::Contextual),
    };
    let height = meridian_design::control::CHROME_MD;
    let rect = egui::Rect::from_min_size(
        egui::pos2(left, band.bottom() - height),
        egui::vec2(width, height),
    );
    let builder = egui::UiBuilder::new()
        .max_rect(rect)
        .layout(egui::Layout::left_to_right(egui::Align::Min));
    let mut child = ui.new_child(if measure {
        builder
            .id_salt("ribbon-tabs-measured")
            .sizing_pass()
            .invisible()
    } else {
        builder.id_salt("ribbon-tabs")
    });
    let mut strip = RibbonTabs::new(&stages, selected)
        .collapsed(tabs.collapsed)
        .key_tips(tabs.key_tips);
    if let Some(label) = &tabs.contextual {
        let tab = RibbonTab::new(label);
        strip = strip.contextual(match &tabs.keys[4] {
            Some(key) => tab.keystroke(key),
            None => tab,
        });
    }
    let response = meridian_egui::ribbon_tabs(&mut child, strip);
    let pick_of = |pick: TabPick| match pick {
        TabPick::Stage(i) => RibbonPick::Stage(Stage::ALL[i]),
        TabPick::Contextual => RibbonPick::Context,
    };
    let label_of = |pick: TabPick| match pick {
        TabPick::Stage(i) => Stage::ALL[i].label().to_owned(),
        TabPick::Contextual => tabs.contextual.clone().unwrap_or_default(),
    };
    let end = response
        .rects
        .last()
        .map_or(left, |(_, r)| r.right() + spacing::SPACE_4);
    // The width is measured from the tabs laid out whole; what is recorded is what the strip
    // shows of each, so a tab cut away by a narrow band is neither a control nor an anchor.
    TitleTabsDrawn {
        tabs: response
            .rects
            .iter()
            .filter_map(|(pick, tab)| {
                let shown = tab.intersect(rect);
                shown
                    .is_positive()
                    .then(|| (pick_of(*pick), label_of(*pick), shown))
            })
            .collect(),
        clicked: response.clicked.map(pick_of),
        double_clicked: response.double_clicked.is_some(),
        width: end - left,
    }
}

/// What is under way for the Protocol, which the title band draws where Run stands: a run, or
/// a download. How the last run went is the status band's to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TitleActivity {
    /// A run is under way.
    Running {
        step: Option<String>,
        done: usize,
        total: usize,
    },
    /// Downloaded packs its run reads are downloading: what is under way, and how much of it
    /// has arrived.
    Downloading { label: String, percent: Option<u8> },
}

/// The Cancel the progress readout offers while packs download.
pub const CANCEL_DOWNLOAD_LABEL: &str = "Cancel";

/// What the title band's progress readout drew: where, and what the pointer did to it.
struct ProgressDrawn {
    /// The whole readout, its Cancel included.
    rect: egui::Rect,
    /// The readout but for its Cancel: what a click opens the run log or the downloads from.
    words: egui::Rect,
    /// Whether that part was clicked.
    clicked: bool,
    /// Whether Cancel was pressed.
    cancel: bool,
}

/// What the progress readout offers on hover during a run, and its name among the band's
/// controls: what a click on it does. The status band's run status says the same of its own
/// click.
pub const ACTIVITY_CONTROL_NAME: &str = "Open the run log";

/// What the title band's progress readout says under the pointer while a pack download is under
/// way.
pub const DOWNLOAD_ACTIVITY_CONTROL_NAME: &str = "Open Downloaded assets";

/// The status band's run status's words before any run.
pub const NOT_RUN_YET: &str = "Not run yet";

/// What the loading cue beside a run's count is named for a screen reader.
const RUNNING_CUE_LABEL: &str = "Running";

/// How many steps of a run are done, as the readout writes it: "3 of 7".
fn run_count_words(done: usize, total: usize) -> String {
    format!("{done} of {total}")
}

/// How much of itself the progress readout draws, by the room the band has for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Readout {
    /// The cue, the step's name or the download's label, the count or share, and Cancel.
    Full,
    /// The cue, the count or share, and Cancel.
    Short,
    /// The cue alone.
    Cue,
}

/// The widths the readout takes drawn in full, short, and as its cue alone.
#[derive(Clone, Copy, Debug)]
struct ReadoutWidths {
    full: f32,
    short: f32,
    cue: f32,
}

/// The most of the readout that fits. It is drawn in full where the stage tabs keep their room
/// beside it (`beside_tabs`). Short of that it gives up its words before the tabs are cut
/// further, and it never takes room from the name or from Share (`least` is what those two
/// leave): it is drawn short, then as its cue, then not at all.
fn readout_that_fits(widths: ReadoutWidths, beside_tabs: f32, least: f32) -> Option<Readout> {
    if widths.full <= beside_tabs {
        Some(Readout::Full)
    } else if widths.short <= least {
        Some(Readout::Short)
    } else if widths.cue <= least {
        Some(Readout::Cue)
    } else {
        None
    }
}

/// The Cancel button the readout draws beside a download.
fn cancel_download_button() -> meridian_egui::Button<'static> {
    meridian_egui::Button::new(CANCEL_DOWNLOAD_LABEL)
        .weight(meridian_egui::Weight::Quiet)
        .on_frame()
        .dense()
}

/// The room the band has for the progress readout: `beside_tabs` with the stage tabs whole, and
/// `least` with the name and Share kept and the tabs given up.
#[derive(Clone, Copy, Debug)]
struct ReadoutRoom {
    beside_tabs: f32,
    least: f32,
}

/// Draw the progress readout at the right end of `at`: the loading
/// cue, then for a run the step's name, when the stream gives one, and how many steps are done
/// of how many; for a download its label, how much has arrived, and Cancel. `hover` is what a
/// click on it does.
///
/// It is laid out from `at`'s right edge, which is the band's right end where it stands in
/// Run's place and Run's left edge where Run is drawn too, so its right end stays put and its
/// left edge moves as its words change. A download's words are given the width they take at 100%, so the
/// readout does not move as the download goes on.
///
/// On a narrow window it gives way ([`readout_that_fits`]): first to the cue and the count or
/// share, then to the cue, and where even that has no room it is not drawn, which keeps it off
/// the name and Share.
fn title_progress_ui(
    ui: &mut egui::Ui,
    at: egui::Rect,
    activity: &TitleActivity,
    hover: &'static str,
    room: ReadoutRoom,
    sem: &meridian_design::semantic::Semantic,
) -> Option<ProgressDrawn> {
    let gap = spacing::SPACE_3;
    let cue_width = meridian_design::control::ICON_MD;
    let width_of = |ui: &egui::Ui, text: &str| text_width(ui, text, ui_font());
    // What each form says, and the width its words are given.
    let (cue_label, full, short, cancel_width) = match activity {
        TitleActivity::Downloading { label, percent } => {
            let cancel = button_width(ui, at, "title-cancel-sizing", cancel_download_button());
            let full = (
                match percent {
                    Some(pct) => format!("{label} \u{b7} {pct}%"),
                    None => label.clone(),
                },
                width_of(ui, &format!("{label} \u{b7} 100%")),
            );
            let short = percent.map(|pct| (format!("{pct}%"), width_of(ui, "100%")));
            (label.as_str(), vec![full], short, Some(cancel))
        }
        TitleActivity::Running { step, done, total } => {
            let count = run_count_words(*done, *total);
            let count = (count.clone(), width_of(ui, &count));
            // Laid out from the right, so the count is added before the step's name.
            let mut full = vec![count.clone()];
            if let Some(step) = step {
                full.push((step.clone(), width_of(ui, step)));
            }
            (RUNNING_CUE_LABEL, full, Some(count), None)
        }
    };
    let trailing = cancel_width.map_or(0.0, |w| w + gap);
    let said_width = |parts: &[(String, f32)]| parts.iter().map(|(_, w)| w + gap).sum::<f32>();
    let widths = ReadoutWidths {
        full: cue_width + said_width(&full) + trailing,
        short: cue_width + short.as_ref().map_or(0.0, |(_, w)| w + gap) + trailing,
        cue: cue_width,
    };
    let level = readout_that_fits(widths, room.beside_tabs, room.least)?;
    let parts = match level {
        Readout::Full => full,
        Readout::Short => short.into_iter().collect(),
        Readout::Cue => Vec::new(),
    };

    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("title-progress")
            .max_rect(at)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    child.spacing_mut().item_spacing.x = gap;
    // Laid out from the right, so what stands last is added first.
    let cancel = (level != Readout::Cue && cancel_width.is_some()).then(|| {
        let button = meridian_egui::button(&mut child, cancel_download_button());
        (button.response.rect, button.clicked)
    });
    let primary = parts.len() > 1;
    let mut said_right = None;
    for (i, (text, width)) in parts.into_iter().enumerate() {
        // A step's name, the second part of a run's words, is the one drawn in primary ink.
        let ink = if primary && i == 1 {
            sem.text.primary
        } else {
            sem.text.secondary
        };
        let drawn = child
            .allocate_ui_with_layout(
                egui::vec2(width, at.height()),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_min_width(width);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(text)
                                .font(ui_font())
                                .color(chrome::colour(ink)),
                        )
                        .extend()
                        .selectable(false),
                    )
                },
            )
            .response
            .rect;
        said_right.get_or_insert(drawn.right());
    }
    let cue = meridian_egui::loading(
        &mut child,
        meridian_egui::Loading::new(cue_label)
            .mark_only()
            .still(crate::appearance::reduce_motion()),
    )
    .rect;
    let said = egui::Rect::from_min_max(
        egui::pos2(cue.left(), at.top()),
        egui::pos2(said_right.unwrap_or(cue.right()), at.bottom()),
    );
    // Sensed over the cue and the words together, once both are drawn.
    let response = ui
        .interact(
            said,
            ui.id().with("title-progress-words"),
            egui::Sense::click(),
        )
        .on_hover_text(hover);
    let (rect, cancelled) = match cancel {
        Some((button, clicked)) => (said.union(button), clicked),
        None => (said, false),
    };
    Some(ProgressDrawn {
        rect,
        words: said,
        clicked: response.clicked(),
        cancel: cancelled,
    })
}

/// The width `text` lays out to in `font`, unwrapped.
fn text_width(ui: &egui::Ui, text: &str, font: egui::FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font, egui::Color32::PLACEHOLDER)
        .size()
        .x
}

/// The words on the title band's Run control while it is not the filled button.
pub const RUN_LABEL: &str = "Run";

/// The words on Run as the filled button: how many steps it is there to run.
fn run_label(owed: Option<usize>) -> std::borrow::Cow<'static, str> {
    match owed {
        None | Some(0) => RUN_LABEL.into(),
        Some(1) => "Run 1 step".into(),
        Some(n) => format!("Run {n} steps").into(),
    }
}

impl MeridianApp {
    /// The rect the top bar's Home button occupied in the last frame this
    /// window drew, or `None` on a frame it drew none — the front door draws
    /// no Home button, because it is already home. Recorded and read back for
    /// the reason [`MeridianApp::region_rect`] is: the test that proves Home
    /// is reachable has to click it where it was actually laid out.
    #[must_use]
    pub fn home_rect(&self) -> Option<egui::Rect> {
        self.home_button
    }

    /// Where the title band drew the mark on the last frame, when it drew it.
    #[must_use]
    pub fn mark_rect(&self) -> Option<egui::Rect> {
        self.mark_rect
    }

    /// What the menus the mark opens drew on the last frame: each menu's title
    /// row while the mark's popup is open, and the commands of an open menu.
    #[must_use]
    pub fn mark_menu_drawn(&self) -> &[crate::menu_bar::DrawnRow] {
        &self.mark_menu_drawn
    }

    /// The title band: the way back to the front door, the subject, and what
    /// this is being rendered by.
    ///
    /// Returns what the band's controls were asked to do rather than doing it:
    /// this runs inside the band's own panel closure, and acting on a control
    /// mid-frame would leave the regions below drawing a state the band above
    /// has already stopped describing.
    ///
    /// **No view switcher.** The pair of plain `selectable_label`s this band
    /// carried modelled the protocol as a peer of the chart, and the protocol
    /// is the container the chart sits inside — it is the navigator rail, and
    /// its toggle is `toggle-outline-rail` off the keyboard registry rather
    /// than a control invented here. There is nothing left for such a control
    /// to switch: one window, one tile tree, one arrangement.
    ///
    /// **The right-hand group is dropped rather than allowed to spill.** A
    /// right-to-left layout draws from the window's right edge leftwards and
    /// does not stop at the cursor the left-hand content left behind, so on a
    /// narrow window the renderer line lands on top of the Home button. egui
    /// gives a click to the last widget drawn over a point, so Home would go
    /// on drawing, go on recording a rect, and stop working.
    /// [`right_group_width`] asks what the group needs before any of it is
    /// drawn.
    ///
    /// [`Verb`]: brightfield_workbench::Verb
    pub(super) fn title_band(&mut self, ui: &mut egui::Ui) -> TopBar {
        let sem = semantic(self.mode.is_dark());
        let graph_on_canvas = self.graph_on_canvas();
        // Read everything the band says before drawing it, so the closure
        // below borrows no more of `self` than the state it writes.
        let title = self.title();
        // Where the document came from, offered on the name's hover: the
        // band names the panel or the chart, and its file is what the name
        // leaves out.
        let title_about = self.document_source_about();
        let flow = self.protocol.doc.model.flow();
        let theme = match self.mode {
            Mode::Light => "light",
            Mode::Dark => "dark",
        };
        // The Home button belongs in the always-drawn left group, not the
        // right-to-left group that is dropped on a narrow window — a return
        // to the front door that vanishes when the window is small is a return
        // you cannot rely on. It shows only off the door: on the door there is
        // nothing to return from, and `open_home` would no-op anyway.
        let door = self.front_door_is_live();

        let mut bar = TopBar::default();
        let home_key = self.home_binding;
        let mark = self.mark.clone();
        // On a host with no menu bar the mark opens the menus, on the front
        // door too, and Home is the File menu's item and its key.
        let opens_menus = self.menu_host == crate::menu_bar::MenuHost::Mark;
        // The menus read the rows the last frame published, while they are
        // open; a command chosen from a row a frame old is judged again as it
        // is taken off the queue.
        let menu_state = self.menu_state.clone();
        // The open Protocol's name and the folder it is kept in, each a field the band opens for
        // typing: a rename and a move, both kept at once. The front door has no Protocol open.
        let place = if door { None } else { self.open_protocol_dir() };
        let mut edit = self.place_edit.take().filter(|_| place.is_some());
        let mode = self.mode;
        // Run, on every Protocol: greyed with its declared sentence where it cannot act, so the
        // control is in the same place whatever the window holds.
        let run = (!door).then(|| TitleRun {
            key: self.run_binding.map(|token| {
                brightfield_keys::keys_label(token, brightfield_keys::KeyPlatform::host())
            }),
            reason: match self.availability_of(RUN_PROTOCOL) {
                Some(brightfield_keys::Availability::Missing(reason)) => Some(reason),
                _ => None,
            },
            filled: self.filled_button() == Filled::Run,
        });
        let run_says = run_label(
            run.as_ref()
                .filter(|run| run.filled)
                .map(|_| self.steps_owed()),
        );
        // Share, beside Run on every Protocol, opening the Share menu below it.
        let share = (!door).then(|| TitleRun {
            key: self.keycap_of(crate::share_menu::SHARE),
            reason: match self.availability_of(crate::share_menu::SHARE) {
                Some(brightfield_keys::Availability::Missing(reason)) => Some(reason),
                _ => None,
            },
            filled: self.filled_button() == Filled::Share,
        });
        // The band tells of a run or a download while one is under way, where Run stands. At
        // rest it says nothing of the last run, which is the status band's to tell.
        let activity = if door { None } else { self.activity() };
        let in_runs_place = activity.is_some() && self.progress_takes_runs_place();
        // The name opens the fields wherever F2 would: over a Protocol with a folder to rename,
        // while the command can act.
        let renames = (place.is_some()
            && matches!(
                self.availability_of(RENAME_PROTOCOL),
                Some(brightfield_keys::Availability::Available)
            ))
        .then(|| self.keycap_of(RENAME_PROTOCOL));
        // The fields are drawn only while one of them is open.
        let place = place.filter(|_| edit.is_some());
        // The ribbon's tabs, after the name, on every Protocol: the front door draws no ribbon.
        let context = self.ribbon_context();
        let tabs = (!door).then(|| TitleTabs {
            selected: self.ribbon.selected,
            collapsed: self.ribbon.collapsed,
            contextual: context
                .as_ref()
                .map(|(context, node)| contextual_label(*context, node)),
            contextual_short: context
                .as_ref()
                .filter(|(_, node)| !node.is_empty())
                .map(|(context, _)| context.label().to_owned()),
            keys: [
                brightfield_keys::ribbon::SHOW_CONNECT_TAB,
                brightfield_keys::ribbon::SHOW_SHAPE_TAB,
                brightfield_keys::ribbon::SHOW_MODEL_TAB,
                brightfield_keys::ribbon::SHOW_PUBLISH_TAB,
                brightfield_keys::ribbon::SHOW_CONTEXT_TAB,
            ]
            .map(|verb| self.keycap_of(verb)),
            key_tips: self.key_tips,
        });
        // The width the tabs drew at while they said what they say now; for tabs not yet
        // drawn, the room the band has, so they are measured.
        let tabs_width = self
            .ribbon_tabs_width
            .as_ref()
            .filter(|(said, _)| tabs.as_ref().is_some_and(|t| t.said() == *said))
            .map(|(_, width)| *width);
        let band = ui.max_rect();
        ui.horizontal_centered(|ui| {
            // On macOS the window's close, minimise and zoom buttons sit over this corner.
            let inset = crate::title_band::controls_inset();
            if inset > 0.0 {
                ui.add_space(inset);
            }
            let lead = ui.cursor().left();
            // The mark is the route home, and off the door it is the whole of
            // what stands left of the title. The word *Meridian* used to lead
            // the band and was spending the first thing a reader's eye lands
            // on to name the application it is already looking at; the mark
            // says the same thing in a quarter of the width and takes the
            // click as well. Hugh's look of 2026-09-05.
            if opens_menus {
                let (rect, response) = ui.allocate_exact_size(
                    egui::vec2(TITLE_MARK_SIDE, TITLE_MARK_SIDE),
                    egui::Sense::click(),
                );
                let ink = if response.hovered() {
                    sem.text.primary
                } else {
                    sem.text.secondary
                };
                mark_ground(ui, rect, &response, sem);
                crate::brand::paint(ui.painter(), mark.as_ref(), rect, chrome::colour(ink));
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        ui.is_enabled(),
                        MENUS_CONTROL_NAME,
                    )
                });
                bar.mark_rect = Some(rect);
                bar.controls
                    .push(chrome::NamedControl::hovered(rect, MENUS_CONTROL_NAME));
                let (menu_drawn, menu_choice) = (&mut bar.menu_drawn, &mut bar.menu_choice);
                egui::Popup::menu(&response).show(|ui| {
                    *menu_choice = crate::menu_bar::show_menus(
                        ui,
                        &brightfield_keys::menu_bar(),
                        &menu_state.rows(),
                        brightfield_keys::KeyPlatform::Other,
                        menu_drawn,
                    );
                });
                response.on_hover_text(MENUS_CONTROL_NAME);
                ui.add_space(spacing::SPACE_4);
            } else if !door {
                let (rect, response) = ui.allocate_exact_size(
                    egui::vec2(TITLE_MARK_SIDE, TITLE_MARK_SIDE),
                    egui::Sense::click(),
                );
                let ink = if response.hovered() {
                    sem.text.primary
                } else {
                    sem.text.secondary
                };
                mark_ground(ui, rect, &response, sem);
                crate::brand::paint(ui.painter(), mark.as_ref(), rect, chrome::colour(ink));
                // The name reaches a reader through hover text and through the
                // accessibility tree, because the control has no words of its
                // own for either to read off.
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        ui.is_enabled(),
                        HOME_CONTROL_NAME,
                    )
                });
                let response = response.on_hover_text(match home_key {
                    Some(key) => format!("{HOME_CONTROL_NAME}  {key}"),
                    None => HOME_CONTROL_NAME.to_string(),
                });
                bar.home_rect = Some(rect);
                bar.mark_rect = Some(rect);
                bar.controls
                    .push(chrome::NamedControl::hovered(rect, HOME_CONTROL_NAME));
                if response.clicked() {
                    bar.home = true;
                }
                ui.add_space(spacing::SPACE_4);
            }
            let name = title_name_ui(
                ui,
                &title,
                title_about,
                renames.as_ref().map(Option::as_deref),
                place.is_some(),
                sem,
            );
            bar.name_rect = Some(name.rect);
            bar.name_clicked = name.opens;
            if renames.is_some() {
                bar.controls
                    .push(chrome::NamedControl::labelled(name.rect, title.clone()));
            }
            let name = name.rect;
            // The renderer line is a developer diagnostic — a stranger's first
            // launch should not read "egui · Vello · wgpu 29". It appears only
            // under the devtools flag; the flow toggle is a real affordance and
            // draws whenever the graph itself is on the canvas.
            let renderer =
                crate::devtools::enabled().then(|| format!("egui · Vello · wgpu 29  —  {theme}"));
            // The Steps sheet covers the graph, so there is nothing to flip.
            let flips = graph_on_canvas && !self.protocol.doc.model.show_sheet();
            let toggle = flips.then(|| match flow {
                Flow::Vertical => ("flow: vertical".to_string(), "horizontal"),
                Flow::Horizontal => ("flow: horizontal".to_string(), "vertical"),
            });
            // Run stands at the band's right end, drawn first so everything else is laid out
            // against its left edge and none of it covers it. While its run, or a download
            // that run waits on, is under way the progress readout stands there in its place,
            // and Run is not drawn until the run ends. A download that holds no run back
            // leaves Run where it is, and its readout stands left of it.
            let mut right = ui.max_rect().right();
            if let Some(run) = run.as_ref().filter(|_| !in_runs_place) {
                let command = TitleCommand {
                    label: &run_says,
                    icon: &meridian_egui::icons::PLAYER_PLAY,
                    reason_id: "title-run-reason",
                };
                let drawn = title_command_ui(ui, band, &command, run);
                bar.run_rect = Some(drawn.rect);
                bar.run = drawn.clicked;
                bar.controls.push(chrome::NamedControl::labelled(
                    drawn.rect,
                    run_says.to_string(),
                ));
                right = drawn.rect.left() - spacing::SPACE_4;
            }
            let share_command = TitleCommand {
                label: crate::share_menu::SHARE_LABEL,
                icon: &meridian_egui::icons::UPLOAD,
                reason_id: "title-share-reason",
            };
            if let Some(activity) = &activity {
                let control_name = if matches!(activity, TitleActivity::Downloading { .. }) {
                    DOWNLOAD_ACTIVITY_CONTROL_NAME
                } else {
                    ACTIVITY_CONTROL_NAME
                };
                let at = egui::Rect::from_min_max(band.min, egui::pos2(right, band.bottom()));
                // The name and Share keep their room, and the readout has what they leave;
                // it is drawn in full only where the tabs are whole beside it.
                let share_room = share.as_ref().map_or(0.0, |share| {
                    let button = title_command_button(&share_command, share);
                    button_width(ui, band, "title-share-sizing", button) + spacing::SPACE_4
                });
                let least = right - (name.right() + spacing::SPACE_6) - share_room;
                let room = ReadoutRoom {
                    beside_tabs: least - tabs_width.map_or(0.0, |w| w + spacing::SPACE_4),
                    least,
                };
                if let Some(drawn) = title_progress_ui(ui, at, activity, control_name, room, sem) {
                    bar.activity_rect = Some(drawn.rect);
                    bar.download_cancel = drawn.cancel;
                    bar.activity = drawn.clicked && !drawn.cancel;
                    bar.controls
                        .push(chrome::NamedControl::hovered(drawn.words, control_name));
                    if drawn.rect != drawn.words {
                        bar.controls.push(chrome::NamedControl::labelled(
                            egui::Rect::from_min_max(
                                egui::pos2(drawn.words.right(), drawn.rect.top()),
                                drawn.rect.max,
                            ),
                            CANCEL_DOWNLOAD_LABEL,
                        ));
                    }
                    right = drawn.rect.left() - spacing::SPACE_4;
                }
            }
            // Share stands just left of Run, or of the readout, laid out against its left
            // edge as Run is against the band's right end.
            if let Some(share) = &share {
                let at = egui::Rect::from_min_max(band.min, egui::pos2(right, band.bottom()));
                let command = &share_command;
                let drawn = title_command_ui(ui, at, command, share);
                bar.share_rect = Some(drawn.rect);
                bar.share = drawn.clicked;
                bar.controls.push(chrome::NamedControl::labelled(
                    drawn.rect,
                    crate::share_menu::SHARE_LABEL,
                ));
                right = drawn.rect.left() - spacing::SPACE_4;
            }
            // While the fields are open the Protocol's name field keeps its room: on a narrow
            // window the right-hand group gives way before it and the tabs are cut before it
            // goes. The Location field gives way first.
            let name_width = place.as_deref().map_or(0.0, |dir| {
                let editing = edit.as_ref().is_some_and(|e| e.field == PlaceField::Name);
                name_field_width(ui, dir, editing) + 2.0 * PLACE_GROUND_PAD
            });
            let keep = if place.is_some() {
                name_width + spacing::SPACE_6
            } else {
                0.0
            };
            // The tabs follow the name, short of Run: a tab cut at Run's edge takes no pointer.
            // Everything else the band draws is laid out from their right end.
            let mut lead_end = name.right();
            if let Some(tabs) = &tabs {
                let left = name.right() + spacing::SPACE_6;
                let room = (right - left - keep).max(0.0);
                // On a band too narrow for the tabs the contextual tab gives up its node's
                // name, which the pane's header says too, before any tab is cut. The width
                // kept is still the whole tabs', so they come back whole when there is room.
                let short = if tabs_width.is_some_and(|w| w > room) {
                    tabs.without_the_node()
                } else {
                    None
                };
                // The shorter tabs are given the width they take and no more, so the rule
                // under them ends where they do.
                let width = match &short {
                    Some(short) => title_tabs_ui(ui, band, left, room, short, true)
                        .width
                        .min(room),
                    None => tabs_width.map_or(room, |w| w.min(room)),
                };
                let shown = short.as_ref().unwrap_or(tabs);
                let drawn = title_tabs_ui(ui, band, left, width, shown, false);
                for (_, label, rect) in &drawn.tabs {
                    bar.controls
                        .push(chrome::NamedControl::labelled(*rect, label.clone()));
                }
                bar.tab_rects = drawn
                    .tabs
                    .iter()
                    .map(|(pick, _, rect)| (*pick, *rect))
                    .collect();
                bar.tab_clicked = drawn.clicked;
                bar.tab_double_clicked = drawn.double_clicked;
                bar.tabs_measured = match &short {
                    Some(_) => tabs_width.map(|w| (tabs.said(), w)),
                    None => Some((tabs.said(), drawn.width)),
                };
                bar.tabs_cut = drawn.width > room + 0.5;
                lead_end = left + drawn.width.min(room);
            }
            let wanted = right_group_width(
                ui,
                renderer.as_deref(),
                toggle.as_ref().map(|(t, _)| t.as_str()),
            );
            // The right-hand group draws only when what stands after the tabs still leaves the
            // Protocol's name field its kept width and the gap on either side.
            let end_with_group = right - (wanted + spacing::SPACE_6);
            let group = (renderer.is_some() || toggle.is_some())
                && if place.is_some() {
                    end_with_group - (lead_end + spacing::SPACE_6) >= name_width
                } else {
                    right - lead_end >= wanted
                };
            // The open fields stand left of Share, and of the right-hand group when that is
            // drawn.
            let end = if group { end_with_group } else { right };
            let mut stretch_end = end;
            if let Some(dir) = place.as_deref() {
                let area = egui::Rect::from_min_max(
                    egui::pos2(lead_end + spacing::SPACE_6, band.top()),
                    egui::pos2(end, band.bottom()),
                );
                let placed = place_band_ui(ui, area, dir, &mut edit, mode);
                if let Some(left) = [placed.rects.0, placed.rects.1]
                    .into_iter()
                    .flatten()
                    .map(|r| r.left())
                    .reduce(f32::min)
                {
                    stretch_end = left - spacing::SPACE_4;
                }
                bar.placed = Some(placed);
            }
            // On macOS, where the band stands in for the title bar, what no control took moves
            // the window and zooms it: the corner left of the mark, and the stretch between the
            // name and the band's right end. Sensed once the controls beside it are drawn, so
            // none of them is covered.
            crate::title_band::drag_and_zoom(
                ui,
                "corner",
                egui::Rect::from_min_max(
                    egui::pos2(band.left(), band.top()),
                    egui::pos2(lead, band.bottom()),
                ),
            );
            crate::title_band::drag_and_zoom(
                ui,
                "stretch",
                egui::Rect::from_min_max(
                    egui::pos2(lead_end + spacing::SPACE_2, band.top()),
                    egui::pos2(stretch_end, band.bottom()),
                ),
            );
            if group {
                let at = egui::Rect::from_min_max(
                    egui::pos2(right - wanted, band.top()),
                    egui::pos2(right, band.bottom()),
                );
                let mut ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(at)
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                );
                let ui = &mut ui;
                {
                    if let Some(renderer) = renderer {
                        ui.label(
                            egui::RichText::new(renderer)
                                .monospace()
                                .color(chrome::colour(sem.text.muted)),
                        );
                    }
                    if let Some((label, next)) = toggle {
                        let response = ui
                            .button(egui::RichText::new(&label).font(ui_font()))
                            .on_hover_text(format!("Switch to {next} flow (T)"));
                        bar.toggle_flow = response.clicked();
                        bar.controls
                            .push(chrome::NamedControl::labelled(response.rect, label));
                    }
                }
            }
        });
        self.place_edit = edit;
        bar
    }

    /// Where the title band drew Run on the last frame: `None` on the front door, which has no
    /// Protocol to run, and while the progress readout stands in Run's place
    /// ([`Self::activity_area_rect`]): through the Protocol's own run, and through a download
    /// that run waits on.
    #[must_use]
    pub fn run_control_rect(&self) -> Option<egui::Rect> {
        self.run_rect
    }

    /// Where the title band drew the document's name on the last frame.
    #[must_use]
    pub fn title_name_rect(&self) -> Option<egui::Rect> {
        self.name_rect
    }

    /// Where the title band drew the Share button on the last frame: `None` on the front door,
    /// which has no Protocol to share.
    #[must_use]
    pub fn share_control_rect(&self) -> Option<egui::Rect> {
        self.share_rect
    }

    /// Where the title band drew the progress readout on the last frame, in Run's place or left
    /// of Run: `None` while no run and no download is under way, on the front door, and on a
    /// band with no room for the readout's cue.
    #[must_use]
    pub fn activity_area_rect(&self) -> Option<egui::Rect> {
        self.activity_rect
    }

    /// What is under way: the Protocol's run, a download of the packs a run reads, or a
    /// download started from the Downloaded assets sheet; `None` at rest. The title band draws
    /// the first two where Run stands ([`Self::progress_takes_runs_place`]), and the last
    /// beside Run unless a run of this Protocol waits on it, when it stands in Run's place too.
    pub(super) fn activity(&self) -> Option<TitleActivity> {
        if let Some(download) = self.held_protocol_asset_download() {
            return Some(TitleActivity::Downloading {
                label: download.label(),
                percent: download.percent(),
            });
        }
        if let Some(progress) = self.run_progress() {
            return Some(TitleActivity::Running {
                step: progress.running,
                done: progress.done,
                total: progress.total,
            });
        }
        self.sheet_transfer_progress()
            .map(|download| TitleActivity::Downloading {
                label: download.label(),
                percent: download.percent(),
            })
    }

    /// Whether what is under way stands in Run's place: the Protocol's own run, or a download
    /// its pending run waits on, which a transfer started from the Downloaded assets sheet is
    /// once a run of this Protocol waits for its pack. Such a transfer with no run waiting on
    /// it holds no run back, so Run stays drawn beside its readout and can be taken.
    fn progress_takes_runs_place(&self) -> bool {
        self.held_protocol_asset_download().is_some()
            || self.run_waits_on_sheet_download()
            || self.run_progress().is_some()
    }

    /// What the title band's name offers on hover: where the document came
    /// from. A panel open from its tile names its file; a chart composed from
    /// a spec file names that file, without its folder, so a picture of the
    /// window does not depend on the machine that drew it.
    #[must_use]
    pub fn document_source_about(&self) -> Option<String> {
        self.open_tile_file()
            .map(|file| crate::panel_tiles::panel_about(&file))
            .or_else(|| {
                self.charts
                    .doc
                    .spec_path
                    .as_ref()
                    .and_then(|path| path.file_name())
                    .map(|name| name.to_string_lossy().into_owned())
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{readout_that_fits, Readout, ReadoutWidths};

    const WIDTHS: ReadoutWidths = ReadoutWidths {
        full: 300.0,
        short: 120.0,
        cue: 16.0,
    };

    #[test]
    fn the_readout_is_whole_where_the_tabs_are_whole_beside_it() {
        assert_eq!(readout_that_fits(WIDTHS, 300.0, 600.0), Some(Readout::Full));
    }

    #[test]
    fn the_readout_gives_up_its_words_before_the_tabs_are_cut() {
        assert_eq!(
            readout_that_fits(WIDTHS, 299.0, 600.0),
            Some(Readout::Short)
        );
    }

    #[test]
    fn the_readout_is_its_cue_where_the_name_and_share_leave_no_more() {
        assert_eq!(readout_that_fits(WIDTHS, -80.0, 119.0), Some(Readout::Cue));
        assert_eq!(readout_that_fits(WIDTHS, -80.0, 16.0), Some(Readout::Cue));
    }

    #[test]
    fn the_readout_is_not_drawn_over_the_name_or_share() {
        assert_eq!(readout_that_fits(WIDTHS, -80.0, 15.0), None);
    }
}
