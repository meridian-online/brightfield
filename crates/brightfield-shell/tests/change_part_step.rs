//! **Outcomes that reshape data add one waiting step.**
//!
//! Covers outcomes that add one waiting step:
//! - Picking a step-backed outcome on a new draft chart or a saved chart adds
//!   a dashed pending step row on the spine without touching the Protocol
//!   folder on disk (every file hash in the folder stays byte-for-byte
//!   identical before Save).
//! - One `Step back` removes the waiting step and the chart's edits together.
//! - `⌘S` writes the step through arc and then writes the chart reading it by
//!   name, with no injected `file:` entry.
//! - A waiting step that no chart reads leaves the spine, and returns if Step
//!   back restores the chart reading it.
//! - Closing without saving preserves the waiting step in Versions history.
//! - On a read-only or untrusted Protocol, chart-only outcomes still preview
//!   and keep while step-backed outcomes are greyed with the existing reason.
//! - Prototype tasks: comparing five columns over time (`unpivot-table`) and
//!   closed days (`clear zeros` and `leave zeros out`), plus `top five and the
//!   rest as Other`.
//! - The country map's unsaved steps draw dashed on the spine until Save, and
//!   one `Step back` takes them back.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use brightfield_protocol::chart_history::{HistoryKind, LocalHistory};
use brightfield_protocol::HistoryStore;
use brightfield_shell::outcomes::Part;
use brightfield_shell::protocol::{SpineMarker, SpineRole, ThinMarkKind};
use brightfield_shell::spine::SpineWidth;
use brightfield_shell::window::Leaving;
use brightfield_spec::ast::{Component, Mark, MarkData, PlotNode, Spec};
use brightfield_spec::edit::plot_at_path;

use crate::support::scenes::{self, Window};

/// Hash every file under `dir` (skipping nothing) as a sorted map of relative
/// path to raw bytes, proving no file was created, removed, or edited.
fn folder_snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(root: &Path, cur: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        let Ok(entries) = std::fs::read_dir(cur) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else if path.is_file() {
                let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
                let bytes = std::fs::read(&path).unwrap_or_default();
                out.insert(rel, bytes);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// The Protocol folder behind `win`.
fn folder(win: &Window) -> PathBuf {
    win.app
        .protocol_model()
        .source()
        .map(|s| s.dir.clone())
        .expect("window holds a Protocol folder")
}

/// The step names recorded in `arcform.yaml` under `dir`.
fn manifest_steps(dir: &Path) -> Vec<String> {
    let manifest = dir.join("arcform.yaml");
    let Ok(text) = std::fs::read_to_string(manifest) else {
        return Vec::new();
    };
    brightfield_protocol::parse_manifest_str(&text)
        .expect("manifest parses")
        .top_level_steps()
        .iter()
        .map(|s| s.name.clone())
        .collect()
}

/// Write a CSV fixture into a fresh scratch folder, open it as a saved
/// Protocol with `scenes::Window`, optionally write saved chart files, and
/// return the window.
fn saved_protocol_with_csv(
    stem: &str,
    table_name: &str,
    csv: &str,
    charts: &[(&str, &str)],
) -> Window {
    let dir = scenes::scratch().join(format!("{stem}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let csv_path = dir.join(format!("{table_name}.csv"));
    std::fs::write(&csv_path, csv).expect("write csv");

    let boot = brightfield_shell::window::Boot::data_file(csv_path.to_str().expect("utf-8"))
        .expect("open csv");
    let mut win = Window::open_with_runner(
        boot,
        Some(brightfield_shell::run::Runner::at(env!(
            "CARGO_BIN_EXE_brightfield-shell"
        ))),
    );
    win.press("cmd-s");
    win.settle();
    assert!(
        dir.join("arcform.yaml").is_file(),
        "initial save wrote no manifest: {}",
        win.said()
    );
    if !charts.is_empty() {
        for (rel, body) in charts {
            let path = dir.join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("chart parent dir");
            }
            std::fs::write(&path, body).expect("write chart");
        }
        let manifest = dir.join("arcform.yaml");
        win.open_path(&manifest);
        win.settle();
    }
    win
}

/// The drawn hero plot's marks.
fn hero_marks(win: &Window) -> Vec<Mark> {
    let spec: &Spec = win.app.chart_doc().live_dashboard().expect("live").spec();
    let plot: &PlotNode =
        plot_at_path(spec, &win.app.chart_doc().composed.plots[0].path).expect("hero plot");
    plot.items
        .iter()
        .filter_map(|item| match item {
            Component::Mark(m) => Some(m.clone()),
            _ => None,
        })
        .collect()
}

/// The table name read by the hero plot's first mark.
fn hero_source(win: &Window) -> Option<String> {
    hero_marks(win).into_iter().find_map(|m| match m.data {
        Some(MarkData::From { source, .. }) => Some(source),
        _ => None,
    })
}

/// Center of the Change section row for `id`.
fn change_row(win: &Window, id: &str) -> egui::Pos2 {
    let change = win.app.change_section().expect("Change section open");
    change
        .drawn()
        .rows
        .iter()
        .find(|(held, _, _)| held == id)
        .unwrap_or_else(|| panic!("no row {id} in {:?}", change.drawn().rows))
        .2
        .center()
}

/// Open the Change section via the `change-chart` verb and search for `query`.
fn search_change(win: &mut Window, query: &str) {
    for _ in 0..3 {
        if win.app.change_section().is_none() {
            break;
        }
        win.press("escape");
        win.settle();
    }
    win.app.open_queue().ask_verb("change-chart");
    win.settle();
    assert_eq!(
        win.app.change_section().map(|c| c.part()),
        Some(Part::Marks),
        "Change section did not open: {}",
        win.said()
    );
    win.type_text(query);
    win.settle();
}

/// Count dashed pending step rows on the List spine whose drawn leading text
/// equals `summary`.
fn pending_spine_step_rows(win: &mut Window, summary: &str) -> usize {
    win.expand_spine();
    win.settle();
    win.app
        .spine_rows()
        .iter()
        .filter(|r| {
            r.role == SpineRole::Pending
                && r.marker == SpineMarker::Unrecorded
                && r.label == "step"
                && r.kind == "unsaved"
                && win
                    .drawn
                    .iter()
                    .any(|(rect, text)| r.rect.intersects(*rect) && text == summary)
        })
        .count()
}

/// Wide five-region monthly table for the comparing-columns prototype task.
const WIDE_CSV: &str = "\
day,north,south,east,west,central
2026-01-01,10,20,15,8,12
2026-01-02,14,18,19,11,15
2026-01-03,12,24,17,9,14
2026-01-04,19,21,22,13,18
2026-01-05,22,25,20,16,21
";

/// Daily sales table with zero values on closed days for the closed-days task.
const CLOSED_DAYS_CSV: &str = "\
day,sales
2026-01-01,120
2026-01-02,145
2026-01-03,0
2026-01-04,0
2026-01-05,160
2026-01-06,155
";

/// Eight-category bar table for the top-five-and-Other outcome.
const EIGHT_CATS_CSV: &str = "\
category,amount
alpha,100
beta,90
gamma,80
delta,70
epsilon,60
zeta,20
eta,10
theta,5
";

/// Prototype task 2 (comparing columns): wide five-column table on a new draft
/// chart. Picking "One line for each column" adds a dashed pending step on the
/// spine, leaves every file in the Protocol folder untouched before Save,
/// removes both step and chart edit on one Step back, and on Save records the
/// `unpivot-table` step then the chart reading it by name.
#[test]
fn comparing_columns_on_a_new_chart_adds_waiting_step_steps_back_and_saves() {
    let mut win = saved_protocol_with_csv("step_unpivot_draft", "wide", WIDE_CSV, &[]);
    let dir = folder(&win);

    // Open a new draft chart and pick a chart cell over `wide`.
    win.press("cmd-alt-n");
    win.settle();
    let cells = win.app.four_square_specs().expect("four-square specs");
    let cell = cells
        .iter()
        .position(|s| s.as_deref().is_some_and(|t| !t.contains("vconcat:")))
        .expect("a chart suggestion cell");
    let ctx = win.ctx.clone();
    assert!(win.app.pick_suggestion(&ctx, cell));
    win.settle();
    let draft_name = win.app.draft().expect("picked draft").name.clone();

    // Ensure x is `day` and y is `north` so `unpivot-columns` applies cleanly.
    let profiles = win
        .app
        .protocol_model()
        .source()
        .expect("source")
        .profiles
        .clone();
    let _ = win.app.chart_doc_mut().keep_shelf_column(
        0,
        brightfield_workbench::channel::ShelfChannel::X,
        "day",
        &profiles,
    );
    let _ = win.app.chart_doc_mut().keep_shelf_column(
        0,
        brightfield_workbench::channel::ShelfChannel::Y,
        "north",
        &profiles,
    );
    win.settle();

    let before_pick = folder_snapshot(&dir);

    // Open Change section, verify "Adds a step: unpivot columns" note, and pick
    // "One line for each column" by pointer.
    search_change(&mut win, "unpivot");
    assert!(
        win.drawn
            .iter()
            .any(|(_, text)| text.contains("Adds a step: unpivot columns")),
        "missing step note in Change section"
    );
    let row_pos = change_row(&win, "unpivot-columns");
    win.click(row_pos);
    win.settle();
    win.press("escape");
    win.settle();

    // Chart now reads `wide_unpivoted` as a multi-line chart with `stroke: series`.
    assert_eq!(hero_source(&win).as_deref(), Some("wide_unpivoted"));
    let marks = hero_marks(&win);
    assert_eq!(marks[0].kind.wire_name(), "lineY");
    assert!(marks[0].options.contains_key("stroke"));

    // Dashed pending step row appears on the spine before Save.
    assert_eq!(
        pending_spine_step_rows(&mut win, "unpivot columns"),
        1,
        "waiting unpivot step must draw dashed on the spine"
    );

    // Protocol folder is byte-for-byte identical before Save.
    assert_eq!(
        folder_snapshot(&dir),
        before_pick,
        "picking a step-backed outcome must write nothing into the Protocol folder before Save"
    );

    // One Step back removes BOTH the dashed spine row and the chart change.
    win.press("cmd-alt-z");
    win.settle();
    assert_eq!(
        pending_spine_step_rows(&mut win, "unpivot columns"),
        0,
        "one Step back must remove the dashed step row"
    );
    assert_eq!(
        hero_source(&win).as_deref(),
        Some("wide"),
        "one Step back must restore the chart's source"
    );
    assert_eq!(folder_snapshot(&dir), before_pick);

    // Pick again via keyboard and Save with ⌘S.
    search_change(&mut win, "one line for each column");
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("wide_unpivoted"));
    assert_eq!(pending_spine_step_rows(&mut win, "unpivot columns"), 1);

    win.press("cmd-s");
    win.settle();
    assert!(
        !win.app.has_unsaved_work(),
        "Save left unsaved work: {}",
        win.said()
    );
    assert_eq!(pending_spine_step_rows(&mut win, "unpivot columns"), 0);

    let recorded = manifest_steps(&dir);
    assert!(
        recorded.iter().any(|s| s == "wide_unpivoted"),
        "Save did not record wide_unpivoted in arcform.yaml: {recorded:?}"
    );
    let chart_file = dir.join("charts").join(format!("{draft_name}.yaml"));
    let chart_text = std::fs::read_to_string(&chart_file)
        .unwrap_or_else(|e| panic!("{} missing ({e}): {}", chart_file.display(), win.said()));
    assert!(
        chart_text.contains("from: wide_unpivoted"),
        "saved chart does not read wide_unpivoted:\n{chart_text}"
    );
    assert!(
        !chart_text.contains("file:"),
        "saved chart leaked temp preview path:\n{chart_text}"
    );
    assert!(
        !win.app.chart_doc().composed.plots.is_empty(),
        "saved chart should still draw immediately after Save"
    );
}

/// Prototype task 8 (closed days) on a saved chart opened again: both "Clear
/// zeros" (`derive-column`) and "Leave zeros out" (`filter-rows`) leave the
/// Protocol folder untouched before Save, show a dashed spine row, step back
/// in one move, and Save writes the step then updates the saved chart file.
#[test]
fn closed_days_on_a_saved_chart_clears_and_filters_zeros_and_saves() {
    let saved_line = "\
plot:
  - mark: lineY
    data: { from: daily }
    x: day
    y: sales
width: 480
height: 300
";
    let mut win = saved_protocol_with_csv(
        "step_closed_days",
        "daily",
        CLOSED_DAYS_CSV,
        &[("charts/sales_trend.yaml", saved_line)],
    );
    let dir = folder(&win);

    // Open the saved chart from the spine.
    win.expand_spine();
    let chart_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "sales_trend")
        .expect("saved chart sales_trend in spine")
        .rect;
    win.click(chart_row.center());
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily"));

    let before_pick = folder_snapshot(&dir);

    // 1. Pick "Leave zeros out" (`filter-rows`), verify dashed row & unchanged
    //    folder, then Step back in one move.
    search_change(&mut win, "leave zeros out");
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily_no_zeros"));
    assert_eq!(pending_spine_step_rows(&mut win, "leave zeros out"), 1);
    assert_eq!(
        folder_snapshot(&dir),
        before_pick,
        "leave zeros out wrote to the Protocol folder before Save"
    );

    win.press("cmd-alt-z");
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily"));
    assert_eq!(pending_spine_step_rows(&mut win, "leave zeros out"), 0);
    assert_eq!(folder_snapshot(&dir), before_pick);

    // 2. Pick "Clear zeros" (`derive-column` NULLIF), verify dashed row &
    //    unchanged folder, then Save with ⌘S.
    search_change(&mut win, "clear zeros");
    let pos = change_row(&win, "clear-zeros");
    win.click(pos);
    win.settle();
    win.press("escape");
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily_clear_zeros"));
    assert_eq!(pending_spine_step_rows(&mut win, "clear zeros"), 1);
    assert_eq!(
        folder_snapshot(&dir),
        before_pick,
        "clear zeros wrote to the Protocol folder before Save"
    );

    win.press("cmd-s");
    win.settle();
    assert!(
        !win.app.has_unsaved_work(),
        "Save left unsaved work: {}",
        win.said()
    );
    assert_eq!(pending_spine_step_rows(&mut win, "clear zeros"), 0);
    let recorded = manifest_steps(&dir);
    assert!(
        recorded.iter().any(|s| s == "daily_clear_zeros"),
        "Save did not record daily_clear_zeros: {recorded:?}"
    );
    let chart_text =
        std::fs::read_to_string(dir.join("charts/sales_trend.yaml")).expect("read saved chart");
    assert!(
        chart_text.contains("from: daily_clear_zeros"),
        "saved chart was not updated to read daily_clear_zeros:\n{chart_text}"
    );
    assert!(
        chart_text.contains("sales_without_zeros"),
        "saved chart was not updated to read sales_without_zeros:\n{chart_text}"
    );
    assert!(
        !chart_text.contains("file:"),
        "saved chart leaked temp file:\n{chart_text}"
    );
}

/// "Top five and the rest as Other" on a saved bar chart with 8 categories:
/// adds a waiting step, leaves the folder untouched before Save, steps back in
/// one move, and saves cleanly.
#[test]
fn top_five_and_other_adds_waiting_step_and_saves() {
    let bars = "\
plot:
  - mark: barY
    data: { from: cats }
    x: category
    y: { sum: amount }
width: 480
height: 300
";
    let mut win = saved_protocol_with_csv(
        "step_top_five",
        "cats",
        EIGHT_CATS_CSV,
        &[("charts/by_cat.yaml", bars)],
    );
    let dir = folder(&win);

    win.expand_spine();
    let chart_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "by_cat")
        .expect("by_cat in spine")
        .rect;
    win.click(chart_row.center());
    win.settle();

    let before_pick = folder_snapshot(&dir);

    search_change(&mut win, "top five");
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();

    assert_eq!(hero_source(&win).as_deref(), Some("cats_top_five"));
    assert_eq!(pending_spine_step_rows(&mut win, "top five and Other"), 1);
    assert_eq!(folder_snapshot(&dir), before_pick);

    win.press("cmd-s");
    win.settle();
    assert!(
        manifest_steps(&dir).iter().any(|s| s == "cats_top_five"),
        "cats_top_five not recorded"
    );
    let chart_text = std::fs::read_to_string(dir.join("charts/by_cat.yaml")).expect("saved chart");
    assert!(chart_text.contains("from: cats_top_five"), "{chart_text}");
    assert!(chart_text.contains("category_top_5"), "{chart_text}");
}

