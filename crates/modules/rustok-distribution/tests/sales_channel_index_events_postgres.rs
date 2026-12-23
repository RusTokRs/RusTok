use std::{error::Error, sync::Arc, time::Duration};

use rustok_channel::{ChannelModule, ChannelService, CreateChannelInput, UpdateChannelInput};
use rustok_core::{
    MigrationSource, ModuleEventListenerContext, ModuleEventListenerRegistry, ModuleRegistry,
    RusToKModule,
    events::{
        AcknowledgedModuleDelivery, EventBus, EventDispatcher, EventTransport,
        TransactionalEventBus,
    },
};
use rustok_events::{ContractEventEnvelope, ContractEventPayload, SalesChannelIndexRefreshEvent};
use rustok_index::{
    EntityName, FieldName, FieldPath, IndexModule, IndexQuery, IndexQueryPort, IndexQueryScope,
    ModuleName, OrderDirection, OrderExpr, Pagination, PostgresSchemaRegistrationStore, SchemaRef,
    SchemaVersion, SharedIndexSchemaRegistry, materialize_index_source_registry,
    materialize_postgres_index_query_runtime, materialize_postgres_index_sources,
};
use rustok_outbox::{
    OutboxModule, OutboxRelay, OutboxTransport, SysEvents,
    entity::{Column as OutboxColumn, SysEventStatus},
};
use sea_orm::{
    ColumnTrait, ConnectionTrait, Database, DatabaseConnection, DbBackend, EntityTrait,
    PaginatorTrait, QueryFilter, Statement,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

#[tokio::test]
#[ignore = "requires an explicitly provisioned, empty disposable PostgreSQL database"]
async fn channel_commands_deliver_sales_channel_revisions_through_events() -> TestResult {
    let url = std::env::var("RUSTOK_SALES_CHANNEL_EVENTS_TEST_DATABASE_URL")?;
    let db = Database::connect(url).await?;
    assert_eq!(db.get_database_backend(), DbBackend::Postgres);
    db.execute_unprepared("CREATE TABLE tenants (id UUID PRIMARY KEY, default_locale VARCHAR(32) NOT NULL DEFAULT 'en'); CREATE TABLE oauth_apps (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, UNIQUE (tenant_id, id));").await?;
    let manager = SchemaManager::new(&db);
    for migration in ChannelModule
        .migrations()
        .into_iter()
        .take_while(|migration| {
            migration.name() != rustok_channel::migrations::MODULE_BINDING_RETIREMENT_MIGRATION
        })
        .chain(IndexModule.migrations())
        .chain(OutboxModule.migrations())
    {
        migration.up(&manager).await?;
    }

    let tenant = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO tenants (id) VALUES ($1)",
        [tenant.into()],
    ))
    .await?;

    let registry = ModuleRegistry::new()
        .register(ChannelModule)
        .register(IndexModule);
    let mut extensions = rustok_distribution::build_runtime_extensions(&registry)?;
    let schemas = extensions
        .get::<SharedIndexSchemaRegistry>()
        .cloned()
        .ok_or("Index schema registry missing")?;
    materialize_postgres_index_sources(&mut extensions, db.clone())?;
    extensions.insert(
        materialize_index_source_registry(&extensions)?.ok_or("Index source registry missing")?,
    );
    let query_runtime = materialize_postgres_index_query_runtime(&mut extensions, db.clone())?
        .ok_or("Index query runtime missing")?;
    let context = ModuleEventListenerContext {
        db: db.clone(),
        extensions: &extensions,
    };
    let mut listeners = ModuleEventListenerRegistry::new();
    IndexModule.register_event_listeners(&mut listeners, &context);
    let bus = EventBus::new();
    let mut dispatcher = EventDispatcher::new(bus.clone());
    for handler in listeners.into_handlers() {
        dispatcher.register_boxed(handler);
    }
    let dispatcher = dispatcher.start_with_contract_delivery()?;
    let target = Arc::new(AcknowledgedModuleDelivery::new(bus)?);
    let relay = OutboxRelay::new(db.clone(), target.clone());
    let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let service = ChannelService::new(db.clone()).with_index_events(events);

    let create = |slug: &str| CreateChannelInput {
        tenant_id: tenant,
        slug: slug.into(),
        name: slug.into(),
        settings: None,
    };
    let a = service.create_channel(create("alpha")).await?;
    let b = service.create_channel(create("beta")).await?;
    assert!(indexed(&db, tenant, a.id).await?.is_none());
    // Runtime capability is present but the tenant's schema has not been
    // persisted. A production listener must not acknowledge the failed write.
    assert_eq!(relay.process_pending_once(Some(10)).await?, 2);
    let retrying = SysEvents::find().all(&db).await?;
    assert_eq!(retrying.len(), 2);
    for event in &retrying {
        assert_eq!(event.status, SysEventStatus::Pending);
        assert_eq!(event.retry_count, 1);
        assert!(event.next_attempt_at.is_some());
        assert!(event.dispatched_at.is_none());
        assert!(event.claimed_by.is_none());
    }
    assert!(indexed(&db, tenant, a.id).await?.is_none());
    assert!(indexed(&db, tenant, b.id).await?.is_none());
    assert_eq!(inbox_count(&db).await?, 0);

    for registered in schemas.registry().iter() {
        PostgresSchemaRegistrationStore::new(db.clone())
            .register(tenant, &registered.schema)
            .await?;
    }
    drop(relay);
    let relay = OutboxRelay::new(db.clone(), target.clone());
    // Wait for the relay's own retry schedule rather than rewriting it in the fixture.
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut claimed = 0;
        while claimed < retrying.len() {
            claimed += relay.process_pending_once(Some(10)).await?;
            if claimed < retrying.len() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        Ok::<(), rustok_core::Error>(())
    })
    .await??;
    for original in retrying {
        let event = SysEvents::find_by_id(original.id)
            .one(&db)
            .await?
            .expect("retry must retain the original event");
        assert_eq!(event.status, SysEventStatus::Dispatched);
        assert_eq!(event.retry_count, 1);
        assert_eq!(event.payload, original.payload);
        assert!(event.dispatched_at.is_some());
        assert!(event.next_attempt_at.is_none());
    }
    assert_eq!(inbox_count(&db).await?, 2);
    // Initial default promotion advances alpha's owner revision before the
    // single create event is appended.
    assert_eq!(indexed(&db, tenant, a.id).await?, Some((2, false)));
    assert_eq!(indexed(&db, tenant, b.id).await?, Some((1, false)));

    service.set_default_channel_for_tenant(tenant, b.id).await?;
    assert_eq!(relay.process_pending_once(Some(10)).await?, 2);
    assert_eq!(indexed(&db, tenant, a.id).await?, Some((3, false)));
    assert_eq!(indexed(&db, tenant, b.id).await?, Some((2, false)));

    // Identical edits and a repeated default command do not advance the owner
    // revision or publish new events.
    let published = SysEvents::find().count(&db).await?;
    service.set_default_channel_for_tenant(tenant, b.id).await?;
    service
        .update_channel(
            tenant,
            b.id,
            UpdateChannelInput {
                name: Some("beta".into()),
                settings: None,
            },
        )
        .await?;
    assert_eq!(SysEvents::find().count(&db).await?, published);
    assert_eq!(relay.process_pending_once(Some(10)).await?, 0);

    // A writer refusal must roll back the owner revision instead of leaving a
    // committed Channel row that no consumer can refresh.
    let refuses =
        ChannelService::new(db.clone()).with_index_events(TransactionalEventBus::read_only());
    assert!(
        refuses
            .update_channel(
                tenant,
                b.id,
                UpdateChannelInput {
                    name: Some("uncommitted".into()),
                    settings: None
                }
            )
            .await
            .is_err()
    );
    assert_eq!(
        service.get_channel_for_tenant(tenant, b.id).await?.name,
        "beta"
    );
    assert_eq!(SysEvents::find().count(&db).await?, published);

    service
        .update_channel(
            tenant,
            b.id,
            UpdateChannelInput {
                name: Some("beta-renamed".into()),
                settings: None,
            },
        )
        .await?;
    // The old beta revision still exists in Index and sorts first, but the
    // current Channel snapshot must exclude it before page and exact count.
    assert_eq!(indexed(&db, tenant, b.id).await?, Some((2, false)));
    let name = FieldPath::new(FieldName::new("name")?);
    let page = IndexQuery {
        scope: IndexQueryScope {
            tenant_id: tenant,
            locale: None,
        },
        schema: SchemaRef {
            module: ModuleName::new("rustok-channel")?,
            entity: EntityName::new("sales_channel")?,
            version: SchemaVersion::INITIAL,
        },
        fields: vec![name.clone()],
        filter: None,
        order_by: vec![OrderExpr {
            field: name,
            direction: OrderDirection::Desc,
        }],
        pagination: Pagination::Cursor {
            first: 1,
            after: None,
        },
        include_exact_count: true,
    };
    let stale = query_runtime.execute_query(page.clone()).await?;
    assert_eq!(stale.items.len(), 1);
    assert_eq!(stale.items[0].entity_id, a.id);
    assert_eq!(stale.exact_count, Some(1));
    assert!(!stale.has_more);
    assert!(stale.next_cursor.is_none());

    assert_eq!(relay.process_pending_once(Some(10)).await?, 1);
    assert_eq!(indexed(&db, tenant, b.id).await?, Some((3, false)));
    let fresh = query_runtime.execute_query(page.clone()).await?;
    assert_eq!(fresh.items.len(), 1);
    assert_eq!(fresh.items[0].entity_id, b.id);
    assert_eq!(fresh.exact_count, Some(2));
    assert!(fresh.has_more);
    assert!(fresh.next_cursor.is_some());

    service.set_channel_active(tenant, b.id, false).await?;
    assert_eq!(relay.process_pending_once(Some(10)).await?, 2);
    assert_eq!(indexed(&db, tenant, a.id).await?, Some((4, false)));
    assert_eq!(indexed(&db, tenant, b.id).await?, Some((4, false)));

    service.delete_channel(tenant, a.id).await?;
    assert_eq!(relay.process_pending_once(Some(10)).await?, 1);
    assert_eq!(indexed(&db, tenant, a.id).await?, Some((5, true)));

    let refresh = |tenant, channel_id, source_version| {
        ContractEventEnvelope::new(
            tenant,
            None,
            SalesChannelIndexRefreshEvent {
                channel_id,
                source_version,
            },
        )
    };
    // An older notification after deletion resolves the same authoritative
    // tombstone; neither a stale upsert nor a second mutation is committed.
    let before_retry = inbox_count(&db).await?;
    target.publish_contract(refresh(tenant, a.id, 1)?).await?;
    assert_eq!(indexed(&db, tenant, a.id).await?, Some((5, true)));
    assert_eq!(inbox_count(&db).await?, before_retry);
    // No acknowledgement for a source that is behind, or for the wrong tenant.
    assert!(
        target
            .publish_contract(refresh(tenant, a.id, 6)?)
            .await
            .is_err()
    );
    assert!(
        target
            .publish_contract(refresh(Uuid::new_v4(), a.id, 1)?)
            .await
            .is_err()
    );
    assert_eq!(inbox_count(&db).await?, before_retry);

    // Delay both real Outbox events until the owner has committed the deletion.
    // The pending rename must resolve the current tombstone, not an old live row.
    service
        .update_channel(
            tenant,
            b.id,
            UpdateChannelInput {
                name: Some("beta-before-delete".into()),
                settings: None,
            },
        )
        .await?;
    service.delete_channel(tenant, b.id).await?;
    assert_eq!(indexed(&db, tenant, b.id).await?, Some((4, false)));
    let deleted_before_refresh = query_runtime.execute_query(page).await?;
    assert!(deleted_before_refresh.items.is_empty());
    assert_eq!(deleted_before_refresh.exact_count, Some(0));

    let pending = SysEvents::find()
        .filter(OutboxColumn::Status.eq(SysEventStatus::Pending))
        .all(&db)
        .await?;
    assert_eq!(pending.len(), 2);
    let mut versions = Vec::new();
    for event in &pending {
        let envelope: ContractEventEnvelope = serde_json::from_value(event.payload.clone())?;
        let ContractEventPayload::SalesChannelIndexRefresh(refresh) = envelope.payload()? else {
            return Err("expected a SalesChannel refresh event".into());
        };
        assert_eq!(envelope.tenant_id(), tenant);
        assert_eq!(refresh.channel_id, b.id);
        versions.push(refresh.source_version);
    }
    versions.sort_unstable();
    assert_eq!(versions, [5, 6]);
    assert_eq!(relay.process_pending_once(Some(10)).await?, 2);
    assert_eq!(indexed(&db, tenant, b.id).await?, Some((6, true)));
    assert_eq!(inbox_count(&db).await?, before_retry + 1);
    for original in pending {
        let dispatched = SysEvents::find_by_id(original.id)
            .one(&db)
            .await?
            .expect("outbox retains the acknowledged event");
        assert_eq!(dispatched.status, SysEventStatus::Dispatched);
        assert_eq!(dispatched.retry_count, 0);
        assert!(dispatched.dispatched_at.is_some());
    }
    assert_eq!(relay.process_pending_once(Some(10)).await?, 0);

    // The same sealed event remains valid for the ordinary SalesChannel Index:
    // a Commerce denial changes the revision without deleting the Channel.
    let gamma = service.create_channel(create("gamma")).await?;
    assert_eq!(relay.process_pending_once(Some(10)).await?, 1);
    let (revision, false) = indexed(&db, tenant, gamma.id)
        .await?
        .ok_or("missing newly indexed Channel")?
    else {
        return Err("new Channel was unexpectedly deleted".into());
    };
    for (offset, is_enabled) in [(1, false), (2, true)] {
        service
            .bind_module(
                gamma.id,
                rustok_channel::BindChannelModuleInput {
                    module_slug: "commerce".into(),
                    is_enabled,
                    settings: None,
                },
            )
            .await?;
        assert_eq!(relay.process_pending_once(Some(10)).await?, 1);
        assert_eq!(
            indexed(&db, tenant, gamma.id).await?,
            Some((revision + offset, false))
        );
    }

    dispatcher.stop().await?;
    Ok(())
}

async fn indexed(
    db: &DatabaseConnection,
    tenant: Uuid,
    id: Uuid,
) -> TestResult<Option<(i64, bool)>> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT CAST(source_version AS BIGINT) AS revision, is_deleted FROM index_entities
         WHERE tenant_id = $1 AND entity_id = $2 AND module_name = 'rustok-channel'
           AND entity_name = 'sales_channel' AND schema_version = 1 AND locale_key = ''",
            [tenant.into(), id.into()],
        ))
        .await?;
    Ok(row
        .map(|row| -> Result<_, sea_orm::DbErr> {
            Ok((row.try_get("", "revision")?, row.try_get("", "is_deleted")?))
        })
        .transpose()?)
}

async fn inbox_count(db: &DatabaseConnection) -> TestResult<i64> {
    Ok(db.query_one_raw(Statement::from_string(DbBackend::Postgres,
        "SELECT COUNT(*) AS count FROM index_inbox WHERE source_name = 'sales-channel-postgres-primary'"))
        .await?.ok_or("missing count")?.try_get("", "count")?)
}
