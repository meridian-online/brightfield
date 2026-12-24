//! End-to-end Protocol tests for `join_sync`: materialising Model joins,
//! pre-join key-cleaning steps, schema-guarded in-place rewrites, rollback on
//! rewrite failure, drop guards, and Grid-to-Model sync.

use std::path::Path;

use brightfield_engine::join_profile::JoinKind;
use brightfield_model::panel_capture::table_dashboard_file;
use brightfield_ossie::{
    Dataset, DatasetMeta, DecidedBy, Evidence, Field, FieldMeta, Grade, KeyCleaning, KeyMapping,
    KeyNormalise, Model, ModelMeta, Relationship, RelationshipMeta, Role, Verified,
};
use brightfield_shell::join_sql::{
    parse_brightfield_join_header, parse_join_step_metadata, BrightfieldJoinHeader,
    BRIGHTFIELD_JOIN_HEADER,
};
use brightfield_shell::join_sync::{
    check_rewrite_schema_guard, drop_model_join_plan, header_from_recorded_step,
    materialise_model_join, record_grid_join_with_cleaning, recorded_step_matches_relationship,
    remove_materialised_join_steps, rewrite_committed_join, rewrite_committed_join_with_remover,
    sync_grid_join_to_model, JoinCommitConfig, SchemaGuardResult,
};
use brightfield_shell::operation::StepRemoval;
use brightfield_shell::run::Runner;

fn test_runner() -> Runner {
    Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))
}

fn make_field(name: &str) -> Field {
    Field {
        name: name.to_string(),
        expression_sql: name.to_string(),
        dialects: Vec::new(),
        dialects_only: false,
        datatype: None,
        meta: FieldMeta {
            finetype: None,
            decided_by: DecidedBy::Analyst,
            other: serde_json::Map::new(),
        },
        extras: Default::default(),
        other_extensions: Vec::new(),
    }
}

fn make_dataset(name: &str, cols: &[&str], role: Role) -> Dataset {
    Dataset {
        name: name.to_string(),
        description: None,
        metrics: Vec::new(),
        source: format!("{name}.csv"),
        primary_key: Vec::new(),
        fields: cols.iter().map(|c| make_field(c)).collect(),
        meta: DatasetMeta {
            role,
            role_evidence: Vec::new(),
            role_scores: None,
            folded_into: None,
            fold_column: None,
            combined_into: None,
            combination: None,
            excluded: false,
            decided_by: DecidedBy::Analyst,
            source_file: format!("{name}.csv"),
            source_part: None,
            rows: None,
            other: serde_json::Map::new(),
        },
        extras: Default::default(),
        other_extensions: Vec::new(),
    }
}

fn make_model_meta() -> ModelMeta {
    ModelMeta {
        generator: "test".to_string(),
        pass: None,
        typing: None,
        sample_rows: None,
        rejected: Vec::new(),
        skipped_sources: Vec::new(),
        other: serde_json::Map::new(),
    }
}

fn make_relationship(
    name: &str,
    from: &str,
    to: &str,
    from_cols: &[&str],
    to_cols: &[&str],
) -> Relationship {
    Relationship {
        name: name.to_string(),
        from: from.to_string(),
        to: to.to_string(),
        from_columns: from_cols.iter().map(|s| (*s).to_string()).collect(),
        to_columns: to_cols.iter().map(|s| (*s).to_string()).collect(),
        meta: RelationshipMeta {
            grade: Grade::Likely,
            evidence: Evidence {
                value_overlap: 1.0,
                orphans: 0,
                child_rows: 4,
                child_type: Some("VARCHAR".to_string()),
                parent_type: Some("VARCHAR".to_string()),
                types_agree: true,
                name_similarity: 0.5,
                parent_duplicates: 0,
                other: serde_json::Map::new(),
            },
            cardinality: "N:1".to_string(),
            verified: Verified::Full,
            decided_by: DecidedBy::Analyst,
            warning: None,
            materialised_step: None,
            join_kind: None,
            prefix: None,
            left_clean_step: None,
            right_clean_step: None,
            key_cleaning: None,
            other: serde_json::Map::new(),
        },
        extras: Default::default(),
        other_extensions: Vec::new(),
    }
}

