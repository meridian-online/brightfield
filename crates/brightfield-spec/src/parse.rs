//! Parse entry points, lifting helpers, and re-exports; the `Value` to
//! typed-AST walker lives in `walk.rs`.
//!
//! Parsing is two-stage:
//!
//! 1. Deserialise YAML/JSON into an intermediate [`serde_yaml::Value`].
//! 2. Walk the Value with vocabulary lookup, param-ref lifting at
//!    [`LIFT_SURFACE_FIELDS`] positions, SQL expression tokenisation, and
//!    Option Z handling of unknown-vs-unimplemented names.
//!
//! A textual round-trip through YAML/JSON is NOT a goal of v1; the
//! guarantee is AST idempotence: `parse → serialise → parse` yields an
//! equal Spec, with `ParamRef` canonicalised to `$name` string form.

use std::path::Path;

use crate::ast::{ParamRef, Spec, SpecValue};
use crate::error::{ParseError, SourceSpan};
use crate::expr;

mod serialise;
mod transforms;
mod walk;
mod warnings;

pub use serialise::{serialise_spec, serialise_value, MERIDIAN_COLOR_RANGE_HEX};
pub use transforms::AGGREGATE_CHANNEL_FIELDS;
pub(crate) use transforms::PER_ROW_FIELDS;
use walk::Walker;
pub use warnings::{ChartRef, ParseWarning};

/// Surface of field positions at which a bare `$param` string or a
/// `{param: name}` / `{selection: name}` object is lifted to a structural
/// [`ParamRef`] rather than kept as a string value.
///
/// Pinned to upstream Mosaic 0.24.x `parse-spec.js` `maybeParam` call sites.
/// The list is authoritative — fields not in this list are NEVER lifted, even
/// if they happen to carry a `$`-prefixed string.
pub const LIFT_SURFACE_FIELDS: &[&str] = &[
    // Mark-level
    "filterBy",
    "x",
    "y",
    "x1",
    "x2",
    "y1",
    "y2",
    "z",
    "r",
    "fx",
    "fy",
    "fill",
    "stroke",
    "opacity",
    "fillOpacity",
    "strokeOpacity",
    "strokeWidth",
    "strokeDasharray",
    "strokeLinecap",
    "strokeLinejoin",
    "strokeMiterlimit",
    "strokeDashoffset",
    "mixBlendMode",
    "paintOrder",
    "symbol",
    "text",
    "title",
    "href",
    "src",
    "width",
    "height",
    "rotate",
    "length",
    "shape",
    "anchor",
    "frameAnchor",
    "textAnchor",
    "lineAnchor",
    "lineHeight",
    "lineWidth",
    "textOverflow",
    "monospace",
    "fontFamily",
    "fontSize",
    "fontStyle",
    "fontVariant",
    "fontWeight",
    "interval",
    "domain",
    "range",
    "offset",
    "inset",
    "insetTop",
    "insetRight",
    "insetBottom",
    "insetLeft",
    "dx",
    "dy",
    "padding",
    "paddingInner",
    "paddingOuter",
    "value",
    "order",
    "reverse",
    "sort",
    "tip",
    "channels",
    "pointerEvents",
    "ariaLabel",
    "ariaDescription",
    "ariaHidden",
    "clip",
    "facet",
    "facetAnchor",
    "curve",
    "tension",
    "marker",
    "markerStart",
    "markerMid",
    "markerEnd",
    "bend",
    "pixelSize",
    "binWidth",
    "bandwidth",
    "bins",
    "thresholds",
    "weight",
    "select",
    // Statistical mark options (density / regression)
    "normalize",
    "stack",
    "ci",
    // Interactor/input
    "as",
    // `by:` on a `highlight` interactor names the selection it CONSUMES
    // — lifted to a `Param` ref symmetric with `as:`, so a
    // downstream `HighlightBinding` reads it exactly like a producer's `as:`.
    "by",
    "field",
    "fields",
    "column",
    "columns",
    "source",
    "options",
    "label",
    "format",
    "filter",
    "peers",
    "empty",
    "cross",
    "step",
    "min",
    "max",
    // Legend / plot attributes we might see in option bags
    "for",
    "marginTop",
    "marginRight",
    "marginBottom",
    "marginLeft",
    "xDomain",
    "yDomain",
    "xyDomain",
    "fxDomain",
    "fyDomain",
    "xRange",
    "yRange",
    "colorDomain",
    "colorRange",
    "colorScheme",
    "opacityDomain",
    "opacityRange",
    "symbolDomain",
    "symbolRange",
];

