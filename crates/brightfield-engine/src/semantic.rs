//! What a column MEANS, as distinct from what DuckDB stored it as.
//!
//! DESCRIBE answers "VARCHAR". That is a storage fact, and no amount of it
//! tells a chart whether the column holds email addresses, IBANs or free text.
//! This module is the one place Brightfield asks a different question — and the
//! one place the answer is checked against the column's own values before
//! anything is allowed to draw from it.
//!
//! ## The seam
//!
//! [`TypeSource`] is the seam. Exactly one implementation ships,
//! [`FinetypeBundle`], which answers in SQL through the FineType DuckDB
//! extension. Everything downstream — `profile_sources`, the Data sidebar,
//! anything that later wants to pick a mark from a column's meaning — sees only
//! [`SemanticType`] on [`ColumnProfile::semantic`], never the extension, never
//! its SQL and never its model. Replacing what is behind the seam is a change
//! to this module and to the one line in [`Engine::load_spec_with`] that
//! constructs it.
//!
//! What the seam does NOT abstract over: a type source that cannot answer in
//! SQL over the session's own connection. [`TypeSource::typing_expr`] hands
//! back a SQL aggregate expression precisely so the typing rides the profiling
//! pass that already exists rather than adding a scan beside it, and that shape
//! is baked into the trait.
//!
//! ## Why the values are checked
//!
//! The classifier is a model. It returns a label and a confidence for any
//! column you give it, including one whose values it has misread — the fixture
//! in this crate's tests is a column of eight strings of which one is an email
//! address, and it comes back labelled as an email column with most of the
//! values failing that label's own pattern. A label nothing checked is a label
//! that can send a chart down the wrong road silently, so
//! [`SemanticType::Unusable`] exists and is reported separately from
//! [`SemanticType::Unlabelled`]: "the values contradict this" and "there is
//! nothing to say" are different answers and a caller must be able to tell them
//! apart.
//!
//! No confidence figure is quoted anywhere in this module's prose. It is a
//! property of whichever model a bundle happens to carry, this repository
//! vendors no bundle, and a number no test can assert is a number that goes
//! quietly wrong.
//!
//! The check is deliberately not the classifier's own opinion. It is the
//! label's declared JSON Schema constraint, run by the extension's
//! `finetype_validate_text` — a regex/length/enum test, not a neural one. Two
//! judgements drawn through one routine cannot disagree; these two can.
//!
//! [`ColumnProfile::semantic`]: crate::ColumnProfile::semantic
//! [`Engine::load_spec_with`]: crate::Engine::load_spec_with

use std::collections::HashMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};

use duckdb::arrow::array::{
    Array, Float64Array, Int64Array, LargeListArray, LargeStringArray, ListArray, StringArray,
    StructArray,
};
use duckdb::Connection;

use crate::extensions::Extensions;

mod split;
pub(crate) use split::{materialise_split, PartHashes};

// ═══════════════════════════════════════════════════════════════════════════
// THE ANSWER
// ═══════════════════════════════════════════════════════════════════════════

/// What a [`TypeSource`] concluded about one column.
///
/// Five states, and the difference between them is the point: a caller that
/// collapses `Unusable` into `Unlabelled` has thrown away the only signal that
/// says *this column is lying about itself*.
#[derive(Debug, Clone, PartialEq)]
pub enum SemanticType {
    /// No type source was configured for this session. Nobody looked, and
    /// nothing here is evidence about the column.
    NotAsked,
    /// A type source was configured and could not answer for this column —
    /// it failed to come up, or the column is a shape it will not read
    /// (a STRUCT/LIST/MAP, whose `CAST(… AS VARCHAR)` is display text rather
    /// than data). `reason` says which.
    Unanswered {
        /// Why no answer, in the source's own words.
        reason: String,
    },
    /// It looked and had nothing to say: the classifier's own `unknown`.
    Unlabelled,
    /// A label, and the column's values do not contradict it.
    Labelled {
        /// The semantic label, e.g. `identity.person.email`.
        label: String,
        /// The classifier's confidence, verbatim — not rounded here.
        confidence: f64,
        /// What checking the values against the label found.
        check: ValueCheck,
    },
    /// A label, and the column's values contradict it. Do not draw from this
    /// column as that type: more than [`FinetypeBundle::MAX_FAILURE_RATE`] of
    /// the values checked failed the label's own declared constraint.
    Unusable {
        /// The label the classifier returned.
        label: String,
        /// Its confidence — high confidence and an unusable column is the
        /// combination worth surfacing.
        confidence: f64,
        /// How many non-null values went through the validator.
        checked: u64,
        /// How many of them failed.
        failed: u64,
        /// The lexicographically first failure message, so the reason is
        /// reproducible rather than whichever row happened to arrive first.
        first_failure: Option<String>,
    },
}

impl SemanticType {
    /// The label, for the two states that carry one.
    #[must_use]
    pub fn label(&self) -> Option<&str> {
        match self {
            SemanticType::Labelled { label, .. } | SemanticType::Unusable { label, .. } => {
                Some(label)
            }
            _ => None,
        }
    }

    /// Whether a caller may draw from this column as its label.
    ///
    /// True only for [`SemanticType::Labelled`]. `Unusable` is false because
    /// the values disagree; the other three are false because there is no
    /// label to draw from.
    #[must_use]
    pub fn is_usable(&self) -> bool {
        matches!(self, SemanticType::Labelled { .. })
    }
}

/// What checking a column's values against its label found.
///
/// One variant per situation, and three of the four are ways of NOT having
/// checked. Collapsing them loses the difference between a classifier that
/// named a type this bundle has never heard of — which is what a model and a
/// schema catalogue from different FineType versions looks like, one column at
/// a time — a type whose definition simply carries nothing a value could fail,
/// and a label given to the profile, which nothing was asked to check.
#[derive(Debug, Clone, PartialEq)]
pub enum ValueCheck {
    /// The catalogue holds no entry for this label at all.
    ///
    /// The classifier emitted a type the schema catalogue does not describe.
    /// Per column that is unremarkable; across many columns it is the visible
    /// edge of a bundle whose model and catalogue disagree, which
    /// [`FinetypeBundle::open`] refuses in the aggregate.
    NoEntry,
    /// The catalogue's entry for this label constrains nothing a value could
    /// fail — no pattern, no length bound, no enumeration.
    ///
    /// Every value reaches the validator through `CAST(… AS VARCHAR)`, so a
    /// schema of `{"type": "string"}` would pass by construction and report a
    /// check that tested nothing.
    NoConstraint,
    /// The label was given to the profile rather than asked of the type
    /// source — see [`LoadOptions::given_labels`] — so neither the classifier
    /// nor a validator looked at the values.
    ///
    /// [`LoadOptions::given_labels`]: crate::LoadOptions::given_labels
    Given,
    /// Values went through the label's declared constraint.
    Checked {
        /// How many non-null values were checked (bounded — see
        /// [`FinetypeBundle::CHECK_ROWS`]).
        checked: u64,
        /// How many failed. Within tolerance; past it the column is
        /// [`SemanticType::Unusable`] instead.
        failed: u64,
    },
}

impl ValueCheck {
    /// Whether any value was actually put through a validator.
    ///
    /// `false` for [`ValueCheck::NoEntry`], [`ValueCheck::NoConstraint`] and
    /// [`ValueCheck::Given`] — the ways of arriving at a label nothing tested.
    /// A caller deciding how much to trust a label wants this, not a match on
    /// one variant.
    #[must_use]
    pub fn is_verified(&self) -> bool {
        matches!(self, ValueCheck::Checked { checked, .. } if *checked > 0)
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// THE SEAM
// ═══════════════════════════════════════════════════════════════════════════

/// Context from Pass 2 passed to [`TypeSource::read_and_check_with_context`].
#[derive(Debug, Clone, Copy, Default)]
pub struct TypingContext {
    /// `true` when Pass 2 derived [`SAMPLE_KEY_COLUMN`] from a unique per-row
    /// position (`rowid`), and `false` when it fell back to a chunk-column
    /// hash where rows matching on the chunk's hashed columns share a key.
    pub row_position_keyed: bool,
    /// Pass 2's distinct-count estimate for this column (`count(DISTINCT)` for
    /// numeric columns, `approx_count_distinct` otherwise).
    pub distinct_estimate: u64,
}

/// Something that can say what a column means.
///
/// Two calls per column, in this order, because they cannot be one: the
/// validation constraint is not known until the label is.
pub trait TypeSource: Send + Sync {
    /// A short name for whatever is behind the seam, for diagnostics.
    fn name(&self) -> &str;

    /// Whether [`TypeSource::typing_expr`] references [`SAMPLE_KEY_COLUMN`],
    /// asking the profiling pass to project a deterministic per-row `UBIGINT`
    /// sample key onto its `FROM` subquery without introducing a window
    /// operator.
    ///
    /// Defaults to `false`, so type sources that do not sample rows pay no
    /// row-hashing overhead.
    fn needs_sample_key(&self) -> bool {
        false
    }

    /// A SQL aggregate expression typing `column`, to be folded into the
    /// caller's own single aggregate pass over the view.
    ///
    /// # Errors
    ///
    /// Names why a column of this DuckDB type cannot be typed. The caller
    /// turns that into [`SemanticType::Unanswered`] and leaves the expression
    /// out of its SELECT.
    fn typing_expr(&self, column: &str, duckdb_type: &str) -> Result<String, String>;

    /// Like [`TypeSource::typing_expr`], for a struct leaf field read through
    /// `sql_expr` (e.g. `"category"."name"`) with field header hint `header`.
    ///
    /// # Errors
    ///
    /// Names why the struct field cannot be typed by this source.
    fn typing_expr_for_path(
        &self,
        _header: &str,
        _sql_expr: &str,
        _duckdb_type: &str,
    ) -> Result<String, String> {
        Err("struct field typing is not supported by this type source".to_string())
    }

    /// Read back one cell produced by [`TypeSource::typing_expr`], classify it
    /// if the cell carried a sample, and check the values behind the resulting
    /// label.
    ///
    /// `conn` and `view` let an implementation run follow-up SQL: classifying
    /// a collected sample (at most [`SAMPLE_ROWS`] values over an inline
    /// `VALUES` relation, reading no table) and running the bounded value
    /// check against `view` for labels whose schema constrains something.
    fn read_and_check(
        &self,
        conn: &Connection,
        view: &str,
        column: &str,
        cell: &dyn Array,
        row: usize,
    ) -> SemanticType;

    /// [`TypeSource::read_and_check`], with Pass-2 context (`duckdb_type` and
    /// [`TypingContext`]) so a sample-keyed source can detect duplicate-row
    /// sample collapse on views without `rowid`.
    #[allow(clippy::too_many_arguments)]
    fn read_and_check_with_context(
        &self,
        conn: &Connection,
        view: &str,
        column: &str,
        _duckdb_type: &str,
        cell: &dyn Array,
        row: usize,
        _ctx: TypingContext,
    ) -> SemanticType {
        self.read_and_check(conn, view, column, cell, row)
    }

    /// Like [`TypeSource::read_and_check_with_context`], for a struct leaf
    /// field read through `sql_expr` with field header hint `header`.
    #[allow(clippy::too_many_arguments)]
    fn read_and_check_for_path(
        &self,
        _conn: &Connection,
        _view: &str,
        _header: &str,
        _sql_expr: &str,
        _duckdb_type: &str,
        _cell: &dyn Array,
        _row: usize,
        _ctx: TypingContext,
    ) -> SemanticType {
        SemanticType::NotAsked
    }
}

/// How a session acquires its [`TypeSource`].
///
/// A [`TypeSource`] cannot be built before the session exists — it has to load
/// itself into that session's own DuckDB connection — so what a caller hands
/// [`LoadOptions`] is this, not a source.
///
/// The two variants are the swap point. Nothing downstream of
/// [`ColumnProfile::semantic`] can tell which one produced a label, which is
/// what "swappable without touching any caller" has to mean to be worth
/// anything.
///
/// [`LoadOptions`]: crate::LoadOptions
/// [`ColumnProfile::semantic`]: crate::ColumnProfile::semantic
#[derive(Clone)]
pub enum TypeSourceSpec {
    /// A FineType bundle directory: `finetype.duckdb_extension`, `model/`,
    /// `taxonomy-schemas.json`. What a packaged build ships.
    Bundle(PathBuf),
    /// Any other implementation of the seam.
    Other(std::sync::Arc<dyn OpenTypeSource>),
}

impl std::fmt::Debug for TypeSourceSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TypeSourceSpec::Bundle(dir) => f.debug_tuple("Bundle").field(dir).finish(),
            TypeSourceSpec::Other(_) => f.write_str("Other(..)"),
        }
    }
}

impl TypeSourceSpec {
    /// Bring the source up against `conn`.
    ///
    /// # Errors
    ///
    /// Whatever stopped it, in words naming the source. The caller reports
    /// this and carries on with no type source; it is never fatal to a load.
    pub fn open(&self, conn: &Connection) -> Result<Box<dyn TypeSource>, String> {
        self.open_for(conn, Extensions::linked())
    }

    /// [`Self::open`], on a session whose extensions come from `extensions`.
    /// With [`Extensions::BuiltIn`] a bundle's FineType is the one compiled
    /// into DuckDB, and no extension file is loaded
    /// ([`FinetypeBundle::open_built_in`]).
    ///
    /// # Errors
    ///
    /// As [`Self::open`].
    pub fn open_for(
        &self,
        conn: &Connection,
        extensions: Extensions,
    ) -> Result<Box<dyn TypeSource>, String> {
        match (self, extensions) {
            (TypeSourceSpec::Bundle(dir), Extensions::Installable) => {
                FinetypeBundle::open(dir, conn).map(|b| Box::new(b) as Box<dyn TypeSource>)
            }
            (TypeSourceSpec::Bundle(dir), Extensions::BuiltIn) => {
                FinetypeBundle::open_built_in(dir, conn).map(|b| Box::new(b) as Box<dyn TypeSource>)
            }
            (TypeSourceSpec::Other(open), _) => open.open(conn),
        }
    }

    /// Whether opening this source needs signature checking off on the
    /// connection.
    ///
    /// True for [`TypeSourceSpec::Bundle`]: a FineType extension built anywhere
    /// but DuckDB's own community pipeline carries 256 zero bytes where a
    /// signature would go, so `LOAD` refuses it otherwise. A
    /// [`TypeSourceSpec::Other`] answers for itself and says no by default,
    /// which is why a source that loads nothing native — the common case — is
    /// usable on any session.
    #[must_use]
    pub fn needs_unsigned_extensions(&self) -> bool {
        self.needs_unsigned_extensions_for(Extensions::linked())
    }

