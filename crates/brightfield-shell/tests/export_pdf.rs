//! `export-pdf`: the shipped binary, run with no window, resolves a Protocol's
//! bound report (`report.md` or `arcform.yaml`'s `report:`) and sets it as a
//! PDF with its inline charts, tables, guard callouts, and provenance.
//!
//! The Protocols are real runs, as in `tests/export_cli.rs`: the CO2 fixture
//! copied into a directory of the test's own and run by `arc`.

use crate::support::agent_protocol;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use agent_protocol::{arc_stores, copied_fixture, ran_fixture, run_protocol, FETCHED_DATA};
use brightfield_shell::export::{export_pdf_to, prepare_report};
use brightfield_shell::run::{self, Runner};

const CHANGE: &str = "co2_per_capita_change_pct";

fn export(args: &[&str]) -> Output {
    arc_stores();
    Command::new(env!("CARGO_BIN_EXE_brightfield-shell"))
        .args(args)
        .output()
        .expect("the binary runs")
}

fn path_arg(p: &Path) -> &str {
    p.to_str().expect("a UTF-8 path")
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn code(out: &Output) -> i32 {
    out.status.code().expect("the binary exited")
}

/// The PDF's text, with runs of white space made one space.
fn pdf_text(pdf: &[u8]) -> String {
    let text = pdf_extract::extract_text_from_mem(pdf).expect("the PDF's text reads");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Where the previews of the fixture's report go, for a person to look at.
fn preview_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/export-pdf-preview")
}

/// Replace `co2_per_capita` for `(iso, year)` in the copied CSV and return the new bytes.
fn mutate_co2_per_capita(dir: &Path, replacements: &[(&str, &str, &str)]) {
    let csv_path = dir.join(FETCHED_DATA);
    let csv = std::fs::read_to_string(&csv_path).expect("CSV reads");
    let mut lines = csv.lines();
    let header = lines.next().expect("CSV has header");
    let cols: Vec<&str> = header.split(',').collect();
    let iso_col = cols
        .iter()
        .position(|&c| c == "iso_code")
        .expect("iso_code");
    let year_col = cols.iter().position(|&c| c == "year").expect("year");
    let val_col = cols
        .iter()
        .position(|&c| c == "co2_per_capita")
        .expect("co2_per_capita");

    let mut out = String::with_capacity(csv.len() + 64);
    out.push_str(header);
    out.push('\n');
    let mut matched = vec![false; replacements.len()];

    for line in lines {
        if line.is_empty() {
            continue;
        }
        let mut fields: Vec<&str> = line.split(',').collect();
        for (idx, (iso, year, new_val)) in replacements.iter().enumerate() {
            if fields.get(iso_col) == Some(iso) && fields.get(year_col) == Some(year) {
                fields[val_col] = new_val;
                matched[idx] = true;
            }
        }
        out.push_str(&fields.join(","));
        out.push('\n');
    }
    assert!(
        matched.iter().all(|&m| m),
        "some CSV replacement targets were not found: {matched:?}"
    );
    std::fs::write(&csv_path, out).expect("CSV writes");
}

#[test]
fn the_co2_report_exports() {
    let ran = ran_fixture("co2-per-capita");
    let check = arc::spec::check_report(&ran.dir).expect("arc report check runs");
    assert!(
        !check.has_errors() && check.diagnostics.is_empty(),
        "bound CO2 fixture report should pass arc report check cleanly: {:?}",
        check.diagnostics
    );

    let out = export(&["export-pdf", path_arg(&ran.dir)]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let file = ran.dir.join("report.pdf");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        file.display().to_string()
    );
    let pdf = std::fs::read(&file).expect("the PDF");
    assert!(pdf.starts_with(b"%PDF"));
    let text = pdf_text(&pdf);
    let opening = text.get(..140).unwrap_or(&text);
    assert!(
        opening.starts_with("Per-capita CO2 since 1990: G7 countries, China and India")
            && opening.contains("Run finished "),
        "the report opens with the README's heading and the run's date:\n{text}"
    );
    for wanted in [
        "Every G7 country emits less CO2 per person than it did in 1990",
        "United Kingdom fell furthest, from 10.49 to 4.53 tonnes per person (-56.9%)",
        "China\u{2019}s per-capita emissions changed by +302.1%",
        "9 series share 8 colours, so the last 2 are grouped as",
        "Change in per-capita CO2, 1990 to 2024 (percent)",
        "Per-capita CO2 since 1990, G7 countries vs China and India (tonnes per person)",
        "How this was derived",
        "co2_headline",
        "every_g7_below_1990",
    ] {
        assert!(text.contains(wanted), "{wanted} is missing:\n{text}");
    }
    assert!(!text.contains("Premise failed"), "{text}");
    // The line chart's nine series fold two into "Other": a warning, not a failure.
    assert!(stderr(&out).contains("are grouped as"), "{}", stderr(&out));

    let report = prepare_report(&ran.dir, false).expect("the report prepares");
    assert!(report.failed_guards.is_empty());
    let pages = brightfield_report::preview_pages(&report.input(), 110.0).expect("the pages draw");
    let previews = preview_dir();
    std::fs::create_dir_all(&previews).expect("the preview folder");
    for (n, page) in pages.iter().enumerate() {
        std::fs::write(previews.join(format!("co2-per-capita-{}.png", n + 1)), page)
            .expect("a preview writes");
    }
}

#[test]
fn the_out_path_is_where_it_writes() {
    let ran = ran_fixture("co2-per-capita");
    let to = ran.dir.join("elsewhere").join("co2.pdf");
    let out = export(&["export-pdf", path_arg(&ran.dir), "--out", path_arg(&to)]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(std::fs::read(&to).expect("the PDF").starts_with(b"%PDF"));
}

#[test]
fn no_report_fails() {
    let ran = ran_fixture("co2-per-capita");
    std::fs::remove_file(ran.dir.join("report.md")).expect("the report goes");
    let out = export(&["export-pdf", path_arg(&ran.dir)]);
    assert_eq!(code(&out), 1);
    assert_eq!(
        stderr(&out).trim(),
        format!(
            "no report.md in {}; write one with arc report write",
            ran.dir.display()
        )
    );
}

#[test]
fn a_broken_panel_fails() {
    let ran = ran_fixture("co2-per-capita");
    let file = ran.dir.join(format!("panels/{CHANGE}.yaml"));
    let text = std::fs::read_to_string(&file).expect("the panel");
    std::fs::write(&file, text.replace("x: change_pct", "x: change_percent")).expect("edits");
    let out = export(&["export-pdf", path_arg(&ran.dir)]);
    assert_eq!(code(&out), 1);
    assert!(
        stderr(&out).contains(&format!(
            "panels/{CHANGE}.yaml: This chart reads the column change_percent from"
        )),
        "{}",
        stderr(&out)
    );
    assert!(!ran.dir.join("report.pdf").exists());
}

#[test]
fn an_unrun_protocol_fails() {
    let fixture = copied_fixture("co2-per-capita");
    let out = export(&["export-pdf", path_arg(&fixture.dir)]);
    assert_eq!(code(&out), 1);
    assert!(stderr(&out).contains("has not run yet"), "{}", stderr(&out));
}

#[test]
fn a_caption_is_the_panel_title_now() {
    let ran = ran_fixture("co2-per-capita");
    let file = ran.dir.join(format!("panels/{CHANGE}.yaml"));
    let text = std::fs::read_to_string(&file).expect("the panel");
    std::fs::write(
        &file,
        text.replace(
            "title: Change in per-capita CO2, 1990 to 2024 (percent)",
            "title: How per-capita CO2 moved since 1990",
        ),
    )
    .expect("edits");
    let out = export(&["export-pdf", path_arg(&ran.dir)]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = pdf_text(&std::fs::read(ran.dir.join("report.pdf")).expect("the PDF"));
    assert!(
        text.contains("How per-capita CO2 moved since 1990"),
        "{text}"
    );
    assert!(
        !text.contains("Change in per-capita CO2, 1990 to 2024 (percent)"),
        "{text}"
    );
}

#[test]
fn bound_co2_report_updates_prose_and_charts_after_data_change_without_editing_report() {
    let ran = ran_fixture("co2-per-capita");
    let report_path = ran.dir.join("report.md");
    let report_before = std::fs::read_to_string(&report_path).expect("report.md reads");

    let out_before = export(&["export-pdf", path_arg(&ran.dir)]);
    assert_eq!(code(&out_before), 0, "{}", stderr(&out_before));
    let text_before = pdf_text(&std::fs::read(ran.dir.join("report.pdf")).expect("PDF reads"));
    assert!(
        text_before.contains("United Kingdom fell furthest"),
        "{text_before}"
    );
    assert!(text_before.contains("+302.1%"), "{text_before}");
    let prepared_before = prepare_report(&ran.dir, false).expect("prepares before");

    // Mutate the CSV so France falls furthest (-92.8%, overtaking UK) and China's 2024 rises to 12.00 (+457.4%).
    // Keep all G7 countries below 1990 so the guard continues to pass.
    mutate_co2_per_capita(
        &ran.dir,
        &[("FRA", "2024", "0.500"), ("CHN", "2024", "12.000")],
    );
    run_protocol(&ran.dir);

    let report_after = std::fs::read_to_string(&report_path).expect("report.md still reads");
    assert_eq!(
        report_after, report_before,
        "report.md must not be edited on re-run"
    );

    let out_after = export(&["export-pdf", path_arg(&ran.dir)]);
    assert_eq!(code(&out_after), 0, "{}", stderr(&out_after));
    let text_after = pdf_text(&std::fs::read(ran.dir.join("report.pdf")).expect("PDF reads"));

    assert!(
        text_after.contains("France fell furthest, from 6.93 to 0.50 tonnes per person (-92.8%)"),
        "expected updated top country and numbers in:\n{text_after}"
    );
    assert!(
        text_after.contains("followed by United Kingdom (-56.9%) and Germany (-48.8%)"),
        "expected updated runner-up ranking in:\n{text_after}"
    );
    assert!(
        text_after.contains("to 12.00 tonnes") && text_after.contains("+457."),
        "expected updated China figures in:\n{text_after}"
    );
    assert!(
        !text_after.contains("United Kingdom fell furthest"),
        "stale top ranking remained:\n{text_after}"
    );
    assert!(
        !text_after.contains("+302.1%"),
        "stale China percent remained:\n{text_after}"
    );

    let prepared_after = prepare_report(&ran.dir, false).expect("prepares after");
    assert_eq!(prepared_after.input_owned.charts.len(), 2);
    assert_ne!(
        prepared_after.input_owned.charts[0].png, prepared_before.input_owned.charts[0].png,
        "bar chart image must redraw after data mutation"
    );
    assert_ne!(
        prepared_after.input_owned.charts[1].png, prepared_before.input_owned.charts[1].png,
        "line chart image must redraw after data mutation"
    );
}

#[test]
fn failed_guard_blocks_export_pdf_unless_allowed() {
    let ran = ran_fixture("co2-per-capita");
    // Make Japan's 2024 value exceed its 1990 value (9.36 -> 12.50), tripping every_g7_below_1990.
    mutate_co2_per_capita(&ran.dir, &[("JPN", "2024", "12.500")]);
    let run_out = run_protocol(&ran.dir);
    assert!(
        run_out.succeeded,
        "severity: warn check must let arc run succeed"
    );

    let blocked = export(&["export-pdf", path_arg(&ran.dir)]);
    assert_eq!(
        code(&blocked),
        1,
        "failed guard must block default export-pdf"
    );
    let err = stderr(&blocked);
    assert!(err.contains("every_g7_below_1990"), "{err}");
    assert!(err.contains("1 row"), "{err}");
    assert!(
        err.contains(
            "The report claims every G7 country emits less CO2 per person than it did in 1990"
        ),
        "{err}"
    );
    assert!(
        !ran.dir.join("report.pdf").exists(),
        "refused export must not write report.pdf"
    );

    let allowed = export(&["export-pdf", path_arg(&ran.dir), "--allow-failed-guards"]);
    assert_eq!(code(&allowed), 0, "{}", stderr(&allowed));
    let pdf = std::fs::read(ran.dir.join("report.pdf")).expect("flagged PDF writes");
    let text = pdf_text(&pdf);
    let banner_at = text
        .find("failed premise check")
        .expect("top banner must appear in PDF");
    let callout_at = text
        .find("Premise failed · every_g7_below_1990 (1 row): The report claims every G7 country emits less CO2 per person than it did in 1990")
        .expect("inline failed-guard callout must appear in PDF");
    assert!(
        banner_at < callout_at,
        "top banner must precede inline guard callout:\n{text}"
    );
    assert!(
        text.contains("Japan (+33.6%)") && text.contains("12.5 33.6 2024"),
        "updated data values must still appear in flagged PDF:\n{text}"
    );
}

#[test]
fn failed_run_and_edited_step_refuse_export_pdf() {
    // 1. Edited SQL file after a green run must refuse export-pdf.
    let edited = ran_fixture("co2-per-capita");
    let change_sql = edited.dir.join("models/03_co2_per_capita_change.sql");
    let orig_sql = std::fs::read_to_string(&change_sql).expect("sql reads");
    std::fs::write(&change_sql, orig_sql.replace(", 1)", ", 0)")).expect("sql edits");
    let stale_out = export(&["export-pdf", path_arg(&edited.dir)]);
    assert_eq!(code(&stale_out), 1, "edited step must block export-pdf");
    assert!(
        stderr(&stale_out).contains("03_co2_per_capita_change.sql"),
        "{}",
        stderr(&stale_out)
    );
    assert!(!edited.dir.join("report.pdf").exists());

    // 2. Failed upstream SQL run after a prior green run must refuse export-pdf.
    let failed = ran_fixture("co2-per-capita");
    std::fs::write(
        failed.dir.join("models/02_clean_co2_per_capita.sql"),
        "CREATE OR REPLACE TABLE \"clean_co2_per_capita\" AS SELECT missing_col FROM raw_owid_co2",
    )
    .expect("breaks upstream model");
    let broken_run = run::arc_with_args(
        &Runner::at(env!("CARGO_BIN_EXE_brightfield-shell")),
        &failed.dir,
        &["run"],
    );
    assert!(
        !broken_run.succeeded,
        "broken upstream model must fail arc run"
    );
    let failed_out = export(&["export-pdf", path_arg(&failed.dir)]);
    assert_eq!(code(&failed_out), 1, "failed run must block export-pdf");
    let err = stderr(&failed_out);
    assert!(
        err.contains("did not succeed") && err.contains("clean_co2_per_capita"),
        "{err}"
    );
    assert!(!failed.dir.join("report.pdf").exists());
}

#[test]
fn custom_manifest_report_path_and_frontmatter_title() {
    let tmp = tempfile::Builder::new()
        .prefix("bf-custom-report-")
        .tempdir()
        .expect("temp dir");
    let dir = tmp.path().join("brief");
    std::fs::create_dir_all(dir.join("models")).expect("models");
    std::fs::create_dir_all(dir.join("charts")).expect("charts");
    std::fs::create_dir_all(dir.join("dashboards")).expect("dashboards");
    std::fs::create_dir_all(dir.join("reports")).expect("reports");

    std::fs::write(
        dir.join("arcform.yaml"),
        "\
name: custom_brief
engine: duckdb
engine_version: '>=1.0'
report: reports/co2-brief.md
steps:
  - name: emissions
    sql: models/emissions.sql
    description: Build summary table
",
    )
    .expect("manifest");
    std::fs::write(
        dir.join("models/emissions.sql"),
        "\
CREATE OR REPLACE TABLE emissions AS
SELECT * FROM (VALUES
  ('United Kingdom', -56.9),
  ('Germany', -48.8)
) AS t(country, change_pct);
",
    )
    .expect("sql");
    std::fs::write(
        dir.join("charts/change.yaml"),
        "\
title: Chart Default Title
plot:
  - mark: barX
    data: { from: emissions }
    x: change_pct
    y: country
width: 480
height: 220
",
    )
    .expect("chart");
    std::fs::write(
        dir.join("dashboards/overview.yaml"),
        "\
title: Dashboard Overview Title
hconcat:
  - chart: change
",
    )
    .expect("dashboard");
    std::fs::write(
        dir.join("reports/co2-brief.md"),
        "\
---
title: Custom G7 CO2 Brief
subtitle: Territorial Emissions Snapshot
provenance: false
---

Leading country: {{ tables.emissions[0].country }} ({{ tables.emissions[0].change_pct | +.1pp }}).

![Explicit Bar Caption](charts/change.yaml)

![](dashboards/overview.yaml)
",
    )
    .expect("custom report");

    run_protocol(&dir);
    let pdf_out = dir.join("brief.pdf");
    let out = export(&["export-pdf", path_arg(&dir), "--out", path_arg(&pdf_out)]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));

    let text = pdf_text(&std::fs::read(&pdf_out).expect("PDF reads"));
    let opening = text.get(..100).unwrap_or(&text);
    assert!(
        opening.starts_with("Custom G7 CO2 Brief")
            && opening.contains("Territorial Emissions Snapshot"),
        "expected frontmatter title and subtitle at start of PDF:\n{text}"
    );
    assert!(
        text.contains("Leading country: United Kingdom (-56.9%)"),
        "{text}"
    );
    assert!(text.contains("Explicit Bar Caption"), "{text}");
    assert!(text.contains("Dashboard Overview Title"), "{text}");
    assert!(
        !text.contains("Chart Default Title"),
        "explicit alt text should override chart YAML title:\n{text}"
    );
    assert!(
        !text.contains("How this was derived"),
        "provenance: false must suppress provenance appendix:\n{text}"
    );

    // Confined export from `.results/run-summary.json` + `.results/*.parquet` must succeed
    // without touching `.duckdb`.
    let results_dir = dir.join(".results");
    std::fs::create_dir_all(&results_dir).expect(".results dir");
    let summary = arc::spec::run_summary(&dir).expect("run summary builds");
    std::fs::write(
        results_dir.join("run-summary.json"),
        serde_json::to_string_pretty(&summary).expect("serialises"),
    )
    .expect("writes run-summary.json");
    let db = arc::spec::protocol_db_path(&dir).expect("db path");
    {
        let conn = duckdb::Connection::open_in_memory().expect("duckdb");
        conn.execute_batch(&format!(
            "ATTACH '{}' AS src (READ_ONLY); COPY src.emissions TO '{}' (FORMAT parquet);",
            db.display(),
            results_dir.join("emissions.parquet").display()
        ))
        .expect("exports parquet");
    }
    // Remove working db (or replace with unreadable bytes) to prove confined mode never opens it.
    std::fs::write(&db, b"corrupt database bytes not opened in confined mode").expect("poisons db");

    let confined_pdf = dir.join("confined.pdf");
    export_pdf_to(&dir, &confined_pdf, false, true).expect("confined export succeeds");
    let confined_text = pdf_text(&std::fs::read(&confined_pdf).expect("confined PDF reads"));
    assert!(
        confined_text.contains("Custom G7 CO2 Brief")
            && confined_text.contains("Leading country: United Kingdom (-56.9%)")
            && confined_text.contains("Dashboard Overview Title"),
        "{confined_text}"
    );

    // When `.duckdb` is absent and `.results/run-summary.json` is present, unconfined export
    // also falls back to `.results/` Parquet snapshots.
    std::fs::remove_file(&db).expect("removes poisoned db");
    let results_fallback_pdf = dir.join("results-fallback.pdf");
    export_pdf_to(&dir, &results_fallback_pdf, false, false)
        .expect("results fallback export succeeds");
    assert!(std::fs::read(&results_fallback_pdf)
        .expect("fallback PDF reads")
        .starts_with(b"%PDF"));
}
