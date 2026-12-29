//! Brightfield's operation registry against arc's own list and the key
//! registry: a slot for every operation arc holds, and a built operation
//! exactly where a key or a palette row can start it.
//!
//! The runner is the `brightfield-shell` binary cargo built for this suite,
//! which becomes `arc` under the runner variable, so the operations and their
//! descriptions here are arc's at the pinned rev.

use crate::support::operations;

use std::collections::BTreeSet;

use crate::support::harness::runner;
use brightfield_keys::{registry, DispatchContext, KeyPlatform, Situation};
use brightfield_protocol::silver::FinetypeTransforms;
use brightfield_shell::menu_bar::{menu_rows, Sheet};
use brightfield_shell::operation::{self, OperationDescription, ValueShape};
use brightfield_shell::operation_ui::header::Gesture;
use brightfield_shell::operation_ui::{
    self, open, Begin, HeaderPart, OperationUi, Stage, Start, OPERATIONS,
};
use brightfield_shell::ribbon::{context_commands, ribbon_views, stage_commands};
use operations::OpWindow;

fn described(long_name: &str) -> OperationDescription {
    operation::describe(&runner(), long_name)
        .unwrap_or_else(|e| panic!("{long_name} describes: {e}"))
}

/// The registry verb that starts `long_name`: its own long name, but for the
/// three operations whose command was in the registry before it.
fn verb_of(long_name: &str) -> &str {
    match long_name {
        "filter-rows" => "filter-rows-at-cursor",
        "sort-rows" => "sort-rows-at-cursor",
        "read-file" => "open-sources-browser",
        other => other,
    }
}

/// Columns of the housing sample, for a draft to begin over.
fn housing_columns() -> Vec<String> {
    ["median_income", "house_age", "rooms", "population"]
        .iter()
        .map(|c| (*c).to_string())
        .collect()
}

/// The draft `ui` begins as over the housing sample's columns, from its first
/// start, on `house_age`.
fn begun(ui: &OperationUi, description: &OperationDescription) -> operation_ui::Draft {
    let columns = housing_columns();
    let taken = vec![("by_age".to_string(), vec!["house_age".to_string()])];
    let transforms = FinetypeTransforms::vendored();
    let quote = |name: &str| name.to_string();
    let begin = Begin {
        start: ui.starts.first().copied().unwrap_or(Start::Cell),
        table: Some("california_housing_sample"),
        column: Some("house_age"),
        columns: &columns,
        facts: &[],
        description,
        taken: &taken,
        model: None,
        transforms: &transforms,
        quote: &quote,
    };
    (ui.begin)(&begin).unwrap_or_else(|e| panic!("{} begins: {e}", ui.long_name))
}

#[test]
fn every_operation_arc_holds_has_one_slot() {
    let listed: BTreeSet<String> = operation::list_operations(&runner())
        .expect("arc lists its operations")
        .into_iter()
        .collect();
    let slots: BTreeSet<String> = OPERATIONS
        .iter()
        .map(|(name, _)| (*name).to_string())
        .collect();
    assert_eq!(slots.len(), OPERATIONS.len(), "no long name twice");
    assert_eq!(slots, listed);
    for (name, slot) in OPERATIONS {
        if let Some(ui) = slot() {
            assert_eq!(ui.long_name, name, "the slot holds its own operation");
        }
    }
}

#[test]
fn an_operation_is_built_exactly_when_its_command_is_in_the_key_registry() {
    let verbs: BTreeSet<&str> = registry().iter().map(|v| v.longname).collect();
    for (name, _) in OPERATIONS {
        let verb = verb_of(name);
        match operation_ui::spec(name) {
            Some(ui) => {
                assert_eq!(ui.verb, verb, "{name}'s verb");
                assert!(
                    verbs.contains(verb),
                    "{name} is built and {verb} is no verb"
                );
                assert!(operation_ui::by_verb(verb).is_some(), "{verb} finds {name}");
            }
            None => {
                // An unbuilt operation's own long name is no command yet; the
                // three older commands stay, and start nothing of this registry.
                if verb == name {
                    assert!(!verbs.contains(name), "{name} is a verb and is not built");
                }
                assert!(operation_ui::by_verb(verb).is_none(), "{verb}");
            }
        }
    }
    let built: Vec<&str> = operation_ui::built().map(|ui| ui.long_name).collect();
    let in_order: Vec<&str> = OPERATIONS
        .iter()
        .filter(|(name, _)| operation_ui::spec(name).is_some())
        .map(|(name, _)| *name)
        .collect();
    assert_eq!(built, in_order);
}

