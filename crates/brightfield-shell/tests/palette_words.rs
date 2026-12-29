//! Palette operation-word matching: ranking operation rows by arc's matcher,
//! displaying titles and match details, excluding unbuilt operations, reading
//! titles before arc's description arrives, and keeping the verbs' matcher in
//! parity with arc's tiers.

use std::path::PathBuf;
use std::time::Duration;

use brightfield_keys::palette::rank_verb;
use brightfield_keys::{
    keys_label, registry, Altitude, Condition, CursorColumn, Frecency, KeyPlatform, Selected,
    Situation,
};
use brightfield_shell::column_record;
use brightfield_shell::data_file;
use brightfield_shell::data_grid::{use_own_preview_gate_on_this_thread, GridCursor};
use brightfield_shell::design::Mode;
use brightfield_shell::operation_ui::{self, Start};
use brightfield_shell::overlays::{
    chart_palette_verbs, operation_detail, stage_of_verb, CommandPalette,
};
use brightfield_shell::protocol::SpineRole;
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

/// The Keys sheet is found by the word an analyst would type for it, though the command's name
/// and the sheet's title say Keys.
#[test]
fn the_word_keyboard_finds_the_command_that_opens_the_keys_sheet() {
    let reg = registry();
    let found: Vec<&str> = reg
        .iter()
        .filter(|verb| rank_verb("keyboard", verb.longname, verb.help).is_some())
        .map(|verb| verb.longname)
        .collect();
    assert!(
        found.contains(&"open-help"),
        "the palette's matcher finds {found:?} for `keyboard`, not the command that opens the Keys sheet"
    );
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

fn scratch_config() {
    use std::sync::OnceLock;
    static CONFIG: OnceLock<PathBuf> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("bf-palette-words-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch config dir");
        std::env::set_var(brightfield_shell::startup::CONFIG_DIR_VAR, &dir);
        dir
    });
}

