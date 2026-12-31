//! The right rail's `Columns` tab: which of the rail's two tabs is shown,
//! which table the column explorer describes, and drawing it.
//!
//! The rail draws before the canvas, so the table is decided from what the
//! window holds rather than from what the canvas drew: the same reads the
//! grid's header band is drawn from, so the tab never describes one table
//! while the grid shows another.

use std::rc::Rc;
use std::sync::Arc;

use brightfield_engine::semantic::SchemaCatalogue;
use brightfield_engine::ColumnProfile;
use brightfield_protocol::graph::AssetId;
use brightfield_workbench::chrome;
use meridian_design::{control, semantic, spacing, typography};

use crate::app::ChartDoc;
use crate::column_explorer::{
    draw_column_explorer, explorer_columns, ColumnExplorerDrawn, ColumnExplorerState,
    ExplorerAction, ExplorerFilter, ExplorerInput, RebinState,
};
use crate::column_header::ColumnBandFacts;
use crate::column_profiles::{PreviewProfilesRead, ProfileKey};
use crate::design::Mode;
use crate::explorer_filter::{ExplorerFilterState, RUN_TO_BRUSH, STATEMENT_NOT_FILTERED};
use crate::explorer_rebin::{
    ExplorerRebins, RebinFrom, SessionRows, NO_CONNECTION_HELD, NO_CONNECTION_PREVIEW,
    NO_CONNECTION_STATEMENT,
};
use crate::filter_profiles::{FilterAnswer, FilterProfileStatus};
use crate::mini_map_card::{
    draw_mini_map_card, hero_card_title, hero_open_label, preview_size_for_card, MiniMapCardAction,
    MiniMapCardDrawn, MiniMapCardInput, MiniMapCardState,
};
use crate::shelf::Binding;
use crate::typed_sql::{TypedProfile, TypedSource};

use super::overlay::Overlay;
use super::{CanvasHolds, MeridianApp, NodeView, PREVIEW_REQUIRES_DATA_FILE};

/// Which of the right rail's two tabs it shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RightRailTab {
    /// The columns of the table the canvas holds, one explorer row each.
    #[default]
    Columns,
    /// The inspector's stacked sections.
    Inspector,
}

/// The word the rail's strip and its collapsed stub name the Columns tab by.
pub const COLUMNS_TAB: &str = "Columns";

/// The word the rail's strip and its collapsed stub name the Details tab by.
pub const DETAILS_TAB: &str = "Details";

/// What the Columns tab says over the whole table's columns while a `where`
/// holds and the rows it keeps could not be profiled.
pub const WHOLE_TABLE_NOTICE: &str = "Showing whole-table profiles (filter preview limit)";

/// What the Columns tab says while the rows a `where` keeps are being
/// profiled: over the last answer, or over the whole table before the first.
pub const FILTER_READING: &str = "Reading the rows the filter keeps\u{2026}";

/// What the Columns tab says over a step that has not run: its columns are
/// those of a preview, which reads every row the step makes on a connection
/// of its own and keeps none of them.
pub const UNRUN_NOTICE: &str = "Not run: profiled from a preview of the step's rows";

/// What the Columns tab says with no table's rows on the canvas.
pub const NO_TABLE_TITLE: &str = "No table on the canvas";

/// The line under [`NO_TABLE_TITLE`].
pub const NO_TABLE_BODY: &str = "Open a table's grid to see its columns here.";

/// What the Columns tab says when the canvas holds rows it has no profile of.
pub const NOT_PROFILED_TITLE: &str = "Columns not profiled";

/// Why the rows of an operation being made have no profile.
pub const MAKING_BODY: &str =
    "The grid shows the rows of the operation being made, which are not profiled.";

/// Why the rows beside a chart file opened on its own have no profile.
pub const CHART_FILE_BODY: &str =
    "A chart file's rows are not profiled. Open its data file to see its columns here.";

/// What the Columns tab says while a statement's rows are profiled.
pub const STATEMENT_READING: &str = "Reading the statement's columns\u{2026}";

/// The canvas and selection the rail's tab was last chosen against.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct TabSeen {
    canvas: CanvasHolds,
    pub(super) grid: bool,
    selected: Option<AssetId>,
}

/// Which table the explorer describes: a change of it forgets what belonged
/// to the last one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ExplorerTable {
    /// The table the window holds, by its node.
    Held(Option<AssetId>),
    /// An unrun step's preview, by the step.
    Preview(String),
    /// The rows of the statement on the statement form, by the serial of
    /// the answer read of them: another statement's answer is another table,
    /// while typing that has not yet been answered is the same one.
    Typed(u64),
    /// The rows of an operation being made, by the step it would be.
    Making(String),
    /// No table.
    Nothing,
}

/// **The rows the Columns tab lists while a filter holds**: the profiles of
/// the rows the whole condition keeps, with each column the explorer filters
/// replaced by its profile over the rows every *other* condition keeps (the
/// whole table's, where nothing else narrows it), so a filtered column's
/// other values stay listed.
pub(super) struct ShownRows {
    rows: Arc<[ColumnProfile]>,
    own: Arc<std::collections::BTreeMap<String, ColumnProfile>>,
    /// Each filtered column with the condition it is drawn under.
    excluding: Vec<(String, Option<String>)>,
    /// The list as drawn, built on the first frame that draws it.
    listed: Option<Arc<[ColumnProfile]>>,
    /// The table's facts they were narrowed from, and the facts narrowed to
    /// the list as drawn.
    facts: Option<(Rc<ColumnBandFacts>, Rc<ColumnBandFacts>)>,
}

impl ShownRows {
    pub(super) fn new(answer: &FilterAnswer, excluding: Vec<(String, Option<String>)>) -> Self {
        Self {
            rows: Arc::clone(&answer.rows),
            own: Arc::clone(&answer.own),
            excluding,
            listed: None,
            facts: None,
        }
    }

    /// **The facts of the list as drawn**, `whole` being the table's and
    /// `band` the grid's header band's. The band's are measured over the
    /// rows the whole condition keeps, which a filtered column's row and
    /// card do not describe, so with a column filtered the table's facts are
    /// narrowed to the listed profiles and each column's share of values not
    /// valid is carried to the rows its own row shows.
    fn facts(
        &mut self,
        whole: &Rc<ColumnBandFacts>,
        band: Rc<ColumnBandFacts>,
        held: &[ColumnProfile],
    ) -> Rc<ColumnBandFacts> {
        if self.excluding.is_empty() {
            return band;
        }
        if let Some((from, facts)) = &self.facts {
            if Rc::ptr_eq(from, whole) {
                return Rc::clone(facts);
            }
        }
        let facts = Rc::new(whole.narrowed(&self.listed(held)));
        self.facts = Some((Rc::clone(whole), Rc::clone(&facts)));
        facts
    }

