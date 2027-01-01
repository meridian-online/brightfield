//! Markdown to Typst markup.
//!
//! Every character of the report's own text is escaped, so nothing an agent
//! writes can call a Typst function, import a package or read a file: what the
//! Typst source does is only what this module writes around that text.

use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use crate::{BoundTable, ChartImage, GuardNotice, Provenance, ReportSegment};

/// A table with this many columns or more is set at 8pt rather than 9pt.
const SMALL_TABLE_COLUMNS: usize = 7;

/// A table with this many columns or more is set on a landscape page of its
/// own, when it stands at the top level of the report.
const LANDSCAPE_TABLE_COLUMNS: usize = 10;

fn events(markdown: &str) -> Vec<Event<'_>> {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
    Parser::new_ext(markdown, options).collect()
}

/// The index of the event that ends the element starting at `start`.
fn matching_end(events: &[Event], start: usize) -> usize {
    let mut depth = 0usize;
    for (i, event) in events.iter().enumerate().skip(start) {
        match event {
            Event::Start(_) => depth += 1,
            Event::End(_) => {
                depth -= 1;
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
    }
    events.len().saturating_sub(1)
}

/// The plain text of `events`: their text and code, with breaks as spaces.
fn plain_text(events: &[Event]) -> String {
    let mut text = String::new();
    for event in events {
        match event {
            Event::Text(t) | Event::Code(t) => text.push_str(t),
            Event::InlineHtml(t) if !t.trim_start().starts_with("<!--") => text.push_str(t),
            Event::SoftBreak | Event::HardBreak => text.push(' '),
            _ => {}
        }
    }
    text
}

/// The text of a block of HTML: comments left out whole, each tag left out,
/// and runs of white space made one space.
fn html_text(html: &str) -> String {
    // A `<` opens a tag only before a letter, `/` or `!`; any other is text,
    // as in `x < y`.
    let opens_tag = |s: &str| {
        let mut chars = s.chars();
        chars.next() == Some('<')
            && chars
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '/' || c == '!')
    };
    let mut text = String::new();
    let mut rest = html;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("<!--") {
            rest = after.find("-->").map_or("", |at| &after[at + 3..]);
            text.push(' ');
        } else if opens_tag(rest) {
            let name: String = rest[1..]
                .chars()
                .take_while(char::is_ascii_alphanumeric)
                .collect::<String>()
                .to_ascii_lowercase();
            rest = rest.find('>').map_or("", |at| &rest[at + 1..]);
            // What a script or a style holds is not text to read.
            if name == "script" || name == "style" {
                let close = format!("</{name}");
                rest = rest
                    .to_ascii_lowercase()
                    .find(&close)
                    .map_or("", |at| &rest[at..]);
                rest = rest.find('>').map_or("", |at| &rest[at + 1..]);
            }
            text.push(' ');
        } else {
            let at = rest
                .char_indices()
                .skip(1)
                .find(|&(at, _)| opens_tag(&rest[at..]))
                .map_or(rest.len(), |(at, _)| at);
            text.push_str(&decode_entities(&rest[..at]));
            rest = &rest[at..];
        }
    }
    // ASCII white space only, so a decoded `&nbsp;` stays unbreakable.
    text.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
}

