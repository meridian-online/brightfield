//! A folder opened at the front door lands in the model pane: the tables it found and the joins
//! between them, shown as a diagram, a list or the Ossie file, with `v` stepping through the three.
//!
//! Every window here is headless and opens the engine's own-files fixture through the window's
//! own open, with the `brightfield-shell` binary cargo built as its runner. The config directory
//! and arc's directories point at a scratch folder of this file's before anything reads them, so
//! no Protocol lands under the developer's real data directory. What a test asserts about the
//! pane it reads off the frame the pane drew ([`ModelPane::drawn`]).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::support::harness::{button, press, runner};
use brightfield_shell::data_file::{self, Opened};
use brightfield_shell::design::Mode;
use brightfield_shell::model_pane::{ModelPane, ModelView};
use brightfield_shell::run::{self};
use brightfield_shell::window::{Boot, MeridianApp};

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-model-pane-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols"] {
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

/// The engine's own-files fixture: three tables, and three files it cannot read.
fn fixture() -> PathBuf {
    scratch();
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../brightfield-engine/tests/data/own_files")
}

/// One headless window that opened the fixture folder.
struct Window {
    app: MeridianApp,
    ctx: egui::Context,
}

impl Window {
    fn over_fixture() -> Self {
        let mut win = Self {
            app: MeridianApp::headless(Boot::empty(), Mode::Light).running_with(Some(runner())),
            ctx: egui::Context::default(),
        };
        win.frame(Vec::new());
        let dir = fixture();
        win.app
            .open_path_knowing(&win.ctx, &dir.to_string_lossy(), &[]);
        // The open's full pass lands before the test looks.
        win.app
            .model_pane_mut()
            .expect("the folder opens into the model pane")
            .finish_discovery();
        win.frame(Vec::new());
        win
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
    }

    fn key(&mut self, key: egui::Key) {
        self.frame(vec![press(key, egui::Modifiers::NONE)]);
    }

    fn pane(&self) -> &ModelPane {
        self.app.model_pane().expect("the model pane is open")
    }
}

#[test]
fn opens_on_diagram() {
    let win = Window::over_fixture();
    let pane = win.pane();
    assert_eq!(pane.view, ModelView::Diagram);
    let drawn = pane.drawn();
    assert_eq!(drawn.view, Some(ModelView::Diagram));
    // The summary heads the pane, and the diagram is laid out under it at the layout's size.
    assert_eq!(drawn.header.first(), Some(&pane.summary_line()));
    let tables = pane.protocol.sources.tables.len();
    assert!(
        pane.summary_line().starts_with(&format!("{tables} tables")),
        "{}",
        pane.summary_line()
    );
    let diagram = drawn.diagram.expect("the diagram was laid out");
    assert!(diagram.width() > 0.0 && diagram.height() > 0.0);
    assert!(
        !win.app.front_door_is_live(),
        "the pane stands in the door's place"
    );
}

#[test]
fn v_cycles_three_views() {
    let mut win = Window::over_fixture();
    win.key(egui::Key::V);
    assert_eq!(win.pane().view, ModelView::List);
    let list = win.pane().drawn().clone();
    assert_eq!(list.view, Some(ModelView::List));
    assert!(
        list.body.iter().any(|row| row.contains("items")),
        "the list names each table: {:?}",
        list.body
    );

    win.key(egui::Key::V);
    assert_eq!(win.pane().view, ModelView::File);
    let file = win.pane().drawn().clone();
    assert_eq!(file.view, Some(ModelView::File));
    assert_eq!(
        file.body.join("\n").trim_end(),
        win.pane().file_text().trim_end(),
        "the file view draws the Ossie file as written"
    );
    assert!(file.body.iter().any(|line| line.contains("0.2.0.dev0")));

    win.key(egui::Key::V);
    assert_eq!(win.pane().view, ModelView::Diagram);
    assert_eq!(win.pane().drawn().view, Some(ModelView::Diagram));
}

#[test]
fn each_view_has_a_key_of_its_own() {
    let mut win = Window::over_fixture();
    for (digit, key, view) in [
        ("3", egui::Key::Num3, ModelView::File),
        ("2", egui::Key::Num2, ModelView::List),
        ("1", egui::Key::Num1, ModelView::Diagram),
    ] {
        win.frame(vec![
            press(key, egui::Modifiers::NONE),
            egui::Event::Text(digit.to_owned()),
        ]);
        win.frame(Vec::new());
        assert_eq!(win.pane().view, view, "{digit}");
        assert_eq!(win.pane().drawn().view, Some(view));
    }
}

#[test]
fn l_still_moves_focus() {
    let mut win = Window::over_fixture();
    win.key(egui::Key::L);
    assert_eq!(
        win.pane().view,
        ModelView::Diagram,
        "`l` is the window's motion, not a view key"
    );
    win.key(egui::Key::V);
    win.key(egui::Key::L);
    assert_eq!(win.pane().view, ModelView::List);
    for key in [egui::Key::H, egui::Key::J, egui::Key::K] {
        win.key(key);
        assert_eq!(
            win.pane().view,
            ModelView::List,
            "{key:?} is not a view key"
        );
    }
}