    /// Whether this is the list of `answer` under `excluding`.
    pub(super) fn of(&self, answer: &FilterAnswer, excluding: &[(String, Option<String>)]) -> bool {
        Arc::ptr_eq(&self.rows, &answer.rows)
            && Arc::ptr_eq(&self.own, &answer.own)
            && self.excluding == excluding
    }

    /// The condition `column` is drawn under, when the explorer filters it:
    /// `Some(None)` for the whole table.
    fn condition_of(&self, column: &str) -> Option<Option<&str>> {
        self.excluding
            .iter()
            .find(|(name, _)| name == column)
            .map(|(_, condition)| condition.as_deref())
    }

    /// The profiles to list, `whole` being the whole table's.
    fn listed(&mut self, whole: &[ColumnProfile]) -> Arc<[ColumnProfile]> {
        if let Some(listed) = &self.listed {
            return Arc::clone(listed);
        }
        let expanded_rows = ColumnProfile::expand_struct_fields(&self.rows);
        let listed: Arc<[ColumnProfile]> = if self.excluding.is_empty() {
            expanded_rows.into()
        } else {
            let expanded_whole = ColumnProfile::expand_struct_fields(whole);
            expanded_rows
                .into_iter()
                .map(|profile| {
                    match self.condition_of(&profile.name) {
                        Some(Some(_)) => self.own.get(&profile.name).cloned(),
                        Some(None) => expanded_whole
                            .iter()
                            .find(|w| w.name == profile.name)
                            .cloned(),
                        None => None,
                    }
                    .unwrap_or(profile)
                })
                .collect()
        };
        self.listed = Some(Arc::clone(&listed));
        listed
    }
}

/// The filter a frame of the Columns tab draws and edits.
#[derive(Clone, Debug, Default)]
pub(super) struct FilterFeed {
    /// What the reader has chosen.
    state: ExplorerFilterState,
    /// Why a value or a histogram takes no click, when it takes none.
    refusal: Option<&'static str>,
    /// Whether a selection made on a chart narrows the rows.
    chart_selection: bool,
    /// How the figures stand against the filter.
    status: FilterProfileStatus,
    /// Each filtered column with the condition its card is drawn under.
    own: Vec<(String, Option<String>)>,
    /// Why `Keep as filter` cannot take what is held, when it cannot.
    keep_refusal: Option<&'static str>,
}

impl FilterFeed {
    /// A feed whose values take no click, for `refusal`.
    fn refused(refusal: &'static str) -> Self {
        Self {
            refusal: Some(refusal),
            ..Self::default()
        }
    }
}

/// What the Columns tab draws this frame, worked out before the rail draws.
pub(super) enum ExplorerFeed {
    /// Columns to list, with a line over them where one is owed, and where
    /// an open card's rows can be binned again on a `log` or `symlog` scale.
    Columns {
        profiles: Arc<[ColumnProfile]>,
        facts: Rc<ColumnBandFacts>,
        notice: Option<&'static str>,
        rebin: RebinFrom,
        filter: Box<FilterFeed>,
    },
    /// A count of the columns a hidden tab would list, known without a read.
    Counted(usize),
    /// The columns are being read.
    Reading(String),
    /// Nothing to list, and why.
    Empty { headline: String, body: String },
}

impl ExplorerFeed {
    /// How many columns the tab lists, for the strip's `Columns (N)`.
    pub(super) fn columns(&self) -> Option<usize> {
        match self {
            Self::Columns { profiles, .. } => Some(profiles.len()),
            Self::Counted(n) => Some(*n),
            Self::Reading(_) | Self::Empty { .. } => None,
        }
    }

    fn empty(headline: &str, body: impl Into<String>) -> Self {
        Self::Empty {
            headline: headline.to_owned(),
            body: body.into(),
        }
    }
}

/// The strip's word for the Columns tab: with the count of the columns it
/// lists, where it lists some.
pub(super) fn columns_label(count: Option<usize>) -> String {
    count.map_or_else(
        || COLUMNS_TAB.to_owned(),
        |n| format!("{COLUMNS_TAB} ({n})"),
    )
}

/// Number of columns the explorer lists for `profiles`, counting each
/// profiled `STRUCT` column's leaf fields in place of the parent struct.
fn expanded_column_count(profiles: &[ColumnProfile]) -> usize {
    profiles.iter().map(|c| c.struct_fields.len().max(1)).sum()
}

/// Expand `STRUCT` columns carrying profiled leaf fields into their leaf
/// entries for the Column Explorer, sharing the existing `Arc` when no struct
/// column needs expanding.
fn expand_arc_profiles(profiles: &Arc<[ColumnProfile]>) -> Arc<[ColumnProfile]> {
    if profiles.iter().any(|c| !c.struct_fields.is_empty()) {
        ColumnProfile::expand_struct_fields(profiles).into()
    } else {
        Arc::clone(profiles)
    }
}

/// How many column cards stand open beside a chart.
pub(super) const LINKED_CARDS: usize = 3;

/// What the window keeps of the right rail's tabs and its column explorer.
#[derive(Default)]
pub(super) struct ExplorerRail {
    /// The tab shown.
    pub(super) tab: RightRailTab,
    /// What the tab was last chosen against; `None` until the first frame
    /// and after a document arrives, so the next frame chooses afresh.
    seen: Option<TabSeen>,
    /// The explorer's open cards, filter, scales, sort and scroll.
    pub(super) state: ColumnExplorerState,
    /// The table the explorer last described.
    table: Option<ExplorerTable>,
    /// The cards the window opened beside the chart on the canvas and the
    /// reader has left open: what leaving the chart closes again.
    linked: Vec<String>,
    /// How the figures stand against the condition the grid's rows are read
    /// under: while they could not be profiled, the tab lists the whole
    /// table's columns under [`WHOLE_TABLE_NOTICE`].
    pub(super) filter_status: FilterProfileStatus,
    /// The rows the tab lists while a condition holds and its rows are read.
    pub(super) shown: Option<ShownRows>,
    /// Each filtered column with the condition the last frame's feed had its
    /// card re-binned under: what a test reads.
    pub(super) own_fed: Vec<(String, Option<String>)>,
    /// What the explorer drew on the last frame; `None` on a frame the
    /// Columns tab did not draw it.
    pub(super) drawn: Option<ColumnExplorerDrawn>,
    /// The line the Columns tab drew over or in place of the explorer on the
    /// last frame: its notice, its reading line or its empty state's headline.
    pub(super) said: Option<String>,
    /// The strip's words on the last frame, in order.
    pub(super) labels: Vec<String>,
    /// The statement answer the explorer last described, held so its
    /// allocation is not reused, with its serial.
    typed_answer: Option<(Arc<[crate::one_step::ColumnFacts]>, u64)>,
    /// The open cards' `log` and `symlog` pictures, read on a worker.
    pub(super) rebins: ExplorerRebins,
    /// Session-scoped collapse state for the pinned auto-chart mini-map card.
    pub(super) mini_map: MiniMapCardState,
    /// What the pinned auto-chart mini-map card drew on the last frame; `None`
    /// when hidden (Split/Chart auto-hide, no auto-chart, Inspector tab, or
    /// collapsed rail).
    pub(super) mini_map_drawn: Option<MiniMapCardDrawn>,
}

