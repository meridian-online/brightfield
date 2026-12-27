//! Open in Brightfield: the `brightfield://open` link, the Protocol archive it names, and trust.
//!
//! The link is checked before anything is fetched; an archive is checked entry by entry before
//! anything is written, and its bytes are counted as they are written; a Protocol Brightfield did
//! not make opens restricted, drawing the results it carries with DuckDB confined to them, until
//! the analyst trusts it. Trust is a record in the store, never read from the folder.
//!
//! Every window is headless, with the `brightfield-shell` binary cargo built as its runner, and
//! the config folder (which holds the trust store and the grant store), the Protocols folder and
//! arc's folders point at a scratch folder of this file's, so nothing is written under the home
//! directory. Archives are served from a stand-in server on this Mac, so the download runs through
//! the network path with no network.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use brightfield_shell::design::Mode;
use brightfield_shell::open_queue::OpenRequest;
use brightfield_shell::overlays::CloseAnswer;
use brightfield_shell::protocol_archive::{self, Limits};
use brightfield_shell::run::Runner;
use brightfield_shell::trust::Store;
use brightfield_shell::window::{Boot, Leaving, MeridianApp, TrustScope};

/// How long a download or a run is waited for.
const PATIENCE: Duration = Duration::from_secs(120);

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-protocol-archive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols", "input"] {
            std::fs::create_dir_all(root.join(sub)).expect("a scratch folder");
        }
        // Canonical, so the paths the window and the store compare are spelled one way.
        let root = root.canonicalize().expect("the scratch folder resolves");
        // Set once, before any test in this file reads them, and never changed.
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
        std::env::set_var("ARCFORM_FETCH_CACHE", "off");
        // The managed edition reads only granted folders, and the analyst grants the Protocols
        // folder when choosing it at first launch, so the folders archives unpack into and inputs
        // are written in are granted here as that choice would. The full edition reads them
        // without a grant either way.
        for granted in ["protocols", "input"] {
            brightfield_shell::grants::store()
                .grant(&root.join(granted))
                .expect("a scratch folder is granted");
        }
        root
    })
}

/// The Protocols folder.
fn protocols() -> PathBuf {
    scratch().join("protocols")
}

/// A fresh folder for one test's inputs.
fn input(name: &str) -> PathBuf {
    let dir = scratch().join("input").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("an input folder");
    dir
}

/// A headless window, before it has drawn anything.
fn app() -> MeridianApp {
    scratch();
    MeridianApp::headless(Boot::empty(), Mode::Light)
        .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))))
}

/// One frame of `app`.
fn frame(app: &mut MeridianApp, ctx: &egui::Context) {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1440.0, 900.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw, |ui| app.draw(ui));
}

/// What the window raised, so a failed open's own words reach the assertion.
fn said(app: &MeridianApp) -> String {
    app.notifications()
        .iter()
        .map(|n| format!("{}: {}", n.title, n.body.clone().unwrap_or_default()))
        .collect::<Vec<_>>()
        .join("; ")
}

/// The committed sample a Protocol here reads.
fn measures_csv() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/shipped-protocol/data/measures.csv")
}

/// The panel the shipped sample draws, reading the table `measures`.
fn measures_panel() -> String {
    std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/shipped-protocol/panels/overview.yaml"),
    )
    .expect("the sample panel reads")
}

/// Write a Protocol folder at `dir`, named `name`, as a website's archive holds one: a step that
/// reads its CSV, a panel over the table it makes, and the results of its last run in the
/// database its manifest names inside the folder.
fn shipped_protocol(dir: &Path, name: &str) {
    for sub in ["data", "models", "panels", "build"] {
        std::fs::create_dir_all(dir.join(sub)).expect("a folder in the Protocol");
    }
    std::fs::write(
        dir.join("arcform.yaml"),
        format!(
            "name: {name}\nengine: duckdb\ndb: build/{name}.duckdb\nsteps:\n  - name: measures\n    \
             sql: models/measures.sql\n"
        ),
    )
    .expect("the manifest");
    std::fs::write(
        dir.join("models/measures.sql"),
        "CREATE OR REPLACE TABLE \"measures\" AS\nSELECT * FROM read_csv('data/measures.csv')\n",
    )
    .expect("the step");
    std::fs::copy(measures_csv(), dir.join("data/measures.csv")).expect("the data");
    std::fs::write(dir.join("panels/overview.yaml"), measures_panel()).expect("the panel");
    let conn = duckdb::Connection::open(dir.join(format!("build/{name}.duckdb")))
        .expect("the shipped database");
    conn.execute_batch(&format!(
        "CREATE TABLE measures AS SELECT * FROM read_csv('{}')",
        measures_csv().display()
    ))
    .expect("the shipped results");
}

/// Zip the folder `dir` as `zip`, its entries under `top/`.
fn zip_folder(dir: &Path, zip: &Path, top: &str) {
    let mut out = zip::ZipWriter::new(std::fs::File::create(zip).expect("the zip"));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(&at)
            .expect("the folder reads")
            .map(|e| e.expect("an entry").path())
            .collect();
        entries.sort();
        for path in entries {
            let rel = path.strip_prefix(dir).expect("inside the folder");
            let name = format!("{top}/{}", rel.to_string_lossy());
            if path.is_dir() {
                out.add_directory(format!("{name}/"), options)
                    .expect("a folder entry");
                stack.push(path);
            } else {
                out.start_file(name, options).expect("a file entry");
                out.write_all(&std::fs::read(&path).expect("the file reads"))
                    .expect("the file writes");
            }
        }
    }
    out.finish().expect("the zip is written");
}

/// A zip of `entries`, each a name and its bytes, stored as written.
fn zip_of(zip: &Path, entries: &[(&str, &[u8])]) {
    let mut out = zip::ZipWriter::new(std::fs::File::create(zip).expect("the zip"));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, bytes) in entries {
        out.start_file(*name, options).expect("an entry");
        out.write_all(bytes).expect("its bytes");
    }
    out.finish().expect("the zip is written");
}

/// A minimal manifest for a Protocol named `name`.
fn manifest(name: &str) -> Vec<u8> {
    format!("name: {name}\nengine: duckdb\nsteps: []\n").into_bytes()
}

