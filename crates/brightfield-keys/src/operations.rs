//! One key-registry entry for each of arc's operations that starts from the
//! grid, each behind a constant of its own.
//!
//! An operation's verb is arc's long name for it (`hide-column`), and its key
//! is chosen here once, for every operation at the same time, so that two
//! operations built side by side cannot pick the same key. An entry joins
//! [`crate::registry::registry`] when its `*_BUILT` constant is true, which is
//! when the window can perform it: a key the registry lists is a key that
//! acts. Until then the long name is no verb at all, so neither the palette
//! nor the help sheet shows a command that does nothing.
//!
//! Each operation is a block of its own, its constant directly above its entry
//! function, so that building one operation changes one line and two built at
//! once never change neighbouring lines.
//!
//! Three of arc's operations have no entry here. `filter-rows` and `sort-rows`
//! start from the registry's own `filter-rows-at-cursor` and
//! `sort-rows-at-cursor`, and `read-file` from `open-sources-browser`.
//!
//! An entry is a [`CommandTier::View`] command
//! (`an_operations_verb_is_its_long_name_and_writes_nothing`): starting an
//! operation previews it and keeps a draft, and a Save does the writing.

use std::cell::RefCell;

use crate::altitude::Altitude;
use crate::availability::{Condition, Grant, Need, Requirement, Selected};
use crate::registry::{
    BindingContext, BindingSpec, CommandTier, Drives, Scores, VerbEntry, VerbStatus,
};
use crate::ribbon::Stage;

/// A key in the grid's context.
fn grid(keystrokes: &'static str) -> BindingSpec {
    BindingSpec {
        keystrokes,
        context: BindingContext::Grid,
    }
}

// What an operation needs before it can start, in the order its sentences are
// said. Every operation records into a Protocol of the analyst's own and reads
// the table in front as recorded; the rest is each operation's own.
const SOURCE: Requirement = Requirement::of(Need::Condition(Condition::ProtocolSource));
const ROWS: Requirement = Requirement::of(Need::Selected(Selected::GridRows));
const COLUMN: Requirement = Requirement::of(Need::Selected(Selected::GridColumn));
const RECORDED: Requirement = Requirement::of(Need::Condition(Condition::ViewRecorded));

/// An operation on the Protocol as a whole, reading no cursor table.
const NEEDS_PROTOCOL: &[Requirement] = &[SOURCE];
/// An operation on the table in front as a whole.
const NEEDS_TABLE: &[Requirement] = &[SOURCE, ROWS, RECORDED];
/// An operation on one of its columns.
const NEEDS_COLUMN: &[Requirement] = &[SOURCE, ROWS, COLUMN, RECORDED];
/// An operation on one of its columns that also reads a second table.
const NEEDS_COLUMN_AND_ANOTHER_TABLE: &[Requirement] = &[
    SOURCE,
    ROWS,
    COLUMN,
    RECORDED,
    Requirement::of(Need::Condition(Condition::AnotherTable)),
];

/// A trusted, writable Protocol (either a data-file/folder Protocol Brightfield
/// made or a trusted manifest-opened Protocol folder).
pub const EDITABLE_PROTOCOL: Requirement =
    Requirement::of(Need::Condition(Condition::EditableProtocol));
/// Availability requirements for a `Protocol`-scoped operator (e.g. fetchers).
pub const OPERATOR_NEEDS_PROTOCOL: &[Requirement] = &[EDITABLE_PROTOCOL];
/// Availability requirements for a `Table`-scoped operator.
pub const OPERATOR_NEEDS_TABLE: &[Requirement] = &[EDITABLE_PROTOCOL, ROWS, RECORDED];
/// Availability requirements for a `Spine`-scoped operator (table in front plus a second table).
pub const OPERATOR_NEEDS_SPINE: &[Requirement] = &[
    EDITABLE_PROTOCOL,
    ROWS,
    RECORDED,
    Requirement::of(Need::Condition(Condition::AnotherTable)),
];

/// The full edition, which an operator that starts a program from outside the
/// app needs. It is said first, since nothing the window holds changes it.
const FULL_EDITION: Requirement = Requirement::of(Need::Grant(Grant::FullEdition));
/// As [`OPERATOR_NEEDS_PROTOCOL`], for an operator that needs the full edition.
pub const OPERATOR_NEEDS_PROTOCOL_FULL_EDITION: &[Requirement] = &[FULL_EDITION, EDITABLE_PROTOCOL];
/// As [`OPERATOR_NEEDS_TABLE`], for an operator that needs the full edition.
pub const OPERATOR_NEEDS_TABLE_FULL_EDITION: &[Requirement] =
    &[FULL_EDITION, EDITABLE_PROTOCOL, ROWS, RECORDED];
/// As [`OPERATOR_NEEDS_SPINE`], for an operator that needs the full edition.
pub const OPERATOR_NEEDS_SPINE_FULL_EDITION: &[Requirement] = &[
    FULL_EDITION,
    EDITABLE_PROTOCOL,
    ROWS,
    RECORDED,
    Requirement::of(Need::Condition(Condition::AnotherTable)),
];
/// Build a [`VerbEntry`] for a packaged operator slot.
///
/// Operator slots are palette-, ribbon-, and menu-first (`binding_specs` is
/// empty by default, with `scores: None`); a slot that earns a keyboard chord
/// supplies its `binding_specs` and matching `scores`.
#[must_use]
pub fn operator_entry(
    longname: &'static str,
    label: &'static str,
    needs: &'static [Requirement],
    binding_specs: Vec<BindingSpec>,
    scope_applicability: Vec<Altitude>,
    help: &'static str,
    scores: Option<Scores>,
) -> VerbEntry {
    VerbEntry {
        longname,
        label,
        needs,
        tier: CommandTier::View,
        binding_specs,
        scope_applicability,
        drives: Drives::Navigation,
        status: VerbStatus::Built,
        reserved_reason: None,
        help,
        scores,
    }
}

fn protocol_operator(longname: &'static str, label: &'static str, help: &'static str) -> VerbEntry {
    operator_entry(
        longname,
        label,
        OPERATOR_NEEDS_PROTOCOL,
        Vec::new(),
        vec![Altitude::Protocol, Altitude::Dashboard, Altitude::View],
        help,
        None,
    )
}

/// A `Protocol`-scoped operator that starts a program from outside the app,
/// as one that runs a script the Protocol carries does.
fn script_operator(longname: &'static str, label: &'static str, help: &'static str) -> VerbEntry {
    operator_entry(
        longname,
        label,
        OPERATOR_NEEDS_PROTOCOL_FULL_EDITION,
        Vec::new(),
        vec![Altitude::Protocol, Altitude::Dashboard, Altitude::View],
        help,
        None,
    )
}

fn table_operator(longname: &'static str, label: &'static str, help: &'static str) -> VerbEntry {
    operator_entry(
        longname,
        label,
        OPERATOR_NEEDS_TABLE,
        Vec::new(),
        vec![Altitude::View],
        help,
        None,
    )
}

/// A `Table`-scoped operator that starts a program from outside the app.
fn table_script_operator(
    longname: &'static str,
    label: &'static str,
    help: &'static str,
) -> VerbEntry {
    operator_entry(
        longname,
        label,
        OPERATOR_NEEDS_TABLE_FULL_EDITION,
        Vec::new(),
        vec![Altitude::View],
        help,
        None,
    )
}

/// An operation's entry: its long name as the verb, what it needs to start,
/// one key in the grid's context, its help line, and the scores that defend the key.
fn entry(
    longname: &'static str,
    label: &'static str,
    needs: &'static [Requirement],
    key: &'static str,
    help: &'static str,
    (frequency, mnemonic, convention): (u8, u8, u8),
    motor_note: &'static str,
) -> VerbEntry {
    VerbEntry {
        longname,
        label,
        needs,
        tier: CommandTier::View,
        binding_specs: vec![grid(key)],
        scope_applicability: vec![Altitude::View],
        drives: Drives::Navigation,
        status: VerbStatus::Built,
        reserved_reason: None,
        help,
        scores: Some(Scores {
            frequency,
            mnemonic,
            convention,
            motor_note,
        }),
    }
}

/// An unbound operation's entry: palette-, ribbon-, and menu-first once single
/// grid keys are allocated.
fn unbound_entry(
    longname: &'static str,
    label: &'static str,
    needs: &'static [Requirement],
    help: &'static str,
) -> VerbEntry {
    VerbEntry {
        longname,
        label,
        needs,
        tier: CommandTier::View,
        binding_specs: Vec::new(),
        scope_applicability: vec![Altitude::View],
        drives: Drives::Navigation,
        status: VerbStatus::Built,
        reserved_reason: None,
        help,
        scores: None,
    }
}

// ---- hide-column ----
const HIDE_COLUMN_BUILT: bool = true;
fn hide_column() -> VerbEntry {
    entry(
        "hide-column",
        "Hide column",
        NEEDS_COLUMN,
        "-",
        "Hide the cursor's column; its header's menu does the same",
        (3, 4, 4),
        "- is VisiData's hide; the Workspace's - zooms in its own context",
    )
}

// ---- rename-column ----
const RENAME_COLUMN_BUILT: bool = true;
fn rename_column() -> VerbEntry {
    entry(
        "rename-column",
        "Rename column",
        NEEDS_COLUMN,
        "shift-r",
        "Rename the cursor's column in its header; a double-click on the name does the same",
        (3, 4, 2),
        "R = rename; bare r stays free for the grid's movement",
    )
}

// ---- derive-column ----
const DERIVE_COLUMN_BUILT: bool = true;
fn derive_column() -> VerbEntry {
    entry(
        "derive-column",
        "Derive column",
        NEEDS_TABLE,
        "=",
        "Add a column from an expression, typed in a new header at the table's end",
        (3, 4, 4),
        "= is VisiData's new column from an expression",
    )
}

// ---- cast-column ----
const CAST_COLUMN_BUILT: bool = true;
fn cast_column() -> VerbEntry {
    entry(
        "cast-column",
        "Cast column",
        NEEDS_COLUMN,
        "shift-t",
        "Change the cursor's column's type, starting from the type FineType reads",
        (2, 4, 2),
        "T = type; retype-column is the model's, in its own context",
    )
}

// ---- summarise-rows ----
const SUMMARISE_ROWS_BUILT: bool = true;
fn summarise_rows() -> VerbEntry {
    entry(
        "summarise-rows",
        "Summarise rows",
        NEEDS_COLUMN,
        "shift-f",
        "Summarise the rows by the cursor's column: a count of each value, then the values to add",
        (3, 3, 5),
        "F is VisiData's frequency table of the cursor's column",
    )
}

