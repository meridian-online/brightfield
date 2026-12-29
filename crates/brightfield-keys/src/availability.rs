//! What a command needs before it can act, and the sentence it says when one
//! of those inputs is missing.
//!
//! A verb declares its needs in the registry ([`VerbEntry::needs`]). The shell
//! describes what the window holds as a [`Situation`], and [`availability`]
//! reads one against the other. The palette and the menus both ask it, so a
//! command that cannot act says the same sentence wherever it is listed.

use crate::registry::{registry, VerbEntry};

/// One input a command needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// At least this many sources in the Protocol.
    Sources(u8),
    /// A selected column of this kind.
    Column(ColumnKind),
    /// Something of this kind selected, open or on the canvas.
    Selected(Selected),
    /// An edition or plan that grants the command.
    Grant(Grant),
    /// Something the window holds that is none of the above.
    Condition(Condition),
}

/// The kind of column a command acts on, in the workbench's field-type words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnKind {
    /// A column of whichever kind.
    Any,
    /// A number that measures.
    Quantitative,
    /// A category.
    Categorical,
    /// A date or a time.
    Temporal,
    /// True or false.
    Boolean,
}

/// What a command needs selected, open or on the canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selected {
    /// A Protocol is open: the window is past the front door.
    Protocol,
    /// The Protocol's graph is on the canvas.
    Graph,
    /// A chart is on the canvas.
    Chart,
    /// A table whose rows the grid shows.
    Rows,
    /// A table or view is the node in focus, or a chart that reads one.
    NodeRows,
    /// The grid's cursor is on a cell.
    GridCell,
    /// An asset is selected on the spine.
    Asset,
    /// The selected asset's step can be removed.
    Step,
    /// The model is open.
    Model,
    /// A table is selected in the model.
    ModelTable,
    /// A join is selected in the model.
    ModelJoin,
    /// The grid in front draws a table's rows, and not the graph or a
    /// table's columns.
    GridRows,
    /// A column of the grid in front: the cursor's, or the one whose header
    /// the command starts from.
    GridColumn,
}

/// An edition or plan that grants a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grant {
    /// The full edition of Brightfield.
    FullEdition,
}