/// `text` with the HTML character references a report is likely to hold
/// written as the characters they stand for; any other is left as written.
fn decode_entities(text: &str) -> String {
    const ENTITIES: [(&str, &str); 6] = [
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&nbsp;", "\u{a0}"),
        ("&amp;", "&"),
    ];
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        match ENTITIES.iter().find(|(name, _)| rest.starts_with(name)) {
            Some((name, ch)) => {
                out.push_str(ch);
                rest = &rest[name.len()..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// `text` escaped for Typst markup, so each character prints as itself.
/// `previous` is the character the markup written so far ends with, so a
/// digit and a full stop split across two pieces of text are still caught.
pub(crate) fn escape_markup(text: &str, previous: Option<char>) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 8);
    let mut previous = previous.unwrap_or(' ');
    for c in text.chars() {
        match c {
            '\\' | '#' | '$' | '*' | '_' | '@' | '<' | '>' | '[' | ']' | '`' | '~' | '/' | '='
            | '+' | '-' => {
                out.push('\\');
                out.push(c);
            }
            // `1.` at the start of a line is a numbered list in Typst markup.
            '.' if previous.is_ascii_digit() => out.push_str("\\."),
            '\n' | '\r' => out.push(' '),
            _ => out.push(c),
        }
        previous = c;
    }
    out
}

/// `text` as a Typst string literal, quotes included.
pub(crate) fn string_literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Whether a table cell reads as a number: digits with an optional sign,
/// currency symbol, thousands separators, decimal point and trailing percent.
fn is_numeric(cell: &str) -> bool {
    let s = cell.trim();
    let s = s.trim_start_matches(['+', '-', '\u{2212}', '±']);
    let s = s.trim_start_matches(['$', '£', '€']);
    let s = s.strip_suffix('%').unwrap_or(s).trim_end();
    let digits: String = s.chars().filter(|c| !matches!(c, ',' | '_')).collect();
    digits.chars().any(|c| c.is_ascii_digit()) && digits.parse::<f64>().is_ok()
}

/// One body cell in a Typst table, ready to emit.
struct TableCell {
    markup: String,
    is_numeric: bool,
}

/// A Typst table ready to emit, shared between Markdown tables and bound tables.
struct TypstTableSpec<'a> {
    columns: usize,
    alignments: &'a [&'static str],
    header: &'a [String],
    rows: &'a [Vec<TableCell>],
    at_top_level: bool,
    caption: Option<&'a str>,
}

/// Emit a Typst `#table(...)`, turning wide top-level tables landscape and
/// keeping numbers whole inside `#box[...]`.
fn emit_typst_table(spec: &TypstTableSpec<'_>) -> String {
    if spec.columns == 0 {
        return String::new();
    }
    let size = if spec.columns >= SMALL_TABLE_COLUMNS {
        "8pt"
    } else {
        "9pt"
    };
    // Typst refuses to configure a page inside a container, so a wide
    // table inside a list item, quote or failed-guard callout stays portrait.
    let landscape = spec.columns >= LANDSCAPE_TABLE_COLUMNS && spec.at_top_level;

    let mut t = String::new();
    if landscape {
        t.push_str("#page(flipped: true)[\n");
    }
    let below = if spec.caption.is_some() {
        "0.45em"
    } else {
        "1.4em"
    };
    // The table breaks across pages, and `table.header` repeats its header
    // on each.
    t.push_str(&format!(
        "#block(above: 1.2em, below: {below})[#set text(size: {size})\n#table(\n  columns: {},\n  align: ({}),\n  stroke: (x, y) => (bottom: if y == 0 {{ 0.7pt + rgb(\"#5f6870\") }} else {{ 0.4pt + rgb(\"#dde0e3\") }}),\n  inset: (x: 5pt, y: 3.5pt),\n",
        spec.columns,
        spec.alignments.join(", ")
    ));
    let header_cells: Vec<String> = (0..spec.columns)
        .map(|c| match spec.header.get(c) {
            Some(markup) => format!("[#text(weight: \"semibold\")[{markup}]]"),
            None => "[]".to_string(),
        })
        .collect();
    t.push_str(&format!("  table.header({}),\n", header_cells.join(", ")));

    for row in spec.rows {
        let cells: Vec<String> = (0..spec.columns)
            .map(|c| {
                let Some(cell) = row.get(c) else {
                    return "[]".to_string();
                };
                // A number is boxed so it never wraps; a number in a column
                // of words is right-aligned on its own.
                if cell.is_numeric {
                    let boxed = format!("#box[{}]", cell.markup);
                    if spec.alignments[c] == "left" {
                        format!("table.cell(align: right)[{boxed}]")
                    } else {
                        format!("[{boxed}]")
                    }
                } else {
                    format!("[{}]", cell.markup)
                }
            })
            .collect();
        t.push_str(&format!("  {},\n", cells.join(", ")));
    }
    t.push_str(")];\n");
    if let Some(caption) = spec.caption {
        t.push_str(&format!(
            "#block(above: 0pt, below: 1.4em)[#text(size: 8.5pt, fill: rgb(\"#6b737b\"), weight: \"medium\")[{}]];\n",
            escape_markup(caption, None)
        ));
    }
    if landscape {
        t.push_str("];\n");
    }
    t.push('\n');
    t
}

