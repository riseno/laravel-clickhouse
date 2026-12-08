use laravel_clickhouse::Connection;
use laravel_clickhouse::schema::raw;

pub async fn up(clickhouse: &Connection) -> laravel::Result<()> {
    clickhouse
        .schema()
        .create("sessions", |table| {
            table.uuid("id").default(raw("generateUUIDv4()"));
            table.timestamp("created_at").use_current();

            table.order_by(["created_at", "id"]);
        })
        .await
}

pub async fn down(clickhouse: &Connection) -> laravel::Result<()> {
    clickhouse.schema().drop_if_exists("sessions").await
}
