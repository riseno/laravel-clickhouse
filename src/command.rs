use std::time::Instant;

use laravel::console::{Console, command};
use laravel::container::Inject;

use crate::connection::Connection;
use crate::manager::ClickHouse;
use crate::migrator::{Migrations, Migrator};

/// Run the pending ClickHouse migrations
#[command("clickhouse:migrate")]
pub(crate) async fn migrate(
    console: &mut Console,
    clickhouse: Inject<ClickHouse>,
    migrations: Inject<Migrations>,
    /// The ClickHouse connection to use, instead of the default
    #[arg(long, value_name = "CONNECTION")]
    connection: Option<String>,
    /// Run without asking for confirmation in production
    #[arg(long)]
    force: bool,
) -> laravel::Result<u8> {
    if !confirmed(force, console).await? {
        return Ok(1);
    }
    let migrator = Migrator::new(resolve(&clickhouse, connection)?, &migrations.0);

    let ran = migrator
        .migrate(|name| console.step(format!("Migrating `{name}`...")))
        .await?;
    if ran == 0 {
        console.info("No pending migrations found.");
    } else {
        console.success(format!("{} ran.", count(ran)));
    }

    Ok(0)
}

/// Roll back the last batch of ClickHouse migrations
#[command("clickhouse:migrate:rollback")]
pub(crate) async fn rollback(
    console: &mut Console,
    clickhouse: Inject<ClickHouse>,
    migrations: Inject<Migrations>,
    /// The ClickHouse connection to use, instead of the default
    #[arg(long, value_name = "CONNECTION")]
    connection: Option<String>,
    /// Roll back this many migrations, instead of the last batch
    #[arg(long, value_name = "STEPS")]
    step: Option<usize>,
    /// Run without asking for confirmation in production
    #[arg(long)]
    force: bool,
) -> laravel::Result<u8> {
    if !confirmed(force, console).await? {
        return Ok(1);
    }
    let migrator = Migrator::new(resolve(&clickhouse, connection)?, &migrations.0);

    let rolled_back = migrator
        .rollback(step, |name| {
            console.step(format!("Rolling back `{name}`..."))
        })
        .await?;
    if rolled_back == 0 {
        console.info("Nothing to roll back.");
    } else {
        console.success(format!("{} rolled back.", count(rolled_back)));
    }

    Ok(0)
}

/// List the ClickHouse migrations and whether they ran
#[command("clickhouse:migrate:status")]
pub(crate) async fn status(
    console: &mut Console,
    clickhouse: Inject<ClickHouse>,
    migrations: Inject<Migrations>,
    /// The ClickHouse connection to use, instead of the default
    #[arg(long, value_name = "CONNECTION")]
    connection: Option<String>,
) -> laravel::Result<()> {
    let migrator = Migrator::new(resolve(&clickhouse, connection)?, &migrations.0);

    let rows = migrator.status().await?;
    if rows.is_empty() {
        console.info("No migrations found.");
    } else {
        console.table(["Migration", "Batch", "Status"], rows);
    }

    Ok(())
}

/// Check that ClickHouse answers, and print its version
#[command("clickhouse:ping")]
pub(crate) async fn ping(
    console: &mut Console,
    clickhouse: Inject<ClickHouse>,
    /// The ClickHouse connection to use, instead of the default
    #[arg(long, value_name = "CONNECTION")]
    connection: Option<String>,
) -> laravel::Result<u8> {
    let connection = resolve(&clickhouse, connection)?;
    let started = Instant::now();

    match connection
        .query("SELECT version()")
        .fetch_one::<String>()
        .await
    {
        Ok(version) => {
            console.success(format!(
                "ClickHouse {version} answered on `{}` in {} ms.",
                connection.name(),
                started.elapsed().as_millis()
            ));
            Ok(0)
        }
        Err(error) => {
            console.error(format!(
                "ClickHouse on `{}` didn't answer: {error}",
                connection.name()
            ));
            Ok(1)
        }
    }
}

/// The `--connection` connection, or the default one.
fn resolve(clickhouse: &ClickHouse, connection: Option<String>) -> laravel::Result<Connection> {
    match connection {
        Some(name) => clickhouse.connection(&name),
        None => clickhouse.default_connection(),
    }
}

/// Whether to go on: always outside production, and in production with `--force` or a yes.
async fn confirmed(force: bool, console: &mut Console) -> laravel::Result<bool> {
    if force || !laravel::config().app.env.is_production() {
        return Ok(true);
    }

    console.warn("The application is in production.");
    let confirmed = console
        .confirm("Are you sure you want to run this command?")
        .default(false)
        .await?;
    if !confirmed {
        console.info("Command cancelled.");
    }

    Ok(confirmed)
}

fn count(migrations: usize) -> String {
    match migrations {
        1 => "1 migration".to_owned(),
        count => format!("{count} migrations"),
    }
}