/// A waiting step that no chart reads is not listed on the spine (and is kept
/// in Versions when closed without saving).
#[test]
fn unused_waiting_step_leaves_spine_and_close_keeps_step_in_versions() {
    let history_root = scenes::scratch().join(format!("step-versions-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&history_root);

    let saved_line = "\
plot:
  - mark: lineY
    data: { from: daily }
    x: day
    y: sales
width: 480
height: 300
";
    let mut win = saved_protocol_with_csv(
        "step_unused_and_versions",
        "daily",
        CLOSED_DAYS_CSV,
        &[("charts/trend.yaml", saved_line)],
    );
    win.app
        .set_history(Some(HistoryStore::At(history_root.clone())));
    win.settle();
    let dir = folder(&win);
    let chart_file = dir.join("charts/trend.yaml");

    // Open `trend`, make a saved version first so Versions has a baseline.
    win.expand_spine();
    let chart_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "trend")
        .expect("trend in spine")
        .rect;
    win.click(chart_row.center());
    win.settle();

    // Save one tweak first so Versions holds a recorded version of `trend` we
    // can step back to, proving an unused waiting step leaves the spine and
    // returns when Step back restores the chart reading it.
    search_change(&mut win, "hide y grid lines");
    assert!(
        win.app
            .change_section()
            .and_then(|c| c.outcome("y-grid"))
            .is_some(),
        "y-grid outcome must match"
    );
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();
    assert!(win.app.has_unsaved_work(), "y-grid tweak must mark unsaved");
    win.press("cmd-s");
    win.settle();

    // Pick "Clear zeros" -> waiting step on spine + in ChartDoc::pending_steps.
    search_change(&mut win, "clear zeros");
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();
    assert_eq!(pending_spine_step_rows(&mut win, "clear zeros"), 1);

    // Step back to the earlier saved version in Versions (which reads `daily`,
    // not `daily_clear_zeros`): the unused waiting step leaves the spine!
    let store = HistoryStore::At(history_root.clone());
    win.app.chart_doc_mut().versions_mut().sync(
        Some(brightfield_shell::versions::Source {
            store: store.clone(),
            file: chart_file.clone(),
            older: None,
            dir: dir.clone(),
        }),
        true,
        &|_| String::new(),
        &[],
        None,
        Vec::new,
    );
    assert!(win.app.chart_doc_mut().move_version_cursor(true));
    assert!(win.app.chart_doc_mut().step_back_to_cursor());
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily"));
    assert_eq!(
        pending_spine_step_rows(&mut win, "clear zeros"),
        0,
        "a waiting step that no chart reads must leave the spine"
    );
    assert!(
        win.app.chart_doc().active_waiting_steps().is_empty(),
        "an unused waiting step must not be active"
    );

    // One Step back undoes the version step-back, restoring the chart reading
    // `daily_clear_zeros` and returning the waiting step to the spine!
    win.press("cmd-alt-z");
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily_clear_zeros"));
    assert_eq!(
        pending_spine_step_rows(&mut win, "clear zeros"),
        1,
        "Step back restoring the chart must return its waiting step to the spine"
    );

    let pending = win.app.chart_doc().pending_steps();
    assert!(
        pending
            .iter()
            .any(|p| p.words.contains("daily_clear_zeros") && p.sql.contains("NULLIF")),
        "ChartDoc::pending_steps must carry the waiting step for Versions: {pending:?}"
    );

    // Close without saving (Home -> CloseWithoutSaving) records the waiting
    // step in Versions history and leaves the Protocol's manifest, models and
    // charts untouched (only `protocol-versions.jsonl` appends the unsaved entry).
    let mut before_close = folder_snapshot(&dir);
    before_close.remove(Path::new("protocol-versions.jsonl"));
    let ctx = win.ctx.clone();
    win.app.leave(&ctx, Leaving::Home);
    win.settle();
    win.app.answer_close_question(
        &ctx,
        brightfield_shell::overlays::CloseAnswer::CloseWithoutSaving,
    );
    win.settle();
    let mut after_close = folder_snapshot(&dir);
    after_close.remove(Path::new("protocol-versions.jsonl"));
    assert_eq!(after_close, before_close);

    let history = LocalHistory::at_root(history_root);
    let entries = history
        .entries_for_file(&chart_file)
        .expect("read Versions history");
    let unsaved = entries
        .iter()
        .find(|e| e.kind == HistoryKind::Unsaved)
        .expect("unsaved version recorded on close");
    let body = store
        .read_version(&chart_file, &unsaved.id)
        .expect("read unsaved version text");
    assert!(
        body.contains("daily_clear_zeros") && body.contains("NULLIF"),
        "unsaved version in Versions did not keep the waiting step:\n{body}"
    );
}

/// On a read-only Protocol, chart-only outcomes still preview and keep while
/// step-backed outcomes are greyed with the existing read-only refusal reason
/// and cannot be previewed or kept.
#[cfg(unix)]
#[test]
fn read_only_protocol_greys_step_outcomes_while_chart_outcomes_still_work() {
    use std::os::unix::fs::PermissionsExt;

    let saved_line = "\
plot:
  - mark: lineY
    data: { from: daily }
    x: day
    y: sales
width: 480
height: 300
";
    let mut win = saved_protocol_with_csv(
        "step_readonly",
        "daily",
        CLOSED_DAYS_CSV,
        &[("charts/trend.yaml", saved_line)],
    );
    let dir = folder(&win);
    let manifest = dir.join("arcform.yaml");

    // Open `trend` from the spine.
    win.expand_spine();
    let chart_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "trend")
        .expect("trend in spine")
        .rect;
    win.click(chart_row.center());
    win.settle();

    // Mark `arcform.yaml` read-only and guarantee permissions are restored on
    // drop so scratch cleanup always succeeds.
    struct RestorePerms(PathBuf);
    impl Drop for RestorePerms {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o644));
        }
    }
    std::fs::set_permissions(&manifest, std::fs::Permissions::from_mode(0o444))
        .expect("chmod 0444");
    let _guard = RestorePerms(manifest);

    let was = hero_source(&win);
    let before = folder_snapshot(&dir);

    // Step-backed outcome is listed but greyed with the read-only reason, and
    // Enter does nothing.
    search_change(&mut win, "clear zeros");
    let change = win.app.change_section().expect("Change section open");
    let clear = change.outcome("clear-zeros").expect("clear-zeros listed");
    let reason = change
        .outcome_refused(clear)
        .expect("step outcome must be refused on a read-only Protocol");
    assert!(
        reason.contains("read-only"),
        "expected read-only refusal reason, got {reason:?}"
    );
    win.press("enter");
    win.settle();
    assert_eq!(
        hero_source(&win),
        was,
        "refused step outcome must not apply on Enter"
    );
    assert!(win.app.chart_doc().waiting_steps().is_empty());
    assert_eq!(folder_snapshot(&dir), before);

    // Chart-only outcome still previews and keeps normally.
    search_change(&mut win, "hide y grid lines");
    assert!(
        win.app
            .change_section()
            .and_then(|c| c.outcome("y-grid"))
            .is_some(),
        "y-grid outcome must match"
    );
    win.press("enter");
    win.settle();
    assert!(
        win.app.has_unsaved_work(),
        "chart-only outcome must still keep on a read-only Protocol"
    );
    assert_eq!(folder_snapshot(&dir), before);
}

