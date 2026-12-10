-- Every invoice line of both of UCI's sheets, each line once, with the Customer ID
-- replaced by what a dashboard needs from it.
--
-- The two sheets overlap: 'Year 2009-2010' runs to 9 December 2010, and
-- 'Year 2010-2011' starts on 1 December 2010. A line is taken from the first sheet only
-- when it is earlier than anything on the second. InvoiceDate is an Excel serial date,
-- days since 1899-12-30, rounded to the second.
--
-- Only sales and their cancellations are kept: an invoice is six digits, with a C in
-- front for a cancellation. The workbook also holds six bad-debt adjustments numbered
-- with an A, which are bookkeeping rather than anybody's purchase, and one of them
-- (A563185, about £11,062) would otherwise count as the largest order of its month.
--
-- The Customer ID is read here and nowhere else. It becomes `customer_id_recorded`,
-- `customer_first_month` (the month of the customer's first order) and
-- `customer_order_number` (the order's place in that customer's sequence), and the ID
-- itself is not kept. An order is an invoice that is not a cancellation and has a
-- positive value, and `is_order` is kept so the next model selects the same invoices
-- these columns count. Counting the few of no positive value
-- would start some customers' sequences at 2. The value is compared to the penny: a
-- sum of doubles is added in no fixed order, so an invoice whose lines cancel out comes
-- to exactly 0 on one run and a few billionths either side of it on another. Orders
-- are ranked by their earliest line, because 83 invoices have lines stamped a minute or
-- more apart, and ranking lines would give one invoice two numbers.
CREATE OR REPLACE TABLE retail_lines AS
WITH sheets AS (
  SELECT 'Year 2009-2010' AS sheet, *
  FROM read_xlsx('data/online_retail_II.xlsx', sheet = 'Year 2009-2010', all_varchar = true)
  UNION ALL
  SELECT 'Year 2010-2011' AS sheet, *
  FROM read_xlsx('data/online_retail_II.xlsx', sheet = 'Year 2010-2011', all_varchar = true)
),
typed AS (
  SELECT
    sheet,
    Invoice AS invoice,
    StockCode AS stock_code,
    Description AS description,
    CAST(Quantity AS INTEGER) AS quantity,
    TIMESTAMP '1899-12-30'
      + to_microseconds(CAST(round(CAST(InvoiceDate AS DOUBLE) * 86400) AS BIGINT) * 1000000)
      AS invoice_time,
    CAST(Price AS DOUBLE) AS price,
    "Customer ID" AS customer,
    Country AS country
  FROM sheets
),
once AS (
  SELECT *,
         invoice NOT LIKE 'C%' AND round(sum(quantity * price) OVER (PARTITION BY invoice), 2) > 0 AS is_order,
         min(invoice_time) OVER (PARTITION BY invoice) AS invoice_start
  FROM typed
  WHERE (sheet = 'Year 2010-2011'
         OR invoice_time < (SELECT min(invoice_time) FROM typed WHERE sheet = 'Year 2010-2011'))
    AND regexp_full_match(invoice, 'C?[0-9]{6}')
)
SELECT
  invoice,
  stock_code,
  description,
  quantity,
  invoice_time,
  price,
  country,
  is_order,
  customer IS NOT NULL AS customer_id_recorded,
  CASE WHEN customer IS NOT NULL THEN CAST(
    min(CASE WHEN is_order THEN date_trunc('month', invoice_time) END)
      OVER (PARTITION BY customer) AS DATE) END AS customer_first_month,
  CASE WHEN customer IS NOT NULL AND is_order THEN
    dense_rank() OVER (PARTITION BY customer, is_order ORDER BY invoice_start, invoice)
  END AS customer_order_number
FROM once;