impl ExplorerRail {
    /// **Choose the tab for what the canvas holds.** A canvas that moved to
    /// another node or view puts the tab on Columns when it shows a table's
    /// grid and on Inspector otherwise; a pick of a node other than the one
    /// the canvas shows, with the canvas where it was, puts it on Inspector,
    /// where that node's details are. Otherwise the tab the reader chose stands. While an
    /// operation is asked the ask's tab stands, and the canvas is looked at
    /// again once the ask ends.
    pub(super) fn follow(&mut self, now: TabSeen, asking: bool) {
        if asking {
            return;
        }
        match &self.seen {
            Some(seen) if seen.canvas == now.canvas && seen.grid == now.grid => {
                // A pick of the node the canvas already shows, as a landing
                // on its grid makes a frame late, picks nothing new to show.
                let picked_another = seen.selected != now.selected
                    && now
                        .selected
                        .as_ref()
                        .is_some_and(|picked| now.canvas.node() != Some(picked));
                if picked_another {
                    self.tab = RightRailTab::Inspector;
                }
            }
            _ => {
                self.tab = if now.grid {
                    RightRailTab::Columns
                } else {
                    RightRailTab::Inspector
                };
            }
        }
        self.seen = Some(now);
    }

    /// Note the table the explorer describes this frame, forgetting the last
    /// one's cards, filter, scales and scroll when it is another.
    pub(super) fn describe(&mut self, table: ExplorerTable) {
        if self.table.as_ref() != Some(&table) {
            self.state.table_changed();
            self.linked.clear();
            self.rebins.forget();
            self.shown = None;
            self.table = Some(table);
        }
    }

    /// **Open the cards linked to the chart on the canvas**, `wanted` being
    /// their columns in order, or none where no chart is.
    ///
    /// Only a change acts: a card whose column stopped being wanted closes, a
    /// column newly wanted opens, and between changes the reader's own opening
    /// and closing stands. A card the reader had open already is theirs, and
    /// leaving the chart leaves it.
    pub(super) fn link(&mut self, wanted: Vec<String>) {
        if self.state.leading == wanted {
            return;
        }
        for gone in self.linked.extract_if(.., |name| !wanted.contains(name)) {
            self.state.open.remove(&gone);
        }
        for name in &wanted {
            if !self.state.leading.contains(name) && self.state.open.insert(name.clone()) {
                self.linked.push(name.clone());
            }
        }
        self.state.leading = wanted;
        self.state.scroll = 0.0;
    }

    /// A document arrived, or the open one was read again: forget what the
    /// explorer held, and, unless the rails are kept as they stood, choose
    /// the tab afresh.
    pub(super) fn document_changed(&mut self, keep_tab: bool) {
        self.state.table_changed();
        self.linked.clear();
        self.rebins.forget();
        self.table = None;
        self.typed_answer = None;
        self.filter_status = FilterProfileStatus::Current;
        self.shown = None;
        if !keep_tab {
            self.seen = None;
        }
    }
}

/// What the explorer's feed is worked out from, read off the frame before
/// the rail draws.
pub(super) struct FeedInputs<'a> {
    /// Whether the graph holds the canvas.
    pub(super) graph_on_canvas: bool,
    /// The step the statement form's or an operation's rows are shown as.
    pub(super) typed: Option<&'a str>,
    /// The unrun step the grid previews, and what its profile is read from.
    pub(super) preview: Option<(&'a str, Option<&'a (ProfileKey, TypedSource)>)>,
    /// What the canvas's pane says, headline and sentence, while it holds a
    /// node whose rows the window does not hold: the tab says the same.
    pub(super) unheld: Option<(String, &'a str)>,
    /// The profiles of the table the window holds.
    pub(super) held: &'a Arc<[ColumnProfile]>,
    /// Whether the rail is open on its Columns tab this frame. A hidden tab
    /// starts no read and builds no facts: it counts what is already known.
    pub(super) draws: bool,
}

impl MeridianApp {
    /// What the rail's tab is chosen against now: the canvas, whether it
    /// shows a table's grid (alone, in a split or beneath its chart) or the
    /// suggestions for a new chart of one, and the spine's selection.
    ///
    /// The rows a chart file opened on its own shows beside it in a split are
    /// not a table's grid here: nothing profiled them, so the Columns tab
    /// would have nothing to list.
    pub(super) fn tab_seen_now(&self) -> TabSeen {
        let grid = !self.graph_on_canvas()
            && !self.model.as_deref().is_some_and(super::ModelDoc::shown)
            && (self.canvas_holds.view() == Some(NodeView::Grid)
                || self.model_behind_grid()
                || self.chart_has_its_rows()
                || self.four_square_shown().is_some());
        TabSeen {
            canvas: self.canvas_holds.clone(),
            grid,
            selected: self.protocol.doc.model.selected().cloned(),
        }
    }

    /// **The columns whose cards stand open beside the chart on the canvas**:
    /// the first [`LINKED_CARDS`] number or date columns of its table, in the
    /// table's order, that the chart puts on neither x nor y. A column of one
    /// value has nothing to picture, one that numbers the rows draws a flat
    /// block and a lineage column is Brightfield's own, so none takes a place. Empty where the canvas holds no chart
    /// with its rows beneath.
    ///
    /// `None` while the shelf previews a column the cursor is passing over:
    /// the cards wait for the one that is kept.
    pub(super) fn linked_columns(&self, held: &[ColumnProfile]) -> Option<Vec<String>> {
        if !self.rows_beneath() {
            return Some(Vec::new());
        }
        if self.charts.doc.shelf_preview().is_some() {
            return None;
        }
        let placed = super::shelf_host::hero_shelf_channels(&self.charts.doc);
        let on_axis = |name: &str| {
            placed.as_ref().is_some_and(|channels| {
                [&channels.x, &channels.y].into_iter().any(|on| match on {
                    Binding::Column(column) => column == name,
                    Binding::Summary { column, .. } => column.as_deref() == Some(name),
                    Binding::Expression | Binding::Unset => false,
                })
            })
        };
        Some(
            ColumnProfile::expand_struct_fields(held)
                .iter()
                .filter(|p| p.moments.is_some() || p.temporal.is_some())
                .filter(|p| !crate::protocol_panels::is_lineage_column(&p.name))
                .filter(|p| p.distinct > 1 && !crate::dashboard::numbers_the_rows(p))
                .filter(|p| !on_axis(&p.name))
                .take(LINKED_CARDS)
                .map(|p| p.name.clone())
                .collect(),
        )
    }

