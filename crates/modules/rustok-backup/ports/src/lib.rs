//! Installation-wide Backup read contract. No owner runtime dependencies.
pub mod graphql;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupOverviewRequest {
    /// Exclusive archive SHA-256 cursor.
    pub after: Option<String>,
    /// Bounded to 1..=100.
    pub limit: i32,
}

/// Canonical digest cursor used by the owner and connected consumers.
pub fn valid_archive_digest(raw: &str) -> bool {
    raw.len() == 64
        && raw
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

impl BackupOverviewRequest {
    pub fn validate(&self) -> Result<(), BackupReadError> {
        if !(1..=100).contains(&self.limit)
            || self
                .after
                .as_deref()
                .is_some_and(|value| !valid_archive_digest(value))
        {
            return Err(BackupReadError::InvalidPage);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupArchiveSummary {
    pub archive_sha256: String,
    /// Decimal bytes, lossless in JavaScript clients.
    pub archive_bytes: String,
    pub registered_at: String,
    pub format_version: i32,
    pub postgres_major: i32,
    pub module_count: i32,
    pub object_count: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupScheduleSummary {
    /// Decimal revision/UTC epoch seconds, lossless across transports.
    pub revision: String,
    pub enabled: bool,
    pub first_due_epoch: String,
    pub interval_hours: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupClaimSummary {
    pub claim_id: Uuid,
    pub due_epoch: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupOverview {
    pub records: Vec<BackupArchiveSummary>,
    pub next_after: Option<String>,
    pub schedule: Option<BackupScheduleSummary>,
    pub observed_epoch: String,
    pub due_epoch: Option<String>,
    pub outstanding: Option<BackupClaimSummary>,
    /// A read never authorizes privileged execution or cutover.
    pub capture_authorized: bool,
    pub restore_authorized: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum BackupReadError {
    #[error("Host-global authority required")]
    Forbidden,
    #[error("Invalid Backup catalog page")]
    InvalidPage,
    #[error("Independent Backup control is unavailable")]
    Unavailable,
}

/// An installation-wide operation, not a tenant-scoped PortContext. An
/// embedded provider must resolve the current authenticated host authority
/// itself; caller-supplied tenant/actor IDs cannot grant access.
#[async_trait]
pub trait BackupReadPort: Send + Sync {
    async fn overview(
        &self,
        request: BackupOverviewRequest,
    ) -> Result<BackupOverview, BackupReadError>;
}
