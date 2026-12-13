//! A Protocol's report.md, set as Typst and compiled to a PDF: prose is printed
//! as written, each chart replaces its list item, wide tables turn the page and
//! no chart is split across two pages.

use std::io::Cursor;

use brightfield_report::{
    compile_pdf, compile_pdf_bound, preview_pages, preview_pages_bound, to_typst, to_typst_bound,
    BoundReportInput, BoundTable, ChartImage, GuardNotice, Provenance, ProvenanceAsset,
    ProvenanceStep, ReportInput, ReportSegment,
};

/// A PNG of `w` by `h` pixels, a flat mid-grey.
fn png(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(w, h, image::Rgba([128, 128, 128, 255]));
    let mut bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .expect("the PNG encodes");
    bytes
}

fn chart(path: &str, title: &str, w: u32, h: u32) -> ChartImage {
    ChartImage {
        path: path.to_string(),
        title: title.to_string(),
        png: png(w, h),
        width_px: w,
        height_px: h,
        note: None,
    }
}

fn input<'a>(markdown: &'a str, charts: &'a [ChartImage]) -> ReportInput<'a> {
    ReportInput {
        markdown,
        charts,
        notice: None,
        title: None,
        subtitle: None,
    }
}

/// The text a reader of the PDF would copy out of it, with runs of white space
/// made one space, so a line break the page made does not split a phrase.
fn pdf_text(pdf: &[u8]) -> String {
    let text = pdf_extract::extract_text_from_mem(pdf).expect("the PDF's text reads");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn typst_markup_in_prose_is_printed_literally() {
    // The Markdown escapes keep `*a*` and `_b_` from being emphasis, and the
    // code span holds the same characters again; neither may be read as Typst.
    let markdown = "Literal: # $5 \\*a\\* \\_b\\_ @c <d> [e] \\f ~ a // b\n\n\
                    In code: `# $5 *a* _b_ @c <d> [e] \\f`.\n";
    let source = to_typst(&input(markdown, &[]));
    for escaped in [
        "\\#", "\\$5", "\\*a\\*", "\\_b\\_", "\\@c", "\\<d\\>", "\\[e\\]", "\\\\f", "\\~", "\\/\\/",
    ] {
        assert!(
            source.contains(escaped),
            "{escaped} is not escaped:\n{source}"
        );
    }
    let pdf = compile_pdf(&input(markdown, &[])).expect("the report compiles");
    let text = pdf_text(&pdf);
    assert!(
        text.contains("Literal: # $5 *a* _b_ @c <d> [e] \\f ~ a // b"),
        "{text}"
    );
    assert!(text.contains("# $5 *a* _b_ @c <d> [e] \\f"), "{text}");
}

#[test]
fn charts_replace_their_list_items() {
    let markdown = "Some prose.\n\n## Charts\n\n\
                    Findings are checked against the Protocol's current database.\n\n\
                    - `panels/first.yaml`: The first chart\n\
                    - `panels/second.yaml`: The second chart\n\n\
                    ## Run\n\n- Run: `r1`\n";
    let charts = [
        chart("panels/first.yaml", "The first chart", 40, 20),
        chart("panels/second.yaml", "The second chart", 40, 20),
    ];
    let source = to_typst(&input(markdown, &charts));
    assert_eq!(source.matches("#bf-chart(").count(), 2, "{source}");
    assert!(!source.contains("first.yaml"), "{source}");
    assert!(!source.contains("second.yaml"), "{source}");
    assert!(source.contains("The first chart"), "{source}");
    let pdf = compile_pdf(&input(markdown, &charts)).expect("the report compiles");
    let text = pdf_text(&pdf);
    assert!(
        text.contains("The first chart") && text.contains("The second chart"),
        "{text}"
    );
    assert!(!text.contains("panels/first.yaml"), "{text}");
}

fn table(columns: usize) -> String {
    let header: Vec<String> = (0..columns).map(|c| format!("col {c}")).collect();
    let rule: Vec<&str> = (0..columns).map(|_| "---").collect();
    let row: Vec<String> = (0..columns).map(|c| format!("{}", c * 10)).collect();
    format!(
        "A table.\n\n| {} |\n| {} |\n| {} |\n",
        header.join(" | "),
        rule.join(" | "),
        row.join(" | ")
    )
}

#[test]
fn a_wide_table_goes_landscape() {
    let wide = table(10);
    let source = to_typst(&input(&wide, &[]));
    assert!(source.contains("flipped: true"), "{source}");
    compile_pdf(&input(&wide, &[])).expect("the wide table compiles");

    let narrow = table(6);
    let source = to_typst(&input(&narrow, &[]));
    assert!(!source.contains("flipped: true"), "{source}");
    assert!(source.contains("table("), "{source}");
}

#[test]
fn no_chart_is_split() {
    let mut markdown = String::from("Prose before the charts.\n\n## Charts\n\n");
    let mut charts = Vec::new();
    for i in 0..5 {
        let path = format!("panels/tall_{i}.yaml");
        markdown.push_str(&format!("- `{path}`: Tall chart {i}\n"));
        charts.push(chart(&path, &format!("Tall chart {i}"), 400, 900));
    }
    let source = to_typst(&input(&markdown, &charts));
    // Every chart is drawn by `bf-chart`, and its one picture is inside a
    // block that does not break.
    assert_eq!(source.matches("#bf-chart(").count(), 5, "{source}");
    let image_lines: Vec<&str> = source.lines().filter(|l| l.contains("image(")).collect();
    assert_eq!(image_lines.len(), 1, "{source}");
    assert!(
        image_lines[0].contains("block(breakable: false"),
        "a chart outside a non-breakable block: {}",
        image_lines[0]
    );
    let pdf = compile_pdf(&input(&markdown, &charts)).expect("the report compiles");
    assert!(pdf.starts_with(b"%PDF"));
    // Each is a page tall, so each has a page.
    let pages = preview_pages(&input(&markdown, &charts), 10.0).expect("the pages draw");
    assert_eq!(pages.len(), 5);
}

/// The number of pages `markdown` with `charts` sets on.
fn page_count(markdown: &str, charts: &[ChartImage]) -> usize {
    preview_pages(&input(markdown, charts), 10.0)
        .expect("the pages draw")
        .len()
}

#[test]
fn a_chart_shrinks_to_fit_the_room_left_before_it_moves() {
    // Prose that fills about half the page, then a chart whose full width
    // would be about 150mm tall: at 70% of its width it fits.
    let prose: String = (0..12)
        .map(|i| format!("Paragraph {i} of prose that takes up a line or two of the page before the chart.\n\n"))
        .collect();
    let markdown = format!("{prose}## Charts\n\n- `panels/a.yaml`: A chart\n");
    let fits = [chart("panels/a.yaml", "A chart", 600, 530)];
    assert_eq!(
        page_count(&markdown, &fits),
        1,
        "a chart that fits at 70% stays"
    );
    // One that would need to be narrower than 70% of its width moves on.
    let tall = [chart("panels/a.yaml", "A chart", 400, 900)];
    assert_eq!(
        page_count(&markdown, &tall),
        2,
        "a chart too tall for the room moves"
    );
}

#[test]
fn a_long_table_breaks_across_pages_and_keeps_its_rows() {
    let mut markdown = String::from("| country | year | value |\n| --- | --- | --- |\n");
    for i in 0..80 {
        markdown.push_str(&format!("| row {i} | {} | {}.5 |\n", 1990 + i, i * 3));
    }
    let source = to_typst(&input(&markdown, &[]));
    assert!(source.contains("table.header("), "{source}");
    assert!(!source.contains("breakable: false)[#set text"), "{source}");
    let text = pdf_text(&compile_pdf(&input(&markdown, &[])).expect("compiles"));
    assert!(text.contains("row 79"), "the last row is missing:\n{text}");
    assert!(page_count(&markdown, &[]) >= 2);
}

#[test]
fn a_wide_table_in_a_list_or_a_quote_stays_portrait() {
    let wide = table(10);
    let in_list: String = wide
        .lines()
        .map(|l| format!("   {l}\n"))
        .collect::<String>();
    let markdown = format!(
        "- An item\n\n{in_list}\n> {}\n",
        wide.lines().collect::<Vec<_>>().join("\n> ")
    );
    let source = to_typst(&input(&markdown, &[]));
    assert!(!source.contains("flipped: true"), "{source}");
    assert_eq!(source.matches("table(").count(), 2, "{source}");
    compile_pdf(&input(&markdown, &[])).expect("a nested wide table compiles");
}

#[test]
fn numbers_in_tables_are_kept_whole() {
    let markdown = "| a | b |\n| --- | --- |\n| x | -1,234.5 |\n";
    let source = to_typst(&input(markdown, &[]));
    assert!(source.contains("#box[\\-1,234\\.5]"), "{source}");
}

#[test]
fn markup_is_escaped_in_headings_list_items_and_table_cells() {
    let markdown = "## Costs # $5 @c [e]\n\n- item # $5 @c [e]\n\n| h # $5 | v |\n| --- | --- |\n| @c [e] | 1 |\n\n> quote # $5 @c\n";
    let text = pdf_text(&compile_pdf(&input(markdown, &[])).expect("compiles"));
    for wanted in [
        "Costs # $5 @c [e]",
        "item # $5 @c [e]",
        "h # $5",
        "@c [e]",
        "quote # $5 @c",
    ] {
        assert!(text.contains(wanted), "{wanted} is missing:\n{text}");
    }
}

#[test]
fn the_report_opens_with_its_title_and_the_pdf_carries_it() {
    let report = ReportInput {
        markdown: "Prose.\n",
        charts: &[],
        notice: None,
        title: Some("CO2 per capita"),
        subtitle: Some("Run finished 16 October 2026"),
    };
    let source = to_typst(&report);
    assert!(
        source.contains("#set document(title: \"CO2 per capita\")"),
        "{source}"
    );
    let pdf = compile_pdf(&report).expect("compiles");
    let text = pdf_text(&pdf);
    assert!(
        text.starts_with("CO2 per capita Run finished 16 October 2026"),
        "{text}"
    );
    let raw = String::from_utf8_lossy(&pdf);
    assert!(raw.contains("CO2 per capita"), "the title metadata");
}

#[test]
fn a_chart_note_is_set_under_its_caption() {
    let markdown = "## Charts\n\n- `panels/a.yaml`: A chart\n";
    let mut charts = [chart("panels/a.yaml", "A chart", 40, 20)];
    charts[0].note = Some("9 series share 8 colours, so colours repeat".to_string());
    let text = pdf_text(&compile_pdf(&input(markdown, &charts)).expect("compiles"));
    assert!(
        text.contains("A chart 9 series share 8 colours, so colours repeat"),
        "{text}"
    );
}

#[test]
fn the_run_section_sets_ids_and_hashes_small() {
    let markdown = "## Run\n\n- Run: `r1`\n- Assets, by content hash:\n  - `table:a`: 4922e56afe92c6acace11ca5305fd72e4e5c86eb6418d2faabb6cd8d58fe2f92\n";
    let source = to_typst(&input(markdown, &[]));
    assert!(source.contains("#bf-id(\"table:a\")"), "{source}");
    assert!(
        source.contains(
            "#bf-id(\"4922e56afe92c6acace11ca5305fd72e4e5c86eb6418d2faabb6cd8d58fe2f92\")"
        ),
        "{source}"
    );
    compile_pdf(&input(markdown, &[])).expect("compiles");
}

#[test]
fn package_imports_are_refused() {
    let markdown = "#import \"@preview/x:0.1.0\": *\n\nAnd prose after it.\n";
    let source = to_typst(&input(markdown, &[]));
    assert!(source.contains("\\#import"), "{source}");
    let pdf = compile_pdf(&input(markdown, &[])).expect("the report compiles");
    let text = pdf_text(&pdf);
    assert!(
        text.contains("#import") && text.contains("@preview/x:0.1.0"),
        "{text}"
    );
}

#[test]
fn a_check_line_fails_the_export() {
    let markdown =
        "## Charts\n\n- `panels/a.yaml`: A chart\n  - Check: a mark reads the column z\n";
    let charts = [chart("panels/a.yaml", "A chart", 40, 20)];
    let err = compile_pdf(&input(markdown, &charts)).expect_err("a Check line fails");
    assert!(err.contains("panels/a.yaml"), "{err}");
    assert!(err.contains("a mark reads the column z"), "{err}");
}

#[test]
fn the_notice_sits_above_the_charts_heading() {
    let markdown = "Prose.\n\n## Charts\n\n- `panels/a.yaml`: A chart\n";
    let charts = [chart("panels/a.yaml", "A chart", 40, 20)];
    let notice = "These charts read the Protocol's tables as they are now. `t1` changed since the run this report describes (`r1`).";
    let report = ReportInput {
        markdown,
        charts: &charts,
        notice: Some(notice),
        title: None,
        subtitle: None,
    };
    let source = to_typst(&report);
    let notice_at = source.find("changed since the run").expect("the notice");
    let heading_at = source.find("Charts").expect("the heading");
    assert!(notice_at < heading_at, "{source}");
    let text = pdf_text(&compile_pdf(&report).expect("compiles"));
    assert!(text.contains("changed since the run"), "{text}");
}

#[test]
fn previews_are_one_png_per_page() {
    let markdown = "Prose.\n";
    let pages = preview_pages(&input(markdown, &[]), 72.0).expect("the pages render");
    assert_eq!(pages.len(), 1);
    let page = image::load_from_memory(&pages[0]).expect("a PNG");
    // A4 at 72 pixels to the inch is 595 by 842 points, one pixel each.
    assert_eq!((page.width(), page.height()), (595, 842));
}

fn bound_input<'a>(
    segments: &'a [ReportSegment],
    charts: &'a [ChartImage],
) -> BoundReportInput<'a> {
    BoundReportInput {
        segments,
        charts,
        banner: None,
        title: None,
        subtitle: None,
        provenance: None,
    }
}

