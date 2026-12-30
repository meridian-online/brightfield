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
    let mut hits: Vec<_> = cells
        .iter()
        .filter(|c| !matches!(c, Cell::Mark { .. }))
        .filter_map(|c| Some((c, Sought::of(c).answers(&words, 1)?)))
        .collect();
    hits.sort_by_key(|(_, answer)| std::cmp::Reverse(*answer));
    hits.first().expect("something is found").0
}

/// A column named in the query beats a word that means the same as a kind, and
/// a chart with no column nobody asked for beats one that has.
#[test]
fn a_columns_name_counts_for_more_than_a_word_for_the_kind() {
    let cells = list(
        &[
            column("quantity", "BIGINT", 12),
            column("amount", "DOUBLE", 90),
            column("region", "VARCHAR", 4),
        ],
        None,
    );
    let Cell::Chart { kind, columns, .. } = first_for(&cells, "total amount by region") else {
        panic!("no chart");
    };
    assert_eq!(*kind, TOTAL_BARS);
    assert_eq!(*columns, ["region", "amount"]);

    let cells = list(
        &[
            column("region", "VARCHAR", 4),
            column("product", "VARCHAR", 6),
        ],
        None,
    );
    let Cell::Chart { kind, columns, .. } = first_for(&cells, "how many in each region") else {
        panic!("no chart");
    };
    assert_eq!(*kind, crate::ranked_bars::KIND_ID);
    assert_eq!(*columns, ["region"]);

    // A step nobody asked for does not lead a plain count.
    let cells = list(&orders(), None);
    assert!(
        !matches!(first_for(&cells, "how many rows"), Cell::Step { .. }),
        "{:?}",
        first_for(&cells, "how many rows")
    );
    assert!(matches!(
        first_for(&cells, "top five product"),
        Cell::Step { columns, .. } if *columns == ["product"]
    ));
}