/// Emit `#bf-chart` for `charts[index]`, overriding its caption when
/// `caption_override` is non-blank.
fn format_chart(index: usize, chart: &ChartImage, caption_override: Option<&str>) -> String {
    let caption = caption_override
        .filter(|c| !c.trim().is_empty())
        .unwrap_or(&chart.title);
    let ratio = f64::from(chart.height_px) / f64::from(chart.width_px.max(1));
    let note = chart.note.as_deref().map_or_else(
        || "none".to_string(),
        |note| format!("[{}]", escape_markup(note, None)),
    );
    format!(
        "#v(1.4em, weak: true)\n#bf-chart([{}], {note}, {}, {ratio:.6});\n\n",
        escape_markup(caption, None),
        string_literal(&crate::chart_file(index)),
    )
}

/// One table cell: its markup and its plain text.
struct Cell {
    markup: String,
    text: String,
}

/// The writer: walks the events and appends Typst markup.
struct Writer {
    out: String,
    /// Whether this writer's markup goes inside a container of another's: a
    /// table cell, a list item or a failed-guard callout. A page cannot be
    /// configured there.
    contained: bool,
    /// The lists, items and quotes open in this writer.
    depth: usize,
    /// For each link open, whether a `#link` was written for it.
    links: Vec<bool>,
}

impl Writer {
    /// The markup for `events`, written by a contained writer.
    fn nested(&self, events: &[Event]) -> String {
        let mut inner = Writer {
            out: String::new(),
            contained: true,
            depth: 0,
            links: Vec::new(),
        };
        inner.write(events);
        inner.out.trim().to_string()
    }

    /// Whether a page can be configured where the writer is now.
    fn at_top_level(&self) -> bool {
        !self.contained && self.depth == 0
    }

    fn push_text(&mut self, text: &str) {
        let escaped = escape_markup(text, self.out.chars().last());
        self.out.push_str(&escaped);
    }

    fn write(&mut self, events: &[Event]) {
        let mut i = 0;
        while i < events.len() {
            match &events[i] {
                Event::Start(Tag::Table(alignments)) => {
                    let end = matching_end(events, i);
                    self.write_table(&events[i..=end], alignments);
                    i = end + 1;
                    continue;
                }
                Event::Start(Tag::CodeBlock(kind)) => {
                    let end = matching_end(events, i);
                    let code = plain_text(&events[i + 1..end]);
                    let lang = match kind {
                        CodeBlockKind::Fenced(lang) => lang.split_whitespace().next().unwrap_or(""),
                        CodeBlockKind::Indented => "",
                    };
                    self.out.push_str("#raw(block: true, ");
                    if !lang.is_empty() {
                        self.out
                            .push_str(&format!("lang: {}, ", string_literal(lang)));
                    }
                    self.out
                        .push_str(&string_literal(code.trim_end_matches('\n')));
                    self.out.push_str(");\n\n");
                    i = end + 1;
                    continue;
                }
                Event::Start(Tag::HtmlBlock) => {
                    // A block of HTML keeps its text and loses its tags, so
                    // `<p align="center">Source: ONS</p>` prints its source;
                    // a comment in it is a note to the file's reader and is
                    // left out whole.
                    let end = matching_end(events, i);
                    let html: String = events[i + 1..end]
                        .iter()
                        .filter_map(|e| match e {
                            Event::Html(t) | Event::Text(t) => Some(t.as_ref()),
                            _ => None,
                        })
                        .collect();
                    let text = html_text(&html);
                    if !text.is_empty() {
                        self.push_text(&text);
                        self.out.push_str("\n\n");
                    }
                    i = end + 1;
                    continue;
                }
                Event::Start(Tag::Image { .. }) => {
                    // A picture the report links to is not fetched: its alt
                    // text stands in for it.
                    let end = matching_end(events, i);
                    self.push_text(&plain_text(&events[i + 1..end]));
                    i = end + 1;
                    continue;
                }
                event => self.write_event(event),
            }
            i += 1;
        }
    }

