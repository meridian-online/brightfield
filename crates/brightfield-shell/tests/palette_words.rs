//! Palette operation-word matching: ranking operation rows by arc's matcher,
//! displaying titles and match details, excluding unbuilt operations, reading
//! titles before arc's description arrives, and keeping the verbs' matcher in
//! parity with arc's tiers.

use std::path::PathBuf;
use std::time::Duration;

use brightfield_keys::palette::rank_verb;
use brightfield_keys::{keys_label, registry, Altitude, Frecency, KeyPlatform};
use brightfield_shell::data_grid::use_own_preview_gate_on_this_thread;
use brightfield_shell::design::Mode;
use brightfield_shell::operation_ui::{self, Start};
use brightfield_shell::overlays::{chart_palette_verbs, operation_detail, CommandPalette};
use brightfield_shell::run::Runner;
use brightfield_shell::starts;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use meridian_egui::PickerDelegate as _;

fn chart_palette() -> CommandPalette {
    let allow = chart_palette_verbs();
    CommandPalette::new_restricted(Altitude::View, Frecency::new(), &allow)
}

#[test]
fn keep_only_lists_filter_rows_under_its_title() {
    let mut p = chart_palette();
    p.update_query("keep only");
    assert!(
        p.match_count() >= 2,
        "expected Filter rows and Hide a column"
    );

    let first_candidate = p.candidate(0).expect("first candidate");
    assert_eq!(first_candidate.longname, "filter-rows-at-cursor");
    assert_eq!(first_candidate.tier, 3);

    let first_row = p.row(0);
    assert_eq!(first_row.label, "Filter rows");
    assert_eq!(
        first_row.detail.as_deref(),
        Some("also known as \u{201c}Keep Only\u{201d}")
    );
    assert_eq!(
        first_row.keystroke,
        Some(keys_label("w", KeyPlatform::host()))
    );

    // Hide a column matches via "Keep Only Field" at tier 4, below Filter rows.
    let hide_idx = (0..p.match_count())
        .find(|&i| p.candidate(i).unwrap().longname == "hide-column")
        .expect("hide-column matches Keep Only Field");
    assert!(hide_idx > 0);
    assert_eq!(p.candidate(hide_idx).unwrap().tier, 4);
    let hide_row = p.row(hide_idx);
    assert_eq!(hide_row.label, "Hide a column");
    assert_eq!(
        hide_row.detail.as_deref(),
        Some("also known as \u{201c}Keep Only Field\u{201d}")
    );
}

#[test]
fn fill_null_names_polars() {
    let mut p = chart_palette();
    p.update_query("fill_null");
    assert!(p.match_count() > 0, "fill_null should match fill-nulls");

    let first_candidate = p.candidate(0).expect("first candidate");
    assert_eq!(first_candidate.longname, "fill-nulls");
    assert_eq!(first_candidate.tier, 3);

    let first_row = p.row(0);
    assert_eq!(first_row.label, "Fill in missing values");
    assert_eq!(first_row.detail.as_deref(), Some("fill_null in Polars"));
    assert_eq!(
        first_row.keystroke,
        Some(keys_label("f", KeyPlatform::host()))
    );

    // Canonical spec source: WHERE in SQL.
    p.update_query("where");
    let first_candidate = p.candidate(0).expect("where matches filter-rows");
    assert_eq!(first_candidate.longname, "filter-rows-at-cursor");
    let first_row = p.row(0);
    assert_eq!(first_row.label, "Filter rows");
    assert_eq!(first_row.detail.as_deref(), Some("WHERE in SQL"));
}

#[test]
fn derive_finds_add_a_calculated_column_with_its_long_name() {
    let mut p = chart_palette();
    p.update_query("derive");
    assert!(p.match_count() > 0, "derive should match derive-column");

    let first_candidate = p.candidate(0).expect("first candidate");
    assert_eq!(first_candidate.longname, "derive-column");
    assert_eq!(first_candidate.tier, 2);

    let first_row = p.row(0);
    assert_eq!(first_row.label, "Add a calculated column");
    assert_eq!(first_row.detail.as_deref(), Some("derive-column"));
    assert_eq!(
        first_row.keystroke,
        Some(keys_label("=", KeyPlatform::host()))
    );

    // Same for cast-column: title "Change a column's type", long name detail.
    p.update_query("cast");
    let cast_candidate = p.candidate(0).expect("cast matches cast-column");
    assert_eq!(cast_candidate.longname, "cast-column");
    assert_eq!(cast_candidate.tier, 2);
    let cast_row = p.row(0);
    assert_eq!(cast_row.label, "Change a column's type");
    assert_eq!(cast_row.detail.as_deref(), Some("cast-column"));
}