/// Something the window holds that a command depends on and that is neither a
/// count of sources, a column, a selection nor a grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Condition {
    /// The chart holds a selection.
    SelectionHeld,
    /// A column was kept from the shelf since the last Save.
    EditToTakeBack,
    /// A change is not saved yet.
    UnsavedWork,
    /// The window holds a Protocol that Run acts on: one made from a data file
    /// or a folder, one whose panels it holds as tiles, or the one the model
    /// pane is over. A chart spec and a shipped start are neither.
    ProtocolToRun,
    /// The YAML editor holds changes its file does not.
    EditorChanges,
    /// The Protocol is a folder on disk, as one opened or made is. A chart
    /// spec, and a start that ships as a graph alone, have no folder.
    ProtocolFolder,
    /// The Protocol is trusted.
    Trusted,
    /// The Protocol is one Brightfield made, which sources can be added to
    /// and which can be renamed.
    TakesSources,
    /// A data file is open and can be read again.
    FileToReload,
    /// The chart's shelf is drawn.
    ShelfDrawn,
    /// No run of the Protocol is under way.
    NotRunning,
    /// Run can hand each step the secrets it reads: false only where the run
    /// hands `arc` none and a step that would run reads a secret (supplied or
    /// not).
    SecretsSupplied,
    /// The rows of the table or view in focus can be read: it is the table
    /// the window holds, or the Protocol has a folder whose run holds them or
    /// a preview of it can make them. A data file opened and not yet saved
    /// has no folder for that run.
    RowsReachable,
    /// The window holds a Protocol of the analyst's own, made from a data file
    /// or a folder, which a Save records a step into.
    ProtocolSource,
    /// The grid's column ([`Selected::GridColumn`]) has missing values.
    ColumnHasNulls,
    /// No `where` or `order by` is applied to the grid and not recorded, so
    /// the grid's rows are the table's as recorded.
    ViewRecorded,
    /// The table in front has been loaded or run, so its rows can be read.
    LoadedTable,
    /// The Protocol holds a table other than the one in front.
    AnotherTable,
    /// The Protocol holds a table other than the one in front that shares a
    /// column's name with it.
    AnotherTableSharingAColumn,
    /// The open places are drawn above the spine: the Protocol's panel tiles
    /// do not hold the canvas.
    PlacesShown,
    /// Chart can put the chart of the node in focus on the canvas: neither the
    /// model nor a Protocol's panel tiles hold the window, or the chart is the
    /// one the window already holds over its table.
    ChartOpens,
    /// New chart can start a draft over the node in focus: neither the model
    /// nor a Protocol's panel tiles hold the window.
    DraftOpens,
    /// The canvas holds a chart a rename names anew: a new chart not saved
    /// yet, or a chart or dashboard saved in the Protocol's own folder, other
    /// than the dashboard of the table the Protocol opened as.
    ChartToRename,
    /// The canvas holds a chart saved in the Protocol's own `charts/` folder,
    /// which a dashboard can name.
    ChartToPlace,
    /// Split would change the canvas: it holds a chart and the rows it reads
    /// as a pair, opened or ready to open, or a table's grid with a chart
    /// that reads it, or a live chart opened from its spec alone.
    CanvasSplits,
    /// A row of the table the grid is on carries a mark, or marked rows are
    /// shown alone.
    RowsMarked,
    /// The table or view in focus has rows from the Protocol's last run.
    NodeRun,
    /// The table or view in focus fits in one Excel worksheet alongside its
    /// header row (at most 1,048,575 data rows).
    RowsFitASheet,
    /// The Protocol holds a bound report whose latest run succeeded and can export as PDF.
    ReportToExport,
    /// The open Protocol holds a `tests.yaml` file in a trusted folder that can run `arc test`.
    ProtocolTests,
    /// The grid's `where` field is not held read-only by an already-recorded
    /// condition alongside a pending `order by`.
    WhereEditable,
    /// The window holds a trusted, writable Protocol (a data-file or folder
    /// Protocol Brightfield made, or a trusted manifest-opened Protocol folder)
    /// that a step can be recorded into or edited in.
    EditableProtocol,
    /// The window holds at least one uncommitted exploratory move (filter,
    /// sort, summary/kept step, or chart tweak) that `Step back` can peel off
    /// without touching the saved Protocol.
    ExploratoryMove,
    /// The open model holds at least two materialised datasets that can be
    /// joined.
    TwoModelTables,
    /// The Graph canvas filter header is drawn (Protocol graph visible on the
    /// canvas, not the Steps sheet).
    GraphFilterDrawn,
}

