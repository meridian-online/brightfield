//! A step that writes a file, saved and then edited in place.
//!
//! Saving one that writes to an object store names the credential set it was made
//! with: an entry under the Protocol file's `secrets:` that lists environment
//! variables, each bound on this computer to a slot of the set. No secret's value is
//! written. **Edit step** on the saved step opens it in its form again, and saving
//! rewrites the step through arc where it stands.
//!
//! The form is a stand-in over arc's own `write-delimited`
//! ([`crate::support::sink`]). The vault is in memory, so no test reads the
//! system's store.

use std::collections::BTreeMap;
use std::sync::Arc;

use brightfield_shell::destination_picker as picker;
use brightfield_shell::generated::SINK_NOT_IN_A_FORM;
use brightfield_shell::secrets::{CredentialsVault, GroupTemplate, MemorySecretStore};
use brightfield_shell::sink_secret::NOT_DECLARED_TITLE;
use brightfield_workbench::RunState;

use crate::support::operations::OpWindow;
use crate::support::sink::{self, WRITE_DELIMITED_FORM};

/// A secret no file may hold.
const SECRET_VALUE: &str = "s3cr3t-value-never-written";

/// A vault holding one S3 set, and that set's id.
fn vault_with_s3() -> (CredentialsVault, String) {
    let mut vault = CredentialsVault::in_memory(Arc::new(MemorySecretStore::new()));
    let slots = BTreeMap::from([
        ("key_id".to_string(), "AKIAEXAMPLE".to_string()),
        ("secret".to_string(), SECRET_VALUE.to_string()),
    ]);
    let entry = vault
        .add_group("Team bucket", GroupTemplate::S3R2, &slots)
        .expect("the set is saved");
    (vault, entry.id)
}

/// A window on a data file that offers the stand-in form, with one S3 set saved.
fn window() -> (OpWindow, String) {
    let (vault, id) = vault_with_s3();
    let mut win = OpWindow::on_copy_of("with_nulls.csv");
    win.app = win
        .app
        .with_descriptions(sink::descriptions())
        .with_operation_slot(&WRITE_DELIMITED_FORM)
        .with_credentials_vault(vault);
    win.settle();
    (win, id)
}

/// Make a step that writes to `address` with the set `credential`, and keep it.
fn keep_remote(win: &mut OpWindow, address: &str, name: &str, credential: &str) {
    sink::start(win);
    let modal = win.app.destination_modal_mut().expect("the modal");
    modal.show_layer(picker::StorageLayer::Remote);
    modal.set_remote(address, name);
    modal.pick_credential(Some(credential.to_string()));
    win.settle();
    win.click_text(picker::CONTINUE);
    win.settle();
    assert_eq!(
        win.making().expect("the form opens").value("path"),
        Some(&*format!("{address}{name}"))
    );
}

/// Make a step that writes to the default path inside the folder.
fn start_local(win: &mut OpWindow) {
    sink::start(win);
    win.key(egui::Key::Enter);
    win.settle();
    assert!(win.making().is_some(), "{:?}", win.said());
}

/// Cmd+S, and wait for what it started.
fn cmd_s(win: &mut OpWindow) {
    win.key_with(egui::Key::S, egui::Modifiers::COMMAND);
    for _ in 0..200 {
        win.settle();
        if win.making().is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    win.settle();
}

fn manifest(win: &OpWindow) -> arc::spec::Manifest {
    arc::spec::Manifest::load(win.dir()).expect("the Protocol file reads")
}

/// The `secrets:` the saved step `step` names.
fn step_secrets(win: &OpWindow, step: &str) -> Vec<String> {
    manifest(win)
        .top_level_steps()
        .iter()
        .find(|held| held.name == step)
        .unwrap_or_else(|| panic!("no step {step}"))
        .secrets
        .clone()
}

/// The saved steps that write a file.
fn writers(win: &OpWindow) -> Vec<String> {
    win.manifest_steps()
        .into_iter()
        .filter(|step| win.model_of(step).contains("COPY"))
        .collect()
}

fn no_file_holds_the_secret(win: &OpWindow) {
    for (path, bytes) in win.snapshot() {
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains(SECRET_VALUE), "{}", path.display());
    }
}

