//! Column profiles: the columns of a table as the inspector and the grid's header band read them,
//! the worker read behind each, and the profile of the rows the grid's `where` keeps.

use crate::column_profiles::{ColumnProfiles, ProfileRead};
use crate::filter_profiles::{FilterAsk, FilterProfileStatus, FilterRead};
use crate::inspector::InspectedTable;

use super::MeridianApp;

/// What a read of a step's table's columns says outside a Protocol made from
/// a data file, whose preview has no file to read.
pub(super) const PREVIEW_REQUIRES_DATA_FILE: &str =
    "Brightfield reads the columns of a step's table in a Protocol made from a data file.";

/// How a profile of a table is asked for.
#[derive(Clone, Copy)]
enum ProfileAsk {
    /// Say where it stands, and start nothing.
    Peek,
    /// Start its read when none is kept or under way.
    Read {
        /// Whether the inspector is asking, so the read stops when the canvas
        /// leaves the table.
        for_inspector: bool,
    },
}

impl MeridianApp {
    /// **The columns of `table`, profiled**: the file's own table's from its
    /// profile, and any other's once it has been read.
    ///
    /// A table a later step makes is profiled on a worker the first time it is
    /// asked about, and kept against its content hash and the steps it is made
    /// through ([`crate::column_profiles::ProfileKey`]); `None` until the read
    /// has an answer, and for a table whose columns could not be read.
    pub fn column_facts_for(&mut self, table: &str) -> Option<&[crate::one_step::ColumnFacts]> {
        let model = &self.protocol.doc.model;
        if model
            .source()
            .is_some_and(|source| source.name.eq_ignore_ascii_case(table))
        {
            return Some(self.protocol.doc.model.columns());
        }
        match self.column_profile_for(
            table,
            ProfileAsk::Read {
                for_inspector: false,
            },
        ) {
            ProfileRead::Read(columns) => self.charts.column_profiles.kept(&columns),
            ProfileRead::Reading | ProfileRead::Failed(_) => None,
        }
    }

    /// The columns of `table` if a profile of it is already kept, without starting a read.
    pub(super) fn peek_column_profile(
        &mut self,
        table: &str,
    ) -> Option<std::rc::Rc<[crate::one_step::ColumnFacts]>> {
        match self.column_profile_for(table, ProfileAsk::Peek) {
            ProfileRead::Read(columns) => Some(columns),
            ProfileRead::Reading | ProfileRead::Failed(_) => None,
        }
    }

    /// Build a [`crate::column_profiles::ProfileKey`] for a displayed graph
    /// node labelled `table`, resolving the exact step through
    /// [`crate::generated::find_step_for_label`] with `model.is_typed` so an
    /// unsaved replacing `manage-ddl` step does not shadow an earlier step's
    /// node label across the Grid, Inspector, Outline, and parked sessions.
    pub(super) fn profile_key_for(
        &self,
        table: &str,
        hash: Option<&str>,
        source: &crate::typed_sql::TypedSource,
    ) -> crate::column_profiles::ProfileKey {
        let model = &self.protocol.doc.model;
        if let Some(step) = model.generated().and_then(|g| {
            crate::generated::find_step_for_label(&g.steps, &table.to_lowercase(), |s| {
                model.is_typed(&s.name)
            })
        }) {
            return ColumnProfiles::key_for_step(&step.name, table, hash, source);
        }
        ColumnProfiles::key(table, hash, source)
    }

