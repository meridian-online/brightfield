//! Brightfield's side of each of arc's operations: one slot per operation.
//!
//! arc holds the catalogue: what an operation reads, the values it takes and
//! the SQL it writes ([`crate::operation`]). What arc cannot say is how an
//! operation is asked for in a window, and that differs by operation. Hiding a
//! column asks nothing; renaming one is typed in its header; a summary wants a
//! small form. So each operation has an [`OperationUi`] of its own, in a file
//! of its own under this module, which says:
//!
//! - where it starts ([`Start`]): the grid's cursor, a part of a column's
//!   header, the spine, a field of the grid's foot row, or the sources browser;
//! - the verb that starts it, whose entry in the key registry declares what
//!   the window must hold for it to start, read by [`open::availability`];
//! - the draft it starts as ([`OperationUi::begin`]), its values already filled
//!   from what Brightfield knows of the column;
//! - whether it is kept at once or on Enter ([`Keeps`]);
//! - how it asks: a field in place on the header ([`InPlace`]), a form in the
//!   inspector's Operation section, or neither;
//! - how its step is named ([`NameRule`]).
//!
//! [`OPERATIONS`] lists the slots in the order arc lists its operations, one
//! for each operation arc holds (`every_operation_arc_holds_has_one_slot`). A
//! slot answers `None` until its operation is built. The
//! shared code reads a slot and decides nothing about how an operation asks.
//!
//! A [`Draft`] is an operation being made: the table it is on, the other tables
//! it reads by role, and its values as text. [`Draft::request`] is what arc is
//! asked to record, so a draft holds nothing arc does not take
//! (`each_built_operations_draft_names_only_what_arc_describes`).

use brightfield_ossie::Model;
use brightfield_protocol::silver::FinetypeTransforms;

use crate::grid_foot::FootField;
use crate::one_step::ColumnFacts;
use crate::operation::{OperationDescription, StepRequest};

pub mod append_rows;
pub mod apply_model;
pub mod buffer_geometry;
pub mod build_features;
pub mod cast_column;
pub mod classify_neighbours;
pub mod classify_text;
pub mod cluster_rows;
pub mod cluster_values;
pub mod compare_tables;
pub mod correlate_columns;
pub mod dedupe_rows;
pub mod derive_column;
pub mod draft;
pub mod embed_text;
pub mod encode_column;
pub mod evaluate_model;
pub mod expand_rows;
pub mod fill_nulls;
pub mod fill_rows;
pub mod filter_rows;
pub mod find_itemsets;
pub mod find_outliers;
pub mod find_similar;
pub mod fit_regression;
pub(crate) mod form;
pub mod generate_rows;
pub mod geocode_address;
pub mod grid_cell;
pub mod group_matches;
pub mod header;
pub mod hide_column;
pub mod join_fuzzy;
pub mod join_positional;
pub mod join_range;
pub mod join_spatial;
pub mod join_tables;
pub mod limit_rows;
pub mod list_files;
pub mod make_geometry;
pub mod manage_ddl;
pub mod map_schema;
pub mod map_shapes;
pub mod measure_geometry;
pub mod merge_tables;
pub mod normalise_table;
pub mod number_rows;
pub mod open;
pub mod overlay_geometry;
pub mod parse_address;
pub mod parse_xml;
pub mod patch_rows;
pub mod pick_survivor;
pub mod pivot_table;
pub mod promote_headers;
pub mod read_columnar;
pub mod read_delimited;
pub mod read_elements;
pub mod read_file;
pub mod read_google_sheet;
pub mod read_html_table;
pub mod read_log;
pub mod read_ods;
pub mod read_xml;
pub mod read_yaml;
pub mod reads;
pub mod rename_column;
pub mod reorder_columns;
pub mod resample_series;
pub mod rollup_rows;
pub mod route_network;
pub mod sample_rows;
pub mod scale_column;
mod scan;
pub mod search_text;
pub mod set_column_metadata;
pub mod set_operation;
pub mod sort_rows;
pub mod split_column;
pub mod split_table;
pub mod summarise_rows;
pub mod test_counts;
pub mod test_geometry_relation;
pub mod test_groups;
pub mod test_means;
pub mod tokenise_text;
pub mod train_linear_model;
pub mod train_text_classifier;
pub mod transform_geometry;
pub mod transpose_table;
pub mod unpivot_table;
pub mod walk_graph;
pub mod window_column;
pub mod write_columnar;
pub mod write_delimited;
pub mod write_feed;
pub mod write_file;
pub mod write_html_table;
pub mod write_json;
pub mod write_map;
pub mod write_xlsx;
pub mod write_xml;

