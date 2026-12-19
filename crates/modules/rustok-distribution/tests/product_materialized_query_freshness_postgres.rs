#![cfg(feature = "mod-product")]

use std::{env, error::Error, sync::Arc, time::Instant};

use rustok_api::Patch;

use rustok_core::{MigrationSource, ModuleRegistry};
use rustok_events::{ContractEventEnvelope, ContractEventPayload, ProductIndexRefreshEvent};
use rustok_index::{
    EntityKey, EntityName, FieldName, FieldPath, FilterExpr, IndexModule, IndexMutation,
    IndexQuery, IndexQueryPort, IndexQueryScope, IndexReplayMutationOutcome,
    IndexSourceLoadRequest, IndexSourceRefreshEventDelivery, IndexValue, LocaleKey, ModuleName,
    MutationApplyOutcome, MutationDelivery, OrderDirection, OrderExpr, Pagination,
    PostgresMutationStore, PostgresSchemaRegistrationStore, SchemaRef, SchemaVersion,
    SharedIndexMutationEventRegistry, SharedIndexQueryRuntime, SharedIndexSchemaRegistry,
    SharedIndexSourceRegistry, materialize_index_mutation_event_registry,
    materialize_index_source_registry, materialize_postgres_index_query_runtime,
    materialize_postgres_index_sources, persist_index_source_refresh,
};
use rustok_outbox::{OutboxTransport, SysEvents, SysEventsMigration, TransactionalEventBus};
use rustok_product::{
    CatalogService, ProductIndexRefreshRelayStep, ProductIndexRefreshRelayStepOutcome,
    dto::UpdateProductInput,
    services::{CanonicalProductIndexRefreshEventFactory, ProductIndexLocaleRefreshSource},
};
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, EntityTrait,
    Statement,
};
use sea_orm_migration::{MigrationTrait, MigratorTrait, SchemaManager};
use uuid::Uuid;

#[path = "product_materialized_query_freshness_postgres/write_lock.rs"]
mod write_lock;

const DATABASE_ENV: &str = "RUSTOK_INDEX_TEST_DATABASE_URL";
const PRODUCT_SOURCE: &str = "product-postgres-primary";
const TENANT_ID: Uuid = Uuid::from_u128(1);
const STALE_PRODUCT_ID: Uuid = Uuid::from_u128(101);
const CONTROL_PRODUCT_ID: Uuid = Uuid::from_u128(102);
const LOCALE_DELETE_PRODUCT_ID: Uuid = Uuid::from_u128(103);
const STALE_TRANSLATION_ID: Uuid = Uuid::from_u128(111);
const CONTROL_TRANSLATION_ID: Uuid = Uuid::from_u128(112);
const LOCALE_DELETE_TRANSLATION_ID: Uuid = Uuid::from_u128(113);
const STALE_TITLE: &str = "A stale candidate";
const CONTROL_TITLE: &str = "B fresh control";
const LOCALE_DELETE_TITLE: &str = "C deleted locale";

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

struct ProductMigrator;

#[async_trait::async_trait]
impl MigratorTrait for ProductMigrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        rustok_product::migrations::migrations()
    }
}

struct TestDatabase {
    control: DatabaseConnection,
    source: DatabaseConnection,
    mutation: DatabaseConnection,
    query: DatabaseConnection,
    writer: DatabaseConnection,
    schema_name: String,
}

