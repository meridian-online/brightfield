//! **The grid's cells as text for the clipboard**: the cell, row or column
//! under the cursor, or every row the grid shows, as tab-separated text.
//!
//! The rows come through the read the grid itself pages with, under the same
//! condition, order and chart selection, so what is copied is what the grid
//! would show were it scrolled. A step's preview is copied from the page it
//! holds. Each value is the stored one, never the text the column's format
//! prints: a price copied as `£1,200.00` would paste into a spreadsheet as
//! text, and `1200.0` pastes as a number.

use brightfield_engine::{RowsAudience, RowsView};

use crate::app::ChartDoc;
use crate::data_grid::{fetch_page, tabulate, CellInk, CellText, GridColumn, Shown};
use crate::pipeline::LiveDashboard;

/// Copy the cell under the grid's cursor.
pub const COPY_CELL: &str = "copy-cell";
/// Copy the row under the grid's cursor.
pub const COPY_ROW: &str = "copy-row";
/// Copy the column under the grid's cursor, its name first.
pub const COPY_COLUMN: &str = "copy-column";
/// Copy every row the grid shows, the column names first.
pub const COPY_ROWS: &str = "copy-rows";

/// The four copy verbs.
pub const COPY_VERBS: [&str; 4] = [COPY_CELL, COPY_ROW, COPY_COLUMN, COPY_ROWS];

/// The most rows one copy holds.
pub const MOST_ROWS: u64 = 100_000;

/// The most cells one copy reads: the read and the text are made on the UI
/// thread, so a wide table is cut to fewer rows than a narrow one.
pub const MOST_CELLS: u64 = 1_000_000;

/// Text for the clipboard, and what the window says about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Copied {
    /// The tab-separated text.
    pub text: String,
    /// The toast's words.
    pub said: String,
}

/// The rows of a table of `columns` columns one copy holds.
#[must_use]
pub fn most_rows(columns: usize) -> u64 {
    MOST_ROWS.min(MOST_CELLS / (columns.max(1) as u64))
}

/// One field of a tab-separated line. A value holding a tab, a line break or a
/// quote is quoted with its quotes doubled, which spreadsheets and DuckDB's CSV
/// reader both read back as one value.
fn field(value: &str) -> std::borrow::Cow<'_, str> {
    if value.contains(['\t', '\n', '\r', '"']) {
        format!("\"{}\"", value.replace('"', "\"\"")).into()
    } else {
        value.into()
    }
}

/// A cell's stored value, empty for a missing one.
fn stored(cell: &CellText) -> &str {
    if cell.ink == CellInk::Muted && cell.text == "NULL" {
        ""
    } else {
        cell.full()
    }
}

/// Whether `cell` stands for a value the grid cannot print, such as an object
/// in a Parquet file.
fn unprinted(cell: &CellText) -> bool {
    cell.ink == CellInk::Muted && cell.text == "?"
}

/// Whether `column` holds binary bytes. Arrow's text cast turns non-UTF-8
/// bytes into `NULL` rather than failing, so the grid's page cannot tell them
/// from a missing value without asking DuckDB for its text.
fn is_blob(column: &GridColumn) -> bool {
    column.storage.as_deref() == Some("BLOB")
}

/// The columns of `rows` whose values the grid cannot print directly: any
/// column showing `?`, or any `BLOB` column when `rows` is not empty.
fn unprinted_columns<'a>(columns: &'a [GridColumn], rows: &[Vec<CellText>]) -> Vec<&'a GridColumn> {
    if rows.is_empty() {
        return Vec::new();
    }
    columns
        .iter()
        .enumerate()
        .filter(|(at, column)| {
            is_blob(column) || rows.iter().any(|row| row.get(*at).is_some_and(unprinted))
        })
        .map(|(_, column)| column)
        .collect()
}

/// `cells` as one line.
fn line<'a>(cells: impl Iterator<Item = &'a str>) -> String {
    cells.map(field).collect::<Vec<_>>().join("\t")
}

