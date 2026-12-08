//! The schema builder against a real ClickHouse: every column type and table option, `alter`,
//! renames and drops, and the migrations `clickhouse:make:migration` writes. They run when
//! `CLICKHOUSE_TEST_URL` is set, and skip otherwise, except the command's own test.

mod common;

#[path = "stubs/add_referrer_to_sessions_table.rs"]
mod add_referrer_to_sessions_table;
#[path = "stubs/create_sessions_table.rs"]
mod create_sessions_table;

use std::path::Path;

use laravel::testing::prelude::*;
use laravel_clickhouse::schema::raw;
use laravel_clickhouse::{ClickHouseServiceProvider, Connection};

use common::{app, has_table, on_cluster};

async fn clickhouse() -> Connection {
    laravel_clickhouse::default_connection().await.unwrap()
}

/// Each column of `table`, as `name type`, then its default, comment and codec.
async fn columns(table: &str) -> Vec<String> {
    let clickhouse = clickhouse().await;
    let rows: Vec<(String, String, String, String, String, String)> = clickhouse
        .query(
            "SELECT name, type, default_kind, default_expression, comment, compression_codec \
             FROM system.columns WHERE database = ? AND table = ? ORDER BY position",
        )
        .bind(clickhouse.database())
        .bind(table)
        .fetch_all()
        .await
        .unwrap();

    rows.into_iter()
        .map(|(name, kind, default_kind, default, comment, codec)| {
            let mut line = format!("{name} {kind}");
            if !default_kind.is_empty() {
                line += &format!(" {default_kind} {default}");
            }
            if !comment.is_empty() {
                line += &format!(" COMMENT {comment}");
            }
            if !codec.is_empty() {
                line += &format!(" {codec}");
            }
            line
        })
        .collect()
}

/// The table's engine and keys, and the full engine clause with its TTL and settings.
async fn table(table: &str) -> [String; 7] {
    let clickhouse = clickhouse().await;
    let row: (String, String, String, String, String, String, String) = clickhouse
        .query(
            "SELECT engine, partition_key, sorting_key, primary_key, sampling_key, comment, engine_full \
             FROM system.tables WHERE database = ? AND name = ?",
        )
        .bind(clickhouse.database())
        .bind(table)
        .fetch_one()
        .await
        .unwrap();

    [row.0, row.1, row.2, row.3, row.4, row.5, row.6]
}

/// Each data-skipping index on `table`: its name, expression, type and granularity.
async fn indexes(table: &str) -> Vec<(String, String, String, u64)> {
    let clickhouse = clickhouse().await;
    clickhouse
        .query(
            "SELECT name, expr, type_full, granularity FROM system.data_skipping_indices \
             WHERE database = ? AND table = ? ORDER BY name",
        )
        .bind(clickhouse.database())
        .bind(table)
        .fetch_all()
        .await
        .unwrap()
}

