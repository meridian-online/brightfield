//! The pictures of an `image` mark, end to end: read while the window stays
//! drawn, waited for by an export, left out and counted when they cannot be
//! read, and never asked of the web for a Protocol nobody has trusted.

use std::io::{Cursor, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use brightfield_protocol::layout::Flow;
use brightfield_render::channel::Channel;
use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::{compose_spec_str, Composed};
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};

fn png() -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 30, 30, 255]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("a PNG is written");
    bytes.into_inner()
}

/// A server on this machine. `/a.png` answers with a picture once `open` is
/// set, `/large.png` with 11 MB, `/silent.png` never answers, and anything else
/// is not there.
struct Server {
    address: String,
    open: Arc<AtomicBool>,
    asked: Arc<AtomicUsize>,
}

impl Server {
    fn start(open: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let address = format!("http://{}", listener.local_addr().expect("its address"));
        let open = Arc::new(AtomicBool::new(open));
        let asked = Arc::new(AtomicUsize::new(0));
        let (gate, count) = (Arc::clone(&open), Arc::clone(&asked));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let (gate, count) = (Arc::clone(&gate), Arc::clone(&count));
                std::thread::spawn(move || {
                    let mut request = [0; 4096];
                    let n = stream.read(&mut request).unwrap_or(0);
                    let request = String::from_utf8_lossy(&request[..n]).into_owned();
                    count.fetch_add(1, Ordering::SeqCst);
                    let path = request.split_whitespace().nth(1).unwrap_or("/");
                    let (status, body) = match path {
                        "/a.png" => {
                            while !gate.load(Ordering::SeqCst) {
                                std::thread::sleep(Duration::from_millis(5));
                            }
                            ("200 OK", png())
                        }
                        p if p.starts_with("/burst-") && p.ends_with(".png") => {
                            while !gate.load(Ordering::SeqCst) {
                                std::thread::sleep(Duration::from_millis(5));
                            }
                            let idx: u64 = p
                                .trim_start_matches("/burst-")
                                .trim_end_matches(".png")
                                .parse()
                                .unwrap_or(0);
                            std::thread::sleep(Duration::from_millis(idx * 15));
                            ("200 OK", png())
                        }
                        "/large.png" => ("200 OK", vec![0; 11 * 1024 * 1024]),
                        "/silent.png" => {
                            std::thread::sleep(Duration::from_secs(120));
                            return;
                        }
                        _ => ("404 Not Found", Vec::new()),
                    };
                    let head = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&body);
                });
            }
        });
        Self {
            address,
            open,
            asked,
        }
    }

    /// A chart of one picture for each of `paths`, side by side.
    fn chart(&self, paths: &[&str]) -> String {
        let rows: String = paths
            .iter()
            .enumerate()
            .map(|(i, path)| {
                format!(
                    "    - {{ x: {i}, y: 1, portrait: \"{}{path}\" }}\n",
                    self.address
                )
            })
            .collect();
        format!(
            "data:\n  people:\n{rows}plot:\n  - mark: image\n    data: {{ from: people }}\n    \
             x: x\n    y: y\n    src: portrait\n    r: 12\n"
        )
    }
}

/// The pictures drawn on the page: one draw tag each, the one the renderer's
/// encoding gives a picture.
fn drawn(composed: &Composed) -> usize {
    const PICTURE: u32 = 0x28C;
    let tags = &composed.scene.encoding().draw_tags;
    tags.iter().filter(|tag| tag.0 == PICTURE).count()
}

fn notes(composed: &Composed) -> Vec<String> {
    composed
        .diagnostics
        .notes()
        .into_iter()
        .filter(|note| note.contains("pictures could not be drawn"))
        .map(str::to_string)
        .collect()
}

#[test]
fn an_export_waits_for_its_pictures_and_counts_the_ones_it_leaves_out() {
    let server = Server::start(true);
    let started = Instant::now();
    let composed = compose_spec_str(
        &server.chart(&["/a.png", "/missing.png", "/large.png", "/silent.png"]),
        None,
    )
    .expect("the chart composes");
    assert_eq!(drawn(&composed), 1);
    let notes = notes(&composed);
    assert_eq!(notes.len(), 1);
    assert!(
        notes[0].starts_with("3 of the chart's 4 pictures"),
        "{notes:?}"
    );
    // The server that says nothing holds the export for ten seconds, and no
    // longer.
    assert!(started.elapsed() < Duration::from_secs(25));
}

#[test]
fn an_untrusted_protocols_chart_asks_nothing_of_the_web() {
    let folder = tempfile::tempdir().expect("a folder");
    std::fs::write(folder.path().join("arcform.yaml"), "name: x\n").expect("written");
    let server = Server::start(true);
    let composed = compose_spec_str(&server.chart(&["/a.png"]), Some(folder.path()))
        .expect("the chart composes");
    assert_eq!(drawn(&composed), 0);
    assert_eq!(server.asked.load(Ordering::SeqCst), 0);
    let notes = notes(&composed);
    assert!(
        notes[0].contains("until you trust the Protocol"),
        "{notes:?}"
    );
}