/// Refuse a copy of `rows`, or of their column `only`, that would hold the
/// grid's placeholder or dropped binary bytes in place of a value. A preview's
/// page has no other text for one.
fn all_printed(
    columns: &[GridColumn],
    rows: &[Vec<CellText>],
    only: Option<usize>,
) -> Result<(), String> {
    let only = only.and_then(|col| columns.get(col)).map(|c| &c.name);
    match unprinted_columns(columns, rows)
        .into_iter()
        .find(|column| only.is_none_or(|only| only == &column.name))
    {
        Some(column) if is_blob(column) => Err(format!(
            "The column {} holds binary values, which cannot be copied from a preview.",
            column.name
        )),
        Some(column) => Err(format!(
            "The column {} holds lists or objects, which cannot be copied from a preview.",
            column.name
        )),
        None => Ok(()),
    }
}

impl ChartDoc {
    /// `limit` rows of what the grid shows from row `from`, with the columns
    /// and the count of rows it shows, or `None` over a preview, whose page
    /// may hold the first of many.
    #[allow(clippy::type_complexity)]
    fn shown_rows(
        &mut self,
        from: u64,
        limit: impl Fn(usize) -> u64,
    ) -> Result<(Vec<GridColumn>, Vec<Vec<CellText>>, Option<u64>), String> {
        let from_page = |page: &crate::data_grid::GridPage, total: Option<u64>| {
            let start = usize::try_from(from).unwrap_or(usize::MAX);
            let most = usize::try_from(limit(page.columns.len())).unwrap_or(usize::MAX);
            let rows = page.rows.iter().skip(start).take(most).cloned().collect();
            (page.columns.clone(), rows, total)
        };
        if let Some(preview) = self.grid_preview() {
            let page = preview
                .page()
                .ok_or("Wait for the rows to be read, then copy them.")?;
            return Ok(from_page(page, None));
        }
        if let Some((page, total)) = self.typed_where_page() {
            return Ok(from_page(page, Some(total)));
        }
        let drawn = self.grid_drawn().ok_or("Open a table in the grid first.")?;
        let (columns, total) = (drawn.columns, drawn.rows);
        let mark = self.live_dashboard().map_or(0, LiveDashboard::rows_mark);
        let view: RowsView = self.grid_shown_view();
        let session = self
            .live_coordinator()
            .ok_or("Open a table in the grid first.")?
            .session();
        let window = from..total.min(from.saturating_add(limit(columns)));
        let page = fetch_page(session, mark, window.clone(), RowsAudience::Reader, &view)
            .map_err(|e| e.to_string())?;
        let nested = unprinted_columns(&page.columns, &page.rows);
        if nested.is_empty() {
            return Ok((page.columns, page.rows, Some(total)));
        }
        // Read again with those columns as the text DuckDB writes them in.
        let as_text: Vec<String> = nested
            .into_iter()
            .map(|column| crate::flat_cast::sql_ident(&column.name))
            .map(|name| format!("{name}::VARCHAR AS {name}"))
            .collect();
        let sql = session
            .step_rows_window_view_sql(
                mark,
                window.start,
                window.end.saturating_sub(window.start),
                RowsAudience::Reader,
                &view,
            )
            .map_err(|e| e.to_string())?;
        let sql = format!("SELECT * REPLACE ({}) FROM ({sql})", as_text.join(", "));
        let batches = session
            .region_reader()
            .map_err(|e| e.to_string())?
            .query(&sql)
            .map_err(|e| e.to_string())?;
        let (columns, rows) = tabulate(&batches, session.hidden_columns(), &Shown::new());
        Ok((columns, rows, Some(total)))
    }

