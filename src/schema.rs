//! Create and change ClickHouse tables without writing their DDL, in the style of Laravel's
//! [schema builder](https://laravel.com/rust/docs/schema).
//!
//! Call [`schema`](Connection::schema) on a connection, describe the table on its [`Blueprint`],
//! and `.await` the change. Each statement runs `ON CLUSTER` when the connection has a cluster:
//!
//! ```no_run
//! use laravel_clickhouse::Connection;
//! use laravel_clickhouse::schema::raw;
//!
//! pub async fn up(clickhouse: &Connection) -> laravel::Result<()> {
//!     clickhouse
//!         .schema()
//!         .create("page_views", |table| {
//!             table.uuid("id").default(raw("generateUUIDv4()"));
//!             table.unsigned_integer("site_id");
//!             table.string("path");
//!             table.timestamp("viewed_at").use_current();
//!
//!             table.partition_by("toYYYYMM(viewed_at)");
//!             table.order_by(["site_id", "viewed_at"]);
//!         })
//!         .await
//! }
//! ```
//!
//! [`to_sql`](Change::to_sql) returns a change's statements without running them.

mod blueprint;

use std::fmt;
use std::pin::Pin;

pub use self::blueprint::{Blueprint, ColumnDefinition, IndexDefinition, IntoColumns};
use crate::connection::Connection;

/// Creates, changes, inspects and drops a connection's tables.
///
/// Get one from [`Connection::schema`]. Each method consumes it, so call `schema()` again for the
/// next change.
#[derive(Debug)]
pub struct Schema<'a> {
    connection: &'a Connection,
}

impl<'a> Schema<'a> {
    pub(crate) const fn new(connection: &'a Connection) -> Self {
        Self { connection }
    }

    /// Creates a table with the columns, indexes and engine that `define` sets on its blueprint.
    /// The engine is `MergeTree` unless `define` names another.
    pub fn create(
        self,
        table: impl Into<String>,
        define: impl FnOnce(&mut Blueprint),
    ) -> Change<'a> {
        let mut blueprint = Blueprint::new(table.into());
        define(&mut blueprint);
        let statements = blueprint
            .create(&self.connection.on_cluster())
            .map(|statement| vec![statement]);

        self.change(statements)
    }

    /// Changes a table in one `ALTER TABLE`: the columns `define` adds, or changes with
    /// [`change`](ColumnDefinition::change), and the columns, indexes and settings it renames,
    /// comments or drops.
    pub fn alter(
        self,
        table: impl Into<String>,
        define: impl FnOnce(&mut Blueprint),
    ) -> Change<'a> {
        let mut blueprint = Blueprint::new(table.into());
        define(&mut blueprint);
        let statements = blueprint.alter(&self.connection.on_cluster());

        self.change(statements)
    }

    /// Drops a table. Awaiting the change fails if the table doesn't exist.
    pub fn drop(self, table: impl Into<String>) -> Change<'a> {
        self.drop_table(&table.into(), false)
    }

    /// Drops a table if it exists.
    pub fn drop_if_exists(self, table: impl Into<String>) -> Change<'a> {
        self.drop_table(&table.into(), true)
    }

    /// Renames a table.
    pub fn rename(self, from: impl Into<String>, to: impl Into<String>) -> Change<'a> {
        let statement = words([
            "RENAME TABLE",
            &quote_table(&from.into()),
            "TO",
            &quote_table(&to.into()),
            &self.connection.on_cluster(),
        ]);

        self.change(Ok(vec![statement]))
    }

    /// Whether the table exists, in the connection's database unless it's named as
    /// `database.table`.
    ///
    /// # Errors
    ///
    /// Fails when the server doesn't answer.
    pub async fn has_table(self, table: &str) -> laravel::Result<bool> {
        let (database, table) = self.qualify(table);
        let tables: u64 = self
            .connection
            .query("SELECT count() FROM system.tables WHERE database = ? AND name = ?")
            .bind(database)
            .bind(table)
            .fetch_one()
            .await?;

        Ok(tables > 0)
    }

    /// Whether the table has the column.
    ///
    /// # Errors
    ///
    /// Fails when the server doesn't answer.
    pub async fn has_column(self, table: &str, column: &str) -> laravel::Result<bool> {
        let (database, table) = self.qualify(table);
        let columns: u64 = self
            .connection
            .query(
                "SELECT count() FROM system.columns WHERE database = ? AND table = ? AND name = ?",
            )
            .bind(database)
            .bind(table)
            .bind(column)
            .fetch_one()
            .await?;

        Ok(columns > 0)
    }

    fn drop_table(self, table: &str, if_exists: bool) -> Change<'a> {
        let statement = words([
            "DROP TABLE",
            if if_exists { "IF EXISTS" } else { "" },
            &quote_table(table),
            &self.connection.on_cluster(),
            // Removes a replicated table's metadata from Keeper now, so the table can be made again.
            "SYNC",
        ]);

        self.change(Ok(vec![statement]))
    }

    fn qualify<'t>(&'t self, table: &'t str) -> (&'t str, &'t str) {
        table
            .split_once('.')
            .unwrap_or((self.connection.database(), table))
    }

    const fn change(self, statements: Result<Vec<String>, String>) -> Change<'a> {
        Change {
            connection: self.connection,
            statements,
        }
    }
}

