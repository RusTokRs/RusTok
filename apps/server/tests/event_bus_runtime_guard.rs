use std::sync::Arc;
use std::time::Duration;

use rustok_core::events::{
    EventBus, EventDispatcher, HandlerBuilder, MemoryTransport, ReliabilityLevel,
    TransactionalEventWriter,
};
use rustok_events::{DomainEvent, EventEnvelope};
use rustok_events_module::{DatabaseEventWriter, database_publisher};
use rustok_outbox::entity::SysEventStatus;
use rustok_outbox::{OutboxRelay, OutboxTransport, SysEvents, SysEventsMigration};
use rustok_server::common::settings::{EventDeliveryProfile, RustokSettings};
use rustok_server::services::app_lifecycle::{
    OutboxRelayWorkerHandle, connect_runtime_workers_with_runtime, shutdown_runtime_workers,
};
use rustok_server::services::event_bus::{
    event_bus_from_context, transactional_event_bus_from_context,
};
use rustok_server::services::event_transport_factory::{
    EventRuntime, RelayRuntimeConfig, build_event_runtime,
};
use rustok_server::services::server_runtime_context::ServerRuntimeContext;
use rustok_test_utils::db::setup_test_db;
use sea_orm::{EntityTrait, TransactionTrait};
use sea_orm_migration::{MigrationTrait, MigratorTrait, SchemaManager};
use uuid::Uuid;

#[cfg(feature = "mod-notifications")]
#[tokio::test]
#[ignore = "requires a fresh PostgreSQL database and an isolated Iggy broker"]
async fn iggy_delivers_notification_intake_without_outbox()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use std::num::NonZeroUsize;
    use std::sync::atomic::{AtomicBool, Ordering};

    use rustok_core::{
        MigrationSource,
        events::{TransactionalEventBus, TransactionalEventWriter},
    };
    use rustok_events::{ContractEventEnvelope, ForumMentionEvent};
    use rustok_iggy::{
        IggyTransport,
        migrations::{EventEvidenceMigration, JournalCheckpointMigration},
        postgres_journal::{PostgresEventJournal, PostgresJournalTransport, ReplicationConfig},
    };
    use rustok_notifications::{NotificationsModule, entities::source_inbox};
    use rustok_server::services::{
        app_lifecycle::StopHandle,
        iggy_module_delivery_worker::{
            start_iggy_journal_publisher, start_standalone_iggy_module_delivery,
        },
        notification_outbox_intake_worker::with_notification_event_intake,
    };
    use sea_orm::{ConnectionTrait, DbBackend, PaginatorTrait, Statement};

    const GROUP: &str = "notifications-runtime-guard";
    const TOPIC: &str = "domain";
    const SLOT: &str = "notification_runtime_journal";
    let db =
        sea_orm::Database::connect(std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")?).await?;
    db.execute_unprepared(
        "CREATE TABLE tenants (id UUID PRIMARY KEY);
         CREATE TABLE users (
             id UUID PRIMARY KEY,
             tenant_id UUID NOT NULL REFERENCES tenants(id),
             UNIQUE (tenant_id, id)
         )",
    )
    .await?;
    let schema = SchemaManager::new(&db);
    for migration in NotificationsModule.migrations() {
        migration.up(&schema).await?;
    }
    EventEvidenceMigration.up(&schema).await?;
    JournalCheckpointMigration.up(&schema).await?;
    db.execute_unprepared("CREATE PUBLICATION notification_runtime_journal")
        .await?;
    db.execute_unprepared(
        "SELECT pg_catalog.pg_create_logical_replication_slot('notification_runtime_journal', 'pgoutput')",
    ).await?;
    let database: String = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT current_database() AS database",
        ))
        .await?
        .ok_or("expected the writer database name")?
        .try_get("", "database")?;
    let mut replication = ReplicationConfig::new(
        std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_HOST")?,
        std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_USER")?,
        std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_PASSWORD").unwrap_or_default(),
        database,
        SLOT,
        SLOT,
    );
    replication.port = std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_PORT")?.parse()?;
    let journal = Arc::new(PostgresJournalTransport::new(
        db.clone(),
        PostgresEventJournal::new(SLOT)?,
    )?);
    journal.initialize_checkpoint(SLOT).await?;
    let events = TransactionalEventBus::new(journal.clone());

    let config = iggy_fixture_config()?;

    let broker = Arc::new(IggyTransport::new(config).await?);
    let stop = StopHandle::new().0;
    let mut publisher_task = None;
    let mut consumer_worker = None;
    let unavailable = Arc::new(AtomicBool::new(true));
    let listeners = EventBus::new();
    let mut dispatcher = EventDispatcher::new(listeners.clone());
    let fail = unavailable.clone();
    dispatcher.register(HandlerBuilder::new(
        "notification downstream probe",
        |event: &DomainEvent| matches!(event, DomainEvent::ForumTopicCreated { .. }),
        move |_envelope: EventEnvelope| {
            let fail = fail.clone();
            async move {
                if fail.load(Ordering::SeqCst) {
                    return Err(rustok_core::Error::External(
                        "downstream unavailable".into(),
                    ));
                }
                Ok(())
            }
        },
    ));
    let dispatcher = dispatcher.start_with_contract_delivery()?;
    let result = async {
        let tenant_id = Uuid::new_v4();
        let topic_id = Uuid::new_v4();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO tenants(id) VALUES ($1)",
            [tenant_id.into()],
        ))
        .await?;
        let event = EventEnvelope::new(
            tenant_id,
            None,
            DomainEvent::ForumTopicCreated {
                topic_id,
                category_id: Uuid::new_v4(),
                author_id: None,
                locale: "ru".to_string(),
            },
        );
        let id = event.id;
        let intake_db = db.clone();
        consumer_worker = Some(
            start_standalone_iggy_module_delivery(
                db.clone(),
                broker.clone(),
                GROUP.into(),
                listeners.clone(),
                move |target| with_notification_event_intake(intake_db.clone(), target),
                stop.subscribe(),
            )
            .await?,
        );
        let worker = consumer_worker
            .as_ref()
            .expect("registered Iggy module delivery");
        assert!(worker.is_ready());
        let publisher = start_iggy_journal_publisher(
            journal.clone(),
            replication,
            broker.clone(),
            NonZeroUsize::new(16).unwrap(),
            Duration::from_millis(40),
            stop.subscribe(),
        )
        .await?;
        assert!(publisher.is_ready());
        publisher_task = Some(publisher);
        let rolled_back = db.begin().await?;
        let mut cancelled = event.clone();
        cancelled.id = Uuid::new_v4();
        cancelled.event = DomainEvent::ForumTopicCreated {
            topic_id: Uuid::new_v4(),
            category_id: Uuid::new_v4(),
            author_id: None,
            locale: "ru".to_owned(),
        };
        events.write_event(&rolled_back, cancelled).await?;
        rolled_back.rollback().await?;
        let txn = db.begin().await?;
        events.write_event(&txn, event).await?;
        txn.commit().await?;
        tokio::time::timeout(Duration::from_secs(10), async {
            while worker.is_ready() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await?;
        assert!(!worker.is_finished());
        assert!(
            broker
                .committed_group_offsets(GROUP, TOPIC)
                .await?
                .is_empty()
        );
        let inbox_before = source_inbox::Entity::find()
            .one(&db)
            .await?
            .expect("intake committed");
        assert_eq!(inbox_before.source_event_id, topic_id);
        unavailable.store(false, Ordering::SeqCst);
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if worker.is_ready()
                    && !broker
                        .committed_group_offsets(GROUP, TOPIC)
                        .await?
                        .is_empty()
                {
                    return Ok::<(), rustok_core::Error>(());
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await??;
        assert_eq!(source_inbox::Entity::find().count(&db).await?, 1);
        let inbox_after = source_inbox::Entity::find()
            .one(&db)
            .await?
            .expect("same inbox row");
        assert_eq!(inbox_after.id, inbox_before.id);
        assert!(
            db.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT to_regclass('sys_events') IS NULL AND EXISTS (
                     SELECT 1 FROM notification_outbox_intake_receipts
                     WHERE outbox_event_id = $1
                 ) AS proved",
                [id.into()],
            ))
            .await?
            .expect("verification query")
            .try_get::<bool>("", "proved")?
        );

        let publisher = publisher_task
            .as_ref()
            .expect("registered Iggy journal publisher");
        let disconnected = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT pg_catalog.pg_terminate_backend(active_pid) AS terminated
             FROM pg_catalog.pg_replication_slots
             WHERE slot_name::text = $1 AND active_pid IS NOT NULL",
                [SLOT.into()],
            ))
            .await?
            .expect("active journal slot");
        assert!(disconnected.try_get::<bool>("", "terminated")?);
        tokio::time::timeout(Duration::from_secs(10), async {
            while publisher.is_ready() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await?;

        let mention = ContractEventEnvelope::new(
            tenant_id,
            None,
            ForumMentionEvent::UserMentionAdded {
                source_kind: "topic".to_string(),
                source_id: topic_id,
                source_revision_id: 2,
                source_locale: "ru".to_string(),
                mentioned_user_id: Uuid::new_v4(),
            },
        )?;
        let txn = db.begin().await?;
        let mention_id = mention.id();
        assert_eq!(
            events.publish_contract_once_in_tx(&txn, mention).await,
            Ok(mention_id)
        );
        txn.commit().await?;
        let mention_completion = Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT partition, first_offset FROM iggy_module_completions
             WHERE consumer_group = $1 AND topic = $2 AND event_id = $3",
            [GROUP.into(), TOPIC.into(), mention_id.into()],
        );
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if publisher.is_ready()
                    && let Some(completion) = db.query_one_raw(mention_completion.clone()).await?
                {
                    let partition = u32::try_from(completion.try_get::<i64>("", "partition")?)?;
                    let offset = u64::try_from(completion.try_get::<i64>("", "first_offset")?)?;
                    if broker
                        .committed_group_offsets(GROUP, TOPIC)
                        .await?
                        .get(&partition)
                        .is_some_and(|ack| *ack >= offset)
                    {
                        assert_eq!(source_inbox::Entity::find().count(&db).await?, 2);
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        })
        .await??;
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    }
    .await;
    stop.stop().await;
    let published = match publisher_task {
        Some(publisher) => {
            let mut task = publisher.into_task();
            match tokio::time::timeout(Duration::from_secs(5), &mut task).await {
                Ok(Ok(result)) => result.map_err(Box::<dyn std::error::Error + Send + Sync>::from),
                Ok(Err(error)) => Err(error.into()),
                Err(error) => {
                    task.abort();
                    Err(error.into())
                }
            }
        }
        None => Ok(()),
    };
    let consumed = async {
        if let Some(worker) = consumer_worker {
            let (mut task, failed) = worker.into_task();
            let stopped = tokio::time::timeout(Duration::from_secs(5), &mut task).await;
            if stopped.is_err() {
                task.abort();
            }
            stopped??;
            if failed.load(Ordering::Acquire) {
                return Err("Iggy module delivery worker failed while closing".into());
            }
        }
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    }
    .await;
    let shutdown = broker.shutdown().await;
    let stopped = dispatcher.stop().await;
    result?;
    published?;
    consumed?;
    shutdown?;
    stopped?;
    Ok(())
}

