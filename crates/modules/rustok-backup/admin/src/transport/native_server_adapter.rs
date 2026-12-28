use crate::model::{BackupOverview, BackupOverviewRequest, BackupReadError};
use leptos::{server, server_fn::ServerFnError};

#[server(prefix = "/api/fn", endpoint = "backup/overview", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
pub async fn backup_overview_native(
    request: BackupOverviewRequest,
) -> Result<Result<BackupOverview, BackupReadError>, ServerFnError> {
    // Owner checks the current host middleware scope before accessing config.
    // Do not pass an actor, tenant role, or caller-decoded capability.
    use rustok_backup_ports::BackupReadPort;
    Ok(rustok_backup::BackupReader.overview(request).await)
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn native_overview_requires_real_host_scope() {
        assert_eq!(
            backup_overview_native(BackupOverviewRequest {
                after: None,
                limit: 25
            })
            .await
            .unwrap(),
            Err(BackupReadError::Forbidden)
        );
        assert_eq!(
            backup_restore_review_native("a".repeat(64)).await.unwrap(),
            Err(BackupRestoreReviewError::Forbidden)
        );
    }
}

use rustok_backup_ports::{
    BackupScheduleChangeRequest, BackupScheduleError, BackupScheduleReceipt, BackupScheduleSettings,
};

#[server(prefix = "/api/fn", endpoint = "backup/schedule-settings", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
pub async fn backup_schedule_settings_native()
-> Result<Result<BackupScheduleSettings, BackupScheduleError>, ServerFnError> {
    use rustok_backup_ports::BackupSchedulePort;
    Ok(rustok_backup::BackupScheduleManager.settings().await)
}

#[server(prefix = "/api/fn", endpoint = "backup/change-schedule", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
pub async fn backup_change_schedule_native(
    request: BackupScheduleChangeRequest,
) -> Result<Result<BackupScheduleReceipt, BackupScheduleError>, ServerFnError> {
    use rustok_backup_ports::BackupSchedulePort;
    Ok(rustok_backup::BackupScheduleManager
        .change_schedule(request)
        .await)
}

#[cfg(all(test, feature = "ssr"))]
#[tokio::test]
async fn schedule_native_refuses_missing_manage_scope() {
    assert_eq!(
        backup_schedule_settings_native().await.unwrap(),
        Err(BackupScheduleError::Forbidden)
    );
    assert_eq!(
        backup_change_schedule_native(BackupScheduleChangeRequest {
            request_id: uuid::Uuid::new_v4(),
            expected_revision: "0".into(),
            enabled: false,
            first_due_epoch: "1".into(),
            interval_hours: 24,
            vault_id: uuid::Uuid::new_v4(),
        })
        .await
        .unwrap(),
        Err(BackupScheduleError::Forbidden)
    );
}

use rustok_backup_ports::{
    BackupManualCaptureError, BackupManualCaptureRequest, BackupManualCaptureSettings,
    BackupManualCaptureStatus,
};
use uuid::Uuid;

#[server(prefix = "/api/fn", endpoint = "backup/manual-capture-settings", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
pub async fn backup_manual_settings_native()
-> Result<Result<BackupManualCaptureSettings, BackupManualCaptureError>, ServerFnError> {
    use rustok_backup_ports::BackupManualCapturePort;
    Ok(rustok_backup::BackupManualCaptureManager
        .manual_settings()
        .await)
}

#[server(prefix = "/api/fn", endpoint = "backup/manual-capture-request", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
pub async fn backup_manual_request_native(
    request: BackupManualCaptureRequest,
) -> Result<Result<BackupManualCaptureStatus, BackupManualCaptureError>, ServerFnError> {
    use rustok_backup_ports::BackupManualCapturePort;
    Ok(rustok_backup::BackupManualCaptureManager
        .request_capture(request)
        .await)
}

#[server(prefix = "/api/fn", endpoint = "backup/manual-capture-status", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
pub async fn backup_manual_status_native(
    request_id: Uuid,
) -> Result<Result<BackupManualCaptureStatus, BackupManualCaptureError>, ServerFnError> {
    use rustok_backup_ports::BackupManualCapturePort;
    Ok(rustok_backup::BackupManualCaptureManager
        .capture_status(request_id)
        .await)
}

#[server(prefix = "/api/fn", endpoint = "backup/manual-capture-cancel", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
pub async fn backup_manual_cancel_native(
    request_id: Uuid,
) -> Result<Result<BackupManualCaptureStatus, BackupManualCaptureError>, ServerFnError> {
    use rustok_backup_ports::BackupManualCapturePort;
    Ok(rustok_backup::BackupManualCaptureManager
        .cancel_capture(request_id)
        .await)
}

#[cfg(all(test, feature = "ssr"))]
#[tokio::test]
async fn manual_native_refuses_missing_manage_scope() {
    let id = Uuid::new_v4();
    assert_eq!(
        backup_manual_settings_native().await.unwrap(),
        Err(BackupManualCaptureError::Forbidden)
    );
    assert_eq!(
        backup_manual_request_native(BackupManualCaptureRequest {
            request_id: id,
            vault_id: Uuid::new_v4()
        })
        .await
        .unwrap(),
        Err(BackupManualCaptureError::Forbidden)
    );
    assert_eq!(
        backup_manual_status_native(id).await.unwrap(),
        Err(BackupManualCaptureError::Forbidden)
    );
    assert_eq!(
        backup_manual_cancel_native(id).await.unwrap(),
        Err(BackupManualCaptureError::Forbidden)
    );
}

use rustok_backup_ports::{BackupRestoreReview, BackupRestoreReviewError};

#[server(prefix = "/api/fn", endpoint = "backup/restore-review", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
pub async fn backup_restore_review_native(
    archive_sha256: String,
) -> Result<Result<BackupRestoreReview, BackupRestoreReviewError>, ServerFnError> {
    use rustok_api::{HostAuthority, current_host_authority};
    use rustok_backup_ports::BackupRestoreReviewPort;
    if !current_host_authority().is_some_and(|authority| authority.allows(HostAuthority::Read)) {
        return Ok(Err(BackupRestoreReviewError::Forbidden));
    }
    // The existing mounted server-function router supplies the actual registry.
    let Some(registry) = leptos::prelude::use_context::<rustok_core::ModuleRegistry>() else {
        return Ok(Err(BackupRestoreReviewError::Unavailable));
    };
    Ok(rustok_backup::BackupRestoreReader::new(registry)
        .review_restore(archive_sha256)
        .await)
}
