//! Transactional PostgreSQL handoff to Iggy. This adapter is independent of Outbox.

use pgwire_replication::{
    client::{ReplicationClient, ReplicationEvent},
    config::ReplicationConfig,
    lsn::Lsn,
};
use rustok_core::events::{ContractEventWriteOnceError, EventTransport, TransactionalEventWriter};
use rustok_core::{Error, Result};
use rustok_events::{ContractEventEnvelope, ContractEventPayload, EventEnvelope};
use rustok_iggy_connector::TopicDurability;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, Statement,
    TransactionTrait,
};
use sha2::{Digest, Sha256};
use std::any::Any;
use std::sync::Arc;
use uuid::Uuid;

use crate::IggyTransport;

const EVENT_PREFIX: &str = "rustok.events";

/// Writes an envelope into the same transaction as its owner mutation.
#[derive(Debug, Clone)]
pub struct PostgresEventJournal {
    slot: String,
}

impl PostgresEventJournal {
    pub fn new(slot: impl Into<String>) -> Result<Self> {
        let slot = slot.into();
        validate_replication_identifier(&slot)?;
        Ok(Self { slot })
    }

    pub async fn append_root(
        &self,
        txn: &DatabaseTransaction,
        envelope: EventEnvelope,
    ) -> Result<()> {
        let envelope = ContractEventEnvelope::from_root_envelope(envelope)
            .map_err(|error| Error::Validation(error.to_string()))?;
        self.append_contract(txn, &envelope).await
    }

    pub async fn append_contract(
        &self,
        txn: &DatabaseTransaction,
        envelope: &ContractEventEnvelope,
    ) -> Result<()> {
        match self.append(txn, envelope).await? {
            AppendStatus::Appended => Ok(()),
            AppendStatus::Replay | AppendStatus::Conflict => {
                Err(publication_conflict(envelope.id()))
            }
        }
    }

    async fn append(
        &self,
        txn: &DatabaseTransaction,
        envelope: &ContractEventEnvelope,
    ) -> Result<AppendStatus> {
        if txn.get_database_backend() != DbBackend::Postgres {
            return Err(Error::Validation(
                "the Iggy event journal requires PostgreSQL".to_owned(),
            ));
        }
        envelope
            .validate_registered_schema()
            .map_err(|error| Error::Validation(error.to_string()))?;
        let content = serde_json::to_vec(envelope)?;
        let id = envelope.id();
        let hash = publication_hash(envelope)?;
        let emitted = txn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "WITH reservation AS (
                    INSERT INTO iggy_event_publications (event_id, publication_hash)
                    SELECT $4, $5
                    WHERE pg_catalog.current_setting('wal_level') = 'logical'
                      AND pg_catalog.current_setting('synchronous_commit') <> 'off'
                      AND EXISTS (
                        SELECT 1 FROM pg_catalog.pg_replication_slots
                        WHERE slot_name::text = $3::text AND database = pg_catalog.current_database()
                          AND slot_type = 'logical' AND plugin = 'pgoutput' AND NOT temporary
                          AND wal_status IN ('reserved', 'extended')
                          AND confirmed_flush_lsn IS NOT NULL
                      )
                    ON CONFLICT (event_id) DO NOTHING
                    RETURNING event_id, publication_hash
                 )
                 SELECT event_id, publication_hash,
                        pg_catalog.pg_logical_emit_message(true, $1::text, $2::bytea)::text AS position
                 FROM reservation",
                [
                    EVENT_PREFIX.into(),
                    content.into(),
                    self.slot.clone().into(),
                    id.into(),
                    hash.clone().into(),
                ],
            ))
            .await?;
        if let Some(emitted) = emitted {
            if emitted.try_get::<Uuid>("", "event_id")? != id
                || emitted.try_get::<Vec<u8>>("", "publication_hash")? != hash
            {
                return Err(Error::External(
                    "Iggy publication reservation changed".into(),
                ));
            }
            return Ok(AppendStatus::Appended);
        }

        let stored = txn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT publication_hash FROM iggy_event_publications WHERE event_id = $1",
                [id.into()],
            ))
            .await?
            .ok_or_else(|| {
                Error::External(format!(
                    "PostgreSQL event journal could not reserve event {id}; verify synchronous commit and WAL slot {}",
                    self.slot
                ))
            })?;
        if stored.try_get::<Vec<u8>>("", "publication_hash")? == hash {
            Ok(AppendStatus::Replay)
        } else {
            Ok(AppendStatus::Conflict)
        }
    }

    /// Opens from the slot's confirmed position. PostgreSQL grants one live
    /// reader exclusive ownership of a logical replication slot.
    pub async fn open_publisher(
        &self,
        mut config: ReplicationConfig,
        broker: Arc<IggyTransport>,
    ) -> Result<PostgresJournalPublisher> {
        if config.slot != self.slot {
            return Err(Error::Validation(
                "journal writer and publisher must use the same replication slot".to_owned(),
            ));
        }
        let [publication] = config.publication.names() else {
            return Err(Error::Validation(
                "the event journal requires one dedicated PostgreSQL publication".to_owned(),
            ));
        };
        validate_replication_identifier(publication)?;
        if config.buffer_events == 0 {
            return Err(Error::Validation(
                "the event journal receive buffer must be nonzero".to_owned(),
            ));
        }
        if broker.config().topology.durability != TopicDurability::Persisted {
            return Err(Error::Validation(
                "the event journal requires persisted Iggy acknowledgements".to_owned(),
            ));
        }
        broker.verify_admitted_route().await?;
        config.start_lsn = Lsn::ZERO;
        config.ack_lsn = Some(Lsn::ZERO);
        config.stop_at_lsn = None;
        let mut client = ReplicationClient::connect(config)
            .await
            .map_err(replication_error)?;
        client.wait_started().await.map_err(replication_error)?;
        Ok(PostgresJournalPublisher { client, broker })
    }
}

