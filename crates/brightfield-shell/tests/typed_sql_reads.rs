//! A typed statement is read off the UI thread, once the typing pauses, and a
//! read the text has moved past is stopped.
//!
//! arc is the `brightfield-shell` binary cargo built for this suite, as in
//! `tests/sql_through_arc.rs`, and the rows are the housing start's own file.

use std::path::PathBuf;
use std::sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant};

use brightfield_engine::{FileReader, PreviewOp};
use brightfield_shell::data_grid::{use_own_preview_gate_on_this_thread, PREVIEW_ROWS};
use brightfield_shell::generated::{GeneratedStep, KnownOperation, StepEffect};
use brightfield_shell::operation::Recognised;
use brightfield_shell::run::Runner;
use brightfield_shell::typed_sql::{
    spawn_row_count, TypedAnswer, TypedProfile, TypedReads, TypedSource, REFUSAL_PAUSE, TYPED_PAUSE,
};

const FILTER: &str = "select * from california_housing where house_age > 28";
const SLOW: &str = "select sum(range) from range(1000000000000000)";

/// Taken for writing by the test that times the UI thread, and for reading by every other test
/// here, so it runs with none of them beside it. Each of the others may start [`SLOW`], which
/// DuckDB spreads over every core, and at 18 test threads they left the timed thread waiting for
/// one, past its 50 ms budget (84 ms once), in both full runs of the step and in one of six runs
/// of this file alone. The file takes about three seconds, so running that one test by itself
/// costs nothing worth having.
static TIMED: RwLock<()> = RwLock::new(());

fn beside_the_others() -> RwLockReadGuard<'static, ()> {
    TIMED.read().unwrap_or_else(PoisonError::into_inner)
}

fn alone() -> RwLockWriteGuard<'static, ()> {
    TIMED.write().unwrap_or_else(PoisonError::into_inner)
}

fn housing_source() -> TypedSource {
    use_own_preview_gate_on_this_thread();
    TypedSource {
        data: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/california_housing.parquet"),
        reader: FileReader::Parquet,
        root_table: "california_housing".into(),
        steps: Vec::new(),
        order: None,
        runner: Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))),
        shown: Default::default(),
        casts: Vec::new(),
        file_roots: Vec::new(),
        load_extensions: Vec::new(),
        extensions: Default::default(),
    }
}

fn reads(pause: Duration) -> TypedReads {
    TypedReads::new(housing_source(), pause, || {})
}