#[test]
fn skipped_sources_are_named() {
    let win = Window::over_fixture();
    // The files a clean checkout of the fixture holds that are not tables, in the order discover
    // reports them, each with the first line of the reason it gives.
    let found = brightfield_engine::sources::discover(&fixture()).expect("the fixture reads");
    let named: Vec<String> = found
        .skipped
        .iter()
        .map(|(path, why)| {
            format!(
                "{} ({})",
                path.file_name().unwrap().to_string_lossy(),
                why.lines().next().unwrap_or("").trim()
            )
        })
        .collect();
    let expected = format!("2 files skipped: {}", named.join(", "));
    assert!(
        expected.starts_with("2 files skipped: broken.csv ("),
        "{expected}"
    );
    assert!(
        expected.ends_with(", notes.txt (not a kind of file Brightfield reads)"),
        "{expected}"
    );
    let header = &win.pane().drawn().header;
    // Under the summary and the line saying what the model was found from.
    assert_eq!(header.get(2), Some(&expected), "{header:?}");
    // A hidden file beside them, as a file manager leaves one, is not named.
    assert!(!expected.contains(".DS_Store"));
}

/// A pane over the retail fixture's model, which has joins to route, drawn once as the list.
fn retail_list() -> ModelPane {
    let dir = scratch().join(format!("retail-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../brightfield-ossie/fixtures/retail_extract/model.ossie.yaml");
    std::fs::copy(fixture, dir.join("model.ossie.yaml")).unwrap();
    let protocol = brightfield_shell::own_files::OwnProtocol {
        dir,
        sources: brightfield_engine::sources::SourceSet::default(),
        profiles: Vec::new(),
    };
    let mut pane = ModelPane::open(protocol, runner()).expect("the retail model reads");
    pane.view = ModelView::List;
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1200.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw, |ui| pane.ui(ui, Mode::Light));
    pane
}

#[test]
fn the_lists_gutter_routes_each_join_between_its_two_rows() {
    let pane = retail_list();
    let drawn = pane.drawn();
    let model = &pane.model;
    let placed = |name: &str| {
        model
            .datasets
            .iter()
            .any(|d| d.name == name && !d.meta.excluded && d.meta.folded_into.is_none())
    };
    // Every join between two placed tables, read off the model rather than the list.
    let mut expected: Vec<&str> = model
        .relationships
        .iter()
        .filter(|r| r.from != r.to && placed(&r.from) && placed(&r.to))
        .map(|r| r.name.as_str())
        .collect();
    expected.sort_unstable();
    let mut routed: Vec<&str> = drawn
        .routes
        .iter()
        .map(|r| r.route.relationship.as_str())
        .collect();
    routed.sort_unstable();
    assert_eq!(routed, expected, "one connector per placed join");
    assert!(!routed.is_empty());

    // The Joins (N) section comes first, followed by Tables (N).
    let join_count = model.relationships.len();
    assert_eq!(
        drawn.list_sections,
        vec![
            format!("Joins ({join_count})"),
            format!("Tables ({})", model.datasets.len()),
        ]
    );
    let possible = model
        .relationships
        .iter()
        .filter(|r| expected.contains(&r.name.as_str()))
        .filter(|r| brightfield_ossie::is_proposal(r))
        .count();
    assert!(possible > 0, "the fixture has a possible join to review");
    assert_eq!(
        drawn.body[..join_count]
            .iter()
            .filter(|line| line.contains(" · possible"))
            .count(),
        possible,
        "{:?}",
        &drawn.body[..join_count]
    );

    let table_of = |row: usize| drawn.body[row].split(" · ").nth(1).map(str::to_string);
    for r in &drawn.routes {
        let rel = model
            .relationships
            .iter()
            .find(|x| x.name == r.route.relationship)
            .unwrap();
        // It links the rows of the two tables it joins…
        assert_eq!(
            table_of(r.route.from_row).as_deref(),
            Some(rel.from.as_str())
        );
        assert_eq!(table_of(r.route.to_row).as_deref(), Some(rel.to.as_str()));
        // …with a tick into the middle of each, from a run left of the ticks' end…
        assert_eq!(r.ticks.0, drawn.list_rows[r.route.from_row].center().y);
        assert_eq!(r.ticks.1, drawn.list_rows[r.route.to_row].center().y);
        assert!(r.x < r.tick_end, "{r:?}");
        // …dashed when the join is only possible.
        assert_eq!(
            r.route.possible,
            rel.meta.grade == brightfield_ossie::Grade::Possible
        );
    }
    // No two routes on one lane meet, so a tick never lands on another route's run.
    let span = |r: &brightfield_shell::model_pane::RouteDrawn| {
        let (a, b) = (r.route.from_row, r.route.to_row);
        (a.min(b), a.max(b))
    };
    for (i, a) in drawn.routes.iter().enumerate() {
        for b in &drawn.routes[i + 1..] {
            if a.route.lane == b.route.lane {
                let ((a0, a1), (b0, b1)) = (span(a), span(b));
                assert!(a1 < b0 || b1 < a0, "{a:?} and {b:?} share a lane");
            } else {
                assert_ne!(a.x, b.x, "different lanes stand apart");
            }
        }
    }
}

