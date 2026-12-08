#![allow(clippy::print_stderr)]
#![cfg(feature = "mod-product")]

use std::{
    env,
    error::Error,
    io::{Error as IoError, ErrorKind},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use rustok_core::{
    MigrationSource, ModuleRegistry,
    events::{EventTransport, TransactionalEventBus},
};
use rustok_events::{ContractEventEnvelope, DomainEvent, ProductIndexRefreshEvent};
use rustok_iggy::{
    ConsumedContractEvent, ExternalConfig, IggyConfig, IggyMode, IggyTransport,
    PersistentContractConsumerGroup, PersistentContractDelivery, SerializationFormat,
    TopologyConfig,
    migrations::{EventEvidenceMigration, JournalCheckpointMigration},
    postgres_journal::{PostgresEventJournal, PostgresJournalTransport},
};
use rustok_index::{
    EntityKey, EntityName, IndexModule, IndexMutation, IndexMutationAcknowledgeFailure,
    IndexMutationEventAcknowledger, IndexReplayMutationOutcome, IndexSourceLoadRequest,
    IndexSourceRefreshEventDelivery, IndexSourceRefreshEventProcessError,
    IndexSourceRefreshEventWorker, LocaleKey, ModuleName, PostgresMutationStore,
    PostgresSchemaRegistrationStore, SchemaRef, SchemaVersion, SharedIndexMutationEventRegistry,
    SharedIndexSchemaRegistry, SharedIndexSourceRegistry,
    materialize_index_mutation_event_registry, materialize_index_source_registry,
    materialize_postgres_index_sources,
};
use rustok_outbox::{OutboxTransport, SysEvents, SysEventsMigration};
use rustok_product::{
    ProductIndexRefreshRelayError, ProductIndexRefreshRelayStep,
    ProductIndexRefreshRelayStepOutcome, ProductSalesChannelIndexRelationStore,
    services::{
        CanonicalProductIndexRefreshEventFactory, bind_channel_observation,
        catalog_references::record_catalog_base_price_change_in_tx, channel_identity_selector,
        load_product_visibility,
    },
};
use rustok_server::services::product_index_refresh_worker::product_index_refresh_delivery_from_envelope;
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, EntityTrait,
    Statement, TransactionTrait,
};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use tokio::time::timeout;
use uuid::Uuid;

const DATABASE_ENV: &str = "RUSTOK_INDEX_PRODUCT_REFRESH_TEST_DATABASE_URL";
const IGGY_ADDRESS_ENV: &str = "RUSTOK_INDEX_PRODUCT_REFRESH_TEST_IGGY_ADDRESS";
const IGGY_USERNAME_ENV: &str = "RUSTOK_INDEX_PRODUCT_REFRESH_TEST_IGGY_USERNAME";
const IGGY_PASSWORD_ENV: &str = "RUSTOK_INDEX_PRODUCT_REFRESH_TEST_IGGY_PASSWORD";
const PRODUCT_INDEX_REFRESH_TOPIC: &str = "domain";
const PRODUCT_INDEX_REFRESH_CONSUMER_GROUP: &str = "rustok-product-index-refresh";
const PRODUCT_SOURCE: &str = "product-postgres-primary";
const PRODUCT_VARIANT_SOURCE: &str = "product-variant-postgres-primary";
const RECEIVE_TIMEOUT: Duration = Duration::from_secs(20);
const ACK_FAILURE_CODE: &str = "product_index.refresh.evidence_ack_failed";

const TENANT_ID: Uuid = Uuid::from_u128(1);
const PRODUCT_ID: Uuid = Uuid::from_u128(101);
const PRODUCT_TRANSLATION_ID: Uuid = Uuid::from_u128(111);
const VARIANT_ID: Uuid = Uuid::from_u128(201);
const CHANNEL_ID: Uuid = Uuid::from_u128(301);

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

struct TestDatabase {
    control: DatabaseConnection,
    migration: DatabaseConnection,
    source: DatabaseConnection,
    mutation: DatabaseConnection,
    schema_name: String,
}

