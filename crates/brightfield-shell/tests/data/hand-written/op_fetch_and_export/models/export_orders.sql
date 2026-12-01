COPY (
    SELECT order_id, customer_id, amount
    FROM orders
    ORDER BY order_id
) TO 'build/orders_export.csv' (HEADER, DELIMITER ',');
