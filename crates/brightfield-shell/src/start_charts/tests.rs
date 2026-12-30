use super::*;
use brightfield_engine::SemanticType;
use brightfield_spec::vocab::MarkKind;

fn column(name: &str, type_name: &str, distinct: u64) -> ColumnProfile {
    ColumnProfile {
        name: name.to_string(),
        type_name: type_name.to_string(),
        non_null: 100,
        nulls: 0,
        distinct,
        min: None,
        max: None,
        semantic: SemanticType::NotAsked,
        moments: None,
        temporal: None,
        top: None,
        example: None,
        distinct_approximate: false,
        top_values: Vec::new(),
        struct_path: Vec::new(),
        struct_fields: Vec::new(),
    }
}

/// The list over `columns`, the four-square's cells and all.
fn list(columns: &[ColumnProfile], step_refusal: Option<&str>) -> Vec<Cell> {
    let path = std::path::Path::new("sales.csv");
    let first = crate::four_square::suggestions(columns, "sales", path, None);
    let tables = BTreeSet::from(["sales".to_string()]);
    let more = more_charts(
        &Table {
            columns,
            name: "sales",
            protocol: None,
            taken: &tables,
            tables: &tables,
            step_refusal,
        },
        &first,
    );
    first.into_iter().chain(more).collect()
}

fn orders() -> Vec<ColumnProfile> {
    vec![
        column("amount", "DOUBLE", 90),
        column("quantity", "BIGINT", 12),
        column("sold", "DATE", 30),
        column("region", "VARCHAR", 4),
        column("product", "VARCHAR", 40),
    ]
}

fn wide() -> Vec<ColumnProfile> {
    vec![
        column("day", "DATE", 100),
        column("north", "BIGINT", 60),
        column("south", "BIGINT", 60),
        column("east", "BIGINT", 60),
    ]
}

/// The entry `query` finds first, as the words box ranks them.
fn first_for<'a>(cells: &'a [Cell], query: &str) -> &'a Cell {
    let words = wanted(query);
    let mut best = (0, &cells[0]);
    for cell in cells.iter().filter(|c| !matches!(c, Cell::Mark { .. })) {
        let hits = found(&words, &words_of(cell));
        if hits > best.0 {
            best = (hits, cell);
        }
    }
    best.1
}

#[test]
fn plain_words_find_the_chart_that_answers_them() {
    let cells = list(&orders(), None);
    for (query, kind, columns) in [
        (
            "how many in each region",
            crate::ranked_bars::KIND_ID,
            vec!["region"],
        ),
        (
            "average amount by region",
            AVERAGE_BARS,
            vec!["region", "amount"],
        ),
        (
            "total quantity per product",
            TOTAL_BARS,
            vec!["product", "quantity"],
        ),
        (
            "quantity trend",
            chart_kinds::LINE_OVER_TIME,
            vec!["sold", "quantity"],
        ),
        (
            "histogram of quantity",
            chart_kinds::BINNED_HISTOGRAM,
            vec!["quantity"],
        ),
    ] {
        let Cell::Chart {
            kind: found_kind,
            columns: found_columns,
            ..
        } = first_for(&cells, query)
        else {
            panic!("{query:?} found {:?}", first_for(&cells, query));
        };
        assert_eq!(
            (*found_kind, found_columns),
            (kind, &columns.iter().map(|c| c.to_string()).collect()),
            "{query:?}"
        );
    }
}

#[test]
fn a_word_is_found_by_its_beginning_and_by_the_shorter_word_it_begins_with() {
    let words = |query: &str| wanted(query);
    assert_eq!(found(&words("regions"), "region"), 1);
    assert_eq!(found(&words("scatter"), "scatterplot"), 1);
    assert_eq!(found(&words("on"), "region"), 0, "on says nothing");
    assert_eq!(found(&words("ion"), "region"), 0, "not a word's middle");
    assert!(wanted("show me the chart").is_empty());
}

