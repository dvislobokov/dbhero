CREATE TABLE IF NOT EXISTS shop.events
(
    id UInt64,
    created_at DateTime('UTC'),
    category LowCardinality(String),
    payload String,
    INDEX events_by_category category TYPE set(10) GRANULARITY 1
)
ENGINE = MergeTree
PARTITION BY toYYYYMM(created_at)
ORDER BY (created_at, id);

INSERT INTO shop.events
SELECT number,
       toDateTime('2026-01-01 00:00:00', 'UTC') + toIntervalHour(number),
       if(number % 3 = 0, 'order', 'visit'),
       concat('{"items":[{"sku":"SKU-', toString(number % 30), '"}]}')
FROM numbers(1201);
