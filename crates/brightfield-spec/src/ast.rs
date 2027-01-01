//! The typed Rust AST for a parsed Mosaic 0.24.x spec.
//!
//! ## Structure vs enum split
//!
//! - **Structs**: `Spec`, `Meta`, `Config`, `PlotDefaults`, `DataSource`,
//!   `ParamNode`, `SelectionNode`, `Mark`, `Interactor`, `Input`, `PlotNode`,
//!   `ExpressionNode`.
//! - **Sealed enums (composition level)**: `Component`, `ValueOrParamRef<T>`.
//!
//! Vocabulary is carried by the `*Kind` enums from [`crate::vocab`]; node
//! structs are parameterised by a `kind` field rather than being enums
//! themselves, so per-mark typed option upgrades in future cards can extend
//! the struct additively.

use indexmap::IndexMap;

use crate::vocab::{
    ComponentKind, ImplStatus, InputKind, InteractorKind, LegendChannel, MarkKind,
    SelectionResolution,
};

/// Root node: everything a Mosaic YAML/JSON spec may contain.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Spec {
    /// `meta:` — title, description, version.
    pub meta: Option<Meta>,
    /// `data:` — named data sources. Insertion-ordered.
    pub data: IndexMap<String, DataSource>,
    /// `params:` — named params (literal values or selection declarations).
    pub params: IndexMap<String, ParamNode>,
    /// `config:` — open bag of Mosaic-wide configuration keys.
    pub config: Config,
    /// `plotDefaults:` — open bag of plot-level defaults.
    pub plot_defaults: PlotDefaults,
    /// Root composition component (the spec's visible layout).
    /// `None` iff the spec is a bare `data+params` file with no visible root.
    pub root: Option<Component>,
}

/// Typed accessors for the `meta:` block: `title`, `description`, `version`.
///
/// **Note:** spec constraint #4e narrowed `deny_unknown_fields` to Meta only,
/// and corpus-totality evidence (20/57 specs declare `meta.credit`, one uses
/// `meta.descriptions`) narrowed it further: unknown meta keys are now
/// collected as [`crate::parse::ParseWarning::UnknownOption`] rather than
/// producing a fatal error. The typed fields below are the contract we keep.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Meta {
    /// Human-readable title.
    pub title: Option<String>,
    /// Human-readable description.
    pub description: Option<String>,
    /// Declared Mosaic spec version (e.g. `0.24.0`). Compared against
    /// `SUPPORTED_MOSAIC_MAJOR_MINOR`.
    pub version: Option<String>,
}

/// `config:` — a newtype around an open bag. Spec constraint #4e narrowed
/// `deny_unknown_fields` to `Meta` only; `config:` carries Mosaic's
/// configuration library (e.g. `extensions: spatial`), not a
/// brightfield-owned schema. The wrapping struct keeps the "Config is a
/// struct" contract while the inner `IndexMap` admits the open shape.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Config(pub IndexMap<String, SpecValue>);

impl Config {
    /// Construct an empty Config.
    #[must_use]
    pub fn new() -> Self {
        Self(IndexMap::new())
    }

    /// True if no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Number of entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }
}