#[async_trait::async_trait]
impl TransactionalEventWriter for PostgresEventJournal {
    async fn write_event(
        &self,
        transaction: &DatabaseTransaction,
        envelope: EventEnvelope,
    ) -> Result<()> {
        self.append_root(transaction, envelope).await
    }
}

/// Producer entrypoint for the Iggy profile. All events use the same journal
/// route whether the caller supplies a transaction or publishes on its own.
pub struct PostgresJournalTransport {
    db: DatabaseConnection,
    journal: PostgresEventJournal,
}

impl PostgresJournalTransport {
    pub fn new(db: DatabaseConnection, journal: PostgresEventJournal) -> Result<Self> {
        if db.get_database_backend() != DbBackend::Postgres {
            return Err(Error::Validation(
                "the Iggy event journal requires PostgreSQL".into(),
            ));
        }
        Ok(Self { db, journal })
    }
}

#[async_trait::async_trait]
impl EventTransport for PostgresJournalTransport {
    async fn publish(&self, envelope: EventEnvelope) -> Result<()> {
        let envelope = ContractEventEnvelope::from_root_envelope(envelope)
            .map_err(|error| Error::Validation(error.to_string()))?;
        self.publish_contract(envelope).await
    }

    async fn publish_contract(&self, envelope: ContractEventEnvelope) -> Result<()> {
        let txn = self.db.begin().await?;
        if self.journal.append(&txn, &envelope).await? == AppendStatus::Conflict {
            return Err(publication_conflict(envelope.id()));
        }
        txn.commit().await?;
        Ok(())
    }

    fn supports_transactional_writes(&self) -> bool {
        true
    }

    async fn write_root_in_transaction(
        &self,
        txn: &DatabaseTransaction,
        envelope: EventEnvelope,
    ) -> Result<()> {
        self.journal.append_root(txn, envelope).await
    }

    async fn write_contract_in_transaction(
        &self,
        txn: &DatabaseTransaction,
        envelope: ContractEventEnvelope,
    ) -> Result<()> {
        self.journal.append_contract(txn, &envelope).await
    }

    async fn write_contract_once_in_transaction(
        &self,
        txn: &DatabaseTransaction,
        envelope: ContractEventEnvelope,
    ) -> std::result::Result<Uuid, ContractEventWriteOnceError> {
        let id = envelope.id();
        match self.journal.append(txn, &envelope).await {
            Ok(AppendStatus::Appended | AppendStatus::Replay) => Ok(id),
            Ok(AppendStatus::Conflict) => Err(ContractEventWriteOnceError::Conflict),
            Err(error) => {
                tracing::error!(%id, %error, "Iggy event write-once admission failed");
                Err(ContractEventWriteOnceError::Unavailable)
            }
        }
    }