impl TestDatabase {
    async fn setup(database_url: &str, scope: &str) -> TestResult<Self> {
        let control = connect(database_url).await?;
        let suffix = Uuid::new_v4().simple().to_string();
        let schema_name = format!(
            "rustok_product_refresh_{}_{}",
            sanitize_identifier(scope),
            suffix
        );
        control
            .execute_unprepared(&format!(r#"CREATE SCHEMA "{schema_name}""#))
            .await?;

        let migration = scoped_connection(database_url, &schema_name).await?;
        let setup_result = async {
            create_migration_prerequisites(&migration).await?;
            let manager = SchemaManager::new(&migration);
            for step in rustok_channel::migrations::migrations() {
                step.up(&manager).await?;
            }
            for step in rustok_product::migrations::migrations() {
                step.up(&manager).await?;
            }
            for step in IndexModule.migrations() {
                step.up(&manager).await?;
            }
            seed_owner_rows(&migration).await?;
            reconcile_product_channels(&migration).await?;
            Ok::<(), Box<dyn Error + Send + Sync>>(())
        }
        .await;
        if let Err(error) = setup_result {
            drop(
                control
                    .execute_unprepared(&format!(
                        r#"DROP SCHEMA IF EXISTS "{schema_name}" CASCADE"#
                    ))
                    .await,
            );
            return Err(error);
        }

        Ok(Self {
            control,
            migration,
            source: scoped_connection(database_url, &schema_name).await?,
            mutation: scoped_connection(database_url, &schema_name).await?,
            schema_name,
        })
    }

    async fn cleanup(self) -> TestResult<()> {
        self.migration.close().await?;
        self.source.close().await?;
        self.mutation.close().await?;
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

struct Runtime {
    schemas: SharedIndexSchemaRegistry,
    sources: SharedIndexSourceRegistry,
    events: SharedIndexMutationEventRegistry,
    mutations: PostgresMutationStore,
}

#[derive(Clone)]
struct BrokerAcknowledger {
    group: Arc<PersistentContractConsumerGroup>,
    fail_next: Arc<AtomicBool>,
}

impl BrokerAcknowledger {
    fn new(group: Arc<PersistentContractConsumerGroup>, fail_first: bool) -> Self {
        Self {
            group,
            fail_next: Arc::new(AtomicBool::new(fail_first)),
        }
    }
}

#[async_trait]
impl IndexMutationEventAcknowledger for BrokerAcknowledger {
    type Token = ConsumedContractEvent;

    async fn acknowledge(
        &self,
        token: &Self::Token,
    ) -> Result<(), IndexMutationAcknowledgeFailure> {
        let mut attempted = token.clone();
        if self.fail_next.swap(false, Ordering::SeqCst) {
            let exact = attempted
                .ack_token()
                .expect("real Iggy delivery must retain an acknowledgement token");
            attempted.connector_metadata.ack_token = Some(format!("{exact}-injected-failure"));
        }
        self.group.acknowledge(&attempted).await.map_err(|_| {
            IndexMutationAcknowledgeFailure::retryable(ACK_FAILURE_CODE)
                .expect("static evidence acknowledgement failure code is valid: invariant validated at startup")
        })
    }
}

#[tokio::test]
async fn product_refresh_redelivery_uses_real_postgres_and_iggy_adapters() -> TestResult<()> {
    let Some(database_url) = postgres_database_url()? else {
        eprintln!(
            "{DATABASE_ENV} is not set to a PostgreSQL URL; skipping Product Index PostgreSQL/Iggy redelivery evidence"
        );
        return Ok(());
    };
    let Some(iggy) = external_iggy_inputs()? else {
        eprintln!(
            "{IGGY_ADDRESS_ENV} is not set; skipping Product Index PostgreSQL/Iggy redelivery evidence"
        );
        return Ok(());
    };

    rustok_telemetry::init(rustok_telemetry::TelemetryConfig {
        service_name: "product-index-redelivery-fixture".into(),
        log_format: rustok_telemetry::LogFormat::Pretty,
        metrics: false,
        otel: None,
    })?;
    run_ack_failure_redelivery(&database_url, &iggy).await?;
    run_behind_source_redelivery(&database_url, &iggy).await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires an isolated PostgreSQL database with logical WAL"]
async fn product_refresh_uses_the_iggy_journal_without_outbox() -> TestResult<()> {
    let database_url =
        postgres_database_url()?.ok_or_else(|| invalid_data("missing PostgreSQL URL"))?;
    let database = TestDatabase::setup(&database_url, "journal_publication").await?;
    let slot = format!("refresh_{}", Uuid::new_v4().simple());
    let result = async {
        let db = &database.migration;
        EventEvidenceMigration.up(&SchemaManager::new(db)).await?;
        JournalCheckpointMigration.up(&SchemaManager::new(db)).await?;
        assert!(PostgresJournalTransport::from_bound_checkpoint(db.clone()).await?.is_none());
        let root_event_id = Uuid::new_v4();
        let refresh_id = Uuid::new_v4();
        let actor_id = Uuid::new_v4();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO product_index_locale_refresh_ledger
                (refresh_id, root_event_id, tenant_id, product_id, locale, source_version)
             VALUES ($1, $2, $3, $4, 'en', 1)",
            [refresh_id.into(), root_event_id.into(), TENANT_ID.into(), PRODUCT_ID.into()],
        ))
        .await?;

        let journal = PostgresEventJournal::new(&slot)?;
        let transport = Arc::new(PostgresJournalTransport::new(db.clone(), journal)?);
        let events = TransactionalEventBus::new(transport.clone());
        let relay = ProductIndexRefreshRelayStep::with_event_bus(
            db.clone(),
            CanonicalProductIndexRefreshEventFactory,
            events.clone(),
        );
        assert_eq!(
            relay.publish_next_locale(TENANT_ID).await,
            Err(ProductIndexRefreshRelayError::CausationMismatch)
        );
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO product_index_refresh_causes
                (root_event_id, tenant_id, product_id, actor_id)
             VALUES ($1, $2, $3, $4)",
            [root_event_id.into(), TENANT_ID.into(), PRODUCT_ID.into(), actor_id.into()],
        ))
        .await?;
        assert_eq!(
            relay.publish_next_locale(TENANT_ID).await,
            Err(ProductIndexRefreshRelayError::Unavailable)
        );
        db.execute_unprepared(&format!("CREATE PUBLICATION {slot}")).await?;
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT pg_catalog.pg_create_logical_replication_slot($1::text::name, 'pgoutput')",
            [slot.as_str().into()],
        ))
        .await?;
        transport.initialize_checkpoint(&slot).await?;
        assert!(PostgresJournalTransport::from_bound_checkpoint(db.clone()).await.is_err());
        // This fixture inspects committed WAL directly. The server runtime guard covers
        // the live publisher establishing the broker binding in both connector modes.
        db.execute_unprepared(
            "UPDATE iggy_journal_checkpoint SET broker_route = repeat('a', 64) WHERE singleton",
        )
        .await?;
        let writer = PostgresJournalTransport::from_bound_checkpoint(db.clone())
            .await?
            .ok_or_else(|| invalid_data("initialized checkpoint with an admitted broker is missing"))?;
        let events = TransactionalEventBus::new(Arc::new(writer));
        let relay = ProductIndexRefreshRelayStep::with_event_bus(
            db.clone(),
            CanonicalProductIndexRefreshEventFactory,
            events.clone(),
        );

