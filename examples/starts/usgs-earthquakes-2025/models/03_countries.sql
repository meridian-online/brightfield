CREATE OR REPLACE TABLE "countries" AS
SELECT * REPLACE (geom::VARCHAR AS geom) FROM read_parquet('data/boundaries/countries_110m.parquet')