impl Window {
    fn over_housing(dir: &TempDir, runner: Option<Runner>) -> Self {
        scratch_config();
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

/// A live grid situation on a loaded table of the analyst's own Protocol, with
/// `cursor_column` when the cursor sits on a column.
fn grid_situation(cursor_column: Option<CursorColumn>) -> Situation {
    let mut selected = vec![
        Selected::Protocol,
        Selected::Rows,
        Selected::NodeRows,
        Selected::GridRows,
    ];
    let mut conditions = vec![
        Condition::ProtocolSource,
        Condition::LoadedTable,
        Condition::ViewRecorded,
        Condition::WhereEditable,
    ];
    if let Some(column) = &cursor_column {
        selected.push(Selected::GridCell);
        selected.push(Selected::GridColumn);
        if column.has_missing() {
            conditions.push(Condition::ColumnHasNulls);
        }
    }
    Situation {
        sources: 1,
        selected,
        conditions,
        cursor_column,
        ..Situation::default()
    }
}

/// Stage headings in the order the empty-query palette draws them.
fn stage_headings(p: &CommandPalette) -> Vec<String> {
    (0..p.match_count())
        .filter_map(|i| p.header_before(i))
        .collect()
}

/// The verb longnames listed under `heading` in an empty-query palette.
fn rows_under_heading(p: &CommandPalette, heading: &str) -> Vec<&'static str> {
    let mut current: Option<String> = None;
    let mut out = Vec::new();
    for i in 0..p.match_count() {
        if let Some(h) = p.header_before(i) {
            current = Some(h);
        }
        if current.as_deref() == Some(heading) {
            out.push(p.candidate(i).unwrap().longname);
        }
    }
    out
}

#[test]
fn a_column_with_missing_values_puts_fill_first_in_its_stage() {
    let mut baseline = chart_palette().with_situation(grid_situation(None));
    baseline.update_query("");
    let baseline_headings = stage_headings(&baseline);
    let baseline_shape = rows_under_heading(&baseline, "Shape");
    assert_ne!(
        baseline_shape.first().copied(),
        Some("fill-nulls"),
        "fill-nulls should not lead Shape without missing values: {baseline_shape:?}"
    );

    let mut with_nulls = chart_palette().with_situation(grid_situation(Some(CursorColumn {
        missing: 5,
        detected_type_differs: false,
    })));
    with_nulls.update_query("");

    // Stage order is unchanged.
    assert_eq!(stage_headings(&with_nulls), baseline_headings);
    // Connect rows before Shape are unchanged.
    assert_eq!(
        rows_under_heading(&with_nulls, "Connect"),
        rows_under_heading(&baseline, "Connect")
    );
    // fill-nulls moves to the head of Shape; the rest of Shape keeps its order.
    let shape = rows_under_heading(&with_nulls, "Shape");
    assert_eq!(shape.first().copied(), Some("fill-nulls"));
    let remaining_after: Vec<&str> = shape.iter().copied().skip(1).collect();
    let remaining_baseline: Vec<&str> = baseline_shape
        .iter()
        .copied()
        .filter(|&v| v != "fill-nulls")
        .collect();
    assert_eq!(remaining_after, remaining_baseline);

    // Non-empty queries still rank by text match rather than column fit.
    with_nulls.update_query("filter");
    assert_eq!(
        with_nulls.candidate(0).map(|c| c.longname),
        Some("filter-rows-at-cursor")
    );
}

#[test]
fn a_column_whose_detected_type_differs_puts_cast_first_in_its_stage() {
    let mut baseline = chart_palette().with_situation(grid_situation(None));
    baseline.update_query("");
    let baseline_headings = stage_headings(&baseline);
    let baseline_shape = rows_under_heading(&baseline, "Shape");
    assert_ne!(
        baseline_shape.first().copied(),
        Some("cast-column"),
        "cast-column should not lead Shape when no detected type differs: {baseline_shape:?}"
    );

    let mut differs = chart_palette().with_situation(grid_situation(Some(CursorColumn {
        missing: 0,
        detected_type_differs: true,
    })));
    differs.update_query("");

    assert_eq!(stage_headings(&differs), baseline_headings);
    let shape = rows_under_heading(&differs, "Shape");
    assert_eq!(shape.first().copied(), Some("cast-column"));
    let remaining_after: Vec<&str> = shape.iter().copied().skip(1).collect();
    let remaining_baseline: Vec<&str> = baseline_shape
        .iter()
        .copied()
        .filter(|&v| v != "cast-column")
        .collect();
    assert_eq!(remaining_after, remaining_baseline);

    // When the detected type matches the stored type, cast-column keeps its
    // place.
    let mut agrees = chart_palette().with_situation(grid_situation(Some(CursorColumn {
        missing: 0,
        detected_type_differs: false,
    })));
    agrees.update_query("");
    assert_eq!(rows_under_heading(&agrees, "Shape"), baseline_shape);

    // When both missing values and a differing detected type hold, both
    // operations sit at the head of Shape ahead of every other Shape row.
    let mut both = chart_palette().with_situation(grid_situation(Some(CursorColumn {
        missing: 2,
        detected_type_differs: true,
    })));
    both.update_query("");
    let both_shape = rows_under_heading(&both, "Shape");
    assert!(
        both_shape[..2].contains(&"cast-column") && both_shape[..2].contains(&"fill-nulls"),
        "both fitting operations should lead Shape: {both_shape:?}"
    );
}

#[test]
fn with_no_cursor_the_empty_query_is_unchanged() {
    let mut bare = chart_palette();
    bare.update_query("");
    let bare_rows: Vec<&str> = (0..bare.match_count())
        .map(|i| bare.candidate(i).unwrap().longname)
        .collect();

    let mut no_cursor = chart_palette().with_situation(grid_situation(None));
    no_cursor.update_query("");
    let no_cursor_rows: Vec<&str> = (0..no_cursor.match_count())
        .map(|i| no_cursor.candidate(i).unwrap().longname)
        .collect();

    assert_eq!(no_cursor_rows, bare_rows);
    assert_eq!(stage_headings(&no_cursor), stage_headings(&bare));
}

#[test]
fn a_greyed_fitting_operation_does_not_outrank_live_rows() {
    let mut baseline = chart_palette().with_situation(grid_situation(None));
    baseline.update_query("");
    let baseline_shape = rows_under_heading(&baseline, "Shape");

    // Without ViewRecorded (an unrecorded filter on the grid), fill-nulls and
    // cast-column are greyed while Filter rows and Sort rows stay live.
    let mut unrecorded = grid_situation(Some(CursorColumn {
        missing: 4,
        detected_type_differs: true,
    }));
    unrecorded
        .conditions
        .retain(|c| *c != Condition::ViewRecorded);

    let mut p = chart_palette().with_situation(unrecorded);
    p.update_query("");
    assert_eq!(
        rows_under_heading(&p, "Shape"),
        baseline_shape,
        "greyed operations must keep their place rather than jumping above live rows"
    );
}

impl Window {
    fn over_csv(dir: &TempDir, name: &str, bytes: &[u8], labels: &[(&str, &str)]) -> Self {
        scratch_config();
        use_own_preview_gate_on_this_thread();
        let data = dir.0.join(name);
        std::fs::write(&data, bytes).expect("csv fixture writes");
        if !labels.is_empty() {
            let mut record = column_record::SourceRecord::default();
            for &(column, label) in labels {
                record.fields.insert(
                    column.to_string(),
                    column_record::FieldRecord {
                        label: Some(label.to_string()),
                        nominated: true,
                        ..column_record::FieldRecord::default()
                    },
                );
            }
            let package = column_record::flat_record_path(&data).expect("a record path");
            column_record::write_record(&package, data_file::SOURCE, &record)
                .expect("the record writes");
        }
        let boot = Boot::data_file(&data.to_string_lossy()).expect("csv opens");
        let app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
            .running_with(None)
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

    fn show_grid(&mut self) {
        if self.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
            self.app.open_queue().ask_verb("cycle-spine-width");
            self.settle();
        }
        let table = self
            .app
            .protocol_model()
            .table()
            .and_then(|id| self.app.protocol_model().label_of(id))
            .expect("held table label")
            .to_string();
        let asset = self
            .app
            .spine_rows()
            .iter()
            .find(|r| r.role == SpineRole::Asset && r.label == table)
            .expect("table asset row on the spine");
        let pos = asset.rect.center();
        self.run(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::default(),
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::default(),
            },
        ]);
        for _ in 0..100 {
            self.run(Vec::new());
            if !self
                .app
                .chart_doc()
                .grid_preview()
                .is_some_and(|p| p.is_reading())
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        self.settle();
    }

