//! Transactional PostgreSQL handoff to Iggy. This adapter is independent of Outbox.

pub use pgwire_replication::config::{ReplicationConfig, TlsConfig};
use pgwire_replication::{
    client::{ReplicationClient, ReplicationEvent},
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
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;
use uuid::Uuid;

use crate::IggyTransport;

const EVENT_PREFIX: &str = "rustok.events";
const HEARTBEAT_PREFIX: &str = "rustok.events.heartbeat";
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(10);
const SLOT_RELEASE_TIMEOUT: Duration = Duration::from_secs(3);
const SLOT_RELEASE_POLL_INTERVAL: Duration = Duration::from_millis(20);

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
                        SELECT 1 FROM pg_catalog.pg_replication_slots slot
                        JOIN iggy_journal_checkpoint checkpoint
                          ON checkpoint.slot_name = slot.slot_name
                         AND checkpoint.database_oid = slot.datoid
                        WHERE slot.slot_name::text = $3::text
                          AND slot.database = pg_catalog.current_database()
                          AND slot.slot_type = 'logical' AND slot.plugin = 'pgoutput'
                          AND NOT slot.temporary AND slot.wal_status IN ('reserved', 'extended')
                          AND checkpoint.broker_route IS NOT NULL
                          AND slot.confirmed_flush_lsn BETWEEN checkpoint.initial_lsn
                                                         AND checkpoint.admitted_lsn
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
                    "PostgreSQL event journal could not reserve event {id}; verify synchronous commit and the admitted broker route and checkpoint for WAL slot {}",
                    self.slot
                ))
            })?;
        if stored.try_get::<Vec<u8>>("", "publication_hash")? == hash {
            Ok(AppendStatus::Replay)
        } else {
            Ok(AppendStatus::Conflict)
        }
    }

    async fn open_publisher(
        &self,
        db: &DatabaseConnection,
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
        let publication = publication.to_owned();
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
        let before = self.read_slot(db, &publication).await?;
        if before.active_pid.is_some() {
            return Err(Error::External(
                "PostgreSQL event journal slot already has a reader".into(),
            ));
        }
        let route = broker.admitted_route_fingerprint();
        self.verify_checkpoint(db, &before, route).await?;
        broker.verify_admitted_route().await?;
        config.start_lsn = Lsn::ZERO;
        config.ack_lsn = Some(Lsn::ZERO);
        config.stop_at_lsn = None;
        let mut client = ReplicationClient::connect_gated(config)
            .await
            .map_err(replication_error)?;
        let identity = client.identify_system().await.map_err(replication_error)?;
        if identity.system_id != before.system_id
            || identity.dbname.as_deref() != Some(before.database.as_str())
        {
            return Err(Error::Validation(
                "PostgreSQL event journal reader connected to a different database".into(),
            ));
        }
        let rows = client
            .simple_query(
                "SELECT pg_catalog.pg_backend_pid()::text WHERE NOT pg_catalog.pg_is_in_recovery()",
            )
            .await
            .map_err(replication_error)?;
        let pid = replication_backend_pid(&rows).ok_or_else(|| {
            Error::Validation("PostgreSQL event journal reader requires a primary".into())
        })?;
        client.start().await.map_err(replication_error)?;
        client.wait_started().await.map_err(replication_error)?;
        let mut after = self.read_slot(db, &publication).await?;
        if after.active_pid.take() != Some(pid) || before != after {
            return Err(Error::External(
                "PostgreSQL event journal slot changed while opening the reader".into(),
            ));
        }
        if !self.verify_checkpoint(db, &after, route).await? {
            self.bind_broker_route(db, pid, route).await?;
        }
        Ok(PostgresJournalPublisher {
            client,
            broker,
            db: db.clone(),
            slot: self.slot.clone(),
            slot_pid: pid,
            transaction: None,
            checkpoint_eligible: false,
            next_heartbeat: Instant::now() + HEARTBEAT_INTERVAL,
        })
    }

    /// Checks the writer-side slot and retained position before selecting the profile.
    /// Full route admission still verifies the live replication session and broker.
    pub async fn verify_initialized_checkpoint(
        &self,
        db: &DatabaseConnection,
        publication: &str,
    ) -> Result<()> {
        validate_replication_identifier(publication)?;
        let slot = self.read_slot(db, publication).await?;
        self.checkpoint_broker_route(db, &slot).await.map(|_| ())
    }

    async fn verify_checkpoint(
        &self,
        db: &DatabaseConnection,
        slot: &JournalSlot,
        route: &str,
    ) -> Result<bool> {
        match self.checkpoint_broker_route(db, slot).await?.as_deref() {
            None => Ok(false),
            Some(saved) if saved == route => Ok(true),
            Some(_) => Err(Error::Validation(
                "Iggy broker route differs from the saved journal checkpoint".into(),
            )),
        }
    }

    async fn checkpoint_broker_route(
        &self,
        db: &DatabaseConnection,
        slot: &JournalSlot,
    ) -> Result<Option<String>> {
        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT broker_route FROM iggy_journal_checkpoint
                 WHERE slot_name::text = $1 AND system_id = $2
                   AND database_oid::text = $3 AND publication_oid::text = $4
                   AND $5::text::pg_lsn BETWEEN initial_lsn AND admitted_lsn",
                [
                    self.slot.as_str().into(),
                    slot.system_id.as_str().into(),
                    slot.database_oid.as_str().into(),
                    slot.publication_oid.as_str().into(),
                    slot.confirmed_lsn.as_str().into(),
                ],
            ))
            .await?
            .ok_or_else(|| {
                Error::Validation(
                    "PostgreSQL event journal slot is outside its initialized checkpoint".into(),
                )
            })?;
        Ok(row.try_get("", "broker_route")?)
    }

    async fn bind_broker_route(
        &self,
        db: &DatabaseConnection,
        pid: i32,
        route: &str,
    ) -> Result<()> {
        let updated = db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE iggy_journal_checkpoint AS checkpoint SET broker_route = $3
                 FROM pg_catalog.pg_replication_slots slot
                 WHERE slot.slot_name = checkpoint.slot_name AND slot.datoid = checkpoint.database_oid
                   AND slot.slot_name::text = $1 AND slot.active_pid = $2
                   AND checkpoint.broker_route IS NULL
                   AND slot.wal_status IN ('reserved', 'extended')
                   AND slot.confirmed_flush_lsn BETWEEN checkpoint.initial_lsn AND checkpoint.admitted_lsn
                   AND pg_catalog.current_setting('synchronous_commit') <> 'off'",
                [self.slot.as_str().into(), pid.into(), route.into()],
            ))
            .await?;
        if updated.rows_affected() != 1 {
            return Err(Error::External(
                "PostgreSQL event journal could not bind the broker route before publishing WAL"
                    .into(),
            ));
        }
        Ok(())
    }

    async fn read_slot(&self, db: &DatabaseConnection, publication: &str) -> Result<JournalSlot> {
        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT control.system_identifier::text AS system_id,
                        slot.database::text AS database, slot.datoid::text AS database_oid,
                        slot.active_pid, slot.restart_lsn::text AS restart_lsn,
                        slot.confirmed_flush_lsn::text AS confirmed_lsn,
                        publication.oid::text AS publication_oid
                 FROM pg_catalog.pg_replication_slots slot
                 CROSS JOIN pg_catalog.pg_control_system() control
                 JOIN pg_catalog.pg_publication publication ON publication.pubname::text = $2
                 WHERE slot.slot_name::text = $1
                   AND slot.database = pg_catalog.current_database()
                   AND slot.slot_type = 'logical' AND slot.plugin = 'pgoutput'
                   AND NOT slot.temporary AND slot.wal_status IN ('reserved', 'extended')
                   AND slot.restart_lsn IS NOT NULL AND slot.confirmed_flush_lsn IS NOT NULL
                   AND NOT pg_catalog.pg_is_in_recovery()
                   AND NOT publication.puballtables
                   AND NOT EXISTS (
                       SELECT 1 FROM pg_catalog.pg_publication_rel rel
                       WHERE rel.prpubid = publication.oid
                   )
                   AND NOT EXISTS (
                       SELECT 1 FROM pg_catalog.pg_publication_namespace ns
                       WHERE ns.pnpubid = publication.oid
                   )",
                [self.slot.as_str().into(), publication.into()],
            ))
            .await?
            .ok_or_else(|| Error::Validation(
                "PostgreSQL event journal requires a retained logical slot and an empty publication on its primary database".into(),
            ))?;
        Ok(JournalSlot {
            system_id: row.try_get("", "system_id")?,
            database: row.try_get("", "database")?,
            database_oid: row.try_get("", "database_oid")?,
            active_pid: row.try_get("", "active_pid")?,
            restart_lsn: row.try_get("", "restart_lsn")?,
            confirmed_lsn: row.try_get("", "confirmed_lsn")?,
            publication_oid: row.try_get("", "publication_oid")?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct JournalSlot {
    system_id: String,
    database: String,
    database_oid: String,
    active_pid: Option<i32>,
    restart_lsn: String,
    confirmed_lsn: String,
    publication_oid: String,
}

fn replication_backend_pid(rows: &[pgwire_replication::QueryRow]) -> Option<i32> {
    let [row] = rows else {
        return None;
    };
    let [Some(pid)] = row.as_slice() else {
        return None;
    };
    let pid = std::str::from_utf8(pid).ok()?.parse().ok()?;
    (pid > 0).then_some(pid)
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

    /// Composes a writer for an independently hosted owner sharing the admitted database.
    /// The deployment's publisher owns the slot and broker connection. An initialized
    /// checkpoint awaiting broker admission blocks writers during cutover.
    pub async fn from_bound_checkpoint(db: DatabaseConnection) -> Result<Option<Self>> {
        if db.get_database_backend() != DbBackend::Postgres
            || !sea_orm_migration::SchemaManager::new(&db)
                .has_table("iggy_journal_checkpoint")
                .await?
        {
            return Ok(None);
        }

        let Some(checkpoint) = db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT checkpoint.slot_name::text AS slot,
                        publication.pubname::text AS publication
                 FROM iggy_journal_checkpoint checkpoint
                 LEFT JOIN pg_catalog.pg_publication publication
                   ON publication.oid = checkpoint.publication_oid
                 WHERE checkpoint.singleton",
            ))
            .await?
        else {
            return Ok(None);
        };
        let journal = PostgresEventJournal::new(checkpoint.try_get::<String>("", "slot")?)?;
        let publication = checkpoint
            .try_get::<Option<String>>("", "publication")?
            .ok_or_else(|| Error::Validation("Iggy journal publication is missing".into()))?;
        let slot = journal.read_slot(&db, &publication).await?;
        if journal.checkpoint_broker_route(&db, &slot).await?.is_none() {
            return Err(Error::Validation(
                "Iggy journal checkpoint is initialized but its broker route is not admitted"
                    .into(),
            ));
        }
        db.execute_unprepared("SELECT publication_hash FROM iggy_event_publications LIMIT 0")
            .await?;
        Self::new(db, journal).map(Some)
    }

    /// Enrolls a fresh slot before accepting the first Iggy event on this database.
    /// Call only during a quiescent, explicitly approved profile cutover.
    pub async fn initialize_checkpoint(&self, publication: &str) -> Result<()> {
        validate_replication_identifier(publication)?;
        let slot = self.journal.read_slot(&self.db, publication).await?;
        if slot.active_pid.is_some() {
            return Err(Error::Validation(
                "PostgreSQL event journal requires an idle slot for checkpoint initialization"
                    .into(),
            ));
        }
        let initialized = self
            .db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO iggy_journal_checkpoint
                    (slot_name, system_id, database_oid, publication_oid, initial_lsn, admitted_lsn)
                 SELECT $1::text::name, $2, $3::text::oid, $4::text::oid,
                        $5::text::pg_lsn, $5::text::pg_lsn
                 WHERE pg_catalog.current_setting('synchronous_commit') <> 'off'
                   AND NOT EXISTS (SELECT 1 FROM iggy_event_publications)
                 ON CONFLICT DO NOTHING",
                [
                    self.journal.slot.as_str().into(),
                    slot.system_id.into(),
                    slot.database_oid.into(),
                    slot.publication_oid.into(),
                    slot.confirmed_lsn.into(),
                ],
            ))
            .await?;
        if initialized.rows_affected() != 1 {
            return Err(Error::Validation(
                "PostgreSQL event journal checkpoint requires synchronous commit and a fresh journal"
                    .into(),
            ));
        }
        Ok(())
    }

    /// Opens the publisher only after the writer database observes the exact
    /// replication session holding the slot at the observed retained position.
    pub async fn open_publisher(
        &self,
        config: ReplicationConfig,
        broker: Arc<IggyTransport>,
    ) -> Result<PostgresJournalPublisher> {
        self.journal.open_publisher(&self.db, config, broker).await
    }

    /// Checks the current route without competing for the worker's replication slot.
    /// Returns whether the initial broker binding already exists.
    pub async fn verify_publisher_route(
        &self,
        publication: &str,
        broker: &IggyTransport,
    ) -> Result<bool> {
        validate_replication_identifier(publication)?;
        let slot = self.journal.read_slot(&self.db, publication).await?;
        broker.verify_admitted_route().await?;
        self.journal
            .verify_checkpoint(&self.db, &slot, broker.admitted_route_fingerprint())
            .await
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
    db: DatabaseConnection,
    slot: String,
    slot_pid: i32,
    transaction: Option<Lsn>,
    checkpoint_eligible: bool,
    next_heartbeat: Instant,
}

