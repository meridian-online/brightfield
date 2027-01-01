//! **What a new chart can start from, past the four-square**: the rest of the
//! one list whose first four entries are [`crate::four_square::suggestions`].
//!
//! [`more_charts`] names a chart for each way the table's columns fit
//! together, in plain words: how many rows for each region, the average amount
//! for each region, the amount over time. Two kinds of entry are not a chart
//! over the table as it stands:
//!
//! - **One that needs a step** ([`Cell::Step`]), such as one line for each of
//!   several columns. It holds the chart the step starts from and the outcome
//!   ([`crate::outcomes`]) that adds the step, so there is one way to write
//!   each step, and the window picks it as the Change section keeps it.
//! - **A mark** ([`Cell::Mark`]). Mosaic's marks end the list, in the order
//!   [`offer_marks`] gives them. One a chart of this list can be drawn as
//!   starts from that chart. Any other says why not.
//!
//! [`words_of`] and [`found`] are the words box: what an entry is searched by,
//! and how well a query finds it.
//!
//! Nothing here draws, reads a file or runs a query.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use brightfield_engine::ColumnProfile;
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::ast::Spec;
use brightfield_spec::edit::plot_at_path;
use brightfield_spec::vocab::MarkKind;
use brightfield_workbench::registry::{ChartKindId, Field, FieldType};

use crate::chart_kinds::{self, rebind_source_for_columns};
use crate::data_file::SOURCE;
use crate::four_square::Cell;
use crate::outcomes::{mark_words, starting_outcomes, Change, Facts};
use crate::shelf::{ChannelSettings, ShelfChannels};
use crate::shelf_edit::offer_marks;

/// A measure averaged for each value of a category: `barX`, the highest first.
pub const AVERAGE_BARS: ChartKindId = ChartKindId::new("average-bars");
/// A measure added up for each value of a category: `barX`, the highest first.
pub const TOTAL_BARS: ChartKindId = ChartKindId::new("total-bars");

/// How many charts of a pair of columns are listed for each way of pairing
/// them. A table of thirty measures has 435 scatters, and past this many a
/// column is quicker to put on the shelf than to find here.
const PAIRS: usize = 24;

/// How many categories a chart has before "the top five and the rest as Other"
/// is offered over it.
const MANY_CATEGORIES: u64 = 8;

/// The share of a table's rows that must hold a date of their own before its
/// columns are offered as one line each. Below it several rows share a date,
/// and a line through them doubles back on itself.
const ONE_ROW_A_DATE: f64 = 0.9;

/// The table a new chart is over, and what a step added to it must know.
pub struct Table<'a> {
    /// Its profiled columns.
    pub columns: &'a [ColumnProfile],
    /// Its name in the Protocol.
    pub name: &'a str,
    /// The folder of the Protocol, as [`crate::four_square::suggestions`]
    /// takes it.
    pub protocol: Option<&'a std::path::Path>,
    /// Step and table names already taken.
    pub taken: &'a BTreeSet<String>,
    /// The tables a step can read.
    pub tables: &'a BTreeSet<String>,
    /// Why no step can be added here, when none can.
    pub step_refusal: Option<&'a str>,
}

