//! **The row at the grid's foot**: a band under the table that holds a `where`
//! field and an `order by` field, each after its word, and the count of rows
//! and columns at its trailing end.
//!
//! The field reads as the text that will be recorded, with no prompt glyph, so
//! it is an `egui::TextEdit` of brightfield's own rather than the design
//! system's query line, which draws one.
//!
//! **Asking** is the state in which one field holds text being edited. A key on
//! the grid's cursor opens `where` filled in from the cursor's cell
//! ([`ChartDoc::ask_where_at_cursor`]), and [`ChartDoc::foot_offer`] opens
//! either field with any text, so a condition can come from somewhere other
//! than the key. While asking, the grid reads through the last text that
//! parsed: each edit is tried against the step, and one DuckDB refuses leaves
//! the rows as they were and puts DuckDB's words on the status band. That read
//! is a preview, held here and apart from the document's applied view, so Esc
//! goes back to the applied view and only Enter raises the unsaved mark.
//!
//! **The key is `w` for `where` and `o` for `order by`**
//! ([`ChartDoc::ask_order_at_cursor`], which opens the field with the cursor's
//! column pre-selected so typing a new clause replaces it immediately while a
//! leading space such as ` desc` extends it). Both are provisional until the key
//! registry's scores settle them. The literal a `where` is filled in with is
//! read from the stored value and not from the text the cell shows: strings
//! are quoted, dates and timestamps typed, a double holding a whole number
//! below 2^53 is written as its digits and any other float in a form that
//! reads back exactly, and a NULL cell offers `is null`, because `= NULL`
//! keeps nothing.
//!
//! **Enter applies** the text as the document's grid view
//! ([`ChartDoc::apply_grid_view`]), and writes no file. Cmd+Enter does the
//! same, as it keeps a statement typed on the statement form. The field carries a dot
//! while its text is in no file, and the window's unsaved mark and its close
//! question cover the view as they cover a chart edit. Save records the view
//! through arc as a generated step (see [`crate::operation`]). An emptied field
//! and Enter show the whole table again.
//!
//! **A view refines the node in front; it is not a new node.** The grid reads
//! the same step with the condition and the order passed to the read, so a
//! chart over that step keeps its rows, and after Save the charts still draw
//! from the load.
//!
//! **Save records the condition alone, not a chart's selection.** While a
//! selection the grid's rows are filtered by holds a clause, they are narrowed
//! by it as well as by the condition, so the band's count says it is under the
//! current selection ([`count_text`]). A selection that only highlights does
//! not narrow them, and the count says nothing of it. The step Save records
//! keeps the rows the condition keeps, whatever was selected when it was saved.
//!
//! **Typed SQL lands here too.** A statement on the chart palette's statement
//! form that arc reads as a filter of the loaded table is offered to `where`
//! when the field can take it (`ChartDoc::where_takes`): the grid is on the
//! loaded table and no recorded condition is held. While the form shows it,
//! the grid previews the condition (`ChartDoc::preview_typed_where`) with
//! the first page and the count the statement's reads found on a worker, so
//! the frame does not wait on DuckDB for it
//! (`typed_where_preview_does_not_block_the_ui_thread` in
//! `tests/typed_sql_where.rs`), and Cmd+Enter applies it as Enter
//! applies the field's text (`ChartDoc::apply_typed_where`), keeping a
//! pending order. Every other statement is kept as a SQL step.
//!
//! **The row works on the loaded table's grid and on any ran step's table.**
//! On a step that has not run (showing its first-page preview), the band shows
//! the step's own argument read-only: asking to filter or sort a recorded
//! unrun step starts a run of the Protocol and opens the field on the run's
//! real table once it lands, never on a preview. Without a runner, or on an
//! unrecorded step, the key puts the reason on the status band.
//!
//! [`ChartDoc::ask_where_at_cursor`]: crate::app::ChartDoc::ask_where_at_cursor
//! [`ChartDoc::ask_order_at_cursor`]: crate::app::ChartDoc::ask_order_at_cursor
//! [`ChartDoc::apply_grid_view`]: crate::app::ChartDoc::apply_grid_view
//! [`ChartDoc::foot_offer`]: crate::app::ChartDoc::foot_offer

use brightfield_engine::{lex_sql, CellLiteral, RowsAudience, RowsView, Session};
use brightfield_workbench::chrome;
use meridian_design::{control, semantic, spacing};

use crate::app::ChartDoc;
use crate::column_mark::{ColumnMark, ColumnMarkDrawn, ColumnMarkIndex, MarkPaint, MarkShape};
use crate::data_grid::{cell_font, grid_state_id, GridPage};
use crate::design::Mode;
use crate::pipeline::LiveDashboard;
use crate::step_editor::sql_layout_job_with_marks;
use crate::text_ink;

/// The band's height, in logical points, taken off the foot of the grid tile.
///
/// 26 is the height of the band in the frame it was designed in, not a step of
/// the design system's spacing or control scale: no rung of that ladder is 26,
/// so moving it onto the nearest token would change the band rather than tidy
/// it.
pub const FOOT_BAND_HEIGHT: f32 = 26.0;

/// The radius of the dot a field carries while its applied text is in no file,
/// and the spine's mark for a step made from typed SQL that is in no file yet.
pub(crate) const UNRECORDED_DOT_RADIUS: f32 = 3.0;

/// **The dot for a thing that is in no file yet**, centred on `centre`: a
/// field of this band whose applied text is unrecorded, and a typed step's row
/// and its table's in the spine. One function draws both, so the mark is one
/// mark wherever it appears.
pub(crate) fn paint_unrecorded_dot(painter: &egui::Painter, centre: egui::Pos2, dark: bool) {
    let ink = chrome::colour(semantic(dark).text.primary);
    painter.circle_filled(centre, UNRECORDED_DOT_RADIUS, ink);
}

/// The share of the band's room, after the count, the `where` field takes.
const WHERE_SHARE: f32 = 0.6;

/// The least room a field keeps after its word, in points: a few characters of
/// a condition, so a narrow band still shows that the field takes typing.
const FIELD_FLOOR: f32 = 40.0;

/// The least room the `order by` input claims after its word while actively
/// being edited, so typing a clause in a narrow split-view grid does not
/// collapse beside an empty `where` slot.
const EDITING_ORDER_FLOOR: f32 = 160.0;

/// The compact clickable room kept after an empty `where` word while `order by`
/// is actively being edited.
const COMPACT_WHERE_FLOOR: f32 = 16.0;

/// What the window says while the grid's filter is already kept as `step` and a sort waits beside
/// it, so the filter takes no change until the sort is saved or cleared.
#[must_use]
pub fn where_held_said(step: &str) -> String {
    format!("This filter is already saved as {step}. Save or clear the sort before changing it.")
}

/// One of the band's two fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FootField {
    /// The condition the rows must meet.
    Where,
    /// The order the rows are sorted by.
    OrderBy,
}

impl FootField {
    /// The word the field starts with.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Where => "Filter",
            Self::OrderBy => "Sort",
        }
    }

    /// What a sentence calls what the field holds: a filter or a sort.
    #[must_use]
    pub const fn noun(self) -> &'static str {
        match self {
            Self::Where => "filter",
            Self::OrderBy => "sort",
        }
    }

    /// The field's part of `view`.
    fn of(self, view: &RowsView) -> Option<&str> {
        match self {
            Self::Where => view.condition.as_deref(),
            Self::OrderBy => view.order.as_deref(),
        }
    }

    /// `view` with this field's part set to `text`; empty text clears it.
    fn with(self, view: &RowsView, text: &str) -> RowsView {
        let part = (!text.trim().is_empty()).then(|| text.to_owned());
        let mut view = view.clone();
        match self {
            Self::Where => view.condition = part,
            Self::OrderBy => view.order = part,
        }
        view
    }

    /// The `TextEdit`'s id, under the grid's own so it goes where the grid
    /// goes.
    #[must_use]
    pub fn id(self) -> egui::Id {
        grid_state_id().with(("grid-foot", self.word()))
    }
}

/// A comparison a condition filled in from a cell can make.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sign {
    Is,
    IsNot,
    Over,
    Under,
    AtLeast,
    AtMost,
}

impl Sign {
    const ALL: [Self; 6] = [
        Self::Is,
        Self::IsNot,
        Self::Over,
        Self::Under,
        Self::AtLeast,
        Self::AtMost,
    ];

    const fn sql(self) -> &'static str {
        match self {
            Self::Is => "=",
            Self::IsNot => "!=",
            Self::Over => ">",
            Self::Under => "<",
            Self::AtLeast => ">=",
            Self::AtMost => "<=",
        }
    }

    /// The comparison in the status band's words.
    const fn words(self) -> &'static str {
        match self {
            Self::Is => "is",
            Self::IsNot => "is not",
            Self::Over => "over",
            Self::Under => "under",
            Self::AtLeast => "at least",
            Self::AtMost => "at most",
        }
    }

    /// The comparison a typed key asks for: `=`, `!`, `>` or `<`. An `=`
    /// typed directly after a comparison key extends it, so `>` `=` asks `>=`,
    /// `<` `=` asks `<=` and `!` `=` stays `!=`.
    fn typed(text: &str, after: Option<Self>) -> Option<Self> {
        match (text, after) {
            ("=", Some(Self::Over)) => Some(Self::AtLeast),
            ("=", Some(Self::Under)) => Some(Self::AtMost),
            ("=", Some(Self::IsNot)) => Some(Self::IsNot),
            ("=", _) => Some(Self::Is),
            ("!", _) => Some(Self::IsNot),
            (">", _) => Some(Self::Over),
            ("<", _) => Some(Self::Under),
            _ => None,
        }
    }
}

/// The cell a key filled the field in from: its column as SQL spells it and as
/// the table names it.
#[derive(Clone, Debug)]
struct FromCell {
    column: String,
    name: String,
}

impl FromCell {
    /// `text` read as this column compared to a value, or `None` when the
    /// analyst has written something else.
    fn read<'t>(&self, text: &'t str) -> Option<(Sign, &'t str)> {
        let rest = text.strip_prefix(self.column.as_str())?.strip_prefix(' ')?;
        // A sign must be followed by a space, so `>` does not read `>= 28`
        // and the order the signs are tried in does not matter.
        Sign::ALL.into_iter().find_map(|sign| {
            let value = rest.strip_prefix(sign.sql())?.strip_prefix(' ')?;
            (!value.is_empty()).then_some((sign, value))
        })
    }

    /// The characters of `text` that are the value, when `text` reads as this
    /// column compared to one.
    fn value_range(&self, text: &str) -> Option<(usize, usize)> {
        let (_, value) = self.read(text)?;
        let total = text.chars().count();
        Some((total - value.chars().count(), total))
    }
}

/// Initial selection or caret placement applied when a foot field takes focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InitialSelection {
    /// Leave the editor's cursor alone.
    None,
    /// Select only the value part of a `where` condition filled in from a cell.
    Value,
    /// Select the whole text (or place the caret at 0 when empty), replacing
    /// any stale cursor remembered in egui state.
    All,
    /// Place a collapsed caret at a specific character index (direct pointer
    /// click inside an applied resting chip clause).
    Caret(usize),
}