fn operator_verb_of(op_name: &str) -> String {
    format!("op-{}", op_name.replace('_', "-"))
}

fn arc_stage_to_keys(stage: arc::words::Stage) -> Stage {
    match stage {
        arc::words::Stage::Connect => Stage::Connect,
        arc::words::Stage::Shape => Stage::Shape,
        arc::words::Stage::Model => Stage::Model,
        arc::words::Stage::Publish => Stage::Publish,
    }
}

#[test]
fn every_explorer_operator_arc_holds_has_a_keys_entry_and_catalogue_words() {
    let listed: BTreeSet<String> = operation::list_operators(&runner())
        .expect("arc lists its operators")
        .into_iter()
        .collect();
    let entries = brightfield_keys::operations::all_operator_entries();
    let declared_verbs: BTreeSet<String> = entries
        .iter()
        .map(|(_, _, entry)| entry.longname.to_string())
        .collect();
    // `html_link_discover` is described, checked, recorded, and run by the
    // pinned arc even though arc keeps `explorer_facing: false` until a later
    // catalogue bump; verify arc describes it and allow it beside the listing.
    let mut expected_verbs: BTreeSet<String> = listed.iter().map(|n| operator_verb_of(n)).collect();
    if declared_verbs.contains("op-html-link-discover")
        && !expected_verbs.contains("op-html-link-discover")
    {
        operation::describe_operator(&runner(), "html_link_discover")
            .expect("arc describes html_link_discover");
        expected_verbs.insert("op-html-link-discover".to_string());
    }
    assert_eq!(
        declared_verbs, expected_verbs,
        "brightfield-keys operator entries must match arc's explorer-facing operators"
    );
    for op_name in &listed {
        let words =
            arc::words::of(op_name).unwrap_or_else(|| panic!("{op_name} missing from arc::words"));
        let expected_stage = arc_stage_to_keys(
            arc::words::stage(op_name)
                .unwrap_or_else(|| panic!("{op_name} missing stage in arc::words")),
        );
        let verb = operator_verb_of(op_name);
        let (_, stage, entry) = entries
            .iter()
            .find(|(_, _, e)| e.longname == verb)
            .unwrap_or_else(|| panic!("{verb} missing from all_operator_entries"));
        assert_eq!(*stage, expected_stage, "{op_name} stage mismatch");
        assert_eq!(entry.label, words.title, "{op_name} label mismatch");
    }
}

fn assert_slot_matches_keys_entry(
    ui: &'static brightfield_shell::operator_ui::OperatorUi,
    entries: &[(bool, Stage, brightfield_keys::VerbEntry)],
    reg: &[brightfield_keys::VerbEntry],
) {
    let (_, keys_stage, keys_entry) = entries
        .iter()
        .find(|(_, _, entry)| entry.longname == ui.verb)
        .unwrap_or_else(|| panic!("{} missing from brightfield-keys", ui.verb));
    let derived = brightfield_shell::operator_ui::verb_entry(ui);
    assert_eq!(ui.stage, *keys_stage, "{} stage mismatch", ui.verb);
    assert_eq!(
        derived.label, keys_entry.label,
        "{} label mismatch",
        ui.verb
    );
    assert_eq!(
        derived.needs, keys_entry.needs,
        "{} needs mismatch",
        ui.verb
    );
    assert_eq!(
        derived.scope_applicability, keys_entry.scope_applicability,
        "{} scope_applicability mismatch",
        ui.verb
    );
    assert_eq!(
        derived.binding_specs, keys_entry.binding_specs,
        "{} binding_specs mismatch",
        ui.verb
    );
    assert_eq!(
        derived.scores.is_some(),
        keys_entry.scores.is_some(),
        "{} scores presence mismatch",
        ui.verb
    );
    assert!(
        reg.iter().any(|v| v.longname == ui.verb),
        "{} is built in OPERATORS but absent from registry()",
        ui.verb
    );
}

fn empty_registry_test_defaults(
    _: &brightfield_shell::operator_ui::OperatorBegin<'_>,
) -> std::collections::BTreeMap<String, serde_json::Value> {
    std::collections::BTreeMap::new()
}