pub use reads::DraftAnswer;

/// One operation as the window offers it.
pub struct OperationUi {
    /// arc's long name for the operation.
    pub long_name: &'static str,
    /// The key-registry verb that starts it.
    pub verb: &'static str,
    /// The stage of the work it belongs to.
    pub stage: Stage,
    /// Its icon's Tabler name, for the ribbon.
    pub icon: &'static str,
    /// The places it begins from.
    pub starts: &'static [Start],
    /// The draft it starts as, with its defaults; an `Err` is a sentence saying
    /// why it cannot start here.
    pub begin: fn(&Begin<'_>) -> Result<Draft, String>,
    /// When its draft is kept.
    pub keeps: Keeps,
    /// The field it asks with in place on the header, when it asks there.
    pub field: Option<InPlace>,
    /// Its form in the inspector's Operation section, when it has one.
    pub form: Option<fn(&mut Draft, &mut egui::Ui, &FormCx<'_>) -> FormEvent>,
    /// How its step is named.
    pub name: NameRule,
}

impl std::fmt::Debug for OperationUi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OperationUi")
            .field("long_name", &self.long_name)
            .field("verb", &self.verb)
            .finish_non_exhaustive()
    }
}

/// The stage of the work an operation belongs to: the ribbon's, so a form is
/// filed under the tab of the same name.
pub use brightfield_keys::ribbon::Stage;

/// A place an operation begins from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// The grid's cursor on a cell.
    Cell,
    /// A part of a column's header.
    Header(HeaderPart),
    /// The spine, picking a table for the role named.
    Spine {
        /// The role of arc's the picked table is read under.
        role: &'static str,
    },
    /// A field of the grid's foot row.
    FootField(FootField),
    /// The sources browser.
    SourcesBrowser,
    /// The Destination modal ([`crate::destination_picker`]), for an operation
    /// that writes a file: it asks where before the operation's form opens.
    DestinationModal {
        /// The extension the file is given, without its dot; empty for none.
        default_ext: &'static str,
        /// Whether the operation can write a folder.
        allow_directory: bool,
        /// Whether the operation can write to an object store.
        allow_remote: bool,
    },
}

impl Start {
    /// What the operation may write, when it starts from the Destination modal.
    #[must_use]
    pub const fn destination(self) -> Option<crate::destination_picker::DestinationOptions> {
        match self {
            Self::DestinationModal {
                default_ext,
                allow_directory,
                allow_remote,
            } => Some(crate::destination_picker::DestinationOptions {
                default_ext,
                allow_directory,
                allow_remote,
                inside_only: false,
            }),
            _ => None,
        }
    }
}

/// A part of a column's header an operation can start from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderPart {
    /// The header's menu.
    Menu,
    /// The column's name.
    Name,
    /// The column's type.
    Type,
    /// The count of the column's missing values.
    Missing,
    /// The cell after the last column, where a new column is typed.
    NewColumn,
}

/// When a draft is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keeps {
    /// As soon as arc admits it and DuckDB has run it: it asks nothing.
    AtOnce,
    /// On Enter.
    OnEnter,
}

