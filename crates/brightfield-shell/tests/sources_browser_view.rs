//! **The sources browser, drawn**: by click as well as by key, its foot naming the keys of the
//! column that holds them, its previews read off the frame thread, and its colours the window's
//! theme in both modes. And the window around it: New Protocol, `A` and Add source… open it. A
//! folder holding two or more non-`.json` data files opens the Add sources list on its own files
//! first (whether or not any tables join, from the picker and from a drop alike, and even when its
//! parent cannot be listed), a folder with one such file skips the list, and the ticked files load
//! into the Protocol with the joins accepted on its canvas.
//!
//! The view's tests draw a [`Sheet`] into a plain context over folders of this file's own, with
//! previews that answer at once or wait for the test. The window's tests run a headless window
//! with the `brightfield-shell` binary cargo built as its runner, and dovetail run by it. The
//! config directory, the Protocols folder and arc's directories point at a scratch folder of this
//! file's before anything reads them, so nothing is written under the home directory.
//!
//! Regenerate the baselines with `UPDATE_SNAPSHOTS=1 cargo test -p brightfield-shell --test shell
//! sources_browser_view::`.

use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::support::harness::{button as button_at, runner};
use brightfield_shell::design::{self, Mode};
use brightfield_shell::open_queue::OpenRequest;
use brightfield_shell::sources_browser::{Browser, Disk, Effect, Pane, Place, ProposedJoin};
use brightfield_shell::sources_browser_view::{
    self as view, Page, Previews, ProposeJoins, ReadPage, Sheet, Shown,
};
use brightfield_shell::window::{Boot, MeridianApp};

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root =
            std::env::temp_dir().join(format!("bf-sources-browser-view-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols", "input", "places"] {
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

const QUAKES: &str = "id,magnitude,region\n1,4.5,north\n2,5.1,south\n3,3.9,north\n";
const CUSTOMERS: &str = "id,name\n1,Ada\n2,Bo\n3,Cy\n";
const ORDERS: &str = "id,customer_id\n10,1\n11,2\n12,3\n";

/// The folder the view's tests browse, made once and read only: `shop/` holding two CSVs, a
/// file Brightfield does not read, and a CSV.
fn data() -> &'static Path {
    static DATA: OnceLock<PathBuf> = OnceLock::new();
    DATA.get_or_init(|| {
        let dir = scratch().join("places").join("data");
        std::fs::create_dir_all(dir.join("shop")).expect("the data folder");
        std::fs::write(dir.join("shop").join("customers.csv"), CUSTOMERS).expect("a CSV");
        std::fs::write(dir.join("shop").join("orders.csv"), ORDERS).expect("a CSV");
        std::fs::write(dir.join("notes.txt"), "not data\n").expect("a file");
        std::fs::write(dir.join("quakes.csv"), QUAKES).expect("a CSV");
        dir
    })
}

/// The page every instant preview answers.
fn quakes_page() -> Page {
    Page {
        columns: vec!["id".into(), "magnitude".into(), "region".into()],
        rows: vec![
            vec!["1".into(), "4.5".into(), "north".into()],
            vec!["2".into(), "5.1".into(), "south".into()],
            vec!["3".into(), "3.9".into(), "north".into()],
        ],
        tables: Vec::new(),
    }
}

fn shop_join() -> ProposedJoin {
    ProposedJoin::new(("orders", "customer_id"), ("customers", "id"))
}

/// Previews that answer at once: every file the quakes page, every folder `joins`.
fn instant(joins: Vec<ProposedJoin>) -> (ReadPage, ProposeJoins) {
    (
        Arc::new(|_: &Path| Ok(quakes_page())),
        Arc::new(move |_: &Path| Ok(joins.clone())),
    )
}

fn previews((read, propose): (ReadPage, ProposeJoins)) -> Previews {
    Previews::new(read, propose)
}

fn press(key: egui::Key) -> egui::Event {
    press_with(key, egui::Modifiers::NONE)
}

fn press_with(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

/// Every shape a frame painted, out of their groups.
fn flat(shapes: Vec<egui::epaint::ClippedShape>) -> Vec<egui::Shape> {
    fn walk(shape: egui::Shape, out: &mut Vec<egui::Shape>) {
        match shape {
            egui::Shape::Vec(shapes) => {
                for s in shapes {
                    walk(s, out);
                }
            }
            other => out.push(other),
        }
    }
    let mut out = Vec::new();
    for clipped in shapes {
        walk(clipped.shape, &mut out);
    }
    out
}

/// The browser drawn on its own into a context, a frame a call.
struct View {
    ctx: egui::Context,
    sheet: Sheet,
    mode: Mode,
    time: f64,
}

impl View {
    /// The browser over [`data`], opened on `at` with `previews`, in `mode`.
    fn over(at: &Path, previews: Previews, mode: Mode) -> Self {
        let browser =
            Browser::open_among(vec![Place::new("Data", data())], data(), Some(at), &Disk);
        let mut view = Self {
            ctx: egui::Context::default(),
            sheet: Sheet::new(browser, previews),
            mode,
            time: 0.0,
        };
        view.frame(Vec::new());
        view
    }

    fn output(&mut self, events: Vec<egui::Event>, step: f64) -> (Effect, egui::FullOutput) {
        self.time += step;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 760.0),
            )),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let mut effect = Effect::None;
        let (sheet, mode) = (&mut self.sheet, self.mode);
        let out = self.ctx.run_ui(raw, |ui| {
            design::apply(ui.ctx(), mode);
            effect = view::show(ui, sheet, mode);
        });
        (effect, out)
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> Effect {
        self.output(events, 1.0).0
    }

    fn key(&mut self, key: egui::Key) -> Effect {
        let effect = self.frame(vec![press(key)]);
        self.frame(Vec::new());
        effect
    }

    fn click(&mut self, at: egui::Pos2) -> Effect {
        let effect = self.frame(vec![
            egui::Event::PointerMoved(at),
            button_at(at, true),
            button_at(at, false),
        ]);
        self.frame(Vec::new());
        effect
    }

    /// Two clicks a tenth of a second apart: the effects of both frames.
    fn double_click(&mut self, at: egui::Pos2) -> Vec<Effect> {
        let first = self
            .output(
                vec![
                    egui::Event::PointerMoved(at),
                    button_at(at, true),
                    button_at(at, false),
                ],
                1.0,
            )
            .0;
        let second = self
            .output(vec![button_at(at, true), button_at(at, false)], 0.1)
            .0;
        self.frame(Vec::new());
        vec![first, second]
    }

    /// Draw frames until `done` holds of what was drawn, failing after ten seconds.
    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(self) {
            assert!(Instant::now() < deadline, "{what}: not drawn in time");
            std::thread::sleep(Duration::from_millis(10));
            self.frame(Vec::new());
        }
    }

    fn under_cursor(&self) -> String {
        self.sheet
            .browser
            .current()
            .map(|e| e.name())
            .unwrap_or_default()
    }
}

#[test]
fn a_click_moves_and_a_double_click_acts_as_enter() {
    let mut v = View::over(
        &data().join("quakes.csv"),
        previews(instant(Vec::new())),
        Mode::Light,
    );
    assert_eq!(v.under_cursor(), "quakes.csv");
    let rows = v.sheet.drawn().rows.clone();
    assert_eq!(rows.len(), 3, "shop/, notes.txt and quakes.csv");

    assert_eq!(v.click(rows[1].center()), Effect::None);
    assert_eq!(v.under_cursor(), "notes.txt", "a click moves the cursor");
    assert_eq!(v.sheet.browser.dir(), data());

    v.double_click(rows[0].center());
    assert_eq!(
        v.sheet.browser.dir(),
        data().join("shop"),
        "a double-click on a folder goes into it, as Enter does"
    );

    let rows = v.sheet.drawn().rows.clone();
    assert_eq!(rows.len(), 2);
    let effects = v.double_click(rows[1].center());
    assert!(
        effects.contains(&Effect::Add(
            vec![data().join("shop").join("orders.csv")],
            Vec::new()
        )),
        "a double-click on a file adds it, as Enter does: {effects:?}"
    );
}

#[test]
fn a_click_on_a_join_toggles_it() {
    let mut v = View::over(
        &data().join("shop"),
        previews(instant(vec![shop_join()])),
        Mode::Light,
    );
    v.until("the canvas's join", |v| !v.sheet.drawn().joins.is_empty());
    assert_eq!(v.sheet.browser.canvas_joins(), &[(shop_join(), false)]);
    let join = v.sheet.drawn().joins[0];

    v.click(join.center());
    assert_eq!(
        v.sheet.browser.canvas_joins(),
        &[(shop_join(), true)],
        "a click accepts the join, as Space on it does"
    );
    assert_eq!(
        v.sheet.browser.focus,
        Pane::Canvas,
        "and the canvas has the keys"
    );
    assert_eq!(
        v.sheet.drawn().preview,
        Shown::Canvas(vec![
            "orders.customer_id \u{2192} customers.id accepted".into()
        ])
    );

    v.click(join.center());
    assert_eq!(
        v.sheet.browser.canvas_joins(),
        &[(shop_join(), false)],
        "a second click drops it"
    );
}