    /// Where the profile of `table` stands, starting its read under `ask`
    /// unless a profile is kept for it or a read of it is under way. See [`Self::column_facts_for`].
    fn column_profile_for(&mut self, table: &str, ask: ProfileAsk) -> ProfileRead {
        let Some(source) = self.typed_source(None) else {
            return ProfileRead::Failed(PREVIEW_REQUIRES_DATA_FILE.to_string());
        };
        let model = &self.protocol.doc.model;
        let hash = model
            .node_of_step_table(table)
            .and_then(|node| model.content_hash_of(node));
        let key = self.profile_key_for(table, hash, &source);
        match ask {
            // Until the inspector draws the table, nothing is read, and what
            // it will draw first is the reading line.
            ProfileAsk::Peek => self
                .charts
                .column_profiles
                .peek(&key)
                .unwrap_or(ProfileRead::Reading),
            ProfileAsk::Read { for_inspector } => {
                // Return a standing profile without re-running model-table copy checks on each
                // frame, keeping stored columns visible during an in-flight run while still
                // letting fresh asks retry a passing refusal.
                if let Some(standing) = self.charts.column_profiles.read_cached(&key, for_inspector)
                {
                    return standing;
                }
                match self.ensure_model_copies_for_table(table) {
                    super::operation_host::ModelCopiesStatus::Ready => {}
                    super::operation_host::ModelCopiesStatus::Waiting => {
                        return ProfileRead::Reading;
                    }
                    super::operation_host::ModelCopiesStatus::Failed(err) => {
                        return ProfileRead::Failed(err);
                    }
                }
                // Re-read `typed_source` in case `ensure_model_copies_for_table` just wrote or
                // refreshed a model table's grid copy on disk.
                let Some(source) = self.typed_source(None) else {
                    return ProfileRead::Failed(PREVIEW_REQUIRES_DATA_FILE.to_string());
                };
                let model = &self.protocol.doc.model;
                let hash = model
                    .node_of_step_table(table)
                    .and_then(|node| model.content_hash_of(node));
                let key = self.profile_key_for(table, hash, &source);
                self.charts.column_profiles.read(
                    key,
                    &source,
                    &self.charts.doc.preview_hooks().beside_the_grid(),
                    for_inspector,
                )
            }
        }
    }

