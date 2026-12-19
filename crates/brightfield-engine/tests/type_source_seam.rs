//! The seam is one seam: a type source that is not FineType reaches every
//! caller unchanged.
//!
//! This is the test behind "swappable without touching any caller". It needs
//! no bundle, no extension and no model — which is the point. If the label
//! path from `TypeSource` to `ColumnProfile::semantic` had FineType baked into
//! it anywhere, a source that has never heard of FineType could not travel it,
//! and this file would not compile or would not pass.
//!
//! What it does NOT prove: that a non-SQL type source could be swapped in.
//! `TypeSource::typing_expr` hands back a SQL aggregate expression so the
//! typing can ride the profiling pass that already exists, and a source with
//! no SQL to offer cannot implement it. The stub below is still SQL — it is a
//! different ANSWER, not a different mechanism.

use std::sync::Arc;

use brightfield_engine::semantic::{OpenTypeSource, TypeSource, TypeSourceSpec};
use brightfield_engine::{Engine, LoadOptions, ProfileOutcome, SemanticType, ValueCheck};
use brightfield_spec::analysis::analyse_spec;
use brightfield_spec::{parse_spec, Format};
use duckdb::arrow::array::Array;
use duckdb::Connection;

const FIXTURE: &str = r#"
data:
  things:
    - { name: "one", n: 1, tags: ["a"] }
    - { name: "two", n: 2, tags: ["b"] }
plot:
  - mark: dot
    data: { from: things }
"#;

/// A type source with nothing behind it but a rule: a column is what its
/// DuckDB type is, spelled backwards.
///
/// Deliberately absurd. A plausible stub could be passing because the real
/// path leaked through; nothing produces `RAHCRAV` by accident.
struct Backwards;

impl TypeSource for Backwards {
    fn name(&self) -> &str {
        "backwards"
    }

    fn typing_expr(&self, column: &str, duckdb_type: &str) -> Result<String, String> {
        if duckdb_type.contains('[') {
            return Err("this source does not read list columns".to_string());
        }
        // It still has to be a SQL aggregate over the column, because that is
        // what the seam asks for — but the ANSWER owes nothing to the values.
        let reversed: String = duckdb_type.chars().rev().collect();
        let literal = reversed.replace('\'', "''");
        let c = column.replace('"', "\"\"");
        Ok(format!(
            "any_value('{literal}') FILTER (WHERE \"{c}\" IS NOT NULL)"
        ))
    }

    fn read_and_check(
        &self,
        _conn: &Connection,
        _view: &str,
        _column: &str,
        cell: &dyn Array,
        row: usize,
    ) -> SemanticType {
        let label = cell
            .as_any()
            .downcast_ref::<duckdb::arrow::array::StringArray>()
            .filter(|a| !a.is_null(row))
            .map(|a| a.value(row).to_string());
        match label {
            None => SemanticType::Unlabelled,
            Some(label) => SemanticType::Labelled {
                label,
                confidence: 1.0,
                check: ValueCheck::NoConstraint,
            },
        }
    }
}

struct OpenBackwards;

impl OpenTypeSource for OpenBackwards {
    fn open(&self, _conn: &Connection) -> Result<Box<dyn TypeSource>, String> {
        Ok(Box::new(Backwards))
    }
}

/// The same source, declaring that it would load an unsigned extension.
struct OpenBackwardsNative;

impl OpenTypeSource for OpenBackwardsNative {
    fn open(&self, _conn: &Connection) -> Result<Box<dyn TypeSource>, String> {
        Ok(Box::new(Backwards))
    }
    fn needs_unsigned_extensions(&self) -> bool {
        true
    }
}