/// A field an operation asks with in place on a column's header.
#[derive(Clone, Copy)]
pub struct InPlace {
    /// The part of the header the field is drawn over.
    pub part: HeaderPart,
    /// The draft's values the field edits, in Tab order.
    pub keys: &'static [&'static str],
    /// What the field offers under it for the value being typed.
    pub suggestions: fn(&Begin<'_>, &Draft) -> Vec<String>,
    /// What the draft's other values become once the value named is edited
    /// from the text given, for a value that follows another, as a derived
    /// column's name follows its expression. `None` when no value follows.
    pub follows: Option<fn(&Begin<'_>, &mut Draft, &str, &str)>,
}

/// An operation being made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    /// arc's long name for the operation.
    pub long_name: &'static str,
    /// The table the step is recorded on, when the operation reads one.
    pub on: Option<String>,
    /// Each other table it reads, as `(role, table)`, in order.
    pub reads: Vec<(String, String)>,
    /// Its values as text, as `(key, value)`, in the order they were set.
    pub values: Vec<(&'static str, String)>,
    /// The value a field or form opens on, when one is named.
    pub focus: Option<&'static str>,
    /// Form-local mode chosen in the inspector, omitted from [`Self::request`]
    /// so clearing a mode's field mid-edit keeps the form in that mode.
    pub form_mode: Option<&'static str>,
}

impl Draft {
    /// A draft of `long_name` with no table, reads or values.
    #[must_use]
    pub fn empty(long_name: &'static str) -> Self {
        Self {
            long_name,
            on: None,
            reads: Vec::new(),
            values: Vec::new(),
            focus: None,
            form_mode: None,
        }
    }

    /// The text of the value `key`, when the draft holds one.
    #[must_use]
    pub fn value(&self, key: &str) -> Option<&str> {
        self.values
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.as_str())
    }

    /// Set the value `key` to `text`, in the place it already has or at the end.
    pub fn set(&mut self, key: &'static str, text: String) {
        match self.values.iter_mut().find(|(k, _)| *k == key) {
            Some((_, value)) => *value = text,
            None => self.values.push((key, text)),
        }
    }

    /// What arc is asked to record: the values that are not empty, in order.
    #[must_use]
    pub fn request(&self) -> StepRequest {
        StepRequest {
            long_name: self.long_name.to_string(),
            on: self.on.clone(),
            reads: self.reads.clone(),
            args: self
                .values
                .iter()
                .filter(|(key, value)| {
                    if *key == "delimiter" {
                        !value.is_empty()
                    } else {
                        !value.trim().is_empty()
                    }
                })
                .map(|(key, value)| ((*key).to_string(), value.clone()))
                .collect(),
        }
    }

    /// The first thing `description` requires that the draft lacks, as
    /// `"<long name> needs <key>"`: a required table, then a required value,
    /// then a value that one the draft gives needs beside it
    /// (`a_draft_says_the_first_thing_arc_requires_that_it_lacks`). `None` for a
    /// draft that holds each of them.
    #[must_use]
    pub fn missing(&self, description: &OperationDescription) -> Option<String> {
        let given = |key: &str| {
            self.value(key).is_some_and(|v| {
                if key == "delimiter" {
                    !v.is_empty()
                } else {
                    !v.trim().is_empty()
                }
            })
        };
        let needs = |what: &str| Some(format!("{} needs {what}", self.long_name));
        for role in &description.reads {
            if !role.required || role.kind != "table" {
                continue;
            }
            let held = if role.name == "table" {
                self.on.is_some()
            } else {
                self.reads.iter().any(|(name, _)| *name == role.name)
            };
            if !held {
                return needs(&role.name);
            }
        }
        for parameter in &description.parameters {
            if parameter.required && !given(&parameter.key) {
                return needs(&parameter.key);
            }
        }
        for (key, beside) in &description.needed_together {
            if given(key) {
                if let Some(lacking) = beside.iter().find(|other| !given(other)) {
                    return needs(lacking);
                }
            }
        }
        None
    }
}

/// What an operation's draft is begun from.
pub struct Begin<'a> {
    /// The place the operation started from.
    pub start: Start,
    /// The table in front, when there is one.
    pub table: Option<&'a str>,
    /// The column the operation started on, when it started on one.
    pub column: Option<&'a str>,
    /// The table's columns, in order.
    pub columns: &'a [String],
    /// What Brightfield knows of each column.
    pub facts: &'a [ColumnFacts],
    /// arc's description of the operation.
    pub description: &'a OperationDescription,
    /// The tables the spine took for the operation, each with its columns.
    pub taken: &'a [(String, Vec<String>)],
    /// The Protocol's model of its tables' relationships, when it has one.
    pub model: Option<&'a Model>,
    /// FineType's transforms, for the DuckDB type a label reads as.
    pub transforms: &'a FinetypeTransforms,
    /// A column's name as SQL spells it: bare when plain, quoted otherwise.
    pub quote: &'a dyn Fn(&str) -> String,
}

