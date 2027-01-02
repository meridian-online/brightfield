//! The Protocol a data file opens as: one SQL step, one table, and the
//! columns the rails draw.
//!
//! Opening a CSV or a Parquet used to fill one of the window's two documents
//! and leave the other empty, so the navigator, Steps and inspector rails
//! reported that nothing existed while a dashboard of the file's own columns
//! was drawn beside them. This module is the missing half: the **spec** that
//! says what was opened, in the shape `arc` already accepts for a local read —
//! a `sql:` step whose model creates the table, `depends_on:` naming the file
//! and `produces:` naming the table.
//!
//! # What is written and what is not
//!
//! Brightfield writes the spec and no run record. Until the reader takes the
//! ledger strip's Run control the step is *not run* and says so; the table the
//! charts read is materialised by the chart document's own engine exactly as
//! it was before this module existed. This module writes text: it opens no
//! database and executes no SQL. The model file is a declaration, and what
//! reads it back is [`crate::protocol::load_protocol_str`], which derives the
//! lineage graph from its text.
//!
//! **Once the folder holds steps arc appended, Save stops writing the
//! manifest.** A Save that records a grid view adds a generated step through
//! `arc operation record`, and the manifest is then arc's to extend: Save and
//! Run leave the manifest, the load's model, and the steps and models arc
//! appended, as they are (writing the load's model back when it is missing),
//! and refuse a folder whose manifest of several steps is not this
//! file's, saying why (see [`OneStepProtocol::save_to`]).
//!
//! A run is `arc`'s, started by [`crate::run`] over the spec [`OneStepProtocol::save_to`]
//! wrote, and it leaves its record under this Protocol's directory where
//! `arc run` leaves one. [`OneStepProtocol::inputs_with_last_run`] is what
//! reads that record back onto the declaration — when the file opens, and
//! again when a run taken in the window finishes.
//!
//! # Where the Protocol's directory is, and why
//!
//! **The data file's own directory**, with the file named relative to it.
//!
//! The other option was open: the pinned loader takes a `depends_on:` entry as
//! an opaque string — `arc::spec::Manifest::from_yaml_str` does not touch the
//! filesystem — and the runner resolves it with `dir.join(entry)`, which
//! honours an absolute path by discarding the base. Measured against `arc
//! 0.1.0` (the pinned rev): a protocol directory holding only `arcform.yaml`
//! and `models/load.sql`, with `depends_on:` naming a CSV two directories
//! away by absolute path, runs and reports that file as an external source
//! feeding the step. So the Protocol's directory is not *forced* to be the
//! file's.
//!
//! It is the file's anyway, for two reasons that are about the product rather
//! than the loader. The navigator rail draws the file asset's label, and that
//! label is whatever string the spec spells the path as: an absolute path is
//! unreadable in a 248-point rail and is different on every machine, which
//! makes it unphotographable — a committed baseline of the rails would encode
//! the checkout it was recorded in. And a Protocol saved beside its data is
//! one `arc run` away from being real, where one saved elsewhere carries an
//! absolute path that breaks the moment either end moves.
//!
//! **A new open no longer writes one of these beside the analyst's data.**
//! Opening a lone file makes a Protocol of one source in the Protocols folder
//! ([`crate::data_file::open_any`]), and the grid opens on that Protocol's
//! copy of the table, inside its folder, so the data file this type is built
//! over, and the directory it saves into, are the Protocol's own. A Protocol
//! an earlier Brightfield saved beside its CSV still opens and saves through
//! this type where it is.
//!
//! # Why the file is spelled `./name`
//!
//! [`brightfield_protocol::graph`] reads a `depends_on:` entry with no path
//! separator as a *relation* name, not a file — so a bare `readings.csv` would
//! raise a second, spurious table node beside the file the SQL already
//! consumes. The `./` prefix is what makes the entry path-like, and the SQL
//! spells the file the same way so both resolve to one node.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use brightfield_engine::semantic::TypeSourceSpec;
use brightfield_engine::{ColumnProfile, LoadOptions};
use brightfield_protocol::graph::AssetId;

use crate::dashboard::{ChosenBy, Dashboard};
use crate::data_file::FLAT_EXTENSIONS;
use crate::protocol::{load_protocol_str, ProtocolInputs};

/// The one step's name — what the Steps pane lists and what `produced by`
/// names in the inspector.
pub const STEP_NAME: &str = "load";

/// Where the step's model is written, relative to the Protocol's directory.
///
/// `models/` is `arc`'s own convention for a `sql:` step's file. The other
/// half of the pair — the manifest's own filename — is not spelled here:
/// [`brightfield_protocol::MANIFEST_FILENAME`] re-exports the loader's
/// constant, so a bump that renamed it cannot leave this writing to a name the
/// loader has stopped looking for.
pub const MODEL_PATH: &str = "models/load.sql";

/// What the rails know about one column of the opened table.
///
/// One value per column of the file, in the file's own order — including the
/// columns the dashboard declined, because a column with no picture is still a
/// column of the table and the navigator rail lists the table's columns rather
/// than the dashboard's tiles.
//
// No `Eq`: [`ColumnFacts::moments`] carries `f64` fields, which have no total
// equality. A grep over `HashSet`, `BTreeSet` and the map constructors under
// `crates/` turns this type up in neither a key position nor a set element, so
// dropping the derive costs no call site.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnFacts {
    /// The column's name, as the table spells it.
    pub column: String,
    /// The whole semantic label the tile was chosen from, when a trusted label
    /// decided it — `representation.numeric.decimal_number`. `None` when the
    /// DuckDB type decided instead, which is what a session with no FineType
    /// bundle behind it gets.
    pub label: Option<String>,
    /// What the 248-point navigator rail draws beside the column name: the
    /// **leaf** of [`Self::label`] (`decimal_number`), or the storage type when
    /// there is no label. The whole of it is the inspector's to show.
    pub leaf: String,
    /// The DuckDB type name the profile carried.
    pub storage: String,
    /// The chart kind the generator gave this column, or `None` for a column
    /// it declined.
    pub tile: Option<String>,
    /// Why that kind, or — for a declined column — why none.
    pub because: String,
    /// The other half of a coordinate pair, when **this entry's own tile** is
    /// the joint point map: a point map is a single tile over two columns, and
    /// each of the two names the other here. `None` for a column drawn on its
    /// own — including a coordinate column's own histogram entry, whose
    /// [`Self::because`] is that histogram's reason and not the pair's.
    pub paired: Option<String>,
    /// Whether this column is one half of a coordinate pair, **whichever tile
    /// this entry's own facts came from**.
    ///
    /// Independent of [`Self::paired`], which narrows to the map's own entry:
    /// this stays `true` on the pair's own histogram entries too, so
    /// [`crate::column_header::glyph_for`] can draw the coordinate glyph on a
    /// coordinate column's own row without depending on where the joint tile
    /// falls in [`crate::dashboard::Dashboard::tiles`] — a position this
    /// module's own per-column lookup used to search by, and searching is what
    /// let the joint tile answer for a row it does not draw.
    pub coordinate: bool,
    /// Rows in the table (null and non-null alike), measured by the engine
    /// when the file was profiled.
    pub rows: u64,
    /// How many of them are null.
    pub nulls: u64,
    /// How many of the non-null values fail the column's FineType type, as
    /// [`crate::receipt::invalid_values`] counts them. Zero for a column whose
    /// values nothing checked.
    pub invalid: u64,
    /// The column's minimum, rendered by DuckDB. `None` for a type it does not
    /// carry one for.
    pub min: Option<String>,
    /// The column's maximum. See [`Self::min`].
    pub max: Option<String>,
    /// The mean, the median, the deviation, the exact distinct count and the
    /// counted shape of a numeric column — what the grid pane's column header
    /// band states and draws. `None` for a column the engine defines no moment
    /// over: see [`ColumnMoments`](brightfield_engine::ColumnMoments).
    pub moments: Option<brightfield_engine::ColumnMoments>,
    /// Distinct non-null values in the column, as reported by the profiler
    /// (clamped to non-null rows on display).
    pub distinct: u64,
    /// Whether [`Self::distinct`] came from an approximate estimator.
    pub distinct_approximate: bool,
    /// Exact counts for the leading categorical/text values, ordered descending
    /// by count (up to 10), used by compact categorical headers.
    pub top_values: Vec<brightfield_engine::TopValue>,
    /// Temporal quantiles and 24-bin distribution for date/time/timestamp
    /// columns, used by compact and full temporal headers.
    pub temporal: Option<brightfield_engine::profile::TemporalQuantiles>,
    /// The catalogue's display title for [`Self::label`] (`Email Address`),
    /// which the compact header band names the type by. `None` for a column
    /// opened with no catalogue, or whose label it has no title for.
    pub title: Option<String>,
    /// The catalogue's icon for [`Self::label`], when its entry names one.
    pub icon: Option<String>,
    /// How the column's values are shown: the grid prints each cell by it and names its unit in
    /// the header. [`crate::representation::Representation::default`] for an unlabelled column.
    pub representation: crate::representation::Representation,
    /// Path of identifier segments when this fact describes a profiled leaf
    /// field inside a `STRUCT` column (e.g. `["category", "name"]`). Empty for
    /// top-level table columns.
    pub struct_path: Vec<String>,
}

