//! Brightfield's side of arc's packaged operators (`op:` steps): one declarative
//! slot per built operator.
//!
//! arc owns each operator's `with:` JSON Schema, catalogue title, aliases, and
//! validation (`arc::words`, `arc::spec::check_operator_with`, `arc operation
//! describe`, `arc operator record|update`). Each built operator joins
//! Brightfield's palette, ribbon stage tabs, and menus when its reviewed
//! [`OperatorUi`] slot is registered in [`OPERATORS`]. End-to-end tests may
//! also register scoped slots on the current thread via [`with_test_slots`].

pub mod archive_create;
pub mod archive_extract;
pub mod convert_charset;
pub mod datapackage_describe;
pub mod describe_write;
pub mod dlt;
pub mod encrypt_column;
pub mod evtx_read;
pub mod google_sheets_write;
pub mod html_link_discover;
pub mod http_fetch;
pub mod image_embed;
pub mod model_store;
pub mod opendal_fetch;
pub mod opendal_list;
pub mod opendal_put;
pub mod parquet_export;
pub mod parse_international_address;
pub mod pdf_read;
pub mod reconcile;
pub mod run_protocol;
pub mod script;
pub mod secret_env;
pub mod sklearn_linear;
pub mod splink;
pub mod standardise_contact;
pub mod stata_write;
pub mod statistics_read;
pub mod statsforecast;
pub mod surprise;
pub mod web_creds;
pub mod ydf;
pub mod ydf_apply;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;

pub use brightfield_keys::ribbon::Stage;
use brightfield_keys::{Altitude, BindingContext, BindingSpec, Scores, VerbEntry};

use crate::operation::OperatorDescription;

/// How an operator starts in the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperatorStart {
    /// Requires a table in front; pre-fills `role` with the table's name.
    Table {
        /// The `with:` role key filled from the table in front (e.g. `"input"`).
        role: &'static str,
    },
    /// Fills `primary_role` from the table in front and picks `extra_role` via
    /// the navigator spine (`SpinePick`).
    Spine {
        /// The `with:` role key filled from the table in front.
        primary_role: &'static str,
        /// The `with:` role key filled from the table picked on the spine.
        extra_role: &'static str,
    },
    /// Reads no table in front (such as fetchers); available on any editable
    /// trusted Protocol on the graph or a grid.
    Protocol,
    /// Starts in the shared Destination modal on its Remote tab before opening
    /// the operator form (such as `opendal_put`), pre-filling `uri_role` and
    /// any selected store credential set.
    RemoteDestination {
        /// The `with:` URI field filled from the Destination modal (e.g. `"to"`).
        uri_role: &'static str,
        /// Whether the modal allows selecting a folder rather than a file.
        allow_directory: bool,
    },
}

/// Context handed to an operator slot's [`OperatorUi::defaults`] function when
/// opening a fresh operator draft.
pub struct OperatorBegin<'a> {
    /// The active table in front, when starting from a table or spine.
    pub table: Option<&'a str>,
    /// The active column on the grid cursor, when one is selected.
    pub column: Option<&'a str>,
    /// The active table's columns, in order (empty for Protocol-scoped starts).
    pub columns: &'a [String],
    /// Column facts (including DuckDB storage types) known for the active table.
    pub facts: &'a [crate::one_step::ColumnFacts],
    /// Tables picked from the spine for [`OperatorStart::Spine`], each with
    /// its known columns.
    pub taken: &'a [(String, Vec<String>)],
    /// The open Protocol's name, when known.
    pub protocol_name: Option<&'a str>,
    /// The open Protocol's directory on disk, when known.
    pub protocol_dir: Option<&'a Path>,
    /// arc's description of the operator.
    pub description: &'a OperatorDescription,
}

