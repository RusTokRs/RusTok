use crate::model::{BackupOverview, BackupOverviewRequest, BackupReadError};
use rustok_backup_ports::graphql::decode_overview;

const OVERVIEW_QUERY: &str = include_str!("../../../contracts/graphql/overview.graphql");
use serde_json::{Value, json};

pub async fn fetch(
    request: BackupOverviewRequest,
    token: Option<String>,
    tenant: Option<String>,
    locale: Option<String>,
) -> Result<BackupOverview, BackupReadError> {
    // Host credentials are provided only by the trusted deployment ingress.
    // Tenant credentials establish routing/session only, not host authority.
    let response: Value = rustok_graphql::execute_with_metadata(
        &rustok_graphql::graphql_url(),
        rustok_graphql::GraphqlRequest::new(OVERVIEW_QUERY, Some(json!({"after":request.after.as_deref(),"limit":request.limit}))),
        token, tenant, locale
    ).await.map_err(|error| match error.extensions.as_ref().and_then(|extensions| extensions.code.as_deref()) {
        Some("PERMISSION_DENIED" | "UNAUTHENTICATED") => BackupReadError::Forbidden,
        Some("BAD_USER_INPUT") => BackupReadError::InvalidPage,
        _ if matches!(&error.error, rustok_graphql::GraphqlHttpError::Unauthorized) || matches!(&error.error, rustok_graphql::GraphqlHttpError::Http(status) if status.starts_with("403")) => BackupReadError::Forbidden,
        _ => BackupReadError::Unavailable,
    })?;
    decode_overview(
        response
            .get("backupOverview")
            .cloned()
            .ok_or(BackupReadError::Unavailable)?,
        &request,
    )
}

use rustok_backup_ports::{
    BackupScheduleChangeRequest, BackupScheduleError, BackupScheduleReceipt,
    BackupScheduleSettings,
    graphql::{decode_schedule_receipt, decode_schedule_settings},
};
const SETTINGS_QUERY: &str = include_str!("../../../contracts/graphql/schedule-settings.graphql");
const CHANGE_QUERY: &str = include_str!("../../../contracts/graphql/change-schedule.graphql");

async fn schedule_call(
    document: &str,
    variables: Option<Value>,
    token: Option<String>,
    tenant: Option<String>,
    locale: Option<String>,
) -> Result<Value, BackupScheduleError> {
    rustok_graphql::execute_with_metadata(
        &rustok_graphql::graphql_url(),
        rustok_graphql::GraphqlRequest::new(document, variables),
        token, tenant, locale
    ).await.map_err(|error| match error.extensions.as_ref().and_then(|extensions| extensions.code.as_deref()) {
        Some("PERMISSION_DENIED" | "UNAUTHENTICATED") => BackupScheduleError::Forbidden,
        Some("BAD_USER_INPUT") => BackupScheduleError::InvalidRequest,
        Some("CONFLICT") => BackupScheduleError::Conflict,
        _ if matches!(&error.error, rustok_graphql::GraphqlHttpError::Unauthorized) || matches!(&error.error, rustok_graphql::GraphqlHttpError::Http(status) if status.starts_with("403")) => BackupScheduleError::Forbidden,
        _ => BackupScheduleError::Unavailable,
    })
}

pub async fn schedule_settings(
    token: Option<String>,
    tenant: Option<String>,
    locale: Option<String>,
) -> Result<BackupScheduleSettings, BackupScheduleError> {
    let response = schedule_call(SETTINGS_QUERY, None, token, tenant, locale).await?;
    decode_schedule_settings(
        response
            .get("backupScheduleSettings")
            .cloned()
            .ok_or(BackupScheduleError::Unavailable)?,
    )
}
pub async fn change_schedule(
    request: BackupScheduleChangeRequest,
    token: Option<String>,
    tenant: Option<String>,
    locale: Option<String>,
) -> Result<BackupScheduleReceipt, BackupScheduleError> {
    request.validated_numbers()?;
    let response = schedule_call(
        CHANGE_QUERY,
        Some(json!({"input":{
            "requestId":request.request_id, "expectedRevision":request.expected_revision,
            "enabled":request.enabled, "firstDueEpoch":request.first_due_epoch,
            "intervalHours":request.interval_hours, "vaultId":request.vault_id
        }})),
        token,
        tenant,
        locale,
    )
    .await?;
    decode_schedule_receipt(
        response
            .get("backupChangeSchedule")
            .cloned()
            .ok_or(BackupScheduleError::Unavailable)?,
        &request,
    )
}
