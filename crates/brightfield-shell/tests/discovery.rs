//! The discovery seam: its stand-in, the passes that run on a worker and fold into the model as it
//! stands when they land, the full pass starting only once the sample's save is written and a pass
//! stopped when a newer one supersedes it, and the dovetail child that runs each pass over a copy of the database.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use crate::support::harness::runner;
use brightfield_ossie::{CombinationKind, DecidedBy, Edit, Model, Role};
use brightfield_shell::data_file::{self, Opened};
use brightfield_shell::discovery::{
    proposal_file, Cancel, Discovery, Dovetail, Pass, StandIn, PROPOSALS_DIR,
};
use brightfield_shell::model_inspector::ModelAction;
use brightfield_shell::model_pane::{Dispatched, ModelPane};
use brightfield_shell::own_files::{self, OwnProtocol};
use brightfield_shell::run::Runner;

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-discovery-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols", "input"] {
            std::fs::create_dir_all(root.join(sub)).expect("a scratch folder");
        }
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
        root
    })
}

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../brightfield-ossie/fixtures/retail_extract")
}

#[test]
fn stand_in_reads_fixture_model() {
    let dir = scratch().join("input").join("fixture-protocol");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(
        fixture().join("model.ossie.yaml"),
        dir.join("model.ossie.yaml"),
    )
    .unwrap();
    let protocol = OwnProtocol {
        dir,
        sources: Default::default(),
        profiles: Vec::new(),
    };
    for pass in [Pass::Sample, Pass::Full] {
        let model = StandIn
            .discover(&protocol, pass)
            .expect("the fixture reads");
        assert_eq!(model.datasets.len(), 8);
        assert_eq!(model.relationships.len(), 7);
    }
}

#[test]
fn stand_in_without_model_lists_unclear_tables() {
    let root = scratch().join("input").join("plain");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("customers.csv"), "id,name\n1,Ada\n2,Bo\n").unwrap();
    std::fs::write(root.join("orders.csv"), "id,customer_id\n10,1\n").unwrap();
    let mut protocol = own_files::create(&root).unwrap();
    own_files::run_loads(
        &protocol,
        &Runner::at(env!("CARGO_BIN_EXE_brightfield-shell")),
    )
    .unwrap();
    own_files::profile(&mut protocol).unwrap();

    let model = StandIn.discover(&protocol, Pass::Sample).unwrap();
    let names: Vec<&str> = model.datasets.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, ["customers", "orders"]);
    assert!(model.relationships.is_empty());
    for d in &model.datasets {
        assert_eq!(d.meta.role, Role::Unclear);
        assert_eq!(d.meta.decided_by, DecidedBy::Dovetail);
        assert_eq!(d.source, format!("raw_{}", d.name));
        assert!(d.fields.iter().all(|f| !f.name.starts_with("__source")));
        assert!(d.meta.rows.is_some());
        assert!(d.meta.source_file.ends_with(&format!("{}.csv", d.name)));
    }
    let customers = &model.datasets[0];
    let fields: Vec<&str> = customers.fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(fields, ["id", "name"]);
}

/// Held around each open that makes a Protocol folder.
fn folder_lock() -> MutexGuard<'static, ()> {
    static OPENS: Mutex<()> = Mutex::new(());
    OPENS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The model written for the retail extract.
fn retail_model() -> Model {
    let text = std::fs::read_to_string(fixture().join("model.ossie.yaml")).unwrap();
    brightfield_ossie::read(&text).unwrap()
}

/// The retail extract's CSVs, without its model, copied into a folder named `name`.
fn retail_copy(name: &str) -> PathBuf {
    let dir = scratch().join("input").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for entry in std::fs::read_dir(fixture()).unwrap().flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        if file.ends_with(".csv") {
            std::fs::copy(entry.path(), dir.join(&file)).unwrap();
        }
    }
    dir
}

/// A discoverer whose sample pass answers `sample` at once, and whose full pass waits for the
/// test to hand it a model, then says on `asked` whether it had been asked to stop by then.
struct Gated {
    sample: Model,
    full: Receiver<Model>,
    asked: Option<Sender<bool>>,
}

impl Gated {
    fn new(sample: Model, full: Receiver<Model>) -> Self {
        Self {
            sample,
            full,
            asked: None,
        }
    }
}

impl Discovery for Gated {
    fn discover(&self, protocol: &OwnProtocol, pass: Pass) -> Result<Model, String> {
        self.discover_until(protocol, pass, &Cancel::default())
    }

