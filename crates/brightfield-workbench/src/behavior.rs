//! The one `egui_tiles::Behavior` in the product.
//!
//! `egui_tiles` asks a `Behavior` two things about a pane: what to call it,
//! and how to draw it. [`PaneChrome`] answers both from the same place — the
//! pane's [`Subject`] — so a tab title and a header band
//! cannot say different things about the same pane, which is precisely what
//! happened in the shell this replaces.
//!
//! # What the no-document-handle design buys here, and what it does not
//!
//! `tab_title_for_pane` is called for *every* tab in a strip, including the
//! ones not being drawn, and its title comes from the document. It is worth
//! being exact about the borrow that permits that, because the loose version
//! of the argument — that four tabs would need four simultaneous handles to
//! one document — is not true, and was written down here before anyone
//! checked it. `egui_tiles` 0.16 draws a tab bar *before* the active child's
//! `pane_ui`, never nested inside it, so the calls are sequential.
//! Instrumenting a real frame gives `title, title, pane-in, pane-out,
//! pane-in, pane-out`: no title is ever asked for while a pane is mid-draw,
//! so an `Rc<RefCell<_>>` would not panic here, and "it compiles" would prove
//! only that four sequential `&mut self` calls compile, which nearly any
//! ownership shape manages.
//!
//! What the shape does buy is a level down, and is about aliasing *within* one
//! call rather than across several. [`PaneChrome`] holds the document and the
//! item map as **sibling** fields, so the borrow checker splits them and
//! `pane_ui` can borrow an item mutably out of `items` and hand it the
//! document in the same expression. Were the document reached *through* the
//! item, that line would read `item.ui(&mut item.doc, …)` — one `&mut` to the
//! item and a second reaching inside it — and that is E0499. Checked rather
//! than asserted:
//!
//! ```compile_fail
//! struct Doc { n: u32 }
//! trait Item { fn ui(&mut self, doc: &mut Doc); }
//! struct Owning { doc: Doc }
//! impl Item for Owning { fn ui(&mut self, doc: &mut Doc) { doc.n += self.doc.n; } }
//! fn drive(item: &mut Owning) {
//!     item.ui(&mut item.doc); // cannot borrow `*item` as mutable more than once
//! }
//! ```
//!
//! The usual escape from that is an `Rc<RefCell<_>>`, whose discipline is then
//! enforced at runtime instead of by the compiler. That is the whole claim,
//! and it is a smaller one than it replaces.
//!
//! One thing it is **not**: an argument for the destructure in `pane_ui`.
//! Field-level borrow splitting works through `self.doc` and `self.items` just
//! as well, and the body compiles unchanged with the destructure taken out —
//! tried, not assumed. It is there to name the fields once and to make the
//! disjointness legible, and nothing depends on it.

use std::collections::HashSet;

use egui_tiles::{SimplificationOptions, TabState, TileId, Tiles, UiResponse};
use meridian_design::control::TAB_BAR_WIDTH;
use meridian_design::semantic;

use crate::chrome::{self, colour};
use crate::item::{ItemCtx, ItemMap, PaneKey, Request};
use crate::subject::{Action, Subject};
use crate::Mode;

/// The gap `egui_tiles` leaves between two sibling tiles, in logical points.
///
/// One point, the value `egui_tiles`' own `Behavior` default already returns,
/// so declaring it moves no pixels. It is the gap inside a tile tree alone:
/// two regions of the window, and the two sheets of the canvas's split, stand
/// [`chrome::region_gap`] apart. It is declared because it
/// is a term in the window arithmetic on the other side of the crate boundary:
/// a shell sizing a window so that a fixed-size raster fits its centre tile has
/// to subtract the gaps first, and it cannot subtract a number nobody named.
pub const TILE_GAP: f32 = 1.0;

/// The height `egui_tiles` gives a tab strip, in logical points.
///
/// The value `egui_tiles`' own `Behavior` default already returns, so declaring
/// it moves no pixels — and it is declared for exactly the reason [`TILE_GAP`]
/// is. A shell sizing a window so that a fixed-size raster fits the centre tile
/// has to subtract the chrome above it first, and when that centre tile is a
/// *tab* the strip is part of that chrome. It cannot subtract a number nobody
/// named, and the alternative — measuring the strip after a frame has drawn —
/// is not available to a window size computed before any frame exists.
pub const TAB_BAR_HEIGHT: f32 = 24.0;

