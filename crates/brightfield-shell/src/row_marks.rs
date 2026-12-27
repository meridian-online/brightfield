//! **Marks on a table's rows**: selected, flagged or starred, put on a row by
//! the explorer, drawn at the row's leading edge, counted at the grid's foot
//! and shown alone when asked.
//!
//! **A mark is kept against what the row holds**, not where it is: the row's
//! key is a number made from its values (`key_sql`), so a mark stays on its
//! row through a sort, a filter, a run of the Protocol and a reopen. The
//! columns that say where a row was read from are left out of the key, since a
//! Protocol that moves or a file that gains a line above would change them.
//! Two rows holding the same values are one row to a mark: marking either marks
//! both. A row whose values change loses its marks, since it no longer says
//! what was marked.
//!
//! **Marks are saved as they are made**, in [`MARKS_FILE`] in the Protocol's
//! folder, a CSV file of a table's name, a mark and a row's key. They are notes
//! about the rows, not a step: no run reads them, and Save has nothing to
//! record. The file is read again before each change, so two windows on one
//! Protocol do not drop each other's marks, and one that does not read as marks
//! is left as it is and said, never written over.
//!
//! **Showing the marked rows alone** narrows what the grid reads, and leaves
//! the table as it is (`RowMarks::condition`). It is held for as long as the window is on
//! the table and is not text in the `where` field, so Save does not record it.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::time::SystemTime;

use brightfield_engine::{RegionReader, RowsAudience, RowsView, Session};
use duckdb::arrow::array::{Array, Int64Array, StringArray, UInt64Array};

use crate::app::ChartDoc;
use crate::pipeline::LiveDashboard;

/// Mark the row under the cursor as selected, or take that mark off.
pub const MARK_SELECTED: &str = "mark-row-selected";
/// Mark the row under the cursor as flagged, or take that mark off.
pub const MARK_FLAGGED: &str = "mark-row-flagged";
/// Mark the row under the cursor as starred, or take that mark off.
pub const MARK_STARRED: &str = "mark-row-starred";
/// Mark every row the grid shows.
pub const MARK_ROWS: &str = "mark-rows-shown";
/// Show only the marked rows, or every row again.
pub const SHOW_MARKED: &str = "show-marked-rows";

/// The verbs of the marks.
pub const MARK_VERBS: [&str; 5] = [
    MARK_SELECTED,
    MARK_FLAGGED,
    MARK_STARRED,
    MARK_ROWS,
    SHOW_MARKED,
];

/// The file the marks are kept in, in the Protocol's folder.
pub const MARKS_FILE: &str = "marks.csv";

/// The file's first line.
const HEADER: &str = "table,mark,row";

/// The most rows of one table that carry marks. Showing the marked rows alone
/// names each in the grid's query.
pub const MOST_MARKED: usize = 100_000;

/// The name a page's column of row keys is read under.
pub(crate) const KEY_COLUMN: &str = "__bf_row_key";

/// A row's key, as an expression over `columns`, the table's own: 64 bits of the
/// MD5 of their values written as text.
///
/// The columns are named, so the key is the same number wherever the row is
/// read: beside a column a chart derives, or in the profile of the rows shown.
/// One that a session casts is read as the text it was cast from.
/// Plain text writes a time with a zone in the Mac's own zone, and the key would
/// change with it. The JSON of an unnamed `row(...)` writes it in UTC, which a
/// named struct's or a value's own JSON does not:
/// `a_rows_key_is_the_same_in_another_time_zone` holds it.
fn key_sql(columns: &[String]) -> String {
    let columns: Vec<String> = columns
        .iter()
        .map(|name| crate::explorer_filter::quote_ident(name))
        .collect();
    format!(
        "md5_number_lower(CAST(CAST(row({}) AS JSON) AS VARCHAR))",
        columns.join(", ")
    )
}

/// One of the three marks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mark {
    /// Picked out, for whatever comes next.
    Selected,
    /// Something to look into.
    Flagged,
    /// Something to come back to.
    Starred,
}

impl Mark {
    /// The three, in the order they are listed and drawn.
    pub const ALL: [Self; 3] = [Self::Selected, Self::Flagged, Self::Starred];

