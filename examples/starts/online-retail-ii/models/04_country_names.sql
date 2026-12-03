CREATE OR REPLACE TABLE "country_names" AS
SELECT * FROM read_parquet('data/boundaries/country_names.parquet')
