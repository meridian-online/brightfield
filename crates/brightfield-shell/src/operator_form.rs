//! **The shared schema-driven operator form**: renders and validates an `op:`
//! operator step in the Inspector's Operation section (`OperatorFormMode::Create`
//! for new/kept steps and `OperatorFormMode::Edit` for in-place step editing).
//!
//! Under the lean launch contract, operators never execute while typing in this
//! form. Instead, each edit builds the candidate `with:` JSON object (omitting
//! blank optional fields) and runs [`arc::spec::check_operator_with`]
//! in-process, surfacing both JSON Schema and typed `Config::parse`/`validate`
//! faults directly under each field path (`with.<key>`).
//!
//! The form works both with an [`crate::operator_ui::OperatorUi`] slot
//! (applying its [`crate::operator_ui::OperatorUi::field_widget`] overrides
//! before falling back to the shared schema widgets) and without a slot
//! (deriving fields directly from `arc operation describe`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use brightfield_workbench::{chrome, Tone};
use meridian_design::{semantic, spacing};

use crate::design::Mode;
use crate::operation::OperatorDescription;
pub use crate::operator_ui::OperatorDraft;
use crate::operator_ui::{self, OperatorFieldCx, OperatorUi};
use crate::protocol::{mono_font, ui_font};
use crate::typed_sql::{OperatorStep, TypedAsset};

/// Maximum number of optional parameters shown expanded before the rest fold
/// behind *"Optional settings (N)"*.
pub const OPTIONAL_VISIBLE_LIMIT: usize = 4;

/// Calm notice shown while creating a new operator step, naming Save with the key the registry
/// binds to it on this host.
#[must_use]
pub fn create_notice() -> String {
    format!(
        "No live preview. Keep with Enter, {}, then click Run to execute.",
        crate::inspector::save_words()
    )
}

/// Calm notice shown while editing an existing saved operator step in place, naming Save with
/// the key the registry binds to it on this host.
#[must_use]
pub fn edit_notice() -> String {
    format!(
        "Editing saved step. {} to write your changes, then click Run to re-execute.",
        crate::inspector::save_words()
    )
}

/// Maximum height of a bounded YAML textarea scroll box inside the form.
const YAML_AREA_MAX_HEIGHT: f32 = 160.0;

/// Maximum height of a bounded repeatable list (string arrays, key-value maps,
/// or object-array cards) inside the form so lower fields stay reachable.
const REPEATABLE_LIST_MAX_HEIGHT: f32 = 220.0;

/// Maximum number of quick-pick suggestion chips shown beneath a table,
/// column, or file/directory role input.
const MAX_SUGGESTION_CHIPS: usize = 6;

/// Maximum number of enum choices rendered inline as chips before switching to
/// a compact drop-down selector (for large lists such as the 38 WHATWG
/// character sets).
const ENUM_CHIP_LIMIT: usize = 8;

/// Whether the shared operator form is creating a new unsaved step or editing
/// an existing saved `op:` step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperatorFormMode {
    /// Creating a new unsaved operator step (or correcting an unsaved kept one).
    Create,
    /// Editing an existing saved `op:` step (locks the step name and emits
    /// [`OperatorFormEvent::Save`] for the host to write in place).
    Edit,
}

/// What the operator form asked the host window to do on this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperatorFormEvent {
    /// No action requested this frame.
    None,
    /// One or more form fields changed.
    Changed,
    /// Keep the validated draft as an unsaved operator step (`Create` mode).
    Keep,
    /// Save changes to an existing saved `op:` step (`Edit` mode; emitted for
    /// the host to apply).
    Save,
    /// Discard edits and close the form.
    Cancel,
}

/// Which deterministic section of the operator form owns a top-level `with:`
/// property.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldSection {
    /// Inputs the operator reads (including dual read+write keys and parents of
    /// dotted read roles such as `splink.inputs`).
    Reads,
    /// Outputs the operator writes (excluding keys already owned by `Reads`).
    Writes,
    /// All remaining configuration parameters.
    Parameters,
}

/// One top-level `with:` property assigned to a single [`FieldSection`].
#[derive(Clone, Debug, PartialEq)]
pub struct FieldSpec {
    /// Property key in `with_schema.properties`.
    pub key: String,
    /// Owning section (`Reads`, `Writes`, or `Parameters`).
    pub section: FieldSection,
    /// JSON Schema object for this property.
    pub schema: serde_json::Value,
    /// Whether this property is required by `with_schema.required` (or its role).
    pub required: bool,
    /// `true` when this key appears in both `reads` and `writes` (e.g.
    /// `umap_project.fit`); rendered once under `Reads` with a *"reads & writes"*
    /// badge.
    pub dual_read_write: bool,
    /// Role asset kind from `reads` / `writes` when known (e.g. `"table"`,
    /// `"file"`, `"directory"`, `"column"`).
    pub role_kind: Option<String>,
    /// Role description from `reads` / `writes` when present.
    pub role_description: Option<String>,
}

/// Deterministic, duplicate-free partition of an operator's `with_schema`
/// top-level properties across Reads, Writes, and Parameters.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PartitionedFields {
    /// Input role fields (including dual read+write and dotted-role parents).
    pub reads: Vec<FieldSpec>,
    /// Output role fields not already placed in [`Self::reads`].
    pub writes: Vec<FieldSpec>,
    /// Required parameter fields.
    pub required_params: Vec<FieldSpec>,
    /// First [`OPTIONAL_VISIBLE_LIMIT`] optional parameter fields (shown open).
    pub visible_optional_params: Vec<FieldSpec>,
    /// Remaining optional parameter fields folded behind *"Optional settings (N)"*.
    pub folded_optional_params: Vec<FieldSpec>,
}

impl PartitionedFields {
    /// Iterate over every partitioned field in display order.
    pub fn all_fields(&self) -> impl Iterator<Item = &FieldSpec> {
        self.reads
            .iter()
            .chain(self.writes.iter())
            .chain(self.required_params.iter())
            .chain(self.visible_optional_params.iter())
            .chain(self.folded_optional_params.iter())
    }
}

/// Extract the top-level `with:` key for a role name (handling dotted roles
/// such as `"inputs.path"` -> `"inputs"`).
fn top_level_role_key(role_name: &str) -> &str {
    role_name.split('.').next().unwrap_or(role_name)
}

/// Partition top-level keys in `description.with_schema.properties` into
/// `Reads`, `Writes`, and `Parameters` with zero duplicates
/// (`partition_fields_handles_dual_read_write_dotted_roles_and_optional_folding`).
///
/// Ownership rules:
/// 1. **Reads**: key appears in `description.reads` OR is the top-level parent
///    of a dotted `reads` role (e.g. `splink.inputs` for `inputs.path`). If the
///    same top-level key also appears in `description.writes` (e.g.
///    `umap_project.fit`), it stays in `Reads` with `dual_read_write: true`.
/// 2. **Writes**: not in `Reads`, and key appears in `description.writes` OR is
///    the top-level parent of a dotted `writes` role.
/// 3. **Parameters**: remaining top-level properties, required first, then up
///    to [`OPTIONAL_VISIBLE_LIMIT`] optional properties visible and the rest
///    folded behind *"Optional settings (N)"*.
#[must_use]
pub fn partition_fields(description: &OperatorDescription) -> PartitionedFields {
    let mut out = PartitionedFields::default();
    let Some(properties) = description
        .with_schema
        .get("properties")
        .and_then(serde_json::Value::as_object)
    else {
        return out;
    };

    let required_set: BTreeSet<&str> = description
        .with_schema
        .get("required")
        .and_then(serde_json::Value::as_array)
        .map(|items| items.iter().filter_map(serde_json::Value::as_str).collect())
        .unwrap_or_default();

    let mut read_order: Vec<&str> = Vec::new();
    let mut read_meta: BTreeMap<&str, (&str, &str, bool)> = BTreeMap::new();
    for role in &description.reads {
        let top = top_level_role_key(&role.name);
        if !properties.contains_key(top) {
            continue;
        }
        if !read_meta.contains_key(top) {
            read_order.push(top);
            read_meta.insert(
                top,
                (role.kind.as_str(), role.description.as_str(), role.required),
            );
        }
    }

    let mut write_order: Vec<&str> = Vec::new();
    let mut write_meta: BTreeMap<&str, (&str, &str, bool)> = BTreeMap::new();
    for role in &description.writes {
        let top = top_level_role_key(&role.name);
        if !properties.contains_key(top) {
            continue;
        }
        if !write_meta.contains_key(top) {
            write_order.push(top);
            write_meta.insert(
                top,
                (role.kind.as_str(), role.description.as_str(), role.required),
            );
        }
    }

    let mut placed: BTreeSet<&str> = BTreeSet::new();

    for key in read_order {
        if !placed.insert(key) {
            continue;
        }
        let schema = properties[key].clone();
        let (kind, desc, role_req) = read_meta[key];
        let dual_read_write = write_meta.contains_key(key);
        out.reads.push(FieldSpec {
            key: key.to_string(),
            section: FieldSection::Reads,
            schema,
            required: required_set.contains(key) || role_req,
            dual_read_write,
            role_kind: (!kind.is_empty()).then(|| kind.to_string()),
            role_description: (!desc.is_empty()).then(|| desc.to_string()),
        });
    }

    for key in write_order {
        if !placed.insert(key) {
            continue;
        }
        let schema = properties[key].clone();
        let (kind, desc, role_req) = write_meta[key];
        out.writes.push(FieldSpec {
            key: key.to_string(),
            section: FieldSection::Writes,
            schema,
            required: required_set.contains(key) || role_req,
            dual_read_write: false,
            role_kind: (!kind.is_empty()).then(|| kind.to_string()),
            role_description: (!desc.is_empty()).then(|| desc.to_string()),
        });
    }

    let mut optional_params: Vec<FieldSpec> = Vec::new();
    for (key, schema) in properties {
        if placed.contains(key.as_str()) {
            continue;
        }
        let required = required_set.contains(key.as_str());
        let spec = FieldSpec {
            key: key.clone(),
            section: FieldSection::Parameters,
            schema: schema.clone(),
            required,
            dual_read_write: false,
            role_kind: None,
            role_description: None,
        };
        if required {
            out.required_params.push(spec);
        } else {
            optional_params.push(spec);
        }
    }

    if optional_params.len() > OPTIONAL_VISIBLE_LIMIT {
        out.folded_optional_params = optional_params.split_off(OPTIONAL_VISIBLE_LIMIT);
    }
    out.visible_optional_params = optional_params;

    out
}

/// Extract a YAML snippet for `key` from an operator's `description.example`
/// (which is typically a YAML sequence holding one example step with a `with:`
/// block). Returns `None` if `example` does not contain `with.<key>`.
#[must_use]
pub fn example_yaml_for_key(example: &str, key: &str) -> Option<String> {
    if example.trim().is_empty() {
        return None;
    }
    let root: serde_yaml::Value = serde_yaml::from_str(example).ok()?;
    let step = match &root {
        serde_yaml::Value::Sequence(items) => items.first()?,
        serde_yaml::Value::Mapping(_) => &root,
        _ => return None,
    };
    let with_map = step.get("with")?;
    let mut current = with_map;
    for segment in key.split('.') {
        if let Some((base, rest)) = segment.split_once('[') {
            current = current.get(base)?;
            let idx_str = rest.strip_suffix(']')?;
            let idx: usize = idx_str.parse().ok()?;
            current = current.as_sequence()?.get(idx)?;
        } else {
            current = current.get(segment)?;
        }
    }
    let rendered = serde_yaml::to_string(current).ok()?;
    let cleaned = rendered
        .strip_prefix("---\n")
        .unwrap_or(&rendered)
        .trim_end()
        .to_string();
    (!cleaned.is_empty()).then_some(cleaned)
}

/// Classify a JSON Schema property into the concrete widget kind the shared
/// form draws for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SchemaWidgetKind {
    StringEnum,
    Boolean,
    Integer,
    Number,
    StringPlain,
    StringArray,
    StringMap,
    FixedObject,
    ObjectArray,
    FreeFormYaml,
}

fn classify_schema(schema: &serde_json::Value) -> SchemaWidgetKind {
    let ty = schema
        .get("type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("string");
    match ty {
        "boolean" => SchemaWidgetKind::Boolean,
        "integer" => SchemaWidgetKind::Integer,
        "number" => SchemaWidgetKind::Number,
        "string" => {
            if schema
                .get("enum")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|e| !e.is_empty())
            {
                SchemaWidgetKind::StringEnum
            } else {
                SchemaWidgetKind::StringPlain
            }
        }
        "array" => {
            let items = schema.get("items");
            let item_type = items
                .and_then(|i| i.get("type"))
                .and_then(serde_json::Value::as_str);
            if item_type == Some("object")
                && items
                    .and_then(|i| i.get("properties"))
                    .and_then(serde_json::Value::as_object)
                    .is_some()
            {
                SchemaWidgetKind::ObjectArray
            } else {
                SchemaWidgetKind::StringArray
            }
        }
        "object" => {
            if schema
                .get("properties")
                .and_then(serde_json::Value::as_object)
                .is_some()
            {
                SchemaWidgetKind::FixedObject
            } else if schema
                .get("additionalProperties")
                .and_then(|ap| ap.get("type"))
                .and_then(serde_json::Value::as_str)
                == Some("string")
            {
                SchemaWidgetKind::StringMap
            } else {
                SchemaWidgetKind::FreeFormYaml
            }
        }
        _ => SchemaWidgetKind::StringPlain,
    }
}

/// Stable widget id for the step name input.
#[must_use]
pub fn step_name_id() -> egui::Id {
    egui::Id::new("operator-form-step-name")
}

/// Stable widget id for the optional step description input.
#[must_use]
pub fn description_id() -> egui::Id {
    egui::Id::new("operator-form-description")
}

/// Stable widget id for a field at `path` (e.g. `"source"`, `"inputs[0].role"`).
#[must_use]
pub fn field_id(path: &str) -> egui::Id {
    egui::Id::new(("operator-form-field", path))
}

/// Live state of an operator step being configured or edited in the Inspector's
/// Operation section.
#[derive(Clone, Debug)]
pub struct MakingOperator {
    /// Create a new step or edit a saved step in place.
    pub mode: OperatorFormMode,
    /// Built slot metadata when available (`None` for generic Edit of an
    /// unslotted operator).
    pub slot: Option<&'static OperatorUi>,
    /// arc's description of the operator (including `with_schema` and `example`).
    pub description: OperatorDescription,
    /// Candidate operator draft (`op_name`, `op_ref`, `with`, `step_name`,
    /// `description`).
    pub draft: OperatorDraft,
    /// Deterministic partition of `description.with_schema.properties`.
    pub partitioned: PartitionedFields,
    /// Kept step name this form corrects in place (used in `Create` mode).
    pub corrects: Option<String>,
    /// Original step `description:` read from the manifest (used in `Edit` mode).
    pub original_description: Option<String>,
    /// Editable Protocol directory on disk (handed to `field_widget` hooks).
    pub protocol_dir: Option<PathBuf>,
    /// Available tables in the Protocol (for quick-picks and `field_widget`).
    pub tables: Vec<String>,
    /// Columns of the active or input table (for `column` role quick-picks and
    /// `field_widget`).
    pub columns: Vec<String>,
    /// Available file/directory assets in the Protocol (for quick-picks and `field_widget`).
    pub assets: Vec<String>,
    /// Non-secret metadata for saved single credentials in `CredentialsVault`
    /// (refreshed before draw; never holds Keychain values).
    pub secret_candidates: Vec<operator_ui::SecretCandidate>,
    /// Non-secret metadata for saved grouped credential sets in `CredentialsVault`
    /// (refreshed before draw; never holds Keychain values).
    pub group_candidates: Vec<operator_ui::GroupCandidate>,
    /// Existing explicit bindings for the open Protocol (`env_var -> (entry_id, label)`).
    pub protocol_bindings: BTreeMap<String, (String, String)>,
    /// Pending explicit secret bindings chosen in this form, keyed by `with:`
    /// field name, persisted to `credentials.json` only after Save succeeds.
    pub secret_picks: BTreeMap<String, crate::secrets_picker::SecretPick>,
    /// Credential sheet action raised on the most recent frame (`New secret…`
    /// or `Manage credentials…`), drained by the window host.
    pub picker_action: Option<crate::secrets_picker::PickerAction>,
    /// The Destination modal asked for on the most recent frame, with the
    /// `with:` field it is for, drained by the window host.
    pub destination_ask: Option<(String, crate::destination_picker::DestinationAsk)>,
    /// Existing step and table names taken in the Protocol when this form
    /// opened, used to keep automatic `name_rule` updates deduplicated.
    pub existing_step_names: Vec<String>,
    /// Raw YAML text buffers for free-form object fields, keyed by field path.
    pub yaml_buffers: BTreeMap<String, String>,
    /// Raw text buffers for numeric fields (`integer` / `number`), keyed by path.
    pub number_buffers: BTreeMap<String, String>,
    /// Ordered key-value rows for string-map fields, keyed by path.
    pub map_rows: BTreeMap<String, Vec<(String, String)>>,
    /// Persistent per-row UI buffer for `headers_env` widgets.
    pub headers_env_rows: Option<Vec<operator_ui::web_creds::HeaderEnvRow>>,
    /// Client-side parse errors (invalid YAML, non-mapping YAML, invalid number,
    /// duplicate/empty map keys), keyed by `"with.<path>"`.
    pub parse_errors: BTreeMap<String, String>,
    /// Latest live validation result from [`arc::spec::check_operator_with`],
    /// with the faults of the slot's own check ([`Self::slot_faults`]) added.
    pub check: Result<arc::spec::CheckWithResult, String>,
    /// What the slot's own check ([`OperatorUi::check`]) found when the draft
    /// was last validated, as `with:` key and sentence.
    pub slot_faults: Vec<(String, String)>,
    /// Whether the *"Optional settings (N)"* disclosure is expanded.
    pub optional_expanded: bool,
    /// Collapsible fixed-property object groups currently expanded, by path.
    pub expanded_groups: BTreeSet<String>,
    /// Whether the user has manually edited `draft.step_name`.
    pub step_name_edited: bool,
    /// The value the slot's [`OperatorUi::follow`] hook last gave its key,
    /// while the key still holds it; `None` once the reader has typed another
    /// value there, when the slot has no hook, or when the step is a saved one
    /// being edited or a kept one being corrected.
    pub followed: Option<String>,
    /// Whether initial keyboard focus has been placed.
    pub initial_focus_done: bool,
    /// Event raised on the last frame the form drew.
    pub event: OperatorFormEvent,
    /// Widget IDs of multiline YAML textareas rendered on the most recent frame
    /// so keyboard routing lets bare `Enter` insert newlines while one is focused.
    pub multiline_ids: Vec<egui::Id>,
}