/// The folders directly in `dir`, by name.
fn folders_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|r| {
            r.flatten()
                .filter(|e| e.path().is_dir())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// Rewrite the uncompressed size every header in `zip` declares for its entries to `size`.
fn declare_sizes(zip: &Path, size: u32) {
    let mut bytes = std::fs::read(zip).expect("the zip reads");
    let mut i = 0;
    while i + 4 <= bytes.len() {
        match &bytes[i..i + 4] {
            // A local file header: the uncompressed size is 22 bytes in.
            [0x50, 0x4b, 0x03, 0x04] => {
                bytes[i + 22..i + 26].copy_from_slice(&size.to_le_bytes());
                i += 30;
            }
            // A central directory header: 24 bytes in.
            [0x50, 0x4b, 0x01, 0x02] => {
                bytes[i + 24..i + 28].copy_from_slice(&size.to_le_bytes());
                i += 46;
            }
            _ => i += 1,
        }
    }
    std::fs::write(zip, bytes).expect("the zip writes");
}

/// The run records arc has written for the Protocol in `dir`.
fn run_records(dir: &Path) -> usize {
    std::fs::read_dir(brightfield_shell::run::runs_dir(dir))
        .map(|r| {
            r.flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
                .count()
        })
        .unwrap_or(0)
}

/// Drive frames until `done` holds, or fail saying `what`.
fn until(
    app: &mut MeridianApp,
    ctx: &egui::Context,
    what: &str,
    done: impl Fn(&MeridianApp) -> bool,
) {
    let deadline = Instant::now() + PATIENCE;
    while !done(app) {
        assert!(Instant::now() < deadline, "{what}: {}", said(app));
        std::thread::sleep(Duration::from_millis(50));
        frame(app, ctx);
    }
}

/// The panel tiles' outcomes: `Ok` for each that drew, with the problems of each that did not.
fn tile_outcomes(app: &MeridianApp) -> Vec<Result<(), String>> {
    app.panel_tiles()
        .and_then(|t| t.panels())
        .map(|p| {
            p.tiles
                .iter()
                .map(|t| match &t.outcome {
                    Ok(_) => Ok(()),
                    Err(problems) => Err(format!("{problems:?}")),
                })
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// A stand-in server
// ---------------------------------------------------------------------------

/// What the stand-in answers a path with.
#[derive(Clone)]
enum Answer {
    /// 200 with these bytes.
    Body(Vec<u8>),
    /// A redirect to this address.
    Redirect(String),
}

/// A server on this Mac answering each path with its [`Answer`], and 404 otherwise.
struct Server {
    port: u16,
    hits: Arc<AtomicUsize>,
}

impl Server {
    fn serve(routes: Vec<(&'static str, Answer)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a loopback port");
        let port = listener.local_addr().expect("the bound address").port();
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&hits);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                counter.fetch_add(1, Ordering::SeqCst);
                answer(stream, &routes);
            }
        });
        Self { port, hits }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}

fn answer(mut stream: TcpStream, routes: &[(&'static str, Answer)]) {
    let mut reader = BufReader::new(stream.try_clone().expect("clone the socket"));
    let mut request = String::new();
    let _ = reader.read_line(&mut request);
    let mut line = String::new();
    while reader.read_line(&mut line).unwrap_or(0) > 0 {
        if line == "\r\n" || line == "\n" {
            break;
        }
        line.clear();
    }
    let path = request.split_whitespace().nth(1).unwrap_or("/");
    let head_and_body = match routes.iter().find(|(p, _)| *p == path).map(|(_, a)| a) {
        Some(Answer::Body(body)) => (
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n",
                body.len()
            ),
            body.clone(),
        ),
        Some(Answer::Redirect(to)) => (
            format!(
                "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: \
                 close\r\n\r\n"
            ),
            Vec::new(),
        ),
        None => (
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
            Vec::new(),
        ),
    };
    let _ = stream.write_all(head_and_body.0.as_bytes());
    let _ = stream.write_all(&head_and_body.1);
    let _ = stream.flush();
}

/// The check a test's downloads use: this Mac's stand-in over plain http, or what a link from a
/// web page may name.
fn this_mac_or_site(address: &url::Url) -> Result<(), String> {
    if address.scheme() == "http" && address.host_str() == Some("127.0.0.1") {
        return Ok(());
    }
    protocol_archive::check_address(address)
}

// ---------------------------------------------------------------------------
// The link
// ---------------------------------------------------------------------------

#[test]
fn a_meridian_link_is_accepted() {
    let address = protocol_archive::check_link(
        "brightfield://open?url=https://meridian.online/protocols/usgs/earthquakes_2025.zip",
    )
    .expect("a link to meridian.online is accepted");
    assert_eq!(
        address.as_str(),
        "https://meridian.online/protocols/usgs/earthquakes_2025.zip"
    );
}

#[test]
fn a_subdomain_link_is_accepted() {
    let address = protocol_archive::check_link(
        "brightfield://open?url=https://openlake.meridian.online/x.zip",
    )
    .expect("a link to a subdomain is accepted");
    assert_eq!(address.host_str(), Some("openlake.meridian.online"));
    let encoded = protocol_archive::check_link(
        "brightfield://open?url=https%3A%2F%2Fmeridian.online%2Fp%2Fq.zip",
    )
    .expect("an address percent-encoded in the link is read");
    assert_eq!(encoded.as_str(), "https://meridian.online/p/q.zip");
}

#[test]
fn other_hosts_and_http_are_refused_with_a_sentence() {
    for (link, names) in [
        (
            "brightfield://open?url=https://evil.example/x.zip",
            "evil.example is not meridian.online",
        ),
        (
            "brightfield://open?url=http://meridian.online/x.zip",
            "is not an https address",
        ),
        (
            "brightfield://open?url=https://meridian.online.evil.example/x.zip",
            "meridian.online.evil.example is not meridian.online",
        ),
        (
            "brightfield://open?url=https://meridian.online@evil.example/x.zip",
            "evil.example is not meridian.online",
        ),
        (
            "brightfield://open?url=https://notmeridian.online/x.zip",
            "notmeridian.online is not meridian.online",
        ),
        ("brightfield://anything", "is not a link Brightfield opens"),
        ("brightfield://open", "names 0 addresses"),
    ] {
        let refused = protocol_archive::check_link(link).expect_err(link);
        assert!(refused.contains(names), "{link}: {refused}");
        assert!(refused.ends_with('.'), "a sentence: {refused}");
    }
}

#[test]
fn a_redirect_off_meridian_online_is_refused() {
    let dir = input("redirected");
    shipped_protocol(&dir.join("src"), "redirected");
    let zip = dir.join("redirected.zip");
    zip_folder(&dir.join("src"), &zip, "redirected");
    let good = std::fs::read(&zip).expect("the zip reads");
    let server = Server::serve(vec![
        (
            "/away.zip",
            Answer::Redirect("https://evil.example/x.zip".to_string()),
        ),
        ("/hop.zip", Answer::Redirect("/redirected.zip".to_string())),
        ("/redirected.zip", Answer::Body(good)),
    ]);
    let into = input("redirected-into");

    let address = url::Url::parse(&server.url("/away.zip")).unwrap();
    let mut download =
        protocol_archive::Download::begin(address, this_mac_or_site, into.clone(), || {});
    let refused = wait_for(&mut download).expect_err("a redirect off the site is refused");
    assert!(
        refused.contains("redirected to https://evil.example/x.zip")
            && refused.contains("evil.example is not meridian.online"),
        "{refused}"
    );
    assert!(folders_in(&into).is_empty(), "nothing was unpacked");

    // A redirect that stays where it may is followed, and checked again at its end.
    let address = url::Url::parse(&server.url("/hop.zip")).unwrap();
    let mut download =
        protocol_archive::Download::begin(address, this_mac_or_site, into.clone(), || {});
    let dir = wait_for(&mut download).expect("a redirect on this Mac is followed");
    assert_eq!(dir, into.join("redirected"));
    assert!(dir.join("arcform.yaml").is_file());
}

/// Wait for `download` to answer.
fn wait_for(download: &mut protocol_archive::Download) -> Result<PathBuf, String> {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(result) = download.take() {
            return result;
        }
        assert!(Instant::now() < deadline, "the download never answered");
        std::thread::sleep(Duration::from_millis(20));
    }
}

// ---------------------------------------------------------------------------
// The archive
// ---------------------------------------------------------------------------

#[test]
fn an_archive_with_dotdot_or_absolute_entries_writes_nothing() {
    let dir = input("escaping");
    let into = input("escaping-into");
    for (case, entries) in [
        (
            "dotdot",
            vec![
                ("p/arcform.yaml", manifest("p")),
                ("p/../../escaped.txt", b"out".to_vec()),
            ],
        ),
        (
            "inner-dotdot",
            vec![
                ("p/arcform.yaml", manifest("p")),
                ("p/models/../data/a.csv", b"a\n1\n".to_vec()),
            ],
        ),
        (
            "absolute",
            vec![
                ("p/arcform.yaml", manifest("p")),
                ("/tmp/escaped.txt", b"out".to_vec()),
            ],
        ),
        (
            "two-tops",
            vec![
                ("p/arcform.yaml", manifest("p")),
                ("q/a.txt", b"q".to_vec()),
            ],
        ),
        ("no-manifest", vec![("p/a.txt", b"a".to_vec())]),
        (
            "case",
            vec![
                ("p/arcform.yaml", manifest("p")),
                ("p/models/a.sql", b"SELECT 1\n".to_vec()),
                ("p/MODELS/a.sql", b"SELECT 2\n".to_vec()),
            ],
        ),
    ] {
        let zip = dir.join(format!("{case}.zip"));
        let borrowed: Vec<(&str, &[u8])> =
            entries.iter().map(|(n, b)| (*n, b.as_slice())).collect();
        zip_of(&zip, &borrowed);
        let refused = protocol_archive::unpack(&zip, &into).expect_err(case);
        assert!(
            refused.contains("Nothing was unpacked"),
            "{case}: {refused}"
        );
        assert!(folders_in(&into).is_empty(), "{case}: nothing was written");
    }
    assert!(!dir.join("escaped.txt").exists() && !scratch().join("escaped.txt").exists());

    // A link inside the archive is refused too.
    let zip = dir.join("link.zip");
    let mut out = zip::ZipWriter::new(std::fs::File::create(&zip).unwrap());
    let options = zip::write::SimpleFileOptions::default();
    out.start_file("p/arcform.yaml", options).unwrap();
    out.write_all(&manifest("p")).unwrap();
    out.add_symlink("p/link", "/etc/passwd", options).unwrap();
    out.finish().unwrap();
    let refused = protocol_archive::unpack(&zip, &into).expect_err("a link");
    assert!(refused.contains("holds a link"), "{refused}");
    assert!(folders_in(&into).is_empty());
}

#[test]
fn an_archive_past_the_limits_writes_nothing() {
    let dir = input("limits");
    let into = input("limits-into");

    let many = dir.join("many.zip");
    let mut out = zip::ZipWriter::new(std::fs::File::create(&many).unwrap());
    let options = zip::write::SimpleFileOptions::default();
    out.start_file("p/arcform.yaml", options).unwrap();
    out.write_all(&manifest("p")).unwrap();
    for i in 0..protocol_archive::MAX_ENTRIES {
        out.start_file(format!("p/data/{i}.txt"), options).unwrap();
    }
    out.finish().unwrap();
    let refused = protocol_archive::unpack(&many, &into).expect_err("too many entries");
    assert!(
        refused.contains("10001 entries, more than the 10000"),
        "{refused}"
    );
    assert!(folders_in(&into).is_empty());

    // Headers that declare more than the limit, though the bytes are few.
    let large = dir.join("large.zip");
    zip_of(
        &large,
        &[
            ("p/arcform.yaml", &manifest("p")),
            ("p/data/a.bin", &[0u8; 64]),
            ("p/data/b.bin", &[0u8; 64]),
        ],
    );
    declare_sizes(&large, 1_200_000_000);
    let refused = protocol_archive::unpack(&large, &into).expect_err("too large by its headers");
    assert!(refused.contains("would unpack to more than"), "{refused}");
    assert!(folders_in(&into).is_empty());
}

#[test]
fn an_archive_that_understates_its_sizes_is_stopped_and_removed() {
    let dir = input("understated");
    let into = input("understated-into");
    let zip = dir.join("understated.zip");
    zip_of(
        &zip,
        &[
            ("p/arcform.yaml", &manifest("p")),
            ("p/data/big.bin", &vec![7u8; 64 * 1024]),
        ],
    );
    // Each entry says it is 100 bytes, which is under the limit; the bytes are more.
    declare_sizes(&zip, 100);
    let limits = Limits {
        entries: 10,
        bytes: 4096,
    };
    let refused =
        protocol_archive::unpack_within(&zip, &into, limits).expect_err("stopped as it writes");
    assert!(
        refused.contains("holds more than its headers say"),
        "{refused}"
    );
    assert!(
        folders_in(&into).is_empty(),
        "the partial folder is taken away: {:?}",
        folders_in(&into)
    );
}

#[test]
fn an_archive_naming_an_absolute_local_path_is_refused_naming_it() {
    let dir = input("absolute-path");
    let into = input("absolute-path-into");
    let sources = br#"{"dir": "/Users/someone/p", "tables": [{"name": "a", "file": "/Users/someone/data/a.csv", "reader": "csv"}], "skipped": []}"#;
    for (case, entries, named) in [
        (
            "sources",
            vec![
                ("p/arcform.yaml", manifest("p")),
                ("p/.sources.json", sources.to_vec()),
            ],
            "/Users/someone/data/a.csv",
        ),
        (
            "sql",
            vec![
                (
                    "p/arcform.yaml",
                    b"name: p\nengine: duckdb\nsteps:\n  - name: a\n    sql: models/a.sql\n"
                        .to_vec(),
                ),
                (
                    "p/models/a.sql",
                    b"-- a comment naming '/etc/hosts' is not read\nCREATE TABLE a AS SELECT * \
                      FROM read_csv('/Users/someone/data/a.csv')\n"
                        .to_vec(),
                ),
            ],
            "/Users/someone/data/a.csv",
        ),
        (
            "database",
            vec![(
                "p/arcform.yaml",
                b"name: p\nengine: duckdb\ndb: /Users/someone/p.duckdb\nsteps: []\n".to_vec(),
            )],
            "/Users/someone/p.duckdb",
        ),
        (
            "home",
            vec![
                (
                    "p/arcform.yaml",
                    b"name: p\nengine: duckdb\nsteps:\n  - name: a\n    sql: models/a.sql\n"
                        .to_vec(),
                ),
                (
                    "p/models/a.sql",
                    b"SELECT * FROM read_parquet('~/data/a.parquet')\n".to_vec(),
                ),
            ],
            "~/data/a.parquet",
        ),
        (
            "from",
            vec![
                (
                    "p/arcform.yaml",
                    b"name: p\nengine: duckdb\nsteps:\n  - name: a\n    sql: models/a.sql\n"
                        .to_vec(),
                ),
                (
                    "p/models/a.sql",
                    b"SELECT * FROM '/Users/someone/a.parquet'\n".to_vec(),
                ),
            ],
            "/Users/someone/a.parquet",
        ),
        (
            // The manifest spells the step's file another way; the file is read all the same.
            "spelled",
            vec![
                (
                    "p/arcform.yaml",
                    b"name: p\nengine: duckdb\nsteps:\n  - name: a\n    sql: ./models/a.sql\n"
                        .to_vec(),
                ),
                (
                    "p/models/a.sql",
                    b"COPY (SELECT 1) TO '/Users/someone/out.csv'\n".to_vec(),
                ),
            ],
            "/Users/someone/out.csv",
        ),
        (
            "sqlite",
            vec![
                (
                    "p/arcform.yaml",
                    b"name: p\nengine: duckdb\nsteps:\n  - name: a\n    sql: models/a.sql\n"
                        .to_vec(),
                ),
                (
                    "p/models/a.sql",
                    b"SELECT * FROM sqlite_scan('/Users/someone/app.db', 'events')\n".to_vec(),
                ),
            ],
            "/Users/someone/app.db",
        ),
        (
            "import",
            vec![
                (
                    "p/arcform.yaml",
                    b"name: p\nengine: duckdb\nsteps:\n  - name: a\n    sql: models/a.sql\n"
                        .to_vec(),
                ),
                (
                    "p/models/a.sql",
                    b"IMPORT DATABASE '/Users/someone/export'\n".to_vec(),
                ),
            ],
            "/Users/someone/export",
        ),
        (
            "attach-if",
            vec![
                (
                    "p/arcform.yaml",
                    b"name: p\nengine: duckdb\nsteps:\n  - name: a\n    sql: models/a.sql\n"
                        .to_vec(),
                ),
                (
                    "p/models/a.sql",
                    b"ATTACH IF NOT EXISTS '/Users/someone/a.duckdb' AS a\n".to_vec(),
                ),
            ],
            "/Users/someone/a.duckdb",
        ),
        (
            "distinct",
            vec![
                (
                    "p/arcform.yaml",
                    b"name: p\nengine: duckdb\nsteps:\n  - name: a\n    sql: models/a.sql\n"
                        .to_vec(),
                ),
                (
                    "p/models/a.sql",
                    b"SELECT DISTINCT * FROM '/Users/someone/b.csv'\n".to_vec(),
                ),
            ],
            "/Users/someone/b.csv",
        ),
    ] {
        let zip = dir.join(format!("{case}.zip"));
        let borrowed: Vec<(&str, &[u8])> =
            entries.iter().map(|(n, b)| (*n, b.as_slice())).collect();
        zip_of(&zip, &borrowed);
        let refused = protocol_archive::unpack(&zip, &into).expect_err(case);
        assert!(
            refused.contains(named) && refused.contains("could run on no other"),
            "{case}: {refused}"
        );
        assert!(folders_in(&into).is_empty(), "{case}: nothing was written");
    }

    // A remote source is not a local path, and a literal that is not a file, such as a pattern,
    // is not one either.
    let zip = dir.join("remote.zip");
    zip_of(
        &zip,
        &[
            (
                "p/arcform.yaml",
                b"name: p\nengine: duckdb\nsteps:\n  - name: a\n    sql: models/a.sql\n",
            ),
            (
                "p/models/a.sql",
                b"SELECT * FROM read_parquet('https://meridian.online/a.parquet') WHERE s = '/' \
                  AND p LIKE '/api/%' AND regexp_replace(q, '/+$', '') = '\\\\' \
                  AND r = '/index.html' AND t SIMILAR TO '/api/.*' AND u IS DISTINCT FROM '/x' AND v IS NOT DISTINCT FROM '/y'\n",
            ),
        ],
    );
    let unpacked = protocol_archive::unpack(&zip, &into).expect("a remote source unpacks");
    assert!(unpacked.join("models/a.sql").is_file());
}

#[test]
fn a_clashing_archive_takes_dash_two() {
    let dir = input("clashing");
    let into = input("clashing-into");
    shipped_protocol(&dir.join("src"), "quakes");
    let zip = dir.join("quakes.zip");
    zip_folder(&dir.join("src"), &zip, "quakes");
    let first = protocol_archive::unpack(&zip, &into).expect("the first unpacks");
    let second = protocol_archive::unpack(&zip, &into).expect("the second unpacks");
    assert_eq!(first, into.join("quakes"));
    assert_eq!(second, into.join("quakes-2"));
    assert!(second.join("panels/overview.yaml").is_file());
    assert!(second.join("build/quakes.duckdb").is_file());
    assert_eq!(
        folders_in(&into),
        vec!["quakes", "quakes-2"],
        "each is moved under its name once written, leaving no staging folder behind"
    );
}

#[test]
fn a_source_path_escaping_the_folder_is_refused() {
    let dir = input("escaping-source");
    let into = input("escaping-source-into");
    let sources =
        br#"{"tables": [{"name": "a", "file": "../../a.csv", "reader": "csv"}], "skipped": []}"#;
    let package = br#"{"name": "a", "resources": [{"name": "a", "path": "../../../a.csv"}]}"#;
    let inside = br#"{"name": "a", "resources": [{"name": "a", "path": "../../data/a.csv"}]}"#;
    for (case, entries, named) in [
        (
            "sources",
            vec![
                ("p/arcform.yaml", manifest("p")),
                ("p/.sources.json", sources.to_vec()),
            ],
            "../../a.csv",
        ),
        (
            "package",
            vec![
                ("p/arcform.yaml", manifest("p")),
                ("p/packages/a/datapackage.json", package.to_vec()),
            ],
            "../../../a.csv",
        ),
        (
            "sql",
            vec![
                (
                    "p/arcform.yaml",
                    b"name: p\nengine: duckdb\nsteps:\n  - name: a\n    sql: models/a.sql\n"
                        .to_vec(),
                ),
                (
                    "p/models/a.sql",
                    b"SELECT * FROM read_csv('data/../../a.csv')\n".to_vec(),
                ),
            ],
            "data/../../a.csv",
        ),
        (
            "step-file",
            vec![(
                "p/arcform.yaml",
                b"name: p\nengine: duckdb\nsteps:\n  - name: a\n    sql: ../a.sql\n".to_vec(),
            )],
            "../a.sql",
        ),
    ] {
        let zip = dir.join(format!("{case}.zip"));
        let borrowed: Vec<(&str, &[u8])> =
            entries.iter().map(|(n, b)| (*n, b.as_slice())).collect();
        zip_of(&zip, &borrowed);
        let refused = protocol_archive::unpack(&zip, &into).expect_err(case);
        assert!(
            refused.contains(named) && refused.contains("outside the Protocol's folder"),
            "{case}: {refused}"
        );
        assert!(folders_in(&into).is_empty(), "{case}: nothing was written");
    }

    // A package that reads a file inside the Protocol, by climbing out of its own folder, is fine.
    let zip = dir.join("inside.zip");
    zip_of(
        &zip,
        &[
            ("p/arcform.yaml", &manifest("p")),
            ("p/packages/a/datapackage.json", inside),
            ("p/data/a.csv", b"a\n1\n"),
        ],
    );
    protocol_archive::unpack(&zip, &into).expect("a package reading inside its Protocol unpacks");
}

// ---------------------------------------------------------------------------
// Restricted and trusted opens
// ---------------------------------------------------------------------------

#[test]
fn an_archived_protocol_opens_restricted_and_draws_its_shipped_results() {
    let dir = input("archived");
    let server = Server::serve(Vec::new());
    shipped_protocol(&dir.join("src"), "archived");
    // A step that would fetch from the stand-in, so a fetch is seen if one happens.
    let manifest_path = dir.join("src/arcform.yaml");
    let mut text = std::fs::read_to_string(&manifest_path).unwrap();
    text.push_str(&format!(
        "  - name: fetch\n    op: http_fetch\n    with:\n      out: data/fetched.csv\n      url: {}\n",
        server.url("/fetched.csv")
    ));
    std::fs::write(&manifest_path, text).unwrap();
    let zip = dir.join("archived.zip");
    zip_folder(&dir.join("src"), &zip, "archived");

    let mut app = app();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_queue().push(OpenRequest::Path(zip));
    until(&mut app, &ctx, "the archive opens restricted", |a| {
        a.restricted().is_some()
    });
    frame(&mut app, &ctx);

    let restricted = app
        .restricted()
        .cloned()
        .unwrap_or_else(|| panic!("the archive opens restricted: {}", said(&app)));
    assert_eq!(restricted.dir, protocols().join("archived"));
    assert_eq!(restricted.origin, "the archive archived.zip");
    assert!(
        restricted.said().contains("archived.zip"),
        "the band names it"
    );
    assert_eq!(
        tile_outcomes(&app),
        vec![Ok(())],
        "the panel draws from the shipped results"
    );
    assert!(
        app.panel_tiles().is_some_and(|t| t.is_confined()),
        "drawn confined"
    );
    assert!(!app.run_protocol(&ctx), "a restricted Protocol is not run");
    for _ in 0..5 {
        frame(&mut app, &ctx);
    }
    assert_eq!(run_records(&restricted.dir), 0, "no run record is written");
    assert_eq!(server.hits(), 0, "nothing is fetched");
    assert!(
        said(&app).contains("This Protocol cannot run yet"),
        "{}",
        said(&app)
    );
    assert!(
        !app.open_panel_with_grid(0),
        "its chart stays a picture until it is trusted"
    );
}

#[test]
fn trust_unlocks_running_and_is_remembered() {
    let dir = input("trusting").join("trusted_here");
    shipped_protocol(&dir, "trusted_here");
    let mut app = app();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_queue().push(OpenRequest::Path(dir.clone()));
    frame(&mut app, &ctx);
    assert!(
        app.restricted().is_some(),
        "it opens restricted: {}",
        said(&app)
    );
    assert!(!app.run_protocol(&ctx));
    assert_eq!(run_records(&dir), 0);

    assert!(
        app.trust_restricted(&ctx, TrustScope::Protocol),
        "{}",
        said(&app)
    );
    frame(&mut app, &ctx);
    assert!(app.restricted().is_none(), "trusted: {}", said(&app));
    assert!(
        app.run_protocol(&ctx),
        "a trusted Protocol runs: {}",
        said(&app)
    );
    until(&mut app, &ctx, "the run lands", |a| !a.run_in_progress());
    assert!(
        run_records(&dir) >= 1,
        "the run wrote its record: {}",
        said(&app)
    );

    let mut again = self::app();
    frame(&mut again, &ctx);
    again.open_queue().push(OpenRequest::Path(dir.clone()));
    frame(&mut again, &ctx);
    assert!(
        again.restricted().is_none(),
        "reopened, it is not restricted: {}",
        said(&again)
    );
}

/// A Protocol whose panels the window holds as tiles, held back by a step this Brightfield cannot
/// run, greys Run with that step and its reason: trust would not let it run, so Run does not ask
/// for it.
#[test]
fn a_greyed_run_over_panels_beyond_this_brightfield_names_the_step() {
    let dir = input("beyond_with_panels").join("beyond_with_panels");
    shipped_protocol(&dir, "beyond_with_panels");
    let manifest_path = dir.join("arcform.yaml");
    let mut text = std::fs::read_to_string(&manifest_path).unwrap();
    text.push_str("  - name: geocode_places\n    op: geocode@1\n");
    std::fs::write(&manifest_path, text).unwrap();
    Store::current()
        .trust(&dir)
        .expect("the Protocol is trusted");

    let mut app = app();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_queue().push(OpenRequest::Path(dir.clone()));
    frame(&mut app, &ctx);
    let restricted = app
        .restricted()
        .cloned()
        .unwrap_or_else(|| panic!("it opens restricted: {}", said(&app)));
    assert!(restricted.beyond.is_some(), "held back by the step");
    assert!(app.panel_tiles().is_some(), "its panels are drawn as tiles");
    assert_eq!(
        app.availability_of("run-protocol")
            .as_ref()
            .and_then(brightfield_keys::Availability::missing),
        Some(
            "This Protocol is restricted: step geocode_places uses the operator geocode@1, which \
             this version of Brightfield does not know."
        ),
    );
}

#[test]
fn a_protocol_folder_brightfield_did_not_make_opens_restricted() {
    let outside = input("foreign").join("foreign_outside");
    shipped_protocol(&outside, "foreign_outside");
    let inside = protocols().join("foreign_inside");
    let _ = std::fs::remove_dir_all(&inside);
    shipped_protocol(&inside, "foreign_inside");
    for dir in [&outside, &inside] {
        let mut app = app();
        let ctx = egui::Context::default();
        frame(&mut app, &ctx);
        app.open_queue().push(OpenRequest::Path(dir.clone()));
        frame(&mut app, &ctx);
        let restricted = app
            .restricted()
            .unwrap_or_else(|| panic!("{} opens restricted: {}", dir.display(), said(&app)));
        assert!(
            restricted
                .origin
                .starts_with("a folder Brightfield did not make"),
            "{}",
            restricted.origin
        );
    }

    // One Brightfield made opens trusted, wherever it was made.
    let csv = input("made").join("made_here.csv");
    std::fs::copy(measures_csv(), &csv).unwrap();
    let mut app = app();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_queue().push(OpenRequest::Path(csv));
    frame(&mut app, &ctx);
    let made = app
        .own_protocol()
        .map(|p| p.dir.clone())
        .unwrap_or_else(|| panic!("the CSV makes a Protocol: {}", said(&app)));
    assert!(Store::current().is_trusted(&made));
    let mut again = self::app();
    frame(&mut again, &ctx);
    again.open_queue().push(OpenRequest::Path(made.clone()));
    frame(&mut again, &ctx);
    assert!(again.restricted().is_none(), "{}", said(&again));
}

#[test]
fn an_unpacked_archive_in_the_protocols_folder_is_not_trusted_by_location() {
    let dir = input("by-location");
    shipped_protocol(&dir.join("src"), "by_location");
    let zip = dir.join("by_location.zip");
    zip_folder(&dir.join("src"), &zip, "by_location");
    let unpacked = protocol_archive::unpack(&zip, &protocols()).expect("it unpacks");
    assert!(unpacked.starts_with(protocols()));
    assert!(!Store::current().is_trusted(&unpacked));
    let mut app = app();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_queue().push(OpenRequest::Path(unpacked));
    frame(&mut app, &ctx);
    assert!(app.restricted().is_some(), "{}", said(&app));
}

#[test]
fn a_brightfield_made_protocol_in_recents_from_before_trust_opens_trusted() {
    // Made as an earlier Brightfield made them, with no trust record: a one-step Protocol saved
    // beside its CSV, an own-files Protocol in Application Support's older folder, and a folder
    // Brightfield did not make.
    let one_step_dir = input("before-trust-one-step");
    let csv = one_step_dir.join("before.csv");
    std::fs::copy(measures_csv(), &csv).unwrap();
    let opened = brightfield_shell::data_file::open(&csv.to_string_lossy()).expect("the CSV opens");
    opened
        .protocol
        .save_to(&one_step_dir)
        .expect("it saves beside the CSV");
    let store = Store::current();
    store.revoke(&one_step_dir).unwrap();
    assert!(!store.is_trusted(&one_step_dir), "made before trust");

    let old_own = brightfield_shell::starts::datasets_dir()
        .join("protocols")
        .join(brightfield_shell::own_files::OWN_DIR);
    let folder = input("before-trust-own");
    for name in ["a.csv", "b.csv"] {
        std::fs::copy(measures_csv(), folder.join(name)).unwrap();
    }
    let own =
        brightfield_shell::own_files::create_in(&old_own, &folder).expect("an own-files Protocol");
    // The model dovetail writes, which an own-files Protocol of several sources holds.
    std::fs::write(own.dir.join(brightfield_shell::discovery::MODEL_FILE), "").unwrap();
    store.revoke(&own.dir).unwrap();
    assert!(!store.is_trusted(&own.dir));

    let foreign = input("before-trust-foreign").join("foreign_recent");
    shipped_protocol(&foreign, "foreign_recent");

    let mut layout = brightfield_shell::startup::default_layout();
    for dir in [&one_step_dir, &foreign] {
        let id = dir.join("arcform.yaml").to_string_lossy().into_owned();
        layout.remember(brightfield_workbench::Recent {
            id,
            name: "recent".to_string(),
            run: Default::default(),
            grid_sort: Default::default(),
            opened_at: 1,
        });
    }
    let mut app = MeridianApp::headless_with_layout(Boot::empty(), layout, Mode::Light)
        .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))));
    assert!(
        app.record_older_protocols_once(),
        "the first launch records them"
    );
    assert!(
        store.is_trusted(&one_step_dir),
        "the one-step Protocol in Recents"
    );
    assert!(
        store.is_trusted(&own.dir),
        "the own-files Protocol in Application Support"
    );
    assert!(
        !store.is_trusted(&foreign),
        "a foreign folder in Recents is not"
    );

    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_queue().push(OpenRequest::Path(foreign.clone()));
    frame(&mut app, &ctx);
    assert!(app.restricted().is_some(), "{}", said(&app));
    app.open_queue()
        .push(OpenRequest::Path(one_step_dir.join("arcform.yaml")));
    frame(&mut app, &ctx);
    frame(&mut app, &ctx);
    assert!(app.restricted().is_none(), "{}", said(&app));

    // A later launch records nothing more, though Recents holds another such Protocol.
    let later_dir = input("before-trust-later");
    let later_csv = later_dir.join("later.csv");
    std::fs::copy(measures_csv(), &later_csv).unwrap();
    let opened = brightfield_shell::data_file::open(&later_csv.to_string_lossy()).unwrap();
    opened.protocol.save_to(&later_dir).unwrap();
    store.revoke(&later_dir).unwrap();
    let mut layout = brightfield_shell::startup::default_layout();
    let id = later_dir
        .join("arcform.yaml")
        .to_string_lossy()
        .into_owned();
    layout.remember(brightfield_workbench::Recent {
        id,
        name: "later".to_string(),
        run: Default::default(),
        grid_sort: Default::default(),
        opened_at: 2,
    });
    let mut later = MeridianApp::headless_with_layout(Boot::empty(), layout, Mode::Light);
    assert!(!later.record_older_protocols_once(), "recorded once only");
    assert!(
        !store.is_trusted(&later_dir),
        "added to Recents later, it is not swept in"
    );
}

