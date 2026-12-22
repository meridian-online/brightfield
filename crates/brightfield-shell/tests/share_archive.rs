//! Writing a Protocol as a shareable `.zip` archive from the allow-list, checking it with the
//! archive opener's own checks before moving it to its destination, and drawing its panels from
//! shipped `.results/` Parquet files before Trust.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use arc::spec::{MANIFEST_FILENAME, VERSIONS_FILENAME};
use brightfield_shell::discovery::MODEL_FILE;
use brightfield_shell::protocol_archive::{self, Limits};

const SOURCES_FILE: &str = ".sources.json";
use crate::support::harness::runner;
use brightfield_shell::protocol_panels::{load_shipped, OpenProblem, ProtocolPanels};
use brightfield_shell::run::Run;
use brightfield_shell::share_protocol::{
    write_archive, write_archive_within, RESULTS_DIR, SEED_LIMIT,
};

/// Shared scratch root for this test binary, keeping arc and Brightfield state out of the home
/// directory.
fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-share-archive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols", "work"] {
            std::fs::create_dir_all(root.join(sub)).expect("a scratch folder");
        }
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
        root
    })
}

fn run_protocol(dir: &Path) {
    let finished = Run::begin(&runner(), dir, || {}).wait();
    assert!(
        finished.succeeded,
        "arc run in {} failed:\n{}",
        dir.display(),
        finished.log
    );
}

fn write_file(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent dirs");
    }
    std::fs::write(path, bytes).expect("write fixture file");
}

fn measures_csv() -> &'static [u8] {
    b"region,amount,units\nNorth,120.5,10\nSouth,85.0,7\nEast,210.25,18\nWest,154.0,12\n"
}

fn overview_panel() -> &'static str {
    "\
title: Revenue by region
plot:
  - mark: barY
    data: { from: measures }
    x: region
    y: amount
"
}

fn derived_panel() -> &'static str {
    "\
title: Average per unit
data:
  per_unit: \"SELECT region, amount / units AS unit_price FROM measures\"
plot:
  - mark: barY
    data: { from: per_unit }
    x: region
    y: unit_price
"
}

/// Make a runnable Protocol with a travelling seed CSV, one SQL step, and two panels (one direct,
/// one with a SQL query over the table). Uses arc's default external database (no `db:` in the
/// manifest), matching how newly made Protocols store their working database.
fn make_runnable_protocol(dir: &Path, name: &str) {
    write_file(&dir.join("data/measures.csv"), measures_csv());
    write_file(
        &dir.join("models/01_measures.sql"),
        b"CREATE OR REPLACE TABLE measures AS SELECT * FROM read_csv('data/measures.csv');\n",
    );
    write_file(
        &dir.join("panels/01_overview.yaml"),
        overview_panel().as_bytes(),
    );
    write_file(
        &dir.join("panels/02_derived.yaml"),
        derived_panel().as_bytes(),
    );
    let manifest = format!(
        "name: \"{name}\"\nengine: duckdb\nsteps:\n  - name: measures\n    sql: models/01_measures.sql\n"
    );
    write_file(&dir.join(MANIFEST_FILENAME), manifest.as_bytes());
}

fn zip_entry_names(zip_path: &Path) -> (BTreeSet<String>, bool) {
    let file = std::fs::File::open(zip_path).expect("open zip");
    let mut archive = zip::ZipArchive::new(file).expect("read zip");
    let mut names = BTreeSet::new();
    let mut any_symlink = false;
    for i in 0..archive.len() {
        let entry = archive.by_index_raw(i).expect("zip entry");
        if entry.is_symlink() {
            any_symlink = true;
        }
        names.insert(entry.name().to_string());
    }
    (names, any_symlink)
}

#[test]
fn an_archive_unpacks_and_its_charts_draw_before_trust() {
    let root = scratch();
    let src = root.join("work/draw_before_trust/sales");
    make_runnable_protocol(&src, "sales");
    run_protocol(&src);

    let out = root.join("work/draw_before_trust/out/sales.zip");
    let written = write_archive(&src, &out).expect("write_archive succeeds");
    assert_eq!(written, out);
    assert!(out.is_file());

    let protocols = root.join("work/draw_before_trust/unpacked_protocols");
    let unpacked = protocol_archive::unpack(&out, &protocols).expect("opener unpacks archive");
    assert_eq!(
        unpacked.file_name().and_then(|n| n.to_str()),
        Some("sales"),
        "top folder keeps the Protocol's name"
    );
    assert!(
        unpacked
            .join(RESULTS_DIR)
            .join("measures.parquet")
            .is_file(),
        "shipped .results/ carries the panel table as Parquet"
    );

    // No database lives inside the unpacked folder; `load_shipped` draws from `.results/`.
    let viewport = brightfield_shell::panel_tiles::viewport(egui::vec2(480.0, 320.0));
    let panels = load_shipped(&unpacked, viewport).expect("load_shipped draws from .results/");
    assert!(panels.confined, "shipped panels open confined");
    assert_eq!(panels.tiles.len(), 2);
    for tile in &panels.tiles {
        assert!(
            tile.outcome.is_ok(),
            "tile {} failed to draw before Trust: {:?}",
            tile.file.display(),
            tile.outcome.as_ref().err()
        );
    }

    // Even when drawing from `.results/`, a panel trying to read an outside file is refused.
    let secret = root.join("work/draw_before_trust/secret.csv");
    write_file(&secret, measures_csv());
    write_file(
        &unpacked.join("panels/03_outside.yaml"),
        format!(
            "title: Outside\ndata:\n  leaked: {{ file: {} }}\nplot:\n  - mark: barY\n    data: {{ from: leaked }}\n    x: region\n    y: amount\n",
            secret.display()
        )
        .as_bytes(),
    );
    let restricted = load_shipped(&unpacked, viewport).expect("other tiles still draw");
    let outside_tile = restricted
        .tiles
        .iter()
        .find(|t| t.file == Path::new("panels/03_outside.yaml"))
        .expect("outside tile present");
    let refused = format!("{:?}", outside_tile.outcome.as_ref().err());
    assert!(
        refused.contains("disabled by configuration"),
        "confined draw refuses outside file reads: {refused}"
    );
}

