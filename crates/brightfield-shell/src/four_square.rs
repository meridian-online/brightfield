//! The suggestion four-square: what a new chart opens on.
//!
//! Three charts and one dashboard, each drawn from the node's own columns, so
//! nothing needs typing before a suggestion shows. This module is the
//! choosing half, pure functions over a column list; the window draws the
//! cells.
//!
//! Every spec a cell holds reads the node by its table name. The chart kinds
//! and the dashboard write the fixed source name [`SOURCE`], which is the name
//! of a file opened on its own, so [`crate::chart_kinds::rebind_source`] points
//! each spec at the table instead.

use std::path::Path;

use brightfield_engine::ColumnProfile;
use brightfield_workbench::registry::{ChartKind, ChartKindId, Field, FieldType};

use crate::chart_kinds::{self, rebind_source};
use crate::dashboard::{coordinate_pair, Dashboard};

/// One cell of the four-square.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cell {
    /// A chart of one kind over the node's columns.
    Chart {
        kind: ChartKindId,
        /// The kind's description.
        title: String,
        spec: String,
    },
    /// The dashboard generated over the node.
    Dashboard { spec: String },
    /// A chart cell no kind could fill: one line saying what the next kind
    /// would have drawn and what it lacked.
    Reason { line: String },
}

/// How many chart cells there are, before the dashboard.
const CHART_CELLS: usize = 3;

/// The fields a kind binds over these columns, or why it does not apply.
///
/// The point map applies only where a longitude and latitude pair is found,
/// and binds to it, so two plain measures never make a map.
fn fields_for(
    kind: &ChartKind<String>,
    columns: &[ColumnProfile],
    fields: &[Field],
) -> Result<Vec<Field>, String> {
    if kind.id != chart_kinds::POINT_MAP {
        return kind.bind(fields).map(|_| fields.to_vec());
    }
    match coordinate_pair(columns) {
        Some((lon, lat, _)) => Ok(vec![
            Field::new(&columns[lon].name, FieldType::Quantitative),
            Field::new(&columns[lat].name, FieldType::Quantitative),
        ]),
        None => Err(match kind.bind(fields) {
            Err(why) => why,
            Ok(_) => format!(
                "{}: no longitude and latitude pair among the columns",
                kind.id
            ),
        }),
    }
}