#[laravel::test(app = app)]
async fn every_column_type_and_table_option_creates_on_the_server() {
    require_clickhouse!();
    let clickhouse = clickhouse().await;

    clickhouse
        .schema()
        .create("everything", |table| {
            table.uuid("id").default(raw("generateUUIDv4()"));
            table.tiny_integer("tiny");
            table.small_integer("small");
            table.medium_integer("medium");
            table.integer("integer");
            table.big_integer("big").unsigned();
            table.unsigned_integer("site_id");
            table.unsigned_big_integer("version");
            table.float("ratio");
            table.double("score").default(0.5);
            table.decimal("price", 18, 4);
            table.boolean("active").default(true);
            table.string("path").comment("The page's path");
            table.string("country").low_cardinality();
            table.string("referrer").low_cardinality().nullable();
            table.text("body");
            table
                .enumeration("status", ["draft", "live"])
                .default("draft");
            table.json("attributes");
            table.date("day").use_current();
            table.date_time("local_at");
            table.timestamp("viewed_at").precision(3).use_current();
            table.time("opens_at");
            table.year("year");
            table.ulid("ulid");
            table.ip_address("ip");
            table.ip_v4("ip_v4");
            table.array("tags", "LowCardinality(String)");
            table.map("counters", "String", "UInt64");
            table.column("longest_ms", "SimpleAggregateFunction(max, UInt32)");
            table.vector("embedding", 3);
            table.unsigned_integer("duration_ms").codec("T64, ZSTD(1)");
            table.string("path_lower").stored_as("lower(path)");
            table.string("path_upper").virtual_as("upper(path)");

            table
                .index("path")
                .algorithm("bloom_filter(0.01)")
                .granularity(4);
            table.check("known_site", "site_id > 0");

            table.engine("ReplacingMergeTree(version)");
            table.replicated();
            table.partition_by("toYYYYMM(viewed_at)");
            table.order_by(["site_id", "intHash32(integer)", "viewed_at"]);
            table.primary(["site_id", "intHash32(integer)"]);
            table.sample_by("intHash32(integer)");
            table.ttl("viewed_at + INTERVAL 90 DAY");
            table.setting("index_granularity", 4096);
            table.comment("Everything the builder writes");
        })
        .await
        .unwrap();

    assert_eq!(
        columns("everything").await,
        [
            "id UUID DEFAULT generateUUIDv4()",
            "tiny Int8",
            "small Int16",
            "medium Int32",
            "integer Int32",
            "big UInt64",
            "site_id UInt32",
            "version UInt64",
            "ratio Float32",
            "score Float64 DEFAULT 0.5",
            "price Decimal(18, 4)",
            "active Bool DEFAULT true",
            "path String COMMENT The page's path",
            "country LowCardinality(String)",
            "referrer LowCardinality(Nullable(String))",
            "body String",
            "status Enum8('draft' = 1, 'live' = 2) DEFAULT 'draft'",
            "attributes JSON",
            "day Date32 DEFAULT today()",
            "local_at DateTime64(6)",
            "viewed_at DateTime64(3, 'UTC') DEFAULT now64(3)",
            "opens_at Time64(6)",
            "year UInt16",
            "ulid FixedString(26)",
            "ip IPv6",
            "ip_v4 IPv4",
            "tags Array(LowCardinality(String))",
            "counters Map(String, UInt64)",
            "longest_ms SimpleAggregateFunction(max, UInt32)",
            "embedding Array(Float32)",
            "duration_ms UInt32 CODEC(T64, ZSTD(1))",
            "path_lower String MATERIALIZED lower(path)",
            "path_upper String ALIAS upper(path)",
        ]
    );
    let [
        engine,
        partition_key,
        sorting_key,
        primary_key,
        sampling_key,
        comment,
        engine_full,
    ] = table("everything").await;
    let expected = if on_cluster() {
        "ReplicatedReplacingMergeTree"
    } else {
        "ReplacingMergeTree"
    };
    assert_eq!(engine, expected);
    assert_eq!(partition_key, "toYYYYMM(viewed_at)");
    assert_eq!(sorting_key, "site_id, intHash32(integer), viewed_at");
    assert_eq!(primary_key, "site_id, intHash32(integer)");
    assert_eq!(sampling_key, "intHash32(integer)");
    assert_eq!(comment, "Everything the builder writes");
    assert!(
        engine_full.contains("TTL viewed_at + toIntervalDay(90)")
            && engine_full.contains("index_granularity = 4096"),
        "{engine_full}"
    );
    assert_eq!(
        indexes("everything").await,
        [(
            "everything_path_index".to_owned(),
            "path".to_owned(),
            "bloom_filter(0.01)".to_owned(),
            4
        )]
    );
}

#[laravel::test(app = app)]
async fn alter_adds_changes_renames_comments_and_drops_columns_and_indexes() {
    require_clickhouse!();
    let clickhouse = clickhouse().await;
    clickhouse
        .schema()
        .create("visits", |table| {
            table.unsigned_integer("site_id");
            table.string("path");
            table.unsigned_integer("duration");
            table.string("legacy");
            table.order_by("site_id");
        })
        .await
        .unwrap();

    clickhouse
        .schema()
        .alter("visits", |table| {
            table.string("referrer").nullable();
            table.string("path").low_cardinality().change();
            table.rename_column("duration", "duration_ms");
            table.comment_column("site_id", "The site's id");
            table.drop_column("legacy");
            table.index("referrer").algorithm("bloom_filter");
            table.setting("merge_with_ttl_timeout", 3600);
            table.comment("Visits");
        })
        .await
        .unwrap();

    assert_eq!(
        columns("visits").await,
        [
            "site_id UInt32 COMMENT The site's id",
            "path LowCardinality(String)",
            "duration_ms UInt32",
            "referrer Nullable(String)",
        ]
    );
    assert_eq!(
        indexes("visits").await,
        [(
            "visits_referrer_index".to_owned(),
            "referrer".to_owned(),
            "bloom_filter".to_owned(),
            1
        )]
    );
    let [.., comment, engine_full] = table("visits").await;
    assert_eq!(comment, "Visits");
    assert!(
        engine_full.contains("merge_with_ttl_timeout = 3600"),
        "{engine_full}"
    );

    clickhouse
        .schema()
        .alter("visits", |table| {
            table.drop_index("visits_referrer_index");
            table.drop_column("referrer");
        })
        .await
        .unwrap();
    assert!(indexes("visits").await.is_empty());
    assert!(!common::has_column("visits", "referrer").await);
}