fn registry_test_step_name(draft: &brightfield_shell::operator_ui::OperatorDraft) -> String {
    brightfield_shell::operator_ui::slug_step_name(&draft.op_name)
}

#[test]
fn an_operator_is_built_exactly_when_its_command_is_in_the_key_registry() {
    use brightfield_shell::operator_ui::{self, OperatorStart, OperatorUi};

    let entries = brightfield_keys::operations::all_operator_entries();
    let built_in_keys: BTreeSet<&str> = entries
        .iter()
        .filter(|(built, _, _)| *built)
        .map(|(_, _, entry)| entry.longname)
        .collect();
    let built_slots: Vec<&'static OperatorUi> = operator_ui::OPERATORS
        .iter()
        .filter_map(|(name, slot)| {
            let ui = slot()?;
            assert_eq!(ui.op_name, *name, "slot holds its own operator");
            Some(ui)
        })
        .collect();
    let built_in_shell: BTreeSet<&str> = built_slots.iter().map(|ui| ui.verb).collect();
    assert_eq!(
        built_in_shell, built_in_keys,
        "operator_ui::OPERATORS and brightfield-keys OP_*_BUILT flags must stay in lockstep"
    );

    let reg = registry();
    for ui in built_slots {
        assert_slot_matches_keys_entry(ui, &entries, &reg);
    }

    // Exercise the per-slot derivation check immediately via scoped test slots
    // so `verb_entry` drift against `all_operator_entries` is caught on unbuilt
    // Publish and Connect slots as well as production built slots.
    static TEST_DUCKLAKE: OperatorUi = OperatorUi {
        op_name: "ducklake_publish",
        op_ref: "ducklake_publish@1",
        verb: "op-ducklake-publish",
        stage: Stage::Publish,
        icon: "upload",
        start: OperatorStart::Protocol,
        binding_specs: &[],
        defaults: empty_registry_test_defaults,
        field_widget: None,
        check: None,
        full_edition: false,
        name_rule: registry_test_step_name,
        follow: None,
        notes: None,
    };
    static TEST_FETCH: OperatorUi = OperatorUi {
        op_name: "http_fetch",
        op_ref: "http_fetch@1",
        verb: "op-http-fetch",
        stage: Stage::Connect,
        icon: "download",
        start: OperatorStart::Protocol,
        binding_specs: &[],
        defaults: empty_registry_test_defaults,
        field_widget: None,
        check: None,
        full_edition: false,
        name_rule: registry_test_step_name,
        follow: None,
        notes: None,
    };
    static TEST_SLOTS: [&OperatorUi; 2] = [&TEST_DUCKLAKE, &TEST_FETCH];
    operator_ui::with_test_slots(&TEST_SLOTS, || {
        let test_reg = registry();
        for ui in &TEST_SLOTS {
            assert_slot_matches_keys_entry(ui, &entries, &test_reg);
        }
    });
}

#[test]
fn each_built_operations_draft_names_only_what_arc_describes() {
    // `read-file` begins no draft: its command opens the sources browser, which
    // adds the file itself.
    for ui in operation_ui::built().filter(|ui| ui.starts != [Start::SourcesBrowser]) {
        let description = described(ui.long_name);
        let draft = begun(ui, &description);
        assert_eq!(draft.long_name, ui.long_name);
        for (key, _) in &draft.values {
            assert!(
                description.parameters.iter().any(|p| p.key == *key),
                "{} takes no {key}",
                ui.long_name
            );
        }
        for (role, _) in &draft.reads {
            assert!(
                description
                    .reads
                    .iter()
                    .any(|r| r.name == *role && r.kind == "table"),
                "{} reads no table as {role}",
                ui.long_name
            );
        }
        if let Some(field) = &ui.field {
            for key in field.keys {
                let parameter = description.parameters.iter().find(|p| p.key == *key);
                assert!(parameter.is_some(), "{}'s field edits {key}", ui.long_name);
                assert!(
                    !matches!(parameter.map(|p| &p.shape), Some(ValueShape::Choice { .. })),
                    "{}'s field types a word of a few",
                    ui.long_name
                );
            }
        }
    }
}

