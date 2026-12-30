//! Semantic column typing and failed-cast row surfacing on opened CSVs across editions.
//!
//! Built and run in both the full edition (`cargo nextest run -p brightfield-shell --test managed
//! managed_csv_typing::`) and the managed Mac App Store edition (`--features managed-edition`),
//! proving that opening a multi-column CSV with coordinates, country names, and mixed
//! numeric/sentinel values populates semantic column types in the Inspector and surfaces
//! failed-cast rows in `<table>__failed` identically in both editions.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use crate::support::harness::{collect_text, runner};
use brightfield_engine::semantic::{OpenTypeSource, TypeSource, TypeSourceSpec};
use brightfield_engine::{SemanticType, ValueCheck};
use brightfield_shell::data_file::{self, Opened};
use brightfield_shell::design::Mode;
use brightfield_shell::grants;
use brightfield_shell::protocol::SpineRole;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_workbench::arrangement::INSPECTOR_RAIL;
use duckdb::arrow::array::Array;
use duckdb::Connection;

const AIRPORTS_CSV: &str = "\
id,name,city,country,iata,latitude,longitude,utc_offset,opened_date\n\
1,Sydney Kingsford Smith,Sydney,Australia,SYD,-33.9461,151.1772,10,1920-01-09\n\
2,London Heathrow,London,United Kingdom,LHR,51.4700,-0.4543,0,1946-05-31\n\
3,John F Kennedy Intl,New York,United States,JFK,40.6413,-73.7781,-5,1948-07-01\n\
4,Tokyo Haneda,Tokyo,Japan,HND,35.5494,139.7798,9,1931-08-25\n\
5,Paris Charles de Gaulle,Paris,France,CDG,49.0097,2.5479,1,1974-03-08\n\
6,Frankfurt Airport,Frankfurt,Germany,FRA,50.0379,8.5622,1,1936-07-08\n\
7,Toronto Pearson,Toronto,Canada,YYZ,43.6777,-79.6248,-5,1939-08-29\n\
8,Sao Paulo Guarulhos,Sao Paulo,Brazil,GRU,-23.4356,-46.4731,-3,1985-01-20\n\
9,Singapore Changi,Singapore,Singapore,SIN,1.3644,103.9915,8,1981-07-01\n\
10,Auckland Airport,Auckland,New Zealand,AKL,-37.0082,174.7850,12,1966-01-29\n\
11,Amsterdam Schiphol,Amsterdam,Netherlands,AMS,52.3105,4.7683,1,1916-09-16\n\
12,Madrid Barajas,Madrid,Spain,MAD,40.4719,-3.5626,1,1931-04-22\n\
13,Rome Fiumicino,Rome,Italy,FCO,41.8003,12.2389,1,1961-01-15\n\
14,Seoul Incheon,Seoul,South Korea,ICN,37.4602,126.4407,9,2001-03-29\n\
15,Dubai Intl,Dubai,United Arab Emirates,DXB,25.2532,55.3657,4,1960-09-30\n\
16,Zurich Airport,Zurich,Switzerland,ZRH,47.4647,8.5492,1,1948-06-14\n\
17,Dublin Airport,Dublin,Ireland,DUB,53.4213,-6.2701,0,1940-01-19\n\
18,Vienna Intl,Vienna,Austria,VIE,48.1103,16.5697,1,1954-01-01\n\
19,Stockholm Arlanda,Stockholm,Sweden,ARN,59.6519,17.9186,1,1962-04-01\n\
20,Helsinki Vantaa,Helsinki,Finland,HEL,60.3172,24.9633,2,1952-07-10\n\
21,Remote Outpost,Ushuaia,Argentina,USH,-54.8433,-68.2958,\\N,1995-11-27\n\
22,Polar Strip,Longyearbyen,Norway,LYR,78.2461,15.4656,\\N,1975-09-02\n";

/// Deterministic type source emitting the FineType labels for the airports fixture so this suite
/// runs identically in both editions without needing a downloaded model beside the test binary.
struct AirportsTypeSource;

impl TypeSource for AirportsTypeSource {
    fn name(&self) -> &str {
        "test-airports-type-source"
    }

    fn typing_expr(&self, column: &str, _duckdb_type: &str) -> Result<String, String> {
        let label = match column {
            "id" => "representation.identifier.increment",
            "city" => "geography.location.city",
            "country" => "geography.location.country",
            "iata" => "geography.transportation.iata_code",
            "latitude" => "geography.coordinate.latitude",
            "longitude" => "geography.coordinate.longitude",
            "utc_offset" => "representation.numeric.integer_number",
            "opened_date" => "datetime.date.iso",
            _ => return Ok("CAST(NULL AS VARCHAR)".to_string()),
        };
        let escaped = column.replace('"', "\"\"");
        Ok(format!(
            "any_value('{label}') FILTER (WHERE \"{escaped}\" IS NOT NULL)"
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
                check: ValueCheck::Checked {
                    checked: 22,
                    failed: 0,
                },
            },
        }
    }
}