    /// [`Self::needs_unsigned_extensions`], on a session whose extensions come
    /// from `extensions`. A bundle opened with [`Extensions::BuiltIn`] loads
    /// no file, so it needs no signature checks relaxed
    /// (`a_built_in_finetype_bundle_loads_no_file`).
    #[must_use]
    pub fn needs_unsigned_extensions_for(&self, extensions: Extensions) -> bool {
        match self {
            TypeSourceSpec::Bundle(_) => extensions.installs(),
            TypeSourceSpec::Other(open) => open.needs_unsigned_extensions(),
        }
    }
}

/// Something that can bring a [`TypeSource`] up against a live connection.
///
/// Implement this beside a [`TypeSource`] to put it behind the seam without
/// touching the engine.
pub trait OpenTypeSource: Send + Sync {
    /// Load whatever this source needs into `conn` and return it ready to
    /// answer.
    ///
    /// # Errors
    ///
    /// Whatever stopped it, in words that name the source.
    fn open(&self, conn: &Connection) -> Result<Box<dyn TypeSource>, String>;

    /// Whether this source needs DuckDB's extension signature checking turned
    /// off on the connection it is opened against.
    ///
    /// `false` by default, and say so honestly: the flag is not per-extension,
    /// so a source that asks for it takes signature checking off for
    /// EVERYTHING that connection loads. Answering `true` therefore shuts the
    /// acquisition routes the engine itself travels — see
    /// [`LoadOptions::type_source`], which records what that covers and the
    /// measured form of `INSTALL` it does not.
    ///
    /// [`LoadOptions::type_source`]: crate::LoadOptions::type_source
    fn needs_unsigned_extensions(&self) -> bool {
        false
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// THE DUCKDB EXTENSION ABI STAMP
// ═══════════════════════════════════════════════════════════════════════════

/// The metadata DuckDB appends to a loadable extension, read back off the
/// bundled file.
///
/// The trailer is the last 512 bytes: eight 32-byte NUL-padded ASCII fields
/// followed by 256 bytes of signature space. The fields are written last-first,
/// so field 1 (the magic) lands at offset 224 and the three this reads sit
/// below it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionStamp {
    /// DuckDB platform triple, e.g. `osx_arm64`. Must equal the running
    /// engine's `pragma_platform()`.
    pub platform: String,
    /// The DuckDB version the extension was stamped against. Under the stable
    /// C API (`C_STRUCT`) this is a FLOOR, not an equality: an extension
    /// stamped `v1.2.0` loads on any DuckDB from 1.2.0 up. Under the unstable
    /// C API (`C_STRUCT_UNSTABLE`, used by the v2 registration), this is an
    /// exact DuckDB release and loads on that version only
    /// (`abi_accepts_unstable_c_api_on_exact_version_only`).
    pub duckdb_version: String,
    /// The extension's own version, e.g. `0.6.69`.
    pub extension_version: String,
    /// `C_STRUCT` for the stable C API, or `C_STRUCT_UNSTABLE` for the
    /// version-pinned unstable C API (v2). Anything else is refused.
    pub abi_type: String,
}

/// The trailer length DuckDB appends: 8 × 32-byte fields + 256 signature bytes.
const STAMP_LEN: usize = 512;
/// Offset of field 1 (the magic) within the trailer. Fields are written
/// last-first, so this is the highest of the eight.
const STAMP_MAGIC_OFFSET: usize = 224;
/// Field 1's value in a well-formed trailer.
const STAMP_MAGIC: &str = "4";

fn stamp_field(trailer: &[u8], offset: usize) -> String {
    String::from_utf8_lossy(&trailer[offset..offset + 32])
        .trim_end_matches('\0')
        .trim()
        .to_string()
}

/// Read the DuckDB metadata trailer off the tail of an extension file.
///
/// # Errors
///
/// The file is shorter than a trailer, or field 1 does not carry the magic —
/// i.e. this is a plain shared library that was never stamped, which DuckDB
/// would refuse to `LOAD` with a message about a missing footer.
pub fn read_stamp(file_bytes: &[u8]) -> Result<ExtensionStamp, String> {
    if file_bytes.len() < STAMP_LEN {
        return Err(format!(
            "not a DuckDB extension: {} bytes is shorter than the {STAMP_LEN}-byte metadata trailer",
            file_bytes.len()
        ));
    }
    let trailer = &file_bytes[file_bytes.len() - STAMP_LEN..];
    let magic = stamp_field(trailer, STAMP_MAGIC_OFFSET);
    if magic != STAMP_MAGIC {
        return Err(format!(
            "not a DuckDB extension: metadata magic is {magic:?}, expected {STAMP_MAGIC:?} \
             (an unstamped shared library will not LOAD)"
        ));
    }
    Ok(ExtensionStamp {
        abi_type: stamp_field(trailer, 96),
        extension_version: stamp_field(trailer, 128),
        duckdb_version: stamp_field(trailer, 160),
        platform: stamp_field(trailer, 192),
    })
}

/// `v1.5.2` → `(1, 5, 2)`. Trailing components may be absent.
fn parse_version(v: &str) -> Option<(u32, u32, u32)> {
    let mut it = v.trim().trim_start_matches('v').split('.');
    let major = it.next()?.parse().ok()?;
    let minor = it.next().unwrap_or("0").parse().ok()?;
    let patch = it
        .next()
        .unwrap_or("0")
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .unwrap_or("0")
        .parse()
        .ok()?;
    Some((major, minor, patch))
}

/// Decide whether a stamped extension can be loaded by the DuckDB this build
/// links.
///
/// Three conditions, and each one reddens on a real change rather than on a
/// comment going stale:
///
/// 1. **The ABI must be `C_STRUCT` or `C_STRUCT_UNSTABLE`.** `C_STRUCT` is
///    DuckDB's stable C API, where the stamped DuckDB version is a floor.
///    `C_STRUCT_UNSTABLE` is DuckDB's unstable C API (used by the v2
///    registration), where the artefact is pinned to one exact DuckDB release.
///    Any other ABI (such as `CPP`) is refused here rather than at a segfault.
/// 2. **The platform must match** the running engine's `pragma_platform()`.
///    Cross-packaging an `osx_arm64` extension into a `linux_amd64` artefact
///    fails here, in the packaging run, not on a stranger's machine.
/// 3. **The stamped DuckDB version must agree with the running one** under the
///    ABI's own rule: `stamped <= running` for `C_STRUCT` (a floor), and
///    `stamped == running` for `C_STRUCT_UNSTABLE` (exact match).
///
/// What it does NOT stop: a DuckDB bump that keeps the floor below and still
/// breaks something at runtime. Nothing static can see that, which is why
/// [`FinetypeBundle::open`] also loads the extension and makes it classify a
/// known column before the bundle is accepted.
///
/// # Errors
///
/// One message per failed condition, naming both sides of the comparison.
pub fn check_abi(
    stamp: &ExtensionStamp,
    running_platform: &str,
    running_version: &str,
) -> Result<(), String> {
    let exact_version = match stamp.abi_type.as_str() {
        "C_STRUCT" => false,
        "C_STRUCT_UNSTABLE" => true,
        _ => {
            return Err(format!(
                "extension ABI is {:?}, not \"C_STRUCT\" or \"C_STRUCT_UNSTABLE\" — only \
                 DuckDB's C API ABIs are supported",
                stamp.abi_type
            ));
        }
    };
    if stamp.platform != running_platform {
        return Err(format!(
            "extension is built for {:?} and this DuckDB is {:?}",
            stamp.platform, running_platform
        ));
    }
    let (Some(stamped), Some(running)) = (
        parse_version(&stamp.duckdb_version),
        parse_version(running_version),
    ) else {
        return Err(format!(
            "cannot compare DuckDB versions: extension stamped {:?}, engine reports {:?}",
            stamp.duckdb_version, running_version
        ));
    };
    if exact_version {
        if stamped != running {
            return Err(format!(
                "extension uses C_STRUCT_UNSTABLE for DuckDB {} and this build links {} — an \
                 unstable C API extension loads only on its exact DuckDB release",
                stamp.duckdb_version, running_version
            ));
        }
    } else if stamped > running {
        return Err(format!(
            "extension needs DuckDB {} or newer and this build links {}",
            stamp.duckdb_version, running_version
        ));
    }
    Ok(())
}

// ═══════════════════════════════════════════════════════════════════════════
// THE FINETYPE BUNDLE
// ═══════════════════════════════════════════════════════════════════════════

/// The extension as one file, which is how the tarball ships it.
///
/// A bundle holds the extension, [`MODEL_DIR`] and [`SCHEMA_CATALOGUE`]. The
/// app ships the extension as [`SPLIT_LIBRARY_FILE`] and [`SPLIT_TRAILER_FILE`]
/// instead, and [`FinetypeBundle::open`] refuses a bundle missing whichever
/// files its layout needs. `scripts/package.sh` and
/// `scripts/check-bundled-extension.sh` spell the same names, and a rename
/// here has to be made there too.
pub const EXTENSION_FILE: &str = "finetype.duckdb_extension";
/// The extension's shared library alone, cut where DuckDB's metadata trailer
/// begins, in a bundle shipped split.
///
/// A signed macOS app ships the extension this way because `codesign` cannot
/// sign a file with bytes after the end of its Mach-O. [`EXTENSION_FILE`] is
/// this file with [`SPLIT_TRAILER_FILE`] appended.
pub const SPLIT_LIBRARY_FILE: &str = "finetype.dylib";
/// The metadata trailer DuckDB appends to an extension, in a bundle shipped
/// split. It carries the stamp [`read_stamp`] reads.
pub const SPLIT_TRAILER_FILE: &str = "finetype.duckdb_extension.trailer";
/// The model directory inside a bundle. `FINETYPE_MODEL_DIR` is pointed here.
pub const MODEL_DIR: &str = "model";
/// The per-label JSON Schema catalogue inside a bundle, as emitted by
/// `finetype taxonomy '*' -o json-schema`.
pub const SCHEMA_CATALOGUE: &str = "taxonomy-schemas.json";

/// The environment variable the FineType extension reads to find its model.
/// Unset, the extension downloads one into the Hugging Face cache.
pub const MODEL_DIR_ENV: &str = "FINETYPE_MODEL_DIR";

/// Internal column name projected onto the profiling subquery when a
/// [`TypeSource`] requests deterministic per-row sample keys.
pub const SAMPLE_KEY_COLUMN: &str = "__bf_sample_key";

/// Fixed 64-bit seed (golden-ratio mixing constant) used to derive a
/// deterministic per-row sample key.
pub const SAMPLE_SEED: u64 = 0x9E37_79B9_7F4A_7C15;

/// Maximum number of non-empty values sampled per column for semantic
/// classification, matching FineType's 100-value column classifier cap.
pub const SAMPLE_ROWS: usize = 100;

/// Maximum non-empty rows scanned by the duplicate-row view fallback before
/// drawing a repeatable reservoir sample, bounding read cost on huge views.
pub const RESERVOIR_FALLBACK_LIMIT: u64 = 100_000;

/// SQL expression projecting [`SAMPLE_KEY_COLUMN`] from a base or materialised
/// table's built-in `rowid`.
///
/// Bitwise XOR with [`SAMPLE_SEED`] followed by DuckDB's single-argument
/// `hash(UBIGINT)` keeps the scan parallel with no window operator, distinguishes
/// duplicate rows by position, and produces identical samples across thread
/// counts (`deterministic_sample_is_independent_of_thread_count`).
#[must_use]
pub fn sample_rowid_key_sql() -> String {
    format!(
        "hash(xor(CAST(rowid AS UBIGINT), {SAMPLE_SEED}::UBIGINT)) \
         AS \"{SAMPLE_KEY_COLUMN}\""
    )
}

/// SQL expression projecting [`SAMPLE_KEY_COLUMN`] from a chunk's own column
/// values on views (and tables carrying a user `rowid` column) that do not
/// expose DuckDB's `rowid` pseudocolumn.
///
/// Hashing only the columns in the current profiling chunk
/// (`hash("c1", "c2", ...)`) preserves DuckDB's column-pruning pushdown on wide
/// Parquet views, keeps the scan parallel with no window operator, and is
/// repeatable across thread counts
/// (`deterministic_sample_is_independent_of_thread_count`). Identical projections
/// share a key under this fallback; when a sample collapses on a duplicate-heavy
/// view, [`FinetypeBundle`] falls back to a bounded repeatable seeded reservoir
/// sample for that column.
#[must_use]
pub fn sample_row_hash_key_sql(columns: &[&str]) -> String {
    if columns.is_empty() {
        return format!("CAST({SAMPLE_SEED} AS UBIGINT) AS \"{SAMPLE_KEY_COLUMN}\"");
    }
    let args = columns
        .iter()
        .map(|col| format!("\"{}\"", crate::escape_ident(col)))
        .collect::<Vec<_>>()
        .join(", ");
    format!("hash(xor(hash({args}), {SAMPLE_SEED}::UBIGINT)) AS \"{SAMPLE_KEY_COLUMN}\"")
}

/// Classify three email addresses and insist on the answer.
fn canary(conn: &Connection) -> Result<(), String> {
    let label: String = conn
        .query_row(
            "SELECT finetype_profile(v, 'email').\"type\" FROM (VALUES \
             ('alice@example.com'), ('bob@example.org'), ('carol@example.net')) t(v)",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if label != "identity.person.email" {
        return Err(format!(
            "the extension loaded but classified three email addresses as {label:?} — \
             its model is not reachable, and every column would come back unlabelled"
        ));
    }
    Ok(())
}

/// FineType's own account of itself: its version and the model it classifies
/// with, e.g. `finetype 0.6.71 (model sha256:…, 244 labels, local)`.
///
/// Called after the canary, once this bundle's model is loaded, so the model
/// it names is the bundle's. Asked before the model directory is set, FineType
/// v0.6.70 and later look in the user's HuggingFace cache and name what is
/// there, or say no model is loaded.
fn version_text(conn: &Connection) -> Result<String, String> {
    conn.query_row("SELECT finetype_version()", [], |r| r.get(0))
        .map_err(|e| e.to_string())
}

/// A FineType extension + model + schema catalogue, loaded into one DuckDB
/// connection and proved to work before it is handed out.
pub struct FinetypeBundle {
    name: String,
    /// What the bundle's schema catalogue says about each label.
    schemas: SchemaCatalogue,
}

impl FinetypeBundle {
    /// How many non-null values of a column go through the validator.
    ///
    /// The first rows in scan order, not a random sample: reproducibility is
    /// worth more here than statistical purity, because a column that flips
    /// between usable and unusable across two runs of the same file is worse
    /// than one judged on a fixed prefix. Bounded because the check is a regex
    /// per value and a column can be arbitrarily long.
    pub const CHECK_ROWS: u64 = 500;

    /// The share of checked values that may fail the label's own constraint
    /// before the column is [`SemanticType::Unusable`].
    ///
    /// Not zero: one malformed address in a column of addresses is a data
    /// quality note, not a reason to refuse the column's meaning. A tenth is
    /// the point at which the label stops describing the column — past it,
    /// whatever the classifier saw is not what is actually in there, and
    /// anything drawn on that basis is wrong for a tenth of the rows.
    pub const MAX_FAILURE_RATE: f64 = 0.10;

    /// Open a bundle against `conn`: check the ABI stamp, point the extension
    /// at the bundled model, `LOAD` it, and make it classify a column whose
    /// answer is known.
    ///
    /// The extension is either [`EXTENSION_FILE`] or, when that is absent,
    /// [`SPLIT_LIBRARY_FILE`] and [`SPLIT_TRAILER_FILE`]. A split bundle's
    /// parts go through the checks a joined file does, and after them are
    /// joined into a copy under the user's cache folder,
    /// `~/Library/Caches/online.meridian.brightfield/finetype/`, which is what
    /// is loaded.
    ///
    /// The last step is not ceremony. With no model reachable, the extension's
    /// classifier panics inside its own `catch_unwind` and `finetype_profile` returns
    /// `unknown` at confidence 0 — which is indistinguishable, at the SQL
    /// surface, from an honest "I have nothing to say about this column". A
    /// bundle that cannot classify email addresses as email addresses is
    /// refused here rather than reporting every column of every source as
    /// unlabelled.
    ///
    /// # Errors
    ///
    /// A missing file, an ABI the running DuckDB cannot take, a `LOAD` DuckDB
    /// refuses, or a canary that comes back wrong. A split bundle can also
    /// fail for want of its cache copy: `HOME` unset, empty or relative, or a
    /// cache folder that cannot be written, which the error names. Every one
    /// names the bundle directory.
    pub fn open(dir: &Path, conn: &Connection) -> Result<Self, String> {
        Self::open_with_cache_root(dir, conn, split::cache_root)
    }

    /// [`Self::open`] with the cache folder a split bundle is joined under
    /// passed in, so a test can drive the join and the `LOAD` after it without
    /// writing under the real `HOME`. A split bundle calls `cache_root` after
    /// its checks have passed, to place the joined copy.
    fn open_with_cache_root(
        dir: &Path,
        conn: &Connection,
        cache_root: impl FnOnce() -> Result<PathBuf, String>,
    ) -> Result<Self, String> {
        let at = |what: &str, e: String| format!("finetype bundle {}: {what}: {e}", dir.display());

        // The joined file wins when both layouts are present. Either split part
        // alone makes the bundle split, so a bundle that has lost the other one
        // is refused naming it rather than as a missing joined file. The stamp
        // is the last bytes of the joined file, which in a split bundle are the
        // whole trailer file, so `read_stamp` reads either.
        let split = !dir.join(EXTENSION_FILE).is_file()
            && (dir.join(SPLIT_LIBRARY_FILE).is_file() || dir.join(SPLIT_TRAILER_FILE).is_file());
        if split {
            for part in [SPLIT_LIBRARY_FILE, SPLIT_TRAILER_FILE] {
                if !dir.join(part).is_file() {
                    return Err(at(
                        part,
                        "missing, and a split bundle needs both its library and its trailer".into(),
                    ));
                }
            }
        }
        let stamped = if split {
            SPLIT_TRAILER_FILE
        } else {
            EXTENSION_FILE
        };
        let bytes = std::fs::read(dir.join(stamped)).map_err(|e| at(stamped, e.to_string()))?;
        let stamp = read_stamp(&bytes).map_err(|e| at(stamped, e))?;

        let platform: String = conn
            .query_row("SELECT * FROM pragma_platform()", [], |r| r.get(0))
            .map_err(|e| at("pragma_platform()", e.to_string()))?;
        let version: String = conn
            .query_row("SELECT version()", [], |r| r.get(0))
            .map_err(|e| at("version()", e.to_string()))?;
        check_abi(&stamp, &platform, &version).map_err(|e| at(stamped, e))?;

        // ── Everything readable off disk is decided HERE, before the LOAD. ──
        //
        // Ordering, not taste: `LOAD` maps a shared library into this process
        // and runs its entry point, so every question that can be answered
        // without doing that should be. It also keeps this whole stretch
        // reachable by a test holding a synthesised bundle and no extension at
        // all, which is the difference between these checks being exercised on
        // every CI run and only when somebody has a 30 MB artefact to hand.
        verify_against_manifest(dir, conn).map_err(|e| at(MANIFEST_FILE, e))?;
        let recorded = if split {
            recorded_part_hashes(dir).map_err(|e| at(MANIFEST_FILE, e))?
        } else {
            None
        };

        let model = dir.join(MODEL_DIR);
        if !model.join("model.safetensors").exists() {
            return Err(at(
                MODEL_DIR,
                "no model.safetensors — the extension would fall back to downloading one".into(),
            ));
        }

        let catalogue = dir.join(SCHEMA_CATALOGUE);
        let text =
            std::fs::read_to_string(&catalogue).map_err(|e| at(SCHEMA_CATALOGUE, e.to_string()))?;
        let schemas = parse_schema_catalogue(&text).map_err(|e| at(SCHEMA_CATALOGUE, e))?;

        // The model and the catalogue are two artefacts, bundled independently,
        // and nothing before this compares them.
        let labels = std::fs::read_to_string(model.join(LABEL_MAP_FILE))
            .map_err(|e| at(LABEL_MAP_FILE, e.to_string()))?;
        let coverage = catalogue_coverage(&labels, &schemas).map_err(|e| at(LABEL_MAP_FILE, e))?;
        coverage.accept().map_err(|e| at("coverage", e))?;

        // The join comes after the checks above because it writes outside the
        // bundle, and nothing should be written for a bundle that is going to
        // be refused. It reads the parts from disk again, so it is handed the
        // manifest's hashes and checks the bytes it joins against them: what
        // lands in the cache, and is loaded, is what the manifest recorded.
        let ext = if split {
            let root = cache_root().map_err(|e| at("cache", e))?;
            materialise_split(dir, &root, recorded.as_ref()).map_err(|e| at("cache", e))?
        } else {
            dir.join(EXTENSION_FILE)
        };

        // ── From here the extension is running. ──
        let quoted = ext.to_string_lossy().replace('\'', "''");
        conn.execute_batch(&format!("LOAD '{quoted}';"))
            .map_err(|e| at("LOAD", e.to_string()))?;

        // Immediately before the first call that needs a model, not earlier: a
        // bundle whose extension will not even load must not leave a pointer to
        // its model behind for the next bundle opened in this process.
        seal_model_dir_to(&model).map_err(|e| at(MODEL_DIR_ENV, e))?;

        canary(conn).map_err(|e| at("canary", e))?;
        let name = version_text(conn).map_err(|e| at("finetype_version()", e))?;
        Ok(FinetypeBundle { name, schemas })
    }

    /// Open a bundle whose FineType is compiled into the DuckDB `conn` runs
    /// on, as in the managed edition: the bundle carries the model and the
    /// schema catalogue, and no extension file is read or loaded.
    ///
    /// These checks of [`Self::open`]'s, which are not about the extension
    /// file, are made here too: the manifest's hashes of the files it names that are
    /// not the extension's, the model, the catalogue and their coverage of each
    /// other, and the canary.
    ///
    /// # Errors
    ///
    /// A missing model or catalogue, a file whose bytes the manifest
    /// contradicts, a DuckDB with no FineType compiled in, or a canary that
    /// comes back wrong. Every one names the bundle directory.
    pub fn open_built_in(dir: &Path, conn: &Connection) -> Result<Self, String> {
        let at = |what: &str, e: String| format!("finetype bundle {}: {what}: {e}", dir.display());

        verify_manifest_files_except(dir, EXTENSION_FILES).map_err(|e| at(MANIFEST_FILE, e))?;
        let model = dir.join(MODEL_DIR);
        if !model.join("model.safetensors").exists() {
            return Err(at(
                MODEL_DIR,
                "no model.safetensors — the extension would fall back to downloading one".into(),
            ));
        }
        let catalogue = dir.join(SCHEMA_CATALOGUE);
        let text =
            std::fs::read_to_string(&catalogue).map_err(|e| at(SCHEMA_CATALOGUE, e.to_string()))?;
        let schemas = parse_schema_catalogue(&text).map_err(|e| at(SCHEMA_CATALOGUE, e))?;
        let labels = std::fs::read_to_string(model.join(LABEL_MAP_FILE))
            .map_err(|e| at(LABEL_MAP_FILE, e.to_string()))?;
        let coverage = catalogue_coverage(&labels, &schemas).map_err(|e| at(LABEL_MAP_FILE, e))?;
        coverage.accept().map_err(|e| at("coverage", e))?;

        // Asked of the catalog, not by calling the function: `version_text`
        // says why the call waits for the canary.
        let compiled_in: bool = conn
            .query_row(
                "SELECT count(*) > 0 FROM duckdb_functions() \
                 WHERE function_name = 'finetype_version'",
                [],
                |r| r.get(0),
            )
            .map_err(|e| at("duckdb_functions()", e.to_string()))?;
        if !compiled_in {
            return Err(at(
                "finetype_version()",
                "this DuckDB has no FineType compiled in".into(),
            ));
        }
        seal_model_dir_to(&model).map_err(|e| at(MODEL_DIR_ENV, e))?;

        canary(conn).map_err(|e| at("canary", e))?;
        let name = version_text(conn).map_err(|e| at("finetype_version()", e))?;
        Ok(FinetypeBundle { name, schemas })
    }

    /// The label's schema, for labels with something checkable.
    #[must_use]
    pub fn schema_for(&self, label: &str) -> Option<&str> {
        self.schemas.schema_for(label)
    }

    /// Whether the bundle's catalogue carries an entry for this label at all.
    #[must_use]
    pub fn catalogue_mentions(&self, label: &str) -> bool {
        self.schemas.mentions(label)
    }

    /// The validation query for one column: how many of its first
    /// [`Self::CHECK_ROWS`] non-null values fail the schema bound as `?`.
    ///
    /// Split out from the private `count_failures` that runs it, so the row
    /// cap is visible to a test that needs no extension, no model and no
    /// bundle. The cap only means anything if it reaches the SQL.
    #[must_use]
    pub fn check_sql(view: &str, column: &str) -> String {
        let c = crate::escape_ident(column);
        Self::check_sql_expr(view, &format!("\"{c}\""))
    }

    /// [`Self::check_sql`] for an arbitrary column or struct-field SQL
    /// expression (e.g. `"category"."name"`).
    fn check_sql_expr(view: &str, col_sql: &str) -> String {
        let v = crate::escape_ident(view);
        format!(
            "SELECT CAST(count(*) AS BIGINT), \
             CAST(count(*) FILTER (WHERE NOT v.valid) AS BIGINT), \
             min(v.message) FILTER (WHERE NOT v.valid) \
             FROM (SELECT finetype_validate_text(CAST({col_sql} AS VARCHAR), ?::VARCHAR) AS v \
             FROM \"{v}\" WHERE {col_sql} IS NOT NULL LIMIT {}) s",
            Self::CHECK_ROWS
        )
    }

    /// Count how many of a column or struct field's first [`Self::CHECK_ROWS`]
    /// non-null values fail `schema`.
    fn count_failures_expr(
        conn: &Connection,
        view: &str,
        col_sql: &str,
        schema: &str,
    ) -> Result<(u64, u64, Option<String>), String> {
        let sql = Self::check_sql_expr(view, col_sql);
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let batches: Vec<_> = stmt
            .query_arrow(duckdb::params![schema])
            .map_err(|e| e.to_string())?
            .collect();
        let batch = batches
            .into_iter()
            .find(|b: &duckdb::arrow::record_batch::RecordBatch| b.num_rows() > 0)
            .ok_or_else(|| "the validation pass returned no rows".to_string())?;
        Ok((
            crate::profile::read_count(&batch, 0),
            crate::profile::read_count(&batch, 1),
            crate::profile::read_text(&batch, 2),
        ))
    }

    /// Turn a label and a count of failures into the verdict.
    ///
    /// Pure, and public within the crate, because this is where
    /// [`Self::MAX_FAILURE_RATE`] is actually applied — a test can pin the
    /// threshold's BEHAVIOUR here with no extension, no model and no bundle,
    /// which is the only way a constant nothing in CI exercises stops drifting.
    #[must_use]
    pub fn verdict(
        label: String,
        confidence: f64,
        checked: u64,
        failed: u64,
        first_failure: Option<String>,
    ) -> SemanticType {
        // `checked == 0` is a column of nothing but NULLs: there is no evidence
        // either way, so it cannot be a contradiction.
        let over = checked > 0 && (failed as f64) > (checked as f64) * Self::MAX_FAILURE_RATE;
        if over {
            SemanticType::Unusable {
                label,
                confidence,
                checked,
                failed,
                first_failure,
            }
        } else {
            SemanticType::Labelled {
                label,
                confidence,
                check: ValueCheck::Checked { checked, failed },
            }
        }
    }
}

/// The file `scripts/package.sh` writes recording what it staged.
///
/// `<sha256>  <path relative to the bundle>` per line — the format
/// `shasum -a 256` prints and `shasum -c` reads, so it is checkable by hand.
pub const MANIFEST_FILE: &str = "bundle-manifest.sha256";

/// The model's label set, inside [`MODEL_DIR`]. A JSON array of every label the
/// classifier can emit.
pub const LABEL_MAP_FILE: &str = "label_map.json";

/// Check every file a bundle manifest names against its recorded hash.
///
/// Hashing streams each file through `sha2::Sha256` in Rust rather than
/// opening a DuckDB connection, so callers such as [`verified_model_dir`] can
/// verify a bundle on background threads without spinning up DuckDB or
/// exposing exit-time teardown to an active DuckDB thread. The `_conn`
/// parameter stays for caller compatibility.
///
/// WHAT THIS IS FOR, precisely. A bundle is assembled by one machine, tarred,
/// and unpacked somewhere else. It catches a truncated unpack, a partial copy,
/// a stale extension left behind by an earlier build, and a model swapped for a
/// different version's. It does NOT make loading an unsigned extension safe
/// against an adversary: the manifest sits in the directory it describes, so
/// anyone able to replace the extension can rewrite the manifest — and could
/// equally replace the executable that reads either. The control that bounds
/// the unsigned-extension relaxation is not this; it is that the relaxation is
/// granted only to a connection on which the engine's own acquisition routes
/// are shut (see [`LoadOptions::type_source`], which also records the form of
/// `INSTALL` that is outside that bound).
///
/// A bundle with no manifest passes. That is the locally assembled bundle a
/// contributor points `BRIGHTFIELD_FINETYPE_BUNDLE` at, which no packaging run
/// has ever recorded hashes for. What it must not do is pass a manifest whose
/// hashes disagree, or one naming a file that is gone.
///
/// # Errors
///
/// A file the manifest names that is missing or has different bytes, or a
/// manifest that is not in the format above.
///
/// [`LoadOptions::type_source`]: crate::LoadOptions::type_source
pub fn verify_against_manifest(dir: &Path, _conn: &Connection) -> Result<(), String> {
    verify_manifest_files_except(dir, &[])
}

/// The files of a bundle that are its extension, joined or split. A bundle
/// opened on a DuckDB with FineType compiled in neither needs nor reads them.
const EXTENSION_FILES: &[&str] = &[EXTENSION_FILE, SPLIT_LIBRARY_FILE, SPLIT_TRAILER_FILE];

/// Lowercase hex SHA-256 of the file at `path`, streamed in 64 KiB chunks.
pub(crate) fn hash_file_sha256(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// [`verify_against_manifest`], passing over the entries for the files named
/// in `skipped`, without touching DuckDB.
fn verify_manifest_files_except(dir: &Path, skipped: &[&str]) -> Result<(), String> {
    let Some(entries) = manifest_entries(dir)? else {
        return Ok(());
    };
    let checked: Vec<_> = entries
        .iter()
        .filter(|(_, rel)| !skipped.contains(&rel.as_str()))
        .collect();
    // Counted after the skipped entries are passed over: a manifest that names
    // only the extension's files verifies nothing in a built-in open, and is
    // refused as an empty one is, rather than accepted as no manifest is.
    if checked.is_empty() {
        return Err("the manifest names no files, so it verified nothing".to_string());
    }
    for (want, rel) in checked {
        let path = dir.join(rel);
        let got = hash_file_sha256(&path)
            .map_err(|e| format!("{rel}: cannot be read to hash it: {e}"))?;
        if got != *want {
            return Err(format!(
                "{rel} is not the file that was packaged (recorded {want}, found {got})"
            ));
        }
    }
    Ok(())
}

/// The model directory of the bundle in `dir`, once the model's own files are
/// the ones that were packaged: its weights and label map are there, and the
/// files under [`MODEL_DIR`] the manifest names have the bytes it recorded
/// (`a_model_the_manifest_contradicts_is_not_handed_on` in the shell's
/// `tests/finetype_helper.rs`).
///
/// For a process that hands the model on rather than loading it, as a run
/// hands it to arc's DuckDB CLI in `FINETYPE_MODEL_DIR`. It makes the checks of
/// [`FinetypeBundle::open`]'s that are about the model and not the extension,
/// so a truncated or swapped model is not handed on in place of the one the
/// extension would otherwise fetch. The canary and the catalogue's coverage
/// are the window's, made when it loads the extension.
///
/// A bundle with no manifest passes, as in [`verify_against_manifest`].
///
/// # Errors
///
/// No weights or label map, a manifest that names no file under the model
/// directory, or a model file whose bytes the manifest contradicts.
pub fn verified_model_dir(dir: &Path) -> Result<PathBuf, String> {
    let model = dir.join(MODEL_DIR);
    for file in ["model.safetensors", LABEL_MAP_FILE] {
        if !model.join(file).is_file() {
            return Err(format!("{MODEL_DIR}/{file} is missing"));
        }
    }
    let Some(entries) = manifest_entries(dir)? else {
        return Ok(model);
    };
    let prefix = format!("{MODEL_DIR}/");
    let others: Vec<&str> = entries
        .iter()
        .map(|(_, rel)| rel.as_str())
        .filter(|rel| !rel.starts_with(&prefix))
        .collect();
    if others.len() == entries.len() {
        return Err(format!(
            "the manifest names no file under {MODEL_DIR}/, so the model is unchecked"
        ));
    }
    verify_manifest_files_except(dir, &others)?;
    Ok(model)
}

/// The bundle manifest's entries as `(lowercase sha256, path)`, or `None` when
/// the bundle has no manifest.
fn manifest_entries(dir: &Path) -> Result<Option<Vec<(String, String)>>, String> {
    let Ok(text) = std::fs::read_to_string(dir.join(MANIFEST_FILE)) else {
        return Ok(None);
    };
    let mut entries = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (want, rel) = line
            .split_once("  ")
            .ok_or_else(|| format!("line {}: expected '<sha256>  <path>', got {line:?}", n + 1))?;
        if want.len() != 64 || !want.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("line {}: {want:?} is not a sha256", n + 1));
        }
        // A manifest path that climbs out of the bundle would have this verify
        // some other file and report the bundle clean.
        if rel.contains("..") || rel.starts_with('/') {
            return Err(format!("line {}: {rel:?} is not inside the bundle", n + 1));
        }
        entries.push((want.to_ascii_lowercase(), rel.to_string()));
    }
    Ok(Some(entries))
}

