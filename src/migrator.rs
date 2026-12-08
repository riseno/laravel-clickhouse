use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use crate::connection::Connection;
use crate::migration::Migration;

/// The table that records which migrations ran, in the connection's database.
const TABLE: &str = "migrations";

/// The migrations the application registered, which
/// [`ClickHouseServiceProvider::migrations`](crate::ClickHouseServiceProvider::migrations) sets.
#[derive(Debug)]
pub(crate) struct Migrations(pub(crate) Vec<Migration>);

/// A migration that ran, and the batch of `clickhouse:migrate` that ran it.
#[derive(Debug, clickhouse::Row, Deserialize)]
pub(crate) struct Record {
    pub(crate) migration: String,
    pub(crate) batch: u32,
}

/// Runs and rolls back migrations on one connection.
pub(crate) struct Migrator<'a> {
    connection: Connection,
    migrations: &'a [Migration],
}

impl<'a> Migrator<'a> {
    pub(crate) fn new(connection: Connection, migrations: &'a [Migration]) -> Self {
        Self {
            connection,
            migrations,
        }
    }

    /// Runs the pending migrations, in name order, as one batch, calling `each` before each one.
    /// Returns how many ran.
    pub(crate) async fn migrate(&self, mut each: impl FnMut(&str)) -> laravel::Result<usize> {
        let migrations = self.registered()?;
        self.prepare().await?;
        let ran = self.ran().await?;
        let batch = ran.iter().map(|record| record.batch).max().unwrap_or(0) + 1;
        let pending = pending(&migrations, &ran);

        for migration in &pending {
            each(migration.name());
            migration.run_up(&self.connection).await?;
            // `ran_at` sets each record apart, since a replicated table drops a block it has seen
            // before, as when a migration runs again after a rollback.
            self.connection
                .query(&format!(
                    "INSERT INTO {TABLE} (migration, batch, ran_at) VALUES (?, ?, now64(6))"
                ))
                .bind(migration.name())
                .bind(batch)
                .execute()
                .await?;
        }

        Ok(pending.len())
    }

    /// Rolls back the last batch, or the last `step` migrations, newest first, calling `each`
    /// before each one. Returns how many rolled back.
    ///
    /// Nothing rolls back unless every migration to roll back is registered and has a `down`.
    pub(crate) async fn rollback(
        &self,
        step: Option<usize>,
        mut each: impl FnMut(&str),
    ) -> laravel::Result<usize> {
        let migrations = self.registered()?;
        let ran = self.ran().await?;
        let names = to_roll_back(&ran, step);
        let plan = names
            .iter()
            .map(|name| match migrations.get(name.as_str()) {
                Some(migration) if migration.has_down() => Ok(*migration),
                Some(_) => Err(laravel::Error::msg(format!(
                    "migration `{name}` has no down, so nothing was rolled back"
                ))),
                None => Err(laravel::Error::msg(format!(
                    "migration `{name}` isn't registered, so nothing was rolled back"
                ))),
            })
            .collect::<laravel::Result<Vec<_>>>()?;

        for migration in &plan {
            each(migration.name());
            migration.run_down(&self.connection).await?;
            self.connection
                .query(&format!("DELETE FROM {TABLE} WHERE migration = ?"))
                .bind(migration.name())
                .execute()
                .await?;
        }

        Ok(plan.len())
    }

    /// Every registered or recorded migration, in name order, with its batch and status.
    pub(crate) async fn status(&self) -> laravel::Result<Vec<[String; 3]>> {
        let migrations = self.registered()?;
        Ok(status(&migrations, &self.ran().await?))
    }

    /// Drops the connection's database and runs every migration into a new one.
    pub(crate) async fn fresh(&self) -> laravel::Result<()> {
        let sql = format!(
            "DROP DATABASE IF EXISTS {} {} SYNC",
            quote(self.connection.database()),
            self.connection.on_cluster()
        );
        self.system().query_raw(&sql).execute().await?;
        self.migrate(|_| {}).await?;

        Ok(())
    }

