//! Native publisher selection for a process sharing the Events database.
//! The Events module remains the deployment/profile authority.

#![cfg(any(feature = "outbox-publisher", feature = "iggy-publisher"))]

use std::sync::Arc;

use rustok_core::{
    Error, Result,
    events::{
        EventEnvelope, EventTransport, ReliabilityLevel, TransactionalEventBus,
        TransactionalEventWriter,
    },
};
#[cfg(feature = "iggy-publisher")]
use rustok_iggy::postgres_journal::{PostgresEventJournal, PostgresJournalTransport};
#[cfg(feature = "outbox-publisher")]
use rustok_outbox_storage::{OutboxTransport, SysEvents};
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction};
#[cfg(feature = "outbox-publisher")]
use sea_orm::{EntityTrait, QuerySelect};
use sea_orm_migration::connection::IntoSchemaManagerConnection;

enum DatabasePublisher {
    #[cfg(feature = "outbox-publisher")]
    Outbox,
    #[cfg(feature = "iggy-publisher")]
    Iggy(PostgresEventJournal),
}

impl DatabasePublisher {
    async fn resolve<'db, C>(db: &'db C) -> Result<Self>
    where
        C: ConnectionTrait,
        &'db C: IntoSchemaManagerConnection<'db>,
    {
        #[cfg(feature = "iggy-publisher")]
        if let Some(journal) = PostgresEventJournal::from_bound_checkpoint(db).await? {
            return Ok(Self::Iggy(journal));
        }

        #[cfg(all(feature = "outbox-publisher", not(feature = "iggy-publisher")))]
        reject_unretired_iggy_checkpoint(db).await?;

        #[cfg(feature = "outbox-publisher")]
        {
            Ok(Self::Outbox)
        }

        #[cfg(not(feature = "outbox-publisher"))]
        Err(Error::Validation(
            "Events requires an admitted Iggy journal; this build does not include Outbox".into(),
        ))
    }
}

/// An Outbox-only build must not overwrite the database's delivery choice.
/// Even an initialized but not yet bound checkpoint fences Outbox until the
/// cutover is completed or the journal is retired.
#[cfg(all(feature = "outbox-publisher", not(feature = "iggy-publisher")))]
async fn reject_unretired_iggy_checkpoint<'db, C>(db: &'db C) -> Result<()>
where
    C: ConnectionTrait,
    &'db C: IntoSchemaManagerConnection<'db>,
{
    use sea_orm::{DbBackend, Statement};
    use sea_orm_migration::SchemaManager;

    if db.get_database_backend() != DbBackend::Postgres {
        return Ok(());
    }

    let schema = SchemaManager::new(db);
    if schema.has_table("iggy_journal_retirement").await? {
        let row = db.query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT NOT pg_catalog.row_security_active('iggy_journal_retirement'::regclass) AS visible,
                    EXISTS (SELECT 1 FROM iggy_journal_retirement WHERE singleton) AS retired",
        )).await?.ok_or_else(|| Error::Validation("Iggy retirement visibility unavailable".into()))?;
        if !row.try_get::<bool>("", "visible")? {
            return Err(Error::Validation(
                "Iggy retirement requires complete visibility".into(),
            ));
        }
        if row.try_get::<bool>("", "retired")? {
            return Ok(());
        }
    }
    if schema.has_table("iggy_journal_checkpoint").await? {
        let row = db.query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT NOT pg_catalog.row_security_active('iggy_journal_checkpoint'::regclass) AS visible,
                    EXISTS (SELECT 1 FROM iggy_journal_checkpoint WHERE singleton) AS initialized",
        )).await?.ok_or_else(|| Error::Validation("Iggy checkpoint visibility unavailable".into()))?;
        if !row.try_get::<bool>("", "visible")? || row.try_get::<bool>("", "initialized")? {
            return Err(Error::Validation(
                "Events has an initialized or incompletely visible Iggy journal; this build does not include Iggy".into(),
            ));
        }
    }
    Ok(())
}