fn frame(app: &mut MeridianApp, ctx: &egui::Context) {
    let _ = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        },
        |ui| app.draw(ui),
    );
}

fn said(app: &MeridianApp) -> bool {
    app.notifications()
        .iter()
        .any(|n| n.title == "Some pictures were not drawn")
}

/// The window draws the chart while its picture is on its way, draws it again
/// once it lands, and says then which it could not draw.
#[test]
fn the_window_draws_a_picture_when_it_lands() {
    let server = Server::start(false);
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("people.yaml");
    std::fs::write(&path, server.chart(&["/a.png", "/missing.png"])).expect("written");
    let boot = Boot::open(path.to_str().expect("utf-8"), Flow::default(), None)
        .expect("the chart opens live");
    let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light);
    let ctx = egui::Context::default();
    for _ in 0..3 {
        frame(&mut app, &ctx);
    }
    assert_eq!(drawn(&app.chart_doc().composed), 0, "nothing has landed");

    server.open.store(true, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(30);
    while drawn(&app.chart_doc().composed) == 0 || !said(&app) {
        assert!(Instant::now() < deadline, "the picture was never drawn");
        std::thread::sleep(Duration::from_millis(10));
        frame(&mut app, &ctx);
    }
    assert_eq!(
        server.asked.load(Ordering::SeqCst),
        2,
        "each is asked for once"
    );
}

/// A chart with nothing missing opened over one with a picture missing takes
/// that chart's banner down with it.
#[test]
fn the_banner_goes_with_the_chart_it_is_about() {
    let server = Server::start(true);
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("people.yaml");
    std::fs::write(&path, server.chart(&["/missing.png"])).expect("written");
    let boot = Boot::open(path.to_str().expect("utf-8"), Flow::default(), None)
        .expect("the chart opens live");
    let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light);
    let ctx = egui::Context::default();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !said(&app) {
        assert!(Instant::now() < deadline, "the picture was never missed");
        std::thread::sleep(Duration::from_millis(10));
        frame(&mut app, &ctx);
    }
    let whole = compose_spec_str(&server.chart(&["/a.png"]), None).expect("the chart composes");
    app.open_chart(whole);
    for _ in 0..3 {
        frame(&mut app, &ctx);
    }
    assert!(!said(&app));
}

/// A map of pictures alone is laid out as a map of any other mark placed by a
/// point: a unit as long up as across, and no axes numbered in the projection's
/// own units.
#[test]
fn a_map_of_pictures_is_laid_out_as_any_map() {
    let chart = |mark: &str| {
        compose_spec_str(
            &format!(
                "data:\n  t:\n    - {{ lon: -20, lat: 0, p: \"./none.png\" }}\n    \
                 - {{ lon: 100, lat: 20, p: \"./none.png\" }}\nplot:\n  - mark: {mark}\n    \
                 data: {{ from: t }}\n    x: lon\n    y: lat\nprojectionType: mercator\n\
                 width: 500\nheight: 300\n"
            ),
            None,
        )
        .expect("the chart composes")
    };
    let (pictures, vectors) = (chart("image\n    src: p"), chart("vector"));
    for channel in [Channel::X, Channel::Y] {
        let scale = |c: &Composed| format!("{:?}", c.plots[0].scales.get(channel));
        assert!(scale(&pictures).contains("Linear"));
        assert_eq!(scale(&pictures), scale(&vectors));
    }
    let words = |c: &Composed| c.scene.encoding().resources.glyph_runs.len();
    assert_eq!(words(&pictures), words(&vectors));
}

