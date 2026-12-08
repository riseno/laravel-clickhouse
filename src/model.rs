use std::slice;

use clickhouse::sql::Bind;
use clickhouse::{RowOwned, RowRead, RowWrite};

use crate::builder::Builder;
use crate::connection::Connection;
use crate::inserter::Inserter;

/// A ClickHouse table as a model, in the style of Laravel's: queries return typed rows, and
/// inserts take them.
///
/// A model is a `clickhouse::Row` that derives `Serialize` and `Deserialize`, with a field for
/// each column, and names its table:
///
/// ```no_run
/// use laravel_clickhouse::Model;
///
/// #[derive(Debug, clickhouse::Row, serde::Serialize, serde::Deserialize)]
/// pub struct PageView {
///     pub id: u64,
///     pub site_id: u32,
///     pub path: String,
///     pub duration_ms: u32,
/// }
///
/// impl Model for PageView {
///     const TABLE: &'static str = "page_views";
/// }
///
/// impl PageView {
///     /// A scope.
///     pub fn on_site(site_id: u32) -> impl FnOnce(laravel_clickhouse::Builder<Self>) -> laravel_clickhouse::Builder<Self> {
///         move |query| query.where_("site_id", "=", site_id)
///     }
/// }
///
/// # async fn example() -> laravel::Result<()> {
/// let slowest: Vec<PageView> = PageView::query()
///     .scope(PageView::on_site(42))
///     .where_in("path", ["/", "/pricing"])
///     .order_by_desc("duration_ms")
///     .limit(10)
///     .get()
///     .await?;
///
/// let average: Option<f64> = PageView::query().avg("duration_ms").await?;
/// let view: Option<PageView> = PageView::find(7).await?;
/// # Ok(()) }
/// ```
///
/// ClickHouse appends rows in batches and merges them in the background, so a model has no
/// `save`, `update` or `delete` of one row, no relationships, and no transactions. Write rows with
/// [`insert`](Self::insert) or an [`inserter`](Self::inserter), and read the latest version of a
/// `ReplacingMergeTree` row with [`final_`](Builder::final_).
pub trait Model: RowOwned + RowRead + RowWrite + Send + Sync {
    /// The model's table.
    const TABLE: &'static str;

    /// The model's connection, or `None` for the default one.
    const CONNECTION: Option<&'static str> = None;

    /// The column [`find`](Self::find) looks a row up by. ClickHouse doesn't enforce that it's
    /// unique.
    const KEY: &'static str = "id";

    /// A query on the model's table, which returns models.
    fn query() -> Builder<Self> {
        Builder::model()
    }

    /// Every row of the table.
    ///
    /// # Errors
    ///
    /// Fails as [`Builder::get`] does.
    fn all() -> impl Future<Output = laravel::Result<Vec<Self>>> + Send {
        Self::query().get()
    }

    /// The first row whose [`KEY`](Self::KEY) is `key`, or `None`.
    ///
    /// # Errors
    ///
    /// Fails as [`Builder::first`] does.
    fn find(
        key: impl Bind + Send + 'static,
    ) -> impl Future<Output = laravel::Result<Option<Self>>> + Send {
        Self::query().where_(Self::KEY, "=", key).first()
    }

    /// Inserts `rows` in one `INSERT`.
    ///
    /// # Errors
    ///
    /// Fails as [`Connection::insert`] does.
    fn insert(rows: &[Self]) -> impl Future<Output = laravel::Result<()>> + Send {
        async move { Self::connection().await?.insert(Self::TABLE, rows).await }
    }

    /// Inserts one row. ClickHouse makes a part on disk for each `INSERT`, so insert many rows at
    /// once, or stream them through an [`inserter`](Self::inserter), where you can.
    ///
    /// # Errors
    ///
    /// Fails as [`Connection::insert`] does.
    fn create(row: &Self) -> impl Future<Output = laravel::Result<()>> + Send {
        Self::insert(slice::from_ref(row))
    }

    /// A buffered inserter for a stream of rows, as [`Connection::inserter`] makes.
    ///
    /// # Errors
    ///
    /// Fails when the model's connection isn't configured.
    fn inserter() -> impl Future<Output = laravel::Result<Inserter<Self>>> + Send {
        async { Ok(Self::connection().await?.inserter(Self::TABLE)) }
    }

    /// The model's connection.
    ///
    /// # Errors
    ///
    /// Fails when it isn't configured.
    fn connection() -> impl Future<Output = laravel::Result<Connection>> + Send {
        async {
            match Self::CONNECTION {
                Some(name) => crate::connection(name).await,
                None => crate::default_connection().await,
            }
        }
    }
}
