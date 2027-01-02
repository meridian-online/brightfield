//! The map settings that say what a projection is fitted to and how a conic one
//! is cut: `projectionDomain` and `projectionParallels`.

use indexmap::IndexMap;

use crate::ast::{ParamNode, PlotNode, SpecValue};

use super::{literal_attribute, resolve_projection, ResolvedProjection};

/// The two settings read here, which act on a plot with a map projection alone.
pub const PROJECTION_SHAPE_KEYS: [&str; 2] = ["projectionDomain", "projectionParallels"];

/// A longitude and a latitude, in degrees.
pub type Position = (f64, f64);

/// One shape of a GeoJSON object, its edges great circles.
#[derive(Debug, Clone, PartialEq)]
pub enum GeoShape {
    /// The whole globe, `{ type: Sphere }`: d3's addition to GeoJSON.
    Sphere,
    /// Places.
    Points(Vec<Position>),
    /// A line through places.
    Line(Vec<Position>),
    /// An area by its rings, the outer one first. The inside of a ring is on its
    /// right, as d3 reads it, so an outer ring runs clockwise; one that runs the
    /// other way holds the rest of the globe.
    Polygon(Vec<Vec<Position>>),
}

fn number(value: &SpecValue) -> Option<f64> {
    match value {
        SpecValue::Integer(n) => Some(*n as f64),
        SpecValue::Float(f) if f.is_finite() => Some(*f),
        _ => None,
    }
}

fn items(value: &SpecValue) -> Option<&[SpecValue]> {
    match value {
        SpecValue::Array(items) => Some(items),
        _ => None,
    }
}

fn position(value: &SpecValue) -> Option<Position> {
    let [lon, lat, ..] = items(value)? else {
        return None;
    };
    Some((number(lon)?, number(lat)?))
}

fn positions(value: &SpecValue) -> Option<Vec<Position>> {
    items(value)?.iter().map(position).collect()
}

fn rings(value: &SpecValue) -> Option<Vec<Vec<Position>>> {
    items(value)?.iter().map(positions).collect()
}

/// The shapes of a GeoJSON object: a geometry, a collection of them, a feature,
/// a collection of features, or a `Sphere`. `None` for a value that is no such
/// object. A feature with no geometry has no shape.
#[must_use]
pub fn read_geojson(value: &SpecValue) -> Option<Vec<GeoShape>> {
    let SpecValue::Object(object) = value else {
        return None;
    };
    let Some(SpecValue::String(kind)) = object.get("type") else {
        return None;
    };
    let coordinates = || object.get("coordinates");
    let each = |key: &str| -> Option<Vec<GeoShape>> {
        let parts: Option<Vec<_>> = items(object.get(key)?)?.iter().map(read_geojson).collect();
        Some(parts?.into_iter().flatten().collect())
    };
    Some(match kind.as_str() {
        "Sphere" => vec![GeoShape::Sphere],
        "Point" => vec![GeoShape::Points(vec![position(coordinates()?)?])],
        "MultiPoint" => vec![GeoShape::Points(positions(coordinates()?)?)],
        "LineString" => vec![GeoShape::Line(positions(coordinates()?)?)],
        "MultiLineString" => rings(coordinates()?)?
            .into_iter()
            .map(GeoShape::Line)
            .collect(),
        "Polygon" => vec![GeoShape::Polygon(rings(coordinates()?)?)],
        "MultiPolygon" => items(coordinates()?)?
            .iter()
            .map(|polygon| rings(polygon).map(GeoShape::Polygon))
            .collect::<Option<_>>()?,
        "GeometryCollection" => each("geometries")?,
        "FeatureCollection" => each("features")?,
        "Feature" => match object.get("geometry") {
            None | Some(SpecValue::Null) => Vec::new(),
            Some(geometry) => read_geojson(geometry)?,
        },
        _ => return None,
    })
}

/// The shapes a plot's `projectionDomain` holds, for its map to be fitted to. A
/// `$param` is read through the object it holds.
#[must_use]
pub fn resolve_projection_domain(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
) -> Option<Vec<GeoShape>> {
    read_geojson(literal_attribute(plot, params, "projectionDomain")?)
}

/// Whether the plot names a conic projection that takes standard parallels.
/// `albers-usa` takes none: Observable Plot draws it with its own.
#[must_use]
pub fn takes_parallels(plot: &PlotNode) -> bool {
    use ResolvedProjection as R;
    let fixed = matches!(
        plot.attributes.get("projectionType"),
        Some(SpecValue::String(name)) if name == "albers-usa"
    );
    !fixed
        && matches!(
            resolve_projection(plot),
            Some(R::Albers | R::ConicConformal | R::ConicEqualArea | R::ConicEquidistant)
        )
}

/// The two latitudes a plot's `projectionParallels` names, in degrees, where its
/// projection takes them. A `$param` is read through the value it holds, in
/// place of the pair or of either latitude.
#[must_use]
pub fn resolve_projection_parallels(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
) -> Option<(f64, f64)> {
    let held = |value: &SpecValue| match value {
        SpecValue::Param(param) => match params.get(&param.0)? {
            ParamNode::Value(held) => number(held),
            _ => None,
        },
        value => number(value),
    };
    let [south, north] = items(literal_attribute(plot, params, "projectionParallels")?)? else {
        return None;
    };
    let pair = (held(south)?, held(north)?);
    takes_parallels(plot).then_some(pair)
}