// ---- dedupe-rows ----
const DEDUPE_ROWS_BUILT: bool = true;
fn dedupe_rows() -> VerbEntry {
    entry(
        "dedupe-rows",
        "Remove duplicate rows",
        NEEDS_TABLE,
        "shift-u",
        "Remove the table's duplicate rows",
        (2, 3, 2),
        "U = unique; bare u is undo elsewhere",
    )
}

// ---- limit-rows ----
const LIMIT_ROWS_BUILT: bool = true;
fn limit_rows() -> VerbEntry {
    entry(
        "limit-rows",
        "Limit rows",
        NEEDS_COLUMN,
        "shift-l",
        "Keep the top rows or skip leading rows by the cursor's column: ten, largest first, until changed",
        (2, 4, 2),
        "L = limit; bare l moves the cursor right",
    )
}

// ---- sample-rows ----
const SAMPLE_ROWS_BUILT: bool = true;
fn sample_rows() -> VerbEntry {
    entry(
        "sample-rows",
        "Sample rows",
        NEEDS_TABLE,
        "shift-y",
        "Take a repeatable random or stratified sample of rows, or label train and test splits",
        (2, 3, 2),
        "Y = sample; shift-s is split-table and shift-r is rename-column",
    )
}

// ---- number-rows ----
const NUMBER_ROWS_BUILT: bool = true;
fn number_rows() -> VerbEntry {
    entry(
        "number-rows",
        "Number or rank rows",
        NEEDS_TABLE,
        "shift-i",
        "Add a row number, rank, dense rank, ntile bucket, or distribution column",
        (2, 4, 2),
        "I = index / row number; shift-n is normalise-table",
    )
}

// ---- fill-rows ----
const FILL_ROWS_BUILT: bool = true;
fn fill_rows() -> VerbEntry {
    entry(
        "fill-rows",
        "Fill down or up",
        NEEDS_TABLE,
        "shift-d",
        "Fill missing values down or up across rows, or blank consecutive repeated values",
        (2, 4, 2),
        "D = fill down; f is fill-nulls and shift-f is summarise-rows",
    )
}

// ---- expand-rows ----
const EXPAND_ROWS_BUILT: bool = true;
fn expand_rows() -> VerbEntry {
    entry(
        "expand-rows",
        "Split a list into rows",
        NEEDS_TABLE,
        "shift-v",
        "Unnest a list column, split delimited text, or expand a per-row range into rows",
        (2, 3, 2),
        "V = vertical expand into rows; shift-e is patch-rows and shift-x is transpose-table",
    )
}

// ---- patch-rows ----
const PATCH_ROWS_BUILT: bool = true;
fn patch_rows() -> VerbEntry {
    entry(
        "patch-rows",
        "Edit cells by hand",
        NEEDS_TABLE,
        "shift-e",
        "Edit cells, delete rows, or insert new rows in the grid, saved as a patch file",
        (2, 5, 3),
        "E = edit cells by hand (VisiData e); shifted to stay beside the grid operation family",
    )
}

// ---- fill-nulls ----
const FILL_NULLS_BUILT: bool = true;
const NEEDS_FILL_NULLS: &[Requirement] = &[
    SOURCE,
    ROWS,
    COLUMN,
    Requirement::of(Need::Condition(Condition::ColumnHasNulls)),
    RECORDED,
];
fn fill_nulls() -> VerbEntry {
    entry(
        "fill-nulls",
        "Fill missing values",
        NEEDS_FILL_NULLS,
        "f",
        "Fill the cursor's column's missing values, starting from a suggested value",
        (2, 4, 3),
        "f is VisiData's fill; the grid's filter is w",
    )
}

// ---- join-tables ----
const JOIN_TABLES_BUILT: bool = true;
const NEEDS_JOIN_TABLES: &[Requirement] = &[
    SOURCE,
    ROWS,
    RECORDED,
    Requirement::of(Need::Condition(Condition::AnotherTable)),
];
fn join_tables() -> VerbEntry {
    entry(
        "join-tables",
        "Join tables",
        NEEDS_JOIN_TABLES,
        "&",
        "Join the table in front to one picked in the spine, on keys proposed from the model or the cursor's column",
        (2, 4, 5),
        "& is VisiData's join",
    )
}

// ---- append-rows ----
const APPEND_ROWS_BUILT: bool = true;
const NEEDS_APPEND_ROWS: &[Requirement] = &[
    SOURCE,
    ROWS,
    RECORDED,
    Requirement::of(Need::Condition(Condition::AnotherTableSharingAColumn)),
];
fn append_rows() -> VerbEntry {
    entry(
        "append-rows",
        "Append rows",
        NEEDS_APPEND_ROWS,
        "shift-a",
        "Append the rows of tables picked in the spine, matching columns by name",
        (2, 4, 3),
        "A = append, as vim's A",
    )
}

// ---- join-positional ----
const JOIN_POSITIONAL_BUILT: bool = true;
fn join_positional() -> VerbEntry {
    entry(
        "join-positional",
        "Put tables side by side",
        NEEDS_JOIN_TABLES,
        "p",
        "Combine two tables side by side by row position, with optional ordering and column prefix",
        (1, 4, 2),
        "p = positional join, paired with shift-p (pivot-table)",
    )
}

// ---- set-operation ----
const SET_OPERATION_BUILT: bool = true;
fn set_operation() -> VerbEntry {
    entry(
        "set-operation",
        "Intersect or subtract tables",
        NEEDS_JOIN_TABLES,
        "n",
        "Keep rows present in both tables (intersect) or only in the first table (except)",
        (2, 3, 2),
        "n = intersection symbol (cap), paired with shift-n (normalise-table)",
    )
}

// ---- compare-tables ----
const COMPARE_TABLES_BUILT: bool = true;
fn compare_tables() -> VerbEntry {
    entry(
        "compare-tables",
        "Compare two tables",
        NEEDS_JOIN_TABLES,
        "d",
        "Compare two tables to flag added, removed, and changed rows, list differing cells, or summarise counts",
        (2, 5, 3),
        "d = diff / compare tables, paired with shift-d (fill-rows)",
    )
}

// ---- join-range ----
const JOIN_RANGE_BUILT: bool = true;
fn join_range() -> VerbEntry {
    entry(
        "join-range",
        "Join on a range or nearest time",
        NEEDS_JOIN_TABLES,
        "r",
        "Join two tables by nearest ordered key (as-of), value in range, or overlapping intervals",
        (2, 4, 2),
        "r = range / as-of join, paired with shift-r (rename-column)",
    )
}

// ---- join-fuzzy ----
const JOIN_FUZZY_BUILT: bool = true;
fn join_fuzzy() -> VerbEntry {
    entry(
        "join-fuzzy",
        "Join on approximate matches",
        NEEDS_JOIN_TABLES,
        "z",
        "Join two tables on approximate string similarity or edit distance",
        (2, 4, 2),
        "z = fuzzy join, paired with shift-z (scale-column)",
    )
}

// ---- group-matches ----
const GROUP_MATCHES_BUILT: bool = true;
fn group_matches() -> VerbEntry {
    entry(
        "group-matches",
        "Group matched records",
        NEEDS_TABLE,
        "g",
        "Assign one cluster id to each transitively connected group of matched record ids",
        (1, 4, 2),
        "g = group matched records, paired with shift-g (rollup-rows)",
    )
}

// ---- merge-tables ----
const MERGE_TABLES_BUILT: bool = true;
fn merge_tables() -> VerbEntry {
    entry(
        "merge-tables",
        "Merge into a table",
        NEEDS_JOIN_TABLES,
        "shift-j",
        "Merge incoming rows into a target table by upsert, update, insert, sync flag, slice replacement, or history",
        (2, 3, 2),
        "J = join-merge / upsert into a table, paired with j (move-cursor-down)",
    )
}

// ---- pick-survivor ----
const PICK_SURVIVOR_BUILT: bool = true;
fn pick_survivor() -> VerbEntry {
    entry(
        "pick-survivor",
        "Pick a surviving record",
        NEEDS_TABLE,
        "c",
        "Collapse each group of matched records into one surviving record using per-field rules",
        (1, 3, 2),
        "c = collapse group to surviving record, paired with shift-c (add-check)",
    )
}

// ---- pivot-table ----
const PIVOT_TABLE_BUILT: bool = true;
fn pivot_table() -> VerbEntry {
    entry(
        "pivot-table",
        "Pivot a table",
        NEEDS_COLUMN,
        "shift-p",
        "Turn distinct values of a column into new columns, aggregating a measure",
        (2, 4, 3),
        "P = pivot; shift-w is keep-selection-as-filter",
    )
}

// ---- unpivot-table ----
const UNPIVOT_TABLE_BUILT: bool = true;
fn unpivot_table() -> VerbEntry {
    entry(
        "unpivot-table",
        "Unpivot a table",
        NEEDS_COLUMN,
        "shift-m",
        "Melt chosen columns into name and value rows",
        (2, 4, 4),
        "M = melt, VisiData's and Polars' word for unpivot",
    )
}

// ---- transpose-table ----
const TRANSPOSE_TABLE_BUILT: bool = true;
fn transpose_table() -> VerbEntry {
    entry(
        "transpose-table",
        "Transpose a table",
        NEEDS_TABLE,
        "shift-x",
        "Swap the table's rows and columns",
        (2, 3, 2),
        "X = transpose; leave-out-table is the model's, in its own context",
    )
}

// ---- rollup-rows ----
const ROLLUP_ROWS_BUILT: bool = true;
fn rollup_rows() -> VerbEntry {
    entry(
        "rollup-rows",
        "Add subtotals",
        NEEDS_COLUMN,
        "shift-g",
        "Summarise rows with hierarchical subtotals, a cube, or custom grouping sets",
        (2, 4, 2),
        "G = grouping sets and grand totals",
    )
}

// ---- window-column ----
const WINDOW_COLUMN_BUILT: bool = true;
fn window_column() -> VerbEntry {
    entry(
        "window-column",
        "Calculate across rows",
        NEEDS_COLUMN,
        "shift-o",
        "Add a column computed across a SQL OVER window",
        (2, 4, 2),
        "O = OVER window; bare o sorts rows",
    )
}

