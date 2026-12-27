//! The name a clause in a selection is held under, and which views that clause
//! does not filter.
//!
//! These are two facts. The name says which interaction published the clause, so
//! two in one plot each keep their own. What it spares is read only under a
//! crossfilter: a brush spares the plot it is drawn on, a nearest-point pick
//! spares the one mark it reads, and an input or a legend spares nothing.
//!
//! Both travel in one string, `<component path>#spares=<what>`, so a selection's
//! clauses stay a list of names and predicates. A name with no `#spares=` is a
//! plot's own path and spares that plot.

use crate::analysis::{plot_node_path, ComponentPath};

/// What separates a component path from what its clause spares. A component path
/// is made of container names, indices and kind names, none of which hold a `#`.
const SPARES: &str = "#spares=";

/// The views a clause does not filter under a crossfilter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spares {
    /// Every mark of the plot the interaction sits in.
    Plot,
    /// One mark, by its component path.
    Mark(ComponentPath),
    /// Nothing: every view bound to the selection is filtered.
    Nothing,
}

/// The contributor name of the interaction at `path`.
#[must_use]
pub fn contributor(path: &str, spares: &Spares) -> ComponentPath {
    let what = match spares {
        Spares::Plot => "plot",
        Spares::Mark(mark) => return ComponentPath(format!("{path}{SPARES}mark:{}", mark.0)),
        Spares::Nothing => "nothing",
    };
    ComponentPath(format!("{path}{SPARES}{what}"))
}

/// The component path a contributor name was made from.
#[must_use]
pub fn component_of(contributor: &str) -> &str {
    contributor
        .split_once(SPARES)
        .map_or(contributor, |(path, _)| path)
}

/// Whether an interaction in the plot at `plot` made this name. A plot's own path
/// counts, since that is the name a clause published for the whole plot has.
#[must_use]
pub fn from_plot(contributor: &str, plot: &str) -> bool {
    let component = component_of(contributor);
    component == plot || (component != contributor && plot_node_path(component) == plot)
}

/// Whether `contributor`'s clause leaves `subscriber` unfiltered under a
/// crossfilter. `subscriber` is a mark's component path.
#[must_use]
pub fn spares(contributor: &str, subscriber: &str) -> bool {
    match contributor.split_once(SPARES) {
        None => contributor == plot_node_path(subscriber),
        Some((path, "plot")) => plot_node_path(path) == plot_node_path(subscriber),
        Some((_, what)) => what
            .strip_prefix("mark:")
            .is_some_and(|mark| mark == subscriber),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOT: &str = "root/hconcat[0]/plot[0]/mark[dot]";
    const LINE: &str = "root/hconcat[0]/plot[1]/mark[line]";
    const ELSEWHERE: &str = "root/hconcat[1]/plot[0]/mark[dot]";
    const BRUSH: &str = "root/hconcat[0]/plot[2]";

    #[test]
    fn a_plot_path_spares_that_plot_alone() {
        assert!(spares("root/hconcat[0]", DOT));
        assert!(!spares("root/hconcat[0]", ELSEWHERE));
        // An item path with nothing said is no plot's own path.
        assert!(!spares(BRUSH, DOT));
    }

    #[test]
    fn two_interactions_in_one_plot_have_two_names_and_spare_the_same_marks() {
        let first = contributor(BRUSH, &Spares::Plot);
        let second = contributor("root/hconcat[0]/plot[3]", &Spares::Plot);
        assert_ne!(first, second);
        for name in [&first, &second] {
            assert!(spares(&name.0, DOT) && spares(&name.0, LINE));
            assert!(!spares(&name.0, ELSEWHERE));
            assert!(from_plot(&name.0, "root/hconcat[0]"));
            assert!(!from_plot(&name.0, "root/hconcat[1]"));
        }
        assert!(from_plot("root/hconcat[0]", "root/hconcat[0]"));
    }

    #[test]
    fn a_mark_is_spared_without_its_neighbours() {
        let name = contributor(BRUSH, &Spares::Mark(ComponentPath(DOT.to_string())));
        assert!(spares(&name.0, DOT));
        assert!(!spares(&name.0, LINE));
        assert!(!spares(&name.0, ELSEWHERE));
    }

    #[test]
    fn a_legend_inside_a_plot_filters_that_plot() {
        let name = contributor(BRUSH, &Spares::Nothing);
        assert!(!spares(&name.0, DOT));
        assert_eq!(component_of(&name.0), BRUSH);
        assert_eq!(component_of("root/hconcat[0]"), "root/hconcat[0]");
    }
}
