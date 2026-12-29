//! Which step of a Protocol, if any, this edition of Brightfield cannot run.
//!
//! The managed edition runs arc's own operators and the DuckDB extensions built into the app
//! ([`crate::edition`]). A Protocol with a step outside that opens restricted, as an untrusted one
//! does, and its band names the first such step and the reason. Where the full edition runs the
//! step, the band names Brightfield Studio in plain text; a step that runs a Protocol from the
//! registry, or one in a folder Brightfield could not read, carries a headline and a remedy of its
//! own ([`BeyondEdition::title`], [`BeyondEdition::runs_it_for`]).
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
//! - a step that runs another Protocol, where that Protocol is a folder holding a step this list
//!   names ([`Reason::ChildStep`]), is a folder whose Protocol file cannot be read before the run,
//!   which an earlier step of the run could write ([`Reason::UnreadProtocol`]), is a folder the
//!   system would not let Brightfield read ([`Reason::RefusedProtocol`]), or is named in
//!   the registry, where there are no steps to read ([`Reason::RegistryProtocol`]). The other
//!   Protocol's own steps that run a Protocol are followed in turn, as deep as arc runs them
//!   ([`MAX_CHILD_DEPTH`]);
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
//! - a step or top-level `connections:` entry (or a non-DuckDB `engine:`, or a `database_write`
//!   operator step's `with.connection`) whose database type requires a DuckDB extension the app
//!   does not have built in (such as `motherduck`, `bigquery`, `snowflake`, `athena`, or
//!   `redshift`; `duckdb`, `sqlite`, `ducklake`, `postgres`, and `mysql` run because their
//!   extensions are built in);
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
use std::path::{Path, PathBuf};

use arc::spec::{
    build_secret_prelude, connection_prelude, Connection, ConnectionType, Manifest, Precondition,
    PreludeMode, PreludeOptions, SecretPreludeOptions, Step,
};
use indexmap::IndexMap;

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
    /// A step that runs the Protocol in another folder, which holds a step this edition cannot
    /// run: the other Protocol's name as its file gives it, and that step with its own reason.
    ChildStep {
        child: String,
        inner: Box<BeyondEdition>,
    },
    /// A step that runs a Protocol named in the registry, whose steps cannot be read before the
    /// run. arc at the revision this workspace pins runs no Protocol from the registry, in either
    /// edition, so the words that follow the sentence send nobody to the full edition.
    RegistryProtocol,
    /// A step that runs the Protocol in a folder, named here as the step writes it, where no
    /// Protocol file could be read before the run: the folder is not there, or its file does not
    /// load. arc reads that folder when the step runs, after the steps ahead of it, so one of
    /// those could have written a Protocol there.
    UnreadProtocol(String),
    /// A step that runs the Protocol in a folder the system would not let Brightfield read: the
    /// folder as the step writes it, and the folder itself, which the remedy names. Told apart
    /// from [`Reason::UnreadProtocol`] so that a Protocol that is there is not said to be missing
    /// (`a_folder_the_system_refuses_is_told_apart_from_one_with_no_protocol`).
    RefusedProtocol { reference: String, folder: PathBuf },
}

impl BeyondEdition {
    /// Whether a newer Brightfield, rather than the full edition, is what may run the step.
    #[must_use]
    pub fn wants_newer(&self) -> bool {
        match &self.reason {
            Reason::UnknownOperator(_) => true,
            Reason::CommandStep(_)
            | Reason::Precondition
            | Reason::OutsideProgram(_)
            | Reason::Extension(_)
            | Reason::ConnectionExtension { .. }
            | Reason::SecretExtension { .. }
            | Reason::Install(_)
            | Reason::UpdateExtensions
            // What is named inside another Protocol is what this edition cannot run there
            // (`an_operator_arc_does_not_know_in_the_other_protocol_is_left_to_arc`).
            | Reason::ChildStep { .. }
            | Reason::RegistryProtocol
            | Reason::UnreadProtocol(_)
            | Reason::RefusedProtocol { .. } => false,
        }
    }

    /// The reason at the end of the chain: this step's own, or, where the step runs another
    /// Protocol that holds the step in question, that step's.
    fn ground(&self) -> &Reason {
        match &self.reason {
            Reason::ChildStep { inner, .. } => inner.ground(),
            reason => reason,
        }
    }

    /// Whether the full edition is what runs the step, so that the words after [`sentence`] may
    /// name it. It is not for an operator a newer Brightfield may know, for a Protocol named in
    /// the registry, for a folder with no Protocol file to read, or for a folder Brightfield was
    /// not allowed to read.
    #[must_use]
    pub fn full_edition_runs_it(&self) -> bool {
        match self.ground() {
            Reason::UnknownOperator(_)
            | Reason::RegistryProtocol
            | Reason::UnreadProtocol(_)
            | Reason::RefusedProtocol { .. } => false,
            Reason::CommandStep(_)
            | Reason::Precondition
            | Reason::OutsideProgram(_)
            | Reason::Extension(_)
            | Reason::ConnectionExtension { .. }
            | Reason::SecretExtension { .. }
            | Reason::Install(_)
            | Reason::UpdateExtensions
            | Reason::ChildStep { .. } => true,
        }
    }

    /// The headline of a banner that says the step was not run.
    #[must_use]
    pub fn title(&self) -> &'static str {
        match self.ground() {
            Reason::UnknownOperator(_) => NEWER_TITLE,
            Reason::RegistryProtocol => REGISTRY_TITLE,
            Reason::UnreadProtocol(_) => UNREAD_TITLE,
            Reason::RefusedProtocol { .. } => REFUSED_TITLE,
            _ => EDITION_TITLE,
        }
    }

    /// What the status line says a Protocol opened restricted for this step needs, after "it
    /// needs".
    #[must_use]
    pub fn needs(&self) -> &'static str {
        match self.ground() {
            Reason::UnknownOperator(_) => "a newer Brightfield",
            Reason::RegistryProtocol => "a folder path in place of a registry name",
            Reason::UnreadProtocol(_) => "the Protocol one of its steps runs",
            Reason::RefusedProtocol { .. } => "access to a Protocol one of its steps runs",
            _ => "Brightfield Studio",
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
            match self.ground() {
                Reason::RegistryProtocol => REGISTRY_REMEDY.to_string(),
                Reason::UnreadProtocol(_) => UNREAD_REMEDY.to_string(),
                Reason::RefusedProtocol { folder, .. } => refused_remedy(folder, edition),
                _ => "Brightfield Studio runs it.".to_string(),
            }
        }
    }
}

/// The headline of a banner that says a step this edition cannot run was not run, or was added.
pub const EDITION_TITLE: &str = "This Protocol needs Brightfield Studio";

/// The headline of a banner over a step that runs a Protocol named in the registry.
pub const REGISTRY_TITLE: &str = "A Protocol from the registry cannot be run yet";

/// What follows [`sentence`] for such a step, in either edition.
pub const REGISTRY_REMEDY: &str = "Brightfield does not run a Protocol from the registry yet. Give the step the path of a folder that holds the Protocol, such as ../shared.";

