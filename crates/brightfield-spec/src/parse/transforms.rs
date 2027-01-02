//! Mark channel transforms, positional bin-and-count histogram lifting,
//! banded aggregates, ranked bar sorts, inline schema harvesting, and
//! shadowed-colour detection.

use crate::ast::{AggregateFunc, BinOperand, SpecValue};
use crate::layout::NumberOrColumn;
use crate::transform::{
    names_a_column, text_aggregates, TransformKind, TransformName, FIELD_CHANNELS, PLACING_CHANNELS,
};
use crate::vocab::{is_colour_literal, MarkKind};

use super::{dollar_ident, maybe_lift};

/// Mark channel fields that may carry a self-aggregating transform
/// (`fill: {count:}`, `fill: {avg: col}`, `r: {count:}`). Scoped to the
/// encoding channels the hexbin / self-aggregating-cell corpus uses, so a
/// single-key map at, say, `x: {bin: t}` (a positional bin transform) is not
/// mistaken for an aggregate. Pinned to what the vendored corpus exercises.
pub const AGGREGATE_CHANNEL_FIELDS: &[&str] = &["fill", "r"];

/// Single-key channel-map keys that are recognised Mosaic channel TRANSFORMS,
/// not aggregates — so a `{sql: 'POW(10, mag)'}` expression channel (the
/// vendored region-tests / earthquakes corpus uses `r: {sql: …}`) is left to
/// ordinary lifting instead of being mistaken for a typo'd aggregate and
/// warned about. Aggregates (`count`/`avg`/…) are matched by
/// [`AggregateFunc::from_wire`]; anything else on this list is a transform we
/// carry as a plain object; only a genuinely unknown key warns.
pub(super) const CHANNEL_TRANSFORM_KEYS: &[&str] = &["sql"];

/// The mark channels a renderer maps to ink. A single-key map on one of these
/// is a request to *compute* the channel (`x: {bin: t}`, `y: {count:}`), so
/// one that cannot be read leaves a hole in the drawing and is not an ignored
/// knob.
///
/// Deliberately narrower than [`crate::vocab::CONSUMED_MARK_OPTION_KEYS`],
/// which also carries scalars (`bins`, `binWidth`, `thresholds`, `geometry`,
/// `type`, `filterBy`) read as plain values that never carry a transform.
/// Warning on those would be guessing at a shape the corpus does not show.
pub(super) const RENDERED_CHANNEL_FIELDS: &[&str] = &[
    "x", "y", "x1", "y1", "x2", "y2", "fill", "stroke", "size", "text",
];

/// Mark options whose map is not a value a channel is computed from: the order
/// of a band, the extra channels by name, and the tooltip's own options.
pub(super) const NOT_CHANNEL_FIELDS: &[&str] = &["sort", "channels", "tip", "filter"];

/// The two positional channels a `bin` + `count` pair can occupy, in the order
/// [`binned_histogram`] tries them: `bin` on `x` counting on `y` (a `rectY`
/// histogram), then the transpose (`rectX`).
const BIN_COUNT_AXES: [(&str, &str); 2] = [("x", "y"), ("y", "x")];

/// The modifier keys a `{bin: col, …}` map may carry and still be lifted.
/// Anything else means the author asked for something the histogram's lowerer
/// does not do, and the pair is read as two transforms of its own.
const BIN_MODIFIER_KEYS: &[&str] = &["steps"];

/// The channels that, bound to a COLUMN, split a binned rect into groups. `z`
/// is the explicit grouping channel; `fill`/`stroke` group implicitly when they
/// name a field rather than a colour constant.
const GROUPING_CHANNEL_FIELDS: &[&str] = &["z", "fill", "stroke"];

/// One mark's lifted positional `bin` + `count` pair.
pub(super) struct BinnedHistogram {
    /// The positional channel carrying `{bin: …}` (`"x"` or `"y"`).
    pub(super) bin_channel: &'static str,
    /// The opposite positional channel, carrying `{count:}`.
    pub(super) count_channel: &'static str,
    /// What the `bin` names: a column, or an expression.
    pub(super) operand: BinOperand,
    /// The `steps:` hint, when written.
    pub(super) steps: Option<i64>,
}

/// The interval channels that make a bar a PRE-EXTENTED one — the author has
/// written both ends themselves, so there is nothing to aggregate and the
/// band lift is refused. Present on a mark, any one of them is enough.
const INTERVAL_CHANNEL_FIELDS: &[&str] = &["x1", "x2", "y1", "y2"];

/// The one key a `sort:` map may carry beside its channel entry.
const SORT_MODIFIER_KEYS: &[&str] = &["limit"];

/// One mark's lifted `sort:` — the ranked half of a ranked category bar:
/// `sort: { y: -x, limit: 10 }` on a `barX`.
pub(super) struct MarkSort {
    /// The channel whose order the sort sets — the mark's band axis.
    pub(super) channel: &'static str,
    /// The channel the order is read from — the mark's value axis.
    pub(super) by: &'static str,
    /// Whether the spec wrote the `-` prefix.
    pub(super) descending: bool,
    /// `limit:`, when written.
    pub(super) limit: Option<u64>,
}

/// The options that, bound to a column, give each mark a value of its own that
/// a grouped row does not carry. A `dot` or a `line` that writes one is not
/// summarised, since the grouped query holds the group and its summary alone.
pub(crate) const PER_ROW_FIELDS: &[&str] = &[
    "r", "size", "opacity", "text", "channels", "symbol", "rotate",
];

/// One mark's lifted positional aggregate over the column on its other axis:
/// `x: {sum: gold}` with `y: nationality` on a `barX`.
pub(super) struct BandedAggregate {
    /// The positional channel carrying the aggregate (`"x"` on a `barX`).
    pub(super) value_channel: &'static str,
    /// The aggregate written there.
    pub(super) func: AggregateFunc,
    /// The column the aggregate reads; `None` for `{count:}`.
    pub(super) column: Option<String>,
    /// The aggregate a `text` mark writes on its label, worked out over the
    /// same groups: `text: {avg: wind}` beside `y: {avg: wind}`.
    pub(super) label: Option<(AggregateFunc, Option<String>)>,
}

/// Resolve a mark's positional `bin` + `count` pair, or `None` when the mark
/// is not the plain histogram its lowerer draws.
///
/// A pair refused here is still drawn: each channel is read as a transform of
/// its own ([`crate::transform`]). The conditions keep the plain histogram to
/// what its lowerer can carry:
///
/// - **The mark kind** must bin positionally ([`MarkKind::bins_positionally`]).
/// - **Both halves** must be present, on opposite positional axes. A lone
///   `x: {bin: t}` has nothing to aggregate and a lone `y: {count:}` has
///   nothing to group by.
/// - **The `bin` map's keys** must be `bin`, `steps`, or a
///   [`BIN_MODIFIER_KEYS`] entry. An unrecognised modifier refuses the lift
///   rather than dropping it: honouring the `bin` and ignoring the modifier
///   would draw a different chart from the one asked for.
/// - **No grouping channel the lowerer cannot carry**
///   ([`binned_grouping_is_unsupported`]). A `fill:` naming a column is
///   carried: `RectLowerer` adds it to the GROUP BY and stacks the segments it
///   produces. Lifting a mark split by any other channel would collapse its
///   groups into one bar per bin, so its two halves are read as transforms.
pub(super) fn binned_histogram(
    kind: MarkKind,
    parent: &serde_yaml::Mapping,
) -> Option<BinnedHistogram> {
    if !kind.bins_positionally() || binned_grouping_is_unsupported(parent) {
        return None;
    }
    BIN_COUNT_AXES
        .iter()
        .find_map(|(bin_channel, count_channel)| {
            let (operand, steps) = bin_transform(channel_map_at(parent, bin_channel)?)?;
            is_count_transform(channel_map_at(parent, count_channel)?).then_some(BinnedHistogram {
                bin_channel,
                count_channel,
                operand,
                steps,
            })
        })
}