/// An operator step being configured or edited in the window.
#[derive(Clone, Debug, PartialEq)]
pub struct OperatorDraft {
    /// Bare operator name matching `arc::words::of` (e.g. `"parquet_export"`).
    pub op_name: String,
    /// Versioned operator reference written to `op:` (e.g. `"parquet_export@1"`).
    pub op_ref: String,
    /// Candidate top-level `with:` values, keyed by schema property name.
    pub with: BTreeMap<String, serde_json::Value>,
    /// Proposed or existing step name.
    pub step_name: String,
    /// Optional one-line step `description:`.
    pub description: String,
}

impl OperatorDraft {
    /// An empty draft for `op_name` / `op_ref`.
    #[must_use]
    pub fn empty(op_name: impl Into<String>, op_ref: impl Into<String>) -> Self {
        Self {
            op_name: op_name.into(),
            op_ref: op_ref.into(),
            with: BTreeMap::new(),
            step_name: String::new(),
            description: String::new(),
        }
    }

    /// Candidate `with:` block as a JSON object.
    #[must_use]
    pub fn with_object(&self) -> serde_json::Value {
        let map: serde_json::Map<String, serde_json::Value> = self
            .with
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        serde_json::Value::Object(map)
    }
}

/// Non-secret metadata for a saved single credential offered by an operator
/// form's secret picker (never carries a Keychain secret value).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretCandidate {
    /// Opaque credential entry id in `credentials.json`.
    pub id: String,
    /// Human-readable credential label.
    pub label: String,
    /// Optional suggested logical environment-variable name.
    pub suggested_env: Option<String>,
}

/// Non-secret metadata for a saved grouped credential set offered by an
/// operator form's credential picker (never carries Keychain secret values).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupCandidate {
    /// Opaque credential entry id in `credentials.json`.
    pub id: String,
    /// Human-readable credential set label.
    pub label: String,
    /// Template kind (`S3R2`, `Gcs`, `AzureBlob`, `HttpBasic`, `OAuth2ClientCredentials`, `Custom`).
    pub template: crate::secrets::GroupTemplate,
    /// Logical slot names present on this credential set.
    pub slots: Vec<String>,
}

/// Context handed to an operator slot's optional [`OperatorUi::field_widget`]
/// override hook.
pub struct OperatorFieldCx<'a> {
    /// The draft being edited; the custom widget updates `draft.with` in place.
    pub draft: &'a mut OperatorDraft,
    /// The JSON Schema property object for this field.
    pub schema: &'a serde_json::Value,
    /// Whether this field is required by the operator's schema.
    pub required: bool,
    /// Current live validation fault for this field, if any.
    pub fault: Option<&'a str>,
    /// All live validation and parse faults at or nested under this field
    /// (`with.<key>`, `with.<key>.*`, `with.<key>[*]`).
    pub nested_faults: Vec<(Option<String>, String)>,
    /// The editable Protocol directory, when known (for folder-bounded pickers).
    pub protocol_dir: Option<&'a Path>,
    /// Available table names in the Protocol.
    pub tables: &'a [String],
    /// Available column names of the active or input table.
    pub columns: &'a [String],
    /// Available file/directory asset names in the Protocol.
    pub assets: &'a [String],
    /// Saved single credentials from the local Credentials vault (metadata only).
    pub secret_candidates: &'a [SecretCandidate],
    /// Saved grouped credential sets from the local Credentials vault (metadata only).
    pub group_candidates: &'a [GroupCandidate],
    /// Existing explicit bindings for the open Protocol (`env_var -> (entry_id, label)`).
    pub protocol_bindings: &'a BTreeMap<String, (String, String)>,
    /// Pending explicit secret bindings staged by this form (keyed by field/slot path).
    pub secret_picks: &'a mut BTreeMap<String, crate::secrets_picker::SecretPick>,
    /// Credentials sheet action raised this frame (`New secret…`, `New credential set…`, `Manage credentials…`).
    pub picker_action: &'a mut Option<crate::secrets_picker::PickerAction>,
    /// The Destination modal asked for this frame, with the field it is for.
    pub destination_ask: &'a mut Option<(String, crate::destination_picker::DestinationAsk)>,
    /// Widget IDs of multiline textareas rendered by this widget, so keyboard
    /// routing lets bare `Enter` insert newlines while focused.
    pub multiline_ids: &'a mut Vec<egui::Id>,
    /// Persistent per-row buffer for `headers_env` editors so blank or
    /// duplicate header names stay visible with a fault instead of being dropped.
    pub headers_env_rows: &'a mut Option<Vec<web_creds::HeaderEnvRow>>,
    /// Client-side parse errors owned by the form, keyed by `"with.<path>"`.
    pub parse_errors: &'a mut BTreeMap<String, String>,
    /// Why the widget will not let the form keep its value, when it will not
    /// (`an_operators_destination_is_browsed_for_and_stays_on_this_computer`).
    pub refused: Option<&'static str>,
    /// Set to `true` by the widget when it mutates `draft.with`.
    pub changed: bool,
    /// Active theme mode.
    pub mode: crate::design::Mode,
}

