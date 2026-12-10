mod builder;
mod inserter;

use std::sync::Arc;

use clickhouse::query::RowCursor;
use clickhouse::sql::Bind;
use clickhouse::{Row, RowOwned, RowRead};
use serde::Serialize;
use tracing::field::Empty;
use tracing::{Instrument, Span};

pub use self::builder::Builder;
pub use self::inserter::Inserter;

/// One SQL statement, with its values bound, run on a [`Connection`](crate::Connection).
///
/// [`Connection::query`](crate::Connection::query) binds each value to the next `?`, escaped by
/// the `clickhouse` crate, and [`Connection::query_raw`](crate::Connection::query_raw) sends the
/// SQL as written, with server-side parameters such as `{site:UInt32}`:
///
/// ```no_run
/// # async fn example(clickhouse: laravel_clickhouse::Connection) -> laravel::Result<()> {
/// let views: u64 = clickhouse
///     .query("SELECT count() FROM page_views WHERE site_id = ? AND path = ?")
///     .bind(42)
///     .bind("/pricing")
///     .fetch_one()
///     .await?;
///
/// let paths: Vec<String> = clickhouse
///     .query_raw("SELECT DISTINCT path FROM page_views WHERE site_id = {site:UInt32}")
///     .param("site", 42)
///     .fetch_all()
///     .await?;
/// # Ok(()) }
/// ```
///
/// Each statement runs in a `db_query` span that holds its SQL as written, with `?` and
/// `{name:Type}` where the values go, and never the values.
#[must_use]
pub struct Query {
    inner: clickhouse::query::Query,
    sql: String,
    table: Option<String>,
    connection: Arc<str>,
    database: Arc<str>,
}

impl Query {
    pub(crate) fn new(
        inner: clickhouse::query::Query,
        sql: &str,
        connection: Arc<str>,
        database: Arc<str>,
    ) -> Self {
        Self {
            inner,
            sql: sql.to_owned(),
            table: None,
            connection,
            database,
        }
    }

    /// Names the table the span is named after, as in `SELECT page_views`.
    pub(crate) fn on_table(mut self, table: &str) -> Self {
        self.table = Some(table.to_owned());
        self
    }

    /// Binds `value`, anything `Serialize` or a `clickhouse::sql::Identifier`, to the next `?`.
    ///
    /// A `Vec` or slice binds as an array, so `path IN ?` matches any of its items. Use `??` for a
    /// literal `?`.
    #[track_caller]
    pub fn bind(mut self, value: impl Bind) -> Self {
        self.inner = self.inner.bind(value);
        self
    }

    /// Sets the server-side parameter that `{name:Type}` reads.
    pub fn param(mut self, name: &str, value: impl Serialize) -> Self {
        self.inner = self.inner.param(name, value);
        self
    }

    /// Sends a ClickHouse setting, such as `max_execution_time`, with this query only.
    pub fn with_setting(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.inner = self.inner.with_setting(name, value);
        self
    }

    /// Runs a statement that returns no rows, such as DDL.
    ///
    /// # Errors
    ///
    /// Fails when a value can't be bound, the server can't be reached, or it rejects the query.
    pub async fn execute(self) -> laravel::Result<()> {
        let span = self.span();
        traced(span, self.inner.execute()).await
    }

    /// Every row, as `T`: a `clickhouse::Row` struct, a tuple, or a single value such as `u64`.
    ///
    /// # Errors
    ///
    /// Fails as [`execute`](Self::execute) does, or when a row doesn't match `T`.
    pub async fn fetch_all<T: RowOwned + RowRead>(self) -> laravel::Result<Vec<T>> {
        let span = self.span();
        traced(span, self.inner.fetch_all()).await
    }

    /// The first row.
    ///
    /// # Errors
    ///
    /// Fails as [`fetch_all`](Self::fetch_all) does, or with `clickhouse::error::Error::RowNotFound`
    /// when there's no row.
    pub async fn fetch_one<T: RowOwned + RowRead>(self) -> laravel::Result<T> {
        let span = self.span();
        traced(span, self.inner.fetch_one()).await
    }