/// On an untrusted Protocol, outcomes that only change the chart still preview
/// and keep, while outcomes that would add a step are greyed with the existing
/// trust refusal reason.
#[test]
fn untrusted_protocol_greys_step_outcomes_while_chart_outcomes_still_work() {
    let saved_line = "\
plot:
  - mark: lineY
    data: { from: daily }
    x: day
    y: sales
width: 480
height: 300
";
    let mut win = saved_protocol_with_csv(
        "step_untrusted",
        "daily",
        CLOSED_DAYS_CSV,
        &[("charts/trend.yaml", saved_line)],
    );
    let dir = folder(&win);

    // Open `trend` from the spine, then revoke trust for the open Protocol.
    win.expand_spine();
    let chart_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "trend")
        .expect("trend in spine")
        .rect;
    win.click(chart_row.center());
    win.settle();

    assert!(
        brightfield_shell::trust::Store::current()
            .revoke_protocol(&dir)
            .expect("revoke trust"),
        "expected Protocol trust to be revoked"
    );
    win.settle();

    let was = hero_source(&win);
    let before = folder_snapshot(&dir);

    // Step-backed outcome is listed, greyed with the trust refusal reason, and
    // Enter does nothing.
    search_change(&mut win, "clear zeros");
    let change = win.app.change_section().expect("Change section open");
    let clear = change.outcome("clear-zeros").expect("clear-zeros listed");
    let reason = change
        .outcome_refused(clear)
        .expect("step outcome must be refused on an untrusted Protocol");
    assert!(
        reason.contains("Trust this Protocol"),
        "expected trust refusal reason, got {reason:?}"
    );
    win.press("enter");
    win.settle();
    assert_eq!(hero_source(&win), was);
    assert!(win.app.chart_doc().waiting_steps().is_empty());
    assert_eq!(folder_snapshot(&dir), before);

    // Chart-only outcome still previews and keeps normally.
    search_change(&mut win, "hide y grid lines");
    assert!(
        win.app
            .change_section()
            .and_then(|c| c.outcome("y-grid"))
            .is_some(),
        "y-grid outcome must match"
    );
    win.press("enter");
    win.settle();
    assert!(
        win.app.has_unsaved_work(),
        "chart-only outcome must still keep on an untrusted Protocol"
    );
    assert_eq!(folder_snapshot(&dir), before);
}

/// The country map's steps draw dashed on the spine until Save, and one Step
/// back removes the draft and takes those steps back.
#[test]
fn country_maps_steps_draw_dashed_on_the_spine_until_save_and_step_back_removes_them() {
    let mut win = scenes::data_file_of("step_map_dashed", "orders_by_country.csv");
    win.press("cmd-alt-n");
    win.settle();
    let cells = win.app.four_square_cells().expect("four-square");
    let at = cells
        .iter()
        .position(|s| s.starts_with("Fills each country by its rows"))
        .expect("choropleth cell");
    let ctx = win.ctx.clone();
    assert!(win.app.pick_suggestion(&ctx, at));
    win.settle();

    let table = win
        .app
        .protocol_model()
        .table_label()
        .expect("table label")
        .to_string();
    let join = format!("{table}_countries");
    let dir = folder(&win);

    // Before Save, both `countries` and `<table_name>_countries` appear as
    // dashed pending step rows on the List spine (and pending marks on Thin).
    assert_eq!(
        pending_spine_step_rows(&mut win, "countries"),
        1,
        "countries must draw dashed on the spine before Save"
    );
    assert_eq!(
        pending_spine_step_rows(&mut win, &join),
        1,
        "{join} must draw dashed on the spine before Save"
    );

    // Switch to Thin width and verify pending dashed marks exist.
    for _ in 0..3 {
        if win.app.spine_width() == SpineWidth::Thin {
            break;
        }
        win.press("cmd-shift-b");
    }
    assert_eq!(win.app.spine_width(), SpineWidth::Thin);
    assert!(
        win.app
            .thin_marks()
            .iter()
            .any(|m| m.kind == ThinMarkKind::Pending && m.tooltip.contains(&join)),
        "Thin spine must carry a pending mark for {join}"
    );

    // One Step back removes the draft, clears the dashed rows, and takes the
    // country map's steps back from `arcform.yaml`.
    win.press("cmd-alt-z");
    win.settle();
    assert!(
        win.app.draft().is_none(),
        "Step back did not drop the draft"
    );
    assert_eq!(pending_spine_step_rows(&mut win, &join), 0);
    assert!(
        !manifest_steps(&dir)
            .iter()
            .any(|s| s == &join || s == "countries"),
        "Step back left country map steps in arcform.yaml"
    );
}

/// A saved chart reading a chart-local SQL query (such as `<table>_derived`)
/// offers chart-only outcomes and does not offer step-backed outcomes that
/// `arc operation record --on` would refuse on Save.
#[test]
fn chart_reading_local_derived_query_offers_no_step_outcomes() {
    let derived_chart = "\
data:
  daily_derived: \"SELECT day, sales FROM daily\"
plot:
  - mark: lineY
    data: { from: daily_derived }
    x: day
    y: sales
width: 480
height: 300
";
    let mut win = saved_protocol_with_csv(
        "step_derived_query",
        "daily",
        CLOSED_DAYS_CSV,
        &[("charts/derived.yaml", derived_chart)],
    );
    win.expand_spine();
    let chart_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "derived")
        .expect("derived chart in spine")
        .rect;
    win.click(chart_row.center());
    win.settle();

    // Chart-only outcome is still offered.
    search_change(&mut win, "hide y grid lines");
    assert!(
        win.app
            .change_section()
            .and_then(|c| c.outcome("y-grid"))
            .is_some(),
        "chart-only outcomes must remain available on a derived-query chart"
    );

    // Step-backed outcomes must not be offered on the chart-local SQL query.
    search_change(&mut win, "clear zeros");
    assert!(
        win.app
            .change_section()
            .and_then(|c| c.outcome("clear-zeros"))
            .is_none(),
        "clear-zeros must not be offered over a chart-local derived query"
    );
    search_change(&mut win, "leave zeros out");
    assert!(
        win.app
            .change_section()
            .and_then(|c| c.outcome("leave-zeros-out"))
            .is_none(),
        "leave-zeros-out must not be offered over a chart-local derived query"
    );
}

/// Recording a waiting step without saving the chart (as Run does via
/// `record_pending`) removes the dashed waiting step from the spine while
/// keeping an undoable chart move in lockstep with `shelf_undo`, so Step back
/// reverts the chart edits and then any earlier tweak without removing the
/// saved Protocol step.
#[test]
fn step_back_still_undoes_chart_edits_after_run_records_waiting_step() {
    let saved_line = "\
plot:
  - mark: lineY
    data: { from: daily }
    x: day
    y: sales
width: 480
height: 300
";
    let mut win = saved_protocol_with_csv(
        "step_run_then_step_back",
        "daily",
        CLOSED_DAYS_CSV,
        &[("charts/trend.yaml", saved_line)],
    );
    let dir = folder(&win);
    win.expand_spine();
    let chart_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "trend")
        .expect("trend in spine")
        .rect;
    win.click(chart_row.center());
    win.settle();

    // 1. Apply an earlier chart-only tweak (`hide y grid lines`).
    search_change(&mut win, "hide y grid lines");
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();
    let after_tweak = win.app.chart_doc().live_spec().expect("live").clone();
    assert_eq!(hero_source(&win).as_deref(), Some("daily"));

    // 2. Keep a step-backed outcome (`clear zeros`).
    search_change(&mut win, "clear zeros");
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily_clear_zeros"));
    assert_eq!(pending_spine_step_rows(&mut win, "clear zeros"), 1);

    // 3. Record the waiting step without saving the chart (as Run does).
    let recorded = win.app.record_pending().expect("record_pending succeeds");
    assert!(
        recorded.iter().any(|s| s == "daily_clear_zeros"),
        "expected daily_clear_zeros recorded: {recorded:?}"
    );
    win.settle();
    assert!(
        manifest_steps(&dir)
            .iter()
            .any(|s| s == "daily_clear_zeros"),
        "step must be recorded in arcform.yaml"
    );
    assert_eq!(
        pending_spine_step_rows(&mut win, "clear zeros"),
        0,
        "recorded step must leave the dashed pending spine row"
    );
    assert!(
        !win.app.chart_doc().exploratory_moves().is_empty(),
        "unsaved chart edits must remain step-backable after recording the step"
    );

    // 4. First Step back reverts the chart from `daily_clear_zeros` to `daily`
    //    (keeping the earlier tweak and leaving the saved step in arcform.yaml).
    win.press("cmd-alt-z");
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily"));
    assert!(
        manifest_steps(&dir)
            .iter()
            .any(|s| s == "daily_clear_zeros"),
        "Step back must never remove an already-saved Protocol step"
    );
    assert!(
        !win.app.chart_doc().exploratory_moves().is_empty(),
        "earlier chart tweak must still be step-backable"
    );

    // 5. Second Step back reverts the earlier y-grid tweak as well.
    win.press("cmd-alt-z");
    win.settle();
    assert_ne!(
        win.app.chart_doc().live_spec().expect("live"),
        &after_tweak,
        "second Step back must undo the earlier y-grid tweak"
    );
    assert!(win.app.chart_doc().exploratory_moves().is_empty());

    // 6. Shelf undo (`u`) after recording a waiting step also removes the
    //    demoted `ChartTweak` move so `exploratory_moves()` stays empty.
    search_change(&mut win, "leave zeros out");
    win.press("enter");
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily_no_zeros"));
    let _ = win.app.record_pending().expect("record_pending succeeds");
    win.settle();
    assert!(win.app.chart_doc_mut().undo_shelf_edit().is_some());
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily"));
    assert!(
        win.app.chart_doc().exploratory_moves().is_empty(),
        "shelf undo after record_pending must clear the demoted ChartTweak move"
    );
}

