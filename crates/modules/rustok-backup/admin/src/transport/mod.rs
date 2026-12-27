use crate::model::{BackupOverview, BackupOverviewRequest, BackupReadError};
use rustok_ui_transport::UiTransportPath;
mod graphql_adapter;
mod native_server_adapter;

pub fn selected_path(host: Option<UiTransportPath>) -> UiTransportPath {
    host.unwrap_or(if cfg!(any(feature = "ssr", feature = "hydrate")) {
        UiTransportPath::NativeServer
    } else {
        UiTransportPath::Graphql
    })
}

pub async fn fetch_overview(
    path: UiTransportPath,
    request: BackupOverviewRequest,
    token: Option<String>,
    tenant: Option<String>,
    locale: Option<String>,
) -> Result<BackupOverview, BackupReadError> {
    match path {
        UiTransportPath::Graphql => graphql_adapter::fetch(request, token, tenant, locale).await,
        UiTransportPath::NativeServer => native_server_adapter::backup_overview_native(request)
            .await
            .map_err(|_| BackupReadError::Unavailable)?,
    }
}
