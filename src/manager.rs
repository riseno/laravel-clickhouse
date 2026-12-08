use std::collections::BTreeMap;

use crate::builder::Builder;
use crate::config::ClickHouseConfig;
use crate::connection::Connection;

/// The application's ClickHouse connections, from [`ClickHouseConfig`].
///
/// [`ClickHouseServiceProvider`](crate::ClickHouseServiceProvider) registers it as a singleton, so
/// a handler or command can take it as `Inject<ClickHouse>`:
///
/// ```no_run
/// use laravel::container::Inject;
/// use laravel_clickhouse::ClickHouse;
///
/// async fn visitors(clickhouse: Inject<ClickHouse>) -> laravel::Result<String> {
///     let visitors: u64 = clickhouse
///         .connection("analytics")?
///         .query("SELECT uniq(visitor_id) FROM page_views")
///         .fetch_one()
///         .await?;
///
///     Ok(visitors.to_string())
/// }
/// ```
#[derive(Debug)]
pub struct ClickHouse {
    default: String,
    connections: BTreeMap<String, Connection>,
}

impl ClickHouse {
    pub(crate) fn new(config: &ClickHouseConfig) -> Self {
        Self {
            default: config.default.clone(),
            connections: config
                .connections
                .iter()
                .map(|(name, connection)| (name.clone(), Connection::new(name, connection)))
                .collect(),
        }
    }

    /// The connection named `name`.
    ///
    /// # Errors
    ///
    /// Fails when no connection has that name.
    pub fn connection(&self, name: &str) -> laravel::Result<Connection> {
        self.connections.get(name).cloned().ok_or_else(|| {
            laravel::Error::msg(format!("ClickHouse connection `{name}` isn't configured"))
        })
    }

    /// The default connection, which `CLICKHOUSE_CONNECTION` names.
    ///
    /// # Errors
    ///
    /// Fails when no connection has the default's name.
    pub fn default_connection(&self) -> laravel::Result<Connection> {
        self.connection(&self.default)
    }
}

/// The application's connection named `name`, as [`ClickHouse::connection`] returns it.
///
/// ```no_run
/// # async fn example() -> laravel::Result<()> {
/// let analytics = laravel_clickhouse::connection("analytics").await?;
/// # Ok(()) }
/// ```
///
/// # Errors
///
/// Fails when no connection has that name, or
/// [`ClickHouseServiceProvider`](crate::ClickHouseServiceProvider) isn't registered.
///
/// # Panics
///
/// Panics outside the application, as [`laravel::resolve`] does.
pub async fn connection(name: &str) -> laravel::Result<Connection> {
    laravel::resolve::<ClickHouse>().await?.connection(name)
}

/// The application's default connection.
///
/// # Errors
///
/// Fails as [`connection`] does.
///
/// # Panics
///
/// Panics outside the application, as [`laravel::resolve`] does.
pub async fn default_connection() -> laravel::Result<Connection> {
    laravel::resolve::<ClickHouse>().await?.default_connection()
}

/// A select on `table` on the default connection, which is looked up when the query runs.
///
/// ```no_run
/// # async fn example() -> laravel::Result<()> {
/// #[derive(clickhouse::Row, serde::Deserialize)]
/// struct Hits {
///     path: String,
///     hits: u64,
/// }
///
/// let top: Vec<Hits> = laravel_clickhouse::table("page_views")
///     .select(["path", "count() AS hits"])
///     .where_("site_id", "=", 42)
///     .group_by(["path"])
///     .order_by_desc("hits")
///     .limit(10)
///     .get()
///     .await?;
/// # Ok(()) }
/// ```
pub fn table(table: &str) -> Builder {
    Builder::named(None, table)
}
