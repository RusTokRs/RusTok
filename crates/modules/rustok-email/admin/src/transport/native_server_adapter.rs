use crate::model::SettingsSnapshot;
use leptos::prelude::*;

#[server(prefix = "/api/fn", endpoint = "admin/email-settings")]
pub(super) async fn email_settings_native(
    expected_tenant: String,
    expected_actor: String,
) -> Result<SettingsSnapshot, ServerFnError> {
    use rustok_api::{AuthContext, HostRuntimeContext, TenantContext, has_effective_permission};
    use rustok_email::ports::EmailAdminSettingsSnapshot;

    let auth = leptos_axum::extract::<AuthContext>()
        .await
        .map_err(|_| ServerFnError::new("Email admin authentication required"))?;
    let tenant = leptos_axum::extract::<TenantContext>()
        .await
        .map_err(|_| ServerFnError::new("Email admin tenant required"))?;
    if !tenant.matches_actor(&auth)
        || tenant.slug != expected_tenant
        || auth.user_id.to_string() != expected_actor
        || !has_effective_permission(&auth.permissions, &rustok_api::Permission::SETTINGS_READ)
    {
        return Err(ServerFnError::new("Email admin access is denied"));
    }
    use_context::<HostRuntimeContext>()
        .and_then(|runtime| runtime.shared_get::<EmailAdminSettingsSnapshot>())
        .map(Into::into)
        .ok_or_else(|| ServerFnError::new("Email settings provider unavailable"))
}