impl Need {
    /// The sentence a command says when this need is unmet and it declares no
    /// sentence of its own. `{command}` stands for the command's label.
    #[must_use]
    pub const fn default_sentence(self) -> &'static str {
        match self {
            Need::Sources(2) => {
                "{command} needs two sources. Add another source first."
            }
            Need::Sources(_) => {
                "{command} needs more sources. Add another source first."
            }
            Need::Column(ColumnKind::Any) => {
                "{command} needs a column. Open Columns in the inspector on the right and pick one."
            }
            Need::Column(ColumnKind::Quantitative) => {
                "{command} needs a number column. Open Columns in the inspector on the right and pick one."
            }
            Need::Column(ColumnKind::Categorical) => {
                "{command} needs a text or category column. Open Columns in the inspector on the right and pick one."
            }
            Need::Column(ColumnKind::Temporal) => {
                "{command} needs a date or time column. Open Columns in the inspector on the right and pick one."
            }
            Need::Column(ColumnKind::Boolean) => {
                "{command} needs a true/false column. Open Columns in the inspector on the right and pick one."
            }
            Need::Selected(Selected::Protocol) => {
                "{command} needs a Protocol. Open one first."
            }
            Need::Selected(Selected::Graph) => {
                "{command} needs the Protocol's graph. Open the graph first."
            }
            Need::Selected(Selected::Chart) => {
                "{command} needs a chart. Open a chart first."
            }
            Need::Selected(Selected::Rows) => {
                "{command} needs a table's rows. Open a table in the grid first."
            }
            Need::Selected(Selected::NodeRows) => {
                "{command} needs a table or view. Select one in the sidebar first."
            }
            Need::Selected(Selected::GridCell) => {
                "{command} needs a cell. Select a cell in the grid first."
            }
            Need::Selected(Selected::Asset) => {
                "Select a table or step in the sidebar first."
            }
            Need::Selected(Selected::Step) => {
                "Select a removable step in the sidebar first."
            }
            Need::Selected(Selected::Model) => {
                "{command} needs the model. Open the model first."
            }
            Need::Selected(Selected::ModelTable) => {
                "Select a table in the model first."
            }
            Need::Selected(Selected::ModelJoin) => {
                "Select a join in the model first."
            }
            Need::Selected(Selected::GridRows) => {
                "{command} needs a table's rows. Open a table in the grid first."
            }
            Need::Selected(Selected::GridColumn) => {
                "{command} needs a column. Select a cell in the column, or start from the column's header."
            }
            Need::Grant(Grant::FullEdition) => {
                "{command} needs Brightfield Studio."
            }
            Need::Condition(Condition::SelectionHeld) => {
                "{command} needs a selection. Drag across the chart to select part of it first."
            }
            Need::Condition(Condition::EditToTakeBack) => {
                "Nothing to undo: no column has been changed in the chart shelf since the last save."
            }
            Need::Condition(Condition::UnsavedWork) => {
                "Nothing to save: every change is saved."
            }
            Need::Condition(Condition::ProtocolToRun) => {
                "{command} needs a Protocol. Open one, or open a data file or a folder."
            }
            Need::Condition(Condition::EditorChanges) => {
                "Nothing to save in the editor: its text matches the file."
            }
            Need::Condition(Condition::ProtocolFolder) => {
                "{command} needs a Protocol kept in a folder. Open a Protocol folder first."
            }
            Need::Condition(Condition::Trusted) => {
                "{command} needs a trusted Protocol. Trust this Protocol in the banner over the canvas."
            }
            Need::Condition(Condition::TakesSources) => {
                "You can only add sources to a Protocol made in Brightfield. Open a file on its own to start a new Protocol."
            }
            Need::Condition(Condition::FileToReload) => {
                "{command} needs a data file. Open one first."
            }
            Need::Condition(Condition::ShelfDrawn) => {
                "{command} needs the chart shelf, and this chart shows none."
            }
            Need::Condition(Condition::NotRunning) => {
                "Wait for the current run to finish."
            }
            Need::Condition(Condition::SecretsSupplied) => {
                "{command} needs the secrets this Protocol's steps read."
            }
            Need::Condition(Condition::RowsReachable) => {
                "Save the Protocol to view rows for this step."
            }
            Need::Condition(Condition::ProtocolSource) => {
                "{command} needs a Protocol of your own. Open a data file or a folder."
            }
            Need::Condition(Condition::ColumnHasNulls) => {
                "{command} needs a column with missing values, and this column has none."
            }
            Need::Condition(Condition::ViewRecorded) => {
                "Save or clear your filter and sort first."
            }
            Need::Condition(Condition::LoadedTable) => {
                "{command} needs a table that has been loaded. Run the Protocol first."
            }
            Need::Condition(Condition::AnotherTable) => {
                "{command} needs a second table in the Protocol. Add one first."
            }
            Need::Condition(Condition::AnotherTableSharingAColumn) => {
                "{command} needs a second table that shares a column name with this one."
            }
            Need::Condition(Condition::PlacesShown) => {
                "{command} works on the list of open places in the sidebar, which the Protocol gallery does not show."
            }
            Need::Condition(Condition::ChartToRename) => {
                "{command} needs a new or saved chart. Open one first."
            }
            Need::Condition(Condition::ChartToPlace) => {
                "{command} needs a saved chart. Save this chart, or open a saved one."
            }
            Need::Condition(Condition::ChartOpens) => {
                "{command} needs one of the Protocol's own tables. The model and the Protocol gallery open no other chart."
            }
            Need::Condition(Condition::DraftOpens) => {
                "{command} needs one of the Protocol's own tables. The model and the Protocol gallery start no new chart."
            }
            Need::Condition(Condition::CanvasSplits) => {
                "{command} needs a chart and the table it reads. Open a chart of a table first."
            }
            Need::Condition(Condition::NodeRun) => {
                "Run the Protocol to save its rows."
            }
            Need::Condition(Condition::RowsFitASheet) => {
                "This table has more rows than an Excel sheet holds; save it as CSV."
            }
            Need::Condition(Condition::ReportToExport) => {
                "This Protocol has no report file."
            }
            Need::Condition(Condition::ProtocolTests) => {
                "This Protocol has no tests.yaml file."
            }
            Need::Condition(Condition::WhereEditable) => {
                "Save or clear the sort before changing this filter."
            }
            Need::Condition(Condition::ExploratoryMove) => {
                "Nothing to step back from: there is no unsaved filter, sort, step or chart change."
            }
            Need::Condition(Condition::EditableProtocol) => {
                "{command} needs a Protocol you can edit. Open a data file or a trusted Protocol folder."
            }
            Need::Condition(Condition::TwoModelTables) => {
                "{command} needs at least two loaded tables in the model."
            }
            Need::Condition(Condition::RowsMarked) => {
                "No row of this table is marked. Mark one first."
            }
            Need::Condition(Condition::GraphFilterDrawn) => {
                "{command} needs the Protocol graph on the canvas. Close the Steps sheet or open the graph first."
            }
        }
    }
}