#[test]
fn the_foot_shows_the_keys_for_the_focused_pane() {
    let mut v = View::over(
        &data().join("shop"),
        previews(instant(vec![shop_join()])),
        Mode::Light,
    );
    v.until("the canvas's join", |v| !v.sheet.drawn().joins.is_empty());
    let list = v.sheet.drawn().foot.clone();
    for key in [
        "j next",
        "h up a folder",
        "l Enter open or add",
        "a add",
        "Space mark",
        "/ filter files",
        "s newest first",
    ] {
        assert!(list.contains(&key.to_string()), "the list's foot: {list:?}");
    }
    assert!(list.contains(&"Esc close".to_string()), "{list:?}");
    assert!(!list.iter().any(|k| k.contains("accept")), "{list:?}");

    v.key(egui::Key::Tab);
    assert_eq!(v.sheet.browser.focus, Pane::Canvas);
    let canvas = v.sheet.drawn().foot.clone();
    for key in [
        "j next join",
        "Space accept or drop",
        "l Enter add the folder",
    ] {
        assert!(
            canvas.contains(&key.to_string()),
            "the canvas's foot: {canvas:?}"
        );
    }
    assert!(!canvas.contains(&"Space mark".to_string()), "{canvas:?}");
    assert_ne!(list, canvas, "the list's keys and the canvas's differ");

    // A key on the foot is a button: a click does what the key does.
    let tab = canvas
        .iter()
        .position(|k| k == "Tab next column")
        .expect("Tab on the canvas's foot");
    let at = v.sheet.drawn().foot_rects[tab].center();
    v.click(at);
    assert_eq!(
        v.sheet.browser.focus,
        Pane::Places,
        "the foot's Tab moved on"
    );
    assert!(
        v.sheet
            .drawn()
            .foot
            .contains(&"l Enter go there".to_string()),
        "{:?}",
        v.sheet.drawn().foot
    );
}

#[test]
fn a_file_preview_shows_its_first_rows_without_blocking_the_frame() {
    let (release, held) = mpsc::channel::<()>();
    let held = Mutex::new(held);
    let read: ReadPage = Arc::new(move |path: &Path| {
        let _ = held.lock().expect("the gate").recv();
        view::read_first_page(path)
    });
    let started = Instant::now();
    let mut v = View::over(
        &data().join("quakes.csv"),
        Previews::new(read, Arc::new(|_: &Path| Ok(Vec::new()))),
        Mode::Light,
    );
    v.frame(Vec::new());
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the frames waited for the read"
    );
    assert_eq!(
        v.sheet.drawn().preview,
        Shown::Waiting("Reading the first rows of quakes.csv\u{2026}".into()),
        "the frame drew while the read was held"
    );

    release.send(()).expect("the read is waiting");
    v.until("the rows", |v| {
        matches!(v.sheet.drawn().preview, Shown::Rows { .. })
    });
    assert_eq!(
        v.sheet.drawn().preview,
        Shown::Rows {
            columns: vec!["id".into(), "magnitude".into(), "region".into()],
            rows: 3,
        },
        "the file's first rows, read by DuckDB"
    );
}

#[test]
fn a_folder_preview_draws_dovetails_joins() {
    let asked = Arc::new(Mutex::new(Vec::<PathBuf>::new()));
    let joins = vec![
        shop_join(),
        ProposedJoin::new(("orders", "id"), ("customers", "id")),
    ];
    let propose: ProposeJoins = {
        let asked = Arc::clone(&asked);
        let joins = joins.clone();
        Arc::new(move |folder: &Path| {
            asked.lock().expect("the record").push(folder.to_path_buf());
            Ok(joins.clone())
        })
    };
    let mut v = View::over(
        &data().join("shop"),
        Previews::new(Arc::new(|_: &Path| Ok(quakes_page())), propose),
        Mode::Light,
    );
    v.until(
        "the canvas",
        |v| matches!(&v.sheet.drawn().preview, Shown::Canvas(j) if !j.is_empty()),
    );
    assert_eq!(
        v.sheet.drawn().preview,
        Shown::Canvas(vec![
            "orders.customer_id \u{2192} customers.id proposed".into(),
            "orders.id \u{2192} customers.id proposed".into(),
        ]),
        "a folder previews as the joins dovetail proposes between its tables"
    );
    assert_eq!(
        *asked.lock().expect("the record"),
        vec![data().join("shop")],
        "dovetail is asked about the folder under the cursor, once"
    );

    // Its canvas takes the keys: `j` and Space accept the second join.
    v.key(egui::Key::Tab);
    v.key(egui::Key::J);
    v.key(egui::Key::Space);
    assert_eq!(
        v.sheet.drawn().preview,
        Shown::Canvas(vec![
            "orders.customer_id \u{2192} customers.id proposed".into(),
            "orders.id \u{2192} customers.id accepted".into(),
        ])
    );

    // `v` previews the folder as its files instead.
    v.key(egui::Key::H);
    v.key(egui::Key::V);
    assert_eq!(
        v.sheet.drawn().preview,
        Shown::Files(vec!["customers.csv".into(), "orders.csv".into()])
    );
}

#[test]
fn columns_show_headers_sort_control_filter_files_and_no_nested_borders() {
    use brightfield_shell::sources_browser::Order;

    let mut v = View::over(
        &data().join("quakes.csv"),
        previews(instant(Vec::new())),
        Mode::Light,
    );
    let (_, out) = v.output(Vec::new(), 1.0);
    let headers: Vec<&'static str> = v
        .sheet
        .drawn()
        .column_headers
        .iter()
        .map(|(name, _)| *name)
        .collect();
    assert_eq!(
        headers,
        ["Places", "Files", "Preview"],
        "all three columns carry explicit headers"
    );
    let first_y = v.sheet.drawn().column_headers[0].1.center().y;
    for (name, rect) in &v.sheet.drawn().column_headers {
        assert!(
            (rect.center().y - first_y).abs() < 2.0,
            "column header {name} is misaligned vertically: {rect:?} vs y={first_y}"
        );
    }

    // No nested bordered column boxes inside the outer modal card.
    let sheet_rect = v.sheet.drawn().sheet.expect("sheet drew");
    let shapes = flat(out.shapes);
    let nested_column_boxes: Vec<egui::Rect> = shapes
        .iter()
        .filter_map(|s| match s {
            egui::Shape::Rect(r)
                if r.stroke.width > 0.0
                    && r.stroke.color.a() > 0
                    && r.rect.height() > 200.0
                    && r.rect.width() < sheet_rect.width() - 40.0 =>
            {
                Some(r.rect)
            }
            _ => None,
        })
        .collect();
    assert!(
        nested_column_boxes.is_empty(),
        "nested column border boxes remain inside Add sources: {nested_column_boxes:?}"
    );

    // Clicking the Files header sort button toggles Name <-> Newest.
    assert_eq!(v.sheet.browser.order(), Order::Name);
    let sort_rect = v
        .sheet
        .drawn()
        .sort_rect
        .expect("Files header drew no sort button");
    v.click(sort_rect.center());
    assert_eq!(v.sheet.browser.order(), Order::Newest);
    let sort_rect = v
        .sheet
        .drawn()
        .sort_rect
        .expect("Files header drew no sort button after toggle");
    v.click(sort_rect.center());
    assert_eq!(v.sheet.browser.order(), Order::Name);

    // Clicking the header Filter files button opens the filter bar with plain-language copy
    // (no "glob" jargon), and Clear closes it.
    let filter_rect = v
        .sheet
        .drawn()
        .filter_rect
        .expect("header drew no Filter files button");
    v.click(filter_rect.center());
    assert!(
        v.sheet.browser.glob().is_some(),
        "clicking Filter files opens the filter bar"
    );
    let (_, filtered_out) = v.output(Vec::new(), 1.0);
    let texts: Vec<String> = flat(filtered_out.shapes)
        .into_iter()
        .filter_map(|s| match s {
            egui::Shape::Text(t) => Some(t.galley.job.text.to_string()),
            _ => None,
        })
        .collect();
    assert!(
        texts.iter().any(|t| t == "Filter files"),
        "expected Filter files label in {texts:?}"
    );
    assert!(
        !texts
            .iter()
            .any(|t| t.to_ascii_lowercase().contains("glob")),
        "shell jargon 'glob' leaked into Add sources UI: {texts:?}"
    );
    let clear_rect = v
        .sheet
        .drawn()
        .filter_clear_rect
        .expect("filter bar drew no Clear button");
    v.click(clear_rect.center());
    assert_eq!(
        v.sheet.browser.glob(),
        None,
        "Clear closes the Filter files bar"
    );
}

#[test]
fn it_takes_the_window_theme() {
    let mut fills = Vec::new();
    for mode in [Mode::Light, Mode::Dark] {
        let sem = meridian_design::semantic(mode.is_dark());
        let surface = design::to_color32(sem.surfaces.overlay);
        let ink = design::to_color32(sem.text.primary);
        let mut v = View::over(
            &data().join("quakes.csv"),
            previews(instant(Vec::new())),
            mode,
        );
        let (_, out) = v.output(Vec::new(), 1.0);
        let sheet = v.sheet.drawn().sheet.expect("the sheet was drawn");
        assert!(
            sheet.right() <= 1200.5 && sheet.bottom() <= 760.5,
            "{mode:?}: the sheet runs past the screen: {sheet:?}"
        );
        let shapes = flat(out.shapes);
        let background = shapes.iter().any(|s| match s {
            egui::Shape::Rect(r) => {
                r.fill == surface
                    && r.rect.width() >= sheet.width() - 2.0
                    && r.rect.contains(sheet.center())
            }
            _ => false,
        });
        assert!(
            background,
            "{mode:?}: the sheet is painted on the theme's overlay surface"
        );
        let title = shapes.iter().any(|s| match s {
            egui::Shape::Text(t) => {
                t.galley.job.text.contains("Add sources")
                    && t.galley.job.sections.iter().all(|s| s.format.color == ink)
            }
            _ => false,
        });
        assert!(title, "{mode:?}: the title is in the theme's primary ink");
        fills.push(surface);
    }
    assert_ne!(fills[0], fills[1], "the two modes' surfaces differ");
}