    /// The tab the right rail shows.
    #[must_use]
    pub fn right_rail_tab(&self) -> RightRailTab {
        self.explorer.tab
    }

    /// Put the right rail on `tab`, as a click on its name in the strip does.
    ///
    /// The reader's pick: while an ask holds the rail, the way it stood before
    /// the ask takes this tab, open, so the ask's end leaves it where the
    /// reader put it. The sections an ask opened still go back as they stood.
    pub fn set_right_rail_tab(&mut self, tab: RightRailTab) {
        self.explorer.tab = tab;
        self.reader_picked_tab_during_ask(tab);
        let now = self.tab_seen_now();
        self.explorer.seen = Some(now);
    }

    /// What the column explorer drew on the last frame: `None` on a frame
    /// the Columns tab drew no explorer.
    #[must_use]
    pub fn column_explorer_drawn(&self) -> Option<&ColumnExplorerDrawn> {
        self.explorer.drawn.as_ref()
    }

    /// Each column the explorer filters whose card is drawn over rows other
    /// than the listed ones, with the condition its `log` picture is read
    /// under, as the last frame's feed gave them.
    #[doc(hidden)]
    #[must_use]
    pub fn explorer_card_conditions(&self) -> &[(String, Option<String>)] {
        &self.explorer.own_fed
    }

    /// The line the Columns tab drew over or in place of the explorer on the
    /// last frame: its notice, its reading line or its empty state's headline.
    #[must_use]
    pub fn column_explorer_said(&self) -> Option<&str> {
        self.explorer.said.as_deref()
    }

    /// The words of the right rail's strip on the last frame it was open.
    #[must_use]
    pub fn right_rail_labels(&self) -> &[String] {
        &self.explorer.labels
    }

    /// The column explorer's state: open cards, filter, scales, sort, scroll.
    #[must_use]
    pub fn column_explorer_state(&self) -> &ColumnExplorerState {
        &self.explorer.state
    }

    /// Session state of the pinned auto-chart mini-map card at the top of the
    /// `Columns` tab.
    #[must_use]
    pub const fn mini_map_card_state(&self) -> MiniMapCardState {
        self.explorer.mini_map
    }

    /// What the pinned auto-chart mini-map card drew on the last frame, or
    /// `None` when hidden (Split/Chart auto-hide, no auto-chart, Inspector tab,
    /// or collapsed rail).
    #[must_use]
    pub fn mini_map_card_drawn(&self) -> Option<&MiniMapCardDrawn> {
        self.explorer.mini_map_drawn.as_ref()
    }

    /// The open cards' `log` and `symlog` pictures: those kept, the read
    /// under way, and how many reads were started.
    #[doc(hidden)]
    #[must_use]
    pub fn explorer_rebins(&self) -> &ExplorerRebins {
        &self.explorer.rebins
    }