    fn put_cursor(&mut self, col: Option<usize>) {
        self.app.chart_doc_mut().grid_cursor = col.map(|col| GridCursor { row: 0, col });
        self.settle();
    }
}

fn shape_verbs_in(rows: &[String]) -> Vec<&str> {
    rows.iter()
        .map(String::as_str)
        .filter(|v| stage_of_verb(v) == Some(brightfield_keys::ribbon::Stage::Shape))
        .collect()
}

#[test]
fn the_window_raises_fitting_operations_for_the_cursors_column() {
    // with_nulls.csv columns: 0=city (0 nulls), 1=house_age (1 null), 2=order, 3=median income
    let nulls_dir = TempDir::new("window-nulls");
    let mut nulls_win = Window::over_csv(
        &nulls_dir,
        "with_nulls.csv",
        include_bytes!("data/with_nulls.csv"),
        &[("city", "representation.boolean.terms")],
    );
    nulls_win.show_grid();

    // No cursor: default order.
    nulls_win.put_cursor(None);
    let (no_cursor_rows, _) = nulls_win.palette_snapshot("");
    let no_cursor_shape = shape_verbs_in(&no_cursor_rows);
    assert_ne!(no_cursor_shape.first().copied(), Some("fill-nulls"));
    assert_ne!(no_cursor_shape.first().copied(), Some("cast-column"));

    // Cursor on house_age (1 missing value): fill-nulls moves to the head of Shape.
    nulls_win.put_cursor(Some(1));
    let (missing_rows, _) = nulls_win.palette_snapshot("");
    assert_eq!(
        shape_verbs_in(&missing_rows).first().copied(),
        Some("fill-nulls")
    );

    // Cursor on city (0 nulls; labelled representation.boolean.terms which needs
    // a pattern rather than a plain CAST): order stays as default.
    nulls_win.put_cursor(Some(0));
    let (pattern_rows, _) = nulls_win.palette_snapshot("");
    assert_eq!(shape_verbs_in(&pattern_rows), no_cursor_shape);

    // california_housing_sample.csv: house_age is BIGINT, median_income is DOUBLE.
    // Labelling both as scientific_notation (a plain DOUBLE cast) raises cast-column
    // on house_age and leaves median_income unchanged.
    let cast_dir = TempDir::new("window-cast");
    let mut cast_win = Window::over_csv(
        &cast_dir,
        "california_housing_sample.csv",
        include_bytes!("data/california_housing_sample.csv"),
        &[
            ("house_age", "representation.numeric.scientific_notation"),
            (
                "median_income",
                "representation.numeric.scientific_notation",
            ),
        ],
    );
    cast_win.show_grid();
    let header = std::str::from_utf8(include_bytes!("data/california_housing_sample.csv"))
        .expect("utf8 csv")
        .lines()
        .next()
        .unwrap_or_default();
    let cols: Vec<&str> = header.split(',').collect();
    let house_age_col = cols
        .iter()
        .position(|&c| c == "house_age")
        .expect("house_age");
    let income_col = cols
        .iter()
        .position(|&c| c == "median_income")
        .expect("median_income");

    cast_win.put_cursor(None);
    let (cast_baseline_rows, _) = cast_win.palette_snapshot("");
    let cast_baseline_shape = shape_verbs_in(&cast_baseline_rows);

    cast_win.put_cursor(Some(house_age_col));
    let (cast_rows, _) = cast_win.palette_snapshot("");
    assert_eq!(
        shape_verbs_in(&cast_rows).first().copied(),
        Some("cast-column")
    );

    cast_win.put_cursor(Some(income_col));
    let (same_type_rows, _) = cast_win.palette_snapshot("");
    assert_eq!(shape_verbs_in(&same_type_rows), cast_baseline_shape);
}

