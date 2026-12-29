//! A Protocol with a step the managed edition cannot run opens restricted, names the step and why,
//! and stays restricted however it is trusted.
//!
//! The checks of a manifest take the edition as an argument, so they run in either build. The
//! tests that ask the build's own edition, through the trust store and the window, run in the
//! managed build and are ignored in the full one:
//!
//! ```text
//! cargo test -p brightfield-shell --features managed-edition --test managed beyond_edition::
//! cargo test -p brightfield-shell --test managed beyond_edition::
//! ```

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use arc::spec::Manifest;
use brightfield_shell::beyond_edition::{
    self, beyond_edition, every_step_beyond, sentence, BeyondEdition, Reason, OPERATORS,
};
use brightfield_shell::edition::Edition;

/// A scratch folder of this test process's own, with the config folder the trust store and the
/// grant store are kept in set once, before any test reads it. The folder the Protocols are written
/// in is granted, so the managed edition's window opens them rather than asking for a grant first.
fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-beyond-edition-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols", "input"] {
            std::fs::create_dir_all(root.join(sub)).expect("a scratch folder");
        }
        let root = std::fs::canonicalize(&root).expect("the scratch folder resolves");
        std::env::set_var(
            brightfield_shell::startup::CONFIG_DIR_VAR,
            root.join("config"),
        );
        std::env::set_var(
            brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR,
            root.join("protocols"),
        );
        std::env::set_var("ARCFORM_HISTORY_DIR", root.join("history"));
        std::env::set_var("ARCFORM_DB_DIR", root.join("db"));
        brightfield_shell::grants::store()
            .grant(&root.join("input"))
            .expect("the folder the Protocols are written in is granted");
        root
    })
}

/// A Protocol folder named `name` holding `manifest` and each `(path, text)` of `files`.
fn protocol(name: &str, manifest: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = scratch().join("input").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a Protocol folder");
    std::fs::write(dir.join("arcform.yaml"), manifest).expect("the manifest");
    for (path, text) in files {
        let file = dir.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).expect("a folder for the file");
        std::fs::write(file, text).expect("a file of the Protocol");
    }
    dir
}

/// What `edition` finds beyond it in the Protocol in `dir`.
fn found(dir: &Path, edition: Edition) -> Option<BeyondEdition> {
    let manifest = Manifest::load(dir).unwrap_or_else(|e| panic!("{} loads: {e}", dir.display()));
    beyond_edition(dir, &manifest, edition)
}

const COMMAND_STEP: &str =
    "name: cleaning\nengine: duckdb\nsteps:\n  - name: clean\n    command: uv run clean.py\n";

fn a_command_step() -> PathBuf {
    protocol("command_step", COMMAND_STEP, &[])
}

#[test]
fn a_command_step_is_beyond_the_managed_edition() {
    let b = found(&a_command_step(), Edition::Managed).expect("a command step is found");
    assert_eq!(
        b,
        BeyondEdition {
            step: "clean".into(),
            reason: Reason::CommandStep("uv".into()),
        }
    );
    assert_eq!(
        sentence(&b),
        "Step clean runs uv, which this edition cannot run."
    );
}

#[test]
fn a_shell_precondition_is_beyond_it() {
    let dir = protocol(
        "shell_precondition",
        "name: checked\nengine: duckdb\nsteps:\n  - name: load\n    sql: models/load.sql\n    preconditions:\n      - command: \"test -f build/done\"\n",
        &[("models/load.sql", "CREATE OR REPLACE TABLE t AS SELECT 1 AS x;\n")],
    );
    let b = found(&dir, Edition::Managed).expect("a shell precondition is found");
    assert_eq!(b.step, "load");
    assert_eq!(b.reason, Reason::Precondition);
    assert!(sentence(&b).starts_with("Step load "), "{}", sentence(&b));
}

/// A tool precondition that only fingerprints a file runs nothing; one that asks the tool its
/// version runs a shell command.
#[test]
fn a_tool_precondition_is_beyond_it_only_when_it_runs_shell() {
    let dir = protocol(
        "tool_precondition",
        "name: tooled\nengine: duckdb\nsteps:\n  - name: hashed\n    sql: models/a.sql\n    preconditions:\n      - tool:\n          path: vendor/x.bin\n          contents: true\n  - name: asked\n    sql: models/b.sql\n    preconditions:\n      - tool:\n          name: duckdb\n          version: \"$ARC_TOOL --version\"\n",
        &[
            ("models/a.sql", "CREATE OR REPLACE TABLE a AS SELECT 1 AS x;\n"),
            ("models/b.sql", "CREATE OR REPLACE TABLE b AS SELECT 1 AS x;\n"),
        ],
    );
    let b = found(&dir, Edition::Managed).expect("the version check is found");
    assert_eq!((b.step.as_str(), b.reason), ("asked", Reason::Precondition));
}

const UNBUNDLED: &str =
    "name: hexes\nengine: duckdb\nsteps:\n  - name: cells\n    sql: models/cells.sql\n";

#[test]
fn an_unbundled_extension_is_beyond_it() {
    let dir = protocol(
        "unbundled_extension",
        UNBUNDLED,
        &[(
            "models/cells.sql",
            "INSTALL h3 FROM community;\nLOAD h3;\nCREATE OR REPLACE TABLE cells AS SELECT 1 AS x;\n",
        )],
    );
    let b = found(&dir, Edition::Managed).expect("an unbundled extension is found");
    assert_eq!(b.step, "cells");
    assert_eq!(b.reason, Reason::Install("h3".into()));
    assert_eq!(
        sentence(&b),
        "Step cells installs the DuckDB extension h3. This edition runs only the extensions built \
         into it."
    );
}

#[test]
fn an_unbundled_extension_loaded_without_an_install_is_beyond_it() {
    let dir = protocol(
        "unbundled_load",
        UNBUNDLED,
        &[(
            "models/cells.sql",
            "LOAD h3;\nCREATE OR REPLACE TABLE cells AS SELECT 1 AS x;\n",
        )],
    );
    let b = found(&dir, Edition::Managed).expect("an unbundled extension is found");
    assert_eq!(b.reason, Reason::Extension("h3".into()));
    assert_eq!(
        sentence(&b),
        "Step cells loads the DuckDB extension h3, which this edition cannot load."
    );
}

#[test]
fn loading_spatial_and_excel_is_not() {
    let dir = protocol(
        "built_in_extensions",
        UNBUNDLED,
        &[(
            "models/cells.sql",
            "-- LOAD h3 is not used here\nLOAD spatial;\nLOAD excel;\nLOAD json; LOAD parquet; LOAD icu; LOAD sqlite_scanner;\nCREATE OR REPLACE TABLE cells AS SELECT 1 AS x;\n",
        )],
    );
    assert_eq!(found(&dir, Edition::Managed), None);
}