    /// The word for a row carrying it, and for it in the file.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Selected => "selected",
            Self::Flagged => "flagged",
            Self::Starred => "starred",
        }
    }

    /// The word with a capital, for a row of a list.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Selected => "Selected",
            Self::Flagged => "Flagged",
            Self::Starred => "Starred",
        }
    }

    /// The mark the verb `longname` puts on the cursor's row.
    #[must_use]
    pub fn of_verb(longname: &str) -> Option<Self> {
        match longname {
            MARK_SELECTED => Some(Self::Selected),
            MARK_FLAGGED => Some(Self::Flagged),
            MARK_STARRED => Some(Self::Starred),
            _ => None,
        }
    }
}

/// The marks one row carries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Marks(u8);

impl Marks {
    const fn bit(mark: Mark) -> u8 {
        match mark {
            Mark::Selected => 1,
            Mark::Flagged => 2,
            Mark::Starred => 4,
        }
    }

    /// Whether `mark` is among them.
    #[must_use]
    pub const fn has(self, mark: Mark) -> bool {
        self.0 & Self::bit(mark) != 0
    }

    /// Whether there are none.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    fn put(&mut self, mark: Mark, on: bool) {
        if on {
            self.0 |= Self::bit(mark);
        } else {
            self.0 &= !Self::bit(mark);
        }
    }
}

/// One table's marks, by row key.
pub type TableMarks = HashMap<u64, Marks>;

/// Every table's marks, as the file holds them.
type FileMarks = BTreeMap<String, TableMarks>;

/// A CSV field.
fn field(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

/// The file's text for `marks`: tables by name, and each table's rows by key,
/// so the same marks are the same bytes.
fn write_text(marks: &FileMarks) -> String {
    let mut out = format!("{HEADER}\n");
    for (table, rows) in marks {
        let table = field(table);
        for mark in Mark::ALL {
            let mut keys: Vec<u64> = rows
                .iter()
                .filter(|(_, marks)| marks.has(mark))
                .map(|(key, _)| *key)
                .collect();
            keys.sort_unstable();
            for key in keys {
                out.push_str(&format!("{table},{},{key}\n", mark.word()));
            }
        }
    }
    out
}

/// The marks `text` holds, or why it is not a file of marks.
fn read_text(text: &str) -> Result<FileMarks, String> {
    let bad = |line: usize| format!("{MARKS_FILE} does not read as marks at line {line}");
    let mut marks = FileMarks::new();
    let mut rest = text;
    let mut line = 1;
    let Some(after) = rest
        .strip_prefix(HEADER)
        .and_then(|r| r.strip_prefix("\r\n").or_else(|| r.strip_prefix('\n')))
    else {
        return Err(bad(1));
    };
    rest = after;
    while !rest.is_empty() {
        line += 1;
        // The table's name may be quoted, and may then hold a comma or a break.
        let (table, after) = if let Some(quoted) = rest.strip_prefix('"') {
            let mut name = String::new();
            let mut chars = quoted.char_indices().peekable();
            let mut end = None;
            while let Some((at, c)) = chars.next() {
                if c != '"' {
                    name.push(c);
                } else if chars.peek().is_some_and(|(_, next)| *next == '"') {
                    name.push('"');
                    chars.next();
                } else {
                    end = Some(at + 1);
                    break;
                }
            }
            (name, &quoted[end.ok_or_else(|| bad(line))?..])
        } else {
            let at = rest.find(',').ok_or_else(|| bad(line))?;
            (rest[..at].to_owned(), &rest[at..])
        };
        let after = after.strip_prefix(',').ok_or_else(|| bad(line))?;
        let (values, next) = after.split_once('\n').unwrap_or((after, ""));
        let (word, key) = values
            .trim_end_matches('\r')
            .split_once(',')
            .ok_or_else(|| bad(line))?;
        let mark = Mark::ALL
            .into_iter()
            .find(|mark| mark.word() == word)
            .ok_or_else(|| bad(line))?;
        let key: u64 = key.trim().parse().map_err(|_| bad(line))?;
        marks
            .entry(table)
            .or_default()
            .entry(key)
            .or_default()
            .put(mark, true);
        rest = next;
    }
    Ok(marks)
}

/// When the file was last written and how long it was, or `None` with no file.
type Stamp = Option<(Option<SystemTime>, u64)>;

fn stamp(dir: &Path) -> Stamp {
    let meta = std::fs::metadata(dir.join(MARKS_FILE)).ok()?;
    Some((meta.modified().ok(), meta.len()))
}

/// The marks in `dir`'s file, none when it has no file.
fn read_file(dir: &Path) -> Result<FileMarks, String> {
    match std::fs::read_to_string(dir.join(MARKS_FILE)) {
        Ok(text) => read_text(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(FileMarks::new()),
        Err(e) => Err(format!("{MARKS_FILE} cannot be read: {e}")),
    }
}

/// Write `marks` as `dir`'s file, through a second file put in its place, so
/// a write that fails leaves the old one; with no marks left the file goes.
fn write_file(dir: &Path, marks: &FileMarks) -> Result<(), String> {
    let file = dir.join(MARKS_FILE);
    let said = |e: std::io::Error| format!("{MARKS_FILE} cannot be written: {e}");
    if marks.values().all(HashMap::is_empty) {
        return match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(said(e)),
            _ => Ok(()),
        };
    }
    let aside = dir.join(format!(".{MARKS_FILE}.{}.tmp", std::process::id()));
    std::fs::write(&aside, write_text(marks))
        .and_then(|()| std::fs::rename(&aside, &file))
        .map_err(|e| {
            let _ = std::fs::remove_file(&aside);
            said(e)
        })
}

/// How many of a table's rows carry each mark, and any.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// By [`Mark::ALL`]'s order.
    pub each: [u64; 3],
    /// Rows carrying at least one.
    pub any: u64,
}