// ---- normalise-table ----
const NORMALISE_TABLE_BUILT: bool = true;
fn normalise_table() -> VerbEntry {
    entry(
        "normalise-table",
        "Gather rows into columns",
        NEEDS_COLUMN,
        "shift-n",
        "Flatten each group's values from a column into numbered columns",
        (1, 4, 2),
        "N = normalise",
    )
}

// ---- split-table ----
const SPLIT_TABLE_BUILT: bool = true;
fn split_table() -> VerbEntry {
    entry(
        "split-table",
        "Split a table",
        NEEDS_COLUMN,
        "shift-s",
        "Divide a table into branches or chunks by key, size, parts, or condition",
        (2, 4, 2),
        "S = split",
    )
}

// ---- correlate-columns ----
const CORRELATE_COLUMNS_BUILT: bool = true;
fn correlate_columns() -> VerbEntry {
    entry(
        "correlate-columns",
        "Measure correlation",
        NEEDS_TABLE,
        "shift-k",
        "Compute pairwise correlations, covariances, or a cross-tabulation",
        (2, 4, 2),
        "K = correlation; bare k moves the cursor up and shift-c is add-check",
    )
}

// ---- reorder-columns ----
const REORDER_COLUMNS_BUILT: bool = true;
fn reorder_columns() -> VerbEntry {
    entry(
        "reorder-columns",
        "Reorder columns",
        NEEDS_TABLE,
        "shift-q",
        "Put chosen columns first in the order named, keeping or dropping the rest",
        (2, 3, 2),
        "Q = sequence columns; bare q is Workspace pop-out in its own context",
    )
}

// ---- split-column ----
const SPLIT_COLUMN_BUILT: bool = true;
fn split_column() -> VerbEntry {
    entry(
        "split-column",
        "Split a column",
        NEEDS_COLUMN,
        "s",
        "Split the cursor's column into several columns by delimiter, position, or list",
        (2, 4, 2),
        "s = split a column, paired with shift-s (split-table)",
    )
}

// ---- promote-headers ----
const PROMOTE_HEADERS_BUILT: bool = true;
fn promote_headers() -> VerbEntry {
    entry(
        "promote-headers",
        "Promote a row to headers",
        NEEDS_TABLE,
        "shift-h",
        "Promote a data row to column headers, demote headers into a row, or clean column names",
        (2, 5, 2),
        "H = headers; bare h moves the cursor left",
    )
}

// ---- set-column-metadata ----
const SET_COLUMN_METADATA_BUILT: bool = true;
fn set_column_metadata() -> VerbEntry {
    entry(
        "set-column-metadata",
        "Set column metadata or role",
        NEEDS_COLUMN,
        "i",
        "Attach an analytical role, description, display format, or unit to the cursor's column",
        (2, 4, 2),
        "i = info and metadata for a column, paired with shift-i (number-rows)",
    )
}

// ---- encode-column ----
const ENCODE_COLUMN_BUILT: bool = true;
fn encode_column() -> VerbEntry {
    entry(
        "encode-column",
        "Encode categories as numbers",
        NEEDS_COLUMN,
        "e",
        "Turn categorical values into 0/1 indicators, integer codes, or target means, or collapse indicators",
        (2, 5, 2),
        "e = encode categories, paired with shift-e (patch-rows)",
    )
}

// ---- scale-column ----
const SCALE_COLUMN_BUILT: bool = true;
fn scale_column() -> VerbEntry {
    entry(
        "scale-column",
        "Rescale a number column",
        NEEDS_COLUMN,
        "shift-z",
        "Rescale a numeric column by z-score, min-max range, robust IQR, or logarithm",
        (2, 4, 2),
        "Z = z-score and numeric scaling",
    )
}

// ---- map-schema ----
const MAP_SCHEMA_BUILT: bool = true;
fn map_schema() -> VerbEntry {
    entry(
        "map-schema",
        "Fit columns to a layout",
        NEEDS_TABLE,
        "m",
        "Map, rename, cast, and fill columns so a table fits a target schema",
        (2, 3, 2),
        "m = map schema, paired with shift-m (unpivot-table)",
    )
}

// ---- cluster-values ----
const CLUSTER_VALUES_BUILT: bool = true;
fn cluster_values() -> VerbEntry {
    entry(
        "cluster-values",
        "Merge near-duplicate values",
        NEEDS_COLUMN,
        "v",
        "Group near-duplicate text values by fingerprint, Soundex, or edit distance",
        (2, 4, 2),
        "v = cluster values, paired with shift-v (expand-rows)",
    )
}

// ---- find-similar ----
const FIND_SIMILAR_BUILT: bool = true;
fn find_similar() -> VerbEntry {
    entry(
        "find-similar",
        "Find similar rows",
        NEEDS_TABLE,
        "[",
        "Measure vector distance or similarity across rows and return top-k matches or pairwise scores",
        (2, 3, 2),
        "[ = vector literal for similarity search, paired beside ] (classify-neighbours)",
    )
}

// ---- find-outliers ----
const FIND_OUTLIERS_BUILT: bool = true;
fn find_outliers() -> VerbEntry {
    entry(
        "find-outliers",
        "Find outliers",
        NEEDS_COLUMN,
        "a",
        "Detect numeric outliers by IQR fence, z-score, or modified z-score and flag, keep, or drop them",
        (2, 5, 2),
        "a = anomaly / outlier detection, paired with shift-a (append-rows)",
    )
}

// ---- find-itemsets ----
const FIND_ITEMSETS_BUILT: bool = true;
fn find_itemsets() -> VerbEntry {
    entry(
        "find-itemsets",
        "Find items that occur together",
        NEEDS_TABLE,
        "b",
        "Find co-occurring item pairs or directed association rules with support, confidence, and lift",
        (1, 4, 2),
        "b = basket analysis, paired with shift-b (derive-by-example)",
    )
}

// ---- evaluate-model ----
const EVALUATE_MODEL_BUILT: bool = true;
fn evaluate_model() -> VerbEntry {
    entry(
        "evaluate-model",
        "Evaluate a model",
        NEEDS_TABLE,
        "q",
        "Compute classification metrics, a confusion matrix, regression errors, or a ROC curve",
        (2, 4, 2),
        "q = model quality evaluation, paired with shift-q (reorder-columns)",
    )
}

// ---- build-features ----
const BUILD_FEATURES_BUILT: bool = true;
fn build_features() -> VerbEntry {
    entry(
        "build-features",
        "Build features for a model",
        NEEDS_TABLE,
        "x",
        "Add scaled, encoded, lagged, rolling, weighted, or binned model feature columns",
        (2, 4, 2),
        "x = feature matrix X, paired with shift-x (transpose-table)",
    )
}

// ---- walk-graph ----
const WALK_GRAPH_BUILT: bool = true;
fn walk_graph() -> VerbEntry {
    entry(
        "walk-graph",
        "Analyse a network",
        NEEDS_TABLE,
        "u",
        "Walk edges or parent-child hierarchies for reachability, paths, closure, rollup, or degree",
        (1, 3, 2),
        "u = graph node u -> v traversal, paired with shift-u (dedupe-rows)",
    )
}

// ---- fit-regression ----
const FIT_REGRESSION_BUILT: bool = true;
fn fit_regression() -> VerbEntry {
    entry(
        "fit-regression",
        "Fit a regression",
        NEEDS_TABLE,
        "y",
        "Fit an ordinary least-squares linear regression and return fit summary or predicted rows",
        (2, 5, 2),
        "y = regress target y on x, paired with shift-y (sample-rows)",
    )
}

// ---- classify-neighbours ----
const CLASSIFY_NEIGHBOURS_BUILT: bool = true;
const NEEDS_CLASSIFY_NEIGHBOURS: &[Requirement] = &[
    SOURCE,
    ROWS,
    RECORDED,
    Requirement::of(Need::Condition(Condition::AnotherTable)),
];
fn classify_neighbours() -> VerbEntry {
    entry(
        "classify-neighbours",
        "Classify by nearest neighbours",
        NEEDS_CLASSIFY_NEIGHBOURS,
        "]",
        "Classify or predict each row from its k nearest labelled neighbours in a training table",
        (1, 3, 2),
        "] = k-nearest-neighbours vector distance, paired beside [ (find-similar)",
    )
}

// ---- resample-series ----
const RESAMPLE_SERIES_BUILT: bool = true;
fn resample_series() -> VerbEntry {
    entry(
        "resample-series",
        "Resample a time series",
        NEEDS_TABLE,
        "t",
        "Bucket a time series, fill missing periods, difference, decompose, or compute autocorrelation",
        (2, 5, 2),
        "t = time series transform, paired with shift-t (cast-column)",
    )
}

// ---- read-delimited ----
const READ_DELIMITED_BUILT: bool = true;
fn read_delimited() -> VerbEntry {
    entry(
        "read-delimited",
        "Read a CSV or delimited file",
        NEEDS_PROTOCOL,
        "ctrl-r",
        "Read a delimited or fixed-width text file with explicit dialect or column slices",
        (2, 4, 2),
        "ctrl-r = read delimited file; Control avoids every bare and shifted Grid letter",
    )
}

// ---- list-files ----
const LIST_FILES_BUILT: bool = true;
fn list_files() -> VerbEntry {
    entry(
        "list-files",
        "List files in a folder",
        NEEDS_PROTOCOL,
        "ctrl-d",
        "List files matching a path or glob with their sizes, timestamps, and optional raw bytes",
        (2, 4, 2),
        "ctrl-d = directory listing; Control avoids every bare and shifted Grid letter",
    )
}

// ---- generate-rows ----
const GENERATE_ROWS_BUILT: bool = true;
fn generate_rows() -> VerbEntry {
    entry(
        "generate-rows",
        "Generate rows",
        NEEDS_PROTOCOL,
        "ctrl-g",
        "Create a table of integer series, date spines, repeated rows, or inline values",
        (2, 5, 2),
        "ctrl-g = generate rows; Control avoids every bare and shifted Grid letter",
    )
}

// ---- manage-ddl ----
const MANAGE_DDL_BUILT: bool = true;
fn manage_ddl() -> VerbEntry {
    entry(
        "manage-ddl",
        "Create or change tables",
        NEEDS_PROTOCOL,
        "ctrl-t",
        "Create, alter, truncate, drop, or index tables and views",
        (2, 4, 2),
        "ctrl-t = table DDL; Control avoids every bare and shifted Grid letter",
    )
}

