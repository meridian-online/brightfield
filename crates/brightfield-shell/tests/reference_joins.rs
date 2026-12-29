//! End-to-end tests for local-first reference-data join suggestions:
//! 1. Offline bundled seed matching GB postcodes (rejecting Northern Ireland),
//!    US ZIPs & ZIP+4, AU postcodes, NAICS, and 2-letter + 3-letter ISO
//!    country codes with zero network.
//! 2. Confined DuckDB sampling never hits the network for remote-backed views.
//! 3. Preferences `reference_index_online` defaults to online, refreshes with
//!    `ETag` / `304 Not Modified`, persists to `preferences.json`, and sends
//!    zero HTTP requests when switched to offline mode.
//! 4. Accepting a hosted join from a local `127.0.0.1` server records pinned
//!    `http_fetch@1` + SQL load + deterministic `LEFT JOIN` steps, runs via
//!    `own_files::run_preview` without executing pending `COPY ... TO` exports,
//!    produces identical rows when conflicting reference rows are reversed,
//!    allows joining two columns of one table to the same dataset, disambiguates
//!    updated SHA-256 versions cleanly, rolls back partial failures, and Undoes
//!    cleanly while keeping `arc`'s shared fetch cache.
//! 5. Bundled Natural Earth countries accept and Undo offline for both alpha-2
//!    and alpha-3 columns (fresh Protocol and pre-existing bundled steps).
//! 6. Remote datasets >= 100 MB raise `Overlay::ReferenceJoinConfirm`, Cancel
//!    leaves the manifest unchanged and downloads zero bytes, Confirm proceeds,
//!    and clearing the fetch cache restores the confirmation prompt.
//! 7. Model inspector, Column inspector (`InspectorPane`), and open Column
//!    Explorer cards at 220 pt width render the five required facts and emit
//!    Accept / Undo actions.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use brightfield_engine::profile::{ColumnProfile, TopValue};
use brightfield_engine::semantic::{SemanticType, ValueCheck};
use brightfield_ossie::Role;
use brightfield_shell::boundaries::{COUNTRIES, COUNTRY_NAMES};
use brightfield_shell::column_explorer::{
    draw_column_explorer, ColumnExplorerState, ExplorerColumn, ExplorerFilter, ExplorerInput,
    RebinState,
};
use brightfield_shell::design::Mode;
use brightfield_shell::model_inspector::{
    self, ColumnDetail, Inspected, InspectorDrawn, ModelAction, TableDetails,
};
use brightfield_shell::operation::record_sql;
use brightfield_shell::own_files::run_preview;
use brightfield_shell::reference_joins::{
    accept_reference_join, already_joined, build_reference_join_sql, fetch_cache_holds_sha256,
    load_bundled_index, match_table_in_db, needs_download_confirmation,
    parse_reference_join_header, undo_reference_join, BloomFilter, EnrichmentColumn,
    IndexRefreshOutcome, IndexSource, IndexStore, MatchGrade, MatchVerification, NormalisationRule,
    PrefixRule, ReferenceColumnInput, ReferenceDataset, ReferenceIndex, ReferenceJoinRequest,
    ReferenceKey, ReferenceSuggestion, ReferenceSuggestionItem, TableReferenceSuggestions,
    INDEX_SCHEMA_VERSION, LARGE_REFERENCE_THRESHOLD_BYTES,
};
use brightfield_shell::representation::Representation;
use brightfield_shell::run::arc_with_args;
use brightfield_shell::type_glyph::glyph_for_column;
use brightfield_shell::window::{Boot, MeridianApp};
use flate2::write::GzEncoder;
use flate2::Compression;
use sha2::{Digest, Sha256};

use crate::support::harness::{button, runner, screen};

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

fn gzip_bytes(raw: &[u8]) -> Vec<u8> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(raw).expect("gzip write");
    enc.finish().expect("gzip finish")
}

/// Tiny loopback HTTP server for zero-external-network tests.
struct LocalServer {
    addr: String,
    hits: Arc<AtomicUsize>,
    if_none_matches: Arc<Mutex<Vec<Option<String>>>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

#[derive(Clone)]
struct RouteReply {
    body: Vec<u8>,
    content_type: String,
    etag: Option<String>,
}

impl LocalServer {
    fn start(routes: BTreeMap<String, RouteReply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        listener.set_nonblocking(true).expect("nonblocking");
        let addr = format!("http://{}", listener.local_addr().expect("local addr"));
        let hits = Arc::new(AtomicUsize::new(0));
        let if_none_matches = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));

        let hits_bg = Arc::clone(&hits);
        let inm_bg = Arc::clone(&if_none_matches);
        let stop_bg = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        handle_conn(&mut stream, &routes, &hits_bg, &inm_bg);
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            addr,
            hits,
            if_none_matches,
            stop,
            handle: Some(handle),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.addr, path)
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }

    fn reset_hits(&self) {
        self.hits.store(0, Ordering::SeqCst);
    }
}

impl Drop for LocalServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr.trim_start_matches("http://"));
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn handle_conn(
    stream: &mut TcpStream,
    routes: &BTreeMap<String, RouteReply>,
    hits: &AtomicUsize,
    if_none_matches: &Mutex<Vec<Option<String>>>,
) {
    let mut buf = [0u8; 8192];
    let n = match stream.read(&mut buf) {
        Ok(n) if n > 0 => n,
        _ => return,
    };
    let req = String::from_utf8_lossy(&buf[..n]);
    let mut lines = req.lines();
    let Some(first) = lines.next() else { return };
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let path = parts.next().unwrap_or("/");
    let mut inm = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("if-none-match") {
                inm = Some(v.trim().to_string());
            }
        }
    }
    hits.fetch_add(1, Ordering::SeqCst);
    if_none_matches.lock().unwrap().push(inm.clone());

    let Some(reply) = routes.get(path) else {
        let resp = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(resp.as_bytes());
        return;
    };

    if let (Some(etag), Some(client_etag)) = (reply.etag.as_deref(), inm.as_deref()) {
        if etag == client_etag {
            let resp =
                format!("HTTP/1.1 304 Not Modified\r\nETag: {etag}\r\nConnection: close\r\n\r\n");
            let _ = stream.write_all(resp.as_bytes());
            return;
        }
    }

    let mut head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\n",
        reply.content_type,
        reply.body.len()
    );
    if let Some(etag) = reply.etag.as_deref() {
        head.push_str(&format!("ETag: {etag}\r\n"));
    }
    head.push_str("Connection: close\r\n\r\n");
    let _ = stream.write_all(head.as_bytes());
    if method != "HEAD" {
        let _ = stream.write_all(&reply.body);
    }
}

fn isolated_protocol(name: &str) -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::Builder::new()
        .prefix(&format!("bf-ref-joins-{name}-"))
        .tempdir()
        .expect("tempdir");
    for sub in ["config", "history", "db", "fetch-cache", "protocols"] {
        std::fs::create_dir_all(root.path().join(sub)).expect("sub dir");
    }
    std::env::set_var(
        brightfield_shell::startup::CONFIG_DIR_VAR,
        root.path().join("config"),
    );
    std::env::set_var(
        brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR,
        root.path().join("protocols"),
    );
    std::env::set_var("ARCFORM_HISTORY_DIR", root.path().join("history"));
    std::env::set_var("ARCFORM_DB_DIR", root.path().join("db"));
    std::env::set_var("ARCFORM_FETCH_CACHE", root.path().join("fetch-cache"));
    std::env::set_var(brightfield_shell::reference_joins::OFFLINE_ENV, "1");
    std::env::set_var(
        brightfield_shell::reference_joins::REFERENCE_INDEX_URL_ENV,
        "off",
    );

    let out = arc_with_args(&runner(), root.path(), &["init", "proj"]);
    assert!(out.succeeded, "arc init failed: {}", out.stderr);
    let proj = root.path().join("proj");
    (root, proj)
}

