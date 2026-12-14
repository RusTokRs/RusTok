//! Small PostgreSQL service-boundary baseline; never mounted on a storefront.
use std::{sync::Mutex, time::Instant};

use serde_json::{Value, json};
use tokio::task::JoinSet;
use tracing::{Event, Subscriber, field, instrument::WithSubscriber};
use tracing_subscriber::{Layer, layer::Context, prelude::*};

use super::*;
use crate::LocalizedEntityQuery;

const ROOTS: u64 = 64;
const PAGE: u64 = 12;
const SAMPLES: usize = 40;
const REPETITIONS: usize = 3;
const REQUESTED: &str = "fr";
const PUBLISHED: &str = "2026-12-01T00:00:00Z";

#[derive(Clone)]
enum Reading {
    Ordinary(IndexQuery),
    Localized(LocalizedEntityQuery),
}

impl Reading {
    fn name(&self) -> &'static str {
        match self {
            Self::Ordinary(_) => "ordinary",
            Self::Localized(_) => "localized_fallback",
        }
    }

    async fn measure(&self, port: &PostgresIndexQueryPort) -> TestResult<u64> {
        let reading = self.clone();
        let start = Instant::now();
        let page = match reading {
            Self::Ordinary(query) => port.execute_query(query).await?,
            Self::Localized(query) => port.execute_localized_query(query).await?,
        };
        let elapsed_us = u64::try_from(start.elapsed().as_micros())?;
        assert_eq!(page.exact_count, Some(ROOTS));
        assert_eq!(page.items.len(), PAGE as usize);
        assert!(page.has_more && page.next_cursor.is_some());
        for (ordinal, item) in (1..=PAGE).zip(page.items) {
            assert_eq!(item.fields.len(), 1);
            assert_eq!(item.entity_id, Uuid::from_u128(u128::from(ordinal)));
            let locale = match self {
                Self::Localized(_) if ordinal.is_multiple_of(3) => REQUESTED,
                _ => LOCALE,
            };
            assert_eq!(
                item.fields[0].value,
                IndexValue::String(expected_title(ordinal, locale)),
            );
        }
        Ok(elapsed_us)
    }
}

#[derive(Clone, Default)]
struct PlanSamples(Arc<Mutex<Vec<u64>>>);

impl<S: Subscriber> Layer<S> for PlanSamples {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        if event.metadata().target() != "rustok_index::query_plan" {
            return;
        }
        #[derive(Default)]
        struct Elapsed(Option<u64>);
        impl field::Visit for Elapsed {
            fn record_debug(&mut self, _: &field::Field, _: &dyn std::fmt::Debug) {}
            fn record_u64(&mut self, field: &field::Field, value: u64) {
                if field.name() == "elapsed_ns" {
                    self.0 = Some(value);
                }
            }
        }
        let mut elapsed = Elapsed::default();
        event.record(&mut elapsed);
        if let Some(ns) = elapsed.0 {
            self.0.lock().expect("plan observer poisoned").push(ns);
        }
    }
}

async fn observe_plan_builds(
    port: &PostgresIndexQueryPort,
    reading: &Reading,
) -> TestResult<Value> {
    let samples = PlanSamples::default();
    reading
        .measure(port)
        .with_subscriber(tracing_subscriber::registry().with(samples.clone()))
        .await?;
    let elapsed_ns = samples.0.lock().expect("plan observer poisoned");
    // This is the current baseline: schema-readiness, SQL and decode each plan
    // the same root. This localized fixture has no distinct any-locale probe.
    assert_eq!(elapsed_ns.len(), 3, "{} root plan count", reading.name());
    Ok(json!({
        "query": reading.name(),
        "plan_builds": elapsed_ns.len(),
        "elapsed_ns": &*elapsed_ns,
    }))
}

fn expected_title(id: u64, locale: &str) -> String {
    format!("Product {id:02} ({locale})")
}

#[tokio::test]
#[ignore = "requires the disposable PostgreSQL evidence stand"]
async fn postgres_m91_ordinary_and_localized_read_baseline() -> TestResult<()> {
    // This runner deliberately supplies an isolated loopback PostgreSQL URL.
    // Do not accept the broader correctness suite's fallback DATABASE_URL.
    let evidence_url = std::env::var("RUSTOK_INDEX_TEST_DATABASE_URL")?;
    if !evidence_url.starts_with("postgres://") && !evidence_url.starts_with("postgresql://") {
        return Err("a disposable PostgreSQL evidence URL is required".into());
    }

    let db = PostgresTestDb::setup().await?;
    let outcome = read_baseline(&db).await;
    let cleanup = db.cleanup().await;
    let (profiles, planning) = outcome?;
    cleanup?;
    #[allow(clippy::print_stdout)]
    {
        println!(
            "M91_MATERIALIZED_READ_BASELINE {}",
            json!({
                "profile": "index_query_port_postgres_reads",
                "units": "microseconds",
                "roots": ROOTS,
                "page_size": PAGE,
                "pool_connections_max": TEST_POOL_MAX_CONNECTIONS,
                "requested_locale": REQUESTED,
                "fallback_locale": LOCALE,
                "p99": null,
                "profiles": profiles,
                "planning": planning,
            })
        );
    }
    Ok(())
}