// ---------------------------------------------------------------------------
// The window around the browser.
// ---------------------------------------------------------------------------

/// **A folder's preview leaves the trust store as it was**: dovetail's sample pass reads a scratch
/// Protocol of the folder made in the system's temporary folder and taken away again, which is
/// not a Protocol Brightfield made for the analyst. A trust record for it would outlive its
/// folder, and one would be added for each folder previewed.
#[test]
fn a_folder_preview_writes_no_trust_record() {
    let shop = input("preview-trust");
    std::fs::write(shop.join("customers.csv"), CUSTOMERS).expect("a CSV");
    std::fs::write(shop.join("orders.csv"), ORDERS).expect("a CSV");
    view::propose_joins(&shop, &runner()).expect("dovetail's sample pass over the folder");
    let store = scratch()
        .join("config")
        .join(brightfield_shell::trust::TRUST_FILE);
    let kept = std::fs::read_to_string(&store).unwrap_or_default();
    let preview = format!("brightfield-folder-preview-{}", std::process::id());
    assert!(
        !kept.contains(&preview),
        "the trust store kept a record of the preview's scratch Protocol: {kept}"
    );
}

/// A folder of the test's own under the scratch input folder, emptied first.
fn input(test: &str) -> PathBuf {
    let dir = scratch().join("input").join(test);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("an input folder");
    dir
}

/// Three tables of the retail extract that dovetail joins, copied into `parent/retail`: a
/// visit's customer and store.
fn retail(parent: &Path) -> PathBuf {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../brightfield-ossie/fixtures/retail_extract");
    let dir = parent.join("retail");
    std::fs::create_dir_all(&dir).expect("the retail folder");
    for file in ["customers.csv", "loyalty_visits.csv", "stores.csv"] {
        std::fs::copy(fixture.join(file), dir.join(file)).expect("the fixture copies");
    }
    dir
}

/// One headless window, its frames run through one context.
struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    time: f64,
}

impl Window {
    fn with(app: MeridianApp) -> Self {
        let mut win = Self {
            app,
            ctx: egui::Context::default(),
            time: 0.0,
        };
        win.settle();
        win
    }

    /// A window whose browser reads and proposes as the app does.
    fn new() -> Self {
        scratch();
        Self::with(
            MeridianApp::headless(Boot::empty(), Mode::Light)
                .running_with(Some(runner()))
                .keeping_history(Some(brightfield_protocol::HistoryStore::At(
                    scratch().join("history"),
                ))),
        )
    }

    /// A window whose browser's previews are `previews`.
    fn previewing(previews: (ReadPage, ProposeJoins)) -> Self {
        scratch();
        Self::with(
            MeridianApp::headless(Boot::empty(), Mode::Light)
                .running_with(Some(runner()))
                .keeping_history(Some(brightfield_protocol::HistoryStore::At(
                    scratch().join("history"),
                )))
                .previewing_sources_with(previews.0, previews.1),
        )
    }

