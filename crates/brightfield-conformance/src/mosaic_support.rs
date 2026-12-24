//! The page that counts what Brightfield supports of Mosaic's published spec.
//!
//! The names come from Mosaic's own schema and what Brightfield does with each
//! comes from the lists its parser and renderers read, so neither side of the
//! count is typed by hand. The second half counts the recorded differences in
//! `vendor/mosaic-differences/`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use brightfield_spec::axis_vocabulary::{schema_axis_attribute_names, READ_AXIS_ATTRIBUTES};
use brightfield_spec::vocab::{mark_option_is_consumed_by, LegendChannel, SelectionResolution};
use brightfield_spec::{
    parse_spec, Format, ImplStatus, InputKind, InteractorKind, MarkKind, ParseWarning,
};
use serde::Deserialize;
use serde_json::Value;

/// One kind of name: how many Mosaic publishes, and those Brightfield does not
/// act on.
struct Group {
    label: &'static str,
    published: usize,
    unsupported: Vec<String>,
}

impl Group {
    fn new(
        label: &'static str,
        names: &BTreeSet<String>,
        supported: impl Fn(&str) -> bool,
    ) -> Self {
        Self {
            label,
            published: names.len(),
            unsupported: names.iter().filter(|n| !supported(n)).cloned().collect(),
        }
    }
}

/// The definition a `$ref` names, or the node itself.
fn resolve<'a>(schema: &'a Value, node: &'a Value) -> &'a Value {
    node["$ref"]
        .as_str()
        .and_then(|r| r.strip_prefix('#'))
        .and_then(|pointer| schema.pointer(pointer))
        .unwrap_or(node)
}

/// Collects the object forms a definition holds, following its `anyOf` entries.
fn forms<'a>(schema: &'a Value, node: &'a Value, out: &mut Vec<&'a Value>) {
    let node = resolve(schema, node);
    if let Some(any) = node["anyOf"].as_array() {
        for entry in any {
            forms(schema, entry, out);
        }
    } else if node["properties"].is_object() {
        out.push(node);
    }
}

fn definition<'a>(schema: &'a Value, name: &str) -> Vec<&'a Value> {
    let mut out = Vec::new();
    forms(schema, &schema["definitions"][name], &mut out);
    out
}

/// The values a property may hold: its `const`, or its `enum`.
fn values(property: &Value) -> Vec<String> {
    let of = |v: &Value| v.as_str().map(str::to_string);
    match property["enum"].as_array() {
        Some(all) => all.iter().filter_map(of).collect(),
        None => of(&property["const"]).into_iter().collect(),
    }
}

fn names(schema: &Value, definition_name: &str, key: &str) -> BTreeSet<String> {
    definition(schema, definition_name)
        .iter()
        .flat_map(|form| values(&form["properties"][key]))
        .collect()
}

/// Whether a chart whose value or bin is written with `name` parses with every
/// channel computed, given none, one or two arguments, as `name` takes.
fn transform_is_computed(name: &str) -> bool {
    ["", "a", "[a, 1]"].iter().any(|args| {
        [
            format!("mark: barY, data: {{ from: t }}, x: c, y: {{ {name}: {args} }}"),
            format!("mark: rectY, data: {{ from: t }}, x: {{ {name}: {args} }}, y: {{ count: }}"),
        ]
        .iter()
        .any(|mark| {
            parse_spec(&format!("plot:\n  - {{ {mark} }}\n"), Format::Yaml).is_ok_and(|out| {
                !out.warnings.iter().any(|w| {
                    matches!(
                        w,
                        ParseWarning::UnconsumedChannelTransform { .. }
                            | ParseWarning::MalformedTransform { .. }
                    )
                })
            })
        })
    })
}

fn groups(schema: &Value) -> Result<Vec<Group>, String> {
    let done = |status: Option<ImplStatus>| status == Some(ImplStatus::Implemented);
    let mut transforms = BTreeSet::new();
    for kind in ["ColumnTransform", "AggregateTransform", "WindowTransform"] {
        for form in definition(schema, kind) {
            transforms.extend(
                form["required"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|r| r.as_str().map(str::to_string)),
            );
        }
    }
    let mut options = BTreeSet::new();
    for form in definition(schema, "PlotMark") {
        for mark in values(&form["properties"]["mark"]) {
            for key in form["properties"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, _)| k)
            {
                if key != "mark" && key != "data" {
                    options.insert(format!("{mark}.{key}"));
                }
            }
        }
    }
    let axis: BTreeSet<String> = schema_axis_attribute_names(schema)?.into_iter().collect();
    Ok(vec![
        Group::new("Marks", &names(schema, "PlotMark", "mark"), |n| {
            done(MarkKind::from_wire(n).map(MarkKind::status))
        }),
        Group::new(
            "Interactions",
            &names(schema, "PlotInteractor", "select"),
            |n| done(InteractorKind::from_wire(n).map(InteractorKind::status)),
        ),
        Group::new(
            "Selection kinds",
            &names(schema, "Selection", "select"),
            |n| done(SelectionResolution::from_wire(n).map(SelectionResolution::status)),
        ),
        Group::new("Inputs", &names(schema, "Component", "input"), |n| {
            done(InputKind::from_wire(n).map(InputKind::status))
        }),
        Group::new("Legends", &names(schema, "Legend", "legend"), |n| {
            done(LegendChannel::from_wire(n).map(LegendChannel::status))
        }),
        Group::new("Transforms", &transforms, transform_is_computed),
        Group::new("Axis settings", &axis, |n| {
            READ_AXIS_ATTRIBUTES.contains(&n)
        }),
        Group::new("Options on marks", &options, |n| {
            n.split_once('.')
                .is_some_and(|(mark, key)| mark_option_is_consumed_by(mark, key))
        }),
    ])
}