    /// **What the Columns tab describes this frame**, by the grid's own
    /// reads: a statement's or an operation's rows while the grid shows
    /// them, an unrun step's preview, and otherwise the table the window
    /// holds, measured over the rows the grid's `where` keeps once they are
    /// read.
    pub(super) fn explorer_feed(
        &mut self,
        ctx: &egui::Context,
        inputs: &FeedInputs<'_>,
    ) -> (ExplorerTable, ExplorerFeed) {
        self.explorer.own_fed.clear();
        // A panel Protocol's gallery holds the canvas as a chart with no
        // tile open; its table's own grid is a grid like any other.
        let tiles_gallery = matches!(self.canvas_holds, CanvasHolds::Chart)
            && self.tiles.as_ref().is_some_and(|t| t.selected().is_none());
        if inputs.graph_on_canvas
            || tiles_gallery
            || matches!(
                self.canvas_holds,
                CanvasHolds::Report { .. } | CanvasHolds::Step { .. }
            )
        {
            return (
                ExplorerTable::Nothing,
                ExplorerFeed::empty(NO_TABLE_TITLE, NO_TABLE_BODY),
            );
        }
        if let Some(step) = self.making_grid_step() {
            return (
                ExplorerTable::Making(step),
                ExplorerFeed::empty(NOT_PROFILED_TITLE, MAKING_BODY),
            );
        }
        let statement = matches!(self.overlay, Some(Overlay::Statement(_)))
            && (inputs.typed.is_some() || self.typed_where_in_grid.is_some());
        if statement {
            // An answer not yet in leaves the explorer on the last answer's
            // table, so typing does not forget the reader's cards.
            let unanswered = match &self.explorer.table {
                Some(ExplorerTable::Typed(answer)) => ExplorerTable::Typed(*answer),
                _ => ExplorerTable::Typed(0),
            };
            let feed = match &self.typed_profile_in_grid {
                Some(profile @ TypedProfile::Read(facts, profiles, _)) => {
                    let serial = match &self.explorer.typed_answer {
                        Some((held, serial)) if Arc::ptr_eq(held, facts) => *serial,
                        held => {
                            let serial = held.as_ref().map_or(1, |(_, serial)| serial + 1);
                            self.explorer.typed_answer = Some((Arc::clone(facts), serial));
                            serial
                        }
                    };
                    let table = ExplorerTable::Typed(serial);
                    if !inputs.draws {
                        return (
                            table,
                            ExplorerFeed::Counted(expanded_column_count(profiles)),
                        );
                    }
                    // The band's own facts for these rows: a column taken from
                    // one of the loaded table's keeps its type and invalid
                    // rate, as the grid's header band draws it.
                    let band = crate::data_grid::PreviewStatistics::of(
                        profile,
                        &self.charts.doc.column_facts(),
                    );
                    let facts = match band {
                        crate::data_grid::PreviewStatistics::Read(facts) => facts,
                        _ => Rc::new(ColumnBandFacts::default()),
                    };
                    // A filter of the loaded table keeps rows the window's
                    // session holds; any other statement's rows are a
                    // preview's. The condition is the one the grid previews,
                    // set with these profiles from the same answer.
                    let condition = self
                        .typed_where_in_grid
                        .is_some()
                        .then(|| self.charts.doc.typed_where_condition())
                        .flatten();
                    let rebin = match condition {
                        Some(condition) => self.held_rebin(Some(condition)),
                        None => RebinFrom::Nowhere(NO_CONNECTION_STATEMENT),
                    };
                    return (
                        table,
                        ExplorerFeed::Columns {
                            profiles: expand_arc_profiles(profiles),
                            facts,
                            notice: None,
                            rebin,
                            filter: Box::new(FilterFeed::refused(STATEMENT_NOT_FILTERED)),
                        },
                    );
                }
                Some(TypedProfile::Failed(why)) => ExplorerFeed::empty(NOT_PROFILED_TITLE, why),
                Some(TypedProfile::Stopped) => ExplorerFeed::empty(
                    NOT_PROFILED_TITLE,
                    crate::data_grid::PREVIEW_STATISTICS_STOPPED,
                ),
                Some(TypedProfile::Reading) | None => {
                    ExplorerFeed::Reading(STATEMENT_READING.to_owned())
                }
            };
            return (unanswered, feed);
        }
        if let Some((step, source)) = inputs.preview {
            let table = ExplorerTable::Preview(step.to_owned());
            let Some((key, source)) = source else {
                return (
                    table,
                    ExplorerFeed::empty(NOT_PROFILED_TITLE, PREVIEW_REQUIRES_DATA_FILE),
                );
            };
            // Only a tab that is drawn asks for the read: the profiles keep one
            // read at a time, and a hidden tab's ask would stop or delay one
            // someone can see.
            if !inputs.draws {
                let count = match self.charts.column_profiles.peek_profiles(key) {
                    Some(PreviewProfilesRead::Read(read)) => {
                        ExplorerFeed::Counted(expanded_column_count(&read.profiles))
                    }
                    _ => ExplorerFeed::Reading(crate::inspector::reading_line(step)),
                };
                return (table, count);
            }
            // A model's table is read from copies of the tables it is made
            // from: until they are current the read waits, and a copy that
            // cannot be made says why rather than reading for ever. A stale
            // copy is written before `key` is made: `preview_request`, which
            // the frame asks before it works out the key, writes the copies
            // its chain reads, so a copy current here was current for the key
            // (`the_columns_tab_starts_one_read_over_a_rewritten_model_copy`).
            if self.charts.column_profiles.peek_profiles(key).is_none() {
                match self.ensure_model_copies_for_table(step) {
                    super::operation_host::ModelCopiesStatus::Ready => {}
                    super::operation_host::ModelCopiesStatus::Waiting => {
                        return (
                            table,
                            ExplorerFeed::Reading(crate::inspector::reading_line(step)),
                        );
                    }
                    super::operation_host::ModelCopiesStatus::Failed(why) => {
                        return (table, ExplorerFeed::empty(NOT_PROFILED_TITLE, why));
                    }
                }
            }
            let read = self.charts.column_profiles.read_profiles(
                key.clone(),
                source,
                &self.charts.doc.preview_hooks().beside_the_grid(),
                true,
                Some(ctx.clone()),
            );
            let feed = match read {
                PreviewProfilesRead::Read(read) => ExplorerFeed::Columns {
                    profiles: expand_arc_profiles(&read.profiles),
                    facts: Rc::new(ColumnBandFacts::default()),
                    notice: Some(UNRUN_NOTICE),
                    rebin: RebinFrom::Nowhere(NO_CONNECTION_PREVIEW),
                    filter: Box::new(FilterFeed::refused(RUN_TO_BRUSH)),
                },
                PreviewProfilesRead::Reading => {
                    ExplorerFeed::Reading(crate::inspector::reading_line(step))
                }
                PreviewProfilesRead::Failed(why) => ExplorerFeed::empty(NOT_PROFILED_TITLE, why),
            };
            return (table, feed);
        }
        if let Some((headline, body)) = &inputs.unheld {
            return (ExplorerTable::Nothing, ExplorerFeed::empty(headline, *body));
        }
        if self.standalone_split_open() {
            return (
                ExplorerTable::Nothing,
                ExplorerFeed::empty(NOT_PROFILED_TITLE, CHART_FILE_BODY),
            );
        }
        if inputs.held.is_empty() {
            return (
                ExplorerTable::Nothing,
                ExplorerFeed::empty(NO_TABLE_TITLE, NO_TABLE_BODY),
            );
        }
        let table = ExplorerTable::Held(self.protocol.doc.model.table().cloned());
        let doc = &self.charts.doc;
        let filtered = doc.rows_condition().is_some();
        let status = self.explorer.filter_status;
        let filter = FilterFeed {
            state: doc.explorer_filter().clone(),
            refusal: doc.explorer_filter_refusal(),
            // A selection that does not narrow the grid's rows, a highlight
            // say, is not one the bar's controls keep or clear, and nor is one
            // that holds no clause.
            chart_selection: doc
                .live_dashboard()
                .is_some_and(crate::pipeline::LiveDashboard::rows_selected_on_a_chart),
            status,
            own: Vec::new(),
            keep_refusal: doc.explorer_keep_refusal(),
        };
        // The rows the profiles shown describe, kept by the condition they
        // were measured under, or the whole table. Each filtered column's
        // card is re-binned under the condition its listed profile was read
        // under, so its picture and its figures describe the same rows: no
        // condition while the whole table's are listed.
        let listed = match (&mut self.explorer.shown, doc.grid_rows_profiles()) {
            (Some(shown), Some(_)) if filtered => Some((
                shown.listed(inputs.held),
                shown.facts(&doc.column_facts(), doc.grid_band_facts(), inputs.held),
                shown.excluding.clone(),
            )),
            _ => None,
        };
        let (listed, own) = listed.map_or((None, Vec::new()), |(rows, facts, own)| {
            (Some((rows, facts)), own)
        });
        self.explorer.own_fed.clone_from(&own);
        let filter = FilterFeed { own, ..filter };
        let feed = match listed {
            Some((profiles, facts)) => ExplorerFeed::Columns {
                profiles,
                facts,
                notice: (status == FilterProfileStatus::Loading).then_some(FILTER_READING),
                rebin: self.held_rebin(self.charts.doc.grid_band_condition()),
                filter: Box::new(filter),
            },
            None => ExplorerFeed::Columns {
                profiles: expand_arc_profiles(inputs.held),
                // The whole table's profiles, so the whole table's facts.
                facts: self.charts.doc.column_facts(),
                notice: if !filtered {
                    None
                } else if status == FilterProfileStatus::LimitFallback {
                    Some(WHOLE_TABLE_NOTICE)
                } else {
                    Some(FILTER_READING)
                },
                rebin: self.held_rebin(None),
                filter: Box::new(filter),
            },
        };
        (table, feed)
    }

    /// **Where the rows the window's session holds are read again** for an
    /// open card: the table its rows mark reads, under `condition` when the
    /// profiles shown describe the rows that keeps. A model table's or a
    /// join's grid is such a session, loaded from the snapshot of its rows (or
    /// the rows a run moved to). A document with no session or data file
    /// behind it has no such rows.
    fn held_rebin(&self, condition: Option<&str>) -> RebinFrom {
        let Some(live) = self.charts.doc.live_dashboard() else {
            return RebinFrom::Nowhere(NO_CONNECTION_HELD);
        };
        let Some(table) = live.rows_source() else {
            return RebinFrom::Nowhere(NO_CONNECTION_HELD);
        };
        let data = match self.moved_rows() {
            Some((rows, _)) => rows.to_path_buf(),
            None => match self.protocol.doc.model.source() {
                Some(source) => source.data.clone(),
                None => return RebinFrom::Nowhere(NO_CONNECTION_HELD),
            },
        };
        RebinFrom::Session(SessionRows {
            serial: live.serial(),
            table: table.to_owned(),
            data,
            condition: condition.map(str::to_owned),
        })
    }