/// **The charts after the first four**, the likeliest first, then every mark.
/// A chart `first` already holds is not listed again.
#[must_use]
pub fn more_charts(table: &Table<'_>, first: &[Cell]) -> Vec<Cell> {
    let expanded = ColumnProfile::expand_struct_fields(table.columns);
    let columns = expanded.as_slice();
    let fields = chart_kinds::fields_of(columns);
    let of = |ty: FieldType| -> Vec<&Field> { fields.iter().filter(|f| f.ty == ty).collect() };
    let place = crate::dashboard::coordinate_pair(columns);
    let is_place = |name: &str| {
        place.is_some_and(|(lon, lat, _)| columns[lon].name == name || columns[lat].name == name)
    };
    // A coordinate is a number and no measure: nobody wants the average one.
    let measures: Vec<&Field> = of(FieldType::Quantitative)
        .into_iter()
        .filter(|f| !is_place(&f.name))
        .collect();
    let dates = of(FieldType::Temporal);
    let categories = of(FieldType::Categorical);
    // A summary is written over a column's name, which a field inside a STRUCT
    // column has not got.
    let plain = |field: &Field| {
        columns
            .iter()
            .any(|c| c.name == field.name && !c.is_struct_field())
    };

    let mut list = List {
        cells: Vec::new(),
        table: table.name,
        nested: columns
            .iter()
            .filter(|c| c.is_struct_field())
            .cloned()
            .collect(),
        held: first
            .iter()
            .filter_map(|cell| match cell {
                Cell::Chart { kind, columns, .. } => Some((kind.to_string(), columns.clone())),
                _ => None,
            })
            .collect(),
    };
    if let Some(cell) = lines_for_each_column(table, columns) {
        list.cells.push(cell);
    }
    if !first.iter().any(|c| matches!(c, Cell::Choropleth { .. })) {
        if let Some(offer) = chart_kinds::choropleth_offer(columns, table.protocol) {
            list.cells.push(Cell::Choropleth { offer });
        }
    }
    for category in &categories {
        let title = format!("How many rows for each {}", category.name);
        list.kind(crate::ranked_bars::KIND_ID, &[category], title);
    }
    let pairs = || {
        categories
            .iter()
            .flat_map(|c| measures.iter().map(move |m| (*c, *m)))
            .filter(|(_, m)| plain(m))
            .take(PAIRS)
    };
    for (category, measure) in pairs() {
        let (c, m) = (&category.name, &measure.name);
        let average = summary_bars("avg", "Average", c, m);
        list.chart(
            AVERAGE_BARS,
            &[c, m],
            format!("Average {m} for each {c}"),
            &average,
        );
        let total = summary_bars("sum", "Total", c, m);
        list.chart(
            TOTAL_BARS,
            &[c, m],
            format!("Total {m} for each {c}"),
            &total,
        );
    }
    for category in columns.iter().filter(|c| folds_well(c)) {
        if let Some(cell) = top_five(table, columns, &category.name) {
            list.cells.push(cell);
        }
    }
    for date in &dates {
        let title = format!("How many rows on each {}", date.name);
        list.kind(chart_kinds::COUNTS_OVER_TIME, &[date], title);
    }
    for (date, measure) in dates
        .iter()
        .flat_map(|d| measures.iter().map(move |m| (*d, *m)))
        .take(PAIRS)
    {
        let title = format!("{} over {}", measure.name, date.name);
        list.kind(chart_kinds::LINE_OVER_TIME, &[date, measure], title);
        if let Some(category) = categories.first() {
            let title = format!(
                "{} over {}, one line for each {}",
                measure.name, date.name, category.name
            );
            let split = [date, measure, *category];
            list.kind(chart_kinds::LINE_OVER_TIME, &split, title);
        }
    }
    for measure in &measures {
        let title = format!("How {} is spread out", measure.name);
        list.kind(chart_kinds::BINNED_HISTOGRAM, &[measure], title);
    }
    for (x, y) in pairs_of(&measures) {
        let title = format!("{} against {}", y.name, x.name);
        list.kind(chart_kinds::SCATTER, &[x, y], title);
    }
    for (x, y) in pairs_of(&categories) {
        let title = format!("How many rows for each {} and {}", x.name, y.name);
        list.kind(chart_kinds::COUNT_GRID, &[x, y], title);
    }

    let charts = list.cells;
    let nth_plain = |fields: &[&'_ Field], n: usize| {
        let mut named = fields.iter().filter(|f| plain(f));
        named.nth(n).map(|f| f.name.clone())
    };
    let likely = [
        nth_plain(&measures, 0),
        nth_plain(&measures, 1),
        // A timestamp has no band for the charts above, and a place on an axis.
        columns
            .iter()
            .filter(|c| chart_kinds::is_placed_in_time(&c.type_name))
            .filter(|c| c.non_null > 0 && c.distinct > 1 && !c.is_struct_field())
            .filter(|c| chart_kinds::nameable(&c.name))
            .find(|c| !crate::protocol_panels::is_lineage_column(&c.name))
            .map(|c| c.name.clone()),
        nth_plain(&categories, 0),
    ];
    let likely = likely.each_ref().map(Option::as_deref);
    let marks = every_mark(table, columns, first.iter().chain(&charts), likely);
    charts.into_iter().chain(marks).collect()
}

