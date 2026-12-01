CREATE TABLE orders AS
SELECT * FROM read_csv_auto('data/orders.csv');

CREATE TABLE order_summary AS
SELECT
    o.order_id,
    c.customer_name,
    c.region,
    o.amount
FROM orders o
JOIN customers c ON o.customer_id = c.customer_id;