/// Postgres and MySQL are compiled into the managed edition's DuckDB, so steps
/// and connections using either (under their short or canonical extension
/// names) open unrestricted.
#[test]
fn postgres_and_mysql_steps_open_unrestricted_in_managed_edition() {
    let sql_dir = protocol(
        "postgres_and_mysql_sql",
        UNBUNDLED,
        &[(
            "models/cells.sql",
            "INSTALL postgres;\nLOAD postgres;\nINSTALL postgres_scanner FROM core;\nLOAD postgres_scanner;\nINSTALL mysql;\nLOAD mysql;\nINSTALL mysql_scanner FROM core;\nLOAD mysql_scanner;\nCREATE OR REPLACE TABLE cells AS SELECT 1 AS x;\n",
        )],
    );
    assert_eq!(found(&sql_dir, Edition::Managed), None);

    for (name, ext) in [
        ("ext_pg", "postgres"),
        ("ext_pg_scanner", "postgres_scanner"),
        ("ext_my", "mysql"),
        ("ext_my_scanner", "mysql_scanner"),
    ] {
        let dir = protocol(
            name,
            &format!(
                "name: {name}\nengine: duckdb\nsteps:\n  - name: pull\n    sql: models/pull.sql\n    extensions: [{ext}]\n"
            ),
            &[("models/pull.sql", "CREATE OR REPLACE TABLE t AS SELECT 1 AS x;\n")],
        );
        assert_eq!(
            found(&dir, Edition::Managed),
            None,
            "extensions: [{ext}] should open unrestricted in Managed"
        );
    }

    let conn_dir = protocol(
        "postgres_and_mysql_connections",
        r#"name: db_reads
engine: duckdb
connections:
  pg_db:
    type: postgres
    host: pg.example.internal
    database: app
    credentials:
      user: PG_USER
      password: PG_PASSWORD
  my_db:
    type: mysql
    host: mysql.example.internal
    database: shop
    credentials:
      user: MYSQL_USER
      password: MYSQL_PASSWORD
  unused_pg:
    type: postgres
    host: archive.example.internal
  unused_my:
    type: mysql
    host: archive.example.internal
steps:
  - name: pull_pg
    sql: models/pull_pg.sql
    connection: pg_db
  - name: pull_my
    sql: models/pull_my.sql
    connection: my_db
"#,
        &[
            ("models/pull_pg.sql", "SELECT 1 AS x;\n"),
            ("models/pull_my.sql", "SELECT 1 AS x;\n"),
        ],
    );
    assert_eq!(found(&conn_dir, Edition::Managed), None);

    for engine in ["postgres", "mysql"] {
        let dir = protocol(
            &format!("engine_{engine}"),
            &format!(
                "name: engine_{engine}\nengine: {engine}\nsteps:\n  - name: query\n    sql: models/query.sql\n"
            ),
            &[("models/query.sql", "SELECT 1 AS x;\n")],
        );
        assert_eq!(
            found(&dir, Edition::Managed),
            None,
            "engine: {engine} should open unrestricted in Managed"
        );
    }
}

/// A standalone `INSTALL x` or `INSTALL x FROM core` of a built-in extension is skipped by arc
/// when running on the managed edition's DuckDB, so a Protocol carrying it opens runnable. Other
/// installs (`FORCE INSTALL`, another repository, a `VERSION` clause) and `UPDATE EXTENSIONS`
/// stay beyond the managed edition.
#[test]
fn installing_a_built_in_from_core_is_runnable_while_force_other_repos_and_updates_are_beyond_it() {
    let dir = protocol(
        "install_built_in",
        UNBUNDLED,
        &[(
            "models/cells.sql",
            "INSTALL spatial;\nINSTALL spatial FROM core;\nINSTALL AND LOAD spatial;\nINSTALL AND LOAD spatial FROM core;\nLOAD spatial;\nCREATE OR REPLACE TABLE cells AS SELECT 1 AS x;\n",
        )],
    );
    assert_eq!(found(&dir, Edition::Managed), None);

    for (name, sql) in [
        (
            "force_install_built_in",
            "FORCE INSTALL spatial;\nLOAD spatial;\nCREATE OR REPLACE TABLE cells AS SELECT 1 AS x;\n",
        ),
        (
            "force_install_and_load_built_in",
            "FORCE INSTALL AND LOAD spatial;\nCREATE OR REPLACE TABLE cells AS SELECT 1 AS x;\n",
        ),
        (
            "install_built_in_community",
            "INSTALL spatial FROM community;\nLOAD spatial;\nCREATE OR REPLACE TABLE cells AS SELECT 1 AS x;\n",
        ),
        (
            "install_and_load_built_in_community",
            "INSTALL AND LOAD spatial FROM community;\nCREATE OR REPLACE TABLE cells AS SELECT 1 AS x;\n",
        ),
        (
            "install_built_in_version",
            "INSTALL spatial VERSION 'v1.0.0';\nLOAD spatial;\nCREATE OR REPLACE TABLE cells AS SELECT 1 AS x;\n",
        ),
    ] {
        let dir = protocol(name, UNBUNDLED, &[("models/cells.sql", sql)]);
        let b = found(&dir, Edition::Managed)
            .unwrap_or_else(|| panic!("{name} should be beyond the managed edition"));
        assert_eq!(b.reason, Reason::Install("spatial".into()), "{name}");
    }

    let dir = protocol(
        "update_extensions",
        UNBUNDLED,
        &[("models/cells.sql", "UPDATE EXTENSIONS;\nSELECT 1;\n")],
    );
    let b = found(&dir, Edition::Managed).expect("the update is found");
    assert_eq!(b.reason, Reason::UpdateExtensions);
    assert_eq!(
        sentence(&b),
        "Step cells updates DuckDB extensions. This edition runs only the extensions built into it."
    );
    assert_eq!(found(&dir, Edition::Full), None);
}

/// An extension loaded from a file is beyond the managed edition even when one of that name is
/// built in, since it loads no extension from a file.
#[test]
fn an_extension_loaded_from_a_file_is_beyond_it() {
    let dir = protocol(
        "extension_file",
        UNBUNDLED,
        &[(
            "models/cells.sql",
            "LOAD 'vendor/finetype.duckdb_extension';\nCREATE OR REPLACE TABLE cells AS SELECT 1 AS x;\n",
        )],
    );
    let b = found(&dir, Edition::Managed).expect("a file extension is found");
    assert_eq!(
        b.reason,
        Reason::Extension("vendor/finetype.duckdb_extension".into())
    );
}

#[test]
fn the_full_edition_finds_nothing_beyond_it() {
    assert_eq!(found(&a_command_step(), Edition::Full), None);
    let dir = protocol(
        "full_unbundled",
        UNBUNDLED,
        &[("models/cells.sql", "LOAD h3;\nSELECT 1;\n")],
    );
    assert_eq!(found(&dir, Edition::Full), None);
    let manifest = Manifest::load(&edgar_gleif()).expect("edgar_gleif loads");
    assert!(every_step_beyond(&edgar_gleif(), &manifest, Edition::Full).is_empty());
}

/// FineType's CLI ships with the managed edition as a helper, so arc's FineType operators run.
#[test]
fn a_finetype_operator_is_within_the_managed_edition() {
    let dir = protocol(
        "finetype_operator",
        "name: typed\nengine: duckdb\nsteps:\n  - name: validate\n    op: finetype_validate@1\n    with:\n      parquet: build/out.parquet\n      schema: schema.finetype.json\n  - name: describe\n    op: datapackage_describe@1\n    with:\n      parquet: build/out.parquet\n      overrides: datapackage.overrides.json\n      out: build/datapackage.json\n  - name: dictionary\n    op: describe_write@1\n    with:\n      input: orders\n      dictionary: build/dictionary.md\n",
        &[],
    );
    assert_eq!(found(&dir, Edition::Managed), None);
}