async fn read_baseline(db: &PostgresTestDb) -> TestResult<(Vec<Value>, [Value; 2])> {
    let schema = IndexSchema {
        reference: schema_ref("product"),
        locale_mode: LocaleMode::Required,
        fields: vec![
            field(
                "title",
                IndexValueType::String,
                FieldCardinality::One,
                true,
                true,
            ),
            field(
                "published_at",
                IndexValueType::Timestamp,
                FieldCardinality::One,
                false,
                true,
            ),
        ],
        links: vec![],
    };
    let mut registry = SchemaRegistry::new();
    registry.register_batch(vec![schema.clone()])?;
    PostgresSchemaRegistrationStore::new(db.db.clone())
        .register(TENANT, &schema)
        .await?;
    let writer = PostgresMutationStore::new(db.db.clone());
    let published = IndexValue::Timestamp(PUBLISHED.parse()?);
    for ordinal in 1..=ROOTS {
        let id = Uuid::from_u128(u128::from(ordinal));
        for row_locale in [LOCALE, REQUESTED] {
            if row_locale == REQUESTED && !ordinal.is_multiple_of(3) {
                continue;
            }
            let record = IndexRecord {
                key: EntityKey {
                    tenant_id: TENANT,
                    schema: schema.reference.clone(),
                    entity_id: id,
                    locale: Some(LocaleKey::new(row_locale)?),
                },
                source_version: 1,
                fields: BTreeMap::from([
                    (
                        field_name("title"),
                        IndexValue::String(expected_title(ordinal, row_locale)),
                    ),
                    (field_name("published_at"), published.clone()),
                ]),
                links: vec![],
            };
            let delivery = MutationDelivery::from_event(
                "m91-read-baseline",
                IndexMutation::Upsert {
                    event_id: Uuid::new_v4(),
                    record,
                },
            )?;
            writer.apply(&registry, &delivery).await?;
        }
    }
    db.db.execute_unprepared("ANALYZE index_entities").await?;

    let title = root_path("title");
    let mut ordinary = query(
        vec![title.clone()],
        None,
        vec![OrderExpr {
            field: root_path("published_at"),
            direction: OrderDirection::Asc,
        }],
    );
    ordinary.pagination = Pagination::Cursor {
        first: u32::try_from(PAGE)?,
        after: None,
    };
    let mut locale_query = ordinary.clone();
    locale_query.scope.locale = Some(LocaleKey::new(REQUESTED)?);
    let localized = LocalizedEntityQuery::new(locale_query, Some(locale()), None)
        .with_identity_order_direction(OrderDirection::Asc)
        .with_localized_projection_fields([title]);
    let ordinary = Reading::Ordinary(ordinary);
    let localized = Reading::Localized(localized);

    let port = Arc::new(PostgresIndexQueryPort::new(
        db.db.clone(),
        Arc::new(registry),
    ));
    let mut profiles = Vec::new();
    for clients in [1, 8] {
        for repetition in 1..=REPETITIONS {
            let order = if repetition.is_multiple_of(2) {
                [&localized, &ordinary]
            } else {
                [&ordinary, &localized]
            };
            for reading in order {
                run_samples(port.clone(), reading, clients, 1).await?;
                let samples =
                    run_samples(port.clone(), reading, clients, SAMPLES / clients).await?;
                let mut sorted = samples.clone();
                sorted.sort_unstable();
                profiles.push(json!({
                    "query": reading.name(),
                    "clients": clients,
                    "repetition": repetition,
                    "warmups": clients,
                    "sample_count": samples.len(),
                    "p50": sorted[(SAMPLES * 50).div_ceil(100) - 1],
                    "p95": sorted[(SAMPLES * 95).div_ceil(100) - 1],
                    "observations": samples,
                }));
            }
        }
    }
    // Separate traced observations keep observer overhead out of latency profiles.
    let planning = [
        observe_plan_builds(&port, &ordinary).await?,
        observe_plan_builds(&port, &localized).await?,
    ];
    Ok((profiles, planning))
}

async fn run_samples(
    port: Arc<PostgresIndexQueryPort>,
    reading: &Reading,
    clients: usize,
    per_client: usize,
) -> TestResult<Vec<u64>> {
    let mut tasks = JoinSet::new();
    for _ in 0..clients {
        let port = port.clone();
        let reading = reading.clone();
        tasks.spawn(async move {
            let mut samples = Vec::with_capacity(per_client);
            for _ in 0..per_client {
                samples.push(reading.measure(&port).await?);
            }
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(samples)
        });
    }
    let mut samples = Vec::with_capacity(clients * per_client);
    while let Some(result) = tasks.join_next().await {
        samples.extend(result??);
    }
    assert_eq!(samples.len(), clients * per_client);
    Ok(samples)
}
