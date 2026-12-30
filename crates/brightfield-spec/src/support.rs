//! What Brightfield does with each name in Mosaic's published schema: each
//! plot attribute, and each option on each mark.
//!
//! A name has one status. [`Support::Read`] means a lowerer, a renderer or the
//! window acts on it. [`Support::Exception`] means it is left undrawn on
//! purpose, for the reason [`ExceptionReason`] gives and `deviations.yaml`
//! records at length. [`Support::NotDrawnYet`] is the rest, and
//! `tests/support_census.rs` lists it name by name, so the list can only be
//! changed on purpose.
//!
//! Which names exist is the schema's to say: [`SCHEMA_PLOT_ATTRIBUTES`] and
//! [`SCHEMA_MARK_OPTIONS`] are generated from `vendor/mosaic-schema/`.

use crate::axis_vocabulary::{is_axis_attribute_name, READ_AXIS_ATTRIBUTES};
use crate::vocab::mark_option_is_consumed_by;

include!(concat!(env!("OUT_DIR"), "/schema_support_names.rs"));

/// What Brightfield does with one name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Support {
    /// A lowerer, a renderer or the window acts on it.
    Read,
    /// It is left undrawn on purpose.
    Exception(ExceptionReason),
    /// Nothing acts on it yet, and a file that sets it is told so.
    NotDrawnYet,
}

/// Why a name in Mosaic's schema is left undrawn on purpose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExceptionReason {
    /// It labels, links or takes clicks for an element of a web page.
    WebPage,
    /// It takes CSS, or hints at how a browser should draw.
    BrowserDrawing,
    /// It picks a typeface or a variant of one, and Brightfield draws in the
    /// faces it ships so that a chart looks the same on each machine.
    Typeface,
}

impl ExceptionReason {
    /// The `deviations.yaml` record that says why at length.
    #[must_use]
    pub fn deviation_id(self) -> &'static str {
        match self {
            Self::WebPage => "DEV-0026",
            Self::BrowserDrawing => "DEV-0027",
            Self::Typeface => "DEV-0028",
        }
    }
}

/// The names left undrawn on purpose, on a mark or a plot alike. An axis's own
/// form of one (`xAriaLabel`, `fyFontVariant`) follows the bare name.
const EXCEPTIONS: &[(&str, ExceptionReason)] = &[
    ("ariaDescription", ExceptionReason::WebPage),
    ("ariaHidden", ExceptionReason::WebPage),
    ("ariaLabel", ExceptionReason::WebPage),
    ("crossOrigin", ExceptionReason::WebPage),
    ("fontFamily", ExceptionReason::Typeface),
    ("fontVariant", ExceptionReason::Typeface),
    ("href", ExceptionReason::WebPage),
    ("imageFilter", ExceptionReason::BrowserDrawing),
    ("imageRendering", ExceptionReason::BrowserDrawing),
    ("pointerEvents", ExceptionReason::WebPage),
    ("shapeRendering", ExceptionReason::BrowserDrawing),
    ("style", ExceptionReason::BrowserDrawing),
    ("target", ExceptionReason::WebPage),
];

/// The plot attributes a resolver reads that are not an axis's: the plot's
/// size, shape, name, margins and clip, its colour scale, its opacity scale's ends, range
/// and form, its symbol scale's names and shapes, its radius ends, its length
/// scale and its projection. The axis attributes read are
/// [`READ_AXIS_ATTRIBUTES`].
pub const READ_PLOT_ATTRIBUTES: &[&str] = &[
    "aspectRatio",
    "clip",
    "colorDomain",
    "colorLabel",
    "colorN",
    "colorPivot",
    "colorRange",
    "colorReverse",
    "colorScale",
    "colorScheme",
    "height",
    "inset",
    "lengthScale",
    "margin",
    "marginBottom",
    "marginLeft",
    "marginRight",
    "marginTop",
    "margins",
    "name",
    "opacityDomain",
    "opacityRange",
    "opacityScale",
    "projectionType",
    "rDomain",
    "rRange",
    "symbolDomain",
    "symbolRange",
    "width",
];

/// `xAriaLabel` as `ariaLabel`: an axis attribute's name with its axis taken
/// off, or the name itself when it is no axis's.
fn without_axis(name: &str) -> String {
    let position = name.strip_prefix('f').unwrap_or(name);
    let Some(rest) = position.strip_prefix(['x', 'y']) else {
        return name.to_string();
    };
    let mut chars = rest.chars();
    match chars.next() {
        Some(first) if first.is_ascii_uppercase() => {
            first.to_ascii_lowercase().to_string() + chars.as_str()
        }
        _ => name.to_string(),
    }
}

/// The reason `name` is left undrawn on purpose, when it is.
#[must_use]
pub fn exception_for(name: &str) -> Option<ExceptionReason> {
    let bare = without_axis(name);
    EXCEPTIONS
        .iter()
        .find(|(exception, _)| *exception == bare)
        .map(|(_, reason)| *reason)
}

/// What Brightfield does with the plot attribute `name`.
#[must_use]
pub fn plot_attribute_support(name: &str) -> Support {
    if let Some(reason) = exception_for(name) {
        return Support::Exception(reason);
    }
    let read = if is_axis_attribute_name(name) {
        READ_AXIS_ATTRIBUTES.contains(&name)
    } else {
        READ_PLOT_ATTRIBUTES.contains(&name)
    };
    if read {
        Support::Read
    } else {
        Support::NotDrawnYet
    }
}

/// What Brightfield does with the option `key` on the mark a spec writes as
/// `mark`.
#[must_use]
pub fn mark_option_support(mark: &str, key: &str) -> Support {
    // `imageRendering` is drawn on the marks that are pictures, and left out on
    // the rest.
    if mark_option_is_consumed_by(mark, key) {
        Support::Read
    } else if let Some(reason) = exception_for(key) {
        Support::Exception(reason)
    } else {
        Support::NotDrawnYet
    }
}

/// Whether Mosaic's schema declares `name` on a plot and it is left to this
/// module to judge: an attribute that is not an axis's, which
/// [`crate::axis_vocabulary::unread_axis_attributes`] names, and is not drawn.
#[must_use]
pub fn is_unread_plot_setting(name: &str) -> bool {
    !is_axis_attribute_name(name)
        && SCHEMA_PLOT_ATTRIBUTES.contains(&name)
        && plot_attribute_support(name) == Support::NotDrawnYet
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_axis_form_of_an_exception_is_one_too() {
        for name in ["xAriaLabel", "fyAriaDescription", "fxFontVariant"] {
            assert!(exception_for(name).is_some(), "{name}");
        }
        for name in ["xLabel", "style2", "fill", "xyDomain", "fx", "x"] {
            assert!(exception_for(name).is_none(), "{name}");
        }
    }

    #[test]
    fn a_plot_setting_is_unread_only_when_the_schema_has_it() {
        assert!(is_unread_plot_setting("opacityClamp"));
        assert!(!is_unread_plot_setting("colorScheme"), "it is read");
        // The marks and the legends are drawn from a plot's opacity scale and
        // its symbol scale.
        for name in [
            "opacityDomain",
            "opacityRange",
            "opacityScale",
            "symbolDomain",
            "symbolRange",
        ] {
            assert!(!is_unread_plot_setting(name), "{name} is read");
        }
        assert!(!is_unread_plot_setting("ariaLabel"), "it is an exception");
        assert!(!is_unread_plot_setting("xTickRotate"), "it is an axis's");
        assert!(!is_unread_plot_setting("opacityclamp"), "it is no name");
    }
}
