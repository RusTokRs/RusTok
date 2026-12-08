use rustok_core::events::{EventTransport, ReliabilityLevel};
use sea_orm::{DatabaseConnection, DbErr};

pub use rustok_outbox_storage::{OutboxQueueCounts, OutboxQueueSnapshot, TenantOutboxCounters};

/// Read side for the durable Outbox queue, exposed by Events only when
/// Outbox is the admitted publisher. Streaming journal diagnostics have
/// their own checkpoint and broker observations.
pub struct OutboxQueueObserver {
    db: DatabaseConnection,
}

impl OutboxQueueObserver {
    pub fn for_transport(db: &DatabaseConnection, transport: &dyn EventTransport) -> Option<Self> {
        (transport.reliability_level() == ReliabilityLevel::Outbox).then(|| Self { db: db.clone() })
    }

    pub async fn snapshot(&self) -> Result<OutboxQueueSnapshot, DbErr> {
        rustok_outbox_storage::outbox_queue_snapshot(&self.db).await
    }

    pub async fn counts(&self) -> Result<OutboxQueueCounts, DbErr> {
        rustok_outbox_storage::outbox_queue_counts(&self.db).await
    }

    pub async fn tenant_counters(
        &self,
        tenant_id: sea_orm::prelude::Uuid,
    ) -> Result<TenantOutboxCounters, DbErr> {
        rustok_outbox_storage::tenant_outbox_counters(&self.db, tenant_id).await
    }

    pub async fn oldest_pending_at(&self) -> Result<Option<sea_orm::prelude::DateTimeUtc>, DbErr> {
        rustok_outbox_storage::oldest_pending_event_at(&self.db).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_core::events::MemoryTransport;

    #[test]
    fn observer_requires_the_outbox_publisher() {
        let db = DatabaseConnection::default();
        let memory = MemoryTransport::with_capacity(8);
        let outbox = rustok_outbox_storage::OutboxTransport::new(db.clone());

        assert!(OutboxQueueObserver::for_transport(&db, &memory).is_none());
        assert!(OutboxQueueObserver::for_transport(&db, &outbox).is_some());
    }
}