    /// The text `verb`, one of [`COPY_VERBS`], puts on the clipboard, or why it
    /// cannot.
    ///
    /// # Errors
    ///
    /// A sentence for the reader: no cell under the cursor, no rows shown, or
    /// DuckDB's own words where the read failed.
    pub fn copy_from_grid(&mut self, verb: &str) -> Result<Copied, String> {
        const NO_CELL: &str = "Select a cell in the grid first.";
        let thousands = brightfield_model::profile_model::thousands;
        if matches!(verb, COPY_CELL | COPY_ROW) {
            let at = self.grid_cursor.ok_or(NO_CELL)?;
            let (columns, rows, _) = self.shown_rows(at.row, |_| 1)?;
            let only = (verb == COPY_CELL).then_some(at.col);
            all_printed(&columns, &rows, only)?;
            let row = rows.first().ok_or(NO_CELL)?;
            return Ok(if verb == COPY_ROW {
                Copied {
                    text: line(row.iter().map(stored)),
                    said: "Copied the row".to_owned(),
                }
            } else {
                // One value alone is not a table, so it is copied as it is.
                Copied {
                    text: stored(row.get(at.col).ok_or(NO_CELL)?).to_owned(),
                    said: "Copied the cell".to_owned(),
                }
            });
        }
        let only = (verb == COPY_COLUMN)
            .then(|| self.grid_cursor.map(|at| at.col).ok_or(NO_CELL))
            .transpose()?;
        let (columns, rows, total) = self.shown_rows(0, most_rows)?;
        if rows.is_empty() {
            return Err("The grid shows no rows to copy.".to_owned());
        }
        all_printed(&columns, &rows, only)?;
        let kept = |at: usize| only.is_none_or(|col| col == at);
        let mut text = line(
            columns
                .iter()
                .enumerate()
                .filter(|(at, _)| kept(*at))
                .map(|(_, c)| c.name.as_str()),
        );
        for row in &rows {
            text.push('\n');
            text.push_str(&line(
                row.iter()
                    .enumerate()
                    .filter(|(at, _)| kept(*at))
                    .map(|(_, cell)| stored(cell)),
            ));
        }
        let held = rows.len() as u64;
        let counted = match total {
            None if held == 1 => "the 1 row previewed".to_owned(),
            None => format!("the {} rows previewed", thousands(held)),
            Some(total) if held < total => {
                format!("the first {} of {} rows", thousands(held), thousands(total))
            }
            Some(_) if held == 1 => "1 row".to_owned(),
            Some(_) => format!("{} rows", thousands(held)),
        };
        let said = match only.and_then(|col| columns.get(col)) {
            Some(column) => format!("Copied {}: {counted}", column.name),
            None => format!("Copied {counted}"),
        };
        Ok(Copied { text, said })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_with_a_tab_a_break_or_a_quote_is_quoted_and_a_plain_one_is_not() {
        assert_eq!(field("plain, with a comma"), "plain, with a comma");
        assert_eq!(field("a\tb"), "\"a\tb\"");
        assert_eq!(field("two\nlines"), "\"two\nlines\"");
        assert_eq!(field("6\" pipe"), "\"6\"\" pipe\"");
    }

    #[test]
    fn a_missing_value_is_empty_and_a_formatted_one_is_its_stored_value() {
        assert_eq!(stored(&CellText::muted("NULL")), "");
        // A text cell that says NULL is a value, not a missing one.
        assert_eq!(stored(&CellText::text("NULL")), "NULL");
        let priced = CellText {
            exact: Some("1200.0".to_owned()),
            ..CellText::numeric("£1,200.00")
        };
        assert_eq!(stored(&priced), "1200.0");
    }

    #[test]
    fn a_wide_table_is_cut_to_fewer_rows() {
        assert_eq!(most_rows(1), MOST_ROWS);
        assert_eq!(most_rows(100), 10_000);
        assert_eq!(most_rows(0), MOST_ROWS);
    }

    #[test]
    fn unprinted_columns_picks_blob_columns_and_all_printed_names_binary_values() {
        let columns = vec![
            GridColumn {
                name: "id".to_owned(),
                numeric: true,
                unit: None,
                storage: Some("INTEGER".to_owned()),
            },
            GridColumn {
                name: "raw".to_owned(),
                numeric: false,
                unit: None,
                storage: Some("BLOB".to_owned()),
            },
            GridColumn {
                name: "meta".to_owned(),
                numeric: false,
                unit: None,
                storage: Some("STRUCT".to_owned()),
            },
        ];
        assert!(unprinted_columns(&columns, &[]).is_empty());

        let rows = vec![vec![
            CellText::numeric("1"),
            CellText::muted("NULL"),
            CellText::muted("?"),
        ]];
        let picked: Vec<&str> = unprinted_columns(&columns, &rows)
            .into_iter()
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(picked, vec!["raw", "meta"]);
        assert!(all_printed(&columns, &rows, Some(0)).is_ok());
        assert_eq!(
            all_printed(&columns, &rows, Some(1)).unwrap_err(),
            "The column raw holds binary values, which cannot be copied from a preview."
        );
        assert_eq!(
            all_printed(&columns, &rows, Some(2)).unwrap_err(),
            "The column meta holds lists or objects, which cannot be copied from a preview."
        );
    }
}
