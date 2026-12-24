//! Which step of a Protocol, if any, this edition of Brightfield cannot run.
//!
//! The managed edition runs arc's own operators and the DuckDB extensions built into the app
//! ([`crate::edition`]). A Protocol with a step outside that opens restricted, as an untrusted one
//! does, and its band names the first such step, the reason, and Brightfield Studio in plain text.
//! Trust does not lift this restriction, so [`crate::trust::refuses_run`] refuses a run of such a
//! Protocol however it is trusted (`trust_does_not_lift_the_edition_restriction`).
//!
//! A step is beyond the managed edition when it is:
//!
//! - a `command:` step, which is a line of shell;
//! - a step with a shell precondition, which is shell too, and so is a tool precondition that
//!   reports its tool's version with a shell command;
//! - an operator that starts a program from outside the app, such as `uv` for the operators that
//!   run a pinned Python script, `bun` for a JavaScript or TypeScript one and `uvr` for an R one,
//!   with one exception: FineType's CLI, which the managed edition ships as a helper of its own,
//!   so arc's FineType operators run;
//! - a step that installs a DuckDB extension other than a standalone `INSTALL [AND LOAD] <name>` or
//!   `INSTALL [AND LOAD] <name> FROM core` of an extension built into the app (which arc skips before
//!   running the step against the managed DuckDB, leaving the Protocol file unchanged;
//!   `docs/managed-duckdb.md`), or that runs `FORCE INSTALL`, `FORCE INSTALL AND LOAD`, or
//!   `UPDATE EXTENSIONS`, which would download code;
//! - a step that loads a DuckDB extension the app does not have built in, or loads one from a file,
//!   or declares one in `extensions:`;
//! - a step whose SQL copies rows out to an Azure address ([`AZURE_SCHEMES`]), which DuckDB writes
//!   through its `azure` extension. A copy to a local path, or to S3, R2 or Google Cloud Storage
//!   through the built-in `httpfs`, runs;
//! - a step or top-level `connections:` entry (or a non-DuckDB `engine:`) whose database type
//!   requires a DuckDB extension the app does not have built in (such as `postgres`, `mysql`,
//!   `motherduck`, `bigquery`, `snowflake`, `athena`, or `redshift`; `duckdb`, `sqlite`, and
//!   `ducklake` run because their extensions are built in);
//! - a top-level `secrets:` entry (or a step referencing one) whose service type requires a DuckDB
//!   extension the app does not have built in (such as `ai` or `azure`; `httpfs`-backed secrets
//!   like `s3`, `r2`, `gcs`, `http`, `huggingface`, and `bearer` run because `httpfs` is built in).
//!
//! The lifecycle hooks are steps too, and are asked about the same way, after the steps.
//!
//! In the full and managed editions alike, a step whose operator this Brightfield's arc does not
//! know, which a Protocol written for a newer arc may hold, is beyond it too
//! ([`Reason::UnknownOperator`], `a_step_whose_operator_arc_does_not_know_is_beyond_every_edition`):
//! the Protocol opens restricted, read past that step ([`crate::unknown_operator`]), and the band
//! says a newer Brightfield may run it rather than naming Brightfield Studio.
//!
//! Which operators start which program is read from arc's operator code at the revision this
//! workspace pins, and kept in [`OPERATORS`], which a test holds to arc's catalogue name for name
//! (`the_operators_listed_are_the_ones_in_arcs_catalogue`), so a move of the pin that adds an
//! operator fails until somebody has read what it starts. An operator not listed there is taken
//! to start a program of its own: the managed edition opens the Protocol restricted rather than
//! run a step nobody has looked at.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use arc::spec::{
    build_secret_prelude, connection_prelude, ConnectionType, Manifest, Precondition, PreludeMode,
    PreludeOptions, SecretPreludeOptions, Step,
};

use crate::edition::{Capability, Edition};

/// The first step of a Protocol this edition cannot run, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BeyondEdition {
    /// The step's name, as its manifest gives it.
    pub step: String,
    /// Why this edition cannot run it.
    pub reason: Reason,
}

/// Why an edition cannot run a step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// A `command:` step, with the program its command starts.
    CommandStep(String),
    /// A precondition that runs a shell command.
    Precondition,
    /// An operator that starts a program from outside the app, named here.
    OutsideProgram(String),
    /// A DuckDB extension the app does not have built in, as the step names it: a name, or the
    /// path of a file the step loads one from.
    Extension(String),
    /// A top-level `connections:` declaration requiring a DuckDB extension the app does not have
    /// built in, even when no step references it yet.
    ConnectionExtension { name: String, extension: String },
    /// A top-level `secrets:` declaration requiring a DuckDB extension the app does not have
    /// built in, even when no step references it yet.
    SecretExtension { name: String, extension: String },
    /// A DuckDB extension install that arc does not skip and the app's DuckDB refuses (an
    /// extension that is not built in, a repository other than `core`, `FORCE INSTALL`, a
    /// `VERSION` clause, or a file path).
    Install(String),
    /// An `UPDATE EXTENSIONS`, which would download every installed extension again.
    UpdateExtensions,
    /// An operator this Brightfield's arc does not know, as the step names it (`name` or
    /// `name@<version>`): one a newer arc may have. Beyond every edition.
    UnknownOperator(String),
}

