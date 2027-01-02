//! The columns a grouped mark's `title`, `channels` and `filter` name, as group
//! keys.
//!
//! A mark that draws its rows returns every column of them. One that draws a
//! group of rows returns the keys it groups by, so a column its readout shows is
//! made one of them, as Mosaic makes each channel that is not an aggregate: two
//! titles at one place are two marks there. A mark with a computed
//! channel is grouped this way in `crate::computed`.

use std::borrow::Cow;
use std::collections::BTreeSet;

use brightfield_spec::ast::{Mark, MarkData, ParamNode, Spec, SpecValue, ValueOrParamRef};
use brightfield_spec::layout::{resolve_mark_filter, MarkFilter, MarkReadout, MARK_FILTER_COLUMN};
use brightfield_spec::transform::{computed_column, names_a_column};
use brightfield_spec::vocab::MarkKind;
use indexmap::IndexMap;

use crate::ir::{AggregateExpr, AggregateFunction, QueryPlan, SortDir};
use crate::lower::{
    aggregate_output_column, mark_filter_projection, opt_aggregate, quoted_name, SourceFacts,
};

/// The columns the marks of `spec` read out, each as its table and its
/// name. A caller that can ask the tables names the ones they do not hold in
/// [`SourceFacts::absent`].
#[must_use]
pub fn readout_operands(spec: &Spec, facts: &SourceFacts) -> BTreeSet<(String, String)> {
    let mut found = BTreeSet::new();
    for mark in crate::emit::collect_marks(spec) {
        let Some(MarkData::From { source, .. }) = &mark.data else {
            continue;
        };
        let table = facts.table(source, &spec.params);
        let readout = MarkReadout::of(mark, &spec.params);
        let named = written_title(mark, &readout).into_iter();
        let named = named.chain(readout.channels.iter().map(|(_, column)| column));
        found.extend(named.map(|column| (table.to_string(), column.clone())));
    }
    found
}

/// The column a `title` names outright, and not one worked out for it.
fn written_title<'a>(mark: &Mark, readout: &'a MarkReadout) -> Option<&'a String> {
    let computed = matches!(
        mark.options.get("title"),
        Some(ValueOrParamRef::Value(SpecValue::Transform(_)))
    );
    readout.title.as_ref().filter(|_| !computed)
}

/// `mark` without the columns it reads
/// out that the table does not hold: a group cannot be split by one, and the mark
/// is drawn without it.
#[must_use]
pub fn without_absent<'a>(
    mark: Cow<'a, Mark>,
    facts: &SourceFacts,
    params: &IndexMap<String, ParamNode>,
) -> Cow<'a, Mark> {
    let Some(MarkData::From { source, .. }) = &mark.data else {
        return mark;
    };
    if facts.absent.is_empty() {
        return mark;
    }
    let table = facts.table(source, params).to_string();
    let absent = |column: &String| facts.absent.contains(&(table.clone(), column.clone()));
    let readout = MarkReadout::of(&mark, params);
    let title = written_title(&mark, &readout).is_some_and(absent);
    let channels: Vec<&String> = readout
        .channels
        .iter()
        .filter(|(_, column)| absent(column))
        .map(|(name, _)| name)
        .collect();
    if !title && channels.is_empty() {
        return mark;
    }
    let mut kept = mark.clone().into_owned();
    if title {
        kept.options.shift_remove("title");
    }
    if let Some(ValueOrParamRef::Value(SpecValue::Object(map))) = kept.options.get_mut("channels") {
        map.retain(|name, _| !channels.contains(&name));
    }
    Cow::Owned(kept)
}

/// `plan` with the columns `mark` reads out, and the one it is filtered by, among
/// the keys of its grouping. Unchanged where the mark names none, or groups nothing of its own.
pub(crate) fn split_by_readout(
    plan: QueryPlan,
    mark: &Mark,
    params: &IndexMap<String, ParamNode>,
) -> QueryPlan {
    let plan = match opt_aggregate(&mark.options, "r") {
        Some(mut radius) if matches!(mark.kind, MarkKind::Hexbin | MarkKind::Geo) => {
            if let AggregateExpr::Call(call) = &mut radius {
                // A summary of a column goes by that column's name, which is taken
                // where x, y or the fill is made from the same one.
                if call.func != AggregateFunction::Count {
                    call.alias = Some(quoted_name(&computed_column("r")));
                }
            }
            work_out(plan, &radius)
        }
        _ => plan,
    };
    if mark.kind == MarkKind::Geo {
        // Places grouped to be summed up keep the column that sizes them, or
        // colours them where the size is what is summed up.
        let keys: Vec<String> = ["fill", "r"]
            .into_iter()
            .filter_map(|key| shaping_column(mark, key).map(quoted_name))
            .collect();
        return group_by(plan, &keys);
    }
    let keys = columns(mark, params);
    if keys.is_empty() || !splits(mark.kind) {
        return plan;
    }
    group_by(plan, &keys)
}

