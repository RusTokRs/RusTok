//! Diagnostic native registry comparison, deliberately not restore admission.
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupRestoreReview {
    pub archive_sha256: String,
    pub source_composition_sha256: String,
    pub migration_journal_sha256: String,
    pub migration_count: u32,
    /// Sorted union of archived declarations and current native registration.
    pub modules: Vec<BackupRestoreModuleReview>,
    /// All source slugs are registered; extra target owners do not block this.
    pub membership_complete: bool,
    pub migration_compatibility_verified: bool,
    pub restore_authorized: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupRestoreModuleReview {
    pub slug: String,
    /// None means absent from the archive; false is not a permission to omit.
    pub source_always_on: Option<bool>,
    pub source_default_enabled: Option<bool>,
    pub source_declared_version: Option<String>,
    /// Actual archived registry-report version, not the declared requirement.
    pub source_registry_version: Option<String>,
    /// None means absent from the current native registry.
    pub target_always_on: Option<bool>,
    pub target_registry_version: Option<String>,
    pub version_relation: BackupRestoreVersionRelation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupRestoreVersionRelation {
    NotComparable,
    UnknownSource,
    Equal,
    Different,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum BackupRestoreReviewError {
    #[error("Host-global authority required")]
    Forbidden,
    #[error("Invalid Backup archive digest")]
    InvalidRequest,
    #[error("Backup archive not found")]
    NotFound,
    #[error("Verified archive passport missing; re-register the exact archive")]
    PassportRequired,
    #[error("Independent Backup control or native registry is unavailable")]
    Unavailable,
}

/// Target evidence comes only from the provider's current native registry,
/// not caller-supplied slugs, a preset, or an ordinary tenant module list.
#[async_trait]
pub trait BackupRestoreReviewPort: Send + Sync {
    async fn review_restore(
        &self,
        archive_sha256: String,
    ) -> Result<BackupRestoreReview, BackupRestoreReviewError>;
}

impl BackupRestoreModuleReview {
    /// Only actual archived registry evidence is comparable to the target's
    /// registry version. Equal does not certify code or migration identity.
    pub fn expected_version_relation(&self) -> BackupRestoreVersionRelation {
        match (
            self.source_always_on,
            self.source_registry_version.as_deref(),
            self.target_registry_version.as_deref(),
        ) {
            (Some(_), None, Some(_)) => BackupRestoreVersionRelation::UnknownSource,
            (Some(_), Some(previous), Some(current)) if previous == current => {
                BackupRestoreVersionRelation::Equal
            }
            (Some(_), Some(_), Some(_)) => BackupRestoreVersionRelation::Different,
            _ => BackupRestoreVersionRelation::NotComparable,
        }
    }
}

fn valid_slug(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 48
        && !value.starts_with('_')
        && !value.ends_with('_')
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn valid_version(value: &str, declared: bool) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(b, b'.' | b'+' | b'-' | b'_')
                || (declared && matches!(b, b'=' | b'^' | b'~' | b'<' | b'>' | b'*' | b',' | b' '))
        })
}

/// Reject redirected, contradictory, incomplete or authority-bearing review
/// responses. Both the provider and connected decoders use this invariant.
pub fn validate_restore_review(
    value: BackupRestoreReview,
    archive_sha256: &str,
) -> Result<BackupRestoreReview, BackupRestoreReviewError> {
    use crate::valid_archive_digest;
    if !valid_archive_digest(archive_sha256) {
        return Err(BackupRestoreReviewError::InvalidRequest);
    }
    let source_count = value
        .modules
        .iter()
        .filter(|row| row.source_always_on.is_some())
        .count();
    let target_count = value
        .modules
        .iter()
        .filter(|row| row.target_always_on.is_some())
        .count();
    if value.archive_sha256 != archive_sha256
        || !valid_archive_digest(&value.source_composition_sha256)
        || !valid_archive_digest(&value.migration_journal_sha256)
        || !(1..=4096).contains(&value.migration_count)
        || !(1..=256).contains(&source_count)
        || !(1..=256).contains(&target_count)
        || !value
            .modules
            .windows(2)
            .all(|rows| rows[0].slug < rows[1].slug)
        || !value
            .modules
            .iter()
            .any(|row| row.slug == "backup" && row.target_always_on == Some(true))
        || value.restore_authorized
        || value.migration_compatibility_verified
        || value.membership_complete
            != value
                .modules
                .iter()
                .all(|row| row.source_always_on.is_none() || row.target_always_on.is_some())
        || !value.modules.iter().all(|row| {
            valid_slug(&row.slug)
                && (row.source_always_on.is_some() || row.target_always_on.is_some())
                && (row.source_always_on.is_some()
                    || (row.source_default_enabled.is_none()
                        && row.source_declared_version.is_none()
                        && row.source_registry_version.is_none()))
                && (row.source_always_on != Some(true) || row.source_default_enabled == Some(true))
                && row
                    .source_declared_version
                    .as_deref()
                    .is_none_or(|v| valid_version(v, true))
                && row
                    .source_registry_version
                    .as_deref()
                    .is_none_or(|v| valid_version(v, false))
                && row
                    .target_registry_version
                    .as_deref()
                    .is_none_or(|v| valid_version(v, false))
                && row.target_always_on.is_some() == row.target_registry_version.is_some()
                && row.version_relation == row.expected_version_relation()
        })
    {
        return Err(BackupRestoreReviewError::Unavailable);
    }
    Ok(value)
}
