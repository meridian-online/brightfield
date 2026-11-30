//! Preflight `SupportReport` — walks a parsed `Spec` and emits one entry
//! per component whose `ImplStatus` is `Planned` or `Unimplemented`.
//!
//! The walker is deterministic: the same `Spec` produces a bytewise-
//! identical `SupportReport`. Walk order is document order — the order the
//! AST exposes via its `Component::Plot(items)` / `VConcat(items)` shapes.

use brightfield_spec::{ComponentKind, ImplStatus, Mark, SourceSpan, Spec};

use crate::identity::{ComponentIdentity, Surface};

/// One record in the `SupportReport`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupportEntry {
    /// Typed identity of the component (mark kind, interactor kind, etc.).
    pub identity: ComponentIdentity,
    /// The AST position this identity was observed at.
    pub surface: Surface,
    /// Implementation status from the vocabulary registry.
    pub status: ImplStatus,
    /// Best-effort source span; `None` for components without parser-provided
    /// spans (the v1 parser records spans only where the deserialiser supplies
    /// them).
    pub span: Option<SourceSpan>,
}

/// The result of a preflight walk over a parsed spec.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SupportReport {
    /// All entries in document order.
    pub entries: Vec<SupportEntry>,
}

impl SupportReport {
    /// Entries whose status blocks rendering (`ImplStatus::Unimplemented`).
    /// `Planned` entries are advisory, not blocking.
    #[must_use]
    pub fn blocking(&self) -> Vec<&SupportEntry> {
        self.entries
            .iter()
            .filter(|e| e.status == ImplStatus::Unimplemented)
            .collect()
    }

    /// `true` iff there are no blocking entries. The gate between render-ok
    /// and render-error paths.
    #[must_use]
    pub fn is_renderable(&self) -> bool {
        self.blocking().is_empty()
    }
}

/// Walk the AST and collect every component whose implementation status is
/// not `Implemented`. Walk is deterministic; same input → same output.
#[must_use]
pub fn preflight(spec: &Spec) -> SupportReport {
    let mut entries = Vec::new();
    if let Some(root) = &spec.root {
        walk_component(root, false, &mut entries);
    }
    SupportReport { entries }
}

/// Walk `component`, which sits in a plot that draws shapes when `in_geo_plot`.
fn walk_component(
    component: &brightfield_spec::Component,
    in_geo_plot: bool,
    entries: &mut Vec<SupportEntry>,
) {
    use brightfield_spec::Component;
    match component {
        Component::Plot(plot) => {
            maybe_push_layout(ComponentKind::Plot, entries);
            let has_geo = plot.items.iter().any(
                |item| matches!(item, Component::Mark(m) if m.kind == brightfield_spec::MarkKind::Geo),
            );
            for item in &plot.items {
                walk_component(item, has_geo, entries);
            }
        }
        Component::HConcat(cn) => {
            maybe_push_layout(ComponentKind::HConcat, entries);
            for item in &cn.items {
                walk_component(item, false, entries);
            }
        }
        Component::VConcat(cn) => {
            maybe_push_layout(ComponentKind::VConcat, entries);
            for item in &cn.items {
                walk_component(item, false, entries);
            }
        }
        Component::HSpace(_) => maybe_push_layout(ComponentKind::HSpace, entries),
        Component::VSpace(_) => maybe_push_layout(ComponentKind::VSpace, entries),
        Component::Legend(node) => push_legend(node, entries),
        Component::Mark(m) => push_mark(m, entries),
        Component::Interactor(i) => push_interactor(i, in_geo_plot, entries),
        Component::Input(ip) => push_input(ip, entries),
    }
}

fn maybe_push_layout(kind: ComponentKind, entries: &mut Vec<SupportEntry>) {
    let status = kind.status();
    if status != ImplStatus::Implemented {
        entries.push(SupportEntry {
            identity: ComponentIdentity::Component(kind),
            surface: Surface::Layout,
            status,
            span: None,
        });
    }
}