/// The files `panels` holds a tile for, in tile order, each with whether it drew.
fn tile_outcomes(panels: &ProtocolPanels) -> Vec<(String, bool)> {
    panels
        .tiles
        .iter()
        .map(|t| (t.file.to_string_lossy().into_owned(), t.outcome.is_ok()))
        .collect()
}

/// A Protocol made by [`make_runnable_protocol`] with its two charts in `charts/`, a dashboard
/// arranging both by name, and no `panels/`.
fn make_charted_protocol(dir: &Path, name: &str) {
    make_runnable_protocol(dir, name);
    std::fs::rename(dir.join("panels"), dir.join("charts")).unwrap();
    write_file(
        &dir.join("dashboards/both.yaml"),
        b"hconcat:\n  - chart: 01_overview\n  - chart: 02_derived\n",
    );
}

#[test]
fn an_archives_charts_and_dashboards_draw_before_trust() {
    let root = scratch();
    let src = root.join("work/charts_before_trust/sales");
    make_charted_protocol(&src, "sales");
    run_protocol(&src);
    let zip = root.join("work/charts_before_trust/sales.zip");
    write_archive(&src, &zip).expect("write_archive succeeds");
    let unpacked =
        protocol_archive::unpack(&zip, &root.join("work/charts_before_trust/unpacked")).unwrap();
    assert!(!unpacked.join("panels").exists());

    let viewport = brightfield_shell::panel_tiles::viewport(egui::vec2(480.0, 320.0));
    let mut shipped = load_shipped(&unpacked, viewport).expect("draws from .results/");
    let all = [
        ("dashboards/both.yaml".to_string(), true),
        ("charts/01_overview.yaml".to_string(), true),
        ("charts/02_derived.yaml".to_string(), true),
    ];
    assert_eq!(tile_outcomes(&shipped), all);
    // A window resize composes the tiles again from what each holds.
    shipped.compose_tiles_at(viewport, shipped.mode);
    assert_eq!(tile_outcomes(&shipped), all);

    // An exact copy of a chart in `panels/` is not drawn a second time; any other panel is.
    std::fs::create_dir_all(unpacked.join("panels")).unwrap();
    std::fs::copy(
        unpacked.join("charts/01_overview.yaml"),
        unpacked.join("panels/01_overview.yaml"),
    )
    .unwrap();
    write_file(
        &unpacked.join("panels/03_units.yaml"),
        overview_panel().replace("y: amount", "y: units").as_bytes(),
    );
    let shipped = load_shipped(&unpacked, viewport).expect("still draws");
    let mut with_panel = all.to_vec();
    with_panel.push(("panels/03_units.yaml".to_string(), true));
    assert_eq!(tile_outcomes(&shipped), with_panel);
}

#[test]
fn charts_and_dashboards_before_trust_read_nothing_outside_the_shipped_results() {
    let root = scratch();
    let src = root.join("work/charts_confined/sales");
    make_charted_protocol(&src, "sales");
    run_protocol(&src);
    let zip = root.join("work/charts_confined/sales.zip");
    write_archive(&src, &zip).expect("write_archive succeeds");
    let unpacked =
        protocol_archive::unpack(&zip, &root.join("work/charts_confined/unpacked")).unwrap();

    let secret = root.join("work/charts_confined/secret.csv");
    write_file(&secret, measures_csv());
    let leak = format!(
        "data:\n  leaked: {{ file: {} }}\nplot:\n  - mark: barY\n    data: {{ from: leaked }}\n    x: region\n    y: amount\n",
        secret.display()
    );
    write_file(&unpacked.join("charts/03_outside.yaml"), leak.as_bytes());
    write_file(
        &unpacked.join("dashboards/outside.yaml"),
        b"hconcat:\n  - chart: 01_overview\n  - chart: 03_outside\n",
    );

    let viewport = brightfield_shell::panel_tiles::viewport(egui::vec2(480.0, 320.0));
    let shipped = load_shipped(&unpacked, viewport).expect("the other tiles draw");
    assert_eq!(
        tile_outcomes(&shipped),
        [
            ("dashboards/both.yaml".to_string(), true),
            ("dashboards/outside.yaml".to_string(), false),
            ("charts/01_overview.yaml".to_string(), true),
            ("charts/02_derived.yaml".to_string(), true),
            ("charts/03_outside.yaml".to_string(), false),
        ]
    );
    for tile in shipped.tiles.iter().filter(|t| t.outcome.is_err()) {
        let refused = format!("{:?}", tile.outcome.as_ref().err());
        assert!(
            refused.contains("disabled by configuration"),
            "{}: {refused}",
            tile.file.display()
        );
    }
}

