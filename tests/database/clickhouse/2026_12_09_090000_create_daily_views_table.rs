use laravel_clickhouse::Connection;

pub async fn up(clickhouse: &Connection) -> laravel::Result<()> {
    clickhouse
        .schema()
        .create("daily_views", |table| {
            table.date("day");
            table.unsigned_integer("site_id");
            table.unsigned_big_integer("views");

            table.engine("SummingMergeTree");
            table.replicated();
            table.order_by(["site_id", "day"]);
        })
        .await
}

pub async fn down(clickhouse: &Connection) -> laravel::Result<()> {
    clickhouse.schema().drop("daily_views").await
}