fn seed_world_cities_protocol(dir: &Path, runner: &Runner) -> Model {
    std::fs::create_dir_all(dir.join("models")).expect("create models dir");
    std::fs::write(
        dir.join("models/01_world_cities.sql"),
        "CREATE OR REPLACE TABLE \"world_cities\" AS\n\
         SELECT * FROM (VALUES\n\
           ('Paris', 'France'),\n\
           ('New York', 'United States'),\n\
           ('Berlin', ' germany '),\n\
           ('Pristina', 'XK')\n\
         ) AS t(city, country);\n",
    )
    .expect("write world_cities sql");
    std::fs::write(
        dir.join("models/02_countries.sql"),
        "CREATE OR REPLACE TABLE \"countries\" AS\n\
         SELECT * FROM (VALUES\n\
           ('France', 'Europe'),\n\
           ('United States of America', 'Americas'),\n\
           ('Germany', 'Europe')\n\
         ) AS t(name, region);\n",
    )
    .expect("write countries sql");
    std::fs::write(
        dir.join("arcform.yaml"),
        "name: world_cities_test\nengine: duckdb\nsteps:\n\
         \x20 - name: world_cities\n    sql: models/01_world_cities.sql\n\
         \x20 - name: countries\n    sql: models/02_countries.sql\n",
    )
    .expect("write arcform.yaml");
    let model = Model {
        name: "world_cities_test".to_string(),
        description: None,
        metrics: Vec::new(),
        datasets: vec![
            make_dataset("world_cities", &["city", "country"], Role::Event),
            make_dataset("countries", &["name", "region"], Role::Reference),
        ],
        relationships: vec![make_relationship(
            "world_cities_countries",
            "world_cities",
            "countries",
            &["country"],
            &["name"],
        )],
        meta: make_model_meta(),
        extras: Default::default(),
        other_extensions: Vec::new(),
    };
    brightfield_shell::discovery::write_model_file(dir, &brightfield_ossie::write(&model))
        .expect("write model.ossie.yaml");
    brightfield_shell::own_files::run_preview(dir, runner).expect("seed initial duckdb tables");
    model
}

fn read_disk_model(dir: &Path) -> Model {
    let text = std::fs::read_to_string(dir.join(brightfield_shell::discovery::MODEL_FILE))
        .expect("read model.ossie.yaml");
    brightfield_ossie::read(&text).expect("parse model.ossie.yaml")
}

fn query_table_columns(dir: &Path, table: &str) -> Vec<String> {
    let db = arc::spec::protocol_db_path(dir).expect("protocol db path");
    let conn = duckdb::Connection::open_in_memory().expect("open duckdb");
    conn.execute_batch(&format!(
        "ATTACH '{}' AS __run (READ_ONLY); USE __run;",
        db.to_string_lossy().replace('\'', "''")
    ))
    .expect("attach db");
    brightfield_engine::join_profile::describe_query_columns(
        &conn,
        &format!("SELECT * FROM \"{table}\""),
    )
    .expect("describe table")
    .into_iter()
    .map(|(name, _)| name)
    .collect()
}

#[test]
fn materialise_exact_join_records_arc_join_tables_and_updates_ossie() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let runner = test_runner();
    let model = seed_world_cities_protocol(tmp.path(), &runner);
    let cfg = JoinCommitConfig::from_relationship(&model.relationships[0]);

    let (updated, res) =
        materialise_model_join(&runner, tmp.path(), &model, "world_cities_countries", &cfg)
            .expect("materialise exact join");

    assert_eq!(res.step_name, "world_cities_joined_countries");
    assert_eq!(res.left_clean_step, None);
    assert_eq!(res.right_clean_step, None);
    assert_eq!(
        res.relationship_name.as_deref(),
        Some("world_cities_countries")
    );

    let manifest = arc::spec::Manifest::load(tmp.path()).expect("load manifest");
    let step = manifest
        .steps
        .iter()
        .find(|s| s.name == "world_cities_joined_countries")
        .expect("join step recorded in arcform.yaml");
    let sql_path = tmp.path().join(step.sql.as_deref().expect("sql path"));
    let sql_text = std::fs::read_to_string(&sql_path).expect("read step sql");
    assert!(
        sql_text.contains("-- operation:") && sql_text.contains("\"join-tables\""),
        "exact join should record via arc operation record join-tables, got:\n{sql_text}"
    );

    let cols = query_table_columns(tmp.path(), "world_cities_joined_countries");
    assert!(cols.iter().any(|c| c == "city"), "cols: {cols:?}");
    assert!(
        cols.iter().any(|c| c == "countries_region"),
        "cols: {cols:?}"
    );

    let rel = updated
        .relationships
        .iter()
        .find(|r| r.name == "world_cities_countries")
        .expect("relationship present");
    assert_eq!(
        rel.meta.materialised_step.as_deref(),
        Some("world_cities_joined_countries")
    );
    let disk = read_disk_model(tmp.path());
    assert_eq!(
        disk.relationships[0].meta.materialised_step.as_deref(),
        Some("world_cities_joined_countries")
    );
}

