use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub use rustok_moderation_ports::domain::*;
pub use rustok_moderation_ports::model::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModerationApplicationOperationRecord {
    pub decision_id: Uuid,
    pub tenant_id: Uuid,
    pub case_id: Uuid,
    pub decision_hash: String,
    pub subject: ModerationSubjectRef,
    pub status: ModerationApplicationOperationStatus,
    pub attempt_count: i32,
    pub next_attempt_at: DateTime<Utc>,
    pub lease_token: Option<Uuid>,
    pub lease_owner: Option<String>,
    pub lease_expires_at: Option<DateTime<Utc>>,
    pub last_error_code: Option<String>,
    pub last_error_message: Option<String>,
    pub applied_revision: Option<i64>,
    pub applied_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
