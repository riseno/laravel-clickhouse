//! The spans of ClickHouse queries. Alone in its test binary, since `tracing` caches which spans
//! are on across threads, and tests on other threads would switch these spans off.

mod common;

use std::sync::{Arc, Mutex};

use laravel_clickhouse::Model;
use tracing::Subscriber;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
use tracing_subscriber::registry::LookupSpan;

use common::{PageView, app};

/// A span and its fields, as `name=value` lines, in the order they're set.
type Fields = (Id, Vec<String>);

/// Each `db_query` span that opens.
#[derive(Clone, Default)]
struct Queries(Arc<Mutex<Vec<Fields>>>);

impl Queries {
    fn fields(&self) -> Vec<Vec<String>> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .map(|(_, fields)| fields.clone())
            .collect()
    }
}

struct Visitor<'a>(&'a mut Vec<String>);

impl Visit for Visitor<'_> {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.0.push(format!("{}={value:?}", field.name()));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.0.push(format!("{}={value}", field.name()));
    }
}

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for Queries {
    fn on_new_span(&self, attributes: &Attributes<'_>, id: &Id, _: Context<'_, S>) {
        if attributes.metadata().name() == "db_query" {
            let mut fields = Vec::new();
            attributes.record(&mut Visitor(&mut fields));
            self.0.lock().unwrap().push((id.clone(), fields));
        }
    }

    fn on_record(&self, id: &Id, values: &Record<'_>, _: Context<'_, S>) {
        let mut queries = self.0.lock().unwrap();
        if let Some((_, fields)) = queries.iter_mut().find(|(span, _)| span == id) {
            values.record(&mut Visitor(fields));
        }
    }
}

#[laravel::test(app = app)]
async fn each_query_is_a_span_with_its_sql_and_never_its_values() {
    require_clickhouse!();
    let queries = Queries::default();
    let _subscriber =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(queries.clone()));
    let clickhouse = laravel_clickhouse::default_connection().await.unwrap();

    clickhouse
        .query("SELECT count() FROM page_views WHERE path = ?")
        .bind("/secret-path")
        .fetch_one::<u64>()
        .await
        .unwrap();
    PageView::query()
        .where_("path", "=", "/secret-path")
        .first()
        .await
        .unwrap();
    PageView::create(&common::view(1, 1, "/secret-path", 10))
        .await
        .unwrap();
    let missing = clickhouse
        .query("SELECT * FROM missing_table")
        .execute()
        .await;
    assert!(missing.is_err());

    let spans = queries.fields();
    assert_eq!(spans.len(), 4, "{spans:#?}");
    for fields in &spans {
        assert!(
            fields.contains(&"db.system.name=clickhouse".to_owned()),
            "{fields:#?}"
        );
        assert!(
            fields.iter().all(|field| !field.contains("secret")),
            "{fields:#?}"
        );
    }
    assert!(
        spans[0]
            .contains(&"db.query.text=SELECT count() FROM page_views WHERE path = ?".to_owned())
    );
    assert!(
        spans[0].contains(&"otel.name=SELECT".to_owned()),
        "{:#?}",
        spans[0]
    );
    assert!(
        spans[1].contains(&"otel.name=SELECT page_views".to_owned()),
        "{:#?}",
        spans[1]
    );
    assert!(
        spans[2].contains(&"otel.name=INSERT page_views".to_owned()),
        "{:#?}",
        spans[2]
    );
    assert!(
        spans[3].contains(&"otel.status_code=ERROR".to_owned()),
        "{:#?}",
        spans[3]
    );
    assert!(
        spans[3].contains(&"error.type=60".to_owned()),
        "{:#?}",
        spans[3]
    );
}