/// Resolve a mark's positional aggregate over the column on its other axis, or
/// `None` when the mark is not a summary brightfield computes.
///
/// The shape is one aggregate on the mark's VALUE axis and a plain column on
/// the other — `x: {sum: gold}` with `y: nationality` on a `barX`, or
/// `y: {avg: wind}` with `x: month` on a `lineY` — which lowers to one
/// `GROUP BY` on the plain column and one aggregate call.
///
/// As in [`binned_histogram`], a mark refused here is still drawn, from
/// transforms read a channel at a time. The conditions:
///
/// - **The mark kind** must draw a summary on that axis
///   ([`MarkKind::summary_axes`]). An aggregate on a bar's band axis is a
///   different chart from the one the kind names.
/// - **The other channel** must name a plain column. A `$param`, a map or a
///   number is not a category to group by, and inventing one would group by an
///   expression the author never wrote.
/// - **No interval channel** ([`INTERVAL_CHANNEL_FIELDS`]). A bar carrying
///   `x1`/`x2` already has both ends written; aggregating over it would throw
///   one of them away.
/// - **No grouping channel beyond the band itself**
///   ([`mark_is_grouped_beyond`]). This form holds one group column, so a bar
///   split by a second would collapse into one bar: the right TOTAL with the
///   composition silently gone. Read as transforms, both columns are groups.
/// - **A column-taking aggregate must name its column.** A bare `{sum:}` has
///   nothing to sum; degrading it to a count would answer a question nobody
///   asked.
/// - **No column of its own on a mark that is not a bar**
///   ([`PER_ROW_FIELDS`]): a dot sized by a column has a size a row, which a
///   grouped row does not hold. A `text` mark's label is the exception where a
///   group has one value for it: the group's own column, or an aggregate.
/// - **No non-count aggregate over a group or facet column.** A non-count
///   aggregate aliases to its source column, so naming the group column (or a
///   mark facet `fx`/`fy`) would emit two columns of that name and draw the
///   group value in place of the summary. `{count: col}` aliases to
///   `__bf_count` and stays distinct.
///
/// `{count: col}` is `COUNT(col)`, which leaves out the rows with no value in
/// `col`, and `{count:}` is `COUNT(*)`, as in Mosaic.
pub(super) fn banded_aggregate(
    kind: MarkKind,
    parent: &serde_yaml::Mapping,
) -> Option<BandedAggregate> {
    if INTERVAL_CHANNEL_FIELDS
        .iter()
        .any(|f| parent.contains_key(serde_yaml::Value::String((*f).to_string())))
    {
        return None;
    }
    let is_text = matches!(kind, MarkKind::Text | MarkKind::TextX | MarkKind::TextY);
    if kind.band_aggregate_axes().is_none()
        && PER_ROW_FIELDS
            .iter()
            .any(|f| !(is_text && *f == "text") && per_row(parent, f))
    {
        return None;
    }
    let label = is_text
        .then(|| channel_map_at(parent, "text"))
        .flatten()
        .and_then(aggregate_transform);
    kind.summary_axes()
        .iter()
        .find_map(|&(value_channel, group_channel)| {
            let group_key = group_key_at(parent, group_channel)?;
            if mark_is_grouped_beyond(parent, &group_key) {
                return None;
            }
            let names_the_group = || group_key_at(parent, "text").as_ref() == Some(&group_key);
            if is_text && per_row(parent, "text") && label.is_none() && !names_the_group() {
                return None;
            }
            let (func, column) = aggregate_transform(channel_map_at(parent, value_channel)?)?;
            if func != AggregateFunc::Count
                && column.as_deref().is_some_and(|col| {
                    group_key.matches_plain(col) || mark_facet_matches(parent, col)
                })
            {
                return None;
            }
            Some(BandedAggregate {
                value_channel,
                func,
                column,
                label: label.clone(),
            })
        })
}

/// Whether `parent` splits into panels on `col` (`fx` or `fy`, without
/// `facet: null` or `facet: false`), which adds `col` to the grouped query's
/// `GROUP BY` keys.
fn mark_facet_matches(parent: &serde_yaml::Mapping, col: &str) -> bool {
    let off = matches!(
        parent.get(serde_yaml::Value::String("facet".to_string())),
        Some(serde_yaml::Value::Null | serde_yaml::Value::Bool(false))
    );
    !off && ["fx", "fy"]
        .iter()
        .any(|f| plain_column_at(parent, f).is_some_and(|c| !c.is_empty() && c == col))
}

/// Whether `field` holds a per-row value rather than a mark-wide constant or a
/// group aggregate: a column, a non-aggregate map, or a `$param`. A number
/// written as text is a constant.
fn per_row(parent: &serde_yaml::Mapping, field: &str) -> bool {
    match parent.get(serde_yaml::Value::String(field.to_string())) {
        Some(serde_yaml::Value::String(s)) if field == "symbol" => names_a_column(field, s),
        Some(serde_yaml::Value::String(s)) => s.trim().parse::<f64>().is_err(),
        Some(serde_yaml::Value::Mapping(map)) => !map.keys().any(|k| {
            k.as_str()
                .and_then(crate::transform::TransformName::from_wire)
                .is_some_and(|t| t.kind() == crate::transform::TransformKind::Aggregate)
        }),
        _ => false,
    }
}

/// Resolve a mark's `sort:` into the order a lowerer can emit, or `None` when
/// the shape is one nothing computes.
///
/// `sort: { y: -x, limit: 10 }` on a `barX` orders the `y` band by the `x`
/// value, descending, and keeps ten bars.
///
/// Every condition below is a refusal that keeps the mark's
/// [`super::ParseWarning::UnconsumedSort`] rather than ordering by something the
/// author did not ask for:
///
/// - **The mark kind** must have a band axis
///   ([`MarkKind::band_aggregate_axes`]) — the one list `BarLowerer` is
///   registered against, so a lifted sort always has a reader.
/// - **The sort key** must be that band axis. `sort: {x: -y}` on a `barX` asks
///   for the value axis to be re-ordered, which is a continuous scale with no
///   order to set.
/// - **The value** must name the mark's value axis, optionally behind a single
///   `-`. Ordering a band by a channel that is not on the mark would need a
///   column the query does not select.
/// - **`limit:`** must be a positive integer. `0` and a negative both mean a
///   chart with nothing in it, which is worth a diagnostic rather than a blank
///   frame.
/// - **No other key.** Mosaic's `sort:` also takes `reverse`, `reduce` and an
///   explicit `order`; none of them reaches a lowerer, and honouring the half
///   of a map that does would order the bars while silently dropping the rest
///   of the instruction.
pub(super) fn mark_sort(kind: MarkKind, parent: &serde_yaml::Mapping) -> Option<MarkSort> {
    let (value_channel, band_channel) = match kind {
        MarkKind::ErrorbarX => ("x", "y"),
        MarkKind::ErrorbarY => ("y", "x"),
        _ => kind.band_aggregate_axes()?,
    };
    let m = channel_map_at(parent, "sort")?;
    let mut descending = None;
    let mut limit = None;
    for (k, v) in m {
        let key = k.as_str()?;
        if key == band_channel {
            let written = v.as_str()?;
            let (desc, named) = written
                .strip_prefix('-')
                .map_or((false, written), |rest| (true, rest));
            if named != value_channel {
                return None;
            }
            descending = Some(desc);
        } else if SORT_MODIFIER_KEYS.contains(&key) {
            let n = v.as_u64()?;
            if n == 0 {
                return None;
            }
            limit = Some(n);
        } else {
            return None;
        }
    }
    Some(MarkSort {
        channel: band_channel,
        by: value_channel,
        descending: descending?,
        limit,
    })
}

/// Whether `parent`'s `sort:` option is a row-ordering specification that a mark
/// of `kind` honours directly.
pub(super) fn row_sort_is_readable(kind: MarkKind, parent: &serde_yaml::Mapping) -> bool {
    if !matches!(
        kind,
        MarkKind::Area
            | MarkKind::AreaX
            | MarkKind::AreaY
            | MarkKind::Line
            | MarkKind::LineX
            | MarkKind::LineY
            | MarkKind::AxisX
            | MarkKind::AxisY
            | MarkKind::AxisFx
            | MarkKind::AxisFy
            | MarkKind::GridX
            | MarkKind::GridY
            | MarkKind::GridFx
            | MarkKind::GridFy
    ) && !crate::layout::mark_kind_orders_rows(kind, "sort")
        && !crate::layout::mark_kind_works_out_points(kind)
    {
        return false;
    }
    let Some(raw) = parent.get(serde_yaml::Value::String("sort".to_string())) else {
        return false;
    };
    let Some(value) = yaml_to_sort_value(raw) else {
        return false;
    };
    crate::layout::read_sort_spec(&value).is_some()
}

fn yaml_to_sort_value(raw: &serde_yaml::Value) -> Option<SpecValue> {
    Some(match raw {
        serde_yaml::Value::Null => SpecValue::Null,
        serde_yaml::Value::Bool(b) => SpecValue::Bool(*b),
        serde_yaml::Value::String(s) => SpecValue::String(s.clone()),
        serde_yaml::Value::Mapping(m) => {
            let mut obj = indexmap::IndexMap::new();
            for (k, v) in m {
                obj.insert(k.as_str()?.to_string(), yaml_to_sort_value(v)?);
            }
            SpecValue::Object(obj)
        }
        _ => return None,
    })
}

/// The column name written plainly at `channel` — a bare string that is not a
/// `$param` reference. `None` for every other shape.
fn plain_column_at(parent: &serde_yaml::Mapping, channel: &str) -> Option<String> {
    let s = parent
        .get(serde_yaml::Value::String(channel.to_string()))?
        .as_str()?;
    (dollar_ident(s).is_none()).then(|| s.to_string())
}

/// The `(func, column)` of a single-key aggregate map — `{count:}`,
/// `{count: col}`, `{sum: col}`, `{avg: col}`. `None` for any other shape, including a
/// recognised aggregate name carrying the wrong argument (see
/// [`banded_aggregate`] for why each of those is a refusal rather than a
/// best effort).
fn aggregate_transform(m: &serde_yaml::Mapping) -> Option<(AggregateFunc, Option<String>)> {
    let mut entries = m.iter();
    let (k, v) = entries.next()?;
    if entries.next().is_some() {
        return None;
    }
    let func = AggregateFunc::from_wire(k.as_str()?)?;
    match (func, v) {
        (AggregateFunc::Count, serde_yaml::Value::Null) => Some((func, None)),
        (_, serde_yaml::Value::String(col)) if dollar_ident(col).is_none() => {
            Some((func, Some(col.clone())))
        }
        _ => None,
    }
}