#[cfg(feature = "mod-notifications")]
fn iggy_fixture_config() -> Result<rustok_iggy::IggyConfig, Box<dyn std::error::Error + Send + Sync>>
{
    use rustok_iggy::{BundledConfig, ExternalConfig, IggyConfig, IggyMode, TopologyConfig};
    let mut config = IggyConfig {
        topology: TopologyConfig {
            stream_name: format!("events-{}", Uuid::new_v4().simple()),
            domain_partitions: 1,
            ..Default::default()
        },
        ..Default::default()
    };
    match std::env::var("RUSTOK_IGGY_JOURNAL_TEST_BUNDLED_EXECUTABLE") {
        Ok(executable) => {
            config.mode = IggyMode::Bundled;
            config.bundled = BundledConfig {
                executable,
                data_dir: std::env::var("RUSTOK_IGGY_JOURNAL_TEST_BUNDLED_DATA_DIR")?,
                tcp_port: std::env::var("RUSTOK_IGGY_JOURNAL_TEST_BUNDLED_TCP_PORT")?.parse()?,
                http_port: 0,
                environment: [
                    ("IGGY_QUIC_ENABLED".into(), "false".into()),
                    ("IGGY_WEBSOCKET_ENABLED".into(), "false".into()),
                ]
                .into(),
                ..Default::default()
            };
        }
        Err(std::env::VarError::NotPresent) => {
            config.mode = IggyMode::External;
            config.external = ExternalConfig {
                addresses: vec![std::env::var("RUSTOK_IGGY_JOURNAL_TEST_BROKER")?],
                ..Default::default()
            };
        }
        Err(error) => return Err(error.into()),
    }

    Ok(config)
}

async fn install_event_runtime_schema(db: &sea_orm::DatabaseConnection) {
    let schema = SchemaManager::new(db);
    // The server relay projects artifact subscriptions before local delivery.
    let artifact_schema = [
        "m20260711_000001_module_artifact_installations",
        "m20260713_000002_module_artifact_admissions",
        "m20260715_000006_module_artifact_uninstall_operations",
        "m20260716_000009_artifact_tenant_lifecycle",
    ];
    let mut installed = 0;
    for migration in rustok_modules::migrations::migrations() {
        if artifact_schema.contains(&migration.name()) {
            migration.up(&schema).await.unwrap();
            installed += 1;
        }
    }
    assert_eq!(installed, artifact_schema.len());
    let profile_migration = rustok_migrations::SqliteTestMigrator::migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20260723_000001_create_event_delivery_settings")
        .expect("event delivery settings migration");
    profile_migration.up(&schema).await.unwrap();
}

#[tokio::test]
async fn iggy_profile_refuses_sqlite_without_starting_outbox_or_iggy() {
    use rustok_server::common::settings::IggyJournalSettings;
    let db = setup_test_db().await;
    install_event_runtime_schema(&db).await;
    let mut settings = RustokSettings::default();
    settings.events.delivery_profile = EventDeliveryProfile::Iggy;
    settings.events.iggy_journal = Some(IggyJournalSettings {
        host: "localhost".into(),
        port: 5432,
        database: "rustok".into(),
        user: "journal".into(),
        password_env: None,
        slot: "rustok_events".into(),
        publication: "rustok_events".into(),
        tls_ca_file: None,
        disable_tls: false,
        required_consumer_groups: Default::default(),
    });
    let ctx = ServerRuntimeContext::new(db, settings);
    ctx.shared_insert(rustok_core::ModuleRegistry::new());
    ctx.shared_insert(rustok_events_module::EventModuleSelection::from_slugs([
        "iggy_connector",
    ]));
    rustok_server::services::iggy_connector_settings_service::select_connector_settings(&ctx);
    ctx.shared_insert(rustok_cache::CacheService::from_url(None));
    let outbound = event_bus_from_context(&ctx);
    let tenant_id = Uuid::new_v4();
    assert!(
        outbound
            .publish_envelope(EventEnvelope::new(
                tenant_id,
                None,
                DomainEvent::TenantUpdated { tenant_id },
            ))
            .is_err()
    );
    let error = build_event_runtime(&ctx)
        .await
        .err()
        .expect("SQLite must refuse the Iggy profile");
    assert!(error.to_string().contains("requires PostgreSQL"));
    assert!(!ctx.shared_contains::<Arc<EventRuntime>>());
    assert!(!ctx.shared_contains::<Arc<rustok_iggy::IggyTransport>>());
    assert!(!ctx.shared_contains::<OutboxRelayWorkerHandle>());
    assert_eq!(
        transactional_event_bus_from_context(&ctx).reliability_level(),
        None
    );
}