/// **What a draft was begun from, kept for as long as it is being made**: the
/// same facts as [`Begin`], owned, so the operation's suggestions and its form
/// can be asked again on a later frame.
#[derive(Clone, Debug)]
pub struct BegunWith {
    /// The place the operation started from.
    pub start: Start,
    /// The table in front, when there was one.
    pub table: Option<String>,
    /// The column the operation started on, when it started on one.
    pub column: Option<String>,
    /// The table's columns, in order.
    pub columns: Vec<String>,
    /// What Brightfield knows of each column.
    pub facts: Vec<ColumnFacts>,
    /// arc's description of the operation.
    pub description: OperationDescription,
    /// The tables the spine took for the operation, each with its columns.
    pub taken: Vec<(String, Vec<String>)>,
    /// Each column as SQL spells it, where the session could say.
    pub spelled: std::collections::BTreeMap<String, String>,
    /// The Protocol's model of its tables' relationships, when it has one and
    /// the operation started from the spine.
    pub model: Option<Model>,
    /// Other tables in the Protocol (excluding the table in front), each with
    /// its known columns when available, for forms with optional table roles.
    pub other_tables: Vec<(String, Vec<String>)>,
}

/// FineType's vendored transforms, read once for the process.
fn transforms() -> &'static FinetypeTransforms {
    static VENDORED: std::sync::OnceLock<FinetypeTransforms> = std::sync::OnceLock::new();
    VENDORED.get_or_init(FinetypeTransforms::vendored)
}

impl BegunWith {
    /// A column as SQL spells it: as the session spelled it, and quoted for a
    /// column the session was not asked about, which costs looks and reads the
    /// right column.
    #[must_use]
    pub fn quote(&self, name: &str) -> String {
        self.spelled
            .get(name)
            .cloned()
            .unwrap_or_else(|| format!("\"{}\"", name.replace('"', "\"\"")))
    }

    /// Hand `f` these facts as a [`Begin`].
    pub fn with_begin<T>(&self, f: impl FnOnce(&Begin<'_>) -> T) -> T {
        let quote = |name: &str| self.quote(name);
        f(&Begin {
            start: self.start,
            table: self.table.as_deref(),
            column: self.column.as_deref(),
            columns: &self.columns,
            facts: &self.facts,
            description: &self.description,
            taken: &self.taken,
            model: self.model.as_ref(),
            transforms: transforms(),
            quote: &quote,
        })
    }
}

/// What an operation's form is drawn with.
pub struct FormCx<'a> {
    /// What the draft was begun from.
    pub begin: &'a Begin<'a>,
    /// The answer to the draft as it stands, when one has come.
    pub answer: Option<&'a DraftAnswer>,
    /// Other tables in the Protocol, each with its known columns when available.
    pub other_tables: &'a [(String, Vec<String>)],
    /// The Protocol's folder, when it has one: what a destination is relative to.
    pub protocol_dir: Option<&'a std::path::Path>,
    /// The theme's mode.
    pub mode: crate::design::Mode,
}

/// What a form did with a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormEvent {
    /// Nothing.
    None,
    /// It changed the draft.
    Changed,
    /// It asked for the draft to be kept.
    Keep,
    /// It asked for the draft to be dropped.
    Cancel,
    /// It asked for the Destination modal over the value named.
    BrowseDestination(&'static str, crate::destination_picker::DestinationAsk),
}

/// How an operation's step is named: `<table>_<word>`, with what
/// [`NameRule::from`] names after it, behind `by_` when [`NameRule::with_by`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NameRule {
    /// The word for what the step did, such as `without` or `summarised`.
    pub word: &'static str,
    /// Where the name's last part comes from.
    pub from: By,
    /// Whether `by_` goes before the last part.
    pub with_by: bool,
}