fn empty_op_defaults(
    _: &brightfield_shell::operator_ui::OperatorBegin<'_>,
) -> std::collections::BTreeMap<String, serde_json::Value> {
    std::collections::BTreeMap::new()
}

fn op_step_name(draft: &brightfield_shell::operator_ui::OperatorDraft) -> String {
    brightfield_shell::operator_ui::slug_step_name(&draft.op_name)
}

static TEST_DUCKLAKE_PUBLISH_SLOT: brightfield_shell::operator_ui::OperatorUi =
    brightfield_shell::operator_ui::OperatorUi {
        op_name: "ducklake_publish",
        op_ref: "ducklake_publish@1",
        verb: "op-ducklake-publish",
        stage: brightfield_keys::ribbon::Stage::Publish,
        icon: "upload",
        start: brightfield_shell::operator_ui::OperatorStart::Protocol,
        binding_specs: &[],
        defaults: empty_op_defaults,
        field_widget: None,
        check: None,
        full_edition: false,
        name_rule: op_step_name,
        follow: None,
        notes: None,
    };

static TEST_HMMLEARN_SLOT: brightfield_shell::operator_ui::OperatorUi =
    brightfield_shell::operator_ui::OperatorUi {
        op_name: "hmmlearn",
        op_ref: "hmmlearn@1",
        verb: "op-hmmlearn",
        stage: brightfield_keys::ribbon::Stage::Model,
        icon: "code",
        start: brightfield_shell::operator_ui::OperatorStart::Protocol,
        binding_specs: &[],
        defaults: empty_op_defaults,
        field_widget: None,
        check: None,
        full_edition: true,
        name_rule: op_step_name,
        follow: None,
        notes: None,
    };