#[test]
fn renders_inline_charts_tables_failed_guard_callout_and_provenance() {
    let mut change_chart = chart("charts/change.yaml", "Default chart title", 40, 20);
    change_chart.note = Some("Colours repeat".to_string());
    let trend_chart = chart("panels/trend.yaml", "Trend since 1990", 40, 20);
    let charts = [change_chart, trend_chart];

    let table_7 = BoundTable {
        name: "summary_7".to_string(),
        columns: (0..7).map(|i| format!("col_{i}")).collect(),
        numeric_columns: vec![false, true, true, true, true, true, true],
        rows: vec![
            vec![
                "GBR".into(),
                "-56.9".into(),
                "1".into(),
                "2".into(),
                "3".into(),
                "4".into(),
                "5".into(),
            ],
            vec![
                "DEU".into(),
                "-41.2".into(),
                "6".into(),
                "7".into(),
                "8".into(),
                "9".into(),
                "10".into(),
            ],
        ],
        total_rows: 10,
        truncated: true,
    };

    let table_10 = BoundTable {
        name: "wide_10".to_string(),
        columns: (0..10).map(|i| format!("w_{i}")).collect(),
        numeric_columns: vec![false; 10],
        rows: vec![(0..10).map(|i| format!("val_{i}")).collect()],
        total_rows: 1,
        truncated: false,
    };

    let segments = [
        ReportSegment::Markdown("## Overview\n\nHeadline text.\n".to_string()),
        ReportSegment::Chart {
            path: "charts/change.yaml".to_string(),
            caption: "Custom inline caption".to_string(),
        },
        ReportSegment::Chart {
            path: "panels/trend.yaml".to_string(),
            caption: String::new(),
        },
        ReportSegment::Table(table_7),
        ReportSegment::Table(table_10),
        ReportSegment::Guarded {
            failed: Vec::new(),
            children: vec![ReportSegment::Markdown(
                "Passing claim stays clean.\n".to_string(),
            )],
        },
        ReportSegment::Guarded {
            failed: vec![GuardNotice {
                name: "every_g7_below_1990".to_string(),
                risk: "G7 claim broken".to_string(),
                rows_returned: Some(1),
                not_run: false,
            }],
            children: vec![ReportSegment::Markdown(
                "Guarded prose still renders.\n".to_string(),
            )],
        },
    ];

    let provenance = Provenance {
        run_id: "run_42".to_string(),
        finished: Some("2026-10-16T21:15:10Z".to_string()),
        outcome: "success".to_string(),
        steps: vec![ProvenanceStep {
            name: "build_summary".to_string(),
            description: Some("Summarise emissions".to_string()),
            state: "ok".to_string(),
            made: vec!["table:summary_7".to_string()],
        }],
        assets: vec![
            ProvenanceAsset {
                id: "table:summary_7".to_string(),
                hash: Some("abcd1234".to_string()),
            },
            ProvenanceAsset {
                id: "table:unhashed".to_string(),
                hash: None,
            },
        ],
    };

    let input = BoundReportInput {
        segments: &segments,
        charts: &charts,
        banner: Some("Exported with 1 failed premise check."),
        title: Some("CO2 Summary"),
        subtitle: Some("Run finished 16 October 2026"),
        provenance: Some(&provenance),
    };

    let source = to_typst_bound(&input);
    assert!(
        source.contains("#set document(title: \"CO2 Summary\")"),
        "{source}"
    );
    assert!(source.contains("#bf-notice["), "{source}");
    assert_eq!(source.matches("#bf-chart(").count(), 2, "{source}");
    assert!(source.contains("Custom inline caption"), "{source}");
    assert!(!source.contains("Default chart title"), "{source}");
    assert!(source.contains("Trend since 1990"), "{source}");
    assert!(source.contains("#set text(size: 8pt)"), "{source}");
    assert_eq!(source.matches("flipped: true").count(), 1, "{source}");
    assert_eq!(source.matches("#bf-guard-failed(").count(), 1, "{source}");
    assert!(source.contains("How this was derived"), "{source}");

    let pdf = compile_pdf_bound(&input).expect("bound report compiles");
    assert!(pdf.starts_with(b"%PDF"));
    let text = pdf_text(&pdf);
    for wanted in [
        "CO2 Summary",
        "Run finished 16 October 2026",
        "Exported with 1 failed premise check.",
        "Overview",
        "Headline text.",
        "Custom inline caption",
        "Colours repeat",
        "Trend since 1990",
        "Showing first 2 of 10 rows from summary_7.",
        "Passing claim stays clean.",
        "Premise failed · every_g7_below_1990 (1 row): G7 claim broken",
        "Guarded prose still renders.",
        "How this was derived",
        "build_summary",
        "Summarise emissions",
        "table:summary_7",
        "Run",
        "run_42",
        "2026-10-16T21:15:10Z",
        "success",
        "abcd1234",
        "not measured",
    ] {
        assert!(text.contains(wanted), "{wanted} missing from:\n{text}");
    }

    let pages = preview_pages_bound(&input, 72.0).expect("bound preview pages render");
    assert!(
        pages.len() >= 2,
        "expected multiple pages for landscape table"
    );
    for page in &pages {
        image::load_from_memory(page).expect("preview page is valid PNG");
    }
}

