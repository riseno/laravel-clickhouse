use laravel_clickhouse::Connection;

pub async fn up(clickhouse: &Connection) -> laravel::Result<()> {
    clickhouse.schema().alter("sessions", |_table| {}).await
}

pub async fn down(clickhouse: &Connection) -> laravel::Result<()> {
    clickhouse.schema().alter("sessions", |_table| {}).await
}