/// The first [`PAIRS`] pairs of `fields`, each pair once.
fn pairs_of<'a>(fields: &[&'a Field]) -> Vec<(&'a Field, &'a Field)> {
    fields
        .iter()
        .enumerate()
        .flat_map(|(i, x)| fields[i + 1..].iter().map(move |y| (*x, *y)))
        .take(PAIRS)
        .collect()
}

/// The charts as they are listed.
struct List<'a> {
    cells: Vec<Cell>,
    table: &'a str,
    /// The fields inside STRUCT columns, which a channel reads by an expression.
    nested: Vec<ColumnProfile>,
    /// The kind and columns of each chart listed already.
    held: BTreeSet<(String, Vec<String>)>,
}

impl List<'_> {
    /// List the registry's `kind` over `fields`.
    fn kind(&mut self, kind: ChartKindId, fields: &[&Field], title: String) {
        let Some(found) = chart_kinds::find(kind) else {
            return;
        };
        let offered: Vec<Field> = fields.iter().map(|f| (*f).clone()).collect();
        let Ok(spec) = found
            .bind(&offered)
            .and_then(|binding| found.spec(&binding, &found.options()))
        else {
            return;
        };
        let names: Vec<&String> = fields.iter().map(|f| &f.name).collect();
        self.chart(kind, &names, title, &spec);
    }

    /// List `spec`, written over [`SOURCE`], unless a chart of its kind over
    /// the same columns is listed already.
    fn chart(&mut self, kind: ChartKindId, names: &[&String], title: String, spec: &str) {
        let columns: Vec<String> = names.iter().map(|n| (*n).clone()).collect();
        if !self.held.insert((kind.to_string(), columns.clone())) {
            return;
        }
        if let Ok(spec) = rebind_source_for_columns(spec, self.table, &self.nested) {
            self.cells.push(Cell::Chart {
                kind,
                title,
                columns,
                spec,
            });
        }
    }
}

