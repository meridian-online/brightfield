//! A dashboard file that arranges charts saved beside it.
//!
//! A layout entry `chart: <name>` may stand wherever a component may inside
//! `hconcat:` or `vconcat:`, and names a file in the Protocol's `charts/`
//! folder. This module reads those names so the graph can draw an edge from
//! each chart to the dashboard that arranges it.

use serde_yaml::Value;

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
    use super::chart_names;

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
}