#[test]
fn each_built_operation_is_filed_under_its_stage() {
    for ui in operation_ui::built() {
        let stage = match ui.long_name {
            "read-file" | "read-delimited" | "list-files" | "generate-rows" | "read-columnar"
            | "read-elements" | "read-yaml" | "read-log" | "read-ods" | "read-google-sheet"
            | "read-xml" | "read-html-table" => Stage::Connect,
            "join-tables"
            | "append-rows"
            | "join-positional"
            | "set-operation"
            | "compare-tables"
            | "join-range"
            | "join-fuzzy"
            | "group-matches"
            | "merge-tables"
            | "pick-survivor"
            | "find-similar"
            | "find-outliers"
            | "find-itemsets"
            | "evaluate-model"
            | "build-features"
            | "walk-graph"
            | "fit-regression"
            | "classify-neighbours"
            | "resample-series"
            | "tokenise-text"
            | "embed-text"
            | "train-text-classifier"
            | "classify-text"
            | "search-text"
            | "train-linear-model"
            | "apply-model"
            | "cluster-rows"
            | "test-means"
            | "test-groups"
            | "test-counts"
            | "make-geometry"
            | "measure-geometry"
            | "buffer-geometry"
            | "transform-geometry"
            | "overlay-geometry"
            | "test-geometry-relation"
            | "geocode-address"
            | "grid-cell"
            | "route-network"
            | "join-spatial" => Stage::Model,
            "write-file" | "write-delimited" | "write-json" | "write-columnar" | "write-xlsx"
            | "write-xml" | "write-html-table" | "write-feed" | "write-map" => Stage::Publish,
            _ => Stage::Shape,
        };
        assert_eq!(ui.stage, stage, "{}", ui.long_name);
    }
}

