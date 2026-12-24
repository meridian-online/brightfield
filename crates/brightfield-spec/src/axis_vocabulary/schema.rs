//! Reading Mosaic's axis attribute names out of its published JSON Schema.
//!
//! Compiled twice: into the crate as `axis_vocabulary::schema`, and into
//! `build.rs` by path, which runs it over the vendored schema to generate
//! `SCHEMA_AXIS_ATTRIBUTES`. One function serves both so the list the parser
//! warns from and the list a test derives from an edited schema cannot be
//! derived two different ways. It uses `serde_json` and `std` alone, because
//! those are what the build script is compiled with.

use std::collections::{BTreeMap, BTreeSet};

/// The plot attributes that act on the axes and are not spelled `x` or `y` and
/// then a capital letter: `grid` and `axis` and `xyDomain` set both axes at
/// once, `padding` and `align` set a band axis's spacing, and `facetGrid` and
/// `facetLabel` are the facet axes' gridlines and label.
const BARE_AXIS_ATTRIBUTES: &[&str] = &[
    "align",
    "axis",
    "facetGrid",
    "facetLabel",
    "grid",
    "padding",
    "xyDomain",
];

/// Whether a plot attribute name is an axis attribute: one of the bare names
/// `grid`, `axis`, `align`, `padding`, `xyDomain`, `facetGrid` and `facetLabel`,
/// or `x` or `y` followed by a capital letter, or a facet axis's name, which is
/// that behind an `f` (`fxLabel`, `fyTickFormat`).
/// The letter rule alone left the bare names out, since `xyDomain` has a
/// lower-case second letter and `facetGrid` has no `x` or `y` after its `f`.
#[must_use]
pub fn is_axis_attribute_name(name: &str) -> bool {
    if BARE_AXIS_ATTRIBUTES.contains(&name) {
        return true;
    }
    let position = name.strip_prefix('f').unwrap_or(name);
    let mut chars = position.chars();
    matches!(chars.next(), Some('x' | 'y')) && chars.next().is_some_and(|c| c.is_ascii_uppercase())
}

/// The axis attribute names a Mosaic schema declares on a plot, sorted: the
/// property names of `definitions.PlotAttributes.properties` that
/// [`is_axis_attribute_name`] accepts. Sorted here rather than left in map
/// order, because whether `serde_json` keeps a document's key order depends on
/// a feature the build script and the crate may not resolve alike.
///
/// # Errors
/// Names the step that failed when the document has no
/// `definitions.PlotAttributes.properties` object.
pub fn schema_axis_attribute_names(schema: &serde_json::Value) -> Result<Vec<String>, String> {
    let mut names = schema_plot_attribute_names(schema)?;
    names.retain(|name| is_axis_attribute_name(name));
    Ok(names)
}

/// Every attribute name a Mosaic schema declares on a plot, sorted.
///
/// # Errors
/// Names the step that failed when the document has no
/// `definitions.PlotAttributes.properties` object.
pub fn schema_plot_attribute_names(schema: &serde_json::Value) -> Result<Vec<String>, String> {
    let properties = schema
        .get("definitions")
        .ok_or("the schema has no `definitions`")?
        .get("PlotAttributes")
        .ok_or("the schema has no `definitions.PlotAttributes`")?
        .get("properties")
        .and_then(serde_json::Value::as_object)
        .ok_or("`definitions.PlotAttributes` has no `properties` object")?;
    let mut names: Vec<String> = properties.keys().cloned().collect();
    names.sort();
    Ok(names)
}

/// Every option a Mosaic schema declares on each mark, both sorted: the
/// property names, `mark` and `data` left out, of each definition whose `mark`
/// property is a constant. A mark the schema gives as a choice of shapes, as it
/// does `densityX` for each base mark it can take, has the options of them all.
///
/// # Errors
/// Says so when the document has no `definitions` object, or none of its
/// definitions is a mark.
pub fn schema_mark_options(
    schema: &serde_json::Value,
) -> Result<Vec<(String, Vec<String>)>, String> {
    let definitions = schema
        .get("definitions")
        .and_then(serde_json::Value::as_object)
        .ok_or("the schema has no `definitions` object")?;
    let mut marks: BTreeMap<&str, BTreeSet<&String>> = BTreeMap::new();
    let shapes = definitions.values().flat_map(|definition| {
        let choices = definition
            .get("anyOf")
            .and_then(serde_json::Value::as_array);
        std::iter::once(definition).chain(choices.into_iter().flatten())
    });
    for shape in shapes {
        let Some(properties) = shape
            .get("properties")
            .and_then(serde_json::Value::as_object)
        else {
            continue;
        };
        let Some(mark) = properties
            .get("mark")
            .and_then(|mark| mark.get("const"))
            .and_then(serde_json::Value::as_str)
        else {
            continue;
        };
        let options = properties
            .keys()
            .filter(|key| *key != "mark" && *key != "data");
        marks.entry(mark).or_default().extend(options);
    }
    if marks.is_empty() {
        return Err("no definition in the schema is a mark".to_string());
    }
    Ok(marks
        .into_iter()
        .map(|(mark, options)| (mark.to_string(), options.into_iter().cloned().collect()))
        .collect())
}
