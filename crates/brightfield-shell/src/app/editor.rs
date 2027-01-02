//! Operation drafts, typed SQL steps, step removals, editor state, and grid-view recording.

use brightfield_engine::coordinator::Interaction;
use brightfield_spec::analysis::ComponentPath;

use super::interact::conjunctive_selection_names;
use super::{ChartDoc, GRID_CONTRIBUTOR};

/// **An operation being made**: which operation, its draft as it stands, and
/// where it was started from. It lives on the document from the start to the
/// keep or the Esc, so the grid, the inspector and the window read one state.
#[derive(Clone, Debug)]
pub struct Making {
    /// The operation.
    pub spec: &'static crate::operation_ui::OperationUi,
    /// Its draft as it stands.
    pub draft: crate::operation_ui::Draft,
    /// Where it was started from.
    pub start: crate::operation_ui::Start,
    /// The column it was started on, when it was started on one.
    pub column: Option<String>,
    /// The kept step it corrects, when it was started over the grid of a kept
    /// step of the same operation: keeping it replaces that step in place.
    pub corrects: Option<String>,
    /// What the draft was begun from, for its suggestions and its form.
    pub with: crate::operation_ui::BegunWith,
    /// What its in-place field offers for the value being typed.
    pub suggestions: Vec<String>,
    /// The suggestion the arrow keys are on.
    pub suggestion: Option<usize>,
    /// Whether the value its in-place field edits is selected whole, as it is
    /// when the field opens on a value or Tab moves to one: the first text
    /// typed replaces it, and Backspace empties it.
    pub whole: bool,
    /// The answer to the draft as it stands, once it has come, for its form.
    pub answer: Option<crate::operation_ui::DraftAnswer>,
    /// What its form asked for on the last frame it was drawn.
    pub form_event: crate::operation_ui::FormEvent,
    /// Interactive grid-editing state while making `patch-rows`.
    pub patch: Option<crate::operation_ui::patch_rows::PatchState>,
    /// The Protocol's folder, when it has one: what a destination is relative to.
    pub protocol_dir: Option<std::path::PathBuf>,
    /// The destination the Destination modal last gave it, with the saved credential
    /// set picked there. Its form may have changed the path since: ask
    /// [`Making::credential_for`].
    pub destination: Option<crate::destination_picker::ChosenDestination>,
    /// The saved step the draft edits in place, when it was opened from one: keeping
    /// it rewrites that step through arc and keeps no new step.
    pub edits: Option<SavedEdit>,
}

/// **A saved step open in its operation's form**, as it stood when the form opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedEdit {
    /// The step's name.
    pub step: String,
    /// The entries of the Protocol file's `secrets:` the step names.
    pub secrets: Vec<String>,
    /// The saved credential set those entries stand for on this computer, by its id
    /// in the vault, when they stand for one.
    pub credential: Option<String>,
    /// Where the step writes.
    pub destination: String,
}

impl Making {
    /// The saved credential set picked for `path`, by its id in the vault, when `path`
    /// is still in the store it was picked for.
    #[must_use]
    pub fn credential_for(&self, path: &str) -> Option<&str> {
        use crate::destination_picker::RemoteService;
        let chosen = self.destination.as_ref()?;
        let store = RemoteService::of_address(path)?;
        (RemoteService::of_address(&chosen.path) == Some(store))
            .then_some(chosen.credential.as_deref())
            .flatten()
    }

    /// **Where the draft writes as it stands, with the saved credential set
    /// that still goes with it**: what a kept step holds for its Save. `None`
    /// when no set was picked, or the path has since left the store the set
    /// was picked for.
    #[must_use]
    pub fn chosen_destination(&self) -> Option<crate::destination_picker::ChosenDestination> {
        let picked = self.destination.as_ref()?;
        let store = crate::destination_picker::RemoteService::of_address(&picked.path)?;
        self.draft
            .values
            .iter()
            .map(|(_, value)| value)
            .find(|value| {
                crate::destination_picker::RemoteService::of_address(value) == Some(store)
            })
            .and_then(|path| {
                Some(crate::destination_picker::ChosenDestination {
                    path: path.clone(),
                    credential: Some(self.credential_for(path)?.to_string()),
                })
            })
    }

    /// **The form the operation asks with now**, when it has one: always for an
    /// operation kept on Enter, and for one kept at once only while it corrects its
    /// kept step. The first draft of an operation kept at once asks for nothing, so
    /// an edit made in a form while it is read would be kept without Enter
    /// (`dedupe_rows_shows_no_form_before_its_step_is_kept`).
    #[must_use]
    pub fn form(
        &self,
    ) -> Option<
        fn(
            &mut crate::operation_ui::Draft,
            &mut egui::Ui,
            &crate::operation_ui::FormCx<'_>,
        ) -> crate::operation_ui::FormEvent,
    > {
        let asks = self.spec.keeps == crate::operation_ui::Keeps::OnEnter
            || self.corrects.is_some()
            || self.edits.is_some();
        self.spec.form.filter(|_| asks)
    }
}

/// What the Editor drew on a frame: its title, its text, and whether the text
/// could be edited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorDrawn {
    /// The pane's title: a file's name, or a step's.
    pub title: String,
    /// The text on the surface.
    pub text: String,
    /// Whether the surface was read-only.
    pub read_only: bool,
}

/// One piece of work a Save records through arc
/// ([`ChartDoc::pending_in_order`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PendingWork {
    /// The applied grid view: its condition, then its order.
    View,
    /// The kept statement of this name.
    Typed(String),
    /// The removal of the recorded step of this name.
    Remove(String),
}

/// How a step kept and not yet saved is named to a reader, in the close
/// question and on the version a close without saving keeps: `SQL step ·
/// <name>` for a statement, and `<long name> · <name>` for a step an operation
/// made.
pub(super) fn kept_words(step: &crate::typed_sql::TypedStep) -> String {
    if step.check.is_some() {
        return format!("check \u{b7} {}", step.name);
    }
    if step.command.is_some() {
        return format!("command \u{b7} {}", step.name);
    }
    if let Some(op) = &step.operator {
        let bare = op
            .op_ref
            .split_once('@')
            .map_or(op.op_ref.as_str(), |(name, _)| name);
        return format!("{bare} \u{b7} {}", step.name);
    }
    match &step.operation {
        Some(request) => format!("{} \u{b7} {}", request.long_name, step.name),
        None => format!("SQL step \u{b7} {}", step.name),
    }
}

/// How a step removed and not yet saved is named to a reader: in the close
/// question, and on the version a close without saving keeps.
pub(super) fn removal_words(step: &str) -> String {
    format!("Removed step \u{b7} {step}")
}

impl ChartDoc {
    /// The SQL of the step in front, as its name and its text, when the
    /// canvas holds the grid of a step whose SQL the Editor shows.
    #[must_use]
    pub fn step_sql(&self) -> Option<&(String, String)> {
        self.step_sql.as_ref()
    }

