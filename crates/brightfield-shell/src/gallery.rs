//! The in-app design gallery: the one surface where the whole component
//! vocabulary is visible at once, inside the real window.
//!
//! # Why a pane and not a separate binary
//!
//! A gallery in its own binary drifts: it applies the theme the day it is
//! written and stops tracking the app the day after, so what it shows is a
//! memory of the product rather than the product. This gallery is an
//! [`Item`] on the workbench contract, drawn by the same shell, under the
//! same `theme::apply`, on the same frame loop as every working pane — it
//! *cannot* disagree with the app about what a primitive looks like, because
//! it is the app.
//!
//! # The contract
//!
//! - [`Component`] is a **two-method trait**: [`Component::info`] declares
//!   identity, status and the conformance contract; [`Component::ui`] draws
//!   one live specimen. Nothing else — a wider trait is where per-component
//!   snowflakes would creep back in.
//! - [`ComponentStatus`] makes unfinished coverage *visible*: a primitive the
//!   gallery cannot yet gate is listed as [`ComponentStatus::Draft`] with its
//!   status pill on show, never silently absent. (The same honesty device the
//!   conformance corpus uses for pending layers.)
//! - Registration is the explicit [`catalog`] function plus a source-grep
//!   completeness test in `tests/gallery_gate.rs` — **not** link-time
//!   inventory collection, which a linker may strip, and which the grep gate
//!   would still be needed to keep honest anyway.
//!
//! # Two enumerations, not one
//!
//! [`catalog`] lists the **widgets** — the things drawn *inside* a region.
//! [`region_catalog`] lists the **regions** — the boxes the window lays out,
//! read straight from `brightfield_workbench::arrangement` rather than
//! written again here.
//!
//! They are separate lists because they are gated differently and counted
//! differently. The per-primitive gate below is a widget's gate: a region has
//! no probe to resolve, no keyboard actuation and no ladder rung, and the cap
//! on how many primitives this product carries counts widgets. What a region
//! is held to instead is that it *has a style at all* — the frame it
//! declares — and where that is checked is `tests/region_gate.rs` and the
//! arrangement's own audit.
//!
//! What they share is the honesty device. A region whose frame is not
//! declared yet is listed with [`ComponentStatus::Draft`] on show, exactly as
//! a primitive the gate cannot hold yet is — never silently absent from the
//! surface meant to show everything.
//! `every_region_is_drawn_in_the_gallery_with_what_frames_it` draws one that
//! has no frame and reads its pill back off the frame, which is where that
//! claim is held.
//!
//! # The dev flag
//!
//! The gallery tab joins the chart view's registry only when
//! [`GALLERY_VAR`] is set (any value but `0`). The pane's id is *always*
//! published ([`crate::app::publish_item_ids`]), so a layout saved with the
//! flag on still loads with it off — the tile falls back to the orphan-pane
//! treatment rather than poisoning the file. A layout saved *before* the flag
//! existed simply has no gallery tile; relocate `BRIGHTFIELD_CONFIG_DIR` (or
//! remove the layout file) to see the default arrangement with the tab.
//!
//! # The per-primitive gate (held in `tests/gallery_gate.rs`)
//!
//! Every gated ([`ComponentStatus::gated`]) component must:
//! 1. resolve by **role and label** — an unlabelled primitive is untestable
//!    and screen-reader-invisible at once;
//! 2. **actuate from the keyboard** with no pointer event, when it is
//!    interactive, proven by an evidence label that appears only after;
//! 3. measure a height that equals a **named ladder value** — a
//!    `meridian_design::spacing` row rung, or a `meridian_design::control`
//!    height, each of which is bound to a row rung by construction
//!    (`control::binding`: control + 2·pad = row) — or carry written prose
//!    for why its height is intrinsic;
//! 4. stay **token-clean** — this file lives in `src/`, so the crate's
//!    token-discipline grep (`tests/token_discipline.rs`) covers every line
//!    of it with no opt-in;
//! 5. carry **two goldens**, light and dark, at the `kittest.toml` floor.

use brightfield_keys::ribbon::{Context as RibbonContext, Stage};
use brightfield_keys::{Altitude, BindingContext, Frecency};
use brightfield_workbench::arrangement::{self, Collapse, Extent, Region};
use brightfield_workbench::registry::Slot;
use brightfield_workbench::{
    chrome, EmptyState, HideAffordance, Icon as ItemIcon, Item, ItemCtx, ItemId, ItemSpec,
    StatusEntry, StatusSide, Subject, Tone, ToolbarEntry, Verb,
};
use meridian_design::semantic::{semantic, Role};
use meridian_egui::{
    align, button, distribution_bar, icons, key_chip, key_tip, list_row, menu_item, menu_separator,
    overlay_frame, query_line, ribbon_row, ribbon_tabs, run_status, section,
    segmented::{segmented, Segmented, SegmentedOption},
    step_mark, step_row, teaching_message, tooltip_for_action, vertical_tab, widgets, Anchor, Bars,
    Button, DistributionBar, Fold, Gutter, ListRow, MenuItem, MeridianUi, ModalChrome, ModalLayer,
    Notification, NotificationId, NotificationLayer, Picker, Popover, RibbonRow, RibbonTab,
    RibbonTabs, RowHeight, RunStatus, Section, Severity, StepEntry, StepMark, StepRow, TabPick,
    Timeline, Toast, ToastLayer, VerticalTab, Weight, PROMPT_GLYPH,
};

use crate::app::ChartDoc;
use crate::design::{to_color32, Mode};
use crate::overlays::CommandPalette;

// ---------------------------------------------------------------------------
// The dev flag
// ---------------------------------------------------------------------------

/// The environment variable that adds the gallery tab to the chart view.
pub const GALLERY_VAR: &str = "BRIGHTFIELD_GALLERY";

/// Whether this process wants the gallery pane. Set [`GALLERY_VAR`] to
/// anything but `0`.
#[must_use]
pub fn enabled() -> bool {
    std::env::var_os(GALLERY_VAR).is_some_and(|v| v != "0")
}

// ---------------------------------------------------------------------------
// Status — the honesty device
// ---------------------------------------------------------------------------

/// Where a catalog entry stands. The point of the vocabulary is that
/// *unfinished is visible*: a primitive whose gallery coverage is not done is
/// listed as [`ComponentStatus::Draft`] with a pill saying so, instead of
/// being silently absent from the one surface meant to show everything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComponentStatus {
    /// Listed and rendered, but the five-item gate does not hold it yet —
    /// typically a context-layer composite whose inline specimen is pending.
    Draft,
    /// Built and gated, not yet drawn by a shipping product surface.
    Ready,
    /// Gated and on at least one shipping surface.
    Live,
    /// Kept visible while call sites migrate off it.
    Deprecated,
}

impl ComponentStatus {
    /// Whether the five-item gate holds this entry. Draft is the honest
    /// "not yet"; Deprecated stays gated — a primitive still on screen can
    /// still regress.
    #[must_use]
    pub fn gated(self) -> bool {
        matches!(self, ComponentStatus::Ready | ComponentStatus::Live)
            || self == ComponentStatus::Deprecated
    }

    /// The pill's wording.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            ComponentStatus::Draft => "draft",
            ComponentStatus::Ready => "ready",
            ComponentStatus::Live => "live",
            ComponentStatus::Deprecated => "deprecated",
        }
    }

    /// The pill's role — colour never travels alone, the icon rides along
    /// wherever the pane draws the pill.
    #[must_use]
    pub fn role(self) -> Role {
        match self {
            ComponentStatus::Draft => Role::Info,
            ComponentStatus::Ready => Role::Accent,
            ComponentStatus::Live => Role::Success,
            ComponentStatus::Deprecated => Role::Warning,
        }
    }

    /// The pill's icon.
    #[must_use]
    pub fn icon(self) -> &'static icons::Icon {
        match self {
            ComponentStatus::Draft => &icons::CLOCK,
            ComponentStatus::Ready => &icons::CHECK,
            ComponentStatus::Live => &icons::CIRCLE_CHECK,
            ComponentStatus::Deprecated => &icons::ALERT_TRIANGLE,
        }
    }
}

/// Draw one status pill for `status` — the gallery's own use of the generic
/// [`widgets::status_pill`], supplying the vocabulary the widget deliberately
/// does not own.
fn status_pill_ui(ui: &mut egui::Ui, status: ComponentStatus) {
    widgets::status_pill(ui, status.icon(), status.label(), status.role());
}

// ---------------------------------------------------------------------------
// The gate contract, as data
// ---------------------------------------------------------------------------

/// The accessibility role the gate queries a specimen by. A tiny local enum
/// rather than `accesskit::Role` so the shell's non-test build does not
/// depend on the accessibility crate's feature surface; the gate test maps
/// each variant onto the real role.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeRole {
    /// A click target.
    Button,
    /// Static text.
    Label,
    /// A single-line text input.
    TextInput,
    /// One tab of a tab list.
    Tab,
    /// A live region reporting state, such as the run status.
    Status,
    /// A floating card that explains, such as a greyed command's reason.
    Tooltip,
    /// One row of a list read as a table, such as a spine row.
    Row,
    /// A node the design system gives no role of its own, such as the thin
    /// spine's step mark, which is read by its state word alone.
    Unknown,
    /// One item of a menu.
    MenuItem,
    /// One option of a set of mutually exclusive options.
    RadioButton,
}