#[test]
fn escapes_hostile_typst_and_markdown_characters_in_bound_data() {
    let hostile = "#set text(fill: red)\n[bracket] $math$ \\ *bold* |pipe|";
    let charts = [chart("charts/hostile.yaml", "Fallback", 40, 20)];
    let table = BoundTable {
        name: format!("tbl {hostile}"),
        columns: vec![format!("col {hostile}"), "other".to_string()],
        numeric_columns: vec![false, false],
        rows: vec![vec![hostile.to_string(), "ok".to_string()]],
        total_rows: 2,
        truncated: true,
    };
    let segments = [
        ReportSegment::Table(table),
        ReportSegment::Chart {
            path: "charts/hostile.yaml".to_string(),
            caption: hostile.to_string(),
        },
        ReportSegment::Guarded {
            failed: vec![GuardNotice {
                name: "guard_hostile".to_string(),
                risk: hostile.to_string(),
                rows_returned: Some(2),
                not_run: false,
            }],
            children: vec![ReportSegment::Markdown("Body.\n".to_string())],
        },
    ];
    let provenance = Provenance {
        run_id: "r_hostile".to_string(),
        finished: Some(hostile.to_string()),
        outcome: hostile.to_string(),
        steps: vec![ProvenanceStep {
            name: "step_hostile".to_string(),
            description: Some(hostile.to_string()),
            state: "ok".to_string(),
            made: vec![hostile.to_string()],
        }],
        assets: Vec::new(),
    };
    let input = BoundReportInput {
        segments: &segments,
        charts: &charts,
        banner: Some(hostile),
        title: Some(hostile),
        subtitle: Some(hostile),
        provenance: Some(&provenance),
    };

    let source = to_typst_bound(&input);
    // Check every occurrence of `#set text(fill: red)` in non-metadata lines:
    // each one must be backslash-escaped (`\#set text(fill: red)`), never bare.
    for line in source.lines() {
        if line.starts_with("#set document(") {
            continue;
        }
        for (idx, _) in line.match_indices("#set text(fill: red)") {
            assert!(
                idx > 0 && line.as_bytes()[idx - 1] == b'\\',
                "unescaped Typst call in line:\n{line}"
            );
        }
    }
    assert!(
        source.contains("\\#set text(fill: red)"),
        "expected escaped Typst directive in source:\n{source}"
    );

    let pdf = compile_pdf_bound(&input).expect("hostile bound data compiles cleanly");
    let text = pdf_text(&pdf);
    let expected = "#set text(fill: red) [bracket] $math$ \\ *bold* |pipe|";
    assert!(
        text.matches(expected).count() >= 5,
        "expected literal hostile text across fields in:\n{text}"
    );
}

