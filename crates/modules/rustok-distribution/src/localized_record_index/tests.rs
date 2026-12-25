use std::{error::Error, sync::Arc, time::Duration};

use rustok_api::{
    PortError,
    localized_index::{
        LocalizedIndexKey, LocalizedIndexPage, LocalizedIndexPublication, LocalizedIndexReader,
        LocalizedIndexRow, LocalizedIndexSource, LocalizedPublicationTimes,
    },
};
use rustok_core::{
    MigrationSource, ModuleEventListenerContext, ModuleEventListenerRegistry, RusToKModule,
    events::{AcknowledgedModuleDelivery, EventBus, EventDispatcher, EventTransport},
};
use rustok_events::{ContractEventEnvelope, LocalizedIndexRefreshEvent};
use rustok_index::{
    FieldName, FieldPath, IndexModule, IndexQuery, IndexQueryPort, IndexQueryScope, IndexValue,
    LocaleKey, Pagination, materialize_postgres_index_query_runtime,
};
use rustok_outbox::{
    OutboxModule, OutboxRelay, OutboxTransport, SysEvents, TransactionalEventBus,
    entity::SysEventStatus,
};
use sea_orm::{
    ConnectionTrait, Database, DatabaseConnection, DbBackend, EntityTrait, Statement,
    TransactionTrait,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

use super::*;

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

struct Owner(DatabaseConnection);

#[async_trait::async_trait]
impl LocalizedIndexReader for Owner {
    async fn load_record(
        &self,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<Vec<LocalizedIndexRow>, PortError> {
        let unavailable =
            |_| PortError::unavailable("fixture.owner_unavailable", "Fixture owner unavailable");
        let rows = self.0.query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT locale, revision, title FROM fixture_copies WHERE tenant_id = $1 AND id = $2 ORDER BY locale",
            [tenant_id.into(), id.into()],
        )).await.map_err(unavailable)?;
        rows.into_iter()
            .map(|row| {
                let revision: i64 = row.try_get("", "revision").map_err(unavailable)?;
                Ok(LocalizedIndexRow {
                    tenant_id,
                    key: LocalizedIndexKey {
                        id,
                        locale: row.try_get("", "locale").map_err(unavailable)?,
                    },
                    revision: std::num::NonZeroU64::new(revision.try_into().unwrap()).unwrap(),
                    published_title: row.try_get("", "title").map_err(unavailable)?,
                    publication_times: Some(LocalizedPublicationTimes {
                        created_micros: 1,
                        updated_micros: 2,
                        published_micros: 3,
                    }),
                })
            })
            .collect()
    }

    async fn scan(
        &self,
        _: Uuid,
        _: Option<String>,
        _: Option<LocalizedIndexKey>,
        _: usize,
    ) -> Result<LocalizedIndexPage, PortError> {
        panic!("this refresh test must use the single owner snapshot")
    }

    async fn load(
        &self,
        _: Uuid,
        _: Vec<LocalizedIndexKey>,
    ) -> Result<Vec<LocalizedIndexRow>, PortError> {
        panic!("this refresh test must not load locales individually")
    }
}