    /// The migrations by name.
    fn registered(&self) -> laravel::Result<BTreeMap<&'a str, &'a Migration>> {
        let mut registered = BTreeMap::new();
        for migration in self.migrations {
            if registered.insert(migration.name(), migration).is_some() {
                return Err(laravel::Error::msg(format!(
                    "migration `{}` is registered twice",
                    migration.name()
                )));
            }
        }

        Ok(registered)
    }

    /// Creates the database, when it doesn't exist, and the migrations table.
    async fn prepare(&self) -> laravel::Result<()> {
        let database = self.connection.database();
        let databases: u64 = self
            .system()
            .query("SELECT count() FROM system.databases WHERE name = ?")
            .bind(database)
            .fetch_one()
            .await?;
        if databases == 0 {
            let sql = format!(
                "CREATE DATABASE IF NOT EXISTS {} {}",
                quote(database),
                self.connection.on_cluster()
            );
            self.system().query_raw(&sql).execute().await?;
        }

        self.connection
            .query_raw(&create_table(&self.connection))
            .execute()
            .await
    }

    /// The migrations that ran, by batch, or none when the table doesn't exist yet.
    async fn ran(&self) -> laravel::Result<Vec<Record>> {
        let tables: u64 = self
            .system()
            .query("SELECT count() FROM system.tables WHERE database = ? AND name = ?")
            .bind(self.connection.database())
            .bind(TABLE)
            .fetch_one()
            .await?;
        if tables == 0 {
            return Ok(Vec::new());
        }

        self.connection
            .query(&format!(
                "SELECT ?fields FROM {TABLE} ORDER BY batch, migration"
            ))
            .fetch_all()
            .await
    }

    /// The connection in the `system` database, which always exists.
    fn system(&self) -> Connection {
        self.connection.in_database("system")
    }
}

/// The migrations table's DDL: on a cluster, replicated to every node under one path, so each
/// node sees every record.
fn create_table(connection: &Connection) -> String {
    let engine = match connection.cluster() {
        Some(_) => "ReplicatedMergeTree('/clickhouse/tables/{database}/migrations', '{replica}')",
        None => "MergeTree",
    };

    format!(
        "CREATE TABLE IF NOT EXISTS {TABLE} {} \
         (migration String, batch UInt32, ran_at DateTime64(6)) ENGINE = {engine} ORDER BY migration",
        connection.on_cluster()
    )
}

/// A database or table name, quoted.
fn quote(name: &str) -> String {
    format!("`{}`", name.replace('\\', "\\\\").replace('`', "\\`"))
}

/// The registered migrations that haven't run, in name order.
fn pending<'a>(migrations: &BTreeMap<&str, &'a Migration>, ran: &[Record]) -> Vec<&'a Migration> {
    let ran: BTreeSet<&str> = ran.iter().map(|record| record.migration.as_str()).collect();

    migrations
        .iter()
        .filter(|(name, _)| !ran.contains(*name))
        .map(|(_, migration)| *migration)
        .collect()
}

/// The migrations to roll back, newest first: the last batch, or the last `step` migrations.
fn to_roll_back(ran: &[Record], step: Option<usize>) -> Vec<String> {
    let mut newest_first: Vec<&Record> = ran.iter().collect();
    newest_first.sort_by(|a, b| (b.batch, &b.migration).cmp(&(a.batch, &a.migration)));
    let last_batch = newest_first.first().map(|record| record.batch);

    newest_first
        .into_iter()
        .take(step.unwrap_or(usize::MAX))
        .filter(|record| step.is_some() || Some(record.batch) == last_batch)
        .map(|record| record.migration.clone())
        .collect()
}