/// A FineType operator pointed at an extension file of its own loads that file, which the managed
/// edition does not.
#[test]
fn a_finetype_operator_given_its_own_extension_file_is_beyond_it() {
    let dir = protocol(
        "finetype_extension_file",
        "name: typed\nengine: duckdb\nsteps:\n  - name: validate\n    op: finetype_validate@1\n    with:\n      parquet: build/out.parquet\n      schema: schema.finetype.json\n      extension: vendor/finetype.duckdb_extension\n",
        &[],
    );
    let b = found(&dir, Edition::Managed).expect("the extension file is found");
    assert_eq!(
        b.reason,
        Reason::Extension("vendor/finetype.duckdb_extension".into())
    );
}

/// arc's general Splink step starts `uv`, so the managed edition names
/// `uv` rather than the operator.
#[test]
fn a_splink_step_is_beyond_it_naming_uv() {
    let manifest = "name: scoring\nengine: duckdb\nsteps:\n  - name: score_pairs\n    op: splink@1\n    with:\n      inputs:\n        - role: a\n          path: build/a.parquet\n        - role: b\n          path: build/b.parquet\n      model: models/model.json\n      out: build/scored.parquet\n";
    let dir = protocol("splink_step", manifest, &[("models/model.json", "{}")]);
    assert_eq!(
        found(&dir, Edition::Managed),
        Some(BeyondEdition {
            step: "score_pairs".into(),
            reason: Reason::OutsideProgram("uv".into()),
        })
    );
    assert_eq!(found(&dir, Edition::Full), None);
}

/// The table of operators names only operators arc's pinned catalog has, so a renamed one fails
/// here rather than being taken for a program nobody looked at.
#[test]
fn every_operator_named_here_is_in_arcs_catalog() {
    for (name, _) in OPERATORS {
        let text = format!("name: probe\nengine: duckdb\nsteps:\n  - name: s\n    op: {name}@1\n");
        if let Err(e) = arc::spec::Manifest::from_yaml_str(&text) {
            assert!(
                !e.to_string().contains("unknown operator"),
                "{name} is not in arc's catalog: {e}"
            );
        }
    }
}

/// edgar_gleif's first step that runs `uv` is the fetch of GLEIF's SEC registrations, and its
/// resolve step runs `uv` too.
#[test]
fn edgar_gleif_opens_restricted_naming_its_first_uv_step() {
    let dir = edgar_gleif();
    let manifest = Manifest::load(&dir).expect("edgar_gleif loads");
    let first = beyond_edition(&dir, &manifest, Edition::Managed).expect("edgar_gleif is beyond");
    assert_eq!(
        first,
        BeyondEdition {
            step: "fetch_gleif_sec_registrations".into(),
            reason: Reason::OutsideProgram("uv".into()),
        }
    );
    let every: Vec<BeyondEdition> = every_step_beyond(&dir, &manifest, Edition::Managed);
    assert_eq!(
        every.iter().map(|b| b.step.as_str()).collect::<Vec<_>>(),
        ["fetch_gleif_sec_registrations", "resolve"],
        "{every:?}"
    );
    assert_eq!(
        sentence(&every[1]),
        "Step resolve runs uv, which this edition cannot run."
    );
}

#[test]
fn every_other_shipped_protocol_opens_unrestricted() {
    let root = repo();
    let mut checked = Vec::new();
    for parent in [
        "examples/starts",
        "examples/protocol",
        "tests/fixtures/agent-protocols",
    ] {
        for entry in std::fs::read_dir(root.join(parent)).expect("a folder of Protocols") {
            let dir = entry.expect("an entry").path();
            if !dir.join("arcform.yaml").is_file() || dir == edgar_gleif() {
                continue;
            }
            let manifest =
                Manifest::load(&dir).unwrap_or_else(|e| panic!("{} loads: {e}", dir.display()));
            assert_eq!(
                beyond_edition(&dir, &manifest, Edition::Managed),
                None,
                "{}",
                dir.display()
            );
            checked.push(dir);
        }
    }
    for fixture_name in ["shipped-protocol", "spatial-protocol"] {
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data")
            .join(fixture_name);
        let manifest =
            Manifest::load(&fixture).unwrap_or_else(|e| panic!("{} loads: {e}", fixture.display()));
        assert_eq!(
            beyond_edition(&fixture, &manifest, Edition::Managed),
            None,
            "{}",
            fixture.display()
        );
    }
    assert!(
        checked.len() >= 6,
        "the shipped Protocols were found: {checked:?}"
    );
}

/// A statement kept from the palette that loads an unbundled extension is named as it is added.
#[test]
fn a_statement_loading_an_unbundled_extension_is_named_as_it_is_added() {
    let b = beyond_edition::statement("cells", "LOAD h3; SELECT 1", Edition::Managed)
        .expect("the statement is beyond");
    assert_eq!(b.reason, Reason::Extension("h3".into()));
    assert_eq!(
        beyond_edition::statement("cells", "LOAD h3; SELECT 1", Edition::Full),
        None
    );
    assert_eq!(
        beyond_edition::statement("cells", "SELECT 1", Edition::Managed),
        None
    );
}

#[test]
#[cfg_attr(
    not(feature = "managed-edition"),
    ignore = "asks the managed build's own edition"
)]
fn trust_does_not_lift_the_edition_restriction() {
    let dir = a_command_step();
    brightfield_shell::trust::Store::current()
        .trust(&dir)
        .expect("the Protocol is trusted");
    assert!(brightfield_shell::trust::Store::current().is_trusted(&dir));
    assert!(
        brightfield_shell::trust::refuses_run(&dir),
        "a trusted Protocol beyond the edition still does not run"
    );
}