/// The marks each of whose groups is one thing drawn. A density, a grid or a
/// fit is drawn from all its groups at once, and one more key would change it.
fn splits(kind: MarkKind) -> bool {
    !kind.draws_a_summary() && !kind.bins_positionally() && kind != MarkKind::Geo
        || kind == MarkKind::Hexbin
}

fn columns(mark: &Mark, params: &IndexMap<String, ParamNode>) -> Vec<String> {
    let readout = MarkReadout::of(mark, params);
    let extra = readout.channels.into_iter().map(|(_, column)| column);
    let mut columns: Vec<String> = Vec::new();
    // A title worked out from a group of rows is no column of those rows.
    let summed = matches!(
        mark.options.get("title"),
        Some(ValueOrParamRef::Value(SpecValue::Transform(title))) if title.expr.aggregates()
    );
    let title = readout.title.filter(|_| !summed);
    for name in title.into_iter().chain(extra) {
        let column = quoted_name(&name);
        if !columns.contains(&column) {
            columns.push(column);
        }
    }
    // The filter these marks are grouped by is a column of the groups, which are
    // drawn where it holds.
    let filter = match resolve_mark_filter(mark) {
        Some(MarkFilter::Column(column)) => Some(quoted_name(&column)),
        Some(MarkFilter::Expression(_)) => mark_filter_projection(mark),
        None => None,
    };
    columns.extend(filter.filter(|key| !columns.contains(key)));
    if mark.kind == MarkKind::Hexbin {
        let shaping = ["z", "r", "rotate", "symbol"].into_iter();
        for name in shaping.filter_map(|key| shaping_column(mark, key)) {
            let column = quoted_name(name);
            if !columns.contains(&column) {
                columns.push(column);
            }
        }
    }
    columns
}

/// The column of a mark's rows that `key` names: what splits its hexagons, or
/// sizes, turns or shapes them. Hexagons at one place with two values of it are
/// two hexagons.
fn shaping_column<'a>(mark: &'a Mark, key: &str) -> Option<&'a str> {
    match mark.options.get(key)? {
        ValueOrParamRef::Value(SpecValue::String(name)) => {
            (!name.is_empty() && names_a_column(key, name)).then_some(name)
        }
        _ => None,
    }
}

/// `plan` with `more` among what its grouping nearest the top works out.
fn work_out(plan: QueryPlan, more: &AggregateExpr) -> QueryPlan {
    let inner = |input: Box<QueryPlan>| Box::new(work_out(*input, more));
    match plan {
        QueryPlan::Aggregation {
            input,
            group_by,
            mut aggregates,
        } => {
            let named = aggregate_output_column(more);
            if !aggregates
                .iter()
                .any(|held| aggregate_output_column(held) == named)
            {
                aggregates.push(more.clone());
            }
            QueryPlan::Aggregation {
                input,
                group_by,
                aggregates,
            }
        }
        QueryPlan::Order { input, keys } => QueryPlan::Order {
            input: inner(input),
            keys,
        },
        QueryPlan::Projection { input, columns } => QueryPlan::Projection {
            input: inner(input),
            columns,
        },
        QueryPlan::AttachShapes {
            input,
            shapes,
            shapes_key,
            key,
            shape_columns,
            shapes_filter,
            mut values,
        } => {
            let named = aggregate_output_column(more);
            if !values.contains(&named) {
                values.push(named);
            }
            QueryPlan::AttachShapes {
                input: inner(input),
                shapes,
                shapes_key,
                key,
                shape_columns,
                shapes_filter,
                values,
            }
        }
        other => other,
    }
}