#[test]
fn registered_operator_slot_interleaves_seamlessly_under_its_stage() {
    use brightfield_keys::ribbon::Stage;
    use brightfield_keys::DispatchContext;
    use brightfield_shell::menu_bar::{menu_rows, Sheet};
    use brightfield_shell::operator_ui::{self, OperatorUi};
    use brightfield_shell::overlays::protocol_palette_verbs;
    use brightfield_shell::ribbon::{ribbon_views, stage_commands, stage_listing};

    // Built production slots are present; unbuilt slots (ducklake_publish, hmmlearn)
    // stay off until registered.
    let baseline: Vec<&str> = operator_ui::built()
        .into_iter()
        .map(|u| u.op_name)
        .collect();
    assert_eq!(
        baseline,
        vec![
            "http_fetch",
            "dlt",
            "html_link_discover",
            "opendal_fetch",
            "opendal_list",
            "opendal_put",
            "archive_extract",
            "convert_charset",
            "encrypt_column",
            "parquet_export",
            "statistics_read",
            "pdf_read",
            "evtx_read",
            "archive_create",
            "stata_write",
            "google_sheets_write",
            "uv",
            "bun",
            "uvr",
            "run_protocol",
            "statsforecast",
            "surprise",
            "standardise_contact",
            "parse_international_address",
            "reconcile",
            "splink",
            "image_embed",
            "describe_write",
            "datapackage_describe",
            "ydf",
            "ydf_apply",
            "sklearn_linear",
            "model_store",
        ]
    );
    assert!(operator_ui::by_op_name("parquet_export").is_some());
    assert!(operator_ui::by_op_name("ydf").is_some());
    assert!(operator_ui::by_op_name("ydf_apply").is_some());
    assert!(operator_ui::by_op_name("sklearn_linear").is_some());
    assert!(operator_ui::by_op_name("model_store").is_some());
    assert!(operator_ui::by_op_name("ducklake_publish").is_none());
    assert!(operator_ui::by_op_name("hmmlearn").is_none());

    // Production Shape operators appear under Shape and match by title, long name, and aliases.
    let mut prod = chart_palette();
    prod.update_query("");
    let shape_rows = rows_under_heading(&prod, "Shape");
    assert!(
        shape_rows.contains(&"op-convert-charset"),
        "convert_charset should sit under Shape: {shape_rows:?}"
    );
    assert!(
        shape_rows.contains(&"op-encrypt-column"),
        "encrypt_column should sit under Shape: {shape_rows:?}"
    );
    prod.update_query("iconv");
    assert_eq!(
        prod.candidate(0).map(|c| c.longname),
        Some("op-convert-charset")
    );
    prod.update_query("AES-256-SIV");
    assert_eq!(
        prod.candidate(0).map(|c| c.longname),
        Some("op-encrypt-column")
    );
    // The script operators and the one that runs another Protocol sit under
    // Shape. Each is found by its title, the script operators by another
    // tool's word for each, and the Protocol one by its long name.
    for verb in [
        "op-uv",
        "op-bun",
        "op-uvr",
        "op-run-protocol",
        "op-standardise-contact",
        "op-parse-international-address",
    ] {
        assert!(
            shape_rows.contains(&verb),
            "{verb} should sit under Shape: {shape_rows:?}"
        );
    }
    for (query, verb) in [
        ("Run a Python script", "op-uv"),
        ("Run a JavaScript or TypeScript script", "op-bun"),
        ("Run an R script", "op-uvr"),
        ("uv run", "op-uv"),
        ("bun run", "op-bun"),
        ("Rscript", "op-uvr"),
        ("Run a reusable Protocol", "op-run-protocol"),
        ("run_protocol", "op-run-protocol"),
    ] {
        prod.update_query(query);
        assert_eq!(prod.candidate(0).map(|c| c.longname), Some(verb), "{query}");
    }
    // The forecast and recommend operators sit under Model, and each is the first row for a
    // word of arc's that no other command holds.
    prod.update_query("");
    let model_rows = rows_under_heading(&prod, "Model");
    for verb in [
        "op-statsforecast",
        "op-surprise",
        "op-reconcile",
        "op-splink",
        "op-ydf",
        "op-ydf-apply",
        "op-sklearn-linear",
        "op-model-store",
    ] {
        assert!(
            model_rows.contains(&verb),
            "{verb} should sit under Model: {model_rows:?}"
        );
    }
    for (words, verb) in [
        ("ARIMA", "op-statsforecast"),
        ("Collaborative filtering", "op-surprise"),
        ("E.164", "op-standardise-contact"),
        ("libpostal", "op-parse-international-address"),
        ("Wikidata", "op-reconcile"),
        ("Fellegi-Sunter", "op-splink"),
        ("Gradient boosted trees", "op-ydf"),
        ("load_model", "op-ydf-apply"),
        ("LinearSVC", "op-sklearn-linear"),
        ("Model Writer", "op-model-store"),
    ] {
        prod.update_query(words);
        assert_eq!(prod.candidate(0).map(|c| c.longname), Some(verb), "{words}");
    }

    // The web, API, reader, and archive steps sit under Connect, and each is
    // found by its long name and title.
    prod.update_query("");
    let connect_rows = rows_under_heading(&prod, "Connect");
    for (long_name, verb) in [
        ("http_fetch", "op-http-fetch"),
        ("dlt", "op-dlt"),
        ("html_link_discover", "op-html-link-discover"),
        ("opendal_fetch", "op-opendal-fetch"),
        ("opendal_list", "op-opendal-list"),
        ("archive_extract", "op-archive-extract"),
        ("statistics_read", "op-statistics-read"),
        ("pdf_read", "op-pdf-read"),
        ("evtx_read", "op-evtx-read"),
    ] {
        assert!(
            connect_rows.contains(&verb),
            "{long_name} should sit under Connect: {connect_rows:?}"
        );
        prod.update_query(long_name);
        assert_eq!(
            prod.candidate(0).map(|c| c.longname),
            Some(verb),
            "{long_name}"
        );
    }
    prod.update_query("");
    let publish_rows = rows_under_heading(&prod, "Publish");
    assert!(
        publish_rows.contains(&"op-opendal-put"),
        "opendal_put should sit under Publish: {publish_rows:?}"
    );
    prod.update_query("opendal_put");
    assert_eq!(
        prod.candidate(0).map(|c| c.longname),
        Some("op-opendal-put")
    );
    // `html_link_discover` (not yet in arc's operations.json) renders its
    // plain-English title on empty queries and matches "Discover links".
    prod.update_query("");
    let discover_idx = (0..prod.match_count())
        .find(|&i| prod.candidate(i).unwrap().longname == "op-html-link-discover")
        .expect("html_link_discover row on empty query");
    assert_eq!(prod.row(discover_idx).label, "Discover links on a web page");
    prod.update_query("Discover links");
    assert_eq!(
        prod.candidate(0).map(|c| c.longname),
        Some("op-html-link-discover")
    );
    assert_eq!(prod.row(0).label, "Discover links on a web page");

    static TEST_SLOTS: [&OperatorUi; 2] = [&TEST_DUCKLAKE_PUBLISH_SLOT, &TEST_HMMLEARN_SLOT];
    operator_ui::with_test_slots(&TEST_SLOTS, || {
        let parquet_words = arc::words::of("parquet_export").expect("parquet_export words");
        let fetch_words = arc::words::of("http_fetch").expect("http_fetch words");

        // Empty query: interleaved under Publish / Connect with no separate Operators heading.
        let mut p = chart_palette();
        p.update_query("");
        let headings = stage_headings(&p);
        assert!(
            !headings.iter().any(|h| h.eq_ignore_ascii_case("operators")),
            "operators must not form a separate heading: {headings:?}"
        );
        let publish_rows = rows_under_heading(&p, "Publish");
        assert!(
            publish_rows.contains(&"op-parquet-export"),
            "parquet_export should sit under Publish: {publish_rows:?}"
        );
        assert!(
            publish_rows.contains(&"op-ducklake-publish"),
            "ducklake_publish should sit under Publish: {publish_rows:?}"
        );
        let connect_rows = rows_under_heading(&p, "Connect");
        assert!(
            connect_rows.contains(&"op-http-fetch"),
            "http_fetch should sit under Connect: {connect_rows:?}"
        );

        let pq_idx = (0..p.match_count())
            .find(|&i| p.candidate(i).unwrap().longname == "op-parquet-export")
            .expect("parquet_export row");
        let pq_row = p.row(pq_idx);
        assert_eq!(pq_row.label, parquet_words.title);
        assert_eq!(
            pq_row.detail.as_deref(),
            Some(parquet_words.sentence.as_str())
        );
        assert!(
            !pq_row.label.to_lowercase().contains("on run")
                && !pq_row
                    .detail
                    .as_deref()
                    .unwrap_or_default()
                    .to_lowercase()
                    .contains("on run"),
            "operator row carries no 'on run' badge: {pq_row:?}"
        );
        assert_eq!(pq_row.keystroke, None);

        // Protocol palette lists Protocol-scoped operators (http_fetch, ducklake_publish)
        // and excludes Table-scoped ones (parquet_export).
        let proto_verbs = protocol_palette_verbs();
        assert!(proto_verbs.contains(&"op-http-fetch"));
        assert!(proto_verbs.contains(&"op-ducklake-publish"));
        assert!(!proto_verbs.contains(&"op-parquet-export"));

        // Searching "export" matches parquet_export at Tier 2 via snake_case splitting.
        p.update_query("export");
        let export_idx = (0..p.match_count())
            .find(|&i| p.candidate(i).unwrap().longname == "op-parquet-export")
            .expect("export should match parquet_export");
        assert_eq!(p.candidate(export_idx).unwrap().tier, 2);
        assert_eq!(p.row(export_idx).label, parquet_words.title);

        // Exact long_name search ("parquet_export") matches at Tier 1 with long_name detail.
        p.update_query("parquet_export");
        let exact = p.candidate(0).expect("parquet_export first");
        assert_eq!(exact.longname, "op-parquet-export");
        assert_eq!(exact.tier, 1);
        assert_eq!(p.row(0).label, parquet_words.title);
        assert_eq!(p.row(0).detail.as_deref(), Some("parquet_export"));

        // Sourced alias ("write_parquet" in Polars) matches at Tier 3.
        p.update_query("write_parquet");
        let alias = p.candidate(0).expect("write_parquet first");
        assert_eq!(alias.longname, "op-parquet-export");
        assert_eq!(alias.tier, 3);
        assert_eq!(p.row(0).detail.as_deref(), Some("write_parquet in Polars"));

        // Unnamed alias ("Write Parquet") uses typographic quotes.
        p.update_query("Write Parquet");
        let unnamed = p.candidate(0).expect("Write Parquet first");
        assert_eq!(unnamed.longname, "op-parquet-export");
        assert_eq!(unnamed.tier, 3);
        assert_eq!(
            p.row(0).detail.as_deref(),
            Some("also known as \u{201c}Write Parquet\u{201d}")
        );

        // Ribbon stage tab lists built operators under their stage with catalogue title.
        assert_eq!(stage_listing("op-parquet-export"), Some(Stage::Publish));
        assert_eq!(stage_listing("op-http-fetch"), Some(Stage::Connect));
        let publish_ribbon = ribbon_views(
            &stage_commands(Stage::Publish),
            &Situation::default(),
            DispatchContext::GridFocused,
            KeyPlatform::Mac,
        );
        let ribbon_pq = publish_ribbon
            .iter()
            .flatten()
            .find(|v| v.longname == "op-parquet-export")
            .expect("op-parquet-export on Publish ribbon");
        assert_eq!(ribbon_pq.label, parquet_words.title);
        assert_eq!(ribbon_pq.keycap, None);
        assert!(
            ribbon_pq
                .unavailable
                .as_deref()
                .is_some_and(|s| s.contains(&parquet_words.title)),
            "unavailability sentence should name catalogue title: {:?}",
            ribbon_pq.unavailable
        );

        // Menu bar includes built operators on Data / Protocol menus with catalogue title + ellipsis.
        let menus = menu_rows(&Situation::default(), Sheet::None);
        let data_pq = menus
            .iter()
            .find(|r| r.longname == "op-parquet-export")
            .expect("op-parquet-export in menu bar");
        assert_eq!(data_pq.menu, "Data");
        assert_eq!(data_pq.title, format!("{}\u{2026}", parquet_words.title));
        assert_eq!(data_pq.keys, None);

        let proto_fetch = menus
            .iter()
            .find(|r| r.longname == "op-http-fetch")
            .expect("op-http-fetch in menu bar");
        assert_eq!(proto_fetch.menu, "Protocol");
        assert_eq!(proto_fetch.title, format!("{}\u{2026}", fetch_words.title));
    });

    let after: Vec<&str> = operator_ui::built()
        .into_iter()
        .map(|u| u.op_name)
        .collect();
    assert_eq!(after, baseline);
    assert!(operator_ui::by_op_name("parquet_export").is_some());
    assert!(operator_ui::by_op_name("ducklake_publish").is_none());
    assert!(operator_ui::by_op_name("hmmlearn").is_none());
}