impl Counts {
    /// The count for `mark`, or for any mark.
    #[must_use]
    pub fn of(&self, mark: Option<Mark>) -> u64 {
        mark.map_or(self.any, |mark| self.each[mark as usize])
    }

    fn add(&mut self, marks: Marks, rows: u64) {
        if marks.is_empty() {
            return;
        }
        self.any += rows;
        for mark in Mark::ALL {
            if marks.has(mark) {
                self.each[mark as usize] += rows;
            }
        }
    }
}

/// What a count was read for: the session, and the marks as they stood.
type CountKey = (u64, u64);

/// A count being read on a worker.
struct Counting {
    key: CountKey,
    landed: Receiver<Option<Counts>>,
    interrupt: Arc<duckdb::InterruptHandle>,
    worker: Option<std::thread::JoinHandle<()>>,
}

/// Leaving a count behind stops its query and waits, with a bound, for the
/// worker to be out of DuckDB.
impl Drop for Counting {
    fn drop(&mut self) {
        self.interrupt.interrupt();
        crate::data_grid::join_preview_workers(self.worker.take());
    }
}

/// Which marked rows the grid shows alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Showing {
    /// Rows carrying any mark.
    Any,
    /// Rows carrying this one.
    Only(Mark),
}

impl Showing {
    /// The mark asked for, `None` for any.
    #[must_use]
    pub const fn mark(self) -> Option<Mark> {
        match self {
            Self::Any => None,
            Self::Only(mark) => Some(mark),
        }
    }

    /// `marked`, `flagged`: what the rows shown are.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Any => "marked",
            Self::Only(mark) => mark.word(),
        }
    }
}

/// **The marks on the table the grid is on**, held on the document beside the
/// grid's view.
#[derive(Default)]
pub struct RowMarks {
    /// The Protocol's folder and the table, once the grid is on one.
    on: Option<(PathBuf, String)>,
    /// The file as it stood when it was last read.
    read_at: Stamp,
    /// Every table's marks.
    all: FileMarks,
    /// This table's, as the grid draws them.
    here: Arc<TableMarks>,
    /// Why the file could not be read.
    unread: Option<String>,
    /// A row's key over the table's own columns ([`key_sql`]), `None` until
    /// they are known.
    row_key: Option<Arc<str>>,
    /// Why the columns could not be read, for the reader.
    key_fault: Option<String>,
    /// The session and the source the columns were read for.
    key_of: Option<(u64, String)>,
    /// Which marked rows are shown alone.
    showing: Option<Showing>,
    /// The condition [`Self::condition`] gives, made once a change.
    condition: Option<Arc<str>>,
    /// Moves whenever the marks do.
    revision: u64,
    /// The rows marked in the table, once counted, and what for.
    counted: Option<(CountKey, Counts)>,
    counting: Option<Counting>,
}

