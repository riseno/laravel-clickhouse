use laravel_clickhouse::Connection;

pub async fn up(clickhouse: &Connection) -> laravel::Result<()> {
    clickhouse
        .schema()
        .alter("daily_views", |table| {
            table
                .unsigned_big_integer("visitors")
                .default(0)
                .comment("Distinct visitors that day");
            table.index("visitors").granularity(4);
        })
        .await
}

pub async fn down(clickhouse: &Connection) -> laravel::Result<()> {
    clickhouse
        .schema()
        .alter("daily_views", |table| {
            table.drop_index("daily_views_visitors_index");
            table.drop_column("visitors");
        })
        .await
}
