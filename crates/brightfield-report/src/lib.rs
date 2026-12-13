//! A Protocol's `report.md`, typeset to PDF with each chart it lists drawn in
//! its place.
//!
//! arc writes a report as an agent's prose followed by sections of its own,
//! one of which, `## Charts`, lists each panel as `` - `panels/<file>`: <title> ``.
//! This crate turns the Markdown into Typst source ([`to_typst`]), replacing
//! each such item with its title, set as a caption, above the chart's picture,
//! and compiles the source to a PDF ([`compile_pdf`]) or to one PNG per page
//! ([`preview_pages`]).
//!
//! The pictures come from the caller: this crate knows nothing of panels,
//! databases or the GPU. It compiles offline, in a world holding the fonts
//! bundled with `meridian-design` and the pictures, and nothing else.
//!
//! The page is A4 portrait, set in 11pt Inter with Inter SemiBold headings and
//! numbered at the foot. Markdown emphasis is set in Inter Medium, because no
//! italic Inter is bundled, strong emphasis in Inter Bold, and code in
//! JetBrains Mono. A table is set at 9pt, or 8pt from 7 columns, with numbers
//! right-aligned and kept whole; it breaks across pages with its header
//! repeated, and one of 10 columns or more at the top level of the report goes
//! on a landscape page of its own.
//!
//! A chart is never split across pages. One that does not fit the room left
//! on a page is drawn smaller to fit, down to 70% of its full size, and moves
//! to the next page only when even that does not fit.

mod markdown;
mod world;

use std::sync::LazyLock;

use typst::diag::SourceDiagnostic;
use typst::ecow::EcoVec;
use typst::utils::Scalar;
use typst_layout::PagedDocument;

use world::ReportWorld;

/// One failed or unrun narrative guard check surfaced in a bound report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuardNotice {
    /// The check step's name in `arcform.yaml`.
    pub name: String,
    /// The check's `risk:` sentence describing what the premise failure means.
    pub risk: String,
    /// Violating rows returned when the check ran and failed.
    pub rows_returned: Option<u64>,
    /// True when the check did not run in the latest Protocol run.
    pub not_run: bool,
}

/// A resolved Protocol table embedded inline in a bound report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoundTable {
    /// The Protocol table name.
    pub name: String,
    /// Column headers in display order.
    pub columns: Vec<String>,
    /// Whether each column holds numeric data (right-aligned when true).
    pub numeric_columns: Vec<bool>,
    /// Formatted cell values per row.
    pub rows: Vec<Vec<String>>,
    /// Total row count before any `limit=` truncation.
    pub total_rows: usize,
    /// True when `rows.len() < total_rows` because a row cap was applied.
    pub truncated: bool,
}

/// One resolved segment of a bound Protocol report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReportSegment {
    /// Prose markdown already resolved for `{{ ... }}` slots.
    Markdown(String),
    /// An inline table expanded from `{{ table(...) }}`.
    Table(BoundTable),
    /// An inline chart embed (`charts/*.yaml`, `dashboards/*.yaml`, or `panels/*.yaml`).
    Chart {
        /// Protocol-relative chart path matching [`ChartImage::path`].
        path: String,
        /// Explicit caption from the report; empty falls back to [`ChartImage::title`].
        caption: String,
    },
    /// A narrative claim guarded by one or more `check:` steps.
    Guarded {
        /// Failed or unrun checks; empty when all checks passed.
        failed: Vec<GuardNotice>,
        /// Resolved child segments inside the guard span.
        children: Vec<ReportSegment>,
    },
}

/// One step recorded in the latest run's provenance appendix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProvenanceStep {
    /// Step name.
    pub name: String,
    /// Optional step description from `arcform.yaml`.
    pub description: Option<String>,
    /// Step outcome state (such as `ok` or `warn`).
    pub state: String,
    /// Outputs made by this step.
    pub made: Vec<String>,
}

/// One asset's content hash recorded for the run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProvenanceAsset {
    /// Asset identifier (such as `table:co2`).
    pub id: String,
    /// Hex content hash, or `None` when not measured.
    pub hash: Option<String>,
}

/// Provenance metadata rendered at the end of a bound report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Provenance {
    /// Identifier of the latest run.
    pub run_id: String,
    /// ISO-8601 timestamp when the run finished, if recorded.
    pub finished: Option<String>,
    /// Overall run outcome.
    pub outcome: String,
    /// Ordered steps executed by the run.
    pub steps: Vec<ProvenanceStep>,
    /// Assets produced or tracked by the run.
    pub assets: Vec<ProvenanceAsset>,
}