/// `run_in_full` refuses when a waiting chart step is held (just like other
/// unrecorded Protocol work), rather than running without it.
#[test]
fn run_in_full_refuses_when_waiting_chart_step_is_held() {
    let saved_line = "\
plot:
  - mark: lineY
    data: { from: daily }
    x: day
    y: sales
width: 480
height: 300
";
    let mut win = saved_protocol_with_csv(
        "step_run_in_full_refuses",
        "daily",
        CLOSED_DAYS_CSV,
        &[("charts/trend.yaml", saved_line)],
    );
    win.expand_spine();
    let chart_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "trend")
        .expect("trend in spine")
        .rect;
    win.click(chart_row.center());
    win.settle();

    search_change(&mut win, "clear zeros");
    win.press("enter");
    win.settle();
    assert!(win.app.chart_doc().has_pending_protocol_work());

    let ctx = win.ctx.clone();
    assert!(
        !win.app.run_in_full(&ctx),
        "run_in_full must refuse while a waiting chart step is unrecorded"
    );
}

/// Picking "One line for each column" while a grid filter names one of the
/// unpivoted measure columns (`north > 12`) skips the incompatible grid clause
/// so the unpivoted chart still draws cleanly with no fault, while a grid
/// filter on a kept column (`day`) still applies.
#[test]
fn unpivot_under_grid_filter_skips_dropped_column_clause() {
    let mut win = saved_protocol_with_csv("step_unpivot_grid_filter", "wide", WIDE_CSV, &[]);
    win.press("cmd-alt-n");
    win.settle();
    let cells = win.app.four_square_specs().expect("four-square specs");
    let cell = cells
        .iter()
        .position(|s| s.as_deref().is_some_and(|t| !t.contains("vconcat:")))
        .expect("a chart suggestion cell");
    let ctx = win.ctx.clone();
    assert!(win.app.pick_suggestion(&ctx, cell));
    win.settle();
    let profiles = win
        .app
        .protocol_model()
        .source()
        .expect("source")
        .profiles
        .clone();
    let _ = win.app.chart_doc_mut().keep_shelf_column(
        0,
        brightfield_workbench::channel::ShelfChannel::X,
        "day",
        &profiles,
    );
    let _ = win.app.chart_doc_mut().keep_shelf_column(
        0,
        brightfield_workbench::channel::ShelfChannel::Y,
        "north",
        &profiles,
    );
    win.settle();

    // Apply a grid filter on `north` (a measure column that unpivot drops).
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("north > 12".to_string()),
            order: None,
        });
    win.settle();

    // Preview and keep "One line for each column": must succeed with no fault.
    search_change(&mut win, "one line for each column");
    assert!(
        win.app
            .change_section()
            .and_then(|c| c.outcome("unpivot-columns"))
            .is_some(),
        "unpivot-columns must be offered"
    );
    win.press("enter");
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("wide_unpivoted"));
    assert!(
        win.app.chart_doc().chart_fault().is_none(),
        "unpivoted chart must draw cleanly without failing on dropped column grid filter: {:?}",
        win.app.chart_doc().chart_fault()
    );

    // Non-ASCII measure column (`größe`) + function call sharing a measure
    // column name (`year(day) = 2026` beside column `year`).
    let unicode_csv = "day,größe,year\n2026-01-01,10,5\n2026-01-02,20,8\n2025-12-31,15,7\n";
    let mut win2 = saved_protocol_with_csv("step_unpivot_unicode", "metrics", unicode_csv, &[]);
    win2.press("cmd-alt-n");
    win2.settle();
    let cells2 = win2.app.four_square_specs().expect("four-square specs");
    let cell2 = cells2
        .iter()
        .position(|s| s.as_deref().is_some_and(|t| !t.contains("vconcat:")))
        .expect("a chart suggestion cell");
    let ctx2 = win2.ctx.clone();
    assert!(win2.app.pick_suggestion(&ctx2, cell2));
    win2.settle();
    let profiles2 = win2
        .app
        .protocol_model()
        .source()
        .expect("source")
        .profiles
        .clone();
    let _ = win2.app.chart_doc_mut().keep_shelf_column(
        0,
        brightfield_workbench::channel::ShelfChannel::X,
        "day",
        &profiles2,
    );
    let _ = win2.app.chart_doc_mut().keep_shelf_column(
        0,
        brightfield_workbench::channel::ShelfChannel::Y,
        "größe",
        &profiles2,
    );
    win2.settle();
    win2.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("\"größe\" > 12".to_string()),
            order: None,
        });
    win2.settle();
    search_change(&mut win2, "one line for each column");
    win2.press("enter");
    win2.settle();
    assert_eq!(hero_source(&win2).as_deref(), Some("metrics_unpivoted"));
    assert!(
        win2.app.chart_doc().chart_fault().is_none(),
        "non-ASCII dropped column filter must be skipped cleanly: {:?}",
        win2.app.chart_doc().chart_fault()
    );
    // Function call `year(day) = 2026` references kept column `day` (not the
    // dropped measure column `year`), so it must still apply cleanly.
    win2.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("year(day) = 2026".to_string()),
            order: None,
        });
    win2.settle();
    assert!(
        win2.app.chart_doc().chart_fault().is_none(),
        "year(day) = 2026 filter must apply cleanly without mistaking function year() for dropped column year: {:?}",
        win2.app.chart_doc().chart_fault()
    );
}

/// Saving a step-backed chart keeps its new step table bound in `drawn_over`
/// so Versions can draw and step back to saved versions reading that step, and
/// landing a subsequent Run refreshes the chart cleanly without deleting files
/// out from under an open session.
#[test]
fn saved_step_chart_draws_after_run_and_supports_versions_step_back() {
    let saved_line = "\
plot:
  - mark: lineY
    data: { from: daily }
    x: day
    y: sales
width: 480
height: 300
";
    let history_root =
        scenes::scratch().join(format!("step-after-run-hist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&history_root);
    let mut win = saved_protocol_with_csv(
        "step_saved_after_run",
        "daily",
        CLOSED_DAYS_CSV,
        &[("charts/trend.yaml", saved_line)],
    );
    win.app
        .set_history(Some(HistoryStore::At(history_root.clone())));
    win.settle();
    let dir = folder(&win);
    let chart_file = dir.join("charts/trend.yaml");

    win.expand_spine();
    let chart_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "trend")
        .expect("trend in spine")
        .rect;
    win.click(chart_row.center());
    win.settle();

    // 1. Keep Clear zeros, Save; then hide y grid lines, Save again.
    search_change(&mut win, "clear zeros");
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();
    win.press("cmd-s");
    win.settle();

    search_change(&mut win, "hide y grid lines");
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();
    win.press("cmd-s");
    win.settle();

    // 2. Step back to the earlier saved version in Versions (which reads
    //    `daily_clear_zeros` with no `file:` entry): must draw cleanly!
    let store = HistoryStore::At(history_root);
    win.app.chart_doc_mut().versions_mut().sync(
        Some(brightfield_shell::versions::Source {
            store,
            file: chart_file,
            older: None,
            dir: dir.clone(),
        }),
        true,
        &|_| String::new(),
        &[],
        None,
        Vec::new,
    );
    assert!(win.app.chart_doc_mut().move_version_cursor(true));
    assert!(
        win.app.chart_doc_mut().step_back_to_cursor(),
        "stepping back to a saved version reading daily_clear_zeros must succeed"
    );
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily_clear_zeros"));
    assert!(
        win.app.chart_doc().chart_fault().is_none(),
        "saved version reading daily_clear_zeros must draw with no fault: {:?}",
        win.app.chart_doc().chart_fault()
    );

    // Save the stepped-back chart, then Run the Protocol to completion.
    win.press("cmd-s");
    win.settle();
    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "run_protocol must start");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while win.app.run_in_progress() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
        win.settle();
    }
    assert!(!win.app.run_in_progress(), "run did not finish in time");
    win.settle();

    // 3. After Run lands, the chart must still draw and accept edits with no
    //    missing-file fault!
    search_change(&mut win, "hide y grid lines");
    win.press("enter");
    win.settle();
    assert!(
        win.app.chart_doc().chart_fault().is_none(),
        "chart must continue drawing and accepting edits after Run lands: {:?}",
        win.app.chart_doc().chart_fault()
    );
}

/// A window whose saved chart reads a step that has not run yet.
fn chart_over_a_step_not_run(stem: &str) -> Window {
    let line = "\
params:
  brush: { select: crossfilter }
plot:
  - mark: lineY
    data: { from: daily, filterBy: $brush }
    x: day
    y: sales
width: 480
height: 300
";
    let mut win = saved_protocol_with_csv(
        stem,
        "daily",
        CLOSED_DAYS_CSV,
        &[("charts/trend.yaml", line)],
    );
    win.expand_spine();
    let chart_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "trend")
        .expect("trend in spine")
        .rect;
    win.click(chart_row.center());
    win.settle();
    search_change(&mut win, "clear zeros");
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();
    win.press("cmd-s");
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily_clear_zeros"));
    win
}

fn run_to_the_end(win: &mut Window) {
    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "run_protocol must start");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while win.app.run_in_progress() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
        win.settle();
    }
    assert!(!win.app.run_in_progress(), "run did not finish in time");
    win.settle();
}

/// The first run of the step a chart reads draws the chart from the step's own table, and the
/// column explorer's filter goes over it.
#[test]
fn the_first_run_of_a_charts_step_keeps_the_column_explorers_filter() {
    let mut win = chart_over_a_step_not_run("step_run_keeps_filter");
    assert!(
        win.app
            .chart_doc_mut()
            .toggle_explorer_value("day", Some("2026-01-02".to_string())),
        "{}",
        win.said()
    );
    win.settle();
    let filter = win.app.chart_doc().explorer_filter().clone();
    run_to_the_end(&mut win);
    assert_eq!(
        win.app.chart_doc().explorer_filter(),
        &filter,
        "{}",
        win.said()
    );
}

