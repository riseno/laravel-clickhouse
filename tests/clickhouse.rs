//! The provider against a real ClickHouse: migrations, inserts, queries, the builder, models, the
//! inserter and the commands. They run when `CLICKHOUSE_TEST_URL` is set, and skip otherwise.

mod common;

use clickhouse::Row;
use laravel::testing::prelude::*;
use laravel_clickhouse::{Model, sql_migration};
use serde::Deserialize;

use common::{PageView, app, configure_with, has_column, has_table, view, views};

#[derive(Debug, PartialEq, Row, Deserialize)]
struct Hits {
    path: String,
    hits: u64,
}

#[laravel::test(app = app)]
async fn a_batch_inserts_and_reads_back_as_typed_rows() {
    require_clickhouse!();
    let clickhouse = laravel_clickhouse::default_connection().await.unwrap();

    clickhouse.insert("page_views", &views()).await.unwrap();

    let on_site: Vec<PageView> = clickhouse
        .query("SELECT ?fields FROM page_views WHERE site_id = ? AND path IN ? ORDER BY id")
        .bind(1)
        .bind(["/", "/missing"])
        .fetch_all()
        .await
        .unwrap();
    assert_eq!(
        on_site.iter().map(|view| view.id).collect::<Vec<_>>(),
        [1, 2, 4]
    );

    let longest: u32 = clickhouse
        .query_raw("SELECT max(duration_ms) FROM page_views WHERE path = {path:String}")
        .param("path", "/pricing")
        .fetch_one()
        .await
        .unwrap();
    assert_eq!(longest, 300);

    let none: Option<PageView> = clickhouse
        .query("SELECT ?fields FROM page_views WHERE path = ?")
        .bind("/' OR 1 = 1 --")
        .fetch_optional()
        .await
        .unwrap();
    assert_eq!(none, None);
}

#[laravel::test(app = app)]
async fn the_builder_selects_filters_groups_orders_and_limits() {
    require_clickhouse!();
    PageView::insert(&views()).await.unwrap();

    let top: Vec<Hits> = laravel_clickhouse::table("page_views")
        .select(["path", "count() AS hits"])
        .final_()
        .sample(1.0)
        .where_("site_id", "=", 1)
        .where_in("path", ["/", "/pricing"])
        .group_by(["path"])
        .order_by_desc("hits")
        .limit(1)
        .get()
        .await
        .unwrap();
    assert_eq!(
        top,
        [Hits {
            path: "/".into(),
            hits: 3
        }]
    );

    let fast: Option<PageView> = laravel_clickhouse::table("page_views")
        .where_("duration_ms", "<", 100)
        .order_by("duration_ms")
        .first()
        .await
        .unwrap();
    assert_eq!(fast.map(|view| view.id), Some(5));

    let nothing = laravel_clickhouse::table("page_views")
        .where_in("id", Vec::<u64>::new())
        .count()
        .await
        .unwrap();
    assert_eq!(nothing, 0);
}

#[laravel::test(app = app)]
async fn models_query_find_aggregate_and_insert() {
    require_clickhouse!();
    PageView::insert(&views()).await.unwrap();
    PageView::create(&PageView {
        version: 2,
        ..view(3, 1, "/pricing", 250)
    })
    .await
    .unwrap();

    let on_site_1 = |query: laravel_clickhouse::Builder<PageView>| query.where_("site_id", "=", 1);
    let slowest = PageView::query()
        .scope(on_site_1)
        .final_()
        .order_by_desc("duration_ms")
        .first()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (slowest.id, slowest.duration_ms, slowest.version),
        (3, 250, 2)
    );

    let home = PageView::query()
        .where_("path", "=", "/")
        .order_by("id")
        .get()
        .await
        .unwrap();
    assert_eq!(
        home.iter().map(|view| view.id).collect::<Vec<_>>(),
        [1, 2, 4, 5]
    );

    assert_eq!(PageView::find(5).await.unwrap(), Some(view(5, 2, "/", 50)));
    assert_eq!(PageView::find(99).await.unwrap(), None);
    // Without FINAL, both versions of view 3 are there until ClickHouse merges them.
    let all = PageView::all().await.unwrap();
    assert!(
        all.iter().any(|view| view.id == 3 && view.version == 2),
        "{all:#?}"
    );

    let latest = || PageView::query().final_();
    assert_eq!(latest().count().await.unwrap(), 5);
    assert_eq!(latest().sum::<u64>("duration_ms").await.unwrap(), Some(600));
    assert_eq!(latest().avg("duration_ms").await.unwrap(), Some(120.0));
    assert_eq!(latest().min::<u32>("duration_ms").await.unwrap(), Some(50));
    assert_eq!(latest().max::<u32>("duration_ms").await.unwrap(), Some(250));

    let empty = || PageView::query().where_("site_id", "=", 99);
    assert_eq!(empty().count().await.unwrap(), 0);
    assert_eq!(empty().sum::<u64>("duration_ms").await.unwrap(), None);
    assert_eq!(empty().avg("duration_ms").await.unwrap(), None);
}