/// A schema change that a [`Schema`] method returns, which runs when you `.await` it.
///
/// ClickHouse runs DDL outside transactions, so the statements of a change that fails partway
/// stay applied. Each change is one statement, except none for an `alter` that changes nothing.
#[derive(Debug)]
#[must_use = "a schema change runs only when you `.await` it"]
pub struct Change<'a> {
    connection: &'a Connection,
    /// The statements, or why the blueprint can't be written as DDL.
    statements: Result<Vec<String>, String>,
}

impl Change<'_> {
    /// The statements that the change runs, for review and tests.
    ///
    /// ```no_run
    /// # fn example(clickhouse: &laravel_clickhouse::Connection) -> laravel::Result<()> {
    /// let sql = clickhouse
    ///     .schema()
    ///     .create("tags", |table| {
    ///         table.string("name").low_cardinality();
    ///         table.order_by("name");
    ///     })
    ///     .to_sql()?;
    ///
    /// assert_eq!(sql, ["CREATE TABLE `tags` (`name` LowCardinality(String)) ENGINE = MergeTree ORDER BY name"]);
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// Fails when the blueprint can't be written as DDL, such as `.unsigned()` on a string, or a
    /// new engine in `alter`. The error names the method and the column.
    pub fn to_sql(&self) -> laravel::Result<Vec<String>> {
        self.statements.clone().map_err(laravel::Error::msg)
    }
}

impl<'a> IntoFuture for Change<'a> {
    type Output = laravel::Result<()>;
    type IntoFuture = Pin<Box<dyn Future<Output = laravel::Result<()>> + Send + 'a>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            for statement in self.to_sql()? {
                self.connection.query_raw(&statement).execute().await?;
            }

            Ok(())
        })
    }
}

/// SQL for a default value or a table setting: a literal, which is quoted and escaped, or an
/// expression from [`raw`].
///
/// Strings, numbers and booleans convert into one, so `.default("draft")`, `.default(0)` and
/// `.default(false)` write literals, while `.default(raw("now()"))` writes the expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expression(String);

/// SQL that the schema builder writes as it is, such as `raw("generateUUIDv4()")` for a
/// [`default`](ColumnDefinition::default). Never build it from user input.
pub fn raw(sql: impl Into<String>) -> Expression {
    Expression(sql.into())
}

impl From<&str> for Expression {
    fn from(value: &str) -> Self {
        Self(literal(value))
    }
}

impl From<String> for Expression {
    fn from(value: String) -> Self {
        Self::from(value.as_str())
    }
}

macro_rules! numbers {
    ($($number:ty),*) => {
        $(
            impl From<$number> for Expression {
                fn from(value: $number) -> Self {
                    Self(value.to_string())
                }
            }
        )*
    };
}

numbers!(
    bool, i8, i16, i32, i64, i128, u8, u16, u32, u64, u128, f32, f64
);