/// Rows selected on the chart stay selected, as the banner says.
#[test]
fn the_first_run_of_a_charts_step_keeps_the_rows_selected_on_it() {
    use brightfield_engine::{coordinator::Interaction, SqlPredicate};
    let mut win = chart_over_a_step_not_run("step_run_keeps_selection");
    let live = win.app.chart_doc().live_dashboard().expect("a live page");
    let name = live.rows_selection().expect("the rows' selection");
    assert!(win
        .app
        .chart_doc_mut()
        .apply_interaction(Interaction::Select {
            name: name.clone(),
            contributor: brightfield_spec::analysis::ComponentPath("root/a-chart".to_string()),
            predicate: SqlPredicate::Expr("sales > 0".to_string()),
        }));
    win.settle();
    let selected = |win: &Window| {
        let live = win.app.chart_doc().live_dashboard().expect("a live page");
        live.rows_selection_sql(&[])
    };
    let before = selected(&win);
    assert!(before.is_some(), "{}", win.said());
    run_to_the_end(&mut win);
    let said = win.said();
    assert!(said.contains("a selection made on a chart"), "{said}");
    assert_eq!(selected(&win), before, "{said}");
}

/// Saving a stashed chart behind a new draft (when YAML text was saved behind
/// the draft) records the stashed chart's active waiting step into
/// `arcform.yaml` rather than writing a chart reading an unrecorded step.
#[test]
fn saving_stashed_chart_behind_draft_records_its_waiting_step() {
    let dir = scenes::scratch().join(format!("step-stashed-behind-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let csv_path = dir.join("daily.csv");
    std::fs::write(&csv_path, CLOSED_DAYS_CSV).expect("write csv");

    // Open as an unsaved data file (no `dashboards/daily.yaml` saved yet so
    // `text_saved_behind_draft()` fires when the YAML editor saves behind a draft).
    let boot = brightfield_shell::window::Boot::data_file(csv_path.to_str().expect("utf-8"))
        .expect("open csv");
    let mut win = Window::open_with_runner(
        boot,
        Some(brightfield_shell::run::Runner::at(env!(
            "CARGO_BIN_EXE_brightfield-shell"
        ))),
    );
    win.press("cmd-alt-c");
    win.settle();

    // Put `day` on X and `sales` on Y on the generated dashboard hero so
    // "Leave zeros out" is offered, then keep it -> adds waiting step `daily_no_zeros`.
    let profiles = win
        .app
        .protocol_model()
        .source()
        .expect("source")
        .profiles
        .clone();
    let _ = win.app.chart_doc_mut().keep_shelf_column(
        0,
        brightfield_workbench::channel::ShelfChannel::X,
        "day",
        &profiles,
    );
    let _ = win.app.chart_doc_mut().keep_shelf_column(
        0,
        brightfield_workbench::channel::ShelfChannel::Y,
        "sales",
        &profiles,
    );
    win.settle();

    search_change(&mut win, "leave zeros out");
    assert!(
        win.app
            .change_section()
            .and_then(|c| c.outcome("leave-zeros-out"))
            .is_some(),
        "leave-zeros-out must be offered on the generated dashboard"
    );
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily_no_zeros"));

    // Open the YAML editor on the generated dashboard's file before opening
    // New chart so the editor stays on the stashed dashboard's temp file.
    crate::support::harness::open_console_tab(
        &mut win,
        crate::support::harness::ConsoleTab::Editor,
        |w| &w.app,
        |w, e| w.run(vec![e]),
    );
    assert!(win.app.focus_pane(brightfield_workbench::PaneKey::new(
        brightfield_shell::editor::EDITOR
    )));
    win.settle();

    // Open New chart (stashes the generated dashboard + its waiting step behind the draft).
    win.press("cmd-alt-n");
    win.settle();

    // Click into the YAML editor on the stashed dashboard's temp file, type a
    // comment, and run `save-spec` so `text_saved_behind_draft()` becomes true.
    assert!(win.app.focus_pane(brightfield_workbench::PaneKey::new(
        brightfield_shell::editor::EDITOR
    )));
    win.settle();
    let rail = win
        .app
        .region_rect(brightfield_workbench::arrangement::LEDGER_RAIL)
        .expect("ledger rail");
    let body_top = rail.top() + brightfield_workbench::chrome::rail_selector_height();
    win.click(egui::pos2(rail.left() + 150.0, body_top + 32.0));
    win.settle();
    win.run(vec![vec![egui::Event::Key {
        key: egui::Key::Home,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]]);
    win.settle();
    win.type_text("# edited behind draft\n");
    win.settle();
    assert!(
        win.app.chart_doc().editor_buffer().is_some(),
        "typing into editor must mark editor_buffer dirty"
    );
    win.app.open_queue().ask_verb("save-spec");
    win.settle();
    assert!(
        win.app.chart_doc().editor_buffer().is_none(),
        "save-spec behind draft must save the editor buffer"
    );

    // Pick a chart cell on the draft and press Cmd+S.
    let cells = win.app.four_square_specs().expect("four-square specs");
    let cell = cells
        .iter()
        .position(|s| s.as_deref().is_some_and(|t| !t.contains("vconcat:")))
        .expect("a chart suggestion cell");
    let ctx = win.ctx.clone();
    assert!(win.app.pick_suggestion(&ctx, cell));
    win.settle();
    win.press("cmd-s");
    win.settle();

    assert!(
        manifest_steps(&dir).iter().any(|s| s == "daily_no_zeros"),
        "saving stashed chart behind draft must record its waiting step in arcform.yaml: {:?}",
        manifest_steps(&dir)
    );
    let saved_dash =
        std::fs::read_to_string(dir.join("dashboards/daily.yaml")).expect("dashboard written");
    assert!(
        saved_dash.contains("daily_no_zeros"),
        "saved dashboard must read daily_no_zeros:\n{saved_dash}"
    );
}

/// A saved step-backed dashboard on the opened table's own page still draws
/// when the window moves to another chart and returns before Run.
#[test]
fn saved_step_dashboard_reopens_cleanly_before_run() {
    let saved_line = "\
plot:
  - mark: lineY
    data: { from: daily }
    x: day
    y: sales
width: 480
height: 300
";
    let mut win = saved_protocol_with_csv(
        "step_reopen_before_run",
        "daily",
        CLOSED_DAYS_CSV,
        &[("charts/other.yaml", saved_line)],
    );
    win.press("cmd-alt-c");
    win.settle();
    let profiles = win
        .app
        .protocol_model()
        .source()
        .expect("source")
        .profiles
        .clone();
    let _ = win.app.chart_doc_mut().keep_shelf_column(
        0,
        brightfield_workbench::channel::ShelfChannel::X,
        "day",
        &profiles,
    );
    let _ = win.app.chart_doc_mut().keep_shelf_column(
        0,
        brightfield_workbench::channel::ShelfChannel::Y,
        "sales",
        &profiles,
    );
    win.settle();

    search_change(&mut win, "leave zeros out");
    assert!(
        win.app
            .change_section()
            .and_then(|c| c.outcome("leave-zeros-out"))
            .is_some(),
        "leave-zeros-out must be offered on generated dashboard"
    );
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();
    win.press("cmd-s");
    win.settle();
    let saved_dash =
        std::fs::read_to_string(folder(&win).join("dashboards/daily.yaml")).expect("saved dash");
    assert!(
        saved_dash.contains("daily_no_zeros"),
        "saved dashboard should read daily_no_zeros:\n{saved_dash}"
    );

    // Move away to `other`, then return to `daily`'s own saved dashboard via
    // Which chart (`open_the_page_again`) without running the Protocol.
    win.expand_spine();
    let other_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "other")
        .expect("other in spine")
        .rect;
    win.click(other_row.center());
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily"));
    let daily_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "daily")
        .expect("daily table in spine")
        .rect;
    win.click(daily_row.center());
    win.settle();
    win.press("cmd-alt-c");
    win.settle();
    if let Some(choices) = win.app.which_chart_choices() {
        let target_idx = choices
            .iter()
            .position(|c| c.starts_with("daily") && c.ends_with("dashboard"))
            .unwrap_or_else(|| panic!("expected daily dashboard in {choices:?}"));
        for _ in 0..target_idx {
            win.press("down");
            win.settle();
        }
        win.press("enter");
        win.settle();
    }
    assert!(
        !win.said().contains("Could not read the saved chart"),
        "reopening saved step dashboard must not warn: {}",
        win.said()
    );
    assert_eq!(hero_source(&win).as_deref(), Some("daily_no_zeros"));
    assert!(
        win.app.chart_doc().chart_fault().is_none(),
        "reopened saved step dashboard must draw cleanly before Run: {:?}",
        win.app.chart_doc().chart_fault()
    );
}

/// Renaming an own-files Protocol after saving a step-backed dashboard and
/// before running repoints the cached preview Parquet snapshots so the
/// reopened Protocol still draws the saved dashboard cleanly.
#[test]
fn renaming_protocol_before_run_keeps_saved_step_dashboard_drawing() {
    let dir = scenes::scratch().join(format!("step_rename_src-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let stem = format!("step_rename_before_run_{}", std::process::id());
    let csv_path = dir.join(format!("{stem}.csv"));
    std::fs::write(&csv_path, CLOSED_DAYS_CSV).expect("write csv");

    let mut win = Window::open_with_runner(
        brightfield_shell::window::Boot::empty(),
        Some(brightfield_shell::run::Runner::at(env!(
            "CARGO_BIN_EXE_brightfield-shell"
        ))),
    );
    win.open_path(&csv_path);
    assert!(
        win.app.own_protocol().is_some(),
        "opening CSV via open_path should create an own-files Protocol: {}",
        win.said()
    );
    let new_name = format!("step_renamed_before_run_{}", std::process::id());
    if let Some(parent) = folder(&win).parent() {
        let _ = std::fs::remove_dir_all(parent.join(&new_name));
    }

    win.press("cmd-alt-c");
    win.settle();
    let profiles = win
        .app
        .protocol_model()
        .source()
        .expect("source")
        .profiles
        .clone();
    let _ = win.app.chart_doc_mut().keep_shelf_column(
        0,
        brightfield_workbench::channel::ShelfChannel::X,
        "day",
        &profiles,
    );
    let _ = win.app.chart_doc_mut().keep_shelf_column(
        0,
        brightfield_workbench::channel::ShelfChannel::Y,
        "sales",
        &profiles,
    );
    win.settle();

    search_change(&mut win, "leave zeros out");
    assert!(
        win.app
            .change_section()
            .and_then(|c| c.outcome("leave-zeros-out"))
            .is_some(),
        "leave-zeros-out must be offered"
    );
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();
    win.press("cmd-s");
    win.settle();
    let expected_step = format!("{stem}_no_zeros");
    assert_eq!(hero_source(&win).as_deref(), Some(expected_step.as_str()));

    let ctx = win.ctx.clone();
    win.app.rename_protocol(&ctx, &new_name);
    win.settle();

    assert_eq!(
        folder(&win).file_name().and_then(|n| n.to_str()),
        Some(new_name.as_str()),
        "Protocol should have reopened at the renamed folder: {}",
        win.said()
    );
    assert_eq!(
        hero_source(&win).as_deref(),
        Some(expected_step.as_str()),
        "reopened Protocol after rename must still draw the saved step dashboard"
    );
    assert!(
        win.app.chart_doc().chart_fault().is_none(),
        "renamed Protocol must draw cleanly before Run: {:?}",
        win.app.chart_doc().chart_fault()
    );
}

/// An unsaved draft reading a waiting step that Run recorded stays open (not
/// evicted to Versions) when switching back to its table's Grid.
#[test]
fn unsaved_step_draft_stays_open_on_table_grid_after_run() {
    let mut win =
        saved_protocol_with_csv("step_draft_grid_after_run", "daily", CLOSED_DAYS_CSV, &[]);
    // Open a new draft chart over `daily` and pick a single-plot suggestion.
    win.press("cmd-alt-n");
    win.settle();
    let cells = win.app.four_square_specs().expect("four-square specs");
    let cell = cells
        .iter()
        .position(|s| s.as_deref().is_some_and(|t| !t.contains("vconcat:")))
        .expect("a chart suggestion cell");
    let ctx = win.ctx.clone();
    assert!(win.app.pick_suggestion(&ctx, cell));
    win.settle();
    assert!(win.app.draft().is_some(), "draft should be open");

    let profiles = win
        .app
        .protocol_model()
        .source()
        .expect("source")
        .profiles
        .clone();
    let _ = win.app.chart_doc_mut().keep_shelf_column(
        0,
        brightfield_workbench::channel::ShelfChannel::X,
        "day",
        &profiles,
    );
    let _ = win.app.chart_doc_mut().keep_shelf_column(
        0,
        brightfield_workbench::channel::ShelfChannel::Y,
        "sales",
        &profiles,
    );
    win.settle();

    search_change(&mut win, "leave zeros out");
    assert!(
        win.app
            .change_section()
            .and_then(|c| c.outcome("leave-zeros-out"))
            .is_some(),
        "leave-zeros-out must be offered on draft"
    );
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily_no_zeros"));
    assert!(win.app.draft().is_some());

    // Run records the waiting step while leaving the draft chart unsaved.
    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "run_protocol must start");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while win.app.run_in_progress() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
        win.settle();
    }
    assert!(!win.app.run_in_progress(), "run did not finish in time");
    win.settle();
    assert!(
        manifest_steps(&folder(&win))
            .iter()
            .any(|s| s == "daily_no_zeros"),
        "Run should have recorded daily_no_zeros"
    );
    assert!(
        win.app.draft().is_some(),
        "draft chart should remain open after Run"
    );

    // Switching to `daily`'s Grid must keep the draft open instead of evicting
    // it to Versions.
    win.press("cmd-alt-g");
    win.settle();
    assert!(
        win.app.draft().is_some(),
        "switching to table Grid after Run must keep the unsaved step draft open"
    );
    assert_eq!(hero_source(&win).as_deref(), Some("daily_no_zeros"));
}

/// On a data file's own generated dashboard (`drawn_over == None`), keeping
/// a step-backed outcome, saving, making another edit, saving again, and
/// stepping back to the first saved version in Versions draws the plot from
/// the step's table with no mark fault (both before and after Run) and keeps
/// injected `file:` entries out of the saved YAML.
#[test]
fn generated_dashboard_step_versions_step_back_cleanly_before_and_after_run() {
    let history_root = scenes::scratch().join(format!("step-gen-dash-hist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&history_root);
    let mut win = saved_protocol_with_csv("step_gen_dash_versions", "daily", CLOSED_DAYS_CSV, &[]);
    win.app
        .set_history(Some(HistoryStore::At(history_root.clone())));
    win.settle();
    let dir = folder(&win);
    let dash_file = dir.join("dashboards/daily.yaml");

    win.press("cmd-alt-c");
    win.settle();
    let profiles = win
        .app
        .protocol_model()
        .source()
        .expect("source")
        .profiles
        .clone();
    let _ = win.app.chart_doc_mut().keep_shelf_column(
        0,
        brightfield_workbench::channel::ShelfChannel::X,
        "day",
        &profiles,
    );
    let _ = win.app.chart_doc_mut().keep_shelf_column(
        0,
        brightfield_workbench::channel::ShelfChannel::Y,
        "sales",
        &profiles,
    );
    win.settle();

    // 1. Keep `leave-zeros-out` and Save (version 1 reading `daily_no_zeros`).
    search_change(&mut win, "leave zeros out");
    assert!(
        win.app
            .change_section()
            .and_then(|c| c.outcome("leave-zeros-out"))
            .is_some(),
        "leave-zeros-out must be offered on generated dashboard"
    );
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();
    win.press("cmd-s");
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily_no_zeros"));

    // 2. Make a second edit (`hide y grid lines`) and Save again (version 2).
    search_change(&mut win, "hide y grid lines");
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();
    win.press("cmd-s");
    win.settle();

    // 3. Before Run, step back to the first saved version in Versions.
    let sync_versions = |win: &mut Window| {
        let store = HistoryStore::At(history_root.clone());
        win.app.chart_doc_mut().versions_mut().sync(
            Some(brightfield_shell::versions::Source {
                store,
                file: dash_file.clone(),
                older: None,
                dir: dir.clone(),
            }),
            true,
            &|_| String::new(),
            &[],
            None,
            Vec::new,
        );
    };
    sync_versions(&mut win);
    assert!(
        win.app.chart_doc_mut().move_version_cursor(true),
        "moving Versions cursor to first saved version must succeed"
    );
    assert!(
        win.app.chart_doc_mut().step_back_to_cursor(),
        "stepping back to first saved version before Run must succeed: {:?}",
        win.app.chart_doc().chart_fault()
    );
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily_no_zeros"));
    assert!(
        win.app.chart_doc().chart_fault().is_none(),
        "stepped-back version on generated dashboard must have no chart fault: {:?}",
        win.app.chart_doc().chart_fault()
    );
    assert!(
        win.app.chart_doc().composed.mark_faults.is_empty(),
        "stepped-back version on generated dashboard must have no mark faults: {:?}",
        win.app.chart_doc().composed.mark_faults
    );

    // 4. Save the stepped-back version and verify no temp `file:` entry leaked.
    win.press("cmd-s");
    win.settle();
    let dash_text = std::fs::read_to_string(&dash_file).expect("saved dashboard");
    assert!(
        dash_text.contains("daily_no_zeros"),
        "saved dashboard must still read daily_no_zeros:\n{dash_text}"
    );
    assert!(
        !dash_text.contains(".parquet"),
        "saved dashboard must not leak temporary parquet paths:\n{dash_text}"
    );

    // 5. Run the Protocol, then step back to an earlier step version again
    //    after Run has materialised `daily_no_zeros` in DuckDB.
    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "run_protocol must start");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while win.app.run_in_progress() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
        win.settle();
    }
    assert!(!win.app.run_in_progress(), "run did not finish in time");
    win.settle();

    sync_versions(&mut win);
    assert!(win.app.chart_doc_mut().move_version_cursor(true));
    assert!(
        win.app.chart_doc_mut().step_back_to_cursor(),
        "stepping back to saved step version after Run must succeed: {:?}",
        win.app.chart_doc().chart_fault()
    );
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily_no_zeros"));
    assert!(
        win.app.chart_doc().chart_fault().is_none(),
        "post-Run stepped-back version must have no chart fault: {:?}",
        win.app.chart_doc().chart_fault()
    );
    assert!(
        win.app.chart_doc().composed.mark_faults.is_empty(),
        "post-Run stepped-back version must have no mark faults: {:?}",
        win.app.chart_doc().composed.mark_faults
    );
}

/// Keeping "One line for each column" on a chart (`wide_unpivoted`) and then
/// keeping the Grid's `unpivot-table` operation on the same table picks a
/// distinct step name for the second step so Save records both cleanly.
#[test]
fn unpivot_outcome_and_unpivot_operation_take_distinct_step_names_and_both_save() {
    let saved_line = "\
plot:
  - mark: lineY
    data: { from: wide }
    x: day
    y: north
width: 480
height: 300
";
    let mut win = saved_protocol_with_csv(
        "step_unpivot_name_collision",
        "wide",
        WIDE_CSV,
        &[("charts/trend.yaml", saved_line)],
    );
    let dir = folder(&win);

    // 1. Open `charts/trend.yaml` and keep "One line for each column" (waiting
    //    step `wide_unpivoted`).
    win.expand_spine();
    let chart_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "trend")
        .expect("trend in spine")
        .rect;
    win.click(chart_row.center());
    win.settle();

    search_change(&mut win, "one line for each column");
    assert!(
        win.app
            .change_section()
            .and_then(|c| c.outcome("unpivot-columns"))
            .is_some(),
        "unpivot-columns must be offered"
    );
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("wide_unpivoted"));

    // 2. Open `wide`'s Grid, place the cursor on `north`, and start/keep
    //    `unpivot-table` on `wide`.
    let wide_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "wide")
        .expect("wide in spine")
        .rect;
    win.click(wide_row.center());
    win.settle();
    assert!(
        win.app.focus_pane(brightfield_workbench::PaneKey::new(
            brightfield_shell::data_grid::DATA
        )),
        "grid pane should focus"
    );
    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 0, col: 1 });
    win.settle();
    let desc = brightfield_shell::operation::describe(&scenes::runner(), "unpivot-table")
        .expect("arc describes unpivot-table");
    let descs = brightfield_shell::operation::Descriptions::from_ready(BTreeMap::from([(
        "unpivot-table".to_string(),
        desc,
    )]));
    win.app = std::mem::replace(
        &mut win.app,
        brightfield_shell::window::MeridianApp::headless(
            brightfield_shell::window::Boot::empty(),
            brightfield_shell::design::Mode::Light,
        ),
    )
    .with_descriptions(descs);
    let spec = brightfield_shell::operation_ui::by_verb("unpivot-table")
        .expect("unpivot-table operation spec");
    let ctx = win.ctx.clone();
    assert!(
        win.app.start_operation_spec(
            &ctx,
            spec,
            brightfield_shell::operation_ui::Start::Cell,
            Some("north"),
        ),
        "unpivot-table operation form should open: {:?} / {}",
        win.app.operation_said(),
        win.said()
    );
    win.settle();
    assert!(
        win.app.making().is_some(),
        "unpivot-table operation form should open: {:?} / {}",
        win.app.operation_said(),
        win.said()
    );
    assert!(
        win.app
            .finish_operation_reads(std::time::Duration::from_secs(30)),
        "unpivot-table reads should finish: {:?}",
        win.app.operation_said()
    );
    win.settle();
    win.press("enter");
    win.settle();
    let typed = win.app.chart_doc().typed_steps();
    assert_eq!(
        typed.len(),
        1,
        "expected one kept unpivot operation step: {}",
        win.said()
    );
    assert_ne!(
        typed[0].name, "wide_unpivoted",
        "grid unpivot operation must not collide with waiting chart step wide_unpivoted"
    );
    let op_step_name = typed[0].name.clone();

    // 3. Save records both steps cleanly and writes the updated chart.
    win.press("cmd-s");
    win.settle();
    let steps = manifest_steps(&dir);
    assert!(
        steps.iter().any(|s| s == "wide_unpivoted"),
        "waiting chart step must be recorded in manifest: {steps:?}; said={}",
        win.said()
    );
    assert!(
        steps.iter().any(|s| s == &op_step_name),
        "grid unpivot operation step must be recorded in manifest: {steps:?}; said={}",
        win.said()
    );
    let chart_text = std::fs::read_to_string(dir.join("charts/trend.yaml")).expect("saved chart");
    assert!(
        chart_text.contains("wide_unpivoted"),
        "saved chart must read wide_unpivoted after recording both steps:\n{chart_text}"
    );
}

