# laravel-clickhouse

[ClickHouse](https://clickhouse.com) for [Laravel Rust](https://laravel.com/rust), the counterpart of [glushkovds/phpclickhouse-laravel](https://github.com/glushkovds/phpclickhouse-laravel) and [glushkovds/clickhouse-builder](https://github.com/glushkovds/clickhouse-builder) for PHP. It reads named connections from the environment, runs SQL with bound values into typed rows, builds common selects, treats a table as a model, inserts batches and streams of rows, and runs migrations written with a schema builder in Laravel's style, or in SQL, with `clickhouse:migrate`. Underneath is [`clickhouse`](https://crates.io/crates/clickhouse), ClickHouse's own Rust client, over its HTTP interface with LZ4 compression.

Requires Rust 1.99 or newer and `laravel-rust` 0.3.0. Add it with the `clickhouse` crate for its `Row` derive and `serde` for yours:

```toml
laravel-clickhouse = "0.2"
clickhouse = "0.15"
serde = { version = "1", features = ["derive"] }
```

For `laravel-rust` 0.2, use `laravel-clickhouse = "0.1"`. Then register the provider in `src/app.rs`, with your [migrations](#migrations) in `database/clickhouse`:

```rust
laravel_clickhouse::migrations!(fn clickhouse_migrations = "database/clickhouse");

// ...
.with_providers(|providers| {
    providers.add(laravel_clickhouse::ClickHouseServiceProvider::default().migrations(clickhouse_migrations()));
})
```

## Configuration

The `default` connection reads these variables:

| Variable | Default | What it sets |
| --- | --- | --- |
| `CLICKHOUSE_URL` | `http://localhost:8123` | The server's HTTP interface. `https://` connects with TLS, through rustls and the webpki roots |
| `CLICKHOUSE_USER` | *none* | The user. Without one, the server's `default` user |
| `CLICKHOUSE_PASSWORD` | *none* | The user's password. It stays out of `Debug` output |
| `CLICKHOUSE_DATABASE` | `default` | The database queries run in |
| `CLICKHOUSE_COMPRESSION` | `lz4` | `lz4`, or `none` for a proxy that can't take compressed data |
| `CLICKHOUSE_CLUSTER` | *none* | The cluster that migrations run [`ON CLUSTER`](#on-a-cluster) |
| `CLICKHOUSE_CONNECTION` | `default` | The connection queries, models and commands use unless they name another |

`ClickHouseConfig` is an ordinary [configuration section](https://laravel.com/rust/docs/configuration), so `with_config` adds named connections, as `add_connection` does in Laravel's `database.rs`, and ClickHouse settings that every query on a connection sends:

```rust
use laravel_clickhouse::{ClickHouseConfig, ConnectionConfig};

.with_config(|config, env| {
    let clickhouse = config.section_mut::<ClickHouseConfig>();
    clickhouse.add_connection(
        "analytics",
        ConnectionConfig {
            url: env.get("ANALYTICS_CLICKHOUSE_URL").unwrap_or_default(),
            database: "analytics".into(),
            ..clickhouse.connections["default"].clone()
        }
        .setting("max_execution_time", "60"),
    );
})
```

The connections are built the first time one is asked for, and connect on their first query, so an unreachable server doesn't stop the application from booting. Clones of a connection share its HTTP connection pool.

## Queries

`laravel_clickhouse::default_connection()` and `laravel_clickhouse::connection("analytics")` return a `Connection`, from anywhere in the application. A handler, command or job can take `Inject<ClickHouse>` instead, and ask it for `clickhouse.connection("analytics")?`.

`query` binds each value to the next `?`. The `clickhouse` crate escapes it, so a quote in a value stays in the value, and a `Vec` or slice binds as an array, for `IN ?`. Rows come back as any `clickhouse::Row`, a tuple, or a single value:

```rust
#[derive(clickhouse::Row, serde::Deserialize)]
struct Visit {
    path: String,
    duration_ms: u32,
}

let clickhouse = laravel_clickhouse::default_connection().await?;

let visits: Vec<Visit> = clickhouse
    .query("SELECT ?fields FROM page_views WHERE site_id = ? AND path IN ?")
    .bind(site_id)
    .bind(["/", "/pricing"])
    .fetch_all()
    .await?;

let views: u64 = clickhouse
    .query("SELECT count() FROM page_views WHERE site_id = ?")
    .bind(site_id)
    .fetch_one()
    .await?;
```

`?fields` stands for the row's columns. `fetch_optional` returns `None` for no row, `execute` runs a statement that returns none, and `fetch` returns a cursor that reads rows as the server streams them. `with_setting` sends a ClickHouse setting with one query.

`query_raw` sends the SQL as written, with [server-side parameters](https://clickhouse.com/docs/interfaces/cli#cli-queries-with-parameters) that ClickHouse binds itself:

```rust
let paths: Vec<String> = clickhouse
    .query_raw("SELECT DISTINCT path FROM page_views WHERE site_id = {site:UInt32}")
    .param("site", site_id)
    .fetch_all()
    .await?;
```

With `query`, the `clickhouse` crate escapes each value as it sends it, and with `query_raw` the server binds the parameters itself. Either way you never format a value into the SQL. For what this crate doesn't wrap, `clickhouse.client()` is the `clickhouse` crate's own `Client`, whose queries have no span.

## The query builder

`laravel_clickhouse::table(..)`, or `connection.table(..)` for a named connection, builds the selects an analytics dashboard runs most:

```rust
#[derive(clickhouse::Row, serde::Deserialize)]
struct Hits {
    path: String,
    hits: u64,
}

let top: Vec<Hits> = laravel_clickhouse::table("page_views")
    .select(["path", "count() AS hits"])
    .where_("site_id", "=", site_id)
    .where_in("path", ["/", "/pricing", "/docs"])
    .group_by(["path"])
    .order_by_desc("hits")
    .limit(10)
    .get()
    .await?;
```

| Method | Adds |
| --- | --- |
| `select(columns)` | The columns or expressions to select. Without it, the row type's fields |
| `where_(column, operator, value)` | `column operator ?`, with `value` bound. The operator is `=`, `!=`, `<>`, `<`, `<=`, `>`, `>=`, `LIKE`, `NOT LIKE`, `ILIKE` or `NOT ILIKE`, and any other panics. Conditions join with `AND` |
| `where_in(column, values)` | `column IN ?`, with the values bound as one array. An empty list matches nothing |
| `group_by(columns)` | `GROUP BY` |
| `order_by(column)`, `order_by_desc(column)` | `ORDER BY`, ascending or descending |
| `limit(rows)` | `LIMIT` |
| `final_()` | `FINAL`, which merges the rows a `ReplacingMergeTree` or `CollapsingMergeTree` hasn't merged yet |
| `sample(share)` | `SAMPLE`, a share of the rows such as `0.1`, on a table with a `SAMPLE BY` key |
| `scope(function)` | Whatever the function adds, for conditional clauses and reusable filters |

`where` and `final` are Rust keywords, hence the underscores. `get` returns every row, and `first` the first or `None`. `count`, `sum`, `avg`, `min` and `max` work on the same `FROM`, `FINAL`, `SAMPLE` and `WHERE`, and leave out the select, grouping, order and limit. `to_sql` returns the SQL with a `?` for each value.

Values are always bound. Table names, columns and expressions are SQL, as in `count() AS hits` or `toDate(viewed_at)`, so never build them from user input. Anything the builder doesn't cover, such as joins, `PREWHERE`, `WITH` or window functions, is a raw `query`.

## Models

A model is a table whose queries return its rows, in the style of Laravel's models and of phpclickhouse-laravel's `BaseModel`. Derive `clickhouse::Row` and serde's traits, and name the table:

```rust
use laravel_clickhouse::{Builder, Model};

#[derive(Debug, clickhouse::Row, serde::Serialize, serde::Deserialize)]
pub struct PageView {
    pub id: u64,
    pub site_id: u32,
    pub path: String,
    pub duration_ms: u32,
}

impl Model for PageView {
    const TABLE: &'static str = "page_views";
    // const CONNECTION: Option<&'static str> = Some("analytics");
    // const KEY: &'static str = "id";
}

impl PageView {
    pub fn on_site(site_id: u32) -> impl FnOnce(Builder<Self>) -> Builder<Self> {
        move |query| query.where_("site_id", "=", site_id)
    }
}
```

| Function | Does |
| --- | --- |
| `PageView::query()` | A [builder](#the-query-builder) whose `get` and `first` return `PageView`s, without `select` and `group_by` |
| `PageView::all()` | Every row |
| `PageView::find(7)` | The first row whose `KEY`, `id` by default, is 7, or `None`. ClickHouse doesn't keep a key unique |
| `PageView::insert(&views)` | Inserts the rows in one `INSERT` |
| `PageView::create(&view)` | Inserts one row |
| `PageView::inserter()` | A buffered [inserter](#inserts) for a stream of rows |
| `PageView::connection()` | The model's connection |

```rust
let slowest: Vec<PageView> = PageView::query()
    .scope(PageView::on_site(42))
    .order_by_desc("duration_ms")
    .limit(10)
    .get()
    .await?;

let views = PageView::query().scope(PageView::on_site(42)).count().await?;
let total: Option<u64> = PageView::query().sum("duration_ms").await?;
let average: Option<f64> = PageView::query().avg("duration_ms").await?;
let longest: Option<u32> = PageView::query().max("duration_ms").await?;
```

`count` returns a `u64`. `sum`, `avg`, `min` and `max` return `None` when no row matches. ClickHouse sums integers into a `UInt64` or `Int64` and floats into a `Float64`, so `sum` returns a `u64`, `i64` or `f64`, while `min` and `max` return the column's own type.

ClickHouse appends rows in batches and merges them in the background, so models leave out what it can't do well: there's no `save`, `update` or `delete` of one row, no relationships or eager loading, no transactions, no timestamps filled in, and no `#[model]` derive, since `Model` is a trait with three constants. To change a row, insert a new version into a `ReplacingMergeTree` and read it `final_()`. For a mass update or delete, run `ALTER TABLE .. UPDATE` or `DELETE FROM` as a raw query.

## Inserts

`connection.insert(table, &rows)` and `Model::insert(&rows)` send the rows in one `INSERT`, which ClickHouse takes whole or not at all. The row type has a field for each column it writes. The `clickhouse` crate checks the types against the table the first time it inserts into it.

For a stream of rows, such as events from a queue, an `Inserter` buffers them into batches. It sends an `INSERT` once it holds 100,000 rows or has been open for a second, which is about what ClickHouse suggests:

```rust
let mut inserter = clickhouse.inserter::<PageView>("page_views");

while let Some(view) = views.next().await {
    inserter.write(&view).await?;
    inserter.commit().await?;
}
inserter.end().await?;
```

`commit` sends the `INSERT` only when it has reached its limit, so call it after each row or each batch you read. `with_max_rows`, `with_max_bytes` and `with_period` change the limits, `force_commit` sends now, and `pending` tells you what's waiting. An inserter dropped without `end` aborts the `INSERT` it has open, so call `end` when the stream ends, or when the worker shuts down.

## Migrations

A migration changes the schema, and optionally undoes the change. As in [Laravel Rust](https://laravel.com/rust/docs/migrations), each one is a Rust file in a directory, `database/clickhouse`, named after the time you wrote it so migrations run in order, and it changes tables with a [schema builder](#the-schema-builder). ClickHouse migrations also roll back, so a file has an `up` and an optional `down`.

### Generating migrations

```sh
cargo run -- clickhouse:make:migration create_page_views_table
```

It writes `database/clickhouse/2026_12_08_120000_create_page_views_table.rs`, named after the current UTC time. As with `make:migration`, a name like `create_page_views_table` or `create_page_views` writes a `create` block for `page_views`, and a name like `add_referrer_to_page_views_table` writes an `alter` block for the table after the last `_to_`, `_from_` or `_in_`. Otherwise the migration starts empty. `--create page_views` or `--table page_views` names the table instead. It never overwrites a file.

### Migration structure

`up` takes the `Connection` and calls `schema()` on it, as a Laravel migration that takes `&laravel::db::Connection` does. `down` undoes it:

```rust
// database/clickhouse/2026_12_08_120000_create_page_views_table.rs
use laravel_clickhouse::Connection;
use laravel_clickhouse::schema::raw;

pub async fn up(clickhouse: &Connection) -> laravel::Result<()> {
    clickhouse
        .schema()
        .create("page_views", |table| {
            table.uuid("id").default(raw("generateUUIDv4()"));
            table.unsigned_integer("site_id");
            table.string("path");
            table.string("country").low_cardinality();
            table.string("referrer").nullable();
            table.unsigned_integer("duration_ms").codec("T64, ZSTD(1)");
            table.timestamp("viewed_at").precision(3).use_current();

            table.index("path").algorithm("bloom_filter").granularity(4);

            table.engine("ReplacingMergeTree");
            table.replicated();
            table.partition_by("toYYYYMM(viewed_at)");
            table.order_by(["site_id", "viewed_at", "id"]);
            table.ttl("viewed_at + INTERVAL 13 MONTH");
        })
        .await
}

pub async fn down(clickhouse: &Connection) -> laravel::Result<()> {
    clickhouse.schema().drop_if_exists("page_views").await
}
```

The connection is there for raw SQL too, such as a backfill: `clickhouse.query(..)`, with `clickhouse.on_cluster()` where `ON CLUSTER` goes.

### Registering migrations

`migrations!` reads the directory at compile time, embeds each `.rs` and `.sql` file directly inside it, and defines a function that returns them, as Laravel's `migrations!` does. Pass them to the provider in `src/app.rs`:

```rust
laravel_clickhouse::migrations!(fn clickhouse_migrations = "database/clickhouse");

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_providers(|providers| {
            providers.add(laravel_clickhouse::ClickHouseServiceProvider::default().migrations(clickhouse_migrations()));
        })
        // ...
}
```

The path is relative to `Cargo.toml`, and subdirectories aren't read. Cargo recompiles when you edit a migration, but it doesn't notice a new file on its own, so watch the directory in `build.rs`, next to Laravel's:

```rust
// build.rs
fn main() {
    println!("cargo::rerun-if-changed=database/migrations");
    println!("cargo::rerun-if-changed=database/clickhouse");
}
```

Laravel Rust's own `migrations!` and `app.migrations()` can't take these, since a step there must take a Laravel database `Transaction` or `Connection`, and its files only run forward. So ClickHouse migrations stay with this provider, whose `.migrations(..)` you can call more than once, as a package would for its own.

## The schema builder

`clickhouse.schema()` creates and changes tables in the style of [Laravel's schema builder](https://laravel.com/rust/docs/schema), with its method names wherever a ClickHouse type matches, and the table settings ClickHouse needs on the same blueprint. Each change runs when you `.await` it, `ON CLUSTER` when the connection has a cluster, and `to_sql()` returns its statements without running them.

| Method | Does |
| --- | --- |
| `create(table, \|table\| ..)` | `CREATE TABLE` with the blueprint's columns, indexes, checks, engine, keys and settings |
| `alter(table, \|table\| ..)` | One `ALTER TABLE` with every change the blueprint makes. Nothing, if it makes none |
| `drop(table)`, `drop_if_exists(table)` | `DROP TABLE .. SYNC`, which fails if the table doesn't exist unless it's `drop_if_exists` |
| `rename(from, to)` | `RENAME TABLE` |
| `has_table(table)`, `has_column(table, column)` | Whether they exist |

A table name may name its database, as in `analytics.page_views`. Table, column, index and check names are quoted. Keys, TTLs, index and check expressions, codecs, and the types `array`, `map` and `column` take are SQL, as in `toYYYYMM(viewed_at)`, so never build them from user input.

### Column types

| Method | ClickHouse type |
| --- | --- |
| `tiny_integer`, `small_integer`, `integer`, `medium_integer`, `big_integer` | `Int8`, `Int16`, `Int32`, `Int32`, `Int64` |
| `unsigned_tiny_integer` .. `unsigned_big_integer`, or `.unsigned()` | `UInt8` .. `UInt64` |
| `float`, `double` | `Float32`, `Float64`. `float` with `.precision(53)` is a `Float64` |
| `decimal(name, total, places)` | `Decimal(total, places)` |
| `boolean` | `Bool` |
| `string`, `char`, `text`, `tiny_text`, `medium_text`, `long_text`, `binary`, `mac_address` | `String`, which has no length |
| `enumeration(name, ["draft", "live"])` | `Enum('draft', 'live')`, numbered from 1 |
| `json`, `jsonb` | `JSON` |
| `date` | `Date32` |
| `date_time` | `DateTime64(6)`, a wall-clock time |
| `timestamp` | `DateTime64(6, 'UTC')`, a moment in time |
| `time` | `Time64(6)` |
| `year` | `UInt16` |
| `uuid`, `ulid` | `UUID`, `FixedString(26)` |
| `ip_address`, `ip_v6`, `ip_v4` | `IPv6`, which holds IPv4 addresses too, and `IPv4` |
| `vector(name, dimensions)` | `Array(Float32)`, with a check that each has `dimensions` values |
| `array(name, "String")` | `Array(String)` |
| `map(name, "String", "UInt64")` | `Map(String, UInt64)` |
| `column(name, "AggregateFunction(uniq, UUID)")` | Any type, as ClickHouse writes it |

Times keep microseconds, as Laravel's `DB_TIME_PRECISION` does, unless `.precision(3)` or another sets the digits.

### Column modifiers

| Modifier | Effect |
| --- | --- |
| `.nullable()` | `Nullable(T)`. ClickHouse keeps a mask beside a nullable column, so prefer a default where an empty value will do |
| `.low_cardinality()` | `LowCardinality(T)`, a dictionary, for a column with few distinct values such as a country. With `.nullable()`, `LowCardinality(Nullable(T))` |
| `.default(value)` | `DEFAULT`: a literal such as `"draft"`, `0` or `false`, which is quoted and escaped, or `raw("generateUUIDv4()")`, which is written as it is |
| `.use_current()` | Defaults a `date` to `today()`, and a `date_time` or `timestamp` to `now64()` |
| `.stored_as(expression)`, `.virtual_as(expression)` | `MATERIALIZED` and `ALIAS`: computed when inserted, or when read |
| `.comment(text)` | `COMMENT` |
| `.codec("Delta, ZSTD(1)")` | `CODEC(..)` |
| `.unsigned()`, `.precision(n)` | As in the types above |
| `.change()` | In `alter`, `MODIFY COLUMN` with this definition instead of `ADD COLUMN` |

A modifier that doesn't apply to its column, such as `.unsigned()` on a string, fails the change with an error that names both.

### Table settings, indexes and checks

| Method | Sets |
| --- | --- |
| `engine("ReplacingMergeTree(version)")` | `ENGINE`, written as ClickHouse writes it: `SummingMergeTree((views, visitors))`, `AggregatingMergeTree`, `CollapsingMergeTree(sign)` or any other. `MergeTree` by default |
| `replicated()` | The engine's `Replicated` form, such as `ReplicatedReplacingMergeTree`, when the connection has a cluster, and the engine itself otherwise |
| `order_by(columns)` | `ORDER BY`, one column or expression, or several. An empty list is `ORDER BY tuple()` |
| `primary(columns)` | `PRIMARY KEY`, a prefix of the sorting key |
| `partition_by(expression)` | `PARTITION BY` |
| `sample_by(expression)` | `SAMPLE BY`, an expression in the primary key, for the query builder's `sample` |
| `ttl("viewed_at + INTERVAL 90 DAY")` | `TTL` |
| `setting("index_granularity", 8192)` | One of the table's `SETTINGS` |
| `comment(text)` | The table's `COMMENT` |
| `index(columns)` | A data-skipping index named `{table}_{columns}_index`: `minmax` unless `.algorithm("bloom_filter")` or another type sets it, with `.granularity(4)` and `.name(..)` |
| `check(name, condition)` | `CONSTRAINT name CHECK condition`, which every insert must meet |

### Changing tables

Inside `alter`, a column method adds the column, and the column's `.change()` modifies it instead, so include every modifier it should keep. The rest go in the same `ALTER TABLE`, in order:

```rust
clickhouse
    .schema()
    .alter("page_views", |table| {
        table.string("referrer").low_cardinality();
        table.string("path").low_cardinality().change();
        table.rename_column("duration", "duration_ms");
        table.comment_column("site_id", "The site's id");
        table.drop_column(["legacy_flags", "legacy_notes"]);
        table.index("referrer").algorithm("bloom_filter");
        table.drop_index("page_views_path_index");
        table.ttl("viewed_at + INTERVAL 2 YEAR");
    })
    .await?;
```

`drop_check`, and `order_by`, `sample_by`, `setting` and `comment`, which become `MODIFY ORDER BY`, `MODIFY SAMPLE BY`, `MODIFY SETTING` and `MODIFY COMMENT`, work there too. ClickHouse only lets a sorting key grow by columns the same `alter` adds. The engine, primary key and partition key can't change once a table exists, so setting one in `alter` fails: create a new table and copy the rows into it. An index added in `alter` covers new rows only, until `ALTER TABLE .. MATERIALIZE INDEX` builds it for the rest.

### Keys instead of `id()`

ClickHouse has no auto-increment, so there's no `id()` or `increments`. A table is found by its sorting key, which needn't be unique, so pick what queries filter on, such as `["site_id", "viewed_at"]`. Where a row needs an id of its own, use a `uuid` with `.default(raw("generateUUIDv4()"))`, or `generateUUIDv7()` for ids that sort by time, or a key that's already in the data, such as an order number. A `ReplacingMergeTree` keeps one row for each sorting key, so put the id in the key if it should dedupe on it.

### What the builder doesn't cover

There are no `timestamps()`, `soft_deletes()`, foreign keys, unique, full-text or spatial indexes, `.after()` or `.first()`, generated `col(..)` expressions, projections, `ALTER .. UPDATE` or `DELETE`, materialized views, dictionaries or `Distributed` tables. Write those in SQL, below.

## Migrations in SQL

The builder's escape hatch is SQL. An SQL migration in the same directory is a `.sql` file whose statements end with `;`. The statements after `-- migrate:down` undo those after `-- migrate:up`, and `{on_cluster}` becomes `ON CLUSTER 'name'` on a cluster:

```sql
-- database/clickhouse/2026_12_10_090000_create_daily_views_view.sql
-- migrate:up
CREATE MATERIALIZED VIEW daily_views_mv {on_cluster} TO daily_views AS
SELECT toDate(viewed_at) AS day, site_id, count() AS views
FROM page_views
GROUP BY day, site_id;

-- migrate:down
DROP VIEW daily_views_mv {on_cluster} SYNC;
```

`migrations!` picks it up with the Rust files. `sql_migration!("database/other/2026_12_10_090000_x.sql")` compiles one file from anywhere, named after the file, for the provider's `.migrations([..])`. Within a Rust migration, SQL runs on the connection:

```rust
pub async fn up(clickhouse: &Connection) -> laravel::Result<()> {
    let sql = format!("OPTIMIZE TABLE page_views {} FINAL", clickhouse.on_cluster());
    clickhouse.query(&sql).execute().await
}
```

## Running migrations

```sh
cargo run -- clickhouse:migrate
cargo run -- clickhouse:migrate:status
cargo run -- clickhouse:migrate:rollback
```

| Command | Does |
| --- | --- |
| `clickhouse:migrate` | Creates the database if it doesn't exist and the `migrations` table, then runs the pending migrations as one batch |
| `clickhouse:migrate:rollback` | Rolls back the last batch, newest first. `--step 3` rolls back the last three migrations instead. If one of them has no `down`, or isn't registered anymore, nothing rolls back |
| `clickhouse:migrate:status` | Lists each migration with its batch and status: `ran`, `pending`, `pending, out of order`, or `ran, not registered` |
| `clickhouse:make:migration` | Writes a migration, [as above](#generating-migrations) |

Each but `clickhouse:make:migration` takes `--connection analytics` for a connection other than the default. `clickhouse:migrate` and `clickhouse:migrate:rollback` ask for confirmation when `APP_ENV` is `production`, unless you pass `--force`. The `migrations` table, in the connection's database, records each migration's name, batch and time.

ClickHouse runs DDL outside transactions, so a migration that fails halfway leaves its earlier statements applied, and the next `clickhouse:migrate` runs it from the top. Keep to one change a migration: each builder change is one statement, and an `alter` is all of its changes in one `ALTER TABLE`.

### On a cluster

With `CLICKHOUSE_CLUSTER` set, every builder change runs `ON CLUSTER 'name'`, `{on_cluster}` in an SQL migration becomes the same, and `connection.on_cluster()` returns it for raw SQL. Without it, all three are empty, so one migration works on your machine and on the cluster. The `migrations` table and the database are created `ON CLUSTER` too, with the table as a `ReplicatedMergeTree` under `/clickhouse/tables/{database}/migrations`, so every node sees every record. That needs ClickHouse Keeper or ZooKeeper, and a `{replica}` macro that's unique to each node, as clusters usually have.

Your own tables replicate where the blueprint calls `replicated()`: on a cluster, `ReplacingMergeTree(version)` becomes `ReplicatedReplacingMergeTree(version)`, kept in Keeper under the server's `default_replica_path`, `/clickhouse/tables/{uuid}/{shard}` unless the server sets another. On a single server, it stays a `ReplacingMergeTree`. An engine written as `ReplicatedMergeTree('/path', '{replica}')` is used as it is.

## Testing

`refresh_clickhouse` gives each test application a ClickHouse database of its own, as Laravel's `refresh_database` does for SQL databases:

```rust
use laravel_clickhouse::RefreshClickHouse;

pub fn configure() -> laravel::foundation::ApplicationBuilder {
    laravel::Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("CLICKHOUSE_DATABASE", "analytics")
        .refresh_clickhouse()
}
```

The default connection borrows a numbered copy of its database, such as `analytics_test_1`, that no other running test uses. When the application boots, the copy is dropped and every migration runs into a new one, so each test starts from empty tables, and tests run in parallel. Lock files in the temporary directory mark the copies in use, across threads and processes, under both `cargo test` and `cargo nextest`. The copies stay on the server for the next run.

## Logging and tracing

Every query, insert and inserter batch runs in a `db_query` span, a child of the request, command or job that runs it, named like Laravel's own query spans: `SELECT page_views`, or `SELECT` for raw SQL. It carries `db.system.name` (`clickhouse`), `db.namespace` (the database), `db.operation.name`, `db.collection.name` when the table is known, `clickhouse.connection`, and `db.query.text`: the SQL as written, with `?` and `{name:Type}` where the values go, and never the values, as laravel-sentry's query breadcrumbs leave out bindings. A failed query marks the span with `otel.status_code` `ERROR` and `error.type` set to ClickHouse's error code, such as `60` for an unknown table, without the message, which can quote a value. With Laravel's `opentelemetry` feature, the spans go out over OTLP with the rest of the trace. The `clickhouse` crate's own `clickhouse.query` and `clickhouse.insert` spans nest inside, with the rows and bytes read and sent.

### Why ClickHouse's own HTTP transport

[laravel-aws](https://github.com/riseno/laravel-aws) sends the AWS SDK's requests through Laravel's HTTP client, so each one is an `http_client` span and `client::fake()` answers it. That isn't possible here: the `clickhouse` crate's `HttpClient` trait is sealed, and implemented only for `hyper_util`'s client, so the only way in would be a fork. Faking ClickHouse wouldn't buy much either: its answers are binary `RowBinaryWithNamesAndTypes` blocks, and what a test wants to know is whether the SQL is right against a real server. So this crate keeps the `clickhouse` crate's hyper transport, with its connection pool, LZ4 and streaming, and adds the spans above, and tests run against ClickHouse in Docker.

## Health

```sh
cargo run -- clickhouse:ping
```

```text
ClickHouse 26.11.14.9 answered on `default` in 3 ms.
```

It runs `SELECT version()`, and exits with `1` and the error when the server doesn't answer, so a deploy script or a container's health check can run it. `--connection analytics` checks another connection.

## Running ClickHouse locally with Docker

The official image, with a user and password, its data in memory, and nothing left behind when it's removed:

```sh
docker run -d --name clickhouse -p 8123:8123 \
  --ulimit nofile=262144:262144 \
  --mount type=tmpfs,destination=/var/lib/clickhouse \
  -e CLICKHOUSE_USER=laravel -e CLICKHOUSE_PASSWORD=secret \
  -e CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT=1 \
  clickhouse/clickhouse-server:26.11
```

```ini
CLICKHOUSE_URL=http://localhost:8123
CLICKHOUSE_USER=laravel
CLICKHOUSE_PASSWORD=secret
CLICKHOUSE_DATABASE=analytics
```

`cargo run -- clickhouse:migrate` then creates `analytics` and runs your migrations. Drop the `--mount` line to keep the data in a Docker volume instead, and remove the container, with its anonymous volume, with `docker rm -f -v clickhouse`.

To try `ON CLUSTER` on one machine, mount [tests/clickhouse/cluster.xml](tests/clickhouse/cluster.xml), a one-node cluster named `laravel` with ClickHouse Keeper inside the server, into `/etc/clickhouse-server/config.d/`, and set `CLICKHOUSE_CLUSTER=laravel`.

## Why not a Laravel Rust database driver

Laravel Rust picks its driver, `tokio-postgres`, `mysql_async` or `rusqlite`, from `DATABASE_URL`'s scheme, and laravel-rust 0.3.0 has no public hook for another: the driver layer is a private module, `Driver` is a closed enum of PostgreSQL, MySQL, MariaDB and SQLite, and `Model` needs `FromRow`, which reads a `Row` that only those drivers make. ClickHouse speaks the MySQL wire protocol on port 9004, and pointing a `mysql://` connection at it does connect and run SQL without values, but every bound value fails, since Laravel sends prepared statements and ClickHouse's MySQL interface doesn't take statement parameters. That rules out `db::query!` captures, the query builder, models and `migrate`, whose first query is bound, and the schema builder writes `AUTO_INCREMENT` and no `ENGINE` anyway. So this crate has connections of its own, and a `Model` trait that mirrors Laravel's.

Laravel's schema builder can't be reused for ClickHouse DDL either. Its `Blueprint` is public, but only the framework can make one (`Blueprint::new` is `pub(crate)`), its columns and indexes are private fields with no getters, and its compiler is a private module that matches on the four `Driver`s. So this crate's builder copies its method names instead, and a migration written with it would move to Laravel's with few changes if the framework ever opens the blueprint.

## Limits

- One query is one HTTP request, so there are no sessions, temporary tables kept between queries, or transactions. ClickHouse's native TCP protocol isn't used.
- TLS trusts the webpki roots. A private CA or a client certificate isn't supported yet.
- There's no `zstd` compression, which would compile a C library, and no JWT access tokens or roles in the config. `connection.client().clone()` takes them, for queries without spans.
- The builder has no joins, `PREWHERE`, `OR` groups, `HAVING`, `OFFSET` or subqueries. Write those as raw queries.
- There's no `migrate:fresh` command or `--pretend`. `refresh_clickhouse` rebuilds test databases, and `to_sql()` shows what a schema change runs.
- The schema builder covers tables. See [what it doesn't cover](#what-the-builder-doesnt-cover).
- `refresh_clickhouse` gives only the default connection a database of its own.

## Testing this crate

The unit tests sit next to the code they test: reading the configuration and named connections, keeping the password out of `Debug`, the builder's SQL and how the `clickhouse` crate escapes each bound value, the DDL the schema builder writes for each column type, modifier, engine and `Replicated` form, table setting and `alter` change, on and off a cluster, the errors for a modifier that doesn't apply, the stubs `clickhouse:make:migration` writes and the table it reads from a name, how `migrations!` finds `up` and `down`, splitting SQL migrations into statements outside quotes and comments, the order migrations run and roll back in, the status list, the migrations table on and off a cluster, and borrowing test databases.

The integration tests in `tests/` run against a real ClickHouse when `CLICKHOUSE_TEST_URL` names one, and skip otherwise, so plain `cargo test` needs no server. CI runs them twice, against a `clickhouse/clickhouse-server` service container and against the one-node cluster, where every migration runs `ON CLUSTER`. They migrate a database through the provider, insert a batch and read it back as typed rows, run the builder with `FINAL`, `SAMPLE` and grouping, query models with `find`, scopes and aggregates, stream rows through an inserter, create a table with every column type and table option and read its columns, keys, indexes and engine back from `system.tables`, alter, rename and drop tables, run the migrations `clickhouse:make:migration` writes and check the files it writes, run, roll back and list a directory of SQL and builder migrations through the commands, refuse to roll back a migration without `down`, ping the server, and check that a query's span carries its SQL but none of its values:

```sh
docker run -d --name laravel-clickhouse-test -p 18123:8123 \
  --mount type=tmpfs,destination=/var/lib/clickhouse \
  -e CLICKHOUSE_USER=laravel -e CLICKHOUSE_PASSWORD=secret -e CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT=1 \
  clickhouse/clickhouse-server:26.11
CLICKHOUSE_TEST_URL=http://localhost:18123 CLICKHOUSE_TEST_USER=laravel CLICKHOUSE_TEST_PASSWORD=secret cargo test
docker rm -f -v laravel-clickhouse-test
```

Add `CLICKHOUSE_TEST_CLUSTER=laravel` to run them `ON CLUSTER` against a server with `tests/clickhouse/cluster.xml`.

## License

MIT. See [LICENSE](LICENSE).
