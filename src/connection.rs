use std::sync::Arc;

use clickhouse::{Client, Row, RowOwned, RowWrite};

use crate::builder::Builder;
use crate::config::ConnectionConfig;
use crate::inserter::Inserter;
use crate::query::{Query, span, traced};
use crate::schema::{Schema, literal};

/// A named ClickHouse connection, from [`ClickHouseConfig`](crate::ClickHouseConfig).
///
/// Clones share one HTTP connection pool.
#[derive(Debug, Clone)]
pub struct Connection {
    client: Client,
    name: Arc<str>,
    database: Arc<str>,
    cluster: Option<Arc<str>>,
}

impl Connection {
    pub(crate) fn new(name: &str, config: &ConnectionConfig) -> Self {
        Self {
            client: config.client(),
            name: name.into(),
            database: config.database.as_str().into(),
            cluster: config.cluster.as_deref().map(Into::into),
        }
    }

    /// The connection's name, such as `default`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The database its queries run in.
    pub fn database(&self) -> &str {
        &self.database
    }

    /// The cluster that migrations run `ON CLUSTER`, if one is configured.
    pub fn cluster(&self) -> Option<&str> {
        self.cluster.as_deref()
    }

    /// `ON CLUSTER 'name'` when a cluster is configured, and an empty string otherwise, for raw
    /// DDL. The [`schema`](Self::schema) builder adds it itself, and an SQL migration writes
    /// `{on_cluster}` instead.
    pub fn on_cluster(&self) -> String {
        self.cluster.as_deref().map_or_else(String::new, |cluster| {
            format!("ON CLUSTER {}", literal(cluster))
        })
    }

    /// The [schema builder](crate::schema), which creates, changes and drops this connection's
    /// tables, `ON CLUSTER` when a cluster is configured.
    pub const fn schema(&self) -> Schema<'_> {
        Schema::new(self)
    }

    /// The `clickhouse` crate's client, for what this crate doesn't wrap. Its queries have no
    /// `db_query` span.
    pub fn client(&self) -> &Client {
        &self.client
    }

    /// A query whose `?` placeholders take the values that [`Query::bind`] binds.
    pub fn query(&self, sql: &str) -> Query {
        self.new_query(self.client.query(sql), sql)
    }

    /// A query sent as written, whose `{name:Type}` parameters take the values that
    /// [`Query::param`] sets.
    pub fn query_raw(&self, sql: &str) -> Query {
        self.new_query(self.client.query_raw(sql), sql)
    }

    /// A select on `table`, built up with [`Builder`]'s methods.
    pub fn table(&self, table: &str) -> Builder {
        Builder::on(self.clone(), table)
    }

    /// Inserts `rows` into `table` in one `INSERT`.
    ///
    /// `T` is a `clickhouse::Row` that derives `Serialize`, with a field for each column it writes.
    ///
    /// # Errors
    ///
    /// Fails when `T` doesn't match the table, or the server rejects the rows. ClickHouse doesn't
    /// keep part of a failed `INSERT`.
    pub async fn insert<T: RowOwned + RowWrite>(
        &self,
        table: &str,
        rows: &[T],
    ) -> laravel::Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let span = self.span(&format!("INSERT INTO {table}"), table);

        traced(span, async {
            let mut insert = self.client.insert::<T>(table).await?;
            for row in rows {
                insert.write(row).await?;
            }
            insert.end().await
        })
        .await
    }

    /// A buffered inserter for a stream of rows, which sends an `INSERT` every 100,000 rows or
    /// every second, whichever comes first.
    pub fn inserter<T: Row>(&self, table: &str) -> Inserter<T> {
        Inserter::new(self, table)
    }

    /// The connection in another database, with the same server, user and settings.
    pub(crate) fn in_database(&self, database: &str) -> Self {
        Self {
            client: self.client.clone().with_database(database),
            database: database.into(),
            ..self.clone()
        }
    }

    pub(crate) fn span(&self, sql: &str, table: &str) -> tracing::Span {
        span(&self.name, &self.database, sql, Some(table))
    }

    fn new_query(&self, inner: clickhouse::query::Query, sql: &str) -> Query {
        Query::new(inner, sql, self.name.clone(), self.database.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_cluster_is_empty_without_a_cluster() {
        let connection = Connection::new("default", &ConnectionConfig::default());

        assert_eq!(connection.on_cluster(), "");
    }

    #[test]
    fn on_cluster_quotes_the_cluster() {
        let config = ConnectionConfig {
            cluster: Some("events".into()),
            ..ConnectionConfig::default()
        };
        assert_eq!(
            Connection::new("default", &config).on_cluster(),
            "ON CLUSTER 'events'"
        );

        let config = ConnectionConfig {
            cluster: Some("it's".into()),
            ..ConnectionConfig::default()
        };
        assert_eq!(
            Connection::new("default", &config).on_cluster(),
            r"ON CLUSTER 'it\'s'"
        );
    }
}