#[test]
fn materialise_with_symmetric_normalise_emits_both_clean_steps_and_excludes_helper_columns() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let runner = test_runner();
    let model = seed_world_cities_protocol(tmp.path(), &runner);

    let mut cfg = JoinCommitConfig::from_relationship(&model.relationships[0]);
    cfg.key_cleaning = KeyCleaning {
        normalise: KeyNormalise {
            trim_spaces: true,
            ignore_case: true,
            strip_accents: false,
            ignore_whitespace: false,
        },
        left_mappings: vec![KeyMapping {
            column: "country".to_string(),
            from: "United States".to_string(),
            to: "United States of America".to_string(),
        }],
        ..KeyCleaning::default()
    };

    let (updated, res) =
        materialise_model_join(&runner, tmp.path(), &model, "world_cities_countries", &cfg)
            .expect("materialise cleaned join");

    assert_eq!(
        res.left_clean_step.as_deref(),
        Some("world_cities_clean_keys")
    );
    assert_eq!(
        res.right_clean_step.as_deref(),
        Some("countries_clean_keys")
    );
    assert_eq!(res.step_name, "world_cities_joined_countries");

    let manifest = arc::spec::Manifest::load(tmp.path()).expect("load manifest");
    let step_names: Vec<&str> = manifest.steps.iter().map(|s| s.name.as_str()).collect();
    let pos_l = step_names
        .iter()
        .position(|&s| s == "world_cities_clean_keys")
        .expect("left clean step");
    let pos_r = step_names
        .iter()
        .position(|&s| s == "countries_clean_keys")
        .expect("right clean step");
    let pos_j = step_names
        .iter()
        .position(|&s| s == "world_cities_joined_countries")
        .expect("join step");
    assert!(
        pos_l < pos_j && pos_r < pos_j,
        "clean steps precede join: {step_names:?}"
    );

    let join_sql_path = tmp
        .path()
        .join(manifest.steps[pos_j].sql.as_deref().expect("join sql path"));
    let join_sql = std::fs::read_to_string(&join_sql_path).expect("read join sql");
    assert!(
        join_sql.starts_with(BRIGHTFIELD_JOIN_HEADER),
        "symmetric normalise join must carry -- brightfield-join header:\n{join_sql}"
    );
    assert!(parse_brightfield_join_header(&join_sql).is_some());

    let cols = query_table_columns(tmp.path(), "world_cities_joined_countries");
    assert!(
        !cols.iter().any(|c| c.starts_with("__join_key_")),
        "helper columns must be excluded from output: {cols:?}"
    );

    let db = arc::spec::protocol_db_path(tmp.path()).expect("protocol db");
    let conn = duckdb::Connection::open_in_memory().expect("open duckdb");
    conn.execute_batch(&format!(
        "ATTACH '{}' AS __run (READ_ONLY); USE __run;",
        db.to_string_lossy().replace('\'', "''")
    ))
    .expect("attach db");
    let (ny_country, ny_region): (String, Option<String>) = conn
        .query_row(
            "SELECT country, countries_region FROM world_cities_joined_countries WHERE city = 'New York'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("query New York row");
    assert_eq!(ny_country, "United States of America");
    assert_eq!(ny_region.as_deref(), Some("Americas"));

    let berlin_region: Option<String> = conn
        .query_row(
            "SELECT countries_region FROM world_cities_joined_countries WHERE city = 'Berlin'",
            [],
            |r| r.get(0),
        )
        .expect("query Berlin row");
    assert_eq!(berlin_region.as_deref(), Some("Europe"));

    assert_eq!(
        updated.relationships[0].meta.left_clean_step.as_deref(),
        Some("world_cities_clean_keys")
    );
    assert_eq!(
        updated.relationships[0].meta.right_clean_step.as_deref(),
        Some("countries_clean_keys")
    );
}