/// Opening the Change section over an `image` mark chart reuses the page's
/// picture store rather than issuing duplicate requests, draws no missing-picture
/// note once the page's picture has landed, and redraws thumbnails when a
/// still-loading picture finishes landing.
#[test]
fn the_change_section_draws_a_charts_pictures_without_asking_again() {
    use crate::support::scenes::Window;
    use brightfield_shell::outcomes::Part;

    let server = Server::start(false);
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("people.yaml");
    std::fs::write(&path, server.chart(&["/a.png"])).expect("written");
    let mut boot = Boot::open(path.to_str().expect("utf-8"), Flow::default(), None)
        .expect("the chart opens live");
    boot.stacked_tiles = Some(0);
    let mut win = Window::open_with_runner(boot, None);
    assert_eq!(
        drawn(&win.app.chart_doc().composed),
        0,
        "picture still held back"
    );

    // Open the Change section via Shift+E while the page's picture is still in flight.
    win.app.focus_pane(brightfield_workbench::PaneKey::new(
        brightfield_shell::app::CHART,
    ));
    win.settle();
    win.press("shift-e");
    let change = win.app.change_section().expect("Change section opened");
    let space_chip = change
        .drawn()
        .parts
        .iter()
        .find(|(p, _)| *p == Part::Space)
        .expect("Space part chip")
        .1
        .center();
    // Switch to Space so outcomes keep the image mark intact (e.g. grid/title).
    win.click(space_chip);
    win.settle();

    let outcome_id = {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            win.settle();
            if let Some(change) = win.app.change_section() {
                if let Some((id, _, _)) = change
                    .drawn()
                    .rows
                    .iter()
                    .find(|(id, _, _)| change.picture_of(id).is_some())
                {
                    break id.clone();
                }
            }
            assert!(Instant::now() < deadline, "thumbnail never composed");
            std::thread::sleep(Duration::from_millis(10));
        }
    };

    assert_eq!(
        drawn(
            win.app
                .change_section()
                .unwrap()
                .picture_of(&outcome_id)
                .unwrap()
        ),
        0,
        "thumbnail has no portrait before it lands"
    );
    assert_eq!(
        server.asked.load(Ordering::SeqCst),
        1,
        "Change section thumbnails sent no extra requests while picture was pending"
    );

    // Now let the picture land on the live page; thumbnails must redraw with it
    // without issuing any new HTTP request.
    server.open.store(true, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        win.settle();
        let page_drawn = drawn(&win.app.chart_doc().composed);
        let thumb = win
            .app
            .change_section()
            .and_then(|c| c.picture_of(&outcome_id));
        if page_drawn == 1 && thumb.is_some_and(|t| drawn(t) == 1) {
            let thumb = thumb.unwrap();
            assert!(
                notes(thumb).is_empty(),
                "thumbnail should report no missing pictures: {:?}",
                notes(thumb)
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "thumbnail never redrew after picture landed (page_drawn={page_drawn})"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        server.asked.load(Ordering::SeqCst),
        1,
        "re-drawing Change section thumbnails added zero HTTP requests"
    );
}

/// Landing several pictures in quick succession neither blanks already-drawn
/// Change section thumbnails nor starts a new batch per landing.
#[test]
fn landing_many_pictures_keeps_thumbnails_drawn_and_batches_recomposition() {
    use crate::support::scenes::Window;
    use brightfield_shell::outcomes::Part;

    let server = Server::start(false);
    let paths: Vec<String> = (0..8).map(|i| format!("/burst-{i}.png")).collect();
    let path_refs: Vec<&str> = paths.iter().map(String::as_str).collect();
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("burst.yaml");
    std::fs::write(&path, server.chart(&path_refs)).expect("written");
    let mut boot = Boot::open(path.to_str().expect("utf-8"), Flow::default(), None)
        .expect("the chart opens live");
    boot.stacked_tiles = Some(0);
    let mut win = Window::open_with_runner(boot, None);

    win.app.focus_pane(brightfield_workbench::PaneKey::new(
        brightfield_shell::app::CHART,
    ));
    win.settle();
    win.press("shift-e");
    let space_chip = win
        .app
        .change_section()
        .expect("Change section opened")
        .drawn()
        .parts
        .iter()
        .find(|(p, _)| *p == Part::Space)
        .expect("Space part chip")
        .1
        .center();
    win.click(space_chip);
    win.settle();

    let outcome_id = {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            win.settle();
            if let Some(change) = win.app.change_section() {
                if let Some((id, _, _)) = change
                    .drawn()
                    .rows
                    .iter()
                    .find(|(id, _, _)| change.picture_of(id).is_some())
                {
                    break id.clone();
                }
            }
            assert!(
                Instant::now() < deadline,
                "initial thumbnail never composed"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let batches_before = win.app.change_section().unwrap().picture_batches_started();

    // Release all 8 staggered pictures; verify the already-drawn thumbnail stays
    // present on every frame and final redraw includes all 8 with far fewer
    // batches than landings.
    server.open.store(true, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        win.settle();
        let change = win.app.change_section().expect("Change section open");
        let thumb = change
            .picture_of(&outcome_id)
            .expect("already-drawn thumbnail must never blank out while pictures land");
        if drawn(&win.app.chart_doc().composed) == 8 && drawn(thumb) == 8 {
            assert!(
                notes(thumb).is_empty(),
                "final thumbnail should report no missing pictures: {:?}",
                notes(thumb)
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "thumbnail never redrew with all 8 pictures (page={}, thumb={})",
            drawn(&win.app.chart_doc().composed),
            drawn(thumb)
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    let batches_added =
        win.app.change_section().unwrap().picture_batches_started() - batches_before;
    assert!(
        batches_added <= 3,
        "8 staggered landings should coalesce into at most 3 thumbnail batches, got {batches_added}"
    );
    assert_eq!(
        server.asked.load(Ordering::SeqCst),
        8,
        "each of the 8 pictures was requested only once"
    );
}
