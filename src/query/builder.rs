use std::marker::PhantomData;

use clickhouse::sql::Bind;
use clickhouse::{RowOwned, RowRead};
use serde::Serialize;

use crate::connection::Connection;
use crate::model::Model;
use crate::query::Query;

/// The comparisons [`Builder::where_`] takes.
const OPERATORS: [&str; 11] = [
    "=",
    "!=",
    "<>",
    "<",
    "<=",
    ">",
    ">=",
    "LIKE",
    "NOT LIKE",
    "ILIKE",
    "NOT ILIKE",
];

/// A value bound to the statement's next `?`.
type Binding = Box<dyn FnOnce(Query) -> Query + Send>;

/// A select on one table: `SELECT .. FROM .. [FINAL] [SAMPLE ..] [WHERE ..] [GROUP BY ..]
/// [ORDER BY ..] [LIMIT ..]`.
///
/// Start one with [`table`](crate::table), [`Connection::table`], or a [`Model`]'s
/// [`query`](Model::query). Values are bound, never written into the SQL. Table names, columns
/// and expressions are SQL, as in `count() AS hits` or `toDate(viewed_at)`, so never build them
/// from user input.
///
/// A conditional clause is a [`scope`](Self::scope), and anything the builder doesn't cover is a
/// raw [`Connection::query`].
#[must_use]
pub struct Builder<M = ()> {
    connection: Source,
    table: String,
    columns: Vec<String>,
    is_final: bool,
    sample: Option<f64>,
    conditions: Vec<String>,
    bindings: Vec<Binding>,
    groups: Vec<String>,
    orders: Vec<String>,
    limit: Option<u64>,
    model: PhantomData<fn() -> M>,
}

/// The connection a query runs on: one in hand, or one looked up by name when it runs.
enum Source {
    Connection(Box<Connection>),
    Named(Option<&'static str>),
}

impl Builder {
    pub(crate) fn on(connection: Connection, table: &str) -> Self {
        Self::new(Source::Connection(Box::new(connection)), table)
    }

    pub(crate) fn named(connection: Option<&'static str>, table: &str) -> Self {
        Self::new(Source::Named(connection), table)
    }

    /// Selects these columns or expressions, such as `["path", "count() AS hits"]`, instead of
    /// the row type's fields.
    pub fn select<S: Into<String>>(mut self, columns: impl IntoIterator<Item = S>) -> Self {
        self.columns.extend(columns.into_iter().map(Into::into));
        self
    }

    /// Groups the rows by these columns or expressions.
    pub fn group_by<S: Into<String>>(mut self, columns: impl IntoIterator<Item = S>) -> Self {
        self.groups.extend(columns.into_iter().map(Into::into));
        self
    }

    /// Every row, as `T`. Without [`select`](Self::select), the query selects `T`'s fields.
    ///
    /// # Errors
    ///
    /// Fails when the connection isn't configured, the server rejects the query, or a row doesn't
    /// match `T`.
    pub async fn get<T: RowOwned + RowRead>(self) -> laravel::Result<Vec<T>> {
        self.rows().await
    }

    /// The first row, or `None`.
    ///
    /// # Errors
    ///
    /// Fails as [`get`](Self::get) does.
    pub async fn first<T: RowOwned + RowRead>(self) -> laravel::Result<Option<T>> {
        self.first_row().await
    }
}

impl<M: Model> Builder<M> {
    pub(crate) fn model() -> Self {
        Self::new(Source::Named(M::CONNECTION), M::TABLE)
    }

    /// Every model the query matches.
    ///
    /// # Errors
    ///
    /// Fails when the model's connection isn't configured, the server rejects the query, or a row
    /// doesn't match the model.
    pub async fn get(self) -> laravel::Result<Vec<M>> {
        self.rows().await
    }

    /// The first model the query matches, or `None`.
    ///
    /// # Errors
    ///
    /// Fails as [`get`](Self::get) does.
    pub async fn first(self) -> laravel::Result<Option<M>> {
        self.first_row().await
    }
}

impl<M> Builder<M> {
    fn new(connection: Source, table: &str) -> Self {
        Self {
            connection,
            table: table.to_owned(),
            columns: Vec::new(),
            is_final: false,
            sample: None,
            conditions: Vec::new(),
            bindings: Vec::new(),
            groups: Vec::new(),
            orders: Vec::new(),
            limit: None,
            model: PhantomData,
        }
    }