/// The field being edited.
#[derive(Clone, Debug)]
struct Asking {
    field: FootField,
    text: String,
    from_cell: Option<FromCell>,
    /// The name of the cursor's column, when a key on the cursor opened the
    /// field: what the operation panel names as the column in hand.
    column: Option<String>,
    /// Whether the next draw gives the field the keyboard.
    focus: bool,
    /// Initial selection or caret placement to apply when the field focuses.
    initial_selection: InitialSelection,
    /// Whether the field held the keyboard at the end of the last draw.
    had_focus: bool,
    /// The comparison key typed last, while no other key has been since: what
    /// an `=` extends.
    last_sign: Option<Sign>,
    /// Whether Enter was pressed this frame, for the draw to apply once the
    /// field has taken the frame's own typing.
    enter: bool,
    /// The text last tried against the step.
    tried: Option<String>,
    /// The view the grid reads while asking: the last one that parsed, or
    /// `None` before any has.
    preview: Option<RowsView>,
    /// DuckDB's words for the last text tried, when it refused it.
    refusal: Option<String>,
}

/// What the band drew this frame, for the frame around it and for tests.
#[derive(Clone, Debug, PartialEq)]
pub struct FootDrawn {
    /// The band, in window space.
    pub rect: egui::Rect,
    /// The clickable slot for `where` (its word and input area), clipped to
    /// `rect`, or [`egui::Rect::NOTHING`] if clipped away.
    pub where_rect: egui::Rect,
    /// The clickable slot for `order by` (its word and input area), clipped to
    /// `rect`, or [`egui::Rect::NOTHING`] if clipped away.
    pub order_rect: egui::Rect,
    /// The `where` word rect, clipped to `rect`.
    pub where_word_rect: egui::Rect,
    /// The `order by` word rect, clipped to `rect`.
    pub order_word_rect: egui::Rect,
    /// Whether the `where` field is interactive on this band.
    pub where_interactive: bool,
    /// Whether the `order by` field is interactive on this band.
    pub order_interactive: bool,
    /// The text the `where` field drew.
    pub where_text: String,
    /// The text the `order by` field drew.
    pub order_text: String,
    /// The count at the band's trailing end: `240 rows · 9 columns`.
    pub count: String,
    /// Whether the `where` field drew its not-recorded dot.
    pub where_dot: bool,
    /// Whether the `order by` field drew its not-recorded dot.
    pub order_dot: bool,
    /// Where the `Clear selection` control drew, beside the count while a
    /// chart's selection narrows the grid's rows, or [`egui::Rect::NOTHING`]
    /// when it did not draw.
    pub clear_rect: egui::Rect,
    /// Where the count of marked rows drew, or [`egui::Rect::NOTHING`] when it
    /// did not draw.
    pub marks_rect: egui::Rect,
    /// What the count of marked rows reads.
    pub marks_text: String,
    /// Shared column mark chips painted for known columns in the resting
    /// `where` clause.
    pub where_marks: Vec<ColumnMarkDrawn>,
    /// Shared column mark chips painted for known columns in the resting
    /// `order by` clause.
    pub order_marks: Vec<ColumnMarkDrawn>,
}

/// Read-only inputs for one frame of [`foot_band`].
pub struct FootBandInput<'a> {
    /// `(rows, columns)` shown by the grid above the band.
    pub counts: (u64, usize),
    /// Fixed `[where, order by]` strings for a read-only step preview, or
    /// `None` for an interactive band.
    pub fixed: Option<&'a [String; 2]>,
    /// Light or dark theme mode.
    pub mode: Mode,
    /// Table column marks used to render known column references as shared
    /// chips at rest and kind-coloured tokens while editing.
    pub column_marks: &'a ColumnMarkIndex,
}

/// **A typed filter the grid previews**: the view it would apply, and the
/// first page and count of the rows it keeps, as a read off the frame found
/// them.
#[derive(Clone, Debug)]
pub(crate) struct TypedWhere {
    /// The applied view with the typed condition in place of its own.
    pub(crate) view: RowsView,
    /// The first page of the rows the condition keeps.
    pub(crate) page: GridPage,
    /// How many rows the condition keeps, unless the count failed.
    pub(crate) rows: Option<u64>,
    /// The column band of the rows the condition keeps.
    pub(crate) statistics: crate::data_grid::PreviewStatistics,
    /// Whether the rows are an earlier text's, kept on screen while the
    /// statement as it stands is refused.
    pub(crate) faded: bool,
}

/// The band's state: the field being edited, if one is, the typed filter the
/// grid previews, if one is, and what the band drew. Held on the document
/// beside the view it previews.
#[derive(Clone, Debug, Default)]
pub struct FootState {
    asking: Option<Asking>,
    pub(crate) typed: Option<TypedWhere>,
    /// The names of the columns the grid drew, by index — what a key on the
    /// cursor's cell reads its column from.
    pub(crate) columns: Vec<String>,
    pub(crate) drawn: Option<FootDrawn>,
    /// A click landed on one of the read-only foot fields while showing a
    /// step's preview, asking the window to run the Protocol and open that
    /// field on the run's real table.
    pub(crate) preview_foot_click: Option<FootField>,
    /// Cached [`ColumnMarkIndex`] built from the last
    /// [`crate::column_header::ColumnBandFacts`] allocation so idle grid frames
    /// reuse it without reallocating.
    cached_marks: Option<(
        std::rc::Rc<crate::column_header::ColumnBandFacts>,
        std::rc::Rc<ColumnMarkIndex>,
    )>,
}

impl FootState {
    /// Reuse the cached [`ColumnMarkIndex`] while `facts` points to the same
    /// [`crate::column_header::ColumnBandFacts`] allocation, rebuilding when
    /// facts change.
    pub(crate) fn column_marks_for(
        &mut self,
        facts: &std::rc::Rc<crate::column_header::ColumnBandFacts>,
    ) -> std::rc::Rc<ColumnMarkIndex> {
        if let Some((cached_facts, cached_index)) = &self.cached_marks {
            if std::rc::Rc::ptr_eq(cached_facts, facts) {
                return std::rc::Rc::clone(cached_index);
            }
        }
        let built = std::rc::Rc::new(ColumnMarkIndex::from_band_facts(facts.as_ref()));
        self.cached_marks = Some((std::rc::Rc::clone(facts), std::rc::Rc::clone(&built)));
        built
    }
    /// The field being edited and its text.
    #[must_use]
    pub fn asking(&self) -> Option<(FootField, &str)> {
        self.asking.as_ref().map(|a| (a.field, a.text.as_str()))
    }

    /// What the band drew on its most recent frame.
    #[must_use]
    pub const fn drawn(&self) -> Option<&FootDrawn> {
        self.drawn.as_ref()
    }

    /// Start editing `field` with `text` in it.
    pub(crate) fn ask(&mut self, field: FootField, text: String) {
        self.begin(field, text, None);
    }

    fn begin(&mut self, field: FootField, text: String, from_cell: Option<FromCell>) {
        let initial_selection = if from_cell
            .as_ref()
            .is_some_and(|cell| cell.value_range(&text).is_some())
        {
            InitialSelection::Value
        } else {
            InitialSelection::All
        };
        let column = from_cell.as_ref().map(|cell| cell.name.clone());
        // The field's own preview takes over from a typed filter's.
        self.typed = None;
        self.asking = Some(Asking {
            field,
            text,
            from_cell,
            column,
            focus: true,
            initial_selection,
            had_focus: false,
            last_sign: None,
            enter: false,
            tried: None,
            preview: None,
            refusal: None,
        });
    }

    /// The name of the cursor's column, when a key on the cursor opened the
    /// field being edited.
    #[must_use]
    pub fn asked_column(&self) -> Option<&str> {
        self.asking.as_ref()?.column.as_deref()
    }

    /// Stop editing, leaving the applied view as it was.
    pub(crate) fn cancel(&mut self) -> Option<FootField> {
        self.asking.take().map(|a| a.field)
    }

    /// Forget that the field being edited held the keyboard: the band was not
    /// drawn, so Enter and Esc are the window's until it is again.
    pub(crate) fn release_keys(&mut self) {
        if let Some(asking) = self.asking.as_mut() {
            asking.had_focus = false;
        }
    }

    /// Whether the field being edited held the keyboard at the end of the last
    /// draw — whether Enter and Esc are the field's rather than the window's.
    /// A field opened and not yet drawn, or drawn nowhere, does not hold them.
    #[must_use]
    pub fn holds_keys(&self) -> bool {
        self.asking.as_ref().is_some_and(|a| a.had_focus)
    }

    /// The view Enter applies: `applied` with the edited field's text, when
    /// that text has been tried and DuckDB took it. `None` while it has not,
    /// or refused it, so Enter leaves the field asking.
    pub(crate) fn entered(&self, applied: &RowsView) -> Option<(FootField, RowsView)> {
        let asking = self.asking.as_ref()?;
        if asking.refusal.is_some() || asking.tried.as_deref() != Some(asking.text.as_str()) {
            return None;
        }
        Some((asking.field, asking.field.with(applied, &asking.text)))
    }

    /// The view the grid reads: the preview while a field is edited and some
    /// text of it has parsed, then a typed filter's while the grid previews
    /// one, and otherwise `applied`.
    #[must_use]
    pub fn read_view<'a>(&'a self, applied: &'a RowsView) -> &'a RowsView {
        self.asking
            .as_ref()
            .and_then(|a| a.preview.as_ref())
            .or(self.typed.as_ref().map(|t| &t.view))
            .unwrap_or(applied)
    }

    /// Whether DuckDB refused the last text of the field being edited.
    #[must_use]
    pub fn refused(&self) -> bool {
        self.asking.as_ref().is_some_and(|a| a.refusal.is_some())
    }

    /// What the status band says about the field being edited: DuckDB's words
    /// for a condition it refused, or the comparison a condition filled in from
    /// a cell makes, in words — `house_age over 28`, `house_age is null`.
    #[must_use]
    pub fn said(&self) -> Option<String> {
        let asking = self.asking.as_ref()?;
        if let Some(refusal) = &asking.refusal {
            return Some(refusal.clone());
        }
        let cell = asking.from_cell.as_ref()?;
        if asking.text == format!("{} is null", cell.column) {
            return Some(format!("{} is null", cell.name));
        }
        let (sign, value) = cell.read(&asking.text)?;
        Some(format!("{} {} {value}", cell.name, sign.words()))
    }
}

/// `name` as SQL writes the column: bare when it is a plain lower-case
/// identifier DuckDB does not know as a word, so `house_age` reads as itself,
/// and quoted otherwise, so a column named `order` or `median income` still
/// parses (`a_null_cell_asks_is_null` in `tests/grid_foot.rs`).
pub(crate) fn column_sql(session: &Session, name: &str) -> String {
    let plain = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    // A keyword list DuckDB could not give is read as a keyword: quoting a name
    // that did not need it costs nothing but looks.
    if plain && !session.is_keyword(name).unwrap_or(true) {
        name.to_owned()
    } else {
        crate::sql_ident::quote(name)
    }
}

impl ChartDoc {
    /// The band's state, read-only.
    #[must_use]
    pub const fn grid_foot(&self) -> &FootState {
        &self.grid_foot
    }

    /// The field being edited and its text, or `None` when neither is.
    #[must_use]
    pub fn foot_asking(&self) -> Option<(FootField, &str)> {
        self.grid_foot.asking()
    }

    /// What the band drew on the last frame the grid drew it.
    #[must_use]
    pub const fn foot_drawn(&self) -> Option<&FootDrawn> {
        self.grid_foot.drawn.as_ref()
    }

    /// The line the status band draws for the band: for the field being
    /// edited, [`FootState::said`]; over a generated step's preview, once a key
    /// asked the band, why it cannot ([`crate::data_grid::GridPreview::offer`]);
    /// otherwise, while a recorded condition is held
    /// ([`ChartDoc::grid_condition_held`]), that it is recorded and how to
    /// change it.
    #[must_use]
    pub fn foot_said(&self) -> Option<String> {
        if self.grid_preview().is_some() {
            return self.preview_said();
        }
        self.grid_foot
            .said()
            .or_else(|| self.grid_condition_held().map(where_held_said))
    }