#[cfg(feature = "mod-notifications")]
#[tokio::test]
#[ignore = "requires one fresh PostgreSQL database and a dedicated Iggy stream"]
async fn configured_iggy_profile_starts_and_delivers_without_outbox()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    check_configured_iggy_profile(false, false).await
}

#[cfg(feature = "mod-notifications")]
#[tokio::test]
#[ignore = "requires one fresh PostgreSQL database and a dedicated Iggy stream"]
async fn drained_iggy_profile_returns_to_outbox()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    check_configured_iggy_profile(true, false).await
}

#[cfg(feature = "mod-notifications")]
#[tokio::test]
#[ignore = "requires one fresh PostgreSQL database and a dedicated Iggy stream"]
async fn configured_iggy_delivers_sales_channel_to_index_without_outbox()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    check_configured_iggy_profile(false, true).await
}

#[cfg(feature = "mod-notifications")]
async fn check_configured_iggy_profile(
    reverse: bool,
    check_sales_channel: bool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use rustok_iggy::{
        IggyTransport,
        migrations::journal_migrations,
        postgres_journal::{PostgresEventJournal, PostgresJournalTransport},
        producer::event_topic,
    };
    use rustok_outbox::idempotency::{self, Admission, OwnerOperationScope};
    use rustok_server::common::settings::IggyJournalSettings;
    use rustok_server::services::app_lifecycle::{
        OutboxRetentionWorkerHandle, OwnerReceiptRetentionWorkerHandle,
    };
    use rustok_server::services::event_delivery_settings_service::{
        EventDeliverySettingsError, EventDeliverySettingsService,
    };
    use rustok_server::services::iggy_module_delivery_worker::{
        IggyJournalPublisherConfig, IggyJournalPublisherHandle, IggyModuleDeliveryWorkerHandle,
    };
    use sea_orm::{ConnectionTrait, DbBackend, Statement};

    const SLOT: &str = "rustok_runtime_journal";
    let db =
        sea_orm::Database::connect(std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")?).await?;
    install_event_runtime_schema(&db).await;
    let schema = SchemaManager::new(&db);
    for migration in rustok_iggy_connector::migrations::migrations() {
        migration.up(&schema).await?;
    }
    for migration in journal_migrations() {
        migration.up(&schema).await?;
    }
    if reverse {
        SysEventsMigration.up(&schema).await?;
    } else {
        rustok_outbox::migration::prepare_owner_operation_receipt_schema(&schema).await?;
        assert!(!schema.has_table("sys_events").await?);
    }
    db.execute_unprepared("CREATE PUBLICATION rustok_runtime_journal")
        .await?;
    db.execute_unprepared("SELECT pg_catalog.pg_create_logical_replication_slot('rustok_runtime_journal', 'pgoutput')").await?;
    let database: String = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT current_database() AS database",
        ))
        .await?
        .ok_or("writer database name")?
        .try_get("", "database")?;
    let mut settings = RustokSettings::default();
    settings.events.iggy = iggy_fixture_config()?;
    settings.events.iggy_journal = Some(IggyJournalSettings {
        host: std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_HOST")?,
        port: std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_PORT")?.parse()?,
        database,
        user: std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_USER")?,
        password_env: std::env::var_os("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_PASSWORD")
            .map(|_| "RUSTOK_IGGY_JOURNAL_TEST_DATABASE_PASSWORD".into()),
        slot: SLOT.into(),
        publication: SLOT.into(),
        tls_ca_file: None,
        disable_tls: true,
        required_consumer_groups: if reverse {
            [("system".into(), vec!["fixture-required".into()])].into()
        } else {
            Default::default()
        },
    });
    settings.runtime.background_workers.seo_bulk_enabled = false;
    settings.runtime.background_workers.seo_sitemap_enabled = false;
    settings.runtime.background_workers.seo_index_repair_enabled = false;
    settings.runtime.background_workers.auth_retention_enabled = false;
    let ctx = ServerRuntimeContext::new(db.clone(), settings);
    ctx.shared_insert(rustok_core::ModuleRegistry::new());
    ctx.shared_insert(rustok_events_module::EventModuleSelection::from_slugs([
        "iggy_connector",
    ]));
    rustok_server::services::iggy_connector_settings_service::select_connector_settings(&ctx);
    ctx.shared_insert(rustok_cache::CacheService::from_url(None));
    ctx.shared_insert(rustok_storage::StorageRuntime::in_memory());
    let outbound = event_bus_from_context(&ctx);

    let operator = Uuid::new_v4();
    let before = EventDeliverySettingsService::configuration(&ctx)
        .await
        .map_err(|error| error.to_string())?;
    assert!(!before.iggy_journal_ready);
    assert!(matches!(
        EventDeliverySettingsService::save_profile(&ctx, EventDeliveryProfile::Iggy, operator)
            .await,
        Err(EventDeliverySettingsError::JournalUnavailable)
    ));
    assert_eq!(
        EventDeliverySettingsService::desired_profile(&ctx)
            .await
            .map_err(|error| error.to_string())?,
        EventDeliveryProfile::Outbox
    );
    PostgresJournalTransport::new(db.clone(), PostgresEventJournal::new(SLOT)?)?
        .initialize_checkpoint(SLOT)
        .await?;

    let event = EventEnvelope::new(
        Uuid::new_v4(),
        None,
        DomainEvent::UserLoggedIn {
            user_id: Uuid::new_v4(),
        },
    );
    let writer = DatabaseEventWriter::new(db.clone());
    let iggy_event_id = event.id;
    let unavailable = "broker route is not admitted";
    let publisher_error = database_publisher(&db)
        .await
        .err()
        .ok_or("Events resolved a publisher before broker admission")?;
    assert!(publisher_error.to_string().contains(unavailable));
    let txn = db.begin().await?;
    let write_error = writer
        .write_event(&txn, event.clone())
        .await
        .expect_err("Events wrote through an unadmitted checkpoint");
    txn.rollback().await?;
    assert!(write_error.to_string().contains(unavailable));

    let runtime_error = build_event_runtime(&ctx)
        .await
        .err()
        .ok_or("server started Outbox with an unadmitted Iggy checkpoint")?;
    assert!(runtime_error.to_string().contains(unavailable));
    assert_eq!(
        transactional_event_bus_from_context(&ctx).reliability_level(),
        None
    );

    EventDeliverySettingsService::save_profile(&ctx, EventDeliveryProfile::Iggy, operator)
        .await
        .map_err(|error| error.to_string())?;
    let configured = EventDeliverySettingsService::configuration(&ctx)
        .await
        .map_err(|error| error.to_string())?;
    assert!(configured.iggy_journal_ready && configured.iggy_configured);
    assert_eq!(configured.active_profile, EventDeliveryProfile::Outbox);
    assert_eq!(configured.desired_profile, EventDeliveryProfile::Iggy);

    let runtime = build_event_runtime(&ctx).await?;
    assert_eq!(runtime.delivery_profile, EventDeliveryProfile::Iggy);
    assert_eq!(
        runtime.transport.reliability_level(),
        ReliabilityLevel::Streaming
    );
    assert_eq!(
        transactional_event_bus_from_context(&ctx).reliability_level(),
        Some(ReliabilityLevel::Streaming)
    );
    assert!(runtime.relay_config.is_none() && runtime.outbox_retention.is_none());
    assert!(runtime.owner_receipt_retention.is_some());
    let (sent, mut received) = tokio::sync::mpsc::unbounded_channel();
    let mut dispatcher = EventDispatcher::new(runtime.listener_bus.clone());
    dispatcher.register(HandlerBuilder::new(
        "receive committed user login",
        |event: &DomainEvent| matches!(event, DomainEvent::UserLoggedIn { .. }),
        move |envelope: EventEnvelope| {
            let sent = sent.clone();
            async move {
                sent.send(envelope.id)
                    .map_err(|error| rustok_core::Error::External(error.to_string()))
            }
        },
    ));
    let sales_channel_tenant = if check_sales_channel {
        Some(install_sales_channel_index_listener(&db, &mut dispatcher).await?)
    } else {
        None
    };
    let dispatcher = dispatcher.start_with_contract_delivery()?;
    let result = async {
        connect_runtime_workers_with_runtime(ctx.clone()).await?;
        assert!(!ctx.shared_contains::<OutboxRetentionWorkerHandle>());
        assert!(ctx.shared_contains::<OwnerReceiptRetentionWorkerHandle>());
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let policy = db.query_one_raw(Statement::from_string(
                    DbBackend::Postgres,
                    "SELECT retention_ms FROM outbox_owner_receipt_retention_policy WHERE id = 1 AND bound = 1",
                )).await?;
                if let Some(policy) = policy {
                    let window = chrono::Duration::days(90).num_milliseconds();
                    assert_eq!(policy.try_get::<i64>("", "retention_ms")?, window);
                    break Ok::<(), sea_orm::DbErr>(());
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await??;
        assert!(matches!(
            EventDeliverySettingsService::save_profile(
                &ctx,
                EventDeliveryProfile::Outbox,
                operator
            )
            .await,
            Err(EventDeliverySettingsError::ReverseCutoverRequired)
        ));
        assert!(
            ctx.shared_map::<IggyJournalPublisherHandle, _>(IggyJournalPublisherHandle::is_ready)
                .unwrap_or(false)
        );
        assert!(
            ctx.shared_map::<IggyModuleDeliveryWorkerHandle, _>(
                IggyModuleDeliveryWorkerHandle::is_ready
            )
            .unwrap_or(false)
        );
        assert!(!ctx.shared_contains::<OutboxRelayWorkerHandle>());
        // Observe the actual journal worker's broker; Events no longer publishes a
        // standalone transport handle in the server context.
        let broker = ctx
            .shared_get::<IggyJournalPublisherConfig>()
            .ok_or("configured Iggy journal publisher")?
            .broker;

        let id = event.id;
        let topic = event_topic(event.event.event_type());
        let (delivery, publisher) = database_publisher(&db).await?;
        assert_eq!(delivery, ReliabilityLevel::Streaming);

        if !reverse && !check_sales_channel {
            drop(event_bus_from_context(&ctx));
            let notification = EventEnvelope::new(
                Uuid::new_v4(),
                None,
                DomainEvent::UserLoggedIn { user_id: Uuid::new_v4() },
            );
            let notification_id = notification.id;
            outbound.publish_envelope(notification)?;
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(10), received.recv()).await?,
                Some(notification_id),
            );
        }

        let txn = db.begin().await?;
        publisher.write_event(&txn, event.clone()).await?;
        txn.rollback().await?;
        let publication = Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT 1 FROM iggy_event_publications WHERE event_id = $1",
            [id.into()],
        );
        assert!(db.query_one_raw(publication).await?.is_none());

        let scope = OwnerOperationScope::Tenant(event.tenant_id);
        let operation = "record_login";
        let key = id.to_string();
        let admit = || idempotency::admit(&db, scope, "auth", &key, operation, &id);
        let Admission::Run(lease) = admit().await? else {
            return Err("fresh owner operation must obtain a receipt lease".into());
        };
        let txn = db.begin().await?;
        writer.write_event(&txn, event).await?;
        idempotency::complete(&txn, lease, &id).await?;
        txn.commit().await?;
        let Admission::Replay(receipt) = admit().await? else {
            return Err("committed owner operation must replay its receipt".into());
        };
        assert_eq!(serde_json::from_value::<Uuid>(receipt)?, id);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(10), received.recv()).await?,
            Some(id)
        );
        let completion = Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT consumer_group, partition, first_offset FROM iggy_module_completions
             WHERE topic = $1 AND event_id = $2",
            [topic.to_owned().into(), id.into()],
        );
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(row) = db.query_one_raw(completion.clone()).await? {
                    let group: String = row.try_get("", "consumer_group")?;
                    let partition = u32::try_from(row.try_get::<i64>("", "partition")?)?;
                    let offset = u64::try_from(row.try_get::<i64>("", "first_offset")?)?;
                    if broker
                        .committed_group_offsets(&group, topic)
                        .await?
                        .get(&partition)
                        .is_some_and(|committed| *committed >= offset)
                    {
                        return Ok::<(), Box<dyn std::error::Error + Send + Sync>>(());
                    }
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await??;
        if let Some(tenant_id) = sales_channel_tenant {
            let service = rustok_channel::ChannelService::for_mutation(
                db.clone(),
                Some(rustok_channel::SalesChannelIndexEventWriter(publisher.clone())),
            );
            let channel = service.create_channel(rustok_channel::CreateChannelInput {
                tenant_id,
                slug: "iggy-sales-channel".into(),
                name: "Iggy SalesChannel".into(),
                settings: None,
            }).await?;
            // Creating the first channel also promotes it to the tenant's
            // default. That owner's write advances the revision before publishing.
            let owner = db.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT index_revision, is_default FROM channels WHERE tenant_id = $1 AND id = $2",
                [tenant_id.into(), channel.id.into()],
            )).await?.ok_or("SalesChannel owner row missing")?;
            let owner_revision: i64 = owner.try_get("", "index_revision")?;
            assert!(owner.try_get::<bool>("", "is_default")? && owner_revision > 1);
            let refresh_topic = event_topic(rustok_events::SALES_CHANNEL_INDEX_REFRESH_EVENT_TYPE);
            let receipt = Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT completion.consumer_group, completion.partition, completion.first_offset
                 FROM iggy_module_completions completion
                 JOIN iggy_event_publications publication ON publication.event_id = completion.event_id
                 WHERE completion.topic = $1 AND completion.event_id <> $2",
                [refresh_topic.to_owned().into(), iggy_event_id.into()],
            );
            let indexed = Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT CAST(source_version AS BIGINT) AS revision, is_deleted
                 FROM index_entities WHERE tenant_id = $1 AND entity_id = $2
                 AND module_name = 'rustok-channel' AND entity_name = 'sales_channel'
                 AND schema_version = 1 AND locale_key = ''",
                [tenant_id.into(), channel.id.into()],
            );
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    if let Some(row) = db.query_one_raw(receipt.clone()).await? {
                        let index_row = db.query_one_raw(indexed.clone()).await?
                            .ok_or("module delivery completed before the SalesChannel Index mutation")?;
                        assert_eq!(index_row.try_get::<i64>("", "revision")?, owner_revision,
                            "SalesChannel completion must cover the committed owner revision");
                        assert!(!index_row.try_get::<bool>("", "is_deleted")?);
                        let group: String = row.try_get("", "consumer_group")?;
                        let partition = u32::try_from(row.try_get::<i64>("", "partition")?)?;
                        let offset = u64::try_from(row.try_get::<i64>("", "first_offset")?)?;
                        if broker.committed_group_offsets(&group, refresh_topic).await?
                            .get(&partition)
                            .is_some_and(|committed| *committed >= offset)
                        {
                            break Ok::<(), Box<dyn std::error::Error + Send + Sync>>(());
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }).await??;
        }
        if measure_delivery_enabled() {
            let (ids, started) =
                measure_delivery(&db, runtime.transport.as_ref(), &mut received).await?;
            tokio::time::timeout(Duration::from_secs(30), async {
                loop {
                    let rows = db
                        .query_all_raw(Statement::from_sql_and_values(
                            DbBackend::Postgres,
                            "SELECT consumer_group, partition, MAX(first_offset) AS tail,
                                    COUNT(*) AS completed
                             FROM iggy_module_completions
                             WHERE topic = $1 AND event_id = ANY($2::uuid[])
                             GROUP BY consumer_group, partition",
                            [topic.to_owned().into(), ids.clone().into()],
                        ))
                        .await?;
                    let mut settled = 0;
                    for row in rows {
                        let group: String = row.try_get("", "consumer_group")?;
                        let partition = u32::try_from(row.try_get::<i64>("", "partition")?)?;
                        let tail = u64::try_from(row.try_get::<i64>("", "tail")?)?;
                        if broker
                            .committed_group_offsets(&group, topic)
                            .await?
                            .get(&partition)
                            .is_some_and(|committed| *committed >= tail)
                        {
                            settled += usize::try_from(row.try_get::<i64>("", "completed")?)?;
                        }
                    }
                    if settled == ids.len() {
                        return Ok::<(), Box<dyn std::error::Error + Send + Sync>>(());
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await??;
            tracing::info!(
                "delivery benchmark Iggy: {} events, {:.3} s through acknowledgement",
                ids.len(),
                started.elapsed().as_secs_f64()
            );
        }
        if reverse {
            assert!(SysEvents::find_by_id(iggy_event_id).one(&db).await?.is_none());
            let transport = PostgresJournalTransport::new(db.clone(), PostgresEventJournal::new(SLOT)?)?;
            let through = transport.begin_drain(SLOT).await?;
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    if transport.drain_status(SLOT).await?.is_some_and(|status| status.wal_confirmed()) {
                        return Ok::<(), rustok_core::Error>(());
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }).await??;
            assert!(matches!(EventDeliverySettingsService::save_profile(&ctx, EventDeliveryProfile::Outbox, operator).await,
                Err(EventDeliverySettingsError::ReverseCutoverRequired)));
            assert!(!PostgresEventJournal::is_retired(&db).await?);
            broker.open_persistent_contract_consumer_group("fixture-required", "system")
                .await?.shutdown().await?;
            rustok_outbox::migration::drop_outbox_consumer_completions(&schema).await?;
            assert!(matches!(EventDeliverySettingsService::save_profile(&ctx, EventDeliveryProfile::Outbox, operator).await,
                Err(EventDeliverySettingsError::ReverseCutoverRequired)));
            assert!(!PostgresEventJournal::is_retired(&db).await?);
            assert_eq!(EventDeliverySettingsService::desired_profile(&ctx).await.map_err(|error| error.to_string())?, EventDeliveryProfile::Iggy);
            rustok_outbox::migration::create_outbox_consumer_completions(&schema).await?;

            let relay_policy = Statement::from_string(
                DbBackend::Postgres,
                "SELECT claim_ttl_ms FROM outbox_execution_policy WHERE id = 1",
            );
            db.execute_unprepared(
                "CREATE FUNCTION reject_outbox_profile_fixture() RETURNS trigger LANGUAGE plpgsql AS $$
                 BEGIN IF NEW.profile = 'outbox' THEN RAISE EXCEPTION 'fixture profile failure'; END IF;
                 RETURN NEW; END $$;
                 CREATE TRIGGER reject_outbox_profile_fixture BEFORE INSERT OR UPDATE ON event_delivery_settings
                 FOR EACH ROW EXECUTE FUNCTION reject_outbox_profile_fixture();"
            ).await?;
            assert!(matches!(EventDeliverySettingsService::save_profile(&ctx, EventDeliveryProfile::Outbox, operator).await,
                Err(EventDeliverySettingsError::Database(error)) if error.to_string().contains("fixture profile failure")));
            assert!(!PostgresEventJournal::is_retired(&db).await?);
            assert_eq!(transport.drain_status(SLOT).await?.ok_or("persisted drain")?.through, through);
            assert_eq!(EventDeliverySettingsService::desired_profile(&ctx).await.map_err(|error| error.to_string())?, EventDeliveryProfile::Iggy);
            db.execute_unprepared(
                "CREATE OR REPLACE FUNCTION reject_outbox_profile_fixture() RETURNS trigger LANGUAGE plpgsql AS $$
                 BEGIN IF NEW.profile = 'outbox' THEN RETURN NULL; END IF;
                 RETURN NEW; END $$;"
            ).await?;
            assert!(matches!(EventDeliverySettingsService::save_profile(&ctx, EventDeliveryProfile::Outbox, operator).await,
                Err(EventDeliverySettingsError::Database(_))));
            assert!(!PostgresEventJournal::is_retired(&db).await?);
            let policy = db.query_one_raw(relay_policy.clone()).await?.ok_or("missing relay policy")?;
            assert_eq!(policy.try_get::<Option<i64>>("", "claim_ttl_ms")?, None);
            db.execute_unprepared("DROP TRIGGER reject_outbox_profile_fixture ON event_delivery_settings; DROP FUNCTION reject_outbox_profile_fixture()")
                .await?;
            EventDeliverySettingsService::save_profile(&ctx, EventDeliveryProfile::Outbox, operator)
                .await.map_err(|error| error.to_string())?;
            assert!(PostgresEventJournal::is_retired(&db).await?);
            let policy = db.query_one_raw(relay_policy).await?.ok_or("missing relay policy")?;
            assert_eq!(policy.try_get::<i64>("", "claim_ttl_ms")?, i64::try_from(ctx.settings().events.relay_claim_ttl_ms)?);
            EventDeliverySettingsService::save_profile(&ctx, EventDeliveryProfile::Outbox, operator)
                .await.map_err(|error| error.to_string())?;
            let retirement = db.query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT drain_lsn::text AS boundary, actor FROM iggy_journal_retirement WHERE singleton",
            )).await?.ok_or("retirement evidence")?;
            assert_eq!(retirement.try_get::<String>("", "boundary")?, through.to_string());
            assert_eq!(retirement.try_get::<Uuid>("", "actor")?, operator);
            assert!(transport.cancel_drain(SLOT, through).await.is_err());
            assert!(matches!(EventDeliverySettingsService::save_profile(&ctx, EventDeliveryProfile::Iggy, operator).await,
                Err(EventDeliverySettingsError::JournalUnavailable)));
            assert!(runtime.transport.publish(EventEnvelope::new(Uuid::new_v4(), None, DomainEvent::UserLoggedIn { user_id: Uuid::new_v4() })).await.is_err());
            assert_eq!(database_publisher(&db).await?.0, ReliabilityLevel::Outbox);
            assert!(matches!(received.try_recv(), Err(tokio::sync::mpsc::error::TryRecvError::Empty)));
        } else {
            assert!(!schema.has_table("sys_events").await?);
        }
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    }
    .await;
    let shutdown = shutdown_runtime_workers(&ctx).await;
    let listeners_stopped = dispatcher.stop().await;
    result?;
    shutdown?;
    listeners_stopped?;
    assert!(!ctx.shared_contains::<OwnerReceiptRetentionWorkerHandle>());
    if reverse {
        let restarted = ServerRuntimeContext::new(db.clone(), ctx.settings().clone());
        restarted.shared_insert(rustok_cache::CacheService::from_url(None));
        let runtime = build_event_runtime(&restarted).await?;
        assert_eq!(runtime.delivery_profile, EventDeliveryProfile::Outbox);
        assert!(!restarted.shared_contains::<Arc<IggyTransport>>());
        let (sent, mut received) = tokio::sync::mpsc::unbounded_channel();
        let mut dispatcher = EventDispatcher::new(runtime.listener_bus.clone());
        dispatcher.register(HandlerBuilder::new(
            "receive login after returning to Outbox",
            |event: &DomainEvent| matches!(event, DomainEvent::UserLoggedIn { .. }),
            move |envelope: EventEnvelope| {
                let sent = sent.clone();
                async move {
                    sent.send(envelope.id)
                        .map_err(|error| rustok_core::Error::External(error.to_string()))
                }
            },
        ));
        let dispatcher = dispatcher.start_with_contract_delivery()?;
        let event = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        let txn = db.begin().await?;
        writer.write_event(&txn, event.clone()).await?;
        txn.commit().await?;
        assert!(SysEvents::find_by_id(event.id).one(&db).await?.is_some());
        assert!(
            SysEvents::find_by_id(iggy_event_id)
                .one(&db)
                .await?
                .is_none()
        );
        let relay = &runtime
            .relay_config
            .as_ref()
            .ok_or("Outbox relay after restart")?
            .relay;
        assert_eq!(relay.process_pending_once(Some(1)).await?, 1);
        assert_eq!(received.try_recv()?, event.id);
        assert_eq!(relay.process_pending_once(Some(1)).await?, 0);
        dispatcher.stop().await?;
        shutdown_runtime_workers(&restarted).await?;
    }
    Ok(())
}