#[test]
fn the_first_trust_aware_launch_records_older_protocols_once() {
    let dir = input("once-store");
    let store = Store::at(&dir.join("config").join("trust.json"));
    let a = dir.join("a");
    let b = dir.join("b");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    assert!(store.record_older_once(std::slice::from_ref(&a)).unwrap());
    assert!(store.is_trusted(&a));
    assert!(!store.record_older_once(std::slice::from_ref(&b)).unwrap());
    assert!(!store.is_trusted(&b), "a later sweep records nothing");
    // And the store keeps that across a restart, being a file.
    let reopened = Store::at(&dir.join("config").join("trust.json"));
    assert!(reopened.is_trusted(&a) && !reopened.is_trusted(&b));
    assert!(!reopened
        .record_older_once(std::slice::from_ref(&b))
        .unwrap());
}

#[test]
fn a_brightfield_made_protocol_moved_in_finder_stays_trusted() {
    let folder = input("moving");
    for name in ["a.csv", "b.csv"] {
        std::fs::copy(measures_csv(), folder.join(name)).unwrap();
    }
    let parent = input("moving-made");
    let made = brightfield_shell::own_files::create_in(&parent, &folder).expect("a Protocol");
    let moved_to = input("moving-elsewhere").join("moved");
    std::fs::rename(&made.dir, &moved_to).expect("moved as the Finder moves it");
    let store = Store::current();
    assert!(
        store.is_trusted(&moved_to),
        "it keeps its trust where it is now"
    );

    // And a folder made where it used to be is not the one that was trusted.
    std::fs::create_dir_all(&made.dir).unwrap();
    std::fs::write(made.dir.join("arcform.yaml"), manifest("impostor")).unwrap();
    assert!(!store.is_trusted(&made.dir), "a new folder at the old path");

    let mut app = app();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_queue().push(OpenRequest::Path(moved_to.clone()));
    frame(&mut app, &ctx);
    assert!(app.restricted().is_none(), "{}", said(&app));
}