/// Inputs used to construct a [`MakingOperator`] session cleanly without a long
/// positional argument list.
pub struct OperatorFormInit {
    /// Create or Edit mode.
    pub mode: OperatorFormMode,
    /// Built slot metadata when present.
    pub slot: Option<&'static OperatorUi>,
    /// Operator description from `arc operation describe`.
    pub description: OperatorDescription,
    /// Initial candidate draft (seeded by slot defaults or loaded from disk).
    pub draft: OperatorDraft,
    /// Kept step name being corrected in place (`Create` mode).
    pub corrects: Option<String>,
    /// Existing manifest `description:` (`Edit` mode).
    pub original_description: Option<String>,
    /// Editable Protocol directory on disk.
    pub protocol_dir: Option<PathBuf>,
    /// Available tables in the Protocol.
    pub tables: Vec<String>,
    /// Columns of the active or input table.
    pub columns: Vec<String>,
    /// Available file/directory assets in the Protocol.
    pub assets: Vec<String>,
    /// Existing step and table names taken in the Protocol when opening.
    pub existing_step_names: Vec<String>,
}

impl MakingOperator {
    /// Build a new operator form session, seeding text/YAML/map buffers from
    /// `init.draft.with` and running an initial live [`arc::spec::check_operator_with`].
    #[must_use]
    pub fn new(init: OperatorFormInit) -> Self {
        let partitioned = partition_fields(&init.description);
        let mut making = Self {
            mode: init.mode,
            slot: init.slot,
            description: init.description,
            draft: init.draft,
            partitioned,
            corrects: init.corrects,
            original_description: init.original_description,
            protocol_dir: init.protocol_dir,
            tables: init.tables,
            columns: init.columns,
            assets: init.assets,
            secret_candidates: Vec::new(),
            group_candidates: Vec::new(),
            protocol_bindings: BTreeMap::new(),
            secret_picks: BTreeMap::new(),
            picker_action: None,
            destination_ask: None,
            existing_step_names: init.existing_step_names,
            yaml_buffers: BTreeMap::new(),
            number_buffers: BTreeMap::new(),
            map_rows: BTreeMap::new(),
            headers_env_rows: None,
            parse_errors: BTreeMap::new(),
            check: Err("not validated yet".to_string()),
            slot_faults: Vec::new(),
            optional_expanded: false,
            expanded_groups: BTreeSet::new(),
            step_name_edited: false,
            followed: None,
            initial_focus_done: false,
            event: OperatorFormEvent::None,
            multiline_ids: Vec::new(),
        };
        // A new draft opens on the name its slot derives. When the Protocol
        // already has a table of that name, the draft takes the free one
        // before the form is first drawn.
        if let Some((key, derived)) = making.derived_now() {
            let held = making
                .draft
                .with
                .get(key)
                .and_then(serde_json::Value::as_str);
            if held == Some(derived.as_str()) {
                let free = making.free_table_name(&derived);
                making
                    .draft
                    .with
                    .insert(key.to_string(), serde_json::Value::String(free.clone()));
                making.followed = Some(free);
            }
        }
        making.seed_buffers_from_draft();
        // Expand optional settings automatically when editing a step that
        // already sets one of the folded optional keys.
        if making
            .partitioned
            .folded_optional_params
            .iter()
            .any(|f| making.draft.with.contains_key(&f.key))
        {
            making.optional_expanded = true;
        }
        making.revalidate();
        making
    }

    /// Update any `follow` target and auto-derived `draft.step_name` from the
    /// slot's `name_rule` when the analyst has not edited or locked the name.
    fn refresh_derived_names(&mut self) {
        self.apply_follow();
        if !self.step_name_locked() && !self.step_name_edited {
            if let Some(slot) = self.slot {
                let proposed = (slot.name_rule)(&self.draft);
                if !proposed.is_empty() {
                    self.draft.step_name =
                        operator_ui::unique_step_name(&proposed, &self.existing_step_names);
                }
            }
        }
    }

    /// Set the top-level field `key` to the destination `path` the Destination
    /// modal gave, refresh derived names, and check the form again.
    pub fn take_destination(&mut self, key: &str, path: &str) {
        self.draft
            .with
            .insert(key.to_string(), serde_json::Value::String(path.to_string()));
        self.refresh_derived_names();
        self.event = OperatorFormEvent::Changed;
        self.revalidate();
    }

    /// Apply a remote destination chosen in the Destination modal: writes
    /// `chosen.path` into `key`, wires `with.credential` and staged
    /// `secret_picks` when `chosen.credential` names a saved credential group,
    /// clears stale credentials when "No saved credentials" is chosen or the
    /// scheme changes incompatibly, refreshes derived names, and revalidates.
    /// Reads vault metadata without reading Keychain values
    /// (`take_remote_destination_clears_stale_credentials_and_refreshes_step_name`).
    pub fn take_remote_destination(
        &mut self,
        key: &str,
        chosen: &crate::destination_picker::ChosenDestination,
        vault: &crate::secrets::CredentialsVault,
    ) {
        self.draft.with.insert(
            key.to_string(),
            serde_json::Value::String(chosen.path.clone()),
        );
        let remote_service = crate::destination_picker::RemoteService::of_address(&chosen.path);
        if let (Some(entry_id), Some(service)) = (chosen.credential.as_deref(), remote_service) {
            if let Some(entry) = vault.entry(entry_id) {
                if let crate::secrets::CredentialKind::Group { template, slots } = &entry.kind {
                    let group = operator_ui::GroupCandidate {
                        id: entry.id.clone(),
                        label: entry.label.clone(),
                        template: *template,
                        slots: slots.keys().cloned().collect(),
                    };
                    operator_ui::web_creds::apply_store_credential_group(
                        &mut self.draft,
                        &mut self.secret_picks,
                        service.credential_kind(),
                        &group,
                    );
                }
            }
        } else {
            let allow_http = self.draft.op_name == "opendal_fetch";
            let scheme_kind =
                operator_ui::web_creds::scheme_to_credential_type(&chosen.path, allow_http);
            let existing_kind = self
                .draft
                .with
                .get("credential")
                .and_then(|c| c.get("type"))
                .and_then(serde_json::Value::as_str);
            let mismatch = existing_kind.is_some() && existing_kind != scheme_kind;
            if remote_service.is_some() || mismatch {
                self.draft.with.remove("credential");
                self.secret_picks
                    .retain(|k, _| !k.starts_with("credential.env."));
            }
        }
        self.refresh_derived_names();
        self.event = OperatorFormEvent::Changed;
        self.revalidate();
    }

    /// Bring the shared table's rows for the top-level mapping `key` back to
    /// what the draft holds, after something other than that table wrote the
    /// draft. With `keep_unwritten`, rows that already give the draft's
    /// mapping are left as they are, so a row whose name is still being typed
    /// stays in a table that is still drawn. Without it the rows become the
    /// draft's, and a fault the table raised over a row is dropped with the
    /// row.
    fn resync_map_rows(&mut self, key: &str, keep_unwritten: bool) {
        let Some(rows) = self.map_rows.get(key) else {
            return;
        };
        let text = |v: &serde_json::Value| {
            v.as_str()
                .map_or_else(|| v.to_string(), std::string::ToString::to_string)
        };
        let held: Vec<(String, String)> = self
            .draft
            .with
            .get(key)
            .and_then(serde_json::Value::as_object)
            .map(|obj| obj.iter().map(|(k, v)| (k.clone(), text(v))).collect())
            .unwrap_or_default();
        if keep_unwritten {
            let written: BTreeMap<&str, &str> = rows
                .iter()
                .filter(|(k, _)| !k.trim().is_empty())
                .map(|(k, v)| (k.trim(), v.as_str()))
                .collect();
            let wanted: BTreeMap<&str, &str> =
                held.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            if written == wanted {
                return;
            }
        }
        if held.is_empty() {
            self.map_rows.remove(key);
        } else {
            self.map_rows.insert(key.to_string(), held);
        }
        let with_path = format!("with.{key}");
        if self
            .parse_errors
            .get(&with_path)
            .is_some_and(|why| is_map_rows_fault(why))
        {
            self.parse_errors.remove(&with_path);
        }
    }

    /// [`Self::resync_map_rows`] for each top-level mapping but `key`, keeping
    /// rows still being typed: what a slot's own widget for `key` wrote to
    /// another field reaches that field's table.
    fn resync_other_map_rows(&mut self, key: &str) {
        let others: Vec<String> = self
            .map_rows
            .keys()
            .filter(|path| *path != key && !path.contains(['.', '[']))
            .cloned()
            .collect();
        for other in others {
            self.resync_map_rows(&other, true);
        }
    }

    /// Populate YAML, numeric, and key-value buffers from the current values in
    /// `self.draft.with`.
    fn seed_buffers_from_draft(&mut self) {
        let fields: Vec<(String, serde_json::Value, bool)> = self
            .partitioned
            .all_fields()
            .map(|f| (f.key.clone(), f.schema.clone(), f.required))
            .collect();
        for (key, schema, required) in fields {
            let value = self.draft.with.get(&key).cloned();
            self.seed_buffers_for_value(&key, &schema, value.as_ref(), required);
        }
    }

