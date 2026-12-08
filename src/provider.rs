use laravel::config::{Config, Env};
use laravel::container::{Container, Registrar};
use laravel::foundation::ServiceProvider;

use crate::config::ClickHouseConfig;
use crate::manager::ClickHouse;
use crate::migration::Migration;
use crate::migrator::Migrations;

/// Registers [`ClickHouse`], the application's connections, the migrations, and the
/// `clickhouse:migrate`, `clickhouse:migrate:rollback`, `clickhouse:migrate:status`,
/// `clickhouse:make:migration` and `clickhouse:ping` commands.
///
/// Register it in `src/app.rs`, with the application's migrations:
///
/// ```ignore
/// use laravel::Application;
/// use laravel_clickhouse::ClickHouseServiceProvider;
///
/// laravel_clickhouse::migrations!(fn clickhouse_migrations = "database/clickhouse");
///
/// let app = Application::configure().with_providers(|providers| {
///     providers.add(ClickHouseServiceProvider::default().migrations(clickhouse_migrations()));
/// });
/// ```
///
/// The connections are built the first time one is asked for, and connect on their first query,
/// so an unreachable server doesn't stop the application from booting.
#[derive(Debug, Clone, Default)]
pub struct ClickHouseServiceProvider {
    migrations: Vec<Migration>,
}

impl ClickHouseServiceProvider {
    /// Adds migrations, which run in name order whatever order they're added in.
    #[must_use]
    pub fn migrations(mut self, migrations: impl IntoIterator<Item = Migration>) -> Self {
        self.migrations.extend(migrations);
        self
    }
}

impl ServiceProvider for ClickHouseServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.discover(env!("CARGO_CRATE_NAME"));

        app.instance(Migrations(self.migrations.clone()));
        app.singleton(|app: Container| async move {
            Ok(ClickHouse::new(app.config().section::<ClickHouseConfig>()))
        });
    }
}