struct OpenAirportsTypeSource;

impl OpenTypeSource for OpenAirportsTypeSource {
    fn open(&self, _conn: &Connection) -> Result<Box<dyn TypeSource>, String> {
        Ok(Box::new(AirportsTypeSource))
    }
}

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root =
            std::env::temp_dir().join(format!("bf-managed-csv-typing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols", "input"] {
            std::fs::create_dir_all(root.join(sub)).expect("scratch folder");
        }
        let root = std::fs::canonicalize(&root).expect("canonical scratch folder");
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
        grants::store()
            .grant(&root.join("protocols"))
            .expect("grant protocols folder");
        grants::store()
            .grant(&root.join("input"))
            .expect("grant input folder");
        root
    })
}

fn write_airports_csv(subdir: &str) -> PathBuf {
    let dir = scratch().join("input").join(subdir);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("fixture dir");
    let csv = dir.join("airports.csv");
    std::fs::write(&csv, AIRPORTS_CSV).expect("write airports.csv");
    csv
}

fn failed_rows(protocol_dir: &Path) -> Vec<(i64, String, String)> {
    let db = arc::spec::protocol_db_path(protocol_dir).expect("protocol db path");
    let conn = Connection::open_with_flags(
        &db,
        duckdb::Config::default()
            .access_mode(duckdb::AccessMode::ReadOnly)
            .expect("read-only config"),
    )
    .expect("open protocol db");
    let mut stmt = conn
        .prepare(
            "SELECT __source_row, \"column\", \"value\" FROM airports__failed ORDER BY __source_row",
        )
        .expect("prepare airports__failed query");
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .expect("query airports__failed")
        .map(|row| row.expect("failed row"))
        .collect()
}

fn draw_frame(
    app: &mut MeridianApp,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
    modifiers: egui::Modifiers,
) -> Vec<String> {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    let raw = egui::RawInput {
        screen_rect: Some(screen),
        events,
        modifiers,
        ..Default::default()
    };
    let out = ctx.run_ui(raw, |ui| {
        app.draw(ui);
    });
    let mut runs = Vec::new();
    for clipped in &out.shapes {
        collect_text(&clipped.shape, &mut runs);
    }
    runs.into_iter().map(|(_, text)| text).collect()
}