impl ColumnFacts {
    /// Whether this fact describes a leaf field extracted from a `STRUCT`
    /// column rather than a top-level table column.
    #[must_use]
    pub fn is_struct_field(&self) -> bool {
        !self.struct_path.is_empty()
    }

    /// The header text the grid draws for the column: its name, then a space and its unit where
    /// the representation names one (`revenue £`).
    #[must_use]
    pub fn header_name(&self) -> String {
        header_name(&self.column, self.representation.grid_unit().as_deref())
    }

    /// The label if there is one, else the storage type — what the inspector
    /// shows on its `finetype` row.
    #[must_use]
    pub fn full_type(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.storage)
    }
}

/// The spec a data file opened as: its text, its model, where it belongs on
/// disk, and the columns of the table it produces.
#[derive(Clone, Debug)]
pub struct OneStepProtocol {
    /// The Protocol's name, which is also the table's — the file's stem, as a
    /// SQL identifier.
    pub name: String,
    /// The data file, as the caller named it.
    pub data: PathBuf,
    /// The directory the spec belongs in: the data file's own.
    pub dir: PathBuf,
    /// How the spec spells the file — `./california_housing.parquet`. The one
    /// string both `depends_on:` and the model use, so the graph resolves them
    /// to one node.
    pub spelled: String,
    /// The `arcform.yaml` text.
    pub manifest: String,
    /// The `models/load.sql` text.
    pub model: String,
    /// One entry per column of the table, in the table's own order — what the
    /// navigator rail lists.
    pub columns: Vec<ColumnFacts>,
    /// One entry per **tile**, in the order the dashboard laid them out and
    /// therefore the order the composition places its plots — what a click on
    /// plot *n* names. Not [`Self::columns`] filtered: see the private
    /// `tiles_in_plot_order` for the point map that separates them.
    pub tiles: Vec<ColumnFacts>,
    /// The profile the engine took of the table, which [`Self::columns`] and
    /// the dashboard were both read from — kept whole, because a column put on
    /// a chart's channel ([`crate::shelf_edit::put_column`]) is checked against
    /// it, and the coordinate pair that decides map or dot plot is found in it.
    /// Kept rather than profiled again, so the pair the shelf finds is the one
    /// the generator drew the map from.
    pub profiles: Vec<ColumnProfile>,
    /// The columns the window's session casts as it reads the file, each with the SQL that casts
    /// it, so a read of the file outside the session, such as a typed statement's preview, reads
    /// the columns as the session does. Empty for a file read as it is.
    pub casts: Vec<(String, String)>,
    /// Which of a model's rows the file is the grid copy of, when it was opened from the model
    /// pane: a table's or a join's. Each keeps its chart apart from the Protocol's own panel
    /// ([`Self::chart_file`]). `None` for a file opened as itself.
    pub model_grid: Option<ModelGrid>,
    /// Whether the file is the copy of a table the last run made in a Protocol Brightfield did
    /// not make, opened from that Protocol's graph. The folder's manifest is its author's: it is
    /// read through arc ([`crate::protocol::load_protocol_through_arc`]), Save leaves it as it
    /// stands ([`Self::save_to`]), and a step is added to it by arc's recording
    /// (`a_trusted_hand_written_protocol_takes_a_new_step_through_arc` in
    /// `tests/open_hand_written.rs`).
    pub through_arc: bool,
    /// Where FineType's semantic answers came from when the opening file was profiled. Carried into
    /// ran step table sessions so opened step tables preserve the same FineType labels.
    pub type_source: Option<TypeSourceSpec>,
    /// DuckDB extension directory passed alongside [`Self::type_source`].
    pub extension_directory: Option<PathBuf>,
}

/// Which of a model's rows a grid opened from the model pane copies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelGrid {
    /// One of the model's tables.
    Table,
    /// One of the model's joins, whose rows no manifest step makes.
    Join,
}

impl OneStepProtocol {
    /// **The file a Save of this Protocol's chart writes**, and an open reads
    /// back first: the dashboard for its name under `dashboards/`, or, for rows
    /// opened from the model, the table's own file under `dashboards/tables/` or
    /// the join's under `dashboards/joins/`. For the table the file opened as,
    /// that is the very file the folder reader passes over, so it is never read
    /// as a second node.
    #[must_use]
    pub fn chart_file(&self) -> PathBuf {
        use brightfield_model::panel_capture::{
            dashboard_file, join_dashboard_file, table_dashboard_file,
        };
        match self.model_grid {
            Some(ModelGrid::Join) => join_dashboard_file(&self.dir, &self.name),
            Some(ModelGrid::Table) => table_dashboard_file(&self.dir, &self.name),
            None => dashboard_file(&self.dir, &self.name),
        }
    }

    /// **Where a Protocol saved before `dashboards/` kept the same chart**:
    /// under `panels/`, by the same match [`Self::chart_file`] makes. An open
    /// reads it when [`Self::chart_file`] is not there; a Save never writes it.
    #[must_use]
    pub fn older_chart_file(&self) -> PathBuf {
        use brightfield_model::panel_capture::{join_panel_file, panel_file, table_panel_file};
        match self.model_grid {
            Some(ModelGrid::Join) => join_panel_file(&self.dir, &self.name),
            Some(ModelGrid::Table) => table_panel_file(&self.dir, &self.name),
            None => panel_file(&self.dir, &self.name),
        }
    }

    /// Whether the file is the grid copy of a model's joined rows.
    #[must_use]
    pub fn is_join(&self) -> bool {
        self.model_grid == Some(ModelGrid::Join)
    }

    /// The Protocol for `path`, over the columns the engine profiled and the
    /// dashboard the generator chose from them.
    #[must_use]
    pub fn of(path: &Path, columns: &[ColumnProfile], dashboard: &Dashboard) -> Self {
        let name = table_name(path);
        let file_name = path.file_name().map_or_else(
            || path.to_string_lossy().into_owned(),
            |n| n.to_string_lossy().into_owned(),
        );
        let spelled = format!("./{file_name}");
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        Self {
            model: model_sql(&name, &spelled, reader_for(path)),
            manifest: manifest_yaml(&name, &spelled),
            columns: facts(columns, dashboard),
            tiles: tiles_in_plot_order(columns, dashboard),
            profiles: columns.to_vec(),
            casts: dashboard.casts().to_vec(),
            name,
            data: path.to_path_buf(),
            dir,
            spelled,
            model_grid: None,
            through_arc: false,
            type_source: LoadOptions::packaged().type_source,
            extension_directory: None,
        }
    }

    /// Take each labelled column's title and icon from `catalogue`, in the
    /// columns the rail lists and the tiles the composition draws alike.
    pub fn name_types(&mut self, catalogue: &brightfield_engine::semantic::SchemaCatalogue) {
        for facts in self.columns.iter_mut().chain(self.tiles.iter_mut()) {
            if let Some(label) = facts.label.as_deref() {
                facts.title = catalogue.title(label).map(str::to_string);
                facts.icon = catalogue.icon(label).map(str::to_string);
            }
        }
    }

    /// The lineage graph, the steps sheet and the columns, as the protocol
    /// document's inputs.
    ///
    /// Derived from the spec's own text through the same loader a manifest read
    /// off disk goes through, so the document a freshly opened file produces
    /// and the document its saved spec would produce are the same by
    /// construction rather than by two spellings agreeing.
    ///
    /// # Errors
    ///
    /// Whatever the loader refuses — which for a spec this module wrote is a
    /// build-time defect rather than a user's circumstance, so the caller
    /// surfaces it rather than swallowing it.
    pub fn inputs(&self) -> Result<ProtocolInputs, String> {
        let mut inputs = load_protocol_str(&self.manifest, &[(MODEL_PATH, &self.model)])?;
        inputs.hold_table(self.table_id());
        inputs.columns.clone_from(&self.columns);
        inputs.tiles.clone_from(&self.tiles);
        inputs.source = Some(self.clone());
        Ok(inputs)
    }

    /// [`Self::inputs`], with the newest run of this Protocol recorded under
    /// its directory taken on — the document a data file opens as.
    ///
    /// **Both routes to a run's outcome go through this**: opening the file,
    /// which is what a relaunch does, and the window reloading the document
    /// when a run it started finishes. So the strip a reader sees after taking
    /// Run and the strip the next launch draws are one function's answer over
    /// one directory, not two readings kept in step.
    ///
    /// A record is taken on where
    /// [`ProtocolInputs::adopt_run`] accepts it — the same Protocol's name
    /// and the same steps — and the newest such record wins; a directory without
    /// one leaves the declaration as [`Self::inputs`] built it.
    ///
    /// **A folder holding steps arc generated after the load is taken whole**:
    /// the manifest on disk is read with its models, so the Steps sheet lists
    /// every step and a record of the run of all of them is accepted, where
    /// this one-step declaration would refuse it as a run of other steps. See
    /// [`crate::generated::generated_protocol_in`] for the shape.
    ///
    /// # Errors
    ///
    /// As [`Self::inputs`], and a folder of generated steps one of which does
    /// not match arc's template, named in the message. A record that will not
    /// read is not an error: it is reported and passed over.
    pub fn inputs_with_last_run(&self) -> Result<ProtocolInputs, String> {
        self.inputs_with_typed(&[])
    }