/// Saving a step-backed standalone chart file (`charts/trend.yaml`), running
/// the Protocol, reopening the chart (so `drawn_over.rows` holds the step
/// table `daily_clear_zeros` without `daily`), and stepping back in Versions
/// to the version saved before the step (`daily`) still binds `daily` and
/// draws its marks.
#[test]
fn saved_step_chart_reopened_after_run_steps_back_to_pre_step_version_in_versions() {
    let saved_line = "\
plot:
  - mark: lineY
    data: { from: daily }
    x: day
    y: sales
width: 480
height: 300
";
    let history_root = scenes::scratch().join(format!("step-pre-ver-hist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&history_root);
    let mut win = saved_protocol_with_csv(
        "step_reopen_pre_step_ver",
        "daily",
        CLOSED_DAYS_CSV,
        &[("charts/trend.yaml", saved_line)],
    );
    win.app
        .set_history(Some(HistoryStore::At(history_root.clone())));
    win.settle();
    let dir = folder(&win);
    let chart_file = dir.join("charts/trend.yaml");

    // 1. Open `charts/trend.yaml` (reading `daily`), make a chart-only edit and
    //    Save so Versions holds a saved version reading `daily`.
    win.expand_spine();
    let chart_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "trend")
        .expect("trend in spine")
        .rect;
    win.click(chart_row.center());
    win.settle();

    search_change(&mut win, "hide y grid lines");
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();
    win.press("cmd-s");
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily"));

    // 2. Keep "Clear zeros" (moves mark to `daily_clear_zeros`), Save, and Run.
    search_change(&mut win, "clear zeros");
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();
    win.press("cmd-s");
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily_clear_zeros"));

    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "run_protocol must start");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while win.app.run_in_progress() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
        win.settle();
    }
    assert!(!win.app.run_in_progress(), "run did not finish in time");
    win.settle();

    // 3. Reopen `charts/trend.yaml` from scratch via the spine so `drawn_over`
    //    is rebuilt for `daily_clear_zeros` (without `daily`).
    win.expand_spine();
    let daily_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "daily")
        .expect("daily in spine")
        .rect;
    win.click(daily_row.center());
    win.settle();
    win.press("cmd-alt-c");
    win.settle();
    if let Some(choices) = win.app.which_chart_choices() {
        let idx = choices
            .iter()
            .position(|c| c.starts_with("daily") && c.ends_with("dashboard"))
            .unwrap_or(0);
        for _ in 0..idx {
            win.press("down");
            win.settle();
        }
        win.press("enter");
        win.settle();
    }
    let trend_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "trend")
        .expect("trend in spine")
        .rect;
    win.click(trend_row.center());
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily_clear_zeros"));

    // 4. Step back in Versions to the version saved before the step (reading
    //    `daily`) and assert its marks draw with real rows and no fault.
    let store = HistoryStore::At(history_root);
    win.app.chart_doc_mut().versions_mut().sync(
        Some(brightfield_shell::versions::Source {
            store,
            file: chart_file.clone(),
            older: None,
            dir: dir.clone(),
        }),
        true,
        &|_| String::new(),
        &[],
        None,
        Vec::new,
    );
    // Step past the latest saved version (`daily_clear_zeros`) down to the
    // earlier pre-step saved version (`daily`).
    assert!(win.app.chart_doc_mut().move_version_cursor(true));
    assert!(
        win.app.chart_doc_mut().move_version_cursor(true),
        "moving cursor down to pre-step version must succeed: {:?}",
        win.app.chart_doc().chart_fault()
    );
    assert!(
        win.app.chart_doc_mut().step_back_to_cursor(),
        "stepping back to pre-step version reading `daily` must succeed: {:?}",
        win.app.chart_doc().chart_fault()
    );
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily"));
    assert!(
        win.app.chart_doc().chart_fault().is_none(),
        "pre-step version must draw with no chart fault: {:?}",
        win.app.chart_doc().chart_fault()
    );
    assert!(
        win.app.chart_doc().composed.mark_faults.is_empty(),
        "pre-step version must draw with no mark faults: {:?}",
        win.app.chart_doc().composed.mark_faults
    );
    assert!(
        win.app.chart_doc().composed.plots[0]
            .scales
            .get(brightfield_render::channel::Channel::Y)
            .is_some(),
        "pre-step version marks must have drawn rows on the y scale"
    );

    // 5. Saving the stepped-back version keeps injected `.parquet` paths out.
    win.press("cmd-s");
    win.settle();
    let saved_text = std::fs::read_to_string(&chart_file).expect("saved chart");
    assert!(
        !saved_text.contains(".parquet"),
        "saved chart must not leak parquet paths:\n{saved_text}"
    );
}