/// The window opens a trusted Protocol beyond the edition restricted, naming the step, why, and
/// Brightfield Studio in plain text with no external URL, and offers no Trust.
#[test]
#[cfg_attr(
    not(feature = "managed-edition"),
    ignore = "asks the managed build's own edition"
)]
fn a_trusted_protocol_beyond_the_edition_opens_restricted_in_the_window() {
    use brightfield_shell::design::Mode;
    use brightfield_shell::window::{Boot, MeridianApp};
    let dir = protocol("window_command_step", COMMAND_STEP, &[]);
    brightfield_shell::trust::Store::current()
        .trust(&dir)
        .expect("the Protocol is trusted");
    let mut app = MeridianApp::headless(Boot::empty(), Mode::Light);
    let ctx = egui::Context::default();
    app.open_protocol_path(&ctx, &dir.to_string_lossy());
    let restricted = app.restricted().expect("it opens restricted");
    let beyond = restricted
        .beyond
        .clone()
        .expect("it is held for the edition");
    assert_eq!(beyond.step, "clean");
    let said = restricted.said();
    assert!(
        said.contains("Step clean runs uv, which this edition cannot run.")
            && said.contains("Brightfield Studio runs it.")
            && !said.contains("full edition")
            && !said.contains(brightfield_shell::edition::full_edition_url()),
        "{said}"
    );
    assert!(!restricted.offers_trust(), "trust would not lift it");
    assert_eq!(
        app.availability_of("run-protocol")
            .as_ref()
            .and_then(brightfield_keys::Availability::missing),
        Some("This Protocol is restricted: step clean runs uv, which this edition cannot run."),
        "a greyed Run names the step that holds it back"
    );
    assert!(
        !app.run_protocol(&ctx),
        "a Protocol beyond the edition does not run"
    );
    let raised: Vec<(String, String)> = app
        .notifications()
        .iter()
        .map(|n| {
            (
                n.title.to_string(),
                n.body.clone().unwrap_or_default().to_string(),
            )
        })
        .collect();
    assert!(
        raised.iter().any(
            |(title, body)| title == brightfield_shell::window::BEYOND_EDITION_TITLE
                && body.contains("Step clean runs uv")
                && body.contains("Brightfield Studio runs it.")
                && !body.contains(brightfield_shell::edition::full_edition_url())
        ),
        "the Run names the step and Brightfield Studio without a URL, not trust: {raised:?}"
    );
    assert!(
        !raised
            .iter()
            .any(|(_, body)| body.contains("stopped trusting")),
        "{raised:?}"
    );
}

/// In the full edition the same trusted Protocol opens unrestricted.
#[test]
#[cfg_attr(
    feature = "managed-edition",
    ignore = "asks the full build's own edition"
)]
fn a_trusted_protocol_with_a_command_step_opens_unrestricted_in_the_full_edition() {
    let dir = a_command_step();
    brightfield_shell::trust::Store::current()
        .trust(&dir)
        .expect("the Protocol is trusted");
    assert!(!brightfield_shell::trust::refuses_run(&dir));
}

/// A window with the trusted Protocol in `dir` open, and the binary Protocols are run with.
fn window_on(dir: &Path) -> (brightfield_shell::window::MeridianApp, egui::Context) {
    use brightfield_shell::design::Mode;
    use brightfield_shell::window::{Boot, MeridianApp};
    brightfield_shell::trust::Store::current()
        .trust(dir)
        .expect("the Protocol is trusted");
    let mut app = MeridianApp::headless(Boot::empty(), Mode::Light)
        .running_with(Some(crate::support::harness::runner()));
    let ctx = egui::Context::default();
    app.open_protocol_path(&ctx, &dir.to_string_lossy());
    (app, ctx)
}

/// Draw frames until `done`, for as long as a worker's open or arc's description of an operator
/// may take.
fn draw_until(
    app: &mut brightfield_shell::window::MeridianApp,
    ctx: &egui::Context,
    what: &str,
    done: impl Fn(&brightfield_shell::window::MeridianApp) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    let mut time = 0.0;
    loop {
        time += 1.0;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 1200.0),
            )),
            time: Some(time),
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| app.draw(ui));
        if done(app) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{what}: said {:?}; the form that runs another Protocol: {:?}",
            app.operation_said(),
            app.availability_of("op-run-protocol")
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// A Protocol the managed edition runs each step of: one SQL step.
fn a_sql_step(name: &str) -> PathBuf {
    protocol(
        name,
        "name: plain\nengine: duckdb\nsteps:\n  - name: base\n    sql: models/base.sql\n",
        &[(
            "models/base.sql",
            "CREATE OR REPLACE TABLE base AS SELECT 1 AS id;\n",
        )],
    )
}

/// The form that runs another Protocol is offered on `app`'s Protocol, which is what a form
/// started on a trusted Protocol that can be written needs.
fn offers_the_protocol_form(app: &brightfield_shell::window::MeridianApp) -> bool {
    app.availability_of("op-run-protocol")
        .is_some_and(|offered| offered.missing().is_none())
}

/// The three forms that add a step running a script, and the one whose operator starts uv to
/// fetch from a REST API, are refused in the managed edition, each
/// saying the command needs Brightfield Studio, on a Protocol where the form that runs another
/// Protocol is offered.
#[test]
#[cfg_attr(
    not(feature = "managed-edition"),
    ignore = "asks the managed build's own edition"
)]
fn the_script_step_forms_need_brightfield_studio() {
    let dir = a_sql_step("script_step_forms");
    let (mut app, ctx) = window_on(&dir);
    draw_until(
        &mut app,
        &ctx,
        "the Protocol opens",
        offers_the_protocol_form,
    );
    for (verb, title) in [
        ("op-uv", "Run a Python script"),
        ("op-bun", "Run a JavaScript or TypeScript script"),
        ("op-uvr", "Run an R script"),
        // Its operator starts uv, as a Python script's does.
        ("op-dlt", "Fetch from a REST API"),
    ] {
        let refusal = format!("{title} needs Brightfield Studio.");
        assert_eq!(
            app.availability_of(verb)
                .as_ref()
                .and_then(brightfield_keys::Availability::missing),
            Some(refusal.as_str()),
            "{verb} is greyed for the edition"
        );
        assert!(!app.start_operator(verb, &ctx), "{verb} does not start");
        assert_eq!(app.operation_said(), Some(refusal.as_str()), "{verb}");
        assert!(app.making_operator().is_none(), "{verb} opens no form");
    }
}

/// The command form, which adds a step that runs a line of shell, is refused in the managed
/// edition with the sentence that it needs Brightfield Studio, on a Protocol where the form that
/// runs another Protocol is offered.
#[test]
#[cfg_attr(
    not(feature = "managed-edition"),
    ignore = "asks the managed build's own edition"
)]
fn the_command_form_needs_brightfield_studio() {
    let dir = a_sql_step("command_form_managed");
    let (mut app, ctx) = window_on(&dir);
    draw_until(
        &mut app,
        &ctx,
        "the Protocol opens",
        offers_the_protocol_form,
    );
    let refusal = "Run a command needs Brightfield Studio.";
    assert_eq!(
        app.availability_of("add-command-step")
            .as_ref()
            .and_then(brightfield_keys::Availability::missing),
        Some(refusal),
        "the command is greyed for the edition"
    );
    assert!(!app.start_command_form(&ctx), "the form does not start");
    assert_eq!(app.operation_said(), Some(refusal));
    assert!(app.making_command().is_none(), "no form opens");
}

/// In the full edition the command form opens on the same Protocol.
#[test]
#[cfg_attr(
    feature = "managed-edition",
    ignore = "asks the full build's own edition"
)]
fn the_command_form_is_offered_in_the_full_edition() {
    let dir = a_sql_step("command_form_full");
    let (mut app, ctx) = window_on(&dir);
    draw_until(
        &mut app,
        &ctx,
        "the Protocol opens",
        offers_the_protocol_form,
    );
    assert_eq!(
        app.availability_of("add-command-step")
            .as_ref()
            .and_then(brightfield_keys::Availability::missing),
        None
    );
    assert!(app.start_command_form(&ctx), "{:?}", app.operation_said());
    assert!(app.making_command().is_some(), "the form opens");
}

