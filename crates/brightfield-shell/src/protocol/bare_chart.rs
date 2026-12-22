//! What the navigator, Run log and Problems say over a chart opened on its
//! own: a Mosaic spec has no Protocol behind it, so the words a Protocol
//! author reads there would describe a file the reader never opened.

use brightfield_workbench::{EmptyState, Icon};

/// How many data sources the navigator names before it counts the rest.
const SOURCES_NAMED: usize = 3;

/// A chart or dashboard the window holds with no Protocol behind it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BareChart {
    /// The spec's file name, or `None` for a chart no file on disk holds, as
    /// a shipped start is.
    pub file: Option<String>,
    /// Whether the spec draws more than one plot.
    pub dashboard: bool,
    /// The names of the spec's data sources, in the order it declares them.
    pub sources: Vec<String>,
}

impl BareChart {
    /// The document as the subject of a sentence: `bars.yaml is a chart
    /// opened on its own`.
    fn opening(&self) -> String {
        let noun = if self.dashboard { "dashboard" } else { "chart" };
        match &self.file {
            Some(file) => format!("{file} is a {noun} opened on its own"),
            None => format!("This is a {noun} opened on its own"),
        }
    }

    /// The data sources as a list in prose, or `None` when `sources` is empty.
    fn sources_named(&self) -> Option<String> {
        let (named, rest) = self.sources.split_at(self.sources.len().min(SOURCES_NAMED));
        match (named, rest.len()) {
            ([], _) => None,
            ([one], 0) => Some(one.clone()),
            ([head @ .., last], 0) => Some(format!("{} and {last}", head.join(", "))),
            (named, more) => Some(format!("{} and {more} more", named.join(", "))),
        }
    }

    /// What the navigator says in place of the Protocol's tables.
    pub(super) fn navigator(&self, icon: Icon) -> EmptyState {
        let reads = self
            .sources_named()
            .map(|sources| format!(" and reads {sources}"))
            .unwrap_or_default();
        EmptyState::new(
            icon,
            "No Protocol is open",
            format!(
                "{}{reads}. Open a data file or a Protocol to list its tables and \
                 steps here.",
                self.opening()
            ),
        )
    }

    /// What the Run log and Problems say: `fills` is what a run would put in
    /// the pane.
    pub(super) fn console(&self, icon: Icon, fills: &str) -> EmptyState {
        EmptyState::new(
            icon,
            "Nothing to run",
            format!(
                "{}, with no steps to run. Open a data file or a Protocol, and {fills}.",
                self.opening()
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(sources: &[&str]) -> Option<String> {
        BareChart {
            file: None,
            dashboard: false,
            sources: sources.iter().map(ToString::to_string).collect(),
        }
        .sources_named()
    }

    #[test]
    fn a_long_list_of_sources_is_cut_to_three_and_a_count() {
        assert_eq!(named(&[]), None);
        assert_eq!(named(&["a"]).as_deref(), Some("a"));
        assert_eq!(named(&["a", "b", "c"]).as_deref(), Some("a, b and c"));
        assert_eq!(
            named(&["a", "b", "c", "d", "e"]).as_deref(),
            Some("a, b, c and 2 more")
        );
    }
}
