use std::collections::BTreeMap;
use std::fmt;
use std::fs::File;
use std::str::FromStr;
use std::sync::Arc;

use laravel::config::{Env, Section};

/// The application's ClickHouse connections, by name.
///
/// The `default` connection reads `CLICKHOUSE_URL`, `CLICKHOUSE_USER`, `CLICKHOUSE_PASSWORD`,
/// `CLICKHOUSE_DATABASE`, `CLICKHOUSE_COMPRESSION` and `CLICKHOUSE_CLUSTER`. Add more connections,
/// or settings, in `with_config`:
///
/// ```no_run
/// use laravel_clickhouse::{ClickHouseConfig, ConnectionConfig};
///
/// laravel::Application::configure().with_config(|config, env| {
///     let clickhouse = config.section_mut::<ClickHouseConfig>();
///     clickhouse.add_connection(
///         "analytics",
///         ConnectionConfig {
///             url: env.get("ANALYTICS_CLICKHOUSE_URL").unwrap_or_default(),
///             database: "analytics".into(),
///             ..clickhouse.connections["default"].clone()
///         }
///         .setting("max_execution_time", "60"),
///     );
/// });
/// ```
#[derive(Debug, Clone, Section)]
pub struct ClickHouseConfig {
    /// The connection that queries, models and the commands use unless they name another.
    #[env("CLICKHOUSE_CONNECTION", default = "default")]
    pub default: String,
    /// The connections by name. `default` is read from the `CLICKHOUSE_*` variables.
    #[env(with = connections)]
    pub connections: BTreeMap<String, ConnectionConfig>,
    /// The test database that [`refresh_clickhouse`](crate::RefreshClickHouse) borrowed, held
    /// locked for as long as the application's configuration lives.
    pub(crate) lease: Option<Arc<File>>,
}

impl ClickHouseConfig {
    /// Adds a connection, or replaces the one with the same name.
    pub fn add_connection(
        &mut self,
        name: impl Into<String>,
        connection: ConnectionConfig,
    ) -> &mut Self {
        self.connections.insert(name.into(), connection);
        self
    }
}

/// One ClickHouse server, database and user.
#[derive(Clone)]
pub struct ConnectionConfig {
    /// The server's HTTP interface, such as `http://localhost:8123`, or `https://` for TLS.
    pub url: String,
    /// The user, or `None` for the server's `default` user.
    pub user: Option<String>,
    /// The user's password, kept out of `Debug` output.
    pub password: Option<String>,
    /// The database that queries run in.
    pub database: String,
    /// How inserts are compressed, and how results are asked for.
    pub compression: Compression,
    /// The cluster that migrations run `ON CLUSTER`, or `None` for a single server.
    pub cluster: Option<String>,
    /// ClickHouse settings sent with every query, such as `max_execution_time`.
    pub settings: BTreeMap<String, String>,
}

impl ConnectionConfig {
    /// Adds a ClickHouse setting that every query on the connection sends.
    #[must_use]
    pub fn setting(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.settings.insert(name.into(), value.into());
        self
    }

    pub(crate) fn client(&self) -> clickhouse::Client {
        let mut client = clickhouse::Client::default()
            .with_url(&self.url)
            .with_database(&self.database)
            .with_compression(self.compression.into())
            .with_product_info(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
        if let Some(user) = &self.user {
            client = client.with_user(user);
        }
        if let Some(password) = &self.password {
            client = client.with_password(password);
        }
        for (name, value) in &self.settings {
            client = client.with_setting(name, value);
        }

        client
    }
}

/// A server on this machine, in its `default` database, without compression settings changed.
impl Default for ConnectionConfig {
    fn default() -> Self {
        Self {
            url: "http://localhost:8123".to_owned(),
            user: None,
            password: None,
            database: "default".to_owned(),
            compression: Compression::default(),
            cluster: None,
            settings: BTreeMap::new(),
        }
    }
}

impl fmt::Debug for ConnectionConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectionConfig")
            .field("url", &self.url)
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| "[redacted]"))
            .field("database", &self.database)
            .field("compression", &self.compression)
            .field("cluster", &self.cluster)
            .field("settings", &self.settings)
            .finish()
    }
}

/// How a connection compresses what it sends and asks for, read from `CLICKHOUSE_COMPRESSION`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Compression {
    /// LZ4, ClickHouse's own block compression.
    #[default]
    Lz4,
    /// None, for a server or proxy that can't take compressed data.
    None,
}

