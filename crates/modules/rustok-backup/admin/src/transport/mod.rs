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

use rustok_backup_ports::{
    BackupScheduleChangeRequest, BackupScheduleError, BackupScheduleReceipt,
    BackupScheduleSettings,
    graphql::{validate_schedule_receipt, validate_schedule_settings},
};

pub async fn fetch_schedule_settings(
    path: UiTransportPath,
    token: Option<String>,
    tenant: Option<String>,
    locale: Option<String>,
) -> Result<BackupScheduleSettings, BackupScheduleError> {
    match path {
        UiTransportPath::Graphql => graphql_adapter::schedule_settings(token, tenant, locale).await,
        UiTransportPath::NativeServer => validate_schedule_settings(
            native_server_adapter::backup_schedule_settings_native()
                .await
                .map_err(|_| BackupScheduleError::Unavailable)??,
        ),
    }
}

pub async fn change_schedule(
    path: UiTransportPath,
    request: BackupScheduleChangeRequest,
    token: Option<String>,
    tenant: Option<String>,
    locale: Option<String>,
) -> Result<BackupScheduleReceipt, BackupScheduleError> {
    match path {
        UiTransportPath::Graphql => {
            graphql_adapter::change_schedule(request, token, tenant, locale).await
        }
        UiTransportPath::NativeServer => validate_schedule_receipt(
            native_server_adapter::backup_change_schedule_native(request.clone())
                .await
                .map_err(|_| BackupScheduleError::Unavailable)??,
            &request,
        ),
    }
}