    fn run_raw(&mut self, mut raw: egui::RawInput) {
        self.time += 1.0;
        raw.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1440.0, 900.0),
        ));
        raw.time = Some(self.time);
        raw.modifiers = raw
            .events
            .iter()
            .find_map(|e| match e {
                egui::Event::Key { modifiers, .. } => Some(*modifiers),
                _ => None,
            })
            .unwrap_or_default();
        let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
    }

    fn run(&mut self, events: Vec<egui::Event>) {
        self.run_raw(egui::RawInput {
            events,
            ..Default::default()
        });
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    fn key(&mut self, key: egui::Key) {
        self.run(vec![press(key)]);
        self.settle();
    }

    /// Draw frames until `done` holds, failing after `secs` seconds.
    fn until(&mut self, what: &str, secs: u64, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(secs);
        while !done(self) {
            assert!(
                Instant::now() < deadline,
                "{what}: not in time; {}",
                self.said()
            );
            std::thread::sleep(Duration::from_millis(20));
            self.run(Vec::new());
        }
    }

    fn browser(&self) -> &Browser {
        &self
            .app
            .sources_browser()
            .unwrap_or_else(|| panic!("the browser is not open: {}", self.said()))
            .browser
    }

    fn said(&self) -> String {
        self.app
            .notifications()
            .iter()
            .map(|n| format!("{}: {}", n.title, n.body.clone().unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// Whether the model the window holds keeps `left` to `right` as a join the analyst decided.
fn analyst_keeps(win: &Window, left: (&str, &str), right: (&str, &str)) -> bool {
    let model = &win.app.model_pane().expect("the model is open").model;
    model.relationships.iter().any(|r| {
        let one = |c: &str| vec![c.to_string()];
        let joins = (r.from == left.0
            && r.to == right.0
            && r.from_columns == one(left.1)
            && r.to_columns == one(right.1))
            || (r.from == right.0
                && r.to == left.0
                && r.from_columns == one(right.1)
                && r.to_columns == one(left.1));
        joins && r.meta.decided_by == brightfield_ossie::DecidedBy::Analyst
    })
}

/// The App Sandbox grants a dropped folder and not the one it sits in. The Add sources sheet
/// lists the dropped folder's own files directly rather than its parent, so both editions show the
/// same file picker even when the parent cannot be listed.
#[cfg(unix)]
#[test]
fn a_folder_whose_parent_cannot_be_listed_opens_the_add_sources_list() {
    use std::os::unix::fs::PermissionsExt;
    let place = input("unlisted-parent");
    let folder = retail(&place);
    let allow = |mode| {
        std::fs::set_permissions(&place, std::fs::Permissions::from_mode(mode))
            .expect("the parent's permissions change");
    };
    allow(0o311);
    let unlisted = std::fs::read_dir(&place).is_err();
    let mut win = Window::new();
    win.app.open_queue().push(OpenRequest::Path(folder.clone()));
    win.settle();

    assert!(
        unlisted,
        "the parent refuses a listing, as the sandbox does"
    );
    assert_eq!(
        win.app.open_overlay(),
        Some("sources-browser"),
        "the Add sources list opens on the folder's own files: {}",
        win.said()
    );
    assert!(
        win.app.model_pane().is_none(),
        "nothing has loaded before the user confirms"
    );
    let b = win.browser();
    assert_eq!(b.dir(), folder.as_path());
    assert_eq!(b.marks.len(), 3, "all three CSVs start ticked");

    // Untick the first file (customers.csv) and confirm: only the two remaining files load.
    win.key(egui::Key::Space);
    win.key(egui::Key::Enter);
    allow(0o755);

    assert_eq!(win.app.open_overlay(), None, "{}", win.said());
    let pane = win.app.model_pane().expect("the model is drawn");
    let names: Vec<&str> = pane
        .protocol
        .sources
        .tables
        .iter()
        .map(|t| t.name.as_str())
        .collect();
    assert_eq!(
        names,
        ["loyalty_visits", "stores"],
        "only the ticked files loaded"
    );
    assert_eq!(
        pane.protocol.dir.file_name().unwrap(),
        "retail",
        "named after the dropped folder"
    );
}

#[test]
fn a_folder_with_a_proposed_join_opens_the_browser_on_it_before_adding() {
    // From the picker: the request the door's Open, Cmd+O and Finder push.
    let folder = retail(&input("proposed-picker"));
    let mut win = Window::new();
    win.app.open_queue().push(OpenRequest::Path(folder.clone()));
    win.settle();
    assert_eq!(
        win.app.open_overlay(),
        Some("sources-browser"),
        "the browser opens on the folder: {}",
        win.said()
    );
    assert!(
        win.app.open_protocol_dir().is_none(),
        "no Protocol is created until the user confirms"
    );
    assert_eq!(win.browser().dir(), folder.as_path());
    assert_eq!(win.browser().focus, Pane::List);
    assert_eq!(win.browser().marks.len(), 3);
    win.until("suggested joins arrive", 60, |w| {
        !w.browser().canvas_joins().is_empty()
    });
    let joins: Vec<ProposedJoin> = win
        .browser()
        .canvas_joins()
        .iter()
        .map(|(j, _)| j.clone())
        .collect();
    assert!(
        win.browser()
            .canvas_joins()
            .iter()
            .all(|(_, accepted)| !accepted),
        "none accepted yet"
    );

    // Tab to suggested joins, Space accepts the first, and Enter creates the Protocol with it.
    win.key(egui::Key::Tab);
    assert_eq!(win.browser().focus, Pane::Canvas);
    win.key(egui::Key::Space);
    win.key(egui::Key::Enter);
    assert_eq!(win.app.open_overlay(), None, "{}", win.said());
    let made = win.app.open_protocol_dir().expect("the Protocol was made");
    assert_eq!(
        made.file_name().unwrap(),
        "retail",
        "named after the folder"
    );
    let first = &joins[0];
    assert!(
        analyst_keeps(
            &win,
            (&first.left.0, &first.left.1),
            (&first.right.0, &first.right.1)
        ),
        "the accepted join is the analyst's in the model"
    );
    let pane = win.app.model_pane().expect("the model is drawn");
    assert_eq!(
        pane.protocol.sources.tables.len(),
        3,
        "the folder's three tables, once each"
    );

    // From a drop on the door, alike; pressing Esc cancels without creating a Protocol.
    let dropped = retail(&input("proposed-drop"));
    let mut win = Window::new();
    assert!(win.app.front_door_is_live());
    win.run_raw(egui::RawInput {
        dropped_files: vec![egui::DroppedFile {
            path: Some(dropped.clone()),
            ..Default::default()
        }],
        ..Default::default()
    });
    win.settle();
    assert_eq!(
        win.app.open_overlay(),
        Some("sources-browser"),
        "a dropped folder opens the browser on it too: {}",
        win.said()
    );
    assert_eq!(win.browser().dir(), dropped.as_path());
    win.key(egui::Key::Escape);
    assert_eq!(win.app.open_overlay(), None);
    assert!(
        win.app.front_door_is_live(),
        "cancelling leaves the window on the front door with nothing loaded"
    );
}

#[test]
fn a_folder_of_one_table_skips_the_list_and_two_without_joins_opens_it() {
    // A folder with one non-json data file skips the list (even if a .json file sits beside it).
    let one = input("one-table").join("quakes");
    std::fs::create_dir_all(&one).expect("a folder");
    std::fs::write(one.join("quakes.csv"), QUAKES).expect("a CSV");
    std::fs::write(one.join("datapackage.json"), "{\"name\":\"quakes\"}\n").expect("a json");
    let mut win = Window::new();
    win.app.open_queue().push(OpenRequest::Path(one));
    win.settle();
    assert_eq!(win.app.open_overlay(), None, "{}", win.said());
    assert!(
        win.app.own_protocol().is_some(),
        "one table opens on its grid: {}",
        win.said()
    );

    // Two data files with no joins still open the Add sources list first so the user can pick.
    let apart = input("no-joins").join("apart");
    std::fs::create_dir_all(&apart).expect("a folder");
    std::fs::write(
        apart.join("weather.csv"),
        "city_name,temperature_c\nHobart,12.5\nDarwin,31.0\nPerth,24.25\n",
    )
    .expect("a CSV");
    std::fs::write(
        apart.join("colours.csv"),
        "colour,hex\nred,#ff0000\ngreen,#00ff00\nblue,#0000ff\n",
    )
    .expect("a CSV");
    let mut win = Window::previewing(instant(Vec::new()));
    win.app.open_queue().push(OpenRequest::Path(apart.clone()));
    win.settle();
    assert_eq!(
        win.app.open_overlay(),
        Some("sources-browser"),
        "two tables with no joins still open the list first"
    );
    assert!(win.app.model_pane().is_none(), "nothing loaded yet");
    assert_eq!(win.browser().marks.len(), 2);

    // Unticking colours.csv leaves only weather.csv, which loads straight onto its one-table Grid.
    win.key(egui::Key::Space);
    assert_eq!(win.browser().marks.len(), 1);
    win.key(egui::Key::Enter);
    assert_eq!(win.app.open_overlay(), None, "{}", win.said());
    let own = win
        .app
        .own_protocol()
        .expect("one ticked file opens on its grid");
    assert_eq!(own.sources.tables.len(), 1);
    assert_eq!(own.sources.tables[0].name, "weather");

    // Keeping both ticked loads both into the Model diagram.
    let mut win2 = Window::previewing(instant(Vec::new()));
    win2.app.open_queue().push(OpenRequest::Path(apart));
    win2.settle();
    assert_eq!(win2.app.open_overlay(), Some("sources-browser"));
    win2.key(egui::Key::Enter);
    let pane = win2
        .app
        .model_pane()
        .expect("two ticked files open the model");
    assert_eq!(pane.protocol.sources.tables.len(), 2);
    assert!(pane.model.relationships.is_empty());
}

#[test]
fn a_folder_with_json_lists_it_unticked_and_checkbox_clicks_pick_files() {
    let dir = input("folder-with-json").join("mixed");
    std::fs::create_dir_all(&dir).expect("a folder");
    let a = dir.join("alpha.csv");
    let b = dir.join("beta.csv");
    let json = dir.join("events.json");
    std::fs::write(&a, QUAKES).expect("alpha csv");
    std::fs::write(&b, CUSTOMERS).expect("beta csv");
    std::fs::write(
        &json,
        "[{\"id\":1,\"kind\":\"click\"},{\"id\":2,\"kind\":\"view\"}]\n",
    )
    .expect("events json");

    let mut win = Window::previewing(instant(Vec::new()));
    win.app.open_queue().push(OpenRequest::Path(dir));
    win.settle();
    assert_eq!(win.app.open_overlay(), Some("sources-browser"));
    assert!(win.browser().marks.contains(&a));
    assert!(win.browser().marks.contains(&b));
    assert!(
        !win.browser().marks.contains(&json),
        ".json starts unticked"
    );

    // Click beta.csv's checkbox to untick it and events.json's checkbox to tick it.
    let click_box = |win: &mut Window, path: &Path| {
        let rect = win
            .app
            .sources_browser()
            .expect("browser open")
            .drawn()
            .checkboxes
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, r)| *r)
            .unwrap_or_else(|| panic!("checkbox for {}", path.display()));
        let at = rect.center();
        win.run(vec![
            egui::Event::PointerMoved(at),
            button_at(at, true),
            button_at(at, false),
        ]);
        win.settle();
    };
    click_box(&mut win, &b);
    assert!(
        !win.browser().marks.contains(&b),
        "clicking unticks beta.csv"
    );
    click_box(&mut win, &json);
    assert!(
        win.browser().marks.contains(&json),
        "clicking ticks events.json"
    );

    // Tab into Pane::Places, then click the confirm button ("Add 2 files"): it must still confirm.
    win.key(egui::Key::Tab);
    assert_eq!(win.browser().focus, Pane::Places);
    let confirm = win
        .app
        .sources_browser()
        .expect("browser open")
        .drawn()
        .confirm_rect
        .expect("confirm button drawn");
    let at = confirm.center();
    win.run(vec![
        egui::Event::PointerMoved(at),
        button_at(at, true),
        button_at(at, false),
    ]);
    win.settle();

    assert_eq!(win.app.open_overlay(), None, "{}", win.said());
    let pane = win
        .app
        .model_pane()
        .expect("two ticked files open the model");
    let names: Vec<&str> = pane
        .protocol
        .sources
        .tables
        .iter()
        .map(|t| t.name.as_str())
        .collect();
    assert_eq!(names, ["alpha", "events"]);
}

#[test]
fn a_folder_over_preview_table_limit_opens_list_and_defers_joins() {
    let dir = input("over-16").join("many");
    std::fs::create_dir_all(&dir).expect("a folder");
    for i in 0..17 {
        std::fs::write(dir.join(format!("t{i:02}.csv")), QUAKES).expect("a csv");
    }
    let mut win = Window::new();
    win.app.open_queue().push(OpenRequest::Path(dir));
    win.settle();
    assert_eq!(win.app.open_overlay(), Some("sources-browser"));
    assert_eq!(win.browser().marks.len(), 17);
    // The real `propose_joins` hits the 16-file limit without running dovetail and reports it.
    win.until("join preview reports the 16-file limit", 10, |w| {
        w.app
            .sources_browser()
            .and_then(|s| s.drawn().joins_note.as_deref())
            .is_some_and(|n| n.contains("17 data files") && n.contains("Model diagram"))
    });
    assert!(win.browser().canvas_joins().is_empty());

    // Untick 15 files so only 2 load.
    for _ in 0..15 {
        win.key(egui::Key::Space);
    }
    assert_eq!(win.browser().marks.len(), 2);
    win.key(egui::Key::Enter);
    assert_eq!(win.app.open_overlay(), None, "{}", win.said());
    let pane = win
        .app
        .model_pane()
        .expect("two ticked files open the model");
    assert_eq!(pane.protocol.sources.tables.len(), 2);
}

#[test]
fn new_protocol_a_and_add_source_open_the_browser() {
    let parent = input("opening");
    let mut win = Window::previewing(instant(Vec::new()));
    win.app.make_new_protocol_in(&win.ctx.clone(), &parent);
    win.settle();
    assert_eq!(
        win.app.open_overlay(),
        Some("sources-browser"),
        "New Protocol opens the browser over the empty canvas: {}",
        win.said()
    );
    let home = std::env::home_dir().expect("a home folder");
    assert_eq!(
        win.browser().dir(),
        home,
        "on the home folder, with no source"
    );
    assert!(
        win.app.empty_canvas_said().is_some(),
        "the empty canvas is drawn under it"
    );

    win.key(egui::Key::Escape);
    assert_eq!(win.app.open_overlay(), None, "Esc closes it");
    assert!(win.app.empty_protocol().is_some(), "and adds nothing");

    win.run(vec![
        press_with(egui::Key::A, egui::Modifiers::SHIFT),
        egui::Event::Text("A".into()),
    ]);
    win.settle();
    assert_eq!(
        win.app.open_overlay(),
        Some("sources-browser"),
        "A opens it"
    );
}

/// A window with one table open, made of a CSV named for `test`.
fn one_table(test: &str) -> (Window, PathBuf) {
    let place = input(test);
    let csv = place.join(format!("{}.csv", test.replace('-', "_")));
    std::fs::write(&csv, QUAKES).expect("a CSV");
    let mut win = Window::previewing(instant(Vec::new()));
    win.app.open_queue().push(OpenRequest::Path(csv));
    win.settle();
    assert!(win.app.own_protocol().is_some(), "{}", win.said());
    (win, place)
}

/// `A` in a grid with no second table to append opens the sources browser, and the ribbon shows
/// the key on Add sources and not on Append rows. With a second table, on the model, the key is no
/// longer Add sources'.
#[test]
fn a_in_a_one_table_grid_opens_the_sources_browser() {
    let (mut win, place) = one_table("shift-a-grid");
    win.app.focus_pane(brightfield_workbench::PaneKey::new(
        brightfield_shell::data_grid::DATA,
    ));
    win.settle();
    assert!(win.app.add_sources_takes_the_key());
    let keycap = |win: &Window, longname: &str| {
        let stages = [
            brightfield_keys::ribbon::Stage::Connect,
            brightfield_keys::ribbon::Stage::Shape,
            brightfield_keys::ribbon::Stage::Model,
        ];
        stages
            .iter()
            .flat_map(|s| {
                win.app
                    .ribbon_views_here(&brightfield_shell::ribbon::stage_commands(*s))
            })
            .flatten()
            .find(|v| v.longname == longname)
            .unwrap_or_else(|| panic!("{longname} is on a tab"))
            .keycap
    };
    assert_eq!(
        keycap(&win, "open-sources-browser"),
        Some(brightfield_keys::keys_label(
            "shift-a",
            brightfield_keys::KeyPlatform::host()
        ))
    );
    assert_eq!(keycap(&win, "append-rows"), None);
    win.run(vec![
        press_with(egui::Key::A, egui::Modifiers::SHIFT),
        egui::Event::Text("A".into()),
    ]);
    win.settle();
    assert_eq!(
        win.app.open_overlay(),
        Some("sources-browser"),
        "{}",
        win.said()
    );
    win.key(egui::Key::Escape);

    let second = place.join("customers.csv");
    std::fs::write(&second, CUSTOMERS).expect("a CSV");
    win.app.open_queue().push(OpenRequest::AddSource(second));
    win.settle();
    assert!(win.app.model_pane().is_some(), "{}", win.said());
    assert!(
        !win.app.add_sources_takes_the_key(),
        "two tables: the key is the model's"
    );
    assert_eq!(keycap(&win, "open-sources-browser"), None);
}

/// The window goes on drawing while an add runs on a worker, under a sheet Esc does not close,
/// and shows the Protocol's tables once the add lands.
#[test]
fn an_add_runs_on_a_worker_under_a_sheet_until_it_lands() {
    let (mut win, place) = one_table("worker-add");
    let runways = place.join("runways.csv");
    std::fs::write(&runways, CUSTOMERS).expect("a CSV");
    win.app.set_opening_protocols_on_a_worker(true);
    win.app.hold_worker_opens(true);
    win.app.open_queue().push(OpenRequest::AddSource(runways));
    win.run(Vec::new());
    win.run(Vec::new());
    assert_eq!(
        win.app.open_overlay(),
        Some("adding-sources"),
        "{}",
        win.said()
    );
    win.key(egui::Key::Escape);
    assert_eq!(win.app.open_overlay(), Some("adding-sources"));
    win.until("the add is read", 120, |w| w.app.worker_open_read());
    assert!(win.app.model_pane().is_none(), "it has not landed");
    win.app.hold_worker_opens(false);
    win.settle();
    assert_eq!(win.app.open_overlay(), None, "{}", win.said());
    let pane = win.app.model_pane().expect("two tables show the model");
    assert_eq!(pane.protocol.sources.tables.len(), 2);
}

/// Ask for `source` to be added on a worker, and hold it once it has been read.
fn hold_an_add(win: &mut Window, source: PathBuf) {
    win.app.set_opening_protocols_on_a_worker(true);
    win.app.hold_worker_opens(true);
    win.app.open_queue().push(OpenRequest::AddSource(source));
    win.run(Vec::new());
    win.until("the add is read", 120, |w| w.app.worker_open_read());
}

fn ask_to_close(win: &mut Window) {
    let mut raw = egui::RawInput::default();
    raw.viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .events
        .push(egui::ViewportEvent::Close);
    win.run_raw(raw);
    win.settle();
}

/// The first source renames an Untitled Protocol's folder on the worker, before the add lands. The
/// window does not call the folder gone meanwhile, and its recent Protocols follow the new name
/// even when the window has left for the door.
#[test]
fn a_first_add_on_a_worker_is_followed_to_its_renamed_folder() {
    for leaves in [false, true] {
        let place = input(&format!("worker-first-add-{leaves}"));
        let csv = place.join("quakes.csv");
        std::fs::write(&csv, QUAKES).expect("a CSV");
        let mut win = Window::previewing(instant(Vec::new()));
        win.app.make_new_protocol_in(&win.ctx.clone(), &place);
        win.settle();
        win.key(egui::Key::Escape);
        let untitled = win.app.empty_protocol().expect("made").dir.clone();
        hold_an_add(&mut win, csv);
        win.settle();
        assert!(!untitled.is_dir(), "the worker has renamed it");
        assert!(
            !win.said().contains("moved or deleted"),
            "leaves: {leaves}: {}",
            win.said()
        );
        if leaves {
            ask_to_close(&mut win);
            assert!(win.app.empty_protocol().is_none(), "on the door");
            // By its new name too it is not opened again before the add ends.
            win.app
                .open_queue()
                .push(OpenRequest::Path(place.join("quakes")));
            win.settle();
            assert!(win.app.front_door_is_live(), "{}", win.said());
            assert!(win.said().contains("still being added"), "{}", win.said());
        }
        win.app.hold_worker_opens(false);
        win.settle();
        assert_eq!(win.app.own_protocol().is_some(), !leaves, "{}", win.said());
        let recents = format!("{:?}", win.app.layout().recents);
        let named = place.join("quakes");
        assert!(named.is_dir(), "{}", win.said());
        assert!(
            recents.contains(&*named.to_string_lossy()),
            "leaves: {leaves}: {recents}"
        );
        assert!(
            !recents.contains(&*untitled.to_string_lossy()),
            "leaves: {leaves}: {recents}"
        );
    }
}

/// While an add begun over unsaved work runs, Save writes nothing and says why; and the add waits
/// for a close question to be answered before it lands.
#[test]
fn an_add_holds_off_a_save_and_waits_for_a_close_question() {
    let (mut win, place) = one_table("worker-add-guards");
    let second = place.join("customers.csv");
    std::fs::write(&second, CUSTOMERS).expect("a CSV");
    let filter = |win: &mut Window, condition: &str| {
        win.app
            .chart_doc_mut()
            .apply_grid_view(brightfield_engine::RowsView {
                condition: Some(condition.to_string()),
                order: None,
            });
        win.settle();
        assert!(win.app.carries_unsaved_mark(), "the filter is unsaved");
    };
    // Saved once, so that a close over the next filter asks: a file only looked at does not.
    filter(&mut win, "magnitude > 3");
    let ctx = win.ctx.clone();
    let saved = win.app.save_protocol(&ctx);
    assert!(matches!(saved, Some(Ok(_))), "{saved:?}: {}", win.said());
    win.settle();
    // The saved step is previewed by a run in the folder, which an add waits for.
    win.until("the step's preview lands", 120, |w| {
        !w.app.node_preview_running()
    });
    filter(&mut win, "magnitude > 4");
    win.app.set_opening_protocols_on_a_worker(true);
    win.app.hold_worker_opens(true);
    win.app.open_queue().push(OpenRequest::AddSource(second));
    win.settle();
    if win.app.open_overlay() == Some("close-question") {
        win.app.answer_close_question(
            &ctx,
            brightfield_shell::overlays::CloseAnswer::CloseWithoutSaving,
        );
    }
    win.until("the add is read", 120, |w| w.app.worker_open_read());
    let manifest = win
        .app
        .own_protocol()
        .expect("still held")
        .dir
        .join("arcform.yaml");
    let before = std::fs::read_to_string(&manifest).expect("a manifest");
    let saved = win.app.save_protocol(&ctx);
    assert!(matches!(saved, Some(Err(_))), "{saved:?}");
    win.settle();
    assert!(win.said().contains("still being added"), "{}", win.said());
    assert_eq!(
        std::fs::read_to_string(&manifest).expect("a manifest"),
        before
    );

    // Work the add was not told to drop, so the close asks.
    filter(&mut win, "magnitude > 5");
    ask_to_close(&mut win);
    assert_eq!(
        win.app.open_overlay(),
        Some("close-question"),
        "{}",
        win.said()
    );
    win.app.hold_worker_opens(false);
    win.settle();
    assert!(win.app.model_pane().is_none(), "it waits for the answer");
    win.app
        .answer_close_question(&ctx, brightfield_shell::overlays::CloseAnswer::KeepEditing);
    win.settle();
    assert!(win.app.model_pane().is_some(), "{}", win.said());
}

/// While sources are added, the grid of a saved step reads nothing from the Protocol's database:
/// the add's run writes it, and a read at that moment holds the lock the run needs.
#[test]
fn the_window_leaves_the_database_alone_while_sources_are_added() {
    let (mut win, place) = one_table("worker-add-reads");
    let second = place.join("customers.csv");
    std::fs::write(&second, CUSTOMERS).expect("a CSV");
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("magnitude > 3".to_string()),
            order: None,
        });
    win.settle();
    let ctx = win.ctx.clone();
    let saved = win.app.save_protocol(&ctx);
    assert!(matches!(saved, Some(Ok(_))), "{saved:?}: {}", win.said());
    win.settle();
    win.until("the step's table is read", 120, |w| {
        !w.app.node_preview_running() && w.app.step_tables_read() > 0
    });
    win.settle();

    win.app.set_opening_protocols_on_a_worker(true);
    win.app.hold_worker_opens(true);
    win.app.open_queue().push(OpenRequest::AddSource(second));
    let read = win.app.step_tables_read();
    win.run(Vec::new());
    assert_eq!(win.app.open_overlay(), Some("adding-sources"));
    win.until("the add is read", 120, |w| w.app.worker_open_read());
    // The manifest and the database have both changed under the grid by now.
    win.settle();
    assert_eq!(win.app.step_tables_read(), read, "{}", win.said());

    win.app.hold_worker_opens(false);
    win.settle();
    let pane = win.app.model_pane().expect("the two tables");
    assert_eq!(pane.protocol.sources.tables.len(), 2);
}

