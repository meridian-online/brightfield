//! Menu widget binding — menu / radio / checkbox.
//!
//! `MenuBinding` is a menu-family widget's dispatch-time identity: the param
//! it writes, its resolved options and its presentation style. It is built
//! from an `Input` AST node here, then resolved and reconciled at assembly by
//! [`crate::menu_resolve`].
//!
//! Radio and checkbox are `style:` PRESENTATIONS of `input: menu`, read
//! from the preserved-verbatim options bag — never new vocabulary
//! (`input: radio` stays a parse error). Every spec this module accepts
//! parses as plain Mosaic `input: menu`.

use brightfield_spec::ast::{Input, SpecValue, ValueOrParamRef};
use brightfield_spec::vocab::InputKind;

/// How an `input: menu` presents (the `style:` key in the options bag).
/// Identical param semantics across all three — presentation-only divergence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuStyle {
    /// Closed box showing the current value; a click opens the option list.
    Menu,
    /// All options rendered expanded, one-of-N; a click commits directly.
    Radio,
    /// A two-option toggle; a click commits the OTHER option.
    Checkbox,
}

/// Marker for options derived from the data (`from:` + `column:` instead of
/// a literal `options:` list), resolved once at assembly via
/// `Session::distinct_values`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivedOptions {
    /// The `from:` source name.
    pub source: String,
    /// The `column:` whose distinct values become the options.
    pub column: String,
}

/// Identity of a menu-family widget at dispatch time: the param it writes,
/// its presentation style, and its option values (typed [`SpecValue`]s).
///
/// Constructed at the UI layer from an `Input` AST node (kind = Menu) via
/// [`MenuBinding::from_input`]. The binding never enters the
/// spec-analysis layer. For a derived-options menu the
/// construction-time `options` are empty and `derived` carries the source;
/// app assembly resolves them (and reconciles the param default) before the
/// binding reaches the window.
#[derive(Debug, Clone, PartialEq)]
pub struct MenuBinding {
    /// Name of the param this widget drives (the `$ident` from `as:`).
    pub param_name: String,
    /// Presentation style (may be degraded to `Menu` at assembly — the
    /// post-reconciliation checkbox/radio rules).
    pub style: MenuStyle,
    /// The option values, preserving each option's SpecValue variant
    /// (a numeric option is NOT stringified). Empty until assembly
    /// resolution when `derived` is `Some`.
    pub options: Vec<SpecValue>,
    /// `Some` when the options derive from a data column (see
    /// [`DerivedOptions`]); provenance is retained after resolution so the
    /// derived-radio degrade rule stays decidable.
    pub derived: Option<DerivedOptions>,
}

impl MenuBinding {
    /// Construct a `MenuBinding` from an `Input` AST node (kind = Menu).
    ///
    /// Returns `(binding, degrade_reasons)` so this framework-free model is the
    /// single source of the CONSTRUCTION-TIME degrade decisions, and assembly
    /// logs what the model surfaced. The construction-time class is an
    /// unknown or non-string `style:` value (falls back to `Menu` + one
    /// reason, held by `style_parses_and_unknown_style_degrades_with_reason`); the
    /// assembly-time classes — post-reconciliation checkbox/radio, cap
    /// truncation — surface at assembly, where the param default and
    /// `distinct_values` result are in scope.
    ///
    /// `None` (no binding) when:
    /// - `as:` is missing (no param to write to), or
    /// - the input is not `kind: Menu`, or
    /// - neither a non-empty literal `options:` list nor a derivable
    ///   `from:`+`column:` source exists AND the style is not checkbox.
    ///
    /// `style: checkbox` with `options:` absent (and no derivable source)
    /// SYNTHESISES the default pair `[Bool(true), Bool(false)]` — the
    /// flagship WHERE-flag shape needs no options list, so it must yield a
    /// working binding, never a silent drop.
    #[must_use]
    pub fn from_input(input: &Input) -> (Option<Self>, Vec<String>) {
        let mut reasons = Vec::new();
        if input.kind != InputKind::Menu {
            return (None, reasons);
        }
        let Some(param_name) = input.as_param.as_ref().map(|p| p.0.clone()) else {
            return (None, reasons);
        };

        let style = match input.options.get("style") {
            None => MenuStyle::Menu,
            Some(ValueOrParamRef::Value(SpecValue::String(s))) => match s.as_str() {
                "menu" => MenuStyle::Menu,
                "radio" => MenuStyle::Radio,
                "checkbox" => MenuStyle::Checkbox,
                other => {
                    reasons.push(format!(
                        "menu '{param_name}': unknown style '{other}' — \
                         falling back to menu presentation"
                    ));
                    MenuStyle::Menu
                }
            },
            Some(other) => {
                reasons.push(format!(
                    "menu '{param_name}': non-string style value {other:?} — \
                     falling back to menu presentation"
                ));
                MenuStyle::Menu
            }
        };

        // Literal options list, each value's SpecValue variant preserved.
        let literal: Option<Vec<SpecValue>> = match input.options.get("options") {
            Some(ValueOrParamRef::Value(SpecValue::Array(items))) if !items.is_empty() => {
                Some(items.clone())
            }
            _ => None,
        };

        // Derived marker: options absent, from/column present.
        let column = match input.options.get("column") {
            Some(ValueOrParamRef::Value(SpecValue::String(c))) => Some(c.clone()),
            _ => None,
        };
        let derived = match (&literal, &input.from_source, column) {
            (None, Some(source), Some(column)) => Some(DerivedOptions {
                source: source.clone(),
                column,
            }),
            _ => None,
        };

        let (options, derived) = match (literal, derived) {
            (Some(list), _) => (list, None),
            (None, Some(d)) => (Vec::new(), Some(d)),
            (None, None) if style == MenuStyle::Checkbox => {
                // Checkbox default pair.
                (vec![SpecValue::Bool(true), SpecValue::Bool(false)], None)
            }
            (None, None) => return (None, reasons),
        };

        (
            Some(Self {
                param_name,
                style,
                options,
                derived,
            }),
            reasons,
        )
    }
}

