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
