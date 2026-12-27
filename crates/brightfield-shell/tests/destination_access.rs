//! A step that writes outside every folder Brightfield may use asks for that
//! folder as its path is picked, so that a later run can write there.
//!
//! The tests run in either edition's build and check the half that applies: the
//! full edition asks for nothing.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use brightfield_shell::destination_picker as picker;
use brightfield_shell::edition::{self, Edition};
use brightfield_shell::grants;

use crate::support::operations::OpWindow;
use crate::support::writer::{self, start_writer};

/// The folders asked for, each with why.
type Asked = Arc<Mutex<Vec<(PathBuf, String)>>>;

/// A window with the Destination modal open, whose panel answers `orders.csv` in the
/// folder also given back, and whose folder asks are answered from `answers`, the last
/// first.
fn window(tmp: &Path, answers: Vec<bool>) -> (OpWindow, PathBuf, Asked) {
    let root = tmp.canonicalize().expect("its real path");
    let outside = root.join("outside");
    for folder in [&root.join("config"), &outside] {
        std::fs::create_dir_all(folder).expect("a folder");
    }
    // Before anything reads it, so the grant store is this test's own.
    std::env::set_var(
        brightfield_shell::startup::CONFIG_DIR_VAR,
        root.join("config"),
    );

    let asked = Asked::default();
    let keep = asked.clone();
    let answers = Mutex::new(answers);
    let pick = outside.join("orders.csv");
    let mut win = OpWindow::on_copy_of("with_nulls.csv");
    win.app = win
        .app
        .with_descriptions(writer::descriptions())
        .asking_destinations_with(Box::new(move |_: &Path, _: &str, _| Some(pick.clone())))
        .asking_grants_with(Box::new(move |folder: &Path, why: &str| {
            keep.lock()
                .unwrap()
                .push((folder.to_path_buf(), why.to_string()));
            let allow = answers.lock().unwrap().pop().unwrap_or(false);
            allow.then(|| folder.to_path_buf())
        }));
    win.settle();
    start_writer(&mut win);
    (win, outside, asked)
}

#[test]
fn a_destination_outside_every_allowed_folder_asks_for_its_folder() {
    let managed = edition::current() == Edition::Managed;
    let tmp = tempfile::tempdir().expect("a temp folder");
    let (mut win, outside, asked) = window(tmp.path(), vec![true, false]);
    let picked = outside.join("orders.csv");

    // The first ask is cancelled and the second allowed; the path stays either way.
    for asks in 1..=2 {
        win.click_text(picker::BROWSE);
        win.settle();
        let modal = win.app.destination_modal_mut().expect("the modal stays up");
        assert_eq!(modal.local_path(), picked.to_string_lossy());
        let asked = asked.lock().unwrap();
        assert_eq!(asked.len(), if managed { asks } else { 0 }, "{asked:?}");
        for (folder, why) in asked.iter() {
            assert_eq!(folder, &outside);
            assert!(why.contains("allow access"), "{why}");
        }
    }
    let still_needed = grants::store().needs(&[picked]);
    assert!(still_needed.is_empty(), "{still_needed:?}");

    // Allowed once, it is not asked for again.
    win.click_text(picker::BROWSE);
    assert_eq!(asked.lock().unwrap().len(), if managed { 2 } else { 0 });
}

#[test]
fn a_typed_destination_asks_for_its_folder_on_continue_and_a_picked_one_only_once() {
    let managed = edition::current() == Edition::Managed;
    let tmp = tempfile::tempdir().expect("a temp folder");
    let (mut win, outside, asked) = window(tmp.path(), vec![false, false]);
    let count = || asked.lock().unwrap().len();

    // Picked, its ask cancelled, then taken: Continue does not ask over again.
    win.click_text(picker::BROWSE);
    win.settle();
    assert_eq!(count(), usize::from(managed));
    win.click_text(picker::CONTINUE);
    win.settle();
    assert_eq!(count(), usize::from(managed), "asked twice for one pick");
    assert_eq!(win.app.open_overlay(), None);

    // Typed over the path it holds, it is first asked for on Continue.
    start_writer(&mut win);
    let typed = outside.join("typed.csv");
    win.key_with(egui::Key::A, egui::Modifiers::COMMAND);
    win.type_text(&typed.to_string_lossy());
    let modal = win.app.destination_modal_mut().expect("the modal");
    assert_eq!(modal.local_path(), typed.to_string_lossy());
    assert_eq!(count(), usize::from(managed), "asked while typing");
    win.click_text(picker::CONTINUE);
    win.settle();
    assert_eq!(count(), if managed { 2 } else { 0 });
    // A cancelled ask keeps the path.
    let draft = win.making().expect("the form opens");
    assert_eq!(draft.value("target"), Some(&*typed.to_string_lossy()));
}