        let ProductIndexRefreshRelayStepOutcome::Published { sequence_no, refresh_id: published } =
            relay.publish_next_locale(TENANT_ID).await?
        else {
            return Err(invalid_data("refresh did not commit").into());
        };
        assert_eq!(published, refresh_id);
        assert_eq!(
            relay.publish_next_locale(TENANT_ID).await?,
            ProductIndexRefreshRelayStepOutcome::Idle { last_sequence_no: sequence_no }
        );

        let pricing = db.begin().await?;
        let price_event_id = events
            .publish_in_tx_with_envelope_id(
                &pricing,
                TENANT_ID,
                Some(actor_id),
                DomainEvent::PriceUpdated {
                    product_id: PRODUCT_ID,
                    variant_id: VARIANT_ID,
                    currency: "USD".to_string(),
                    old_amount: Some(100),
                    new_amount: 200,
                },
            )
            .await?;
        record_catalog_base_price_change_in_tx(
            &pricing, TENANT_ID, PRODUCT_ID, VARIANT_ID, price_event_id, Some(actor_id),
        )
        .await?;
        pricing.commit().await?;
        let ProductIndexRefreshRelayStepOutcome::Published { refresh_id: variant_refresh_id, .. } =
            relay.publish_next_variant(TENANT_ID).await?
        else {
            return Err(invalid_data("variant refresh did not commit").into());
        };
        assert!(
            db.query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT to_regclass('sys_events') IS NULL AS absent",
            ))
            .await?
            .ok_or_else(|| invalid_data("Outbox presence query returned no row"))?
            .try_get::<bool>("", "absent")?
        );
        let messages = db.query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT encode(data, 'escape') AS data
             FROM pg_catalog.pg_logical_slot_peek_binary_changes(
                 $1::text::name, NULL, NULL, 'proto_version', '1', 'publication_names', $1::text, 'messages', 'true')",
            [slot.as_str().into()],
        )).await?;
        let messages = messages
            .into_iter()
            .map(|row| row.try_get::<String>("", "data"))
            .collect::<Result<Vec<_>, _>>()?;
        for (event_type, exact_ids) in [
            ("product.index.locale_refresh_requested", [refresh_id, root_event_id, actor_id]),
            ("product.index.variant_refresh_requested", [variant_refresh_id, price_event_id, actor_id]),
        ] {
            let ids = exact_ids.map(|id| id.to_string());
            assert!(
                messages.iter().any(|data| {
                    data.contains(event_type) && ids.iter().all(|id| data.contains(id))
                }),
                "expected {event_type} in the journal with its exact causal identity"
            );
        }
        Ok::<(), Box<dyn Error + Send + Sync>>(())
    }.await;
    let cleanup = database
        .control
        .execute_unprepared(&format!(
            "SELECT pg_catalog.pg_drop_replication_slot(slot_name)
         FROM pg_catalog.pg_replication_slots WHERE slot_name = '{slot}';
         DROP PUBLICATION IF EXISTS {slot};"
        ))
        .await;
    let close = database.cleanup().await;
    result?;
    cleanup?;
    close
}