impl TestDatabase {
    async fn setup() -> TestResult<Option<Self>> {
        let Some(database_url) = database_url() else {
            #[allow(clippy::print_stderr)]
            {
                eprintln!(
                    "{DATABASE_ENV} is not set to a PostgreSQL URL; skipping Product materialized query freshness harness"
                );
            }
            return Ok(None);
        };

        let control = connect(&database_url).await?;
        let suffix = Uuid::new_v4().simple().to_string();
        let schema_name = format!("rustok_index_product_query_freshness_{suffix}");
        control
            .execute_unprepared(&format!(r#"CREATE SCHEMA "{schema_name}""#))
            .await?;

        let migration = scoped_connection(
            &database_url,
            &schema_name,
            &format!("idx_product_query_freshness_migration_{suffix}"),
        )
        .await?;
        create_product_migration_prerequisites(&migration).await?;
        let manager = SchemaManager::new(&migration);
        for migration in rustok_channel::migrations::migrations() {
            migration.up(&manager).await?;
        }
        ProductMigrator::up(&migration, None).await?;
        for migration_step in IndexModule.migrations() {
            migration_step.up(&manager).await?;
        }
        seed_products(&migration).await?;
        migration.close().await?;

        Ok(Some(Self {
            control,
            source: scoped_connection(
                &database_url,
                &schema_name,
                &format!("idx_product_query_freshness_source_{suffix}"),
            )
            .await?,
            mutation: scoped_connection(
                &database_url,
                &schema_name,
                &format!("idx_product_query_freshness_mutation_{suffix}"),
            )
            .await?,
            query: scoped_connection(
                &database_url,
                &schema_name,
                &format!("idx_product_query_freshness_query_{suffix}"),
            )
            .await?,
            writer: scoped_connection(
                &database_url,
                &schema_name,
                &format!("idx_product_query_freshness_writer_{suffix}"),
            )
            .await?,
            schema_name,
        }))
    }

    async fn cleanup(self) -> TestResult<()> {
        self.source.close().await?;
        self.mutation.close().await?;
        self.query.close().await?;
        self.writer.close().await?;
        self.control
            .execute_unprepared(&format!(
                r#"DROP SCHEMA IF EXISTS "{}" CASCADE"#,
                self.schema_name
            ))
            .await?;
        self.control.close().await?;
        Ok(())
    }
}

struct ProductIndexRuntime {
    events: SharedIndexMutationEventRegistry,
    sources: SharedIndexSourceRegistry,
    schemas: SharedIndexSchemaRegistry,
    query: SharedIndexQueryRuntime,
    mutations: PostgresMutationStore,
}

#[tokio::test]
async fn product_materialized_freshness_fences_delayed_mutations_before_query_semantics()
-> TestResult<()> {
    let Some(database) = TestDatabase::setup().await? else {
        return Ok(());
    };

    let outcome = run_materialized_freshness_scenarios(&database).await;
    let cleanup = database.cleanup().await;
    outcome?;
    cleanup
}

async fn run_materialized_freshness_scenarios(database: &TestDatabase) -> TestResult<()> {
    let runtime = product_runtime(database).await?;

    // Keep one genuinely fresh Product materialized as a control row. The stale candidate sorts
    // before this row, so a missing root-admission fence would change page identity and exact count.
    let control = load_product_mutation(&runtime.sources, CONTROL_PRODUCT_ID, "en").await?;
    apply_product_mutation(&runtime, control).await?;

    // Capture a valid Product mutation, then advance owner Product/projection state before applying
    // that already-produced mutation. The mutation store intentionally knows only Index source
    // version ordering, so the delayed mutation is physically accepted into index_entities.
    let delayed = load_product_mutation(&runtime.sources, STALE_PRODUCT_ID, "en").await?;
    let delayed_source_version = delayed.source_version();
    bump_stale_product_owner_revision(&database.writer).await?;
    assert_owner_projection_advanced(&database.writer, STALE_PRODUCT_ID, delayed_source_version)
        .await?;
    apply_product_mutation(&runtime, delayed).await?;
    assert_materialized_source_version(
        &database.mutation,
        STALE_PRODUCT_ID,
        "en",
        delayed_source_version,
        false,
    )
    .await?;

    // Admission happens before the user title filter, title ordering, cursor lookahead/limit, and
    // exact count. The physically stored stale A-row therefore cannot displace fresh B or inflate
    // count even though A sorts first.
    let fenced = runtime
        .query
        .execute_query(product_title_page(None)?)
        .await?;
    assert_eq!(fenced.items.len(), 1);
    assert_eq!(fenced.items[0].entity_id, CONTROL_PRODUCT_ID);
    assert_eq!(projected_string(&fenced.items[0], "title")?, CONTROL_TITLE);
    assert_eq!(fenced.exact_count, Some(1));
    assert!(!fenced.has_more);
    assert!(fenced.next_cursor.is_none());

    // Once the corrective current projection is materialized, A becomes query-admissible again.
    // Cursor pagination must then retain ordinary semantics with the same admission predicate.
    let current = load_product_mutation(&runtime.sources, STALE_PRODUCT_ID, "en").await?;
    assert_eq!(current.source_version(), delayed_source_version + 1);
    apply_product_mutation(&runtime, current).await?;

    let first = runtime
        .query
        .execute_query(product_title_page(None)?)
        .await?;
    assert_eq!(first.items.len(), 1);
    assert_eq!(first.items[0].entity_id, STALE_PRODUCT_ID);
    assert_eq!(projected_string(&first.items[0], "title")?, STALE_TITLE);
    assert_eq!(first.exact_count, Some(2));
    assert!(first.has_more);
    let cursor = first
        .next_cursor
        .clone()
        .ok_or_else(|| std::io::Error::other("two admitted Products must emit a cursor"))?;

    let second = runtime
        .query
        .execute_query(product_title_page(Some(cursor))?)
        .await?;
    assert_eq!(second.items.len(), 1);
    assert_eq!(second.items[0].entity_id, CONTROL_PRODUCT_ID);
    assert_eq!(projected_string(&second.items[0], "title")?, CONTROL_TITLE);
    assert_eq!(second.exact_count, Some(2));
    assert!(!second.has_more);

    // Repeat the delayed-apply window for locale deletion. The stale upsert is deliberately written
    // after the owner translation has disappeared; query admission must still hide the stored row
    // before the retained Product delete mutation is delivered.
    let locale_delayed =
        load_product_mutation(&runtime.sources, LOCALE_DELETE_PRODUCT_ID, "en").await?;
    let locale_delayed_source_version = locale_delayed.source_version();
    delete_product_locale(&database.writer).await?;
    assert_owner_projection_advanced(
        &database.writer,
        LOCALE_DELETE_PRODUCT_ID,
        locale_delayed_source_version,
    )
    .await?;
    apply_product_mutation(&runtime, locale_delayed).await?;
    assert_materialized_source_version(
        &database.mutation,
        LOCALE_DELETE_PRODUCT_ID,
        "en",
        locale_delayed_source_version,
        false,
    )
    .await?;

    let deleted_locale = runtime
        .query
        .execute_query(product_identity_query(LOCALE_DELETE_PRODUCT_ID)?)
        .await?;
    assert!(deleted_locale.items.is_empty());
    assert_eq!(deleted_locale.exact_count, Some(0));
    assert!(!deleted_locale.has_more);

    verify_existing_projection_repair(database, &runtime).await?;
    verify_product_update_refreshes_all_locales(database, &runtime).await
}

async fn verify_product_update_refreshes_all_locales(
    database: &TestDatabase,
    runtime: &ProductIndexRuntime,
) -> TestResult<()> {
    let writer = &database.writer;
    SysEventsMigration.up(&SchemaManager::new(writer)).await?;
    writer
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO product_translations (id, tenant_id, product_id, locale, title, handle)
             VALUES (gen_random_uuid(), $1, $2, 'de', 'Deutscher Titel', 'product-de'),
                    (gen_random_uuid(), $1, $2, 'fr', 'Titre français', 'product-fr')",
            [TENANT_ID.into(), CONTROL_PRODUCT_ID.into()],
        ))
        .await?;
    let french = load_product_mutation(&runtime.sources, CONTROL_PRODUCT_ID, "fr").await?;
    apply_product_mutation(runtime, french).await?;
    writer
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "DELETE FROM product_translations
             WHERE tenant_id = $1 AND product_id = $2 AND locale = 'fr'",
            [TENANT_ID.into(), CONTROL_PRODUCT_ID.into()],
        ))
        .await?;

    let bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(writer.clone())));
    let catalog = CatalogService::new(writer.clone(), bus.clone());
    let actor = Uuid::new_v4();
    let vendor = "fan-out vendor";
    let command_started = Instant::now();
    catalog
        .update_product(
            TENANT_ID,
            actor,
            CONTROL_PRODUCT_ID,
            UpdateProductInput {
                vendor: Patch::Set(vendor.to_owned()),
                ..Default::default()
            },
        )
        .await?;
    let owner_command_us = u64::try_from(command_started.elapsed().as_micros())?;

    let refreshes = ProductIndexLocaleRefreshSource::new(database.source.clone())
        .list(TENANT_ID, 0, 8)
        .await?;
    assert_eq!(
        refreshes.iter().map(|row| row.locale()).collect::<Vec<_>>(),
        ["de", "en", "fr"]
    );
    let root_event_id = refreshes[0].root_event_id();
    let committed = database
        .source
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT product.index_revision,
                    (SELECT count(*) FROM product_index_locale_refresh_ledger l
                     WHERE l.tenant_id = $2 AND l.product_id = $3 AND l.root_event_id = $1)
                      AS locale_refresh_rows,
                    (SELECT count(*) FROM product_variant_index_refresh_ledger v
                     WHERE v.tenant_id = $2 AND v.product_id = $3 AND v.root_event_id = $1)
                      AS variant_refresh_rows,
                    (SELECT count(*) FROM product_index_locale_refresh_ledger l
                     JOIN sys_events published ON published.id = l.refresh_id
                     WHERE l.tenant_id = $2 AND l.product_id = $3 AND l.root_event_id = $1)
                      AS locale_outbox_rows_before_relay
             FROM sys_events event
             JOIN product_index_refresh_causes cause ON cause.root_event_id = event.id
             JOIN products product ON product.tenant_id = cause.tenant_id AND product.id = cause.product_id
             WHERE event.id = $1 AND event.event_type = 'product.updated'
               AND cause.tenant_id = $2 AND cause.product_id = $3 AND cause.actor_id = $4",
            [root_event_id.into(), TENANT_ID.into(), CONTROL_PRODUCT_ID.into(), actor.into()],
        ))
        .await?
        .ok_or_else(|| std::io::Error::other("missing committed ProductUpdated cause"))?;
    let live_revision = u64::try_from(committed.try_get::<i64>("", "index_revision")?)?;

    let locale_refresh_rows = committed.try_get::<i64>("", "locale_refresh_rows")?;
    let variant_refresh_rows = committed.try_get::<i64>("", "variant_refresh_rows")?;
    let locale_outbox_rows_before_relay =
        committed.try_get::<i64>("", "locale_outbox_rows_before_relay")?;
    assert_eq!(
        (
            locale_refresh_rows,
            variant_refresh_rows,
            locale_outbox_rows_before_relay
        ),
        (3, 0, 0),
        "vendor edit must record two live locales and one tombstone before relay"
    );

    let last_sequence_no = refreshes
        .last()
        .expect("three locale targets")
        .sequence_no();
    let relay = ProductIndexRefreshRelayStep::with_event_bus(
        writer.clone(),
        CanonicalProductIndexRefreshEventFactory,
        bus.clone(),
    );
    let mut locale_samples = Vec::with_capacity(refreshes.len());
    for refresh in refreshes {
        assert_eq!(refresh.root_event_id(), root_event_id);
        assert_eq!(refresh.product_id(), CONTROL_PRODUCT_ID);
        let locale = refresh.locale();
        let deleted = locale == "fr";
        if !deleted {
            assert_eq!(refresh.source_version(), live_revision);
        }
        let relay_started = Instant::now();
        let published = relay.publish_next_locale(TENANT_ID).await?;
        let relay_publish_us = u64::try_from(relay_started.elapsed().as_micros())?;
        assert_eq!(
            published,
            ProductIndexRefreshRelayStepOutcome::Published {
                sequence_no: refresh.sequence_no(),
                refresh_id: refresh.refresh_id(),
            }
        );
        let row = SysEvents::find_by_id(refresh.refresh_id())
            .one(&database.source)
            .await?
            .ok_or_else(|| std::io::Error::other("missing committed locale refresh event"))?;
        let envelope: ContractEventEnvelope = serde_json::from_value(row.payload)?;
        assert_eq!(envelope.id(), refresh.refresh_id());
        assert_eq!(envelope.tenant_id(), TENANT_ID);
        assert_eq!(envelope.actor_id(), Some(actor));
        assert_eq!(envelope.causation_id(), Some(root_event_id));
        let ContractEventPayload::ProductIndexRefresh(
            ProductIndexRefreshEvent::LocaleRefreshRequested {
                product_id,
                locale: published_locale,
                source_version,
            },
        ) = envelope.payload()?
        else {
            return Err(std::io::Error::other("expected a sealed Product locale refresh").into());
        };
        assert_eq!(
            (*product_id, published_locale.as_str(), *source_version),
            (CONTROL_PRODUCT_ID, locale, refresh.source_version())
        );
        let delivery = IndexSourceRefreshEventDelivery::new(
            envelope.event_type(),
            envelope.id(),
            product_key(*product_id, published_locale)?,
            *source_version,
            (),
        )?;
        let apply_started = Instant::now();
        let outcome = persist_index_source_refresh(
            &runtime.mutations,
            runtime.schemas.registry(),
            &runtime.sources,
            &runtime.events,
            &delivery,
        )
        .await?;
        let index_apply_us = u64::try_from(apply_started.elapsed().as_micros())?;
        locale_samples.push(serde_json::json!({
            "locale": locale,
            "tombstone": deleted,
            "relay_publish_us": relay_publish_us,
            "index_apply_us": index_apply_us,
        }));
        assert_eq!(
            outcome.mutation_outcome(),
            IndexReplayMutationOutcome::Applied
        );
        if deleted {
            assert_eq!(outcome.source_version(), refresh.source_version());
        }
        let repeated = persist_index_source_refresh(
            &runtime.mutations,
            runtime.schemas.registry(),
            &runtime.sources,
            &runtime.events,
            &delivery,
        )
        .await?;
        assert_eq!(
            repeated.mutation_outcome(),
            IndexReplayMutationOutcome::Duplicate
        );

        assert_materialized_source_version(
            &database.mutation,
            CONTROL_PRODUCT_ID,
            locale,
            outcome.source_version(),
            deleted,
        )
        .await?;
        let mut query = product_identity_query(CONTROL_PRODUCT_ID)?;
        query.scope = product_scope(locale)?;
        query.fields.push(field_path("vendor")?);
        let page = runtime.query.execute_query(query).await?;
        if deleted {
            assert!(page.items.is_empty());
            assert_eq!(page.exact_count, Some(0));
        } else {
            assert_eq!(page.exact_count, Some(1));
            assert_eq!(page.items.len(), 1);
            assert_eq!(projected_string(&page.items[0], "vendor")?, vendor);
            let title = if locale == "de" {
                "Deutscher Titel"
            } else {
                CONTROL_TITLE
            };
            assert_eq!(projected_string(&page.items[0], "title")?, title);
        }
    }
    drop(relay);
    let restarted = ProductIndexRefreshRelayStep::with_event_bus(
        writer.clone(),
        CanonicalProductIndexRefreshEventFactory,
        bus,
    );
    assert_eq!(
        restarted.publish_next_locale(TENANT_ID).await?,
        ProductIndexRefreshRelayStepOutcome::Idle { last_sequence_no }
    );
    println!(
        "M91_PRODUCT_WRITE_PILOT {}",
        serde_json::json!({
            "profile": "embedded_product_vendor_edit_one_writer",
            "owner_command_us": owner_command_us,
            "committed_product_updated_rows": 1,
            "locale_refresh_rows": locale_refresh_rows,
            "variant_refresh_rows": variant_refresh_rows,
            "locale_outbox_rows_before_relay": locale_outbox_rows_before_relay,
            "locale_samples": locale_samples,
        })
    );
    Ok(())
}