/// In the full edition the same three are offered on the same Protocol.
#[test]
#[cfg_attr(
    feature = "managed-edition",
    ignore = "asks the full build's own edition"
)]
fn the_script_step_forms_are_offered_in_the_full_edition() {
    let dir = a_sql_step("script_step_forms_full");
    let (mut app, ctx) = window_on(&dir);
    draw_until(
        &mut app,
        &ctx,
        "the Protocol opens",
        offers_the_protocol_form,
    );
    for verb in ["op-uv", "op-bun", "op-uvr", "op-dlt"] {
        assert_eq!(
            app.availability_of(verb)
                .as_ref()
                .and_then(brightfield_keys::Availability::missing),
            None,
            "{verb}"
        );
    }
}

/// The form that adds a step running another Protocol opens in the managed edition.
#[test]
#[cfg_attr(
    not(feature = "managed-edition"),
    ignore = "asks the managed build's own edition"
)]
fn the_form_that_runs_another_protocol_opens_in_the_managed_edition() {
    let dir = a_sql_step("protocol_step_form");
    let (mut app, ctx) = window_on(&dir);
    draw_until(
        &mut app,
        &ctx,
        "the Protocol opens",
        offers_the_protocol_form,
    );
    assert!(
        app.start_operator("op-run-protocol", &ctx),
        "the form starts: {:?}",
        app.operation_said()
    );
    draw_until(&mut app, &ctx, "the form opens", |app| {
        app.making_operator().is_some()
    });
    assert_eq!(
        app.making_operator().map(|m| m.draft.op_ref.as_str()),
        Some("run_protocol@1")
    );
}

/// A parent whose one step runs the Protocol in the folder `child`, beside it.
fn running_the_protocol_beside(name: &str, child: &str) -> PathBuf {
    protocol(
        name,
        &format!(
            "name: {name}\nengine: duckdb\nsteps:\n  - name: run_shared\n    \
             op: run_protocol@1\n    with:\n      protocol: ../{child}\n"
        ),
        &[],
    )
}

/// A Protocol held back for a step no edition runs as it is written (one that runs a Protocol
/// from the registry, or one in a folder that is not there) sends nobody to Brightfield Studio:
/// the grid of a table says the banner gives the reason, and a greyed command says it needs a
/// Protocol Brightfield can run.
#[test]
#[cfg_attr(
    not(feature = "managed-edition"),
    ignore = "asks the managed build's own edition"
)]
fn a_protocol_held_back_for_a_registry_step_does_not_name_studio() {
    use brightfield_shell::protocol::SpineRole;
    for (name, reference) in [
        ("held_back_registry", "acme/shared"),
        ("held_back_missing", "../held_back_not_there"),
    ] {
        let dir = protocol(
            name,
            &format!(
                "name: {name}\nengine: duckdb\nsteps:\n  - name: base\n    \
                 sql: models/base.sql\n  - name: run_shared\n    op: run_protocol@1\n    \
                 with:\n      protocol: {reference}\n"
            ),
            &[(
                "models/base.sql",
                "CREATE OR REPLACE TABLE base AS SELECT 1 AS id;\n",
            )],
        );
        let (mut app, ctx) = window_on(&dir);
        let restricted = app.restricted().expect("it opens restricted");
        let beyond = restricted
            .beyond
            .clone()
            .expect("it is held for a step of it");
        assert_eq!(beyond.step, "run_shared", "{reference}");
        assert!(!beyond.full_edition_runs_it(), "{reference}");
        assert!(!restricted.said().contains("Studio"), "{reference}");

        match app.availability_of("filter-rows-at-cursor") {
            Some(brightfield_keys::Availability::Missing(why)) => {
                assert!(
                    why.ends_with(
                        "needs a Protocol Brightfield can run. The banner above says why it \
                         cannot run this one."
                    ),
                    "{reference}: {why}"
                );
                assert!(!why.contains("Studio"), "{reference}: {why}");
            }
            other => panic!("{reference}: filter must be greyed: {other:?}"),
        }

        // The grid of the table its SQL step makes, by a click on the table's row.
        let mut time = 0.0;
        let mut frame = |app: &mut brightfield_shell::window::MeridianApp,
                         events: Vec<egui::Event>| {
            time += 1.0;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1440.0, 900.0),
                )),
                time: Some(time),
                events,
                ..Default::default()
            };
            let _ = ctx.run_ui(raw, |ui| app.draw(ui));
        };
        for _ in 0..4 {
            frame(&mut app, Vec::new());
        }
        let at = app
            .spine_rows()
            .iter()
            .find(|row| row.role == SpineRole::Asset && row.label == "base")
            .unwrap_or_else(|| panic!("{reference}: no row for the table base"))
            .rect
            .center();
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        frame(
            &mut app,
            vec![egui::Event::PointerMoved(at), button(true), button(false)],
        );
        for _ in 0..4 {
            frame(&mut app, Vec::new());
        }
        assert_eq!(
            app.unheld_grid_said(),
            Some(brightfield_shell::window::UNHELD_HELD_BACK),
            "{reference}"
        );
    }
}

/// A step that runs a Protocol holding a command step is found from the folder, as an open and a
/// Run ask, and the sentence names both steps. The full edition finds nothing.
#[test]
fn a_step_running_a_protocol_with_a_command_step_is_beyond_the_managed_edition() {
    protocol("child_command_step", COMMAND_STEP, &[]);
    let dir = running_the_protocol_beside("runs_child_command_step", "child_command_step");
    let b = beyond_edition::of_folder(&dir, Edition::Managed).expect("the step is found");
    assert_eq!(b.step, "run_shared");
    assert_eq!(
        b.reason,
        Reason::ChildStep {
            child: "cleaning".into(),
            inner: Box::new(BeyondEdition {
                step: "clean".into(),
                reason: Reason::CommandStep("uv".into()),
            }),
        }
    );
    assert_eq!(
        sentence(&b),
        "Step run_shared runs the Protocol cleaning, whose step clean runs uv, which this edition \
         cannot run."
    );
    assert_eq!(beyond_edition::of_folder(&dir, Edition::Full), None);
}

/// A step that runs a Protocol from the registry is beyond the managed edition, which cannot read
/// that Protocol's steps before the run fetches them.
#[test]
fn a_step_running_a_protocol_from_the_registry_is_beyond_the_managed_edition() {
    let dir = protocol(
        "runs_registry_protocol",
        "name: runs_registry_protocol\nengine: duckdb\nsteps:\n  - name: run_shared\n    \
         op: run_protocol@1\n    with:\n      protocol: acme/shared@v1.2.0\n",
        &[],
    );
    let b = found(&dir, Edition::Managed).expect("the step is found");
    assert_eq!(b.reason, Reason::RegistryProtocol);
    assert_eq!(
        sentence(&b),
        "Step run_shared runs a Protocol from the registry, which this edition cannot check before \
         it runs."
    );
    // No Brightfield runs a Protocol from the registry, so the full edition is not named.
    assert_eq!(b.title(), beyond_edition::REGISTRY_TITLE);
    assert_eq!(
        b.runs_it_for(Edition::Managed),
        beyond_edition::REGISTRY_REMEDY
    );
    assert!(!b.runs_it_for(Edition::Managed).contains("Studio"));
    assert_eq!(found(&dir, Edition::Full), None);
}