/// The unsigned-extension restriction follows the DECLARATION, not FineType.
///
/// Two specs opening the identical source, differing only in that answer: the
/// one that says it needs signature checking off is refused on a session that
/// could still fetch, and the one that does not is not. Without this the
/// restriction could quietly be a special case for `TypeSourceSpec::Bundle`,
/// which would leave the next native source to rediscover the hazard.
#[test]
#[cfg_attr(
    feature = "managed-duckdb",
    ignore = "the full edition's extension loading; built_in_extensions.rs tests the managed library's"
)]
fn the_unsigned_extension_restriction_follows_what_a_source_declares() {
    let load = |spec: TypeSourceSpec| -> (Option<String>, Option<String>, String) {
        let parsed = parse_spec(FIXTURE, Format::Yaml).expect("the fixture parses");
        let analysis = analyse_spec(&parsed.spec).expect("the fixture analyses");
        let options = LoadOptions {
            type_source: Some(spec),
            ..LoadOptions::default() // NetworkPolicy::Auto
        };
        let session = Engine::new()
            .load_spec_with(parsed.spec, analysis, None, &options)
            .expect("the fixture loads")
            .session;
        (
            session.type_source_name().map(str::to_string),
            session.type_source_error().map(str::to_string),
            session
                .duckdb_setting("autoinstall_known_extensions")
                .expect("read the setting"),
        )
    };

    let (name, err, autoinstall) = load(TypeSourceSpec::Other(Arc::new(OpenBackwards)));
    assert_eq!(name.as_deref(), Some("backwards"));
    assert_eq!(
        err, None,
        "a source that loads nothing native was restricted"
    );
    assert_eq!(
        autoinstall, "true",
        "a source that loads nothing native cost the session its acquisition"
    );

    // The one that declares it needs signature checking off opens too — and
    // pays for it: the session can no longer acquire an extension.
    let (name, err, autoinstall) = load(TypeSourceSpec::Other(Arc::new(OpenBackwardsNative)));
    assert_eq!(name.as_deref(), Some("backwards"));
    assert_eq!(err, None);
    assert_eq!(
        autoinstall, "false",
        "a source that needs signature checking off kept its acquisition"
    );

    assert!(TypeSourceSpec::Bundle("/nowhere".into()).needs_unsigned_extensions());
    assert!(!TypeSourceSpec::Other(Arc::new(OpenBackwards)).needs_unsigned_extensions());
}

#[test]
fn a_type_source_that_is_not_finetype_reaches_the_column_profile_unchanged() {
    let parsed = parse_spec(FIXTURE, Format::Yaml).expect("the fixture parses");
    let analysis = analyse_spec(&parsed.spec).expect("the fixture analyses");
    let options = LoadOptions {
        type_source: Some(TypeSourceSpec::Other(Arc::new(OpenBackwards))),
        ..LoadOptions::default()
    };
    let session = Engine::new()
        .load_spec_with(parsed.spec, analysis, None, &options)
        .expect("the fixture loads")
        .session;

    assert_eq!(
        session.type_source_name(),
        Some("backwards"),
        "the engine reports whatever came up, not what it expected"
    );
    assert_eq!(session.type_source_error(), None);

    let columns = match session
        .profile_sources()
        .into_iter()
        .find(|p| p.name == "things")
        .expect("one source")
        .outcome
    {
        ProfileOutcome::Profiled { columns, .. } => columns,
        other => panic!("expected a profiled source, got {other:?}"),
    };

    let by_name = |n: &str| {
        columns
            .iter()
            .find(|c| c.name == n)
            .unwrap_or_else(|| panic!("no column {n}"))
            .clone()
    };

    let name = by_name("name");
    assert_eq!(name.type_name, "VARCHAR");
    assert_eq!(
        name.semantic,
        SemanticType::Labelled {
            label: "RAHCRAV".to_string(),
            confidence: 1.0,
            check: ValueCheck::NoConstraint,
        },
        "the stub's answer did not survive the trip to ColumnProfile"
    );

    let n = by_name("n");
    assert_eq!(
        n.semantic.label(),
        Some(n.type_name.chars().rev().collect::<String>().as_str()),
        "the label is this source's own function of the column, per column"
    );

    // A column the source declines is Unanswered, carrying ITS words — not
    // Unlabelled, and not the engine's paraphrase.
    match by_name("tags").semantic {
        SemanticType::Unanswered { reason } => {
            assert_eq!(reason, "this source does not read list columns");
        }
        other => panic!("expected the source's own refusal, got {other:?}"),
    }

    // Everything the profile said before a type source existed still holds:
    // the semantic pass is additive, not a replacement.
    assert_eq!(name.non_null, 2);
    assert_eq!(name.nulls, 0);
    assert_eq!(n.min.as_deref(), Some("1"));
    assert_eq!(n.max.as_deref(), Some("2"));
}