    /// Set the SQL of the step in front, or that there is no such step. Answers
    /// whether it changed.
    pub(crate) fn set_step_sql(&mut self, sql: Option<(String, String)>) -> bool {
        let changed = self.step_sql != sql;
        let arrived = changed && sql.is_some();
        self.step_sql = sql;
        if arrived && self.editor_buffer.is_none() {
            self.editor_file_override = None;
        }
        changed
    }

    /// Whether the window holds a Protocol to save, and whether Save can act
    /// on it now; `None` with no Protocol.
    #[must_use]
    pub fn protocol_save(&self) -> Option<bool> {
        self.protocol_save
    }

    /// Set what [`Self::protocol_save`] answers. Answers whether it changed.
    pub(crate) fn set_protocol_save(&mut self, save: Option<bool>) -> bool {
        let changed = self.protocol_save != save;
        self.protocol_save = save;
        changed
    }

    /// The operation being made, while one is.
    #[must_use]
    pub fn making(&self) -> Option<&Making> {
        self.making.as_ref()
    }

    /// The operation being made, to edit its draft.
    pub fn making_mut(&mut self) -> Option<&mut Making> {
        self.making.as_mut()
    }

    /// Begin making `making`, in place of an operation already being made.
    pub(crate) fn set_making(&mut self, making: Making) {
        self.making = Some(making);
    }

    /// Stop making the operation, and answer what it was.
    pub(crate) fn take_making(&mut self) -> Option<Making> {
        self.making.take()
    }

    /// The `check:` step form currently open, if any.
    #[must_use]
    pub const fn making_check(&self) -> Option<&crate::check_form::MakingCheck> {
        self.making_check.as_ref()
    }

    /// Mutable access to the open `check:` step form.
    pub fn making_check_mut(&mut self) -> Option<&mut crate::check_form::MakingCheck> {
        self.making_check.as_mut()
    }

    /// Open a `check:` step form on the document.
    pub(crate) fn set_making_check(&mut self, making: crate::check_form::MakingCheck) {
        self.making_check = Some(making);
    }

    /// Close the open `check:` step form and return it.
    pub(crate) fn take_making_check(&mut self) -> Option<crate::check_form::MakingCheck> {
        self.making_check.take()
    }

    /// The `command:` step form currently open, if any.
    #[must_use]
    pub const fn making_command(&self) -> Option<&crate::command_form::MakingCommand> {
        self.making_command.as_ref()
    }

    /// Mutable access to the open `command:` step form.
    pub fn making_command_mut(&mut self) -> Option<&mut crate::command_form::MakingCommand> {
        self.making_command.as_mut()
    }

    /// Open a `command:` step form on the document.
    pub(crate) fn set_making_command(&mut self, making: crate::command_form::MakingCommand) {
        self.making_command = Some(making);
    }

    /// Close the open `command:` step form and return it.
    pub(crate) fn take_making_command(&mut self) -> Option<crate::command_form::MakingCommand> {
        self.making_command.take()
    }

    /// The derive-by-example form currently open, if any.
    #[must_use]
    pub const fn making_by_example(&self) -> Option<&crate::by_example::MakingByExample> {
        self.making_by_example.as_ref()
    }

    /// Mutable access to the open derive-by-example form.
    pub fn making_by_example_mut(&mut self) -> Option<&mut crate::by_example::MakingByExample> {
        self.making_by_example.as_mut()
    }

    /// Open a derive-by-example form on the document.
    pub(crate) fn set_making_by_example(&mut self, making: crate::by_example::MakingByExample) {
        self.making_by_example = Some(making);
    }

    /// Close the open derive-by-example form and return it.
    pub(crate) fn take_making_by_example(&mut self) -> Option<crate::by_example::MakingByExample> {
        self.making_by_example.take()
    }

    /// The `op:` operator step form currently open, if any.
    #[must_use]
    pub const fn making_operator(&self) -> Option<&crate::operator_form::MakingOperator> {
        self.making_operator.as_ref()
    }

    /// Mutable access to the open `op:` operator step form.
    pub fn making_operator_mut(&mut self) -> Option<&mut crate::operator_form::MakingOperator> {
        self.making_operator.as_mut()
    }

    /// Open an `op:` operator step form on the document.
    pub(crate) fn set_making_operator(&mut self, making: crate::operator_form::MakingOperator) {
        self.making_operator = Some(making);
    }

    /// Close the open `op:` operator step form and return it.
    pub(crate) fn take_making_operator(&mut self) -> Option<crate::operator_form::MakingOperator> {
        self.making_operator.take()
    }

    /// The step settings form currently open, if any.
    #[must_use]
    pub const fn making_settings(&self) -> Option<&crate::step_settings::MakingSettings> {
        self.making_settings.as_ref()
    }

    /// Mutable access to the open step settings form.
    pub fn making_settings_mut(&mut self) -> Option<&mut crate::step_settings::MakingSettings> {
        self.making_settings.as_mut()
    }

    /// Open a step settings form on the document.
    pub(crate) fn set_making_settings(&mut self, making: crate::step_settings::MakingSettings) {
        self.making_settings = Some(making);
    }

    /// Close the open step settings form and return it.
    pub(crate) fn take_making_settings(&mut self) -> Option<crate::step_settings::MakingSettings> {
        self.making_settings.take()
    }

    /// Normalise Arrow's `Utf8` rendering of `TIMESTAMP` / `TIMESTAMPTZ` values
    /// (`2024-01-05T10:00:00Z`) to match DuckDB's `CAST(col AS VARCHAR)`
    /// (`2024-01-05 10:00:00+00`) so synthesized rules match preview output.
    fn normalise_duckdb_varchar(storage: Option<&str>, mut text: String) -> String {
        let Some(kind) = storage else {
            return text;
        };
        let upper = kind.to_ascii_uppercase();
        if !upper.starts_with("TIMESTAMP") {
            return text;
        }
        if text.as_bytes().get(10) == Some(&b'T') {
            text.replace_range(10..11, " ");
        }
        if upper.contains("TIME ZONE") {
            if let Some(stem) = text.strip_suffix('Z') {
                return format!("{stem}+00");
            }
            // DuckDB omits `:00` minutes on whole-hour UTC offsets (`+00`, `+10`).
            let bytes = text.as_bytes();
            if bytes.len() >= 6
                && matches!(bytes[bytes.len() - 6], b'+' | b'-')
                && bytes[bytes.len() - 5].is_ascii_digit()
                && bytes[bytes.len() - 4].is_ascii_digit()
                && &bytes[bytes.len() - 3..] == b":00"
            {
                text.truncate(bytes.len() - 3);
            }
        }
        text
    }

