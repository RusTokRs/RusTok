//! Shared GraphQL response decoding for the CLI and portable Rust UI.
use crate::{
    BackupArchiveSummary, BackupClaimSummary, BackupOverview, BackupOverviewRequest,
    BackupReadError, BackupScheduleSummary, valid_archive_digest,
};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

/// Decode a complete successful GraphQL payload, rejecting inconsistent pages and authority claims.
pub fn decode_overview(
    payload: Value,
    request: &BackupOverviewRequest,
) -> Result<BackupOverview, BackupReadError> {
    request.validate()?;
    let fields = payload.as_object().ok_or(BackupReadError::Unavailable)?;
    for field in [
        "records",
        "nextAfter",
        "schedule",
        "observedEpoch",
        "dueEpoch",
        "outstanding",
        "captureAuthorized",
        "restoreAuthorized",
    ] {
        if !fields.contains_key(field) {
            return Err(BackupReadError::Unavailable);
        }
    }
    let wire: WireOverview =
        serde_json::from_value(payload).map_err(|_| BackupReadError::Unavailable)?;
    wire.into_owner(request)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireArchive {
    archive_sha256: String,
    archive_bytes: String,
    registered_at: String,
    format_version: i32,
    postgres_major: i32,
    module_count: i32,
    object_count: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireSchedule {
    revision: String,
    enabled: bool,
    first_due_epoch: String,
    interval_hours: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireClaim {
    claim_id: Uuid,
    due_epoch: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireOverview {
    records: Vec<WireArchive>,
    next_after: Option<String>,
    schedule: Option<WireSchedule>,
    observed_epoch: String,
    due_epoch: Option<String>,
    outstanding: Option<WireClaim>,
    capture_authorized: bool,
    restore_authorized: bool,
}

fn positive_decimal(raw: &str) -> bool {
    raw.parse::<i64>()
        .ok()
        .is_some_and(|value| value > 0 && value.to_string() == raw)
}
fn epoch(raw: &str) -> bool {
    raw.parse::<i64>()
        .ok()
        .is_some_and(|value| (1..=253402300799).contains(&value) && value.to_string() == raw)
}

impl WireOverview {
    fn into_owner(
        self,
        request: &BackupOverviewRequest,
    ) -> Result<BackupOverview, BackupReadError> {
        let mut previous = request.after.as_deref().unwrap_or("");
        for record in &self.records {
            if !valid_archive_digest(&record.archive_sha256)
                || record.archive_sha256.as_str() <= previous
                || !positive_decimal(&record.archive_bytes)
                || record.format_version <= 0
                || record.postgres_major <= 0
                || record.module_count <= 0
                || record.object_count < 0
                || record.registered_at.len() != 27
                || !record.registered_at.ends_with('Z')
                || !record
                    .registered_at
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || b"-T:.Z".contains(&byte))
            {
                return Err(BackupReadError::Unavailable);
            }
            previous = &record.archive_sha256;
        }
        if self.records.len() > request.limit as usize
            || self.next_after.as_deref().is_some_and(|next| {
                self.records.len() != request.limit as usize || next != previous
            })
            || self.capture_authorized
            || self.restore_authorized
            || !epoch(&self.observed_epoch)
            || self.due_epoch.as_deref().is_some_and(|value| !epoch(value))
            || self.schedule.as_ref().is_some_and(|value| {
                !positive_decimal(&value.revision)
                    || !epoch(&value.first_due_epoch)
                    || !(1..=168).contains(&value.interval_hours)
            })
            || self
                .outstanding
                .as_ref()
                .is_some_and(|value| value.claim_id.is_nil() || !epoch(&value.due_epoch))
            || (self.due_epoch.is_some() && self.outstanding.is_some())
            || (self.schedule.is_none() && (self.due_epoch.is_some() || self.outstanding.is_some()))
        {
            return Err(BackupReadError::Unavailable);
        }
        Ok(BackupOverview {
            records: self
                .records
                .into_iter()
                .map(|record| BackupArchiveSummary {
                    archive_sha256: record.archive_sha256,
                    archive_bytes: record.archive_bytes,
                    registered_at: record.registered_at,
                    format_version: record.format_version,
                    postgres_major: record.postgres_major,
                    module_count: record.module_count,
                    object_count: record.object_count,
                })
                .collect(),
            next_after: self.next_after,
            schedule: self.schedule.map(|schedule| BackupScheduleSummary {
                revision: schedule.revision,
                enabled: schedule.enabled,
                first_due_epoch: schedule.first_due_epoch,
                interval_hours: schedule.interval_hours,
            }),
            observed_epoch: self.observed_epoch,
            due_epoch: self.due_epoch,
            outstanding: self.outstanding.map(|claim| BackupClaimSummary {
                claim_id: claim.claim_id,
                due_epoch: claim.due_epoch,
            }),
            capture_authorized: false,
            restore_authorized: false,
        })
    }
}
