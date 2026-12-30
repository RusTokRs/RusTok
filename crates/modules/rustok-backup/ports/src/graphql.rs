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

use crate::{
    BackupManualCaptureError, BackupManualCaptureSettings, BackupManualCaptureStatus,
    ManualCaptureState,
};

/// A configured vault is an admission choice, not an execution grant.
pub fn validate_manual_settings(
    settings: BackupManualCaptureSettings,
) -> Result<BackupManualCaptureSettings, BackupManualCaptureError> {
    if settings.vault_id.is_nil() || settings.capture_authorized || settings.restore_authorized {
        return Err(BackupManualCaptureError::Unavailable);
    }
    Ok(settings)
}

/// Validate the complete observed state, immutable identity and bounded
/// lifetime. Optional resolution is absent for a read-only expired observation
/// until the worker settles it; publication alone supplies an archive digest.
pub fn validate_manual_status(
    status: BackupManualCaptureStatus,
    request_id: Uuid,
    expected_vault: Option<Uuid>,
) -> Result<BackupManualCaptureStatus, BackupManualCaptureError> {
    let seconds = |raw: &str| epoch(raw).then(|| raw.parse::<i64>().ok()).flatten();
    let Some(accepted) = seconds(&status.accepted_epoch) else {
        return Err(BackupManualCaptureError::Unavailable);
    };
    let Some(expires) = seconds(&status.expires_epoch) else {
        return Err(BackupManualCaptureError::Unavailable);
    };
    let resolved = status.resolved_epoch.as_deref().and_then(seconds);
    let claimed = status.claimed_epoch.as_deref().and_then(seconds);
    if request_id.is_nil()
        || status.request_id != request_id
        || status.vault_id.is_nil()
        || expected_vault.is_some_and(|vault| vault != status.vault_id)
        || accepted.checked_add(300) != Some(expires)
        || status.capture_authorized
        || status.restore_authorized
        || (status.resolved_epoch.is_some() && resolved.is_none())
        || (status.claimed_epoch.is_some() && claimed.is_none())
        || status.claim_id.is_some_and(|id| id.is_nil())
    {
        return Err(BackupManualCaptureError::Unavailable);
    }
    let no_claim =
        status.claim_id.is_none() && claimed.is_none() && status.archive_sha256.is_none();
    let claimed_exact = status.claim_id.is_some()
        && claimed.is_some_and(|time| (accepted..expires).contains(&time))
        && resolved.is_none();
    let valid = match status.state {
        ManualCaptureState::Pending => no_claim && resolved.is_none(),
        ManualCaptureState::Cancelled => {
            no_claim && resolved.is_some_and(|time| (accepted..expires).contains(&time))
        }
        ManualCaptureState::Expired => no_claim && resolved.is_none_or(|time| time >= expires),
        ManualCaptureState::Claimed | ManualCaptureState::Abandoned => {
            claimed_exact && status.archive_sha256.is_none()
        }
        ManualCaptureState::Published => {
            claimed_exact
                && status
                    .archive_sha256
                    .as_deref()
                    .is_some_and(valid_archive_digest)
        }
    };
    if valid {
        Ok(status)
    } else {
        Err(BackupManualCaptureError::Unavailable)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireManualSettings {
    vault_id: Uuid,
    capture_authorized: bool,
    restore_authorized: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireManualStatus {
    request_id: Uuid,
    vault_id: Uuid,
    accepted_epoch: String,
    expires_epoch: String,
    state: String,
    resolved_epoch: Option<String>,
    claim_id: Option<Uuid>,
    claimed_epoch: Option<String>,
    archive_sha256: Option<String>,
    capture_authorized: bool,
    restore_authorized: bool,
}

pub fn decode_manual_settings(
    payload: Value,
) -> Result<BackupManualCaptureSettings, BackupManualCaptureError> {
    let wire: WireManualSettings =
        serde_json::from_value(payload).map_err(|_| BackupManualCaptureError::Unavailable)?;
    validate_manual_settings(BackupManualCaptureSettings {
        vault_id: wire.vault_id,
        capture_authorized: wire.capture_authorized,
        restore_authorized: wire.restore_authorized,
    })
}

pub fn decode_manual_status(
    payload: Value,
    request_id: Uuid,
    expected_vault: Option<Uuid>,
) -> Result<BackupManualCaptureStatus, BackupManualCaptureError> {
    let fields = payload
        .as_object()
        .ok_or(BackupManualCaptureError::Unavailable)?;
    for field in ["resolvedEpoch", "claimId", "claimedEpoch", "archiveSha256"] {
        if !fields.contains_key(field) {
            return Err(BackupManualCaptureError::Unavailable);
        }
    }
    let wire: WireManualStatus =
        serde_json::from_value(payload).map_err(|_| BackupManualCaptureError::Unavailable)?;
    let state = match wire.state.as_str() {
        "PENDING" => ManualCaptureState::Pending,
        "CLAIMED" => ManualCaptureState::Claimed,
        "PUBLISHED" => ManualCaptureState::Published,
        "ABANDONED" => ManualCaptureState::Abandoned,
        "CANCELLED" => ManualCaptureState::Cancelled,
        "EXPIRED" => ManualCaptureState::Expired,
        _ => return Err(BackupManualCaptureError::Unavailable),
    };
    validate_manual_status(
        BackupManualCaptureStatus {
            request_id: wire.request_id,
            vault_id: wire.vault_id,
            accepted_epoch: wire.accepted_epoch,
            expires_epoch: wire.expires_epoch,
            state,
            resolved_epoch: wire.resolved_epoch,
            claim_id: wire.claim_id,
            claimed_epoch: wire.claimed_epoch,
            archive_sha256: wire.archive_sha256,
            capture_authorized: wire.capture_authorized,
            restore_authorized: wire.restore_authorized,
        },
        request_id,
        expected_vault,
    )
}

#[cfg(test)]
mod manual_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn manual_status_rejects_redirected_or_incomplete_publication() {
        let id = Uuid::new_v4();
        let vault = Uuid::new_v4();
        let claim = Uuid::new_v4();
        let pending = json!({"requestId":id,"vaultId":vault,"acceptedEpoch":"1000","expiresEpoch":"1300","state":"PENDING",
            "resolvedEpoch":null,"claimId":null,"claimedEpoch":null,"archiveSha256":null,"captureAuthorized":false,"restoreAuthorized":false});
        assert_eq!(
            decode_manual_status(pending.clone(), id, Some(vault))
                .unwrap()
                .state,
            ManualCaptureState::Pending
        );
        let mut published = pending.clone();
        published["state"] = json!("PUBLISHED");
        published["claimId"] = json!(claim);
        published["claimedEpoch"] = json!("1100");
        published["archiveSha256"] = json!("a".repeat(64));
        assert_eq!(
            decode_manual_status(published.clone(), id, Some(vault))
                .unwrap()
                .state,
            ManualCaptureState::Published
        );
        for (field, value) in [
            ("requestId", json!(Uuid::new_v4())),
            ("vaultId", json!(Uuid::new_v4())),
            ("expiresEpoch", json!("1301")),
            ("claimId", json!(null)),
            ("claimedEpoch", json!("1300")),
            ("archiveSha256", json!(null)),
            ("restoreAuthorized", json!(true)),
        ] {
            let mut wrong = published.clone();
            wrong[field] = value;
            assert_eq!(
                decode_manual_status(wrong, id, Some(vault)),
                Err(BackupManualCaptureError::Unavailable)
            );
        }
        let mut missing = pending.clone();
        missing.as_object_mut().unwrap().remove("archiveSha256");
        assert_eq!(
            decode_manual_status(missing, id, None),
            Err(BackupManualCaptureError::Unavailable)
        );
        let mut expired = pending;
        expired["state"] = json!("EXPIRED");
        assert!(decode_manual_status(expired, id, None).is_ok());
    }
}

/// Decode a complete exact native registry review. Nullable fields must be
/// explicitly present; omission must not masquerade as a missing owner.
pub fn decode_restore_review(
    payload: Value,
    archive_sha256: &str,
) -> Result<crate::BackupRestoreReview, crate::BackupRestoreReviewError> {
    use crate::{
        BackupRestoreModuleReview, BackupRestoreReview, BackupRestoreReviewError,
        BackupRestoreVersionRelation, validate_restore_review,
    };
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct WireReview {
        archive_sha256: String,
        source_composition_sha256: String,
        migration_journal_sha256: String,
        migration_count: u32,
        modules: Vec<WireModule>,
        membership_complete: bool,
        migration_compatibility_verified: bool,
        restore_authorized: bool,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct WireModule {
        slug: String,
        source_always_on: Option<bool>,
        source_default_enabled: Option<bool>,
        source_declared_version: Option<String>,
        source_registry_version: Option<String>,
        target_always_on: Option<bool>,
        target_registry_version: Option<String>,
        version_relation: WireRelation,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "SCREAMING_SNAKE_CASE")]
    enum WireRelation {
        NotComparable,
        UnknownSource,
        Equal,
        Different,
    }
    let rows = payload
        .get("modules")
        .and_then(Value::as_array)
        .ok_or(BackupRestoreReviewError::Unavailable)?;
    if rows.len() > 512
        || rows.iter().any(|row| {
            [
                "sourceAlwaysOn",
                "sourceDefaultEnabled",
                "sourceDeclaredVersion",
                "sourceRegistryVersion",
                "targetAlwaysOn",
                "targetRegistryVersion",
            ]
            .iter()
            .any(|key| row.get(*key).is_none())
        })
    {
        return Err(BackupRestoreReviewError::Unavailable);
    }
    let wire: WireReview =
        serde_json::from_value(payload).map_err(|_| BackupRestoreReviewError::Unavailable)?;
    validate_restore_review(
        BackupRestoreReview {
            archive_sha256: wire.archive_sha256,
            source_composition_sha256: wire.source_composition_sha256,
            migration_journal_sha256: wire.migration_journal_sha256,
            migration_count: wire.migration_count,
            modules: wire
                .modules
                .into_iter()
                .map(|row| BackupRestoreModuleReview {
                    slug: row.slug,
                    source_always_on: row.source_always_on,
                    source_default_enabled: row.source_default_enabled,
                    source_declared_version: row.source_declared_version,
                    source_registry_version: row.source_registry_version,
                    target_always_on: row.target_always_on,
                    target_registry_version: row.target_registry_version,
                    version_relation: match row.version_relation {
                        WireRelation::NotComparable => BackupRestoreVersionRelation::NotComparable,
                        WireRelation::UnknownSource => BackupRestoreVersionRelation::UnknownSource,
                        WireRelation::Equal => BackupRestoreVersionRelation::Equal,
                        WireRelation::Different => BackupRestoreVersionRelation::Different,
                    },
                })
                .collect(),
            membership_complete: wire.membership_complete,
            migration_compatibility_verified: wire.migration_compatibility_verified,
            restore_authorized: wire.restore_authorized,
        },
        archive_sha256,
    )
}

// GraphQL uses its canonical camelCase fields and uppercase enum values;
// the portable DTO remains the single snake_case CLI/native output contract.
#[derive(Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum WireRecoveryPhase {
    Reviewed,
    Migrated,
    Verified,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireRecoveryCheckpoint {
    phase: WireRecoveryPhase,
    evidence_sha256: String,
    recorded_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireRecoveryStatus {
    operation_id: Uuid,
    archive_sha256: String,
    checkpoints: Vec<WireRecoveryCheckpoint>,
    restore_authorized: bool,
    serving_authorized: bool,
}

/// Strict decoder for the exact recovery status query.
pub fn decode_recovery_status(
    payload: Value,
    operation_id: Uuid,
) -> Result<crate::BackupRecoveryStatus, crate::BackupRecoveryStatusError> {
    use crate::{
        BackupRecoveryCheckpoint, BackupRecoveryPhase, BackupRecoveryStatus,
        BackupRecoveryStatusError, validate_recovery_status,
    };
    let wire: WireRecoveryStatus =
        serde_json::from_value(payload).map_err(|_| BackupRecoveryStatusError::Unavailable)?;
    validate_recovery_status(
        BackupRecoveryStatus {
            operation_id: wire.operation_id,
            archive_sha256: wire.archive_sha256,
            checkpoints: wire
                .checkpoints
                .into_iter()
                .map(|checkpoint| BackupRecoveryCheckpoint {
                    phase: match checkpoint.phase {
                        WireRecoveryPhase::Reviewed => BackupRecoveryPhase::Reviewed,
                        WireRecoveryPhase::Migrated => BackupRecoveryPhase::Migrated,
                        WireRecoveryPhase::Verified => BackupRecoveryPhase::Verified,
                    },
                    evidence_sha256: checkpoint.evidence_sha256,
                    recorded_at: checkpoint.recorded_at,
                })
                .collect(),
            restore_authorized: wire.restore_authorized,
            serving_authorized: wire.serving_authorized,
        },
        operation_id,
    )
}