/// One declared need, with the sentence the command says when it is unmet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Requirement {
    /// The input needed.
    pub need: Need,
    /// The sentence said without it. `{command}` stands for the command's
    /// label.
    pub missing: &'static str,
}

impl Requirement {
    /// A need with a sentence of the command's own.
    #[must_use]
    pub const fn new(need: Need, missing: &'static str) -> Self {
        Self { need, missing }
    }

    /// A need with its default sentence ([`Need::default_sentence`]).
    #[must_use]
    pub const fn of(need: Need) -> Self {
        Self {
            need,
            missing: need.default_sentence(),
        }
    }

    /// The sentence with `{command}` replaced by `label`.
    #[must_use]
    pub fn sentence(&self, label: &str) -> String {
        self.missing.replace("{command}", label)
    }
}

/// What the window knows of the grid cursor's column that helps the palette
/// raise fitting operations on an empty query.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CursorColumn {
    /// Missing values in the cursor's column.
    pub missing: u64,
    /// Whether FineType's plain-castable detected type differs from the
    /// column's stored SQL type.
    pub detected_type_differs: bool,
}

impl CursorColumn {
    /// Whether the column has missing values.
    #[must_use]
    pub const fn has_missing(&self) -> bool {
        self.missing > 0
    }

    /// Whether the detected type differs from the column's stored type.
    #[must_use]
    pub const fn detected_type_differs(&self) -> bool {
        self.detected_type_differs
    }
}

/// What the window holds, as far as a command's needs can ask.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Situation {
    /// How many sources the Protocol has.
    pub sources: usize,
    /// What is selected, open or on the canvas.
    pub selected: Vec<Selected>,
    /// The kind of the selected column, if one is selected.
    pub column: Option<ColumnKind>,
    /// The grants the running edition holds.
    pub grants: Vec<Grant>,
    /// The conditions that hold.
    pub conditions: Vec<Condition>,
    /// What the window says in its own words for a need it does not meet, in
    /// place of the sentence the command declares: a step's preview, whose
    /// table has not been loaded, says how to load it.
    pub instead: Vec<(Need, String)>,
    /// Facts about the grid cursor's column when the grid's rows are in front
    /// and profiled, used to raise fitting operations on an empty palette query.
    pub cursor_column: Option<CursorColumn>,
}

impl Situation {
    /// A situation in which each of `needs` is met and nothing else is held.
    #[must_use]
    pub fn meeting(needs: &[Requirement]) -> Self {
        let mut situation = Self::default();
        for requirement in needs {
            match requirement.need {
                Need::Sources(count) => {
                    situation.sources = situation.sources.max(usize::from(count));
                }
                Need::Column(kind) => situation.column = Some(kind),
                Need::Selected(selected) => situation.selected.push(selected),
                Need::Grant(grant) => situation.grants.push(grant),
                Need::Condition(condition) => situation.conditions.push(condition),
            }
        }
        situation
    }

    /// Whether `need` is met here. A need for a column of any kind is met by a
    /// column of whichever kind; a typed need only by that kind.
    #[must_use]
    pub fn meets(&self, need: Need) -> bool {
        match need {
            Need::Sources(count) => self.sources >= usize::from(count),
            Need::Column(ColumnKind::Any) => self.column.is_some(),
            Need::Column(kind) => self.column == Some(kind),
            Need::Selected(selected) => self.selected.contains(&selected),
            Need::Grant(grant) => self.grants.contains(&grant),
            Need::Condition(condition) => self.conditions.contains(&condition),
        }
    }
}

