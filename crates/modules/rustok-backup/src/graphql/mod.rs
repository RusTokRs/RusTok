//! Module-owned GraphQL operator surface. Credentials and authority are
//! resolved by the trusted host and the Backup owner, not from input fields.
use async_graphql::{Context, Enum, FieldError, InputObject, Object, Result, SimpleObject};
use rustok_api::graphql::GraphQLError;
use rustok_backup_ports::{BackupOverview, BackupOverviewRequest, BackupReadError, BackupReadPort};
use uuid::Uuid;

use crate::{BackupManualCaptureManager, BackupReader, BackupRestoreReader, BackupScheduleManager};
use rustok_backup_ports::{
    BackupManualCaptureError, BackupManualCapturePort, BackupManualCaptureRequest,
    BackupManualCaptureSettings, BackupManualCaptureStatus, BackupScheduleChangeRequest,
    BackupScheduleConfiguration, BackupScheduleError, BackupSchedulePort, BackupScheduleReceipt,
    BackupScheduleSettings, ManualCaptureState,
};
use rustok_backup_ports::{
    BackupRestoreReview, BackupRestoreReviewError, BackupRestoreReviewPort,
    BackupRestoreVersionRelation,
};

#[derive(Default)]
pub struct BackupQuery;

#[derive(SimpleObject)]
pub struct BackupOverviewPayload {
    pub records: Vec<BackupArchivePayload>,
    pub next_after: Option<String>,
    pub schedule: Option<BackupSchedulePayload>,
    pub observed_epoch: String,
    pub due_epoch: Option<String>,
    pub outstanding: Option<BackupClaimPayload>,
    pub capture_authorized: bool,
    pub restore_authorized: bool,
}

#[derive(SimpleObject)]
pub struct BackupArchivePayload {
    pub archive_sha256: String,
    pub archive_bytes: String,
    pub registered_at: String,
    pub format_version: i32,
    pub postgres_major: i32,
    pub module_count: i32,
    pub object_count: i32,
}

#[derive(SimpleObject)]
pub struct BackupSchedulePayload {
    pub revision: String,
    pub enabled: bool,
    pub first_due_epoch: String,
    pub interval_hours: i32,
}

#[derive(SimpleObject)]
pub struct BackupClaimPayload {
    pub claim_id: Uuid,
    pub due_epoch: String,
}

impl From<BackupOverview> for BackupOverviewPayload {
    fn from(value: BackupOverview) -> Self {
        Self {
            records: value
                .records
                .into_iter()
                .map(|record| BackupArchivePayload {
                    archive_sha256: record.archive_sha256,
                    archive_bytes: record.archive_bytes,
                    registered_at: record.registered_at,
                    format_version: record.format_version,
                    postgres_major: record.postgres_major,
                    module_count: record.module_count,
                    object_count: record.object_count,
                })
                .collect(),
            next_after: value.next_after,
            schedule: value.schedule.map(|schedule| BackupSchedulePayload {
                revision: schedule.revision,
                enabled: schedule.enabled,
                first_due_epoch: schedule.first_due_epoch,
                interval_hours: schedule.interval_hours,
            }),
            observed_epoch: value.observed_epoch,
            due_epoch: value.due_epoch,
            outstanding: value.outstanding.map(|claim| BackupClaimPayload {
                claim_id: claim.claim_id,
                due_epoch: claim.due_epoch,
            }),
            capture_authorized: value.capture_authorized,
            restore_authorized: value.restore_authorized,
        }
    }
}

#[derive(Enum, Copy, Clone, Eq, PartialEq)]
pub enum BackupRestoreVersion {
    NotComparable,
    UnknownSource,
    Equal,
    Different,
}

#[derive(SimpleObject)]
pub struct BackupRestoreModulePayload {
    pub slug: String,
    pub source_always_on: Option<bool>,
    pub source_default_enabled: Option<bool>,
    pub source_declared_version: Option<String>,
    pub source_registry_version: Option<String>,
    pub target_always_on: Option<bool>,
    pub target_registry_version: Option<String>,
    pub version_relation: BackupRestoreVersion,
}