/// A column with a given label is not asked of the type source, and is
/// labelled with what it was given, with or without a source behind it.
#[test]
fn a_given_label_is_not_asked_of_the_type_source() {
    let load = |type_source: Option<TypeSourceSpec>| {
        let parsed = parse_spec(FIXTURE, Format::Yaml).expect("the fixture parses");
        let analysis = analyse_spec(&parsed.spec).expect("the fixture analyses");
        let options = LoadOptions {
            type_source,
            given_labels: [("name".to_string(), "given.label".to_string())].into(),
            ..LoadOptions::default()
        };
        let session = Engine::new()
            .load_spec_with(parsed.spec, analysis, None, &options)
            .expect("the fixture loads")
            .session;
        match session
            .profile_sources()
            .into_iter()
            .find(|p| p.name == "things")
            .expect("one source")
            .outcome
        {
            ProfileOutcome::Profiled { columns, .. } => columns,
            other => panic!("expected a profiled source, got {other:?}"),
        }
    };
    let given = SemanticType::Labelled {
        label: "given.label".to_string(),
        confidence: 1.0,
        check: ValueCheck::Given,
    };

    let columns = load(Some(TypeSourceSpec::Other(Arc::new(OpenBackwards))));
    let semantic = |n: &str| {
        columns
            .iter()
            .find(|c| c.name == n)
            .unwrap()
            .semantic
            .clone()
    };
    // The stub would have answered `RAHCRAV` had it been asked.
    assert_eq!(semantic("name"), given);
    assert_eq!(semantic("n").label(), Some("REGETNI"));

    let columns = load(None);
    let semantic = |n: &str| {
        columns
            .iter()
            .find(|c| c.name == n)
            .unwrap()
            .semantic
            .clone()
    };
    assert_eq!(semantic("name"), given);
    assert_eq!(semantic("n"), SemanticType::NotAsked);
}

/// A type source that requests [`brightfield_engine::semantic::SAMPLE_KEY_COLUMN`]
/// and hashes the ordered sample it receives into a label, exercising the
/// deterministic sampling seam end-to-end without requiring a FineType bundle.
struct SampleDigest;

impl TypeSource for SampleDigest {
    fn name(&self) -> &str {
        "sample-digest"
    }

    fn needs_sample_key(&self) -> bool {
        true
    }

    fn typing_expr(&self, column: &str, duckdb_type: &str) -> Result<String, String> {
        Ok(brightfield_engine::semantic::FinetypeBundle::sample_sql(
            column,
            duckdb_type,
        ))
    }

    fn read_and_check(
        &self,
        _conn: &Connection,
        _view: &str,
        _column: &str,
        cell: &dyn Array,
        row: usize,
    ) -> SemanticType {
        let Some(st) = cell
            .as_any()
            .downcast_ref::<duckdb::arrow::array::StructArray>()
        else {
            return SemanticType::Unanswered {
                reason: format!("expected StructArray, got {:?}", cell.data_type()),
            };
        };
        let Some(list) = st
            .column(0)
            .as_any()
            .downcast_ref::<duckdb::arrow::array::ListArray>()
        else {
            return SemanticType::Unanswered {
                reason: format!(
                    "expected ListArray in struct field 0, got {:?}",
                    st.column(0).data_type()
                ),
            };
        };
        if list.is_null(row) {
            return SemanticType::Unlabelled;
        }
        let values = list.value(row);
        let Some(strings) = values
            .as_any()
            .downcast_ref::<duckdb::arrow::array::StringArray>()
        else {
            return SemanticType::Unanswered {
                reason: format!(
                    "expected StringArray elements, got {:?}",
                    values.data_type()
                ),
            };
        };
        let joined = (0..strings.len())
            .map(|i| strings.value(i))
            .collect::<Vec<_>>()
            .join("\x1f");
        SemanticType::Labelled {
            label: joined,
            confidence: 1.0,
            check: ValueCheck::NoConstraint,
        }
    }
}

struct OpenSampleDigest;

impl OpenTypeSource for OpenSampleDigest {
    fn open(&self, _conn: &Connection) -> Result<Box<dyn TypeSource>, String> {
        Ok(Box::new(SampleDigest))
    }
}