impl RowMarks {
    /// The marks of the table the grid is on.
    #[must_use]
    pub fn here(&self) -> &Arc<TableMarks> {
        &self.here
    }

    /// Which marked rows the grid shows alone, if it does.
    #[must_use]
    pub const fn showing(&self) -> Option<Showing> {
        self.showing
    }

    /// How many of the table's rows are marked: as counted in the table, and
    /// until that lands, as many as are in the file.
    #[must_use]
    pub fn counts(&self) -> Counts {
        if let Some((_, counts)) = self
            .counted
            .filter(|((_, revision), _)| *revision == self.revision)
        {
            return counts;
        }
        let mut counts = Counts::default();
        for marks in self.here.values() {
            counts.add(*marks, 1);
        }
        counts
    }

    /// Whether the table's own count has landed for the marks as they stand.
    #[must_use]
    pub fn counted(&self) -> bool {
        self.here.is_empty()
            || self
                .counted
                .is_some_and(|((_, revision), _)| revision == self.revision)
    }

    /// The expression a row's key is read by, once the table's columns are known.
    pub(crate) const fn row_key(&self) -> Option<&Arc<str>> {
        self.row_key.as_ref()
    }

    /// [`Self::row_key`], or why it is not known.
    fn key_or_why(&self) -> Result<Arc<str>, String> {
        self.row_key.clone().ok_or_else(|| {
            self.key_fault
                .clone()
                .unwrap_or_else(|| "Open a table in the grid first.".to_owned())
        })
    }

    /// The condition that keeps the rows shown alone, `None` when the marks narrow no rows.
    pub(crate) fn condition(&self) -> Option<&str> {
        self.condition.as_deref()
    }

    /// Take the marks off the document, as another document taking its place
    /// does.
    pub(crate) fn clear(&mut self) {
        *self = Self {
            revision: self.revision + 1,
            ..Self::default()
        };
    }

    /// **Be on `table` of the Protocol in `dir`**, reading the file when either
    /// is new or the file has changed, or on none.
    pub(crate) fn attach(&mut self, on: Option<(PathBuf, String)>) {
        let Some((dir, table)) = on else {
            if self.on.is_some() {
                self.clear();
            }
            return;
        };
        let same_table = self
            .on
            .as_ref()
            .is_some_and(|(d, t)| *d == dir && *t == table);
        let now = stamp(&dir);
        if same_table && now == self.read_at {
            return;
        }
        if !same_table {
            self.key_of = None;
            self.showing = None;
        }
        self.on = Some((dir, table));
        self.read(now);
    }

    /// Read the file as `stamp` found it.
    fn read(&mut self, stamp: Stamp) {
        let Some((dir, _)) = &self.on else {
            return;
        };
        self.read_at = stamp;
        match read_file(dir) {
            Ok(all) => {
                self.all = all;
                self.unread = None;
            }
            Err(why) => {
                self.all.clear();
                self.unread = Some(why);
            }
        }
        self.settle();
    }

    /// Whether the marks held are the file's, or why it could not be read.
    fn readable(&self) -> Result<(), String> {
        match &self.unread {
            Some(why) => Err(format!("{why}. Move the file away, then mark the rows.")),
            None => Ok(()),
        }
    }

    /// Bring what the grid reads up to the marks held.
    fn settle(&mut self) {
        let here = self
            .on
            .as_ref()
            .and_then(|(_, table)| self.all.get(table))
            .cloned()
            .unwrap_or_default();
        self.here = Arc::new(here);
        self.revision += 1;
        self.make_condition();
    }

    fn make_condition(&mut self) {
        self.condition = self.showing.map(|showing| {
            let mut keys: Vec<u64> = self
                .here
                .iter()
                .filter(|(_, marks)| showing.mark().is_none_or(|mark| marks.has(mark)))
                .map(|(key, _)| *key)
                .collect();
            let (Some(row_key), false) = (&self.row_key, keys.is_empty()) else {
                return Arc::from("false");
            };
            keys.sort_unstable();
            let keys: Vec<String> = keys.iter().map(u64::to_string).collect();
            Arc::from(format!("{row_key} IN ({})", keys.join(", ")))
        });
    }

