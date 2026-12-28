//! Engine loading, DuckDB connection setup, source DDL execution, and network policy classification.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use brightfield_spec::analysis::SpecAnalysis;
use brightfield_spec::ast::{Spec, SpecValue};
use brightfield_spec::parse::ParseWarning;
use brightfield_sql::binding::ParamValues;
use brightfield_sql::emit::{emit_sources, SourceKindTag};
use brightfield_sql::lower::SourceFacts;

use crate::error::EngineError;
use crate::extensions::{self, Extensions};
use crate::preagg;
use crate::semantic::{self, TypeSource};

use super::{
    build_mark_index_map, current_setting, open_in_memory_default_user_agent,
    probe_statement_count, Session, SqlCache,
};

/// Result of loading a spec into a session.
pub struct LoadResult {
    /// The active session.
    pub session: Session,
    /// Non-fatal warnings from DDL emission (e.g. unknown CSV extras).
    pub warnings: Vec<ParseWarning>,
}

impl std::fmt::Debug for LoadResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadResult")
            .field("warnings_count", &self.warnings.len())
            .finish()
    }
}

/// How the engine may use the network to acquire DuckDB extensions.
///
/// The data path itself belongs to DuckDB (`httpfs`), so this is the ONLY
/// network question the engine ever has: may a missing extension be
/// downloaded? A spec over local CSV, Parquet or JSON files triggers no
/// extension acquisition under either policy, because the readers are in the
/// binary — CSV is DuckDB core, and Parquet and JSON are linked by this crate's
/// `parquet` and `json` features — so for those the air-gapped promise does not
/// depend on choosing [`NetworkPolicy::Disabled`]. A spatial source (`ST_Read`)
/// is not in that set: its reader is an extension this build does not link, and
/// under [`NetworkPolicy::Auto`] DuckDB autoinstalls it on first use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NetworkPolicy {
    /// Extensions a spec needs may be installed (downloaded) on demand,
    /// then loaded. The default.
    #[default]
    Auto,
    /// Air-gapped: never reach out. `INSTALL` is skipped entirely,
    /// DuckDB's autoinstall/autoload are switched off, and the extension
    /// repository is pointed at an unresolvable path as belt-and-braces —
    /// so no code path can fetch. A previously-cached extension in the
    /// extension directory still loads: a warm machine keeps remote specs
    /// working without the network ever being touched.
    Disabled,
}

/// Options for [`Engine::load_spec_with`]. `Default` matches the
/// behaviour of [`Engine::load_spec`].
#[derive(Debug, Clone, Default)]
pub struct LoadOptions {
    /// Whether missing DuckDB extensions may be downloaded.
    pub network: NetworkPolicy,
    /// Where the session's extensions come from. The default is the DuckDB
    /// this build links ([`Extensions::linked`]).
    ///
    /// With [`Extensions::BuiltIn`] the engine issues no `INSTALL`, whatever
    /// [`LoadOptions::network`] says; automatic install and load are off; the
    /// extension repository cannot resolve; standalone `INSTALL <name>` and
    /// `INSTALL <name> FROM core` of a built-in extension are skipped; and any
    /// other install, `UPDATE EXTENSIONS`, or `LOAD` of a file or an extension
    /// that is not built in is refused before it runs
    /// ([`EngineError::ExtensionRefused`]), as
    /// `managed_refuses_install_and_load_of_anything_else` holds.
    pub extensions: Extensions,
    /// Override DuckDB's extension cache directory (its default is
    /// `~/.duckdb`). This is where `LOAD` looks for already-installed
    /// extensions — pointing it at a bundle directory is the packaging
    /// story, pointing it at an empty directory is the hermetic-test one.
    pub extension_directory: Option<PathBuf>,
    /// Where to get an answer to "what does this column MEAN", as opposed to
    /// "what did DuckDB store it as".
    ///
    /// `None` (the default) leaves every column's
    /// [`crate::ColumnProfile::semantic`] at [`crate::SemanticType::NotAsked`]: nobody
    /// looked, and nothing about the column's meaning is claimed.
    /// [`semantic::TypeSourceSpec::Bundle`] is loaded from its directory alone with no
    /// network at any point — see [`semantic::FinetypeBundle::open`], which
    /// refuses a bundle it cannot prove works rather than reporting every
    /// column as unlabelled.
    ///
    /// A source that fails to open is remembered
    /// ([`Session::type_source_error`]) and printed, never a failed load: a
    /// dashboard renders the same with or without a type source, and losing
    /// the whole session over an optional one would be absurd.
    ///
    /// # What a native source costs the session
    ///
    /// Loading a FineType bundle needs `allow_unsigned_extensions` on the
    /// connection: an extension built anywhere but DuckDB's own community
    /// pipeline carries 256 zero bytes where a signature would go. That flag is
    /// not bundle-specific — it turns signature checking off for EVERYTHING
    /// that connection loads.
    ///
    /// So a source declaring
    /// [`semantic::OpenTypeSource::needs_unsigned_extensions`] costs the
    /// session the two acquisition routes this engine can travel: autoinstall
    /// is off, and the extension repository is a path that cannot resolve, so
    /// the bare `INSTALL <name>` the engine issues for `httpfs`, `spatial` and
    /// `ducklake` fails — the per-source failure those already report.
    ///
    /// It is a bound on what this engine does, NOT a sandbox. Measured on a
    /// connection carrying exactly these settings: `INSTALL spatial` fails,
    /// and `INSTALL spatial FROM core` succeeds and writes the extension to
    /// disk. An explicit `FROM <repo>` names its own repository and neither
    /// setting gates it. No code path here issues one; anyone adding a
    /// `FROM`-qualified `INSTALL` is stepping outside this bound.
    ///
    /// A source that loads nothing native — the default — declares `false` and
    /// costs the session nothing.
    ///
    /// # It is the session's cost, not the application's
    ///
    /// The bound reaches the one connection this field relaxes, and no other.
    /// A packaged build with a FineType bundle beside it still downloads
    /// `spatial` from DuckDB's repository when it composes a spec that needs
    /// it, and that is intended: a composition session is loaded without a
    /// type source, so signature checking is on for it and an extension it
    /// installs is checked before it loads. (A Protocol's run is further off
    /// still: `arc` runs its steps in a DuckDB CLI process of their own.) Only
    /// the loads that ask a column what it means carry the bundle: the column
    /// profile behind a data file's or a table's grid.
    ///
    /// Shutting acquisition app-wide would be the wrong reading twice over.
    /// The full edition may load any DuckDB extension, so a spec using
    /// `spatial` there must still draw; and the managed edition already
    /// acquires nothing on any connection through [`Extensions::BuiltIn`]: it
    /// skips an install of a built-in extension and refuses any other, as
    /// `built_in_sessions_skip_core_installs_of_built_ins_and_refuse_others`
    /// and `managed_refuses_install_and_load_of_anything_else` hold, so it
    /// needs no help from this field. Giving a composition session the
    /// bundle would only make `INSTALL spatial` fail on it.
    pub type_source: Option<semantic::TypeSourceSpec>,
    /// Labels already settled, column name to label: one an analyst accepted,
    /// or one a cast copy was made from.
    ///
    /// The names are bare column names, not keyed by source: a label here
    /// applies to a column of that name in every source the session loads.
    /// A flat open loads one source, so there it labels that source alone.
    ///
    /// A column named here is not asked of [`LoadOptions::type_source`]: the
    /// profile issues no typing term for it, and its
    /// [`crate::ColumnProfile::semantic`] is [`crate::SemanticType::Labelled`] with this
    /// label and [`crate::ValueCheck::Given`]. That holds with no type source at
    /// all, since a given label needs no classifier. A name that is not a
    /// column of a source is ignored for that source.
    pub given_labels: BTreeMap<String, String>,
    /// The folders this session may read, with every other file, the
    /// network and extension loading closed to it: how a Protocol nobody has
    /// trusted is drawn, from the results it carries. `None`, the default,
    /// leaves DuckDB's access as it is.
    ///
    /// Set before any source is bound, as DuckDB's `allowed_directories`
    /// with `enable_external_access` off, and autoload, autoinstall and the
    /// extension repository closed as [`NetworkPolicy::Disabled`] closes them.
    /// DuckDB refuses to turn external access back on, or to change the
    /// folders, once access is off, so a statement the session runs later
    /// cannot widen it. The configuration is not locked beyond that, since
    /// the session narrows its memory settings for a copy and puts them back.
    pub confined_to: Option<Vec<PathBuf>>,
}