impl BeyondEdition {
    /// Whether a newer Brightfield, rather than the full edition, is what may run the step.
    #[must_use]
    pub fn wants_newer(&self) -> bool {
        matches!(self.reason, Reason::UnknownOperator(_))
    }

    /// The headline of a banner that says the step was not run.
    #[must_use]
    pub fn title(&self) -> &'static str {
        if self.wants_newer() {
            NEWER_TITLE
        } else {
            EDITION_TITLE
        }
    }

    /// Where the step runs, said after [`sentence`]: Brightfield Studio, or a newer Brightfield.
    ///
    /// The managed edition returns plain text with no external URL. The full edition keeps the
    /// download URL when a newer Brightfield is needed.
    #[must_use]
    pub fn runs_it(&self) -> String {
        self.runs_it_for(crate::edition::current())
    }

    /// Edition-parameterised form of [`Self::runs_it`] so tests can verify both editions in any
    /// build.
    #[must_use]
    pub fn runs_it_for(&self, edition: Edition) -> String {
        if self.wants_newer() {
            match edition {
                Edition::Managed => "A newer Brightfield may run it.".to_string(),
                Edition::Full => format!(
                    "A newer Brightfield may run it: {}",
                    crate::edition::full_edition_url()
                ),
            }
        } else {
            "Brightfield Studio runs it.".to_string()
        }
    }
}

/// The headline of a banner that says a step this edition cannot run was not run, or was added.
pub const EDITION_TITLE: &str = "This Protocol needs Brightfield Studio";

/// The headline of a banner that says a step whose operator this Brightfield does not know was not
/// run.
pub const NEWER_TITLE: &str = "A newer version of Brightfield is needed";

/// The DuckDB extensions built into the managed edition, which a step may load (and whose
/// standalone `INSTALL [AND LOAD] <name>` / `INSTALL [AND LOAD] <name> FROM core` arc skips): the
/// engine's list, since the engine reads with the same library.
pub use brightfield_engine::extensions::BUILT_IN as BUILT_IN_EXTENSIONS;

/// The program FineType's operators start, which the managed edition ships as a helper.
pub const FINETYPE: &str = "finetype";

/// Each operator in arc's catalog, by name, and the program it starts from outside the app, if
/// any. `None` is an operator arc runs itself, or through the DuckDB the app carries.
/// `run_protocol` is one of those: the program it starts is the app's own arc, which runs the
/// other Protocol.
///
/// A downloaded asset pack an operator reads (weights, tokenisers, reference tables) is data in
/// the app's own container rather than a program, so an operator that needs a pack and no
/// outside program is listed with `None`: the managed edition downloads its pack and runs it, as
/// the full edition does ([`crate::asset_confirm`]).
pub const OPERATORS: &[(&str, Option<&str>)] = &[
    ("parquet_export", None),
    ("archive_extract", None),
    ("datapackage_describe", Some(FINETYPE)),
    ("finetype_validate", Some(FINETYPE)),
    ("frictionless_validate", Some("uv")),
    ("splink", Some("uv")),
    ("ydf", Some("uv")),
    ("dlt", Some("uv")),
    ("umap_project", Some("uv")),
    ("text_embed", Some("uv")),
    ("uv", Some("uv")),
    ("bun", Some("bun")),
    ("uvr", Some("uvr")),
    ("ducklake_publish", None),
    ("http_fetch", None),
    ("html_link_discover", None),
    ("ducklake_write", None),
    ("lake_descriptor", None),
    ("opendal_fetch", None),
    ("opendal_list", None),
    ("opendal_put", None),
    ("run_protocol", None),
    ("convert_charset", None),
    ("encrypt_column", None),
    ("standardise_contact", None),
    ("parse_international_address", None),
    ("reconcile", None),
    ("archive_create", None),
    ("stata_write", None),
    ("google_sheets_write", None),
];

/// The schemes of an address DuckDB reaches through its `azure` extension, which the app does not
/// have built in, and those arc reads as the same store.
pub const AZURE_SCHEMES: &[&str] = &["az", "azure", "azblob", "abfss"];