    fn write_code(&mut self, code: &str) {
        self.out
            .push_str(&format!("#raw({});", string_literal(code)));
    }

    fn write_event(&mut self, event: &Event) {
        match event {
            Event::Start(tag) => {
                if matches!(tag, Tag::List(_) | Tag::Item | Tag::BlockQuote(_)) {
                    self.depth += 1;
                }
                let out = &mut self.out;
                match tag {
                    Tag::Heading { level, .. } => {
                        out.push_str(&format!("#heading(level: {})[", *level as usize));
                    }
                    Tag::BlockQuote(_) => out.push_str("#quote(block: true)["),
                    Tag::List(None) => out.push_str("#list(\n"),
                    Tag::List(Some(start)) => out.push_str(&format!("#enum(start: {start},\n")),
                    Tag::Item => out.push('['),
                    Tag::Emphasis => out.push_str("#text(weight: \"medium\")["),
                    Tag::Strong => out.push_str("#text(weight: \"bold\")["),
                    Tag::Strikethrough => out.push_str("#strike["),
                    Tag::Link { dest_url, .. } => {
                        // Typst refuses an empty URL, and a link to nowhere is
                        // its text.
                        let linked = !dest_url.trim().is_empty();
                        if linked {
                            out.push_str(&format!("#link({})[", string_literal(dest_url)));
                        }
                        self.links.push(linked);
                    }
                    _ => {}
                }
            }
            Event::End(tag) => {
                if matches!(tag, TagEnd::List(_) | TagEnd::Item | TagEnd::BlockQuote(_)) {
                    self.depth = self.depth.saturating_sub(1);
                }
                let out = &mut self.out;
                match tag {
                    TagEnd::Paragraph => out.push_str("\n\n"),
                    TagEnd::Heading(_) | TagEnd::BlockQuote(_) => out.push_str("];\n\n"),
                    TagEnd::List(_) => out.push_str(");\n\n"),
                    TagEnd::Item => {
                        while out.ends_with(['\n', ' ']) {
                            out.pop();
                        }
                        out.push_str("],\n");
                    }
                    TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                        out.push_str("];");
                    }
                    TagEnd::Link if self.links.pop().unwrap_or(false) => {
                        out.push_str("];");
                    }
                    _ => {}
                }
            }
            Event::Text(t) => self.push_text(t),
            // A comment is a note to the file's reader, and a block of HTML
            // such as `<details>` has nothing to draw in a PDF: both are left
            // out. Any other inline HTML is printed as written, since prose
            // like `a <b> c` reads as a tag to CommonMark but is meant as text.
            Event::InlineHtml(t) if !t.trim_start().starts_with("<!--") => self.push_text(t),
            Event::InlineHtml(_) | Event::Html(_) => {}
            Event::Code(code) => self.write_code(code),
            Event::SoftBreak => self.out.push(' '),
            Event::HardBreak => self.out.push_str("#linebreak();"),
            Event::Rule => {
                self.out
                    .push_str("#line(length: 100%, stroke: 0.5pt + rgb(\"#c8ccd0\"));\n\n");
            }
            Event::TaskListMarker(done) => {
                self.out
                    .push_str(if *done { "\\[x\\] " } else { "\\[ \\] " });
            }
            _ => {}
        }
    }

    fn write_table(&mut self, table: &[Event], alignments: &[Alignment]) {
        // Rows of cells, the header first.
        let mut rows: Vec<Vec<Cell>> = Vec::new();
        let mut i = 1;
        while i + 1 < table.len() {
            match &table[i] {
                Event::Start(Tag::TableHead | Tag::TableRow) => rows.push(Vec::new()),
                Event::Start(Tag::TableCell) => {
                    let end = matching_end(table, i);
                    let cell = &table[i + 1..end];
                    let markup = self.nested(cell);
                    if let Some(row) = rows.last_mut() {
                        row.push(Cell {
                            markup,
                            text: plain_text(cell),
                        });
                    }
                    i = end;
                }
                _ => {}
            }
            i += 1;
        }
        let columns = alignments
            .len()
            .max(rows.iter().map(Vec::len).max().unwrap_or(0));
        if columns == 0 {
            return;
        }
        // A column is right-aligned when Markdown says so, or when every cell
        // under its header that holds anything is a number.
        let numeric_column: Vec<bool> = (0..columns)
            .map(|c| {
                let mut body = rows
                    .iter()
                    .skip(1)
                    .filter_map(|r| r.get(c))
                    .filter(|cell| !cell.text.trim().is_empty())
                    .peekable();
                body.peek().is_some() && body.all(|cell| is_numeric(&cell.text))
            })
            .collect();
        let align: Vec<&str> = (0..columns)
            .map(|c| match alignments.get(c) {
                Some(Alignment::Left) => "left",
                Some(Alignment::Center) => "center",
                Some(Alignment::Right) => "right",
                _ if numeric_column[c] => "right",
                _ => "left",
            })
            .collect();
        let header: Vec<String> = rows
            .first()
            .map(|row| row.iter().map(|cell| cell.markup.clone()).collect())
            .unwrap_or_default();
        let body_rows: Vec<Vec<TableCell>> = rows
            .iter()
            .skip(1)
            .map(|row| {
                row.iter()
                    .map(|cell| TableCell {
                        markup: cell.markup.clone(),
                        is_numeric: is_numeric(&cell.text),
                    })
                    .collect()
            })
            .collect();
        let emitted = emit_typst_table(&TypstTableSpec {
            columns,
            alignments: &align,
            header: &header,
            rows: &body_rows,
            at_top_level: self.at_top_level(),
            caption: None,
        });
        self.out.push_str(&emitted);
    }
}