/// How the gate finds the specimen: role plus label. This is the first gate
/// item made data — a component with no probe cannot be in the catalog at
/// all, so "unlabelled" is unrepresentable rather than merely caught.
#[derive(Clone, Copy, Debug)]
pub struct Probe {
    /// The role the specimen node carries.
    pub role: ProbeRole,
    /// The label it carries.
    pub label: &'static str,
}

/// Which node the gate focuses before sending keyboard input.
#[derive(Clone, Copy, Debug)]
pub enum FocusTarget {
    /// The probe node itself.
    Probe,
    /// The unique node of this role in the solo frame (a text input has its
    /// own node beside the chrome the probe names).
    Role(ProbeRole),
}

/// The keyboard input the gate sends.
#[derive(Clone, Copy, Debug)]
pub enum ActuationInput {
    /// Press and release one key.
    Key(egui::Key),
    /// Type text (the input-method channel, still no pointer).
    Text(&'static str),
}

/// The keyboard-actuation half of the gate: focus `focus`, send `input`, and
/// require the `evidence` label to appear — a label the specimen renders
/// *only after* actuating, so the assertion cannot pass vacuously.
#[derive(Clone, Copy, Debug)]
pub struct Actuation {
    /// Which node takes focus first.
    pub focus: FocusTarget,
    /// What is sent.
    pub input: ActuationInput,
    /// The label that must appear afterwards and not before.
    pub evidence: &'static str,
}

/// A named rung of the height ladders. The spacing row ladder is the
/// AC-level vocabulary; the control heights are its control-side names —
/// `meridian_design::control::binding` derives each control height from a row
/// rung (`control + 2 · pad = row`), so naming one names the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NamedRung {
    /// `spacing::ROW_DENSE`.
    RowDense,
    /// `spacing::ROW_GRID`.
    RowGrid,
    /// `spacing::ROW_PREVIEW`.
    RowPreview,
    /// `spacing::ROW_COMFORTABLE`.
    RowComfortable,
    /// `control::HEIGHT_XS`.
    ControlXs,
    /// `control::HEIGHT_SM`.
    ControlSm,
    /// `control::HEIGHT_MD`.
    ControlMd,
    /// `control::HEIGHT_LG`.
    ControlLg,
    /// `control::CHROME_SM`.
    ChromeSm,
    /// `control::CHROME_MD`.
    ChromeMd,
    /// `control::CHROME_LG`.
    ChromeLg,
    /// `spacing::BAND_HEIGHT`.
    BandHeight,
}

impl NamedRung {
    /// The rung's value in logical points, straight from the token crate.
    #[must_use]
    pub fn value(self) -> f32 {
        use meridian_design::{control, spacing};
        match self {
            NamedRung::RowDense => spacing::ROW_DENSE,
            NamedRung::RowGrid => spacing::ROW_GRID,
            NamedRung::RowPreview => spacing::ROW_PREVIEW,
            NamedRung::RowComfortable => spacing::ROW_COMFORTABLE,
            NamedRung::ControlXs => control::HEIGHT_XS,
            NamedRung::ControlSm => control::HEIGHT_SM,
            NamedRung::ControlMd => control::HEIGHT_MD,
            NamedRung::ControlLg => control::HEIGHT_LG,
            NamedRung::ChromeSm => control::CHROME_SM,
            NamedRung::ChromeMd => control::CHROME_MD,
            NamedRung::ChromeLg => control::CHROME_LG,
            NamedRung::BandHeight => spacing::BAND_HEIGHT,
        }
    }

    /// The token's name, for the gate's failure message.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            NamedRung::RowDense => "spacing::ROW_DENSE",
            NamedRung::RowGrid => "spacing::ROW_GRID",
            NamedRung::RowPreview => "spacing::ROW_PREVIEW",
            NamedRung::RowComfortable => "spacing::ROW_COMFORTABLE",
            NamedRung::ControlXs => "control::HEIGHT_XS",
            NamedRung::ControlSm => "control::HEIGHT_SM",
            NamedRung::ControlMd => "control::HEIGHT_MD",
            NamedRung::ControlLg => "control::HEIGHT_LG",
            NamedRung::ChromeSm => "control::CHROME_SM",
            NamedRung::ChromeMd => "control::CHROME_MD",
            NamedRung::ChromeLg => "control::CHROME_LG",
            NamedRung::BandHeight => "spacing::BAND_HEIGHT",
        }
    }
}

/// The height half of the gate. `Rung` is measured; `Intrinsic` must say
/// *why* there is nothing to measure — empty prose fails the completeness
/// test, so "skipped" always reads as a decision.
#[derive(Clone, Copy, Debug)]
pub enum GateHeight {
    /// The measured node's height equals this named ladder value.
    Rung {
        /// Which rung.
        rung: NamedRung,
        /// The label of the node to measure; `None` measures the probe node.
        node: Option<&'static str>,
    },
    /// No fixed height by design — the prose says why.
    Intrinsic(&'static str),
}

// ---------------------------------------------------------------------------
// Component
// ---------------------------------------------------------------------------

/// What one catalog entry declares about itself.
#[derive(Clone, Copy, Debug)]
pub struct ComponentInfo {
    /// Stable kebab-case id — the `--gallery <id>` address.
    pub id: &'static str,
    /// The display name the pane shows.
    pub name: &'static str,
    /// Where this entry stands. Draft renders with its pill on show.
    pub status: ComponentStatus,
    /// How the gate finds the specimen.
    pub probe: Probe,
    /// The height contract.
    pub height: GateHeight,
    /// Keyboard actuation, for interactive primitives. `None` for statics.
    pub actuation: Option<Actuation>,
    /// The logical size a solo capture of this entry renders at, when
    /// `--size` does not override it.
    pub solo_size: (f32, f32),
}

/// One gallery entry: what it is, and one live specimen of it. Exactly two
/// methods, by design — everything the gate needs is *data* on
/// [`ComponentInfo`], so the trait cannot grow per-component test hooks.
pub trait Component {
    /// Identity, status, and the conformance contract.
    fn info(&self) -> ComponentInfo;

    /// Draw one live specimen. State the demo needs (a latch, a query
    /// string) lives on the implementing struct.
    fn ui(&mut self, ui: &mut egui::Ui);
}

/// The catalog: the explicit, ordered registration of every gallery entry.
///
/// Deliberately a hand-written list rather than link-time collection: a
/// distributed registry can be stripped by the linker in exactly the builds
/// nobody is looking at, and the completeness grep in `tests/gallery_gate.rs`
/// — which counts `impl Component for` in this file against this list — is
/// the real anti-drift gate either way.
#[must_use]
pub fn catalog() -> Vec<Box<dyn Component>> {
    vec![
        Box::new(ListRowDemo::default()),
        Box::new(StatusPillDemo),
        Box::new(StatusRailDemo),
        Box::new(PaneHeaderDemo),
        Box::new(InspectorDemo),
        Box::new(KeyChipDemo),
        Box::new(QueryLineDemo::default()),
        Box::new(FocusRingDemo::default()),
        Box::new(FieldRowDemo),
        Box::new(IconSetDemo),
        Box::new(ModalChromeDemo::default()),
        Box::new(FeedbackLayersDemo::default()),
        Box::new(PickerDemo::default()),
        Box::new(RibbonTabsDemo::default()),
        Box::new(RibbonRowDemo::default()),
        Box::new(KeyTipDemo),
        Box::new(ReasonPopoverDemo),
        Box::new(PopoverDemo::default()),
        Box::new(RunStatusDemo::default()),
        Box::new(StepRowDemo::default()),
        Box::new(StepMarkDemo::default()),
        Box::new(VerticalTabDemo::default()),
        Box::new(SectionDemo::default()),
        Box::new(DistributionBarDemo),
        Box::new(MenuItemDemo::default()),
        Box::new(ActivitySwitcherDemo::default()),
        Box::new(TeachingMessageDemo),
    ]
}

/// Draw one component solo on a themed page — the shared body of the gate
/// harness and the `--gallery` capture, so what a test measures and what an
/// agent screenshots is the same frame the pane composes per entry.
pub fn solo(ui: &mut egui::Ui, mode: Mode, component: &mut dyn Component) {
    crate::design::apply(ui.ctx(), mode);
    egui::CentralPanel::default().show(ui, |ui| {
        let pad = ui.tokens().panel_padding;
        ui.add_space(pad);
        component.ui(ui);
    });
}

// ---------------------------------------------------------------------------
// The regions — the second enumeration
// ---------------------------------------------------------------------------

/// One region of the window, as the gallery lists it: the arrangement's own
/// declaration, plus where that declaration's *style* stands.
#[derive(Clone, Copy, Debug)]
pub struct RegionEntry {
    /// The region, as `brightfield_workbench::arrangement` declares it.
    pub region: &'static Region,
    /// Where its style stands — [`ComponentStatus::Draft`] for a region with
    /// no frame declared, so an unfinished one is *listed* rather than
    /// absent.
    pub status: ComponentStatus,
}

impl RegionEntry {
    /// The entry for one declared region.
    #[must_use]
    pub const fn of(region: &'static Region) -> Self {
        let status = if region.frame.is_declared() {
            // Every region in an arrangement is on the shipping surface by
            // definition — the window lays it out — so a styled one is Live
            // rather than Ready.
            ComponentStatus::Live
        } else {
            ComponentStatus::Draft
        };
        Self { region, status }
    }