    fn reliability_level(&self) -> rustok_core::events::ReliabilityLevel {
        rustok_core::events::ReliabilityLevel::Streaming
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[derive(PartialEq, Eq)]
enum AppendStatus {
    Appended,
    Replay,
    Conflict,
}

fn publication_conflict(id: Uuid) -> Error {
    Error::Validation(format!(
        "Iggy event publication {id} conflicts with an existing identity"
    ))
}

fn publication_hash(envelope: &ContractEventEnvelope) -> Result<Vec<u8>> {
    let payload = envelope
        .payload()
        .map_err(|error| Error::Validation(error.to_string()))?;
    let mut facts = serde_json::to_value((
        envelope.id(),
        envelope.tenant_id(),
        envelope.actor_id(),
        envelope.correlation_id(),
        envelope.causation_id(),
        envelope.event_type(),
        envelope.schema_version(),
        payload,
    ))?;
    facts.sort_all_objects();
    Ok(Sha256::digest(serde_json::to_vec(&facts)?).to_vec())
}

/// One connected publisher. Failing or cancelling a forwarding pass drops
/// the reader. A replacement resumes from PostgreSQL's confirmed position.
pub struct PostgresJournalPublisher {
    client: ReplicationClient,
    broker: Arc<IggyTransport>,
}

impl PostgresJournalPublisher {
    /// Forwards one transaction containing RusToK messages. The client uses
    /// pgoutput protocol 1, so PostgreSQL emits these messages after commit.
    /// Feedback advances only after all messages and the matching Commit.
    pub async fn forward_transaction(mut self) -> Result<Self> {
        let mut transaction = None;
        let mut published = false;
        while let Some(event) = self.client.recv().await.map_err(replication_error)? {
            match event {
                ReplicationEvent::Begin { final_lsn, .. } => {
                    if transaction.replace(final_lsn).is_some() {
                        return Err(invalid_transaction());
                    }
                }
                ReplicationEvent::Message {
                    transactional,
                    prefix,
                    content,
                    ..
                } if prefix == EVENT_PREFIX => {
                    if !transactional || transaction.is_none() {
                        return Err(invalid_transaction());
                    }
                    let envelope: ContractEventEnvelope = serde_json::from_slice(&content)?;
                    envelope
                        .validate_registered_schema()
                        .map_err(|error| Error::Validation(error.to_string()))?;
                    // The broker transport verifies the admitted topic and
                    // its durability immediately before each send.
                    match envelope
                        .payload()
                        .map_err(|error| Error::Validation(error.to_string()))?
                    {
                        ContractEventPayload::Root(_) => {
                            let root = envelope
                                .into_root_envelope()
                                .map_err(|error| Error::Validation(error.to_string()))?;
                            self.broker.publish(root).await?;
                        }
                        _ => self.broker.publish_contract(envelope).await?,
                    }
                    published = true;
                }
                ReplicationEvent::Commit { lsn, end_lsn, .. } => {
                    if transaction.take() != Some(lsn) || end_lsn <= lsn {
                        return Err(invalid_transaction());
                    }
                    self.client.update_applied_lsn(end_lsn);
                    if published {
                        return Ok(self);
                    }
                }
                ReplicationEvent::XLogData { .. } => {
                    return Err(Error::Validation(
                        "the dedicated event publication must not include table changes".to_owned(),
                    ));
                }
                ReplicationEvent::KeepAlive { .. } | ReplicationEvent::Message { .. } => {}
                ReplicationEvent::StoppedAt { .. } => break,
            }
        }
        Err(Error::External(
            "PostgreSQL event journal stream ended".to_owned(),
        ))
    }

    pub async fn shutdown(mut self) -> Result<()> {
        self.client.shutdown().await.map_err(replication_error)
    }
}

fn validate_replication_identifier(name: &str) -> Result<()> {
    let mut bytes = name.bytes();
    if name.len() > 63
        || !matches!(bytes.next(), Some(b'a'..=b'z' | b'_'))
        || !bytes.all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_'))
    {
        return Err(Error::Validation(
            "invalid PostgreSQL event journal replication identifier".to_owned(),
        ));
    }
    Ok(())
}

fn replication_error(error: pgwire_replication::PgWireError) -> Error {
    Error::External(format!(
        "PostgreSQL event journal replication failed: {error}"
    ))
}

fn invalid_transaction() -> Error {
    Error::External("invalid PostgreSQL event journal transaction boundary".to_owned())
}
