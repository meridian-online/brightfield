LOAD spatial;
CREATE OR REPLACE TABLE "declared_summary" AS
SELECT
    count(*) AS total_regions,
    round(sum(ST_Area(ST_GeomFromGeoJSON(geom_geojson))), 6) AS total_geom_area
FROM "regions";