impl fmt::Display for Expression {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A database, table, column or index name, quoted.
pub(crate) fn quote(name: &str) -> String {
    format!("`{}`", name.replace('\\', "\\\\").replace('`', "\\`"))
}

/// A table name, quoted, with its database when it's named as `database.table`.
fn quote_table(table: &str) -> String {
    match table.split_once('.') {
        Some((database, table)) => format!("{}.{}", quote(database), quote(table)),
        None => quote(table),
    }
}

/// A string literal, quoted and escaped.
pub(crate) fn literal(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// The parts that aren't empty, joined with spaces.
fn words<'w>(parts: impl IntoIterator<Item = &'w str>) -> String {
    parts
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ConnectionConfig;

    fn single() -> Connection {
        Connection::new("default", &ConnectionConfig::default())
    }

    fn cluster() -> Connection {
        let config = ConnectionConfig {
            cluster: Some("events".into()),
            ..ConnectionConfig::default()
        };
        Connection::new("default", &config)
    }

    fn sql(change: &Change<'_>) -> String {
        let statements = change.to_sql().unwrap();
        assert_eq!(statements.len(), 1, "{statements:?}");
        statements[0].clone()
    }

    fn error(change: &Change<'_>) -> String {
        change.to_sql().unwrap_err().to_string()
    }

    fn create(define: impl FnOnce(&mut Blueprint)) -> String {
        sql(&single().schema().create("t", define))
    }

    /// The column definitions of a `MergeTree` table `t` without keys or settings.
    fn columns(define: impl FnOnce(&mut Blueprint)) -> String {
        let sql = create(define);
        sql.strip_prefix("CREATE TABLE `t` (")
            .and_then(|sql| sql.strip_suffix(") ENGINE = MergeTree"))
            .unwrap_or_else(|| panic!("{sql}"))
            .to_owned()
    }

    fn alter(define: impl FnOnce(&mut Blueprint)) -> String {
        sql(&single().schema().alter("t", define))
    }

    #[test]
    fn integers_take_their_size_and_sign() {
        let sql = columns(|table| {
            table.tiny_integer("a");
            table.small_integer("b");
            table.medium_integer("c");
            table.integer("d");
            table.big_integer("e");
            table.unsigned_tiny_integer("f");
            table.unsigned_small_integer("g");
            table.unsigned_medium_integer("h");
            table.unsigned_integer("i");
            table.unsigned_big_integer("j");
            table.big_integer("k").unsigned();
        });

        assert_eq!(
            sql,
            "`a` Int8, `b` Int16, `c` Int32, `d` Int32, `e` Int64, \
             `f` UInt8, `g` UInt16, `h` UInt32, `i` UInt32, `j` UInt64, `k` UInt64"
        );
    }

    #[test]
    fn numbers_text_and_documents_map_to_clickhouse_types() {
        let sql = columns(|table| {
            table.float("a");
            table.float("b").precision(53);
            table.double("c");
            table.decimal("d", 18, 4);
            table.boolean("e");
            table.char("f");
            table.string("g");
            table.tiny_text("h");
            table.text("i");
            table.medium_text("j");
            table.long_text("k");
            table.binary("l");
            table.enumeration("m", ["draft", "it's live"]);
            table.json("n");
            table.jsonb("o");
        });

        assert_eq!(
            sql,
            "`a` Float32, `b` Float64, `c` Float64, `d` Decimal(18, 4), `e` Bool, `f` String, \
             `g` String, `h` String, `i` String, `j` String, `k` String, `l` String, \
             `m` Enum('draft', 'it\\'s live'), `n` JSON, `o` JSON"
        );
    }

    #[test]
    fn dates_and_times_keep_microseconds_unless_a_precision_is_set() {
        let sql = columns(|table| {
            table.date("a");
            table.date_time("b");
            table.timestamp("c");
            table.timestamp("d").precision(3);
            table.time("e");
            table.time("f").precision(0);
            table.year("g");
        });

        assert_eq!(
            sql,
            "`a` Date32, `b` DateTime64(6), `c` DateTime64(6, 'UTC'), `d` DateTime64(3, 'UTC'), \
             `e` Time64(6), `f` Time64(0), `g` UInt16"
        );
    }

    #[test]
    fn identifiers_addresses_and_containers_map_to_clickhouse_types() {
        let sql = create(|table| {
            table.uuid("a");
            table.ulid("b");
            table.ip_address("c");
            table.ip_v4("d");
            table.ip_v6("e");
            table.mac_address("f");
            table.array("g", "LowCardinality(String)");
            table.map("h", "String", "UInt64");
            table.column("i", "AggregateFunction(uniq, UUID)");
            table.vector("embedding", 3);
        });

        assert_eq!(
            sql,
            "CREATE TABLE `t` (`a` UUID, `b` FixedString(26), `c` IPv6, `d` IPv4, `e` IPv6, \
             `f` String, `g` Array(LowCardinality(String)), `h` Map(String, UInt64), \
             `i` AggregateFunction(uniq, UUID), `embedding` Array(Float32), \
             CONSTRAINT `t_embedding_dimensions` CHECK length(`embedding`) = 3) ENGINE = MergeTree"
        );
    }

    #[test]
    fn modifiers_wrap_the_type_and_add_defaults_comments_and_codecs() {
        let sql = columns(|table| {
            table.string("a").nullable();
            table.string("b").low_cardinality().nullable();
            table.string("c").default("it's");
            table.integer("d").default(-1);
            table.boolean("e").default(false);
            table.double("f").default(0.5);
            table.uuid("g").default(raw("generateUUIDv4()"));
            table.date("h").use_current();
            table.timestamp("i").use_current().precision(3);
            table.string("j").stored_as("lower(c)");
            table.string("k").virtual_as("upper(c)");
            table.string("l").comment("Where it's from");
            table.unsigned_integer("m").codec("T64, ZSTD(1)");
            table.integer("n").default(0).comment("o").codec("ZSTD");
        });

        assert_eq!(
            sql,
            "`a` Nullable(String), `b` LowCardinality(Nullable(String)), `c` String DEFAULT 'it\\'s', \
             `d` Int32 DEFAULT -1, `e` Bool DEFAULT false, `f` Float64 DEFAULT 0.5, \
             `g` UUID DEFAULT generateUUIDv4(), `h` Date32 DEFAULT today(), \
             `i` DateTime64(3, 'UTC') DEFAULT now64(3), `j` String MATERIALIZED lower(c), \
             `k` String ALIAS upper(c), `l` String COMMENT 'Where it\\'s from', \
             `m` UInt32 CODEC(T64, ZSTD(1)), `n` Int32 DEFAULT 0 COMMENT 'o' CODEC(ZSTD)"
        );
    }

    #[test]
    fn a_modifier_that_doesnt_apply_names_itself_and_the_column() {
        let clickhouse = single();

        let unsigned = clickhouse.schema().create("t", |table| {
            table.string("path").unsigned();
        });
        assert_eq!(
            error(&unsigned),
            "`unsigned` doesn't apply to column `path`, a String"
        );

        let precision = clickhouse.schema().alter("t", |table| {
            table.uuid("id").precision(3);
        });
        assert_eq!(
            error(&precision),
            "`precision` doesn't apply to column `id`, a UUID"
        );

        let use_current = clickhouse.schema().create("t", |table| {
            table.time("at").use_current();
        });
        assert_eq!(
            error(&use_current),
            "`use_current` doesn't apply to column `at`, a Time64(6)"
        );
    }

    #[test]
    fn a_table_is_a_merge_tree_with_the_keys_settings_and_comment_it_sets() {
        let sql = create(|table| {
            table.uuid("id");
            table.unsigned_integer("site_id");
            table.timestamp("viewed_at");
            table.string("path");

            table
                .index("path")
                .algorithm("bloom_filter(0.01)")
                .granularity(4);
            table.index(["site_id", "lower(path)"]).name("by_site_path");
            table.check("known_site", "site_id > 0");

            table.order_by(["site_id", "toDate(viewed_at)", "intHash32(id)"]);
            table.partition_by("toYYYYMM(viewed_at)");
            table.primary(["site_id", "toDate(viewed_at)"]);
            table.sample_by("intHash32(id)");
            table.ttl("viewed_at + INTERVAL 90 DAY");
            table.setting("index_granularity", 8192);
            table.setting("storage_policy", "hot_and_cold");
            table.comment("Every page view");
        });

        assert_eq!(
            sql,
            "CREATE TABLE `t` (`id` UUID, `site_id` UInt32, `viewed_at` DateTime64(6, 'UTC'), \
             `path` String, INDEX `t_path_index` path TYPE bloom_filter(0.01) GRANULARITY 4, \
             INDEX `by_site_path` (site_id, lower(path)) TYPE minmax, \
             CONSTRAINT `known_site` CHECK site_id > 0) ENGINE = MergeTree \
             ORDER BY (site_id, toDate(viewed_at), intHash32(id)) \
             PARTITION BY toYYYYMM(viewed_at) PRIMARY KEY (site_id, toDate(viewed_at)) \
             SAMPLE BY intHash32(id) TTL viewed_at + INTERVAL 90 DAY \
             SETTINGS index_granularity = 8192, storage_policy = 'hot_and_cold' \
             COMMENT 'Every page view'"
        );
    }

    #[test]
    fn an_empty_sorting_key_is_a_tuple() {
        let sql = create(|table| {
            table.string("line");
            table.order_by(Vec::<String>::new());
        });

        assert_eq!(
            sql,
            "CREATE TABLE `t` (`line` String) ENGINE = MergeTree ORDER BY tuple()"
        );
    }

    #[test]
    fn each_engine_is_written_as_it_is_named() {
        for engine in [
            "MergeTree",
            "ReplacingMergeTree(version)",
            "SummingMergeTree((views, visitors))",
            "AggregatingMergeTree",
            "CollapsingMergeTree(sign)",
            "ReplicatedMergeTree('/clickhouse/tables/{shard}/t', '{replica}')",
            "Memory",
        ] {
            let sql = create(|table| {
                table.integer("id");
                table.engine(engine);
            });

            assert_eq!(
                sql,
                format!("CREATE TABLE `t` (`id` Int32) ENGINE = {engine}")
            );
        }
    }

    #[test]
    fn replicated_engines_are_replicated_only_on_a_cluster() {
        for (engine, replicated) in [
            ("MergeTree", "ReplicatedMergeTree"),
            (
                "ReplacingMergeTree(version)",
                "ReplicatedReplacingMergeTree(version)",
            ),
            (
                "SummingMergeTree(views)",
                "ReplicatedSummingMergeTree(views)",
            ),
            ("AggregatingMergeTree", "ReplicatedAggregatingMergeTree"),
            (
                "CollapsingMergeTree(sign)",
                "ReplicatedCollapsingMergeTree(sign)",
            ),
            ("ReplicatedMergeTree", "ReplicatedMergeTree"),
        ] {
            let define = |table: &mut Blueprint| {
                table.integer("id");
                table.engine(engine);
                table.replicated();
                table.order_by("id");
            };

            assert_eq!(
                sql(&cluster().schema().create("t", define)),
                format!(
                    "CREATE TABLE `t` ON CLUSTER 'events' (`id` Int32) ENGINE = {replicated} ORDER BY id"
                )
            );
            assert_eq!(
                sql(&single().schema().create("t", define)),
                format!("CREATE TABLE `t` (`id` Int32) ENGINE = {engine} ORDER BY id")
            );
        }

        let clickhouse = single();
        let memory = clickhouse.schema().create("t", |table| {
            table.integer("id");
            table.engine("Memory");
            table.replicated();
        });
        assert_eq!(
            error(&memory),
            "`Memory` has no `Replicated` form, so `replicated` doesn't apply"
        );
    }

    #[test]
    fn alter_changes_the_table_in_one_statement() {
        let sql = alter(|table| {
            table.string("referrer").nullable();
            table.string("path").low_cardinality().change();
            table.drop_column(["legacy", "unused"]);
            table.rename_column("duration", "duration_ms");
            table.comment_column("site_id", "The site's id");
            table.index("referrer").algorithm("bloom_filter");
            table.drop_index("t_path_index");
            table.check("short_path", "length(path) < 2048");
            table.drop_check("known_site");
            table.order_by(["site_id", "referrer"]);
            table.sample_by("site_id");
            table.ttl("viewed_at + INTERVAL 1 YEAR");
            table.setting("merge_with_ttl_timeout", 3600);
            table.comment("Page views");
        });

        assert_eq!(
            sql,
            "ALTER TABLE `t` ADD COLUMN `referrer` Nullable(String), \
             MODIFY COLUMN `path` LowCardinality(String), DROP COLUMN `legacy`, DROP COLUMN `unused`, \
             RENAME COLUMN `duration` TO `duration_ms`, COMMENT COLUMN `site_id` 'The site\\'s id', \
             ADD INDEX `t_referrer_index` referrer TYPE bloom_filter, DROP INDEX `t_path_index`, \
             ADD CONSTRAINT `short_path` CHECK length(path) < 2048, DROP CONSTRAINT `known_site`, \
             MODIFY ORDER BY (site_id, referrer), MODIFY SAMPLE BY site_id, \
             MODIFY TTL viewed_at + INTERVAL 1 YEAR, MODIFY COMMENT 'Page views', \
             MODIFY SETTING merge_with_ttl_timeout = 3600"
        );
    }

    #[test]
    fn an_alter_that_changes_nothing_runs_nothing() {
        let clickhouse = single();
        let change = clickhouse.schema().alter("t", |_table| {});

        assert!(change.to_sql().unwrap().is_empty());
    }

    #[test]
    fn what_a_table_was_created_with_cant_change_in_alter() {
        let clickhouse = single();
        let engine = clickhouse
            .schema()
            .alter("t", |table| table.engine("ReplacingMergeTree"));
        assert_eq!(
            error(&engine),
            "`engine` can't change in `alter`; create a new table and copy the rows into it"
        );

        let partition = clickhouse
            .schema()
            .alter("t", |table| table.partition_by("toYear(at)"));
        assert!(error(&partition).starts_with("`partition_by` can't change"));
    }

    #[test]
    fn create_takes_no_changes_to_existing_columns() {
        let clickhouse = single();
        let change = clickhouse.schema().create("t", |table| {
            table.integer("id");
            table.drop_column("legacy");
        });

        assert_eq!(error(&change), "`drop_column` only applies in `alter`");
    }

    #[test]
    fn on_a_cluster_every_change_runs_on_each_node() {
        let clickhouse = cluster();

        assert_eq!(
            sql(&clickhouse
                .schema()
                .alter("t", |table| table.drop_column("a"))),
            "ALTER TABLE `t` ON CLUSTER 'events' DROP COLUMN `a`"
        );
        assert_eq!(
            sql(&clickhouse.schema().drop("t")),
            "DROP TABLE `t` ON CLUSTER 'events' SYNC"
        );
        assert_eq!(
            sql(&clickhouse.schema().drop_if_exists("t")),
            "DROP TABLE IF EXISTS `t` ON CLUSTER 'events' SYNC"
        );
        assert_eq!(
            sql(&clickhouse.schema().rename("t", "u")),
            "RENAME TABLE `t` TO `u` ON CLUSTER 'events'"
        );
    }

    #[test]
    fn names_are_quoted_with_their_database() {
        let clickhouse = single();

        assert_eq!(sql(&clickhouse.schema().drop("t")), "DROP TABLE `t` SYNC");
        assert_eq!(
            sql(&clickhouse
                .schema()
                .rename("analytics.views", "analytics.page`views")),
            "RENAME TABLE `analytics`.`views` TO `analytics`.`page\\`views`"
        );
        assert_eq!(
            sql(&clickhouse.schema().create("analytics.t", |table| {
                table.integer("id");
                table.index("id");
            })),
            "CREATE TABLE `analytics`.`t` (`id` Int32, INDEX `t_id_index` id TYPE minmax) ENGINE = MergeTree"
        );
    }
}