    /// **Start the read an open card asked for on the last frame, and stop
    /// one no card asked for**, on a second connection to the session that
    /// holds the rows. Called at the head of each frame, before anything
    /// draws, so a frame whose Columns tab drew no card stops what was under
    /// way, and a window closing starts nothing.
    pub(super) fn follow_explorer_rebins(&mut self, ctx: &egui::Context) {
        let closing = self.closing || self.close_after_runs;
        let live = self.charts.doc.live_dashboard();
        self.explorer.rebins.end_frame(
            closing,
            |key| {
                let live = live?;
                if live.serial() != key.rows.serial || live.rows_source() != Some(&key.rows.table) {
                    return None;
                }
                let reader = match live.region_reader() {
                    Ok(reader) => reader,
                    Err(why) => {
                        let read: crate::explorer_rebin::RebinRead = Box::new(move || Err(why));
                        return Some((read, None));
                    }
                };
                let interrupt = reader.interrupt_handle();
                let (table, column, struct_path, condition, scale) = (
                    key.rows.table.clone(),
                    key.column.clone(),
                    key.struct_path.clone(),
                    key.rows.condition.clone(),
                    key.scale,
                );
                let read: crate::explorer_rebin::RebinRead = Box::new(move || {
                    reader.rebin_numeric_path(
                        &table,
                        &column,
                        &struct_path,
                        condition.as_deref(),
                        scale,
                    )
                });
                Some((read, Some(interrupt)))
            },
            Some(ctx.clone()),
        );
        self.explorer.rebins.begin_frame();
    }

    /// Act on what the reader asked of the explorer: selecting a column row,
    /// choosing a value or a range to filter by, keeping or clearing the
    /// filter, collapsing or expanding the pinned mini-map card, or expanding
    /// the mini-map into the Chart view.
    pub(super) fn take_explorer_action(&mut self, ctx: &egui::Context, action: ExplorerAction) {
        match action {
            ExplorerAction::SelectColumn(column) => {
                // The reader opened or closed this card: it is theirs now.
                self.explorer.linked.retain(|name| *name != column);
                if self.protocol.doc.model.holds_column(&column) {
                    self.protocol.doc.model.pick_column(&column);
                } else {
                    self.charts.doc.select_column(&column);
                }
            }
            ExplorerAction::ToggleMiniMapCollapsed => {
                self.explorer.mini_map.collapsed = !self.explorer.mini_map.collapsed;
            }
            ExplorerAction::ToggleValue {
                column,
                struct_path,
                value,
            } => {
                self.charts
                    .doc
                    .toggle_explorer_value_with_path(&column, &struct_path, value);
            }
            ExplorerAction::BrushRange {
                column,
                struct_path,
                range,
            } => {
                self.charts
                    .doc
                    .set_explorer_range_with_path(&column, &struct_path, range);
            }
            ExplorerAction::ClearColumnFilter(column) => {
                self.charts.doc.clear_explorer_column(&column);
            }
            ExplorerAction::KeepFilter => self.keep_selection_as_filter(ctx),
            ExplorerAction::ClearFilter => self.charts.doc.clear_selection(),
            ExplorerAction::AcceptReferenceJoin(req) => {
                if let Some(dir) = self.active_reference_protocol_dir() {
                    self.request_reference_join(ctx, dir, *req);
                }
            }
            ExplorerAction::ExpandMiniMap => {
                let dispatch = self.dispatch_context();
                if self.open_the_previewed_chart(ctx) {
                    self.teach_for_verb(ctx, brightfield_keys::activity::SHOW_CHART, dispatch);
                }
            }
        }
    }

    /// Open the chart the mini-map card pictures, whatever others read its
    /// table (`the_mini_map_opens_the_chart_it_pictures_among_several` in
    /// `tests/column_explorer.rs`). Where no saved or generated chart is held,
    /// this is the Chart command. Answers whether a chart was opened.
    fn open_the_previewed_chart(&mut self, ctx: &egui::Context) -> bool {
        use brightfield_keys::activity::SHOW_CHART;
        let model = &self.protocol.doc.model;
        let pictured = match (model.held_chart(), model.table()) {
            (Some(node), Some(table)) if self.charts.draft.is_none() => {
                crate::node_activity::FocusedNode::Chart {
                    node: node.clone(),
                    table: table.clone(),
                }
            }
            _ => return self.perform_activity(ctx, SHOW_CHART),
        };
        if !matches!(
            self.availability_of(SHOW_CHART),
            Some(brightfield_keys::Availability::Available)
        ) {
            return false;
        }
        let opened = self.show_chart_over(ctx, &pictured);
        if opened {
            self.versions_hold = false;
        }
        opened
    }
}

/// Parameters for drawing the pinned auto-chart mini-map card above the Column
/// Explorer when the canvas does not already show the hero chart.
pub(super) struct MiniMapDraw<'a> {
    pub(super) doc: &'a mut ChartDoc,
    pub(super) state: MiniMapCardState,
}

/// What the Columns tab drew.
pub(super) struct ColumnsTabDrawn {
    /// The explorer, where it was drawn.
    pub(super) explorer: Option<ColumnExplorerDrawn>,
    /// The pinned auto-chart mini-map card, where it was drawn.
    pub(super) mini_map: Option<MiniMapCardDrawn>,
    /// Action triggered by either the mini-map card or the explorer rows.
    pub(super) action: Option<ExplorerAction>,
    /// The line drawn over or in place of it.
    pub(super) said: Option<String>,
}

/// Inputs for drawing the `Columns` tab body (optional notice line and the
/// Column Explorer list).
pub(super) struct ColumnsTabInputs<'a> {
    pub(super) feed: &'a ExplorerFeed,
    pub(super) catalogue: Option<&'a SchemaCatalogue>,
    pub(super) state: &'a mut ColumnExplorerState,
    pub(super) rebins: &'a ExplorerRebins,
    pub(super) mode: Mode,
    pub(super) takes_keys: bool,
    pub(super) reference_joins: Option<
        &'a std::collections::BTreeMap<
            String,
            Vec<crate::reference_joins::ReferenceSuggestionItem>,
        >,
    >,
}

