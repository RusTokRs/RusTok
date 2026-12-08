use crate::model::SettingsSnapshot;
use leptos::prelude::*;

#[cfg(feature = "ssr")]
async fn email_admin_scope(
    expected_tenant: &str,
    expected_actor: &str,
    permission: rustok_api::Permission,
) -> Result<
    (
        rustok_email::ports::SharedEmailAdminSettings,
        rustok_api::AuthContext,
    ),
    ServerFnError,
> {
    use rustok_api::{AuthContext, HostRuntimeContext, TenantContext, has_effective_permission};
    use rustok_email::ports::SharedEmailAdminSettings;

    let auth = leptos_axum::extract::<AuthContext>()
        .await
        .map_err(|_| ServerFnError::new("Email admin authentication required"))?;
    let tenant = leptos_axum::extract::<TenantContext>()
        .await
        .map_err(|_| ServerFnError::new("Email admin tenant required"))?;
    if auth.tenant_id != tenant.id
        || tenant.slug != expected_tenant
        || auth.user_id.to_string() != expected_actor
        || !has_effective_permission(&auth.permissions, &permission)
    {
        return Err(ServerFnError::new("Email admin access is denied"));
    }
    let owner = use_context::<HostRuntimeContext>()
        .and_then(|runtime| runtime.shared_get::<SharedEmailAdminSettings>())
        .ok_or_else(|| ServerFnError::new("Email settings provider unavailable"))?;
    Ok((owner, auth))
}

#[cfg(feature = "ssr")]
fn snapshot(value: rustok_email::ports::EmailAdminSettingsSnapshot) -> SettingsSnapshot {
    SettingsSnapshot {
        settings: value.settings.to_string(),
        schema_version: value.schema_version,
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/email-settings")]
pub(super) async fn email_settings_native(
    expected_tenant: String,
    expected_actor: String,
) -> Result<SettingsSnapshot, ServerFnError> {
    let (owner, auth) = email_admin_scope(
        &expected_tenant,
        &expected_actor,
        rustok_api::Permission::SETTINGS_READ,
    )
    .await?;
    owner
        .0
        .read(auth.tenant_id)
        .await
        .map(snapshot)
        .map_err(|_| ServerFnError::new("Unable to read email settings"))
}

#[server(prefix = "/api/fn", endpoint = "admin/save-email-settings")]
pub(super) async fn save_email_settings_native(
    expected_tenant: String,
    expected_actor: String,
    settings: String,
    revision: i32,
) -> Result<SettingsSnapshot, ServerFnError> {
    let (owner, auth) = email_admin_scope(
        &expected_tenant,
        &expected_actor,
        rustok_api::Permission::SETTINGS_MANAGE,
    )
    .await?;
    let settings = serde_json::from_str(&settings)
        .map_err(|_| ServerFnError::new("Invalid email settings"))?;
    owner
        .0
        .write(auth.tenant_id, auth.user_id, settings, revision)
        .await
        .map(snapshot)
        .map_err(|_| ServerFnError::new("Unable to save email settings; reload before retrying"))
}
