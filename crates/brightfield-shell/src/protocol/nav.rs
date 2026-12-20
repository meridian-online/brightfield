//! Keyboard grammar, cursor movement, drilling, folding (families, SQL CTEs,
//! and chain contraction), yanking, and verb dispatch on [`ProtocolModel`].

use std::collections::{BTreeMap, BTreeSet};

use brightfield_keys::BindingContext;
use brightfield_protocol::graph::{AssetId, AssetKind, SeamKind, StepId};
use brightfield_protocol::layout::Flow;
use brightfield_protocol::{Dir, FoldOutcome};
use brightfield_workbench::channel::ShelfChannel;

use super::ProtocolModel;

// ---------------------------------------------------------------------------
// Key dispatch — routed through the brightfield-keys registry.
// ---------------------------------------------------------------------------

/// Build the Protocol-context keystroke → verb-longname table from the
/// `brightfield-keys` registry, so the binding definitions are the single source
/// of truth (not a map duplicated here). Keyed by the registry's keystroke
/// strings (`"h"`, `"z a"`, `"shift-s"`, …).
pub(super) fn protocol_key_table() -> BTreeMap<String, &'static str> {
    let mut table = BTreeMap::new();
    for verb in brightfield_keys::registry::registry() {
        for spec in &verb.binding_specs {
            if spec.context == BindingContext::Protocol {
                table.insert(spec.keystrokes.to_string(), verb.longname);
            }
        }
    }
    table
}

/// The `remove-step` verb's longname: the registry's, spelled once here.
pub const REMOVE_STEP: &str = "remove-step";

/// The `open-sources-browser` verb's longname: the registry's, spelled once here.
pub const OPEN_SOURCES_BROWSER: &str = "open-sources-browser";

/// The `organise-joins` verb's longname: the registry's, spelled once here.
pub const ORGANISE_JOINS: &str = "organise-joins";

/// The `pick-step` verb's longname: the registry's, spelled once here.
pub const PICK_STEP: &str = "pick-step";

/// The keystrokes the registry binds `remove-step` to in the Protocol context,
/// which [`ProtocolModel::feed_events`] reads as a chord of two `d`s.
pub(super) const REMOVE_STEP_KEYS: &str = "d d";

/// The verbs that put the Outline's column on a channel of the hero's shelf,
/// each with its channel. Their keys are the registry's (`z x`, `z y`, `z c`),
/// read through `protocol_key_table` as the other Protocol bindings are; what
/// is declared here is which channel each verb names.
pub const PUT_COLUMN_VERBS: [(ShelfChannel, &str); 3] = [
    (ShelfChannel::X, "put-column-on-x"),
    (ShelfChannel::Y, "put-column-on-y"),
    (ShelfChannel::Colour, "put-column-on-colour"),
];

/// The channel `verb` puts the Outline's column on, or `None` for a verb that
/// is not one of [`PUT_COLUMN_VERBS`].
#[must_use]
pub fn put_column_channel(verb: &str) -> Option<ShelfChannel> {
    PUT_COLUMN_VERBS
        .iter()
        .find(|(_, v)| *v == verb)
        .map(|(channel, _)| *channel)
}

/// The second key of a `z` chord as the registry spells it — `Key::A` → `"a"`
/// in `"z a"`. Only the letters a `z` chord in the registry ends in.
pub(super) fn chord_letter(key: egui::Key) -> Option<&'static str> {
    use egui::Key;
    Some(match key {
        Key::A => "a",
        Key::X => "x",
        Key::Y => "y",
        Key::C => "c",
        _ => return None,
    })
}

/// Map an egui key press to the registry keystroke token it stands for in the
/// Protocol context (`Key::H` → `"h"`, shift+`S` → `"shift-s"`). `z` is handled
/// as the prefix of its chords by the caller, not here.
fn key_token(key: egui::Key, mods: egui::Modifiers) -> Option<&'static str> {
    use egui::Key;
    Some(match key {
        Key::H => "h",
        Key::L => "l",
        Key::J => "j",
        Key::K => "k",
        Key::Y => "y",
        Key::Enter => "enter",
        Key::Escape => "escape",
        Key::S if mods.shift => "shift-s",
        Key::S if mods.is_none() => "s",
        Key::A if mods.shift_only() => "shift-a",
        Key::O if mods.is_none() => "o",
        _ => return None,
    })
}

impl ProtocolModel {
    /// Whether the canvas shows the unfolded family.
    #[must_use]
    pub fn is_expanded(&self) -> bool {
        self.display_expanded
    }

    /// Whether the canvas draws each SQL step's CTEs as nodes of their own.
    #[must_use]
    pub fn is_cte_expanded(&self) -> bool {
        self.cte_expanded
    }

    /// Whether the canvas draws each run of single hand-offs as the one asset it
    /// ends at.
    #[must_use]
    pub fn is_chain_contracted(&self) -> bool {
        self.chain_contracted
    }

    /// Whether `id` is a node the chain fold would absorb — the cursor positions
    /// the chain half of `za` answers to, and the ones whose ring the canvas has
    /// to redirect while the fold is open.
    ///
    /// Read off the two graphs rather than recomputed: a node the collapsed
    /// canvas has and the contracted canvas does not is, by construction,
    /// absorbed into a chain.
    #[must_use]
    pub fn is_absorbed_by_a_chain(&self, id: &AssetId) -> bool {
        self.graph_collapsed.nodes.contains_key(id) && !self.graph_contracted.nodes.contains_key(id)
    }

    /// Where the selection's ring belongs on the canvas.
    ///
    /// Normally the selection itself. While the chain fold is open the selection
    /// may name a node the fold absorbed — the rail still lists it, the nav
    /// still walks to it, the Operator still answers for it, because all three
    /// read the uncollapsed graph — and there is no rectangle under that id to
    /// ring. This resolves it to the node it was folded **into**, so a keyboard
    /// walk through an absorbed run lights the asset that run produced rather
    /// than lighting nothing at all.
    ///
    /// It is not the whole of the asymmetry — see the note on
    /// [`ProtocolModel::is_absorbed_by_a_chain`]'s callers — but it is the half
    /// that decides whether the fold is navigable.
    #[must_use]
    pub fn selection_site(&self) -> Option<AssetId> {
        let sel = self.selected()?.clone();
        if !self.chain_contracted || self.layout.positions.contains_key(&sel) {
            return Some(sel);
        }
        brightfield_protocol::chain_tails(&self.graph_collapsed)
            .get(&sel)
            .cloned()
            .or(Some(sel))
    }

    /// The invariant both canvas folds are held to: **armed only while the graph
    /// each names is the one on screen** — see
    /// [`ProtocolModel::displayed_graph`].
    ///
    /// Identity, not equality: it asks whether `displayed_graph` returned *this
    /// struct's* `graph_exploded` / `graph_contracted`, so a scope or a full
    /// graph that happened to compare equal could not satisfy it. It also
    /// rejects both flags being up at once, which no picture could show.
    #[cfg(test)]
    fn folds_are_on_screen(&self) -> bool {
        let shown = self.displayed_graph();
        match (self.cte_expanded, self.chain_contracted) {
            // Two flags, one canvas: no graph in this struct is both.
            (true, true) => false,
            (true, false) => std::ptr::eq(shown, &self.graph_exploded),
            (false, true) => std::ptr::eq(shown, &self.graph_contracted),
            (false, false) => true,
        }
    }

    /// Point the selection (and nav cursor) at `id` — the shared entry a canvas
    /// click and an outline-row click both route through. When selecting an
    /// asset outside an active step drill, clear `step_drill` and restore
    /// `scope_graph` from `nav.breadcrumb()`.
    pub fn select_id(&mut self, id: AssetId) {
        if self.step_drill.is_some()
            && !self
                .scope_graph
                .as_ref()
                .is_some_and(|g| g.nodes.contains_key(&id))
        {
            self.step_drill = None;
            self.scope_graph = self.nav.breadcrumb().last().map(|parent| {
                let keep = brightfield_protocol::graph::lineage(&self.graph_collapsed, parent);
                brightfield_protocol::graph::induced_subgraph(&self.graph_collapsed, &keep)
            });
            self.recompute_layout();
        }
        self.nav.focus(&id);
        self.select_on_spine(Some(id));
        self.yank_flash = None;
    }

    /// **Put the Steps sheet's cursor on row `at` and select what its step
    /// makes**, as a click on the row does: the first node the step makes that
    /// is not a source, as a click on the step's row in the spine finds it.
    /// Answers that node, for the canvas to show, or `None` for a row past the
    /// last or a step that makes no node, such as a check, whose row the cursor
    /// still moves to.
    pub fn select_sheet_row(&mut self, at: usize) -> Option<AssetId> {
        if at >= self.sheet.len() {
            return None;
        }
        self.sheet.set_cursor(at);
        let step = self.sheet.rows().get(at)?.name.clone();
        let id = self
            .spine_graph()
            .nodes
            .iter()
            .find(|(_, n)| n.kind != AssetKind::Source && n.step.as_deref() == Some(step.as_str()))
            .map(|(id, _)| id.clone())?;
        self.select_id(id.clone());
        Some(id)
    }

    /// Flip the reading axis and re-lay-out. The nav's spatial geometry is
    /// re-seeded so `hjkl` follow the new axis, and the selection is re-framed —
    /// a transpose is the most disruptive layout change, so (like the drill
    /// actions) it re-centres the selection rather than leaving it off-screen.
    pub fn toggle_flow(&mut self) {
        self.flow = match self.flow {
            Flow::Vertical => Flow::Horizontal,
            Flow::Horizontal => Flow::Vertical,
        };
        self.sync_nav_geometry();
        self.recompute_layout();
        self.request_frame();
    }

    /// Drain a pending yank (the address to copy to the clipboard), if any.
    pub fn take_yank_request(&mut self) -> Option<AssetId> {
        self.yank_request.take()
    }

    /// Feed one frame's egui events, dispatching key presses through the
    /// registry grammar. Returns whether anything changed (a repaint cue).
    ///
    /// `canvas_node` is the node whose view the window's canvas holds —
    /// [`crate::window::CanvasHolds::node`] — passed through to any verb that
    /// needs a subject and finds no explicit selection. See
    /// [`ProtocolModel::has_selection`] for why one can be missing on a window
    /// with something plainly on screen.
    pub fn feed_events(&mut self, events: &[egui::Event], canvas_node: Option<&AssetId>) -> bool {
        let mut changed = false;
        for event in events {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            {
                changed |= self.feed_key(*key, *modifiers, canvas_node);
            }
        }
        changed
    }

