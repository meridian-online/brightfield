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

#[test]
fn a_destination_outside_every_allowed_folder_asks_for_its_folder() {
    let managed = edition::current() == Edition::Managed;
    let tmp = tempfile::tempdir().expect("a temp folder");
    let root = tmp.path().canonicalize().expect("its real path");
    let outside = root.join("outside");
    for folder in [&root.join("config"), &outside] {
        std::fs::create_dir_all(folder).expect("a folder");
    }
    // Before anything reads it, so the grant store is this test's own.
    std::env::set_var(
        brightfield_shell::startup::CONFIG_DIR_VAR,
        root.join("config"),
    );

    let asked: Arc<Mutex<Vec<(PathBuf, String)>>> = Arc::default();
    let keep = asked.clone();
    let answers = Arc::new(Mutex::new(vec![true, false]));
    let picked = outside.join("orders.csv");
    let pick = picked.clone();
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