/// Parses `lz4` or `none`, in any letter case.
impl FromStr for Compression {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "lz4" => Ok(Self::Lz4),
            "none" => Ok(Self::None),
            _ => Err(format!("`{value}` isn't one of: lz4, none")),
        }
    }
}

impl From<Compression> for clickhouse::Compression {
    fn from(compression: Compression) -> Self {
        match compression {
            Compression::Lz4 => Self::Lz4,
            Compression::None => Self::None,
        }
    }
}

fn connections(env: &Env) -> Option<BTreeMap<String, ConnectionConfig>> {
    let defaults = ConnectionConfig::default();
    let connection = ConnectionConfig {
        url: env.get("CLICKHOUSE_URL").unwrap_or(defaults.url),
        user: env.get("CLICKHOUSE_USER"),
        password: env.get("CLICKHOUSE_PASSWORD"),
        database: env.get("CLICKHOUSE_DATABASE").unwrap_or(defaults.database),
        compression: env.get("CLICKHOUSE_COMPRESSION").unwrap_or_default(),
        cluster: env.get("CLICKHOUSE_CLUSTER"),
        settings: defaults.settings,
    };

    Some(BTreeMap::from([("default".to_owned(), connection)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(variables: &[(&str, &str)]) -> ClickHouseConfig {
        ClickHouseConfig::from_env(&Env::from_iter(variables.iter().copied()))
    }

    #[test]
    fn the_default_connection_comes_from_the_environment() {
        let config = read(&[
            ("CLICKHOUSE_URL", "https://clickhouse.internal:8443"),
            ("CLICKHOUSE_USER", "laravel"),
            ("CLICKHOUSE_PASSWORD", "secret"),
            ("CLICKHOUSE_DATABASE", "analytics"),
            ("CLICKHOUSE_COMPRESSION", "NONE"),
            ("CLICKHOUSE_CLUSTER", "events"),
        ]);

        assert_eq!(config.default, "default");
        let connection = &config.connections["default"];
        assert_eq!(connection.url, "https://clickhouse.internal:8443");
        assert_eq!(connection.user.as_deref(), Some("laravel"));
        assert_eq!(connection.password.as_deref(), Some("secret"));
        assert_eq!(connection.database, "analytics");
        assert_eq!(connection.compression, Compression::None);
        assert_eq!(connection.cluster.as_deref(), Some("events"));
    }

    #[test]
    fn without_variables_the_default_connection_is_a_local_server() {
        let config = read(&[]);
        let connection = &config.connections["default"];

        assert_eq!(connection.url, "http://localhost:8123");
        assert_eq!(connection.user, None);
        assert_eq!(connection.database, "default");
        assert_eq!(connection.compression, Compression::Lz4);
        assert_eq!(connection.cluster, None);
    }

    #[test]
    fn clickhouse_connection_names_the_default() {
        assert_eq!(
            read(&[("CLICKHOUSE_CONNECTION", "analytics")]).default,
            "analytics"
        );
    }

    #[test]
    fn named_connections_keep_their_own_settings() {
        let mut config = read(&[]);
        config.add_connection(
            "analytics",
            ConnectionConfig {
                database: "analytics".into(),
                ..ConnectionConfig::default()
            }
            .setting("max_execution_time", "60"),
        );

        assert_eq!(config.connections["analytics"].database, "analytics");
        assert_eq!(
            config.connections["analytics"].settings["max_execution_time"],
            "60"
        );
        assert!(config.connections["default"].settings.is_empty());
    }

    #[test]
    fn an_unknown_compression_is_reported_and_keeps_lz4() {
        let env = Env::from_iter([("CLICKHOUSE_COMPRESSION", "gzip")]);
        let config = ClickHouseConfig::from_env(&env);

        assert_eq!(config.connections["default"].compression, Compression::Lz4);
        let problems = env.validate().unwrap_err().to_string();
        assert!(problems.contains("isn't one of: lz4, none"), "{problems}");
    }

    #[test]
    fn the_password_stays_out_of_debug_output() {
        let config = read(&[("CLICKHOUSE_PASSWORD", "secret")]);

        assert!(!format!("{config:?}").contains("secret"));
        assert!(format!("{config:?}").contains("[redacted]"));
    }
}