    /// The first row, or `None` when there's none.
    ///
    /// # Errors
    ///
    /// Fails as [`fetch_all`](Self::fetch_all) does.
    pub async fn fetch_optional<T: RowOwned + RowRead>(self) -> laravel::Result<Option<T>> {
        let span = self.span();
        traced(span, self.inner.fetch_optional()).await
    }

    /// A cursor that reads the rows as the server streams them, for results too large to collect.
    ///
    /// The span stays open until the cursor is dropped.
    ///
    /// # Errors
    ///
    /// Fails when a value couldn't be bound. Server errors come from the cursor's `next`.
    pub fn fetch<T: Row>(self) -> laravel::Result<RowCursor<T>> {
        let span = self.span();
        let cursor = span.in_scope(|| self.inner.fetch());
        if let Err(error) = &cursor {
            failed(&span, error);
        }

        Ok(cursor?)
    }

    fn span(&self) -> Span {
        span(
            &self.connection,
            &self.database,
            &self.sql,
            self.table.as_deref(),
        )
    }

    /// The SQL with the bound values written in, as the server gets it.
    #[cfg(test)]
    pub(crate) fn sql_with_values(&self) -> String {
        self.inner.sql_display().to_string()
    }
}

/// The span of one statement, named like Laravel's own query spans, as in `SELECT page_views`.
///
/// It has the SQL as written and never a bound value, as laravel-sentry's query breadcrumbs have.
pub(crate) fn span(connection: &str, database: &str, sql: &str, table: Option<&str>) -> Span {
    let operation = operation(sql);
    let span = tracing::debug_span!(
        target: "laravel_clickhouse",
        "db_query",
        otel.name = Empty,
        otel.kind = "client",
        otel.status_code = Empty,
        error.type = Empty,
        db.system.name = "clickhouse",
        db.namespace = database,
        db.operation.name = operation.as_str(),
        db.collection.name = table,
        db.query.text = sql,
        clickhouse.connection = connection,
    );
    if !span.is_disabled() {
        let name = match table {
            Some(table) => format!("{operation} {table}"),
            None => operation,
        };
        span.record("otel.name", name.as_str());
    }

    span
}

/// The statement's first keyword, such as `SELECT`, after any `--` comment lines.
fn operation(sql: &str) -> String {
    sql.lines()
        .filter(|line| !line.trim_start().starts_with("--"))
        .flat_map(str::split_whitespace)
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase()
}

/// Runs `future` in `span`, and marks the span failed when it fails.
pub(crate) async fn traced<T>(
    span: Span,
    future: impl Future<Output = clickhouse::error::Result<T>>,
) -> laravel::Result<T> {
    let result = future.instrument(span.clone()).await;
    if let Err(error) = &result {
        failed(&span, error);
    }

    Ok(result?)
}

/// Marks `span` failed with the error's ClickHouse code, such as `60`, and never its message,
/// which can quote a value.
pub(crate) fn failed(span: &Span, error: &clickhouse::error::Error) {
    use clickhouse::error::Error;

    let kind = match error {
        Error::BadResponse(message) => message
            .strip_prefix("Code: ")
            .map(|rest| {
                rest.split(|c: char| !c.is_ascii_digit())
                    .next()
                    .unwrap_or_default()
            })
            .filter(|code| !code.is_empty())
            .unwrap_or("_OTHER"),
        Error::Network(_) => "network",
        Error::TimedOut => "timeout",
        _ => "_OTHER",
    };
    span.record("otel.status_code", "ERROR");
    span.record("error.type", kind);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_operation_is_the_first_keyword_after_comment_lines() {
        assert_eq!(operation("select 1"), "SELECT");
        assert_eq!(
            operation("-- the views table\n  -- more\nCREATE TABLE page_views (id UInt64)"),
            "CREATE"
        );
        assert_eq!(operation(""), "");
    }
}
