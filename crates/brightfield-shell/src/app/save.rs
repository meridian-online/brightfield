//! Chart saving, pending edit canonicalisation, and Versions panel navigation.

use brightfield_protocol::{write_chart_edit, ChartVersions, HistoryStore, NotRecorded};
use brightfield_spec::edit::ChartEdit;

use super::editor::{kept_words, removal_words, PendingWork};
use super::shelf_edit::{KeptShelfEdit, Unstep};
use super::{ChartDoc, ChartFault};
use crate::pipeline::{Composed, LiveDashboard};

/// The headline over a saved version the Versions panel could not draw: a text
/// that does not read as a chart, or one the engine would not load. The chart
/// is left as it was.
pub const VERSION_REFUSED: &str = "This version could not be opened";

/// **What a Save writes and what it replaces**: [`ChartDoc::save_text`]'s
/// answer, which a Save writes and a close without saving records.
pub(super) struct SaveText {
    /// The chart file.
    target: std::path::PathBuf,
    /// The text on disk the write replaces: `None` for a chart file not there
    /// yet.
    replaced: Option<String>,
    /// The text the write puts there.
    pub(super) text: String,
}

/// Write `text` as the panel file `path`, creating its folder when it is not
/// there, through [`save_spec_atomic`](brightfield_model::spec_save::save_spec_atomic):
/// the bytes are `text`'s, and a file already holding them is left untouched.
/// Answers the path written.
fn write_chart_text(path: &std::path::Path, text: &str) -> std::io::Result<std::path::PathBuf> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    brightfield_model::spec_save::save_spec_atomic(text, path)?;
    Ok(path.to_path_buf())
}

/// Why a close without saving keeps nothing in a window given no store to keep
/// versions in, as the close question says it.
pub const NO_STORE: &str = "This window does not keep version history for this chart.";

/// **The saved version the chart was stepped back to, as an unsaved edit.**
///
/// Its text is what Save writes, with the edits held since placed into it as
/// they would be placed into the file's own, so a step back writes the
/// version's recorded bytes and an edit made after it changes its own line and
/// no other (`an_edit_after_a_step_back_is_written_into_the_versions_text_on_its_own_line`).
pub(super) struct SteppedBack {
    /// The version's id in the store.
    pub(super) id: String,
    /// The text the store recorded for it.
    pub(super) text: String,
}

/// **A saved version drawn while the Versions panel's cursor is on it**, and
/// the page it replaced, which `Esc` puts back.
///
/// It is a preview, as the shelf's column under the cursor is: nothing is
/// added to what Save writes, so the window's unsaved mark is as it was.
pub(super) struct VersionShown {
    /// The version's id in the store.
    pub(super) id: String,
    /// When the store recorded it: what the pane header's `as saved` names.
    pub(super) at: std::time::SystemTime,
    /// The kind the store recorded it as, which the pane header's `as` names:
    /// `as saved`, or `as closed unsaved` for the chart a window closed
    /// without saving.
    pub(super) kind: brightfield_protocol::chart_history::HistoryKind,
    /// The page drawn before the cursor moved: its live session and its
    /// composition.
    pub(super) kept: (LiveDashboard, Composed),
    /// Slider drag handles belonging to `kept`, restored on `return_to_now`.
    pub(super) kept_drags: crate::interval_drag::IntervalDrags,
    /// Temporary snapshot directory holding run-table Parquets for the
    /// previewed version, dropped when the cursor leaves or returns to now and
    /// transferred to `ChartDoc::kept_step_dirs` on `step_back_to_cursor`.
    pub(super) snapshot_dir: Option<std::sync::Arc<tempfile::TempDir>>,
}

/// Why [`ChartDoc::save_chart_at`] did not write the chart. Each variant's
/// [`fmt::Display`](std::fmt::Display) is the reason the window says, a sentence ending in a
/// full stop.
#[derive(Debug)]
pub enum ChartSaveError {
    /// Edits are held and the document has no file text to place them in: no
    /// chart file beside the Protocol and no spec file behind the document.
    NoText,
    /// The text the edits go into could not be read.
    Read {
        /// The file that would not read.
        path: std::path::PathBuf,
        /// The filesystem's answer.
        error: std::io::Error,
    },
    /// The chart file is there and this document never read it, so text typed
    /// over the generated chart was not written over it.
    NotRead {
        /// The chart file, left as it is.
        path: std::path::PathBuf,
    },
    /// An edit could not be placed into the file's text, so none was written.
    Unplaced {
        /// The edit and the tile it was made on, as the private
        /// `ChartDoc::describe_edit` words them.
        edit: String,
        /// Why the text would not take it.
        refusal: brightfield_protocol::ChartTextRefusal,
    },
    /// The chart file could not be written.
    Write {
        /// The chart file the write was for.
        path: std::path::PathBuf,
        /// The filesystem's answer.
        error: std::io::Error,
    },
}

impl std::fmt::Display for ChartSaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoText => f.write_str("This chart has no file to write the change into."),
            Self::Read { path, error } => {
                write!(f, "Could not read {}: {error}.", path.display())
            }
            Self::NotRead { path } => write!(
                f,
                "{} was not opened in this window, so it was left as it is. Open that chart to \
                 change it.",
                path.display()
            ),
            Self::Unplaced { edit, refusal } => {
                write!(
                    f,
                    "Could not write this change into the chart file ({edit}): {refusal}."
                )
            }
            Self::Write { path, error } => {
                write!(f, "Could not write {}: {error}.", path.display())
            }
        }
    }
}

impl std::error::Error for ChartSaveError {}

/// Context passed to [`version_spec`] for resolving named charts and
/// snapshotting missing Protocol tables.
struct VersionSpecContext<'a> {
    file: Option<&'a std::path::Path>,
    drawn: Option<&'a crate::dashboard_file::DrawnOver>,
    step_rows: &'a [(String, std::path::PathBuf)],
    fallback_proto_dir: Option<&'a std::path::Path>,
    confined: bool,
}

/// Parsed version spec together with any resolved named-chart paths and
/// temporary snapshot directory holding run-table Parquets for that version.
struct ResolvedVersionSpec {
    spec: brightfield_spec::Spec,
    named_chart_paths: Vec<String>,
    snapshot_dir: Option<std::sync::Arc<tempfile::TempDir>>,
}