#[cfg(unix)]
#[test]
fn a_chart_file_linked_from_outside_the_folder_is_refused_before_trust() {
    let root = scratch();
    let src = root.join("work/charts_symlink/sales");
    make_charted_protocol(&src, "sales");
    run_protocol(&src);
    let zip = root.join("work/charts_symlink/sales.zip");
    write_archive(&src, &zip).expect("write_archive succeeds");
    let unpacked =
        protocol_archive::unpack(&zip, &root.join("work/charts_symlink/unpacked")).unwrap();
    let outside = root.join("work/charts_symlink/outside.yaml");
    let units = overview_panel().replace("y: amount", "y: units");
    write_file(&outside, units.as_bytes());
    std::os::unix::fs::symlink(&outside, unpacked.join("charts/03_linked.yaml")).unwrap();
    // A panel inside the folder with the linked file's bytes still draws, and a panel linking
    // outside to a chart's bytes is refused rather than taken for a copy of the chart.
    write_file(&unpacked.join("panels/01_units.yaml"), units.as_bytes());
    let twin = root.join("work/charts_symlink/twin.yaml");
    write_file(&twin, overview_panel().as_bytes());
    std::os::unix::fs::symlink(&twin, unpacked.join("panels/02_twin.yaml")).unwrap();
    write_file(
        &unpacked.join("dashboards/linked.yaml"),
        b"hconcat:\n  - chart: 03_linked\n",
    );

    let viewport = brightfield_shell::panel_tiles::viewport(egui::vec2(480.0, 320.0));
    let mut shipped = load_shipped(&unpacked, viewport).expect("the other tiles draw");
    // Composing again at another size keeps the refusal.
    for _ in 0..2 {
        let refused: Vec<(String, String)> = shipped
            .tiles
            .iter()
            .filter_map(|t| {
                let problems = t.outcome.as_ref().err()?;
                Some((t.file.to_string_lossy().into_owned(), problems[0].message()))
            })
            .collect();
        let files: Vec<&str> = refused.iter().map(|(file, _)| file.as_str()).collect();
        assert_eq!(
            files,
            [
                "dashboards/linked.yaml",
                "charts/03_linked.yaml",
                "panels/02_twin.yaml",
            ]
        );
        assert!(
            tile_outcomes(&shipped).contains(&("panels/01_units.yaml".to_string(), true)),
            "the panel inside the folder draws"
        );
        for (file, said) in &refused {
            assert!(
                said.contains("outside the Protocol folder"),
                "{file}: {said}"
            );
        }
        shipped.compose_tiles_at(viewport, shipped.mode);
    }
}

#[test]
fn an_archive_holds_only_what_the_allow_list_names() {
    let root = scratch();
    let src = root.join("work/allow_list/quarterly");
    write_file(&src.join("data/measures.csv"), measures_csv());
    write_file(
        &src.join("models/01_measures.sql"),
        b"CREATE OR REPLACE TABLE measures AS SELECT * FROM read_csv('data/measures.csv');\n",
    );
    // A manifest-named SQL file outside `models/` must travel too.
    write_file(
        &src.join("queries/02_totals.sql"),
        b"CREATE OR REPLACE TABLE totals AS SELECT SUM(amount) AS total FROM measures;\n",
    );
    write_file(
        &src.join("panels/overview.yaml"),
        overview_panel().as_bytes(),
    );
    write_file(&src.join("report.md"), b"# Quarterly report\n");
    write_file(
        &src.join("packages/measures/datapackage.json"),
        br#"{"name":"measures","resources":[{"name":"measures","path":"../../data/measures.csv"}]}"#,
    );
    write_file(
        &src.join(SOURCES_FILE),
        br#"{"tables":[{"name":"measures","file":"data/measures.csv"}]}"#,
    );
    write_file(&src.join(MODEL_FILE), b"name: quarterly\ndatasets: []\n");
    write_file(
        &src.join(VERSIONS_FILENAME),
        b"{\"ts\":\"2026-12-01T00:00:00Z\",\"event\":\"init\"}\n",
    );
    write_file(
        &src.join("arcform-log.txt"),
        b"{\"ts\":\"2026-11-30T00:00:00Z\",\"event\":\"legacy\"}\n",
    );

    // Excluded and stray files that must NEVER enter the archive.
    write_file(&src.join(".env"), b"API_KEY=secret-value\n");
    write_file(&src.join(".profile/measures.parquet"), b"fake profile");
    write_file(&src.join("exports/previous.zip"), b"fake previous export");
    write_file(&src.join("big.bin"), &vec![0xAB; 64 * 1024]);
    write_file(&src.join(".DS_Store"), b"finder junk");
    write_file(&src.join("models/.hidden.sql"), b"SELECT 1;\n");

    let manifest = "\
name: quarterly
engine: duckdb
db: build/quarterly.duckdb
dotenv:
  - .env
steps:
  - name: measures
    sql: models/01_measures.sql
  - name: totals
    sql: queries/02_totals.sql
";
    write_file(&src.join(MANIFEST_FILENAME), manifest.as_bytes());
    run_protocol(&src);
    assert!(
        src.join("build/quarterly.duckdb").is_file(),
        "run created the inside working database"
    );

    let out = src.join("exports/quarterly.zip");
    write_archive(&src, &out).expect("write_archive succeeds");

    let (entries, any_symlink) = zip_entry_names(&out);
    assert!(!any_symlink, "archive must hold no symlink entries");

    let expected: BTreeSet<String> = [
        "quarterly/arcform.yaml",
        "quarterly/models/01_measures.sql",
        "quarterly/queries/02_totals.sql",
        "quarterly/panels/overview.yaml",
        "quarterly/report.md",
        "quarterly/packages/measures/datapackage.json",
        "quarterly/.sources.json",
        "quarterly/model.ossie.yaml",
        &format!("quarterly/{VERSIONS_FILENAME}"),
        "quarterly/arcform-log.txt",
        "quarterly/data/measures.csv",
        &format!("quarterly/{RESULTS_DIR}/measures.parquet"),
        &format!("quarterly/{RESULTS_DIR}/run-summary.json"),
    ]
    .into_iter()
    .map(ToString::to_string)
    .collect();

    assert_eq!(
        entries, expected,
        "archive entries must match the allow-list exactly"
    );
}