/// Wire format of the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// YAML source (`.yaml` / `.yml`).
    Yaml,
    /// JSON source (`.json`).
    Json,
}

/// Result of a successful parse.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParseOutput {
    /// The parsed Spec.
    pub spec: Spec,
    /// Non-fatal observations.
    pub warnings: Vec<ParseWarning>,
    /// The parent directory of the source file, if parsed from a path.
    /// `None` when parsed from a string. Used by the SQL emitter to resolve
    /// relative `file:` paths against the spec's location.
    pub base_dir: Option<std::path::PathBuf>,
}

/// Parse a Mosaic spec from source text.
///
/// # Errors
/// Returns [`ParseError::YamlSyntax`] / [`ParseError::JsonSyntax`] if the
/// input is not a well-formed document in the declared format;
/// [`ParseError::UnknownName`] for vocabulary not in the registry; and
/// various [`ParseError::SchemaViolation`] / [`ParseError::MalformedDataDef`]
/// / [`ParseError::MalformedParamDef`] variants for structural failures; and
/// [`ParseError::PlotFrame`] for a plot whose size or margins leave it no data
/// area.
pub fn parse_spec(source: &str, format: Format) -> Result<ParseOutput, ParseError> {
    let value: serde_yaml::Value = match format {
        Format::Yaml => serde_yaml::from_str(source).map_err(|e| ParseError::YamlSyntax {
            msg: e.to_string(),
            span: e.location().map(|l| SourceSpan::point(l.index())),
        })?,
        Format::Json => {
            // Route JSON through serde_json first to get JSON-shaped error messages,
            // then convert into a serde_yaml::Value for unified walking.
            let jv: serde_json::Value =
                serde_json::from_str(source).map_err(|e| ParseError::JsonSyntax {
                    msg: e.to_string(),
                    span: None,
                })?;
            json_to_yaml_value(&jv)
        }
    };

    let mut walker = Walker::default();
    let spec = walker.walk_spec(&value)?;
    resolve_unread_axis_origins(&spec, &walker.pending_unread_axis, &mut walker.warnings);
    refuse_unframed_plots(&spec)?;
    Ok(ParseOutput {
        spec,
        warnings: walker.warnings,
        base_dir: None,
    })
}

/// Parse a Mosaic spec from a path. Format is sniffed from the extension
/// (`.yaml` / `.yml` → YAML; `.json` → JSON).
///
/// # Errors
/// Returns [`ParseError::UnknownFormat`] for unrecognised extensions,
/// [`ParseError::Io`] for read failures, or any error from [`parse_spec`].
pub fn parse_spec_path(path: impl AsRef<Path>) -> Result<ParseOutput, ParseError> {
    let path = path.as_ref();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let format = match ext.as_str() {
        "yaml" | "yml" => Format::Yaml,
        "json" => Format::Json,
        other => {
            return Err(ParseError::UnknownFormat {
                ext: other.to_string(),
            })
        }
    };
    let source = std::fs::read_to_string(path)?;
    let mut output = parse_spec(&source, format)?;
    output.base_dir = path.parent().map(std::path::Path::to_path_buf);
    Ok(output)
}

/// Give each plot's own unread axis key the chart it was written on, now that
/// the walk is done and [`crate::layout::chart_label`] can count the file's
/// plots. `pending` pairs a warning's index in `warnings` with the component
/// path of its plot. A key under `plotDefaults:` is not pending and keeps
/// [`ChartRef::PlotDefaults`].
fn resolve_unread_axis_origins(
    spec: &Spec,
    pending: &[(usize, String)],
    warnings: &mut [ParseWarning],
) {
    for (index, path) in pending {
        if let Some(
            ParseWarning::UnreadAxisAttribute { plot, .. }
            | ParseWarning::UnreadPlotSetting { plot, .. },
        ) = warnings.get_mut(*index)
        {
            *plot = ChartRef::of_chart(crate::layout::chart_label_at(spec, path));
        }
    }
}

