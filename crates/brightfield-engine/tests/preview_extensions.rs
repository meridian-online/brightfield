//! Pre-lock DuckDB extension loading, in-process classification, Query.Farm
//! repository prefix and key-fingerprint verification, SHA-256 pin checks,
//! `Extensions::BuiltIn` refusals, and [`WarmPreview`] extension tracking.
//!
//! Each test runs its assertions in a child process with `HOME` pointed at a
//! fresh temporary directory so tests never race on `~/.duckdb` or mutate the
//! developer's extension cache.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use brightfield_engine::{
    preview_ddl_stoppable, preview_first_page_stoppable, preview_profile_stoppable,
    preview_row_count_stoppable, preview_standalone_model_stoppable, DdlPreview, Extensions,
    FileReader, PreviewBounds, PreviewExtensionRequest, PreviewExtensions, PreviewOp,
    PreviewRefusal, PreviewStop, RecordBatch, VettedPolicy, VettedSource, WarmPreview,
    PREVIEW_FILE_LIMIT_BYTES,
};
use duckdb::arrow::array::{Array, ListArray, StringArray};
use duckdb::Connection;
use sha2::{Digest, Sha256};

const CHILD_ENV: &str = "BRIGHTFIELD_PREVIEW_EXT_CHILD";
const QUERY_FARM_PREFIX: &str = "https://duckdb-extensions.query.farm";
const QUERY_FARM_KEY_1: &str = "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAwDrhV7fERQExCTYqwcpyAGEVUeWZFGuC0x4+oZquZvd0u0Y+1jNedBSAk3j8zAiwDLpab3qpB8+XHXA4Xe/MJSOop97G1u5zlwUHz3N1upkl7mRbLF9fwzc+aPTprpnI9EoQAdHXrMWRFEGeStTR/GFsc2E2uwN47KkQuU8ZVQIFrQfo8XZjam/PW4lWFkBDCeEfmBOXmx58u9/xzOMHQElJua3gbyfXqm+BDQmQ6tmo+CU0B+l19Yt9aJx5rlDT7h4ymBdx6bczEx8dOfLswI+g9G+igjdCNmNimfvajJF39soN6s+t8Q7Ai/zV7In2F0hiP+JY9yZ76DmW79mKRwIDAQAB";
const QUERY_FARM_KEY_2: &str = "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAmWRL7Nbf52fA+tthCdnEvkg3tZ3rbiGYbPp76W+sf+ys+hlIEaHKzs9Hu7l+OlDcmFQdtooFEmX836BV4cedEOQ0Y/8TuXOaGuDkpJiBfErQUn2M61kjDXw4nBXZqKeJwWK3remBUsSWdrgj3Dx654yQTzz/FthThtQWhAQ/izmkqPu4YgA58R9G0IFR7/n6UAWaIBmnvjH55fw43jOOUQtN/JsiI4Gs8pT6xUU0TzBnXB2+0AeR9jYZpnw6yFcrT+9RuDHMLAjcSXfCI+ftvCYZnZDqL9c719o58vBp6WsE/FKhxaZVjjxno1bdtEJYlKOLEtTmr3bfh5/QXrVfiQIDAQAB";
const QUERY_FARM_FINGERPRINTS: [&str; 2] = [
    "sha256:b293ba6145db8f51f301618f59a720cb8c0c21e7efc6119aab43ea5c708947b5",
    "sha256:6959de1c16b783b14d4c904f69361811f737017d79ea7078729a74ec2f7f7753",
];

fn standard_vetted() -> VettedPolicy {
    VettedPolicy {
        entries: vec![
            ("webbed".to_string(), VettedSource::Community),
            ("textplot".to_string(), VettedSource::QueryFarm),
            ("stochastic".to_string(), VettedSource::QueryFarm),
        ],
        query_farm_prefix: QUERY_FARM_PREFIX.to_string(),
        query_farm_key_fingerprints: QUERY_FARM_FINGERPRINTS
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
    }
}

fn req(name: &str) -> PreviewExtensionRequest {
    PreviewExtensionRequest {
        name: name.to_string(),
        pin_sha256: None,
    }
}

fn req_pinned(name: &str, pin: &str) -> PreviewExtensionRequest {
    PreviewExtensionRequest {
        name: name.to_string(),
        pin_sha256: Some(pin.to_string()),
    }
}