/// The operator keys that name a DuckDB extension file the step loads.
const EXTENSION_KEYS: &[&str] = &["extension"];

/// The first step of the Protocol in `dir` that `edition` cannot run, reading its manifest from
/// there, past a step whose operator arc does not know. A folder whose manifest does not load
/// otherwise answers `None`: what is wrong with it is said by
/// whatever tries to open or run it.
#[must_use]
pub fn of_folder(dir: &Path, edition: Edition) -> Option<BeyondEdition> {
    let manifest = crate::unknown_operator::load_manifest(dir).ok()?;
    beyond_edition(dir, &manifest, edition)
}

/// The first step of `manifest`, a Protocol in `dir`, that `edition` cannot run: its steps in
/// order, then its hooks. A step whose operator this Brightfield does not know is named ahead of
/// any other, since no edition of this Brightfield runs it, and the band then sends the analyst to
/// a newer one rather than to the full edition
/// (`an_unknown_operator_is_named_ahead_of_an_earlier_step_beyond_the_edition`). `dir` is where
/// its steps' SQL files are read from.
#[must_use]
pub fn beyond_edition(dir: &Path, manifest: &Manifest, edition: Edition) -> Option<BeyondEdition> {
    let every = every_step_beyond(dir, manifest, edition);
    match every.iter().position(BeyondEdition::wants_newer) {
        Some(at) => every.into_iter().nth(at),
        None => every.into_iter().next(),
    }
}

/// The steps of `manifest`, a Protocol in `dir`, that `edition` cannot run, in the order
/// [`beyond_edition`] asks about them, each with the first reason found for it.
#[must_use]
pub fn every_step_beyond(dir: &Path, manifest: &Manifest, edition: Edition) -> Vec<BeyondEdition> {
    let hooks = &manifest.hooks;
    let mut referenced_secrets: BTreeSet<&str> = BTreeSet::new();
    let mut referenced_connections: BTreeSet<&str> = BTreeSet::new();
    let mut beyond: Vec<BeyondEdition> = manifest
        .steps
        .iter()
        .chain(hooks.on_init.iter())
        .chain(hooks.on_success.iter())
        .chain(hooks.on_failure.iter())
        .chain(hooks.on_exit.iter())
        .filter_map(|step| {
            for name in &step.secrets {
                if manifest.secrets.contains_key(name.as_str()) {
                    referenced_secrets.insert(name.as_str());
                }
            }
            if let Some(conn) = step.connection.as_deref() {
                if manifest.connections.contains_key(conn) {
                    referenced_connections.insert(conn);
                }
            } else if step.sql.is_some() {
                if let Some(kind) = non_duckdb_engine_connection(&manifest.engine) {
                    if manifest.connections.contains_key(kind.canonical_name()) {
                        referenced_connections.insert(kind.canonical_name());
                    }
                }
            }
            step_beyond(dir, manifest, step, edition).map(|reason| BeyondEdition {
                step: step.name.clone(),
                reason,
            })
        })
        .collect();
    if !edition.allows(Capability::ExtensionInstall) {
        // Catch top-level `connections:` entries whose required DuckDB extension is not built into
        // this edition even when no step references them yet.
        if !manifest.connections.is_empty() {
            for (conn_name, conn) in &manifest.connections {
                if referenced_connections.contains(conn_name.as_str()) {
                    continue;
                }
                if let Some(ext) = connection_type_extension_beyond(conn.r#type) {
                    beyond.push(BeyondEdition {
                        step: format!("connections.{conn_name}"),
                        reason: Reason::ConnectionExtension {
                            name: conn_name.clone(),
                            extension: ext.to_string(),
                        },
                    });
                }
            }
            // Backstop against `connection_prelude` for additional extensions attached by a
            // connection.
            let opts = PreludeOptions {
                mode: PreludeMode::BestEffort,
                force_read_only: true,
                include_install: false,
                statically_linked: BUILT_IN_EXTENSIONS
                    .iter()
                    .map(|ext| (*ext).to_string())
                    .collect(),
                installed_extensions: None,
            };
            if let Ok(prelude) = connection_prelude(manifest, dir, &HashMap::new(), &opts) {
                for req in prelude.required_extensions {
                    if !is_built_in_extension(&req.name)
                        && !referenced_connections.contains(req.connection.as_str())
                        && !beyond
                            .iter()
                            .any(|b| b.step == format!("connections.{}", req.connection))
                    {
                        beyond.push(BeyondEdition {
                            step: format!("connections.{}", req.connection),
                            reason: Reason::ConnectionExtension {
                                name: req.connection,
                                extension: req.name,
                            },
                        });
                    }
                }
            }
        }
        // Catch top-level `secrets:` declarations whose required DuckDB extension is not built into
        // this edition even when no step references them yet.
        if !manifest.secrets.is_empty() {
            for secret_name in manifest.secrets.keys() {
                if referenced_secrets.contains(secret_name.as_str()) {
                    continue;
                }
                if let Some(ext) =
                    secret_extension_beyond(manifest, std::slice::from_ref(secret_name))
                {
                    beyond.push(BeyondEdition {
                        step: format!("secrets.{secret_name}"),
                        reason: Reason::SecretExtension {
                            name: secret_name.clone(),
                            extension: ext,
                        },
                    });
                }
            }
        }
    }
    beyond
}

