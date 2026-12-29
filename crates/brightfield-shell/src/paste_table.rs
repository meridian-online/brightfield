//! **A table from the clipboard**: the copied text read as rows and columns,
//! what the sheet shows of it before it is kept, and the CSV file it becomes in
//! the Protocol's folder.
//!
//! The text is read here rather than handed to DuckDB as it was copied, so the
//! sheet can show how it was read and the reader can correct it, and the file
//! written is the same plain CSV whatever was copied: commas between fields,
//! names on the first line, a value on each row for every column. DuckDB then
//! types its columns as it does any CSV's.

use std::path::{Path, PathBuf};

/// The command that reads a table from the clipboard.
pub const PASTE_TABLE: &str = "paste-table";

/// The file name offered, without its extension.
pub const DEFAULT_NAME: &str = "pasted";

/// The most text one paste reads: the sheet reads it on the UI thread.
pub const MOST_BYTES: usize = 20 * 1024 * 1024;

/// What a paste says when the clipboard's text is no table.
pub const NO_TABLE: &str = "The clipboard holds no table. Copy at least two rows of cells, \
     from a spreadsheet or a web page, then paste again.";

/// What a paste says when the clipboard holds no text at all.
pub const NO_TEXT: &str = "The clipboard holds no text. Copy some cells, then paste again.";

/// What separates one value from the next in the copied text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Separator {
    /// A tab, as a spreadsheet and a web page's table copy.
    Tab,
    /// A comma, as a CSV file's text holds.
    Comma,
    /// A semicolon, as a CSV file's text holds where the comma is the decimal
    /// mark.
    Semicolon,
}

impl Separator {
    /// The three, in the order the sheet lists them.
    pub const ALL: [Self; 3] = [Self::Tab, Self::Comma, Self::Semicolon];

    /// The sheet's word for it.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Tab => "Tab",
            Self::Comma => "Comma",
            Self::Semicolon => "Semicolon",
        }
    }

    const fn char(self) -> char {
        match self {
            Self::Tab => '\t',
            Self::Comma => ',',
            Self::Semicolon => ';',
        }
    }

    /// The separator `text` reads best with: a tab where any line holds one,
    /// since text copied from cells may hold commas of its own; otherwise the
    /// one that splits its first line into more values.
    #[must_use]
    pub fn of(text: &str) -> Self {
        if text.contains('\t') {
            return Self::Tab;
        }
        let first = |sep: Self| split(text, sep).first().map_or(0, Vec::len);
        if first(Self::Semicolon) > first(Self::Comma) {
            Self::Semicolon
        } else {
            Self::Comma
        }
    }
}

/// `text` as rows of values. A value may be quoted, and then may hold the
/// separator, a line break and a doubled quote. A quote that no other closes at
/// the value's end is a character of it, since a table copied from a web page
/// quotes nothing. A line with nothing on it is no row.
fn split(text: &str, separator: Separator) -> Vec<Vec<String>> {
    let sep = separator.char();
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut value = String::new();
    let mut quoted = false;
    let mut chars = text
        .strip_prefix('\u{feff}')
        .unwrap_or(text)
        .chars()
        .peekable();
    let mut end_row = |row: &mut Vec<String>, value: &mut String| {
        row.push(std::mem::take(value));
        let done = std::mem::take(row);
        if done.iter().any(|v| !v.trim().is_empty()) {
            rows.push(done);
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                value.push('"');
                chars.next();
            }
            '"' if quoted => quoted = false,
            // A quote opens a quoted value only where the value starts, so the
            // one in `6" pipe` is a character of it.
            '"' if value.is_empty() && closes(chars.clone(), sep) => quoted = true,
            c if quoted => value.push(c),
            c if c == sep => row.push(std::mem::take(&mut value)),
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\r' => end_row(&mut row, &mut value),
            c => value.push(c),
        }
    }
    end_row(&mut row, &mut value);
    rows
}

/// Whether the quoted value `rest` goes on from its opening quote ends where a
/// value does: at `sep`, a line's end or the text's.
///
/// Ditto marks come in runs, and one would close at the next with the cells
/// between them inside it. So among tabs a quote with nothing after it in its
/// cell opens no value that holds a tab, or line breaks alone.
fn closes(mut rest: std::iter::Peekable<std::str::Chars<'_>>, sep: char) -> bool {
    let alone = sep == '\t' && matches!(rest.peek(), Some('\t' | '\n' | '\r'));
    let mut blank = true;
    while let Some(c) = rest.next() {
        if alone && c == '\t' {
            return false;
        }
        if c != '"' {
            blank &= matches!(c, '\n' | '\r');
            continue;
        }
        match rest.peek() {
            Some('"') => {
                rest.next();
                blank = false;
            }
            _ if alone && blank => return false,
            after => return after.is_none_or(|c| *c == sep || matches!(c, '\n' | '\r')),
        }
    }
    false
}

