//! The shell's chart vocabulary, as data — **the registry the running binary
//! reads**, not a fixture.
//!
//! [`brightfield_workbench::registry::ChartKind`] makes a chart kind a value:
//! an icon, a gloss, the slots it takes and a builder that turns bound columns
//! into a spec. [`registry`] is the instance this **process** reads, as opposed
//! to one a test stands up: [`crate::data_file`] chooses a first look out of it
//! and emits that kind's spec, and [`crate::app::ChartDoc`] hands it to the
//! chart pane through [`brightfield_workbench::item::ModuleHost`]. Both routes
//! are held by tests that take a kind away and watch the outcome change.
//!
//! # What a kind's spec *is* here
//!
//! Spec **source** — the body of a Brightfield YAML document, ready to have a
//! `meta:` and a `data:` block written above it. `String` is the spec type for
//! the reason [`crate::ranked_bars::chart_kind`] already chose it: the thing a
//! chart kind produces in this shell is a document the composer parses, and a
//! structured intermediate would be a second spec language to keep in step with
//! the first.
//!
//! Three consequences, and each is a contract a new kind has to keep:
//!
//! - the source is a **self-contained top-level fragment**: the picture's
//!   `plot:` or `hconcat:` key, plus whatever else that picture's instructions
//!   need declared beside them at the top level — a `params:` entry for a
//!   selection its interactors bind, say. So the caller can concatenate it
//!   under a `data:` block without knowing which kind built it;
//! - it **loads clean**: the composed document's diagnostics carry nothing
//!   advisory, because the window raises those as a banner over the picture. A
//!   block whose interactor binds a name it neither declares nor reads draws a
//!   chart and tells the reader, in the same frame, that one of its
//!   instructions had no effect.
//!   `no_kinds_block_asks_for_something_the_load_says_had_no_effect` is what
//!   says so;
//! - it reads the source named [`crate::data_file::SOURCE`], because this
//!   registry's kinds are the ones the shell offers over the **one** table it
//!   synthesises a document for. A kind wanting a different table takes its
//!   own emitter, the way [`crate::ranked_bars::RankedCategoryBars::plot_yaml`]
//!   does.
//!
//! # Declaration order is the preference order
//!
//! [`ChartKindRegistry::applicable`] answers in declaration order, and a caller
//! with no opinion takes the first. So the order below is the product
//! judgement about what a table nobody has described should open as, stated
//! once, where the kinds are.

use std::fmt::Write as _;
use std::sync::OnceLock;

use brightfield_engine::ColumnProfile;
use brightfield_workbench::registry::{
    ChartKind, ChartKindId, ChartKindRegistry, Field, FieldSlot, FieldType,
};
use brightfield_workbench::Icon;

use crate::data_file::{ROWS, SOURCE};

/// A numeric column's distribution: `rectY` over its bin edges, counted.
pub const BINNED_HISTOGRAM: ChartKindId = ChartKindId::new("binned-histogram");
/// A dated column's rows counted per day, in time order: `barY` over a band of
/// days.
pub const COUNTS_OVER_TIME: ChartKindId = ChartKindId::new("counts-over-time");
/// A measure drawn against a date or another measure: `lineY`, one line per
/// category when one is bound.
pub const LINE_OVER_TIME: ChartKindId = ChartKindId::new("line-over-time");
/// Two categories crossed and counted: `cell` over a pair of band axes.
pub const COUNT_GRID: ChartKindId = ChartKindId::new("count-grid");
/// Two measures related: `dot` over a pair of quantitative axes.
pub const SCATTER: ChartKindId = ChartKindId::new("scatter");
/// A coordinate pair plotted as points on a projected map: `dot` over longitude
/// and latitude drawn through `projectionType`, with a labelled graticule in
/// place of the cartesian axes.
pub const POINT_MAP: ChartKindId = ChartKindId::new("point-map");
/// A column of countries drawn as a world map, each country filled by its
/// rows: a `geo` layer over the table joined to the bundled countries.
pub const CHOROPLETH: ChartKindId = ChartKindId::new("choropleth");

/// The widest **category** axis this registry will cross: a `distinct ×
/// distinct` grid past this on either side is a wall of cells rather than a
/// picture.
///
/// A property of the **field list**, not of a slot — a slot declares types, and
/// "too many categories to read" is a cardinality. So it is applied by
/// [`fields_of`], which is where the column profiles are.
///
/// The number was argued for over `distinct × distinct`, and [`fields_of`]
/// applies it to the **categories** — which includes the one-axis
/// [`crate::ranked_bars`], whose bars are as unreadable past it as a grid's
/// cells are. A lone temporal column is not a category and does not meet it:
/// a year of daily readings is not a wall of cells but the ordinary shape of a
/// time series, and applying the ceiling to it is what refused a date its
/// picture. See [`counts_over_time`], which takes its column at any width.
const GRID_MAX_DISTINCT: u64 = 60;

/// The one column a histogram bins.
///
/// A single required slot, so [`ChartKind::accepts`] answers yes for any table
/// carrying a measure and no for a table of names — the applicability rule the
/// first-look chooser needs, as data rather than as a branch.
const HISTOGRAM_SLOTS: &[FieldSlot] = &[FieldSlot::required("x", &[FieldType::Quantitative])];

/// The two measures a scatter relates, x before y.
///
/// Both required, so [`ChartKind::accepts`] answers yes for a table carrying a
/// second measure and no for a table carrying one — a lone measure has a
/// distribution and no relationship, and the test over that refusal is
/// `a_table_with_one_measure_admits_no_scatter` in
/// `crates/brightfield-shell/tests/scatter_kind.rs`.
///
/// # Which column fills which slot
///
/// [`ChartKind::bind`] is first fit in slot order and [`fields_of`] hands the
/// measures over first, in the table's own order. So **x is the table's first
/// measure and y is its second** — the same ordering rule [`fields_of`] already
/// documents for the one-slot kinds, applied to two slots rather than to one,
/// which is why it is not a second rule for a reader to learn. No name, range or
/// correlation is consulted; `a_scatters_axes_are_the_tables_first_two_measures`
/// is the test, and it reorders the columns to show the rule is the order rather
/// than the names.
const SCATTER_SLOTS: &[FieldSlot] = &[
    FieldSlot::required("x", &[FieldType::Quantitative]),
    FieldSlot::required("y", &[FieldType::Quantitative]),
];

/// The two measures a point map plots, longitude before latitude.
///
/// Both required, for the reason [`SCATTER_SLOTS`] gives: one column alone has
/// no partner to pair it with. Unlike the scatter's `x`/`y`, **which column
/// fills which slot is not the table's own order** — a point map is built
/// from [`crate::dashboard::coordinate_pair`] and nowhere else, which names
/// the longitude and the latitude explicitly and binds them in that order, so
/// `bind`'s first-fit is not left to guess between two otherwise-identical
/// quantitative fields.
const POINT_MAP_SLOTS: &[FieldSlot] = &[
    FieldSlot::required("lon", &[FieldType::Quantitative]),
    FieldSlot::required("lat", &[FieldType::Quantitative]),
];

/// The ink the ghost layer is drawn in — the warm-gray border step of the
/// design system's generated gray scale,
/// [`meridian_design::scales::GRAY_LIGHT`].
///
/// A token rather than a hex constant, so a palette regeneration moves the
/// ghost with the rest of the chart's ink instead of leaving it behind. The
/// emitter spells it out with [`meridian_design::colour::Rgba::hex`], which
/// round-trips the scale's own 8-bit channels exactly — so the colour reaching
/// the canvas is the token's, not an approximation of it.
///
/// **This step rather than a lighter one**, and a pixel test is what decides
/// it: the reading in `crates/brightfield-shell/tests/ghosted_histogram.rs`
/// tells ghost ink from chart chrome by per-channel distance, and the plot
/// frame's own baseline is drawn from a step of this same scale. A ghost close
/// enough to that step to sit inside the tolerance would turn the reading into
/// a reading of the gridlines, so
/// `the_registrys_ghost_ink_is_not_the_charts_own_chrome` holds the separation
/// rather than this comment asserting it.
const GHOST_INK: meridian_design::colour::Rgba = meridian_design::scales::GRAY_LIGHT[7];

/// The crossfilter selection this registry's blocks drive and read.
///
/// **One name for the kinds that declare one**, and that is the point of putting
/// it here rather than in each builder: two blocks composed into one document
/// cross-filter each other only while they name the same selection. Two private
/// names would compose into a dashboard whose tiles each filtered nothing but
/// themselves — and self-exclusion means that is a dashboard where brushing does
/// nothing at all.
///
/// The name is arbitrary and the **declaration** is not: a block writing `as:
/// $sel` on an interactor has to declare `sel` a `crossfilter` under `params:`,
/// because an undeclared selection is an `intersect`, under which a brushed
/// tile filters itself. [`crate::ranked_bars::Dashboard::to_spec`] declares the
/// same entry for the same reason.
const SELECTION: &str = "sel";

/// The two axes a count grid crosses. Both required: one category is a bar
/// chart, not a grid.
const GRID_SLOTS: &[FieldSlot] = &[
    FieldSlot::required("x", &[FieldType::Categorical]),
    FieldSlot::required("y", &[FieldType::Categorical]),
];

/// The one column a time series counts along. A single required slot, so
/// [`ChartKind::accepts`] answers yes for a dated column and no for a category
/// — the tests are `a_table_of_names_crosses_its_two_narrowest_categories`,
/// where a date is the first look a table of names admits, and
/// `one_category_opens_on_ranked_bars`, whose exact list of applicable kinds
/// this one is absent from.
const TIME_SLOTS: &[FieldSlot] = &[FieldSlot::required("t", &[FieldType::Temporal])];

/// What a line over time draws: a date or a measure along x, a measure up y,
/// and a category, when the table has one, to split it into lines.
///
/// **Temporal is listed before quantitative on x**, and [`ChartKind::bind`]
/// prefers the type a slot lists first over the order of the columns. That is
/// what keeps a table of a date and two measures from drawing one measure
/// against the other: [`fields_of`] hands the measures over first, so a plain
/// first fit would put a measure on x and strand the date. A table with no date
/// puts its first measure on x and its second on y, as the scatter does.
const LINE_SLOTS: &[FieldSlot] = &[
    FieldSlot::required("x", &[FieldType::Temporal, FieldType::Quantitative]),
    FieldSlot::required("y", &[FieldType::Quantitative]),
    FieldSlot::optional("stroke", &[FieldType::Categorical]),
];

/// The shell's chart kinds, in preference order.
///
/// Built once per process. A `OnceLock` rather than a `const`: a
/// [`ChartKind`]'s `controls` is a function and its description a `&'static
/// str`, but [`ChartKindRegistry::new`] takes a `Vec` and asserts ids are
/// unique — which is a run-time check, deliberately (see its docs), so the
/// registry is a run-time value.
#[must_use]
pub fn registry() -> &'static ChartKindRegistry<String> {
    static KINDS: OnceLock<ChartKindRegistry<String>> = OnceLock::new();
    KINDS.get_or_init(|| ChartKindRegistry::new(kinds()))
}

