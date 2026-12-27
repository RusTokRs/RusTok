use std::{net::IpAddr, time::Duration};

use reqwest::{Client, Url, header::HeaderValue, redirect::Policy};
use rustok_backup_ports::{
    BackupOverview, BackupOverviewRequest, BackupReadError, BackupReadPort,
    graphql::decode_overview,
};
use serde_json::{Value, json};

use crate::{failed, invalid};
use rustok_cli_core::CliCoreResult;

const MAX_RESPONSE_BYTES: usize = 256 * 1024;
const OVERVIEW_QUERY: &str = include_str!("../../contracts/graphql/overview.graphql");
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

#[async_trait::async_trait]
impl BackupReadPort for ConnectedBackupReader {
    async fn overview(
        &self,
        request: BackupOverviewRequest,
    ) -> Result<BackupOverview, BackupReadError> {
        request.validate()?;
        let mut response = self.client.post(self.endpoint.clone())
            .header(HOST_TOKEN_HEADER, self.token.clone())
            .json(&json!({"query": OVERVIEW_QUERY, "variables": {"after": request.after.as_deref(), "limit": request.limit}}))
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
        decode_overview(payload, &request)
    }
}