    fn seed_buffers_for_value(
        &mut self,
        path: &str,
        schema: &serde_json::Value,
        value: Option<&serde_json::Value>,
        required: bool,
    ) {
        match classify_schema(schema) {
            SchemaWidgetKind::Integer | SchemaWidgetKind::Number => {
                if let Some(v) = value {
                    let s = match v {
                        serde_json::Value::Number(n) => n.to_string(),
                        serde_json::Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    self.number_buffers.insert(path.to_string(), s);
                }
            }
            SchemaWidgetKind::StringMap => {
                if let Some(obj) = value.and_then(serde_json::Value::as_object) {
                    let rows: Vec<(String, String)> = obj
                        .iter()
                        .map(|(k, v)| {
                            let vs = v
                                .as_str()
                                .map_or_else(|| v.to_string(), std::string::ToString::to_string);
                            (k.clone(), vs)
                        })
                        .collect();
                    self.map_rows.insert(path.to_string(), rows);
                } else {
                    // A mapping taken out of the draft leaves no rows behind to
                    // come back when the shared table draws it again
                    // (`a_mapping_taken_out_of_the_draft_leaves_no_rows`).
                    self.map_rows.remove(path);
                }
            }
            SchemaWidgetKind::FreeFormYaml => {
                if let Some(v) = value {
                    if let Ok(yaml) = serde_yaml::to_string(v) {
                        let cleaned = yaml
                            .strip_prefix("---\n")
                            .unwrap_or(&yaml)
                            .trim_end()
                            .to_string();
                        self.yaml_buffers.insert(path.to_string(), cleaned);
                    }
                }
            }
            SchemaWidgetKind::FixedObject => {
                let has_value = value
                    .and_then(serde_json::Value::as_object)
                    .is_some_and(|o| !o.is_empty());
                if required || has_value {
                    self.expanded_groups.insert(path.to_string());
                }
                if let Some(props) = schema
                    .get("properties")
                    .and_then(serde_json::Value::as_object)
                {
                    let reqs = required_keys_in(schema);
                    let obj = value.and_then(serde_json::Value::as_object);
                    for (sub_k, sub_schema) in props {
                        let sub_path = format!("{path}.{sub_k}");
                        let sub_val = obj.and_then(|o| o.get(sub_k));
                        self.seed_buffers_for_value(
                            &sub_path,
                            sub_schema,
                            sub_val,
                            reqs.contains(sub_k.as_str()),
                        );
                    }
                }
            }
            SchemaWidgetKind::ObjectArray => {
                if let (Some(arr), Some(item_schema)) = (
                    value.and_then(serde_json::Value::as_array),
                    schema.get("items"),
                ) {
                    let props = item_schema
                        .get("properties")
                        .and_then(serde_json::Value::as_object);
                    let reqs = required_keys_in(item_schema);
                    if let Some(props) = props {
                        for (idx, item) in arr.iter().enumerate() {
                            let obj = item.as_object();
                            for (sub_k, sub_schema) in props {
                                let sub_path = format!("{path}[{idx}].{sub_k}");
                                let sub_val = obj.and_then(|o| o.get(sub_k));
                                self.seed_buffers_for_value(
                                    &sub_path,
                                    sub_schema,
                                    sub_val,
                                    reqs.contains(sub_k.as_str()),
                                );
                            }
                        }
                    }
                }
            }
            SchemaWidgetKind::StringEnum
            | SchemaWidgetKind::Boolean
            | SchemaWidgetKind::StringPlain
            | SchemaWidgetKind::StringArray => {}
        }
    }

    /// What the slot's [`OperatorUi::follow`] hook gives for the draft as it
    /// stands: the key that follows and the value the slot derives for it.
    /// `None` when the slot has no hook, and when the step is a saved one
    /// being edited or a kept one being corrected, whose table later steps
    /// may read under the name it has.
    fn derived_now(&self) -> Option<(&'static str, String)> {
        if self.step_name_locked() {
            return None;
        }
        let hook = self.slot?.follow?;
        hook(&self.draft)
    }

    /// `name`, or `name_2`, `name_3` and so on when the Protocol already has a
    /// table or a step called `name` in any case, so a followed table name
    /// does not replace a table another step makes
    /// (`a_followed_output_steps_past_a_table_the_protocol_has`).
    fn free_table_name(&self, name: &str) -> String {
        let taken: Vec<String> = self
            .tables
            .iter()
            .chain(&self.existing_step_names)
            .cloned()
            .collect();
        operator_ui::unique_step_name(name, &taken)
    }

    /// The key that follows and the value it should hold now: what
    /// [`Self::derived_now`] gives, kept off the names the Protocol has taken.
    fn follow_now(&self) -> Option<(&'static str, String)> {
        let (key, derived) = self.derived_now()?;
        Some((key, self.free_table_name(&derived)))
    }

    /// Run the slot's [`OperatorUi::follow`] hook after a change: its key takes
    /// the new value while it still holds the last one given, and stops
    /// following once it holds another.
    pub fn apply_follow(&mut self) {
        let Some(last) = self.followed.clone() else {
            return;
        };
        let Some((key, next)) = self.follow_now() else {
            return;
        };
        let held = self.draft.with.get(key).and_then(serde_json::Value::as_str);
        if held != Some(last.as_str()) {
            self.followed = None;
            return;
        }
        if next != last {
            self.draft
                .with
                .insert(key.to_string(), serde_json::Value::String(next.clone()));
            self.followed = Some(next);
        }
    }

    /// Re-run live in-process validation via [`arc::spec::check_operator_with`],
    /// then the slot's own check, whose faults join arc's under their keys and
    /// make the result invalid.
    pub fn revalidate(&mut self) {
        let with = self.draft.with_object();
        self.check =
            arc::spec::check_operator_with(&self.draft.op_ref, &with).map_err(|e| e.to_string());
        self.slot_faults = self.run_slot_check();
        if let Ok(res) = &mut self.check {
            for (key, sentence) in &self.slot_faults {
                res.valid = false;
                res.faults.push(arc::spec::WithFault {
                    path: Some(format!("with.{key}")),
                    message: sentence.clone(),
                });
            }
        }
    }

    /// What the slot's own check finds in the draft now.
    fn run_slot_check(&self) -> Vec<(String, String)> {
        self.slot
            .and_then(|slot| slot.check)
            .map(|check| check(&self.draft, self.protocol_dir.as_deref()))
            .unwrap_or_default()
    }

    /// Validate again when the slot's own check answers differently from the
    /// last validation with no edit between, as it does when a file it reads
    /// has changed on disk. Returns whether it validated.
    pub fn revalidate_if_slot_check_moved(&mut self) -> bool {
        if self.slot.and_then(|slot| slot.check).is_none()
            || self.run_slot_check() == self.slot_faults
        {
            return false;
        }
        self.revalidate();
        true
    }

    /// Refresh non-secret saved credential metadata and current Protocol
    /// bindings from `vault` without reading any Keychain secret value.
    pub fn sync_vault(
        &mut self,
        vault: &crate::secrets::CredentialsVault,
        protocol_dir: Option<&std::path::Path>,
    ) {
        self.sync_vault_with_databases(
            vault,
            &crate::databases::SavedDatabases::in_memory(),
            protocol_dir,
        );
    }

    /// Like [`Self::sync_vault`], also excluding credentials owned by a saved
    /// database (or saved credentials when `databases.json` failed to load).
    pub fn sync_vault_with_databases(
        &mut self,
        vault: &crate::secrets::CredentialsVault,
        databases: &crate::databases::SavedDatabases,
        protocol_dir: Option<&std::path::Path>,
    ) {
        self.secret_candidates = vault
            .entries()
            .iter()
            .filter(|entry| !databases.owns_credential(&entry.id))
            .filter_map(|entry| match &entry.kind {
                crate::secrets::CredentialKind::Single { suggested_env, .. } => {
                    Some(operator_ui::SecretCandidate {
                        id: entry.id.clone(),
                        label: entry.label.clone(),
                        suggested_env: suggested_env.clone(),
                    })
                }
                crate::secrets::CredentialKind::Group { .. } => None,
            })
            .collect();
        self.group_candidates = vault
            .entries()
            .iter()
            .filter(|entry| !databases.owns_credential(&entry.id))
            .filter_map(|entry| match &entry.kind {
                crate::secrets::CredentialKind::Group { template, slots } => {
                    Some(operator_ui::GroupCandidate {
                        id: entry.id.clone(),
                        label: entry.label.clone(),
                        template: *template,
                        slots: slots.keys().cloned().collect(),
                    })
                }
                crate::secrets::CredentialKind::Single { .. } => None,
            })
            .collect();
        self.protocol_bindings.clear();
        if let Some(dir) = protocol_dir {
            if let Some(bindings) = vault.bindings_for_protocol(dir) {
                for (env_var, binding) in bindings {
                    if databases.owns_credential(&binding.entry_id) {
                        continue;
                    }
                    if let Some(entry) = vault.entry(&binding.entry_id) {
                        if entry.item_id_for_slot(binding.slot.as_deref()).is_some() {
                            let label = match binding.slot.as_deref() {
                                Some(slot) => format!("{} ({slot})", entry.label),
                                None => entry.label.clone(),
                            };
                            self.protocol_bindings
                                .insert(env_var.clone(), (entry.id.clone(), label));
                        }
                    }
                }
            }
        }
        // Drop any pending pick referencing a credential or slot that was deleted,
        // including per-row buffered `headers_env` picks
        // (`sync_vault_prunes_deleted_credentials_from_headers_env_rows`).
        let pick_still_valid = |pick: &crate::secrets_picker::SecretPick| match pick.slot.as_deref()
        {
            None => self.secret_candidates.iter().any(|c| c.id == pick.entry_id),
            Some(slot) => self
                .group_candidates
                .iter()
                .any(|g| g.id == pick.entry_id && g.slots.iter().any(|s| s == slot)),
        };
        self.secret_picks.retain(|_, pick| pick_still_valid(pick));
        if let Some(rows) = &mut self.headers_env_rows {
            for row in rows {
                if row
                    .pending_pick
                    .as_ref()
                    .is_some_and(|p| !pick_still_valid(p))
                {
                    row.pending_pick = None;
                }
            }
        }
    }

    /// Title drawn at the top of the form: catalogue title when present,
    /// otherwise the operator's bare name in words.
    #[must_use]
    pub fn title(&self) -> String {
        if !self.description.title.is_empty() {
            self.description.title.clone()
        } else {
            operator_ui::title(&self.draft.op_name)
        }
    }

    /// Whether the step name field is locked read-only (in `Edit` mode or while
    /// correcting an existing kept step in place).
    #[must_use]
    pub const fn step_name_locked(&self) -> bool {
        matches!(self.mode, OperatorFormMode::Edit) || self.corrects.is_some()
    }

    /// Validate the step name when editable (returns `None` when
    /// [`Self::step_name_locked`] is true).
    #[must_use]
    pub fn step_name_fault(&self) -> Option<String> {
        if self.step_name_locked() {
            return None;
        }
        let name = self.draft.step_name.trim();
        if name.is_empty() {
            return Some("Step name is required.".to_string());
        }
        if name.contains(':') || name.chars().any(char::is_whitespace) {
            return Some("Step name cannot contain spaces or ':'.".to_string());
        }
        None
    }

    /// Validate the optional one-line step description.
    #[must_use]
    pub fn description_fault(&self) -> Option<String> {
        if self.draft.description.contains('\n') || self.draft.description.contains('\r') {
            return Some("Description must be one single line.".to_string());
        }
        None
    }

    /// The lines the slot says under the form's notice for the draft as it stands
    /// ([`OperatorUi::notes`]), empty for an operator with no slot or a slot with no notes.
    #[must_use]
    pub fn notes(&self) -> Vec<String> {
        self.slot
            .and_then(|slot| slot.notes)
            .map(|notes| notes(&self.draft))
            .unwrap_or_default()
    }

    /// Whether the form currently passes client-side parse checks,
    /// step-name/description checks, and [`arc::spec::check_operator_with`].
    #[must_use]
    pub fn can_keep(&self) -> bool {
        self.parse_errors.is_empty()
            && self.step_name_fault().is_none()
            && self.description_fault().is_none()
            && matches!(&self.check, Ok(res) if res.valid)
    }

    /// Every validation fault attached to `path` (such as `"source"`,
    /// `"inputs"`, or `"inputs[0].role"`).
    #[must_use]
    pub fn faults_for_path(&self, path: &str) -> Vec<String> {
        let check_faults = self
            .check
            .as_ref()
            .map(|res| res.faults.as_slice())
            .unwrap_or_default();
        collect_faults_for_path(path, &self.parse_errors, check_faults)
    }

    /// Validation and parse faults at or nested under `path`
    /// (`with.<path>`, `with.<path>.*`, or `with.<path>[*]`), preserving each
    /// fault's path for bespoke nested widgets (`headers_env`, `credential`,
    /// `auth`).
    #[must_use]
    pub fn faults_under_path(&self, path: &str) -> Vec<(Option<String>, String)> {
        let with_path = format!("with.{path}");
        let dot_prefix = format!("{with_path}.");
        let arr_prefix = format!("{with_path}[");
        let bare_dot = format!("{path}.");
        let bare_arr = format!("{path}[");
        let matches = |fp: &str| {
            fp == with_path
                || fp == path
                || fp.starts_with(&dot_prefix)
                || fp.starts_with(&arr_prefix)
                || fp.starts_with(&bare_dot)
                || fp.starts_with(&bare_arr)
        };
        let mut out = Vec::new();
        for (fp, err) in &self.parse_errors {
            if matches(fp) {
                out.push((Some(fp.clone()), err.clone()));
            }
        }
        if let Ok(res) = &self.check {
            for fault in &res.faults {
                if let Some(fp) = fault.path.as_deref() {
                    if matches(fp)
                        && !out
                            .iter()
                            .any(|(p, m)| p.as_deref() == Some(fp) && m == &fault.message)
                    {
                        out.push((Some(fp.to_string()), fault.message.clone()));
                    }
                }
            }
        }
        out
    }

    /// Top-level / cross-field faults not matched by a rendered field path,
    /// plus any top-level error from `check_operator_with`.
    #[must_use]
    pub fn unmatched_faults(&self) -> Vec<String> {
        let mut out = Vec::new();
        match &self.check {
            Err(err) => out.push(err.clone()),
            Ok(res) => {
                for fault in &res.faults {
                    if fault.path.is_none() {
                        out.push(fault.message.clone());
                    }
                }
            }
        }
        out
    }

    /// First blocking fault across step name, description, parse errors, and
    /// `arc::spec::check_operator_with`.
    #[must_use]
    pub fn first_fault(&self) -> Option<String> {
        if let Some(err) = self.step_name_fault() {
            return Some(err);
        }
        if let Some(err) = self.description_fault() {
            return Some(err);
        }
        if let Some((path, err)) = self.parse_errors.iter().next() {
            return Some(format!("{path}: {err}"));
        }
        match &self.check {
            Err(err) => Some(err.clone()),
            Ok(res) if !res.valid => res.faults.first().map(|f| match &f.path {
                Some(p) => format!("{p}: {}", f.message),
                None => f.message.clone(),
            }),
            Ok(_) => None,
        }
    }

    /// Total number of active blocking faults.
    #[must_use]
    pub fn fault_count(&self) -> usize {
        let mut count = self.parse_errors.len();
        if self.step_name_fault().is_some() {
            count += 1;
        }
        if self.description_fault().is_some() {
            count += 1;
        }
        match &self.check {
            Err(_) => count += 1,
            Ok(res) if !res.valid => count += res.faults.len(),
            Ok(_) => {}
        }
        count
    }

    /// Whether any multiline YAML textarea rendered by this form currently has
    /// egui keyboard focus.
    #[must_use]
    pub fn has_focused_multiline(&self, ctx: &egui::Context) -> bool {
        ctx.memory(|m| self.multiline_ids.iter().any(|id| m.has_focus(*id)))
    }

    /// Update a free-form YAML object field at top-level `key` from raw YAML
    /// text, recording any syntax or non-mapping error under `with.<key>`
    /// without clearing the buffer, and re-running live validation.
    pub fn set_yaml_field(&mut self, key: &str, yaml_text: &str) {
        self.yaml_buffers
            .insert(key.to_string(), yaml_text.to_string());
        let with_path = format!("with.{key}");
        if yaml_text.trim().is_empty() {
            self.parse_errors.remove(&with_path);
            self.draft.with.remove(key);
        } else {
            match parse_yaml_mapping(yaml_text) {
                Ok(val) => {
                    self.parse_errors.remove(&with_path);
                    self.draft.with.insert(key.to_string(), val);
                }
                Err(err) => {
                    self.parse_errors.insert(with_path, err);
                }
            }
        }
        self.revalidate();
    }

    /// Populate a free-form YAML object field at `key` from
    /// `self.description.example`. Returns `true` when an example snippet was
    /// found and applied.
    pub fn insert_example_for_field(&mut self, key: &str) -> bool {
        let Some(snippet) = example_yaml_for_key(&self.description.example, key) else {
            return false;
        };
        self.set_yaml_field(key, &snippet);
        true
    }

    /// Clear items from a top-level array field `key`, keeping `[]` when
    /// `keep_empty_array` is true (e.g. `minItems >= 1` or required) so live
    /// validation reports the `with.<key>` fault, and re-running validation.
    pub fn clear_array_field(&mut self, key: &str, keep_empty_array: bool) {
        self.prune_child_buffers(key);
        if keep_empty_array {
            self.draft
                .with
                .insert(key.to_string(), serde_json::Value::Array(Vec::new()));
        } else {
            self.draft.with.remove(key);
        }
        self.revalidate();
    }

    /// Remove cached child text/map/parse buffers whose path starts with
    /// `<prefix>[` or `<prefix>.`.
    fn prune_child_buffers(&mut self, prefix: &str) {
        prune_buffers_under_prefix(
            prefix,
            &mut self.yaml_buffers,
            &mut self.number_buffers,
            &mut self.map_rows,
            &mut self.parse_errors,
        );
    }

    /// Convert this validated form into an [`OperatorStep`] carrying the
    /// resolved typed `reads` and `produces` assets from
    /// [`arc::spec::check_operator_with`].
    ///
    /// # Errors
    ///
    /// Returns the first validation fault when the draft is not valid.
    pub fn to_operator_step(&self) -> Result<OperatorStep, String> {
        if let Some(fault) = self.first_fault() {
            return Err(fault);
        }
        let res = match &self.check {
            Ok(res) if res.valid => res,
            Ok(_) => return Err("Operator configuration is not valid.".to_string()),
            Err(err) => return Err(err.clone()),
        };
        let (reads, produces) = match &res.assets {
            Some(assets) => (
                assets.reads.iter().cloned().map(TypedAsset::from).collect(),
                assets
                    .produces
                    .iter()
                    .cloned()
                    .map(TypedAsset::from)
                    .collect(),
            ),
            None => (Vec::new(), Vec::new()),
        };
        let description = {
            let trimmed = self.draft.description.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        };
        let referenced = operator_ui::web_creds::referenced_env_vars(&self.draft.with);
        let secret_picks: BTreeMap<String, crate::secrets_picker::SecretPick> = self
            .secret_picks
            .iter()
            .filter(|(_, pick)| {
                crate::secrets::is_valid_env_var_name(&pick.env_var)
                    && referenced.contains(&pick.env_var)
            })
            .map(|(field_key, pick)| (field_key.clone(), pick.clone()))
            .collect();
        Ok(OperatorStep {
            op_ref: self.draft.op_ref.clone(),
            with: self.draft.with_object(),
            reads,
            produces,
            description,
            secret_picks,
        })
    }
}

/// Parse `raw` as a YAML mapping into a `serde_json::Value::Object`.
fn parse_yaml_mapping(raw: &str) -> Result<serde_json::Value, String> {
    let val: serde_json::Value =
        serde_yaml::from_str(raw).map_err(|e| format!("Invalid YAML: {e}"))?;
    if !val.is_object() {
        return Err("Expected a YAML mapping (key: value), not a scalar or list.".to_string());
    }
    Ok(val)
}

/// Required property names declared by an object JSON Schema.
fn required_keys_in(schema: &serde_json::Value) -> BTreeSet<&str> {
    schema
        .get("required")
        .and_then(serde_json::Value::as_array)
        .map(|arr| arr.iter().filter_map(serde_json::Value::as_str).collect())
        .unwrap_or_default()
}

/// Format a numeric schema's range and `x-ends` hint (e.g. `"≥ 2 · local to global"`).
fn numeric_range_hint(schema: &serde_json::Value) -> Option<String> {
    let min = schema.get("minimum").and_then(serde_json::Value::as_f64);
    let max = schema.get("maximum").and_then(serde_json::Value::as_f64);
    let ex_max = schema
        .get("exclusiveMaximum")
        .and_then(serde_json::Value::as_f64);
    let range = match (min, max, ex_max) {
        (Some(lo), Some(hi), _) => Some(format!("{lo} to {hi}")),
        (Some(lo), None, Some(hi)) => Some(format!("{lo} to <{hi}")),
        (Some(lo), None, None) => Some(format!("\u{2265} {lo}")),
        (None, Some(hi), _) => Some(format!("\u{2264} {hi}")),
        (None, None, Some(hi)) => Some(format!("< {hi}")),
        (None, None, None) => None,
    };
    let ends = schema
        .get("x-ends")
        .and_then(serde_json::Value::as_array)
        .filter(|arr| arr.len() == 2)
        .and_then(|arr| Some(format!("{} to {}", arr[0].as_str()?, arr[1].as_str()?)));
    match (range, ends) {
        (Some(r), Some(e)) => Some(format!("{r} \u{b7} {e}")),
        (Some(r), None) => Some(r),
        (None, Some(e)) => Some(e),
        (None, None) => None,
    }
}

/// Format a schema `"default"` value as concise hint text.
fn default_hint(schema: &serde_json::Value) -> Option<String> {
    let def = schema.get("default")?;
    match def {
        serde_json::Value::String(s) => Some(format!("default: {s}")),
        serde_json::Value::Number(n) => Some(format!("default: {n}")),
        serde_json::Value::Bool(b) => Some(format!("default: {b}")),
        _ => None,
    }
}

/// Short first sentence of a schema description for compact inline display.
fn first_sentence(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    for (i, ch) in trimmed.char_indices() {
        if matches!(ch, '.' | '?' | '!') {
            let next = i + ch.len_utf8();
            if trimmed
                .get(next..)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
            {
                let prefix = &trimmed[..=i];
                if !prefix.ends_with("e.g.") && !prefix.ends_with("i.e.") {
                    return prefix.to_string();
                }
            }
        }
    }
    trimmed.to_string()
}

/// Palette and font handles shared across widget helpers while drawing one
/// frame of [`draw_operator_form`].
struct DrawStyle {
    mode: Mode,
    font: egui::FontId,
    code_font: egui::FontId,
    primary: egui::Color32,
    secondary: egui::Color32,
    muted: egui::Color32,
    border: egui::Color32,
    critical: egui::Color32,
    good: egui::Color32,
}

impl DrawStyle {
    fn new(mode: Mode) -> Self {
        let sem = semantic(mode.is_dark());
        Self {
            mode,
            font: ui_font(),
            code_font: mono_font(),
            primary: chrome::colour(sem.text.primary),
            secondary: chrome::colour(sem.text.secondary),
            muted: chrome::colour(sem.text.muted),
            border: chrome::colour(sem.borders.subtle),
            critical: chrome::tone_colour(Tone::Critical, mode),
            good: chrome::tone_colour(Tone::Good, mode),
        }
    }
}

/// Mutable form buffers and read-only metadata passed down recursive schema
/// widget rendering so each helper stays small and well under argument limits.
struct FieldRenderCx<'a> {
    style: &'a DrawStyle,
    example: &'a str,
    tables: &'a [String],
    columns: &'a [String],
    assets: &'a [String],
    yaml_buffers: &'a mut BTreeMap<String, String>,
    number_buffers: &'a mut BTreeMap<String, String>,
    map_rows: &'a mut BTreeMap<String, Vec<(String, String)>>,
    parse_errors: &'a mut BTreeMap<String, String>,
    expanded_groups: &'a mut BTreeSet<String>,
    multiline_ids: &'a mut Vec<egui::Id>,
    destination_ask: &'a mut Option<(String, crate::destination_picker::DestinationAsk)>,
    protocol_dir: Option<&'a std::path::Path>,
    check_faults: &'a [arc::spec::WithFault],
    changed: bool,
}

/// Collect client-side parse errors and `check_operator_with` faults matching
/// `path` (or `"with.<path>"`), deduplicated in order.
fn collect_faults_for_path(
    path: &str,
    parse_errors: &BTreeMap<String, String>,
    check_faults: &[arc::spec::WithFault],
) -> Vec<String> {
    let with_path = format!("with.{path}");
    let mut out = Vec::new();
    if let Some(err) = parse_errors.get(&with_path) {
        out.push(err.clone());
    }
    for fault in check_faults {
        if fault
            .path
            .as_deref()
            .is_some_and(|fp| fp == with_path || fp == path)
            && !out.contains(&fault.message)
        {
            out.push(fault.message.clone());
        }
    }
    out
}

/// Remove cached child text, map, and parse-error buffers whose path starts
/// with `<prefix>.` or `<prefix>[`.
fn prune_buffers_under_prefix(
    prefix: &str,
    yaml_buffers: &mut BTreeMap<String, String>,
    number_buffers: &mut BTreeMap<String, String>,
    map_rows: &mut BTreeMap<String, Vec<(String, String)>>,
    parse_errors: &mut BTreeMap<String, String>,
) {
    let dot_prefix = format!("{prefix}.");
    let arr_prefix = format!("{prefix}[");
    let matches = |k: &String| k.starts_with(&dot_prefix) || k.starts_with(&arr_prefix);
    yaml_buffers.retain(|k, _| !matches(k));
    number_buffers.retain(|k, _| !matches(k));
    map_rows.retain(|k, _| !matches(k));
    let err_dot = format!("with.{prefix}.");
    let err_arr = format!("with.{prefix}[");
    parse_errors.retain(|k, _| !k.starts_with(&err_dot) && !k.starts_with(&err_arr));
}