/// Draws every pane in one view's tree, and names every tab in it.
///
/// Borrowed rather than owning, and built fresh each frame: it holds the
/// view's document and the view's live items for exactly as long as
/// `Tree::ui` runs.
pub struct PaneChrome<'a, D: ?Sized> {
    /// The view's document. The single `&mut D`.
    doc: &'a mut D,
    /// The view's live items, addressed by pane.
    items: &'a mut ItemMap<D>,
    /// Light or dark.
    mode: Mode,
    /// The focused pane, if any — the shell's, not this type's, decision.
    focused: Option<PaneKey>,
    /// Tiles whose parent is a tab container, so their header band is
    /// suppressed. Computed by
    /// [`Workspace::tabbed_tiles`](crate::Workspace::tabbed_tiles) before
    /// `Tree::ui` took its borrow of the tree, because a `Behavior` cannot
    /// hold a reference to the tree it is being run against.
    tabbed: &'a HashSet<TileId>,
    /// Where deferred work goes: verbs the user activated in chrome, and
    /// focus moves. Drained by the shell after `Tree::ui` returns, for the
    /// reason [`Request`] documents — acting on one now would mean
    /// re-entering the tile tree from inside its own draw.
    requests: &'a mut Vec<Request>,
    /// Where each pane that drew an empty state put its resolving button, in
    /// window-space logical points. Appended to, and cleared by the shell once
    /// per frame — see [`PaneChrome::new`].
    ///
    /// A measurement rather than a request, so it does not ride the request
    /// queue. It has to come out through the behaviour because the empty state
    /// is drawn by [`chrome::empty_state`] and not by the pane's own
    /// [`Item::ui`](crate::Item::ui) — no item can record a rect it never
    /// receives, and the alternative is a test clicking a coordinate nothing
    /// derived.
    affordances: &'a mut Vec<(PaneKey, egui::Rect)>,
    /// What the shell says about one pane's node, folded into that pane's
    /// subject before its header is drawn: the breadcrumb, the activities and
    /// the size note. The item cannot know which node the window has in
    /// focus, and the shell can. `None` leaves each subject as its item
    /// describes it.
    header_for: Option<(PaneKey, NodeHeader)>,
    /// What that pane's header did on this draw.
    header_drawn: Option<chrome::HeaderDrawn>,
}

/// The parts of a pane's header that name its node, given by the shell.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NodeHeader {
    /// Where the node sits, most general first.
    pub breadcrumb: Vec<crate::subject::Crumb>,
    /// The node's activities, and the one shown.
    pub activities: Option<(Vec<crate::subject::ActivityChoice>, usize)>,
    /// The node's kind and size.
    pub size_note: Option<String>,
    /// Stale spine state words shown beside the table name.
    pub state_note: Option<(String, crate::subject::Tone)>,
    /// Whether the pane draws a part of the node, named by its own title. Its
    /// title then follows the node's crumbs as the last one, so the header
    /// still says which part, and which version of it, the pane shows.
    pub titled: bool,
    /// The claim the header leads with in place of the crumbs, when the pane
    /// shows something its author wrote one for.
    pub claim: Option<crate::subject::Claim>,
    /// The width, in whole logical points, held back from the header's leading
    /// end for controls the shell draws beside the activity switcher.
    pub trailing_reserve: u16,
}

impl NodeHeader {
    /// Fold these parts into `subject`, replacing what it said of them.
    #[must_use]
    pub fn apply(&self, mut subject: Subject) -> Subject {
        subject.breadcrumb.clone_from(&self.breadcrumb);
        if self.titled && !subject.breadcrumb.is_empty() {
            let title = subject.title.clone();
            subject.breadcrumb.push(crate::subject::Crumb::new(title));
        }
        subject.activities.clone_from(&self.activities);
        subject.size_note.clone_from(&self.size_note);
        subject.state_note.clone_from(&self.state_note);
        subject.claim.clone_from(&self.claim);
        subject.trailing_reserve = subject.trailing_reserve.max(self.trailing_reserve);
        subject
    }
}