/// A slot's own check of a draft, given the Protocol's folder when it is
/// known: the faults it finds, each a `with:` key and a sentence.
pub type SlotCheck = fn(&OperatorDraft, Option<&Path>) -> Vec<(String, String)>;

/// Declarative slot for one packaged operator built in Brightfield's window.
pub struct OperatorUi {
    /// Bare operator name matching `arc::words::of` (e.g. `"parquet_export"`).
    pub op_name: &'static str,
    /// Default versioned reference written on record (e.g. `"parquet_export@1"`).
    pub op_ref: &'static str,
    /// Key-registry verb (e.g. `"op-parquet-export"`), unique across all commands.
    pub verb: &'static str,
    /// Ribbon and palette stage (`Connect`, `Shape`, `Model`, or `Publish`).
    pub stage: Stage,
    /// Tabler icon name for the ribbon.
    pub icon: &'static str,
    /// Where this operator starts (`Table`, `Spine`, `Protocol`, or `RemoteDestination`).
    pub start: OperatorStart,
    /// Optional keystroke bindings; empty by default (palette/ribbon/menu-first).
    pub binding_specs: &'static [(&'static str, BindingContext)],
    /// Seeds sensible initial `with:` values from the active table/column/Protocol.
    pub defaults: fn(&OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value>,
    /// Optional per-key custom widget hook; returns `true` when the slot drew a
    /// bespoke widget and `false` to fall through to the shared schema renderer.
    pub field_widget: Option<fn(&str, &mut OperatorFieldCx<'_>, &mut egui::Ui) -> bool>,
    /// Optional check of the draft against what arc reads only when the step
    /// runs, such as a file in the Protocol's folder (the second argument, when
    /// it is known). Each fault is a `with:` key and the sentence drawn under
    /// that key's field, and any fault stops Keep and Save.
    pub check: Option<SlotCheck>,
    /// Whether the step starts a program from outside the app, which only the
    /// full edition runs: the command is then greyed in the other edition.
    pub full_edition: bool,
    /// Default slugged lower-case step name derived from the draft.
    pub name_rule: fn(&OperatorDraft) -> String,
    /// Optional lines the form says under its notice, read from the draft at each draw: what
    /// leaves the machine, or what a Run will ask to download. An empty list draws nothing.
    pub notes: Option<fn(&OperatorDraft) -> Vec<String>>,
    /// Optional hook the shared form runs after each change to a step being
    /// made: it names one `with:` key and the value that key should hold for
    /// the draft as it stands. The form writes the value only while the key
    /// still holds the value the hook last gave, so a value the reader typed
    /// is left alone. The value is a string, which the form's text fields read
    /// from the draft on every frame. The key names a table the step makes:
    /// the form adds `_2`, `_3` and so on to a value the Protocol already has
    /// as a table or a step, so the step does not replace another's table,
    /// and following is off while a kept step is corrected or a saved one
    /// edited.
    pub follow: Option<Follow>,
}

/// What a [`OperatorUi::follow`] hook gives for a slot that writes a table beside the one
/// it reads: `output` is the `input` table's name with `suffix`. With it a second step over
/// one table takes a free name and does not replace the first one's table
/// (`a_second_step_over_one_table_writes_a_table_of_its_own`).
pub(crate) fn output_beside_input(
    draft: &OperatorDraft,
    suffix: &str,
) -> Option<(&'static str, String)> {
    let input = draft
        .with
        .get("input")
        .and_then(serde_json::Value::as_str)?;
    Some(("output", slug_step_name(&format!("{input}{suffix}"))))
}

/// An [`OperatorUi::follow`] hook: the `with:` key that follows the rest of the
/// draft and the value it should hold now, or `None` when no key follows.
pub type Follow = fn(&OperatorDraft) -> Option<(&'static str, String)>;

impl std::fmt::Debug for OperatorUi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OperatorUi")
            .field("op_name", &self.op_name)
            .field("op_ref", &self.op_ref)
            .field("verb", &self.verb)
            .field("stage", &self.stage)
            .field("start", &self.start)
            .field("full_edition", &self.full_edition)
            .finish_non_exhaustive()
    }
}

