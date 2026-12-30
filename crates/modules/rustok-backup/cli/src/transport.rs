use std::{net::IpAddr, time::Duration};

use reqwest::{Client, Url, header::HeaderValue, redirect::Policy};
use rustok_backup_ports::{
    BackupManualCaptureError, BackupManualCapturePort, BackupManualCaptureRequest,
    BackupManualCaptureSettings, BackupManualCaptureStatus, BackupOverview, BackupOverviewRequest,
    BackupReadError, BackupReadPort, BackupRestoreReview, BackupRestoreReviewError,
    BackupRestoreReviewPort, BackupScheduleChangeRequest, BackupScheduleError, BackupSchedulePort,
    BackupScheduleReceipt, BackupScheduleSettings, ManualCaptureState,
    graphql::{
        decode_manual_settings, decode_manual_status, decode_overview, decode_restore_review,
        decode_schedule_receipt, decode_schedule_settings,
    },
    valid_archive_digest,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{failed, invalid};
use rustok_cli_core::CliCoreResult;

const MAX_RESPONSE_BYTES: usize = 256 * 1024;
const OVERVIEW_QUERY: &str = include_str!("../../contracts/graphql/overview.graphql");
const RESTORE_REVIEW_QUERY: &str = include_str!("../../contracts/graphql/restore-review.graphql");
const RECOVERY_STATUS: &str = include_str!("../../contracts/graphql/recovery-status.graphql");
const SCHEDULE_SETTINGS: &str = include_str!("../../contracts/graphql/schedule-settings.graphql");
const SCHEDULE_CHANGE: &str = include_str!("../../contracts/graphql/change-schedule.graphql");
const MANUAL_SETTINGS: &str =
    include_str!("../../contracts/graphql/manual-capture-settings.graphql");
const MANUAL_REQUEST: &str = include_str!("../../contracts/graphql/manual-capture-request.graphql");
const MANUAL_STATUS: &str = include_str!("../../contracts/graphql/manual-capture-status.graphql");
const MANUAL_CANCEL: &str = include_str!("../../contracts/graphql/manual-capture-cancel.graphql");
const HOST_TOKEN_HEADER: &str = "x-rustok-host-token";

pub(super) fn valid_endpoint(raw: &str) -> Option<Url> {
    let endpoint = Url::parse(raw).ok()?;
    let host = endpoint.host_str()?;
    let private_http = endpoint.scheme() == "http"
        && host
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    ((endpoint.scheme() == "https" || private_http)
        && endpoint.username().is_empty()
        && endpoint.password().is_none()
        && endpoint.path() == "/api/graphql"
        && endpoint.query().is_none()
        && endpoint.fragment().is_none())
    .then_some(endpoint)
}

/// One connection boundary for every connected Backup operation. No local
/// runtime, database, redirection, proxy, or transport retry.
pub(super) struct ConnectedBackupClient {
    endpoint: Url,
    token: HeaderValue,
    client: Client,
}

#[derive(Debug, Clone, Copy)]
enum WireError {
    Forbidden,
    Invalid,
    Conflict,
    NotFound,
    Unavailable,
}

impl From<WireError> for BackupReadError {
    fn from(error: WireError) -> Self {
        match error {
            WireError::Forbidden => Self::Forbidden,
            WireError::Invalid => Self::InvalidPage,
            _ => Self::Unavailable,
        }
    }
}
impl From<WireError> for BackupRestoreReviewError {
    fn from(error: WireError) -> Self {
        match error {
            WireError::Forbidden => Self::Forbidden,
            WireError::Invalid => Self::InvalidRequest,
            // This read-only operation has one conflict: known catalog entry
            // without its verified passport; no raw server message is shown.
            WireError::Conflict => Self::PassportRequired,
            WireError::NotFound => Self::NotFound,
            WireError::Unavailable => Self::Unavailable,
        }
    }
}
impl From<WireError> for rustok_backup_ports::BackupRecoveryStatusError {
    fn from(error: WireError) -> Self {
        match error {
            WireError::Forbidden => Self::Forbidden,
            WireError::Invalid => Self::InvalidRequest,
            WireError::NotFound => Self::NotFound,
            _ => Self::Unavailable,
        }
    }
}
impl From<WireError> for BackupManualCaptureError {
    fn from(error: WireError) -> Self {
        match error {
            WireError::Forbidden => Self::Forbidden,
            WireError::Invalid => Self::InvalidRequest,
            WireError::Conflict => Self::Conflict,
            WireError::NotFound => Self::NotFound,
            WireError::Unavailable => Self::Unavailable,
        }
    }
}
impl From<WireError> for BackupScheduleError {
    fn from(error: WireError) -> Self {
        match error {
            WireError::Forbidden => Self::Forbidden,
            WireError::Invalid => Self::InvalidRequest,
            WireError::Conflict => Self::Conflict,
            _ => Self::Unavailable,
        }
    }
}

impl ConnectedBackupClient {
    pub(super) fn new(endpoint: Url, raw_token: &str) -> CliCoreResult<Self> {
        if raw_token.len() > 512 || raw_token.trim().is_empty() {
            return Err(invalid("Invalid host credential"));
        }
        let mut token =
            HeaderValue::from_str(raw_token).map_err(|_| invalid("Invalid host credential"))?;
        token.set_sensitive(true);
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(10))
            .connect_timeout(Duration::from_secs(5))
            .build()
            .map_err(|_| failed("Unable to initialize Backup HTTP client"))?;
        Ok(Self {
            endpoint,
            token,
            client,
        })
    }

    async fn call(
        &self,
        document: &str,
        variables: Value,
        field: &str,
        mutation: bool,
    ) -> Result<Value, WireError> {
        let request = self
            .client
            .post(self.endpoint.clone())
            .header(HOST_TOKEN_HEADER, self.token.clone())
            .json(&json!({"query":document,"variables":variables}));
        // Owner writes are independently bounded to 30 seconds. Any
        // transport failure remains uncertain, not permission to send again.
        let request = if mutation {
            request.timeout(Duration::from_secs(35))
        } else {
            request
        };
        let mut response = request.send().await.map_err(|_| WireError::Unavailable)?;
        if matches!(response.status().as_u16(), 401 | 403) {
            return Err(WireError::Forbidden);
        }
        if !response.status().is_success()
            || response
                .content_length()
                .is_some_and(|length| length > MAX_RESPONSE_BYTES as u64)
        {
            return Err(WireError::Unavailable);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| WireError::Unavailable)? {
            if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
                return Err(WireError::Unavailable);
            }
            bytes.extend_from_slice(&chunk);
        }
        let envelope: Value = serde_json::from_slice(&bytes).map_err(|_| WireError::Unavailable)?;
        if let Some(errors) = envelope.get("errors") {
            let errors = errors.as_array().ok_or(WireError::Unavailable)?;
            if !errors.is_empty() {
                // A rejected response with multiple or unknown errors cannot
                // prove a mutation was not admitted. Never display raw errors.
                if errors.len() != 1 {
                    return Err(WireError::Unavailable);
                }
                return Err(
                    match errors[0]
                        .pointer("/extensions/code")
                        .and_then(Value::as_str)
                    {
                        Some("PERMISSION_DENIED" | "UNAUTHENTICATED" | "UNAUTHORIZED") => {
                            WireError::Forbidden
                        }
                        Some("BAD_USER_INPUT") => WireError::Invalid,
                        Some("CONFLICT") => WireError::Conflict,
                        Some("NOT_FOUND") => WireError::NotFound,
                        _ => WireError::Unavailable,
                    },
                );
            }
        }
        envelope
            .get("data")
            .and_then(|data| data.get(field))
            .cloned()
            .ok_or(WireError::Unavailable)
    }
}

