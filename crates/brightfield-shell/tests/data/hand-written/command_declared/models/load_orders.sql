CREATE TABLE orders AS
SELECT * FROM read_csv_auto('build/prepared_orders.csv');