/// A slot's reader: the operator's [`OperatorUi`], or `None` until built.
pub type Slot = fn() -> Option<&'static OperatorUi>;

/// Production operator slots registered in Brightfield's window.
pub const OPERATORS: &[(&str, Slot)] = &[
    ("http_fetch", http_fetch::slot),
    ("dlt", dlt::slot),
    ("html_link_discover", html_link_discover::slot),
    ("opendal_fetch", opendal_fetch::slot),
    ("opendal_list", opendal_list::slot),
    ("opendal_put", opendal_put::slot),
    ("archive_extract", archive_extract::slot),
    ("convert_charset", convert_charset::slot),
    ("encrypt_column", encrypt_column::slot),
    ("parquet_export", parquet_export::slot),
    ("statistics_read", statistics_read::slot),
    ("pdf_read", pdf_read::slot),
    ("evtx_read", evtx_read::slot),
    ("archive_create", archive_create::slot),
    ("stata_write", stata_write::slot),
    ("google_sheets_write", google_sheets_write::slot),
    ("uv", script::uv_slot),
    ("bun", script::bun_slot),
    ("uvr", script::uvr_slot),
    ("run_protocol", run_protocol::slot),
    ("statsforecast", statsforecast::slot),
    ("surprise", surprise::slot),
    ("standardise_contact", standardise_contact::slot),
    (
        "parse_international_address",
        parse_international_address::slot,
    ),
    ("reconcile", reconcile::slot),
    ("splink", splink::slot),
    ("image_embed", image_embed::slot),
    ("describe_write", describe_write::slot),
    ("datapackage_describe", datapackage_describe::slot),
    ("ydf", ydf::slot),
    ("ydf_apply", ydf_apply::slot),
    ("sklearn_linear", sklearn_linear::slot),
    ("model_store", model_store::slot),
];

thread_local! {
    static TEST_SLOTS: RefCell<Vec<&'static OperatorUi>> = const { RefCell::new(Vec::new()) };
}