/// Where the last part of a step's name comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    /// The name has no last part.
    Nothing,
    /// The draft's value of this key, read as SQL spells it: a column, or a
    /// list of them with directions, where an expression names nothing.
    Value(&'static str),
    /// The draft's value of `primary`, or when empty, `fallback` under
    /// `fallback_word` (used by `limit-rows` for `<table>_first_<count>` vs
    /// `<table>_skip_<offset>`).
    ValueOr {
        primary: &'static str,
        fallback_word: &'static str,
        fallback: &'static str,
    },
    /// The draft's value of this key, a column's name given bare, as arc takes
    /// a name: the whole of it, spaces and all.
    Name(&'static str),
    /// The table the draft reads under this role of arc's, whole, as a join
    /// is named for the table it joins.
    Read(&'static str),
}

impl NameRule {
    /// The word and optional last part for `draft`: honours [`By::ValueOr`]'s
    /// fallback word when its primary key is empty and its fallback key is set.
    #[must_use]
    pub fn parts(&self, draft: &Draft) -> (&'static str, Option<String>) {
        if let By::ValueOr {
            primary,
            fallback_word,
            fallback,
        } = self.from
        {
            if let Some(part) = Self::plain_value(draft, primary) {
                return (self.word, Some(part));
            }
            if let Some(part) = Self::plain_value(draft, fallback) {
                return (fallback_word, Some(part));
            }
            return (self.word, None);
        }
        (self.word, self.last_part(draft))
    }

    fn plain_value(draft: &Draft, key: &str) -> Option<String> {
        let first = draft.value(key)?.split(',').next()?.trim();
        let lower = first.to_ascii_lowercase();
        let first = [" asc", " desc"]
            .iter()
            .find(|direction| lower.ends_with(*direction))
            .map_or(first, |direction| {
                first[..first.len() - direction.len()].trim_end()
            });
        // A space is part of a name inside quotes, and SQL outside them, as
        // in `house_age desc nulls last`.
        let quoted = first
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'));
        let name = quoted.unwrap_or(first);
        let plain = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || (c == ' ' && quoted.is_some()));
        plain.then(|| name.to_string())
    }

    /// The last part of the name for `draft`: the value [`By::Name`] names, or
    /// the table read under the role [`By::Read`] names, whole, or the first comma-separated item of the value [`By::Value`] names, without a surrounding `"` pair and
    /// without a trailing `asc` or `desc`. `None` when the rule is [`By::Nothing`],
    /// when the draft lacks the value, when it is empty, and when what is left holds a
    /// character other than a letter, a digit or `_`, or a space outside quotes,
    /// since an expression is no name.
    #[must_use]
    pub fn last_part(&self, draft: &Draft) -> Option<String> {
        let key = match self.from {
            By::Nothing => return None,
            By::Name(key) => {
                return draft
                    .value(key)
                    .filter(|name| !name.trim().is_empty())
                    .map(str::to_string)
            }
            By::Read(role) => {
                return draft
                    .reads
                    .iter()
                    .find(|(name, table)| name == role && !table.trim().is_empty())
                    .map(|(_, table)| table.clone())
            }
            By::Value(key) => key,
            By::ValueOr {
                primary, fallback, ..
            } => {
                return Self::plain_value(draft, primary)
                    .or_else(|| Self::plain_value(draft, fallback));
            }
        };
        Self::plain_value(draft, key)
    }
}

/// A slot's reader: the operation's [`OperationUi`], or `None` until built.
pub type Slot = fn() -> Option<&'static OperationUi>;

/// Every operation arc holds with its slot, in the order arc lists them.
pub const OPERATIONS: [(&str, Slot); 98] = [
    ("filter-rows", filter_rows::ui),
    ("sort-rows", sort_rows::ui),
    ("hide-column", hide_column::ui),
    ("rename-column", rename_column::ui),
    ("derive-column", derive_column::ui),
    ("cast-column", cast_column::ui),
    ("summarise-rows", summarise_rows::ui),
    ("dedupe-rows", dedupe_rows::ui),
    ("limit-rows", limit_rows::ui),
    ("sample-rows", sample_rows::ui),
    ("number-rows", number_rows::ui),
    ("fill-rows", fill_rows::ui),
    ("expand-rows", expand_rows::ui),
    ("patch-rows", patch_rows::ui),
    ("fill-nulls", fill_nulls::ui),
    ("join-tables", join_tables::ui),
    ("append-rows", append_rows::ui),
    ("join-positional", join_positional::ui),
    ("set-operation", set_operation::ui),
    ("compare-tables", compare_tables::ui),
    ("join-range", join_range::ui),
    ("join-fuzzy", join_fuzzy::ui),
    ("group-matches", group_matches::ui),
    ("merge-tables", merge_tables::ui),
    ("pick-survivor", pick_survivor::ui),
    ("read-file", read_file::ui),
    ("pivot-table", pivot_table::ui),
    ("unpivot-table", unpivot_table::ui),
    ("transpose-table", transpose_table::ui),
    ("rollup-rows", rollup_rows::ui),
    ("window-column", window_column::ui),
    ("normalise-table", normalise_table::ui),
    ("split-table", split_table::ui),
    ("correlate-columns", correlate_columns::ui),
    ("reorder-columns", reorder_columns::ui),
    ("split-column", split_column::ui),
    ("promote-headers", promote_headers::ui),
    ("set-column-metadata", set_column_metadata::ui),
    ("encode-column", encode_column::ui),
    ("scale-column", scale_column::ui),
    ("map-schema", map_schema::ui),
    ("cluster-values", cluster_values::ui),
    ("find-similar", find_similar::ui),
    ("find-outliers", find_outliers::ui),
    ("find-itemsets", find_itemsets::ui),
    ("evaluate-model", evaluate_model::ui),
    ("build-features", build_features::ui),
    ("walk-graph", walk_graph::ui),
    ("fit-regression", fit_regression::ui),
    ("classify-neighbours", classify_neighbours::ui),
    ("resample-series", resample_series::ui),
    ("read-delimited", read_delimited::ui),
    ("list-files", list_files::ui),
    ("generate-rows", generate_rows::ui),
    ("manage-ddl", manage_ddl::ui),
    ("read-columnar", read_columnar::ui),
    ("read-elements", read_elements::ui),
    ("parse-xml", parse_xml::ui),
    ("tokenise-text", tokenise_text::ui),
    ("train-linear-model", train_linear_model::ui),
    ("apply-model", apply_model::ui),
    ("cluster-rows", cluster_rows::ui),
    ("test-means", test_means::ui),
    ("test-groups", test_groups::ui),
    ("test-counts", test_counts::ui),
    ("simulate-rows", unbuilt),
    ("parse-address", parse_address::ui),
    ("embed-text", embed_text::ui),
    ("train-text-classifier", train_text_classifier::ui),
    ("classify-text", classify_text::ui),
    ("search-text", search_text::ui),
    ("write-file", write_file::ui),
    ("write-delimited", write_delimited::ui),
    ("write-json", write_json::ui),
    ("write-columnar", write_columnar::ui),
    ("read-yaml", read_yaml::ui),
    ("read-log", read_log::ui),
    ("read-ods", read_ods::ui),
    ("read-google-sheet", read_google_sheet::ui),
    ("read-xml", read_xml::ui),
    ("read-html-table", read_html_table::ui),
    ("write-xlsx", write_xlsx::ui),
    ("write-xml", write_xml::ui),
    ("write-html-table", write_html_table::ui),
    ("write-feed", write_feed::ui),
    ("write-map", write_map::ui),
    ("make-geometry", make_geometry::ui),
    ("measure-geometry", measure_geometry::ui),
    ("buffer-geometry", buffer_geometry::ui),
    ("transform-geometry", transform_geometry::ui),
    ("overlay-geometry", overlay_geometry::ui),
    ("test-geometry-relation", test_geometry_relation::ui),
    ("geocode-address", geocode_address::ui),
    ("grid-cell", grid_cell::ui),
    ("route-network", route_network::ui),
    ("join-spatial", join_spatial::ui),
    ("read-table", unbuilt),
    ("query-in-database", unbuilt),
];

/// The slot of an operation arc holds and the window has no form for yet: no
/// key, palette row or ribbon command starts it.
fn unbuilt() -> Option<&'static OperationUi> {
    None
}