impl<'a, D: ?Sized> PaneChrome<'a, D> {
    /// Build the behaviour for one region's draw.
    ///
    /// **`affordances` is not cleared here**, and the shell clears it once per
    /// frame instead. One window lays several regions out in one frame — a
    /// navigator rail, a canvas, an inspector rail — and each needs its own
    /// borrow of its own document, so each builds its own `PaneChrome`.
    /// Clearing on construction meant the last region built wiped what the
    /// earlier ones had recorded, and `affordance_rect` then answered `None`
    /// for a button that was on screen. Held by
    /// `two_pane_chromes_in_one_frame_both_record_their_affordances`.
    pub fn new(
        doc: &'a mut D,
        items: &'a mut ItemMap<D>,
        mode: Mode,
        focused: Option<PaneKey>,
        tabbed: &'a HashSet<TileId>,
        requests: &'a mut Vec<Request>,
        affordances: &'a mut Vec<(PaneKey, egui::Rect)>,
    ) -> Self {
        Self {
            doc,
            items,
            mode,
            focused,
            tabbed,
            requests,
            affordances,
            header_for: None,
            header_drawn: None,
        }
    }

    /// Fold `header` into `key`'s subject when that pane is drawn.
    #[must_use]
    pub fn with_node_header(mut self, key: PaneKey, header: NodeHeader) -> Self {
        self.header_for = Some((key, header));
        self
    }

    /// What the header of the pane named by [`Self::with_node_header`] did,
    /// once it has drawn. An activity click is already queued as a
    /// [`Request::VerbByPointer`]; a linked crumb's click is the caller's to
    /// act on.
    #[must_use]
    pub fn header_drawn(&self) -> Option<&chrome::HeaderDrawn> {
        self.header_drawn.as_ref()
    }

    /// Draw one pane's body straight into `ui`, with no frame and no header
    /// band, so the body grows `ui` as it draws and the next thing laid out in
    /// `ui` follows it.
    ///
    /// This is what a section of a stacked rail holds: the section's header
    /// names the pane, so a header band would name it twice, and a frame that
    /// filled the rest of the rail would cover the sections below it. The
    /// pane's empty state, its item context and focus on a press behave as in
    /// [`egui_tiles::Behavior::pane_ui`]; the press is read over the rect the
    /// body drew, so a press in another section focuses that section's pane.
    pub fn body_ui(&mut self, ui: &mut egui::Ui, tile: TileId, key: PaneKey) {
        let mode = self.mode;
        let Some(item) = self.items.get_mut(&key) else {
            chrome::orphan_pane(ui, key, mode);
            return;
        };
        let top = ui.cursor().min;
        let subject = item.subject(&*self.doc);
        if let Some(empty) = &subject.empty_state {
            let drawn = chrome::empty_state(ui, empty, mode);
            if let Some(rect) = drawn.affordance {
                self.affordances.push((key, rect));
            }
            match drawn.activated {
                Some(Action::Verb(verb)) => self.requests.push(Request::VerbByPointer(verb)),
                Some(Action::Open(id)) => self.requests.push(Request::Open(id)),
                None => {}
            }
        } else {
            let mut cx = ItemCtx::new(mode, key, tile, self.focused == Some(key), self.requests);
            item.ui(self.doc, ui, &mut cx);
        }
        let drawn =
            egui::Rect::from_min_max(top, egui::pos2(ui.max_rect().right(), ui.cursor().min.y));
        if ui.rect_contains_pointer(drawn)
            && ui.input(|i| i.pointer.any_pressed())
            && pressed_on_own_layer(ui)
            && self.focused != Some(key)
        {
            self.requests.push(Request::Focus(key));
        }
    }
}

/// Whether the pointer is on `ui`'s own layer or one under it, and not on a
/// layer egui draws over it.
///
/// A pane gives itself the focus on a press inside its rect, read from the
/// context and not through a response, so egui's paint order does not keep a
/// press on a floating area from the pane that area covers. This does: a
/// press on a higher layer is left to that layer. With no pointer position
/// there is nothing over the pane to defer to.
fn pressed_on_own_layer(ui: &egui::Ui) -> bool {
    let own = ui.layer_id().order;
    ui.input(|i| i.pointer.interact_pos())
        .and_then(|at| ui.ctx().layer_id_at(at))
        .is_none_or(|layer| layer.order <= own)
}

