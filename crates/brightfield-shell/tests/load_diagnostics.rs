//! Gate: what a spec load could not draw is SAID, in the window.
//!
//! Two mechanisms existed and reached nobody. `brightfield-conformance` — the
//! crate holding the preflight walk that answers "which parts of this spec
//! can we not render" — was a dependency of no application crate. And all
//! four spec-load entry points in `pipeline.rs` moved `.spec` out of their
//! `ParseOutput` and dropped `.warnings` on the floor. A user opening a spec
//! with an unrenderable mark in it got a chart missing that mark and not one
//! word about why.
//!
//! GPU-free throughout: `MeridianApp::headless_with_layout` builds the real
//! window over a real composition without a device, so what the banners say
//! is asserted against the shipping code path rather than a copy of it.

use std::fs;
use std::path::PathBuf;

use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::{compose_spec, compose_spec_str, LiveDashboard};
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};

/// A chart that renders, with one thing in it that cannot.
///
/// `dot` draws; `rule` has no lowerer and no renderer, so it is a blocking
/// preflight entry. The `sort` option on the dot is ignored by every lowerer
/// and renderer, so it is an advisory one. Inline data, so it composes from
/// anywhere.
const MIXED: &str = r#"
meta:
  title: Diagnostics fixture
data:
  t:
    - { a: 1, b: 2 }
    - { a: 2, b: 3 }
    - { a: 3, b: 5 }
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
    sort: { y: -x, limit: 10 }
  - mark: rule
    data: { from: t }
    x: a
    y: b
"#;

/// The same chart with nothing wrong with it.
const CLEAN: &str = r#"
meta:
  title: Clean fixture
data:
  t:
    - { a: 1, b: 2 }
    - { a: 2, b: 3 }
    - { a: 3, b: 5 }
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
"#;

fn window_over(source: &str) -> MeridianApp {
    let composed = compose_spec_str(source, None).expect("fixture composes");
    MeridianApp::headless_with_layout(Boot::charts(composed), default_layout(), Mode::Light)
}