/// Add `keys` to the grouping nearest the top of `plan`.
fn group_by(plan: QueryPlan, keys: &[String]) -> QueryPlan {
    let inner = |input: Box<QueryPlan>| Box::new(group_by(*input, keys));
    match plan {
        QueryPlan::Aggregation {
            input,
            group_by: mut by,
            aggregates,
        } => {
            by.extend(missing(keys, &by, &aggregates));
            QueryPlan::Aggregation {
                input,
                group_by: by,
                aggregates,
            }
        }
        QueryPlan::AggregateScalar { input, aggregates } => QueryPlan::Aggregation {
            input,
            group_by: missing(keys, &[], &aggregates),
            aggregates,
        },
        QueryPlan::AttachShapes {
            input,
            shapes,
            shapes_key,
            key,
            shape_columns,
            shapes_filter,
            mut values,
        } => {
            values.extend(missing_beside_shapes(keys, &values, &shape_columns));
            QueryPlan::AttachShapes {
                input: inner(input),
                shapes,
                shapes_key,
                key,
                shape_columns,
                shapes_filter,
                values,
            }
        }
        // A `GROUP BY` returns its groups in no order, and a mark draws in row
        // order, so the rows one place now holds are put in theirs.
        QueryPlan::Order {
            input,
            keys: mut by,
        } => {
            let more: Vec<String> = match &*input {
                QueryPlan::Aggregation {
                    group_by,
                    aggregates,
                    ..
                } => missing(keys, group_by, aggregates),
                QueryPlan::AttachShapes {
                    values,
                    shape_columns,
                    ..
                } => missing_beside_shapes(keys, values, shape_columns),
                _ => Vec::new(),
            };
            // A filter worked out from the rows is put in order by its own name.
            let worked_out = format!(" AS {MARK_FILTER_COLUMN}");
            by.extend(more.into_iter().map(|key| {
                let named = key.ends_with(&worked_out);
                let key = if named {
                    MARK_FILTER_COLUMN.to_string()
                } else {
                    key
                };
                (key, SortDir::Asc)
            }));
            QueryPlan::Order {
                input: inner(input),
                keys: by,
            }
        }
        QueryPlan::RankBands {
            input,
            band,
            value,
            dir,
            limit,
        } => QueryPlan::RankBands {
            input: inner(input),
            band,
            value,
            dir,
            limit,
        },
        QueryPlan::Projection { input, columns } => QueryPlan::Projection {
            input: inner(input),
            columns,
        },
        QueryPlan::Filter { input, predicate } => QueryPlan::Filter {
            input: inner(input),
            predicate,
        },
        QueryPlan::Limit {
            input,
            limit,
            offset,
        } => QueryPlan::Limit {
            input: inner(input),
            limit,
            offset,
        },
        other => other,
    }
}

/// The keys the grouping does not return already, as a key or as the name of a
/// summary.
fn missing(keys: &[String], by: &[String], aggregates: &[AggregateExpr]) -> Vec<String> {
    let named =
        |written: &str, key: &str| written == key || written.ends_with(&format!(" AS {key}"));
    let summarised = |key: &str| {
        aggregates.iter().any(|aggregate| match aggregate {
            AggregateExpr::Call(call) => call.alias.as_deref() == Some(key),
            AggregateExpr::Raw(sql) => named(sql, key),
        })
    };
    keys.iter()
        .filter(|key| !by.iter().any(|written| named(written, key)) && !summarised(key))
        .cloned()
        .collect()
}

/// The keys that neither `values` nor the columns of the table of shapes hold.
/// What a shape is named by comes from that table.
fn missing_beside_shapes(
    keys: &[String],
    values: &[String],
    shape_columns: &[String],
) -> Vec<String> {
    let mut more = missing(keys, values, &[]);
    more.retain(|key| !shape_columns.iter().any(|held| quoted_name(held) == *key));
    more
}

#[cfg(test)]
mod tests {
    use brightfield_spec::{parse_spec, Format};

    fn sql(mark: &str, options: &str) -> String {
        let text = format!("params: {{ named: who, extra: {{ Name: who }} }}\nplot:\n  - mark: {mark}\n    data: {{ from: t }}\n    {options}\n");
        let spec = parse_spec(&text, Format::Yaml).expect("parses").spec;
        let (plan, _) = crate::emit::lower_mark_plan(&spec, 0).expect("lowers");
        crate::render::render_query(&plan, &mut Vec::new())
    }

    #[test]
    fn a_grouped_mark_returns_the_columns_it_reads_out() {
        for (mark, options) in [
            ("barX", "x: { sum: gold }\n    y: nation"),
            ("cell", "x: day\n    y: hour\n    fill: { count: }"),
            ("errorbarX", "x: gold\n    y: nation"),
            ("errorbarX", "x: gold"),
            ("hexbin", "x: a\n    y: b\n    fill: { count: }"),
            ("dot", "x: day\n    y: { avg: wind }"),
        ] {
            let plain = sql(mark, options);
            assert!(!plain.contains("\"who\""), "{mark}: {plain}");
            for readout in ["title: who", "channels: { Name: who }"] {
                let named = sql(mark, &format!("{options}\n    {readout}"));
                let (returned, _) = named.split_once("GROUP BY").expect("a grouping");
                assert!(returned.contains("\"who\""), "{mark} {readout}: {named}");
            }
        }
    }

    /// The format takes `channels` as a map written on the mark and not through a
    /// parameter, so one held there splits no groups.
    #[test]
    fn channels_held_by_a_param_split_nothing() {
        for (mark, options) in [
            ("barX", "x: { sum: gold }\n    y: nation"),
            ("dot", "x: day\n    y: { avg: wind }"),
        ] {
            let held = sql(mark, &format!("{options}\n    channels: $extra"));
            assert!(!held.contains("\"who\""), "{mark}: {held}");
        }
    }

