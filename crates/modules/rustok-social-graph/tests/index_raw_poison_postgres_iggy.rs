#![cfg(feature = "index-consumer")]

use std::env;
use std::error::Error;
use std::io::{Error as IoError, ErrorKind};
use std::sync::Arc;
use std::time::Duration;

use rustok_core::MigrationSource;
use rustok_core::events::EventTransport;
use rustok_events::{ContractEventEnvelope, SocialGraphRelationEvent};
use rustok_events_embedded::{ContractDecodeFailure, ContractDelivery, ContractEventDelivery};
#[path = "fixtures/index_consumer_cursor.rs"]
mod index_consumer_cursor;
use index_consumer_cursor::{FixtureConsumer, open_standalone_consumer};
use rustok_iggy::{
    ExternalConfig, IggyConfig, IggyMode, IggyTransport, SerializationFormat, TopologyConfig,
    TopologyManager,
};
use rustok_iggy_connector::migrations::{
    ConsumerPoisonIdentity, ConsumerPoisonPublishClaim, ConsumerPoisonReceiptState,
    ConsumerPoisonReceiptStore,
};
use rustok_iggy_connector::{
    ConnectorConfig, ConsumerCursor, ExternalConnector, IggyConnector, PublishRequest,
    SubscriberMessage,
};
use rustok_social_graph::index_consumer::{
    SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, SOCIAL_GRAPH_INDEX_DLQ_RECEIPT_RECOVERED_CODE,
    SocialGraphIndexConsumerError, SocialGraphIndexDlqPublishOutcome,
    SocialGraphIndexProcessOutcome,
};
use rustok_social_graph::index_dlq_receipt::SocialGraphIndexDlqReceiptState;
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseConnection};
use sea_orm_migration::SchemaManager;
use tokio::time::timeout;
use uuid::Uuid;

const DATABASE_ENV: &str = "RUSTOK_SOCIAL_GRAPH_INDEX_POISON_TEST_DATABASE_URL";
const ADDRESS_ENV: &str = "RUSTOK_SOCIAL_GRAPH_INDEX_POISON_TEST_IGGY_ADDRESS";
const USERNAME_ENV: &str = "RUSTOK_SOCIAL_GRAPH_INDEX_POISON_TEST_IGGY_USERNAME";
const PASSWORD_ENV: &str = "RUSTOK_SOCIAL_GRAPH_INDEX_POISON_TEST_IGGY_PASSWORD";
const RECEIVE_TIMEOUT: Duration = Duration::from_secs(20);
const NO_SECOND_DLQ_TIMEOUT: Duration = Duration::from_millis(750);
const PUBLISH_LEASE: Duration = Duration::from_secs(30);

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

struct PostgresIggyEvidence {
    control: DatabaseConnection,
    db: DatabaseConnection,
    schema_name: String,
    config: IggyConfig,
    fixture: ExternalConnector,
}