/// Display label for an option value (and the menu box's current-value
/// text). Strings pass through; numerics/bools format naturally; anything
/// exotic falls back to its debug form (an authoring aid, not a crash).
#[must_use]
pub fn option_label(value: &SpecValue) -> String {
    match value {
        SpecValue::String(s) => s.clone(),
        SpecValue::Integer(i) => i.to_string(),
        SpecValue::Float(f) => f.to_string(),
        SpecValue::Bool(b) => b.to_string(),
        SpecValue::Null => "null".to_string(),
        other => format!("{other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_spec::ast::ParamRef;
    use brightfield_spec::vocab::ImplStatus;
    use indexmap::IndexMap;

    /// Build a fixture Input node mimicking
    /// ```yaml
    /// input: menu
    /// as: $region
    /// <extra options bag entries>
    /// ```
    fn menu_fixture(
        as_param: Option<&str>,
        from: Option<&str>,
        extras: &[(&str, SpecValue)],
    ) -> Input {
        let mut options = IndexMap::new();
        for (k, v) in extras {
            options.insert((*k).to_string(), ValueOrParamRef::Value(v.clone()));
        }
        Input {
            kind: InputKind::Menu,
            status: ImplStatus::Implemented,
            as_param: as_param.map(|p| ParamRef(p.to_string())),
            from_source: from.map(str::to_string),
            filter_by: None,
            options,
        }
    }

    fn str_options(vals: &[&str]) -> SpecValue {
        SpecValue::Array(
            vals.iter()
                .map(|v| SpecValue::String((*v).to_string()))
                .collect(),
        )
    }

    // a literal options list preserves each option's SpecValue
    // variant — a numeric option is NOT stringified.
    #[test]
    fn literal_options_preserve_typing() {
        let input = menu_fixture(
            Some("k"),
            None,
            &[(
                "options",
                SpecValue::Array(vec![
                    SpecValue::String("east".to_string()),
                    SpecValue::Integer(7),
                    SpecValue::Float(2.5),
                    SpecValue::Bool(false),
                ]),
            )],
        );
        let (b, reasons) = MenuBinding::from_input(&input);
        let b = b.expect("constructs");
        assert!(reasons.is_empty(), "no degrade reasons: {reasons:?}");
        assert_eq!(b.param_name, "k");
        assert_eq!(b.style, MenuStyle::Menu);
        assert_eq!(
            b.options,
            vec![
                SpecValue::String("east".to_string()),
                SpecValue::Integer(7),
                SpecValue::Float(2.5),
                SpecValue::Bool(false),
            ],
            "option SpecValue variants preserved verbatim"
        );
        assert!(b.derived.is_none());
    }

    // style parsing — radio and checkbox read from the options bag;
    // an unknown style falls back to Menu WITH a surfaced reason (the widened
    // return carries the construction-time degrade decision).
    #[test]
    fn style_parses_and_unknown_style_degrades_with_reason() {
        let radio = menu_fixture(
            Some("k"),
            None,
            &[
                ("style", SpecValue::String("radio".to_string())),
                ("options", str_options(&["a", "b"])),
            ],
        );
        let (b, reasons) = MenuBinding::from_input(&radio);
        assert_eq!(b.expect("constructs").style, MenuStyle::Radio);
        assert!(reasons.is_empty());

        let checkbox = menu_fixture(
            Some("k"),
            None,
            &[
                ("style", SpecValue::String("checkbox".to_string())),
                ("options", str_options(&["on", "off"])),
            ],
        );
        let (b, _) = MenuBinding::from_input(&checkbox);
        assert_eq!(b.expect("constructs").style, MenuStyle::Checkbox);

        let unknown = menu_fixture(
            Some("k"),
            None,
            &[
                ("style", SpecValue::String("dropdown".to_string())),
                ("options", str_options(&["a", "b"])),
            ],
        );
        let (b, reasons) = MenuBinding::from_input(&unknown);
        assert_eq!(
            b.expect("still a usable widget").style,
            MenuStyle::Menu,
            "unknown style falls back to menu presentation"
        );
        assert_eq!(reasons.len(), 1, "exactly one surfaced reason");
        assert!(
            reasons[0].contains("dropdown"),
            "the reason names the unknown style: {}",
            reasons[0]
        );

        // A NON-STRING style value (`style: 1`) takes the Some(other) arm:
        // same fallback to Menu, exactly one surfaced reason.
        let non_string = menu_fixture(
            Some("k"),
            None,
            &[
                ("style", SpecValue::Integer(1)),
                ("options", str_options(&["a", "b"])),
            ],
        );
        let (b, reasons) = MenuBinding::from_input(&non_string);
        assert_eq!(
            b.expect("still a usable widget").style,
            MenuStyle::Menu,
            "a non-string style falls back to menu presentation"
        );
        assert_eq!(reasons.len(), 1, "exactly one surfaced reason: {reasons:?}");
        assert!(
            reasons[0].contains("non-string style"),
            "the reason names the degrade class: {}",
            reasons[0]
        );
    }

    // options absent + from/column present records the Derived
    // marker (resolution happens at assembly, not here).
    #[test]
    fn derived_marker_from_source_and_column() {
        let input = menu_fixture(
            Some("region"),
            Some("athletes"),
            &[("column", SpecValue::String("nationality".to_string()))],
        );
        let (b, reasons) = MenuBinding::from_input(&input);
        let b = b.expect("constructs");
        assert!(reasons.is_empty());
        assert!(b.options.is_empty(), "no options until assembly resolves");
        assert_eq!(
            b.derived,
            Some(DerivedOptions {
                source: "athletes".to_string(),
                column: "nationality".to_string(),
            })
        );
    }

    // missing `as:` yields no binding.
    #[test]
    fn missing_as_param_yields_none() {
        let input = menu_fixture(None, None, &[("options", str_options(&["a", "b"]))]);
        let (b, _) = MenuBinding::from_input(&input);
        assert!(b.is_none(), "no param target, no widget");
    }

    // no options and no derivable source yields None for style
    // menu/radio ONLY (checkbox synthesises — next test).
    #[test]
    fn empty_options_none_for_menu_and_radio_only() {
        // No options key at all.
        let bare = menu_fixture(Some("k"), None, &[]);
        assert!(MenuBinding::from_input(&bare).0.is_none());

        // Explicitly empty list.
        let empty = menu_fixture(Some("k"), None, &[("options", SpecValue::Array(vec![]))]);
        assert!(MenuBinding::from_input(&empty).0.is_none());

        // Radio, empty list.
        let radio_empty = menu_fixture(
            Some("k"),
            None,
            &[
                ("style", SpecValue::String("radio".to_string())),
                ("options", SpecValue::Array(vec![])),
            ],
        );
        assert!(MenuBinding::from_input(&radio_empty).0.is_none());

        // `from:` without `column:` is not derivable.
        let no_column = menu_fixture(Some("k"), Some("t"), &[]);
        assert!(MenuBinding::from_input(&no_column).0.is_none());
    }

    // `style: checkbox` with `options:` absent synthesises the
    // default pair [Bool(true), Bool(false)] — a working binding, never a
    // silent drop (the flagship WHERE-flag shape).
    #[test]
    fn checkbox_default_pair_synthesised() {
        let input = menu_fixture(
            Some("flag"),
            None,
            &[("style", SpecValue::String("checkbox".to_string()))],
        );
        let (b, reasons) = MenuBinding::from_input(&input);
        let b = b.expect("checkbox without options still constructs");
        assert!(reasons.is_empty());
        assert_eq!(b.style, MenuStyle::Checkbox);
        assert_eq!(
            b.options,
            vec![SpecValue::Bool(true), SpecValue::Bool(false)],
            "the synthesised default pair, in checked-first order"
        );
    }

    // Option labels: strings pass through, numerics/bools format naturally.
    #[test]
    fn option_label_formats_scalar_variants() {
        assert_eq!(option_label(&SpecValue::String("east".to_string())), "east");
        assert_eq!(option_label(&SpecValue::Integer(7)), "7");
        assert_eq!(option_label(&SpecValue::Float(2.5)), "2.5");
        assert_eq!(option_label(&SpecValue::Bool(true)), "true");
    }
}