#[tokio::test]
#[ignore = "requires an isolated PostgreSQL database"]
async fn product_refresh_drains_legacy_outbox_rows() -> TestResult<()> {
    let database_url =
        postgres_database_url()?.ok_or_else(|| invalid_data("missing PostgreSQL URL"))?;
    let database = TestDatabase::setup(&database_url, "legacy_outbox").await?;
    let result = async {
        let db = &database.migration;
        SysEventsMigration.up(&SchemaManager::new(db)).await?;
        let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
        let actor_id = Uuid::new_v4();
        let refresh_id = Uuid::new_v4();
        let txn = db.begin().await?;
        let root_event_id = events
            .publish_in_tx_with_envelope_id(
                &txn,
                TENANT_ID,
                Some(actor_id),
                DomainEvent::ProductAttributeValuesChanged {
                    product_id: PRODUCT_ID,
                },
            )
            .await?;
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO product_index_locale_refresh_ledger
                (refresh_id, root_event_id, tenant_id, product_id, locale, source_version)
             VALUES ($1, $2, $3, $4, 'en', 1)",
            [
                refresh_id.into(),
                root_event_id.into(),
                TENANT_ID.into(),
                PRODUCT_ID.into(),
            ],
        ))
        .await?;
        txn.commit().await?;

        let relay = ProductIndexRefreshRelayStep::for_outbox_drain(
            db.clone(),
            CanonicalProductIndexRefreshEventFactory,
            TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone()))),
        );
        assert!(matches!(
            relay.publish_next_locale(TENANT_ID).await?,
            ProductIndexRefreshRelayStepOutcome::Published { refresh_id: published, .. }
                if published == refresh_id
        ));
        let row = SysEvents::find_by_id(refresh_id)
            .one(db)
            .await?
            .ok_or_else(|| invalid_data("derived event missing from Outbox"))?;
        let envelope: ContractEventEnvelope = serde_json::from_value(row.payload)?;
        assert_eq!(envelope.correlation_id(), refresh_id);
        assert_eq!(envelope.causation_id(), Some(root_event_id));
        assert_eq!(envelope.actor_id(), Some(actor_id));
        Ok::<(), Box<dyn Error + Send + Sync>>(())
    }
    .await;
    let close = database.cleanup().await;
    result?;
    close
}

async fn run_ack_failure_redelivery(
    database_url: &str,
    iggy: &ExternalIggyInputs,
) -> TestResult<()> {
    let database = TestDatabase::setup(database_url, "ack_redelivery").await?;
    let result = async {
        let runtime = build_runtime(&database).await?;
        let product_source = load_current_source_mutation(&runtime.sources, product_key()?).await?;
        let product_version = product_source.source_version();
        let (_, product_revision) =
            load_product_visibility(&database.source, TENANT_ID, PRODUCT_ID).await?;
        assert!(product_version < product_revision);
        let variant_source = load_current_source_mutation(&runtime.sources, variant_key()?).await?;
        let variant_version = variant_source.source_version();

        let config = iggy.config("ack-redelivery");
        let first_transport = IggyTransport::new(config.clone()).await?;
        let first_group = Arc::new(
            first_transport
                .open_persistent_contract_consumer_group(
                    PRODUCT_INDEX_REFRESH_CONSUMER_GROUP,
                    PRODUCT_INDEX_REFRESH_TOPIC,
                )
                .await?,
        );

        let locale_event_id = Uuid::new_v4();
        let variant_event_id = Uuid::new_v4();
        first_transport
            .publish_contract(locale_envelope(locale_event_id, product_revision)?)
            .await?;
        first_transport
            .publish_contract(variant_envelope(variant_event_id, variant_version)?)
            .await?;

        let first = receive_event(
            &first_group,
            "initial locale refresh before injected ACK failure",
        )
        .await?;
        ensure_delivery_identity(&first, locale_event_id)?;
        let first_offset = required_offset(&first)?;
        let first_raw = first.raw_payload().to_vec();

        let fail_once = BrokerAcknowledger::new(Arc::clone(&first_group), true);
        let worker = IndexSourceRefreshEventWorker::new(runtime.mutations.clone(), fail_once);
        let first_result = worker
            .process(
                runtime.schemas.registry(),
                &runtime.sources,
                &runtime.events,
                delivery_from_consumed(&first, &runtime.events)?,
            )
            .await;
        if !matches!(
            first_result,
            Err(IndexSourceRefreshEventProcessError::Acknowledge(_))
        ) {
            return Err(invalid_data(format!(
                "injected post-persistence acknowledgement failure returned {first_result:?}"
            ))
            .into());
        }

        assert_entity_version(
            &database.mutation,
            "product",
            4,
            PRODUCT_ID,
            "en",
            product_version,
        )
        .await?;
        assert_applied_inbox_once(
            &database.mutation,
            PRODUCT_SOURCE,
            product_source.event_id(),
        )
        .await?;

        drop(worker);
        first_group.shutdown().await?;
        first_transport.shutdown().await?;
        drop(first_transport);

        let restarted_transport = IggyTransport::new(config).await?;
        let restarted_group = Arc::new(
            restarted_transport
                .open_persistent_contract_consumer_group(
                    PRODUCT_INDEX_REFRESH_CONSUMER_GROUP,
                    PRODUCT_INDEX_REFRESH_TOPIC,
                )
                .await?,
        );

        let redelivered = receive_event(
            &restarted_group,
            "locale refresh after failed ACK and restart",
        )
        .await?;
        ensure_delivery_identity(&redelivered, locale_event_id)?;
        if required_offset(&redelivered)? != first_offset {
            return Err(invalid_data(
                "Product refresh restart did not resume the uncommitted offset",
            )
            .into());
        }
        if redelivered.raw_payload() != first_raw.as_slice() {
            return Err(
                invalid_data("Product refresh restart changed exact broker payload bytes").into(),
            );
        }

        let restarted_worker = IndexSourceRefreshEventWorker::new(
            runtime.mutations.clone(),
            BrokerAcknowledger::new(Arc::clone(&restarted_group), false),
        );
        let duplicate = restarted_worker
            .process(
                runtime.schemas.registry(),
                &runtime.sources,
                &runtime.events,
                delivery_from_consumed(&redelivered, &runtime.events)?,
            )
            .await?;
        if duplicate.mutation_outcome() != IndexReplayMutationOutcome::Duplicate {
            return Err(invalid_data(format!(
                "redelivered Product mutation was not durable-inbox Duplicate: {:?}",
                duplicate.mutation_outcome()
            ))
            .into());
        }
        assert_applied_inbox_once(
            &database.mutation,
            PRODUCT_SOURCE,
            product_source.event_id(),
        )
        .await?;

        let variant = receive_event(&restarted_group, "variant refresh after locale ACK").await?;
        ensure_delivery_identity(&variant, variant_event_id)?;
        let variant_offset = required_offset(&variant)?;
        if variant_offset <= first_offset {
            return Err(invalid_data(
                "successful Product acknowledgement did not advance the Iggy group",
            )
            .into());
        }
        let applied_variant = restarted_worker
            .process(
                runtime.schemas.registry(),
                &runtime.sources,
                &runtime.events,
                delivery_from_consumed(&variant, &runtime.events)?,
            )
            .await?;
        if applied_variant.mutation_outcome() != IndexReplayMutationOutcome::Applied {
            return Err(invalid_data(format!(
                "ProductVariant refresh did not apply current owner state: {:?}",
                applied_variant.mutation_outcome()
            ))
            .into());
        }
        assert_entity_version(
            &database.mutation,
            "product_variant",
            2,
            VARIANT_ID,
            "",
            variant_version,
        )
        .await?;
        assert_applied_inbox_once(
            &database.mutation,
            PRODUCT_VARIANT_SOURCE,
            variant_source.event_id(),
        )
        .await?;

        restarted_group.shutdown().await?;
        restarted_transport.shutdown().await?;
        Ok::<(), Box<dyn Error + Send + Sync>>(())
    }
    .await;
    let cleanup = database.cleanup().await;
    result?;
    cleanup
}