/// A standalone `legend:` node is renderable only when BOTH the Legend
/// component and its declared channel are Implemented — `legend: symbol` /
/// `legend: opacity` have no renderer (their `LegendChannel` stays
/// Unimplemented), so the channel's status decides the entry even though
/// `ComponentKind::Legend` itself is Implemented. The entry keeps the Legend
/// component identity: it is the `legend:` node that cannot render.
fn push_legend(legend: &brightfield_spec::ast::LegendNode, entries: &mut Vec<SupportEntry>) {
    let component_status = ComponentKind::Legend.status();
    let status = if component_status == ImplStatus::Implemented {
        legend.channel.status()
    } else {
        component_status
    };
    if status != ImplStatus::Implemented {
        entries.push(SupportEntry {
            identity: ComponentIdentity::Component(ComponentKind::Legend),
            surface: Surface::Layout,
            status,
            span: None,
        });
    }
}

fn push_mark(mark: &Mark, entries: &mut Vec<SupportEntry>) {
    let status = mark.kind.status();
    if status != ImplStatus::Implemented {
        entries.push(SupportEntry {
            identity: ComponentIdentity::Mark(mark.kind),
            surface: Surface::Mark,
            status,
            span: None,
        });
    }
}

/// Record `interactor` unless it is implemented. A `toggle` on a plot that draws shapes, when
/// `in_geo_plot`, is a click on a shape, which this build draws, as the parser lets it through
/// (`a_toggle_on_a_plot_of_shapes_is_not_blocking`).
fn push_interactor(
    interactor: &brightfield_spec::Interactor,
    in_geo_plot: bool,
    entries: &mut Vec<SupportEntry>,
) {
    let status = interactor.kind.status();
    let shape_toggle = in_geo_plot && interactor.kind == brightfield_spec::InteractorKind::Toggle;
    if status != ImplStatus::Implemented && !shape_toggle {
        entries.push(SupportEntry {
            identity: ComponentIdentity::Interactor(interactor.kind),
            surface: Surface::Interactor,
            status,
            span: None,
        });
    }
}