/// Whether a command can act, and what it says when it cannot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Availability {
    /// Each declared need is met.
    Available,
    /// A need is unmet; the sentence names the first one.
    Missing(String),
}

impl Availability {
    /// Whether the command can act.
    #[must_use]
    pub fn is_available(&self) -> bool {
        matches!(self, Availability::Available)
    }

    /// The sentence said when the command cannot act.
    #[must_use]
    pub fn missing(&self) -> Option<&str> {
        match self {
            Availability::Available => None,
            Availability::Missing(sentence) => Some(sentence),
        }
    }
}

/// Read a verb's declared needs against what the window holds. The needs are
/// read in the order declared, and the first unmet one's sentence is the one
/// said: the window's own words for it when it has some
/// ([`Situation::instead`]), and the verb's otherwise.
#[must_use]
pub fn availability(verb: &VerbEntry, situation: &Situation) -> Availability {
    availability_named(verb, verb.label, situation)
}

/// Like [`availability`], naming the command as `label` in the sentence when
/// a need is unmet.
#[must_use]
pub fn availability_named(verb: &VerbEntry, label: &str, situation: &Situation) -> Availability {
    verb.needs
        .iter()
        .find(|requirement| !situation.meets(requirement.need))
        .map_or(Availability::Available, |requirement| {
            let own = situation
                .instead
                .iter()
                .find(|(need, _)| *need == requirement.need)
                .map(|(_, words)| words.replace("{command}", label));
            Availability::Missing(own.unwrap_or_else(|| requirement.sentence(label)))
        })
}

/// The sentence the verb named `longname` declares for `need`, with its label
/// filled in. `None` when the registry has no such verb or the verb does not
/// declare that need, so a handler refusing for an undeclared reason has no
/// sentence to say.
#[must_use]
pub fn sentence(longname: &str, need: Need) -> Option<String> {
    let reg = registry();
    let verb = reg.iter().find(|v| v.longname == longname)?;
    sentence_for(verb, verb.label, need)
}

/// Like [`sentence`], naming the command as `label` in the sentence.
#[must_use]
pub fn sentence_named(longname: &str, label: &str, need: Need) -> Option<String> {
    let reg = registry();
    let verb = reg.iter().find(|v| v.longname == longname)?;
    sentence_for(verb, label, need)
}