fn duckdb_version_and_platform() -> (String, String) {
    let conn = Connection::open_in_memory().expect("open duckdb");
    let version: String = conn
        .query_row("SELECT version()", [], |r| r.get(0))
        .expect("version");
    let platform: String = conn
        .query_row("SELECT platform FROM pragma_platform()", [], |r| r.get(0))
        .expect("platform");
    (version, platform)
}

fn copy_cached_extension(
    host_home: &Path,
    target_home: &Path,
    ext: &str,
    query_farm: bool,
) -> bool {
    let (version, platform) = duckdb_version_and_platform();
    let src_dir = if query_farm {
        host_home
            .join(".duckdb/extensions")
            .join(&version)
            .join(&platform)
            .join("repositories/query_farm")
    } else {
        host_home
            .join(".duckdb/extensions")
            .join(&version)
            .join(&platform)
    };
    let dst_dir = if query_farm {
        target_home
            .join(".duckdb/extensions")
            .join(&version)
            .join(&platform)
            .join("repositories/query_farm")
    } else {
        target_home
            .join(".duckdb/extensions")
            .join(&version)
            .join(&platform)
    };
    let ext_file = src_dir.join(format!("{ext}.duckdb_extension"));
    let info_file = src_dir.join(format!("{ext}.duckdb_extension.info"));
    if !ext_file.is_file() {
        return false;
    }
    std::fs::create_dir_all(&dst_dir).expect("create target extension dir");
    std::fs::copy(&ext_file, dst_dir.join(format!("{ext}.duckdb_extension")))
        .expect("copy extension");
    if info_file.is_file() {
        std::fs::copy(
            &info_file,
            dst_dir.join(format!("{ext}.duckdb_extension.info")),
        )
        .expect("copy info");
    }
    true
}

fn write_query_farm_repo_json(home: &Path, url: &str, keys: &[&str]) {
    let repo_dir = home.join(".duckdb/extension_repositories");
    std::fs::create_dir_all(&repo_dir).expect("create extension_repositories");
    let keys_json: Vec<String> = keys.iter().map(|k| format!("\"{k}\"")).collect();
    let body = format!(
        "{{\n  \"version\": 1,\n  \"name\": \"query_farm\",\n  \"url\": \"{url}\",\n  \"public_keys\": [{}]\n}}\n",
        keys_json.join(", ")
    );
    std::fs::write(repo_dir.join("query_farm.duckdb_extension.repo.json"), body)
        .expect("write query_farm repo json");
}

fn sha256_hex(path: &Path) -> String {
    let bytes = std::fs::read(path).expect("read file to hash");
    format!("{:x}", Sha256::digest(&bytes))
}

fn write_sample_csv(dir: &Path) -> PathBuf {
    let path = dir.join("input.csv");
    std::fs::write(&path, "id,word\n1,running\n2,jumped\n").expect("write sample csv");
    path
}

fn strings(batches: &[RecordBatch], column: &str) -> Vec<String> {
    let mut out = Vec::new();
    for batch in batches {
        let index = batch
            .schema()
            .index_of(column)
            .unwrap_or_else(|_| panic!("no column {column}"));
        let col = batch.column(index);
        if let Some(arr) = col.as_any().downcast_ref::<StringArray>() {
            out.extend((0..arr.len()).map(|i| arr.value(i).to_string()));
        } else if let Some(list) = col.as_any().downcast_ref::<ListArray>() {
            for i in 0..list.len() {
                let inner = list.value(i);
                let strs = inner
                    .as_any()
                    .downcast_ref::<StringArray>()
                    .expect("list of strings");
                let joined: Vec<&str> = (0..strs.len()).map(|j| strs.value(j)).collect();
                out.push(joined.join(","));
            }
        } else {
            panic!("unexpected arrow type for {column}: {:?}", col.data_type());
        }
    }
    out
}