#[derive(SimpleObject)]
pub struct BackupRestoreReviewPayload {
    pub archive_sha256: String,
    pub source_composition_sha256: String,
    pub migration_journal_sha256: String,
    pub migration_count: u32,
    pub modules: Vec<BackupRestoreModulePayload>,
    pub membership_complete: bool,
    pub migration_compatibility_verified: bool,
    pub restore_authorized: bool,
}

impl From<BackupRestoreReview> for BackupRestoreReviewPayload {
    fn from(value: BackupRestoreReview) -> Self {
        Self {
            archive_sha256: value.archive_sha256,
            source_composition_sha256: value.source_composition_sha256,
            migration_journal_sha256: value.migration_journal_sha256,
            migration_count: value.migration_count,
            modules: value
                .modules
                .into_iter()
                .map(|row| BackupRestoreModulePayload {
                    slug: row.slug,
                    source_always_on: row.source_always_on,
                    source_default_enabled: row.source_default_enabled,
                    source_declared_version: row.source_declared_version,
                    source_registry_version: row.source_registry_version,
                    target_always_on: row.target_always_on,
                    target_registry_version: row.target_registry_version,
                    version_relation: match row.version_relation {
                        BackupRestoreVersionRelation::NotComparable => {
                            BackupRestoreVersion::NotComparable
                        }
                        BackupRestoreVersionRelation::UnknownSource => {
                            BackupRestoreVersion::UnknownSource
                        }
                        BackupRestoreVersionRelation::Equal => BackupRestoreVersion::Equal,
                        BackupRestoreVersionRelation::Different => BackupRestoreVersion::Different,
                    },
                })
                .collect(),
            membership_complete: value.membership_complete,
            migration_compatibility_verified: value.migration_compatibility_verified,
            restore_authorized: value.restore_authorized,
        }
    }
}

fn review_error(error: BackupRestoreReviewError) -> FieldError {
    match error {
        BackupRestoreReviewError::Forbidden => {
            <FieldError as GraphQLError>::permission_denied(rustok_api::HOST_AUTHORITY_REQUIRED)
        }
        BackupRestoreReviewError::InvalidRequest => {
            <FieldError as GraphQLError>::bad_user_input("Invalid Backup archive digest")
        }
        BackupRestoreReviewError::NotFound => {
            <FieldError as GraphQLError>::not_found("Backup archive not found")
        }
        BackupRestoreReviewError::PassportRequired => <FieldError as GraphQLError>::conflict(
            "Verified archive passport missing; re-register the exact archive",
        ),
        BackupRestoreReviewError::Unavailable => <FieldError as GraphQLError>::internal_error(
            "Independent Backup control or native registry is unavailable",
        ),
    }
}

#[derive(Enum, Copy, Clone, Eq, PartialEq)]
pub enum BackupRecoveryCheckpointPhase {
    Reviewed,
    Migrated,
    Verified,
}

#[derive(SimpleObject)]
pub struct BackupRecoveryCheckpointPayload {
    pub phase: BackupRecoveryCheckpointPhase,
    pub evidence_sha256: String,
    pub recorded_at: String,
}

#[derive(SimpleObject)]
pub struct BackupRecoveryStatusPayload {
    pub operation_id: Uuid,
    pub archive_sha256: String,
    pub checkpoints: Vec<BackupRecoveryCheckpointPayload>,
    pub restore_authorized: bool,
    pub serving_authorized: bool,
}

impl From<rustok_backup_ports::BackupRecoveryStatus> for BackupRecoveryStatusPayload {
    fn from(value: rustok_backup_ports::BackupRecoveryStatus) -> Self {
        use rustok_backup_ports::BackupRecoveryPhase;
        Self {
            operation_id: value.operation_id,
            archive_sha256: value.archive_sha256,
            checkpoints: value
                .checkpoints
                .into_iter()
                .map(|checkpoint| BackupRecoveryCheckpointPayload {
                    phase: match checkpoint.phase {
                        BackupRecoveryPhase::Reviewed => BackupRecoveryCheckpointPhase::Reviewed,
                        BackupRecoveryPhase::Migrated => BackupRecoveryCheckpointPhase::Migrated,
                        BackupRecoveryPhase::Verified => BackupRecoveryCheckpointPhase::Verified,
                    },
                    evidence_sha256: checkpoint.evidence_sha256,
                    recorded_at: checkpoint.recorded_at,
                })
                .collect(),
            restore_authorized: value.restore_authorized,
            serving_authorized: value.serving_authorized,
        }
    }
}

