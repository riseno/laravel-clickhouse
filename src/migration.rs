mod migrator;

use std::fmt;
use std::pin::Pin;
use std::sync::Arc;

pub(crate) use self::migrator::{Migrations, Migrator};
use crate::connection::Connection;

type Run = Arc<
    dyn Fn(Connection) -> Pin<Box<dyn Future<Output = laravel::Result<()>> + Send>> + Send + Sync,
>;

/// One ClickHouse migration: a change to the schema, and optionally the change that undoes it.
///
/// Migrations run in name order, so start each name with the time you wrote it, as
/// `clickhouse:make:migration` does. A migration is usually a Rust file in `database/clickhouse`,
/// which [`migrations!`](crate::migrations!) registers with the rest of the directory. Its `up`
/// takes the [`Connection`] and changes the schema with the [schema builder](crate::schema), and
/// its optional `down` undoes it:
///
/// ```no_run
/// // database/clickhouse/2026_12_09_090000_add_referrer_to_page_views_table.rs
/// use laravel_clickhouse::Connection;
///
/// pub async fn up(clickhouse: &Connection) -> laravel::Result<()> {
///     clickhouse
///         .schema()
///         .alter("page_views", |table| {
///             table.string("referrer").low_cardinality();
///         })
///         .await
/// }
///
/// pub async fn down(clickhouse: &Connection) -> laravel::Result<()> {
///     clickhouse
///         .schema()
///         .alter("page_views", |table| table.drop_column("referrer"))
///         .await
/// }
/// ```
///
/// For what the builder doesn't cover, `up` runs SQL on the connection, with
/// [`on_cluster`](Connection::on_cluster) where `ON CLUSTER` goes. A migration may also be an SQL
/// file in the same directory, or one that [`sql_migration!`](crate::sql_migration) compiles in,
/// whose statements after `-- migrate:down` undo those above it:
///
/// ```sql
/// -- migrate:up
/// CREATE TABLE page_views {on_cluster} (
///     site_id UInt32,
///     path String,
///     viewed_at DateTime
/// ) ENGINE = MergeTree ORDER BY (site_id, viewed_at);
///
/// -- migrate:down
/// DROP TABLE page_views {on_cluster} SYNC;
/// ```
///
/// ClickHouse runs DDL outside transactions, so a migration that fails halfway leaves its earlier
/// statements applied. Keep to one change a migration, or write it with `IF NOT EXISTS` and
/// `IF EXISTS` so it can run again.
#[derive(Clone)]
pub struct Migration {
    name: String,
    up: Step,
    down: Option<Step>,
}

#[derive(Clone)]
enum Step {
    /// The statements, with `{on_cluster}` where `ON CLUSTER` goes.
    Sql(Vec<String>),
    Rust(Run),
}

impl Migration {
    /// A migration that runs `up`, which takes the [`Connection`], as in
    /// `Migration::new("2026_12_10_090000_backfill", |clickhouse| async move { .. })`.
    /// [`migrations!`](crate::migrations!) builds one for each Rust file.
    pub fn new<F, Fut>(name: impl Into<String>, up: F) -> Self
    where
        F: Fn(Connection) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = laravel::Result<()>> + Send + 'static,
    {
        Self {
            name: name.into(),
            up: Step::rust(up),
            down: None,
        }
    }

    /// Undoes the migration with `down`, so `clickhouse:migrate:rollback` can roll it back.
    #[must_use]
    pub fn down<F, Fut>(mut self, down: F) -> Self
    where
        F: Fn(Connection) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = laravel::Result<()>> + Send + 'static,
    {
        self.down = Some(Step::rust(down));
        self
    }

    /// A migration from SQL, whose statements end with `;`. The statements after a
    /// `-- migrate:down` line undo the ones after `-- migrate:up`, or above it.
    pub fn sql(name: impl Into<String>, sql: &str) -> Self {
        let (mut up, mut down) = (String::new(), None::<String>);
        for line in sql.lines() {
            match line.trim() {
                "-- migrate:up" => {}
                "-- migrate:down" => down = Some(String::new()),
                _ => {
                    let section = down.as_mut().unwrap_or(&mut up);
                    section.push_str(line);
                    section.push('\n');
                }
            }
        }

        Self {
            name: name.into(),
            up: Step::Sql(statements(&up)),
            down: down.map(|down| Step::Sql(statements(&down))),
        }
    }

    /// The migration's name, which the migrations table records.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn has_down(&self) -> bool {
        self.down.is_some()
    }

    pub(crate) async fn run_up(&self, connection: &Connection) -> laravel::Result<()> {
        self.up.run(connection).await
    }

    pub(crate) async fn run_down(&self, connection: &Connection) -> laravel::Result<()> {
        match &self.down {
            Some(down) => down.run(connection).await,
            None => Ok(()),
        }
    }
}

impl fmt::Debug for Migration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Migration")
            .field("name", &self.name)
            .field("down", &self.down.is_some())
            .finish_non_exhaustive()
    }
}