// ---- read-columnar ----
const READ_COLUMNAR_BUILT: bool = true;
fn read_columnar() -> VerbEntry {
    entry(
        "read-columnar",
        "Read a columnar table",
        NEEDS_PROTOCOL,
        "ctrl-k",
        "Read a Parquet, Avro, ORC, Arrow IPC, Delta Lake, or Apache Iceberg table",
        (2, 4, 2),
        "ctrl-k = columnar table read; Control avoids bare/shifted Grid letters, clipboard chords, and global cmd bindings",
    )
}

// ---- read-elements ----
const READ_ELEMENTS_BUILT: bool = true;
fn read_elements() -> VerbEntry {
    unbound_entry(
        "read-elements",
        "Read HTML or XML elements",
        NEEDS_PROTOCOL,
        "Extract rows by XPath from saved HTML or XML files into a table",
    )
}

// ---- parse-xml ----
const PARSE_XML_BUILT: bool = true;
fn parse_xml() -> VerbEntry {
    entry(
        "parse-xml",
        "Parse XML values",
        NEEDS_COLUMN,
        "ctrl-m",
        "Extract text, elements, or attributes from an XML column with XPath, convert XML to JSON, or validate well-formedness",
        (2, 4, 2),
        "ctrl-m = XML markup parse; Control avoids bare/shifted Grid letters, clipboard chords, and global cmd bindings",
    )
}

// ---- tokenise-text ----
const TOKENISE_TEXT_BUILT: bool = true;
fn tokenise_text() -> VerbEntry {
    entry(
        "tokenise-text",
        "Tokenise text",
        NEEDS_COLUMN,
        "ctrl-l",
        "Split text into word tokens or n-grams, stem words with Snowball, or compute per-document TF-IDF term weights",
        (2, 4, 2),
        "ctrl-l = lex / language tokenise; Control avoids bare/shifted Grid letters, clipboard chords, and global cmd bindings",
    )
}

// ---- train-linear-model ----
const TRAIN_LINEAR_MODEL_BUILT: bool = true;
fn train_linear_model() -> VerbEntry {
    unbound_entry(
        "train-linear-model",
        "Train a linear model",
        NEEDS_TABLE,
        "Train a linear regression, a logistic regression or a naive Bayes classifier, and keep the model as a table to read or apply later",
    )
}

// ---- apply-model ----
const APPLY_MODEL_BUILT: bool = true;
const NEEDS_APPLY_MODEL: &[Requirement] = &[
    SOURCE,
    ROWS,
    RECORDED,
    Requirement::of(Need::Condition(Condition::AnotherTable)),
];
fn apply_model() -> VerbEntry {
    unbound_entry(
        "apply-model",
        "Apply a model",
        NEEDS_APPLY_MODEL,
        "Score each row of a table with a model an earlier step trained, adding its prediction and, when the model gives one, how probable it is",
    )
}

// ---- cluster-rows ----
const CLUSTER_ROWS_BUILT: bool = true;
fn cluster_rows() -> VerbEntry {
    unbound_entry(
        "cluster-rows",
        "Group similar rows",
        NEEDS_TABLE,
        "Group similar rows by their numeric columns with k-means, hierarchical clustering or DBSCAN, and number each row's cluster",
    )
}

// ---- test-means ----
const TEST_MEANS_BUILT: bool = true;
fn test_means() -> VerbEntry {
    unbound_entry(
        "test-means",
        "Compare two means",
        NEEDS_TABLE,
        "Test whether a mean differs between two groups, between paired columns or from a set value, with a t-test and a confidence interval",
    )
}

// ---- test-groups ----
const TEST_GROUPS_BUILT: bool = true;
fn test_groups() -> VerbEntry {
    unbound_entry(
        "test-groups",
        "Compare the means of groups",
        NEEDS_TABLE,
        "Test whether the means of two or more groups differ, with a one-way analysis of variance",
    )
}

// ---- test-counts ----
const TEST_COUNTS_BUILT: bool = true;
fn test_counts() -> VerbEntry {
    unbound_entry(
        "test-counts",
        "Test category counts",
        NEEDS_TABLE,
        "Test whether two categories are related, or whether one is evenly spread, with a chi-square test on row counts",
    )
}

// ---- parse-address ----
const PARSE_ADDRESS_BUILT: bool = true;
fn parse_address() -> VerbEntry {
    unbound_entry(
        "parse-address",
        "Split US addresses",
        NEEDS_COLUMN,
        "Split United States addresses into street number, street name, unit, city, state and ZIP code, one column each",
    )
}

// ---- embed-text ----
const EMBED_TEXT_BUILT: bool = true;
fn embed_text() -> VerbEntry {
    unbound_entry(
        "embed-text",
        "Turn text into vectors",
        NEEDS_COLUMN,
        "Turn a text column into vectors that place each text by its meaning, on this machine and with no model to download",
    )
}

// ---- train-text-classifier ----
const TRAIN_TEXT_CLASSIFIER_BUILT: bool = true;
fn train_text_classifier() -> VerbEntry {
    unbound_entry(
        "train-text-classifier",
        "Train a text classifier",
        NEEDS_TABLE,
        "Learn what each label sounds like from labelled example texts, as a model table that classifies new text",
    )
}

// ---- classify-text ----
const CLASSIFY_TEXT_BUILT: bool = true;
fn classify_text() -> VerbEntry {
    unbound_entry(
        "classify-text",
        "Classify text",
        NEEDS_COLUMN,
        "Label each text with the closest class of a trained model, or the closest of the category names you type",
    )
}

// ---- search-text ----
const SEARCH_TEXT_BUILT: bool = true;
fn search_text() -> VerbEntry {
    unbound_entry(
        "search-text",
        "Search text",
        NEEDS_TABLE,
        "Keep the rows whose text matches a query, ranked best match first",
    )
}

// ---- write-file ----
const WRITE_FILE_BUILT: bool = true;
fn write_file() -> VerbEntry {
    unbound_entry(
        "write-file",
        "Write a file",
        NEEDS_TABLE,
        "Write a table to a CSV, TSV, JSON or Parquet file, picking the format from the file's ending",
    )
}

// ---- write-delimited ----
const WRITE_DELIMITED_BUILT: bool = true;
fn write_delimited() -> VerbEntry {
    unbound_entry(
        "write-delimited",
        "Write a CSV or delimited file",
        NEEDS_TABLE,
        "Write a table to a CSV, TSV, custom-delimited or fixed-width text file with explicit formatting options",
    )
}

// ---- write-json ----
const WRITE_JSON_BUILT: bool = true;
fn write_json() -> VerbEntry {
    unbound_entry(
        "write-json",
        "Write a JSON file",
        NEEDS_TABLE,
        "Write a table to a JSON file, as one array of objects or as one object per line",
    )
}

// ---- write-columnar ----
const WRITE_COLUMNAR_BUILT: bool = true;
fn write_columnar() -> VerbEntry {
    unbound_entry(
        "write-columnar",
        "Write a columnar file or lake table",
        NEEDS_TABLE,
        "Write a table to an Avro or ORC file, or to a new Apache Iceberg or Delta Lake table folder",
    )
}

// ---- read-yaml ----
const READ_YAML_BUILT: bool = true;
fn read_yaml() -> VerbEntry {
    entry(
        "read-yaml",
        "Read a YAML file",
        NEEDS_PROTOCOL,
        "ctrl-y",
        "Read the documents or the items of a list in a YAML file into a table",
        (2, 5, 2),
        "ctrl-y = YAML read; Control avoids bare/shifted Grid letters, clipboard chords, and global cmd bindings",
    )
}

// ---- read-log ----
const READ_LOG_BUILT: bool = true;
fn read_log() -> VerbEntry {
    entry(
        "read-log",
        "Read a log file",
        NEEDS_PROTOCOL,
        "ctrl-e",
        "Read web-server access logs or syslog files into a table with a row for each line",
        (2, 3, 2),
        "ctrl-e = event log read; Control avoids bare/shifted Grid letters, clipboard chords, and global cmd bindings",
    )
}

// ---- read-ods ----
const READ_ODS_BUILT: bool = true;
fn read_ods() -> VerbEntry {
    entry(
        "read-ods",
        "Read an OpenDocument spreadsheet",
        NEEDS_PROTOCOL,
        "ctrl-u",
        "Read one sheet of an OpenDocument spreadsheet into a table",
        (2, 1, 2),
        "ctrl-u = OpenDocument read; o and s are Open and Save off the Mac and d lists files, so it takes one of the Control letters left",
    )
}

// ---- read-google-sheet ----
const READ_GOOGLE_SHEET_BUILT: bool = true;
fn read_google_sheet() -> VerbEntry {
    entry(
        "read-google-sheet",
        "Read a Google Sheet",
        NEEDS_PROTOCOL,
        "ctrl-h",
        "Read one tab of a Google Sheet into a table",
        (2, 2, 2),
        "ctrl-h = Google Sheet read, for the h in sheet; Control avoids bare/shifted Grid letters, clipboard chords, and global cmd bindings",
    )
}

// ---- read-xml ----
const READ_XML_BUILT: bool = true;
fn read_xml() -> VerbEntry {
    entry(
        "read-xml",
        "Read an XML file",
        NEEDS_PROTOCOL,
        "ctrl-i",
        "Read the repeating records of an XML file into a table",
        (2, 2, 2),
        "ctrl-i = import XML records, beside ctrl-m (parse-xml); Control avoids bare/shifted Grid letters, clipboard chords, and global cmd bindings",
    )
}

// ---- read-html-table ----
const READ_HTML_TABLE_BUILT: bool = true;
fn read_html_table() -> VerbEntry {
    entry(
        "read-html-table",
        "Read a table from a web page",
        NEEDS_PROTOCOL,
        "ctrl-f",
        "Read one table of an HTML page into a table",
        (2, 2, 1),
        "ctrl-f = fetch a table from a web page; Control avoids bare/shifted Grid letters, clipboard chords, and global cmd bindings",
    )
}

// ---- write-xlsx ----
const WRITE_XLSX_BUILT: bool = true;
fn write_xlsx() -> VerbEntry {
    unbound_entry(
        "write-xlsx",
        "Write an Excel workbook",
        NEEDS_TABLE,
        "Write a table to one sheet of a new Excel workbook",
    )
}

// ---- write-xml ----
const WRITE_XML_BUILT: bool = true;
fn write_xml() -> VerbEntry {
    unbound_entry(
        "write-xml",
        "Write an XML file",
        NEEDS_TABLE,
        "Write a table to an XML file, one element for each row",
    )
}

