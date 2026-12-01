CREATE OR REPLACE TABLE "orders_countries" AS
SELECT t.*, k.iso_a3 FROM "orders" AS t LEFT JOIN (SELECT n.name_key AS match_key, n.iso_a3 FROM (SELECT name_key, min(iso_a3) AS iso_a3 FROM "country_names" GROUP BY name_key) AS n JOIN (SELECT DISTINCT iso_a3 FROM "countries") AS c ON c.iso_a3 = n.iso_a3) AS k ON k.match_key = NULLIF(strip_accents(lower(trim(t."country"))), '')