/// Run `body` inside a child process of this test binary whose `HOME` points at
/// a freshly created temporary directory prepared by `prepare(host_home, child_home)`.
fn run_isolated(
    test_name: &str,
    prepare: impl FnOnce(Option<&Path>, &Path),
    body: impl FnOnce(&Path),
) {
    if let Some(child_home) = std::env::var_os(CHILD_ENV) {
        body(Path::new(&child_home));
        return;
    }
    let dir = tempfile::tempdir().expect("temp home");
    let host_home = std::env::var_os("HOME").map(PathBuf::from);
    prepare(host_home.as_deref(), dir.path());

    let out = std::process::Command::new(std::env::current_exe().expect("current_exe"))
        .args([
            "--exact",
            test_name,
            "--include-ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD_ENV, dir.path())
        .env("HOME", dir.path())
        .output()
        .expect("spawn isolated child test");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "isolated test {test_name} failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        stdout.contains("test result: ok. 1 passed"),
        "isolated test {test_name} did not run:\n{stdout}"
    );
}

fn copy_if_cached(host_home: Option<&Path>, child_home: &Path, ext: &str, query_farm: bool) {
    if let Some(h) = host_home {
        let _ = copy_cached_extension(h, child_home, ext, query_farm);
    }
}

fn ensure_installed_in_child(ext: &str, install_sql: &str) {
    let conn = Connection::open_in_memory().expect("open duckdb for setup");
    let installed: bool = conn
        .query_row(
            "SELECT coalesce(bool_or(installed), false) FROM system.main.duckdb_extensions() \
             WHERE lower(extension_name) = lower(?)",
            [ext],
            |r| r.get(0),
        )
        .unwrap_or(false);
    if !installed {
        conn.execute_batch(install_sql)
            .unwrap_or_else(|e| panic!("setup `{install_sql}` failed: {e}"));
    }
}

#[test]
#[ignore = "needs the network: installs fts from DuckDB core repository"]
fn pre_lock_core_extension_fts_loads_and_runs_post_lock_model() {
    run_isolated(
        "pre_lock_core_extension_fts_loads_and_runs_post_lock_model",
        |host_home, child_home| {
            copy_if_cached(host_home, child_home, "fts", false);
        },
        |home| {
            ensure_installed_in_child("fts", "INSTALL fts FROM core;");
            let csv = write_sample_csv(home);
            let stop = PreviewStop::default();
            let bounds = PreviewBounds::new(&stop);
            let vetted = standard_vetted();
            let requests = [req("fts")];
            let exts = PreviewExtensions {
                requests: &requests,
                vetted: &vetted,
                mode: Extensions::Installable,
            };
            let chain = [(
                "out".to_string(),
                PreviewOp::Model(
                    "LOAD fts;\nCREATE TABLE out AS SELECT stem('running', 'english') AS s;"
                        .to_string(),
                ),
            )];

            let batches = preview_first_page_stoppable(
                &csv,
                FileReader::Csv,
                "input",
                &chain,
                10,
                bounds,
                exts,
            )
            .expect("fts pre-lock preview succeeds");
            assert_eq!(strings(&batches, "s"), ["run"]);

            let count =
                preview_row_count_stoppable(&csv, FileReader::Csv, "input", &chain, bounds, exts)
                    .expect("fts row count succeeds");
            assert_eq!(count, 1);

            let (rows, cols) = preview_profile_stoppable(
                &csv,
                FileReader::Csv,
                "input",
                &chain,
                "out",
                bounds,
                exts,
            )
            .expect("fts profile succeeds");
            assert_eq!(rows, 1);
            assert_eq!(cols.len(), 1);
            assert_eq!(cols[0].name, "s");

            let standalone_op = PreviewOp::Model(
                "LOAD fts;\nCREATE TABLE out AS SELECT stem('running', 'english') AS s;"
                    .to_string(),
            );
            let page = preview_standalone_model_stoppable("out", &standalone_op, 10, bounds, exts)
                .expect("fts standalone preview succeeds")
                .expect("standalone returns page");
            assert_eq!(strings(&page.batches, "s"), ["run"]);

            let ddl_op = PreviewOp::Ddl {
                model: "LOAD fts;\nCREATE TABLE ddl_out AS SELECT stem('running', 'english') AS s;"
                    .to_string(),
                inspect: Some("ddl_out".to_string()),
                summary: "created".to_string(),
            };
            let ddl_page = preview_ddl_stoppable(DdlPreview {
                data: &csv,
                reader: FileReader::Csv,
                root_table: "input",
                upstream: &[],
                name: "ddl_out",
                op: &ddl_op,
                limit: 10,
                bounds,
                extensions: exts,
            })
            .expect("fts ddl preview succeeds")
            .expect("ddl returns page");
            assert_eq!(strings(&ddl_page.batches, "s"), ["run"]);
        },
    );
}

#[test]
#[ignore = "needs the network: installs webbed from DuckDB community repository"]
fn pre_lock_community_extension_webbed_loads_and_preserves_post_lock_isolation() {
    run_isolated(
        "pre_lock_community_extension_webbed_loads_and_preserves_post_lock_isolation",
        |host_home, child_home| {
            if let Some(h) = host_home {
                let _ = copy_cached_extension(h, child_home, "webbed", false);
            }
        },
        |home| {
            ensure_installed_in_child("webbed", "INSTALL webbed FROM community;");
            let csv = write_sample_csv(home);
            let secret_csv = home.join("other.csv");
            std::fs::write(&secret_csv, "k\nsecret\n").expect("write other csv");

            let (version, platform) = duckdb_version_and_platform();
            let webbed_path = home
                .join(".duckdb/extensions")
                .join(&version)
                .join(&platform)
                .join("webbed.duckdb_extension");
            let real_pin = sha256_hex(&webbed_path);

            let stop = PreviewStop::default();
            let bounds = PreviewBounds::new(&stop);
            let vetted = standard_vetted();
            let requests = [req_pinned("webbed", &real_pin)];
            let exts = PreviewExtensions {
                requests: &requests,
                vetted: &vetted,
                mode: Extensions::Installable,
            };

            let chain = [(
                "out".to_string(),
                PreviewOp::Model(
                    "LOAD webbed;\nCREATE TABLE out AS SELECT xml_extract_text('<a>hi</a>', '/a') AS v;"
                        .to_string(),
                ),
            )];
            let batches = preview_first_page_stoppable(
                &csv,
                FileReader::Csv,
                "input",
                &chain,
                10,
                bounds,
                exts,
            )
            .expect("webbed pre-lock preview succeeds");
            assert_eq!(strings(&batches, "v"), ["hi"]);

            // Post-lock external file read must still fail with external-access refusal.
            let escaped = secret_csv.to_string_lossy().replace('\'', "''");
            let leak_chain = [(
                "leak".to_string(),
                PreviewOp::Model(format!(
                    "CREATE TABLE leak AS SELECT * FROM read_csv('{escaped}');"
                )),
            )];
            let leak_err = preview_first_page_stoppable(
                &csv,
                FileReader::Csv,
                "input",
                &leak_chain,
                10,
                bounds,
                exts,
            )
            .expect_err("post-lock read_csv must fail");
            match leak_err {
                PreviewRefusal::Engine(msg) => {
                    assert!(
                        msg.contains("external access") || msg.contains("Permission Error"),
                        "unexpected error: {msg}"
                    );
                }
                other => panic!("expected Engine refusal on post-lock read_csv, got {other:?}"),
            }

            // Un-preloaded extension LOAD after lock must still fail.
            let load_chain = [(
                "unloaded".to_string(),
                PreviewOp::Model(
                    "LOAD spatial;\nCREATE TABLE unloaded AS SELECT 1 AS x;".to_string(),
                ),
            )];
            let load_err = preview_first_page_stoppable(
                &csv,
                FileReader::Csv,
                "input",
                &load_chain,
                10,
                bounds,
                exts,
            )
            .expect_err("post-lock un-preloaded LOAD spatial must fail");
            match load_err {
                PreviewRefusal::Engine(msg) => {
                    assert!(
                        msg.contains("external access")
                            || msg.contains("Permission Error")
                            || msg.contains("Extension"),
                        "unexpected error: {msg}"
                    );
                }
                other => panic!("expected Engine refusal on post-lock LOAD spatial, got {other:?}"),
            }
        },
    );
}

#[test]
#[ignore = "needs the network: installs textplot from Query.Farm repository"]
fn pre_lock_query_farm_extension_loads_and_preserves_post_lock_isolation() {
    run_isolated(
        "pre_lock_query_farm_extension_loads_and_preserves_post_lock_isolation",
        |host_home, child_home| {
            write_query_farm_repo_json(
                child_home,
                QUERY_FARM_PREFIX,
                &[QUERY_FARM_KEY_1, QUERY_FARM_KEY_2],
            );
            if let Some(h) = host_home {
                let _ = copy_cached_extension(h, child_home, "textplot", true);
            }
        },
        |home| {
            let (version, platform) = duckdb_version_and_platform();
            let textplot_path = home
                .join(".duckdb/extensions")
                .join(&version)
                .join(&platform)
                .join("repositories/query_farm/textplot.duckdb_extension");
            if !textplot_path.is_file() {
                let conn = Connection::open_in_memory().expect("open duckdb for setup");
                conn.execute_batch("INSTALL textplot FROM query_farm;")
                    .expect("install textplot from query_farm");
            }
            let real_pin = sha256_hex(&textplot_path);
            let csv = write_sample_csv(home);
            let stop = PreviewStop::default();
            let bounds = PreviewBounds::new(&stop);
            let vetted = standard_vetted();
            let requests = [req_pinned("textplot", &real_pin)];
            let exts = PreviewExtensions {
                requests: &requests,
                vetted: &vetted,
                mode: Extensions::Installable,
            };

            let chain = [(
                "out".to_string(),
                PreviewOp::Model(
                    "LOAD textplot FROM query_farm;\n\
                     CREATE TABLE out AS SELECT tp_bar(5.0, min := 0.0, max := 10.0) AS bar;"
                        .to_string(),
                ),
            )];
            let batches = preview_first_page_stoppable(
                &csv,
                FileReader::Csv,
                "input",
                &chain,
                10,
                bounds,
                exts,
            )
            .expect("query_farm pre-lock preview succeeds");
            let bars = strings(&batches, "bar");
            assert_eq!(bars.len(), 1);
            assert!(!bars[0].is_empty());

            // Un-preloaded Query.Farm LOAD after lock must still fail.
            let unpreloaded = [(
                "bad".to_string(),
                PreviewOp::Model(
                    "LOAD stochastic FROM query_farm;\nCREATE TABLE bad AS SELECT 1 AS x;"
                        .to_string(),
                ),
            )];
            let err = preview_first_page_stoppable(
                &csv,
                FileReader::Csv,
                "input",
                &unpreloaded,
                10,
                bounds,
                exts,
            )
            .expect_err("un-preloaded LOAD stochastic FROM query_farm must fail");
            assert!(
                matches!(err, PreviewRefusal::Engine(_)),
                "expected Engine refusal, got {err:?}"
            );
        },
    );
}

#[test]
fn unvetted_extensions_are_refused_never_missing() {
    run_isolated(
        "unvetted_extensions_are_refused_never_missing",
        |_, _| {},
        |home| {
            // Drop an unsigned rogue file with no .info file (DuckDB reports
            // installed = true, install_mode = 'UNKNOWN', installed_from = '').
            let (version, platform) = duckdb_version_and_platform();
            let ext_dir = home
                .join(".duckdb/extensions")
                .join(&version)
                .join(&platform);
            std::fs::create_dir_all(&ext_dir).expect("ext dir");
            std::fs::write(ext_dir.join("rogue_local.duckdb_extension"), b"not-an-ext")
                .expect("write rogue file");

            let csv = write_sample_csv(home);
            let stop = PreviewStop::default();
            let bounds = PreviewBounds::new(&stop);
            let vetted = VettedPolicy::default();

            for name in [
                "anofox_forecast",
                "rogue_local",
                "/tmp/evil.duckdb_extension",
                "fts; DROP TABLE input",
                "",
            ] {
                let requests = [req(name)];
                let exts = PreviewExtensions {
                    requests: &requests,
                    vetted: &vetted,
                    mode: Extensions::Installable,
                };
                let err = preview_first_page_stoppable(
                    &csv,
                    FileReader::Csv,
                    "input",
                    &[],
                    10,
                    bounds,
                    exts,
                )
                .expect_err(&format!("{name:?} must be refused"));
                assert!(
                    matches!(err, PreviewRefusal::ExtensionRefused(_)),
                    "expected ExtensionRefused for {name:?}, got {err:?}"
                );
            }
        },
    );
}

#[test]
#[ignore = "needs the network: installs webbed from DuckDB community repository to verify locally installed unvetted community refusal"]
fn installed_unvetted_community_extension_is_refused_never_missing() {
    run_isolated(
        "installed_unvetted_community_extension_is_refused_never_missing",
        |host_home, child_home| {
            copy_if_cached(host_home, child_home, "webbed", false);
        },
        |home| {
            ensure_installed_in_child("webbed", "INSTALL webbed FROM community;");
            let csv = write_sample_csv(home);
            let stop = PreviewStop::default();
            let bounds = PreviewBounds::new(&stop);
            // VettedPolicy intentionally omits `webbed` even though DuckDB
            // reports it installed locally from `community`.
            let vetted = VettedPolicy::default();
            let requests = [req("webbed")];
            let err = preview_first_page_stoppable(
                &csv,
                FileReader::Csv,
                "input",
                &[],
                10,
                bounds,
                PreviewExtensions {
                    requests: &requests,
                    vetted: &vetted,
                    mode: Extensions::Installable,
                },
            )
            .expect_err("locally installed unvetted community extension must be refused");
            assert!(
                matches!(err, PreviewRefusal::ExtensionRefused(_)),
                "expected ExtensionRefused for locally installed unvetted webbed, got {err:?}"
            );
        },
    );
}

#[test]
fn missing_core_and_community_extensions_return_extensions_missing_without_network() {
    run_isolated(
        "missing_core_and_community_extensions_return_extensions_missing_without_network",
        |_, _| {},
        |home| {
            let csv = write_sample_csv(home);
            let stop = PreviewStop::default();
            let bounds = PreviewBounds::new(&stop);
            let vetted = standard_vetted();

            let requests = [req("fts")];
            let err = preview_first_page_stoppable(
                &csv,
                FileReader::Csv,
                "input",
                &[],
                10,
                bounds,
                PreviewExtensions {
                    requests: &requests,
                    vetted: &vetted,
                    mode: Extensions::Installable,
                },
            )
            .expect_err("missing fts must return ExtensionsMissing");
            assert_eq!(err, PreviewRefusal::ExtensionsMissing(vec!["fts".into()]));

            let requests = [req("fts"), req("webbed")];
            let err = preview_first_page_stoppable(
                &csv,
                FileReader::Csv,
                "input",
                &[],
                10,
                bounds,
                PreviewExtensions {
                    requests: &requests,
                    vetted: &vetted,
                    mode: Extensions::Installable,
                },
            )
            .expect_err("missing fts and webbed must return ExtensionsMissing");
            assert_eq!(
                err,
                PreviewRefusal::ExtensionsMissing(vec!["fts".into(), "webbed".into()])
            );

            // Verify preview never downloaded anything into the fresh HOME.
            let ext_root = home.join(".duckdb/extensions");
            assert!(
                !ext_root.exists()
                    || std::fs::read_dir(&ext_root)
                        .expect("read ext dir")
                        .next()
                        .is_none(),
                "preview must not auto-install extensions"
            );
        },
    );
}

#[test]
fn query_farm_missing_or_tampered_repo_returns_extensions_missing_and_pin_mismatch_refuses() {
    run_isolated(
        "query_farm_missing_or_tampered_repo_returns_extensions_missing_and_pin_mismatch_refuses",
        |_, _| {},
        |home| {
            let csv = write_sample_csv(home);
            let stop = PreviewStop::default();
            let bounds = PreviewBounds::new(&stop);
            let vetted = standard_vetted();

            let (version, platform) = duckdb_version_and_platform();
            let qf_dir = home
                .join(".duckdb/extensions")
                .join(&version)
                .join(&platform)
                .join("repositories/query_farm");
            std::fs::create_dir_all(&qf_dir).expect("qf dir");
            let ext_file = qf_dir.join("textplot.duckdb_extension");
            std::fs::write(&ext_file, b"dummy-extension-bytes").expect("write dummy file");

            let requests = [req("textplot")];
            let exts = PreviewExtensions {
                requests: &requests,
                vetted: &vetted,
                mode: Extensions::Installable,
            };

            // 1. Extension file exists, but query_farm repository is missing.
            assert_eq!(
                preview_first_page_stoppable(&csv, FileReader::Csv, "input", &[], 10, bounds, exts),
                Err(PreviewRefusal::ExtensionsMissing(vec!["textplot".into()]))
            );

            // 2. Repository has wrong URL prefix.
            write_query_farm_repo_json(
                home,
                "https://evil.example.com",
                &[QUERY_FARM_KEY_1, QUERY_FARM_KEY_2],
            );
            assert_eq!(
                preview_first_page_stoppable(&csv, FileReader::Csv, "input", &[], 10, bounds, exts),
                Err(PreviewRefusal::ExtensionsMissing(vec!["textplot".into()]))
            );

            // 3. Repository has right URL prefix, but only one of the two pinned keys.
            write_query_farm_repo_json(home, QUERY_FARM_PREFIX, &[QUERY_FARM_KEY_1]);
            assert_eq!(
                preview_first_page_stoppable(&csv, FileReader::Csv, "input", &[], 10, bounds, exts),
                Err(PreviewRefusal::ExtensionsMissing(vec!["textplot".into()]))
            );

            // 4. Repository JSON is corrupt (empty public_keys).
            write_query_farm_repo_json(home, QUERY_FARM_PREFIX, &[]);
            assert_eq!(
                preview_first_page_stoppable(&csv, FileReader::Csv, "input", &[], 10, bounds, exts),
                Err(PreviewRefusal::ExtensionsMissing(vec!["textplot".into()]))
            );

            // 5. Repository is valid, but file is missing.
            write_query_farm_repo_json(
                home,
                QUERY_FARM_PREFIX,
                &[QUERY_FARM_KEY_1, QUERY_FARM_KEY_2],
            );
            std::fs::remove_file(&ext_file).expect("remove dummy file");
            assert_eq!(
                preview_first_page_stoppable(&csv, FileReader::Csv, "input", &[], 10, bounds, exts),
                Err(PreviewRefusal::ExtensionsMissing(vec!["textplot".into()]))
            );

            // 6. Both repository and file are present, but SHA-256 pin mismatches.
            std::fs::write(&ext_file, b"dummy-extension-bytes").expect("rewrite dummy file");
            let bad_pin = "0".repeat(64);
            let pinned_reqs = [req_pinned("textplot", &bad_pin)];
            let err = preview_first_page_stoppable(
                &csv,
                FileReader::Csv,
                "input",
                &[],
                10,
                bounds,
                PreviewExtensions {
                    requests: &pinned_reqs,
                    vetted: &vetted,
                    mode: Extensions::Installable,
                },
            )
            .expect_err("pin mismatch must refuse");
            match err {
                PreviewRefusal::ExtensionRefused(msg) => {
                    assert!(
                        msg.contains("arc upgrade textplot"),
                        "expected `arc upgrade textplot` in {msg:?}"
                    );
                }
                other => panic!("expected ExtensionRefused on pin mismatch, got {other:?}"),
            }
        },
    );
}

#[test]
#[ignore = "needs the network: installs webbed from DuckDB community repository"]
fn pin_mismatch_on_community_extension_refuses_naming_arc_upgrade() {
    run_isolated(
        "pin_mismatch_on_community_extension_refuses_naming_arc_upgrade",
        |host_home, child_home| {
            if let Some(h) = host_home {
                let _ = copy_cached_extension(h, child_home, "webbed", false);
            }
        },
        |home| {
            ensure_installed_in_child("webbed", "INSTALL webbed FROM community;");
            let csv = write_sample_csv(home);
            let stop = PreviewStop::default();
            let bounds = PreviewBounds::new(&stop);
            let vetted = standard_vetted();
            let bad_pin = "0".repeat(64);
            let requests = [req_pinned("webbed", &bad_pin)];
            let err = preview_first_page_stoppable(
                &csv,
                FileReader::Csv,
                "input",
                &[],
                10,
                bounds,
                PreviewExtensions {
                    requests: &requests,
                    vetted: &vetted,
                    mode: Extensions::Installable,
                },
            )
            .expect_err("community pin mismatch must refuse");
            match err {
                PreviewRefusal::ExtensionRefused(msg) => {
                    assert!(
                        msg.contains("arc upgrade webbed"),
                        "expected `arc upgrade webbed` in {msg:?}"
                    );
                }
                other => panic!("expected ExtensionRefused, got {other:?}"),
            }
        },
    );
}

#[test]
fn built_in_mode_refuses_non_built_in_and_loads_built_in_without_file_pin() {
    run_isolated(
        "built_in_mode_refuses_non_built_in_and_loads_built_in_without_file_pin",
        |_, _| {},
        |home| {
            let csv = write_sample_csv(home);
            let stop = PreviewStop::default();
            let bounds = PreviewBounds::new(&stop);
            let vetted = standard_vetted();

            for ext in ["fts", "webbed", "textplot", "anofox_forecast"] {
                let requests = [req(ext)];
                let err = preview_first_page_stoppable(
                    &csv,
                    FileReader::Csv,
                    "input",
                    &[],
                    10,
                    bounds,
                    PreviewExtensions {
                        requests: &requests,
                        vetted: &vetted,
                        mode: Extensions::BuiltIn,
                    },
                )
                .expect_err(&format!("{ext} must be refused in BuiltIn mode"));
                assert_eq!(
                    err,
                    PreviewRefusal::ExtensionRefused(format!(
                        "This edition cannot load the DuckDB extension {ext}: it runs only the \
                         DuckDB extensions built into it."
                    ))
                );
            }

            // A statically linked built-in extension (`parquet`) loads cleanly in
            // BuiltIn mode even when carrying a manifest file pin.
            let bad_pin = "0".repeat(64);
            let built_in_reqs = [req_pinned("parquet", &bad_pin)];
            let batches = preview_first_page_stoppable(
                &csv,
                FileReader::Csv,
                "input",
                &[],
                10,
                bounds,
                PreviewExtensions {
                    requests: &built_in_reqs,
                    vetted: &vetted,
                    mode: Extensions::BuiltIn,
                },
            )
            .expect("built-in parquet loads in BuiltIn mode");
            assert_eq!(batches.iter().map(RecordBatch::num_rows).sum::<usize>(), 2);

            // In Installable mode, a statically linked extension classified as
            // vetted also skips on-disk pin hashing and loads cleanly.
            let vetted_with_static = VettedPolicy {
                entries: vec![("parquet".to_string(), VettedSource::Community)],
                ..VettedPolicy::default()
            };
            let batches = preview_first_page_stoppable(
                &csv,
                FileReader::Csv,
                "input",
                &[],
                10,
                bounds,
                PreviewExtensions {
                    requests: &built_in_reqs,
                    vetted: &vetted_with_static,
                    mode: Extensions::Installable,
                },
            )
            .expect("statically linked vetted extension skips on-disk pin check");
            assert_eq!(batches.iter().map(RecordBatch::num_rows).sum::<usize>(), 2);
        },
    );
}

#[test]
fn warm_preview_tracks_loaded_extensions_and_checks_subsets() {
    run_isolated(
        "warm_preview_tracks_loaded_extensions_and_checks_subsets",
        |_, _| {},
        |home| {
            let csv = write_sample_csv(home);
            let stop = PreviewStop::default();
            let vetted = standard_vetted();

            let plain = WarmPreview::open(
                &csv,
                FileReader::Csv,
                "input",
                &[],
                PREVIEW_FILE_LIMIT_BYTES,
            )
            .expect("plain warm open");
            assert!(plain.loaded_extensions().is_empty());
            assert!(plain.has_extensions(&[]));
            assert!(!plain.has_extensions(&[req("parquet")]));

            let requests = [req("parquet")];
            let mut warm = WarmPreview::open_stoppable(
                &csv,
                FileReader::Csv,
                "input",
                &[],
                PREVIEW_FILE_LIMIT_BYTES,
                &stop,
                PreviewExtensions {
                    requests: &requests,
                    vetted: &vetted,
                    mode: Extensions::Installable,
                },
            )
            .expect("warm open with statically linked parquet");
            assert_eq!(
                warm.loaded_extensions(),
                &BTreeSet::from(["parquet".to_string()])
            );
            assert!(warm.has_extensions(&[]));
            assert!(warm.has_extensions(&[req("parquet")]));
            assert!(warm.has_extensions(&[req("PARQUET")]));
            assert!(!warm.has_extensions(&[req("parquet"), req("fts")]));

            let op = PreviewOp::Model(
                "LOAD parquet;\nCREATE TABLE words AS SELECT word FROM input ORDER BY id;"
                    .to_string(),
            );
            let page = warm
                .read("words", Some("input"), &op, 10, &stop)
                .expect("warm read runs post-lock model with preloaded extension");
            assert_eq!(strings(&page.batches, "word"), ["running", "jumped"]);
        },
    );
}

#[test]
#[ignore = "needs the network: installs fts from DuckDB core repository"]
fn warm_preview_loads_external_core_extension_pre_lock() {
    run_isolated(
        "warm_preview_loads_external_core_extension_pre_lock",
        |host_home, child_home| {
            copy_if_cached(host_home, child_home, "fts", false);
        },
        |home| {
            ensure_installed_in_child("fts", "INSTALL fts FROM core;");
            let csv = write_sample_csv(home);
            let stop = PreviewStop::default();
            let vetted = standard_vetted();

            let requests = [req("fts")];
            let mut warm = WarmPreview::open_stoppable(
                &csv,
                FileReader::Csv,
                "input",
                &[],
                PREVIEW_FILE_LIMIT_BYTES,
                &stop,
                PreviewExtensions {
                    requests: &requests,
                    vetted: &vetted,
                    mode: Extensions::Installable,
                },
            )
            .expect("warm open with fts");
            assert_eq!(
                warm.loaded_extensions(),
                &BTreeSet::from(["fts".to_string()])
            );
            assert!(warm.has_extensions(&[req("fts")]));
            assert!(!warm.has_extensions(&[req("fts"), req("webbed")]));

            let op = PreviewOp::Model(
                "LOAD fts;\nCREATE TABLE stemmed AS SELECT stem(word, 'english') AS s FROM input ORDER BY id;"
                    .to_string(),
            );
            let page = warm
                .read("stemmed", Some("input"), &op, 10, &stop)
                .expect("warm read uses pre-loaded fts");
            assert_eq!(strings(&page.batches, "s"), ["run", "jump"]);
        },
    );
}
