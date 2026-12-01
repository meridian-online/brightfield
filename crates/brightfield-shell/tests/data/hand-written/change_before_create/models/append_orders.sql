INSERT INTO orders
SELECT * FROM read_csv_auto('data/orders.csv');