/// Every banner's title and body, joined — what a reader would see.
fn banner_text(app: &MeridianApp) -> String {
    app.notifications()
        .iter()
        .map(|n| format!("{}\n{}", n.title, n.body.clone().unwrap_or_default()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The blocking entry is named to the user, by its plain name and by its
/// Mosaic wire name. The wire name matters specifically: it is the string
/// the reader typed into their own file, so it is the one they can search
/// for.
#[test]
fn an_unrenderable_feature_is_named_in_the_window() {
    let app = window_over(MIXED);
    let blocking: Vec<_> = app
        .notifications()
        .iter()
        .filter(|n| n.severity == meridian_egui::Severity::Error)
        .collect();
    assert_eq!(blocking.len(), 1, "{}", banner_text(&app));
    assert_eq!(blocking[0].title, "Cannot show rule line (`rule`)");
    assert_eq!(
        blocking[0].body.as_deref(),
        Some(
            "Brightfield does not support this feature yet, so that part of the chart is not \
             shown."
        )
    );
}

/// A feature written more than once makes one banner that says how often, and
/// one with no plain name is titled by the word the author wrote.
#[test]
fn a_feature_without_a_plain_name_is_titled_by_its_wire_name_and_counted() {
    let spec = r#"
data:
  t:
    - { a: 1, b: 2 }
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
  - mark: rule
    data: { from: t }
    x: a
  - mark: rule
    data: { from: t }
    x: b
"#;
    let app = window_over(spec);
    let blocking: Vec<_> = app
        .notifications()
        .iter()
        .filter(|n| n.severity == meridian_egui::Severity::Error)
        .collect();
    assert_eq!(blocking.len(), 1, "{}", banner_text(&app));
    assert_eq!(blocking[0].title, "Cannot show rule line (`rule`)");
    assert_eq!(
        blocking[0].body.as_deref(),
        Some(
            "Brightfield does not support this feature yet, so that part of the chart is not \
             shown. It is used 2 times in this chart."
        )
    );

    // When a blocking diagnostic names a feature with no plain form, the
    // banner titles it by its wire name and counts repeated occurrences.
    assert_eq!(
        brightfield_conformance::plain_feature_name("customMark"),
        None
    );
    let mut composed = compose_spec_str(CLEAN, None).expect("clean fixture composes");
    for _ in 0..2 {
        composed
            .diagnostics
            .diagnostics
            .push(brightfield_conformance::Diagnostic {
                severity: brightfield_conformance::DiagnosticSeverity::Blocking,
                wire_name: "customMark".to_string(),
                surface: "mark",
                message: "unimplemented mark".to_string(),
                advisory_kind: None,
            });
    }
    let fallback_app =
        MeridianApp::headless_with_layout(Boot::charts(composed), default_layout(), Mode::Light);
    let fallback: Vec<_> = fallback_app
        .notifications()
        .iter()
        .filter(|n| n.severity == meridian_egui::Severity::Error)
        .collect();
    assert_eq!(fallback.len(), 1, "{}", banner_text(&fallback_app));
    assert_eq!(fallback[0].title, "Cannot show `customMark`");
    assert_eq!(
        fallback[0].body.as_deref(),
        Some(
            "Brightfield does not support this feature yet, so that part of the chart is not \
             shown. It is used 2 times in this chart."
        )
    );
}

/// The advisory banner's title, when one is up.
fn advisory_title(app: &MeridianApp) -> Option<String> {
    app.notifications()
        .iter()
        .find(|n| n.severity == meridian_egui::Severity::Warning)
        .map(|n| n.title.to_string())
}

/// Advisories that are all ignored settings are headed as settings that were
/// not used, one or several.
#[test]
fn unused_settings_alone_use_the_not_used_heading() {
    let one = CLEAN.to_string() + "xTicks: -3\n";
    assert_eq!(
        advisory_title(&window_over(&one)).as_deref(),
        Some("1 setting in this chart was not used")
    );
    let two = CLEAN.to_string() + "xTicks: -3\nyGrid: 'off'\n";
    let app = window_over(&two);
    assert!(!app.load_diagnostics().has_drawing_notes());
    assert_eq!(
        advisory_title(&app).as_deref(),
        Some("2 settings in this chart were not used")
    );
}

/// Twelve series on a palette of fewer colours, with one bad tick count
/// beside them: the load holds an unused setting and the repeated-colours
/// note, and a heading saying two settings "were not used" would be false of
/// the note.
#[test]
fn mixed_unused_setting_and_repeated_colours_uses_notes_heading() {
    let mut rows = String::new();
    for i in 0..12 {
        rows.push_str(&format!("    - {{ a: {i}, b: {i}, g: s{i} }}\n"));
    }
    let spec = format!(
        "data:\n  t:\n{rows}plot:\n  - mark: dot\n    data: {{ from: t }}\n    x: a\n    y: b\n    \
         fill: g\nxTicks: -3\n"
    );
    let app = window_over(&spec);
    let diagnostics = app.load_diagnostics();
    assert!(
        diagnostics.colours_repeat().is_some(),
        "the fixture repeats colours: {:?}",
        diagnostics.lines()
    );
    assert!(diagnostics
        .advisory()
        .iter()
        .any(|d| d.wire_name == "xTicks"));
    let title = advisory_title(&app).expect("an advisory banner");
    assert_eq!(title, "2 notes about this chart");
    assert!(!title.contains("were not used") && !title.contains("had no effect"));
}

/// A fit is made of the rows themselves, so an average on one leaves its layer
/// blank over the dots. Each thing the load says is a note that something did
/// not draw, not a setting that was not used.
#[test]
fn a_layer_that_drew_nothing_alone_is_a_note_not_an_unused_setting() {
    let spec = r#"
data:
  t:
    - { a: 1, b: 2 }
    - { a: 2, b: 3 }
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
  - mark: regressionY
    data: { from: t }
    x: { max: a }
    y: { avg: b }
"#;
    let app = window_over(spec);
    let diagnostics = app.load_diagnostics();
    let advisory = diagnostics.advisory();
    assert!(!advisory.is_empty(), "the fixture's layer is blank");
    for d in &advisory {
        assert_eq!(
            d.advisory_kind,
            Some(brightfield_conformance::AdvisoryKind::DrawingNote),
            "{d}"
        );
        assert!(d.message.contains("drew nothing"), "{d}");
    }
    let title = advisory_title(&app).expect("an advisory banner");
    assert_eq!(title, "2 notes about this chart");
    assert!(!title.contains("not used"));

    // One note alone is counted in the singular: a mark that cannot be drawn
    // on a map projection is left out, and that is the load's one advisory.
    let projected = r#"
data:
  t:
    - { lon: 1, lat: 2, g: a }
    - { lon: 2, lat: 3, g: b }
plot:
  - mark: dot
    data: { from: t }
    x: lon
    y: lat
  - mark: barY
    data: { from: t }
    x: g
    y: lat
projectionType: mercator
"#;
    let app = window_over(projected);
    let advisory = app.load_diagnostics().advisory();
    assert_eq!(advisory.len(), 1, "{:?}", app.load_diagnostics().lines());
    assert!(
        advisory[0].message.contains("Brightfield left it out"),
        "{}",
        advisory[0]
    );
    assert_eq!(
        advisory_title(&app).as_deref(),
        Some("1 note about this chart")
    );
}

/// A parse warning reaches a user-visible surface. This is the half that all
/// four load entry points used to discard.
#[test]
fn a_parse_warning_reaches_a_banner() {
    let app = window_over(MIXED);
    let text = banner_text(&app);
    assert!(
        text.contains("sort"),
        "the ignored mark option must reach the window:\n{text}"
    );
}

/// A spec that renders whole says nothing. A channel that speaks on every
/// load is a channel that gets ignored on the load that mattered.
#[test]
fn a_clean_spec_raises_no_banner() {
    let app = window_over(CLEAN);
    assert_eq!(
        app.notifications().len(),
        0,
        "a clean load must be silent: {}",
        banner_text(&app)
    );
    assert!(app.load_diagnostics().is_empty());
}

/// Opening a second document takes the first one's diagnostics down. A banner
/// about a spec the user has closed is worse than no banner.
#[test]
fn opening_a_clean_document_clears_the_previous_ones_diagnostics() {
    let mut app = window_over(MIXED);
    assert!(!app.notifications().is_empty(), "the fixture warns");

    let clean = compose_spec_str(CLEAN, None).expect("clean fixture composes");
    app.open_chart(clean);
    assert_eq!(
        app.notifications().len(),
        0,
        "the previous document's banners must not outlive it: {}",
        banner_text(&app)
    );
}

/// One frame's worth of the `open-home` keystroke, cmd-shift-h. `command` and
/// `shift` are what the key registry's logical match reads — mac_cmd/ctrl are
/// platform detail the pattern ignores — so this fires the same on every
/// runner.
fn press_home() -> Vec<egui::Event> {
    let modifiers = egui::Modifiers {
        command: true,
        shift: true,
        ..Default::default()
    };
    [true, false]
        .into_iter()
        .map(|pressed| egui::Event::Key {
            key: egui::Key::H,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        })
        .collect()
}

/// **Going Home is a document swap, and takes the diagnostics with it.**
///
/// The other route out of a document.
/// `opening_a_clean_document_clears_the_previous_ones_diagnostics` exercises
/// `open_chart`, which was already right; the home route reached past it to
/// `ChartDoc::open`, so nothing dismissed the outgoing spec's banners and the
/// front door went on saying `Cannot show rule` about a document nobody
/// had open. Driven through the live cmd-shift-h keystroke and real frames, so
/// the route under test is the one a person takes.
///
/// GPU-free: `headless_with_layout` has no device, so no pane paints and every
/// notification is still exactly what a reader would see.
#[test]
fn going_home_takes_the_previous_documents_diagnostics_down() {
    let mut app = window_over(MIXED);
    assert!(
        !app.notifications().is_empty(),
        "the fixture must warn, or this test proves nothing"
    );

    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 820.0));
    let frame = |app: &mut MeridianApp, events: Vec<egui::Event>| {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| app.draw(ui));
    };
    frame(&mut app, Vec::new());
    assert!(
        !app.front_door_is_live(),
        "the fixture opened a document, so the dock — not the door"
    );

    frame(&mut app, press_home());
    frame(&mut app, Vec::new());

    assert!(
        app.front_door_is_live(),
        "cmd-shift-h left the window on the dock — the trip home never happened"
    );
    assert_eq!(
        app.notifications().len(),
        0,
        "the front door is still warning about a document that is no longer \
         open: {}",
        banner_text(&app)
    );
}

