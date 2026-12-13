SELECT country, t1990, t_latest, change_pct
FROM co2_per_capita_change
WHERE grouping = 'G7' AND t_latest >= t1990
ORDER BY change_pct DESC