/// A sample-keyed type source stays within [`brightfield_engine::profile::SCANS_PER_SOURCE`]
/// and receives the exact same ordered 100-value sample across repeated cold
/// opens of a multi-vector CSV (both materialised and view-backed).
#[test]
fn sample_keyed_type_source_is_deterministic_across_opens_and_within_scan_bound() {
    let dir = tempfile::tempdir().expect("tempdir");
    let csv = dir.path().join("facilities.csv");
    let mut text = String::from("id,name,city,country,altitude\n");
    // 5,000 rows spans multiple DuckDB vectors (2,048 rows/vector) so parallel
    // scans exercise multi-threaded partitioning and combine.
    for i in 0..5_000usize {
        text.push_str(&format!(
            "{i},\"Regional Airport {i}\",\"City {}\",\"Country {}\",{}\n",
            i % 250,
            i % 40,
            (i * 17) % 9000
        ));
    }
    std::fs::write(&csv, text).expect("write facilities.csv");

    let spec_yaml = format!(
        "data:\n  facilities:\n    file: '{}'\n",
        csv.to_string_lossy().replace('\'', "''")
    );
    let open_once = |materialise: bool, count_scans: bool| {
        let parsed = parse_spec(&spec_yaml, Format::Yaml).expect("parse");
        let analysis = analyse_spec(&parsed.spec).expect("analyse");
        let options = LoadOptions {
            type_source: Some(TypeSourceSpec::Other(Arc::new(OpenSampleDigest))),
            ..LoadOptions::default()
        };
        let mut session = Engine::new()
            .load_spec_with(parsed.spec, analysis, None, &options)
            .expect("load")
            .session;
        if materialise {
            session
                .materialise_source("facilities", 128 * 1024 * 1024)
                .expect("materialise");
        }
        let profiles = if count_scans {
            let (profiles, tally) = session.profile_sources_counting_scans();
            assert!(
                tally
                    .scans()
                    .is_some_and(|n| n <= brightfield_engine::profile::SCANS_PER_SOURCE),
                "sample-keyed profile pass exceeded SCANS_PER_SOURCE: {:#?}",
                tally.statements
            );
            profiles
        } else {
            session.profile_sources()
        };
        match profiles
            .into_iter()
            .find(|p| p.name == "facilities")
            .expect("source")
            .outcome
        {
            ProfileOutcome::Profiled { columns, .. } => columns
                .into_iter()
                .map(|c| (c.name, c.semantic))
                .collect::<Vec<_>>(),
            other => panic!("expected profiled source, got {other:?}"),
        }
    };

    let materialised_first = open_once(true, true);
    let view_first = open_once(false, true);
    for sample in [&materialised_first, &view_first] {
        for (name, sem) in sample {
            let label = sem
                .label()
                .unwrap_or_else(|| panic!("{name} got no sample"));
            assert_eq!(
                label.split('\x1f').count(),
                brightfield_engine::semantic::SAMPLE_ROWS,
                "{name} did not receive a full deterministic sample"
            );
        }
    }
    assert_eq!(open_once(true, false), materialised_first);
    assert_eq!(open_once(false, false), view_first);

    // A single-column duplicate-heavy CSV (3 values repeated across 5,000 rows)
    // opened materialised uses `rowid` so its 100-value sample retains all 3
    // values identically across repeated cold opens.
    let dup_csv = dir.path().join("dup_status.csv");
    let mut dup_text = String::from("status\n");
    for i in 0..5_000usize {
        dup_text.push_str(match i % 3 {
            0 => "active\n",
            1 => "inactive\n",
            _ => "pending\n",
        });
    }
    std::fs::write(&dup_csv, dup_text).expect("write dup_status.csv");
    let dup_yaml = format!(
        "data:\n  dup_status:\n    file: '{}'\n",
        dup_csv.to_string_lossy().replace('\'', "''")
    );
    let open_dup = || {
        let parsed = parse_spec(&dup_yaml, Format::Yaml).expect("parse");
        let analysis = analyse_spec(&parsed.spec).expect("analyse");
        let options = LoadOptions {
            type_source: Some(TypeSourceSpec::Other(Arc::new(OpenSampleDigest))),
            ..LoadOptions::default()
        };
        let mut session = Engine::new()
            .load_spec_with(parsed.spec, analysis, None, &options)
            .expect("load")
            .session;
        session
            .materialise_source("dup_status", 128 * 1024 * 1024)
            .expect("materialise");
        match session
            .profile_sources()
            .into_iter()
            .find(|p| p.name == "dup_status")
            .expect("source")
            .outcome
        {
            ProfileOutcome::Profiled { columns, .. } => columns[0]
                .semantic
                .label()
                .expect("status sample")
                .to_string(),
            other => panic!("expected profiled source, got {other:?}"),
        }
    };
    let dup_a = open_dup();
    let dup_b = open_dup();
    assert_eq!(dup_a, dup_b);
    let distinct: std::collections::HashSet<&str> = dup_a.split('\x1f').collect();
    assert_eq!(
        distinct.len(),
        3,
        "materialised duplicate-row sample must preserve all 3 values: {distinct:?}"
    );
}

