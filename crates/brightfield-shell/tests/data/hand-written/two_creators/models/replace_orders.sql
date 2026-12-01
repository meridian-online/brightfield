CREATE OR REPLACE TABLE orders AS
SELECT * FROM read_csv_auto('data/orders_revised.csv');