/// The hashes a split bundle's manifest records for its two parts, or `None`
/// when the bundle has no manifest.
///
/// [`verify_against_manifest`] hashes the files a manifest lists, so a part
/// the manifest leaves out goes unchecked. A split
/// bundle that carries a manifest must therefore list both parts
/// (`a_split_bundle_whose_manifest_omits_a_part_is_refused_naming_it`); one
/// with no manifest is locally assembled and passes, as a joined one does.
fn recorded_part_hashes(dir: &Path) -> Result<Option<PartHashes>, String> {
    let Some(entries) = manifest_entries(dir)? else {
        return Ok(None);
    };
    let recorded = |part: &str| {
        entries
            .iter()
            .find(|(_, rel)| rel == part)
            .map(|(hash, _)| hash.clone())
            .ok_or_else(|| format!("records no hash for {part}, so that part is unverified"))
    };
    Ok(Some(PartHashes {
        library: recorded(SPLIT_LIBRARY_FILE)?,
        trailer: recorded(SPLIT_TRAILER_FILE)?,
    }))
}

/// How much of the model's label set the schema catalogue describes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogueCoverage {
    /// Labels the model can emit.
    pub model_labels: usize,
    /// How many of those the catalogue has an entry for.
    pub described: usize,
}

impl CatalogueCoverage {
    /// The share of the model's labels the catalogue can say anything about,
    /// below which the two artefacts are treated as coming from different
    /// FineType versions.
    ///
    /// Not 100%: a catalogue legitimately omits labels whose definition carries
    /// nothing checkable, and [`parse_schema_catalogue`] drops those on the way
    /// in, so perfect coverage is not achievable by construction. Half is well
    /// under any plausible honest gap and well over what version skew leaves —
    /// a catalogue from a different taxonomy generation shares only the labels
    /// that never got renamed.
    pub const MIN_DESCRIBED: f64 = 0.5;