/// A band or group channel key recognised by [`banded_aggregate`]: either a
/// plain column name or a quoted struct field path (`{ sql: '"a"."b"', ... }`).
#[derive(PartialEq, Eq)]
enum GroupKey {
    Plain(String),
    Struct(Vec<String>),
}

impl GroupKey {
    fn matches_plain(&self, col: &str) -> bool {
        matches!(self, Self::Plain(name) if name == col)
    }
}

/// Extract a [`GroupKey`] from `channel` on `parent`: a plain non-param column
/// string or a `{ sql: '"struct"."field"' [, label: ...] }` struct access map.
fn group_key_at(parent: &serde_yaml::Mapping, channel: &str) -> Option<GroupKey> {
    if let Some(col) = plain_column_at(parent, channel) {
        return Some(GroupKey::Plain(col));
    }
    let m = channel_map_at(parent, channel)?;
    let mut sql_text = None;
    for (k, v) in m {
        match k.as_str()? {
            "sql" => sql_text = Some(v.as_str()?),
            "label" => {
                v.as_str()?;
            }
            _ => return None,
        }
    }
    let path = crate::transform::parse_struct_sql_path(sql_text?)?;
    Some(GroupKey::Struct(path))
}

/// Whether a mark carries a grouping channel that would split each band into
/// MORE than one bar.
///
/// The band column itself does not count. `observable-latency.yaml` writes
/// `fill: route` beside `y: route`: that colours one bar per route, it does
/// not stack two routes into one. A colour constant does not count either,
/// for the same reason [`binned_grouping_is_unsupported`] excludes it.
/// Anything else does.
fn mark_is_grouped_beyond(parent: &serde_yaml::Mapping, band: &GroupKey) -> bool {
    GROUPING_CHANNEL_FIELDS.iter().any(|field| {
        if group_key_at(parent, field).as_ref() == Some(band) {
            return false;
        }
        match parent.get(serde_yaml::Value::String((*field).to_string())) {
            None => false,
            Some(serde_yaml::Value::String(s)) => {
                !band.matches_plain(s) && (*field == "z" || !is_colour_literal(s))
            }
            // A non-string binding on a grouping channel (a map, a `$param`, a
            // number) is not the band column and not a colour constant, so it
            // may carry groups.
            Some(_) => true,
        }
    })
}

/// The mapping written at `channel`, or `None` when the channel is absent or
/// is not a map (a plain column, a literal, a `$param`).
fn channel_map_at<'a>(
    parent: &'a serde_yaml::Mapping,
    channel: &str,
) -> Option<&'a serde_yaml::Mapping> {
    match parent.get(serde_yaml::Value::String(channel.to_string()))? {
        serde_yaml::Value::Mapping(m) => Some(m),
        _ => None,
    }
}

/// The `(operand, steps)` of a `{bin: col}` / `{bin: col, steps: n}` map.
///
/// The operand is a column name or, in the spelling Mosaic's spec gives a
/// `SQLExpression` (`TransformField = string | ParamRef | SQLExpression |
/// Transform` in `packages/vgplot/spec/src/spec/Transform.ts`), an expression:
///
/// ```yaml
/// x: { bin: { sql: '"revenue" / 1e9' } }
/// ```
///
/// `None` for any other shape — including a `bin` whose value is neither, an
/// expression map carrying a key beside `sql:` (its `label:` included), and a
/// map carrying a modifier this lowerer does not honour.
fn bin_transform(m: &serde_yaml::Mapping) -> Option<(BinOperand, Option<i64>)> {
    let mut column: Option<BinOperand> = None;
    let mut steps: Option<i64> = None;
    for (k, v) in m {
        match k.as_str()? {
            "bin" => column = Some(bin_operand(v)?),
            "steps" => steps = Some(v.as_i64()?),
            other if BIN_MODIFIER_KEYS.contains(&other) => {}
            _ => return None,
        }
    }
    Some((column?, steps))
}

/// The value of a `bin:` key as a [`BinOperand`]: a column name, or a map
/// whose one key is `sql:`.
///
/// An expression that is one bare identifier, `{sql: revenue}`, is that column
/// and lifts as one. Kept as an expression it would be projected under its own
/// text, `(revenue) AS "revenue"`, beside the source's `revenue`, and the bins
/// would name a column the query holds twice.
fn bin_operand(v: &serde_yaml::Value) -> Option<BinOperand> {
    match v {
        serde_yaml::Value::String(column) => Some(BinOperand::Column(column.clone())),
        serde_yaml::Value::Mapping(m) if m.len() == 1 => {
            let expr = m.get(serde_yaml::Value::String("sql".to_string()))?;
            let expr = expr.as_str()?.to_string();
            Some(if is_bare_identifier(&expr) {
                BinOperand::Column(expr)
            } else {
                BinOperand::Expression(expr)
            })
        }
        _ => None,
    }
}

/// Whether `text` is an unquoted SQL identifier: a letter or `_`, then letters,
/// digits and `_`.
fn is_bare_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whether a channel map is exactly `{count:}` — the corpus writes it both
/// bare and as `{count: null}`, and both mean "count the rows in the group".
fn is_count_transform(m: &serde_yaml::Mapping) -> bool {
    let mut entries = m.iter();
    let Some((k, v)) = entries.next() else {
        return false;
    };
    entries.next().is_none() && k.as_str() == Some("count") && v.is_null()
}

/// Column names per inline data source, keyed by the `data:` entry's name.
///
/// An inline `data: { obs: [ {v: 1}, … ] }` is the only schema a spec carries
/// in itself; a `file:` or `query:` source's columns are DuckDB's and the
/// parser never asks.
pub(super) type InlineColumns =
    std::collections::HashMap<String, std::collections::HashSet<String>>;

/// Harvest [`InlineColumns`] from the raw root mapping.
///
/// Every key of every row object counts, not just the first row's: a ragged
/// source still HAS the column its later rows carry, and the question asked of
/// this map is "could this name be a column", where a false negative is the
/// expensive answer.
pub(super) fn inline_source_columns(root: &serde_yaml::Mapping) -> InlineColumns {
    let mut out = InlineColumns::new();
    let Some(serde_yaml::Value::Mapping(data)) =
        root.get(serde_yaml::Value::String("data".to_string()))
    else {
        return out;
    };
    for (name, def) in data {
        // The rows alone, or under `data:` beside their options. A `select:`
        // is SQL, so what it leaves is for DuckDB to say.
        let rows = match def {
            serde_yaml::Value::Mapping(entry)
                if entry.contains_key(serde_yaml::Value::String("select".to_string())) =>
            {
                None
            }
            serde_yaml::Value::Mapping(entry) => {
                entry.get(serde_yaml::Value::String("data".to_string()))
            }
            rows => Some(rows),
        };
        let (Some(name), Some(serde_yaml::Value::Sequence(rows))) = (name.as_str(), rows) else {
            continue;
        };
        let columns: std::collections::HashSet<String> = rows
            .iter()
            .filter_map(|row| match row {
                serde_yaml::Value::Mapping(m) => Some(m),
                _ => None,
            })
            .flat_map(|m| m.keys().filter_map(|k| k.as_str().map(str::to_string)))
            .collect();
        if !columns.is_empty() {
            out.insert(name.to_string(), columns);
        }
    }
    out
}

/// A `fill`/`stroke` string that reads as a colour constant but is also a
/// COLUMN of the mark's own source.
pub(super) struct ShadowedColour {
    /// The channel it sat on (`fill` or `stroke`).
    pub(super) field: &'static str,
    /// The name that is both, as written.
    pub(super) name: String,
    /// The data source that has a column by that name.
    pub(super) source: String,
}

/// The colour-versus-column collision, reported where the schema is knowable.
///
/// **This changes NOTHING about what is drawn — it reports, and that is all.**
/// The temptation is to refuse the histogram lift here, on the theory that a
/// real column means real groups. Refusing would blank a frame Mosaic renders:
/// unlifted, the two channels stay plain objects, which is exactly the
/// [`super::ParseWarning::UnconsumedChannelTransform`] case — no column reaches the
/// renderer and the mark draws no ink. Under the colour-constant rule
/// ([`is_colour_literal`]) `fill: gold` means the constant, so one bar per bin
/// carrying whole-row counts is the correct reading and there is no ambiguity
/// to protect the author from. Only their intent is in doubt, and a warning is
/// the right instrument for that.
///
/// Raised only where the shadow is PROVABLE: the mark reads an inline source
/// and that source has a column by that name.
pub(super) fn shadowed_colour(
    parent: &serde_yaml::Mapping,
    inline: &InlineColumns,
) -> Option<ShadowedColour> {
    let columns = mark_source_columns(parent, inline)?;
    GROUPING_CHANNEL_FIELDS.iter().find_map(|field| {
        if *field == "z" {
            return None;
        }
        let name = parent
            .get(serde_yaml::Value::String((*field).to_string()))?
            .as_str()?;
        (is_colour_literal(name) && columns.contains(name)).then(|| ShadowedColour {
            field,
            name: name.to_string(),
            source: mark_source_name(parent).unwrap_or_default().to_string(),
        })
    })
}

/// The inline columns of the source a mark reads, when it reads one.
fn mark_source_columns<'a>(
    parent: &serde_yaml::Mapping,
    inline: &'a InlineColumns,
) -> Option<&'a std::collections::HashSet<String>> {
    inline.get(mark_source_name(parent)?)
}