#[test]
fn non_yaml_markdown_images_keep_plain_alt_text() {
    let segments = [ReportSegment::Markdown(
        "Before ![Logo](assets/logo.png) and ![Badge](https://example.org/badge.svg) after.\n"
            .to_string(),
    )];
    let input = bound_input(&segments, &[]);
    let source = to_typst_bound(&input);
    assert!(!source.contains("assets/logo.png"), "{source}");
    assert!(!source.contains("badge.svg"), "{source}");
    let pdf = compile_pdf_bound(&input).expect("offline compilation succeeds");
    let text = pdf_text(&pdf);
    assert!(text.contains("Before Logo and Badge after."), "{text}");
}

#[test]
fn missing_bound_chart_fails_cleanly() {
    let segments = [ReportSegment::Guarded {
        failed: Vec::new(),
        children: vec![ReportSegment::Chart {
            path: "charts/missing.yaml".to_string(),
            caption: "Missing".to_string(),
        }],
    }];
    let err = compile_pdf_bound(&bound_input(&segments, &[])).expect_err("missing chart must fail");
    assert!(err.contains("charts/missing.yaml"), "{err}");
    let err_preview =
        preview_pages_bound(&bound_input(&segments, &[]), 72.0).expect_err("preview must fail");
    assert!(err_preview.contains("charts/missing.yaml"), "{err_preview}");
}