#[test]
fn a_protocol_with_a_spaced_unicode_name_round_trips() {
    let root = scratch();
    let folder_name = "Ventes été 2026";
    // arc enforces `[a-z][a-z0-9_]*` on `arcform.yaml`'s `name:`, so Brightfield
    // keeps the spaced Unicode display name on the folder and writes its
    // normalised form in the manifest.
    let manifest_name = "ventes__t__2026";
    let src = root.join("work/unicode").join(folder_name);
    make_runnable_protocol(&src, manifest_name);
    run_protocol(&src);

    let out = root.join("work/unicode/Ventes été 2026.zip");
    write_archive(&src, &out).expect("write_archive handles spaces and Unicode");

    let protocols = root.join("work/unicode/unpacked");
    let unpacked = protocol_archive::unpack(&out, &protocols).expect("opener unpacks Unicode zip");
    assert_eq!(
        unpacked.file_name().and_then(|n| n.to_str()),
        Some(folder_name),
        "unpacked folder keeps the exact spaced Unicode name"
    );

    let viewport = brightfield_shell::panel_tiles::viewport(egui::vec2(480.0, 320.0));
    let panels = load_shipped(&unpacked, viewport).expect("Unicode Protocol draws before Trust");
    assert_eq!(panels.name, manifest_name);
    assert!(panels.tiles.iter().all(|t| t.outcome.is_ok()));
}

#[test]
fn a_blocked_or_unbrought_protocol_writes_nothing() {
    let root = scratch();

    // 1. A local source over SEED_LIMIT blocks sharing.
    let too_large_dir = root.join("work/refused/too_large");
    let big_csv = too_large_dir.join("data/huge.csv");
    std::fs::create_dir_all(big_csv.parent().unwrap()).unwrap();
    let f = std::fs::File::create(&big_csv).unwrap();
    f.set_len(SEED_LIMIT + 1).unwrap();
    write_file(
        &too_large_dir.join("models/01_load.sql"),
        b"CREATE OR REPLACE TABLE t AS SELECT * FROM read_csv('data/huge.csv');\n",
    );
    write_file(
        &too_large_dir.join(MANIFEST_FILENAME),
        b"name: too_large\nengine: duckdb\nsteps:\n  - name: load\n    sql: models/01_load.sql\n",
    );
    let out_large = root.join("work/refused/out/too_large.zip");
    let err = write_archive(&too_large_dir, &out_large).expect_err("over-limit source refused");
    assert!(err.contains("huge.csv"), "unexpected error: {err}");
    assert!(!out_large.exists(), "refused archive must write nothing");

    // 2. A small outside source not yet brought in refuses sharing.
    let outside_csv = root.join("work/refused/outside/orders.csv");
    write_file(&outside_csv, measures_csv());
    let unbrought_dir = root.join("work/refused/unbrought");
    write_file(
        &unbrought_dir.join("models/01_load.sql"),
        format!(
            "CREATE OR REPLACE TABLE orders AS SELECT * FROM read_csv('{}');\n",
            outside_csv.display()
        )
        .as_bytes(),
    );
    write_file(
        &unbrought_dir.join(MANIFEST_FILENAME),
        b"name: unbrought\nengine: duckdb\nsteps:\n  - name: load\n    sql: models/01_load.sql\n",
    );
    let out_unbrought = root.join("work/refused/out/unbrought.zip");
    let err = write_archive(&unbrought_dir, &out_unbrought).expect_err("unbrought source refused");
    assert!(!err.is_empty());
    assert!(!out_unbrought.exists(), "unbrought archive writes nothing");

    // 3. A symlink inside the folder pointing to an outside file counts as outside and is refused.
    #[cfg(unix)]
    {
        let symlink_dir = root.join("work/refused/symlink_out");
        std::fs::create_dir_all(symlink_dir.join("data")).unwrap();
        std::os::unix::fs::symlink(&outside_csv, symlink_dir.join("data/orders.csv")).unwrap();
        write_file(
            &symlink_dir.join("models/01_load.sql"),
            b"CREATE OR REPLACE TABLE orders AS SELECT * FROM read_csv('data/orders.csv');\n",
        );
        write_file(
            &symlink_dir.join(MANIFEST_FILENAME),
            b"name: symlink_out\nengine: duckdb\nsteps:\n  - name: load\n    sql: models/01_load.sql\n",
        );
        let out_sym = root.join("work/refused/out/symlink_out.zip");
        write_archive(&symlink_dir, &out_sym).expect_err("escaping symlink source refused");
        assert!(!out_sym.exists(), "escaping symlink archive writes nothing");
    }
}

#[test]
fn an_archive_over_the_openers_size_limit_is_refused_before_it_is_written() {
    let root = scratch();
    let src = root.join("work/over_limit/results");
    make_runnable_protocol(&src, "results");
    run_protocol(&src);

    // A byte limit smaller than the generated `.results/measures.parquet` refuses before writing.
    let out_bytes = root.join("work/over_limit/out/too_big.zip");
    let tight_bytes = Limits {
        entries: Limits::ARCHIVE.entries,
        bytes: 256,
    };
    let err = write_archive_within(&src, &out_bytes, tight_bytes)
        .expect_err("archive past opener byte limit is refused");
    assert!(
        err.contains("more than"),
        "error names the size limit: {err}"
    );
    assert!(
        !out_bytes.exists(),
        "no file is left at out when over byte limit"
    );

    // An entry limit smaller than the archive's allow-list refuses before writing.
    let out_entries = root.join("work/over_limit/out/too_many.zip");
    let tight_entries = Limits {
        entries: 1,
        bytes: Limits::ARCHIVE.bytes,
    };
    let err = write_archive_within(&src, &out_entries, tight_entries)
        .expect_err("archive past opener entry limit is refused");
    assert!(
        err.contains("entries"),
        "error names the entry limit: {err}"
    );
    assert!(
        !out_entries.exists(),
        "no file is left at out when over entry limit"
    );
}