/// Build the [`VerbEntry`] for `ui`, reusing the pre-declared entry's static
/// label and help text from `brightfield_keys::operations::all_operator_entries`
/// when present and deriving availability needs and altitudes from `ui.start`
/// and `ui.full_edition`.
#[must_use]
pub fn verb_entry(ui: &'static OperatorUi) -> VerbEntry {
    let declared = brightfield_keys::operations::all_operator_entries()
        .into_iter()
        .find(|(_, _, entry)| entry.longname == ui.verb)
        .map(|(_, _, entry)| entry);
    let label = declared.as_ref().map_or(ui.op_name, |entry| entry.label);
    let help = declared
        .as_ref()
        .map_or("Configure and record an operator step", |entry| entry.help);
    use brightfield_keys::operations as keys;
    let (needs, scope_applicability) = match (ui.start, ui.full_edition) {
        (OperatorStart::Protocol | OperatorStart::RemoteDestination { .. }, false) => (
            keys::OPERATOR_NEEDS_PROTOCOL,
            vec![Altitude::Protocol, Altitude::Dashboard, Altitude::View],
        ),
        (OperatorStart::Protocol | OperatorStart::RemoteDestination { .. }, true) => (
            keys::OPERATOR_NEEDS_PROTOCOL_FULL_EDITION,
            vec![Altitude::Protocol, Altitude::Dashboard, Altitude::View],
        ),
        (OperatorStart::Table { .. }, false) => (keys::OPERATOR_NEEDS_TABLE, vec![Altitude::View]),
        (OperatorStart::Table { .. }, true) => (
            keys::OPERATOR_NEEDS_TABLE_FULL_EDITION,
            vec![Altitude::View],
        ),
        (OperatorStart::Spine { .. }, false) => (keys::OPERATOR_NEEDS_SPINE, vec![Altitude::View]),
        (OperatorStart::Spine { .. }, true) => (
            keys::OPERATOR_NEEDS_SPINE_FULL_EDITION,
            vec![Altitude::View],
        ),
    };
    let binding_specs: Vec<BindingSpec> = ui
        .binding_specs
        .iter()
        .map(|&(keystrokes, context)| BindingSpec {
            keystrokes,
            context,
        })
        .collect();
    let scores = (!binding_specs.is_empty()).then_some(Scores {
        frequency: 2,
        mnemonic: 3,
        convention: 2,
        motor_note: "operator slot binding",
    });
    brightfield_keys::operations::operator_entry(
        ui.verb,
        label,
        needs,
        binding_specs,
        scope_applicability,
        help,
        scores,
    )
}

/// Run `f` with `slots` temporarily registered on the current thread in both
/// [`operator_ui`] and `brightfield_keys`, restoring the previous state when
/// `f` returns or unwinds.
#[doc(hidden)]
pub fn with_test_slots<R>(slots: &'static [&'static OperatorUi], f: impl FnOnce() -> R) -> R {
    struct Restore(Vec<&'static OperatorUi>);
    impl Drop for Restore {
        fn drop(&mut self) {
            TEST_SLOTS.with(|cell| {
                *cell.borrow_mut() = std::mem::take(&mut self.0);
            });
        }
    }
    let previous = TEST_SLOTS.with(|cell| {
        let mut guard = cell.borrow_mut();
        let prev = guard.clone();
        guard.extend(slots.iter().copied());
        prev
    });
    let _restore = Restore(previous);
    let key_verbs: Vec<(Stage, VerbEntry)> =
        slots.iter().map(|ui| (ui.stage, verb_entry(ui))).collect();
    brightfield_keys::operations::with_test_operator_verbs(key_verbs, f)
}

/// Whether temporary test operator slots are active on the current thread.
#[doc(hidden)]
#[must_use]
pub fn has_test_slots() -> bool {
    TEST_SLOTS.with(|cell| !cell.borrow().is_empty())
}

/// Every built operator slot, in registration order (production slots followed
/// by any thread-local test slots).
#[must_use]
pub fn built() -> Vec<&'static OperatorUi> {
    let mut out: Vec<&'static OperatorUi> =
        OPERATORS.iter().filter_map(|(_, slot)| slot()).collect();
    TEST_SLOTS.with(|cell| {
        for &ui in cell.borrow().iter() {
            if !out.iter().any(|existing| existing.verb == ui.verb) {
                out.push(ui);
            }
        }
    });
    out
}