/// The headline of a banner over a step that runs a Protocol in a folder where no Protocol file
/// could be read.
pub const UNREAD_TITLE: &str = "A step runs a Protocol Brightfield could not read";

/// What follows [`sentence`] for such a step.
pub const UNREAD_REMEDY: &str = "This edition reads a Protocol's steps before it runs them, so the folder must hold a Protocol file that opens before the run starts.";

/// The headline of a banner over a step that runs a Protocol in a folder the system would not let
/// Brightfield read.
pub const REFUSED_TITLE: &str = "Brightfield was not allowed to read a Protocol";

/// What follows [`sentence`] for such a step: how to let Brightfield read `folder`. The managed
/// edition asks for a folder a step runs a Protocol in when the Protocol is opened
/// ([`crate::open_queue::admit`]), so opening it again is how access is given; a folder it
/// already has access to was refused by its permissions.
#[must_use]
pub fn refused_remedy(folder: &Path, edition: Edition) -> String {
    let folder = folder.display();
    match edition {
        Edition::Managed => format!(
            "Open this Protocol again and allow access to {folder} when Brightfield asks, or \
             check the folder's permissions."
        ),
        Edition::Full => {
            format!("Check the permissions on {folder}, then open this Protocol again.")
        }
    }
}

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
    ("describe_write", Some(FINETYPE)),
    ("finetype_validate", Some(FINETYPE)),
    ("frictionless_validate", Some("uv")),
    ("splink", Some("uv")),
    ("ydf", Some("uv")),
    ("ydf_apply", Some("uv")),
    ("sklearn_linear", Some("uv")),
    ("model_store", None),
    ("statsforecast", Some("uv")),
    ("surprise", Some("uv")),
    ("hmmlearn", Some("uv")),
    ("highs", Some("uv")),
    ("sklearn_mlp", Some("uv")),
    ("rules", Some("uv")),
    ("find_topics", Some("uv")),
    ("dlt", Some("uv")),
    ("umap_project", Some("uv")),
    ("reduce_columns", None),
    ("uv", Some("uv")),
    ("bun", Some("bun")),
    ("uvr", Some("uvr")),
    ("analyse_text", None),
    ("image_embed", None),
    ("ducklake_publish", None),
    ("http_fetch", None),
    ("html_link_discover", None),
    ("ducklake_write", None),
    ("database_write", None),
    ("lake_descriptor", None),
    ("opendal_fetch", None),
    ("opendal_list", None),
    ("opendal_put", None),
    ("run_protocol", None),
    ("convert_charset", None),
    ("encrypt_column", None),
    ("statistics_read", None),
    ("pdf_read", None),
    ("evtx_read", None),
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

/// The operator that runs another Protocol.
const RUN_PROTOCOL: &str = "run_protocol";

/// The operator that writes a Protocol table to a declared database connection.
const DATABASE_WRITE: &str = "database_write";

/// How many Protocols deep arc runs a Protocol that a step of another runs: `MAX_SUBFLOW_DEPTH`
/// in arc's private `subflow` module, so the number is spelled here. arc refuses a run that goes
/// deeper, so the walk into the other Protocols stops there too.
pub const MAX_CHILD_DEPTH: usize = 16;

/// The Protocols a walk is inside, and what it has found in the ones it has finished.
#[derive(Default)]
struct Walk {
    /// The folder of the Protocol the walk began in, then of each one it has followed a step
    /// into and not yet left, resolved. A step that names one of these is a cycle, which arc
    /// refuses to run, so it is not followed.
    active: Vec<PathBuf>,
    /// How many Protocols deep the walk is below the one it began in.
    depth: usize,
    /// What was found in each Protocol the walk has finished, by its resolved folder, so one
    /// that many steps run is read once: the Protocol's name and the step in it.
    finished: HashMap<PathBuf, Option<(String, BeyondEdition)>>,
    /// Whether a step under the Protocol being read was not followed, for the depth or for a
    /// cycle. What is found then holds for this way in and not for a shallower one.
    skipped: bool,
    /// How many Protocols the walk has read.
    read: usize,
}

/// How many Protocols a walk reads before it keeps an answer of nothing found whatever was
/// skipped under it, so Protocols that run each other in a ring are not read without end.
const MAX_READ: usize = 2048;

impl Walk {
    /// A walk that begins in the Protocol in `dir`.
    fn begun_in(dir: &Path) -> Self {
        Self {
            active: dir.canonicalize().into_iter().collect(),
            ..Self::default()
        }
    }
}

/// Whether `edition` runs each kind of step this module asks about, so that nothing in another
/// Protocol could be beyond it.
fn runs_each_kind(edition: Edition) -> bool {
    edition.allows(Capability::CommandSteps)
        && edition.allows(Capability::OutsidePrograms)
        && edition.allows(Capability::ExtensionInstall)
}

/// What a step's reference to another Protocol names, as arc reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChildReference<'a> {
    /// A folder, by a path that starts `./` or `../`.
    Folder(&'a str),
    /// A Protocol in the registry.
    Registry,
}

/// Whether arc reads `reference` as a name in the registry: two names with one `/` between them,
/// with or without `@revision`, and not a path that starts `./`, `../` or `/`. arc's own check of
/// each name's characters is left to arc. The form that adds a step running a Protocol and
/// `child_reference` both ask here, so a bare `shared` is a registry name to neither.
#[must_use]
pub fn names_the_registry(reference: &str) -> bool {
    if reference.trim() != reference
        || reference.starts_with('/')
        || reference.starts_with("./")
        || reference.starts_with("../")
    {
        return false;
    }
    let name = match reference.split_once('@') {
        Some((_, "")) => return false,
        Some((name, _)) => name,
        None => reference,
    };
    let mut parts = name.split('/');
    matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some(namespace), Some(name), None) if !namespace.is_empty() && !name.is_empty()
    )
}

/// Whether `reference` names a folder as arc reads a step's Protocol reference: a path that
/// starts `./` or `../` and goes on to name one. An open asks for the folders this answers
/// for, so that they are the folders the edition's check then reads
/// (`a_reference_that_names_no_folder_is_not_asked_for` in `open_queue`).
#[must_use]
pub(crate) fn names_a_folder(reference: &str) -> bool {
    matches!(child_reference(reference), Some(ChildReference::Folder(_)))
}

/// What `raw`, a step's reference to another Protocol, names. `None` for a reference arc refuses
/// when it loads the step: a blank one, one with a space at either end, an absolute path, or one
/// that is neither a path starting `./` or `../` nor a name in the registry, such as a bare
/// `shared`.
fn child_reference(raw: &str) -> Option<ChildReference<'_>> {
    if raw.trim().is_empty()
        || raw.trim() != raw
        || raw.chars().any(char::is_control)
        || raw.starts_with('/')
        || Path::new(raw).is_absolute()
    {
        return None;
    }
    match raw.strip_prefix("./").or_else(|| raw.strip_prefix("../")) {
        Some(rest) if rest.trim().is_empty() => None,
        Some(_) => Some(ChildReference::Folder(raw)),
        None if names_the_registry(raw) => Some(ChildReference::Registry),
        None => None,
    }
}