fn recovery_status_error(error: rustok_backup_ports::BackupRecoveryStatusError) -> FieldError {
    use rustok_backup_ports::BackupRecoveryStatusError;
    match error {
        BackupRecoveryStatusError::Forbidden => {
            <FieldError as GraphQLError>::permission_denied(rustok_api::HOST_AUTHORITY_REQUIRED)
        }
        BackupRecoveryStatusError::InvalidRequest => {
            <FieldError as GraphQLError>::bad_user_input("Invalid Backup recovery operation ID")
        }
        BackupRecoveryStatusError::NotFound => {
            <FieldError as GraphQLError>::not_found("Backup recovery operation not found")
        }
        BackupRecoveryStatusError::Unavailable => <FieldError as GraphQLError>::internal_error(
            "Independent Backup recovery history is unavailable or inconsistent",
        ),
    }
}

#[Object]
impl BackupQuery {
    /// Exact redacted history, never live execution or serving authority.
    async fn backup_recovery_status(
        &self,
        operation_id: Uuid,
    ) -> Result<BackupRecoveryStatusPayload> {
        use rustok_backup_ports::BackupRecoveryStatusPort;
        BackupReader
            .recovery_status(operation_id)
            .await
            .map(Into::into)
            .map_err(recovery_status_error)
    }

    /// Compare the selected archive with current registered native owners.
    /// No tenant activation, compatibility or actual restore authority is inferred.
    async fn backup_restore_review(
        &self,
        ctx: &Context<'_>,
        archive_sha256: String,
    ) -> Result<BackupRestoreReviewPayload> {
        // Resolve trusted host authority before looking up registry/configuration.
        if !rustok_api::current_host_authority()
            .is_some_and(|authority| authority.allows(rustok_api::HostAuthority::Read))
        {
            return Err(review_error(BackupRestoreReviewError::Forbidden));
        }
        if !rustok_backup_ports::valid_archive_digest(&archive_sha256) {
            return Err(review_error(BackupRestoreReviewError::InvalidRequest));
        }
        let registry = ctx
            .data_opt::<rustok_core::ModuleRegistry>()
            .ok_or_else(|| review_error(BackupRestoreReviewError::Unavailable))?;
        BackupRestoreReader::new(registry.clone())
            .review_restore(archive_sha256)
            .await
            .map(Into::into)
            .map_err(review_error)
    }

    /// Only the explicitly configured manual destination, not worker liveness.
    async fn backup_manual_capture_settings(&self) -> Result<BackupManualCaptureSettingsPayload> {
        BackupManualCaptureManager
            .manual_settings()
            .await
            .map(Into::into)
            .map_err(manual_error)
    }

    /// Exact Manage-only request observation, independently of current admission configuration.
    async fn backup_manual_capture_status(
        &self,
        request_id: Uuid,
    ) -> Result<BackupManualCaptureStatusPayload> {
        BackupManualCaptureManager
            .capture_status(request_id)
            .await
            .map(Into::into)
            .map_err(manual_error)
    }

    /// Manage-only enrollment and configuration snapshot, not worker availability.
    async fn backup_schedule_settings(&self) -> Result<BackupScheduleSettingsPayload> {
        BackupScheduleManager
            .settings()
            .await
            .map(Into::into)
            .map_err(schedule_error)
    }

    /// Whole-installation inventory, not tenant export or proof of recovery.
    async fn backup_overview(
        &self,
        after: Option<String>,
        limit: Option<i32>,
    ) -> Result<BackupOverviewPayload> {
        BackupReader
            .overview(BackupOverviewRequest {
                after,
                limit: limit.unwrap_or(25),
            })
            .await
            .map(Into::into)
            .map_err(|error| match error {
                BackupReadError::Forbidden => <FieldError as GraphQLError>::permission_denied(
                    rustok_api::HOST_AUTHORITY_REQUIRED,
                ),
                BackupReadError::InvalidPage => {
                    <FieldError as GraphQLError>::bad_user_input("Invalid Backup catalog page")
                }
                BackupReadError::Unavailable => <FieldError as GraphQLError>::internal_error(
                    "Independent Backup control is unavailable",
                ),
            })
    }
}

