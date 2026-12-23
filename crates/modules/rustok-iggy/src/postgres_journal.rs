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
use sea_orm_migration::{SchemaManager, connection::IntoSchemaManagerConnection};
use sha2::{Digest, Sha256};
use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;
use uuid::Uuid;

use crate::{IggyCutoverBoundary, IggyDrainObserver, IggyTransport};

const EVENT_PREFIX: &str = "rustok.events";
const HEARTBEAT_PREFIX: &str = "rustok.events.heartbeat";
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(10);
const SLOT_RELEASE_TIMEOUT: Duration = Duration::from_secs(3);
const SLOT_RELEASE_POLL_INTERVAL: Duration = Duration::from_millis(20);
pub const JOURNAL_MODULE_GROUP: &str = "rustok-events-journal";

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
        if Self::historical_outbox_identity_on(txn, id).await? {
            return Ok(AppendStatus::Conflict);
        }
        let hash = publication_hash(envelope)?;
        let topic = crate::producer::event_topic(envelope.event_type());
        let emitted = txn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "WITH reservation AS (
                    INSERT INTO iggy_event_publications
                        (event_id, publication_hash, journal_generation, journal_route, journal_topic)
                    SELECT $4, $5, checkpoint.generation, checkpoint.broker_route, $6
                    FROM pg_catalog.pg_replication_slots slot
                    JOIN iggy_journal_checkpoint checkpoint
                      ON checkpoint.slot_name = slot.slot_name AND checkpoint.database_oid = slot.datoid
                    WHERE pg_catalog.current_setting('wal_level') = 'logical'
                      AND pg_catalog.current_setting('synchronous_commit') <> 'off'
                      AND checkpoint.singleton
                      AND slot.slot_name::text = $3::text
                      AND slot.database = pg_catalog.current_database()
                      AND slot.slot_type = 'logical' AND slot.plugin = 'pgoutput'
                      AND NOT slot.temporary AND slot.wal_status IN ('reserved', 'extended')
                      AND checkpoint.broker_route IS NOT NULL
                      AND slot.confirmed_flush_lsn BETWEEN checkpoint.initial_lsn
                                                     AND checkpoint.admitted_lsn
                    ON CONFLICT (event_id) DO NOTHING
                    RETURNING event_id, publication_hash, journal_generation, journal_route, journal_topic
                 )
                 SELECT event_id, publication_hash, journal_generation, journal_route, journal_topic,
                        pg_catalog.pg_logical_emit_message(true, $1::text, $2::bytea)::text AS position
                 FROM reservation",
                [
                    EVENT_PREFIX.into(),
                    content.into(),
                    self.slot.clone().into(),
                    id.into(),
                    hash.clone().into(),
                    topic.into(),
                ],
            ))
            .await?;
        if let Some(emitted) = emitted {
            if emitted.try_get::<Uuid>("", "event_id")? != id
                || emitted.try_get::<Vec<u8>>("", "publication_hash")? != hash
                || emitted.try_get::<i64>("", "journal_generation")? <= 0
                || emitted.try_get::<String>("", "journal_route")?.len() != 64
                || emitted.try_get::<String>("", "journal_topic")? != topic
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
                "SELECT publication_hash, journal_topic FROM iggy_event_publications WHERE event_id = $1",
                [id.into()],
            ))
            .await?
            .ok_or_else(|| {
                Error::External(format!(
                    "PostgreSQL event journal could not reserve event {id}; verify synchronous commit and the admitted broker route and checkpoint for WAL slot {}",
                    self.slot
                ))
            })?;
        if stored.try_get::<Vec<u8>>("", "publication_hash")? == hash
            && stored
                .try_get::<Option<String>>("", "journal_topic")?
                .is_none_or(|saved| saved == topic)
        {
            // Identity remains global across generations. A historical exact
            // replay must not reserve a new publication on the current route.
            Ok(AppendStatus::Replay)
        } else {
            Ok(AppendStatus::Conflict)
        }
    }

    /// A prior Outbox UUID is permanent even if its source row was pruned.
    /// Fresh standalone Iggy installations have no Outbox identity relation.
    async fn historical_outbox_identity_on(txn: &DatabaseTransaction, id: Uuid) -> Result<bool> {
        let present = txn.query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_catalog.to_regclass('outbox_event_identities') IS NOT NULL AS identities,
                    pg_catalog.to_regclass('sys_events') IS NOT NULL AS queue",
        )).await?.ok_or_else(|| Error::External("Outbox history visibility unavailable".into()))?;
        if !present.try_get::<bool>("", "identities")? {
            if present.try_get::<bool>("", "queue")? {
                return Err(Error::Validation(
                    "Historical Outbox identity authority is missing".into(),
                ));
            }
            return Ok(false);
        }
        txn.execute_unprepared("LOCK TABLE outbox_event_identities IN ACCESS SHARE MODE NOWAIT")
            .await?;
        let row = txn.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT NOT pg_catalog.row_security_active('outbox_event_identities'::regclass) AS visible,
                    EXISTS (SELECT 1 FROM outbox_event_identities WHERE event_id = $1) AS reserved",
            [id.into()],
        )).await?.ok_or_else(|| Error::External("Outbox identity visibility unavailable".into()))?;
        if !row.try_get::<bool>("", "visible")? {
            return Err(Error::Validation(
                "Iggy publication requires complete historical Outbox identity visibility".into(),
            ));
        }
        Ok(row.try_get("", "reserved")?)
    }

    async fn open_publisher(
        &self,
        db: &DatabaseConnection,
        mut config: ReplicationConfig,
        broker: Arc<IggyTransport>,
    ) -> Result<PostgresJournalPublisher> {
        if Self::is_retired(db).await? {
            return Err(Error::Validation(
                "The Iggy journal has been retired".into(),
            ));
        }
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
        // Startup is part of the maintenance fence. Use this connection
        // for all SQL reads and the initial bind until the slot is active.
        let startup = db.begin().await?;
        startup
            .execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .await?;
        startup
            .execute_unprepared("SET LOCAL row_security = off")
            .await?;
        startup
            .execute_unprepared("LOCK TABLE iggy_journal_checkpoint IN ROW EXCLUSIVE MODE NOWAIT")
            .await?;
        if Self::is_retired(&startup).await? {
            return Err(Error::Validation(
                "The Iggy journal has been retired".into(),
            ));
        }
        let before = self.read_slot(&startup, &publication).await?;
        if before.active_pid.is_some() {
            return Err(Error::External(
                "PostgreSQL event journal slot already has a reader".into(),
            ));
        }
        let route = broker.admitted_route_fingerprint();
        let already_bound = self.verify_checkpoint(&startup, &before, route).await?;
        broker.verify_admitted_route().await?;
        if !already_bound {
            PostgresJournalTransport::verify_prepared_inventory_on(&startup, &broker).await?;
        }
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
        let mut after = self.read_slot(&startup, &publication).await?;
        if after.active_pid.take() != Some(pid) || before != after {
            return Err(Error::External(
                "PostgreSQL event journal slot changed while opening the reader".into(),
            ));
        }
        if !self.verify_checkpoint(&startup, &after, route).await? {
            PostgresJournalTransport::verify_prepared_inventory_on(&startup, &broker).await?;
            self.bind_broker_route(&startup, pid, route).await?;
        }
        let scope = startup
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT generation, initial_lsn::text AS initial
             FROM iggy_journal_checkpoint WHERE singleton AND broker_route = $1",
                [route.into()],
            ))
            .await?
            .ok_or_else(|| Error::Validation("Iggy publisher scope unavailable".into()))?;
        let generation = scope.try_get::<i64>("", "generation")?;
        let replay_floor = match generation {
            1 => parse_journal_position(&scope.try_get::<String>("", "initial")?)?,
            2 => {
                // Released successors retain the independent transition
                // floor rather than inheriting the predecessor's replay window.
                let row = startup
                    .query_one_raw(Statement::from_sql_and_values(
                        DbBackend::Postgres,
                        "SELECT replay_floor::text AS floor FROM iggy_journal_closed_rebind
                     WHERE singleton AND target_route = $1",
                        [route.into()],
                    ))
                    .await?
                    .ok_or_else(|| {
                        Error::Validation("Iggy successor replay floor missing".into())
                    })?;
                parse_journal_position(&row.try_get::<String>("", "floor")?)?
            }
            _ => {
                return Err(Error::Validation(
                    "Unsupported Iggy publisher generation".into(),
                ));
            }
        };
        if parse_journal_position(&after.confirmed_lsn)? < replay_floor {
            return Err(Error::Validation(
                "Iggy publisher slot is behind its generation replay floor".into(),
            ));
        }
        startup.commit().await?;
        Ok(PostgresJournalPublisher {
            client,
            broker,
            db: db.clone(),
            slot: self.slot.clone(),
            slot_pid: pid,
            generation,
            replay_floor,
            transaction: None,
            checkpoint_eligible: false,
            next_heartbeat: Instant::now() + HEARTBEAT_INTERVAL,
        })
    }

    /// Resolves the broker-admitted journal from the writer's database or transaction.
    pub async fn from_bound_checkpoint<'db, C>(db: &'db C) -> Result<Option<Self>>
    where
        C: ConnectionTrait,
        &'db C: IntoSchemaManagerConnection<'db>,
    {
        if db.get_database_backend() != DbBackend::Postgres
            || Self::is_retired(db).await?
            || !SchemaManager::new(db)
                .has_table("iggy_journal_checkpoint")
                .await?
        {
            return Ok(None);
        }

        let visibility = db.query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT NOT pg_catalog.row_security_active('iggy_journal_checkpoint'::regclass) AS complete",
        )).await?.ok_or_else(|| Error::External("Iggy checkpoint visibility unavailable".into()))?;
        if !visibility.try_get::<bool>("", "complete")? {
            return Err(Error::Validation(
                "Iggy checkpoint requires complete visibility".into(),
            ));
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
        let journal = Self::new(checkpoint.try_get::<String>("", "slot")?)?;
        let publication = checkpoint
            .try_get::<Option<String>>("", "publication")?
            .ok_or_else(|| Error::Validation("Iggy journal publication is missing".into()))?;
        let slot = journal.read_slot(db, &publication).await?;
        if journal.checkpoint_broker_route(db, &slot).await?.is_none() {
            return Err(Error::Validation(
                "Iggy journal checkpoint is initialized but its broker route is not admitted"
                    .into(),
            ));
        }
        db.execute_unprepared("SELECT publication_hash FROM iggy_event_publications LIMIT 0")
            .await?;
        Ok(Some(journal))
    }

    pub async fn is_retired<'db, C>(db: &'db C) -> Result<bool>
    where
        C: ConnectionTrait,
        &'db C: IntoSchemaManagerConnection<'db>,
    {
        if db.get_database_backend() != DbBackend::Postgres
            || !SchemaManager::new(db)
                .has_table("iggy_journal_retirement")
                .await?
        {
            return Ok(false);
        }
        let row = db.query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT NOT pg_catalog.row_security_active('iggy_journal_retirement'::regclass) AS complete,
                    EXISTS (SELECT 1 FROM iggy_journal_retirement WHERE singleton) AS retired",
        )).await?.ok_or_else(|| Error::External("Iggy retirement visibility unavailable".into()))?;
        if !row.try_get::<bool>("", "complete")? {
            return Err(Error::Validation(
                "Iggy retirement requires complete visibility".into(),
            ));
        }
        Ok(row.try_get("", "retired")?)
    }

    /// Checks the writer-side slot and retained position before selecting the profile.
    /// Full route admission still verifies the live replication session and broker.
    pub async fn verify_initialized_checkpoint(
        &self,
        db: &DatabaseConnection,
        publication: &str,
    ) -> Result<()> {
        validate_replication_identifier(publication)?;
        if Self::is_retired(db).await? {
            return Err(Error::Validation(
                "The Iggy journal has been retired".into(),
            ));
        }
        let slot = self.read_slot(db, publication).await?;
        self.checkpoint_broker_route(db, &slot).await.map(|_| ())
    }

    async fn verify_checkpoint(
        &self,
        db: &impl ConnectionTrait,
        slot: &JournalSlot,
        route: &str,
    ) -> Result<bool> {
        let active = db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT generation FROM iggy_journal_checkpoint WHERE singleton",
            ))
            .await?
            .ok_or_else(|| Error::Validation("Iggy publisher checkpoint missing".into()))?;
        let generation = active.try_get::<i64>("", "generation")?;
        if generation != 1 {
            let floor = PostgresJournalTransport::released_successor_floor(db, route).await?;
            if generation != 2 || parse_journal_position(&slot.confirmed_lsn)? < floor {
                return Err(Error::Validation(
                    "Iggy successor publisher is outside its released replay floor".into(),
                ));
            }
        }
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
        db: &impl ConnectionTrait,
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
        db: &impl ConnectionTrait,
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
                   AND checkpoint.broker_route IS NULL AND checkpoint.generation = 1
                   AND slot.wal_status IN ('reserved', 'extended')
                   AND checkpoint.initial_lsn = checkpoint.admitted_lsn
                   AND slot.confirmed_flush_lsn = checkpoint.initial_lsn
                   AND EXISTS (
                       SELECT 1 FROM iggy_journal_first_subscription_inventory inventory
                       WHERE inventory.singleton AND inventory.route = $3
                         AND inventory.admission_kind = 'fresh'
                   )
                   AND NOT EXISTS (SELECT 1 FROM iggy_event_publications)
                   AND NOT EXISTS (SELECT 1 FROM iggy_module_completions)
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

    async fn read_slot(&self, db: &impl ConnectionTrait, publication: &str) -> Result<JournalSlot> {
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

/// WAL progress for a journal whose publication admission is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JournalDrainStatus {
    pub through: Lsn,
    pub confirmed: Lsn,
}

/// Broker and owner evidence checked against one closed journal generation.
pub struct JournalRetirement {
    through: Lsn,
    slot: JournalSlot,
    publication: String,
    route: String,
    boundaries: Vec<IggyCutoverBoundary>,
}