impl LoadOptions {
    /// [`LoadOptions::default`], plus the FineType bundle a packaged build
    /// carries beside its own executable.
    ///
    /// The lookup — [`semantic::bundle_beside`] — is resolved once per process
    /// and returns `None` for a build packaged without a bundle and for a
    /// `cargo run` out of `target/`, both of which then behave exactly as
    /// [`LoadOptions::default`]. This is the only place the application decides
    /// WHERE its type source lives; everything else takes a directory.
    ///
    /// The network policy is left at the default. What a bundle costs the
    /// session is described on [`LoadOptions::type_source`] and applied by the
    /// engine, so a caller cannot get it wrong by forgetting a second field.
    /// That cost falls on a session loaded with these options and on no other
    /// session the application opens.
    #[must_use]
    pub fn packaged() -> Self {
        static BUNDLE: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
        let dir = BUNDLE.get_or_init(|| {
            std::env::current_exe()
                .ok()
                .as_deref()
                .and_then(semantic::bundle_beside)
        });
        LoadOptions {
            type_source: dir.clone().map(semantic::TypeSourceSpec::Bundle),
            ..LoadOptions::default()
        }
    }
}

/// Factory for creating [`Session`] objects. Stateless.
pub struct Engine;

impl Engine {
    /// Create a new engine instance.
    pub fn new() -> Self {
        Engine
    }

    /// Load a spec into a new session with default [`LoadOptions`].
    ///
    /// Opens an in-memory DuckDB connection, executes all source DDL from
    /// `emit_sources()`, and builds the mark-index map for reactive updates.
    pub fn load_spec(
        &self,
        spec: Spec,
        analysis: SpecAnalysis,
        base_dir: Option<&Path>,
    ) -> Result<LoadResult, EngineError> {
        self.load_spec_with(spec, analysis, base_dir, &LoadOptions::default())
    }