#[test]
fn in_place_rewrite_preserves_step_and_guards_schema_breaking_edits() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let runner = test_runner();
    let model = seed_world_cities_protocol(tmp.path(), &runner);
    let base_cfg = JoinCommitConfig::from_relationship(&model.relationships[0]);

    let (model, res) = materialise_model_join(
        &runner,
        tmp.path(),
        &model,
        "world_cities_countries",
        &base_cfg,
    )
    .expect("initial materialise");
    assert_eq!(res.step_name, "world_cities_joined_countries");

    // Record a downstream filter step reading `countries_region` and a saved chart reading it.
    brightfield_shell::operation::record(
        &runner,
        tmp.path(),
        "filter-rows",
        "world_cities_joined_countries",
        "european_cities",
        &[("where", "countries_region = 'Europe'")],
    )
    .expect("record downstream filter step");
    std::fs::create_dir_all(tmp.path().join("charts")).expect("create charts dir");
    std::fs::write(
        tmp.path().join("charts/by_region.yaml"),
        "plot:\n  - mark: barY\n    data:\n      from: world_cities_joined_countries\n    x: countries_region\n    y: count\n",
    )
    .expect("write chart yaml");

    // 1. Switching left -> inner passes schema guard and rewrites in place preserving header.
    let mut inner_cfg = base_cfg.clone();
    inner_cfg.kind = JoinKind::Inner;
    let guard_inner =
        check_rewrite_schema_guard(tmp.path(), "world_cities_joined_countries", &inner_cfg)
            .expect("guard inner");
    assert_eq!(guard_inner, SchemaGuardResult::Ok);

    let (model_after_inner, _) = rewrite_committed_join(
        &runner,
        tmp.path(),
        Some(&model),
        "world_cities_joined_countries",
        &inner_cfg,
    )
    .expect("rewrite to inner");
    let model = model_after_inner.expect("updated model");
    let manifest = arc::spec::Manifest::load(tmp.path()).expect("manifest");
    let join_idx = manifest
        .steps
        .iter()
        .position(|s| s.name == "world_cities_joined_countries")
        .expect("join step kept");
    let filter_idx = manifest
        .steps
        .iter()
        .position(|s| s.name == "european_cities")
        .expect("downstream filter kept");
    assert!(join_idx < filter_idx, "in-place rewrite keeps step order");
    let join_sql = std::fs::read_to_string(
        tmp.path()
            .join(manifest.steps[join_idx].sql.as_deref().unwrap()),
    )
    .expect("read rewritten sql");
    assert!(join_sql.starts_with(BRIGHTFIELD_JOIN_HEADER));
    let parsed = parse_join_step_metadata(&join_sql).expect("parse header");
    assert_eq!(parsed.kind, "inner");

    // 2. Adding key cleaning (value map + symmetric normalise) to a committed join with NO
    //    existing clean-step tables passes schema guard via CTE inlining.
    let mut cleaned_cfg = inner_cfg.clone();
    cleaned_cfg.key_cleaning = KeyCleaning {
        normalise: KeyNormalise {
            trim_spaces: true,
            ignore_case: true,
            ..KeyNormalise::default()
        },
        left_mappings: vec![KeyMapping {
            column: "country".to_string(),
            from: "United States".to_string(),
            to: "United States of America".to_string(),
        }],
        ..KeyCleaning::default()
    };
    let guard_clean =
        check_rewrite_schema_guard(tmp.path(), "world_cities_joined_countries", &cleaned_cfg)
            .expect("guard adding cleaning via CTE inlining must succeed");
    assert_eq!(guard_clean, SchemaGuardResult::Ok);

    let (model_after_clean, clean_res) = rewrite_committed_join(
        &runner,
        tmp.path(),
        Some(&model),
        "world_cities_joined_countries",
        &cleaned_cfg,
    )
    .expect("rewrite adding clean steps ahead of join");
    assert!(clean_res.left_clean_step.is_some());
    assert!(clean_res.right_clean_step.is_some());
    let manifest = arc::spec::Manifest::load(tmp.path()).expect("manifest");
    let names: Vec<&str> = manifest.steps.iter().map(|s| s.name.as_str()).collect();
    let pos_l = names
        .iter()
        .position(|&s| Some(s) == clean_res.left_clean_step.as_deref())
        .expect("left clean in manifest");
    let pos_r = names
        .iter()
        .position(|&s| Some(s) == clean_res.right_clean_step.as_deref())
        .expect("right clean in manifest");
    let pos_j = names
        .iter()
        .position(|&s| s == "world_cities_joined_countries")
        .expect("join in manifest");
    assert!(
        pos_l < pos_j && pos_r < pos_j,
        "new clean steps must be reordered ahead of join: {names:?}"
    );
    let _ = model_after_clean;

    // 3. Changing prefix when downstream filter & chart read `countries_region` triggers NeedsConfirmation.
    let mut prefix_cfg = cleaned_cfg.clone();
    prefix_cfg.prefix = Some("ctry_".to_string());
    let guard_prefix =
        check_rewrite_schema_guard(tmp.path(), "world_cities_joined_countries", &prefix_cfg)
            .expect("guard prefix change");
    match guard_prefix {
        SchemaGuardResult::NeedsConfirmation {
            removed_columns,
            affected_steps,
            affected_charts,
        } => {
            assert!(
                removed_columns
                    .iter()
                    .any(|c| c.eq_ignore_ascii_case("countries_region")),
                "removed_columns: {removed_columns:?}"
            );
            assert!(
                affected_steps.iter().any(|s| s == "european_cities"),
                "affected_steps: {affected_steps:?}"
            );
            assert!(
                affected_charts.iter().any(|c| c.contains("by_region")),
                "affected_charts: {affected_charts:?}"
            );
        }
        SchemaGuardResult::Ok => {
            panic!("expected NeedsConfirmation when renaming countries_region");
        }
    }
}

#[test]
fn undo_all_key_fixes_removes_unshared_clean_steps() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let runner = test_runner();
    let model = seed_world_cities_protocol(tmp.path(), &runner);

    let mut cleaned_cfg = JoinCommitConfig::from_relationship(&model.relationships[0]);
    cleaned_cfg.key_cleaning = KeyCleaning {
        normalise: KeyNormalise {
            trim_spaces: true,
            ignore_case: true,
            ..KeyNormalise::default()
        },
        ..KeyCleaning::default()
    };
    let (model, res) = materialise_model_join(
        &runner,
        tmp.path(),
        &model,
        "world_cities_countries",
        &cleaned_cfg,
    )
    .expect("materialise cleaned join");
    let left_clean = res.left_clean_step.expect("left clean step");
    let right_clean = res.right_clean_step.expect("right clean step");

    let manifest_before = arc::spec::Manifest::load(tmp.path()).expect("manifest before");
    let left_file = tmp.path().join(
        manifest_before
            .steps
            .iter()
            .find(|s| s.name == left_clean)
            .unwrap()
            .sql
            .as_deref()
            .unwrap(),
    );
    let right_file = tmp.path().join(
        manifest_before
            .steps
            .iter()
            .find(|s| s.name == right_clean)
            .unwrap()
            .sql
            .as_deref()
            .unwrap(),
    );
    assert!(left_file.is_file());
    assert!(right_file.is_file());

    // Rewrite with empty KeyCleaning.
    let mut plain_cfg = cleaned_cfg.clone();
    plain_cfg.key_cleaning = KeyCleaning::default();
    let (updated_opt, rewritten) = rewrite_committed_join(
        &runner,
        tmp.path(),
        Some(&model),
        "world_cities_joined_countries",
        &plain_cfg,
    )
    .expect("undo all key fixes");

    assert_eq!(rewritten.left_clean_step, None);
    assert_eq!(rewritten.right_clean_step, None);

    let manifest_after = arc::spec::Manifest::load(tmp.path()).expect("manifest after");
    assert!(
        !manifest_after.steps.iter().any(|s| s.name == left_clean),
        "left clean step removed from manifest"
    );
    assert!(
        !manifest_after.steps.iter().any(|s| s.name == right_clean),
        "right clean step removed from manifest"
    );
    assert!(!left_file.exists(), "left clean SQL file deleted");
    assert!(!right_file.exists(), "right clean SQL file deleted");

    let updated = updated_opt.expect("updated model");
    assert_eq!(updated.relationships[0].meta.left_clean_step, None);
    assert_eq!(updated.relationships[0].meta.right_clean_step, None);
    assert_eq!(updated.relationships[0].meta.key_cleaning, None);
    let disk = read_disk_model(tmp.path());
    assert_eq!(disk.relationships[0].meta.left_clean_step, None);
    assert_eq!(disk.relationships[0].meta.right_clean_step, None);
}

