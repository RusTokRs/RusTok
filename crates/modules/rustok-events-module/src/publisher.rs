use std::sync::Arc;

use rustok_core::{
    Error, Result,
    events::{
        EventEnvelope, EventTransport, ReliabilityLevel, TransactionalEventBus,
        TransactionalEventWriter,
    },
};
use rustok_iggy::postgres_journal::{PostgresEventJournal, PostgresJournalTransport};
use rustok_outbox_storage::{OutboxTransport, SysEvents};
use rustok_runtime::{HostRuntimeContext, db_clone};
use sea_orm::{DatabaseConnection, DatabaseTransaction, EntityTrait, QuerySelect};

/// Resolves the transactional writer for a process sharing the Events database.
/// A bound journal is authoritative for Iggy. An incomplete or invalid binding
/// fails closed. Outbox also covers the pinned publisher during a legacy drain.
pub async fn database_publisher(
    db: &DatabaseConnection,
) -> Result<(ReliabilityLevel, TransactionalEventBus)> {
    let transport = database_transport(db).await?;
    let delivery = transport.reliability_level();
    if delivery == ReliabilityLevel::Outbox {
        SysEvents::find().limit(0).all(db).await.map_err(|error| {
            Error::Internal(format!("Events Outbox schema is unavailable: {error}"))
        })?;
    }
    Ok((delivery, TransactionalEventBus::new(transport)))
}

/// Selects the shared database transport without starting delivery workers.
pub async fn database_transport(db: &DatabaseConnection) -> Result<Arc<dyn EventTransport>> {
    if let Some(journal) = PostgresJournalTransport::from_bound_checkpoint(db.clone()).await? {
        return Ok(Arc::new(journal));
    }
    Ok(Arc::new(OutboxTransport::new(db.clone())))
}

/// Uses the publisher already selected by a composed host when available.
pub async fn runtime_publisher(host: &HostRuntimeContext) -> Result<TransactionalEventBus> {
    if let Some(events) = host.shared_get::<TransactionalEventBus>() {
        return Ok(events);
    }
    database_publisher(&db_clone(host))
        .await
        .map(|(_, events)| events)
}

/// Resolves delivery inside an already opened owner transaction when composition
/// could not supply the host's publisher. It never opens a second DB connection.
pub struct DatabaseEventWriter {
    outbox: OutboxTransport,
}

impl DatabaseEventWriter {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            outbox: OutboxTransport::new(db),
        }
    }
}

#[async_trait::async_trait]
impl TransactionalEventWriter for DatabaseEventWriter {
    async fn write_event(&self, txn: &DatabaseTransaction, event: EventEnvelope) -> Result<()> {
        match PostgresEventJournal::from_bound_checkpoint(txn).await? {
            Some(journal) => journal.write_event(txn, event).await,
            None => self.outbox.write_event(txn, event).await,
        }
    }
}
