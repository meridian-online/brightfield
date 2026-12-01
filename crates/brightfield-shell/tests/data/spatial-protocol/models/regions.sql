INSTALL spatial;
LOAD spatial;
CREATE OR REPLACE TABLE "regions" AS
WITH raw(name, rate, geom_json) AS (
    VALUES
        ('south-west', 2.5,  '{"type":"Polygon","coordinates":[[[0,0],[12,0],[12,14],[0,14],[0,0]]]}'),
        ('north-west', 7.75, '{"type":"Polygon","coordinates":[[[0,14],[12,14],[12,30],[0,30],[0,14]]]}'),
        ('central',    5.25, '{"type":"Polygon","coordinates":[[[12,0],[26,3],[24,27],[12,30],[12,0]]]}'),
        ('east',       9.5,  '{"type":"MultiPolygon","coordinates":[[[[26,3],[40,0],[40,30],[24,27],[26,3]]]]}')
),
parsed AS (
    SELECT name, rate, ST_GeomFromGeoJSON(geom_json) AS geom
    FROM raw
)
SELECT
    name,
    rate,
    round(ST_Area(geom), 6) AS area,
    ST_AsText(ST_Centroid(geom)) AS centroid_wkt,
    ST_Intersects(geom, ST_Buffer(ST_Point(12, 14), 1.0)) AS touches_hub,
    ST_AsGeoJSON(geom) AS geom_geojson
FROM parsed
ORDER BY name;