    /// Show the rows `showing` names alone, or with `None` the unmarked beside them.
    pub(crate) fn show(&mut self, showing: Option<Showing>) {
        self.showing = showing;
        self.make_condition();
    }

    /// **Change the marks of `keys`** and save them: put `mark` on or take it
    /// off, or with no mark clear them.
    fn change(&mut self, keys: &[u64], mark: Option<Mark>, on: bool) -> Result<(), String> {
        let (dir, table) = self
            .on
            .clone()
            .ok_or("These rows belong to no saved table, so they cannot be marked.")?;
        // What another window saved since is kept.
        self.read(stamp(&dir));
        self.readable()?;
        let mut all = self.all.clone();
        let rows = all.entry(table.clone()).or_default();
        for key in keys {
            let marks = rows.entry(*key).or_default();
            match mark {
                Some(mark) => marks.put(mark, on),
                None => *marks = Marks::default(),
            }
            if marks.is_empty() {
                rows.remove(key);
            }
        }
        if rows.len() > MOST_MARKED {
            return Err(too_many());
        }
        if rows.is_empty() {
            all.remove(&table);
        }
        write_file(&dir, &all)?;
        self.all = all;
        self.read_at = stamp(&dir);
        self.settle();
        Ok(())
    }
}

/// What marking more rows than a table keeps marks for says.
fn too_many() -> String {
    format!(
        "Up to {} rows of a table can be marked. Filter to fewer rows first.",
        crate::column_header::thousands(MOST_MARKED as u64)
    )
}

/// `1 row`, `12 rows`.
fn rows_words(rows: u64) -> String {
    let s = if rows == 1 { "" } else { "s" };
    format!("{} row{s}", crate::column_header::thousands(rows))
}

/// The keys `sql`'s rows have by `row_key`, read on the session's second connection.
fn keys_of(session: &Session, sql: &str, row_key: &str) -> Result<Vec<u64>, String> {
    let sql = format!("SELECT {row_key} AS {KEY_COLUMN} FROM ({sql})");
    let batches = session
        .region_reader()
        .map_err(|e| e.to_string())?
        .query(&sql)
        .map_err(|e| e.to_string())?;
    Ok(page_keys(&batches))
}

/// The columns of `table`, in order, without the ones that say where
/// a row was read from.
fn columns_of(reader: &RegionReader, table: &str) -> Result<Vec<String>, String> {
    let sql = format!(
        "SELECT column_name::VARCHAR FROM duckdb_columns() WHERE table_name = '{}' \
         ORDER BY column_index",
        table.replace('\'', "''")
    );
    let batches = reader.query(&sql).map_err(|e| e.to_string())?;
    Ok(batches
        .iter()
        .filter_map(|batch| batch.column(0).as_any().downcast_ref::<StringArray>())
        .flat_map(|names| names.iter().flatten())
        .filter(|name| !brightfield_ossie::LINEAGE.contains(name))
        .map(str::to_owned)
        .collect())
}

/// The row keys `batches` carry in [`KEY_COLUMN`], in order; none when they
/// carry no such column.
pub(crate) fn page_keys(batches: &[duckdb::arrow::record_batch::RecordBatch]) -> Vec<u64> {
    batches
        .iter()
        .filter_map(|batch| batch.column_by_name(KEY_COLUMN))
        .filter_map(|column| column.as_any().downcast_ref::<UInt64Array>())
        .flat_map(|keys| (0..keys.len()).map(|at| keys.value(at)))
        .collect()
}

impl ChartDoc {
    /// The marks on the table the grid is on.
    #[must_use]
    pub const fn row_marks(&self) -> &RowMarks {
        &self.row_marks
    }

