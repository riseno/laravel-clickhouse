# laravel-clickhouse reference

Every public item of `laravel-clickhouse`, with the configuration, commands, span fields and errors. The [README](../README.md) shows how to use them, and [docs.rs](https://docs.rs/laravel-clickhouse) has the signatures.

- [Configuration](#configuration)
- [Service provider](#service-provider)
- [Connections](#connections)
- [Queries](#queries)
- [Query builder](#query-builder)
- [Models](#models)
- [Inserter](#inserter)
- [Migrations](#migrations)
- [Schema builder](#schema-builder)
- [Column types](#column-types)
- [Column modifiers](#column-modifiers)
- [Table settings, indexes and checks](#table-settings-indexes-and-checks)
- [Changing tables](#changing-tables)
- [Commands](#commands)
- [Testing](#testing)
- [Tracing](#tracing)
- [Errors](#errors)

## Configuration

The `default` connection reads these variables:

| Variable | Default | Sets |
| --- | --- | --- |
| `CLICKHOUSE_URL` | `http://localhost:8123` | The server's HTTP interface. `https://` connects with TLS, through rustls and the webpki roots |
| `CLICKHOUSE_USER` | *none* | The user. Without one, the server's `default` user |
| `CLICKHOUSE_PASSWORD` | *none* | The user's password, kept out of `Debug` output |
| `CLICKHOUSE_DATABASE` | `default` | The database queries run in |
| `CLICKHOUSE_COMPRESSION` | `lz4` | `lz4`, or `none` for a proxy that can't take compressed data |
| `CLICKHOUSE_CLUSTER` | *none* | The cluster that migrations run `ON CLUSTER` |
| `CLICKHOUSE_CONNECTION` | `default` | The connection that queries, models and commands use unless they name another |

| Item | What it is |
| --- | --- |
| `ClickHouseConfig` | The configuration section, which `config.section_mut::<ClickHouseConfig>()` returns in `with_config` |
| `ClickHouseConfig::default` | The default connection's name, from `CLICKHOUSE_CONNECTION` |
| `ClickHouseConfig::connections` | The connections by name, a `BTreeMap<String, ConnectionConfig>` |
| `ClickHouseConfig::add_connection(name, connection)` | Adds a connection, or replaces the one with the same name |
| `ConnectionConfig` | One connection: `url`, `user`, `password`, `database`, `compression`, `cluster` and `settings`, the fields the variables above set. `Default` is `http://localhost:8123` and the `default` database |
| `ConnectionConfig::setting(name, value)` | A ClickHouse setting, such as `max_execution_time`, that every query on the connection sends |
| `Compression` | `Lz4` (the default) or `None`. Parses `lz4` and `none` in any letter case |
| `laravel_clickhouse::clickhouse` | The `clickhouse` crate, re-exported |

## Service provider

| Item | What it does |
| --- | --- |
| `ClickHouseServiceProvider::default()` | Registers `ClickHouse`, the migrations and the [commands](#commands), and reads the [configuration](#configuration) |
| `.migrations(migrations)` | Adds migrations. They run in name order, whatever order they're added in, and you can call it more than once |

The connections are built the first time one is asked for, and connect on their first query, so an unreachable server doesn't stop the application from booting.

## Connections

| Item | Returns |
| --- | --- |
| `laravel_clickhouse::connection(name)` | The connection named `name`, from anywhere in the application. `async` |
| `laravel_clickhouse::default_connection()` | The default connection. `async` |
| `laravel_clickhouse::table(table)` | A [`Builder`](#query-builder) on the default connection, looked up when the query runs |
| `ClickHouse` | The application's connections, a singleton that handlers, commands and jobs take as `Inject<ClickHouse>` |
| `ClickHouse::connection(name)`, `ClickHouse::default_connection()` | A connection, as the functions above return it |

`Connection` is cheap to clone, and clones share one HTTP connection pool.

| `Connection` method | Returns |
| --- | --- |
| `name()` | The connection's name, such as `default` |
| `database()` | The database its queries run in |
| `cluster()` | The configured cluster, or `None` |
| `on_cluster()` | `ON CLUSTER 'name'` with a cluster, and an empty string without one, for raw DDL |
| `query(sql)` | A [`Query`](#queries) whose `?` placeholders take bound values |
| `query_raw(sql)` | A `Query` sent as written, whose `{name:Type}` parameters the server binds |
| `table(table)` | A [`Builder`](#query-builder) on this connection |
| `insert(table, &rows)` | Inserts the rows in one `INSERT`, which ClickHouse takes whole or not at all. `async` |
| `inserter::<T>(table)` | An [`Inserter`](#inserter) for a stream of rows |
| `schema()` | The [schema builder](#schema-builder) |
| `client()` | The `clickhouse` crate's `Client`, for what this crate doesn't wrap. Its queries have no span |

## Queries

`Query` is one SQL statement, from `query` or `query_raw`.

| Method | Does |
| --- | --- |
| `bind(value)` | Binds a value to the next `?`, escaped by the `clickhouse` crate. A `Vec` or slice binds as an array, for `IN ?`. `??` is a literal `?` |
| `param(name, value)` | Sets the server-side parameter that `{name:Type}` reads |
| `with_setting(name, value)` | Sends a ClickHouse setting with this query only |
| `execute()` | Runs a statement that returns no rows |
| `fetch_all()` | Every row, as a `clickhouse::Row`, a tuple, or a single value such as `u64` |
| `fetch_one()` | The first row. Fails with `clickhouse::error::Error::RowNotFound` when there's none |
| `fetch_optional()` | The first row, or `None` |
| `fetch()` | A cursor that reads rows as the server streams them. Its span stays open until it's dropped |

`?fields` in the SQL stands for the row type's columns.

## Query builder

`Builder` is a select on one table: `SELECT .. FROM .. [FINAL] [SAMPLE ..] [WHERE ..] [GROUP BY ..] [ORDER BY ..] [LIMIT ..]`. Values are bound. Table names, columns and expressions are SQL, so never build them from user input.

| Method | Adds |
| --- | --- |
| `select(columns)` | The columns or expressions to select. Without it, the row type's fields. Not on a model's query |
| `where_(column, operator, value)` | `column operator ?`, with `value` bound. The operator is `=`, `!=`, `<>`, `<`, `<=`, `>`, `>=`, `LIKE`, `NOT LIKE`, `ILIKE` or `NOT ILIKE`, in any letter case, and any other panics. Conditions join with `AND` |
| `where_in(column, values)` | `column IN ?`, with the values bound as one array. An empty list matches nothing |
| `group_by(columns)` | `GROUP BY`. Not on a model's query |
| `order_by(column)`, `order_by_desc(column)` | `ORDER BY`, ascending or descending. Call again for more columns |
| `limit(rows)` | `LIMIT` |
| `final_()` | `FINAL`, which merges the rows a `ReplacingMergeTree` or `CollapsingMergeTree` hasn't merged yet |
| `sample(share)` | `SAMPLE`: a share of the rows such as `0.1`, or about that many rows above 1. The table needs a `SAMPLE BY` key |
| `scope(function)` | Whatever the function adds, for conditional clauses and reusable filters |

| Method | Returns |
| --- | --- |
| `get()` | Every row, or every model on a model's query |
| `first()` | The first row, or `None` |
| `count()` | The number of rows, a `u64` |
| `sum::<T>(column)` | The sum, or `None` when no row matches. `T` is `u64`, `i64` or `f64`, the types ClickHouse sums into |
| `avg(column)` | The average as an `f64`, or `None` |
| `min::<T>(column)`, `max::<T>(column)` | The smallest or largest value, of the column's type, or `None` |
| `to_sql()` | The SQL, with `?` for each value |

The aggregates use the same `FROM`, `FINAL`, `SAMPLE` and `WHERE`, and leave out the select, grouping, order and limit.

## Models

`Model` is a trait for a `clickhouse::Row` that derives `Serialize` and `Deserialize`.

| Item | What it is |
| --- | --- |
| `const TABLE` | The table. Required |
| `const CONNECTION` | The connection's name, or `None` (the default) for the default connection |
| `const KEY` | The column `find` looks rows up by, `id` by default. ClickHouse doesn't keep it unique |
| `query()` | A [builder](#query-builder) whose `get` and `first` return models |
| `all()` | Every row |
| `find(key)` | The first row whose `KEY` is `key`, or `None` |
| `insert(&rows)` | Inserts the rows in one `INSERT` |
| `create(&row)` | Inserts one row |
| `inserter()` | An [`Inserter`](#inserter) on the model's table. `async`, since it looks up the connection |
| `connection()` | The model's connection |

## Inserter

`Inserter<T>` buffers a stream of rows into `INSERT`s, from `Connection::inserter` or `Model::inserter`.

| Method | Does |
| --- | --- |
| `with_max_rows(rows)` | Sends an `INSERT` once it holds `rows` rows. 100,000 by default |
| `with_max_bytes(bytes)` | Sends an `INSERT` once it holds `bytes` bytes, uncompressed. No limit by default |
| `with_period(period)` | Sends an `INSERT` once it's been open for `period`, or never with `None`. A second by default |
| `write(&row)` | Adds a row, opening an `INSERT` if none is open |
| `commit()` | Sends the open `INSERT` if it has reached a limit, and returns what it sent |
| `force_commit()` | Sends the open `INSERT` now |
| `end()` | Sends the open `INSERT` and closes the inserter |
| `pending()` | The rows and bytes written since the last `INSERT` was sent |

An inserter dropped without `end` aborts the `INSERT` it has open.

## Migrations

| Item | What it is |
| --- | --- |
| `migrations!([vis] fn name = "directory")` | Defines a function that returns every `.rs` and `.sql` migration directly inside the directory, relative to `Cargo.toml`, compiled into the binary and named after its file |
| `sql_migration!("path.sql")` | One SQL file as a `Migration`, relative to `Cargo.toml`, named after the file |
| `Migration::new(name, up)` | A migration whose `up` takes the `Connection` by value and returns a future |
| `.down(down)` | The step that undoes it, so it can roll back |
| `Migration::sql(name, sql)` | A migration from SQL text |
| `name()` | The name the migrations table records |

A Rust migration file has a top-level `pub async fn up(clickhouse: &Connection) -> laravel::Result<()>`, and optionally a `down` of the same shape.

An SQL migration's statements end with `;`. The statements after a `-- migrate:down` line undo those after `-- migrate:up`, or above it, and `{on_cluster}` becomes `ON CLUSTER 'name'` on a cluster, or nothing without one.

The `migrations` table, in the connection's database, has `migration String, batch UInt32, ran_at DateTime64(6)`. On a cluster, it's a `ReplicatedMergeTree` under `/clickhouse/tables/{database}/migrations`, created `ON CLUSTER` with the database.

## Schema builder

`connection.schema()` returns a `Schema`. Each method consumes it and returns a `Change`, which runs when you `.await` it, `ON CLUSTER` when the connection has a cluster.

| Item | Does |
| --- | --- |
| `create(table, \|table\| ..)` | `CREATE TABLE` with the blueprint's columns, indexes, checks, engine, keys and settings. `MergeTree` unless it names an engine |
| `alter(table, \|table\| ..)` | One `ALTER TABLE` with every change the blueprint makes, or nothing if it makes none |
| `drop(table)`, `drop_if_exists(table)` | `DROP TABLE .. SYNC`. `drop` fails if the table doesn't exist |
| `rename(from, to)` | `RENAME TABLE` |
| `has_table(table)`, `has_column(table, column)` | Whether they exist. `async` |
| `Change::to_sql()` | The statements the change runs, without running them |
| `schema::raw(sql)` | An `Expression` written as it is, such as `raw("generateUUIDv4()")` |
| `schema::Expression` | A default value or table setting: strings, numbers and booleans convert into quoted literals |
| `schema::IntoColumns` | One column or several: a `&str`, a `String`, an array or a `Vec` |
| `schema::Blueprint`, `schema::ColumnDefinition`, `schema::IndexDefinition` | What the closure gets, and what its column and index methods return |

A table name may name its database, as in `analytics.page_views`. Table, column, index and check names are quoted. Keys, TTLs, index and check expressions, codecs, and the types `array`, `map` and `column` take are SQL, so never build them from user input.

## Column types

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

Times keep microseconds, as Laravel's `DB_TIME_PRECISION` does, unless `.precision(n)` sets the digits.

## Column modifiers

| Modifier | Effect |
| --- | --- |
| `.nullable()` | `Nullable(T)`. ClickHouse keeps a mask beside a nullable column, so prefer a default where an empty value will do |
| `.low_cardinality()` | `LowCardinality(T)`, a dictionary, for a column with few distinct values such as a country. With `.nullable()`, `LowCardinality(Nullable(T))` |
| `.default(value)` | `DEFAULT`: a literal such as `"draft"`, `0` or `false`, quoted and escaped, or `raw("generateUUIDv4()")`, written as it is |
| `.use_current()` | Defaults a `date` to `today()`, and a `date_time` or `timestamp` to `now64()` |
| `.stored_as(expression)`, `.virtual_as(expression)` | `MATERIALIZED` and `ALIAS`: computed when inserted, or when read |
| `.comment(text)` | `COMMENT` |
| `.codec("Delta, ZSTD(1)")` | `CODEC(..)` |
| `.unsigned()` | Makes an integer unsigned |
| `.precision(n)` | The digits after the second of a `date_time`, `timestamp` or `time`, from 0 to 9, or the bits of a `float` |
| `.change()` | In `alter`, `MODIFY COLUMN` with this definition instead of `ADD COLUMN` |

A modifier that doesn't apply to its column, such as `.unsigned()` on a string, fails the change with an error that names both.

## Table settings, indexes and checks

| Method | Sets |
| --- | --- |
| `engine("ReplacingMergeTree(version)")` | `ENGINE`, as ClickHouse writes it: `SummingMergeTree((views, visitors))`, `AggregatingMergeTree`, `CollapsingMergeTree(sign)` or any other. `MergeTree` by default |
| `replicated()` | The engine's `Replicated` form, such as `ReplicatedReplacingMergeTree`, when the connection has a cluster, and the engine itself otherwise. Its path in Keeper is the server's `default_replica_path` |
| `order_by(columns)` | `ORDER BY`, one column or expression, or several. An empty list is `ORDER BY tuple()` |
| `primary(columns)` | `PRIMARY KEY`, a prefix of the sorting key |
| `partition_by(expression)` | `PARTITION BY` |
| `sample_by(expression)` | `SAMPLE BY`, an expression in the primary key, for the builder's `sample` |
| `ttl("viewed_at + INTERVAL 90 DAY")` | `TTL` |
| `setting("index_granularity", 8192)` | One of the table's `SETTINGS` |
| `comment(text)` | The table's `COMMENT` |
| `index(columns)` | A data-skipping index named `{table}_{columns}_index`, `minmax` unless `.algorithm("bloom_filter")` or another type sets it, with `.granularity(4)` and `.name(..)` |
| `check(name, condition)` | `CONSTRAINT name CHECK condition`, which every insert must meet |

## Changing tables

Inside `alter`, a column method adds the column (`ADD COLUMN`), and `.change()` modifies it instead (`MODIFY COLUMN`). Everything goes in one `ALTER TABLE`: the columns first, then the changes below in the order you make them, then the `MODIFY` clauses.

| Method | Becomes |
| --- | --- |
| `rename_column(from, to)` | `RENAME COLUMN` |
| `comment_column(column, text)` | `COMMENT COLUMN`, without restating the type |
| `drop_column(columns)` | `DROP COLUMN`, for each |
| `index(..)`, `drop_index(name)` | `ADD INDEX`, `DROP INDEX` |
| `check(..)`, `drop_check(name)` | `ADD CONSTRAINT`, `DROP CONSTRAINT` |
| `order_by`, `sample_by`, `ttl`, `setting`, `comment` | `MODIFY ORDER BY`, `MODIFY SAMPLE BY`, `MODIFY TTL`, `MODIFY SETTING`, `MODIFY COMMENT` |

ClickHouse only lets a sorting key grow by columns the same `alter` adds. `engine`, `replicated`, `primary` and `partition_by` can't change in `alter`. An index added in `alter` covers new rows only, until `ALTER TABLE .. MATERIALIZE INDEX` builds it for the rest.

## Commands

| Command | Does | Options |
| --- | --- | --- |
| `clickhouse:migrate` | Creates the database if it doesn't exist and the `migrations` table, then runs the pending migrations as one batch | `--connection`, `--force` |
| `clickhouse:migrate:rollback` | Rolls back the last batch, newest first. If one of them has no `down`, or isn't registered anymore, nothing rolls back | `--connection`, `--step N` (the last N migrations instead), `--force` |
| `clickhouse:migrate:status` | Lists each migration with its batch and status: `ran`, `pending`, `pending, out of order`, or `ran, not registered` | `--connection` |
| `clickhouse:make:migration name` | Writes `database/clickhouse/{UTC time}_{name}.rs`. It never overwrites a file | `--create TABLE`, `--table TABLE` |
| `clickhouse:ping` | Runs `SELECT version()` and prints it with the time it took. Exits with `1` when the server doesn't answer | `--connection` |

`--connection` names a connection other than the default. `clickhouse:migrate` and `clickhouse:migrate:rollback` ask for confirmation when `APP_ENV` is `production`, unless you pass `--force`.

`clickhouse:make:migration create_page_views_table` (or `create_page_views`) writes a `create` block for `page_views`. `add_referrer_to_page_views_table` writes an `alter` block for the table after the last `_to_`, `_from_` or `_in_`. Any other name starts empty.

## Testing

| Item | Does |
| --- | --- |
| `RefreshClickHouse::refresh_clickhouse()` | On an `ApplicationBuilder`: the default connection borrows a numbered copy of its database, such as `analytics_test_1`, that no other running test uses, and every migration runs into a fresh copy when the application boots |

Lock files in the temporary directory mark the copies in use, across threads and processes, under `cargo test` and `cargo nextest`. The copies stay on the server for the next run. Only the default connection gets a copy.

## Tracing

Every query, insert and inserter batch runs in a `db_query` span (target `laravel_clickhouse`, level `DEBUG`), named like Laravel's query spans: `SELECT page_views`, or `SELECT` for raw SQL.

| Field | Value |
| --- | --- |
| `db.system.name` | `clickhouse` |
| `db.namespace` | The database |
| `db.operation.name` | The statement's first keyword, such as `SELECT` |
| `db.collection.name` | The table, when it's known |
| `db.query.text` | The SQL as written, with `?` and `{name:Type}` where the values go, and never the values |
| `clickhouse.connection` | The connection's name |
| `otel.kind` | `client` |
| `otel.status_code` | `ERROR` when the query fails |
| `error.type` | ClickHouse's error code, such as `60` for an unknown table, or `network`, `timeout` or `_OTHER`. Never the message, which can quote a value |

## Errors

Every call that can fail returns `laravel::Result`. The `clickhouse` crate's errors, such as the server's own, come through as they are.

| Error | When |
| --- | --- |
| ``ClickHouse connection `name` isn't configured`` | A connection, model or command names a connection that isn't in `ClickHouseConfig` |
| `` `OP` isn't one of the operators `where_` takes `` | A panic, for an operator `where_` doesn't know |
| `` `unsigned` doesn't apply to column `path`, a String `` | A modifier on a column type it doesn't fit |
| `` `engine` can't change in `alter`; .. `` | `engine`, `replicated`, `primary` or `partition_by` in `alter` |
| `` `Memory` has no `Replicated` form, .. `` | `replicated()` on an engine that isn't a MergeTree |
| `` `rename_column` only applies in `alter` `` | An alter-only method in `create` |
| ``migration `name` has no down, so nothing was rolled back`` | A rollback that includes a migration without `down` |
| ``migration `name` isn't registered, so nothing was rolled back`` | A rollback that includes a migration the provider no longer has |
| ``migration `name` is registered twice`` | Two migrations with one name |
| ``migration name `name` can only have letters, digits and underscores`` | `clickhouse:make:migration` with another name |
| ``failed to write `path`: ..`` | `clickhouse:make:migration` when the file exists or can't be written |
| ``there's no migrations directory `path` ``, ``migration `name` has no top-level `pub async fn up` `` | Compile errors from `migrations!` |