/// Whether a SQL statement recorded as the step `name` is beyond `edition`: whether it installs an
/// extension, updates extensions, or loads an extension the app does not have built in. What the
/// window asks as a statement is added.
#[must_use]
pub fn statement(name: &str, sql: &str, edition: Edition) -> Option<BeyondEdition> {
    if edition.allows(Capability::ExtensionInstall) {
        return None;
    }
    sql_extension_beyond(sql).map(|reason| BeyondEdition {
        step: name.to_string(),
        reason,
    })
}

/// Whether an `op:` operator step recorded as `name` with `op_ref` and `with`
/// is beyond `edition`: an operator this Brightfield does not know, one that
/// starts an outside program the managed edition cannot run, or one whose
/// `with:` loads an extension file.
#[must_use]
pub fn operator_step(
    name: &str,
    op_ref: &str,
    with: &serde_json::Value,
    edition: Edition,
) -> Option<BeyondEdition> {
    operator_beyond(
        op_ref,
        |key| {
            with.as_object()
                .and_then(|obj| obj.get(key))
                .and_then(serde_json::Value::as_str)
        },
        edition,
    )
    .map(|reason| BeyondEdition {
        step: name.to_string(),
        reason,
    })
}

/// Why `edition` cannot run an `op:` operator step with `op_ref` and string
/// lookup `with_str` over its `with:` mapping, if it cannot.
fn operator_beyond<'a>(
    op_ref: &str,
    with_str: impl Fn(&str) -> Option<&'a str>,
    edition: Edition,
) -> Option<Reason> {
    if !crate::unknown_operator::is_known(op_ref) {
        return Some(Reason::UnknownOperator(op_ref.trim().to_string()));
    }
    if !edition.allows(Capability::OutsidePrograms) {
        let name = op_ref.split_once('@').map_or(op_ref, |(n, _)| n).trim();
        match OPERATORS.iter().find(|(n, _)| *n == name) {
            Some((_, Some(program))) if *program != FINETYPE => {
                return Some(Reason::OutsideProgram((*program).to_string()));
            }
            Some(_) => {}
            None => return Some(Reason::OutsideProgram(name.to_string())),
        }
    }
    if !edition.allows(Capability::ExtensionInstall) {
        for key in EXTENSION_KEYS {
            if let Some(file) = with_str(key) {
                return Some(Reason::Extension(file.to_string()));
            }
        }
    }
    None
}

/// The sentence that says why `b`'s step does not run, for the band and the banners.
#[must_use]
pub fn sentence(b: &BeyondEdition) -> String {
    let step = &b.step;
    match &b.reason {
        Reason::CommandStep(program) | Reason::OutsideProgram(program) => {
            format!("Step {step} runs {program}, which this edition cannot run.")
        }
        Reason::Precondition => format!(
            "Step {step} checks whether it is up to date with a shell command, which this edition \
             cannot run."
        ),
        Reason::Extension(ext) => {
            format!("Step {step} loads the DuckDB extension {ext}, which this edition cannot load.")
        }
        Reason::ConnectionExtension { name, extension } => format!(
            "The connection {name} needs the DuckDB extension {extension}, which this edition \
             cannot load."
        ),
        Reason::SecretExtension { name, extension } => format!(
            "The secret {name} needs the DuckDB extension {extension}, which this edition cannot \
             load."
        ),
        Reason::Install(ext) => format!(
            "Step {step} installs the DuckDB extension {ext}. This edition runs only the \
             extensions built into it."
        ),
        Reason::UpdateExtensions => format!(
            "Step {step} updates DuckDB extensions. This edition runs only the extensions built \
             into it."
        ),
        Reason::UnknownOperator(op) => format!(
            "Step {step} uses the operator {op}, which this version of Brightfield does not know."
        ),
    }
}

