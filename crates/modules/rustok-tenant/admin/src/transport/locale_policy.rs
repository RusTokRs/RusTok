use leptos::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteLanguage {
    pub locale: String,
    pub name: String,
    pub native_name: String,
    pub is_default: bool,
    pub is_enabled: bool,
    pub fallback_locale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SiteLanguagePolicy {
    pub revision: i64,
    pub can_manage: bool,
    pub languages: Vec<SiteLanguage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplaceSiteLanguagesInput {
    pub expected_revision: i64,
    pub idempotency_key: uuid::Uuid,
    pub languages: Vec<SiteLanguage>,
}

#[server(
    prefix = "/api/fn",
    endpoint = "tenant/languages",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
pub async fn site_languages() -> Result<SiteLanguagePolicy, ServerFnError> {
    let (runtime, context, can_manage) = authorized_context(false).await?;
    use rustok_tenant::{TenantLocalePolicyPort, TenantService};
    let policy = TenantService::new(runtime.db_clone())
        .read_locale_policy(context)
        .await
        .map_err(public_error)?;
    Ok(to_view(policy, can_manage))
}

#[server(
    prefix = "/api/fn",
    endpoint = "tenant/languages/replace",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
pub async fn replace_site_languages(
    input: ReplaceSiteLanguagesInput,
) -> Result<SiteLanguagePolicy, ServerFnError> {
    use rustok_core::events::TransactionalEventBus;
    use rustok_tenant::{
        ReplaceTenantLocalePolicyRequest, TenantLocale, TenantLocalePolicyEntry, TenantService,
    };

    let (runtime, context, _) = authorized_context(true).await?;
    if input.idempotency_key.is_nil() || input.languages.len() > 100 {
        return Err(ServerFnError::new("Invalid site languages request"));
    }
    let key = format!(
        "tenant-admin-languages:{}:{}",
        context.actor.id, input.idempotency_key
    );
    let locales = input
        .languages
        .into_iter()
        .map(
            |language| -> Result<_, rustok_api::locale::LocaleTypeError> {
                Ok(TenantLocalePolicyEntry {
                    locale: TenantLocale::new(&language.locale)?,
                    name: language.name,
                    native_name: language.native_name,
                    is_default: language.is_default,
                    is_enabled: language.is_enabled,
                    fallback_locale: language
                        .fallback_locale
                        .as_deref()
                        .map(TenantLocale::new)
                        .transpose()?,
                })
            },
        )
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| ServerFnError::new("Invalid language code"))?;
    let bus = runtime
        .shared_get::<TransactionalEventBus>()
        .ok_or_else(|| ServerFnError::new("Site language management is temporarily unavailable"))?;
    let policy = TenantService::with_event_bus(runtime.db_clone(), bus)
        .replace_locale_policy(
            context.with_idempotency_key(key),
            ReplaceTenantLocalePolicyRequest {
                expected_revision: input.expected_revision,
                locales,
            },
        )
        .await
        .map_err(public_error)?;
    Ok(to_view(policy, true))
}

#[cfg(feature = "ssr")]
async fn authorized_context(
    write: bool,
) -> Result<
    (
        rustok_api::HostRuntimeContext,
        rustok_api::PortContext,
        bool,
    ),
    ServerFnError,
> {
    use rustok_api::{
        AuthContext, HostRuntimeContext, Permission, PortActor, PortContext, RequestContext,
        TenantContext, has_any_effective_permission,
    };

    let denied = || ServerFnError::new("Site language access is denied");
    let auth = leptos_axum::extract::<AuthContext>()
        .await
        .map_err(|_| denied())?;
    let tenant = leptos_axum::extract::<TenantContext>()
        .await
        .map_err(|_| denied())?;
    let request = leptos_axum::extract::<RequestContext>()
        .await
        .map_err(|_| denied())?;
    let can_manage = has_any_effective_permission(&auth.permissions, &[Permission::TENANTS_MANAGE]);
    let can_read = can_manage
        || has_any_effective_permission(
            &auth.permissions,
            &[Permission::TENANTS_READ, Permission::TENANTS_LIST],
        );
    if auth.user_id.is_nil()
        || !super::native_server_adapter::tenant_admin_scope_matches(auth.tenant_id, tenant.id)
        || tenant.id != request.tenant_id
        || !can_read
        || (write && !can_manage)
    {
        return Err(denied());
    }

    let mut context = PortContext::new(
        tenant.id.to_string(),
        PortActor::user(auth.user_id.to_string()),
        request.locale.as_str(),
        format!("tenant-admin-languages-{}", rustok_core::generate_id()),
    )
    .with_deadline(std::time::Duration::from_secs(5));
    for permission in &auth.permissions {
        context = context.with_claim(permission.to_string());
    }
    Ok((expect_context::<HostRuntimeContext>(), context, can_manage))
}

#[cfg(feature = "ssr")]
fn to_view(
    policy: rustok_tenant::TenantLocalePolicyProjection,
    can_manage: bool,
) -> SiteLanguagePolicy {
    SiteLanguagePolicy {
        revision: policy.revision,
        can_manage,
        languages: policy
            .locales
            .into_iter()
            .map(|locale| SiteLanguage {
                locale: locale.locale.to_string(),
                name: locale.name,
                native_name: locale.native_name,
                is_default: locale.is_default,
                is_enabled: locale.is_enabled,
                fallback_locale: locale.fallback_locale.map(|locale| locale.to_string()),
            })
            .collect(),
    }
}

#[cfg(feature = "ssr")]
fn public_error(error: rustok_api::PortError) -> ServerFnError {
    use rustok_api::PortErrorKind;
    match error.kind {
        PortErrorKind::Validation | PortErrorKind::Conflict => {
            ServerFnError::new(format!("{} ({})", error.message, error.code))
        }
        _ => {
            tracing::warn!(code = %error.code, "Tenant locale policy operation failed");
            ServerFnError::new("Site language management is temporarily unavailable")
        }
    }
}