    /// [`Self::inputs_with_last_run`], with `typed`, the statements kept from
    /// the palette and not yet saved, laid out as steps after the folder's
    /// own, in the order given.
    ///
    /// Each is a `sql:` step of the manifest the graph is built from, at
    /// `models/typed/<name>.sql`, a path no file is written at: the graph is
    /// handed `crate::typed_sql::lineage_model` for it, as for each recorded
    /// SQL step, so its node and its table stand on what it reads. The steps
    /// are added to [`ProtocolInputs::generated`] (made from this Protocol when
    /// the folder has not got one) so a grid over a typed step's table previews it,
    /// and named in [`ProtocolInputs::typed`] so the spine marks them not
    /// recorded and a run's record is compared with the steps less them.
    ///
    /// # Errors
    ///
    /// As [`Self::inputs_with_last_run`].
    pub fn inputs_with_typed(
        &self,
        typed: &[crate::typed_sql::TypedStep],
    ) -> Result<ProtocolInputs, String> {
        let (mut inputs, disk_sql) = self.folder_inputs_with_sql(typed)?;
        // By the name the folder's manifest declares, which a run records: this file's own name,
        // unless it is the grid copy in an own-files Protocol named otherwise.
        let protocol = inputs.protocol.clone();
        inputs.adopt_newest_run(&self.dir, &protocol);
        inputs.mark_stale_edits(&disk_sql);
        inputs.step_files = disk_sql;
        Ok(inputs)
    }

    /// The declaration the folder holds now, with `typed` after its steps:
    /// [`Self::inputs`], or, when the folder's manifest holds steps arc
    /// generated after **this file's own load**, that manifest read with its
    /// models, carrying this Protocol's columns and source as
    /// [`Self::inputs`] does.
    ///
    /// A manifest whose load is another data file's (two files share a
    /// folder, and the other was Saved with steps) is not this Protocol's, and
    /// this file opens as its one step. A manifest of this file whose
    /// generated steps will not read opens as the one step too, with
    /// [`ProtocolInputs::folder_refused`] saying which step and why.
    fn folder_inputs_with_sql(
        &self,
        typed: &[crate::typed_sql::TypedStep],
    ) -> Result<(ProtocolInputs, BTreeMap<String, String>), String> {
        use crate::generated::{GeneratedProtocol, StepEffect};
        if self.through_arc {
            return self.inputs_through_arc(typed);
        }
        let (manifest, mut sources, mut generated, folder_refused) = self.declared()?;
        let disk_sql: BTreeMap<String, String> = sources
            .iter()
            .filter_map(|(name, res)| res.as_ref().ok().map(|sql| (name.clone(), sql.clone())))
            .collect();
        // A SQL step arc recorded stands on what it reads, as a typed one's
        // does below, whatever DuckDB syntax its statement is in: the graph is
        // handed its lineage model rather than the model on disk. So does a
        // step arc generated for an operation whose model is several
        // statements, which reads the tables its header lists.
        for step in generated.iter().flat_map(|g| &g.steps) {
            if matches!(step.effect, StepEffect::Sql | StepEffect::Generated(_)) {
                let produced = crate::generated::step_produced_table(step)
                    .unwrap_or_else(|| step.name.clone());
                sources.insert(
                    step.name.clone(),
                    Ok(crate::typed_sql::lineage_model_of(&produced, &step.reads)),
                );
            }
        }
        if !typed.is_empty() {
            let steps = &mut generated
                .get_or_insert_with(|| GeneratedProtocol {
                    data: self.data.clone(),
                    dir: self.dir.clone(),
                    root_table: self.name.clone(),
                    steps: Vec::new(),
                    load_extensions: Vec::new(),
                    extension_pins: manifest.extensions.clone(),
                })
                .steps;
            for step in typed {
                steps.push(step.as_generated());
            }
        }
        let mut inputs = crate::protocol::load_manifest_with_typed(&manifest, &sources, typed)?;
        // Spelled against the manifest's name, as the graph spells the table: this file's own
        // name, unless it is the grid copy in an own-files Protocol named otherwise.
        inputs.hold_table(format!(
            "asset.{}.{}",
            manifest.name,
            self.name.to_lowercase()
        ));
        let mut chart_files = crate::chart_files::chart_files_in(&self.dir, Some(&self.name));
        // If this table's own saved dashboard also layers marks from another
        // table, attach those edges onto its already-held dashboard node
        // without creating a second node.
        if let Ok(text) = std::fs::read_to_string(self.chart_file()) {
            let reads = crate::protocol_panels::protocol_tables(&text);
            if !reads.is_empty() {
                chart_files.push(brightfield_protocol::chart_file::ChartFile {
                    kind: brightfield_protocol::chart_file::ChartFileKind::Dashboard,
                    name: self.name.to_lowercase(),
                    reads,
                    names: crate::dashboard_file::chart_names(&text),
                });
            }
        }
        inputs.add_chart_files(&chart_files);
        inputs.attach_report_node(&self.dir);
        inputs.columns.clone_from(&self.columns);
        inputs.tiles.clone_from(&self.tiles);
        inputs.source = Some(self.clone());
        inputs.generated = generated;
        inputs.folder_refused = folder_refused;
        inputs.typed = typed.iter().map(|t| (t.name.clone(), t.rows)).collect();
        Ok((inputs, disk_sql))
    }

    /// [`Self::folder_inputs_with_sql`] for the copy of a table in a Protocol Brightfield did not
    /// make ([`Self::through_arc`]): the folder's manifest as arc reads it, with `typed` after
    /// its steps, holding this file's table, columns and source.
    ///
    /// The steps arc recorded from this table's grid are its generated steps
    /// ([`crate::generated::generated_protocol_of_hand_written_table`]), so each is previewed
    /// and read back as in a Protocol Brightfield made. Every other step is its author's, and
    /// is drawn from arc's reading alone.
    ///
    /// # Errors
    ///
    /// arc's words when it refuses the folder's manifest.
    fn inputs_through_arc(
        &self,
        typed: &[crate::typed_sql::TypedStep],
    ) -> Result<(ProtocolInputs, BTreeMap<String, String>), String> {
        use crate::generated::GeneratedProtocol;
        let mut inputs = crate::protocol::load_protocol_through_arc_with_typed(
            &self.dir,
            crate::run::reading_duckdb().as_deref(),
            typed,
        )?;
        let manifest = arc::spec::Manifest::load(&self.dir).map_err(|e| e.to_string())?;
        let mut generated =
            crate::generated::generated_protocol_of_hand_written_table(&manifest, &self.dir, self);
        if !typed.is_empty() {
            let steps = &mut generated
                .get_or_insert_with(|| GeneratedProtocol {
                    data: self.data.clone(),
                    dir: self.dir.clone(),
                    root_table: self.name.clone(),
                    steps: Vec::new(),
                    load_extensions: Vec::new(),
                    extension_pins: manifest.extensions.clone(),
                })
                .steps;
            steps.extend(typed.iter().map(crate::typed_sql::TypedStep::as_generated));
        }
        let table_id = format!("asset.{}.{}", manifest.name, self.name.to_lowercase());
        if crate::protocol::has_chart_reading_in(&inputs.graph_full, &table_id) {
            inputs.hold_node(table_id);
        } else {
            inputs.hold_table(table_id);
        }
        inputs.columns.clone_from(&self.columns);
        inputs.tiles.clone_from(&self.tiles);
        inputs.source = Some(self.clone());
        inputs.generated = generated;
        // Each step's file is compared with what the run ran, as it is with no table held.
        let sources = brightfield_protocol::graph::load_model_sources(&manifest, &self.dir);
        Ok((inputs, brightfield_protocol::cte::manifest_sql(&sources)))
    }

    /// The manifest the folder declares for this file, its models' text by
    /// step name, its generated steps, and why the folder's steps were not
    /// taken, when they were not: the folder's manifest when it holds steps arc
    /// generated after this file's own load, and this Protocol's one step
    /// otherwise.
    fn declared(&self) -> Result<Declared, String> {
        let one_step = |refused: Option<String>| -> Result<Declared, String> {
            let manifest = brightfield_protocol::parse_manifest_str(&self.manifest)
                .map_err(|e| format!("protocol parse error: {e}"))?;
            let sources =
                crate::protocol::embedded_sources(&manifest, &[(MODEL_PATH, &self.model)])?;
            Ok((manifest, sources, None, refused))
        };
        let path = Self::manifest_path_in(&self.dir);
        let Ok(text) = std::fs::read_to_string(&path) else {
            return one_step(None);
        };
        let generated = match crate::generated::generated_protocol_for(&text, &self.dir, self) {
            Ok(Some(generated)) => generated,
            Ok(None) => match self.recorded_in_own_folder(&text) {
                Ok(Some(generated)) => generated,
                Ok(None) => return one_step(None),
                Err(e) => return one_step(Some(e)),
            },
            Err(e) => return one_step(Some(e)),
        };
        let manifest = brightfield_protocol::parse_manifest_str(&text)
            .map_err(|e| format!("protocol parse error: {e}"))?;
        let sources = brightfield_protocol::graph::load_model_sources(&manifest, &self.dir);
        Ok((manifest, sources, Some(generated), None))
    }