// ---- write-html-table ----
const WRITE_HTML_TABLE_BUILT: bool = true;
fn write_html_table() -> VerbEntry {
    unbound_entry(
        "write-html-table",
        "Write an HTML table",
        NEEDS_TABLE,
        "Write a table as an HTML table, in a web page of its own or as a fragment",
    )
}

// ---- write-feed ----
const WRITE_FEED_BUILT: bool = true;
fn write_feed() -> VerbEntry {
    unbound_entry(
        "write-feed",
        "Write an RSS or Atom feed",
        NEEDS_TABLE,
        "Write a table as an RSS or Atom feed, one item for each row",
    )
}

// ---- write-map ----
const WRITE_MAP_BUILT: bool = true;
fn write_map() -> VerbEntry {
    unbound_entry(
        "write-map",
        "Write a map file",
        NEEDS_TABLE,
        "Write a table with a geometry column to a map file, such as GeoJSON, GeoPackage or Shapefile",
    )
}

// ---- make-geometry ----
const MAKE_GEOMETRY_BUILT: bool = true;
fn make_geometry() -> VerbEntry {
    entry(
        "make-geometry",
        "Make shapes from coordinates or text",
        NEEDS_COLUMN,
        "ctrl-shift-g",
        "Turn coordinate columns, well-known text, well-known binary or GeoJSON into a column of map shapes",
        (2, 5, 2),
        "ctrl-shift-g = geometry; bare, shifted and Control letters are taken, and g is free of global cmd-shift bindings",
    )
}

// ---- measure-geometry ----
const MEASURE_GEOMETRY_BUILT: bool = true;
fn measure_geometry() -> VerbEntry {
    entry(
        "measure-geometry",
        "Measure shapes",
        NEEDS_COLUMN,
        "ctrl-shift-a",
        "Get the area, length or perimeter of each shape, or the distance between two, on a flat plane or in metres on the earth",
        (2, 4, 2),
        "ctrl-shift-a = area; free of global cmd-shift and clipboard chords",
    )
}

// ---- buffer-geometry ----
const BUFFER_GEOMETRY_BUILT: bool = true;
fn buffer_geometry() -> VerbEntry {
    entry(
        "buffer-geometry",
        "Draw an area around each shape",
        NEEDS_COLUMN,
        "ctrl-shift-f",
        "Grow each shape by a distance to make a buffer or trade area, or shrink it inward",
        (2, 3, 2),
        "ctrl-shift-f = fatten / buffer; cmd-shift-b is taken globally",
    )
}

// ---- transform-geometry ----
const TRANSFORM_GEOMETRY_BUILT: bool = true;
fn transform_geometry() -> VerbEntry {
    entry(
        "transform-geometry",
        "Change shapes",
        NEEDS_COLUMN,
        "ctrl-shift-t",
        "Move shapes to another coordinate system, simplify or repair them, or take their centre or bounding box",
        (2, 5, 2),
        "ctrl-shift-t = transform; free of global cmd-shift chords",
    )
}

// ---- overlay-geometry ----
const OVERLAY_GEOMETRY_BUILT: bool = true;
fn overlay_geometry() -> VerbEntry {
    entry(
        "overlay-geometry",
        "Cut shapes by another table's shapes",
        NEEDS_COLUMN_AND_ANOTHER_TABLE,
        "ctrl-shift-o",
        "Keep the parts two tables of shapes share, the parts that lie outside, or every piece",
        (2, 5, 2),
        "ctrl-shift-o = overlay; cmd-o refuses a held Shift",
    )
}

// ---- test-geometry-relation ----
const TEST_GEOMETRY_RELATION_BUILT: bool = true;
fn test_geometry_relation() -> VerbEntry {
    entry(
        "test-geometry-relation",
        "Test how two shapes relate",
        NEEDS_COLUMN,
        "ctrl-shift-i",
        "Flag whether two shapes in a row intersect, contain, lie within or touch each other, or lie within a distance",
        (2, 4, 2),
        "ctrl-shift-i = intersects / spatial relation; free of global cmd-shift chords",
    )
}

// ---- geocode-address ----
const GEOCODE_ADDRESS_BUILT: bool = true;
fn geocode_address() -> VerbEntry {
    entry(
        "geocode-address",
        "Find addresses on the map",
        NEEDS_COLUMN_AND_ANOTHER_TABLE,
        "ctrl-shift-k",
        "Look each written address up in a table of known addresses to get its point, or find the nearest address to each point",
        (2, 3, 2),
        "ctrl-shift-k = look up address; free of global cmd-shift chords",
    )
}

// ---- grid-cell ----
const GRID_CELL_BUILT: bool = true;
fn grid_cell() -> VerbEntry {
    entry(
        "grid-cell",
        "Put points in grid cells",
        NEEDS_COLUMN,
        "ctrl-shift-n",
        "Assign each point to a hexagonal H3 cell, to count or compare places of the same size",
        (2, 3, 2),
        "ctrl-shift-n = net of grid cells; cmd-n refuses a held Shift",
    )
}

// ---- route-network ----
const ROUTE_NETWORK_BUILT: bool = true;
fn route_network() -> VerbEntry {
    entry(
        "route-network",
        "Find the shortest path",
        NEEDS_COLUMN,
        "ctrl-shift-w",
        "Find the cheapest path between two places over a table of links, or every place within a cost of one",
        (2, 4, 2),
        "ctrl-shift-w = way / route; cmd-w refuses a held Shift",
    )
}

// ---- join-spatial ----
const JOIN_SPATIAL_BUILT: bool = true;
fn join_spatial() -> VerbEntry {
    entry(
        "join-spatial",
        "Join by location",
        NEEDS_COLUMN_AND_ANOTHER_TABLE,
        "ctrl-shift-j",
        "Match rows of two tables whose shapes intersect, contain, lie within or touch each other, or lie within a distance",
        (2, 5, 2),
        "ctrl-shift-j = join by location; cmd-j refuses a held Shift",
    )
}

/// Every operation's entry with whether it is built, in the order arc lists
/// its operations. The key-collision test reads the unbuilt ones too, so a key
/// is known to be free before its operation is built.
#[must_use]
pub fn all_operation_entries() -> Vec<(bool, VerbEntry)> {
    vec![
        (HIDE_COLUMN_BUILT, hide_column()),
        (RENAME_COLUMN_BUILT, rename_column()),
        (DERIVE_COLUMN_BUILT, derive_column()),
        (CAST_COLUMN_BUILT, cast_column()),
        (SUMMARISE_ROWS_BUILT, summarise_rows()),
        (DEDUPE_ROWS_BUILT, dedupe_rows()),
        (LIMIT_ROWS_BUILT, limit_rows()),
        (SAMPLE_ROWS_BUILT, sample_rows()),
        (NUMBER_ROWS_BUILT, number_rows()),
        (FILL_ROWS_BUILT, fill_rows()),
        (EXPAND_ROWS_BUILT, expand_rows()),
        (PATCH_ROWS_BUILT, patch_rows()),
        (FILL_NULLS_BUILT, fill_nulls()),
        (JOIN_TABLES_BUILT, join_tables()),
        (APPEND_ROWS_BUILT, append_rows()),
        (JOIN_POSITIONAL_BUILT, join_positional()),
        (SET_OPERATION_BUILT, set_operation()),
        (COMPARE_TABLES_BUILT, compare_tables()),
        (JOIN_RANGE_BUILT, join_range()),
        (JOIN_FUZZY_BUILT, join_fuzzy()),
        (GROUP_MATCHES_BUILT, group_matches()),
        (MERGE_TABLES_BUILT, merge_tables()),
        (PICK_SURVIVOR_BUILT, pick_survivor()),
        (PIVOT_TABLE_BUILT, pivot_table()),
        (UNPIVOT_TABLE_BUILT, unpivot_table()),
        (TRANSPOSE_TABLE_BUILT, transpose_table()),
        (ROLLUP_ROWS_BUILT, rollup_rows()),
        (WINDOW_COLUMN_BUILT, window_column()),
        (NORMALISE_TABLE_BUILT, normalise_table()),
        (SPLIT_TABLE_BUILT, split_table()),
        (CORRELATE_COLUMNS_BUILT, correlate_columns()),
        (REORDER_COLUMNS_BUILT, reorder_columns()),
        (SPLIT_COLUMN_BUILT, split_column()),
        (PROMOTE_HEADERS_BUILT, promote_headers()),
        (SET_COLUMN_METADATA_BUILT, set_column_metadata()),
        (ENCODE_COLUMN_BUILT, encode_column()),
        (SCALE_COLUMN_BUILT, scale_column()),
        (MAP_SCHEMA_BUILT, map_schema()),
        (CLUSTER_VALUES_BUILT, cluster_values()),
        (FIND_SIMILAR_BUILT, find_similar()),
        (FIND_OUTLIERS_BUILT, find_outliers()),
        (FIND_ITEMSETS_BUILT, find_itemsets()),
        (EVALUATE_MODEL_BUILT, evaluate_model()),
        (BUILD_FEATURES_BUILT, build_features()),
        (WALK_GRAPH_BUILT, walk_graph()),
        (FIT_REGRESSION_BUILT, fit_regression()),
        (CLASSIFY_NEIGHBOURS_BUILT, classify_neighbours()),
        (RESAMPLE_SERIES_BUILT, resample_series()),
        (READ_DELIMITED_BUILT, read_delimited()),
        (LIST_FILES_BUILT, list_files()),
        (GENERATE_ROWS_BUILT, generate_rows()),
        (MANAGE_DDL_BUILT, manage_ddl()),
        (READ_COLUMNAR_BUILT, read_columnar()),
        (READ_ELEMENTS_BUILT, read_elements()),
        (PARSE_XML_BUILT, parse_xml()),
        (TOKENISE_TEXT_BUILT, tokenise_text()),
        (TRAIN_LINEAR_MODEL_BUILT, train_linear_model()),
        (APPLY_MODEL_BUILT, apply_model()),
        (CLUSTER_ROWS_BUILT, cluster_rows()),
        (TEST_MEANS_BUILT, test_means()),
        (TEST_GROUPS_BUILT, test_groups()),
        (TEST_COUNTS_BUILT, test_counts()),
        (PARSE_ADDRESS_BUILT, parse_address()),
        (EMBED_TEXT_BUILT, embed_text()),
        (TRAIN_TEXT_CLASSIFIER_BUILT, train_text_classifier()),
        (CLASSIFY_TEXT_BUILT, classify_text()),
        (SEARCH_TEXT_BUILT, search_text()),
        (WRITE_FILE_BUILT, write_file()),
        (WRITE_DELIMITED_BUILT, write_delimited()),
        (WRITE_JSON_BUILT, write_json()),
        (WRITE_COLUMNAR_BUILT, write_columnar()),
        (READ_YAML_BUILT, read_yaml()),
        (READ_LOG_BUILT, read_log()),
        (READ_ODS_BUILT, read_ods()),
        (READ_GOOGLE_SHEET_BUILT, read_google_sheet()),
        (READ_XML_BUILT, read_xml()),
        (READ_HTML_TABLE_BUILT, read_html_table()),
        (WRITE_XLSX_BUILT, write_xlsx()),
        (WRITE_XML_BUILT, write_xml()),
        (WRITE_HTML_TABLE_BUILT, write_html_table()),
        (WRITE_FEED_BUILT, write_feed()),
        (WRITE_MAP_BUILT, write_map()),
        (MAKE_GEOMETRY_BUILT, make_geometry()),
        (MEASURE_GEOMETRY_BUILT, measure_geometry()),
        (BUFFER_GEOMETRY_BUILT, buffer_geometry()),
        (TRANSFORM_GEOMETRY_BUILT, transform_geometry()),
        (OVERLAY_GEOMETRY_BUILT, overlay_geometry()),
        (TEST_GEOMETRY_RELATION_BUILT, test_geometry_relation()),
        (GEOCODE_ADDRESS_BUILT, geocode_address()),
        (GRID_CELL_BUILT, grid_cell()),
        (ROUTE_NETWORK_BUILT, route_network()),
        (JOIN_SPATIAL_BUILT, join_spatial()),
    ]
}

