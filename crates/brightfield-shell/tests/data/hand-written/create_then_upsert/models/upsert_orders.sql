INSERT INTO orders
SELECT order_id, customer, amount
FROM read_csv_auto('data/orders.csv')
ON CONFLICT (order_id) DO UPDATE SET
    customer = excluded.customer,
    amount = excluded.amount;