    fn discover_until(
        &self,
        _protocol: &OwnProtocol,
        pass: Pass,
        cancel: &Cancel,
    ) -> Result<Model, String> {
        match pass {
            Pass::Sample => Ok(self.sample.clone()),
            Pass::Full => {
                let model = self
                    .full
                    .recv()
                    .map_err(|_| "the test let the full pass go".to_string())?;
                if let Some(asked) = &self.asked {
                    let _ = asked.send(cancel.requested());
                }
                Ok(model)
            }
        }
    }
}

/// A discoverer whose sample pass answers `sample`, and whose full pass reads the model file as
/// it finds it on disk and sends what it read to the test.
struct ReadsTheFile {
    sample: Model,
    read: Sender<Result<Model, String>>,
}

impl Discovery for ReadsTheFile {
    fn discover(&self, protocol: &OwnProtocol, pass: Pass) -> Result<Model, String> {
        match pass {
            Pass::Sample => Ok(self.sample.clone()),
            Pass::Full => {
                let text = std::fs::read_to_string(protocol.dir.join("model.ossie.yaml"))
                    .map_err(|e| e.to_string());
                let read =
                    text.and_then(|t| brightfield_ossie::read(&t).map_err(|e| e.to_string()));
                let _ = self.read.send(read.clone());
                read
            }
        }
    }
}

/// The retail model with what Dovetail decided of stores changed: a reference table.
fn stores_as_reference() -> Model {
    let mut model = retail_model();
    for d in &mut model.datasets {
        if d.name == "stores" {
            d.meta.role = Role::Reference;
        }
    }
    model
}

/// The retail extract copied into `name`, opened as a Protocol, with its written model saved.
fn retail_pane(name: &str) -> ModelPane {
    let opened = {
        let _held = folder_lock();
        data_file::open_any(&retail_copy(name), &runner()).expect("it opens")
    };
    let Opened::Model(protocol) = opened else {
        panic!("several tables are a model");
    };
    let mut pane = ModelPane::open(protocol, runner()).expect("the model reads");
    pane.save_model(retail_model())
        .expect("the written model runs");
    pane
}