impl PostgresIggyEvidence {
    async fn setup(scope: &str) -> TestResult<Option<Self>> {
        let Some(database_url) = postgres_database_url() else {
            #[allow(clippy::print_stderr)]
            {
                eprintln!(
                    "{DATABASE_ENV} is not set to a PostgreSQL URL; skipping Social Graph raw poison PostgreSQL/Iggy evidence"
                );
            }
            return Ok(None);
        };
        let Some(config) = external_iggy_config(scope)? else {
            #[allow(clippy::print_stderr)]
            {
                eprintln!(
                    "{ADDRESS_ENV} is not set; skipping Social Graph raw poison PostgreSQL/Iggy evidence"
                );
            }
            return Ok(None);
        };

        let control = connect(&database_url).await?;
        let schema_name = format!(
            "rustok_sg_poison_{}_{}",
            sanitize_identifier(scope),
            Uuid::new_v4().simple()
        );
        control
            .execute_unprepared(&format!(r#"CREATE SCHEMA "{schema_name}""#))
            .await?;

        let db = connect_in_schema(&database_url, &schema_name).await?;
        let migration_result = async {
            let manager = SchemaManager::new(&db);
            for migration in rustok_iggy_connector::migrations::migrations() {
                migration.up(&manager).await?;
            }
            Ok::<(), sea_orm::DbErr>(())
        }
        .await;
        if let Err(error) = migration_result {
            drop(
                control
                    .execute_unprepared(&format!(
                        r#"DROP SCHEMA IF EXISTS "{schema_name}" CASCADE"#
                    ))
                    .await,
            );
            return Err(error.into());
        }

        let fixture = ExternalConnector::new();
        let fixture_startup = async {
            fixture.connect(&ConnectorConfig::from(&config)).await?;
            TopologyManager::new()
                .ensure_topology(&config, &fixture)
                .await?;
            Ok::<(), Box<dyn Error + Send + Sync>>(())
        }
        .await;
        if let Err(error) = fixture_startup {
            if let Err(shutdown_error) = fixture.shutdown().await {
                tracing::warn!(%shutdown_error, "Social Graph fixture connector shutdown failed");
            }
            drop(
                control
                    .execute_unprepared(&format!(
                        r#"DROP SCHEMA IF EXISTS "{schema_name}" CASCADE"#
                    ))
                    .await,
            );
            return Err(error);
        }

        Ok(Some(Self {
            control,
            db,
            schema_name,
            config,
            fixture,
        }))
    }

    async fn cleanup(self) -> TestResult<()> {
        self.fixture.shutdown().await?;
        self.control
            .execute_unprepared(&format!(
                r#"DROP SCHEMA IF EXISTS "{}" CASCADE"#,
                self.schema_name
            ))
            .await?;
        Ok(())
    }
}

#[tokio::test]
#[ignore = "requires a PostgreSQL database and an isolated Iggy broker"]
async fn standalone_projection_resumes_an_unacknowledged_result_without_outbox() -> TestResult<()> {
    let evidence = PostgresIggyEvidence::setup("standalone_projection")
        .await?
        .ok_or_else(|| invalid_data("standalone projection requires PostgreSQL and Iggy"))?;
    evidence
        .db
        .execute_unprepared(
            "CREATE TABLE tenants (id UUID PRIMARY KEY);
             CREATE TABLE users (
                 id UUID PRIMARY KEY,
                 tenant_id UUID NOT NULL REFERENCES tenants(id),
                 UNIQUE (tenant_id, id)
             )",
        )
        .await?;
    let schema = SchemaManager::new(&evidence.db);
    for migration in rustok_index::IndexModule.migrations() {
        migration.up(&schema).await?;
    }
    for migration in rustok_social_graph::SocialGraphModule.migrations() {
        migration.up(&schema).await?;
    }
    let tenant = Uuid::new_v4();
    evidence
        .db
        .execute_unprepared(&format!("INSERT INTO tenants(id) VALUES ('{tenant}')"))
        .await?;
    let envelope = follow_change(tenant)?;
    let broker = Arc::new(IggyTransport::new(evidence.config.clone()).await?);
    let consumer = open_standalone_consumer(&broker, evidence.db.clone()).await?;
    broker.publish_contract(envelope.clone()).await?;
    let first = timeout(RECEIVE_TIMEOUT, consumer.receive_next())
        .await??
        .ok_or_else(|| invalid_data("expected the committed relation event"))?;
    assert_eq!(first.envelope().id(), envelope.id());
    assert!(matches!(
        consumer.acknowledge_consumed(&first).await,
        Err(SocialGraphIndexConsumerError::MissingTerminalReceipt)
    ));
    assert_eq!(
        consumer.project_consumed(&first).await?,
        SocialGraphIndexProcessOutcome::Projected(rustok_index::MutationApplyOutcome::Applied {
            source_version: 1,
        })
    );
    consumer.shutdown().await?;

    let reopened = open_standalone_consumer(&broker, evidence.db.clone()).await?;
    let second = timeout(RECEIVE_TIMEOUT, reopened.receive_next())
        .await??
        .ok_or_else(|| invalid_data("expected redelivery from the same Iggy position"))?;
    assert_eq!(second.envelope().id(), envelope.id());
    assert_eq!(second.offset(), first.offset());
    assert_eq!(
        reopened.project_consumed(&second).await?,
        SocialGraphIndexProcessOutcome::Projected(rustok_index::MutationApplyOutcome::Duplicate {
            source_version: 1,
        })
    );
    reopened.acknowledge_consumed(&second).await?;
    assert_eq!(
        broker
            .committed_group_offsets(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, second.topic())
            .await?
            .get(&second.partition())
            .copied(),
        second.offset()
    );

    let poison_envelope = follow_change(tenant)?;
    broker.publish_contract(poison_envelope.clone()).await?;
    let poison = timeout(RECEIVE_TIMEOUT, reopened.receive_next())
        .await??
        .ok_or_else(|| invalid_data("expected the relation selected for dead lettering"))?;
    assert_eq!(poison.envelope().id(), poison_envelope.id());
    let failure_code = "social_graph.index.projection_invalid";
    assert_eq!(
        reopened
            .publish_consumed_to_dlq(&poison, failure_code, 1)
            .await?,
        SocialGraphIndexDlqPublishOutcome::Published
    );
    reopened.shutdown().await?;

    let recovered = open_standalone_consumer(&broker, evidence.db.clone()).await?;
    let redelivered = timeout(RECEIVE_TIMEOUT, recovered.receive_next())
        .await??
        .ok_or_else(|| invalid_data("expected the unacknowledged dead-lettered relation"))?;
    assert_eq!(redelivered.envelope().id(), poison_envelope.id());
    assert_eq!(redelivered.offset(), poison.offset());
    assert_eq!(
        recovered
            .publish_consumed_to_dlq(&redelivered, failure_code, 1)
            .await?,
        SocialGraphIndexDlqPublishOutcome::PreviouslyPublished
    );
    assert_eq!(
        recovered.project_consumed(&redelivered).await?,
        SocialGraphIndexProcessOutcome::DeadLettered {
            error_code: SOCIAL_GRAPH_INDEX_DLQ_RECEIPT_RECOVERED_CODE,
        }
    );
    recovered.acknowledge_consumed(&redelivered).await?;
    let receipt = recovered
        .consumed_dlq_receipt(&redelivered)
        .await?
        .ok_or_else(|| invalid_data("expected the decoded DLQ receipt"))?;
    assert_eq!(receipt.state, SocialGraphIndexDlqReceiptState::Acknowledged);
    assert_eq!(
        broker
            .committed_group_offsets(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, redelivered.topic())
            .await?
            .get(&redelivered.partition())
            .copied(),
        redelivered.offset()
    );
    assert!(!schema.has_table("sys_events").await?);
    recovered.shutdown().await?;
    broker.shutdown().await?;
    evidence.cleanup().await
}

fn follow_change(tenant: Uuid) -> TestResult<ContractEventEnvelope> {
    Ok(ContractEventEnvelope::new(
        tenant,
        None,
        SocialGraphRelationEvent::RelationStateChanged {
            relation_id: Uuid::new_v4(),
            source_user_id: Uuid::new_v4(),
            target_user_id: Uuid::new_v4(),
            relation_kind: "follow".into(),
            active: true,
            revision: 1,
        },
    )?)
}

#[tokio::test]
async fn raw_poison_persists_published_before_source_acknowledgement() -> TestResult<()> {
    let Some(evidence) = PostgresIggyEvidence::setup("published_before_ack").await? else {
        return Ok(());
    };

    let stream = evidence.config.topology.stream_name.clone();
    let dlq_group = unique_name("ordering-dlq");
    let transport = Arc::new(IggyTransport::new(evidence.config.clone()).await?);
    let consumer = open_standalone_consumer(&transport, evidence.db.clone()).await?;
    let mut dlq_cursor = evidence
        .fixture
        .open_consumer_group(&stream, "dlq", &dlq_group)
        .await?;

    let first_payload = vec![0xff, 0x00, 0x31, 0x01];
    let second_payload = vec![0xff, 0x00, 0x31, 0x02];
    publish_fixture(&evidence.fixture, &stream, first_payload.clone()).await?;
    publish_fixture(&evidence.fixture, &stream, second_payload.clone()).await?;

    let failure = receive_decode_failure(&consumer).await?;
    assert_eq!(failure.raw_payload(), first_payload.as_slice());
    let first_offset = failure.offset();
    let identity = poison_identity(&failure)?;
    let store = ConsumerPoisonReceiptStore::new(evidence.db.clone());
    let publisher_id = Uuid::new_v4();

    assert_eq!(
        store
            .reserve_and_claim(
                &identity,
                failure.stable_error_code(),
                1,
                publisher_id,
                PUBLISH_LEASE,
            )
            .await?
            .claim,
        ConsumerPoisonPublishClaim::Claimed
    );
    assert_receipt_state(&store, &identity, ConsumerPoisonReceiptState::Publishing).await?;

    consumer.publish_decode_failure_to_dlq(&failure).await?;
    let physical_dlq = receive_cursor_message(&mut dlq_cursor).await?;
    assert_eq!(physical_dlq.payload.as_slice(), first_payload.as_slice());
    acknowledge_cursor_message(&mut dlq_cursor, &physical_dlq).await?;
    assert_receipt_state(&store, &identity, ConsumerPoisonReceiptState::Publishing).await?;

    store.mark_published(&identity, publisher_id).await?;
    assert_receipt_state(&store, &identity, ConsumerPoisonReceiptState::Published).await?;

    consumer.acknowledge_decode_failure(&failure).await?;
    assert_receipt_state(&store, &identity, ConsumerPoisonReceiptState::Published).await?;
    store.mark_acknowledged(&identity).await?;
    assert_receipt_state(&store, &identity, ConsumerPoisonReceiptState::Acknowledged).await?;

    let next_failure = receive_decode_failure(&consumer).await?;
    assert_eq!(next_failure.raw_payload(), second_payload.as_slice());
    assert!(next_failure.offset() > first_offset);

    consumer.shutdown().await?;
    dlq_cursor.shutdown().await?;
    transport.shutdown().await?;
    evidence.cleanup().await
}

#[tokio::test]
async fn published_redelivery_is_acknowledgement_only_without_republication() -> TestResult<()> {
    let Some(evidence) = PostgresIggyEvidence::setup("ack_only_redelivery").await? else {
        return Ok(());
    };

    let stream = evidence.config.topology.stream_name.clone();
    let dlq_group = unique_name("recovery-dlq");
    let first_transport = Arc::new(IggyTransport::new(evidence.config.clone()).await?);
    let first_consumer = open_standalone_consumer(&first_transport, evidence.db.clone()).await?;
    let mut dlq_cursor = evidence
        .fixture
        .open_consumer_group(&stream, "dlq", &dlq_group)
        .await?;

    let first_payload = vec![0xff, 0x00, 0x41, 0x01];
    let second_payload = vec![0xff, 0x00, 0x41, 0x02];
    publish_fixture(&evidence.fixture, &stream, first_payload.clone()).await?;
    publish_fixture(&evidence.fixture, &stream, second_payload.clone()).await?;

    let first_failure = receive_decode_failure(&first_consumer).await?;
    let first_offset = first_failure.offset();
    let first_delivery_id = first_failure.delivery_id();
    let identity = poison_identity(&first_failure)?;
    let store = ConsumerPoisonReceiptStore::new(evidence.db.clone());
    let publisher_id = Uuid::new_v4();

    assert_eq!(
        store
            .reserve_and_claim(
                &identity,
                first_failure.stable_error_code(),
                1,
                publisher_id,
                PUBLISH_LEASE,
            )
            .await?
            .claim,
        ConsumerPoisonPublishClaim::Claimed
    );
    first_consumer
        .publish_decode_failure_to_dlq(&first_failure)
        .await?;
    let physical_dlq = receive_cursor_message(&mut dlq_cursor).await?;
    assert_eq!(physical_dlq.payload.as_slice(), first_payload.as_slice());
    acknowledge_cursor_message(&mut dlq_cursor, &physical_dlq).await?;
    store.mark_published(&identity, publisher_id).await?;
    assert_receipt_state(&store, &identity, ConsumerPoisonReceiptState::Published).await?;

    first_consumer.shutdown().await?;
    first_transport.shutdown().await?;

    let reopened_transport = Arc::new(IggyTransport::new(evidence.config.clone()).await?);
    let reopened_consumer =
        open_standalone_consumer(&reopened_transport, evidence.db.clone()).await?;
    let redelivered = receive_decode_failure(&reopened_consumer).await?;
    assert_eq!(redelivered.offset(), first_offset);
    assert_eq!(redelivered.delivery_id(), first_delivery_id);
    assert_eq!(redelivered.raw_payload(), first_payload.as_slice());

    assert_eq!(
        store
            .reserve_and_claim(
                &poison_identity(&redelivered)?,
                redelivered.stable_error_code(),
                9,
                Uuid::new_v4(),
                PUBLISH_LEASE,
            )
            .await?
            .claim,
        ConsumerPoisonPublishClaim::AlreadyPublished
    );
    reopened_consumer
        .acknowledge_decode_failure(&redelivered)
        .await?;
    store.mark_acknowledged(&identity).await?;
    assert_receipt_state(&store, &identity, ConsumerPoisonReceiptState::Acknowledged).await?;

    assert_no_second_dlq_message(&mut dlq_cursor).await?;
    let next_failure = receive_decode_failure(&reopened_consumer).await?;
    assert_eq!(next_failure.raw_payload(), second_payload.as_slice());
    assert!(next_failure.offset() > first_offset);

    reopened_consumer.shutdown().await?;
    dlq_cursor.shutdown().await?;
    reopened_transport.shutdown().await?;
    evidence.cleanup().await
}

async fn publish_fixture(
    connector: &ExternalConnector,
    stream: &str,
    payload: Vec<u8>,
) -> TestResult<()> {
    connector
        .publish(PublishRequest::new(
            stream,
            "domain",
            "raw-poison-ordering-fixture",
            payload,
            Uuid::new_v4().to_string(),
        ))
        .await?;
    Ok(())
}

async fn receive_decode_failure(consumer: &FixtureConsumer) -> TestResult<ContractDecodeFailure> {
    let delivery = timeout(RECEIVE_TIMEOUT, consumer.receive_delivery())
        .await
        .map_err(|_| invalid_data("timed out waiting for a Social Graph raw poison delivery"))??
        .ok_or_else(|| invalid_data("Social Graph source cursor ended before a delivery"))?;
    match delivery {
        ContractDelivery::DecodeFailure(failure) => Ok(*failure),
        ContractDelivery::Event(_) => Err(invalid_data(
            "malformed ordering fixture unexpectedly decoded as a registered contract event",
        )
        .into()),
    }
}

async fn receive_cursor_message(
    cursor: &mut Box<dyn ConsumerCursor>,
) -> TestResult<SubscriberMessage> {
    let message = timeout(RECEIVE_TIMEOUT, cursor.receive())
        .await
        .map_err(|_| invalid_data("timed out waiting for a raw poison DLQ message"))??;
    message.ok_or_else(|| {
        Box::<dyn Error + Send + Sync>::from(invalid_data(
            "raw poison DLQ cursor ended before a message",
        ))
    })
}

async fn acknowledge_cursor_message(
    cursor: &mut Box<dyn ConsumerCursor>,
    message: &SubscriberMessage,
) -> TestResult<()> {
    let token = message
        .metadata
        .ack_token
        .as_deref()
        .ok_or_else(|| invalid_data("raw poison DLQ message has no acknowledgement token"))?;
    cursor.acknowledge(token).await?;
    Ok(())
}

async fn assert_no_second_dlq_message(cursor: &mut Box<dyn ConsumerCursor>) -> TestResult<()> {
    match timeout(NO_SECOND_DLQ_TIMEOUT, cursor.receive()).await {
        Err(_) | Ok(Ok(None)) => Ok(()),
        Ok(Ok(Some(_))) => Err(invalid_data(
            "acknowledgement-only recovery unexpectedly published another DLQ message",
        )
        .into()),
        Ok(Err(error)) => Err(error.into()),
    }
}

async fn assert_receipt_state(
    store: &ConsumerPoisonReceiptStore,
    identity: &ConsumerPoisonIdentity,
    expected: ConsumerPoisonReceiptState,
) -> TestResult<()> {
    let receipt = store
        .find(identity)
        .await?
        .ok_or_else(|| invalid_data("expected neutral poison receipt was not found"))?;
    assert_eq!(receipt.state, expected);
    Ok(())
}

fn poison_identity(
    failure: &ContractDecodeFailure,
) -> Result<ConsumerPoisonIdentity, rustok_iggy_connector::migrations::ConsumerPoisonReceiptError> {
    ConsumerPoisonIdentity::new(
        failure.delivery_id(),
        SOCIAL_GRAPH_INDEX_CONSUMER_GROUP,
        failure.stream(),
        failure.topic(),
        failure.partition(),
        failure.offset(),
        failure.raw_payload().to_vec(),
    )
}

fn postgres_database_url() -> Option<String> {
    env::var(DATABASE_ENV)
        .ok()
        .filter(|url| url.starts_with("postgres://") || url.starts_with("postgresql://"))
}

fn external_iggy_config(scope: &str) -> TestResult<Option<IggyConfig>> {
    let address = match env::var(ADDRESS_ENV) {
        Ok(value) => bounded_env(ADDRESS_ENV, value, 255)?,
        Err(env::VarError::NotPresent) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if address.contains("://") || address.contains('@') || address.contains('?') {
        return Err(invalid_data(format!(
            "{ADDRESS_ENV} must be host:port without scheme, credentials, or query"
        ))
        .into());
    }

    let username = optional_bounded_env(USERNAME_ENV, 191)?;
    let password = optional_bounded_env(PASSWORD_ENV, 191)?;
    if username.is_empty() != password.is_empty() {
        return Err(invalid_data(
            "raw poison PostgreSQL/Iggy username and password must both be set or both be empty",
        )
        .into());
    }

    Ok(Some(IggyConfig {
        mode: IggyMode::External,
        serialization: SerializationFormat::Json,
        external: ExternalConfig {
            addresses: vec![address],
            protocol: "tcp".to_string(),
            username,
            password,
            tls_enabled: false,
            tls_domain: None,
            tls_ca_file: None,
        },
        topology: TopologyConfig {
            stream_name: unique_name(scope),
            domain_partitions: 1,
            replication_factor: 1,
            ..TopologyConfig::default()
        },
        ..IggyConfig::default()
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

async fn connect_in_schema(
    database_url: &str,
    schema_name: &str,
) -> TestResult<DatabaseConnection> {
    let db = connect(database_url).await?;
    db.execute_unprepared(&format!(r#"SET search_path TO "{schema_name}", public"#))
        .await?;
    Ok(db)
}

fn sanitize_identifier(value: &str) -> String {
    let normalized = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect::<String>();
    let normalized = normalized.trim_matches('_');
    if normalized.is_empty() {
        "test".to_string()
    } else {
        normalized.to_string()
    }
}

fn unique_name(scope: &str) -> String {
    format!("rustok-sg-poison-{scope}-{}", Uuid::new_v4().simple())
}

fn invalid_data(message: impl Into<String>) -> IoError {
    IoError::new(ErrorKind::InvalidData, message.into())
}

impl FixtureConsumer {
    pub async fn receive_next(&self) -> rustok_core::Result<Option<ContractEventDelivery>> {
        match self.cursor().receive_delivery().await? {
            Some(ContractDelivery::Event(delivery)) => Ok(Some(delivery)),
            Some(ContractDelivery::DecodeFailure(_)) => Err(rustok_core::Error::Validation(
                "expected decoded fixture event".into(),
            )),
            None => Ok(None),
        }
    }
    pub async fn acknowledge_consumed(
        &self,
        delivery: &ContractEventDelivery,
    ) -> Result<(), SocialGraphIndexConsumerError> {
        self.owner()
            .acknowledge_consumed(delivery, |event| async move {
                self.cursor().acknowledge(&event).await
            })
            .await
    }
    pub async fn publish_consumed_to_dlq(
        &self,
        delivery: &ContractEventDelivery,
        code: &str,
        attempts: u32,
    ) -> Result<SocialGraphIndexDlqPublishOutcome, SocialGraphIndexConsumerError> {
        self.owner()
            .publish_consumed_to_dlq(delivery, code, attempts, |poison| async move {
                self.cursor().publish_poison(&poison).await
            })
            .await
    }
    pub async fn shutdown(&self) -> rustok_core::Result<()> {
        self.cursor().shutdown().await
    }
}