    /// The keys of `limit` of the rows the grid shows, from row `from`.
    fn shown_keys(&mut self, from: u64, limit: u64) -> Result<Vec<u64>, String> {
        const NO_ROWS: &str = "Open a table in the grid first.";
        if self.grid_preview().is_some() || self.typed_where_page().is_some() {
            return Err(
                "These rows are a preview. Save the Protocol and run it, then mark them."
                    .to_owned(),
            );
        }
        let mark = self.live_dashboard().map_or(0, LiveDashboard::rows_mark);
        let view: RowsView = self.grid_shown_view();
        let row_key = self.row_marks.key_or_why()?;
        let session = self.live_coordinator().ok_or(NO_ROWS)?.session();
        let sql = session
            .step_rows_window_view_sql(mark, from, limit, RowsAudience::Reader, &view)
            .map_err(|e| e.to_string())?;
        keys_of(session, &sql, &row_key)
    }

    /// **Mark the row under the cursor**, or take the mark off when it carries
    /// it, and answer the toast's words.
    ///
    /// # Errors
    ///
    /// Why the row was not marked, in a sentence for the reader.
    pub fn mark_cursor_row(&mut self, mark: Mark) -> Result<String, String> {
        let at = self.grid_cursor.ok_or("Select a cell in the grid first.")?;
        let key = *self
            .shown_keys(at.row, 1)?
            .first()
            .ok_or("Select a cell in the grid first.")?;
        let on = !self
            .row_marks
            .here
            .get(&key)
            .is_some_and(|marks| marks.has(mark));
        self.row_marks.change(&[key], Some(mark), on)?;
        Ok(if on {
            format!("Marked the row {}", mark.word())
        } else {
            format!("The row is no longer {}", mark.word())
        })
    }

    /// **Mark the rows the grid shows**, on screen or not, or with no `mark`
    /// clear their marks, and answer the toast's words.
    ///
    /// # Errors
    ///
    /// Why the rows were not marked, in a sentence for the reader.
    pub fn mark_rows_shown(&mut self, mark: Option<Mark>) -> Result<String, String> {
        let shown = self.grid_drawn().map_or(0, |drawn| drawn.rows);
        if shown == 0 {
            return Err("The grid shows no rows to mark.".to_owned());
        }
        if shown > MOST_MARKED as u64 {
            return Err(match mark {
                Some(_) => too_many(),
                None => format!(
                    "Marks can be taken off up to {} rows at once. Show the marked rows alone, \
                     then take them off.",
                    crate::column_header::thousands(MOST_MARKED as u64)
                ),
            });
        }
        let keys = self.shown_keys(0, shown)?;
        let marked = keys
            .iter()
            .filter(|key| self.row_marks.here.contains_key(key))
            .count();
        if mark.is_none() && marked == 0 {
            self.row_marks.readable()?;
            return Err("The rows shown carry no marks.".to_owned());
        }
        self.row_marks.change(&keys, mark, true)?;
        Ok(match mark {
            Some(mark) => format!("Marked {} {}", rows_words(shown), mark.word()),
            None => format!("Took the marks off {}", rows_words(marked as u64)),
        })
    }

    /// Show the rows `showing` names alone, or with `None` the unmarked beside them, with the cursor off
    /// the rows, since they are others.
    ///
    /// # Errors
    ///
    /// Why the marked rows could not be told from the others.
    pub fn show_marked_rows(&mut self, showing: Option<Showing>) -> Result<(), String> {
        if showing.is_some() {
            self.row_marks.key_or_why()?;
        }
        if self.row_marks.showing != showing {
            self.row_marks.show(showing);
            self.grid_cursor = None;
        }
        Ok(())
    }