    /// The kind of region this is, in the word the taxonomy uses for it.
    ///
    /// Read off the extent rather than stored, because the extent *is* the
    /// kind: a band is fixed, a rail has a floor and a drag handle, the
    /// canvas is the remainder, an overlay floats.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self.region.extent {
            Extent::Band(_) => "band",
            Extent::Rail { .. } => "rail",
            Extent::Remainder => "canvas",
            Extent::Overlay(_) => "overlay",
        }
    }

    /// One line describing how this region sizes and what draws its box —
    /// the row under its name in the pane.
    #[must_use]
    pub fn contract(&self) -> String {
        let extent = match self.region.extent {
            Extent::Band(size) | Extent::Overlay(size) => format!("{size}pt fixed"),
            Extent::Rail { default, min } => format!("{default}pt, no less than {min}pt"),
            Extent::Remainder => "whatever is left".to_owned(),
        };
        let collapse = match self.region.collapse {
            Collapse::To(size) => format!(", collapses to {size}pt"),
            Collapse::Away => ", can be put away".to_owned(),
            Collapse::AwayReopenedBy(control) => {
                format!(", can be put away and is brought back by `{control}`")
            }
            Collapse::Fixed => String::new(),
        };
        format!(
            "{} · {extent}{collapse} · {}",
            self.kind(),
            self.region.frame.function()
        )
    }
}

/// The region listing: every region the shipped arrangement declares, in the
/// order the window lays them out.
///
/// Derived rather than written. That is the whole of what makes AC-level
/// "a region added tomorrow is visible here" true: a hand-written list would
/// be a second enumeration to keep in step, which is the drift the
/// arrangement module exists to end.
#[must_use]
pub fn region_catalog() -> Vec<RegionEntry> {
    arrangement::default_arrangement()
        .regions
        .iter()
        .map(RegionEntry::of)
        .collect()
}

/// Draw one region's row: its name, its status pill, and the one line saying
/// how it sizes and what draws its box.
///
/// A free function taking the entry, rather than a private branch of the
/// loop below, for the reason [`solo`] is one: the test that proves an
/// *unstyled* region is visible has to render the row the pane renders, and
/// no shipped arrangement carries an unstyled region to render.
pub fn region_row(ui: &mut egui::Ui, entry: RegionEntry) {
    let section_gap = ui.tokens().section_gap;
    let control_gap = ui.tokens().control_gap;
    let muted = to_color32(semantic(ui.visuals().dark_mode).text.muted);
    ui.add_space(section_gap);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(entry.region.id.as_str()).strong());
        ui.add_space(control_gap);
        status_pill_ui(ui, entry.status);
    });
    ui.add_space(control_gap);
    ui.label(egui::RichText::new(entry.contract()).color(muted));
}

/// Draw the region listing — [`region_row`] over [`region_catalog`].
pub fn regions_ui(ui: &mut egui::Ui) {
    for entry in region_catalog() {
        region_row(ui, entry);
    }
}

// ---------------------------------------------------------------------------
// The pane
// ---------------------------------------------------------------------------

/// The gallery pane's stable id.
pub const GALLERY: ItemId = ItemId::new("design-gallery");

/// The pane's icon name (resolved when the chrome paints named icons).
const ICON_GALLERY: ItemIcon = ItemIcon("layout-grid");

/// The gallery's registry entry: a centre tab beside the chart, present only
/// when [`enabled`] says so. See [`crate::app::chart_registry_with`].
#[must_use]
pub fn gallery_spec() -> ItemSpec<ChartDoc> {
    ItemSpec {
        id: GALLERY,
        slot: Slot::CentreTab,
        toggle: Some(Verb::new("toggle-gallery")),
        make: || Box::new(GalleryPane::new()),
    }
}

/// The pane: the catalog, rendered entry by entry with name, id, and status
/// pill, inside one scroll surface.
pub struct GalleryPane {
    components: Vec<Box<dyn Component>>,
}

impl GalleryPane {
    /// A pane over the full catalog.
    #[must_use]
    pub fn new() -> Self {
        Self {
            components: catalog(),
        }
    }
}

impl Default for GalleryPane {
    fn default() -> Self {
        Self::new()
    }
}

impl Item<ChartDoc> for GalleryPane {
    fn item_id(&self) -> ItemId {
        GALLERY
    }

    /// The gallery rides beside real content — that is its whole argument
    /// over a separate binary. Over an empty document the window's answer is
    /// the front door, so the pane defers to it rather than drawing swatches
    /// in a vacuum.
    fn empty_state(&self, doc: &ChartDoc) -> Option<EmptyState> {
        doc.is_empty().then(|| {
            EmptyState::new(
                ICON_GALLERY,
                "No document open",
                "The gallery draws the shared component vocabulary beside real \
                 content, under the live theme. Open a dashboard or protocol \
                 and it renders here.",
            )
        })
    }

    fn describe(&self, _doc: &ChartDoc) -> Subject {
        Subject::new("Gallery", ICON_GALLERY, BindingContext::Workspace)
    }

    fn ui(&mut self, _doc: &mut ChartDoc, ui: &mut egui::Ui, _cx: &mut ItemCtx<'_>) {
        let section_gap = ui.tokens().section_gap;
        let control_gap = ui.tokens().control_gap;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for component in &mut self.components {
                    let info = component.info();
                    ui.add_space(section_gap);
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(info.name).strong());
                        ui.add_space(control_gap);
                        status_pill_ui(ui, info.status);
                        ui.add_space(control_gap);
                        let muted = to_color32(semantic(ui.visuals().dark_mode).text.muted);
                        ui.label(egui::RichText::new(info.id).monospace().color(muted));
                    });
                    ui.add_space(control_gap);
                    component.ui(ui);
                }
                // The regions, under the widgets and in the same surface: a
                // reader asking "what is the vocabulary of this app" should
                // not have to know that boxes and the things inside them are
                // kept in different files.
                regions_ui(ui);
                ui.add_space(section_gap);
            });
    }
}

// ---------------------------------------------------------------------------
// The entries
// ---------------------------------------------------------------------------

/// The evidence label [`ListRowDemo`] shows once a row has activated.
const ROW_EVIDENCE: &str = "row activated";

/// `list_row` — the one row treatment, three rungs of picker-style rows.
#[derive(Default)]
struct ListRowDemo {
    activated: bool,
}

impl Component for ListRowDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "list-row",
            name: "List row",
            status: ComponentStatus::Live,
            probe: Probe {
                role: ProbeRole::Button,
                label: "Line chart",
            },
            height: GateHeight::Rung {
                rung: NamedRung::RowGrid,
                node: None,
            },
            actuation: Some(Actuation {
                focus: FocusTarget::Probe,
                input: ActuationInput::Key(egui::Key::Enter),
                evidence: ROW_EVIDENCE,
            }),
            solo_size: (380.0, 220.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let dark = ui.visuals().dark_mode;
        let ink = to_color32(semantic(dark).text.secondary);
        let rows: [(&str, &icons::Icon, bool); 3] = [
            ("Bar chart", &icons::CHART_BAR, false),
            ("Line chart", &icons::CHART_LINE, true),
            ("Data table", &icons::TABLE, false),
        ];
        for (label, icon, selected) in rows {
            let icon_size = meridian_design::control::ICON_SM;
            let response = list_row(
                ui,
                ListRow::new(RowHeight::Grid).selected(selected),
                |ui, state| {
                    icon.show(ui, icon_size, ink);
                    ui.label(label);
                    if state.hovered {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            key_chip(ui, "↩");
                        });
                    }
                },
            );
            // The row is the click target; the demo labels it so the gate —
            // and a screen reader — can address the *row*, not only the text
            // inside it.
            response.response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
            });
            if response.clicked() {
                self.activated = true;
            }
        }
        if self.activated {
            ui.label(ROW_EVIDENCE);
        }
    }
}

/// `status_pill` — the generic pill, with the caller-owned vocabulary shown
/// across the roles it can wear.
struct StatusPillDemo;

impl Component for StatusPillDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "status-pill",
            name: "Status pill",
            status: ComponentStatus::Ready,
            probe: Probe {
                role: ProbeRole::Label,
                label: "ok",
            },
            height: GateHeight::Rung {
                rung: NamedRung::ControlXs,
                node: None,
            },
            actuation: None,
            solo_size: (380.0, 120.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let gap = ui.tokens().control_gap;
        ui.horizontal(|ui| {
            widgets::status_pill(ui, &icons::CIRCLE_CHECK, "ok", Role::Success);
            ui.add_space(gap);
            widgets::status_pill(ui, &icons::CLOCK, "waiting", Role::Neutral);
            ui.add_space(gap);
            widgets::status_pill(ui, &icons::ALERT_TRIANGLE, "failing", Role::Danger);
        });
    }
}