impl PostgresJournalPublisher {
    /// Processes one committed transaction containing events or a heartbeat.
    pub async fn forward_transaction(self) -> Result<Self> {
        self.forward_batch(NonZeroUsize::MIN, Duration::ZERO).await
    }

    /// Confirms a batch with one durable checkpoint. After the first completed
    /// transaction the deadline bounds the wait for more replication frames.
    /// A transactional heartbeat lets an idle slot advance past unrelated WAL.
    pub async fn forward_batch(
        mut self,
        max_transactions: NonZeroUsize,
        checkpoint_after: Duration,
    ) -> Result<Self> {
        self.forward_batch_until(max_transactions, checkpoint_after, None)
            .await?;
        Ok(self)
    }

    /// Runs the publisher until the host stops admitting new transactions.
    /// An already started transaction finishes before the final checkpoint.
    /// PostgreSQL can replay it if the client closes before sending feedback.
    pub async fn run(
        mut self,
        max_transactions: NonZeroUsize,
        checkpoint_after: Duration,
        mut stop: watch::Receiver<bool>,
    ) -> Result<()> {
        let delivery = async {
            while self
                .forward_batch_until(max_transactions, checkpoint_after, Some(&mut stop))
                .await?
            {}
            Ok(())
        }
        .await;
        let closed = self.shutdown().await;
        if let (Err(_), Err(error)) = (&delivery, &closed) {
            tracing::error!(%error, "Could not close the failed PostgreSQL event journal reader");
        }
        delivery.and(closed)
    }