/// The built operation arc calls `long_name`.
#[must_use]
pub fn spec(long_name: &str) -> Option<&'static OperationUi> {
    OPERATIONS
        .iter()
        .find(|(name, _)| *name == long_name)
        .and_then(|(_, slot)| slot())
}

/// The built operation the registry verb `verb` starts.
#[must_use]
pub fn by_verb(verb: &str) -> Option<&'static OperationUi> {
    built().find(|ui| ui.verb == verb)
}

/// Every built operation, in arc's order.
pub fn built() -> impl Iterator<Item = &'static OperationUi> {
    OPERATIONS.iter().filter_map(|(_, slot)| slot())
}

/// An operation's title from the catalogue, or its long name in words for a
/// name the catalogue lacks.
#[must_use]
pub fn title(long_name: &str) -> String {
    if let Some(words) = arc::words::of(long_name) {
        return words.title.clone();
    }
    let words = long_name.replace('-', " ");
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => words,
    }
}

/// The catalogue title of the built operation or operator `verb` starts, if
/// `verb` is one, for the ribbon, the menus and the status band. `None` for a
/// verb that opens the sources browser, which those call by its registry
/// label, Add sources, as its sheet is headed: it adds folders and databases as
/// well as the file its catalogue title names
/// (`the_command_that_opens_the_sources_browser_is_called_what_its_sheet_is`).
#[must_use]
pub fn verb_title(verb: &str) -> Option<String> {
    let operation = by_verb(verb);
    if operation.is_some_and(|ui| ui.starts == [Start::SourcesBrowser]) {
        return None;
    }
    operation.map(|ui| title(ui.long_name)).or_else(|| {
        crate::operator_ui::by_verb(verb).map(|ui| crate::operator_ui::title(ui.op_name))
    })
}