#[cfg(feature = "mod-notifications")]
async fn install_sales_channel_index_listener(
    db: &sea_orm::DatabaseConnection,
    dispatcher: &mut EventDispatcher,
) -> Result<Uuid, Box<dyn std::error::Error + Send + Sync>> {
    use rustok_core::{
        MigrationSource, ModuleEventListenerContext, ModuleEventListenerRegistry, ModuleRegistry,
        RusToKModule,
    };
    use rustok_index::{
        IndexModule, PostgresSchemaRegistrationStore, SharedIndexSchemaRegistry,
        materialize_index_source_registry, materialize_postgres_index_sources,
    };
    use sea_orm::{ConnectionTrait, DbBackend, Statement};
    let manager = SchemaManager::new(db);
    db.execute_unprepared("CREATE TABLE tenants (id UUID PRIMARY KEY, default_locale VARCHAR(32) NOT NULL DEFAULT 'en'); CREATE TABLE oauth_apps (id UUID PRIMARY KEY, tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE, UNIQUE (tenant_id, id));").await?;
    for migration in rustok_channel::ChannelModule
        .migrations()
        .into_iter()
        .chain(IndexModule.migrations())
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
    let mut extensions = rustok_distribution::build_runtime_extensions(
        &ModuleRegistry::new()
            .register(IndexModule)
            .register(rustok_channel::ChannelModule),
    )?;
    for registered in extensions
        .get::<SharedIndexSchemaRegistry>()
        .ok_or("Index schema registry missing")?
        .registry()
        .iter()
    {
        PostgresSchemaRegistrationStore::new(db.clone())
            .register(tenant, &registered.schema)
            .await?;
    }
    materialize_postgres_index_sources(&mut extensions, db.clone())?;
    extensions.insert(
        materialize_index_source_registry(&extensions)?.ok_or("Index source registry missing")?,
    );
    let mut listeners = ModuleEventListenerRegistry::new();
    IndexModule.register_event_listeners(
        &mut listeners,
        &ModuleEventListenerContext {
            db: db.clone(),
            extensions: &extensions,
        },
    );
    for handler in listeners.into_handlers() {
        dispatcher.register_boxed(handler);
    }
    Ok(tenant)
}