    /// The steps recorded after the steps it was made with in the own-files Protocol this file
    /// is the grid copy of one table of, read from its manifest `text`: `Ok(None)` when this
    /// file's folder is not one, or its table is not this file's. A Protocol with nothing
    /// recorded yet answers its made-with steps and no recorded one, so its manifest is read
    /// whole and its runs are taken on.
    ///
    /// Such a folder's manifest loads the analyst's files where they are and makes this file's
    /// table in a silver step, so it is not the one-step shape
    /// [`crate::generated::generated_protocol_for`] reads; without this, a Save that recorded a
    /// view into it would be taken back on as the bare load, and a run of its steps refused as a
    /// run of other steps. A folder of several tables answers the recorded steps whose chain starts
    /// at this file's table ([`crate::generated::generated_protocol_of_folder_table`]).
    fn recorded_in_own_folder(
        &self,
        text: &str,
    ) -> Result<Option<crate::generated::GeneratedProtocol>, String> {
        // A copy of a model's joined rows in a folder Protocol: no step starts at the join, and
        // the folder's manifest is still the Protocol a Run runs, so it is read whole, with its
        // runs, and no step after it. Asked before the tables are, because a join can be named
        // as one of the folder's tables is, and must not take that table's steps.
        if self.is_join() && crate::own_files::own_protocol_dir(&self.dir).is_some() {
            let extension_pins = brightfield_protocol::parse_manifest_str(text)
                .map(|m| m.extensions)
                .unwrap_or_default();
            return Ok(Some(crate::generated::GeneratedProtocol {
                data: self.data.clone(),
                dir: self.dir.clone(),
                root_table: self.name.clone(),
                steps: Vec::new(),
                load_extensions: Vec::new(),
                extension_pins,
            }));
        }
        if let Some(made_with) = crate::own_files::folder_table_steps(&self.dir, &self.name) {
            return Ok(crate::generated::generated_protocol_of_folder_table(
                text, &self.dir, self, &made_with,
            ));
        }
        // A derived step table opened directly from a multi-table Protocol's model spine (such as
        // a saved `join-tables` step) still belongs to the folder's manifest, with any later steps
        // chained after it.
        if self.model_grid == Some(ModelGrid::Table) {
            if let Some(made_with) = crate::own_files::folder_made_with_steps(&self.dir) {
                return Ok(crate::generated::generated_protocol_of_folder_table(
                    text, &self.dir, self, &made_with,
                ));
            }
        }
        let Some((table, made_with)) = crate::own_files::one_source_steps(&self.dir) else {
            return Ok(None);
        };
        crate::generated::generated_protocol_of_one_source(
            text, &self.dir, self, &table, &made_with,
        )
    }

    /// The asset id of the table this Protocol produces — the outline row the
    /// columns are listed under.
    ///
    /// Spelled the way [`brightfield_protocol::graph::build_graph_from_reading`] spells a
    /// relation node, because that is the id the outline carries and a second
    /// derivation of it here would be a second thing to keep in step.
    #[must_use]
    pub fn table_id(&self) -> AssetId {
        format!(
            "asset.{}.{}",
            protocol_name(&self.name),
            self.name.to_lowercase()
        )
    }

    /// Where [`Self::save_to`] would write the manifest for `dir`.
    #[must_use]
    pub fn manifest_path_in(dir: &Path) -> PathBuf {
        dir.join(brightfield_protocol::MANIFEST_FILENAME)
    }

    /// Write the spec into `dir`: the manifest and its one model.
    ///
    /// **Both files are gated before either is written**, and they need two
    /// gates because the pinned loader reads one of them. The manifest's bytes
    /// go through `arc`'s own validator — the gate `arc run` loads with — which
    /// does not open the model: `Manifest::from_yaml_str` touches no
    /// filesystem, so a `sql:` step naming a model that is malformed, or
    /// absent, is a manifest it accepts. The model is gated by [`Self::inputs`] instead,
    /// which parses it exactly as the rails do and degrades a statement it
    /// cannot read to an issue-badged chip; a spec that would draw one is
    /// refused here rather than written. Either refusal leaves the directory
    /// untouched.
    ///
    /// **The copy of a table in a Protocol Brightfield did not make is left to arc**
    /// ([`Self::through_arc`]): its manifest is answered as it stands, and a Save records the
    /// pending work into it through arc.
    ///
    /// **The two files are written only while they are this module's**: when
    /// the folder has no manifest, or its manifest still holds one step. A
    /// manifest of more steps whose load is this file's own and whose later
    /// steps arc generated is left as it is, and so is its load's model, which
    /// is written back only when it is missing. Any other manifest of more
    /// steps is refused in words naming why: a hand-written Protocol whose
    /// first step loads no data file, another data file's Protocol, a load
    /// through a model brightfield did not write, or steps it did not
    /// generate (see the private `writes_beside`). A manifest that is there
    /// and will not load is refused before anything is written, rather than
    /// written over or passed by.
    ///
    /// # Errors
    ///
    /// If the loader refuses the manifest, if the model does not parse into a
    /// clean graph, if the folder's own manifest is there and will not load or
    /// is another Protocol's, or if the directory or either file cannot be
    /// written. Each carries the reason.
    pub fn save_to(&self, dir: &Path) -> Result<PathBuf, String> {
        // A table of a Protocol Brightfield did not make: the manifest is its author's, and a
        // step is added to it by arc's recording alone.
        if self.through_arc {
            return Ok(Self::manifest_path_in(dir));
        }
        brightfield_protocol::parse_manifest_str(&self.manifest)
            .map_err(|e| format!("the spec brightfield wrote will not load: {e}"))?;
        let degrades = self.inputs()?.degrade_report();
        if !degrades.is_empty() {
            return Err(format!(
                "the model brightfield wrote does not derive a clean graph: {}",
                degrades.join("; ")
            ));
        }
        let manifest = Self::manifest_path_in(dir);
        let writes = self.writes_beside(&manifest, dir)?;
        if writes == SaveWrites::Nothing {
            return Ok(manifest);
        }
        let model = dir.join(MODEL_PATH);
        let models_dir = model
            .parent()
            .ok_or_else(|| format!("{}: has no parent directory", model.display()))?;
        std::fs::create_dir_all(models_dir)
            .map_err(|e| format!("{}: {e}", models_dir.display()))?;
        std::fs::write(&model, &self.model).map_err(|e| format!("{}: {e}", model.display()))?;
        if writes == SaveWrites::Both {
            let made = !manifest.exists();
            std::fs::write(&manifest, &self.manifest)
                .map_err(|e| format!("{}: {e}", manifest.display()))?;
            // A folder this save made a Protocol of is one Brightfield made, so it runs without
            // the restriction a Protocol from elsewhere opens under (`crate::trust`).
            if made {
                if let Err(e) = crate::trust::Store::current().trust(dir) {
                    eprintln!(
                        "warning: {}: not recorded as a Protocol Brightfield made: {e}",
                        dir.display()
                    );
                }
            }
        }
        Ok(manifest)
    }
}

/// A manifest, its `sql:` steps' model text by step name, the steps after the
/// load, and why the folder's steps were not taken, when they were not.
type Declared = (
    brightfield_protocol::Manifest,
    std::collections::BTreeMap<String, Result<String, String>>,
    Option<crate::generated::GeneratedProtocol>,
    Option<String>,
);

/// The manifest step for a kept `check:` step: a `check:` step at
/// `checks/<name>.sql`, a path no file is written at until Save.
pub(crate) fn check_manifest_step(
    name: &str,
    risk: &str,
    severity: crate::generated::CheckSeverity,
) -> Result<brightfield_protocol::Step, String> {
    let mut step = serde_yaml::Mapping::new();
    step.insert("name".into(), name.into());
    step.insert("check".into(), format!("checks/{name}.sql").into());
    step.insert("risk".into(), risk.into());
    if severity == crate::generated::CheckSeverity::Warn {
        step.insert("severity".into(), "warn".into());
    }
    serde_yaml::from_value(serde_yaml::Value::Mapping(step))
        .map_err(|e| format!("the check step {name:?} will not make a manifest step: {e}"))
}