/// The four cells for a node: the first three chart kinds that fit its
/// columns, in registry order, then the generated dashboard.
///
/// A chart cell left over when fewer than three kinds fit takes the next kind
/// that does not, and says in one line what it would have drawn and why it
/// cannot: never blank.
#[must_use]
pub fn suggestions(columns: &[ColumnProfile], table: &str, path: &Path) -> [Cell; 4] {
    let fields = chart_kinds::fields_of(columns);
    let mut cells: Vec<Cell> = Vec::new();
    let mut misses: Vec<String> = Vec::new();

    for kind in chart_kinds::registry().kinds() {
        match fields_for(kind, columns, &fields) {
            Ok(bound) if cells.len() < CHART_CELLS => {
                let built = kind
                    .bind(&bound)
                    .and_then(|binding| kind.spec(&binding, &kind.options()))
                    .and_then(|spec| rebind_source(&spec, table));
                match built {
                    Ok(spec) => cells.push(Cell::Chart {
                        kind: kind.id,
                        title: kind.description.to_string(),
                        spec,
                    }),
                    Err(why) => misses.push(format!("{}: {why}", kind.description)),
                }
            }
            Ok(_) => {}
            Err(why) => misses.push(format!("{}: {why}", kind.description)),
        }
    }

    let mut misses = misses.into_iter();
    while cells.len() < CHART_CELLS {
        let line = misses
            .next()
            .unwrap_or_else(|| "No other chart kind to suggest".to_string());
        cells.push(Cell::Reason { line });
    }

    let dashboard = Dashboard::of(path, columns).to_spec();
    cells.push(match rebind_source(&dashboard, table) {
        Ok(spec) => Cell::Dashboard { spec },
        Err(why) => Cell::Reason {
            line: format!("A dashboard over every column: {why}"),
        },
    });

    cells
        .try_into()
        .expect("three chart cells and a dashboard make four")
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_engine::SemanticType;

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
        }
    }

    fn ranged(name: &str, min: &str, max: &str) -> ColumnProfile {
        ColumnProfile {
            min: Some(min.to_string()),
            max: Some(max.to_string()),
            ..column(name, "DOUBLE", 50)
        }
    }

    fn mixed() -> Vec<ColumnProfile> {
        vec![
            column("price", "DOUBLE", 90),
            column("quantity", "DOUBLE", 40),
            column("sold", "DATE", 30),
            column("region", "VARCHAR", 4),
        ]
    }

    fn path() -> &'static Path {
        Path::new("sales.parquet")
    }

    fn kinds_of(cells: &[Cell; 4]) -> Vec<ChartKindId> {
        cells
            .iter()
            .filter_map(|c| match c {
                Cell::Chart { kind, .. } => Some(*kind),
                _ => None,
            })
            .collect()
    }

    fn spec_of(cell: &Cell) -> Option<&str> {
        match cell {
            Cell::Chart { spec, .. } | Cell::Dashboard { spec } => Some(spec),
            Cell::Reason { .. } => None,
        }
    }

    #[test]
    fn the_first_three_applicable_kinds_fill_the_chart_cells_in_registry_order() {
        let cells = suggestions(&mixed(), "Sales", path());
        assert_eq!(
            kinds_of(&cells),
            vec![
                chart_kinds::BINNED_HISTOGRAM,
                chart_kinds::SCATTER,
                chart_kinds::COUNTS_OVER_TIME
            ]
        );
        if let Cell::Chart { title, .. } = &cells[0] {
            assert_eq!(
                title,
                chart_kinds::find(chart_kinds::BINNED_HISTOGRAM)
                    .unwrap()
                    .description
            );
        }
    }

    #[test]
    fn one_category_fills_one_cell_and_says_why_for_the_other_two() {
        let columns = vec![column("region", "VARCHAR", 4)];
        let cells = suggestions(&columns, "Sales", path());
        let reg = chart_kinds::registry();
        let fields = chart_kinds::fields_of(&columns);
        assert_eq!(kinds_of(&cells), vec![crate::ranked_bars::KIND_ID]);
        // The inapplicable kinds in registry order, each with its bind error.
        let expected: Vec<String> = reg
            .kinds()
            .iter()
            .filter(|k| !k.accepts(&fields))
            .take(2)
            .map(|k| format!("{}: {}", k.description, k.bind(&fields).unwrap_err()))
            .collect();
        let lines: Vec<&str> = cells
            .iter()
            .filter_map(|c| match c {
                Cell::Reason { line } => Some(line.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(lines, expected);
    }

    #[test]
    fn the_fourth_cell_is_the_generated_dashboard_over_the_node_by_name() {
        let cells = suggestions(&mixed(), "Sales", path());
        let Cell::Dashboard { spec } = &cells[3] else {
            panic!("cell 3 is the dashboard");
        };
        assert!(spec.contains("from: Sales"), "{spec}");
        assert!(!spec.contains("from: opened"), "{spec}");
    }

    #[test]
    fn no_suggested_spec_reads_opened() {
        let mut stamped = mixed();
        stamped.push(column("seen", "TIMESTAMP", 90));
        for columns in [mixed(), stamped] {
            let cells = suggestions(&columns, "Sales", path());
            for cell in &cells {
                let Some(spec) = spec_of(cell) else { continue };
                let doc: serde_yaml::Value = serde_yaml::from_str(spec).expect("parses");
                let text = serde_yaml::to_string(&doc).unwrap();
                assert!(!text.contains("from: opened"), "{text}");
            }
        }
    }

    #[test]
    fn a_column_named_with_a_quote_and_a_space_binds_and_parses() {
        let columns = vec![
            column("price ($)", "DOUBLE", 90),
            column("it's here", "DOUBLE", 40),
            column("sold", "DATE", 30),
        ];
        let cells = suggestions(&columns, "Sales", path());
        assert!(!kinds_of(&cells).is_empty());
        for cell in &cells {
            if let Some(spec) = spec_of(cell) {
                serde_yaml::from_str::<serde_yaml::Value>(spec).expect("parses");
            }
        }
    }

    #[test]
    fn a_table_with_a_coordinate_pair_offers_the_point_map_bound_to_it() {
        let columns = vec![
            ranged("easting", "-120.5", "150.2"),
            ranged("northing", "-40.0", "60.0"),
            column("region", "VARCHAR", 4),
        ];
        let cells = suggestions(&columns, "Sites", path());
        let map = cells.iter().find_map(|c| match c {
            Cell::Chart { kind, spec, .. } if *kind == chart_kinds::POINT_MAP => Some(spec),
            _ => None,
        });
        let spec = map.expect("the map is among the suggestions");
        assert!(
            spec.contains("x: 'easting'") || spec.contains("easting"),
            "{spec}"
        );
        assert!(spec.contains("northing"), "{spec}");
        assert!(spec.contains("Sites"), "{spec}");
    }

    /// A timestamp column is drawn through a derived bucket, so the dashboard
    /// declares a query over the node's table rather than a file, and every
    /// column a tile draws is the table's or derived in the spec.
    #[test]
    fn a_timestamp_node_gives_a_dashboard_that_derives_over_the_table() {
        let columns = vec![
            column("price", "DOUBLE", 90),
            column("seen", "TIMESTAMP", 90),
        ];
        let cells = suggestions(&columns, "Events", path());
        let Cell::Dashboard { spec } = &cells[3] else {
            panic!("cell 3 is the dashboard");
        };
        assert!(!spec.contains("file:"), "{spec}");
        let doc: serde_yaml::Value = serde_yaml::from_str(spec).unwrap();
        let sql = doc["data"]["Events_derived"]
            .as_str()
            .expect("the derived view is a query");
        assert!(sql.contains("FROM \"Events\""), "{sql}");
        assert!(doc["data"].get(crate::data_file::ROWS).is_none(), "{spec}");
        assert!(spec.contains("from: Events_derived"), "{spec}");
        assert!(!spec.contains("from: opened"), "{spec}");
        // The bucket column a tile draws is the one the query derives.
        let bucket = crate::resample::derived_name(
            "seen",
            crate::resample::step_for(&columns[1]),
            &["price".to_string(), "seen".to_string()],
        );
        assert!(spec.contains(&bucket), "{spec}");
        assert!(sql.contains(&bucket), "{sql}");
    }

    #[test]
    fn two_plain_measures_offer_no_map() {
        let columns = vec![
            column("price", "DOUBLE", 90),
            column("quantity", "DOUBLE", 40),
        ];
        let cells = suggestions(&columns, "Sales", path());
        assert!(!kinds_of(&cells).contains(&chart_kinds::POINT_MAP));
    }
}