fn poll_until(r: &mut TypedReads, done: impl Fn(&TypedReads) -> bool, within: Duration) {
    let until = Instant::now() + within;
    while !done(r) {
        assert!(Instant::now() < until, "no answer within {within:?}");
        r.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Edit to `text`, read it at once, and wait for its answer or its refusal.
fn answer(r: &mut TypedReads, text: &str) {
    r.edit(text, Instant::now());
    r.read_now();
    poll_until(
        r,
        |r| r.current().is_some() || r.refusal().is_some(),
        Duration::from_secs(60),
    );
}

fn answered(text: &str) -> TypedAnswer {
    let mut r = reads(TYPED_PAUSE);
    answer(&mut r, text);
    r.current()
        .unwrap_or_else(|| panic!("refused: {:?}", r.refusal()))
        .clone()
}

#[test]
fn a_read_starts_only_after_the_pause() {
    let _beside = beside_the_others();
    let (mut r, t0) = (reads(TYPED_PAUSE), Instant::now());
    r.edit(FILTER, t0);
    r.tick(t0 + TYPED_PAUSE - Duration::from_millis(1));
    assert_eq!(r.started(), 0);
    r.tick(t0 + TYPED_PAUSE);
    assert_eq!(r.started(), 1);
    r.stop();
}

#[test]
fn the_time_left_in_the_pause_is_what_a_frame_waits_for() {
    let _beside = beside_the_others();
    let (mut r, t0) = (reads(TYPED_PAUSE), Instant::now());
    assert_eq!(r.pause_left(t0), None, "nothing typed, nothing to wait for");
    r.edit(FILTER, t0);
    assert_eq!(
        r.pause_left(t0 + TYPED_PAUSE / 4),
        Some(TYPED_PAUSE * 3 / 4)
    );
    assert_eq!(r.pause_left(t0 + TYPED_PAUSE * 2), Some(Duration::ZERO));
    r.tick(t0 + TYPED_PAUSE);
    assert_eq!(r.pause_left(t0 + TYPED_PAUSE), None, "the read has started");
    r.stop();
}

#[test]
fn an_answer_carries_the_page_the_reading_and_arcs_reading() {
    let _beside = beside_the_others();
    let a = answered(FILTER);
    assert_eq!(a.page.rows.len() as u64, PREVIEW_ROWS);
    assert_eq!(a.reading.tables, vec!["california_housing".to_string()]);
    assert_eq!(
        a.recognised,
        Recognised::FilterRows {
            on: "california_housing".into(),
            condition: "house_age > 28".into()
        }
    );
    assert_eq!(a.filter_rows, Some(8_831));
}

#[test]
fn a_filter_of_the_root_table_is_paged_under_the_pending_order() {
    let _beside = beside_the_others();
    assert!(
        answered(FILTER).filter_page.is_some(),
        "no order still reads the filter's own page"
    );
    let mut source = housing_source();
    source.order = Some("house_age desc".into());
    let mut r = TypedReads::new(source, TYPED_PAUSE, || {});
    answer(&mut r, FILTER);
    let a = r.current().expect("the filter was answered");
    let page = a.filter_page.as_ref().expect("a page under the order");
    let col = page
        .columns
        .iter()
        .position(|c| c.name == "house_age")
        .expect("a house_age column");
    let first: f64 = page.rows[0][col].full().parse().expect("a number");
    assert_eq!(first, 52.0, "the oldest houses first");
    assert_eq!(a.filter_rows, Some(8_831));
}

/// With no order pending, the filter's preview page is the page the applied
/// view reads: the first rows in `ORDER BY ALL` order, not in file order.
#[test]
fn an_unordered_filter_previews_the_page_the_applied_view_reads() {
    let _beside = beside_the_others();
    use_own_preview_gate_on_this_thread();
    let dir = std::env::temp_dir().join(format!("bf_unsorted_filter_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let data = dir.join("tally.csv");
    let body: String = (1..=1000).rev().map(|n| format!("{n}\n")).collect();
    std::fs::write(&data, format!("v\n{body}")).expect("the file");
    let source = TypedSource {
        data,
        reader: FileReader::Csv,
        root_table: "tally".into(),
        steps: Vec::new(),
        order: None,
        runner: Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))),
        shown: Default::default(),
        casts: Vec::new(),
        file_roots: Vec::new(),
        load_extensions: Vec::new(),
        extensions: Default::default(),
    };
    let mut r = TypedReads::new(source, TYPED_PAUSE, || {});
    answer(&mut r, "select * from tally where v > 100");
    let a = r.current().expect("the filter was answered").clone();
    let _ = std::fs::remove_dir_all(&dir);
    let page = a
        .filter_page
        .as_ref()
        .expect("a page of its own for a filter");
    let col = page
        .columns
        .iter()
        .position(|c| c.name == "v")
        .expect("a v column");
    let got: Vec<String> = page
        .rows
        .iter()
        .map(|row| row[col].full().to_string())
        .collect();
    let want: Vec<String> = (101..)
        .take(got.len())
        .map(|n: u32| n.to_string())
        .collect();
    assert!(!got.is_empty());
    assert_eq!(
        got, want,
        "the smallest matching rows first, as the applied view reads them"
    );
}

#[test]
fn a_refused_text_keeps_the_last_good_rows_and_says_why() {
    let _beside = beside_the_others();
    let mut r = reads(TYPED_PAUSE);
    answer(&mut r, FILTER);
    answer(&mut r, "select * from nowhere");
    assert_eq!(r.shown().unwrap().text, FILTER);
    assert!(r.current().is_none());
    assert!(r.refusal().unwrap().contains("nowhere"));
}

/// The rows fade with the reason and not ahead of it: a refusal that has not
/// been said fades nothing, a further edit leaves faded rows faded, and an
/// answer draws its rows whole.
#[test]
fn the_rows_fade_when_the_refusal_is_said_and_not_before() {
    let _beside = beside_the_others();
    let mut r = reads(TYPED_PAUSE);
    answer(&mut r, FILTER);
    let t0 = Instant::now();
    r.edit("select * from nowhere", t0);
    r.read_now();
    poll_until(&mut r, |r| r.refusal().is_some(), Duration::from_secs(60));
    assert!(!r.fade_once_said(t0 + REFUSAL_PAUSE - Duration::from_millis(1)));
    assert!(!r.faded(), "faded before the reason was said");
    assert!(r.fade_once_said(t0 + REFUSAL_PAUSE));
    assert!(r.faded());
    r.edit("select * from nowhere at", Instant::now());
    assert!(r.faded(), "an edit of refused text drew the rows whole");
    answer(&mut r, "select 1 as one");
    assert!(r.current().is_some(), "{:?}", r.refusal());
    assert!(!r.faded(), "an answer's own rows are faded");
}

/// A refusal is not kept once other text has answered, so a refusal that
/// may pass on a second try, such as the deadline, is read again when the
/// text comes back to it.
#[test]
fn text_refused_before_is_read_again_after_other_text_answers() {
    let _beside = beside_the_others();
    let mut r = reads(TYPED_PAUSE);
    answer(&mut r, "select * from nowhere");
    assert!(r.refusal().is_some());
    answer(&mut r, FILTER);
    let now = Instant::now();
    r.edit("select * from nowhere", now);
    assert!(r.refusal().is_none());
    assert_eq!(r.pause_left(now), Some(TYPED_PAUSE));
}

#[test]
fn a_superseded_read_is_stopped() {
    let _beside = beside_the_others();
    let mut r = reads(TYPED_PAUSE);
    r.edit(SLOW, Instant::now());
    r.read_now();
    std::thread::sleep(Duration::from_millis(200));
    r.edit(FILTER, Instant::now());
    r.read_now();
    assert_eq!(r.superseded(), 1);
    poll_until(&mut r, |r| r.current().is_some(), Duration::from_secs(20));
    assert_eq!(r.shown().unwrap().text, FILTER);
}

#[test]
fn an_edit_stops_the_read_of_the_text_it_left() {
    let _beside = beside_the_others();
    let mut r = reads(TYPED_PAUSE);
    answer(&mut r, FILTER);
    r.edit(SLOW, Instant::now());
    r.read_now();
    assert!(r.reading());
    r.edit(FILTER, Instant::now());
    assert_eq!(r.superseded(), 1);
    assert!(!r.reading());
    r.tick(Instant::now() + TYPED_PAUSE);
    assert!(!r.reading(), "the answered text is not read again");
    assert_eq!(r.current().unwrap().text, FILTER);
}

#[test]
fn the_ui_thread_is_not_held_by_a_slow_statement() {
    let _alone = alone();
    // No pause, so each frame's tick starts a read of the text its edit
    // left, and each edit stops the read before it.
    let mut r = reads(Duration::ZERO);
    r.edit(SLOW, Instant::now());
    r.read_now();
    let mut longest = Duration::ZERO;
    for i in 0..20 {
        let at = Instant::now();
        r.edit(&format!("{SLOW} -- {i}"), at);
        r.tick(Instant::now());
        r.poll();
        longest = longest.max(at.elapsed());
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(r.reading());
    assert_eq!(r.superseded(), 20);
    assert!(longest < Duration::from_millis(50), "{longest:?}");
    r.stop();
}

#[test]
fn stopping_drops_a_late_answer() {
    let _beside = beside_the_others();
    let mut r = reads(TYPED_PAUSE);
    r.edit(FILTER, Instant::now());
    r.read_now();
    r.stop();
    std::thread::sleep(Duration::from_secs(2));
    r.poll();
    assert!(r.shown().is_none() && !r.reading());
}

#[test]
fn dropping_the_reader_stops_its_read() {
    let _beside = beside_the_others();
    let mut slow = reads(TYPED_PAUSE);
    slow.edit(SLOW, Instant::now());
    slow.read_now();
    std::thread::sleep(Duration::from_millis(200));
    drop(slow);
    // The next reader on this thread reads behind the same gate, so its
    // answer comes only once the dropped reader's read has let go of it.
    let at = Instant::now();
    let a = answered(FILTER);
    assert_eq!(a.text, FILTER);
    assert!(at.elapsed() < Duration::from_secs(20), "{:?}", at.elapsed());
}

#[test]
fn a_kept_steps_rows_are_counted_off_the_thread() {
    let _beside = beside_the_others();
    let chain = vec![(
        "t".into(),
        PreviewOp::Statement(
            "select house_age, count(*) from california_housing group by house_age".into(),
        ),
    )];
    let rx = spawn_row_count(housing_source(), chain, || {});
    assert_eq!(rx.recv_timeout(Duration::from_secs(60)).unwrap(), Ok(52));
}

/// A SQL step of the Protocol reading `reads`.
fn sql_step(name: &str, statement: &str, reads: &[&str]) -> GeneratedStep {
    GeneratedStep {
        name: name.into(),
        effect: StepEffect::Sql,
        on: reads.first().map(|r| (*r).to_string()).unwrap_or_default(),
        reads: reads.iter().map(|r| (*r).to_string()).collect(),
        argument: statement.into(),
        extensions: Vec::new(),
    }
}

/// A read runs only the steps its statement reads and theirs, so a step it
/// has no use for, one that fails or one that would run past the deadline,
/// neither refuses nor holds up its preview.
#[test]
fn a_statement_over_the_loaded_table_previews_past_a_failing_step() {
    let _beside = beside_the_others();
    let mut source = housing_source();
    source.steps = vec![
        sql_step("broken", "select * from no_such_table", &["no_such_table"]),
        sql_step("slow", SLOW, &[]),
        GeneratedStep {
            name: "old".into(),
            effect: StepEffect::Operation(KnownOperation::FilterRows),
            on: "california_housing".into(),
            reads: vec!["california_housing".into()],
            argument: "house_age > 28".into(),
            extensions: Vec::new(),
        },
        sql_step(
            "old_by_age",
            "select house_age, count(*) as n from old group by house_age",
            &["old"],
        ),
    ];
    let read = |text: &str| {
        let mut r = TypedReads::new(source.clone(), TYPED_PAUSE, || {});
        let at = Instant::now();
        answer(&mut r, text);
        assert!(
            at.elapsed() < Duration::from_secs(20),
            "{text:?} waited on a step it does not read: {:?}",
            at.elapsed()
        );
        (r.current().cloned(), r.refusal().map(str::to_owned))
    };
    let (over_root, refused) = read(FILTER);
    assert!(over_root.is_some(), "refused: {refused:?}");
    let (over_steps, refused) = read("select * from old_by_age");
    let over_steps = over_steps.unwrap_or_else(|| panic!("refused: {refused:?}"));
    assert_eq!(
        over_steps.page.rows.len(),
        24,
        "the step it reads is made from the step that step reads"
    );
    let (_, refused) = read("select * from broken");
    assert!(
        refused.is_some_and(|r| r.contains("no_such_table")),
        "a statement reading the failing step is refused for it"
    );
}

/// A statement DuckDB cannot parse is refused in DuckDB's words, with no
/// step built for it to read.
#[test]
fn a_statement_that_does_not_parse_is_refused_without_building_a_step() {
    let _beside = beside_the_others();
    let mut source = housing_source();
    source.steps = vec![sql_step(
        "broken",
        "select * from no_such_table",
        &["no_such_table"],
    )];
    let mut r = TypedReads::new(source, TYPED_PAUSE, || {});
    answer(&mut r, "select * from california_housing where");
    let refused = r.refusal().expect("refused").to_owned();
    assert!(
        refused.contains("syntax error"),
        "DuckDB's own words: {refused}"
    );
    assert!(!refused.contains("no_such_table"), "{refused}");
}

/// An answer's rows are profiled after its page lands; an edit stops the
/// profile under way, and coming back to the answered text profiles its rows
/// again without reading its page again.
#[test]
fn an_edit_stops_a_profile_and_coming_back_profiles_again() {
    let _beside = beside_the_others();
    let mut r = reads(TYPED_PAUSE);
    r.hold_profiles(true);
    r.edit(FILTER, Instant::now());
    r.read_now();
    poll_until(&mut r, |r| r.current().is_some(), Duration::from_secs(60));
    assert!(r.profiling(), "the profile waits behind the hold");
    assert_eq!(r.current().unwrap().profile, TypedProfile::Reading);
    r.edit("select 1", Instant::now());
    assert!(!r.profiling(), "the edit stopped the profile");
    assert_eq!(
        r.superseded(),
        0,
        "a stopped profile is not a superseded read"
    );
    assert_eq!(r.shown().unwrap().profile, TypedProfile::Stopped);
    let started = r.started();
    r.hold_profiles(false);
    r.edit(FILTER, Instant::now());
    assert!(
        r.profiling(),
        "back on the answered text, its rows are profiled again"
    );
    assert_eq!(r.current().unwrap().profile, TypedProfile::Reading);
    poll_until(&mut r, |r| !r.profiling(), Duration::from_secs(60));
    assert_eq!(r.started(), started, "the page was not read again");
    let TypedProfile::Read(columns, ..) = &r.current().unwrap().profile else {
        panic!("{:?}", r.current().unwrap().profile);
    };
    let age = columns
        .iter()
        .find(|c| c.column == "house_age")
        .expect("house_age profiled");
    assert_eq!(age.rows, 8_831, "the rows the filter keeps");
}

/// The data file is loaded once for the form: a second statement reads the
/// rows the first one loaded, though the file has since changed, and so does
/// the profile of its rows.
#[test]
fn the_file_is_loaded_once_while_the_form_is_open() {
    let _beside = beside_the_others();
    use_own_preview_gate_on_this_thread();
    let dir = std::env::temp_dir().join(format!("bf_loaded_once_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let data = dir.join("tally.csv");
    std::fs::write(&data, "v\n1\n2\n3\n").expect("the file");
    let source = TypedSource {
        data: data.clone(),
        reader: FileReader::Csv,
        root_table: "tally".into(),
        steps: Vec::new(),
        order: None,
        runner: None,
        shown: Default::default(),
        casts: Vec::new(),
        file_roots: Vec::new(),
        load_extensions: Vec::new(),
        extensions: Default::default(),
    };
    let mut r = TypedReads::new(source, TYPED_PAUSE, || {});
    r.warm_up();
    let count = |r: &TypedReads| -> String {
        let a = r
            .current()
            .unwrap_or_else(|| panic!("refused: {:?}", r.refusal()));
        a.page.rows[0][0].full().to_string()
    };
    answer(&mut r, "select count(*) as n from tally");
    assert_eq!(count(&r), "3");

    std::fs::write(&data, "v\n1\n2\n3\n4\n5\n").expect("the file is rewritten");
    answer(&mut r, "select * from tally where v > 0");
    let rows = r
        .current()
        .expect("the second statement answered")
        .page
        .rows
        .len();
    assert_eq!(rows, 3, "the rows loaded when the form opened");
    poll_until(&mut r, |r| !r.profiling(), Duration::from_secs(60));
    match r.current().map(|a| &a.profile) {
        Some(TypedProfile::Read(columns, ..)) => {
            assert_eq!(columns[0].rows, 3, "the profile reads the loaded rows too");
            assert_eq!(columns[0].max.as_deref(), Some("3"));
        }
        other => panic!("no profile: {other:?}"),
    }
    drop(r);

    // A form opened afterwards loads the file as it is now.
    let mut fresh = TypedReads::new(
        TypedSource {
            data,
            reader: FileReader::Csv,
            root_table: "tally".into(),
            steps: Vec::new(),
            order: None,
            runner: None,
            shown: Default::default(),
            casts: Vec::new(),
            file_roots: Vec::new(),
            load_extensions: Vec::new(),
            extensions: Default::default(),
        },
        TYPED_PAUSE,
        || {},
    );
    answer(&mut fresh, "select count(*) as n from tally");
    assert_eq!(count(&fresh), "5");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A filter whose page is refused, here by an order DuckDB cannot read, still
/// answers with its count, and carries why its rows are not shown.
#[test]
fn a_filter_whose_page_is_refused_says_why() {
    let _beside = beside_the_others();
    let mut source = housing_source();
    source.order = Some("no_such_column".into());
    let mut r = TypedReads::new(source, TYPED_PAUSE, || {});
    answer(&mut r, FILTER);
    let a = r.current().expect("the filter was answered");
    assert_eq!(a.filter_rows, Some(8_831));
    assert!(a.filter_page.is_none());
    let why = a.filter_refused.as_deref().expect("why it was refused");
    assert!(why.contains("no_such_column"), "{why}");
    assert_eq!(answered(FILTER).filter_refused, None);
}

/// What a statement is read as is asked of arc's library, with no process
/// started for it: a runner that would never answer holds up nothing, and the
/// filter is still read as one.
#[cfg(unix)]
#[test]
fn a_filter_is_recognised_without_starting_the_runner() {
    use std::os::unix::fs::PermissionsExt;
    let _beside = beside_the_others();
    let dir = std::env::temp_dir().join(format!("bf-unasked-arc-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder for the script");
    let (script, started) = (dir.join("arc.sh"), dir.join("started"));
    std::fs::write(
        &script,
        format!("#!/bin/sh\ntouch '{}'\nexec sleep 600\n", started.display()),
    )
    .expect("the script writes");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
        .expect("the script is executable");
    let mut source = housing_source();
    source.runner = Some(Runner::at(&script));
    let mut r = TypedReads::new(source, TYPED_PAUSE, || {});
    answer(&mut r, FILTER);
    let a = r.current().expect("the filter was answered");
    assert!(
        matches!(&a.recognised, Recognised::FilterRows { condition, .. } if condition == "house_age > 28"),
        "{:?}",
        a.recognised
    );
    assert!(!started.exists(), "the runner was started");
    drop(r);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Over a copy of a table a run made, the filter's preview page is in the order
/// the run stored the rows, as the applied view of that table is.
#[test]
fn an_unordered_filter_of_a_runs_table_previews_its_stored_order() {
    let _beside = beside_the_others();
    use_own_preview_gate_on_this_thread();
    let dir = std::env::temp_dir().join(format!("bf_stored_filter_{}", std::process::id()));
    let grid = dir.join(".grid");
    std::fs::create_dir_all(&grid).expect("a scratch directory");
    let data = grid.join("tally.csv");
    let body: String = (1..=1000).rev().map(|n| format!("{n}\n")).collect();
    std::fs::write(&data, format!("v\n{body}")).expect("the file");
    let source = TypedSource {
        data,
        reader: FileReader::Csv,
        root_table: "tally".into(),
        steps: Vec::new(),
        order: None,
        runner: Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))),
        shown: Default::default(),
        casts: Vec::new(),
        file_roots: Vec::new(),
        load_extensions: Vec::new(),
        extensions: Default::default(),
    };
    let mut r = TypedReads::new(source, TYPED_PAUSE, || {});
    answer(&mut r, "select * from tally where v <= 900");
    let a = r.current().expect("the filter was answered").clone();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(a.filter_rows, Some(900));
    let page = a.filter_page.as_ref().expect("a page for the filter");
    assert_eq!(
        page.columns.len(),
        1,
        "the page shows only the table's columns"
    );
    let got: Vec<&str> = page.rows.iter().map(|row| row[0].full()).collect();
    let want: Vec<String> = (1..=900)
        .rev()
        .take(got.len())
        .map(|n: u32| n.to_string())
        .collect();
    assert!(got.len() > 10);
    assert_eq!(got, want);
}

/// A statement over a step keeps that step loaded while the text passes
/// through words that do not parse: the file, changed since, is not read again.
#[test]
fn text_that_does_not_parse_leaves_the_loaded_steps_as_they_are() {
    let _beside = beside_the_others();
    let dir = tempfile::tempdir().expect("a scratch directory");
    let data = dir.path().join("tally.csv");
    std::fs::write(&data, "v\n1\n2\n3\n").expect("the file");
    let mut source = housing_source();
    source.data = data.clone();
    source.reader = FileReader::Csv;
    source.root_table = "tally".into();
    source.runner = None;
    source.steps = vec![sql_step(
        "doubled",
        "select v * 2 as w from tally",
        &["tally"],
    )];
    let mut r = TypedReads::new(source, TYPED_PAUSE, || {});
    answer(&mut r, "select * from doubled");
    assert_eq!(r.current().expect("answered").page.rows.len(), 3);

    std::fs::write(&data, "v\n1\n2\n3\n4\n5\n").expect("the file is rewritten");
    answer(&mut r, "select * from doubled where");
    let why = r.refusal().expect("refused").to_owned();
    assert!(why.contains("syntax error"), "DuckDB's own words: {why}");
    answer(&mut r, "select * from doubled where w > 0");
    assert_eq!(
        r.current().expect("answered").page.rows.len(),
        3,
        "the rows loaded before the text stopped parsing"
    );
}

/// The part of the statement at the cursor, the caret after `marker`, read
/// to its profile or refused.
fn part(r: &mut TypedReads, text: &str, marker: &str) {
    let caret = text.find(marker).expect("the marker") + marker.len();
    r.edit(text, Instant::now());
    let until = Instant::now() + Duration::from_secs(60);
    // The part found for earlier text is not the part of this text.
    while r.part().is_none() {
        assert!(Instant::now() < until, "no part found");
        r.caret_at(text, caret);
        r.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    r.ask_part();
    poll_until(r, TypedReads::part_answered, Duration::from_secs(60));
}

/// A part over a step keeps that step loaded while its text passes through
/// words that do not parse, as the statement's own read does.
#[test]
fn a_part_that_does_not_parse_leaves_the_loaded_steps_as_they_are() {
    use brightfield_shell::typed_sql::PartView;
    let _beside = beside_the_others();
    let dir = tempfile::tempdir().expect("a scratch directory");
    let data = dir.path().join("tally.csv");
    std::fs::write(&data, "v\n1\n2\n3\n").expect("the file");
    let mut source = housing_source();
    source.data = data.clone();
    source.reader = FileReader::Csv;
    source.root_table = "tally".into();
    source.runner = None;
    source.steps = vec![sql_step(
        "doubled",
        "select v * 2 as w from tally",
        &["tally"],
    )];
    let mut r = TypedReads::new(source, TYPED_PAUSE, || {});
    let rows = |r: &TypedReads| match r.part_view() {
        Some(PartView::Rows(part)) => part.page.rows.len(),
        _ => panic!("the part's rows are shown"),
    };
    part(
        &mut r,
        "with a as (select * from doubled) select * from a",
        "doubled",
    );
    assert_eq!(rows(&r), 3);

    std::fs::write(&data, "v\n1\n2\n3\n4\n5\n").expect("the file is rewritten");
    part(
        &mut r,
        "with a as (select * from doubled where) select * from a",
        "where",
    );
    part(
        &mut r,
        "with a as (select * from doubled where w > 0) select * from a",
        "w > 0",
    );
    assert_eq!(
        rows(&r),
        3,
        "the rows loaded before the text stopped parsing"
    );
}

/// A refusal is read as soon as the text is, and said once the text has
/// rested, unless the author asked for the read.
#[test]
fn a_refusal_is_said_once_the_text_rests_or_the_author_asks() {
    let _beside = beside_the_others();
    let mut r = reads(TYPED_PAUSE);
    answer(&mut r, FILTER);
    assert_eq!(r.refusal_left(Instant::now()), None, "nothing was refused");
    let t0 = Instant::now();
    r.edit("select * from", t0);
    r.read_now();
    poll_until(&mut r, |r| r.refusal().is_some(), Duration::from_secs(60));
    assert_eq!(r.refusal_left(t0), Some(REFUSAL_PAUSE));
    assert_eq!(r.refusal_left(t0 + REFUSAL_PAUSE), Some(Duration::ZERO));
    r.ask();
    assert_eq!(r.refusal_left(t0), Some(Duration::ZERO), "asked for");
    r.edit("select * from no", t0);
    r.read_now();
    poll_until(&mut r, |r| r.refusal().is_some(), Duration::from_secs(60));
    assert_eq!(
        r.refusal_left(t0),
        Some(REFUSAL_PAUSE),
        "an edit after asking waits again"
    );
}