/// What `verb` is called where the window lists a command: the operation's
/// catalogue title when `verb` starts a built operation, and its registry
/// label otherwise ([`verb_title`]).
#[must_use]
pub fn verb_label(verb: &brightfield_keys::VerbEntry) -> String {
    verb_title(verb.longname).unwrap_or_else(|| verb.label.to_string())
}

/// Read `verb`'s declared needs against `situation`, naming an operation by
/// its catalogue title in any unmet-need sentence.
#[must_use]
pub fn verb_availability(
    verb: &brightfield_keys::VerbEntry,
    situation: &brightfield_keys::Situation,
) -> brightfield_keys::Availability {
    brightfield_keys::availability_named(verb, &verb_label(verb), situation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_that_opens_the_sources_browser_is_called_what_its_sheet_is() {
        let reg = brightfield_keys::registry();
        let label = |longname: &str| {
            let verb = reg.iter().find(|v| v.longname == longname);
            verb_label(verb.expect("a registered verb"))
        };
        assert_eq!(label("open-sources-browser"), "Add sources");
        assert_eq!(label("limit-rows"), title("limit-rows"));
    }

    fn draft(values: &[(&'static str, &str)]) -> Draft {
        let mut draft = Draft::empty("limit-rows");
        for (key, value) in values {
            draft.set(key, (*value).to_string());
        }
        draft
    }

    #[test]
    fn a_command_reads_as_its_catalogue_title_or_long_name_in_words() {
        assert_eq!(title("hide-column"), "Hide a column");
        assert_eq!(title("derive-column"), "Add a calculated column");
        assert_eq!(title("summarise-rows"), "Summarise by group");
        assert_eq!(title("custom-operation"), "Custom operation");
        assert_eq!(title(""), "");
    }

    #[test]
    fn a_draft_asks_arc_for_the_values_it_holds_and_no_empty_one() {
        let mut made = draft(&[("count", "10"), ("order_by", " ")]);
        made.on = Some("housing".to_string());
        made.set("count", "5".to_string());
        assert_eq!(made.value("count"), Some("5"));
        let request = made.request();
        assert_eq!(request.long_name, "limit-rows");
        assert_eq!(request.on.as_deref(), Some("housing"));
        assert_eq!(request.args, [("count".to_string(), "5".to_string())]);
    }

    #[test]
    fn a_draft_says_the_first_thing_arc_requires_that_it_lacks() {
        use crate::operation::{Parameter, Role, ValueShape};
        let role = |name: &str, kind: &str, required: bool| Role {
            name: name.to_string(),
            kind: kind.to_string(),
            required,
            description: String::new(),
            list: false,
            min_items: 0,
        };
        let parameter = |key: &str, required: bool| Parameter {
            key: key.to_string(),
            description: String::new(),
            offered: Vec::new(),
            shape: ValueShape::Text,
            required,
        };
        let description = OperationDescription {
            long_name: "limit-rows".to_string(),
            title: String::new(),
            sentence: String::new(),
            aliases: Vec::new(),
            summary: String::new(),
            reads: vec![
                role("table", "table", true),
                role("column", "column", false),
                role("other", "table", true),
            ],
            parameters: vec![
                parameter("count", true),
                parameter("key", false),
                parameter("order_by", false),
            ],
            needed_together: vec![("key".to_string(), vec!["order_by".to_string()])],
        };
        let needs = |what: &str| Some(format!("limit-rows needs {what}"));
        // The table first, then the other table, then a required value.
        let mut made = draft(&[]);
        assert_eq!(made.missing(&description), needs("table"));
        made.on = Some("housing".to_string());
        assert_eq!(made.missing(&description), needs("other"));
        made.reads.push(("other".to_string(), "by_age".to_string()));
        assert_eq!(made.missing(&description), needs("count"));
        // Spaces are no value.
        made.set("count", "  ".to_string());
        assert_eq!(made.missing(&description), needs("count"));
        made.set("count", "10".to_string());
        assert_eq!(made.missing(&description), None);
        // `key` needs `order_by` beside it, and `order_by` alone needs no `key`.
        made.set("order_by", "house_age".to_string());
        assert_eq!(made.missing(&description), None);
        made.set("order_by", String::new());
        made.set("key", "house_age".to_string());
        assert_eq!(made.missing(&description), needs("order_by"));
    }

    #[test]
    fn a_step_is_named_by_a_plain_column_and_by_no_expression() {
        let rule = NameRule {
            word: "first",
            from: By::Value("order_by"),
            with_by: true,
        };
        let part = |text: &str| rule.last_part(&draft(&[("order_by", text)]));
        assert_eq!(part("house_age"), Some("house_age".to_string()));
        assert_eq!(part("house_age DESC, rooms"), Some("house_age".to_string()));
        assert_eq!(
            part("\"median income\" asc"),
            Some("median income".to_string())
        );
        assert_eq!(part("lower(note)"), None);
        assert_eq!(part("house_age desc nulls last"), None);
        assert_eq!(part("note collate nocase"), None);
        assert_eq!(part(",rooms"), None);
        assert_eq!(part(""), None);
        assert_eq!(rule.last_part(&Draft::empty("limit-rows")), None);
        let nothing = NameRule {
            word: "appended",
            from: By::Nothing,
            with_by: false,
        };
        assert_eq!(nothing.last_part(&draft(&[("order_by", "a")])), None);
    }

    #[test]
    fn a_step_is_named_by_the_table_it_reads_under_a_role() {
        let rule = NameRule {
            word: "joined",
            from: By::Read("other"),
            with_by: false,
        };
        let mut join = Draft::empty("join-tables");
        assert_eq!(rule.last_part(&join), None);
        join.reads.push(("other".to_string(), "by_age".to_string()));
        assert_eq!(rule.last_part(&join), Some("by_age".to_string()));
        join.reads[0].0 = "others".to_string();
        assert_eq!(rule.last_part(&join), None);
    }

    #[test]
    fn a_step_is_named_by_a_bare_name_whole() {
        let rule = NameRule {
            word: "renamed",
            from: By::Name("column"),
            with_by: false,
        };
        let part = |text: &str| rule.last_part(&draft(&[("column", text)]));
        assert_eq!(part("median income"), Some("median income".to_string()));
        assert_eq!(part("order"), Some("order".to_string()));
        assert_eq!(part("  "), None);
        assert_eq!(rule.last_part(&Draft::empty("rename-column")), None);
    }
}