#[async_trait::async_trait]
impl BackupReadPort for ConnectedBackupClient {
    async fn overview(
        &self,
        request: BackupOverviewRequest,
    ) -> Result<BackupOverview, BackupReadError> {
        request.validate()?;
        decode_overview(
            self.call(
                OVERVIEW_QUERY,
                json!({"after":request.after.as_deref(),"limit":request.limit}),
                "backupOverview",
                false,
            )
            .await?,
            &request,
        )
    }
}

#[async_trait::async_trait]
impl BackupRestoreReviewPort for ConnectedBackupClient {
    async fn review_restore(
        &self,
        archive_sha256: String,
    ) -> Result<BackupRestoreReview, BackupRestoreReviewError> {
        if !valid_archive_digest(&archive_sha256) {
            return Err(BackupRestoreReviewError::InvalidRequest);
        }
        let payload = self
            .call(
                RESTORE_REVIEW_QUERY,
                json!({"archiveSha256":archive_sha256}),
                "backupRestoreReview",
                false,
            )
            .await?;
        decode_restore_review(payload, &archive_sha256)
    }
}

#[async_trait::async_trait]
impl rustok_backup_ports::BackupRecoveryStatusPort for ConnectedBackupClient {
    async fn recovery_status(
        &self,
        operation_id: Uuid,
    ) -> Result<
        rustok_backup_ports::BackupRecoveryStatus,
        rustok_backup_ports::BackupRecoveryStatusError,
    > {
        if operation_id.is_nil() {
            return Err(rustok_backup_ports::BackupRecoveryStatusError::InvalidRequest);
        }
        rustok_backup_ports::graphql::decode_recovery_status(
            self.call(
                RECOVERY_STATUS,
                json!({"operationId": operation_id}),
                "backupRecoveryStatus",
                false,
            )
            .await?,
            operation_id,
        )
    }
}

