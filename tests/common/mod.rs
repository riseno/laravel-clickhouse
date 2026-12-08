//! A test application on the ClickHouse at `CLICKHOUSE_TEST_URL`, with a migrated database of
//! its own, and the rows the tests insert.

#![allow(dead_code, reason = "each test file uses some of these")]

use laravel::foundation::ApplicationBuilder;
use laravel::testing::prelude::*;
use laravel_clickhouse::{
    ClickHouseConfig, ClickHouseServiceProvider, ConnectionConfig, Migration, Model,
    RefreshClickHouse,
};
use serde::{Deserialize, Serialize};

/// Returns from the test unless `CLICKHOUSE_TEST_URL` names a ClickHouse to run it against.
#[macro_export]
macro_rules! require_clickhouse {
    () => {
        if common::server().is_none() {
            eprintln!("skipped: set CLICKHOUSE_TEST_URL to run it against ClickHouse");
            return;
        }
    };
}

/// The ClickHouse the integration tests run against, or `None` to skip them. CI must name one.
pub fn server() -> Option<String> {
    let url = std::env::var("CLICKHOUSE_TEST_URL").ok();
    assert!(
        url.is_some() || std::env::var_os("CI").is_none(),
        "CI runs the integration tests, so it must set CLICKHOUSE_TEST_URL"
    );

    url
}

/// Whether the tests run `ON CLUSTER`, on the server `CLICKHOUSE_TEST_CLUSTER` names.
pub fn on_cluster() -> bool {
    std::env::var_os("CLICKHOUSE_TEST_CLUSTER").is_some()
}

// An SQL migration that creates `page_views`, a Rust one that creates `daily_views`, and one that
// adds a column and an index to it.
laravel_clickhouse::migrations!(pub fn migrations = "tests/database/clickhouse");

/// The provider with `migrations`, on the test server when there is one, and a `system`
/// connection to the server's `system` database.
pub fn configure_with(migrations: Vec<Migration>) -> ApplicationBuilder {
    let builder = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("CLICKHOUSE_DATABASE", "laravel_clickhouse")
        .with_providers(|providers| {
            providers.add(ClickHouseServiceProvider::default().migrations(migrations));
        })
        .with_config(|config, _| {
            let clickhouse = config.section_mut::<ClickHouseConfig>();
            let system = ConnectionConfig {
                database: "system".into(),
                ..clickhouse.connections["default"].clone()
            };
            clickhouse.add_connection("system", system);
        });
    let Some(url) = server() else {
        return builder;
    };
    // `CLICKHOUSE_TEST_CLUSTER` runs every migration `ON CLUSTER`.
    let settings = ["USER", "PASSWORD", "CLUSTER"]
        .into_iter()
        .filter_map(|name| {
            let value = std::env::var(format!("CLICKHOUSE_TEST_{name}")).ok()?;
            Some((format!("CLICKHOUSE_{name}"), value))
        });

    builder
        .with_env("CLICKHOUSE_URL", url)
        .with_envs(settings)
        .refresh_clickhouse()
}

pub fn app() -> Application {
    configure_with(migrations()).create()
}

#[derive(Debug, Clone, PartialEq, clickhouse::Row, Serialize, Deserialize)]
pub struct PageView {
    pub id: u64,
    pub site_id: u32,
    pub path: String,
    pub duration_ms: u32,
    pub version: u32,
}

impl Model for PageView {
    const TABLE: &'static str = "page_views";
}

pub fn view(id: u64, site_id: u32, path: &str, duration_ms: u32) -> PageView {
    PageView {
        id,
        site_id,
        path: path.to_owned(),
        duration_ms,
        version: 1,
    }
}

/// Five views: three of `/` on site 1, one of `/pricing` on site 1, and one on site 2.
pub fn views() -> Vec<PageView> {
    vec![
        view(1, 1, "/", 120),
        view(2, 1, "/", 80),
        view(3, 1, "/pricing", 300),
        view(4, 1, "/", 100),
        view(5, 2, "/", 50),
    ]
}

/// Whether the test's database has `table`.
pub async fn has_table(table: &str) -> bool {
    let clickhouse = laravel_clickhouse::default_connection().await.unwrap();

    clickhouse.schema().has_table(table).await.unwrap()
}

/// Whether `table` in the test's database has `column`.
pub async fn has_column(table: &str, column: &str) -> bool {
    let clickhouse = laravel_clickhouse::default_connection().await.unwrap();

    clickhouse.schema().has_column(table, column).await.unwrap()
}