#[laravel::test(app = app)]
async fn tables_rename_and_drop() {
    require_clickhouse!();
    let clickhouse = clickhouse().await;
    clickhouse
        .schema()
        .create("drafts", |table| {
            table.string("title");
            table.engine("Memory");
        })
        .await
        .unwrap();
    assert!(has_table("drafts").await);

    clickhouse.schema().rename("drafts", "posts").await.unwrap();
    assert!(!has_table("drafts").await);
    assert!(has_table("posts").await);
    let database = clickhouse.database().to_owned();
    assert!(
        clickhouse
            .schema()
            .has_table(&format!("{database}.posts"))
            .await
            .unwrap()
    );
    assert!(
        clickhouse
            .schema()
            .has_column("posts", "title")
            .await
            .unwrap()
    );

    clickhouse.schema().drop("posts").await.unwrap();
    assert!(!has_table("posts").await);
    clickhouse.schema().drop_if_exists("posts").await.unwrap();
    let error = clickhouse.schema().drop("posts").await.unwrap_err();
    assert!(error.to_string().contains("UNKNOWN_TABLE"), "{error}");
}

#[laravel::test(app = app)]
async fn the_migrations_the_command_writes_run() {
    require_clickhouse!();
    let clickhouse = clickhouse().await;

    create_sessions_table::up(&clickhouse).await.unwrap();
    assert_eq!(
        columns("sessions").await,
        [
            "id UUID DEFAULT generateUUIDv4()",
            "created_at DateTime64(6, 'UTC') DEFAULT now64(6)",
        ]
    );
    add_referrer_to_sessions_table::up(&clickhouse)
        .await
        .unwrap();
    add_referrer_to_sessions_table::down(&clickhouse)
        .await
        .unwrap();

    create_sessions_table::down(&clickhouse).await.unwrap();
    assert!(!has_table("sessions").await);
}

fn in_a_new_application() -> Application {
    let base = std::env::temp_dir().join(format!("laravel-clickhouse-make-{}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();

    Application::configure()
        .for_testing(base)
        .with_providers(|providers| {
            providers.add(ClickHouseServiceProvider::default());
        })
        .create()
}

#[laravel::test(app = in_a_new_application)]
async fn make_migration_writes_a_migration_named_after_the_time(app: Application) {
    app.travel_to(
        "2026-12-08T12:00:00Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    );
    let base = laravel::config().app.base_path.clone();
    let written = |name: &str| {
        let path =
            Path::new(&base).join(format!("database/clickhouse/2026_12_08_120000_{name}.rs"));
        std::fs::read_to_string(path).unwrap()
    };

    app.command("clickhouse:make:migration create_sessions_table")
        .await
        .assert_successful()
        .assert_error_output_contains(
            "Migration created at `database/clickhouse/2026_12_08_120000_create_sessions_table.rs`.",
        );
    assert_eq!(
        written("create_sessions_table"),
        include_str!("stubs/create_sessions_table.rs")
    );

    app.command("clickhouse:make:migration AddReferrerToSessionsTable")
        .await
        .assert_successful();
    assert_eq!(
        written("add_referrer_to_sessions_table"),
        include_str!("stubs/add_referrer_to_sessions_table.rs")
    );

    app.command("clickhouse:make:migration backfill_referrers --table sessions")
        .await
        .assert_successful();
    assert_eq!(
        written("backfill_referrers"),
        include_str!("stubs/add_referrer_to_sessions_table.rs")
    );

    app.command("clickhouse:make:migration create_sessions_table")
        .await
        .assert_failed()
        .assert_error_output_contains("failed to write");
    app.command("clickhouse:make:migration referrers!")
        .await
        .assert_failed()
        .assert_error_output_contains("can only have letters, digits and underscores");

    std::fs::remove_dir_all(base).unwrap();
}