/// The unsaved versions the Protocol in `dir` keeps.
fn unsaved_versions(dir: &Path) -> usize {
    arc::spec::read_versions(dir)
        .expect("the log reads")
        .iter()
        .filter(|line| line.kind == "unsaved")
        .count()
}

/// A Protocol left while sources are added to it is not opened again until they are in: its files
/// are half written until then. It opens on them once the add ends.
#[test]
fn a_protocol_being_added_to_is_not_opened_again_until_the_add_ends() {
    let (mut win, place) = one_table("worker-add-return");
    let dir = win.app.own_protocol().expect("one table").dir.clone();
    let ctx = win.ctx.clone();
    let second = place.join("customers.csv");
    std::fs::write(&second, CUSTOMERS).expect("a CSV");
    hold_an_add(&mut win, second);
    win.app
        .leave(&ctx, brightfield_shell::window::Leaving::Home);
    win.settle();
    assert!(win.app.front_door_is_live(), "{}", win.said());
    assert_ne!(win.app.open_overlay(), Some("adding-sources"));

    for on_a_worker in [false, true] {
        win.app.set_opening_protocols_on_a_worker(on_a_worker);
        for named in [dir.clone(), dir.join("arcform.yaml")] {
            win.app.open_queue().push(OpenRequest::Path(named));
            win.settle();
            assert!(win.app.front_door_is_live(), "{}", win.said());
            assert!(win.app.opening_protocol().is_none());
            assert!(win.said().contains("still being added"), "{}", win.said());
        }
    }

    win.app.hold_worker_opens(false);
    win.settle();
    assert!(win.app.front_door_is_live(), "the add lands on no canvas");
    win.app.set_opening_protocols_on_a_worker(false);
    win.app.open_protocol_path(&ctx, &dir.to_string_lossy());
    win.settle();
    let pane = win.app.model_pane().expect("the two tables");
    assert_eq!(pane.protocol.sources.tables.len(), 2);
}

