use std::time::Duration;

use clickhouse::inserter::Quantities;
use clickhouse::{Row, RowWrite};
use tracing::Span;

use crate::connection::Connection;
use crate::query::traced;

/// Rows an `INSERT` takes at most, by default. ClickHouse suggests 10,000 to 100,000 a batch.
const MAX_ROWS: u64 = 100_000;

/// The longest an `INSERT` stays open, by default. ClickHouse suggests about one a second.
const PERIOD: Duration = Duration::from_secs(1);

/// Buffers a stream of rows into `INSERT`s, from [`Connection::inserter`].
///
/// [`write`](Self::write) adds a row and [`commit`](Self::commit) sends the `INSERT` once it holds
/// 100,000 rows or has been open for a second. Call `commit` after each write, or after each
/// batch you read, and [`end`](Self::end) when the stream ends:
///
/// ```no_run
/// # #[derive(clickhouse::Row, serde::Serialize)] struct PageView { path: String }
/// # async fn example(clickhouse: laravel_clickhouse::Connection, views: Vec<PageView>) -> laravel::Result<()> {
/// let mut inserter = clickhouse.inserter::<PageView>("page_views");
/// for view in &views {
///     inserter.write(view).await?;
///     inserter.commit().await?;
/// }
/// inserter.end().await?;
/// # Ok(()) }
/// ```
///
/// An inserter dropped without `end` aborts the `INSERT` it has open. Each `INSERT` is a `db_query`
/// span, from its first row until it's sent.
#[must_use]
pub struct Inserter<T> {
    inner: clickhouse::inserter::Inserter<T>,
    connection: Connection,
    table: String,
    /// The open `INSERT`'s span, or none before its first row.
    span: Span,
}

impl<T: Row> Inserter<T> {
    pub(crate) fn new(connection: &Connection, table: &str) -> Self {
        Self {
            inner: connection
                .client()
                .inserter(table)
                .with_max_rows(MAX_ROWS)
                .with_period(Some(PERIOD)),
            connection: connection.clone(),
            table: table.to_owned(),
            span: Span::none(),
        }
    }

    /// Sends an `INSERT` once it holds `rows` rows. The default is 100,000.
    pub fn with_max_rows(mut self, rows: u64) -> Self {
        self.inner = self.inner.with_max_rows(rows);
        self
    }

    /// Sends an `INSERT` once it holds `bytes` bytes, uncompressed. There's no limit by default.
    pub fn with_max_bytes(mut self, bytes: u64) -> Self {
        self.inner = self.inner.with_max_bytes(bytes);
        self
    }

    /// Sends an `INSERT` once it's been open for `period`, or never with `None`. The default is a
    /// second.
    pub fn with_period(mut self, period: Option<Duration>) -> Self {
        self.inner = self.inner.with_period(period);
        self
    }

    /// The rows and bytes written since the last `INSERT` was sent.
    pub fn pending(&self) -> &Quantities {
        self.inner.pending()
    }

    /// Adds a row to the open `INSERT`, opening one if there's none.
    ///
    /// # Errors
    ///
    /// Fails when the row doesn't match the table, or the `INSERT` can't be opened.
    pub async fn write(&mut self, row: &T::Value<'_>) -> laravel::Result<()>
    where
        T: RowWrite,
    {
        if self.inner.pending().rows == 0 {
            let sql = format!("INSERT INTO {}", self.table);
            self.span = self.connection.span(&sql, &self.table);
        }

        traced(self.span.clone(), self.inner.write(row)).await
    }

    /// Sends the open `INSERT` if it has reached its rows, bytes or period, and returns what it
    /// sent, or zero.
    ///
    /// # Errors
    ///
    /// Fails when the server rejects the `INSERT`.
    pub async fn commit(&mut self) -> laravel::Result<Quantities> {
        let sent = traced(self.span.clone(), self.inner.commit()).await?;
        Ok(self.sent(sent))
    }

    /// Sends the open `INSERT` now.
    ///
    /// # Errors
    ///
    /// Fails when the server rejects the `INSERT`.
    pub async fn force_commit(&mut self) -> laravel::Result<Quantities> {
        let sent = traced(self.span.clone(), self.inner.force_commit()).await?;
        Ok(self.sent(sent))
    }

    /// Sends the open `INSERT` and closes the inserter.
    ///
    /// # Errors
    ///
    /// Fails when the server rejects the `INSERT`.
    pub async fn end(self) -> laravel::Result<Quantities> {
        traced(self.span, self.inner.end()).await
    }

    /// Closes the span of an `INSERT` that was sent.
    fn sent(&mut self, sent: Quantities) -> Quantities {
        if sent.rows > 0 {
            self.span = Span::none();
        }

        sent
    }
}