/// The idle line's text, standing in for what the status band's right end
/// composes from a real dashboard — fixed here because the demo has no
/// `ChartDoc` behind it, just the same `StatusEntry` carrier.
const STATUS_RAIL_IDLE_PROBE: &str = "loaded · 2 marks";

/// `status_band` — the fixed bottom band carrying the window's lead, optional
/// centre line, and right-end count and engine state. Live on the shipping
/// window — see `window::status_rail_ui`.
struct StatusRailDemo;

impl Component for StatusRailDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "status-rail",
            name: "Status rail",
            status: ComponentStatus::Live,
            probe: Probe {
                role: ProbeRole::Label,
                label: STATUS_RAIL_IDLE_PROBE,
            },
            // `chrome::status_rail_height()` is `spacing::BAND_HEIGHT` (`36 pt`),
            // while this specimen's probe is an inline text label centred inside
            // the band rather than the band's own frame rect.
            height: GateHeight::Intrinsic(
                "the status band is spacing::BAND_HEIGHT and its probe is a \
                 text label centred inside the band",
            ),
            actuation: None,
            solo_size: (460.0, 96.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let mode = if ui.visuals().dark_mode {
            Mode::Dark
        } else {
            Mode::Light
        };
        let entries = [
            StatusEntry {
                id: "gallery-status-rail-predicate",
                side: StatusSide::Leading,
                text: "$brush = \"x\" BETWEEN 52 AND 88".to_string(),
                tone: Tone::Neutral,
                hide: HideAffordance::WithRail,
            },
            StatusEntry {
                id: "gallery-status-rail-idle",
                side: StatusSide::Trailing,
                text: STATUS_RAIL_IDLE_PROBE.to_string(),
                tone: Tone::Neutral,
                hide: HideAffordance::WithRail,
            },
        ];
        chrome::band_frame(mode).show(ui, |ui| {
            let height = chrome::status_rail_height() - 2.0 * meridian_design::spacing::SPACE_1;
            let (rect, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), height),
                egui::Sense::hover(),
            );
            let mut band = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(rect)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            chrome::status_band(&mut band, &entries, chrome::StatusCentre::None, mode);
        });
    }
}

/// The label the pane-header demo's band node carries for the gate's
/// height measurement (the band is `Sense::hover`, so it needs a name).
const HEADER_BAND: &str = "specimen header band";

/// `pane_header` — the band, with a leading icon and a trailing slot.
struct PaneHeaderDemo;

impl Component for PaneHeaderDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "pane-header",
            name: "Pane header",
            status: ComponentStatus::Ready,
            probe: Probe {
                role: ProbeRole::Label,
                label: "Specimen pane",
            },
            height: GateHeight::Rung {
                rung: NamedRung::BandHeight,
                node: Some(HEADER_BAND),
            },
            actuation: None,
            solo_size: (380.0, 120.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let dark = ui.visuals().dark_mode;
        let ink = to_color32(semantic(dark).text.secondary);
        let icon_size = meridian_design::control::ICON_SM;
        let band = widgets::pane_header_with(ui, Some(&icons::TABLE), "Specimen pane", |right| {
            icons::X.show(right, icon_size, ink);
        });
        band.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Label, ui.is_enabled(), HEADER_BAND)
        });
    }
}

/// `crate::inspector::render_selection` — the chart view's rail body: a
/// selected pane's title and its toolbar, drawn through the same function the
/// shipping inspector calls, over a standing specimen `Subject` rather than a
/// real focused pane.
struct InspectorDemo;

impl Component for InspectorDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "inspector",
            name: "Inspector",
            status: ComponentStatus::Live,
            probe: Probe {
                role: ProbeRole::Label,
                label: "Chart",
            },
            height: GateHeight::Intrinsic(
                "the inspector's body is content-driven — a title and a \
                 collapsing toolbar row, sized by what the selected pane \
                 declares — so there is no fixed rung to measure",
            ),
            actuation: None,
            solo_size: (300.0, 160.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let mode = if ui.visuals().dark_mode {
            Mode::Dark
        } else {
            Mode::Light
        };
        let subject = Subject::new("Chart", ItemIcon("sliders"), BindingContext::Workspace)
            .with_toolbar(ToolbarEntry::button(
                "clear-selection",
                "Clear selection",
                Verb::new("clear-selection"),
            ));
        // The specimen's toolbar click is not wired to anything live — the
        // gallery has no document to clear a selection on — but the same
        // function draws it, so the gallery cannot show a control the
        // shipping pane would render differently.
        let _ = crate::inspector::render_selection(ui, Some(&subject), mode);
    }
}

/// `key_chip` + `tooltip_for_action` — the keyboard on the surface.
struct KeyChipDemo;

impl Component for KeyChipDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "key-chip",
            name: "Key chip",
            status: ComponentStatus::Live,
            probe: Probe {
                role: ProbeRole::Label,
                label: "Esc",
            },
            height: GateHeight::Intrinsic(
                "the chip hugs its keycap galley; its padding is two ladder \
                 steps, and the box has no rung of its own",
            ),
            actuation: None,
            solo_size: (380.0, 120.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let gap = ui.tokens().control_gap;
        ui.horizontal(|ui| {
            key_chip(ui, "Esc");
            ui.add_space(gap);
            key_chip(ui, "⌘S");
            ui.add_space(gap);
            key_chip(ui, "Space");
            ui.add_space(gap);
            let button = ui.button("Save");
            tooltip_for_action(button, "Save the spec", Some("⌘S"));
        });
    }
}

/// The evidence label [`QueryLineDemo`] shows once text has arrived.
const QUERY_EVIDENCE: &str = "query captured";

/// `query_line` — the shared picker input, one prompt glyph.
#[derive(Default)]
struct QueryLineDemo {
    query: String,
    captured: bool,
}

impl Component for QueryLineDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "query-line",
            name: "Query line",
            status: ComponentStatus::Live,
            probe: Probe {
                role: ProbeRole::Label,
                label: PROMPT_GLYPH,
            },
            height: GateHeight::Intrinsic(
                "the primitive pins its input row at the large control rung \
                 internally; the row is pure layout, so there is no widget \
                 node whose box is the rung",
            ),
            actuation: Some(Actuation {
                focus: FocusTarget::Role(ProbeRole::TextInput),
                input: ActuationInput::Text("meridian"),
                evidence: QUERY_EVIDENCE,
            }),
            solo_size: (380.0, 140.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let response = query_line(ui, &mut self.query, "Type to filter…");
        if response.changed && !self.query.is_empty() {
            self.captured = true;
        }
        if self.captured {
            ui.label(QUERY_EVIDENCE);
        }
    }
}

/// The evidence label [`FocusRingDemo`] shows once its button has pressed.
const RING_EVIDENCE: &str = "button pressed";

/// `focus_ring` — the one focus treatment: a standing exemplar ring, and a
/// live button that wears it exactly when focused.
#[derive(Default)]
struct FocusRingDemo {
    pressed: bool,
}

impl Component for FocusRingDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "focus-ring",
            name: "Focus ring",
            status: ComponentStatus::Live,
            probe: Probe {
                role: ProbeRole::Button,
                label: "Focus me",
            },
            height: GateHeight::Rung {
                rung: NamedRung::ControlMd,
                node: None,
            },
            actuation: Some(Actuation {
                focus: FocusTarget::Probe,
                input: ActuationInput::Key(egui::Key::Enter),
                evidence: RING_EVIDENCE,
            }),
            solo_size: (380.0, 140.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let tokens = ui.tokens();
        let gap = tokens.section_gap;
        let radius = tokens.radius_control;
        let swatch = meridian_design::control::HEIGHT_SM;
        ui.horizontal(|ui| {
            // The standing exemplar: the ring's geometry and colour, visible
            // without holding focus — goldens would otherwise show nothing.
            let dark = ui.visuals().dark_mode;
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(swatch, swatch), egui::Sense::hover());
            ui.painter()
                .rect_filled(rect, radius, to_color32(semantic(dark).surfaces.raised));
            widgets::focus_ring(ui, rect, radius);
            ui.add_space(gap);
            let response = ui.button("Focus me");
            widgets::focus_ring_for(ui, &response);
            if response.clicked() {
                self.pressed = true;
            }
        });
        if self.pressed {
            ui.label(RING_EVIDENCE);
        }
    }
}

/// `field_row` inside an alignment scope — the shared value column.
struct FieldRowDemo;

impl Component for FieldRowDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "field-row",
            name: "Field row",
            status: ComponentStatus::Ready,
            probe: Probe {
                role: ProbeRole::Label,
                label: "example/things",
            },
            height: GateHeight::Intrinsic(
                "a field row self-sizes from its label galley plus ladder \
                 leading; the designed property is the shared split column, \
                 held by the alignment scope and asserted in the emitter's \
                 own tests",
            ),
            actuation: None,
            solo_size: (380.0, 160.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        align::align_scope(ui, "gallery-fields", |ui| {
            widgets::field_row(
                ui,
                "address",
                "example/things",
                Some("where it lives"),
                true,
            );
            widgets::field_row(ui, "rows", "12,480", None, true);
            widgets::field_row(ui, "owner", "meridian", None, false);
        });
    }
}