/// An open that takes an add's place and fails leaves the window on the Protocol being added to,
/// so the add's sheet stays until the add lands there. Work the add was not told to drop is kept
/// in Versions first.
#[test]
fn an_adds_sheet_stays_while_the_window_holds_its_protocol() {
    let (mut win, place) = one_table("worker-add-replaced");
    let dir = win.app.own_protocol().expect("one table").dir.clone();
    let ctx = win.ctx.clone();
    let second = place.join("customers.csv");
    std::fs::write(&second, CUSTOMERS).expect("a CSV");
    hold_an_add(&mut win, second);
    let missing = place.join("missing").join("arcform.yaml");
    win.app.open_protocol_path(&ctx, &missing.to_string_lossy());
    win.settle();
    assert!(win.app.opening_protocol().is_none(), "the add was replaced");
    assert_eq!(win.app.own_protocol().map(|p| &p.dir), Some(&dir));
    assert_eq!(win.app.open_overlay(), Some("adding-sources"));

    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("magnitude > 3".to_string()),
            order: None,
        });
    assert!(win.app.carries_unsaved_mark(), "the filter is unsaved");
    let kept = unsaved_versions(&dir);
    win.app.hold_worker_opens(false);
    win.settle();
    assert_eq!(win.app.open_overlay(), None, "{}", win.said());
    let pane = win.app.model_pane().expect("the two tables");
    assert_eq!(pane.protocol.sources.tables.len(), 2);
    assert!(
        unsaved_versions(&dir) > kept,
        "the filter is kept before the add lands: {}",
        win.said()
    );
}

/// An open that takes an add's place lands though the add ends first, and the add's sheet goes
/// with the Protocol it stood over.
#[test]
fn an_open_that_takes_an_adds_place_lands_though_the_add_ends_first() {
    let (mut win, place) = one_table("worker-add-overtaken");
    let ctx = win.ctx.clone();
    let newer = win.app.own_protocol().expect("one table").dir.clone();
    let csv = place.join("overtaken_second.csv");
    std::fs::write(&csv, QUAKES).expect("a CSV");
    win.app.open_queue().push(OpenRequest::Path(csv));
    win.settle();
    let added_to = win.app.own_protocol().expect("one table").dir.clone();
    assert_ne!(added_to, newer);
    let customers = place.join("customers.csv");
    std::fs::write(&customers, CUSTOMERS).expect("a CSV");
    hold_an_add(&mut win, customers);

    win.app
        .open_protocol_in_an_adds_place(&ctx, &newer.to_string_lossy());
    win.until("the newer open is read", 120, |w| {
        w.app.opening_protocol().is_some() && w.app.worker_open_read()
    });
    assert_eq!(win.app.own_protocol().map(|p| &p.dir), Some(&added_to));
    assert_eq!(win.app.open_overlay(), Some("adding-sources"));
    win.app.hold_worker_opens(false);
    win.run(Vec::new());
    assert_eq!(
        win.app.own_protocol().map(|p| &p.dir),
        Some(&newer),
        "{}",
        win.said()
    );
    assert_eq!(win.app.open_overlay(), None);
    win.run(Vec::new());
    assert_eq!(win.app.own_protocol().map(|p| &p.dir), Some(&newer));
    // The add landed after it: until one does, its Protocol is refused.
    win.app
        .open_protocol_path(&ctx, &added_to.to_string_lossy());
    win.until("the Protocol added to opens again", 120, |w| {
        w.app.model_pane().is_some()
    });
    let pane = win.app.model_pane().expect("the two tables");
    assert_eq!(pane.protocol.sources.tables.len(), 2);
}

/// An add to one Protocol does not hold off a Save in another.
#[test]
fn an_add_left_behind_does_not_hold_up_another_protocol() {
    let (mut win, place) = one_table("worker-add-elsewhere");
    let ctx = win.ctx.clone();
    let second = place.join("customers.csv");
    std::fs::write(&second, CUSTOMERS).expect("a CSV");
    hold_an_add(&mut win, second);
    win.app
        .leave(&ctx, brightfield_shell::window::Leaving::Home);
    win.settle();
    assert!(win.app.front_door_is_live(), "{}", win.said());

    let other = place.join("worker_add_other.csv");
    std::fs::write(&other, QUAKES).expect("a CSV");
    win.app.set_opening_protocols_on_a_worker(false);
    win.app.open_queue().push(OpenRequest::Path(other));
    win.settle();
    assert!(win.app.own_protocol().is_some(), "{}", win.said());
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("magnitude > 3".to_string()),
            order: None,
        });
    win.settle();
    let saved = win.app.save_protocol(&ctx);
    assert!(matches!(saved, Some(Ok(_))), "{saved:?}: {}", win.said());
    win.app.hold_worker_opens(false);
    win.settle();
}

/// A discoverer whose passes wait for the test to hand them a model.
struct WaitsForTheTest(mpsc::Receiver<brightfield_ossie::Model>);

impl brightfield_shell::discovery::Discovery for WaitsForTheTest {
    fn discover(
        &self,
        _protocol: &brightfield_shell::own_files::OwnProtocol,
        _pass: brightfield_shell::discovery::Pass,
    ) -> Result<brightfield_ossie::Model, String> {
        self.0
            .recv_timeout(Duration::from_secs(300))
            .map_err(|e| e.to_string())
    }
}

/// A discovery pass that lands while sources are added to its Protocol writes nothing over the
/// add's files. The add that lands replaces the pane; one that fails leaves the pane to fold the
/// pass in.
#[test]
fn a_discovery_pass_waits_for_an_add_to_its_protocol() {
    for fails in [false, true] {
        let (mut win, place) = one_table(&format!("worker-add-discovery-{fails}"));
        let second = place.join("customers.csv");
        std::fs::write(&second, CUSTOMERS).expect("a CSV");
        win.app.open_queue().push(OpenRequest::AddSource(second));
        win.settle();
        let pane = win.app.model_pane_mut().expect("two tables");
        let dir = pane.protocol.dir.clone();
        let mut proposed = pane.model.clone();
        for d in &mut proposed.datasets {
            d.meta.role = brightfield_ossie::Role::Reference;
        }
        assert_ne!(proposed, pane.model, "the pass has something to fold in");
        let (release, gate) = mpsc::channel();
        pane.start_full_pass(WaitsForTheTest(gate));

        let third = place.join("orders.csv");
        if !fails {
            std::fs::write(&third, ORDERS).expect("a CSV");
        }
        hold_an_add(&mut win, third);
        let files = || {
            ["model.ossie.yaml", "arcform.yaml"]
                .map(|f| std::fs::read_to_string(dir.join(f)).expect("a file of the Protocol"))
        };
        let added = files();
        assert_eq!(added[0].contains("orders"), !fails, "{}", added[0]);
        release.send(proposed).expect("the pass is waiting");
        // Time for the pass to answer, and frames that would fold it in.
        std::thread::sleep(Duration::from_millis(300));
        win.settle();
        assert_eq!(files(), added, "fails: {fails}: the pass wrote nothing");
        assert!(win.app.model_pane().expect("still held").discovering());

        win.app.hold_worker_opens(false);
        win.settle();
        if fails {
            win.until("the held pass lands", 60, |w| {
                !w.app.model_pane().expect("still open").discovering()
            });
            let pane = win.app.model_pane().expect("still open");
            assert!(pane
                .model
                .datasets
                .iter()
                .all(|d| d.meta.role == brightfield_ossie::Role::Reference));
        } else {
            let pane = win.app.model_pane().expect("three tables");
            assert_eq!(pane.protocol.sources.tables.len(), 3, "{}", win.said());
        }
    }
}