impl FieldRenderCx<'_> {
    fn faults_for(&self, path: &str) -> Vec<String> {
        collect_faults_for_path(path, self.parse_errors, self.check_faults)
    }

    fn prune_children(&mut self, prefix: &str) {
        prune_buffers_under_prefix(
            prefix,
            self.yaml_buffers,
            self.number_buffers,
            self.map_rows,
            self.parse_errors,
        );
    }
}

/// Metadata describing one property node being rendered by the recursive schema
/// widget renderer.
struct PropMeta<'a> {
    path: &'a str,
    label: &'a str,
    section: FieldSection,
    schema: &'a serde_json::Value,
    required: bool,
    dual_read_write: bool,
    role_kind: Option<&'a str>,
    role_description: Option<&'a str>,
}

/// Draw the shared schema-driven operator form inside the Inspector's Operation
/// section.
pub fn draw_operator_form(
    making: &mut MakingOperator,
    ui: &mut egui::Ui,
    mode: Mode,
) -> OperatorFormEvent {
    let style = DrawStyle::new(mode);
    making.multiline_ids.clear();
    // A slot's check may read a file, which can change with no edit here.
    making.revalidate_if_slot_check_moved();

    let mut changed = false;
    let mut event = OperatorFormEvent::None;

    // Header: catalogue title + op_ref badge + calm notice.
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new(making.title())
                .font(style.font.clone())
                .color(style.primary),
        );
        ui.label(
            egui::RichText::new(&making.draft.op_ref)
                .font(style.code_font.clone())
                .color(style.muted),
        );
    });
    let notice = match making.mode {
        OperatorFormMode::Create => create_notice(),
        OperatorFormMode::Edit => edit_notice(),
    };
    ui.label(
        egui::RichText::new(notice)
            .font(style.font.clone())
            .color(style.muted),
    );
    for note in making.notes() {
        ui.add(
            egui::Label::new(
                egui::RichText::new(note)
                    .font(style.font.clone())
                    .color(style.muted),
            )
            .wrap(),
        );
    }

    if !making.initial_focus_done {
        making.initial_focus_done = true;
        if making.mode == OperatorFormMode::Create {
            if let Some(first_field) = making.partitioned.all_fields().next() {
                ui.memory_mut(|m| m.request_focus(field_id(&first_field.key)));
            } else {
                ui.memory_mut(|m| m.request_focus(step_name_id()));
            }
        }
    }

    // Step name (editable when creating a fresh step, read-only when editing a
    // saved step or correcting an existing kept step in place).
    ui.add_space(spacing::SPACE_3);
    ui.label(
        egui::RichText::new("Step name")
            .font(style.font.clone())
            .color(style.secondary),
    );
    if making.step_name_locked() {
        ui.label(
            egui::RichText::new(&making.draft.step_name)
                .font(style.code_font.clone())
                .color(style.muted),
        );
    } else {
        let before = making.draft.step_name.clone();
        egui::TextEdit::singleline(&mut making.draft.step_name)
            .id(step_name_id())
            .font(style.code_font.clone())
            .text_color(style.primary)
            .desired_width(f32::INFINITY)
            .show(ui);
        if making.draft.step_name != before {
            making.step_name_edited = true;
            changed = true;
        }
        if let Some(fault) = making.step_name_fault() {
            ui.label(
                egui::RichText::new(fault)
                    .font(style.font.clone())
                    .color(style.critical),
            );
        }
    }

    // Optional one-line description.
    ui.add_space(spacing::SPACE_2);
    ui.label(
        egui::RichText::new("Description")
            .font(style.font.clone())
            .color(style.secondary),
    );
    let desc_before = making.draft.description.clone();
    egui::TextEdit::singleline(&mut making.draft.description)
        .id(description_id())
        .font(style.font.clone())
        .text_color(style.primary)
        .hint_text("Optional one-line note")
        .desired_width(f32::INFINITY)
        .show(ui);
    if making.draft.description != desc_before {
        changed = true;
    }
    if let Some(fault) = making.description_fault() {
        ui.label(
            egui::RichText::new(fault)
                .font(style.font.clone())
                .color(style.critical),
        );
    }

    // Snapshot partitioned sections so we can borrow `making` cleanly per field.
    let reads = making.partitioned.reads.clone();
    let writes = making.partitioned.writes.clone();
    let required_params = making.partitioned.required_params.clone();
    let visible_optional = making.partitioned.visible_optional_params.clone();
    let folded_optional = making.partitioned.folded_optional_params.clone();

    if !reads.is_empty() {
        ui.add_space(spacing::SPACE_4);
        section_heading(ui, "READS", &style);
        for field in &reads {
            changed |= draw_top_level_field(making, field, ui, &style);
        }
    }

    if !writes.is_empty() {
        ui.add_space(spacing::SPACE_4);
        section_heading(ui, "WRITES", &style);
        for field in &writes {
            changed |= draw_top_level_field(making, field, ui, &style);
        }
    }

    if !required_params.is_empty() || !visible_optional.is_empty() || !folded_optional.is_empty() {
        ui.add_space(spacing::SPACE_4);
        section_heading(ui, "PARAMETERS", &style);
        for field in &required_params {
            changed |= draw_top_level_field(making, field, ui, &style);
        }
        for field in &visible_optional {
            changed |= draw_top_level_field(making, field, ui, &style);
        }
        if !folded_optional.is_empty() {
            ui.add_space(spacing::SPACE_2);
            let arrow = if making.optional_expanded {
                "\u{25be}"
            } else {
                "\u{25b8}"
            };
            let label = format!("{arrow} Optional settings ({})", folded_optional.len());
            if ui
                .add(
                    egui::Button::new(
                        egui::RichText::new(label)
                            .font(style.font.clone())
                            .color(style.secondary),
                    )
                    .frame(false),
                )
                .clicked()
            {
                making.optional_expanded = !making.optional_expanded;
            }
            if making.optional_expanded {
                for field in &folded_optional {
                    changed |= draw_top_level_field(making, field, ui, &style);
                }
            }
        }
    }

    if changed {
        making.refresh_derived_names();
        making.revalidate();
    }

    // Cross-field / whole-block faults (faults with path == None).
    for fault in making.unmatched_faults() {
        ui.add_space(spacing::SPACE_2);
        ui.label(
            egui::RichText::new(fault)
                .font(style.font.clone())
                .color(style.critical),
        );
    }

    // Foot summary bar + primary/cancel buttons.
    ui.add_space(spacing::SPACE_3);
    let can_keep = making.can_keep();
    if can_keep {
        let ready = match making.mode {
            OperatorFormMode::Create => "Ready to keep",
            OperatorFormMode::Edit => "Ready to save",
        };
        ui.label(
            egui::RichText::new(ready)
                .font(style.font.clone())
                .color(style.good),
        );
    } else if let Some(first) = making.first_fault() {
        let total = making.fault_count();
        let summary = if total > 1 {
            format!("{first} (+{} more)", total - 1)
        } else {
            first
        };
        ui.label(
            egui::RichText::new(summary)
                .font(style.font.clone())
                .color(style.critical),
        );
    }

    ui.add_space(spacing::SPACE_2);
    ui.horizontal(|ui| {
        let primary_label = match making.mode {
            OperatorFormMode::Create => "Keep step",
            OperatorFormMode::Edit => "Save changes",
        };
        if ui
            .add_enabled(
                can_keep,
                egui::Button::new(egui::RichText::new(primary_label).font(style.font.clone())),
            )
            .clicked()
        {
            event = match making.mode {
                OperatorFormMode::Create => OperatorFormEvent::Keep,
                OperatorFormMode::Edit => OperatorFormEvent::Save,
            };
        }
        if ui
            .button(egui::RichText::new("Cancel").font(style.font.clone()))
            .clicked()
        {
            event = OperatorFormEvent::Cancel;
        }
    });

    let keys_hint = match making.mode {
        OperatorFormMode::Create => {
            "\u{21b5} / \u{2318}\u{21b5} keep \u{b7} Esc cancel".to_string()
        }
        OperatorFormMode::Edit => match crate::inspector::command_key("save-protocol") {
            Some(key) => format!("{key} save \u{b7} Esc cancel"),
            None => "Esc cancel".to_string(),
        },
    };
    ui.label(
        egui::RichText::new(keys_hint)
            .font(style.font)
            .color(style.muted),
    );

    if event != OperatorFormEvent::None {
        event
    } else if changed {
        OperatorFormEvent::Changed
    } else {
        OperatorFormEvent::None
    }
}

fn section_heading(ui: &mut egui::Ui, text: &str, style: &DrawStyle) {
    ui.label(
        egui::RichText::new(text)
            .font(style.font.clone())
            .color(style.muted),
    );
}

/// Keep a destination's refusal as its field's fault, or clear the one kept.
fn record_refusal(
    parse_errors: &mut BTreeMap<String, String>,
    path: &str,
    refused: Option<&'static str>,
) {
    let with_path = format!("with.{path}");
    if let Some(why) = refused {
        parse_errors.insert(with_path, why.to_string());
    } else if parse_errors
        .get(&with_path)
        .is_some_and(|held| held == crate::destination_picker::INSIDE_ONLY)
    {
        parse_errors.remove(&with_path);
    }
}

/// Draw one top-level `with:` property, giving the slot's [`OperatorUi::field_widget`]
/// hook first refusal before falling through to the shared schema renderer.
fn draw_top_level_field(
    making: &mut MakingOperator,
    field: &FieldSpec,
    ui: &mut egui::Ui,
    style: &DrawStyle,
) -> bool {
    ui.add_space(spacing::SPACE_2);

    if let Some(hook) = making.slot.and_then(|s| s.field_widget) {
        let fault = making.faults_for_path(&field.key).into_iter().next();
        let nested_faults = making.faults_under_path(&field.key);
        let mut cx = OperatorFieldCx {
            draft: &mut making.draft,
            schema: &field.schema,
            required: field.required,
            fault: fault.as_deref(),
            nested_faults,
            protocol_dir: making.protocol_dir.as_deref(),
            tables: &making.tables,
            columns: &making.columns,
            assets: &making.assets,
            secret_candidates: &making.secret_candidates,
            group_candidates: &making.group_candidates,
            protocol_bindings: &making.protocol_bindings,
            secret_picks: &mut making.secret_picks,
            picker_action: &mut making.picker_action,
            destination_ask: &mut making.destination_ask,
            multiline_ids: &mut making.multiline_ids,
            headers_env_rows: &mut making.headers_env_rows,
            parse_errors: &mut making.parse_errors,
            refused: None,
            changed: false,
            mode: style.mode,
        };
        if hook(&field.key, &mut cx, ui) {
            let (mutated, refused) = (cx.changed, cx.refused);
            // The slot drew this field itself, so rows the shared table held
            // for it are not on screen: they follow the draft, and a fault over
            // one of them goes with it
            // (`a_fault_over_a_row_nobody_can_see_does_not_stop_keep`).
            making.resync_map_rows(&field.key, false);
            if mutated {
                // What the widget wrote to another field reaches that field's
                // table (`choosing_a_protocol_moves_the_outputs_tables_rows`).
                making.resync_other_map_rows(&field.key);
                // Keep text/YAML/map caches aligned if the bespoke widget wrote
                // into `draft.with`.
                let val = making.draft.with.get(&field.key).cloned();
                making.seed_buffers_for_value(
                    &field.key,
                    &field.schema,
                    val.as_ref(),
                    field.required,
                );
            }
            record_refusal(&mut making.parse_errors, &field.key, refused);
            return mutated;
        }
    }

    let check_faults: Vec<arc::spec::WithFault> = making
        .check
        .as_ref()
        .map(|r| r.faults.clone())
        .unwrap_or_default();
    let mut val = making.draft.with.get(&field.key).cloned();
    let mut rcx = FieldRenderCx {
        style,
        example: &making.description.example,
        tables: &making.tables,
        columns: &making.columns,
        assets: &making.assets,
        yaml_buffers: &mut making.yaml_buffers,
        number_buffers: &mut making.number_buffers,
        map_rows: &mut making.map_rows,
        parse_errors: &mut making.parse_errors,
        expanded_groups: &mut making.expanded_groups,
        multiline_ids: &mut making.multiline_ids,
        destination_ask: &mut making.destination_ask,
        protocol_dir: making.protocol_dir.as_deref(),
        check_faults: &check_faults,
        changed: false,
    };
    let meta = PropMeta {
        path: &field.key,
        label: &field.key,
        section: field.section,
        schema: &field.schema,
        required: field.required,
        dual_read_write: field.dual_read_write,
        role_kind: field.role_kind.as_deref(),
        role_description: field.role_description.as_deref(),
    };
    draw_schema_property(ui, &meta, &mut val, &mut rcx);
    if rcx.changed {
        match val {
            Some(v) => {
                making.draft.with.insert(field.key.clone(), v);
            }
            None => {
                making.draft.with.remove(&field.key);
            }
        }
    }
    rcx.changed
}

/// Render a field header line (name, optional required/dual badges, and short
/// schema sentence).
fn draw_field_label(ui: &mut egui::Ui, meta: &PropMeta<'_>, style: &DrawStyle) {
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new(meta.label)
                .font(style.font.clone())
                .color(style.primary),
        );
        if meta.required {
            ui.label(
                egui::RichText::new("required")
                    .font(style.font.clone())
                    .color(style.muted),
            );
        }
        if meta.dual_read_write {
            ui.label(
                egui::RichText::new("reads & writes")
                    .font(style.font.clone())
                    .color(style.secondary),
            );
        }
    });
    let desc = meta
        .schema
        .get("description")
        .and_then(serde_json::Value::as_str)
        .or(meta.role_description)
        .unwrap_or_default();
    let short = first_sentence(desc);
    if !short.is_empty() {
        ui.label(
            egui::RichText::new(short)
                .font(style.font.clone())
                .color(style.muted),
        );
    }
}

/// Render inline faults for `path` (and optional `pattern` hint on error).
fn draw_field_faults(ui: &mut egui::Ui, meta: &PropMeta<'_>, rcx: &FieldRenderCx<'_>) {
    let faults = rcx.faults_for(meta.path);
    if faults.is_empty() {
        return;
    }
    for fault in &faults {
        ui.label(
            egui::RichText::new(fault)
                .font(rcx.style.font.clone())
                .color(rcx.style.critical),
        );
    }
    if let Some(pattern) = meta
        .schema
        .get("pattern")
        .and_then(serde_json::Value::as_str)
    {
        ui.label(
            egui::RichText::new(format!("Expected pattern: {pattern}"))
                .font(rcx.style.code_font.clone())
                .color(rcx.style.muted),
        );
    }
}

/// Recursive JSON Schema property renderer covering the shapes in arc's
/// `with_schema` contract.
fn draw_schema_property(
    ui: &mut egui::Ui,
    meta: &PropMeta<'_>,
    value: &mut Option<serde_json::Value>,
    rcx: &mut FieldRenderCx<'_>,
) {
    let kind = classify_schema(meta.schema);
    if !matches!(
        kind,
        SchemaWidgetKind::Boolean | SchemaWidgetKind::FixedObject
    ) {
        draw_field_label(ui, meta, rcx.style);
    }
    match kind {
        SchemaWidgetKind::StringEnum => draw_enum_widget(ui, meta, value, rcx),
        SchemaWidgetKind::Boolean => draw_bool_widget(ui, meta, value, rcx),
        SchemaWidgetKind::Integer => draw_number_widget(ui, meta, value, rcx, true),
        SchemaWidgetKind::Number => draw_number_widget(ui, meta, value, rcx, false),
        SchemaWidgetKind::StringPlain => draw_string_widget(ui, meta, value, rcx),
        SchemaWidgetKind::StringArray => draw_string_array_widget(ui, meta, value, rcx),
        SchemaWidgetKind::StringMap => draw_string_map_widget(ui, meta, value, rcx),
        SchemaWidgetKind::FixedObject => draw_fixed_object_widget(ui, meta, value, rcx),
        SchemaWidgetKind::ObjectArray => draw_object_array_widget(ui, meta, value, rcx),
        SchemaWidgetKind::FreeFormYaml => draw_yaml_widget(ui, meta, value, rcx),
    }
    draw_field_faults(ui, meta, rcx);
}

fn draw_enum_widget(
    ui: &mut egui::Ui,
    meta: &PropMeta<'_>,
    value: &mut Option<serde_json::Value>,
    rcx: &mut FieldRenderCx<'_>,
) {
    let choices: Vec<&str> = meta
        .schema
        .get("enum")
        .and_then(serde_json::Value::as_array)
        .map(|arr| arr.iter().filter_map(serde_json::Value::as_str).collect())
        .unwrap_or_default();
    let default_val = meta
        .schema
        .get("default")
        .and_then(serde_json::Value::as_str);
    let current: Option<String> = value
        .as_ref()
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let effective = current.as_deref().or(default_val);

    if choices.len() > ENUM_CHIP_LIMIT {
        let selected_text = match (current.as_deref(), default_val) {
            (Some(c), _) => c.to_string(),
            (None, Some(d)) => format!("{d} (default)"),
            (None, None) => "Select\u{2026}".to_string(),
        };
        egui::ComboBox::from_id_salt(("op-enum-combo", meta.path))
            .selected_text(egui::RichText::new(selected_text).font(rcx.style.code_font.clone()))
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for choice in choices {
                    let active = effective == Some(choice);
                    let row_text = if default_val == Some(choice) {
                        format!("{choice} (default)")
                    } else {
                        choice.to_string()
                    };
                    if ui
                        .selectable_label(
                            active,
                            egui::RichText::new(row_text).font(rcx.style.code_font.clone()),
                        )
                        .clicked()
                    {
                        if !meta.required && default_val == Some(choice) {
                            *value = None;
                        } else {
                            *value = Some(serde_json::Value::String(choice.to_string()));
                        }
                        rcx.changed = true;
                    }
                }
            });
        return;
    }

    ui.horizontal_wrapped(|ui| {
        for choice in choices {
            let active = effective == Some(choice);
            let label_text = if current.is_none() && default_val == Some(choice) {
                format!("{choice} (default)")
            } else {
                choice.to_string()
            };
            let label = egui::RichText::new(label_text).font(rcx.style.font.clone());
            if chrome::selectable_row(ui, active, label).clicked() {
                if current.as_deref() == Some(choice) && !meta.required {
                    *value = None;
                } else {
                    *value = Some(serde_json::Value::String(choice.to_string()));
                }
                rcx.changed = true;
            }
        }
    });
}