    /// Extract up to `max_rows` stored cell strings and storage types from a
    /// [`crate::data_grid::GridPage`].
    #[must_use]
    pub fn sample_from_grid_page(
        page: &crate::data_grid::GridPage,
        max_rows: usize,
    ) -> crate::by_example::ByExampleSample {
        let columns: Vec<String> = page.columns.iter().map(|c| c.name.clone()).collect();
        let column_types: Vec<Option<String>> =
            page.columns.iter().map(|c| c.storage.clone()).collect();
        let rows: Vec<Vec<Option<String>>> = page
            .rows
            .iter()
            .take(max_rows)
            .map(|row| {
                row.iter()
                    .enumerate()
                    .map(|(idx, cell)| {
                        if cell.ink == crate::data_grid::CellInk::Muted && cell.text == "NULL" {
                            None
                        } else {
                            let storage = column_types.get(idx).and_then(Option::as_deref);
                            Some(Self::normalise_duckdb_varchar(
                                storage,
                                cell.full().to_string(),
                            ))
                        }
                    })
                    .collect()
            })
            .collect();
        crate::by_example::ByExampleSample {
            columns,
            column_types,
            rows,
        }
    }

    /// Sample up to `max_rows` rows from `table` in the grid: from the live
    /// session when `loaded`, else from the active non-typed preview page when
    /// it matches `table`. Returns empty when an unrun step's preview was
    /// displaced by a draft preview (the caller then reads `table` directly
    /// through the Protocol's preview chain).
    #[must_use]
    pub fn sample_rows_for_by_example(
        &mut self,
        table: &str,
        loaded: bool,
        max_rows: usize,
    ) -> crate::by_example::ByExampleSample {
        if !loaded {
            if let Some(page) = self
                .grid_preview
                .as_ref()
                .filter(|p| !p.is_typed() && p.lost_line().is_none())
                .filter(|preview| preview.step().eq_ignore_ascii_case(table))
                .and_then(crate::data_grid::GridPreview::page)
            {
                return Self::sample_from_grid_page(page, max_rows);
            }
            return crate::by_example::ByExampleSample::default();
        }
        let mark = self
            .live_dashboard()
            .map_or(0, super::LiveDashboard::rows_mark);
        let view = self.grid_read_view().clone();
        if let Some(coordinator) = self.live_coordinator() {
            if let Ok(page) = crate::data_grid::fetch_page(
                coordinator.session(),
                mark,
                0..max_rows as u64,
                brightfield_engine::RowsAudience::Reader,
                &view,
            ) {
                return Self::sample_from_grid_page(&page, max_rows);
            }
        }
        crate::by_example::ByExampleSample::default()
    }

    /// What the Editor drew on the last frame it drew text: `None` before it
    /// has. It is left as it was while another tab is in front of the Editor.
    #[must_use]
    pub fn editor_drawn(&self) -> Option<&EditorDrawn> {
        self.editor_drawn.as_ref()
    }

    /// Record what the Editor drew this frame: the editor's to say.
    pub(crate) fn set_editor_drawn(&mut self, drawn: Option<EditorDrawn>) {
        if self.editor_drawn != drawn {
            self.editor_drawn = drawn;
        }
    }

    /// Record that the editor just wrote its buffer so the status band starts a
    /// fresh transient lifetime for `"editor-saved"`.
    pub(crate) fn note_editor_saved(&mut self) {
        self.editor_saved_notice = true;
    }

    /// The explicit file opened in the console's Editor tab (such as `tests.yaml`),
    /// overriding `spec_path` and read-only `step_sql`.
    #[must_use]
    pub fn editor_file_override(&self) -> Option<&std::path::Path> {
        self.editor_file_override.as_deref()
    }

    /// Open `path` directly in the console's Editor tab, or clear the override
    /// (`None`) to return to the document's chart spec or step SQL.
    pub(crate) fn set_editor_file_override(&mut self, path: Option<std::path::PathBuf>) {
        self.editor_file_override = path;
    }

    /// The file currently open in the console's Editor pane, whether clean or dirty.
    #[must_use]
    pub fn editor_open_path(&self) -> Option<&std::path::Path> {
        self.editor_open_path.as_deref()
    }

    /// Record the file currently open in the console's Editor pane.
    pub(crate) fn set_editor_open_path(&mut self, path: Option<std::path::PathBuf>) {
        if self.editor_open_path != path {
            self.editor_open_path = path;
        }
    }

    /// Consume the pending editor-saved notice flag.
    pub(crate) fn take_editor_saved(&mut self) -> bool {
        std::mem::take(&mut self.editor_saved_notice)
    }

    /// Record that the editor saved its text into the generated file this
    /// document was composed from, which no file of the Protocol's holds yet.
    /// The text came after any step back still held, so it is what a Save
    /// writes in place of that version
    /// (`text_typed_after_a_step_back_over_a_generated_chart_is_what_cmd_s_writes`).
    pub(crate) fn note_generated_text_saved(&mut self) {
        self.generated_text_saved = true;
        self.stepped_back = None;
    }

    /// Record that the editor saved its text into `path`, when that is the
    /// generated file of the chart a draft took the place of: the text is that
    /// chart's unsaved work while the draft is in view.
    pub(crate) fn note_text_saved_behind_draft(&mut self, path: &std::path::Path) {
        if let Some(behind) = self.behind_draft.as_mut().filter(|b| b.path == path) {
            behind.text_saved = true;
        }
    }

    /// Whether the editor saved text into the generated file of the chart a
    /// draft took the place of, and no Save has written it to the Protocol.
    pub(crate) fn text_saved_behind_draft(&self) -> bool {
        self.behind_draft.as_ref().is_some_and(|b| b.text_saved)
    }

    /// The spec file of the chart a draft took the place of, which an editor
    /// already open stays on.
    pub(crate) fn behind_draft_path(&self) -> Option<&std::path::Path> {
        self.behind_draft.as_ref().map(|b| b.path.as_path())
    }

    /// Take the record of the chart behind the draft, to put on the draft's
    /// next page with [`Self::put_behind_draft`]: opening a page clears it.
    pub(crate) fn take_behind_draft(&mut self) -> Option<super::BehindDraft> {
        self.behind_draft.take()
    }

    /// Put back what [`Self::take_behind_draft`] took.
    pub(crate) fn put_behind_draft(&mut self, behind: Option<super::BehindDraft>) {
        self.behind_draft = behind;
    }

    /// Whether text the editor saved is only in a generated file, for the close
    /// question to name.
    pub(crate) const fn generated_text_saved(&self) -> bool {
        self.generated_text_saved
    }

    /// Record the YAML editor's unsaved buffer, or that it has none: the
    /// editor's to say, whenever its buffer changes.
    pub(crate) fn set_editor_buffer(&mut self, buffer: Option<(std::path::PathBuf, String)>) {
        self.editor_buffer = buffer;
    }

    /// Mark the next save the editor performs as the window's, made away from
    /// the editor ([`crate::editor`]'s `save-spec`), and clear any report left.
    pub(crate) fn ask_editor_save(&mut self) {
        self.editor_save_ask = true;
        self.editor_save_report = None;
    }