/// The kinds [`registry`] is built from, in the order it declares them.
///
/// A function rather than the `vec![]` written inline where the registry is
/// built, so a test can stand up the same list with one kind taken out and
/// compare the two answers. `adding_the_scatter_moved_no_first_look` is that
/// test, and building its comparison registry from this list is what stops it
/// going stale the next time a kind is added: a second hand-written copy of the
/// order would keep passing while the shipped order moved underneath it.
fn kinds() -> Vec<ChartKind<String>> {
    vec![
        binned_histogram(),
        scatter(),
        point_map(),
        choropleth(),
        counts_over_time(),
        line_over_time(),
        count_grid(),
        ranked_category_bars(),
    ]
}

/// The kind registered for `id`, if this build has one.
#[must_use]
pub fn find(id: ChartKindId) -> Option<&'static ChartKind<String>> {
    registry().find(id)
}

/// Suffix [`rebind_source`] appends when a chart derives extra columns over a
/// Protocol table.
const DERIVED_SUFFIX: &str = "_derived";

/// Whether `source` is the synthetic derived-column view name
/// ([`rebind_source`]) for `table`.
#[must_use]
pub(crate) fn is_derived_source_of(source: &str, table: &str) -> bool {
    source
        .len()
        .checked_sub(DERIVED_SUFFIX.len())
        .is_some_and(|prefix_len| {
            source.is_char_boundary(prefix_len)
                && source[..prefix_len].eq_ignore_ascii_case(table)
                && source[prefix_len..].eq_ignore_ascii_case(DERIVED_SUFFIX)
        })
}

/// A spec written over [`SOURCE`], pointed at the table named `table` instead.
///
/// The kinds and the dashboard write the fixed source name, which is a file
/// opened on its own; a node in a graph is read by its table name. A mark's
/// `from:` naming [`SOURCE`] is rewritten to `table`, written exactly as given,
/// and the top-level `data:` entry that declared [`SOURCE`] is dropped, since
/// the table is declared where the node is. A `data:` block left empty goes
/// with it.
///
/// Where [`SOURCE`] is a query over the file read under [`ROWS`], because a
/// column is derived beside the file's own, the query is kept and reads `table`
/// in place of that file, the [`ROWS`] entry is dropped, and the query is
/// declared as `<table>_derived`, which the marks read: the node's table with
/// its derived columns, under a name that cannot be the table's own.
///
/// # Errors
///
/// When `spec` is not YAML, or serialising the rewrite fails.
pub fn rebind_source(spec: &str, table: &str) -> Result<String, String> {
    use serde_yaml::Value;

    fn rewrite(value: &mut Value, table: &str) {
        match value {
            Value::Mapping(map) => {
                for (key, child) in map.iter_mut() {
                    if key.as_str() == Some("from") && child.as_str() == Some(SOURCE) {
                        *child = Value::String(table.to_string());
                    } else {
                        rewrite(child, table);
                    }
                }
            }
            Value::Sequence(items) => items.iter_mut().for_each(|v| rewrite(v, table)),
            _ => {}
        }
    }

    let mut doc: Value = serde_yaml::from_str(spec).map_err(|e| format!("not YAML: {e}"))?;
    let mut read = table.to_string();
    if let Some(map) = doc.as_mapping_mut() {
        let emptied = map
            .get_mut("data")
            .and_then(Value::as_mapping_mut)
            .is_some_and(|data| {
                if let Some(Value::String(sql)) = data.get_mut(SOURCE) {
                    let rows = format!("\"{ROWS}\"");
                    let node = format!("\"{}\"", table.replace('"', "\"\""));
                    let query = sql.replace(&rows, &node);
                    data.remove(ROWS);
                    data.remove(SOURCE);
                    read = format!("{table}{DERIVED_SUFFIX}");
                    data.insert(Value::String(read.clone()), Value::String(query));
                } else {
                    data.remove(SOURCE);
                }
                data.is_empty()
            });
        if emptied {
            map.remove("data");
        }
    }
    rewrite(&mut doc, &read);
    serde_yaml::to_string(&doc).map_err(|e| format!("could not write the spec: {e}"))
}

/// [`rebind_source`], also rewriting any mark channel or `bin:` operand that
/// names a struct leaf field from `columns` into Mosaic's native
/// `{ sql: '"struct"."field"', label: "struct.field" }` form.
///
/// # Errors
///
/// As [`rebind_source`].
pub fn rebind_source_for_columns(
    spec: &str,
    table: &str,
    columns: &[ColumnProfile],
) -> Result<String, String> {
    use serde_yaml::{Mapping, Value};

    let bound = rebind_source(spec, table)?;
    let expanded = ColumnProfile::expand_struct_fields(columns);
    let struct_map: std::collections::BTreeMap<&str, String> = expanded
        .iter()
        .filter(|c| c.is_struct_field())
        .map(|c| (c.name.as_str(), c.sql_expr()))
        .collect();
    if struct_map.is_empty() {
        return Ok(bound);
    }

    fn rewrite_channels(value: &mut Value, map: &std::collections::BTreeMap<&str, String>) {
        const CHANNELS: &[&str] = &["x", "y", "fill", "stroke", "z", "r", "text", "fx", "fy"];
        match value {
            Value::Mapping(m) => {
                let is_mark = m.contains_key(Value::String("mark".to_string()));
                for (k, v) in m.iter_mut() {
                    if is_mark && k.as_str().is_some_and(|name| CHANNELS.contains(&name)) {
                        match v {
                            Value::String(name) => {
                                if let Some(sql) = map.get(name.as_str()) {
                                    let mut obj = Mapping::new();
                                    obj.insert(
                                        Value::String("sql".to_string()),
                                        Value::String(sql.clone()),
                                    );
                                    obj.insert(
                                        Value::String("label".to_string()),
                                        Value::String(name.clone()),
                                    );
                                    *v = Value::Mapping(obj);
                                }
                            }
                            Value::Mapping(inner) => {
                                if let Some(Value::String(name)) =
                                    inner.get(Value::String("bin".to_string()))
                                {
                                    if let Some(sql) = map.get(name.as_str()) {
                                        let mut sql_obj = Mapping::new();
                                        sql_obj.insert(
                                            Value::String("sql".to_string()),
                                            Value::String(sql.clone()),
                                        );
                                        inner.insert(
                                            Value::String("bin".to_string()),
                                            Value::Mapping(sql_obj),
                                        );
                                    }
                                }
                            }
                            _ => {}
                        }
                    } else {
                        rewrite_channels(v, map);
                    }
                }
            }
            Value::Sequence(items) => items.iter_mut().for_each(|v| rewrite_channels(v, map)),
            _ => {}
        }
    }

    let mut doc: Value = serde_yaml::from_str(&bound).map_err(|e| format!("not YAML: {e}"))?;
    rewrite_channels(&mut doc, &struct_map);
    serde_yaml::to_string(&doc).map_err(|e| format!("could not write the spec: {e}"))
}

/// A numeric column's distribution, **ghosted**: the unfiltered total behind
/// the filtered subset.
///
/// Two `rectY` layers over one table and one `x: { bin: }` / `y: { count: }`
/// transform — the lift
/// [`brightfield_spec::vocab::MarkKind::bins_positionally`] recognises, so the
/// aggregation happens in SQL and the picture is of the whole table rather than
/// of a sample of it. The first layer reads [`SOURCE`] straight and never
/// narrows; the second reads it through `filterBy:` the crossfilter selection
/// and lands on top in the default mark ink.
///
/// # Why two layers rather than one filtered one
///
/// Both layers share the plot's scales, so the count axis and the pixel mapping
/// are fixed by the total. A brushed tile therefore reads as a fraction of the
/// bars behind it. One filtered layer draws a perfectly good histogram after a
/// brush — right bars, right counts, rescaled axis — and gives the reader no
/// way to see what fraction of the data it is; it reads as a chart that redrew
/// itself. `examples/rect-bin-count-ghost.yaml` is the same device authored by
/// hand, and its header comment is the long form of this paragraph.
///
/// The alternative device is `select: highlight`, which draws the selected part
/// inside a single unfiltered bar (`examples/rect-bin-count-part-of-whole.yaml`).
/// It is not interchangeable with this one: it deemphasises non-matching rows
/// within one layer, so the ghost and the subset cannot be read as two
/// separately-scaled quantities.
///
/// # Why the plot also brushes
///
/// `select: intervalX` makes the tile a contributor to [`SELECTION`] and not
/// only a subscriber to it. A sweep resolves to an interval over the binned
/// column: `x: { bin: col }` draws on an axis in `col`'s own units, so a pixel
/// range on it inverts to a `col` range. `brightfield-spec`'s
/// `positional_column` is what reads that column out of the bin transform, and
/// `tests/ghosted_histogram.rs` drives a pointer sweep through the whole path
/// to the committed clause.
///
/// Without the interactor nothing in the document this kind composes can write
/// [`SELECTION`], so the second layer's `filterBy:` never narrows, the two
/// layers stay identical and the ghost is decoration.
///
/// A sweep here does not move this tile's own bars, and that is the design
/// rather than a dead control. Crossfilter self-exclusion drops a plot's own
/// clause from its own query, so the tile keeps its whole distribution while
/// whatever else subscribes to [`SELECTION`] narrows.
///
/// **The two-layer body is [`crate::dashboard::ghosted_histogram_body`]**,
/// shared with the dashboard tile of the same column. This builder wraps it
/// under its own `params:` header and passes it no frame, so the block keeps
/// its own default size and unpinned axis rather than the tile's fixed one.
fn binned_histogram() -> ChartKind<String> {
    ChartKind {
        id: BINNED_HISTOGRAM,
        icon: Icon("chart-bar"),
        description:
            "Bins a measure and counts the rows in each bin, the total behind the selection",
        slots: HISTOGRAM_SLOTS,
        controls: Vec::new,
        build: |bound, _options| {
            let column = yaml_quoted(bound.name("x").unwrap_or_default());
            let mut out = String::from("params:\n");
            let _ = writeln!(out, "  {SELECTION}: {{ select: crossfilter }}");
            out.push_str("plot:\n");
            out.push_str(&crate::dashboard::ghosted_histogram_body(
                "  ", SOURCE, &column, None, false, None,
            ));
            out
        },
    }
}

/// Two measures related, **ghosted**: the unfiltered cloud behind the filtered
/// subset.
///
/// The device a scatter answers *does this move with that* with — two `dot`
/// layers over one table, `x:` naming one measure and `y:` the other, with an
/// `intervalXY` producer so a rectangle swept over the cloud narrows whatever
/// else subscribes to [`SELECTION`].
///
/// # Where it sits in the preference order, and why no file opens differently
///
/// Second, behind [`binned_histogram`]. That position is a preference — once a
/// numeric table's distribution has been offered, relating two of its measures
/// is a better second answer than crossing two of its categories — and it is
/// **not** what keeps an already-shipped file opening as it did.
///
/// What keeps that is the slots. `binned-histogram` takes one quantitative slot
/// and this kind takes two, so a field list this kind binds is one that kind
/// binds as well, and `binned-histogram` is declared ahead of it. A chooser
/// taking the first applicable kind therefore cannot reach a scatter from any
/// position after the histogram, whatever else is added later.
/// `adding_the_scatter_moved_no_first_look` is the test, and it states that as a
/// comparison against the registry with this kind removed rather than as a claim
/// about the five kinds shipped today.
///
/// The generated dashboard is a second route and is closed by the same
/// declaration: [`crate::dashboard::single_column_kinds`] admits a kind with
/// exactly one required slot, and this one has two.
///
/// # Why two layers rather than one filtered one
///
/// The argument [`binned_histogram`] makes for a count axis, in two dimensions.
/// Both layers share the plot's scales, so the extent of the cloud is fixed by
/// the whole table: a brushed scatter reads as a subset of the points behind it
/// instead of as a cloud that redrew itself at a new scale. A lone filtered
/// layer would re-derive both domains from the rows that survived, which moves
/// every remaining dot under the pointer and leaves nothing on the page to judge
/// the fraction against.
fn scatter() -> ChartKind<String> {
    ChartKind {
        id: SCATTER,
        icon: Icon("chart-dots"),
        description:
            "Relates two measures as a cloud of dots, the whole cloud behind the selection",
        slots: SCATTER_SLOTS,
        controls: Vec::new,
        build: |bound, _options| {
            let x = bound.name("x").unwrap_or_default();
            let y = bound.name("y").unwrap_or_default();
            let mut out = String::from("params:\n");
            let _ = writeln!(out, "  {SELECTION}: {{ select: crossfilter }}");
            out.push_str("hconcat:\n");
            out.push_str(&scatter_tile(x, y, 2));
            out
        },
    }
}