#[test]
fn an_archive_reopened_from_recents_or_the_door_stays_restricted() {
    let dir = input("reopened");
    shipped_protocol(&dir.join("src"), "reopened");
    let zip = dir.join("reopened.zip");
    zip_folder(&dir.join("src"), &zip, "reopened");
    let mut app = app();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_queue().push(OpenRequest::Path(zip));
    until(&mut app, &ctx, "the archive opens restricted", |a| {
        a.restricted().is_some()
    });
    let unpacked = app
        .restricted()
        .map(|r| r.dir.clone())
        .unwrap_or_else(|| panic!("restricted: {}", said(&app)));

    // Reopened as a Recents or tree row reopens it, by its manifest, in a window of its own.
    let mut again = self::app();
    frame(&mut again, &ctx);
    again.open_protocol_path(&ctx, &unpacked.join("arcform.yaml").to_string_lossy());
    frame(&mut again, &ctx);
    let restricted = again
        .restricted()
        .unwrap_or_else(|| panic!("still restricted: {}", said(&again)));
    assert_eq!(
        restricted.origin, "the archive reopened.zip",
        "and it still names where it came from"
    );
    assert!(!again.run_protocol(&ctx));
    assert_eq!(run_records(&unpacked), 0);
}

#[test]
fn an_archive_carrying_a_made_by_brightfield_marker_or_the_one_step_layout_stays_restricted() {
    let dir = input("disguised");
    let csv = std::fs::read(measures_csv()).unwrap();
    // An empty own-files Protocol's layout, with the marker New Protocol writes.
    let empty = dir.join("empty_shape.zip");
    zip_of(
        &empty,
        &[
            ("empty_shape/arcform.yaml", &manifest("empty_shape")),
            (
                "empty_shape/.sources.json",
                br#"{"tables": [], "skipped": []}"#,
            ),
            ("empty_shape/.untitled", b"empty_shape\n"),
            ("empty_shape/models/.keep", b""),
        ],
    );
    // A one-step Protocol's layout: a load of the CSV beside the manifest.
    let source = input("disguised-one-step");
    let beside = source.join("one_step_shape.csv");
    std::fs::write(&beside, &csv).unwrap();
    let opened = brightfield_shell::data_file::open(&beside.to_string_lossy()).unwrap();
    opened.protocol.save_to(&source).unwrap();
    let one_step = dir.join("one_step_shape.zip");
    zip_folder(&source, &one_step, "one_step_shape");

    for zip in [empty, one_step] {
        let mut app = app();
        let ctx = egui::Context::default();
        frame(&mut app, &ctx);
        app.open_queue().push(OpenRequest::Path(zip.clone()));
        until(
            &mut app,
            &ctx,
            &format!("{} opens restricted", zip.display()),
            |a| a.restricted().is_some(),
        );
    }
}

#[test]
fn a_protocol_new_protocol_made_outside_the_protocols_folder_is_trusted() {
    let elsewhere = input("new-elsewhere");
    let made = brightfield_shell::own_files::create_empty(&elsewhere).expect("New Protocol");
    assert!(!made.dir.starts_with(protocols()));
    assert!(Store::current().is_trusted(&made.dir));
    let mut app = app();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_queue().push(OpenRequest::Path(made.dir.clone()));
    frame(&mut app, &ctx);
    assert!(app.restricted().is_none(), "{}", said(&app));
    assert_eq!(app.empty_protocol().map(|p| p.dir.clone()), Some(made.dir));
}

