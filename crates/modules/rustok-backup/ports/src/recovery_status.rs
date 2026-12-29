//! Redacted observation of one independent recovery operation.
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::valid_archive_digest;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupRecoveryPhase {
    Reviewed,
    Migrated,
    Verified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupRecoveryCheckpoint {
    pub phase: BackupRecoveryPhase,
    pub evidence_sha256: String,
    pub recorded_at: String,
}

/// Historical ledger evidence only. Verified is not current target health,
/// an execution permit, or authorization to route traffic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupRecoveryStatus {
    pub operation_id: Uuid,
    pub archive_sha256: String,
    pub checkpoints: Vec<BackupRecoveryCheckpoint>,
    pub restore_authorized: bool,
    pub serving_authorized: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum BackupRecoveryStatusError {
    #[error("Host-global authority required")]
    Forbidden,
    #[error("Invalid Backup recovery operation ID")]
    InvalidRequest,
    #[error("Backup recovery operation not found")]
    NotFound,
    #[error("Independent Backup recovery history is unavailable or inconsistent")]
    Unavailable,
}

#[async_trait]
pub trait BackupRecoveryStatusPort: Send + Sync {
    async fn recovery_status(
        &self,
        operation_id: Uuid,
    ) -> Result<BackupRecoveryStatus, BackupRecoveryStatusError>;
}

/// Reject substituted IDs, missing/reordered checkpoints, invalid digests and
/// authority-bearing payloads. UTC timestamps represent recorded observations,
/// not a monotonic clock or a proof of live target state.
pub fn validate_recovery_status(
    value: BackupRecoveryStatus,
    operation_id: Uuid,
) -> Result<BackupRecoveryStatus, BackupRecoveryStatusError> {
    if operation_id.is_nil() {
        return Err(BackupRecoveryStatusError::InvalidRequest);
    }
    let phases = [
        BackupRecoveryPhase::Reviewed,
        BackupRecoveryPhase::Migrated,
        BackupRecoveryPhase::Verified,
    ];
    if value.operation_id != operation_id
        || !valid_archive_digest(&value.archive_sha256)
        || value.checkpoints.is_empty()
        || value.checkpoints.len() > phases.len()
        || value.restore_authorized
        || value.serving_authorized
        || !value
            .checkpoints
            .iter()
            .zip(phases)
            .all(|(checkpoint, phase)| {
                checkpoint.phase == phase
                    && valid_archive_digest(&checkpoint.evidence_sha256)
                    && valid_recorded_at(&checkpoint.recorded_at)
            })
    {
        return Err(BackupRecoveryStatusError::Unavailable);
    }
    Ok(value)
}

fn valid_recorded_at(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() == 27
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            4 | 7 => *byte == b'-',
            10 => *byte == b'T',
            13 | 16 => *byte == b':',
            19 => *byte == b'.',
            26 => *byte == b'Z',
            _ => byte.is_ascii_digit(),
        })
}