impl std::ops::Deref for Config {
    type Target = IndexMap<String, SpecValue>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for Config {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

/// `plotDefaults:` — newtype around an open bag of plot-level attributes
/// applied to every plot in the spec. Same reasoning as [`Config`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlotDefaults(pub IndexMap<String, SpecValue>);

impl PlotDefaults {
    /// Construct an empty PlotDefaults.
    #[must_use]
    pub fn new() -> Self {
        Self(IndexMap::new())
    }

    /// True if no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Number of entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }
}

impl std::ops::Deref for PlotDefaults {
    type Target = IndexMap<String, SpecValue>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for PlotDefaults {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

/// A named data source declared under `data:`.
#[derive(Debug, Clone, PartialEq)]
pub struct DataSource {
    /// The kind of source this is — see [`DataSourceKind`].
    pub kind: DataSourceKind,
    /// Extra keys beyond those covered by `kind` (e.g. `select`, `where`,
    /// `type`). Preserved verbatim so downstream query generation has what
    /// it needs without re-parsing the source.
    pub extras: IndexMap<String, SpecValue>,
}

/// The shape a `data:` entry takes on the wire.
#[derive(Debug, Clone, PartialEq)]
pub enum DataSourceKind {
    /// Entry is a string shorthand (`"SELECT ..."` or a table name).
    Shorthand(String),
    /// Entry has a `file:` key — loads from a file URL or path.
    File(String),
    /// Entry has a `query:` or inline SQL — materialised via DuckDB.
    Query(String),
    /// Entry is an inline array of row objects (or array-of-arrays), written
    /// alone or under `data:` beside its options.
    InlineRows(Vec<SpecValue>),
    /// Entry uses a `type:`-discriminated shape we accept but don't further
    /// classify in v1.
    Typed(String),
    /// Entry is an object with none of the above discriminators — kept in
    /// `extras` for downstream handling.
    Opaque,
}

/// A named `params:` entry. Either a literal value or a selection declaration.
#[derive(Debug, Clone, PartialEq)]
pub enum ParamNode {
    /// A literal value param (`params: { foo: 42 }` or
    /// `params: { domain: ['a','b'] }`).
    Value(SpecValue),
    /// A selection declaration: `{ select: <resolution>, ... }`.
    Selection(SelectionNode),
}

/// A selection declaration inside `params:`.
#[derive(Debug, Clone, PartialEq)]
pub struct SelectionNode {
    /// The resolution type (`crossfilter | intersect | single | union`).
    /// All four are implemented at the SQL-emit layer; an unrecognised name is
    /// a hard `ParseError::UnknownName`, never a stub.
    pub select: SelectionResolution,
    /// Status of the resolution name in the vocabulary registry.
    pub status: ImplStatus,
    /// Extra options (`cross`, `empty`, `include`, etc.) preserved verbatim.
    pub options: IndexMap<String, SpecValue>,
}

impl SelectionNode {
    fn switched_on(&self, key: &str) -> bool {
        matches!(self.options.get(key), Some(SpecValue::Bool(true)))
    }

    /// `empty: true`: with no clause the selection holds no rows, where one
    /// without it holds every row.
    #[must_use]
    pub fn holds_nothing_when_empty(&self) -> bool {
        self.switched_on("empty")
    }

    /// Whether a plot is left out of the clause it made itself. A
    /// `crossfilter` always does, whatever its `cross:` says.
    #[must_use]
    pub fn leaves_out_own_clause(&self) -> bool {
        self.select == SelectionResolution::Crossfilter || self.switched_on("cross")
    }

    /// The selections `include:` names, whose clauses this one also holds.
    #[must_use]
    pub fn includes(&self) -> Vec<&str> {
        match self.options.get("include") {
            Some(SpecValue::Param(param)) => vec![param.0.as_str()],
            Some(SpecValue::Array(items)) => items
                .iter()
                .filter_map(|item| match item {
                    SpecValue::Param(param) => Some(param.0.as_str()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }
}

/// The selections that hold each clause `name` is given: itself, then each that
/// includes it, directly or through another.
#[must_use]
pub fn selections_holding(params: &IndexMap<String, ParamNode>, name: &str) -> Vec<String> {
    let mut holding = vec![name.to_string()];
    let mut at = 0;
    while let Some(included) = holding.get(at).cloned() {
        for (other, node) in params {
            if let ParamNode::Selection(node) = node {
                if node.includes().contains(&included.as_str()) && !holding.contains(other) {
                    holding.push(other.clone());
                }
            }
        }
        at += 1;
    }
    holding
}

/// A lifted structural reference to a param or selection. Produced at parse
/// time from `"$name"` string forms and `{param: name}` object forms at
/// positions on the lift surface.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ParamRef(pub String);

impl ParamRef {
    /// Construct a new ParamRef from an identifier (without the leading `$`).
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    /// Canonical wire form: `$<name>`.
    #[must_use]
    pub fn to_wire(&self) -> String {
        format!("${}", self.0)
    }
}

/// A field-value position that may carry either a literal value or a lifted
/// param reference. This is the outermost wrapper applied to mark options,
/// interactor options, input options, and selected attribute positions.
#[derive(Debug, Clone, PartialEq)]
pub enum ValueOrParamRef<T> {
    /// A literal value (possibly containing nested `ParamRef`s via
    /// [`SpecValue::Param`]).
    Value(T),
    /// A structural param reference at the outer position.
    Param(ParamRef),
}

impl<T> ValueOrParamRef<T> {
    /// True if this value is a lifted `ParamRef`.
    #[must_use]
    pub fn is_param(&self) -> bool {
        matches!(self, Self::Param(_))
    }
}

/// A compositional component — the universal "thing that appears at the
/// root, inside a vconcat/hconcat, or as a plot item".
///
/// Sealed enum: every Mosaic composition form brightfield recognises appears
/// as a named variant. New forms require a registry edit.
#[derive(Debug, Clone, PartialEq)]
pub enum Component {
    /// A plot block (marks + interactors + legends with plot-level attrs).
    Plot(PlotNode),
    /// Horizontal layout of sub-components.
    HConcat(ConcatNode),
    /// Vertical layout of sub-components.
    VConcat(ConcatNode),
    /// Horizontal spacer.
    HSpace(SpaceNode),
    /// Vertical spacer.
    VSpace(SpaceNode),
    /// A standalone legend (external to any plot).
    Legend(LegendNode),
    /// A bare mark at the composition level.
    Mark(Mark),
    /// A bare interactor (rare; appears inside a plot normally).
    Interactor(Interactor),
    /// A standalone input widget.
    Input(Input),
}

/// A plot node — the `plot: [...]` component with sibling plot-level
/// attributes.
#[derive(Debug, Clone, PartialEq)]
pub struct PlotNode {
    /// The items inside `plot:` (marks, interactors, legends, nested plots).
    pub items: Vec<Component>,
    /// Plot-level attributes (`xDomain`, `width`, `height`, `colorScheme`,
    /// `name`, etc.) carried alongside the `plot:` key.
    pub attributes: IndexMap<String, SpecValue>,
}

/// An hconcat/vconcat node.
#[derive(Debug, Clone, PartialEq)]
pub struct ConcatNode {
    /// Sub-components in source order.
    pub items: Vec<Component>,
    /// Optional title declared alongside `hconcat:` / `vconcat:`.
    pub title: Option<String>,
}

/// An `hspace:` / `vspace:` component.
#[derive(Debug, Clone, PartialEq)]
pub struct SpaceNode {
    /// The spacer value (`1em`, `35`, etc.) as authored.
    pub value: SpecValue,
}

/// A standalone legend component (external to its plot, referencing by
/// `for: <plot-name>`).
#[derive(Debug, Clone, PartialEq)]
pub struct LegendNode {
    /// Which channel this legend displays (`color | opacity | symbol`).
    pub channel: LegendChannel,
    /// Status of the channel name in the registry.
    pub status: ImplStatus,
    /// All other fields (`label`, `for`, `as`, etc.).
    pub options: IndexMap<String, ValueOrParamRef<SpecValue>>,
}

/// A mark node. `options` is a flat bag per the staged typing decision.
#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    /// The mark kind.
    pub kind: MarkKind,
    /// Status of this mark in the vocabulary registry.
    pub status: ImplStatus,
    /// Data declaration (`data: { from: ..., filterBy: ... }` or inline).
    pub data: Option<MarkData>,
    /// All other channel/option slots. Each value may be a lifted ParamRef.
    pub options: IndexMap<String, ValueOrParamRef<SpecValue>>,
}

/// An interactor node.
#[derive(Debug, Clone, PartialEq)]
pub struct Interactor {
    /// The interactor kind.
    pub kind: InteractorKind,
    /// Status of this interactor in the registry.
    pub status: ImplStatus,
    /// All option slots. Each value may be a lifted ParamRef.
    pub options: IndexMap<String, ValueOrParamRef<SpecValue>>,
}

impl Interactor {
    /// The options a pan or zoom holds for each axis, x's first.
    pub const AXIS_OPTIONS: [(&'static str, &'static str); 2] = [("x", "y"), ("xfield", "yfield")];

    /// This interactor as it reads a plot whose x and y have changed places:
    /// its kind on the other axis, and each `x` or `y` it names under
    /// `channels:` the other. A pan or zoom's own `x:`, `y:`, `xfield:` and
    /// `yfield:` change places too, so it moves the selection it moved. `None`
    /// where the turned one is the same as this.
    #[must_use]
    pub fn turned(&self) -> Option<Self> {
        let mut turned = self.clone();
        if let Some(kind) = self.kind.on_the_other_axis() {
            turned.kind = kind;
            turned.status = kind.status();
        }
        let turn = |name: &mut SpecValue| {
            if let SpecValue::String(name) = name {
                match name.as_str() {
                    "x" => *name = "y".to_string(),
                    "y" => *name = "x".to_string(),
                    _ => {}
                }
            }
        };
        match turned.options.get_mut("channels") {
            Some(ValueOrParamRef::Value(SpecValue::Array(names))) => {
                names.iter_mut().for_each(turn);
            }
            Some(ValueOrParamRef::Value(name)) => turn(name),
            _ => {}
        }
        if self.kind.pans() {
            for (x, y) in Self::AXIS_OPTIONS {
                let (on_x, on_y) = (
                    turned.options.shift_remove(x),
                    turned.options.shift_remove(y),
                );
                turned.options.extend(on_x.map(|v| (y.to_string(), v)));
                turned.options.extend(on_y.map(|v| (x.to_string(), v)));
            }
        }
        (turned != *self).then_some(turned)
    }
}

/// An input widget node.
#[derive(Debug, Clone, PartialEq)]
pub struct Input {
    /// The input kind.
    pub kind: InputKind,
    /// Status of this input in the registry.
    pub status: ImplStatus,
    /// `as: $param` — the param this widget writes to.
    pub as_param: Option<ParamRef>,
    /// `from:` — the data source this widget reads from (e.g. menu options).
    pub from_source: Option<String>,
    /// `filterBy: $param` — a selection or param that filters this widget's data.
    pub filter_by: Option<ParamRef>,
    /// Remaining option slots (everything except `as`, `from`, `filterBy`).
    /// Each value may be a lifted ParamRef.
    pub options: IndexMap<String, ValueOrParamRef<SpecValue>>,
}

/// A mark-level data declaration. Either references a named source via
/// `from:`, or carries inline rows.
#[derive(Debug, Clone, PartialEq)]
pub enum MarkData {
    /// References a named `data:` entry by name.
    From {
        /// The data source name.
        ///
        /// `from: $param` is held as written, with its `$`: [`table_named`]
        /// says which table that is.
        source: String,
        /// `filterBy:` reference, lifted from `$param` at parse time.
        filter_by: Option<ParamRef>,
        /// Any other keys on the data object (`select`, `where`, etc.).
        extras: IndexMap<String, SpecValue>,
    },
    /// Inline array of row objects / arrays / values.
    Inline(Vec<SpecValue>),
}

impl MarkData {
    /// Whether this is an inline list of values, such as `[10, 50]`, and not of
    /// rows. A `{ date: '2024-02-01' }` and a `$param` are values.
    #[must_use]
    pub fn lists_values(&self) -> bool {
        let is_value = |item: &SpecValue| match item {
            SpecValue::Object(map) => {
                map.len() == 1 && matches!(map.get("date"), Some(SpecValue::String(_)))
            }
            SpecValue::Array(_) => false,
            _ => true,
        };
        matches!(self, Self::Inline(items) if !items.is_empty() && items.iter().all(is_value))
    }
}

/// The parameter a mark's `from: $param` takes its table from, or `None` when
/// `from` is the table's own name.
#[must_use]
pub fn table_param(from: &str) -> Option<&str> {
    crate::parse::dollar_ident(from)
}

/// The table a mark's `from` reads: the one its parameter names, or `from`
/// itself. `value` gives a parameter's value. A parameter that has none, or
/// whose value is not text, leaves `from` as written, so the query that fails
/// says which name was not found.
#[must_use]
pub fn table_named<'a>(from: &'a str, value: impl Fn(&str) -> Option<&'a SpecValue>) -> &'a str {
    match table_param(from).and_then(value) {
        Some(SpecValue::String(table)) => table,
        _ => from,
    }
}

/// [`table_named`], by the values the file gives its parameters.
#[must_use]
pub fn declared_table<'a>(from: &'a str, params: &'a IndexMap<String, ParamNode>) -> &'a str {
    table_named(from, |name| match params.get(name)? {
        ParamNode::Value(value) => Some(value),
        ParamNode::Selection(_) => None,
    })
}

/// Table reference for an input widget's `from:` option: either a single table
/// name (which may contain a literal dot or start with `$` to resolve via a
/// parameter) or a schema-qualified path such as `["my_schema", "my_table"]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableSource {
    /// Plain table name or `$param` reference, quoted as one identifier.
    Plain(String),
    /// Schema/catalog-qualified path, with each segment quoted separately and
    /// joined by `.`.
    Qualified(Vec<String>),
}

impl TableSource {
    /// Construct a plain (single-identifier or `$param`) table source.
    #[must_use]
    pub fn plain(name: impl Into<String>) -> Self {
        Self::Plain(name.into())
    }

    /// Construct a schema-qualified table source from path segments. A
    /// single-segment path becomes [`Self::Plain`].
    #[must_use]
    pub fn qualified(parts: Vec<String>) -> Option<Self> {
        match parts.len() {
            0 => None,
            1 => parts.into_iter().next().map(Self::Plain),
            _ => Some(Self::Qualified(parts)),
        }
    }

    /// Resolve the `from:` data source of an [`Input`] node, handling plain
    /// table names, `$param` references, and schema-qualified `[schema, table]`
    /// arrays.
    #[must_use]
    pub fn from_input(input: &Input) -> Option<Self> {
        if let Some(ref src) = input.from_source {
            return Some(Self::plain(src.clone()));
        }
        match input.options.get("from") {
            Some(ValueOrParamRef::Param(p)) => Some(Self::plain(format!("${}", p.0))),
            Some(ValueOrParamRef::Value(SpecValue::String(s))) => Some(Self::plain(s.clone())),
            Some(ValueOrParamRef::Value(SpecValue::Array(parts))) => {
                let names: Vec<String> = parts
                    .iter()
                    .filter_map(|v| match v {
                        SpecValue::String(s) => Some(s.clone()),
                        _ => None,
                    })
                    .collect();
                Self::qualified(names)
            }
            _ => None,
        }
    }

    /// Whether this source names a `$param` table reference whose target can
    /// change at runtime when the parameter is updated.
    #[must_use]
    pub fn is_param_ref(&self) -> bool {
        matches!(self, Self::Plain(name) if table_param(name).is_some())
    }

    /// Human-readable table label for logs, errors, and accessibility names.
    #[must_use]
    pub fn display_name(&self) -> String {
        match self {
            Self::Plain(name) => name.clone(),
            Self::Qualified(parts) => parts.join("."),
        }
    }
}

/// A tokenised SQL expression: interleaved literal spans and param refs.
///
/// For input `"x > $lo AND x < $hi"` the result is
/// `spans = ["x > ", " AND x < ", ""]`, `params = [ParamRef("lo"), ParamRef("hi")]`.
/// Invariant: `spans.len() == params.len() + 1`.
///
/// Spans outside literal param positions are preserved verbatim; `$` inside
/// single-quoted strings, double-quoted identifiers, line comments, and
/// block comments is treated as literal text (see [`crate::expr`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExpressionNode {
    /// Literal text between (and flanking) param refs.
    pub spans: Vec<String>,
    /// Param refs, in source order.
    pub params: Vec<ParamRef>,
}

impl ExpressionNode {
    /// A plain span with no param refs.
    #[must_use]
    pub fn literal(s: impl Into<String>) -> Self {
        Self {
            spans: vec![s.into()],
            params: Vec::new(),
        }
    }

    /// True if no param refs were found during tokenisation.
    #[must_use]
    pub fn is_literal(&self) -> bool {
        self.params.is_empty()
    }

    /// Reconstruct the original string (round-trips exactly when the tokeniser
    /// used only the `$ident` recognition rule).
    #[must_use]
    pub fn to_wire(&self) -> String {
        let mut out = String::new();
        for i in 0..self.spans.len() {
            out.push_str(&self.spans[i]);
            if i < self.params.len() {
                out.push('$');
                out.push_str(&self.params[i].0);
            }
        }
        out
    }
}

/// A self-aggregating channel transform — the typed form of a channel value
/// like `fill: {count:}` or `fill: {avg: score_value}` (hexbin /
/// self-aggregating cell). Mosaic marks such as hexbin carry the aggregate on
/// the channel itself; the lowerer turns it into a `GROUP BY` with the matching
/// SQL aggregate. Distinct from a plain column/literal/param channel — parsing
/// lifts a recognised single-key aggregate map to this form so a downstream
/// lowerer can dispatch on it and the renderer reads the aggregated column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AggregateFunc {
    /// `{count:}` — row count per group, or `{count: col}` — how many of the
    /// group's rows hold a value in `col`.
    Count,
    /// `{sum: col}`.
    Sum,
    /// `{avg: col}` (also spelled `{mean: col}`).
    Avg,
    /// `{min: col}`.
    Min,
    /// `{max: col}`.
    Max,
}

impl AggregateFunc {
    /// Look up by wire key. `mean` is an accepted alias for `avg`. Returns
    /// `None` for names outside the recognised aggregate set (the caller warns).
    #[must_use]
    pub fn from_wire(wire: &str) -> Option<Self> {
        match wire {
            "count" => Some(Self::Count),
            "sum" => Some(Self::Sum),
            "avg" | "mean" => Some(Self::Avg),
            "min" => Some(Self::Min),
            "max" => Some(Self::Max),
            _ => None,
        }
    }

    /// Canonical wire key (as it re-serialises). `Avg` canonicalises to `avg`.
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Count => "count",
            Self::Sum => "sum",
            Self::Avg => "avg",
            Self::Min => "min",
            Self::Max => "max",
        }
    }
}

/// A generic spec value — the building block of options bags and inline data.
///
/// This is analogous to `serde_json::Value` plus parser-lifted variants:
/// `Param` for `$param` references found at non-outermost positions,
/// `Expression` for tokenised SQL strings, and `Aggregate` for a
/// self-aggregating channel transform (`{count:}` / `{avg: col}`).
/// `ValueOrParamRef<SpecValue>` is used at outer option-slot positions.
#[derive(Debug, Clone, PartialEq)]
pub enum SpecValue {
    /// YAML/JSON null.
    Null,
    /// Boolean.
    Bool(bool),
    /// Integer (fits in i64).
    Integer(i64),
    /// Floating-point.
    Float(f64),
    /// String.
    String(String),
    /// Array of values.
    Array(Vec<SpecValue>),
    /// Object (insertion-ordered map of values).
    Object(IndexMap<String, SpecValue>),
    /// Lifted `$param` reference at an interior position.
    Param(ParamRef),
    /// Tokenised SQL expression.
    Expression(ExpressionNode),
    /// A self-aggregating channel transform lifted from a recognised single-key
    /// aggregate map at a mark channel position (`{count:}`, `{avg: col}`).
    /// `column` is `None` for `count` (no source column) and `Some(col)` for
    /// the column-taking aggregates.
    Aggregate {
        /// The aggregate function.
        func: AggregateFunc,
        /// The source column. `None` for a `count` of rows.
        column: Option<String>,
    },
    /// A **positional** bin transform, lifted from `x: {bin: col}` /
    /// `y: {bin: col, steps: n}` / `x: {bin: {sql: expr}}` on a rect-family
    /// mark whose OTHER positional channel counts.
    ///
    /// Deliberately a separate variant rather than a widening of
    /// [`Self::Aggregate`]'s channel list: a bin is an interval and an
    /// aggregate is a scalar, and each reaches a positional channel through
    /// its OWN pair resolver (`parse::transforms::binned_histogram`,
    /// `parse::transforms::banded_aggregate`) rather than through
    /// `AGGREGATE_CHANNEL_FIELDS`, which stays `fill`/`r`. A shape neither
    /// takes, such as `seattle-temp.yaml`'s `y1: {max: …}`, is held as a
    /// [`Self::Transform`].
    Bin {
        /// What is binned: a source column, or an expression over the source's
        /// columns.
        operand: BinOperand,
        /// Mosaic's `steps:` bin-count **hint**, when the spec gave one. It
        /// selects the 1/2/5 × 10ⁿ step; it does not fix the bar count — see
        /// `binSpec` in `mosaic-sql`'s `transforms/util/bin-step.ts`.
        steps: Option<i64>,
    },
    /// A mark's **`sort:`** option, lifted from `sort: {y: -x, limit: 10}` on
    /// a kind that has a band axis — the ranked half of a ranked category bar.
    ///
    /// Lifted by the private `mark_sort` resolver in [`crate::parse`] and read
    /// by `brightfield-sql`'s `BarLowerer`, which turns it into an `ORDER BY`
    /// on the value channel's output column and a `LIMIT`.
    ///
    /// `channel` and `by` are held as written rather than re-derived from the
    /// mark kind, because serialisation sees a [`SpecValue`] and no kind: they
    /// are what lets `{y: -x}` be rebuilt from the lift, so parse → serialise
    /// → parse is idempotent.
    Sort {
        /// The channel whose order this sets — the mark's band axis (`y` on a
        /// `barX`).
        channel: String,
        /// The channel the order is read from — the mark's value axis (`x` on
        /// a `barX`).
        by: String,
        /// Whether the spec wrote the `-` prefix.
        descending: bool,
        /// `limit:`, when the spec wrote one.
        limit: Option<u64>,
    },
    /// A channel computed by a SQL expression or a transform that none of the
    /// forms above hold: `y: { median: v }`, `x: { sql: "a / b" }`. Lifted by
    /// [`crate::transform::read_channel`].
    Transform(Box<crate::transform::ComputedChannel>),
}

/// The values a positional [`SpecValue::Bin`] cuts into bins.
///
/// Mosaic's `bin` takes a `TransformField`, which is a column name or a
/// `SQLExpression` (`{sql: "…"}`) among other forms; these are the two this
/// parser lifts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BinOperand {
    /// A column of the mark's source, as written: `bin: delay`.
    Column(String),
    /// A SQL expression over the source's columns, as written in the `sql:`
    /// of `bin: {sql: "\"revenue\" / 1e9"}`.
    Expression(String),
}

impl BinOperand {
    /// The name the binned values carry out of the query: the column's own
    /// name, or the expression's text.
    ///
    /// A column bin's low edge is aliased back to its column, which is what
    /// names the axis and lets a navigation extent push under the `GROUP BY`.
    /// An expression has no column to go back to, so its text stands in.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Column(name) | Self::Expression(name) => name,
        }
    }

    /// The operand as SQL over the source's rows: the column as a quoted
    /// identifier, or the expression in parentheses so that an operator
    /// written around it cannot rebind its terms.
    #[must_use]
    pub fn sql(&self) -> String {
        match self {
            Self::Column(column) => format!("\"{}\"", column.replace('"', "\"\"")),
            Self::Expression(expr) => format!("({expr})"),
        }
    }
}