#[tokio::test]
async fn local_outbox_delivers_a_committed_event_to_its_module_handler() {
    use sea_orm::{ColumnTrait, PaginatorTrait, QueryFilter};

    let db = match std::env::var("RUSTOK_OUTBOX_PROFILE_TEST_DATABASE_URL") {
        Ok(url) => sea_orm::Database::connect(url).await.unwrap(),
        Err(std::env::VarError::NotPresent) => setup_test_db().await,
        Err(error) => panic!("invalid Outbox profile test database URL: {error}"),
    };
    let schema = SchemaManager::new(&db);
    SysEventsMigration.up(&schema).await.unwrap();
    install_event_runtime_schema(&db).await;

    let mut settings = RustokSettings::default();
    settings.events.delivery_profile = EventDeliveryProfile::Outbox;
    settings.runtime.background_workers.seo_bulk_enabled = false;
    settings.runtime.background_workers.seo_sitemap_enabled = false;
    settings.runtime.background_workers.seo_index_repair_enabled = false;
    settings.runtime.background_workers.auth_retention_enabled = false;
    let ctx = ServerRuntimeContext::new(db.clone(), settings);
    ctx.shared_insert(rustok_cache::CacheService::from_url(None));
    if measure_delivery_enabled() {
        ctx.shared_insert(rustok_storage::StorageRuntime::in_memory());
    }
    let runtime = build_event_runtime(&ctx).await.unwrap();
    assert_eq!(runtime.delivery_profile, EventDeliveryProfile::Outbox);
    assert!(!ctx.shared_contains::<Arc<rustok_iggy::IggyTransport>>());

    let (sent, mut received) = tokio::sync::mpsc::unbounded_channel();
    let mut dispatcher = EventDispatcher::new(runtime.listener_bus.clone());
    dispatcher.register(HandlerBuilder::new(
        "count local logins",
        |event: &DomainEvent| matches!(event, DomainEvent::UserLoggedIn { .. }),
        move |envelope: EventEnvelope| {
            let sent = sent.clone();
            async move {
                sent.send(envelope.id)
                    .map_err(|error| rustok_core::Error::External(error.to_string()))
            }
        },
    ));
    let dispatcher = dispatcher.start_with_contract_delivery().unwrap();

    let event = EventEnvelope::new(
        Uuid::new_v4(),
        None,
        DomainEvent::UserLoggedIn {
            user_id: Uuid::new_v4(),
        },
    );
    let (delivery, _) = database_publisher(&db).await.unwrap();
    assert_eq!(delivery, ReliabilityLevel::Outbox);
    let publisher = transactional_event_bus_from_context(&ctx);
    assert_eq!(publisher.reliability_level(), Some(delivery));
    let writer = DatabaseEventWriter::new(db.clone());
    let transaction = db.begin().await.unwrap();
    writer
        .write_event(&transaction, event.clone())
        .await
        .unwrap();
    transaction.rollback().await.unwrap();
    assert!(
        SysEvents::find_by_id(event.id)
            .one(&db)
            .await
            .unwrap()
            .is_none()
    );

    let transaction = db.begin().await.unwrap();
    publisher
        .write_event(&transaction, event.clone())
        .await
        .unwrap();
    transaction.commit().await.unwrap();
    let current = SysEvents::find_by_id(event.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.status, SysEventStatus::Pending);
    assert!(matches!(
        received.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));

    let relay = &runtime.relay_config.as_ref().unwrap().relay;
    let run_pass = || {
        relay.process_pending_once(
            rustok_api::PortContext::new(
                "platform",
                rustok_api::PortActor::service("delivery-fixture"),
                "und",
                Uuid::new_v4().to_string(),
            )
            .with_idempotency_key(Uuid::new_v4().to_string())
            .with_deadline(Duration::from_secs(5)),
            rustok_outbox::OutboxRelayRunOnceRequest {
                max_batch_hint: Some(1),
            },
        )
    };
    assert_eq!(run_pass().await.unwrap().claimed_count, 1);
    let current = SysEvents::find_by_id(event.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        current.status,
        SysEventStatus::Dispatched,
        "{:?}",
        current.last_error
    );
    assert_eq!(received.try_recv().unwrap(), event.id);
    assert_eq!(run_pass().await.unwrap().claimed_count, 0);
    assert!(matches!(
        received.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));

    if measure_delivery_enabled() {
        assert_eq!(db.get_database_backend(), sea_orm::DbBackend::Postgres);
        connect_runtime_workers_with_runtime(ctx.clone())
            .await
            .unwrap();
        let (ids, started) = measure_delivery(&db, runtime.transport.as_ref(), &mut received)
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let settled = SysEvents::find()
                    .filter(rustok_outbox::entity::Column::Id.is_in(ids.iter().copied()))
                    .filter(rustok_outbox::entity::Column::Status.eq(SysEventStatus::Dispatched))
                    .count(&db)
                    .await
                    .unwrap();
                if settled == ids.len() as u64 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        tracing::info!(
            "delivery benchmark Outbox: {} events, {:.3} s through acknowledgement",
            ids.len(),
            started.elapsed().as_secs_f64()
        );
    }

    dispatcher.stop().await.unwrap();
    shutdown_runtime_workers(&ctx).await.unwrap();
}