/// What a bound report is made from.
#[derive(Clone, Copy, Debug)]
pub struct BoundReportInput<'a> {
    /// Ordered resolved report segments.
    pub segments: &'a [ReportSegment],
    /// Rendered pictures for each referenced chart.
    pub charts: &'a [ChartImage],
    /// Optional top-of-page-1 notice banner.
    pub banner: Option<&'a str>,
    /// Heading the report opens with, and the PDF's document title.
    pub title: Option<&'a str>,
    /// Line set small under the opening heading.
    pub subtitle: Option<&'a str>,
    /// Optional run provenance appendix (`How this was derived` and `Run`).
    pub provenance: Option<&'a Provenance>,
}

/// One chart's picture, for the item in the report's Charts section that
/// names its panel.
#[derive(Clone, Debug)]
pub struct ChartImage {
    /// The panel file the item names, as `panels/x.yaml`.
    pub path: String,
    /// The title set as the chart's caption.
    pub title: String,
    /// The picture, PNG-encoded.
    pub png: Vec<u8>,
    /// The picture's width in pixels.
    pub width_px: u32,
    /// The picture's height in pixels.
    pub height_px: u32,
    /// A note set small under the caption, such as the chart's own warning
    /// that its colours repeat.
    pub note: Option<String>,
}

/// What a report is made from.
#[derive(Clone, Copy, Debug)]
pub struct ReportInput<'a> {
    /// The text of `report.md`.
    pub markdown: &'a str,
    /// The charts' pictures. A chart the report lists that is not here stays
    /// the list item it was in [`to_typst`], and fails [`compile_pdf`].
    pub charts: &'a [ChartImage],
    /// A note set in a shaded block above the Charts heading, as Markdown.
    pub notice: Option<&'a str>,
    /// The heading the report opens with, and the PDF's title.
    pub title: Option<&'a str>,
    /// A line set small under the opening heading.
    pub subtitle: Option<&'a str>,
}

/// What the `## Run` section of a report says about the run it describes,
/// less the run's id, which arc reads (`arc::spec::report_run`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReportedRun {
    /// When the run finished, as arc wrote it.
    pub finished: Option<String>,
    /// Each table the run made, with its content hash; `None` where arc wrote
    /// that it was not measured.
    pub tables: std::collections::BTreeMap<String, Option<String>>,
}

/// What the `## Run` section of `markdown` says: when the run finished, and
/// the content hash of each table it made.
#[must_use]
pub fn reported_run(markdown: &str) -> ReportedRun {
    markdown::reported_run(markdown)
}

/// A chart the report's Charts section lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedChart {
    /// The panel file, as `panels/x.yaml`.
    pub path: String,
    /// The title the list item gives it.
    pub title: String,
    /// The text of each `Check:` line under the item, without the word: the
    /// findings arc's panel check made when it wrote the report.
    pub checks: Vec<String>,
}

/// The charts the `## Charts` section of `markdown` lists, in order, with any
/// `Check:` lines under each.
#[must_use]
pub fn listed_charts(markdown: &str) -> Vec<ListedChart> {
    markdown::listed_charts(markdown)
}

/// The path in the Typst world of the picture of `input.charts[index]`.
fn chart_file(index: usize) -> String {
    format!("/chart-{index}.png")
}

/// Callout palette resolved from `meridian-design` light tokens.
fn guard_callout_tokens() -> (
    meridian_design::colour::Rgba,
    meridian_design::colour::Rgba,
    meridian_design::colour::Rgba,
) {
    let sem = meridian_design::semantic(false);
    let fill = meridian_design::scales::AMBER_LIGHT[1];
    let border = sem.role(meridian_design::Role::Danger).border.base;
    let header_ink = meridian_design::scales::AMBER_LIGHT[10];
    (fill, border, header_ink)
}

