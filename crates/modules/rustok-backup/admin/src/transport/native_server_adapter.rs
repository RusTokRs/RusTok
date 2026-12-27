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