    /// Whether this coverage is consistent with one FineType version.
    ///
    /// # Errors
    ///
    /// Names both counts, because "the model and the catalogue disagree" is
    /// only actionable with the size of the disagreement.
    pub fn accept(&self) -> Result<(), String> {
        let share = if self.model_labels == 0 {
            0.0
        } else {
            self.described as f64 / self.model_labels as f64
        };
        if share < Self::MIN_DESCRIBED {
            return Err(format!(
                "the schema catalogue describes {} of the model's {} labels — the two were \
                 built from different FineType versions, and a column typed with a label the \
                 catalogue has never heard of gets no value check at all",
                self.described, self.model_labels
            ));
        }
        Ok(())
    }
}

/// Compare the model's label set against the catalogue's.
///
/// # Errors
///
/// `label_map.json` is not the JSON array of label strings the model ships.
pub fn catalogue_coverage(
    label_map: &str,
    schemas: &SchemaCatalogue,
) -> Result<CatalogueCoverage, String> {
    let parsed: serde_json::Value = serde_json::from_str(label_map).map_err(|e| e.to_string())?;
    let labels = parsed
        .as_array()
        .ok_or_else(|| "expected a JSON array of label strings".to_string())?;
    let mut model_labels = 0usize;
    let mut described = 0usize;
    for label in labels {
        let Some(label) = label.as_str() else {
            return Err("expected a JSON array of label strings".to_string());
        };
        model_labels += 1;
        if schemas.mentions(label) {
            described += 1;
        }
    }
    if model_labels == 0 {
        return Err("the model declares no labels".to_string());
    }
    Ok(CatalogueCoverage {
        model_labels,
        described,
    })
}

/// Make `FINETYPE_MODEL_DIR` name THIS bundle's model, or say why it cannot.
///
/// The extension reads that variable and, finding nothing there, downloads a
/// model from HuggingFace — which is precisely what an air-gapped build must
/// not do. There is no SQL setting for it, so the environment is the only lever
/// the extension offers.
///
/// # Why a value already there is refused
///
/// It used to be left alone, on the reasoning that an existing value was the
/// operator's to choose. The consequence was that a bundle whose weights were
/// eighteen bytes of rubbish passed [`FinetypeBundle::open`]'s canary whenever
/// the variable happened to be exported: the extension classified beautifully,
/// using somebody else's model, and every claim this module then made about
/// the bundle was a claim about a file the bundle does not contain.
///
/// So an inherited value pointing anywhere else is an error. There is no
/// legitimate reading of it — `open` exists to answer "does THIS bundle work",
/// and it cannot be answered by a model the bundle did not supply. A value that
/// already names this model is fine and common: it is what the previous
/// successful open in this process wrote.
///
/// # Errors
///
/// The variable names a different directory, with both paths in the message.
fn seal_model_dir_to(dir: &Path) -> Result<(), String> {
    match std::env::var_os(MODEL_DIR_ENV) {
        None => {
            std::env::set_var(MODEL_DIR_ENV, dir);
            Ok(())
        }
        Some(existing) if Path::new(&existing) == dir => Ok(()),
        Some(existing) => Err(format!(
            "{MODEL_DIR_ENV} already names {:?}, so the extension would classify with that \
             model and nothing here would be about this bundle's own ({})",
            existing.to_string_lossy(),
            dir.display()
        )),
    }
}

/// `finetype taxonomy '*' -o json-schema` output, indexed by label.
///
/// Two sets, because "the catalogue says nothing testable about this label" and
/// "the catalogue has never heard of this label" are different facts and the
/// second one is how version skew between the model and the catalogue shows up.
#[derive(Debug, Clone, Default)]
pub struct SchemaCatalogue {
    /// Label → its schema, verbatim, for labels whose schema constrains
    /// something a value could fail.
    checkable: HashMap<String, String>,
    /// Every label the catalogue carries an entry for, checkable or not.
    mentioned: std::collections::HashSet<String>,
    /// Label → the catalogue's `title` for it, for entries that carry one.
    titles: HashMap<String, String>,
    /// Label → the entry's `x-finetype-icon`, for entries that carry one.
    icons: HashMap<String, String>,
}

impl SchemaCatalogue {
    /// The catalogue's display title for this label (`Email Address`), when its
    /// entry carries one.
    #[must_use]
    pub fn title(&self, label: &str) -> Option<&str> {
        self.titles.get(label).map(String::as_str)
    }

    /// The icon the catalogue names for this label, when its entry carries an
    /// `x-finetype-icon`.
    #[must_use]
    pub fn icon(&self, label: &str) -> Option<&str> {
        self.icons.get(label).map(String::as_str)
    }

    /// The label's schema, for labels with something checkable.
    #[must_use]
    pub fn schema_for(&self, label: &str) -> Option<&str> {
        self.checkable.get(label).map(String::as_str)
    }

    /// Whether the catalogue carries an entry for this label at all.
    #[must_use]
    pub fn mentions(&self, label: &str) -> bool {
        self.mentioned.contains(label)
    }

    /// How many labels the catalogue describes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.mentioned.len()
    }

    /// Whether the catalogue describes nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.mentioned.is_empty()
    }
}

/// Read `finetype taxonomy '*' -o json-schema` output.
///
/// An entry whose schema constrains nothing is REMEMBERED but not made
/// checkable: every value reaches the validator through `CAST(… AS VARCHAR)`,
/// so a schema of `{"type": "string"}` would pass by construction and report a
/// check that tested nothing. Only a schema carrying one of the keywords below
/// can be failed.
///
/// # Errors
///
/// The catalogue is not JSON, is not the array of schema objects the
/// `finetype taxonomy` exporter emits, or carries no checkable entry at all.
pub fn parse_schema_catalogue(text: &str) -> Result<SchemaCatalogue, String> {
    /// Keywords a VARCHAR value can fail. `type` is absent on purpose.
    const CHECKABLE: [&str; 6] = [
        "pattern",
        "enum",
        "minLength",
        "maxLength",
        "minimum",
        "maximum",
    ];

    let parsed: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let entries = parsed
        .as_array()
        .ok_or_else(|| "expected a JSON array of schema objects".to_string())?;
    let mut out = SchemaCatalogue::default();
    for entry in entries {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let Some(label) = obj.get("x-finetype-label").and_then(|v| v.as_str()) else {
            continue;
        };
        out.mentioned.insert(label.to_string());
        if let Some(title) = obj.get("title").and_then(|v| v.as_str()) {
            out.titles.insert(label.to_string(), title.to_string());
        }
        if let Some(icon) = obj.get("x-finetype-icon").and_then(|v| v.as_str()) {
            out.icons.insert(label.to_string(), icon.to_string());
        }
        if CHECKABLE.iter().any(|k| obj.contains_key(*k)) {
            out.checkable.insert(label.to_string(), entry.to_string());
        }
    }
    if out.checkable.is_empty() {
        return Err("no entry carries both a label and a checkable constraint".to_string());
    }
    Ok(out)
}