async fn verify_existing_projection_repair(
    database: &TestDatabase,
    runtime: &ProductIndexRuntime,
) -> TestResult<()> {
    let control = load_product_mutation(&runtime.sources, CONTROL_PRODUCT_ID, "en").await?;
    let previous_epoch = control.source_version();

    // Recreate a write that committed against the predecessor's trigger before upgrading.
    let migration = rustok_product::migrations::migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20261109_000040_fix_index_graph_update_trigger")
        .ok_or_else(|| std::io::Error::other("Product graph trigger migration is missing"))?;
    let manager = SchemaManager::new(&database.writer);
    migration.down(&manager).await?;
    database
        .writer
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE products SET vendor = 'before-trigger-fix' WHERE tenant_id = $1 AND id = $2",
            [TENANT_ID.into(), CONTROL_PRODUCT_ID.into()],
        ))
        .await?;
    migration.up(&manager).await?;

    let mut query = product_identity_query(CONTROL_PRODUCT_ID)?;
    query.fields.push(field_path("vendor")?);
    assert!(
        runtime
            .query
            .execute_query(query.clone())
            .await?
            .items
            .is_empty()
    );

    database
        .writer
        .execute_unprepared(include_str!(
            "../../rustok-product/scripts/repair_index_graph.sql"
        ))
        .await?;
    let start = Uuid::nil();
    let repair_page = format!("EXECUTE repair_product_index_graph('{TENANT_ID}', '{start}')");
    let first = database
        .writer
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            repair_page.clone(),
        ))
        .await?
        .ok_or_else(|| std::io::Error::other("expected repair page result"))?;
    assert_eq!(first.try_get::<i64>("", "candidates")?, 1);
    assert_eq!(
        first.try_get::<Uuid>("", "next_cursor")?,
        LOCALE_DELETE_PRODUCT_ID
    );

    assert_owner_projection_advanced(&database.writer, CONTROL_PRODUCT_ID, previous_epoch).await?;
    let repaired = load_product_mutation(&runtime.sources, CONTROL_PRODUCT_ID, "en").await?;
    assert_eq!(repaired.source_version(), previous_epoch + 1);
    apply_product_mutation(runtime, repaired).await?;
    let admitted = runtime.query.execute_query(query).await?;
    assert_eq!(admitted.items.len(), 1);
    assert_eq!(admitted.items[0].entity_id, CONTROL_PRODUCT_ID);
    assert_eq!(
        projected_string(&admitted.items[0], "vendor")?,
        "before-trigger-fix"
    );

    let retry = database
        .writer
        .query_one_raw(Statement::from_string(DbBackend::Postgres, repair_page))
        .await?
        .ok_or_else(|| std::io::Error::other("expected repair retry result"))?;
    assert_eq!(retry.try_get::<i64>("", "candidates")?, 0);
    let after = LOCALE_DELETE_PRODUCT_ID;
    let exhausted = database
        .writer
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            format!("EXECUTE repair_product_index_graph('{TENANT_ID}', '{after}')"),
        ))
        .await?
        .ok_or_else(|| std::io::Error::other("expected exhausted repair page result"))?;
    assert_eq!(exhausted.try_get::<Option<Uuid>>("", "next_cursor")?, None);

    Ok(())
}