/// A line of a differences file, as far as the count needs it.
#[derive(Deserialize)]
struct Line {
    layer: u8,
    cause: String,
}

#[derive(Deserialize)]
struct Cause {
    id: String,
    missing: String,
}

/// The page, from the schema's text, the examples' names, the folder of recorded
/// differences and the folder of Mosaic's output.
///
/// # Errors
///
/// When the schema or a differences file cannot be read, or the schema no
/// longer publishes one of the kinds counted.
pub fn render(
    schema: &str,
    examples: &[String],
    differences: &Path,
    outputs: &Path,
) -> Result<String, String> {
    let schema: Value = serde_json::from_str(schema).map_err(|e| e.to_string())?;
    let mut page = String::from(
        "# What Brightfield supports of Mosaic's published spec\n\n\
         Generated by `cargo run --bin generate-mosaic-support`; do not edit it by hand. \
         The names are those in Mosaic's published schema, version 0.36.0. A name counts as \
         supported when Brightfield acts on it, which does not say it draws exactly what \
         Mosaic draws: the examples below are what checks that.\n\n\
         ## Names\n\n\
         | Kind | Supported | Published |\n| --- | ---: | ---: |\n",
    );
    let groups = groups(&schema)?;
    for g in &groups {
        if g.published == 0 {
            return Err(format!(
                "the schema publishes no {}",
                g.label.to_lowercase()
            ));
        }
        let _ = writeln!(
            page,
            "| {} | {} | {} |",
            g.label,
            g.published - g.unsupported.len(),
            g.published
        );
    }
    page.push_str("\nNot supported yet:\n\n");
    for g in groups
        .iter()
        .filter(|g| !g.unsupported.is_empty() && g.label != "Options on marks")
    {
        let list: Vec<String> = g.unsupported.iter().map(|n| format!("`{n}`")).collect();
        let _ = writeln!(page, "- **{}:** {}", g.label, list.join(", "));
    }
    page.push_str(
        "\nAn option is counted once for each mark that takes it, and those not supported are \
         too many to list here.\n\n\
         ## Published examples\n\n\
         `docs/mosaic-side-by-side.md` says how each example is compared with Mosaic. These are \
         the differences recorded in `crates/brightfield-conformance/vendor/mosaic-differences/`.\n\n",
    );
    let mut rows = String::new();
    let mut same = 0;
    let mut by_cause: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for name in examples {
        let path = differences.join(format!("{name}.yaml"));
        let lines: Vec<Line> = if path.exists() {
            let text =
                std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            serde_yaml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?
        } else {
            Vec::new()
        };
        same += usize::from(lines.is_empty());
        let drawn = lines.iter().filter(|l| l.layer == 3).count();
        let path = outputs.join(format!("{name}.json"));
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mosaic: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let selected = if mosaic["actions"].as_array().is_some_and(|a| !a.is_empty()) {
            (lines.len() - drawn).to_string()
        } else {
            "no interaction".to_string()
        };
        let _ = writeln!(rows, "| {name} | {drawn} | {selected} |");
        let causes: BTreeSet<&String> = lines.iter().map(|l| &l.cause).collect();
        for cause in causes {
            by_cause.entry(cause.clone()).or_default().0 += 1;
        }
        for line in &lines {
            by_cause.entry(line.cause.clone()).or_default().1 += 1;
        }
    }
    let _ = writeln!(
        page,
        "{same} of {} have no recorded difference.\n\n\
         | Cause | Examples | Differences | What it is |\n| --- | ---: | ---: | --- |",
        examples.len()
    );
    let path = differences.join("gaps.yaml");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let gaps: Vec<Cause> =
        serde_yaml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut ordered: Vec<_> = by_cause.into_iter().collect();
    ordered.sort_by(|a, b| b.1 .0.cmp(&a.1 .0).then_with(|| a.0.cmp(&b.0)));
    for (cause, (examples, count)) in ordered {
        let what = gaps.iter().find(|g| g.id == cause).map_or_else(
            || "Deliberate: see `DEVIATIONS.md`".to_string(),
            |g| g.missing.split_whitespace().collect::<Vec<_>>().join(" "),
        );
        let _ = writeln!(page, "| `{cause}` | {examples} | {count} | {what} |");
    }
    let _ = write!(
        page,
        "\n| Example | Differences in what is drawn | Differences in what an interaction selects |\n\
         | --- | ---: | ---: |\n{rows}"
    );
    Ok(page)
}

#[cfg(test)]
mod tests {
    use super::transform_is_computed;

    #[test]
    fn a_transform_counts_when_its_own_arguments_compute() {
        for name in ["median", "argmax", "row_number", "bin", "count"] {
            assert!(transform_is_computed(name), "{name}");
        }
        assert!(!transform_is_computed("no_such_transform"));
    }
}