/// The Tabler icon set — named glyphs at the ladder sizes.
struct IconSetDemo;

impl Component for IconSetDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "icon-set",
            name: "Icons",
            status: ComponentStatus::Live,
            probe: Probe {
                role: ProbeRole::Label,
                label: "table",
            },
            height: GateHeight::Intrinsic(
                "glyphs draw at the icon ladder's sizes inside whatever row \
                 hosts them; the box belongs to the host",
            ),
            actuation: None,
            solo_size: (380.0, 160.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let gap = ui.tokens().section_gap;
        let dark = ui.visuals().dark_mode;
        let ink = to_color32(semantic(dark).text.secondary);
        let muted = to_color32(semantic(dark).text.muted);
        let size = meridian_design::control::ICON_XL;
        ui.horizontal(|ui| {
            for icon in [
                &icons::TABLE,
                &icons::SEARCH,
                &icons::FILTER,
                &icons::DATABASE,
                &icons::SETTINGS,
                &icons::CHART_BAR,
            ] {
                ui.vertical(|ui| {
                    icon.show(ui, size, ink);
                    ui.label(egui::RichText::new(icon.name).color(muted));
                });
                ui.add_space(gap);
            }
        });
    }
}

/// The title both presentations of [`ModalChromeDemo`]'s card carry, and the
/// label gate item 1 resolves the specimen by. The title row belongs to the
/// chrome rather than to the body it wraps, so a card that drew a body and no
/// title row fails the probe instead of passing on the body's strength.
const MODAL_TITLE: &str = "Modal card";

/// The control inside the docked card that floats the same chrome. Gate item
/// 2 focuses it and presses Enter; nothing here is reached with a pointer.
const MODAL_FLOAT: &str = "Float this card over the workspace";

/// The evidence label gate item 2 requires to be absent before actuating.
/// It is drawn inside the card [`ModalLayer`] floats, so it reaches the
/// accessibility tree once the keyboard has opened that layer, and the docked
/// card does not draw it.
/// `every_gated_component_resolves_actuates_and_sits_on_a_rung` queries for it
/// before sending the key, so a specimen that leaked it into the resting state
/// reddens rather than passing vacuously.
const MODAL_EVIDENCE: &str = "Floating over the workspace on the modal layer";

/// The one overlay treatment, in both presentations `meridian-egui` gives it:
/// **docked** through [`overlay_frame`] — the card this pane draws and the two
/// goldens pin — and **floating** through [`ModalLayer`] over a scrim, once
/// the docked card's own control is actuated.
///
/// Docked is the resting state deliberately. A modal layer takes input away
/// from everything beneath it, and this pane rides beside a working document;
/// a specimen that floated on sight would hold the window hostage on the first
/// frame the gallery tab is drawn, including at boot for a layout that already
/// has the tile. The card is the same either way — [`overlay_frame`] is the
/// card [`ModalLayer`] floats — so what the goldens pin is the chrome, and
/// what the layer adds on top of it is the scrim and the centring.
///
/// The two presentations carry different hint footers because a footer states
/// what the keystroke does *here*. Docked, the card has no exit to offer and
/// Enter reaches its control, so it advertises that and drops the escape hint.
/// Floating, Esc closes it — the contract the design system's overlay tests
/// hold, which is why this specimen does not re-assert it.
#[derive(Default)]
struct ModalChromeDemo {
    floating: bool,
}

impl Component for ModalChromeDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "modal-chrome",
            name: "Modal chrome",
            status: ComponentStatus::Live,
            probe: Probe {
                role: ProbeRole::Label,
                label: MODAL_TITLE,
            },
            height: GateHeight::Intrinsic(
                "the card's width is a rung of the modal scale and its height \
                 is content-driven by design: the title row, the body and the \
                 hint footer each measure themselves under a cap of the \
                 screen less the largest ladder gap, so there is no rung for \
                 the card as a whole to sit on",
            ),
            actuation: Some(Actuation {
                focus: FocusTarget::Role(ProbeRole::Button),
                input: ActuationInput::Key(egui::Key::Enter),
                evidence: MODAL_EVIDENCE,
            }),
            solo_size: (520.0, 300.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let gap = ui.tokens().section_gap;
        let docked = ModalChrome::new()
            .title(MODAL_TITLE)
            .narrow()
            .without_esc_hint()
            .enter_hint("float");
        overlay_frame(ui, &docked, |ui| {
            ui.label(
                "One overlay treatment: a rung of the modal width scale, a \
                 title row, and a footer that says which keystroke does what.",
            );
            ui.add_space(gap);
            if ui.button(MODAL_FLOAT).clicked() {
                self.floating = true;
            }
        });

        if self.floating {
            let floating = ModalChrome::new().title(MODAL_TITLE).narrow();
            let shown = ModalLayer::show(ui.ctx(), "gallery-modal", &floating, |ui| {
                ui.label(MODAL_EVIDENCE);
                ui.label(
                    "The scrim and the centring belong to the layer; the card \
                     is the chrome drawn underneath it.",
                );
            });
            if shown.dismissed {
                self.floating = false;
            }
        }
    }
}

/// The banner + toast layers — a Draft entry: both layers ship live in the
/// window; the inline specimen the gate can hold is pending.
#[derive(Default)]
struct FeedbackLayersDemo {
    notifications: NotificationLayer,
    toasts: ToastLayer,
}

impl Component for FeedbackLayersDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "feedback-layers",
            name: "Banners and toasts",
            status: ComponentStatus::Draft,
            probe: Probe {
                role: ProbeRole::Button,
                label: "Raise banner",
            },
            height: GateHeight::Intrinsic(
                "banners and toasts are context layers over the whole window; \
                 the gate needs an inline specimen before it can measure one",
            ),
            actuation: None,
            solo_size: (380.0, 140.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let gap = ui.tokens().control_gap;
        ui.horizontal(|ui| {
            if ui.button("Raise banner").clicked() {
                self.notifications.raise(
                    Notification::new(
                        NotificationId::composite("gallery", "specimen"),
                        Severity::Warning,
                        "A standing condition",
                    )
                    .body("Re-raising under the same id replaces this banner."),
                );
            }
            ui.add_space(gap);
            if ui.button("Resolve banner").clicked() {
                // Dismissing an id that is not raised is a no-op by design.
                let _ = self
                    .notifications
                    .dismiss(NotificationId::composite("gallery", "specimen"));
            }
            ui.add_space(gap);
            if ui.button("Pop toast").clicked() {
                self.toasts
                    .push(Toast::new(Severity::Info, "A confirmation"));
            }
        });
        self.notifications.show(ui.ctx());
        self.toasts.show(ui.ctx());
    }
}

/// The evidence label [`PickerDemo`] shows once the query has narrowed the
/// corpus — proof the composite responds to the keyboard, not just decorates
/// (the confirm/dispatch half is proven separately, per verb, by
/// `overlay_wiring.rs`'s dispatchability tests — this specimen exists to show
/// the picker is the live thing, not to re-litigate what a confirm does).
const PICKER_EVIDENCE: &str = "the query narrowed the corpus";

/// The picker — drawn inline rather than behind `ModalLayer`, over the SAME
/// [`CommandPalette`] delegate the window opens on `space`: `query_line` and
/// `list_row` are gated above on their own; this is the composite that
/// stacks them.
struct PickerDemo {
    picker: Picker<CommandPalette>,
}

impl Default for PickerDemo {
    fn default() -> Self {
        Self {
            picker: Picker::new(CommandPalette::new(Altitude::Protocol, Frecency::new())),
        }
    }
}

impl Component for PickerDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "picker",
            name: "Picker",
            status: ComponentStatus::Live,
            probe: Probe {
                role: ProbeRole::Label,
                label: PROMPT_GLYPH,
            },
            height: GateHeight::Intrinsic(
                "the picker stacks a query line over its list rows, each \
                 already gated on its own (`query-line`, `list-row`); the \
                 composite's height is the row count times the row rung, so \
                 there is no single rung for the whole stack",
            ),
            actuation: Some(Actuation {
                focus: FocusTarget::Role(ProbeRole::TextInput),
                input: ActuationInput::Text("steps"),
                evidence: PICKER_EVIDENCE,
            }),
            solo_size: (380.0, 260.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        self.picker.show(ui);
        if !self.picker.query().is_empty() {
            ui.label(PICKER_EVIDENCE);
        }
    }
}

/// The evidence label [`RibbonTabsDemo`] shows once a tab has been picked.
const TAB_EVIDENCE: &str = "tab picked";

/// `ribbon_tabs`: the ribbon's stages, read from the taxonomy so the specimen
/// carries the names the window draws, then the contextual tab set apart.
struct RibbonTabsDemo {
    selected: Option<TabPick>,
    picked: bool,
}

impl Default for RibbonTabsDemo {
    fn default() -> Self {
        Self {
            selected: Some(TabPick::Stage(1)),
            picked: false,
        }
    }
}