    /// The view the grid reads this frame; see [`FootState::read_view`].
    #[must_use]
    pub fn grid_read_view(&self) -> &RowsView {
        self.grid_foot.read_view(self.grid_view())
    }

    /// [`Self::grid_read_view`] with any diagnostic join slice, which is kept
    /// outside the band and is not recorded.
    #[must_use]
    pub(crate) fn grid_unmarked_view(&self) -> RowsView {
        narrowed_by(
            self.grid_read_view().clone(),
            self.ephemeral_grid_condition.as_deref(),
        )
    }

    /// **The view the grid's rows are read through**:
    /// [`Self::grid_unmarked_view`], narrowed to the marked rows while they are
    /// shown alone.
    #[must_use]
    pub(crate) fn grid_shown_view(&self) -> RowsView {
        narrowed_by(self.grid_unmarked_view(), self.row_marks().condition())
    }

    /// The page a typed filter's preview holds and how many rows the filter
    /// keeps, while one is previewed.
    pub(crate) fn typed_where_page(&self) -> Option<(&crate::data_grid::GridPage, u64)> {
        let typed = self.grid_foot.typed.as_ref()?;
        let held = typed.page.rows.len() as u64;
        Some((&typed.page, typed.rows.unwrap_or(held)))
    }

    /// **Open `field` with `text` in it**, whatever the text came from: the
    /// entry point a key, a click on the field and typed SQL share. The grid
    /// follows the text once it parses; nothing is applied until Enter.
    ///
    /// `where` does not open while a recorded condition is held: the grid
    /// shows what the folder makes plus the pending order, and an edited
    /// condition would show rows no step makes. Nor does either field open over
    /// a generated step's preview, whose band is read-only.
    pub fn foot_offer(&mut self, field: FootField, text: String) {
        if self.preview_refuses_ask() {
            return;
        }
        if field == FootField::Where && self.grid_condition_held().is_some() {
            return;
        }
        self.grid_foot.ask(field, text);
    }

    /// **Open `where` filled in from the cursor's cell**: the cell's column
    /// equal to the cell's value, with the value selected, or `is null` for a
    /// NULL cell, which no `=` matches. The literal is read from the stored
    /// value through the view the grid shows, never from the text drawn.
    ///
    /// Whether it opened: with no cursor, no live session, or a cell the step
    /// no longer has, nothing opens. Nor does it open while a recorded
    /// condition is held, or over a generated step's preview, for the reasons
    /// [`Self::foot_offer`] gives; over a preview the status band then says
    /// why.
    pub fn ask_where_at_cursor(&mut self) -> bool {
        if self.preview_refuses_ask() || self.grid_condition_held().is_some() {
            return false;
        }
        let Some((cell, literal)) = self.cursor_cell() else {
            return false;
        };
        let text = match literal {
            CellLiteral::Null => format!("{} is null", cell.column),
            CellLiteral::Value(value) => format!("{} = {value}", cell.column),
        };
        self.grid_foot.begin(FootField::Where, text, Some(cell));
        true
    }

    /// Whether the grid's cursor is on a cell: over a live table, a column the
    /// foot row knows; over a step's preview, a column of the preview's page.
    /// Feeds [`brightfield_keys::Selected::GridCell`]; filter and sort now
    /// require only the table's rows drawn and pre-fill from the cursor cell
    /// when this predicate holds.
    #[must_use]
    pub fn grid_cursor_on_cell(&self) -> bool {
        let Some(at) = self.grid_cursor else {
            return false;
        };
        if let Some(preview) = self.grid_preview().filter(|p| !p.is_typed()) {
            return preview
                .page()
                .is_some_and(|page| page.columns.get(at.col).is_some());
        }
        self.live_dashboard().is_some() && self.grid_foot.columns.get(at.col).is_some()
    }

    /// **Open `order by` with the cursor's column in it.** Whether it opened,
    /// on the terms [`Self::ask_where_at_cursor`] gives.
    pub fn ask_order_at_cursor(&mut self) -> bool {
        if self.preview_refuses_ask() {
            return false;
        }
        let Some((cell, _)) = self.cursor_cell() else {
            return false;
        };
        self.grid_foot.ask(FootField::OrderBy, cell.column);
        if let Some(asking) = self.grid_foot.asking.as_mut() {
            asking.column = Some(cell.name);
        }
        true
    }

    /// **Open `field` for editing**, pre-filling from the cursor's cell when
    /// one is selected and readable, or opening the field with its currently
    /// applied text (or `column` spelled as SQL for `order by`) when no cell
    /// is selected or the table has no rows.
    ///
    /// Returns whether the field opened: false over a step's preview, or for
    /// `where` while a recorded condition is held read-only.
    pub fn ask_foot_field(&mut self, field: FootField, column: Option<&str>) -> bool {
        if self.preview_refuses_ask() {
            return false;
        }
        if field == FootField::Where && self.grid_condition_held().is_some() {
            return false;
        }
        let from_cursor = match field {
            FootField::Where => self.ask_where_at_cursor(),
            FootField::OrderBy => self.ask_order_at_cursor(),
        };
        if from_cursor {
            return true;
        }
        let initial = match (field, column) {
            (FootField::OrderBy, Some(col_name)) => self.live_coordinator().map_or_else(
                || col_name.to_owned(),
                |c| column_sql(c.session(), col_name),
            ),
            _ => field.of(self.grid_view()).unwrap_or_default().to_owned(),
        };
        self.foot_offer(field, initial);
        if let Some(col_name) = column {
            if let Some(asking) = self.grid_foot.asking.as_mut() {
                asking.column = Some(col_name.to_owned());
            }
        }
        self.grid_foot.asking.is_some()
    }

    /// **Move the grid's cursor to the column `name`, in the row it is on**, so
    /// a foot-row ask started on that column reads its cell. Whether the
    /// cursor is now on it: false with no cursor, or for a column the foot row
    /// does not know.
    pub fn put_grid_cursor_on_column(&mut self, name: &str) -> bool {
        let Some(col) = self.grid_foot.columns.iter().position(|c| c == name) else {
            return false;
        };
        match self.grid_cursor.as_mut() {
            Some(at) => {
                at.col = col;
                true
            }
            None => false,
        }
    }

    /// The cursor's column and the literal its cell equals, read through the
    /// view the grid shows.
    fn cursor_cell(&mut self) -> Option<(FromCell, CellLiteral)> {
        let at = self.grid_cursor?;
        let name = self.grid_foot.columns.get(at.col)?.clone();
        let mark = self.live_dashboard().map_or(0, LiveDashboard::rows_mark);
        let view = self.grid_shown_view();
        let session = self.live_coordinator()?.session();
        let literal = session
            .cell_literal(mark, RowsAudience::Reader, &view, at.row, &name)
            .ok()?;
        let column = column_sql(session, &name);
        Some((FromCell { column, name }, literal))
    }

    /// **Esc**: stop editing and put the field back as it was. Says which field
    /// stopped, so the window can take the keyboard from it.
    pub fn foot_cancel(&mut self) -> Option<FootField> {
        self.grid_foot.cancel()
    }

    /// **Enter**: ask the band's next draw to apply the edited field's text.
    /// The draw applies it once the field has taken the frame's own typing, so
    /// a last key or a paste in the same frame as Enter is part of what is
    /// applied ([`foot_band`]). Whether a field is being edited.
    pub fn foot_press_enter(&mut self) -> bool {
        let Some(asking) = self.grid_foot.asking.as_mut() else {
            return false;
        };
        asking.enter = true;
        true
    }

    /// **Whether a typed filter of `on` can land in `where`**: the grid shows
    /// no step's preview, so it is on the loaded table, `on` is
    /// `root_table` in any case, and no recorded condition is held, which the
    /// field would not open over ([`Self::foot_offer`]).
    pub(crate) fn where_takes(&self, on: &str, root_table: &str) -> bool {
        self.grid_preview()
            .is_none_or(crate::data_grid::GridPreview::is_typed)
            && on.eq_ignore_ascii_case(root_table)
            && self.grid_condition_held().is_none()
    }

    /// **Preview the typed `condition` in the grid**: the applied view with
    /// `condition` as its `where`, drawn from `page` and counted as `rows`,
    /// both read off the frame; with no count, the band says it shows the
    /// first page. A field being edited and the cursor let go, as they do when
    /// a typed statement's rows are shown.
    pub(crate) fn preview_typed_where(
        &mut self,
        condition: &str,
        page: GridPage,
        rows: Option<u64>,
        profile: &crate::typed_sql::TypedProfile,
    ) {
        self.grid_foot.cancel();
        self.grid_cursor = None;
        let statistics = crate::data_grid::PreviewStatistics::of(profile, &self.column_facts());
        self.grid_foot.typed = Some(TypedWhere {
            view: FootField::Where.with(self.grid_view(), condition),
            page,
            rows,
            statistics,
            faded: false,
        });
    }

    /// The typed filter's column band from `profile`, the profile of the rows
    /// it keeps, which lands after them: the rows, the cursor and a field
    /// being edited stay as they are.
    pub(crate) fn set_typed_where_statistics(&mut self, profile: &crate::typed_sql::TypedProfile) {
        let statistics = crate::data_grid::PreviewStatistics::of(profile, &self.column_facts());
        if let Some(typed) = self.grid_foot.typed.as_mut() {
            typed.statistics = statistics;
        }
    }

    /// The column band of the typed filter the grid previews, while it
    /// previews one.
    #[must_use]
    pub fn typed_where_statistics(&self) -> Option<&crate::data_grid::PreviewStatistics> {
        self.grid_foot.typed.as_ref().map(|typed| &typed.statistics)
    }

    /// Whether the rows of the typed filter the grid previews are drawn faded,
    /// being those of an earlier text: false while it previews none.
    #[must_use]
    pub fn typed_where_faded(&self) -> bool {
        self.grid_foot
            .typed
            .as_ref()
            .is_some_and(|typed| typed.faded)
    }

    /// The condition of the typed filter the grid previews, while it previews
    /// one: set with the profile of the rows it keeps, from the same answer.
    #[must_use]
    pub(crate) fn typed_where_condition(&self) -> Option<&str> {
        self.grid_foot
            .typed
            .as_ref()
            .and_then(|typed| typed.view.condition.as_deref())
    }

    /// Stop previewing a typed filter; the grid reads the applied view again.
    pub(crate) fn clear_typed_where(&mut self) {
        self.grid_foot.typed = None;
    }

    /// **Apply the typed `condition` as the grid's `where`**, as Enter applies
    /// the field's text: the applied view with `condition` in place of its
    /// own, so a pending order is kept, unrecorded until Save.
    pub(crate) fn apply_typed_where(&mut self, condition: &str) {
        self.clear_typed_where();
        let view = FootField::Where.with(self.grid_view(), condition);
        self.apply_foot_view(view);
    }

    /// Whether the document currently holds a brushed/selected chart condition
    /// that can be promoted into the grid's footer `where` filter right now.
    ///
    /// Shared by the chart toolbar and status-band action so both offer Keep
    /// as filter under the exact same preconditions [`Self::keep_selection_as_filter`]
    /// enforces.
    #[must_use]
    pub fn can_keep_selection_as_filter(&self) -> bool {
        self.selection_active()
            && self.grid_condition_held().is_none()
            && self.grid_preview().is_none()
            && self.brush_filter_sql().is_some()
    }