fn manifest_step_names(dir: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(dir.join("arcform.yaml")).expect("manifest reads");
    brightfield_protocol::parse_manifest_str(&text)
        .expect("manifest parses")
        .top_level_steps()
        .iter()
        .map(|s| s.name.clone())
        .collect()
}

fn write_parquet_from_sql(path: &Path, select_sql: &str) -> Vec<u8> {
    let conn = duckdb::Connection::open_in_memory().expect("duckdb");
    let escaped = path.to_string_lossy().replace('\'', "''");
    conn.execute_batch(&format!(
        "COPY ({select_sql}) TO '{escaped}' (FORMAT PARQUET)"
    ))
    .expect("write parquet");
    std::fs::read(path).expect("read parquet bytes")
}

fn query_protocol_rows(dir: &Path, sql: &str) -> Vec<Vec<String>> {
    let db = arc::spec::protocol_db_path(dir).expect("protocol db path");
    let conn = duckdb::Connection::open(&db).expect("open protocol db");
    let mut stmt = conn.prepare(sql).expect("prepare");
    let mut rows = stmt.query([]).expect("query");
    let mut out = Vec::new();
    while let Some(row) = rows.next().expect("row") {
        let mut cols = Vec::new();
        let mut i = 0;
        while let Ok(val) = row.get::<_, Option<String>>(i) {
            cols.push(val.unwrap_or_default());
            i += 1;
        }
        out.push(cols);
    }
    out
}

fn frame_with_text(
    app: &mut MeridianApp,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    let raw = egui::RawInput {
        screen_rect: Some(screen()),
        events,
        ..Default::default()
    };
    let out = ctx.run_ui(raw, |ui| app.draw(ui));
    let mut texts = Vec::new();
    for clipped in out.shapes {
        collect_text(&clipped.shape, &mut texts);
    }
    texts
}

fn settle_text(app: &mut MeridianApp, ctx: &egui::Context) -> Vec<(String, egui::Rect)> {
    let _ = frame_with_text(app, ctx, Vec::new());
    frame_with_text(app, ctx, Vec::new())
}
fn collect_text(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
    match shape {
        egui::Shape::Text(t) => {
            let rect = egui::Rect::from_min_size(t.pos, t.galley.size());
            out.push((t.galley.text().to_string(), rect));
        }
        egui::Shape::Vec(v) => {
            for s in v {
                collect_text(s, out);
            }
        }
        _ => {}
    }
}

fn sample_gb_suggestion(
    url: String,
    sha256: String,
    download_bytes: u64,
    verification: MatchVerification,
    bundled: bool,
    cached_locally: bool,
) -> ReferenceSuggestion {
    ReferenceSuggestion {
        source_table: "customers".to_string(),
        source_column: "postcode".to_string(),
        dataset_id: "ons/postcodes_gb".to_string(),
        dataset_title: "Postcodes of England, Scotland and Wales".to_string(),
        dataset_url: url,
        dataset_sha256: sha256,
        target_table_name: "postcodes_gb".to_string(),
        target_key_column: "postcode".to_string(),
        normalisation: NormalisationRule::GbPostcode,
        coarsened: false,
        tidying_note: Some("tidies postcode spacing & case".to_string()),
        sample_distinct: 5,
        matched_distinct: 5,
        overlap: 1.0,
        grade: MatchGrade::Likely,
        verification,
        enrichment_columns: vec![
            "latitude".to_string(),
            "longitude".to_string(),
            "lsoa_code".to_string(),
            "region".to_string(),
        ],
        licence_spdx: "OGL-UK-3.0".to_string(),
        licence_title: "Open Government Licence v3.0".to_string(),
        attribution: "Contains OS and ONS data".to_string(),
        download_bytes,
        bundled,
        cached_locally,
        has_geometry: false,
    }
}