/// Bound-report Markdown fragment to Typst markup.
fn bound_markdown(markdown: &str, in_container: bool) -> String {
    let mut writer = Writer {
        out: String::new(),
        contained: in_container,
        depth: 0,
        links: Vec::new(),
    };
    writer.write(&events(markdown));
    writer.out
}

/// Render a bound table using the shared Typst table layout rules.
fn render_bound_table(table: &BoundTable, at_top_level: bool) -> String {
    let columns = table
        .columns
        .len()
        .max(table.rows.iter().map(Vec::len).max().unwrap_or(0));
    if columns == 0 {
        return String::new();
    }
    let alignments: Vec<&'static str> = (0..columns)
        .map(|c| {
            if table.numeric_columns.get(c).copied().unwrap_or(false) {
                "right"
            } else {
                "left"
            }
        })
        .collect();
    let header: Vec<String> = table
        .columns
        .iter()
        .map(|col| escape_markup(col, None))
        .collect();
    let body_rows: Vec<Vec<TableCell>> = table
        .rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|cell| TableCell {
                    markup: escape_markup(cell, None),
                    is_numeric: is_numeric(cell),
                })
                .collect()
        })
        .collect();
    let caption = table.truncated.then(|| {
        format!(
            "Showing first {} of {} rows from {}.",
            thousands(table.rows.len() as u64),
            thousands(table.total_rows as u64),
            table.name
        )
    });
    emit_typst_table(&TypstTableSpec {
        columns,
        alignments: &alignments,
        header: &header,
        rows: &body_rows,
        at_top_level,
        caption: caption.as_deref(),
    })
}