/// The `data: { from: … }` source name a mark reads.
fn mark_source_name(parent: &serde_yaml::Mapping) -> Option<&str> {
    let serde_yaml::Value::Mapping(data) =
        parent.get(serde_yaml::Value::String("data".to_string()))?
    else {
        return None;
    };
    data.get(serde_yaml::Value::String("from".to_string()))?
        .as_str()
}

/// Whether a mark binds a grouping channel the binned-rect lowerer does not
/// carry — the refusal [`binned_histogram`] turns on.
///
/// `fill: species` is carried and so is NOT a refusal: the lowerer groups by it
/// and the rect stacks the segments. Any other channel holding a column splits
/// the bars too ([`crate::transform::splitting_channels`]), and so does a value
/// that is not a string on `z`, `fill` or `stroke`. A mark refused here is read
/// as two transforms, whose grouping takes every channel.
///
/// A name that is BOTH a colour keyword and a column classifies as a colour
/// constant here, and is reported one level up by `shadowed_colour` rather
/// than silently taken (see [`is_colour_literal`]).
fn binned_grouping_is_unsupported(parent: &serde_yaml::Mapping) -> bool {
    GROUPING_CHANNEL_FIELDS.iter().any(|field| {
        match parent.get(serde_yaml::Value::String((*field).to_string())) {
            None => false,
            Some(_) if *field == "z" => true,
            Some(serde_yaml::Value::String(s)) => *field != "fill" && !is_colour_literal(s),
            Some(_) => true,
        }
    }) || parent.iter().any(|(key, value)| {
        matches!((key.as_str(), value.as_str()), (Some(key), Some(name))
            if key != "fill"
                && key != "symbol"
                && FIELD_CHANNELS.contains(&key)
                && !PLACING_CHANNELS.contains(&key)
                && dollar_ident(name).is_none()
                && names_a_column(key, name))
    })
}

/// Whether a channel's map names an expression or a transform. One that cannot
/// be read as its transform has a warning of its own.
fn names_a_transform(val: &serde_yaml::Value) -> bool {
    matches!(val, serde_yaml::Value::Mapping(map) if map.keys().any(|key| {
        key.as_str()
            .is_some_and(|key| key == "sql" || crate::transform::TransformName::from_wire(key).is_some())
    }))
}

/// Whether `val` is a transform that makes one value of many rows.
fn names_a_summary(val: &serde_yaml::Value) -> bool {
    let serde_yaml::Value::Mapping(map) = val else {
        return false;
    };
    // Over a window each row keeps a value of its own.
    if ["orderby", "partitionby", "rows", "range", "groups"]
        .iter()
        .any(|key| map.contains_key(key))
    {
        return false;
    }
    map.iter().any(|(key, value)| match key.as_str() {
        Some("sql") => value.as_str().is_some_and(text_aggregates),
        Some(key) => TransformName::from_wire(key)
            .is_some_and(|name| name.kind() == TransformKind::Aggregate),
        None => false,
    })
}

/// Whether `val` asks a mark for what it draws without being asked: a raster
/// or a heatmap filled by how many rows are in each cell. A summary of another
/// kind has a diagnostic of its own, and is not named here either.
pub(super) fn is_drawn_unasked(mark_name: &str, key: &str, val: &serde_yaml::Value) -> bool {
    matches!((mark_name, key), ("raster" | "heatmap", "fill"))
        && (val.is_mapping() || val.as_str() == Some("density"))
}