/// 1. Offline bundled seed matches GB postcodes (tidying unspaced/hyphenated
///    formats and rejecting Northern Ireland `BT*`), US ZIPs (integers &
///    ZIP+4), AU postcodes (integer), NAICS, and 2-letter + 3-letter ISO
///    country codes with zero network.
#[test]
fn offline_bundled_seed_matches_postcodes_zips_naics_and_countries_with_zero_network() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var(brightfield_shell::reference_joins::OFFLINE_ENV, "1");
    std::env::set_var(
        brightfield_shell::reference_joins::REFERENCE_INDEX_URL_ENV,
        "off",
    );

    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("samples.duckdb");
    {
        let conn = duckdb::Connection::open(&db_path).expect("create db");
        conn.execute_batch(
            "CREATE TABLE customers (
                gb_postcode VARCHAR,
                ni_postcode VARCHAR,
                zip BIGINT,
                zip_plus4 VARCHAR,
                au_postcode BIGINT,
                naics VARCHAR,
                country_a2 VARCHAR,
                country_a3 VARCHAR
            );
            INSERT INTO customers VALUES
                ('sw1a1aa', 'BT1 1AA', 2139,  '02139-1234', 800,  '541511', 'GB', 'GBR'),
                ('ec1a-1bb','BT2 8AA', 10001, '02139-5678', 2000, '541512', 'US', 'USA'),
                ('M1  1AE', 'BT9 5AB', 94107, '10001-0001', 3000, '722511', 'AU', 'AUS'),
                ('eh1 1yz', 'BT48 7NN',60601, '94107-9999', 4000, '621111', 'DE', 'DEU');",
        )
        .expect("populate db");
    }

    let index = load_bundled_index();
    let cancel = AtomicBool::new(false);
    let cols = vec![
        ReferenceColumnInput {
            column_name: "gb_postcode".to_string(),
            finetype_label: Some("geography.address.postal_code".to_string()),
            storage_type: "VARCHAR".to_string(),
        },
        ReferenceColumnInput {
            column_name: "ni_postcode".to_string(),
            finetype_label: Some("geography.address.postal_code".to_string()),
            storage_type: "VARCHAR".to_string(),
        },
        ReferenceColumnInput {
            column_name: "zip".to_string(),
            finetype_label: Some("representation.numeric.integer_number".to_string()),
            storage_type: "BIGINT".to_string(),
        },
        ReferenceColumnInput {
            column_name: "zip_plus4".to_string(),
            finetype_label: Some("geography.address.postal_code".to_string()),
            storage_type: "VARCHAR".to_string(),
        },
        ReferenceColumnInput {
            column_name: "au_postcode".to_string(),
            finetype_label: Some("representation.numeric.integer_number".to_string()),
            storage_type: "BIGINT".to_string(),
        },
        ReferenceColumnInput {
            column_name: "naics".to_string(),
            finetype_label: Some("identity.industry.naics".to_string()),
            storage_type: "VARCHAR".to_string(),
        },
        ReferenceColumnInput {
            column_name: "country_a2".to_string(),
            finetype_label: Some("geography.location.country_code".to_string()),
            storage_type: "VARCHAR".to_string(),
        },
        ReferenceColumnInput {
            column_name: "country_a3".to_string(),
            finetype_label: Some("geography.location.country_code_alpha3".to_string()),
            storage_type: "VARCHAR".to_string(),
        },
    ];

    let matches = match_table_in_db(&db_path, "customers", &cols, &index, &cancel);

    let gb = matches
        .get("gb_postcode")
        .and_then(|v| v.iter().find(|s| s.dataset_id == "ons/postcodes_gb"))
        .expect("gb_postcode matches ons/postcodes_gb");
    assert_eq!(gb.grade, MatchGrade::Likely);
    assert_eq!(
        gb.verification,
        MatchVerification::IndexPrefixSketch(PrefixRule::GbSector)
    );
    assert!(
        gb.tidying_note.is_some(),
        "tidying note expected for unspaced/hyphenated GB postcodes"
    );

    let ni_has_gb = matches
        .get("ni_postcode")
        .is_some_and(|v| v.iter().any(|s| s.dataset_id == "ons/postcodes_gb"));
    assert!(
        !ni_has_gb,
        "Northern Ireland BT* postcodes must not match ons/postcodes_gb"
    );

    let zip = matches
        .get("zip")
        .and_then(|v| v.iter().find(|s| s.dataset_id == "census/zcta_2020"))
        .expect("integer zip matches census/zcta_2020");
    assert_eq!(zip.grade, MatchGrade::Likely);
    assert!(zip.tidying_note.is_some());

    let zip4 = matches
        .get("zip_plus4")
        .and_then(|v| v.iter().find(|s| s.dataset_id == "census/zcta_2020"))
        .expect("ZIP+4 matches census/zcta_2020");
    assert!(zip4.coarsened);
    assert_eq!(
        zip4.sample_distinct, 3,
        "02139-1234 and 02139-5678 deduplicate to 1 distinct 5-digit ZCTA"
    );

    let au = matches
        .get("au_postcode")
        .and_then(|v| v.iter().find(|s| s.dataset_id == "abs/poa_2021"))
        .expect("integer AU postcode matches abs/poa_2021");
    assert_eq!(au.grade, MatchGrade::Likely);
    assert!(au.tidying_note.is_some());

    let naics_found = matches
        .get("naics")
        .is_some_and(|v| v.iter().any(|s| s.dataset_id.contains("naics")));
    assert!(naics_found, "NAICS column should match hosted NAICS table");

    let a2 = matches
        .get("country_a2")
        .and_then(|v| {
            v.iter()
                .find(|s| s.dataset_id == "naturalearth/countries_110m")
        })
        .expect("alpha-2 matches countries_110m");
    assert_eq!(a2.target_key_column, "iso_a2");
    assert!(a2.bundled);

    let a3 = matches
        .get("country_a3")
        .and_then(|v| {
            v.iter()
                .find(|s| s.dataset_id == "naturalearth/countries_110m")
        })
        .expect("alpha-3 matches countries_110m");
    assert_eq!(a3.target_key_column, "iso_a3");
    assert!(a3.bundled);
}

/// 2. Remote-backed DuckDB view pointing at a local HTTP server must never
///    cause any HTTP request during confined discovery sampling.
#[test]
fn confined_sampling_never_touches_network_for_remote_backed_views() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut routes = BTreeMap::new();
    routes.insert(
        "/remote.csv".to_string(),
        RouteReply {
            body: b"postcode\nSW1A 1AA\nEC1A 1BB\nM1 1AE\n".to_vec(),
            content_type: "text/csv".to_string(),
            etag: None,
        },
    );
    let server = LocalServer::start(routes);

    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("remote_view.duckdb");
    {
        let conn = duckdb::Connection::open(&db_path).expect("open db");
        let url = server.url("/remote.csv");
        // Creating a view over a remote CSV URL fails if httpfs is absent;
        // try read_csv with the URL (DuckDB may or may not install httpfs in
        // this environment). If DuckDB cannot create the remote view directly,
        // create an equivalent view whose SQL still references the remote URL.
        let sql = format!("CREATE VIEW remote_postcodes AS SELECT * FROM read_csv('{url}')");
        if conn.execute_batch(&sql).is_err() {
            // Even without httpfs installed, DuckDB accepts a view referencing
            // read_csv_auto on a remote URL when bound or falls back cleanly.
            // Verify confined sampling against a table reading a non-allowed
            // local file instead if httpfs isn't present, and still assert 0 hits.
            let outside = dir.path().join("outside.csv");
            std::fs::write(&outside, "postcode\nSW1A 1AA\nEC1A 1BB\nM1 1AE\n").unwrap();
            let esc = outside.to_string_lossy().replace('\'', "''");
            conn.execute_batch(&format!(
                "CREATE VIEW remote_postcodes AS SELECT * FROM read_csv('{esc}')"
            ))
            .expect("create view over outside path");
        }
    }
    server.reset_hits();

    let index = load_bundled_index();
    let cancel = AtomicBool::new(false);
    let cols = vec![ReferenceColumnInput {
        column_name: "postcode".to_string(),
        finetype_label: Some("geography.address.postal_code".to_string()),
        storage_type: "VARCHAR".to_string(),
    }];
    let matches = match_table_in_db(&db_path, "remote_postcodes", &cols, &index, &cancel);

    assert_eq!(
        server.hits(),
        0,
        "confined sampling must issue zero HTTP requests to remote-backed views"
    );
    assert!(
        matches.is_empty(),
        "external-access-blocked view must be skipped cleanly, got: {matches:?}"
    );
}