impl Component for RibbonTabsDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "ribbon-tabs",
            name: "Ribbon tabs",
            status: ComponentStatus::Ready,
            probe: Probe {
                role: ProbeRole::Tab,
                label: Stage::Shape.label(),
            },
            height: GateHeight::Rung {
                rung: NamedRung::ChromeMd,
                node: None,
            },
            actuation: Some(Actuation {
                focus: FocusTarget::Probe,
                input: ActuationInput::Key(egui::Key::Enter),
                evidence: TAB_EVIDENCE,
            }),
            solo_size: (520.0, 120.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let stages = Stage::ALL.map(|stage| RibbonTab::new(stage.label()));
        let contextual = format!("{} · ranking", RibbonContext::Grid.label());
        let response = ribbon_tabs(
            ui,
            RibbonTabs::new(&stages, self.selected).contextual(RibbonTab::new(&contextual)),
        );
        if let Some(pick) = response.clicked {
            self.selected = Some(pick);
            self.picked = true;
        }
        if self.picked {
            ui.label(TAB_EVIDENCE);
        }
    }
}

/// The evidence label [`RibbonRowDemo`] shows once a command has run.
const COMMAND_EVIDENCE: &str = "command run";

/// The sentence the greyed specimen commands give, in the ribbon row and in
/// the reason popover.
const EXPORT_REASON: &str = "Nothing is drawn yet, so there is no picture to export.";

/// `ribbon_row`: two groups of commands, one of them greyed with its reason.
#[derive(Default)]
struct RibbonRowDemo {
    ran: bool,
}

impl Component for RibbonRowDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "ribbon-row",
            name: "Ribbon row",
            status: ComponentStatus::Ready,
            probe: Probe {
                role: ProbeRole::Button,
                label: "Open",
            },
            height: GateHeight::Rung {
                rung: NamedRung::ChromeMd,
                node: None,
            },
            actuation: Some(Actuation {
                focus: FocusTarget::Probe,
                input: ActuationInput::Key(egui::Key::Enter),
                evidence: COMMAND_EVIDENCE,
            }),
            solo_size: (520.0, 120.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let open = [
            Button::new("Open").icon(&icons::FOLDER).keystroke("⌘O"),
            Button::new("Sources").icon(&icons::DATABASE),
        ];
        let publish = [
            Button::new("Copy picture").icon(&icons::COPY),
            Button::new("Export picture")
                .icon(&icons::DOWNLOAD)
                .unavailable(EXPORT_REASON),
        ];
        let groups: [&[Button<'_>]; 2] = [&open, &publish];
        if ribbon_row(ui, RibbonRow::new(&groups)).clicked.is_some() {
            self.ran = true;
        }
        if self.ran {
            ui.label(COMMAND_EVIDENCE);
        }
    }
}

/// `key_tip`: the badge that names a target's key while key tips are on,
/// over a quiet button.
struct KeyTipDemo;

impl Component for KeyTipDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "key-tip",
            name: "Key tip",
            status: ComponentStatus::Ready,
            probe: Probe {
                role: ProbeRole::Label,
                label: "S",
            },
            height: GateHeight::Intrinsic(
                "a key tip is the row keycap, which hugs its keystroke; it \
                 floats on a layer of its own and takes no row",
            ),
            actuation: None,
            solo_size: (300.0, 100.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let sort = button(
            ui,
            Button::new("Sort")
                .icon(&icons::ARROWS_SORT)
                .weight(Weight::Quiet),
        );
        key_tip(ui, sort.response.rect, "S");
    }
}

/// `Popover::show_reason`: a greyed command and the one sentence that says
/// why, anchored below it.
struct ReasonPopoverDemo;

impl Component for ReasonPopoverDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "reason-popover",
            name: "Reason popover",
            status: ComponentStatus::Ready,
            probe: Probe {
                role: ProbeRole::Tooltip,
                label: EXPORT_REASON,
            },
            height: GateHeight::Intrinsic(
                "the card is a fixed width from the popover token and wraps \
                 its sentence, so its height is the sentence's",
            ),
            actuation: None,
            solo_size: (380.0, 160.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let export = button(
            ui,
            Button::new("Export picture")
                .icon(&icons::DOWNLOAD)
                .unavailable(EXPORT_REASON),
        );
        let _ = Popover::show_reason(
            ui.ctx(),
            "gallery-reason-popover",
            export.response.rect,
            EXPORT_REASON,
            Some("⌘E"),
        );
    }
}

/// The evidence label [`PopoverDemo`] shows once its body has been used.
const POPOVER_EVIDENCE: &str = "chosen in the popover";

/// `Popover::show`: a card anchored below its button, holding any body. Open
/// at rest so the goldens draw it; the button opens it again once dismissed.
#[derive(Default)]
struct PopoverDemo {
    closed: bool,
    chosen: bool,
}

impl Component for PopoverDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "popover",
            name: "Popover",
            status: ComponentStatus::Ready,
            probe: Probe {
                role: ProbeRole::Button,
                label: "Choose",
            },
            height: GateHeight::Intrinsic(
                "the card is as wide and as tall as the body its caller \
                 gives it",
            ),
            actuation: Some(Actuation {
                focus: FocusTarget::Probe,
                input: ActuationInput::Key(egui::Key::Enter),
                evidence: POPOVER_EVIDENCE,
            }),
            solo_size: (380.0, 180.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let anchor = button(ui, Button::new("Options").icon(&icons::CHEVRON_DOWN));
        if anchor.clicked {
            self.closed = !self.closed;
        }
        if self.closed {
            return;
        }
        let chosen = &mut self.chosen;
        let shown = Popover::show(
            ui.ctx(),
            "gallery-popover",
            anchor.response.rect,
            Anchor::Below,
            |ui| {
                let pad = ui.tokens().panel_padding;
                egui::Frame::new()
                    .inner_margin(egui::Margin::same(pad.round() as i8))
                    .show(ui, |ui| {
                        ui.label("Anchored below its button");
                        if button(ui, Button::new("Choose")).clicked {
                            *chosen = true;
                        }
                        if *chosen {
                            ui.label(POPOVER_EVIDENCE);
                        }
                    });
            },
        );
        if shown.dismissed {
            self.closed = true;
        }
    }
}

/// The evidence label [`RunStatusDemo`] shows once the area has been clicked.
const RUN_STATUS_EVIDENCE: &str = "run status opened";

/// The words the ran specimen gives, and the label its node is read by: the
/// words joined, then the state word the component adds.
const RAN_WHEN: &str = "Today 09:14";
const RAN_AGE: &str = "2 hours ago";
const RAN_PROBE: &str = "Today 09:14, 2 hours ago, ok";

/// `run_status`: how a run stands, in its three cases.
#[derive(Default)]
struct RunStatusDemo {
    opened: bool,
}

impl Component for RunStatusDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "run-status",
            name: "Run status",
            status: ComponentStatus::Ready,
            probe: Probe {
                role: ProbeRole::Status,
                label: RAN_PROBE,
            },
            height: GateHeight::Rung {
                rung: NamedRung::ChromeMd,
                node: None,
            },
            actuation: Some(Actuation {
                focus: FocusTarget::Probe,
                input: ActuationInput::Key(egui::Key::Enter),
                evidence: RUN_STATUS_EVIDENCE,
            }),
            solo_size: (380.0, 160.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let statuses = [
            RunStatus::Running {
                step: Some("ranking"),
                done: 3,
                total: 7,
            },
            RunStatus::Ran {
                when: RAN_WHEN,
                age: RAN_AGE,
                mark: StepMark::Ok,
            },
            RunStatus::NotRun {
                label: "Not run yet",
            },
        ];
        for status in statuses {
            if run_status(ui, status).clicked() {
                self.opened = true;
            }
        }
        if self.opened {
            ui.label(RUN_STATUS_EVIDENCE);
        }
    }
}

/// The evidence label [`StepRowDemo`] shows once a row has been opened.
const STEP_ROW_EVIDENCE: &str = "step opened";

/// The evidence label [`StepRowDemo`] shows once its group has been unfolded.
const STEP_FOLD_EVIDENCE: &str = "group unfolded";

/// The label the gate reads the probe row by: its name, then the state word
/// the component adds.
const STEP_ROW_PROBE: &str = "by_hour, ok";

/// `step_row`: the spine's list form, over a fork and its join, so the gutter
/// shows a lane opening, passing and closing. One row is a table with its row
/// count, one a running step under the cursor, and the last a folded family
/// that is the node the canvas shows.
#[derive(Default)]
struct StepRowDemo {
    opened: bool,
    unfolded: bool,
}