/// Resolves the transactional writer for a process sharing the Events database.
/// A bound journal is authoritative for Iggy. An incomplete or invalid binding
/// fails closed. Outbox also covers the pinned publisher during a legacy drain.
pub async fn database_publisher(
    db: &DatabaseConnection,
) -> Result<(ReliabilityLevel, TransactionalEventBus)> {
    let transport = database_transport(db).await?;
    let delivery = transport.reliability_level();
    #[cfg(feature = "outbox-publisher")]
    if delivery == ReliabilityLevel::Outbox {
        SysEvents::find().limit(0).all(db).await.map_err(|error| {
            Error::Internal(format!("Events Outbox schema is unavailable: {error}"))
        })?;
    }
    Ok((delivery, TransactionalEventBus::new_strict(transport)))
}

/// Selects the shared database transport without starting delivery workers.
pub async fn database_transport(db: &DatabaseConnection) -> Result<Arc<dyn EventTransport>> {
    match DatabasePublisher::resolve(db).await? {
        #[cfg(feature = "outbox-publisher")]
        DatabasePublisher::Outbox => Ok(Arc::new(OutboxTransport::new(db.clone()))),
        #[cfg(feature = "iggy-publisher")]
        DatabasePublisher::Iggy(journal) => Ok(Arc::new(PostgresJournalTransport::new(
            db.clone(),
            journal,
        )?)),
    }
}

/// Resolves delivery inside an already opened owner transaction when composition
/// could not supply the host's publisher. It never opens a second DB connection.
pub struct DatabaseEventWriter {
    #[cfg(feature = "outbox-publisher")]
    outbox: OutboxTransport,
}

impl DatabaseEventWriter {
    pub fn new(db: DatabaseConnection) -> Self {
        #[cfg(not(feature = "outbox-publisher"))]
        drop(db);
        Self {
            #[cfg(feature = "outbox-publisher")]
            outbox: OutboxTransport::new(db),
        }
    }
}

#[async_trait::async_trait]
impl TransactionalEventWriter for DatabaseEventWriter {
    async fn write_event(&self, txn: &DatabaseTransaction, event: EventEnvelope) -> Result<()> {
        match DatabasePublisher::resolve(txn).await? {
            #[cfg(feature = "outbox-publisher")]
            DatabasePublisher::Outbox => self.outbox.write_event(txn, event).await,
            #[cfg(feature = "iggy-publisher")]
            DatabasePublisher::Iggy(journal) => journal.write_event(txn, event).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::Database;

    #[cfg(feature = "outbox-publisher")]
    #[tokio::test]
    async fn native_writer_preserves_owner_transaction_commit_and_rollback() {
        use rustok_core::{events::DomainEvent, generate_id};
        use rustok_outbox_storage::SysEventsMigration;
        use sea_orm::{ConnectOptions, TransactionTrait};
        use sea_orm_migration::{MigrationTrait, SchemaManager};

        let mut options = ConnectOptions::new("sqlite::memory:");
        options.max_connections(1).min_connections(1);
        let db = Database::connect(options).await.unwrap();
        assert!(
            database_publisher(&db).await.is_err(),
            "missing durable Outbox must fail closed"
        );
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        let (profile, publisher) = database_publisher(&db).await.unwrap();
        assert_eq!(profile, ReliabilityLevel::Outbox);
        assert_eq!(publisher.reliability_level(), Some(profile));
        let writer = DatabaseEventWriter::new(db.clone());
        let tenant_id = generate_id();
        let event = EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
        let event_id = event.id;
        let tx = db.begin().await.unwrap();
        writer.write_event(&tx, event).await.unwrap();
        tx.rollback().await.unwrap();
        assert!(
            SysEvents::find_by_id(event_id)
                .one(&db)
                .await
                .unwrap()
                .is_none()
        );
        let event = EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
        let event_id = event.id;
        let tx = db.begin().await.unwrap();
        writer.write_event(&tx, event).await.unwrap();
        tx.commit().await.unwrap();
        assert!(
            SysEvents::find_by_id(event_id)
                .one(&db)
                .await
                .unwrap()
                .is_some()
        );
    }

    #[tokio::test]
    async fn native_selection_never_falls_back_to_an_uncompiled_publisher() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let result = database_transport(&db).await;
        #[cfg(feature = "outbox-publisher")]
        assert_eq!(
            result.unwrap().reliability_level(),
            ReliabilityLevel::Outbox
        );
        #[cfg(not(feature = "outbox-publisher"))]
        assert!(
            result
                .err()
                .unwrap()
                .to_string()
                .contains("requires an admitted Iggy journal")
        );
    }
}