/// A Protocol whose first step unpacks an archive into `shared` and whose second runs the
/// Protocol in `./shared`. arc reads that folder when the second step runs, so what the archive
/// holds, a command step included, would run unread. The managed edition holds the step back
/// from the folder alone, before any run, and the full edition does not.
#[test]
fn a_step_running_a_protocol_an_earlier_step_unpacks_is_beyond_the_managed_edition() {
    let dir = protocol(
        "runs_what_it_unpacks",
        "name: runs_what_it_unpacks\nengine: duckdb\nsteps:\n  - name: unpack\n    \
         op: archive_extract@1\n    with:\n      archive: raw/shared.zip\n      \
         members: [arcform.yaml]\n      dest: shared\n  - name: run_shared\n    \
         op: run_protocol@1\n    with:\n      protocol: ./shared\n",
        &[],
    );
    assert!(!dir.join("shared").exists(), "nothing is unpacked yet");
    let b = beyond_edition::of_folder(&dir, Edition::Managed).expect("the step is found");
    assert_eq!(b.step, "run_shared");
    assert_eq!(b.reason, Reason::UnreadProtocol("./shared".into()));
    assert_eq!(
        sentence(&b),
        "Step run_shared runs the Protocol in ./shared, where Brightfield found no Protocol it \
         could read."
    );
    assert_eq!(b.title(), beyond_edition::UNREAD_TITLE);
    assert_eq!(
        b.runs_it_for(Edition::Managed),
        beyond_edition::UNREAD_REMEDY
    );
    assert_eq!(beyond_edition::of_folder(&dir, Edition::Full), None);
    // Once the folder holds a Protocol the edition runs, the step is not held back.
    std::fs::create_dir_all(dir.join("shared/sql")).expect("the unpacked folder");
    std::fs::write(
        dir.join("shared/arcform.yaml"),
        "name: shared\nengine: duckdb\nsteps:\n  - name: one\n    sql: sql/one.sql\n",
    )
    .expect("its Protocol file");
    std::fs::write(
        dir.join("shared/sql/one.sql"),
        "CREATE TABLE one AS SELECT 1 AS n;",
    )
    .expect("its step");
    assert_eq!(beyond_edition::of_folder(&dir, Edition::Managed), None);
}

/// The window opens a trusted Protocol restricted when a step of it runs a Protocol holding a
/// command step, and names both steps.
#[test]
#[cfg_attr(
    not(feature = "managed-edition"),
    ignore = "asks the managed build's own edition"
)]
fn a_protocol_running_one_with_a_command_step_opens_restricted_in_the_window() {
    protocol("window_child_command_step", COMMAND_STEP, &[]);
    let dir = running_the_protocol_beside(
        "window_runs_child_command_step",
        "window_child_command_step",
    );
    let (mut app, ctx) = window_on(&dir);
    let restricted = app.restricted().expect("it opens restricted");
    let said = restricted.said();
    assert!(
        said.contains(
            "Step run_shared runs the Protocol cleaning, whose step clean runs uv, which this \
             edition cannot run."
        ) && said.contains("Brightfield Studio runs it."),
        "{said}"
    );
    assert!(!restricted.offers_trust(), "trust would not lift it");
    assert!(
        !app.run_protocol(&ctx),
        "a Protocol that runs one beyond the edition does not run"
    );
}

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn edgar_gleif() -> PathBuf {
    repo().join("examples/protocol/edgar_gleif")
}

/// A Protocol written for a newer arc: a SQL step, then a step whose operator this Brightfield's
/// arc does not know, then a step reading what it makes.
const UNKNOWN_OPERATOR: &str = "name: newer\nengine: duckdb\nsteps:\n  - name: places\n    sql: sql/places.sql\n  - name: geocode_places\n    op: geocode@1\n    with:\n      table: places\n    depends_on: [places]\n    produces: [located]\n  - name: summary\n    sql: sql/summary.sql\n";

fn an_unknown_operator(name: &str) -> PathBuf {
    protocol(
        name,
        UNKNOWN_OPERATOR,
        &[
            (
                "sql/places.sql",
                "CREATE TABLE places AS SELECT 'Hobart' AS city;",
            ),
            (
                "sql/summary.sql",
                "CREATE TABLE summary AS SELECT count(*) AS n FROM located;",
            ),
        ],
    )
}

/// arc refuses the manifest whole; Brightfield reads past the step and holds every edition back
/// from it, saying a newer Brightfield may run it.
#[test]
fn a_step_whose_operator_arc_does_not_know_is_beyond_every_edition() {
    let dir = an_unknown_operator("unknown_operator");
    assert!(
        Manifest::load(&dir).is_err(),
        "arc refuses an operator it does not know"
    );
    let manifest = brightfield_shell::unknown_operator::load_manifest(&dir)
        .expect("Brightfield reads past it");
    let step = &manifest.top_level_steps()[1];
    assert_eq!(step.op.as_deref(), Some("geocode@1"));
    assert_eq!(step.command, None);
    assert!(step.with.is_some(), "its with: block is kept");
    for edition in [Edition::Full, Edition::Managed] {
        let b = beyond_edition::of_folder(&dir, edition).expect("the step is found");
        assert_eq!(
            b,
            BeyondEdition {
                step: "geocode_places".into(),
                reason: Reason::UnknownOperator("geocode@1".into()),
            }
        );
        assert!(b.wants_newer());
        assert_eq!(
            sentence(&b),
            "Step geocode_places uses the operator geocode@1, which this version of Brightfield \
             does not know."
        );
        assert!(b.runs_it().starts_with("A newer Brightfield may run it"));
    }
    let reading = brightfield_shell::unknown_operator::read_protocol(
        &dir,
        &arc::spec::ReadOptions::default(),
    )
    .expect("arc reads it with the step stood in");
    let names: Vec<&str> = reading.steps.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["places", "geocode_places", "summary"]);
    let geocode = &reading.steps[1];
    assert_eq!(geocode.kind, arc::spec::StepKind::Op);
    let op = geocode.operator.as_ref().expect("its operator is named");
    assert_eq!(
        (op.name.as_str(), op.version.as_str(), op.known),
        ("geocode", "1", false)
    );
    assert_eq!(geocode.creates, ["located"]);
    assert_eq!(
        reading.steps[0].creates,
        ["places"],
        "a SQL step is read from the Protocol's own folder"
    );
    assert!(reading.steps[2].reads.contains(&"located".to_string()));
}

/// A malformed operator reference is not a newer arc's, so arc still refuses it in its own words.
#[test]
fn a_manifest_arc_refuses_for_another_reason_is_still_refused() {
    let dir = protocol(
        "bad_operator_version",
        "name: bad\nengine: duckdb\nsteps:\n  - name: s\n    op: dlt@not-a-version\n",
        &[],
    );
    let refused = brightfield_shell::unknown_operator::load_manifest(&dir)
        .expect_err("a malformed version is refused");
    assert!(
        refused.to_string().contains("invalid version constraint"),
        "{refused}"
    );
    assert_eq!(beyond_edition::of_folder(&dir, Edition::Full), None);
}