/// The scatter device as one entry of a concat list, indented by `indent`
/// spaces, over [`SOURCE`] and the private `SELECTION` this module declares.
///
/// **One emitter, published**, for the reason
/// [`crate::dashboard::histogram_tile`]'s own header gives about the device it
/// emits: a picture written out in two places is held in step by prose, and
/// prose does not redden. The kind's builder above wraps this body under its own
/// `params:` header, and a caller composing a scatter beside other tiles asks
/// for the same string — so there is no second copy to keep honest.
///
/// It lives here rather than beside the dashboard's two emitters because that
/// module keys a tile by `TileForm`, one per kind a **single column** can fill,
/// and this device takes two columns. It is a concat entry that no generated
/// dashboard emits.
#[must_use]
pub fn scatter_tile(x: &str, y: &str, indent: usize) -> String {
    let pad = " ".repeat(indent);
    let (xq, yq) = (yaml_quoted(x), yaml_quoted(y));
    let mut out = String::new();
    let _ = writeln!(out, "{pad}- plot:");
    // The ghost, first so the subset covers it: the whole table, with no
    // `filterBy:` to narrow it.
    let _ = writeln!(out, "{pad}  - mark: dot");
    let _ = writeln!(out, "{pad}    data: {{ from: {SOURCE} }}");
    let _ = writeln!(out, "{pad}    x: {xq}");
    let _ = writeln!(out, "{pad}    y: {yq}");
    let _ = writeln!(out, "{pad}    fill: \"{}\"", GHOST_INK.hex());
    // The subset: the same pair of columns, through the selection, in the mark
    // ink a layer binding no colour channel takes.
    let _ = writeln!(out, "{pad}  - mark: dot");
    let _ = writeln!(
        out,
        "{pad}    data: {{ from: {SOURCE}, filterBy: ${SELECTION} }}"
    );
    let _ = writeln!(out, "{pad}    x: {xq}");
    let _ = writeln!(out, "{pad}    y: {yq}");
    // The producer: a rectangle swept over the cloud publishes an interval on
    // each axis into the shared selection. `intervalXY` rather than two
    // one-dimensional producers because a scatter's answer is a region, and
    // both of its axes are continuous columns a pixel range inverts through.
    let _ = writeln!(out, "{pad}  - select: intervalXY");
    let _ = writeln!(out, "{pad}    as: ${SELECTION}");
    // Plot attributes are siblings of `plot:`, so they sit at its indent — one
    // level deeper and they read as more options on the last interactor, which
    // is a spec that parses and does something else.
    let _ = writeln!(out, "{pad}  xLabel: {xq}");
    let _ = writeln!(out, "{pad}  yLabel: {yq}");
    let _ = writeln!(out, "{pad}  width: {}", crate::dashboard::TILE_WIDTH);
    let _ = writeln!(out, "{pad}  height: {}", crate::dashboard::TILE_HEIGHT);
    // A new scatter starts with its regions off. Two measures are not a map:
    // the outlines a density finds over them read as stair-step polygons laid
    // over the dots, where the reader asked to see the dots. The plot keeps
    // its switch, so the regions are one click away and the switch removes
    // the attribute when it turns them on.
    let _ = writeln!(
        out,
        "{pad}  {}: {}",
        brightfield_spec::parse::REGIONS_KEY,
        brightfield_spec::parse::REGIONS_OFF
    );
    out
}

/// A coordinate pair plotted as points, **ghosted and projected**: the
/// unfiltered cloud behind the filtered subset, drawn through a named map
/// projection with a graticule behind it.
///
/// [`scatter`] with two differences: the columns are longitude and latitude
/// rather than the table's first two measures, chosen by
/// [`crate::dashboard::coordinate_pair`] and not by this registry; and the plot
/// writes `projectionType: equirectangular`, so the shape a reader takes off it
/// is the world rather than a scatter that happens to be shaped like one.
///
/// # Why equirectangular, and why no `aspectRatio`
///
/// The plate carrée is the projection that says the least: `u = lon`,
/// `v = lat`, so the points land where an unprojected scatter of the same two
/// columns would put them. What it adds is a graticule — meridians and
/// parallels at a round step across the plot area, labelled in degrees along
/// its bottom and left edges — in place of the cartesian axes, which a
/// projected plot does not draw.
///
/// `aspectRatio: 1` is gone because a projection refuses it
/// (`ChannelMap::equal_aspect`, `ParseWarning::AspectRatioWithProjection`): a
/// projection has already answered which way the frame should stretch. Under
/// this projection the two answers coincide — the renderer aspect-fits the
/// projected bbox, and a degree of longitude and a degree of latitude are the
/// same planar unit — so the points do not move; the frame is what changes,
/// from axes to a labelled graticule.
///
/// A projection with a curved inverse is not a drop-in replacement here: the
/// `intervalXY` below inverts each axis's pixel independently to build its
/// filter, which is exact for this projection and for the other three
/// `ResolvedProjection::axes_invert_separately` names, and not defined for the
/// conics and azimuthals.
///
/// # Why two layers and a brush, same as the scatter
///
/// The device — ghost behind subset, `intervalXY` producing the shared
/// selection — is [`scatter_tile`]'s argument unchanged: both layers share the
/// plot's scales, so a brushed map reads as a subset of the points behind it,
/// and a rectangle swept over the cloud narrows whatever else subscribes to
/// [`SELECTION`]. `tests/point_map_kind.rs`'s gesture tier drives a real sweep
/// through `MeridianApp` the way `tests/scatter_kind.rs`'s does. The two layers
/// sit on ONE graticule, because the plot draws it from the scale set they
/// share rather than each layer drawing its own.
fn point_map() -> ChartKind<String> {
    ChartKind {
        id: POINT_MAP,
        icon: Icon("map-pin"),
        description:
            "Plots a coordinate pair on a projected map, the whole cloud behind the selection",
        slots: POINT_MAP_SLOTS,
        controls: Vec::new,
        build: |bound, options| {
            let lon = bound.name("lon").unwrap_or_default();
            let lat = bound.name("lat").unwrap_or_default();
            point_map_block(lon, lat, backdrop_of(options), &[])
        },
    }
}

/// The point-map device as one entry of a concat list, indented by `indent`
/// spaces, over [`SOURCE`] and the private `SELECTION` this module declares.
///
/// **One emitter, published** — [`scatter_tile`]'s own header gives the reason:
/// the kind's builder above wraps this body under its own `params:` header,
/// and [`crate::dashboard`] asks for the same string when it draws the joint
/// tile a coordinate pair earns, so there is no second copy to keep honest.
#[must_use]
pub fn point_map_tile(lon: &str, lat: &str, indent: usize) -> String {
    point_map_tile_sized(
        lon,
        lat,
        indent,
        crate::dashboard::TILE_WIDTH,
        crate::dashboard::TILE_HEIGHT,
        None,
    )
}

/// The option the [`POINT_MAP`] kind's [`ChartKind::build`] closure reads to
/// draw the countries table ([`crate::boundaries::COUNTRIES`]) behind its
/// points (`backdrop_layer`).
///
/// An option no control declares, so the chart pane never shows it. Direct
/// callers (`crate::dashboard::Dashboard` and `crate::four_square::suggestions`)
/// pass the resolved backdrop flag straight to `point_map_tile_with` and
/// `point_map_block` instead, deciding backdrop availability from
/// [`crate::boundaries::backdrop_allowed`] and the bundled offline fallback
/// ([`crate::boundaries::bundled_backdrop_copy`]).
pub const COUNTRIES_BACKDROP: &str = "countries-backdrop";

/// The option the [`POINT_MAP`] kind's [`ChartKind::build`] closure reads to
/// keep Antarctica when some points lie south of 60°S. Read beside
/// [`COUNTRIES_BACKDROP`].
pub const POINTS_BELOW_60S: &str = "points-below-60s";

/// The latitude below which a point is in the Southern Ocean or on Antarctica,
/// and the countries behind a map keep Antarctica for it.
pub const ANTARCTIC_LATITUDE: f64 = -60.0;

/// What `options` ask of the backdrop: `None` for no backdrop, or whether the points
/// reach below [`ANTARCTIC_LATITUDE`].
fn backdrop_of(options: &brightfield_workbench::registry::ModuleOptions) -> Option<bool> {
    options
        .is_on(COUNTRIES_BACKDROP)
        .then(|| options.is_on(POINTS_BELOW_60S))
}

/// The countries' fill: the design system's gray at step 10, which its light
/// and dark scales give almost the same value, as a wash. A spec carries a
/// colour as a literal and not as a token the renderer resolves per theme, so
/// one colour has to sit back in both: at this alpha it comes out close to
/// step 4 of the light scale over the light surface and close to step 4 of the
/// dark scale over the dark one, lighter than the ghost ink in light and darker
/// than it in dark.
const BACKDROP_FILL: meridian_design::colour::Rgba =
    meridian_design::scales::GRAY_LIGHT[9].with_alpha_u8(0x30);

/// The countries' borders: the page's own colour, so a border reads as a gap
/// between two shapes rather than as a line. Observable Plot's name for the page
/// behind a plot, which the renderer paints in the surface of the theme drawn.
const BACKDROP_STROKE: &str = "var(--plot-background)";

/// The world's countries as one `geo` layer of a plot, indented by `indent`
/// spaces at its `- mark:` line: [`crate::boundaries::COUNTRIES`] in a quiet
/// fill with hairline borders, for a map's points to be drawn over.
///
/// Unless `below_60s`, the layer filters out Antarctica (`iso_a3 <> 'ATA'`),
/// so a map whose points lie north of 60°S draws no shape for it.
///
/// It reads the whole table and no selection: the land does not narrow when a
/// brush does.
pub(crate) fn backdrop_layer(indent: usize, below_60s: bool) -> String {
    let pad = " ".repeat(indent);
    let countries = crate::boundaries::COUNTRIES;
    let mut out = String::new();
    let _ = writeln!(out, "{pad}- mark: geo");
    if below_60s {
        let _ = writeln!(out, "{pad}  data: {{ from: {countries} }}");
    } else {
        let _ = writeln!(
            out,
            "{pad}  data: {{ from: {countries}, filter: \"iso_a3 <> 'ATA'\" }}"
        );
    }
    let _ = writeln!(out, "{pad}  fill: \"{}\"", BACKDROP_FILL.hex());
    let _ = writeln!(out, "{pad}  stroke: \"{BACKDROP_STROKE}\"");
    let _ = writeln!(out, "{pad}  strokeWidth: 0.5");
    out
}