async fn product_runtime(database: &TestDatabase) -> TestResult<ProductIndexRuntime> {
    let registry = ModuleRegistry::new()
        .register(IndexModule)
        .register(rustok_channel::ChannelModule)
        .register(rustok_product::ProductModule);
    let mut extensions = rustok_distribution::build_runtime_extensions(&registry)?;

    let schemas = extensions
        .get::<SharedIndexSchemaRegistry>()
        .cloned()
        .ok_or_else(|| std::io::Error::other("Product schema registry is missing"))?;
    let schema_store = PostgresSchemaRegistrationStore::new(database.query.clone());
    for registered in schemas.registry().iter() {
        schema_store.register(TENANT_ID, &registered.schema).await?;
    }

    materialize_postgres_index_sources(&mut extensions, database.source.clone())?;
    let sources = materialize_index_source_registry(&extensions)?
        .ok_or_else(|| std::io::Error::other("Product source registry is missing"))?;
    let query = materialize_postgres_index_query_runtime(&mut extensions, database.query.clone())?
        .ok_or_else(|| std::io::Error::other("Product query runtime is missing"))?;

    let events = materialize_index_mutation_event_registry(&extensions)?
        .ok_or_else(|| std::io::Error::other("Product mutation event registry is missing"))?;

    Ok(ProductIndexRuntime {
        events,
        sources,
        schemas,
        query,
        mutations: PostgresMutationStore::new(database.mutation.clone()),
    })
}