/// `text` as a YAML scalar on one line.
fn quoted(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

/// `measure` summarised by `func` for each value of `category`, the ten
/// highest, highest first.
fn summary_bars(func: &str, says: &str, category: &str, measure: &str) -> String {
    let mut out = String::from("plot:\n");
    let _ = writeln!(out, "  - mark: barX");
    let _ = writeln!(out, "    data: {{ from: {SOURCE} }}");
    let _ = writeln!(out, "    x: {{ {func}: {} }}", quoted(measure));
    let _ = writeln!(out, "    y: {}", quoted(category));
    let _ = writeln!(out, "    sort: {{ y: -x, limit: 10 }}");
    let _ = writeln!(out, "xLabel: {}", quoted(&format!("{says} {measure}")));
    let _ = writeln!(out, "yLabel: {}", quoted(category));
    // Names run along this axis, as they do under the ranked bars.
    let _ = writeln!(out, "marginLeft: 90");
    out
}

/// One line for each measure along the table's date, where each date has a row
/// of its own.
fn lines_for_each_column(table: &Table<'_>, columns: &[ColumnProfile]) -> Option<Cell> {
    let own_row = |c: &&ColumnProfile| {
        c.non_null > 1 && c.distinct as f64 >= c.non_null as f64 * ONE_ROW_A_DATE
    };
    let named = |c: &&ColumnProfile| {
        chart_kinds::nameable(&c.name) && !crate::protocol_panels::is_lineage_column(&c.name)
    };
    let dated = |c: &&ColumnProfile| {
        chart_kinds::is_placed_in_time(&c.type_name)
            || (c.name.eq_ignore_ascii_case("year") && chart_kinds::is_integer_type(&c.type_name))
    };
    let x = columns
        .iter()
        .filter(|c| !c.is_struct_field())
        .filter(named)
        .filter(dated)
        .find(own_row)?;
    let y = columns
        .iter()
        .filter(|c| c.name != x.name && !c.is_struct_field())
        .filter(named)
        .find(|c| chart_kinds::is_binnable_type(&c.type_name))?;
    let mut base = String::from("plot:\n");
    let _ = writeln!(base, "  - mark: lineY");
    let _ = writeln!(base, "    data: {{ from: {SOURCE} }}");
    let _ = writeln!(base, "    x: {}", quoted(&x.name));
    let _ = writeln!(base, "    y: {}", quoted(&y.name));
    let _ = writeln!(base, "xLabel: {}", quoted(&x.name));
    let _ = writeln!(base, "yLabel: {}", quoted(&y.name));
    step_cell(
        table,
        columns,
        chart_kinds::LINE_OVER_TIME,
        &base,
        "unpivot-columns",
        None,
        |names| format!("One line for each column: {}", listed(names)),
    )
}

/// Whether "the top five and the rest as Other" says something about `column`:
/// text with many values, with no upper limit since folding them is what makes
/// a chart of them readable, that repeat. The five commonest of values that
/// are mostly unique, such as names, are five rows out of the table.
fn folds_well(column: &ColumnProfile) -> bool {
    let ty = &column.type_name;
    matches!(chart_kinds::type_base(ty).as_str(), "VARCHAR" | "ENUM")
        && !chart_kinds::is_nested_type(ty)
        && !column.is_struct_field()
        && chart_kinds::nameable(&column.name)
        && !crate::protocol_panels::is_lineage_column(&column.name)
        && column.distinct > MANY_CATEGORIES
        && column.distinct <= column.non_null / 2
}

/// Every row counted for the five commonest values of `category`, and the rest
/// as Other.
fn top_five(table: &Table<'_>, columns: &[ColumnProfile], category: &str) -> Option<Cell> {
    let mut base = String::from("plot:\n");
    let _ = writeln!(base, "  - mark: barX");
    let _ = writeln!(base, "    data: {{ from: {SOURCE} }}");
    let _ = writeln!(base, "    x: {{ count: }}");
    let _ = writeln!(base, "    y: {}", quoted(category));
    // This chart is drawn on the way to the folded one, which has seven bars
    // at most. The step ranks the whole table whatever is drawn here.
    let _ = writeln!(base, "    sort: {{ y: -x, limit: 10 }}");
    let _ = writeln!(base, "marginLeft: 90");
    let title = format!("How many rows for the top five {category}, and the rest as Other");
    step_cell(
        table,
        columns,
        crate::ranked_bars::KIND_ID,
        &base,
        "top-five-other",
        Some(category),
        |_| title.clone(),
    )
}

/// `names` as a sentence lists them, the first few and how many more.
fn listed(names: &[String]) -> String {
    const SAID: usize = 4;
    match names {
        [] => String::new(),
        [one] => one.clone(),
        _ if names.len() > SAID + 1 => {
            let more = names.len() - SAID;
            format!("{} and {more} more", names[..SAID].join(", "))
        }
        [most @ .., last] => format!("{} and {last}", most.join(", ")),
    }
}

/// The chart that `outcome` makes of `base`, with the step it adds. `None`
/// where the outcome is not offered over it. `title` is given the columns the
/// step gathers, or the `category` it folds.
fn step_cell(
    table: &Table<'_>,
    columns: &[ColumnProfile],
    kind: ChartKindId,
    base: &str,
    outcome: &str,
    category: Option<&str>,
    title: impl Fn(&[String]) -> String,
) -> Option<Cell> {
    let spec = rebind_source_for_columns(base, table.name, columns).ok()?;
    let parsed = parsed(&spec)?;
    let path = plot_path(&parsed)?;
    let channels = ShelfChannels::of_plot(plot_at_path(&parsed, &path.0)?)?;
    let settings = ChannelSettings::default();
    let facts = Facts {
        spec: &parsed,
        path: &path,
        layer: 0,
        channels: &channels,
        settings: &settings,
        table: columns,
        protocol_table: Some(table.name),
        taken_steps: table.taken,
        protocol_tables: Some(table.tables),
    };
    let found = starting_outcomes(&facts)
        .into_iter()
        .find(|o| o.id == outcome)?;
    let Some(Change::WithStep { step, edits }) = found.change() else {
        return None;
    };
    let names: Vec<String> = step
        .args
        .iter()
        .find(|(name, _)| name == "columns")
        .and_then(|(_, value)| value.as_array())
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str())
        .chain(category)
        .map(str::to_string)
        .collect();
    Some(Cell::Step {
        kind,
        title: title(&names),
        words: format!("{} {} {}", found.label, found.words, names.join(" ")),
        columns: names,
        spec,
        outcome: found.id.clone(),
        step: Box::new(step.clone()),
        edits: edits.clone(),
        greyed: table.step_refusal.map(str::to_string),
    })
}