/// The projection the generated point-map tile draws through, as it is written
/// into the spec and as the map pane's header names it.
///
/// The plate carrée: `u = lon`, `v = lat`, so the `intervalXY` brush's per-axis
/// inverse is exact and the graticule's lines, and the labels naming them,
/// land on round numbers of degrees. Any other name here is a product decision
/// about what an analyst opening a file with coordinates in it should be shown,
/// not a threading job — the delivery takes all sixteen.
pub const POINT_MAP_PROJECTION: &str = "equirectangular";

/// [`point_map_tile`] at a declared size — the weight a constrained concat
/// shares its box out by. See [`crate::dashboard::HERO_WIDTH`].
///
/// With `backdrop` the countries are drawn first, behind both dot layers
/// (`backdrop_layer`); its value is whether the points reach below
/// [`ANTARCTIC_LATITUDE`].
#[must_use]
pub fn point_map_tile_sized(
    lon: &str,
    lat: &str,
    indent: usize,
    width: u32,
    height: u32,
    backdrop: Option<bool>,
) -> String {
    point_map_tile_with(lon, lat, indent, width, height, backdrop, &[])
}

/// Format one point-map coordinate channel value: a plain YAML-quoted column
/// name for top-level columns, or `{ sql: "...", label: "..." }` when `expr`
/// supplies a struct field SQL expression.
fn point_map_channel(column: &str, expr: Option<&str>) -> String {
    match expr {
        Some(sql) => format!(
            "{{ sql: {}, label: {} }}",
            yaml_quoted(sql),
            yaml_quoted(column)
        ),
        None => yaml_quoted(column),
    }
}

/// [`point_map_tile_sized`] with optional inferred identity columns attached to
/// the subset `dot` layer via Mosaic's `channels:` option so hovering a point
/// surfaces those fields alongside `lon` and `lat`.
#[must_use]
pub(crate) fn point_map_tile_with(
    lon: &str,
    lat: &str,
    indent: usize,
    width: u32,
    height: u32,
    backdrop: Option<bool>,
    tooltip_columns: &[String],
) -> String {
    point_map_tile_with_exprs(
        lon,
        None,
        lat,
        None,
        indent,
        width,
        height,
        backdrop,
        tooltip_columns,
    )
}

/// Like [`point_map_tile_with`], with optional DuckDB SQL expressions for
/// struct leaf coordinate fields (`lon_expr`, `lat_expr`).
#[must_use]
#[allow(clippy::too_many_arguments)]
pub(crate) fn point_map_tile_with_exprs(
    lon: &str,
    lon_expr: Option<&str>,
    lat: &str,
    lat_expr: Option<&str>,
    indent: usize,
    width: u32,
    height: u32,
    backdrop: Option<bool>,
    tooltip_columns: &[String],
) -> String {
    let pad = " ".repeat(indent);
    let (xq, yq) = (
        point_map_channel(lon, lon_expr),
        point_map_channel(lat, lat_expr),
    );
    let mut out = String::new();
    let _ = writeln!(out, "{pad}- plot:");
    // The land, first of all, so both clouds of points are drawn over it.
    if let Some(below_60s) = backdrop {
        out.push_str(&backdrop_layer(indent + 2, below_60s));
    }
    // The ghost, first so the subset covers it: the whole table, with no
    // `filterBy:` to narrow it.
    let _ = writeln!(out, "{pad}  - mark: dot");
    let _ = writeln!(out, "{pad}    data: {{ from: {SOURCE} }}");
    let _ = writeln!(out, "{pad}    x: {xq}");
    let _ = writeln!(out, "{pad}    y: {yq}");
    let _ = writeln!(out, "{pad}    fill: \"{}\"", GHOST_INK.hex());
    // The subset: the same pair of columns, through the selection, in the mark
    // ink a layer binding no colour channel takes.
    let _ = writeln!(out, "{pad}  - mark: dot");
    let _ = writeln!(
        out,
        "{pad}    data: {{ from: {SOURCE}, filterBy: ${SELECTION} }}"
    );
    let _ = writeln!(out, "{pad}    x: {xq}");
    let _ = writeln!(out, "{pad}    y: {yq}");
    if !tooltip_columns.is_empty() {
        let _ = writeln!(out, "{pad}    channels:");
        for col in tooltip_columns {
            let cq = yaml_quoted(col);
            let _ = writeln!(out, "{pad}      {cq}: {cq}");
        }
    }
    // The producer: a rectangle swept over the cloud publishes an interval on
    // each axis into the shared selection — the same two-dimensional device
    // the scatter's own tile writes.
    let _ = writeln!(out, "{pad}  - select: intervalXY");
    let _ = writeln!(out, "{pad}    as: ${SELECTION}");
    // Plot attributes are siblings of `plot:`, so they sit at its indent — one
    // level deeper and they read as more options on the last interactor, which
    // is a spec that parses and does something else. No `xLabel` or `yLabel`:
    // a projected plot draws no axes to title, and its graticule's labels say
    // what the coordinates are.
    //
    let _ = writeln!(out, "{pad}  width: {width}");
    let _ = writeln!(out, "{pad}  height: {height}");
    // The projection, at PLOT level — Mosaic's own vocabulary and the only
    // level it exists at. Every mark on the plot draws through it, so the ghost
    // and the subset cannot come to be in different coordinate systems.
    //
    // Last, because it is the attribute the shelf takes out when a column that
    // is not a coordinate goes on an axis, and puts back with the pair. The
    // chart file's text writer adds a line after a mapping's last entry, so a
    // projection written last returns to the line it was taken from.
    let _ = writeln!(out, "{pad}  projectionType: {POINT_MAP_PROJECTION}");
    out
}

/// A standalone point-map block (with its own `params:` and `hconcat:`),
/// carrying an optional countries backdrop and inferred tooltip identity
/// columns.
#[must_use]
pub(crate) fn point_map_block(
    lon: &str,
    lat: &str,
    backdrop: Option<bool>,
    tooltip_columns: &[String],
) -> String {
    point_map_block_with_exprs(lon, None, lat, None, backdrop, tooltip_columns)
}

/// Like [`point_map_block`], with optional DuckDB SQL expressions for struct
/// leaf coordinate fields (`lon_expr`, `lat_expr`).
#[must_use]
pub(crate) fn point_map_block_with_exprs(
    lon: &str,
    lon_expr: Option<&str>,
    lat: &str,
    lat_expr: Option<&str>,
    backdrop: Option<bool>,
    tooltip_columns: &[String],
) -> String {
    let mut out = String::from("params:\n");
    let _ = writeln!(out, "  {SELECTION}: {{ select: crossfilter }}");
    out.push_str("hconcat:\n");
    out.push_str(&point_map_tile_with_exprs(
        lon,
        lon_expr,
        lat,
        lat_expr,
        2,
        crate::dashboard::TILE_WIDTH,
        crate::dashboard::TILE_HEIGHT,
        backdrop,
        tooltip_columns,
    ));
    out
}

/// The column a choropleth fills countries from, and the measure it sums.
///
/// The country is a [`FieldType::Place`], a type [`fields_of`] does not give
/// a column, so the registry does not offer a choropleth for a column of text
/// by its type (`not_offered_without_a_country_column`): [`choropleth_offer`] reads the column as one of countries first,
/// by its label or its name. The measure is optional, and with none the map
/// counts each country's rows.
const CHOROPLETH_SLOTS: &[FieldSlot] = &[
    FieldSlot::required("country", &[FieldType::Place]),
    FieldSlot::optional("measure", &[FieldType::Quantitative]),
];

/// The one-hue ramp a choropleth fills its countries with, light to dark.
const CHOROPLETH_SCHEME: &str = "blues";

/// A column of countries as a filled world map.
///
/// The registry's form of the kind reads the join of [`SOURCE`] to the
/// countries, as the registry's kinds read [`SOURCE`]. A choropleth of a
/// Protocol's own table is made by [`choose_choropleth`], which records the
/// countries and the join in the Protocol first and builds the same block over
/// the join it recorded.
fn choropleth() -> ChartKind<String> {
    ChartKind {
        id: CHOROPLETH,
        icon: Icon("globe"),
        description: "Fills each country by its rows, joined to the world's countries",
        slots: CHOROPLETH_SLOTS,
        controls: Vec::new,
        build: |bound, _options| {
            let join = crate::boundaries::CountryJoin {
                step: crate::boundaries::join_step(SOURCE),
                key: "iso_a3".to_string(),
            };
            choropleth_block(&join, bound.name("measure"))
        },
    }
}

/// A choropleth over the join `join` as a self-contained block: one plot of
/// the countries behind (`backdrop_layer`, Antarctica left out), then a
/// `geo` layer over the joined table filled by its rows through the page's
/// selection, Antarctica left out of it too by the same filter on the join's
/// key, which Brightfield's lowering applies to the shapes as well. The layer
/// is filled by a count, or by the sum of `measure` when one is given, with a
/// tip, and a `select: toggle` into `SELECTION`. A `legend: color` names what
/// the fill's shades stand for, and the plot's `title` says what is counted or
/// summed per country ([`choropleth_title`]), so the map on the canvas and the
/// picture Share hands over both read without the shelf beside them.
///
/// The block writes no attribute of Brightfield's own, but only Brightfield
/// draws it: the joined table holds each row's code and not its outline, which
/// the Protocol's model says comes from the countries through that code, and
/// Brightfield's lowering reads it there. A reader without the model has no
/// outlines to draw.
#[must_use]
pub fn choropleth_block(join: &crate::boundaries::CountryJoin, measure: Option<&str>) -> String {
    let mut out = String::from("params:\n");
    let _ = writeln!(out, "  {SELECTION}: {{ select: crossfilter }}");
    out.push_str("hconcat:\n");
    out.push_str("  - plot:\n");
    // The countries first, so the filled ones are drawn over them, and a
    // country with no rows still has its shape.
    out.push_str(&backdrop_layer(4, false));
    let _ = writeln!(out, "    - mark: geo");
    let _ = writeln!(
        out,
        "      data: {{ from: {}, filter: \"{} <> 'ATA'\", filterBy: ${SELECTION} }}",
        yaml_quoted(&join.step),
        join.key
    );
    match measure {
        Some(measure) => {
            let _ = writeln!(out, "      fill: {{ sum: {} }}", yaml_quoted(measure));
        }
        None => {
            let _ = writeln!(out, "      fill: {{ count: }}");
        }
    }
    let _ = writeln!(out, "      stroke: \"{BACKDROP_STROKE}\"");
    let _ = writeln!(out, "      strokeWidth: 0.5");
    let _ = writeln!(out, "      tip: true");
    let _ = writeln!(out, "    - select: toggle");
    let _ = writeln!(out, "      as: ${SELECTION}");
    let _ = writeln!(out, "    - legend: color");
    let _ = writeln!(
        out,
        "    title: {}",
        yaml_quoted(&choropleth_title(measure))
    );
    let _ = writeln!(out, "    colorScheme: {CHOROPLETH_SCHEME}");
    let _ = writeln!(out, "    colorScale: linear");
    let _ = writeln!(out, "    projectionType: {POINT_MAP_PROJECTION}");
    out
}