    /// Keeps the rows where `column` compares to `value`. `where` is a Rust keyword, hence the
    /// underscore.
    ///
    /// The operator is one of `=`, `!=`, `<>`, `<`, `<=`, `>`, `>=`, `LIKE`, `NOT LIKE`, `ILIKE` and
    /// `NOT ILIKE`, in any letter case. Conditions join with `AND`.
    ///
    /// # Panics
    ///
    /// Panics when the operator isn't one of those.
    #[track_caller]
    pub fn where_(
        mut self,
        column: &str,
        operator: &str,
        value: impl Bind + Send + 'static,
    ) -> Self {
        let operator = operator.trim().to_ascii_uppercase();
        assert!(
            OPERATORS.contains(&operator.as_str()),
            "`{operator}` isn't one of the operators `where_` takes: {}",
            OPERATORS.join(", ")
        );
        self.conditions.push(format!("{column} {operator} ?"));
        self.bindings.push(Box::new(move |query| query.bind(value)));
        self
    }

    /// Keeps the rows where `column` is one of `values`, bound as one array. An empty list keeps
    /// no rows.
    pub fn where_in<V: Serialize + Send + 'static>(
        mut self,
        column: &str,
        values: impl IntoIterator<Item = V>,
    ) -> Self {
        let values: Vec<V> = values.into_iter().collect();
        self.conditions.push(format!("{column} IN ?"));
        self.bindings
            .push(Box::new(move |query| query.bind(values)));
        self
    }

    /// Sorts by `column`, ascending. Call it again to sort by more columns.
    pub fn order_by(mut self, column: &str) -> Self {
        self.orders.push(column.to_owned());
        self
    }

    /// Sorts by `column`, descending.
    pub fn order_by_desc(mut self, column: &str) -> Self {
        self.orders.push(format!("{column} DESC"));
        self
    }

    /// Returns at most `rows` rows.
    pub fn limit(mut self, rows: u64) -> Self {
        self.limit = Some(rows);
        self
    }

    /// Reads the table `FINAL`, merging the rows a `ReplacingMergeTree` or a `CollapsingMergeTree`
    /// hasn't merged yet. `final` is a Rust keyword, hence the underscore.
    pub fn final_(mut self) -> Self {
        self.is_final = true;
        self
    }

    /// Reads a `SAMPLE` of the table: a share of its rows, such as `0.1`, or about that many rows
    /// when it's above 1. The table needs a `SAMPLE BY` key.
    pub fn sample(mut self, sample: f64) -> Self {
        self.sample = Some(sample);
        self
    }

    /// Applies a scope, a function that adds clauses:
    ///
    /// ```no_run
    /// use laravel_clickhouse::Builder;
    ///
    /// fn on_site(site_id: u32) -> impl FnOnce(Builder) -> Builder {
    ///     move |query| query.where_("site_id", "=", site_id)
    /// }
    ///
    /// let query = laravel_clickhouse::table("page_views").scope(on_site(42));
    /// ```
    pub fn scope(self, scope: impl FnOnce(Self) -> Self) -> Self {
        scope(self)
    }

    /// The number of rows the query matches. Aggregates leave out the select, grouping, order and
    /// limit.
    ///
    /// # Errors
    ///
    /// Fails when the connection isn't configured or the server rejects the query.
    pub async fn count(self) -> laravel::Result<u64> {
        self.aggregate("count()").await
    }

    /// The sum of `column`, or `None` when no row matches. ClickHouse sums integers into a
    /// `UInt64` or `Int64` and floats into a `Float64`, so `T` is `u64`, `i64` or `f64`.
    ///
    /// # Errors
    ///
    /// Fails as [`count`](Self::count) does, or when `T` isn't the sum's type.
    pub async fn sum<T>(self, column: &str) -> laravel::Result<Option<T>>
    where
        Option<T>: RowOwned + RowRead,
    {
        self.aggregate(&format!("sumOrNull({column})")).await
    }

    /// The average of `column`, or `None` when no row matches.
    ///
    /// # Errors
    ///
    /// Fails as [`count`](Self::count) does.
    pub async fn avg(self, column: &str) -> laravel::Result<Option<f64>> {
        self.aggregate(&format!("avgOrNull({column})")).await
    }

    /// The smallest value of `column`, of the column's type, or `None` when no row matches.
    ///
    /// # Errors
    ///
    /// Fails as [`count`](Self::count) does, or when `T` isn't the column's type.
    pub async fn min<T>(self, column: &str) -> laravel::Result<Option<T>>
    where
        Option<T>: RowOwned + RowRead,
    {
        self.aggregate(&format!("minOrNull({column})")).await
    }

    /// The largest value of `column`, or `None` when no row matches.
    ///
    /// # Errors
    ///
    /// Fails as [`min`](Self::min) does.
    pub async fn max<T>(self, column: &str) -> laravel::Result<Option<T>>
    where
        Option<T>: RowOwned + RowRead,
    {
        self.aggregate(&format!("maxOrNull({column})")).await
    }