/// Why `edition` cannot run a step in the Protocol in `dir` that runs the Protocol `reference`
/// names, if it cannot: the first step of that Protocol the edition cannot run, or that it comes
/// from the registry. `walk` is `None` where the folder is not known, and then a folder is not
/// read.
///
/// A folder that does not resolve, and one whose Protocol file does not load, answer
/// [`Reason::UnreadProtocol`]: arc reads the folder when the step runs, after the steps ahead of
/// it, so what one of those wrote there would run unread
/// (`a_folder_that_is_not_there_or_does_not_load_is_beyond_the_managed_edition`). A folder or a
/// Protocol file the system refuses to read answers [`Reason::RefusedProtocol`], since the
/// Protocol may well be there. A cycle and a
/// Protocol deeper than [`MAX_CHILD_DEPTH`] answer `None`, since arc refuses to run each. So does
/// a step whose operator arc does not know, which is not a question of the edition.
fn child_beyond(
    dir: &Path,
    reference: &str,
    edition: Edition,
    walk: Option<&mut Walk>,
) -> Option<Reason> {
    if runs_each_kind(edition) {
        return None;
    }
    let local = match child_reference(reference)? {
        ChildReference::Folder(local) => local,
        ChildReference::Registry => return Some(Reason::RegistryProtocol),
    };
    let walk = walk?;
    if walk.depth >= MAX_CHILD_DEPTH {
        walk.skipped = true;
        return None;
    }
    let unread = || Some(Reason::UnreadProtocol(local.to_string()));
    let refused = |folder: &Path| {
        Some(Reason::RefusedProtocol {
            reference: local.to_string(),
            folder: folder.to_path_buf(),
        })
    };
    let named = dir.join(local);
    let child_dir = match named.canonicalize() {
        Ok(child_dir) => child_dir,
        // The folder did not resolve, so it is named as the step's path reads with its `.`
        // and `..` taken out, rather than as `parent/../shared`.
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            return refused(&crate::grants::lexical(&named))
        }
        Err(_) => return unread(),
    };
    if walk.active.contains(&child_dir) {
        walk.skipped = true;
        return None;
    }
    let known = walk.finished.get(&child_dir).cloned();
    let found = if let Some(found) = known {
        found
    } else {
        let Ok(manifest) = crate::unknown_operator::load_manifest(&child_dir) else {
            if read_is_refused(&child_dir) {
                return refused(&child_dir);
            }
            return unread();
        };
        walk.active.push(child_dir.clone());
        walk.depth += 1;
        walk.read += 1;
        let skipped_before = std::mem::replace(&mut walk.skipped, false);
        let found = every_step_beyond_within(&child_dir, &manifest, edition, walk)
            .into_iter()
            .find(|inner| !inner.wants_newer())
            .map(|inner| (manifest.name.clone(), inner));
        walk.depth -= 1;
        walk.active.pop();
        // Nothing found under a step that was not followed is nothing found from here: a
        // shallower way in, or one outside the cycle, follows that step and may find a step
        // the edition cannot run, so the folder is read again then
        // (`a_protocol_first_met_at_the_depth_limit_is_read_again_from_nearer`,
        // `a_protocol_first_met_inside_a_cycle_is_read_again_from_outside_it`).
        let skipped_under = walk.skipped;
        walk.skipped = skipped_before || skipped_under;
        if found.is_some() || !skipped_under || walk.read > MAX_READ {
            walk.finished.insert(child_dir, found.clone());
        }
        found
    };
    found.map(|(child, inner)| Reason::ChildStep {
        child,
        inner: Box::new(inner),
    })
}

/// Whether the system refuses a read of the Protocol file in `dir`, as it does for a folder no
/// grant covers under App Sandbox and for a folder or a file whose permissions shut Brightfield
/// out. A file that is not there is not refused.
fn read_is_refused(dir: &Path) -> bool {
    matches!(
        std::fs::File::open(dir.join(arc::spec::MANIFEST_FILENAME)),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied
    )
}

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
    every_step_beyond_within(dir, manifest, edition, &mut Walk::begun_in(dir))
}