#[test]
fn wide_bound_table_inside_failed_guard_stays_portrait_and_compiles() {
    let wide = BoundTable {
        name: "wide_guarded".to_string(),
        columns: (0..10).map(|i| format!("c{i}")).collect(),
        numeric_columns: vec![false; 10],
        rows: vec![(0..10).map(|i| format!("v{i}")).collect()],
        total_rows: 1,
        truncated: false,
    };
    let segments = [ReportSegment::Guarded {
        failed: vec![GuardNotice {
            name: "g_wide".to_string(),
            risk: "Wide table inside failed guard".to_string(),
            rows_returned: Some(3),
            not_run: false,
        }],
        children: vec![ReportSegment::Table(wide)],
    }];
    let input = bound_input(&segments, &[]);
    let source = to_typst_bound(&input);
    assert!(
        !source.contains("flipped: true"),
        "a wide table inside a failed guard block must not emit #page(flipped: true):\n{source}"
    );
    let pdf = compile_pdf_bound(&input).expect("wide table inside failed guard compiles");
    let text = pdf_text(&pdf);
    assert!(text.contains("(3 rows)"), "{text}");
    assert!(text.contains("v9"), "{text}");
}

#[test]
fn not_run_and_nested_guards_render_cleanly() {
    let segments = [ReportSegment::Guarded {
        failed: vec![
            GuardNotice {
                name: "unrun_with_risk".to_string(),
                risk: "Check skipped".to_string(),
                rows_returned: None,
                not_run: true,
            },
            GuardNotice {
                name: "unrun_no_risk".to_string(),
                risk: String::new(),
                rows_returned: None,
                not_run: true,
            },
        ],
        children: vec![ReportSegment::Guarded {
            failed: vec![GuardNotice {
                name: "inner_check".to_string(),
                risk: "Inner broke".to_string(),
                rows_returned: Some(2),
                not_run: false,
            }],
            children: vec![ReportSegment::Markdown("Nested body.\n".to_string())],
        }],
    }];
    let input = bound_input(&segments, &[]);
    let pdf = compile_pdf_bound(&input).expect("nested and not_run guards compile");
    let text = pdf_text(&pdf);
    assert!(
        text.contains("Premise failed · unrun_with_risk (not run): Check skipped"),
        "{text}"
    );
    assert!(
        text.contains("Premise failed · unrun_no_risk (not run)"),
        "{text}"
    );
    assert!(
        text.contains("Premise failed · inner_check (2 rows): Inner broke"),
        "{text}"
    );
    assert!(text.contains("Nested body."), "{text}");
}