async fn load_product_mutation(
    sources: &SharedIndexSourceRegistry,
    product_id: Uuid,
    locale: &str,
) -> TestResult<IndexMutation> {
    let request = IndexSourceLoadRequest::new(vec![product_key(product_id, locale)?])?;
    let mut mutations = sources.load(request).await?.into_mutations();
    if mutations.len() != 1 {
        return Err(std::io::Error::other(format!(
            "expected one Product mutation, got {}",
            mutations.len()
        ))
        .into());
    }
    Ok(mutations.remove(0))
}

async fn apply_product_mutation(
    runtime: &ProductIndexRuntime,
    mutation: IndexMutation,
) -> TestResult<()> {
    let expected_source_version = mutation.source_version();
    let delivery = MutationDelivery::from_event(PRODUCT_SOURCE, mutation)?;
    let outcome = runtime
        .mutations
        .apply(runtime.schemas.registry(), &delivery)
        .await?;
    match outcome {
        MutationApplyOutcome::Applied { source_version }
            if source_version == expected_source_version =>
        {
            Ok(())
        }
        other => Err(std::io::Error::other(format!(
            "expected Product mutation version {expected_source_version} to apply, got {other:?}"
        ))
        .into()),
    }
}

fn product_title_page(after: Option<String>) -> TestResult<IndexQuery> {
    let title = field_path("title")?;
    Ok(IndexQuery {
        scope: product_scope("en")?,
        schema: product_schema_ref()?,
        fields: vec![title.clone()],
        filter: Some(FilterExpr::In(
            title.clone(),
            vec![
                IndexValue::String(STALE_TITLE.to_owned()),
                IndexValue::String(CONTROL_TITLE.to_owned()),
            ],
        )),
        order_by: vec![OrderExpr {
            field: title,
            direction: OrderDirection::Asc,
        }],
        pagination: Pagination::Cursor { first: 1, after },
        include_exact_count: true,
    })
}