fn push_input(input: &brightfield_spec::Input, entries: &mut Vec<SupportEntry>) {
    let status = input.kind.status();
    if status != ImplStatus::Implemented {
        entries.push(SupportEntry {
            identity: ComponentIdentity::Input(input.kind),
            surface: Surface::Input,
            status,
            span: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_spec::{parse_spec, Format};

    fn parse(source: &str) -> Spec {
        parse_spec(source, Format::Yaml).expect("valid yaml").spec
    }

    #[test]
    fn dfconf_support_entry_fields_round_trip() {
        // Construct each identity variant → wrap in SupportEntry → access fields.
        use brightfield_spec::{ComponentKind, InputKind, InteractorKind, MarkKind};
        let m = SupportEntry {
            identity: ComponentIdentity::Mark(MarkKind::Line),
            surface: Surface::Mark,
            status: ImplStatus::Unimplemented,
            span: None,
        };
        let i = SupportEntry {
            identity: ComponentIdentity::Interactor(InteractorKind::IntervalX),
            surface: Surface::Interactor,
            status: ImplStatus::Unimplemented,
            span: None,
        };
        let inp = SupportEntry {
            identity: ComponentIdentity::Input(InputKind::Menu),
            surface: Surface::Input,
            status: ImplStatus::Unimplemented,
            span: None,
        };
        let c = SupportEntry {
            identity: ComponentIdentity::Component(ComponentKind::Plot),
            surface: Surface::Layout,
            status: ImplStatus::Unimplemented,
            span: None,
        };
        assert_eq!(m.identity.wire_name(), "line");
        assert_eq!(i.identity.wire_name(), "intervalX");
        assert_eq!(inp.identity.wire_name(), "menu");
        assert_eq!(c.identity.wire_name(), "plot");
    }

    /// A `toggle` on a plot that draws shapes is a click on a shape, which this build draws and
    /// the parser lets through: preflight does not block it there, and still blocks it on a plot
    /// with no `geo` mark, where it does nothing.
    #[test]
    fn a_toggle_on_a_plot_of_shapes_is_not_blocking() {
        use brightfield_spec::InteractorKind;
        let toggles = |report: &SupportReport| {
            report
                .blocking()
                .iter()
                .filter(|e| e.identity == ComponentIdentity::Interactor(InteractorKind::Toggle))
                .count()
        };
        let map = parse(
            "hconcat:\n  - plot:\n    - mark: geo\n      data: { from: t }\n    - select: toggle\n      as: $sel\n  - plot:\n    - mark: dot\n      data: { from: t }\n      x: a\n      y: b\n    - select: toggle\n      as: $sel\n",
        );
        assert_eq!(
            toggles(&preflight(&map)),
            1,
            "only the toggle on the plot without shapes blocks"
        );
    }

    #[test]
    fn dfconf_preflight_reports_unimplemented_mark_only() {
        // Preflight records only non-Implemented marks. `voronoi` is genuinely
        // unimplemented (no renderer/lowerer), so it appears; this captures the
        // spirit: one unimplemented mark → one entry naming it. (geo is now
        // Implemented and would be omitted — the swap stand-in is voronoi.)
        let spec = parse("plot:\n  - mark: voronoi\n    data: { from: t }\n");
        let report = preflight(&spec);
        assert!(report.entries.iter().any(|e| matches!(
            e.identity,
            ComponentIdentity::Mark(brightfield_spec::MarkKind::Voronoi)
        )));
    }

    #[test]
    fn dfconf_preflight_legend_channel_gates_renderability() {
        // ComponentKind::Legend is Implemented, but only
        // the `color` channel renders — `legend: symbol` / `legend: opacity`
        // are still unrenderable (LegendChannel Unimplemented), so the legend
        // arm must consult the CHANNEL status, not just the component's.
        let symbol = parse(
            "hconcat:\n  - plot:\n    - mark: dot\n      data: { from: t }\n  - legend: symbol\n",
        );
        let report = preflight(&symbol);
        let legend_entries: Vec<&SupportEntry> = report
            .entries
            .iter()
            .filter(|e| {
                matches!(
                    e.identity,
                    ComponentIdentity::Component(ComponentKind::Legend)
                )
            })
            .collect();
        assert_eq!(
            legend_entries.len(),
            1,
            "an unrenderable legend channel must surface exactly one entry"
        );
        assert_eq!(legend_entries[0].status, ImplStatus::Unimplemented);
        assert_eq!(legend_entries[0].surface, Surface::Layout);

        // `legend: color` renders end-to-end: no Legend entry at all.
        let color = parse(
            "hconcat:\n  - plot:\n    - mark: dot\n      data: { from: t }\n  - legend: color\n",
        );
        assert!(
            !preflight(&color).entries.iter().any(|e| {
                matches!(
                    e.identity,
                    ComponentIdentity::Component(ComponentKind::Legend)
                )
            }),
            "an Implemented channel must not appear in preflight"
        );
    }

    #[test]
    fn dfconf_preflight_is_deterministic() {
        let src =
            "plot:\n  - mark: line\n    data: { from: t }\n  - mark: dot\n    data: { from: t }\n";
        let spec = parse(src);
        let a = preflight(&spec);
        let b = preflight(&spec);
        assert_eq!(a, b);
    }

    #[test]
    fn dfconf_blocking_filters_unimplemented_only() {
        let mut r = SupportReport::default();
        r.entries.push(SupportEntry {
            identity: ComponentIdentity::Mark(brightfield_spec::MarkKind::Line),
            surface: Surface::Mark,
            status: ImplStatus::Planned,
            span: None,
        });
        r.entries.push(SupportEntry {
            identity: ComponentIdentity::Mark(brightfield_spec::MarkKind::Dot),
            surface: Surface::Mark,
            status: ImplStatus::Unimplemented,
            span: None,
        });
        let blocking = r.blocking();
        assert_eq!(blocking.len(), 1);
        assert_eq!(blocking[0].status, ImplStatus::Unimplemented);
    }

    #[test]
    fn dfconf_is_renderable_matches_blocking() {
        let empty = SupportReport::default();
        assert!(empty.is_renderable());

        let mut planned_only = SupportReport::default();
        planned_only.entries.push(SupportEntry {
            identity: ComponentIdentity::Mark(brightfield_spec::MarkKind::Line),
            surface: Surface::Mark,
            status: ImplStatus::Planned,
            span: None,
        });
        assert!(planned_only.is_renderable());

        let mut has_unimpl = SupportReport::default();
        has_unimpl.entries.push(SupportEntry {
            identity: ComponentIdentity::Mark(brightfield_spec::MarkKind::Dot),
            surface: Surface::Mark,
            status: ImplStatus::Unimplemented,
            span: None,
        });
        assert!(!has_unimpl.is_renderable());
    }
}
