//! Under reduced motion nothing the toolkit draws moves by itself: the sheet shown while sources
//! are added and the remote storage browser's listing stand still while they wait, and a scroll
//! bar appears at once. Each test draws the same frames with motion on too, where the picture
//! does change, so a wait that was never drawn cannot pass.

use std::sync::Arc;
use std::time::{Duration, Instant};

use brightfield_shell::appearance::Appearance;
use brightfield_shell::design::Mode;
use brightfield_shell::destination_picker::{StorageLayer, LISTING_FOLDER};
use brightfield_shell::open_queue::OpenRequest;
use brightfield_shell::secrets::{CredentialsVault, MemorySecretStore};
use brightfield_shell::storage_browser::{
    StorageCancel, StorageFailure, StorageLister, StorageListing, StorageRequest,
};
use brightfield_shell::window::{Boot, MeridianApp};

use crate::support::harness::{command, press};
use crate::support::operations::OpWindow;
use crate::support::writer::{self, start_writer};

/// One frame as drawn: its shapes, and how soon it asked for the next.
struct Frame {
    picture: String,
    next: Duration,
}

/// Draw `app` at `time` seconds in a window `size` points large.
fn frame(
    ctx: &egui::Context,
    app: &mut MeridianApp,
    size: egui::Vec2,
    time: f64,
    events: Vec<egui::Event>,
) -> Frame {
    let out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            time: Some(time),
            modifiers: if events.is_empty() {
                egui::Modifiers::NONE
            } else {
                command()
            },
            events,
            ..Default::default()
        },
        |ui| app.draw(ui),
    );
    Frame {
        picture: format!("{:?}", out.shapes),
        next: out
            .viewport_output
            .values()
            .map(|v| v.repaint_delay)
            .min()
            .unwrap_or(Duration::MAX),
    }
}

/// Two frames of the wait `win` stands at, part of a second apart, with reduced motion as given.
/// The times are later than any the window has drawn at.
fn two_frames(win: &mut OpWindow, reduced: bool, from: f64) -> [Frame; 2] {
    win.app.set_reduce_motion_override(Some(reduced));
    let size = egui::vec2(1440.0, 900.0);
    for step in 0..4 {
        let _ = frame(
            &win.ctx,
            &mut win.app,
            size,
            from + f64::from(step),
            Vec::new(),
        );
    }
    [4.0, 4.4].map(|at| frame(&win.ctx, &mut win.app, size, from + at, Vec::new()))
}

/// The wait drawn with `words` is still under reduced motion, and moves without it.
fn stands_still_only_under_reduced_motion(win: &mut OpWindow, words: &str) {
    let [first, second] = two_frames(win, true, 10_000.0);
    assert!(
        first.picture.contains(words),
        "the wait is not drawn: {words}"
    );
    assert!(
        first.picture == second.picture,
        "{words}: the picture changed under reduced motion"
    );
    for drawn in [&first, &second] {
        assert!(
            !drawn.next.is_zero(),
            "{words}: asked for another frame at once"
        );
    }

    let [first, second] = two_frames(win, false, 20_000.0);
    assert!(first.picture.contains(words));
    assert!(
        first.picture != second.picture,
        "{words}: the cue does not move with motion on"
    );
}

