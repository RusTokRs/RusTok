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

use rustok_backup_ports::{
    BackupManualCaptureError, BackupManualCaptureRequest, BackupManualCaptureSettings,
    BackupManualCaptureStatus, ManualCaptureState,
    graphql::{validate_manual_settings, validate_manual_status},
};
use uuid::Uuid;

pub async fn fetch_manual_settings(
    path: UiTransportPath,
    token: Option<String>,
    tenant: Option<String>,
    locale: Option<String>,
) -> Result<BackupManualCaptureSettings, BackupManualCaptureError> {
    match path {
        UiTransportPath::Graphql => graphql_adapter::manual_settings(token, tenant, locale).await,
        UiTransportPath::NativeServer => validate_manual_settings(
            native_server_adapter::backup_manual_settings_native()
                .await
                .map_err(|_| BackupManualCaptureError::Unavailable)??,
        ),
    }
}
pub async fn request_manual(
    path: UiTransportPath,
    request: BackupManualCaptureRequest,
    token: Option<String>,
    tenant: Option<String>,
    locale: Option<String>,
) -> Result<BackupManualCaptureStatus, BackupManualCaptureError> {
    request.validate()?;
    match path {
        UiTransportPath::Graphql => {
            graphql_adapter::manual_request(request, token, tenant, locale).await
        }
        UiTransportPath::NativeServer => validate_manual_status(
            native_server_adapter::backup_manual_request_native(request.clone())
                .await
                .map_err(|_| BackupManualCaptureError::Unavailable)??,
            request.request_id,
            Some(request.vault_id),
        ),
    }
}

pub async fn fetch_manual_status(
    path: UiTransportPath,
    id: Uuid,
    vault: Option<Uuid>,
    token: Option<String>,
    tenant: Option<String>,
    locale: Option<String>,
) -> Result<BackupManualCaptureStatus, BackupManualCaptureError> {
    if id.is_nil() {
        return Err(BackupManualCaptureError::InvalidRequest);
    }
    match path {
        UiTransportPath::Graphql => {
            graphql_adapter::manual_status(id, vault, token, tenant, locale).await
        }
        UiTransportPath::NativeServer => validate_manual_status(
            native_server_adapter::backup_manual_status_native(id)
                .await
                .map_err(|_| BackupManualCaptureError::Unavailable)??,
            id,
            vault,
        ),
    }
}

pub async fn cancel_manual(
    path: UiTransportPath,
    id: Uuid,
    vault: Option<Uuid>,
    token: Option<String>,
    tenant: Option<String>,
    locale: Option<String>,
) -> Result<BackupManualCaptureStatus, BackupManualCaptureError> {
    if id.is_nil() {
        return Err(BackupManualCaptureError::InvalidRequest);
    }
    let observed = match path {
        UiTransportPath::Graphql => {
            graphql_adapter::manual_cancel(id, vault, token, tenant, locale).await?
        }
        UiTransportPath::NativeServer => validate_manual_status(
            native_server_adapter::backup_manual_cancel_native(id)
                .await
                .map_err(|_| BackupManualCaptureError::Unavailable)??,
            id,
            vault,
        )?,
    };
    if observed.state != ManualCaptureState::Cancelled {
        return Err(BackupManualCaptureError::Unavailable);
    }
    Ok(observed)
}

use rustok_backup_ports::{
    BackupRestoreReview, BackupRestoreReviewError, valid_archive_digest, validate_restore_review,
};

pub async fn fetch_restore_review(
    path: UiTransportPath,
    digest: String,
    token: Option<String>,
    tenant: Option<String>,
    locale: Option<String>,
) -> Result<BackupRestoreReview, BackupRestoreReviewError> {
    if !valid_archive_digest(&digest) {
        return Err(BackupRestoreReviewError::InvalidRequest);
    }
    match path {
        UiTransportPath::Graphql => {
            graphql_adapter::restore_review(digest, token, tenant, locale).await
        }
        UiTransportPath::NativeServer => validate_restore_review(
            native_server_adapter::backup_restore_review_native(digest.clone())
                .await
                .map_err(|_| BackupRestoreReviewError::Unavailable)??,
            &digest,
        ),
    }
}