async fn run_behind_source_redelivery(
    database_url: &str,
    iggy: &ExternalIggyInputs,
) -> TestResult<()> {
    let database = TestDatabase::setup(database_url, "behind_source").await?;
    let result = async {
        let runtime = build_runtime(&database).await?;
        let source = load_current_source_mutation(&runtime.sources, product_key()?).await?;
        let (_, actual_version) =
            load_product_visibility(&database.source, TENANT_ID, PRODUCT_ID).await?;
        let required_version = actual_version.checked_add(1).ok_or_else(|| {
            invalid_data("Product source version cannot advance for behind-source proof")
        })?;

        let config = iggy.config("behind-source");
        let first_transport = IggyTransport::new(config.clone()).await?;
        let first_group = Arc::new(
            first_transport
                .open_persistent_contract_consumer_group(
                    PRODUCT_INDEX_REFRESH_CONSUMER_GROUP,
                    PRODUCT_INDEX_REFRESH_TOPIC,
                )
                .await?,
        );
        let event_id = Uuid::new_v4();
        first_transport
            .publish_contract(locale_envelope(event_id, required_version)?)
            .await?;

        let first =
            receive_event(&first_group, "locale refresh while the source is behind").await?;
        ensure_delivery_identity(&first, event_id)?;
        let first_offset = required_offset(&first)?;
        let first_raw = first.raw_payload().to_vec();
        let worker = IndexSourceRefreshEventWorker::new(
            runtime.mutations.clone(),
            BrokerAcknowledger::new(Arc::clone(&first_group), false),
        );
        let result = worker
            .process(
                runtime.schemas.registry(),
                &runtime.sources,
                &runtime.events,
                delivery_from_consumed(&first, &runtime.events)?,
            )
            .await;
        if !matches!(
            result,
            Err(IndexSourceRefreshEventProcessError::SourceVersionBehind { .. })
        ) {
            return Err(invalid_data(format!(
                "behind Product source did not fail closed before acknowledgement: {result:?}"
            ))
            .into());
        }
        assert_inbox_absent(&database.mutation, PRODUCT_SOURCE, source.event_id()).await?;

        drop(worker);
        first_group.shutdown().await?;
        first_transport.shutdown().await?;
        drop(first_transport);

        let restarted_transport = IggyTransport::new(config).await?;
        let restarted_group = Arc::new(
            restarted_transport
                .open_persistent_contract_consumer_group(
                    PRODUCT_INDEX_REFRESH_CONSUMER_GROUP,
                    PRODUCT_INDEX_REFRESH_TOPIC,
                )
                .await?,
        );
        let redelivered = receive_event(
            &restarted_group,
            "behind-source locale refresh after restart",
        )
        .await?;
        ensure_delivery_identity(&redelivered, event_id)?;
        if required_offset(&redelivered)? != first_offset {
            return Err(invalid_data(
                "behind-source restart did not return the same uncommitted offset",
            )
            .into());
        }
        if redelivered.raw_payload() != first_raw.as_slice() {
            return Err(invalid_data("behind-source restart changed broker payload bytes").into());
        }

        database
            .migration
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE product_translations SET title = $3 WHERE tenant_id = $1 AND id = $2",
                [
                    TENANT_ID.into(),
                    PRODUCT_TRANSLATION_ID.into(),
                    "Product caught up".into(),
                ],
            ))
            .await?;
        let current = load_current_source_mutation(&runtime.sources, product_key()?).await?;
        assert!(current.source_version() < required_version);
        let worker = IndexSourceRefreshEventWorker::new(
            runtime.mutations.clone(),
            BrokerAcknowledger::new(Arc::clone(&restarted_group), false),
        );
        let applied = worker
            .process(
                runtime.schemas.registry(),
                &runtime.sources,
                &runtime.events,
                delivery_from_consumed(&redelivered, &runtime.events)?,
            )
            .await?;
        assert_eq!(
            applied.mutation_outcome(),
            IndexReplayMutationOutcome::Applied
        );
        assert_eq!(applied.source_version(), current.source_version());
        assert_applied_inbox_once(&database.mutation, PRODUCT_SOURCE, current.event_id()).await?;

        drop(worker);
        restarted_group.shutdown().await?;
        restarted_transport.shutdown().await?;
        Ok::<(), Box<dyn Error + Send + Sync>>(())
    }
    .await;
    let cleanup = database.cleanup().await;
    result?;
    cleanup
}

