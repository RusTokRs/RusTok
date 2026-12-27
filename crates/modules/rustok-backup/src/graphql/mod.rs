//! Module-owned, read-only GraphQL projection. Credentials and authority are
//! resolved by the trusted host and the Backup owner, not from input fields.
use async_graphql::{FieldError, Object, Result, SimpleObject};
use rustok_api::graphql::GraphQLError;
use rustok_backup_ports::{BackupOverview, BackupOverviewRequest, BackupReadError, BackupReadPort};
use uuid::Uuid;

use crate::BackupReader;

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