fn measure_delivery_enabled() -> bool {
    std::env::var("RUSTOK_MEASURE_EVENT_DELIVERY").as_deref() == Ok("1")
}

/// Keep workload, connection concurrency and acknowledgement criterion equal across profiles.
async fn measure_delivery(
    db: &sea_orm::DatabaseConnection,
    writer: &dyn rustok_core::EventTransport,
    received: &mut tokio::sync::mpsc::UnboundedReceiver<Uuid>,
) -> Result<(Vec<Uuid>, tokio::time::Instant), Box<dyn std::error::Error + Send + Sync>> {
    use sea_orm::{ConnectionTrait, DbBackend, Statement};
    use std::collections::HashSet;

    const EVENTS: usize = 200;
    db.execute_unprepared("CREATE TABLE delivery_measurement (id uuid PRIMARY KEY)")
        .await?;
    let tenant = Uuid::new_v4();
    let events = (0..EVENTS)
        .map(|_| {
            EventEnvelope::new(
                tenant,
                None,
                DomainEvent::UserLoggedIn {
                    user_id: Uuid::new_v4(),
                },
            )
        })
        .collect::<Vec<_>>();
    let ids = events.iter().map(|event| event.id).collect::<Vec<_>>();
    let mut pending = ids.iter().copied().collect::<HashSet<_>>();
    let start = tokio::time::Instant::now();
    let write = async {
        for batch in events.chunks(4) {
            futures_util::future::try_join_all(batch.iter().cloned().map(|event| async move {
                let txn = db.begin().await?;
                txn.execute_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "INSERT INTO delivery_measurement (id) VALUES ($1)",
                    [event.id.into()],
                ))
                .await?;
                writer.write_root_in_transaction(&txn, event).await?;
                txn.commit().await?;
                Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
            }))
            .await?;
        }
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    };
    let observe = async {
        while !pending.is_empty() {
            let id = received
                .recv()
                .await
                .ok_or("delivery measurement listener closed")?;
            if !pending.remove(&id) {
                return Err("duplicate or unknown event reached the measurement handler".into());
            }
        }
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    };
    tokio::time::timeout(Duration::from_secs(60), async {
        tokio::try_join!(write, observe)
    })
    .await??;
    Ok((ids, start))
}