fn product_identity_query(product_id: Uuid) -> TestResult<IndexQuery> {
    Ok(IndexQuery {
        scope: product_scope("en")?,
        schema: product_schema_ref()?,
        fields: vec![field_path("title")?],
        filter: Some(FilterExpr::Eq(
            field_path("id")?,
            IndexValue::Uuid(product_id),
        )),
        order_by: Vec::new(),
        pagination: Pagination::Offset {
            limit: 10,
            offset: 0,
        },
        include_exact_count: true,
    })
}

fn product_scope(locale: &str) -> TestResult<IndexQueryScope> {
    Ok(IndexQueryScope {
        tenant_id: TENANT_ID,
        locale: Some(LocaleKey::new(locale)?),
    })
}

fn product_key(product_id: Uuid, locale: &str) -> TestResult<EntityKey> {
    Ok(EntityKey {
        tenant_id: TENANT_ID,
        schema: product_schema_ref()?,
        entity_id: product_id,
        locale: Some(LocaleKey::new(locale)?),
    })
}

fn product_schema_ref() -> TestResult<SchemaRef> {
    Ok(SchemaRef {
        module: ModuleName::new("rustok-product")?,
        entity: EntityName::new("product")?,
        // Index core still requires one positive numeric routing/storage key. Distribution registers
        // only this current Product contract.
        version: SchemaVersion::new(4),
    })
}