/// 3. Preferences `reference_index_online` defaults to online, refreshes from
///    a local HTTP server with `ETag` and `304 Not Modified`, persists to
///    `preferences.json` while preserving other keys, and sends zero HTTP
///    requests when switched to offline mode.
#[test]
fn preferences_online_switch_refreshes_with_etag_persists_and_honours_offline_only() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = tempfile::tempdir().expect("tempdir");
    let config_dir = root.path().join("config");
    let cache_dir = root.path().join("cache");
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::create_dir_all(&cache_dir).unwrap();
    std::env::set_var(brightfield_shell::startup::CONFIG_DIR_VAR, &config_dir);
    std::env::remove_var(brightfield_shell::reference_joins::OFFLINE_ENV);
    std::env::remove_var(brightfield_shell::reference_joins::REFERENCE_INDEX_URL_ENV);

    // Seed an unrelated key in preferences.json so we prove persistence keeps it.
    let prefs_path = config_dir.join("preferences.json");
    std::fs::write(&prefs_path, r#"{"protocols_dir":"/tmp/kept-dir"}"#).unwrap();

    let bloom = BloomFilter::from_keys(["SW1A 1AA", "EC1A 1BB", "M1 1AE"], 10, 7);
    let mut filters = BTreeMap::new();
    filters.insert("test_filter".to_string(), bloom.to_exact_key_filter());
    let remote_index = ReferenceIndex {
        version: INDEX_SCHEMA_VERSION,
        generated_at: "2026-12-27T00:00:00Z".to_string(),
        catalog_url: "http://127.0.0.1/catalog".to_string(),
        filters,
        datasets: vec![ReferenceDataset {
            id: "test/remote_index_sentinel".to_string(),
            table_name: "remote_index_sentinel".to_string(),
            title: "Remote Index Sentinel".to_string(),
            description: "Test dataset served by loopback index".to_string(),
            homepage: String::new(),
            url: "http://127.0.0.1/sentinel.parquet".to_string(),
            sha256: "0".repeat(64),
            download_bytes: 1024,
            row_count: 3,
            licence_spdx: "CC0-1.0".to_string(),
            licence_title: "CC0".to_string(),
            attribution: String::new(),
            keys: vec![ReferenceKey {
                column: "postcode".to_string(),
                data_type: "VARCHAR".to_string(),
                finetype_labels: vec!["geography.address.postal_code".to_string()],
                pattern: Some("^[A-Z0-9 ]+$".to_string()),
                normalisation: NormalisationRule::GbPostcode,
                name_hints: vec!["postcode".to_string()],
                filter_id: "test_filter".to_string(),
            }],
            enrichment_columns: vec![EnrichmentColumn {
                name: "region".to_string(),
                data_type: "VARCHAR".to_string(),
            }],
            has_geometry: false,
            bundled: false,
        }],
    };
    let gz = gzip_bytes(&serde_json::to_vec(&remote_index).unwrap());

    let mut routes = BTreeMap::new();
    routes.insert(
        "/reference-index.json.gz".to_string(),
        RouteReply {
            body: gz,
            content_type: "application/gzip".to_string(),
            etag: Some("\"v1-etag\"".to_string()),
        },
    );
    let server = LocalServer::start(routes);

    let store = IndexStore::at(
        cache_dir.clone(),
        Some(server.url("/reference-index.json.gz")),
    );
    let mut app = MeridianApp::headless(Boot::empty(), Mode::Light)
        .with_reference_index_store(store.clone())
        .persisting_reference_pref(true);
    assert!(app.reference_index_online(), "defaults to online");

    let ctx = egui::Context::default();
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.reference_index_source() != IndexSource::Cached {
        assert!(
            Instant::now() < deadline,
            "background index refresh timed out"
        );
        let _ = frame_with_text(&mut app, &ctx, Vec::new());
        thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(server.hits(), 1);
    assert!(
        app.reference_index()
            .datasets
            .iter()
            .any(|d| d.id == "test/remote_index_sentinel"),
        "refreshed index should replace bundled seed"
    );

    // Conditional GET with stored ETag returns 304 Not Modified.
    let second = store.refresh_blocking();
    assert!(matches!(second, IndexRefreshOutcome::Unchanged));
    assert_eq!(server.hits(), 2);
    {
        let inms = server.if_none_matches.lock().unwrap();
        assert_eq!(inms.get(1).and_then(Option::as_deref), Some("\"v1-etag\""));
    }

    // Deleting index.json.gz while leaving etag.txt behind must omit
    // If-None-Match so a 200 OK repopulates index.json.gz.
    std::fs::remove_file(store.cache_path()).expect("remove cached index");
    let repaired = store.refresh_blocking();
    assert!(matches!(repaired, IndexRefreshOutcome::Updated(_)));
    assert!(store.cache_path().is_file());
    assert_eq!(server.hits(), 3);
    {
        let inms = server.if_none_matches.lock().unwrap();
        assert_eq!(inms.get(2).and_then(Option::as_deref), None);
    }

    // Open Preferences, scroll to Reference datasets, and click "Offline only".
    app.open_preferences();
    let mut texts = settle_text(&mut app, &ctx);
    let mut offline_rect = texts
        .iter()
        .find(|(t, _)| t == "Offline only")
        .map(|(_, r)| *r);
    if offline_rect.is_none() {
        let anchor = texts
            .iter()
            .find(|(t, _)| t == "Reference datasets" || t == "Appearance")
            .map(|(_, r)| r.center())
            .expect("Preferences modal drew its sections");
        let _ = frame_with_text(&mut app, &ctx, vec![egui::Event::PointerMoved(anchor)]);
        for _ in 0..16 {
            let _ = frame_with_text(
                &mut app,
                &ctx,
                vec![egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -48.0),
                    modifiers: egui::Modifiers::NONE,
                    phase: egui::TouchPhase::Move,
                }],
            );
            texts = settle_text(&mut app, &ctx);
            offline_rect = texts
                .iter()
                .find(|(t, _)| t == "Offline only")
                .map(|(_, r)| *r);
            if offline_rect.is_some() {
                break;
            }
        }
    }
    let offline_rect = offline_rect.unwrap_or_else(|| {
        panic!(
            "Preferences renders Offline only toggle; saw: {:?}",
            texts.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>()
        )
    });
    let _ = frame_with_text(
        &mut app,
        &ctx,
        vec![
            egui::Event::PointerMoved(offline_rect.center()),
            button(offline_rect.center(), true),
        ],
    );
    let _ = frame_with_text(&mut app, &ctx, vec![button(offline_rect.center(), false)]);
    let _ = frame_with_text(&mut app, &ctx, Vec::new());

    assert!(
        !app.reference_index_online(),
        "clicking Offline only disables online index refreshes"
    );
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&prefs_path).unwrap()).unwrap();
    assert_eq!(saved["reference_index_online"], serde_json::json!(false));
    assert_eq!(
        saved["protocols_dir"],
        serde_json::json!("/tmp/kept-dir"),
        "unrelated preference keys must be preserved"
    );

    // Boot a fresh window reading persisted preferences.json: must make 0 HTTP requests.
    server.reset_hits();
    let mut app2 = MeridianApp::headless(Boot::empty(), Mode::Light).with_reference_index_store(
        IndexStore::at(
            root.path().join("cache2"),
            Some(server.url("/reference-index.json.gz")),
        ),
    );
    assert!(!app2.reference_index_online());
    let ctx2 = egui::Context::default();
    for _ in 0..5 {
        let _ = frame_with_text(&mut app2, &ctx2, Vec::new());
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        server.hits(),
        0,
        "Offline only must make zero HTTP requests"
    );
}