    /// Whether the save the editor is performing was asked for by the window,
    /// clearing the ask.
    pub(crate) fn take_editor_save_ask(&mut self) -> bool {
        std::mem::take(&mut self.editor_save_ask)
    }

    /// Leave what a save the window asked for did, for the window to read.
    pub(crate) fn set_editor_save_report(&mut self, report: crate::editor::SaveReport) {
        self.editor_save_report = Some(report);
    }

    /// Take what the save the window asked the editor for did, if it ran.
    pub(crate) fn take_editor_save_report(&mut self) -> Option<crate::editor::SaveReport> {
        self.editor_save_ask = false;
        self.editor_save_report.take()
    }

    /// The YAML editor's buffer while it holds edits its file does not: the
    /// file it edits and its text.
    #[must_use]
    pub fn editor_buffer(&self) -> Option<&(std::path::PathBuf, String)> {
        self.editor_buffer.as_ref()
    }

    /// The statements kept from the palette and not yet saved, in the order
    /// the Protocol lays them out.
    #[must_use]
    pub fn typed_steps(&self) -> &[crate::typed_sql::TypedStep] {
        &self.typed
    }

    /// The order stamp the kept statement `name` was made with, against
    /// [`Self::grid_view_stamp`]: the lower was made first.
    #[must_use]
    pub fn typed_stamp(&self, name: &str) -> Option<u64> {
        let at = self.typed.iter().position(|s| s.name == name)?;
        self.typed_stamps.get(at).copied()
    }

    /// The order stamp the grid view was last applied with, against
    /// [`Self::typed_stamp`].
    #[must_use]
    pub const fn grid_view_stamp(&self) -> u64 {
        self.grid_view_stamp
    }

    fn take_stamp(&mut self) -> u64 {
        self.next_stamp += 1;
        self.next_stamp
    }

    /// **The work a Save records, in the order it was made**: the applied grid
    /// view, while some part of it is unrecorded, each kept statement and each
    /// step removed, by the order stamps they were made with.
    #[must_use]
    pub fn pending_in_order(&self) -> Vec<PendingWork> {
        let mut stamped: Vec<(u64, PendingWork)> = self
            .typed
            .iter()
            .zip(&self.typed_stamps)
            .map(|(step, stamp)| (*stamp, PendingWork::Typed(step.name.clone())))
            .chain(
                self.removing
                    .iter()
                    .map(|(step, stamp)| (*stamp, PendingWork::Remove(step.clone()))),
            )
            .collect();
        if self.grid_view_unrecorded() {
            stamped.push((self.grid_view_stamp, PendingWork::View));
        }
        stamped.sort_by_key(|(stamp, _)| *stamp);
        stamped.into_iter().map(|(_, work)| work).collect()
    }

    /// The kept statement `name` has been recorded as a step of the folder:
    /// it leaves the kept statements, and the window takes on the Protocol the
    /// folder holds now ([`Self::take_pending_settled`]).
    pub(crate) fn mark_typed_recorded(&mut self, name: &str) {
        let Some(at) = self.typed.iter().position(|s| s.name == name) else {
            return;
        };
        self.typed.remove(at);
        self.typed_stamps.remove(at);
        self.exploratory_moves.retain(
            |m| !matches!(m, super::ExploratoryMove::KeptStep { name: n, .. } if n == name),
        );
        self.pending_settled = true;
    }

    /// **The recorded steps removed from the spine and not yet saved**, in the
    /// order they were removed.
    #[must_use]
    pub fn removing_steps(&self) -> Vec<String> {
        self.removing.iter().map(|(step, _)| step.clone()).collect()
    }

    /// Whether the recorded step `name` is removed from the spine and not yet
    /// saved.
    #[must_use]
    pub fn is_removing(&self, name: &str) -> bool {
        self.removing.iter().any(|(step, _)| step == name)
    }

    /// **Remove the recorded step `name`, or take its removal back**: a step
    /// not yet removed is removed, as a draft a Save applies, and one already
    /// removed is put back. Answers whether the step is removed now.
    pub(crate) fn toggle_removal(&mut self, name: &str) -> bool {
        if let Some(at) = self.removing.iter().position(|(step, _)| step == name) {
            self.removing.remove(at);
            return false;
        }
        let stamp = self.take_stamp();
        self.removing.push((name.to_string(), stamp));
        true
    }

    /// The removal of the step `name` has been applied to the folder, or the
    /// step was gone from it already: it leaves the drafts, and the window
    /// takes on the Protocol the folder holds now
    /// ([`Self::take_pending_settled`]).
    pub(crate) fn mark_removal_recorded(&mut self, name: &str) {
        let Some(at) = self.removing.iter().position(|(step, _)| step == name) else {
            return;
        };
        self.removing.remove(at);
        self.pending_settled = true;
    }

    /// The steps removed and not yet saved, in words for the close question:
    /// `Removed step · name`.
    #[must_use]
    pub fn removal_lines(&self) -> Vec<String> {
        self.removing
            .iter()
            .map(|(step, _)| removal_words(step))
            .collect()
    }

    /// Keep `step` after the statements already kept.
    pub(crate) fn keep_typed(&mut self, step: crate::typed_sql::TypedStep) {
        let stamp = self.take_stamp();
        let name = step.name.clone();
        let summary = kept_words(&step);
        self.typed.push(step);
        self.typed_stamps.push(stamp);
        self.exploratory_moves
            .push(super::ExploratoryMove::KeptStep { name, summary });
    }

    /// Correct the kept statement `name`: it keeps its name and its place,
    /// and takes `statement`, reading `reads`. Its count, and the count of
    /// each statement kept after it, which may read it, are dropped to be
    /// taken again.
    pub(crate) fn replace_typed(&mut self, name: &str, statement: String, reads: Vec<String>) {
        let Some(at) = self.typed.iter().position(|s| s.name == name) else {
            return;
        };
        let step = &mut self.typed[at];
        step.statement = statement;
        step.reads = reads;
        // A statement typed over it is a statement, whatever made the step.
        step.operation = None;
        step.patch = None;
        step.operator = None;
        step.command = None;
        for step in &mut self.typed[at..] {
            step.rows = None;
        }
    }

    /// Correct the kept operator step `name` in place. Returns `true` when the
    /// kept step was found and replaced.
    pub(crate) fn replace_operator(
        &mut self,
        name: &str,
        operator: crate::typed_sql::OperatorStep,
    ) -> bool {
        let Some(at) = self.typed.iter().position(|s| s.name == name) else {
            return false;
        };
        let reads = operator.reads.iter().map(|a| a.name.clone()).collect();
        let step = &mut self.typed[at];
        step.statement.clear();
        step.reads = reads;
        step.operation = None;
        step.check = None;
        step.patch = None;
        step.operator = Some(operator);
        step.command = None;
        step.extensions.clear();
        for step in &mut self.typed[at..] {
            step.rows = None;
        }
        true
    }