#[test]
fn event_bus_runtime_is_atomically_owned_and_restartable() {
    let source = include_str!("../src/services/event_bus.rs");

    let lock_registration = source
        .find("shared_get_or_insert_with(EventBusStartLock::default)")
        .expect("event bus startup must register one context-owned start lock");
    let lock_acquisition = source
        .find("let _start_guard = start_lock")
        .expect("event bus startup must acquire the start lock");
    let bus_lookup = source
        .find("shared_get::<SharedEventBus>()")
        .expect("event bus startup must reuse the shared bus");
    assert!(lock_registration < lock_acquisition);
    assert!(lock_acquisition < bus_lookup);

    assert!(source.contains("struct AbortOnDropEventForwarderTask"));
    let forwarder_drop = source
        .split_once("impl Drop for AbortOnDropEventForwarderTask")
        .and_then(|(_, tail)| tail.split_once("pub struct EventForwarderHandle"))
        .expect("an owned forwarder must abort its task when dropped")
        .0;
    assert!(forwarder_drop.contains("task.abort();"));
    assert!(source.contains("pub fn is_running(&self) -> bool"));
    assert!(source.contains("Event forwarder stopped; replacing supervised runtime"));

    assert!(source.contains("async fn supervise_event_forwarder"));
    assert!(source.contains(".catch_unwind()"));
    assert!(source.contains("Event forwarder panicked; restarting"));
    assert!(source.contains("Event forwarder exited unexpectedly; restarting"));
    assert!(source.contains("EVENT_FORWARDER_RESTART_DELAY"));
    assert!(source.contains("Failed to persist domain event; retrying the same envelope"));
    assert!(source.contains("\"server_event_forwarder\""));
    assert!(source.contains("\"publish\""));

    assert!(!source.contains("EventForwarderHandle {\n        _handle:"));
}