/// Start `spec` on `column` (or from its first start) and wait until arc's
/// description arrives and the operation either starts or opens the spine pick.
fn start_when_described(
    win: &mut OpWindow,
    spec: &'static OperationUi,
    start: Start,
    column: Option<&str>,
) {
    let ctx = win.ctx.clone();
    for _ in 0..600 {
        let started = win.app.start_operation_spec(&ctx, spec, start, column);
        let pending = win
            .app
            .operation_said()
            .is_some_and(|said| said.starts_with("Reading arc's description"));
        if started || !pending {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.run(Vec::new());
    }
    win.settle();
}

#[test]
fn every_place_names_an_operation_by_its_title() {
    let expected_title = |long_name: &str| {
        let title = operation_ui::title(long_name);
        assert_eq!(
            title,
            arc::words::of(long_name)
                .unwrap_or_else(|| panic!("{long_name} has an entry in the catalogue"))
                .title
        );
        title
    };
    assert_eq!(
        operation_ui::title("derive-column"),
        "Add a calculated column"
    );

    // Ribbon entries, menu bar rows, and unmet-need sentences for every built operation.
    let menus = menu_rows(&Situation::default(), Sheet::None);
    for ui in operation_ui::built() {
        let catalogue_title = expected_title(ui.long_name);
        // Read a file opens the Add sources sheet, and its command is called what the sheet is.
        let title = if ui.starts == [Start::SourcesBrowser] {
            "Add sources".to_string()
        } else {
            catalogue_title.clone()
        };
        let ribbon = ribbon_views(
            &stage_commands(ui.stage),
            &Situation::default(),
            DispatchContext::GridFocused,
            KeyPlatform::Mac,
        );
        let entry = ribbon
            .iter()
            .flatten()
            .find(|v| v.longname == ui.verb)
            .unwrap_or_else(|| panic!("{} is on {:?}'s ribbon tab", ui.long_name, ui.stage));
        assert_eq!(entry.label, title, "ribbon label for {}", ui.long_name);
        let ribbon_missing = entry
            .unavailable
            .as_deref()
            .unwrap_or_else(|| panic!("{} is unavailable with an empty situation", ui.long_name));
        assert!(
            ribbon_missing.contains(&title),
            "ribbon sentence for {} should contain {title:?}, got {ribbon_missing:?}",
            ui.long_name
        );

        let menu = menus
            .iter()
            .find(|row| row.longname == ui.verb)
            .unwrap_or_else(|| panic!("{} is on a menu", ui.long_name));
        assert!(
            menu.title == title || menu.title == format!("{title}\u{2026}"),
            "menu bar title for {} should be {title:?}, got {:?}",
            ui.long_name,
            menu.title
        );

        let need_sentence = open::availability(ui, &Situation::default())
            .missing()
            .map(str::to_string)
            .unwrap_or_else(|| panic!("{} lacks a need on an empty situation", ui.long_name));
        assert!(
            need_sentence.contains(&title),
            "status band 'needs' sentence for {} should contain {title:?}, got {need_sentence:?}",
            ui.long_name
        );
        assert_eq!(need_sentence, ribbon_missing, "{}", ui.long_name);

        // Any refusal from `begin` itself (when called with no table/column/taken tables)
        // names the operation by its catalogue title too.
        let desc = described(ui.long_name);
        let transforms = FinetypeTransforms::vendored();
        let quote = |name: &str| name.to_string();
        let empty = Begin {
            start: ui.starts.first().copied().unwrap_or(Start::Cell),
            table: None,
            column: None,
            columns: &[],
            facts: &[],
            description: &desc,
            taken: &[],
            model: None,
            transforms: &transforms,
            quote: &quote,
        };
        if let Err(refused) = (ui.begin)(&empty) {
            assert!(
                refused.starts_with(&catalogue_title),
                "begin refusal for {} should start with {catalogue_title:?}, got {refused:?}",
                ui.long_name
            );
        }
    }

    // Contextual Grid ribbon tab names filter-rows and sort-rows by title.
    let grid_ribbon = ribbon_views(
        &context_commands(brightfield_keys::ribbon::Context::Grid),
        &Situation::default(),
        DispatchContext::GridFocused,
        KeyPlatform::Mac,
    );
    for long_name in ["filter-rows", "sort-rows"] {
        let ui = operation_ui::spec(long_name).expect("built");
        let title = expected_title(long_name);
        let entry = grid_ribbon
            .iter()
            .flatten()
            .find(|v| v.longname == ui.verb)
            .unwrap_or_else(|| panic!("{long_name} is on the Grid tab"));
        assert_eq!(entry.label, title, "Grid tab label for {long_name}");
    }

    // Header menu rows, inspector Column section, and inspector Operation section headings.
    // Append a duplicate row so `dedupe-rows` keeps a step and opens its Operation form
    // rather than stopping with "has no duplicate rows".
    let mut win = OpWindow::on_copy_prepared("with_nulls.csv", |dir| {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(dir.join("with_nulls.csv"))
            .expect("the fixture's copy opens");
        writeln!(file, "Alameda,28,1,1.5").expect("the duplicate row writes");
    });
    win.cursor_on("house_age");
    win.header("house_age", HeaderPart::Menu, Gesture::Secondary);
    let menu_words: Vec<String> = win
        .app
        .chart_doc()
        .header_drawn()
        .menu
        .iter()
        .map(|row| row.words.clone())
        .collect();
    win.key(egui::Key::Escape);
    win.settle();

    let expected_header_titles: Vec<String> = operation_ui::built()
        .filter(|ui| ui.starts.iter().any(|s| matches!(s, Start::Header(_))))
        .map(|ui| expected_title(ui.long_name))
        .collect();
    assert_eq!(
        menu_words, expected_header_titles,
        "header menu rows use catalogue titles"
    );

    // Status band refusal when starting an unavailable operation on a column.
    win.cursor_on("city");
    win.press("f");
    let fill_title = expected_title("fill-nulls");
    let said = win
        .said()
        .expect("fill-nulls says why on a column with no nulls");
    assert!(
        said.contains(&fill_title),
        "status band sentence for fill-nulls should contain {fill_title:?}, got {said:?}"
    );
    win.cursor_on("house_age");

    // Inspector Operation section headings for foot-row operations (filter-rows, sort-rows).
    for (long_name, key) in [("filter-rows", "w"), ("sort-rows", "o")] {
        let title = expected_title(long_name);
        win.cursor_on("house_age");
        win.press(key);
        win.settle();
        assert!(
            win.texts.iter().any(|t| t == &title),
            "Operation section heading for {long_name} should draw {title:?}: {:?}",
            win.texts
        );
        win.key(egui::Key::Escape);
        win.settle();
    }

    // Keep one step so the Protocol has a second table for join-tables and append-rows.
    let hide = operation_ui::spec("hide-column").expect("hide-column is built");
    start_when_described(&mut win, hide, Start::Cell, Some("order"));
    win.settle_reads();
    win.settle();
    let table = win.table();
    win.show_grid_of(&table);
    win.focus_grid();
    win.cursor_on("house_age");

    // Inspector Operation section headings for every operation with a form of its own.
    let mut needs_shapes = Vec::new();
    for ui in operation_ui::built().filter(|ui| ui.form.is_some()) {
        let title = expected_title(ui.long_name);
        let start = ui.starts.first().copied().unwrap_or(Start::Cell);
        start_when_described(&mut win, ui, start, Some("house_age"));
        if win.app.open_overlay() == Some("destination") {
            win.key(egui::Key::Enter);
            win.settle();
        }
        if win.app.spine_pick().is_some() {
            // Wait for the second table's columns, then take it to open the form.
            for _ in 0..200 {
                win.run(Vec::new());
                if win
                    .app
                    .spine_pick()
                    .and_then(|pick| pick.under_cursor())
                    .is_some_and(|c| c.columns.is_some())
                {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            win.key(egui::Key::Enter);
            win.settle();
        }
        if win.app.open_overlay() == Some("destination") {
            win.key(egui::Key::Enter);
            win.settle();
        }
        // `dedupe-rows` keeps at once and then opens its form over its kept step.
        if ui.keeps == operation_ui::Keeps::AtOnce {
            win.settle_reads();
            win.settle();
        }
        // An operation that requires map shapes refuses on a table with no
        // shape column; assert the refusal opens with its title, then verify
        // its form heading over a table holding two shape columns below.
        if ui.long_name != "join-tables"
            && win.making().is_none()
            && win.said().is_some_and(|s| {
                s.contains("map shapes") || s.contains("two columns of map shapes")
            })
        {
            let refused = win.said().expect("shape refusal");
            assert!(
                refused.starts_with(&title),
                "shape refusal for {} should start with {title:?}, got {refused:?}",
                ui.long_name
            );
            needs_shapes.push(ui);
        } else if ui.long_name == "join-tables" {
            // `join-tables` opens the docked Join Profile workbench instead of an
            // Inspector Operation section, leaving the right rail on `Columns`.
            assert!(
                win.texts.iter().any(|t| t.starts_with("Join Profile:")),
                "join-tables should open the docked Join Profile workbench: {:?}",
                win.texts
            );
        } else {
            assert!(
                win.texts.iter().any(|t| t == &title),
                "Operation section heading for {} should draw {title:?}: {:?}",
                ui.long_name,
                win.texts
            );
        }
        win.key(egui::Key::Escape);
        win.settle();
        win.show_grid_of(&table);
        win.focus_grid();
        win.cursor_on("house_age");
    }

    if !needs_shapes.is_empty() {
        let mut shape_win = OpWindow::on_inline_csv_prepared(
            "places.csv",
            "id,lon,lat,lon2,lat2\n1,151.2,-33.8,151.3,-33.9\n2,144.9,-37.8,145.0,-37.9\n",
            |dir| {
                let runner = runner();
                let opened =
                    brightfield_shell::data_file::open(&dir.join("places.csv").to_string_lossy())
                        .expect("places opens");
                opened.protocol.save_to(dir).expect("the Protocol saves");
                let first = operation::StepRequest {
                    long_name: "make-geometry".to_string(),
                    on: Some("places".to_string()),
                    reads: Vec::new(),
                    args: vec![
                        ("x".to_string(), "lon".to_string()),
                        ("y".to_string(), "lat".to_string()),
                        ("crs".to_string(), "EPSG:4326".to_string()),
                        ("into".to_string(), "geom_a".to_string()),
                    ],
                };
                operation::record_step(&runner, dir, "one_shape", &first)
                    .expect("one_shape records");
                let second = operation::StepRequest {
                    long_name: "make-geometry".to_string(),
                    on: Some("one_shape".to_string()),
                    reads: Vec::new(),
                    args: vec![
                        ("x".to_string(), "lon2".to_string()),
                        ("y".to_string(), "lat2".to_string()),
                        ("crs".to_string(), "EPSG:4326".to_string()),
                        ("into".to_string(), "geom_b".to_string()),
                    ],
                };
                operation::record_step(&runner, dir, "two_shapes", &second)
                    .expect("two_shapes records");
            },
        );
        shape_win.run_to_end();
        shape_win.show_grid_of("two_shapes");
        shape_win.focus_grid();
        shape_win.app.chart_doc_mut().grid_cursor =
            Some(brightfield_shell::data_grid::GridCursor { row: 0, col: 5 });
        shape_win.settle();
        for ui in needs_shapes {
            let title = expected_title(ui.long_name);
            let start = ui.starts.first().copied().unwrap_or(Start::Cell);
            start_when_described(&mut shape_win, ui, start, Some("geom_a"));
            if shape_win.app.spine_pick().is_some() {
                for _ in 0..200 {
                    shape_win.run(Vec::new());
                    if shape_win
                        .app
                        .spine_pick()
                        .and_then(|pick| pick.under_cursor())
                        .is_some_and(|c| c.columns.is_some())
                    {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                shape_win.key(egui::Key::Enter);
                shape_win.settle();
            }
            assert!(
                shape_win.texts.iter().any(|t| t == &title),
                "Operation section heading for {} over shape table should draw {title:?}: {:?}",
                ui.long_name,
                shape_win.texts
            );
            shape_win.key(egui::Key::Escape);
            shape_win.settle();
            shape_win.show_grid_of("two_shapes");
            shape_win.focus_grid();
            shape_win.app.chart_doc_mut().grid_cursor =
                Some(brightfield_shell::data_grid::GridCursor { row: 0, col: 5 });
            shape_win.settle();
        }
    }
}

#[test]
fn ctrl_shift_chords_do_not_trigger_global_or_ctrl_commands() {
    let mut win = OpWindow::on_copy_of("with_nulls.csv");
    win.cursor_on("house_age");

    // `press("ctrl-shift-g")` must not fall through to `ctrl-g` (`generate-rows`),
    // while `press("ctrl-g")` still opens `generate-rows`.
    win.press("ctrl-shift-g");
    assert_ne!(
        win.making().map(|d| d.long_name),
        Some("generate-rows"),
        "ctrl-shift-g must not start generate-rows"
    );
    assert!(
        !win.answered.contains(&"generate-rows"),
        "ctrl-shift-g must not answer generate-rows: {:?}",
        win.answered
    );
    win.key(egui::Key::Escape);
    win.settle();
    for _ in 0..600 {
        win.press("ctrl-g");
        if win.making().is_some() {
            break;
        }
        let pending = win
            .app
            .operation_said()
            .is_some_and(|said| said.starts_with("Reading arc's description"));
        assert!(pending, "ctrl-g failed: {:?}", win.said());
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.run(Vec::new());
    }
    assert_eq!(
        win.making().map(|d| d.long_name),
        Some("generate-rows"),
        "ctrl-g must still start generate-rows"
    );
    win.key(egui::Key::Escape);
    win.settle();

    // Off the Mac, Control-Shift sets both `ctrl` and `command` beside `shift`
    // (with `mac_cmd` false). None of the ten map chords may trigger a Global
    // command (`open`, `toggle-console`, `new-protocol`, etc.).
    let non_mac_ctrl_shift = egui::Modifiers {
        alt: false,
        ctrl: true,
        shift: true,
        mac_cmd: false,
        command: true,
    };
    let map_chords = [
        ("make-geometry", egui::Key::G),
        ("measure-geometry", egui::Key::A),
        ("buffer-geometry", egui::Key::F),
        ("transform-geometry", egui::Key::T),
        ("overlay-geometry", egui::Key::O),
        ("test-geometry-relation", egui::Key::I),
        ("geocode-address", egui::Key::K),
        ("grid-cell", egui::Key::N),
        ("route-network", egui::Key::W),
        ("join-spatial", egui::Key::J),
    ];
    for (op, key) in map_chords {
        win.focus_grid();
        win.run(vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: non_mac_ctrl_shift,
        }]);
        let answered = win.answered.clone();
        win.settle();
        for forbidden in [
            "open",
            "toggle-console",
            "new-protocol",
            "close-place",
            "generate-rows",
        ] {
            assert!(
                !answered.contains(&forbidden),
                "{op}'s ctrl-shift chord triggered {forbidden}: {answered:?}"
            );
        }
        if operation_ui::spec(op).is_some() {
            assert!(
                answered.contains(&op),
                "{op}'s ctrl-shift chord should answer {op}: {answered:?}"
            );
        }
        win.key(egui::Key::Escape);
        win.settle();
    }

    // Plain Cmd-O, Cmd-J, and Cmd-N keep working without Shift.
    for (verb, key) in [
        ("open", egui::Key::O),
        ("toggle-console", egui::Key::J),
        ("new-protocol", egui::Key::N),
    ] {
        let mut check_win = OpWindow::on_copy_of("with_nulls.csv");
        check_win.cursor_on("house_age");
        check_win.run(vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        }]);
        assert!(
            check_win.answered.contains(&verb),
            "plain cmd-{key:?} should answer {verb}: {:?}",
            check_win.answered
        );
    }
}