/// Refuse the first plot, in document order, whose frame leaves it no data
/// area: see [`crate::layout::plot_frame_fault`]. The plots judged are the
/// ones the composition places ([`crate::layout::collect_plot_nodes`]), and
/// the refusal names the plot as [`crate::layout::chart_label`] does.
fn refuse_unframed_plots(spec: &Spec) -> Result<(), ParseError> {
    let plots = crate::layout::collect_plot_nodes(spec);
    let total = plots.len();
    for (index, (_, plot)) in plots.iter().enumerate() {
        if let Some(fault) = crate::layout::plot_frame_fault(plot) {
            return Err(ParseError::PlotFrame {
                plot: crate::layout::chart_label(index, total, plot)
                    .unwrap_or_else(|| "This chart".to_string()),
                fault: Box::new(fault),
                span: None,
            });
        }
    }
    Ok(())
}

/// The plot attribute that turns a plot's regions off: a Brightfield
/// extension to Mosaic, written only as `regions: off`.
pub const REGIONS_KEY: &str = "regions";

/// The one value [`REGIONS_KEY`] takes.
pub const REGIONS_OFF: &str = "off";

/// Whether `value` is the `off` that turns a plot's regions off. A value
/// that is not, `on` among them, is one nothing reads, and
/// [`ParseWarning::InvalidRegionsSwitch`] names it
/// (`an_unknown_regions_value_warns`).
#[must_use]
pub fn is_regions_off(value: &SpecValue) -> bool {
    matches!(value, SpecValue::String(v) if v == REGIONS_OFF)
}

/// An attribute value as [`ParseWarning::InvalidTickFormat`] and
/// [`ParseWarning::UnreadColourKey`] show it: what the author wrote, where it
/// can be written on one line.
pub(crate) fn written_value_text(value: &SpecValue) -> String {
    match value {
        SpecValue::String(s) => s.clone(),
        SpecValue::Integer(n) => n.to_string(),
        SpecValue::Float(f) => f.to_string(),
        SpecValue::Bool(b) => b.to_string(),
        _ => "<non-string>".to_string(),
    }
}

fn maybe_lift(v: &serde_yaml::Value) -> Option<ParamRef> {
    match v {
        serde_yaml::Value::String(s) => dollar_ident(s).map(|n| ParamRef::new(n.to_string())),
        serde_yaml::Value::Mapping(m) => {
            if m.len() != 1 {
                return None;
            }
            for (k, val) in m {
                let key = k.as_str().unwrap_or("");
                if (key == "param" || key == "selection") && val.as_str().is_some() {
                    return val.as_str().map(|n| ParamRef::new(n.to_string()));
                }
            }
            None
        }
        _ => None,
    }
}

/// If `s` is exactly `$ident` (nothing else), return the identifier.
pub(crate) fn dollar_ident(s: &str) -> Option<&str> {
    let b = s.as_bytes();
    if b.len() < 2 || b[0] != b'$' {
        return None;
    }
    if !(b[1].is_ascii_alphabetic() || b[1] == b'_') {
        return None;
    }
    for c in &b[2..] {
        if !(c.is_ascii_alphanumeric() || *c == b'_') {
            return None;
        }
    }
    Some(&s[1..])
}

/// Decide whether a string value is a bare `$ident` (→ `SpecValue::Param`),
/// contains `$ident` outside literal contexts (→ `SpecValue::Expression`),
/// or is a plain literal string.
fn string_to_spec_value(s: &str) -> SpecValue {
    if let Some(n) = dollar_ident(s) {
        return SpecValue::Param(ParamRef::new(n.to_string()));
    }
    let tok = expr::tokenise(s);
    if tok.is_literal() {
        SpecValue::String(s.to_string())
    } else {
        SpecValue::Expression(tok)
    }
}

/// True iff `declared` shares major+minor with [`crate::SUPPORTED_MOSAIC_MAJOR_MINOR`].
/// Pre-release tags (`0.24.0-alpha.1`) and trailing components are ignored for
/// comparison purposes.
fn version_matches(declared: &str) -> bool {
    let (maj_sup, min_sup) = crate::SUPPORTED_MOSAIC_MAJOR_MINOR;
    let stem = declared.split(['-', '+']).next().unwrap_or("");
    let mut parts = stem.split('.');
    let maj = parts.next().and_then(|x| x.parse::<u16>().ok());
    let min = parts.next().and_then(|x| x.parse::<u16>().ok());
    matches!((maj, min), (Some(a), Some(b)) if a == maj_sup && b == min_sup)
}

