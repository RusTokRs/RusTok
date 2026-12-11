use crate::model::{ReplaceSiteLanguagesInput, SiteLanguagePolicy, SiteLanguageSaveOutcome};
#[cfg(feature = "ssr")]
use crate::model::{SiteLanguage, SiteLanguageScope};
use leptos::prelude::*;

#[server(
    prefix = "/api/fn",
    endpoint = "tenant/languages",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
pub async fn site_languages() -> Result<SiteLanguagePolicy, ServerFnError> {
    let (runtime, context, scope, can_manage) = authorized_context(false).await?;
    use rustok_tenant::{TenantLocalePolicyPort, TenantService};
    let policy = TenantService::new(runtime.db_clone())
        .read_locale_policy(context)
        .await
        .map_err(public_error)?;
    Ok(to_view(policy, scope, can_manage))
}

#[server(
    prefix = "/api/fn",
    endpoint = "tenant/languages/replace",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
pub async fn replace_site_languages(
    input: ReplaceSiteLanguagesInput,
) -> Result<SiteLanguageSaveOutcome, ServerFnError> {
    use rustok_api::PortErrorKind;
    use rustok_core::events::TransactionalEventBus;
    use rustok_tenant::{
        ReplaceTenantLocalePolicyRequest, TenantLocale, TenantLocalePolicyEntry, TenantService,
    };

    let Ok((runtime, context, scope, _)) = authorized_context(true).await else {
        return Ok(SiteLanguageSaveOutcome::Rejected(
            "Site language access is denied".to_string(),
        ));
    };
    if input.scope != scope {
        return Ok(SiteLanguageSaveOutcome::Rejected(
            "Site language access is denied".to_string(),
        ));
    }
    if input.idempotency_key.is_nil() || input.languages.len() > 100 {
        return Ok(SiteLanguageSaveOutcome::Rejected(
            "Invalid site languages request".to_string(),
        ));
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
        .collect::<Result<Vec<_>, _>>();
    let Ok(locales) = locales else {
        return Ok(SiteLanguageSaveOutcome::Rejected(
            "Invalid language code".to_string(),
        ));
    };
    let bus = runtime
        .shared_get::<TransactionalEventBus>()
        .ok_or_else(|| ServerFnError::new("Site language management is temporarily unavailable"))?;
    let result = TenantService::with_event_bus(runtime.db_clone(), bus)
        .replace_locale_policy(
            context.with_idempotency_key(key),
            ReplaceTenantLocalePolicyRequest {
                expected_revision: input.expected_revision,
                locales,
            },
        )
        .await;
    match result {
        Ok(_) => Ok(SiteLanguageSaveOutcome::Saved),
        Err(error)
            if matches!(
                error.kind,
                PortErrorKind::Validation | PortErrorKind::Conflict
            ) =>
        {
            Ok(SiteLanguageSaveOutcome::Rejected(format!(
                "{} ({})",
                error.message, error.code
            )))
        }
        Err(error) => Err(public_error(error)),
    }
}

#[cfg(feature = "ssr")]
async fn authorized_context(
    write: bool,
) -> Result<
    (
        rustok_api::HostRuntimeContext,
        rustok_api::PortContext,
        SiteLanguageScope,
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
    let can_manage = !auth.session_id.is_nil()
        && has_any_effective_permission(&auth.permissions, &[Permission::TENANTS_MANAGE]);
    let can_read = has_any_effective_permission(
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
    let scope = SiteLanguageScope {
        tenant_id: tenant.id,
        actor_id: auth.user_id,
        session_id: auth.session_id,
    };
    Ok((
        expect_context::<HostRuntimeContext>(),
        context,
        scope,
        can_manage,
    ))
}

#[cfg(feature = "ssr")]
fn to_view(
    policy: rustok_tenant::TenantLocalePolicyProjection,
    scope: SiteLanguageScope,
    can_manage: bool,
) -> SiteLanguagePolicy {
    SiteLanguagePolicy {
        scope,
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
    tracing::warn!(code = %error.code, "Tenant locale policy operation failed");
    ServerFnError::new("Site language management is temporarily unavailable")
}