/// The manifest step for a kept `op:` operator step: carries `op:`, `with:`,
/// and any `description:` so the lineage graph derives real typed reads,
/// writes, and remote sources before Save writes `arcform.yaml`.
pub(crate) fn operator_manifest_step(
    name: &str,
    operator: &crate::typed_sql::OperatorStep,
) -> Result<brightfield_protocol::Step, String> {
    let mut step = serde_yaml::Mapping::new();
    step.insert("name".into(), name.into());
    step.insert("op".into(), operator.op_ref.as_str().into());
    let with_yaml = serde_yaml::to_value(&operator.with)
        .map_err(|e| format!("the operator step {name:?} has an invalid with: block: {e}"))?;
    step.insert("with".into(), with_yaml);
    if let Some(desc) = operator
        .description
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
    {
        step.insert("description".into(), desc.into());
    }
    serde_yaml::from_value(serde_yaml::Value::Mapping(step))
        .map_err(|e| format!("the operator step {name:?} will not make a manifest step: {e}"))
}

/// The manifest step for a step made from typed SQL: a `sql:` step whose
/// model is at `models/typed/<name>.sql`, a path no file is written at, since
/// the graph is handed the model's text. Built through YAML because arc's
/// `Step` has no other way to be made with its other fields at their defaults.
pub(crate) fn typed_manifest_step(name: &str) -> Result<brightfield_protocol::Step, String> {
    let mut step = serde_yaml::Mapping::new();
    step.insert("name".into(), name.into());
    step.insert("sql".into(), format!("models/typed/{name}.sql").into());
    serde_yaml::from_value(serde_yaml::Value::Mapping(step))
        .map_err(|e| format!("the typed step {name:?} will not make a manifest step: {e}"))
}

/// What [`OneStepProtocol::save_to`] writes into a folder that holds a
/// manifest it may write beside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SaveWrites {
    /// The manifest and the load's model: the folder has no manifest yet.
    Both,
    /// Nothing: the manifest holds this file's own load (alone or followed by
    /// steps arc generated), and the load's model on disk is the one
    /// brightfield writes. Leaving an existing valid manifest untouched
    /// preserves any comments or formatting already in it.
    Nothing,
    /// The load's model alone: as [`Self::Nothing`], with the model missing
    /// from the folder, so it is written back for the manifest to load.
    LoadModel,
}

impl OneStepProtocol {
    /// What [`Self::save_to`] may write for the manifest at `path` in `dir`.
    ///
    /// A manifest is this file's when its first step is brightfield's load of
    /// this file — the file named by its one `depends_on:` entry, its model at
    /// [`MODEL_PATH`] and that model making this file's table — and any steps
    /// after it are ones arc generated. An existing one-step or multi-step
    /// manifest matching that check is left as written (keeping user comments),
    /// returning [`SaveWrites::Nothing`] when the model is on disk or
    /// [`SaveWrites::LoadModel`] when the model needs writing back.
    /// **A load model missing from the folder is written back** when the
    /// manifest names this file at [`MODEL_PATH`] and any later steps read as
    /// generated over the model brightfield would write: the manifest still
    /// says what the model was, and writing it is what makes the folder run
    /// again. That is decided before anything is written, so a folder refused
    /// for any other reason is left untouched.
    ///
    /// # Errors
    ///
    /// Each worded by its cause, naming the manifest: it cannot be read or
    /// will not load (writing over it would erase what it holds, and leaving it
    /// would answer a Save over a folder `arc run` refuses); its first step
    /// loads no data file, so it is a hand-written Protocol; its first step
    /// loads another data file, so it is that file's Protocol; its load is this
    /// file's through a model brightfield did not write, at another path or
    /// changed so it no longer makes this file's table; the steps after the
    /// load are not ones arc generated; or a generated step will not read, in
    /// the words naming the step.
    fn writes_beside(&self, path: &Path, dir: &Path) -> Result<SaveWrites, String> {
        if !path.exists() {
            return Ok(SaveWrites::Both);
        }
        let at = path.display();
        let refuse = |e: &dyn std::fmt::Display| {
            format!("the manifest at {at} will not load: {e}; not overwriting it")
        };
        let text = std::fs::read_to_string(path).map_err(|e| refuse(&e))?;
        let manifest = brightfield_protocol::parse_manifest_str(&text).map_err(|e| refuse(&e))?;
        let same_file = |d: &Path| match (d.canonicalize(), self.data.canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
        // top level: a one-step Protocol has exactly one top-level SQL load step and no blocks.
        if manifest.top_level_steps().len() == 1 && !manifest.top_level_steps()[0].is_block() {
            // top level: inspects the lone top-level step checked above.
            let load = &manifest.top_level_steps()[0];
            let same_load = data_file_of_load(load, dir)
                .as_deref()
                .is_some_and(same_file)
                && load
                    .sql
                    .as_deref()
                    .is_some_and(|p| Path::new(p) == Path::new(MODEL_PATH));
            if same_load {
                let model = dir.join(MODEL_PATH);
                if !model.exists() {
                    return Ok(SaveWrites::LoadModel);
                }
                let makes_ours = std::fs::read_to_string(&model)
                    .ok()
                    .and_then(|m| crate::generated::load_table(&m))
                    .is_some_and(|t| t.eq_ignore_ascii_case(&self.name));
                if makes_ours {
                    return Ok(SaveWrites::Nothing);
                }
            }
            return Ok(SaveWrites::Both);
        }
        // top level: checks whether a multi-step manifest begins with Brightfield's own load step.
        let top = manifest.top_level_steps();
        let Some(load) = top.first().filter(|_| top.len() > 1) else {
            return Ok(SaveWrites::Both);
        };
        match data_file_of_load(load, dir) {
            None => {
                return Err(format!(
                    "the manifest at {at} is a hand-written Protocol: its first step does not \
                     load a data file; not overwriting it"
                ));
            }
            Some(other) if !same_file(&other) => {
                return Err(format!(
                    "the manifest at {at} is another data file's Protocol: its first step \
                     loads {}, not {}; not overwriting it",
                    other.display(),
                    self.spelled
                ));
            }
            Some(_) => {}
        }
        match load.sql.as_deref().map(Path::new) {
            Some(model) if model == Path::new(MODEL_PATH) => {}
            other => {
                return Err(format!(
                    "the manifest at {at} loads {} through {}, a model brightfield did not \
                     write (it writes {MODEL_PATH}); not overwriting it",
                    self.spelled,
                    other.map_or_else(|| "no model".to_string(), |m| m.display().to_string())
                ));
            }
        }
        let model = dir.join(MODEL_PATH);
        let missing = !model.exists();
        if !missing {
            let makes_ours = std::fs::read_to_string(&model)
                .ok()
                .and_then(|m| crate::generated::load_table(&m))
                .is_some_and(|t| t.eq_ignore_ascii_case(&self.name));
            if !makes_ours {
                return Err(format!(
                    "the load model {} has been changed and no longer makes the table {}, so \
                     it is not the one brightfield writes; not overwriting it",
                    model.display(),
                    self.name
                ));
            }
        }
        let read = if missing {
            crate::generated::generated_protocol_with_load(&text, dir, self, &self.model)
        } else {
            crate::generated::generated_protocol_for(&text, dir, self)
        };
        match read {
            Ok(Some(_)) if missing => Ok(SaveWrites::LoadModel),
            Ok(Some(_)) => Ok(SaveWrites::Nothing),
            Ok(None) => Err(format!(
                "the manifest at {at} holds steps after the load that brightfield did not \
                 generate; not overwriting it"
            )),
            Err(e) => Err(format!(
                "the manifest at {at} will not read: {e}; not overwriting it"
            )),
        }
    }
}

/// The data file a **one-step Protocol** reads, resolved against `dir` — or
/// `None` when `text` is not one.
///
/// The predicate is a shape, not a marker: exactly one step, that step is a
/// `sql:` step, exactly one `depends_on:` entry, and that entry resolves
/// against `dir` to a file on disk whose extension this build opens. A marker
/// comment would be narrower and would also be a lie about what is being
/// recognised — the shape is what makes the file openable, and a hand-written
/// spec of the same shape is as openable as one brightfield wrote.
///
/// What the caller does with the answer is open **the data file**, not the
/// manifest: the graph the rails then draw is the one brightfield derives from
/// the file it just profiled, not a lineage graph recovered from a declaration.
#[must_use]
pub fn data_file_named_by(text: &str, dir: &Path) -> Option<PathBuf> {
    if !brightfield_protocol::is_protocol_manifest(text) {
        return None;
    }
    let manifest = brightfield_protocol::parse_manifest_str(text).ok()?;
    // top level: a one-step Protocol is recognised only when the manifest has a single non-block step.
    let [step] = manifest.top_level_steps() else {
        return None;
    };
    if step.is_block() {
        return None;
    }
    data_file_of_load(step, dir)
}

/// The data file `step` loads, when it is a `sql:` step with exactly one
/// `depends_on:` entry that resolves against `dir` to a file this build opens.
/// [`data_file_named_by`] asks it of a lone step; the reader of a folder that
/// holds generated steps after the load asks it of the first.
pub(crate) fn data_file_of_load(step: &brightfield_protocol::Step, dir: &Path) -> Option<PathBuf> {
    step.sql.as_ref()?;
    let [dep] = step.depends_on.as_slice() else {
        return None;
    };
    let path = dir.join(dep);
    let openable = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .is_some_and(|e| FLAT_EXTENSIONS.contains(&e.as_str()));
    (openable && path.is_file()).then_some(path)
}

// ---------------------------------------------------------------------------
// The bytes
// ---------------------------------------------------------------------------

/// The DuckDB reader for `path`'s extension — the same dispatch
/// [`FLAT_EXTENSIONS`] enumerates, with `tsv` riding the CSV reader.
fn reader_for(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("parquet") => "read_parquet",
        _ => "read_csv",
    }
}

