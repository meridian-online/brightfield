//! The semantic type source, exercised against a real FineType bundle.
//!
//! Every test here needs an artefact this repository does not vendor: an
//! extension binary, a ~17 MB model and a schema catalogue. They are therefore
//! `#[ignore]`d and read the bundle's location from
//! `BRIGHTFIELD_FINETYPE_BUNDLE` — so a plain `cargo test` reports them as
//! ignored (visible in the count) rather than silently passing on nothing.
//!
//! ```text
//! BRIGHTFIELD_FINETYPE_BUNDLE=/path/to/bundle \
//!   cargo test -p brightfield-engine --test finetype_bundle -- --ignored
//! ```
//!
//! The bundle's shape is fixed by `brightfield_engine::semantic`:
//! `finetype.duckdb_extension`, `model/`, `taxonomy-schemas.json`. It is
//! assembled by `scripts/package.sh` for a release; for a local run, build the
//! extension in a FineType checkout and copy the model beside it.
//!
//! What these DO cover: that the extension loads into the DuckDB this
//! workspace bundles, that it produces a label no DuckDB type carries, that a
//! column whose values contradict its label is reported unusable, and that
//! unusable is distinguishable from unlabelled. What they do NOT cover: the
//! packaged artefact (`scripts/verify-airgapped.sh` is that), or any label
//! beyond the two the fixtures pin.

use std::path::PathBuf;

use brightfield_engine::semantic::{self, ExtensionStamp, TypeSourceSpec};
use brightfield_engine::{
    Engine, LoadOptions, NetworkPolicy, ProfileOutcome, SemanticType, Session, ValueCheck,
};
use brightfield_spec::analysis::analyse_spec;
use brightfield_spec::{parse_spec, Format};

/// The bundle under test, or `None` when the environment does not name one.
fn bundle() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("BRIGHTFIELD_FINETYPE_BUNDLE")?);
    assert!(
        dir.join(semantic::EXTENSION_FILE).is_file(),
        "BRIGHTFIELD_FINETYPE_BUNDLE={} carries no {}",
        dir.display(),
        semantic::EXTENSION_FILE
    );
    Some(dir)
}

/// A spec holding two inline columns, both VARCHAR as far as DuckDB is
/// concerned:
///
/// - `email` — genuine addresses.
/// - `claims_email` — eight strings of which exactly one is an address. The
///   classifier labels it `identity.person.email` anyway; the label's own
///   pattern does not.
const FIXTURE: &str = r#"
data:
  people:
    - { email: "alice@example.com", claims_email: "alice@example.com" }
    - { email: "bob@example.org",   claims_email: "not-an-email" }
    - { email: "carol@example.net", claims_email: "also not one" }
    - { email: "dan@corp.co.uk",    claims_email: "@@@" }
    - { email: "erin@example.com",  claims_email: "nope" }
    - { email: "frank@example.org", claims_email: "x" }
    - { email: "grace@example.net", claims_email: "y z" }
    - { email: "heidi@corp.co.uk",  claims_email: "!!!" }
plot:
  - mark: dot
    data: { from: people }
"#;

/// Load `FIXTURE` with the network denied and the bundle as the type source.
fn session_with(bundle: &std::path::Path) -> Session {
    let parsed = parse_spec(FIXTURE, Format::Yaml).expect("the fixture parses");
    let analysis = analyse_spec(&parsed.spec).expect("the fixture analyses");
    let options = LoadOptions {
        network: NetworkPolicy::Disabled,
        extension_directory: None,
        type_source: Some(TypeSourceSpec::Bundle(bundle.to_path_buf())),
        ..LoadOptions::default()
    };
    let load = Engine::new()
        .load_spec_with(parsed.spec, analysis, None, &options)
        .expect("the fixture loads");
    assert_eq!(
        load.session.type_source_error(),
        None,
        "the bundle failed to come up"
    );
    assert!(
        load.session.type_source_name().is_some(),
        "no type source after a clean open"
    );
    load.session
}