#[test]
fn store_pre_run_check_asks_grant_for_ungranted_outside_local_sink() {
    use crate::support::sink::{self, WRITE_DELIMITED_FORM};
    let managed = edition::current() == Edition::Managed;
    let tmp = tempfile::tempdir().expect("a temp folder");
    let root = tmp.path().canonicalize().expect("its real path");
    let outside = root.join("outside");
    for folder in [&root.join("config"), &outside] {
        std::fs::create_dir_all(folder).expect("a folder");
    }
    std::env::set_var(
        brightfield_shell::startup::CONFIG_DIR_VAR,
        root.join("config"),
    );
    let asked = Asked::default();
    let keep = asked.clone();
    // The pick's ask and the first Run's are cancelled, the second Run's is answered
    // with another folder, and the third's allowed.
    let elsewhere = root.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).expect("a folder");
    let answers = Mutex::new(vec![Some(outside.clone()), Some(elsewhere), None, None]);
    let pick = outside.join("orders.csv");
    let picked = pick.clone();
    let mut win = OpWindow::on_copy_of("with_nulls.csv");
    win.app = win
        .app
        .with_descriptions(sink::descriptions())
        .with_operation_slot(&WRITE_DELIMITED_FORM)
        .asking_destinations_with(Box::new(move |_: &Path, _: &str, _| Some(pick.clone())))
        .asking_grants_with(Box::new(move |folder: &Path, why: &str| {
            keep.lock()
                .unwrap()
                .push((folder.to_path_buf(), why.to_string()));
            answers.lock().unwrap().pop().flatten()
        }));
    win.settle();
    let count = || asked.lock().unwrap().len();

    // A step that writes outside the folder is saved without access to where it writes.
    sink::start(&mut win);
    win.click_text(picker::BROWSE);
    win.settle();
    win.click_text(picker::CONTINUE);
    win.settle();
    assert!(win.making().is_some(), "{:?}", win.said());
    win.key_with(egui::Key::S, egui::Modifiers::COMMAND);
    for _ in 0..200 {
        win.settle();
        if win.making().is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    win.settle();
    assert!(
        win.manifest_steps()
            .iter()
            .any(|step| win.model_of(step).contains("orders.csv")),
        "{:?} {:?}",
        win.manifest_steps(),
        win.said()
    );
    assert_eq!(count(), usize::from(managed));

    let land = |win: &mut OpWindow| {
        let started = std::time::Instant::now();
        loop {
            win.settle();
            if !win.app.run_outstanding() {
                break;
            }
            assert!(started.elapsed().as_secs() < 120, "the run never landed");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        win.settle();
    };

    if managed {
        // Run asks for the folder before arc starts, and a folder not allowed leaves the
        // run unstarted, saying what it needs.
        win.app.run_protocol(&win.ctx);
        land(&mut win);
        assert_eq!(count(), 2);
        assert!(!picked.exists(), "the run started without the folder");
        let banners = win.banners();
        assert!(
            banners.contains(brightfield_shell::window::RUN_NEEDS_FOLDER),
            "{banners}"
        );
        assert!(banners.contains("Allow access"), "{banners}");
        {
            let asked = asked.lock().unwrap();
            let (folder, why) = asked.last().expect("an ask");
            assert_eq!(folder, &outside);
            assert!(why.contains("allow access"), "{why}");
        }

        // The panel takes any folder. One that does not hold the file leaves the run
        // unstarted all the same.
        win.app.run_protocol(&win.ctx);
        land(&mut win);
        assert_eq!(count(), 3);
        assert!(
            !picked.exists(),
            "the run started with another folder allowed"
        );
        assert!(
            win.banners()
                .contains(brightfield_shell::window::RUN_NEEDS_FOLDER),
            "{}",
            win.banners()
        );
    }

    // Allowed, or in an edition that needs no asking, the run goes on and writes the file.
    win.app.run_protocol(&win.ctx);
    land(&mut win);
    assert_eq!(count(), if managed { 4 } else { 0 });
    assert!(picked.is_file(), "{}", win.banners());
    assert!(
        !win.banners()
            .contains(brightfield_shell::window::RUN_NEEDS_FOLDER),
        "{}",
        win.banners()
    );

    // Allowed once, a later Run does not ask.
    win.app.run_protocol(&win.ctx);
    land(&mut win);
    assert_eq!(count(), if managed { 4 } else { 0 });
}

#[test]
fn a_path_from_the_home_folder_is_not_in_the_apps_container() {
    let tmp = tempfile::tempdir().expect("a temp folder");
    let container = tmp
        .path()
        .join("Library/Containers/online.example.app/Data");
    let before = std::env::var_os("HOME");
    std::env::set_var("HOME", &container);
    let typed = picker::outside_protocol("~/a.csv", None);
    let opens_on = picker::browse_from(None);
    let moved_to = brightfield_shell::rename::resolve_location("~/Work", Path::new("/p"));
    match before {
        Some(home) => std::env::set_var("HOME", home),
        None => std::env::remove_var("HOME"),
    }
    assert_eq!(typed, Some(tmp.path().join("a.csv")));
    assert_eq!(opens_on, tmp.path().join("Downloads"));
    assert_eq!(moved_to, tmp.path().join("Work"));
}