#[test]
fn palette_lists_three_views() {
    let mut win = Window::over_fixture();
    win.key(egui::Key::Space);
    let rows = win.app.open_palette_rows();
    let registry = brightfield_keys::registry();
    let help = |longname: &str| {
        registry
            .iter()
            .find(|v| v.longname == longname)
            .map(|v| v.help)
            .unwrap()
    };
    let helps: Vec<&str> = rows.iter().map(|r| help(r)).collect();
    for wanted in [
        "Show the model as a diagram",
        "Show the model as a list",
        "Show the model as the Ossie file",
    ] {
        assert!(helps.contains(&wanted), "{wanted:?} in {helps:?}");
    }
    assert!(rows.iter().any(|r| r == "cycle-model-view"), "{rows:?}");
    // Every row the palette offers is one of the pane's own verbs, the
    // ribbon's, which the window offers wherever the ribbon is drawn, an
    // activity of the node in focus, which the model step offers too, or quick
    // open, which the window offers over any open Protocol.
    assert!(
        rows.iter()
            .all(|r| brightfield_shell::model_pane::is_model_verb(r)
                || brightfield_keys::ribbon::RIBBON_VERBS.contains(&r.as_str())
                || brightfield_keys::activity::ACTIVITY_VERBS.contains(&r.as_str())
                || r == brightfield_shell::window::QUICK_OPEN),
        "{rows:?}"
    );
}

#[test]
fn the_palettes_rows_change_the_view() {
    let mut pane = opened_pane();
    for (verb, view) in [
        ("show-model-file", ModelView::File),
        ("show-model-list", ModelView::List),
        ("show-model-diagram", ModelView::Diagram),
        ("cycle-model-view", ModelView::List),
    ] {
        assert!(pane.perform(verb));
        assert_eq!(pane.view, view, "{verb}");
    }
    assert!(!pane.perform("dive-in"));
}

fn opened_pane() -> ModelPane {
    let Opened::Model(protocol) =
        data_file::open_any(&fixture(), &runner()).expect("the folder opens")
    else {
        panic!("two tables are a model");
    };
    ModelPane::open(protocol, runner()).expect("the model reads")
}

#[test]
fn save_model_writes_the_file_and_reruns_only_the_silver_steps() {
    let mut pane = opened_pane();
    let dir = pane.protocol.dir.clone();
    let manifest = || std::fs::read_to_string(dir.join("arcform.yaml")).unwrap();
    let before = manifest();
    let left_out = pane
        .model
        .datasets
        .iter()
        .map(|d| d.name.clone())
        .find(|name| before.contains(&format!("silver_{name}")))
        .expect("a dataset with a silver step");

    let mut model = pane.model.clone();
    model
        .datasets
        .iter_mut()
        .find(|d| d.name == left_out)
        .unwrap()
        .meta
        .excluded = true;
    // …and a field dropped from a table kept, so its silver step's SQL changes and must run.
    let changed = {
        let kept = model
            .datasets
            .iter_mut()
            .find(|d| {
                d.name != left_out
                    && before.contains(&format!("silver_{}", d.name))
                    && d.fields
                        .iter()
                        .filter(|f| !f.name.starts_with("__"))
                        .count()
                        > 1
            })
            .expect("a kept table with two fields");
        let at = kept
            .fields
            .iter()
            .rposition(|f| !f.name.starts_with("__"))
            .unwrap();
        kept.fields.remove(at);
        kept.name.clone()
    };
    pane.save_model(model.clone()).expect("the save runs");

    // The file holds the new model, and the pane shows it.
    let written = std::fs::read_to_string(dir.join("model.ossie.yaml")).unwrap();
    assert_eq!(brightfield_ossie::read(&written).unwrap(), model);
    assert_eq!(pane.model, model);
    assert_eq!(pane.file_text(), written);
    // The silver steps were rewritten for it: the left-out table has none.
    let after = manifest();
    assert!(!after.contains(&format!("silver_{left_out}")), "{after}");
    assert!(after.contains("load_"), "the load steps stay: {after}");

    // The run that followed executed no load step: arc re-runs only what changed.
    let newest = run::record_paths_newest_first(&dir)
        .into_iter()
        .next()
        .expect("the save ran the Protocol");
    let contract =
        brightfield_protocol::contract::parse_contract(&std::fs::read(&newest).unwrap()).unwrap();
    // The changed table's silver step ran.
    let silver = contract
        .steps
        .iter()
        .find(|s| s.name == format!("silver_{changed}"))
        .expect("the changed table's silver step is in the run");
    assert_eq!(
        silver.status.state,
        brightfield_protocol::contract::StepState::Success,
        "{} did not run",
        silver.name
    );
    let loads: Vec<_> = contract
        .steps
        .iter()
        .filter(|s| s.name.starts_with("load_"))
        .collect();
    assert!(!loads.is_empty());
    for step in loads {
        assert_eq!(
            step.status.state,
            brightfield_protocol::contract::StepState::Skipped,
            "{} ran again",
            step.name
        );
    }
}