/// The entries of the operations that are built, in arc's order: the ones
/// [`crate::registry::registry`] holds.
#[must_use]
pub fn operation_verbs() -> Vec<VerbEntry> {
    all_operation_entries()
        .into_iter()
        .filter_map(|(built, entry)| built.then_some(entry))
        .collect()
}

/// The stage of the work the operation `longname` belongs to, as the ribbon
/// and the menus file it: joining and appending relate tables, and the rest
/// shape one. `None` for a verb that is no operation here.
#[must_use]
pub fn operation_stage(longname: &str) -> Option<Stage> {
    match longname {
        "read-delimited" | "list-files" | "generate-rows" | "read-columnar" | "read-elements"
        | "read-yaml" | "read-log" | "read-ods" | "read-google-sheet" | "read-xml"
        | "read-html-table" => Some(Stage::Connect),
        "join-tables"
        | "append-rows"
        | "join-positional"
        | "set-operation"
        | "compare-tables"
        | "join-range"
        | "join-fuzzy"
        | "group-matches"
        | "merge-tables"
        | "pick-survivor"
        | "find-similar"
        | "find-outliers"
        | "find-itemsets"
        | "evaluate-model"
        | "build-features"
        | "walk-graph"
        | "fit-regression"
        | "classify-neighbours"
        | "resample-series"
        | "tokenise-text"
        | "embed-text"
        | "train-text-classifier"
        | "classify-text"
        | "search-text"
        | "train-linear-model"
        | "apply-model"
        | "cluster-rows"
        | "test-means"
        | "test-groups"
        | "test-counts"
        | "make-geometry"
        | "measure-geometry"
        | "buffer-geometry"
        | "transform-geometry"
        | "overlay-geometry"
        | "test-geometry-relation"
        | "geocode-address"
        | "grid-cell"
        | "route-network"
        | "join-spatial" => Some(Stage::Model),
        "write-file" | "write-delimited" | "write-json" | "write-columnar" | "write-xlsx"
        | "write-xml" | "write-html-table" | "write-feed" | "write-map" => Some(Stage::Publish),
        other => is_operation_verb(other).then_some(Stage::Shape),
    }
}

/// Whether choosing the operation `longname` asks for something more before
/// it keeps a step: every one but the two that ask nothing, hiding a column
/// and removing duplicate rows, which keep their step at once.
#[must_use]
pub fn operation_asks(longname: &str) -> bool {
    !matches!(longname, "hide-column" | "dedupe-rows")
}

/// Whether `longname` is one of the operation verbs here, built or not.
#[must_use]
pub fn is_operation_verb(longname: &str) -> bool {
    all_operation_entries()
        .iter()
        .any(|(_, entry)| entry.longname == longname)
}

/// Whether `longname` is an intentionally unbound operation verb (reached via
/// palette, ribbon, and menu bar rather than a Grid key).
#[must_use]
pub fn is_unbound_operation(longname: &str) -> bool {
    all_operation_entries()
        .iter()
        .any(|(_, entry)| entry.longname == longname && entry.binding_specs.is_empty())
}

// ---------------------------------------------------------------------------
// Packaged operators (`op:` steps)
// ---------------------------------------------------------------------------
// Each explorer-facing operator carries an `OP_*_BUILT` flag of its own.
// Production slots flip on when their reviewed window slot lands in
// `brightfield_shell::operator_ui` (`only_built_operators_join_the_registry_and_entries_are_well_formed`).

const OP_HTTP_FETCH_BUILT: bool = true;
const OP_OPENDAL_FETCH_BUILT: bool = true;
const OP_DLT_BUILT: bool = true;
const OP_HTML_LINK_DISCOVER_BUILT: bool = true;
const OP_ARCHIVE_EXTRACT_BUILT: bool = true;
const OP_UV_BUILT: bool = true;
const OP_FINETYPE_VALIDATE_BUILT: bool = false;
const OP_FRICTIONLESS_VALIDATE_BUILT: bool = false;
const OP_RUN_PROTOCOL_BUILT: bool = true;
const OP_CONVERT_CHARSET_BUILT: bool = true;
const OP_ENCRYPT_COLUMN_BUILT: bool = true;
const OP_SPLINK_BUILT: bool = true;
const OP_YDF_BUILT: bool = true;
const OP_STATSFORECAST_BUILT: bool = true;
const OP_SURPRISE_BUILT: bool = true;
const OP_UMAP_PROJECT_BUILT: bool = false;
const OP_IMAGE_EMBED_BUILT: bool = true;
const OP_ANALYSE_TEXT_BUILT: bool = false;
const OP_FIND_TOPICS_BUILT: bool = false;
const OP_PARQUET_EXPORT_BUILT: bool = true;
const OP_DUCKLAKE_PUBLISH_BUILT: bool = false;
const OP_DATAPACKAGE_DESCRIBE_BUILT: bool = false;
const OP_DESCRIBE_WRITE_BUILT: bool = false;
const OP_OPENDAL_LIST_BUILT: bool = true;
const OP_STATISTICS_READ_BUILT: bool = true;
const OP_PDF_READ_BUILT: bool = true;
const OP_EVTX_READ_BUILT: bool = true;
const OP_BUN_BUILT: bool = true;
const OP_UVR_BUILT: bool = true;
const OP_STANDARDISE_CONTACT_BUILT: bool = true;
const OP_PARSE_INTERNATIONAL_ADDRESS_BUILT: bool = true;
const OP_RECONCILE_BUILT: bool = true;
const OP_OPENDAL_PUT_BUILT: bool = true;
const OP_ARCHIVE_CREATE_BUILT: bool = true;
const OP_STATA_WRITE_BUILT: bool = true;
const OP_GOOGLE_SHEETS_WRITE_BUILT: bool = true;
const OP_YDF_APPLY_BUILT: bool = true;
const OP_SKLEARN_LINEAR_BUILT: bool = true;
const OP_MODEL_STORE_BUILT: bool = true;
const OP_HMMLEARN_BUILT: bool = false;
const OP_HIGHS_BUILT: bool = false;
const OP_SKLEARN_MLP_BUILT: bool = false;
const OP_RULES_BUILT: bool = false;
const OP_REDUCE_COLUMNS_BUILT: bool = false;
const OP_DATABASE_WRITE_BUILT: bool = false;