/// `spec`'s text, read.
pub(crate) fn parsed(spec: &str) -> Option<Spec> {
    brightfield_spec::parse_spec(spec, brightfield_spec::Format::Yaml)
        .ok()
        .map(|out| out.spec)
}

/// Where a spec of one chart holds its plot.
fn plot_path(spec: &Spec) -> Option<ComponentPath> {
    let plots = brightfield_spec::layout::collect_plot_nodes(spec);
    match plots.as_slice() {
        [(path, _)] => Some(ComponentPath(path.clone())),
        _ => None,
    }
}

/// The table's columns on x and y as they stand, with nothing counted or
/// binned: two measures, a measure over a date, a measure beside a category,
/// and each of them alone. A mark such as `densityY` works its own figures out
/// from one column, which no chart of the list holds that way.
fn plain_channels(
    [measure, second, date, category]: [Option<&str>; 4],
) -> Vec<(Option<&str>, Option<&str>)> {
    let both = [
        (measure, second),
        (date, measure),
        (category, measure),
        (measure, category),
    ];
    let alone = [
        (measure, None),
        (None, measure),
        (category, None),
        (None, category),
    ];
    both.into_iter()
        .filter(|(x, y)| x.is_some() && y.is_some())
        .chain(
            alone
                .into_iter()
                .filter(|(x, y)| x.is_some() || y.is_some()),
        )
        .collect()
}

/// A plot of `mark` over `x` and `y` of `table`.
fn plain_plot(mark: &str, table: &str, x: Option<&str>, y: Option<&str>) -> String {
    let mut out = String::from("plot:\n");
    let _ = writeln!(out, "  - mark: {mark}");
    let _ = writeln!(out, "    data: {{ from: {} }}", quoted(table));
    for (channel, column) in [("x", x), ("y", y)] {
        if let Some(column) = column {
            let _ = writeln!(out, "    {channel}: {}", quoted(column));
        }
    }
    out
}