fn is_number(value: &str) -> bool {
    value.trim().replace(',', "").parse::<f64>().is_ok()
}

/// Whether `rows`' first row reads as the columns' names: a different, filled
/// value for each column, and no number among them.
fn names_first(rows: &[Vec<String>]) -> bool {
    let Some(first) = rows.first() else {
        return false;
    };
    let mut seen = std::collections::HashSet::new();
    rows.len() > 1
        && rows.iter().all(|row| row.len() <= first.len())
        && first.iter().all(|value| {
            let value = value.trim();
            !value.is_empty() && !is_number(value) && seen.insert(value.to_lowercase())
        })
}

/// The copied text as it is being read: what the sheet holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PastedTable {
    text: String,
    separator: Separator,
    names_first: bool,
    columns: Vec<String>,
    rows: Vec<Vec<String>>,
}

impl PastedTable {
    /// Read `text`, with the separator and the names it looks to have.
    ///
    /// # Errors
    ///
    /// The sentence that says why it is no table to paste.
    pub fn read(text: &str) -> Result<Self, String> {
        if text.trim().is_empty() {
            return Err(NO_TEXT.to_owned());
        }
        if text.len() > MOST_BYTES {
            return Err(
                "The clipboard holds more than 20 MB of text. Save it as a file, then add the file."
                    .to_owned(),
            );
        }
        let separator = Separator::of(text);
        let split = split(text, separator);
        // One row is a sentence more often than it is a table. A list of one
        // value to a line is a column, and the sheet shows it before it is added.
        if split.len() < 2 {
            return Err(NO_TABLE.to_owned());
        }
        let mut table = Self {
            text: text.to_owned(),
            separator,
            names_first: names_first(&split),
            columns: Vec::new(),
            rows: Vec::new(),
        };
        table.shape(split);
        Ok(table)
    }

    /// The names and rows `split` gives under the choices held.
    fn shape(&mut self, mut split: Vec<Vec<String>>) {
        let width = split.iter().map(Vec::len).max().unwrap_or(0);
        let names = if self.names_first && !split.is_empty() {
            split.remove(0)
        } else {
            Vec::new()
        };
        let mut taken = std::collections::HashSet::new();
        self.columns = (0..width)
            .map(|at| {
                let given = names.get(at).map_or("", |name| name.trim());
                // DuckDB finds the line of names by its values not reading as
                // the columns' types, so a name that is a number is given a
                // word.
                let base = if given.is_empty() {
                    format!("column_{}", at + 1)
                } else if is_number(given) {
                    format!("column_{given}")
                } else {
                    given.split_whitespace().collect::<Vec<_>>().join(" ")
                };
                let mut name = base.clone();
                let mut n = 2;
                while !taken.insert(name.to_lowercase()) {
                    name = format!("{base}_{n}");
                    n += 1;
                }
                name
            })
            .collect();
        for row in &mut split {
            row.resize(width, String::new());
        }
        self.rows = split;
    }

    /// The separator the text is read with.
    #[must_use]
    pub const fn separator(&self) -> Separator {
        self.separator
    }

    /// Whether the first row is read as the columns' names.
    #[must_use]
    pub const fn names_first(&self) -> bool {
        self.names_first
    }

    /// The columns' names, as the file will hold them.
    #[must_use]
    pub fn columns(&self) -> &[String] {
        &self.columns
    }

    /// The rows, each with a value for every column.
    #[must_use]
    pub fn rows(&self) -> &[Vec<String>] {
        &self.rows
    }

    /// Read the text again with `separator`, and say anew whether its first
    /// row is names.
    pub fn set_separator(&mut self, separator: Separator) {
        let split = split(&self.text, separator);
        self.separator = separator;
        self.names_first = names_first(&split);
        self.shape(split);
    }

    /// Read the text again with its first row as names, or as a row of values.
    pub fn set_names_first(&mut self, names_first: bool) {
        self.names_first = names_first;
        self.shape(split(&self.text, self.separator));
    }

    /// The table as CSV text.
    #[must_use]
    pub fn csv(&self) -> String {
        let field = |value: &str| {
            // DuckDB works out how the file is written from its text, and may
            // take a mark in a value for the separator, the quote or the start
            // of a comment. So a value is bare only when it holds letters,
            // digits and the marks of a number, a date or a time.
            let bare = |c: char| c.is_alphanumeric() || " .-+/:_%".contains(c);
            if !value.chars().all(bare) || value.trim() != value {
                format!("\"{}\"", value.replace('"', "\"\""))
            } else {
                value.to_owned()
            }
        };
        let mut out = String::with_capacity(self.text.len() + 64);
        for row in std::iter::once(&self.columns).chain(&self.rows) {
            let line: Vec<String> = row.iter().map(|value| field(value)).collect();
            // A row of one missing value would be a blank line, which is no row.
            if line.len() == 1 && line[0].is_empty() {
                out.push_str("\"\"");
            }
            out.push_str(&line.join(","));
            out.push('\n');
        }
        out
    }