#[laravel::test(app = app)]
async fn a_model_on_another_connection_queries_there() {
    require_clickhouse!();

    #[derive(Debug, PartialEq, Row, serde::Serialize, Deserialize)]
    struct One {
        dummy: u8,
    }

    impl Model for One {
        const TABLE: &'static str = "one";
        const CONNECTION: Option<&'static str> = Some("system");
        const KEY: &'static str = "dummy";
    }

    assert_eq!(One::find(0).await.unwrap(), Some(One { dummy: 0 }));
}

#[laravel::test(app = app)]
async fn the_inserter_sends_an_insert_for_each_batch() {
    require_clickhouse!();
    let clickhouse = laravel_clickhouse::default_connection().await.unwrap();
    let mut inserter = clickhouse
        .inserter::<PageView>("page_views")
        .with_max_rows(10)
        .with_period(None);

    let mut sent = Vec::new();
    for id in 1..=25 {
        inserter.write(&view(id, 1, "/", 10)).await.unwrap();
        let committed = inserter.commit().await.unwrap();
        if committed.rows > 0 {
            sent.push(committed.rows);
        }
    }
    assert_eq!(sent, [10, 10]);
    assert_eq!(inserter.pending().rows, 5);
    assert_eq!(inserter.end().await.unwrap().rows, 5);

    let mut inserter = PageView::inserter().await.unwrap();
    inserter.write(&view(26, 2, "/", 10)).await.unwrap();
    inserter.end().await.unwrap();

    assert_eq!(PageView::query().count().await.unwrap(), 26);
}

#[laravel::test(app = app)]
async fn migrations_run_roll_back_and_list(app: Application) {
    require_clickhouse!();
    app.command("clickhouse:migrate:status")
        .await
        .assert_successful()
        .assert_output_contains("2026_12_08_120000_create_page_views_table")
        .assert_output_contains("2026_12_09_090000_create_daily_views_table")
        .assert_output_contains("2026_12_10_090000_add_visitors_to_daily_views_table")
        .assert_output_missing("pending");
    app.command("clickhouse:migrate")
        .await
        .assert_successful()
        .assert_error_output_contains("No pending migrations found.");
    assert!(has_column("daily_views", "visitors").await);

    app.command("clickhouse:migrate:rollback")
        .await
        .assert_successful()
        .assert_error_output_contains(
            "Rolling back `2026_12_10_090000_add_visitors_to_daily_views_table`",
        )
        .assert_error_output_contains("3 migrations rolled back.");
    assert!(!has_table("page_views").await);
    assert!(!has_table("daily_views").await);
    app.command("clickhouse:migrate:status")
        .await
        .assert_successful()
        .assert_output_missing("ran");

    app.command("clickhouse:migrate")
        .await
        .assert_successful()
        .assert_error_output_contains("Migrating `2026_12_08_120000_create_page_views_table`")
        .assert_error_output_contains("3 migrations ran.");
    assert!(has_table("page_views").await);
    assert!(has_column("daily_views", "visitors").await);

    app.command("clickhouse:migrate:rollback --step 1")
        .await
        .assert_successful()
        .assert_error_output_contains("1 migration rolled back.");
    assert!(has_table("daily_views").await);
    assert!(!has_column("daily_views", "visitors").await);
    let status = app.command("clickhouse:migrate:status").await;
    status.assert_successful();
    let lines: Vec<_> = status
        .output()
        .lines()
        .filter(|line| line.contains("2026_"))
        .collect();
    assert!(
        lines[1].contains("create_daily_views_table") && lines[1].contains("ran"),
        "{lines:#?}"
    );
    assert!(
        lines[2].contains("add_visitors_to_daily_views_table") && lines[2].contains("pending"),
        "{lines:#?}"
    );
}

fn without_down() -> Application {
    let mut migrations = common::migrations();
    migrations.push(sql_migration!(
        "tests/database/2026_12_11_090000_optimize_daily_views.sql"
    ));

    configure_with(migrations).create()
}

#[laravel::test(app = without_down)]
async fn a_batch_with_a_migration_without_down_isnt_rolled_back(app: Application) {
    require_clickhouse!();

    app.command("clickhouse:migrate:rollback")
        .await
        .assert_failed()
        .assert_error_output_contains(
            "migration `2026_12_11_090000_optimize_daily_views` has no down",
        );
    assert!(has_table("daily_views").await);
}

#[laravel::test(app = app)]
async fn ping_prints_the_server_version(app: Application) {
    require_clickhouse!();

    app.command("clickhouse:ping")
        .await
        .assert_successful()
        .assert_error_output_contains("answered on `default`");
}

fn unreachable() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("CLICKHOUSE_URL", "http://127.0.0.1:1")
        .with_providers(|providers| {
            providers.add(laravel_clickhouse::ClickHouseServiceProvider::default());
        })
        .create()
}

#[laravel::test(app = unreachable)]
async fn ping_fails_when_the_server_doesnt_answer(app: Application) {
    app.command("clickhouse:ping")
        .await
        .assert_exit_code(1)
        .assert_error_output_contains("ClickHouse on `default` didn't answer");
    app.command("clickhouse:ping --connection analytics")
        .await
        .assert_failed()
        .assert_error_output_contains("ClickHouse connection `analytics` isn't configured");
}