#[test]
fn rename_relocate_and_the_preferences_move_repoint_trust_records() {
    let folder = input("repoint-sources");
    // After `input`, which points the config folder at the scratch one.
    let store = Store::current();
    std::fs::copy(measures_csv(), folder.join("a.csv")).unwrap();
    let parent = input("repoint-made");
    let made = brightfield_shell::own_files::create_empty(&parent).expect("a Protocol");

    let renamed = brightfield_shell::rename::rename(&made.dir, "renamed").expect("renamed");
    assert!(store.is_trusted(&renamed), "after a rename");
    let elsewhere = input("repoint-elsewhere");
    let relocated = brightfield_shell::rename::relocate(&renamed, &elsewhere).expect("relocated");
    assert!(store.is_trusted(&relocated), "after Location moves it");

    // The Preferences move, from one Protocols folder to another.
    let from = input("repoint-from");
    let to = input("repoint-to");
    let in_from = brightfield_shell::own_files::create_empty(&from).expect("a Protocol");
    let report = brightfield_shell::protocols_dir::move_all(&from, &to);
    assert!(report.failed.is_none(), "{}", report.said());
    let (_, moved) = report
        .moved
        .iter()
        .find(|(was, _)| {
            was.canonicalize().ok() == in_from.dir.canonicalize().ok() || *was == in_from.dir
        })
        .cloned()
        .unwrap_or_else(|| panic!("it moved: {:?}", report.moved));
    assert!(store.is_trusted(&moved), "after the Preferences move");

    // A Protocol trusted only through a folder above it keeps its trust when moved out from
    // under that folder, since the move was asked for.
    let group = input("repoint-group");
    let beneath = group.join("beneath");
    shipped_protocol(&beneath, "beneath");
    store.trust_folder(&group).unwrap();
    assert!(store.is_trusted(&beneath));
    let outside = input("repoint-outside");
    let moved_out = brightfield_shell::rename::relocate(&beneath, &outside).expect("moved out");
    assert!(
        store.is_trusted(&moved_out),
        "its trust is recorded on itself as it moves"
    );
    store.revoke(&group).unwrap();
    assert!(store.is_trusted(&moved_out));

    // One that was not trusted is not made so by a move.
    let stranger = input("repoint-stranger").join("stranger");
    shipped_protocol(&stranger, "stranger");
    let moved_stranger =
        brightfield_shell::rename::relocate(&stranger, &input("repoint-stranger-to")).unwrap();
    assert!(!store.is_trusted(&moved_stranger));
}

#[test]
fn trusting_a_folder_trusts_protocols_beneath_it_including_later_ones() {
    let group = input("trusted-group");
    let first = group.join("first");
    shipped_protocol(&first, "first");
    let mut app = app();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_queue().push(OpenRequest::Path(first.clone()));
    frame(&mut app, &ctx);
    let offered = app
        .restricted()
        .map(|r| r.folders_above())
        .unwrap_or_else(|| panic!("restricted: {}", said(&app)));
    assert_eq!(
        offered.first(),
        Some(&group),
        "the band offers its folder first"
    );
    assert!(app.trust_restricted(&ctx, TrustScope::Folder(group.clone())));
    frame(&mut app, &ctx);
    assert!(app.restricted().is_none(), "{}", said(&app));
    assert!(Store::current().folders().contains(&group));

    // An archive unpacked into the folder later arrives trusted.
    let dir = input("trusted-group-archive");
    shipped_protocol(&dir.join("src"), "later");
    let zip = dir.join("later.zip");
    zip_folder(&dir.join("src"), &zip, "later");
    let later = protocol_archive::unpack(&zip, &group).expect("it unpacks");
    assert!(Store::current().is_trusted(&later));
    let mut again = self::app();
    frame(&mut again, &ctx);
    again.open_queue().push(OpenRequest::Path(later));
    frame(&mut again, &ctx);
    assert!(again.restricted().is_none(), "{}", said(&again));
}

#[test]
fn removing_a_trusted_folder_restricts_what_it_covered() {
    let group = input("removed-group");
    let beneath = group.join("deep").join("beneath");
    shipped_protocol(&beneath, "beneath");
    let store = Store::current();
    store.trust_folder(&group).unwrap();
    assert!(store.is_trusted(&beneath));

    let mut app = app();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.untrust_folder(&ctx, &group);
    assert!(!store.folders().contains(&group));
    assert!(!store.is_trusted(&beneath));
    app.open_queue().push(OpenRequest::Path(beneath.clone()));
    frame(&mut app, &ctx);
    assert!(app.restricted().is_some(), "{}", said(&app));
}

/// **Revoking the open Protocol's own trust opens it again restricted**, and the next open stays
/// restricted; a Protocol a folder above it trusts stays trusted, open and unrestricted.
#[test]
fn untrusting_the_open_protocol_restricts_it_and_leaves_folder_trust_alone() {
    let made = brightfield_shell::own_files::create_empty(&input("untrust-own")).expect("made");
    // After `input`, which points the config folder at the scratch one.
    let store = Store::current();
    assert!(
        store.is_trusted(&made.dir),
        "Brightfield trusts what it makes"
    );

    let mut app = app();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_queue().push(OpenRequest::Path(made.dir.clone()));
    frame(&mut app, &ctx);
    assert!(app.restricted().is_none(), "{}", said(&app));
    assert!(app.open_protocol_dir().is_some(), "{}", said(&app));

    assert!(app.untrust_open_protocol(&ctx));
    frame(&mut app, &ctx);
    assert!(!store.is_trusted(&made.dir));
    assert!(
        app.restricted().is_some_and(|r| r.dir == made.dir),
        "it opened again restricted: {}",
        said(&app)
    );
    // Over a restricted Protocol there is nothing left to take away.
    assert!(!app.untrust_open_protocol(&ctx));

    let mut again = self::app();
    frame(&mut again, &ctx);
    again.open_queue().push(OpenRequest::Path(made.dir.clone()));
    frame(&mut again, &ctx);
    assert!(again.restricted().is_some(), "{}", said(&again));

    // One trusted from outside, drawn as its panels, is untrusted the same way.
    let shipped = input("untrust-shipped").join("shipped");
    shipped_protocol(&shipped, "shipped");
    store.trust(&shipped).unwrap();
    let mut drawn = self::app();
    frame(&mut drawn, &ctx);
    drawn.open_queue().push(OpenRequest::Path(shipped.clone()));
    frame(&mut drawn, &ctx);
    assert!(drawn.restricted().is_none(), "{}", said(&drawn));
    assert!(drawn.untrust_open_protocol(&ctx), "{}", said(&drawn));
    frame(&mut drawn, &ctx);
    assert!(!store.is_trusted(&shipped));
    assert!(drawn.restricted().is_some(), "{}", said(&drawn));

    // A Protocol a folder above it trusts keeps that trust when its own record goes.
    let group = input("untrust-group");
    let beneath = brightfield_shell::own_files::create_empty(&group).expect("made");
    store.trust_folder(&group).unwrap();
    let mut held = self::app();
    frame(&mut held, &ctx);
    held.open_queue()
        .push(OpenRequest::Path(beneath.dir.clone()));
    frame(&mut held, &ctx);
    assert!(held.restricted().is_none(), "{}", said(&held));
    let toasts = held.toasts().len();
    assert!(!held.untrust_open_protocol(&ctx));
    frame(&mut held, &ctx);
    assert!(store.is_trusted(&beneath.dir));
    assert!(held.restricted().is_none(), "{}", said(&held));
    assert!(
        held.toasts().len() > toasts,
        "the window says the folder above still trusts it"
    );
}

#[test]
fn restricted_drawing_reads_only_shipped_results() {
    let dir = input("bounded").join("bounded");
    shipped_protocol(&dir, "bounded");
    let secret = input("bounded-secret").join("secret.csv");
    std::fs::write(&secret, "flipper_mm,mass_g,species\n1,2,x\n").unwrap();
    // A view in the shipped database that reads a file outside the folder.
    {
        let conn = duckdb::Connection::open(dir.join("build/bounded.duckdb")).unwrap();
        conn.execute_batch(&format!(
            "CREATE VIEW leaked AS SELECT * FROM read_csv('{}')",
            secret.display()
        ))
        .unwrap();
    }
    let panel = measures_panel();
    std::fs::write(
        dir.join("panels/via_view.yaml"),
        panel.replace("from: measures", "from: leaked"),
    )
    .unwrap();
    // A panel that names the outside file as its own data.
    std::fs::write(
        dir.join("panels/via_file.yaml"),
        format!(
            "data:\n  outside: {{ file: {} }}\n{}",
            secret.display(),
            panel.replace("from: measures", "from: outside")
        ),
    )
    .unwrap();

    let panels = brightfield_shell::protocol_panels::load_shipped(
        &dir,
        brightfield_shell::panel_tiles::viewport(egui::vec2(480.0, 320.0)),
    )
    .expect("a table the snapshot refuses stops only the panels reading it");
    // The view's copy is refused as the snapshot is taken: its panel says so, and the others
    // draw.
    let tile = |file: &str| {
        panels
            .tiles
            .iter()
            .find(|t| t.file == Path::new(file))
            .unwrap_or_else(|| panic!("no tile for {file}"))
    };
    assert!(tile("panels/overview.yaml").outcome.is_ok());
    let problem = match &tile("panels/via_view.yaml").outcome {
        Err(problems) => problems
            .iter()
            .map(brightfield_shell::protocol_panels::PanelProblem::message)
            .collect::<Vec<_>>()
            .join("; "),
        Ok(_) => String::new(),
    };
    assert!(
        problem.contains("leaked") && problem.contains("disabled by configuration"),
        "the view's read of an outside file is refused: {problem}"
    );

    // Without the view, the shipped table draws and the outside file does not.
    std::fs::remove_file(dir.join("panels/via_view.yaml")).unwrap();
    let panels = brightfield_shell::protocol_panels::load_shipped(
        &dir,
        brightfield_shell::panel_tiles::viewport(egui::vec2(480.0, 320.0)),
    )
    .expect("it opens from its shipped results");
    let outcomes: Vec<(String, bool)> = panels
        .tiles
        .iter()
        .map(|t| (t.file.to_string_lossy().into_owned(), t.outcome.is_ok()))
        .collect();
    assert_eq!(
        outcomes,
        vec![
            ("panels/overview.yaml".to_string(), true),
            ("panels/via_file.yaml".to_string(), false),
        ]
    );
    let refused = match &panels.tiles[1].outcome {
        Err(problems) => format!("{problems:?}"),
        Ok(_) => String::new(),
    };
    assert!(
        refused.contains("disabled by configuration"),
        "the panel's own read of an outside file is refused: {refused}"
    );

    // The same Protocol trusted reads the file, so the refusal is the confinement's.
    let drawn = brightfield_shell::pipeline::compose_spec_str_in(
        &format!(
            "data:\n  outside: {{ file: {} }}\n{}",
            secret.display(),
            panel.replace("from: measures", "from: outside")
        ),
        Some(&dir),
        brightfield_spec::layout::Rect {
            x: 0.0,
            y: 0.0,
            width: 480.0,
            height: 320.0,
        },
        Mode::Light,
    );
    assert!(drawn.is_ok(), "{:?}", drawn.err());
    let confined = brightfield_shell::pipeline::compose_spec_str_confined(
        "data:\n  t: { file: https://meridian.online/t.parquet }\nplot:\n  - mark: dot\n    data: \
         { from: t }\n    x: a\n    y: b\n",
        Some(&dir),
        brightfield_spec::layout::Rect {
            x: 0.0,
            y: 0.0,
            width: 480.0,
            height: 320.0,
        },
        Mode::Light,
        &[dir.join("build")],
    );
    assert!(confined.is_err(), "a remote read is refused too");
}