/// Why `edition` cannot run `step`, if it cannot.
fn step_beyond(dir: &Path, manifest: &Manifest, step: &Step, edition: Edition) -> Option<Reason> {
    if let Some(op) = &step.op {
        let with = step.with.as_ref().and_then(serde_yaml::Value::as_mapping);
        if let Some(reason) = operator_beyond(
            op,
            |key| {
                with.and_then(|m| m.get(key))
                    .and_then(serde_yaml::Value::as_str)
            },
            edition,
        ) {
            return Some(reason);
        }
    }
    if !edition.allows(Capability::CommandSteps) {
        if let Some(command) = &step.command {
            return Some(Reason::CommandStep(program_of(command)));
        }
        if step.preconditions.iter().any(runs_shell) {
            return Some(Reason::Precondition);
        }
    }
    if !edition.allows(Capability::ExtensionInstall) {
        if let Some(sql) = &step.sql {
            if let Ok(text) = std::fs::read_to_string(dir.join(sql)) {
                if let Some(reason) = sql_extension_beyond(&text) {
                    return Some(reason);
                }
            }
        }
        for ext in &step.extensions {
            if !is_built_in_extension(ext) {
                return Some(Reason::Extension(ext.clone()));
            }
        }
        if let Some(conn_name) = step.connection.as_deref() {
            if let Some(conn) = manifest.connections.get(conn_name) {
                if let Some(ext) = connection_type_extension_beyond(conn.r#type) {
                    return Some(Reason::Extension(ext.to_string()));
                }
            }
        } else if step.sql.is_some() {
            if let Some(kind) = non_duckdb_engine_connection(&manifest.engine) {
                if let Some(ext) = connection_type_extension_beyond(kind) {
                    return Some(Reason::Extension(ext.to_string()));
                }
            }
        }
        let secret_names: Vec<String> = step
            .secrets
            .iter()
            .filter(|name| manifest.secrets.contains_key(name.as_str()))
            .cloned()
            .collect();
        if let Some(ext) = secret_extension_beyond(manifest, &secret_names) {
            return Some(Reason::Extension(ext));
        }
    }
    None
}

/// Whether `name` names a DuckDB extension built into the managed edition.
fn is_built_in_extension(name: &str) -> bool {
    BUILT_IN_EXTENSIONS
        .iter()
        .any(|built_in| built_in.eq_ignore_ascii_case(name))
}

/// Connection type implied by a non-DuckDB top-level `engine:`, if runnable by `arc`.
fn non_duckdb_engine_connection(engine: &str) -> Option<ConnectionType> {
    let trimmed = engine.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("duckdb") {
        return None;
    }
    ConnectionType::from_engine_name(trimmed)
}

/// First DuckDB extension required by `kind` that is not present in [`BUILT_IN_EXTENSIONS`], if
/// any.
fn connection_type_extension_beyond(kind: ConnectionType) -> Option<&'static str> {
    let ext = match kind {
        ConnectionType::Duckdb => return None,
        ConnectionType::Sqlite => "sqlite",
        ConnectionType::Ducklake => "ducklake",
        ConnectionType::Postgres => "postgres",
        ConnectionType::Mysql => "mysql",
        ConnectionType::Motherduck => "motherduck",
        ConnectionType::Bigquery => "bigquery",
        ConnectionType::Snowflake => "snowflake",
        ConnectionType::Athena => "athena",
        ConnectionType::Redshift => "redshift",
    };
    (!is_built_in_extension(ext)).then_some(ext)
}

/// First DuckDB extension required by `secret_names` in `manifest.secrets` that is not present in
/// [`BUILT_IN_EXTENSIONS`], if any.
fn secret_extension_beyond(manifest: &Manifest, secret_names: &[String]) -> Option<String> {
    if secret_names.is_empty() {
        return None;
    }
    let prelude = build_secret_prelude(
        manifest,
        secret_names,
        &SecretPreludeOptions::default(),
        &|_| None,
    )
    .ok()?;
    prelude
        .required_extensions
        .into_iter()
        .find(|ext| !is_built_in_extension(&ext.name))
        .map(|ext| ext.name)
}

/// Whether a precondition runs a shell command.
fn runs_shell(p: &Precondition) -> bool {
    match p {
        Precondition::Command { .. } => true,
        Precondition::Tool { tool } => tool.version.is_some(),
        _ => false,
    }
}

/// The program a shell command line starts: its first word that is not a variable assignment,
/// without its folder. A line with no such word is named `sh`, which is what runs it.
fn program_of(command: &str) -> String {
    command
        .split_whitespace()
        .find(|word| !is_assignment(word))
        .map(|word| word.rsplit('/').next().unwrap_or(word).to_string())
        .filter(|word| !word.is_empty())
        .unwrap_or_else(|| "sh".to_string())
}

/// Whether a shell word is a `NAME=value` assignment, which sets a variable for the program after
/// it rather than naming one.
fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !name.starts_with(|c: char| c.is_ascii_digit())
    })
}

