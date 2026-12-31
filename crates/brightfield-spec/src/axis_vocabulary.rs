//! Which of Mosaic's axis attributes brightfield reads.
//!
//! A plot's attributes are an open bag, so a key no resolver asks for is
//! carried and dropped without a word: an author who sets
//! `fxTickRotate: 45` sees unrotated names and cannot tell a typing mistake from
//! a gap in brightfield. Two lists settle it.
//!
//! - [`SCHEMA_AXIS_ATTRIBUTES`] is Mosaic's: the axis attribute names its
//!   published schema declares on a plot, a facet axis's among them and the
//!   bare `axis`, `align`, `padding`, `xyDomain`, `facetGrid` and `facetLabel`,
//!   generated at build time from `vendor/mosaic-schema/` by `build.rs` through
//!   [`schema::schema_axis_attribute_names`].
//! - [`READ_AXIS_ATTRIBUTES`] is brightfield's: the names the resolvers in
//!   [`crate::layout`] read.
//!
//! [`unread_axis_attributes`] is what the parser asks, for each plot's own keys
//! and once for `plotDefaults:`, and each name it returns becomes a
//! [`crate::ParseWarning::UnreadAxisAttribute`]. A name absent from the schema
//! is not an axis attribute and is not this module's to judge, so a schema that
//! drops a name stops the warning for it.

pub mod schema;

pub use schema::{is_axis_attribute_name, schema_axis_attribute_names};

include!(concat!(env!("OUT_DIR"), "/schema_axis_attributes.rs"));

/// The axis attributes brightfield reads, each by a resolver in
/// [`crate::layout`]: the insets ([`crate::layout::resolve_plot_insets`]), the
/// titles, the fixed domains, the tick counts and formats, the gridlines, the
/// axis ends, the reverse switches, the scale types, and the settings
/// [`crate::layout::read_scale_settings`] reads of each scale and
/// [`crate::layout::read_axis_settings`] of each axis.
///
/// A card that teaches a resolver a new axis attribute adds its name here in
/// the same edit; `the_read_list_is_what_the_layout_resolvers_read` in
/// `tests/axis_vocabulary_unread.rs` sets each schema name on a plot and fails
/// when a name changes what a resolver returns and is missing here, or is here
/// and changes nothing.
pub const READ_AXIS_ATTRIBUTES: &[&str] = &[
    "align",
    "axis",
    "facetGrid",
    "facetLabel",
    "fxAlign",
    "fxAxis",
    "fxDomain",
    "fxGrid",
    "fxInset",
    "fxInsetLeft",
    "fxInsetRight",
    "fxLabel",
    "fxLabelAnchor",
    "fxLabelOffset",
    "fxPadding",
    "fxPaddingInner",
    "fxPaddingOuter",
    "fxRange",
    "fxReverse",
    "fxRound",
    "fxTickFormat",
    "fxTickPadding",
    "fxTickRotate",
    "fxTickSize",
    "fxTickSpacing",
    "fxTicks",
    "fyAlign",
    "fyAxis",
    "fyDomain",
    "fyGrid",
    "fyInset",
    "fyInsetBottom",
    "fyInsetTop",
    "fyLabel",
    "fyLabelAnchor",
    "fyLabelOffset",
    "fyPadding",
    "fyPaddingInner",
    "fyPaddingOuter",
    "fyRange",
    "fyReverse",
    "fyRound",
    "fyTickFormat",
    "fyTickPadding",
    "fyTickRotate",
    "fyTickSize",
    "fyTickSpacing",
    "fyTicks",
    "grid",
    "padding",
    "xAlign",
    "xAxis",
    "xBase",
    "xClamp",
    "xConstant",
    "xDomain",
    "xExponent",
    "xGrid",
    "xInset",
    "xInsetLeft",
    "xInsetRight",
    "xLabel",
    "xLabelAnchor",
    "xLabelArrow",
    "xLabelOffset",
    "xLine",
    "xNice",
    "xPadding",
    "xPaddingInner",
    "xPaddingOuter",
    "xPercent",
    "xRange",
    "xReverse",
    "xRound",
    "xScale",
    "xTickFormat",
    "xTickPadding",
    "xTickRotate",
    "xTickSize",
    "xTickSpacing",
    "xTicks",
    "xZero",
    "xyDomain",
    "yAlign",
    "yAxis",
    "yBase",
    "yClamp",
    "yConstant",
    "yDomain",
    "yExponent",
    "yGrid",
    "yInset",
    "yInsetBottom",
    "yInsetTop",
    "yLabel",
    "yLabelAnchor",
    "yLabelArrow",
    "yLabelOffset",
    "yLine",
    "yNice",
    "yPadding",
    "yPaddingInner",
    "yPaddingOuter",
    "yPercent",
    "yRange",
    "yReverse",
    "yRound",
    "yScale",
    "yTickFormat",
    "yTickPadding",
    "yTickRotate",
    "yTickSize",
    "yTickSpacing",
    "yTicks",
    "yZero",
];

/// The keys among `keys` that `schema_names` lists as axis attributes and
/// [`READ_AXIS_ATTRIBUTES`] does not, in the order given. A name left undrawn
/// on purpose ([`crate::support::exception_for`]) is not among them.
///
/// The parser passes [`SCHEMA_AXIS_ATTRIBUTES`]; a caller holding the names of
/// some other schema passes those, which is how a test shows the list is the
/// schema's.
pub fn unread_axis_attributes<'a>(
    keys: impl IntoIterator<Item = &'a str>,
    schema_names: &[&str],
) -> Vec<&'a str> {
    keys.into_iter()
        .filter(|key| {
            schema_names.contains(key)
                && !READ_AXIS_ATTRIBUTES.contains(key)
                && crate::support::exception_for(key).is_none()
        })
        .collect()
}