fn sentence_for(verb: &VerbEntry, label: &str, need: Need) -> Option<String> {
    verb.needs
        .iter()
        .find(|requirement| requirement.need == need)
        .map(|requirement| requirement.sentence(label))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verb(longname: &str) -> VerbEntry {
        registry()
            .into_iter()
            .find(|v| v.longname == longname)
            .unwrap_or_else(|| panic!("{longname} is in the registry"))
    }

    /// A verb that declares one need, for the needs no registry verb declares
    /// yet.
    fn needing(need: Need) -> VerbEntry {
        let needs: &'static [Requirement] = Box::leak(Box::new([Requirement::of(need)]));
        VerbEntry {
            label: "Map",
            needs,
            ..verb("open")
        }
    }

    /// The variant after `kind` as the enum lists them, and `None` after the last. The match
    /// names every variant, so a variant added to the enum does not compile until it is given a
    /// place here, and [`every_need`] then reads its sentence.
    fn next_column(kind: ColumnKind) -> Option<ColumnKind> {
        match kind {
            ColumnKind::Any => Some(ColumnKind::Quantitative),
            ColumnKind::Quantitative => Some(ColumnKind::Categorical),
            ColumnKind::Categorical => Some(ColumnKind::Temporal),
            ColumnKind::Temporal => Some(ColumnKind::Boolean),
            ColumnKind::Boolean => None,
        }
    }

    /// As [`next_column`], for what a command needs selected.
    fn next_selected(selected: Selected) -> Option<Selected> {
        match selected {
            Selected::Protocol => Some(Selected::Graph),
            Selected::Graph => Some(Selected::Chart),
            Selected::Chart => Some(Selected::Rows),
            Selected::Rows => Some(Selected::NodeRows),
            Selected::NodeRows => Some(Selected::GridCell),
            Selected::GridCell => Some(Selected::Asset),
            Selected::Asset => Some(Selected::Step),
            Selected::Step => Some(Selected::Model),
            Selected::Model => Some(Selected::ModelTable),
            Selected::ModelTable => Some(Selected::ModelJoin),
            Selected::ModelJoin => Some(Selected::GridRows),
            Selected::GridRows => Some(Selected::GridColumn),
            Selected::GridColumn => None,
        }
    }

    /// As [`next_column`], for an edition's grants.
    fn next_grant(grant: Grant) -> Option<Grant> {
        match grant {
            Grant::FullEdition => None,
        }
    }

    /// As [`next_column`], for the conditions.
    fn next_condition(condition: Condition) -> Option<Condition> {
        match condition {
            Condition::SelectionHeld => Some(Condition::EditToTakeBack),
            Condition::EditToTakeBack => Some(Condition::UnsavedWork),
            Condition::UnsavedWork => Some(Condition::ProtocolToRun),
            Condition::ProtocolToRun => Some(Condition::EditorChanges),
            Condition::EditorChanges => Some(Condition::ProtocolFolder),
            Condition::ProtocolFolder => Some(Condition::Trusted),
            Condition::Trusted => Some(Condition::TakesSources),
            Condition::TakesSources => Some(Condition::FileToReload),
            Condition::FileToReload => Some(Condition::ShelfDrawn),
            Condition::ShelfDrawn => Some(Condition::NotRunning),
            Condition::NotRunning => Some(Condition::SecretsSupplied),
            Condition::SecretsSupplied => Some(Condition::RowsReachable),
            Condition::RowsReachable => Some(Condition::ProtocolSource),
            Condition::ProtocolSource => Some(Condition::ColumnHasNulls),
            Condition::ColumnHasNulls => Some(Condition::ViewRecorded),
            Condition::ViewRecorded => Some(Condition::LoadedTable),
            Condition::LoadedTable => Some(Condition::AnotherTable),
            Condition::AnotherTable => Some(Condition::AnotherTableSharingAColumn),
            Condition::AnotherTableSharingAColumn => Some(Condition::PlacesShown),
            Condition::PlacesShown => Some(Condition::ChartOpens),
            Condition::ChartOpens => Some(Condition::DraftOpens),
            Condition::DraftOpens => Some(Condition::ChartToRename),
            Condition::ChartToRename => Some(Condition::ChartToPlace),
            Condition::ChartToPlace => Some(Condition::CanvasSplits),
            Condition::CanvasSplits => Some(Condition::NodeRun),
            Condition::NodeRun => Some(Condition::RowsFitASheet),
            Condition::RowsFitASheet => Some(Condition::ReportToExport),
            Condition::ReportToExport => Some(Condition::ProtocolTests),
            Condition::ProtocolTests => Some(Condition::WhereEditable),
            Condition::WhereEditable => Some(Condition::EditableProtocol),
            Condition::EditableProtocol => Some(Condition::ExploratoryMove),
            Condition::ExploratoryMove => Some(Condition::TwoModelTables),
            Condition::TwoModelTables => Some(Condition::GraphFilterDrawn),
            Condition::GraphFilterDrawn => Some(Condition::RowsMarked),
            Condition::RowsMarked => None,
        }
    }

    /// Every need a command can declare: each count of sources that has a sentence of its own,
    /// and every variant of each enum, walked from its first.
    fn every_need() -> Vec<Need> {
        let mut needs = vec![Need::Sources(1), Need::Sources(2), Need::Sources(3)];
        needs.extend(
            std::iter::successors(Some(ColumnKind::Any), |k| next_column(*k)).map(Need::Column),
        );
        needs.extend(
            std::iter::successors(Some(Selected::Protocol), |s| next_selected(*s))
                .map(Need::Selected),
        );
        needs.extend(
            std::iter::successors(Some(Grant::FullEdition), |g| next_grant(*g)).map(Need::Grant),
        );
        needs.extend(
            std::iter::successors(Some(Condition::SelectionHeld), |c| next_condition(*c))
                .map(Need::Condition),
        );
        needs
    }

    /// A refusal names what the window shows (the sidebar, a table, a step, a filter, a sort, a
    /// chart) and is a whole sentence, with the command's label or a capital first.
    #[test]
    fn default_sentences_use_plain_ui_nouns() {
        const BANNED: &[&str] = &[
            "Outline's cursor",
            "on the spine",
            "spine",
            "band over its canvas",
            "node",
            "asset",
            "panel",
            "where and order by",
            "where condition",
            "order by",
            "quantitative",
            "categorical",
            "materialis",
            "right rail",
            "\u{2014}",
            "\u{2013}",
        ];
        let needs = every_need();
        assert_eq!(needs.len(), 3 + 5 + 13 + 1 + 35, "a need is walked once");
        for need in needs {
            let sentence = need.default_sentence();
            for banned in BANNED {
                assert!(
                    !sentence.contains(banned),
                    "{need:?} says {banned:?}: {sentence}"
                );
            }
            assert!(
                sentence.ends_with('.'),
                "{need:?} is no sentence: {sentence}"
            );
            assert!(
                sentence.starts_with("{command}")
                    || sentence.chars().next().is_some_and(char::is_uppercase),
                "{need:?} starts in lowercase: {sentence}"
            );
        }
    }

    #[test]
    fn a_command_with_no_needs_is_available_on_the_front_door() {
        assert!(verb("open").needs.is_empty());
        assert!(availability(&verb("open"), &Situation::default()).is_available());
    }

    /// The editor's save and the Protocol's wait on different work: changes in
    /// the editor's text, and any change the window holds unsaved.
    #[test]
    fn the_editors_save_waits_on_the_editor_and_the_protocols_on_unsaved_work() {
        let s = Situation {
            conditions: vec![Condition::UnsavedWork, Condition::Trusted],
            ..Situation::default()
        };
        assert_eq!(
            availability(&verb("save-protocol"), &s),
            Availability::Available
        );
        assert_eq!(
            availability(&verb("save-spec"), &s),
            Availability::Missing(
                "Nothing to save in the editor: its text matches the file.".into()
            )
        );
        let s = Situation {
            conditions: vec![Condition::EditorChanges],
            ..Situation::default()
        };
        assert_eq!(
            availability(&verb("save-spec"), &s),
            Availability::Available
        );
        assert!(!availability(&verb("save-protocol"), &s).is_available());
    }

    #[test]
    fn the_first_missing_need_says_its_sentence() {
        // Nothing held: Run's first need, a Protocol to act on.
        assert_eq!(
            availability(&verb("run-protocol"), &Situation::default()),
            Availability::Missing(
                "Run needs a Protocol. Open one, or open a data file or a folder.".into()
            )
        );
        // That one held: its second.
        let s = Situation {
            conditions: vec![Condition::ProtocolToRun],
            ..Situation::default()
        };
        assert_eq!(
            availability(&verb("run-protocol"), &s),
            Availability::Missing(
                "Run needs a trusted Protocol. Trust this Protocol in the banner over the canvas."
                    .into()
            )
        );
        // Both held, and no run under way: it can act.
        let s = Situation {
            conditions: vec![
                Condition::ProtocolToRun,
                Condition::Trusted,
                Condition::NotRunning,
                Condition::SecretsSupplied,
            ],
            ..Situation::default()
        };
        assert_eq!(
            availability(&verb("run-protocol"), &s),
            Availability::Available
        );
    }

    /// A second Run while one is under way would start a run over the one still writing its
    /// record, so Run says it is waiting instead.
    #[test]
    fn run_waits_for_the_run_in_progress() {
        let s = Situation {
            conditions: vec![Condition::ProtocolToRun, Condition::Trusted],
            ..Situation::default()
        };
        assert_eq!(
            availability(&verb("run-protocol"), &s),
            Availability::Missing("The Protocol is running. Wait for the run to finish.".into())
        );
    }

    #[test]
    fn a_typed_column_need_is_met_only_by_that_kind() {
        let typed = needing(Need::Column(ColumnKind::Quantitative));
        let holding = |column| Situation {
            column,
            ..Situation::default()
        };
        assert_eq!(
            availability(&typed, &holding(None)),
            Availability::Missing(
                "Map needs a number column. Open Columns in the inspector on the right and pick \
                 one."
                    .into()
            )
        );
        for other in [ColumnKind::Any, ColumnKind::Categorical] {
            assert!(!availability(&typed, &holding(Some(other))).is_available());
        }
        assert!(availability(&typed, &holding(Some(ColumnKind::Quantitative))).is_available());
        // A need for any column is met by a column of whichever kind, and by
        // no column at all it is not.
        let any = needing(Need::Column(ColumnKind::Any));
        assert!(!availability(&any, &holding(None)).is_available());
        for kind in [
            ColumnKind::Any,
            ColumnKind::Quantitative,
            ColumnKind::Categorical,
            ColumnKind::Temporal,
            ColumnKind::Boolean,
        ] {
            assert!(availability(&any, &holding(Some(kind))).is_available());
        }
    }

    #[test]
    fn a_sources_need_counts_at_least() {
        let joins = verb("organise-joins");
        let with = |sources| Situation {
            sources,
            ..Situation::default()
        };
        for unmet in [0, 1] {
            assert_eq!(
                availability(&joins, &with(unmet)),
                Availability::Missing(
                    "Organise joins needs two or more sources. Add another source first.".into()
                )
            );
        }
        for met in [2, 3] {
            assert!(availability(&joins, &with(met)).is_available());
        }
    }

    #[test]
    fn a_grant_need_is_met_by_the_edition_that_holds_it() {
        let granted = needing(Need::Grant(Grant::FullEdition));
        assert_eq!(
            availability(&granted, &Situation::default()),
            Availability::Missing("Map needs Brightfield Studio.".into())
        );
        let full = Situation {
            grants: vec![Grant::FullEdition],
            ..Situation::default()
        };
        assert!(availability(&granted, &full).is_available());
    }

    #[test]
    fn meeting_meets_every_listed_need() {
        let mut declaring = 0;
        for v in registry() {
            let met = Situation::meeting(v.needs);
            assert!(
                availability(&v, &met).is_available(),
                "{} is unavailable where its needs are met",
                v.longname
            );
            // And each need is one the verb waits on: with nothing held, the
            // verb says its first need's sentence.
            if let Some(first) = v.needs.first() {
                declaring += 1;
                assert_eq!(
                    availability(&v, &Situation::default()),
                    Availability::Missing(first.sentence(v.label)),
                    "{}",
                    v.longname
                );
            }
        }
        assert!(declaring > 0, "no verb declares a need");
    }

    #[test]
    fn sentence_fills_in_the_label() {
        assert_eq!(
            sentence("organise-joins", Need::Sources(2)).as_deref(),
            Some("Organise joins needs two or more sources. Add another source first.")
        );
        assert_eq!(
            sentence("zoom-in", Need::Selected(Selected::Chart)).as_deref(),
            Some("Zoom in needs a chart. Open a chart first.")
        );
        // A need the verb does not declare, and a verb the registry lacks.
        assert_eq!(sentence("zoom-in", Need::Sources(2)), None);
        assert_eq!(
            sentence("no-such-verb", Need::Selected(Selected::Chart)),
            None
        );
        assert_eq!(
            sentence_named(
                "derive-column",
                "Add a calculated column",
                Need::Condition(Condition::ProtocolSource),
            )
            .as_deref(),
            Some("Add a calculated column needs a Protocol of your own. Open a data file or a folder.")
        );
        assert_eq!(
            availability_named(
                &verb("derive-column"),
                "Add a calculated column",
                &Situation::default(),
            ),
            Availability::Missing(
                "Add a calculated column needs a Protocol of your own. Open a data file or a folder."
                    .into()
            )
        );
    }

    #[test]
    fn cursor_column_reports_missing_and_type_difference() {
        let clean = CursorColumn::default();
        assert!(!clean.has_missing());
        assert!(!clean.detected_type_differs());

        let with_nulls = CursorColumn {
            missing: 3,
            detected_type_differs: false,
        };
        assert!(with_nulls.has_missing());
        assert!(!with_nulls.detected_type_differs());

        let differs = CursorColumn {
            missing: 0,
            detected_type_differs: true,
        };
        assert!(!differs.has_missing());
        assert!(differs.detected_type_differs());
    }

    #[test]
    fn add_join_needs_model_and_two_model_tables() {
        let add_join = verb("add-join");
        let two_tables_no_selection = Situation {
            selected: vec![Selected::Model],
            conditions: vec![Condition::TwoModelTables],
            ..Situation::default()
        };
        assert_eq!(
            availability(&add_join, &two_tables_no_selection),
            Availability::Available
        );

        let one_table = Situation {
            selected: vec![Selected::Model],
            conditions: Vec::new(),
            ..Situation::default()
        };
        assert_eq!(
            availability(&add_join, &one_table),
            Availability::Missing("Add join needs at least two loaded tables in the model.".into())
        );
    }
}