fn draw_bool_widget(
    ui: &mut egui::Ui,
    meta: &PropMeta<'_>,
    value: &mut Option<serde_json::Value>,
    rcx: &mut FieldRenderCx<'_>,
) {
    let default_val = meta
        .schema
        .get("default")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let mut on = value
        .as_ref()
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(default_val);
    let text = egui::RichText::new(meta.label)
        .font(rcx.style.font.clone())
        .color(rcx.style.primary);
    if ui.checkbox(&mut on, text).changed() {
        *value = Some(serde_json::Value::Bool(on));
        rcx.changed = true;
    }
    let desc = meta
        .schema
        .get("description")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let short = first_sentence(desc);
    if !short.is_empty() {
        ui.label(
            egui::RichText::new(short)
                .font(rcx.style.font.clone())
                .color(rcx.style.muted),
        );
    }
}

fn draw_number_widget(
    ui: &mut egui::Ui,
    meta: &PropMeta<'_>,
    value: &mut Option<serde_json::Value>,
    rcx: &mut FieldRenderCx<'_>,
    integer: bool,
) {
    if let Some(hint) = numeric_range_hint(meta.schema) {
        ui.label(
            egui::RichText::new(hint)
                .font(rcx.style.font.clone())
                .color(rcx.style.muted),
        );
    }
    let buf = rcx
        .number_buffers
        .entry(meta.path.to_string())
        .or_insert_with(|| match value.as_ref() {
            Some(serde_json::Value::Number(n)) => n.to_string(),
            _ => String::new(),
        });
    let before = buf.clone();
    let hint = default_hint(meta.schema)
        .unwrap_or_else(|| if integer { "integer" } else { "number" }.to_string());
    egui::TextEdit::singleline(buf)
        .id(field_id(meta.path))
        .font(rcx.style.code_font.clone())
        .text_color(rcx.style.primary)
        .hint_text(hint)
        .desired_width(f32::INFINITY)
        .show(ui);
    if *buf != before {
        rcx.changed = true;
        let with_path = format!("with.{}", meta.path);
        let trimmed = buf.trim();
        if trimmed.is_empty() {
            rcx.parse_errors.remove(&with_path);
            *value = None;
        } else if integer {
            match trimmed.parse::<i64>() {
                Ok(n) => {
                    rcx.parse_errors.remove(&with_path);
                    *value = Some(serde_json::json!(n));
                }
                Err(_) => {
                    rcx.parse_errors
                        .insert(with_path, "Expected a whole number.".to_string());
                }
            }
        } else {
            match trimmed.parse::<f64>().ok().filter(|v| v.is_finite()) {
                Some(v) => match serde_json::Number::from_f64(v) {
                    Some(n) => {
                        rcx.parse_errors.remove(&with_path);
                        *value = Some(serde_json::Value::Number(n));
                    }
                    None => {
                        rcx.parse_errors
                            .insert(with_path, "Expected a finite number.".to_string());
                    }
                },
                None => {
                    rcx.parse_errors
                        .insert(with_path, "Expected a number.".to_string());
                }
            }
        }
    }
}

/// Whether `path` is a property of `with:` itself, not one inside another.
fn is_top_level(path: &str) -> bool {
    !path.contains(['.', '['])
}

fn draw_string_widget(
    ui: &mut egui::Ui,
    meta: &PropMeta<'_>,
    value: &mut Option<serde_json::Value>,
    rcx: &mut FieldRenderCx<'_>,
) {
    let mut text = value
        .as_ref()
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let before = text.clone();
    // A field inside another keeps plain text: the modal answers a top-level one.
    let x_kind = meta
        .schema
        .get("x-kind")
        .and_then(serde_json::Value::as_str);
    if x_kind == Some("output_path") && is_top_level(meta.path) {
        let directory = meta.role_kind == Some("directory");
        let options = crate::destination_picker::operator_options("", directory);
        match crate::destination_picker::field(
            ui,
            field_id(meta.path),
            &mut text,
            directory,
            options,
            rcx.protocol_dir,
        ) {
            crate::destination_picker::FieldEvent::None => {}
            crate::destination_picker::FieldEvent::Changed => {
                rcx.changed = true;
                *value = (!text.is_empty()).then_some(serde_json::Value::String(text));
            }
            crate::destination_picker::FieldEvent::Browse(ask) => {
                *rcx.destination_ask = Some((meta.path.to_string(), ask));
            }
        }
        let written = value.as_ref().and_then(serde_json::Value::as_str);
        let refused = crate::destination_picker::refusal(
            written.unwrap_or_default(),
            options,
            rcx.protocol_dir,
        );
        record_refusal(rcx.parse_errors, meta.path, refused);
        return;
    }
    let is_secret_env = meta
        .schema
        .get("x-kind")
        .and_then(serde_json::Value::as_str)
        == Some("secret_env");
    let hint = if let Some(def) = default_hint(meta.schema) {
        def
    } else if is_secret_env {
        "Environment variable name".to_string()
    } else {
        match meta.role_kind {
            Some("table") => "Table name".to_string(),
            Some("column") => "Column name".to_string(),
            Some("file") => "Relative file path".to_string(),
            Some("directory") => "Relative directory path".to_string(),
            _ => String::new(),
        }
    };
    egui::TextEdit::singleline(&mut text)
        .id(field_id(meta.path))
        .font(rcx.style.code_font.clone())
        .text_color(rcx.style.primary)
        .hint_text(hint)
        .desired_width(f32::INFINITY)
        .show(ui);
    if text != before {
        rcx.changed = true;
        if text.is_empty() {
            *value = None;
        } else {
            *value = Some(serde_json::Value::String(text.clone()));
        }
    }

    // Quick-pick completions for read-table, column, and file/directory roles.
    let suggestions: &[String] = match meta.role_kind {
        Some("table") if meta.section == FieldSection::Reads => rcx.tables,
        Some("column") => rcx.columns,
        Some("file" | "directory") => rcx.assets,
        _ => &[],
    };
    if !suggestions.is_empty() {
        let query = text.trim().to_ascii_lowercase();
        let filtered: Vec<&String> = suggestions
            .iter()
            .filter(|s| {
                query.is_empty()
                    || (s.to_ascii_lowercase().contains(&query) && s.as_str() != text.as_str())
            })
            .take(MAX_SUGGESTION_CHIPS)
            .collect();
        if !filtered.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for candidate in filtered {
                    let active = text == *candidate;
                    let label =
                        egui::RichText::new(candidate.as_str()).font(rcx.style.code_font.clone());
                    if chrome::selectable_row(ui, active, label).clicked() && !active {
                        *value = Some(serde_json::Value::String(candidate.clone()));
                        rcx.changed = true;
                    }
                }
            });
        }
    }
}

fn draw_string_array_widget(
    ui: &mut egui::Ui,
    meta: &PropMeta<'_>,
    value: &mut Option<serde_json::Value>,
    rcx: &mut FieldRenderCx<'_>,
) {
    let mut items: Vec<String> = value
        .as_ref()
        .and_then(serde_json::Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|v| {
                    v.as_str()
                        .map_or_else(|| v.to_string(), std::string::ToString::to_string)
                })
                .collect()
        })
        .unwrap_or_default();
    let keep_empty = meta.required
        || meta
            .schema
            .get("minItems")
            .and_then(serde_json::Value::as_u64)
            .is_some_and(|n| n > 0);
    let mut mutated = false;
    let mut remove_idx = None;

    let draw_rows = |ui: &mut egui::Ui,
                     items: &mut [String],
                     mutated: &mut bool,
                     remove_idx: &mut Option<usize>| {
        for (idx, item) in items.iter_mut().enumerate() {
            let item_path = format!("{}[{idx}]", meta.path);
            ui.horizontal(|ui| {
                let before = item.clone();
                egui::TextEdit::singleline(item)
                    .id(field_id(&item_path))
                    .font(rcx.style.code_font.clone())
                    .text_color(rcx.style.primary)
                    .desired_width(ui.available_width() - spacing::SPACE_6)
                    .show(ui);
                if *item != before {
                    *mutated = true;
                }
                if ui
                    .button(egui::RichText::new("\u{d7}").font(rcx.style.font.clone()))
                    .clicked()
                {
                    *remove_idx = Some(idx);
                }
            });
        }
    };

    if items.len() > 4 {
        egui::ScrollArea::vertical()
            .id_salt(("op-str-array", meta.path))
            .max_height(REPEATABLE_LIST_MAX_HEIGHT)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                draw_rows(ui, &mut items, &mut mutated, &mut remove_idx);
            });
    } else {
        draw_rows(ui, &mut items, &mut mutated, &mut remove_idx);
    }

    if let Some(idx) = remove_idx {
        items.remove(idx);
        mutated = true;
    }
    if ui
        .button(egui::RichText::new("+ Add").font(rcx.style.font.clone()))
        .clicked()
    {
        items.push(String::new());
        mutated = true;
    }
    if mutated {
        rcx.changed = true;
        if items.is_empty() && !keep_empty {
            rcx.parse_errors.remove(&format!("with.{}", meta.path));
            *value = None;
        } else {
            let item_type = meta
                .schema
                .pointer("/items/type")
                .and_then(serde_json::Value::as_str);
            let (rows, fault) = list_rows_value(items, item_type);
            let with_path = format!("with.{}", meta.path);
            match fault {
                Some(why) => {
                    rcx.parse_errors.insert(with_path, why.to_string());
                }
                None => {
                    rcx.parse_errors.remove(&with_path);
                }
            }
            *value = Some(rows);
        }
    }
}

/// A list row that is not a whole number, under a list of integers.
const ROW_NOT_WHOLE: &str = "Expected a whole number in each row.";
/// A list row that is not a number, under a list of numbers.
const ROW_NOT_NUMBER: &str = "Expected a number in each row.";
/// A list row that reads as a number but is not written the way it would be saved.
const ROW_NOT_SHORTEST: &str = "Write each number in its shortest form, such as 1.5.";
/// A list row that reads as a whole number but is not written the way it would be saved.
const ROW_NOT_SHORTEST_WHOLE: &str = "Write each whole number in its shortest form, such as 5.";

/// The value a list's rows are written as, in the type the schema's `items` declares, and the
/// fault to draw under the field when a row does not read as that type.
///
/// A list of integers or numbers is written as JSON numbers, since arc's check refuses `"90"`
/// where it expects `90`. A row that does not read as a number stays in the list as the text
/// typed, so it is still on screen at the next draw, and the fault says what is expected. Any
/// other list is written as strings.
fn list_rows_value(
    items: Vec<String>,
    item_type: Option<&str>,
) -> (serde_json::Value, Option<&'static str>) {
    let integer = match item_type {
        Some("integer") => true,
        Some("number") => false,
        _ => {
            let rows = items.into_iter().map(serde_json::Value::String).collect();
            return (serde_json::Value::Array(rows), None);
        }
    };
    let mut fault = None;
    let rows = items
        .into_iter()
        .map(|item| {
            let trimmed = item.trim();
            // A row is redrawn from the number it was saved as, so one written another way
            // ("-0", "05", "0.", "1.50") would change under the cursor: it stays text until
            // it is not. "-0" is on the way to "-0.5", and saved as 0 it would lose its sign.
            if let Ok(n) = trimmed.parse::<i64>() {
                if n.to_string() == trimmed {
                    return serde_json::json!(n);
                }
                if integer {
                    fault.get_or_insert(ROW_NOT_SHORTEST_WHOLE);
                    return serde_json::Value::String(item);
                }
            }
            if integer {
                fault.get_or_insert(ROW_NOT_WHOLE);
                return serde_json::Value::String(item);
            }
            match trimmed
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
            {
                Some(n) if n.to_string() == trimmed => serde_json::Value::Number(n),
                Some(_) => {
                    fault.get_or_insert(ROW_NOT_SHORTEST);
                    serde_json::Value::String(item)
                }
                None => {
                    fault.get_or_insert(ROW_NOT_NUMBER);
                    serde_json::Value::String(item)
                }
            }
        })
        .collect();
    (serde_json::Value::Array(rows), fault)
}

/// Whether `why` is a fault the shared key and value table raises over its
/// own rows: a value with no key, or a key given twice.
fn is_map_rows_fault(why: &str) -> bool {
    why == MAP_KEY_EMPTY || why.starts_with(MAP_KEY_TWICE)
}

/// What the shared key and value table says of a value with no key.
const MAP_KEY_EMPTY: &str = "Key cannot be empty.";
/// How the table's sentence for a key given twice begins.
const MAP_KEY_TWICE: &str = "Duplicate key '";

fn draw_string_map_widget(
    ui: &mut egui::Ui,
    meta: &PropMeta<'_>,
    value: &mut Option<serde_json::Value>,
    rcx: &mut FieldRenderCx<'_>,
) {
    let rows = rcx
        .map_rows
        .entry(meta.path.to_string())
        .or_insert_with(|| {
            value
                .as_ref()
                .and_then(serde_json::Value::as_object)
                .map(|obj| {
                    obj.iter()
                        .map(|(k, v)| {
                            (
                                k.clone(),
                                v.as_str().map_or_else(
                                    || v.to_string(),
                                    std::string::ToString::to_string,
                                ),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default()
        });
    let mut mutated = false;
    let mut remove_idx = None;

    let draw_entries = |ui: &mut egui::Ui,
                        rows: &mut [(String, String)],
                        mutated: &mut bool,
                        remove_idx: &mut Option<usize>| {
        for (idx, (k, v)) in rows.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let half = ((ui.available_width() - spacing::SPACE_7) * 0.5).max(40.0);
                let kb = k.clone();
                egui::TextEdit::singleline(k)
                    .id(field_id(&format!("{}[{idx}].__key", meta.path)))
                    .font(rcx.style.code_font.clone())
                    .text_color(rcx.style.primary)
                    .hint_text("key")
                    .desired_width(half)
                    .show(ui);
                let vb = v.clone();
                egui::TextEdit::singleline(v)
                    .id(field_id(&format!("{}[{idx}].__val", meta.path)))
                    .font(rcx.style.code_font.clone())
                    .text_color(rcx.style.primary)
                    .hint_text("value")
                    .desired_width(half)
                    .show(ui);
                if *k != kb || *v != vb {
                    *mutated = true;
                }
                if ui
                    .button(egui::RichText::new("\u{d7}").font(rcx.style.font.clone()))
                    .clicked()
                {
                    *remove_idx = Some(idx);
                }
            });
        }
    };

    if rows.len() > 4 {
        egui::ScrollArea::vertical()
            .id_salt(("op-str-map", meta.path))
            .max_height(REPEATABLE_LIST_MAX_HEIGHT)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                draw_entries(ui, rows, &mut mutated, &mut remove_idx);
            });
    } else {
        draw_entries(ui, rows, &mut mutated, &mut remove_idx);
    }

    if let Some(idx) = remove_idx {
        rows.remove(idx);
        mutated = true;
    }
    if ui
        .button(egui::RichText::new("+ Add entry").font(rcx.style.font.clone()))
        .clicked()
    {
        rows.push((String::new(), String::new()));
        mutated = true;
    }
    if mutated {
        rcx.changed = true;
        let with_path = format!("with.{}", meta.path);
        let mut map = serde_json::Map::new();
        let mut err: Option<String> = None;
        for (k, v) in rows.iter() {
            let kt = k.trim();
            if kt.is_empty() {
                if !v.is_empty() {
                    err = Some(MAP_KEY_EMPTY.to_string());
                }
                continue;
            }
            if map.contains_key(kt) {
                err = Some(format!("{MAP_KEY_TWICE}{kt}'."));
            }
            map.insert(kt.to_string(), serde_json::Value::String(v.clone()));
        }
        if let Some(msg) = err {
            rcx.parse_errors.insert(with_path, msg);
        } else {
            rcx.parse_errors.remove(&with_path);
        }
        let min_props = meta
            .schema
            .get("minProperties")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        if map.is_empty() && !meta.required && min_props == 0 {
            *value = None;
        } else {
            *value = Some(serde_json::Value::Object(map));
        }
    }
}