/// An add that fails on the worker says so, and leaves the Protocol and its canvas as they were.
#[test]
fn an_add_that_fails_on_a_worker_leaves_the_protocol_open() {
    let (mut win, place) = one_table("worker-add-fails");
    let before = win.app.own_protocol().expect("one table").clone();
    win.app.set_opening_protocols_on_a_worker(true);
    win.app
        .open_queue()
        .push(OpenRequest::AddSource(place.join("missing.csv")));
    win.run(Vec::new());
    win.until("the add lands", 120, |w| {
        w.app.opening_protocol().is_none() && w.app.open_overlay().is_none()
    });
    win.settle();
    assert!(win.said().contains("missing.csv"), "{}", win.said());
    let after = win.app.own_protocol().expect("still open");
    assert_eq!(after.dir, before.dir);
    assert_eq!(after.sources.tables.len(), 1);
}

#[test]
fn an_add_from_the_browser_keeps_the_folder_with_its_accepted_joins() {
    let place = input("browser-add");
    let quakes = place.join("quakes.csv");
    std::fs::write(&quakes, QUAKES).expect("a CSV");
    let folder = retail(&place);
    let join = ProposedJoin::new(
        ("loyalty_visits", "customer_id"),
        ("customers", "customer_id"),
    );
    let mut win = Window::previewing(instant(vec![join.clone()]));
    win.app
        .make_new_protocol_in(&win.ctx.clone(), &scratch().join("protocols"));
    win.settle();
    win.key(egui::Key::Escape);
    win.app
        .open_queue()
        .push(OpenRequest::AddSource(quakes.clone()));
    win.settle();
    assert!(win.app.own_protocol().is_some(), "{}", win.said());

    // The browser opens on the Protocol's first source, in its folder.
    win.app.open_sources_browser(&win.ctx.clone());
    win.settle();
    assert_eq!(win.browser().dir(), place.as_path());
    assert_eq!(
        win.browser().current().map(|e| e.path.clone()),
        Some(quakes)
    );

    // Up to the retail folder, its canvas, the join accepted, and the folder added.
    win.key(egui::Key::K);
    assert_eq!(win.browser().canvas_folder(), Some(folder.as_path()));
    win.until("the canvas's join", 10, |w| {
        !w.browser().canvas_joins().is_empty()
    });
    win.key(egui::Key::Tab);
    win.key(egui::Key::Space);
    win.key(egui::Key::A);
    win.until("the add", 60, |w| w.app.model_pane().is_some());
    assert_eq!(win.app.open_overlay(), None, "{}", win.said());
    let pane = win.app.model_pane().expect("the model");
    assert_eq!(
        pane.protocol.sources.tables.len(),
        4,
        "quakes and the folder's three tables"
    );
    assert!(
        analyst_keeps(
            &win,
            ("loyalty_visits", "customer_id"),
            ("customers", "customer_id")
        ),
        "the join accepted on the canvas is the analyst's in the model"
    );
}

#[test]
fn a_folder_dropped_on_an_empty_protocol_opens_the_browser_on_its_canvas() {
    let folder = retail(&input("dropped-on-empty"));
    let join = ProposedJoin::new(
        ("loyalty_visits", "customer_id"),
        ("customers", "customer_id"),
    );
    let mut win = Window::previewing(instant(vec![join.clone()]));
    win.app
        .make_new_protocol_in(&win.ctx.clone(), &input("dropped-on-empty-protocols"));
    win.settle();
    win.key(egui::Key::Escape);
    assert_eq!(win.app.open_overlay(), None);
    assert!(win.app.empty_protocol().is_some());

    win.run_raw(egui::RawInput {
        dropped_files: vec![egui::DroppedFile {
            path: Some(folder.clone()),
            ..Default::default()
        }],
        ..Default::default()
    });
    win.settle();
    assert_eq!(
        win.app.open_overlay(),
        Some("sources-browser"),
        "the Add sources list opens before adding: {}",
        win.said()
    );
    assert!(
        win.app.empty_protocol().is_some(),
        "nothing has been added to the empty Protocol yet"
    );
    assert_eq!(win.browser().dir(), folder.as_path());
    assert_eq!(win.browser().marks.len(), 3);
    win.until("suggested joins arrive", 10, |w| {
        !w.browser().canvas_joins().is_empty()
    });

    // Accept the suggested join, then confirm: the Protocol is named after the dropped folder.
    win.key(egui::Key::Tab);
    assert_eq!(win.browser().focus, Pane::Canvas);
    win.key(egui::Key::Space);
    win.key(egui::Key::Enter);
    assert_eq!(win.app.open_overlay(), None, "{}", win.said());
    assert!(
        analyst_keeps(
            &win,
            (&join.left.0, &join.left.1),
            (&join.right.0, &join.right.1)
        ),
        "the accepted join is the analyst's"
    );
    let pane = win.app.model_pane().expect("the model");
    assert_eq!(
        pane.protocol.sources.tables.len(),
        3,
        "the folder's tables, added once"
    );
    assert_eq!(
        pane.protocol.dir.file_name().unwrap(),
        "retail",
        "the Untitled Protocol took the dropped folder's name"
    );
}

#[test]
fn an_accepted_join_names_the_table_the_add_makes() {
    use brightfield_shell::own_files::{self, AcceptedJoin};
    let place = input("renamed-join");
    let first = place.join("customers.csv");
    std::fs::write(&first, CUSTOMERS).expect("a CSV");
    let shop = place.join("shop");
    std::fs::create_dir_all(&shop).expect("a folder");
    std::fs::write(shop.join("customers.csv"), CUSTOMERS).expect("a CSV");
    std::fs::write(shop.join("orders.csv"), ORDERS).expect("a CSV");
    let runner = runner();
    let stand_in = brightfield_shell::discovery::StandIn;
    let mut p = own_files::create_empty(&input("renamed-join-protocols")).expect("made");
    own_files::add_source_with(&mut p, &first, &[], &runner, &stand_in).expect("added");

    // The folder's canvas names its tables as a preview of the folder alone finds them.
    let join = AcceptedJoin {
        left: ("orders".into(), "customer_id".into()),
        right: ("customers".into(), "id".into()),
    };
    own_files::add_source_with(&mut p, &shop, &[join], &runner, &stand_in).expect("added");
    let names: Vec<&str> = p.sources.tables.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["customers", "customers_2", "orders"]);

    let text = std::fs::read_to_string(p.dir.join("model.ossie.yaml")).expect("the model");
    let model = brightfield_ossie::read(&text).expect("it reads");
    let analysts: Vec<(&str, &str)> = model
        .relationships
        .iter()
        .filter(|r| r.meta.decided_by == brightfield_ossie::DecidedBy::Analyst)
        .map(|r| (r.from.as_str(), r.to.as_str()))
        .collect();
    assert_eq!(
        analysts,
        [("orders", "customers_2")],
        "the join runs to the folder's customers, which the add named customers_2"
    );
}

// ---------------------------------------------------------------------------
// The baselines: a CSV's preview and a folder's canvas, in both themes.
// ---------------------------------------------------------------------------

/// The browser over [`data`] at `at`, drawn through kittest's wgpu backend once `ready` holds of
/// what it drew, and matched against the baseline `name`.
fn baseline(
    mode: Mode,
    name: &str,
    at: &Path,
    joins: Vec<ProposedJoin>,
    prepare: impl FnOnce(&mut Sheet),
    ready: impl Fn(&Sheet) -> bool,
) {
    let browser = Browser::open_among(vec![Place::new("Data", data())], data(), Some(at), &Disk);
    let mut sheet = Sheet::new(browser, previews(instant(joins)));
    prepare(&mut sheet);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1100.0, 600.0))
        .with_pixels_per_point(1.0)
        .wgpu()
        .build_ui_state(
            move |ui, sheet: &mut Sheet| {
                design::apply(ui.ctx(), mode);
                view::show(ui, sheet, mode);
            },
            sheet,
        );
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready(harness.state()) {
        assert!(
            Instant::now() < deadline,
            "{name}: the preview did not land"
        );
        std::thread::sleep(Duration::from_millis(10));
        harness.step();
    }
    harness.run();
    crate::support::gpu_jitter::harness_snapshot(&mut harness, name);
}

fn csv_baseline(mode: Mode, name: &str) {
    baseline(
        mode,
        name,
        &data().join("quakes.csv"),
        Vec::new(),
        |_| {},
        |s| matches!(s.drawn().preview, Shown::Rows { .. }),
    );
}

fn canvas_baseline(mode: Mode, name: &str) {
    let joins = vec![
        shop_join(),
        ProposedJoin::new(("orders", "id"), ("customers", "id")),
    ];
    let shop = data().join("shop");
    baseline(
        mode,
        name,
        &shop.clone(),
        joins.clone(),
        // The first join accepted and the canvas holding the keys, its cursor on the second.
        move |sheet| {
            sheet.previews_mut().know_joins(&shop, joins.clone());
            sheet.browser.set_joins(&shop, joins);
            sheet.browser.toggle_join(0);
            sheet.browser.focus = Pane::Canvas;
            sheet.browser.join_cursor = 1;
        },
        |s| matches!(&s.drawn().preview, Shown::Canvas(j) if !j.is_empty()),
    );
}

#[test]
fn the_sources_browser_on_a_csv_light_baseline() {
    csv_baseline(Mode::Light, "sources_browser_csv_light");
}

#[test]
fn the_sources_browser_on_a_csv_dark_baseline() {
    csv_baseline(Mode::Dark, "sources_browser_csv_dark");
}

#[test]
fn the_sources_browser_on_a_folders_canvas_light_baseline() {
    canvas_baseline(Mode::Light, "sources_browser_canvas_light");
}