/// If `v` is a lift-shaped form, return the lifted ParamRef.
/// Accepts: bare `"$name"`; `{param: name}`; `{selection: name}`.
/// Whether a mark option value is written in a shape the renderer or hover
/// readout actually reads, for keys whose consumption depends on value shape
/// (`dx`, `dy`, `inset`, `fontSize`, `opacity`, `r`, `channels`, and
/// `shape` on the vector marks).
/// Shapes the pipeline drops still emit `ParseWarning::UnconsumedMarkOption`.
pub(super) fn consumed_option_shape_is_readable(
    mark_name: &str,
    key: &str,
    val: &serde_yaml::Value,
) -> bool {
    if key == "channels" {
        if maybe_lift(val).is_some() {
            return false;
        }
        return matches!(
            val,
            serde_yaml::Value::Mapping(m)
                if !m.is_empty()
                    && m.iter().all(|(k, v)| {
                        k.as_str().is_some_and(|s| !s.is_empty())
                            && v.as_str()
                                .is_some_and(|s| !s.is_empty() && dollar_ident(s).is_none())
                    })
        );
    }
    // A split is by a column or a value of each row. `facet` is read where it says
    // whether the mark is split, and not where it says how (`exclude`, `super`).
    match key {
        // A frame has no rows, and its title is its text. Any other mark's is a
        // column or a value of each row.
        "title" => {
            return matches!(val, serde_yaml::Value::Null)
                || val.as_str().is_some_and(|text| !text.is_empty())
                || maybe_lift(val).is_some()
                || (mark_name != "frame" && names_a_transform(val));
        }
        // A frame has no rows, and names the value of the panel it is drawn in.
        "fx" | "fy" if mark_name == "frame" => {
            return maybe_lift(val).is_none()
                && match val {
                    serde_yaml::Value::String(name) => !name.is_empty(),
                    serde_yaml::Value::Bool(_) | serde_yaml::Value::Number(_) => true,
                    _ => false,
                }
        }
        // The texts of an axis's ticks are a column's or a list, and a value to
        // set by hand is one text for them all.
        "text" if mark_name.starts_with("axis") => {
            return maybe_lift(val).is_none()
                && (matches!(
                    val,
                    serde_yaml::Value::Null
                        | serde_yaml::Value::Sequence(_)
                        | serde_yaml::Value::String(_)
                ) || names_a_transform(val))
        }
        "fx" | "fy" => {
            return maybe_lift(val).is_none()
                && (val.as_str().is_some_and(|s| !s.is_empty()) || names_a_transform(val))
        }
        "facet" => {
            return matches!(
                val,
                serde_yaml::Value::Null | serde_yaml::Value::Bool(false)
            ) || matches!(val.as_str(), Some("auto" | "include"))
        }
        _ => {}
    }
    // A raster and a heatmap take one colour, a column that splits them or a
    // summary of each cell's rows.
    if matches!((mark_name, key), ("raster" | "heatmap", "fill")) {
        return val.is_string() && maybe_lift(val).is_none() || names_a_transform(val);
    }
    // The query splits a curve by a column it is told of by name.
    if key == "z" && matches!(mark_name, "densityX" | "densityY") && maybe_lift(val).is_some() {
        return false;
    }
    // A density draws its own dots, and no summary of rows sizes one.
    if mark_name == "density" && key == "r" && names_a_summary(val) {
        return false;
    }
    if maybe_lift(val).is_some() {
        return true;
    }
    // The dots of a curve are not rows, so what sizes, turns or shapes them is one
    // value for them all.
    if matches!(mark_name, "densityX" | "densityY") {
        match key {
            "r" | "rotate" => return val.as_f64().is_some_and(f64::is_finite),
            "symbol" => {
                return val
                    .as_str()
                    .is_some_and(|name| crate::layout::Symbol::from_wire(name).is_some())
            }
            _ => {}
        }
    }
    if key == "clip" {
        return match val {
            serde_yaml::Value::Null | serde_yaml::Value::Bool(_) => true,
            serde_yaml::Value::String(word) => {
                ["frame", "sphere"].contains(&word.to_ascii_lowercase().as_str())
            }
            _ => false,
        };
    }
    // A paint, line, or text-style option has one reader, which says what it
    // takes. Text marks read their own `dx`/`dy` offsets below.
    if !(matches!(mark_name, "text" | "textX" | "textY") && matches!(key, "dx" | "dy")) {
        let written = match val {
            serde_yaml::Value::Null => SpecValue::Null,
            serde_yaml::Value::Bool(on) => SpecValue::Bool(*on),
            serde_yaml::Value::Number(n) => match n.as_i64() {
                Some(whole) => SpecValue::Integer(whole),
                None => SpecValue::Float(n.as_f64().unwrap_or(f64::NAN)),
            },
            serde_yaml::Value::String(text) => SpecValue::String(text.clone()),
            // No option of either kind takes a list or a map.
            _ => SpecValue::Array(Vec::new()),
        };
        // These draw bins or a fit, whose rows have no such column.
        let summarises =
            crate::vocab::MarkKind::from_wire(mark_name).is_some_and(|kind| kind.draws_a_summary());
        let takes_a_column = matches!(
            key,
            "opacity" | "fillOpacity" | "strokeOpacity" | "strokeWidth"
        );
        if names_a_transform(val) && (takes_a_column || matches!(key, "z" | "symbol" | "rotate")) {
            return key == "z" || !summarises || matches!(mark_name, "density" | "hexbin");
        }
        if summarises
            && takes_a_column
            && NumberOrColumn::read(&written).is_some_and(|read| read.column().is_some())
        {
            return false;
        }
        if let Some(reads) = crate::layout::paint_option_reads(key, &written) {
            return reads;
        }
    }
    let is_finite_number = |v: &serde_yaml::Value| match v {
        serde_yaml::Value::Number(n) => {
            n.as_i64().is_some() || n.as_u64().is_some() || n.as_f64().is_some_and(f64::is_finite)
        }
        _ => false,
    };
    match (mark_name, key) {
        ("dot" | "dotX" | "dotY" | "circle" | "density" | "hexbin" | "geo", "r") => {
            is_finite_number(val)
                || matches!(val, serde_yaml::Value::String(_))
                || names_a_transform(val)
        }
        ("text" | "textX" | "textY", "dx" | "dy")
        | (
            "barX" | "barY" | "rect" | "rectX" | "rectY" | "cell" | "cellX" | "cellY" | "frame"
            | "tickX" | "tickY" | "ruleX" | "ruleY" | "arrow" | "axisX" | "axisY" | "axisFx"
            | "axisFy" | "gridX" | "gridY" | "gridFx" | "gridFy",
            "inset",
        ) => is_finite_number(val),
        ("frame", "anchor") => {
            matches!(val, serde_yaml::Value::Null)
                || val
                    .as_str()
                    .is_some_and(|s| crate::layout::FrameEdge::from_wire(s).is_some())
        }
        ("axisX" | "axisFx" | "gridX" | "gridFx", "anchor") => val.as_str().is_some_and(|s| {
            matches!(
                crate::layout::FrameEdge::from_wire(s),
                Some(crate::layout::FrameEdge::Top | crate::layout::FrameEdge::Bottom)
            )
        }),
        ("axisY" | "axisFy" | "gridY" | "gridFy", "anchor") => val.as_str().is_some_and(|s| {
            matches!(
                crate::layout::FrameEdge::from_wire(s),
                Some(crate::layout::FrameEdge::Left | crate::layout::FrameEdge::Right)
            )
        }),
        (
            "axisX" | "axisY" | "axisFx" | "axisFy" | "gridX" | "gridY" | "gridFx" | "gridFy",
            "ticks",
        ) => match val {
            serde_yaml::Value::Number(n) => n.as_f64().is_some_and(|v| {
                v.is_finite() && (0.0..=crate::layout::MAX_TICK_COUNT as f64).contains(&v)
            }),
            serde_yaml::Value::Sequence(items) => items.iter().all(|item| {
                matches!(
                    item,
                    serde_yaml::Value::Number(_) | serde_yaml::Value::String(_)
                )
            }),
            _ => false,
        },
        (
            "axisX" | "axisY" | "axisFx" | "axisFy" | "gridX" | "gridY" | "gridFx" | "gridFy",
            "tickSpacing",
        ) => val.as_f64().is_some_and(|v| v.is_finite() && v > 0.0),
        (
            "axisX" | "axisY" | "axisFx" | "axisFy",
            "tickSize" | "tickPadding" | "tickRotate" | "labelOffset",
        ) => is_finite_number(val),
        ("axisX" | "axisY" | "axisFx" | "axisFy", "tickFormat") => match val {
            serde_yaml::Value::Null => true,
            serde_yaml::Value::String(s) => matches!(
                crate::layout::read_tick_format(&SpecValue::String(s.clone())),
                crate::layout::TickFormatReading::Format(_)
            ),
            _ => false,
        },
        ("axisX" | "axisY" | "axisFx" | "axisFy", "labelAnchor") => val
            .as_str()
            .is_some_and(|s| crate::layout::LabelAnchor::from_wire(s).is_some()),
        ("axisX" | "axisY" | "axisFx" | "axisFy", "labelArrow") => match val {
            serde_yaml::Value::Null | serde_yaml::Value::Bool(_) => true,
            serde_yaml::Value::String(s) => crate::layout::LabelArrow::from_wire(s).is_some(),
            _ => false,
        },
        (
            "axisX" | "axisY" | "axisFx" | "axisFy" | "gridX" | "gridY" | "gridFx" | "gridFy",
            "color",
        ) => val.as_str().is_some_and(crate::vocab::is_colour_literal),
        ("axisX" | "axisY" | "axisFx" | "axisFy", "textStroke") => {
            matches!(val, serde_yaml::Value::Null)
                || val.as_str().is_some_and(crate::vocab::is_colour_literal)
        }
        ("axisX" | "axisY" | "axisFx" | "axisFy", "textStrokeOpacity") => match val {
            serde_yaml::Value::Number(n) => n.as_f64().is_some_and(f64::is_finite),
            serde_yaml::Value::String(s) => s.trim().parse::<f64>().is_ok_and(f64::is_finite),
            _ => false,
        },
        ("axisX" | "axisY" | "axisFx" | "axisFy", "textStrokeWidth") => match val {
            serde_yaml::Value::Number(n) => n.as_f64().is_some_and(|v| v.is_finite() && v >= 0.0),
            serde_yaml::Value::String(s) => s
                .trim()
                .strip_suffix("px")
                .unwrap_or(s.trim())
                .trim()
                .parse::<f64>()
                .is_ok_and(|v| v.is_finite() && v >= 0.0),
            _ => false,
        },
        (
            "barX" | "barY" | "rect" | "rectX" | "rectY" | "cell" | "cellX" | "cellY" | "frame",
            "rx" | "ry",
        ) => val.as_f64().is_some_and(|r| r.is_finite() && r >= 0.0),
        // The two shapes Plot has names for; a shape written as code is not drawn.
        ("vector" | "vectorX" | "vectorY" | "spike", "shape") => {
            matches!(val.as_str(), Some("arrow" | "spike"))
        }
        // One value for the whole mark, where a calculation has one for each row.
        // A picture's own width and height are its rows'.
        (
            _,
            "anchor"
            | "bandwidth"
            | "dim"
            | "gap"
            | "imageRendering"
            | "interpolate"
            | "multiple"
            | "normalize"
            | "origin"
            | "pad"
            | "pixelSize"
            | "preserveAspectRatio"
            | "round"
            | "rx"
            | "ry"
            | "stack"
            | "unit",
        )
        | (
            "denseLine" | "rasterTile" | "raster" | "heatmap" | "contour" | "density",
            "width" | "height",
        ) => !names_a_transform(val),
        // A hexbin takes one colour or a summary of each hexagon's rows, and not
        // a column that splits them.
        ("hexbin", "fill") => val.as_str().is_none_or(crate::vocab::is_colour_literal),
        (
            "dot" | "dotX" | "dotY" | "circle" | "text" | "textX" | "textY" | "axisX" | "axisY"
            | "axisFx" | "axisFy",
            "frameAnchor",
        ) => val
            .as_str()
            .is_some_and(|s| crate::layout::FrameAnchor::from_wire(s).is_some()),
        ("text" | "textX" | "textY" | "axisX" | "axisY" | "axisFx" | "axisFy", "fontSize") => {
            match val {
                serde_yaml::Value::Number(n) => {
                    n.as_f64().is_some_and(|v| v.is_finite() && v > 0.0)
                }
                serde_yaml::Value::String(s) => {
                    let trimmed = s.trim();
                    let num = trimmed
                        .strip_suffix("px")
                        .or_else(|| trimmed.strip_suffix("pt"))
                        .or_else(|| trimmed.strip_suffix("em"))
                        .unwrap_or(trimmed)
                        .trim();
                    num.parse::<f64>().is_ok_and(|v| v.is_finite() && v > 0.0)
                }
                _ => false,
            }
        }
        (_, "opacity") => {
            is_finite_number(val)
                || names_a_transform(val)
                || matches!(val, serde_yaml::Value::String(s) if !s.trim().ends_with('%'))
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::super::{parse_spec, serialise_spec, Format, ParseWarning};
    use crate::ast::{Component, SpecValue, ValueOrParamRef};

    // -----------------------------------------------------------------------
    // Self-aggregating channel transforms (fill/r {count:}/{avg:})
    // -----------------------------------------------------------------------

    use crate::ast::{AggregateFunc, BinOperand};

    fn mark_channel(src: &str, channel: &str) -> ValueOrParamRef<SpecValue> {
        let out = parse_spec(src, Format::Yaml).expect("parses");
        let m = match out.spec.root.expect("root") {
            Component::Mark(m) => m,
            other => panic!("expected mark, got {other:?}"),
        };
        m.options.get(channel).expect("channel present").clone()
    }

    /// `fill: {count:}` (flights-hexbin / mark-types) parses to a
    /// typed count aggregate with no source column.
    #[test]
    fn fill_count_parses_to_aggregate() {
        let entry = mark_channel("mark: hexbin\nfill: { count: }\n", "fill");
        assert_eq!(
            entry,
            ValueOrParamRef::Value(SpecValue::Aggregate {
                func: AggregateFunc::Count,
                column: None,
            })
        );
    }

    /// `fill: {avg: score_value}` (wnba-shots) parses to a typed avg
    /// aggregate carrying its source column.
    #[test]
    fn fill_avg_parses_to_aggregate_with_column() {
        let entry = mark_channel("mark: hexbin\nfill: { avg: score_value }\n", "fill");
        assert_eq!(
            entry,
            ValueOrParamRef::Value(SpecValue::Aggregate {
                func: AggregateFunc::Avg,
                column: Some("score_value".to_string()),
            })
        );
    }

    /// `r: {count:}` (wnba-shots) parses to an aggregate on the r
    /// channel — recorded, deferred at execution, NOT a parse error.
    #[test]
    fn r_count_parses_to_aggregate() {
        let out = parse_spec("mark: hexbin\nr: { count: }\n", Format::Yaml).expect("parses");
        let m = match out.spec.root.unwrap() {
            Component::Mark(m) => m,
            _ => panic!("mark"),
        };
        assert_eq!(
            m.options.get("r"),
            Some(&ValueOrParamRef::Value(SpecValue::Aggregate {
                func: AggregateFunc::Count,
                column: None,
            }))
        );
        assert!(
            !out.warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::UnknownAggregate { .. })),
            "count is a recognised aggregate — no warning"
        );
    }

    /// `mean` is an accepted alias for `avg`.
    #[test]
    fn mean_aliases_avg() {
        let entry = mark_channel("mark: hexbin\nfill: { mean: v }\n", "fill");
        assert_eq!(
            entry,
            ValueOrParamRef::Value(SpecValue::Aggregate {
                func: AggregateFunc::Avg,
                column: Some("v".to_string()),
            })
        );
    }

    /// an UNKNOWN aggregate name warns (naming it) and degrades to a
    /// plain object — never a silent column lookup for a column named after the
    /// key. The renderer's channel extraction ignores the object.
    #[test]
    fn unknown_aggregate_warns_and_degrades() {
        let out = parse_spec("mark: hexbin\nfill: { stdev: v }\n", Format::Yaml).expect("parses");
        assert!(
            out.warnings.iter().any(|w| matches!(
                w,
                ParseWarning::UnknownAggregate { field, name }
                    if field == "fill" && name == "stdev"
            )),
            "expected UnknownAggregate for fill.stdev, got {:?}",
            out.warnings
        );
        let m = match out.spec.root.unwrap() {
            Component::Mark(m) => m,
            _ => panic!("mark"),
        };
        // Degraded to an object, NOT an aggregate and NOT a column ref.
        assert!(matches!(
            m.options.get("fill"),
            Some(ValueOrParamRef::Value(SpecValue::Object(_)))
        ));
    }

    // -----------------------------------------------------------------------
    // Positional bin + count (the rect histogram idiom)
    // -----------------------------------------------------------------------

    /// A `rectY` binding `{bin: col}` on one positional channel and `{count:}`
    /// on the other lifts BOTH, as a pair — with the `steps:` hint carried.
    #[test]
    fn a_rect_bin_and_count_pair_lifts_together() {
        let src = "mark: rectY\nx: { bin: delay, steps: 60 }\ny: { count: }\nfill: steelblue\n";
        assert_eq!(
            mark_channel(src, "x"),
            ValueOrParamRef::Value(SpecValue::Bin {
                operand: BinOperand::Column("delay".to_string()),
                steps: Some(60),
            })
        );
        assert_eq!(
            mark_channel(src, "y"),
            ValueOrParamRef::Value(SpecValue::Aggregate {
                func: AggregateFunc::Count,
                column: None,
            })
        );
        // The transpose, and the bare `{bin: col}` with no hint.
        assert_eq!(
            mark_channel("mark: rectX\nx: { count: }\ny: { bin: delay }\n", "y"),
            ValueOrParamRef::Value(SpecValue::Bin {
                operand: BinOperand::Column("delay".to_string()),
                steps: None,
            })
        );
    }

    /// Every refusal, in one place. Each leaves the channels to be read as
    /// transforms of their own. The one grouping channel the lowerer CAN carry — a column-valued `fill` —
    /// is pinned separately, as a LIFT rather than a refusal, in
    /// [`a_column_valued_fill_still_lifts_the_bin_as_a_stack`].
    #[test]
    fn the_bin_lift_refuses_everything_it_cannot_compute() {
        let refused = |src: &str, why: &str| {
            let entry = mark_channel(src, if src.contains("y: { bin") { "y" } else { "x" });
            assert!(
                !matches!(entry, ValueOrParamRef::Value(SpecValue::Bin { .. })),
                "{why}: lifted anyway ({entry:?})"
            );
        };
        // A mark kind with no binning lowerer.
        refused(
            "mark: dot\nx: { bin: delay }\ny: { count: }\n",
            "only the rect family bins positionally",
        );
        // Half the idiom: a bin with nothing to aggregate.
        refused(
            "mark: rectY\nx: { bin: delay }\ny: value\n",
            "a bin with no count opposite it has nothing to group",
        );
        // An explicit `z`, whatever the fill.
        refused(
            "mark: rectY\nx: { bin: delay }\ny: { count: }\nz: version\nfill: steelblue\n",
            "`z` is Mosaic's grouping channel",
        );
        // A field-valued `stroke` splits the bars, which the plain histogram
        // does for `fill` alone.
        refused(
            "mark: rectY\nx: { bin: delay }\ny: { count: }\nstroke: version\nfill: steelblue\n",
            "a split by `stroke` is read as two transforms",
        );
        // A non-string binding on a colour channel (here a map): not a
        // colour constant, and not a column name either.
        refused(
            "mark: rectY\nx: { bin: delay }\ny: { count: }\nfill: { sql: 'a + b' }\n",
            "a non-string binding on a colour channel is neither literal nor column",
        );
        // A modifier the lowerer does not honour. Honouring the `bin` and
        // ignoring the modifier would draw a chart nobody asked for.
        refused(
            "mark: rectY\nx: { bin: delay, interval: day }\ny: { count: }\n",
            "an unknown modifier beside the bin",
        );
        // A bin over an aggregate: one number per group is not a value each
        // row carries, so there is nothing to cut into bins.
        refused(
            "mark: rectY\nx: { bin: { agg: 'sum(a)' } }\ny: { count: }\n",
            "the bin must name a column or a row-level expression",
        );
        // An expression carrying a key beside its `sql:`. Mosaic's `label:`
        // titles the axis, which this lift has nowhere to carry, so it is
        // refused rather than dropped.
        refused(
            "mark: rectY\nx: { bin: { sql: 'a + b', label: Total } }\ny: { count: }\n",
            "an expression key the lift does not honour",
        );
    }

    /// A bin takes an expression as well as a column, in the spelling
    /// Mosaic's spec gives an expression anywhere it takes a transform field:
    /// a map whose one key is `sql:`.
    #[test]
    fn bin_takes_an_expression() {
        let src = "mark: rectY\nx: { bin: { sql: '\"revenue\" / 1e9' } }\ny: { count: }\n";
        assert_eq!(
            mark_channel(src, "x"),
            ValueOrParamRef::Value(SpecValue::Bin {
                operand: BinOperand::Expression("\"revenue\" / 1e9".to_string()),
                steps: None,
            })
        );
    }

    /// An expression that is one bare column name is that column. Lifted as
    /// an expression, the bin would project a second `revenue` beside the
    /// source's own.
    #[test]
    fn an_expression_naming_one_column_bins_that_column() {
        let src = "mark: rectY\nx: { bin: { sql: revenue } }\ny: { count: }\n";
        assert_eq!(
            mark_channel(src, "x"),
            ValueOrParamRef::Value(SpecValue::Bin {
                operand: BinOperand::Column("revenue".to_string()),
                steps: None,
            })
        );
    }

    /// The one grouping channel the lowerer CAN carry: a `fill:` naming a
    /// column lifts the bin exactly as a plain histogram does.
    /// `RectLowerer` carries the column into the GROUP BY and stacks the
    /// segments it produces, so the refusal pinned in
    /// [`the_bin_lift_refuses_everything_it_cannot_compute`] does not reach
    /// this case.
    #[test]
    fn a_column_valued_fill_still_lifts_the_bin_as_a_stack() {
        let entry = mark_channel(
            "mark: rectY\nx: { bin: delay }\ny: { count: }\nfill: version\n",
            "x",
        );
        assert_eq!(
            entry,
            ValueOrParamRef::Value(SpecValue::Bin {
                operand: BinOperand::Column("delay".to_string()),
                steps: None,
            })
        );
    }

    /// A CSS colour keyword that is also a COLUMN of the mark's own source
    /// still draws, and says so.
    ///
    /// **The histogram must still lift.** Refusing it would blank a frame
    /// Mosaic renders, over a grouping the spec never asked for. Only the
    /// author's intent is in doubt, which no amount of parsing can settle —
    /// hence a warning and not a refusal. This pins both halves at once,
    /// because getting the warning right while quietly dropping the picture is
    /// the failure that shipped here first.
    ///
    /// Two sources make it a test of the RESOLUTION rather than of the keyword:
    /// identical mark text, one source with a `gold` column and one without,
    /// same lifted result, different diagnostic.
    #[test]
    fn a_colour_name_that_is_also_a_column_still_lifts_and_says_so() {
        let spec = |rows: &str| {
            format!(
                "data:\n  obs: {rows}\nplot:\n  - mark: rectY\n    data: {{ from: obs }}\n    \
                 x: {{ bin: v }}\n    y: {{ count: }}\n    fill: gold\n"
            )
        };
        let parse = |src: &str| parse_spec(src, Format::Yaml).expect("parses");

        // No `gold` column: `fill: gold` is unambiguously the colour, the pair
        // lifts, and nothing is said.
        let clean = parse(&spec("[ { v: 1 }, { v: 2 } ]"));
        let mark = match &clean.spec.root {
            Some(Component::Plot(p)) => match &p.items[0] {
                Component::Mark(m) => m.clone(),
                other => panic!("expected mark, got {other:?}"),
            },
            other => panic!("expected plot, got {other:?}"),
        };
        assert!(
            matches!(
                mark.options.get("x"),
                Some(ValueOrParamRef::Value(SpecValue::Bin { .. }))
            ),
            "an unshadowed colour keyword still lifts: {:?}",
            mark.options.get("x")
        );
        assert!(
            !clean
                .warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::ColourNameShadowsColumn { .. })),
            "nothing to shadow, so nothing to say: {:?}",
            clean.warnings
        );

        // Same mark, a source that HAS a `gold` column. The lift is identical;
        // the only difference is that the collision is named.
        let shadowed = parse(&spec("[ { v: 1, gold: 3 }, { v: 2, gold: 4 } ]"));
        let mark = match &shadowed.spec.root {
            Some(Component::Plot(p)) => match &p.items[0] {
                Component::Mark(m) => m.clone(),
                other => panic!("expected mark, got {other:?}"),
            },
            other => panic!("expected plot, got {other:?}"),
        };
        assert!(
            matches!(
                mark.options.get("x"),
                Some(ValueOrParamRef::Value(SpecValue::Bin { .. }))
            ),
            "a shadowed colour name must not blank a frame Mosaic renders: {:?}",
            mark.options.get("x")
        );
        let uncomputed: Vec<String> = shadowed
            .warnings
            .iter()
            .filter(|w| matches!(w, ParseWarning::UnconsumedChannelTransform { .. }))
            .map(ToString::to_string)
            .collect();
        assert!(
            uncomputed.is_empty(),
            "the pair lifted, so neither channel is uncomputed: {uncomputed:?}"
        );

        // And the collision names itself, so an author who meant the column
        // learns that the spec does not say so.
        let said = shadowed
            .warnings
            .iter()
            .find(|w| matches!(w, ParseWarning::ColourNameShadowsColumn { .. }))
            .map(ToString::to_string)
            .expect("the shadow must be reported");
        assert!(
            said.contains("fill: gold"),
            "names what was written: {said}"
        );
        assert!(said.contains('`'), "quotes the names: {said}");
        assert!(
            said.contains("obs"),
            "names the source that has the column: {said}"
        );

        // The three above pin the message's SHAPE — which names it mentions —
        // and the false message this line replaced satisfied every one, so they
        // are not enough on their own. What follows pins CLAIMS.
        //
        // Both are stated as bans on saying something FALSE, never as a
        // required phrase. An earlier attempt asserted the exact wording and
        // rejected a truer rewrite for not matching it; a message can be
        // rephrased freely, it just may not assert either of these.
        assert!(
            !said.contains("z: "),
            "must not offer `z:` as the remedy: it splits the bars and cannot \
             colour them: {said}"
        );
        assert!(
            !said.contains("uncomputed"),
            "must not say the pair was left uncomputed: it lifted, and the \
             assertion above proves it — {said}"
        );
        assert!(
            !said.contains("default colour"),
            "must not say the bars stay the default colour: a colour keyword \
             now reaches the canvas, and this clause outlived the gap it \
             described. `crates/brightfield-shell/tests/colour_literals.rs` \
             renders `fill: gold` over a source WITH a `gold` column and reads \
             #ffd700 off the picture — {said}"
        );
    }

    /// The shadow check reads the mark's OWN source, reads the whole file, and
    /// reads every row of it.
    ///
    /// Four failure modes it would be easy to ship: keying off any inline
    /// source rather than the one the mark names (which would report a
    /// collision over a source that does not have the column), depending on
    /// `data:` preceding `plot:` in the document, which is the author's key
    /// order and not a guarantee, harvesting only the first row's keys, which
    /// misses a ragged source, and mistaking the `file:` gap for coverage.
    #[test]
    fn the_shadow_is_resolved_against_the_marks_own_source_whatever_the_key_order() {
        let quiet = |src: &str| {
            let out = parse_spec(src, Format::Yaml).expect("parses");
            !out.warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::ColourNameShadowsColumn { .. }))
        };
        // `plot:` written first, `data:` last: the harvest is a pre-pass, so
        // the column is still found.
        assert!(
            !quiet(
                "plot:\n  - mark: rectY\n    data: { from: obs }\n    x: { bin: v }\n    \
                 y: { count: }\n    fill: gold\ndata:\n  obs: [ { v: 1, gold: 3 } ]\n"
            ),
            "a source declared after the mark that reads it is still its source"
        );
        // A `gold` column on a DIFFERENT source is not this mark's problem.
        assert!(
            quiet(
                "data:\n  obs: [ { v: 1 } ]\n  other: [ { gold: 3 } ]\nplot:\n  - mark: rectY\n    \
                 data: { from: obs }\n    x: { bin: v }\n    y: { count: }\n    fill: gold\n"
            ),
            "the shadow is per-source, not per-document"
        );
        // A RAGGED source: `gold` appears only on the second row. Inline rows
        // are free-form mappings, so the column set is the union of every
        // row's keys and not the first row's. Harvesting one row would go
        // quiet here, which is the expensive direction to be wrong in — the
        // author who meant the column would never learn they lost it.
        assert!(
            !quiet(
                "data:\n  obs: [ { v: 1 }, { v: 2, gold: 3 } ]\nplot:\n  - mark: rectY\n    \
                 data: { from: obs }\n    x: { bin: v }\n    y: { count: }\n    fill: gold\n"
            ),
            "the column set is the union of every row's keys, not the first row's"
        );
        // A `file:` source carries no schema here, so the same spec is
        // unresolvable and keeps the reference reading. This is the honest
        // limit of the check, and pinning it stops it being mistaken for
        // coverage it does not have.
        assert!(
            quiet(
                "data:\n  obs: { file: obs.parquet }\nplot:\n  - mark: rectY\n    \
                 data: { from: obs }\n    x: { bin: v }\n    y: { count: }\n    fill: gold\n"
            ),
            "nothing in the parse path knows a parquet's columns"
        );
    }

    /// The lifted pair re-serialises to the shape it was written in, so
    /// `parse → serialise → parse` stays idempotent. The `steps:` key appears
    /// only when the spec wrote one.
    #[test]
    fn a_lifted_bin_re_serialises_to_its_wire_form() {
        for src in [
            "mark: rectY\nx: { bin: delay }\ny: { count: }\n",
            "mark: rectY\nx: { bin: delay, steps: 60 }\ny: { count: }\n",
            "mark: rectY\nx: { bin: { sql: '\"revenue\" / 1e9' } }\ny: { count: }\n",
        ] {
            let first = parse_spec(src, Format::Yaml).expect("parses");
            let wire = serialise_spec(&first.spec).expect("serialises");
            let second = parse_spec(&wire, Format::Yaml).expect("re-parses");
            assert_eq!(
                first.spec, second.spec,
                "round trip changed the spec; wire form was:\n{wire}"
            );
        }
        let wire = serialise_spec(
            &parse_spec(
                "mark: rectY\nx: { bin: delay }\ny: { count: }\n",
                Format::Yaml,
            )
            .expect("parses")
            .spec,
        )
        .expect("serialises");
        assert!(
            !wire.contains("steps"),
            "a spec that took the default must not gain a `steps` key: {wire}"
        );
    }

    /// plain column/literal/param fill channels are untouched by
    /// aggregate detection.
    #[test]
    fn plain_fill_channels_untouched() {
        // String column.
        assert_eq!(
            mark_channel("mark: dot\nfill: species\n", "fill"),
            ValueOrParamRef::Value(SpecValue::String("species".to_string()))
        );
        // Literal colour.
        assert_eq!(
            mark_channel("mark: dot\nfill: steelblue\n", "fill"),
            ValueOrParamRef::Value(SpecValue::String("steelblue".to_string()))
        );
        // Param ref still lifts to the outer Param wrapper.
        assert!(mark_channel("mark: dot\nfill: $c\n", "fill").is_param());
        // `{param: c}` shorthand at fill still lifts to a ParamRef, not an aggregate.
        assert!(mark_channel("mark: dot\nfill: { param: c }\n", "fill").is_param());
    }

    /// the three vendored corpus specs with aggregate channels parse
    /// cleanly (no error) after the aggregate form lands.
    #[test]
    fn vendored_hexbin_corpus_parses() {
        for name in ["flights-hexbin", "wnba-shots", "mark-types"] {
            let path = format!(
                "{}/vendor/mosaic-specs/yaml/{name}.yaml",
                env!("CARGO_MANIFEST_DIR")
            );
            let src = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
            parse_spec(&src, Format::Yaml)
                .unwrap_or_else(|e| panic!("corpus {name} failed to parse: {e}"));
        }
    }

    /// A Mosaic `{sql: …}` channel-transform expression is NOT a
    /// typo'd aggregate — the vendored specs that carry `r: {sql: 'POW(10, mag)'}`
    /// must parse with ZERO `UnknownAggregate` warnings (the warning is
    /// author-facing via the app's stderr).
    #[test]
    fn f2_sql_channel_expression_emits_no_unknown_aggregate_warning() {
        for name in ["region-tests", "earthquakes-feed", "earthquakes-globe"] {
            let path = format!(
                "{}/vendor/mosaic-specs/yaml/{name}.yaml",
                env!("CARGO_MANIFEST_DIR")
            );
            let src = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
            let out = parse_spec(&src, Format::Yaml)
                .unwrap_or_else(|e| panic!("corpus {name} failed to parse: {e}"));
            let unknown: Vec<_> = out
                .warnings
                .iter()
                .filter(|w| matches!(w, ParseWarning::UnknownAggregate { .. }))
                .collect();
            assert!(
                unknown.is_empty(),
                "corpus {name}: sql channel transform must not warn, got {unknown:?}"
            );
        }
    }

    /// What `y` of a one-mark plot reads as.
    fn y_of(mark: &str) -> Option<ValueOrParamRef<SpecValue>> {
        let src = format!("plot:\n  - {mark}\n");
        let spec = parse_spec(&src, Format::Yaml).expect("parses").spec;
        let Some(Component::Plot(plot)) = &spec.root else {
            panic!("expected a plot")
        };
        let Component::Mark(mark) = &plot.items[0] else {
            panic!("expected a mark")
        };
        // The shelf asks `mark_could_summarise` before it writes a summary, so
        // the two must agree on the shapes here.
        assert_eq!(
            crate::analysis::mark_could_summarise(mark, "y"),
            matches!(
                mark.options.get("y"),
                Some(ValueOrParamRef::Value(SpecValue::Aggregate { .. }))
            ),
            "{mark:?}"
        );
        mark.options.get("y").cloned()
    }

    fn summary(func: AggregateFunc, column: Option<&str>) -> Option<ValueOrParamRef<SpecValue>> {
        Some(ValueOrParamRef::Value(SpecValue::Aggregate {
            func,
            column: column.map(str::to_string),
        }))
    }

    /// A summary on `y` is lifted for each mark that draws one, `count` with a
    /// column or without.
    #[test]
    fn a_mark_that_could_summarise_is_one_the_parser_lifts() {
        for kind in ["barY", "dot", "line", "lineY", "areaY", "text"] {
            for (written, func, column) in [
                ("avg: wind", AggregateFunc::Avg, Some("wind")),
                ("count: wind", AggregateFunc::Count, Some("wind")),
                ("count: ", AggregateFunc::Count, None),
            ] {
                let mark = format!("{{ mark: {kind}, x: weather, y: {{ {written} }} }}");
                assert_eq!(y_of(&mark), summary(func, column), "{mark}");
            }
        }
        for constant in ["r: 4", "fill: steelblue", "opacity: 0.5", "fill: weather"] {
            let mark = format!("{{ mark: dot, x: weather, y: {{ avg: wind }}, {constant} }}");
            assert_eq!(y_of(&mark), summary(AggregateFunc::Avg, Some("wind")));
        }
    }

    /// A mark with a value of its own a row, or a column that would split each
    /// group, is not summarised, and nor is a kind that draws no summary. A
    /// non-count aggregate that names its own group or facet column is refused
    /// too, because its alias would collide with the group key.
    #[test]
    fn a_mark_split_beyond_its_groups_is_not_summarised() {
        for mark in [
            "{ mark: dot, x: weather, y: { avg: wind }, fill: year }",
            "{ mark: line, x: weather, y: { avg: wind }, z: year }",
            "{ mark: dot, x: weather, y: { avg: wind }, r: rain }",
            "{ mark: barY, y: { avg: wind } }",
            "{ mark: barX, x: weather, y: { avg: wind } }",
            "{ mark: text, x: weather, y: { avg: wind }, text: rain }",
            "{ mark: dot, x: wind, y: { sum: wind } }",
            "{ mark: dot, x: wind, y: { avg: wind } }",
            "{ mark: dot, x: wind, y: { min: wind } }",
            "{ mark: dot, x: wind, y: { max: wind } }",
            "{ mark: barY, x: wind, y: { sum: wind } }",
            "{ mark: line, x: wind, y: { sum: wind } }",
            "{ mark: areaY, x: wind, y: { sum: wind } }",
            "{ mark: text, x: wind, y: { sum: wind }, text: wind }",
            "{ mark: dot, x: weather, y: { sum: wind }, fx: wind }",
            "{ mark: dot, x: weather, y: { sum: wind }, fy: wind }",
        ] {
            let y = y_of(mark);
            assert!(
                !matches!(y, Some(ValueOrParamRef::Value(SpecValue::Aggregate { .. }))),
                "{mark}: {y:?}"
            );
        }

        // `count` aliases to `__bf_count`, so counting the group column does
        // not collide with the group key; `facet: false` turns the facet off.
        for (mark, want) in [
            (
                "{ mark: dot, x: wind, y: { count: wind } }",
                summary(AggregateFunc::Count, Some("wind")),
            ),
            (
                "{ mark: dot, x: wind, y: { count: } }",
                summary(AggregateFunc::Count, None),
            ),
            (
                "{ mark: dot, x: weather, y: { sum: wind }, fx: wind, facet: false }",
                summary(AggregateFunc::Sum, Some("wind")),
            ),
        ] {
            assert_eq!(y_of(mark), want, "{mark}");
        }

        // Same check along `x` (such as `barX` and `dot`).
        for mark in [
            "{ mark: barX, y: wind, x: { sum: wind } }",
            "{ mark: dot, y: wind, x: { sum: wind } }",
        ] {
            let out = parse_spec(&format!("plot:\n  - {mark}\n"), Format::Yaml).expect("parses");
            let Some(Component::Plot(plot)) = &out.spec.root else {
                panic!("expected a plot")
            };
            let Component::Mark(parsed) = &plot.items[0] else {
                panic!("expected a mark")
            };
            assert!(
                !matches!(
                    parsed.options.get("x"),
                    Some(ValueOrParamRef::Value(SpecValue::Aggregate { .. }))
                ),
                "{mark}: {:?}",
                parsed.options.get("x")
            );
            assert!(
                !crate::analysis::mark_could_summarise(parsed, "x"),
                "{mark}"
            );
            // It is computed under a name of its own instead.
            assert!(
                matches!(
                    parsed.options.get("x"),
                    Some(ValueOrParamRef::Value(SpecValue::Transform(_)))
                ),
                "{mark}: {:?}",
                parsed.options.get("x")
            );
            assert!(out.warnings.is_empty(), "{mark}: {:?}", out.warnings);
        }
    }

    /// A label worked out over the groups is lifted with the axis it stands on,
    /// and the group's own name may label it. With no summary on an axis it is
    /// calculated as any other channel is, over the rows that share a point.
    #[test]
    fn a_label_is_summarised_with_the_axis_it_stands_on() {
        let label_of = |mark: &str| {
            let out = parse_spec(mark, Format::Yaml).expect("parses");
            let Some(Component::Mark(m)) = out.spec.root else {
                panic!("expected a mark");
            };
            let named = out
                .warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::UnconsumedChannelTransform { .. }));
            if matches!(
                m.options.get("y"),
                Some(ValueOrParamRef::Value(SpecValue::Aggregate { .. }))
            ) {
                assert!(crate::analysis::mark_could_summarise(&m, "y"), "{mark}");
            }
            (m.options.get("text").cloned(), named)
        };
        assert_eq!(
            label_of("{ mark: text, x: weather, y: { avg: wind }, text: { max: rain } }"),
            (summary(AggregateFunc::Max, Some("rain")), false)
        );
        assert_eq!(
            label_of("{ mark: text, x: weather, y: { avg: wind }, text: weather }"),
            (
                Some(ValueOrParamRef::Value(SpecValue::String("weather".into()))),
                false
            )
        );
        let (label, named) = label_of("{ mark: text, x: weather, y: wind, text: { avg: wind } }");
        assert!(!named, "a label over the rows of each point is calculated");
        assert!(matches!(
            label,
            Some(ValueOrParamRef::Value(SpecValue::Transform(_)))
        ));
    }

    /// an aggregate channel round-trips through serialise → parse.
    #[test]
    fn aggregate_channel_round_trips() {
        let src = "mark: hexbin\nfill: { avg: score_value }\nr: { count: }\n";
        let a = parse_spec(src, Format::Yaml).expect("first parse");
        let serialised = serde_yaml::to_string(&a.spec).expect("serialise");
        let b = parse_spec(&serialised, Format::Yaml).expect("second parse");
        assert_eq!(a.spec, b.spec, "serialised:\n{serialised}");
    }

    #[test]
    fn text_marks_validate_paint_and_styling_options_and_numeric_offsets() {
        for mark_name in ["text", "textX", "textY"] {
            for (opt, key) in [
                ("lineAnchor: bogus", "lineAnchor"),
                ("textOverflow: bogus", "textOverflow"),
                ("strokeWidth: -1", "strokeWidth"),
                ("dx: '5'", "dx"),
            ] {
                let src = format!(
                    "data:\n  t: [{{ x: 1, y: 2, label: a }}]\n\
                     plot:\n  - {{ mark: {mark_name}, data: {{ from: t }}, x: x, y: y, text: label, {opt} }}\n"
                );
                let out = parse_spec(&src, Format::Yaml).expect("parses");
                assert!(
                    out.warnings.iter().any(|w| matches!(
                        w,
                        ParseWarning::UnconsumedMarkOption { mark, key: k }
                            if mark == mark_name && k == key
                    )),
                    "{mark_name} with `{opt}` must warn on `{key}`: {:?}",
                    out.warnings
                );
            }
            let valid = format!(
                "data:\n  t: [{{ x: 1, y: 2, label: a }}]\n\
                 plot:\n  - {{ mark: {mark_name}, data: {{ from: t }}, x: x, y: y, text: label, lineAnchor: top, strokeWidth: 2, dx: 5 }}\n"
            );
            let out = parse_spec(&valid, Format::Yaml).expect("valid parses");
            assert!(
                !out.warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::UnconsumedMarkOption { .. })),
                "{mark_name} valid styling/offset options must not warn: {:?}",
                out.warnings
            );
        }
    }
}
