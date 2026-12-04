use std::sync::Arc;
use std::time::Duration;

use rustok_core::events::{EventBus, EventDispatcher, HandlerBuilder, MemoryTransport};
use rustok_events::{DomainEvent, EventEnvelope};
use rustok_outbox::entity::SysEventStatus;
use rustok_outbox::{OutboxRelay, OutboxTransport, SysEvents, SysEventsMigration};
use rustok_server::common::settings::{EventDeliveryProfile, RustokSettings};
use rustok_server::services::app_lifecycle::{
    OutboxRelayWorkerHandle, connect_runtime_workers_with_runtime, shutdown_runtime_workers,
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
    });
    let ctx = ServerRuntimeContext::new(db, settings);
    ctx.shared_insert(rustok_cache::CacheService::from_url(None));
    let error = build_event_runtime(&ctx)
        .await
        .err()
        .expect("SQLite must refuse the Iggy profile");
    assert!(error.to_string().contains("requires PostgreSQL"));
    assert!(!ctx.shared_contains::<Arc<EventRuntime>>());
    assert!(!ctx.shared_contains::<Arc<rustok_iggy::IggyTransport>>());
    assert!(!ctx.shared_contains::<OutboxRelayWorkerHandle>());
}

#[cfg(feature = "mod-notifications")]
#[tokio::test]
#[ignore = "requires one fresh PostgreSQL database and a dedicated Iggy stream"]
async fn configured_iggy_profile_starts_and_delivers_without_outbox()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use rustok_core::events::ReliabilityLevel;
    use rustok_iggy::{
        IggyTransport,
        migrations::{EventEvidenceMigration, JournalCheckpointMigration},
        postgres_journal::{PostgresEventJournal, PostgresJournalTransport},
        producer::event_topic,
    };
    use rustok_server::common::settings::IggyJournalSettings;
    use rustok_server::services::event_delivery_settings_service::{
        EventDeliverySettingsError, EventDeliverySettingsService,
    };
    use rustok_server::services::iggy_module_delivery_worker::{
        IggyJournalPublisherHandle, IggyModuleDeliveryWorkerHandle,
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
    EventEvidenceMigration.up(&schema).await?;
    JournalCheckpointMigration.up(&schema).await?;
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
    });
    settings.runtime.background_workers.seo_bulk_enabled = false;
    settings.runtime.background_workers.seo_sitemap_enabled = false;
    settings.runtime.background_workers.seo_index_repair_enabled = false;
    settings.runtime.background_workers.auth_retention_enabled = false;
    let ctx = ServerRuntimeContext::new(db.clone(), settings);
    ctx.shared_insert(rustok_cache::CacheService::from_url(None));
    ctx.shared_insert(rustok_storage::StorageRuntime::in_memory());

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
    assert!(runtime.relay_config.is_none() && runtime.outbox_retention.is_none());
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
    let dispatcher = dispatcher.start_with_contract_delivery()?;
    let result = async {
        connect_runtime_workers_with_runtime(ctx.clone()).await?;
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
        let broker = ctx
            .shared_get::<Arc<IggyTransport>>()
            .ok_or("configured Iggy connector")?;

        let event = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        let id = event.id;
        let topic = event_topic(event.event.event_type());
        let txn = db.begin().await?;
        runtime
            .transport
            .write_root_in_transaction(&txn, event)
            .await?;
        txn.commit().await?;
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
        assert!(!schema.has_table("sys_events").await?);
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    }
    .await;
    let shutdown = shutdown_runtime_workers(&ctx).await;
    let listeners_stopped = dispatcher.stop().await;
    result?;
    shutdown?;
    listeners_stopped?;
    Ok(())
}

#[tokio::test]
async fn local_outbox_delivers_a_committed_event_to_its_module_handler() {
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
    let ctx = ServerRuntimeContext::new(db.clone(), settings);
    ctx.shared_insert(rustok_cache::CacheService::from_url(None));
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
    let transaction = db.begin().await.unwrap();
    runtime
        .transport
        .write_root_in_transaction(&transaction, event.clone())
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
    runtime
        .transport
        .write_root_in_transaction(&transaction, event.clone())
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
    assert_eq!(relay.process_pending_once(Some(1)).await.unwrap(), 1);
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
    assert_eq!(relay.process_pending_once(Some(1)).await.unwrap(), 0);
    assert!(matches!(
        received.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));

    dispatcher.stop().await.unwrap();
    shutdown_runtime_workers(&ctx).await.unwrap();
}

#[test]
fn event_bus_runtime_is_atomically_owned_and_restartable() {
    let source = include_str!("../src/services/event_bus.rs");

    let lock_registration = source
        .find("shared_insert_if_absent(EventBusStartLock::default())")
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
    assert!(source.contains("impl Drop for AbortOnDropEventForwarderTask"));
    assert!(source.contains("self.task.abort();"));
    assert!(source.contains("pub fn is_running(&self) -> bool"));
    assert!(source.contains("Event forwarder stopped; replacing supervised runtime"));

    assert!(source.contains("async fn supervise_event_forwarder"));
    assert!(source.contains(".catch_unwind()"));
    assert!(source.contains("Event forwarder panicked; restarting"));
    assert!(source.contains("Event forwarder exited unexpectedly; restarting"));
    assert!(source.contains("EVENT_FORWARDER_RESTART_DELAY"));
    assert!(source.contains("Failed to publish domain event to transport"));
    assert!(source.contains("\"server_event_forwarder\""));
    assert!(source.contains("\"publish\""));

    assert!(!source.contains("EventForwarderHandle {\n        _handle:"));
}

#[test]
fn configured_event_runtime_is_published_before_dispatcher_startup() {
    let factory = include_str!("../src/services/event_transport_factory.rs");
    let bootstrap = include_str!("../src/services/app_runtime.rs");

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
        .split_once("\nasync fn shutdown_unpublished_iggy(")
        .expect("event runtime publication path");
    let gate = publication
        .find("DirectWorkerRegistrationLock::ensure(ctx)")
        .expect("publication must use the shutdown registration gate");
    let stop = publication
        .find("if stop.is_stopping()")
        .expect("stop check");
    let connector = publication
        .find("ctx.shared_insert(Arc::clone(transport))")
        .expect("connector must be registered before publishing the runtime");
    let graph = publication
        .find("ctx.shared_insert(Arc::new(runtime.clone()))")
        .expect("event runtime must be registered");
    assert!(gate < stop && stop < connector && connector < graph);

    let shutdown = include_str!("../src/services/app_lifecycle.rs");
    assert!(shutdown.contains(
        "take_direct_worker_for_shutdown::<std::sync::Arc<rustok_iggy::IggyTransport>>(runtime_ctx)"
    ));

    let build = bootstrap
        .find("build_event_runtime(&runtime_ctx).await?")
        .expect("bootstrap must build the event runtime before listener startup");
    let dispatcher = bootstrap
        .find("spawn_module_event_dispatcher(&runtime_ctx")
        .expect("bootstrap must start the module dispatcher");
    let extensions = bootstrap
        .find("let runtime_extensions = build_shared_runtime_extensions_with_host_providers(")
        .expect("bootstrap must capture host providers");
    assert!(build < extensions && extensions < dispatcher);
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
        transport: Arc::new(OutboxTransport::new(db.clone())),
        listener_bus: EventBus::new(),
        relay_config: Some(RelayRuntimeConfig {
            interval: Duration::from_secs(1),
            relay: OutboxRelay::new(db, Arc::new(MemoryTransport::new())),
        }),
        outbox_retention: None,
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
