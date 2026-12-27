//! Chart view item registry and the controls rail.

use brightfield_keys::BindingContext;
use brightfield_workbench::registry::{DockSide, Slot};
use brightfield_workbench::{
    chrome, EmptyState, Icon, Item, ItemCtx, ItemId, ItemRegistry, ItemSpec, PaneKey, Subject, Verb,
};
use meridian_design::{semantic, spacing};

use super::ChartDoc;
use crate::chart_item::ChartItem;

// ---------------------------------------------------------------------------
// The registry: the one declaration of this view's shape.
// ---------------------------------------------------------------------------

/// The composited dashboard — the view's centre pane.
pub const CHART: ItemId = ItemId::new("chart-canvas");
/// The controls rail.
pub const CONTROLS: ItemId = ItemId::new("chart-controls");

/// Add this view's item ids to the process's layout vocabulary.
///
/// Called at boot from [`crate::window::MeridianApp`], before any layout file
/// could be read. Idempotent, so a test binary that builds two windows neither
/// falls over nor grows the vocabulary.
///
/// The ids come from [`chart_registry`] and nowhere else. The protocol view
/// learned that the hard way: a hand-written `static [ItemId; 4]` beside its
/// registry was a second declaration of the view's shape, one a fifth pane could
/// be added to the registry without.
///
/// Published from the gallery-*inclusive* registry, whatever the dev flag
/// says: a layout saved while the gallery flag was on names its pane, and an
/// id that stops being published makes that whole file unloadable. The pane
/// itself stays flag-gated — an unpublished id corrupts the file, an
/// uninstantiated item merely draws the orphan-pane treatment.
pub fn publish_item_ids() {
    chart_registry_with(true).publish_ids();
    // The one inspector is the right rail's pane and no document's item: the
    // window draws it from this document's panes and the protocol's. It is
    // published with this view's ids because the rail holds this view's
    // inspector.
    // The ledger's retired Rows pane is published beside it: no item is made
    // under it, and a layout saved while the ledger had it names it, which an
    // unpublished id would make unloadable.
    ItemId::publish(&[
        brightfield_workbench::arrangement::INSPECTOR,
        crate::data_grid::ROWS,
    ]);
}

/// The chart pane's address — the key its Vello texture slot is filed under.
pub(super) const CHART_PANE: PaneKey = PaneKey::new(CHART);

/// The controls rail's share of the window. Declared once and read twice: the
/// registry lays the dock out with it, and
/// [`chart_window_size`](crate::window::chart_window_size) sizes the window from
/// it. It replaces three numbers that disagreed — a panel pinned at 180 logical
/// points, a `window_size` that budgeted 214 for it, and a `main.rs` that
/// budgeted 200.
pub(crate) const CONTROLS_SHARE: f32 = 0.2;

/// The rail's icon is a *name*, resolved to paint at draw time. The Meridian
/// icon set has not landed in this workspace's chrome, so the chrome reserves
/// the glyph's box without painting into it. The chart pane's icon is the
/// mark kind's own, named by [`ChartItem`].
const ICON_CONTROLS: Icon = Icon("sliders");

/// The chart document's registry: the chart canvas, its data-grid peer, the
/// controls rail, the spec editor, the Versions panel and the operation panel,
/// where each sits, and the verbs that show and hide them.
///
/// This is the **only** declaration of this document's panes. The window's
/// default arrangement ([`window_tree`](brightfield_workbench::window_tree)),
/// the live item map ([`ItemRegistry::instantiate`]) and the published id
/// vocabulary ([`ItemRegistry::publish_ids`], via [`publish_item_ids`]) are
/// derived from this list, so a pane cannot be added to one and forgotten in
/// another.
#[must_use]
pub fn chart_registry() -> ItemRegistry<ChartDoc> {
    chart_registry_with(crate::gallery::enabled())
}

/// [`chart_registry`] with the gallery decision explicit — the form the
/// contract tests hold both arrangements through, without touching the
/// process environment. `gallery: true` appends the dev gallery tab
/// ([`crate::gallery::gallery_spec`]); `false` is the shipping arrangement.
#[must_use]
pub fn chart_registry_with(gallery: bool) -> ItemRegistry<ChartDoc> {
    let mut specs = vec![
        ItemSpec {
            id: CHART,
            slot: Slot::Centre,
            toggle: None,
            make: || Box::new(ChartItem::new()),
        },
        crate::data_grid::data_grid_spec(),
        ItemSpec {
            id: CONTROLS,
            slot: Slot::Rail {
                side: DockSide::Right,
                share: CONTROLS_SHARE,
            },
            toggle: Some(Verb::new("toggle-inspector-rail")),
            make: || Box::new(ControlsPane),
        },
        crate::editor::editor_spec(),
        crate::versions::versions_spec(),
        crate::operation_panel::operation_spec(),
    ];
    if gallery {
        specs.push(crate::gallery::gallery_spec());
    }
    ItemRegistry::new(specs)
}

// ---------------------------------------------------------------------------
// The controls rail. (The chart pane is [`ChartItem`], in its own module.)
// ---------------------------------------------------------------------------

/// The controls rail: the native egui widgets the render trait does not cover.
///
/// A unit struct for the same reason [`ChartItem`] holds no document handle —
/// the values these widgets drive belong to the document, because the chart
/// pane reads them.
struct ControlsPane;

impl Item<ChartDoc> for ControlsPane {
    fn item_id(&self) -> ItemId {
        CONTROLS
    }