/// The heading a choropleth's plot is written with: the measure it sums per
/// country, or the rows it counts when it sums none.
#[must_use]
pub fn choropleth_title(measure: Option<&str>) -> String {
    measure.map_or_else(
        || "Rows by country".to_owned(),
        |measure| format!("{measure} by country"),
    )
}

/// A choropleth offered for a table: the column it fills the countries from,
/// and whether it can be chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoroplethOffer {
    /// The column of countries.
    pub column: String,
    /// How the column names its countries.
    pub form: crate::boundaries::CountryForm,
    /// Which test found the column: `label` or `name`.
    pub rule: &'static str,
    /// The offer's line: the kind's own, and for a column of names, that names
    /// match less surely than codes.
    pub description: String,
    /// Why it cannot be chosen, when the Protocol is not one a form may add a
    /// step to: the forms' own sentence. `None` when it can be.
    pub greyed: Option<String>,
}

/// The name a refusal gives the choropleth, in the forms' sentences.
const CHOROPLETH_COMMAND: &str = "A choropleth";

/// The choropleth offered over a table of `columns`, or `None` when no column
/// holds countries (`crate::dashboard::country_column`).
///
/// `protocol` is the folder of the Protocol the table is in, when it is one a
/// form may add a step to, as a Save records a form's step into. With none,
/// such as a shared start's, the offer is greyed with the sentence a form says
/// there.
#[must_use]
pub fn choropleth_offer(
    columns: &[ColumnProfile],
    protocol: Option<&std::path::Path>,
) -> Option<ChoroplethOffer> {
    use brightfield_keys::availability::{Condition, Need};
    let (i, form, rule) = crate::dashboard::country_column(columns)?;
    let kind = choropleth();
    let description = if form == crate::boundaries::CountryForm::Name {
        format!(
            "{} by name, which matches less surely than a code",
            kind.description
        )
    } else {
        kind.description.to_string()
    };
    let greyed = protocol.is_none().then(|| {
        Need::Condition(Condition::ProtocolSource)
            .default_sentence()
            .replace("{command}", CHOROPLETH_COMMAND)
    });
    Some(ChoroplethOffer {
        column: columns[i].name.clone(),
        form,
        rule,
        description,
        greyed,
    })
}

/// What choosing a choropleth made: the block, the join it reads, and what it
/// wrote into the Protocol, which [`crate::boundaries::undo`] takes back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoroplethChoice {
    /// The block, as [`choropleth_block`] writes it over [`Self::join`].
    pub block: String,
    /// The join step the map reads.
    pub join: crate::boundaries::CountryJoin,
    /// What this choice wrote. Empty when the Protocol already held the
    /// countries and the join, as a second choice over the same table finds it.
    pub written: crate::boundaries::Written,
}

/// **Choose a choropleth of `table`**, a table of the Protocol in `protocol`
/// whose profile is `columns`, filled by its rows or by the sum of `measure`.
///
/// The Protocol is written first, through the steps a hand-built Protocol
/// would hold and the path a form's step is saved by: the countries and their
/// names as sources unless they are there ([`crate::boundaries::add_countries`]),
/// and the join of the country column to them, with its relationship in the
/// model ([`crate::boundaries::add_country_join`]). The join reads the table's
/// columns, so a table not yet made is made first by running the Protocol, as
/// a preview. Once something is written the Protocol is run again, so the map
/// has the tables it reads. A choice over a Protocol that holds all of it
/// already writes nothing and reuses what is there.
///
/// # Errors
///
/// The table has no column of countries; the Protocol is not one a form may
/// add a step to, with the forms' sentence; `measure` is not a number column
/// of the table; a run fails, with its log; or a write is refused, with its
/// reason. When a write or the run after it fails, what this choice wrote is
/// taken back.
pub fn choose_choropleth(
    runner: &crate::run::Runner,
    protocol: Option<&std::path::Path>,
    table: &str,
    columns: &[ColumnProfile],
    measure: Option<&str>,
) -> Result<ChoroplethChoice, String> {
    use crate::boundaries;
    let offer = choropleth_offer(columns, protocol)
        .ok_or_else(|| format!("{table} has no column of countries to draw a choropleth from"))?;
    if let Some(why) = offer.greyed {
        return Err(why);
    }
    let dir = protocol.expect("an offer that is not greyed has a Protocol");
    if let Some(measure) = measure {
        let number = columns
            .iter()
            .any(|c| c.name == measure && is_binnable_type(&c.type_name));
        if !number {
            return Err(format!(
                "{measure} is not a column of numbers in {table}, so a choropleth cannot sum it"
            ));
        }
    }
    if !boundaries::table_is_made(runner, dir, table) {
        crate::own_files::run_preview(dir, runner).map_err(|log| {
            format!("{table} could not be made, so it cannot be joined to the countries: {log}")
        })?;
    }
    // A profile carries no values of a text column, so a column read as two-letter codes is
    // read again from its values, now that the table is made.
    let form = if offer.form == boundaries::CountryForm::Alpha2
        && boundaries::values_are_three_long(runner, dir, table, &offer.column)
    {
        boundaries::CountryForm::Alpha3
    } else {
        offer.form
    };
    let before = boundaries::before(dir)?;
    let joined = boundaries::add_country_join(runner, dir, table, &offer.column, form);
    let written = boundaries::written_since(dir, &before)?;
    let taken_back = |why: String| match boundaries::undo(runner, dir, &written) {
        Ok(()) => why,
        Err(e) => format!("{why} What it wrote could not all be taken back: {e}"),
    };
    let join = joined.map_err(taken_back)?;
    if !written.steps.is_empty() {
        crate::own_files::run_preview(dir, runner).map_err(|log| {
            taken_back(format!(
                "the countries could not be joined to {table}, so nothing was kept: {log}"
            ))
        })?;
    }
    Ok(ChoroplethChoice {
        block: choropleth_block(&join, measure),
        join,
        written,
    })
}

/// A dated column's rows counted per day, **in time order**.
///
/// [`crate::dashboard::time_bars_tile`] over this registry's source, as a
/// self-contained top-level fragment — the same arrangement
/// [`ranked_category_bars`] uses, and for the same reason: the device is
/// emitted by one function, so the tile a dashboard lays out and the block this
/// kind builds cannot describe two different pictures.
///
/// # Why this device and not a histogram
///
/// A date is not binnable here — `is_binnable_type` says why, and the reason is
/// arithmetic rather than taste. So the picture a dated column gets is a count
/// per day over a **band** of days, which is what
/// [`brightfield_spec::vocab::MarkKind::band_aggregate_axes`] computes for a
/// `barY`: one `GROUP BY` on the column, one `COUNT(*)`, ordered by the column
/// itself.
///
/// **In time order, and uncapped**, which is the whole difference between this
/// and pointing [`ranked_category_bars`] at the same column. That kind writes
/// `sort: { y: -x, limit: 10 }`, so a year of daily readings would arrive as the
/// ten busiest days in descending order of count — every one of them true, and
/// the shape of the series gone. Writing no `sort:` is what asks
/// `brightfield-sql`'s `BarLowerer` for its band ordering instead, and that
/// ordering is ascending on the band column: chronological, for a column of
/// dates. `the_dates_tile_counts_in_time_order_and_drops_no_date` in
/// [`crate::dashboard`] is the test over the two absences.
fn counts_over_time() -> ChartKind<String> {
    ChartKind {
        id: COUNTS_OVER_TIME,
        icon: Icon("chart-bar"),
        description: "Counts the rows on each date, in time order, the total behind the selection",
        slots: TIME_SLOTS,
        controls: Vec::new,
        build: |bound, _options| {
            let column = bound.name("t").unwrap_or_default();
            let mut out = String::from("params:\n");
            let _ = writeln!(out, "  {SELECTION}: {{ select: crossfilter }}");
            let _ = writeln!(out, "hconcat:");
            out.push_str(&crate::dashboard::time_bars_tile(column, 2));
            out
        },
    }
}

/// A measure over a date, or over another measure, as lines.
///
/// `lineY` over [`SOURCE`], joining each series' points in increasing x. A
/// category bound to the optional `stroke` slot splits the table into one line
/// per value, coloured by it and named by a legend; with none the table is one
/// line in the default ink.
///
/// After [`counts_over_time`], so a table nobody has described still opens on
/// the counts, which take a date and no measure.
fn line_over_time() -> ChartKind<String> {
    ChartKind {
        id: LINE_OVER_TIME,
        icon: Icon("chart-line"),
        description: "Draws a measure along a date or another measure, one line per category",
        slots: LINE_SLOTS,
        controls: Vec::new,
        build: |bound, _options| {
            let x = bound.name("x").unwrap_or_default();
            let y = bound.name("y").unwrap_or_default();
            let (xq, yq) = (yaml_quoted(x), yaml_quoted(y));
            let mut out = String::from("plot:\n");
            let _ = writeln!(out, "  - mark: lineY");
            let _ = writeln!(out, "    data: {{ from: {SOURCE} }}");
            let _ = writeln!(out, "    x: {xq}");
            let _ = writeln!(out, "    y: {yq}");
            if let Some(stroke) = bound.name("stroke") {
                let _ = writeln!(out, "    stroke: {}", yaml_quoted(stroke));
                let _ = writeln!(out, "  - legend: color");
            }
            // Plot attributes are siblings of `plot:`, not of its marks.
            let _ = writeln!(out, "xLabel: {xq}");
            let _ = writeln!(out, "yLabel: {yq}");
            out
        },
    }
}

/// Two categories crossed and counted.
///
/// The answer for a table with no distribution to draw: `cell` over two band
/// axes with a counted fill, which is the shape a table of names admits.
fn count_grid() -> ChartKind<String> {
    ChartKind {
        id: COUNT_GRID,
        icon: Icon("chart-bar"),
        description: "Crosses two categories and counts the rows in each cell",
        slots: GRID_SLOTS,
        controls: Vec::new,
        build: |bound, _options| {
            let x = bound.name("x").unwrap_or_default();
            let y = bound.name("y").unwrap_or_default();
            let mut out = String::from("plot:\n");
            let _ = writeln!(out, "  - mark: cell");
            let _ = writeln!(out, "    data: {{ from: {SOURCE} }}");
            let _ = writeln!(out, "    x: {}", yaml_quoted(x));
            let _ = writeln!(out, "    y: {}", yaml_quoted(y));
            let _ = writeln!(out, "    fill: {{ count: }}");
            let _ = writeln!(out, "  - legend: color");
            out
        },
    }
}

/// [`crate::ranked_bars::chart_kind`] over this registry's source, as a
/// self-contained top-level fragment.
///
/// The declaration — id, icon, gloss, slot — is that module's, taken whole;
/// only the builder differs, and only in the three things this registry's spec
/// contract fixes that a placeholder cannot: the table the module counts over,
/// the `hconcat:` key that makes one module a document, and the `params:` entry
/// declaring the selection its interactors bind (see
/// [`SELECTION`]). Rebuilding the declaration here instead would be
/// a second copy of it, which is what a registry exists to end.
fn ranked_category_bars() -> ChartKind<String> {
    ChartKind {
        build: |bound, _options| {
            let column = bound.name("category").unwrap_or_default();
            let module = crate::ranked_bars::RankedCategoryBars::new(column);
            let mut out = String::from("params:\n");
            let _ = writeln!(out, "  {SELECTION}: {{ select: crossfilter }}");
            let _ = writeln!(out, "hconcat:");
            out.push_str(&module.plot_yaml(SOURCE, SELECTION, 2));
            out
        },
        ..crate::ranked_bars::chart_kind()
    }
}