fn json_to_yaml_value(j: &serde_json::Value) -> serde_yaml::Value {
    match j {
        serde_json::Value::Null => serde_yaml::Value::Null,
        serde_json::Value::Bool(b) => serde_yaml::Value::Bool(*b),
        serde_json::Value::Number(n) => serde_yaml::Value::Number(if let Some(i) = n.as_i64() {
            serde_yaml::Number::from(i)
        } else if let Some(u) = n.as_u64() {
            serde_yaml::Number::from(u)
        } else if let Some(f) = n.as_f64() {
            serde_yaml::Number::from(f)
        } else {
            serde_yaml::Number::from(0)
        }),
        serde_json::Value::String(s) => serde_yaml::Value::String(s.clone()),
        serde_json::Value::Array(a) => {
            serde_yaml::Value::Sequence(a.iter().map(json_to_yaml_value).collect())
        }
        serde_json::Value::Object(o) => {
            let mut m = serde_yaml::Mapping::new();
            for (k, v) in o {
                m.insert(serde_yaml::Value::String(k.clone()), json_to_yaml_value(v));
            }
            serde_yaml::Value::Mapping(m)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{Component, ValueOrParamRef};
    use crate::error::NameSurface;

    #[test]
    fn parse_spec_yaml_entry() {
        let src = "meta:\n  title: hello\n";
        let out = parse_spec(src, Format::Yaml).expect("parses");
        assert_eq!(
            out.spec.meta.as_ref().unwrap().title.as_deref(),
            Some("hello")
        );
    }

    #[test]
    fn parse_spec_json_entry() {
        let src = r#"{"meta":{"title":"hi"}}"#;
        let out = parse_spec(src, Format::Json).expect("parses");
        assert_eq!(out.spec.meta.as_ref().unwrap().title.as_deref(), Some("hi"));
    }

    #[test]
    fn parse_spec_path_unknown_ext() {
        let p = std::path::PathBuf::from("/tmp/nope.toml");
        let err = parse_spec_path(&p).unwrap_err();
        assert!(matches!(err, ParseError::UnknownFormat { .. }));
    }

    #[test]
    fn dollar_ident_detection() {
        assert_eq!(dollar_ident("$brush"), Some("brush"));
        assert_eq!(dollar_ident("$snake_case"), Some("snake_case"));
        assert_eq!(dollar_ident("$a1"), Some("a1"));
        assert_eq!(dollar_ident("$1bad"), None);
        assert_eq!(dollar_ident("$"), None);
        assert_eq!(dollar_ident("plain"), None);
        assert_eq!(dollar_ident("$a b"), None);
    }

    #[test]
    fn maybe_lift_string_and_object_shorthands() {
        let s = serde_yaml::Value::String("$foo".into());
        assert_eq!(maybe_lift(&s), Some(ParamRef::new("foo")));

        let src = "{ param: bar }";
        let v: serde_yaml::Value = serde_yaml::from_str(src).unwrap();
        assert_eq!(maybe_lift(&v), Some(ParamRef::new("bar")));

        let src = "{ selection: sel }";
        let v: serde_yaml::Value = serde_yaml::from_str(src).unwrap();
        assert_eq!(maybe_lift(&v), Some(ParamRef::new("sel")));

        let src = "{ other: x }";
        let v: serde_yaml::Value = serde_yaml::from_str(src).unwrap();
        assert_eq!(maybe_lift(&v), None);
    }

    #[test]
    fn unknown_mark_errors() {
        let src = r#"
plot:
  - mark: fooBar
"#;
        let err = parse_spec(src, Format::Yaml).unwrap_err();
        match err {
            ParseError::UnknownName { name, surface, .. } => {
                assert_eq!(name, "fooBar");
                assert_eq!(surface, NameSurface::Mark);
            }
            other => panic!("expected UnknownName, got {other:?}"),
        }
    }

    #[test]
    fn unimplemented_mark_warns_with_stub() {
        // `rule` is a genuinely-unimplemented mark (no renderer/lowerer), so
        // it still warns. (cell was this test's stub until the density
        // marks promoted it — the swap keeps exactly one always-unimplemented
        // stand-in exercising the warning path.)
        let src = r#"
plot:
  - mark: rule
    x: a
    y: b
"#;
        let out = parse_spec(src, Format::Yaml).expect("parses");
        assert!(out
            .warnings
            .iter()
            .any(|w| matches!(w, ParseWarning::Unimplemented { name, .. } if name == "rule")));
    }

    #[test]
    fn version_match_rules() {
        assert!(version_matches("0.24.0"));
        assert!(version_matches("0.24.1"));
        assert!(version_matches("0.24"));
        assert!(version_matches("0.24.0-alpha.1"));
        assert!(!version_matches("0.23.9"));
        assert!(!version_matches("1.0.0"));
    }

    #[test]
    fn version_mismatch_warns() {
        let src = "meta:\n  version: 0.23.0\n";
        let out = parse_spec(src, Format::Yaml).expect("parses");
        assert!(out
            .warnings
            .iter()
            .any(|w| matches!(w, ParseWarning::VersionMismatch { .. })));
    }

    #[test]
    fn version_match_no_warning() {
        let src = "meta:\n  version: 0.24.2\n";
        let out = parse_spec(src, Format::Yaml).expect("parses");
        assert!(!out
            .warnings
            .iter()
            .any(|w| matches!(w, ParseWarning::VersionMismatch { .. })));
    }

    #[test]
    fn version_absent_no_warning() {
        let src = "meta:\n  title: no version\n";
        let out = parse_spec(src, Format::Yaml).expect("parses");
        assert!(!out
            .warnings
            .iter()
            .any(|w| matches!(w, ParseWarning::VersionMismatch { .. })));
    }

    #[test]
    fn version_invalid_warns() {
        let src = "meta:\n  version: bogus\n";
        let out = parse_spec(src, Format::Yaml).expect("parses");
        assert!(out
            .warnings
            .iter()
            .any(|w| matches!(w, ParseWarning::VersionMismatch { .. })));
    }

    #[test]
    fn strict_context_reject_dollar() {
        let src = "meta:\n  title: $dynamic\n";
        let err = parse_spec(src, Format::Yaml).unwrap_err();
        assert!(matches!(err, ParseError::StrictContextUnresolvedRef { .. }));
    }

    /// verification (spec-mandated): for every entry in
    /// [`LIFT_SURFACE_FIELDS`], placing that field on a Mark's option bag
    /// with a `"$foo"` string form produces `ValueOrParamRef::Param`.
    /// Parametrised — omissions surface as failures, not silent
    /// under-coverage. Mark is chosen as the universal parent because
    /// `Walker::lift_field` is uniformly called for all option-bag walks.
    #[test]
    fn lift_surface_parametrised_string_form() {
        for field in LIFT_SURFACE_FIELDS {
            let src = format!("mark: dot\n{field}: $foo\n");
            let out = parse_spec(&src, Format::Yaml)
                .unwrap_or_else(|e| panic!("parse failed for field `{field}`: {e}"));
            let root = out
                .spec
                .root
                .unwrap_or_else(|| panic!("no root for field `{field}`"));
            let m = match root {
                Component::Mark(m) => m,
                other => panic!("root was not a Mark for field `{field}`: {other:?}"),
            };
            let entry = m
                .options
                .get(*field)
                .unwrap_or_else(|| panic!("mark options has no `{field}` entry"));
            match entry {
                ValueOrParamRef::Param(r) => {
                    assert_eq!(
                        r.to_wire(),
                        "$foo",
                        "field `{field}` lifted, but wrong name"
                    );
                }
                ValueOrParamRef::Value(v) => {
                    panic!("field `{field}` did not lift from string form: kept as Value {v:?}")
                }
            }
        }
    }

    /// verification: same contract as the string-form parametrisation
    /// but with the object shorthand `{param: foo}` at every lift position.
    #[test]
    fn lift_surface_parametrised_object_form() {
        for field in LIFT_SURFACE_FIELDS {
            let src = format!("mark: dot\n{field}: {{ param: foo }}\n");
            let out = parse_spec(&src, Format::Yaml)
                .unwrap_or_else(|e| panic!("parse failed for field `{field}`: {e}"));
            let root = out
                .spec
                .root
                .unwrap_or_else(|| panic!("no root for field `{field}`"));
            let m = match root {
                Component::Mark(m) => m,
                other => panic!("root was not a Mark for field `{field}`: {other:?}"),
            };
            let entry = m
                .options
                .get(*field)
                .unwrap_or_else(|| panic!("mark options has no `{field}` entry"));
            match entry {
                ValueOrParamRef::Param(r) => {
                    assert_eq!(
                        r.to_wire(),
                        "$foo",
                        "field `{field}` lifted, but wrong name"
                    );
                }
                ValueOrParamRef::Value(v) => {
                    panic!("field `{field}` did not lift from object form: kept as Value {v:?}")
                }
            }
        }
    }

    /// `xyDomain` carries a `$param` reference the way `fxDomain` and
    /// `fyDomain` already do. The two parametrised tests above cover this
    /// once `xyDomain` is IN [`LIFT_SURFACE_FIELDS`], but they iterate the
    /// array rather than naming a field, so removing an entry only shrinks
    /// the loop instead of failing it; this test names `xyDomain` directly
    /// and reddens if it is ever removed from the list.
    #[test]
    fn xy_domain_lifts_a_param_reference() {
        let out = parse_spec("mark: dot\nxyDomain: $foo\n", Format::Yaml).expect("parse");
        let root = out.spec.root.expect("root");
        let m = match root {
            Component::Mark(m) => m,
            other => panic!("root was not a Mark: {other:?}"),
        };
        match m.options.get("xyDomain") {
            Some(ValueOrParamRef::Param(r)) => {
                assert_eq!(r.to_wire(), "$foo", "xyDomain lifted, but wrong name");
            }
            other => panic!("xyDomain did not lift a $param reference: {other:?}"),
        }
    }

    /// unknown keys under `meta` parse successfully and emit
    /// exactly one `ParseWarning::UnknownOption { path: "meta", key }`.
    /// Post-D2 contract (narrowed from fatal SchemaViolation).
    #[test]
    fn meta_unknown_key_warns() {
        let src = "meta:\n  credit: Observable\n  title: x\n";
        let out = parse_spec(src, Format::Yaml).expect("parses despite unknown meta key");
        let matches: Vec<_> = out
            .warnings
            .iter()
            .filter(|w| {
                matches!(
                    w,
                    ParseWarning::UnknownOption { path, key }
                        if path == "meta" && key == "credit"
                )
            })
            .collect();
        assert_eq!(
            matches.len(),
            1,
            "expected one UnknownOption warning for meta.credit; got {:?}",
            out.warnings
        );
        // Typed accessor still filled.
        assert_eq!(out.spec.meta.as_ref().unwrap().title.as_deref(), Some("x"));
    }

    /// A file's one unnamed chart is "This chart" in the frame refusal, and its
    /// component path is not printed.
    #[test]
    fn unframed_single_plot_error_uses_this_chart_not_root() {
        let err = parse_spec(
            "plot:\n  - mark: dot\n    x: a\n    y: b\nwidth: 0\n",
            Format::Yaml,
        )
        .expect_err("a plot with no width is refused");
        assert!(matches!(err, ParseError::PlotFrame { .. }), "{err:?}");
        let said = err.to_string();
        assert!(
            said.starts_with("This chart has no room to draw:"),
            "{said}"
        );
        assert!(!said.contains("root"), "{said}");
    }

    /// In a file of several charts the frame refusal names the chart by its
    /// title, its name or its place in the file, never by its component path.
    #[test]
    fn unframed_plot_error_names_the_chart_among_several() {
        for (attrs, label) in [
            ("    title: Revenue\n    name: rev\n", "Revenue"),
            ("    name: units\n", "units"),
            ("", "Chart 2"),
        ] {
            let source = format!(
                concat!(
                    "vconcat:\n",
                    "  - plot:\n",
                    "      - mark: dot\n",
                    "        x: a\n",
                    "        y: b\n",
                    "  - plot:\n",
                    "      - mark: dot\n",
                    "        x: a\n",
                    "        y: b\n",
                    "{}",
                    "    width: 0\n",
                ),
                attrs
            );
            let err = parse_spec(&source, Format::Yaml).expect_err("refused");
            let said = err.to_string();
            assert!(
                said.starts_with(&format!("{label} has no room to draw:")),
                "{said}"
            );
            assert!(!said.contains("vconcat"), "{said}");
        }
    }

    /// A key on a file's one unnamed chart and a key under `plotDefaults:` are
    /// two origins, in the type and in the words.
    #[test]
    fn a_single_charts_own_unread_key_is_not_a_plot_defaults_key() {
        let out = parse_spec(
            "plotDefaults:\n  fyTickRotate: 45\nplot:\n  - mark: dot\n    x: a\n    y: b\n\
             fxTickRotate: 45\n",
            Format::Yaml,
        )
        .expect("parses");
        let unread: Vec<(&str, &ChartRef, String)> = out
            .warnings
            .iter()
            .filter_map(|w| match w {
                ParseWarning::UnreadAxisAttribute { attribute, plot } => {
                    Some((attribute.as_str(), plot, w.to_string()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(unread.len(), 2, "{unread:?}");
        let (_, own, own_said) = unread
            .iter()
            .find(|(attribute, ..)| *attribute == "fxTickRotate")
            .expect("the chart's own key");
        let (_, shared, shared_said) = unread
            .iter()
            .find(|(attribute, ..)| *attribute == "fyTickRotate")
            .expect("the plotDefaults key");
        assert_eq!(**own, ChartRef::ThisChart);
        assert_eq!(**shared, ChartRef::PlotDefaults);
        assert!(own_said.contains("this chart"), "{own_said}");
        assert!(!own_said.contains("every chart"), "{own_said}");
        assert_eq!(
            shared_said,
            "The axis setting `fyTickRotate` under `plotDefaults:` is not supported yet, so \
             Brightfield drew every chart in this file without it."
        );
        assert!(!own_said.contains("plotDefaults"), "{own_said}");
    }

    /// A chart among several is named for its own unread key, and a key it
    /// inherits from `plotDefaults:` is reported there once and not again at
    /// each chart.
    #[test]
    fn an_unread_key_names_its_chart_and_an_inherited_one_is_said_once() {
        let out = parse_spec(
            concat!(
                "plotDefaults:\n",
                "  fyTickRotate: 45\n",
                "vconcat:\n",
                "  - plot:\n",
                "      - mark: dot\n",
                "        x: a\n",
                "        y: b\n",
                "    title: Revenue\n",
                "  - plot:\n",
                "      - mark: dot\n",
                "        x: a\n",
                "        y: b\n",
                "    fxTickRotate: 45\n",
            ),
            Format::Yaml,
        )
        .expect("parses");
        let unread: Vec<(&str, &ChartRef)> = out
            .warnings
            .iter()
            .filter_map(|w| match w {
                ParseWarning::UnreadAxisAttribute { attribute, plot } => {
                    Some((attribute.as_str(), plot))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            unread,
            vec![
                ("fyTickRotate", &ChartRef::PlotDefaults),
                ("fxTickRotate", &ChartRef::Named("Chart 2".to_string())),
            ]
        );
        let said: Vec<String> = out.warnings.iter().map(ToString::to_string).collect();
        assert!(
            said.iter().any(|line| line.starts_with("Chart 2: ")),
            "{said:?}"
        );
        assert!(
            said.iter().all(|line| !line.contains("vconcat")),
            "{said:?}"
        );
    }

    /// case (c) — post-D2: a `meta:` unknown field is not a
    /// `SchemaViolation`; it is a `ParseWarning::UnknownOption`. Locking
    /// the D2 adjustment against regression.
    #[test]
    fn meta_unknown_field_is_warning_not_error() {
        let src = "meta:\n  bogus: x\n  title: t\n";
        let out = parse_spec(src, Format::Yaml).expect("parses under D2");
        assert!(
            out.warnings.iter().any(|w| matches!(
                w,
                ParseWarning::UnknownOption { path, key } if path == "meta" && key == "bogus"
            )),
            "expected UnknownOption warning for meta.bogus, got {:?}",
            out.warnings
        );
    }
}