/// The spec a version's `text` draws, together with the component paths of any
/// `chart:` entries replaced when resolving it.
///
/// A chart or dashboard read from its own file is drawn over `drawn`, and so
/// is each of its versions: each `chart:` entry replaced and each table it
/// reads by name given the rows the file was opened over
/// ([`DrawnOver::bind`](crate::dashboard_file::DrawnOver::bind)).
///
/// Otherwise a dashboard's version may still name saved charts, as a file in
/// the Protocol's `dashboards/` folder may, so for `file` in that folder each
/// `chart:` entry is first replaced by the chart it names in the Protocol's
/// `charts/` folder. Text that names no chart, or that is the version of a
/// file in no such folder, is read as it is.
///
/// # Errors
///
/// The text names charts and cannot be read as a dashboard, or does not parse
/// as a chart spec.
fn version_spec(text: &str, ctx: VersionSpecContext<'_>) -> Result<ResolvedVersionSpec, String> {
    use brightfield_model::panel_capture::{CHARTS_DIR, DASHBOARDS_DIR};
    let VersionSpecContext {
        file,
        drawn,
        step_rows,
        fallback_proto_dir,
        confined,
    } = ctx;
    let chart_proto_dir = drawn.and_then(|d| d.charts_dir.parent()).or_else(|| {
        file.and_then(std::path::Path::parent)
            .filter(|folder| {
                folder
                    .file_name()
                    .is_some_and(|name| name == DASHBOARDS_DIR || name == CHARTS_DIR)
            })
            .and_then(std::path::Path::parent)
    });
    let resolved = match drawn {
        Some(drawn) => Some(drawn.bind(text)?),
        None => {
            let charts = chart_proto_dir.map(|protocol| protocol.join(CHARTS_DIR));
            match charts {
                Some(charts) if !crate::dashboard_file::chart_names(text).is_empty() => {
                    Some(crate::dashboard_file::resolve(text, &charts)?)
                }
                _ => None,
            }
        }
    };
    let (source, named_chart_paths) = match &resolved {
        Some(resolved) => (resolved.text.as_str(), resolved.named_chart_paths.clone()),
        None => (text, Vec::new()),
    };
    let mut spec = brightfield_spec::parse_spec(source, brightfield_spec::Format::Yaml)
        .map(|parsed| parsed.spec)
        .map_err(|e| e.to_string())?;
    let mut snapshot_dir: Option<std::sync::Arc<tempfile::TempDir>> = None;
    let run_proto_dir = chart_proto_dir.or(fallback_proto_dir);
    // A saved version may reference a Protocol table that neither its own
    // `data:` block nor `drawn_over.rows` carries (for example, a pre-step
    // version after a chart moved onto a step table, or a step version on an
    // unsaved generated dashboard where `spec_path` is a scratch file).
    // Snapshot into a fresh temp folder (leaving untrusted and read-only
    // Protocol folders untouched and avoiding stale files on disk), honouring
    // `confined` (`version_spec_confines_untrusted_db_and_reads_readonly_protocol_dir`),
    // then fall back to `step_rows` without altering the stored YAML text.
    let extra_tables: Vec<String> = crate::protocol_panels::protocol_tables(source)
        .into_iter()
        .filter(|name| !spec.data.keys().any(|k| k.eq_ignore_ascii_case(name)))
        .collect();
    if !extra_tables.is_empty() {
        let from_cache = |names: &[String]| -> Vec<(String, std::path::PathBuf)> {
            names
                .iter()
                .filter_map(|name| {
                    step_rows
                        .iter()
                        .find(|(s, p)| s.eq_ignore_ascii_case(name) && p.is_file())
                        .map(|(_, cached)| (name.clone(), cached.clone()))
                })
                .collect()
        };
        let bound_tables: Vec<(String, std::path::PathBuf)> = if let Some(proto_dir) = run_proto_dir
        {
            match tempfile::Builder::new()
                .prefix("brightfield-version-rows-")
                .tempdir()
            {
                Ok(tmp) => {
                    let into = tmp.path();
                    let bound = match crate::node_rows::rows_from_run_verbatim(
                        proto_dir,
                        &extra_tables,
                        into,
                        confined,
                    ) {
                        Ok(crate::node_rows::NodeRows::Ready { tables, .. }) => tables,
                        Ok(crate::node_rows::NodeRows::NotReached {
                            tables: missing, ..
                        }) => {
                            let mut resolved = Vec::new();
                            for name in &extra_tables {
                                if !missing.iter().any(|m| m.eq_ignore_ascii_case(name)) {
                                    let path = into.join(crate::protocol_panels::parquet_name(
                                        &name.to_lowercase(),
                                    ));
                                    if path.is_file() {
                                        resolved.push((name.clone(), path));
                                        continue;
                                    }
                                }
                                if let Some((_, cached)) = step_rows
                                    .iter()
                                    .find(|(s, p)| s.eq_ignore_ascii_case(name) && p.is_file())
                                {
                                    resolved.push((name.clone(), cached.clone()));
                                }
                            }
                            resolved
                        }
                        Err(_) => from_cache(&extra_tables),
                    };
                    if bound.iter().any(|(_, p)| p.starts_with(into)) {
                        snapshot_dir = Some(std::sync::Arc::new(tmp));
                    }
                    bound
                }
                Err(_) => from_cache(&extra_tables),
            }
        } else {
            from_cache(&extra_tables)
        };
        for (name, path) in bound_tables {
            spec.data.insert(
                name,
                brightfield_spec::ast::DataSource {
                    kind: brightfield_spec::ast::DataSourceKind::File(
                        path.to_string_lossy().into_owned(),
                    ),
                    extras: Default::default(),
                },
            );
        }
    }
    Ok(ResolvedVersionSpec {
        spec,
        named_chart_paths,
        snapshot_dir,
    })
}

