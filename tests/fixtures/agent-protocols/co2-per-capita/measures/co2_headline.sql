SELECT
    (SELECT max(year)::DOUBLE FROM clean_co2_per_capita) AS latest_year,
    (SELECT count(*)::BIGINT FROM clean_co2_per_capita) AS clean_rows,
    (SELECT count(*)::BIGINT FROM raw_owid_co2) AS raw_rows,
    (SELECT change_pct::DOUBLE FROM co2_per_capita_change WHERE country = 'China') AS china_change_pct,
    (SELECT t1990::DOUBLE FROM co2_per_capita_change WHERE country = 'China') AS china_t_1990,
    (SELECT t_latest::DOUBLE FROM co2_per_capita_change WHERE country = 'China') AS china_t_latest,
    (SELECT change_pct::DOUBLE FROM co2_per_capita_change WHERE country = 'India') AS india_change_pct,
    (SELECT t1990::DOUBLE FROM co2_per_capita_change WHERE country = 'India') AS india_t_1990,
    (SELECT t_latest::DOUBLE FROM co2_per_capita_change WHERE country = 'India') AS india_t_latest