    /// **Promote the current brushed/selected chart condition into the grid's
    /// footer `where`**, retiring the ephemeral brush gesture while keeping
    /// every chart and the grid narrowed to those rows and leaving the
    /// condition unrecorded until Save.
    ///
    /// If the grid already holds an unrecorded `where` condition, the brushed
    /// condition is conjoined onto it with `AND` (preserving any pending
    /// `order by`). Refuses cleanly without clearing the brush over an unrun
    /// step preview, while a recorded `where` is held read-only alongside a
    /// pending `order by`, or if DuckDB rejects the condition against the
    /// grid's table.
    ///
    /// # Errors
    ///
    /// A human-readable reason when the grid cannot accept the brushed
    /// condition right now.
    pub fn keep_selection_as_filter(&mut self) -> Result<bool, String> {
        if self.preview_refuses_ask() {
            return Err(self.preview_said().unwrap_or_else(|| {
                "This table is a preview; run the step to filter it.".to_owned()
            }));
        }
        if let Some(step) = self.grid_condition_held() {
            return Err(where_held_said(step));
        }
        let Some(brush_sql) = self.brush_filter_sql() else {
            if self.selection_active() {
                return Err(
                    "Keep as a step applies to crossfilter or intersect selections.".to_owned(),
                );
            }
            return Ok(false);
        };
        let combined = combine_where_conditions(self.grid_view().condition.as_deref(), &brush_sql);
        let candidate = FootField::Where.with(self.grid_view(), &combined);
        let mark = self.live_dashboard().map_or(0, LiveDashboard::rows_mark);
        let Some(coordinator) = self.live_coordinator() else {
            return Ok(false);
        };
        coordinator
            .session()
            .step_rows_count_view(mark, RowsAudience::Reader, &candidate)
            .map_err(|e| e.to_string())?;
        self.grid_foot.cancel();
        self.clear_typed_where();
        self.clear_conjunctive_gestures();
        self.apply_foot_view(candidate);
        Ok(true)
    }

    /// Apply `view` as the grid's view from the band, and put the cursor on the
    /// first row shown, in its column.
    fn apply_foot_view(&mut self, view: RowsView) {
        self.apply_grid_view(view);
        if let Some(at) = self.grid_cursor.as_mut() {
            at.row = 0;
            self.grid_cursor_reveal = true;
        }
    }
}

/// What the marked rows' control reads: how many rows are marked, or which of
/// them are shown alone. `None` for a table with no mark.
#[must_use]
pub fn marks_words(marks: &crate::row_marks::RowMarks) -> Option<String> {
    let counted = |n: u64| crate::column_header::thousands(n);
    match marks.showing() {
        Some(showing) => Some(format!("Showing {} only", showing.word())),
        None if marks.here().is_empty() => None,
        None => Some(format!("{} marked", counted(marks.counts().any))),
    }
}

/// What a draw of the band asks of the frame around it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FootOutcome {
    /// The band changed what the grid reads, so the next frame should draw.
    pub repaint: bool,
    /// A click on the band focused a field, so the grid pane should hold
    /// workspace focus too.
    pub take_focus: bool,
    /// The reader clicked a field on a read-only preview band.
    pub clicked_fixed: Option<FootField>,
    /// The reader clicked `Clear selection`, so the window should retract the
    /// chart selection narrowing the grid's rows.
    pub clear_selection: bool,
    /// The reader clicked the count of marked rows, so the window should offer
    /// to show them alone.
    pub marks: bool,
}

/// Try the edited field's text against the step, once per text: one DuckDB
/// takes becomes the preview the grid reads, and one it refuses leaves the
/// preview as it was and keeps DuckDB's words.
fn try_text(doc: &mut ChartDoc, asking: &mut Asking) -> bool {
    if asking.tried.as_deref() == Some(asking.text.as_str()) {
        return false;
    }
    asking.tried = Some(asking.text.clone());
    let candidate = asking.field.with(doc.grid_view(), &asking.text);
    let mark = doc.live_dashboard().map_or(0, LiveDashboard::rows_mark);
    let Some(coordinator) = doc.live_coordinator() else {
        return false;
    };
    match coordinator
        .session()
        .step_rows_count_view(mark, RowsAudience::Reader, &candidate)
    {
        Ok(_) => {
            asking.refusal = None;
            asking.preview = Some(candidate);
        }
        Err(e) => asking.refusal = Some(e.to_string()),
    }
    true
}

/// Swap the comparison for each comparison key typed while the value is
/// selected, keeping the value, and take those keys out of the frame's input
/// so the field does not also type them. The first other text ends it: that
/// key replaces the value, as the field's own typing does.
fn swap_signs(ui: &egui::Ui, asking: &mut Asking) -> bool {
    let Some(cell) = asking.from_cell.clone() else {
        return false;
    };
    let id = asking.field.id();
    let selected = |text: &str| {
        let Some((start, end)) = cell.value_range(text) else {
            return false;
        };
        egui::TextEdit::load_state(ui.ctx(), id)
            .and_then(|s| s.cursor.char_range())
            .is_some_and(|r| {
                let (a, b) = (r.primary.index.0, r.secondary.index.0);
                (a.min(b), a.max(b)) == (start, end)
            })
    };
    if !selected(&asking.text) {
        return false;
    }
    let mut swapped = false;
    let mut open = true;
    ui.input_mut(|input| {
        input.events.retain(|event| {
            let typed = match event {
                egui::Event::Text(typed) if open => typed,
                // A paste replaces the value as the field types it.
                egui::Event::Paste(_) => {
                    open = false;
                    asking.last_sign = None;
                    return true;
                }
                _ => return true,
            };
            let Some(sign) = Sign::typed(typed, asking.last_sign) else {
                open = false;
                asking.last_sign = None;
                return true;
            };
            if let Some((_, value)) = cell.read(&asking.text) {
                asking.text = format!("{} {} {value}", cell.column, sign.sql());
                asking.last_sign = Some(sign);
                swapped = true;
            }
            false
        });
    });
    if swapped {
        asking.initial_selection = InitialSelection::Value;
    }
    swapped
}

/// While a pre-filled `order by` column is selected whole, a typed leading
/// space (such as ` desc`) collapses the selection to the end so typing extends
/// the column instead of replacing it with whitespace; any other text replaces
/// the pre-filled column as normal.
fn extend_order_on_space(ui: &egui::Ui, asking: &Asking) {
    if asking.field != FootField::OrderBy || asking.column.is_none() || asking.text.is_empty() {
        return;
    }
    let len = asking.text.chars().count();
    let id = asking.field.id();
    let all_selected = egui::TextEdit::load_state(ui.ctx(), id)
        .and_then(|s| s.cursor.char_range())
        .is_some_and(|r| {
            let (a, b) = (r.primary.index.0, r.secondary.index.0);
            (a.min(b), a.max(b)) == (0, len)
        });
    if !all_selected {
        return;
    }
    let starts_with_space = ui.input(|input| {
        input.events.iter().find_map(|event| match event {
            egui::Event::Text(typed) if !typed.is_empty() => Some(typed.starts_with(' ')),
            egui::Event::Paste(_) => Some(false),
            _ => None,
        })
    });
    if starts_with_space == Some(true) {
        let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(len),
            )));
        egui::TextEdit::store_state(ui.ctx(), id, state);
    }
}

/// Apply the requested initial selection or caret placement to the field's
/// `TextEditState` before `TextEdit::show` handles input.
fn apply_initial_selection(ctx: &egui::Context, asking: &Asking, selection: InitialSelection) {
    let range = match selection {
        InitialSelection::None => return,
        InitialSelection::Value => {
            let Some((start, end)) = asking
                .from_cell
                .as_ref()
                .and_then(|cell| cell.value_range(&asking.text))
            else {
                return;
            };
            egui::text::CCursorRange::two(
                egui::text::CCursor::new(start),
                egui::text::CCursor::new(end),
            )
        }
        InitialSelection::All => {
            let end = asking.text.chars().count();
            if end == 0 {
                egui::text::CCursorRange::one(egui::text::CCursor::new(0))
            } else {
                egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(end),
                )
            }
        }
        InitialSelection::Caret(idx) => {
            let clamped = idx.min(asking.text.chars().count());
            egui::text::CCursorRange::one(egui::text::CCursor::new(clamped))
        }
    };
    let id = asking.field.id();
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    state.cursor.set_char_range(Some(range));
    egui::TextEdit::store_state(ctx, id, state);
}

/// Painted segment in a resting foot clause used to map a direct pointer
/// click to the corresponding source-text character index.
enum IdleSegment {
    Text {
        x: f32,
        char_start: usize,
        galley: std::sync::Arc<egui::Galley>,
    },
    /// Substituted plain-language text (such as `newest first` over `DESC`)
    /// whose display length differs from the underlying SQL; any click inside
    /// it lands at a fixed SQL offset (`caret`).
    Substituted { rect: egui::Rect, caret: usize },
    Chip {
        rect: egui::Rect,
        name_rect: egui::Rect,
        char_start: usize,
        char_end: usize,
    },
}

/// Map an x-coordinate click inside a resting chip clause to the nearest
/// source-text character offset so direct clicks edit in place instead of
/// selecting the whole clause.
fn caret_from_idle_click(click_x: f32, segments: &[IdleSegment], total_chars: usize) -> usize {
    for seg in segments {
        match seg {
            IdleSegment::Text {
                x,
                char_start,
                galley,
            } => {
                if click_x <= *x {
                    return (*char_start).min(total_chars);
                }
                if click_x <= *x + galley.size().x {
                    let local = galley
                        .cursor_from_pos(egui::vec2((click_x - *x).max(0.0), 0.0))
                        .index
                        .0;
                    return (char_start + local).min(total_chars);
                }
            }
            IdleSegment::Substituted { rect, caret } => {
                if click_x <= rect.right() {
                    return (*caret).min(total_chars);
                }
            }
            IdleSegment::Chip {
                rect,
                name_rect,
                char_start,
                char_end,
            } => {
                if click_x <= rect.left() || click_x <= name_rect.left() {
                    return (*char_start).min(total_chars);
                }
                if click_x <= rect.right() {
                    if click_x >= name_rect.right() || name_rect.width() <= 0.0 {
                        return (*char_end).min(total_chars);
                    }
                    let frac = ((click_x - name_rect.left()) / name_rect.width()).clamp(0.0, 1.0);
                    let len = char_end.saturating_sub(*char_start);
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let offset = (frac * len as f32).round() as usize;
                    return (char_start + offset).min(total_chars);
                }
            }
        }
    }
    total_chars
}

/// How a sort of a column of `storage` reads in plain words: ` newest first`
/// for a date, and `None` for a type with no such words.
pub(crate) fn sort_direction_words(descending: bool, storage: &str) -> Option<&'static str> {
    let way = if descending { "desc" } else { "asc" };
    plain_sort_direction("", way, Some(storage)).map(str::trim_start)
}