    /// Read which columns are the table's own, once for each session and source,
    /// for the rows' keys to be made from.
    pub(crate) fn read_key_columns(&mut self) {
        if self.row_marks.on.is_none() {
            return;
        }
        let Some(live) = self.live_dashboard() else {
            return;
        };
        let Some(source) = live.rows_source() else {
            return;
        };
        let of = (live.serial(), source.to_owned());
        if self.row_marks.key_of.as_ref() == Some(&of) {
            return;
        }
        let own = crate::flat_cast::own_source(live.spec(), source);
        let cast = crate::flat_cast::raw_columns_declared(live.spec());
        let read = live.region_reader().and_then(|reader| {
            let held = columns_of(&reader, source)?;
            let own = columns_of(&reader, &own)?;
            // A name the rows do not hold would fail every read of them.
            let own_held = !own.is_empty() && own.iter().all(|name| held.contains(name));
            let own = if own_held { own } else { held.clone() };
            // A session that casts a column keeps its text beside it, and one
            // that does not holds that text under the column's own name. A
            // file's own column of such a name is an ordinary one.
            Ok(own
                .into_iter()
                .map(|name| {
                    let raw = crate::flat_cast::raw_name(&name);
                    if cast.contains(&raw) && held.contains(&raw) {
                        raw
                    } else {
                        name
                    }
                })
                .collect::<Vec<_>>())
        });
        let (row_key, fault) = match read {
            Ok(columns) if columns.is_empty() => {
                (None, Some("the table has no columns".to_owned()))
            }
            Ok(columns) => (Some(key_sql(&columns).into()), None),
            Err(why) => (None, Some(why)),
        };
        self.row_marks.row_key = row_key;
        self.row_marks.key_fault =
            fault.map(|why| format!("Could not read the table's columns to mark its rows: {why}"));
        if self.row_marks.key_fault.is_some() {
            self.row_marks.showing = None;
        }
        self.row_marks.key_of = Some(of);
        self.row_marks.make_condition();
    }

