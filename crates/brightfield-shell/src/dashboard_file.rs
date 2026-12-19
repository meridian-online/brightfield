//! A dashboard file that arranges charts saved beside it.
//!
//! A layout entry `chart: <name>` may stand wherever a component may inside
//! `hconcat:` or `vconcat:`, and names a file in the Protocol's `charts/`
//! folder. This module reads those names so the graph can draw an edge from
//! each chart to the dashboard that arranges it, and puts each chart's own
//! component in the entry's place before the text is parsed.

use std::path::Path;

use serde_yaml::{Mapping, Value};

/// What a dashboard says in the place of a chart whose file is not in
/// `charts/`. `{name}` is replaced by the name the layout gave.
pub const MISSING_CHART: &str = "No chart named {name} in charts/.";

/// A dashboard's text with each `chart:` entry replaced by the chart it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// The text to parse: the dashboard's own text, byte for byte, when it
    /// names no chart.
    pub text: String,
    /// The names that had no file, in layout order, each once.
    pub missing: Vec<String>,
    /// Component paths of the `chart:` entries replaced in place (such as
    /// `root/hconcat[1]`), in layout order. Plots at or inside these paths come
    /// from named charts rather than from this file's own text.
    pub named_chart_paths: Vec<String>,
}

impl Resolved {
    /// Whether the dashboard names any chart.
    #[must_use]
    pub fn names_charts(&self) -> bool {
        !self.named_chart_paths.is_empty()
    }
}