#[test]
fn configured_event_runtime_is_published_before_dispatcher_startup() {
    let factory = include_str!("../src/services/event_transport_factory.rs");
    let owner =
        include_str!("../../../crates/modules/rustok-events-module/src/runtime_preparation.rs");
    let bootstrap = include_str!("../src/services/app_runtime.rs");
    let accessor = include_str!("../src/services/event_bus.rs");
    let publisher =
        include_str!("../../../crates/modules/rustok-events-module/embedded/src/publisher.rs");
    assert!(accessor.contains(".map(TransactionalEventBus::new_strict)"));
    assert!(publisher.contains("Ok((delivery, TransactionalEventBus::new_strict(transport)))"));

    let (build, publication) = factory
        .split_once("\nfn publish_event_runtime(")
        .expect("event runtime factory must have a fenced publication path");
    let publish_call = build
        .rfind("if !publish_event_runtime(")
        .expect("factory must publish before reporting success");
    let factory_return = build
        .rfind("Ok(runtime)")
        .expect("successful factory return");
    assert!(publish_call < factory_return);

    let (publication, _) = publication
        .split_once("\nfn prepare_delivery_effects(")
        .expect("event runtime publication path");
    let gate = publication
        .find("DirectWorkerRegistrationLock::ensure(ctx)")
        .expect("publication must use the shutdown registration gate");
    let stop = publication
        .find("if stop.is_stopping()")
        .expect("stop check");
    let connector = publication
        .find("registration.publish(ctx)")
        .expect("connector must be registered before publishing the runtime");
    let graph = publication
        .find("ctx.shared_insert(Arc::new(runtime.clone()))")
        .expect("event runtime must be registered");
    assert!(gate < stop && stop < connector && connector < graph);

    let shutdown = include_str!("../src/services/app_lifecycle.rs");
    assert!(shutdown.contains("event_runtime.shutdown_transport()"));
    assert!(build.contains("rustok_events_module::prepare_event_graph("));
    assert!(!build.contains("match delivery_profile"));
    assert!(!build.contains("IggyTransport"));
    assert!(!build.contains("local_outbox_relay("));
    assert!(owner.contains("crate::open_iggy_transport_with_cleanup_evidence("));
    assert!(owner.contains("crate::close_iggy_transport(&broker)"));
    assert!(owner.contains("compensate(error, graph.abort())"));
    assert!(owner.contains("IggyTransportOpenError::CleanupFailed("));
    assert!(owner.contains("IggyTransportOpenError::CleanupTimedOut"));
    assert!(build.contains("record_startup_cleanup_failure(ctx, failure)"));
    assert!(build.contains("ctx.shared_insert_event_resource(resource)"));
    assert!(owner.contains("resources.push(Arc::new(module_delivery))"));
    assert!(
        owner.contains("resources: vec![Arc::new(module_delivery), Arc::new(journal_publisher)]")
    );
    let events = include_str!("../../../crates/modules/rustok-events-module/src/event_runtime.rs");
    let admit = events
        .split_once("async fn open_admitted_iggy_transport<")
        .and_then(|(_, tail)| {
            tail.split_once("pub async fn open_iggy_transport_with_cleanup_evidence(")
        })
        .expect("Events owns connector admission and unpublished cleanup")
        .0;
    let precheck = admit.find("may_admit_next_worker_operation(stop)").unwrap();
    let connect = admit.find("open().await?").unwrap();
    let postcheck = admit
        .rfind("may_admit_next_worker_operation(stop)")
        .unwrap();
    let cleanup = admit
        .find("settle_unpublished_iggy_close(close(broker), grace).await?")
        .unwrap();
    assert!(precheck < connect && connect < postcheck && postcheck < cleanup);

    let open = events
        .split_once("pub async fn open_iggy_transport_with_cleanup_evidence(")
        .and_then(|(_, tail)| tail.split_once("pub async fn open_iggy_transport("))
        .unwrap()
        .0;
    assert!(open.contains("open_admitted_iggy_transport("));
    assert!(open.contains("IggyTransport::new_with_cleanup_evidence(config)"));
    assert!(open.contains("close_iggy_transport(&broker).await"));
    let close = events
        .split_once("async fn settle_unpublished_iggy_close(")
        .and_then(|(_, tail)| tail.split_once("async fn open_admitted_iggy_transport<"))
        .unwrap()
        .0;
    assert!(close.contains("tokio::time::timeout(grace, close).await"));
    assert!(close.contains("IggyTransportOpenError::CleanupFailed(error)"));
    assert!(close.contains("IggyTransportOpenError::CleanupTimedOut"));

    let build = bootstrap
        .find("build_event_runtime(&runtime_ctx).await?")
        .expect("bootstrap must build the event runtime before listener startup");
    let dispatcher = bootstrap
        .find("spawn_module_event_dispatcher(&runtime_ctx")
        .expect("bootstrap must start the module dispatcher");
    let extensions = bootstrap
        .find(
            "let runtime_extensions = materialize_prepared_runtime_extensions_with_host_providers(",
        )
        .expect("bootstrap must capture host providers");
    let declarations = bootstrap
        .find("let prepared_runtime_extensions = prepare_module_runtime_extensions(&registry)?")
        .expect("bootstrap must prepare owner declarations before opening durable routes");
    let writer = bootstrap
        .find("runtime_ctx.shared_insert(TransactionalEventBus::new_strict(event_transport))")
        .expect("bootstrap must select the transactional writer before materialization");
    assert!(
        declarations < build && build < writer && writer < extensions && extensions < dispatcher
    );
}

#[test]
fn terminal_event_forwarder_is_critical_in_runtime_guardrails() {
    let source = include_str!("../src/services/runtime_guardrails.rs");
    let forwarder = source
        .find("ctx.shared_get::<EventForwarderHandle>()")
        .expect("runtime guardrails must observe the event forwarder handle");
    let rbac = source
        .find("ctx.shared_get::<RbacCacheInvalidationListenerHandle>()")
        .expect("existing critical worker guard must remain present");

    assert!(forwarder < rbac);
    assert!(source.contains("event bus transport forwarder"));
    assert!(source.contains("ctx.shared_get::<EventForwarderHandle>()"));
    assert!(source.contains(".map(|handle| handle.is_running())"));
    assert!(source.contains("RuntimeGuardrailStatus::Critical"));
}

#[tokio::test]
async fn runtime_writer_is_strict_in_feature_unified_test_graph() {
    use rustok_core::events::{EventTransport, TransactionalEventBus};
    use rustok_test_utils::MockEventTransport;

    let db = setup_test_db().await;
    let ctx = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
    let tenant_id = Uuid::new_v4();
    let event = || DomainEvent::TenantUpdated { tenant_id };

    // Positive witness: the host's dev graph really enables the compatibility
    // feature, and a deliberately selected non-durable test bus can publish.
    let explicit = Arc::new(MockEventTransport::new());
    let fallback = TransactionalEventBus::new_with_test_fallback(explicit.clone());
    let txn = db.begin().await.unwrap();
    fallback
        .publish_in_tx(&txn, tenant_id, None, event())
        .await
        .unwrap();
    txn.rollback().await.unwrap();
    assert_eq!(explicit.event_count(), 1);

    let standalone = Arc::new(MockEventTransport::new());
    ctx.shared_insert(standalone.clone() as Arc<dyn EventTransport>);
    let graph = Arc::new(MockEventTransport::new());

    // Registry-only hosts resolve the standalone selected transport; the full
    // host graph takes precedence when it exists. Both must fail closed.
    for (is_graph, recorder) in [(false, standalone.clone()), (true, graph.clone())] {
        if is_graph {
            ctx.shared_insert(Arc::new(EventRuntime {
                delivery_profile: EventDeliveryProfile::Outbox,
                iggy_mode: None,
                iggy_consumer_runtime: None,
                transport: graph.clone(),
                listener_bus: EventBus::new(),
                relay_config: None,
                outbox_retention: None,
                owner_receipt_retention: None,
                channel_capacity: 8,
                relay_fallback_active: false,
            }));
        }
        let writer = transactional_event_bus_from_context(&ctx).clone();
        assert_eq!(writer.reliability_level(), Some(ReliabilityLevel::InMemory));
        let txn = db.begin().await.unwrap();
        let error = writer
            .publish_in_tx(&txn, tenant_id, None, event())
            .await
            .unwrap_err();
        assert!(matches!(error, rustok_core::Error::Validation(ref message)
            if message.contains("does not support owner-transaction writes")));
        txn.rollback().await.unwrap();
        assert_eq!(recorder.event_count(), 0);

        // A strict owner-transaction policy does not disable explicitly
        // nontransactional publication, or switch the selected transport.
        writer.publish(tenant_id, None, event()).await.unwrap();
        assert_eq!(recorder.event_count(), 1);
    }
    assert_eq!(standalone.event_count(), 1);
    assert_eq!(graph.event_count(), 1);
}

#[tokio::test]
async fn broker_only_relay_waits_for_its_module_delivery_runtime() {
    let db = setup_test_db().await;
    let mut settings = RustokSettings::default();
    settings.runtime.background_workers.seo_bulk_enabled = false;
    settings.runtime.background_workers.seo_sitemap_enabled = false;
    settings.runtime.background_workers.seo_index_repair_enabled = false;
    let ctx = ServerRuntimeContext::new(db.clone(), settings);
    ctx.shared_insert(rustok_storage::StorageRuntime::in_memory());
    ctx.shared_insert(Arc::new(EventRuntime {
        delivery_profile: EventDeliveryProfile::OutboxIggy,
        iggy_mode: Some(rustok_iggy::IggyMode::External),
        iggy_consumer_runtime: None,
        transport: Arc::new(OutboxTransport::new(db.clone())),
        listener_bus: EventBus::new(),
        relay_config: Some(RelayRuntimeConfig {
            interval: Duration::from_secs(1),
            relay: Arc::new(OutboxRelay::new(db, Arc::new(MemoryTransport::new()))),
        }),
        outbox_retention: None,
        owner_receipt_retention: None,
        channel_capacity: 128,
        relay_fallback_active: false,
    }));

    let error = connect_runtime_workers_with_runtime(ctx.clone())
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Iggy module delivery is missing")
    );
    assert!(!ctx.shared_contains::<OutboxRelayWorkerHandle>());
}