/// The settings every report starts with: the page, the type and the styles
/// of headings, code, quotes, notices and failed-guard callouts.
static PREAMBLE: LazyLock<String> = LazyLock::new(|| {
    let (guard_fill, guard_border, guard_header) = guard_callout_tokens();
    format!(
        r##"#set page(
  paper: "a4",
  margin: (x: 20mm, top: 20mm, bottom: 22mm),
  footer: context align(center, text(size: 8.5pt, fill: rgb("#6b737b"), counter(page).display())),
)
#set text(font: "Inter", size: 11pt, lang: "en", region: "gb", fill: rgb("#1d2125"))
#set par(leading: 0.62em, spacing: 1.05em)
#show heading: set text(weight: "semibold")
#show heading: set block(above: 1.5em, below: 0.75em)
#show heading.where(level: 1): set text(size: 17pt)
#show heading.where(level: 2): set text(size: 13.5pt)
#show heading.where(level: 3): set text(size: 11.5pt)
#show raw: set text(font: "JetBrains Mono")
#show raw.where(block: false): set text(size: 1.125em)
#show raw.where(block: true): set block(fill: rgb("#f4f5f6"), inset: 8pt, radius: 3pt, width: 100%)
#show quote.where(block: true): set block(inset: (left: 10pt), stroke: (left: 2pt + rgb("#c8ccd0")))
#set list(indent: 0.4em, body-indent: 0.6em)
#set enum(indent: 0.4em, body-indent: 0.6em)
#let bf-id(id) = text(size: 7.5pt, fill: rgb("#4a5259"), raw(id))
#let bf-notice(body) = block(breakable: true, width: 100%, below: 1.2em, fill: rgb("#f1f3f5"), inset: (x: 10pt, y: 8pt), radius: 3pt, body)
#let bf-guard-failed(header, body) = block(
  breakable: true,
  width: 100%,
  above: 1.0em,
  below: 1.2em,
  fill: rgb("{fill}"),
  stroke: (left: 3pt + rgb("{border}")),
  inset: (x: 10pt, y: 8pt),
  radius: (right: 3pt),
  {{
    block(below: 0.45em, text(weight: "bold", size: 9.5pt, fill: rgb("{header_ink}"), header))
    body
  }},
)
#let bf-chart(caption, note, path, ratio) = context {{
  let full = 170mm
  let head = block(width: 100%, {{
    text(weight: "semibold", size: 10.5pt, caption)
    if note != none {{ linebreak(); text(size: 8.5pt, fill: rgb("#6b737b"), note) }}
  }})
  let head-h = measure(head, width: full).height + 6pt
  let height = calc.min(full * ratio, 225mm)
  let room = 297mm - 22mm - here().position().y
  let width = if head-h + height <= room {{ height / ratio }} else if head-h + 0.7 * height <= room {{ (room - head-h) / ratio }} else {{ height / ratio }}
  block(breakable: false, width: 100%, below: 1.6em, {{ head; v(6pt); align(center, image(path, width: width)) }})
}}

"##,
        fill = guard_fill.hex(),
        border = guard_border.hex(),
        header_ink = guard_header.hex(),
    )
});

fn append_document_header(source: &mut String, title: Option<&str>, subtitle: Option<&str>) {
    if title.is_none() && subtitle.is_none() {
        return;
    }
    if let Some(title) = title {
        source.push_str(&format!(
            "#set document(title: {})\n#block(below: 0.6em)[#text(size: 20pt, weight: \"semibold\")[{}]];\n",
            markdown::string_literal(title),
            markdown::escape(title)
        ));
    }
    if let Some(subtitle) = subtitle {
        source.push_str(&format!(
            "#block(above: 0pt)[#text(size: 10pt, fill: rgb(\"#6b737b\"))[{}]];\n",
            markdown::escape(subtitle)
        ));
    }
    source.push_str("#v(1em)\n\n");
}

/// The Typst source for the report: the preamble, then the Markdown as Typst
/// markup with every character of its text escaped, each listed chart that
/// `input.charts` holds in place of its list item, and the notice above the
/// Charts heading.
#[must_use]
pub fn to_typst(input: &ReportInput) -> String {
    let mut source = PREAMBLE.clone();
    if let Some(title) = input.title {
        append_document_header(&mut source, Some(title), input.subtitle);
    }
    source.push_str(&markdown::body(input.markdown, input.charts, input.notice));
    source
}

/// The Typst source for a bound Protocol report.
#[must_use]
pub fn to_typst_bound(input: &BoundReportInput<'_>) -> String {
    let mut source = PREAMBLE.clone();
    append_document_header(&mut source, input.title, input.subtitle);
    if let Some(banner) = input.banner {
        source.push_str(&markdown::render_banner(banner));
    }
    source.push_str(&markdown::render_segments(
        input.segments,
        input.charts,
        false,
    ));
    if let Some(provenance) = input.provenance {
        source.push_str(&markdown::render_provenance(provenance));
    }
    source
}