fn field_path(name: &str) -> TestResult<FieldPath> {
    Ok(FieldPath::new(FieldName::new(name)?))
}

fn projected_string<'a>(
    item: &'a rustok_index::IndexQueryItem,
    field: &str,
) -> TestResult<&'a str> {
    let path = field_path(field)?;
    let projected = item
        .fields
        .iter()
        .find(|projected| projected.path == path)
        .ok_or_else(|| std::io::Error::other(format!("missing projected field {field}")))?;
    match &projected.value {
        IndexValue::String(value) => Ok(value.as_str()),
        other => Err(std::io::Error::other(format!(
            "projected field {field} is not a string: {other:?}"
        ))
        .into()),
    }
}

async fn assert_owner_projection_advanced(
    db: &DatabaseConnection,
    product_id: Uuid,
    delayed_source_version: u64,
) -> TestResult<()> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r#"
SELECT projection.projection_epoch, projection.product_source_version, product.index_revision
FROM product_index_graph_projection_snapshots projection
JOIN products product
  ON product.tenant_id = projection.tenant_id
 AND product.id = projection.product_id
WHERE projection.tenant_id = $1
  AND projection.product_id = $2
ORDER BY projection.projection_epoch DESC
LIMIT 1
"#,
            vec![TENANT_ID.into(), product_id.into()],
        ))
        .await?
        .ok_or_else(|| std::io::Error::other("expected current Product projection"))?;
    let projection_epoch = u64::try_from(row.try_get::<i64>("", "projection_epoch")?)?;
    assert_eq!(
        row.try_get::<i64>("", "product_source_version")?,
        row.try_get::<i64>("", "index_revision")?,
        "projection must publish the new Product revision in the owner write"
    );
    assert!(
        projection_epoch > delayed_source_version,
        "owner projection {projection_epoch} must be newer than delayed mutation {delayed_source_version}"
    );
    Ok(())
}

async fn assert_materialized_source_version(
    db: &DatabaseConnection,
    product_id: Uuid,
    locale: &str,
    expected_source_version: u64,
    deleted: bool,
) -> TestResult<()> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r#"
SELECT CAST(source_version AS TEXT) AS source_version_text
FROM index_entities
WHERE tenant_id = $1
  AND module_name = 'rustok-product'
  AND entity_name = 'product'
  AND schema_version = 4
  AND entity_id = $2
  AND locale_key = $3
  AND is_deleted = $4
"#,
            vec![
                TENANT_ID.into(),
                product_id.into(),
                locale.to_owned().into(),
                deleted.into(),
            ],
        ))
        .await?
        .ok_or_else(|| {
            std::io::Error::other(
                "expected Product row to be materialized with the requested deletion state",
            )
        })?;
    let source_version: String = row.try_get("", "source_version_text")?;
    assert_eq!(source_version.parse::<u64>()?, expected_source_version);
    Ok(())
}

async fn create_product_migration_prerequisites(db: &DatabaseConnection) -> TestResult<()> {
    db.execute_unprepared(
        r#"
CREATE TABLE tenants (
    id UUID PRIMARY KEY
);
CREATE TABLE oauth_apps (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL,
    UNIQUE (tenant_id, id)
);
"#,
    )
    .await?;
    let manager = SchemaManager::new(db);
    for migration in rustok_taxonomy::migrations::migrations() {
        migration.up(&manager).await?;
    }
    flex::cache_generation::create_field_definition_cache_generation_table(&manager).await?;
    Ok(())
}