struct OpenSampleDigestWithThreads(u32);

impl OpenTypeSource for OpenSampleDigestWithThreads {
    fn open(&self, conn: &Connection) -> Result<Box<dyn TypeSource>, String> {
        conn.execute_batch(&format!("SET threads = {};", self.0))
            .map_err(|e| e.to_string())?;
        if self.0 > 1 {
            conn.execute_batch("PRAGMA verify_parallelism;")
                .map_err(|e| e.to_string())?;
        }
        Ok(Box::new(SampleDigest))
    }
}

/// A materialised CSV carrying a user `VARCHAR` column named `rowid` (which
/// hides DuckDB's `rowid` pseudocolumn) still profiles cleanly via chunk-column
/// hashing and produces the exact same sample at `threads = 1` and
/// `threads = 16`.
#[test]
fn materialised_csv_with_varchar_rowid_column_profiles_deterministically() {
    let dir = tempfile::tempdir().expect("tempdir");
    let csv = dir.path().join("with_rowid.csv");
    let mut text = String::from("rowid,label\n");
    for i in 0..5_000usize {
        text.push_str(&format!("row-{i:05},item-{}\n", i % 500));
    }
    std::fs::write(&csv, text).expect("write with_rowid.csv");

    let spec_yaml = format!(
        "data:\n  t:\n    file: '{}'\n",
        csv.to_string_lossy().replace('\'', "''")
    );
    let profile_with_threads = |threads: u32| {
        let parsed = parse_spec(&spec_yaml, Format::Yaml).expect("parse");
        let analysis = analyse_spec(&parsed.spec).expect("analyse");
        let options = LoadOptions {
            type_source: Some(TypeSourceSpec::Other(Arc::new(
                OpenSampleDigestWithThreads(threads),
            ))),
            ..LoadOptions::default()
        };
        let mut session = Engine::new()
            .load_spec_with(parsed.spec, analysis, None, &options)
            .expect("load")
            .session;
        session
            .materialise_source("t", 128 * 1024 * 1024)
            .expect("materialise");
        match session
            .profile_sources()
            .into_iter()
            .find(|p| p.name == "t")
            .expect("source")
            .outcome
        {
            ProfileOutcome::Profiled { columns, .. } => columns
                .into_iter()
                .map(|c| (c.name, c.semantic))
                .collect::<Vec<_>>(),
            other => panic!("expected profiled source with VARCHAR rowid column, got {other:?}"),
        }
    };

    let single = profile_with_threads(1);
    assert_eq!(single.len(), 2);
    for (col, sem) in &single {
        let label = sem.label().unwrap_or_else(|| panic!("{col} got no sample"));
        assert_eq!(
            label.split('\x1f').count(),
            brightfield_engine::semantic::SAMPLE_ROWS
        );
    }
    assert_eq!(profile_with_threads(16), single);
}

struct SampleKeyProbe;

impl TypeSource for SampleKeyProbe {
    fn name(&self) -> &str {
        "sample-key-probe"
    }

    fn needs_sample_key(&self) -> bool {
        true
    }

    fn typing_expr(&self, column: &str, duckdb_type: &str) -> Result<String, String> {
        Ok(brightfield_engine::semantic::FinetypeBundle::sample_sql(
            column,
            duckdb_type,
        ))
    }

    fn read_and_check(
        &self,
        _conn: &Connection,
        _view: &str,
        _column: &str,
        _cell: &dyn Array,
        _row: usize,
    ) -> SemanticType {
        SemanticType::Unlabelled
    }

    fn read_and_check_with_context(
        &self,
        _conn: &Connection,
        _view: &str,
        _column: &str,
        _duckdb_type: &str,
        cell: &dyn Array,
        row: usize,
        ctx: brightfield_engine::semantic::TypingContext,
    ) -> SemanticType {
        let Some(st) = cell
            .as_any()
            .downcast_ref::<duckdb::arrow::array::StructArray>()
        else {
            return SemanticType::Unanswered {
                reason: format!("expected StructArray, got {:?}", cell.data_type()),
            };
        };
        let len = st
            .column(0)
            .as_any()
            .downcast_ref::<duckdb::arrow::array::ListArray>()
            .map_or(0, |list| {
                if list.is_null(row) {
                    0
                } else {
                    list.value(row).len()
                }
            });
        let keys = st
            .column(1)
            .as_any()
            .downcast_ref::<duckdb::arrow::array::Int64Array>()
            .map_or(0, |a| a.value(row));
        SemanticType::Labelled {
            label: format!(
                "pos={};keys={keys};len={len};distinct={}",
                ctx.row_position_keyed, ctx.distinct_estimate
            ),
            confidence: 1.0,
            check: ValueCheck::NoConstraint,
        }
    }
}