/// Opening a standalone YAML chart spec (with no Protocol) still lists
/// applicable step-backed outcomes disabled with the standalone Protocol
/// refusal reason while allowing chart-only outcomes.
#[test]
fn standalone_chart_lists_step_outcomes_disabled_with_protocol_refusal() {
    let dir = scenes::scratch().join(format!("step_standalone_chart-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let csv_path = dir.join("daily.csv");
    std::fs::write(&csv_path, CLOSED_DAYS_CSV).expect("write csv");
    let chart_path = dir.join("standalone.yaml");
    std::fs::write(
        &chart_path,
        "\
data:
  daily: { file: daily.csv }
plot:
  - mark: lineY
    data: { from: daily }
    x: day
    y: sales
width: 480
height: 300
",
    )
    .expect("write chart");

    let mut boot = brightfield_shell::window::Boot::open(
        chart_path.to_str().expect("utf-8"),
        brightfield_protocol::layout::Flow::default(),
        None,
    )
    .expect("open standalone chart");
    boot.stacked_tiles = Some(0);
    let mut win = Window::open_with_runner(boot, None);
    win.settle();

    search_change(&mut win, "leave zeros out");
    let change = win.app.change_section().expect("Change section open");
    let outcome = change
        .outcome("leave-zeros-out")
        .expect("standalone chart must list applicable step-backed outcome");
    let refusal = change
        .outcome_refused(outcome)
        .expect("step-backed outcome must be refused on standalone chart");
    assert!(
        refusal.contains("Adding a step needs a Protocol"),
        "expected standalone Protocol refusal, got: {refusal}"
    );
}

/// Saving a step version on a standalone chart (`charts/trend.yaml`) before
/// Run, saving a second version restoring the base table before Run, switching
/// away and reopening `charts/trend.yaml` from the spine still retains
/// `kept_step_rows` so Versions can step back to the first (step-backed)
/// version cleanly before Run.
#[test]
fn reopened_saved_chart_before_run_steps_back_to_earlier_step_version_in_versions() {
    let saved_line = "\
plot:
  - mark: lineY
    data: { from: daily }
    x: day
    y: sales
width: 480
height: 300
";
    let history_root =
        scenes::scratch().join(format!("step-reopen-pre-run-ver-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&history_root);
    let mut win = saved_protocol_with_csv(
        "step_reopen_before_run_ver",
        "daily",
        CLOSED_DAYS_CSV,
        &[("charts/trend.yaml", saved_line)],
    );
    win.app
        .set_history(Some(HistoryStore::At(history_root.clone())));
    win.settle();
    let dir = folder(&win);
    let chart_file = dir.join("charts/trend.yaml");

    let store = HistoryStore::At(history_root.clone());
    let sync_versions = |win: &mut Window| {
        win.app.chart_doc_mut().versions_mut().sync(
            Some(brightfield_shell::versions::Source {
                store: store.clone(),
                file: chart_file.clone(),
                older: None,
                dir: dir.clone(),
            }),
            true,
            &|_| String::new(),
            &[],
            None,
            Vec::new,
        );
    };

    // 1. Open `charts/trend.yaml`, save version 1 reading `daily`, then keep
    //    "Clear zeros" (`daily_clear_zeros`) and save version 2 (before Run).
    win.expand_spine();
    let chart_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "trend")
        .expect("trend in spine")
        .rect;
    win.click(chart_row.center());
    win.settle();

    search_change(&mut win, "hide y grid lines");
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();
    win.press("cmd-s");
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily"));

    search_change(&mut win, "clear zeros");
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();
    win.press("cmd-s");
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily_clear_zeros"));

    // 2. Step back to version 1 (`daily`) and Save as version 3 so `trend`
    //    reads `daily` again while `daily_clear_zeros` sits in
    //    `recorded_step_parquets` (before Run).
    sync_versions(&mut win);
    assert!(win.app.chart_doc_mut().move_version_cursor(true));
    assert!(win.app.chart_doc_mut().move_version_cursor(true));
    assert!(win.app.chart_doc_mut().step_back_to_cursor());
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily"));
    win.press("cmd-s");
    win.settle();

    // 3. Switch away to `daily` dashboard and reopen `trend` from the spine so
    //    `open_chart_file` rebuilds `drawn_over.rows` with `daily` (without
    //    `daily_clear_zeros`) and re-attaches `kept_step_rows`.
    win.expand_spine();
    let daily_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "daily")
        .expect("daily in spine")
        .rect;
    win.click(daily_row.center());
    win.settle();
    win.press("cmd-alt-c");
    win.settle();
    if let Some(choices) = win.app.which_chart_choices() {
        let idx = choices
            .iter()
            .position(|c| c.starts_with("daily") && c.ends_with("dashboard"))
            .unwrap_or(0);
        for _ in 0..idx {
            win.press("down");
            win.settle();
        }
        win.press("enter");
        win.settle();
    }
    win.expand_spine();
    let trend_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "trend")
        .expect("trend in spine")
        .rect;
    win.click(trend_row.center());
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily"));

    // 4. Step back in Versions past version 3 (`daily`) to version 2 (reading
    //    `daily_clear_zeros`, before Run) and verify it draws cleanly from
    //    `kept_step_rows`.
    sync_versions(&mut win);
    assert!(win.app.chart_doc_mut().move_version_cursor(true));
    assert!(
        win.app.chart_doc_mut().move_version_cursor(true),
        "moving cursor to saved step version before Run must succeed: {:?}",
        win.app.chart_doc().chart_fault()
    );
    assert!(
        win.app.chart_doc_mut().step_back_to_cursor(),
        "stepping back to earlier step version before Run must succeed: {:?}",
        win.app.chart_doc().chart_fault()
    );
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily_clear_zeros"));
    assert!(
        win.app.chart_doc().chart_fault().is_none(),
        "reopened chart stepped back to step version before Run must have no chart fault: {:?}",
        win.app.chart_doc().chart_fault()
    );
    assert!(
        win.app.chart_doc().composed.mark_faults.is_empty(),
        "reopened chart stepped back to step version before Run must have no mark faults: {:?}",
        win.app.chart_doc().composed.mark_faults
    );
}

/// Chaining a second step-backed outcome (`leave-zeros-out`) onto a waiting
/// `unpivot-table` step under an unrecorded grid filter on a melted column
/// (`north > 12`), and applying `north > 12` after saving an unpivoted chart,
/// both skip the dropped-column filter without faulting the chart, while a
/// filter on retained `day` still applies.
#[test]
fn chained_and_saved_unpivot_skip_dropped_column_grid_filters() {
    let wide_with_zero = "\
day,north,south,east
2026-01-01,0,20,15
2026-01-02,14,18,19
2026-01-03,22,24,17
";
    let saved_linked = "\
params:
  sel: { select: crossfilter }
plot:
  - mark: lineY
    data: { from: wide, filterBy: $sel }
    x: day
    y: north
width: 480
height: 300
";
    let mut win = saved_protocol_with_csv(
        "step_chained_saved_unpivot_filter",
        "wide",
        wide_with_zero,
        &[("charts/trend.yaml", saved_linked)],
    );
    win.expand_spine();
    let chart_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "trend")
        .expect("trend in spine")
        .rect;
    win.click(chart_row.center());
    win.settle();

    // 1. Apply an unrecorded grid filter on a column that unpivot melts (`north`).
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("north > 12".to_string()),
            order: None,
        });
    win.settle();

    // 2. Keep `unpivot-columns`, then chain `leave-zeros-out` onto the waiting
    //    unpivoted step under the unrecorded `north > 12` filter.
    search_change(&mut win, "one line for each column");
    assert!(
        win.app
            .change_section()
            .and_then(|c| c.outcome("unpivot-columns"))
            .is_some(),
        "unpivot-columns must be offered"
    );
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("wide_unpivoted"));
    assert!(win.app.chart_doc().chart_fault().is_none());
    assert!(win.app.chart_doc().composed.mark_faults.is_empty());

    search_change(&mut win, "leave zeros out");
    assert!(
        win.app
            .change_section()
            .and_then(|c| c.outcome("leave-zeros-out"))
            .is_some(),
        "leave-zeros-out must be offered on waiting unpivoted step"
    );
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();
    assert_eq!(
        hero_source(&win).as_deref(),
        Some("wide_unpivoted_no_zeros")
    );
    assert!(
        win.app.chart_doc().chart_fault().is_none(),
        "chaining leave-zeros-out onto waiting unpivot under north > 12 must not fault: {:?}",
        win.app.chart_doc().chart_fault()
    );
    assert!(
        win.app.chart_doc().composed.mark_faults.is_empty(),
        "chained unpivot marks must draw cleanly under dropped-column grid filter: {:?}",
        win.app.chart_doc().composed.mark_faults
    );

    // 3. Save (clearing `waiting_steps`), then apply a fresh unrecorded
    //    `north > 12` grid filter against the saved unpivoted chart.
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView::default());
    win.settle();
    win.press("cmd-s");
    win.settle();
    assert!(win.app.chart_doc().waiting_steps().is_empty());

    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("north > 12".to_string()),
            order: None,
        });
    win.settle();
    assert!(
        win.app.chart_doc().chart_fault().is_none(),
        "applying unrecorded north > 12 after Save must not fault saved unpivoted chart: {:?}",
        win.app.chart_doc().chart_fault()
    );
    assert!(
        win.app.chart_doc().composed.mark_faults.is_empty(),
        "saved unpivoted chart marks must stay fault-free under north > 12: {:?}",
        win.app.chart_doc().composed.mark_faults
    );
    let grid_contributor = brightfield_spec::analysis::ComponentPath(
        brightfield_shell::app::GRID_CONTRIBUTOR.to_string(),
    );
    assert!(
        win.app
            .chart_doc()
            .held_clause("sel", &grid_contributor)
            .is_none(),
        "dropped-column filter north > 12 must not be published into $sel"
    );

    // 4. A grid filter on the retained column `day` still publishes into `$sel`
    //    on the saved unpivoted chart with no faults.
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("day >= DATE '2026-01-02'".to_string()),
            order: None,
        });
    win.settle();
    assert!(
        win.app.chart_doc().chart_fault().is_none(),
        "retained-column filter on day must not fault saved unpivoted chart: {:?}",
        win.app.chart_doc().chart_fault()
    );
    assert!(
        win.app.chart_doc().composed.mark_faults.is_empty(),
        "retained-column filter on day must leave marks fault-free: {:?}",
        win.app.chart_doc().composed.mark_faults
    );
    assert!(
        win.app
            .chart_doc()
            .held_clause("sel", &grid_contributor)
            .is_some(),
        "retained-column filter on day must publish into $sel"
    );
}