/// `path`'s stem as a SQL identifier that needs no quoting: a character
/// outside `[A-Za-z0-9_]` becomes `_`, and a name that would start with a digit
/// (or is empty) is prefixed. `a_file_stem_becomes_an_unquoted_identifier`
/// holds both halves.
///
/// Unquoted on purpose. The name is written into the model's `CREATE OR
/// REPLACE TABLE` target, into `produces:`, and read back out of the SQL by
/// [`brightfield_protocol::graph`] — so it crosses a parser twice, and a name
/// that survives both without quoting is a name neither can spell differently.
pub(crate) fn table_name(path: &Path) -> String {
    let stem = path
        .file_stem()
        .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    stem_name(&stem)
}

/// The name [`table_name`] gives a file whose stem is `stem`.
pub(crate) fn stem_name(stem: &str) -> String {
    let mut out: String = stem
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert_str(0, "t_");
    }
    out
}

/// Normalise `name` to an arcform Protocol name (`[a-z][a-z0-9_]*`).
pub(crate) fn protocol_name(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if !out.starts_with(|c: char| c.is_ascii_lowercase()) {
        out.insert_str(0, "p_");
    }
    out
}

/// The `arcform.yaml` a data file opens as.
///
/// Single-quoted scalars for the path, for the reason
/// [`crate::data_file`]'s emitter gives: a single-quoted YAML scalar
/// interprets a doubled quote and leaves the rest of its bytes alone, so a
/// path full of punctuation survives verbatim. `accept` has already refused a
/// path carrying a control character, which is the byte single-quoting cannot
/// carry — YAML folds a line break inside a quoted scalar to a space.
fn manifest_yaml(name: &str, spelled: &str) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "name: {}", protocol_name(name));
    let _ = writeln!(out, "engine: duckdb");
    let _ = writeln!(out, "steps:");
    let _ = writeln!(out, "  - name: {STEP_NAME}");
    let _ = writeln!(out, "    sql: {MODEL_PATH}");
    let _ = writeln!(out, "    depends_on:");
    let _ = writeln!(out, "      - {}", yaml_quoted(spelled));
    let _ = writeln!(out, "    produces:");
    let _ = writeln!(out, "      - {}", name.to_lowercase());
    out
}

/// The one model: the table, created from the file.
///
/// The path is a **SQL** single-quoted literal here and a **YAML** one in the
/// manifest, and the two languages are escaped separately because they are two
/// languages that happen to agree on the doubling rule. `data_file::accept`
/// admits an apostrophe in a file name — it is not glob syntax and not a
/// control character — so `it's.csv` reaches here, and an unescaped literal
/// would be `read_csv('./it's.csv')`: an unterminated string that the graph
/// derivation cannot parse and DuckDB would refuse. It is escaped rather than
/// refused at `accept` because an apostrophe in a file name is ordinary and
/// the escape is exact, where the glob characters `accept` does refuse have no
/// escape this build is willing to rely on.
fn model_sql(name: &str, spelled: &str, reader: &str) -> String {
    format!(
        "CREATE OR REPLACE TABLE {name} AS SELECT * FROM {reader}({});\n",
        sql_quoted(spelled)
    )
}

/// `value` as a SQL single-quoted string literal, with an embedded quote
/// doubled — the one escape a standard SQL string has, and the one DuckDB
/// reads.
fn sql_quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// `value` as a YAML single-quoted scalar.
fn yaml_quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

// ---------------------------------------------------------------------------
// The columns
// ---------------------------------------------------------------------------

/// Every column of the profiled table, paired with what the generator did with
/// it.
///
/// The walk is over the **profile**, not over the dashboard's tiles, so a
/// column the generator declined is still listed — with the reason in
/// [`ColumnFacts::because`] and no tile.
///
/// A column can be drawn by a tile that is not *of* it: a point map is one
/// tile over two columns, whose [`Tile::column`](crate::dashboard::Tile::column)
/// is the longitude and whose
/// [`Tile::paired_column`](crate::dashboard::Tile::paired_column) is the
/// latitude. Both are looked up here, so the latitude row reads as drawn
/// rather than declined.
/// `both_halves_of_a_coordinate_pair_are_drawn_and_share_one_plot` holds that
/// for the rail.
///
/// That is also why the tile list the chart document is handed is built
/// separately, by `tiles_in_plot_order`: two column rows can share one plot,
/// and a **plot-order** entry wants the opposite of what this function
/// answers — a coordinate column's own histogram entry wants its own reason
/// and no pairing, not the map's — which is a different question, about the
/// *tile*, not the *column*, and [`tiles_in_plot_order`] answers it directly
/// through [`build_facts`] rather than through [`facts_for`].
pub(crate) fn facts(columns: &[ColumnProfile], dashboard: &Dashboard) -> Vec<ColumnFacts> {
    let mut out = Vec::with_capacity(columns.len());
    for col in columns {
        out.push(facts_for(col, dashboard));
        for leaf in &col.struct_fields {
            out.push(facts_for(leaf, dashboard));
        }
    }
    out
}

/// One column's facts, at the **column** level: the facts of whichever tile
/// draws this column, mapped or not.
///
/// One forward search over [`Dashboard::tiles`]: a tile whose own
/// [`Tile::column`](crate::dashboard::Tile::column) is this profile's name,
/// or — failing that — whose [`Tile::paired_column`](crate::dashboard::Tile::paired_column)
/// is. For an ordinary column those two conditions name at most one tile
/// between them; for a coordinate pair's two columns, both conditions can
/// meet the *same* joint map (its own `column()` is one half, its
/// `paired_column()` the other), and a single forward search answers with
/// that map for both halves alike — which is the rail's own question, *is
/// this column drawn, and if it is one half of a pair, who is the other
/// half*, not *which tile does this row draw*. The second question belongs to
/// [`tiles_in_plot_order`], which does not call this: it already holds the
/// exact tile each of its entries is of and hands that straight to
/// [`build_facts`], so a coordinate column's own histogram entry there reports
/// that histogram's reason regardless of where the map falls in
/// [`Dashboard::tiles`]. A version of this function that preferred a column's
/// own tile over the map read correctly at the *tile* level and wrongly at
/// the *column* level, narrowing [`ColumnFacts::paired`] to the map's own
/// entry and leaving [`OneStepProtocol::columns`]'s own readers — the rail —
/// reading a field that no longer carried the meaning they read it for.
fn facts_for(profile: &ColumnProfile, dashboard: &Dashboard) -> ColumnFacts {
    let tile = dashboard
        .tiles()
        .iter()
        .find(|t| t.column() == profile.name || t.paired_column() == Some(profile.name.as_str()));
    build_facts(profile, tile, dashboard)
}

/// Whether `profile` is one half of a coordinate pair, over the **whole**
/// tile list rather than over whichever tile [`facts_for`] settled on for this
/// entry's [`ColumnFacts::because`].
///
/// A dashboard draws at most one joint tile — [`crate::dashboard::coordinate_pair`]
/// finds at most one pair — so this is a membership test, not a search: where
/// that tile stands in [`Dashboard::tiles`] is not the question, whether one
/// is there naming `profile` as its own column or as its pair is.
/// [`ColumnFacts::coordinate`] is this, kept apart from
/// [`ColumnFacts::paired`] so the degree glyph survives on a coordinate
/// column's own histogram row even though that row's own tile carries no
/// pairing of its own to report.
fn is_coordinate(profile: &ColumnProfile, dashboard: &Dashboard) -> bool {
    dashboard.tiles().iter().any(|t| {
        matches!(t.chosen_by(), ChosenBy::CoordinatePair { .. })
            && (t.column() == profile.name || t.paired_column() == Some(profile.name.as_str()))
    })
}

fn usable_label(profile: &ColumnProfile) -> Option<String> {
    profile
        .semantic
        .is_usable()
        .then(|| profile.semantic.label())
        .flatten()
        .map(str::to_string)
}