fn columns(session: &Session) -> Vec<brightfield_engine::ColumnProfile> {
    let profile = session
        .profile_sources()
        .into_iter()
        .find(|p| p.name == "people")
        .expect("the fixture declares one source");
    match profile.outcome {
        ProfileOutcome::Profiled { columns, .. } => columns,
        other => panic!("expected a profiled source, got {other:?}"),
    }
}

fn column<'a>(
    cols: &'a [brightfield_engine::ColumnProfile],
    name: &str,
) -> &'a brightfield_engine::ColumnProfile {
    cols.iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("no column {name}"))
}

/// AC1. The engine loads the extension out of a bundle directory with the
/// network denied, and gets back a label DuckDB's own type system has no way
/// to express.
///
/// The `assert_ne` on `type_name` is the load-bearing half: `VARCHAR` is what
/// DESCRIBE says about this column, and `identity.person.email` is not a
/// DuckDB type, an alias for one, or derivable from one.
#[test]
#[ignore = "needs a FineType bundle: set BRIGHTFIELD_FINETYPE_BUNDLE"]
fn a_label_arrives_that_a_database_type_could_not_have_produced() {
    let Some(dir) = bundle() else {
        panic!("BRIGHTFIELD_FINETYPE_BUNDLE is not set");
    };
    let session = session_with(&dir);
    let cols = columns(&session);
    let email = column(&cols, "email");

    assert_eq!(email.type_name, "VARCHAR", "DuckDB's whole answer");
    match &email.semantic {
        SemanticType::Labelled {
            label,
            confidence,
            check,
        } => {
            assert_eq!(label, "identity.person.email");
            assert_ne!(
                label, &email.type_name,
                "the semantic label restates the database type"
            );
            assert!(
                *confidence > 0.0,
                "confidence {confidence} is not a number \
                the classifier produced — a model that failed to load returns 0.0"
            );
            assert_eq!(
                check,
                &ValueCheck::Checked {
                    checked: 8,
                    failed: 0
                },
                "all eight addresses satisfy the email pattern"
            );
        }
        other => panic!("expected a checked email label, got {other:?}"),
    }
}

/// AC3. A column the classifier labels and the values contradict is
/// `Unusable`, and `Unusable` is not `Unlabelled`.
///
/// Both facts are asserted here rather than in two tests because the point is
/// the DIFFERENCE: a caller has to be able to act on "the values disagree"
/// without acting the same way on "there is nothing to say".
#[test]
#[ignore = "needs a FineType bundle: set BRIGHTFIELD_FINETYPE_BUNDLE"]
fn a_column_whose_values_contradict_its_label_is_unusable_and_not_merely_unlabelled() {
    let Some(dir) = bundle() else {
        panic!("BRIGHTFIELD_FINETYPE_BUNDLE is not set");
    };
    let session = session_with(&dir);
    let cols = columns(&session);
    let claims = column(&cols, "claims_email");

    match &claims.semantic {
        SemanticType::Unusable {
            label,
            checked,
            failed,
            first_failure,
            ..
        } => {
            assert_eq!(label, "identity.person.email");
            assert_eq!(*checked, 8);
            assert_eq!(
                *failed, 7,
                "one of the eight is a real address; the rest are not"
            );
            assert!(
                first_failure.is_some(),
                "an unusable column has to say what failed"
            );
        }
        other => panic!("expected an unusable column, got {other:?}"),
    }

    assert_ne!(
        claims.semantic,
        SemanticType::Unlabelled,
        "a contradicted label must not read as no label"
    );
    assert!(
        !claims.semantic.is_usable(),
        "nothing may draw from a contradicted column"
    );
    assert!(
        column(&cols, "email").semantic.is_usable(),
        "the sound column in the same pass is unaffected"
    );
    // Both carry the SAME label. The label alone cannot tell them apart —
    // which is exactly why the check exists.
    assert_eq!(
        claims.semantic.label(),
        column(&cols, "email").semantic.label()
    );
}