    async fn forward_batch_until(
        &mut self,
        max_transactions: NonZeroUsize,
        checkpoint_after: Duration,
        mut stop: Option<&mut watch::Receiver<bool>>,
    ) -> Result<bool> {
        let mut completed = 0;
        let mut checkpoint = None;
        // A later transaction may be partially received when the deadline fires.
        // Only its previous, fully accepted commit is eligible for feedback.
        loop {
            if self.transaction.is_none()
                && stop
                    .as_deref()
                    .is_some_and(|stop| stop.has_changed().is_err() || *stop.borrow())
            {
                if let Some((lsn, _)) = checkpoint {
                    self.confirm(lsn).await?;
                }
                return Ok(false);
            }
            if let Some((lsn, deadline)) = checkpoint {
                if Instant::now() >= deadline {
                    self.confirm(lsn).await?;
                    return Ok(true);
                }
            } else if Instant::now() >= self.next_heartbeat {
                self.emit_heartbeat().await?;
            }
            let deadline = checkpoint.map_or(self.next_heartbeat, |(_, deadline)| deadline);
            let receive = tokio::time::timeout_at(deadline, self.client.recv());
            let received = if self.transaction.is_some() {
                Some(receive.await)
            } else if let Some(stop) = stop.as_deref_mut() {
                tokio::select! {
                    biased;
                    _ = stop.wait_for(|stopped| *stopped) => None,
                    event = receive => Some(event),
                }
            } else {
                Some(receive.await)
            };
            let Some(received) = received else {
                if let Some((lsn, _)) = checkpoint {
                    self.confirm(lsn).await?;
                }
                return Ok(false);
            };
            let event = match received {
                Ok(event) => event,
                Err(_) => continue,
            };
            let Some(event) = event.map_err(replication_error)? else {
                break;
            };
            match event {
                ReplicationEvent::Begin { final_lsn, .. } => {
                    if self.transaction.replace(final_lsn).is_some() {
                        return Err(invalid_transaction());
                    }
                }
                ReplicationEvent::Message {
                    transactional,
                    prefix,
                    content,
                    ..
                } if prefix == EVENT_PREFIX => {
                    if !transactional || self.transaction.is_none() {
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
                    self.checkpoint_eligible = true;
                }
                ReplicationEvent::Message {
                    transactional,
                    prefix,
                    content,
                    ..
                } if prefix == HEARTBEAT_PREFIX => {
                    if !transactional || self.transaction.is_none() || !content.is_empty() {
                        return Err(invalid_transaction());
                    }
                    self.checkpoint_eligible = true;
                }
                ReplicationEvent::Commit { lsn, end_lsn, .. } => {
                    if self.transaction.take() != Some(lsn) || end_lsn <= lsn {
                        return Err(invalid_transaction());
                    }
                    if std::mem::take(&mut self.checkpoint_eligible) {
                        completed += 1;
                        if completed == max_transactions.get() {
                            self.confirm(end_lsn).await?;
                            return Ok(true);
                        }
                        let deadline =
                            match checkpoint {
                                Some((_, deadline)) => deadline,
                                None => Instant::now().checked_add(checkpoint_after).ok_or_else(
                                    || {
                                        Error::Validation(
                                            "invalid Iggy journal checkpoint delay".into(),
                                        )
                                    },
                                )?,
                            };
                        checkpoint = Some((end_lsn, deadline));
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

    async fn emit_heartbeat(&mut self) -> Result<()> {
        let emitted = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT pg_catalog.pg_logical_emit_message(true, $3::text, ''::bytea)::text
                 FROM pg_catalog.pg_replication_slots slot
                 JOIN iggy_journal_checkpoint checkpoint
                   ON checkpoint.slot_name = slot.slot_name AND checkpoint.database_oid = slot.datoid
                 WHERE slot.slot_name::text = $1 AND slot.active_pid = $2
                   AND checkpoint.broker_route = $4
                   AND slot.wal_status IN ('reserved', 'extended')
                   AND slot.confirmed_flush_lsn BETWEEN checkpoint.initial_lsn AND checkpoint.admitted_lsn
                   AND pg_catalog.current_setting('synchronous_commit') <> 'off'",
                [
                    self.slot.as_str().into(),
                    self.slot_pid.into(),
                    HEARTBEAT_PREFIX.into(),
                    self.broker.admitted_route_fingerprint().into(),
                ],
            ))
            .await?;
        if emitted.is_none() {
            return Err(Error::External(
                "PostgreSQL event journal could not emit a heartbeat".into(),
            ));
        }
        self.next_heartbeat = Instant::now() + HEARTBEAT_INTERVAL;
        Ok(())
    }

    async fn confirm(&mut self, lsn: Lsn) -> Result<()> {
        let updated = self
            .db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE iggy_journal_checkpoint AS checkpoint
                 SET admitted_lsn = GREATEST(checkpoint.admitted_lsn, $3::text::pg_lsn)
                 FROM pg_catalog.pg_replication_slots slot
                 WHERE slot.slot_name = checkpoint.slot_name AND slot.datoid = checkpoint.database_oid
                   AND slot.slot_name::text = $1 AND slot.active_pid = $2
                   AND slot.wal_status IN ('reserved', 'extended')
                   AND slot.confirmed_flush_lsn BETWEEN checkpoint.initial_lsn AND checkpoint.admitted_lsn
                   AND checkpoint.broker_route = $4
                   AND pg_catalog.current_setting('synchronous_commit') <> 'off'",
                [
                    self.slot.as_str().into(), self.slot_pid.into(), lsn.to_pg_string().into(),
                    self.broker.admitted_route_fingerprint().into(),
                ],
            ))
            .await?;
        if updated.rows_affected() != 1 {
            return Err(Error::External(
                "PostgreSQL event journal could not persist its checkpoint before acknowledging WAL"
                    .into(),
            ));
        }
        self.client.update_applied_lsn(lsn);
        self.next_heartbeat = Instant::now() + HEARTBEAT_INTERVAL;
        Ok(())
    }

    pub async fn shutdown(mut self) -> Result<()> {
        let closed = self.client.shutdown().await.map_err(replication_error);
        // The socket can close before the PostgreSQL backend releases the slot.
        // Drop the client even when its worker reported an error, then observe
        // release of this publisher's PID. A successor might already hold it.
        drop(self.client);
        let released = tokio::time::timeout(SLOT_RELEASE_TIMEOUT, async {
            loop {
                let active = self
                    .db
                    .query_one_raw(Statement::from_sql_and_values(
                        DbBackend::Postgres,
                        "SELECT 1 FROM pg_catalog.pg_replication_slots
                     WHERE slot_name::text = $1 AND active_pid = $2
                       AND database = pg_catalog.current_database()",
                        [self.slot.as_str().into(), self.slot_pid.into()],
                    ))
                    .await?;
                if active.is_none() {
                    return Ok::<(), Error>(());
                }
                tokio::time::sleep(SLOT_RELEASE_POLL_INTERVAL).await;
            }
        })
        .await
        .map_err(|_| {
            Error::External(format!(
                "PostgreSQL event journal reader did not release WAL slot {}",
                self.slot
            ))
        })
        .and_then(|result| result);
        if let (Err(_), Err(error)) = (&closed, &released) {
            tracing::error!(%error, "Failed to verify PostgreSQL event journal slot release");
        }
        closed.and(released)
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
