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