#[tokio::test]
#[ignore = "requires an explicitly provisioned, empty disposable PostgreSQL database"]
async fn localized_refresh_rechecks_exact_copies_before_acknowledgement() -> TestResult {
    let url = std::env::var("RUSTOK_LOCALIZED_INDEX_TEST_DATABASE_URL")?;
    let db = Database::connect(url).await?;
    assert_eq!(db.get_database_backend(), DbBackend::Postgres);
    db.execute_unprepared("
        CREATE TABLE tenants (id UUID PRIMARY KEY);
        CREATE TABLE fixture_copies (
            tenant_id UUID, id UUID, locale TEXT, revision BIGINT, title TEXT,
            PRIMARY KEY (tenant_id, id, locale));
        CREATE TABLE tenant_modules (allowed BOOLEAN NOT NULL DEFAULT TRUE, tenant_id UUID, module_slug TEXT, enabled BOOLEAN, settings JSONB);
    ").await?;
    let manager = SchemaManager::new(&db);
    for migration in IndexModule
        .migrations()
        .into_iter()
        .chain(OutboxModule.migrations())
    {
        migration.up(&manager).await?;
    }

    let tenant = Uuid::new_v4();
    let record = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO tenants VALUES ($1)",
        [tenant.into()],
    ))
    .await?;
    let execute = |sql| {
        Statement::from_sql_and_values(DbBackend::Postgres, sql, [tenant.into(), record.into()])
    };
    db.execute_raw(execute(
        "INSERT INTO fixture_copies VALUES ($1, $2, 'en', 1, 'First'), ($1, $2, 'fr', 1, 'Premier')",
    )).await?;
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO tenant_modules (tenant_id, module_slug, enabled, settings) VALUES ($1, 'fixture', TRUE, '{\"public\":true}')",
        [tenant.into()],
    ))
    .await?;

    let mut extensions = ModuleRuntimeExtensions::default();
    IndexModule.register_runtime_extensions(&mut extensions)?;
    extensions.get_or_insert_with::<LocalizedIndexSources, _>(Default::default)
        .register(LocalizedIndexSource {
            module_slug: "fixture",
            entity_type: "record",
            binding: LocalizedIndexBinding::Embedded {
                build: |db| Arc::new(Owner(db)),
                publication: Some(LocalizedIndexPublication {
                    discovery_key: "public",
                    postgres_freshness: "EXISTS (SELECT 1 FROM fixture_copies owner
                      WHERE owner.tenant_id = {{entity}}.tenant_id AND owner.id = {{entity}}.entity_id
                      AND owner.locale = {{entity}}.locale_key AND owner.revision = {{entity}}.source_version
                      AND owner.title IS NOT NULL)",
                }),
            },
        });
    register(&mut extensions)?;
    crate::materialize_index_schema_sources(&mut extensions)?;
    let query = materialize_postgres_index_query_runtime(&mut extensions, db.clone())?
        .ok_or("missing Index query runtime")?;
    let mut listeners = ModuleEventListenerRegistry::new();
    IndexModule.register_event_listeners(
        &mut listeners,
        &ModuleEventListenerContext {
            db: db.clone(),
            extensions: &extensions,
        },
    );
    let bus = EventBus::new();
    let mut dispatcher = EventDispatcher::new(bus.clone());
    for handler in listeners.into_handlers() {
        dispatcher.register_boxed(handler);
    }
    let dispatcher = dispatcher.start_with_contract_delivery()?;
    let target = Arc::new(AcknowledgedModuleDelivery::new(bus)?);
    let relay = OutboxRelay::new(db.clone(), target.clone());
    let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let fact = |source_version| LocalizedIndexRefreshEvent {
        module_slug: "fixture".into(),
        entity_type: "record".into(),
        record_id: record,
        source_version,
    };
    let page = |locale: &str| IndexQuery {
        scope: IndexQueryScope {
            tenant_id: tenant,
            locale: Some(LocaleKey::new(locale).unwrap()),
        },
        schema: schema("fixture", "record").unwrap().reference,
        fields: vec![FieldPath::new(FieldName::new("title").unwrap())],
        filter: None,
        order_by: Vec::new(),
        pagination: Pagination::Offset {
            limit: 1,
            offset: 0,
        },
        include_exact_count: true,
    };
    target
        .publish_contract(ContractEventEnvelope::new(tenant, None, fact(1))?)
        .await?;
    for locale in ["en", "fr"] {
        assert_eq!(
            query.execute_query(page(locale)).await?.exact_count,
            Some(1)
        );
    }

    let tx = db.begin().await?;
    let delivery = events
        .publish_contract_in_tx_with_envelope_id(&tx, tenant, None, fact(1))
        .await?;
    tx.commit().await?;
    db.execute_raw(execute(
        "UPDATE fixture_copies SET revision = 2, title = CASE WHEN locale = 'en' THEN 'Edited' END
         WHERE tenant_id = $1 AND id = $2",
    ))
    .await?;
    for locale in ["en", "fr"] {
        let stale = query.execute_query(page(locale)).await?;
        assert!(stale.items.is_empty());
        assert_eq!(stale.exact_count, Some(0));
    }
    let search_source = super::search::Source {
        module: "fixture",
        entity: "record",
        route: None,
        reader: Arc::new(Owner(db.clone())),
    };
    let documents = rustok_search_ports::embedded::SearchProjectionSource::load_localized_refresh(
        &search_source,
        tenant,
        "record",
        record,
        2,
    )
    .await?;
    assert_eq!(documents.len(), 1);
    assert_eq!(documents[0].locale, "en");
    assert!(
        target
            .publish_contract(ContractEventEnvelope::new(tenant, None, fact(3))?)
            .await
            .is_err()
    );
    assert_eq!(query.execute_query(page("en")).await?.exact_count, Some(0));

    db.execute_unprepared(
        "ALTER TABLE index_entities ADD CONSTRAINT fixture_refusal CHECK (locale_key <> 'fr' OR NOT is_deleted)",
    ).await?;
    assert_eq!(relay.process_pending_once(Some(10)).await?, 1);
    let pending = SysEvents::find_by_id(delivery)
        .one(&db)
        .await?
        .ok_or("missing Outbox event")?;
    assert_eq!(pending.status, SysEventStatus::Pending);
    assert_eq!(pending.retry_count, 1);
    assert!(pending.dispatched_at.is_none());
    let english = query.execute_query(page("en")).await?;
    assert_eq!(english.exact_count, Some(1));
    assert_eq!(
        english.items[0].fields[0].value,
        IndexValue::String("Edited".into())
    );

    db.execute_unprepared("ALTER TABLE index_entities DROP CONSTRAINT fixture_refusal")
        .await?;
    tokio::time::timeout(Duration::from_secs(8), async {
        while relay.process_pending_once(Some(10)).await? == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok::<(), rustok_core::Error>(())
    })
    .await??;
    let done = SysEvents::find_by_id(delivery)
        .one(&db)
        .await?
        .ok_or("missing Outbox event")?;
    assert_eq!(done.status, SysEventStatus::Dispatched);
    assert_eq!(done.retry_count, 1);
    let copies = db.query_all_raw(execute(
        "SELECT locale_key, CAST(source_version AS BIGINT) AS version, is_deleted FROM index_entities
         WHERE tenant_id = $1 AND entity_id = $2 ORDER BY locale_key",
    )).await?;
    assert_eq!(copies.len(), 2);
    for (row, (locale, is_deleted)) in copies.iter().zip([("en", false), ("fr", true)]) {
        assert_eq!(row.try_get::<String>("", "locale_key")?, locale);
        assert_eq!(row.try_get::<i64>("", "version")?, 2);
        assert_eq!(row.try_get::<bool>("", "is_deleted")?, is_deleted);
    }
    assert_eq!(query.execute_query(page("fr")).await?.exact_count, Some(0));
    let inbox = db.query_one_raw(Statement::from_string(
        DbBackend::Postgres,
        "SELECT COUNT(*) AS count FROM index_inbox WHERE source_name = 'fixture-localized-records'",
    )).await?.ok_or("missing Inbox count")?;
    assert_eq!(inbox.try_get::<i64>("", "count")?, 4);
    db.execute_unprepared("UPDATE tenant_modules SET enabled = FALSE")
        .await?;
    assert_eq!(query.execute_query(page("en")).await?.exact_count, Some(0));
    dispatcher.stop().await?;
    Ok(())
}