    /// No affordance here on purpose: this rail sits beside the front door,
    /// and two buttons offering different things on a first launch is a
    /// choice nobody asked to make. It says what fills it and points at the
    /// pane that offers the way in.
    fn empty_state(&self, doc: &ChartDoc) -> Option<EmptyState> {
        doc.is_empty().then(|| {
            EmptyState::new(
                ICON_CONTROLS,
                "No dashboard to control",
                "These controls act on a composed dashboard. Open one from the \
                 chart pane.",
            )
        })
    }

    fn describe(&self, _doc: &ChartDoc) -> Subject {
        Subject::new("Controls", ICON_CONTROLS, BindingContext::Workspace)
    }

    fn ui(&mut self, doc: &mut ChartDoc, ui: &mut egui::Ui, cx: &mut ItemCtx<'_>) {
        // The legend that used to sit above these controls is gone for good:
        // a hardcoded "Series A/B/C" swatch block duplicated the chart's own
        // legend and, being fixed at three series, mislabelled a single-series
        // bar chart. The one legend is [`crate::legend`]'s margin panel,
        // drawn by the chart pane from each chart's real series.
        //
        // The slider is two things depending on what the spec declared. A
        // spec with a slider-backed scalar param gets one slider **per
        // declared param**, labelled with the param's name, spanning the
        // widget's own range, and wired through the coordinator seam — a drag
        // is an `Interaction::SetParam`, a pushed value and a re-query, never
        // a Rust-side filter. A spec with no declared params draws no slider at
        // all.
        // Whether any slider here is under the pointer's drag this frame,
        // which holds the region runs until it lets go.
        crate::inputs::sync_page_inputs(doc);
        let mut dragging = false;
        let params = doc.composed.params.clone();
        if doc.is_live() && !params.is_empty() {
            for control in params {
                ui.label(&control.name);
                let mut value = control.value;
                let mut slider = egui::Slider::new(&mut value, control.min..=control.max);
                if let Some(step) = control.step {
                    slider = slider.step_by(step);
                }
                let response = ui.add(slider);
                dragging |= response.dragged();
                if response.changed() && (value - control.value).abs() > f64::EPSILON {
                    doc.set_param(&control.name, value);
                }
            }
        }
        // The other slider: an interval slider writes a SELECTION, not a
        // param, so it dispatches an `Interaction::Select` carrying the same
        // structured interval clause a plot brush pushes — which is what puts
        // a sustained drag on the pre-aggregated path.
        //
        // Three things separate it from the param slider above. Its handle is
        // read out of the document's own drag state rather than re-seeded from
        // the composition, so under a drag it shows the POINTER's value and
        // not the last completed query's. It records rather than dispatches:
        // the pump below sends at most one value per slider per frame, newest
        // only. And it never touches the spec — no buffer, no file, no dirty
        // flag moves, because a selection is live state and not an edit.
        let intervals = doc.composed.intervals.clone();
        doc.interval_slider_rects.clear();
        if doc.is_live() && !intervals.is_empty() {
            for control in &intervals {
                ui.label(control.label.as_deref().unwrap_or(&control.selection));
                let mut value = doc.interval_drags.shown(control.key(), control.value);
                let mut slider = egui::Slider::new(&mut value, control.min..=control.max);
                if let Some(step) = control.step {
                    slider = slider.step_by(step);
                }
                let response = ui.add(slider);
                dragging |= response.dragged();
                doc.interval_slider_rects
                    .push((control.key().to_string(), response.rect));
                if response.changed() {
                    doc.note_interval_drag(control, value);
                }
            }
            if doc.pump_interval_drags(&intervals) > 0 || doc.interval_drags.any_pending() {
                // A drag that outran its queries has work left; keep frames
                // coming so the next one goes out without waiting on a
                // pointer event that may never arrive.
                ui.ctx().request_repaint();
            }
        }
        doc.set_input_dragging(dragging || doc.page_inputs.dragging);
        if crate::devtools::enabled() {
            ui.add_space(spacing::CONTROL_GAP);
            let sem = semantic(cx.mode.is_dark());
            ui.label(
                egui::RichText::new(format!(
                    "{}×{} logical",
                    doc.composed.width, doc.composed.height
                ))
                .monospace()
                .color(chrome::colour(sem.text.muted)),
            );
        }
    }
}

/// A held clause as the selection readout writes it: as its SQL, except that a
/// region's cells read as their columns, their count and their grid, such as
/// `longitude, latitude in 212 of 100×100 cells`, where the SQL lists each
/// cell. An `And` or `Or` around one is written as the SQL writes it.
pub(super) fn readable_clause(clause: &brightfield_engine::SqlPredicate) -> String {
    use brightfield_engine::SqlPredicate as P;
    let joined = |parts: &[P], op: &str, empty: &str| {
        if parts.is_empty() {
            return empty.to_string();
        }
        let parts: Vec<String> = parts.iter().map(readable_clause).collect();
        format!("({})", parts.join(op))
    };
    match clause {
        P::Cells {
            x,
            y,
            extent,
            cells,
        } => format!(
            "{x}, {y} in {} of {}\u{d7}{} cells",
            cells.len(),
            extent.bins,
            extent.bins
        ),
        P::And(parts) => joined(parts, " AND ", "TRUE"),
        P::Or(parts) => joined(parts, " OR ", "FALSE"),
        other => other.to_string(),
    }
}