async fn build_runtime(database: &TestDatabase) -> TestResult<Runtime> {
    let registry = ModuleRegistry::new()
        .register(IndexModule)
        .register(rustok_channel::ChannelModule)
        .register(rustok_product::ProductModule);
    let mut extensions = rustok_distribution::build_runtime_extensions(&registry)?;
    let schemas = extensions
        .get::<SharedIndexSchemaRegistry>()
        .cloned()
        .ok_or_else(|| invalid_data("Index schema registry is missing"))?;
    let schema_store = PostgresSchemaRegistrationStore::new(database.mutation.clone());
    for registered in schemas.registry().iter() {
        schema_store.register(TENANT_ID, &registered.schema).await?;
    }
    materialize_postgres_index_sources(&mut extensions, database.source.clone())?;
    let sources = materialize_index_source_registry(&extensions)?
        .ok_or_else(|| invalid_data("Index source registry is missing"))?;
    let events = materialize_index_mutation_event_registry(&extensions)?
        .ok_or_else(|| invalid_data("Index mutation event registry is missing"))?;
    Ok(Runtime {
        schemas,
        sources,
        events,
        mutations: PostgresMutationStore::new(database.mutation.clone()),
    })
}

async fn load_current_source_mutation(
    sources: &SharedIndexSourceRegistry,
    key: EntityKey,
) -> TestResult<IndexMutation> {
    let request = IndexSourceLoadRequest::new(vec![key])?;
    let mut mutations = sources.load(request).await?.into_mutations();
    if mutations.len() != 1 {
        return Err(invalid_data(format!(
            "expected exactly one authoritative Product source mutation, got {}",
            mutations.len()
        ))
        .into());
    }
    Ok(mutations.remove(0))
}

fn delivery_from_consumed(
    consumed: &ConsumedContractEvent,
    events: &SharedIndexMutationEventRegistry,
) -> TestResult<IndexSourceRefreshEventDelivery<ConsumedContractEvent>> {
    product_index_refresh_delivery_from_envelope(&consumed.envelope, consumed.clone(), |domain| {
        events.get(domain).map(|route| route.schema().clone())
    })?
    .ok_or_else(|| {
        invalid_data("unexpected contract payload on Product refresh evidence cursor").into()
    })
}

fn locale_envelope(event_id: Uuid, source_version: u64) -> TestResult<ContractEventEnvelope> {
    Ok(ContractEventEnvelope::new_with_envelope_id(
        event_id,
        TENANT_ID,
        None,
        ProductIndexRefreshEvent::LocaleRefreshRequested {
            product_id: PRODUCT_ID,
            locale: "en".to_owned(),
            source_version,
        },
    )?)
}

fn variant_envelope(event_id: Uuid, source_version: u64) -> TestResult<ContractEventEnvelope> {
    Ok(ContractEventEnvelope::new_with_envelope_id(
        event_id,
        TENANT_ID,
        None,
        ProductIndexRefreshEvent::VariantRefreshRequested {
            product_id: PRODUCT_ID,
            variant_id: VARIANT_ID,
            source_version,
        },
    )?)
}

async fn receive_event(
    group: &PersistentContractConsumerGroup,
    expected: &str,
) -> TestResult<ConsumedContractEvent> {
    let delivery = timeout(RECEIVE_TIMEOUT, group.receive_delivery())
        .await
        .map_err(|_| invalid_data(format!("timed out waiting for {expected}")))??
        .ok_or_else(|| invalid_data(format!("Iggy cursor ended before {expected}")))?;
    match delivery {
        PersistentContractDelivery::Event(consumed) => Ok(*consumed),
        PersistentContractDelivery::DecodeFailure(failure) => Err(invalid_data(format!(
            "canonical Product refresh decoded as poison: {}",
            failure.stable_error_code()
        ))
        .into()),
    }
}

fn ensure_delivery_identity(delivery: &ConsumedContractEvent, event_id: Uuid) -> TestResult<()> {
    if delivery.topic != PRODUCT_INDEX_REFRESH_TOPIC
        || delivery.envelope.id() != event_id
        || delivery.envelope.tenant_id() != TENANT_ID
        || delivery.offset().is_none()
        || delivery.ack_token().is_none()
        || delivery.raw_payload().is_empty()
    {
        return Err(invalid_data(format!(
            "unexpected Product Index refresh broker identity: {delivery:?}"
        ))
        .into());
    }
    delivery.validate_connector_metadata()?;
    delivery.envelope.validate_registered_schema()?;
    Ok(())
}

