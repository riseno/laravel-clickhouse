-- migrate:up
-- ReplacingMergeTree keeps the highest version of each view once merged, or when read FINAL.
CREATE TABLE page_views {on_cluster} (
    id UInt64,
    site_id UInt32,
    path String,
    duration_ms UInt32,
    version UInt32
) ENGINE = ReplacingMergeTree(version)
ORDER BY (site_id, intHash32(id), id)
SAMPLE BY intHash32(id);

-- migrate:down
DROP TABLE page_views {on_cluster} SYNC;