/// Every explorer-facing operator entry, each paired with its built flag and stage.
#[must_use]
pub fn all_operator_entries() -> Vec<(bool, Stage, VerbEntry)> {
    vec![
        (
            OP_HTTP_FETCH_BUILT,
            Stage::Connect,
            protocol_operator(
                "op-http-fetch",
                "Fetch a file over HTTP",
                "Download a file from an HTTP or HTTPS address and write it into the protocol directory",
            ),
        ),
        (
            OP_OPENDAL_FETCH_BUILT,
            Stage::Connect,
            protocol_operator(
                "op-opendal-fetch",
                "Fetch from a store or file server",
                "Copy a file from S3, Cloudflare R2, Google Cloud Storage, Azure Blob, FTP, SFTP, HDFS or HTTPS into the protocol directory",
            ),
        ),
        (
            OP_DLT_BUILT,
            Stage::Connect,
            script_operator(
                "op-dlt",
                "Fetch from a REST API",
                "Page a REST API resource with dlt and write its records to a sorted JSON Lines file",
            ),
        ),
        (
            OP_HTML_LINK_DISCOVER_BUILT,
            Stage::Connect,
            protocol_operator(
                "op-html-link-discover",
                "Discover links on a web page",
                "Fetch an index page and list links matching a pattern, one address per line",
            ),
        ),
        (
            OP_ARCHIVE_EXTRACT_BUILT,
            Stage::Connect,
            protocol_operator(
                "op-archive-extract",
                "Unpack an archive",
                "Extract selected or matching files from a zip, tar or gzip archive into a directory",
            ),
        ),
        (
            OP_UV_BUILT,
            Stage::Shape,
            script_operator(
                "op-uv",
                "Run a Python script",
                "Execute a digest-pinned Python script in an isolated uv environment with declared dependencies and assets",
            ),
        ),
        (
            OP_FINETYPE_VALIDATE_BUILT,
            Stage::Shape,
            protocol_operator(
                "op-finetype-validate",
                "Validate a Parquet file with FineType",
                "Check every column of a Parquet file against a FineType JSON Schema contract and fail on any rejected row",
            ),
        ),
        (
            OP_FRICTIONLESS_VALIDATE_BUILT,
            Stage::Shape,
            protocol_operator(
                "op-frictionless-validate",
                "Validate a Data Package",
                "Validate a Data Package descriptor against the Frictionless specification",
            ),
        ),
        (
            OP_RUN_PROTOCOL_BUILT,
            Stage::Shape,
            protocol_operator(
                "op-run-protocol",
                "Run a reusable Protocol",
                "Execute another Protocol in an isolated workspace and return its declared outputs and check outcomes",
            ),
        ),
        (
            OP_CONVERT_CHARSET_BUILT,
            Stage::Shape,
            table_operator(
                "op-convert-charset",
                "Convert a column's character set",
                "Transcode one column of a table between named WHATWG character encodings",
            ),
        ),
        (
            OP_ENCRYPT_COLUMN_BUILT,
            Stage::Shape,
            table_operator(
                "op-encrypt-column",
                "Encrypt or decrypt a column",
                "Deterministically encrypt or decrypt one column of a table with AES-256-SIV",
            ),
        ),
        (
            OP_SPLINK_BUILT,
            Stage::Model,
            script_operator(
                "op-splink",
                "Score record pairs with Splink",
                "Score record pairs across one or more Parquet files with a pre-trained Splink Fellegi-Sunter model",
            ),
        ),
        (
            OP_YDF_BUILT,
            Stage::Model,
            script_operator(
                "op-ydf",
                "Train and apply a decision forest with YDF",
                "Train a gradient boosted trees, random forest or CART model on a Parquet file with YDF and write its predictions, and the model when asked",
            ),
        ),
        (
            OP_STATSFORECAST_BUILT,
            Stage::Model,
            script_operator(
                "op-statsforecast",
                "Forecast a time series with statsforecast",
                "Forecast the next periods of each time series in a Parquet file with ARIMA, ETS, Theta or a baseline, with prediction intervals",
            ),
        ),
        (
            OP_SURPRISE_BUILT,
            Stage::Model,
            script_operator(
                "op-surprise",
                "Recommend items to users with Surprise",
                "Recommend the top items for each user from a Parquet file of their ratings, and write predicted ratings when asked",
            ),
        ),
        (
            OP_UMAP_PROJECT_BUILT,
            Stage::Model,
            protocol_operator(
                "op-umap-project",
                "Project rows with UMAP",
                "Reduce numeric columns of a Parquet file onto a two-dimensional map with UMAP",
            ),
        ),
        (
            OP_IMAGE_EMBED_BUILT,
            Stage::Model,
            table_operator(
                "op-image-embed",
                "Turn images into vectors",
                "Turn the image files a column names into vectors that place each by what it shows, with a model downloaded once",
            ),
        ),
        (
            OP_ANALYSE_TEXT_BUILT,
            Stage::Model,
            protocol_operator(
                "op-analyse-text",
                "Score sentiment and detect language",
                "Add VADER sentiment scores and detected language columns for each row of a text column",
            ),
        ),
        (
            OP_FIND_TOPICS_BUILT,
            Stage::Model,
            protocol_operator(
                "op-find-topics",
                "Find topics in text",
                "Discover topics across a Parquet file's text column with latent Dirichlet allocation, writing the topics and each document's topic weights",
            ),
        ),
        (
            OP_PARQUET_EXPORT_BUILT,
            Stage::Publish,
            table_operator(
                "op-parquet-export",
                "Export to Parquet",
                "Write a table or view of the pipeline database to a Parquet file",
            ),
        ),
        (
            OP_DUCKLAKE_PUBLISH_BUILT,
            Stage::Publish,
            protocol_operator(
                "op-ducklake-publish",
                "Publish to a DuckLake table",
                "Register a Parquet file into a DuckLake catalogue table as one atomic snapshot",
            ),
        ),
        (
            OP_DATAPACKAGE_DESCRIBE_BUILT,
            Stage::Publish,
            protocol_operator(
                "op-datapackage-describe",
                "Describe a Data Package",
                "Generate a Frictionless Data Package descriptor for a Parquet file using FineType profiling",
            ),
        ),
        (
            OP_DESCRIBE_WRITE_BUILT,
            Stage::Publish,
            protocol_operator(
                "op-describe-write",
                "Write a data dictionary, schema or lineage",
                "Write what each column of a table holds, a JSON Schema its rows pass, and which tables and files each step reads and makes",
            ),
        ),
        (
            OP_OPENDAL_LIST_BUILT,
            Stage::Connect,
            protocol_operator(
                "op-opendal-list",
                "List stored files",
                "List the files in a bucket, on a file server or in HDFS, one row each with its size, date and address",
            ),
        ),
        (
            OP_STATISTICS_READ_BUILT,
            Stage::Connect,
            protocol_operator(
                "op-statistics-read",
                "Read a SAS, SPSS or Stata file",
                "Load a statistics package's data file into a table, with its variable and value labels",
            ),
        ),
        (
            OP_PDF_READ_BUILT,
            Stage::Connect,
            protocol_operator(
                "op-pdf-read",
                "Read the text of a PDF",
                "Load the text and metadata of a PDF into a table with a row for each page",
            ),
        ),
        (
            OP_EVTX_READ_BUILT,
            Stage::Connect,
            protocol_operator(
                "op-evtx-read",
                "Read a Windows event log",
                "Load a Windows event log into a table with a row for each event",
            ),
        ),
        (
            OP_BUN_BUILT,
            Stage::Shape,
            script_operator(
                "op-bun",
                "Run a JavaScript or TypeScript script",
                "Execute a digest-pinned JavaScript or TypeScript file with Bun, its npm packages pinned and its assets declared",
            ),
        ),
        (
            OP_UVR_BUILT,
            Stage::Shape,
            script_operator(
                "op-uvr",
                "Run an R script",
                "Execute a digest-pinned R script with uvr, its R version and CRAN packages pinned and its assets declared",
            ),
        ),
        (
            OP_STANDARDISE_CONTACT_BUILT,
            Stage::Shape,
            table_operator(
                "op-standardise-contact",
                "Standardise names and phone numbers",
                "Split people's names into given name, family name and other parts, and write phone numbers in one form with a valid flag",
            ),
        ),
        (
            OP_PARSE_INTERNATIONAL_ADDRESS_BUILT,
            Stage::Shape,
            table_operator(
                "op-parse-international-address",
                "Split international addresses",
                "Split addresses from any country into house number, road, city, postcode and other parts, one column each",
            ),
        ),
        (
            OP_RECONCILE_BUILT,
            Stage::Model,
            table_operator(
                "op-reconcile",
                "Match names to a reference service",
                "Look up each value of a column in a reference service and keep the best match, its score and whether it needs review",
            ),
        ),
        (
            OP_OPENDAL_PUT_BUILT,
            Stage::Publish,
            protocol_operator(
                "op-opendal-put",
                "Send a file to a store",
                "Copy a file as it is to S3, Cloudflare R2, Google Cloud Storage, Azure Blob, FTP, SFTP or HDFS",
            ),
        ),
        (
            OP_ARCHIVE_CREATE_BUILT,
            Stage::Publish,
            protocol_operator(
                "op-archive-create",
                "Pack files into an archive",
                "Pack named or matched files into a zip, tar or gzipped tar archive",
            ),
        ),
        (
            OP_STATA_WRITE_BUILT,
            Stage::Publish,
            table_operator(
                "op-stata-write",
                "Write a Stata file",
                "Write a table to a Stata data file",
            ),
        ),
        (
            OP_GOOGLE_SHEETS_WRITE_BUILT,
            Stage::Publish,
            table_operator(
                "op-google-sheets-write",
                "Write to Google Sheets",
                "Replace what a sheet of a Google Sheets spreadsheet holds with a table",
            ),
        ),
        (
            OP_YDF_APPLY_BUILT,
            Stage::Model,
            script_operator(
                "op-ydf-apply",
                "Apply a saved decision forest",
                "Score a Parquet file with a decision forest an earlier YDF step saved, without its training data",
            ),
        ),
        (
            OP_SKLEARN_LINEAR_BUILT,
            Stage::Model,
            table_script_operator(
                "op-sklearn-linear",
                "Train a softmax regression or linear SVM with scikit-learn",
                "Train a softmax regression or a linear SVM with scikit-learn, and keep the model as a table to read or apply later",
            ),
        ),
        (
            OP_MODEL_STORE_BUILT,
            Stage::Model,
            protocol_operator(
                "op-model-store",
                "Save or load a model",
                "Save a trained model table to a folder, or load one back, refusing a model of another library or version",
            ),
        ),
        (
            OP_HMMLEARN_BUILT,
            Stage::Model,
            script_operator(
                "op-hmmlearn",
                "Find hidden states in sequences with hmmlearn",
                "Fit a hidden Markov model to the sequences in a Parquet file and write the most likely state of each row, and the model and each sequence's log-likelihood when asked",
            ),
        ),
        (
            OP_HIGHS_BUILT,
            Stage::Model,
            script_operator(
                "op-highs",
                "Solve an optimisation problem with HiGHS",
                "Find the best values for a set of decisions under limits, as a linear, mixed-integer or quadratic problem held in Parquet files",
            ),
        ),
        (
            OP_SKLEARN_MLP_BUILT,
            Stage::Model,
            script_operator(
                "op-sklearn-mlp",
                "Train a neural network with scikit-learn",
                "Train a small neural network for classification or regression on a Parquet file with scikit-learn, save it, and write its predictions when asked",
            ),
        ),
        (
            OP_RULES_BUILT,
            Stage::Model,
            script_operator(
                "op-rules",
                "Find rules that describe a group",
                "Find rules that describe a labelled group in a Parquet file, as SQL conditions with their support and precision",
            ),
        ),
        (
            OP_REDUCE_COLUMNS_BUILT,
            Stage::Model,
            protocol_operator(
                "op-reduce-columns",
                "Reduce many columns to a few",
                "Reduce many numeric columns of a Parquet file to a few with PCA, truncated SVD or t-SNE, keeping the PCA or SVD fit for appended rows",
            ),
        ),
        (
            OP_DATABASE_WRITE_BUILT,
            Stage::Publish,
            table_operator(
                "op-database-write",
                "Write to a database",
                "Write a table to a table in a database, replacing its rows or adding the ones it does not hold yet",
            ),
        ),
    ]
}

thread_local! {
    static TEST_OPERATOR_VERBS: RefCell<Vec<(Stage, VerbEntry)>> = const { RefCell::new(Vec::new()) };
}