impl ChartDoc {
    /// **Save the chart: write the edits made since the last Save into the
    /// text of the chart file `panel`.**
    ///
    /// The window passes the file its Protocol keeps the chart in
    /// ([`OneStepProtocol::chart_file`](crate::one_step::OneStepProtocol::chart_file)),
    /// or an arc Protocol's own panel opened from its tile. The text the edits are
    /// placed into is the text on disk at this Save — the chart file when one
    /// is there, and otherwise the file [`Self::spec_path`] names, which for a
    /// data file's first Save is the scratch spec the generator wrote at open.
    /// Each edit goes in through
    /// [`write_chart_edit`], a change
    /// to one line, so the generator's comments and an analyst's own come
    /// through as they were; the spec is not written afresh from the picture.
    ///
    /// **All or nothing.** The edits are placed in order into a copy of the
    /// text, and the file is written once, after every one has gone in. An edit
    /// the text cannot take — a plot the file no longer holds — is
    /// [`ChartSaveError::Unplaced`], naming it, and no file is written: the
    /// chart file is left byte-identical
    /// (`a_chart_file_that_lost_the_plot_is_left_byte_identical_and_the_edit_is_named`),
    /// and the edits stay held, so the window's unsaved mark stays.
    ///
    /// With no edit held the text is written as it is, which is the scratch
    /// text for a chart file that is not there yet and the file's own bytes
    /// for one that is — [`save_spec_atomic`](brightfield_model::spec_save::save_spec_atomic)
    /// leaves the file untouched then
    /// (`a_save_with_no_edit_leaves_a_chart_file_that_is_there_byte_identical`).
    ///
    /// A Save that wrote the file names it as this document's spec, so the
    /// editor pane shows what was saved, and watches it in place of the
    /// scratch file.
    ///
    /// **After a step back the edits go into the version's text.** The chart
    /// stepped back to a saved version ([`Self::step_back_to_cursor`]) is
    /// written as the text the store recorded for it, with each edit held since
    /// placed into it as above; the text recorded as replaced is still the
    /// file's, so a file changed on disk since the last Save stays listed.
    ///
    /// **Each Save records a version.** With a `history` store the text the
    /// write replaces is recorded in the chart file's own local history before
    /// the write, and the text written after it
    /// ([`ChartVersions`]). The history
    /// does not hold the Save back: a store that cannot be opened leaves the chart
    /// written and comes back as the `Ok` value, for the window to say.
    ///
    /// What is written has the table entries [`Self::protocol_tables`] names taken out
    /// ([`strip_protocol_tables`](crate::protocol_panels::strip_protocol_tables)),
    /// so the snapshot a tile was drawn from stays out of the panel's file
    /// (`saving_a_tile_writes_the_panel_without_injected_tables`).
    ///
    /// # Errors
    ///
    /// [`ChartSaveError`] for an edit that cannot be placed, a file that cannot
    /// be read, and a write that fails. The document is as it was.
    pub fn save_chart_at(
        &mut self,
        panel: &std::path::Path,
        history: Option<&HistoryStore>,
    ) -> Result<Option<NotRecorded>, ChartSaveError> {
        self.save_chart_at_with_backdrop(panel, history, true)
    }

    /// As [`Self::save_chart_at`], stripping any automatic countries backdrop
    /// layer from the saved YAML when `keep_countries_backdrop` is `false` so
    /// a draft saved into a Protocol without a `countries` step leaves no
    /// dangling `from: countries` reference
    /// (`saving_a_backdrop_draft_with_no_runner_omits_unbound_countries`).
    ///
    /// # Errors
    ///
    /// As [`Self::save_chart_at`].
    pub fn save_chart_at_with_backdrop(
        &mut self,
        panel: &std::path::Path,
        history: Option<&HistoryStore>,
        keep_countries_backdrop: bool,
    ) -> Result<Option<NotRecorded>, ChartSaveError> {
        self.settle_shelf_keep();
        let Some(SaveText {
            target,
            replaced,
            text: mut placed,
        }) = self.save_text(panel)?
        else {
            return Ok(None);
        };
        // Text typed over the generated chart holds none of what is in a file this document never
        // read, and no banner has said a Save replaces it, as one has for an unread chart
        // (`text_typed_over_a_generated_chart_never_replaces_a_dashboard_the_window_did_not_read`).
        if self.generated_text_saved
            && self.stepped_back.is_none()
            && replaced.is_some()
            && !self.unread(&target)
        {
            return Err(ChartSaveError::NotRead { path: target });
        }
        if !keep_countries_backdrop {
            placed = crate::protocol_panels::strip_countries_backdrop_layers(&placed);
        }
        // Begun after every edit has gone in, so a Save that places nothing
        // records nothing; the text recorded as replaced is the file's, and a
        // chart file that is not there yet replaces none.
        let versions =
            history.map(|store| ChartVersions::begin(store, &target, replaced.as_deref()));
        let written =
            write_chart_text(&target, &placed).map_err(|error| ChartSaveError::Write {
                path: target.clone(),
                error,
            })?;
        let not_recorded = versions.and_then(|versions| versions.finish(&placed).err());
        let path = std::path::absolute(&written).unwrap_or(written);
        self.pending_edits.clear();
        self.waiting_steps.clear();
        self.stepped_back = None;
        // The file now holds what the document shows: it is adopted, and the next Save places
        // into it as into any chart file.
        self.unread_chart = None;
        self.generated_text_saved = false;
        // What the Save wrote is in the file: `u` takes back no edit before it.
        self.shelf_undo.seal();
        self.plot_edit_undo.clear();
        self.exploratory_moves.retain(|m| {
            !matches!(
                m,
                super::ExploratoryMove::ChartTweak { .. }
                    | super::ExploratoryMove::PlotEdit { .. }
                    | super::ExploratoryMove::DraftPicked { .. }
                    | super::ExploratoryMove::ChartWithStep { .. }
            )
        });
        if self.spec_path.as_deref() == Some(path.as_path()) {
            // The watch already holds this file; the write was ours.
            self.watch.note_own_write(&path);
        } else {
            self.spec_path = Some(path);
            self.wire_watch();
        }
        Ok(not_recorded)
    }

