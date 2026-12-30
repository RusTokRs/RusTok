//! Installation-wide Backup operator contracts. No owner runtime dependencies.
pub mod graphql;
mod recovery_status;
pub use recovery_status::*;
mod restore_review;
pub use restore_review::*;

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

/// Manage-only configuration view. Vault identifiers describe enrolled
/// destinations, not a live mount, worker or availability observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupScheduleSettings {
    pub schedule: Option<BackupScheduleConfiguration>,
    pub observed_epoch: String,
    pub enrolled_vault_ids: Vec<Uuid>,
    pub capture_authorized: bool,
    pub restore_authorized: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupScheduleConfiguration {
    pub revision: String,
    pub enabled: bool,
    pub first_due_epoch: String,
    pub interval_hours: i32,
    pub vault_id: Uuid,
}

/// Request identity is retained for an exact retry after an uncertain reply.
/// The authenticated operator is supplied by the owner, never by the caller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupScheduleChangeRequest {
    pub request_id: Uuid,
    pub expected_revision: String,
    pub enabled: bool,
    pub first_due_epoch: String,
    pub interval_hours: i32,
    pub vault_id: Uuid,
}

impl BackupScheduleChangeRequest {
    /// Validate transport-independent, lossless decimal representation.
    /// The owner checks the live clock, vault enrollment and revision atomically.
    pub fn validated_numbers(&self) -> Result<(i64, i64), BackupScheduleError> {
        fn decimal(value: &str) -> Option<i64> {
            value.parse::<i64>().ok().filter(|n| n.to_string() == value)
        }
        let revision = decimal(&self.expected_revision)
            .filter(|value| (0..i64::MAX).contains(value))
            .ok_or(BackupScheduleError::InvalidRequest)?;
        let epoch = decimal(&self.first_due_epoch)
            .filter(|value| (1..=253402300799).contains(value))
            .ok_or(BackupScheduleError::InvalidRequest)?;
        if self.request_id.is_nil()
            || self.vault_id.is_nil()
            || !(1..=168).contains(&self.interval_hours)
        {
            return Err(BackupScheduleError::InvalidRequest);
        }
        Ok((revision, epoch))
    }
}

/// Immutable receipt for the submitted request, not necessarily the latest
/// revision after another operator writes. Always re-observe settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupScheduleReceipt {
    pub request_id: Uuid,
    pub schedule: BackupScheduleConfiguration,
    pub capture_authorized: bool,
    pub restore_authorized: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum BackupScheduleError {
    #[error("Host-global manage authority required")]
    Forbidden,
    #[error("Invalid Backup schedule or unenrolled vault")]
    InvalidRequest,
    #[error("Backup schedule revision or request identity conflicts")]
    Conflict,
    #[error(
        "Independent Backup control unavailable; re-observe and retry only the identical request"
    )]
    Unavailable,
}

/// Manage-only schedule control, deliberately separate from the worker's
/// claim, capture, abandonment and restore operations.
#[async_trait]
pub trait BackupSchedulePort: Send + Sync {
    async fn settings(&self) -> Result<BackupScheduleSettings, BackupScheduleError>;
    async fn change_schedule(
        &self,
        request: BackupScheduleChangeRequest,
    ) -> Result<BackupScheduleReceipt, BackupScheduleError>;
}

/// The immutable request identity and its currently observed disposition.
/// A pending intent is not a successful capture, a live-worker observation,
/// or a restoration permit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManualCaptureState {
    Pending,
    Claimed,
    Published,
    Abandoned,
    Cancelled,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupManualCaptureRequest {
    pub request_id: Uuid,
    pub vault_id: Uuid,
}

impl BackupManualCaptureRequest {
    pub fn validate(&self) -> Result<(), BackupManualCaptureError> {
        if self.request_id.is_nil() || self.vault_id.is_nil() {
            return Err(BackupManualCaptureError::InvalidRequest);
        }
        Ok(())
    }
}

/// Only the independently configured, enrolled manual worker destination.
/// This configuration does not attest that a worker is online.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupManualCaptureSettings {
    pub vault_id: Uuid,
    pub capture_authorized: bool,
    pub restore_authorized: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupManualCaptureStatus {
    pub request_id: Uuid,
    pub vault_id: Uuid,
    pub accepted_epoch: String,
    pub expires_epoch: String,
    pub state: ManualCaptureState,
    pub resolved_epoch: Option<String>,
    pub claim_id: Option<Uuid>,
    pub claimed_epoch: Option<String>,
    pub archive_sha256: Option<String>,
    pub capture_authorized: bool,
    pub restore_authorized: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum BackupManualCaptureError {
    #[error("Host-global manage authority required")]
    Forbidden,
    #[error("Invalid manual Backup request or destination")]
    InvalidRequest,
    #[error("Manual Backup request not found")]
    NotFound,
    #[error("Manual Backup request conflicts with its existing state")]
    Conflict,
    #[error(
        "Independent manual Backup admission or control is unavailable; observe the exact request before retry"
    )]
    Unavailable,
}

/// Only Manage may submit, inspect or cancel an explicit manual request.
/// Cancellation applies to the unclaimed intent; it is never a worker stop.
#[async_trait]
pub trait BackupManualCapturePort: Send + Sync {
    async fn manual_settings(
        &self,
    ) -> Result<BackupManualCaptureSettings, BackupManualCaptureError>;
    async fn request_capture(
        &self,
        request: BackupManualCaptureRequest,
    ) -> Result<BackupManualCaptureStatus, BackupManualCaptureError>;
    async fn capture_status(
        &self,
        request_id: Uuid,
    ) -> Result<BackupManualCaptureStatus, BackupManualCaptureError>;
    async fn cancel_capture(
        &self,
        request_id: Uuid,
    ) -> Result<BackupManualCaptureStatus, BackupManualCaptureError>;
}