/// Draw the standalone top sheet holding the auto-map or main chart preview
/// above the `Columns | Details` sheet in the right rail.
pub(super) fn draw_mini_map_sheet(
    ui: &mut egui::Ui,
    sheet_rect: egui::Rect,
    mini: MiniMapDraw<'_>,
    mode: Mode,
) -> (MiniMapCardDrawn, Option<ExplorerAction>) {
    chrome::sheet(ui.painter(), sheet_rect, mode);
    let MiniMapDraw {
        doc,
        state: card_state,
    } = mini;
    let texture = if !card_state.collapsed {
        if let Some(size) = preview_size_for_card(sheet_rect.width(), sheet_rect.height()) {
            doc.compose_hero_mini_in(size.x, size.y, mode);
            doc.present(ui.ctx().pixels_per_point(), mode);
            doc.canvas_texture()
        } else {
            None
        }
    } else {
        None
    };
    let title = hero_card_title(doc);
    let open_label = hero_open_label(doc);
    let input = MiniMapCardInput {
        title: &title,
        open_label,
        texture,
        mode,
    };
    let (drawn_card, card_act) = draw_mini_map_card(ui, sheet_rect, &input, &card_state);
    let action = card_act.map(|act| match act {
        MiniMapCardAction::ToggleCollapsed => ExplorerAction::ToggleMiniMapCollapsed,
        MiniMapCardAction::Expand => ExplorerAction::ExpandMiniMap,
    });
    (drawn_card, action)
}

/// Draw the Columns tab into `body`: a notice line where the feed owes one,
/// and the explorer; or the reading line or empty state in its place.
pub(super) fn draw_columns_tab(
    ui: &mut egui::Ui,
    body: egui::Rect,
    inputs: ColumnsTabInputs<'_>,
) -> ColumnsTabDrawn {
    let ColumnsTabInputs {
        feed,
        catalogue,
        state,
        rebins,
        mode,
        takes_keys,
        reference_joins,
    } = inputs;
    let sem = semantic(mode.is_dark());
    match feed {
        ExplorerFeed::Columns {
            profiles,
            facts,
            notice,
            rebin,
            filter,
        } => {
            let explorer_filter = ExplorerFilter {
                state: Some(&filter.state),
                refusal: filter.refusal,
                chart_selection: filter.chart_selection,
                status: filter.status,
                keep_refusal: filter.keep_refusal,
            };
            // While the filter bar is drawn it says the rows are being read,
            // so no band is put in and taken out over the rows on each click.
            let banded =
                notice.filter(|notice| !(explorer_filter.active() && *notice == FILTER_READING));
            let area = match banded {
                Some(notice) => {
                    let band_h = control::HEIGHT_MD.min(body.height().max(0.0));
                    let band =
                        egui::Rect::from_min_size(body.min, egui::vec2(body.width(), band_h));
                    draw_notice(ui, band, notice, mode);
                    egui::Rect::from_min_max(egui::pos2(body.left(), band.bottom()), body.max)
                }
                None => body,
            };
            let columns = explorer_columns(profiles, facts, catalogue);
            // A filtered column's card is drawn over the rows the other
            // conditions keep, so its `log` picture is read over them too.
            let own_rebin: Vec<(&str, RebinFrom)> = filter
                .own
                .iter()
                .filter_map(|(column, condition)| match rebin {
                    RebinFrom::Session(rows) => Some((
                        column.as_str(),
                        RebinFrom::Session(SessionRows {
                            condition: condition.clone(),
                            ..rows.clone()
                        }),
                    )),
                    RebinFrom::Nowhere(_) => None,
                })
                .collect();
            let rebin_of = |name: &str, scale| {
                let from = own_rebin
                    .iter()
                    .find(|(column, _)| *column == name)
                    .map_or(rebin, |(_, from)| from);
                profiles
                    .iter()
                    .find(|profile| profile.name == name)
                    .map_or(RebinState::None, |profile| {
                        rebins.state_of(from, profile, scale)
                    })
            };
            let input = ExplorerInput {
                columns: &columns,
                mode,
                rebin_of: &rebin_of,
                filter: explorer_filter,
                takes_keys,
                reference_joins,
            };
            let drawn = draw_column_explorer(ui, area, &input, state);
            let action = drawn.action.clone();
            ColumnsTabDrawn {
                explorer: Some(drawn),
                mini_map: None,
                action,
                said: notice.map(str::to_owned),
            }
        }
        // Only a tab that is not drawn is fed a bare count; were one drawn,
        // it would be the rail's ground alone.
        ExplorerFeed::Counted(_) => ColumnsTabDrawn {
            explorer: None,
            mini_map: None,
            action: None,
            said: None,
        },
        ExplorerFeed::Reading(line) => {
            chrome::sheet_foot(&ui.painter().with_clip_rect(body), body, mode);
            let inner = body.shrink(spacing::SPACE_4);
            if inner.is_positive() {
                let painter = ui.painter().with_clip_rect(inner);
                let ink = chrome::colour(sem.text.secondary);
                let galley = crate::text_ink::fit(
                    &painter,
                    line,
                    egui::FontId::proportional(typography::UI_SIZE),
                    inner.width(),
                    ink,
                );
                painter.galley(inner.min, galley, ink);
            }
            ColumnsTabDrawn {
                explorer: None,
                mini_map: None,
                action: None,
                said: Some(line.clone()),
            }
        }
        ExplorerFeed::Empty {
            headline,
            body: why,
        } => {
            chrome::sheet_foot(&ui.painter().with_clip_rect(body), body, mode);
            let mut inside = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(body.shrink(spacing::SPACE_4))
                    .layout(egui::Layout::top_down(egui::Align::Center)),
            );
            inside.shrink_clip_rect(body);
            let empty = brightfield_workbench::subject::EmptyState::new(
                brightfield_workbench::subject::Icon("table"),
                headline.clone(),
                why.clone(),
            );
            chrome::empty_state(&mut inside, &empty, mode);
            ColumnsTabDrawn {
                explorer: None,
                mini_map: None,
                action: None,
                said: Some(headline.clone()),
            }
        }
    }
}