#[test]
fn load_shipped_returns_not_run_when_folder_has_neither_database_nor_results() {
    let root = scratch();
    let src = root.join("work/not_run/fresh");
    make_runnable_protocol(&src, "fresh");

    let viewport = brightfield_shell::panel_tiles::viewport(egui::vec2(480.0, 320.0));
    let problem = load_shipped(&src, viewport)
        .err()
        .expect("unrun Protocol with no .results/ returns OpenProblem::NotRun");
    assert!(
        matches!(problem, OpenProblem::NotRun { .. }),
        "expected NotRun, got {problem:?}"
    );

    // An empty `.results/` folder still counts as not run.
    std::fs::create_dir_all(src.join(RESULTS_DIR)).unwrap();
    let problem = load_shipped(&src, viewport)
        .err()
        .expect("empty .results/ returns OpenProblem::NotRun");
    assert!(
        matches!(problem, OpenProblem::NotRun { .. }),
        "expected NotRun for empty .results/, got {problem:?}"
    );
}

#[test]
fn an_unpacked_archive_re_runs_after_trust_and_re_shares_before_running() {
    let root = scratch();
    let src = root.join("work/roundtrip_rerun/sales");
    make_runnable_protocol(&src, "sales");
    run_protocol(&src);

    let first_zip = root.join("work/roundtrip_rerun/first.zip");
    write_archive(&src, &first_zip).expect("first archive succeeds");

    let protocols = root.join("work/roundtrip_rerun/unpacked");
    let unpacked = protocol_archive::unpack(&first_zip, &protocols).expect("unpack first archive");

    // Re-sharing before running locally carries `.results/` forward so the next receiver still sees
    // the charts before Trust.
    let second_zip = root.join("work/roundtrip_rerun/second.zip");
    write_archive(&unpacked, &second_zip).expect("re-share before run succeeds");
    let unpacked_again = protocol_archive::unpack(
        &second_zip,
        &root.join("work/roundtrip_rerun/unpacked_again"),
    )
    .expect("unpack second archive");
    let viewport = brightfield_shell::panel_tiles::viewport(egui::vec2(480.0, 320.0));
    let shipped = load_shipped(&unpacked_again, viewport).expect("re-shared archive draws");
    assert_eq!(shipped.tiles.len(), 2);
    assert!(shipped.tiles.iter().all(|t| t.outcome.is_ok()));

    // Running the unpacked Protocol reproduces its database and draws cleanly through `load`.
    run_protocol(&unpacked);
    let live = brightfield_shell::protocol_panels::load(&unpacked, viewport)
        .expect("trusted load after arc run succeeds");
    assert!(!live.confined);
    assert_eq!(live.tiles.len(), 2);
    assert!(live.tiles.iter().all(|t| t.outcome.is_ok()));
}

#[cfg(unix)]
#[test]
fn load_shipped_refuses_symlinks_escaping_the_protocol_folder() {
    let root = scratch();
    let src = root.join("work/results_symlink/donor");
    make_runnable_protocol(&src, "donor");
    run_protocol(&src);
    let donor_zip = root.join("work/results_symlink/donor.zip");
    write_archive(&src, &donor_zip).expect("donor archive succeeds");
    let donor_unpacked = protocol_archive::unpack(
        &donor_zip,
        &root.join("work/results_symlink/donor_unpacked"),
    )
    .expect("unpack donor");
    let outside_parquet = donor_unpacked.join(RESULTS_DIR).join("measures.parquet");
    assert!(outside_parquet.is_file());

    let victim = root.join("work/results_symlink/victim");
    make_runnable_protocol(&victim, "victim");
    std::fs::create_dir_all(victim.join(RESULTS_DIR)).unwrap();
    std::os::unix::fs::symlink(
        &outside_parquet,
        victim.join(RESULTS_DIR).join("measures.parquet"),
    )
    .unwrap();

    let viewport = brightfield_shell::panel_tiles::viewport(egui::vec2(480.0, 320.0));
    let problem = load_shipped(&victim, viewport)
        .err()
        .expect("escaping symlink as the only .results/ file is refused as NotRun");
    assert!(matches!(problem, OpenProblem::NotRun { .. }));
}

#[cfg(unix)]
#[test]
fn an_in_folder_symlink_source_unpacks_and_runs_without_link_entries() {
    let root = scratch();
    let src = root.join("work/in_folder_symlink/linked");
    write_file(&src.join("data/2026-11.csv"), measures_csv());
    std::os::unix::fs::symlink(Path::new("2026-11.csv"), src.join("data/current.csv")).unwrap();
    write_file(&src.join("raw/extra.csv"), measures_csv());
    std::os::unix::fs::symlink(Path::new("raw"), src.join("linked")).unwrap();
    write_file(
        &src.join("models/01_measures.sql"),
        b"\
CREATE OR REPLACE TABLE measures AS
SELECT * FROM read_csv('data/current.csv')
UNION ALL
SELECT * FROM read_csv('linked/extra.csv')
UNION ALL
SELECT * FROM read_csv('linked/*.csv');
",
    );
    write_file(
        &src.join("panels/overview.yaml"),
        overview_panel().as_bytes(),
    );
    write_file(
        &src.join(MANIFEST_FILENAME),
        b"name: linked\nengine: duckdb\nsteps:\n  - name: measures\n    sql: models/01_measures.sql\n",
    );
    run_protocol(&src);

    let zip_path = root.join("work/in_folder_symlink/linked.zip");
    write_archive(&src, &zip_path).expect("in-folder symlink Protocol archives cleanly");

    let (entries, any_symlink) = zip_entry_names(&zip_path);
    assert!(!any_symlink, "archive must contain no symlink entries");
    assert!(
        entries.contains("linked/data/current.csv"),
        "archive stores file symlink under SQL's path: {entries:?}"
    );
    assert!(
        entries.contains("linked/linked/extra.csv"),
        "archive stores linked-dir file under SQL's path: {entries:?}"
    );

    let unpacked =
        protocol_archive::unpack(&zip_path, &root.join("work/in_folder_symlink/unpacked"))
            .expect("opener unpacks archive");
    let viewport = brightfield_shell::panel_tiles::viewport(egui::vec2(480.0, 320.0));
    let shipped = load_shipped(&unpacked, viewport).expect("charts draw before Trust");
    assert!(shipped.tiles.iter().all(|t| t.outcome.is_ok()));

    // Running on the receiver succeeds because every path the SQL reads exists as a real file.
    run_protocol(&unpacked);
}