/// Each mark listed as one that can be drawn loads and draws over real rows,
/// from the chart it is said to start from.
#[test]
fn each_mark_offered_draws() {
    let dir = tempfile::tempdir().expect("a folder");
    for (stem, header, row) in [
        ("orders", "sold,region,amount,quantity", 0),
        ("one", "amount", 1),
        ("words", "region", 2),
        ("moments", "at,amount", 3),
    ] {
        let mut text = format!("{header}\n");
        for i in 0..40 {
            let region = ["north", "south", "east", "west"][i % 4];
            text.push_str(&match row {
                0 => format!(
                    "2026-01-{:02},{region},{},{}\n",
                    i % 28 + 1,
                    i * 7 % 50,
                    i % 9
                ),
                1 => format!("{}.5\n", i * 7 % 50),
                3 => format!("2026-01-01 10:{i:02}:00,{}.5\n", i * 7 % 50),
                _ => format!("{region}\n"),
            });
        }
        let file = dir.path().join(format!("{stem}.csv"));
        std::fs::write(&file, text).expect("rows");
        let columns = match row {
            0 => vec![
                column("sold", "DATE", 28),
                column("region", "VARCHAR", 4),
                column("amount", "BIGINT", 40),
                column("quantity", "BIGINT", 9),
            ],
            1 => vec![column("amount", "DOUBLE", 40)],
            3 => vec![
                column("at", "TIMESTAMP", 40),
                column("amount", "DOUBLE", 40),
            ],
            _ => vec![column("region", "VARCHAR", 4)],
        };
        let mut drawn = Vec::new();
        for cell in list(&columns, None) {
            let Cell::Mark {
                mark,
                on: Ok((spec, _)),
                ..
            } = cell
            else {
                continue;
            };
            let bound = crate::draft::with_node_rows(&spec, "sales", &file).expect("rows bound");
            let mut read = parsed(&bound).expect("it parses");
            let path = plot_path(&read).expect("one plot");
            crate::shelf_edit::put_mark(&mut read, &path, mark, &columns)
                .unwrap_or_else(|e| panic!("{stem} {mark:?}: {e}"));
            crate::pipeline::LiveDashboard::load(read, None)
                .and_then(|mut live| live.present())
                .unwrap_or_else(|e| panic!("{stem} {mark:?}: {e}\n{spec}"));
            drawn.push(mark);
        }
        if row == 1 {
            assert!(drawn.contains(&MarkKind::DensityX), "{drawn:?}");
            assert!(drawn.contains(&MarkKind::DensityY), "{drawn:?}");
        }
        if row == 3 {
            assert!(drawn.contains(&MarkKind::LineY), "{drawn:?}");
            assert!(drawn.contains(&MarkKind::Dot), "{drawn:?}");
        }
        assert!(!drawn.is_empty(), "{stem} offers no mark");
    }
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
    assert_eq!(found(&words("maps"), "map"), 1);
    assert_eq!(found(&words("days"), "day"), 1);
    assert_eq!(found(&words("boxes"), "box"), 1);
    assert_eq!(found(&words("categories"), "category"), 1);
    assert_eq!(found(&words("ideas"), "id"), 0, "id begins too much");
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

/// A category too wide for a chart of its own is the one folding helps most.
/// One whose values hardly repeat has no five to show.
#[test]
fn a_very_wide_category_offers_the_top_five_and_a_unique_one_does_not() {
    let mut product = column("product", "VARCHAR", 200);
    product.non_null = 5000;
    let mut order = column("order_id", "VARCHAR", 4990);
    order.non_null = 5000;
    let mut tags = column("tags", "VARCHAR[]", 200);
    tags.non_null = 5000;
    let mut size = column("size", "ENUM('a', 'b')", 20);
    size.non_null = 5000;
    let cells = list(&[product, order, tags, size], None);
    let folded: Vec<_> = cells
        .iter()
        .filter_map(|c| match c {
            Cell::Step { columns, .. } => Some(columns.as_slice()),
            _ => None,
        })
        .collect();
    assert_eq!(folded, [["product"], ["size"]]);
    for cell in &cells {
        if let Cell::Step { spec, .. } = cell {
            assert!(spec.contains("limit"), "every value is drawn: {spec}");
        }
    }
    assert!(matches!(
        first_for(&cells, "top five product"),
        Cell::Step { outcome, .. } if outcome == "top-five-other"
    ));
}

/// The words a plain count is asked for by find it, and not the step that
/// folds it, where the four-square holds the count under its own title.
#[test]
fn a_plain_count_leads_over_one_category() {
    let mut product = column("product", "VARCHAR", 9);
    product.non_null = 90;
    let cells = list(&[product], None);
    assert!(cells.iter().any(|c| matches!(c, Cell::Step { .. })));
    for query in ["how many rows for each product", "count product"] {
        let first = first_for(&cells, query);
        assert!(
            matches!(first, Cell::Chart { kind, .. } if *kind == crate::ranked_bars::KIND_ID),
            "{query:?} found {first:?}"
        );
    }
    assert!(matches!(
        first_for(&cells, "top five product"),
        Cell::Step { .. }
    ));
}

/// A column of lists stands on no axis, however few lists it holds.
#[test]
fn a_column_of_lists_is_in_no_chart() {
    let cells = list(
        &[
            column("tags", "VARCHAR[]", 4),
            column("sizes", "INTEGER[3]", 4),
            column("amount", "DOUBLE", 90),
            column("region", "VARCHAR", 4),
        ],
        None,
    );
    for cell in &cells {
        let named = columns_of(cell);
        assert!(
            !named.iter().any(|n| n == "tags" || n == "sizes"),
            "{cell:?}"
        );
    }
}

/// A list of decimals is no number, so no step makes a line of it.
#[test]
fn a_list_of_decimals_is_no_number() {
    for ty in ["DECIMAL(10,2)[]", "NUMERIC(10,2)[3]", " DECIMAL(10,2)[] "] {
        assert!(!chart_kinds::is_binnable_type(ty), "{ty}");
        let cells = list(
            &[
                column("day", "DATE", 100),
                column("prices", ty, 60),
                column("tea", "DOUBLE", 60),
            ],
            None,
        );
        assert!(
            !cells.iter().any(|c| matches!(c, Cell::Step { .. })),
            "{ty}: {cells:?}"
        );
    }
    assert!(chart_kinds::is_binnable_type("DECIMAL(10,2)"));
}

/// A time of day has no place on a line's axis, and a date after it has.
#[test]
fn one_line_for_each_column_stands_on_a_date_and_not_a_time_of_day() {
    let time = column("at", "TIME", 100);
    let values = [column("tea", "BIGINT", 60), column("coffee", "BIGINT", 60)];
    let steps = |columns: &[ColumnProfile]| -> Vec<String> {
        list(columns, None)
            .into_iter()
            .filter_map(|c| match c {
                Cell::Step { spec, .. } => Some(spec),
                _ => None,
            })
            .collect()
    };
    let mut columns = vec![time];
    columns.extend(values);
    assert!(steps(&columns).is_empty());
    columns.push(column("day", "TIMESTAMP", 100));
    let with_day = steps(&columns);
    assert_eq!(with_day.len(), 1);
    assert!(with_day[0].contains("day"), "{}", with_day[0]);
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

/// Shapes need no column on x or y, and take none where the table has some.
#[test]
fn a_table_of_shapes_offers_the_map_of_them() {
    let shapes = vec![
        column("id", "VARCHAR", 100),
        column("geom", "GEOMETRY", 100),
    ];
    let mut measured = shapes.clone();
    measured.push(column("region", "VARCHAR", 4));
    measured.push(column("population", "BIGINT", 90));
    measured.push(column("area", "DOUBLE", 90));
    for columns in [shapes, measured] {
        let cells = list(&columns, None);
        let geo = cells
            .iter()
            .find_map(|c| match c {
                Cell::Mark {
                    mark: MarkKind::Geo,
                    on,
                    ..
                } => Some(on),
                _ => None,
            })
            .expect("geo is listed");
        let (spec, names) = geo.as_ref().expect("geo is offered");
        assert!(spec.contains("mark: geo"), "{spec}");
        assert!(!spec.contains("x:") && !spec.contains("y:"), "{spec}");
        assert_eq!(*names, ["geom"]);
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