/// Whether `CAST(col AS VARCHAR)` on this DuckDB type would produce data or
/// display text.
///
/// A STRUCT/LIST/MAP/UNION casts to DuckDB's own rendering (`{'city': London}`
/// — inner quotes lost, not valid JSON), so both classifying and validating it
/// would be reading the renderer rather than the data. FineType's own table
/// macros refuse nested columns for the same reason.
fn is_nested_type(duckdb_type: &str) -> bool {
    let upper = duckdb_type.trim().to_ascii_uppercase();
    let base = upper.split('(').next().unwrap_or(&upper).trim();
    upper.ends_with("[]")
        || base.starts_with("STRUCT")
        || base.starts_with("MAP")
        || base.starts_with("UNION")
        || base.starts_with("LIST")
}

/// Whether `duckdb_type` is a plain text storage type whose blank values
/// should be filtered out before sampling.
fn is_string_type(duckdb_type: &str) -> bool {
    let upper = duckdb_type.trim().to_ascii_uppercase();
    let base = upper.split('(').next().unwrap_or(&upper).trim();
    matches!(base, "VARCHAR" | "TEXT" | "STRING" | "CHAR" | "BPCHAR")
}

/// Filter predicate keeping only non-empty values of `col_sql` for semantic
/// sampling.
fn sample_value_filter_expr(col_sql: &str, duckdb_type: &str) -> String {
    if is_string_type(duckdb_type) {
        // Skip empty or ASCII-whitespace-only strings so blanks do not
        // crowd out real values in the fixed-size sample.
        format!(
            "{col_sql} IS NOT NULL AND trim({col_sql}, concat(' ', chr(9), chr(10), chr(13))) <> ''"
        )
    } else {
        format!("{col_sql} IS NOT NULL")
    }
}

impl FinetypeBundle {
    /// Deterministic bottom-K sample aggregate for one scalar column, riding
    /// the profiling pass's single table scan.
    ///
    /// Returns `STRUCT(v VARCHAR[], k BIGINT)`: `v` holds up to [`SAMPLE_ROWS`]
    /// non-empty values ordered by [`SAMPLE_KEY_COLUMN`], and `k` is the count
    /// of distinct sample keys among those sampled rows so view-level duplicate
    /// collapse can be distinguished from skewed values on distinct rows
    /// (`skewed_distinct_row_view_triggers_no_reservoir_fallback`).
    ///
    /// Running `finetype_profile` directly as an unordered parallel DuckDB
    /// aggregate lets worker-thread partitioning and combine order change
    /// which 100-value reservoir reaches the classifier across identical cold
    /// opens. Collecting the `SAMPLE_ROWS` rows with the smallest seeded
    /// `UBIGINT` sample key via `arg_min` is associative, commutative,
    /// parallel (no window operator), and repeatable across DuckDB thread
    /// counts (`deterministic_sample_is_independent_of_thread_count`).
    #[must_use]
    pub fn sample_sql(column: &str, duckdb_type: &str) -> String {
        let c = crate::escape_ident(column);
        Self::sample_sql_expr(&format!("\"{c}\""), duckdb_type)
    }

    /// [`Self::sample_sql`] over a pre-quoted column or struct-field SQL
    /// expression (e.g. `"category"."name"`).
    fn sample_sql_expr(col_sql: &str, duckdb_type: &str) -> String {
        let filter = sample_value_filter_expr(col_sql, duckdb_type);
        format!(
            "{{'v': CAST(arg_min({col_sql}, \"{SAMPLE_KEY_COLUMN}\", {SAMPLE_ROWS}) \
             FILTER (WHERE {filter}) AS VARCHAR[]), \
             'k': CAST(coalesce(len(list_distinct(min(\"{SAMPLE_KEY_COLUMN}\", {SAMPLE_ROWS}) \
             FILTER (WHERE {filter}))), 0) AS BIGINT)}}"
        )
    }

    /// Whether a view-level chunk-column hash sample collapsed on rows sharing
    /// the same hashed column values and should be replaced with a bounded
    /// repeatable reservoir sample.
    ///
    /// Decisions look at `distinct_keys` (distinct row keys among the sampled
    /// rows) rather than distinct column values, so a skewed column on a
    /// distinct-row view (where `distinct_keys == sample_len`) does not
    /// trigger an extra read
    /// (`skewed_distinct_row_view_triggers_no_reservoir_fallback`).
    fn should_fallback_to_reservoir(
        sample_len: usize,
        distinct_keys: usize,
        ctx: TypingContext,
    ) -> bool {
        !ctx.row_position_keyed
            && sample_len == SAMPLE_ROWS
            && ctx.distinct_estimate >= 2
            && distinct_keys < sample_len / 2
    }

    /// Bounded repeatable seeded reservoir sample for a single column, used
    /// when a chunk-column hash sample on a view without `rowid` collapsed
    /// because rows matching on the chunk's hashed columns repeated heavily.
    ///
    /// Samples from the first [`RESERVOIR_FALLBACK_LIMIT`] qualifying rows in
    /// scan order so view fallback latency stays bounded.
    #[cfg(test)]
    fn repeatable_reservoir_sample(
        conn: &Connection,
        view: &str,
        column: &str,
        duckdb_type: &str,
    ) -> Result<Vec<String>, String> {
        let c = crate::escape_ident(column);
        Self::repeatable_reservoir_sample_expr(conn, view, &format!("\"{c}\""), duckdb_type)
    }