/// A Protocol whose charts are in `charts/` opens restricted with them drawn on the canvas, and a
/// chart added to the folder while it is open is drawn too. One that carries no results opens on
/// its spine, as it has no picture to show.
#[test]
fn a_restricted_protocol_draws_its_charts_folder_and_follows_it() {
    let dir = input("charts-folder");
    let shipped = dir.join("shipped");
    shipped_protocol(&shipped, "charts_shipped");
    std::fs::rename(shipped.join("panels"), shipped.join("charts")).unwrap();
    let unrun = dir.join("unrun");
    shipped_protocol(&unrun, "charts_unrun");
    std::fs::rename(unrun.join("panels"), unrun.join("charts")).unwrap();
    std::fs::remove_dir_all(unrun.join("build")).unwrap();

    let mut app = app();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_queue().push(OpenRequest::Path(unrun));
    until(&mut app, &ctx, "the Protocol with no results opens", |a| {
        a.restricted().is_some()
    });
    assert!(app.panel_tiles().is_none(), "no tiles without results");

    let drawn = |a: &MeridianApp| -> Vec<(String, bool)> {
        a.panel_tiles()
            .map(|tiles| {
                tiles
                    .drawn()
                    .iter()
                    .map(|t| (t.file.to_string_lossy().into_owned(), t.drew))
                    .collect()
            })
            .unwrap_or_default()
    };
    app.open_queue().push(OpenRequest::Path(shipped.clone()));
    until(&mut app, &ctx, "the chart is drawn", |a| {
        drawn(a) == [("charts/overview.yaml".to_string(), true)]
    });
    assert!(app.restricted().is_some_and(|r| r.dir == shipped));

    std::fs::copy(
        shipped.join("charts/overview.yaml"),
        shipped.join("charts/second.yaml"),
    )
    .unwrap();
    until(&mut app, &ctx, "the added chart is drawn", |a| {
        drawn(a)
            == [
                ("charts/overview.yaml".to_string(), true),
                ("charts/second.yaml".to_string(), true),
            ]
    });
    assert!(app.panel_tiles().is_some_and(|t| t.is_confined()));
}

/// One table the snapshot cannot write to Parquet stops only the panels that read it, whether
/// the Protocol is drawn trusted or restricted. The table here has a name whose Parquet file name
/// is longer than a file system allows, so its write fails at the step a type Parquet cannot
/// hold fails at.
#[test]
fn a_table_parquet_cannot_hold_stops_only_its_own_panels() {
    use brightfield_shell::protocol_panels::{load, load_shipped, PanelProblem, ProtocolPanels};

    let dir = input("unwritable").join("unwritable");
    shipped_protocol(&dir, "unwritable");
    // Each `é` is two bytes, and each byte is three in the file name.
    let long = "é".repeat(100);
    {
        let conn = duckdb::Connection::open(dir.join("build/unwritable.duckdb")).unwrap();
        conn.execute_batch(&format!(
            "CREATE TABLE \"{long}\" AS SELECT * FROM measures"
        ))
        .unwrap();
    }
    std::fs::write(
        dir.join("panels/unwritable.yaml"),
        measures_panel().replace("from: measures", &format!("from: \"{long}\"")),
    )
    .unwrap();

    let viewport = brightfield_shell::panel_tiles::viewport(egui::vec2(480.0, 320.0));
    let check = |panels: &ProtocolPanels, how: &str| {
        let outcome = |file: &str| {
            &panels
                .tiles
                .iter()
                .find(|t| t.file == Path::new(file))
                .unwrap_or_else(|| panic!("no tile for {file}"))
                .outcome
        };
        assert!(
            outcome("panels/overview.yaml").is_ok(),
            "{how}: the panel over a table that wrote draws"
        );
        let Err(problems) = outcome("panels/unwritable.yaml") else {
            panic!("{how}: the panel over the unwritable table drew");
        };
        assert!(
            matches!(&problems[..], [PanelProblem::UnreadableTable { from, .. }] if *from == long),
            "{how}: {problems:?}"
        );
        assert!(
            problems[0].message().contains("Parquet"),
            "{how}: {}",
            problems[0].message()
        );
    };

    let mut trusted = load(&dir, viewport).unwrap_or_else(|p| panic!("{}", p.message()));
    check(&trusted, "trusted");
    // Composing again at another size keeps the table's problem rather than a missing file's.
    trusted.compose_tiles_at(viewport, Mode::Dark);
    check(&trusted, "trusted, composed again");
    let restricted = load_shipped(&dir, viewport).unwrap_or_else(|p| panic!("{}", p.message()));
    check(&restricted, "restricted");
}

/// A Protocol archive chosen on this Mac unpacks on a worker, as a link's archive does: frames
/// keep being drawn while it unpacks, with a banner naming it, and it opens restricted once the
/// worker answers. Another archive while it unpacks is refused saying which is unpacking, and an
/// archive the check refuses says why, titled for an archive.
#[test]
fn a_local_archive_unpacks_off_the_frame_and_opens_restricted() {
    let dir = input("off_frame");
    shipped_protocol(&dir.join("src"), "off_frame");
    let zip = dir.join("off_frame.zip");
    zip_folder(&dir.join("src"), &zip, "off_frame");
    let waiting = dir.join("waiting.zip");
    std::fs::copy(&zip, &waiting).unwrap();

    let gate = Arc::new(std::sync::Mutex::new(()));
    let held = gate.lock().unwrap();
    let mut app = app().unpacking_archives_after(Arc::clone(&gate));
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_queue().push(OpenRequest::Path(zip));
    // The unpack is held, and the window goes on drawing frames meanwhile.
    for _ in 0..5 {
        frame(&mut app, &ctx);
    }
    assert!(app.is_unpacking_archive(), "{}", said(&app));
    assert!(app.restricted().is_none(), "nothing opens before it lands");
    assert!(
        said(&app).contains("Unpacking off_frame.zip"),
        "a banner names what is unpacking: {}",
        said(&app)
    );

    app.open_queue().push(OpenRequest::Path(waiting));
    frame(&mut app, &ctx);
    assert!(
        said(&app).contains(brightfield_shell::window::ARCHIVE_NOTICE_TITLE)
            && said(&app).contains("still unpacking off_frame.zip"),
        "a second archive waits for the first: {}",
        said(&app)
    );

    drop(held);
    until(&mut app, &ctx, "the archive opens once it lands", |a| {
        a.restricted().is_some()
    });
    let restricted = app.restricted().cloned().unwrap();
    assert_eq!(restricted.dir, protocols().join("off_frame"));
    assert_eq!(restricted.origin, "the archive off_frame.zip");
    assert!(!app.is_unpacking_archive());
    assert!(
        !said(&app).contains("Unpacking"),
        "the banner is down: {}",
        said(&app)
    );

    // An archive the check refuses says why once the worker answers, and opens nothing.
    let refused = dir.join("climbs.zip");
    zip_of(
        &refused,
        &[
            ("climbs/arcform.yaml", &manifest("climbs")),
            ("climbs/../../escaped.txt", b"out"),
        ],
    );
    app.open_queue().push(OpenRequest::Path(refused));
    until(&mut app, &ctx, "the refused archive answers", |a| {
        !a.is_unpacking_archive()
            && a.notifications().iter().any(|n| {
                n.title == brightfield_shell::window::ARCHIVE_NOTICE_TITLE
                    && n.body
                        .as_deref()
                        .is_some_and(|b| b.contains("Nothing was unpacked"))
            })
    });
    assert!(!protocols().join("climbs").exists(), "nothing is written");
    assert_eq!(
        app.restricted().map(|r| r.dir.clone()),
        Some(protocols().join("off_frame")),
        "the open Protocol stays"
    );
}

/// An archive handed over with other files, over a draft, says the others were not opened only
/// once its Protocol has: keeping editing at the close question opens nothing and says nothing of
/// them, and closing without saving opens it and says so.
#[test]
fn an_archive_among_files_over_a_draft_says_the_rest_only_once_it_opens() {
    let dir = input("among-draft");
    shipped_protocol(&dir.join("held"), "among_held");
    shipped_protocol(&dir.join("src"), "among_draft");
    let zip = dir.join("among_draft.zip");
    zip_folder(&dir.join("src"), &zip, "among_draft");
    let csv = dir.join("beside.csv");
    std::fs::copy(measures_csv(), &csv).unwrap();
    let only = |a: &MeridianApp| {
        a.notifications()
            .iter()
            .any(|n| n.title == "Only the Protocol was opened")
    };

    let mut app = app();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_queue().push(OpenRequest::Path(dir.join("held")));
    until(&mut app, &ctx, "the held Protocol opens", |a| {
        a.restricted().is_some()
    });
    app.chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("mass_g > 4000".to_owned()),
            order: None,
        });
    frame(&mut app, &ctx);
    assert!(app.has_unsaved_work(), "a draft is held");

    app.open_queue()
        .push(OpenRequest::Paths(vec![csv.clone(), zip.clone()]));
    until(&mut app, &ctx, "the unpacked archive asks first", |a| {
        a.close_question().is_some()
    });
    assert!(
        !only(&app),
        "nothing is said before it opens: {}",
        said(&app)
    );
    app.answer_close_question(&ctx, CloseAnswer::KeepEditing);
    frame(&mut app, &ctx);
    assert!(!only(&app), "kept editing, nothing opened: {}", said(&app));
    assert_eq!(
        app.restricted().map(|r| r.dir.clone()),
        Some(dir.join("held")),
        "the held Protocol stays"
    );

    app.open_queue().push(OpenRequest::Paths(vec![csv, zip]));
    until(&mut app, &ctx, "the unpacked archive asks again", |a| {
        a.close_question().is_some()
    });
    // A restricted Protocol has nowhere to keep the draft as a version, so the question says so,
    // and the same answer again goes with nothing kept.
    app.answer_close_question(&ctx, CloseAnswer::CloseWithoutSaving);
    app.answer_close_question(&ctx, CloseAnswer::CloseWithoutSaving);
    until(&mut app, &ctx, "the archive's Protocol opens", |a| {
        a.restricted()
            .is_some_and(|r| r.dir.starts_with(protocols()) && r.dir != dir.join("held"))
    });
    assert!(only(&app), "now it says the rest: {}", said(&app));
}

/// A window holding a restricted Protocol with a draft, so every open asks the close question.
fn over_a_draft(dir: &Path) -> (MeridianApp, egui::Context) {
    let mut app = app();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_queue().push(OpenRequest::Path(dir.to_path_buf()));
    until(&mut app, &ctx, "the held Protocol opens", |a| {
        a.restricted().is_some()
    });
    app.chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("mass_g > 4000".to_owned()),
            order: None,
        });
    frame(&mut app, &ctx);
    assert!(app.has_unsaved_work(), "a draft is held");
    (app, ctx)
}

/// An archive handed over while the close question is up waits behind it, as any open does, so
/// a quit answered there would start no unpack; once the question is answered it unpacks.
#[test]
fn an_archive_handed_over_during_the_close_question_waits_behind_it() {
    let dir = input("behind-question");
    shipped_protocol(&dir.join("held"), "behind_held");
    shipped_protocol(&dir.join("src"), "behind_question");
    let zip = dir.join("behind_question.zip");
    zip_folder(&dir.join("src"), &zip, "behind_question");
    let (mut app, ctx) = over_a_draft(&dir.join("held"));

    app.leave(&ctx, Leaving::Home);
    assert!(app.close_question().is_some(), "{}", said(&app));
    app.open_queue().push(OpenRequest::Path(zip));
    for _ in 0..3 {
        frame(&mut app, &ctx);
    }
    assert!(
        !app.is_unpacking_archive(),
        "nothing unpacks behind the question"
    );
    assert!(!protocols().join("behind_question").exists());

    app.answer_close_question(&ctx, CloseAnswer::KeepEditing);
    until(&mut app, &ctx, "the held archive unpacks and asks", |a| {
        protocols().join("behind_question").exists() && a.close_question().is_some()
    });
}