    /// **Measure the grid's columns over the rows the grid shows**, so the
    /// header band's and the Columns tab's counts, ranges and histograms
    /// describe those rows while something narrows them: the grid's `where`,
    /// a brush on a chart, or a value or range chosen in the column explorer
    /// ([`crate::app::ChartDoc::rows_condition`]).
    ///
    /// The rows are profiled on a worker over a connection kept warm between
    /// reads ([`crate::filter_profiles`]): the data file is loaded once, and
    /// each condition is run over the loaded table. After a move to another
    /// node, the file loaded is the copy of that node's rows the grid reads,
    /// under the casts its session read it through ([`Self::moved_source`]).
    /// Each column the explorer filters is profiled once more, over the rows
    /// every condition but its own keeps, and takes that profile's place in
    /// what the Columns tab lists, so its other values stay to compare.
    ///
    /// An ask made while a pointer button is down waits out the drag; one
    /// made with none down is read at once. An answer is kept against the
    /// condition and the file, so returning to a condition already read reads
    /// nothing, and with no condition the band describes the whole table
    /// again at once.
    ///
    /// A read that cannot be made (a file over the preview's size, a
    /// condition DuckDB refuses, a read that runs out of time) leaves the
    /// band on the whole table's figures, and is not read again until the
    /// condition or the file changes.
    ///
    /// With `drawn` false neither the header band nor the Columns tab is on
    /// screen, so no read is started and one under way is stopped; the
    /// answers kept stay, and the frame that draws either again asks.
    pub(super) fn follow_grid_condition(&mut self, ctx: &egui::Context, drawn: bool) {
        // A session put back, or rebuilt, is brought up to what the explorer
        // holds before the condition is read off it.
        self.charts.doc.publish_explorer_filter();
        if !drawn {
            self.charts.grid_rows_profiles.rest();
            return;
        }
        let Some(condition) = self.charts.doc.rows_condition() else {
            self.explorer.filter_status = FilterProfileStatus::Current;
            self.explorer.shown = None;
            self.charts.doc.clear_grid_rows_facts();
            // A condition kept again after this is a fresh ask, and a read
            // of the one cleared stops rather than holding the preview gate.
            self.charts.grid_rows_profiles.rest();
            return;
        };
        if self.charts.doc.column_facts().is_empty() {
            self.explorer.filter_status = FilterProfileStatus::Current;
            return;
        }
        // The rows the grid reads: the file's own table under the window's
        // casts, or after a move the copy of the moved-to node's rows under
        // the casts its session read them through. A model table's or a
        // join's grid is opened from the snapshot of its rows, so it is that
        // file's own table.
        let source = if self.has_moved() {
            self.moved_source()
        } else {
            self.typed_source(None)
        };
        // A chart's session may read the file uncast, and the condition is
        // written for the columns as that session holds them.
        let source = source.map(|mut source| {
            if let Some(live) = self.charts.doc.live_dashboard() {
                let cast = crate::flat_cast::raw_columns_declared(live.spec());
                source
                    .casts
                    .retain(|(column, _)| cast.contains(&crate::flat_cast::raw_name(column)));
            }
            source
        });
        let Some(source) = source else {
            self.explorer.filter_status = FilterProfileStatus::LimitFallback;
            self.explorer.shown = None;
            self.charts.doc.clear_grid_rows_facts();
            self.charts.grid_rows_profiles.rest();
            return;
        };
        let excluding = self.charts.doc.rows_conditions_excluding();
        let filter = self.charts.doc.explorer_filter();
        let ask = FilterAsk {
            condition: condition.clone(),
            own: excluding
                .iter()
                .filter_map(|(column, other)| {
                    Some((
                        column.clone(),
                        filter.sql_path_of(column).to_vec(),
                        other.clone()?,
                    ))
                })
                .collect(),
        };
        let hooks = self.charts.doc.preview_hooks().beside_the_grid();
        let immediate = !ctx.input(|i| i.pointer.any_down());
        let request = crate::filter_profiles::FilterRequest {
            source_key: ColumnProfiles::root_key(&source),
            ask,
            source: &source,
            file_limit: self.charts.doc.preview_file_limit,
            hooks: &hooks,
            immediate,
            now: std::time::Instant::now(),
            wake: Some(ctx),
        };
        match self.charts.grid_rows_profiles.read(request) {
            FilterRead::Read(answer) => {
                self.explorer.filter_status = FilterProfileStatus::Current;
                let fresh = !self
                    .explorer
                    .shown
                    .as_ref()
                    .is_some_and(|shown| shown.of(&answer, &excluding));
                if self.charts.doc.grid_band_condition() != Some(condition.as_str()) || fresh {
                    self.charts
                        .doc
                        .set_grid_rows_profile(condition, std::sync::Arc::clone(&answer.rows));
                }
                if fresh {
                    self.explorer.shown =
                        Some(super::explorer_rail::ShownRows::new(&answer, excluding));
                }
            }
            FilterRead::Reading => self.explorer.filter_status = FilterProfileStatus::Loading,
            FilterRead::Refused(_) => {
                self.explorer.filter_status = FilterProfileStatus::LimitFallback;
                self.explorer.shown = None;
                self.charts.doc.clear_grid_rows_facts();
            }
        }
    }

    /// Whether the grid's band is waiting on a read of the rows its `where`
    /// keeps.
    #[doc(hidden)]
    #[must_use]
    pub const fn grid_rows_profile_under_way(&self) -> bool {
        self.charts.grid_rows_profiles.is_reading()
    }

    /// How many reads of the rows a filter keeps the window has started.
    #[doc(hidden)]
    #[must_use]
    pub const fn filter_profiles_started(&self) -> usize {
        self.charts.grid_rows_profiles.started()
    }

    /// How many reads of the rows a filter keeps were stopped before their
    /// answer was kept.
    #[doc(hidden)]
    #[must_use]
    pub const fn filter_profiles_discarded(&self) -> usize {
        self.charts.grid_rows_profiles.discarded()
    }

    /// Whether the inspector is describing a step's table whose columns it
    /// has not yet had: it draws the reading line in their place.
    #[doc(hidden)]
    #[must_use]
    pub fn inspector_awaits_columns(&self) -> bool {
        self.charts
            .inspector_inspected
            .get()
            .is_some_and(|inspected| inspected.columns == ProfileRead::Reading)
    }