/// The label, the reason and the pairing `tile` gives `profile` — the match
/// [`facts_for`] used to run inline, now shared with `tiles_in_plot_order`,
/// which already holds the exact tile a plot-order entry is of and has no
/// searching left to do.
fn label_because_paired(
    profile: &ColumnProfile,
    tile: Option<&crate::dashboard::Tile>,
    dashboard: &Dashboard,
) -> (Option<String>, String, Option<String>) {
    match tile.map(crate::dashboard::Tile::chosen_by) {
        Some(ChosenBy::Meaning { label, role }) => (
            Some(label.clone()),
            format!("the semantic type {label}, read as {role:?}"),
            None,
        ),
        Some(ChosenBy::Storage { type_name }) => {
            (None, format!("the storage type {type_name}"), None)
        }
        Some(ChosenBy::CoordinatePair { latitude, rule }) => {
            // The tile is of the longitude and paired with the latitude, so
            // which of the two this row is decides which name it reports as
            // the other half.
            let tile = tile.expect("the arm matched on this tile's own chosen_by");
            let other = if profile.name == *latitude {
                tile.column().to_string()
            } else {
                latitude.clone()
            };
            let because = format!("a coordinate pair with {other}, found by its {rule}");
            // The label is this column's own, not the pair's: a pair found by
            // its labels has `geography.coordinate.longitude` on one side and
            // `…latitude` on the other, and the rail draws each row its own.
            (usable_label(profile), because, Some(other))
        }
        None => (
            usable_label(profile),
            dashboard
                .omitted()
                .iter()
                .find(|o| o.column == profile.name)
                .map_or_else(
                    || "no tile".to_string(),
                    |o| format!("no tile: {}", o.because),
                ),
            None,
        ),
    }
}

/// The [`ColumnFacts`] `tile` gives `profile`, or the declined facts when
/// `tile` is `None`.
fn build_facts(
    profile: &ColumnProfile,
    tile: Option<&crate::dashboard::Tile>,
    dashboard: &Dashboard,
) -> ColumnFacts {
    let (label, because, paired) = label_because_paired(profile, tile, dashboard);
    let leaf = label.as_deref().map_or_else(
        || profile.type_name.clone(),
        |l| l.rsplit('.').next().unwrap_or(l).to_string(),
    );
    ColumnFacts {
        column: profile.name.clone(),
        label,
        leaf,
        storage: profile.type_name.clone(),
        tile: tile.map(|t| t.kind().as_str().to_string()),
        because,
        paired,
        coordinate: is_coordinate(profile, dashboard),
        rows: profile.non_null.saturating_add(profile.nulls),
        nulls: profile.nulls,
        invalid: crate::receipt::invalid_values(profile),
        min: profile.min.clone(),
        max: profile.max.clone(),
        moments: profile.moments.clone(),
        distinct: profile.distinct,
        distinct_approximate: profile.distinct_approximate,
        top_values: profile.top_values.clone(),
        temporal: profile.temporal.clone(),
        title: None,
        icon: None,
        representation: dashboard.representation(&profile.name),
        struct_path: profile.struct_path.clone(),
    }
}

/// The [`ColumnFacts`] of `profile`, a column of a table the dashboard does
/// not draw: a table a later step makes. It has no tile, so its reason says
/// so, and it is shown as an unlabelled column is.
#[must_use]
pub fn facts_of_column(profile: &ColumnProfile) -> ColumnFacts {
    let label = usable_label(profile);
    let leaf = label.as_deref().map_or_else(
        || profile.type_name.clone(),
        |l| l.rsplit('.').next().unwrap_or(l).to_string(),
    );
    ColumnFacts {
        column: profile.name.clone(),
        label,
        leaf,
        storage: profile.type_name.clone(),
        tile: None,
        because: "no tile: the dashboard draws the table the file opened as".to_string(),
        paired: None,
        coordinate: false,
        rows: profile.non_null.saturating_add(profile.nulls),
        nulls: profile.nulls,
        invalid: crate::receipt::invalid_values(profile),
        min: profile.min.clone(),
        max: profile.max.clone(),
        moments: profile.moments.clone(),
        distinct: profile.distinct,
        distinct_approximate: profile.distinct_approximate,
        top_values: profile.top_values.clone(),
        temporal: profile.temporal.clone(),
        title: None,
        icon: None,
        representation: crate::representation::Representation::default(),
        struct_path: profile.struct_path.clone(),
    }
}

/// `name` followed by a space and `unit`, where there is a unit.
#[must_use]
pub fn header_name(name: &str, unit: Option<&str>) -> String {
    unit.map_or_else(|| name.to_owned(), |unit| format!("{name} {unit}"))
}