/// The window opens a trusted Protocol with an operator this Brightfield does not know restricted,
/// in either edition: its spine is drawn, the band names the step and a newer Brightfield, and a
/// Run is refused saying so.
#[test]
fn a_trusted_protocol_with_an_unknown_operator_opens_restricted_with_its_spine() {
    use brightfield_shell::design::Mode;
    use brightfield_shell::window::{Boot, MeridianApp};
    let dir = an_unknown_operator("window_unknown_operator");
    brightfield_shell::trust::Store::current()
        .trust(&dir)
        .expect("the Protocol is trusted");
    let mut app = MeridianApp::headless(Boot::empty(), Mode::Light);
    let ctx = egui::Context::default();
    app.open_protocol_path(&ctx, &dir.to_string_lossy());
    let raised: Vec<(String, String)> = app
        .notifications()
        .iter()
        .map(|n| {
            (
                n.title.to_string(),
                n.body.clone().unwrap_or_default().to_string(),
            )
        })
        .collect();
    let restricted = app
        .restricted()
        .unwrap_or_else(|| panic!("it opens restricted: {raised:?}"));
    let beyond = restricted.beyond.clone().expect("it is held for the step");
    assert_eq!(beyond.step, "geocode_places");
    let said = restricted.said();
    assert!(
        said.contains("which this version of Brightfield does not know")
            && said.contains("A newer Brightfield may run it."),
        "{said}"
    );
    assert!(!said.contains("full edition"), "{said}");
    assert!(!said.contains("Brightfield Studio"), "{said}");
    assert!(!restricted.offers_trust(), "trust would not lift it");
    let mut steps: Vec<String> = app
        .protocol_model()
        .spine()
        .iter()
        .filter_map(|row| row.step_id().map(str::to_string))
        .collect();
    steps.dedup();
    assert_eq!(steps, ["places", "geocode_places", "summary"]);
    assert_eq!(
        app.availability_of("run-protocol")
            .as_ref()
            .and_then(brightfield_keys::Availability::missing),
        Some(
            "This Protocol is restricted: step geocode_places uses the operator geocode@1, which \
             this version of Brightfield does not know."
        ),
        "a greyed Run names the step that holds it back"
    );
    assert!(
        !app.run_protocol(&ctx),
        "a Protocol with an unknown operator does not run"
    );
    let raised: Vec<(String, String)> = app
        .notifications()
        .iter()
        .map(|n| {
            (
                n.title.to_string(),
                n.body.clone().unwrap_or_default().to_string(),
            )
        })
        .collect();
    assert!(
        raised.iter().any(
            |(title, body)| title == brightfield_shell::beyond_edition::NEWER_TITLE
                && body.contains("Step geocode_places uses the operator geocode@1")
                && body.contains("A newer Brightfield may run it")
        ),
        "the Run names the step and a newer Brightfield: {raised:?}"
    );
}

/// A Protocol with a command step before a step whose operator this Brightfield does not know is
/// named for the operator, in the managed edition too: the full edition would not run it either.
#[test]
fn an_unknown_operator_is_named_ahead_of_an_earlier_step_beyond_the_edition() {
    let dir = protocol(
        "command_then_unknown_operator",
        "name: mixed\nengine: duckdb\nsteps:\n  - name: clean\n    command: uv run clean.py\n  - name: geocode_places\n    op: geocode@1\n",
        &[],
    );
    for edition in [Edition::Managed, Edition::Full] {
        let b = beyond_edition::of_folder(&dir, edition).expect("a step is found");
        assert_eq!(b.step, "geocode_places", "{edition:?}");
        assert_eq!(b.reason, Reason::UnknownOperator("geocode@1".into()));
    }
}

/// A SQL file the stand-in read could not find is named by its path in the Protocol's folder, as
/// arc names it in a Protocol with no unknown operator, so the spine can say the file is absent.
#[test]
fn a_missing_sql_file_beside_an_unknown_operator_is_named_as_written() {
    let dir = protocol(
        "unknown_operator_missing_sql",
        "name: missing\nengine: duckdb\nsteps:\n  - name: places\n    sql: sql/places.sql\n  - name: geocode_places\n    op: geocode@1\n",
        &[],
    );
    let reading = brightfield_shell::unknown_operator::read_protocol(
        &dir,
        &arc::spec::ReadOptions::default(),
    )
    .expect("arc reads it with the step stood in");
    assert!(
        reading
            .warnings
            .iter()
            .any(|w| w.starts_with("could not read sql/places.sql: ")),
        "{:?}",
        reading.warnings
    );
    let folder = dir.to_string_lossy();
    assert!(
        !reading.warnings.iter().any(|w| w.contains(folder.as_ref())),
        "{:?}",
        reading.warnings
    );
}

/// A step naming an unknown operator with no version reads as version `?`, as the spine names an
/// operator step of no version elsewhere, not as `geocode@`.
#[test]
fn an_unknown_operator_of_no_version_reads_as_version_unknown() {
    let dir = protocol(
        "unknown_operator_no_version",
        "name: plain\nengine: duckdb\nsteps:\n  - name: geocode_places\n    op: geocode\n",
        &[],
    );
    let reading = brightfield_shell::unknown_operator::read_protocol(
        &dir,
        &arc::spec::ReadOptions::default(),
    )
    .expect("arc reads it with the step stood in");
    let op = reading.steps[0]
        .operator
        .as_ref()
        .expect("its operator is named");
    assert_eq!((op.name.as_str(), op.version.as_str()), ("geocode", "?"));
}

/// A check beside an unknown operator whose file is not one query is refused naming its file as
/// written, as it is in a Protocol with no unknown operator.
#[test]
fn a_refused_check_beside_an_unknown_operator_names_its_file_as_written() {
    let dir = protocol(
        "unknown_operator_two_query_check",
        "name: checked\nengine: duckdb\nsteps:\n  - name: places\n    sql: sql/places.sql\n  - name: geocode_places\n    op: geocode@1\n  - name: no_empty_city\n    check: checks/no_empty_city.sql\n    risk: a place with no city is not drawn\n",
        &[
            (
                "sql/places.sql",
                "CREATE TABLE places AS SELECT 'Hobart' AS city;",
            ),
            (
                "checks/no_empty_city.sql",
                "SELECT * FROM places WHERE city = '';\nSELECT 1;\n",
            ),
        ],
    );
    let refused = brightfield_shell::unknown_operator::read_protocol(
        &dir,
        &arc::spec::ReadOptions::default(),
    )
    .expect_err("a check of two queries is refused")
    .to_string();
    assert!(refused.contains("checks/no_empty_city.sql"), "{refused}");
    assert!(
        !refused.contains(dir.to_string_lossy().as_ref()),
        "{refused}"
    );
}

#[test]
fn a_command_inside_a_block_is_beyond_the_managed_edition() {
    let dir = protocol(
        "block_command_step",
        "name: block_cmd\nengine: duckdb\nsteps:\n  - name: gate\n    only_if: \"SELECT true\"\n    steps:\n      - name: clean\n        command: uv run clean.py\n",
        &[],
    );
    let b = found(&dir, Edition::Managed).expect("a command inside a block is found");
    assert_eq!(
        b,
        BeyondEdition {
            step: "clean".into(),
            reason: Reason::CommandStep("uv".into()),
        }
    );
    assert_eq!(found(&dir, Edition::Full), None);
}

