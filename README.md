# laravel-clickhouse

[ClickHouse](https://clickhouse.com) for [Laravel Rust](https://laravel.com/rust): connections from the environment, typed queries, a select builder, models, inserts and migrations.

## Why

Laravel Rust's database layer can't drive ClickHouse ([why](#why-not-a-laravel-rust-database-driver)), so analytics tables need a client of their own. This crate gives them Laravel's shape, as [phpclickhouse-laravel](https://github.com/glushkovds/phpclickhouse-laravel) and [clickhouse-builder](https://github.com/glushkovds/clickhouse-builder) do for PHP. It runs on [`clickhouse`](https://crates.io/crates/clickhouse), ClickHouse's own Rust client, over HTTP with LZ4.

## Requirements

- Rust 1.99 or newer.
- `laravel-rust` 0.7.0. For `laravel-rust` 0.5, use `laravel-clickhouse = "0.4"`; for 0.4, use `laravel-clickhouse = "0.3"`; for 0.3, use `"0.2"`; for 0.2, use `"0.1"`.
- A ClickHouse server's HTTP interface, such as [ClickHouse in Docker](#running-clickhouse-locally).

## Install

```toml
[dependencies]
laravel-clickhouse = "0.5"
clickhouse = "0.15"
serde = { version = "1", features = ["derive"] }
```

`clickhouse` gives your rows the `Row` derive, and `serde` their `Serialize` and `Deserialize`. Create `database/clickhouse`, since `migrations!` doesn't compile without it, and register the provider in `src/app.rs`:

```rust
laravel_clickhouse::migrations!(fn clickhouse_migrations = "database/clickhouse");

// ...
.with_providers(|providers| {
    providers.add(laravel_clickhouse::ClickHouseServiceProvider::default().migrations(clickhouse_migrations()));
})
```

## At a glance

`PageView` is the [model](#models) below, and `views` a `Vec<PageView>`.

```rust
use laravel_clickhouse::Model;

// Connections, from the CLICKHOUSE_* variables
let clickhouse = laravel_clickhouse::default_connection().await?;
let analytics = laravel_clickhouse::connection("analytics").await?;

// SQL with bound values, into typed rows
let count: u64 = clickhouse
    .query("SELECT count() FROM page_views WHERE site_id = ?")
    .bind(site_id)
    .fetch_one()
    .await?;

// Models and the query builder
let slowest: Vec<PageView> = PageView::query()
    .where_("site_id", "=", site_id)
    .order_by_desc("duration_ms")
    .limit(10)
    .get()
    .await?;
let view: Option<PageView> = PageView::find(7).await?;
PageView::insert(&views).await?;
```

```sh
cargo run -- clickhouse:make:migration create_page_views_table
cargo run -- clickhouse:migrate
```

## Contents

- [Configuring connections](#configuring-connections)
- [Running queries](#running-queries)
- [Building selects](#building-selects)
- [Models](#models)
- [Inserting rows](#inserting-rows)
- [Writing migrations](#writing-migrations)
- [Changing tables](#changing-tables)
- [Migrations in SQL](#migrations-in-sql)
- [Running migrations](#running-migrations)
- [Clusters](#clusters)
- [Testing your application](#testing-your-application)
- [Tracing](#tracing)
- [Checking the server](#checking-the-server)
- [Running ClickHouse locally](#running-clickhouse-locally)
- [Limits](#limits)
- [Why not a Laravel Rust database driver](#why-not-a-laravel-rust-database-driver)
- [Developing this crate](#developing-this-crate)

Every public item, variable, command, span field and error is in the [reference](docs/api.md).

## Configuring connections

The `default` connection reads the environment:

```ini
CLICKHOUSE_URL=http://localhost:8123
CLICKHOUSE_USER=laravel
CLICKHOUSE_PASSWORD=secret
CLICKHOUSE_DATABASE=analytics
```

An `https://` URL connects with TLS. The other variables and every default are in the [reference](docs/api.md#configuration).

`ClickHouseConfig` is an ordinary [configuration section](https://laravel.com/rust/docs/configuration), so `with_config` adds named connections, and settings that every query on a connection sends:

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

Connections are built the first time one is asked for, and connect on their first query, so an unreachable server doesn't stop the application from booting. Clones of a connection share its HTTP connection pool.

## Running queries

`query` runs SQL with bound values and reads the rows into your types:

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
```

- Each value binds to the next `?`, escaped by the `clickhouse` crate, so you never format a value into the SQL. A `Vec`, array or slice binds as an array, for `IN ?`. `?fields` stands for the row's columns.
- Rows come back as a `clickhouse::Row`, a tuple, or a single value. `fetch_all`, `fetch_one` and `fetch_optional` collect them, `fetch` streams them, and `execute` runs a statement without rows. `with_setting` sends a ClickHouse setting with one query.
- `query_raw` sends the SQL as written, with [server-side parameters](https://clickhouse.com/docs/interfaces/cli#cli-queries-with-parameters): `.param("site", site_id)` for `{site:UInt32}`.
- A handler, command or job can take `Inject<ClickHouse>` instead, and call `.connection("analytics")?` on it.
- `clickhouse.client()` is the `clickhouse` crate's own `Client`, for what this crate doesn't wrap. Its queries have no span.

## Building selects

`table` builds the selects an analytics dashboard runs most, with every value bound:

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

- `connection.table(..)` builds on a named connection. `final_()` reads the table `FINAL`, `sample(0.1)` reads a `SAMPLE`, and `scope(..)` applies a reusable filter. `where` and `final` are Rust keywords, hence the underscores.
- `get` returns every row and `first` the first or `None`. `count`, `sum`, `avg`, `min` and `max` aggregate over the same `WHERE`, and `to_sql` returns the SQL.
- Table names, columns and expressions are SQL, as in `count() AS hits`, so never build them from user input. What the builder doesn't cover, such as joins, is a raw `query`. See [Limits](#limits).

Every method is in the [reference](docs/api.md#query-builder).

## Models

A model is a table whose queries return its rows, as Laravel's models and phpclickhouse-laravel's `BaseModel` are:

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
}

impl PageView {
    pub fn on_site(site_id: u32) -> impl FnOnce(Builder<Self>) -> Builder<Self> {
        move |query| query.where_("site_id", "=", site_id)
    }
}

let slowest: Vec<PageView> = PageView::query()
    .scope(PageView::on_site(site_id))
    .order_by_desc("duration_ms")
    .limit(10)
    .get()
    .await?;
let average: Option<f64> = PageView::query().avg("duration_ms").await?;
let view: Option<PageView> = PageView::find(7).await?;
```

- `query()` is a [builder](#building-selects) whose `get` and `first` return models. `all()`, `find(key)`, `insert(&views)`, `create(&view)` and `inserter()` do what their names say.
- `const CONNECTION: Option<&'static str> = Some("analytics")` puts the model on another connection, and `const KEY` names the column `find` uses, `id` by default. ClickHouse doesn't keep a key unique.
- ClickHouse appends rows and merges them later, so models read and insert, and don't update. See [Limits](#limits).

## Inserting rows

`insert` sends rows in one `INSERT`, and an `Inserter` batches a stream of them:

```rust
clickhouse.insert("page_views", &views).await?;

let mut inserter = clickhouse.inserter::<PageView>("page_views");
while let Some(view) = receiver.recv().await {
    inserter.write(&view).await?;
    inserter.commit().await?;
}
inserter.end().await?;
```

- ClickHouse takes an `INSERT` whole or not at all. The row type has a field for each column it writes, and the `clickhouse` crate checks the types against the table on the first insert.
- An inserter sends an `INSERT` once it holds 100,000 rows or has been open for a second, about what ClickHouse suggests. `commit` sends only at a limit, so call it after each row or batch you read. `with_max_rows`, `with_max_bytes` and `with_period` change the limits, and `force_commit` sends now.
- An inserter dropped without `end` aborts the `INSERT` it has open, so call `end` when the stream ends, or when the worker shuts down.
- `PageView::insert(&views)` and `PageView::inserter().await?` do the same for a model.

## Writing migrations

A migration is a Rust file in `database/clickhouse` that changes the schema in `up` and, optionally, undoes it in `down`, as in [Laravel Rust](https://laravel.com/rust/docs/migrations):

```sh
cargo run -- clickhouse:make:migration create_page_views_table
```

```rust
// database/clickhouse/2026_12_08_120000_create_page_views_table.rs
use laravel_clickhouse::Connection;

pub async fn up(clickhouse: &Connection) -> laravel::Result<()> {
    clickhouse
        .schema()
        .create("page_views", |table| {
            table.unsigned_big_integer("id");
            table.unsigned_integer("site_id");
            table.string("path");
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

- `clickhouse:make:migration` names the file after the current UTC time, so migrations run in order. A name like `create_page_views_table` writes a `create` block, `add_referrer_to_page_views_table` an `alter` block, and `--create` or `--table` names the table. It never overwrites a file.
- The schema builder uses [Laravel's method names](https://laravel.com/rust/docs/schema) wherever a ClickHouse type matches, and adds the engine, keys and settings ClickHouse needs. `integer` is an `Int32`, `string` a `String`, `timestamp` a `DateTime64(6, 'UTC')`: every type, modifier and table setting is in the [reference](docs/api.md#column-types).
- ClickHouse has no auto-increment, so there's no `id()`. Sort by what queries filter on. Where a row needs an id of its own, use `table.uuid("id").default(raw("generateUUIDv4()"))`, with `laravel_clickhouse::schema::raw`, or `generateUUIDv7()` for ids that sort by time. A `ReplacingMergeTree` keeps one row for each sorting key.
- Keys, TTLs, codecs and index expressions are SQL, so never build them from user input.
- `migrations!` embeds every `.rs` and `.sql` file directly inside the directory at compile time. Cargo doesn't notice a new file on its own, so watch the directory in `build.rs`:

```rust
// build.rs
fn main() {
    println!("cargo::rerun-if-changed=database/migrations");
    println!("cargo::rerun-if-changed=database/clickhouse");
}
```

Laravel Rust's own `migrations!` can't take these, since its steps take a Laravel database connection and only run forward. Call the provider's `.migrations(..)` more than once to add more, as a package would for its own.

## Changing tables

`alter` makes every change in one `ALTER TABLE`, in a migration of its own:

```rust
// database/clickhouse/2026_12_09_090000_add_referrer_to_page_views_table.rs
use laravel_clickhouse::Connection;

pub async fn up(clickhouse: &Connection) -> laravel::Result<()> {
    clickhouse
        .schema()
        .alter("page_views", |table| {
            table.string("referrer").low_cardinality().default("");
            table.index("referrer").algorithm("bloom_filter");
            table.comment_column("site_id", "The site's id");
            table.ttl("viewed_at + INTERVAL 2 YEAR");
        })
        .await
}

pub async fn down(clickhouse: &Connection) -> laravel::Result<()> {
    clickhouse
        .schema()
        .alter("page_views", |table| {
            table.drop_index("page_views_referrer_index");
            table.drop_column("referrer");
        })
        .await
}
```

- A column method adds the column, and `.change()` modifies it instead, so include every modifier it should keep. `rename_column`, `drop_check`, `order_by`, `sample_by`, `setting` and `comment` work here too.
- The engine, primary key and partition key can't change once a table exists: create a new table and copy the rows into it. A sorting key only grows by columns the same `alter` adds.
- An index added in `alter` covers new rows only, until `ALTER TABLE .. MATERIALIZE INDEX` builds it for the rest.
- `drop`, `drop_if_exists`, `rename`, `has_table` and `has_column` are on `schema()` too, and `to_sql()` returns a change's statements without running them.

## Migrations in SQL

An `.sql` file in the same directory is a migration too, for what the builder doesn't cover, such as materialized views:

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

- Statements end with `;`. Those after `-- migrate:down` undo those after `-- migrate:up`, and `{on_cluster}` becomes `ON CLUSTER 'name'` on a cluster.
- `sql_migration!("database/other/2026_12_10_090000_x.sql")` compiles one file from anywhere, for the provider's `.migrations([..])`.
- A Rust migration runs SQL on its connection, with `on_cluster()` where `ON CLUSTER` goes:

```rust
pub async fn up(clickhouse: &Connection) -> laravel::Result<()> {
    let sql = format!("OPTIMIZE TABLE page_views {} FINAL", clickhouse.on_cluster());
    clickhouse.query(&sql).execute().await
}
```

The builder doesn't cover `timestamps()`, `soft_deletes()`, foreign keys, unique, full-text or spatial indexes, `.after()` or `.first()`, projections, `ALTER .. UPDATE` or `DELETE`, materialized views, dictionaries or `Distributed` tables.

## Running migrations

The `clickhouse:migrate` commands run, list and roll back migrations, as Laravel's `migrate` commands do:

```sh
cargo run -- clickhouse:migrate
cargo run -- clickhouse:migrate:status
cargo run -- clickhouse:migrate:rollback
```

- `clickhouse:migrate` creates the database and the `migrations` table if they don't exist, then runs the pending migrations as one batch.
- `clickhouse:migrate:rollback` rolls back the last batch, or `--step 3` the last three migrations. If one of them has no `down`, or isn't registered anymore, nothing rolls back.
- `--connection analytics` uses another connection. In production, `migrate` and `rollback` ask first, unless you pass `--force`.
- ClickHouse runs DDL outside transactions, so a migration that fails halfway leaves its earlier statements applied, and the next `clickhouse:migrate` runs it from the top. Keep to one change a migration.

## Clusters

Set `CLICKHOUSE_CLUSTER`, and the same migrations run `ON CLUSTER` on every node:

```ini
CLICKHOUSE_CLUSTER=laravel
```

- Every builder change runs `ON CLUSTER 'laravel'`, `{on_cluster}` in SQL becomes the same, and `connection.on_cluster()` returns it. Without a cluster, all three are empty, so one migration works on your machine and on the cluster.
- The database and the `migrations` table are created `ON CLUSTER`, the table as a `ReplicatedMergeTree` under `/clickhouse/tables/{database}/migrations`, so every node sees every record. That needs ClickHouse Keeper or ZooKeeper, and a `{replica}` macro unique to each node.
- Your tables replicate where the blueprint calls `replicated()`: `ReplacingMergeTree(version)` becomes `ReplicatedReplacingMergeTree(version)` on a cluster, under the server's `default_replica_path`, and stays as it is on a single server. An engine written as `ReplicatedMergeTree('/path', '{replica}')` is used as written.

## Testing your application

`refresh_clickhouse` gives each test application a migrated ClickHouse database of its own, as Laravel's `refresh_database` does for SQL databases:

```rust
use laravel_clickhouse::RefreshClickHouse;

pub fn configure() -> laravel::foundation::ApplicationBuilder {
    laravel::Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("CLICKHOUSE_DATABASE", "analytics")
        .refresh_clickhouse()
}
```

- The default connection borrows a numbered copy of its database, such as `analytics_test_1`, that no other running test uses. When the application boots, the copy is dropped and every migration runs into a new one, so tests start from empty tables and run in parallel.
- Lock files in the temporary directory mark the copies in use, across threads and processes, under `cargo test` and `cargo nextest`. The copies stay on the server for the next run.

## Tracing

Every query, insert and inserter batch is a `db_query` span, a child of the request, command or job that runs it, named like Laravel's own query spans: `SELECT page_views`, or `SELECT` for raw SQL.

- The span has the SQL as written, with `?` and `{name:Type}` where the values go, and never the values, as laravel-sentry's query breadcrumbs leave out bindings. Its fields are in the [reference](docs/api.md#tracing).
- A failed query marks the span `ERROR`, with ClickHouse's error code, such as `60` for an unknown table, and without the message, which can quote a value.
- With Laravel's `opentelemetry` feature, the spans go out over OTLP with the rest of the trace. The `clickhouse` crate's own spans nest inside, with the rows and bytes read and sent.
- The `clickhouse` crate's HTTP transport is sealed, so queries don't go through Laravel's HTTP client: they aren't `http_client` spans, and `client::fake()` can't answer them. Test against ClickHouse in Docker.

## Checking the server

`clickhouse:ping` checks that ClickHouse answers, for a deploy script or a container's health check:

```sh
cargo run -- clickhouse:ping
# ClickHouse 26.11.14.9 answered on `default` in 3 ms.
```

It runs `SELECT version()`, and exits with `1` and the error when the server doesn't answer. `--connection analytics` checks another connection.

## Running ClickHouse locally

The official Docker image, with its data in memory, is enough for development:

```sh
docker run -d --name clickhouse -p 8123:8123 \
  --ulimit nofile=262144:262144 \
  --mount type=tmpfs,destination=/var/lib/clickhouse \
  -e CLICKHOUSE_USER=laravel -e CLICKHOUSE_PASSWORD=secret \
  -e CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT=1 \
  clickhouse/clickhouse-server:26.11
```

- With the `.env` from [Configuring connections](#configuring-connections), `cargo run -- clickhouse:migrate` creates `analytics` and runs your migrations.
- Drop the `--mount` line to keep the data in a Docker volume. `docker rm -f -v clickhouse` removes the container and its volume.
- To try `ON CLUSTER` on one machine, mount [tests/clickhouse/cluster.xml](tests/clickhouse/cluster.xml), a one-node cluster named `laravel` with ClickHouse Keeper inside, into `/etc/clickhouse-server/config.d/`, and set `CLICKHOUSE_CLUSTER=laravel`.

## Limits

What this crate doesn't do yet, and what to use instead:

- One query is one HTTP request, so there are no sessions, temporary tables kept between queries, or transactions. ClickHouse's native TCP protocol isn't used.
- TLS trusts the webpki roots. A private CA or a client certificate isn't supported yet.
- There's no `zstd` compression, which would compile a C library, and no JWT access tokens or roles in the config. `connection.client().clone()` takes them, for queries without spans.
- The builder has no joins, `PREWHERE`, `WITH`, `OR` groups, `HAVING`, `OFFSET`, subqueries or window functions. Write those as raw queries.
- Models have no `save`, `update` or `delete` of one row, no relationships or eager loading, no timestamps filled in, and no `#[model]` derive. To change a row, insert a new version into a `ReplacingMergeTree` and read it `final_()`. For a mass update or delete, run `ALTER TABLE .. UPDATE` or `DELETE FROM` as a raw query.
- The schema builder covers tables. Write the rest [in SQL](#migrations-in-sql).
- There's no `migrate:fresh` command or `--pretend`. `refresh_clickhouse` rebuilds test databases, and `to_sql()` shows what a schema change runs.
- `refresh_clickhouse` gives only the default connection a database of its own.

## Why not a Laravel Rust database driver

Laravel Rust 0.7.0 picks its driver, `tokio-postgres`, `mysql_async` or `rusqlite`, from `DATABASE_URL`, with no public hook for another: `Driver` is a closed enum, and `Model` needs rows only those drivers make. ClickHouse's MySQL interface on port 9004 connects, but it takes no statement parameters, so every bound value fails, and with it the query builder, models and `migrate`.

Laravel's schema builder can't write ClickHouse DDL either: only the framework can make a `Blueprint` (`Blueprint::new` is `pub(crate)`), its fields have no getters, and its compiler matches on the four drivers. So this crate has its own connections, a `Model` trait that mirrors Laravel's, and a schema builder with Laravel's method names, so a migration would move to Laravel's with few changes if the framework opens its blueprint.

## Developing this crate

The unit tests sit next to the code. The integration tests in `tests/` run against a real ClickHouse when `CLICKHOUSE_TEST_URL` names one, and skip otherwise, so plain `cargo test` needs no server:

```sh
docker run -d --name laravel-clickhouse-test -p 18123:8123 \
  --mount type=tmpfs,destination=/var/lib/clickhouse \
  -e CLICKHOUSE_USER=laravel -e CLICKHOUSE_PASSWORD=secret -e CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT=1 \
  clickhouse/clickhouse-server:26.11
CLICKHOUSE_TEST_URL=http://localhost:18123 CLICKHOUSE_TEST_USER=laravel CLICKHOUSE_TEST_PASSWORD=secret cargo test
docker rm -f -v laravel-clickhouse-test
```

Add `CLICKHOUSE_TEST_CLUSTER=laravel`, against a server with `tests/clickhouse/cluster.xml`, to run them `ON CLUSTER`. CI runs them both ways.

## License

MIT. See [LICENSE](LICENSE).
