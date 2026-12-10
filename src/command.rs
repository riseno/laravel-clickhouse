use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::time::Instant;

use laravel::console::{Console, command};
use laravel::container::Inject;
use laravel::str::Str as _;

use crate::connection::Connection;
use crate::manager::ClickHouse;
use crate::migration::{Migrations, Migrator};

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

/// Create a ClickHouse migration
#[command("clickhouse:make:migration")]
pub(crate) async fn make_migration(
    console: &mut Console,
    /// What the migration does, such as `create_page_views_table`
    name: String,
    /// The table to create
    #[arg(long, value_name = "TABLE", conflicts_with = "table")]
    create: Option<String>,
    /// The table to change
    #[arg(long, value_name = "TABLE")]
    table: Option<String>,
) -> laravel::Result<()> {
    let snake = name.snake();
    if snake.is_empty() || !snake.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(laravel::Error::msg(format!(
            "migration name `{name}` can only have letters, digits and underscores"
        )));
    }

    let stub = match (table, create) {
        (None, Some(table)) => Stub::Create(table),
        (Some(table), _) => Stub::Alter(table),
        (None, None) => Stub::guess(&snake),
    };
    let path = format!(
        "database/clickhouse/{}_{snake}.rs",
        laravel::now().strftime("%Y_%m_%d_%H%M%S")
    );
    let file = laravel::config().app.base_path.join(&path);
    let write = || {
        fs::create_dir_all(file.parent().expect("the path has a directory"))?;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&file)?
            .write_all(stub.contents().as_bytes())
    };
    write().map_err(|error| laravel::Error::msg(format!("failed to write `{path}`: {error}")))?;
    console.success(format!("Migration created at `{path}`."));

    Ok(())
}

/// The migration `clickhouse:make:migration` writes, from the table it creates or changes.
#[derive(Debug, PartialEq, Eq)]
enum Stub {
    Create(String),
    Alter(String),
    Blank,
}

impl Stub {
    /// The table in a name such as `create_page_views_table` or `add_referrer_to_page_views_table`,
    /// as Laravel's `make:migration` reads it.
    fn guess(name: &str) -> Self {
        let table = |table: &str| table.strip_suffix("_table").unwrap_or(table).to_owned();
        if let Some(created) = name
            .strip_prefix("create_")
            .filter(|created| !created.is_empty())
        {
            return Self::Create(table(created));
        }

        let changed = ["_to_", "_from_", "_in_"]
            .iter()
            .filter_map(|separator| {
                let at = name.rfind(separator).filter(|&at| at > 0)?;
                Some((at, &name[at + separator.len()..]))
            })
            .max_by_key(|&(at, _)| at);
        match changed {
            Some((_, changed)) if !changed.is_empty() => Self::Alter(table(changed)),
            _ => Self::Blank,
        }
    }

    fn contents(&self) -> String {
        let (imports, parameter, up, down) = match self {
            Self::Create(table) => (
                "use laravel_clickhouse::Connection;\nuse laravel_clickhouse::schema::raw;\n",
                "clickhouse",
                format!(
                    "    clickhouse
        .schema()
        .create({table:?}, |table| {{
            table.uuid(\"id\").default(raw(\"generateUUIDv4()\"));
            table.timestamp(\"created_at\").use_current();

            table.order_by([\"created_at\", \"id\"]);
        }})
        .await"
                ),
                format!("    clickhouse.schema().drop_if_exists({table:?}).await"),
            ),
            Self::Alter(table) => {
                let alter =
                    format!("    clickhouse.schema().alter({table:?}, |_table| {{}}).await");
                (
                    "use laravel_clickhouse::Connection;\n",
                    "clickhouse",
                    alter.clone(),
                    alter,
                )
            }
            Self::Blank => (
                "use laravel_clickhouse::Connection;\n",
                "_clickhouse",
                "    Ok(())".to_owned(),
                "    Ok(())".to_owned(),
            ),
        };

        format!(
            "{imports}
pub async fn up({parameter}: &Connection) -> laravel::Result<()> {{
{up}
}}

pub async fn down({parameter}: &Connection) -> laravel::Result<()> {{
{down}
}}
"
        )
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stub_comes_from_the_name_as_laravel_reads_it() {
        let create = |table: &str| Stub::Create(table.to_owned());
        let alter = |table: &str| Stub::Alter(table.to_owned());

        assert_eq!(Stub::guess("create_page_views_table"), create("page_views"));
        assert_eq!(Stub::guess("create_page_views"), create("page_views"));
        assert_eq!(
            Stub::guess("add_referrer_to_page_views_table"),
            alter("page_views")
        );
        assert_eq!(
            Stub::guess("remove_referrer_from_page_views"),
            alter("page_views")
        );
        assert_eq!(
            Stub::guess("index_path_in_page_views_table"),
            alter("page_views")
        );
        assert_eq!(
            Stub::guess("move_a_to_b_in_daily_views_table"),
            alter("daily_views")
        );
        assert_eq!(Stub::guess("backfill_referrers"), Stub::Blank);
        assert_eq!(Stub::guess("create_"), Stub::Blank);
    }

    #[test]
    fn a_blank_migration_does_nothing_either_way() {
        assert_eq!(
            Stub::Blank.contents(),
            "use laravel_clickhouse::Connection;

pub async fn up(_clickhouse: &Connection) -> laravel::Result<()> {
    Ok(())
}

pub async fn down(_clickhouse: &Connection) -> laravel::Result<()> {
    Ok(())
}
"
        );
    }
}