#[test]
fn an_unbundled_extension_in_sql_inside_a_block_is_beyond_the_managed_edition() {
    let dir = protocol(
        "block_sql_extension",
        "name: block_ext\nengine: duckdb\nsteps:\n  - name: gate\n    only_if: \"SELECT true\"\n    steps:\n      - name: hex\n        sql: models/hex.sql\n",
        &[(
            "models/hex.sql",
            "LOAD h3;\nCREATE OR REPLACE TABLE hex AS SELECT 1 AS id;\n",
        )],
    );
    let b = found(&dir, Edition::Managed).expect("unbundled extension in block SQL is found");
    assert_eq!(
        b,
        BeyondEdition {
            step: "hex".into(),
            reason: Reason::Extension("h3".into()),
        }
    );
    assert_eq!(found(&dir, Edition::Full), None);
}

#[test]
fn install_in_a_condition_or_wait_query_is_beyond_the_managed_edition() {
    let cond_dir = protocol(
        "block_condition_install",
        "name: cond_install\nengine: duckdb\nsteps:\n  - name: gate\n    only_if: \"INSTALL h3 FROM community; SELECT true\"\n    steps:\n      - name: inner\n        sql: models/inner.sql\n",
        &[("models/inner.sql", "CREATE OR REPLACE TABLE t AS SELECT 1 AS x;\n")],
    );
    let b = found(&cond_dir, Edition::Managed).expect("INSTALL in only_if is found");
    assert_eq!(
        b,
        BeyondEdition {
            step: "gate".into(),
            reason: Reason::Install("h3".into()),
        }
    );
    assert_eq!(found(&cond_dir, Edition::Full), None);

    let wait_dir = protocol(
        "wait_query_install",
        "name: wait_install\nengine: duckdb\nsteps:\n  - name: await_ready\n    wait:\n      for:\n        query: \"INSTALL h3 FROM community; SELECT true\"\n      at_most_sec: 10\n",
        &[],
    );
    let b = found(&wait_dir, Edition::Managed).expect("INSTALL in wait query is found");
    assert_eq!(
        b,
        BeyondEdition {
            step: "await_ready".into(),
            reason: Reason::Install("h3".into()),
        }
    );
    assert_eq!(found(&wait_dir, Edition::Full), None);
}

#[test]
fn an_unbundled_extension_in_a_check_file_is_beyond_the_managed_edition_inside_a_block_or_out() {
    let flat_dir = protocol(
        "flat_check_extension",
        "name: flat_check_ext\nengine: duckdb\nsteps:\n  - name: load\n    sql: models/load.sql\n  - name: check_h3\n    check: checks/check_h3.sql\n    risk: bad cells\n",
        &[
            ("models/load.sql", "CREATE OR REPLACE TABLE t AS SELECT 1 AS id;\n"),
            ("checks/check_h3.sql", "LOAD h3;\nSELECT * FROM t WHERE false;\n"),
        ],
    );
    let b = found(&flat_dir, Edition::Managed).expect("extension in top-level check is found");
    assert_eq!(
        b,
        BeyondEdition {
            step: "check_h3".into(),
            reason: Reason::Extension("h3".into()),
        }
    );
    assert_eq!(found(&flat_dir, Edition::Full), None);

    let block_dir = protocol(
        "block_check_extension",
        "name: block_check_ext\nengine: duckdb\nsteps:\n  - name: gate\n    only_if: \"SELECT true\"\n    steps:\n      - name: load\n        sql: models/load.sql\n      - name: check_h3\n        check: checks/check_h3.sql\n        risk: bad cells\n",
        &[
            ("models/load.sql", "CREATE OR REPLACE TABLE t AS SELECT 1 AS id;\n"),
            ("checks/check_h3.sql", "LOAD h3;\nSELECT * FROM t WHERE false;\n"),
        ],
    );
    let b = found(&block_dir, Edition::Managed).expect("extension in block check is found");
    assert_eq!(
        b,
        BeyondEdition {
            step: "check_h3".into(),
            reason: Reason::Extension("h3".into()),
        }
    );
    assert_eq!(found(&block_dir, Edition::Full), None);
}

#[test]
fn database_write_is_judged_by_its_connection() {
    let sqlite_dir = protocol(
        "database_write_sqlite",
        "name: write_sqlite\nengine: duckdb\nconnections:\n  local_sq:\n    type: sqlite\n    path: app.sqlite\n    read_only: false\nsteps:\n  - name: prepare\n    sql: models/prepare.sql\n  - name: publish_orders\n    op: database_write@1\n    with:\n      table: orders\n      connection: local_sq\n      into: orders\n      mode: replace\n",
        &[("models/prepare.sql", "CREATE OR REPLACE TABLE orders AS SELECT 1 AS id;\n")],
    );
    assert_eq!(found(&sqlite_dir, Edition::Managed), None);
    assert_eq!(found(&sqlite_dir, Edition::Full), None);

    let sqlite_with = serde_json::json!({
        "table": "orders",
        "connection": "local_sq",
        "into": "orders",
        "mode": "replace",
    });
    assert_eq!(
        beyond_edition::operator_step_in(
            &sqlite_dir,
            "publish_orders",
            "database_write@1",
            &sqlite_with,
            Edition::Managed,
        ),
        None
    );

    let bq_dir = protocol(
        "database_write_bigquery",
        "name: write_bq\nengine: duckdb\nconnections:\n  warehouse:\n    type: bigquery\n    database: analytics\n    read_only: false\nsteps:\n  - name: prepare\n    sql: models/prepare.sql\n  - name: publish_orders\n    op: database_write@1\n    with:\n      table: orders\n      connection: warehouse\n      into: sales.orders\n      mode: replace\n",
        &[("models/prepare.sql", "CREATE OR REPLACE TABLE orders AS SELECT 1 AS id;\n")],
    );
    let bq_manifest = Manifest::load(&bq_dir).expect("bigquery write manifest loads");
    let expected = BeyondEdition {
        step: "publish_orders".into(),
        reason: Reason::Extension("bigquery".into()),
    };
    assert_eq!(found(&bq_dir, Edition::Managed), Some(expected.clone()));
    assert_eq!(
        every_step_beyond(&bq_dir, &bq_manifest, Edition::Managed),
        vec![expected.clone()],
        "referenced BigQuery connection should be attributed to publish_orders once"
    );
    assert_eq!(found(&bq_dir, Edition::Full), None);

    let bq_with = serde_json::json!({
        "table": "orders",
        "connection": "warehouse",
        "into": "sales.orders",
        "mode": "replace",
    });
    assert_eq!(
        beyond_edition::operator_step_in(
            &bq_dir,
            "publish_orders",
            "database_write@1",
            &bq_with,
            Edition::Managed,
        ),
        Some(expected.clone())
    );
    assert_eq!(
        beyond_edition::operator_step_with_connections(
            "publish_orders",
            "database_write@1",
            &bq_with,
            &bq_manifest.connections,
            Edition::Managed,
        ),
        Some(expected)
    );
    assert_eq!(
        beyond_edition::operator_step_with_connections(
            "publish_orders",
            "database_write@1",
            &bq_with,
            &bq_manifest.connections,
            Edition::Full,
        ),
        None
    );
}