fn required_offset(delivery: &ConsumedContractEvent) -> TestResult<u64> {
    delivery
        .offset()
        .ok_or_else(|| invalid_data("Product Index refresh delivery has no broker offset").into())
}

async fn assert_entity_version(
    db: &DatabaseConnection,
    entity_name: &str,
    schema_version: i64,
    entity_id: Uuid,
    locale_key: &str,
    expected: u64,
) -> TestResult<()> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r#"
SELECT CAST(source_version AS TEXT) AS source_version_text
FROM index_entities
WHERE tenant_id = $1
  AND module_name = 'rustok-product'
  AND entity_name = $2
  AND schema_version = $3
  AND entity_id = $4
  AND locale_key = $5
  AND is_deleted = FALSE
"#,
            vec![
                TENANT_ID.into(),
                entity_name.to_owned().into(),
                schema_version.into(),
                entity_id.into(),
                locale_key.to_owned().into(),
            ],
        ))
        .await?
        .ok_or_else(|| invalid_data("expected materialized Product Index entity is missing"))?;
    let actual: String = row.try_get("", "source_version_text")?;
    if actual.parse::<u64>()? != expected {
        return Err(invalid_data(format!(
            "materialized Product Index source version {actual} != {expected}"
        ))
        .into());
    }
    Ok(())
}

async fn assert_applied_inbox_once(
    db: &DatabaseConnection,
    source_name: &str,
    event_id: Uuid,
) -> TestResult<()> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r#"
SELECT COUNT(*) AS row_count,
       COUNT(*) FILTER (WHERE state = 'applied') AS applied_count
FROM index_inbox
WHERE tenant_id = $1 AND source_name = $2 AND delivery_id = $3
"#,
            vec![
                TENANT_ID.into(),
                source_name.to_owned().into(),
                event_id.to_string().into(),
            ],
        ))
        .await?
        .ok_or_else(|| invalid_data("Index inbox aggregate row is missing"))?;
    let row_count: i64 = row.try_get("", "row_count")?;
    let applied_count: i64 = row.try_get("", "applied_count")?;
    if row_count != 1 || applied_count != 1 {
        return Err(invalid_data(format!(
            "expected one applied Index inbox row, got rows={row_count}, applied={applied_count}"
        ))
        .into());
    }
    Ok(())
}

async fn assert_inbox_absent(
    db: &DatabaseConnection,
    source_name: &str,
    event_id: Uuid,
) -> TestResult<()> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT COUNT(*) AS row_count FROM index_inbox WHERE tenant_id = $1 AND source_name = $2 AND delivery_id = $3",
            vec![
                TENANT_ID.into(),
                source_name.to_owned().into(),
                event_id.to_string().into(),
            ],
        ))
        .await?
        .ok_or_else(|| invalid_data("Index inbox count row is missing"))?;
    let row_count: i64 = row.try_get("", "row_count")?;
    if row_count != 0 {
        return Err(invalid_data(format!(
            "behind-source delivery unexpectedly entered Index inbox: {row_count}"
        ))
        .into());
    }
    Ok(())
}

fn product_key() -> TestResult<EntityKey> {
    Ok(EntityKey {
        tenant_id: TENANT_ID,
        schema: product_schema_ref()?,
        entity_id: PRODUCT_ID,
        locale: Some(LocaleKey::new("en")?),
    })
}

fn variant_key() -> TestResult<EntityKey> {
    Ok(EntityKey {
        tenant_id: TENANT_ID,
        schema: variant_schema_ref()?,
        entity_id: VARIANT_ID,
        locale: None,
    })
}

fn product_schema_ref() -> TestResult<SchemaRef> {
    Ok(SchemaRef {
        module: ModuleName::new("rustok-product")?,
        entity: EntityName::new("product")?,
        version: SchemaVersion::new(4),
    })
}

fn variant_schema_ref() -> TestResult<SchemaRef> {
    Ok(SchemaRef {
        module: ModuleName::new("rustok-product")?,
        entity: EntityName::new("product_variant")?,
        version: SchemaVersion::new(2),
    })
}