/// Run `f` with `verbs` temporarily registered as built operator verbs on the
/// current thread, restoring the previous list when `f` returns or unwinds.
#[doc(hidden)]
pub fn with_test_operator_verbs<R>(verbs: Vec<(Stage, VerbEntry)>, f: impl FnOnce() -> R) -> R {
    struct Restore(Vec<(Stage, VerbEntry)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            TEST_OPERATOR_VERBS.with(|cell| {
                *cell.borrow_mut() = std::mem::take(&mut self.0);
            });
        }
    }
    let previous = TEST_OPERATOR_VERBS.with(|cell| {
        let mut guard = cell.borrow_mut();
        let prev = guard.clone();
        guard.extend(verbs);
        prev
    });
    let _restore = Restore(previous);
    f()
}

/// Whether temporary test operator verbs are active on the current thread.
#[doc(hidden)]
#[must_use]
pub fn has_test_operator_verbs() -> bool {
    TEST_OPERATOR_VERBS.with(|cell| !cell.borrow().is_empty())
}

/// The entries of the packaged operators that are built, in stage order:
/// empty in production until an operator's slot flips on.
#[must_use]
pub fn operator_verbs() -> Vec<VerbEntry> {
    let mut verbs: Vec<VerbEntry> = all_operator_entries()
        .into_iter()
        .filter_map(|(built, _, entry)| built.then_some(entry))
        .collect();
    TEST_OPERATOR_VERBS.with(|cell| {
        for (_, entry) in cell.borrow().iter() {
            if !verbs
                .iter()
                .any(|existing| existing.longname == entry.longname)
            {
                verbs.push(entry.clone());
            }
        }
    });
    verbs
}

/// The stage of the work the operator verb `longname` belongs to.
#[must_use]
pub fn operator_stage(longname: &str) -> Option<Stage> {
    let from_test = TEST_OPERATOR_VERBS.with(|cell| {
        cell.borrow()
            .iter()
            .find(|(_, entry)| entry.longname == longname)
            .map(|(stage, _)| *stage)
    });
    from_test.or_else(|| {
        all_operator_entries()
            .into_iter()
            .find(|(_, _, entry)| entry.longname == longname)
            .map(|(_, stage, _)| stage)
    })
}

/// Whether `longname` is one of the operator verbs here, built or not.
#[must_use]
pub fn is_operator_verb(longname: &str) -> bool {
    operator_stage(longname).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::registry;

    /// Whether a Grid keystroke collides with a Global `cmd-` chord off the
    /// Mac, where `cmd-` is Control.
    fn collides_with_global_off_mac(grid_key: &str, global_key: &str) -> bool {
        global_key
            .strip_prefix("cmd-")
            .is_some_and(|rest| grid_key.strip_prefix("ctrl-") == Some(rest))
    }

    fn key_collisions(spec: &BindingSpec, other: &VerbEntry) -> bool {
        other.binding_specs.iter().any(|b| {
            (b.context == spec.context && b.keystrokes == spec.keystrokes)
                || (spec.context == BindingContext::Grid
                    && b.context == BindingContext::Global
                    && collides_with_global_off_mac(spec.keystrokes, b.keystrokes))
        })
    }

    #[test]
    fn no_operation_key_is_taken_in_its_context() {
        let entries = all_operation_entries();
        let registry = registry();
        // Verify the off-Mac check catches a Grid `ctrl-shift-h` against Global `cmd-shift-h`.
        let clash = grid("ctrl-shift-h");
        assert!(
            registry.iter().any(|v| key_collisions(&clash, v)),
            "ctrl-shift-h in Grid must collide with Global cmd-shift-h off the Mac"
        );
        for (_, entry) in &entries {
            for spec in &entry.binding_specs {
                let same = |other: &VerbEntry| {
                    other.longname != entry.longname && key_collisions(spec, other)
                };
                let in_registry: Vec<&str> = registry
                    .iter()
                    .filter(|v| same(v))
                    .map(|v| v.longname)
                    .collect();
                assert!(
                    in_registry.is_empty(),
                    "{}'s `{}` is {in_registry:?}'s too",
                    entry.longname,
                    spec.keystrokes
                );
                let among: Vec<&str> = entries
                    .iter()
                    .filter(|(_, other)| same(other))
                    .map(|(_, other)| other.longname)
                    .collect();
                assert!(
                    among.is_empty(),
                    "{}'s `{}` is {among:?}'s too",
                    entry.longname,
                    spec.keystrokes
                );
            }
        }
    }

    #[test]
    fn only_built_operations_join_the_registry() {
        let built: Vec<&str> = all_operation_entries()
            .iter()
            .filter(|(built, _)| *built)
            .map(|(_, entry)| entry.longname)
            .collect();
        let verbs: Vec<&str> = operation_verbs().iter().map(|v| v.longname).collect();
        assert_eq!(verbs, built);
        let registry = registry();
        for (is_built, entry) in all_operation_entries() {
            let held = registry
                .iter()
                .filter(|v| v.longname == entry.longname)
                .count();
            assert_eq!(held, usize::from(is_built), "{}", entry.longname);
        }
    }

    #[test]
    fn an_operations_verb_is_its_long_name_and_writes_nothing() {
        let long_names = [
            "hide-column",
            "rename-column",
            "derive-column",
            "cast-column",
            "summarise-rows",
            "dedupe-rows",
            "limit-rows",
            "sample-rows",
            "number-rows",
            "fill-rows",
            "expand-rows",
            "patch-rows",
            "fill-nulls",
            "join-tables",
            "append-rows",
            "join-positional",
            "set-operation",
            "compare-tables",
            "join-range",
            "join-fuzzy",
            "group-matches",
            "merge-tables",
            "pick-survivor",
            "pivot-table",
            "unpivot-table",
            "transpose-table",
            "rollup-rows",
            "window-column",
            "normalise-table",
            "split-table",
            "correlate-columns",
            "reorder-columns",
            "split-column",
            "promote-headers",
            "set-column-metadata",
            "encode-column",
            "scale-column",
            "map-schema",
            "cluster-values",
            "find-similar",
            "find-outliers",
            "find-itemsets",
            "evaluate-model",
            "build-features",
            "walk-graph",
            "fit-regression",
            "classify-neighbours",
            "resample-series",
            "read-delimited",
            "list-files",
            "generate-rows",
            "manage-ddl",
            "read-columnar",
            "read-elements",
            "parse-xml",
            "tokenise-text",
            "train-linear-model",
            "apply-model",
            "cluster-rows",
            "test-means",
            "test-groups",
            "test-counts",
            "parse-address",
            "embed-text",
            "train-text-classifier",
            "classify-text",
            "search-text",
            "write-file",
            "write-delimited",
            "write-json",
            "write-columnar",
            "read-yaml",
            "read-log",
            "read-ods",
            "read-google-sheet",
            "read-xml",
            "read-html-table",
            "write-xlsx",
            "write-xml",
            "write-html-table",
            "write-feed",
            "write-map",
            "make-geometry",
            "measure-geometry",
            "buffer-geometry",
            "transform-geometry",
            "overlay-geometry",
            "test-geometry-relation",
            "geocode-address",
            "grid-cell",
            "route-network",
            "join-spatial",
        ];
        let entries = all_operation_entries();
        let verbs: Vec<&str> = entries.iter().map(|(_, e)| e.longname).collect();
        assert_eq!(verbs, long_names);
        for (_, entry) in &entries {
            assert_eq!(entry.tier, CommandTier::View, "{}", entry.longname);
            assert!(is_operation_verb(entry.longname));
            assert!(entry.binding_specs.len() <= 1, "{}", entry.longname);
            assert_eq!(
                entry.is_bound(),
                entry.scores.is_some(),
                "{} must be scored iff bound",
                entry.longname
            );
            if let Some(scores) = entry.scores.as_ref() {
                for score in [scores.frequency, scores.mnemonic, scores.convention] {
                    assert!((1..=5).contains(&score), "{} score {score}", entry.longname);
                }
            }
        }
        assert!(!is_operation_verb("filter-rows-at-cursor"));
    }

    #[test]
    fn only_built_operators_join_the_registry_and_entries_are_well_formed() {
        let built_expected: Vec<&str> = all_operator_entries()
            .into_iter()
            .filter_map(|(built, _, entry)| built.then_some(entry.longname))
            .collect();
        let verbs: Vec<&str> = operator_verbs().iter().map(|v| v.longname).collect();
        assert_eq!(verbs, built_expected);
        let reg = registry();
        let mut seen_names = std::collections::BTreeSet::new();
        let mut seen_labels = std::collections::BTreeSet::new();
        for (built, stage, entry) in all_operator_entries() {
            assert!(
                entry.longname.starts_with("op-"),
                "{} should carry op- prefix",
                entry.longname
            );
            assert!(
                seen_names.insert(entry.longname),
                "duplicate operator verb {}",
                entry.longname
            );
            assert!(
                seen_labels.insert(entry.label),
                "duplicate operator label {}",
                entry.label
            );
            let held = reg.iter().filter(|v| v.longname == entry.longname).count();
            assert_eq!(
                held,
                usize::from(built),
                "{} presence in registry() must match its OP_*_BUILT flag",
                entry.longname
            );
            assert_eq!(entry.tier, CommandTier::View, "{}", entry.longname);
            assert_eq!(entry.status, VerbStatus::Built, "{}", entry.longname);
            assert_eq!(
                entry.is_bound(),
                entry.scores.is_some(),
                "{} must be scored iff bound",
                entry.longname
            );
            assert_eq!(operator_stage(entry.longname), Some(stage));
            assert!(is_operator_verb(entry.longname));
        }
    }

    #[test]
    fn with_test_operator_verbs_registers_and_restores_cleanly() {
        let (_, stage, entry) = all_operator_entries()
            .into_iter()
            .find(|(_, _, v)| v.longname == "op-ducklake-publish")
            .expect("op-ducklake-publish entry");
        assert!(!registry()
            .iter()
            .any(|v| v.longname == "op-ducklake-publish"));
        with_test_operator_verbs(vec![(stage, entry)], || {
            assert!(has_test_operator_verbs());
            assert!(registry()
                .iter()
                .any(|v| v.longname == "op-ducklake-publish"));
            let data_menu = crate::menus::menu_bar()
                .into_iter()
                .find(|m| m.title == "Data")
                .expect("Data menu");
            assert!(data_menu.items.iter().any(|i| matches!(
                i,
                crate::menus::MenuItem::Command {
                    longname: "op-ducklake-publish",
                    asks: true
                }
            )));
        });
        assert!(!has_test_operator_verbs());
        assert!(!registry()
            .iter()
            .any(|v| v.longname == "op-ducklake-publish"));
    }
}