// ---------------------------------------------------------------------------
// Columns → fields
// ---------------------------------------------------------------------------

/// The columns of a profiled table as fields a chart kind can be chosen for,
/// in the order a chooser should offer them.
///
/// Three decisions live here rather than in a slot, because a slot declares
/// *types* and these are about the values in a column:
///
/// - **eligibility.** A column is offered when its name survives both the
///   emitted SQL and the synthesised YAML unchanged, when it has a non-null
///   value, and when it has more than one distinct value — a constant column
///   bins to a single bar and crosses to a single row, which is a true picture
///   of nothing. A category is offered only up to the private
///   `GRID_MAX_DISTINCT` ceiling above; **a date is offered at any width**,
///   because a date is not a category and the ceiling is a bound on how many
///   categories a reader can tell apart.
/// - **a place on an axis.** A list, a map, a union, a struct too wide to take
///   apart and a geometry have none, so the private `is_nested_type` below
///   leaves them out: `a_type_with_no_place_on_an_axis_is_offered_no_field`.
/// - **order.** Measures first, in the table's own order; then dates, in the
///   table's own order; then categories, fewest distinct values first.
///   [`ChartKind::bind`] is first-fit in slot order, so this is what decides
///   *which* column fills a slot once the kind is chosen. `sort_by_key` is
///   stable, so two categories of equal width keep the table's own order rather
///   than an arbitrary one.
///
/// # What decides a column's [`FieldType`]
///
/// The DuckDB type, and in every case the question asked of it is *what can
/// this build draw*:
///
/// - the types the bin arithmetic can subtract and take a logarithm of are
///   measures — the private `is_binnable_type` below;
/// - `DATE` is [`FieldType::Temporal`], drawn by the kind registered under
///   [`COUNTS_OVER_TIME`];
/// - the **other** temporal types are offered nothing *of their own*, and that
///   is the one rule here written from a measurement rather than from an
///   argument. See `a_timestamp_band_puts_no_ink_on_the_page`: a `TIMESTAMP`
///   bound to a band axis puts **no** mark ink on the page, because
///   `brightfield-render`'s `positional_axis_class` reads it as continuous and
///   a bar has no band to stand on. The column such a table draws is a
///   different one — the bucket column [`crate::resample`] derives beside it,
///   offered as a temporal field by [`crate::dashboard`]. This function maps
///   the columns a table **has**; declaring a new one belongs to whoever writes
///   the `data:` block, which is the dashboard;
/// - every other type that is offered at all is a category.
#[must_use]
pub fn fields_of(columns: &[ColumnProfile]) -> Vec<Field> {
    let expanded = ColumnProfile::expand_struct_fields(columns);
    let columns = expanded.as_slice();
    let usable = || {
        columns
            .iter()
            .filter(|c| nameable(&c.name))
            .filter(|c| !crate::protocol_panels::is_lineage_column(&c.name))
            .filter(|c| c.non_null > 0 && c.distinct > 1)
            .filter(|c| !is_nested_type(&c.type_name))
    };

    let mut fields: Vec<Field> = usable()
        .filter(|c| is_binnable_type(&c.type_name))
        .map(|c| Field::new(&c.name, FieldType::Quantitative))
        .collect();

    fields.extend(
        usable()
            .filter(|c| is_date_type(&c.type_name))
            .map(|c| Field::new(&c.name, FieldType::Temporal)),
    );

    let mut categories: Vec<&ColumnProfile> = usable()
        .filter(|c| !is_binnable_type(&c.type_name))
        .filter(|c| !is_temporal_type(&c.type_name))
        .filter(|c| c.distinct <= GRID_MAX_DISTINCT)
        .collect();
    categories.sort_by_key(|c| c.distinct);
    fields.extend(
        categories
            .into_iter()
            .map(|c| Field::new(&c.name, FieldType::Categorical)),
    );

    fields
}

/// Whether a column name can be written into both the emitted SQL and the
/// synthesised YAML without changing what it names.
///
/// The emitted SQL quotes identifiers with `"`, and the spec is written as
/// YAML, so a name carrying a `"` or a control character has no faithful
/// spelling in either — and silently drawing a *different* column would be
/// worse than drawing none.
///
/// Reachable from [`crate::dashboard`] because the bucket column it derives for
/// a timestamp is not in any profile, so it is offered as a field without
/// passing through [`fields_of`] — and the rule it still has to keep is this
/// one.
pub(crate) fn nameable(name: &str) -> bool {
    !name.is_empty() && !name.contains('"') && !name.chars().any(char::is_control)
}

/// Whether a DuckDB column type can be **binned** — strictly the numeric
/// types.
///
/// Temporal types are deliberately out, and the exclusion is load-bearing
/// rather than cautious: the bin scheme is arithmetic (`max - min`, then a
/// logarithm of the span), and subtracting two DuckDB `DATE`s yields an
/// `INTERVAL`, which has no logarithm.
pub(crate) fn is_binnable_type(duckdb_type: &str) -> bool {
    let base = type_base(duckdb_type);
    matches!(
        base.as_str(),
        "TINYINT"
            | "SMALLINT"
            | "INTEGER"
            | "BIGINT"
            | "HUGEINT"
            | "UTINYINT"
            | "USMALLINT"
            | "UINTEGER"
            | "UBIGINT"
            | "UHUGEINT"
            | "FLOAT"
            | "REAL"
            | "DOUBLE"
            | "DECIMAL"
            | "NUMERIC"
    )
}

/// Whether a DuckDB column type holds whole numbers only.
pub(crate) fn is_integer_type(duckdb_type: &str) -> bool {
    matches!(
        type_base(duckdb_type).as_str(),
        "TINYINT"
            | "SMALLINT"
            | "INTEGER"
            | "BIGINT"
            | "HUGEINT"
            | "UTINYINT"
            | "USMALLINT"
            | "UINTEGER"
            | "UBIGINT"
            | "UHUGEINT"
    )
}

/// Whether a DuckDB column type is a **calendar date** — the one temporal type
/// this build draws a picture over.
///
/// `DATE` reaches `brightfield-render` as an Arrow `Date32`, which draws on a
/// time scale under dot, line and area marks and as a band of days under bar
/// and cell marks. Every other temporal type is [`is_temporal_type`]'s business
/// and gets no field at all — the test
/// `a_time_no_chart_here_draws_is_not_offered_a_band` names the spellings this
/// build refuses.
fn is_date_type(duckdb_type: &str) -> bool {
    type_base(duckdb_type) == "DATE"
}

/// Whether a DuckDB column type holds several values in one, or a shape: a
/// list, a map, a union, a struct too wide to take apart, a geometry. None has
/// a place on an axis.
pub(crate) fn is_nested_type(duckdb_type: &str) -> bool {
    duckdb_type.trim_end().ends_with(']')
        || matches!(
            type_base(duckdb_type).as_str(),
            "MAP" | "UNION" | "STRUCT" | "GEOMETRY"
        )
}

/// Whether a line, a dot or an area can stand at a column's moments: a date,
/// or a timestamp in microseconds. `brightfield-render` places no time of day
/// and none of the other precisions.
pub(crate) fn is_placed_in_time(duckdb_type: &str) -> bool {
    matches!(
        type_base(duckdb_type).as_str(),
        "DATE" | "DATETIME" | "TIMESTAMP" | "TIMESTAMPTZ"
    )
}

/// Whether a DuckDB column type holds a **moment or a period in time**, date
/// included.
///
/// Read by [`fields_of`] to keep the temporal types it cannot draw out of the
/// category list, where they would otherwise be offered a band axis they put no
/// ink on. `DATETIME` is DuckDB's own alias for `TIMESTAMP`, and the
/// suffixed forms are its other precisions.
pub(crate) fn is_temporal_type(duckdb_type: &str) -> bool {
    matches!(
        type_base(duckdb_type).as_str(),
        "DATE"
            | "TIME"
            | "TIMETZ"
            | "DATETIME"
            | "TIMESTAMP"
            | "TIMESTAMPTZ"
            | "TIMESTAMP_S"
            | "TIMESTAMP_MS"
            | "TIMESTAMP_NS"
    )
}

/// A DuckDB type name reduced to the name the predicates above match on:
/// upper-cased, trimmed, without a width or precision, and with the spelled-out
/// time-zone suffix folded onto the short one DuckDB also accepts.
///
/// One function rather than a copy of the same calls per predicate. Two tests
/// between them hold the case, the width and the fold:
/// `a_columns_field_type_follows_what_can_be_binned` asks for `DECIMAL(10,2)`
/// and for ` integer `, which is the case and the width;
/// `a_time_no_chart_here_draws_is_not_offered_a_band` asks for `TIMESTAMP WITH
/// TIME ZONE`, which is the fold. The first alone leaves the fold unheld.
///
/// The outer `.trim()` is what the list check needs, since it reads the end of
/// the name. The inner one is for a type written `DECIMAL (10,2)`, with a space
/// before the paren.
///
/// A list keeps its whole name, so `DECIMAL(10,2)[]` is not taken for a
/// number, padded or not: `a_list_of_decimals_is_no_number` holds it.
pub(crate) fn type_base(duckdb_type: &str) -> String {
    let upper = duckdb_type.trim().to_ascii_uppercase();
    if upper.ends_with(']') {
        return upper;
    }
    upper
        .split('(')
        .next()
        .unwrap_or(&upper)
        .trim()
        .replace(" WITH TIME ZONE", "TZ")
}