    /// Correct the kept command step `name` in place: it keeps its name and
    /// its place, and takes `command`. Returns `true` when the kept step was
    /// found and replaced.
    pub(crate) fn replace_command(
        &mut self,
        name: &str,
        command: crate::command_form::CommandDraft,
    ) -> bool {
        let Some(at) = self.typed.iter().position(|s| s.name == name) else {
            return false;
        };
        let step = &mut self.typed[at];
        step.statement.clear();
        step.reads = command.declared_reads();
        step.operation = None;
        step.check = None;
        step.patch = None;
        step.operator = None;
        step.join_config = None;
        step.command = Some(command);
        step.extensions.clear();
        for step in &mut self.typed[at..] {
            step.rows = None;
        }
        true
    }

    /// Correct the kept step `name` to the operation `request`, whose model
    /// arc writes as `model`: it keeps its name and its place. Its count, and
    /// the count of each step kept after it, which may read it, are dropped to
    /// be taken again.
    pub(crate) fn replace_draft(
        &mut self,
        name: &str,
        request: crate::operation::StepRequest,
        model: String,
        extensions: Vec<String>,
        patch: Option<crate::typed_sql::PatchStep>,
        join_config: Option<crate::typed_sql::KeptJoinStep>,
    ) {
        let Some(at) = self.typed.iter().position(|s| s.name == name) else {
            return;
        };
        let step = &mut self.typed[at];
        step.statement = model;
        step.reads = crate::typed_sql::tables_read(&request);
        step.operation = Some(request);
        step.operator = None;
        step.command = None;
        step.extensions = extensions;
        step.patch = patch;
        step.join_config = join_config;
        for step in &mut self.typed[at..] {
            step.rows = None;
        }
    }

    /// Hold `destination` as where the kept step `name` writes
    /// ([`crate::typed_sql::TypedStep::destination`]).
    pub(crate) fn set_kept_destination(
        &mut self,
        name: &str,
        destination: Option<crate::destination_picker::ChosenDestination>,
    ) {
        if let Some(step) = self.typed.iter_mut().find(|s| s.name == name) {
            step.destination = destination;
        }
    }

    /// **Take the kept step `name` back**: it leaves the kept steps, and no
    /// file is touched, since the step is in no file. A step no longer kept is left
    /// alone.
    ///
    /// # Errors
    ///
    /// The steps kept after it that read its table, each named, while there
    /// are such steps: they would read a table no step makes. Both stay kept
    /// (`a_kept_draft_another_reads_is_not_taken_back` in
    /// `tests/operation_keep.rs`).
    pub(crate) fn discard_kept(&mut self, name: &str) -> Result<(), Vec<String>> {
        let Some(at) = self.typed.iter().position(|s| s.name == name) else {
            return Ok(());
        };
        let produced: Vec<String> = if let Some(op) = &self.typed[at].operator {
            op.produces.iter().map(|a| a.name.clone()).collect()
        } else if let Some(command) = &self.typed[at].command {
            command.declared_produces()
        } else if self.typed[at].check.is_some() {
            Vec::new()
        } else {
            vec![name.to_string()]
        };
        let readers: Vec<String> = self.typed[at + 1..]
            .iter()
            .filter(|later| {
                produced.iter().any(|out| {
                    later.reads.iter().any(|t| t.eq_ignore_ascii_case(out))
                        || later.operator.as_ref().is_some_and(|op| {
                            op.reads.iter().any(|a| a.name.eq_ignore_ascii_case(out))
                        })
                })
            })
            .map(|later| later.name.clone())
            .collect();
        if !readers.is_empty() {
            return Err(readers);
        }
        self.typed.remove(at);
        self.typed_stamps.remove(at);
        self.exploratory_moves.retain(
            |m| !matches!(m, super::ExploratoryMove::KeptStep { name: n, .. } if n == name),
        );
        Ok(())
    }

    /// Note that the table the kept statement `name` makes holds `rows` rows.
    pub(crate) fn set_typed_rows(&mut self, name: &str, rows: u64) {
        if let Some(step) = self.typed.iter_mut().find(|s| s.name == name) {
            step.rows = Some(rows);
        }
    }

    /// Each kept step in words for the close question: `SQL step · <name>`
    /// for a statement, and `<long name> · <name>` for a step an operation
    /// made.
    #[must_use]
    pub fn typed_lines(&self) -> Vec<String> {
        self.typed.iter().map(kept_words).collect()
    }

    /// The unrecorded part of the grid view in words for the close question,
    /// or nothing when no part is unrecorded: `Grid view · where house_age = 28 · order by x`.
    #[must_use]
    pub fn grid_view_line(&self) -> Option<String> {
        if !self.grid_view_unrecorded() {
            return None;
        }
        let mut line = "Grid view".to_string();
        if let Some(c) = self.grid_condition_unrecorded() {
            line.push_str(&format!(" \u{b7} where {c}"));
        }
        if let Some(o) = &self.grid_view.order {
            line.push_str(&format!(" \u{b7} order by {o}"));
        }
        Some(line)
    }

    /// Apply `view` to the data grid. The grid's next draw reads through it;
    /// the cache is keyed on it, so no page read through the previous view is
    /// shown. An empty view shows the whole table and leaves nothing unrecorded.
    ///
    /// While a recorded condition is held ([`Self::grid_condition_held`]) the
    /// condition is not the caller's to change: `view`'s order is taken and
    /// the held condition kept. An empty order then leaves nothing unrecorded,
    /// so the view leaves the row and the window takes on the Protocol.
    pub fn apply_grid_view(&mut self, mut view: brightfield_engine::RowsView) {
        let old_cond = self
            .grid_condition_unrecorded()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let old_ord = self
            .views_are_steps
            .then_some(self.grid_view.order.as_deref())
            .flatten()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if self.grid_condition_held.is_some() {
            if view.order.is_none() {
                self.settle_grid_view();
                return;
            }
            view.condition.clone_from(&self.grid_view.condition);
        }
        self.grid_view = view;
        self.grid_view_stamp = self.take_stamp();
        if self.views_are_steps {
            if self.grid_condition_held.is_none() {
                let new_cond = self
                    .grid_view
                    .condition
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                if new_cond != old_cond {
                    match new_cond {
                        Some(cond) => {
                            self.exploratory_moves
                                .push(super::ExploratoryMove::GridFilter {
                                    previous: old_cond,
                                    summary: format!("filter {cond}"),
                                });
                        }
                        None => {
                            self.exploratory_moves.retain(|m| {
                                !matches!(m, super::ExploratoryMove::GridFilter { .. })
                            });
                        }
                    }
                }
            }
            let new_ord = self
                .grid_view
                .order
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            if new_ord != old_ord {
                match new_ord {
                    Some(ord) => {
                        self.exploratory_moves
                            .push(super::ExploratoryMove::GridSort {
                                previous: old_ord,
                                summary: format!("sort {ord}"),
                            });
                    }
                    None => {
                        self.exploratory_moves
                            .retain(|m| !matches!(m, super::ExploratoryMove::GridSort { .. }));
                    }
                }
            }
        }
        self.publish_grid_condition();
    }