/// An archive's open, among other files, that another way out replaces at the close question
/// says nothing of those files when its folder is later opened by itself.
#[test]
fn an_archive_open_replaced_by_another_way_out_says_nothing_later() {
    let dir = input("replaced-open");
    shipped_protocol(&dir.join("held"), "replaced_held");
    shipped_protocol(&dir.join("src"), "replaced_open");
    let zip = dir.join("replaced_open.zip");
    zip_folder(&dir.join("src"), &zip, "replaced_open");
    let csv = dir.join("beside.csv");
    std::fs::copy(measures_csv(), &csv).unwrap();
    let unpacked = protocols().join("replaced_open");
    let only = |a: &MeridianApp| {
        a.notifications()
            .iter()
            .any(|n| n.title == "Only the Protocol was opened")
    };
    let (mut app, ctx) = over_a_draft(&dir.join("held"));

    app.open_queue().push(OpenRequest::Paths(vec![csv, zip]));
    until(&mut app, &ctx, "the unpacked archive asks first", |a| {
        a.close_question().is_some()
    });
    app.leave(&ctx, Leaving::Home);
    app.answer_close_question(&ctx, CloseAnswer::KeepEditing);
    frame(&mut app, &ctx);

    app.open_queue().push(OpenRequest::Path(unpacked.clone()));
    until(&mut app, &ctx, "its folder asks first", |a| {
        a.close_question().is_some()
    });
    app.answer_close_question(&ctx, CloseAnswer::CloseWithoutSaving);
    app.answer_close_question(&ctx, CloseAnswer::CloseWithoutSaving);
    until(&mut app, &ctx, "its folder opens by itself", |a| {
        a.restricted().is_some_and(|r| r.dir == unpacked)
    });
    assert!(
        !only(&app),
        "nothing is said of the earlier files: {}",
        said(&app)
    );
}

/// The hidden folders an unpack the app quit under left behind are removed at the next launch,
/// and nothing else in the Protocols folder is.
#[test]
fn a_launch_sweeps_the_staging_an_interrupted_unpack_left() {
    let into = input("sweep-into");
    std::fs::create_dir_all(into.join(".unpacking-abc123/data")).unwrap();
    std::fs::write(into.join(".unpacking-abc123/arcform.yaml"), "name: x\n").unwrap();
    std::fs::create_dir_all(into.join("kept")).unwrap();
    std::fs::create_dir_all(into.join(".hidden_other")).unwrap();
    assert_eq!(protocol_archive::sweep_staging(&into), 1);
    assert_eq!(folders_in(&into), vec![".hidden_other", "kept"]);
}

/// An edit made while an archive unpacks is asked about once the archive lands, with one close
/// question, and the archive's Protocol opens once it is answered.
#[test]
fn an_edit_made_while_an_archive_unpacks_is_asked_about_once_it_lands() {
    let dir = input("edit-during");
    shipped_protocol(&dir.join("held"), "during_held");
    shipped_protocol(&dir.join("src"), "edit_during");
    let zip = dir.join("edit_during.zip");
    zip_folder(&dir.join("src"), &zip, "edit_during");

    let gate = Arc::new(std::sync::Mutex::new(()));
    let held = gate.lock().unwrap();
    let mut app = app().unpacking_archives_after(Arc::clone(&gate));
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_queue().push(OpenRequest::Path(dir.join("held")));
    until(&mut app, &ctx, "the held Protocol opens", |a| {
        a.restricted().is_some()
    });
    app.open_queue().push(OpenRequest::Path(zip));
    frame(&mut app, &ctx);
    assert!(app.is_unpacking_archive(), "{}", said(&app));
    assert!(app.close_question().is_none(), "nothing is asked yet");

    app.chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("mass_g > 4000".to_owned()),
            order: None,
        });
    frame(&mut app, &ctx);
    assert!(app.has_unsaved_work(), "an edit made while it unpacks");
    drop(held);
    until(
        &mut app,
        &ctx,
        "the landed archive asks about the edit",
        |a| a.close_question().is_some(),
    );

    app.answer_close_question(&ctx, CloseAnswer::CloseWithoutSaving);
    app.answer_close_question(&ctx, CloseAnswer::CloseWithoutSaving);
    until(&mut app, &ctx, "the archive's Protocol opens", |a| {
        a.restricted()
            .is_some_and(|r| r.dir == protocols().join("edit_during"))
    });
    frame(&mut app, &ctx);
    assert!(app.close_question().is_none(), "asked once: {}", said(&app));
}

#[test]
fn a_good_archive_unpacks_and_draws() {
    let dir = input("good");
    shipped_protocol(&dir.join("src"), "good_link");
    let zip = dir.join("good_link.zip");
    zip_folder(&dir.join("src"), &zip, "good_link");
    let server = Server::serve(vec![(
        "/protocols/good_link.zip",
        Answer::Body(std::fs::read(&zip).unwrap()),
    )]);

    let mut app = app().fetching_archives_with(this_mac_or_site);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_queue().push(OpenRequest::Link(format!(
        "brightfield://open?url={}",
        server.url("/protocols/good_link.zip")
    )));
    frame(&mut app, &ctx);
    assert!(
        app.is_downloading() || app.restricted().is_some(),
        "{}",
        said(&app)
    );
    until(&mut app, &ctx, "the archive opens", |a| {
        a.restricted().is_some()
    });
    let restricted = app.restricted().cloned().unwrap();
    assert_eq!(restricted.dir, protocols().join("good_link"));
    assert_eq!(restricted.origin, "127.0.0.1", "the band names the host");
    assert!(restricted.said().contains("127.0.0.1"));
    assert_eq!(
        tile_outcomes(&app),
        vec![Ok(())],
        "its shipped results draw"
    );
    assert!(server.hits() >= 1);
    assert!(
        !said(&app).contains("Downloading"),
        "the download's banner is down: {}",
        said(&app)
    );

    // A link the window refuses says why, titled for a link, and fetches nothing.
    let before = server.hits();
    app.open_queue().push(OpenRequest::Link(
        "brightfield://open?url=https://evil.example/x.zip".to_string(),
    ));
    frame(&mut app, &ctx);
    assert!(
        said(&app).contains(brightfield_shell::window::LINK_NOTICE_TITLE)
            && said(&app).contains("evil.example is not meridian.online"),
        "{}",
        said(&app)
    );
    assert_eq!(server.hits(), before);
    let mut buf = Vec::new();
    let _ = std::fs::File::open(&zip).map(|mut f| f.read_to_end(&mut buf));
    assert!(!buf.is_empty());
}

#[test]
fn a_download_that_stalls_ends_with_a_sentence() {
    // Headers, then silence on an open connection.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind a loopback port");
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                if line == "\r\n" {
                    break;
                }
                line.clear();
            }
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\nConnection: close\r\n\r\nPK",
            );
            let _ = stream.flush();
            std::thread::sleep(Duration::from_secs(30));
        }
    });
    let into = input("stalled-into");
    let address = url::Url::parse(&format!("http://127.0.0.1:{port}/stalled.zip")).unwrap();
    let mut download = protocol_archive::Download::begin_within(
        address,
        this_mac_or_site,
        into.clone(),
        Duration::from_secs(1),
        || {},
    );
    let started = Instant::now();
    let refused = wait_for(&mut download).expect_err("a stalled download ends");
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "it ends after the silence, not the server's sleep"
    );
    assert!(refused.contains("could not download"), "{refused}");
    assert!(folders_in(&into).is_empty());
}

#[test]
fn trust_over_a_draft_asks_the_close_question_first() {
    let dir = input("trust-draft").join("trust_draft");
    shipped_protocol(&dir, "trust_draft");
    let mut app = app();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_queue().push(OpenRequest::Path(dir.clone()));
    frame(&mut app, &ctx);
    assert!(app.restricted().is_some(), "{}", said(&app));
    app.chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("mass_g > 4000".to_owned()),
            order: None,
        });
    frame(&mut app, &ctx);
    assert!(app.has_unsaved_work(), "a draft is held");

    assert!(app.trust_restricted(&ctx, TrustScope::Protocol));
    frame(&mut app, &ctx);
    assert!(
        app.close_question().is_some(),
        "the reopen asks about the draft first: {}",
        said(&app)
    );
    assert!(app.has_unsaved_work(), "and nothing was dropped unasked");
    assert!(Store::current().is_trusted(&dir), "the trust is recorded");
}

/// An archive of a Protocol made with a newer arc, with a step whose operator this Brightfield does
/// not know, unpacks, and its folder is held back for that step, as a folder opened from disk is;
/// a step that is two kinds at once is still refused in arc's words.
#[test]
fn an_archive_with_an_operator_this_brightfield_does_not_know_unpacks() {
    let dir = input("unknown-operator");
    let into = input("unknown-operator-into");
    let zip = dir.join("newer.zip");
    zip_of(
        &zip,
        &[
            (
                "newer/arcform.yaml",
                b"name: newer\nengine: duckdb\nsteps:\n  - name: places\n    sql: sql/places.sql\n  - name: geocode_places\n    op: geocode@1\n    with:\n      table: places\n",
            ),
            (
                "newer/sql/places.sql",
                b"CREATE TABLE places AS SELECT 'Hobart' AS city;\n",
            ),
        ],
    );
    let unpacked = protocol_archive::unpack(&zip, &into).expect("it unpacks");
    let held = brightfield_shell::beyond_edition::of_folder(
        &unpacked,
        brightfield_shell::edition::current(),
    )
    .expect("it is held for the step");
    assert_eq!(held.step, "geocode_places");
    assert!(held.wants_newer());

    let both = dir.join("both.zip");
    zip_of(
        &both,
        &[(
            "both/arcform.yaml",
            b"name: both\nengine: duckdb\nsteps:\n  - name: a\n    op: geocode@1\n    command: echo\n",
        )],
    );
    let refused = protocol_archive::unpack(&both, &into).expect_err("it is refused");
    assert!(refused.contains("not a Protocol arc reads"), "{refused}");
}

fn run_sized(
    app: &mut MeridianApp,
    ctx: &egui::Context,
    width: f32,
    events: Vec<egui::Event>,
) -> Vec<brightfield_shell::text_ink::DrawnText> {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(width, 900.0),
        )),
        events,
        ..Default::default()
    };
    let mut texts = Vec::new();
    let _ = ctx.run_ui(raw, |ui| {
        app.draw(ui);
        texts = brightfield_shell::text_ink::frame_text(ui.ctx());
    });
    texts
}

