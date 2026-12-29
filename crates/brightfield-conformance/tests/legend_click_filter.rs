//! Legend click-to-filter.
//!
//! A spec binding a standalone legend to a selection — `legend: color
//! as: $sel for: scatter` — parses clean (the `as:` binding rides the legend
//! option bag; no Unimplemented vocabulary) and preflights Implemented at the
//! legend surface. A symbol legend is drawn too, so `legend: symbol as: $sel`
//! parses and preflights the same way.

use brightfield_conformance::{preflight, ComponentIdentity, Surface};
use brightfield_spec::{parse_spec, ComponentKind, Format, ParseWarning};

/// The SHIPPED example: the conformance gate pins the real
/// `examples/legend-select.yaml`, not a hand-inlined near-copy that could
/// drift from what users actually run.
const LEGEND_AS_BINDING: &str = include_str!("../../../examples/legend-select.yaml");

#[test]
fn legend_as_binding_parses_and_preflights_implemented() {
    let parsed = parse_spec(LEGEND_AS_BINDING, Format::Yaml).expect("bound-legend spec parses");

    // No known-but-unimplemented vocabulary is flagged by the binding.
    for w in &parsed.warnings {
        assert!(
            !matches!(w, ParseWarning::Unimplemented { .. }),
            "a bound colour legend must not warn Unimplemented: {w:?}"
        );
    }

    // Preflight records only non-Implemented components, so the bound legend
    // must not appear at all (mirrors the display-only form).
    let report = preflight(&parsed.spec);
    let legend_entries: Vec<&_> = report
        .entries
        .iter()
        .filter(|e| {
            matches!(
                e.identity,
                ComponentIdentity::Component(ComponentKind::Legend)
            )
        })
        .collect();
    assert!(
        legend_entries.is_empty(),
        "a bound Implemented legend must not appear in preflight: {legend_entries:?}"
    );

    // The ONLY blocking entries this fixture may report are the bare
    // `plot:`/`hconcat:` layout scaffolding - anything else is a
    // regression hiding behind the Legend-only filter above.
    for entry in report.blocking() {
        assert!(
            matches!(
                entry.identity,
                ComponentIdentity::Component(ComponentKind::Plot)
                    | ComponentIdentity::Component(ComponentKind::HConcat)
            ) && entry.surface == Surface::Layout,
            "unexpected blocking entry beyond the layout scaffolding: {entry:?}"
        );
    }
}

#[test]
fn a_bound_symbol_legend_parses_and_preflights_as_a_colour_one_does() {
    // The replace below must rewrite exactly the ONE legend node — if the
    // example ever grows a second `legend: color` (or a comment containing
    // it), this fixture would silently stop testing what it claims to.
    assert_eq!(
        LEGEND_AS_BINDING.matches("legend: color").count(),
        1,
        "examples/legend-select.yaml must contain exactly one `legend: color`"
    );
    let symbol = LEGEND_AS_BINDING.replace("legend: color", "legend: symbol");
    let parsed = parse_spec(&symbol, Format::Yaml).expect("symbol-legend spec parses");

    assert!(
        !parsed
            .warnings
            .iter()
            .any(|w| matches!(w, ParseWarning::Unimplemented { .. })),
        "`legend: symbol as: $sel` is drawn and must not warn Unimplemented: {:?}",
        parsed.warnings
    );

    let report = preflight(&parsed.spec);
    assert!(
        !report.entries.iter().any(|e| matches!(
            e.identity,
            ComponentIdentity::Component(ComponentKind::Legend)
        )),
        "a symbol legend is drawn and must not appear in preflight: {:?}",
        report.entries
    );
}