    /// Restore the unrecorded grid-footer `where` filter to `previous` without
    /// pushing a new exploratory move (used by `Step back`).
    pub(crate) fn restore_grid_filter(&mut self, previous: Option<String>) {
        if self.grid_condition_held.is_some() {
            return;
        }
        self.grid_view.condition = previous;
        self.grid_view_stamp = self.take_stamp();
        self.publish_grid_condition();
    }

    /// Restore the unrecorded grid-footer `order by` sort to `previous` without
    /// pushing a new exploratory move (used by `Step back`).
    pub(crate) fn restore_grid_order(&mut self, previous: Option<String>) {
        if self.grid_condition_held.is_some() && previous.is_none() {
            self.settle_grid_view();
            return;
        }
        self.grid_view.order = previous;
        self.grid_view_stamp = self.take_stamp();
        self.publish_grid_condition();
    }

    /// Hand the applied grid condition to the charts: for each conjunctive
    /// selection the document has (one declared `select: crossfilter` or
    /// `select: intersect`, or one it filters by and does not declare), publish
    /// it as a clause under [`GRID_CONTRIBUTOR`], or retract it when the grid
    /// has no condition. A document with no such selection keeps the grid's
    /// view to the grid alone.
    ///
    /// The grid is not a plot, so no chart's own-clause exclusion matches its
    /// path: its clause narrows every chart, and only the grid retracts it.
    pub(super) fn publish_grid_condition(&mut self) {
        let Some(live) = self.live.as_ref() else {
            return;
        };
        let spec = live.spec();
        let names = conjunctive_selection_names(spec);
        let condition = self
            .grid_condition()
            .filter(|c| self.grid_condition_applies_to_spec(spec, c, &[]));
        for name in names {
            let contributor = ComponentPath(GRID_CONTRIBUTOR.to_string());
            // What the session holds is the record of what was published, so
            // a rebuilt session (which holds nothing) is brought up to date
            // and an unchanged condition costs no re-composite.
            let held = self
                .live
                .as_ref()
                .and_then(|l| l.held_clause(&name, &contributor));
            let wanted = condition
                .as_ref()
                .map(|c| brightfield_engine::SqlPredicate::Expr(c.clone()));
            if held == wanted.as_ref() {
                continue;
            }
            let interaction = match &condition {
                Some(c) => Interaction::Select {
                    name,
                    contributor,
                    predicate: brightfield_engine::SqlPredicate::Expr(c.clone()),
                },
                None => Interaction::ClearSelect { name, contributor },
            };
            self.apply_interaction(interaction);
        }
    }

    /// The clauses [`Self::publish_grid_condition`] would publish to a page
    /// loaded from `spec`. Where the page can be first composed under them
    /// ([`LiveDashboard::present_holding`](crate::pipeline::LiveDashboard::present_holding)
    /// says where it cannot), the publish that follows finds them held and
    /// does not compose it again
    /// (`a_rebuild_under_a_grid_filter_composes_once`).
    pub(super) fn grid_clauses_for(
        &self,
        spec: &brightfield_spec::ast::Spec,
    ) -> Vec<(String, ComponentPath, brightfield_engine::SqlPredicate)> {
        self.grid_clauses_for_with_dropped(spec, &[])
    }

    /// [`Self::grid_clauses_for`], also skipping the grid clause when it
    /// mentions a column in `extra_dropped` (used while previewing an
    /// `unpivot-table` waiting step before it joins `waiting_steps`).
    pub(super) fn grid_clauses_for_with_dropped(
        &self,
        spec: &brightfield_spec::ast::Spec,
        extra_dropped: &[String],
    ) -> Vec<(String, ComponentPath, brightfield_engine::SqlPredicate)> {
        let Some(condition) = self
            .grid_condition()
            .filter(|c| self.grid_condition_applies_to_spec(spec, c, extra_dropped))
        else {
            return Vec::new();
        };
        conjunctive_selection_names(spec)
            .into_iter()
            .map(|name| {
                (
                    name,
                    ComponentPath(GRID_CONTRIBUTOR.to_string()),
                    brightfield_engine::SqlPredicate::Expr(condition.clone()),
                )
            })
            .collect()
    }