/// One line over the explorer, on the band ground the grid's own notices
/// stand on, fitted to the rail rather than spilling past it.
fn draw_notice(ui: &egui::Ui, band: egui::Rect, text: &str, mode: Mode) {
    if !band.is_positive() {
        return;
    }
    let sem = semantic(mode.is_dark());
    let painter = ui.painter().with_clip_rect(band);
    painter.rect_filled(band, 0.0, chrome::colour(sem.surfaces.header));
    painter.line_segment(
        [band.left_bottom(), band.right_bottom()],
        egui::Stroke::new(control::HAIRLINE, chrome::colour(sem.borders.subtle)),
    );
    let inner = band.shrink2(egui::vec2(spacing::SPACE_4, 0.0));
    if inner.width() <= 1.0 {
        return;
    }
    let ink = chrome::colour(sem.text.secondary);
    let font = egui::FontId::proportional(typography::LABEL_SIZE);
    let galley = crate::text_ink::fit(&painter, text, font, inner.width(), ink);
    let pos = egui::pos2(inner.left(), inner.center().y - galley.size().y * 0.5);
    painter.galley(pos, galley, ink);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(name: &str, non_null: u64) -> ColumnProfile {
        ColumnProfile {
            name: name.to_owned(),
            type_name: "BIGINT".to_owned(),
            non_null,
            nulls: 0,
            distinct: non_null,
            min: None,
            max: None,
            semantic: brightfield_engine::SemanticType::NotAsked,
            moments: None,
            temporal: None,
            top: None,
            example: None,
            distinct_approximate: false,
            top_values: Vec::new(),
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        }
    }

    fn facts(column: &str, rows: u64, invalid: u64) -> crate::one_step::ColumnFacts {
        crate::one_step::ColumnFacts {
            column: column.to_owned(),
            label: None,
            leaf: "BIGINT".to_owned(),
            storage: "BIGINT".to_owned(),
            tile: None,
            because: String::new(),
            paired: None,
            coordinate: false,
            rows,
            nulls: 0,
            invalid,
            min: None,
            max: None,
            moments: None,
            distinct: rows,
            distinct_approximate: false,
            top_values: Vec::new(),
            temporal: None,
            title: None,
            icon: None,
            representation: crate::representation::Representation::default(),

            struct_path: Vec::new(),
        }
    }

    /// **A filtered column's facts describe the rows its own row shows**: its
    /// share of values not valid is carried to the rows the other conditions
    /// keep, not to the few its own filter keeps, while a column the explorer
    /// does not filter keeps the band's.
    #[test]
    fn a_filtered_columns_facts_follow_the_rows_its_row_shows() {
        let whole: Arc<[ColumnProfile]> = vec![profile("a", 100), profile("b", 100)].into();
        let table = Rc::new(ColumnBandFacts::new(&[
            facts("a", 100, 40),
            facts("b", 100, 20),
        ]));
        // `a` is filtered to ten rows, and nothing else narrows the table.
        let answer = FilterAnswer {
            rows: vec![profile("a", 10), profile("b", 10)].into(),
            own: Arc::new(std::collections::BTreeMap::new()),
        };
        let band = Rc::new(table.narrowed(&answer.rows));
        assert_eq!(band.get("a").expect("a").invalid, 4);

        let mut shown = ShownRows::new(&answer, vec![("a".to_owned(), None)]);
        let listed = shown.facts(&table, Rc::clone(&band), &whole);
        let a = listed.get("a").expect("a");
        assert_eq!(
            (a.rows, a.invalid),
            (100, 40),
            "the whole table's, as its row is"
        );
        let b = listed.get("b").expect("b");
        assert_eq!(
            (b.rows, b.invalid),
            (10, 2),
            "the kept rows', as the band's"
        );
        assert!(Rc::ptr_eq(
            &listed,
            &shown.facts(&table, Rc::clone(&band), &whole)
        ));

        // With no column filtered the list is the band's own.
        let mut plain = ShownRows::new(&answer, Vec::new());
        assert!(Rc::ptr_eq(
            &plain.facts(&table, Rc::clone(&band), &whole),
            &band
        ));
    }

    fn grid(node: &str) -> TabSeen {
        TabSeen {
            canvas: CanvasHolds::View {
                node: node.to_owned(),
                view: NodeView::Grid,
            },
            grid: true,
            selected: None,
        }
    }

    fn graph(selected: Option<&str>) -> TabSeen {
        TabSeen {
            canvas: CanvasHolds::Graph,
            grid: false,
            selected: selected.map(str::to_owned),
        }
    }

    #[test]
    fn a_canvas_move_chooses_columns_over_a_grid_and_inspector_otherwise() {
        let mut rail = ExplorerRail::default();
        rail.follow(grid("a"), false);
        assert_eq!(rail.tab, RightRailTab::Columns);
        rail.follow(graph(None), false);
        assert_eq!(rail.tab, RightRailTab::Inspector);
        rail.follow(grid("b"), false);
        assert_eq!(rail.tab, RightRailTab::Columns);
    }

    #[test]
    fn a_picked_tab_stands_until_the_canvas_moves() {
        let mut rail = ExplorerRail::default();
        rail.follow(grid("a"), false);
        rail.tab = RightRailTab::Inspector;
        rail.follow(grid("a"), false);
        assert_eq!(rail.tab, RightRailTab::Inspector);
        rail.follow(grid("b"), false);
        assert_eq!(rail.tab, RightRailTab::Columns);
    }

    #[test]
    fn a_new_pick_on_the_same_canvas_shows_its_details() {
        let mut rail = ExplorerRail::default();
        rail.follow(graph(Some("a")), false);
        rail.tab = RightRailTab::Columns;
        rail.follow(graph(Some("a")), false);
        assert_eq!(rail.tab, RightRailTab::Columns);
        rail.follow(graph(Some("b")), false);
        assert_eq!(rail.tab, RightRailTab::Inspector);
    }

    #[test]
    fn a_pick_of_the_node_on_the_canvas_keeps_columns() {
        let mut rail = ExplorerRail::default();
        rail.follow(grid("a"), false);
        let mut landed = grid("a");
        landed.selected = Some("a".to_owned());
        rail.follow(landed, false);
        assert_eq!(rail.tab, RightRailTab::Columns);
        let mut other = grid("a");
        other.selected = Some("b".to_owned());
        rail.follow(other, false);
        assert_eq!(rail.tab, RightRailTab::Inspector);
    }

    #[test]
    fn an_ask_holds_the_tab_until_it_ends() {
        let mut rail = ExplorerRail::default();
        rail.follow(grid("a"), false);
        rail.tab = RightRailTab::Inspector;
        rail.follow(grid("b"), true);
        assert_eq!(rail.tab, RightRailTab::Inspector);
        rail.follow(grid("b"), false);
        assert_eq!(rail.tab, RightRailTab::Columns);
    }

    #[test]
    fn a_reload_keeps_the_tab_and_a_new_document_chooses_it_afresh() {
        let mut rail = ExplorerRail::default();
        rail.follow(grid("a"), false);
        rail.tab = RightRailTab::Inspector;
        rail.state.open.insert("x".to_owned());
        rail.document_changed(true);
        assert!(rail.state.open.is_empty());
        rail.follow(grid("a"), false);
        assert_eq!(rail.tab, RightRailTab::Inspector);
        rail.document_changed(false);
        rail.follow(grid("a"), false);
        assert_eq!(rail.tab, RightRailTab::Columns);
    }

    #[test]
    fn a_new_document_lets_the_last_statement_answer_go() {
        let mut rail = ExplorerRail {
            typed_answer: Some((Arc::from(Vec::new()), 3)),
            ..ExplorerRail::default()
        };
        rail.document_changed(true);
        assert!(rail.typed_answer.is_none());
    }
}