#[test]
fn legacy_headings_in_bound_markdown_stay_ordinary_headings() {
    let segments = [ReportSegment::Markdown(
        "## Charts\n\n- `panels/x.yaml`: Not replaced\n\n## Run\n\n- `table:a`: 4922e56afe92c6acace11ca5305fd72e4e5c86eb6418d2faabb6cd8d58fe2f92\n".to_string(),
    )];
    let input = bound_input(&segments, &[]);
    let source = to_typst_bound(&input);
    assert!(!source.contains("#bf-chart("), "{source}");
    assert!(!source.contains("#bf-id("), "{source}");
    let pdf = compile_pdf_bound(&input).expect("compiles without needing panels/x.yaml");
    let text = pdf_text(&pdf);
    assert!(text.contains("panels/x.yaml"), "{text}");
    assert!(text.contains("Not replaced"), "{text}");
}

#[test]
fn extra_hostile_typst_tokens_compile_and_print_literally() {
    let hostile = "1. = Heading <lbl> @ref `raw` ~ // comment \"quoted\"";
    let segments = [
        ReportSegment::Table(BoundTable {
            name: hostile.to_string(),
            columns: vec![hostile.to_string()],
            numeric_columns: vec![false],
            rows: vec![vec![hostile.to_string()]],
            total_rows: 1,
            truncated: false,
        }),
        ReportSegment::Guarded {
            failed: vec![GuardNotice {
                name: "g".to_string(),
                risk: hostile.to_string(),
                rows_returned: Some(1),
                not_run: false,
            }],
            children: vec![ReportSegment::Markdown(format!("{hostile}\n"))],
        },
    ];
    let input = BoundReportInput {
        segments: &segments,
        charts: &[],
        banner: Some(hostile),
        title: Some(hostile),
        subtitle: Some(hostile),
        provenance: Some(&Provenance {
            run_id: hostile.to_string(),
            finished: Some(hostile.to_string()),
            outcome: hostile.to_string(),
            steps: vec![ProvenanceStep {
                name: hostile.to_string(),
                description: Some(hostile.to_string()),
                state: hostile.to_string(),
                made: vec![hostile.to_string()],
            }],
            assets: vec![ProvenanceAsset {
                id: hostile.to_string(),
                hash: Some(hostile.to_string()),
            }],
        }),
    };
    let pdf = compile_pdf_bound(&input).expect("extra hostile tokens compile");
    let text = pdf_text(&pdf);
    assert!(text.contains("= Heading <lbl> @ref"), "{text}");
    assert!(text.contains("// comment"), "{text}");
}