impl SpecValue {
    /// If this value is a string, return it.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }

    /// If this value is an object, return its map.
    #[must_use]
    pub fn as_object(&self) -> Option<&IndexMap<String, SpecValue>> {
        match self {
            Self::Object(m) => Some(m),
            _ => None,
        }
    }

    /// If this value is an array, return its items.
    #[must_use]
    pub fn as_array(&self) -> Option<&[SpecValue]> {
        match self {
            Self::Array(a) => Some(a),
            _ => None,
        }
    }
}

// Re-exports so downstream code that imports only from crate::ast doesn't
// also need to reach into crate::vocab.
pub use crate::vocab::{
    ComponentKind as ComponentKindRef, InputKind as InputKindRef,
    InteractorKind as InteractorKindRef, LegendChannel as LegendChannelRef,
    MarkKind as MarkKindRef, SelectionResolution as SelectionResolutionRef,
};

// Unused imports are unused; silence the trivial warning deterministically.
#[allow(unused_imports)]
use self::{
    ComponentKind as _, InputKind as _, InteractorKind as _, LegendChannel as _, MarkKind as _,
    SelectionResolution as _,
};

#[cfg(test)]
mod tests {
    use super::*;

    /// verification: `Component` is a sealed enum with no `Other`
    /// variant. Construction of each named variant compiles; no catch-all is
    /// available. The match below is exhaustive — adding a new variant
    /// without naming it here fails compilation.
    #[test]
    fn component_enum_is_sealed() {
        fn discriminator(c: &Component) -> &'static str {
            match c {
                Component::Plot(_) => "plot",
                Component::HConcat(_) => "hconcat",
                Component::VConcat(_) => "vconcat",
                Component::HSpace(_) => "hspace",
                Component::VSpace(_) => "vspace",
                Component::Legend(_) => "legend",
                Component::Mark(_) => "mark",
                Component::Interactor(_) => "interactor",
                Component::Input(_) => "input",
            }
        }
        let plot = Component::Plot(PlotNode {
            items: vec![],
            attributes: IndexMap::new(),
        });
        assert_eq!(discriminator(&plot), "plot");
    }

    /// verification: Mark / Interactor / Input are *structs* keyed by
    /// their respective `*Kind` enums — constructable with named fields here
    /// which compiles only if they are structs, not enums.
    #[test]
    fn mark_interactor_input_are_structs() {
        let _m = Mark {
            kind: MarkKind::Line,
            status: ImplStatus::Unimplemented,
            data: None,
            options: IndexMap::new(),
        };
        let _i = Interactor {
            kind: InteractorKind::IntervalX,
            status: ImplStatus::Unimplemented,
            options: IndexMap::new(),
        };
        let _u = Input {
            kind: InputKind::Table,
            status: ImplStatus::Unimplemented,
            as_param: None,
            from_source: None,
            filter_by: None,
            options: IndexMap::new(),
        };
    }

    #[test]
    fn paramref_to_wire() {
        assert_eq!(ParamRef::new("brush").to_wire(), "$brush");
    }
}