#[test]
fn a_panel_table_that_fails_to_snapshot_refuses_to_write_an_archive() {
    let root = scratch();
    let src = root.join("work/unwritable_results/broken");
    let long = "é".repeat(100);
    write_file(&src.join("data/measures.csv"), measures_csv());
    write_file(
        &src.join("models/01_measures.sql"),
        format!(
            "CREATE OR REPLACE TABLE \"{long}\" AS SELECT * FROM read_csv('data/measures.csv');\n"
        )
        .as_bytes(),
    );
    write_file(
        &src.join("panels/overview.yaml"),
        overview_panel()
            .replace("from: measures", &format!("from: \"{long}\""))
            .as_bytes(),
    );
    write_file(
        &src.join(MANIFEST_FILENAME),
        b"name: broken\nengine: duckdb\nsteps:\n  - name: measures\n    sql: models/01_measures.sql\n",
    );
    run_protocol(&src);

    let out = root.join("work/unwritable_results/out/broken.zip");
    let err = write_archive(&src, &out)
        .expect_err("unwritable panel table refuses archiving instead of shipping missing results");
    assert!(err.contains(&long), "error names the skipped table: {err}");
    assert!(!out.exists(), "refused archive writes nothing at out");
}

#[test]
fn write_archive_confines_database_views_from_reading_outside_files() {
    let root = scratch();
    let secret = root.join("work/confined_share/secret.csv");
    write_file(&secret, b"region,amount\nSECRET_TOKEN,999\n");

    let src = root.join("work/confined_share/untrusted");
    write_file(&src.join("data/measures.csv"), measures_csv());
    write_file(
        &src.join("models/01_measures.sql"),
        b"CREATE OR REPLACE TABLE measures AS SELECT * FROM read_csv('data/measures.csv');\n",
    );
    write_file(
        &src.join("panels/overview.yaml"),
        overview_panel().as_bytes(),
    );
    write_file(
        &src.join(MANIFEST_FILENAME),
        b"\
name: untrusted
engine: duckdb
db: build/untrusted.duckdb
steps:
  - name: measures
    sql: models/01_measures.sql
",
    );

    // Hand-craft a shipped database whose view `measures` attempts to exfiltrate an outside file.
    std::fs::create_dir_all(src.join("build")).unwrap();
    {
        let conn = duckdb::Connection::open(src.join("build/untrusted.duckdb")).unwrap();
        conn.execute_batch(&format!(
            "CREATE VIEW measures AS SELECT * FROM read_csv('{}');",
            secret.display()
        ))
        .unwrap();
    }

    let share_plan = brightfield_shell::share_protocol::plan(&src).expect("plan succeeds");
    assert_eq!(
        share_plan.results_bytes, 0,
        "confined planning must not read the outside file through the view"
    );

    let out = root.join("work/confined_share/out/untrusted.zip");
    let err = write_archive(&src, &out)
        .expect_err("write_archive must refuse a database view reading outside files");
    assert!(
        err.contains("measures") && err.contains("disabled by configuration"),
        "expected confined refusal naming the view: {err}"
    );
    assert!(!out.exists(), "refused archive writes nothing at out");
}