/// AC5, live. The bundled extension's own metadata trailer is compared against
/// the DuckDB this workspace links, through the same function the bundle
/// loader uses — and then the extension is actually loaded and made to answer,
/// because a stamp comparison cannot see a runtime break.
#[test]
#[ignore = "needs a FineType bundle: set BRIGHTFIELD_FINETYPE_BUNDLE"]
fn the_bundled_extension_and_the_bundled_duckdb_agree() {
    let Some(dir) = bundle() else {
        panic!("BRIGHTFIELD_FINETYPE_BUNDLE is not set");
    };
    let bytes = std::fs::read(dir.join(semantic::EXTENSION_FILE)).expect("read the extension");
    let stamp: ExtensionStamp = semantic::read_stamp(&bytes).expect("a stamped extension");
    assert!(
        matches!(stamp.abi_type.as_str(), "C_STRUCT" | "C_STRUCT_UNSTABLE"),
        "expected C_STRUCT or C_STRUCT_UNSTABLE, got {:?}",
        stamp.abi_type
    );

    let session = session_with(&dir);
    let (platform, version) = session
        .duckdb_platform_and_version()
        .expect("the session's DuckDB names itself");
    semantic::check_abi(&stamp, &platform, &version)
        .expect("the bundled extension is loadable by the bundled DuckDB");

    // And it did not merely load — it answered, naming the bundle's own model
    // as the one it has loaded, not one from the user's HuggingFace cache.
    let name = session.type_source_name().expect("the bundle answered");
    assert!(
        name.starts_with("finetype ") && name.contains("sha256:") && name.ends_with(", local)"),
        "{name}"
    );
}

/// A session given no bundle claims nothing about any column's meaning.
///
/// This one is NOT ignored: it is the guard that keeps the default path honest
/// when the bundle is absent, which is every CI run.
#[test]
fn without_a_bundle_no_column_carries_a_claim() {
    let parsed = parse_spec(FIXTURE, Format::Yaml).expect("the fixture parses");
    let analysis = analyse_spec(&parsed.spec).expect("the fixture analyses");
    let session = Engine::new()
        .load_spec(parsed.spec, analysis, None)
        .expect("the fixture loads")
        .session;
    assert_eq!(session.type_source_name(), None);
    assert_eq!(session.type_source_error(), None);
    let cols = columns(&session);
    assert_eq!(cols.len(), 2);
    for c in &cols {
        assert_eq!(
            c.semantic,
            SemanticType::NotAsked,
            "{} claims a meaning nobody asked for",
            c.name
        );
        assert!(!c.semantic.is_usable());
    }
    // The type name still arrives — the semantic pass is additive.
    assert_eq!(column(&cols, "email").type_name, "VARCHAR");
}