    fn repeatable_reservoir_sample_expr(
        conn: &Connection,
        view: &str,
        col_sql: &str,
        duckdb_type: &str,
    ) -> Result<Vec<String>, String> {
        let v = crate::escape_ident(view);
        let filter = sample_value_filter_expr(col_sql, duckdb_type);
        let seed = SAMPLE_SEED & (i64::MAX as u64);
        let sql = format!(
            "SELECT CAST(__bf_val AS VARCHAR) \
             FROM (SELECT {col_sql} AS __bf_val FROM \"{v}\" WHERE {filter} LIMIT {RESERVOIR_FALLBACK_LIMIT}) \
             USING SAMPLE reservoir({SAMPLE_ROWS} ROWS) REPEATABLE ({seed})"
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let batches: Vec<_> = stmt.query_arrow([]).map_err(|e| e.to_string())?.collect();
        let mut out = Vec::with_capacity(SAMPLE_ROWS);
        for batch in &batches {
            let col = batch.column(0);
            if let Some(strings) = col.as_any().downcast_ref::<StringArray>() {
                for i in 0..strings.len() {
                    if !strings.is_null(i) {
                        out.push(strings.value(i).to_string());
                    }
                }
            } else if let Some(strings) = col.as_any().downcast_ref::<LargeStringArray>() {
                for i in 0..strings.len() {
                    if !strings.is_null(i) {
                        out.push(strings.value(i).to_string());
                    }
                }
            }
        }
        Ok(out)
    }

    /// Classify a deterministic sample (at most [`SAMPLE_ROWS`] strings, in
    /// key order) through `finetype_profile` without scanning the source table.
    fn classify_sample(
        conn: &Connection,
        column: &str,
        samples: &[String],
    ) -> Result<Option<(String, f64)>, String> {
        let placeholders = (0..samples.len())
            .map(|i| format!("({i}, ?::VARCHAR)"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT finetype_profile(v, ?::VARCHAR ORDER BY ord) \
             FROM (VALUES {placeholders}) t(ord, v)"
        );
        let mut params: Vec<&dyn duckdb::ToSql> = Vec::with_capacity(samples.len() + 1);
        params.push(&column);
        for value in samples {
            params.push(value);
        }
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let batches: Vec<_> = stmt
            .query_arrow(params.as_slice())
            .map_err(|e| e.to_string())?
            .collect();
        let batch = batches
            .into_iter()
            .find(|b| b.num_rows() > 0)
            .ok_or_else(|| "finetype_profile returned no rows".to_string())?;
        let cell = batch.column(0);
        let Some(st) = cell.as_any().downcast_ref::<StructArray>() else {
            return Err(format!(
                "finetype_profile returned {:?}, not the STRUCT it documents",
                cell.data_type()
            ));
        };
        let label = st
            .column(0)
            .as_any()
            .downcast_ref::<StringArray>()
            .filter(|a| !a.is_null(0))
            .map(|a| a.value(0).to_string());
        let confidence = st
            .column(1)
            .as_any()
            .downcast_ref::<Float64Array>()
            .filter(|a| !a.is_null(0))
            .map_or(0.0, |a| a.value(0));
        let Some(label) = label else {
            return Err("finetype_profile returned no type for this column".to_string());
        };
        if label == "unknown" {
            return Ok(None);
        }
        Ok(Some((label, confidence)))
    }
}

/// Read the `(samples, distinct_keys)` struct produced by
/// [`FinetypeBundle::sample_sql`], preserving duplicates and element order.
fn read_sample_cell(cell: &dyn Array, row: usize) -> Result<(Vec<String>, usize), String> {
    let Some(st) = cell.as_any().downcast_ref::<StructArray>() else {
        return Err(format!(
            "deterministic sample returned {:?}, not the STRUCT(v VARCHAR[], k BIGINT) it documents",
            cell.data_type()
        ));
    };
    let list_col = st.column(0);
    let values = if let Some(list) = list_col.as_any().downcast_ref::<ListArray>() {
        if list.is_null(row) {
            return Ok((Vec::new(), 0));
        }
        list.value(row)
    } else if let Some(list) = list_col.as_any().downcast_ref::<LargeListArray>() {
        if list.is_null(row) {
            return Ok((Vec::new(), 0));
        }
        list.value(row)
    } else {
        return Err(format!(
            "deterministic sample v field returned {:?}, not VARCHAR[]",
            list_col.data_type()
        ));
    };
    let mut out = Vec::with_capacity(values.len());
    if let Some(strings) = values.as_any().downcast_ref::<StringArray>() {
        for i in 0..strings.len() {
            if !strings.is_null(i) {
                out.push(strings.value(i).to_string());
            }
        }
    } else if let Some(strings) = values.as_any().downcast_ref::<LargeStringArray>() {
        for i in 0..strings.len() {
            if !strings.is_null(i) {
                out.push(strings.value(i).to_string());
            }
        }
    } else {
        return Err(format!(
            "deterministic sample list elements are {:?}, not VARCHAR",
            values.data_type()
        ));
    }
    let distinct_keys = st
        .column(1)
        .as_any()
        .downcast_ref::<Int64Array>()
        .filter(|a| !a.is_null(row))
        .and_then(|a| usize::try_from(a.value(row)).ok())
        .unwrap_or(0);
    Ok((out, distinct_keys))
}

impl TypeSource for FinetypeBundle {
    fn name(&self) -> &str {
        &self.name
    }

    fn needs_sample_key(&self) -> bool {
        true
    }

    fn typing_expr(&self, column: &str, duckdb_type: &str) -> Result<String, String> {
        if is_nested_type(duckdb_type) {
            return Err(format!(
                "nested {duckdb_type} column — unnest, extract or to_json it before asking \
                 what it means"
            ));
        }
        Ok(Self::sample_sql(column, duckdb_type))
    }

    fn typing_expr_for_path(
        &self,
        _header: &str,
        sql_expr: &str,
        duckdb_type: &str,
    ) -> Result<String, String> {
        if is_nested_type(duckdb_type) {
            return Err(format!(
                "nested {duckdb_type} column — unnest, extract or to_json it before asking \
                 what it means"
            ));
        }
        Ok(Self::sample_sql_expr(sql_expr, duckdb_type))
    }

    fn read_and_check(
        &self,
        conn: &Connection,
        view: &str,
        column: &str,
        cell: &dyn Array,
        row: usize,
    ) -> SemanticType {
        self.read_and_check_with_context(
            conn,
            view,
            column,
            "VARCHAR",
            cell,
            row,
            TypingContext::default(),
        )
    }

    fn read_and_check_with_context(
        &self,
        conn: &Connection,
        view: &str,
        column: &str,
        duckdb_type: &str,
        cell: &dyn Array,
        row: usize,
        ctx: TypingContext,
    ) -> SemanticType {
        let c = crate::escape_ident(column);
        self.read_and_check_for_path(
            conn,
            view,
            column,
            &format!("\"{c}\""),
            duckdb_type,
            cell,
            row,
            ctx,
        )
    }

    fn read_and_check_for_path(
        &self,
        conn: &Connection,
        view: &str,
        header: &str,
        sql_expr: &str,
        duckdb_type: &str,
        cell: &dyn Array,
        row: usize,
        ctx: TypingContext,
    ) -> SemanticType {
        let (mut samples, distinct_keys) = match read_sample_cell(cell, row) {
            Ok(pair) => pair,
            Err(reason) => return SemanticType::Unanswered { reason },
        };
        if samples.is_empty() {
            return SemanticType::Unlabelled;
        }
        // On views without `rowid`, chunk-column hashing gives rows matching
        // on the chunk's hashed columns the same key. When the sample's own
        // distinct row-key count shows duplicate-key collapse (not merely
        // skewed values on distinct rows), fall back to a bounded seeded
        // repeatable reservoir over the first RESERVOIR_FALLBACK_LIMIT
        // qualifying rows for this column.
        if Self::should_fallback_to_reservoir(samples.len(), distinct_keys, ctx) {
            match Self::repeatable_reservoir_sample_expr(conn, view, sql_expr, duckdb_type) {
                Ok(reservoir) if !reservoir.is_empty() => samples = reservoir,
                Ok(_) => return SemanticType::Unlabelled,
                Err(reason) => return SemanticType::Unanswered { reason },
            }
        }
        let (label, confidence) = match Self::classify_sample(conn, header, &samples) {
            Ok(Some(res)) => res,
            Ok(None) => return SemanticType::Unlabelled,
            Err(reason) => return SemanticType::Unanswered { reason },
        };
        // Two ways to arrive at a label nothing tested, and they are different
        // facts about the bundle: no entry at all is the model naming a type
        // this catalogue does not describe; an entry that constrains nothing is
        // a type whose definition has nothing a VARCHAR could fail.
        let Some(schema) = self.schema_for(&label) else {
            let check = if self.catalogue_mentions(&label) {
                ValueCheck::NoConstraint
            } else {
                ValueCheck::NoEntry
            };
            return SemanticType::Labelled {
                label,
                confidence,
                check,
            };
        };
        match FinetypeBundle::count_failures_expr(conn, view, sql_expr, schema) {
            Err(reason) => SemanticType::Unanswered { reason },
            Ok((checked, failed, first_failure)) => {
                FinetypeBundle::verdict(label, confidence, checked, failed, first_failure)
            }
        }
    }
}

/// Where a packaged Brightfield looks for its bundle, relative to the running
/// executable.
///
/// Two layouts ship, and both are checked because both are produced by
/// `scripts/package.sh`: the tarball puts `finetype/` beside the binary, and
/// the macOS app bundle puts it under `Contents/Resources/` while the binary
/// sits in `Contents/MacOS/`. Returns `None` when neither exists — a build
/// packaged without a bundle runs with no type source rather than failing.
///
/// A directory counts when it holds the joined extension or either half of a
/// split one. Half a split bundle is still found, so that
/// [`FinetypeBundle::open`] refuses it naming the missing part instead of the
/// app running with no type source and no word why.
#[must_use]
pub fn bundle_beside(exe: &Path) -> Option<PathBuf> {
    bundle_beside_for(exe, Extensions::linked())
}

/// [`bundle_beside`], for a build whose extensions come from `extensions`.
/// With [`Extensions::BuiltIn`] a bundle carries no extension file, so a
/// directory counts when it holds a model or a schema catalogue, and one with
/// either missing is still found, so that [`FinetypeBundle::open_built_in`]
/// refuses it naming what is missing.
#[must_use]
pub fn bundle_beside_for(exe: &Path, extensions: Extensions) -> Option<PathBuf> {
    let dir = exe.parent()?;
    let marks: &[&str] = match extensions {
        Extensions::Installable => EXTENSION_FILES,
        Extensions::BuiltIn => &["model/model.safetensors", SCHEMA_CATALOGUE],
    };
    [dir.join("finetype"), dir.join("../Resources/finetype")]
        .into_iter()
        .find(|candidate| marks.iter().any(|file| candidate.join(file).is_file()))
}

/// The catalogue of the bundle in `dir`, when it reads.
///
/// For display text only: a band names a column's type by the catalogue's
/// title. Nothing here checks a value, so a bundle that does not read is the
/// same as no bundle.
#[must_use]
pub fn catalogue_in(dir: &Path) -> Option<SchemaCatalogue> {
    let text = std::fs::read_to_string(dir.join(SCHEMA_CATALOGUE)).ok()?;
    parse_schema_catalogue(&text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A well-formed trailer, built the way `append-duckdb-metadata` builds
    /// one: eight 32-byte fields written last-first, then 256 signature bytes.
    fn trailer(platform: &str, duckdb_version: &str, ext_version: &str, abi: &str) -> Vec<u8> {
        let pad = |s: &str| {
            let mut f = [0u8; 32];
            f[..s.len()].copy_from_slice(s.as_bytes());
            f
        };
        let mut v = vec![0u8; 96];
        v.extend_from_slice(&pad(abi));
        v.extend_from_slice(&pad(ext_version));
        v.extend_from_slice(&pad(duckdb_version));
        v.extend_from_slice(&pad(platform));
        v.extend_from_slice(&pad("4"));
        v.extend_from_slice(&[0u8; 256]);
        assert_eq!(v.len(), STAMP_LEN);
        v
    }

    #[test]
    fn stamp_reads_the_four_fields_off_the_trailer() {
        let mut file = b"a shared library's worth of bytes".to_vec();
        file.extend_from_slice(&trailer("osx_arm64", "v1.2.0", "0.6.56", "C_STRUCT"));
        let stamp = read_stamp(&file).expect("well-formed trailer");
        assert_eq!(stamp.platform, "osx_arm64");
        assert_eq!(stamp.duckdb_version, "v1.2.0");
        assert_eq!(stamp.extension_version, "0.6.56");
        assert_eq!(stamp.abi_type, "C_STRUCT");
    }

    #[test]
    fn stamp_refuses_an_unstamped_library() {
        let file = vec![0u8; 4096];
        let err = read_stamp(&file).expect_err("all-zero tail carries no magic");
        assert!(err.contains("magic"), "{err}");
        let err = read_stamp(b"short").expect_err("shorter than a trailer");
        assert!(err.contains("shorter"), "{err}");
    }

    #[test]
    fn abi_accepts_a_stable_extension_older_than_the_engine() {
        let stamp = ExtensionStamp {
            platform: "osx_arm64".into(),
            duckdb_version: "v1.2.0".into(),
            extension_version: "0.6.56".into(),
            abi_type: "C_STRUCT".into(),
        };
        assert_eq!(check_abi(&stamp, "osx_arm64", "v1.5.2"), Ok(()));
        // The compatibility the stable ABI buys: bumping the ENGINE forward
        // must not turn this red.
        assert_eq!(check_abi(&stamp, "osx_arm64", "v1.9.0"), Ok(()));
    }

    #[test]
    fn abi_reddens_on_a_floor_above_the_engine() {
        let stamp = ExtensionStamp {
            platform: "osx_arm64".into(),
            duckdb_version: "v1.6.0".into(),
            extension_version: "0.6.56".into(),
            abi_type: "C_STRUCT".into(),
        };
        let err = check_abi(&stamp, "osx_arm64", "v1.5.2").expect_err("floor above the engine");
        assert!(err.contains("v1.6.0") && err.contains("v1.5.2"), "{err}");
    }

    #[test]
    fn abi_reddens_on_a_platform_or_abi_mismatch() {
        let mut stamp = ExtensionStamp {
            platform: "linux_amd64".into(),
            duckdb_version: "v1.2.0".into(),
            extension_version: "0.6.56".into(),
            abi_type: "C_STRUCT".into(),
        };
        let err = check_abi(&stamp, "osx_arm64", "v1.5.2").expect_err("wrong platform");
        assert!(
            err.contains("linux_amd64") && err.contains("osx_arm64"),
            "{err}"
        );

        stamp.platform = "osx_arm64".into();
        stamp.abi_type = "CPP".into();
        let err = check_abi(&stamp, "osx_arm64", "v1.5.2").expect_err("non-C-API ABI");
        assert!(
            err.contains("C_STRUCT") && err.contains("C_STRUCT_UNSTABLE"),
            "{err}"
        );
    }

    #[test]
    fn abi_accepts_unstable_c_api_on_exact_version_only() {
        let stamp = ExtensionStamp {
            platform: "osx_arm64".into(),
            duckdb_version: "v2.0.1".into(),
            extension_version: "0.6.69".into(),
            abi_type: "C_STRUCT_UNSTABLE".into(),
        };
        assert_eq!(check_abi(&stamp, "osx_arm64", "v2.0.1"), Ok(()));

        let newer = check_abi(&stamp, "osx_arm64", "v2.0.2")
            .expect_err("unstable C API must not accept a newer DuckDB");
        assert!(
            newer.contains("v2.0.1") && newer.contains("v2.0.2"),
            "{newer}"
        );

        let older = check_abi(&stamp, "osx_arm64", "v2.0.0")
            .expect_err("unstable C API must not accept an older DuckDB");
        assert!(
            older.contains("v2.0.1") && older.contains("v2.0.0"),
            "{older}"
        );
    }

    const CATALOGUE: &str = r#"[
      {"x-finetype-label": "identity.person.email", "type": "string", "pattern": "^.+@.+$"},
      {"x-finetype-label": "representation.text.plain_text", "type": "string"},
      {"x-finetype-label": "geography.address.country_code", "type": "string",
       "enum": ["GB", "DE"]},
      {"type": "string", "pattern": "^x$"}
    ]"#;

    #[test]
    fn catalogue_keeps_constrained_labels_and_remembers_the_bare_ones() {
        let cat = parse_schema_catalogue(CATALOGUE).expect("a well-formed catalogue");
        assert!(cat.schema_for("identity.person.email").is_some());
        assert!(cat.schema_for("geography.address.country_code").is_some());
        assert!(
            cat.schema_for("representation.text.plain_text").is_none(),
            "a bare string schema constrains nothing a CAST-to-VARCHAR value could fail"
        );
        // …but it is still MENTIONED, and that difference is the whole reason
        // ValueCheck has two not-checked variants.
        assert!(cat.mentions("representation.text.plain_text"));
        assert!(!cat.mentions("finance.banking.iban"));
        assert_eq!(cat.len(), 3, "the label-less entry is not indexable");
    }

    #[test]
    fn catalogue_reads_titles_and_icons_where_entries_carry_them() {
        let cat = parse_schema_catalogue(
            r#"[
              {"x-finetype-label": "identity.person.email", "title": "Email Address",
               "pattern": "^.+@.+$"},
              {"x-finetype-label": "geography.address.country_code", "enum": ["GB"],
               "title": "Country Code", "x-finetype-icon": "flag"}
            ]"#,
        )
        .expect("a well-formed catalogue");
        assert_eq!(cat.title("identity.person.email"), Some("Email Address"));
        assert_eq!(cat.icon("identity.person.email"), None);
        assert_eq!(cat.icon("geography.address.country_code"), Some("flag"));
        assert_eq!(cat.title("finance.banking.iban"), None);
    }

    #[test]
    fn catalogue_refuses_what_is_not_a_catalogue() {
        assert!(parse_schema_catalogue("not json").is_err());
        assert!(parse_schema_catalogue(r#"{"a": 1}"#).is_err());
        assert!(parse_schema_catalogue("[]").is_err());
    }

    /// A catalogue and a model from different FineType versions is refused,
    /// and one from the same version is not.
    ///
    /// The failure this closes: nothing else compares the two artefacts, and a
    /// mismatched pair passes every other check in this module — the extension
    /// loads, the canary classifies, and columns come back `Labelled` with
    /// `NoEntry` because the classifier is naming types the catalogue has never
    /// heard of. Every label would then be unverified while still reading as a
    /// label.
    #[test]
    fn a_catalogue_that_does_not_describe_the_model_is_refused() {
        let cat = parse_schema_catalogue(CATALOGUE).expect("a well-formed catalogue");

        let agreed = r#"["identity.person.email", "representation.text.plain_text",
                         "geography.address.country_code", "finance.banking.iban"]"#;
        let coverage = catalogue_coverage(agreed, &cat).expect("a label map");
        assert_eq!(coverage.model_labels, 4);
        assert_eq!(coverage.described, 3);
        assert_eq!(coverage.accept(), Ok(()));

        let skewed = r#"["a.b.c", "d.e.f", "g.h.i", "identity.person.email"]"#;
        let coverage = catalogue_coverage(skewed, &cat).expect("a label map");
        assert_eq!(coverage.described, 1);
        let err = coverage.accept().expect_err("1 of 4 is version skew");
        assert!(
            err.contains("different FineType versions"),
            "the refusal does not name the cause: {err}"
        );

        assert!(catalogue_coverage("[]", &cat).is_err());
        assert!(catalogue_coverage(r#"[1, 2]"#, &cat).is_err());
        assert!(catalogue_coverage("not json", &cat).is_err());
    }

    /// The failure tolerance, pinned at its boundary.
    ///
    /// Runs with no extension, no model and no bundle, because
    /// [`FinetypeBundle::MAX_FAILURE_RATE`] is a number this project chose and
    /// a number nothing exercises is a number that drifts. Widening it to
    /// anything above a tenth turns the 11-in-100 case green; narrowing it
    /// below turns the 10-in-100 case red.
    #[test]
    fn the_failure_tolerance_decides_labelled_from_unusable_at_its_boundary() {
        let v = |checked, failed| {
            FinetypeBundle::verdict("identity.person.email".into(), 0.9, checked, failed, None)
        };
        assert!(
            v(100, 10).is_usable(),
            "a tenth failing is a data-quality note, not a wrong label"
        );
        assert!(!v(100, 11).is_usable(), "past a tenth the label is wrong");
        assert!(v(100, 0).is_usable());
        assert!(!v(100, 100).is_usable());

        // A column of nothing but NULLs contradicts nothing.
        assert_eq!(
            v(0, 0),
            SemanticType::Labelled {
                label: "identity.person.email".into(),
                confidence: 0.9,
                check: ValueCheck::Checked {
                    checked: 0,
                    failed: 0
                },
            }
        );
        match v(0, 0) {
            SemanticType::Labelled { check, .. } => assert!(
                !check.is_verified(),
                "nothing was checked, so nothing is verified"
            ),
            other => panic!("expected a label, got {other:?}"),
        }
    }

    /// The row cap reaches the SQL, and is big enough for the tolerance to mean
    /// anything.
    ///
    /// The second half is the one that catches a cap shrunk to a handful:
    /// with a cap so small that a single failure already exceeds
    /// [`FinetypeBundle::MAX_FAILURE_RATE`], the tolerance is off and every
    /// column with one bad value in its first rows becomes `Unusable`.
    #[test]
    fn the_row_cap_reaches_the_query_and_leaves_the_tolerance_expressible() {
        let sql = FinetypeBundle::check_sql("people", "email");
        assert!(
            sql.contains(&format!("LIMIT {}", FinetypeBundle::CHECK_ROWS)),
            "the cap never reaches the query: {sql}"
        );
        assert!(sql.contains("finetype_validate_text"));
        assert!(sql.contains("IS NOT NULL"));

        let tolerated = FinetypeBundle::CHECK_ROWS as f64 * FinetypeBundle::MAX_FAILURE_RATE;
        assert!(
            tolerated >= 1.0,
            "a cap of {} tolerates {tolerated} failures, so a single bad value in the first \
             rows makes every column unusable and the tolerance is off",
            FinetypeBundle::CHECK_ROWS
        );
    }

    /// Identifiers reach the query quoted, so a column named with a quote
    /// cannot end the identifier early.
    #[test]
    fn the_check_query_escapes_the_identifiers_it_is_given() {
        let sql = FinetypeBundle::check_sql("we\"ird", "col\"umn");
        assert!(sql.contains("\"we\"\"ird\""), "{sql}");
        assert!(sql.contains("\"col\"\"umn\""), "{sql}");
    }

    /// The model directory is sealed to the bundle's own, and an inherited
    /// value naming somewhere else is refused.
    ///
    /// The failure this closes, measured before it was: with a value already
    /// exported, a bundle whose weights were eighteen bytes of rubbish passed
    /// the canary — the extension classified with somebody else's model and
    /// every claim about the bundle was about a file it does not contain.
    ///
    /// Restores whatever the variable was, because it is process-global and
    /// this is one test in a binary full of others.
    #[test]
    fn the_model_directory_is_sealed_to_the_bundle_that_asked_for_it() {
        let prior = std::env::var_os(MODEL_DIR_ENV);
        std::env::remove_var(MODEL_DIR_ENV);

        let mine = Path::new("/tmp/bf-seal-mine/model");
        assert_eq!(
            seal_model_dir_to(mine),
            Ok(()),
            "an unset variable is ours to set"
        );
        assert_eq!(
            std::env::var_os(MODEL_DIR_ENV).map(PathBuf::from),
            Some(mine.to_path_buf())
        );

        // The same bundle again — what a second open in one process sees.
        assert_eq!(
            seal_model_dir_to(mine),
            Ok(()),
            "our own value is not a conflict"
        );

        // Somebody else's model.
        let theirs = Path::new("/tmp/bf-seal-theirs/model");
        let err = seal_model_dir_to(theirs).expect_err("a foreign model must be refused");
        assert!(
            err.contains("bf-seal-mine") && err.contains("bf-seal-theirs"),
            "the refusal names neither model: {err}"
        );

        match prior {
            Some(v) => std::env::set_var(MODEL_DIR_ENV, v),
            None => std::env::remove_var(MODEL_DIR_ENV),
        }
    }

    #[test]
    fn a_manifest_catches_a_bundle_whose_bytes_changed_since_packaging() {
        let conn = Connection::open_in_memory().expect("in-memory duckdb");
        let dir = std::env::temp_dir().join(format!("bf-manifest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.bin"), b"the packaged bytes").unwrap();

        // No manifest: a locally assembled bundle, nothing recorded, nothing
        // to contradict.
        assert_eq!(verify_against_manifest(&dir, &conn), Ok(()));

        let good: String = conn
            .query_row(
                "SELECT lower(sha256(content)) FROM read_blob(?)",
                duckdb::params![dir.join("a.bin").to_string_lossy().as_ref()],
                |r| r.get(0),
            )
            .unwrap();
        std::fs::write(dir.join(MANIFEST_FILE), format!("{good}  a.bin\n")).unwrap();
        assert_eq!(verify_against_manifest(&dir, &conn), Ok(()));

        std::fs::write(dir.join("a.bin"), b"the bytes somebody else put there").unwrap();
        let err = verify_against_manifest(&dir, &conn).expect_err("the bytes changed");
        assert!(err.contains("not the file that was packaged"), "{err}");

        // A manifest that verifies nothing is not a pass.
        std::fs::write(dir.join(MANIFEST_FILE), "# only a comment\n").unwrap();
        assert!(verify_against_manifest(&dir, &conn).is_err());

        // A path climbing out of the bundle would have this hash some other
        // file and report the bundle clean.
        std::fs::write(
            dir.join(MANIFEST_FILE),
            format!("{good}  ../elsewhere/a.bin\n"),
        )
        .unwrap();
        let err = verify_against_manifest(&dir, &conn).expect_err("escaping path");
        assert!(err.contains("not inside the bundle"), "{err}");

        std::fs::write(dir.join(MANIFEST_FILE), "not-a-hash  a.bin\n").unwrap();
        assert!(verify_against_manifest(&dir, &conn).is_err());
        std::fs::write(dir.join(MANIFEST_FILE), "nonsense\n").unwrap();
        assert!(verify_against_manifest(&dir, &conn).is_err());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn nested_types_are_refused_and_scalar_ones_are_not() {
        for t in ["STRUCT(city VARCHAR)", "VARCHAR[]", "MAP(VARCHAR, INTEGER)"] {
            assert!(is_nested_type(t), "{t} should be refused");
        }
        for t in ["VARCHAR", "BIGINT", "DECIMAL(18,3)", "TIMESTAMP", "BLOB"] {
            assert!(!is_nested_type(t), "{t} should be typeable");
        }
    }

    #[test]
    fn sample_sql_escapes_identifiers_and_skips_blanks_on_strings_only() {
        let conn = Connection::open_in_memory().expect("in-memory duckdb");
        conn.execute_batch(
            "CREATE TABLE quoted_cols (\"col\"\"name\" VARCHAR, amount DOUBLE); \
             INSERT INTO quoted_cols VALUES \
                 ('alpha', 1.5), \
                 ('   ', NULL), \
                 (concat(chr(9), chr(10)), 2.5), \
                 (NULL, 3.5), \
                 ('beta', 0.0);",
        )
        .expect("seed quoted_cols");

        let sql = format!(
            "SELECT {}, {} FROM (SELECT *, {} FROM quoted_cols)",
            FinetypeBundle::sample_sql("col\"name", "VARCHAR"),
            FinetypeBundle::sample_sql("amount", "DOUBLE"),
            sample_rowid_key_sql()
        );
        let mut stmt = conn.prepare(&sql).expect("prepare");
        let batches: Vec<_> = stmt.query_arrow([]).expect("query").collect();
        let (mut text_vals, text_keys) =
            read_sample_cell(batches[0].column(0).as_ref(), 0).expect("read text sample");
        text_vals.sort();
        assert_eq!(text_vals, vec!["alpha", "beta"]);
        assert_eq!(text_keys, 2);

        let (mut num_vals, num_keys) =
            read_sample_cell(batches[0].column(1).as_ref(), 0).expect("read numeric sample");
        num_vals.sort();
        assert_eq!(num_vals, vec!["0.0", "1.5", "2.5", "3.5"]);
        assert_eq!(num_keys, 4);
    }

    #[test]
    fn deterministic_sample_is_independent_of_thread_count() {
        let conn = Connection::open_in_memory().expect("in-memory duckdb");
        conn.execute_batch(
            "CREATE TABLE facilities AS \
             SELECT i AS id, \
                    CASE \
                        WHEN i % 100 = 0 THEN NULL \
                        WHEN i % 100 = 1 THEN '   ' \
                        WHEN i % 100 = 2 THEN concat(chr(9), chr(10)) \
                        ELSE 'Station ' || (i % 700) || ' O''Hare' \
                    END AS name, \
                    CASE WHEN i % 270 = 0 THEN 'rare_' || i ELSE NULL END AS sparse, \
                    NULL::VARCHAR AS all_null, \
                    '   '::VARCHAR AS all_blank \
             FROM range(10000) t(i); \
             CREATE TABLE dup_status AS \
             SELECT CASE i % 3 \
                        WHEN 0 THEN 'active' \
                        WHEN 1 THEN 'inactive' \
                        ELSE 'pending' \
                    END AS status \
             FROM range(10000) t(i);",
        )
        .expect("seed tables");

        let rowid_query = |table: &str, col: &str, ty: &str| {
            format!(
                "SELECT {} FROM (SELECT *, {} FROM {table})",
                FinetypeBundle::sample_sql(col, ty),
                sample_rowid_key_sql()
            )
        };
        let row_hash_query = |view: &str, chunk_cols: &[&str], col: &str, ty: &str| {
            format!(
                "SELECT {} FROM (SELECT *, {} FROM {view})",
                FinetypeBundle::sample_sql(col, ty),
                sample_row_hash_key_sql(chunk_cols)
            )
        };
        let run = |sql: &str| -> Vec<String> {
            let mut stmt = conn.prepare(sql).expect("prepare");
            let batches: Vec<_> = stmt.query_arrow([]).expect("query").collect();
            read_sample_cell(batches[0].column(0).as_ref(), 0)
                .expect("read sample cell")
                .0
        };

        let tmp = tempfile::tempdir().expect("tempdir");
        let csv_path = tmp.path().join("facilities.csv");
        let pq_path = tmp.path().join("facilities.parquet");
        let dup_csv_path = tmp.path().join("dup_status.csv");
        conn.execute_batch(&format!(
            "COPY facilities TO '{}' (HEADER); \
             CREATE VIEW facilities_csv AS SELECT * FROM read_csv_auto('{}'); \
             COPY facilities TO '{}' (FORMAT PARQUET); \
             CREATE VIEW facilities_pq AS SELECT * FROM read_parquet('{}'); \
             COPY dup_status TO '{}' (HEADER); \
             CREATE VIEW dup_status_csv AS SELECT * FROM read_csv_auto('{}');",
            csv_path.to_string_lossy().replace('\'', "''"),
            csv_path.to_string_lossy().replace('\'', "''"),
            pq_path.to_string_lossy().replace('\'', "''"),
            pq_path.to_string_lossy().replace('\'', "''"),
            dup_csv_path.to_string_lossy().replace('\'', "''"),
            dup_csv_path.to_string_lossy().replace('\'', "''"),
        ))
        .expect("export csv and parquet views");

        let name_rowid_sql = rowid_query("facilities", "name", "VARCHAR");
        let id_rowid_sql = rowid_query("facilities", "id", "BIGINT");
        let sparse_rowid_sql = rowid_query("facilities", "sparse", "VARCHAR");
        let all_null_sql = rowid_query("facilities", "all_null", "VARCHAR");
        let all_blank_sql = rowid_query("facilities", "all_blank", "VARCHAR");
        let dup_rowid_sql = rowid_query("dup_status", "status", "VARCHAR");
        let name_view_sql = row_hash_query("facilities_csv", &["id", "name"], "name", "VARCHAR");
        let pq_pruned_sql = row_hash_query("facilities_pq", &["id", "name"], "name", "VARCHAR");

        // Confirm neither the rowid plan (base/materialised tables) nor the
        // chunk-column hash plan (CSV/Parquet views) introduces a
        // WINDOW/STREAMING_WINDOW operator, and that Parquet column pruning
        // omits columns outside the chunk (`sparse`, `all_null`, `all_blank`).
        for (label, sql) in [
            ("rowid", &name_rowid_sql),
            ("row_hash_csv", &name_view_sql),
            ("row_hash_parquet", &pq_pruned_sql),
        ] {
            let explain_json: String = conn
                .query_row(&format!("EXPLAIN (FORMAT JSON) {sql}"), [], |r| r.get(1))
                .expect("explain sample query");
            assert!(
                !explain_json.contains("WINDOW"),
                "{label} sampling plan must not introduce a WINDOW/STREAMING_WINDOW operator: {explain_json}"
            );
            if label == "row_hash_parquet" {
                assert!(
                    explain_json.contains("\"id\"") && explain_json.contains("\"name\""),
                    "Parquet EXPLAIN JSON must list projected chunk columns so pruning check is non-vacuous: {explain_json}"
                );
                assert!(
                    !explain_json.contains("sparse") && !explain_json.contains("all_blank"),
                    "chunk-scoped hash on a Parquet view must preserve column pruning: {explain_json}"
                );
            }
        }

        conn.execute_batch("SET threads = 1;").expect("threads=1");
        let ref_name = run(&name_rowid_sql);
        let ref_id = run(&id_rowid_sql);
        let ref_sparse = run(&sparse_rowid_sql);
        let ref_dup = run(&dup_rowid_sql);
        let ref_view_name = run(&name_view_sql);
        let ref_dup_reservoir = FinetypeBundle::repeatable_reservoir_sample(
            &conn,
            "dup_status_csv",
            "status",
            "VARCHAR",
        )
        .expect("repeatable reservoir");

        assert_eq!(ref_name.len(), SAMPLE_ROWS);
        assert_eq!(ref_id.len(), SAMPLE_ROWS);
        assert_eq!(
            ref_sparse.len(),
            38,
            "sparse column with 38 non-null rows across 10k keeps all 38"
        );
        assert!(
            ref_name.iter().all(|v| !v.trim().is_empty()),
            "blank strings must be filtered out of the sample"
        );
        assert!(
            ref_id.iter().any(|v| v.parse::<u64>().unwrap() >= 5000),
            "hash-keyed sampling must span the table rather than taking only the head"
        );
        assert!(run(&all_null_sql).is_empty());
        assert!(run(&all_blank_sql).is_empty());

        // Heavily duplicated single-column table: both rowid sampling and the
        // view-level repeatable reservoir fallback must retain all 3 distinct
        // values rather than collapsing onto one repeated value.
        let dup_distinct: std::collections::HashSet<&str> =
            ref_dup.iter().map(String::as_str).collect();
        assert_eq!(
            dup_distinct.len(),
            3,
            "rowid sampling over a 3-value duplicate column must keep all 3 values: {dup_distinct:?}"
        );
        let res_distinct: std::collections::HashSet<&str> =
            ref_dup_reservoir.iter().map(String::as_str).collect();
        assert_eq!(
            res_distinct.len(),
            3,
            "repeatable reservoir over a 3-value duplicate CSV view must keep all 3 values: {res_distinct:?}"
        );

        conn.execute_batch("SET threads = 16; PRAGMA verify_parallelism;")
            .expect("threads=16 + verify_parallelism");
        for attempt in 0..10 {
            assert_eq!(
                run(&name_rowid_sql),
                ref_name,
                "VARCHAR rowid sample diverged on multi-threaded attempt {attempt}"
            );
            assert_eq!(
                run(&id_rowid_sql),
                ref_id,
                "BIGINT rowid sample diverged on multi-threaded attempt {attempt}"
            );
            assert_eq!(
                run(&sparse_rowid_sql),
                ref_sparse,
                "sparse rowid sample diverged on multi-threaded attempt {attempt}"
            );
            assert_eq!(
                run(&dup_rowid_sql),
                ref_dup,
                "duplicate-row rowid sample diverged on multi-threaded attempt {attempt}"
            );
            assert_eq!(
                run(&name_view_sql),
                ref_view_name,
                "CSV view row-hash sample diverged on multi-threaded attempt {attempt}"
            );
            let got_res = FinetypeBundle::repeatable_reservoir_sample(
                &conn,
                "dup_status_csv",
                "status",
                "VARCHAR",
            )
            .expect("repeatable reservoir at threads=16");
            assert_eq!(
                got_res, ref_dup_reservoir,
                "repeatable reservoir fallback diverged on multi-threaded attempt {attempt}"
            );
        }
    }

    #[test]
    fn skewed_distinct_row_view_triggers_no_reservoir_fallback() {
        let conn = Connection::open_in_memory().expect("in-memory duckdb");
        conn.execute_batch(
            "CREATE TABLE skewed AS \
             SELECT i AS id, \
                    CASE \
                        WHEN i % 100 < 98 THEN 'a' \
                        WHEN i % 100 = 98 THEN 'b' \
                        ELSE 'c' \
                    END AS flag \
             FROM range(10000) t(i); \
             CREATE VIEW skewed_view AS SELECT * FROM skewed; \
             CREATE TABLE dup_only AS \
             SELECT CASE i % 3 WHEN 0 THEN 'active' WHEN 1 THEN 'inactive' ELSE 'pending' END AS status \
             FROM range(10000) t(i); \
             CREATE VIEW dup_view AS SELECT * FROM dup_only;",
        )
        .expect("seed skewed and duplicate views");

        let sample = |view: &str, chunk_cols: &[&str], col: &str| {
            let sql = format!(
                "SELECT {} FROM (SELECT *, {} FROM {view})",
                FinetypeBundle::sample_sql(col, "VARCHAR"),
                sample_row_hash_key_sql(chunk_cols)
            );
            let mut stmt = conn.prepare(&sql).expect("prepare");
            let batches: Vec<_> = stmt.query_arrow([]).expect("query").collect();
            read_sample_cell(batches[0].column(0).as_ref(), 0).expect("read sample cell")
        };

        let (skew_vals, skew_keys) = sample("skewed_view", &["id", "flag"], "flag");
        assert_eq!(skew_vals.len(), SAMPLE_ROWS);
        assert_eq!(
            skew_keys, SAMPLE_ROWS,
            "distinct-row skewed view must report {SAMPLE_ROWS} distinct sample keys"
        );
        let view_ctx = TypingContext {
            row_position_keyed: false,
            distinct_estimate: 3,
        };
        assert!(
            !FinetypeBundle::should_fallback_to_reservoir(skew_vals.len(), skew_keys, view_ctx),
            "skewed column on a distinct-row view must not trigger a reservoir fallback scan"
        );

        let (dup_vals, dup_keys) = sample("dup_view", &["status"], "status");
        assert_eq!(dup_vals.len(), SAMPLE_ROWS);
        assert_eq!(
            dup_keys, 1,
            "single-column duplicate-row view must report 1 distinct sample key"
        );
        assert!(
            FinetypeBundle::should_fallback_to_reservoir(dup_vals.len(), dup_keys, view_ctx),
            "collapsed duplicate-row view must trigger the reservoir fallback"
        );
    }

    #[test]
    fn semantic_type_only_calls_labelled_usable() {
        let labelled = SemanticType::Labelled {
            label: "identity.person.email".into(),
            confidence: 0.9,
            check: ValueCheck::Checked {
                checked: 8,
                failed: 0,
            },
        };
        // Confidences here are arbitrary constructor arguments, not measured
        // ones — nothing in this test depends on their values, and no figure
        // in this module claims to be what a model returned.
        let unusable = SemanticType::Unusable {
            label: "identity.person.email".into(),
            confidence: 0.5,
            checked: 8,
            failed: 7,
            first_failure: None,
        };
        assert!(labelled.is_usable());
        assert!(!unusable.is_usable());
        assert!(!SemanticType::Unlabelled.is_usable());
        assert!(!SemanticType::NotAsked.is_usable());
        assert!(!SemanticType::Unanswered { reason: "x".into() }.is_usable());
        // Both carry the label; only one of them may be drawn from.
        assert_eq!(labelled.label(), Some("identity.person.email"));
        assert_eq!(unusable.label(), Some("identity.person.email"));
        assert_eq!(SemanticType::Unlabelled.label(), None);
    }

    #[test]
    fn bundle_is_found_beside_a_binary_and_under_app_resources() {
        let tmp = std::env::temp_dir().join(format!("bf-bundle-{}", std::process::id()));
        let tar = tmp.join("tarball");
        let app = tmp.join("Brightfield Studio.app");
        std::fs::create_dir_all(tar.join("finetype")).unwrap();
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::create_dir_all(app.join("Contents/Resources/finetype")).unwrap();
        std::fs::write(tar.join("finetype").join(EXTENSION_FILE), b"x").unwrap();
        std::fs::write(
            app.join("Contents/Resources/finetype").join(EXTENSION_FILE),
            b"x",
        )
        .unwrap();

        assert_eq!(
            bundle_beside(&tar.join("brightfield")),
            Some(tar.join("finetype"))
        );
        assert_eq!(
            bundle_beside(&app.join("Contents/MacOS/brightfield")),
            Some(app.join("Contents/MacOS/../Resources/finetype"))
        );
        assert_eq!(bundle_beside(&tmp.join("nowhere/brightfield")), None);
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn bundle_beside_finds_a_split_bundle() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("Brightfield Studio.app");
        let res = app.join("Contents/Resources/finetype");
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::create_dir_all(&res).unwrap();
        std::fs::write(res.join(SPLIT_LIBRARY_FILE), b"x").unwrap();
        std::fs::write(res.join(SPLIT_TRAILER_FILE), b"x").unwrap();

        assert_eq!(
            bundle_beside(&app.join("Contents/MacOS/brightfield")),
            Some(app.join("Contents/MacOS/../Resources/finetype"))
        );

        // Half a split bundle is still found, so opening it can say what is
        // missing.
        std::fs::remove_file(res.join(SPLIT_TRAILER_FILE)).unwrap();
        assert_eq!(
            bundle_beside(&app.join("Contents/MacOS/brightfield")),
            Some(app.join("Contents/MacOS/../Resources/finetype"))
        );
        std::fs::remove_file(res.join(SPLIT_LIBRARY_FILE)).unwrap();
        assert_eq!(bundle_beside(&app.join("Contents/MacOS/brightfield")), None);
    }

    #[test]
    fn a_split_bundle_missing_its_trailer_is_refused_by_name() {
        let conn = Connection::open_in_memory().expect("in-memory duckdb");
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(SPLIT_LIBRARY_FILE), b"a Mach-O").unwrap();
        let err = FinetypeBundle::open(dir.path(), &conn)
            .err()
            .expect("no trailer");
        assert!(err.contains(SPLIT_TRAILER_FILE), "{err}");

        // And the mirror case: a trailer whose library is gone.
        std::fs::remove_file(dir.path().join(SPLIT_LIBRARY_FILE)).unwrap();
        std::fs::write(dir.path().join(SPLIT_TRAILER_FILE), b"a trailer").unwrap();
        let err = FinetypeBundle::open(dir.path(), &conn)
            .err()
            .expect("no library");
        assert!(err.contains(SPLIT_LIBRARY_FILE), "{err}");
        assert!(!err.contains(EXTENSION_FILE), "{err}");
    }

    /// A split bundle as packaging lays it out: the library, its trailer, and
    /// the stamp the running DuckDB would accept unless `platform` says
    /// otherwise.
    fn split_bundle(conn: &Connection, platform: Option<&str>) -> tempfile::TempDir {
        let running: String = conn
            .query_row("SELECT * FROM pragma_platform()", [], |r| r.get(0))
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(SPLIT_LIBRARY_FILE), b"a Mach-O").unwrap();
        std::fs::write(
            dir.path().join(SPLIT_TRAILER_FILE),
            trailer(platform.unwrap_or(&running), "v1.0.0", "0.6.56", "C_STRUCT"),
        )
        .unwrap();
        dir
    }

    #[test]
    fn the_stamp_is_read_from_the_trailer_file_in_a_split_bundle() {
        let conn = Connection::open_in_memory().expect("in-memory duckdb");
        let dir = split_bundle(&conn, Some("nowhere_arch"));
        let err = FinetypeBundle::open(dir.path(), &conn)
            .err()
            .expect("wrong platform");
        assert!(err.contains("nowhere_arch"), "{err}");
        assert!(err.contains(SPLIT_TRAILER_FILE), "{err}");
        assert!(!err.contains("LOAD"), "it got as far as loading: {err}");
    }

    #[test]
    fn a_split_part_that_fails_the_manifest_is_refused_before_load() {
        let conn = Connection::open_in_memory().expect("in-memory duckdb");
        let dir = split_bundle(&conn, None);
        std::fs::write(
            dir.path().join(MANIFEST_FILE),
            format!("{}  {SPLIT_LIBRARY_FILE}\n", "0".repeat(64)),
        )
        .unwrap();
        let err = FinetypeBundle::open(dir.path(), &conn)
            .err()
            .expect("the library is not the packaged one");
        assert!(err.contains("is not the file that was packaged"), "{err}");
        assert!(err.contains(SPLIT_LIBRARY_FILE), "{err}");
    }

    #[test]
    fn a_split_bundle_whose_manifest_omits_a_part_is_refused_naming_it() {
        let conn = Connection::open_in_memory().expect("in-memory duckdb");
        let dir = split_bundle(&conn, None);
        let hash = |name: &str| -> String {
            conn.query_row(
                "SELECT lower(sha256(content)) FROM read_blob(?)",
                duckdb::params![dir.path().join(name).to_string_lossy().as_ref()],
                |r| r.get(0),
            )
            .unwrap()
        };
        let (library, trailer) = (hash(SPLIT_LIBRARY_FILE), hash(SPLIT_TRAILER_FILE));

        // Every line it has is true, but it says nothing about the trailer.
        std::fs::write(
            dir.path().join(MANIFEST_FILE),
            format!("{library}  {SPLIT_LIBRARY_FILE}\n"),
        )
        .unwrap();
        let err = FinetypeBundle::open(dir.path(), &conn)
            .err()
            .expect("the trailer is unrecorded");
        assert!(err.contains(MANIFEST_FILE), "{err}");
        assert!(err.contains(SPLIT_TRAILER_FILE), "{err}");

        std::fs::write(
            dir.path().join(MANIFEST_FILE),
            format!("{trailer}  {SPLIT_TRAILER_FILE}\n"),
        )
        .unwrap();
        let err = FinetypeBundle::open(dir.path(), &conn)
            .err()
            .expect("the library is unrecorded");
        assert!(err.contains(SPLIT_LIBRARY_FILE), "{err}");
    }

    /// A split bundle that passes the checks before the join is joined into a
    /// copy under the cache folder it is given, keyed by the joined bytes'
    /// hash, and that copy is what reaches `LOAD`. The parts here are not a
    /// real extension, so the `LOAD` fails, and its error names the copy.
    #[test]
    fn a_split_bundle_is_loaded_from_its_joined_copy_in_the_cache() {
        use sha2::{Digest, Sha256};

        let conn = Connection::open_in_memory().expect("in-memory duckdb");
        let dir = split_bundle(&conn, None);
        let model = dir.path().join(MODEL_DIR);
        std::fs::create_dir_all(&model).unwrap();
        std::fs::write(model.join("model.safetensors"), b"weights").unwrap();
        std::fs::write(
            model.join(LABEL_MAP_FILE),
            r#"["identity.person.email", "representation.text.plain_text"]"#,
        )
        .unwrap();
        std::fs::write(dir.path().join(SCHEMA_CATALOGUE), CATALOGUE).unwrap();

        // A manifest over both parts, so the join runs against recorded hashes
        // as it does in a packaged app.
        let hash = |name: &str| -> String {
            conn.query_row(
                "SELECT lower(sha256(content)) FROM read_blob(?)",
                duckdb::params![dir.path().join(name).to_string_lossy().as_ref()],
                |r| r.get(0),
            )
            .unwrap()
        };
        std::fs::write(
            dir.path().join(MANIFEST_FILE),
            format!(
                "{}  {SPLIT_LIBRARY_FILE}\n{}  {SPLIT_TRAILER_FILE}\n",
                hash(SPLIT_LIBRARY_FILE),
                hash(SPLIT_TRAILER_FILE)
            ),
        )
        .unwrap();

        let mut joined = std::fs::read(dir.path().join(SPLIT_LIBRARY_FILE)).unwrap();
        joined.extend_from_slice(&std::fs::read(dir.path().join(SPLIT_TRAILER_FILE)).unwrap());
        let key: String = Sha256::digest(&joined)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();

        let cache = tempfile::tempdir().unwrap();
        let root = cache.path().join("finetype");
        let err = FinetypeBundle::open_with_cache_root(dir.path(), &conn, || Ok(root.clone()))
            .err()
            .expect("synthesised parts are not an extension DuckDB can load");

        let copy = root.join(&key).join(EXTENSION_FILE);
        assert_eq!(
            std::fs::read(&copy).expect("the joined copy is written under the given root"),
            joined
        );
        assert!(err.contains(": LOAD: "), "it failed before loading: {err}");
        assert!(
            err.contains(copy.to_string_lossy().as_ref()),
            "the LOAD was not of the cache copy: {err}"
        );
    }

    #[test]
    fn verified_model_dir_checks_manifest_in_rust_and_refuses_tampering() {
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join(MODEL_DIR);
        std::fs::create_dir_all(&model).unwrap();
        std::fs::write(model.join("model.safetensors"), b"model-weights").unwrap();
        std::fs::write(model.join(LABEL_MAP_FILE), b"[\"a.b.c\"]").unwrap();

        // No manifest passes (local contributor bundle).
        assert_eq!(verified_model_dir(dir.path()), Ok(model.clone()));

        // Matching manifest passes without opening DuckDB.
        let weights_hash = hash_file_sha256(&model.join("model.safetensors")).unwrap();
        let labels_hash = hash_file_sha256(&model.join(LABEL_MAP_FILE)).unwrap();
        std::fs::write(
            dir.path().join(MANIFEST_FILE),
            format!(
                "{weights_hash}  {MODEL_DIR}/model.safetensors\n{labels_hash}  {MODEL_DIR}/{LABEL_MAP_FILE}\n"
            ),
        )
        .unwrap();
        assert_eq!(verified_model_dir(dir.path()), Ok(model.clone()));

        // A manifest that names no model file is refused as unchecked.
        std::fs::write(
            dir.path().join(MANIFEST_FILE),
            format!("{weights_hash}  {SCHEMA_CATALOGUE}\n"),
        )
        .unwrap();
        let unchecked = verified_model_dir(dir.path()).expect_err("unchecked model");
        assert!(unchecked.contains("model is unchecked"), "{unchecked}");

        // Tampered weights are refused naming the file.
        std::fs::write(
            dir.path().join(MANIFEST_FILE),
            format!("{weights_hash}  {MODEL_DIR}/model.safetensors\n"),
        )
        .unwrap();
        std::fs::write(model.join("model.safetensors"), b"tampered").unwrap();
        let tampered = verified_model_dir(dir.path()).expect_err("tampered weights");
        assert!(
            tampered.contains("not the file that was packaged"),
            "{tampered}"
        );
    }
}
