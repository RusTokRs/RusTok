//! Module-owned GraphQL operator surface. Credentials and authority are
//! resolved by the trusted host and the Backup owner, not from input fields.
use async_graphql::{FieldError, InputObject, Object, Result, SimpleObject};
use rustok_api::graphql::GraphQLError;
use rustok_backup_ports::{BackupOverview, BackupOverviewRequest, BackupReadError, BackupReadPort};
use uuid::Uuid;

use crate::{BackupReader, BackupScheduleManager};
use rustok_backup_ports::{
    BackupScheduleChangeRequest, BackupScheduleConfiguration, BackupScheduleError,
    BackupSchedulePort, BackupScheduleReceipt, BackupScheduleSettings,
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

#[Object]
impl BackupQuery {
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