#[test]
fn clean_step_removal_failure_or_not_put_back_retains_metadata_without_desync() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let runner = test_runner();
    let model = seed_world_cities_protocol(tmp.path(), &runner);

    let mut cleaned_cfg = JoinCommitConfig::from_relationship(&model.relationships[0]);
    cleaned_cfg.key_cleaning = KeyCleaning {
        normalise: KeyNormalise {
            trim_spaces: true,
            ..KeyNormalise::default()
        },
        ..KeyCleaning::default()
    };
    let (model, res) = materialise_model_join(
        &runner,
        tmp.path(),
        &model,
        "world_cities_countries",
        &cleaned_cfg,
    )
    .expect("materialise cleaned join");
    let left_clean = res.left_clean_step.expect("left clean");
    let right_clean = res.right_clean_step.expect("right clean");

    // Case 1: `NotPutBack` on left clean step, `Err` on right clean step -> both retained on disk model and Err returned.
    let mut plain_cfg = cleaned_cfg.clone();
    plain_cfg.key_cleaning = KeyCleaning::default();
    let err = rewrite_committed_join_with_remover(
        &runner,
        tmp.path(),
        Some(&model),
        "world_cities_joined_countries",
        &plain_cfg,
        |step_name| {
            if step_name == left_clean {
                Ok(StepRemoval::NotPutBack {
                    missing: Some(vec![left_clean.clone()]),
                })
            } else {
                Err("simulated concurrent manifest edit".to_string())
            }
        },
    )
    .expect_err("refusal must be surfaced");
    assert!(
        err.contains(&left_clean) || err.contains("concurrent"),
        "err: {err}"
    );

    let disk = read_disk_model(tmp.path());
    assert_eq!(
        disk.relationships[0].meta.left_clean_step.as_deref(),
        Some(left_clean.as_str()),
        "left_clean_step must be retained on NotPutBack"
    );
    assert_eq!(
        disk.relationships[0].meta.right_clean_step.as_deref(),
        Some(right_clean.as_str()),
        "right_clean_step must be retained on Err"
    );

    // Case 2: `Gone` and `Removed { left_behind: Some(...) }` both allow clearing metadata.
    let (updated_opt, _) = rewrite_committed_join_with_remover(
        &runner,
        tmp.path(),
        Some(&disk),
        "world_cities_joined_countries",
        &plain_cfg,
        |step_name| {
            if step_name == left_clean {
                Ok(StepRemoval::Gone)
            } else {
                Ok(StepRemoval::Removed {
                    left_behind: Some("permission denied".to_string()),
                })
            }
        },
    )
    .expect("Gone and Removed{left_behind} succeed cleanly");
    let updated = updated_opt.expect("updated model");
    assert_eq!(updated.relationships[0].meta.left_clean_step, None);
    assert_eq!(updated.relationships[0].meta.right_clean_step, None);
}