/// Why the managed edition cannot run `sql`, from its first statement the engine's rule for a
/// source's SQL refuses: any `INSTALL` that arc does not skip for a built-in extension (an
/// unbundled extension, `FORCE INSTALL`, another repository, a `VERSION` clause, or a file path);
/// an `UPDATE EXTENSIONS`, which would download code; and a `LOAD` of a bare name not in
/// [`BUILT_IN_EXTENSIONS`] or of any file path, since that DuckDB loads no extension from a file.
/// Then the extension a `COPY ... TO` an Azure address needs, which DuckDB would load by itself.
/// Comments are not read.
fn sql_extension_beyond(sql: &str) -> Option<Reason> {
    use brightfield_engine::extensions::{
        refused_when_built_in, statement_kinds, StatementKind, Verb,
    };
    refused_when_built_in(sql)
        .map(|s| match s.verb {
            Verb::Install => Reason::Install(s.target),
            Verb::Update => Reason::UpdateExtensions,
            Verb::Load => Reason::Extension(s.target),
        })
        .or_else(|| {
            statement_kinds(sql)
                .iter()
                .any(|kind| matches!(kind, StatementKind::CopyTo(Some(to)) if is_azure(to)))
                .then(|| Reason::Extension("azure".to_string()))
        })
}

/// Whether `address` is in one of [`AZURE_SCHEMES`].
fn is_azure(address: &str) -> bool {
    address.split_once("://").is_some_and(|(scheme, _)| {
        AZURE_SCHEMES
            .iter()
            .any(|azure| azure.eq_ignore_ascii_case(scheme))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The operator arc adds to a debug build's catalogue when a test asks for it, by an
    /// environment variable. Only a test's Protocol names it, so it is not one of [`OPERATORS`].
    const ARCS_TEST_OPERATOR: &str = "pack_probe";

    /// Every operator in arc's catalogue is listed once, and nothing else is, so an operator arc
    /// adds, renames or drops fails here until its row says what it starts.
    #[test]
    fn the_operators_listed_are_the_ones_in_arcs_catalogue() {
        let listed: BTreeSet<&str> = OPERATORS.iter().map(|(name, _)| *name).collect();
        assert_eq!(listed.len(), OPERATORS.len(), "an operator is listed twice");
        let arcs: BTreeSet<&str> = arc::spec::operator_catalog_names()
            .into_iter()
            .filter(|name| *name != ARCS_TEST_OPERATOR)
            .collect();
        assert!(arcs.len() > 1, "arc's catalogue reads");
        assert_eq!(listed, arcs);
    }

    /// Neither headline, and no reason, calls the app "this Brightfield" or shortens "cannot".
    #[test]
    fn beyond_edition_copy_drops_this_brightfield_jargon() {
        let reasons = [
            Reason::CommandStep("uv".into()),
            Reason::Precondition,
            Reason::OutsideProgram("dlt".into()),
            Reason::Extension("h3".into()),
            Reason::ConnectionExtension {
                name: "app_db".into(),
                extension: "postgres".into(),
            },
            Reason::SecretExtension {
                name: "blob".into(),
                extension: "azure".into(),
            },
            Reason::Install("h3".into()),
            Reason::UpdateExtensions,
            Reason::UnknownOperator("geocode@1".into()),
        ];
        let mut said: Vec<String> = reasons
            .into_iter()
            .map(|reason| {
                sentence(&BeyondEdition {
                    step: "clean".into(),
                    reason,
                })
            })
            .collect();
        said.push(NEWER_TITLE.to_string());
        said.push(EDITION_TITLE.to_string());
        assert_eq!(said.len(), 11);
        for line in &said {
            assert!(!line.to_lowercase().contains("this brightfield"), "{line}");
            assert!(!line.contains("can't"), "{line}");
            assert!(line.matches("this edition").count() <= 1, "{line}");
        }
        for title in [NEWER_TITLE, EDITION_TITLE] {
            assert!(title.chars().count() <= 52, "{title}");
        }
    }

    #[test]
    fn a_leading_assignment_is_not_the_program() {
        assert_eq!(program_of("FOO=1 /usr/local/bin/uv run x.py"), "uv");
        assert_eq!(program_of("  "), "sh");
    }

    #[test]
    fn a_commented_load_is_not_read_and_a_quoted_file_is() {
        assert_eq!(sql_extension_beyond("-- LOAD h3\nSELECT 1"), None);
        assert_eq!(sql_extension_beyond("/* INSTALL h3; */ SELECT 1"), None);
        assert_eq!(
            sql_extension_beyond("LOAD '/x/finetype.duckdb_extension';"),
            Some(Reason::Extension(
                "/x/finetype.duckdb_extension".to_string()
            ))
        );
        assert_eq!(
            sql_extension_beyond("FORCE INSTALL h3 FROM community;"),
            Some(Reason::Install("h3".to_string()))
        );
        assert_eq!(sql_extension_beyond("LOAD Spatial; LOAD excel;"), None);
    }

    #[test]
    fn core_install_of_a_built_in_is_allowed_while_force_other_repos_and_updates_are_beyond_it() {
        assert_eq!(sql_extension_beyond("INSTALL Spatial; LOAD spatial;"), None);
        assert_eq!(
            sql_extension_beyond("LOAD excel; INSTALL json FROM core;"),
            None
        );
        assert_eq!(
            sql_extension_beyond("FORCE INSTALL spatial; LOAD spatial;"),
            Some(Reason::Install("spatial".to_string()))
        );
        assert_eq!(
            sql_extension_beyond("INSTALL spatial FROM community;"),
            Some(Reason::Install("spatial".to_string()))
        );
        assert_eq!(
            sql_extension_beyond("INSTALL spatial VERSION 'v1.0.0';"),
            Some(Reason::Install("spatial".to_string()))
        );
        assert_eq!(
            sql_extension_beyond("update extensions;"),
            Some(Reason::UpdateExtensions)
        );
        assert_eq!(sql_extension_beyond("INSTALL AND LOAD spatial;"), None);
        assert_eq!(
            sql_extension_beyond("INSTALL AND LOAD spatial FROM core;"),
            None
        );
        assert_eq!(
            sql_extension_beyond("INSTALL AND LOAD h3 FROM community;"),
            Some(Reason::Install("h3".to_string()))
        );
        assert_eq!(
            sql_extension_beyond("FORCE INSTALL AND LOAD spatial;"),
            Some(Reason::Install("spatial".to_string()))
        );
    }

    #[test]
    fn a_copy_out_runs_in_the_managed_edition_unless_it_writes_to_azure() {
        let dir = tempfile::tempdir().expect("tempdir");
        let manifest = Manifest::from_yaml_str(
            "name: export\nengine: duckdb\nsteps:\n  - name: out\n    sql: out.sql\n",
        )
        .expect("manifest parses");
        let of = |to: &str, edition| {
            let sql = format!("COPY (SELECT 'az://no/k' AS x) TO '{to}' (HEADER);\n");
            std::fs::write(dir.path().join("out.sql"), sql).expect("the model writes");
            beyond_edition(dir.path(), &manifest, edition)
        };
        for to in [
            "exports/az.csv",
            "/tmp/out.csv",
            "s3://b/k.csv",
            "r2://b/k.csv",
            "gcs://b/k.csv",
            "gs://b/k.csv",
        ] {
            assert_eq!(of(to, Edition::Managed), None, "{to}");
        }
        for to in ["az://c/k.csv", "AZURE://c/k.csv", "azblob://c/k.csv"] {
            let beyond = of(to, Edition::Managed).expect("Azure is beyond the edition");
            assert_eq!(
                beyond.reason,
                Reason::Extension("azure".to_string()),
                "{to}"
            );
            assert_eq!(of(to, Edition::Full), None, "{to}");
        }
        // A query's parameter does not hide where its rows go.
        std::fs::write(
            dir.path().join("out.sql"),
            "COPY (SELECT * FROM t WHERE region = $region) TO 'az://c/k.csv';\n",
        )
        .expect("the model writes");
        let beyond = beyond_edition(dir.path(), &manifest, Edition::Managed)
            .expect("Azure is beyond the edition");
        assert_eq!(beyond.reason, Reason::Extension("azure".to_string()));
    }

    #[test]
    fn step_and_hook_extensions_are_checked_in_managed_edition() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("models")).expect("models dir");
        std::fs::write(
            dir.path().join("models/step.sql"),
            "CREATE TABLE out AS SELECT 1 AS x;\n",
        )
        .expect("step sql");

        // Step declaring an unbundled extension (with no INSTALL/LOAD in SQL) is beyond Managed
        // and allowed in Full.
        let webbed_manifest = Manifest::from_yaml_str(
            "name: ext_webbed\nengine: duckdb\nsteps:\n  - name: parse_xml\n    sql: models/step.sql\n    extensions: [webbed]\n",
        )
        .expect("webbed manifest parses");
        assert_eq!(
            beyond_edition(dir.path(), &webbed_manifest, Edition::Managed),
            Some(BeyondEdition {
                step: "parse_xml".to_string(),
                reason: Reason::Extension("webbed".to_string()),
            })
        );
        assert_eq!(
            beyond_edition(dir.path(), &webbed_manifest, Edition::Full),
            None
        );

        // Steps declaring built-in extensions (including spatial and finetype) are allowed in
        // Managed.
        for ext in ["spatial", "finetype"] {
            let yaml = format!(
                "name: ext_builtin\nengine: duckdb\nsteps:\n  - name: work\n    sql: models/step.sql\n    extensions: [{ext}]\n"
            );
            let manifest = Manifest::from_yaml_str(&yaml).expect("builtin manifest parses");
            assert_eq!(
                beyond_edition(dir.path(), &manifest, Edition::Managed),
                None,
                "built-in extension {ext} should be allowed in Managed"
            );
        }

        // Case-insensitive match still holds for in-memory manifests.
        let mut upper_manifest = Manifest::from_yaml_str(
            "name: ext_upper\nengine: duckdb\nsteps:\n  - name: work\n    sql: models/step.sql\n    extensions: [spatial]\n",
        )
        .expect("upper manifest base parses");
        upper_manifest.steps[0].extensions = vec!["SPATIAL".to_string()];
        assert_eq!(
            beyond_edition(dir.path(), &upper_manifest, Edition::Managed),
            None
        );

        // Lifecycle hooks declaring an unbundled extension (fts) are also beyond Managed and
        // allowed in Full.
        for hook in ["on_init", "on_success", "on_failure", "on_exit"] {
            let yaml = format!(
                "name: ext_hook\nengine: duckdb\nsteps:\n  - name: plain\n    sql: models/step.sql\nhooks:\n  {hook}:\n    name: index_{hook}\n    sql: models/step.sql\n    extensions: [fts]\n"
            );
            let manifest = Manifest::from_yaml_str(&yaml).expect("hook manifest parses");
            assert_eq!(
                beyond_edition(dir.path(), &manifest, Edition::Managed),
                Some(BeyondEdition {
                    step: format!("index_{hook}"),
                    reason: Reason::Extension("fts".to_string()),
                }),
                "hook {hook} with extensions: [fts] should be beyond Managed"
            );
            assert_eq!(
                beyond_edition(dir.path(), &manifest, Edition::Full),
                None,
                "hook {hook} with extensions: [fts] should be allowed in Full"
            );
        }
    }

    #[test]
    fn runs_it_omits_urls_in_managed_edition_and_names_brightfield_studio() {
        let command = BeyondEdition {
            step: "clean".to_string(),
            reason: Reason::CommandStep("uv".to_string()),
        };
        let unknown = BeyondEdition {
            step: "geocode_places".to_string(),
            reason: Reason::UnknownOperator("geocode@1".to_string()),
        };

        assert_eq!(
            command.runs_it_for(Edition::Managed),
            "Brightfield Studio runs it."
        );
        assert_eq!(
            unknown.runs_it_for(Edition::Managed),
            "A newer Brightfield may run it."
        );
        assert_eq!(
            unknown.runs_it_for(Edition::Full),
            format!(
                "A newer Brightfield may run it: {}",
                crate::edition::full_edition_url()
            )
        );
    }

    #[test]
    fn operator_step_checks_edition_and_unknown_operators() {
        let empty = serde_json::json!({});
        assert_eq!(
            operator_step("export", "parquet_export@1", &empty, Edition::Managed),
            None
        );
        assert_eq!(
            operator_step("charset", "convert_charset@1", &empty, Edition::Managed),
            None
        );
        assert_eq!(
            operator_step("encrypt", "encrypt_column@1", &empty, Edition::Managed),
            None
        );
        assert_eq!(
            operator_step("ingest", "dlt@1", &empty, Edition::Managed),
            Some(BeyondEdition {
                step: "ingest".to_string(),
                reason: Reason::OutsideProgram("uv".to_string()),
            })
        );
        assert_eq!(
            operator_step("ingest", "dlt@1", &empty, Edition::Full),
            None
        );
        assert_eq!(
            operator_step("future", "future_op@1", &empty, Edition::Full),
            Some(BeyondEdition {
                step: "future".to_string(),
                reason: Reason::UnknownOperator("future_op@1".to_string()),
            })
        );
        for edition in [Edition::Full, Edition::Managed] {
            assert_eq!(
                operator_step("fetch", "opendal_fetch@1", &empty, edition),
                None,
                "{edition:?} runs opendal_fetch, which starts no outside program"
            );
        }
        let with_ext = serde_json::json!({ "extension": "vendor/custom.duckdb_extension" });
        assert_eq!(
            operator_step(
                "validate",
                "finetype_validate@1",
                &with_ext,
                Edition::Managed
            ),
            Some(BeyondEdition {
                step: "validate".to_string(),
                reason: Reason::Extension("vendor/custom.duckdb_extension".to_string()),
            })
        );
    }
}
