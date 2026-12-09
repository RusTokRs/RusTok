//! Shared local persistence for the platform Outbox. Event delivery belongs to the relay.

/// Maximum candidate IDs per bounded event or receipt retention delete.
pub const MAX_RETENTION_BATCH_SIZE: u64 = 10_000;

/// Default bounded batch for event and owner-operation receipt retention.
pub const DEFAULT_RETENTION_BATCH_SIZE: u64 = 500;

pub mod consumers;
pub mod drain;
pub mod entity;
pub mod idempotency;
pub mod migration;
mod observation;
pub mod replay_audit;
pub mod transactional;
pub mod transport;

pub use consumers::OutboxConsumer;
pub use entity::{Entity as SysEvents, Model as SysEvent};
pub use migration::SysEventsMigration;
pub use observation::{
    OutboxQueueCounts, OutboxQueueSnapshot, TenantOutboxCounters, oldest_pending_event_at,
    outbox_queue_counts, outbox_queue_snapshot, tenant_outbox_counters,
};
pub use rustok_core::events::TransactionalEventBus;
pub use transactional::OutboxEventWriter;
pub use transport::{ContractEventWriteOnceError, OutboxTransport};

mod clock;
pub use clock::{database_now, observe_database_clock};