#[async_trait::async_trait]
impl BackupManualCapturePort for ConnectedBackupClient {
    async fn manual_settings(
        &self,
    ) -> Result<BackupManualCaptureSettings, BackupManualCaptureError> {
        decode_manual_settings(
            self.call(
                MANUAL_SETTINGS,
                json!({}),
                "backupManualCaptureSettings",
                false,
            )
            .await?,
        )
    }
    async fn request_capture(
        &self,
        request: BackupManualCaptureRequest,
    ) -> Result<BackupManualCaptureStatus, BackupManualCaptureError> {
        request.validate()?;
        let payload = self
            .call(
                MANUAL_REQUEST,
                json!({"input":{"requestId":request.request_id,"vaultId":request.vault_id}}),
                "backupRequestCapture",
                true,
            )
            .await?;
        decode_manual_status(payload, request.request_id, Some(request.vault_id))
    }
    async fn capture_status(
        &self,
        request_id: Uuid,
    ) -> Result<BackupManualCaptureStatus, BackupManualCaptureError> {
        if request_id.is_nil() {
            return Err(BackupManualCaptureError::InvalidRequest);
        }
        let payload = self
            .call(
                MANUAL_STATUS,
                json!({"requestId":request_id}),
                "backupManualCaptureStatus",
                false,
            )
            .await?;
        decode_manual_status(payload, request_id, None)
    }
    async fn cancel_capture(
        &self,
        request_id: Uuid,
    ) -> Result<BackupManualCaptureStatus, BackupManualCaptureError> {
        if request_id.is_nil() {
            return Err(BackupManualCaptureError::InvalidRequest);
        }
        let payload = self
            .call(
                MANUAL_CANCEL,
                json!({"requestId":request_id}),
                "backupCancelCapture",
                true,
            )
            .await?;
        let status = decode_manual_status(payload, request_id, None)?;
        if status.state != ManualCaptureState::Cancelled {
            return Err(BackupManualCaptureError::Unavailable);
        }
        Ok(status)
    }
}

#[async_trait::async_trait]
impl BackupSchedulePort for ConnectedBackupClient {
    async fn settings(&self) -> Result<BackupScheduleSettings, BackupScheduleError> {
        decode_schedule_settings(
            self.call(
                SCHEDULE_SETTINGS,
                json!({}),
                "backupScheduleSettings",
                false,
            )
            .await?,
        )
    }

    async fn change_schedule(
        &self,
        request: BackupScheduleChangeRequest,
    ) -> Result<BackupScheduleReceipt, BackupScheduleError> {
        request.validated_numbers()?;
        let payload = self
            .call(
                SCHEDULE_CHANGE,
                json!({"input":{
                    "requestId":request.request_id,"expectedRevision":request.expected_revision,
                    "enabled":request.enabled,"firstDueEpoch":request.first_due_epoch,
                    "intervalHours":request.interval_hours,"vaultId":request.vault_id
                }}),
                "backupChangeSchedule",
                true,
            )
            .await?;
        decode_schedule_receipt(payload, &request)
    }
}