/// Poll `pane` as frames do until a pass lands, and answer what came of it.
fn land(pane: &mut ModelPane) -> Dispatched {
    let due = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(landed) = pane.poll_discovery(0) {
            return landed;
        }
        assert!(Instant::now() < due, "the pass never landed");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// What the analyst decides between the passes, as the pane's model holds it: the possible
/// segments join kept, and promo_codes a reference table.
fn analyst_decisions_stand(model: &Model) {
    let join = model
        .relationships
        .iter()
        .find(|r| r.name == "customer_segments_customers")
        .expect("the kept join is still there");
    assert_eq!(join.meta.decided_by, DecidedBy::Analyst);
    let promo = model
        .datasets
        .iter()
        .find(|d| d.name == "promo_codes")
        .unwrap();
    assert_eq!(promo.meta.role, Role::Reference);
    assert_eq!(promo.meta.decided_by, DecidedBy::Analyst);
}

fn role_of(model: &Model, name: &str) -> Role {
    model
        .datasets
        .iter()
        .find(|d| d.name == name)
        .unwrap()
        .meta
        .role
}

#[test]
fn sample_then_full_merges_without_flicker() {
    let opened = {
        let _held = folder_lock();
        data_file::open_any(&retail_copy("gated"), &runner()).expect("it opens")
    };
    let Opened::Model(protocol) = opened else {
        panic!("several tables are a model");
    };
    // Opening related tables writes dovetail's proposed joins as the model, before the written
    // model below replaces it.
    let text = std::fs::read_to_string(protocol.dir.join("model.ossie.yaml"))
        .expect("the open wrote the model");
    let proposed = brightfield_ossie::read(&text).expect("the model reads");
    assert!(
        proposed
            .relationships
            .iter()
            .any(|r| r.meta.decided_by == DecidedBy::Dovetail),
        "dovetail proposed at least one join: {:?}",
        proposed.relationships
    );
    assert!(
        proposed.meta.generator.starts_with("dovetail "),
        "generator is {:?}",
        proposed.meta.generator
    );
    let mut pane = ModelPane::open(protocol, runner()).expect("the model reads");
    pane.save_model(retail_model())
        .expect("the written model runs");

    // The sample pass proposes stores as a reference table, and its full pass waits.
    let (release, gate) = mpsc::channel();
    pane.rediscover(Gated::new(stores_as_reference(), gate));
    let done = land(&mut pane);
    assert!(matches!(done, Dispatched::Done(_)), "{done:?}");
    assert!(pane.discovering(), "the full pass is still out");
    let after_sample = pane.model.clone();
    let segments = after_sample
        .relationships
        .iter()
        .find(|r| r.name == "customer_segments_customers")
        .unwrap();
    assert_eq!(segments.meta.decided_by, DecidedBy::Dovetail);
    assert_eq!(role_of(&after_sample, "promo_codes"), Role::Unclear);
    assert_eq!(
        role_of(&after_sample, "stores"),
        Role::Reference,
        "the sample was folded in"
    );

    // The analyst keeps the possible join and calls promo_codes a reference table while the
    // full pass runs.
    for edit in [
        Edit::KeepJoin {
            relationship: "customer_segments_customers".into(),
        },
        Edit::SetRole {
            dataset: "promo_codes".into(),
            role: Role::Reference,
        },
    ] {
        let done = pane.dispatch(ModelAction::Edit(edit));
        assert!(matches!(done, Dispatched::Done(_)), "{done:?}");
    }
    analyst_decisions_stand(&pane.model);
    assert_eq!(pane.poll_discovery(0), None, "the full pass has not landed");
    analyst_decisions_stand(&pane.model);

    // The full pass lands with a proposal that would undo both, and that changes what Dovetail
    // decided besides: customers becomes a snapshot.
    let mut full = stores_as_reference();
    full.relationships
        .retain(|r| r.name != "customer_segments_customers");
    for d in &mut full.datasets {
        match d.name.as_str() {
            "promo_codes" => d.meta.role = Role::Event,
            "customers" => d.meta.role = Role::Snapshot,
            _ => {}
        }
    }
    release.send(full).unwrap();
    let due = Instant::now() + Duration::from_secs(30);
    let landed = loop {
        // Each poll is a frame: none shows the analyst's decisions undone.
        let polled = pane.poll_discovery(0);
        analyst_decisions_stand(&pane.model);
        if let Some(landed) = polled {
            break landed;
        }
        assert!(Instant::now() < due, "the full pass never landed");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(matches!(landed, Dispatched::Done(_)), "{landed:?}");
    assert!(!pane.discovering());

    // Full folded into the model the analyst left, and that is what the file holds.
    analyst_decisions_stand(&pane.model);
    assert_eq!(role_of(&pane.model, "customers"), Role::Snapshot);
    assert_eq!(role_of(&pane.model, "stores"), Role::Reference);
    let text = std::fs::read_to_string(pane.protocol.dir.join("model.ossie.yaml")).unwrap();
    assert_eq!(pane.model, brightfield_ossie::read(&text).unwrap());
}

#[test]
fn full_pass_waits_for_a_file_edit_to_be_read() {
    let opened = {
        let _held = folder_lock();
        data_file::open_any(&retail_copy("gated-edit"), &runner()).expect("it opens")
    };
    let Opened::Model(protocol) = opened else {
        panic!("several tables are a model");
    };
    let mut pane = ModelPane::open(protocol, runner()).expect("the model reads");
    pane.save_model(retail_model())
        .expect("the written model runs");
    let (release, gate) = mpsc::channel();
    pane.rediscover(Gated::new(retail_model(), gate));
    land(&mut pane);

    // A hand edit is typed and waiting out its pause when the full pass lands.
    let text = pane.file_text().to_string();
    let promo = r#"data: '{"role":"unclear""#;
    assert_eq!(text.matches(promo).count(), 1, "{text}");
    pane.set_file_draft(text.replacen(promo, r#"data: '{"role":"reference""#, 1));
    let mut full = retail_model();
    for d in &mut full.datasets {
        if d.name == "promo_codes" {
            d.meta.role = Role::Event;
        }
    }
    release.send(full).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(pane.poll_discovery(0), None, "the edit is read first");
    assert!(pane.discovering());

    // Once the edit is read, the full pass folds in around it.
    assert_eq!(pane.tick_file_edit(0), None);
    assert_eq!(pane.tick_file_edit(10_000), Some(Ok(())));
    let due = Instant::now() + Duration::from_secs(30);
    while pane.poll_discovery(0).is_none() {
        assert!(Instant::now() < due, "the full pass never landed");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(role_of(&pane.model, "promo_codes"), Role::Reference);
}

/// The retail extract copied into `name` and made a Protocol a dovetail child can read: its raw
/// tables loaded, profiled and described in data packages.
fn dovetail_protocol(name: &str) -> OwnProtocol {
    let root = retail_copy(name);
    let mut protocol = {
        let _held = folder_lock();
        let protocol = own_files::create(&root).unwrap();
        own_files::run_loads(&protocol, &runner()).unwrap();
        protocol
    };
    own_files::profile(&mut protocol).unwrap();
    own_files::write_packages(&protocol).unwrap();
    protocol
}

/// The names in the Protocol's proposals folder, or none when it is not there.
fn proposals_folder(protocol: &OwnProtocol) -> Vec<String> {
    std::fs::read_dir(protocol.dir.join(PROPOSALS_DIR))
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn dovetail_child_writes_valid_ossie() {
    let protocol = dovetail_protocol("dovetail");
    // The model the analyst holds, which the child must leave alone.
    let model_file = protocol.dir.join("model.ossie.yaml");
    let held = brightfield_ossie::write(&StandIn.discover(&protocol, Pass::Sample).unwrap());
    std::fs::write(&model_file, &held).unwrap();

    for pass in [Pass::Sample, Pass::Full] {
        let answered = Dovetail::new(&runner())
            .discover(&protocol, pass)
            .expect("the dovetail child runs");
        let text = std::fs::read_to_string(proposal_file(&protocol.dir, pass))
            .expect("the child wrote its proposal file");
        let issues = brightfield_ossie::validate(&text);
        assert!(issues.is_empty(), "{issues:?}");
        let proposed = brightfield_ossie::read(&text).expect("Brightfield reads it");
        assert_eq!(answered, proposed, "the answer is the file the child wrote");
        let names: Vec<&str> = proposed.datasets.iter().map(|d| d.name.as_str()).collect();
        for table in &protocol.sources.tables {
            assert!(
                names.contains(&table.name.as_str()),
                "{} is modelled",
                table.name
            );
        }
        assert!(proposed
            .datasets
            .iter()
            .all(|d| d.meta.decided_by == DecidedBy::Dovetail));
        assert!(
            !proposed.relationships.is_empty(),
            "the retail joins are found"
        );
        assert_eq!(
            std::fs::read_to_string(&model_file).unwrap(),
            held,
            "the child never writes model.ossie.yaml"
        );
        let left: Vec<String> = proposals_folder(&protocol)
            .into_iter()
            .filter(|f| f.starts_with("run-"))
            .collect();
        assert!(left.is_empty(), "the run's own files are removed: {left:?}");
    }
    assert!(
        !proposal_file(&protocol.dir, Pass::Sample).exists(),
        "the full pass removes the sample proposal it verified"
    );
}

/// The process id of the dovetail child reading a copy of `protocol`'s database, once one is
/// running: a process whose command line passes `--db` a run file in the Protocol's proposals
/// folder.
#[cfg(unix)]
fn running_child(protocol: &OwnProtocol) -> Option<u32> {
    let copies = protocol.dir.join(PROPOSALS_DIR).join("run-");
    let pattern = format!("model --db {}", copies.display());
    let out = std::process::Command::new("pgrep")
        .arg("-f")
        .arg(pattern)
        .output()
        .expect("pgrep runs");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .and_then(|pid| pid.trim().parse().ok())
}

/// Whether a process `pid` is there, a zombie not yet waited for included.
#[cfg(unix)]
fn process_is_there(pid: u32) -> bool {
    std::process::Command::new("kill")
        .arg("-0")
        .arg(pid.to_string())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("kill runs")
        .success()
}

#[cfg(unix)]
#[test]
fn a_cancelled_pass_kills_its_child_and_leaves_no_files() {
    let protocol = dovetail_protocol("dovetail-cancelled");
    let cancel = Cancel::default();
    let (send, answer) = mpsc::channel();
    {
        let (protocol, cancel) = (protocol.clone(), cancel.clone());
        std::thread::spawn(move || {
            let _ =
                send.send(Dovetail::new(&runner()).discover_until(&protocol, Pass::Full, &cancel));
        });
    }

    // Cancelled once its child is running over the copy, which takes seconds to model.
    let due = Instant::now() + Duration::from_secs(30);
    let child = loop {
        if let Some(pid) = running_child(&protocol) {
            break pid;
        }
        assert!(Instant::now() < due, "the pass never started its child");
        std::thread::sleep(Duration::from_millis(5));
    };
    cancel.request();
    let answered = answer
        .recv_timeout(Duration::from_secs(5))
        .expect("the cancelled pass answers within 5 s");
    assert_eq!(
        answered,
        Err("the discovery pass was superseded".to_string())
    );
    assert!(
        !process_is_there(child),
        "the child {child} was killed and waited for"
    );
    let left = proposals_folder(&protocol);
    assert!(
        !left.iter().any(|f| f.starts_with("run-")),
        "the run's files are removed: {left:?}"
    );
    assert!(
        !proposal_file(&protocol.dir, Pass::Full).exists(),
        "a cancelled pass proposes nothing"
    );
}

#[cfg(unix)]
#[test]
fn a_pass_removes_the_run_files_a_process_that_has_ended_left() {
    let protocol = dovetail_protocol("dovetail-orphans");
    let proposals = protocol.dir.join(PROPOSALS_DIR);
    std::fs::create_dir_all(&proposals).unwrap();
    // A process that has ended, as a Brightfield that crashed during a pass has, and one still
    // running, as another Brightfield in the middle of a pass is.
    let mut ended = std::process::Command::new("true").spawn().unwrap();
    let dead = ended.id();
    ended.wait().unwrap();
    let mut running = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let live = running.id();
    let left = [
        format!("run-{dead}-0.duckdb"),
        format!("run-{dead}-0.duckdb.wal"),
        format!("run-{dead}-0.sample.ossie.yaml"),
    ];
    let kept = format!("run-{live}-0.duckdb");
    for name in left.iter().chain([&kept]) {
        std::fs::write(proposals.join(name), "a copy").unwrap();
    }

    let answered = Dovetail::new(&runner()).discover(&protocol, Pass::Sample);
    let _ = running.kill();
    let _ = running.wait();
    answered.expect("the sample pass answers");
    let files = proposals_folder(&protocol);
    for name in &left {
        assert!(!files.contains(name), "{name} is removed: {files:?}");
    }
    assert!(
        files.contains(&kept),
        "a running process's files stay: {files:?}"
    );
}

#[test]
fn the_child_reads_the_database_log_beside_the_copy() {
    let protocol = dovetail_protocol("dovetail-wal");
    let db = arc::spec::protocol_db_path(&protocol.dir).unwrap();
    // Rows written to the log and not yet checkpointed into the database, held there by a
    // connection left open while the pass copies.
    let conn = duckdb::Connection::open(&db).unwrap();
    conn.execute_batch(
        "SET checkpoint_threshold = '1GB'; INSERT INTO raw_stores SELECT * FROM raw_stores;",
    )
    .unwrap();
    let rows: u64 = conn
        .query_row("SELECT count(*) FROM raw_stores", [], |row| row.get(0))
        .unwrap();
    let mut wal = db.clone().into_os_string();
    wal.push(".wal");
    assert!(Path::new(&wal).is_file(), "the insert is in the log");

    let model = Dovetail::new(&runner())
        .discover(&protocol, Pass::Full)
        .expect("the dovetail child runs");
    drop(conn);
    let stores = model.datasets.iter().find(|d| d.name == "stores").unwrap();
    assert_eq!(
        stores.meta.rows,
        Some(rows),
        "the child read the logged rows"
    );
}

/// A Protocol dovetail cannot model, since its data packages were removed before the pass.
fn protocol_without_packages(name: &str) -> OwnProtocol {
    let protocol = dovetail_protocol(name);
    std::fs::remove_dir_all(protocol.dir.join("packages")).unwrap();
    protocol
}

/// A child that cannot model answers its stderr, and its failed sample pass leaves no
/// proposal for the full pass to verify.
#[test]
fn a_failed_sample_pass_answers_its_stderr_and_leaves_no_proposal_to_verify() {
    let protocol = protocol_without_packages("dovetail-stale-sample");
    // An earlier sample pass's proposal, which a failed pass must not leave for the full pass.
    let stale = proposal_file(&protocol.dir, Pass::Sample);
    std::fs::create_dir_all(stale.parent().unwrap()).unwrap();
    std::fs::write(&stale, "stale").unwrap();

    let answered = Dovetail::new(&runner()).discover(&protocol, Pass::Sample);
    let reason = answered.expect_err("the child cannot read the packages");
    assert!(reason.contains("dovetail model:"), "{reason}");
    assert!(
        !stale.exists(),
        "a failed sample pass leaves no proposal to verify"
    );
}

/// A worker slow to start may reach its pass after a newer one has begun. Cancelled by then, it
/// leaves the newer pass's proposals where they are and does not make itself the latest.
#[test]
fn a_pass_cancelled_before_it_begins_leaves_its_successors_proposals() {
    let protocol = dovetail_protocol("dovetail-cancelled-early");
    let dovetail = Dovetail::new(&runner());
    dovetail
        .discover(&protocol, Pass::Sample)
        .expect("the newer pass answers");
    let proposal = proposal_file(&protocol.dir, Pass::Sample);
    assert!(proposal.is_file());
    let cancel = Cancel::default();
    cancel.request();
    for pass in [Pass::Sample, Pass::Full] {
        assert!(dovetail.discover_until(&protocol, pass, &cancel).is_err());
        assert!(proposal.is_file(), "{pass:?} left the newer proposal");
    }
}

#[test]
fn full_pass_reads_the_file_the_sample_save_wrote() {
    let mut pane = retail_pane("reads-after-save");
    assert_eq!(role_of(&pane.model, "stores"), Role::Entity);
    let (read, seen) = mpsc::channel();
    let done = pane.rediscover(ReadsTheFile {
        sample: stores_as_reference(),
        read,
    });
    assert!(matches!(done, Dispatched::Done(_)), "{done:?}");
    assert!(
        seen.recv_timeout(Duration::from_millis(200)).is_err(),
        "the full pass waits for the sample to be folded in"
    );
    let done = land(&mut pane);
    assert!(matches!(done, Dispatched::Done(_)), "{done:?}");
    assert_eq!(role_of(&pane.model, "stores"), Role::Reference);

    // The full pass started once the sample's save was written: it reads the whole new file.
    let found = seen
        .recv_timeout(Duration::from_secs(30))
        .expect("the full pass ran")
        .expect("the file it read was whole");
    assert_eq!(found, pane.model, "it read the file the save wrote");
    assert!(
        !pane.protocol.dir.join(".model.ossie.yaml.writing").exists(),
        "no half-written file is left beside it"
    );
}

#[test]
fn a_superseded_full_pass_is_stopped_and_never_merged() {
    let mut pane = retail_pane("superseded");
    let (release_old, old_gate) = mpsc::channel();
    let (asked, old_asked) = mpsc::channel();
    pane.rediscover(Gated {
        asked: Some(asked),
        ..Gated::new(retail_model(), old_gate)
    });
    land(&mut pane);
    let (release_new, new_gate) = mpsc::channel();
    pane.rediscover(Gated::new(retail_model(), new_gate));
    land(&mut pane);

    // The first pass answers after the second superseded it: it was asked to stop, and what it
    // proposes goes nowhere.
    release_old.send(stores_as_reference()).unwrap();
    assert_eq!(
        old_asked.recv_timeout(Duration::from_secs(30)),
        Ok(true),
        "the superseded pass was asked to stop"
    );
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(pane.poll_discovery(0), None, "only the newer pass can land");
    assert_eq!(role_of(&pane.model, "stores"), Role::Entity);

    release_new.send(retail_model()).unwrap();
    let due = Instant::now() + Duration::from_secs(30);
    while pane.poll_discovery(0).is_none() {
        assert!(Instant::now() < due, "the newer pass never landed");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!pane.discovering());
    assert_eq!(role_of(&pane.model, "stores"), Role::Entity);
}

#[test]
fn a_rediscover_whose_save_fails_still_runs_the_full_pass() {
    // A Protocol folder with the retail model written, whose runner cannot run.
    let root = retail_copy("failed-save");
    let protocol = {
        let _held = folder_lock();
        own_files::create(&root).unwrap()
    };
    brightfield_shell::discovery::write_model_file(
        &protocol.dir,
        &brightfield_ossie::write(&retail_model()),
    )
    .unwrap();
    let mut pane = ModelPane::open(protocol, Runner::at(scratch().join("no-such-runner")))
        .expect("the model reads");

    let (release, gate) = mpsc::channel();
    pane.rediscover(Gated::new(stores_as_reference(), gate));
    let done = land(&mut pane);
    assert!(matches!(done, Dispatched::Failed(_)), "{done:?}");
    assert!(pane.discovering(), "the full pass runs after a failed save");
    release.send(stores_as_reference()).unwrap();
    assert!(pane.finish_discovery().is_some(), "the full pass lands");
}

/// A discoverer whose every pass fails.
struct Failing;

impl Discovery for Failing {
    fn discover(&self, _protocol: &OwnProtocol, _pass: Pass) -> Result<Model, String> {
        Err("dovetail could not run".to_string())
    }
}

#[test]
fn a_rediscover_whose_sample_fails_says_so_and_runs_no_full_pass() {
    let mut pane = retail_pane("failed-sample-rediscover");
    let before = pane.model.clone();
    pane.rediscover(Failing);
    let done = land(&mut pane);
    assert!(matches!(done, Dispatched::Failed(_)), "{done:?}");
    assert_eq!(
        pane.status(),
        Some("Discovery failed: dovetail could not run")
    );
    assert!(!pane.discovering(), "no full pass follows");
    assert_eq!(pane.model, before);
}

/// A discoverer whose sample pass waits for the test to hand it a model, then says on `asked`
/// whether it had been asked to stop by then, and whose full pass answers `full`.
struct SampleGated {
    sample: Receiver<Model>,
    asked: Sender<bool>,
    full: Model,
}

impl Discovery for SampleGated {
    fn discover(&self, protocol: &OwnProtocol, pass: Pass) -> Result<Model, String> {
        self.discover_until(protocol, pass, &Cancel::default())
    }

    fn discover_until(
        &self,
        _protocol: &OwnProtocol,
        pass: Pass,
        cancel: &Cancel,
    ) -> Result<Model, String> {
        if pass == Pass::Full {
            return Ok(self.full.clone());
        }
        let model = self
            .sample
            // Longer than the edits a test makes first, each of which saves the model and runs
            // the Protocol: over a minute between them on a busy machine.
            .recv_timeout(Duration::from_secs(300))
            .map_err(|_| "the test never answered the sample pass".to_string())?;
        let _ = self.asked.send(cancel.requested());
        Ok(model)
    }
}

#[test]
fn rediscover_does_not_wait_for_its_sample_and_keeps_edits_made_meanwhile() {
    let mut pane = retail_pane("sample-on-worker");
    let (release, sample) = mpsc::channel();
    let (asked, _asked) = mpsc::channel();
    // The sample is handed over only after `rediscover` has answered, so a pane that waited for
    // it would answer without a pass out.
    pane.rediscover(SampleGated {
        sample,
        asked,
        full: stores_as_reference(),
    });
    assert!(pane.discovering(), "the sample pass is out");
    assert_eq!(pane.poll_discovery(0), None, "the sample has not landed");
    assert_eq!(role_of(&pane.model, "stores"), Role::Entity);

    // The analyst decides while the sample runs, and the sample would undo it.
    for edit in [
        Edit::KeepJoin {
            relationship: "customer_segments_customers".into(),
        },
        Edit::SetRole {
            dataset: "promo_codes".into(),
            role: Role::Reference,
        },
    ] {
        let done = pane.dispatch(ModelAction::Edit(edit));
        assert!(matches!(done, Dispatched::Done(_)), "{done:?}");
    }
    release.send(stores_as_reference()).unwrap();
    let done = land(&mut pane);
    assert!(matches!(done, Dispatched::Done(_)), "{done:?}");
    analyst_decisions_stand(&pane.model);
    assert_eq!(role_of(&pane.model, "stores"), Role::Reference);
    assert!(pane.discovering(), "the full pass follows the sample");
    land(&mut pane);
    assert!(!pane.discovering());
    analyst_decisions_stand(&pane.model);
}

#[test]
fn a_superseded_sample_pass_is_stopped_and_never_merged() {
    let mut pane = retail_pane("superseded-sample");
    let (release, sample) = mpsc::channel();
    let (asked, was_asked) = mpsc::channel();
    pane.rediscover(SampleGated {
        sample,
        asked,
        full: stores_as_reference(),
    });
    let (release_full, gate) = mpsc::channel();
    pane.rediscover(Gated::new(retail_model(), gate));
    release.send(stores_as_reference()).unwrap();
    assert_eq!(
        was_asked.recv_timeout(Duration::from_secs(30)),
        Ok(true),
        "the superseded sample was asked to stop"
    );
    release_full.send(retail_model()).unwrap();
    assert!(pane.finish_discovery().is_some());
    assert!(!pane.discovering());
    assert_eq!(role_of(&pane.model, "stores"), Role::Entity);
}

#[test]
fn a_failed_dovetail_sample_opens_the_stand_ins_model() {
    let opened = {
        let _held = folder_lock();
        data_file::open_any_with(&retail_copy("failed-sample-open"), &runner(), &Failing)
            .expect("the open still succeeds")
    };
    let Opened::Model(protocol) = opened else {
        panic!("several tables are a model");
    };
    let text = std::fs::read_to_string(protocol.dir.join("model.ossie.yaml")).unwrap();
    let model = brightfield_ossie::read(&text).unwrap();
    assert!(model.relationships.is_empty(), "no joins are proposed");
    assert!(!model.datasets.is_empty());
    assert!(
        model.datasets.iter().all(|d| d.meta.role == Role::Unclear),
        "every table is unclear"
    );
}

/// Whether a dovetail run file is in the Protocol's proposals folder.
fn run_file_there(protocol: &OwnProtocol) -> bool {
    proposals_folder(protocol)
        .iter()
        .any(|f| f.starts_with("run-") && f.ends_with(".duckdb"))
}

#[test]
fn a_save_during_a_full_pass_runs_the_protocol() {
    let mut pane = retail_pane("save-during-full");
    pane.start_full_pass(Dovetail::new(&runner()));

    // The save overlaps a running child: wait until the pass has made its copy.
    let due = Instant::now() + Duration::from_secs(30);
    while !run_file_there(&pane.protocol) {
        assert!(
            Instant::now() < due,
            "the full pass never started its child"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let done = pane.dispatch(ModelAction::Edit(Edit::Exclude {
        dataset: "promo_codes".into(),
    }));
    assert!(matches!(done, Dispatched::Done(_)), "{done:?}");

    let due = Instant::now() + Duration::from_secs(120);
    let landed = loop {
        if let Some(landed) = pane.poll_discovery(0) {
            break landed;
        }
        assert!(Instant::now() < due, "the full pass never landed");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(!matches!(landed, Dispatched::Failed(_)), "{landed:?}");
    let promo = pane
        .model
        .datasets
        .iter()
        .find(|d| d.name == "promo_codes")
        .unwrap();
    assert!(promo.meta.excluded, "the exclusion survived the fold");
}

/// A folder of three CSVs, as dovetail's own retail fixture builds them: products, each of which
/// names a supplier, and the suppliers split into `suppliers_north` and `suppliers_south`, a
/// partition pair with the same columns and keys that do not overlap.
fn partitioned_suppliers(name: &str) -> PathBuf {
    let dir = scratch().join("input").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut products = String::from("sku,name,unit_price,supplier_id\n");
    for i in 1..=120 {
        let supplier = if i % 2 == 0 { i % 30 + 1 } else { i % 30 + 101 };
        let price = 2.0 + f64::from(i % 37) * 0.75;
        products.push_str(&format!("BEV-{i:03},Product {i},{price:.2},{supplier}\n"));
    }
    std::fs::write(dir.join("products.csv"), products).unwrap();
    for (file, side, country, ids) in [
        ("suppliers_north.csv", "North", "UK", 1..=30),
        ("suppliers_south.csv", "South", "ES", 101..=130),
    ] {
        let mut text = String::from("supplier_id,name,country\n");
        for i in ids {
            text.push_str(&format!("{i},{side} Supplier {i},{country}\n"));
        }
        std::fs::write(dir.join(file), text).unwrap();
    }
    dir
}

#[test]
fn an_open_combines_a_partition_pair_into_one_table_that_joins_are_measured_on() {
    let root = partitioned_suppliers("dovetail-partition");
    let opened = {
        let _held = folder_lock();
        data_file::open_any(&root, &runner()).expect("the folder opens")
    };
    let Opened::Model(protocol) = opened else {
        panic!("several tables are a model");
    };
    let text = std::fs::read_to_string(protocol.dir.join("model.ossie.yaml")).unwrap();
    let model = brightfield_ossie::read(&text).unwrap();
    let dataset = |name: &str| {
        model
            .datasets
            .iter()
            .find(|d| d.name == name)
            .unwrap_or_else(|| panic!("the model has {name}: {text}"))
    };

    let combination = dataset("suppliers")
        .meta
        .combination
        .clone()
        .expect("suppliers is combined");
    assert_eq!(combination.kind, CombinationKind::Partition);
    assert_eq!(
        combination.parts,
        ["suppliers_north".to_string(), "suppliers_south".to_string()]
    );
    for part in &combination.parts {
        assert_eq!(
            dataset(part).meta.combined_into.as_deref(),
            Some("suppliers")
        );
    }

    let tables = brightfield_shell::model_inspector::query(
        &protocol.dir,
        "SELECT table_name FROM duckdb_tables() ORDER BY table_name",
    )
    .unwrap();
    let names: Vec<&str> = tables
        .rows
        .iter()
        .filter_map(|row| row.first().and_then(Option::as_deref))
        .collect();
    assert!(names.contains(&"suppliers"), "{names:?}");
    for part in &combination.parts {
        assert!(
            !names.contains(&part.as_str()),
            "{part} has no silver table: {names:?}"
        );
    }
    let rows =
        brightfield_shell::model_inspector::query(&protocol.dir, "SELECT count(*) FROM suppliers")
            .unwrap();
    assert_eq!(rows.rows[0][0].as_deref(), Some("60"));

    // The join to the combined table is measured over its silver table: evidence wiped here comes
    // back as the data has it.
    let join = model
        .relationships
        .iter()
        .find(|r| r.from == "products" && r.to == "suppliers")
        .unwrap_or_else(|| panic!("products joins suppliers: {text}"))
        .name
        .clone();
    let mut wiped = model.clone();
    for r in &mut wiped.relationships {
        r.meta.evidence.value_overlap = 0.0;
        r.meta.evidence.child_rows = 0;
        r.meta.evidence.orphans = 99;
    }
    let measured = brightfield_shell::model_pane::measure_joins(&protocol.dir, &wiped).unwrap();
    let evidence = &measured
        .relationships
        .iter()
        .find(|r| r.name == join)
        .unwrap()
        .meta
        .evidence;
    assert_eq!(
        (
            evidence.value_overlap,
            evidence.child_rows,
            evidence.orphans
        ),
        (1.0, 120, 0)
    );
}