    /// Whether the grid's `WHERE` expression `condition` can be evaluated
    /// against filtered marks in `spec` without referencing a column absent
    /// from any filtered mark's source schema or dropped by an unpivoted
    /// ancestor (`unpivot_under_grid_filter_skips_dropped_column_clause`,
    /// `chained_and_saved_unpivot_skip_dropped_column_grid_filters`).
    fn grid_condition_applies_to_spec(
        &self,
        spec: &brightfield_spec::ast::Spec,
        condition: &str,
        extra_dropped: &[String],
    ) -> bool {
        struct FilteredSchema {
            table: String,
            top_level: Vec<String>,
            struct_paths: Vec<Vec<String>>,
        }
        impl FilteredSchema {
            fn from_profiles(table: &str, profiles: &[brightfield_engine::ColumnProfile]) -> Self {
                let mut top_level = Vec::new();
                let mut struct_paths = Vec::new();
                for col in profiles {
                    if col.is_struct_field() {
                        struct_paths
                            .push(col.struct_path.iter().map(|s| s.to_lowercase()).collect());
                    } else {
                        top_level.push(col.name.to_lowercase());
                        for leaf in &col.struct_fields {
                            struct_paths
                                .push(leaf.struct_path.iter().map(|s| s.to_lowercase()).collect());
                        }
                    }
                }
                Self {
                    table: table.to_lowercase(),
                    top_level,
                    struct_paths,
                }
            }

            fn matches_parts(&self, parts: &[String]) -> bool {
                match parts {
                    [single] => self.top_level.contains(single),
                    [_, ..] => self.struct_paths.iter().any(|sp| sp == parts),
                    [] => false,
                }
            }

            fn contains_ref(&self, parts: &[String], grid_table: Option<&str>) -> bool {
                if self.matches_parts(parts) {
                    return true;
                }
                // Allow a leading table qualifier naming either this source or
                // the held grid table.
                if parts.len() >= 2
                    && (parts[0] == self.table || grid_table.is_some_and(|g| parts[0] == g))
                {
                    return self.matches_parts(&parts[1..]);
                }
                false
            }
        }

        let mut dropped: Vec<String> = extra_dropped.to_vec();
        let mut filtered_schemas: Vec<FilteredSchema> = Vec::new();
        let grid_table = self.grid_condition_held.as_deref().map(str::to_lowercase);
        let grid_cols: Vec<&str> = self
            .grid_condition_held
            .as_deref()
            .and_then(|t| self.layer_profiles.get(&t.to_lowercase()))
            .and_then(Option::as_ref)
            .map(|cols| cols.iter().map(|c| c.name.as_str()).collect())
            .unwrap_or_default();
        let step_for = |name: &str| {
            self.waiting_steps
                .iter()
                .chain(
                    self.shelf_preview
                        .as_ref()
                        .and_then(|p| p.waiting_step.as_ref()),
                )
                .find(|s| s.name.eq_ignore_ascii_case(name))
        };
        let max_hops = self.waiting_steps.len() + usize::from(self.shelf_preview.is_some());
        for mark in brightfield_sql::emit::collect_marks(spec) {
            let Some(brightfield_spec::ast::MarkData::From {
                source,
                filter_by: Some(_),
                ..
            }) = &mark.data
            else {
                continue;
            };
            // Walk waiting and currently-previewed ancestors to collect
            // dropped measure columns from any upstream `unpivot-table` step.
            let mut cur = source.as_str();
            for _ in 0..=max_hops {
                let Some(step) = step_for(cur) else {
                    break;
                };
                if step.request.long_name == "unpivot-table" {
                    if let Some(raw) = step
                        .request
                        .args
                        .iter()
                        .find(|(k, _)| k == "columns")
                        .map(|(_, v)| v.as_str())
                    {
                        if let Ok(cols) = serde_json::from_str::<Vec<String>>(raw) {
                            dropped.extend(cols);
                        }
                    }
                }
                cur = step.parent_table.as_str();
            }
            // Collect known top-level columns and struct leaf paths for this
            // filtered mark's source so unrecorded grid filters on columns
            // absent from a saved or chained unpivoted table are skipped too.
            let known_schema: Option<FilteredSchema> = step_for(source)
                .map(|s| FilteredSchema::from_profiles(source, &s.profiles))
                .or_else(|| {
                    self.layer_profiles
                        .get(&source.to_lowercase())
                        .and_then(Option::as_ref)
                        .map(|cols| FilteredSchema::from_profiles(source, cols))
                });
            if let Some(schema) = known_schema {
                if !schema.top_level.is_empty() || !schema.struct_paths.is_empty() {
                    if !grid_cols.is_empty() {
                        for gcol in &grid_cols {
                            let lower = gcol.to_lowercase();
                            if !schema.top_level.contains(&lower) {
                                dropped.push((*gcol).to_string());
                            }
                        }
                    }
                    filtered_schemas.push(schema);
                }
            }
        }
        if dropped.is_empty() && filtered_schemas.is_empty() {
            return true;
        }
        let Some(live) = self.live.as_ref() else {
            return true;
        };
        // Ask DuckDB's own SQL parser (`Session::condition_column_paths`) for
        // the full `COLUMN_REF` segment paths `condition` references so struct
        // paths (`category.margin`), non-ASCII column names, and SQL function
        // names (`year(day)`) are distinguished accurately
        // (`unpivot_under_grid_filter_skips_dropped_column_clause`). An
        // unparseable condition is skipped when columns were dropped.
        let Ok(referenced) = live.session().condition_column_paths(condition) else {
            return dropped.is_empty();
        };
        let dropped_lower: Vec<String> = dropped.iter().map(|c| c.to_lowercase()).collect();
        let is_dropped = |parts: &[String]| -> bool {
            match parts {
                [single] => dropped_lower.contains(single),
                [first, second, ..] => {
                    dropped_lower.contains(first)
                        || ((grid_table.as_deref() == Some(first.as_str())
                            || filtered_schemas.iter().any(|s| s.table == *first))
                            && dropped_lower.contains(second))
                }
                [] => false,
            }
        };
        for raw_parts in &referenced {
            let parts: Vec<String> = raw_parts.iter().map(|s| s.to_lowercase()).collect();
            if is_dropped(&parts) {
                return false;
            }
            if filtered_schemas
                .iter()
                .any(|schema| !schema.contains_ref(&parts, grid_table.as_deref()))
            {
                return false;
            }
        }
        true
    }

    /// The condition the grid shows, trimmed; nothing when it is blank.
    pub(super) fn grid_condition(&self) -> Option<String> {
        self.grid_view
            .condition
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(str::to_owned)
    }

    /// Whether some part of the applied grid view is in no file: the grid
    /// shows rows no file says it should.
    #[must_use]
    pub fn grid_view_unrecorded(&self) -> bool {
        self.views_are_steps
            && (self.grid_condition_unrecorded().is_some() || self.grid_view.order.is_some())
    }

    /// Say that a view applied to this document's grid is not a step: the
    /// rows are no table a manifest step makes, so a view only shows them,
    /// marks nothing unsaved and is recorded by no Save.
    pub fn set_views_are_steps(&mut self, are: bool) {
        self.views_are_steps = are;
    }

    /// Say that this document was opened past the chart file `chart`, which would not parse or
    /// load, and shows the generated dashboard in its place: a Save to `chart` replaces it with
    /// the generated text and its edits, keeping its own text as a version, and a close without
    /// saving keeps the edits made from the generated text.
    pub fn set_unread_chart(&mut self, chart: std::path::PathBuf) {
        self.unread_chart = Some(std::path::absolute(&chart).unwrap_or(chart));
    }

    /// Whether `target` is the chart file this document was opened past without adopting it.
    pub(super) fn unread(&self, target: &std::path::Path) -> bool {
        self.unread_chart.as_deref().is_some_and(|unread| {
            std::path::absolute(target).is_ok_and(|target| target.as_path() == unread)
        })
    }

    /// Whether a view or a kept statement on this document's grid is a step
    /// of the Protocol: false over rows no manifest step makes, such as a
    /// model's join ([`Self::set_views_are_steps`]).
    #[must_use]
    pub const fn views_are_steps(&self) -> bool {
        self.views_are_steps
    }

    /// The applied condition, when no file holds it.
    #[must_use]
    pub fn grid_condition_unrecorded(&self) -> Option<&str> {
        if !self.views_are_steps {
            return None;
        }
        self.grid_condition_held
            .is_none()
            .then_some(self.grid_view.condition.as_deref())
            .flatten()
    }

    /// The step a Save recorded the applied condition as, while the order it
    /// was applied with is not recorded yet: the table the order goes on, and
    /// the reason the `where` field is read-only.
    #[must_use]
    pub fn grid_condition_held(&self) -> Option<&str> {
        self.grid_condition_held.as_deref()
    }

    /// The applied condition has been recorded as the step `step`. With no
    /// order applied the whole view is recorded and leaves the row. With one,
    /// the grid goes on showing both: the condition reads as recorded and is
    /// held, and the order is recorded on `step`'s table next.
    pub fn mark_grid_condition_recorded(&mut self, step: String) {
        self.exploratory_moves
            .retain(|m| !matches!(m, super::ExploratoryMove::GridFilter { .. }));
        if self.grid_view.order.is_none() {
            self.settle_grid_view();
        } else {
            self.grid_condition_held = Some(step);
        }
    }

    /// The applied order has been recorded, and with it the rest of the view,
    /// which leaves the row.
    pub fn mark_grid_order_recorded(&mut self) {
        self.settle_grid_view();
    }