/// A count with thousands separators.
fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

fn format_guard_notice(notice: &GuardNotice) -> String {
    let detail = if notice.not_run {
        "(not run)".to_string()
    } else if let Some(rows) = notice.rows_returned {
        if rows == 1 {
            "(1 row)".to_string()
        } else {
            format!("({} rows)", thousands(rows))
        }
    } else {
        "(failed)".to_string()
    };
    let line = if notice.risk.trim().is_empty() {
        format!("Premise failed \u{00b7} {} {detail}", notice.name)
    } else {
        format!(
            "Premise failed \u{00b7} {} {detail}: {}",
            notice.name, notice.risk
        )
    };
    escape_markup(&line, None)
}

fn format_guard_header(failed: &[GuardNotice]) -> String {
    failed
        .iter()
        .map(format_guard_notice)
        .collect::<Vec<_>>()
        .join("#linebreak();\n")
}

/// Render a sequence of resolved bound-report segments to Typst markup.
pub(crate) fn render_segments(
    segments: &[ReportSegment],
    charts: &[ChartImage],
    in_container: bool,
) -> String {
    let mut out = String::new();
    for segment in segments {
        match segment {
            ReportSegment::Markdown(md) => {
                out.push_str(&bound_markdown(md, in_container));
            }
            ReportSegment::Table(table) => {
                out.push_str(&render_bound_table(table, !in_container));
            }
            ReportSegment::Chart { path, caption } => {
                if let Some(index) = charts.iter().position(|c| c.path == *path) {
                    out.push_str(&format_chart(index, &charts[index], Some(caption.as_str())));
                } else {
                    let label = if caption.trim().is_empty() {
                        path.as_str()
                    } else {
                        caption.as_str()
                    };
                    out.push_str(&escape_markup(label, None));
                    out.push_str("\n\n");
                }
            }
            ReportSegment::Guarded { failed, children } => {
                if failed.is_empty() {
                    out.push_str(&render_segments(children, charts, in_container));
                } else {
                    let header = format_guard_header(failed);
                    let body = render_segments(children, charts, true);
                    let body = body.trim_end_matches('\n');
                    out.push_str(&format!("#bf-guard-failed([{header}], [{body}]);\n\n"));
                }
            }
        }
    }
    out
}

/// Render the top-of-page-1 banner inside `#bf-notice`.
pub(crate) fn render_banner(banner: &str) -> String {
    let lines: Vec<String> = banner
        .trim()
        .lines()
        .map(|line| escape_markup(line, None))
        .collect();
    let body = lines.join("#linebreak();\n");
    format!("#bf-notice[{body}];\n\n")
}

/// Render the `## How this was derived` and `## Run` appendix sections from `prov`.
pub(crate) fn render_provenance(prov: &Provenance) -> String {
    let mut out = String::new();
    out.push_str("#heading(level: 2)[How this was derived];\n\n");
    if prov.steps.is_empty() {
        out.push_str("No steps recorded.\n\n");
    } else {
        out.push_str("#list(\n");
        for step in &prov.steps {
            let mut item = format!(
                "#text(weight: \"semibold\")[{}]; ({})",
                escape_markup(&step.name, None),
                escape_markup(&step.state, None),
            );
            if let Some(desc) = step.description.as_deref().filter(|d| !d.trim().is_empty()) {
                item.push_str(": ");
                item.push_str(&escape_markup(desc, None));
            }
            if !step.made.is_empty() {
                let made: Vec<String> = step.made.iter().map(|m| escape_markup(m, None)).collect();
                item.push_str(&format!(" (made: {})", made.join(", ")));
            }
            out.push_str(&format!("[{item}],\n"));
        }
        out.push_str(");\n\n");
    }

    out.push_str("#heading(level: 2)[Run];\n\n");
    out.push_str("#list(\n");
    out.push_str(&format!(
        "[Run: #bf-id({});],\n",
        string_literal(&prov.run_id)
    ));
    if let Some(finished) = prov.finished.as_deref().filter(|f| !f.trim().is_empty()) {
        out.push_str(&format!("[Finished: {}],\n", escape_markup(finished, None)));
    }
    out.push_str(&format!(
        "[Outcome: {}],\n",
        escape_markup(&prov.outcome, None)
    ));
    if !prov.assets.is_empty() {
        out.push_str("[Assets, by content hash:\n#list(\n");
        for asset in &prov.assets {
            match asset.hash.as_deref().filter(|h| !h.trim().is_empty()) {
                Some(hash) => out.push_str(&format!(
                    "[#bf-id({});: #bf-id({});],\n",
                    string_literal(&asset.id),
                    string_literal(hash)
                )),
                None => out.push_str(&format!(
                    "[#bf-id({});: not measured],\n",
                    string_literal(&asset.id)
                )),
            }
        }
        out.push_str(");],\n");
    }
    out.push_str(");\n\n");
    out
}