impl Component for StepRowDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "step-row",
            name: "Step row",
            status: ComponentStatus::Ready,
            probe: Probe {
                role: ProbeRole::Row,
                label: STEP_ROW_PROBE,
            },
            height: GateHeight::Rung {
                rung: NamedRung::RowGrid,
                node: None,
            },
            actuation: Some(Actuation {
                focus: FocusTarget::Probe,
                input: ActuationInput::Key(egui::Key::Enter),
                evidence: STEP_ROW_EVIDENCE,
            }),
            solo_size: (460.0, 180.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        // trips → {by_hour, by_route} → ranking: the shape `lanes` gives a
        // fork and its join.
        let fold = if self.unfolded {
            Fold::Unfolded
        } else {
            Fold::Folded { members: 3 }
        };
        let rows = [
            StepRow::new(
                StepEntry::Table,
                Gutter {
                    lanes: 2,
                    node: Some(0),
                    through: &[],
                    from_above: &[],
                    to_below: &[0, 1],
                },
                StepMark::Ok,
                "trips",
            )
            .output("19,028 rows"),
            StepRow::new(
                StepEntry::Step,
                Gutter {
                    lanes: 2,
                    node: Some(0),
                    through: &[1],
                    from_above: &[0],
                    to_below: &[0],
                },
                StepMark::Ok,
                "by_hour",
            )
            .output("24 rows")
            .timeline(
                Timeline {
                    start: 0.0,
                    end: 0.35,
                },
                "2.3s",
            ),
            StepRow::new(
                StepEntry::Step,
                Gutter {
                    lanes: 2,
                    node: Some(1),
                    through: &[0],
                    from_above: &[1],
                    to_below: &[1],
                },
                StepMark::Running,
                "by_route",
            )
            .timeline(
                Timeline {
                    start: 0.35,
                    end: 0.8,
                },
                "1m 04s",
            )
            .cursor(true),
            StepRow::new(
                StepEntry::Step,
                Gutter {
                    lanes: 2,
                    node: Some(0),
                    through: &[],
                    from_above: &[0, 1],
                    to_below: &[],
                },
                StepMark::Stale,
                "ranking",
            )
            .fold(fold)
            .focused(true),
        ];
        // The rows touch, so each lane runs on unbroken from row to row.
        ui.spacing_mut().item_spacing.y = 0.0;
        for row in rows {
            let response = step_row(ui, row);
            if response.clicked {
                self.opened = true;
            }
            if response.fold_clicked {
                self.unfolded = !self.unfolded;
            }
        }
        if self.opened {
            ui.label(STEP_ROW_EVIDENCE);
        }
        if self.unfolded {
            ui.label(STEP_FOLD_EVIDENCE);
        }
    }
}

/// The evidence label [`StepMarkDemo`] shows once a mark has been picked.
const STEP_MARK_EVIDENCE: &str = "mark picked";

/// `step_mark`: the spine's thin form, one mark per state in a column, with
/// the focused one in the selection wash.
#[derive(Default)]
struct StepMarkDemo {
    picked: bool,
}

impl Component for StepMarkDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "step-mark",
            name: "Step mark",
            status: ComponentStatus::Ready,
            probe: Probe {
                role: ProbeRole::Unknown,
                label: "failed",
            },
            height: GateHeight::Intrinsic(
                "the thin mark is a square cell of control::STEP_MARK_CELL, \
                 a cell the thin rail's width is declared from rather than a \
                 rung of the row ladder",
            ),
            actuation: Some(Actuation {
                focus: FocusTarget::Probe,
                input: ActuationInput::Key(egui::Key::Enter),
                evidence: STEP_MARK_EVIDENCE,
            }),
            solo_size: (200.0, 180.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let marks = [
            StepMark::NotRun,
            StepMark::Running,
            StepMark::Ok,
            StepMark::Failed,
            StepMark::Stale,
        ];
        ui.spacing_mut().item_spacing.y = 0.0;
        for mark in marks {
            if step_mark(ui, mark, mark == StepMark::Ok).clicked() {
                self.picked = true;
            }
        }
        if self.picked {
            ui.label(STEP_MARK_EVIDENCE);
        }
    }
}

/// The evidence label [`VerticalTabDemo`] shows once a place has been opened.
const VERTICAL_TAB_EVIDENCE: &str = "place opened";

/// The label the gate reads the probe tab by: the node, then the activity.
const VERTICAL_TAB_PROBE: &str = "trips · Chart";

/// `vertical_tab`: the open places above the spine, one current, one holding
/// an unsaved draft, and one at rest.
#[derive(Default)]
struct VerticalTabDemo {
    opened: bool,
}

impl Component for VerticalTabDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "vertical-tab",
            name: "Vertical tab",
            status: ComponentStatus::Ready,
            probe: Probe {
                role: ProbeRole::Tab,
                label: VERTICAL_TAB_PROBE,
            },
            height: GateHeight::Rung {
                rung: NamedRung::ChromeMd,
                node: None,
            },
            actuation: Some(Actuation {
                focus: FocusTarget::Probe,
                input: ActuationInput::Key(egui::Key::Enter),
                evidence: VERTICAL_TAB_EVIDENCE,
            }),
            solo_size: (300.0, 140.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let places = [
            VerticalTab::new("ranking", "Grid").current(true),
            VerticalTab::new("trips", "Chart").dirty(true),
            VerticalTab::new("by_hour", "SQL"),
        ];
        ui.spacing_mut().item_spacing.y = 0.0;
        for place in places {
            if vertical_tab(ui, place).clicked {
                self.opened = true;
            }
        }
        if self.opened {
            ui.label(VERTICAL_TAB_EVIDENCE);
        }
    }
}

/// The evidence label [`ActivitySwitcherDemo`] shows once an activity has
/// been chosen.
const ACTIVITY_SWITCHER_EVIDENCE: &str = "activity switched";

/// The accessible name of [`ActivitySwitcherDemo`]'s group.
const ACTIVITY_SWITCHER_GROUP: &str = "Activity";

/// `segmented`: the pane header's activity switcher, Grid and Chart with
/// their keys and Model greyed with its reason.
#[derive(Default)]
struct ActivitySwitcherDemo {
    selected: usize,
    switched: bool,
}

impl Component for ActivitySwitcherDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "activity-switcher",
            name: "Activity switcher",
            status: ComponentStatus::Ready,
            probe: Probe {
                role: ProbeRole::RadioButton,
                label: "Chart",
            },
            height: GateHeight::Rung {
                rung: NamedRung::ChromeMd,
                node: None,
            },
            actuation: Some(Actuation {
                focus: FocusTarget::Probe,
                input: ActuationInput::Key(egui::Key::Enter),
                evidence: ACTIVITY_SWITCHER_EVIDENCE,
            }),
            solo_size: (320.0, 100.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let options = [
            SegmentedOption::new("Grid").keystroke("\u{2325}\u{2318}G"),
            SegmentedOption::new("Chart").keystroke("\u{2325}\u{2318}C"),
            SegmentedOption::new("Model")
                .keystroke("\u{2325}\u{2318}M")
                .unavailable("Relate needs two sources. Add another source first."),
        ];
        let drawn = segmented(
            ui,
            Segmented::new(&options, self.selected).accessible_name(ACTIVITY_SWITCHER_GROUP),
        );
        if let Some(i) = drawn.clicked {
            self.selected = i;
            self.switched = true;
        }
        if self.switched {
            ui.label(ACTIVITY_SWITCHER_EVIDENCE);
        }
    }
}

/// The evidence label [`SectionDemo`] shows once a header has been toggled.
const SECTION_EVIDENCE: &str = "section toggled";

/// `section`: the inspector's collapsible group, one open over its body and
/// one closed, each with its count.
struct SectionDemo {
    open: [bool; 2],
    toggled: bool,
}

impl Default for SectionDemo {
    fn default() -> Self {
        Self {
            open: [true, false],
            toggled: false,
        }
    }
}

impl Component for SectionDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "section",
            name: "Section",
            status: ComponentStatus::Ready,
            probe: Probe {
                role: ProbeRole::Button,
                label: "Distribution",
            },
            height: GateHeight::Rung {
                rung: NamedRung::ChromeMd,
                node: None,
            },
            actuation: Some(Actuation {
                focus: FocusTarget::Probe,
                input: ActuationInput::Key(egui::Key::Enter),
                evidence: SECTION_EVIDENCE,
            }),
            solo_size: (320.0, 160.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let distribution = section(
            ui,
            Section::new("Distribution", self.open[0]).count(12),
            |ui| {
                ui.label("Twelve bins, low to high");
            },
        );
        let fields = section(ui, Section::new("Fields", self.open[1]).count(7), |ui| {
            ui.label("fare_amount");
        });
        for (open, toggled) in self
            .open
            .iter_mut()
            .zip([distribution.toggled, fields.toggled])
        {
            if toggled {
                *open = !*open;
                self.toggled = true;
            }
        }
        if self.toggled {
            ui.label(SECTION_EVIDENCE);
        }
    }
}

/// The bins the number specimen draws, low to high.
const FARE_BINS: [u64; 12] = [
    180, 920, 2_410, 3_870, 4_120, 3_050, 1_940, 1_120, 610, 330, 140, 60,
];

/// The top values the category specimen draws, most frequent first.
const PAYMENT_TOP: [(&str, u64); 4] = [
    ("card", 3_120),
    ("cash", 1_410),
    ("dispute", 210),
    ("no charge", 100),
];

/// The names Brightfield gives the two bars. The component draws no text and
/// publishes no name, so the caller names it, as the inspector will.
const FARE_BAR: &str = "Distribution of fare_amount";
const PAYMENT_BAR: &str = "Distribution of payment_type";