/// The built operator slot the registry verb `verb` starts.
#[must_use]
pub fn by_verb(verb: &str) -> Option<&'static OperatorUi> {
    built().into_iter().find(|ui| ui.verb == verb)
}

/// The built operator slot for bare operator name `op_name` (or `op_name@ver`).
#[must_use]
pub fn by_op_name(op_name: &str) -> Option<&'static OperatorUi> {
    let bare = op_name.split('@').next().unwrap_or(op_name);
    built().into_iter().find(|ui| ui.op_name == bare)
}

/// Pinned local asset pack ids (`PackPolicy::Pinned`) that `op_ref` requires
/// under top-level `packs:` in `arcform.yaml` before `arc operator record`
/// accepts the step.
#[must_use]
pub fn pinned_packs(op_ref: &str) -> &'static [&'static str] {
    let bare = op_ref.split('@').next().unwrap_or(op_ref);
    match bare {
        "image_embed" => &[image_embed::CLIP_PACK],
        _ => &[],
    }
}

/// An operator's title from the catalogue (`arc::words::of`), falling back to
/// its declared key-registry label (for operators arc describes without an
/// `operations.json` entry, such as `html_link_discover`) or its bare name in
/// words.
#[must_use]
pub fn title(op_name: &str) -> String {
    let bare = op_name.split('@').next().unwrap_or(op_name);
    if let Some(words) = arc::words::of(bare) {
        return words.title.clone();
    }
    let verb = format!("op-{}", bare.replace('_', "-"));
    if let Some((_, _, entry)) = brightfield_keys::operations::all_operator_entries()
        .into_iter()
        .find(|(_, _, e)| e.longname == verb)
    {
        return entry.label.to_string();
    }
    let words = bare.replace(['_', '-'], " ");
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => words,
    }
}

/// Slug `raw` into a lower-case identifier safe for a Protocol step name.
#[must_use]
pub fn slug_step_name(raw: &str) -> String {
    let mut slug = String::with_capacity(raw.len());
    let mut prev_underscore = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_underscore = false;
        } else if !prev_underscore && !slug.is_empty() {
            slug.push('_');
            prev_underscore = true;
        }
    }
    let trimmed = slug.trim_end_matches('_');
    if trimmed.is_empty() {
        "step".to_string()
    } else {
        trimmed.to_string()
    }
}

/// The slugged stem of the file `path` names: its last segment without its
/// last extension. `None` while `path` names no file (it is empty, ends in a
/// separator, or its stem holds no letter or digit).
#[must_use]
pub fn file_stem_slug(path: &str) -> Option<String> {
    let separator = |c: char| c == '/' || c == '\\';
    let path = path.trim();
    if path.is_empty() || path.ends_with(separator) {
        return None;
    }
    let name = path.rsplit(separator).next().unwrap_or(path);
    let stem = match name.rfind('.') {
        Some(dot) if dot > 0 => &name[..dot],
        _ => name,
    };
    stem.chars()
        .any(|c| c.is_ascii_alphanumeric())
        .then(|| slug_step_name(stem))
}

/// The table a file reader's `output` follows: the slugged stem of the file
/// the draft's `path_key` names, or `default` while it names no file.
#[must_use]
pub fn output_from_file(draft: &OperatorDraft, path_key: &str, default: &str) -> String {
    draft
        .with
        .get(path_key)
        .and_then(serde_json::Value::as_str)
        .and_then(file_stem_slug)
        .unwrap_or_else(|| default.to_string())
}