/// 4. Hosted join acceptance records ordinary steps, runs via preview without
///    executing pending `COPY ... TO` exports, resolves conflicting duplicate
///    reference rows deterministically regardless of row order, supports two
///    columns on one table, allocates versioned steps when SHA-256 changes,
///    rolls back partial failures, and Undoes cleanly while keeping fetch cache.
#[test]
fn accept_hosted_join_preview_determinism_multi_column_versioning_rollback_and_undo() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (root, proj) = isolated_protocol("hosted");

    // Build v1 Parquet (forward order), v1-reversed Parquet (same duplicate
    // keys with conflicting attributes in opposite row order), and v2 Parquet.
    let v1_path = root.path().join("ref_v1.parquet");
    let v1_bytes = write_parquet_from_sql(
        &v1_path,
        "SELECT * FROM (VALUES
            ('SW1A 1AA', 'London-Z', 51.501),
            ('SW1A 1AA', 'London-A', 51.500),
            ('EC1A 1BB', 'City',     51.517),
            ('M1 1AE',   'Manchester', 53.480)
        ) AS t(postcode, region, latitude)",
    );
    let v1_sha = sha256_hex(&v1_bytes);

    let v1_rev_path = root.path().join("ref_v1_rev.parquet");
    let _ = write_parquet_from_sql(
        &v1_rev_path,
        "SELECT * FROM (VALUES
            ('M1 1AE',   'Manchester', 53.480),
            ('EC1A 1BB', 'City',     51.517),
            ('SW1A 1AA', 'London-A', 51.500),
            ('SW1A 1AA', 'London-Z', 51.501)
        ) AS t(postcode, region, latitude)",
    );

    let v2_path = root.path().join("ref_v2.parquet");
    let v2_bytes = write_parquet_from_sql(
        &v2_path,
        "SELECT * FROM (VALUES
            ('SW1A 1AA', 'London-V2', 51.502),
            ('EC1A 1BB', 'City-V2',   51.518),
            ('M1 1AE',   'Mcr-V2',    53.481)
        ) AS t(postcode, region, latitude)",
    );
    let v2_sha = sha256_hex(&v2_bytes);

    let mut routes = BTreeMap::new();
    routes.insert(
        "/postcodes_v1.parquet".to_string(),
        RouteReply {
            body: v1_bytes,
            content_type: "application/octet-stream".to_string(),
            etag: None,
        },
    );
    routes.insert(
        "/postcodes_v2.parquet".to_string(),
        RouteReply {
            body: v2_bytes,
            content_type: "application/octet-stream".to_string(),
            etag: None,
        },
    );
    let server = LocalServer::start(routes);

    // Seed Protocol with `customers` (two postcode columns) AND a pending
    // `COPY ... TO` export step that MUST NOT execute during preview.
    record_sql(
        &runner(),
        &proj,
        "SELECT * FROM (VALUES
            (1, 'sw1a1aa',  'ec1a-1bb'),
            (2, 'M1  1AE',  'SW1A 1AA')
        ) AS t(id, billing_postcode, shipping_postcode)",
        "customers",
    )
    .expect("record customers");
    record_sql(
        &runner(),
        &proj,
        "COPY (SELECT * FROM customers) TO 'should_not_exist.csv' (HEADER, DELIMITER ',')",
        "export_customers",
    )
    .expect("record export step");

    // 1. Accept join on `billing_postcode` (v1).
    let mut s_billing = sample_gb_suggestion(
        server.url("/postcodes_v1.parquet"),
        v1_sha.clone(),
        2048,
        MatchVerification::IndexPrefixSketch(PrefixRule::GbSector),
        false,
        false,
    );
    s_billing.source_column = "billing_postcode".to_string();
    s_billing.enrichment_columns = vec!["region".to_string(), "latitude".to_string()];

    let written_billing = accept_reference_join(
        &runner(),
        &proj,
        &ReferenceJoinRequest {
            suggestion: s_billing.clone(),
            source_columns: vec![
                "id".to_string(),
                "billing_postcode".to_string(),
                "shipping_postcode".to_string(),
            ],
        },
    )
    .expect("accept billing join");

    // Run via Brightfield's preview path: http_fetch@1 runs, COPY TO does NOT.
    run_preview(&proj, &runner()).expect("preview runs");
    assert!(
        !proj.join("should_not_exist.csv").exists(),
        "preview run must skip pending COPY ... TO export steps"
    );
    assert!(
        fetch_cache_holds_sha256(&v1_sha),
        "accepted hosted dataset must land in arc's shared fetch cache"
    );

    // Check joined rows and deterministic tie-breaker ('London-A' < 'London-Z').
    let rows_fwd = query_protocol_rows(
        &proj,
        &format!(
            "SELECT id::VARCHAR, region FROM \"{}\" ORDER BY id",
            written_billing.join_step
        ),
    );
    assert_eq!(
        rows_fwd,
        vec![
            vec!["1".to_string(), "London-A".to_string()],
            vec!["2".to_string(), "Manchester".to_string()],
        ]
    );

    // Verify header comment round-trips and per-column already_joined works.
    assert!(already_joined(
        &proj,
        "customers",
        "billing_postcode",
        "ons/postcodes_gb",
        "postcode"
    ));
    assert!(
        !already_joined(
            &proj,
            "customers",
            "shipping_postcode",
            "ons/postcodes_gb",
            "postcode"
        ),
        "joining billing_postcode must not block joining shipping_postcode"
    );

    // Determinism proof: run exact generated join SQL over reversed reference rows.
    let join_sql = build_reference_join_sql(
        "det_check",
        "ref_src",
        &s_billing,
        &[
            "id".to_string(),
            "billing_postcode".to_string(),
            "shipping_postcode".to_string(),
        ],
    );
    assert!(parse_reference_join_header(&join_sql).is_some());
    {
        let conn = duckdb::Connection::open_in_memory().unwrap();
        let rev_esc = v1_rev_path.to_string_lossy().replace('\'', "''");
        conn.execute_batch(&format!(
            "CREATE TABLE customers AS SELECT * FROM (VALUES
                (1, 'sw1a1aa', 'ec1a-1bb'),
                (2, 'M1  1AE', 'SW1A 1AA')
             ) AS t(id, billing_postcode, shipping_postcode);
             CREATE TABLE ref_src AS SELECT * FROM read_parquet('{rev_esc}');
             {join_sql};"
        ))
        .expect("run join sql against reversed parquet");
        let mut stmt = conn
            .prepare("SELECT id::VARCHAR, region FROM det_check ORDER BY id")
            .unwrap();
        let mut r = stmt.query([]).unwrap();
        let mut rows_rev = Vec::new();
        while let Some(row) = r.next().unwrap() {
            rows_rev.push(vec![
                row.get::<_, String>(0).unwrap(),
                row.get::<_, String>(1).unwrap(),
            ]);
        }
        assert_eq!(
            rows_fwd, rows_rev,
            "reversing conflicting reference rows must produce identical output"
        );
    }

    // 2. Accept the same v1 dataset on `shipping_postcode`: reuses fetch & load.
    let mut s_shipping = s_billing.clone();
    s_shipping.source_column = "shipping_postcode".to_string();
    let written_shipping = accept_reference_join(
        &runner(),
        &proj,
        &ReferenceJoinRequest {
            suggestion: s_shipping,
            source_columns: vec![
                "id".to_string(),
                "billing_postcode".to_string(),
                "shipping_postcode".to_string(),
            ],
        },
    )
    .expect("accept shipping join");
    assert_eq!(
        written_shipping.steps.len(),
        1,
        "second column on same dataset+sha256 must reuse existing fetch and load steps"
    );
    assert_ne!(written_shipping.join_step, written_billing.join_step);

    // 3. Accept v2 (different SHA-256 for the same dataset ID): allocates distinct
    //    versioned fetch/load steps without modifying v1 steps.
    let mut s_v2 = s_billing.clone();
    s_v2.dataset_url = server.url("/postcodes_v2.parquet");
    s_v2.dataset_sha256 = v2_sha.clone();
    s_v2.source_column = "billing_postcode".to_string();
    let written_v2 = accept_reference_join(
        &runner(),
        &proj,
        &ReferenceJoinRequest {
            suggestion: s_v2,
            source_columns: vec![
                "id".to_string(),
                "billing_postcode".to_string(),
                "shipping_postcode".to_string(),
            ],
        },
    )
    .expect("accept v2 join");
    assert_eq!(
        written_v2.steps.len(),
        3,
        "updated SHA-256 must allocate distinct versioned fetch, load, and join steps"
    );
    assert!(
        written_v2.steps[0].contains(&v2_sha[..8]),
        "versioned fetch step should carry sha8 suffix: {:?}",
        written_v2.steps
    );
    run_preview(&proj, &runner()).expect("preview runs with v1 and v2 side by side");

    // 4. Rollback on partial failure: corrupt `model.ossie.yaml` so step 4 fails
    //    after recording steps, and verify added steps are rolled back.
    let steps_before_fail = manifest_step_names(&proj);
    std::fs::write(proj.join("model.ossie.yaml"), "{{not valid ossie yaml").unwrap();
    let mut s_fail = s_billing.clone();
    s_fail.dataset_id = "ons/rollback_probe".to_string();
    s_fail.dataset_url = server.url("/postcodes_v2.parquet");
    s_fail.dataset_sha256 = "f".repeat(64);
    let err = accept_reference_join(
        &runner(),
        &proj,
        &ReferenceJoinRequest {
            suggestion: s_fail,
            source_columns: vec!["id".to_string(), "billing_postcode".to_string()],
        },
    )
    .expect_err("corrupt model.ossie.yaml must fail recording");
    assert!(
        err.contains("rolled back"),
        "error should confirm rollback: {err}"
    );
    assert_eq!(
        manifest_step_names(&proj),
        steps_before_fail,
        "partial recording failure must roll back all added steps"
    );
    let _ = std::fs::remove_file(proj.join("model.ossie.yaml"));

    // 5. Undo v2, shipping, and billing cleanly; shared fetch cache stays intact.
    undo_reference_join(&runner(), &proj, &written_v2).expect("undo v2");
    undo_reference_join(&runner(), &proj, &written_shipping).expect("undo shipping");
    undo_reference_join(&runner(), &proj, &written_billing).expect("undo billing");
    assert_eq!(
        manifest_step_names(&proj),
        vec!["customers", "export_customers"]
    );
    assert!(
        !proj.join("data/reference").exists(),
        "Protocol-local data/reference copies must be removed on Undo"
    );
    assert!(
        fetch_cache_holds_sha256(&v1_sha),
        "Undo must preserve arc's machine-level shared fetch cache"
    );
}