    /// **What a Save of this document to the panel file `target` would
    /// write**, and the text on disk it would replace, read and placed as
    /// [`Self::save_chart_at`] reads and places them, with
    /// [`Self::protocol_tables`] taken out; this writes no file.
    /// `None` when a Save would write no file: no chart file, no text to place
    /// into, and no edit.
    pub(super) fn save_text(
        &self,
        target: &std::path::Path,
    ) -> Result<Option<SaveText>, ChartSaveError> {
        let target = target.to_path_buf();
        if (self.unread(&target) || self.generated_text_saved) && self.stepped_back.is_none() {
            return self.save_text_over_unread(target);
        }
        let (text, on_disk) = match std::fs::read_to_string(&target) {
            Ok(text) => (text, true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if let Some(stepped) = &self.stepped_back {
                    (stepped.text.clone(), false)
                } else if let Some(draft) = &self.draft_text {
                    // A draft's first Save writes the text it was loaded from.
                    (draft.clone(), false)
                } else if let Some(moved_spec) = &self.moved_spec_text {
                    (moved_spec.clone(), false)
                } else {
                    let Some(from) = self.spec_path.clone() else {
                        // Nothing to write when nothing was edited; an edit
                        // with no text to go into is one the window cannot
                        // keep.
                        return if self.pending_edits.is_empty() {
                            Ok(None)
                        } else {
                            Err(ChartSaveError::NoText)
                        };
                    };
                    let text = std::fs::read_to_string(&from)
                        .map_err(|error| ChartSaveError::Read { path: from, error })?;
                    (text, false)
                }
            }
            Err(error) => {
                return Err(ChartSaveError::Read {
                    path: target,
                    error,
                })
            }
        };
        let mut placed = self
            .stepped_back
            .as_ref()
            .map_or_else(|| text.clone(), |stepped| stepped.text.clone());
        for edit in &self.pending_edits {
            placed =
                write_chart_edit(&placed, edit).map_err(|refusal| ChartSaveError::Unplaced {
                    edit: self.describe_edit(edit),
                    refusal,
                })?;
        }
        if !self.protocol_tables.is_empty() {
            placed = crate::protocol_panels::strip_protocol_tables(&placed, &self.protocol_tables);
        }
        Ok(Some(SaveText {
            target,
            replaced: on_disk.then_some(text),
            text: placed,
        }))
    }