#[test]
fn an_unbuilt_operations_word_lists_nothing() {
    // Exclude dedupe-rows from the palette's allow list (as an unbuilt
    // operation is absent from the registry): its alias must list no row.
    let without_dedupe: Vec<&str> = chart_palette_verbs()
        .into_iter()
        .filter(|&v| v != "dedupe-rows")
        .collect();
    let mut p = CommandPalette::new_restricted(Altitude::View, Frecency::new(), &without_dedupe);
    p.update_query("Remove Duplicates");
    let names: Vec<&str> = (0..p.match_count())
        .map(|i| p.candidate(i).unwrap().longname)
        .collect();
    assert!(
        !names.contains(&"dedupe-rows"),
        "an unbuilt operation must not appear when its alias is searched: {names:?}"
    );

    // With dedupe-rows in the palette's corpus, the same alias lists it.
    let mut with_dedupe = chart_palette();
    with_dedupe.update_query("Remove Duplicates");
    assert_eq!(
        with_dedupe.candidate(0).map(|c| c.longname),
        Some("dedupe-rows")
    );
    assert_eq!(with_dedupe.row(0).label, "Deduplicate rows");
    assert_eq!(
        with_dedupe.row(0).detail.as_deref(),
        Some("also known as \u{201c}Remove Duplicates\u{201d}")
    );

    // A Protocol-altitude palette does not list grid-only operations either.
    let mut protocol = CommandPalette::new(Altitude::Protocol, Frecency::new());
    protocol.update_query("Remove Duplicates");
    let protocol_names: Vec<&str> = (0..protocol.match_count())
        .map(|i| protocol.candidate(i).unwrap().longname)
        .collect();
    assert!(
        !protocol_names.contains(&"dedupe-rows"),
        "a view-only operation leaked into the protocol palette: {protocol_names:?}"
    );
}

#[test]
fn operation_detail_formats_every_match_kind() {
    assert_eq!(
        operation_detail(
            &arc::words::Matched::Title,
            "fill-nulls",
            "Fill each missing value in a column with a value or an expression."
        ),
        "Fill each missing value in a column with a value or an expression."
    );
    assert_eq!(
        operation_detail(
            &arc::words::Matched::Sentence,
            "fill-nulls",
            "Fill each missing value in a column with a value or an expression."
        ),
        "Fill each missing value in a column with a value or an expression."
    );
    assert_eq!(
        operation_detail(
            &arc::words::Matched::LongName,
            "derive-column",
            "Add a new column."
        ),
        "derive-column"
    );
    assert_eq!(
        operation_detail(
            &arc::words::Matched::Alias {
                word: "fill_null".to_string(),
                source: Some("Polars".to_string()),
            },
            "fill-nulls",
            "Fill each missing value."
        ),
        "fill_null in Polars"
    );
    assert_eq!(
        operation_detail(
            &arc::words::Matched::Alias {
                word: "Keep Only".to_string(),
                source: None,
            },
            "filter-rows",
            "Keep only the rows."
        ),
        "also known as \u{201c}Keep Only\u{201d}"
    );

    // Stay in lockstep with arc's own Hit::detail wording across all match kinds.
    for query in [
        "Filter rows",
        "derive",
        "fill_null",
        "keep only",
        "expression",
    ] {
        for hit in arc::words::search(query) {
            assert_eq!(
                operation_detail(&hit.rank.matched, hit.long_name, hit.sentence),
                hit.detail(),
                "detail drifted from arc::words::Hit::detail for query {query:?} / {}",
                hit.long_name
            );
        }
    }
}

#[test]
fn add_sources_and_key_verbs_still_find_their_operation_rows() {
    let mut p = chart_palette();

    // "Add sources" and "sources" (menu/ribbon wording for open-sources-browser)
    // still find the read-file row, alongside arc's own "read-file".
    for query in [
        "add sources",
        "sources",
        "open-sources-browser",
        "read-file",
    ] {
        p.update_query(query);
        let first = p
            .candidate(0)
            .unwrap_or_else(|| panic!("{query:?} returned no candidate"));
        assert_eq!(
            first.longname, "open-sources-browser",
            "{query:?} did not rank open-sources-browser first"
        );
        assert_eq!(p.row(0).label, "Read a file");
    }

    // Both arc's long names and the registry's -at-cursor verbs find filter and sort.
    for (query, expected_verb, expected_title) in [
        ("filter-rows", "filter-rows-at-cursor", "Filter rows"),
        (
            "filter-rows-at-cursor",
            "filter-rows-at-cursor",
            "Filter rows",
        ),
        ("sort-rows", "sort-rows-at-cursor", "Sort rows"),
        ("sort-rows-at-cursor", "sort-rows-at-cursor", "Sort rows"),
    ] {
        p.update_query(query);
        let first = p
            .candidate(0)
            .unwrap_or_else(|| panic!("{query:?} returned no candidate"));
        assert_eq!(first.longname, expected_verb, "{query:?}");
        assert_eq!(p.row(0).label, expected_title, "{query:?}");
    }
}

#[test]
fn a_whitespace_query_shows_the_full_grouped_palette() {
    let mut empty = chart_palette();
    empty.update_query("");
    let mut spaces = chart_palette();
    spaces.update_query("   ");
    assert_eq!(spaces.match_count(), empty.match_count());
    assert!(spaces.header_before(0).is_some());
    for i in 0..empty.match_count() {
        assert_eq!(
            spaces.candidate(i).unwrap().longname,
            empty.candidate(i).unwrap().longname
        );
    }
}