/// Opening a multi-column CSV with coordinates, country names, and mixed numeric/sentinel values
/// populates semantic column types in the Inspector (not raw storage types alone) and surfaces
/// both failed-cast sentinel rows in `airports__failed` and on the navigator spine.
#[test]
fn opening_a_csv_populates_semantic_column_types_and_surfaces_failed_cast_rows() {
    let csv = write_airports_csv("typed");
    let type_source = Some(TypeSourceSpec::Other(Arc::new(OpenAirportsTypeSource)));
    let (opened, protocol) =
        match data_file::open_any_with_type_source(&csv, &runner(), type_source)
            .expect("open_any_with_type_source succeeds")
        {
            Opened::OneTable(opened, protocol) => (opened, protocol),
            Opened::Model(_) => panic!("single CSV must open as OneTable"),
        };

    let expected_types = [
        ("city", "geography.location.city", "VARCHAR"),
        ("country", "geography.location.country", "VARCHAR"),
        ("iata", "geography.transportation.iata_code", "VARCHAR"),
        ("latitude", "geography.coordinate.latitude", "DOUBLE"),
        ("longitude", "geography.coordinate.longitude", "DOUBLE"),
        (
            "utc_offset",
            "representation.numeric.integer_number",
            "BIGINT",
        ),
        ("opened_date", "datetime.date.iso", "DATE"),
    ];
    for (column, label, storage) in expected_types {
        let facts = opened
            .protocol
            .columns
            .iter()
            .find(|c| c.column == column)
            .unwrap_or_else(|| panic!("missing column {column}"));
        assert_eq!(
            facts.label.as_deref(),
            Some(label),
            "column {column} lost its semantic label"
        );
        assert_eq!(facts.full_type(), label);
        assert_ne!(
            facts.leaf, facts.storage,
            "column {column} fell back to raw storage type {}",
            facts.storage
        );
        assert_eq!(
            facts.storage, storage,
            "column {column} has unexpected storage type after silver cast"
        );
    }

    let pkg_text = std::fs::read_to_string(protocol.dir.join("packages/airports/datapackage.json"))
        .expect("read datapackage.json");
    for (_, label, _) in expected_types {
        assert!(
            pkg_text.contains(&format!("\"x-finetype-label\": \"{label}\"")),
            "datapackage.json omitted {label}"
        );
    }

    assert_eq!(
        failed_rows(&protocol.dir),
        vec![
            (21, "utc_offset".to_string(), "\\N".to_string()),
            (22, "utc_offset".to_string(), "\\N".to_string()),
        ],
        "sentinel rows in utc_offset must surface in airports__failed"
    );

    // Adopt into the headless window and verify both the navigator spine and the Inspector.
    let mut app = MeridianApp::headless(Boot::empty(), Mode::Light);
    let ctx = egui::Context::default();
    app.adopt_own_protocol(&ctx, protocol)
        .expect("adopt_own_protocol succeeds");
    let _ = draw_frame(&mut app, &ctx, Vec::new(), egui::Modifiers::default());
    if app.rail_is_collapsed(INSPECTOR_RAIL) {
        let toggle_mods = egui::Modifiers {
            alt: true,
            command: true,
            mac_cmd: cfg!(target_os = "macos"),
            ctrl: !cfg!(target_os = "macos"),
            ..Default::default()
        };
        let _ = draw_frame(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::B,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: toggle_mods,
            }],
            toggle_mods,
        );
    }
    assert!(
        !app.rail_is_collapsed(INSPECTOR_RAIL),
        "inspector rail must open"
    );

    if app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
        app.open_queue().ask_verb("cycle-spine-width");
        let _ = draw_frame(&mut app, &ctx, Vec::new(), egui::Modifiers::default());
        let _ = draw_frame(&mut app, &ctx, Vec::new(), egui::Modifiers::default());
    }

    // The step that keeps failed values sits in its table's drawer: closed, the drawer counts
    // them, and opened, it lists the step.
    let drawer = app
        .protocol_model()
        .spine()
        .into_iter()
        .find(|row| row.role == SpineRole::PlumbingDrawer)
        .expect("the airports table has a drawer of ingest steps");
    assert_eq!(
        drawer.badge_text.as_deref(),
        Some("2 values not converted"),
        "the closed drawer counts the rows that failed to cast"
    );
    app.protocol_model_mut().expand_all_folds();
    let rows = app.protocol_model().spine();
    let quarantined = rows
        .iter()
        .filter(|row| row.role == SpineRole::DrawerStep)
        .filter_map(|row| row.quarantine_step.as_ref())
        .map(|(_, _, table, rows, _)| (table.as_str(), *rows))
        .collect::<Vec<_>>();
    assert_eq!(
        quarantined,
        vec![("airports__failed", 2)],
        "the opened drawer lists the step that keeps failed values"
    );

    app.chart_doc_mut().select_column("country");
    let _ = draw_frame(&mut app, &ctx, Vec::new(), egui::Modifiers::default());
    // The right rail opens on the Columns tab by default; switch to Inspector
    // before asserting the per-column Inspector fields (`FINETYPE`, semantic label).
    let inspector_tab = app
        .named_controls()
        .iter()
        .find(|c| c.name == "Details")
        .map(|c| c.rect.center())
        .expect("right rail exposes the Inspector tab");
    let click = |pressed| egui::Event::PointerButton {
        pos: inspector_tab,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    let _ = draw_frame(
        &mut app,
        &ctx,
        vec![
            egui::Event::PointerMoved(inspector_tab),
            click(true),
            click(false),
        ],
        egui::Modifiers::default(),
    );
    let _ = draw_frame(&mut app, &ctx, Vec::new(), egui::Modifiers::default());
    let texts = draw_frame(&mut app, &ctx, Vec::new(), egui::Modifiers::default());
    assert!(
        texts.iter().any(|t| t == "geography.location.country"),
        "Inspector did not render semantic type for country: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == "FINETYPE"),
        "Inspector did not render FINETYPE field: {texts:?}"
    );
}

/// Without a type source, the same CSV stays at raw storage types and produces zero failed-cast
/// rows, proving the test above fails on the regression where semantic typing does not run.
#[test]
fn without_a_type_source_the_same_csv_stays_at_raw_storage_types_with_no_failed_rows() {
    let csv = write_airports_csv("untyped");
    let (opened, protocol) = match data_file::open_any_with_type_source(&csv, &runner(), None)
        .expect("open_any_with_type_source without type source succeeds")
    {
        Opened::OneTable(opened, protocol) => (opened, protocol),
        Opened::Model(_) => panic!("single CSV must open as OneTable"),
    };

    for column in [
        "city",
        "country",
        "iata",
        "latitude",
        "longitude",
        "utc_offset",
    ] {
        let facts = opened
            .protocol
            .columns
            .iter()
            .find(|c| c.column == column)
            .unwrap_or_else(|| panic!("missing column {column}"));
        assert_eq!(facts.label, None, "{column} should have no semantic label");
        assert_eq!(facts.leaf, facts.storage);
    }
    assert!(
        failed_rows(&protocol.dir).is_empty(),
        "without semantic typing, utc_offset is not cast and airports__failed is empty"
    );
}