    /// Write the table into `dir` as `<name>.csv`, or `<name>_2.csv` and on
    /// where that is taken, and answer the file. No file already there is
    /// written over.
    ///
    /// # Errors
    ///
    /// Why the name cannot be a file's, or the system's reason the file could
    /// not be written.
    pub fn write_into(&self, dir: &Path, name: &str) -> Result<PathBuf, String> {
        use std::io::Write as _;
        let stem = file_stem(name)?;
        for n in 1..10_000 {
            let file = dir.join(if n == 1 {
                format!("{stem}.csv")
            } else {
                format!("{stem}_{n}.csv")
            });
            let made = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&file);
            match made {
                Ok(mut open) => {
                    return match open.write_all(self.csv().as_bytes()) {
                        Ok(()) => Ok(file),
                        Err(e) => {
                            let _ = std::fs::remove_file(&file);
                            Err(format!("{}: {e}", file.display()))
                        }
                    };
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(format!("{}: {e}", file.display())),
            }
        }
        Err(format!(
            "The folder already holds too many files named {stem}."
        ))
    }
}

/// `name` as a file's name without its extension, or why it cannot be one.
///
/// # Errors
///
/// A sentence for the sheet to show under the field.
pub fn file_stem(name: &str) -> Result<String, String> {
    let name = name.trim();
    let stem = name
        .strip_suffix(".csv")
        .or_else(|| name.strip_suffix(".CSV"))
        .unwrap_or(name)
        .trim();
    if stem.is_empty() {
        return Err("Give the table a name.".to_owned());
    }
    // The characters a file name cannot hold on one system or another, and the
    // ones DuckDB reads as a pattern over several files.
    if let Some(bad) = stem
        .chars()
        .find(|c| c.is_control() || "/\\:*?\"<>|[]{}".contains(*c))
    {
        return Err(format!("A table's name cannot hold {bad:?}."));
    }
    if stem.starts_with('.') {
        return Err("A table's name cannot start with a full stop.".to_owned());
    }
    // On a Mac `Marks.csv` is the same file.
    if format!("{stem}.csv").eq_ignore_ascii_case(crate::row_marks::MARKS_FILE) {
        return Err(format!(
            "{} holds the marks on this Protocol's rows. Give the table another name.",
            crate::row_marks::MARKS_FILE
        ));
    }
    Ok(stem.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> PastedTable {
        PastedTable::read(text).expect("a table")
    }

    #[test]
    fn cells_from_a_spreadsheet_read_with_tabs_and_their_first_row_as_names() {
        let table = read("city\tpopulation\nParis, France\t2100000\nRome\t2800000\n");
        assert_eq!(table.separator(), Separator::Tab);
        assert!(table.names_first());
        assert_eq!(table.columns(), ["city", "population"]);
        assert_eq!(table.rows()[0], ["Paris, France", "2100000"]);
        assert_eq!(table.rows().len(), 2);
    }

    #[test]
    fn the_file_the_marks_are_kept_in_is_not_a_tables_name() {
        for name in ["marks", "Marks", "marks.csv", " MARKS.CSV "] {
            assert!(file_stem(name).is_err(), "{name}");
        }
        assert_eq!(file_stem("exam marks").unwrap(), "exam marks");
    }

    #[test]
    fn a_first_row_with_a_number_in_it_is_a_row() {
        let mut table = read("Paris\t2100000\nRome\t2800000");
        assert!(!table.names_first());
        assert_eq!(table.columns(), ["column_1", "column_2"]);
        assert_eq!(table.rows().len(), 2);
        // The reader can say otherwise, and a name that is a number then has a
        // word before it.
        table.set_names_first(true);
        assert_eq!(table.columns(), ["Paris", "column_2100000"]);
        assert_eq!(table.rows().len(), 1);
    }

    #[test]
    fn csv_text_reads_with_the_separator_its_first_line_holds() {
        assert_eq!(read("a,b\n1,2").separator(), Separator::Comma);
        let table = read("a;b\n1,5;2,5");
        assert_eq!(table.separator(), Separator::Semicolon);
        assert_eq!(table.rows()[0], ["1,5", "2,5"]);
    }

    #[test]
    fn a_quoted_value_keeps_its_separator_its_break_and_its_quotes() {
        let table = read("name\tnote\nAnn\t\"two\nlines, \"\"said\"\"\"\nBob\t6\" pipe");
        assert_eq!(table.rows()[0], ["Ann", "two\nlines, \"said\""]);
        assert_eq!(table.rows()[1], ["Bob", "6\" pipe"]);
        // The file it becomes reads back as the same rows.
        let mut again = read(&table.csv());
        again.set_separator(Separator::Comma);
        assert_eq!(again.columns(), table.columns());
        assert_eq!(again.rows(), table.rows());
    }

    #[test]
    fn a_quote_that_closes_no_value_is_a_character_of_it() {
        let table = read("name\tn\n\"Weird Al\" Yankovic\t1\n\"\t2\nBob\t3");
        assert_eq!(
            table.rows(),
            [["\"Weird Al\" Yankovic", "1"], ["\"", "2"], ["Bob", "3"]]
        );
        // Ditto marks one under another, in the first column and the last.
        let table = read("item\tn\nBolt\t1\n\"\t2\n\"\t3");
        assert_eq!(table.rows(), [["Bolt", "1"], ["\"", "2"], ["\"", "3"]]);
        let table = read("n\titem\n1\tBolt\n2\t\"\n3\t\"\n");
        assert_eq!(table.rows(), [["1", "Bolt"], ["2", "\""], ["3", "\""]]);
        for end in ["\n", "\r\n"] {
            let text = ["item\tcolour", "Bolt\tred", "\"\t\"", "\"\t\""].join(end);
            let table = read(&text);
            assert_eq!(table.columns(), ["item", "colour"]);
            assert_eq!(table.rows(), [["Bolt", "red"], ["\"", "\""], ["\"", "\""]]);
        }
        // A cell that starts with a line break is still one cell.
        let table = read("a\tb\n\"\nfoo\"\t1");
        assert_eq!(table.rows(), [["\nfoo", "1"]]);
        let table = read("a\tb\n\"\n\"\"foo\"\"\"\t1");
        assert_eq!(table.rows(), [["\n\"foo\"", "1"]]);
        let table = read("a\tb\n\"\"\t\"x\"\n");
        assert_eq!(table.rows(), [["", "x"]]);
    }

    #[test]
    fn the_file_loads_as_the_table_shown() {
        for text in [
            "note\nSmith; John\nDoe; Jane",
            "note\na|b\nc|d\nplain",
            "name\tn\n'x'\t1\n'z'\t2",
            "x\ty\n#N/A\t5\n1\t6\n2\t7",
            "path\tn\nC:\\a\\\t1\n{b}\t2\n~c^\t3",
        ] {
            let table = read(text);
            assert!(table.names_first(), "{text}");
            let dir = tempfile::tempdir().unwrap();
            let file = table.write_into(dir.path(), "pasted").unwrap();
            let conn = duckdb::Connection::open_in_memory().unwrap();
            let columns: Vec<String> = table
                .columns()
                .iter()
                .map(|name| format!("\"{name}\"::VARCHAR"))
                .collect();
            let sql = format!(
                "SELECT {} FROM read_csv('{}')",
                columns.join(", "),
                file.display()
            );
            let loaded: Vec<Vec<String>> = conn
                .prepare(&sql)
                .unwrap()
                .query_map([], |row| (0..columns.len()).map(|at| row.get(at)).collect())
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            assert_eq!(loaded, table.rows(), "{text}");
        }
    }

    #[test]
    fn short_rows_are_filled_and_repeated_names_told_apart() {
        let mut table = read("a\ta\n1\t2\n3");
        table.set_names_first(true);
        assert_eq!(table.columns(), ["a", "a_2"]);
        assert_eq!(table.rows()[1], ["3", ""]);
    }

    #[test]
    fn text_that_is_no_table_says_so() {
        assert_eq!(PastedTable::read("  \n").unwrap_err(), NO_TEXT);
        assert_eq!(
            PastedTable::read("one sentence, copied").unwrap_err(),
            NO_TABLE
        );
    }

    #[test]
    fn a_file_already_there_is_not_written_over() {
        let dir = std::env::temp_dir().join(format!("bf-paste-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cities.csv"), "kept").unwrap();
        let file = read("a\tb\n1\t2").write_into(&dir, "cities.csv").unwrap();
        assert_eq!(file, dir.join("cities_2.csv"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "a,b\n1,2\n");
        assert_eq!(
            std::fs::read_to_string(dir.join("cities.csv")).unwrap(),
            "kept"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_name_that_is_no_file_name_is_refused() {
        assert_eq!(file_stem(" cities.csv ").as_deref(), Ok("cities"));
        for bad in ["", ".csv", "a/b", "sales*", ".hidden"] {
            assert!(file_stem(bad).is_err(), "{bad:?} was taken as a file name");
        }
    }
}
