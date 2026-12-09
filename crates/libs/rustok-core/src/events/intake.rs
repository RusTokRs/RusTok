//! Committed SQL event intake boundary. The owner supplies its terminal-ID
//! exclusions and owns the effect transaction; the selected Events backend
//! owns source selection and locking. Streaming consumers use acknowledged
//! envelope delivery instead of polling this interface.

use async_trait::async_trait;
use sea_orm::{DatabaseTransaction, DbErr, Value, sea_query::SelectStatement};
use uuid::Uuid;

pub const MAX_SQL_EVENT_INTAKE_BATCH_SIZE: usize = 64;

/// An exclusive, process-local scan position. Preserve the exact database
/// ordering value, including the stored timestamp representation on SQLite.
#[derive(Clone, Debug)]
pub struct SqlEventIntakeCursor {
    pub created_at: Value,
    pub id: Uuid,
}

#[derive(Clone, Debug)]
pub struct SqlEventIntakePage {
    pub event_ids: Vec<Uuid>,
    /// None means the end of the current pass.
    pub next_cursor: Option<SqlEventIntakeCursor>,
}

/// Raw envelope evidence from the source. Malformed payloads must be available
/// to the consumer's terminal rejection path, not dropped while selecting.
pub struct SqlEventIntakeRecord {
    pub id: Uuid,
    pub event_type: String,
    pub schema_version: i16,
    pub payload: serde_json::Value,
}

#[async_trait]
pub trait SqlEventIntakeSource: Send + Sync {
    /// Select a bounded page in source order without acknowledging any event.
    /// Each terminal-ID subquery is supplied by its owning consumer and must
    /// return non-null event IDs. An empty claim list selects all event types.
    async fn pending_page(
        &self,
        claimed_types: Vec<String>,
        terminal_ids: Vec<SelectStatement>,
        after: Option<&SqlEventIntakeCursor>,
        limit: usize,
    ) -> Result<SqlEventIntakePage, DbErr>;

    /// Load the source under the caller's transaction and retain its lock
    /// through settlement. Contention must fail closed instead of waiting
    /// while the consumer holds its own event fence.
    async fn lock_committed_event(
        &self,
        transaction: &DatabaseTransaction,
        event_id: Uuid,
    ) -> Result<Option<SqlEventIntakeRecord>, DbErr>;
}
