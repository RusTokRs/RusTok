use std::{net::IpAddr, time::Duration};

use reqwest::{Client, Url, header::HeaderValue, redirect::Policy};
use rustok_backup_ports::{
    BackupArchiveSummary, BackupClaimSummary, BackupOverview, BackupOverviewRequest,
    BackupReadError, BackupReadPort, BackupScheduleSummary, valid_archive_digest,
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{failed, invalid};
use rustok_cli_core::CliCoreResult;

const MAX_RESPONSE_BYTES: usize = 256 * 1024;
const QUERY: &str = include_str!("../../contracts/graphql/overview.graphql");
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

pub(super) struct ConnectedBackupReader {
    endpoint: Url,
    token: HeaderValue,
    client: Client,
}

impl ConnectedBackupReader {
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

#[async_trait::async_trait]
impl BackupReadPort for ConnectedBackupReader {
    async fn overview(
        &self,
        request: BackupOverviewRequest,
    ) -> Result<BackupOverview, BackupReadError> {
        request.validate()?;
        let mut response = self.client.post(self.endpoint.clone())
            .header(HOST_TOKEN_HEADER, self.token.clone())
            .json(&json!({"query": QUERY, "variables": {"after": request.after.as_deref(), "limit": request.limit}}))
            .send().await.map_err(|_| BackupReadError::Unavailable)?;
        if matches!(response.status().as_u16(), 401 | 403) {
            return Err(BackupReadError::Forbidden);
        }
        if !response.status().is_success()
            || response
                .content_length()
                .is_some_and(|length| length > MAX_RESPONSE_BYTES as u64)
        {
            return Err(BackupReadError::Unavailable);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| BackupReadError::Unavailable)?
        {
            if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
                return Err(BackupReadError::Unavailable);
            }
            bytes.extend_from_slice(&chunk);
        }
        let envelope: Value =
            serde_json::from_slice(&bytes).map_err(|_| BackupReadError::Unavailable)?;
        if let Some(errors) = envelope.get("errors") {
            let errors = errors.as_array().ok_or(BackupReadError::Unavailable)?;
            if !errors.is_empty() {
                let code = errors[0]
                    .pointer("/extensions/code")
                    .and_then(Value::as_str);
                return Err(match code {
                    Some("PERMISSION_DENIED" | "UNAUTHENTICATED") => BackupReadError::Forbidden,
                    Some("BAD_USER_INPUT") => BackupReadError::InvalidPage,
                    _ => BackupReadError::Unavailable,
                });
            }
        }
        let payload = envelope
            .pointer("/data/backupOverview")
            .cloned()
            .ok_or(BackupReadError::Unavailable)?;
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
        wire.into_owner(&request)
    }
}