impl Step {
    fn rust<F, Fut>(run: F) -> Self
    where
        F: Fn(Connection) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = laravel::Result<()>> + Send + 'static,
    {
        Self::Rust(Arc::new(move |connection| Box::pin(run(connection))))
    }

    async fn run(&self, connection: &Connection) -> laravel::Result<()> {
        match self {
            Self::Sql(statements) => {
                for statement in statements {
                    let statement = statement.replace("{on_cluster}", &connection.on_cluster());
                    connection.query_raw(&statement).execute().await?;
                }
                Ok(())
            }
            Self::Rust(run) => run(connection.clone()).await,
        }
    }
}

/// A migration from an SQL file, compiled into the binary, named after the file without `.sql`.
///
/// The path is relative to the crate's `Cargo.toml`:
///
/// ```ignore
/// let migration = laravel_clickhouse::sql_migration!(
///     "database/clickhouse/2026_12_08_120000_create_page_views_table.sql"
/// );
/// ```
#[macro_export]
macro_rules! sql_migration {
    ($path:literal) => {
        $crate::Migration::sql(
            $crate::__file_stem($path),
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $path)),
        )
    };
}

#[doc(hidden)]
pub fn __file_stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.strip_suffix(".sql").unwrap_or(name)
}

/// Splits SQL into its statements at each `;` outside quotes and comments, since ClickHouse's
/// HTTP interface takes one statement a request. Statements of only comments are left out.
fn statements(sql: &str) -> Vec<String> {
    let mut statements = Vec::new();
    let (mut start, mut code) = (0, false);
    let mut chars = sql.char_indices().peekable();

    while let Some((index, c)) = chars.next() {
        match c {
            '\'' | '"' | '`' => {
                code = true;
                while let Some((_, next)) = chars.next() {
                    if next == '\\' {
                        chars.next();
                    } else if next == c {
                        break;
                    }
                }
            }
            '-' if chars.peek().is_some_and(|&(_, next)| next == '-') => {
                chars.find(|&(_, next)| next == '\n');
            }
            '/' if chars.peek().is_some_and(|&(_, next)| next == '*') => {
                chars.next();
                let mut previous = ' ';
                for (_, next) in chars.by_ref() {
                    if previous == '*' && next == '/' {
                        break;
                    }
                    previous = next;
                }
            }
            ';' => {
                if code {
                    statements.push(sql[start..index].trim().to_owned());
                }
                (start, code) = (index + 1, false);
            }
            c if !c.is_whitespace() => code = true,
            _ => {}
        }
    }
    if code {
        statements.push(sql[start..].trim().to_owned());
    }

    statements
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sql_of(step: &Step) -> &[String] {
        match step {
            Step::Sql(statements) => statements,
            Step::Rust(_) => panic!("a Rust step"),
        }
    }

    #[test]
    fn statements_split_at_semicolons_outside_quotes_and_comments() {
        let sql = "
            -- a comment; with a semicolon
            CREATE TABLE a (s String DEFAULT 'x;y', `we;ird` UInt8) ENGINE = Memory;
            /* a block; comment */
            INSERT INTO a (s) VALUES ('it\\'s;'), (\"q;\")
        ";

        assert_eq!(
            statements(sql),
            [
                "-- a comment; with a semicolon\n            CREATE TABLE a (s String DEFAULT 'x;y', `we;ird` UInt8) ENGINE = Memory",
                "/* a block; comment */\n            INSERT INTO a (s) VALUES ('it\\'s;'), (\"q;\")",
            ]
        );
    }

    #[test]
    fn statements_of_only_comments_are_left_out() {
        assert!(statements("-- nothing here;\n  /* or here */ ;\n").is_empty());
    }

    #[test]
    fn an_sql_migration_splits_into_up_and_down() {
        let migration = Migration::sql(
            "2026_12_08_120000_create_page_views_table",
            "-- migrate:up\nCREATE TABLE page_views {on_cluster} (id UInt64) ENGINE = MergeTree ORDER BY id;\n\n\
             -- migrate:down\nDROP TABLE page_views {on_cluster} SYNC;\n",
        );

        assert_eq!(
            sql_of(&migration.up),
            ["CREATE TABLE page_views {on_cluster} (id UInt64) ENGINE = MergeTree ORDER BY id"]
        );
        assert_eq!(
            sql_of(migration.down.as_ref().unwrap()),
            ["DROP TABLE page_views {on_cluster} SYNC"]
        );
    }

    #[test]
    fn an_sql_migration_without_markers_has_no_down() {
        let migration = Migration::sql("2026_12_08_120000_seed", "SELECT 1;\nSELECT 2");

        assert_eq!(sql_of(&migration.up), ["SELECT 1", "SELECT 2"]);
        assert!(!migration.has_down());
    }

    #[test]
    fn an_sql_migration_is_named_after_its_file() {
        assert_eq!(
            __file_stem("database/clickhouse/2026_12_08_120000_create_page_views_table.sql"),
            "2026_12_08_120000_create_page_views_table"
        );
    }
}
