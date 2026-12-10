use std::fs::{self, File, OpenOptions};
use std::io;
use std::sync::Arc;

use laravel::container::Container;
use laravel::foundation::ApplicationBuilder;

use crate::config::ClickHouseConfig;
use crate::manager::ClickHouse;
use crate::migration::{Migrations, Migrator};

/// Gives each test application a migrated ClickHouse database of its own, as Laravel's
/// `refresh_database` does for SQL databases.
///
/// Call it on a test application:
///
/// ```no_run
/// use laravel_clickhouse::RefreshClickHouse;
///
/// pub fn configure() -> laravel::foundation::ApplicationBuilder {
///     laravel::Application::configure()
///         .for_testing(env!("CARGO_MANIFEST_DIR"))
///         .with_env("CLICKHOUSE_DATABASE", "analytics")
///         .refresh_clickhouse()
/// }
/// ```
///
/// The default connection borrows a numbered copy of its database, such as `analytics_test_1`,
/// that no other running test uses. When the application boots, the copy is dropped and every
/// migration runs into a new one, so each test starts from empty tables. Lock files in the
/// temporary directory mark the copies in use, across threads and processes, under both
/// `cargo test` and `cargo nextest`. The copies stay on the server after the tests, for the next
/// run to reuse.
pub trait RefreshClickHouse {
    /// Migrates a fresh copy of the default connection's database when the application boots.
    #[must_use]
    fn refresh_clickhouse(self) -> Self;
}

impl RefreshClickHouse for ApplicationBuilder {
    fn refresh_clickhouse(self) -> Self {
        self.with_config(|config, _| {
            let clickhouse = config.section_mut::<ClickHouseConfig>();
            let default = clickhouse.default.clone();
            if let Some(connection) = clickhouse.connections.get_mut(&default) {
                let (database, lease) = borrow(&connection.database)
                    .unwrap_or_else(|error| panic!("no test database could be locked: {error}"));
                connection.database = database;
                clickhouse.lease = Some(Arc::new(lease));
            }
        })
        .booted(|app: Container| async move {
            let migrations = app.resolve::<Migrations>().await?;
            let connection = app.resolve::<ClickHouse>().await?.default_connection()?;

            Migrator::new(connection, &migrations.0).fresh().await
        })
    }
}

/// The first copy of `database` that no other test holds, and the lock that holds it.
fn borrow(database: &str) -> io::Result<(String, File)> {
    let directory = std::env::temp_dir().join("laravel-clickhouse");
    fs::create_dir_all(&directory)?;

    for copy in 1.. {
        let name = format!("{database}_test_{copy}");
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(directory.join(format!("{name}.lock")))?;
        if lock.try_lock().is_ok() {
            return Ok((name, lock));
        }
    }

    unreachable!("there's a copy for every number")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_borrower_gets_its_own_copy_until_it_lets_go() {
        let database = format!("borrow_{}", std::process::id());
        let (first, first_lock) = borrow(&database).unwrap();
        let (second, _second_lock) = borrow(&database).unwrap();

        assert_eq!(first, format!("{database}_test_1"));
        assert_eq!(second, format!("{database}_test_2"));

        drop(first_lock);
        assert_eq!(borrow(&database).unwrap().0, first);
    }
}