/// `text` escaped for markup with nothing before it.
pub(crate) fn escape(text: &str) -> String {
    escape_markup(text, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_checks_row_count_has_thousands_separators() {
        for (rows, said) in [(999, "(999 rows)"), (12_345, "(12,345 rows)")] {
            let notice = GuardNotice {
                name: "orders_unique".into(),
                risk: String::new(),
                rows_returned: Some(rows),
                not_run: false,
            };
            let line = format_guard_notice(&notice);
            assert!(line.contains(said), "{line}");
        }
    }

    #[test]
    fn numbers_are_recognised() {
        for yes in ["1", "-56.9", "+302.1%", "1,234", "$5", "−3", "0.67"] {
            assert!(is_numeric(yes), "{yes}");
        }
        for no in ["", "CAN", "2024-10-01", "n/a", "1990 to 2024", "-"] {
            assert!(!is_numeric(no), "{no}");
        }
    }

    #[test]
    fn an_html_block_keeps_a_bare_less_than_and_its_entities_and_drops_scripts() {
        assert_eq!(html_text("<p>x < y</p>"), "x < y");
        assert_eq!(
            html_text("<p>A &amp; B &lt;5&gt; &quot;q&quot; it&#39;s&nbsp;so &copy;</p>"),
            "A & B <5> \"q\" it's\u{a0}so &copy;"
        );
        assert_eq!(
            html_text(
                "<div>Shown<script>var a = '<b>';</script><STYLE>p { x: 1 }</STYLE> too</div>"
            ),
            "Shown too"
        );
    }

    #[test]
    fn html_comments_and_html_blocks_are_left_out() {
        let out = bound_markdown(
            "Before <!-- an inline note --> after.\n\n<!--\na block note\n-->\n\n\
             <details>\n<summary>More</summary>\n</details>\n\n\
             <p align=\"center\">Source: ONS <!-- hidden --></p>\n\nLast.\n",
            false,
        );
        for gone in ["note", "<", "details", "summary", "align", "hidden"] {
            assert!(!out.contains(gone), "{gone} in {out}");
        }
        for kept in ["Before", "after.", "More", "Source: ONS", "Last."] {
            assert!(out.contains(kept), "{kept} not in {out}");
        }
    }

    #[test]
    fn a_digit_and_a_stop_split_across_text_are_escaped() {
        // `1` then `.`: two text events, as a Markdown escape splits them.
        let out = bound_markdown("1\\. not a list\n", false);
        assert!(out.starts_with("1\\."), "{out}");
    }

    #[test]
    fn an_empty_link_is_its_text() {
        let out = bound_markdown(
            "[see the table]() and [a site](https://example.org)\n",
            false,
        );
        assert!(!out.contains("#link(\"\")"), "{out}");
        assert!(out.contains("see the table"), "{out}");
        assert!(out.contains("#link(\"https://example.org\")"), "{out}");
    }
}