/// Every chart after the four-square parses, holds one plot and reads the
/// table by name, and none is listed twice.
#[test]
fn every_chart_reads_the_table_and_is_listed_once() {
    let cells = list(&orders(), None);
    let mut seen = Vec::new();
    for cell in &cells {
        let Cell::Chart {
            kind,
            columns,
            spec,
            title,
        } = cell
        else {
            continue;
        };
        assert!(!spec.contains("opened"), "{title}: {spec}");
        let read = parsed(spec).unwrap_or_else(|| panic!("{title} does not parse: {spec}"));
        assert!(plot_path(&read).is_some(), "{title} holds one plot: {spec}");
        assert!(!seen.contains(&(kind, columns)), "{title} is listed twice");
        seen.push((kind, columns));
    }
    assert!(seen.len() > 15, "{} charts", seen.len());
}

#[test]
fn a_table_with_a_column_for_each_place_offers_a_line_for_each() {
    let cells = list(&wide(), None);
    let Some(Cell::Step {
        title,
        step,
        greyed,
        ..
    }) = cells.iter().find(|c| matches!(c, Cell::Step { .. }))
    else {
        panic!("no chart that adds a step: {cells:?}");
    };
    assert_eq!(title, "One line for each column: north, south and east");
    assert_eq!(step.long_name, "unpivot-table");
    assert_eq!(step.on, "sales");
    assert_eq!(*greyed, None);
    assert!(matches!(
        first_for(&cells, "compare north and south"),
        Cell::Step { .. }
    ));

    // Where no step can be added it says so.
    let refused = list(&wide(), Some("This Protocol is open read-only."));
    let step = refused.iter().find(|c| matches!(c, Cell::Step { .. }));
    assert_eq!(
        step.and_then(Cell::refused),
        Some("This Protocol is open read-only.")
    );
}

/// Several rows to a date would have each line double back on itself.
#[test]
fn a_table_with_many_rows_to_a_date_offers_no_line_for_each_column() {
    let cells = list(&orders(), None);
    assert!(!cells
        .iter()
        .any(|c| matches!(c, Cell::Step { outcome, .. } if outcome == "unpivot-columns")));
}

#[test]
fn a_category_of_many_values_offers_the_top_five_and_other() {
    let cells = list(&orders(), None);
    let steps: Vec<&str> = cells
        .iter()
        .filter(|c| matches!(c, Cell::Step { .. }))
        .map(Cell::says)
        .collect();
    assert_eq!(
        steps,
        ["How many rows for the top five product, and the rest as Other"]
    );
}

/// The list ends with every mark once, those that can be drawn first, and the
/// rest each with a reason.
#[test]
fn the_list_ends_with_every_mark_and_its_reason() {
    for columns in [orders(), wide(), vec![column("name", "VARCHAR", 90)]] {
        let cells = list(&columns, None);
        let start = cells
            .iter()
            .position(|c| matches!(c, Cell::Mark { .. }))
            .expect("the marks are listed");
        let marks = &cells[start..];
        let mut listed: Vec<&str> = Vec::new();
        let mut greyed = false;
        for cell in marks {
            let Cell::Mark { mark, on, .. } = cell else {
                panic!("{cell:?} is listed among the marks");
            };
            listed.push(mark.wire_name());
            match on {
                Ok(_) => assert!(!greyed, "{mark:?} can be drawn and is listed late"),
                Err(why) => {
                    greyed = true;
                    assert!(!why.is_empty(), "{mark:?} gives no reason");
                }
            }
        }
        listed.sort_unstable();
        let mut every: Vec<&str> = MarkKind::all().iter().map(|m| m.wire_name()).collect();
        every.sort_unstable();
        assert_eq!(listed, every);
    }
}

/// A table of many columns lists a bounded number of charts of its pairs.
#[test]
fn pairs_of_columns_are_bounded() {
    let mut columns: Vec<ColumnProfile> = (0..30)
        .map(|i| column(&format!("measure_{i}"), "DOUBLE", 90))
        .collect();
    columns.extend((0..12).map(|i| column(&format!("group_{i}"), "VARCHAR", 4)));
    let cells = list(&columns, None);
    let of = |id: ChartKindId| {
        cells
            .iter()
            .filter(|c| matches!(c, Cell::Chart { kind, .. } if *kind == id))
            .count()
    };
    assert_eq!(of(chart_kinds::SCATTER), PAIRS);
    assert_eq!(of(AVERAGE_BARS), PAIRS);
    assert_eq!(
        of(chart_kinds::BINNED_HISTOGRAM),
        30,
        "one for each measure"
    );
}