/// **Mosaic's marks**: those a chart of `cells`, or a plain plot of the
/// `likely` columns ([`plain_channels`]), can be drawn as, then the rest with
/// why not, as an empty chart over the table is refused each.
/// `the_list_ends_with_every_mark_and_its_reason` holds that none is left out.
fn every_mark<'a>(
    table: &Table<'_>,
    columns: &[ColumnProfile],
    cells: impl Iterator<Item = &'a Cell>,
    likely: [Option<&str>; 4],
) -> Vec<Cell> {
    // One chart of each kind says which marks its kind can be drawn as.
    let mut tried: Vec<ChartKindId> = Vec::new();
    let mut bases = Vec::new();
    for cell in cells {
        let Cell::Chart {
            kind,
            columns: names,
            spec,
            ..
        } = cell
        else {
            continue;
        };
        if tried.contains(kind) {
            continue;
        }
        tried.push(*kind);
        let Some(read) = parsed(spec) else { continue };
        let Some(path) = plot_path(&read) else {
            continue;
        };
        let Some(plot) = plot_at_path(&read, &path.0) else {
            continue;
        };
        bases.push((spec, names, offer_marks(plot, columns)));
    }
    let empty = parsed(&crate::draft::empty_draft(table.name));
    let refused = empty
        .as_ref()
        .and_then(|spec| plot_at_path(spec, &plot_path(spec)?.0))
        .map(|plot| offer_marks(plot, columns))
        .unwrap_or_default();
    let plain: Vec<_> = plain_channels(likely)
        .into_iter()
        .filter_map(|(x, y)| {
            let dots = parsed(&plain_plot("dot", table.name, x, y))?;
            let plot = plot_at_path(&dots, &plot_path(&dots)?.0)?;
            let marks: Vec<_> = offer_marks(plot, columns)
                .into_iter()
                .filter(|m| m.available())
                .map(|m| m.kind)
                .collect();
            Some((x, y, marks))
        })
        .collect();
    let mut offered = Vec::new();
    let mut greyed = Vec::new();
    for mark in refused {
        let base = bases.iter().find(|(_, _, marks)| {
            marks
                .iter()
                .any(|held| held.kind == mark.kind && held.available())
        });
        let (name, words) = mark_words(mark.kind);
        let cell = |on| Cell::Mark {
            mark: mark.kind,
            name: name.clone(),
            words: words.to_string(),
            on,
        };
        // Shapes are drawn from the table's geometry, and an x or y beside it
        // would stretch the map's own scales.
        if mark.kind == MarkKind::Geo && mark.available() {
            let names = columns
                .iter()
                .filter(|c| c.name == "geom")
                .map(|c| c.name.clone())
                .collect();
            let spec = plain_plot(mark.kind.wire_name(), table.name, None, None);
            offered.push(cell(Ok((spec, names))));
            continue;
        }
        if let Some((spec, names, _)) = base {
            offered.push(cell(Ok(((*spec).clone(), (*names).clone()))));
            continue;
        }
        // The plot is one of dots, which it says it can be with one channel or
        // two, and one channel is no chart of dots.
        let alone = plain.iter().find(|(x, y, marks)| {
            marks.contains(&mark.kind)
                && (mark.kind != MarkKind::Dot || (x.is_some() && y.is_some()))
        });
        match alone {
            Some((x, y, _)) => {
                let names = x.iter().chain(y).map(|n| (*n).to_string()).collect();
                // Two channels start from dots, so what the mark needs is
                // written as the shelf writes it. One is the mark's own.
                let base = if x.is_some() && y.is_some() {
                    "dot"
                } else {
                    mark.kind.wire_name()
                };
                offered.push(cell(Ok((plain_plot(base, table.name, *x, *y), names))));
            }
            // An empty chart is one of dots, so it has no reason against them.
            None => greyed.push(cell(Err(mark
                .reason
                .unwrap_or_else(|| "needs x and y columns".to_string())))),
        }
    }
    offered.into_iter().chain(greyed).collect()
}

/// What `cell` is searched by: what it says, the columns it draws, and the
/// words people use for a chart of its kind.
#[must_use]
pub fn words_of(cell: &Cell) -> String {
    match cell {
        Cell::Chart {
            kind,
            title,
            columns,
            ..
        } => format!("{title} {} {kind} {}", columns.join(" "), kind_words(*kind)),
        Cell::Step {
            kind, title, words, ..
        } => format!("{title} {words} {}", kind_words(*kind)),
        Cell::Dashboard { .. } => format!(
            "{} overview summary everything all explore",
            crate::four_square::DASHBOARD_TITLE
        ),
        Cell::Choropleth { offer } => format!(
            "{} {} {}",
            offer.description,
            offer.column,
            kind_words(chart_kinds::CHOROPLETH)
        ),
        Cell::Reason { line } => line.clone(),
        Cell::Mark {
            mark, name, words, ..
        } => format!("{name} {} {words}", mark.wire_name()),
    }
}