/// Deduplicate `base` against `existing` step names using `_2`, `_3`, ...
/// suffixes (compared case-insensitively).
#[must_use]
pub fn unique_step_name(base: &str, existing: &[String]) -> String {
    let slug = slug_step_name(base);
    let taken = |candidate: &str| {
        existing
            .iter()
            .any(|name| name.eq_ignore_ascii_case(candidate))
    };
    if !taken(&slug) {
        return slug;
    }
    for n in 2u32.. {
        let candidate = format!("{slug}_{n}");
        if !taken(&candidate) {
            return candidate;
        }
    }
    slug
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_defaults(_: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
        BTreeMap::new()
    }

    fn publish_name(draft: &OperatorDraft) -> String {
        slug_step_name(&draft.op_name)
    }

    static DUCKLAKE_SLOT: OperatorUi = OperatorUi {
        op_name: "ducklake_publish",
        op_ref: "ducklake_publish@1",
        verb: "op-ducklake-publish",
        stage: Stage::Publish,
        icon: "upload",
        start: OperatorStart::Protocol,
        binding_specs: &[],
        defaults: empty_defaults,
        field_widget: None,
        check: None,
        full_edition: false,
        name_rule: publish_name,
        follow: None,
        notes: None,
    };

    #[test]
    fn default_production_built_slots_match_registered_operators() {
        let names: Vec<&str> = built().into_iter().map(|u| u.op_name).collect();
        assert_eq!(
            names,
            vec![
                "http_fetch",
                "dlt",
                "html_link_discover",
                "opendal_fetch",
                "opendal_list",
                "opendal_put",
                "archive_extract",
                "convert_charset",
                "encrypt_column",
                "parquet_export",
                "statistics_read",
                "pdf_read",
                "evtx_read",
                "archive_create",
                "stata_write",
                "google_sheets_write",
                "uv",
                "bun",
                "uvr",
                "run_protocol",
                "statsforecast",
                "surprise",
                "standardise_contact",
                "parse_international_address",
                "reconcile",
                "splink",
                "image_embed",
                "describe_write",
                "datapackage_describe",
                "ydf",
                "ydf_apply",
                "sklearn_linear",
                "model_store",
            ]
        );
        for (name, _) in OPERATORS {
            let verb = format!("op-{}", name.replace('_', "-"));
            assert_eq!(by_verb(&verb).map(|u| u.op_name), Some(*name));
            assert_eq!(by_op_name(name).map(|u| u.verb), Some(verb.as_str()));
        }
        assert_eq!(
            by_verb("op-convert-charset").map(|u| u.op_name),
            Some("convert_charset")
        );
        assert_eq!(
            by_verb("op-encrypt-column").map(|u| u.op_name),
            Some("encrypt_column")
        );
        assert_eq!(
            by_verb("op-parquet-export").map(|u| u.op_name),
            Some("parquet_export")
        );
        assert_eq!(
            by_op_name("parquet_export").map(|u| u.verb),
            Some("op-parquet-export")
        );
        assert!(by_verb("op-ducklake-publish").is_none());
        assert!(by_op_name("ducklake_publish").is_none());
    }

    #[test]
    fn a_full_edition_slot_needs_the_full_edition_and_the_others_do_not() {
        use brightfield_keys::{Grant, Need};
        let grant = Need::Grant(Grant::FullEdition);
        for ui in built() {
            let entry = verb_entry(ui);
            assert_eq!(
                entry.needs.iter().any(|r| r.need == grant),
                ui.full_edition,
                "{}",
                ui.verb
            );
        }
        // A built slot is marked when its operator starts a program from
        // outside the app, by the table the edition check reads.
        for ui in built() {
            let starts_one = crate::beyond_edition::OPERATORS
                .iter()
                .find(|(name, _)| *name == ui.op_name)
                .is_none_or(|(_, program)| {
                    program.is_some_and(|p| p != crate::beyond_edition::FINETYPE)
                });
            assert_eq!(ui.full_edition, starts_one, "{}", ui.op_name);
        }
        assert!(by_verb("op-uv").is_some_and(|u| u.full_edition));
        assert!(by_verb("op-dlt").is_some_and(|u| u.full_edition));
        assert!(by_verb("op-convert-charset").is_some_and(|u| !u.full_edition));
        assert!(by_verb("op-run-protocol").is_some_and(|u| !u.full_edition));
        static FULL: OperatorUi = OperatorUi {
            op_name: "parquet_export",
            op_ref: "parquet_export@1",
            verb: "op-parquet-export",
            stage: Stage::Publish,
            icon: "download",
            start: OperatorStart::Table { role: "input" },
            binding_specs: &[],
            defaults: empty_defaults,
            field_widget: None,
            check: None,
            full_edition: true,
            name_rule: publish_name,
            follow: None,
            notes: None,
        };
        let needs = verb_entry(&FULL).needs;
        assert!(needs.iter().any(|r| r.need == grant));
        assert_eq!(needs.len(), verb_entry(&parquet_export::UI).needs.len() + 1);
    }

    #[test]
    fn with_test_slots_exposes_slot_and_restores_on_exit() {
        let baseline_len = built().len();
        static SLOTS: [&OperatorUi; 1] = [&DUCKLAKE_SLOT];
        with_test_slots(&SLOTS, || {
            assert_eq!(built().len(), baseline_len + 1);
            assert_eq!(
                by_verb("op-ducklake-publish").map(|u| u.op_name),
                Some("ducklake_publish")
            );
            assert_eq!(
                by_op_name("ducklake_publish").map(|u| u.verb),
                Some("op-ducklake-publish")
            );
            assert_eq!(
                by_op_name("ducklake_publish@1").map(|u| u.verb),
                Some("op-ducklake-publish")
            );
            assert_eq!(title("parquet_export"), "Export to Parquet");
            assert_eq!(title("parquet_export@1"), "Export to Parquet");
            assert_eq!(title("ducklake_write"), "Ducklake write");
        });
        assert_eq!(built().len(), baseline_len);
        assert!(by_verb("op-ducklake-publish").is_none());
    }

    #[test]
    fn step_name_slug_and_deduplication() {
        assert_eq!(slug_step_name("Export Orders!"), "export_orders");
        assert_eq!(slug_step_name("   "), "step");
        let existing = vec!["export_orders".to_string(), "export_orders_2".to_string()];
        assert_eq!(
            unique_step_name("Export Orders", &existing),
            "export_orders_3"
        );
        assert_eq!(unique_step_name("fresh", &existing), "fresh");
    }

    #[test]
    fn a_files_stem_is_slugged_and_a_path_naming_no_file_has_none() {
        assert_eq!(
            file_stem_slug("raw/Annual Report.pdf").as_deref(),
            Some("annual_report")
        );
        assert_eq!(
            file_stem_slug("raw\\new-user-security.evtx").as_deref(),
            Some("new_user_security")
        );
        assert_eq!(file_stem_slug("survey").as_deref(), Some("survey"));
        assert_eq!(
            file_stem_slug("raw/access.log.gz").as_deref(),
            Some("access_log")
        );
        assert_eq!(file_stem_slug(".hidden").as_deref(), Some("hidden"));
        assert_eq!(file_stem_slug(""), None);
        assert_eq!(file_stem_slug("   "), None);
        assert_eq!(file_stem_slug("raw/"), None);
        assert_eq!(file_stem_slug("raw/---.pdf"), None);
    }

    #[test]
    fn a_readers_output_is_its_files_stem_or_the_default() {
        let mut draft = OperatorDraft::empty("pdf_read", "pdf_read@1");
        assert_eq!(output_from_file(&draft, "path", "pdf_pages"), "pdf_pages");
        draft
            .with
            .insert("path".to_string(), serde_json::json!("raw/"));
        assert_eq!(output_from_file(&draft, "path", "pdf_pages"), "pdf_pages");
        draft
            .with
            .insert("path".to_string(), serde_json::json!("raw/report.pdf"));
        assert_eq!(output_from_file(&draft, "path", "pdf_pages"), "report");
    }
}