fn draw_fixed_object_widget(
    ui: &mut egui::Ui,
    meta: &PropMeta<'_>,
    value: &mut Option<serde_json::Value>,
    rcx: &mut FieldRenderCx<'_>,
) {
    let expanded = rcx.expanded_groups.contains(meta.path);
    let arrow = if expanded { "\u{25be}" } else { "\u{25b8}" };
    ui.horizontal_wrapped(|ui| {
        if ui
            .add(
                egui::Button::new(
                    egui::RichText::new(format!("{arrow} {}", meta.label))
                        .font(rcx.style.font.clone())
                        .color(rcx.style.primary),
                )
                .frame(false),
            )
            .clicked()
        {
            if expanded {
                rcx.expanded_groups.remove(meta.path);
            } else {
                rcx.expanded_groups.insert(meta.path.to_string());
            }
        }
        if meta.required {
            ui.label(
                egui::RichText::new("required")
                    .font(rcx.style.font.clone())
                    .color(rcx.style.muted),
            );
        }
    });
    let desc = meta
        .schema
        .get("description")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let short = first_sentence(desc);
    if !short.is_empty() {
        ui.label(
            egui::RichText::new(short)
                .font(rcx.style.font.clone())
                .color(rcx.style.muted),
        );
    }
    if !expanded {
        return;
    }
    let Some(props) = meta
        .schema
        .get("properties")
        .and_then(serde_json::Value::as_object)
    else {
        return;
    };
    let reqs = required_keys_in(meta.schema);
    let mut obj = value
        .as_ref()
        .and_then(serde_json::Value::as_object)
        .cloned()
        .unwrap_or_default();
    let changed_before = rcx.changed;
    rcx.changed = false;

    egui::Frame::new()
        .stroke(egui::Stroke::new(1.0, rcx.style.border))
        .inner_margin(spacing::SPACE_2)
        .show(ui, |ui| {
            for (sub_k, sub_schema) in props {
                let sub_path = format!("{}.{sub_k}", meta.path);
                let mut sub_val = obj.get(sub_k).cloned();
                let sub_meta = PropMeta {
                    path: &sub_path,
                    label: sub_k,
                    section: meta.section,
                    schema: sub_schema,
                    required: reqs.contains(sub_k.as_str()),
                    dual_read_write: false,
                    role_kind: None,
                    role_description: None,
                };
                draw_schema_property(ui, &sub_meta, &mut sub_val, rcx);
                match sub_val {
                    Some(v) => {
                        obj.insert(sub_k.clone(), v);
                    }
                    None => {
                        obj.remove(sub_k);
                    }
                }
                ui.add_space(spacing::SPACE_1);
            }
        });

    let sub_changed = rcx.changed;
    rcx.changed = changed_before || sub_changed;
    if sub_changed {
        if obj.is_empty() && !meta.required {
            *value = None;
        } else {
            *value = Some(serde_json::Value::Object(obj));
        }
    }
}

fn draw_object_array_widget(
    ui: &mut egui::Ui,
    meta: &PropMeta<'_>,
    value: &mut Option<serde_json::Value>,
    rcx: &mut FieldRenderCx<'_>,
) {
    let Some(item_schema) = meta.schema.get("items") else {
        return;
    };
    let Some(props) = item_schema
        .get("properties")
        .and_then(serde_json::Value::as_object)
    else {
        return;
    };
    let reqs = required_keys_in(item_schema);
    let keep_empty = meta.required
        || meta
            .schema
            .get("minItems")
            .and_then(serde_json::Value::as_u64)
            .is_some_and(|n| n > 0);

    let mut items: Vec<serde_json::Map<String, serde_json::Value>> = value
        .as_ref()
        .and_then(serde_json::Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|v| v.as_object().cloned().unwrap_or_default())
                .collect()
        })
        .unwrap_or_default();

    let mut mutated = false;
    let mut remove_idx = None;

    let draw_cards = |ui: &mut egui::Ui,
                      items: &mut [serde_json::Map<String, serde_json::Value>],
                      rcx: &mut FieldRenderCx<'_>,
                      mutated: &mut bool,
                      remove_idx: &mut Option<usize>| {
        for (idx, item) in items.iter_mut().enumerate() {
            egui::Frame::new()
                .stroke(egui::Stroke::new(1.0, rcx.style.border))
                .inner_margin(spacing::SPACE_2)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!("#{}", idx + 1))
                                .font(rcx.style.code_font.clone())
                                .color(rcx.style.muted),
                        );
                        if ui
                            .button(egui::RichText::new("Remove").font(rcx.style.font.clone()))
                            .clicked()
                        {
                            *remove_idx = Some(idx);
                        }
                    });
                    for (sub_k, sub_schema) in props {
                        let sub_path = format!("{}[{idx}].{sub_k}", meta.path);
                        let mut sub_val = item.get(sub_k).cloned();
                        let sub_meta = PropMeta {
                            path: &sub_path,
                            label: sub_k,
                            section: meta.section,
                            schema: sub_schema,
                            required: reqs.contains(sub_k.as_str()),
                            dual_read_write: false,
                            role_kind: (sub_k == "path" || sub_k == "from" || sub_k == "parquet")
                                .then_some("file"),
                            role_description: None,
                        };
                        let prev_changed = rcx.changed;
                        rcx.changed = false;
                        draw_schema_property(ui, &sub_meta, &mut sub_val, rcx);
                        if rcx.changed {
                            *mutated = true;
                            match sub_val {
                                Some(v) => {
                                    item.insert(sub_k.clone(), v);
                                }
                                None => {
                                    item.remove(sub_k);
                                }
                            }
                        }
                        rcx.changed = prev_changed || *mutated;
                    }
                });
            ui.add_space(spacing::SPACE_1);
        }
    };

    if items.len() > 2 {
        egui::ScrollArea::vertical()
            .id_salt(("op-obj-array", meta.path))
            .max_height(REPEATABLE_LIST_MAX_HEIGHT)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                draw_cards(ui, &mut items, rcx, &mut mutated, &mut remove_idx);
            });
    } else {
        draw_cards(ui, &mut items, rcx, &mut mutated, &mut remove_idx);
    }

    if let Some(idx) = remove_idx {
        items.remove(idx);
        rcx.prune_children(meta.path);
        mutated = true;
    }
    if ui
        .button(egui::RichText::new("+ Add item").font(rcx.style.font.clone()))
        .clicked()
    {
        items.push(serde_json::Map::new());
        mutated = true;
    }
    if mutated {
        rcx.changed = true;
        if items.is_empty() && !keep_empty {
            *value = None;
        } else {
            *value = Some(serde_json::Value::Array(
                items.into_iter().map(serde_json::Value::Object).collect(),
            ));
        }
    }
}

fn draw_yaml_widget(
    ui: &mut egui::Ui,
    meta: &PropMeta<'_>,
    value: &mut Option<serde_json::Value>,
    rcx: &mut FieldRenderCx<'_>,
) {
    let example_snippet = example_yaml_for_key(rcx.example, meta.path);
    if let Some(snippet) = example_snippet {
        if ui
            .button(egui::RichText::new("Insert example").font(rcx.style.font.clone()))
            .clicked()
        {
            rcx.yaml_buffers
                .insert(meta.path.to_string(), snippet.clone());
            let with_path = format!("with.{}", meta.path);
            match parse_yaml_mapping(&snippet) {
                Ok(parsed) => {
                    rcx.parse_errors.remove(&with_path);
                    *value = Some(parsed);
                }
                Err(err) => {
                    rcx.parse_errors.insert(with_path, err);
                }
            }
            rcx.changed = true;
        }
    }

    let buf = rcx
        .yaml_buffers
        .entry(meta.path.to_string())
        .or_insert_with(|| {
            value
                .as_ref()
                .and_then(|v| serde_yaml::to_string(v).ok())
                .map(|s| s.strip_prefix("---\n").unwrap_or(&s).trim_end().to_string())
                .unwrap_or_default()
        });
    let id = field_id(meta.path);
    rcx.multiline_ids.push(id);
    let before = buf.clone();
    egui::ScrollArea::vertical()
        .id_salt(("op-yaml-scroll", meta.path))
        .max_height(YAML_AREA_MAX_HEIGHT)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            egui::TextEdit::multiline(buf)
                .id(id)
                .font(rcx.style.code_font.clone())
                .text_color(rcx.style.primary)
                .hint_text("YAML mapping (key: value)")
                .desired_width(f32::INFINITY)
                .desired_rows(5)
                .lock_focus(false)
                .show(ui);
        });
    if *buf != before {
        rcx.changed = true;
        let with_path = format!("with.{}", meta.path);
        if buf.trim().is_empty() {
            rcx.parse_errors.remove(&with_path);
            *value = None;
        } else {
            match parse_yaml_mapping(buf) {
                Ok(parsed) => {
                    rcx.parse_errors.remove(&with_path);
                    *value = Some(parsed);
                }
                Err(err) => {
                    rcx.parse_errors.insert(with_path, err);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::Role;

    fn role(name: &str, kind: &str, required: bool) -> Role {
        Role {
            name: name.to_string(),
            kind: kind.to_string(),
            required,
            list: false,
            min_items: 0,
            description: format!("{name} role"),
        }
    }

    fn umap_description() -> OperatorDescription {
        OperatorDescription {
            long_name: "umap_project".to_string(),
            kind: "operator".to_string(),
            stage: "model".to_string(),
            version: "1".to_string(),
            title: "Project with UMAP".to_string(),
            sentence: "Places rows on a 2D map.".to_string(),
            aliases: Vec::new(),
            summary: "UMAP projection.".to_string(),
            reads: vec![
                role("input", "file", true),
                role("columns", "column", true),
                role("fit", "file", false),
            ],
            writes: vec![role("out", "file", true), role("fit", "file", false)],
            with_schema: serde_json::json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "input": { "type": "string" },
                    "columns": { "type": "array", "items": { "type": "string" }, "minItems": 1 },
                    "out": { "type": "string" },
                    "fit": { "type": "string" },
                    "neighbors": { "type": "integer", "minimum": 2, "default": 15, "x-ends": ["local", "global"] },
                    "min_dist": { "type": "number", "minimum": 0, "exclusiveMaximum": 1, "default": 0.1, "x-ends": ["packed", "spread"] },
                    "metric": { "type": "string", "enum": ["euclidean", "cosine", "manhattan"], "default": "euclidean" }
                },
                "required": ["input", "columns", "out"]
            }),
            wraps: Vec::new(),
            example: "- name: project\n  op: umap_project@1\n  with:\n    input: build/in.parquet\n    columns: [x, y]\n    out: build/out.parquet\n".to_string(),
        }
    }

    fn splink_description() -> OperatorDescription {
        OperatorDescription {
            long_name: "splink".to_string(),
            kind: "operator".to_string(),
            stage: "model".to_string(),
            version: "1".to_string(),
            title: "Score record pairs".to_string(),
            sentence: "Scores record pairs with Splink.".to_string(),
            aliases: Vec::new(),
            summary: "Splink scoring.".to_string(),
            reads: vec![
                role("inputs.path", "file", true),
                role("model", "file", true),
            ],
            writes: vec![role("out", "file", true)],
            with_schema: serde_json::json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "inputs": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "role": { "type": "string", "pattern": "^[a-z][a-z0-9_]*$" },
                                "path": { "type": "string" }
                            },
                            "required": ["role", "path"]
                        }
                    },
                    "model": { "type": "string" },
                    "threshold_match_probability": { "type": "number", "minimum": 0, "exclusiveMaximum": 1 },
                    "threshold_match_weight": { "type": "number" },
                    "out": { "type": "string" }
                },
                "required": ["inputs", "model", "out"]
            }),
            wraps: Vec::new(),
            example: "- name: match\n  op: splink@1\n  with:\n    inputs:\n      - role: left\n        path: build/left.parquet\n    model: models/match.json\n    out: build/matches.parquet\n".to_string(),
        }
    }

    fn parquet_export_description() -> OperatorDescription {
        OperatorDescription {
            long_name: "parquet_export".to_string(),
            kind: "operator".to_string(),
            stage: "publish".to_string(),
            version: "1".to_string(),
            title: "Export to Parquet".to_string(),
            sentence: "Writes a table to a Parquet file.".to_string(),
            aliases: Vec::new(),
            summary: "Parquet export.".to_string(),
            reads: vec![
                role("input", "table", true),
                role("descriptor", "file", false),
                role("carry_created_from", "file", false),
            ],
            writes: vec![
                role("dest", "file", true),
                role("descriptor_out", "file", false),
            ],
            with_schema: serde_json::json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "input": { "type": "string" },
                    "dest": { "type": "string" },
                    "compression": { "type": "string", "default": "zstd" },
                    "row_group_size": { "type": "integer", "minimum": 0 },
                    "order_by": { "type": "string" },
                    "metadata": { "type": "object", "additionalProperties": { "type": "string" } },
                    "descriptor": { "type": "string" },
                    "descriptor_out": { "type": "string" },
                    "resource": { "type": "string" },
                    "carry_created_from": { "type": "string" }
                },
                "required": ["input", "dest"]
            }),
            wraps: Vec::new(),
            example: "- name: export\n  op: parquet_export@1\n  with:\n    input: orders\n    dest: build/orders.parquet\n".to_string(),
        }
    }

    fn dlt_description() -> OperatorDescription {
        OperatorDescription {
            long_name: "dlt".to_string(),
            kind: "operator".to_string(),
            stage: "connect".to_string(),
            version: "1".to_string(),
            title: "Fetch from a REST API".to_string(),
            sentence: "Pages one REST API resource with dlt.".to_string(),
            aliases: Vec::new(),
            summary: "REST API fetch.".to_string(),
            reads: Vec::new(),
            writes: vec![role("out", "file", true)],
            with_schema: serde_json::json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "source": { "type": "object", "description": "dlt rest_api source configuration." },
                    "expect_total": {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "path": { "type": "string" },
                            "tolerance": { "type": "integer", "minimum": 0, "default": 0 }
                        },
                        "required": ["path"]
                    },
                    "page_delay_seconds": { "type": "number", "minimum": 0, "default": 0.0 },
                    "out": { "type": "string" }
                },
                "required": ["source", "out"]
            }),
            wraps: Vec::new(),
            example: r#"- name: fetch_api
  op: dlt@1
  with:
    source:
      client:
        base_url: https://api.example.org/v1/
      resources:
        - name: items
          endpoint:
            path: items
    out: build/items.jsonl
