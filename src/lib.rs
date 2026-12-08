//! ClickHouse for Laravel Rust, on the official `clickhouse` client.
//!
//! [`ClickHouseServiceProvider`] registers [`ClickHouse`], the application's named connections,
//! which [`ClickHouseConfig`] reads from `CLICKHOUSE_URL`, `CLICKHOUSE_USER`,
//! `CLICKHOUSE_PASSWORD`, `CLICKHOUSE_DATABASE` and the rest. [`connection`] and
//! [`default_connection`] return a [`Connection`], which runs SQL with bound values as a
//! [`Query`], builds common selects with a [`Builder`], and inserts batches of typed rows or
//! streams them through an [`Inserter`]. A [`Model`] is a table whose queries return its rows.
//!
//! [`Migration`]s are Rust files that change tables with the [`schema`] builder, or SQL, which
//! [`migrations!`] registers by directory and `clickhouse:make:migration` writes. They run with
//! `clickhouse:migrate`, roll back with `clickhouse:migrate:rollback`, and are listed by
//! `clickhouse:migrate:status`, from a `migrations` table in ClickHouse, `ON CLUSTER` when a
//! cluster is configured. `clickhouse:ping` checks the server answers. [`RefreshClickHouse`]
//! gives each test a migrated database of its own. Every query is a `db_query` span with its SQL,
//! and never the values bound to it.

mod builder;
mod command;
mod config;
mod connection;
mod inserter;
mod manager;
mod migration;
mod migrator;
mod model;
mod provider;
mod query;
pub mod schema;
mod testing;

pub use builder::Builder;
pub use clickhouse;
pub use config::{ClickHouseConfig, Compression, ConnectionConfig};
pub use connection::Connection;
pub use inserter::Inserter;
pub use laravel_clickhouse_macros::migrations;
pub use manager::{ClickHouse, connection, default_connection, table};
#[doc(hidden)]
pub use migration::__file_stem;
pub use migration::Migration;
pub use model::Model;
pub use provider::ClickHouseServiceProvider;
pub use query::Query;
pub use testing::RefreshClickHouse;