    /// Dispatch a single key press. Handles the `z` chords: `z a` folds, and
    /// `z` then a channel's letter puts the Outline's column on that channel.
    fn feed_key(
        &mut self,
        key: egui::Key,
        mods: egui::Modifiers,
        canvas_node: Option<&AssetId>,
    ) -> bool {
        // Resolve a pending `z` and the key after it to the verb the registry
        // binds to the pair.
        if self.pending_z {
            self.pending_z = false;
            if let Some(verb) = self.chord_verb(key) {
                return self.key_dispatch(verb, canvas_node);
            }
            // Otherwise fall through and treat this key normally.
        }
        if key == egui::Key::Z {
            self.pending_z = true;
            self.pending_d = false;
            return false;
        }
        // `d d`, as vim deletes a line: the first `d` waits for the second, and
        // any other key lets it go and is treated as itself.
        if key == egui::Key::D && mods.is_none() {
            if std::mem::take(&mut self.pending_d) {
                if let Some(verb) = self.key_table.get(REMOVE_STEP_KEYS).copied() {
                    return self.key_dispatch(verb, canvas_node);
                }
                return false;
            }
            self.pending_d = true;
            return false;
        }
        self.pending_d = false;
        // `t` transposes the reading axis — the keyboard twin of the "flow: …"
        // click control.
        if key == egui::Key::T {
            self.toggle_flow();
            return true;
        }
        // Backspace is a plain-key fallback for the widen/reset that Esc drives —
        // an ordinary hardware key that always reaches the app, so widening never
        // depends on a remapped or app-synthesized Escape arriving intact.
        if key == egui::Key::Backspace {
            return self.drill_out();
        }
        let Some(token) = key_token(key, mods) else {
            return false;
        };
        match self.key_table.get(token).copied() {
            Some(verb) => self.key_dispatch(verb, canvas_node),
            None => false,
        }
    }

    /// [`Self::dispatch`] for a verb a key resolved to, noting the verb as the
    /// one its key performed when the model has an arm for it.
    pub(super) fn key_dispatch(
        &mut self,
        verb: &'static str,
        canvas_node: Option<&AssetId>,
    ) -> bool {
        let performed = self.perform(verb, canvas_node);
        if performed.is_some() {
            self.keys_answered.push(verb);
        }
        performed.unwrap_or(false)
    }