/// What one of [`PROJECTION_SHAPE_KEYS`] takes when `value` is something else;
/// `None` when it is read, and for another key.
pub(super) fn projection_shape_needs(key: &str, value: &SpecValue) -> Option<&'static str> {
    if matches!(value, SpecValue::Null) {
        return None;
    }
    match key {
        "projectionDomain" => read_geojson(value).is_none().then_some("a GeoJSON object"),
        "projectionParallels" => {
            let latitude = |v: &SpecValue| number(v).is_some() || matches!(v, SpecValue::Param(_));
            let pair = items(value).is_some_and(|v| v.len() == 2 && v.iter().all(latitude));
            (!pair).then_some("a list of two latitudes")
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::collect_plot_nodes;
    use crate::{parse_spec, Format};

    fn of(attrs: &str) -> (Option<Vec<GeoShape>>, Option<(f64, f64)>, usize) {
        let text = format!(
            "params:\n  low: 20\n  word: hello\n  land: {{ type: Sphere }}\nplot:\n\
             - {{ mark: dot, data: {{ from: t }}, x: a, y: b }}\n{attrs}"
        );
        let parsed = parse_spec(&text, Format::Yaml).expect("the spec parses");
        let plot = collect_plot_nodes(&parsed.spec)[0].1;
        (
            resolve_projection_domain(plot, &parsed.spec.params),
            resolve_projection_parallels(plot, &parsed.spec.params),
            parsed.warnings.len(),
        )
    }

    #[test]
    fn each_kind_of_geojson_object_is_read() {
        let triangle = vec![(0.0, 0.0), (1.5, 4.0), (3.0, 0.0), (0.0, 0.0)];
        let ring = "[[0, 0], [1.5, 4], [3, 0], [0, 0]]";
        for (object, shapes) in [
            ("{ type: Sphere }".to_string(), vec![GeoShape::Sphere]),
            ("$land".to_string(), vec![GeoShape::Sphere]),
            (
                "{ type: Point, coordinates: [1, 2, 300] }".to_string(),
                vec![GeoShape::Points(vec![(1.0, 2.0)])],
            ),
            (
                format!("{{ type: MultiPoint, coordinates: {ring} }}"),
                vec![GeoShape::Points(triangle.clone())],
            ),
            (
                format!("{{ type: LineString, coordinates: {ring} }}"),
                vec![GeoShape::Line(triangle.clone())],
            ),
            (
                format!("{{ type: MultiLineString, coordinates: [{ring}, {ring}] }}"),
                vec![GeoShape::Line(triangle.clone()); 2],
            ),
            (
                format!("{{ type: Polygon, coordinates: [{ring}] }}"),
                vec![GeoShape::Polygon(vec![triangle.clone()])],
            ),
            (
                format!("{{ type: MultiPolygon, coordinates: [[{ring}], [{ring}]] }}"),
                vec![GeoShape::Polygon(vec![triangle.clone()]); 2],
            ),
            (
                format!(
                    "{{ type: FeatureCollection, features: [{{ type: Feature, geometry: null }}, \
                     {{ type: Feature, geometry: {{ type: GeometryCollection, geometries: \
                     [{{ type: LineString, coordinates: {ring} }}] }} }}] }}"
                ),
                vec![GeoShape::Line(triangle.clone())],
            ),
        ] {
            let (domain, _, warned) = of(&format!(
                "projectionType: mercator\nprojectionDomain: {object}\n"
            ));
            assert_eq!(domain, Some(shapes), "{object}");
            assert_eq!(warned, 0, "{object}");
        }
        for object in [
            "wide",
            "{ type: Circle }",
            "{ type: Point }",
            "{ type: Point, coordinates: [1] }",
            "{ type: LineString, coordinates: [[0, 0], [a, 1]] }",
            "{ coordinates: [1, 2] }",
        ] {
            let (domain, _, warned) = of(&format!(
                "projectionType: mercator\nprojectionDomain: {object}\n"
            ));
            assert_eq!((domain, warned), (None, 1), "{object}");
        }
    }

    #[test]
    fn parallels_are_read_on_a_conic_projection() {
        let read = |kind: &str, pair: &str| {
            let (_, parallels, warned) = of(&format!(
                "projectionType: {kind}\nprojectionParallels: {pair}\n"
            ));
            (parallels, warned)
        };
        for kind in [
            "albers",
            "conic-conformal",
            "conic-equal-area",
            "conic-equidistant",
        ] {
            assert_eq!(read(kind, "[20, 50.5]"), (Some((20.0, 50.5)), 0), "{kind}");
            assert_eq!(read(kind, "[$low, 50]"), (Some((20.0, 50.0)), 0), "{kind}");
            assert_eq!(read(kind, "null"), (None, 0), "{kind}");
        }
        assert_eq!(read("albers-usa", "[20, 50]"), (None, 0));
        assert_eq!(read("mercator", "[20, 50]"), (None, 0));
        assert_eq!(read("albers", "[$word, 50]"), (None, 0));
        for pair in ["20", "[20]", "[20, north]", "[20, 30, 40]", "[20, .nan]"] {
            assert_eq!(read("albers", pair), (None, 1), "{pair}");
        }
    }
}