#[test]
fn drop_model_join_plan_and_removal_guards_downstream_and_prunes_unshared_clean_steps() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let kept = tempfile::tempdir().expect("a history folder");
    std::env::set_var("ARCFORM_HISTORY_DIR", kept.path());
    let runner = test_runner();
    let model = seed_world_cities_protocol(tmp.path(), &runner);

    let mut cfg = JoinCommitConfig::from_relationship(&model.relationships[0]);
    cfg.key_cleaning = KeyCleaning {
        normalise: KeyNormalise {
            trim_spaces: true,
            ..KeyNormalise::default()
        },
        ..KeyCleaning::default()
    };
    let (model, res) =
        materialise_model_join(&runner, tmp.path(), &model, "world_cities_countries", &cfg)
            .expect("materialise cleaned join");
    let left_clean = res.left_clean_step.expect("left clean");
    let right_clean = res.right_clean_step.expect("right clean");

    // Add a downstream reader of the join step: plan must report it and refuse removal.
    brightfield_shell::operation::record(
        &runner,
        tmp.path(),
        "filter-rows",
        "world_cities_joined_countries",
        "cities_eu",
        &[("where", "countries_region = 'Europe'")],
    )
    .expect("record downstream filter");
    let blocked_plan = drop_model_join_plan(tmp.path(), &model, "world_cities_countries");
    assert_eq!(
        blocked_plan.materialised_step.as_deref(),
        Some("world_cities_joined_countries")
    );
    assert_eq!(blocked_plan.downstream_readers, vec!["cities_eu"]);
    assert!(
        remove_materialised_join_steps(&runner, tmp.path(), &blocked_plan).is_err(),
        "must refuse while downstream reader exists"
    );

    // Remove downstream reader, then plan & remove cleanly.
    brightfield_shell::operation::remove_step(&runner, tmp.path(), "cities_eu")
        .expect("remove downstream filter");
    let plan = drop_model_join_plan(tmp.path(), &model, "world_cities_countries");
    assert!(plan.downstream_readers.is_empty());
    assert_eq!(
        plan.clean_steps,
        vec![left_clean.clone(), right_clean.clone()]
    );
    // The join's SQL, and the version that holds it, to step back to once it is dropped.
    let history = brightfield_protocol::HistoryStore::Arcform;
    let join_sql = arc::spec::Manifest::load(tmp.path())
        .expect("manifest")
        .steps
        .iter()
        .find(|s| s.name == "world_cities_joined_countries")
        .and_then(|s| s.sql.as_ref().map(|sql| tmp.path().join(sql)))
        .expect("the join's SQL file");
    let sql_before = std::fs::read_to_string(&join_sql).expect("the join's SQL");
    remove_materialised_join_steps(&runner, tmp.path(), &plan)
        .expect("remove materialised join and clean steps");

    let manifest = arc::spec::Manifest::load(tmp.path()).expect("manifest");
    assert!(!manifest
        .steps
        .iter()
        .any(|s| s.name == "world_cities_joined_countries"));
    assert!(!manifest.steps.iter().any(|s| s.name == left_clean));
    assert!(!manifest.steps.iter().any(|s| s.name == right_clean));

    // A dropped join comes back whole with the version that held it.
    assert!(!join_sql.exists());
    let versions = history
        .versions(&tmp.path().join("arcform.yaml"))
        .expect("the Protocol's versions")
        .versions;
    let held = versions
        .iter()
        .filter(|v| {
            history
                .read_version(&tmp.path().join("arcform.yaml"), &v.id)
                .is_ok_and(|text| text.contains("name: world_cities_joined_countries"))
        })
        .max_by_key(|v| v.at)
        .expect("a version with the join");
    history
        .step_protocol_back(tmp.path(), &held.id)
        .expect("step back to the join");
    assert_eq!(
        std::fs::read_to_string(&join_sql).expect("the join's SQL is back"),
        sql_before
    );
}

#[test]
fn schema_guard_detects_nested_table_dashboard_referencing_dropped_column() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let runner = test_runner();
    let model = seed_world_cities_protocol(tmp.path(), &runner);
    let base_cfg = JoinCommitConfig::from_relationship(&model.relationships[0]);
    let (_, res) = materialise_model_join(
        &runner,
        tmp.path(),
        &model,
        "world_cities_countries",
        &base_cfg,
    )
    .expect("materialise join");
    assert_eq!(res.step_name, "world_cities_joined_countries");

    // Write a saved table dashboard under `dashboards/tables/<step>.yaml`
    // (matching `table_dashboard_file`) referencing `countries_region` via `data:`.
    let table_dash = table_dashboard_file(tmp.path(), "world_cities_joined_countries");
    std::fs::create_dir_all(table_dash.parent().expect("tables dir")).expect("mkdir tables");
    std::fs::write(
        &table_dash,
        "data:\n  opened:\n    file: .grid/world_cities_joined_countries.parquet\nplot:\n  - mark: barY\n    data:\n      from: opened\n    x: countries_region\n    y: count\n",
    )
    .expect("write nested table dashboard");

    let mut renamed_cfg = base_cfg.clone();
    renamed_cfg.prefix = Some("ctry_".to_string());
    match check_rewrite_schema_guard(tmp.path(), "world_cities_joined_countries", &renamed_cfg)
        .expect("schema guard runs")
    {
        SchemaGuardResult::NeedsConfirmation {
            removed_columns,
            affected_charts,
            ..
        } => {
            assert!(removed_columns
                .iter()
                .any(|c| c.eq_ignore_ascii_case("countries_region")));
            assert!(
                affected_charts
                    .iter()
                    .any(|c| c == "dashboards/tables/world_cities_joined_countries.yaml"),
                "expected nested table dashboard in affected_charts: {affected_charts:?}"
            );
        }
        SchemaGuardResult::Ok => {
            panic!("expected NeedsConfirmation for nested dashboards/tables/<step>.yaml");
        }
    }
}

