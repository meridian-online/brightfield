//! Stable identities for AST components.
//!
//! The deviation registry and the `SupportReport` both key against typed
//! identities sourced from `brightfield-spec`'s kind-registry enums — never
//! against strings. This guarantees that a deviation recorded today cannot
//! drift out of reference when the parser renames a variant.

use brightfield_spec::{ComponentKind, InputKind, InteractorKind, MarkKind};

/// Typed identity of a Mosaic-recognised component.
///
/// Sealed: adding a new kind of identity requires a registry edit, not a
/// stringly-typed surface. Each variant wraps a kind enum from
/// `brightfield-spec`; `.status()` flows through to the underlying
/// `ImplStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ComponentIdentity {
    /// A mark — `mark: line`, `mark: dot`, etc.
    Mark(MarkKind),
    /// An interactor — `select: intervalX`, etc.
    Interactor(InteractorKind),
    /// An input widget — `input: menu`, etc.
    Input(InputKind),
    /// A layout/composition component — plot, hconcat, vconcat, legend, spacer.
    Component(ComponentKind),
}

impl ComponentIdentity {
    /// Canonical wire name of the component (matches the spec source).
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Mark(k) => k.wire_name(),
            Self::Interactor(k) => k.wire_name(),
            Self::Input(k) => k.wire_name(),
            Self::Component(k) => k.wire_name(),
        }
    }

    /// Implementation status from the underlying vocabulary registry.
    #[must_use]
    pub fn status(self) -> brightfield_spec::ImplStatus {
        match self {
            Self::Mark(k) => k.status(),
            Self::Interactor(k) => k.status(),
            Self::Input(k) => k.status(),
            Self::Component(k) => k.status(),
        }
    }
}

/// The AST position kind where an identity was observed.
///
/// Used by `SupportReport` to distinguish "this mark is unimplemented" from
/// "this interactor is unimplemented" when the same kind-name coincidence
/// happens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Surface {
    /// Inside a `plot:` item, or as a bare composition-level `mark:`.
    Mark,
    /// Inside a `plot:` item as a `select:` entry.
    Interactor,
    /// As a composition-level `input:` widget.
    Input,
    /// A layout shape — `plot`, `hconcat`, `vconcat`, `hspace`, `vspace`, `legend`.
    Layout,
}

impl Surface {
    /// Human-readable name for diagnostics and reports.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mark => "mark",
            Self::Interactor => "interactor",
            Self::Input => "input",
            Self::Layout => "layout",
        }
    }
}

/// The plain name of a Mosaic feature this build does not draw, for the
/// sentence and the banner that say so: `voronoi` is a "Voronoi diagram". A
/// singular noun phrase that reads after "the" and after "Cannot show".
///
/// `None` for a name with no plain form here, which a caller shows as the
/// word the author wrote. Each name listed is one the vocabulary registry
/// holds as unimplemented (`every_plain_feature_name_is_an_unimplemented_registry_name`).
#[must_use]
pub fn plain_feature_name(wire_name: &str) -> Option<&'static str> {
    Some(match wire_name {
        "voronoi" => "Voronoi diagram",
        "voronoiMesh" => "Voronoi mesh",
        "delaunayMesh" => "Delaunay mesh",
        "delaunayLink" => "Delaunay link layer",
        "hull" => "convex hull",
        "waffleX" | "waffleY" => "waffle chart",
        "errorbarX" | "errorbarY" => "error bar layer",
        "image" => "image layer",
        "arrow" => "arrow layer",
        "link" => "link layer",
        "vector" | "vectorX" | "vectorY" => "vector layer",
        "denseLine" => "line density layer",
        "sphere" => "globe outline",
        "graticule" => "map grid",
        "rule" => "rule line",
        "tickX" | "tickY" => "tick mark layer",
        "textX" | "textY" => "text label layer",
        "circle" => "circle layer",
        "frame" => "chart frame layer",
        "axisX" | "axisY" | "axisFx" | "axisFy" => "custom axis layer",
        "gridX" | "gridY" | "gridFx" | "gridFy" => "custom gridline layer",
        "interval" => "drag selection",
        "nearest" | "nearestX" | "nearestY" => "nearest-point selection",
        "toggle" => "click selection",
        "region" => "region selection",
        "pan" | "panX" | "panY" | "panZoom" | "panZoomX" | "panZoomY" => "pan and zoom control",
        "search" => "search box",
        "table" => "table view",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dfconf_identity_wire_name_flows_through() {
        let id = ComponentIdentity::Mark(MarkKind::Line);
        assert_eq!(id.wire_name(), "line");
    }

    #[test]
    fn dfconf_identity_status_flows_through() {
        // MarkKind::Voronoi is genuinely Unimplemented (no renderer/lowerer), so
        // it proves Unimplemented status flows through ComponentIdentity. (Geo is
        // now Implemented and renders end-to-end — the swap stand-in is voronoi.)
        let id = ComponentIdentity::Mark(MarkKind::Voronoi);
        assert_eq!(id.status(), brightfield_spec::ImplStatus::Unimplemented);
    }

    #[test]
    fn dfconf_surface_as_str() {
        assert_eq!(Surface::Mark.as_str(), "mark");
        assert_eq!(Surface::Interactor.as_str(), "interactor");
        assert_eq!(Surface::Input.as_str(), "input");
        assert_eq!(Surface::Layout.as_str(), "layout");
    }

    /// Every wire name the unimplemented marks, interactors, inputs and
    /// components carry.
    fn unimplemented_names() -> Vec<&'static str> {
        use brightfield_spec::ImplStatus::Unimplemented;
        let mut names: Vec<&'static str> = Vec::new();
        names.extend(
            MarkKind::all()
                .iter()
                .filter(|k| k.status() == Unimplemented)
                .map(|k| k.wire_name()),
        );
        names.extend(
            InteractorKind::all()
                .iter()
                .filter(|k| k.status() == Unimplemented)
                .map(|k| k.wire_name()),
        );
        names.extend(
            InputKind::all()
                .iter()
                .filter(|k| k.status() == Unimplemented)
                .map(|k| k.wire_name()),
        );
        names.extend(
            ComponentKind::all()
                .iter()
                .filter(|k| k.status() == Unimplemented)
                .map(|k| k.wire_name()),
        );
        names
    }

    #[test]
    fn plain_feature_name_knows_common_features_and_no_implemented_one() {
        assert_eq!(plain_feature_name("voronoi"), Some("Voronoi diagram"));
        assert_eq!(plain_feature_name("waffleY"), Some("waffle chart"));
        assert_eq!(plain_feature_name("barY"), None);
        assert_eq!(plain_feature_name("no-such-feature"), None);
    }

    /// A plain name for a word the registry does not hold as unimplemented is
    /// a stale entry: the feature was renamed, removed or built.
    #[test]
    fn every_plain_feature_name_is_an_unimplemented_registry_name() {
        let unimplemented = unimplemented_names();
        assert!(unimplemented.contains(&"voronoi"));
        let mut named = 0;
        for name in MarkKind::all()
            .iter()
            .map(|k| k.wire_name())
            .chain(InteractorKind::all().iter().map(|k| k.wire_name()))
            .chain(InputKind::all().iter().map(|k| k.wire_name()))
            .chain(ComponentKind::all().iter().map(|k| k.wire_name()))
        {
            if let Some(plain) = plain_feature_name(name) {
                named += 1;
                assert!(
                    unimplemented.contains(&name),
                    "`{name}` has the plain name {plain:?} and is not unimplemented"
                );
            }
        }
        assert!(named >= 40, "only {named} registry names have a plain name");
    }
}