#[derive(Default)]
pub struct BackupMutation;

#[derive(InputObject)]
pub struct BackupScheduleChangeInput {
    pub request_id: Uuid,
    pub expected_revision: String,
    pub enabled: bool,
    pub first_due_epoch: String,
    pub interval_hours: i32,
    pub vault_id: Uuid,
}

#[derive(SimpleObject)]
pub struct BackupScheduleConfigurationPayload {
    pub revision: String,
    pub enabled: bool,
    pub first_due_epoch: String,
    pub interval_hours: i32,
    pub vault_id: Uuid,
}

#[derive(SimpleObject)]
pub struct BackupScheduleSettingsPayload {
    pub schedule: Option<BackupScheduleConfigurationPayload>,
    pub observed_epoch: String,
    pub enrolled_vault_ids: Vec<Uuid>,
    pub capture_authorized: bool,
    pub restore_authorized: bool,
}

#[derive(SimpleObject)]
pub struct BackupScheduleReceiptPayload {
    pub request_id: Uuid,
    pub schedule: BackupScheduleConfigurationPayload,
    pub capture_authorized: bool,
    pub restore_authorized: bool,
}

impl From<BackupScheduleConfiguration> for BackupScheduleConfigurationPayload {
    fn from(value: BackupScheduleConfiguration) -> Self {
        Self {
            revision: value.revision,
            enabled: value.enabled,
            first_due_epoch: value.first_due_epoch,
            interval_hours: value.interval_hours,
            vault_id: value.vault_id,
        }
    }
}

impl From<BackupScheduleSettings> for BackupScheduleSettingsPayload {
    fn from(value: BackupScheduleSettings) -> Self {
        Self {
            schedule: value.schedule.map(Into::into),
            observed_epoch: value.observed_epoch,
            enrolled_vault_ids: value.enrolled_vault_ids,
            capture_authorized: value.capture_authorized,
            restore_authorized: value.restore_authorized,
        }
    }
}

impl From<BackupScheduleReceipt> for BackupScheduleReceiptPayload {
    fn from(value: BackupScheduleReceipt) -> Self {
        Self {
            request_id: value.request_id,
            schedule: value.schedule.into(),
            capture_authorized: value.capture_authorized,
            restore_authorized: value.restore_authorized,
        }
    }
}

fn schedule_error(error: BackupScheduleError) -> FieldError {
    match error {
        BackupScheduleError::Forbidden => {
            <FieldError as GraphQLError>::permission_denied(rustok_api::HOST_AUTHORITY_REQUIRED)
        }
        BackupScheduleError::InvalidRequest => <FieldError as GraphQLError>::bad_user_input(
            "Invalid Backup schedule or unenrolled vault",
        ),
        BackupScheduleError::Conflict => <FieldError as GraphQLError>::conflict(
            "Backup schedule revision or request identity conflicts",
        ),
        BackupScheduleError::Unavailable => <FieldError as GraphQLError>::internal_error(
            "Independent Backup control is unavailable; re-observe and retry only the identical request",
        ),
    }
}

#[Object]
impl BackupMutation {
    /// Accept one bounded manual intent. This never claims or executes capture.
    async fn backup_request_capture(
        &self,
        input: BackupManualCaptureInput,
    ) -> Result<BackupManualCaptureStatusPayload> {
        BackupManualCaptureManager
            .request_capture(BackupManualCaptureRequest {
                request_id: input.request_id,
                vault_id: input.vault_id,
            })
            .await
            .map(Into::into)
            .map_err(manual_error)
    }

    /// Cancel only an unclaimed intent; never stop the executing worker.
    async fn backup_cancel_capture(
        &self,
        request_id: Uuid,
    ) -> Result<BackupManualCaptureStatusPayload> {
        BackupManualCaptureManager
            .cancel_capture(request_id)
            .await
            .map(Into::into)
            .map_err(manual_error)
    }