async fn create_migration_prerequisites(db: &DatabaseConnection) -> TestResult<()> {
    db.execute_unprepared(
        r#"
CREATE TABLE tenants (
    id UUID PRIMARY KEY
);
CREATE TABLE oauth_apps (
    id UUID PRIMARY KEY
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

async fn seed_owner_rows(db: &DatabaseConnection) -> TestResult<()> {
    db.execute_unprepared(&format!(
        r#"
INSERT INTO tenants (id) VALUES ('{TENANT_ID}');

INSERT INTO channels (id, tenant_id, slug) VALUES
    ('{CHANNEL_ID}', '{TENANT_ID}', 'alpha');
INSERT INTO channel_translations (tenant_id, channel_id, locale, name) VALUES
    ('{TENANT_ID}', '{CHANNEL_ID}', 'en', 'Alpha');

INSERT INTO products (id, tenant_id, metadata) VALUES
    ('{PRODUCT_ID}', '{TENANT_ID}', '{{"channel_visibility":{{"allowed_channel_slugs":["alpha"]}}}}'::jsonb);

INSERT INTO product_translations (id, product_id, tenant_id, locale, title, handle) VALUES
    ('{PRODUCT_TRANSLATION_ID}', '{PRODUCT_ID}', '{TENANT_ID}', 'en', 'Refresh Product', 'refresh-product');

-- Advance the owner revision before the first Channel relation is materialized.
UPDATE product_translations SET title = 'Revised Refresh Product' WHERE id = '{PRODUCT_TRANSLATION_ID}';

INSERT INTO product_variants (id, product_id, tenant_id, sku) VALUES
    ('{VARIANT_ID}', '{PRODUCT_ID}', '{TENANT_ID}', 'refresh-variant');
"#
    ))
    .await?;
    Ok(())
}

async fn reconcile_product_channels(db: &DatabaseConnection) -> TestResult<()> {
    let (visibility, revision) = load_product_visibility(db, TENANT_ID, PRODUCT_ID).await?;
    let channel_snapshot = rustok_channel::PostgresChannelIndexIdentity::read_in(
        db,
        TENANT_ID,
        channel_identity_selector(&visibility),
    )
    .await;
    let observation = bind_channel_observation(TENANT_ID, revision, visibility, channel_snapshot)?;
    ProductSalesChannelIndexRelationStore::new(db.clone())
        .commit_observation(TENANT_ID, PRODUCT_ID, &observation)
        .await?;
    Ok(())
}

#[derive(Clone)]
struct ExternalIggyInputs {
    address: String,
    username: String,
    password: String,
}

impl ExternalIggyInputs {
    fn config(&self, scope: &str) -> IggyConfig {
        IggyConfig {
            mode: IggyMode::External,
            serialization: SerializationFormat::Json,
            external: ExternalConfig {
                addresses: vec![self.address.clone()],
                protocol: "tcp".to_owned(),
                username: self.username.clone(),
                password: self.password.clone(),
                tls_enabled: false,
                tls_domain: None,
                tls_ca_file: None,
            },
            topology: TopologyConfig {
                stream_name: format!(
                    "rustok-product-refresh-{}-{}",
                    sanitize_identifier(scope),
                    Uuid::new_v4().simple()
                ),
                domain_partitions: 1,
                replication_factor: 1,
                ..TopologyConfig::default()
            },
            ..IggyConfig::default()
        }
    }
}

fn postgres_database_url() -> TestResult<Option<String>> {
    match env::var(DATABASE_ENV) {
        Ok(value) => {
            let value = bounded_env(DATABASE_ENV, value, 2048)?;
            if !value.starts_with("postgres://") && !value.starts_with("postgresql://") {
                return Err(
                    invalid_data(format!("{DATABASE_ENV} must be a PostgreSQL URL")).into(),
                );
            }
            Ok(Some(value))
        }
        Err(env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn external_iggy_inputs() -> TestResult<Option<ExternalIggyInputs>> {
    let address = match env::var(IGGY_ADDRESS_ENV) {
        Ok(value) => bounded_env(IGGY_ADDRESS_ENV, value, 255)?,
        Err(env::VarError::NotPresent) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if address.contains("://") || address.contains('@') || address.contains('?') {
        return Err(invalid_data(format!(
            "{IGGY_ADDRESS_ENV} must be host:port without scheme, credentials, or query"
        ))
        .into());
    }
    let username = optional_bounded_env(IGGY_USERNAME_ENV, 191)?;
    let password = optional_bounded_env(IGGY_PASSWORD_ENV, 191)?;
    if username.is_empty() != password.is_empty() {
        return Err(invalid_data(
            "Product refresh Iggy username and password must both be set or both be empty",
        )
        .into());
    }
    Ok(Some(ExternalIggyInputs {
        address,
        username,
        password,
    }))
}

fn optional_bounded_env(name: &'static str, max_len: usize) -> TestResult<String> {
    match env::var(name) {
        Ok(value) => Ok(bounded_env(name, value, max_len)?),
        Err(env::VarError::NotPresent) => Ok(String::new()),
        Err(error) => Err(error.into()),
    }
}

fn bounded_env(name: &'static str, value: String, max_len: usize) -> Result<String, IoError> {
    if value.trim() != value || value.is_empty() {
        return Err(invalid_data(format!(
            "{name} must be non-empty and have no surrounding whitespace"
        )));
    }
    if value.len() > max_len {
        return Err(invalid_data(format!("{name} exceeds the evidence limit")));
    }
    if value.chars().any(char::is_control) {
        return Err(invalid_data(format!(
            "{name} must not contain control characters"
        )));
    }
    Ok(value)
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
) -> TestResult<DatabaseConnection> {
    let db = connect(database_url).await?;
    db.execute_unprepared(&format!(r#"SET search_path TO "{schema_name}""#))
        .await?;
    Ok(db)
}

fn sanitize_identifier(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

fn invalid_data(message: impl Into<String>) -> IoError {
    IoError::new(ErrorKind::InvalidData, message.into())
}