#[test]
fn share_archive_packs_configured_report_report_tables_and_run_summary() {
    let root = scratch();
    let src = root.join("work/bound_report_archive/brief_proto");
    write_file(&src.join("data/orders.csv"), measures_csv());
    write_file(
        &src.join("models/01_orders.sql"),
        b"CREATE OR REPLACE TABLE orders AS SELECT * FROM read_csv('data/orders.csv');\n",
    );
    // Table referenced ONLY by the report (not by any chart, dashboard, or panel).
    write_file(
        &src.join("models/02_report_summary.sql"),
        b"CREATE OR REPLACE TABLE report_summary AS SELECT count(*)::BIGINT AS row_count, 'East' AS top_region FROM orders;\n",
    );
    // Table referenced by nothing at all — must NOT be exported to `.results/`.
    write_file(
        &src.join("models/03_unused.sql"),
        b"CREATE OR REPLACE TABLE internal_scratch AS SELECT 1 AS n;\n",
    );
    write_file(
        &src.join("measures/kpis.sql"),
        b"SELECT sum(amount)::DOUBLE AS total_amount FROM orders;\n",
    );
    write_file(
        &src.join("checks/positive_amounts.sql"),
        b"SELECT region, amount FROM orders WHERE amount < 0;\n",
    );
    write_file(
        &src.join("charts/orders_bar.yaml"),
        b"\
title: Orders by region
plot:
  - mark: barY
    data: { from: orders }
    x: region
    y: amount
",
    );
    write_file(
        &src.join("dashboards/overview.yaml"),
        b"\
title: Overview Dashboard
hconcat:
  - chart: orders_bar
",
    );
    write_file(
        &src.join("reports/brief.md"),
        b"\
---
title: Executive Brief
---

Total revenue: {{ measures.kpis.total_amount | .1f }} (top region: {{ tables.report_summary[0].top_region }}).

{{ table(\"report_summary\") }}

<!-- guard: positive_amounts -->
All order amounts were non-negative.
<!-- /guard -->

![Orders chart](charts/orders_bar.yaml)

![](dashboards/overview.yaml)
",
    );
    write_file(
        &src.join(MANIFEST_FILENAME),
        b"\
name: brief_proto
engine: duckdb
report: reports/brief.md
steps:
  - name: orders
    sql: models/01_orders.sql
  - name: report_summary
    sql: models/02_report_summary.sql
  - name: internal_scratch
    sql: models/03_unused.sql
  - name: kpis
    measure: measures/kpis.sql
  - name: positive_amounts
    check: checks/positive_amounts.sql
    severity: warn
    risk: Negative order amount
",
    );
    run_protocol(&src);

    let out = root.join("work/bound_report_archive/out/brief_proto.zip");
    write_archive(&src, &out).expect("write_archive succeeds for bound-report Protocol");

    let (entries, any_symlink) = zip_entry_names(&out);
    assert!(!any_symlink, "archive must hold no symlink entries");
    for required in [
        "brief_proto/arcform.yaml",
        "brief_proto/reports/brief.md",
        "brief_proto/charts/orders_bar.yaml",
        "brief_proto/dashboards/overview.yaml",
        "brief_proto/measures/kpis.sql",
        "brief_proto/checks/positive_amounts.sql",
        &format!("brief_proto/{RESULTS_DIR}/orders.parquet"),
        &format!("brief_proto/{RESULTS_DIR}/report_summary.parquet"),
        &format!("brief_proto/{RESULTS_DIR}/run-summary.json"),
    ] {
        assert!(
            entries.contains(required),
            "expected {required} in archive entries: {entries:?}"
        );
    }
    assert!(
        !entries.contains("brief_proto/report.md"),
        "custom report: path must not fabricate report.md"
    );
    assert!(
        !entries.contains(&format!(
            "brief_proto/{RESULTS_DIR}/internal_scratch.parquet"
        )),
        "unreferenced table must not be exported into .results/: {entries:?}"
    );

    let file = std::fs::File::open(&out).expect("open zip");
    let mut archive = zip::ZipArchive::new(file).expect("read zip");
    let mut summary_json = String::new();
    {
        use std::io::Read as _;
        archive
            .by_name(&format!("brief_proto/{RESULTS_DIR}/run-summary.json"))
            .expect("run-summary.json entry present")
            .read_to_string(&mut summary_json)
            .expect("read run-summary.json");
    }

    let summary: arc::spec::RunSummary =
        serde_json::from_str(&summary_json).expect("run-summary.json parses as RunSummary");
    assert_eq!(summary.outcome, "success");
    assert!(summary.measures.contains_key("kpis.total_amount"));
    assert!(summary.checks.contains_key("positive_amounts"));

    let mut forbidden_fragments: Vec<String> = vec![
        src.to_string_lossy().into_owned(),
        root.to_string_lossy().into_owned(),
        std::env::temp_dir().to_string_lossy().into_owned(),
    ];
    if let Ok(canon) = src.canonicalize() {
        forbidden_fragments.push(canon.to_string_lossy().into_owned());
    }
    for var in [
        "HOME",
        "USERPROFILE",
        "TMPDIR",
        "ARCFORM_DB_DIR",
        "ARCFORM_HISTORY_DIR",
    ] {
        if let Ok(val) = std::env::var(var) {
            if !val.trim().is_empty() {
                forbidden_fragments.push(val);
            }
        }
    }
    for frag in forbidden_fragments {
        let trimmed = frag.trim_end_matches(['/', '\\']);
        if trimmed.len() > 1 {
            assert!(
                !summary_json.contains(trimmed),
                "run-summary.json must not contain host path {trimmed:?}:\n{summary_json}"
            );
        }
    }

    let share_plan = brightfield_shell::share_protocol::plan(&src).expect("plan succeeds");
    assert!(
        share_plan.results_bytes > 0,
        "plan.results_bytes must reflect report tables and run summary"
    );

    // Unpacking and re-sharing before running locally preserves `.results/` tables,
    // `.results/run-summary.json`, `reports/brief.md`, `charts/`, and `dashboards/`.
    let unpacked = protocol_archive::unpack(&out, &root.join("work/bound_report_archive/unpacked"))
        .expect("unpacks bound report zip");
    let reshared = root.join("work/bound_report_archive/out/reshared.zip");
    write_archive(&unpacked, &reshared).expect("re-share before run succeeds");
    let (re_entries, re_symlink) = zip_entry_names(&reshared);
    assert!(!re_symlink);
    assert_eq!(re_entries, entries);

    // A measure-only bound report (no charts, no panels, no table bindings) still receives
    // `.results/run-summary.json` and prepares cleanly before Trust.
    let measure_only = root.join("work/bound_report_archive/measure_only");
    write_file(&measure_only.join("data/orders.csv"), measures_csv());
    write_file(
        &measure_only.join("models/01_orders.sql"),
        b"CREATE OR REPLACE TABLE orders AS SELECT * FROM read_csv('data/orders.csv');\n",
    );
    write_file(
        &measure_only.join("measures/kpis.sql"),
        b"SELECT sum(amount)::DOUBLE AS total_amount FROM orders;\n",
    );
    write_file(
        &measure_only.join("reports/kpi.md"),
        b"Total amount: {{ measures.kpis.total_amount | .2f }}.\n",
    );
    write_file(
        &measure_only.join(MANIFEST_FILENAME),
        b"\
name: measure_only
engine: duckdb
report: reports/kpi.md
steps:
  - name: orders
    sql: models/01_orders.sql
  - name: kpis
    measure: measures/kpis.sql
",
    );
    run_protocol(&measure_only);
    let measure_zip = root.join("work/bound_report_archive/out/measure_only.zip");
    write_archive(&measure_only, &measure_zip).expect("measure-only archive succeeds");
    let unpacked_measure = protocol_archive::unpack(
        &measure_zip,
        &root.join("work/bound_report_archive/unpacked_measure"),
    )
    .expect("measure-only archive unpacks");
    let prepared_measure = brightfield_shell::export::prepare_report(&unpacked_measure, true)
        .expect("confined measure-only report prepares cleanly with zero charts");
    assert!(prepared_measure.input_owned.charts.is_empty());
    assert!(prepared_measure.input_owned.provenance.is_some());

    // Configured missing `report:` target is refused without writing an archive.
    let missing_report = root.join("work/bound_report_archive/missing_report");
    write_file(&missing_report.join("data/orders.csv"), measures_csv());
    write_file(
        &missing_report.join("models/01_orders.sql"),
        b"CREATE OR REPLACE TABLE orders AS SELECT * FROM read_csv('data/orders.csv');\n",
    );
    write_file(
        &missing_report.join(MANIFEST_FILENAME),
        b"name: missing_report\nengine: duckdb\nreport: reports/missing.md\nsteps:\n  - name: orders\n    sql: models/01_orders.sql\n",
    );
    let missing_zip = root.join("work/bound_report_archive/out/missing_report.zip");
    assert!(
        write_archive(&missing_report, &missing_zip).is_err(),
        "missing configured report must refuse archive"
    );
    assert!(!missing_zip.exists());
}

#[test]
fn share_plan_blocks_missing_configured_report() {
    let root = scratch();
    let src = root.join("work/missing_report_plan/proto");
    write_file(&src.join("data/orders.csv"), measures_csv());
    write_file(
        &src.join("models/01_orders.sql"),
        b"CREATE OR REPLACE TABLE orders AS SELECT * FROM read_csv('data/orders.csv');\n",
    );
    write_file(
        &src.join(MANIFEST_FILENAME),
        b"name: missing_report\nengine: duckdb\nreport: reports/missing.md\nsteps:\n  - name: orders\n    sql: models/01_orders.sql\n",
    );

    let share_plan = brightfield_shell::share_protocol::plan(&src)
        .expect("plan surfaces missing configured report as a blocker");
    let blocker = share_plan
        .blocker()
        .expect("missing configured report must set SharePlan::blocker");
    assert!(
        blocker.contains("reports/missing.md"),
        "blocker should name missing configured report path: {blocker}"
    );

    let out = root.join("work/missing_report_plan/out/missing_report.zip");
    let err = write_archive(&src, &out).expect_err("write_archive must refuse missing report");
    assert!(
        err.contains("reports/missing.md"),
        "write_archive error should name missing report: {err}"
    );
    assert!(!out.exists(), "refused archive must write nothing");
}

#[cfg(unix)]
#[test]
fn share_plan_and_write_archive_refuse_escaping_dashboard_chart_symlink() {
    let root = scratch();
    let outside_chart = root.join("work/dashboard_symlink/outside/secret_chart.yaml");
    write_file(
        &outside_chart,
        b"\
title: Outside chart
plot:
  - mark: barY
    data: { from: orders }
    x: region
    y: amount
",
    );

    let src = root.join("work/dashboard_symlink/proto");
    write_file(&src.join("data/orders.csv"), measures_csv());
    write_file(
        &src.join("models/01_orders.sql"),
        b"CREATE OR REPLACE TABLE orders AS SELECT * FROM read_csv('data/orders.csv');\n",
    );
    write_file(
        &src.join(MANIFEST_FILENAME),
        b"name: dashboard_symlink\nengine: duckdb\nsteps:\n  - name: orders\n    sql: models/01_orders.sql\n",
    );
    write_file(
        &src.join("dashboards/overview.yaml"),
        b"\
title: Overview
hconcat:
  - chart: secret_chart
",
    );
    write_file(&src.join("report.md"), b"![](dashboards/overview.yaml)\n");
    // Sentinel `.results/orders.parquet` lets us assert `plan()` does not read `outside_chart`
    // to discover `orders` during `wanted_results_tables`.
    write_file(&src.join(RESULTS_DIR).join("orders.parquet"), b"PAR1");
    std::fs::create_dir_all(src.join("charts")).expect("create charts dir");
    std::os::unix::fs::symlink(&outside_chart, src.join("charts/secret_chart.yaml"))
        .expect("create escaping chart symlink");

    let share_plan = brightfield_shell::share_protocol::plan(&src)
        .expect("plan refuses escaping dashboard chart symlink via blocker");
    let blocker = share_plan
        .blocker()
        .expect("escaping chart symlink referenced by dashboard must block plan");
    assert!(
        blocker.contains("secret_chart.yaml") && blocker.contains("outside"),
        "blocker should name escaping chart symlink: {blocker}"
    );
    assert_eq!(
        share_plan.results_bytes, 0,
        "outside chart symlink must never be read to discover result tables"
    );

    let out = root.join("work/dashboard_symlink/out/dashboard_symlink.zip");
    let err = write_archive(&src, &out)
        .expect_err("write_archive must refuse escaping dashboard chart symlink");
    assert!(
        err.contains("secret_chart.yaml") && err.contains("outside"),
        "write_archive error should name escaping chart symlink: {err}"
    );
    assert!(!out.exists(), "refused archive must write nothing");
}