    /// Keep the count of the table's marked rows up to the marks and the
    /// session: read on a worker, since it reads the whole table, and taken
    /// when it lands.
    pub(crate) fn count_marks(&mut self, ctx: &egui::Context) {
        if let Some(counting) = &self.row_marks.counting {
            let landed = match counting.landed.try_recv() {
                Ok(landed) => Some(landed),
                Err(TryRecvError::Disconnected) => Some(None),
                Err(TryRecvError::Empty) => None,
            };
            if let Some(counts) = landed {
                // A count that failed leaves the file's own.
                let key = counting.key;
                let counts = counts.unwrap_or_else(|| self.row_marks.counts());
                self.row_marks.counted = Some((key, counts));
                self.row_marks.counting = None;
            }
        }
        if self.row_marks.here.is_empty() || self.grid_preview().is_some() {
            return;
        }
        let Some(row_key) = self.row_marks.row_key().cloned() else {
            return;
        };
        let mark = self.live_dashboard().map_or(0, LiveDashboard::rows_mark);
        let revision = self.row_marks.revision;
        let here = Arc::clone(&self.row_marks.here);
        let asked = self
            .row_marks
            .counting
            .as_ref()
            .map(|c| c.key)
            .or(self.row_marks.counted.map(|(key, _)| key));
        // A page with no charts has rows to read, and no chart's mark.
        let no_charts = self.has_no_charts();
        let Some(coordinator) = self.live_coordinator() else {
            return;
        };
        let key = (coordinator.serial(), revision);
        if asked == Some(key) || (coordinator.session().mark_count() == 0 && !no_charts) {
            return;
        }
        let session = coordinator.session();
        let (Ok(rows), Ok(reader)) = (session.region_rows_sql(mark), session.region_reader())
        else {
            return;
        };
        let keys: Vec<String> = here.keys().map(u64::to_string).collect();
        let sql = format!(
            "SELECT {KEY_COLUMN}, count(*) AS n FROM (SELECT {row_key} AS {KEY_COLUMN} FROM ({rows})) \
             WHERE {KEY_COLUMN} IN ({}) GROUP BY ALL",
            keys.join(", ")
        );
        let interrupt = reader.interrupt_handle();
        let (send, landed) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        let worker = std::thread::Builder::new()
            .name("row-marks-count".to_owned())
            .stack_size(crate::window::WORKER_STACK_BYTES)
            .spawn(move || {
                let counts = reader.query(&sql).ok().map(|batches| {
                    let mut counts = Counts::default();
                    for batch in &batches {
                        let keys = batch.column(0).as_any().downcast_ref::<UInt64Array>();
                        let rows = batch.column(1).as_any().downcast_ref::<Int64Array>();
                        let (Some(keys), Some(rows)) = (keys, rows) else {
                            continue;
                        };
                        for at in 0..batch.num_rows() {
                            let marks = here.get(&keys.value(at)).copied().unwrap_or_default();
                            counts.add(marks, u64::try_from(rows.value(at)).unwrap_or(0));
                        }
                    }
                    counts
                });
                // The grid may have moved on and dropped the receiver.
                let _ = send.send(counts);
                ctx.request_repaint();
            });
        if let Ok(worker) = worker {
            self.row_marks.counting = Some(Counting {
                key,
                landed,
                interrupt,
                worker: Some(worker),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marks(of: &[(u64, &[Mark])]) -> TableMarks {
        of.iter()
            .map(|(key, on)| {
                let mut marks = Marks::default();
                for mark in *on {
                    marks.put(*mark, true);
                }
                (*key, marks)
            })
            .collect()
    }

    #[test]
    fn a_rows_key_is_the_same_in_another_time_zone() {
        let conn = duckdb::Connection::open_in_memory().unwrap();
        let key = |zone: &str| -> u64 {
            conn.execute_batch(&format!("SET TimeZone = '{zone}'"))
                .unwrap();
            let sql = format!(
                "SELECT {} FROM (SELECT TIMESTAMPTZ '2026-01-01 00:00:00+00' AS seen, 1 AS n)",
                key_sql(&["seen".to_owned(), "n".to_owned()])
            );
            conn.query_row(&sql, [], |row| row.get(0)).unwrap()
        };
        assert_eq!(key("UTC"), key("Asia/Tokyo"));
    }

    #[test]
    fn the_file_reads_back_as_the_marks_it_was_written_from() {
        let mut all = FileMarks::new();
        all.insert(
            "orders".to_owned(),
            marks(&[(7, &[Mark::Flagged, Mark::Starred]), (3, &[Mark::Selected])]),
        );
        all.insert(
            "odd, \"name\"".to_owned(),
            marks(&[(u64::MAX, &[Mark::Starred])]),
        );
        let text = write_text(&all);
        assert!(text.contains("orders,flagged,7\n"), "{text}");
        assert_eq!(read_text(&text).unwrap(), all);
        assert_eq!(read_text(&text.replace('\n', "\r\n")).unwrap(), all);
    }

    #[test]
    fn a_file_that_is_not_marks_is_refused_and_left_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(MARKS_FILE);
        std::fs::write(&file, "id,name\n1,ann\n").unwrap();
        let mut held = RowMarks::default();
        held.attach(Some((dir.path().to_path_buf(), "orders".to_owned())));
        assert!(held.change(&[1], Some(Mark::Flagged), true).is_err());
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "id,name\n1,ann\n",
            "another file was written over"
        );
    }

    #[test]
    fn two_windows_on_one_protocol_keep_each_others_marks() {
        let dir = tempfile::tempdir().unwrap();
        let on = || Some((dir.path().to_path_buf(), "orders".to_owned()));
        let (mut one, mut two) = (RowMarks::default(), RowMarks::default());
        one.attach(on());
        two.attach(on());
        one.change(&[1], Some(Mark::Flagged), true).unwrap();
        two.change(&[2], Some(Mark::Starred), true).unwrap();
        one.attach(on());
        assert_eq!(
            **one.here(),
            marks(&[(1, &[Mark::Flagged]), (2, &[Mark::Starred])])
        );
    }

    #[test]
    fn the_last_mark_taken_off_takes_the_file_away() {
        let dir = tempfile::tempdir().unwrap();
        let mut held = RowMarks::default();
        held.attach(Some((dir.path().to_path_buf(), "orders".to_owned())));
        held.change(&[1, 2], Some(Mark::Flagged), true).unwrap();
        assert_eq!(held.counts().of(Some(Mark::Flagged)), 2);
        held.change(&[1], Some(Mark::Flagged), false).unwrap();
        assert!(dir.path().join(MARKS_FILE).is_file());
        held.change(&[2], None, true).unwrap();
        assert!(!dir.path().join(MARKS_FILE).exists());
    }

    #[test]
    fn showing_a_mark_no_row_carries_keeps_no_row() {
        let mut held = RowMarks::default();
        held.show(Some(Showing::Only(Mark::Starred)));
        assert_eq!(held.condition(), Some("false"));
        held.show(None);
        assert_eq!(held.condition(), None);
    }
}