"#
            .to_string(),
        }
    }

    #[test]
    fn partition_fields_handles_dual_read_write_dotted_roles_and_optional_folding() {
        // 1. umap_project.fit appears once under Reads with dual_read_write = true,
        //    and never under Writes or Parameters.
        let umap = partition_fields(&umap_description());
        let fit = umap
            .reads
            .iter()
            .find(|f| f.key == "fit")
            .expect("fit placed under Reads");
        assert!(fit.dual_read_write, "fit must be badged dual_read_write");
        assert!(
            !umap.writes.iter().any(|f| f.key == "fit"),
            "fit must not duplicate under Writes"
        );
        let umap_keys: Vec<&str> = umap.all_fields().map(|f| f.key.as_str()).collect();
        let umap_unique: BTreeSet<&str> = umap_keys.iter().copied().collect();
        assert_eq!(umap_keys.len(), umap_unique.len(), "zero duplicate keys");
        assert_eq!(umap_unique.len(), 7);

        // 2. splink.inputs (parent of dotted role inputs.path) appears once
        //    under Reads and is not duplicated in Parameters.
        let splink = partition_fields(&splink_description());
        assert!(
            splink.reads.iter().any(|f| f.key == "inputs"),
            "splink.inputs placed under Reads"
        );
        assert!(
            !splink
                .required_params
                .iter()
                .chain(splink.visible_optional_params.iter())
                .chain(splink.folded_optional_params.iter())
                .any(|f| f.key == "inputs"),
            "splink.inputs must not duplicate in Parameters"
        );
        let splink_keys: Vec<&str> = splink.all_fields().map(|f| f.key.as_str()).collect();
        let splink_unique: BTreeSet<&str> = splink_keys.iter().copied().collect();
        assert_eq!(splink_keys.len(), splink_unique.len());
        assert_eq!(splink_unique.len(), 5);

        // 3. parquet_export splits its 5 optional parameters into first 4 visible
        //    + 1 folded behind "Optional settings (1)".
        let parquet = partition_fields(&parquet_export_description());
        assert_eq!(parquet.reads.len(), 3);
        assert_eq!(parquet.writes.len(), 2);
        assert!(parquet.required_params.is_empty());
        assert_eq!(parquet.visible_optional_params.len(), 4);
        assert_eq!(parquet.folded_optional_params.len(), 1);
        let parquet_keys: Vec<&str> = parquet.all_fields().map(|f| f.key.as_str()).collect();
        let parquet_unique: BTreeSet<&str> = parquet_keys.iter().copied().collect();
        assert_eq!(parquet_keys.len(), parquet_unique.len());
        assert_eq!(parquet_unique.len(), 10);
    }

    #[test]
    fn dlt_malformed_yaml_blocks_keep_preserves_buffer_and_insert_example_recovers() {
        let mut draft = OperatorDraft::empty("dlt", "dlt@1");
        draft.step_name = "fetch_items".to_string();
        draft.with.insert(
            "out".to_string(),
            serde_json::Value::String("build/items.jsonl".to_string()),
        );
        let mut making = MakingOperator::new(OperatorFormInit {
            mode: OperatorFormMode::Create,
            slot: None,
            description: dlt_description(),
            draft,
            corrects: None,
            original_description: None,
            protocol_dir: None,
            tables: Vec::new(),
            columns: Vec::new(),
            assets: Vec::new(),
            existing_step_names: Vec::new(),
        });

        // 1. Unclosed quote syntax error.
        let unclosed = "client:\n  base_url: \"https://api.example.org\n";
        making.set_yaml_field("source", unclosed);
        assert!(!making.can_keep(), "unclosed quote must block Keep");
        assert_eq!(
            making.yaml_buffers.get("source").map(String::as_str),
            Some(unclosed),
            "malformed YAML buffer must be preserved verbatim"
        );
        assert!(
            !making.faults_for_path("source").is_empty(),
            "inline error must attach under with.source"
        );

        // 2. Bad indentation.
        let bad_indent = "client:\n  base_url: https://example.org\n resources:\n  - name: a\n";
        making.set_yaml_field("source", bad_indent);
        assert!(!making.can_keep(), "bad indentation must block Keep");
        assert_eq!(
            making.yaml_buffers.get("source").map(String::as_str),
            Some(bad_indent)
        );
        assert!(!making.faults_for_path("source").is_empty());

        // 3. Non-mapping scalar ("hello").
        making.set_yaml_field("source", "\"hello\"");
        assert!(!making.can_keep(), "scalar YAML must block Keep");
        assert_eq!(
            making.yaml_buffers.get("source").map(String::as_str),
            Some("\"hello\"")
        );
        let faults = making.faults_for_path("source");
        assert!(
            faults.iter().any(|f| f.contains("mapping")),
            "expected mapping refusal, got {faults:?}"
        );

        // 4. Insert example populates valid YAML, clears parse error, and passes check_operator_with.
        assert!(making.insert_example_for_field("source"));
        assert!(
            making.faults_for_path("source").is_empty(),
            "example must clear with.source errors, got {:?}",
            making.faults_for_path("source")
        );
        assert!(
            making.can_keep(),
            "example + out must pass check_operator_with, first_fault: {:?}",
            making.first_fault()
        );
    }

    #[test]
    fn splink_min_items_empty_blocks_keep_and_valid_item_enables_keep() {
        let mut draft = OperatorDraft::empty("splink", "splink@1");
        draft.step_name = "score_pairs".to_string();
        draft.with.insert(
            "inputs".to_string(),
            serde_json::json!([{ "role": "left", "path": "build/left.parquet" }]),
        );
        draft
            .with
            .insert("model".to_string(), serde_json::json!("models/match.json"));
        draft.with.insert(
            "out".to_string(),
            serde_json::json!("build/matches.parquet"),
        );
        let mut making = MakingOperator::new(OperatorFormInit {
            mode: OperatorFormMode::Create,
            slot: None,
            description: splink_description(),
            draft,
            corrects: None,
            original_description: None,
            protocol_dir: None,
            tables: Vec::new(),
            columns: Vec::new(),
            assets: Vec::new(),
            existing_step_names: Vec::new(),
        });
        assert!(
            making.can_keep(),
            "valid splink draft should pass: {:?}",
            making.first_fault()
        );

        // Removing all rows from inputs (minItems: 1) shows with.inputs fault and blocks Keep.
        making.clear_array_field("inputs", true);
        assert!(!making.can_keep(), "empty inputs must block Keep");
        let faults = making.faults_for_path("inputs");
        assert!(
            !faults.is_empty(),
            "expected with.inputs fault when minItems: 1 is violated, check={:?}",
            making.check
        );

        // Re-adding a valid item re-enables Keep.
        making.draft.with.insert(
            "inputs".to_string(),
            serde_json::json!([{ "role": "left", "path": "build/left.parquet" }]),
        );
        making.revalidate();
        assert!(
            making.can_keep(),
            "valid item + model + out must pass: {:?}",
            making.first_fault()
        );
        let step = making.to_operator_step().expect("valid operator step");
        assert_eq!(step.op_ref, "splink@1");
        assert!(step
            .reads
            .iter()
            .any(|a| a.name == "build/left.parquet" && a.kind == "file"));
        assert!(step
            .produces
            .iter()
            .any(|a| a.name == "build/matches.parquet" && a.kind == "file"));
    }

    #[test]
    fn custom_field_widget_hook_overrides_named_key_and_falls_through_others() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static OVERRIDE_CALLS: AtomicUsize = AtomicUsize::new(0);
        static FALLTHROUGH_CALLS: AtomicUsize = AtomicUsize::new(0);

        fn empty_defaults(
            _: &operator_ui::OperatorBegin<'_>,
        ) -> BTreeMap<String, serde_json::Value> {
            BTreeMap::new()
        }
        fn export_name(_: &OperatorDraft) -> String {
            "export_orders".to_string()
        }
        fn custom_dest(key: &str, cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) -> bool {
            if key == "dest" {
                OVERRIDE_CALLS.fetch_add(1, Ordering::SeqCst);
                ui.label("BESPOKE_DEST_WIDGET");
                cx.draft.with.insert(
                    "dest".to_string(),
                    serde_json::Value::String("build/custom.parquet".to_string()),
                );
                cx.changed = true;
                true
            } else {
                FALLTHROUGH_CALLS.fetch_add(1, Ordering::SeqCst);
                false
            }
        }

        static CUSTOM_SLOT: OperatorUi = OperatorUi {
            op_name: "parquet_export",
            op_ref: "parquet_export@1",
            verb: "op-parquet-export-custom",
            stage: operator_ui::Stage::Publish,
            icon: "download",
            start: operator_ui::OperatorStart::Table { role: "input" },
            binding_specs: &[],
            defaults: empty_defaults,
            field_widget: Some(custom_dest),
            check: None,
            full_edition: false,
            name_rule: export_name,
            notes: None,
            follow: None,
        };

        let mut draft = OperatorDraft::empty("parquet_export", "parquet_export@1");
        draft.step_name = "export_orders".to_string();
        draft.with.insert(
            "input".to_string(),
            serde_json::Value::String("orders".to_string()),
        );

        let mut making = MakingOperator::new(OperatorFormInit {
            mode: OperatorFormMode::Create,
            slot: Some(&CUSTOM_SLOT),
            description: parquet_export_description(),
            draft,
            corrects: None,
            original_description: None,
            protocol_dir: None,
            tables: vec!["orders".to_string()],
            columns: Vec::new(),
            assets: Vec::new(),
            existing_step_names: Vec::new(),
        });

        let ctx = egui::Context::default();
        let mut drawn_event = OperatorFormEvent::None;
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            drawn_event = draw_operator_form(&mut making, ui, Mode::Light);
        });

        assert_eq!(OVERRIDE_CALLS.load(Ordering::SeqCst), 1);
        assert!(
            FALLTHROUGH_CALLS.load(Ordering::SeqCst) >= 5,
            "other visible keys must fall through to schema renderer"
        );
        assert_eq!(drawn_event, OperatorFormEvent::Changed);
        assert_eq!(
            making
                .draft
                .with
                .get("dest")
                .and_then(serde_json::Value::as_str),
            Some("build/custom.parquet")
        );
        assert!(
            making.can_keep(),
            "custom widget write must revalidate live"
        );
    }

    #[test]
    fn auto_step_name_stays_unique_when_editing_fields_with_taken_names() {
        fn empty_defaults(
            _: &operator_ui::OperatorBegin<'_>,
        ) -> BTreeMap<String, serde_json::Value> {
            BTreeMap::new()
        }
        fn export_name(_: &OperatorDraft) -> String {
            "Export Orders".to_string()
        }
        fn mutate_dest(key: &str, cx: &mut OperatorFieldCx<'_>, _ui: &mut egui::Ui) -> bool {
            if key == "dest" {
                cx.draft.with.insert(
                    "dest".to_string(),
                    serde_json::Value::String("build/orders_2.parquet".to_string()),
                );
                cx.changed = true;
                true
            } else {
                false
            }
        }
        static SLOT: OperatorUi = OperatorUi {
            op_name: "parquet_export",
            op_ref: "parquet_export@1",
            verb: "op-parquet-export-dedupe-test",
            stage: operator_ui::Stage::Publish,
            icon: "download",
            start: operator_ui::OperatorStart::Table { role: "input" },
            binding_specs: &[],
            defaults: empty_defaults,
            field_widget: Some(mutate_dest),
            check: None,
            full_edition: false,
            name_rule: export_name,
            notes: None,
            follow: None,
        };

        let mut draft = OperatorDraft::empty("parquet_export", "parquet_export@1");
        draft.step_name = "export_orders_2".to_string();
        draft.with.insert(
            "input".to_string(),
            serde_json::Value::String("orders".to_string()),
        );
        let mut making = MakingOperator::new(OperatorFormInit {
            mode: OperatorFormMode::Create,
            slot: Some(&SLOT),
            description: parquet_export_description(),
            draft,
            corrects: None,
            original_description: None,
            protocol_dir: None,
            tables: vec!["orders".to_string()],
            columns: Vec::new(),
            assets: Vec::new(),
            existing_step_names: vec!["export_orders".to_string()],
        });

        let ctx = egui::Context::default();
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = draw_operator_form(&mut making, ui, Mode::Light);
        });
        assert_eq!(
            making.draft.step_name, "export_orders_2",
            "auto-recomputed step name must stay slugged and deduplicated against existing_step_names"
        );
    }

    /// Every text the shapes of one frame hold.
    fn drawn_texts(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => out.push(text.galley.text().to_string()),
            egui::Shape::Vec(shapes) => {
                for inner in shapes {
                    drawn_texts(inner, out);
                }
            }
            _ => {}
        }
    }

    fn form_texts(making: &mut MakingOperator) -> Vec<String> {
        let ctx = egui::Context::default();
        let out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = draw_operator_form(making, ui, Mode::Light);
        });
        let mut texts = Vec::new();
        for clipped in &out.shapes {
            drawn_texts(&clipped.shape, &mut texts);
        }
        texts
    }

    #[test]
    fn a_slots_notes_follow_the_draft_and_no_notes_draw_nothing() {
        fn empty_defaults(
            _: &operator_ui::OperatorBegin<'_>,
        ) -> BTreeMap<String, serde_json::Value> {
            BTreeMap::new()
        }
        fn export_name(_: &OperatorDraft) -> String {
            "export_orders".to_string()
        }
        fn says_where(draft: &OperatorDraft) -> Vec<String> {
            match draft.with.get("dest").and_then(serde_json::Value::as_str) {
                Some(dest) if !dest.is_empty() => vec![format!("NOTE writes {dest}")],
                _ => Vec::new(),
            }
        }
        static NOTED: OperatorUi = OperatorUi {
            op_name: "parquet_export",
            op_ref: "parquet_export@1",
            verb: "op-parquet-export-noted-test",
            stage: operator_ui::Stage::Publish,
            icon: "download",
            start: operator_ui::OperatorStart::Table { role: "input" },
            binding_specs: &[],
            defaults: empty_defaults,
            field_widget: None,
            check: None,
            full_edition: false,
            name_rule: export_name,
            follow: None,
            notes: Some(says_where),
        };
        static PLAIN: OperatorUi = OperatorUi {
            op_name: "parquet_export",
            op_ref: "parquet_export@1",
            verb: "op-parquet-export-plain-test",
            stage: operator_ui::Stage::Publish,
            icon: "download",
            start: operator_ui::OperatorStart::Table { role: "input" },
            binding_specs: &[],
            defaults: empty_defaults,
            field_widget: None,
            check: None,
            full_edition: false,
            name_rule: export_name,
            follow: None,
            notes: None,
        };
        let making_over = |slot: &'static OperatorUi, dest: &str| {
            let mut draft = OperatorDraft::empty("parquet_export", "parquet_export@1");
            draft.step_name = "export_orders".to_string();
            draft.with.insert(
                "input".to_string(),
                serde_json::Value::String("orders".to_string()),
            );
            draft.with.insert(
                "dest".to_string(),
                serde_json::Value::String(dest.to_string()),
            );
            MakingOperator::new(OperatorFormInit {
                mode: OperatorFormMode::Create,
                slot: Some(slot),
                description: parquet_export_description(),
                draft,
                corrects: None,
                original_description: None,
                protocol_dir: None,
                tables: vec!["orders".to_string()],
                columns: Vec::new(),
                assets: Vec::new(),
                existing_step_names: Vec::new(),
            })
        };
        let noted = |texts: &[String]| -> Vec<String> {
            texts
                .iter()
                .filter(|text| text.starts_with("NOTE "))
                .cloned()
                .collect()
        };

        let mut making = making_over(&NOTED, "build/a.parquet");
        assert_eq!(making.notes(), ["NOTE writes build/a.parquet"]);
        assert_eq!(
            noted(&form_texts(&mut making)),
            ["NOTE writes build/a.parquet"],
            "the note is drawn once, with the draft's value"
        );

        making.draft.with.insert(
            "dest".to_string(),
            serde_json::Value::String("build/b.parquet".to_string()),
        );
        assert_eq!(
            noted(&form_texts(&mut making)),
            ["NOTE writes build/b.parquet"],
            "the note is read from the draft at each draw"
        );

        making
            .draft
            .with
            .insert("dest".to_string(), serde_json::Value::String(String::new()));
        assert!(
            noted(&form_texts(&mut making)).is_empty(),
            "a slot that says nothing for this draft draws no line"
        );

        let mut plain = making_over(&PLAIN, "build/a.parquet");
        assert!(plain.notes().is_empty());
        assert!(noted(&form_texts(&mut plain)).is_empty());
    }

    #[test]
    fn correcting_kept_step_locks_step_name_read_only() {
        let mut draft = OperatorDraft::empty("parquet_export", "parquet_export@1");
        draft.step_name = "export_orders".to_string();
        draft.with.insert(
            "input".to_string(),
            serde_json::Value::String("orders".to_string()),
        );
        draft.with.insert(
            "dest".to_string(),
            serde_json::Value::String("build/orders.parquet".to_string()),
        );
        let mut making = MakingOperator::new(OperatorFormInit {
            mode: OperatorFormMode::Create,
            slot: None,
            description: parquet_export_description(),
            draft,
            corrects: Some("export_orders".to_string()),
            original_description: None,
            protocol_dir: None,
            tables: vec!["orders".to_string()],
            columns: Vec::new(),
            assets: Vec::new(),
            existing_step_names: vec!["export_orders".to_string()],
        });

        assert!(making.step_name_locked());
        assert!(making.step_name_fault().is_none());

        // Attempting to focus step_name_id() and type text cannot mutate a locked step name.
        let ctx = egui::Context::default();
        ctx.memory_mut(|m| m.request_focus(step_name_id()));
        let _ = ctx.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Text("_renamed".to_string())],
                ..Default::default()
            },
            |ui| {
                let _ = draw_operator_form(&mut making, ui, Mode::Light);
            },
        );
        assert_eq!(making.draft.step_name, "export_orders");
    }

    #[test]
    fn a_list_of_numbers_is_written_as_numbers_and_a_list_of_strings_as_strings() {
        let rows = |items: &[&str]| items.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();

        // arc's check refuses `"90"` where the schema's items are integers.
        assert_eq!(
            list_rows_value(rows(&["90", " 95 "]), Some("integer")),
            (serde_json::json!([90, 95]), None)
        );
        // A row that is not a whole number stays as typed and is a fault; so is a blank one.
        assert_eq!(
            list_rows_value(rows(&["90", "abc"]), Some("integer")),
            (serde_json::json!([90, "abc"]), Some(ROW_NOT_WHOLE))
        );
        assert_eq!(
            list_rows_value(rows(&["1.5"]), Some("integer")),
            (serde_json::json!(["1.5"]), Some(ROW_NOT_WHOLE))
        );
        assert_eq!(
            list_rows_value(rows(&[""]), Some("integer")),
            (serde_json::json!([""]), Some(ROW_NOT_WHOLE))
        );

        assert_eq!(
            list_rows_value(rows(&["0.5", "2"]), Some("number")),
            (serde_json::json!([0.5, 2]), None)
        );
        // "0." is on the way to "0.5": written as 0.0 it would change under the cursor.
        assert_eq!(
            list_rows_value(rows(&["0."]), Some("number")),
            (serde_json::json!(["0."]), Some(ROW_NOT_SHORTEST))
        );
        // "-0" is on the way to "-0.5": written as 0 it would lose its sign under the cursor.
        assert_eq!(
            list_rows_value(rows(&["-0"]), Some("number")),
            (serde_json::json!(["-0"]), Some(ROW_NOT_SHORTEST))
        );
        assert_eq!(
            list_rows_value(rows(&["-0.5", "-3"]), Some("number")),
            (serde_json::json!([-0.5, -3]), None)
        );
        assert_eq!(
            list_rows_value(rows(&["05"]), Some("number")),
            (serde_json::json!(["05"]), Some(ROW_NOT_SHORTEST))
        );
        assert_eq!(
            list_rows_value(rows(&["-0", "+1"]), Some("integer")),
            (
                serde_json::json!(["-0", "+1"]),
                Some(ROW_NOT_SHORTEST_WHOLE)
            )
        );
        assert_eq!(
            list_rows_value(rows(&["x"]), Some("number")),
            (serde_json::json!(["x"]), Some(ROW_NOT_NUMBER))
        );

        // A list of strings, and one whose items name no type, keep every row as text.
        for item_type in [Some("string"), None] {
            assert_eq!(
                list_rows_value(rows(&["90", "id"]), item_type),
                (serde_json::json!(["90", "id"]), None)
            );
        }
    }

    fn pdf_read_description() -> OperatorDescription {
        OperatorDescription {
            long_name: "pdf_read".to_string(),
            kind: "operator".to_string(),
            stage: "connect".to_string(),
            version: "1".to_string(),
            title: "Read the text of a PDF".to_string(),
            sentence: "Reads the text of a PDF into a table.".to_string(),
            aliases: Vec::new(),
            summary: "PDF read.".to_string(),
            reads: vec![role("path", "file", true)],
            writes: vec![role("output", "table", true)],
            with_schema: serde_json::json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "path": { "type": "string" },
                    "output": { "type": "string" },
                    "on_error": { "type": "string", "enum": ["fail", "skip"], "default": "fail" }
                },
                "required": ["path", "output"]
            }),
            wraps: Vec::new(),
            example: "- name: report_pages\n  op: pdf_read@1\n  with:\n    path: raw/annual-report.pdf\n    output: report_pages\n".to_string(),
        }
    }

    fn making_pdf_read(mode: OperatorFormMode, output: &str) -> MakingOperator {
        making_pdf_read_beside(mode, output, &[])
    }

    /// A `pdf_read` form over a Protocol that has `tables`.
    fn making_pdf_read_beside(
        mode: OperatorFormMode,
        output: &str,
        tables: &[&str],
    ) -> MakingOperator {
        let mut draft = OperatorDraft::empty("pdf_read", "pdf_read@1");
        draft.step_name = "read_pdf".to_string();
        draft.with.insert(
            "output".to_string(),
            serde_json::Value::String(output.to_string()),
        );
        MakingOperator::new(OperatorFormInit {
            mode,
            slot: Some(&operator_ui::pdf_read::UI),
            description: pdf_read_description(),
            draft,
            corrects: None,
            original_description: None,
            protocol_dir: None,
            tables: tables.iter().map(|table| (*table).to_string()).collect(),
            columns: Vec::new(),
            assets: Vec::new(),
            existing_step_names: Vec::new(),
        })
    }

    fn set_with(making: &mut MakingOperator, key: &str, value: &str) {
        making.draft.with.insert(
            key.to_string(),
            serde_json::Value::String(value.to_string()),
        );
        making.apply_follow();
    }

    fn with_str<'a>(making: &'a MakingOperator, key: &str) -> Option<&'a str> {
        making
            .draft
            .with
            .get(key)
            .and_then(serde_json::Value::as_str)
    }

    #[test]
    fn a_followed_output_takes_the_files_stem_until_the_reader_types_a_name() {
        let mut making = making_pdf_read(OperatorFormMode::Create, "pdf_pages");
        assert_eq!(making.followed.as_deref(), Some("pdf_pages"));

        set_with(&mut making, "path", "raw/report.pdf");
        assert_eq!(with_str(&making, "output"), Some("report"));
        set_with(&mut making, "path", "raw/Annual Report.pdf");
        assert_eq!(with_str(&making, "output"), Some("annual_report"));
        making.draft.with.remove("path");
        making.apply_follow();
        assert_eq!(with_str(&making, "output"), Some("pdf_pages"));

        set_with(&mut making, "output", "pages");
        assert_eq!(making.followed, None);
        set_with(&mut making, "path", "raw/other.pdf");
        assert_eq!(with_str(&making, "output"), Some("pages"));
        // Typing the derived name back does not start the following again.
        set_with(&mut making, "output", "other");
        set_with(&mut making, "path", "raw/third.pdf");
        assert_eq!(with_str(&making, "output"), Some("other"));
    }

    #[test]
    fn an_output_that_is_not_the_derived_name_is_never_followed() {
        let mut making = making_pdf_read(OperatorFormMode::Create, "my_pages");
        assert_eq!(making.followed, None);
        set_with(&mut making, "path", "raw/report.pdf");
        assert_eq!(with_str(&making, "output"), Some("my_pages"));
    }

    #[test]
    fn a_saved_steps_output_does_not_follow_its_path() {
        let mut making = making_pdf_read(OperatorFormMode::Edit, "pdf_pages");
        assert_eq!(making.followed, None);
        set_with(&mut making, "path", "raw/report.pdf");
        assert_eq!(with_str(&making, "output"), Some("pdf_pages"));
    }

    #[test]
    fn a_kept_step_being_corrected_keeps_its_output_when_its_path_changes() {
        // The kept step's output is the name its path derives, as it is when
        // the reader never typed one, and it stays put all the same.
        let mut draft = OperatorDraft::empty("pdf_read", "pdf_read@1");
        draft.step_name = "read_report".to_string();
        for (key, value) in [("path", "raw/report.pdf"), ("output", "report")] {
            draft.with.insert(
                key.to_string(),
                serde_json::Value::String(value.to_string()),
            );
        }
        let mut making = MakingOperator::new(OperatorFormInit {
            mode: OperatorFormMode::Create,
            slot: Some(&operator_ui::pdf_read::UI),
            description: pdf_read_description(),
            draft,
            corrects: Some("read_report".to_string()),
            original_description: None,
            protocol_dir: None,
            tables: vec!["report".to_string()],
            columns: Vec::new(),
            assets: Vec::new(),
            existing_step_names: vec!["read_report".to_string()],
        });
        assert_eq!(making.followed, None);
        assert_eq!(with_str(&making, "output"), Some("report"));

        set_with(&mut making, "path", "raw/other.pdf");
        assert_eq!(with_str(&making, "output"), Some("report"));
    }

    #[test]
    fn a_second_step_over_one_table_writes_a_table_of_its_own() {
        // The description is another operator's: a table's name is chosen without it.
        let making = |tables: &[&str]| {
            let mut draft = OperatorDraft::empty("reconcile", "reconcile@1");
            draft.step_name = "banks_matched_city".to_string();
            for (key, value) in [("input", "banks"), ("output", "banks_matched")] {
                draft.with.insert(key.to_string(), value.into());
            }
            MakingOperator::new(OperatorFormInit {
                mode: OperatorFormMode::Create,
                slot: Some(&operator_ui::reconcile::UI),
                description: pdf_read_description(),
                draft,
                corrects: None,
                original_description: None,
                protocol_dir: None,
                tables: tables.iter().map(|table| (*table).to_string()).collect(),
                columns: Vec::new(),
                assets: Vec::new(),
                existing_step_names: Vec::new(),
            })
        };
        assert_eq!(
            with_str(&making(&["banks"]), "output"),
            Some("banks_matched")
        );
        let second = making(&["banks", "banks_matched"]);
        assert_eq!(with_str(&second, "output"), Some("banks_matched_2"));
        for (slot, suffix) in [
            (&operator_ui::standardise_contact::UI, "_contacts"),
            (&operator_ui::parse_international_address::UI, "_addressed"),
        ] {
            let derived = slot.follow.and_then(|hook| hook(&second.draft));
            assert_eq!(derived, Some(("output", format!("banks{suffix}"))));
        }
    }

    #[test]
    fn a_followed_output_steps_past_a_table_the_protocol_has() {
        let mut making = making_pdf_read_beside(OperatorFormMode::Create, "pdf_pages", &["survey"]);
        assert_eq!(making.followed.as_deref(), Some("pdf_pages"));

        set_with(&mut making, "path", "raw/survey.pdf");
        assert_eq!(with_str(&making, "output"), Some("survey_2"));
        // A file whose name is free takes it, and the taken one is stepped
        // past again when the path comes back to it.
        set_with(&mut making, "path", "raw/report.pdf");
        assert_eq!(with_str(&making, "output"), Some("report"));
        set_with(&mut making, "path", "raw/survey.pdf");
        assert_eq!(with_str(&making, "output"), Some("survey_2"));

        // A typed name is the reader's own, taken or not.
        set_with(&mut making, "output", "survey");
        assert_eq!(making.followed, None);
        set_with(&mut making, "path", "raw/third.pdf");
        assert_eq!(with_str(&making, "output"), Some("survey"));
    }

    #[test]
    fn a_followed_output_steps_past_a_table_named_in_another_case() {
        let mut making = making_pdf_read_beside(
            OperatorFormMode::Create,
            "pdf_pages",
            &["Survey", "SURVEY_2"],
        );
        set_with(&mut making, "path", "raw/survey.pdf");
        assert_eq!(with_str(&making, "output"), Some("survey_3"));
    }

    #[test]
    fn a_new_draft_opens_past_a_taken_default_table() {
        // A second PDF step in a Protocol whose first still writes the
        // default table opens on the next free name and follows from there.
        let mut making =
            making_pdf_read_beside(OperatorFormMode::Create, "pdf_pages", &["pdf_pages"]);
        assert_eq!(with_str(&making, "output"), Some("pdf_pages_2"));
        assert_eq!(making.followed.as_deref(), Some("pdf_pages_2"));

        set_with(&mut making, "path", "raw/report.pdf");
        assert_eq!(with_str(&making, "output"), Some("report"));
    }

    #[test]
    fn typing_a_path_in_the_drawn_form_moves_the_output_and_the_step_name() {
        let mut making = making_pdf_read(OperatorFormMode::Create, "pdf_pages");
        let ctx = egui::Context::default();
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = draw_operator_form(&mut making, ui, Mode::Light);
        });
        ctx.memory_mut(|m| m.request_focus(field_id("path")));
        let mut event = OperatorFormEvent::None;
        let _ = ctx.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Text("raw/report.pdf".to_string())],
                ..Default::default()
            },
            |ui| {
                event = draw_operator_form(&mut making, ui, Mode::Light);
            },
        );
        assert_eq!(event, OperatorFormEvent::Changed);
        assert_eq!(with_str(&making, "path"), Some("raw/report.pdf"));
        assert_eq!(with_str(&making, "output"), Some("report"));
        assert_eq!(making.draft.step_name, "read_report");
        assert!(making.can_keep(), "{:?}", making.first_fault());
    }

    fn run_protocol_description() -> OperatorDescription {
        let names = serde_json::json!({
            "type": "object",
            "additionalProperties": { "type": "string" }
        });
        OperatorDescription {
            long_name: "run_protocol".to_string(),
            kind: "operator".to_string(),
            stage: "shape".to_string(),
            version: "1".to_string(),
            title: "Run a reusable Protocol".to_string(),
            sentence: "Runs another Protocol.".to_string(),
            aliases: Vec::new(),
            summary: "Run a Protocol.".to_string(),
            reads: Vec::new(),
            writes: Vec::new(),
            with_schema: serde_json::json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "protocol": { "type": "string" },
                    "params": names.clone(),
                    "inputs": names.clone(),
                    "outputs": names
                },
                "required": ["protocol"]
            }),
            wraps: Vec::new(),
            example: String::new(),
        }
    }

    /// A parent Protocol's folder with a Protocol beside it at `../child`
    /// that takes a parameter and hands back one file.
    fn parent_beside_a_child(tmp: &std::path::Path) -> std::path::PathBuf {
        let parent = tmp.join("parent");
        let child = tmp.join("child");
        for dir in [&parent, &child] {
            std::fs::create_dir_all(dir).expect("the folder");
        }
        std::fs::write(parent.join("arcform.yaml"), "name: parent\nsteps: []\n")
            .expect("the parent's file");
        std::fs::write(
            child.join("arcform.yaml"),
            "name: child\nparams:\n  year: {}\noutputs:\n  - build/out.csv\n\
             steps:\n  - name: load\n    sql: models/load.sql\n",
        )
        .expect("the child's file");
        parent
    }

    fn making_run_protocol(dir: &std::path::Path, draft: OperatorDraft) -> MakingOperator {
        MakingOperator::new(OperatorFormInit {
            mode: OperatorFormMode::Create,
            slot: Some(&operator_ui::run_protocol::UI),
            description: run_protocol_description(),
            draft,
            corrects: None,
            original_description: None,
            protocol_dir: Some(dir.to_path_buf()),
            tables: Vec::new(),
            columns: Vec::new(),
            assets: Vec::new(),
            existing_step_names: Vec::new(),
        })
    }

    fn draw_once(making: &mut MakingOperator, ctx: &egui::Context, events: Vec<egui::Event>) {
        let _ = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                let _ = draw_operator_form(making, ui, Mode::Light);
            },
        );
    }

    #[test]
    fn a_mapping_taken_out_of_the_draft_leaves_no_rows() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = parent_beside_a_child(tmp.path());
        let mut draft = OperatorDraft::empty("run_protocol", "run_protocol@1");
        operator_ui::run_protocol::choose_protocol(&mut draft, &dir, "../child");
        let mut making = making_run_protocol(&dir, draft);
        assert_eq!(
            making.map_rows.get("outputs"),
            Some(&vec![(
                "build/out.csv".to_string(),
                "build/out.csv".to_string()
            )])
        );

        // The last row is cleared in the rows the slot draws, which takes the
        // mapping out of the draft.
        operator_ui::run_protocol::set_entry(&mut making.draft, "outputs", "build/out.csv", "");
        assert!(!making.draft.with.contains_key("outputs"));
        let ctx = egui::Context::default();
        draw_once(&mut making, &ctx, Vec::new());
        assert_eq!(making.map_rows.get("outputs"), None);

        // The same when the mapping's own seeding is asked with nothing held.
        making.map_rows.insert(
            "outputs".to_string(),
            vec![("build/out.csv".to_string(), "build/out.csv".to_string())],
        );
        let names = serde_json::json!({
            "type": "object",
            "additionalProperties": { "type": "string" }
        });
        making.seed_buffers_for_value("outputs", &names, None, false);
        assert_eq!(making.map_rows.get("outputs"), None);
    }

    #[test]
    fn choosing_a_protocol_moves_the_outputs_tables_rows() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = parent_beside_a_child(tmp.path());
        let draft = OperatorDraft::empty("run_protocol", "run_protocol@1");
        let mut making = making_run_protocol(&dir, draft);
        let ctx = egui::Context::default();
        // With no Protocol chosen the shared table draws each mapping, and
        // holds rows for it: none for the outputs, and a parameter whose name
        // is still to be typed.
        draw_once(&mut making, &ctx, Vec::new());
        making.map_rows.insert("outputs".to_string(), Vec::new());
        let unnamed = vec![(String::new(), "2026".to_string())];
        making
            .map_rows
            .insert("params".to_string(), unnamed.clone());
        making
            .parse_errors
            .insert("with.params".to_string(), MAP_KEY_EMPTY.to_string());

        // A reference the form cannot read leaves the tables as they are.
        ctx.memory_mut(|m| m.request_focus(field_id("protocol")));
        draw_once(
            &mut making,
            &ctx,
            vec![egui::Event::Text("../chil".to_string())],
        );
        assert_eq!(with_str(&making, "protocol"), Some("../chil"));
        assert_eq!(making.map_rows.get("params"), Some(&unnamed));
        assert!(making.parse_errors.contains_key("with.params"));

        // One more letter names the Protocol, whose output the draft takes
        // and the outputs' rows with it.
        draw_once(&mut making, &ctx, vec![egui::Event::Text("d".to_string())]);
        assert_eq!(with_str(&making, "protocol"), Some("../child"));
        let declared = vec![("build/out.csv".to_string(), "build/out.csv".to_string())];
        assert_eq!(
            making
                .draft
                .with
                .get("outputs")
                .and_then(serde_json::Value::as_object)
                .map(|held| held.len()),
            Some(1)
        );
        assert_eq!(making.map_rows.get("outputs"), Some(&declared));
    }

    #[test]
    fn a_fault_over_a_row_nobody_can_see_does_not_stop_keep() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = parent_beside_a_child(tmp.path());
        let mut draft = OperatorDraft::empty("run_protocol", "run_protocol@1");
        operator_ui::run_protocol::choose_protocol(&mut draft, &dir, "../child");
        draft.step_name = "run_child".to_string();
        let mut making = making_run_protocol(&dir, draft);
        // What the shared table left behind from before the Protocol was
        // chosen: a value with no name, and the fault over it.
        making.map_rows.insert(
            "params".to_string(),
            vec![(String::new(), "2026".to_string())],
        );
        making
            .parse_errors
            .insert("with.params".to_string(), MAP_KEY_EMPTY.to_string());
        assert!(!making.can_keep());

        // The slot draws the parameters as the rows the Protocol declares.
        let ctx = egui::Context::default();
        draw_once(&mut making, &ctx, Vec::new());
        assert_eq!(making.map_rows.get("params"), None);
        assert!(!making.parse_errors.contains_key("with.params"));
        assert_eq!(
            making.faults_for_path("params"),
            vec!["The Protocol child needs a value for year, which has no default.".to_string()]
        );

        operator_ui::run_protocol::set_entry(&mut making.draft, "params", "year", "2026");
        making.revalidate();
        assert!(making.can_keep(), "{:?}", making.first_fault());
    }

    #[test]
    fn a_slots_own_fault_is_drawn_under_its_key_stops_keep_and_follows_what_it_reads() {
        use std::sync::atomic::{AtomicBool, Ordering};

        fn empty_defaults(
            _: &operator_ui::OperatorBegin<'_>,
        ) -> BTreeMap<String, serde_json::Value> {
            BTreeMap::new()
        }
        fn export_name(_: &OperatorDraft) -> String {
            "export_orders".to_string()
        }
        // Stands for something outside the draft that the check reads.
        static DEST_IS_TAKEN: AtomicBool = AtomicBool::new(true);
        fn dest_is_free(
            draft: &OperatorDraft,
            _: Option<&std::path::Path>,
        ) -> Vec<(String, String)> {
            if DEST_IS_TAKEN.load(Ordering::SeqCst) && draft.with.contains_key("dest") {
                vec![("dest".to_string(), "That file is taken.".to_string())]
            } else {
                Vec::new()
            }
        }
        static SLOT: OperatorUi = OperatorUi {
            op_name: "parquet_export",
            op_ref: "parquet_export@1",
            verb: "op-parquet-export-slot-check-test",
            stage: operator_ui::Stage::Publish,
            icon: "download",
            start: operator_ui::OperatorStart::Table { role: "input" },
            binding_specs: &[],
            defaults: empty_defaults,
            field_widget: None,
            check: Some(dest_is_free),
            full_edition: false,
            name_rule: export_name,
            follow: None,
            notes: None,
        };

        let mut draft = OperatorDraft::empty("parquet_export", "parquet_export@1");
        draft.step_name = "export_orders".to_string();
        draft
            .with
            .insert("input".to_string(), serde_json::json!("orders"));
        draft.with.insert(
            "dest".to_string(),
            serde_json::json!("build/orders.parquet"),
        );
        let init = |slot: Option<&'static OperatorUi>, draft: OperatorDraft| OperatorFormInit {
            mode: OperatorFormMode::Create,
            slot,
            description: parquet_export_description(),
            draft,
            corrects: None,
            original_description: None,
            protocol_dir: None,
            tables: Vec::new(),
            columns: Vec::new(),
            assets: Vec::new(),
            existing_step_names: Vec::new(),
        };

        // arc alone passes this draft, so every fault below is the slot's.
        assert!(MakingOperator::new(init(None, draft.clone())).can_keep());

        let mut making = MakingOperator::new(init(Some(&SLOT), draft));
        assert_eq!(
            making.faults_for_path("dest"),
            vec!["That file is taken.".to_string()]
        );
        assert!(!making.can_keep());
        assert_eq!(making.fault_count(), 1);
        assert_eq!(
            making.first_fault().as_deref(),
            Some("with.dest: That file is taken.")
        );
        assert!(making.to_operator_step().is_err());

        // Nothing moved: no second validation.
        assert!(!making.revalidate_if_slot_check_moved());

        // What the check reads changes with no edit to the draft.
        DEST_IS_TAKEN.store(false, Ordering::SeqCst);
        assert!(making.revalidate_if_slot_check_moved());
        assert!(making.faults_for_path("dest").is_empty());
        assert!(making.can_keep(), "{:?}", making.first_fault());
        assert!(making.to_operator_step().is_ok());
    }
}