/// [`every_step_beyond`] for a Protocol `walk` has reached: the one it began in, or one a step
/// of another runs.
fn every_step_beyond_within(
    dir: &Path,
    manifest: &Manifest,
    edition: Edition,
    walk: &mut Walk,
) -> Vec<BeyondEdition> {
    let hooks = &manifest.hooks;
    let mut referenced_secrets: BTreeSet<&str> = BTreeSet::new();
    let mut referenced_connections: BTreeSet<&str> = BTreeSet::new();
    let mut beyond: Vec<BeyondEdition> = manifest
        .in_run_order()
        .into_iter()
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
            } else if step.op.as_deref().is_some_and(writes_to_a_database) {
                if let Some(conn) = step
                    .with
                    .as_ref()
                    .and_then(serde_yaml::Value::as_mapping)
                    .and_then(|m| m.get("connection"))
                    .and_then(serde_yaml::Value::as_str)
                {
                    if manifest.connections.contains_key(conn) {
                        referenced_connections.insert(conn);
                    }
                }
            } else if step.sql.is_some()
                || step.check.is_some()
                || step.measure.is_some()
                || step.only_if.is_some()
                || step.wait.as_ref().is_some_and(|w| w.r#for.query.is_some())
            {
                if let Some(kind) = non_duckdb_engine_connection(&manifest.engine) {
                    if manifest.connections.contains_key(kind.canonical_name()) {
                        referenced_connections.insert(kind.canonical_name());
                    }
                }
            }
            step_beyond(dir, manifest, step, edition, walk).map(|reason| BeyondEdition {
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
/// starts an outside program the managed edition cannot run, one whose
/// `with:` loads an extension file, or one that runs a Protocol from the
/// registry. A step that runs the Protocol in another folder is not followed
/// there, since the folder it is named from is not given
/// ([`operator_step_in`]).
#[must_use]
pub fn operator_step(
    name: &str,
    op_ref: &str,
    with: &serde_json::Value,
    edition: Edition,
) -> Option<BeyondEdition> {
    operator_step_walked(None, None, name, op_ref, with, edition)
}

/// [`operator_step`] for a step of the Protocol in `dir`, where a step that
/// runs the Protocol in another folder is followed into it and a
/// `database_write` step is judged by its connection in `dir`'s manifest, as
/// [`every_step_beyond`] judges a saved one.
#[must_use]
pub fn operator_step_in(
    dir: &Path,
    name: &str,
    op_ref: &str,
    with: &serde_json::Value,
    edition: Edition,
) -> Option<BeyondEdition> {
    operator_step_walked(Some(dir), None, name, op_ref, with, edition)
}

/// [`operator_step`] with `connections` from the Protocol's manifest, so a
/// `database_write` step is judged by its connection's database type without
/// rereading `arcform.yaml` from disk.
#[must_use]
pub fn operator_step_with_connections(
    name: &str,
    op_ref: &str,
    with: &serde_json::Value,
    connections: &IndexMap<String, Connection>,
    edition: Edition,
) -> Option<BeyondEdition> {
    operator_step_walked(None, Some(connections), name, op_ref, with, edition)
}

fn operator_step_walked(
    dir: Option<&Path>,
    connections: Option<&IndexMap<String, Connection>>,
    name: &str,
    op_ref: &str,
    with: &serde_json::Value,
    edition: Edition,
) -> Option<BeyondEdition> {
    let with_str = |key: &str| {
        with.as_object()
            .and_then(|obj| obj.get(key))
            .and_then(serde_json::Value::as_str)
    };
    let loaded_manifest = if connections.is_none()
        && !edition.allows(Capability::ExtensionInstall)
        && writes_to_a_database(op_ref)
    {
        dir.and_then(|folder| crate::unknown_operator::load_manifest(folder).ok())
    } else {
        None
    };
    let effective_connections =
        connections.or_else(|| loaded_manifest.as_ref().map(|m| &m.connections));
    let mut walk = dir.map(Walk::begun_in);
    operator_beyond(op_ref, with_str, effective_connections, edition)
        .or_else(|| {
            runs_a_protocol(op_ref)
                .then(|| with_str("protocol"))
                .flatten()
                .and_then(|reference| {
                    child_beyond(
                        dir.unwrap_or(Path::new("")),
                        reference,
                        edition,
                        walk.as_mut(),
                    )
                })
        })
        .map(|reason| BeyondEdition {
            step: name.to_string(),
            reason,
        })
}

/// Whether `op_ref`, with or without a version, is the operator that runs another Protocol.
fn runs_a_protocol(op_ref: &str) -> bool {
    op_ref.split_once('@').map_or(op_ref, |(n, _)| n).trim() == RUN_PROTOCOL
}

/// Whether `op_ref`, with or without a version, is the operator that writes a table to a database.
fn writes_to_a_database(op_ref: &str) -> bool {
    op_ref.split_once('@').map_or(op_ref, |(n, _)| n).trim() == DATABASE_WRITE
}

/// Why `edition` cannot run an `op:` operator step with `op_ref`, string
/// lookup `with_str` over its `with:` mapping, and the manifest's
/// `connections`, if it cannot.
fn operator_beyond<'a>(
    op_ref: &str,
    with_str: impl Fn(&str) -> Option<&'a str>,
    connections: Option<&IndexMap<String, Connection>>,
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
        if writes_to_a_database(op_ref) {
            if let Some(conn_name) = with_str("connection") {
                if let Some(conn) = connections.and_then(|cs| cs.get(conn_name)) {
                    if let Some(ext) = connection_type_extension_beyond(conn.r#type) {
                        return Some(Reason::Extension(ext.to_string()));
                    }
                }
            }
        }
    }
    None
}

/// The sentence that says why `b`'s step does not run, for the band and the banners.
#[must_use]
pub fn sentence(b: &BeyondEdition) -> String {
    said_of(b, "Step", "The")
}

/// [`sentence`], opened by `a_step` where it is about a step and by `the` where it is about a
/// connection or a secret: `Step` and `The` for a sentence of its own, and `whose step` and
/// `whose` for what is said of a step inside another Protocol, after that Protocol's name.
fn said_of(b: &BeyondEdition, a_step: &str, the: &str) -> String {
    let step = &b.step;
    match &b.reason {
        Reason::CommandStep(program) | Reason::OutsideProgram(program) => {
            format!("{a_step} {step} runs {program}, which this edition cannot run.")
        }
        Reason::Precondition => format!(
            "{a_step} {step} checks whether it is up to date with a shell command, which this \
             edition cannot run."
        ),
        Reason::Extension(ext) => {
            format!(
                "{a_step} {step} loads the DuckDB extension {ext}, which this edition cannot load."
            )
        }
        Reason::ConnectionExtension { name, extension } => format!(
            "{the} connection {name} needs the DuckDB extension {extension}, which this edition \
             cannot load."
        ),
        Reason::SecretExtension { name, extension } => format!(
            "{the} secret {name} needs the DuckDB extension {extension}, which this edition \
             cannot load."
        ),
        Reason::Install(ext) => format!(
            "{a_step} {step} installs the DuckDB extension {ext}. This edition runs only the \
             extensions built into it."
        ),
        Reason::UpdateExtensions => format!(
            "{a_step} {step} updates DuckDB extensions. This edition runs only the extensions \
             built into it."
        ),
        Reason::UnknownOperator(op) => format!(
            "{a_step} {step} uses the operator {op}, which this version of Brightfield does not \
             know."
        ),
        Reason::ChildStep { child, inner } => format!(
            "{a_step} {step} runs the Protocol {child}, {}",
            said_of(inner, "whose step", "whose")
        ),
        Reason::RegistryProtocol => format!(
            "{a_step} {step} runs a Protocol from the registry, which this edition cannot check \
             before it runs."
        ),
        Reason::UnreadProtocol(reference) => format!(
            "{a_step} {step} runs the Protocol in {reference}, where Brightfield found no \
             Protocol it could read."
        ),
        Reason::RefusedProtocol { reference, .. } => format!(
            "{a_step} {step} runs the Protocol in {reference}, a folder Brightfield was not \
             allowed to read."
        ),
    }
}

/// Why `edition` cannot run `step`, a step of the Protocol in `dir` that `walk` has reached, if
/// it cannot.
fn step_beyond(
    dir: &Path,
    manifest: &Manifest,
    step: &Step,
    edition: Edition,
    walk: &mut Walk,
) -> Option<Reason> {
    if let Some(op) = &step.op {
        let with = step.with.as_ref().and_then(serde_yaml::Value::as_mapping);
        let with_str = |key: &str| {
            with.and_then(|m| m.get(key))
                .and_then(serde_yaml::Value::as_str)
        };
        if let Some(reason) = operator_beyond(op, with_str, Some(&manifest.connections), edition) {
            return Some(reason);
        }
        if runs_a_protocol(op) {
            if let Some(reason) = with_str("protocol")
                .and_then(|reference| child_beyond(dir, reference, edition, Some(walk)))
            {
                return Some(reason);
            }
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
        for file in [&step.sql, &step.check, &step.measure]
            .into_iter()
            .flatten()
        {
            if let Ok(text) = std::fs::read_to_string(dir.join(file)) {
                if let Some(reason) = sql_extension_beyond(&text) {
                    return Some(reason);
                }
            }
        }
        if let Some(sql) = &step.only_if {
            if let Some(reason) = sql_extension_beyond(sql) {
                return Some(reason);
            }
        }
        if let Some(sql) = step.wait.as_ref().and_then(|w| w.r#for.query.as_deref()) {
            if let Some(reason) = sql_extension_beyond(sql) {
                return Some(reason);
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
        } else if step.sql.is_some()
            || step.check.is_some()
            || step.measure.is_some()
            || step.only_if.is_some()
            || step.wait.as_ref().is_some_and(|w| w.r#for.query.is_some())
        {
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
                name: "warehouse".into(),
                extension: "snowflake".into(),
            },
            Reason::SecretExtension {
                name: "blob".into(),
                extension: "azure".into(),
            },
            Reason::Install("h3".into()),
            Reason::UpdateExtensions,
            Reason::UnknownOperator("geocode@1".into()),
            Reason::ChildStep {
                child: "shared_rules".into(),
                inner: Box::new(BeyondEdition {
                    step: "tidy".into(),
                    reason: Reason::OutsideProgram("dlt".into()),
                }),
            },
            Reason::RegistryProtocol,
            Reason::UnreadProtocol("./shared".into()),
            Reason::RefusedProtocol {
                reference: "../shared".into(),
                folder: PathBuf::from("/work/shared"),
            },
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
        said.push(REGISTRY_TITLE.to_string());
        said.push(REGISTRY_REMEDY.to_string());
        said.push(UNREAD_TITLE.to_string());
        said.push(UNREAD_REMEDY.to_string());
        said.push(REFUSED_TITLE.to_string());
        for edition in [Edition::Managed, Edition::Full] {
            said.push(refused_remedy(Path::new("/work/shared"), edition));
        }
        assert_eq!(said.len(), 22);
        for line in &said {
            // A lost line continuation leaves a run of spaces in the middle of a sentence.
            assert!(!line.contains("  "), "{line}");
            assert!(!line.to_lowercase().contains("this brightfield"), "{line}");
            assert!(!line.contains("can't"), "{line}");
            assert!(line.matches("this edition").count() <= 1, "{line}");
        }
        for title in [
            NEWER_TITLE,
            EDITION_TITLE,
            REGISTRY_TITLE,
            UNREAD_TITLE,
            REFUSED_TITLE,
        ] {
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
        upper_manifest.top_level_steps_mut()[0].extensions = vec!["SPATIAL".to_string()];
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

    /// A Protocol's folder named `name` in `root`, holding `manifest`.
    fn protocol_in(root: &Path, name: &str, manifest: &str) -> PathBuf {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).expect("the Protocol's folder");
        std::fs::write(dir.join(arc::spec::MANIFEST_FILENAME), manifest).expect("its file");
        dir
    }

    /// A Protocol file named `name` with one step, `step`, that runs the Protocol `reference`
    /// names.
    fn running(name: &str, step: &str, reference: &str) -> String {
        format!(
            "name: {name}\nengine: duckdb\nsteps:\n  - name: {step}\n    op: run_protocol@1\n    \
             with:\n      protocol: {reference}\n"
        )
    }

    /// What `edition` finds in the Protocol in `dir`, its file read as arc reads it.
    fn found_in(dir: &Path, edition: Edition) -> Option<BeyondEdition> {
        let text = std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME))
            .expect("the Protocol's file");
        let manifest = Manifest::from_yaml_str(&text).expect("the Protocol's file parses");
        beyond_edition(dir, &manifest, edition)
    }

    const A_COMMAND: &str = "name: shared_rules\nengine: duckdb\nsteps:\n  - name: clean\n    \
                             command: uv run clean.py\n";

    fn child_step(child: &str, step: &str, reason: Reason) -> Reason {
        Reason::ChildStep {
            child: child.to_string(),
            inner: Box::new(BeyondEdition {
                step: step.to_string(),
                reason,
            }),
        }
    }

    #[test]
    fn the_javascript_and_r_script_operators_are_beyond_the_managed_edition() {
        let empty = serde_json::json!({});
        for (op, program) in [("uv@1", "uv"), ("bun@1", "bun"), ("uvr@1", "uvr")] {
            assert_eq!(
                operator_step("script", op, &empty, Edition::Managed),
                Some(BeyondEdition {
                    step: "script".to_string(),
                    reason: Reason::OutsideProgram(program.to_string()),
                }),
                "{op}"
            );
            assert_eq!(
                operator_step("script", op, &empty, Edition::Full),
                None,
                "{op}"
            );
        }
        // The operator that runs another Protocol starts no program from outside the app.
        assert_eq!(
            operator_step("child", "run_protocol@1", &empty, Edition::Managed),
            None
        );
    }

    #[test]
    fn a_step_running_a_protocol_that_holds_a_command_step_is_beyond_the_managed_edition() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let parent = protocol_in(
            tmp.path(),
            "parent",
            &running("parent", "run_shared", "../shared"),
        );
        protocol_in(tmp.path(), "shared", A_COMMAND);

        let beyond = found_in(&parent, Edition::Managed).expect("the step is found");
        assert_eq!(
            beyond,
            BeyondEdition {
                step: "run_shared".to_string(),
                reason: child_step("shared_rules", "clean", Reason::CommandStep("uv".into())),
            }
        );
        assert_eq!(
            sentence(&beyond),
            "Step run_shared runs the Protocol shared_rules, whose step clean runs uv, which this \
             edition cannot run."
        );
        assert!(!beyond.wants_newer());
        assert_eq!(beyond.title(), EDITION_TITLE);
        assert_eq!(of_folder(&parent, Edition::Managed), Some(beyond.clone()));
        assert_eq!(found_in(&parent, Edition::Full), None);

        // The same step as it is added, asked with the folder it is added to and without.
        let with = serde_json::json!({ "protocol": "../shared" });
        assert_eq!(
            operator_step_in(
                &parent,
                "run_shared",
                "run_protocol@1",
                &with,
                Edition::Managed
            ),
            Some(beyond)
        );
        assert_eq!(
            operator_step_in(
                &parent,
                "run_shared",
                "run_protocol@1",
                &with,
                Edition::Full
            ),
            None
        );
        assert_eq!(
            operator_step("run_shared", "run_protocol@1", &with, Edition::Managed),
            None
        );

        // A Protocol whose one step the edition runs does not hold the step back.
        std::fs::write(
            tmp.path().join("shared").join(arc::spec::MANIFEST_FILENAME),
            "name: shared_rules\nengine: duckdb\nsteps:\n  - name: tidy\n    sql: tidy.sql\n",
        )
        .expect("the other Protocol's file");
        std::fs::write(
            tmp.path().join("shared/tidy.sql"),
            "CREATE OR REPLACE TABLE tidy AS SELECT 1 AS x;\n",
        )
        .expect("the other Protocol's SQL");
        assert_eq!(found_in(&parent, Edition::Managed), None);
        // And one arc does not load says nothing here: arc says it when the run starts.
        std::fs::remove_file(tmp.path().join("shared/tidy.sql")).expect("remove the SQL");
        assert_eq!(found_in(&parent, Edition::Managed), None);
    }

    #[test]
    fn what_a_protocol_holds_other_than_a_command_is_named_through_the_step_that_runs_it() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let parent = protocol_in(
            tmp.path(),
            "parent",
            &running("parent", "run_shared", "./shared"),
        );
        let shared = tmp.path().join("parent/shared");
        for (manifest, file, reason, said) in [
            (
                "name: shared\nengine: duckdb\nsteps:\n  - name: score\n    op: splink@1\n    \
                 with:\n      inputs:\n        - role: a\n          path: build/a.parquet\n        \
                 - role: b\n          path: build/b.parquet\n      model: model.json\n      \
                 out: build/scored.parquet\n",
                ("model.json", "{}"),
                Reason::OutsideProgram("uv".into()),
                "Step run_shared runs the Protocol shared, whose step score runs uv, which this \
                 edition cannot run.",
            ),
            (
                "name: shared\nengine: duckdb\nsteps:\n  - name: cells\n    sql: cells.sql\n    \
                 extensions: [h3]\n",
                (
                    "cells.sql",
                    "CREATE OR REPLACE TABLE cells AS SELECT 1 AS x;\n",
                ),
                Reason::Extension("h3".into()),
                "Step run_shared runs the Protocol shared, whose step cells loads the DuckDB \
                 extension h3, which this edition cannot load.",
            ),
            (
                "name: shared\nengine: duckdb\nsteps:\n  - name: asked\n    sql: asked.sql\n    \
                 preconditions:\n      - command: \"test -f seen\"\n",
                (
                    "asked.sql",
                    "CREATE OR REPLACE TABLE asked AS SELECT 1 AS x;\n",
                ),
                Reason::Precondition,
                "Step run_shared runs the Protocol shared, whose step asked checks whether it is \
                 up to date with a shell command, which this edition cannot run.",
            ),
        ] {
            std::fs::create_dir_all(&shared).expect("the other Protocol's folder");
            std::fs::write(shared.join(arc::spec::MANIFEST_FILENAME), manifest)
                .expect("the other Protocol's file");
            std::fs::write(shared.join(file.0), file.1).expect("a file of the other Protocol");
            let step = shared_step_of(manifest);
            let beyond = found_in(&parent, Edition::Managed)
                .unwrap_or_else(|| panic!("a step is found for {manifest}"));
            assert_eq!(
                beyond.reason,
                child_step("shared", &step, reason),
                "{manifest}"
            );
            assert_eq!(sentence(&beyond), said);
            assert_eq!(found_in(&parent, Edition::Full), None, "{manifest}");
        }
    }

    /// The name of the one step in `manifest`.
    fn shared_step_of(manifest: &str) -> String {
        manifest
            .lines()
            .find_map(|line| line.trim().strip_prefix("- name: "))
            .expect("a step")
            .to_string()
    }

    #[test]
    fn a_protocol_run_by_a_protocol_a_step_runs_is_followed() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let parent = protocol_in(
            tmp.path(),
            "parent",
            &running("parent", "run_middle", "../middle"),
        );
        protocol_in(
            tmp.path(),
            "middle",
            &running("middle", "run_shared", "../shared"),
        );
        protocol_in(tmp.path(), "shared", A_COMMAND);
        let beyond = found_in(&parent, Edition::Managed).expect("the step is found");
        assert_eq!(
            beyond.reason,
            child_step(
                "middle",
                "run_shared",
                child_step("shared_rules", "clean", Reason::CommandStep("uv".into()))
            )
        );
        assert_eq!(
            sentence(&beyond),
            "Step run_middle runs the Protocol middle, whose step run_shared runs the Protocol \
             shared_rules, whose step clean runs uv, which this edition cannot run."
        );
        assert_eq!(found_in(&parent, Edition::Full), None);
    }

    #[test]
    fn protocols_that_run_each_other_end_the_walk() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let a = protocol_in(tmp.path(), "a", &running("a", "run_b", "../b"));
        let b = protocol_in(tmp.path(), "b", &running("b", "run_a", "../a"));
        for edition in [Edition::Managed, Edition::Full] {
            assert_eq!(found_in(&a, edition), None, "{edition:?}");
            assert_eq!(found_in(&b, edition), None, "{edition:?}");
        }
        // A Protocol that runs itself is a cycle of one.
        let own = protocol_in(tmp.path(), "own", &running("own", "again", "../own"));
        assert_eq!(found_in(&own, Edition::Managed), None);

        // A step in the cycle that the edition cannot run is still found, from either end.
        std::fs::write(
            b.join(arc::spec::MANIFEST_FILENAME),
            format!(
                "{}  - name: clean\n    command: uv run clean.py\n",
                running("b", "run_a", "../a")
            ),
        )
        .expect("the Protocol's file");
        assert_eq!(
            found_in(&a, Edition::Managed).map(|found| found.reason),
            Some(child_step("b", "clean", Reason::CommandStep("uv".into())))
        );
        assert_eq!(
            found_in(&b, Edition::Managed),
            Some(BeyondEdition {
                step: "clean".to_string(),
                reason: Reason::CommandStep("uv".into()),
            })
        );
    }

    #[test]
    fn the_walk_goes_as_deep_as_arc_runs_and_no_deeper() {
        // `p0` runs `p1`, which runs `p2`, and so on: `p<n>` is n Protocols below `p0`.
        let chain = |command_at: usize| {
            let tmp = tempfile::tempdir().expect("tempdir");
            for n in 0..command_at {
                protocol_in(
                    tmp.path(),
                    &format!("p{n}"),
                    &running(&format!("p{n}"), "next", &format!("../p{}", n + 1)),
                );
            }
            protocol_in(tmp.path(), &format!("p{command_at}"), A_COMMAND);
            let top = tmp.path().join("p0");
            (tmp, top)
        };
        let (_held, top) = chain(MAX_CHILD_DEPTH);
        let mut found = found_in(&top, Edition::Managed).expect("the deepest arc runs is read");
        let mut deep = 0;
        while let Reason::ChildStep { inner, .. } = found.reason {
            found = *inner;
            deep += 1;
        }
        assert_eq!(deep, MAX_CHILD_DEPTH);
        assert_eq!(found.reason, Reason::CommandStep("uv".into()));

        // One deeper is a run arc refuses, and the walk does not read it.
        let (_held, top) = chain(MAX_CHILD_DEPTH + 1);
        assert_eq!(found_in(&top, Edition::Managed), None);
    }

    /// The steps `edition` cannot run in the Protocol in `dir`, by name.
    fn steps_beyond(dir: &Path, edition: Edition) -> Vec<String> {
        let text = std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME))
            .expect("the Protocol's file");
        let manifest = Manifest::from_yaml_str(&text).expect("the Protocol's file parses");
        every_step_beyond(dir, &manifest, edition)
            .into_iter()
            .map(|found| found.step)
            .collect()
    }

    /// A Protocol file named `name` whose steps each run another Protocol: a step's name and
    /// the reference it runs.
    fn running_each(name: &str, steps: &[(&str, &str)]) -> String {
        let mut text = format!("name: {name}\nengine: duckdb\nsteps:\n");
        for (step, reference) in steps {
            text.push_str(&format!(
                "  - name: {step}\n    op: run_protocol@1\n    with:\n      \
                 protocol: {reference}\n"
            ));
        }
        text
    }

    #[test]
    fn a_protocol_first_met_at_the_depth_limit_is_read_again_from_nearer() {
        // `p0` runs `p1` and so on down to `x`, which is met as deep as arc runs a Protocol,
        // so the Protocol `x` runs is not read from there. `p0` also runs `x` itself, and
        // from there the command in the Protocol `x` runs is in reach.
        let tmp = tempfile::tempdir().expect("tempdir");
        protocol_in(
            tmp.path(),
            "p0",
            &running_each("p0", &[("deep", "../p1"), ("near", "../x")]),
        );
        for n in 1..MAX_CHILD_DEPTH {
            let next = if n + 1 == MAX_CHILD_DEPTH {
                "../x".to_string()
            } else {
                format!("../p{}", n + 1)
            };
            protocol_in(
                tmp.path(),
                &format!("p{n}"),
                &running(&format!("p{n}"), "next", &next),
            );
        }
        protocol_in(tmp.path(), "x", &running("x", "run_rules", "../rules"));
        protocol_in(tmp.path(), "rules", A_COMMAND);
        let top = tmp.path().join("p0");
        assert_eq!(steps_beyond(&top, Edition::Managed), vec!["near"]);
        assert_eq!(
            found_in(&top, Edition::Managed).map(|found| found.reason),
            Some(child_step(
                "x",
                "run_rules",
                child_step("shared_rules", "clean", Reason::CommandStep("uv".into()))
            ))
        );
        assert_eq!(found_in(&top, Edition::Full), None);
    }

    #[test]
    fn a_protocol_first_met_inside_a_cycle_is_read_again_from_outside_it() {
        // `top` runs `y`, which runs `x` and then a command. `x` runs `y` back, which is a
        // cycle while `y` is being read, so nothing is found in `x` from there. `top` also
        // runs `x` itself, and from there `y` and its command are in reach.
        let tmp = tempfile::tempdir().expect("tempdir");
        let top = protocol_in(
            tmp.path(),
            "top",
            &running_each("top", &[("run_y", "../y"), ("run_x", "../x")]),
        );
        protocol_in(
            tmp.path(),
            "y",
            &format!(
                "{}  - name: clean\n    command: uv run clean.py\n",
                running("y", "run_x", "../x")
            ),
        );
        protocol_in(tmp.path(), "x", &running("x", "run_y", "../y"));
        assert_eq!(steps_beyond(&top, Edition::Managed), vec!["run_y", "run_x"]);
    }

    #[test]
    fn a_step_running_a_protocol_from_the_registry_is_beyond_the_managed_edition() {
        let tmp = tempfile::tempdir().expect("tempdir");
        for reference in ["acme/shared", "acme/shared@v1.2.0"] {
            let parent = protocol_in(
                tmp.path(),
                "parent",
                &running("parent", "run_shared", reference),
            );
            let beyond = found_in(&parent, Edition::Managed).expect("the step is found");
            assert_eq!(
                beyond,
                BeyondEdition {
                    step: "run_shared".to_string(),
                    reason: Reason::RegistryProtocol,
                },
                "{reference}"
            );
            assert_eq!(
                sentence(&beyond),
                "Step run_shared runs a Protocol from the registry, which this edition cannot \
                 check before it runs."
            );
            assert!(!beyond.wants_newer());
            // No Brightfield runs it, so the words around the sentence do not name the full
            // edition.
            assert!(!beyond.full_edition_runs_it());
            assert_eq!(beyond.title(), REGISTRY_TITLE);
            for edition in [Edition::Managed, Edition::Full] {
                assert_eq!(beyond.runs_it_for(edition), REGISTRY_REMEDY);
            }
            assert!(!REGISTRY_REMEDY.contains("Studio"));
            assert_eq!(found_in(&parent, Edition::Full), None, "{reference}");
            // As the step is added, with the folder known or not.
            let with = serde_json::json!({ "protocol": reference });
            assert_eq!(
                operator_step("run_shared", "run_protocol@1", &with, Edition::Managed),
                Some(beyond.clone())
            );
            assert_eq!(
                operator_step_in(
                    &parent,
                    "run_shared",
                    "run_protocol@1",
                    &with,
                    Edition::Managed
                ),
                Some(beyond)
            );
            assert_eq!(
                operator_step("run_shared", "run_protocol@1", &with, Edition::Full),
                None
            );
        }
        // Inside a Protocol in a folder, it is named through the step that runs that Protocol.
        let parent = protocol_in(
            tmp.path(),
            "parent",
            &running("parent", "run_middle", "../middle"),
        );
        protocol_in(
            tmp.path(),
            "middle",
            &running("middle", "run_shared", "acme/shared"),
        );
        let beyond = found_in(&parent, Edition::Managed).expect("the step is found");
        assert_eq!(
            sentence(&beyond),
            "Step run_middle runs the Protocol middle, whose step run_shared runs a Protocol from \
             the registry, which this edition cannot check before it runs."
        );
        assert_eq!(beyond.title(), REGISTRY_TITLE);
        assert_eq!(beyond.runs_it_for(Edition::Managed), REGISTRY_REMEDY);
    }

    /// A folder that is there and that the system will not let Brightfield read is not said to
    /// hold no Protocol: the sentence says the read was not allowed and the remedy says how to
    /// allow it. A folder at mode `000` refuses what is inside it, and so does a Protocol file
    /// at mode `000`.
    #[cfg(unix)]
    #[test]
    fn a_folder_the_system_refuses_is_told_apart_from_one_with_no_protocol() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().expect("tempdir");
        let shut = |path: &Path, mode: u32| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
                .expect("the permissions are set");
        };
        let parent = protocol_in(
            tmp.path(),
            "parent",
            &running("parent", "run_shared", "../shared"),
        );
        let shared = protocol_in(
            tmp.path(),
            "shared",
            "name: shared\nengine: duckdb\nsteps:\n  - name: one\n    sql: sql/one.sql\n",
        );
        std::fs::create_dir_all(shared.join("sql")).expect("its folder of steps");
        std::fs::write(
            shared.join("sql/one.sql"),
            "CREATE TABLE one AS SELECT 1 AS n;",
        )
        .expect("its step");
        let file = shared.join(arc::spec::MANIFEST_FILENAME);
        assert_eq!(found_in(&parent, Edition::Managed), None, "it reads");

        for (path, open) in [(&shared, 0o755), (&file, 0o644)] {
            shut(path, 0o000);
            if std::fs::File::open(&file).is_ok() {
                // Whoever runs this reads past permissions, as root does: nothing is refused.
                shut(path, open);
                return;
            }
            let beyond = found_in(&parent, Edition::Managed);
            shut(path, open);
            let beyond = beyond.expect("the step is found");
            let folder = shared.canonicalize().expect("the folder resolves");
            assert_eq!(
                beyond.reason,
                Reason::RefusedProtocol {
                    reference: "../shared".to_string(),
                    folder: folder.clone(),
                }
            );
            assert_eq!(
                sentence(&beyond),
                "Step run_shared runs the Protocol in ../shared, a folder Brightfield was not \
                 allowed to read."
            );
            assert_eq!(beyond.title(), REFUSED_TITLE);
            assert_eq!(
                beyond.runs_it_for(Edition::Managed),
                format!(
                    "Open this Protocol again and allow access to {} when Brightfield asks, or \
                     check the folder's permissions.",
                    folder.display()
                )
            );
            assert!(!beyond.full_edition_runs_it());
            assert!(!beyond.wants_newer());
            assert_eq!(found_in(&parent, Edition::Full), None);
        }
        // Readable again, it holds nothing back.
        assert_eq!(found_in(&parent, Edition::Managed), None);
    }

    /// A folder under one the system will not let Brightfield look inside does not resolve, so
    /// the remedy names it as the step's path reads with its `..` taken out.
    #[cfg(unix)]
    #[test]
    fn a_refused_folder_that_does_not_resolve_is_named_without_its_dots() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().expect("tempdir");
        let parent = protocol_in(
            tmp.path(),
            "parent",
            &running("parent", "run_shared", "../locked/shared"),
        );
        let locked = tmp.path().join("locked");
        protocol_in(
            &locked,
            "shared",
            "name: shared\nengine: duckdb\nsteps: []\n",
        );
        let shut = |mode: u32| {
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(mode))
                .expect("the permissions are set");
        };
        shut(0o000);
        if locked.join("shared").canonicalize().is_ok() {
            // Whoever runs this reads past permissions, as root does, so there is no refusal
            // to read here.
            shut(0o755);
            return;
        }
        let beyond = found_in(&parent, Edition::Managed);
        shut(0o755);
        let folder = parent
            .parent()
            .expect("the folder the Protocols are in")
            .join("locked")
            .join("shared");
        assert_eq!(
            beyond.expect("the step is found").reason,
            Reason::RefusedProtocol {
                reference: "../locked/shared".to_string(),
                folder,
            }
        );
    }

    /// arc reads the other Protocol's folder when the step runs, so a step ahead of it could
    /// write a Protocol there. With nothing to read before the run, the managed edition holds the
    /// step back, and the full edition, which runs each kind of step, does not.
    #[test]
    fn a_folder_that_is_not_there_or_does_not_load_is_beyond_the_managed_edition() {
        let tmp = tempfile::tempdir().expect("tempdir");
        // A folder with no Protocol file, and one whose file is not a Protocol.
        std::fs::create_dir_all(tmp.path().join("empty")).expect("the folder");
        protocol_in(tmp.path(), "broken", "steps: [not, a, protocol\n");
        for reference in ["../missing", "./missing", "../empty", "../broken"] {
            let parent = protocol_in(
                tmp.path(),
                "parent",
                &running("parent", "run_shared", reference),
            );
            let beyond = found_in(&parent, Edition::Managed).expect("the step is found");
            assert_eq!(
                beyond,
                BeyondEdition {
                    step: "run_shared".to_string(),
                    reason: Reason::UnreadProtocol(reference.to_string()),
                },
                "{reference}"
            );
            assert_eq!(
                sentence(&beyond),
                format!(
                    "Step run_shared runs the Protocol in {reference}, where Brightfield found \
                     no Protocol it could read."
                )
            );
            assert_eq!(beyond.title(), UNREAD_TITLE);
            assert_eq!(beyond.runs_it_for(Edition::Managed), UNREAD_REMEDY);
            assert!(!beyond.full_edition_runs_it());
            assert!(!beyond.wants_newer());
            assert_eq!(found_in(&parent, Edition::Full), None, "{reference}");
            // As the step is added with its folder known. Without one, no folder is read.
            let with = serde_json::json!({ "protocol": reference });
            assert_eq!(
                operator_step_in(
                    &parent,
                    "run_shared",
                    "run_protocol@1",
                    &with,
                    Edition::Managed
                ),
                Some(beyond)
            );
            assert_eq!(
                operator_step("run_shared", "run_protocol@1", &with, Edition::Managed),
                None
            );
        }
        // Inside a Protocol in a folder, it is named through the step that runs that Protocol.
        let parent = protocol_in(
            tmp.path(),
            "parent",
            &running("parent", "run_middle", "../middle"),
        );
        protocol_in(
            tmp.path(),
            "middle",
            &running("middle", "run_shared", "./missing"),
        );
        let beyond = found_in(&parent, Edition::Managed).expect("the step is found");
        assert_eq!(
            sentence(&beyond),
            "Step run_middle runs the Protocol middle, whose step run_shared runs the Protocol \
             in ./missing, where Brightfield found no Protocol it could read."
        );
        assert_eq!(beyond.title(), UNREAD_TITLE);
    }

    #[test]
    fn a_reference_arc_refuses_is_left_to_arc() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let parent = protocol_in(
            tmp.path(),
            "parent",
            &running("parent", "run_shared", "../x"),
        );
        for reference in [
            "",
            " ../shared",
            "/abs/shared",
            "../",
            "shared",
            "a/b/c",
            "acme/",
        ] {
            assert_eq!(
                child_beyond(
                    &parent,
                    reference,
                    Edition::Managed,
                    Some(&mut Walk::begun_in(&parent))
                ),
                None,
                "{reference:?}"
            );
        }
        assert_eq!(child_reference(""), None);
        assert_eq!(child_reference(" ../shared"), None);
        assert_eq!(child_reference("/abs/shared"), None);
        assert_eq!(child_reference("../"), None);
        // A bare name is neither a folder's path nor a name in the registry, to arc and to the
        // form alike.
        assert_eq!(child_reference("shared"), None);
        assert_eq!(child_reference("acme/shared@"), None);
        assert_eq!(
            child_reference("../shared"),
            Some(ChildReference::Folder("../shared"))
        );
        assert_eq!(
            child_reference("acme/shared"),
            Some(ChildReference::Registry)
        );
    }

    /// An operator arc does not know is beyond every edition where it is a step of the Protocol
    /// that is open. In a Protocol a step runs it is arc's to refuse when the run starts, and what
    /// the edition cannot run there is still named.
    #[test]
    fn an_operator_arc_does_not_know_in_the_other_protocol_is_left_to_arc() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let parent = protocol_in(
            tmp.path(),
            "parent",
            &running("parent", "run_shared", "../shared"),
        );
        let unknown = "name: newer\nengine: duckdb\nsteps:\n  - name: geocode_places\n    \
                       op: geocode@1\n    with:\n      table: places\n";
        protocol_in(tmp.path(), "shared", unknown);
        for edition in [Edition::Managed, Edition::Full] {
            assert_eq!(found_in(&parent, edition), None, "{edition:?}");
        }
        protocol_in(
            tmp.path(),
            "shared",
            &format!("{unknown}  - name: clean\n    command: uv run clean.py\n"),
        );
        let beyond = found_in(&parent, Edition::Managed).expect("the command step is found");
        assert_eq!(
            beyond.reason,
            child_step("newer", "clean", Reason::CommandStep("uv".into()))
        );
        assert!(!beyond.wants_newer());
        assert_eq!(found_in(&parent, Edition::Full), None);
    }

    #[test]
    fn each_step_that_runs_the_same_protocol_is_named() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let text = format!(
            "{}  - name: run_again\n    op: run_protocol@1\n    with:\n      protocol: ../shared\n",
            running("parent", "run_shared", "../shared")
        );
        let parent = protocol_in(tmp.path(), "parent", &text);
        protocol_in(tmp.path(), "shared", A_COMMAND);
        let manifest = Manifest::from_yaml_str(&text).expect("the Protocol's file parses");
        let every = every_step_beyond(&parent, &manifest, Edition::Managed);
        assert_eq!(
            every
                .iter()
                .map(|found| found.step.as_str())
                .collect::<Vec<_>>(),
            ["run_shared", "run_again"]
        );
        assert_eq!(every[0].reason, every[1].reason);
    }
}