    /// The SQL the query sends, with `?` where each value is bound. Without a
    /// [`select`](Builder::select), `?fields` stands for the row type's fields.
    pub fn to_sql(&self) -> String {
        let columns = if self.columns.is_empty() {
            "?fields".to_owned()
        } else {
            self.columns.join(", ")
        };
        let mut sql = format!("SELECT {columns} {}", self.from());
        if !self.groups.is_empty() {
            sql = format!("{sql} GROUP BY {}", self.groups.join(", "));
        }
        if !self.orders.is_empty() {
            sql = format!("{sql} ORDER BY {}", self.orders.join(", "));
        }
        if let Some(limit) = self.limit {
            sql = format!("{sql} LIMIT {limit}");
        }

        sql
    }

    /// `FROM` and what narrows it, which every statement the builder sends shares.
    fn from(&self) -> String {
        let mut from = format!("FROM {}", self.table);
        if self.is_final {
            from.push_str(" FINAL");
        }
        if let Some(sample) = self.sample {
            from = format!("{from} SAMPLE {sample}");
        }
        if !self.conditions.is_empty() {
            from = format!("{from} WHERE {}", self.conditions.join(" AND "));
        }

        from
    }

    async fn rows<T: RowOwned + RowRead>(self) -> laravel::Result<Vec<T>> {
        let sql = self.to_sql();
        self.query(sql).await?.fetch_all().await
    }

    async fn first_row<T: RowOwned + RowRead>(self) -> laravel::Result<Option<T>> {
        let builder = self.limit(1);
        let sql = builder.to_sql();
        builder.query(sql).await?.fetch_optional().await
    }

    async fn aggregate<T: RowOwned + RowRead>(self, expression: &str) -> laravel::Result<T> {
        let sql = format!("SELECT {expression} {}", self.from());
        self.query(sql).await?.fetch_one().await
    }

    /// The statement on the query's connection, with every value bound.
    async fn query(self, sql: String) -> laravel::Result<Query> {
        let connection = match self.connection {
            Source::Connection(connection) => *connection,
            Source::Named(Some(name)) => crate::connection(name).await?,
            Source::Named(None) => crate::default_connection().await?,
        };
        let query = connection.query(&sql).on_table(&self.table);

        Ok(self
            .bindings
            .into_iter()
            .fold(query, |query, bind| bind(query)))
    }
}

#[cfg(test)]
mod tests {
    use crate::config::ConnectionConfig;

    use super::*;

    fn events() -> Builder {
        Connection::new("default", &ConnectionConfig::default()).table("events")
    }

    /// The SQL with each value written in, as the `clickhouse` crate escapes it.
    async fn bound(builder: Builder) -> String {
        let sql = builder.to_sql();
        builder.query(sql).await.unwrap().sql_with_values()
    }

    #[test]
    fn a_bare_table_selects_the_row_types_fields() {
        assert_eq!(events().to_sql(), "SELECT ?fields FROM events");
    }

    #[test]
    fn each_clause_goes_where_clickhouse_expects_it() {
        let sql = events()
            .select(["path", "count() AS hits"])
            .final_()
            .sample(0.1)
            .where_("site_id", "=", 42)
            .where_in("event", ["click", "view"])
            .group_by(["path"])
            .order_by_desc("hits")
            .order_by("path")
            .limit(10)
            .to_sql();

        assert_eq!(
            sql,
            "SELECT path, count() AS hits FROM events FINAL SAMPLE 0.1 \
             WHERE site_id = ? AND event IN ? GROUP BY path ORDER BY hits DESC, path LIMIT 10"
        );
    }

    #[laravel::test]
    async fn values_are_bound_and_escaped_in_order() {
        let sql = bound(
            events()
                .where_("path", "like", "/it's%")
                .where_in("site_id", [1, 2])
                .where_("ts", ">=", "2026-12-01"),
        )
        .await;

        assert_eq!(
            sql,
            r"SELECT ?fields FROM events WHERE path LIKE '/it\'s%' AND site_id IN [1,2] AND ts >= '2026-12-01'"
        );
    }

    #[laravel::test]
    async fn a_question_mark_in_a_value_stays_a_value() {
        let sql = bound(events().where_("path", "=", "/search?q=1' OR 1=1 --")).await;

        assert_eq!(
            sql,
            r"SELECT ?fields FROM events WHERE path = '/search?q=1\' OR 1=1 --'"
        );
    }

    #[test]
    fn scopes_add_their_clauses() {
        let popular = |query: Builder| query.where_("hits", ">", 100).order_by_desc("hits");

        assert_eq!(
            events().scope(popular).to_sql(),
            "SELECT ?fields FROM events WHERE hits > ? ORDER BY hits DESC"
        );
    }

    #[test]
    #[should_panic(expected = "isn't one of the operators `where_` takes")]
    fn an_operator_outside_the_list_panics() {
        let _ = events().where_("site_id", "= 1 OR 1 =", 1);
    }
}