    /// Persist one revision only. No serving request may claim a firing,
    /// start/stop writers, capture files or execute restoration.
    async fn backup_change_schedule(
        &self,
        input: BackupScheduleChangeInput,
    ) -> Result<BackupScheduleReceiptPayload> {
        BackupScheduleManager
            .change_schedule(BackupScheduleChangeRequest {
                request_id: input.request_id,
                expected_revision: input.expected_revision,
                enabled: input.enabled,
                first_due_epoch: input.first_due_epoch,
                interval_hours: input.interval_hours,
                vault_id: input.vault_id,
            })
            .await
            .map(Into::into)
            .map_err(schedule_error)
    }
}

#[derive(InputObject)]
pub struct BackupManualCaptureInput {
    pub request_id: Uuid,
    pub vault_id: Uuid,
}

#[derive(Enum, Copy, Clone, Eq, PartialEq)]
pub enum BackupManualCaptureState {
    Pending,
    Claimed,
    Published,
    Abandoned,
    Cancelled,
    Expired,
}

impl From<ManualCaptureState> for BackupManualCaptureState {
    fn from(value: ManualCaptureState) -> Self {
        match value {
            ManualCaptureState::Pending => Self::Pending,
            ManualCaptureState::Claimed => Self::Claimed,
            ManualCaptureState::Published => Self::Published,
            ManualCaptureState::Abandoned => Self::Abandoned,
            ManualCaptureState::Cancelled => Self::Cancelled,
            ManualCaptureState::Expired => Self::Expired,
        }
    }
}

#[derive(SimpleObject)]
pub struct BackupManualCaptureSettingsPayload {
    pub vault_id: Uuid,
    pub capture_authorized: bool,
    pub restore_authorized: bool,
}

impl From<BackupManualCaptureSettings> for BackupManualCaptureSettingsPayload {
    fn from(value: BackupManualCaptureSettings) -> Self {
        Self {
            vault_id: value.vault_id,
            capture_authorized: value.capture_authorized,
            restore_authorized: value.restore_authorized,
        }
    }
}

#[derive(SimpleObject)]
pub struct BackupManualCaptureStatusPayload {
    pub request_id: Uuid,
    pub vault_id: Uuid,
    pub accepted_epoch: String,
    pub expires_epoch: String,
    pub state: BackupManualCaptureState,
    pub resolved_epoch: Option<String>,
    pub claim_id: Option<Uuid>,
    pub claimed_epoch: Option<String>,
    pub archive_sha256: Option<String>,
    pub capture_authorized: bool,
    pub restore_authorized: bool,
}

impl From<BackupManualCaptureStatus> for BackupManualCaptureStatusPayload {
    fn from(value: BackupManualCaptureStatus) -> Self {
        Self {
            request_id: value.request_id,
            vault_id: value.vault_id,
            accepted_epoch: value.accepted_epoch,
            expires_epoch: value.expires_epoch,
            state: value.state.into(),
            resolved_epoch: value.resolved_epoch,
            claim_id: value.claim_id,
            claimed_epoch: value.claimed_epoch,
            archive_sha256: value.archive_sha256,
            capture_authorized: value.capture_authorized,
            restore_authorized: value.restore_authorized,
        }
    }
}

fn manual_error(error: BackupManualCaptureError) -> FieldError {
    match error {
        BackupManualCaptureError::Forbidden => {
            <FieldError as GraphQLError>::permission_denied(rustok_api::HOST_AUTHORITY_REQUIRED)
        }
        BackupManualCaptureError::InvalidRequest => <FieldError as GraphQLError>::bad_user_input(
            "Invalid manual Backup request or destination",
        ),
        BackupManualCaptureError::NotFound => {
            <FieldError as GraphQLError>::not_found("Manual Backup request not found")
        }
        BackupManualCaptureError::Conflict => <FieldError as GraphQLError>::conflict(
            "Manual Backup request conflicts with its existing state",
        ),
        BackupManualCaptureError::Unavailable => <FieldError as GraphQLError>::internal_error(
            "Independent manual Backup admission or control is unavailable; observe the exact request before retry",
        ),
    }
}