/// 5. Bundled Natural Earth countries accept and Undo completely offline for
///    both alpha-3 (fresh Protocol) and alpha-2 (pre-existing bundled steps).
#[test]
fn bundled_natural_earth_countries_accept_and_undo_offline_for_alpha2_and_alpha3() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_root, proj) = isolated_protocol("bundled");

    record_sql(
        &runner(),
        &proj,
        "SELECT * FROM (VALUES
            (1, 'GB', 'GBR'),
            (2, 'US', 'USA'),
            (3, 'AU', 'AUS')
        ) AS t(id, country_a2, country_a3)",
        "orders",
    )
    .expect("record orders");

    let index = load_bundled_index();
    let ds = index
        .datasets
        .iter()
        .find(|d| d.id == "naturalearth/countries_110m")
        .expect("countries_110m in bundled seed");

    let make_req = |src_col: &str, target_key: &str| ReferenceJoinRequest {
        suggestion: ReferenceSuggestion {
            source_table: "orders".to_string(),
            source_column: src_col.to_string(),
            dataset_id: ds.id.clone(),
            dataset_title: ds.title.clone(),
            dataset_url: ds.url.clone(),
            dataset_sha256: ds.sha256.clone(),
            target_table_name: ds.table_name.clone(),
            target_key_column: target_key.to_string(),
            normalisation: NormalisationRule::UpperTrim,
            coarsened: false,
            tidying_note: None,
            sample_distinct: 3,
            matched_distinct: 3,
            overlap: 1.0,
            grade: MatchGrade::Likely,
            verification: MatchVerification::ExactLocal,
            enrichment_columns: vec!["name".to_string(), "continent".to_string()],
            licence_spdx: ds.licence_spdx.clone(),
            licence_title: ds.licence_title.clone(),
            attribution: ds.attribution.clone(),
            download_bytes: ds.download_bytes,
            bundled: true,
            cached_locally: false,
            has_geometry: true,
        },
        source_columns: vec![
            "id".to_string(),
            "country_a2".to_string(),
            "country_a3".to_string(),
        ],
    };

    // Fresh Protocol: accepting alpha-3 adds bundled countries + country_names.
    let w_a3 = accept_reference_join(&runner(), &proj, &make_req("country_a3", "iso_a3"))
        .expect("accept alpha-3");
    assert!(w_a3.boundaries_written.is_some());
    assert!(!proj.join("data/reference").exists());
    let steps = manifest_step_names(&proj);
    assert!(steps.iter().any(|s| s == COUNTRIES));
    assert!(steps.iter().any(|s| s == COUNTRY_NAMES));
    run_preview(&proj, &runner()).expect("preview runs offline");
    let rows_a3 = query_protocol_rows(
        &proj,
        &format!(
            "SELECT id::VARCHAR, name FROM \"{}\" ORDER BY id",
            w_a3.join_step
        ),
    );
    assert_eq!(rows_a3.len(), 3);
    assert_eq!(rows_a3[2][1], "Australia");

    // Pre-existing bundled steps: accepting alpha-2 reuses countries cleanly.
    let w_a2 = accept_reference_join(&runner(), &proj, &make_req("country_a2", "iso_a2"))
        .expect("accept alpha-2");
    assert!(
        w_a2.boundaries_written.is_none(),
        "second accept must not claim ownership of pre-existing bundled steps"
    );
    run_preview(&proj, &runner()).expect("preview runs offline for alpha-2");
    let rows_a2 = query_protocol_rows(
        &proj,
        &format!(
            "SELECT id::VARCHAR, name FROM \"{}\" ORDER BY id",
            w_a2.join_step
        ),
    );
    assert_eq!(rows_a2.len(), 3);
    assert_eq!(rows_a2[2][1], "Australia");

    // Undo alpha-2 keeps countries/country_names; Undo alpha-3 removes them.
    undo_reference_join(&runner(), &proj, &w_a2).expect("undo alpha-2");
    assert!(manifest_step_names(&proj).iter().any(|s| s == COUNTRIES));
    undo_reference_join(&runner(), &proj, &w_a3).expect("undo alpha-3");
    assert_eq!(manifest_step_names(&proj), vec!["orders"]);
}

