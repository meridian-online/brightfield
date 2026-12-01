INSTALL spatial FROM core;
LOAD spatial;
CREATE OR REPLACE TABLE "hub_summary" AS
SELECT
    touches_hub,
    count(*) AS region_count,
    round(sum(area), 6) AS total_area,
    round(avg(ST_Area(ST_GeomFromGeoJSON(geom_geojson))), 6) AS mean_geom_area
FROM "regions"
GROUP BY touches_hub
ORDER BY touches_hub;