/// Classify a DuckDB storage type name into the three sort-word families.
/// Other storage types (such as `BOOLEAN`, `BLOB`, or nested values) return
/// `None` so the SQL `ASC`/`DESC` stays as written.
fn sort_storage_family(storage: &str) -> Option<SortStorageFamily> {
    let base = storage
        .trim()
        .split(['(', ' '])
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    match base.as_str() {
        "DATE" | "TIME" | "TIMESTAMP" | "TIMESTAMPTZ" | "TIMESTAMP_S" | "TIMESTAMP_MS"
        | "TIMESTAMP_NS" | "DATETIME" => Some(SortStorageFamily::Temporal),
        "TINYINT" | "SMALLINT" | "INTEGER" | "INT" | "INT1" | "INT2" | "INT4" | "INT8"
        | "BIGINT" | "HUGEINT" | "UTINYINT" | "USMALLINT" | "UINTEGER" | "UBIGINT" | "UHUGEINT"
        | "FLOAT" | "FLOAT4" | "FLOAT8" | "DOUBLE" | "REAL" | "DECIMAL" | "NUMERIC" => {
            Some(SortStorageFamily::Numeric)
        }
        "VARCHAR" | "TEXT" | "STRING" | "CHAR" | "BPCHAR" => Some(SortStorageFamily::Text),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SortStorageFamily {
    Temporal,
    Numeric,
    Text,
}

/// Render a simple trailing `ASC`/`DESC` sort direction in plain words beside
/// a resting column mark chip (`newest first`, `high to low`, `A to Z`) based
/// on the column's DuckDB storage type, leaving prefixed expressions (such as
/// `-price DESC`), booleans, nested/binary types, and compound expressions as
/// written.
fn plain_sort_direction(prefix: &str, tail: &str, storage: Option<&str>) -> Option<&'static str> {
    if !prefix.trim().is_empty() {
        return None;
    }
    let family = storage.and_then(sort_storage_family)?;
    let trimmed = tail.trim();
    if trimmed.eq_ignore_ascii_case("desc") {
        Some(match family {
            SortStorageFamily::Temporal => " newest first",
            SortStorageFamily::Numeric => " high to low",
            SortStorageFamily::Text => " Z to A",
        })
    } else if trimmed.eq_ignore_ascii_case("asc") {
        Some(match family {
            SortStorageFamily::Temporal => " oldest first",
            SortStorageFamily::Numeric => " low to high",
            SortStorageFamily::Text => " A to Z",
        })
    } else {
        None
    }
}

/// The words of the foot band's control that retracts the chart selection
/// narrowing the grid's rows.
pub const CLEAR_SELECTION_WORDS: &str = "Clear selection";

/// The count at the band's trailing end: `240 rows · 9 columns`, or, while a
/// chart's selection narrows the grid's own rows
/// ([`LiveDashboard::rows_narrowed`]), `12 rows under the current selection ·
/// 9 columns`, so a count read off the band is not taken for the condition's
/// alone: Save records the condition and not the selection.
#[must_use]
pub fn count_text(rows: u64, columns: usize, under_selection: bool) -> String {
    use brightfield_model::profile_model::thousands;
    let under = if under_selection {
        " under the current selection"
    } else {
        ""
    };
    format!(
        "{} rows{under} \u{b7} {} columns",
        thousands(rows),
        thousands(columns as u64)
    )
}

/// The count while a typed filter is previewed: `first 128 of 8,831 rows · 9
/// columns` when the condition keeps more rows than the `held` ones the
/// preview read, which are all the table scrolls through; otherwise
/// [`count_text`]'s.
#[must_use]
pub fn typed_count_text(held: u64, total: u64, columns: usize) -> String {
    let counted = count_text(total, columns, false);
    if held < total {
        format!("first {held} of {counted}")
    } else {
        counted
    }
}

/// **Draw the band in `rect`**: each field after its word, the not-recorded dot
/// on a field whose applied text is in no file, and the count of `rows` and
/// `columns` at the trailing end.
///
/// The field being edited is tried against the step after each edit, which is
/// how the grid follows it. A press on a field that is not being edited opens
/// it with its applied text. The field losing the keyboard to anything but
/// Enter or Esc, which the window takes first, puts it back as Esc does.
///
/// With `fixed`, the band is read-only: it is the band of a generated step's
/// preview, so each field shows the text given, neither takes the keyboard nor
/// carries a dot, and the trailing end says the rows are a preview
/// ([`crate::data_grid::PREVIEW_COUNT`]) rather than counting them.
pub fn foot_band(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    doc: &mut ChartDoc,
    state: &mut FootState,
    input: FootBandInput<'_>,
) -> FootOutcome {
    let FootBandInput {
        counts,
        fixed,
        mode,
        column_marks,
    } = input;
    let sem = semantic(mode.is_dark());
    let painter = ui.painter_at(rect);
    let muted = chrome::colour(sem.text.muted);
    let ink = chrome::colour(sem.text.primary);
    let font = cell_font();
    let mut outcome = FootOutcome::default();

    painter.hline(
        rect.x_range(),
        rect.top(),
        egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
    );

    // The count, at the trailing end.
    let (rows, columns) = counts;
    let uncounted = state.typed.as_ref().is_some_and(|t| t.rows.is_none());
    let narrowed = doc
        .live_dashboard()
        .is_some_and(LiveDashboard::rows_narrowed);
    let count = if fixed.is_some() || uncounted {
        crate::data_grid::PREVIEW_COUNT.to_owned()
    } else if let Some(typed) = &state.typed {
        // A typed filter's count was read apart from the session, under no
        // selection, and the table holds its first page.
        typed_count_text(typed.page.rows.len() as u64, rows, columns)
    } else {
        count_text(rows, columns, narrowed)
    };
    let applied = doc.grid_view().clone();
    let editing_order = fixed.is_none()
        && state
            .asking
            .as_ref()
            .is_some_and(|a| a.field == FootField::OrderBy);
    let where_empty = applied.condition.is_none() && state.typed.is_none();

    let pad = spacing::SPACE_2;
    let left = rect.left() + pad;
    // Each field's word and the least room after it. The count gives way to
    // them, cut short with an ellipsis, so in a narrow pane the two words are
    // never drawn over the count or over each other. While `order by` is being
    // edited it claims an editing floor and an empty `where` folds down to a
    // compact clickable slot so typing a sort expression has real room.
    let word_width = |field: FootField| {
        painter
            .layout_no_wrap(field.word().to_owned(), font.clone(), muted)
            .size()
            .x
    };
    let where_floor = if editing_order && where_empty {
        COMPACT_WHERE_FLOOR
    } else {
        FIELD_FLOOR
    };
    let order_floor = if editing_order {
        EDITING_ORDER_FLOOR
    } else {
        FIELD_FLOOR
    };
    let where_need = word_width(FootField::Where) + spacing::SPACE_2 + where_floor;
    let order_need = word_width(FootField::OrderBy) + spacing::SPACE_2 + order_floor;
    let fields_need = where_need + spacing::SPACE_3 + order_need;
    // `Clear selection`, while a chart's selection narrows the rows: the way
    // out of a brush that is visible wherever the grid is, the full-width
    // grid included, where the chart and its toolbar are not drawn. It keeps
    // its whole word and the count gives way to it; in a band too narrow for
    // it beside the fields, it is not drawn.
    // Drawn exactly when the count says the selection narrows the rows: a
    // typed `where`'s preview is read apart from the selection.
    let clear = (fixed.is_none() && state.typed.is_none() && narrowed).then(|| {
        let accent = chrome::tone_colour(brightfield_workbench::subject::Tone::Accent, mode);
        painter.layout_no_wrap(CLEAR_SELECTION_WORDS.to_owned(), font.clone(), accent)
    });
    let clear_need = clear
        .as_ref()
        .map_or(0.0, |g| g.size().x + spacing::SPACE_3);
    let clear_fits = rect.right() - pad - clear_need - spacing::SPACE_3 - fields_need - left >= 0.0;
    let clear = clear.filter(|_| clear_fits);
    let clear_need = if clear.is_some() { clear_need } else { 0.0 };
    // The marked rows' count, on the same terms: a control beside the count that
    // keeps its words whole, or is not drawn where they do not fit.
    let marks_text = (fixed.is_none() && state.typed.is_none())
        .then(|| marks_words(doc.row_marks()))
        .flatten();
    let marks = marks_text.and_then(|text| {
        let accent = chrome::tone_colour(brightfield_workbench::subject::Tone::Accent, mode);
        let galley = painter.layout_no_wrap(text.clone(), font.clone(), accent);
        let need = galley.size().x + spacing::SPACE_3;
        let room = rect.right() - pad - clear_need - need - spacing::SPACE_3 - fields_need - left;
        (room >= 0.0).then_some((text, galley, need))
    });
    let marks_need = marks.as_ref().map_or(0.0, |(_, _, need)| *need);
    let count_room =
        rect.right() - pad - clear_need - marks_need - spacing::SPACE_3 - fields_need - left;
    let count_galley = text_ink::fit(&painter, &count, font.clone(), count_room, muted);
    let count_at = egui::pos2(
        rect.right() - pad - count_galley.size().x,
        rect.center().y - count_galley.size().y / 2.0,
    );
    // With no room at all the count is left out, and the fields take its place.
    let mut count_left = if count_room > 0.0 {
        painter.galley(count_at, count_galley, muted);
        count_at.x
    } else {
        rect.right() - pad + spacing::SPACE_3
    };
    let mut clear_rect = egui::Rect::NOTHING;
    if let Some(galley) = clear {
        let size = galley.size();
        let at = egui::pos2(
            count_left - spacing::SPACE_3 - size.x,
            rect.center().y - size.y / 2.0,
        );
        let accent = chrome::tone_colour(brightfield_workbench::subject::Tone::Accent, mode);
        painter.galley(at, galley, accent);
        clear_rect = egui::Rect::from_min_size(at, size)
            .expand2(egui::vec2(0.0, spacing::SPACE_1))
            .intersect(rect);
        let response = ui
            .interact(
                clear_rect,
                egui::Id::new("grid-foot-clear-selection"),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Retract the chart selection narrowing these rows");
        if response.clicked() {
            outcome.clear_selection = true;
            outcome.repaint = true;
        }
        count_left = at.x;
    }
    let mut marks_rect = egui::Rect::NOTHING;
    let mut marks_drawn = String::new();
    if let Some((text, galley, _)) = marks {
        let size = galley.size();
        let at = egui::pos2(
            count_left - spacing::SPACE_3 - size.x,
            rect.center().y - size.y / 2.0,
        );
        painter.galley(at, galley, ink);
        marks_rect = egui::Rect::from_min_size(at, size)
            .expand2(egui::vec2(0.0, spacing::SPACE_1))
            .intersect(rect);
        let response = ui
            .interact(
                marks_rect,
                egui::Id::new("grid-foot-marks"),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Choose which marked rows to show");
        if response.clicked() {
            outcome.marks = true;
            outcome.repaint = true;
        }
        marks_drawn = text;
        count_left = at.x;
    }

    // The two fields share the room the count leaves, the order field keeping
    // its word and its floor however the share falls. In a band too narrow for
    // both, the order field starts after the condition field's word and floor
    // all the same, and the band's edge cuts it, rather than drawing its word
    // over `where`.
    let room = (count_left - spacing::SPACE_3 - left).max(0.0);
    let split = if editing_order && where_empty {
        left + where_need + spacing::SPACE_3
    } else {
        let share = if editing_order {
            1.0 - WHERE_SHARE
        } else {
            WHERE_SHARE
        };
        (left + room * share)
            .min(left + room - order_need)
            .max(left + where_need + spacing::SPACE_3)
    };
    let unrecorded = [
        fixed.is_none() && doc.grid_condition_unrecorded().is_some(),
        fixed.is_none() && applied.order.is_some(),
    ];
    let condition_held = doc.grid_condition_held().is_some();
    let mut texts = [String::new(), String::new()];
    let mut dots = [false, false];
    let mut slot_rects = [egui::Rect::NOTHING; 2];
    let mut word_rects = [egui::Rect::NOTHING; 2];
    let mut interactives = [false; 2];
    let mut field_marks: [Vec<ColumnMarkDrawn>; 2] = [Vec::new(), Vec::new()];

    for (slot, (field, from, to)) in [
        (FootField::Where, left, split - spacing::SPACE_3),
        (FootField::OrderBy, split, left + room),
    ]
    .into_iter()
    .enumerate()
    {
        let editing = fixed.is_none() && state.asking.as_ref().is_some_and(|a| a.field == field);
        // A press opens either field, the one beside a field being edited
        // included, which then goes back as Esc puts it. The condition field
        // does not open while a recorded condition is held, and neither does
        // while the band is read-only.
        let interactive =
            editing || (fixed.is_none() && !(field == FootField::Where && condition_held));
        interactives[slot] = interactive;

        // The word.
        let word_ink = if editing { ink } else { muted };
        let word = painter.layout_no_wrap(field.word().to_owned(), font.clone(), word_ink);
        let word_size = word.size();
        painter.galley(
            egui::pos2(from, rect.center().y - word_size.y / 2.0),
            word,
            word_ink,
        );
        let mut x = from + word_size.x + spacing::SPACE_2;
        // The dot, while the field's applied text is in no file.
        if unrecorded[slot] {
            let centre = egui::pos2(x + UNRECORDED_DOT_RADIUS, rect.center().y);
            paint_unrecorded_dot(&painter, centre, mode.is_dark());
            x += 2.0 * UNRECORDED_DOT_RADIUS + spacing::SPACE_2;
            dots[slot] = true;
        }
        let slot_rect = egui::Rect::from_min_max(
            egui::pos2(from, rect.top() + 1.0),
            egui::pos2(to.max(from), rect.bottom()),
        )
        .intersect(rect);
        let word_rect = egui::Rect::from_min_max(
            egui::pos2(from, rect.top() + 1.0),
            egui::pos2((from + word_size.x).min(to.max(from)), rect.bottom()),
        )
        .intersect(rect);
        let field_rect = egui::Rect::from_min_max(
            egui::pos2(x.min(to), rect.top() + 1.0),
            egui::pos2(to, rect.bottom()),
        )
        .intersect(rect);
        if slot_rect.is_positive() {
            slot_rects[slot] = slot_rect;
        }
        if word_rect.is_positive() {
            word_rects[slot] = word_rect;
        }

        // Full-slot hit area behind the TextEdit so clicking the word itself,
        // the gap or dot beside it, or the band margins above and below the
        // input line all open or keep focus on this field. Clipped slots
        // register no off-screen hit rect.
        let slot_hit = if slot_rect.is_positive() && (interactive || fixed.is_some()) {
            let hit = ui.interact(slot_rect, field.id().with("slot-hit"), egui::Sense::click());
            let cursor = if interactive {
                egui::CursorIcon::Text
            } else {
                egui::CursorIcon::PointingHand
            };
            Some(hit.on_hover_cursor(cursor))
        } else {
            None
        };

        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(field_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let mut idle_text = match fixed {
            Some(texts) => texts[slot].clone(),
            None => field
                .of(state.typed.as_ref().map_or(&applied, |t| &t.view))
                .unwrap_or_default()
                .to_owned(),
        };
        let mut focus_requested = false;
        let mut wants_select = InitialSelection::None;
        if let Some(asking) = state.asking.as_mut().filter(|_| editing) {
            wants_select = asking.initial_selection;
            if asking.focus {
                child.memory_mut(|m| m.request_focus(field.id()));
                focus_requested = true;
            } else if child.memory(|m| m.has_focus(field.id())) && swap_signs(&child, asking) {
                outcome.repaint = true;
            }
            let selection =
                std::mem::replace(&mut asking.initial_selection, InitialSelection::None);
            apply_initial_selection(child.ctx(), asking, selection);
            if child.memory(|m| m.has_focus(field.id())) {
                extend_order_on_space(&child, asking);
            }
        }
        let idle_tokens = (!editing && !idle_text.is_empty() && !column_marks.is_empty())
            .then(|| lex_sql(&idle_text));
        let idle_col_tokens = idle_tokens
            .as_deref()
            .map(|toks| column_marks.sql_column_tokens(&idle_text, toks))
            .unwrap_or_default();

        let (text_focused, chip_clicked, clicked_caret, text_changed_before) = if !editing
            && !idle_col_tokens.is_empty()
        {
            // At rest with known column references: keep `field.id()` in the
            // widget/AccessKit tree so focus transitions on click or Enter
            // never point at an absent node, and paint non-column fragments in
            // normal clause ink with known columns as shared ColumnMark chips.
            texts[slot].clone_from(&idle_text);
            let chip_sense = if interactive {
                egui::Sense::click()
            } else {
                egui::Sense::hover()
            };
            let mut chip_resp = child.interact(field_rect, field.id(), chip_sense);
            if interactive {
                chip_resp = chip_resp.on_hover_cursor(egui::CursorIcon::Text);
            } else if fixed.is_some() {
                chip_resp = chip_resp.on_hover_cursor(egui::CursorIcon::PointingHand);
            }
            let mut segments: Vec<IdleSegment> = Vec::new();
            if field_rect.is_positive() {
                let clip_painter = ui.painter_at(field_rect);
                let paint_params =
                    MarkPaint::new(font.clone(), control::ICON_XS, MarkShape::Chip, mode);
                let min_chip = ColumnMark::min_chip_width(&clip_painter, &font, control::ICON_XS);
                let first_prefix_w = idle_text
                    .get(..idle_col_tokens[0].0.start)
                    .filter(|s| !s.is_empty())
                    .map_or(0.0, |prefix| {
                        clip_painter
                            .layout_no_wrap(prefix.to_owned(), font.clone(), ink)
                            .size()
                            .x
                    });
                if first_prefix_w + min_chip > field_rect.width() {
                    // Narrow slot cannot fit even the first column chip: fall
                    // back to elided plain clause text so the active filter or
                    // sort stays legible rather than painting a blank slot.
                    let g = text_ink::fit(
                        &clip_painter,
                        &idle_text,
                        font.clone(),
                        field_rect.width(),
                        ink,
                    );
                    let sz = g.size();
                    segments.push(IdleSegment::Text {
                        x: field_rect.left(),
                        char_start: 0,
                        galley: std::sync::Arc::clone(&g),
                    });
                    clip_painter.galley(
                        egui::pos2(field_rect.left(), field_rect.center().y - sz.y / 2.0),
                        g,
                        ink,
                    );
                } else {
                    let mut x = field_rect.left();
                    let mut cursor = 0usize;
                    for (span, mark) in &idle_col_tokens {
                        if x >= field_rect.right() {
                            break;
                        }
                        if span.start > cursor {
                            if let Some(frag) = idle_text.get(cursor..span.start) {
                                let room = (field_rect.right() - x).max(0.0);
                                if room > 0.0 {
                                    let g =
                                        text_ink::fit(&clip_painter, frag, font.clone(), room, ink);
                                    let elided = g.elided;
                                    let sz = g.size();
                                    segments.push(IdleSegment::Text {
                                        x,
                                        char_start: idle_text[..cursor].chars().count(),
                                        galley: std::sync::Arc::clone(&g),
                                    });
                                    clip_painter.galley(
                                        egui::pos2(x, field_rect.center().y - sz.y / 2.0),
                                        g,
                                        ink,
                                    );
                                    x += sz.x;
                                    if elided {
                                        cursor = idle_text.len();
                                        break;
                                    }
                                    cursor = span.start;
                                }
                            }
                        }
                        let room = (field_rect.right() - x).max(0.0);
                        if room < min_chip {
                            // Let the trailing suffix branch elide `idle_text[cursor..]`
                            // into the remaining room instead of dropping it silently.
                            break;
                        }
                        let bare = mark.with_label(mark.column.clone());
                        let nat_w = bare.natural_width(
                            &clip_painter,
                            &paint_params.font,
                            paint_params.icon_size,
                            paint_params.shape,
                        );
                        let chip_slot = egui::Rect::from_min_max(
                            egui::pos2(x, field_rect.top() + 1.0),
                            egui::pos2(field_rect.right(), field_rect.bottom() - 1.0),
                        );
                        let chip = bare.paint(&clip_painter, chip_slot, &paint_params);
                        segments.push(IdleSegment::Chip {
                            rect: chip.rect,
                            name_rect: chip.name_rect,
                            char_start: idle_text[..span.start].chars().count(),
                            char_end: idle_text[..span.end].chars().count(),
                        });
                        x = chip.rect.right();
                        field_marks[slot].push(chip);
                        if nat_w > room {
                            // Chip itself elided to fit `room`: stop here so no
                            // stray clipped ellipsis paints after it.
                            cursor = idle_text.len();
                            break;
                        }
                        cursor = span.end;
                    }
                    if cursor < idle_text.len() && x < field_rect.right() {
                        if let Some(tail) = idle_text.get(cursor..) {
                            let substituted =
                                if field == FootField::OrderBy && idle_col_tokens.len() == 1 {
                                    let band_facts = doc.grid_band_facts();
                                    let storage = band_facts
                                        .get(&idle_col_tokens[0].1.column)
                                        .map(|f| f.storage.as_str());
                                    plain_sort_direction(
                                        &idle_text[..idle_col_tokens[0].0.start],
                                        tail,
                                        storage,
                                    )
                                } else {
                                    None
                                };
                            let display_tail = substituted.unwrap_or(tail);
                            let room = (field_rect.right() - x).max(0.0);
                            if room > 0.0 {
                                let g = text_ink::fit(
                                    &clip_painter,
                                    display_tail,
                                    font.clone(),
                                    room,
                                    ink,
                                );
                                let sz = g.size();
                                let pos = egui::pos2(x, field_rect.center().y - sz.y / 2.0);
                                if substituted.is_some() {
                                    segments.push(IdleSegment::Substituted {
                                        rect: egui::Rect::from_min_size(pos, sz),
                                        caret: idle_text.chars().count(),
                                    });
                                } else {
                                    segments.push(IdleSegment::Text {
                                        x,
                                        char_start: idle_text[..cursor].chars().count(),
                                        galley: std::sync::Arc::clone(&g),
                                    });
                                }
                                clip_painter.galley(pos, g, ink);
                            }
                        }
                    }
                }
            }
            let clicked_caret = if interactive && chip_resp.clicked() {
                chip_resp
                    .interact_pointer_pos()
                    .filter(|p| field_rect.contains(*p))
                    .map(|p| caret_from_idle_click(p.x, &segments, idle_text.chars().count()))
            } else {
                None
            };
            (
                false,
                chip_resp.clicked() || (interactive && chip_resp.has_focus()),
                clicked_caret,
                None,
            )
        } else {
            let before_show = state
                .asking
                .as_ref()
                .filter(|_| editing)
                .map(|a| a.text.clone());
            let text: &mut String = match state.asking.as_mut().filter(|_| editing) {
                Some(asking) => &mut asking.text,
                None => &mut idle_text,
            };
            let mut edit = egui::TextEdit::singleline(text)
                .id(field.id())
                .font(font.clone())
                .text_color(ink)
                .frame(egui::Frame::NONE)
                .desired_width(field_rect.width().max(0.0))
                .interactive(interactive);
            let dark = mode.is_dark();
            let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, _wrap: f32| {
                let job = sql_layout_job_with_marks(
                    buf.as_str(),
                    &[],
                    None,
                    None,
                    Some(column_marks),
                    font.clone(),
                    dark,
                );
                ui.fonts_mut(|f| f.layout_job(job))
            };
            if editing && !column_marks.is_empty() {
                edit = edit.layouter(&mut layouter);
            }
            let response = edit.show(&mut child).response.response;
            texts[slot].clone_from(text);
            (response.has_focus(), false, None, before_show)
        };

        let slot_clicked = chip_clicked || slot_hit.as_ref().is_some_and(egui::Response::clicked);
        let slot_pressed = slot_hit
            .as_ref()
            .is_some_and(egui::Response::is_pointer_button_down_on);

        if fixed.is_some() && slot_clicked {
            outcome.clicked_fixed = Some(field);
            outcome.repaint = true;
        }

        if editing {
            let focused = text_focused;
            let Some(asking) = state.asking.as_mut() else {
                continue;
            };
            if slot_clicked || slot_pressed {
                // Re-clicking this field's label or padding keeps focus on the
                // input rather than dismissing it as a click elsewhere.
                child.memory_mut(|m| m.request_focus(field.id()));
                asking.focus = true;
                asking.had_focus = true;
                outcome.take_focus = true;
                outcome.repaint = true;
            } else {
                if focused {
                    asking.focus = false;
                } else if focus_requested {
                    // Closing a modal overlay such as the command palette leaves
                    // egui's previous modal layer active through the next frame's
                    // draw, so a focus request on that frame does not take. Keep
                    // asking for focus and its initial selection until the field
                    // holds the keyboard.
                    if asking.initial_selection == InitialSelection::None {
                        asking.initial_selection = wants_select;
                    }
                    outcome.repaint = true;
                }
                if asking.had_focus && !focused && !focus_requested {
                    // The keyboard went elsewhere: back to the applied text.
                    state.asking = None;
                    texts[slot] = field.of(&applied).unwrap_or_default().to_owned();
                    outcome.repaint = true;
                    continue;
                }
                asking.had_focus = focused;
            }
            if text_changed_before.as_deref() != Some(asking.text.as_str()) {
                // The field typed something itself: an `=` now extends nothing.
                asking.last_sign = None;
            }
            if try_text(doc, asking) {
                outcome.repaint = true;
            }
            // Enter, resolved after the field has taken this frame's typing, so
            // what is applied is the text the field holds now.
            if std::mem::take(&mut asking.enter) {
                if let Some((_, view)) = state.entered(&applied) {
                    state.asking = None;
                    texts[slot] = field.of(&view).unwrap_or_default().to_owned();
                    doc.apply_foot_view(view);
                    child.memory_mut(|m| m.surrender_focus(field.id()));
                    outcome.repaint = true;
                }
            }
            if state.asking.as_ref().is_some_and(|a| a.field == field) && field_rect.is_positive() {
                painter.hline(
                    field_rect.x_range(),
                    rect.bottom() - 1.0,
                    egui::Stroke::new(1.5, chrome::colour(sem.borders.focus)),
                );
            }
        } else if interactive && (text_focused || slot_clicked) {
            state.ask(field, idle_text);
            if let Some(asking) = state.asking.as_mut() {
                if text_focused {
                    asking.focus = false;
                    // Pointer click landed directly inside the TextEdit: keep
                    // the caret where the reader clicked.
                    asking.initial_selection = InitialSelection::None;
                } else if let Some(caret) = clicked_caret {
                    child.memory_mut(|m| m.request_focus(field.id()));
                    asking.focus = true;
                    asking.initial_selection = InitialSelection::Caret(caret);
                } else {
                    child.memory_mut(|m| m.request_focus(field.id()));
                    asking.focus = true;
                }
                asking.had_focus = true;
                try_text(doc, asking);
            }
            if field_rect.is_positive() {
                painter.hline(
                    field_rect.x_range(),
                    rect.bottom() - 1.0,
                    egui::Stroke::new(1.5, chrome::colour(sem.borders.focus)),
                );
            }
            outcome.take_focus = true;
            outcome.repaint = true;
        }
    }

    let [where_text, order_text] = texts;
    let [where_dot, order_dot] = dots;
    let [where_rect, order_rect] = slot_rects;
    let [where_word_rect, order_word_rect] = word_rects;
    let [where_interactive, order_interactive] = interactives;
    let [where_marks, order_marks] = field_marks;
    state.drawn = Some(FootDrawn {
        rect,
        where_rect,
        order_rect,
        where_word_rect,
        order_word_rect,
        where_interactive,
        order_interactive,
        where_text,
        order_text,
        count,
        where_dot,
        order_dot,
        clear_rect,
        marks_rect,
        marks_text: marks_drawn,
        where_marks,
        order_marks,
    });
    outcome
}

/// `view` keeping only the rows `condition` keeps too.
fn narrowed_by(mut view: RowsView, condition: Option<&str>) -> RowsView {
    let said = |text: Option<&str>| {
        text.map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    if let Some(condition) = said(condition) {
        // On lines of their own, so a filter ending in a comment ends there.
        view.condition = Some(match said(view.condition.as_deref()) {
            Some(existing) => format!("(\n{existing}\n) AND (\n{condition}\n)"),
            None => condition,
        });
    }
    view
}

/// Combine an existing `where` condition (when non-blank) with a newly kept
/// brush condition using `AND`, preserving boolean precedence without adding
/// redundant outer parentheses around already-parenthesised clauses.
fn combine_where_conditions(existing: Option<&str>, added: &str) -> String {
    let added = added.trim();
    let Some(prev) = existing.map(str::trim).filter(|s| !s.is_empty()) else {
        return added.to_owned();
    };
    let wrap = |sql: &str| {
        if is_enclosed_in_parens(sql) {
            sql.to_owned()
        } else {
            format!("({sql})")
        }
    };
    format!("{} AND {}", wrap(prev), wrap(added))
}

/// Whether `sql` begins with `(` and ends with its matching `)`, respecting
/// SQL single-quoted strings and double-quoted identifiers (with doubled-quote
/// escapes).
fn is_enclosed_in_parens(sql: &str) -> bool {
    if !sql.starts_with('(') || !sql.ends_with(')') {
        return false;
    }
    let mut depth = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = sql.char_indices().peekable();
    let last_start = sql.len() - 1;
    while let Some((idx, ch)) = chars.next() {
        if in_single {
            if ch == '\'' {
                if chars.peek().is_some_and(|&(_, next)| next == '\'') {
                    chars.next();
                } else {
                    in_single = false;
                }
            }
            continue;
        }
        if in_double {
            if ch == '"' {
                if chars.peek().is_some_and(|&(_, next)| next == '"') {
                    chars.next();
                } else {
                    in_double = false;
                }
            }
            continue;
        }
        match ch {
            '\'' => in_single = true,
            '"' => in_double = true,
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 && idx < last_start {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0 && !in_single && !in_double
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combine_where_uses_added_verbatim_when_empty() {
        assert_eq!(
            combine_where_conditions(None, r#"("median_income" >= 8 AND "median_income" <= 15)"#),
            r#"("median_income" >= 8 AND "median_income" <= 15)"#
        );
        assert_eq!(
            combine_where_conditions(Some("   "), r#""ocean_proximity" = 'INLAND'"#),
            r#""ocean_proximity" = 'INLAND'"#
        );
    }

    #[test]
    fn combine_where_avoids_double_parens_and_preserves_precedence() {
        assert_eq!(
            combine_where_conditions(
                Some(r#"("median_income" >= 8 AND "median_income" <= 15)"#),
                r#"("housing_median_age" >= 30 AND "housing_median_age" <= 50)"#,
            ),
            r#"("median_income" >= 8 AND "median_income" <= 15) AND ("housing_median_age" >= 30 AND "housing_median_age" <= 50)"#
        );
        assert_eq!(
            combine_where_conditions(Some("(a = 1) OR (b = 2)"), "c = 3"),
            "((a = 1) OR (b = 2)) AND (c = 3)"
        );
        assert_eq!(
            combine_where_conditions(Some("name = 'a)b' OR name = 'c(d'"), "x > 1"),
            "(name = 'a)b' OR name = 'c(d') AND (x > 1)"
        );
        assert_eq!(
            combine_where_conditions(Some("(name = 'a)b')"), r#""x" = 1"#),
            r#"(name = 'a)b') AND ("x" = 1)"#
        );
    }

    #[test]
    fn focusing_or_clicking_a_resting_chip_field_enters_edit_mode() {
        use crate::column_mark::ColumnMark;

        let mut marks = ColumnMarkIndex::new();
        marks.insert(ColumnMark::from_storage("price", "DOUBLE"));

        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 120.0));
        let band_rect =
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, FOOT_BAND_HEIGHT));

        let mut doc = ChartDoc::empty();
        doc.apply_grid_view(RowsView {
            condition: Some("price > 10".to_owned()),
            order: None,
        });
        let mut state = FootState::default();

        // Frame 1: draws resting chip for `price`.
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                let _ = foot_band(
                    ui,
                    band_rect,
                    &mut doc,
                    &mut state,
                    FootBandInput {
                        counts: (10, 1),
                        fixed: None,
                        mode: Mode::Light,
                        column_marks: &marks,
                    },
                );
            },
        );
        let drawn = state.drawn().expect("drawn");
        assert_eq!(drawn.where_marks.len(), 1);
        assert_eq!(drawn.where_marks[0].column, "price");

        // Frame 2: keyboard/AccessKit focus lands on `FootField::Where.id()`.
        ctx.memory_mut(|m| m.request_focus(FootField::Where.id()));
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                let _ = foot_band(
                    ui,
                    band_rect,
                    &mut doc,
                    &mut state,
                    FootBandInput {
                        counts: (10, 1),
                        fixed: None,
                        mode: Mode::Light,
                        column_marks: &marks,
                    },
                );
            },
        );
        assert_eq!(state.asking(), Some((FootField::Where, "price > 10")));

        // Empty `sql_layout_job_with_marks` keeps a single section so an empty
        // focused input lays out a row with positive caret height.
        let empty_job =
            sql_layout_job_with_marks("", &[], None, None, Some(&marks), cell_font(), false);
        assert_eq!(empty_job.sections.len(), 1);
    }

    #[test]
    fn narrow_resting_where_falls_back_to_elided_plain_text_instead_of_blank() {
        use crate::column_mark::ColumnMark;

        let mut marks = ColumnMarkIndex::new();
        marks.insert(ColumnMark::from_storage("house_age", "DOUBLE"));

        let ctx = egui::Context::default();
        // Narrow band where `where` keeps its floor (40 pt) minus the 10 pt
        // unrecorded dot (~30 pt), narrower than `ColumnMark::min_chip_width`.
        let band_rect =
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(210.0, FOOT_BAND_HEIGHT));
        let mut doc = ChartDoc::empty();
        doc.apply_grid_view(RowsView {
            condition: Some("house_age > 20".to_owned()),
            order: None,
        });
        let mut state = FootState::default();

        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(band_rect),
                ..Default::default()
            },
            |ui| {
                let _ = foot_band(
                    ui,
                    band_rect,
                    &mut doc,
                    &mut state,
                    FootBandInput {
                        counts: (10, 1),
                        fixed: None,
                        mode: Mode::Light,
                        column_marks: &marks,
                    },
                );
            },
        );
        let drawn = state.drawn().expect("narrow foot band drawn");
        assert!(drawn.where_dot, "unrecorded dot must be drawn");
        assert!(
            drawn.where_marks.is_empty(),
            "narrow slot must fall back to plain text instead of painting a clipped chip"
        );
        let mut painted_clause = false;
        fn visit(shape: &egui::Shape, found: &mut bool) {
            match shape {
                egui::Shape::Text(t) if t.galley.text().starts_with("house_age") => {
                    *found = true;
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| visit(s, found)),
                _ => {}
            }
        }
        for c in &out.shapes {
            visit(&c.shape, &mut painted_clause);
        }
        assert!(
            painted_clause,
            "narrow resting where slot must still paint elided plain text for `house_age > 20`"
        );
    }

    #[test]
    fn two_column_resting_where_elides_second_column_without_repeating_operator() {
        use crate::column_mark::ColumnMark;

        let mut marks = ColumnMarkIndex::new();
        marks.insert(ColumnMark::from_storage("price", "DOUBLE"));
        marks.insert(ColumnMark::from_storage("quantity", "DOUBLE"));

        let ctx = egui::Context::default();
        // Sweep narrow-to-mid band widths to find one where the first chip
        // (`price`) and intervening `" > 10 AND "` fit, while `quantity` does
        // not fit as a chip and must be elided without repeating `" > 10 AND "`.
        let mut exercised = false;
        for band_w in (240..420).step_by(8) {
            let band_rect = egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(band_w as f32, FOOT_BAND_HEIGHT),
            );
            let mut doc = ChartDoc::empty();
            doc.apply_grid_view(RowsView {
                condition: Some("price > 10 AND quantity < 5".to_owned()),
                order: None,
            });
            let mut state = FootState::default();
            let out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(band_rect),
                    ..Default::default()
                },
                |ui| {
                    let _ = foot_band(
                        ui,
                        band_rect,
                        &mut doc,
                        &mut state,
                        FootBandInput {
                            counts: (10, 2),
                            fixed: None,
                            mode: Mode::Light,
                            column_marks: &marks,
                        },
                    );
                },
            );
            let drawn = state.drawn().expect("drawn");
            if drawn.where_marks.len() == 1 {
                exercised = true;
                let mut texts = Vec::new();
                fn collect(shape: &egui::Shape, out: &mut Vec<String>) {
                    match shape {
                        egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
                        egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, out)),
                        _ => {}
                    }
                }
                for c in &out.shapes {
                    collect(&c.shape, &mut texts);
                }
                let op_count = texts.iter().filter(|t| t.contains("> 10")).count();
                assert!(
                    op_count <= 1,
                    "width {band_w}: intervening operator painted {op_count} times: {texts:?}"
                );
            }
        }
        assert!(
            exercised,
            "width sweep must exercise the partial two-column resting chip case"
        );
    }

    #[test]
    fn clicking_inside_resting_chip_clause_places_caret_without_selecting_predicate() {
        use crate::column_mark::{ColumnMark, ColumnMarkIndex};

        let mut marks = ColumnMarkIndex::new();
        marks.insert(ColumnMark::from_storage("price", "DOUBLE"));

        let ctx = egui::Context::default();
        let band_rect =
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, FOOT_BAND_HEIGHT));
        let mut doc = ChartDoc::empty();
        doc.apply_grid_view(RowsView {
            condition: Some("price > 10".to_owned()),
            order: None,
        });
        let mut state = FootState::default();

        let run_frame = |ctx: &egui::Context,
                         doc: &mut ChartDoc,
                         state: &mut FootState,
                         events: Vec<egui::Event>| {
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(band_rect),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let _ = foot_band(
                        ui,
                        band_rect,
                        doc,
                        state,
                        FootBandInput {
                            counts: (10, 1),
                            fixed: None,
                            mode: Mode::Light,
                            column_marks: &marks,
                        },
                    );
                },
            );
        };

        // Frame 1: draw resting clause with `price` chip.
        run_frame(&ctx, &mut doc, &mut state, Vec::new());
        let drawn = state.drawn().expect("drawn").clone();
        assert_eq!(drawn.where_marks.len(), 1);
        let chip_right = drawn.where_marks[0].rect.right();
        // Click to the right of the chip over the trailing `" > 10"` literal.
        let click_pos = egui::pos2(chip_right + 42.0, drawn.where_rect.center().y);
        assert!(drawn.where_rect.contains(click_pos));

        // Frame 2 + 3: pointer down & up to click inside `" > 10"`.
        run_frame(
            &ctx,
            &mut doc,
            &mut state,
            vec![
                egui::Event::PointerMoved(click_pos),
                egui::Event::PointerButton {
                    pos: click_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        run_frame(
            &ctx,
            &mut doc,
            &mut state,
            vec![
                egui::Event::PointerMoved(click_pos),
                egui::Event::PointerButton {
                    pos: click_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        // Frame 4: TextEdit receives focus with collapsed caret from click.
        run_frame(&ctx, &mut doc, &mut state, Vec::new());
        // Frame 5: typing `"0"` appends to the literal rather than replacing the predicate.
        run_frame(
            &ctx,
            &mut doc,
            &mut state,
            vec![egui::Event::Text("0".to_owned())],
        );
        let (_, edited) = state.asking().expect("still editing where");
        assert!(
            edited.starts_with("price > "),
            "direct pointer click on literal must preserve predicate, got {edited:?}"
        );
        assert!(
            edited.contains("100") || edited.contains("010"),
            "typed digit must edit the literal in place, got {edited:?}"
        );

        // Label click path (`where` word) still selects the entire clause.
        let mut doc2 = ChartDoc::empty();
        doc2.apply_grid_view(RowsView {
            condition: Some("price > 10".to_owned()),
            order: None,
        });
        let mut state2 = FootState::default();
        let ctx2 = egui::Context::default();
        run_frame(&ctx2, &mut doc2, &mut state2, Vec::new());
        let label_center = state2.drawn().expect("drawn").where_word_rect.center();
        run_frame(
            &ctx2,
            &mut doc2,
            &mut state2,
            vec![
                egui::Event::PointerMoved(label_center),
                egui::Event::PointerButton {
                    pos: label_center,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        run_frame(
            &ctx2,
            &mut doc2,
            &mut state2,
            vec![
                egui::Event::PointerMoved(label_center),
                egui::Event::PointerButton {
                    pos: label_center,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        run_frame(&ctx2, &mut doc2, &mut state2, Vec::new());
        run_frame(
            &ctx2,
            &mut doc2,
            &mut state2,
            vec![egui::Event::Text("price < 5".to_owned())],
        );
        assert_eq!(
            state2.asking().map(|(_, t)| t),
            Some("price < 5"),
            "clicking the where label must keep whole-clause selection"
        );
    }

    #[test]
    fn plain_sort_direction_uses_storage_type_for_coordinates_and_booleans() {
        // Numeric latitude (Place colour kind, DOUBLE storage) sorts high to low,
        // never Z to A.
        assert_eq!(
            plain_sort_direction("", " DESC", Some("DOUBLE")),
            Some(" high to low")
        );
        assert_eq!(
            plain_sort_direction("  ", " ASC", Some("DECIMAL(18, 2)")),
            Some(" low to high")
        );
        assert_eq!(
            plain_sort_direction("", " DESC", Some("TIMESTAMP WITH TIME ZONE")),
            Some(" newest first")
        );
        assert_eq!(
            plain_sort_direction("", " ASC", Some("DATE")),
            Some(" oldest first")
        );
        assert_eq!(
            plain_sort_direction("", " DESC", Some("VARCHAR")),
            Some(" Z to A")
        );
        assert_eq!(
            plain_sort_direction("", " ASC", Some("VARCHAR")),
            Some(" A to Z")
        );
        // Prefixed expressions (such as `-price DESC`) stay verbatim so the
        // displayed words do not contradict the actual sort order.
        assert_eq!(plain_sort_direction("-", " DESC", Some("DOUBLE")), None);
        assert_eq!(plain_sort_direction("ABS(", ") DESC", Some("DOUBLE")), None);
        // Booleans and unknown/binary storage leave SQL direction as written.
        assert_eq!(plain_sort_direction("", " DESC", Some("BOOLEAN")), None);
        assert_eq!(plain_sort_direction("", " ASC", Some("BOOLEAN")), None);
        assert_eq!(plain_sort_direction("", " DESC", Some("BLOB")), None);
        assert_eq!(plain_sort_direction("", " DESC", None), None);
        // Compound expressions are untouched.
        assert_eq!(
            plain_sort_direction("", " DESC, mag ASC", Some("TIMESTAMP")),
            None
        );
    }

    #[test]
    fn clicking_substituted_sort_words_lands_at_end_of_sql_keyword() {
        let total = "time DESC".chars().count();
        let segments = vec![
            IdleSegment::Chip {
                rect: egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(40.0, 16.0)),
                name_rect: egui::Rect::from_min_max(egui::pos2(12.0, 0.0), egui::pos2(38.0, 16.0)),
                char_start: 0,
                char_end: 4,
            },
            IdleSegment::Substituted {
                rect: egui::Rect::from_min_max(egui::pos2(40.0, 0.0), egui::pos2(120.0, 16.0)),
                caret: total,
            },
        ];
        // Any click inside the substituted " newest first" lands at the end of
        // "time DESC", never at a mis-scaled character offset inside "DESC".
        assert_eq!(caret_from_idle_click(55.0, &segments, total), total);
        assert_eq!(caret_from_idle_click(115.0, &segments, total), total);
    }

    #[test]
    fn negated_sort_expression_keeps_sql_direction_verbatim() {
        use crate::column_mark::ColumnMark;

        let mut marks = ColumnMarkIndex::new();
        marks.insert(ColumnMark::from_storage("price", "DOUBLE"));

        let price_facts = crate::one_step::ColumnFacts {
            column: "price".to_owned(),
            label: None,
            leaf: "DOUBLE".to_owned(),
            storage: "DOUBLE".to_owned(),
            tile: None,
            because: String::new(),
            paired: None,
            coordinate: false,
            rows: 10,
            nulls: 0,
            invalid: 0,
            min: Some("1".to_owned()),
            max: Some("100".to_owned()),
            moments: None,
            distinct: 10,
            distinct_approximate: false,
            top_values: Vec::new(),
            temporal: None,
            title: None,
            icon: None,
            representation: crate::representation::Representation::default(),
            struct_path: Vec::new(),
        };

        let render_texts = |order: &str| -> Vec<String> {
            let ctx = egui::Context::default();
            let band_rect =
                egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, FOOT_BAND_HEIGHT));
            let mut doc = ChartDoc::empty();
            doc.set_column_facts(std::slice::from_ref(&price_facts));
            doc.apply_grid_view(RowsView {
                condition: None,
                order: Some(order.to_owned()),
            });
            let mut state = FootState::default();
            let out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(band_rect),
                    ..Default::default()
                },
                |ui| {
                    let _ = foot_band(
                        ui,
                        band_rect,
                        &mut doc,
                        &mut state,
                        FootBandInput {
                            counts: (10, 1),
                            fixed: None,
                            mode: Mode::Light,
                            column_marks: &marks,
                        },
                    );
                },
            );
            let mut texts = Vec::new();
            fn collect(shape: &egui::Shape, texts: &mut Vec<String>) {
                match shape {
                    egui::Shape::Text(t) => texts.push(t.galley.text().to_owned()),
                    egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, texts)),
                    _ => {}
                }
            }
            for c in &out.shapes {
                collect(&c.shape, &mut texts);
            }
            texts
        };

        // Positive control: bare numeric column with populated facts renders plain words.
        let bare_texts = render_texts("price DESC");
        assert!(
            bare_texts.iter().any(|t| t.contains("high to low")),
            "bare `price DESC` with DOUBLE facts must substitute `high to low`: {bare_texts:?}"
        );

        // Negated expression over the same DOUBLE facts keeps SQL `DESC` verbatim.
        let negated_texts = render_texts("-price DESC");
        assert!(
            negated_texts.iter().any(|t| t.contains("DESC")),
            "negated sort expression must keep SQL direction verbatim: {negated_texts:?}"
        );
        assert!(
            !negated_texts.iter().any(|t| t.contains("high to low")),
            "negated sort expression must not substitute plain high to low: {negated_texts:?}"
        );
    }
}