    fn settle_grid_view(&mut self) {
        self.grid_view = brightfield_engine::RowsView::default();
        self.grid_condition_held = None;
        self.exploratory_moves.retain(|m| {
            !matches!(
                m,
                super::ExploratoryMove::GridFilter { .. } | super::ExploratoryMove::GridSort { .. }
            )
        });
        self.pending_settled = true;
        // The charts follow what the grid's where field shows, which is
        // nothing now.
        self.publish_grid_condition();
    }

    /// Whether the applied view became fully recorded, or a kept statement
    /// was recorded, since this was last asked: what tells the window to take
    /// on the Protocol the folder holds now. Asking clears it.
    pub fn take_pending_settled(&mut self) -> bool {
        std::mem::take(&mut self.pending_settled)
    }

    /// What the grid laid out on this frame, if it drew — the read half of
    /// [`Self::table_drawn`].
    ///
    /// `None` for a frame that drew no table, which is the answer a caller
    /// wants: a rect left standing from a frame that did draw one would aim a
    /// readout at a table the reader is no longer looking at.
    #[must_use]
    pub fn grid_drawn(&self) -> Option<&crate::data_grid::TableDrawn> {
        self.table_drawn.as_ref()
    }

    /// How many tables the grid filed this frame — see [`Self::tables_filed`].
    #[must_use]
    pub const fn tables_filed(&self) -> usize {
        self.tables_filed
    }

    /// Forget the last frame's table record before this frame's grid draws.
    ///
    /// Called by the window once per frame, ahead of the canvas, so what the
    /// record holds afterwards is what this frame drew and nothing older.
    pub fn begin_grid_frame(&mut self) {
        self.table_drawn = None;
        self.tables_filed = 0;
    }

    /// Where the inspector's Column section drew the selected column's
    /// distribution bar on the last frame, while it drew one.
    #[must_use]
    pub fn column_bar_rect(&self) -> Option<egui::Rect> {
        self.column_bar
    }

    /// Forget the controls the last frame drew on this document before this
    /// frame draws any.
    ///
    /// Called by the window at the top of each frame, the front door's
    /// included, because the door and a canvas holding the graph draw no
    /// chart pane, and a record left standing would name a control that is
    /// not on the screen. These records are read into
    /// [`MeridianApp::named_controls`](crate::window::MeridianApp::named_controls),
    /// so what they hold is this frame's.
    pub fn begin_controls_frame(&mut self) {
        self.controls.clear();
        self.column_bar = None;
        self.input_dragging = false;
        self.page_inputs.dragging = false;
        // A band the last frame did not draw holds no keys this frame, however
        // it held them when it was last drawn.
        if self.grid_foot.drawn.take().is_none() {
            self.grid_foot.release_keys();
        }
    }

    /// Move the grid's cursor one cell along `step`, and say whether it moved.
    ///
    /// Bounded by the table the grid last drew: a move past its last row or
    /// last column, or before its first, leaves the cursor where it was. A move
    /// asks the grid's next draw to scroll the cursor's cell into view. With
    /// no cursor, or no table drawn, nothing moves.
    ///
    /// Called before this frame's grid draws, so [`Self::grid_drawn`] is the
    /// last frame's table — the one the reader pressed the key over.
    pub fn move_grid_cursor(&mut self, step: crate::data_grid::CursorStep) -> bool {
        let (Some(at), Some(table)) = (self.grid_cursor, self.table_drawn.as_ref()) else {
            return false;
        };
        let Some(to) = at.moved(step, table.rows, table.columns) else {
            return false;
        };
        self.grid_cursor = Some(to);
        self.grid_cursor_reveal = true;
        true
    }

    /// File what the grid's table laid out this frame, and count the filing.
    pub fn file_table_drawn(&mut self, drawn: Option<crate::data_grid::TableDrawn>) {
        if drawn.is_some() {
            self.tables_filed += 1;
        }
        self.table_drawn = drawn;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_engine::{ColumnProfile, SemanticType};
    use brightfield_spec::{parse_spec, Format};

    fn plain_col(name: &str, ty: &str) -> ColumnProfile {
        ColumnProfile {
            name: name.to_string(),
            type_name: ty.to_string(),
            non_null: 4,
            nulls: 0,
            distinct: 4,
            distinct_approximate: false,
            min: None,
            max: None,
            semantic: SemanticType::NotAsked,
            moments: None,
            temporal: None,
            top: None,
            top_values: Vec::new(),
            example: None,
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        }
    }

    fn waiting_step(name: &str, profiles: Vec<ColumnProfile>) -> super::super::WaitingChartStep {
        super::super::WaitingChartStep {
            name: name.to_string(),
            request: crate::operation::StepRequest {
                long_name: "filter-rows".to_string(),
                on: Some("products".to_string()),
                reads: Vec::new(),
                args: Vec::new(),
            },
            model: String::new(),
            summary: String::new(),
            parent_table: "products".to_string(),
            preview_parquet: std::path::PathBuf::new(),
            profiles,
        }
    }

    #[test]
    fn grid_condition_applies_to_struct_field_over_waiting_step_and_rejects_flat_collision() {
        let yaml = r#"
params:
  sel: { select: intersect }
data:
  products_no_zeros:
    - { unit_price: 10.0 }
plot:
  - mark: dot
    data: { from: products_no_zeros, filterBy: $sel }
    x: unit_price
    y: unit_price
"#;
        let spec = parse_spec(yaml, Format::Yaml).expect("parse").spec;
        let live = crate::pipeline::LiveDashboard::load_str(yaml, None).expect("live");
        let mut doc = ChartDoc::empty();
        doc.live = Some(live);

        let mut leaf = plain_col("category.margin", "DOUBLE");
        leaf.struct_path = vec!["category".to_string(), "margin".to_string()];
        let mut category = plain_col("category", "STRUCT(\"margin\" DOUBLE)");
        category.struct_fields = vec![leaf];

        // Waiting step retaining `category` struct accepts `category.margin > 10`.
        doc.waiting_steps = vec![waiting_step(
            "products_no_zeros",
            vec![plain_col("unit_price", "DOUBLE"), category],
        )];
        assert!(doc.grid_condition_applies_to_spec(&spec, "category.margin > 10", &[]));
        assert!(doc.grid_condition_applies_to_spec(&spec, "\"category\".\"margin\" > 10", &[]));
        assert!(!doc.grid_condition_applies_to_spec(&spec, "category.missing > 10", &[]));

        // A table with only flat `margin` and no `category` struct rejects
        // `category.margin > 10` rather than falsely matching `margin`.
        doc.waiting_steps = vec![waiting_step(
            "products_no_zeros",
            vec![
                plain_col("unit_price", "DOUBLE"),
                plain_col("margin", "DOUBLE"),
            ],
        )];
        assert!(!doc.grid_condition_applies_to_spec(&spec, "category.margin > 10", &[]));
        assert!(doc.grid_condition_applies_to_spec(&spec, "margin > 10", &[]));
    }
}