struct OpenSampleKeyProbe;

impl OpenTypeSource for OpenSampleKeyProbe {
    fn open(&self, _conn: &Connection) -> Result<Box<dyn TypeSource>, String> {
        Ok(Box::new(SampleKeyProbe))
    }
}

/// On a 65-column CSV view whose 65th column is skewed and low-cardinality on
/// distinct rows, balanced chunking (33 + 32) and narrow-subset hash padding
/// keep `distinct_keys == SAMPLE_ROWS` for both full profiling and single-column
/// `profile_columns_with`, preventing spurious duplicate-key reservoir fallbacks.
#[test]
fn wide_view_and_narrow_subset_avoid_spurious_reservoir_fallback() {
    let dir = tempfile::tempdir().expect("tempdir");
    let csv = dir.path().join("wide.csv");
    let mut text = String::new();
    for c in 0..64 {
        text.push_str(&format!("c{c},"));
    }
    text.push_str("status\n");
    for i in 0..5_000usize {
        for c in 0..64 {
            // Put distinct per-row values in both chunks so balanced chunking
            // (33 + 32) has distinct rows in chunk 1 as well as chunk 0.
            let val = if c == 0 || c == 33 { i } else { i % 17 };
            text.push_str(&format!("{val},"));
        }
        let status = match i % 100 {
            0 => "inactive",
            1 => "pending",
            _ => "active",
        };
        text.push_str(status);
        text.push('\n');
    }
    std::fs::write(&csv, text).expect("write wide.csv");

    let spec_yaml = format!(
        "data:\n  wide:\n    file: '{}'\n",
        csv.to_string_lossy().replace('\'', "''")
    );
    let parsed = parse_spec(&spec_yaml, Format::Yaml).expect("parse");
    let analysis = analyse_spec(&parsed.spec).expect("analyse");
    let options = LoadOptions {
        type_source: Some(TypeSourceSpec::Other(Arc::new(OpenSampleKeyProbe))),
        ..LoadOptions::default()
    };
    let mut session = Engine::new()
        .load_spec_with(parsed.spec, analysis, None, &options)
        .expect("load")
        .session;

    let expected_view = format!(
        "pos=false;keys={};len={};distinct=3",
        brightfield_engine::semantic::SAMPLE_ROWS,
        brightfield_engine::semantic::SAMPLE_ROWS
    );

    // Full 65-column view profile: balanced 33 + 32 chunks keep distinct keys
    // at 100 on column 65 (`status`) instead of collapsing to 1.
    let full = match session
        .profile_sources()
        .into_iter()
        .find(|p| p.name == "wide")
        .expect("wide source")
        .outcome
    {
        ProfileOutcome::Profiled { columns, .. } => columns,
        other => panic!("expected profiled wide view, got {other:?}"),
    };
    assert_eq!(full.len(), 65);
    assert_eq!(full[64].name, "status");
    assert_eq!(full[64].semantic.label(), Some(expected_view.as_str()));

    // Narrow 1-column subset request (`profile_columns_with`) on the same view:
    // pads hashed columns from the source schema up to 64 so `status` still
    // sees 100 distinct keys rather than collapsing on `hash(status)`.
    let (subset, _) = session
        .profile_columns_with("wide", &["status".to_string()], &[])
        .expect("subset profile");
    assert_eq!(subset.len(), 1);
    assert_eq!(subset[0].name, "status");
    assert_eq!(subset[0].semantic.label(), Some(expected_view.as_str()));

    // Once materialised, the same table switches to `rowid` position keys.
    session
        .materialise_source("wide", 128 * 1024 * 1024)
        .expect("materialise");
    let (mat_subset, _) = session
        .profile_columns_with("wide", &["status".to_string()], &[])
        .expect("materialised subset profile");
    let expected_mat = format!(
        "pos=true;keys={};len={};distinct=3",
        brightfield_engine::semantic::SAMPLE_ROWS,
        brightfield_engine::semantic::SAMPLE_ROWS
    );
    assert_eq!(mat_subset[0].semantic.label(), Some(expected_mat.as_str()));
}