    /// [`Engine::load_spec`], with explicit [`LoadOptions`] — the seam the
    /// air-gapped tests and any packaged extension directory go through.
    pub fn load_spec_with(
        &self,
        spec: Spec,
        analysis: SpecAnalysis,
        base_dir: Option<&Path>,
        options: &LoadOptions,
    ) -> Result<LoadResult, EngineError> {
        // `allow_unsigned_extensions` is a DATABASE-creation flag, so the
        // decision has to be made here, before anything else.
        //
        // WHAT IT ACTUALLY DOES, because the narrow-sounding version of this
        // sentence is wrong: it turns signature checking off for everything
        // this connection loads, not just for the bundle. A FineType extension
        // built anywhere but DuckDB's own community pipeline carries 256 zero
        // bytes where a signature would go, so `LOAD` refuses it without the
        // flag — and with the flag, this connection would equally load an
        // unsigned extension `INSTALL`ed from a repository over the network.
        //
        // So it comes with a restriction, applied below: on a connection with
        // signatures relaxed, the acquisition routes this engine travels are
        // shut. See `LoadOptions::type_source` for what that covers and the
        // measured form of `INSTALL` it does not.
        //
        // Asked of the SPEC, not of "a type source exists": a source that loads
        // nothing native needs no relaxation and pays no restriction.
        let relax_signatures = options
            .type_source
            .as_ref()
            .is_some_and(|spec| spec.needs_unsigned_extensions_for(options.extensions));
        let config = if relax_signatures {
            duckdb::Config::default()
                .allow_unsigned_extensions()
                .map_err(|e| EngineError::ConnectionFailed { cause: e })?
        } else {
            duckdb::Config::default()
        };
        let conn = open_in_memory_default_user_agent(config)
            .map_err(|e| EngineError::ConnectionFailed { cause: e })?;

        // Where DuckDB is allowed to put what will not fit in memory, chosen
        // rather than inherited. An in-memory database defaults
        // `temp_directory` to `.tmp` RESOLVED AGAINST THE PROCESS'S WORKING
        // DIRECTORY, so a spill during a sort or a copy writes a directory
        // into whatever folder the app happened to be launched from — which
        // for a desktop app opening someone's data file is their folder, not
        // ours. The system temp directory is where that belongs.
        //
        // It has to be here, before any statement runs: measured on this
        // build's DuckDB, `SET temp_directory` after the current one has been
        // used fails with "Cannot switch temporary directory", so there is no
        // later point at which this decision can still be made.
        //
        // A failure to set it is not a reason to refuse the spec — the old
        // behaviour is the fallback, and it is where this build was until now.
        //
        // A confined session spills into a folder of its own inside the first
        // folder it may read, or not at all: DuckDB lets a session read its
        // temporary directory whatever `enable_external_access` says, so the
        // system temp directory would open every file in it to the session
        // (`restricted_drawing_reads_only_shipped_results`).
        let temp_directory = match &options.confined_to {
            Some(allowed) => allowed
                .first()
                .map(|dir| dir.join(".spill"))
                .unwrap_or_default(),
            None => std::env::temp_dir(),
        };
        let quoted_temp = temp_directory.to_string_lossy().replace('\'', "''");
        if let Err(e) = conn.execute_batch(&format!("SET temp_directory='{quoted_temp}';")) {
            eprintln!("warning: DuckDB kept its default temporary directory: {e}");
        }

        // What the memory settings were before anything of ours touched them.
        // `Session::materialise_source` narrows both for the duration of one
        // copy and puts these back; see the field for why they are read here,
        // once, rather than at the moment of restoring.
        let copy_budget_baseline = current_setting(&conn, "memory_limit")
            .zip(current_setting(&conn, "max_temp_directory_size"));

        let emit_output =
            emit_sources(&spec, base_dir).map_err(|e| EngineError::EmitFailed { cause: e })?;

        // Apply extension-acquisition settings BEFORE any INSTALL/LOAD (or
        // any DDL that could autoload): these are global settings DuckDB
        // honours from the moment they are set, and they are the whole
        // mechanism behind NetworkPolicy::Disabled.
        if let Some(dir) = &options.extension_directory {
            let quoted = dir.to_string_lossy().replace('\'', "''");
            conn.execute_batch(&format!("SET extension_directory='{quoted}';"))
                .map_err(|e| EngineError::ConnectionFailed { cause: e })?;
        }
        if options.extensions == Extensions::BuiltIn {
            // The extensions are in the library, so nothing is acquired: no
            // automatic install or load, and a repository that cannot resolve.
            // Explicit statements are refused by the DDL loop below, since no
            // DuckDB setting short of `enable_external_access` stops
            // `INSTALL <name> FROM core` or a `LOAD` of a signed file by path.
            conn.execute_batch(
                "SET autoinstall_known_extensions=false; \
                 SET autoload_known_extensions=false; \
                 SET custom_extension_repository='/dev/null/brightfield-no-network';",
            )
            .map_err(|e| EngineError::ConnectionFailed { cause: e })?;
        }
        if options.network == NetworkPolicy::Disabled {
            // autoinstall/autoload off: no query-time fetch. The repository
            // override is defence-in-depth — a path through the null device
            // cannot resolve, so even a code path that still tried to
            // install would fail locally instead of reaching out.
            conn.execute_batch(
                "SET autoinstall_known_extensions=false; \
                 SET autoload_known_extensions=false; \
                 SET custom_extension_repository='/dev/null/brightfield-no-network';",
            )
            .map_err(|e| EngineError::ConnectionFailed { cause: e })?;
        }
        if let Some(allowed) = &options.confined_to {
            // Each written as a folder, with its trailing separator.
            let folders = allowed
                .iter()
                .map(|dir| {
                    let mut text = dir.to_string_lossy().into_owned();
                    if !text.ends_with(std::path::MAIN_SEPARATOR) {
                        text.push(std::path::MAIN_SEPARATOR);
                    }
                    format!("'{}'", text.replace('\'', "''"))
                })
                .collect::<Vec<_>>()
                .join(", ");
            conn.execute_batch(&format!(
                "SET autoinstall_known_extensions=false; \
                 SET autoload_known_extensions=false; \
                 SET custom_extension_repository='/dev/null/brightfield-no-network'; \
                 SET allowed_directories=[{folders}]; \
                 SET enable_external_access=false;"
            ))
            .map_err(|e| EngineError::ConnectionFailed { cause: e })?;
        }
        if relax_signatures {
            // The bound on the relaxation above. Signature checking is off for
            // this connection, so nothing may be ACQUIRED onto it: no
            // autoinstall, and a repository path through the null device that
            // cannot resolve, so a code path that still tried would fail
            // locally rather than reach out.
            //
            // `autoload_known_extensions` is deliberately NOT touched, and the
            // difference matters: it is how DuckDB resolves `read_parquet`, so
            // a session with it off cannot open a Parquet file. An earlier form
            // of this restriction switched it off and did exactly that. What
            // holds it now is
            // `a_native_type_source_costs_the_session_acquisition_but_not_autoload`,
            // which reads the setting off a live session — NOT the data_file
            // suite, which has no bundle beside its test binary and so never
            // reaches this branch.
            //
            // THE READER IS LINKED IN, so nothing here needs acquiring for a
            // Parquet: the engine's `duckdb` dependency declares the `parquet`
            // feature, and has since 6c692b7. So a relaxed connection under a `HOME` with no
            // `~/.duckdb`, autoinstall off and the repository unresolvable,
            // still opens a Parquet. Before that commit it did not: the reader
            // was an extension DuckDB downloaded on first use, and this
            // connection could only find one the machine had already cached.
            //
            // The packaged binary's `--check-type-source` is what holds this:
            // its sealed run opens a Parquet through `data_file::open` with the
            // bundle beside it, under an empty `HOME`, and refuses the artefact
            // if that open fails or leaves an extension cache behind.
            conn.execute_batch(
                "SET autoinstall_known_extensions=false; \
                 SET custom_extension_repository='/dev/null/brightfield-no-network';",
            )
            .map_err(|e| EngineError::ConnectionFailed { cause: e })?;
        }

        // The type source, if one was configured. It comes up here — after the
        // no-network settings above, so a bundle load can only ever read the
        // directory it was given — and its failure is remembered rather than
        // raised: a spec renders identically with or without one.
        let mut type_source: Option<Box<dyn TypeSource>> = None;
        let mut type_source_error: Option<String> = None;
        if let Some(spec) = &options.type_source {
            // AUTOLOAD IS OFF FOR THE DURATION OF THIS ONE CALL, AND PUT BACK
            // AFTER IT. The scope is the whole point and it is narrow on
            // purpose.
            //
            // What goes wrong without it: bringing a native type source up
            // runs the extension's own registration code, and a macro
            // registered there may mention an extension this build does not
            // link. DuckDB answers that by autoloading it — through the
            // repository this engine has just pointed at `/dev/null`, so it
            // can only succeed for an extension the machine already had. On a
            // machine that does not have it, DuckDB raises, and it raises
            // inside the extension's `#[no_mangle]` registration frame, where
            // there is no unwinding to catch. FineType's macro mentions
            // `json`, and a build that did not link `json` was measured on a
            // cold `HOME`: `SIGABRT` out of
            // `ExtensionHelper::LoadExternalExtension`, taking the process
            // with it rather than returning the `Err` this match handles. This
            // crate links `json` now, so that macro needs no autoload; the
            // switch stays for any other extension a type source may mention.
            //
            // So the failure mode is not "the type source did not come up",
            // which this function is built to survive — it is the whole
            // application dying on its first open. Switching autoload off
            // across the call turns a registration that cannot succeed into
            // one that does not try.
            //
            // NOT for the session, which is the difference from
            // `NetworkPolicy::Disabled` and from the restriction above.
            // Autoload is how DuckDB resolves `read_parquet`, so a session with
            // it off cannot open a Parquet file: measured with this scoped to
            // the session instead, `Table Function with name "read_parquet" is
            // not in the catalog, but it exists in the parquet extension`, on a
            // machine whose cache HAS parquet. That is
            // what `a_native_type_source_costs_the_session_acquisition_but_not_autoload`
            // holds by reading the setting back off the finished session, and
            // what `a_chosen_parquet_opens_on_the_same_path` in
            // `crates/brightfield-shell/tests/data_file.rs` holds by opening
            // one.
            let restore = current_setting(&conn, "autoload_known_extensions");
            if let Err(e) = conn.execute_batch("SET autoload_known_extensions=false;") {
                eprintln!("warning: autoload could not be switched off for the type source: {e}");
            }
            let opened = spec.open_for(&conn, options.extensions);
            if let Some(previous) = restore {
                if let Err(e) =
                    conn.execute_batch(&format!("SET autoload_known_extensions={previous};"))
                {
                    eprintln!("warning: autoload could not be put back to {previous}: {e}");
                }
            }
            match opened {
                Ok(source) => type_source = Some(source),
                Err(e) => {
                    eprintln!("warning: no semantic type source — {e}");
                    type_source_error = Some(e);
                }
            }
        }

        // Load the DuckDB `spatial` extension once at bootstrap, BEFORE the DDL
        // loop, so a `type: spatial` `ST_Read` view (the geo mark's live corpus
        // path) can execute, and so can a query or a `select` that calls a
        // spatial function. Gated to specs that ACTUALLY have a spatial source
        // or ask for the extension under `config:`, so a non-geo dashboard
        // never pays the load + first-run
        // network autoinstall it wouldn't use. The bundled duckdb does not
        // statically link spatial — it autoinstalls from the network on LOAD,
        // which needs connectivity, so a failure here is NON-FATAL and merely
        // logged: an inline-only (no-spatial) session — including the hermetic
        // inline-GeoJSON geo example — still loads and runs offline. Only a spec
        // that uses a spatial source then fails, at its own `ST_Read` DDL.
        let needs_spatial = asks_for_spatial(&spec)
            || emit_output
                .statements
                .iter()
                .any(|s| s.source_kind == SourceKindTag::Spatial);
        if needs_spatial {
            if let Err(e) = conn.execute_batch(match (options.extensions, options.network) {
                // Compiled in and already loaded.
                (Extensions::BuiltIn, _) => "",
                (Extensions::Installable, NetworkPolicy::Auto) => "INSTALL spatial; LOAD spatial;",
                // Air-gapped: LOAD only — from the local extension cache,
                // never the network.
                (Extensions::Installable, NetworkPolicy::Disabled) => "LOAD spatial;",
            }) {
                eprintln!(
                    "warning: DuckDB spatial extension unavailable (autoinstall \
                     needs the network); `type: spatial` / ST_Read sources will \
                     fail, but inline data still works: {e}"
                );
            }
        }

        // Remote data arrives through DuckDB's `httpfs`, and a DuckLake
        // catalog attaches through `ducklake` — no Rust HTTP client, no TLS
        // crate, no async runtime. Same bootstrap contract as spatial:
        // gated to specs that ACTUALLY declare such a source, so a local
        // spec never pays a load or touches the network, and the app never
        // needs the network to start. A load failure here is remembered,
        // not fatal: the affected sources are DISABLED with an error that
        // names the network as the cause (see the DDL loop below), because
        // rendering nothing-with-a-reason beats rendering
        // plausible-and-wrong local data.
        let needs_httpfs = emit_output
            .statements
            .iter()
            .any(|s| s.remote_location.is_some());
        let needs_ducklake = emit_output
            .statements
            .iter()
            .any(|s| s.source_kind == SourceKindTag::DuckLake);
        // Per-extension, so blame is precise: a source's error names only
        // the extension(s) THAT SOURCE needs, and a source whose extension
        // DID load proceeds even when the other one failed.
        let mut failed_extensions: Vec<(&str, String)> = Vec::new();
        for (needed, ext) in [(needs_httpfs, "httpfs"), (needs_ducklake, "ducklake")] {
            if !needed {
                continue;
            }
            let batch = match (options.extensions, options.network) {
                // Compiled in and already loaded.
                (Extensions::BuiltIn, _) => continue,
                (Extensions::Installable, NetworkPolicy::Auto) => {
                    format!("INSTALL {ext}; LOAD {ext};")
                }
                (Extensions::Installable, NetworkPolicy::Disabled) => format!("LOAD {ext};"),
            };
            if let Err(e) = conn.execute_batch(&batch) {
                failed_extensions.push((
                    ext,
                    format!(
                        "DuckDB '{ext}' extension unavailable (installing it \
                         needs the network): {e}"
                    ),
                ));
            }
        }

        // NON-GOAL (deliberate, this version): per-source graceful degradation
        // of the load. Every statement below is fatal to the WHOLE load — the
        // first source whose DDL fails returns `Err`, and no dashboard is
        // produced, even if other sources would have loaded cleanly. A "mixed"
        // spec (one unreachable remote source beside several good local ones)
        // therefore fails outright rather than rendering the marks it could.
        //
        // Degrading per-mark instead — build a view→mark dependency map, drop
        // only the sources that failed, and let the surviving marks render
        // (the compose path in `brightfield-shell::pipeline::compose_from_results`
        // already tolerates a `None` batch per mark) — is NOT attempted here,
        // for three reasons:
        //
        //   1. The map is not clean. A `query:` source is itself a view that
        //      may select from other sources, so source failure propagates
        //      through a dependency DAG, not a flat source→mark table; a mark's
        //      query can also join several sources at once. Attributing a
        //      failure to "the marks it takes down" requires transitive
        //      analysis this seam does not have.
        //   2. It is a contract change, not a local fix. `load_spec_with`
        //      returns `Result<LoadResult, EngineError>`; partial success needs
        //      a richer return type and ripples through every caller (the
        //      coordinator, the shell, the capture tiers) and their tests.
        //   3. It reverses a considered product stance. Failing with a NAMED
        //      cause (the `RemoteDisabled` / `RemoteSourceFailed` / `DdlFailed`
        //      variants below) is preferred over a silently partial dashboard:
        //      "nothing, with a reason" beats "most of it, and you can't tell
        //      what's missing." A single-source spec whose one source fails
        //      would degrade to a blank canvas with no error at all.
        //
        // Changing this belongs behind a product decision about how a partial
        // dashboard surfaces its gaps, not an incidental engine edit. Until
        // then, whole-load fail-fast with a precise error is the contract.
        for ddl in &emit_output.statements {
            // Which extensions THIS source needs: a remote `ducklake:` URI
            // needs both (`ducklake` for the attach, `httpfs` for the
            // fetch); a local `.ducklake` catalog only `ducklake`; a plain
            // http(s) file only `httpfs`.
            let is_ducklake = ddl.source_kind == SourceKindTag::DuckLake;
            let needs: &[&str] = match (is_ducklake, ddl.remote_location.is_some()) {
                (true, true) => &["ducklake", "httpfs"],
                (true, false) => &["ducklake"],
                (false, true) => &["httpfs"],
                (false, false) => &[],
            };
            let blocking: Vec<&(&str, String)> = failed_extensions
                .iter()
                .filter(|(ext, _)| needs.contains(ext))
                .collect();
            if let Some((first_ext, _)) = blocking.first() {
                let reason = blocking
                    .iter()
                    .map(|(_, r)| r.as_str())
                    .collect::<Vec<_>>()
                    .join("; ");
                return Err(match &ddl.remote_location {
                    Some(location) => EngineError::RemoteDisabled {
                        source_name: ddl.view_name.clone(),
                        location: location.clone(),
                        reason,
                    },
                    // A LOCAL `ducklake:` catalog with the extension
                    // unavailable: the data needs no network — say so, and
                    // name the attach target from its own DDL (the first
                    // quoted literal).
                    None => EngineError::ExtensionUnavailable {
                        source_name: ddl.view_name.clone(),
                        location: ddl
                            .sql
                            .split('\'')
                            .nth(1)
                            .map(str::to_string)
                            .unwrap_or_else(|| ddl.view_name.clone()),
                        extension: (*first_ext).to_string(),
                        reason,
                    },
                });
            }
            let sql_to_run = if options.extensions == Extensions::BuiltIn {
                if let Some(statement) = extensions::refused_when_built_in(&ddl.sql) {
                    return Err(EngineError::ExtensionRefused {
                        source_name: ddl.view_name.clone(),
                        refusal: statement.refusal(),
                    });
                }
                let sql = extensions::skip_built_in_installs(&ddl.sql);
                // Each source's DDL is emitted as one statement, a `CREATE
                // VIEW` or an `ATTACH`, so a second one is the spec's text
                // reaching past it: SQL after a query source's query, or after
                // a file source's `select:` or `where:` (a source name is
                // quoted, so it cannot). It could turn automatic install
                // back on with a `SET` before a reader that is not built in.
                // Built-in core `INSTALL` statements were blanked out above, so
                // a source carrying one still reads as one statement here and
                // is not sent to DuckDB's disabled installer
                // (`managed_refuses_install_and_load_of_anything_else`).
                // DuckDB's own parser counts them, so no quoting hides one; a
                // text that does not parse fails below, in DuckDB's words.
                if let Ok(count) = probe_statement_count(&sql, "source") {
                    if count > 1 {
                        return Err(EngineError::ExtensionRefused {
                            source_name: ddl.view_name.clone(),
                            refusal: extensions::ONE_STATEMENT.to_string(),
                        });
                    }
                }
                sql
            } else {
                std::borrow::Cow::Borrowed(ddl.sql.as_str())
            };
            if let Err(e) = conn.execute_batch(&sql_to_run) {
                // A misspelt column in `select:` or `where:` is the file's to
                // fix, however far away the data is, so it keeps DuckDB's words.
                let reached = ddl
                    .remote_location
                    .as_ref()
                    .filter(|_| !error_is_query_shaped(&e));
                return Err(match reached {
                    // The DDL that failed reaches over the network: say so,
                    // by name, rather than leaving a bare SQL error that
                    // reads like a local-data problem.
                    Some(location) => EngineError::RemoteSourceFailed {
                        source_name: ddl.view_name.clone(),
                        location: location.clone(),
                        cause: e,
                    },
                    // Author-written `query:` SQL is deliberately never
                    // classified remote at emission (a URL-shaped string
                    // literal must not gate extension loading or fail-fast
                    // a working spec) — but when such a DDL actually FAILS,
                    // with a network-shaped error, over SQL that embeds an
                    // http(s) URL, the error still names the network and
                    // the location rather than reading like a local-data
                    // problem.
                    None => {
                        match embedded_http_url(&ddl.sql).filter(|_| error_is_network_shaped(&e)) {
                            Some(location) => EngineError::RemoteSourceFailed {
                                source_name: ddl.view_name.clone(),
                                location,
                                cause: e,
                            },
                            None => EngineError::DdlFailed {
                                source_name: ddl.view_name.clone(),
                                sql: ddl.sql.clone(),
                                cause: e,
                            },
                        }
                    }
                });
            }
        }

        let mark_index_map = build_mark_index_map(&spec);

        // Initialise param_state from spec.params defaults. Only scalar
        // Value params are populated; Selection params are omitted (they
        // enter param_state on first propagate_param call).
        let mut param_state = ParamValues::new();
        for (name, node) in &spec.params {
            if let brightfield_spec::ast::ParamNode::Value(v) = node {
                param_state.insert(name.clone(), v.clone());
            }
        }

        // Remember which source views are remote-backed: a remote view
        // re-fetches over the network on EVERY query, so its failures can
        // be network failures long after a successful load (a mid-session
        // drop) — the execute paths use this to keep naming the network.
        let remote_sources: HashMap<String, String> = emit_output
            .statements
            .iter()
            .filter_map(|s| {
                s.remote_location
                    .clone()
                    .map(|loc| (s.view_name.clone(), loc))
            })
            .collect();

        let mut session = Session {
            conn,
            spec,
            analysis,
            mark_index_map,
            cache: HashMap::new(),
            sql_cache: SqlCache::default(),
            ddl_warnings: emit_output.warnings.clone(),
            param_state,
            selection_state: HashMap::new(),
            contributions: Vec::new(),
            preagg: preagg::PreAgg::default(),
            data_fingerprint: None,
            remote_sources,
            sample: None,
            nav_extents: HashMap::new(),
            facts_cache: HashMap::new(),
            bar_sums: std::cell::RefCell::default(),
            axis_kinds: std::cell::RefCell::default(),
            column_min_max_cache: std::cell::RefCell::default(),
            type_source,
            type_source_error,
            given_labels: options.given_labels.clone(),
            scan_tally: RefCell::new(None),
            copy_budget_baseline,
            hidden_columns: BTreeSet::new(),
            stored_row_order: false,
            materialised_plain: BTreeSet::new(),
            source_facts: SourceFacts::default(),
            last_mark_query_ms: Vec::new(),
            extensions: options.extensions,
            // The install runs on a connection of its own, which none of the
            // limits set on this one reach. So it is asked here: not for a
            // session closed to the network or confined to folders, and not
            // for one that would load what it fetched unsigned.
            may_install: options.network == NetworkPolicy::Auto
                && options.confined_to.is_none()
                && !relax_signatures,
            transform_extensions: BTreeMap::new(),
        };
        session.load_transform_extensions();
        session.read_source_facts();

        Ok(LoadResult {
            session,
            warnings: emit_output.warnings,
        })
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

/// Does a DuckDB failure read as a NETWORK-side failure — an httpfs
/// IO/HTTP error, a connection problem, a timeout, an unresolvable host, a
/// TLS failure, or the httpfs extension itself missing — rather than a
/// query-shape one (binder / parser / conversion errors)?
///
/// Used only to pick the more precise error variant for SQL that reads a
/// remote location, and only in the fail-safe direction: a miss falls back
/// to the generic error with the cause intact, never the other way round.
pub(super) fn error_is_network_shaped(cause: &duckdb::Error) -> bool {
    if error_is_query_shaped(cause) {
        return false;
    }
    let msg = cause.to_string();
    [
        "HTTP",
        "http", // also matches a quoted failing URL, and "httpfs"
        "Connection",
        "connection",
        "timed out",
        "Timeout",
        "timeout",
        "resolve",
        "SSL",
        "TLS",
    ]
    .iter()
    .any(|needle| msg.contains(needle))
}

/// Did DuckDB refuse the SQL itself, because it does not parse or names a
/// column that is not there? Read from the start of the message, since the
/// rest quotes the SQL, which can hold a URL.
fn error_is_query_shaped(cause: &duckdb::Error) -> bool {
    let msg = cause.to_string();
    ["Binder Error", "Parser Error"]
        .iter()
        .any(|kind| msg.starts_with(kind))
}

/// The first `http://` / `https://` URL embedded in a SQL string, if any.
///
/// Author-written `query:` sources are deliberately NOT classified remote
/// at emission (a URL-shaped string literal must not gate extension
/// loading or fail-fast a working spec) — but when such SQL actually fails
/// with a network-shaped error, the error message names this location.
fn embedded_http_url(sql: &str) -> Option<String> {
    let start = match (sql.find("http://"), sql.find("https://")) {
        (Some(a), Some(b)) => a.min(b),
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => return None,
    };
    let url: String = sql[start..]
        .chars()
        .take_while(|c| !c.is_whitespace() && !matches!(c, '\'' | '"' | ')' | ';' | ','))
        .collect();
    Some(url)
}

/// Whether the file's `config:` names DuckDB's `spatial` extension, alone or in
/// a list. No other name is acted on: a chart file from elsewhere should not
/// choose what is downloaded.
fn asks_for_spatial(spec: &Spec) -> bool {
    let spatial = |v: &SpecValue| matches!(v, SpecValue::String(s) if s == "spatial");
    match spec.config.0.get("extensions") {
        Some(SpecValue::Array(names)) => names.iter().any(spatial),
        Some(name) => spatial(name),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{parse_and_analyse, temp_fixture_path};
    use duckdb::arrow::record_batch::RecordBatch;

    // --- Engine::new() and load_spec ---

    #[test]
    fn a_file_asks_for_spatial_by_name() {
        for (config, asks) in [
            ("{ extensions: spatial }", true),
            ("{ extensions: [icu, spatial] }", true),
            ("{ extensions: [icu] }", false),
            ("{ extensions: icu }", false),
            ("{}", false),
        ] {
            let (spec, _) = parse_and_analyse(&format!("config: {config}\ndata: {{}}\n"));
            assert_eq!(asks_for_spatial(&spec), asks, "{config}");
        }
    }

    #[test]
    fn load_spec_with_inline_data() {
        let yaml = r#"
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let result = engine.load_spec(spec, analysis, None);
        assert!(result.is_ok(), "load_spec failed: {:?}", result.err());
        let load = result.unwrap();

        // Verify the view is queryable.
        let mut stmt = load.session.conn.prepare("SELECT * FROM t").unwrap();
        let rows: Vec<RecordBatch> = stmt.query_arrow(duckdb::params![]).unwrap().collect();
        assert!(!rows.is_empty(), "expected rows from inline data");
    }

    /// an inline-GeoJSON geo spec loads and
    /// executes with NO spatial extension / network — the `LOAD spatial` attempt
    /// at bootstrap is non-fatal, and the inline VARCHAR `geom` column passes
    /// through the GeoLowerer UNWRAPPED (no `ST_AsGeoJSON`), coming back as the
    /// GeoJSON text the renderer parses. This is the hermetic path the inline
    /// example baselines on.
    #[test]
    fn inline_geojson_executes_offline_unwrapped() {
        let yaml = r#"
data:
  areas:
    - { id: a, geom: '{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,0]]]}' }
    - { id: b, geom: '{"type":"Polygon","coordinates":[[[1,1],[2,1],[2,2],[1,1]]]}' }
plot:
  - mark: geo
    data: { from: areas }
    fill: id
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine
            .load_spec(spec, analysis, None)
            .expect("inline geo spec loads offline")
            .session;
        let batches = session.execute_mark(0).expect("geo mark executes");
        let total: usize = batches.iter().map(|b| b.num_rows()).sum();
        assert_eq!(total, 2, "two inline features");
        // The geom column round-trips as VARCHAR GeoJSON text — NOT ST_AsGeoJSON'd
        // (that would need the spatial extension and error on a VARCHAR).
        let geom = batches[0]
            .column_by_name("geom")
            .expect("geom column present");
        let geoms = geom
            .as_any()
            .downcast_ref::<duckdb::arrow::array::StringArray>()
            .expect("geom is VARCHAR (unwrapped)");
        assert!(
            geoms.value(0).contains("Polygon"),
            "geom holds GeoJSON text: {}",
            geoms.value(0)
        );
    }

    // --- DDL failure produces structured error ---
    #[test]
    fn ddl_failed_nonexistent_parquet() {
        let yaml = r#"
data:
  flights: { file: /nonexistent/path/flights.parquet }
plot:
  - mark: dot
    data: { from: flights }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let result = engine.load_spec(spec, analysis, None);
        assert!(result.is_err());
        match result.unwrap_err() {
            EngineError::DdlFailed {
                source_name,
                sql,
                cause: _,
            } => {
                assert_eq!(source_name, "flights");
                assert!(
                    sql.contains("read_parquet"),
                    "sql should reference parquet: {sql}"
                );
            }
            other => panic!("expected DdlFailed, got: {other:?}"),
        }
    }

    // --- Remote data through httpfs, and the graceful-offline story ---

    /// A fresh empty directory to stand in for DuckDB's extension cache:
    /// nothing is installed there, so under [`NetworkPolicy::Disabled`]
    /// no extension can load AND none can be fetched — a true air-gap,
    /// even on a dev machine whose real `~/.duckdb` has a warm cache.
    fn empty_extension_dir(suffix: &str) -> std::path::PathBuf {
        let dir = temp_fixture_path(&format!("extdir_{suffix}"));
        std::fs::create_dir_all(&dir).expect("create empty extension dir");
        dir
    }

    /// THE AIR-GAPPED PROMISE, proven with the network path UNAVAILABLE
    /// rather than merely unused: with an empty extension directory and
    /// `NetworkPolicy::Disabled` (no INSTALL, autoinstall/autoload off,
    /// extension repository unresolvable), a local spec over inline rows
    /// AND a local CSV file loads, executes every mark, and returns rows.
    /// The companion test below proves the same environment really does
    /// forbid the network path — so this pass is not vacuous.
    #[test]
    fn airgapped_local_spec_loads_and_executes() {
        let csv_path = temp_fixture_path("airgap.csv");
        std::fs::write(&csv_path, "origin,delay\nSEA,14\nLAX,-3\n").unwrap();
        let ext_dir = empty_extension_dir("airgap_local");

        let yaml = format!(
            r#"
data:
  inline:
    - {{ x: 1, y: 10 }}
    - {{ x: 2, y: 20 }}
  flights: {{ file: {} }}
plot:
  - mark: dot
    data: {{ from: inline }}
  - mark: dot
    data: {{ from: flights }}
"#,
            csv_path.display()
        );
        let (spec, analysis) = parse_and_analyse(&yaml);
        let options = LoadOptions {
            network: NetworkPolicy::Disabled,
            extension_directory: Some(ext_dir.clone()),
            type_source: None,
            ..LoadOptions::default()
        };
        let mut session = Engine::new()
            .load_spec_with(spec, analysis, None, &options)
            .expect("a local spec must load with the network unavailable")
            .session;
        for (mark, want_rows) in [(0, 2), (1, 2)] {
            let batches = session
                .execute_mark(mark)
                .expect("local marks execute offline");
            let total: usize = batches.iter().map(|b| b.num_rows()).sum();
            assert_eq!(total, want_rows, "mark {mark} rows");
        }

        std::fs::remove_file(&csv_path).ok();
        std::fs::remove_dir_all(&ext_dir).ok();
    }

    /// The non-vacuity half of the air-gap proof, and the
    /// degraded-not-required story: in the SAME hermetic environment a
    /// remote https source cannot work — and it fails as a structured
    /// [`EngineError::RemoteDisabled`] naming the source, the location,
    /// and the NETWORK as the cause. Never a bare SQL error a reader
    /// could mistake for a local-data problem, and never
    /// plausible-and-wrong local data.
    #[test]
    fn airgapped_remote_spec_fails_naming_the_network() {
        let ext_dir = empty_extension_dir("airgap_remote");
        let yaml = r#"
data:
  remote: { file: "https://example.com/data.parquet" }
plot:
  - mark: dot
    data: { from: remote }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let options = LoadOptions {
            network: NetworkPolicy::Disabled,
            extension_directory: Some(ext_dir.clone()),
            type_source: None,
            ..LoadOptions::default()
        };
        let err = Engine::new()
            .load_spec_with(spec, analysis, None, &options)
            .expect_err("a remote spec cannot load air-gapped");
        match &err {
            EngineError::RemoteDisabled {
                source_name,
                location,
                ..
            } => {
                assert_eq!(source_name, "remote");
                assert_eq!(location, "https://example.com/data.parquet");
            }
            other => panic!("expected RemoteDisabled, got: {other:?}"),
        }
        let msg = format!("{err}");
        assert!(msg.contains("network"), "names the network: {msg}");
        assert!(msg.contains("httpfs"), "names the extension: {msg}");
        assert!(
            // Blame is per-extension: an https file source needs httpfs
            // only, so its error never names the ducklake extension.
            !msg.contains("ducklake"),
            "blames only the needed extension: {msg}"
        );
        assert!(
            msg.contains("local file specs still work offline"),
            "says what still works: {msg}"
        );

        std::fs::remove_dir_all(&ext_dir).ok();
    }

    /// A LOCAL `.ducklake` catalog with its extension unavailable is an
    /// extension problem, not a remote-data one — the data needs no
    /// network, only the extension INSTALL does. The error says exactly
    /// that ([`EngineError::ExtensionUnavailable`]), names the catalog and
    /// the `ducklake` extension, and never claims "remote data needs the
    /// network" about a file on disk — nor blames `httpfs`, which this
    /// source does not need.
    #[test]
    fn local_ducklake_catalog_blames_the_extension_not_the_data() {
        let catalog_path = temp_fixture_path("local_meta.ducklake");
        std::fs::write(&catalog_path, "").unwrap();
        let ext_dir = empty_extension_dir("local_ducklake");

        let yaml = format!(
            r#"
data:
  lake: {{ file: {} }}
  inline:
    - {{ x: 1 }}
plot:
  - mark: dot
    data: {{ from: inline }}
"#,
            catalog_path.display()
        );
        let (spec, analysis) = parse_and_analyse(&yaml);
        let options = LoadOptions {
            network: NetworkPolicy::Disabled,
            extension_directory: Some(ext_dir.clone()),
            type_source: None,
            ..LoadOptions::default()
        };
        let err = Engine::new()
            .load_spec_with(spec, analysis, None, &options)
            .expect_err("a ducklake attach cannot work without its extension");
        match &err {
            EngineError::ExtensionUnavailable {
                source_name,
                location,
                extension,
                ..
            } => {
                assert_eq!(source_name, "lake");
                assert_eq!(extension, "ducklake");
                assert!(
                    location.contains("local_meta.ducklake"),
                    "names the catalog: {location}"
                );
            }
            other => panic!("expected ExtensionUnavailable, got: {other:?}"),
        }
        let msg = format!("{err}");
        assert!(msg.contains("local"), "says the catalog is local: {msg}");
        assert!(msg.contains("ducklake"), "names the extension: {msg}");
        assert!(
            !msg.contains("remote data needs the network"),
            "never claims local data needs the network: {msg}"
        );
        assert!(
            !msg.contains("httpfs"),
            "blames only the needed extension: {msg}"
        );

        std::fs::remove_file(&catalog_path).ok();
        std::fs::remove_dir_all(&ext_dir).ok();
    }

    /// The network can drop MID-SESSION: a remote-backed view re-fetches
    /// on every query, so an execute-time failure long after a successful
    /// load must still name the network — never surface as a bare SQL
    /// error. This pins the execute-time classification seam directly: a
    /// network-shaped DuckDB failure on a remote-backed mark becomes
    /// [`EngineError::RemoteSourceFailed`] naming source + location +
    /// network; a query-shape failure on the same mark, and ANY failure on
    /// a local-backed mark, stay [`EngineError::QueryFailed`] with the
    /// cause intact — the classifier never misattributes.
    #[test]
    fn midsession_network_failure_on_remote_backed_mark_names_the_network() {
        let csv_path = temp_fixture_path("midsession.csv");
        std::fs::write(&csv_path, "origin,delay\nSEA,14\n").unwrap();
        let yaml = format!(
            r#"
data:
  inline:
    - {{ x: 1 }}
  flights: {{ file: {} }}
plot:
  - mark: dot
    data: {{ from: inline }}
  - mark: dot
    data: {{ from: flights }}
"#,
            csv_path.display()
        );
        let (spec, analysis) = parse_and_analyse(&yaml);
        let mut session = Engine::new()
            .load_spec(spec, analysis, None)
            .expect("local spec loads")
            .session;
        // Stand-in for a session that loaded over a live network which
        // then dropped: the source is remote-backed in the session's book.
        session.remote_sources.insert(
            "flights".to_string(),
            "https://example.com/flights.csv".to_string(),
        );
        let network_shaped = || {
            duckdb::Error::ToSqlConversionFailure(
                "IO Error: Connection error for HTTP HEAD to \
                 'https://example.com/flights.csv'"
                    .to_string()
                    .into(),
            )
        };

        // Mark 1 reads the remote-backed source: named, structured.
        let err =
            session.classify_query_failure(1, "dot", "SELECT 1".to_string(), network_shaped());
        match &err {
            EngineError::RemoteSourceFailed {
                source_name,
                location,
                ..
            } => {
                assert_eq!(source_name, "flights");
                assert_eq!(location, "https://example.com/flights.csv");
            }
            other => panic!("expected RemoteSourceFailed, got: {other:?}"),
        }
        let msg = format!("{err}");
        assert!(msg.contains("network"), "names the network: {msg}");

        // A query-shape failure on the SAME remote-backed mark is not
        // misattributed to the network.
        let binder = duckdb::Error::ToSqlConversionFailure(
            "Binder Error: Referenced column \"nope\" not found"
                .to_string()
                .into(),
        );
        assert!(
            matches!(
                session.classify_query_failure(1, "dot", "SELECT 1".to_string(), binder),
                EngineError::QueryFailed { .. }
            ),
            "a binder failure stays a query failure"
        );

        // Mark 0 is local-backed: even a network-shaped cause stays a
        // plain query failure.
        assert!(
            matches!(
                session.classify_query_failure(0, "dot", "SELECT 1".to_string(), network_shaped()),
                EngineError::QueryFailed { .. }
            ),
            "a local mark's failure is never blamed on the network"
        );

        std::fs::remove_file(&csv_path).ok();
    }

    /// Author-written `query:` SQL is deliberately never classified remote
    /// at emission (a URL-shaped string literal must not gate extension
    /// loading) — but when such SQL FAILS with a network-shaped error, the
    /// error still names the network and the embedded location.
    /// `127.0.0.1:1` refuses connections without any external dependency,
    /// so this is deterministic everywhere, whichever branch is taken
    /// (connection refused with httpfs loadable; a missing-httpfs error
    /// without it — both network-shaped).
    #[test]
    fn author_query_sql_over_unreachable_url_names_the_network() {
        let yaml = r#"
data:
  remote: { query: "SELECT * FROM read_csv('http://127.0.0.1:1/never.csv')" }
plot:
  - mark: dot
    data: { from: remote }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let err = Engine::new()
            .load_spec(spec, analysis, None)
            .expect_err("author SQL over an unreachable url cannot load");
        match &err {
            EngineError::RemoteSourceFailed {
                source_name,
                location,
                ..
            } => {
                assert_eq!(source_name, "remote");
                assert_eq!(location, "http://127.0.0.1:1/never.csv");
            }
            other => panic!("expected RemoteSourceFailed, got: {other:?}"),
        }
        let msg = format!("{err}");
        assert!(msg.contains("network"), "names the network: {msg}");
        assert!(
            msg.contains("http://127.0.0.1:1/never.csv"),
            "names the location: {msg}"
        );
    }

    /// DuckDB quotes the failing line, URL and all, so a misspelt column over a
    /// web address must not read as a network failure.
    #[test]
    fn a_misspelt_column_beside_a_url_is_not_a_network_failure() {
        let conn = duckdb::Connection::open_in_memory().expect("opens");
        for sql in [
            "SELECT nope, 'https://example.com/d.csv' AS u FROM (SELECT 1 AS a)",
            "SELECT 'https://example.com/d.csv' WHERE )",
        ] {
            let cause = conn.execute_batch(sql).expect_err("refused");
            assert!(cause.to_string().contains("https://"), "{cause}");
            assert!(error_is_query_shaped(&cause), "{cause}");
            assert!(!error_is_network_shaped(&cause), "{cause}");
        }
    }

    /// A remote source that cannot be REACHED (extension present or not)
    /// fails with a message naming the network. `127.0.0.1:1` refuses
    /// connections without any external dependency, so this is
    /// deterministic everywhere: with httpfs loadable the fetch is
    /// refused ([`EngineError::RemoteSourceFailed`]); on a machine where
    /// httpfs cannot even be installed it is
    /// [`EngineError::RemoteDisabled`]. Both name the network — asserted
    /// on the rendered message, which is what a surface shows.
    #[test]
    fn unreachable_remote_source_names_the_network() {
        let yaml = r#"
data:
  remote: { file: "http://127.0.0.1:1/never.csv" }
plot:
  - mark: dot
    data: { from: remote }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let err = Engine::new()
            .load_spec(spec, analysis, None)
            .expect_err("an unreachable remote source cannot load");
        assert!(
            matches!(
                err,
                EngineError::RemoteSourceFailed { .. } | EngineError::RemoteDisabled { .. }
            ),
            "structured remote error, got: {err:?}"
        );
        let msg = format!("{err}");
        assert!(msg.contains("network"), "names the network: {msg}");
        assert!(msg.contains("remote"), "names the source: {msg}");
        assert!(
            msg.contains("http://127.0.0.1:1/never.csv"),
            "names the location: {msg}"
        );
    }

    /// A spec pointing at an https:// parquet executes through DuckDB's
    /// httpfs — the mark returns real rows with no Rust HTTP client, no
    /// TLS crate and no async runtime in the RUNTIME dependency graph
    /// (`cargo tree -e normal`; the diff that added this changed no
    /// Cargo.toml). Precisely runtime: DuckDB's own build script
    /// (`libduckdb-sys` build-dependencies) fetches with reqwest at
    /// COMPILE time, which was true before this change and ships nothing.
    ///
    /// Network-gated: exercises the live published lake, so it is opt-in
    /// (`cargo test -- --ignored`) rather than part of the hermetic suite.
    /// It reads the file the shipped crosswalk start reads
    /// (`examples/remote/edgar-gleif-crosswalk.yaml`), so it goes red only
    /// when a reader's start would, not when an unread file moves.
    #[test]
    #[ignore = "network: fetches a published parquet over https"]
    fn remote_https_parquet_executes_via_httpfs() {
        let yaml = r#"
data:
  crosswalk: { file: "https://openlake.meridian.online/library/edgar_lei.parquet" }
plot:
  - mark: dot
    data: { from: crosswalk }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let mut session = Engine::new()
            .load_spec(spec, analysis, None)
            .expect("remote parquet loads through httpfs")
            .session;
        let batches = session
            .execute_mark(0)
            .expect("remote-backed mark executes");
        let total: usize = batches.iter().map(|b| b.num_rows()).sum();
        assert!(total > 0, "expected rows from the published parquet");
    }

    /// The open DuckLake catalog attaches over https, read-only: tables
    /// enumerate, rows come back, and a write is REFUSED. Network-gated
    /// like the parquet test above.
    #[test]
    #[ignore = "network: attaches the published DuckLake catalog over https"]
    fn ducklake_catalog_attaches_read_only_over_https() {
        let yaml = r#"
data:
  lake: { file: "ducklake:https://openlake.meridian.online/catalog/open.ducklake" }
  inline:
    - { x: 1 }
plot:
  - mark: dot
    data: { from: inline }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .expect("the published DuckLake catalog attaches over https")
            .session;

        // Enumerate the attached catalog's tables through the live
        // connection (robust to dataset renames), then read one row.
        let mut stmt = session
            .conn
            .prepare(
                "SELECT schema_name, table_name FROM duckdb_tables() \
                 WHERE database_name = 'lake' ORDER BY schema_name, table_name",
            )
            .expect("enumerate attached tables");
        let tables: Vec<(String, String)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("query tables")
            .collect::<Result<_, _>>()
            .expect("collect tables");
        assert!(!tables.is_empty(), "the open catalog publishes tables");

        let (schema, table) = &tables[0];
        let count: i64 = session
            .conn
            .query_row(
                &format!("SELECT count(*) FROM \"lake\".\"{schema}\".\"{table}\""),
                [],
                |row| row.get(0),
            )
            .expect("read from the attached catalog");
        assert!(count > 0, "{schema}.{table} has rows");

        // READ_ONLY is enforced, not just declared.
        let write = session.conn.execute_batch(&format!(
            "INSERT INTO \"lake\".\"{schema}\".\"{table}\" SELECT * FROM \
             \"lake\".\"{schema}\".\"{table}\" LIMIT 1"
        ));
        assert!(
            write.is_err(),
            "a write into the read-only catalog must fail"
        );
    }
}