impl<D: ?Sized> egui_tiles::Behavior<PaneKey> for PaneChrome<'_, D> {
    /// The tab title, read from a pane that is **not** drawing.
    ///
    /// A pane whose item this build cannot construct still gets a title —
    /// its key — rather than an empty tab. A nameless tab beside named ones
    /// reads as a rendering bug; the key names the actual cause.
    fn tab_title_for_pane(&mut self, pane: &PaneKey) -> egui::WidgetText {
        match self.items.get(pane) {
            Some(item) => item.subject(self.doc).title.into(),
            None => pane.to_string().into(),
        }
    }

    /// One tab, drawn as a line tab: the title with no box and no outline round
    /// it, in the secondary ink, and the open one in the primary ink with a
    /// [`TAB_BAR_WIDTH`] bar under it.
    ///
    /// The strip is `meridian-egui`'s line-tab treatment, the one a rail's names
    /// are drawn through ([`chrome::rail_selector`]), painted here from the same
    /// tokens rather than through `line_tabs` itself: `egui_tiles` asks for one
    /// tab at a time and needs a tab that can be dragged, and `line_tabs` draws
    /// a whole strip and reports a click but not a drag. What is left of `egui_tiles`' own
    /// tab is what it needs — the sensed rect, and the gap a dragged tab leaves.
    /// No tab in the product closes (`is_tab_closable` stays at its default), so
    /// no close button is drawn.
    fn tab_ui(
        &mut self,
        tiles: &mut Tiles<PaneKey>,
        ui: &mut egui::Ui,
        id: egui::Id,
        tile_id: TileId,
        state: &TabState,
    ) -> egui::Response {
        let sem = semantic(self.mode.is_dark());
        let galley = self.tab_title_for_tile(tiles, tile_id).into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            chrome::line_tab_font(ui),
        );
        let (_, cell) = ui.allocate_space(egui::vec2(
            chrome::line_tab_width(&galley),
            ui.available_height(),
        ));

        let draggable = self.is_tile_draggable(tiles, tile_id);
        let response = ui.interact(
            cell,
            id,
            if draggable {
                egui::Sense::click_and_drag()
            } else {
                egui::Sense::click()
            },
        );
        let response = if draggable {
            response.on_hover_cursor(self.tab_hover_cursor_icon())
        } else {
            response
        };

        // A tab being dragged leaves a gap where it was.
        if ui.is_rect_visible(cell) && !state.is_being_dragged {
            let ink = if state.active {
                sem.text.primary
            } else {
                sem.text.secondary
            };
            if state.active {
                let bar = egui::Rect::from_min_max(
                    egui::pos2(cell.left(), cell.bottom() - TAB_BAR_WIDTH),
                    cell.right_bottom(),
                );
                ui.painter()
                    .rect_filled(bar, 0.0, colour(sem.tabs.active_bar));
            }
            // Centred above the bar, so the open tab's bar is not a line through
            // its own title.
            let centre_y = cell.top() + (cell.height() - TAB_BAR_WIDTH) / 2.0;
            let top = meridian_egui::widgets::optically_centred_galley_top(&galley, centre_y);
            ui.painter().galley(
                egui::pos2(cell.left() + meridian_egui::TOKENS.space[4], top),
                galley,
                colour(ink),
            );
        }
        response
    }

    /// The strip's one rule, under the tabs and across the whole of the bar.
    ///
    /// `egui_tiles` calls this once per tab bar, after it has filled the bar and
    /// before it lays the tabs out, so the open tab's bar is drawn over the rule
    /// it stands on. It is where the rule is drawn because this is the hook in a
    /// `Behavior` that runs once per strip, and the bar's rect is this `Ui`'s.
    fn top_bar_right_ui(
        &mut self,
        _tiles: &Tiles<PaneKey>,
        ui: &mut egui::Ui,
        _tile_id: TileId,
        _tabs: &egui_tiles::Tabs,
        _scroll_offset: &mut f32,
    ) {
        let bar = ui.max_rect();
        let rule = egui::Rect::from_min_max(
            egui::pos2(bar.left(), bar.bottom() - chrome::LINE_TAB_RULE),
            bar.max,
        );
        ui.painter().rect_filled(
            rule,
            0.0,
            colour(semantic(self.mode.is_dark()).borders.divider),
        );
    }

    /// Draw one pane: its chrome from its subject, then its body.
    fn pane_ui(&mut self, ui: &mut egui::Ui, tile: TileId, pane: &mut PaneKey) -> UiResponse {
        // Destructured to name the fields once. Field-level borrow splitting
        // would work through `self.doc` and `self.items` too — the body
        // compiles either way — so this is legibility, not a requirement. The
        // requirement is that the document and the items are siblings rather
        // than nested; see the module docs.
        let Self {
            doc,
            items,
            mode,
            focused,
            tabbed,
            requests,
            affordances,
            header_for,
            header_drawn,
        } = self;
        let mode = *mode;
        let key = *pane;

        let Some(item) = items.get_mut(&key) else {
            chrome::orphan_pane(ui, key, mode);
            return UiResponse::None;
        };

        let outer = ui.max_rect();
        let mut subject = item.subject(&**doc);
        let named = header_for.as_ref().filter(|(k, _)| *k == key);
        if let Some((_, header)) = named {
            subject = header.apply(subject);
        }
        let (mut body, drawn) =
            chrome::pane_frame_drawn(ui, &subject, !tabbed.contains(&tile), mode);
        if let Some(verb) = drawn.activity {
            requests.push(Request::VerbByPointer(verb));
        }
        if named.is_some() {
            *header_drawn = Some(drawn);
        }

        if let Some(empty) = &subject.empty_state {
            // The empty state is drawn *instead of* the item, which is what
            // makes it impossible to forget: it is not a branch a pane author
            // has to remember to write inside their own draw.
            let drawn = chrome::empty_state(&mut body, empty, mode);
            if let Some(rect) = drawn.affordance {
                affordances.push((key, rect));
            }
            match drawn.activated {
                Some(Action::Verb(verb)) => requests.push(Request::VerbByPointer(verb)),
                Some(Action::Open(id)) => requests.push(Request::Open(id)),
                None => {}
            }
        } else {
            let mut cx = ItemCtx::new(mode, key, tile, *focused == Some(key), requests);
            item.ui(doc, &mut body, &mut cx);
        }

        // Focus follows a press anywhere in the pane, observed rather than
        // consumed: `Ui::interact` over the whole pane would sit in front of
        // every widget the item just drew and swallow their clicks, so this
        // reads the pointer state the item has already had its chance at.
        //
        // `any_pressed` is global and `outer` is this pane's rect as it was
        // before the body drew, so where the press was is not enough: a press
        // inside a floating `egui::Area` that overlaps this pane, such as a
        // card a view hangs over its neighbour, is that area's and not the
        // pane's under it. [`pressed_on_own_layer`] asks egui which layer the
        // press landed in.

        if ui.rect_contains_pointer(outer)
            && ui.input(|i| i.pointer.any_pressed())
            && pressed_on_own_layer(ui)
            && *focused != Some(key)
        {
            requests.push(Request::Focus(key));
        }

        UiResponse::None
    }

    /// The gap between sibling tiles — [`TILE_GAP`], stated rather than
    /// inherited, because a shell's window arithmetic has to subtract it.
    fn gap_width(&self, _style: &egui::Style) -> f32 {
        TILE_GAP
    }

    /// The height of a tab strip — [`TAB_BAR_HEIGHT`], stated rather than
    /// inherited, for the same reason the tile gap above it is.
    fn tab_bar_height(&self, _style: &egui::Style) -> f32 {
        TAB_BAR_HEIGHT
    }

    /// Simplification stays **off**, and that is load-bearing twice.
    ///
    /// `egui_tiles`' default options prune and collapse containers during
    /// layout. That would rewrite the tree from inside the draw, which the
    /// dirty tracker would correctly read as a layout change and write to
    /// disk — a file rewritten on the first frame of every boot. It would
    /// also silently dissolve a view's declared arrangement, and the registry
    /// is meant to be the single declaration of that.
    fn simplification_options(&self) -> SimplificationOptions {
        SimplificationOptions::OFF
    }
}