/// Each migration's name, batch and status, as Laravel's `migrate:status` lists them.
fn status(migrations: &BTreeMap<&str, &Migration>, ran: &[Record]) -> Vec<[String; 3]> {
    let latest = ran.iter().map(|record| record.migration.as_str()).max();
    let mut rows: BTreeMap<&str, (String, &str)> = migrations
        .keys()
        .map(|&name| {
            let status = if latest.is_some_and(|latest| latest > name) {
                "pending, out of order"
            } else {
                "pending"
            };
            (name, (String::new(), status))
        })
        .collect();
    for record in ran {
        let status = if migrations.contains_key(record.migration.as_str()) {
            "ran"
        } else {
            "ran, not registered"
        };
        rows.insert(&record.migration, (record.batch.to_string(), status));
    }

    rows.into_iter()
        .map(|(name, (batch, status))| [name.to_owned(), batch, status.to_owned()])
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::config::ConnectionConfig;

    use super::*;

    fn migration(name: &str) -> Migration {
        Migration::sql(name, "SELECT 1")
    }

    fn record(migration: &str, batch: u32) -> Record {
        Record {
            migration: migration.to_owned(),
            batch,
        }
    }

    fn by_name(migrations: &[Migration]) -> BTreeMap<&str, &Migration> {
        migrations
            .iter()
            .map(|migration| (migration.name(), migration))
            .collect()
    }

    #[test]
    fn pending_migrations_run_in_name_order_whatever_order_they_are_registered_in() {
        let migrations = [
            migration("2026_12_10_000000_c"),
            migration("2026_12_08_000000_a"),
            migration("2026_12_09_000000_b"),
        ];
        let ran = [record("2026_12_09_000000_b", 1)];

        let names: Vec<_> = pending(&by_name(&migrations), &ran)
            .into_iter()
            .map(Migration::name)
            .collect();

        assert_eq!(names, ["2026_12_08_000000_a", "2026_12_10_000000_c"]);
    }

    #[test]
    fn rollback_takes_the_last_batch_newest_first() {
        let ran = [
            record("2026_12_08_000000_a", 1),
            record("2026_12_09_000000_b", 2),
            record("2026_12_10_000000_c", 2),
        ];

        assert_eq!(
            to_roll_back(&ran, None),
            ["2026_12_10_000000_c", "2026_12_09_000000_b"]
        );
        assert_eq!(
            to_roll_back(&ran, Some(3)),
            [
                "2026_12_10_000000_c",
                "2026_12_09_000000_b",
                "2026_12_08_000000_a"
            ]
        );
        assert_eq!(to_roll_back(&ran, Some(1)), ["2026_12_10_000000_c"]);
        assert!(to_roll_back(&[], None).is_empty());
    }

    #[test]
    fn status_lists_every_migration_by_name() {
        let migrations = [
            migration("2026_12_08_000000_a"),
            migration("2026_12_09_000000_b"),
            migration("2026_12_11_000000_d"),
        ];
        let ran = [
            record("2026_12_08_000000_a", 1),
            record("2026_12_10_000000_c", 2),
        ];

        assert_eq!(
            status(&by_name(&migrations), &ran),
            [
                ["2026_12_08_000000_a", "1", "ran"],
                ["2026_12_09_000000_b", "", "pending, out of order"],
                ["2026_12_10_000000_c", "2", "ran, not registered"],
                ["2026_12_11_000000_d", "", "pending"],
            ]
        );
    }

    #[test]
    fn a_name_registered_twice_is_an_error() {
        let migrations = [
            migration("2026_12_08_000000_a"),
            migration("2026_12_08_000000_a"),
        ];
        let connection = Connection::new("default", &ConnectionConfig::default());

        let error = Migrator::new(connection, &migrations)
            .registered()
            .unwrap_err();

        assert!(error.to_string().contains("registered twice"), "{error}");
    }

    #[test]
    fn on_a_cluster_the_migrations_table_is_replicated_on_every_node() {
        let single = Connection::new("default", &ConnectionConfig::default());
        assert_eq!(
            create_table(&single),
            "CREATE TABLE IF NOT EXISTS migrations  \
             (migration String, batch UInt32, ran_at DateTime64(6)) ENGINE = MergeTree ORDER BY migration"
        );

        let config = ConnectionConfig {
            cluster: Some("events".into()),
            ..ConnectionConfig::default()
        };
        assert_eq!(
            create_table(&Connection::new("default", &config)),
            "CREATE TABLE IF NOT EXISTS migrations ON CLUSTER 'events' \
             (migration String, batch UInt32, ran_at DateTime64(6)) \
             ENGINE = ReplicatedMergeTree('/clickhouse/tables/{database}/migrations', '{replica}') \
             ORDER BY migration"
        );
    }
}