#[test]
fn guarded_chart_and_long_bound_table_compile_across_pages() {
    let charts = [chart("charts/in_guard.yaml", "Inside guard", 40, 20)];
    let long_table = BoundTable {
        name: "long_tbl".to_string(),
        columns: vec!["country".to_string(), "value".to_string()],
        numeric_columns: vec![false, true],
        rows: (0..80)
            .map(|i| vec![format!("row {i}"), format!("{}.5", i * 3)])
            .collect(),
        total_rows: 80,
        truncated: false,
    };
    let segments = [
        ReportSegment::Guarded {
            failed: vec![GuardNotice {
                name: "guard_chart".to_string(),
                risk: "Chart premise failed".to_string(),
                rows_returned: Some(1),
                not_run: false,
            }],
            children: vec![ReportSegment::Chart {
                path: "charts/in_guard.yaml".to_string(),
                caption: String::new(),
            }],
        },
        ReportSegment::Table(long_table),
    ];
    let input = bound_input(&segments, &charts);
    let pdf = compile_pdf_bound(&input).expect("guarded chart and long table compile");
    let text = pdf_text(&pdf);
    assert!(text.contains("Inside guard"), "{text}");
    assert!(text.contains("row 79"), "{text}");
    let pages = preview_pages_bound(&input, 10.0).expect("previews render");
    assert!(pages.len() >= 2, "expected multi-page long bound table");
}