impl Window {
    /// A window booted as a launch naming `typed` would be, given its first frame.
    fn typed(typed: &str) -> Self {
        scratch();
        let boot = Boot::open(typed, brightfield_protocol::layout::Flow::Vertical, None)
            .expect("the typed path is one the window opens");
        let mut win = Self {
            app: MeridianApp::headless(boot, Mode::Light).running_with(Some(runner())),
            ctx: egui::Context::default(),
        };
        win.frame(Vec::new());
        win
    }

    fn click(&mut self, at: egui::Pos2) {
        self.frame(vec![egui::Event::PointerMoved(at), button(at, true)]);
        self.frame(vec![button(at, false)]);
    }

    /// Leave a table of the model out, as the inspector's button does, and answer which.
    fn leave_out_a_table(&mut self) -> (String, brightfield_ossie::Model) {
        let name = self.pane().model.datasets[0].name.clone();
        self.app.perform_model_action(
            &self.ctx,
            brightfield_shell::model_inspector::ModelAction::LeaveOut(name.clone()),
        );
        let model = self.pane().model.clone();
        assert!(
            model
                .datasets
                .iter()
                .any(|d| d.name == name && d.meta.excluded),
            "the table is left out"
        );
        (name, model)
    }
}

#[test]
fn a_typed_folder_opens_into_the_model_pane() {
    let mut win = Window::typed(&fixture().to_string_lossy());
    if win.app.sources_browser().is_some() {
        win.frame(vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        win.frame(Vec::new());
    }
    let pane = win
        .app
        .model_pane()
        .expect("the folder opens into the model pane");
    assert_eq!(pane.protocol.sources.tables.len(), 3);
}

#[test]
fn a_reshaped_model_reopens_from_the_door() {
    let mut win = Window::over_fixture();
    let dir = win.pane().protocol.dir.clone();
    let (left_out, reshaped) = win.leave_out_a_table();

    // Home, and the door lists the Protocol among the analyst's own.
    win.frame(Vec::new());
    let home = win
        .app
        .home_rect()
        .expect("the bar draws Home over the model pane");
    win.click(home.center());
    assert!(win.app.model_pane().is_none(), "Home leaves the model pane");
    win.frame(Vec::new());
    let id = dir.join("arcform.yaml").to_string_lossy().into_owned();
    let row = win
        .app
        .front_door_rows()
        .iter()
        .find(|r| r.id == id)
        .unwrap_or_else(|| {
            panic!(
                "the door lists no row for {id}: {:?}",
                win.app.front_door_rows()
            )
        })
        .id
        .clone();

    // The row's click opens its id through `open_protocol_path`. The other tests here make
    // Protocol folders while this one runs, and each new one moves the rows, so the open is taken
    // by the row's id rather than by a click at where the row stood a frame ago.
    win.app.open_protocol_path(&win.ctx, &row);
    win.frame(Vec::new());
    let pane = win
        .app
        .model_pane()
        .expect("the row reopens the model pane");
    assert_eq!(pane.protocol.dir, dir, "the same folder, not a new one");
    assert_eq!(pane.model, reshaped, "the reshaped model is shown");
    assert!(pane
        .model
        .datasets
        .iter()
        .any(|d| d.name == left_out && d.meta.excluded));
    assert_eq!(pane.protocol.sources.tables.len(), 3);
}

#[test]
fn a_typed_own_files_protocol_reopens_its_model() {
    let mut win = Window::over_fixture();
    let dir = win.pane().protocol.dir.clone();
    let (left_out, reshaped) = win.leave_out_a_table();
    drop(win);

    for typed in [dir.clone(), dir.join("arcform.yaml")] {
        let win = Window::typed(&typed.to_string_lossy());
        let pane = win
            .app
            .model_pane()
            .unwrap_or_else(|| panic!("{} opens into the model pane", typed.display()));
        assert_eq!(pane.protocol.dir, dir, "the same folder, not a new one");
        assert_eq!(pane.model, reshaped, "the reshaped model is shown");
        // The Protocol's steps are the model's: the left-out table has no silver step.
        let manifest = std::fs::read_to_string(dir.join("arcform.yaml")).unwrap();
        assert!(manifest.contains("load_"), "{manifest}");
        let step = format!("silver_{left_out}");
        assert!(
            !manifest.lines().any(|l| l
                .trim_end()
                .trim_end_matches('\'')
                .ends_with(&format!(" {step}"))
                || l.trim_end()
                    .trim_end_matches('\'')
                    .ends_with(&format!("'{step}"))),
            "{manifest}"
        );
    }
}

/// A relationship the model file holds between tables that are not the model's, as choosing a
/// choropleth records one from the join step to the bundled countries, survives a Save from
/// the pane: the pane sets it aside, as the file view does, and writes it back.
#[test]
fn a_save_keeps_a_relationship_between_tables_the_model_does_not_hold() {
    let opened = opened_pane();
    let dir = opened.protocol.dir.clone();
    let protocol = opened.protocol.clone();
    drop(opened);
    let path = dir.join("model.ossie.yaml");
    let entry: serde_yaml::Value = serde_yaml::from_str(
        r#"name: orders_countries_countries
from: orders_countries
to: countries
from_columns:
- iso_a3
to_columns:
- iso_a3
custom_extensions:
- vendor_name: MERIDIAN
  data: '{"grade":"likely","evidence":{"value_overlap":0.0,"orphans":0,"child_rows":0,"types_agree":false,"name_similarity":0.0},"cardinality":"N:1","verified":"unmeasured","decided_by":"analyst","geometry":"geom","source_column":"country"}'
"#,
    )
    .expect("the relationship is YAML");
    let mut file: serde_yaml::Value =
        serde_yaml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let relationships = file
        .as_mapping_mut()
        .expect("the model file is a mapping")
        .entry("relationships".into())
        .or_insert_with(|| serde_yaml::Value::Sequence(Vec::new()));
    if !relationships.is_sequence() {
        *relationships = serde_yaml::Value::Sequence(Vec::new());
    }
    relationships.as_sequence_mut().unwrap().push(entry);
    std::fs::write(&path, serde_yaml::to_string(&file).unwrap()).unwrap();
    let outlines = brightfield_ossie::read(&std::fs::read_to_string(&path).unwrap())
        .expect("the model file reads with the relationship")
        .relationships
        .into_iter()
        .find(|r| r.name == "orders_countries_countries")
        .expect("the relationship is read");
    let mut pane = ModelPane::open(protocol, runner()).expect("the model reads");
    assert!(
        !pane
            .model
            .relationships
            .iter()
            .any(|r| r.name == outlines.name),
        "a join to a table the model lacks is no join of the diagram"
    );
    let mut edited = pane.model.clone();
    edited.datasets[0].meta.excluded = !edited.datasets[0].meta.excluded;
    pane.save_model(edited).expect("the save runs");

    let written = brightfield_ossie::read(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert!(
        written
            .relationships
            .iter()
            .any(|r| r.name == outlines.name && r.from == outlines.from && r.to == outlines.to),
        "the Save dropped the relationship to the countries: {:?}",
        written
            .relationships
            .iter()
            .map(|r| &r.name)
            .collect::<Vec<_>>()
    );
}

#[test]
fn model_header_draws_add_join_and_rediscover_and_dims_add_join_below_two_tables() {
    let mut win = Window::over_fixture();
    for view in [ModelView::Diagram, ModelView::List] {
        win.app.model_pane_mut().unwrap().view = view;
        win.frame(Vec::new());
        let buttons = &win.pane().drawn().header_buttons;
        let add = buttons
            .iter()
            .find(|b| b.label == "+ Add join")
            .unwrap_or_else(|| panic!("+ Add join missing in {view:?}: {buttons:?}"));
        assert!(!add.dimmed, "+ Add join is active with 3 tables");
        assert_eq!(add.tooltip, None);
        let rediscover = buttons
            .iter()
            .find(|b| b.label == "Rediscover")
            .unwrap_or_else(|| panic!("Rediscover missing in {view:?}: {buttons:?}"));
        assert!(!rediscover.dimmed);
    }

    // Leave out all but one table so < 2 materialised tables remain.
    {
        let pane = win.app.model_pane_mut().unwrap();
        pane.view = ModelView::Diagram;
        for d in pane.model.datasets.iter_mut().skip(1) {
            d.meta.excluded = true;
        }
    }
    win.frame(Vec::new());
    let add = win
        .pane()
        .drawn()
        .header_buttons
        .iter()
        .find(|b| b.label == "+ Add join")
        .expect("+ Add join stays visible when dimmed")
        .clone();
    assert!(add.dimmed, "+ Add join is dimmed with < 2 tables");
    assert_eq!(
        add.tooltip.as_deref(),
        Some("Add join needs at least two loaded tables in the model.")
    );
    // Clicking the dimmed button still delivers the refusal message instead of swallowing clicks.
    win.click(add.rect.center());
    assert_eq!(
        win.pane().status(),
        Some("Add join needs at least two loaded tables in the model.")
    );
}

#[test]
fn list_view_draws_joins_above_tables_with_inline_actions() {
    let mut pane = retail_list();
    let drawn = pane.drawn().clone();
    assert_eq!(
        drawn.list_sections,
        vec![
            format!("Joins ({})", pane.model.relationships.len()),
            format!("Tables ({})", pane.model.datasets.len()),
        ]
    );
    // Join rows carry inline Materialise step -> / Edit / Keep (for proposals) / Drop buttons.
    let proposal = pane
        .model
        .relationships
        .iter()
        .find(|r| brightfield_ossie::is_proposal(r))
        .expect("retail fixture has a proposal")
        .name
        .clone();
    let likely = pane
        .model
        .relationships
        .iter()
        .find(|r| !brightfield_ossie::is_proposal(r))
        .expect("retail fixture has a likely join")
        .name
        .clone();
    let proposal_actions = drawn
        .list_actions
        .iter()
        .find(|a| {
            a.subject == brightfield_render::model_scene::Selection::Relationship(proposal.clone())
        })
        .expect("proposal join row has inline actions");
    let proposal_labels: Vec<&str> = proposal_actions
        .buttons
        .iter()
        .map(|(l, _)| l.as_str())
        .collect();
    assert_eq!(
        proposal_labels,
        vec!["Materialise step \u{2192}", "Edit", "Keep", "Drop"]
    );
    let likely_actions = drawn
        .list_actions
        .iter()
        .find(|a| {
            a.subject == brightfield_render::model_scene::Selection::Relationship(likely.clone())
        })
        .expect("likely join row has inline actions");
    let likely_labels: Vec<&str> = likely_actions
        .buttons
        .iter()
        .map(|(l, _)| l.as_str())
        .collect();
    assert_eq!(
        likely_labels,
        vec!["Materialise step \u{2192}", "Edit", "Drop"]
    );

    // When a join carries a materialised step, its button switches to Open step.
    pane.model
        .relationships
        .iter_mut()
        .find(|r| r.name == likely)
        .unwrap()
        .meta
        .materialised_step = Some("transactions_joined_customers".into());
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1200.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw, |ui| pane.ui(ui, Mode::Light));
    let materialised_actions = pane
        .drawn()
        .list_actions
        .iter()
        .find(|a| {
            a.subject == brightfield_render::model_scene::Selection::Relationship(likely.clone())
        })
        .expect("materialised join row has inline actions");
    assert_eq!(materialised_actions.buttons[0].0, "Open step");

    // Materialised tables carry + Join and Open grid buttons.
    let table_actions = pane
        .drawn()
        .list_actions
        .iter()
        .find(|a| {
            a.subject == brightfield_render::model_scene::Selection::Dataset("transactions".into())
        })
        .expect("transactions row has inline actions");
    let table_labels: Vec<&str> = table_actions
        .buttons
        .iter()
        .map(|(l, _)| l.as_str())
        .collect();
    assert_eq!(table_labels, vec!["+ Join", "Open grid"]);
}

#[test]
fn dragging_column_port_to_column_adds_join_and_selects_it() {
    use brightfield_render::model_scene::{card_port_point, PortSide, Selection};

    let mut win = Window::over_fixture();
    win.frame(Vec::new());
    let diagram = win.pane().drawn().diagram.expect("diagram laid out");
    // Pick two cards with preview columns and no existing join between these exact columns.
    let cards = win.pane().layout().cards.clone();
    assert!(cards.len() >= 2, "fixture has at least 2 cards");
    let from_card = &cards[0];
    let to_card = &cards[1];
    let from_col = from_card.columns[0].name.clone();
    let to_col = to_card.columns[0].name.clone();
    // Ensure this exact pair is not already a relationship so Edit::AddJoin creates a new one.
    if win.pane().model.relationships.iter().any(|r| {
        r.from == from_card.dataset
            && r.to == to_card.dataset
            && r.from_columns == vec![from_col.clone()]
            && r.to_columns == vec![to_col.clone()]
    }) {
        let rel_name = win
            .pane()
            .model
            .relationships
            .iter()
            .find(|r| r.from == from_card.dataset && r.to == to_card.dataset)
            .unwrap()
            .name
            .clone();
        win.app.perform_model_action(
            &win.ctx,
            brightfield_shell::model_inspector::ModelAction::Drop(rel_name),
        );
        win.frame(Vec::new());
    }
    let from_card = win
        .pane()
        .layout()
        .cards
        .iter()
        .find(|c| c.dataset == from_card.dataset)
        .unwrap()
        .clone();
    let to_card = win
        .pane()
        .layout()
        .cards
        .iter()
        .find(|c| c.dataset == to_card.dataset)
        .unwrap()
        .clone();

    let (fx, fy) = card_port_point(&from_card, Some(&from_col), PortSide::Right);
    let from_col_mid =
        diagram.min + egui::vec2((from_card.x + from_card.width / 2.0) as f32, fy as f32);
    let from_port = diagram.min + egui::vec2(fx as f32, fy as f32);
    let (_, ty) = card_port_point(&to_card, Some(&to_col), PortSide::Left);
    let to_col_mid = diagram.min + egui::vec2((to_card.x + to_card.width / 2.0) as f32, ty as f32);

    // Hover the source column so its `+` port becomes visible, then press and drag from the port.
    win.frame(vec![egui::Event::PointerMoved(from_col_mid)]);
    win.frame(vec![
        egui::Event::PointerMoved(from_port),
        button(from_port, true),
    ]);
    let mid = from_port + (to_col_mid - from_port) / 2.0;
    win.frame(vec![egui::Event::PointerMoved(mid)]);
    win.frame(vec![egui::Event::PointerMoved(to_col_mid)]);
    win.frame(vec![button(to_col_mid, false)]);
    win.frame(Vec::new());

    let added = win
        .pane()
        .model
        .relationships
        .iter()
        .find(|r| {
            r.from == from_card.dataset
                && r.to == to_card.dataset
                && r.from_columns == vec![from_col.clone()]
                && r.to_columns == vec![to_col.clone()]
        })
        .unwrap_or_else(|| {
            panic!(
                "expected new join {}.{} -> {}.{}, got {:?}",
                from_card.dataset,
                from_col,
                to_card.dataset,
                to_col,
                win.pane().model.relationships
            )
        });
    assert_eq!(
        win.pane().focus.selected,
        Some(Selection::Relationship(added.name.clone())),
        "new join is immediately selected"
    );
}

#[test]
fn opening_model_view_and_returning_from_grid_activates_model_stage_tab() {
    use brightfield_keys::ribbon::Stage;
    use brightfield_render::model_scene::Selection;
    use brightfield_shell::ribbon::RibbonPick;

    let mut win = Window::over_fixture();
    assert_eq!(
        win.app.ribbon().selected,
        RibbonPick::Stage(Stage::Model),
        "opening Model view selects the Model stage tab"
    );

    // Open a table in the grid, switch the ribbon to Shape, then return to Model view.
    let first = win.pane().model.datasets[0].name.clone();
    assert!(win
        .app
        .open_model_in_grid(&win.ctx, &Selection::Dataset(first)));
    win.frame(Vec::new());
    let shape_tab = win
        .app
        .ribbon_tab_rects()
        .iter()
        .find(|(pick, _)| *pick == RibbonPick::Stage(Stage::Shape))
        .expect("Shape ribbon tab drawn")
        .1;
    win.click(shape_tab.center());
    assert_eq!(win.app.ribbon().selected, RibbonPick::Stage(Stage::Shape));

    assert!(win.app.back_to_model());
    win.frame(Vec::new());
    assert_eq!(
        win.app.ribbon().selected,
        RibbonPick::Stage(Stage::Model),
        "returning to Model view activates the Model stage tab"
    );
}

#[test]
fn sample_best_join_keys_prefers_overlapping_key_over_same_name_trap() {
    let dir = scratch().join(format!("sample-keys-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("arcform.yaml"),
        "name: sample_keys_trap_test\nsteps: []\n",
    )
    .unwrap();
    let db_path = arc::spec::protocol_db_path(&dir).expect("db path");
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let _ = std::fs::remove_file(&db_path);
    {
        let conn = duckdb::Connection::open(&db_path).expect("open temp duckdb");
        conn.execute_batch(
            "CREATE TABLE orders (name VARCHAR, country_code VARCHAR);
             INSERT INTO orders VALUES
               ('Sydney', 'AU'), ('Melbourne', 'AU'), ('Auckland', 'NZ'), ('London', 'GB');
             CREATE TABLE countries (name VARCHAR, iso2 VARCHAR);
             INSERT INTO countries VALUES
               ('Australia', 'AU'), ('New Zealand', 'NZ'), ('United Kingdom', 'GB');",
        )
        .expect("seed tables");
    }
    // Build a two-table model matching those two tables.
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../brightfield-ossie/fixtures/retail_extract/model.ossie.yaml");
    let mut m = brightfield_ossie::read(&std::fs::read_to_string(fixture).unwrap()).unwrap();
    m.relationships.clear();
    m.datasets.truncate(2);
    m.datasets[0].name = "orders".into();
    m.datasets[0].primary_key.clear();
    m.datasets[0].fields.truncate(2);
    m.datasets[0].fields[0].name = "name".into();
    m.datasets[0].fields[0].meta.finetype = None;
    m.datasets[0].fields[1].name = "country_code".into();
    m.datasets[0].fields[1].meta.finetype = Some("geography.location.country_code".into());
    m.datasets[1].name = "countries".into();
    m.datasets[1].primary_key = vec!["iso2".into()];
    m.datasets[1].fields.truncate(2);
    m.datasets[1].fields[0].name = "name".into();
    m.datasets[1].fields[0].meta.finetype = None;
    m.datasets[1].fields[1].name = "iso2".into();
    m.datasets[1].fields[1].meta.finetype = Some("geography.location.country_code".into());
    std::fs::write(dir.join("model.ossie.yaml"), brightfield_ossie::write(&m)).unwrap();
    let protocol = brightfield_shell::own_files::OwnProtocol {
        dir: dir.clone(),
        sources: brightfield_engine::sources::SourceSet::default(),
        profiles: Vec::new(),
    };
    let mut pane = ModelPane::open(protocol, runner()).expect("open model pane");
    assert_eq!(
        pane.sample_best_join_keys("orders", "countries"),
        Some(("country_code".into(), "iso2".into())),
        "overlap-aware ranker must choose country_code = iso2 over zero-overlap name = name"
    );

    // Clicking a pinned column `+` port on `orders.name` must NOT splice `countries.iso2` from the
    // unrelated sampled pair (`country_code`, `iso2`); it falls back cleanly to exact-name `name`.
    use brightfield_render::model_scene::{card_port_point, PortSide};
    use brightfield_shell::model_inspector::ModelPicker;

    let ctx = egui::Context::default();
    let step = |pane: &mut ModelPane, events: Vec<egui::Event>| {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            events,
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| pane.ui(ui, Mode::Light));
    };
    step(&mut pane, Vec::new());
    let origin = pane.drawn().diagram.expect("diagram laid out").min;
    let orders = pane
        .layout()
        .cards
        .iter()
        .find(|c| c.dataset == "orders")
        .expect("orders card")
        .clone();

    let (nx, ny) = card_port_point(&orders, Some("name"), PortSide::Right);
    let name_mid = origin + egui::vec2((orders.x + orders.width / 2.0) as f32, ny as f32);
    let name_port = origin + egui::vec2(nx as f32, ny as f32);
    step(&mut pane, vec![egui::Event::PointerMoved(name_mid)]);
    step(
        &mut pane,
        vec![
            egui::Event::PointerMoved(name_port),
            button(name_port, true),
        ],
    );
    step(&mut pane, vec![button(name_port, false)]);
    let Some(ModelPicker::AddJoin {
        from,
        to,
        from_column,
        to_column,
        ..
    }) = pane.picker().cloned()
    else {
        panic!("clicking orders.name port should open AddJoin picker");
    };
    assert_eq!(
        (
            from.as_str(),
            from_column.as_str(),
            to.as_str(),
            to_column.as_str()
        ),
        ("orders", "name", "countries", "name"),
        "pinned orders.name port must not splice unrelated sampled partner iso2"
    );

    // Conversely, clicking `orders.country_code` port matches the sampled left column and adopts `iso2`.
    // Re-read the diagram origin after the status line appeared above the view.
    step(&mut pane, Vec::new());
    let origin = pane.drawn().diagram.expect("diagram laid out").min;
    let (cx, cy) = card_port_point(&orders, Some("country_code"), PortSide::Right);
    let code_mid = origin + egui::vec2((orders.x + orders.width / 2.0) as f32, cy as f32);
    let code_port = origin + egui::vec2(cx as f32, cy as f32);
    step(&mut pane, vec![egui::Event::PointerMoved(code_mid)]);
    step(
        &mut pane,
        vec![
            egui::Event::PointerMoved(code_port),
            button(code_port, true),
        ],
    );
    step(&mut pane, vec![button(code_port, false)]);
    let Some(ModelPicker::AddJoin {
        from_column,
        to_column,
        ..
    }) = pane.picker().cloned()
    else {
        panic!("clicking orders.country_code port should open AddJoin picker");
    };
    assert_eq!(
        (from_column.as_str(), to_column.as_str()),
        ("country_code", "iso2"),
        "pinned orders.country_code port adopts its matching sampled partner iso2"
    );

    // A secondary-button (right-click) drag between cards must not start a join drag wire.
    let countries = pane
        .layout()
        .cards
        .iter()
        .find(|c| c.dataset == "countries")
        .expect("countries card")
        .clone();
    pane.focus.selected = None;
    let start = origin
        + egui::vec2(
            (orders.x + orders.width / 2.0) as f32,
            (orders.y + orders.height / 2.0) as f32,
        );
    let end = origin
        + egui::vec2(
            (countries.x + countries.width / 2.0) as f32,
            (countries.y + countries.height / 2.0) as f32,
        );
    let secondary = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    step(
        &mut pane,
        vec![egui::Event::PointerMoved(start), secondary(start, true)],
    );
    step(
        &mut pane,
        vec![egui::Event::PointerMoved(start + (end - start) / 2.0)],
    );
    step(&mut pane, vec![egui::Event::PointerMoved(end)]);
    step(&mut pane, vec![secondary(end, false)]);
    assert_eq!(
        pane.picker(),
        None,
        "secondary-button drag must not open the add-join picker"
    );
}