/// Whether `plot_path` is at or inside one of the `named_chart_paths` returned
/// by [`resolve`].
///
/// A named chart whose root is a concat (for instance a plot with a colour
/// legend below it) expands under its entry path (such as
/// `root/hconcat[1]/vconcat[0]` under `root/hconcat[1]`), so descendants of an
/// entry path belong to that named chart too.
#[must_use]
pub fn path_is_named_chart(named_chart_paths: &[String], plot_path: &str) -> bool {
    named_chart_paths.iter().any(|entry| {
        plot_path == entry
            || plot_path
                .strip_prefix(entry.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// Replace each `chart: <name>` entry of the dashboard `text` with the root
/// component of `<charts_dir>/<name>.yaml`. The chart's `data:` and `params:`
/// entries join the dashboard's, and the dashboard's own entry wins a clash, so
/// a chart cannot change what another reads. A chart with no file, or one that
/// will not read, becomes a one-mark text plot saying so, and its name is
/// listed in [`Resolved::missing`].
///
/// # Errors
///
/// `text` is not a YAML mapping.
pub fn resolve(text: &str, charts_dir: &Path) -> Result<Resolved, String> {
    let mut doc: Value = serde_yaml::from_str(text).map_err(|e| format!("not YAML: {e}"))?;
    if !doc.is_mapping() {
        return Err("a dashboard is a YAML mapping".to_string());
    }
    if chart_names(text).is_empty() {
        return Ok(Resolved {
            text: text.to_string(),
            missing: Vec::new(),
            named_chart_paths: Vec::new(),
        });
    }
    let Some(root) = doc.as_mapping_mut() else {
        return Err("a dashboard is a YAML mapping".to_string());
    };
    let mut joined = Joined {
        taken: root
            .get("data")
            .and_then(Value::as_mapping)
            .map(|m| {
                m.keys()
                    .filter_map(|k| k.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
        ..Joined::default()
    };
    for key in LAYOUT_KEYS {
        if let Some(list) = root.get_mut(key).and_then(Value::as_sequence_mut) {
            for (i, child) in list.iter_mut().enumerate() {
                replace(child, &format!("root/{key}[{i}]"), charts_dir, &mut joined);
            }
        }
    }
    for (section, entries) in [("data", joined.data), ("params", joined.params)] {
        if entries.is_empty() {
            continue;
        }
        let into = root
            .entry(Value::from(section))
            .or_insert_with(|| Value::Mapping(Mapping::new()));
        // A bare `data:` is null, which holds no entries rather than refusing
        // the ones the charts bring.
        if into.is_null() {
            *into = Value::Mapping(Mapping::new());
        }
        if let Some(into) = into.as_mapping_mut() {
            for (name, entry) in entries {
                if !into.contains_key(&name) {
                    into.insert(name, entry);
                }
            }
        }
    }
    let text =
        serde_yaml::to_string(&doc).map_err(|e| format!("could not write the dashboard: {e}"))?;
    Ok(Resolved {
        text,
        missing: joined.missing,
        named_chart_paths: joined.named_paths,
    })
}

/// **What a chart or dashboard read from its own file is drawn over**: the
/// Protocol's `charts/` folder its `chart:` names are read from, and the file
/// the rows of each table it reads by name were loaded from. The file itself
/// names its tables only; every reading of it, at open, after an edit made
/// outside Brightfield, or as one of its versions, binds them the same way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrawnOver {
    /// The Protocol's `charts/` folder.
    pub charts_dir: std::path::PathBuf,
    /// Each table read by name, and the file its rows were loaded from.
    pub rows: Vec<(String, std::path::PathBuf)>,
}

impl DrawnOver {
    /// `text`, a chart's or dashboard's file, as it is drawn: each `chart:`
    /// entry replaced by the chart it names ([`resolve`]), then a `data:`
    /// entry added for each table of [`Self::rows`] the text does not define.
    ///
    /// # Errors
    ///
    /// `text` is not a YAML mapping.
    pub fn bind(&self, text: &str) -> Result<Resolved, String> {
        let mut resolved = resolve(text, &self.charts_dir)?;
        for (table, file) in &self.rows {
            resolved.text = crate::draft::with_node_rows(&resolved.text, table, file)?;
        }
        Ok(resolved)
    }
}

/// The keys whose lists hold a layout's components.
const LAYOUT_KEYS: [&str; 2] = ["hconcat", "vconcat"];

/// The top-level keys of a chart file that describe the file rather than the
/// chart drawn: every other key is the chart's root component.
const FILE_KEYS: [&str; 5] = ["meta", "data", "params", "config", "plotDefaults"];

/// What the charts a dashboard names bring up to the dashboard's top level.
#[derive(Default)]
struct Joined {
    data: Mapping,
    params: Mapping,
    missing: Vec<String>,
    /// Component paths of the `chart:` entries replaced in place, in layout
    /// order.
    named_paths: Vec<String>,
    /// The dashboard's own table names, which a generated one must not take.
    taken: Vec<String>,
}

fn replace(node: &mut Value, path: &str, charts_dir: &Path, joined: &mut Joined) {
    if let Some(name) = node.get("chart").and_then(Value::as_str) {
        let name = name.to_string();
        joined.named_paths.push(path.to_string());
        *node = match read_chart(&name, charts_dir) {
            Some(mut chart) => {
                let mut component = Mapping::new();
                for (key, value) in std::mem::take(&mut chart) {
                    match key.as_str() {
                        Some("data") => join_into(&mut joined.data, value),
                        Some("params") => join_into(&mut joined.params, value),
                        Some(k) if FILE_KEYS.contains(&k) => {}
                        _ => {
                            component.insert(key, value);
                        }
                    }
                }
                Value::Mapping(component)
            }
            None => {
                if !joined.missing.contains(&name) {
                    joined.missing.push(name.clone());
                }
                missing_plot(&name, joined)
            }
        };
        return;
    }
    for key in LAYOUT_KEYS {
        if let Some(list) = node.get_mut(key).and_then(Value::as_sequence_mut) {
            for (i, child) in list.iter_mut().enumerate() {
                replace(child, &format!("{path}/{key}[{i}]"), charts_dir, joined);
            }
        }
    }
}

/// Entries of `from` that `into` does not hold yet.
fn join_into(into: &mut Mapping, from: Value) {
    if let Value::Mapping(from) = from {
        for (name, entry) in from {
            if !into.contains_key(&name) {
                into.insert(name, entry);
            }
        }
    }
}

/// The mapping in `<charts_dir>/<name>.yaml`, when the name is a file name and
/// the file reads as one.
fn read_chart(name: &str, charts_dir: &Path) -> Option<Mapping> {
    if name.is_empty() || name.contains(['/', '\\']) || name == "." || name == ".." {
        return None;
    }
    let text = std::fs::read_to_string(charts_dir.join(format!("{name}.yaml"))).ok()?;
    match serde_yaml::from_str::<Value>(&text).ok()? {
        Value::Mapping(m) => Some(m),
        _ => None,
    }
}

/// A plot of one text mark over one row, which says the chart is not there.
/// The row goes in the dashboard's own `data:` under a name no table of the
/// dashboard or of another chart holds, because the engine reads rows from
/// named tables and not from a mark's own list.
fn missing_plot(name: &str, joined: &mut Joined) -> Value {
    let mut n = 1;
    let table = loop {
        let candidate = format!("bf_missing_chart_{n}");
        if !joined.taken.contains(&candidate) && !joined.data.contains_key(&candidate) {
            break candidate;
        }
        n += 1;
    };
    let sentence = MISSING_CHART.replace("{name}", name);
    let row = Mapping::from_iter([
        (Value::from("x"), Value::from(0)),
        (Value::from("y"), Value::from(0)),
        (Value::from("message"), Value::from(sentence)),
    ]);
    joined.data.insert(
        Value::from(table.clone()),
        Value::Sequence(vec![Value::Mapping(row)]),
    );
    let source = Mapping::from_iter([(Value::from("from"), Value::from(table))]);
    let mark = Mapping::from_iter([
        (Value::from("mark"), Value::from("text")),
        (Value::from("data"), Value::Mapping(source)),
        (Value::from("x"), Value::from("x")),
        (Value::from("y"), Value::from("y")),
        (Value::from("text"), Value::from("message")),
    ]);
    Value::Mapping(Mapping::from_iter([
        (
            Value::from("plot"),
            Value::Sequence(vec![Value::Mapping(mark)]),
        ),
        (Value::from("width"), Value::from(360)),
        (Value::from("height"), Value::from(120)),
    ]))
}

/// The names of the charts a dashboard's layout arranges: the value of each
/// `chart:` entry found anywhere inside its `hconcat:` and `vconcat:` lists, in
/// document order, repeats kept. Empty when `text` is not YAML.
#[must_use]
pub fn chart_names(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(doc) = serde_yaml::from_str::<Value>(text) {
        collect(&doc, &mut names);
    }
    names
}

fn collect(node: &Value, into: &mut Vec<String>) {
    if let Some(name) = node.get("chart").and_then(Value::as_str) {
        into.push(name.to_string());
    }
    for key in ["hconcat", "vconcat"] {
        for child in node
            .get(key)
            .and_then(Value::as_sequence)
            .into_iter()
            .flatten()
        {
            collect(child, into);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{chart_names, resolve, MISSING_CHART};
    use brightfield_spec::ast::{Component, MarkData, Spec};
    use brightfield_spec::{parse_spec, Format};

    fn parse(text: &str) -> Spec {
        parse_spec(text, Format::Yaml)
            .unwrap_or_else(|e| panic!("parses: {e}\n{text}"))
            .spec
    }

    /// A folder of chart files, removed when the test ends.
    fn charts(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("a scratch folder");
        for (name, text) in files {
            std::fs::write(dir.path().join(format!("{name}.yaml")), text).expect("a chart file");
        }
        dir
    }

    const CHART_A: &str = "data:\n  pts:\n    - { a: 1, b: 2 }\nparams:\n  brush: { select: crossfilter }\nplot:\n  - mark: dot\n    data: { from: pts }\n    x: a\n    y: b\n  - select: intervalX\n    as: $brush\nwidth: 300\nheight: 200\n";
    const CHART_B: &str = "data:\n  pts:\n    - { a: 9, b: 9 }\n  more:\n    - { c: 1 }\nparams:\n  brush: { select: crossfilter }\nplot:\n  - mark: dot\n    data: { from: pts, filterBy: $brush }\n    x: a\n    y: b\nwidth: 300\nheight: 200\n";

    fn marks_of(component: &Component, into: &mut Vec<MarkData>, kinds: &mut Vec<String>) {
        match component {
            Component::Plot(p) => {
                for item in &p.items {
                    marks_of(item, into, kinds);
                }
            }
            Component::HConcat(c) | Component::VConcat(c) => {
                for item in &c.items {
                    marks_of(item, into, kinds);
                }
            }
            Component::Mark(m) => {
                kinds.push(format!("{:?}", m.kind));
                if let Some(d) = &m.data {
                    into.push(d.clone());
                }
            }
            _ => {}
        }
    }

    #[test]
    fn a_named_chart_is_put_in_its_place() {
        let dir = charts(&[("a", CHART_A), ("b", CHART_B)]);
        let dashboard = "hconcat:\n  - chart: a\n  - chart: b\n";
        let resolved = resolve(dashboard, dir.path()).expect("a mapping resolves");
        assert!(resolved.missing.is_empty());
        let by_hand = "data:\n  pts:\n    - { a: 1, b: 2 }\n  more:\n    - { c: 1 }\nparams:\n  brush: { select: crossfilter }\nhconcat:\n  - plot:\n      - mark: dot\n        data: { from: pts }\n        x: a\n        y: b\n      - select: intervalX\n        as: $brush\n    width: 300\n    height: 200\n  - plot:\n      - mark: dot\n        data: { from: pts, filterBy: $brush }\n        x: a\n        y: b\n    width: 300\n    height: 200\n";
        assert_eq!(parse(&resolved.text), parse(by_hand));
    }

    #[test]
    fn the_dashboards_own_data_entry_wins_a_clash() {
        let dir = charts(&[("a", CHART_A)]);
        let dashboard = "data:\n  pts:\n    - { a: 100, b: 200 }\nhconcat:\n  - chart: a\n";
        let spec = parse(&resolve(dashboard, dir.path()).expect("resolves").text);
        let own = parse("data:\n  pts:\n    - { a: 100, b: 200 }\n");
        assert_eq!(spec.data["pts"], own.data["pts"]);
    }

    #[test]
    fn a_missing_chart_draws_a_sentence_in_its_place() {
        let dir = charts(&[("a", CHART_A)]);
        let dashboard = "hconcat:\n  - chart: a\n  - chart: gone\n  - chart: gone\n";
        let resolved = resolve(dashboard, dir.path()).expect("resolves");
        assert_eq!(resolved.missing, ["gone"]);
        let spec = parse(&resolved.text);
        let (mut rows, mut kinds) = (Vec::new(), Vec::new());
        marks_of(spec.root.as_ref().expect("a root"), &mut rows, &mut kinds);
        assert!(kinds.iter().any(|k| k == "Text"), "{kinds:?}");
        let sentence = MISSING_CHART.replace("{name}", "gone");
        assert_eq!(sentence, "No chart named gone in charts/.");
        let from = rows.iter().find_map(|d| match d {
            MarkData::From { source, .. } if source.starts_with("bf_missing") => {
                Some(source.clone())
            }
            _ => None,
        });
        let table = &spec.data[from.as_deref().expect("the mark reads a table")];
        assert!(
            format!("{:?}", table.kind).contains(&sentence),
            "no row reads {sentence:?}: {table:?}"
        );
    }

    #[test]
    fn a_dashboard_with_no_chart_entries_is_handed_back_byte_for_byte() {
        let dir = charts(&[]);
        let text = "# kept\nhconcat:   [ {plot: [{mark: dot, data: [{a: 1}], x: a, y: a}], width: 100, height: 100} ]\n";
        let resolved = resolve(text, dir.path()).expect("resolves");
        assert_eq!(resolved.text, text);
        assert!(resolved.missing.is_empty());
    }

    #[test]
    fn a_bare_data_section_still_takes_the_charts_entries() {
        let dir = charts(&[("a", CHART_A)]);
        let dashboard = "data:\nhconcat:\n  - chart: a\n";
        let spec = parse(&resolve(dashboard, dir.path()).expect("resolves").text);
        assert!(spec.data.contains_key("pts"));
    }

    #[test]
    fn a_dashboard_that_names_a_chart_says_so() {
        let dir = charts(&[("a", CHART_A)]);
        let named = resolve("hconcat:\n  - hspace: 10\n  - chart: a\n", dir.path()).expect("ok");
        assert!(named.names_charts());
        assert_eq!(named.named_chart_paths, ["root/hconcat[1]"]);
        let inline = "hconcat:\n  - plot: [{mark: dot, data: [{a: 1}], x: a, y: a}]\n    width: 100\n    height: 100\n";
        let resolved_inline = resolve(inline, dir.path()).expect("ok");
        assert!(!resolved_inline.names_charts());
        assert!(resolved_inline.named_chart_paths.is_empty());
    }

    #[test]
    fn path_is_named_chart_matches_exact_and_descendant_paths_only() {
        let paths = vec!["root/hconcat[1]".to_string()];
        assert!(super::path_is_named_chart(&paths, "root/hconcat[1]"));
        assert!(super::path_is_named_chart(
            &paths,
            "root/hconcat[1]/vconcat[0]"
        ));
        assert!(!super::path_is_named_chart(&paths, "root/hconcat[0]"));
        assert!(!super::path_is_named_chart(&paths, "root/hconcat[10]"));
    }

    #[test]
    fn text_that_is_not_a_mapping_is_refused() {
        let dir = charts(&[]);
        assert!(resolve("- a\n- b\n", dir.path()).is_err());
        assert!(resolve("not: [yaml", dir.path()).is_err());
    }

    #[test]
    fn names_are_read_in_document_order_through_nested_layouts() {
        let text = "vconcat:\n  - chart: a\n  - hconcat:\n      - chart: b\n      - plot: []\n  - chart: a\n";
        assert_eq!(chart_names(text), ["a", "b", "a"]);
    }

    #[test]
    fn a_chart_key_outside_the_layout_is_not_a_name() {
        assert!(chart_names("plot:\n  - mark: dot\n    chart: x\n").is_empty());
        assert!(chart_names("not: [yaml").is_empty());
    }

    #[test]
    fn a_dot_chart_name_is_refused() {
        let dir = charts(&[(".", CHART_A)]);
        let resolved = resolve("hconcat:\n  - chart: \".\"\n", dir.path()).expect("resolves");
        assert_eq!(resolved.missing, ["."]);
    }
}