    /// The verbs a key performed since this was last called, the open column
    /// list's among them, oldest first.
    pub fn take_keys_answered(&mut self) -> Vec<&'static str> {
        std::mem::take(&mut self.keys_answered)
    }

    /// Dispatch a resolved verb longname to the model action. Returns whether
    /// state changed. The four motion verbs are bound to fixed vim keys; each
    /// maps to that key's **pixel direction**, and [`brightfield_protocol::ProtocolNav::move_dir`]
    /// resolves the direction to a producer/consumer or sibling by the flow — so
    /// `h`/`l` and `j`/`k` always move along the drawn layout.
    ///
    /// Public because it is now the *second* way a verb reaches the model: a
    /// keystroke resolves through [`ProtocolModel::feed_events`], and a control
    /// a pane declares in its [`brightfield_workbench::Subject`] arrives as a
    /// [`Request::Verb`](brightfield_workbench::Request) the shell drains after
    /// the frame. Both land here, so a click and a keystroke cannot drift into
    /// two implementations of one verb.
    ///
    /// `canvas_node` is threaded through from [`ProtocolModel::feed_events`] /
    /// the window's own `apply` for the one verb that reads it today,
    /// `yank-address` — see `ProtocolModel::yank`.
    pub fn dispatch(&mut self, verb: &str, canvas_node: Option<&AssetId>) -> bool {
        self.perform(verb, canvas_node).unwrap_or(false)
    }

    /// Perform `verb`, and answer whether state changed, or `None` for a verb
    /// the model has no arm for. A caller that must tell "nothing changed" from
    /// "not one of mine" reads the difference; [`Self::dispatch`] does not.
    pub fn perform(&mut self, verb: &str, canvas_node: Option<&AssetId>) -> Option<bool> {
        Some(match verb {
            "protocol-producer" => self.move_dir(Dir::Left), // h
            "protocol-consumer" => self.move_dir(Dir::Right), // l
            "protocol-sibling-next" => {
                if self.show_sheet {
                    let moved = self.sheet.cursor_down();
                    if moved {
                        if let Some(name) = self.sheet.selected().map(|r| r.name.clone()) {
                            self.select_step(name);
                            self.request_frame();
                        }
                    }
                    moved
                } else {
                    self.move_dir(Dir::Down) // j
                }
            }
            "protocol-sibling-prev" => {
                if self.show_sheet {
                    let moved = self.sheet.cursor_up();
                    if moved {
                        if let Some(name) = self.sheet.selected().map(|r| r.name.clone()) {
                            self.select_step(name);
                            self.request_frame();
                        }
                    }
                    moved
                } else {
                    self.move_dir(Dir::Up) // k
                }
            }
            "toggle-fold" => self.toggle_fold(),
            "protocol-drill-in" => self.drill_in(),
            "protocol-drill-out" => self.drill_out(),
            "open-steps-sheet" => {
                // Toggle, so `S` both opens and closes the sheet — pressing it
                // again is the obvious way back to the canvas (Esc/Backspace also
                // close it via drill_out).
                self.show_sheet = !self.show_sheet;
                if self.show_sheet {
                    if let Some(step) = self.picked_step().cloned() {
                        if let Some(pos) = self.sheet.rows().iter().position(|r| r.name == step) {
                            self.sheet.set_cursor(pos);
                        }
                    }
                }
                true
            }
            PICK_STEP => self.pick_step(canvas_node),
            "yank-address" => self.yank(canvas_node),
            REMOVE_STEP => self.ask_remove(),
            OPEN_SOURCES_BROWSER => {
                self.browser_ask = true;
                true
            }
            ORGANISE_JOINS => {
                self.organise_ask = true;
                true
            }
            other => self.put_outline_column(put_column_channel(other)?),
        })
    }

    /// `s`: pick the selected asset's producing step, or the earliest-indexed
    /// step reading an external input.
    fn pick_step(&mut self, canvas_node: Option<&AssetId>) -> bool {
        let target = match self.pick.as_ref() {
            Some(super::Pick::Asset(id)) => Some(id.clone()),
            Some(super::Pick::Step(_)) => return false,
            None => canvas_node.cloned(),
        };
        let Some(id) = target else {
            return false;
        };
        let Some(step) = self.step_for_asset(&id) else {
            return false;
        };
        self.select_step(step);
        self.request_frame();
        true
    }

    /// Resolve an asset node to its producing step, or the earliest-indexed
    /// step that reads it when the asset is an external input.
    fn step_for_asset(&self, id: &AssetId) -> Option<StepId> {
        let graph = if self.graph_collapsed.nodes.contains_key(id) {
            &self.graph_collapsed
        } else {
            self.displayed_graph()
        };
        let node = graph.nodes.get(id)?;
        if node.kind != AssetKind::Source {
            if let Some(step) = &node.step {
                return Some(step.clone());
            }
        }
        let first_reader = graph
            .edges
            .iter()
            .filter(|e| e.from == *id)
            .filter_map(|e| {
                e.via
                    .as_ref()
                    .or_else(|| graph.nodes.get(&e.to).and_then(|n| n.step.as_ref()))
            })
            .min_by_key(|step| {
                (
                    graph.seams.get(*step).map_or(usize::MAX, |s| s.index),
                    step.as_str(),
                )
            })
            .cloned();
        first_reader.or_else(|| node.step.clone())
    }

    /// Return the assets participating in `step` within `self.graph_collapsed`
    /// (nodes produced by `step` and endpoints of edges with `via == step`).
    fn collapsed_step_part(&self, step: &str) -> BTreeSet<AssetId> {
        let mut keep = BTreeSet::new();
        for node in self.graph_collapsed.nodes.values() {
            if node.step.as_deref() == Some(step) {
                keep.insert(node.id.clone());
            }
        }
        for edge in &self.graph_collapsed.edges {
            if edge.via.as_deref() == Some(step) {
                keep.insert(edge.from.clone());
                keep.insert(edge.to.clone());
            }
        }
        keep
    }

    /// Move the cursor one node in the pressed vim direction (resolved to the
    /// on-screen producer/consumer/sibling by the flow); on a real move, re-sync
    /// the selection from the cursor. Under `Pick::Step`, pick the nearest
    /// participating or layout neighbour in `dir` and return to `Pick::Asset`.
    fn move_dir(&mut self, dir: Dir) -> bool {
        if let Some(step) = self.picked_step().cloned() {
            let parts = self.step_part_nodes(&step);
            let target = self.nearest_asset_from_step(&parts, dir);
            if let Some(next) = target {
                self.nav.focus(&next);
                self.select_on_spine(Some(next));
                self.yank_flash = None;
                self.request_frame();
                return true;
            }
            if let Some(cursor) = self.nav.cursor().cloned() {
                self.select_on_spine(Some(cursor));
                self.yank_flash = None;
                self.request_frame();
                return true;
            }
            return false;
        }
        if self.nav.move_dir(dir) {
            self.select_on_spine(self.nav.cursor().cloned());
            self.yank_flash = None;
            self.request_frame();
            true
        } else {
            false
        }
    }

    /// Pick the nearest asset node to `parts` in direction `dir`, preferring
    /// nodes inside `parts` that sit in `dir`, then any layout node in `dir`,
    /// then the nearest node inside `parts`.
    fn nearest_asset_from_step(&self, parts: &BTreeSet<AssetId>, dir: Dir) -> Option<AssetId> {
        let mut sum_x = 0.0;
        let mut sum_y = 0.0;
        let mut count = 0.0;
        for id in parts {
            if let Some(r) = self.layout.positions.get(id) {
                sum_x += r.x + r.width * 0.5;
                sum_y += r.y + r.height * 0.5;
                count += 1.0;
            }
        }
        if count == 0.0 {
            return parts
                .iter()
                .find(|id| self.graph_collapsed.nodes.contains_key(*id))
                .cloned();
        }
        let (cx, cy) = (sum_x / count, sum_y / count);
        let in_dir = |dx: f64, dy: f64| match dir {
            Dir::Left => dx < -1e-3,
            Dir::Right => dx > 1e-3,
            Dir::Up => dy < -1e-3,
            Dir::Down => dy > 1e-3,
        };
        let pick_best = |in_parts_only: bool, require_dir: bool| -> Option<AssetId> {
            self.layout
                .positions
                .iter()
                .filter(|(id, _)| {
                    self.graph_collapsed.nodes.contains_key(*id)
                        && (!in_parts_only || parts.contains(*id))
                })
                .filter_map(|(id, r)| {
                    let dx = (r.x + r.width * 0.5) - cx;
                    let dy = (r.y + r.height * 0.5) - cy;
                    if require_dir && !in_dir(dx, dy) {
                        return None;
                    }
                    let dist = dx * dx + dy * dy;
                    Some((dist, id))
                })
                .min_by(|(da, a), (db, b)| da.total_cmp(db).then_with(|| a.cmp(b)))
                .map(|(_, id)| id.clone())
        };
        pick_best(true, true)
            .or_else(|| pick_best(false, true))
            .or_else(|| pick_best(true, false))
            .or_else(|| pick_best(false, false))
    }

    /// Signal that the selection moved under keyboard control, so the canvas
    /// should bring the newly-selected node back into frame if it has scrolled
    /// out of (or near the edge of) the visible viewport.
    pub(crate) fn request_frame(&mut self) {
        self.frame_gen = self.frame_gen.wrapping_add(1);
    }

    /// A monotonic counter that changes each time a keyboard move re-selects a
    /// node — the canvas compares it against the last node it framed and scrolls
    /// the selection into view when it differs.
    #[must_use]
    pub fn frame_gen(&self) -> u64 {
        self.frame_gen
    }

    /// `Enter` — drill into the selected node: push the (deduped) breadcrumb and
    /// focus the canvas on that node's full transitive lineage (every ancestor
    /// upstream that feeds it + every descendant downstream it feeds + the node
    /// itself), re-laid-out and re-rastered so the scope change is visible. A
    /// repeated `Enter` on the same node is a no-op.
    ///
    /// **Drilling closes an open canvas fold; it does not suspend it.** The
    /// scope is induced over the collapsed graph, so the CTEs (or the contracted
    /// chains) leave the screen at this keystroke either way — the only question
    /// is whether the flag leaves with them. Left standing it would put them
    /// back on a later `Esc`, at a
    /// moment the user pressed nothing that means "explode". See
    /// [`ProtocolModel::displayed_graph`] for why `display_expanded` is not
    /// treated the same way.
    fn drill_in(&mut self) -> bool {
        if let Some(step) = self.picked_step().cloned() {
            if self.step_drill.as_deref() == Some(step.as_str()) {
                return false;
            }
            let keep = self.collapsed_step_part(&step);
            if keep.is_empty() {
                return false;
            }
            self.cte_expanded = false;
            self.chain_contracted = false;
            self.scope_graph = Some(brightfield_protocol::graph::induced_subgraph(
                &self.graph_collapsed,
                &keep,
            ));
            self.step_drill = Some(step);
            self.yank_flash = None;
            self.request_frame();
            self.recompute_layout();
            return true;
        }
        if !self.nav.drill_in() {
            return false;
        }
        // Replacing a step drill with an asset lineage drill clears step_drill
        // so Esc pops nav.breadcrumb() cleanly instead of stranding the node.
        self.step_drill = None;
        self.cte_expanded = false;
        self.chain_contracted = false;
        if let Some(focus) = self.nav.cursor().cloned() {
            let keep = brightfield_protocol::graph::lineage(&self.graph_collapsed, &focus);
            self.scope_graph = Some(brightfield_protocol::graph::induced_subgraph(
                &self.graph_collapsed,
                &keep,
            ));
            self.select_on_spine(Some(focus));
            self.yank_flash = None;
        }
        self.request_frame();
        self.recompute_layout();
        true
    }

    /// `Esc` — close the steps sheet if open, else pop one drill level: re-scope
    /// the canvas to the parent crumb's neighbourhood, or clear the scope back to
    /// the whole graph at the root.
    fn drill_out(&mut self) -> bool {
        if self.show_sheet {
            self.show_sheet = false;
            return true;
        }
        if let Some(step) = self.step_drill.take() {
            let inside_step_scope = self.picked_step().map(String::as_str) == Some(step.as_str())
                || self.selected().is_some_and(|id| {
                    self.scope_graph
                        .as_ref()
                        .is_some_and(|g| g.nodes.contains_key(id))
                });
            self.scope_graph = self.nav.breadcrumb().last().map(|parent| {
                let keep = brightfield_protocol::graph::lineage(&self.graph_collapsed, parent);
                brightfield_protocol::graph::induced_subgraph(&self.graph_collapsed, &keep)
            });
            if inside_step_scope {
                self.select_step(step);
            }
            self.request_frame();
            self.recompute_layout();
            return true;
        }
        if !self.nav.drill_out() {
            return false;
        }
        match self.nav.breadcrumb().last().cloned() {
            Some(parent) => {
                let keep = brightfield_protocol::graph::lineage(&self.graph_collapsed, &parent);
                self.scope_graph = Some(brightfield_protocol::graph::induced_subgraph(
                    &self.graph_collapsed,
                    &keep,
                ));
                self.select_on_spine(Some(parent));
            }
            None => {
                self.scope_graph = None;
                self.select_on_spine(self.nav.cursor().cloned());
            }
        }
        self.yank_flash = None;
        self.request_frame();
        self.recompute_layout();
        true
    }

    /// `za` — open or close the detail under the cursor, swapping the displayed
    /// graph and invalidating the layout so the canvas visibly re-lays-out.
    ///
    /// Three things fold, resolved by what the cursor is on:
    /// - a **family tile** unfolds to its members (the original behaviour);
    /// - a node **produced by a `sql:` step** opens that statement's CTEs onto
    ///   the canvas, so the joins inside the step are lineage rather than one
    ///   rectangle;
    /// - a node a **run of single hand-offs would absorb** contracts every such
    ///   run on the canvas to the asset it ends at. The cursor lands on the thing
    ///   that folds away, which is the ordinary meaning of a fold key.
    ///
    /// The three are resolved in that order, and the order is what keeps the
    /// third from shadowing the second: the crosswalk's one CTE-bearing relation
    /// is also the head of a chain, so a chain arm tried first would make the CTE
    /// fold unreachable from the only cursor position it answers to.
    ///
    /// All are the same verb, deliberately. `protocol_key_table` is a
    /// `BTreeMap` keyed by keystroke string, so a second Protocol-context verb
    /// bound to `z a` would silently overwrite the first and which one survived
    /// would depend on the order the registry happens to list them in. Of the
    /// registry's `z` chords `z a` is the fold: `z x`, `z y` and `z c` put the
    /// Outline's column on a channel, and there is no `zo`/`zR`/`zM` family to
    /// extend. So the verb is
    /// broadened, not duplicated.
    ///
    /// **Every path that reports no change leaves the model untouched**, and
    /// the list is longer than "the cursor is on nothing foldable". `za` is a
    /// no-op — no flag flipped, no re-layout, no repaint — when:
    ///
    /// - the cursor is on neither (a source file, an operator's output, a
    ///   family member);
    /// - a **drill scope** is active. The canvas is showing an induced slice,
    ///   and neither fold can be drawn under one, so neither is armed under
    ///   one. This guard runs before [`brightfield_protocol::ProtocolNav::toggle_fold`], so the
    ///   nav's own fold state is not mutated either;
    /// - the cursor is on a SQL-produced node, or on one a chain would absorb,
    ///   while a **family is unfolded**. The full graph is neither an exploded
    ///   graph nor a contracted one (see [`ProtocolModel::displayed_graph`]), so
    ///   opening either canvas fold here could only arm a flag with nothing on
    ///   screen behind it.
    ///
    /// The alternative in each case is a keystroke that changes state the
    /// screen does not reflect, and surfaces it later unbidden. A refused
    /// gesture is the smaller cost.
    ///
    /// When the family arm *does* fire it closes both canvas folds as it goes:
    /// the unfolded graph is neither picture, and a flag that outlived its
    /// picture is the same defect one keystroke later.
    fn toggle_fold(&mut self) -> bool {
        if self.scope_graph.is_some() {
            return false;
        }
        if self.nav.toggle_fold() == FoldOutcome::NotAFamily {
            return self.toggle_canvas_fold();
        }
        self.display_expanded = self.family_ids.iter().any(|id| self.nav.is_expanded(id));
        self.cte_expanded = false;
        self.chain_contracted = false;
        self.select_on_spine(self.nav.cursor().cloned());
        self.recompute_layout();
        true
    }

    /// The two canvas halves of `za`: flip the whole-canvas CTE explode when the
    /// cursor is on a node a `sql:` step produced, else the whole-canvas chain
    /// contraction when it is on a node a chain would absorb — and re-lay-out so
    /// the raster cache drops the picture it was showing.
    ///
    /// Both are refused while a family is unfolded, because
    /// [`ProtocolModel::displayed_graph`] would go on drawing `graph_full`. The
    /// drill-scope half of the same rule is enforced by the caller, before the
    /// nav is touched.
    ///
    /// **Opening one closes the other.** They are two pictures of the same
    /// canvas and there is no third graph that is both, so a flag left standing
    /// behind the other's picture is precisely the armed-but-invisible state the
    /// CTE fold's rules exist to prevent.
    fn toggle_canvas_fold(&mut self) -> bool {
        debug_assert!(
            self.scope_graph.is_none(),
            "toggle_fold refuses inside a drill scope before reaching here"
        );
        if self.display_expanded {
            return false;
        }
        if self.cursor_is_sql_produced() {
            self.cte_expanded = !self.cte_expanded;
            self.chain_contracted = false;
        } else if self
            .nav
            .cursor()
            .is_some_and(|id| self.is_absorbed_by_a_chain(id))
        {
            self.chain_contracted = !self.chain_contracted;
            self.cte_expanded = false;
        } else {
            return false;
        }
        self.recompute_layout();
        true
    }

    /// Whether the node under the cursor was produced by a `sql:` step.
    ///
    /// Read off the COLLAPSED graph, which is the graph the nav walks: a cursor
    /// the nav can hold is always a node of it, exploded or not.
    fn cursor_is_sql_produced(&self) -> bool {
        let Some(cursor) = self.nav.cursor() else {
            return false;
        };
        let Some(step) = self
            .graph_collapsed
            .nodes
            .get(cursor)
            .and_then(|n| n.step.as_ref())
        else {
            return false;
        };
        self.graph_collapsed
            .seams
            .get(step)
            .is_some_and(|seam| matches!(seam.kind, SeamKind::Sql { .. }))
    }

    /// `y` — request the selected asset's dotted address be yanked (the shell
    /// performs the actual clipboard write) and flash a confirmation.
    ///
    /// **A verb that needs a subject.** `self.selected` is `None` on a fresh
    /// data-file open by design — [`ProtocolModel::new`] — but the canvas
    /// already holds a view of the table the file became, held by
    /// `yanking_a_fresh_open_falls_back_to_the_tables_address`. `canvas_node`
    /// is that fallback, so a caller that reaches this method with no
    /// explicit selection still gets the address of what is on screen rather
    /// than a refusal. **This method does not decide when `y` reaches it.**
    /// [`ProtocolModel::feed_events`] runs while the graph is the thing on
    /// the canvas and no overlay is open. A data-file window does not feed this
    /// keystroke to the model today, so the fallback above answers for a caller
    /// that does reach this method rather than promising that every window's `y`
    /// does.
    fn yank(&mut self, canvas_node: Option<&AssetId>) -> bool {
        let target = match self.pick.as_ref() {
            Some(super::Pick::Step(_)) => return false,
            Some(super::Pick::Asset(id)) => Some(id.clone()),
            None => canvas_node.cloned(),
        };
        if let Some(id) = target {
            self.yank_request = Some(id.clone());
            self.yank_flash = Some(id);
            true
        } else {
            false
        }
    }

    /// Recompute the layout for the current displayed graph (scope / expand) +
    /// flow, and bump the generation so the raster cache invalidates.
    ///
    /// # The pixels follow the LAYOUT, not the graph — read this before adding
    /// a fold
    ///
    /// `render_asset_graph_with_status` iterates `layout.positions` and looks
    /// each id up in the graph: **a graph node with no position is silently
    /// skipped, and a position with no node draws nothing.** So the displayed
    /// graph only reaches the screen through this method, and a change to
    /// [`ProtocolModel::displayed_graph`] that does not reach it is invisible
    /// on the canvas *and* invisible to the two committed CTE pixel baselines,
    /// which would stay green photographing the old picture.
    ///
    /// Nothing shipped can hit that today — every fold, drill and flow change
    /// calls this — and the boot layout is laid out over
    /// `graph_collapsed` regardless, so it is only ever the *first* frame that
    /// is layout-pinned. The trap is live for the per-step explode this note's
    /// sibling comment on `cte_expanded` sketches: flipping one step's id in a
    /// set is exactly the kind of edit that reads as "the graph changed, so the
    /// canvas changed". It does not. Re-lay-out, or nothing moves.
    pub(super) fn recompute_layout(&mut self) {
        let cfg = Self::layout_config(&self.graph_collapsed, self.table.as_ref(), self.flow);
        let laid = {
            let graph = self.displayed_graph();
            brightfield_protocol::layout(graph, &cfg)
        };
        self.layout = laid;
        self.layout_key = (self.display_expanded, self.flow);
        self.layout_gen = self.layout_gen.wrapping_add(1);
    }

    /// The (expanded, flow) view state — the fold + flow half of the cache key.
    #[must_use]
    pub(super) fn layout_key(&self) -> (bool, Flow) {
        self.layout_key
    }

    /// A monotonic counter that changes on every re-layout — the drill/scope
    /// half of the raster cache key (an expand/flow flip alone is not enough to
    /// tell a scope change apart).
    #[must_use]
    pub(super) fn layout_gen(&self) -> u64 {
        self.layout_gen
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use brightfield_protocol::graph::{AssetGraph, AssetId, AssetKind, StepId};
    use brightfield_protocol::layout::Flow;
    use brightfield_protocol::{collapse_families, explode_ctes};

    use super::super::load::{load_protocol_offline, load_protocol_str};
    use super::super::tests::{model, EDGAR};
    use super::super::ProtocolModel;
    use super::{protocol_key_table, OPEN_SOURCES_BROWSER, ORGANISE_JOINS};

    /// A verb the model has no arm for is not one of its own, which `perform`
    /// tells from one of its own that left the model as it was.
    #[test]
    fn perform_answers_none_for_a_verb_it_has_no_arm_for() {
        let mut m = model();
        assert_eq!(m.perform("zoom-in", None), None);
        assert_eq!(m.perform("no-such-verb", None), None);
        assert!(m.perform("open-steps-sheet", None).is_some());
        // No column under the Outline's cursor: the model's own verb, and
        // nothing put.
        assert_eq!(m.perform("put-column-on-x", None), Some(false));
        assert!(!m.dispatch("zoom-in", None));
        assert!(
            m.take_keys_answered().is_empty(),
            "a verb performed by a call is not one a key performed"
        );
    }

    /// The key table is sourced from the registry and covers the Protocol verbs.
    #[test]
    fn key_table_covers_protocol_grammar() {
        let t = protocol_key_table();
        assert_eq!(t.get("h").copied(), Some("protocol-producer"));
        assert_eq!(t.get("l").copied(), Some("protocol-consumer"));
        assert_eq!(t.get("j").copied(), Some("protocol-sibling-next"));
        assert_eq!(t.get("k").copied(), Some("protocol-sibling-prev"));
        assert_eq!(t.get("z a").copied(), Some("toggle-fold"));
        assert_eq!(t.get("enter").copied(), Some("protocol-drill-in"));
        assert_eq!(t.get("escape").copied(), Some("protocol-drill-out"));
        assert_eq!(t.get("shift-s").copied(), Some("open-steps-sheet"));
        assert_eq!(t.get("y").copied(), Some("yank-address"));
        assert_eq!(t.get("shift-a").copied(), Some(OPEN_SOURCES_BROWSER));
        assert_eq!(t.get("o").copied(), Some(ORGANISE_JOINS));
    }

    #[test]
    fn o_from_the_graph_or_the_spine_asks_to_organise_the_joins() {
        let mut m = model();
        assert!(m.feed_events(&[key(egui::Key::O)], None));
        assert!(m.take_organise_ask());
        assert!(m.feed_column_chord(egui::Key::O, egui::Modifiers::NONE));
        assert!(m.take_organise_ask());
        // A modifier held leaves it to the window, as Cmd+O opens a file.
        assert!(!m.feed_column_chord(egui::Key::O, egui::Modifiers::COMMAND));
        assert!(!m.feed_events(&[key_shift(egui::Key::O)], None));
        assert!(!m.take_organise_ask());
    }

    #[test]
    fn organise_joins_raises_the_ask_once() {
        let mut m = model();
        assert!(m.dispatch(ORGANISE_JOINS, None));
        assert!(m.take_organise_ask());
        assert!(!m.take_organise_ask());
    }

    fn key(k: egui::Key) -> egui::Event {
        egui::Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::default(),
        }
    }

    fn key_shift(k: egui::Key) -> egui::Event {
        egui::Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers {
                shift: true,
                ..Default::default()
            },
        }
    }

    /// The centre of a node's rendered rect in the model's current layout — the
    /// on-screen geometry a spatial move is asserted against.
    fn centre(m: &ProtocolModel, id: &AssetId) -> (f64, f64) {
        let r = &m.layout().positions[id];
        (r.x + r.width / 2.0, r.y + r.height / 2.0)
    }

    /// An edgar_gleif model at a chosen reading flow.
    fn model_flow(flow: Flow) -> ProtocolModel {
        ProtocolModel::new(
            load_protocol_offline(EDGAR).expect("load edgar_gleif"),
            flow,
        )
    }

    /// Vertical flow, from the default selection: `j`/`k` run the
    /// producer/consumer axis and `h`/`l` step siblings — and each lands on a
    /// node whose RENDERED CENTRE is genuinely in the pressed screen direction,
    /// not merely a topological neighbour. This is the spatial-nav behaviour,
    /// asserted against the drawn geometry: `j` goes strictly
    /// below, `k` is a wall at the top row (or strictly above), `l`/`h` step to a
    /// same-row sibling strictly right/left.
    #[test]
    fn vertical_keys_move_in_the_pressed_screen_direction() {
        let mut m = model_flow(Flow::Vertical);
        assert_eq!(m.flow(), Flow::Vertical);
        let start = m.selected().cloned().expect("a boot selection");
        let (sx, sy) = centre(&m, &start);

        // j = down: the new selection sits strictly BELOW the start (a consumer).
        assert!(
            m.feed_events(&[key(egui::Key::J)], None),
            "j moved down the flow"
        );
        let down = m.selected().cloned().unwrap();
        assert_ne!(down, start, "the selection advanced");
        assert!(
            centre(&m, &down).1 > sy + 0.5,
            "j landed strictly below: {down}"
        );
        assert_eq!(
            m.outline().iter().filter(|r| r.selected).count(),
            1,
            "one row marked"
        );

        // k = up from the top row: a wall (nothing above), else strictly above.
        let mut m = model_flow(Flow::Vertical);
        if m.feed_events(&[key(egui::Key::K)], None) {
            let up = m.selected().cloned().unwrap();
            assert!(
                centre(&m, &up).1 < sy - 0.5,
                "k landed strictly above: {up}"
            );
        }

        // l = right: a same-row sibling strictly to the RIGHT.
        let mut m = model_flow(Flow::Vertical);
        assert!(
            m.feed_events(&[key(egui::Key::L)], None),
            "l stepped a sibling right"
        );
        let right = m.selected().cloned().unwrap();
        assert!(
            centre(&m, &right).0 > sx + 0.5,
            "l landed strictly right: {right}"
        );

        // h = left: a same-row sibling strictly to the LEFT.
        let mut m = model_flow(Flow::Vertical);
        assert!(
            m.feed_events(&[key(egui::Key::H)], None),
            "h stepped a sibling left"
        );
        let left = m.selected().cloned().unwrap();
        assert!(
            centre(&m, &left).0 < sx - 0.5,
            "h landed strictly left: {left}"
        );
    }

    /// Horizontal flow rotates the axes: `l`/`h` become producer/consumer and
    /// `j`/`k` step siblings. The SAME default node, the keys following the drawn
    /// left→right flow — again asserted against the rendered centres: `l` lands
    /// strictly right (a consumer), `j` strictly below (a sibling).
    #[test]
    fn horizontal_keys_rotate_with_the_flow() {
        let mut m = model_flow(Flow::Horizontal);
        assert_eq!(m.flow(), Flow::Horizontal);
        let start = m.selected().cloned().expect("a boot selection");
        let (sx, sy) = centre(&m, &start);

        // l = right: a consumer down the flow, strictly to the RIGHT.
        assert!(
            m.feed_events(&[key(egui::Key::L)], None),
            "l consumed down the flow"
        );
        let right = m.selected().cloned().unwrap();
        assert!(
            centre(&m, &right).0 > sx + 0.5,
            "l landed strictly right: {right}"
        );

        // j = down: a sibling across the flow, strictly BELOW.
        let mut m = model_flow(Flow::Horizontal);
        assert!(
            m.feed_events(&[key(egui::Key::J)], None),
            "j stepped a sibling down"
        );
        let down = m.selected().cloned().unwrap();
        assert!(
            centre(&m, &down).1 > sy + 0.5,
            "j landed strictly below: {down}"
        );
    }

    /// `S` opens the steps sheet; `Esc` closes it.
    #[test]
    fn shift_s_opens_sheet_esc_closes() {
        let mut m = model();
        assert!(!m.show_sheet());
        m.feed_events(&[key_shift(egui::Key::S)], None);
        assert!(m.show_sheet(), "S opened the steps sheet");
        // S again toggles it closed (previously a no-op — the way back was mouse-only).
        m.feed_events(&[key_shift(egui::Key::S)], None);
        assert!(!m.show_sheet(), "S again toggled the steps sheet closed");
        // Esc and Backspace also close it (Backspace is the Hyperkey-independent path).
        m.feed_events(&[key_shift(egui::Key::S)], None);
        m.feed_events(&[key(egui::Key::Escape)], None);
        assert!(!m.show_sheet(), "Esc closed the steps sheet");
        m.feed_events(&[key_shift(egui::Key::S)], None);
        m.feed_events(&[key(egui::Key::Backspace)], None);
        assert!(!m.show_sheet(), "Backspace closed the steps sheet");
    }

    /// `Enter` drills into a visible local scope, a repeat never stacks a
    /// duplicate crumb, and `Esc` widens back out.
    #[test]
    fn enter_drills_to_a_scope_without_duplicate_crumbs() {
        let mut m = model();
        assert!(!m.is_drilled());
        let full = m.graph_collapsed.nodes.len();
        let before_gen = m.layout_gen();

        // Enter focuses the canvas on the selection's full transitive lineage.
        assert!(
            m.feed_events(&[key(egui::Key::Enter)], None),
            "Enter drilled in"
        );
        assert!(m.is_drilled(), "the canvas is now scoped");
        assert_eq!(m.breadcrumb().len(), 1);
        assert!(
            m.displayed_graph().nodes.len() <= full,
            "the lineage slice fits the graph"
        );
        assert_ne!(
            m.layout_gen(),
            before_gen,
            "the raster cache key changed (a re-layout)"
        );

        // A repeat Enter on the same node is a no-op — no duplicate crumb.
        assert!(
            !m.feed_events(&[key(egui::Key::Enter)], None),
            "a repeat Enter does nothing"
        );
        assert_eq!(m.breadcrumb().len(), 1, "no consecutive-duplicate crumb");

        // Esc widens back to the whole graph.
        assert!(
            m.feed_events(&[key(egui::Key::Escape)], None),
            "Esc drilled out"
        );
        assert!(!m.is_drilled());
        assert!(m.breadcrumb().is_empty());
    }

    /// `za` on the family re-lays-out: the displayed graph and the layout both
    /// change (collapsed tile ⇄ expanded members). Sending `z` then `a`.
    #[test]
    fn za_chord_folds_and_relayouts() {
        let mut m = model();
        // Focus the family tile (a click / --focus would do this live).
        let family = m
            .graph_collapsed
            .nodes
            .iter()
            .find(|(_, n)| n.kind == AssetKind::Family)
            .map(|(id, _)| id.clone())
            .expect("family");
        m.select_id(family.clone());
        assert!(!m.is_expanded());
        let before_nodes = m.layout().positions.len();
        let before_key = m.layout_key();

        // The chord: z then a.
        m.feed_events(&[key(egui::Key::Z)], None);
        let changed = m.feed_events(&[key(egui::Key::A)], None);
        assert!(changed, "za toggled the fold");
        assert!(m.is_expanded(), "the family is now expanded");
        assert_ne!(m.layout_key(), before_key, "the layout cache key changed");
        assert!(
            m.layout().positions.len() > before_nodes,
            "the expanded raster has more nodes ({} > {})",
            m.layout().positions.len(),
            before_nodes
        );

        // za again collapses back.
        m.feed_events(&[key(egui::Key::Z)], None);
        m.feed_events(&[key(egui::Key::A)], None);
        assert!(!m.is_expanded(), "za again folded the family");
        assert_eq!(m.layout().positions.len(), before_nodes, "back to the tile");
    }

    // -----------------------------------------------------------------------
    // The CTE fold: `za` on a node a `sql:` step produced.
    // -----------------------------------------------------------------------

    /// The crosswalk's one relation with CTEs behind it: `sec_entities.sql`
    /// reads two files, joins them, and draws as a single rectangle until this
    /// fold is opened.
    const SQL_PRODUCED: &str = "asset.edgar_gleif.sec_entities";

    /// The two CTEs that statement declares, in the id order the canvas gains
    /// them. Pinned here as well as in the lineage suite so a change to the
    /// derivation cannot quietly change what this gesture puts on screen.
    const STEP_CTES: [&str; 2] = [
        "cte.edgar_gleif.sec_entities#ck",
        "cte.edgar_gleif.sec_entities#tk",
    ];

    /// A node no `sql:` step produced: `fetch_edgar` is an `op:` step, and it
    /// belongs to no family, so it survives the collapse as itself.
    const OP_PRODUCED: &str = "file.edgar_gleif.build/edgar.parquet";

    fn node_ids(m: &ProtocolModel) -> BTreeSet<AssetId> {
        m.displayed_graph().nodes.keys().cloned().collect()
    }

    /// Send the `z` then `a` of the chord, returning whether the second press
    /// changed anything.
    fn za(m: &mut ProtocolModel) -> bool {
        m.feed_events(&[key(egui::Key::Z)], None);
        m.feed_events(&[key(egui::Key::A)], None)
    }

    /// `za` with the cursor on a SQL-produced relation draws that statement's
    /// CTEs — **exactly** those two ids, nothing else added and nothing
    /// removed — and re-lays-out so the raster cache cannot serve the folded
    /// picture over the unfolded one.
    #[test]
    fn za_on_a_sql_produced_node_draws_that_steps_ctes() {
        let mut m = model();
        m.select_id(SQL_PRODUCED.to_string());
        assert!(!m.is_cte_expanded(), "the fold opens closed");

        let before = node_ids(&m);
        let before_edges = m.displayed_graph().edges.len();
        let before_gen = m.layout_gen();

        assert!(za(&mut m), "za opened the CTE fold");
        assert!(m.is_cte_expanded());

        let after = node_ids(&m);
        let added: Vec<&str> = after.difference(&before).map(String::as_str).collect();
        assert_eq!(added, STEP_CTES, "exactly the CTEs of that one statement");
        let removed: Vec<&str> = before.difference(&after).map(String::as_str).collect();
        assert!(
            removed.is_empty(),
            "the fold takes nothing away: {removed:?}"
        );

        // The re-routing is visible as lineage, not just as two loose boxes:
        // each CTE feeds the relation, and the files now reach it through them.
        let edges = &m.displayed_graph().edges;
        let has = |from: &str, to: &str| edges.iter().any(|e| e.from == from && e.to == to);
        for cte in STEP_CTES {
            assert!(has(cte, SQL_PRODUCED), "{cte} feeds the relation");
        }
        assert!(has("file.edgar_gleif.build/cik_lookup.txt", STEP_CTES[0]));
        assert!(has("file.edgar_gleif.build/edgar.parquet", STEP_CTES[1]));
        assert!(
            !has("file.edgar_gleif.build/cik_lookup.txt", SQL_PRODUCED),
            "the direct read is re-routed through the CTE, not drawn beside it"
        );
        assert_eq!(
            edges.len() as i64 - before_edges as i64,
            2,
            "four edges in, two dropped — the net delta the canvas gains"
        );

        // The raster cache key moved, so the canvas repaints.
        assert_ne!(m.layout_gen(), before_gen, "a re-layout was forced");
        assert!(
            m.layout().positions.contains_key(STEP_CTES[0])
                && m.layout().positions.contains_key(STEP_CTES[1]),
            "both CTEs are laid out, not merely in the graph"
        );
    }

    /// A second `za` on the same node puts them away again — the fold is a
    /// toggle, and closing it restores the boot canvas exactly.
    #[test]
    fn za_twice_on_a_sql_produced_node_puts_the_ctes_away() {
        let mut m = model();
        m.select_id(SQL_PRODUCED.to_string());
        let closed = node_ids(&m);
        let closed_edges = m.displayed_graph().edges.clone();

        assert!(za(&mut m), "opened");
        assert!(m.is_cte_expanded());
        assert!(za(&mut m), "closed");

        assert!(!m.is_cte_expanded(), "the second press closed the fold");
        assert_eq!(node_ids(&m), closed, "back to the graph it opened on");
        assert_eq!(
            &m.displayed_graph().edges,
            &closed_edges,
            "the re-routed edges came back too"
        );
        assert!(
            !m.displayed_graph()
                .nodes
                .keys()
                .any(|id| id.starts_with("cte.")),
            "no CTE survives a close"
        );
    }

    /// `za` on a node no `sql:` step produced does nothing at all: no state
    /// change, no re-layout, and — because the dispatch reports no change — no
    /// repaint for a keystroke with nothing behind it.
    #[test]
    fn za_on_a_node_no_sql_step_produced_changes_nothing() {
        let mut m = model();
        m.select_id(OP_PRODUCED.to_string());
        let before = node_ids(&m);
        let before_gen = m.layout_gen();

        assert!(!za(&mut m), "za reported no change");
        assert!(!m.is_cte_expanded(), "the fold stayed closed");
        assert!(!m.is_expanded(), "and no family opened either");
        assert_eq!(node_ids(&m), before, "the canvas is untouched");
        assert_eq!(m.layout_gen(), before_gen, "nothing was re-laid-out");
    }

    /// **The boot canvas is unchanged by this increment.** Nothing exploded
    /// until a key is pressed, so the two committed protocol baselines
    /// photograph the same graph they always did.
    ///
    /// This is the assertion behind the fold-closed default. If it ever fails,
    /// the CTEs have leaked into the built graph and both baselines are wrong —
    /// which is a defect in this code, not a reason to regenerate a golden.
    #[test]
    fn the_boot_canvas_draws_no_cte_nodes() {
        let m = model();
        assert!(!m.is_cte_expanded());
        assert!(!m.is_expanded());
        let boot: Vec<&AssetId> = m
            .displayed_graph()
            .nodes
            .keys()
            .filter(|id| id.starts_with("cte."))
            .collect();
        assert!(boot.is_empty(), "the boot canvas is CTE-free: {boot:?}");
        assert_eq!(
            m.displayed_graph(),
            &m.graph_collapsed,
            "and it is the collapsed graph itself, not a re-derived twin"
        );
        assert!(
            !m.layout().positions.keys().any(|id| id.starts_with("cte.")),
            "nothing exploded is laid out either"
        );
    }

    // -----------------------------------------------------------------------
    // No fold is armed that the canvas does not show.
    //
    // The two folds cannot be drawn at once (`graph_exploded` is built over the
    // collapsed canvas, `graph_full` is not exploded) and neither can be drawn
    // inside a drill scope. The tests below pin what happens where they meet —
    // a refusal or a close, never a flag left standing over a canvas that
    // contradicts it. Each names the two-keystroke sequence that used to reach
    // the bad state.
    // -----------------------------------------------------------------------

    /// The family tile on the crosswalk (`stage`/`shape` over its instances) —
    /// the only cursor position from which the family half of `za` fires.
    fn family_id(m: &ProtocolModel) -> AssetId {
        m.graph_collapsed
            .nodes
            .iter()
            .find(|(_, n)| n.kind == AssetKind::Family)
            .map(|(id, _)| id.clone())
            .expect("the crosswalk declares a parameterised family")
    }

    /// Whether any CTE node is on the canvas right now.
    fn ctes_on_canvas(m: &ProtocolModel) -> bool {
        m.displayed_graph()
            .nodes
            .keys()
            .any(|id| id.starts_with("cte."))
    }

    /// **Open the CTEs, then unfold a family: the fold CLOSES, it does not
    /// hide.** Two keystrokes from the state the pixel baselines photograph.
    ///
    /// The canvas swaps to the unfolded graph, which has no CTEs in it — that
    /// much is a real limit and was always going to happen. What must not
    /// happen is the flag surviving the swap: with `cte_expanded` still true,
    /// the *next* `za` on the same tile folds the family back and the two CTEs
    /// reappear, at a keystroke that means "close this family" and nothing
    /// else. The user pressed nothing that means "explode".
    #[test]
    fn unfolding_a_family_closes_the_cte_fold_rather_than_hiding_it() {
        let mut m = model();
        m.select_id(SQL_PRODUCED.to_string());
        assert!(za(&mut m), "the CTE fold opened");
        let exploded = m.displayed_graph().nodes.len();
        assert!(ctes_on_canvas(&m));
        assert!(m.folds_are_on_screen());

        // Move to the family tile and press the same chord.
        let family = family_id(&m);
        m.select_id(family);
        assert!(za(&mut m), "the family unfolded");
        assert!(m.is_expanded(), "the canvas is on the unfolded graph");
        assert!(
            m.displayed_graph().nodes.len() > exploded,
            "the unfolded graph is the bigger one ({} > {exploded})",
            m.displayed_graph().nodes.len()
        );
        assert!(!ctes_on_canvas(&m), "the CTEs are off the canvas");
        assert!(
            !m.is_cte_expanded(),
            "and the fold went off with them — not left armed behind the family"
        );
        assert!(m.folds_are_on_screen());

        // The keystroke that used to bring them back unbidden.
        assert!(za(&mut m), "the family folded again");
        assert!(!m.is_expanded());
        assert!(
            !ctes_on_canvas(&m),
            "closing the family returns the collapsed canvas, not the exploded one"
        );
        assert_eq!(
            m.displayed_graph(),
            &m.graph_collapsed,
            "it is the collapsed graph itself"
        );
    }

    /// **The CTE fold is refused while a family is unfolded**, rather than
    /// arming a flag `displayed_graph` will ignore.
    ///
    /// The reverse order of the test above: unfold first, then put the cursor
    /// on the SQL-produced relation. `graph_full` is not an exploded graph, so
    /// there is nothing this keystroke could draw — it reports no change, the
    /// layout generation does not move (so no repaint is requested for it), and
    /// the flag stays down.
    #[test]
    fn the_cte_fold_is_refused_while_a_family_is_unfolded() {
        let mut m = model();
        let family = family_id(&m);
        m.select_id(family);
        assert!(za(&mut m), "the family unfolded");
        assert!(m.is_expanded());

        m.select_id(SQL_PRODUCED.to_string());
        let before = node_ids(&m);
        let before_gen = m.layout_gen();

        assert!(!za(&mut m), "za reported no change");
        assert!(!m.is_cte_expanded(), "no fold was armed");
        assert!(m.is_expanded(), "and the family is untouched");
        assert_eq!(node_ids(&m), before, "the canvas did not move");
        assert_eq!(
            m.layout_gen(),
            before_gen,
            "no re-layout, so no repaint for a keystroke with nothing behind it"
        );
        assert!(m.folds_are_on_screen());
    }

    /// **`za` is refused outright inside a drill scope** — both halves of it.
    ///
    /// A scope draws an induced slice of the collapsed graph, so neither fold
    /// has a picture under one. The CTE half used to flip the flag and bump the
    /// layout generation here: a forced repaint of an unchanged canvas, zero
    /// feedback, and two CTE nodes waiting to appear on a later `Esc`.
    ///
    /// The family half is refused by the same guard, and the guard runs *before*
    /// [`ProtocolNav::toggle_fold`] — so the nav's own fold state is not
    /// mutated either. Widening back out proves it: the family is still folded.
    #[test]
    fn za_is_refused_inside_a_drill_scope() {
        let mut m = model();
        m.select_id(SQL_PRODUCED.to_string());
        assert!(m.feed_events(&[key(egui::Key::Enter)], None), "drilled in");
        assert!(m.is_drilled());

        let scoped = node_ids(&m);
        let before_gen = m.layout_gen();

        // The CTE half: the cursor is on the SQL-produced relation.
        assert!(!za(&mut m), "za reported no change inside the scope");
        assert!(!m.is_cte_expanded(), "no fold was armed under the scope");
        assert_eq!(node_ids(&m), scoped, "the scope is unchanged");
        assert_eq!(m.layout_gen(), before_gen, "and nothing was re-laid-out");

        // The family half: same guard, and the nav is left alone.
        let family = family_id(&m);
        m.select_id(family);
        assert!(!za(&mut m), "the family half is refused too");
        assert!(!m.is_expanded());
        assert_eq!(m.layout_gen(), before_gen, "still no re-layout");

        assert!(
            m.feed_events(&[key(egui::Key::Escape)], None),
            "widened back out"
        );
        assert!(!m.is_drilled());
        assert!(
            !m.is_expanded(),
            "the refused family fold never reached the nav, so nothing unfolds on the way out"
        );
        assert!(!ctes_on_canvas(&m), "and no CTE appears on the way out");
        assert!(m.folds_are_on_screen());
    }

    /// **Drilling in closes an open CTE fold**, so widening back out does not
    /// hand the CTEs back at a keystroke that means "widen".
    ///
    /// The CTEs leave the screen at the `Enter` either way — the scope is
    /// induced over the collapsed graph. The only question is whether the flag
    /// leaves with them, and it does.
    #[test]
    fn drilling_in_closes_the_cte_fold_rather_than_suspending_it() {
        let mut m = model();
        m.select_id(SQL_PRODUCED.to_string());
        assert!(za(&mut m), "the CTE fold opened");
        assert!(ctes_on_canvas(&m));

        assert!(m.feed_events(&[key(egui::Key::Enter)], None), "drilled in");
        assert!(!m.is_cte_expanded(), "the fold closed with the drill");
        assert!(!ctes_on_canvas(&m));
        assert!(m.folds_are_on_screen());

        assert!(
            m.feed_events(&[key(egui::Key::Escape)], None),
            "widened back out"
        );
        assert!(!m.is_drilled());
        assert!(
            !ctes_on_canvas(&m),
            "Esc widened the canvas; it did not re-explode it"
        );
        assert_eq!(m.displayed_graph(), &m.graph_collapsed);
    }

    /// The invariant itself, swept over every gesture that can reach **either**
    /// canvas fold.
    ///
    /// `cte_expanded` is true only while `graph_exploded` is what
    /// `displayed_graph` returns, `chain_contracted` only while
    /// `graph_contracted` is, and never both — checked after *every* keystroke of
    /// a script that walks the two folds into each other, into the family fold,
    /// into the drill scope, through the flow transpose and back out. A single
    /// arm re-ordered in `displayed_graph`, or a guard dropped from
    /// `toggle_fold`, reddens this without anyone having to think of the sequence
    /// again.
    ///
    /// Watched redden, one mutation: dropping `self.cte_expanded = false` from
    /// the chain arm of `toggle_canvas_fold` fails at the step that opens the
    /// chain fold over an open CTE fold, with both flags up and one picture.
    #[test]
    fn no_gesture_arms_a_canvas_fold_the_canvas_does_not_show() {
        let mut m = model();
        let family = family_id(&m);
        let chain = CHAIN_ABSORBED.to_string();
        // (cursor to place first, then the chord/keys to press there)
        let script: Vec<(Option<&str>, Vec<egui::Key>)> = vec![
            (Some(SQL_PRODUCED), vec![egui::Key::Z, egui::Key::A]),
            (Some(chain.as_str()), vec![egui::Key::Z, egui::Key::A]),
            (Some(SQL_PRODUCED), vec![egui::Key::Z, egui::Key::A]),
            (Some(family.as_str()), vec![egui::Key::Z, egui::Key::A]),
            (Some(chain.as_str()), vec![egui::Key::Z, egui::Key::A]),
            (Some(SQL_PRODUCED), vec![egui::Key::Z, egui::Key::A]),
            (Some(family.as_str()), vec![egui::Key::Z, egui::Key::A]),
            (Some(SQL_PRODUCED), vec![egui::Key::Z, egui::Key::A]),
            (None, vec![egui::Key::T]),
            (Some(chain.as_str()), vec![egui::Key::Z, egui::Key::A]),
            (Some(SQL_PRODUCED), vec![egui::Key::Enter]),
            (Some(SQL_PRODUCED), vec![egui::Key::Z, egui::Key::A]),
            (Some(chain.as_str()), vec![egui::Key::Z, egui::Key::A]),
            (Some(family.as_str()), vec![egui::Key::Z, egui::Key::A]),
            (None, vec![egui::Key::Escape]),
            // A chain fold OPEN, then a family unfolded on top of it, with no
            // scope in the way. The pair at steps 12-13 above looks like this
            // and is not: a drill scope is active there, so the chain fold is
            // refused and the family arm has nothing to close. Without a clean
            // adjacency the family arm's `chain_contracted = false` can be
            // deleted and this sweep stays green, which is how the guard came
            // to be unheld.
            (Some(chain.as_str()), vec![egui::Key::Z, egui::Key::A]),
            (Some(family.as_str()), vec![egui::Key::Z, egui::Key::A]),
            (Some(family.as_str()), vec![egui::Key::Z, egui::Key::A]),
            (Some(chain.as_str()), vec![egui::Key::Z, egui::Key::A]),
            (Some(SQL_PRODUCED), vec![egui::Key::Z, egui::Key::A]),
            (None, vec![egui::Key::Backspace]),
        ];
        for (step, (cursor, keys)) in script.iter().enumerate() {
            if let Some(id) = cursor {
                m.select_id((*id).to_string());
            }
            for k in keys {
                m.feed_events(&[key(*k)], None);
                assert!(
                    m.folds_are_on_screen(),
                    "step {step}: a canvas fold is armed but the canvas does not \
                     show it (cte={}, chain={}, drilled={}, family={})",
                    m.is_cte_expanded(),
                    m.is_chain_contracted(),
                    m.is_drilled(),
                    m.is_expanded()
                );
            }
        }
        // The sweep ended somewhere real, not on an early bail-out.
        assert!(
            m.is_cte_expanded(),
            "the last chord landed on a cursor the fold answers to"
        );
        assert!(ctes_on_canvas(&m));
    }

    /// A node the chain fold absorbs: the external host one `op:` step fetches a
    /// single file from.
    ///
    /// **No `sql:` step produced it**, which is what makes it the chain arm of
    /// `za` rather than the CTE arm — the two are resolved in that order, and
    /// four of the eight nodes this fold absorbs *are* SQL-produced and reach the
    /// CTE arm first. It is also the shape the textbook strict-linear criterion
    /// refuses outright: a host has no producer of its own.
    const CHAIN_ABSORBED: &str =
        "source.edgar_gleif.https://openlake.meridian.online/sec/company_tickers_exchange.parquet";

    /// The asset [`CHAIN_ABSORBED`]'s run ends at — the node the fold keeps.
    const CHAIN_TAIL: &str = "file.edgar_gleif.build/edgar.parquet";

    /// `za` on a node a run of single hand-offs would absorb contracts every such
    /// run on the canvas to the asset it ends at — and re-lays-out, so the raster
    /// cache cannot serve the uncontracted picture.
    #[test]
    fn za_on_a_chain_absorbed_node_contracts_the_runs() {
        let mut m = model();
        assert!(
            m.is_absorbed_by_a_chain(&CHAIN_ABSORBED.to_string()),
            "the fixture no longer has a chain at this cursor"
        );
        m.select_id(CHAIN_ABSORBED.to_string());
        assert!(!m.is_chain_contracted(), "the fold opens closed");

        let before = node_ids(&m);
        let before_gen = m.layout_gen();
        assert!(za(&mut m), "za contracted the chains");
        assert!(m.is_chain_contracted());

        let after = node_ids(&m);
        let gone: BTreeSet<&AssetId> = before.difference(&after).collect();
        assert_eq!(gone.len(), 9, "nine nodes absorbed: {gone:?}");
        assert!(
            after.difference(&before).next().is_none(),
            "the contraction invents no node"
        );

        // The merged node is the TAIL, whole. A joined label would have cost
        // +294 points of canvas width on this fixture (941 -> 1235), 217 past the
        // pane — a solved vertical scroll traded for a new horizontal one.
        assert!(after.contains(CHAIN_TAIL), "the tail survives the merge");
        assert_eq!(
            m.displayed_graph().nodes[CHAIN_TAIL].label,
            m.graph_collapsed.nodes[CHAIN_TAIL].label,
            "the merged node kept the tail's own label"
        );

        // And the picture actually shrank, along the reading axis and across it.
        let contracted = m.layout().clone();
        assert_ne!(m.layout_gen(), before_gen, "a re-layout was forced");
        assert!(za(&mut m), "za put them back");
        assert!(
            contracted.height < m.layout().height && contracted.width <= m.layout().width,
            "the contracted canvas ({}x{}) is not smaller than the canvas it \
             folded ({}x{})",
            contracted.width,
            contracted.height,
            m.layout().width,
            m.layout().height
        );
    }

    /// A second `za` on the same node puts the runs back — the fold is a toggle,
    /// and closing it restores the boot canvas exactly.
    #[test]
    fn za_twice_on_a_chain_absorbed_node_puts_the_runs_back() {
        let mut m = model();
        m.select_id(CHAIN_ABSORBED.to_string());
        let closed = node_ids(&m);
        let closed_edges = m.displayed_graph().edges.clone();

        assert!(za(&mut m), "contracted");
        assert!(m.is_chain_contracted());
        assert!(za(&mut m), "restored");

        assert!(!m.is_chain_contracted(), "the second press closed the fold");
        assert_eq!(node_ids(&m), closed, "back to the graph it opened on");
        assert_eq!(&m.displayed_graph().edges, &closed_edges);
        assert_eq!(
            m.displayed_graph(),
            &m.graph_collapsed,
            "it is the collapsed graph itself, not a re-derived twin"
        );
    }

    /// **The boot canvas absorbs nothing.** The eight nodes this fold takes are
    /// the intermediate build artefacts and the hosts they came from, which is
    /// exactly the provenance the protocol view exists to show — so the geometry
    /// is right and the default would be wrong.
    ///
    /// If this ever fails, the contraction has leaked into the built graph and
    /// every committed protocol baseline is photographing a canvas that lost its
    /// provenance — which is a defect in this code, not a reason to regenerate a
    /// golden.
    #[test]
    fn the_boot_canvas_contracts_no_chain() {
        let m = model();
        assert!(!m.is_chain_contracted());
        assert_eq!(
            m.displayed_graph(),
            &m.graph_collapsed,
            "the boot canvas is the collapsed graph itself"
        );
        for id in [
            "source.edgar_gleif.https://openlake.meridian.online/sec/company_tickers_exchange.parquet",
            "file.edgar_gleif.build/edgar_gleif.parquet",
            "asset.edgar_gleif.sec_entities",
        ] {
            assert!(
                m.layout().positions.contains_key(id),
                "{id} is not drawn on the boot canvas"
            );
        }
    }

    /// **The two canvas folds are mutually exclusive, by closing rather than by
    /// stacking.** There is no graph in this struct that is both exploded and
    /// contracted, so a flag left standing behind the other's picture is the
    /// armed-but-invisible state the fold rules exist to prevent.
    ///
    /// Watched redden, one mutation: dropping `self.chain_contracted = false`
    /// from the CTE arm of `toggle_canvas_fold` fails here at *"the chain fold
    /// went down with the CTEs coming up"*.
    #[test]
    fn opening_one_canvas_fold_closes_the_other() {
        let mut m = model();
        m.select_id(CHAIN_ABSORBED.to_string());
        assert!(za(&mut m), "the chain fold opened");
        assert!(m.is_chain_contracted());

        m.select_id(SQL_PRODUCED.to_string());
        assert!(za(&mut m), "the CTE fold opened");
        assert!(m.is_cte_expanded());
        assert!(
            !m.is_chain_contracted(),
            "the chain fold went down with the CTEs coming up"
        );
        assert!(m.folds_are_on_screen());

        m.select_id(CHAIN_ABSORBED.to_string());
        assert!(za(&mut m), "the chain fold opened again");
        assert!(m.is_chain_contracted());
        assert!(!m.is_cte_expanded(), "and the CTE fold went down with it");
        assert!(!ctes_on_canvas(&m), "no CTE survives the swap");
        assert!(m.folds_are_on_screen());
    }

    /// **An absorbed node stays addressable everywhere except the canvas, and on
    /// the canvas its ring moves to the node it folded into.**
    ///
    /// This is the asymmetry already recorded against exploded CTEs, in reverse:
    /// there, the canvas gained nodes the rail never listed. Here the canvas
    /// loses nodes the rail still lists — and the rail, the nav and the
    /// Operator all walk the *uncontracted* graph, so an absorbed asset is still
    /// selectable, still walked to by `hjkl`, and the Operator still answers
    /// for it.
    ///
    /// What is **not** covered, said plainly rather than implied: an absorbed
    /// node has no rectangle of its own while the fold is open, so its selection
    /// ring lands on its chain's tail rather than on it, and a canvas *click*
    /// cannot reach it at all. Resolving that properly needs the merged tile to
    /// carry its members' identities into hit-testing, which is a larger
    /// increment than this one.
    #[test]
    fn an_absorbed_node_stays_addressable_off_the_canvas() {
        let mut m = model();
        m.select_id(CHAIN_ABSORBED.to_string());
        assert!(za(&mut m), "the chain fold opened");

        let id = CHAIN_ABSORBED.to_string();
        assert!(
            !m.displayed_graph().nodes.contains_key(&id),
            "this fixture no longer absorbs the node the test is about"
        );
        assert!(m.has_selection(None), "the inspector still answers for it");
        let facts = m.inspector(None);
        assert!(
            facts.present,
            "the inspector went empty on an absorbed node"
        );
        assert_eq!(
            facts.address, id,
            "and it answers for that node, not its tail"
        );
        assert!(
            m.outline().iter().any(|row| row.id == id),
            "the outline dropped the absorbed node"
        );
        assert!(
            m.nav.cursor() == Some(&id),
            "the nav cursor cannot rest on the absorbed node"
        );
        // The canvas half: no rectangle of its own, and the ring goes to the
        // asset the run produced rather than nowhere.
        assert!(!m.layout().positions.contains_key(&id));
        let site = m.selection_site().expect("a selection has a site");
        assert_ne!(site, id, "the ring would have been drawn nowhere");
        assert!(
            m.layout().positions.contains_key(&site),
            "the redirected ring lands on nothing either"
        );
    }

    /// CONTRACT LAST, and why the other order is not a preference.
    ///
    /// The sibling of `explode_then_collapse_keeps_the_ctes`, one pass further
    /// along. [`brightfield_protocol::explode_ctes`] resolves what a CTE body
    /// reads against the relation-shaped nodes of the graph it is handed; a
    /// contraction that has already absorbed one of those relations leaves it
    /// nothing to wire from, so the canvas draws a CTE box fed by nothing and
    /// keeps the direct edge the explode should have re-routed.
    ///
    /// Asserted on a fixture built for it, because the crosswalk cannot show it:
    /// the relation its one CTE-bearing step reads is a fan-in, so no chain
    /// touches it and both orders are pixel-identical there.
    #[test]
    fn contracting_before_the_explode_orphans_the_ctes() {
        const MANIFEST: &str = "\
name: ordering
engine: duckdb
steps:
  - name: stage
    sql: models/stage.sql
  - name: shape
    sql: models/shape.sql
";
        // `staged` is produced by `stage` and read by exactly one consumer, and
        // `shaped`'s CTE is that consumer — a chain, and the relation the CTE
        // body resolves against.
        let models = [
            (
                "models/stage.sql",
                "CREATE OR REPLACE TABLE staged AS SELECT * FROM raw_in;",
            ),
            (
                "models/shape.sql",
                "CREATE OR REPLACE TABLE shaped AS \
                 WITH keep AS (SELECT * FROM staged) SELECT * FROM keep;",
            ),
        ];
        let inputs = load_protocol_str(MANIFEST, &models).expect("the ordering protocol loads");
        let staged = "asset.ordering.staged";
        let cte = "cte.ordering.shaped#keep";
        let has = |g: &AssetGraph, from: &str, to: &str| {
            g.edges.iter().any(|e| e.from == from && e.to == to)
        };

        // Right order — the CTE is fed by the relation its body reads.
        assert!(
            has(&inputs.graph_exploded, staged, cte),
            "the shipped order does not wire the CTE, so the wrong order below \
             proves nothing"
        );

        // Wrong order — contract first, then explode.
        let sql_by_step: BTreeMap<StepId, String> = models
            .iter()
            .map(|(model, sql)| {
                let step = model
                    .trim_start_matches("models/")
                    .trim_end_matches(".sql")
                    .to_string();
                (step, (*sql).to_string())
            })
            .collect();
        let wrong = explode_ctes(
            &brightfield_protocol::contract_chains(&collapse_families(&inputs.graph_full)),
            &sql_by_step,
        );
        assert!(
            !wrong.nodes.contains_key(staged),
            "this fixture no longer contracts the relation the CTE reads"
        );
        assert!(
            wrong.nodes.contains_key(cte),
            "the wrong order still draws the box"
        );
        assert!(
            !has(&wrong, staged, cte),
            "...but nothing feeds it: the contraction had already absorbed the \
             relation its body reads, so the explode had nothing to wire from"
        );
    }

    /// EXPLODE THEN COLLAPSE, and why the other order is not a preference.
    ///
    /// The protocol below has a parameterised family of four `sql:` steps
    /// (`stage`/`shape` over two instances) and one step outside it whose CTE
    /// reads a relation the family produces.
    ///
    /// Right order — the composition is closed. The collapse still detects the
    /// family (the explode adds nodes and edges, never seams, so detection sees
    /// the same input), the family members' CTEs fold away into the tile with
    /// the rest of their steps' assets, and the outside step's CTE survives
    /// **wired to the tile**.
    ///
    /// Wrong order — the outside CTE is orphaned. Collapsing first deletes the
    /// relation the CTE body reads, so the explode's read-resolution finds
    /// nothing to wire from, the direct tile→product edge is never re-routed,
    /// and the canvas draws a CTE box whose input came from nowhere. Asserted
    /// here, because the crosswalk cannot show it: its one CTE-bearing step
    /// belongs to no family, so both orders are pixel-identical there and the
    /// mistake would ship invisible.
    #[test]
    fn explode_then_collapse_keeps_the_ctes() {
        const MANIFEST: &str = "\
name: composition
engine: duckdb
steps:
  - name: stage_a
    sql: models/stage_a.sql
  - name: shape_a
    sql: models/shape_a.sql
  - name: stage_b
    sql: models/stage_b.sql
  - name: shape_b
    sql: models/shape_b.sql
  - name: outside
    sql: models/outside.sql
";
        let models = [
            (
                "models/stage_a.sql",
                "CREATE OR REPLACE TABLE staged_a AS \
                 WITH pick_a AS (SELECT * FROM src_a) SELECT * FROM pick_a;",
            ),
            (
                "models/shape_a.sql",
                "CREATE OR REPLACE TABLE shaped_a AS \
                 WITH trim_a AS (SELECT * FROM staged_a) SELECT * FROM trim_a;",
            ),
            (
                "models/stage_b.sql",
                "CREATE OR REPLACE TABLE staged_b AS \
                 WITH pick_b AS (SELECT * FROM src_b) SELECT * FROM pick_b;",
            ),
            (
                "models/shape_b.sql",
                "CREATE OR REPLACE TABLE shaped_b AS \
                 WITH trim_b AS (SELECT * FROM staged_b) SELECT * FROM trim_b;",
            ),
            (
                "models/outside.sql",
                "CREATE OR REPLACE TABLE outside_out AS \
                 WITH keep AS (SELECT * FROM shaped_a) SELECT * FROM keep;",
            ),
        ];
        let inputs = load_protocol_str(MANIFEST, &models).expect("the composition protocol loads");
        let tile = "family.composition.stage+shape";
        let outside_cte = "cte.composition.outside_out#keep";
        let member_cte = "cte.composition.staged_a#pick_a";

        // The collapse still detects the family over the exploded graph.
        assert_eq!(
            inputs.graph_exploded.nodes[tile].family_count,
            Some(2),
            "the explode did not disturb family detection"
        );

        // A family member's CTE folds into the tile with everything else that
        // step owns — the detail inside a closed tile stays inside it.
        assert!(
            !inputs.graph_exploded.nodes.contains_key(member_cte),
            "a collapsed member's CTE is not loose on the canvas"
        );

        // The exploded canvas is the collapsed canvas plus exactly the CTEs
        // that survived the fold.
        let collapsed: BTreeSet<&AssetId> = inputs.graph_collapsed.nodes.keys().collect();
        let exploded: BTreeSet<&AssetId> = inputs.graph_exploded.nodes.keys().collect();
        let gained: Vec<&str> = exploded
            .difference(&collapsed)
            .map(|id| id.as_str())
            .collect();
        assert_eq!(gained, [outside_cte], "only the outside CTE");
        assert!(
            collapsed.difference(&exploded).next().is_none(),
            "the explode never removes a node the collapsed canvas had"
        );

        // ...and it is real lineage: fed by the tile, feeding the product, with
        // the direct edge it re-routed gone.
        let has = |g: &AssetGraph, from: &str, to: &str| {
            g.edges.iter().any(|e| e.from == from && e.to == to)
        };
        let product = "asset.composition.outside_out";
        assert!(has(&inputs.graph_exploded, tile, outside_cte));
        assert!(has(&inputs.graph_exploded, outside_cte, product));
        assert!(
            !has(&inputs.graph_exploded, tile, product),
            "the read is re-routed through the CTE"
        );

        // The other order, on the same inputs: an orphan.
        let sql_by_step: BTreeMap<StepId, String> = models
            .iter()
            .map(|(model, sql)| {
                let step = model
                    .trim_start_matches("models/")
                    .trim_end_matches(".sql")
                    .to_string();
                (step, (*sql).to_string())
            })
            .collect();
        let wrong = explode_ctes(&collapse_families(&inputs.graph_full), &sql_by_step);
        assert!(
            wrong.nodes.contains_key(outside_cte),
            "the wrong order still draws the box"
        );
        assert!(
            !has(&wrong, tile, outside_cte),
            "...but nothing feeds it: collapsing first deleted the relation \
             its body reads, so the explode had nothing to wire from"
        );
        assert!(
            has(&wrong, tile, product),
            "...and the direct edge it should have re-routed is still there"
        );
    }

    /// The flow toggle transposes the layout: vertical bounds the canvas's width
    /// strictly below the horizontal render's, and horizontal is wider than tall.
    ///
    /// # What this used to assert, and why it stopped being true
    ///
    /// It asserted `vh > vw` — *"vertical is taller than wide"* — on this
    /// fixture, and that clause was being held up by a defect. The collapsed
    /// crosswalk is 10 ranks deep and its widest rank is 954 points of cards, so
    /// the two axes were within 86 points of each other; the 48-point thickness
    /// floor under every rank contributed 118 of those, and it was reserving room
    /// for nothing (see `LANE_EXTENT` in `brightfield-protocol`'s layout module).
    /// Take the floor away at the *old* pitch and the vertical canvas is
    /// 1034 × 1002 — already wider than it is tall, before any gap moves.
    ///
    /// So the clause was not an invariant of the transpose. It was an accident of
    /// this one graph plus 118 points of padding, and no value of `col_gap` on
    /// the design system's spacing ladder can buy it back. What the transpose
    /// actually promises is the thing that motivated it — the long axis moves
    /// onto natural scroll — and that is what is asserted here: **vertical is
    /// strictly narrower than horizontal** (1018 against 1950), and horizontal
    /// puts its long axis across. A graph whose widest rank is wider than it is
    /// deep is vertically wide, and saying otherwise would be a false claim about
    /// the picture the user sees.
    ///
    /// `vertical_bounds_width_to_the_widest_layer` in the layout crate holds the
    /// same property, and its fixture is deep enough that the taller-than-wide
    /// clause is genuinely true there; it is untouched.
    #[test]
    fn flow_toggle_transposes_layout() {
        let mut m = model();
        assert_eq!(m.flow(), Flow::Vertical);
        let (vw, vh) = (m.layout().width, m.layout().height);
        m.toggle_flow();
        assert_eq!(m.flow(), Flow::Horizontal);
        let (hw, hh) = (m.layout().width, m.layout().height);
        assert!(hw > hh, "horizontal is wider than tall: {hw}x{hh}");
        assert!(
            vw < hw,
            "vertical does not bound the width below horizontal's: \
             {vw}x{vh} against {hw}x{hh} — the transpose bought nothing"
        );
        assert!(
            vh > hh,
            "the transpose did not move extent onto the scroll axis: \
             {vw}x{vh} against {hw}x{hh}"
        );
    }

    /// `Enter` drills into the selected node's FULL lineage: when the selection
    /// has both an upstream producer and a downstream consumer, the drilled
    /// scope keeps a two-hop chain — strictly wider than a one-hop slice.
    #[test]
    fn enter_scopes_the_full_transitive_lineage() {
        let mut m = model();
        // Walk to a node that has a producer (so it is not the top source) and
        // a consumer (so it is not the sink): step down once, then the lineage
        // must reach back up to the origin and forward to the dataset.
        assert!(
            m.feed_events(&[key(egui::Key::J)], None),
            "j advanced off the top row"
        );
        let sel = m.selected().cloned().expect("a selection");
        let want = brightfield_protocol::graph::lineage(&m.graph_collapsed, &sel);
        assert!(
            m.feed_events(&[key(egui::Key::Enter)], None),
            "Enter drilled in"
        );
        // The drilled scope is exactly the induced lineage — every kept node is
        // a lineage member and the count matches.
        assert_eq!(
            m.displayed_graph().nodes.len(),
            want.len(),
            "the drilled scope is the selection's full lineage"
        );
        assert!(
            m.displayed_graph().nodes.keys().all(|id| want.contains(id)),
            "every drilled node is on the selection's lineage"
        );
    }

    /// `t` transposes the reading axis — the keyboard twin of the flow-toggle
    /// click control — and re-seeds the layout each way.
    #[test]
    fn t_key_transposes_the_flow() {
        let mut m = model();
        assert_eq!(m.flow(), Flow::Vertical);
        assert!(
            m.feed_events(&[key(egui::Key::T)], None),
            "t flipped the axis"
        );
        assert_eq!(m.flow(), Flow::Horizontal);
        assert!(m.feed_events(&[key(egui::Key::T)], None), "t flipped back");
        assert_eq!(m.flow(), Flow::Vertical);
    }

    /// Backspace is a plain-key fallback for Esc's widen/reset, so widening never
    /// depends on a remapped or synthesized Escape.
    #[test]
    fn backspace_widens_like_esc() {
        let mut m = model();
        assert!(
            m.feed_events(&[key(egui::Key::Enter)], None),
            "Enter drilled in"
        );
        assert!(m.is_drilled());
        assert!(
            m.feed_events(&[key(egui::Key::Backspace)], None),
            "Backspace widened"
        );
        assert!(
            !m.is_drilled(),
            "Backspace popped the drill exactly as Esc does"
        );
        // And it still closes the steps sheet, matching Esc's dual role.
        m.feed_events(&[key_shift(egui::Key::S)], None);
        assert!(m.show_sheet());
        assert!(
            m.feed_events(&[key(egui::Key::Backspace)], None),
            "Backspace closed the sheet"
        );
        assert!(!m.show_sheet());
    }

    /// A keyboard move bumps the reframe cue so the canvas keeps the freshly
    /// selected node in view.
    #[test]
    fn keyboard_move_requests_a_reframe() {
        let mut m = model_flow(Flow::Vertical);
        let before = m.frame_gen();
        assert!(
            m.feed_events(&[key(egui::Key::J)], None),
            "j moved the selection"
        );
        assert!(
            m.frame_gen() > before,
            "a keyboard move asks the canvas to reframe"
        );
    }

    /// `y` requests a yank of the selected dotted address (never a screen
    /// position) and flashes it.
    #[test]
    fn yank_requests_the_dotted_address() {
        let mut m = model();
        let sel = m.selected().cloned().expect("a boot selection");
        m.feed_events(&[key(egui::Key::Y)], None);
        assert_eq!(m.take_yank_request(), Some(sel.clone()));
        assert_eq!(m.yank_flash(), Some(&sel));
    }
}