/// All four spec-load entry points carry the diagnostics. Each is exercised
/// through its real signature, because "the type has a field" is not the
/// property under test — "this entry point fills it" is.
#[test]
fn every_spec_load_entry_point_carries_the_diagnostics() {
    let dir = std::env::temp_dir().join(format!("bf-load-diagnostics-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("scratch dir");
    let path: PathBuf = dir.join("mixed.yaml");
    fs::write(&path, MIXED).expect("write fixture");
    let path_str = path.to_str().expect("utf-8 path");

    // 1. compose_spec — the path-taking one-shot the capture tiers use.
    let composed = compose_spec(path_str).expect("composes");
    assert!(
        composed
            .diagnostics
            .blocking_names()
            .contains(&"rule".to_string()),
        "compose_spec drops its diagnostics"
    );
    assert_eq!(
        composed.diagnostics.source.as_deref(),
        Some("mixed.yaml"),
        "a file-loaded spec cites the file the reader has open"
    );

    // 2. compose_spec_str — the text-taking one the shipped starts use.
    let from_text = compose_spec_str(MIXED, None).expect("composes");
    assert!(
        from_text
            .diagnostics
            .blocking_names()
            .contains(&"rule".to_string()),
        "compose_spec_str drops its diagnostics"
    );

    // 3. live_spec — what the window boots a command-line spec through.
    let (mut live, first) = brightfield_shell::pipeline::live_spec(path_str).expect("loads live");
    assert!(
        first
            .diagnostics
            .blocking_names()
            .contains(&"rule".to_string()),
        "live_spec drops its diagnostics"
    );

    // 4. LiveDashboard::load_str — the text-taking live loader.
    let live_str = LiveDashboard::load_str(MIXED, None).expect("loads live from text");
    assert!(
        live_str
            .diagnostics()
            .blocking_names()
            .contains(&"rule".to_string()),
        "LiveDashboard::load_str drops its diagnostics"
    );

    // And a re-present after the spec has been live does not lose them: the
    // spec did not become renderable because something re-queried.
    let again = live.present().expect("re-presents");
    assert!(
        again
            .diagnostics
            .blocking_names()
            .contains(&"rule".to_string()),
        "a re-present must not silence the load's diagnostics"
    );

    let _ = fs::remove_dir_all(&dir);
}

/// Every distinct advisory line is in the banner body, not just a count of
/// them. A warning summarised into a number has not been told.
#[test]
fn every_advisory_line_reaches_the_banner_body() {
    let app = window_over(MIXED);
    let diagnostics = app.load_diagnostics();
    let text = banner_text(&app);
    let mut seen: Vec<String> = Vec::new();
    for d in diagnostics.advisory() {
        let line = d.to_string();
        if seen.contains(&line) {
            continue;
        }
        assert!(
            text.contains(&line),
            "advisory line missing from the window: {line}\nbanners:\n{text}"
        );
        seen.push(line);
    }
    assert!(!seen.is_empty(), "the fixture produces advisories");
}