    /// A map joined to its shapes by a key returns the size of each place beside
    /// its colour, in an order that does not change from one run to the next.
    #[test]
    fn a_keyed_map_returns_its_size_beside_its_colour() {
        use crate::lower::{GeometryKey, SourceFacts};
        let key = GeometryKey {
            key: "iso".to_string(),
            shapes: "countries".to_string(),
            shapes_key: "iso".to_string(),
        };
        let facts = SourceFacts {
            geometry_keys: [("t".to_string(), key)].into_iter().collect(),
            ..Default::default()
        };
        let sql = |options: &str| {
            let text = format!("plot:\n  - mark: geo\n    data: {{ from: t }}\n    {options}\n");
            let spec = parse_spec(&text, Format::Yaml).expect("parses").spec;
            let plan = crate::emit::lower_mark_plan_keyed(&spec, 0, &facts);
            crate::render::render_query(&plan.expect("lowers").0, &mut Vec::new())
        };
        let alone = sql("fill: { sum: v }");
        assert!(!alone.contains("pop"), "{alone}");
        let column = sql("fill: { sum: v }\n    r: pop");
        let (_, order) = column.rsplit_once("ORDER BY").expect("an order");
        assert!(order.contains("pop"), "{column}");
        assert!(column.contains("a.\"pop\""), "{column}");
        let summed = sql("fill: { sum: v }\n    r: { avg: v }");
        assert!(summed.contains("__bf_ch_r"), "{summed}");
        assert_ne!(sql("fill: iso\n    r: { count: }"), alone);
    }

    /// A computed channel, or a title named through a parameter, groups as a
    /// plain one does.
    #[test]
    fn a_computed_title_and_a_named_one_split_too() {
        for (mark, options, key) in [
            (
                "errorbarX",
                "x: a\n    y: c\n    title: { sql: upper(who) }",
                "\"__bf_ch_title\"",
            ),
            (
                "hexbin",
                "x: { sql: a * 2 }\n    y: b\n    fill: { count: }\n    title: who",
                "\"who\"",
            ),
            (
                "barX",
                "x: { sum: gold }\n    y: nation\n    title: $named",
                "\"who\"",
            ),
        ] {
            let text = sql(mark, options);
            // The grouping returns it, apart from where the rows compute it.
            let (before, _) = text.split_once("GROUP BY").expect("a grouping");
            let returned = before.replace(&format!("AS {key}"), "");
            assert!(returned.contains(key), "{mark}: {text}");
        }
    }

    /// A title that is itself a summary is not in the rows the grouping reads.
    #[test]
    fn a_title_worked_out_from_a_group_is_not_a_key() {
        for (mark, options) in [
            ("hexbin", "x: a\n    y: b\n    fill: { count: }"),
            ("errorbarX", "x: a\n    y: c"),
        ] {
            let text = sql(mark, &format!("{options}\n    title: {{ max: who }}"));
            assert!(!text.contains("__bf_ch_title"), "{mark}: {text}");
        }
    }

    /// A column the grouping returns already is not asked for twice, which would
    /// be two columns of one name.
    #[test]
    fn a_column_the_grouping_returns_is_left_as_it_is() {
        for title in ["nation", "gold"] {
            let options = "x: { sum: gold }\n    y: nation";
            assert_eq!(
                sql("barX", &format!("{options}\n    title: {title}")),
                sql("barX", options)
            );
        }
    }

    /// An error bar and a hexagon are filtered as Mosaic filters them: the rows are
    /// grouped by the filter too, and the groups it holds for are drawn.
    #[test]
    fn a_grouped_marks_filter_is_one_of_its_keys() {
        for (mark, options) in [
            ("errorbarX", "x: gold\n    y: nation"),
            ("hexbin", "x: a\n    y: b\n    fill: { count: }"),
        ] {
            let plain = sql(mark, options);
            let named = sql(mark, &format!("{options}\n    filter: who"));
            let computed = sql(mark, &format!("{options}\n    filter: {{ sql: a > 2 }}"));
            assert!(named.contains("\"who\"") && !plain.contains("\"who\""));
            assert!(computed.contains("(a > 2) AS __bf_filter"), "{computed}");
            assert!(!computed.contains("AS __bf_filter ASC"), "{computed}");
            let keys = |text: &str| {
                text.rsplit("GROUP BY")
                    .next()
                    .map(|by| by.matches(',').count())
            };
            assert!(keys(&named) > keys(&plain), "{named}");
            assert!(keys(&computed) > keys(&plain), "{computed}");
        }
    }

    #[test]
    fn a_density_is_not_split_by_what_it_reads_out() {
        assert_eq!(
            sql("densityY", "x: a\n    title: who"),
            sql("densityY", "x: a")
        );
    }
}