/// The columns the composition's **plots** draw, in the composition's own plot
/// order — one entry per tile.
///
/// Not the column list filtered to the ones that earned a tile, and the
/// difference is a point map: it is one tile over two columns, so filtering the
/// columns yields two entries where the composition places one plot and every
/// click after it names the column next door. Walking the tiles cannot drift
/// that way, because the tiles are what `Dashboard::to_spec` lays out and
/// therefore what the composition places.
///
/// Each entry is [`build_facts`] of the tile's own
/// [`Tile::column`](crate::dashboard::Tile::column) **against that exact
/// tile** — for a point map the longitude, with the latitude in
/// [`ColumnFacts::paired`]. This walk already holds the one tile each entry
/// is of, from [`Dashboard::plot_order`] itself, so it hands that tile to
/// [`build_facts`] directly instead of searching [`Dashboard::tiles`] again
/// the way [`facts_for`] does: a coordinate column's own histogram entry
/// reports that histogram's own kind and reason, and the joint map's entry
/// reports the map's, however [`Dashboard::tiles`] happens to order the two.
///
/// **The kind** each entry reports mattered first: a coordinate column has
/// two tiles, the pair's joint map and its own histogram, and this used to
/// delegate to `facts_for`, which answers about the *column* rather than the
/// *tile* — so a search met whichever of the pair's own tiles came first and
/// both entries reported that one's kind. The scale switch is drawn per entry
/// whose kind is the binned histogram, so the pair's two rows drew no
/// linear/log control at all before the kind was read straight off the tile
/// here; carrying `because` and `paired` the same way is what this finishes.
/// `a_coordinate_columns_own_histogram_reports_its_own_reason_and_no_pair`
/// below reads the kind, `because` and `paired` back.
pub(crate) fn tiles_in_plot_order(
    columns: &[ColumnProfile],
    dashboard: &Dashboard,
) -> Vec<ColumnFacts> {
    let expanded = ColumnProfile::expand_struct_fields(columns);
    dashboard
        .plot_order()
        .into_iter()
        .filter_map(|tile| {
            let profile = expanded.iter().find(|p| p.name == tile.column())?;
            Some(build_facts(profile, Some(tile), dashboard))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stem that is already an identifier survives; one that is not is made
    /// into one, and a leading digit is prefixed rather than dropped.
    #[test]
    fn a_file_stem_becomes_an_unquoted_identifier() {
        assert_eq!(
            table_name(Path::new("/x/california_housing.parquet")),
            "california_housing"
        );
        assert_eq!(
            table_name(Path::new("/x/2026 readings-final.csv")),
            "t_2026_readings_final"
        );
        // A dotfile has no extension as far as `Path` is concerned, so the
        // whole name is the stem — `.csv` sanitises to `_csv`, which is
        // already an identifier and needs no prefix.
        assert_eq!(table_name(Path::new("/x/.csv")), "_csv");
        // A name that sanitises to nothing at all, and one that starts with a
        // digit, are the two cases the prefix exists for.
        assert_eq!(table_name(Path::new("/x/2026.csv")), "t_2026");
        assert_eq!(table_name(Path::new("/x/x")), "x");
    }

    /// The reader dispatches on the extension the same way the engine's source
    /// emitter does, and a `.tsv` rides the CSV reader.
    #[test]
    fn the_reader_follows_the_extension() {
        assert_eq!(reader_for(Path::new("a.parquet")), "read_parquet");
        assert_eq!(reader_for(Path::new("a.PARQUET")), "read_parquet");
        assert_eq!(reader_for(Path::new("a.csv")), "read_csv");
        assert_eq!(reader_for(Path::new("a.tsv")), "read_csv");
    }

    /// The manifest is what the pinned loader accepts, and it declares exactly
    /// the three things the shape needs: the model, the file it reads and the
    /// table it produces.
    #[test]
    fn the_written_manifest_loads_through_the_pinned_gate() {
        let text = manifest_yaml("readings", "./readings.csv");
        let manifest = brightfield_protocol::parse_manifest_str(&text)
            .expect("the spec this module writes has to load through arc's own gate");
        assert_eq!(manifest.name, "readings");
        assert_eq!(manifest.top_level_steps().len(), 1);
        assert_eq!(
            manifest.top_level_steps()[0].sql.as_deref(),
            Some(MODEL_PATH)
        );
        assert_eq!(
            manifest.top_level_steps()[0].depends_on,
            vec!["./readings.csv".to_string()]
        );
        assert_eq!(
            manifest.top_level_steps()[0].produces,
            vec!["readings".to_string()]
        );
    }

    /// The file `depends_on:` names and the file the model reads are the SAME
    /// string — the property that keeps the graph from raising two nodes for
    /// one file.
    #[test]
    fn the_manifest_and_the_model_spell_the_file_identically() {
        let spec = OneStepProtocol::of(
            Path::new("/data/readings.csv"),
            &[],
            &Dashboard::of(Path::new("/data/readings.csv"), &[]),
        );
        assert_eq!(spec.spelled, "./readings.csv");
        assert!(
            spec.manifest.contains("'./readings.csv'"),
            "the manifest has to name the file: {}",
            spec.manifest
        );
        assert!(
            spec.model.contains("read_csv('./readings.csv')"),
            "the model has to read the same spelling: {}",
            spec.model
        );
    }

    /// A one-step read of a file on disk is recognised; a manifest of any other
    /// shape is not.
    #[test]
    fn the_shape_predicate_takes_one_step_reads_and_nothing_else() {
        let dir = std::env::temp_dir().join(format!("bf-one-step-shape-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp directory");
        std::fs::write(dir.join("readings.csv"), "a\n1\n").expect("the fixture writes");

        let one = manifest_yaml("readings", "./readings.csv");
        assert_eq!(
            data_file_named_by(&one, &dir),
            Some(dir.join("./readings.csv")),
            "a one-step read of a file that is there names that file"
        );

        // Two steps is not this shape.
        let two = format!("{one}  - name: second\n    sql: models/second.sql\n");
        assert_eq!(data_file_named_by(&two, &dir), None);
        // A step with no sql: arm is not this shape.
        let op = "name: m\nsteps:\n  - name: fetch\n    op: http_fetch@1\n    with:\n      url: https://example.com/a.csv\n      out: build/a.csv\n";
        assert_eq!(data_file_named_by(op, &dir), None);
        // A file that is not there is not openable, so it is not this shape.
        let missing = manifest_yaml("gone", "./gone.csv");
        assert_eq!(data_file_named_by(&missing, &dir), None);
        // Nor is a Mosaic spec.
        assert_eq!(
            data_file_named_by("data:\n  a:\n    file: x.csv\nplot:\n  - mark: dot\n", &dir),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // -----------------------------------------------------------------
    // A coordinate column's own histogram row reports the facts of the
    // tile it draws, not the joint map's — wherever that map falls in the
    // generator's own list.
    // -----------------------------------------------------------------

    /// A profiled column with no semantic label — a `cargo test` binary
    /// carries no FineType bundle, so every profile in this module's other
    /// tests arrives this way too, and the pair below is found by name, the
    /// tier an unlabelled build falls to.
    fn column(name: &str, type_name: &str, distinct: u64) -> ColumnProfile {
        ColumnProfile {
            name: name.to_string(),
            type_name: type_name.to_string(),
            non_null: 100,
            nulls: 0,
            distinct,
            min: None,
            max: None,
            semantic: brightfield_engine::SemanticType::NotAsked,
            temporal: None,
            top: None,
            example: None,
            moments: None,
            distinct_approximate: false,
            top_values: Vec::new(),
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        }
    }

    /// A small housing-shaped table: `longitude` and `latitude`, found as a
    /// pair by name, beside one ordinary measure.
    fn housing_columns() -> Vec<ColumnProfile> {
        vec![
            column("longitude", "DOUBLE", 900),
            column("latitude", "DOUBLE", 900),
            column("median_income", "DOUBLE", 400),
        ]
    }

    /// A coordinate column's own histogram entry names that
    /// histogram's own reason, not the pair's, and carries no pairing.
    ///
    /// Reddens if `tiles_in_plot_order` (or `facts_for` beneath it) goes back
    /// to answering about the *column* rather than the tile a plot-order entry
    /// is actually of: a single forward search over [`Dashboard::tiles`] meets
    /// the joint map before either coordinate's own histogram, because
    /// [`Dashboard::of`] places the joint tile at that position — the order
    /// `a_coordinate_pairs_tile_takes_the_position_of_whichever_column_comes_first`
    /// pins — and answers the pair's rows with the map's `because` and
    /// `paired` instead of the histogram's, the defect this module's own
    /// history records against the housing fixture's `latitude` and
    /// `longitude` rows.
    #[test]
    fn a_coordinate_columns_own_histogram_reports_its_own_reason_and_no_pair() {
        let path = Path::new("/data/housing.csv");
        let columns = housing_columns();
        let dashboard = Dashboard::of(path, &columns);
        let spec = OneStepProtocol::of(path, &columns, &dashboard);

        for name in ["latitude", "longitude"] {
            let row = spec
                .tiles
                .iter()
                .find(|f| f.column == name && f.tile.as_deref() == Some("binned-histogram"))
                .unwrap_or_else(|| {
                    panic!(
                        "{name} earned no histogram tile of its own: {:?}",
                        spec.tiles
                    )
                });
            assert_eq!(
                row.because, "the storage type DOUBLE",
                "{name}'s own histogram row reports {:?}, which names the pair \
                 rather than the histogram",
                row.because
            );
            assert_eq!(
                row.paired, None,
                "{name}'s own histogram row still carries the pair's other \
                 half: {:?}",
                row.paired
            );
        }
    }

    /// The degree glyph on a coordinate row and the map pane's
    /// title do not depend on where the joint tile falls in the generator's
    /// own list.
    ///
    /// [`Dashboard::of`] itself lists the joint tile immediately ahead of the
    /// first coordinate column's own tile, the order
    /// `a_coordinate_pairs_tile_takes_the_position_of_whichever_column_comes_first`
    /// pins — so this drives the reversed case that construction does not
    /// produce, through [`Dashboard::with_joint_tile_last`], and reads the
    /// glyph and the title back unchanged against the ordinary order.
    #[test]
    fn the_glyph_and_the_map_title_do_not_depend_on_tile_order() {
        let path = Path::new("/data/housing.csv");
        let columns = housing_columns();
        let ordinary = Dashboard::of(path, &columns);
        let reordered = ordinary.clone().with_joint_tile_last();
        assert_ne!(
            ordinary.tiles().first().map(crate::dashboard::Tile::kind),
            reordered.tiles().first().map(crate::dashboard::Tile::kind),
            "the reorder moved nothing, so this drives the same case as the \
             test above rather than the one it is named for"
        );

        for dashboard in [&ordinary, &reordered] {
            let spec = OneStepProtocol::of(path, &columns, dashboard);
            let hero = spec.tiles.first().expect("a pair stands the map as hero");
            assert_eq!(hero.tile.as_deref(), Some("point-map"));
            assert_eq!(
                crate::window::map_pane_title(Some(hero), None, None),
                "Map \u{b7} latitude \u{d7} longitude \u{b7} equirectangular",
                "the map pane's title moved with the tile order"
            );

            let latitude_row = spec
                .tiles
                .iter()
                .find(|f| f.column == "latitude" && f.tile.as_deref() == Some("binned-histogram"))
                .expect("latitude keeps its own histogram beside the map");
            assert_eq!(
                crate::column_header::glyph_for(latitude_row),
                crate::type_glyph::Glyph::Icon(meridian_egui::icons::CURRENT_LOCATION),
                "latitude's own row drew glyph {:?} instead of the coordinate glyph",
                crate::column_header::glyph_for(latitude_row)
            );
        }
    }

    #[test]
    fn unusable_semantic_label_stays_off_facts_and_falls_back_to_storage() {
        let profile = ColumnProfile {
            name: "bad_date".to_owned(),
            type_name: "VARCHAR".to_owned(),
            non_null: 10,
            nulls: 0,
            distinct: 9,
            min: None,
            max: None,
            semantic: brightfield_engine::SemanticType::Unusable {
                label: "datetime.date.iso".to_owned(),
                confidence: 0.95,
                checked: 10,
                failed: 8,
                first_failure: Some("not a date".to_owned()),
            },
            moments: None,
            temporal: None,
            top: None,
            example: None,
            distinct_approximate: false,
            top_values: Vec::new(),
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        };
        let facts = facts_of_column(&profile);
        assert_eq!(facts.label, None);
        assert_eq!(facts.leaf, "VARCHAR");
        assert_eq!(
            crate::column_header::glyph_for(&facts),
            crate::type_glyph::Glyph::Icon(meridian_egui::icons::LETTER_CASE)
        );
    }

    #[test]
    fn table_id_matches_normalised_graph_node_for_uppercase_and_leading_underscore_stems() {
        let dir = tempfile::tempdir().expect("temp dir");
        for file in ["Sales.csv", "_data.csv"] {
            let path = dir.path().join(file);
            std::fs::write(&path, "a,b\n1,2\n").expect("write csv");
            let one = OneStepProtocol::of(&path, &[], &Dashboard::of(&path, &[]));
            let inputs = one.inputs().expect("inputs");
            let id = one.table_id();
            assert_eq!(inputs.table.as_deref(), Some(id.as_str()));
            assert!(
                inputs.graph_full.nodes.contains_key(&id),
                "expected table node {id:?} in {:?}",
                inputs.graph_full.nodes.keys().collect::<Vec<_>>()
            );
            assert!(
                inputs
                    .graph_full
                    .nodes
                    .values()
                    .any(|n| matches!(n.kind, brightfield_protocol::graph::AssetKind::Dashboard)),
                "expected generated dashboard attached to {id:?}"
            );
        }
    }
}