fn click_sized(app: &mut MeridianApp, ctx: &egui::Context, width: f32, pos: egui::Pos2) {
    run_sized(app, ctx, width, vec![egui::Event::PointerMoved(pos)]);
    run_sized(
        app,
        ctx,
        width,
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    run_sized(
        app,
        ctx,
        width,
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    run_sized(app, ctx, width, Vec::new());
}

fn text_rect(texts: &[brightfield_shell::text_ink::DrawnText], label: &str) -> egui::Rect {
    texts
        .iter()
        .find(|t| t.text == label)
        .unwrap_or_else(|| {
            let seen: Vec<&str> = texts.iter().map(|t| t.text.as_str()).collect();
            panic!("did not draw {label:?}; drew {seen:?}");
        })
        .visible
}

#[test]
fn restricted_banner_stays_clear_of_chrome_and_trusts_via_popover() {
    use brightfield_shell::window::RESTRICTED_TITLE;
    use brightfield_workbench::arrangement;

    // 1. At 1440x900, the inline restricted banner sits inside the canvas, clear of the title
    // band (Run), ribbon band, and inspector rail, and clicking "Trust this Protocol" trusts it.
    let single = input("notify-trust-single").join("single");
    shipped_protocol(&single, "single");
    let mut app = app();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx);
    app.open_queue().push(OpenRequest::Path(single.clone()));
    let texts = run_sized(&mut app, &ctx, 1440.0, Vec::new());
    assert!(app.restricted().is_some(), "{}", said(&app));
    let title_rect = text_rect(&texts, RESTRICTED_TITLE);
    let trust_btn = text_rect(&texts, "Trust this Protocol");
    let canvas_rect = app
        .drawn_regions()
        .iter()
        .find(|(id, _)| *id == arrangement::CANVAS)
        .map(|(_, r)| *r)
        .expect("canvas region drew");
    assert!(
        canvas_rect.contains_rect(title_rect) && canvas_rect.contains_rect(trust_btn),
        "restricted banner ({title_rect:?}, {trust_btn:?}) must lie inside canvas {canvas_rect:?}"
    );
    for chrome_id in [
        arrangement::TITLE_BAND,
        arrangement::RIBBON_BAND,
        arrangement::INSPECTOR_RAIL,
    ] {
        if let Some((_, rect)) = app.drawn_regions().iter().find(|(id, _)| *id == chrome_id) {
            assert!(
                !rect.intersects(title_rect) && !rect.intersects(trust_btn),
                "restricted banner overlaps chrome region {chrome_id:?} ({rect:?})"
            );
        }
    }
    click_sized(&mut app, &ctx, 1440.0, trust_btn.center());
    frame(&mut app, &ctx);
    assert!(
        app.restricted().is_none(),
        "clicking Trust this Protocol trusted and reopened: {}",
        said(&app)
    );
    assert!(Store::current().is_trusted(&single));

    // 2. Clicking "Trust a folder above it" opens a Popover menu with distinct full/home-relative
    // paths (even when two ancestors share a basename), tracks window resizes to the button's
    // live rect, and clicking the inner folder trusts only that folder (not the outer sibling).
    let outer_work = input("notify-trust-folder").join("work");
    let sibling = outer_work.join("sibling_proto");
    shipped_protocol(&sibling, "sibling_proto");
    let inner_work = outer_work.join("sub").join("work");
    let nested = inner_work.join("nested_proto");
    shipped_protocol(&nested, "nested_proto");
    let mut app2 = self::app();
    let ctx2 = egui::Context::default();
    frame(&mut app2, &ctx2);
    app2.open_queue().push(OpenRequest::Path(nested.clone()));
    let texts2 = run_sized(&mut app2, &ctx2, 1440.0, Vec::new());
    let folders_above = app2
        .restricted()
        .expect("nested Protocol opens restricted")
        .folders_above();
    let expected_inner = folders_above
        .iter()
        .find(|p| p.ends_with("work/sub/work"))
        .expect("nested Protocol lists inner work ancestor")
        .clone();
    let expected_outer = folders_above
        .iter()
        .find(|p| p.ends_with("notify-trust-folder/work"))
        .expect("nested Protocol lists outer work ancestor")
        .clone();
    let label_for = |path: &std::path::Path| -> String {
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            if let Ok(rel) = path.strip_prefix(&home) {
                return format!("~/{}", rel.display());
            }
        }
        path.display().to_string()
    };
    let folder_btn = text_rect(&texts2, "Trust a folder above it");
    click_sized(&mut app2, &ctx2, 1440.0, folder_btn.center());
    // Settle a frame so Popover finishes its sizing pass, then resize to verify live anchoring.
    let _ = run_sized(&mut app2, &ctx2, 1440.0, Vec::new());
    let resized_texts = run_sized(&mut app2, &ctx2, 1200.0, Vec::new());
    let inner_label = label_for(&expected_inner);
    let outer_label = label_for(&expected_outer);
    assert_ne!(
        inner_label, outer_label,
        "ancestors sharing a basename must render with distinct path labels"
    );
    let _ = text_rect(&resized_texts, &outer_label);
    let item_rect = text_rect(&resized_texts, &inner_label);
    click_sized(&mut app2, &ctx2, 1200.0, item_rect.center());
    let _ = run_sized(&mut app2, &ctx2, 1200.0, Vec::new());
    assert!(
        app2.restricted().is_none(),
        "clicking a folder in the popover trusted and reopened: {}",
        said(&app2)
    );
    assert!(
        Store::current().is_trusted(&nested),
        "trusting the inner parent folder trusts the nested Protocol"
    );
    assert!(
        !Store::current().is_trusted(&sibling),
        "trusting the inner work folder left the existing outer sibling Protocol untrusted"
    );
    let trusted_folders = Store::current().folders();
    assert!(
        trusted_folders.contains(&expected_inner),
        "trusted folders should include inner ancestor {expected_inner:?}: {trusted_folders:?}"
    );
    assert!(
        !trusted_folders.contains(&expected_outer),
        "trusted folders must not include outer ancestor {expected_outer:?}: {trusted_folders:?}"
    );
}

/// **Naming a Protocol by its `arcform.yaml` on the command line runs the same trust check as
/// naming its folder.** An unfamiliar Protocol opens restricted with the Trust band either way,
/// does not raise "The file's Protocol was opened", and opens unrestricted once trusted.
#[test]
fn a_protocol_named_by_its_manifest_on_the_command_line_opens_restricted_like_its_folder() {
    use brightfield_protocol::layout::Flow;
    use brightfield_shell::open_queue::OpenQueue;
    use brightfield_shell::startup::opening_boot;

    let dir = input("cli-manifest-trust").join("penguins_copy");
    shipped_protocol(&dir, "penguins_copy");
    let manifest = dir.join(arc::spec::MANIFEST_FILENAME);
    let dir_str = dir.to_string_lossy().into_owned();
    let manifest_str = manifest.to_string_lossy().into_owned();
    assert!(!Store::current().is_trusted(&dir));

    // 1. Naming the folder opens restricted with the Trust band.
    let folder_boot = opening_boot(Some(&dir_str), None, Flow::Vertical, None).expect("folder");
    let mut folder_app = MeridianApp::headless(folder_boot, Mode::Light)
        .opening_from(OpenQueue::default())
        .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))));
    let folder_ctx = egui::Context::default();
    let folder_texts = run_sized(&mut folder_app, &folder_ctx, 1440.0, Vec::new());
    let folder_restricted = folder_app
        .restricted()
        .expect("naming an untrusted Protocol folder on the command line opens restricted");
    assert_eq!(folder_restricted.dir, dir);
    let _ = text_rect(&folder_texts, "Trust this Protocol");
    assert!(
        !said(&folder_app).contains("The file's Protocol was opened"),
        "naming the folder does not raise the sibling-file banner: {}",
        said(&folder_app)
    );

    // 2. Naming arcform.yaml opens restricted with the same Trust band and no sibling-file banner.
    let manifest_boot =
        opening_boot(Some(&manifest_str), None, Flow::Vertical, None).expect("manifest");
    assert_eq!(
        manifest_boot.open_later.as_deref(),
        Some(manifest_str.as_str()),
        "a command-line arcform.yaml defers to open_later through the window's trust check"
    );
    let queue = OpenQueue::default();
    let mut manifest_app = MeridianApp::headless(manifest_boot, Mode::Light)
        .opening_from(queue.clone())
        .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))));
    let (queued_req, queued_how) = queue
        .pop_with_how()
        .expect("opening_from transfers the queued command-line manifest");
    assert_eq!(queued_req, OpenRequest::Path(manifest.clone()));
    assert_eq!(
        queued_how,
        brightfield_shell::telemetry::events::OpenHow::Cli,
        "opening_from must preserve OpenHow::Cli on command-line opens"
    );
    queue.push_with_how(queued_req, queued_how);
    let manifest_ctx = egui::Context::default();
    let manifest_texts = run_sized(&mut manifest_app, &manifest_ctx, 1440.0, Vec::new());
    let manifest_restricted = manifest_app
        .restricted()
        .expect("naming an untrusted arcform.yaml on the command line opens restricted");
    assert_eq!(manifest_restricted.dir, dir);
    let trust_btn = text_rect(&manifest_texts, "Trust this Protocol");
    assert!(
        !said(&manifest_app).contains("The file's Protocol was opened"),
        "naming arcform.yaml does not raise the sibling-file banner: {}",
        said(&manifest_app)
    );
    let run_verb = brightfield_keys::registry()
        .into_iter()
        .find(|v| v.longname == "run-protocol")
        .expect("run-protocol verb registered");
    assert!(
        !brightfield_keys::availability(&run_verb, &manifest_app.situation()).is_available(),
        "Run must stay unavailable while restricted"
    );

    // 3. Clicking Trust this Protocol trusts the folder and reopens live; a subsequent command-line
    //    launch naming arcform.yaml opens unrestricted.
    click_sized(&mut manifest_app, &manifest_ctx, 1440.0, trust_btn.center());
    frame(&mut manifest_app, &manifest_ctx);
    assert!(
        manifest_app.restricted().is_none(),
        "clicking Trust this Protocol lifts restriction: {}",
        said(&manifest_app)
    );
    assert!(Store::current().is_trusted(&dir));
    assert!(
        brightfield_keys::availability(&run_verb, &manifest_app.situation()).is_available(),
        "Run becomes live once the Protocol is trusted"
    );

    let trusted_boot =
        opening_boot(Some(&manifest_str), None, Flow::Vertical, None).expect("trusted manifest");
    let mut trusted_app = MeridianApp::headless(trusted_boot, Mode::Light)
        .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))));
    let trusted_ctx = egui::Context::default();
    frame(&mut trusted_app, &trusted_ctx);
    assert!(
        trusted_app.restricted().is_none(),
        "a trusted Protocol named by arcform.yaml opens unrestricted: {}",
        said(&trusted_app)
    );
    assert!(
        !trusted_app.front_door_is_live(),
        "trusted command-line reopen must leave the front door and open the Protocol: {}",
        said(&trusted_app)
    );
    assert!(
        said(&trusted_app).is_empty(),
        "trusted command-line reopen must raise no banners: {}",
        said(&trusted_app)
    );
    assert!(
        brightfield_keys::availability(&run_verb, &trusted_app.situation()).is_available(),
        "Run must be live on a trusted command-line reopen"
    );
}

/// Neither `--force-sample` nor renaming `arcform.yaml` to another filename lets an untrusted
/// Protocol bypass the command-line trust check.
#[test]
fn command_line_manifest_cannot_bypass_trust_with_force_sample_or_renamed_file() {
    use brightfield_protocol::layout::Flow;
    use brightfield_shell::startup::opening_boot;
    use brightfield_sql::ir::SampleRate;

    let dir = input("cli-manifest-no-bypass").join("sneaky");
    shipped_protocol(&dir, "sneaky");
    let manifest = dir.join(arc::spec::MANIFEST_FILENAME);
    let manifest_str = manifest.to_string_lossy().into_owned();

    let sampled_err = opening_boot(
        Some(&manifest_str),
        None,
        Flow::Vertical,
        SampleRate::from_modulus(2),
    )
    .err()
    .expect("--force-sample on arcform.yaml must refuse rather than bypass trust");
    assert!(
        sampled_err.contains("sample rate"),
        "expected sample-rate refusal, got: {sampled_err}"
    );

    let renamed = dir.join("other.yaml");
    std::fs::copy(&manifest, &renamed).expect("copy manifest to other.yaml");
    let renamed_str = renamed.to_string_lossy().into_owned();
    let renamed_err = opening_boot(Some(&renamed_str), None, Flow::Vertical, None)
        .err()
        .expect("a Protocol manifest not named arcform.yaml must refuse rather than bypass trust");
    assert!(
        renamed_err.contains(arc::spec::MANIFEST_FILENAME),
        "refusal must name arcform.yaml, got: {renamed_err}"
    );
}
