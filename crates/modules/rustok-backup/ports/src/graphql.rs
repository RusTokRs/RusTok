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

use crate::{
    BackupScheduleChangeRequest, BackupScheduleConfiguration, BackupScheduleError,
    BackupScheduleReceipt, BackupScheduleSettings,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireScheduleConfiguration {
    revision: String,
    enabled: bool,
    first_due_epoch: String,
    interval_hours: i32,
    vault_id: Uuid,
}
impl From<WireScheduleConfiguration> for BackupScheduleConfiguration {
    fn from(value: WireScheduleConfiguration) -> Self {
        Self {
            revision: value.revision,
            enabled: value.enabled,
            first_due_epoch: value.first_due_epoch,
            interval_hours: value.interval_hours,
            vault_id: value.vault_id,
        }
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireScheduleSettings {
    schedule: Option<WireScheduleConfiguration>,
    observed_epoch: String,
    enrolled_vault_ids: Vec<Uuid>,
    capture_authorized: bool,
    restore_authorized: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireScheduleReceipt {
    request_id: Uuid,
    schedule: WireScheduleConfiguration,
    capture_authorized: bool,
    restore_authorized: bool,
}

fn valid_schedule(schedule: &BackupScheduleConfiguration) -> bool {
    positive_decimal(&schedule.revision)
        && epoch(&schedule.first_due_epoch)
        && (1..=168).contains(&schedule.interval_hours)
        && !schedule.vault_id.is_nil()
}

pub fn validate_schedule_settings(
    settings: BackupScheduleSettings,
) -> Result<BackupScheduleSettings, BackupScheduleError> {
    if settings.capture_authorized
        || settings.restore_authorized
        || !epoch(&settings.observed_epoch)
        || settings.enrolled_vault_ids.len() > 100
        || settings.enrolled_vault_ids.iter().any(Uuid::is_nil)
        || settings
            .enrolled_vault_ids
            .windows(2)
            .any(|pair| pair[0] >= pair[1])
        || settings.schedule.as_ref().is_some_and(|schedule| {
            !valid_schedule(schedule) || !settings.enrolled_vault_ids.contains(&schedule.vault_id)
        })
    {
        return Err(BackupScheduleError::Unavailable);
    }
    Ok(settings)
}

pub fn validate_schedule_receipt(
    receipt: BackupScheduleReceipt,
    request: &BackupScheduleChangeRequest,
) -> Result<BackupScheduleReceipt, BackupScheduleError> {
    let (revision, _) = request.validated_numbers()?;
    if receipt.capture_authorized
        || receipt.restore_authorized
        || receipt.request_id != request.request_id
        || !valid_schedule(&receipt.schedule)
        || receipt.schedule.revision != (revision + 1).to_string()
        || receipt.schedule.enabled != request.enabled
        || receipt.schedule.vault_id != request.vault_id
        || receipt.schedule.interval_hours != request.interval_hours
        || receipt.schedule.first_due_epoch != request.first_due_epoch
    {
        return Err(BackupScheduleError::Unavailable);
    }
    Ok(receipt)
}

pub fn decode_schedule_settings(
    payload: Value,
) -> Result<BackupScheduleSettings, BackupScheduleError> {
    if !payload
        .as_object()
        .is_some_and(|fields| fields.contains_key("schedule"))
    {
        return Err(BackupScheduleError::Unavailable);
    }
    let wire: WireScheduleSettings =
        serde_json::from_value(payload).map_err(|_| BackupScheduleError::Unavailable)?;
    validate_schedule_settings(BackupScheduleSettings {
        schedule: wire.schedule.map(Into::into),
        observed_epoch: wire.observed_epoch,
        enrolled_vault_ids: wire.enrolled_vault_ids,
        capture_authorized: wire.capture_authorized,
        restore_authorized: wire.restore_authorized,
    })
}
pub fn decode_schedule_receipt(
    payload: Value,
    request: &BackupScheduleChangeRequest,
) -> Result<BackupScheduleReceipt, BackupScheduleError> {
    let wire: WireScheduleReceipt =
        serde_json::from_value(payload).map_err(|_| BackupScheduleError::Unavailable)?;
    validate_schedule_receipt(
        BackupScheduleReceipt {
            request_id: wire.request_id,
            schedule: wire.schedule.into(),
            capture_authorized: wire.capture_authorized,
            restore_authorized: wire.restore_authorized,
        },
        request,
    )
}

#[cfg(test)]
mod schedule_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn settings_and_receipt_refuse_partial_or_redirected_evidence() {
        let request = BackupScheduleChangeRequest {
            request_id: Uuid::new_v4(),
            expected_revision: "9007199254740993".into(),
            enabled: true,
            first_due_epoch: "1798329600".into(),
            interval_hours: 24,
            vault_id: Uuid::new_v4(),
        };
        let config = json!({"revision":"9007199254740994","enabled":true,"firstDueEpoch":request.first_due_epoch,"intervalHours":24,"vaultId":request.vault_id});
        let settings = json!({"schedule":config,"observedEpoch":"1798326000","enrolledVaultIds":[request.vault_id],"captureAuthorized":false,"restoreAuthorized":false});
        assert!(decode_schedule_settings(settings.clone()).is_ok());
        let mut missing = settings.clone();
        missing.as_object_mut().unwrap().remove("schedule");
        assert_eq!(
            decode_schedule_settings(missing),
            Err(BackupScheduleError::Unavailable)
        );
        let mut wrong = settings;
        wrong["enrolledVaultIds"] = json!([]);
        assert_eq!(
            decode_schedule_settings(wrong),
            Err(BackupScheduleError::Unavailable)
        );
        let receipt = json!({"requestId":request.request_id,"schedule":config,"captureAuthorized":false,"restoreAuthorized":false});
        assert!(decode_schedule_receipt(receipt.clone(), &request).is_ok());
        for (field, value) in [
            ("revision", json!("9007199254740995")),
            ("vaultId", json!(Uuid::new_v4())),
            ("enabled", json!(false)),
        ] {
            let mut redirected = receipt.clone();
            redirected["schedule"][field] = value;
            assert_eq!(
                decode_schedule_receipt(redirected, &request),
                Err(BackupScheduleError::Unavailable)
            );
        }
        let mut forged = receipt;
        forged["captureAuthorized"] = json!(true);
        assert_eq!(
            decode_schedule_receipt(forged, &request),
            Err(BackupScheduleError::Unavailable)
        );
    }
}
