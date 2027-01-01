//! The columns a grouped mark's `title` and `channels` name, as group keys.
//!
//! A mark that draws its rows returns every column of them. One that draws a
//! group of rows returns the keys it groups by, so a column its readout shows is
//! made one of them, as Mosaic makes each channel that is not an aggregate: two
//! titles at one place are two marks there. The marks whose channels are all
//! read as expressions are grouped this way in [`crate::computed`].

use brightfield_spec::ast::{Mark, SpecValue, ValueOrParamRef};
use brightfield_spec::vocab::MarkKind;

use crate::ir::{AggregateExpr, QueryPlan, SortDir};
use crate::lower::quoted_name;

/// `plan` with the columns `mark` reads out among the keys of its grouping.
/// Unchanged where the mark names none, or groups nothing of its own.
pub(crate) fn split_by_readout(plan: QueryPlan, mark: &Mark) -> QueryPlan {
    let keys = columns(mark);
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

fn columns(mark: &Mark) -> Vec<String> {
    let mut named: Vec<&String> = Vec::new();
    if let Some(ValueOrParamRef::Value(SpecValue::String(title))) = mark.options.get("title") {
        named.push(title);
    }
    if let Some(ValueOrParamRef::Value(SpecValue::Object(extra))) = mark.options.get("channels") {
        named.extend(extra.values().filter_map(|value| match value {
            SpecValue::String(column) => Some(column),
            _ => None,
        }));
    }
    let mut columns: Vec<String> = Vec::new();
    for name in named.into_iter().filter(|name| !name.is_empty()) {
        let column = quoted_name(name);
        if !columns.contains(&column) {
            columns.push(column);
        }
    }
    columns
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
                _ => Vec::new(),
            };
            by.extend(more.into_iter().map(|key| (key, SortDir::Asc)));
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

#[cfg(test)]
mod tests {
    use brightfield_spec::{parse_spec, Format};

    fn sql(mark: &str, options: &str) -> String {
        let text = format!("plot:\n  - mark: {mark}\n    data: {{ from: t }}\n    {options}\n");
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

    #[test]
    fn a_density_is_not_split_by_what_it_reads_out() {
        assert_eq!(
            sql("densityY", "x: a\n    title: who"),
            sql("densityY", "x: a")
        );
    }
}