/// The words people use for a chart of `kind`, besides its title's.
fn kind_words(kind: ChartKindId) -> &'static str {
    match kind {
        chart_kinds::BINNED_HISTOGRAM => {
            "histogram distribution spread range bins typical outliers common"
        }
        chart_kinds::SCATTER => {
            "scatter scatterplot relationship correlation related dots points against"
        }
        chart_kinds::POINT_MAP => "map where place location points geography",
        chart_kinds::CHOROPLETH => "map country countries where place world geography",
        chart_kinds::COUNTS_OVER_TIME => {
            "count number many rows trend time change day date timeline bars when"
        }
        chart_kinds::LINE_OVER_TIME => "line trend time change growth series compare when",
        chart_kinds::COUNT_GRID => {
            "count number many rows heatmap matrix table cross breakdown split compare categories"
        }
        AVERAGE_BARS => "average mean typical bar compare rank group highest lowest category",
        TOTAL_BARS => "total sum much add amount bar compare rank group biggest category",
        crate::ranked_bars::KIND_ID => {
            "count number many rows frequency bar compare rank group most common biggest category"
        }
        _ => "",
    }
}

/// Words that say nothing about which chart is wanted.
const PASSED_OVER: [&str; 32] = [
    "a", "an", "and", "are", "as", "at", "by", "chart", "did", "do", "does", "each", "every",
    "for", "from", "graph", "how", "i", "in", "is", "me", "of", "on", "over", "per", "show", "the",
    "to", "want", "was", "what", "with",
];

/// The words of `query` that say which chart is wanted.
#[must_use]
pub fn wanted(query: &str) -> Vec<String> {
    split(query)
        .filter(|word| !PASSED_OVER.contains(&word.as_str()))
        .collect()
}

fn split(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
}

/// Whether `many` is `one` in the plural: maps, boxes, categories.
fn is_plural_of(many: &str, one: &str) -> bool {
    many.strip_suffix('s') == Some(one)
        || many.strip_suffix("es") == Some(one)
        || many
            .strip_suffix("ies")
            .is_some_and(|stem| one.strip_suffix('y') == Some(stem))
}

/// How many of `wanted` are among `words`. A word is found by its beginning,
/// by its plural, and by a longer word it begins, so "averaged" finds
/// `average`. A word of three letters begins too many others for the last.
#[must_use]
pub fn found(wanted: &[String], words: &str) -> usize {
    let held: Vec<String> = split(words).collect();
    let is = |word: &String| {
        held.iter().any(|h| {
            h.starts_with(word.as_str())
                || is_plural_of(word, h)
                || (h.chars().count() > 3 && word.starts_with(h.as_str()))
        })
    };
    wanted.iter().filter(|word| is(word)).count()
}

/// The columns `cell` draws, or reads for its step.
fn columns_of(cell: &Cell) -> Vec<String> {
    match cell {
        Cell::Chart { columns, .. } | Cell::Step { columns, .. } => columns.clone(),
        Cell::Choropleth { offer } => vec![offer.column.clone()],
        _ => Vec::new(),
    }
}

/// What the words box finds an entry by.
pub struct Sought {
    words: String,
    columns: Vec<String>,
}

/// How well an entry answers a query, the better the greater.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Answer {
    /// The words found, a column's name counted twice: "total amount" means the
    /// column `amount` before it means any total.
    score: usize,
    /// The columns drawn that nobody asked for, the fewer the better.
    unasked: std::cmp::Reverse<usize>,
}

impl Sought {
    /// What `cell` is found by.
    #[must_use]
    pub fn of(cell: &Cell) -> Self {
        Self {
            words: words_of(cell),
            columns: columns_of(cell),
        }
    }

    /// How well the entry answers `wanted`. `None` where it holds fewer than
    /// `least` of the words.
    #[must_use]
    pub fn answers(&self, wanted: &[String], least: usize) -> Option<Answer> {
        let hits = found(wanted, &self.words);
        if hits < least.max(1) {
            return None;
        }
        let named = self.columns.iter().filter(|c| {
            wanted
                .iter()
                .any(|word| found(std::slice::from_ref(word), c) > 0)
        });
        Some(Answer {
            score: hits + found(wanted, &self.columns.join(" ")),
            unasked: std::cmp::Reverse(self.columns.len() - named.count()),
        })
    }
}

#[cfg(test)]
mod tests;
