COPY (
  SELECT
    range AS id,
    CAST(range AS DOUBLE) AS x,
    CAST(range * 2 AS DOUBLE) AS y
  FROM range(48)
) TO 'build/in.parquet' (FORMAT parquet);