async fn seed_products(db: &DatabaseConnection) -> TestResult<()> {
    db.execute_unprepared(&format!(
        r#"
INSERT INTO tenants (id) VALUES ('{TENANT_ID}');

INSERT INTO products (id, tenant_id) VALUES
    ('{STALE_PRODUCT_ID}', '{TENANT_ID}'),
    ('{CONTROL_PRODUCT_ID}', '{TENANT_ID}'),
    ('{LOCALE_DELETE_PRODUCT_ID}', '{TENANT_ID}');

INSERT INTO product_translations (id, product_id, tenant_id, locale, title, handle) VALUES
    ('{STALE_TRANSLATION_ID}', '{STALE_PRODUCT_ID}', '{TENANT_ID}', 'en', '{STALE_TITLE}', 'a-stale-candidate'),
    ('{CONTROL_TRANSLATION_ID}', '{CONTROL_PRODUCT_ID}', '{TENANT_ID}', 'en', '{CONTROL_TITLE}', 'b-fresh-control'),
    ('{LOCALE_DELETE_TRANSLATION_ID}', '{LOCALE_DELETE_PRODUCT_ID}', '{TENANT_ID}', 'en', '{LOCALE_DELETE_TITLE}', 'c-deleted-locale');

-- One resolved empty-membership relation per Product creates the exact current graph projection.
INSERT INTO product_sales_channel_index_relation_snapshots (
    tenant_id,
    product_id,
    relation_epoch,
    channel_ids
) VALUES
    ('{TENANT_ID}', '{STALE_PRODUCT_ID}', 1, '[]'::jsonb),
    ('{TENANT_ID}', '{CONTROL_PRODUCT_ID}', 1, '[]'::jsonb),
    ('{TENANT_ID}', '{LOCALE_DELETE_PRODUCT_ID}', 1, '[]'::jsonb);

-- Generation 0 is exact because this packet intentionally has no Channels. Product visibility is the
-- default unrestricted `all`; retained INSERT convergence requests are at or before this witness.
INSERT INTO product_sales_channel_index_relation_freshness_snapshots (
    tenant_id,
    product_id,
    relation_epoch,
    product_source_version,
    visibility_key,
    channel_identity_generation
)
SELECT
    product.tenant_id,
    product.id,
    relation.relation_epoch,
    product.index_revision,
    'all',
    0
FROM products product
JOIN LATERAL (
    SELECT relation_epoch
    FROM product_sales_channel_index_relation_snapshots relation
    WHERE relation.tenant_id = product.tenant_id
      AND relation.product_id = product.id
    ORDER BY relation.relation_epoch DESC
    LIMIT 1
) relation ON TRUE
WHERE product.tenant_id = '{TENANT_ID}';
"#
    ))
    .await?;
    Ok(())
}

async fn bump_stale_product_owner_revision(db: &DatabaseConnection) -> TestResult<()> {
    db.execute_unprepared(&format!(
        "UPDATE products SET vendor = 'owner-newer-than-delayed-mutation' WHERE tenant_id = '{TENANT_ID}' AND id = '{STALE_PRODUCT_ID}'"
    ))
    .await?;
    Ok(())
}

async fn delete_product_locale(db: &DatabaseConnection) -> TestResult<()> {
    db.execute_unprepared(&format!(
        "DELETE FROM product_translations WHERE tenant_id = '{TENANT_ID}' AND product_id = '{LOCALE_DELETE_PRODUCT_ID}' AND locale = 'en'"
    ))
    .await?;
    Ok(())
}

fn database_url() -> Option<String> {
    env::var(DATABASE_ENV)
        .or_else(|_| env::var("DATABASE_URL"))
        .ok()
        .filter(|url| url.starts_with("postgres://") || url.starts_with("postgresql://"))
}

async fn connect(database_url: &str) -> TestResult<DatabaseConnection> {
    let mut options = ConnectOptions::new(database_url.to_owned());
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    Ok(Database::connect(options).await?)
}

async fn scoped_connection(
    database_url: &str,
    schema_name: &str,
    application_name: &str,
) -> TestResult<DatabaseConnection> {
    let db = connect(database_url).await?;
    db.execute_unprepared(&format!(r#"SET search_path TO "{schema_name}""#))
        .await?;
    db.execute_unprepared(&format!("SET application_name TO '{application_name}'"))
        .await?;
    Ok(db)
}