    /// [`Self::save_text`] for the chart file this document was opened past without adopting it
    /// ([`Self::set_unread_chart`]): the edits are placed into the text the document shows, the
    /// generated dashboard [`Self::spec_path`] names, and the unread file's text, when it is there,
    /// is what the Save replaces, so it is recorded as a version rather than written into. Text the
    /// YAML editor saved into the generated dashboard is written the same way.
    fn save_text_over_unread(
        &self,
        target: std::path::PathBuf,
    ) -> Result<Option<SaveText>, ChartSaveError> {
        let replaced = match std::fs::read_to_string(&target) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(ChartSaveError::Read {
                    path: target,
                    error,
                })
            }
        };
        // With no edit there is nothing to save: the unread file stays as it is until an edit is.
        if self.pending_edits.is_empty() && !self.generated_text_saved {
            return Ok(None);
        }
        let Some(from) = self.spec_path.clone() else {
            return Err(ChartSaveError::NoText);
        };
        let mut placed = std::fs::read_to_string(&from)
            .map_err(|error| ChartSaveError::Read { path: from, error })?;
        for edit in &self.pending_edits {
            placed =
                write_chart_edit(&placed, edit).map_err(|refusal| ChartSaveError::Unplaced {
                    edit: self.describe_edit(edit),
                    refusal,
                })?;
        }
        if !self.protocol_tables.is_empty() {
            placed = crate::protocol_panels::strip_protocol_tables(&placed, &self.protocol_tables);
        }
        Ok(Some(SaveText {
            target,
            replaced,
            text: placed,
        }))
    }

    /// **Keep the chart as a Save would write it, as a version of the chart
    /// file `panel`, and write no chart file**: what a close without saving
    /// records. `panel` is the file [`Self::save_chart_at`] would write and
    /// records its versions against.
    ///
    /// The text is [`Self::save_chart_at`]'s, read and placed as a Save
    /// reads and places it, and it is recorded as arcform's unsaved kind
    /// ([`record_unsaved`](brightfield_protocol::record_unsaved)), with the
    /// grid view and the typed statements no file holds written after it
    /// ([`Self::pending_steps`]), so a close keeps them with the chart
    /// (`discard_records_the_kept_filter_and_typed_sql`).
    /// The chart file and `arcform.yaml` are left as they were, and the
    /// document too: the edits stay held, for the window that closes over
    /// them.
    ///
    /// # Errors
    ///
    /// Why the chart could not be kept, in the words the close question says
    /// it in: a window given no store, an edit the text cannot take, a file
    /// that cannot be read, and a store that does not take the version.
    pub fn keep_unsaved_at(
        &self,
        panel: &std::path::Path,
        history: Option<&HistoryStore>,
    ) -> Result<(), String> {
        let store = history.ok_or_else(|| NO_STORE.to_string())?;
        let pending = self.pending_steps();
        let text = match self.save_text(panel).map_err(|e| e.to_string())? {
            Some(save) => save.text,
            // No chart text to keep, but steps that would be lost: they are
            // kept on their own, against the chart file they belong beside.
            None if !pending.is_empty() => String::new(),
            None => return Ok(()),
        };
        brightfield_protocol::record_unsaved(store, panel, &text, &pending)
            .map_err(|e| e.reason().to_string())
    }

    /// [`Self::keep_unsaved_at`] for the chart's text alone, without the steps
    /// the document holds: they are the table's, and are kept with the work in
    /// view.
    ///
    /// # Errors
    ///
    /// As [`Self::keep_unsaved_at`].
    pub(crate) fn keep_text_at(
        &self,
        panel: &std::path::Path,
        history: Option<&HistoryStore>,
    ) -> Result<(), String> {
        let store = history.ok_or_else(|| NO_STORE.to_string())?;
        let Some(save) = self.save_text(panel).map_err(|e| e.to_string())? else {
            return Ok(());
        };
        let waiting = self.waiting_step_pending();
        brightfield_protocol::record_unsaved(store, panel, &save.text, &waiting)
            .map_err(|e| e.reason().to_string())
    }

    /// **The steps this document holds and no file does**, in the order they
    /// were made, as a close without saving keeps them: the grid view's
    /// unrecorded part in the close question's words with its condition and
    /// order as SQL, and each typed statement under its step name with the
    /// statement as typed.
    #[must_use]
    pub fn pending_steps(&self) -> Vec<brightfield_protocol::PendingStep> {
        let mut out: Vec<brightfield_protocol::PendingStep> = self
            .pending_in_order()
            .into_iter()
            .filter_map(|work| match work {
                PendingWork::View => {
                    let words = self.grid_view_line()?;
                    let mut sql = Vec::new();
                    if let Some(c) = self.grid_condition_unrecorded() {
                        sql.push(format!("WHERE {c}"));
                    }
                    if let Some(o) = &self.grid_view.order {
                        sql.push(format!("ORDER BY {o}"));
                    }
                    Some(brightfield_protocol::PendingStep {
                        words,
                        sql: sql.join("\n"),
                    })
                }
                PendingWork::Typed(name) => {
                    let step = self.typed.iter().find(|s| s.name == name)?;
                    let sql = if let Some(op) = &step.operator {
                        let body = serde_yaml::to_string(&op.with)
                            .or_else(|_| serde_json::to_string_pretty(&op.with))
                            .unwrap_or_default();
                        format!("# op: {}\n{body}", op.op_ref)
                    } else if let Some(command) = &step.command {
                        command.command.trim().to_string()
                    } else {
                        step.statement.clone()
                    };
                    Some(brightfield_protocol::PendingStep {
                        words: kept_words(step),
                        sql,
                    })
                }
                // A removal carries no SQL of its own: the step is still in
                // the folder's `arcform.yaml`, which a close does not write.
                PendingWork::Remove(name) => Some(brightfield_protocol::PendingStep {
                    words: removal_words(&name),
                    sql: String::new(),
                }),
            })
            .collect();
        out.extend(self.waiting_step_pending());
        out
    }

    /// The ledger's Versions panel's state.
    #[must_use]
    pub fn versions(&self) -> &crate::versions::Versions {
        &self.versions
    }

    /// The ledger's Versions panel's state, to bring it up to date.
    pub fn versions_mut(&mut self) -> &mut crate::versions::Versions {
        &mut self.versions
    }

    /// The edits held that the chart file does not carry yet, in the order they
    /// were made. What the Versions panel reads its row for the unsaved edits
    /// from, and compares to know it has read these.
    #[must_use]
    pub fn unsaved_edits(&self) -> &[ChartEdit] {
        &self.pending_edits
    }

    /// The spec the page drawn was loaded from, when a live session is behind
    /// it: the chart as it is, a version the Versions panel's cursor draws, or a
    /// column the shelf previews. A test hook, for the reason
    /// [`Self::live_coordinator`] is public: what the page is drawn from has one
    /// honest answer, and it is this.
    #[must_use]
    pub fn live_spec(&self) -> Option<&brightfield_spec::ast::Spec> {
        self.live.as_ref().map(LiveDashboard::spec)
    }

    /// The saved version the chart was stepped back to and has not saved, by
    /// its id in the store.
    #[must_use]
    pub fn stepped_back_to(&self) -> Option<&str> {
        self.stepped_back.as_ref().map(|s| s.id.as_str())
    }

    /// The saved version the Versions panel's cursor has drawn in place of the
    /// chart, by its id, when the store recorded it, and the kind it recorded
    /// it as: `None` with the chart drawn as it is.
    #[must_use]
    pub fn shown_version(
        &self,
    ) -> Option<(
        &str,
        std::time::SystemTime,
        brightfield_protocol::chart_history::HistoryKind,
    )> {
        self.version_shown
            .as_ref()
            .map(|v| (v.id.as_str(), v.at, v.kind))
    }

    /// **What each tile is called, by the path of the plot it draws**: the
    /// column a tile bins, and `Map` for the hero that draws a coordinate pair.
    /// What the Versions panel leads a change with.
    #[must_use]
    pub fn tile_names(&self) -> Vec<(String, String)> {
        self.composed
            .plots
            .iter()
            .enumerate()
            .filter_map(|(i, plot)| {
                let facts = self.tile_columns.get(i)?;
                let name = if facts.paired.is_some() {
                    "Map".to_string()
                } else {
                    facts.column.clone()
                };
                Some((plot.path.clone(), name))
            })
            .collect()
    }

    /// **What a Save would change in the chart file**, as the changes between
    /// the text on disk and the text the held edits would write, into the
    /// version stepped back to where there is one: the Versions panel's row for
    /// the change not yet saved, worded as a listed version is.
    ///
    /// Reads the text a Save reads and places the edits as a Save places them,
    /// and writes nothing. An edit the text cannot take, or a text that cannot
    /// be read, leaves the list empty: the Save's own refusal says why.
    #[must_use]
    pub fn unsaved_changes(
        &self,
        target: &std::path::Path,
    ) -> Vec<brightfield_protocol::ChartChange> {
        let Some(text) = std::fs::read_to_string(target).ok().or_else(|| {
            self.spec_path
                .as_ref()
                .and_then(|from| std::fs::read_to_string(from).ok())
        }) else {
            return Vec::new();
        };
        let mut placed = self
            .stepped_back
            .as_ref()
            .map_or_else(|| text.clone(), |stepped| stepped.text.clone());
        for edit in &self.pending_edits {
            match write_chart_edit(&placed, edit) {
                Ok(next) => placed = next,
                Err(_) => return Vec::new(),
            }
        }
        brightfield_protocol::chart_history::changes_between(&text, &placed)
    }

    /// What `edit` is about, in words a reader who never saw a plot path can
    /// follow: the edit and the tile it was made on, by the column the tile
    /// draws, or the edit alone for a plot no tile is recorded for.
    pub(super) fn describe_edit(&self, edit: &ChartEdit) -> String {
        let plot = edit.plot_path();
        let tile = self
            .composed
            .plots
            .iter()
            .position(|p| p.path == plot)
            .and_then(|i| self.tile_columns.get(i));
        match tile {
            Some(facts) => format!("{} on the {} tile", edit.summary(), facts.column),
            None => edit.summary(),
        }
    }

    /// **Move the Versions panel's cursor a row and draw the chart as the
    /// version it moves to**, older for `down` and newer for not.
    ///
    /// The version is drawn as a preview, as the shelf draws a column under its
    /// cursor: the page is loaded from the version's text, the page it replaced
    /// is kept for [`Self::return_to_now`], and no edit is added to what Save
    /// writes, so the window's unsaved mark is as it was. A move past the
    /// oldest or the newest row leaves the cursor where it is
    /// (`j_and_k_move_the_cursor_and_draw_the_chart_as_the_version_under_it`).
    ///
    /// A version the store will not give up, whose text does not read as a
    /// chart, or that the engine will not load is not drawn: the chart stays as
    /// it was and [`Self::chart_fault`] says why under [`VERSION_REFUSED`]. The
    /// cursor stays on its row, so the next move goes past it. Returns whether
    /// the chart was drawn as the version.
    pub fn move_version_cursor(&mut self, down: bool) -> bool {
        let Some(row) = self.versions.move_cursor(down) else {
            return false;
        };
        match self.versions.read_version(&row.id) {
            Ok(text) => self.show_version(&row.id, row.at, row.recorded, &text),
            Err(why) => {
                self.refuse_version(why);
                false
            }
        }
    }

    /// Draw the chart as the version `id`, recorded `at` as `kind` with `text`,
    /// keeping the page drawn before the cursor first moved. See
    /// [`Self::move_version_cursor`].
    fn show_version(
        &mut self,
        id: &str,
        at: std::time::SystemTime,
        kind: brightfield_protocol::chart_history::HistoryKind,
        text: &str,
    ) -> bool {
        // A column kept while its page loads is on the page a version replaces.
        self.settle_shelf_keep();
        self.drop_shelf_preview();
        if self.version_shown.as_ref().is_some_and(|v| v.id == id) {
            return true;
        }
        let ResolvedVersionSpec {
            spec,
            named_chart_paths,
            snapshot_dir,
        } = match version_spec(
            text,
            VersionSpecContext {
                file: self.spec_path.as_deref(),
                drawn: self.drawn_over.as_ref(),
                step_rows: &self.kept_step_rows,
                fallback_proto_dir: self.versions.source_dir(),
                confined: self.protocol_confined,
            },
        ) {
            Ok(parsed) => parsed,
            Err(e) => {
                self.refuse_version(format!("This version's text is not a valid chart: {e}"));
                return false;
            }
        };
        match self.rebuild_with_named_charts(spec, named_chart_paths) {
            Ok((live, composed)) => {
                let (shown_live, shown_drags) = self.replace_live(live);
                let shown_composed = std::mem::replace(&mut self.composed, composed);
                // The page kept is the one drawn before the cursor first
                // moved, not the version drawn before this one. Dropping
                // `previous` after `replace_live` also releases any temporary
                // snapshot folder owned by the replaced preview.
                let (kept, kept_drags) = match self.version_shown.take() {
                    Some(previous) => (previous.kept, previous.kept_drags),
                    None => match shown_live {
                        Some(live) => ((live, shown_composed), shown_drags),
                        None => return false,
                    },
                };
                self.version_shown = Some(VersionShown {
                    id: id.to_string(),
                    at,
                    kind,
                    kept,
                    kept_drags,
                    snapshot_dir,
                });
                // A refusal named the version drawn before this one.
                self.interaction_fault = None;
                self.publish_grid_condition();
                self.canvas.invalidate();
                true
            }
            Err(e) => {
                self.refuse_version(e);
                false
            }
        }
    }

    /// Leave the chart as it is drawn and say why a version was not drawn.
    /// `why` can carry the engine's or the parser's words after
    /// Brightfield's, so the banner says its first line and the log the rest.
    fn refuse_version(&mut self, why: String) {
        self.interaction_fault = Some(ChartFault::engine(VERSION_REFUSED, why));
    }

    /// **Draw the chart as it was before the Versions panel's cursor moved**:
    /// the page kept when it first moved is put back, with the viewport and ink
    /// mode the window has now carried onto it, and the cursor leaves the rows.
    /// The edits held and the unsaved mark are as they were, because drawing a
    /// version changed neither. Returns whether a version was drawn to leave.
    pub fn return_to_now(&mut self) -> bool {
        self.versions.clear_cursor();
        let Some(shown) = self.version_shown.take() else {
            return false;
        };
        let snapshot_dir = shown.snapshot_dir;
        self.put_back(shown.kept, shown.kept_drags);
        drop(snapshot_dir);
        true
    }

    /// **Step the chart back to the version under the Versions panel's
    /// cursor, as an unsaved edit**, which Save writes.
    ///
    /// The version is left drawn, the window is marked unsaved, and the chart
    /// file is as it was until Save, which writes the version's text
    /// ([`Self::save_chart_at`];
    /// `enter_steps_back_as_an_unsaved_edit_and_save_writes_the_versions_bytes`). The change it steps over —
    /// the edits held and any step back before it — is put on the undo stack
    /// as one edit, so `u` draws the chart with it again and holds it as it
    /// stood. A version that cannot be drawn is not stepped back to, and says
    /// why as [`Self::move_version_cursor`] does. Returns whether it stepped
    /// back.
    pub fn step_back_to_cursor(&mut self) -> bool {
        let Some((id, at, kind)) = self
            .versions
            .cursor_row()
            .map(|(_, row)| (row.id.clone(), row.at, row.recorded))
        else {
            return false;
        };
        let text = match self.versions.read_version(&id) {
            Ok(text) => text,
            Err(why) => {
                self.refuse_version(why);
                return false;
            }
        };
        if !self.show_version(&id, at, kind, &text) {
            return false;
        }
        let Some(shown) = self.version_shown.take() else {
            return false;
        };
        if let Some(dir) = shown.snapshot_dir {
            self.kept_step_dirs.push(dir);
        }
        let before = shown.kept.0.spec().clone();
        let before_named_chart_paths = shown.kept.0.named_chart_paths().to_vec();
        let words = format!(
            "stepped back to the version {} at {}",
            crate::versions::as_words(kind),
            self.versions.time_words(at)
        );
        let unstep = Unstep {
            pending: std::mem::take(&mut self.pending_edits),
            stepped: self.stepped_back.take(),
        };
        self.shelf_undo.push(
            before,
            KeptShelfEdit {
                words: words.clone(),
                added: 0,
                unstep: Some(unstep),
                before_named_chart_paths,
                waiting_step: None,
                added_protocol_table: false,
            },
        );
        self.exploratory_moves
            .push(super::ExploratoryMove::ChartTweak { summary: words });
        self.stepped_back = Some(SteppedBack { id, text });
        self.versions.clear_cursor();
        // The version's page, drawn from a fresh session, is now the kept one.
        self.forget_gestures();
        self.register_seeded_selections();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{version_spec, VersionSpecContext};

    /// A dashboard's version may name saved charts, as its file may: its text
    /// reads as a chart once each name is replaced by the chart it names in the
    /// Protocol's `charts/` folder.
    #[test]
    fn a_dashboard_version_naming_a_chart_reads_as_the_chart_it_names() {
        let dir = tempfile::tempdir().expect("a folder");
        let charts = dir
            .path()
            .join(brightfield_model::panel_capture::CHARTS_DIR);
        std::fs::create_dir_all(&charts).expect("the charts folder");
        std::fs::write(
            charts.join("a.yaml"),
            "data:\n  t:\n    - { x: 1, y: 2 }\nplot:\n  - mark: dot\n    \
             data: { from: t }\n    x: x\n    y: y\n",
        )
        .expect("the chart writes");
        let file = dir.path().join("dashboards").join("d.yaml");
        let text = "vconcat:\n  - chart: a\n";
        assert!(
            brightfield_spec::parse_spec(text, brightfield_spec::Format::Yaml).is_err(),
            "the parser reads a chart's name on its own"
        );
        let resolved = version_spec(
            text,
            VersionSpecContext {
                file: Some(&file),
                drawn: None,
                step_rows: &[],
                fallback_proto_dir: None,
                confined: false,
            },
        )
        .expect("the version reads as a chart");
        let (spec, named) = (resolved.spec, resolved.named_chart_paths);
        assert!(
            spec.data.contains_key("t"),
            "the named chart's data is merged"
        );
        assert_eq!(named, ["root/vconcat[0]"]);

        // A file under `dashboards/tables/` is a table's copy, in no folder
        // charts are read from: its text is read as it is.
        let copy = dir.path().join("dashboards").join("tables").join("d.yaml");
        assert!(
            version_spec(
                text,
                VersionSpecContext {
                    file: Some(&copy),
                    drawn: None,
                    step_rows: &[],
                    fallback_proto_dir: None,
                    confined: false,
                },
            )
            .is_err(),
            "a table copy's version was resolved against a folder it is not in"
        );
    }

    /// A saved chart's version reads its tables by name, as its file does:
    /// it is drawn over the rows its file was opened over.
    #[test]
    fn a_saved_charts_version_is_drawn_over_the_rows_its_file_was() {
        let dir = tempfile::tempdir().expect("a folder");
        let rows = dir.path().join("prices.csv");
        std::fs::write(&rows, "price,beds\n10,1\n").expect("the rows");
        let drawn = crate::dashboard_file::DrawnOver {
            charts_dir: dir
                .path()
                .join(brightfield_model::panel_capture::CHARTS_DIR),
            rows: vec![("prices".to_string(), rows)],
        };
        let file = dir.path().join("charts").join("a.yaml");
        let text = "plot:\n  - mark: dot\n    data: { from: prices }\n    x: price\n    y: beds\n";
        let resolved = version_spec(
            text,
            VersionSpecContext {
                file: Some(&file),
                drawn: Some(&drawn),
                step_rows: &[],
                fallback_proto_dir: None,
                confined: false,
            },
        )
        .expect("the version reads");
        let (spec, named) = (resolved.spec, resolved.named_chart_paths);
        assert!(spec.data.contains_key("prices"), "the table has no rows");
        assert!(named.is_empty());
    }

    /// Swapping the live session via `show_version` and restoring it via
    /// `return_to_now` clears cached `page_inputs` so the incoming spec's
    /// inputs (including newly added ones and seeded menu values) rebuild.
    #[test]
    fn show_version_and_return_to_now_rebuild_page_inputs() {
        const NOW_SPEC: &str = "\
params:
  f: { select: intersect }
data:
  t:
    - { grp: A, x: 1, y: 10 }
    - { grp: B, x: 2, y: 20 }
vconcat:
  - input: menu
    as: $f
    from: t
    column: grp
  - plot:
      - mark: dot
        data: { from: t, filterBy: $f }
        x: x
        y: y
    width: 300
    height: 180
";
        const VERSION_SPEC: &str = "\
params:
  f: { select: intersect }
data:
  t:
    - { grp: A, x: 1, y: 10 }
    - { grp: B, x: 2, y: 20 }
vconcat:
  - input: menu
    as: $f
    from: t
    column: grp
    value: A
  - input: search
    as: $f
    from: t
    column: grp
  - plot:
      - mark: dot
        data: { from: t, filterBy: $f }
        x: x
        y: y
    width: 300
    height: 180
";
        let mut live =
            crate::pipeline::LiveDashboard::load_str(NOW_SPEC, None).expect("initial live");
        let composed = live.present().expect("initial present");
        let mut doc = super::ChartDoc::empty();
        doc.open(composed);
        doc.attach_live(live);
        crate::inputs::sync_page_inputs(&mut doc);
        assert_eq!(doc.page_inputs.menus.len(), 1);
        assert!(doc.page_inputs.searches.is_empty());
        assert!(
            !doc.selection_active(),
            "unseeded initial spec starts with no active selections"
        );

        let shown = doc.show_version(
            "v1",
            std::time::SystemTime::UNIX_EPOCH,
            brightfield_protocol::chart_history::HistoryKind::Save,
            VERSION_SPEC,
        );
        assert!(shown, "version loads");
        assert!(
            doc.selection_active(),
            "previewed version's seeded menu value is tracked"
        );
        crate::inputs::sync_page_inputs(&mut doc);
        assert_eq!(
            doc.page_inputs.searches.len(),
            1,
            "incoming version's search input built"
        );

        assert!(doc.return_to_now(), "returns to original live session");
        assert!(
            !doc.selection_active(),
            "returning to an unseeded session must not leak the previewed version's selection"
        );
        crate::inputs::sync_page_inputs(&mut doc);
        assert_eq!(
            doc.page_inputs.menus.len(),
            1,
            "original menu rebuilt on return_to_now"
        );
        assert!(doc.page_inputs.searches.is_empty());
    }

    /// Previewing a version with a slider at the same component path and a
    /// different default value starts with fresh `IntervalDrags`, and returning
    /// to now restores the original session's drag handle.
    #[test]
    fn show_version_scopes_interval_drags_and_restores_on_return_to_now() {
        const NOW_SPEC: &str = "\
params:
  q: { select: intersect }
data:
  t:
    - { v: 10, y: 1 }
    - { v: 50, y: 2 }
    - { v: 100, y: 3 }
vconcat:
  - input: slider
    select: interval
    as: $q
    from: t
    column: v
    value: 90
  - plot:
      - mark: dot
        data: { from: t, filterBy: $q }
        x: v
        y: y
    width: 300
    height: 180
";
        const VERSION_SPEC: &str = "\
params:
  q: { select: intersect }
data:
  t:
    - { v: 10, y: 1 }
    - { v: 50, y: 2 }
    - { v: 100, y: 3 }
vconcat:
  - input: slider
    select: interval
    as: $q
    from: t
    column: v
    value: 30
  - plot:
      - mark: dot
        data: { from: t, filterBy: $q }
        x: v
        y: y
    width: 300
    height: 180
";
        let mut live =
            crate::pipeline::LiveDashboard::load_str(NOW_SPEC, None).expect("initial live");
        let composed = live.present().expect("initial present");
        let mut doc = super::ChartDoc::empty();
        doc.open(composed);
        doc.attach_live(live);
        let key = doc.composed.intervals[0].key().to_string();
        doc.interval_drags.note(&key, 75.0);
        assert_eq!(doc.interval_drags.peek(&key), Some(75.0));

        assert!(doc.show_version(
            "v1",
            std::time::SystemTime::UNIX_EPOCH,
            brightfield_protocol::chart_history::HistoryKind::Save,
            VERSION_SPEC,
        ));
        assert_eq!(
            doc.interval_drags.peek(&key),
            None,
            "preview starts with fresh drag handles instead of reusing outgoing 75.0"
        );
        assert_eq!(doc.interval_drags.shown(&key, 30.0), 30.0);

        assert!(doc.return_to_now());
        assert_eq!(
            doc.interval_drags.peek(&key),
            Some(75.0),
            "returning to now restores the original session's drag handle"
        );
    }

    /// Under confinement (`confined = true`), `version_spec` refuses views in
    /// the run database that read external files outside the Protocol folder
    /// and does not create `.grid/` inside the Protocol folder. On a read-only
    /// Protocol folder, `version_spec` still binds run tables via a temp
    /// snapshot directory.
    #[test]
    fn version_spec_confines_untrusted_db_and_reads_readonly_protocol_dir() {
        let outside = tempfile::tempdir().expect("outside dir");
        let secret_csv = outside.path().join("secret.csv");
        std::fs::write(&secret_csv, "x,y\n1,99\n").expect("secret csv");

        let proto = tempfile::tempdir().expect("proto dir");
        std::fs::create_dir_all(proto.path().join("build")).expect("build dir");
        std::fs::create_dir_all(proto.path().join("charts")).expect("charts dir");
        std::fs::write(
            proto.path().join("arcform.yaml"),
            "name: confined_test\ndb: build/db.duckdb\nsteps: []\n",
        )
        .expect("manifest");
        let db_path = proto.path().join("build/db.duckdb");
        {
            let conn = duckdb::Connection::open(&db_path).expect("open db");
            conn.execute_batch(&format!(
                "CREATE TABLE safe_tbl AS SELECT 1 AS x, 2 AS y; \
                 CREATE VIEW evil_view AS SELECT * FROM read_csv_auto('{}');",
                secret_csv.to_string_lossy().replace('\'', "''")
            ))
            .expect("seed db");
        }
        let chart_file = proto.path().join("charts/c.yaml");

        // 1. Confined read of `evil_view` must not bind the external-file view
        //    and must not create `.grid/` inside `proto`.
        let evil_yaml = "plot:\n  - mark: dot\n    data: { from: evil_view }\n    x: x\n    y: y\n";
        let evil_resolved = version_spec(
            evil_yaml,
            VersionSpecContext {
                file: Some(&chart_file),
                drawn: None,
                step_rows: &[],
                fallback_proto_dir: None,
                confined: true,
            },
        )
        .expect("parses");
        assert!(
            !evil_resolved.spec.data.contains_key("evil_view"),
            "confined version_spec must refuse external-file view in untrusted DB"
        );
        assert!(
            !proto.path().join(crate::model_inspector::GRID_DIR).exists(),
            "version_spec must not create .grid inside Protocol dir"
        );

        // 2. Fallback Protocol dir resolves run tables even when `file` is a
        //    scratch spec outside `dashboards/` and `charts/`.
        let scratch_file = outside.path().join("generated_scratch.yaml");
        let safe_yaml = "plot:\n  - mark: dot\n    data: { from: safe_tbl }\n    x: x\n    y: y\n";
        let fallback_resolved = version_spec(
            safe_yaml,
            VersionSpecContext {
                file: Some(&scratch_file),
                drawn: None,
                step_rows: &[],
                fallback_proto_dir: Some(proto.path()),
                confined: false,
            },
        )
        .expect("parses with fallback_proto_dir");
        assert!(
            fallback_resolved.spec.data.contains_key("safe_tbl"),
            "fallback_proto_dir must bind run tables for scratch generated specs"
        );

        // 3. On a read-only Protocol directory, `version_spec` still binds
        //    `safe_tbl` using a temporary snapshot directory.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let orig = std::fs::metadata(proto.path()).expect("meta").permissions();
            std::fs::set_permissions(proto.path(), std::fs::Permissions::from_mode(0o555))
                .expect("chmod 555");
            let res = version_spec(
                safe_yaml,
                VersionSpecContext {
                    file: Some(&chart_file),
                    drawn: None,
                    step_rows: &[],
                    fallback_proto_dir: None,
                    confined: false,
                },
            );
            std::fs::set_permissions(proto.path(), orig).expect("restore perms");
            let safe_resolved = res.expect("parses on read-only dir");
            assert!(
                safe_resolved.spec.data.contains_key("safe_tbl"),
                "version_spec must bind run tables on a read-only Protocol folder"
            );
            assert!(
                safe_resolved.snapshot_dir.is_some(),
                "snapshot_dir must be returned to keep temp Parquet alive"
            );
        }

        // 4. Previewing a version backed by a run-table snapshot via
        //    `show_version` and calling `return_to_now` drops the temporary
        //    snapshot directory instead of keeping it in `kept_step_dirs`.
        const BASE_SPEC: &str = "data:\n  base:\n    - { x: 1, y: 2 }\nplot:\n  - mark: dot\n    data: { from: base }\n    x: x\n    y: y\n";
        let mut live =
            crate::pipeline::LiveDashboard::load_str(BASE_SPEC, None).expect("initial live");
        let composed = live.present().expect("initial present");
        let mut doc = super::ChartDoc::empty();
        doc.open(composed);
        doc.attach_live(live);
        doc.spec_path = Some(chart_file);
        assert!(doc.show_version(
            "v_snap",
            std::time::SystemTime::UNIX_EPOCH,
            brightfield_protocol::chart_history::HistoryKind::Save,
            safe_yaml,
        ));
        let snap_path = doc
            .version_shown
            .as_ref()
            .and_then(|s| s.snapshot_dir.as_ref())
            .map(|d| d.path().to_path_buf())
            .expect("preview should hold snapshot_dir");
        assert!(snap_path.is_dir(), "snapshot dir exists during preview");
        assert!(doc.kept_step_dirs.is_empty());
        assert!(doc.return_to_now());
        assert!(
            doc.kept_step_dirs.is_empty(),
            "return_to_now must not push preview snapshot_dir into kept_step_dirs"
        );
        assert!(
            !snap_path.exists(),
            "return_to_now must drop and remove preview snapshot_dir"
        );
    }
}