#[test]
fn describe_operator_and_record_update_helpers_round_trip_with_pinned_arc() {
    use brightfield_shell::operation::{self, DescriptionUpdate};

    let runner = Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"));

    // Unified operation list separates SQL operations from explorer-facing operators.
    let operators = operation::list_operators(&runner).expect("arc lists operators");
    assert!(
        operators.contains(&"parquet_export".to_string()),
        "{operators:?}"
    );
    assert!(
        operators.contains(&"http_fetch".to_string()),
        "{operators:?}"
    );
    assert!(
        !operators.contains(&"ducklake_write".to_string()),
        "internal operators stay out of default list: {operators:?}"
    );

    // describe_operator parses with_schema, reads, writes, version, wraps, example, and words.
    let desc = operation::describe_operator(&runner, "parquet_export@1")
        .expect("parquet_export describes");
    assert_eq!(desc.long_name, "parquet_export");
    assert_eq!(desc.kind, "operator");
    assert_eq!(desc.stage, "publish");
    assert_eq!(desc.version, "1");
    assert_eq!(desc.title, "Export to Parquet");
    assert!(!desc.sentence.is_empty());
    assert!(desc
        .reads
        .iter()
        .any(|r| r.name == "input" && r.kind == "table"));
    assert!(desc
        .writes
        .iter()
        .any(|w| w.name == "dest" && w.kind == "file"));
    assert!(desc.with_schema.pointer("/properties/input").is_some());
    assert!(desc.with_schema.pointer("/properties/dest").is_some());
    assert!(!desc.example.is_empty());

    // Record and update an operator step via the runner, preserving surrounding comments.
    let dir = TempDir::new("op-record-update");
    let history = dir.0.join("history");
    std::fs::write(
        dir.0.join("arcform.yaml"),
        "# keep this header comment\nname: export_probe\nsteps:\n  - name: seed\n    sql: models/01_seed.sql\n",
    )
    .expect("manifest writes");
    std::fs::create_dir_all(dir.0.join("models")).expect("models dir");
    std::fs::write(
        dir.0.join("models/01_seed.sql"),
        "CREATE OR REPLACE TABLE orders AS SELECT 1 AS id;\n",
    )
    .expect("seed model writes");

    let recorded = operation::record_operator_with_history(
        &runner,
        &dir.0,
        "parquet_export@1",
        "export_orders",
        &serde_json::json!({"input": "orders", "dest": "build/orders.parquet"}),
        Some("Write orders snapshot"),
        Some(&history),
    )
    .expect("record_operator succeeds");
    assert!(!recorded.said.is_empty());
    let after_record = std::fs::read_to_string(dir.0.join("arcform.yaml")).expect("manifest");
    assert!(after_record.contains("# keep this header comment"));
    assert!(after_record.contains("op: parquet_export@1"));
    assert!(after_record.contains("description: Write orders snapshot"));

    // Update keeping description untouched.
    operation::update_operator_with_history(
        &runner,
        &dir.0,
        "export_orders",
        &serde_json::json!({"input": "orders", "dest": "build/orders_v2.parquet", "compression": "snappy"}),
        DescriptionUpdate::Keep,
        Some(&history),
    )
    .expect("update_operator keeping description succeeds");
    let after_keep = std::fs::read_to_string(dir.0.join("arcform.yaml")).expect("manifest");
    assert!(after_keep.contains("# keep this header comment"));
    assert!(after_keep.contains("build/orders_v2.parquet"));
    assert!(after_keep.contains("compression: snappy"));
    assert!(after_keep.contains("description: Write orders snapshot"));

    // Update clearing description.
    operation::update_operator_with_history(
        &runner,
        &dir.0,
        "export_orders",
        &serde_json::json!({"input": "orders", "dest": "build/orders_v3.parquet"}),
        DescriptionUpdate::Clear,
        Some(&history),
    )
    .expect("update_operator clearing description succeeds");
    let after_clear = std::fs::read_to_string(dir.0.join("arcform.yaml")).expect("manifest");
    assert!(after_clear.contains("# keep this header comment"));
    assert!(after_clear.contains("build/orders_v3.parquet"));
    assert!(!after_clear.contains("Write orders snapshot"));
}