/// Run the Protocol and wait for the run to land.
fn run(win: &mut OpWindow) {
    assert!(win.app.run_protocol(&win.ctx), "{}", win.banners());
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
}

/// Open **Edit step** on `step`, and wait for its first read.
fn edit(win: &mut OpWindow, step: &str) {
    let ctx = win.ctx.clone();
    assert!(win.app.start_edit_step(step, &ctx), "{:?}", win.said());
    win.settle();
    assert!(win.making().is_some(), "{:?}", win.said());
}

#[test]
fn remote_sink_save_synthesises_and_reuses_manifest_secret_and_protocol_bindings() {
    let (mut win, id) = window();
    keep_remote(&mut win, "s3://bucket/exports/", "orders.csv", &id);
    cmd_s(&mut win);
    assert!(
        !win.banners().contains(NOT_DECLARED_TITLE),
        "{}",
        win.banners()
    );

    let steps = writers(&win);
    assert_eq!(
        steps.len(),
        1,
        "{:?} {:?}",
        win.manifest_steps(),
        win.said()
    );
    let named = step_secrets(&win, &steps[0]);
    assert_eq!(named.len(), 1, "the step names one entry");

    // The entry lists a variable for each slot of the set, and holds no value.
    let held = manifest(&win);
    assert_eq!(held.secrets.len(), 1);
    let entry = &held.secrets[&named[0]];
    assert_eq!(entry.r#type, arc::spec::ServiceSecretType::S3);
    let slots: Vec<&str> = entry.env.keys().map(String::as_str).collect();
    assert_eq!(slots, ["key_id", "secret"]);
    no_file_holds_the_secret(&win);

    // Each variable is bound, for this Protocol, to its slot of the set.
    let bindings = win
        .app
        .credentials_vault()
        .bindings_for_protocol(win.dir())
        .expect("the Protocol has bindings")
        .clone();
    for (slot, variable) in &entry.env {
        let bound = bindings.get(variable).expect("the variable is bound");
        assert_eq!(bound.entry_id, id);
        assert_eq!(bound.slot.as_deref(), Some(slot.as_str()));
    }
    assert_eq!(bindings.len(), 2);

    // A second step made with the same set names the same entry, and adds none.
    let table = win.table();
    win.show_grid_of(&table);
    keep_remote(&mut win, "s3://bucket/exports/", "again.csv", &id);
    cmd_s(&mut win);
    let steps = writers(&win);
    assert_eq!(steps.len(), 2, "{:?}", win.said());
    assert_eq!(step_secrets(&win, &steps[1]), named);
    assert_eq!(manifest(&win).secrets.len(), 1);
    let bindings = win.app.credentials_vault().bindings_for_protocol(win.dir());
    assert_eq!(bindings.map(BTreeMap::len), Some(2));
    no_file_holds_the_secret(&win);
}

#[test]
fn saved_sink_edit_updates_in_place_marks_stale_and_clears_secrets_when_switched_to_local() {
    let (mut win, id) = window();
    start_local(&mut win);
    cmd_s(&mut win);
    let steps = win.manifest_steps();
    let step = writers(&win).pop().expect("the step is saved");
    let local = "exports/with_nulls.csv";
    assert!(win.model_of(&step).contains(local));
    run(&mut win);
    assert!(win.dir().join(local).is_file(), "{}", win.banners());
    assert_eq!(win.app.protocol_model().step_stale_state(&step), None);

    // Edit step opens the saved step's values in its form, and writes nothing.
    let before = win.snapshot();
    edit(&mut win, &step);
    assert_eq!(win.making().expect("open").value("path"), Some(local));
    assert_eq!(win.snapshot(), before);

    // Esc leaves the step as it was.
    win.key(egui::Key::Escape);
    win.settle();
    assert!(win.making().is_none());
    assert_eq!(win.snapshot(), before);

    // Saved with another path, the step keeps its name and place, and its last
    // run's file is out of date.
    edit(&mut win, &step);
    win.app
        .chart_doc_mut()
        .making_mut()
        .expect("open")
        .draft
        .set("path", "exports/renamed.csv".to_string());
    cmd_s(&mut win);
    assert!(win.making().is_none(), "{:?}", win.said());
    assert_eq!(win.manifest_steps(), steps);
    assert!(win.model_of(&step).contains("exports/renamed.csv"));
    assert!(!win.model_of(&step).contains(local));
    assert_eq!(
        win.app.protocol_model().step_stale_state(&step),
        Some(RunState::StaleOwnEdit)
    );
    assert!(step_secrets(&win, &step).is_empty());

    // Sent to a store with a saved set, it names that set's entry.
    edit(&mut win, &step);
    win.click_text(picker::BROWSE_REMOTE);
    win.settle();
    let modal = win.app.destination_modal_mut().expect("the modal");
    modal.set_remote("s3://bucket/exports/", "orders.csv");
    modal.pick_credential(Some(id.clone()));
    win.settle();
    win.click_text(picker::CONTINUE);
    win.settle();
    cmd_s(&mut win);
    assert!(win.making().is_none(), "{:?}", win.said());
    assert_eq!(win.manifest_steps(), steps);
    assert!(win
        .model_of(&step)
        .contains("s3://bucket/exports/orders.csv"));
    let named = step_secrets(&win, &step);
    assert_eq!(named.len(), 1);
    no_file_holds_the_secret(&win);

    // Opened again, it holds the set it was saved with, and saving it unchanged
    // keeps the entry.
    edit(&mut win, &step);
    let making = win.app.making().expect("open").clone();
    assert_eq!(
        making.credential_for("s3://bucket/exports/orders.csv"),
        Some(id.as_str())
    );
    cmd_s(&mut win);
    assert_eq!(step_secrets(&win, &step), named);

    // Brought back to this computer, the step names no entry, and the Protocol
    // file keeps its own for another step to read.
    edit(&mut win, &step);
    win.app
        .chart_doc_mut()
        .making_mut()
        .expect("open")
        .draft
        .set("path", local.to_string());
    cmd_s(&mut win);
    assert!(win.making().is_none(), "{:?}", win.said());
    assert!(step_secrets(&win, &step).is_empty());
    assert!(win.model_of(&step).contains(local));
    assert_eq!(manifest(&win).secrets.len(), 1);
    assert_eq!(win.manifest_steps(), steps);
}

#[test]
fn hand_edited_saved_sink_opens_read_only_in_operation_panel() {
    let (mut win, _) = window();
    start_local(&mut win);
    cmd_s(&mut win);
    let step = writers(&win).pop().expect("the step is saved");

    // Changed outside the form, the model is no longer the one arc wrote.
    let file = manifest(&win)
        .top_level_steps()
        .iter()
        .find(|held| held.name == step)
        .and_then(|held| held.sql.clone())
        .expect("a SQL step");
    let path = win.dir().join(file);
    // The record arc wrote is left as it was, so only the statement differs from it.
    let edited: Vec<String> = std::fs::read_to_string(&path)
        .expect("the model reads")
        .lines()
        .map(|line| match line.starts_with("--") {
            true => line.to_string(),
            false => line.replace("exports/with_nulls.csv", "exports/by_hand.csv"),
        })
        .collect();
    let edited = edited.join("\n");
    assert!(edited.contains("exports/by_hand.csv"));
    std::fs::write(&path, edited).expect("the model writes");

    let before = win.snapshot();
    let ctx = win.ctx.clone();
    assert!(!win.app.start_edit_step(&step, &ctx));
    win.settle();
    assert!(
        win.making().is_none(),
        "no form opens over SQL arc did not write"
    );
    assert_eq!(win.said().as_deref(), Some(SINK_NOT_IN_A_FORM));
    assert_eq!(win.snapshot(), before);
}

#[test]
fn a_step_saved_without_credentials_keeps_its_warning_when_another_step_is_saved() {
    // An R2 set with an endpoint and no account ID lists a bucket, and cannot be
    // written down for a run.
    let (mut vault, good) = vault_with_s3();
    let slots = BTreeMap::from([
        ("key_id".to_string(), "k".to_string()),
        ("secret".to_string(), SECRET_VALUE.to_string()),
        ("endpoint".to_string(), "https://r2.example".to_string()),
    ]);
    let lacking = vault
        .add_group("Half R2", GroupTemplate::S3R2, &slots)
        .expect("the set is saved")
        .id;
    let mut win = OpWindow::on_copy_of("with_nulls.csv");
    win.app = win
        .app
        .with_descriptions(sink::descriptions())
        .with_operation_slot(&WRITE_DELIMITED_FORM)
        .with_credentials_vault(vault);
    win.settle();

    keep_remote(&mut win, "r2://bucket/exports/", "orders.csv", &lacking);
    cmd_s(&mut win);
    let first = writers(&win).pop().expect("the step is saved all the same");
    assert!(step_secrets(&win, &first).is_empty());
    assert!(manifest(&win).secrets.is_empty());
    let banners = win.banners();
    assert!(banners.contains(NOT_DECLARED_TITLE), "{banners}");
    assert!(banners.contains(&first), "{banners}");

    // Another step saved with its credentials takes down no warning but its own.
    let table = win.table();
    win.show_grid_of(&table);
    keep_remote(&mut win, "s3://bucket/exports/", "again.csv", &good);
    cmd_s(&mut win);
    assert_eq!(writers(&win).len(), 2, "{:?}", win.said());
    assert_eq!(manifest(&win).secrets.len(), 1);
    let banners = win.banners();
    assert!(banners.contains(NOT_DECLARED_TITLE), "{banners}");
    assert!(banners.contains(&first), "{banners}");
}

#[test]
fn a_refused_edit_leaves_no_entry_or_binding_behind() {
    let (mut win, id) = window();
    start_local(&mut win);
    cmd_s(&mut win);
    let step = writers(&win).pop().expect("the step is saved");

    // The form is opened on the step and sent to a store with a saved set.
    edit(&mut win, &step);
    win.click_text(picker::BROWSE_REMOTE);
    win.settle();
    let modal = win.app.destination_modal_mut().expect("the modal");
    modal.set_remote("s3://bucket/exports/", "orders.csv");
    modal.pick_credential(Some(id));
    win.settle();
    win.click_text(picker::CONTINUE);
    win.settle();

    // Its SQL is then changed by hand, so arc refuses to write over it.
    let file = manifest(&win)
        .top_level_steps()
        .iter()
        .find(|held| held.name == step)
        .and_then(|held| held.sql.clone())
        .expect("a SQL step");
    let path = win.dir().join(file);
    let edited = std::fs::read_to_string(&path).expect("the model reads") + "\n-- by hand\n";
    std::fs::write(&path, edited.replace("COPY", "copy")).expect("the model writes");
    let before = win.snapshot();

    win.key_with(egui::Key::S, egui::Modifiers::COMMAND);
    win.settle();
    assert!(win.making().is_some(), "the form stays open");
    let said = win.said().unwrap_or_default();
    assert!(said.starts_with("Could not save"), "{said}");
    assert_eq!(win.snapshot(), before, "a refused save changed a file");
    assert!(manifest(&win).secrets.is_empty());
    let bindings = win.app.credentials_vault().bindings_for_protocol(win.dir());
    assert!(bindings.is_none_or(BTreeMap::is_empty), "{bindings:?}");
}
