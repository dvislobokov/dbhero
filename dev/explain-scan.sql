EXPLAIN ANALYZE
WITH purchases AS (
    SELECT o.id AS order_id, c.id AS customer_id, c.name, c.city, o.total,
           sum(o.total) OVER (
               PARTITION BY c.id ORDER BY o.id
           ) AS running_total
    FROM public.orders AS o
    JOIN LATERAL (
        SELECT c.id, c.name, c.city
        FROM public.customers AS c
        WHERE c.id + 0 = o.customer_id
        LIMIT 1
    ) AS c ON true
    WHERE o.total >= 150
),
totals AS (
    SELECT city, customer_id, name, count(*) AS orders_count,
           max(running_total) AS revenue,
           round(avg(total), 2) AS avg_order
    FROM purchases
    GROUP BY city, customer_id, name
    HAVING count(*) >= 2
)
SELECT city, name, orders_count, revenue, avg_order,
       dense_rank() OVER (ORDER BY revenue DESC) AS place,
       round(100 * revenue / nullif(sum(revenue) OVER (), 0), 2) AS share_pct
FROM totals
ORDER BY place, name;