#[test]
fn header_from_recorded_step_unwraps_tier1_join_over_clean_step() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let runner = test_runner();
    let model = seed_world_cities_protocol(tmp.path(), &runner);

    // Left-side value map without symmetric normalise chips -> Tier-1
    // `arc operation record join-tables` reading `world_cities_clean_keys`.
    let mut cfg = JoinCommitConfig::from_relationship(&model.relationships[0]);
    cfg.key_cleaning = KeyCleaning {
        left_mappings: vec![KeyMapping {
            column: "country".to_string(),
            from: "United States".to_string(),
            to: "United States of America".to_string(),
        }],
        ..KeyCleaning::default()
    };
    let (updated, res) =
        materialise_model_join(&runner, tmp.path(), &model, "world_cities_countries", &cfg)
            .expect("materialise tier-1 cleaned join");
    assert_eq!(
        res.left_clean_step.as_deref(),
        Some("world_cities_clean_keys")
    );
    assert_eq!(res.right_clean_step, None);

    // Verify the step file on disk is indeed a Tier-1 `arc operation record join-tables` step.
    let manifest = arc::spec::Manifest::load(tmp.path()).expect("manifest");
    let step_sql = std::fs::read_to_string(
        tmp.path().join(
            manifest
                .steps
                .iter()
                .find(|s| s.name == res.step_name)
                .unwrap()
                .sql
                .as_deref()
                .unwrap(),
        ),
    )
    .expect("read step sql");
    assert!(
        step_sql.contains("-- operation:") && step_sql.contains("\"join-tables\""),
        "expected Tier-1 join-tables step:\n{step_sql}"
    );

    let header = header_from_recorded_step(tmp.path(), &res.step_name)
        .expect("header_from_recorded_step unwraps tier-1 clean step");
    assert_eq!(header.left_table, "world_cities");
    assert_eq!(header.right_table, "countries");
    assert_eq!(
        header.left_clean_step.as_deref(),
        Some("world_cities_clean_keys")
    );
    assert_eq!(header.right_clean_step, None);
    assert_eq!(header.key_cleaning, Some(cfg.key_cleaning.clone()));
    assert!(
        recorded_step_matches_relationship(tmp.path(), &res.step_name, &updated.relationships[0]),
        "unwrapped tier-1 header must match relationship metadata"
    );
}

#[test]
fn write_and_sync_preserve_foreign_table_relationships_on_disk() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let runner = test_runner();
    let mut model = seed_world_cities_protocol(tmp.path(), &runner);

    // Add a foreign-table relationship on disk (for example a choropleth join
    // to an external boundaries dataset not in `model.datasets`).
    let foreign_rel = make_relationship(
        "world_cities_boundaries",
        "world_cities",
        "natural_earth_countries",
        &["country"],
        &["name"],
    );
    let mut on_disk = model.clone();
    on_disk.relationships.push(foreign_rel);
    brightfield_shell::discovery::write_model_file(tmp.path(), &brightfield_ossie::write(&on_disk))
        .expect("write model with foreign relationship");

    // 1. `materialise_model_join` acting on `model` (holding in-model
    //    relationships, as `ModelPane` does) must preserve `world_cities_boundaries`.
    let cfg = JoinCommitConfig::from_relationship(&model.relationships[0]);
    let (updated, res) =
        materialise_model_join(&runner, tmp.path(), &model, "world_cities_countries", &cfg)
            .expect("materialise join");
    model = updated;
    let disk_after_mat = read_disk_model(tmp.path());
    assert!(
        disk_after_mat
            .relationships
            .iter()
            .any(|r| r.name == "world_cities_boundaries"),
        "materialise_model_join must preserve foreign-table relationship on disk: {:?}",
        disk_after_mat.relationships
    );

    // 2. `sync_grid_join_to_model` must also preserve `world_cities_boundaries`.
    let sync_hdr = BrightfieldJoinHeader {
        left_table: "world_cities".to_string(),
        right_table: "countries".to_string(),
        kind: "inner".to_string(),
        left_columns: vec!["country".to_string()],
        right_columns: vec!["name".to_string()],
        condition: None,
        prefix: None,
        left_clean_step: None,
        right_clean_step: None,
        key_cleaning: None,
        using_layout: false,
    };
    assert_eq!(
        sync_grid_join_to_model(tmp.path(), &res.step_name, &sync_hdr),
        Ok(true)
    );
    let disk_after_sync = read_disk_model(tmp.path());
    assert!(
        disk_after_sync
            .relationships
            .iter()
            .any(|r| r.name == "world_cities_boundaries"),
        "sync_grid_join_to_model must preserve foreign-table relationship on disk: {:?}",
        disk_after_sync.relationships
    );
    let _ = model;
}