#[test]
fn the_verbs_matcher_agrees_with_arcs_on_tiers() {
    let queries = [
        "",
        "   ",
        "open",
        "zoom-in",
        "zoom in",
        "ZOOM-IN",
        "  zoom  ",
        "pan",
        "left",
        "colour",
        "steps",
        "filter",
        "column's",
        "column\u{2019}s",
        "zi",
        "z i",
        "oss",
        "chart",
        "undo pan/zoom",
        "zzzzzz",
    ];
    let reg = registry();
    for verb in &reg {
        let candidate = arc::words::Candidate {
            title: None,
            long_name: verb.longname,
            aliases: &[],
            sentence: verb.help,
        };
        for query in queries {
            let verb_tier = rank_verb(query, verb.longname, verb.help).map(|(tier, _)| tier);
            let arc_tier = arc::words::rank(query, &candidate).map(|r| r.tier);
            assert_eq!(
                verb_tier, arc_tier,
                "tier mismatch for verb {:?} with query {query:?}",
                verb.longname
            );
        }
    }
}

/// Scratch directory removed on drop, for the headless window test below.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dir = std::env::temp_dir().join(format!(
            "bf-palette-words-{name}-{nanos}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn press(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::default(),
    }
}

struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
}

impl Window {
    fn over_housing(dir: &TempDir, runner: Option<Runner>) -> Self {
        use_own_preview_gate_on_this_thread();
        let data_dir = dir.0.join("data");
        std::fs::create_dir_all(&data_dir).expect("data dir");
        let data = data_dir.join(starts::HOUSING_FILE);
        std::fs::write(&data, include_bytes!("data/california_housing.parquet"))
            .expect("housing writes");
        let boot = Boot::data_file(&data.to_string_lossy()).expect("housing opens");
        let app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
            .running_with(runner)
            .keeping_history(Some(brightfield_protocol::HistoryStore::At(
                dir.0.join("history"),
            )));
        let mut win = Self {
            app,
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 820.0)),
        };
        win.settle();
        win
    }

    fn run(&mut self, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            events,
            ..Default::default()
        };
        let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    fn key(&mut self, key: egui::Key) {
        self.run(vec![press(key)]);
        self.run(Vec::new());
    }

    fn type_text(&mut self, text: &str) {
        self.run(vec![egui::Event::Text(text.to_owned())]);
        self.run(Vec::new());
    }

    fn palette_snapshot(&mut self, query: &str) -> (Vec<String>, Vec<(String, Option<String>)>) {
        self.key(egui::Key::Space);
        assert_eq!(self.app.open_overlay(), Some("palette"));
        self.settle();
        if !query.is_empty() {
            self.type_text(query);
        }
        let rows = self.app.open_palette_rows();
        let display = self.app.open_palette_display();
        self.key(egui::Key::Escape);
        assert_eq!(self.app.open_overlay(), None);
        (rows, display)
    }
}

#[test]
fn rows_read_titles_before_the_description_arrives() {
    let dir_without = TempDir::new("without-runner");
    let mut without_runner = Window::over_housing(&dir_without, None);

    let (empty_verbs_before, empty_display_before) = without_runner.palette_snapshot("");
    assert!(
        empty_display_before
            .iter()
            .any(|(label, _)| label == "Filter rows"),
        "empty palette reads operation titles with no runner: {empty_display_before:?}"
    );
    assert!(
        empty_display_before
            .iter()
            .any(|(label, _)| label == "Add a calculated column"),
        "empty palette reads derive-column's title with no runner: {empty_display_before:?}"
    );

    let (keep_verbs_before, keep_display_before) = without_runner.palette_snapshot("keep only");
    assert_eq!(
        keep_display_before.first(),
        Some(&(
            "Filter rows".to_string(),
            Some("also known as \u{201c}Keep Only\u{201d}".to_string())
        ))
    );

    // Now open a window with the real runner, load arc's description for an
    // operation so descriptions have arrived, and verify the palette rows and
    // order do not change.
    let dir_with = TempDir::new("with-runner");
    let runner = Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"));
    let mut with_runner = Window::over_housing(&dir_with, Some(runner));

    let spec = operation_ui::spec("fill-nulls").expect("fill-nulls is built");
    let ctx = with_runner.ctx.clone();
    let mut described = false;
    for _ in 0..600 {
        let _ = with_runner
            .app
            .start_operation_spec(&ctx, spec, Start::Cell, Some("house_age"));
        let pending = with_runner
            .app
            .operation_said()
            .is_some_and(|said| said.starts_with("Reading arc's description"));
        if !pending {
            described = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
        with_runner.run(Vec::new());
    }
    assert!(described, "arc never finished describing fill-nulls");
    with_runner.key(egui::Key::Escape);
    with_runner.settle();

    let (empty_verbs_after, empty_display_after) = with_runner.palette_snapshot("");
    let (keep_verbs_after, keep_display_after) = with_runner.palette_snapshot("keep only");

    assert_eq!(empty_verbs_before, empty_verbs_after);
    assert_eq!(empty_display_before, empty_display_after);
    assert_eq!(keep_verbs_before, keep_verbs_after);
    assert_eq!(keep_display_before, keep_display_after);
}