#[test]
fn the_sheet_over_an_add_stands_still_under_reduced_motion() {
    let mut win = OpWindow::on_own_protocol("with_nulls.csv");
    let second = win.dir().join("second.csv");
    std::fs::write(&second, "id,name\n1,a\n2,b\n").expect("a second CSV");
    win.app.set_opening_protocols_on_a_worker(true);
    win.app.hold_worker_opens(true);
    win.app.open_queue().push(OpenRequest::AddSource(second));
    win.run(Vec::new());
    // Held once read, so that nothing but the cue can change the picture.
    let started = Instant::now();
    while !win.app.worker_open_read() {
        assert!(
            started.elapsed() < Duration::from_secs(120),
            "the add was never read"
        );
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    assert_eq!(win.app.open_overlay(), Some("adding-sources"));
    stands_still_only_under_reduced_motion(&mut win, "Reading the data and checking its columns.");
}

/// A lister that answers only when it is stopped.
struct Waits;

impl StorageLister for Waits {
    fn list(
        &self,
        _: &StorageRequest,
        cancel: &StorageCancel,
    ) -> Result<StorageListing, StorageFailure> {
        while !cancel.is_stopped() {
            std::thread::sleep(Duration::from_millis(5));
        }
        Err(StorageFailure {
            code: "stopped".to_string(),
            message: String::new(),
        })
    }
}

#[test]
fn a_remote_listing_stands_still_under_reduced_motion() {
    let vault = || CredentialsVault::in_memory(Arc::new(MemorySecretStore::new()));
    let mut win = OpWindow::on_copy_of("with_nulls.csv");
    win.app = win
        .app
        .with_descriptions(writer::descriptions())
        .with_credentials_vault(vault())
        .listing_storage_with(Arc::new(Waits));
    win.settle();
    start_writer(&mut win);
    let ctx = win.ctx.clone();
    let modal = win.app.destination_modal_mut().expect("the modal");
    modal.show_layer(StorageLayer::Remote);
    modal.set_remote("s3://bucket/", "orders.csv");
    modal.browse_remote(&vault(), &ctx);
    assert!(modal.is_listing());
    stands_still_only_under_reduced_motion(&mut win, LISTING_FOLDER);
}

/// The frames drawn from the one Preferences opens on, a sixtieth of a second apart, in a
/// window too short to show all of Preferences at once.
fn preferences_opening(reduced: bool) -> Vec<String> {
    let mut app = MeridianApp::headless(Boot::empty(), Mode::Light);
    app.set_reduce_motion_override(Some(reduced));
    let ctx = egui::Context::default();
    let size = egui::vec2(1280.0, 560.0);
    for step in 0..10 {
        let _ = frame(&ctx, &mut app, size, f64::from(step), Vec::new());
    }
    let frames = (0..12)
        .map(|i| {
            let events = if i == 0 {
                vec![press(egui::Key::Comma, command())]
            } else {
                Vec::new()
            };
            let at = 10.0 + f64::from(i) / 60.0;
            frame(&ctx, &mut app, size, at, events).picture
        })
        .collect();
    assert_eq!(app.open_overlay(), Some("preferences"));
    frames
}

#[test]
fn preferences_stops_changing_by_its_second_frame_under_reduced_motion() {
    let changes = |frames: &[String]| -> Vec<usize> {
        (2..frames.len())
            .filter(|&i| frames[i] != frames[i - 1])
            .collect()
    };
    assert_eq!(
        changes(&preferences_opening(true)),
        Vec::<usize>::new(),
        "frames after the second that differ from the one before"
    );
    assert!(
        !changes(&preferences_opening(false)).is_empty(),
        "with motion on, Preferences opens over several frames"
    );
}

#[test]
fn the_toolkits_animation_time_follows_reduced_motion_across_a_theme_change() {
    let mut app = MeridianApp::headless(Boot::empty(), Mode::Light);
    let ctx = egui::Context::default();
    let size = egui::vec2(1280.0, 820.0);
    let mut time = 0.0;
    let mut after = |app: &mut MeridianApp| {
        time += 1.0;
        let _ = frame(&ctx, app, size, time, Vec::new());
        ctx.global_style().animation_time
    };
    let usual = meridian_design::motion::ANIMATION_TIME;
    app.set_reduce_motion_override(Some(false));
    assert_eq!(after(&mut app), usual);
    app.set_reduce_motion_override(Some(true));
    assert_eq!(after(&mut app), 0.0);
    app.set_appearance(Appearance::Dark);
    assert_eq!(after(&mut app), 0.0, "a new theme brought the time back");
    assert_eq!(app.mode(), Mode::Dark);
    app.set_reduce_motion_override(Some(false));
    assert_eq!(after(&mut app), usual);
}