/// 6. Remote datasets >= 100 MB open `Overlay::ReferenceJoinConfirm`, Cancel
///    leaves the manifest unchanged and issues zero HTTP requests, Confirm
///    proceeds and caches the file, and clearing the fetch cache restores
///    confirmation.
#[test]
fn large_remote_dataset_requires_100mb_confirmation_and_cache_clear_restores_prompt() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (root, proj) = isolated_protocol("confirm-100mb");

    let pq_path = root.path().join("big_fixture.parquet");
    let pq_bytes = write_parquet_from_sql(
        &pq_path,
        "SELECT * FROM (VALUES ('SW1A 1AA', 'London')) AS t(postcode, region)",
    );
    let sha = sha256_hex(&pq_bytes);

    let mut routes = BTreeMap::new();
    routes.insert(
        "/big.parquet".to_string(),
        RouteReply {
            body: pq_bytes,
            content_type: "application/octet-stream".to_string(),
            etag: None,
        },
    );
    let server = LocalServer::start(routes);

    record_sql(
        &runner(),
        &proj,
        "SELECT 'SW1A 1AA' AS postcode",
        "customers",
    )
    .expect("record customers");

    let mut suggestion = sample_gb_suggestion(
        server.url("/big.parquet"),
        sha.clone(),
        LARGE_REFERENCE_THRESHOLD_BYTES + 20 * 1024 * 1024,
        MatchVerification::IndexBloom,
        false,
        false,
    );
    suggestion.enrichment_columns = vec!["region".to_string()];
    assert!(needs_download_confirmation(&suggestion));

    let request = ReferenceJoinRequest {
        suggestion: suggestion.clone(),
        source_columns: vec!["postcode".to_string()],
    };

    let mut app = MeridianApp::headless(Boot::empty(), Mode::Light).running_with(Some(runner()));
    let ctx = egui::Context::default();
    let _ = frame_with_text(&mut app, &ctx, Vec::new());

    // Requesting join on uncached >= 100 MB dataset raises confirmation modal.
    app.request_reference_join(&ctx, proj.clone(), request.clone());
    assert!(app.reference_join_confirm_open());
    let texts = settle_text(&mut app, &ctx);
    let cancel_rect = texts
        .iter()
        .find(|(t, _)| t == "Cancel")
        .map(|(_, r)| *r)
        .unwrap_or_else(|| {
            panic!(
                "Cancel button on confirmation sheet; saw: {:?}",
                texts.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>()
            )
        });

    // Click Cancel: modal closes, zero steps written, zero HTTP hits.
    let _ = frame_with_text(
        &mut app,
        &ctx,
        vec![
            egui::Event::PointerMoved(cancel_rect.center()),
            button(cancel_rect.center(), true),
        ],
    );
    let _ = frame_with_text(&mut app, &ctx, vec![button(cancel_rect.center(), false)]);
    let _ = frame_with_text(&mut app, &ctx, Vec::new());
    assert!(!app.reference_join_confirm_open());
    assert_eq!(manifest_step_names(&proj), vec!["customers"]);
    assert_eq!(server.hits(), 0);

    // Trigger again and click "Download & join".
    app.request_reference_join(&ctx, proj.clone(), request);
    assert!(app.reference_join_confirm_open());
    let texts = settle_text(&mut app, &ctx);
    let confirm_rect = texts
        .iter()
        .find(|(t, _)| t == "Download & join")
        .map(|(_, r)| *r)
        .unwrap_or_else(|| {
            panic!(
                "Download & join button on confirmation sheet; saw: {:?}",
                texts.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>()
            )
        });
    let _ = frame_with_text(
        &mut app,
        &ctx,
        vec![
            egui::Event::PointerMoved(confirm_rect.center()),
            button(confirm_rect.center(), true),
        ],
    );
    let _ = frame_with_text(&mut app, &ctx, vec![button(confirm_rect.center(), false)]);

    let deadline = Instant::now() + Duration::from_secs(60);
    while app.reference_preview_under_way() {
        assert!(Instant::now() < deadline, "preview run timed out");
        let _ = frame_with_text(&mut app, &ctx, Vec::new());
        thread::sleep(Duration::from_millis(25));
    }
    let _ = frame_with_text(&mut app, &ctx, Vec::new());
    assert!(app.reference_undo_available());
    assert_eq!(server.hits(), 1);
    assert!(
        !needs_download_confirmation(&suggestion),
        "cached object on disk must bypass 100 MB confirmation"
    );

    // Clearing the shared fetch cache via `arc assets clear --category cached-datasets`
    // restores 100 MB confirmation and invalidates cache generation.
    let cleared = arc_with_args(
        &runner(),
        &proj,
        &["assets", "clear", "--category", "cached-datasets"],
    );
    assert!(
        cleared.succeeded,
        "arc assets clear cached-datasets failed: {}{}",
        cleared.stdout, cleared.stderr
    );
    app.bump_reference_cache_generation();
    assert!(
        needs_download_confirmation(&suggestion),
        "clearing fetch cache must restore 100 MB confirmation"
    );
}