#[test]
fn the_sources_browser_on_a_folders_canvas_dark_baseline() {
    canvas_baseline(Mode::Dark, "sources_browser_canvas_dark");
}

/// Opening a folder of two or more tables over an unsaved draft shows the Add sources list first
/// without disturbing the draft; confirming raises the close question, and agreeing builds the
/// Protocol of the ticked files on a worker and lands on the Model diagram.
#[test]
fn a_folder_opened_over_a_draft_asks_after_confirming_files() {
    let folder = retail(&input("proposed-over-draft"));
    let csv = input("proposed-over-draft-table").join("over_draft_housing.csv");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/california_housing_sample.csv"),
        &csv,
    )
    .expect("the housing sample copies");
    let mut win = Window::previewing(instant(Vec::new()));
    win.app.set_opening_protocols_on_a_worker(true);
    win.app.open_queue().push(OpenRequest::Path(csv));
    win.until("the table opens", 120, |w| {
        w.app.opening_protocol().is_none() && w.app.open_protocol_dir().is_some()
    });
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("house_age = 28".to_string()),
            order: None,
        });
    win.settle();
    assert!(win.app.carries_unsaved_mark(), "the filter is a draft");

    // Opening the folder shows Add sources first; Esc leaves the draft untouched.
    win.app.open_queue().push(OpenRequest::Path(folder.clone()));
    win.settle();
    assert_eq!(win.app.open_overlay(), Some("sources-browser"));
    win.key(egui::Key::Escape);
    assert_eq!(win.app.open_overlay(), None);
    assert!(win.app.carries_unsaved_mark(), "Esc preserved the draft");

    // Confirming the folder's files raises the close question; agreeing lands on the Model diagram.
    win.app.open_queue().push(OpenRequest::Path(folder));
    win.settle();
    assert_eq!(win.app.open_overlay(), Some("sources-browser"));
    win.key(egui::Key::Enter);
    assert_eq!(
        win.app.open_overlay(),
        Some("close-question"),
        "{}",
        win.said()
    );
    let ctx = win.ctx.clone();
    win.app.answer_close_question(
        &ctx,
        brightfield_shell::overlays::CloseAnswer::CloseWithoutSaving,
    );
    win.until("the model opens", 120, |w| {
        w.app.opening_protocol().is_none() && w.app.model_pane().is_some()
    });
    assert_eq!(win.app.open_overlay(), None, "{}", win.said());
    assert_eq!(
        win.app
            .model_pane()
            .expect("model pane")
            .protocol
            .sources
            .tables
            .len(),
        3
    );
}

#[test]
fn sources_browser_modal_uses_sheet_rung_and_card_frame() {
    use meridian_egui::MeridianUi as _;

    // `sources_browser_view::frame` delegates directly to `meridian_egui::card_frame`.
    for mode in [Mode::Light, Mode::Dark] {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 760.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| {
            design::apply(ui.ctx(), mode);
            let actual = view::frame(ui);
            let expected = meridian_egui::card_frame(ui.style(), ui.tokens());
            assert_eq!(
                actual.fill, expected.fill,
                "{mode:?}: fill matches card_frame"
            );
            assert_eq!(
                actual.stroke, expected.stroke,
                "{mode:?}: stroke matches card_frame"
            );
            assert_eq!(
                actual.corner_radius, expected.corner_radius,
                "{mode:?}: corner_radius matches card_frame"
            );
            assert_eq!(
                actual.inner_margin, expected.inner_margin,
                "{mode:?}: inner_margin matches card_frame"
            );
            assert_eq!(
                actual.shadow, expected.shadow,
                "{mode:?}: shadow matches card_frame"
            );
        });
    }

    // In MeridianApp, the sources browser renders through ModalLayer with ModalWidth::Sheet
    // dimensions and closes when its scrim backdrop is clicked.
    let mut win = Window::new();
    let ctx = win.ctx.clone();
    win.app
        .make_new_protocol_in(&ctx, &scratch().join("protocols"));
    win.settle();
    assert_eq!(win.app.open_overlay(), Some("sources-browser"));
    let drawn = win
        .app
        .sources_browser()
        .expect("sources browser is open")
        .drawn()
        .sheet
        .expect("sheet body drew inside ModalLayer");
    let tokens = win.ctx.tokens();
    let expected_w = meridian_egui::ModalWidth::Sheet.width_for(tokens, 1440.0);
    let expected_h = meridian_egui::ModalWidth::sheet_height_for(tokens, 900.0);
    // `drawn` is the inner body rect (ModalLayer applies modal_padding + 1px hairline each side).
    let inset = 2.0 * (tokens.modal_padding + meridian_design::control::HAIRLINE);
    assert!(
        (drawn.width() - (expected_w - inset)).abs() <= 2.0,
        "sheet width {} does not match ModalWidth::Sheet inner width {}",
        drawn.width(),
        expected_w - inset
    );
    assert!(
        (drawn.height() - (expected_h - inset)).abs() <= 2.0,
        "sheet height {} does not match ModalWidth::Sheet inner height {}",
        drawn.height(),
        expected_h - inset
    );

    // Clicking the backdrop outside the sheet closes it via ModalLayer::show's dismissed flag.
    let backdrop = egui::pos2(8.0, 8.0);
    assert!(!drawn.contains(backdrop));
    win.run(vec![egui::Event::PointerMoved(backdrop)]);
    win.run(vec![
        egui::Event::PointerButton {
            pos: backdrop,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        },
        egui::Event::PointerButton {
            pos: backdrop,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        },
    ]);
    win.settle();
    assert_eq!(
        win.app.open_overlay(),
        None,
        "clicking the ModalLayer backdrop closes the sources browser"
    );
}

#[test]
fn json_and_ndjson_files_list_and_preview_in_the_sources_browser() {
    let dir = scratch().join("input").join("json_sources_preview");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("json fixture dir");
    let json_file = dir.join("events.json");
    let ndjson_file = dir.join("logs.ndjson");
    std::fs::write(
        &json_file,
        "[{\"id\":1,\"kind\":\"click\"},{\"id\":2,\"kind\":\"view\"}]\n",
    )
    .expect("json fixture");
    std::fs::write(
        &ndjson_file,
        "{\"id\":10,\"level\":\"info\"}\n{\"id\":11,\"level\":\"warn\"}\n",
    )
    .expect("ndjson fixture");

    let json_page = view::read_first_page(&json_file).expect("json previews");
    assert_eq!(json_page.columns, ["id", "kind"]);
    assert_eq!(json_page.rows.len(), 2);

    let ndjson_page = view::read_first_page(&ndjson_file).expect("ndjson previews");
    assert_eq!(ndjson_page.columns, ["id", "level"]);
    assert_eq!(ndjson_page.rows.len(), 2);

    let browser = Browser::open_among(
        vec![Place::new("Json", &dir)],
        &dir,
        Some(&json_file),
        &Disk,
    );
    let mut sheet = Sheet::new(
        browser,
        Previews::new(
            Arc::new(view::read_first_page),
            Arc::new(|_: &Path| Ok(Vec::new())),
        ),
    );
    let ctx = egui::Context::default();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(1200.0, 760.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let _ = view::show(ui, &mut sheet, Mode::Light);
            });
        });
        if matches!(sheet.drawn().preview, Shown::Rows { .. }) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        sheet.drawn().preview,
        Shown::Rows {
            columns: vec!["id".into(), "kind".into()],
            rows: 2,
        }
    );
    let effect = sheet.browser.press("enter", &Disk);
    assert_eq!(effect, Effect::Add(vec![json_file], Vec::new()));
}

#[test]
fn closing_sources_browser_does_not_block_and_app_drop_joins_preview_worker() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let started = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let started_w = Arc::clone(&started);
    let finished_w = Arc::clone(&finished);
    let read: ReadPage = Arc::new(move |path: &Path| {
        started_w.store(true, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(300));
        let page = view::read_first_page(path);
        finished_w.store(true, Ordering::SeqCst);
        page
    });

    let folder = input("non-blocking-close");
    std::fs::create_dir_all(&folder).expect("folder");
    let csv = folder.join("quakes.csv");
    std::fs::write(&csv, QUAKES).expect("quakes csv");

    let mut win = Window::previewing((read, Arc::new(|_: &Path| Ok(Vec::new()))));
    win.app.open_queue().push(OpenRequest::Path(csv));
    win.settle();
    let ctx = win.ctx.clone();
    win.app.open_sources_browser(&ctx);
    win.run(Vec::new());
    assert_eq!(win.app.open_overlay(), Some("sources-browser"));

    let deadline = Instant::now() + Duration::from_secs(5);
    while !started.load(Ordering::Acquire) {
        assert!(Instant::now() < deadline, "preview worker never started");
        std::thread::sleep(Duration::from_millis(5));
        win.run(Vec::new());
    }

    // Pressing Esc closes the Sources browser immediately without waiting for
    // the 300 ms DuckDB preview worker to finish.
    let close_start = Instant::now();
    win.run(vec![press(egui::Key::Escape)]);
    assert_eq!(win.app.open_overlay(), None, "Esc must close the browser");
    assert!(
        close_start.elapsed() < Duration::from_millis(200),
        "closing the Sources browser blocked on an in-flight preview worker ({:?})",
        close_start.elapsed()
    );
    assert!(
        !finished.load(Ordering::Acquire),
        "preview worker should still be in flight when the sheet dismisses"
    );

    // Dropping the window itself joins the tracked DuckDB worker before returning.
    drop(win);
    assert!(
        finished.load(Ordering::Acquire),
        "MeridianApp::drop returned while Sources-browser DuckDB worker was still running"
    );
}