impl JournalDrainStatus {
    pub fn wal_confirmed(&self) -> bool {
        self.confirmed >= self.through
    }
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
        PostgresEventJournal::from_bound_checkpoint(&db)
            .await?
            .map(|journal| Self::new(db, journal))
            .transpose()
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
        if PostgresEventJournal::is_retired(&self.db).await? {
            return Err(Error::Validation(
                "The Iggy journal has been retired".into(),
            ));
        }
        let slot = self.journal.read_slot(&self.db, publication).await?;
        broker.verify_admitted_route().await?;
        self.journal
            .verify_checkpoint(&self.db, &slot, broker.admitted_route_fingerprint())
            .await
    }

    /// Fences publication reservations before marking the last WAL boundary.
    /// The existing publisher and consumers continue to drain.
    pub async fn begin_drain(&self, publication: &str) -> Result<Lsn> {
        let txn = self.db.begin().await?;
        let (admission, successor_floor) = self.lock_drain_lifecycle(&txn, publication).await?;
        let position = match admission {
            Some(position) => position,
            None => txn
                .query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "UPDATE iggy_journal_admission
                     SET drain_lsn = pg_catalog.pg_logical_emit_message(true, $1::text, ''::bytea)
                     WHERE singleton AND pg_catalog.current_setting('synchronous_commit') <> 'off'
                     RETURNING drain_lsn::text AS position",
                    [HEARTBEAT_PREFIX.into()],
                ))
                .await?
                .ok_or_else(|| {
                    Error::Validation("Iggy journal drain requires synchronous commit".into())
                })?
                .try_get("", "position")?,
        };
        let through = parse_journal_position(&position)?;
        require_lifecycle_drain_after_floor(through, successor_floor)?;
        txn.commit().await?;
        Ok(through)
    }

    /// Reports replicated WAL progress. Consumer acknowledgements are separate.
    pub async fn drain_status(&self, publication: &str) -> Result<Option<JournalDrainStatus>> {
        let admission = self
            .db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT drain_lsn::text AS position FROM iggy_journal_admission WHERE singleton",
            ))
            .await?
            .ok_or_else(missing_journal_admission)?;
        let Some(position) = admission.try_get::<Option<String>>("", "position")? else {
            return Ok(None);
        };
        let slot = self.bound_drain_slot(&self.db, publication).await?;
        Ok(Some(JournalDrainStatus {
            through: parse_journal_position(&position)?,
            confirmed: parse_journal_position(&slot.confirmed_lsn)?,
        }))
    }

    /// Observe the closed, fully replicated writer journal on the caller's
    /// maintenance transaction. The broker and all publishers must remain
    /// stopped; this does not acquire an external slot lease.
    pub async fn verify_offline_wal_drain_on(
        txn: &DatabaseTransaction,
        route: &str,
    ) -> Result<serde_json::Value> {
        if txn.get_database_backend() != DbBackend::Postgres {
            return Err(Error::Validation(
                "Iggy offline WAL drain requires PostgreSQL".into(),
            ));
        }
        // Exclude journal admission/checkpoint/retirement changes until the
        // caller commits. NOWAIT avoids inversion with active journal writers.
        txn.execute_unprepared(
            "LOCK TABLE iggy_journal_admission, iggy_journal_checkpoint, iggy_journal_retirement IN SHARE MODE NOWAIT",
        ).await?;
        let journal = PostgresEventJournal::from_bound_checkpoint(txn)
            .await?
            .ok_or_else(|| {
                Error::Validation("Iggy offline WAL drain requires an active bound journal".into())
            })?;
        let row = txn
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT a.drain_lsn::text AS through, p.pubname::text AS publication
             FROM iggy_journal_admission a CROSS JOIN iggy_journal_checkpoint c
             JOIN pg_catalog.pg_publication p ON p.oid = c.publication_oid
             WHERE a.singleton AND c.singleton AND a.drain_lsn IS NOT NULL
               AND pg_catalog.current_setting('synchronous_commit') <> 'off'"
                    .to_owned(),
            ))
            .await?
            .ok_or_else(|| {
                Error::Validation(
                    "Iggy offline WAL drain requires closed admission and synchronous commit"
                        .into(),
                )
            })?;
        let through: String = row.try_get("", "through")?;
        let publication: String = row.try_get("", "publication")?;
        let slot = journal.read_slot(txn, &publication).await?;
        if slot.active_pid.is_some()
            || parse_journal_position(&slot.confirmed_lsn)? < parse_journal_position(&through)?
            || journal
                .checkpoint_broker_route(txn, &slot)
                .await?
                .as_deref()
                != Some(route)
        {
            return Err(Error::Validation(
                "Iggy offline WAL drain requires the stopped slot, confirmed boundary and exact broker route".into(),
            ));
        }
        Ok(serde_json::json!({
            "slot": journal.slot,
            "publication": publication,
            "system_id": slot.system_id,
            "database_oid": slot.database_oid,
            "publication_oid": slot.publication_oid,
            "drain_lsn": through,
            "confirmed_lsn": slot.confirmed_lsn,
        }))
    }

    /// Collect all journal-topic group observations for an offline route
    /// rebind preflight. The deployment must supply its complete required
    /// owner inventory, including groups not yet visible on the broker.
    /// Unlike profile retirement, every group must be stopped.
    pub async fn observe_offline_journal_groups(
        broker: &IggyDrainObserver,
        required_groups: &BTreeMap<String, Vec<String>>,
        pristine: bool,
    ) -> Result<Vec<IggyCutoverBoundary>> {
        let topics: BTreeSet<_> = rustok_events::event_schemas()
            .map(|schema| crate::producer::event_topic(schema.event_type))
            .collect();
        if required_groups
            .keys()
            .any(|topic| !topics.contains(topic.as_str()))
        {
            return Err(Error::Validation(
                "Iggy offline journal inventory names an unknown topic".into(),
            ));
        }
        let mut boundaries = Vec::new();
        for topic in topics {
            let groups: Vec<_> = std::iter::once(JOURNAL_MODULE_GROUP)
                .chain(
                    required_groups
                        .get(topic)
                        .into_iter()
                        .flatten()
                        .map(String::as_str),
                )
                .collect();
            boundaries.extend(
                broker
                    .verify_offline_topic_groups(topic, &groups, pristine)
                    .await?,
            );
        }
        Ok(boundaries)
    }

    /// Prepare an unbound first-generation checkpoint before the publisher
    /// can admit any event. The operator must provision the broker topology
    /// and groups first and keep all participants and administration offline.
    /// The publisher still binds the route only while it owns the real slot.
    /// Repeating an identical preparation before binding is read-only.
    pub async fn prepare_initial_subscription_inventory(
        &self,
        publication: &str,
        broker: &IggyDrainObserver,
        required_groups: &BTreeMap<String, Vec<String>>,
        operator: Uuid,
    ) -> Result<()> {
        self.prepare_initial_inventory(publication, broker, required_groups, operator, false)
            .await
    }

    /// Explicit offline installation operation. Provision only missing
    /// pristine groups before the first immutable enrollment. Once an
    /// inventory exists this operation becomes verification-only.
    pub async fn provision_initial_subscription_inventory(
        &self,
        publication: &str,
        broker: &IggyDrainObserver,
        required_groups: &BTreeMap<String, Vec<String>>,
        operator: Uuid,
    ) -> Result<()> {
        self.prepare_initial_inventory(publication, broker, required_groups, operator, true)
            .await
    }

    async fn prepare_initial_inventory(
        &self,
        publication: &str,
        broker: &IggyDrainObserver,
        required_groups: &BTreeMap<String, Vec<String>>,
        operator: Uuid,
        provision: bool,
    ) -> Result<()> {
        validate_replication_identifier(publication)?;
        if operator.is_nil() {
            return Err(Error::Validation(
                "Initial subscription preparation requires an operator".into(),
            ));
        }
        let complete_groups = initial_subscription_groups(required_groups)?;
        let route = broker.route_fingerprint();
        let txn = self.db.begin().await?;
        let result = async {
            txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED").await?;
            txn.execute_unprepared("SET LOCAL row_security = off").await?;
            txn.execute_unprepared("SET LOCAL lock_timeout = '5s'").await?;
            txn.execute_unprepared(
                "LOCK TABLE iggy_journal_admission, iggy_journal_checkpoint, iggy_journal_retirement IN EXCLUSIVE MODE NOWAIT",
            ).await?;
            txn.execute_unprepared(
                "LOCK TABLE iggy_event_publications, iggy_module_completions IN SHARE MODE NOWAIT",
            ).await?;
            txn.execute_unprepared(
                "LOCK TABLE iggy_journal_first_subscription_inventory IN EXCLUSIVE MODE NOWAIT",
            ).await?;
            if PostgresEventJournal::is_retired(&txn).await? {
                return Err(Error::Validation("Retired Iggy journal cannot prepare subscriptions".into()));
            }
            let slot = self.journal.read_slot(&txn, publication).await?;
            if slot.active_pid.is_some() || self.journal.verify_checkpoint(&txn, &slot, route).await? {
                return Err(Error::Validation("Initial subscription preparation requires an idle, unbound checkpoint".into()));
            }
            let fresh = txn.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT 1 FROM iggy_journal_checkpoint c CROSS JOIN iggy_journal_admission a
                 WHERE c.singleton AND a.singleton AND c.generation = 1 AND c.broker_route IS NULL
                   AND a.drain_lsn IS NULL AND c.initial_lsn = c.admitted_lsn
                   AND c.initial_lsn = $1::text::pg_lsn
                   AND pg_catalog.current_setting('synchronous_commit') <> 'off'
                   AND NOT EXISTS (SELECT 1 FROM iggy_event_publications)
                   AND NOT EXISTS (SELECT 1 FROM iggy_module_completions)",
                [slot.confirmed_lsn.as_str().into()],
            )).await?;
            if fresh.is_none() {
                return Err(Error::Validation("Initial subscription preparation requires the untouched WAL floor and empty journal history".into()));
            }
            // Read the immutable authority before any remote creation. A
            // missing group on a sealed route is never a provisioning request.
            let saved = Self::first_subscription_inventory(&txn, route).await?;
            if provision && saved.is_none() {
                tokio::time::timeout(Duration::from_secs(60),
                    broker.provision_initial_groups(&complete_groups))
                    .await.map_err(|_| Error::Validation("Iggy initial group provisioning timed out; inspect the offline broker before retry".into()))??;
            }
            let observe = || async {
                tokio::time::timeout(Duration::from_secs(30),
                    Self::observe_offline_journal_groups(broker, required_groups, true))
                    .await.map_err(|_| Error::Validation("Initial subscription observation timed out".into()))?
            };
            let boundaries = observe().await?;
            validate_fresh_subscription_inventory(route, &boundaries)?;
            require_exact_initial_subscription_groups(required_groups, &boundaries)?;
            if observe().await? != boundaries || self.journal.read_slot(&txn, publication).await? != slot {
                return Err(Error::Validation("Initial subscription preparation evidence changed".into()));
            }
            if let Some(saved) = saved {
                // A lost response can be retried only for the exact original
                // operator, pristine inventory and unchanged physical groups.
                let exact = txn.query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT 1 FROM iggy_journal_first_subscription_inventory
                     WHERE singleton AND route = $1 AND operator_id = $2 AND admission_kind = 'fresh'",
                    [route.into(), operator.into()],
                )).await?.is_some();
                if !exact || saved != boundaries {
                    return Err(Error::Validation("Initial subscription preparation conflicts with saved evidence".into()));
                }
                return Ok(());
            }
            Self::insert_first_subscription_inventory_on(&txn, route, operator, &boundaries, "fresh").await
        }.await;
        match result {
            Ok(()) => {
                txn.commit().await?;
                Ok(())
            }
            Err(error) => match txn.rollback().await {
                Ok(()) => Err(error),
                Err(cleanup) => Err(Error::External(format!(
                    "{error}; initial subscription rollback failed: {cleanup}"
                ))),
            },
        }
    }

    /// Read-only gate for first startup. Never join or recreate a group as
    /// part of verifying an already prepared inventory.
    pub async fn verify_initial_subscription_inventory(
        &self,
        broker: &IggyTransport,
        required_groups: &BTreeMap<String, Vec<String>>,
    ) -> Result<()> {
        let saved = Self::verify_prepared_inventory_on(&self.db, broker).await?;
        // The prepared manifest may contain additional explicitly declared
        // external groups, but every configured required group must exist.
        for (topic, groups) in required_groups {
            for group in groups {
                if !saved
                    .iter()
                    .any(|boundary| boundary.topic() == topic && boundary.group_name() == group)
                {
                    return Err(Error::Validation(
                        "Configured Iggy group is outside the prepared inventory".into(),
                    ));
                }
            }
        }
        Ok(())
    }

    async fn verify_prepared_inventory_on(
        db: &impl ConnectionTrait,
        broker: &IggyTransport,
    ) -> Result<Vec<IggyCutoverBoundary>> {
        let route = broker.admitted_route_fingerprint();
        let saved = Self::first_subscription_inventory(db, route)
            .await?
            .ok_or_else(|| {
                Error::Validation(
                    "Prepare the initial Iggy subscription inventory before starting the publisher"
                        .into(),
                )
            })?;
        validate_fresh_subscription_inventory(route, &saved)?;
        let fresh = db.query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT 1 FROM iggy_journal_first_subscription_inventory WHERE singleton AND admission_kind = 'fresh'".to_owned(),
        )).await?.is_some();
        if !fresh {
            return Err(Error::Validation(
                "Initial Iggy publisher requires fresh subscription preparation".into(),
            ));
        }
        tokio::time::timeout(Duration::from_secs(30), async {
            let topics: BTreeSet<_> = saved.iter().map(|boundary| boundary.topic()).collect();
            for topic in topics {
                let expected: BTreeMap<_, _> = saved
                    .iter()
                    .filter(|boundary| boundary.topic() == topic)
                    .map(|boundary| (boundary.group_name().to_owned(), boundary.group_id()))
                    .collect();
                if broker.list_groups(topic).await? != expected {
                    return Err(inventory_changed(topic));
                }
                for boundary in saved.iter().filter(|boundary| boundary.topic() == topic) {
                    if &broker
                        .verify_paused_group_drain(boundary.group_name(), topic)
                        .await?
                        != boundary
                    {
                        return Err(inventory_changed(topic));
                    }
                }
                if broker.list_groups(topic).await? != expected {
                    return Err(inventory_changed(topic));
                }
            }
            broker.verify_admitted_route().await
        })
        .await
        .map_err(|_| Error::Validation("Prepared Iggy inventory observation timed out".into()))??;
        Ok(saved)
    }

    /// Seal an empty first-generation journal's physical subscription
    /// inventory. Only an offline operator may call this with all writers,
    /// consumers and broker administration stopped. Never adopt history
    /// implicitly and never create or reset broker groups here.
    pub async fn record_fresh_subscription_inventory(
        &self,
        publication: &str,
        broker: &IggyDrainObserver,
        required_groups: &BTreeMap<String, Vec<String>>,
        operator: Uuid,
    ) -> Result<()> {
        if operator.is_nil() {
            return Err(Error::Validation(
                "Iggy subscription enrollment requires an operator".into(),
            ));
        }
        for groups in required_groups.values() {
            let unique: BTreeSet<_> = groups.iter().collect();
            if groups.is_empty()
                || unique.len() != groups.len()
                || groups
                    .iter()
                    .any(|group| group.is_empty() || group == JOURNAL_MODULE_GROUP)
            {
                return Err(Error::Validation(
                    "Invalid required subscription inventory".into(),
                ));
            }
        }
        let route = broker.route_fingerprint();
        let txn = self.db.begin().await?;
        txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .await?;
        txn.execute_unprepared("SET LOCAL row_security = off")
            .await?;
        let wal = Self::verify_offline_wal_drain_on(&txn, route).await?;
        if wal.get("slot").and_then(serde_json::Value::as_str) != Some(self.journal.slot.as_str())
            || wal.get("publication").and_then(serde_json::Value::as_str) != Some(publication)
        {
            return Err(Error::Validation(
                "Iggy subscription enrollment journal mismatch".into(),
            ));
        }
        if Self::consumer_generation(&txn, route).await? != 1 {
            return Err(Error::Validation(
                "Fresh subscription enrollment requires generation 1".into(),
            ));
        }
        txn.execute_unprepared(
            "LOCK TABLE iggy_event_publications, iggy_module_completions IN SHARE MODE NOWAIT",
        )
        .await?;
        txn.execute_unprepared(
            "LOCK TABLE iggy_journal_first_subscription_inventory IN EXCLUSIVE MODE NOWAIT",
        )
        .await?;
        let row = txn
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT c.initial_lsn::text AS initial, c.admitted_lsn::text AS admitted,
                    NOT EXISTS (SELECT 1 FROM iggy_event_publications)
                    AND NOT EXISTS (SELECT 1 FROM iggy_module_completions) AS fresh
             FROM iggy_journal_checkpoint c WHERE singleton AND generation = 1"
                    .to_owned(),
            ))
            .await?
            .ok_or_else(|| Error::Validation("Iggy first journal checkpoint unavailable".into()))?;
        if !row.try_get::<bool>("", "fresh")? {
            return Err(Error::Validation(
                "Iggy historical subscription adoption requires separate evidence".into(),
            ));
        }
        let drain = wal
            .get("drain_lsn")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| Error::Validation("Iggy subscription drain boundary missing".into()))?;
        let confirmed = wal
            .get("confirmed_lsn")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| Error::Validation("Iggy subscription confirmed WAL missing".into()))?;
        require_exact_rebind_floor(
            &row.try_get::<String>("", "initial")?,
            drain,
            confirmed,
            &row.try_get::<String>("", "admitted")?,
        )?;
        if Self::first_subscription_inventory(&txn, route)
            .await?
            .is_some()
        {
            return Err(Error::Validation(
                "Iggy first subscription inventory already recorded".into(),
            ));
        }
        let observe = || async {
            tokio::time::timeout(
                Duration::from_secs(30),
                Self::observe_offline_journal_groups(broker, required_groups, true),
            )
            .await
            .map_err(|_| {
                Error::Validation("Iggy subscription enrollment observation timed out".into())
            })?
        };
        let boundaries = observe().await?;
        validate_fresh_subscription_inventory(route, &boundaries)?;
        let confirmed_boundaries = observe().await?;
        if confirmed_boundaries != boundaries
            || Self::verify_offline_wal_drain_on(&txn, route).await? != wal
        {
            return Err(Error::Validation(
                "Iggy subscription enrollment evidence changed".into(),
            ));
        }
        Self::insert_first_subscription_inventory_on(&txn, route, operator, &boundaries, "fresh")
            .await?;
        txn.commit().await?;
        Ok(())
    }

    /// Trusted Events offline composition only. Owner and neutral receipt
    /// settlement must already be verified on this transaction, with all
    /// fences retained and the broker re-observed. This establishes a new
    /// settled baseline, not proof of a group's historical incarnation.
    pub async fn record_historical_subscription_inventory_on(
        txn: &DatabaseTransaction,
        route: &str,
        operator: Uuid,
        boundaries: &[IggyCutoverBoundary],
        required_groups: &BTreeMap<String, Vec<String>>,
    ) -> Result<()> {
        if operator.is_nil() || Self::consumer_generation(txn, route).await? != 1 {
            return Err(Error::Validation(
                "Historical subscription adoption requires generation 1 and an operator".into(),
            ));
        }
        // Reuse the same exact WAL/publication/completion proof as the source
        // of a rebind; no target route or successor is needed for adoption.
        Self::verify_offline_route_rebind_readiness_on(txn, route, boundaries, required_groups)
            .await?;
        txn.execute_unprepared(
            "LOCK TABLE iggy_journal_first_subscription_inventory IN EXCLUSIVE MODE NOWAIT",
        )
        .await?;
        if Self::first_subscription_inventory(txn, route)
            .await?
            .is_some()
        {
            return Err(Error::Validation(
                "Iggy first subscription inventory already recorded".into(),
            ));
        }
        verify_settlement_inventory(boundaries, route)?;
        Self::insert_first_subscription_inventory_on(txn, route, operator, boundaries, "historical")
            .await
    }

    async fn insert_first_subscription_inventory_on(
        txn: &DatabaseTransaction,
        route: &str,
        operator: Uuid,
        boundaries: &[IggyCutoverBoundary],
        kind: &str,
    ) -> Result<()> {
        let evidence = serde_json::to_value(boundaries)?;
        let inserted = txn.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO iggy_journal_first_subscription_inventory (route, operator_id, boundaries, admission_kind)
             SELECT $1, $2, $3::jsonb, $4
             WHERE pg_catalog.current_setting('synchronous_commit') <> 'off'
               AND NOT pg_catalog.row_security_active('iggy_journal_first_subscription_inventory'::regclass)
             RETURNING route = $1 AND operator_id = $2 AND boundaries = $3::jsonb AND admission_kind = $4 AS exact",
            [route.into(), operator.into(), evidence.into(), kind.into()],
        )).await?.ok_or_else(|| Error::Validation("Iggy subscription inventory insert missing".into()))?;
        if !inserted.try_get::<bool>("", "exact")? {
            return Err(Error::Validation(
                "Iggy subscription inventory readback mismatch".into(),
            ));
        }
        Ok(())
    }

    /// Empty enrollment is the pre-enrollment deployment state, not a
    /// restored identity. Once sealed, the complete inventory is authoritative.
    async fn first_subscription_inventory(
        db: &impl ConnectionTrait,
        route: &str,
    ) -> Result<Option<Vec<IggyCutoverBoundary>>> {
        let visibility = db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT NOT pg_catalog.row_security_active(
                'iggy_journal_first_subscription_inventory'::regclass
             ) AS complete"
                    .to_owned(),
            ))
            .await?
            .ok_or_else(|| {
                Error::Validation("Iggy subscription inventory visibility unavailable".into())
            })?;
        if !visibility.try_get::<bool>("", "complete")? {
            return Err(Error::Validation(
                "Iggy subscription inventory requires complete visibility".into(),
            ));
        }
        let Some(row) = db.query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT route, boundaries, admission_kind FROM iggy_journal_first_subscription_inventory WHERE singleton".to_owned(),
        )).await? else {
            return Ok(None);
        };
        if row.try_get::<String>("", "route")? != route {
            return Err(Error::Validation(
                "Iggy first subscription inventory route mismatch".into(),
            ));
        }
        let boundaries: Vec<IggyCutoverBoundary> =
            serde_json::from_value(row.try_get::<serde_json::Value>("", "boundaries")?)?;
        match row.try_get::<String>("", "admission_kind")?.as_str() {
            "fresh" => validate_fresh_subscription_inventory(route, &boundaries)?,
            "historical" => verify_settlement_inventory(&boundaries, route)?,
            _ => {
                return Err(Error::Validation(
                    "Unknown Iggy subscription admission kind".into(),
                ));
            }
        }
        Ok(Some(boundaries))
    }

    async fn verify_first_subscription_inventory(
        db: &impl ConnectionTrait,
        route: &str,
        current: &[IggyCutoverBoundary],
    ) -> Result<()> {
        if let Some(saved) = Self::first_subscription_inventory(db, route).await? {
            require_matching_subscription_inventory(&saved, current)?;
        }
        Ok(())
    }

    /// Read-only global WAL and host completion preflight. The supplied
    /// boundaries must be observed by the Events maintenance composition;
    /// they are not a capability to mutate the checkpoint.
    pub async fn verify_offline_route_rebind_readiness_on(
        txn: &DatabaseTransaction,
        route: &str,
        boundaries: &[IggyCutoverBoundary],
        required_groups: &BTreeMap<String, Vec<String>>,
    ) -> Result<serde_json::Value> {
        if txn.get_database_backend() != DbBackend::Postgres {
            return Err(Error::Validation(
                "Iggy route rebind preflight requires PostgreSQL".into(),
            ));
        }
        let isolation = txn
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT current_setting('transaction_isolation') AS isolation".to_owned(),
            ))
            .await?
            .ok_or_else(|| Error::Validation("Iggy transaction isolation unavailable".into()))?;
        if isolation.try_get::<String>("", "isolation")? != "read committed" {
            return Err(Error::Validation(
                "Iggy route rebind preflight requires READ COMMITTED".into(),
            ));
        }
        let wal = Self::verify_offline_wal_drain_on(txn, route).await?;
        txn.execute_unprepared(
            "LOCK TABLE iggy_event_publications, iggy_module_completions IN SHARE MODE NOWAIT",
        )
        .await?;
        // A filtered publication/completion set could falsely establish an
        // empty owner history. Do not accept partial global visibility.
        let visibility = txn.query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT NOT (pg_catalog.row_security_active('iggy_journal_admission'::regclass)
                       OR pg_catalog.row_security_active('iggy_journal_checkpoint'::regclass)
                       OR pg_catalog.row_security_active('iggy_journal_retirement'::regclass)
                       OR pg_catalog.row_security_active('iggy_event_publications'::regclass)
                       OR pg_catalog.row_security_active('iggy_module_completions'::regclass)) AS complete",
        )).await?.ok_or_else(|| Error::Validation("Iggy journal visibility unavailable".into()))?;
        if !visibility.try_get::<bool>("", "complete")? {
            return Err(Error::Validation(
                "Iggy route rebind requires complete journal visibility".into(),
            ));
        }
        // Normal publisher recovery accepts feedback behind the admitted
        // checkpoint and replays on the SAME route. A different route must
        // never inherit that replay interval. The existing checkpoint is
        // already locked by verify_offline_wal_drain_on.
        let checkpoint = txn
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT initial_lsn::text AS initial, admitted_lsn::text AS admitted
             FROM iggy_journal_checkpoint WHERE singleton AND generation = 1",
            ))
            .await?
            .ok_or_else(|| Error::Validation("Iggy journal checkpoint unavailable".into()))?;
        let confirmed = wal
            .get("confirmed_lsn")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| Error::Validation("Iggy confirmed WAL position unavailable".into()))?;
        let drain = wal
            .get("drain_lsn")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| Error::Validation("Iggy drain WAL position unavailable".into()))?;
        require_exact_rebind_floor(
            &checkpoint.try_get::<String>("", "initial")?,
            drain,
            confirmed,
            &checkpoint.try_get::<String>("", "admitted")?,
        )?;
        let topics: BTreeSet<_> = rustok_events::event_schemas()
            .map(|schema| crate::producer::event_topic(schema.event_type))
            .collect();
        if required_groups
            .keys()
            .any(|topic| !topics.contains(topic.as_str()))
            || boundaries
                .iter()
                .any(|b| b.route_fingerprint() != route || !topics.contains(b.topic()))
        {
            return Err(Error::Validation(
                "Iggy offline journal boundary scope mismatch".into(),
            ));
        }
        for topic in topics {
            for group in std::iter::once(JOURNAL_MODULE_GROUP).chain(
                required_groups
                    .get(topic)
                    .into_iter()
                    .flatten()
                    .map(String::as_str),
            ) {
                if boundaries
                    .iter()
                    .filter(|b| b.topic() == topic && b.group_name() == group)
                    .count()
                    != 1
                {
                    return Err(Error::Validation(format!(
                        "Iggy offline journal boundary missing or duplicated for {topic}"
                    )));
                }
            }
        }
        Self::verify_first_subscription_inventory(txn, route, boundaries).await?;
        // Only the first route transition is supported. Legacy publication
        // rows remain unscoped, so require the original exact host history.
        Self::verify_first_rebind_host_history_on(txn, route).await?;
        Self::verify_first_rebind_publication_scope_on(txn, route).await?;
        Self::verify_completion_boundaries(
            txn,
            route,
            boundaries,
            required_groups
                .get(crate::MODULE_BUILD_TOPIC)
                .is_some_and(|groups| groups.iter().any(|group| group != JOURNAL_MODULE_GROUP)),
        )
        .await?;
        Ok(wal)
    }

    /// Proves one group reached the unchanged retained tail of its topic.
    pub async fn verify_drained_group(
        &self,
        publication: &str,
        through: Lsn,
        broker: &IggyTransport,
        group: &str,
        topic: &str,
    ) -> Result<IggyCutoverBoundary> {
        if broker.config().topology.consumer_offset_durability != TopicDurability::Persisted {
            return Err(Error::Validation(
                "Iggy journal drain requires persisted consumer acknowledgements".into(),
            ));
        }
        self.require_confirmed_drain(publication, through).await?;
        if !self.verify_publisher_route(publication, broker).await? {
            return Err(Error::Validation(
                "Iggy journal drain requires an admitted broker route".into(),
            ));
        }
        let boundary = broker.observe_drain_group(group, topic).await?;
        broker.verify_initialized_cutover(&boundary).await?;
        if broker.observe_drain_group(group, topic).await? != boundary {
            return Err(Error::Validation(
                "Iggy consumer drain boundary changed during verification".into(),
            ));
        }
        self.require_confirmed_drain(publication, through).await?;
        Ok(boundary)
    }

    /// Checks all groups on one topic, including the deployment's required groups.
    /// The caller supplies the required groups and keeps broker topology paused.
    pub async fn verify_topic_drain(
        &self,
        publication: &str,
        through: Lsn,
        broker: &IggyTransport,
        topic: &str,
        required_groups: &[&str],
    ) -> Result<Vec<IggyCutoverBoundary>> {
        self.require_confirmed_drain(publication, through).await?;
        let groups = broker.list_groups(topic).await?;
        if required_groups.is_empty()
            || required_groups
                .iter()
                .any(|name| !groups.contains_key(*name))
        {
            return Err(Error::Validation(format!(
                "Iggy drain lacks a required consumer group for topic {topic}"
            )));
        }

        let mut boundaries = Vec::with_capacity(groups.len());
        for (group, &id) in &groups {
            let boundary = self
                .verify_drained_group(publication, through, broker, group, topic)
                .await?;
            if boundary.group_id() != id {
                return Err(inventory_changed(topic));
            }
            boundaries.push(boundary);
        }
        if broker.list_groups(topic).await? != groups {
            return Err(inventory_changed(topic));
        }
        self.require_confirmed_drain(publication, through).await?;
        Ok(boundaries)
    }

    /// Verifies every journal topic before allowing the host to retire its writer.
    pub async fn prepare_retirement(
        &self,
        publication: &str,
        broker: &IggyTransport,
        required_groups: &BTreeMap<String, Vec<String>>,
    ) -> Result<JournalRetirement> {
        // Retirement currently proves the original single-route history.
        // A released successor needs a generation-aware owner settlement,
        // even when there are no publications in either generation.
        require_first_generation_retirement(
            Self::consumer_generation(&self.db, broker.admitted_route_fingerprint()).await?,
        )?;
        let status = self
            .drain_status(publication)
            .await?
            .filter(JournalDrainStatus::wal_confirmed)
            .ok_or_else(|| {
                Error::Validation("Close Iggy admission and drain its WAL first".into())
            })?;
        let route = broker.admitted_route_fingerprint();
        let saved = Self::first_subscription_inventory(&self.db, route).await?;
        let required_groups = retirement_required_groups(required_groups, saved.as_deref());
        let topics: BTreeSet<_> = rustok_events::event_schemas()
            .map(|schema| crate::producer::event_topic(schema.event_type))
            .collect();
        if required_groups
            .keys()
            .any(|topic| !topics.contains(topic.as_str()))
        {
            return Err(Error::Validation(
                "Iggy retirement names an unknown journal topic".into(),
            ));
        }
        let mut boundaries = Vec::new();
        for topic in topics {
            let groups: Vec<_> = std::iter::once(JOURNAL_MODULE_GROUP)
                .chain(
                    required_groups
                        .get(topic)
                        .into_iter()
                        .flatten()
                        .map(String::as_str),
                )
                .collect();
            boundaries.extend(
                self.verify_topic_drain(publication, status.through, broker, topic, &groups)
                    .await?,
            );
        }
        Self::verify_first_subscription_inventory(&self.db, route, &boundaries).await?;
        Self::verify_owner_completions(
            &self.db,
            route,
            &boundaries,
            required_groups
                .get(crate::MODULE_BUILD_TOPIC)
                .is_some_and(|groups| groups.iter().any(|group| group != JOURNAL_MODULE_GROUP)),
        )
        .await?;
        self.require_confirmed_drain(publication, status.through)
            .await?;
        Ok(JournalRetirement {
            through: status.through,
            slot: self.bound_drain_slot(&self.db, publication).await?,
            publication: publication.to_owned(),
            route: route.to_owned(),
            boundaries,
        })
    }

    /// Read-only prepared installation gate. The caller has resolved the
    /// database writer through the bound checkpoint and must retain deployment
    /// quiescence against profile transitions while running installer effects.
    /// This is durable writer admission, not a live broker readiness probe.
    pub async fn verify_installation_admission(db: &DatabaseConnection) -> Result<()> {
        let row = db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT c.broker_route AS route
             FROM iggy_journal_checkpoint c CROSS JOIN iggy_journal_admission a
             WHERE c.singleton AND a.singleton AND c.broker_route IS NOT NULL
               AND a.drain_lsn IS NULL
               AND NOT pg_catalog.row_security_active('iggy_journal_checkpoint'::regclass)
               AND NOT pg_catalog.row_security_active('iggy_journal_admission'::regclass)"
                    .to_owned(),
            ))
            .await?
            .ok_or_else(|| {
                Error::Validation(
                    "Iggy installer requires a bound journal with open writer admission".into(),
                )
            })?;
        let route: String = row.try_get("", "route")?;
        let generation = Self::consumer_generation(db, &route).await?;
        if generation == 1
            && Self::first_subscription_inventory(db, &route)
                .await?
                .is_none()
        {
            return Err(Error::Validation(
                "Iggy installer requires a durable subscription inventory".into(),
            ));
        }
        Ok(())
    }

    /// Read the active journal generation for a host consumer. No slot
    /// mutation, route binding or admission reopening is performed here.
    pub async fn consumer_generation(db: &impl ConnectionTrait, route: &str) -> Result<i64> {
        if db.get_database_backend() != DbBackend::Postgres {
            return Err(Error::Validation(
                "Iggy journal consumer requires PostgreSQL".into(),
            ));
        }
        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT generation FROM iggy_journal_checkpoint
             WHERE singleton AND broker_route = $1
               AND NOT EXISTS (SELECT 1 FROM iggy_journal_retirement)
               AND NOT pg_catalog.row_security_active('iggy_journal_checkpoint'::regclass)
               AND NOT pg_catalog.row_security_active('iggy_journal_retirement'::regclass)",
                [route.into()],
            ))
            .await?
            .ok_or_else(|| {
                Error::Validation("Iggy consumer route is not the active journal route".into())
            })?;
        let generation = row.try_get::<i64>("", "generation")?;
        match generation {
            1 => Ok(generation),
            2 => {
                Self::released_successor_floor(db, route).await?;
                Ok(generation)
            }
            _ => Err(Error::Validation("Invalid Iggy journal generation".into())),
        }
    }

    async fn released_successor_floor(db: &impl ConnectionTrait, route: &str) -> Result<Lsn> {
        let row = db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT r.replay_floor::text AS floor
             FROM iggy_journal_closed_rebind r JOIN iggy_journal_successor_releases u USING (observation_id)
             JOIN iggy_journal_checkpoint c USING (singleton)
             WHERE r.singleton AND c.generation = 2 AND c.broker_route = r.target_route
               AND r.target_route = $1 AND c.admitted_lsn >= r.replay_floor
               AND NOT pg_catalog.row_security_active('iggy_journal_successor_releases'::regclass)
               AND NOT pg_catalog.row_security_active('iggy_journal_closed_rebind'::regclass)",
            [route.into()],
        )).await?.ok_or_else(|| Error::Validation("Iggy successor release is not admitted".into()))?;
        parse_journal_position(&row.try_get::<String>("", "floor")?)
    }

    /// Check the admitted inventory for a selected topic/group. Generation 2
    /// uses the released evidence. Generation 1 uses a sealed enrollment when
    /// present; historical adoption is not yet mandatory or implemented.
    pub async fn consumer_group_generation(
        db: &impl ConnectionTrait,
        route: &str,
        group: &str,
        topic: &str,
    ) -> Result<i64> {
        let generation = Self::consumer_generation(db, route).await?;
        if generation == 2 {
            Self::released_consumer_boundary(db, route, group, topic).await?;
        } else if let Some(boundaries) = Self::first_subscription_inventory(db, route).await? {
            select_admitted_consumer_boundary(boundaries, route, group, topic)?;
        }
        Ok(generation)
    }

    async fn released_consumer_boundary(
        db: &impl ConnectionTrait,
        route: &str,
        group: &str,
        topic: &str,
    ) -> Result<IggyCutoverBoundary> {
        let row = db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT o.evidence->'target_groups' AS groups
             FROM iggy_journal_closed_rebind r JOIN iggy_journal_successor_releases u USING (observation_id)
             JOIN iggy_journal_rebind_observations o USING (observation_id)
             WHERE r.singleton AND r.target_route = $1
               AND NOT pg_catalog.row_security_active('iggy_journal_rebind_observations'::regclass)",
            [route.into()],
        )).await?.ok_or_else(|| Error::Validation("Iggy successor inventory unavailable".into()))?;
        let boundaries: Vec<IggyCutoverBoundary> =
            serde_json::from_value(row.try_get::<serde_json::Value>("", "groups")?)?;
        select_pristine_consumer_boundary(boundaries, route, group, topic)
    }

    /// Runtime startup must verify the actual broker incarnation, not only
    /// the SQL group name. Use both before and after joining a group. The
    /// existing broker verification accepts running replicas and does not
    /// seed/reset offsets. It is an observation, not an administrative lease.
    pub async fn verify_consumer_group_route(
        db: &impl ConnectionTrait,
        broker: &IggyTransport,
        group: &str,
        topic: &str,
    ) -> Result<i64> {
        broker.verify_admitted_route().await?;
        let route = broker.admitted_route_fingerprint();
        let generation = Self::consumer_generation(db, route).await?;
        let boundary = if generation == 2 {
            Some(Self::released_consumer_boundary(db, route, group, topic).await?)
        } else {
            Self::first_subscription_inventory(db, route)
                .await?
                .map(|boundaries| {
                    select_admitted_consumer_boundary(boundaries, route, group, topic)
                })
                .transpose()?
        };
        if let Some(boundary) = boundary {
            broker.verify_initialized_cutover(&boundary).await?;
        }
        if Self::consumer_generation(db, route).await? != generation {
            return Err(Error::Validation(
                "Iggy consumer generation changed during broker observation".into(),
            ));
        }
        Ok(generation)
    }

    /// Hold the journal maintenance fence through one admitted broker-side
    /// ACK or DLQ send. A closed writer drain still admits existing consumers,
    /// but an offline settlement, generation change or retirement must not
    /// race this operation. Do not hold the transaction across idle polling
    /// or owner-specific preparation on another connection.
    pub async fn fence_consumer_operation_on(
        txn: &DatabaseTransaction,
        route: &str,
        generation: i64,
    ) -> Result<()> {
        if txn.get_database_backend() != DbBackend::Postgres || !matches!(generation, 1 | 2) {
            return Err(Error::Validation(
                "Invalid Iggy consumer operation scope".into(),
            ));
        }
        // ROW EXCLUSIVE conflicts with the offline SHARE fence but remains
        // compatible with ordinary concurrent consumers and journal writers.
        txn.execute_unprepared("LOCK TABLE iggy_journal_admission IN ROW EXCLUSIVE MODE NOWAIT")
            .await?;
        txn.execute_unprepared(
            "LOCK TABLE iggy_journal_checkpoint, iggy_journal_retirement IN ACCESS SHARE MODE NOWAIT",
        ).await?;
        let admitted = txn
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT singleton FROM iggy_journal_admission WHERE singleton
               AND pg_catalog.current_setting('transaction_isolation') = 'read committed'
               AND NOT pg_catalog.row_security_active('iggy_journal_admission'::regclass)",
            ))
            .await?;
        if admitted.is_none() || Self::consumer_generation(txn, route).await? != generation {
            return Err(Error::Validation(
                "Iggy consumer operation has no active generation authority".into(),
            ));
        }
        Ok(())
    }

    /// Fence one host delivery against offline settlement before effects.
    /// Retain this transaction through the durable completion write. The
    /// completion relation write lock excludes global preflight's SHARE lock;
    /// the admission row share lock serializes with retirement/cancel-drain
    /// and must also be honored by any future generation transition.
    /// Closed write admission still permits draining existing consumer work.
    pub async fn verify_consumer_publication_on(
        txn: &DatabaseTransaction,
        route: &str,
        generation: i64,
        envelope: &ContractEventEnvelope,
    ) -> Result<()> {
        Self::fence_consumer_operation_on(txn, route, generation).await?;
        txn.execute_unprepared("LOCK TABLE iggy_module_completions IN ROW EXCLUSIVE MODE NOWAIT")
            .await?;
        let admission = txn
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT singleton FROM iggy_journal_admission WHERE singleton
             AND pg_catalog.current_setting('transaction_isolation') = 'read committed'
             AND pg_catalog.current_setting('synchronous_commit') <> 'off'
             AND NOT pg_catalog.row_security_active('iggy_journal_admission'::regclass)
             AND NOT pg_catalog.row_security_active('iggy_event_publications'::regclass)
             AND NOT pg_catalog.row_security_active('iggy_module_completions'::regclass)
             FOR SHARE NOWAIT",
            ))
            .await?;
        if admission.is_none() {
            return Err(Error::Validation(
                "Iggy consumer completion admission fence unavailable".into(),
            ));
        }
        let topic = crate::producer::event_topic(envelope.event_type());
        let digest = publication_hash(envelope)?;
        let row = txn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT 1 FROM iggy_event_publications
             WHERE event_id = $1 AND publication_hash = $2
               AND ((journal_generation = $3 AND journal_route = $4 AND journal_topic = $5)
                 OR ($3 = 1 AND journal_generation IS NULL
                     AND journal_route IS NULL AND journal_topic IS NULL))",
                [
                    envelope.id().into(),
                    digest.into(),
                    generation.into(),
                    route.into(),
                    topic.into(),
                ],
            ))
            .await?;
        if row.is_none() {
            return Err(Error::Validation(
                "Iggy consumer event has no matching journal publication in its generation".into(),
            ));
        }
        Ok(())
    }

    /// The caller holds both evidence relations locked and has verified
    /// complete visibility. Establish a bijection between global publication
    /// IDs and the canonical host's completions on the first journal route.
    /// Existing rows do not encode generation provenance, so other routes or
    /// noncanonical groups must be reconciled, not silently ignored.
    async fn verify_first_rebind_host_history_on(
        txn: &DatabaseTransaction,
        route: &str,
    ) -> Result<()> {
        let row = txn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT
                NOT EXISTS (
                    SELECT 1 FROM iggy_module_completions c
                    WHERE c.route <> $1 OR c.consumer_group <> $2
                ) AS scoped,
                NOT EXISTS (
                    SELECT 1 FROM iggy_event_publications p
                    WHERE NOT EXISTS (
                        SELECT 1 FROM iggy_module_completions c
                        WHERE c.route = $1 AND c.consumer_group = $2 AND c.event_id = p.event_id
                    )
                ) AS covered,
                NOT EXISTS (
                    SELECT 1 FROM iggy_module_completions c
                    WHERE NOT EXISTS (
                        SELECT 1 FROM iggy_event_publications p WHERE p.event_id = c.event_id
                    )
                ) AS owned,
                NOT EXISTS (
                    SELECT 1 FROM iggy_module_completions
                    WHERE route = $1 AND consumer_group = $2
                    GROUP BY event_id HAVING COUNT(*) > 1
                ) AS unique_event,
                NOT EXISTS (
                    SELECT 1 FROM iggy_module_completions
                    WHERE route = $1 AND consumer_group = $2
                    GROUP BY topic, partition, first_offset HAVING COUNT(*) > 1
                ) AS unique_position",
                [route.into(), JOURNAL_MODULE_GROUP.into()],
            ))
            .await?
            .ok_or_else(|| {
                Error::Validation("Iggy first-generation host history unavailable".into())
            })?;
        for (column, message) in [
            (
                "scoped",
                "Iggy host history contains another route or consumer group",
            ),
            (
                "covered",
                "Iggy host group has incomplete publication receipts",
            ),
            ("owned", "Iggy host completion has no journal publication"),
            (
                "unique_event",
                "Iggy host publication has ambiguous completion topics",
            ),
            (
                "unique_position",
                "Iggy host completion coordinate identifies multiple publications",
            ),
        ] {
            if !row.try_get::<bool>("", column)? {
                return Err(Error::Validation(message.into()));
            }
        }
        Ok(())
    }

    /// New publications carry exact scope. Historical unscoped publications
    /// still require the separate exact first-generation host bijection;
    /// do not synthesize scope from their opaque hashes or completion rows.
    async fn verify_first_rebind_publication_scope_on(
        txn: &DatabaseTransaction,
        route: &str,
    ) -> Result<()> {
        let row = txn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT checkpoint.generation = 1 AND checkpoint.broker_route = $1
                AND NOT EXISTS (
                    SELECT 1 FROM iggy_event_publications p
                    WHERE p.journal_generation IS NOT NULL
                      AND (p.journal_generation <> checkpoint.generation OR p.journal_route <> $1
                        OR NOT EXISTS (
                            SELECT 1 FROM iggy_module_completions c
                            WHERE c.event_id = p.event_id AND c.route = p.journal_route
                              AND c.consumer_group = $2 AND c.topic = p.journal_topic
                        ))
                ) AS exact
             FROM iggy_journal_checkpoint checkpoint WHERE singleton",
                [route.into(), JOURNAL_MODULE_GROUP.into()],
            ))
            .await?
            .ok_or_else(|| Error::Validation("Iggy journal generation unavailable".into()))?;
        if !row.try_get::<bool>("", "exact")? {
            return Err(Error::Validation("Iggy publication scope or completion topic does not match the first journal generation".into()));
        }
        Ok(())
    }

    async fn verify_owner_completions(
        db: &impl ConnectionTrait,
        route: &str,
        boundaries: &[IggyCutoverBoundary],
        build_group_declared: bool,
    ) -> Result<()> {
        let missing = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT 1 FROM iggy_event_publications p
             WHERE NOT EXISTS (SELECT 1 FROM iggy_module_completions c
                 WHERE c.route = $1 AND c.consumer_group = $2 AND c.event_id = p.event_id) LIMIT 1",
                [route.into(), JOURNAL_MODULE_GROUP.into()],
            ))
            .await?;
        if missing.is_some() {
            return Err(Error::Validation(
                "Iggy host group has incomplete publication receipts".into(),
            ));
        }
        Self::verify_completion_boundaries(db, route, boundaries, build_group_declared).await
    }

    pub async fn verify_completion_boundaries(
        db: &impl ConnectionTrait,
        route: &str,
        boundaries: &[IggyCutoverBoundary],
        build_group_declared: bool,
    ) -> Result<()> {
        Self::verify_completion_boundaries_in(db, route, boundaries, build_group_declared, false)
            .await
    }

    async fn verify_completion_boundaries_in(
        db: &impl ConnectionTrait,
        route: &str,
        boundaries: &[IggyCutoverBoundary],
        build_group_declared: bool,
        include_compacted: bool,
    ) -> Result<()> {
        let relation = if include_compacted {
            "iggy_host_completion_evidence"
        } else {
            "iggy_module_completions"
        };
        let occupied = db
            .query_all_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                format!(
                    "SELECT topic, partition, max(first_offset) AS last_seen FROM {relation}
             WHERE route = $1 AND consumer_group = $2 GROUP BY topic, partition"
                ),
                [route.into(), JOURNAL_MODULE_GROUP.into()],
            ))
            .await?;
        for row in occupied {
            let topic: String = row.try_get("", "topic")?;
            if topic == crate::MODULE_BUILD_TOPIC && !build_group_declared {
                return Err(Error::Validation(
                    "Declare the module-build consumer group before retiring Iggy".into(),
                ));
            }
            let partition = u32::try_from(row.try_get::<i64>("", "partition")?)
                .map_err(|_| Error::Validation("Invalid Iggy completion partition".into()))?;
            let last_seen = u64::try_from(row.try_get::<i64>("", "last_seen")?)
                .map_err(|_| Error::Validation("Invalid Iggy completion offset".into()))?;
            let tail = boundaries
                .iter()
                .find(|boundary| {
                    boundary.topic() == topic && boundary.group_name() == JOURNAL_MODULE_GROUP
                })
                .and_then(|boundary| boundary.offsets().get(&partition).copied().flatten());
            if tail.is_none_or(|tail| tail < last_seen) {
                return Err(Error::Validation(format!(
                    "Iggy completion history is missing on {topic} partition {partition}"
                )));
            }
        }
        Ok(())
    }

    /// Persist an observation from the trusted Events offline composition.
    /// This is audit history, NOT a rebind capability. The caller must have
    /// freshly verified all owners and broker boundaries on this transaction,
    /// retain their fences, and roll back on error. No runtime reads this
    /// table to admit a publisher, release a source or initialize offsets.
    pub async fn record_offline_rebind_observation_on(
        txn: &DatabaseTransaction,
        observation_id: Uuid,
        operator_id: Uuid,
        evidence: &serde_json::Value,
    ) -> Result<()> {
        if txn.get_database_backend() != DbBackend::Postgres
            || observation_id.is_nil()
            || operator_id.is_nil()
        {
            return Err(Error::Validation(
                "Invalid Iggy rebind observation identity or backend".into(),
            ));
        }
        txn.execute_unprepared(
            "LOCK TABLE iggy_journal_rebind_observations IN EXCLUSIVE MODE NOWAIT",
        )
        .await?;
        let visibility = txn
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT pg_catalog.current_setting('transaction_isolation') = 'read committed'
                AND pg_catalog.current_setting('synchronous_commit') <> 'off'
                AND NOT pg_catalog.row_security_active('iggy_journal_rebind_observations'::regclass)
                AS complete",
            ))
            .await?
            .ok_or_else(|| Error::Validation("Iggy observation visibility unavailable".into()))?;
        if !visibility.try_get::<bool>("", "complete")? {
            return Err(Error::Validation(
                "Iggy observation requires current, durable and complete visibility".into(),
            ));
        }
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO iggy_journal_rebind_observations (observation_id, operator_id, evidence)
             VALUES ($1, $2, $3::jsonb) ON CONFLICT (observation_id) DO NOTHING",
            [
                observation_id.into(),
                operator_id.into(),
                evidence.clone().into(),
            ],
        ))
        .await?;
        // Exact persisted readback, not merely affected-row count. A retry
        // may only reuse its ID for the same operator and same observation.
        let row = txn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT operator_id = $2 AND evidence = $3::jsonb AS exact
             FROM iggy_journal_rebind_observations WHERE observation_id = $1",
                [
                    observation_id.into(),
                    operator_id.into(),
                    evidence.clone().into(),
                ],
            ))
            .await?
            .ok_or_else(|| Error::Validation("Iggy rebind observation was not recorded".into()))?;
        if !row.try_get::<bool>("", "exact")? {
            return Err(Error::Validation(
                "Iggy rebind observation identity conflict".into(),
            ));
        }
        Ok(())
    }

    /// Read back the committed, still-closed first handover under SQL
    /// maintenance fences. The observation is not runtime admission.
    pub async fn verify_closed_successor_on(
        txn: &DatabaseTransaction,
        old_route: &str,
        target_route: &str,
    ) -> Result<serde_json::Value> {
        let wal = Self::verify_offline_wal_drain_on(txn, target_route).await?;
        txn.execute_unprepared(
            "LOCK TABLE iggy_event_publications, iggy_module_completions, iggy_journal_closed_rebind, iggy_journal_rebind_observations IN SHARE MODE NOWAIT",
        ).await?;
        let row = txn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT o.evidence, o.operator_id, o.observation_id
             FROM iggy_journal_closed_rebind r
             JOIN iggy_journal_rebind_observations o ON o.observation_id = r.observation_id
             JOIN iggy_journal_checkpoint c ON c.singleton = r.singleton
             JOIN iggy_journal_admission a ON a.singleton = r.singleton
             WHERE r.singleton AND r.old_route = $1 AND r.target_route = $2
               AND c.generation = 2 AND c.broker_route = r.target_route
               AND c.admitted_lsn = r.replay_floor AND a.drain_lsn = r.drain_lsn
               AND r.replay_floor = $3::text::pg_lsn
               AND pg_catalog.current_setting('transaction_isolation') = 'read committed'
               AND pg_catalog.current_setting('row_security') = 'off'",
                [
                    old_route.into(),
                    target_route.into(),
                    wal.get("confirmed_lsn")
                        .and_then(serde_json::Value::as_str)
                        .ok_or_else(|| {
                            Error::Validation("Iggy closed successor floor unavailable".into())
                        })?
                        .into(),
                ],
            ))
            .await?
            .ok_or_else(|| {
                Error::Validation(
                    "Iggy closed successor does not match committed transition".into(),
                )
            })?;
        let evidence: serde_json::Value = row.try_get("", "evidence")?;
        if evidence.get("kind").and_then(serde_json::Value::as_str)
            != Some("offline_journal_rebind_observation_v1")
            || evidence
                .get("old_route")
                .and_then(serde_json::Value::as_str)
                != Some(old_route)
            || evidence
                .get("target_route")
                .and_then(serde_json::Value::as_str)
                != Some(target_route)
            || evidence.get("source").and_then(|source| source.get("wal")) != Some(&wal)
        {
            return Err(Error::Validation(
                "Iggy closed successor evidence conflicts with live WAL".into(),
            ));
        }
        Self::verify_first_rebind_host_history_on(txn, old_route).await?;
        let scope = txn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT NOT EXISTS (
                SELECT 1 FROM iggy_event_publications p
                WHERE p.journal_generation IS NOT NULL AND
                  (p.journal_generation <> 1 OR p.journal_route <> $1 OR NOT EXISTS (
                     SELECT 1 FROM iggy_module_completions c
                     WHERE c.event_id = p.event_id AND c.route = p.journal_route
                       AND c.consumer_group = $2 AND c.topic = p.journal_topic))
             ) AS exact",
                [old_route.into(), JOURNAL_MODULE_GROUP.into()],
            ))
            .await?
            .ok_or_else(|| {
                Error::Validation("Iggy historical publication scope unavailable".into())
            })?;
        if !scope.try_get::<bool>("", "exact")? {
            return Err(Error::Validation(
                "Iggy closed successor has inconsistent publication history".into(),
            ));
        }
        Ok(serde_json::json!({
            "observation_id": row.try_get::<Uuid>("", "observation_id")?,
            "operator_id": row.try_get::<Uuid>("", "operator_id")?,
            "evidence": evidence,
        }))
    }

    /// Trusted Events composition only, after closed successor verification
    /// and explicit owner releases in this transaction. Recheck the exact
    /// stopped WAL floor before writing the immutable release and opening
    /// admission; the previous transition remains historical authority.
    pub async fn release_closed_successor_on(
        txn: &DatabaseTransaction,
        old_route: &str,
        target_route: &str,
        observation_id: Uuid,
        operator_id: Uuid,
    ) -> Result<()> {
        if observation_id.is_nil() || operator_id.is_nil() {
            return Err(Error::Validation(
                "Invalid successor release identity".into(),
            ));
        }
        txn.execute_unprepared(
            "LOCK TABLE iggy_journal_admission, iggy_journal_checkpoint, iggy_journal_retirement IN EXCLUSIVE MODE NOWAIT",
        ).await?;
        txn.execute_unprepared(
            "LOCK TABLE iggy_journal_successor_releases IN EXCLUSIVE MODE NOWAIT",
        )
        .await?;
        let exact = Self::verify_closed_successor_on(txn, old_route, target_route).await?;
        if exact.get("observation_id") != Some(&serde_json::json!(observation_id)) {
            return Err(Error::Validation(
                "Iggy successor release observation changed".into(),
            ));
        }
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO iggy_journal_successor_releases (observation_id, operator_id) VALUES ($1, $2)",
            [observation_id.into(), operator_id.into()],
        )).await?;
        let opened = txn
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE iggy_journal_admission a SET drain_lsn = NULL
             FROM iggy_journal_closed_rebind r
             WHERE a.singleton AND r.singleton AND r.observation_id = $1
               AND a.drain_lsn = r.drain_lsn
               AND pg_catalog.current_setting('synchronous_commit') <> 'off'",
                [observation_id.into()],
            ))
            .await?;
        if opened.rows_affected() != 1 {
            return Err(Error::Validation(
                "Iggy successor write admission did not open".into(),
            ));
        }
        Ok(())
    }

    /// Read-only host settlement for a released successor. Historical
    /// completions must still match the sealed predecessor boundaries,
    /// and current completions must match the freshly drained successor.
    /// This is deliberately not an owner retirement proof.
    pub async fn verify_released_successor_host_settlement_on(
        txn: &DatabaseTransaction,
        route: &str,
        current: &[IggyCutoverBoundary],
    ) -> Result<serde_json::Value> {
        let wal = Self::verify_offline_wal_drain_on(txn, route).await?;
        txn.execute_unprepared(
            "LOCK TABLE iggy_event_publications, iggy_module_completions, iggy_journal_closed_rebind, iggy_journal_rebind_observations, iggy_journal_successor_releases IN SHARE MODE NOWAIT",
        ).await?;
        let row = txn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT r.old_route, r.replay_floor::text AS floor, c.initial_lsn::text AS initial,
                    c.admitted_lsn::text AS admitted, o.evidence, r.observation_id
             FROM iggy_journal_closed_rebind r
             JOIN iggy_journal_successor_releases u USING (observation_id)
             JOIN iggy_journal_rebind_observations o USING (observation_id)
             JOIN iggy_journal_checkpoint c ON c.singleton = r.singleton
             WHERE r.singleton AND r.target_route = $1 AND c.broker_route = r.target_route
               AND c.generation = 2 AND c.admitted_lsn >= r.replay_floor
               AND pg_catalog.current_setting('transaction_isolation') = 'read committed'
               AND pg_catalog.current_setting('row_security') = 'off'",
                [route.into()],
            ))
            .await?
            .ok_or_else(|| {
                Error::Validation("Iggy released successor settlement authority unavailable".into())
            })?;
        let old_route: String = row.try_get("", "old_route")?;
        let floor: String = row.try_get("", "floor")?;
        let drain = wal
            .get("drain_lsn")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| Error::Validation("Iggy successor drain missing".into()))?;
        let confirmed = wal
            .get("confirmed_lsn")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| Error::Validation("Iggy successor confirmed WAL missing".into()))?;
        require_exact_rebind_floor(
            &row.try_get::<String>("", "initial")?,
            drain,
            confirmed,
            &row.try_get::<String>("", "admitted")?,
        )?;
        require_lifecycle_drain_after_floor(
            parse_journal_position(drain)?,
            Some(parse_journal_position(&floor)?),
        )?;
        let evidence: serde_json::Value = row.try_get("", "evidence")?;
        if evidence.get("kind").and_then(serde_json::Value::as_str)
            != Some("offline_journal_rebind_observation_v1")
            || evidence
                .get("old_route")
                .and_then(serde_json::Value::as_str)
                != Some(old_route.as_str())
            || evidence
                .get("target_route")
                .and_then(serde_json::Value::as_str)
                != Some(route)
            || evidence
                .pointer("/source/wal/confirmed_lsn")
                .and_then(serde_json::Value::as_str)
                != Some(floor.as_str())
        {
            return Err(Error::Validation(
                "Iggy historical transition evidence conflicts with replay floor".into(),
            ));
        }
        let historical: Vec<IggyCutoverBoundary> = serde_json::from_value(
            evidence
                .get("old_groups")
                .cloned()
                .ok_or_else(|| Error::Validation("Iggy historical groups missing".into()))?,
        )?;
        let released: Vec<IggyCutoverBoundary> = serde_json::from_value(
            evidence
                .get("target_groups")
                .cloned()
                .ok_or_else(|| Error::Validation("Iggy released groups missing".into()))?,
        )?;
        verify_settlement_inventory(&historical, &old_route)?;
        verify_settlement_inventory(&released, route)?;
        verify_settlement_inventory(current, route)?;
        if released.len() != current.len()
            || released.iter().any(|saved| {
                saved.offsets().values().any(Option::is_some)
                    || current
                        .iter()
                        .filter(|observed| saved.same_incarnation(observed))
                        .count()
                        != 1
            })
        {
            return Err(Error::Validation(
                "Iggy successor drained inventory differs from released incarnations".into(),
            ));
        }
        Self::verify_two_generation_host_history_on(txn, &old_route, route).await?;
        let build_declared = |boundaries: &[IggyCutoverBoundary]| {
            boundaries.iter().any(|b| {
                b.topic() == crate::MODULE_BUILD_TOPIC && b.group_name() != JOURNAL_MODULE_GROUP
            })
        };
        Self::verify_completion_boundaries(
            txn,
            &old_route,
            &historical,
            build_declared(&historical),
        )
        .await?;
        Self::verify_completion_boundaries(txn, route, current, build_declared(current)).await?;
        Ok(serde_json::json!({
            "observation_id": row.try_get::<Uuid>("", "observation_id")?,
            "old_route": old_route,
            "target_route": route,
            "historical_replay_floor": floor,
            "wal": wal,
            "host_settled": true,
            "retirement_authorized": false,
        }))
    }

    /// Match every publication to exactly one canonical host completion,
    /// across both generations. Legacy unscoped rows can only belong to
    /// the predecessor. Reject orphan, wrong-route/topic and duplicate
    /// evidence rather than filtering away a damaged generation.
    async fn verify_two_generation_host_history_on(
        txn: &DatabaseTransaction,
        old_route: &str,
        route: &str,
    ) -> Result<()> {
        Self::verify_two_generation_host_history_in(txn, old_route, route, false).await
    }

    async fn verify_two_generation_host_history_in(
        txn: &DatabaseTransaction,
        old_route: &str,
        route: &str,
        include_compacted: bool,
    ) -> Result<()> {
        let relation = if include_compacted {
            "iggy_host_completion_evidence"
        } else {
            "iggy_module_completions"
        };
        if old_route == route {
            return Err(Error::Validation(
                "Iggy settlement requires distinct generation routes".into(),
            ));
        }
        let row = txn.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            format!("SELECT
                NOT EXISTS (
                    SELECT 1 FROM iggy_event_publications p
                    WHERE NOT ((
                        (p.journal_generation IS NULL AND p.journal_route IS NULL AND p.journal_topic IS NULL)
                        OR (p.journal_generation = 1 AND p.journal_route = $1 AND p.journal_topic IS NOT NULL)
                        OR (p.journal_generation = 2 AND p.journal_route = $2 AND p.journal_topic IS NOT NULL)
                    ) IS TRUE)
                ) AS scoped,
                NOT EXISTS (
                    SELECT 1 FROM iggy_event_publications p
                    WHERE NOT EXISTS (
                        SELECT 1 FROM {relation} c
                        WHERE c.event_id = p.event_id AND c.consumer_group = $3
                          AND c.route = COALESCE(p.journal_route, $1)
                          AND (p.journal_topic IS NULL OR c.topic = p.journal_topic)
                    )
                ) AS covered,
                NOT EXISTS (
                    SELECT 1 FROM {relation} c
                    LEFT JOIN iggy_event_publications p ON p.event_id = c.event_id
                    WHERE p.event_id IS NULL OR c.consumer_group <> $3
                       OR c.route <> COALESCE(p.journal_route, $1)
                       OR (p.journal_topic IS NOT NULL AND c.topic <> p.journal_topic)
                ) AS owned,
                NOT EXISTS (
                    SELECT 1 FROM {relation} GROUP BY event_id HAVING COUNT(*) > 1
                ) AS unique_event,
                NOT EXISTS (
                    SELECT 1 FROM {relation}
                    GROUP BY route, consumer_group, topic, partition, first_offset HAVING COUNT(*) > 1
                ) AS unique_position"),
            [old_route.into(), route.into(), JOURNAL_MODULE_GROUP.into()],
        )).await?.ok_or_else(|| Error::Validation("Iggy two-generation host history unavailable".into()))?;
        for (column, message) in [
            ("scoped", "Iggy publication has invalid generation scope"),
            (
                "covered",
                "Iggy generation has incomplete host publication receipts",
            ),
            (
                "owned",
                "Iggy host completion has no matching scoped publication",
            ),
            (
                "unique_event",
                "Iggy publication has multiple host completions",
            ),
            (
                "unique_position",
                "Iggy host completion coordinate identifies multiple publications",
            ),
        ] {
            if !row.try_get::<bool>("", column)? {
                return Err(Error::Validation(message.into()));
            }
        }
        Ok(())
    }

    /// Commit the first route change while leaving successor admission closed.
    /// Trusted offline Events composition only: all owner, neutral and broker
    /// checks must have just run on this transaction. A saved observation
    /// alone is not authorization. No runtime can activate generation 2 yet.
    pub async fn commit_closed_first_rebind_on(
        txn: &DatabaseTransaction,
        observation_id: Uuid,
        operator_id: Uuid,
        old_route: &str,
        target_route: &str,
        evidence: &serde_json::Value,
    ) -> Result<()> {
        if txn.get_database_backend() != DbBackend::Postgres || old_route == target_route {
            return Err(Error::Validation(
                "Invalid closed journal transition".into(),
            ));
        }
        txn.execute_unprepared(
            "LOCK TABLE iggy_journal_admission, iggy_journal_checkpoint, iggy_journal_retirement IN EXCLUSIVE MODE NOWAIT",
        ).await?;
        txn.execute_unprepared(
            "LOCK TABLE iggy_event_publications, iggy_module_completions IN SHARE MODE NOWAIT",
        )
        .await?;
        let wal = Self::verify_offline_wal_drain_on(txn, old_route).await?;
        if evidence.get("source").and_then(|source| source.get("wal")) != Some(&wal)
            || evidence
                .get("old_route")
                .and_then(serde_json::Value::as_str)
                != Some(old_route)
            || evidence
                .get("target_route")
                .and_then(serde_json::Value::as_str)
                != Some(target_route)
        {
            return Err(Error::Validation(
                "Iggy closed transition evidence changed".into(),
            ));
        }
        Self::verify_first_rebind_host_history_on(txn, old_route).await?;
        Self::verify_first_rebind_publication_scope_on(txn, old_route).await?;
        let confirmed = wal
            .get("confirmed_lsn")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| Error::Validation("Iggy replay floor unavailable".into()))?;
        Self::record_offline_rebind_observation_on(txn, observation_id, operator_id, evidence)
            .await?;
        txn.execute_unprepared("LOCK TABLE iggy_journal_closed_rebind IN EXCLUSIVE MODE NOWAIT")
            .await?;
        let inserted = txn
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO iggy_journal_closed_rebind
                (observation_id, old_route, target_route, drain_lsn, replay_floor)
             SELECT $1, $2, $3, a.drain_lsn, c.admitted_lsn
             FROM iggy_journal_admission a CROSS JOIN iggy_journal_checkpoint c
             WHERE a.singleton AND c.singleton AND c.generation = 1
               AND c.broker_route = $2 AND c.admitted_lsn = $4::text::pg_lsn
               AND a.drain_lsn BETWEEN c.initial_lsn AND c.admitted_lsn
               AND NOT EXISTS (SELECT 1 FROM iggy_journal_retirement)
               AND NOT pg_catalog.row_security_active('iggy_journal_closed_rebind'::regclass)
               AND pg_catalog.current_setting('synchronous_commit') <> 'off'",
                [
                    observation_id.into(),
                    old_route.into(),
                    target_route.into(),
                    confirmed.into(),
                ],
            ))
            .await?;
        if inserted.rows_affected() != 1 {
            return Err(Error::Validation(
                "Iggy closed transition could not reserve exact replay floor".into(),
            ));
        }
        let updated = txn
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE iggy_journal_checkpoint SET broker_route = $2, generation = 2
             WHERE singleton AND generation = 1 AND broker_route = $1
               AND admitted_lsn = $3::text::pg_lsn",
                [old_route.into(), target_route.into(), confirmed.into()],
            ))
            .await?;
        if updated.rows_affected() != 1 {
            return Err(Error::Validation(
                "Iggy closed transition lost checkpoint authority".into(),
            ));
        }
        Ok(())
    }

    /// Records irreversible journal retirement in the same transaction as the host profile.
    pub async fn retire_in_transaction(
        &self,
        txn: &DatabaseTransaction,
        proof: JournalRetirement,
        actor: Uuid,
    ) -> Result<()> {
        txn.execute_unprepared(
            "LOCK TABLE iggy_journal_admission, iggy_journal_checkpoint, iggy_journal_retirement IN EXCLUSIVE MODE NOWAIT",
        ).await?;
        let fence = txn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT 1 FROM iggy_journal_admission
             WHERE singleton AND drain_lsn = $1::text::pg_lsn
               AND pg_catalog.current_setting('synchronous_commit') <> 'off'
             FOR UPDATE NOWAIT",
                [proof.through.to_string().into()],
            ))
            .await?;
        require_first_generation_retirement(Self::consumer_generation(txn, &proof.route).await?)?;
        let slot = self.bound_drain_slot(txn, &proof.publication).await?;
        let route = self.journal.checkpoint_broker_route(txn, &slot).await?;
        if fence.is_none()
            || route.as_deref() != Some(proof.route.as_str())
            || slot.system_id != proof.slot.system_id
            || slot.database_oid != proof.slot.database_oid
            || slot.publication_oid != proof.slot.publication_oid
            || parse_journal_position(&slot.confirmed_lsn)? < proof.through
        {
            return Err(Error::Validation(
                "Iggy drain changed before retirement".into(),
            ));
        }
        Self::verify_first_subscription_inventory(txn, &proof.route, &proof.boundaries).await?;
        Self::record_retirement_on(
            txn,
            &proof.through.to_string(),
            &proof.route,
            actor,
            &proof.boundaries,
        )
        .await
    }

    /// Trusted Events composition only: all generation-aware owner and neutral
    /// receipt fences, the profile fence and Outbox admission must already be
    /// held. This does not authorize retirement from a standalone host report.
    /// Revalidate the exact host settlement under write-exclusion locks before
    /// recording irreversible retirement in the caller's transaction.
    pub async fn retire_released_successor_on(
        txn: &DatabaseTransaction,
        route: &str,
        current: &[IggyCutoverBoundary],
        expected_settlement: &serde_json::Value,
        actor: Uuid,
    ) -> Result<()> {
        if actor.is_nil() {
            return Err(Error::Validation("Invalid Iggy retirement operator".into()));
        }
        txn.execute_unprepared(
            "LOCK TABLE iggy_journal_admission, iggy_journal_checkpoint, iggy_journal_retirement IN EXCLUSIVE MODE NOWAIT",
        ).await?;
        let exact = Self::verify_released_successor_host_settlement_on(txn, route, current).await?;
        if &exact != expected_settlement {
            return Err(Error::Validation(
                "Iggy successor settlement changed before retirement".into(),
            ));
        }
        let through = exact
            .pointer("/wal/drain_lsn")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| Error::Validation("Iggy successor drain missing".into()))?;
        Self::record_retirement_on(txn, through, route, actor, current).await
    }

    /// Compact a bounded batch of host completions only after the released
    /// successor is permanently retired. The Events caller holds the profile
    /// fence and checks the persisted Outbox profile. No broker is needed.
    pub async fn compact_retired_completions_on(
        txn: &DatabaseTransaction,
        observation_id: Uuid,
        max_rows: u32,
    ) -> Result<u64> {
        if txn.get_database_backend() != DbBackend::Postgres
            || observation_id.is_nil()
            || !(1..=4096).contains(&max_rows)
        {
            return Err(Error::Validation(
                "Invalid retired Iggy completion compaction scope".into(),
            ));
        }
        txn.execute_unprepared(
            "LOCK TABLE iggy_journal_admission, iggy_journal_checkpoint, iggy_journal_retirement,
                        iggy_journal_closed_rebind, iggy_journal_rebind_observations, iggy_journal_successor_releases
             IN SHARE MODE NOWAIT",
        ).await?;
        txn.execute_unprepared(
            "LOCK TABLE iggy_event_publications, iggy_module_completions IN EXCLUSIVE MODE NOWAIT",
        )
        .await?;
        let row = txn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT r.old_route, r.target_route, r.replay_floor::text AS floor,
                    o.evidence, t.consumer_boundaries
             FROM iggy_journal_closed_rebind r
             JOIN iggy_journal_successor_releases u USING (observation_id)
             JOIN iggy_journal_rebind_observations o USING (observation_id)
             JOIN iggy_journal_checkpoint c USING (singleton)
             JOIN iggy_journal_admission a USING (singleton)
             JOIN iggy_journal_retirement t USING (singleton)
             WHERE r.singleton AND r.observation_id = $1
               AND c.generation = 2 AND c.broker_route = r.target_route
               AND t.route = r.target_route AND t.drain_lsn = a.drain_lsn
               AND t.drain_lsn > r.replay_floor AND c.admitted_lsn >= t.drain_lsn
               AND pg_catalog.current_setting('transaction_isolation') = 'read committed'
               AND pg_catalog.current_setting('row_security') = 'off'
               AND pg_catalog.current_setting('synchronous_commit') <> 'off'",
                [observation_id.into()],
            ))
            .await?
            .ok_or_else(|| {
                Error::Validation("Iggy retired successor compaction authority unavailable".into())
            })?;
        let old_route: String = row.try_get("", "old_route")?;
        let route: String = row.try_get("", "target_route")?;
        let evidence: serde_json::Value = row.try_get("", "evidence")?;
        if evidence.get("kind").and_then(serde_json::Value::as_str)
            != Some("offline_journal_rebind_observation_v1")
            || evidence
                .get("old_route")
                .and_then(serde_json::Value::as_str)
                != Some(old_route.as_str())
            || evidence
                .get("target_route")
                .and_then(serde_json::Value::as_str)
                != Some(route.as_str())
            || evidence
                .pointer("/source/wal/confirmed_lsn")
                .and_then(serde_json::Value::as_str)
                != Some(row.try_get::<String>("", "floor")?.as_str())
        {
            return Err(Error::Validation(
                "Iggy retired transition identity mismatch".into(),
            ));
        }
        let decode = |key: &str| -> Result<Vec<IggyCutoverBoundary>> {
            Ok(serde_json::from_value(
                evidence.get(key).cloned().ok_or_else(|| {
                    Error::Validation("Iggy retired transition inventory missing".into())
                })?,
            )?)
        };
        let old = decode("old_groups")?;
        let released = decode("target_groups")?;
        let current: Vec<IggyCutoverBoundary> =
            serde_json::from_value(row.try_get::<serde_json::Value>("", "consumer_boundaries")?)?;
        verify_settlement_inventory(&old, &old_route)?;
        verify_settlement_inventory(&released, &route)?;
        verify_settlement_inventory(&current, &route)?;
        if released.len() != current.len()
            || released.iter().any(|saved| {
                saved.offsets().values().any(Option::is_some)
                    || current
                        .iter()
                        .filter(|observed| saved.same_incarnation(observed))
                        .count()
                        != 1
            })
        {
            return Err(Error::Validation(
                "Iggy retired successor inventory mismatch".into(),
            ));
        }
        let verify = || async {
            Self::verify_two_generation_host_history_in(txn, &old_route, &route, true).await?;
            for (route, boundaries) in [(&old_route, &old), (&route, &current)] {
                let build_declared = boundaries.iter().any(|b| {
                    b.topic() == crate::MODULE_BUILD_TOPIC && b.group_name() != JOURNAL_MODULE_GROUP
                });
                Self::verify_completion_boundaries_in(txn, route, boundaries, build_declared, true)
                    .await?;
            }
            Ok::<(), Error>(())
        };
        verify().await?;
        let rows = txn
            .query_all_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT event_id, route, topic, partition, first_offset, payload_hash
             FROM iggy_module_completions ORDER BY event_id LIMIT $1",
                [i64::from(max_rows).into()],
            ))
            .await?;
        // Full evidence is retained by the database trigger. Require exact
        // per-event transfer and absence of the original row before commit.
        for row in &rows {
            let id: Uuid = row.try_get("", "event_id")?;
            let updated = txn.execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE iggy_event_publications p SET
                    completion_partition = c.partition, completion_offset = c.first_offset,
                    completion_hash = c.payload_hash,
                    completion_legacy_topic = CASE WHEN p.journal_topic IS NULL THEN c.topic ELSE NULL END
                 FROM iggy_module_completions c
                 WHERE p.event_id = $1 AND c.event_id = p.event_id AND p.completion_partition IS NULL",
                [id.into()],
            )).await?;
            if updated.rows_affected() != 1 {
                return Err(Error::Validation(
                    "Iggy completion transfer did not update exactly one publication".into(),
                ));
            }
            let exact = txn.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT 1 FROM iggy_host_completion_evidence c WHERE c.event_id = $1
                 AND c.route = $2 AND c.topic = $3 AND c.partition = $4
                 AND c.first_offset = $5 AND c.payload_hash = $6
                 AND NOT EXISTS (SELECT 1 FROM iggy_module_completions source WHERE source.event_id = c.event_id)",
                [
                    id.into(),
                    row.try_get::<String>("", "route")?.into(),
                    row.try_get::<String>("", "topic")?.into(),
                    row.try_get::<i64>("", "partition")?.into(),
                    row.try_get::<i64>("", "first_offset")?.into(),
                    row.try_get::<Vec<u8>>("", "payload_hash")?.into(),
                ],
            )).await?;
            if exact.is_none() {
                return Err(Error::Validation(
                    "Iggy completion transfer readback mismatch".into(),
                ));
            }
        }
        verify().await?;
        Ok(rows.len() as u64)
    }

    async fn record_retirement_on(
        txn: &DatabaseTransaction,
        through: &str,
        route: &str,
        actor: Uuid,
        boundaries: &[IggyCutoverBoundary],
    ) -> Result<()> {
        let boundaries = serde_json::to_value(boundaries)?;
        let inserted = txn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO iggy_journal_retirement (drain_lsn, route, actor, consumer_boundaries)
             VALUES ($1::text::pg_lsn, $2, $3, $4::jsonb)
             RETURNING singleton AND drain_lsn = $1::text::pg_lsn AND route = $2
                 AND actor = $3 AND consumer_boundaries = $4::jsonb AS exact",
                [
                    through.into(),
                    route.into(),
                    actor.into(),
                    boundaries.into(),
                ],
            ))
            .await?
            .ok_or_else(|| Error::Validation("Iggy journal retirement was not recorded".into()))?;
        if !inserted.try_get::<bool>("", "exact")? {
            return Err(Error::Validation(
                "Iggy journal retirement evidence changed during the write".into(),
            ));
        }
        Ok(())
    }

    async fn require_confirmed_drain(&self, publication: &str, through: Lsn) -> Result<()> {
        let status = self.drain_status(publication).await?;
        if !status.is_some_and(|status| status.through == through && status.wal_confirmed()) {
            return Err(Error::Validation(
                "Iggy journal drain changed or WAL is still pending".into(),
            ));
        }
        Ok(())
    }

    /// Reopens only the observed drain so handlers can finish follow-up publications.
    pub async fn cancel_drain(&self, publication: &str, through: Lsn) -> Result<()> {
        let txn = self.db.begin().await?;
        let (admission, successor_floor) = self.lock_drain_lifecycle(&txn, publication).await?;
        require_lifecycle_drain_after_floor(through, successor_floor)?;
        let current = admission
            .as_deref()
            .map(parse_journal_position)
            .transpose()?;
        if current != Some(through) {
            return Err(Error::Validation(
                "Iggy journal drain changed before cancellation".into(),
            ));
        }
        let updated = txn
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE iggy_journal_admission SET drain_lsn = NULL
             WHERE singleton AND drain_lsn = $1::text::pg_lsn
               AND pg_catalog.current_setting('synchronous_commit') <> 'off'",
                [through.to_string().into()],
            ))
            .await?;
        if updated.rows_affected() != 1 {
            return Err(Error::Validation(
                "Iggy journal drain changed or synchronous commit is off".into(),
            ));
        }
        txn.commit().await?;
        Ok(())
    }

    /// Serialize mutable same-route drain operations with writers,
    /// retirement and offline rebind/release. Inspect the generation after
    /// acquiring the admission fence, never infer release from a route alone.
    async fn lock_drain_lifecycle(
        &self,
        txn: &DatabaseTransaction,
        publication: &str,
    ) -> Result<(Option<String>, Option<Lsn>)> {
        txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .await?;
        txn.execute_unprepared("LOCK TABLE iggy_journal_admission IN ROW EXCLUSIVE MODE NOWAIT")
            .await?;
        txn.execute_unprepared(
            "LOCK TABLE iggy_journal_checkpoint, iggy_journal_retirement IN ROW SHARE MODE NOWAIT",
        )
        .await?;
        let admission = txn
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT drain_lsn::text AS position FROM iggy_journal_admission
             WHERE singleton
               AND pg_catalog.current_setting('synchronous_commit') <> 'off'
               AND NOT pg_catalog.row_security_active('iggy_journal_admission'::regclass)
             FOR UPDATE NOWAIT",
            ))
            .await?
            .ok_or_else(missing_journal_admission)?;
        let slot = self.bound_drain_slot(txn, publication).await?;
        let route = self
            .journal
            .checkpoint_broker_route(txn, &slot)
            .await?
            .ok_or_else(|| {
                Error::Validation("Iggy journal lifecycle requires a bound route".into())
            })?;
        let generation = Self::consumer_generation(txn, &route).await?;
        let floor = match generation {
            1 => None,
            2 => {
                let floor = Self::released_successor_floor(txn, &route).await?;
                if parse_journal_position(&slot.confirmed_lsn)? < floor {
                    return Err(Error::Validation(
                        "Iggy successor slot is behind its released floor".into(),
                    ));
                }
                Some(floor)
            }
            _ => {
                return Err(Error::Validation(
                    "Unsupported Iggy journal lifecycle generation".into(),
                ));
            }
        };
        let position: Option<String> = admission.try_get("", "position")?;
        if let Some(position) = &position {
            require_lifecycle_drain_after_floor(parse_journal_position(position)?, floor)?;
        }
        Ok((position, floor))
    }

    async fn bound_drain_slot(
        &self,
        db: &impl ConnectionTrait,
        publication: &str,
    ) -> Result<JournalSlot> {
        validate_replication_identifier(publication)?;
        let slot = self.journal.read_slot(db, publication).await?;
        if self
            .journal
            .checkpoint_broker_route(db, &slot)
            .await?
            .is_none()
        {
            return Err(Error::Validation(
                "Iggy journal drain requires an admitted broker route".into(),
            ));
        }
        Ok(slot)
    }
}