    /// Whether a column profile is being read.
    #[doc(hidden)]
    #[must_use]
    pub const fn column_profile_under_way(&self) -> bool {
        self.charts.column_profiles.is_reading()
    }

    /// How many column profiles the window has started reading.
    #[doc(hidden)]
    #[must_use]
    pub const fn column_profiles_started(&self) -> usize {
        self.charts.column_profiles.started()
    }

    /// What a selected column of `table` belongs to: the step that makes it,
    /// that step's kind and its state, read from the Protocol's model.
    #[must_use]
    pub fn column_table_for(&self, table: &str) -> Option<crate::inspector::ColumnTable> {
        let model = &self.protocol.doc.model;
        let node = model.node_of_step_table(table)?;
        model.column_table(node)
    }

    /// The table the inspector describes this frame, when the canvas holds
    /// one a step after the load makes: what makes it, and its columns as far
    /// as they have been read. The file's own table is described by its
    /// tiles, so it is not among them.
    ///
    /// The columns are read only once the inspector has drawn the table
    /// (`asked`), and a read the inspector started is stopped once the canvas
    /// no longer holds a table to describe, so the grid's own reads of the
    /// table in view do not wait behind it.
    pub(super) fn inspected_table(&mut self, asked: bool) -> Option<InspectedTable> {
        let model = &self.protocol.doc.model;
        let table = self
            .protocol
            .doc
            .canvas_holds
            .node()
            .filter(|node| model.table() != Some(*node) && model.is_viewable(node))
            .and_then(|node| model.column_table(node));
        let Some(table) = table else {
            self.charts.column_profiles.stop_the_inspectors();
            return None;
        };
        let ask = if asked {
            ProfileAsk::Read {
                for_inspector: true,
            }
        } else {
            ProfileAsk::Peek
        };
        let columns = self.column_profile_for(&table.table, ask);
        Some(InspectedTable { table, columns })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::{Boot, Mode};

    /// A passing refusal held for a table stays shown on a repeat inspector ask,
    /// while a fresh ask (by name via `for_inspector: false`) falls through
    /// `read_cached` and starts a new profile read.
    #[test]
    fn column_profile_for_retries_passing_refusal_on_fresh_ask() {
        let dir = tempfile::tempdir().expect("temp dir");
        let csv = dir.path().join("items.csv");
        std::fs::write(&csv, "k,v\n1,10\n2,20\n").expect("write csv");
        let boot = Boot::data_file(&csv.to_string_lossy()).expect("open csv");
        let mut app = MeridianApp::headless(boot, Mode::Light);

        let source = app.typed_source(None).expect("typed source");
        let key = app.profile_key_for("items", None, &source);
        app.charts
            .column_profiles
            .seed_passing_for_test(key, "took too long", true);

        // Repeat inspector ask keeps showing the passing refusal without starting a read.
        assert_eq!(
            app.column_profile_for(
                "items",
                ProfileAsk::Read {
                    for_inspector: true,
                },
            ),
            ProfileRead::Failed("took too long".to_string())
        );
        assert_eq!(app.column_profiles_started(), 0);

        // Fresh ask by name (`for_inspector: false`) starts a new profile read.
        assert_eq!(
            app.column_profile_for(
                "items",
                ProfileAsk::Read {
                    for_inspector: false,
                },
            ),
            ProfileRead::Reading
        );
        assert_eq!(app.column_profiles_started(), 1);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let columns = loop {
            match app.column_profile_for(
                "items",
                ProfileAsk::Read {
                    for_inspector: false,
                },
            ) {
                ProfileRead::Read(cols) => break cols,
                ProfileRead::Reading => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "retry read never settled"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                ProfileRead::Failed(err) => panic!("retry read failed: {err}"),
            }
        };
        assert_eq!(columns.len(), 2);
    }
}