#[test]
fn drop_model_join_plan_treats_saved_dashboards_and_charts_as_downstream_readers() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let runner = test_runner();
    let model = seed_world_cities_protocol(tmp.path(), &runner);
    let cfg = JoinCommitConfig::from_relationship(&model.relationships[0]);
    let (model, res) =
        materialise_model_join(&runner, tmp.path(), &model, "world_cities_countries", &cfg)
            .expect("materialise join");
    assert_eq!(res.step_name, "world_cities_joined_countries");

    let table_dash = table_dashboard_file(tmp.path(), "world_cities_joined_countries");
    std::fs::create_dir_all(table_dash.parent().expect("tables dir")).expect("mkdir tables");
    std::fs::write(
        &table_dash,
        "data:\n  opened:\n    file: .grid/world_cities_joined_countries.parquet\nplot:\n  - mark: barY\n    data:\n      from: opened\n    x: countries_region\n    y: count\n",
    )
    .expect("write table dashboard");

    let plan = drop_model_join_plan(tmp.path(), &model, "world_cities_countries");
    assert_eq!(
        plan.materialised_step.as_deref(),
        Some("world_cities_joined_countries")
    );
    assert!(
        plan.downstream_readers.iter().any(|r| {
            r == "chart/dashboard dashboards/tables/world_cities_joined_countries.yaml"
        }),
        "expected saved table dashboard in downstream_readers: {:?}",
        plan.downstream_readers
    );
    assert!(
        remove_materialised_join_steps(&runner, tmp.path(), &plan).is_err(),
        "must refuse removing step while saved dashboard reads it"
    );
}

#[test]
fn record_grid_join_with_cleaning_warns_without_failing_when_model_yaml_is_corrupt() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let runner = test_runner();
    let model = seed_world_cities_protocol(tmp.path(), &runner);
    let mut cfg = JoinCommitConfig::from_relationship(&model.relationships[0]);
    cfg.key_cleaning = KeyCleaning {
        normalise: KeyNormalise {
            ignore_case: true,
            ..KeyNormalise::default()
        },
        ..KeyCleaning::default()
    };

    // Corrupt `model.ossie.yaml` so `sync_grid_join_to_model` fails.
    std::fs::write(
        tmp.path().join(brightfield_shell::discovery::MODEL_FILE),
        ":\n  - [\n",
    )
    .expect("write corrupt model.ossie.yaml");

    let rec =
        record_grid_join_with_cleaning(&runner, tmp.path(), "world_cities_joined_countries", &cfg)
            .expect("recording steps must succeed even when model.ossie.yaml is corrupt");
    assert!(!rec.model_synced, "corrupt model.ossie.yaml was not synced");
    assert!(
        rec.sync_warning.is_some(),
        "expected non-fatal sync warning when model.ossie.yaml is corrupt"
    );
    assert_eq!(rec.materialised.step_name, "world_cities_joined_countries");
    assert!(rec.materialised.left_clean_step.is_some());
    assert!(rec.materialised.right_clean_step.is_some());

    let manifest = arc::spec::Manifest::load(tmp.path()).expect("manifest");
    assert!(manifest
        .steps
        .iter()
        .any(|s| s.name == "world_cities_joined_countries"));
}

#[test]
fn rewrite_restores_reused_clean_step_sql_when_join_rewrite_fails() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let runner = test_runner();
    let model = seed_world_cities_protocol(tmp.path(), &runner);

    // Materialise a join with an existing left clean step (value mapping).
    let mut initial_cfg = JoinCommitConfig::from_relationship(&model.relationships[0]);
    initial_cfg.key_cleaning.left_mappings.push(KeyMapping {
        column: "country".to_string(),
        from: "UK".to_string(),
        to: "United Kingdom".to_string(),
    });
    let (model_after_mat, mat) = materialise_model_join(
        &runner,
        tmp.path(),
        &model,
        "world_cities_countries",
        &initial_cfg,
    )
    .expect("materialise cleaned join");
    let left_clean_name = mat
        .left_clean_step
        .clone()
        .expect("expected left clean step");

    let manifest_before = arc::spec::Manifest::load(tmp.path()).expect("manifest before");
    let clean_sql_rel = manifest_before
        .steps
        .iter()
        .find(|s| s.name == left_clean_name)
        .and_then(|s| s.sql.as_deref())
        .expect("clean step sql path");
    let clean_sql_path = tmp.path().join(clean_sql_rel);
    let original_clean_sql =
        std::fs::read_to_string(&clean_sql_path).expect("read original clean sql");

    // Mutate the left clean step (add a second mapping) AND supply a
    // syntactically broken custom SQL ON condition so `arc sql rewrite`
    // refuses the join rewrite AFTER `prepare_clean_side` has rewritten the
    // reused clean step in place.
    let mut failing_cfg = initial_cfg.clone();
    failing_cfg.key_cleaning.left_mappings.push(KeyMapping {
        column: "country".to_string(),
        from: "USA".to_string(),
        to: "United States".to_string(),
    });
    failing_cfg.condition = Some("(((".to_string());

    let err = rewrite_committed_join(
        &runner,
        tmp.path(),
        Some(&model_after_mat),
        &mat.step_name,
        &failing_cfg,
    )
    .expect_err("invalid custom SQL ON condition must fail join rewrite");
    assert!(!err.is_empty(), "expected non-empty error message");

    let restored_clean_sql =
        std::fs::read_to_string(&clean_sql_path).expect("read restored clean sql");
    assert_eq!(
        restored_clean_sql, original_clean_sql,
        "reused clean step SQL must be restored verbatim when join rewrite fails"
    );
}