/// `value` as a YAML single-quoted scalar.
///
/// Single-quoted rather than double-quoted because the only escape a
/// single-quoted YAML scalar has is a doubled quote — no backslashes, no
/// interpretation — so a column name full of punctuation survives verbatim.
/// What single-quoting cannot carry is a **line break**, which [`nameable`]
/// keeps out of the field list above.
fn yaml_quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_spec::{parse_spec, Format};
    use brightfield_workbench::registry::audit_chart_kinds;

    fn column(name: &str, type_name: &str, distinct: u64) -> ColumnProfile {
        ColumnProfile {
            name: name.to_string(),
            type_name: type_name.to_string(),
            non_null: 100,
            nulls: 0,
            distinct,
            min: None,
            max: None,
            semantic: brightfield_engine::SemanticType::NotAsked,
            temporal: None,
            top: None,
            example: None,
            moments: None,
            distinct_approximate: false,
            top_values: Vec::new(),
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        }
    }

    #[test]
    fn rebind_source_points_every_read_at_the_table_and_drops_the_opened_entry() {
        let spec = "data:\n  opened:\n    file: x.parquet\nhconcat:\n- plot:\n  - mark: dot\n    data: { from: opened, filterBy: $s }\n";
        let out = rebind_source(spec, "Sales Q1").unwrap();
        let doc: serde_yaml::Value = serde_yaml::from_str(&out).unwrap();
        assert!(doc.get("data").is_none(), "{out}");
        assert!(out.contains("from: Sales Q1"), "{out}");
        assert!(!out.contains("opened"), "{out}");
    }

    #[test]
    fn rebind_source_keeps_other_data_entries_and_rejects_non_yaml() {
        let spec = "data:\n  opened:\n    file: x\n  rows:\n    file: y\n";
        let out = rebind_source(spec, "t").unwrap();
        assert!(out.contains("rows") && !out.contains("opened"), "{out}");
        assert!(rebind_source("a: [", "t").is_err());
    }

    /// The registry the running binary reads passes the workbench's own
    /// conformance gate — every kind's icon, gloss, slots and builder.
    #[test]
    fn the_shipped_registry_passes_the_audit() {
        audit_chart_kinds(registry()).expect("the shell's chart kinds are well-formed");
    }

    /// **The kinds this build ships, named.** A registry is a list, and a list
    /// nobody enumerates grows an entry that nothing downstream expects — so
    /// the set is pinned here and adding one is a deliberate edit of this line.
    #[test]
    fn the_registry_ships_these_kinds_in_this_order() {
        assert_eq!(
            registry().ids(),
            vec![
                BINNED_HISTOGRAM,
                SCATTER,
                POINT_MAP,
                CHOROPLETH,
                COUNTS_OVER_TIME,
                LINE_OVER_TIME,
                COUNT_GRID,
                crate::ranked_bars::KIND_ID
            ],
            "declaration order is the preference order a chooser reads"
        );
    }

    /// **Adding the scatter moved no table's first look**, and no applicable
    /// list beyond gaining an entry.
    ///
    /// The comparison is against [`registry`]'s own list with the scatter taken
    /// out, over the field lists of up to three columns that can be drawn from
    /// the three field types — 40 of them, generated rather than chosen, so a
    /// shape nobody thought of is covered by construction.
    ///
    /// Two claims, and the second is what the first rests on. The first look is
    /// unchanged, so a shipped file or start opens on the picture it opened on
    /// before; and the rest of the list is unchanged as a subsequence, so a
    /// chooser offering more than one kind offers them in the order it did.
    ///
    /// Placing [`scatter`] ahead of [`binned_histogram`] in [`kinds`] reddens
    /// the first assertion here on any list carrying two measures — measured —
    /// and that is why this test is a comparison rather than a restatement of
    /// the shipped order.
    #[test]
    fn adding_the_scatter_moved_no_first_look() {
        let without =
            ChartKindRegistry::new(kinds().into_iter().filter(|k| k.id != SCATTER).collect());
        for fields in field_lists(3) {
            let mut shipped = registry().applicable(&fields);
            assert_eq!(
                shipped.first().copied(),
                without.applicable(&fields).first().copied(),
                "the first look over {fields:?} moved when the scatter was added"
            );
            shipped.retain(|id| *id != SCATTER);
            assert_eq!(
                shipped,
                without.applicable(&fields),
                "the kinds offered for {fields:?}, scatter aside, are not the \
                 ones offered before it"
            );
        }
    }

    /// The field lists of up to `max` columns over the three field types, one
    /// per combination, each column named for its position so
    /// [`ChartKind::bind`] can tell them apart.
    fn field_lists(max: usize) -> Vec<Vec<Field>> {
        let types = [
            FieldType::Quantitative,
            FieldType::Temporal,
            FieldType::Categorical,
        ];
        let mut out = vec![Vec::new()];
        let mut frontier = vec![Vec::<Field>::new()];
        for _ in 0..max {
            let mut next = Vec::new();
            for prefix in &frontier {
                for ty in types {
                    let mut list = prefix.clone();
                    list.push(Field::new(format!("f{}", list.len()), ty));
                    next.push(list);
                }
            }
            out.extend(next.iter().cloned());
            frontier = next;
        }
        out
    }

    /// **A pair of measures reaches the scatter, and a lone measure does not.**
    ///
    /// The registry-level half of the slot declaration: what `accepts` answers
    /// is what decides whether the kind is offered at all, and the refusal is
    /// the half a kind with one required slot would pass while drawing nothing.
    #[test]
    fn a_second_measure_is_what_the_scatter_waits_for() {
        let one = fields_of(&[column("amount", "DOUBLE", 900)]);
        assert!(!registry().applicable(&one).contains(&SCATTER), "{one:?}");
        let two = fields_of(&[
            column("amount", "DOUBLE", 900),
            column("weight", "BIGINT", 400),
        ]);
        assert!(registry().applicable(&two).contains(&SCATTER), "{two:?}");
        assert_eq!(
            registry().applicable(&two).first().copied(),
            Some(BINNED_HISTOGRAM),
            "a pair of measures still opens on the first one's distribution"
        );
    }

    /// Every kind declares **no** control.
    ///
    /// Not decoration: the chart pane rebuilds its
    /// [`brightfield_workbench::item::ChartModule`] from the document each
    /// frame, which is only sound while a module's own state is a function of
    /// the document. A [`brightfield_workbench::registry::ModuleControl`] is
    /// state a *user* sets, so the first kind to declare one has to be met by
    /// the pane holding its module across frames — and this is the test that
    /// says so at the moment it happens.
    #[test]
    fn no_kind_declares_a_control_that_the_pane_would_have_to_remember() {
        for kind in registry().kinds() {
            assert!(
                (kind.controls)().is_empty(),
                "{}: declares a control, so the chart pane can no longer rebuild \
                 its module every frame — hold the module instead",
                kind.id
            );
        }
    }

    /// Every kind builds **a document**: the source it emits parses on its
    /// own once a `data:` block is written above it. That is the spec contract
    /// this registry states, and it is what lets a caller concatenate a block
    /// without knowing which kind built it.
    #[test]
    fn every_kind_builds_a_block_that_parses_under_a_data_header() {
        for kind in registry().kinds() {
            let source = document_of(kind, FILE_HEADER);
            let parsed = parse_spec(&source, Format::Yaml);
            assert!(parsed.is_ok(), "{}: {parsed:?}\n{source}", kind.id);
        }
    }

    /// **No kind's block asks for something the load then says had no
    /// effect.** A picture the reader is shown must not arrive under a sentence
    /// saying part of it did nothing.
    ///
    /// Held on the composed document's [`LoadDiagnostics`], because that is the
    /// object the window turns into a banner: `MeridianApp::say_load_diagnostics`
    /// raises one `Severity::Warning` over the advisories and one
    /// `Severity::Error` over the blocking ones, so an advisory a kind's own
    /// builder earns is a sentence a user reads about a file they merely
    /// opened, with no spec of theirs to correct.
    ///
    /// **Composed, not parsed** — the binding checks that produce these live in
    /// `analyse_spec`, which `parse_spec` does not run. A version of this test
    /// written on `parse_spec`'s warnings stayed green on the very block that
    /// prompted it: the ranked-bars block's `toggleY` and `highlight` bind
    /// `$sel`, and until the builder declared `sel` under `params:` a
    /// one-category CSV opened under *"1 instruction … had no effect"*.
    #[test]
    fn no_kinds_block_asks_for_something_the_load_says_had_no_effect() {
        for kind in registry().kinds() {
            let source = document_of(kind, &inline_rows(kind));
            let composed = crate::pipeline::compose_spec_str(&source, None)
                .unwrap_or_else(|e| panic!("{}: {e}\n{source}", kind.id));
            let found: Vec<String> = composed
                .diagnostics
                .advisory()
                .iter()
                .map(ToString::to_string)
                .collect();
            assert!(
                found.is_empty(),
                "{}: the block it builds earns an advisory, and the window puts \
                 every one of these over the picture: {found:?}\n{source}",
                kind.id
            );
        }
    }

    /// A block that brushes or reads `$sel` declares it a crossfilter. Without
    /// the entry it would load without a word and resolve as `intersect`, and a
    /// brushed tile would filter itself.
    #[test]
    fn a_block_that_uses_the_selection_declares_it_a_crossfilter() {
        use brightfield_spec::ast::ParamNode;
        use brightfield_spec::vocab::SelectionResolution;
        let mut using = 0;
        for kind in registry().kinds() {
            let source = document_of(kind, &inline_rows(kind));
            if !source.contains(&format!("${SELECTION}")) {
                continue;
            }
            using += 1;
            let spec = brightfield_spec::parse_spec(&source, brightfield_spec::Format::Yaml)
                .unwrap_or_else(|e| panic!("{}: {e}\n{source}", kind.id))
                .spec;
            assert!(
                matches!(
                    spec.params.get(SELECTION),
                    Some(ParamNode::Selection(node))
                        if node.select == SelectionResolution::Crossfilter
                ),
                "{}:\n{source}",
                kind.id
            );
        }
        assert!(using > 0, "no kind uses the selection, so nothing was held");
    }

    /// Four rows carrying the columns [`document_of`] binds, under the name
    /// every kind reads, each holding what its slot accepts first: a number for
    /// a quantitative slot, a name for a categorical one, true or false for a
    /// boolean one. A temporal slot gets numbers, as inline rows have no date
    /// type to spell. Rows that do not fit the slots would be a picture the
    /// registry never offers: a point map handed a column of names for its
    /// latitude has nothing to project, and its load rightly says its dots drew
    /// nothing.
    fn inline_rows(kind: &ChartKind<String>) -> String {
        let columns: Vec<[&str; 4]> = kind
            .slots
            .iter()
            .filter(|s| s.required)
            .map(|s| match s.accepts[0] {
                FieldType::Quantitative | FieldType::Temporal => ["1", "4", "9", "16"],
                FieldType::Categorical => ["north", "north", "south", "east"],
                FieldType::Boolean => ["true", "true", "false", "true"],
                FieldType::Place => ["France", "France", "Spain", "Italy"],
            })
            .collect();
        let mut out = String::from("data:\n  opened:\n");
        for row in 0..4 {
            let cells: Vec<String> = columns
                .iter()
                .enumerate()
                .map(|(i, values)| format!("c{i}: {}", values[row]))
                .collect();
            out.push_str(&format!("    - {{ {} }}\n", cells.join(", ")));
        }
        // A choropleth reads the table joined to the countries, and the
        // countries behind it: two shapes, one of them matched.
        if kind.id == CHOROPLETH {
            let square = |x: u8| {
                format!(
                    "'{{\"type\":\"Polygon\",\"coordinates\":[[[{x},0],[{x1},0],[{x1},1],[{x},1],[{x},0]]]}}'",
                    x1 = x + 1
                )
            };
            out.push_str("  opened_countries:\n");
            for (country, code, x) in [
                ("France", "FRA", 0),
                ("France", "FRA", 0),
                ("Spain", "ESP", 2),
            ] {
                out.push_str(&format!(
                    "    - {{ c0: {country}, iso_a3: {code}, geom: {} }}\n",
                    square(x)
                ));
            }
            out.push_str("  countries:\n");
            for (name, code, x) in [
                ("France", "FRA", 0),
                ("Spain", "ESP", 2),
                ("Italy", "ITA", 4),
            ] {
                out.push_str(&format!(
                    "    - {{ iso_a3: {code}, name: {name}, geom: {} }}\n",
                    square(x)
                ));
            }
        }
        out
    }

    /// A file-backed `data:` header — enough to parse against, and it opens no
    /// file because parsing does not read one.
    const FILE_HEADER: &str = "data:\n  opened:\n    file: 'rows.csv'\n";

    /// The document `kind` builds over its own required slots, under `data`.
    fn document_of(kind: &ChartKind<String>, data: &str) -> String {
        let fields: Vec<Field> = kind
            .slots
            .iter()
            .filter(|s| s.required)
            .enumerate()
            .map(|(i, s)| Field::new(format!("c{i}"), s.accepts[0]))
            .collect();
        let binding = kind.bind(&fields).expect("its own required slots bind");
        let block = kind
            .spec(&binding, &kind.options())
            .expect("its own builder runs");
        format!("{data}{block}")
    }

    /// A measure beats a cross-tabulation, and the field order decides which
    /// column fills the slot.
    #[test]
    fn a_table_with_a_measure_opens_on_its_distribution() {
        let fields = fields_of(&[
            column("region", "VARCHAR", 4),
            column("amount", "DOUBLE", 900),
        ]);
        assert_eq!(
            registry().applicable(&fields).first().copied(),
            Some(BINNED_HISTOGRAM)
        );
        let kind = find(BINNED_HISTOGRAM).expect("shipped");
        let block = kind
            .spec(&kind.bind(&fields).expect("binds"), &kind.options())
            .expect("builds");
        assert!(block.contains("x: { bin: 'amount' }"), "{block}");
    }

    /// A table of names with no distribution crosses its two narrowest
    /// categories — narrowest first, which is what the field order carries.
    ///
    /// The `day` column is here to be **left out of the grid**: it is a date,
    /// so it takes a temporal field and a picture of its own rather than a band
    /// on somebody else's axis.
    #[test]
    fn a_table_of_names_crosses_its_two_narrowest_categories() {
        let fields = fields_of(&[
            column("city", "VARCHAR", 40),
            column("region", "VARCHAR", 4),
            column("day", "DATE", 12),
        ]);
        assert_eq!(
            registry().applicable(&fields).first().copied(),
            Some(COUNTS_OVER_TIME),
            "a dated column is the first look this table admits"
        );
        assert!(registry().applicable(&fields).contains(&COUNT_GRID));
        let kind = find(COUNT_GRID).expect("shipped");
        let block = kind
            .spec(&kind.bind(&fields).expect("binds"), &kind.options())
            .expect("builds");
        assert!(block.contains("x: 'region'"), "{block}");
        assert!(block.contains("y: 'city'"), "{block}");
    }

    /// One category and nothing else is the ranked bars' case — a table that
    /// used to admit no first look at all.
    #[test]
    fn one_category_opens_on_ranked_bars() {
        let fields = fields_of(&[column("tag", "VARCHAR", 9)]);
        assert_eq!(
            registry().applicable(&fields),
            vec![crate::ranked_bars::KIND_ID]
        );
    }

    /// The eligibility rules, each on its own column: a constant, an all-null,
    /// a name that cannot be written, and a category with too many values are
    /// each offered to no kind.
    #[test]
    fn a_column_that_cannot_be_drawn_is_not_offered() {
        let constant = column("flat", "DOUBLE", 1);
        let all_null = ColumnProfile {
            non_null: 0,
            ..column("blank", "DOUBLE", 900)
        };
        let unwritable = column("we\"ird", "DOUBLE", 900);
        let too_many = column("id", "VARCHAR", GRID_MAX_DISTINCT + 1);
        for profile in [constant, all_null, unwritable, too_many] {
            let name = profile.name.clone();
            assert!(
                fields_of(&[profile]).is_empty(),
                "{name} was offered to a chart kind"
            );
        }
        // …and the boundary is inclusive: one fewer distinct value is offered.
        assert_eq!(
            fields_of(&[column("id", "VARCHAR", GRID_MAX_DISTINCT)]).len(),
            1
        );
    }

    /// A numeric type is a measure, a date is temporal and everything else is a
    /// category — stated over the types themselves.
    #[test]
    fn a_columns_field_type_follows_what_can_be_binned() {
        for numeric in ["BIGINT", "DOUBLE", "DECIMAL(10,2)", " integer "] {
            assert_eq!(
                fields_of(&[column("v", numeric, 900)])
                    .first()
                    .map(|f| f.ty),
                Some(FieldType::Quantitative),
                "{numeric}"
            );
        }
        for dated in ["DATE", " date "] {
            assert_eq!(
                fields_of(&[column("v", dated, 9)]).first().map(|f| f.ty),
                Some(FieldType::Temporal),
                "{dated}"
            );
        }
        for other in ["VARCHAR", "BOOLEAN"] {
            assert_eq!(
                fields_of(&[column("v", other, 9)]).first().map(|f| f.ty),
                Some(FieldType::Categorical),
                "{other}"
            );
        }
    }

    /// **The temporal types this build cannot draw are offered to nothing** —
    /// not handed to a band axis they would put no ink on.
    ///
    /// The list is the exclusion, and `a_timestamp_band_puts_no_ink_on_the_page`
    /// below is the measurement it rests on.
    #[test]
    fn a_time_no_chart_here_draws_is_not_offered_a_band() {
        for undrawable in [
            "TIME",
            "TIMETZ",
            "TIMESTAMP",
            "TIMESTAMPTZ",
            "TIMESTAMP WITH TIME ZONE",
            "TIMESTAMP_NS",
            "DATETIME",
        ] {
            assert!(
                fields_of(&[column("t", undrawable, 9)]).is_empty(),
                "{undrawable} was offered a field, and nothing here draws one"
            );
        }
    }

    #[test]
    fn a_type_with_no_place_on_an_axis_is_offered_no_field() {
        for nested in [
            "VARCHAR[]",
            "INTEGER[3]",
            "MAP(VARCHAR, INTEGER)",
            "UNION(a INTEGER, b VARCHAR)",
            "STRUCT(a INTEGER)",
            "GEOMETRY",
        ] {
            assert!(
                fields_of(&[column("n", nested, 4)]).is_empty(),
                "{nested} was offered a field"
            );
        }
        assert_eq!(fields_of(&[column("n", "VARCHAR", 4)]).len(), 1);
    }

    /// **A daily series past the grid ceiling gets a field and a kind.**
    ///
    /// Ninety days is three months of readings, which is the shape that used to
    /// be refused: `GRID_MAX_DISTINCT` was applied to every non-binnable
    /// column, so a date crossed it at two months and the generator recorded an
    /// omission. The ceiling bounds a grid's axes, and this column is not one —
    /// `the_grid_ceiling_still_refuses_a_wide_pair_of_categories` is the test
    /// below that keeps it where it was argued for.
    #[test]
    fn a_daily_series_past_the_grid_ceiling_is_offered_a_picture() {
        let daily = column("day", "DATE", 90);
        assert!(daily.distinct > GRID_MAX_DISTINCT, "the case, or it is not");
        let fields = fields_of(std::slice::from_ref(&daily));
        assert_eq!(
            fields,
            vec![Field::new("day", FieldType::Temporal)],
            "a date is offered at any width"
        );
        assert_eq!(
            registry().applicable(&fields),
            vec![COUNTS_OVER_TIME],
            "and exactly one kind draws it"
        );
        // The device follows from the column being a date, not from how many
        // days it holds: the same kind answers for a week and for a decade.
        for width in [2, GRID_MAX_DISTINCT, 3_650] {
            assert_eq!(
                registry().applicable(&fields_of(&[column("day", "DATE", width)])),
                vec![COUNTS_OVER_TIME],
                "{width} distinct days"
            );
        }
    }

    /// **The ceiling still refuses a wide category, and the grid with it.** The
    /// number was argued for over `distinct × distinct`, and that argument is
    /// untouched: two categories past it cross into a wall of cells, so neither
    /// is offered and `count-grid` has nothing to bind.
    #[test]
    fn the_grid_ceiling_still_refuses_a_wide_pair_of_categories() {
        let wide = [
            column("city", "VARCHAR", GRID_MAX_DISTINCT + 1),
            column("street", "VARCHAR", 4_000),
        ];
        assert!(
            fields_of(&wide).is_empty(),
            "a category past the ceiling is offered to nothing"
        );
        assert!(
            registry().applicable(&fields_of(&wide)).is_empty(),
            "so no kind — the count grid least of all — has an axis to stand on"
        );
        // …and one wide category beside one narrow one still cannot cross.
        let mixed = fields_of(&[
            column("city", "VARCHAR", GRID_MAX_DISTINCT + 1),
            column("region", "VARCHAR", 4),
        ]);
        assert_eq!(mixed, vec![Field::new("region", FieldType::Categorical)]);
        assert!(!registry().applicable(&mixed).contains(&COUNT_GRID));
    }

    /// **The measurement [`fields_of`]'s temporal split rests on**: of the
    /// types DuckDB hands back for a column of dates, a `DATE` and a text
    /// spelling both put mark ink on the page as a band, and a `TIMESTAMP` puts
    /// no ink.
    ///
    /// This is a renderer fact and it is asserted here because it is the reason
    /// the split exists at all — a rule written from an argument would have
    /// offered the raw timestamp and shipped a tile with axes and no bars,
    /// which is exactly the failure `tests/bar_orientation.rs` exists for.
    ///
    /// The `VARCHAR` reading is doing two jobs. It tells a broken harness from
    /// a real zero — if it ever reads 0 the measurement is meaningless rather
    /// than damning — and it is the reading [`crate::resample`] stands on: the
    /// bucket column that module derives is `strftime` text, so this is the ink
    /// a resampled timestamp draws. It is compared against the `DATE` reading
    /// rather than to a number, because the two spellings are the same bands
    /// and a figure in a comment goes stale in silence.
    #[test]
    fn a_timestamp_band_puts_no_ink_on_the_page() {
        let text = band_mark_ink("VARCHAR");
        assert!(
            text > 1_000,
            "the harness draws nothing at all, so nothing below is evidence"
        );
        assert_eq!(
            band_mark_ink("DATE"),
            text,
            "a DATE band and the same dates as text are the same bands"
        );
        assert_eq!(
            band_mark_ink("TIMESTAMP"),
            0,
            "a TIMESTAMP band draws bars now, so `fields_of` can offer it a \
             field and `resample` has nothing left to do"
        );
    }

    /// Pixels of default mark ink in a counting `barY` whose band is one column
    /// of six dates, cast to `cast`.
    ///
    /// Counted as pixels rather than scene ops for the reason
    /// `tests/bar_orientation.rs` gives at length: geometry that never reached
    /// a pixel satisfies every structural check there is.
    fn band_mark_ink(cast: &str) -> u64 {
        let source = format!(
            "data:\n  {SOURCE}: \"SELECT CAST(d AS {cast}) AS d FROM (VALUES \
             ('2020-01-01'),('2020-01-01'),('2020-01-02'),('2020-01-03'),\
             ('2020-01-03'),('2020-01-04')) AS v(d)\"\nhconcat:\n\
             {}",
            crate::dashboard::time_bars_tile("d", 2)
        );
        let composed = crate::pipeline::compose_spec_str(&source, None)
            .unwrap_or_else(|e| panic!("{cast}: {e}\n{source}"));
        let png =
            std::env::temp_dir().join(format!("bf-band-ink-{cast}-{}.png", std::process::id()));
        crate::capture::capture_vello_only(composed, 1.0, &png).expect("export");
        let want = meridian_design::viz::MARK_DEFAULT_LIGHT;
        let want = [
            (want.r * 255.0).round() as i32,
            (want.g * 255.0).round() as i32,
            (want.b * 255.0).round() as i32,
        ];
        let img = image::open(&png).expect("open png").to_rgba8();
        img.pixels()
            .filter(|p| (0..3).all(|c| (i32::from(p.0[c]) - want[c]).abs() <= 20))
            .count() as u64
    }
}