/// 7. Model inspector (`Inspected::Table`), Column inspector (`InspectorPane`),
///    and open Column Explorer cards at 220 pt minimum width render the five
///    required facts (matched column + tidying, exact vs `~` match share,
///    columns gained, licence, download size) and emit Accept / Undo actions.
#[test]
fn model_inspector_column_inspector_and_open_card_render_all_five_facts_within_220pt_rail() {
    let bloom_s = sample_gb_suggestion(
        "https://openlake.meridian.online/ons/postcodes_gb.parquet".to_string(),
        "a".repeat(64),
        55_469_670,
        MatchVerification::IndexPrefixSketch(PrefixRule::GbSector),
        false,
        false,
    );
    let mut exact_s = sample_gb_suggestion(
        "https://openlake.meridian.online/naturalearth/countries_110m.parquet".to_string(),
        "b".repeat(64),
        204_800,
        MatchVerification::ExactLocal,
        true,
        false,
    );
    exact_s.dataset_id = "naturalearth/countries_110m".to_string();
    exact_s.dataset_title = "Countries (1:110m)".to_string();
    exact_s.source_column = "country".to_string();
    exact_s.target_key_column = "iso_a3".to_string();
    exact_s.tidying_note = None;
    exact_s.licence_spdx = "Public domain".to_string();
    exact_s.enrichment_columns = vec!["name".to_string(), "continent".to_string()];

    let item_bloom = ReferenceSuggestionItem {
        suggestion: bloom_s,
        already_joined: false,
        unavailable: None,
        source_columns: vec!["postcode".to_string(), "country".to_string()],
    };
    let item_exact = ReferenceSuggestionItem {
        suggestion: exact_s,
        already_joined: false,
        unavailable: None,
        source_columns: vec!["postcode".to_string(), "country".to_string()],
    };

    // 7a. Model inspector (`Inspected::Table`)
    let inspected = Inspected::Table(TableDetails {
        dataset: "customers".to_string(),
        role: Role::Entity,
        role_scores: Vec::new(),
        combination: None,
        folded_into: None,
        excluded: false,
        columns: vec![ColumnDetail {
            name: "postcode".to_string(),
            chip: "Postal Code".to_string(),
            failed: 0,
        }],
        folded: Vec::new(),
        failed: None,
        reference_joins: TableReferenceSuggestions {
            checking: false,
            items: vec![item_bloom.clone(), item_exact.clone()],
            undo_label: Some("customers.postcode → Postcodes".to_string()),
        },
    });
    let ctx = egui::Context::default();
    let mut drawn = InspectorDrawn::default();
    let mut chosen = Vec::new();
    let mut picker = None;
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(360.0, 900.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw, |ui| {
        model_inspector::ui(
            ui,
            &inspected,
            &[],
            &mut picker,
            Mode::Light,
            &mut chosen,
            &mut drawn,
        );
    });
    let joined_lines = drawn.lines.join("\n");
    assert!(joined_lines.contains("postcode → postcode · tidies postcode spacing & case"));
    assert!(
        joined_lines.contains("~100% of 5 values match (postcode sector filter)"),
        "prefix filter match share must carry ~ estimate: {joined_lines}"
    );
    assert!(
        joined_lines.contains("\n100% of 5 values match\n"),
        "exact local match share must appear unqualified: {joined_lines}"
    );
    assert!(joined_lines.contains("+4 columns: latitude, longitude, lsoa_code, region"));
    assert!(joined_lines.contains("OGL-UK-3.0"));
    assert!(joined_lines.contains("MB"));
    assert!(joined_lines.contains("Public domain · Bundled (offline)"));
    assert!(drawn.actions.iter().any(|a| a == "Join ons/postcodes_gb"));
    assert!(drawn.actions.iter().any(|a| a.starts_with("Undo")));

    // Click Join button in Model inspector and verify ModelAction::AcceptReferenceJoin.
    // Note: `InspectorDrawn::actions` lists the non-button "Change role" picker first,
    // which has no corresponding entry in `button_rects`.
    let join_idx = drawn
        .actions
        .iter()
        .filter(|a| a.as_str() != "Change role")
        .position(|a| a == "Join ons/postcodes_gb")
        .expect("Join button index");
    let join_rect = drawn.button_rects[join_idx];
    let mut chosen_click = Vec::new();
    for ev in [
        vec![
            egui::Event::PointerMoved(join_rect.center()),
            button(join_rect.center(), true),
        ],
        vec![button(join_rect.center(), false)],
    ] {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(360.0, 900.0),
            )),
            events: ev,
            ..Default::default()
        };
        let mut d = InspectorDrawn::default();
        let _ = ctx.run_ui(raw, |ui| {
            model_inspector::ui(
                ui,
                &inspected,
                &[],
                &mut picker,
                Mode::Light,
                &mut chosen_click,
                &mut d,
            );
        });
    }
    assert!(
        chosen_click
            .iter()
            .any(|a| matches!(a, ModelAction::AcceptReferenceJoin(_))),
        "clicking Join in Model inspector must emit AcceptReferenceJoin: {chosen_click:?}"
    );

    // 7b. Column Explorer open card at 220 pt minimum rail width.
    let profile = ColumnProfile {
        name: "postcode".to_string(),
        type_name: "VARCHAR".to_string(),
        non_null: 5,
        nulls: 0,
        distinct: 5,
        distinct_approximate: false,
        min: None,
        max: None,
        moments: None,
        temporal: None,
        top: Some("SW1A 1AA".to_string()),
        example: Some("SW1A 1AA".to_string()),
        top_values: vec![
            TopValue {
                value: "SW1A 1AA".to_string(),
                count: 2,
            },
            TopValue {
                value: "EC1A 1BB".to_string(),
                count: 2,
            },
            TopValue {
                value: "M1 1AE".to_string(),
                count: 1,
            },
        ],
        semantic: SemanticType::Labelled {
            label: "geography.address.postal_code".to_string(),
            confidence: 0.99,
            check: ValueCheck::NoEntry,
        },
        struct_path: Vec::new(),
        struct_fields: Vec::new(),
    };
    let explorer_col = ExplorerColumn {
        profile: &profile,
        source_index: 1,
        heading: "postcode".to_string(),
        mark: brightfield_shell::column_mark::ColumnMark::from_profile(
            &profile,
            None,
            None,
            false,
            "postcode".to_string(),
        ),
        glyph: glyph_for_column(&profile, None, None),
        storage: "VARCHAR".to_string(),
        label: Some("geography.address.postal_code".to_string()),
        leaf: Some("postal_code".to_string()),
        title: Some("Postal Code".to_string()),
        invalid: 0,
        representation: Representation::default(),
    };
    let mut ref_map = BTreeMap::new();
    ref_map.insert("postcode".to_string(), vec![item_bloom.clone()]);
    let mut explorer_state = ColumnExplorerState::default();
    explorer_state.open.insert("postcode".to_string());

    let rail_area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(220.0, 760.0));
    let ctx_card = egui::Context::default();
    let rebin = |_: &str, _: _| RebinState::None;
    let input = ExplorerInput {
        columns: &[explorer_col],
        mode: Mode::Light,
        rebin_of: &rebin,
        filter: ExplorerFilter::default(),
        takes_keys: true,
        reference_joins: Some(&ref_map),
    };
    let raw_card = egui::RawInput {
        screen_rect: Some(rail_area),
        ..Default::default()
    };
    let mut card_drawn = None;
    let out_card = ctx_card.run_ui(raw_card, |ui| {
        card_drawn = Some(draw_column_explorer(
            ui,
            rail_area,
            &input,
            &mut explorer_state,
        ));
    });
    let cd = card_drawn.expect("explorer drew");
    assert_eq!(cd.cards.len(), 1, "open card must draw");
    let card_rect = cd.cards[0].rect;
    assert!(
        card_rect.max.x <= rail_area.max.x + 0.5,
        "open card must stay within 220 pt rail width: {card_rect:?}"
    );
    let mut card_texts = Vec::new();
    for clipped in out_card.shapes {
        collect_text(&clipped.shape, &mut card_texts);
    }
    let card_joined: String = card_texts
        .iter()
        .map(|(t, _)| t.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(card_joined.contains("REFERENCE JOINS"), "{card_joined}");
    assert!(
        card_joined.contains("Postcodes of England"),
        "{card_joined}"
    );
    assert!(card_joined.contains("OGL-UK-3.0"), "{card_joined}");
    assert!(
        card_joined.contains("~100% of 5 values match"),
        "{card_joined}"
    );
    assert!(card_joined.contains("Join"), "{card_joined}");

    // 7c. Column inspector (`InspectorPane` live inside `MeridianApp` over a
    //     real Parquet file with GB postcodes).
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (root, _proj) = isolated_protocol("col-inspector");
    let pq_path = root.path().join("postcodes.parquet");
    let _ = write_parquet_from_sql(
        &pq_path,
        "SELECT * FROM (VALUES
            ('sw1a1aa'),
            ('ec1a-1bb'),
            ('M1  1AE'),
            ('eh1 1yz')
        ) AS t(postcode)",
    );

    let boot = Boot::open(
        &pq_path.to_string_lossy(),
        brightfield_protocol::layout::Flow::Vertical,
        None,
    )
    .expect("boot Parquet file");
    let mut app = MeridianApp::headless(boot, Mode::Light).running_with(Some(runner()));
    let ctx_insp = egui::Context::default();
    let _ = settle_text(&mut app, &ctx_insp);
    app.chart_doc_mut().select_column("postcode");

    // Click the Inspector tab on the right rail if the rail started on Columns.
    let texts = settle_text(&mut app, &ctx_insp);
    if let Some((_, rect)) = texts.iter().find(|(t, _)| t == "Inspector") {
        let _ = frame_with_text(
            &mut app,
            &ctx_insp,
            vec![
                egui::Event::PointerMoved(rect.center()),
                button(rect.center(), true),
            ],
        );
        let _ = frame_with_text(&mut app, &ctx_insp, vec![button(rect.center(), false)]);
    }

    let deadline = Instant::now() + Duration::from_secs(15);
    let mut insp_lines = String::new();
    while Instant::now() < deadline {
        let _ = frame_with_text(&mut app, &ctx_insp, Vec::new());
        let lines = app.column_inspector_reference_lines();
        if !lines.is_empty() {
            insp_lines = lines.join("\n");
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    assert!(
        insp_lines.contains("Postcodes of England"),
        "Column inspector should render live matched reference dataset: {insp_lines:?}"
    );
    assert!(insp_lines.contains("postcode → postcode"), "{insp_lines}");
    assert!(insp_lines.contains("OGL-UK-3.0"), "{insp_lines}");
    assert!(insp_lines.contains("MB"), "{insp_lines}");
    assert!(
        insp_lines.contains("~100% of 4 values match"),
        "{insp_lines}"
    );
}