/// Repeated cold opens of the same multi-vector airports CSV produce identical
/// semantic labels per column (both materialised and view-backed), stay within
/// `SCANS_PER_SOURCE`, and do not misclassify airport or facility names as
/// street addresses.
#[test]
#[ignore = "needs a FineType bundle: set BRIGHTFIELD_FINETYPE_BUNDLE"]
fn repeated_cold_opens_of_an_airports_csv_produce_identical_semantic_labels() {
    let Some(dir) = bundle() else {
        panic!("BRIGHTFIELD_FINETYPE_BUNDLE is not set");
    };

    struct AirportSeed {
        name: &'static str,
        city: &'static str,
        country: &'static str,
        iata: &'static str,
        icao: &'static str,
        lat: f64,
        lon: f64,
        alt: i32,
        utc: &'static str,
        dst: &'static str,
        tz: &'static str,
    }

    // 8,000 rows spans multiple DuckDB vectors (2,048 rows/vector) so a
    // parallel scan exercises multi-threaded partitioning and state combines.
    const BASES: &[AirportSeed] = &[
        AirportSeed {
            name: "Goroka Airport",
            city: "Goroka",
            country: "Papua New Guinea",
            iata: "GKA",
            icao: "AYGA",
            lat: -6.0817,
            lon: 145.3920,
            alt: 5282,
            utc: "10",
            dst: "U",
            tz: "Pacific/Port_Moresby",
        },
        AirportSeed {
            name: "Madang Airport",
            city: "Madang",
            country: "Papua New Guinea",
            iata: "MAG",
            icao: "AYMD",
            lat: -5.2071,
            lon: 145.7890,
            alt: 20,
            utc: "10",
            dst: "U",
            tz: "Pacific/Port_Moresby",
        },
        AirportSeed {
            name: "Mount Hagen Kagamuga Airport",
            city: "Mount Hagen",
            country: "Papua New Guinea",
            iata: "HGU",
            icao: "AYMH",
            lat: -5.8268,
            lon: 144.2960,
            alt: 5388,
            utc: "10",
            dst: "U",
            tz: "Pacific/Port_Moresby",
        },
        AirportSeed {
            name: "Port Moresby Jacksons International Airport",
            city: "Port Moresby",
            country: "Papua New Guinea",
            iata: "POM",
            icao: "AYPY",
            lat: -9.4434,
            lon: 147.2200,
            alt: 146,
            utc: "10",
            dst: "U",
            tz: "Pacific/Port_Moresby",
        },
        AirportSeed {
            name: "Keflavik International Airport",
            city: "Keflavik",
            country: "Iceland",
            iata: "KEF",
            icao: "BIKF",
            lat: 63.9850,
            lon: -22.6056,
            alt: 171,
            utc: "0",
            dst: "N",
            tz: "Atlantic/Reykjavik",
        },
        AirportSeed {
            name: "Akureyri Airport",
            city: "Akureyri",
            country: "Iceland",
            iata: "AEY",
            icao: "BIAR",
            lat: 65.6600,
            lon: -18.0727,
            alt: 6,
            utc: "0",
            dst: "N",
            tz: "Atlantic/Reykjavik",
        },
        AirportSeed {
            name: "Reykjavik Airport",
            city: "Reykjavik",
            country: "Iceland",
            iata: "RKV",
            icao: "BIRK",
            lat: 64.1300,
            lon: -21.9406,
            alt: 48,
            utc: "0",
            dst: "N",
            tz: "Atlantic/Reykjavik",
        },
        AirportSeed {
            name: "Sydney Kingsford Smith International Airport",
            city: "Sydney",
            country: "Australia",
            iata: "SYD",
            icao: "YSSY",
            lat: -33.9461,
            lon: 151.1772,
            alt: 21,
            utc: "10",
            dst: "O",
            tz: "Australia/Sydney",
        },
        AirportSeed {
            name: "Melbourne Tullamarine Airport",
            city: "Melbourne",
            country: "Australia",
            iata: "MEL",
            icao: "YMML",
            lat: -37.6733,
            lon: 144.8433,
            alt: 434,
            utc: "10",
            dst: "O",
            tz: "Australia/Melbourne",
        },
        AirportSeed {
            name: "Brisbane International Airport",
            city: "Brisbane",
            country: "Australia",
            iata: "BNE",
            icao: "YBBN",
            lat: -27.3842,
            lon: 153.1175,
            alt: 13,
            utc: "10",
            dst: "N",
            tz: "Australia/Brisbane",
        },
        AirportSeed {
            name: "London Heathrow Airport",
            city: "London",
            country: "United Kingdom",
            iata: "LHR",
            icao: "EGLL",
            lat: 51.4706,
            lon: -0.4619,
            alt: 83,
            utc: "0",
            dst: "E",
            tz: "Europe/London",
        },
        AirportSeed {
            name: "Edinburgh Airport",
            city: "Edinburgh",
            country: "United Kingdom",
            iata: "EDI",
            icao: "EGPH",
            lat: 55.9500,
            lon: -3.3725,
            alt: 135,
            utc: "0",
            dst: "E",
            tz: "Europe/London",
        },
        AirportSeed {
            name: "Ottawa Macdonald-Cartier International Airport",
            city: "Ottawa",
            country: "Canada",
            iata: "YOW",
            icao: "CYOW",
            lat: 45.3225,
            lon: -75.6692,
            alt: 374,
            utc: "-5",
            dst: "A",
            tz: "America/Toronto",
        },
        AirportSeed {
            name: "Toronto Pearson International Airport",
            city: "Toronto",
            country: "Canada",
            iata: "YYZ",
            icao: "CYYZ",
            lat: 43.6772,
            lon: -79.6306,
            alt: 569,
            utc: "-5",
            dst: "A",
            tz: "America/Toronto",
        },
        AirportSeed {
            name: "Vancouver International Airport",
            city: "Vancouver",
            country: "Canada",
            iata: "YVR",
            icao: "CYVR",
            lat: 49.1939,
            lon: -123.1844,
            alt: 14,
            utc: "-8",
            dst: "A",
            tz: "America/Vancouver",
        },
        AirportSeed {
            name: "Halifax Stanfield International Airport",
            city: "Halifax",
            country: "Canada",
            iata: "YHZ",
            icao: "CYHZ",
            lat: 44.8808,
            lon: -63.5086,
            alt: 477,
            utc: "-4",
            dst: "A",
            tz: "America/Halifax",
        },
        AirportSeed {
            name: "Tokyo Haneda International Airport",
            city: "Tokyo",
            country: "Japan",
            iata: "HND",
            icao: "RJTT",
            lat: 35.5523,
            lon: 139.7797,
            alt: 35,
            utc: "9",
            dst: "U",
            tz: "Asia/Tokyo",
        },
        AirportSeed {
            name: "Singapore Changi International Airport",
            city: "Singapore",
            country: "Singapore",
            iata: "SIN",
            icao: "WSSS",
            lat: 1.3502,
            lon: 103.9944,
            alt: 22,
            utc: "8",
            dst: "N",
            tz: "Asia/Singapore",
        },
        AirportSeed {
            name: "Frankfurt am Main Airport",
            city: "Frankfurt",
            country: "Germany",
            iata: "FRA",
            icao: "EDDF",
            lat: 50.0333,
            lon: 8.5706,
            alt: 364,
            utc: "1",
            dst: "E",
            tz: "Europe/Berlin",
        },
        AirportSeed {
            name: "Zurich Kloten Airport",
            city: "Zurich",
            country: "Switzerland",
            iata: "ZRH",
            icao: "LSZH",
            lat: 47.4647,
            lon: 8.5492,
            alt: 1416,
            utc: "1",
            dst: "E",
            tz: "Europe/Zurich",
        },
    ];
    const QUALIFIERS: &[&str] = &[
        "North", "South", "East", "West", "Central", "Greater", "Upper", "Lower", "New", "Old",
        "Harbour", "Valley", "Bay", "Highland", "Coastal", "Metro", "Lake", "River", "Mountain",
        "Port",
    ];
    const SUFFIXES: &[&str] = &[
        "International Airport",
        "Regional Airport",
        "Municipal Airport",
        "County Airport",
        "Airfield",
        "Aerodrome",
        "Air Base",
        "Heliport",
        "Seaplane Base",
        "Field",
    ];

    let tmp = tempfile::tempdir().expect("tempdir");
    let csv_path = tmp.path().join("airports.csv");
    let mut csv = String::from(
        "id,name,city,country,iata,icao,latitude,longitude,altitude,utc_offset,dst,timezone,type,source\n",
    );
    for i in 0..8_000usize {
        let base = &BASES[i % BASES.len()];
        let name = if i < BASES.len() {
            base.name.to_string()
        } else {
            let q = QUALIFIERS[(i / BASES.len()) % QUALIFIERS.len()];
            let suffix = SUFFIXES[(i / (BASES.len() * QUALIFIERS.len())) % SUFFIXES.len()];
            format!("{q} {} {suffix}", base.city)
        };
        let lat_v = base.lat + ((i % 17) as f64 - 8.0) * 0.001;
        let lon_v = base.lon + ((i % 19) as f64 - 9.0) * 0.001;
        let alt_v = base.alt + (i % 50) as i32;
        csv.push_str(&format!(
            "{},\"{name}\",\"{}\",\"{}\",\"{}\",\"{}\",{lat_v:.6},{lon_v:.6},{alt_v},{},\"{}\",\"{}\",\"airport\",\"OurAirports\"\n",
            i + 1,
            base.city,
            base.country,
            base.iata,
            base.icao,
            base.utc,
            base.dst,
            base.tz
        ));
    }
    std::fs::write(&csv_path, csv).expect("write airports.csv");

    let yaml = format!(
        "data:\n  airports:\n    file: '{}'\n",
        csv_path.to_string_lossy().replace('\'', "''")
    );

    let open_and_profile = |materialise: bool| -> Vec<(String, SemanticType)> {
        let parsed = parse_spec(&yaml, Format::Yaml).expect("parse");
        let analysis = analyse_spec(&parsed.spec).expect("analyse");
        let options = LoadOptions {
            network: NetworkPolicy::Disabled,
            type_source: Some(TypeSourceSpec::Bundle(dir.clone())),
            ..LoadOptions::default()
        };
        let mut load = Engine::new()
            .load_spec_with(parsed.spec, analysis, None, &options)
            .expect("load");
        assert_eq!(load.session.type_source_error(), None);
        if materialise {
            load.session
                .materialise_source("airports", 256 * 1024 * 1024)
                .expect("materialise");
        }
        let (profiles, tally) = load.session.profile_sources_counting_scans();
        assert!(
            tally
                .scans()
                .is_some_and(|n| n <= brightfield_engine::profile::SCANS_PER_SOURCE),
            "profiling with FineType exceeded SCANS_PER_SOURCE: {:#?}",
            tally.statements
        );
        let ProfileOutcome::Profiled { columns, .. } = profiles
            .into_iter()
            .find(|p| p.name == "airports")
            .expect("airports source")
            .outcome
        else {
            panic!("expected profiled airports source");
        };
        columns.into_iter().map(|c| (c.name, c.semantic)).collect()
    };

    let first = open_and_profile(true);
    let second = open_and_profile(true);
    let third = open_and_profile(false);
    let fourth = open_and_profile(false);

    assert_eq!(
        second, first,
        "repeated materialised cold opens produced different semantic classifications"
    );
    assert_eq!(
        fourth, third,
        "repeated view-backed cold opens produced different semantic classifications"
    );

    for (mode, cols) in [("materialised", &first), ("view-backed", &third)] {
        for (col, sem) in cols {
            assert!(
                !matches!(
                    sem,
                    SemanticType::NotAsked | SemanticType::Unanswered { .. }
                ),
                "{mode}: column {col} failed to classify: {sem:?}"
            );
        }

        let label_of = |name: &str| {
            cols.iter()
                .find(|(col, _)| col == name)
                .unwrap_or_else(|| panic!("{mode}: missing column {name}"))
                .1
                .label()
        };
        assert_eq!(label_of("icao"), Some("geography.transportation.icao_code"));
        assert_eq!(label_of("latitude"), Some("geography.coordinate.latitude"));
        assert_eq!(
            label_of("longitude"),
            Some("geography.coordinate.longitude")
        );
        assert_eq!(label_of("country"), Some("geography.location.country"));
        if let Some(label) = label_of("name") {
            assert!(
                !label.starts_with("geography.address."),
                "{mode}: airport/facility name column must not be misclassified as an address, got {label}"
            );
        }
    }
}