fn verify_settlement_inventory(boundaries: &[IggyCutoverBoundary], route: &str) -> Result<()> {
    let topics: BTreeSet<_> = rustok_events::event_schemas()
        .map(|schema| crate::producer::event_topic(schema.event_type))
        .collect();
    let mut keys = BTreeSet::new();
    for boundary in boundaries {
        if boundary.route_fingerprint() != route
            || !topics.contains(boundary.topic())
            || boundary.offsets().is_empty()
            || !keys.insert((boundary.topic(), boundary.group_name()))
        {
            return Err(Error::Validation(
                "Iggy settlement inventory is invalid or ambiguous".into(),
            ));
        }
    }
    if topics
        .iter()
        .any(|topic| !keys.contains(&(*topic, JOURNAL_MODULE_GROUP)))
    {
        return Err(Error::Validation(
            "Iggy settlement inventory lacks a required host topic".into(),
        ));
    }
    Ok(())
}

fn require_lifecycle_drain_after_floor(through: Lsn, floor: Option<Lsn>) -> Result<()> {
    if floor.is_some_and(|floor| through <= floor) {
        return Err(Error::Validation(
            "Iggy successor drain must be newer than its immutable replay floor".into(),
        ));
    }
    Ok(())
}

fn require_first_generation_retirement(generation: i64) -> Result<()> {
    if generation != 1 {
        return Err(Error::Validation(
            "Iggy successor retirement requires generation-aware owner settlement".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn successor_lifecycle_refuses_historical_drain_and_single_generation_retirement() -> Result<()> {
    let floor = parse_journal_position("0/30")?;
    assert!(
        require_lifecycle_drain_after_floor(parse_journal_position("0/20")?, Some(floor)).is_err()
    );
    assert!(require_lifecycle_drain_after_floor(floor, Some(floor)).is_err());
    assert!(
        require_lifecycle_drain_after_floor(parse_journal_position("0/31")?, Some(floor)).is_ok()
    );
    assert!(require_lifecycle_drain_after_floor(floor, None).is_ok());
    assert!(require_first_generation_retirement(1).is_ok());
    assert!(require_first_generation_retirement(2).is_err());
    Ok(())
}

fn missing_journal_admission() -> Error {
    Error::Validation("Iggy journal admission record is missing".into())
}

fn inventory_changed(topic: &str) -> Error {
    Error::Validation(format!(
        "Iggy consumer group inventory changed for topic {topic}"
    ))
}

fn parse_journal_position(position: &str) -> Result<Lsn> {
    Lsn::parse(position).map_err(|error| Error::Internal(error.to_string()))
}

/// Rebind cannot use the same-route replay window. Require the stopped slot
/// to have acknowledged the exact durable admitted position and covered the
/// closed admission marker. This is necessary but not a rebind capability.
fn require_exact_rebind_floor(
    initial: &str,
    drain: &str,
    confirmed: &str,
    admitted: &str,
) -> Result<()> {
    let initial = parse_journal_position(initial)?;
    let drain = parse_journal_position(drain)?;
    let confirmed = parse_journal_position(confirmed)?;
    let admitted = parse_journal_position(admitted)?;
    if initial > drain || drain > confirmed || confirmed != admitted {
        return Err(Error::Validation(
            "Iggy route rebind requires the exact confirmed and admitted WAL position".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
#[tokio::test]
#[ignore = "requires RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
async fn first_rebind_requires_exact_single_generation_host_history() -> Result<()> {
    use crate::migrations::EventEvidenceMigration;
    use sea_orm::Database;
    use sea_orm_migration::MigrationTrait;

    let url = std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")
        .map_err(|error| Error::Internal(error.to_string()))?;
    let db = Database::connect(url).await?;
    let txn = db.begin().await?;
    let schema = format!("iggy_rebind_host_{}", Uuid::new_v4().simple());
    txn.execute_unprepared(&format!(
        "CREATE SCHEMA {schema}; SET LOCAL search_path TO {schema}"
    ))
    .await?;
    EventEvidenceMigration.up(&SchemaManager::new(&txn)).await?;

    let route = "a".repeat(64);
    let other_route = "b".repeat(64);
    let event = Uuid::new_v4();
    let other = Uuid::new_v4();
    let add_publication = |id: Uuid| {
        format!(
            "INSERT INTO iggy_event_publications VALUES ('{id}', decode(repeat('01', 32), 'hex'))"
        )
    };
    let add_completion = |route: &str, group: &str, topic: &str, id: Uuid, offset: i64| {
        format!(
            "INSERT INTO iggy_module_completions VALUES ('{route}', '{group}', '{topic}', '{id}', 1, {offset}, decode(repeat('02', 32), 'hex'))"
        )
    };

    PostgresJournalTransport::verify_first_rebind_host_history_on(&txn, &route).await?;
    txn.execute_unprepared(&add_publication(event)).await?;
    assert!(
        PostgresJournalTransport::verify_first_rebind_host_history_on(&txn, &route)
            .await
            .is_err()
    );
    txn.execute_unprepared(&add_completion(
        &route,
        JOURNAL_MODULE_GROUP,
        "domain",
        event,
        1,
    ))
    .await?;
    PostgresJournalTransport::verify_first_rebind_host_history_on(&txn, &route).await?;

    // Each case keeps the original valid history and injects one ambiguity.
    for statements in [
        vec![add_completion(
            &other_route,
            JOURNAL_MODULE_GROUP,
            "domain",
            event,
            1,
        )],
        vec![add_completion(&route, "unknown-group", "domain", event, 1)],
        vec![add_completion(
            &route,
            JOURNAL_MODULE_GROUP,
            "domain",
            other,
            2,
        )],
        vec![add_completion(
            &route,
            JOURNAL_MODULE_GROUP,
            "system",
            event,
            2,
        )],
        vec![
            add_publication(other),
            add_completion(&route, JOURNAL_MODULE_GROUP, "domain", other, 1),
        ],
    ] {
        let probe = txn.begin().await?;
        for sql in statements {
            probe.execute_unprepared(&sql).await?;
        }
        assert!(
            PostgresJournalTransport::verify_first_rebind_host_history_on(&probe, &route)
                .await
                .is_err()
        );
        probe.rollback().await?;
        PostgresJournalTransport::verify_first_rebind_host_history_on(&txn, &route).await?;
    }
    txn.rollback().await?;
    Ok(())
}

#[cfg(test)]
#[tokio::test]
#[ignore = "requires RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
async fn two_generation_host_history_rejects_cross_route_and_missing_evidence() -> Result<()> {
    use crate::migrations::{
        EventEvidenceMigration, JournalCheckpointMigration, JournalPublicationGenerationMigration,
    };
    use sea_orm::Database;
    use sea_orm_migration::MigrationTrait;

    let url = std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")
        .map_err(|error| Error::Internal(error.to_string()))?;
    let db = Database::connect(url).await?;
    let txn = db.begin().await?;
    let schema = format!("iggy_two_generation_{}", Uuid::new_v4().simple());
    txn.execute_unprepared(&format!(
        "CREATE SCHEMA {schema}; SET LOCAL search_path TO {schema}"
    ))
    .await?;
    let manager = SchemaManager::new(&txn);
    EventEvidenceMigration.up(&manager).await?;
    JournalCheckpointMigration.up(&manager).await?;
    let legacy = Uuid::new_v4();
    txn.execute_unprepared(&format!(
        "INSERT INTO iggy_event_publications VALUES ('{legacy}', decode(repeat('01', 32), 'hex'))"
    ))
    .await?;
    JournalPublicationGenerationMigration.up(&manager).await?;
    let old_route = "a".repeat(64);
    let route = "b".repeat(64);
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let extra = Uuid::new_v4();
    let publication = |id: Uuid, generation: i64, route: &str, topic: &str| {
        format!(
        "INSERT INTO iggy_event_publications (event_id, publication_hash, journal_generation, journal_route, journal_topic)
         VALUES ('{id}', decode(repeat('01', 32), 'hex'), {generation}, '{route}', '{topic}')"
    )
    };
    let completion = |id: Uuid, route: &str, group: &str, topic: &str, offset: i64| {
        format!(
            "INSERT INTO iggy_module_completions VALUES ('{route}', '{group}', '{topic}', '{id}', 1, {offset}, decode(repeat('02', 32), 'hex'))"
        )
    };
    txn.execute_unprepared(&format!(
        "INSERT INTO iggy_journal_checkpoint (slot_name, system_id, database_oid, publication_oid, broker_route, initial_lsn, admitted_lsn)
         VALUES ('fixture', 'system', 1, 1, '{old_route}', '0/10', '0/30')"
    )).await?;
    txn.execute_unprepared(&publication(first, 1, &old_route, "domain"))
        .await?;
    txn.execute_unprepared(&completion(
        legacy,
        &old_route,
        JOURNAL_MODULE_GROUP,
        "domain",
        0,
    ))
    .await?;
    txn.execute_unprepared(&completion(
        first,
        &old_route,
        JOURNAL_MODULE_GROUP,
        "domain",
        1,
    ))
    .await?;

    // Ledger fixture: the actual route change is tested by the closed
    // handover/release suite. Here only the generation scope trigger is
    // installed, so we can model historical and successor publications.
    txn.execute_unprepared(&format!(
        "UPDATE iggy_journal_checkpoint SET generation = 2, broker_route = '{route}' WHERE singleton"
    )).await?;
    txn.execute_unprepared(&publication(second, 2, &route, "domain"))
        .await?;
    assert!(
        PostgresJournalTransport::verify_two_generation_host_history_on(&txn, &old_route, &route)
            .await
            .is_err()
    );
    // Same coordinate on a different physical route is legal.
    txn.execute_unprepared(&completion(
        second,
        &route,
        JOURNAL_MODULE_GROUP,
        "domain",
        1,
    ))
    .await?;
    PostgresJournalTransport::verify_two_generation_host_history_on(&txn, &old_route, &route)
        .await?;

    for statements in [
        vec![completion(
            legacy,
            &route,
            JOURNAL_MODULE_GROUP,
            "domain",
            0,
        )],
        vec![completion(first, &route, JOURNAL_MODULE_GROUP, "domain", 2)],
        vec![completion(
            second,
            &route,
            JOURNAL_MODULE_GROUP,
            "system",
            1,
        )],
        vec![completion(second, &route, "other-group", "domain", 1)],
        vec![completion(extra, &route, JOURNAL_MODULE_GROUP, "domain", 2)],
        vec![publication(extra, 2, &route, "domain")],
        vec![
            publication(extra, 2, &route, "domain"),
            completion(extra, &old_route, JOURNAL_MODULE_GROUP, "domain", 2),
        ],
        vec![
            publication(extra, 2, &route, "domain"),
            completion(extra, &route, JOURNAL_MODULE_GROUP, "system", 2),
        ],
        vec![
            publication(extra, 2, &route, "domain"),
            completion(extra, &route, JOURNAL_MODULE_GROUP, "domain", 1),
        ],
    ] {
        let probe = txn.begin().await?;
        for sql in statements {
            probe.execute_unprepared(&sql).await?;
        }
        assert!(
            PostgresJournalTransport::verify_two_generation_host_history_on(
                &probe, &old_route, &route
            )
            .await
            .is_err()
        );
        probe.rollback().await?;
        PostgresJournalTransport::verify_two_generation_host_history_on(&txn, &old_route, &route)
            .await?;
    }
    txn.rollback().await?;
    Ok(())
}

fn initial_subscription_groups(
    required: &BTreeMap<String, Vec<String>>,
) -> Result<BTreeMap<String, Vec<String>>> {
    let mut complete: BTreeMap<_, _> = rustok_events::event_schemas()
        .map(|schema| {
            (
                crate::producer::event_topic(schema.event_type).to_owned(),
                vec![JOURNAL_MODULE_GROUP.to_owned()],
            )
        })
        .collect();
    for (topic, groups) in required {
        let names = complete
            .get_mut(topic)
            .ok_or_else(|| Error::Validation("Unknown initial Iggy group topic".into()))?;
        if groups.is_empty() {
            return Err(Error::Validation(
                "Empty initial Iggy group declaration".into(),
            ));
        }
        for group in groups {
            if group.trim().is_empty() || group.trim() != group || names.contains(group) {
                return Err(Error::Validation(
                    "Invalid or duplicate initial Iggy group declaration".into(),
                ));
            }
            names.push(group.clone());
        }
        names.sort();
    }
    Ok(complete)
}

fn require_exact_initial_subscription_groups(
    required: &BTreeMap<String, Vec<String>>,
    boundaries: &[IggyCutoverBoundary],
) -> Result<()> {
    let mut declared = BTreeSet::new();
    for (topic, groups) in required {
        if groups.is_empty() {
            return Err(Error::Validation(
                "Empty initial Iggy group declaration".into(),
            ));
        }
        for group in groups {
            if group.is_empty()
                || group == JOURNAL_MODULE_GROUP
                || !declared.insert((topic.as_str(), group.as_str()))
            {
                return Err(Error::Validation(
                    "Invalid or duplicate initial Iggy group declaration".into(),
                ));
            }
        }
    }
    let observed: BTreeSet<_> = boundaries
        .iter()
        .filter(|boundary| boundary.group_name() != JOURNAL_MODULE_GROUP)
        .map(|boundary| (boundary.topic(), boundary.group_name()))
        .collect();
    if declared != observed {
        return Err(Error::Validation(
            "Initial Iggy inventory must exactly match declared groups".into(),
        ));
    }
    Ok(())
}

fn validate_fresh_subscription_inventory(
    route: &str,
    boundaries: &[IggyCutoverBoundary],
) -> Result<()> {
    let topics: BTreeSet<_> = rustok_events::event_schemas()
        .map(|schema| crate::producer::event_topic(schema.event_type))
        .collect();
    let mut groups = BTreeSet::new();
    for boundary in boundaries {
        if boundary.route_fingerprint() != route
            || !topics.contains(boundary.topic())
            || boundary.group_name().is_empty()
            || boundary.offsets().is_empty()
            || boundary.offsets().values().any(Option::is_some)
            || !groups.insert((boundary.topic(), boundary.group_name()))
        {
            return Err(Error::Validation(
                "Invalid fresh Iggy subscription boundary".into(),
            ));
        }
    }
    if topics
        .iter()
        .any(|topic| !groups.contains(&(*topic, JOURNAL_MODULE_GROUP)))
    {
        return Err(Error::Validation(
            "Fresh Iggy inventory lacks a mandatory host group".into(),
        ));
    }
    Ok(())
}

/// A removed or disabled owner does not erase previously admitted group
/// identities. Only durable first-generation inventory may supply historical
/// declarations; the later exact incarnation check still applies.
fn retirement_required_groups(
    configured: &BTreeMap<String, Vec<String>>,
    saved: Option<&[IggyCutoverBoundary]>,
) -> BTreeMap<String, Vec<String>> {
    let mut groups: BTreeMap<String, BTreeSet<String>> = configured
        .iter()
        .map(|(topic, groups)| (topic.clone(), groups.iter().cloned().collect()))
        .collect();
    for boundary in saved.into_iter().flatten() {
        if boundary.group_name() != JOURNAL_MODULE_GROUP {
            groups
                .entry(boundary.topic().to_owned())
                .or_default()
                .insert(boundary.group_name().to_owned());
        }
    }
    groups
        .into_iter()
        .map(|(topic, groups)| (topic, groups.into_iter().collect()))
        .collect()
}

fn require_matching_subscription_inventory(
    saved: &[IggyCutoverBoundary],
    current: &[IggyCutoverBoundary],
) -> Result<()> {
    if saved.len() != current.len()
        || saved.iter().any(|expected| {
            current
                .iter()
                .filter(|actual| {
                    expected.same_incarnation(actual)
                        && expected.offsets().iter().all(|(partition, floor)| {
                            floor.is_none_or(|floor| {
                                actual
                                    .offsets()
                                    .get(partition)
                                    .copied()
                                    .flatten()
                                    .is_some_and(|tail| tail >= floor)
                            })
                        })
                })
                .count()
                != 1
        })
    {
        return Err(Error::Validation(
            "Iggy first subscription inventory changed".into(),
        ));
    }
    Ok(())
}

fn select_pristine_consumer_boundary(
    boundaries: Vec<IggyCutoverBoundary>,
    route: &str,
    group: &str,
    topic: &str,
) -> Result<IggyCutoverBoundary> {
    let boundary = select_admitted_consumer_boundary(boundaries, route, group, topic)?;
    if boundary.offsets().values().any(Option::is_some) {
        return Err(Error::Validation(
            "Iggy released consumer boundary is not pristine".into(),
        ));
    }
    Ok(boundary)
}

fn select_admitted_consumer_boundary(
    boundaries: Vec<IggyCutoverBoundary>,
    route: &str,
    group: &str,
    topic: &str,
) -> Result<IggyCutoverBoundary> {
    let mut matching = boundaries.into_iter().filter(|b| {
        b.route_fingerprint() == route && b.topic() == topic && b.group_name() == group
    });
    let boundary = matching.next().ok_or_else(|| {
        Error::Validation("Iggy consumer is outside the admitted group inventory".into())
    })?;
    if matching.next().is_some() || boundary.offsets().is_empty() {
        return Err(Error::Validation(
            "Iggy admitted consumer boundary is ambiguous or empty".into(),
        ));
    }
    Ok(boundary)
}

#[cfg(test)]
#[test]
fn released_consumer_inventory_requires_exact_pristine_boundary() -> Result<()> {
    let route = "a".repeat(64);
    let fixture = |group_id: u32, offsets: serde_json::Value| -> Result<IggyCutoverBoundary> {
        Ok(serde_json::from_value(serde_json::json!({
            "route": route,
            "group": {
                "stream": "rustok", "topic": "domain", "group": JOURNAL_MODULE_GROUP,
                "group_id": group_id,
                "incarnation": {"id": 1, "created_at": 1, "partitions": [[1, 1]], "policy_fingerprint": "fixture"},
                "offsets": offsets, "partition_incarnations": {"1": 1}
            }
        }))?)
    };
    let valid = fixture(7, serde_json::json!({"1": null}))?;
    let selected = select_pristine_consumer_boundary(
        vec![valid.clone()],
        &route,
        JOURNAL_MODULE_GROUP,
        "domain",
    )?;
    assert_eq!(selected.group_id(), 7);
    let progressed = fixture(7, serde_json::json!({"1": 42}))?;
    assert_eq!(
        select_admitted_consumer_boundary(
            vec![progressed.clone()],
            &route,
            JOURNAL_MODULE_GROUP,
            "domain",
        )?
        .offsets()
        .get(&1),
        Some(&Some(42))
    );
    assert!(
        require_matching_subscription_inventory(
            std::slice::from_ref(&progressed),
            std::slice::from_ref(&valid),
        )
        .is_err()
    );
    assert!(
        require_matching_subscription_inventory(
            std::slice::from_ref(&progressed),
            &[fixture(7, serde_json::json!({"1": 41}))?],
        )
        .is_err()
    );
    assert!(
        require_matching_subscription_inventory(
            std::slice::from_ref(&progressed),
            &[fixture(7, serde_json::json!({"1": 43}))?],
        )
        .is_ok()
    );
    assert!(
        require_matching_subscription_inventory(
            std::slice::from_ref(&valid),
            std::slice::from_ref(&progressed),
        )
        .is_ok()
    );
    assert!(
        require_matching_subscription_inventory(
            std::slice::from_ref(&valid),
            &[fixture(8, serde_json::json!({"1": 42}))?],
        )
        .is_err()
    );
    assert!(
        require_matching_subscription_inventory(
            std::slice::from_ref(&valid),
            &[progressed.clone(), progressed],
        )
        .is_err()
    );
    assert!(validate_fresh_subscription_inventory(&route, std::slice::from_ref(&valid)).is_err());

    assert!(
        select_pristine_consumer_boundary(vec![valid.clone()], &route, "other-group", "domain")
            .is_err()
    );
    assert!(
        select_pristine_consumer_boundary(
            vec![valid.clone()],
            &route,
            JOURNAL_MODULE_GROUP,
            "system"
        )
        .is_err()
    );
    assert!(
        select_pristine_consumer_boundary(
            vec![valid.clone()],
            &"b".repeat(64),
            JOURNAL_MODULE_GROUP,
            "domain"
        )
        .is_err()
    );
    assert!(
        select_pristine_consumer_boundary(
            vec![valid, fixture(8, serde_json::json!({"1": null}))?],
            &route,
            JOURNAL_MODULE_GROUP,
            "domain",
        )
        .is_err()
    );
    for offsets in [serde_json::json!({}), serde_json::json!({"1": 0})] {
        assert!(
            select_pristine_consumer_boundary(
                vec![fixture(7, offsets)?],
                &route,
                JOURNAL_MODULE_GROUP,
                "domain",
            )
            .is_err()
        );
    }
    Ok(())
}

#[cfg(test)]
fn fresh_inventory_fixture(route: &str) -> Result<Vec<IggyCutoverBoundary>> {
    let topics: BTreeSet<_> = rustok_events::event_schemas()
        .map(|schema| crate::producer::event_topic(schema.event_type))
        .collect();
    topics
        .into_iter()
        .enumerate()
        .map(|(index, topic)| {
            Ok(serde_json::from_value(serde_json::json!({
                "route": route,
                "group": {
                    "stream": "rustok", "topic": topic, "group": JOURNAL_MODULE_GROUP,
                    "group_id": 7, "incarnation": {
                        "id": index + 1, "created_at": 1, "partitions": [[0, 1]],
                        "policy_fingerprint": "fixture"
                    },
                    "offsets": {"1": null}, "partition_incarnations": {"0": 1}
                }
            }))?)
        })
        .collect()
}

#[cfg(test)]
#[test]
fn first_subscription_inventory_requires_all_unique_pristine_host_groups() -> Result<()> {
    let route = "a".repeat(64);
    let inventory = fresh_inventory_fixture(&route)?;
    validate_fresh_subscription_inventory(&route, &inventory)?;
    require_exact_initial_subscription_groups(&BTreeMap::new(), &inventory)?;
    let undeclared = BTreeMap::from([("domain".to_owned(), vec!["owner".to_owned()])]);
    assert!(require_exact_initial_subscription_groups(&undeclared, &inventory).is_err());
    let host_claim = BTreeMap::from([("domain".to_owned(), vec![JOURNAL_MODULE_GROUP.to_owned()])]);
    assert!(require_exact_initial_subscription_groups(&host_claim, &inventory).is_err());
    assert!(validate_fresh_subscription_inventory(&"b".repeat(64), &inventory).is_err());
    let mut duplicate = inventory.clone();
    duplicate.push(inventory[0].clone());
    assert!(validate_fresh_subscription_inventory(&route, &duplicate).is_err());
    let mut missing = inventory;
    missing.pop();
    assert!(validate_fresh_subscription_inventory(&route, &missing).is_err());
    Ok(())
}

#[cfg(test)]
#[test]
fn historical_retirement_keeps_removed_group_and_still_requires_exact_incarnation() -> Result<()> {
    let route = "a".repeat(64);
    let mut inventory = fresh_inventory_fixture(&route)?;
    let mut extra = serde_json::to_value(&inventory[0])?;
    extra["group"]["group"] = serde_json::json!("retired-owner");
    extra["group"]["group_id"] = serde_json::json!(42);
    let extra: IggyCutoverBoundary = serde_json::from_value(extra)?;
    let topic = extra.topic().to_owned();
    inventory.push(extra);
    validate_fresh_subscription_inventory(&route, &inventory)?;
    let configured: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let merged = retirement_required_groups(&configured, Some(&inventory));
    assert_eq!(merged[&topic], vec!["retired-owner"]);
    assert!(retirement_required_groups(&configured, None).is_empty());
    assert!(
        require_matching_subscription_inventory(&inventory, &inventory[..inventory.len() - 1])
            .is_err()
    );
    assert!(require_matching_subscription_inventory(&inventory, &inventory).is_ok());
    Ok(())
}

#[cfg(test)]
#[tokio::test]
#[ignore = "requires RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
async fn first_subscription_inventory_is_immutable_and_route_scoped() -> Result<()> {
    use crate::migrations::{
        EventEvidenceMigration, JournalFirstSubscriptionInventoryMigration,
        JournalSubscriptionAdmissionKindMigration,
    };
    use sea_orm::Database;
    use sea_orm_migration::MigrationTrait;

    let url = std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")
        .map_err(|error| Error::Internal(error.to_string()))?;
    let db = Database::connect(url).await?;
    let txn = db.begin().await?;
    let schema = format!("iggy_first_subscription_{}", Uuid::new_v4().simple());
    txn.execute_unprepared(&format!(
        "CREATE SCHEMA {schema}; SET LOCAL search_path TO {schema}"
    ))
    .await?;
    let manager = SchemaManager::new(&txn);
    EventEvidenceMigration.up(&manager).await?;
    JournalFirstSubscriptionInventoryMigration
        .up(&manager)
        .await?;
    JournalSubscriptionAdmissionKindMigration
        .up(&manager)
        .await?;
    let route = "a".repeat(64);
    assert!(
        PostgresJournalTransport::first_subscription_inventory(&txn, &route)
            .await?
            .is_none()
    );
    let boundaries = fresh_inventory_fixture(&route)?;
    // Historical enrollment must retain a nonzero floor; pristine
    // enrollment must refuse the very same non-pristine record.
    let mut historical = serde_json::to_value(&boundaries)?;
    historical[0]["group"]["offsets"]["1"] = serde_json::json!(42);
    let expected_historical: Vec<IggyCutoverBoundary> = serde_json::from_value(historical.clone())?;
    for kind in ["historical", "fresh"] {
        let probe = txn.begin().await?;
        probe.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO iggy_journal_first_subscription_inventory (route, operator_id, boundaries, admission_kind)
             VALUES ($1, $2, $3::jsonb, $4)",
            [route.as_str().into(), Uuid::new_v4().into(), historical.clone().into(), kind.into()],
        )).await?;
        let result = PostgresJournalTransport::first_subscription_inventory(&probe, &route).await;
        if kind == "historical" {
            assert_eq!(result?, Some(expected_historical.clone()));
        } else {
            assert!(result.is_err());
        }
        probe.rollback().await?;
    }
    txn.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO iggy_journal_first_subscription_inventory (route, operator_id, boundaries) VALUES ($1, $2, $3::jsonb)",
        [route.as_str().into(), Uuid::new_v4().into(), serde_json::to_value(&boundaries)?.into()],
    )).await?;
    assert_eq!(
        PostgresJournalTransport::first_subscription_inventory(&txn, &route).await?,
        Some(boundaries)
    );
    assert!(
        PostgresJournalTransport::first_subscription_inventory(&txn, &"b".repeat(64))
            .await
            .is_err()
    );
    for statement in [
        "UPDATE iggy_journal_first_subscription_inventory SET route = repeat('b', 64)",
        "DELETE FROM iggy_journal_first_subscription_inventory",
        "TRUNCATE iggy_journal_first_subscription_inventory",
        "INSERT INTO iggy_journal_first_subscription_inventory (route, operator_id, boundaries)
            SELECT route, operator_id, boundaries FROM iggy_journal_first_subscription_inventory",
    ] {
        let probe = txn.begin().await?;
        assert!(probe.execute_unprepared(statement).await.is_err());
        probe.rollback().await?;
    }
    txn.rollback().await?;
    Ok(())
}

/// An event transaction from at or below a generation's initial boundary
/// must never be emitted on that generation's broker route.
fn require_publisher_transaction_after_floor(position: Lsn, floor: Lsn) -> Result<()> {
    if position <= floor {
        return Err(Error::Validation(
            "Iggy publisher transaction is at or below its generation replay floor".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn publisher_rejects_transactions_at_or_below_generation_floor() -> Result<()> {
    let floor = parse_journal_position("0/30")?;
    assert!(
        require_publisher_transaction_after_floor(parse_journal_position("0/20")?, floor).is_err()
    );
    assert!(require_publisher_transaction_after_floor(floor, floor).is_err());
    assert!(
        require_publisher_transaction_after_floor(parse_journal_position("0/31")?, floor).is_ok()
    );
    Ok(())
}

#[cfg(test)]
#[test]
fn rebind_floor_rejects_same_route_replay_window_and_invalid_order() {
    assert!(require_exact_rebind_floor("0/10", "0/20", "0/30", "0/30").is_ok());
    assert!(require_exact_rebind_floor("0/10", "0/20", "0/20", "0/30").is_err());
    assert!(require_exact_rebind_floor("0/10", "0/30", "0/20", "0/20").is_err());
    assert!(require_exact_rebind_floor("0/30", "0/20", "0/30", "0/30").is_err());
    assert!(require_exact_rebind_floor("0/10", "0/20", "0/40", "0/30").is_err());
    assert!(require_exact_rebind_floor("invalid", "0/20", "0/30", "0/30").is_err());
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

/// Semantic publication identity shared by the journal writer and host
/// consumer. This is intentionally not the raw broker payload digest.
pub fn publication_hash(envelope: &ContractEventEnvelope) -> Result<Vec<u8>> {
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
    generation: i64,
    replay_floor: Lsn,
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
                    // Before any broker side effect, prove the live publisher
                    // scope and the original committed publication. Keep the
                    // checkpoint relation fence until the broker send finishes.
                    let final_lsn = self.transaction.ok_or_else(invalid_transaction)?;
                    require_publisher_transaction_after_floor(final_lsn, self.replay_floor)?;
                    let txn = self.db.begin().await?;
                    txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
                        .await?;
                    txn.execute_unprepared(
                        "LOCK TABLE iggy_journal_checkpoint IN ROW EXCLUSIVE MODE NOWAIT",
                    )
                    .await?;
                    self.verify_publication_on(&txn, &envelope).await?;
                    // The broker transport independently verifies the admitted
                    // topic and its durability immediately before each send.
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
                    txn.commit().await?;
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

    /// The generation and active slot must match before publishing, not
    /// merely when acknowledging WAL. Same-route legacy reservations retain
    /// their exact semantic identity only for generation 1.
    async fn verify_publication_on(
        &self,
        txn: &DatabaseTransaction,
        envelope: &ContractEventEnvelope,
    ) -> Result<()> {
        let row = txn.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT 1 FROM iggy_journal_checkpoint c
             JOIN pg_catalog.pg_replication_slots s
               ON s.slot_name = c.slot_name AND s.datoid = c.database_oid
             JOIN iggy_event_publications p ON p.event_id = $5
             WHERE c.singleton AND c.generation = $3 AND c.broker_route = $4
               AND s.slot_name::text = $1 AND s.active_pid = $2
               AND s.wal_status IN ('reserved', 'extended')
               AND s.confirmed_flush_lsn BETWEEN c.initial_lsn AND c.admitted_lsn
               AND s.confirmed_flush_lsn >= $8::text::pg_lsn
               AND NOT EXISTS (SELECT 1 FROM iggy_journal_retirement)
               AND NOT pg_catalog.row_security_active('iggy_journal_retirement'::regclass)
               AND p.publication_hash = $6
               AND ((p.journal_generation = $3 AND p.journal_route = $4 AND p.journal_topic = $7)
                 OR ($3 = 1 AND p.journal_generation IS NULL AND p.journal_route IS NULL AND p.journal_topic IS NULL))
               AND NOT pg_catalog.row_security_active('iggy_event_publications'::regclass)
               AND NOT pg_catalog.row_security_active('iggy_journal_checkpoint'::regclass)",
            [
                self.slot.as_str().into(), self.slot_pid.into(), self.generation.into(),
                self.broker.admitted_route_fingerprint().into(), envelope.id().into(),
                publication_hash(envelope)?.into(),
                crate::producer::event_topic(envelope.event_type()).into(),
                self.replay_floor.to_pg_string().into(),
            ],
        )).await?;
        if row.is_none() {
            return Err(Error::Validation(
                "Iggy publisher event has no matching publication in its active slot generation"
                    .into(),
            ));
        }
        Ok(())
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
                   AND checkpoint.broker_route = $4 AND checkpoint.generation = $5
                   AND NOT EXISTS (SELECT 1 FROM iggy_journal_retirement)
                   AND NOT pg_catalog.row_security_active('iggy_journal_retirement'::regclass)
                   AND slot.confirmed_flush_lsn >= $6::text::pg_lsn
                   AND slot.wal_status IN ('reserved', 'extended')
                   AND slot.confirmed_flush_lsn BETWEEN checkpoint.initial_lsn AND checkpoint.admitted_lsn
                   AND pg_catalog.current_setting('synchronous_commit') <> 'off'",
                [
                    self.slot.as_str().into(),
                    self.slot_pid.into(),
                    HEARTBEAT_PREFIX.into(),
                    self.broker.admitted_route_fingerprint().into(),
                    self.generation.into(), self.replay_floor.to_pg_string().into(),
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
        require_publisher_transaction_after_floor(lsn, self.replay_floor)?;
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
                   AND checkpoint.broker_route = $4 AND checkpoint.generation = $5
                   AND NOT EXISTS (SELECT 1 FROM iggy_journal_retirement)
                   AND NOT pg_catalog.row_security_active('iggy_journal_retirement'::regclass)
                   AND slot.confirmed_flush_lsn >= $6::text::pg_lsn
                   AND pg_catalog.current_setting('synchronous_commit') <> 'off'",
                [
                    self.slot.as_str().into(), self.slot_pid.into(), lsn.to_pg_string().into(),
                    self.broker.admitted_route_fingerprint().into(),
                    self.generation.into(), self.replay_floor.to_pg_string().into(),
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