/// Collect chart paths referenced in `segments` that have no image in `charts`.
fn missing_chart_problems(
    segments: &[ReportSegment],
    charts: &[ChartImage],
    problems: &mut Vec<String>,
) {
    for segment in segments {
        match segment {
            ReportSegment::Chart { path, .. } => {
                if !charts.iter().any(|c| c.path == *path) {
                    let message =
                        format!("{path}: report references the chart, and it was not drawn");
                    if !problems.contains(&message) {
                        problems.push(message);
                    }
                }
            }
            ReportSegment::Guarded { children, .. } => {
                missing_chart_problems(children, charts, problems);
            }
            ReportSegment::Markdown(_) | ReportSegment::Table(_) => {}
        }
    }
}

/// The problems that keep the report from being set: a `Check:` line under a
/// chart, or a listed chart with no picture. Each line names the panel file.
fn listing_problems(input: &ReportInput) -> Vec<String> {
    let mut problems = Vec::new();
    for listed in listed_charts(input.markdown) {
        for check in &listed.checks {
            problems.push(format!(
                "{}: report.md says Check: {check}; fix the panel and write the report again",
                listed.path
            ));
        }
        if listed.checks.is_empty() && !input.charts.iter().any(|c| c.path == listed.path) {
            problems.push(format!(
                "{}: report.md lists the chart, and it was not drawn",
                listed.path
            ));
        }
    }
    problems
}

fn diagnostics(errors: &EcoVec<SourceDiagnostic>) -> String {
    errors
        .iter()
        .map(|e| e.message.to_string())
        .collect::<Vec<_>>()
        .join("; ")
}

fn compile_typst_source(source: String, charts: &[ChartImage]) -> Result<PagedDocument, String> {
    let files = charts
        .iter()
        .enumerate()
        .map(|(i, chart)| (chart_file(i), chart.png.clone()))
        .collect();
    let world = ReportWorld::new(source, files);
    typst::compile::<PagedDocument>(&world)
        .output
        .map_err(|errors| format!("the report could not be set: {}", diagnostics(&errors)))
}

/// The report laid out as pages.
fn layout(input: &ReportInput) -> Result<PagedDocument, String> {
    let problems = listing_problems(input);
    if !problems.is_empty() {
        return Err(problems.join("\n"));
    }
    compile_typst_source(to_typst(input), input.charts)
}

fn layout_bound(input: &BoundReportInput<'_>) -> Result<PagedDocument, String> {
    let mut problems = Vec::new();
    missing_chart_problems(input.segments, input.charts, &mut problems);
    if !problems.is_empty() {
        return Err(problems.join("\n"));
    }
    compile_typst_source(to_typst_bound(input), input.charts)
}

fn write_pdf(document: &PagedDocument) -> Result<Vec<u8>, String> {
    typst_pdf::pdf(document, &typst_pdf::PdfOptions::default())
        .map_err(|errors| format!("the PDF could not be written: {}", diagnostics(&errors)))
}

fn render_pages(document: &PagedDocument, ppi: f32) -> Result<Vec<Vec<u8>>, String> {
    let options = typst_render::RenderOptions {
        pixel_per_pt: Scalar::new(f64::from(ppi) / 72.0),
        render_bleed: false,
    };
    document
        .pages()
        .iter()
        .map(|page| {
            typst_render::render(page, &options)
                .encode_png()
                .map_err(|e| format!("a page could not be encoded as PNG: {e}"))
        })
        .collect()
}

/// The report as a PDF.
///
/// # Errors
///
/// A `Check:` line under a chart in the Charts section, a listed chart with no
/// picture, or Typst's own errors; the lines are joined with newlines, and
/// each about a chart starts with its panel file.
pub fn compile_pdf(input: &ReportInput) -> Result<Vec<u8>, String> {
    let document = layout(input)?;
    write_pdf(&document)
}

/// A bound report as a PDF.
///
/// # Errors
///
/// A referenced chart with no matching [`ChartImage`], or Typst's own errors.
pub fn compile_pdf_bound(input: &BoundReportInput<'_>) -> Result<Vec<u8>, String> {
    let document = layout_bound(input)?;
    write_pdf(&document)
}