/// Running a waiting step on a generated dashboard without saving
/// `dashboards/<table>.yaml`, closing without saving, reopening the Protocol
/// (so `spec_path` is a scratch file and `drawn_over` is `None`), and stepping
/// back to the unsaved version in Versions still binds the ran step table via
/// `Versions::source_dir`.
#[test]
fn unsaved_generated_dashboard_reopened_after_run_steps_back_to_closed_version_in_versions() {
    let history_root =
        scenes::scratch().join(format!("step-unsaved-gen-ver-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&history_root);
    let mut win = saved_protocol_with_csv("step_unsaved_gen_ver", "daily", CLOSED_DAYS_CSV, &[]);
    win.app
        .set_history(Some(HistoryStore::At(history_root.clone())));
    win.settle();
    let dir = folder(&win);
    let dash_file = dir.join("dashboards/daily.yaml");
    // Remove the dashboard written by fixture setup and reopen so the window
    // holds a generated dashboard whose `spec_path` is a scratch file.
    if dash_file.is_file() {
        std::fs::remove_file(&dash_file).expect("remove initial dashboard");
        let manifest = dir.join("arcform.yaml");
        win.open_path(&manifest);
        win.settle();
    }
    assert!(
        !dash_file.exists(),
        "test starts with no dashboards/daily.yaml on disk"
    );

    win.press("cmd-alt-c");
    win.settle();
    let profiles = win
        .app
        .protocol_model()
        .source()
        .expect("source")
        .profiles
        .clone();
    let _ = win.app.chart_doc_mut().keep_shelf_column(
        0,
        brightfield_workbench::channel::ShelfChannel::X,
        "day",
        &profiles,
    );
    let _ = win.app.chart_doc_mut().keep_shelf_column(
        0,
        brightfield_workbench::channel::ShelfChannel::Y,
        "sales",
        &profiles,
    );
    win.settle();

    // 1. Keep `leave-zeros-out`, Run without saving `dashboards/daily.yaml`.
    search_change(&mut win, "leave zeros out");
    win.press("enter");
    win.settle();
    win.press("escape");
    win.settle();
    assert_eq!(hero_source(&win).as_deref(), Some("daily_no_zeros"));

    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "run_protocol must start");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while win.app.run_in_progress() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
        win.settle();
    }
    assert!(!win.app.run_in_progress(), "run did not finish in time");
    win.settle();
    assert!(
        !dash_file.exists(),
        "dashboards/daily.yaml should remain unsaved after Run"
    );

    // 2. Close without saving (records the unsaved chart version in Versions),
    //    then reopen the Protocol cleanly from disk.
    let ctx = win.ctx.clone();
    win.app.leave(&ctx, Leaving::Home);
    win.settle();
    win.app.answer_close_question(
        &ctx,
        brightfield_shell::overlays::CloseAnswer::CloseWithoutSaving,
    );
    win.settle();

    let manifest = dir.join("arcform.yaml");
    let boot = brightfield_shell::window::Boot::open(
        manifest.to_str().expect("utf-8"),
        brightfield_protocol::layout::Flow::default(),
        None,
    )
    .expect("reopen Protocol");
    let mut win2 = Window::open_with_runner(
        boot,
        Some(brightfield_shell::run::Runner::at(env!(
            "CARGO_BIN_EXE_brightfield-shell"
        ))),
    );
    win2.app
        .set_history(Some(HistoryStore::At(history_root.clone())));
    win2.settle();
    win2.press("cmd-alt-c");
    win2.settle();

    // 3. Step back to the closed-unsaved version (reading `daily_no_zeros`)
    //    even though `dashboards/daily.yaml` does not exist and `spec_path` is
    //    a scratch file.
    let store = HistoryStore::At(history_root);
    win2.app.chart_doc_mut().versions_mut().sync(
        Some(brightfield_shell::versions::Source {
            store,
            file: dash_file,
            older: None,
            dir,
        }),
        true,
        &|_| String::new(),
        &[],
        None,
        Vec::new,
    );
    assert!(
        win2.app.chart_doc_mut().move_version_cursor(true),
        "moving cursor to closed-unsaved step version must succeed: {:?}",
        win2.app.chart_doc().chart_fault()
    );
    assert!(
        win2.app.chart_doc_mut().step_back_to_cursor(),
        "stepping back to closed-unsaved step version must succeed: {:?}",
        win2.app.chart_doc().chart_fault()
    );
    win2.settle();
    assert_eq!(hero_source(&win2).as_deref(), Some("daily_no_zeros"));
    assert!(
        win2.app.chart_doc().chart_fault().is_none(),
        "stepped-back unsaved generated dashboard version must have no chart fault: {:?}",
        win2.app.chart_doc().chart_fault()
    );
    assert!(
        win2.app.chart_doc().composed.mark_faults.is_empty(),
        "stepped-back unsaved generated dashboard version must have no mark faults: {:?}",
        win2.app.chart_doc().composed.mark_faults
    );
}