/// `distribution_bar`: a number's bins and a category's top values, each with
/// its missing count, and the readout line the caller writes under the bar.
struct DistributionBarDemo;

impl Component for DistributionBarDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "distribution-bar",
            name: "Distribution bar",
            status: ComponentStatus::Ready,
            probe: Probe {
                role: ProbeRole::Label,
                label: FARE_BAR,
            },
            height: GateHeight::Rung {
                rung: NamedRung::RowPreview,
                node: None,
            },
            // The bar senses the pointer only: a hovered bar is reported for
            // the caller's readout, and there is nothing to press.
            actuation: None,
            solo_size: (320.0, 180.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let muted = to_color32(semantic(ui.visuals().dark_mode).text.muted);
        let bars = [
            (
                FARE_BAR,
                DistributionBar::new(Bars::Bins(&FARE_BINS), 412, 19_162),
                "fare_amount · 412 missing",
            ),
            (
                PAYMENT_BAR,
                DistributionBar::new(
                    Bars::Top {
                        values: &PAYMENT_TOP,
                        rest: 570,
                    },
                    0,
                    5_410,
                ),
                "payment_type · 4 of 9 values, the rest as one",
            ),
        ];
        for (name, bar, readout) in bars {
            let drawn = distribution_bar(ui, bar);
            drawn
                .response
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, name));
            ui.label(egui::RichText::new(readout).small().color(muted));
        }
    }
}

/// The evidence label [`MenuItemDemo`] shows once an item has been chosen.
const MENU_EVIDENCE: &str = "menu item chosen";

/// The sentence the greyed specimen item gives.
const FILL_REASON: &str =
    "Fill nulls needs a column with missing values, and this column has none.";

/// The specimen menu's items: label, keystroke, and the reason when greyed.
const MENU_ITEMS: [(&str, Option<&str>, Option<&str>); 4] = [
    ("Sort ascending", Some("S"), None),
    ("Sort descending", Some("⇧S"), None),
    ("Fill nulls", Some("F"), Some(FILL_REASON)),
    ("Rename", Some("R"), None),
];

/// `menu_item` and `menu_separator`, in the card `Popover::show_menu` draws:
/// keyed items, a greyed one, a toggle and a submenu, walked with the
/// caller's cursor as a menu is. Open at rest so the goldens draw it; the
/// button opens it again once dismissed.
#[derive(Default)]
struct MenuItemDemo {
    closed: bool,
    cursor: usize,
    wrap: bool,
    chosen: bool,
}

impl MenuItemDemo {
    /// How many items the cursor walks: the keyed items, the toggle and the
    /// submenu.
    const ITEMS: usize = MENU_ITEMS.len() + 2;
}

impl Component for MenuItemDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "menu-item",
            name: "Menu item",
            status: ComponentStatus::Ready,
            probe: Probe {
                role: ProbeRole::MenuItem,
                label: "Sort ascending",
            },
            height: GateHeight::Rung {
                rung: NamedRung::ChromeMd,
                node: None,
            },
            actuation: Some(Actuation {
                focus: FocusTarget::Probe,
                input: ActuationInput::Key(egui::Key::Enter),
                evidence: MENU_EVIDENCE,
            }),
            solo_size: (320.0, 280.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let anchor = button(ui, Button::new("Column").icon(&icons::CHEVRON_DOWN));
        if anchor.clicked {
            self.closed = !self.closed;
        }
        if self.chosen {
            ui.label(MENU_EVIDENCE);
        }
        // Closed, the menu draws nothing and reads no keys, so Escape, Enter
        // and the arrows reach the rest of the window.
        if self.closed {
            return;
        }
        // A menu item takes no keyboard focus: the caller's cursor is where
        // the keys act, so the keys are read here and not by the items. The
        // Enter that opened the menu from its button chooses nothing.
        let (down, up, enter) = if anchor.clicked {
            (false, false, false)
        } else {
            ui.input(|i| {
                (
                    i.key_pressed(egui::Key::ArrowDown),
                    i.key_pressed(egui::Key::ArrowUp),
                    i.key_pressed(egui::Key::Enter),
                )
            })
        };
        if down {
            self.cursor = (self.cursor + 1) % Self::ITEMS;
        }
        if up {
            self.cursor = (self.cursor + Self::ITEMS - 1) % Self::ITEMS;
        }
        let cursor = self.cursor;
        let wrap = self.wrap;
        let shown = Popover::show_menu(
            ui.ctx(),
            "gallery-menu",
            anchor.response.rect,
            Anchor::Below,
            |ui| {
                let mut picked = None;
                for (i, (label, key, reason)) in MENU_ITEMS.iter().enumerate() {
                    let mut item = MenuItem::new(label).cursor(cursor == i);
                    if let Some(key) = key {
                        item = item.keystroke(key);
                    }
                    if let Some(reason) = reason {
                        item = item.unavailable(reason);
                    }
                    let available = reason.is_none();
                    if menu_item(ui, item).clicked || (enter && cursor == i && available) {
                        picked = Some(i);
                    }
                    if i == 1 {
                        menu_separator(ui);
                    }
                }
                menu_separator(ui);
                let toggle = MENU_ITEMS.len();
                let item = MenuItem::new("Wrap text")
                    .checked(wrap)
                    .cursor(cursor == toggle);
                if menu_item(ui, item).clicked || (enter && cursor == toggle) {
                    picked = Some(toggle);
                }
                let submenu = toggle + 1;
                let item = MenuItem::new("Format").submenu().cursor(cursor == submenu);
                if menu_item(ui, item).clicked || (enter && cursor == submenu) {
                    picked = Some(submenu);
                }
                picked
            },
        );
        if let Some(i) = shown.inner {
            if i == MENU_ITEMS.len() {
                self.wrap = !self.wrap;
            }
            self.chosen = true;
        }
        if shown.dismissed {
            self.closed = true;
        }
    }
}

/// The probe sentence [`TeachingMessageDemo`] resolves by: the command label,
/// the component's own phrase, and the keystroke.
const TEACHING_PROBE: &str = "Filter rows \u{b7} next time, press W";

/// `teaching_message`: the status band's centre line after a command is chosen
/// with the pointer, naming the command and the key that runs it.
struct TeachingMessageDemo;

impl Component for TeachingMessageDemo {
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: "teaching-message",
            name: "Teaching message",
            status: ComponentStatus::Ready,
            probe: Probe {
                role: ProbeRole::Status,
                label: TEACHING_PROBE,
            },
            height: GateHeight::Rung {
                rung: NamedRung::RowGrid,
                node: None,
            },
            // Status readout only: there is nothing to actuate.
            actuation: None,
            solo_size: (360.0, 96.0),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        teaching_message(ui, "Filter rows", "W");
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Every named rung resolves to the token it names — the map cannot
    /// drift from the ladder it points into.
    #[test]
    fn named_rungs_are_the_ladder_values() {
        use meridian_design::{control, spacing};
        assert_eq!(NamedRung::RowDense.value(), spacing::ROW_DENSE);
        assert_eq!(NamedRung::RowGrid.value(), spacing::ROW_GRID);
        assert_eq!(NamedRung::RowPreview.value(), spacing::ROW_PREVIEW);
        assert_eq!(NamedRung::RowComfortable.value(), spacing::ROW_COMFORTABLE);
        assert_eq!(NamedRung::ControlXs.value(), control::HEIGHT_XS);
        assert_eq!(NamedRung::ControlSm.value(), control::HEIGHT_SM);
        assert_eq!(NamedRung::ControlMd.value(), control::HEIGHT_MD);
        assert_eq!(NamedRung::ControlLg.value(), control::HEIGHT_LG);
        assert_eq!(NamedRung::ChromeSm.value(), control::CHROME_SM);
        assert_eq!(NamedRung::ChromeMd.value(), control::CHROME_MD);
        assert_eq!(NamedRung::ChromeLg.value(), control::CHROME_LG);
        assert_eq!(NamedRung::BandHeight.value(), spacing::BAND_HEIGHT);
    }

    /// Every control rung is bound to a spacing row rung by the token
    /// crate's own binding rule — the bridge the gate's height vocabulary
    /// stands on.
    #[test]
    fn control_rungs_are_bound_to_row_rungs() {
        use meridian_design::spacing;
        for rung in [
            NamedRung::ControlXs,
            NamedRung::ControlSm,
            NamedRung::ControlMd,
            NamedRung::ControlLg,
        ] {
            let control = rung.value();
            assert!(
                spacing::ROWS
                    .iter()
                    .any(|row| (row - control).abs() <= spacing::SPACE_2 * 2.0),
                "{} ({control}) is not within one padding pair of any row rung",
                rung.name()
            );
        }
    }

    /// The flag reads as documented: unset off, `0` off, anything else on.
    /// Runs as one test because the environment is process-global.
    #[test]
    fn the_flag_reads_unset_zero_and_set() {
        // Serialised within this one test; no other test reads the variable.
        std::env::remove_var(GALLERY_VAR);
        assert!(!enabled());
        std::env::set_var(GALLERY_VAR, "0");
        assert!(!enabled());
        std::env::set_var(GALLERY_VAR, "1");
        assert!(enabled());
        std::env::remove_var(GALLERY_VAR);
    }
}