/// Each page of the report as a PNG, at `ppi` pixels to the inch.
///
/// # Errors
///
/// As [`compile_pdf`], or a page that could not be encoded.
pub fn preview_pages(input: &ReportInput, ppi: f32) -> Result<Vec<Vec<u8>>, String> {
    let document = layout(input)?;
    render_pages(&document, ppi)
}

/// Each page of a bound report as a PNG, at `ppi` pixels to the inch.
///
/// # Errors
///
/// As [`compile_pdf_bound`], or a page that could not be encoded.
pub fn preview_pages_bound(input: &BoundReportInput<'_>, ppi: f32) -> Result<Vec<Vec<u8>>, String> {
    let document = layout_bound(input)?;
    render_pages(&document, ppi)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_callout_colours_meet_contrast_bar() {
        use meridian_design::colour::Rgba;
        use meridian_design::validate::contrast;

        let (fill, border, header_ink) = guard_callout_tokens();
        let body_ink = Rgba::from_u8(0x1d, 0x21, 0x25, 255);
        let page_white = Rgba::from_u8(255, 255, 255, 255);

        let header_contrast = contrast(header_ink, fill);
        assert!(
            header_contrast >= 4.5,
            "guard header contrast {header_contrast:.2}:1 below 4.5:1 AA"
        );
        let body_contrast = contrast(body_ink, fill);
        assert!(
            body_contrast >= 4.5,
            "guard body contrast {body_contrast:.2}:1 below 4.5:1 AA"
        );
        let border_contrast = contrast(border, page_white);
        assert!(
            border_contrast >= 3.0,
            "guard border contrast {border_contrast:.2}:1 below 3:1 UI"
        );
    }

    #[test]
    fn bound_table_with_zero_rows_or_mismatched_columns_compiles() {
        let empty_rows = BoundTable {
            name: "empty".to_string(),
            columns: vec!["a".to_string(), "b".to_string()],
            numeric_columns: vec![false],
            rows: Vec::new(),
            total_rows: 0,
            truncated: false,
        };
        let wider_row = BoundTable {
            name: "ragged".to_string(),
            columns: vec!["only_header".to_string()],
            numeric_columns: Vec::new(),
            rows: vec![vec!["x".to_string(), "y".to_string()]],
            total_rows: 1,
            truncated: false,
        };
        let empty_cols = BoundTable {
            name: "nothing".to_string(),
            columns: Vec::new(),
            numeric_columns: Vec::new(),
            rows: Vec::new(),
            total_rows: 0,
            truncated: false,
        };
        let segments = [
            ReportSegment::Table(empty_rows),
            ReportSegment::Table(wider_row),
            ReportSegment::Table(empty_cols),
        ];
        let input = BoundReportInput {
            segments: &segments,
            charts: &[],
            banner: None,
            title: None,
            subtitle: None,
            provenance: None,
        };
        let doc = layout_bound(&input).expect("degenerate tables compile cleanly");
        assert_eq!(doc.pages().len(), 1);
    }

    #[test]
    fn typst_compile_emits_no_warnings_for_bound_report() {
        let segments = [ReportSegment::Guarded {
            failed: vec![GuardNotice {
                name: "check_a".to_string(),
                risk: "Something drifted".to_string(),
                rows_returned: Some(2),
                not_run: false,
            }],
            children: vec![ReportSegment::Markdown("Body text.\n".to_string())],
        }];
        let input = BoundReportInput {
            segments: &segments,
            charts: &[],
            banner: Some("Banner line 1\nBanner line 2"),
            title: Some("Title"),
            subtitle: Some("Subtitle"),
            provenance: Some(&Provenance {
                run_id: "r1".to_string(),
                finished: None,
                outcome: "success".to_string(),
                steps: vec![ProvenanceStep {
                    name: "s1".to_string(),
                    description: None,
                    state: "ok".to_string(),
                    made: Vec::new(),
                }],
                assets: Vec::new(),
            }),
        };
        let world = ReportWorld::new(to_typst_bound(&input), Vec::new());
        let compiled = typst::compile::<PagedDocument>(&world);
        assert!(
            compiled.warnings.is_empty(),
            "unexpected Typst warnings: {:?}",
            compiled.warnings
        );
        compiled.output.expect("compiles cleanly");
    }
}
