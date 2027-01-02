use axum::{
    Extension, Json,
    extract::{Path, Query, State},
    http::StatusCode,
    response::Response,
    routing::{delete, get, patch, post},
};
use rustok_api::{Permission, has_effective_permission};
use rustok_channel::{
    AvailableChannelOauthAppItem, BindChannelOauthAppRequest, BindingExpectation,
    ChannelBootstrapRequest, ChannelBootstrapResponse, ChannelResponse, ChannelService,
    ChannelTargetResponse, CreateChannelRequest, CreateChannelTargetRequest,
    ReorderChannelResolutionRulesInput, ReorderResolutionRulesRequest, SetChannelActiveRequest,
    TargetEditState, UpdateChannelRequest, UpdateChannelTargetRequest, create_channel_input,
    create_resolution_policy_set_input, create_resolution_rule_input, update_resolution_rule_input,
};
use rustok_web::json_response;
use uuid::Uuid;

use crate::context::OptionalChannel;
use crate::error::{Error, Result, http_error};
use crate::extractors::{auth::CurrentUser, tenant::CurrentTenant};
use crate::middleware::channel::invalidate_tenant_channel_cache;
use crate::services::server_runtime_context::ServerRuntimeContext;

async fn bootstrap(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    resolved_locale: Option<Extension<rustok_api::ResolvedRequestLocale>>,
    site_locales: Option<Extension<rustok_api::SiteLocaleAdmission>>,
    current: CurrentUser,
    OptionalChannel(current_channel): OptionalChannel,
    Query(request): Query<ChannelBootstrapRequest>,
) -> Result<Response> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %current.user.id,
        current_channel_id = ?current_channel.as_ref().map(|c| c.id),
        "Handling channel bootstrap request"
    );

    ensure_channel_manage_access(tenant.id, &current)?;

    let service = ChannelService::new(ctx.db_clone())
        .with_oauth_reference(ctx.shared_get())
        .with_name_fallback_locale(channel_site_default(&site_locales));
    let service = match &resolved_locale {
        Some(Extension(resolved)) => service.with_effective_locale(channel_write_locale(resolved)?),
        None => service,
    };
    let catalog = service
        .read_admin_catalog(tenant.id, request)
        .await
        .map_err(map_channel_error)?;

    let oauth_reader = ctx
        .shared_get::<rustok_auth_ports::SharedOAuthApplicationReadPort>()
        .ok_or_else(|| {
            map_channel_error(rustok_channel::ChannelError::OAuthReferenceUnavailable)
        })?;
    let directory = oauth_reader
        .read_active_oauth_application_options(
            tenant.id,
            resolved_locale
                .as_ref()
                .map(|Extension(resolved)| resolved.effective_locale.as_str()),
            Some(
                site_locales
                    .as_ref()
                    .map_or(tenant.default_locale.as_str(), |policy| {
                        policy.default_locale()
                    }),
            ),
        )
        .await
        .map_err(map_oauth_read_error)?;
    directory
        .verify_scope(tenant.id)
        .map_err(map_oauth_read_error)?;
    let mut oauth_apps = directory
        .options
        .into_iter()
        .map(|app| AvailableChannelOauthAppItem {
            id: app.id,
            name: app.name.clone(),
            slug: app.slug.clone(),
            app_type: app.app_type.clone(),
            is_active: app.is_active,
        })
        .collect::<Vec<_>>();
    oauth_apps.sort_by(|left, right| left.slug.cmp(&right.slug));

    Ok(json_response(ChannelBootstrapResponse::<
        crate::context::ChannelContext,
    > {
        current_channel,
        channels: catalog.channels,
        channel_page: catalog.channel_page,
        policy_sets: catalog.policy_sets,
        policy_page: catalog.policy_page,
        channel_options: catalog.channel_options,
        legacy_names: catalog.legacy_names,
        exact_names: catalog.exact_names,
        oauth_apps,
    }))
}

fn channel_site_default(
    site_locales: &Option<Extension<rustok_api::SiteLocaleAdmission>>,
) -> Option<rustok_api::TenantLocale> {
    site_locales
        .as_deref()
        .and_then(rustok_api::SiteLocaleAdmission::default_tenant_locale)
}

fn channel_write_locale(
    resolved: &rustok_api::ResolvedRequestLocale,
) -> Result<rustok_api::RuntimeLocale> {
    rustok_api::RuntimeLocale::new(&resolved.effective_locale)
        .map_err(|error| Error::BadRequest(error.to_string()))
}

async fn create_channel(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    current: CurrentUser,
    Extension(resolved_locale): Extension<rustok_api::ResolvedRequestLocale>,
    site_locales: Option<Extension<rustok_api::SiteLocaleAdmission>>,
    Json(mut input): Json<CreateChannelRequest>,
) -> Result<Response> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %current.user.id,
        slug_len = input.slug.len(),
        "Handling create channel request"
    );

    ensure_channel_manage_access(tenant.id, &current)?;

    input.slug = input.slug.trim().to_string();
    input.name = input.name.trim().to_string();
    if input.slug.is_empty() || input.name.is_empty() {
        return Err(Error::BadRequest(
            "Channel slug and name must not be empty".to_string(),
        ));
    }

    let service = ChannelService::for_mutation(ctx.db_clone(), ctx.shared_get())
        .with_oauth_reference(ctx.shared_get())
        .with_name_fallback_locale(channel_site_default(&site_locales))
        .with_effective_locale(channel_write_locale(&resolved_locale)?);
    let expected_locale = input.expected_name_locale.take();
    let channel = service
        .create_channel_with_name_locale(
            create_channel_input(tenant.id, input),
            expected_locale.as_deref(),
        )
        .await
        .map_err(map_channel_error)?;
    invalidate_channel_resolution_cache(&ctx, tenant.id).await;

    Ok(json_response(channel))
}

/// Renames a channel or replaces its settings.
///
/// The slug is immutable: consumers and persisted visibility relations use it as
/// the channel identity, so a rename would silently break stored references.
async fn update_channel(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    current: CurrentUser,
    Extension(resolved_locale): Extension<rustok_api::ResolvedRequestLocale>,
    site_locales: Option<Extension<rustok_api::SiteLocaleAdmission>>,
    Path(channel_id): Path<Uuid>,
    Json(input): Json<UpdateChannelRequest>,
) -> Result<Response> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %current.user.id,
        channel_id = %channel_id,
        "Handling update channel request"
    );

    ensure_channel_manage_access(tenant.id, &current)?;
    ensure_channel_belongs_to_tenant(&ctx, tenant.id, channel_id).await?;

    let service = ChannelService::for_mutation(ctx.db_clone(), ctx.shared_get())
        .with_oauth_reference(ctx.shared_get())
        .with_name_fallback_locale(channel_site_default(&site_locales))
        .with_effective_locale(channel_write_locale(&resolved_locale)?);
    let edit = input.name_edit.clone();
    let channel = service
        .update_channel_with_name_edit(tenant.id, channel_id, input.into(), edit.as_ref())
        .await
        .map_err(map_channel_error)?;
    invalidate_channel_resolution_cache(&ctx, tenant.id).await;

    Ok(json_response(channel))
}

/// Revisioned Channel publication language policy; this is not a generic settings write.
async fn replace_channel_locale_policy(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    current: CurrentUser,
    Path(channel_id): Path<Uuid>,
    Json(request): Json<rustok_channel_ports::ReplaceChannelLocalePolicy>,
) -> Result<Response> {
    use rustok_api::{PortActor, PortContext, PortErrorKind};
    use rustok_channel_ports::{CHANNEL_LOCALE_POLICY_WRITE_CLAIM, SharedChannelLocalePolicyPort};
    ensure_channel_manage_access(tenant.id, &current)?;
    if !current.principal_kind.is_direct_user() {
        return Err(forbidden_error(
            "A direct operator must configure Channel languages",
        ));
    }
    let provider = ctx
        .shared_get::<Option<SharedChannelLocalePolicyPort>>()
        .unwrap_or_else(|| ctx.shared_get::<SharedChannelLocalePolicyPort>())
        .ok_or_else(|| Error::Message("Selected Channel language provider unavailable".into()))?;
    let context = PortContext::new(
        tenant.id.to_string(),
        PortActor::user(current.user.id.to_string()),
        &tenant.default_locale,
        Uuid::new_v4().to_string(),
    )
    .with_claim(CHANNEL_LOCALE_POLICY_WRITE_CLAIM)
    .with_deadline(std::time::Duration::from_secs(5));
    let proof = provider
        .replace_publication_locale_policy(context, channel_id, request.clone())
        .await
        .map_err(|error| match error.kind {
            PortErrorKind::Validation => Error::BadRequest(error.message),
            PortErrorKind::Conflict => Error::Conflict(error.message),
            PortErrorKind::NotFound => Error::NotFound,
            PortErrorKind::Forbidden => forbidden_error(&error.message),
            _ => Error::Message("Channel language settings unavailable".into()),
        })?;
    proof
        .verify_replacement(tenant.id, channel_id, &request)
        .map_err(|_| Error::Message("Channel language write proof mismatch".into()))?;
    invalidate_channel_resolution_cache(&ctx, tenant.id).await;
    Ok(json_response(proof))
}

/// Activates or deactivates a channel.
///
/// Deactivating the tenant default promotes the oldest remaining active channel,
/// so the tenant keeps a resolvable default without a manual repair step.
async fn set_channel_active(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    current: CurrentUser,
    Extension(resolved_locale): Extension<rustok_api::ResolvedRequestLocale>,
    site_locales: Option<Extension<rustok_api::SiteLocaleAdmission>>,
    Path(channel_id): Path<Uuid>,
    Json(input): Json<SetChannelActiveRequest>,
) -> Result<Response> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %current.user.id,
        channel_id = %channel_id,
        is_active = input.is_active,
        "Handling channel activation request"
    );

    ensure_channel_manage_access(tenant.id, &current)?;
    ensure_channel_belongs_to_tenant(&ctx, tenant.id, channel_id).await?;

    let service = ChannelService::for_mutation(ctx.db_clone(), ctx.shared_get())
        .with_oauth_reference(ctx.shared_get())
        .with_name_fallback_locale(channel_site_default(&site_locales))
        .with_effective_locale(channel_write_locale(&resolved_locale)?);
    let channel = service
        .set_channel_active(tenant.id, channel_id, input.is_active)
        .await
        .map_err(map_channel_error)?;
    invalidate_channel_resolution_cache(&ctx, tenant.id).await;

    Ok(json_response(channel))
}

/// Deletes a channel and everything that pointed at it.
///
/// Targets, module bindings, OAuth app bindings and resolution rules are removed
/// by cascading foreign keys; the index tombstones the channel so replicas and the
/// Sales Channel Index bridge converge on the deletion.
async fn delete_channel(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    current: CurrentUser,
    Extension(resolved_locale): Extension<rustok_api::ResolvedRequestLocale>,
    site_locales: Option<Extension<rustok_api::SiteLocaleAdmission>>,
    Path(channel_id): Path<Uuid>,
) -> Result<Response> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %current.user.id,
        channel_id = %channel_id,
        "Handling delete channel request"
    );

    ensure_channel_manage_access(tenant.id, &current)?;
    ensure_channel_belongs_to_tenant(&ctx, tenant.id, channel_id).await?;

    let service = ChannelService::for_mutation(ctx.db_clone(), ctx.shared_get())
        .with_oauth_reference(ctx.shared_get())
        .with_name_fallback_locale(channel_site_default(&site_locales))
        .with_effective_locale(channel_write_locale(&resolved_locale)?);
    let channel = service
        .delete_channel(tenant.id, channel_id)
        .await
        .map_err(map_channel_error)?;
    invalidate_channel_resolution_cache(&ctx, tenant.id).await;

    Ok(json_response(channel))
}

async fn create_target(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    current: CurrentUser,
    Path(channel_id): Path<Uuid>,
    Json(request): Json<CreateChannelTargetRequest>,
) -> Result<Response> {
    let mut input = request.input;
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %current.user.id,
        channel_id = %channel_id,
        target_type_len = input.target_type.len(),
        "Handling create channel target request"
    );

    ensure_channel_manage_access(tenant.id, &current)?;
    ensure_channel_belongs_to_tenant(&ctx, tenant.id, channel_id).await?;

    input.target_type = input.target_type.trim().to_string();
    input.value = input.value.trim().to_string();
    if input.target_type.is_empty() || input.value.is_empty() {
        return Err(Error::BadRequest(
            "Target target_type and value must not be empty".to_string(),
        ));
    }

    let service = ChannelService::new(ctx.db_clone()).with_oauth_reference(ctx.shared_get());
    let target: ChannelTargetResponse = service
        .add_target_for_tenant_checked(tenant.id, channel_id, input, request.expected)
        .await
        .map_err(map_channel_error)?;
    invalidate_channel_resolution_cache(&ctx, tenant.id).await;

    Ok(json_response(target))
}

async fn set_default_channel(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    current: CurrentUser,
    Extension(resolved_locale): Extension<rustok_api::ResolvedRequestLocale>,
    site_locales: Option<Extension<rustok_api::SiteLocaleAdmission>>,
    Path(channel_id): Path<Uuid>,
) -> Result<Response> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %current.user.id,
        channel_id = %channel_id,
        "Handling set default channel request"
    );

    ensure_channel_manage_access(tenant.id, &current)?;
    ensure_channel_belongs_to_tenant(&ctx, tenant.id, channel_id).await?;

    let service = ChannelService::for_mutation(ctx.db_clone(), ctx.shared_get())
        .with_oauth_reference(ctx.shared_get())
        .with_name_fallback_locale(channel_site_default(&site_locales))
        .with_effective_locale(channel_write_locale(&resolved_locale)?);
    let channel = service
        .set_default_channel_for_tenant(tenant.id, channel_id)
        .await
        .map_err(map_channel_error)?;
    invalidate_channel_resolution_cache(&ctx, tenant.id).await;

    Ok(json_response(channel))
}

async fn update_target(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    current: CurrentUser,
    Path((channel_id, target_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<UpdateChannelTargetRequest>,
) -> Result<Response> {
    let mut input = request.input;
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %current.user.id,
        channel_id = %channel_id,
        target_id = %target_id,
        "Handling update channel target request"
    );

    ensure_channel_manage_access(tenant.id, &current)?;
    ensure_channel_belongs_to_tenant(&ctx, tenant.id, channel_id).await?;

    input.target_type = input.target_type.trim().to_string();
    input.value = input.value.trim().to_string();
    if input.target_type.is_empty() || input.value.is_empty() {
        return Err(Error::BadRequest(
            "Target target_type and value must not be empty".to_string(),
        ));
    }

    let service = ChannelService::for_mutation(ctx.db_clone(), ctx.shared_get())
        .with_oauth_reference(ctx.shared_get());
    let target: ChannelTargetResponse = service
        .update_target_for_tenant_checked(tenant.id, channel_id, target_id, input, request.expected)
        .await
        .map_err(map_channel_error)?;
    invalidate_channel_resolution_cache(&ctx, tenant.id).await;

    Ok(json_response(target))
}

async fn delete_target(
    state: State<ServerRuntimeContext>,
    tenant: CurrentTenant,
    current: CurrentUser,
    path: Path<(Uuid, Uuid)>,
) -> Result<Response> {
    delete_target_with_expectation(state, tenant, current, path, None).await
}

async fn delete_target_observed(
    state: State<ServerRuntimeContext>,
    tenant: CurrentTenant,
    current: CurrentUser,
    path: Path<(Uuid, Uuid)>,
    Json(expected): Json<TargetEditState>,
) -> Result<Response> {
    delete_target_with_expectation(state, tenant, current, path, Some(expected)).await
}

async fn delete_target_with_expectation(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    current: CurrentUser,
    Path((channel_id, target_id)): Path<(Uuid, Uuid)>,
    expected: Option<TargetEditState>,
) -> Result<Response> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %current.user.id,
        channel_id = %channel_id,
        target_id = %target_id,
        "Handling delete channel target request"
    );

    ensure_channel_manage_access(tenant.id, &current)?;
    ensure_channel_belongs_to_tenant(&ctx, tenant.id, channel_id).await?;

    let service = ChannelService::for_mutation(ctx.db_clone(), ctx.shared_get())
        .with_oauth_reference(ctx.shared_get());
    let target: ChannelTargetResponse = service
        .delete_target_for_tenant_checked(tenant.id, channel_id, target_id, expected)
        .await
        .map_err(map_channel_error)?;
    invalidate_channel_resolution_cache(&ctx, tenant.id).await;

    Ok(json_response(target))
}

/// Old clients must receive an explicit retirement response, not a successful
/// no-op or an opportunity to mutate inherited module policy.
async fn retired_channel_module_binding(
    CurrentTenant(tenant): CurrentTenant,
    current: CurrentUser,
) -> Result<Response> {
    ensure_channel_manage_access(tenant.id, &current)?;
    Err(http_error(rustok_web::HttpError::new(
        StatusCode::GONE,
        "channel_module_binding_retired",
        "Manage module availability through Module Manager or Tenant",
    )))
}

async fn bind_oauth_app(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    current: CurrentUser,
    Path(channel_id): Path<Uuid>,
    Json(request): Json<BindChannelOauthAppRequest>,
) -> Result<Response> {
    let input = request.input;
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %current.user.id,
        channel_id = %channel_id,
        oauth_app_id = %input.oauth_app_id,
        "Handling bind oauth app to channel request"
    );

    ensure_channel_manage_access(tenant.id, &current)?;
    ensure_channel_belongs_to_tenant(&ctx, tenant.id, channel_id).await?;

    let service = ChannelService::new(ctx.db_clone()).with_oauth_reference(ctx.shared_get());
    let binding = service
        .bind_oauth_app_for_tenant_checked(tenant.id, channel_id, input, request.expected)
        .await
        .map_err(map_channel_error)?;
    invalidate_channel_resolution_cache(&ctx, tenant.id).await;

    Ok(json_response(binding))
}

async fn delete_oauth_app_binding(
    state: State<ServerRuntimeContext>,
    tenant: CurrentTenant,
    current: CurrentUser,
    path: Path<(Uuid, Uuid)>,
) -> Result<Response> {
    delete_oauth_app_binding_with_expectation(state, tenant, current, path, None).await
}

async fn delete_oauth_app_binding_observed(
    state: State<ServerRuntimeContext>,
    tenant: CurrentTenant,
    current: CurrentUser,
    path: Path<(Uuid, Uuid)>,
    Json(expected): Json<BindingExpectation<Option<String>>>,
) -> Result<Response> {
    delete_oauth_app_binding_with_expectation(state, tenant, current, path, Some(expected)).await
}

async fn delete_oauth_app_binding_with_expectation(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    current: CurrentUser,
    Path((channel_id, binding_id)): Path<(Uuid, Uuid)>,
    expected: Option<BindingExpectation<Option<String>>>,
) -> Result<Response> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %current.user.id,
        channel_id = %channel_id,
        binding_id = %binding_id,
        "Handling delete oauth app binding request"
    );

    ensure_channel_manage_access(tenant.id, &current)?;
    ensure_channel_belongs_to_tenant(&ctx, tenant.id, channel_id).await?;

    let service = ChannelService::new(ctx.db_clone()).with_oauth_reference(ctx.shared_get());
    let binding = service
        .revoke_oauth_app_binding_for_tenant_checked(tenant.id, channel_id, binding_id, expected)
        .await
        .map_err(map_channel_error)?;
    invalidate_channel_resolution_cache(&ctx, tenant.id).await;

    Ok(json_response(binding))
}

async fn create_resolution_policy_set(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    current: CurrentUser,
    Extension(resolved_locale): Extension<rustok_api::ResolvedRequestLocale>,
    site_locales: Option<Extension<rustok_api::SiteLocaleAdmission>>,
    Json(mut input): Json<rustok_channel::CreateResolutionPolicySetRequest>,
) -> Result<Response> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %current.user.id,
        slug_len = input.slug.len(),
        "Handling create resolution policy set request"
    );

    ensure_channel_manage_access(tenant.id, &current)?;

    input.slug = input.slug.trim().to_string();
    input.name = input.name.trim().to_string();
    if input.slug.is_empty() || input.name.is_empty() {
        return Err(Error::BadRequest(
            "Policy set slug and name must not be empty".to_string(),
        ));
    }

    let service = ChannelService::new(ctx.db_clone())
        .with_oauth_reference(ctx.shared_get())
        .with_name_fallback_locale(channel_site_default(&site_locales))
        .with_effective_locale(channel_write_locale(&resolved_locale)?);
    let expected_locale = input.expected_name_locale.take();
    let policy_set = service
        .create_resolution_policy_set_with_name_locale(
            create_resolution_policy_set_input(tenant.id, input),
            expected_locale.as_deref(),
        )
        .await
        .map_err(map_channel_error)?;
    invalidate_channel_resolution_cache(&ctx, tenant.id).await;

    Ok(json_response(policy_set))
}

async fn rename_resolution_policy_set(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    current: CurrentUser,
    Extension(resolved_locale): Extension<rustok_api::ResolvedRequestLocale>,
    site_locales: Option<Extension<rustok_api::SiteLocaleAdmission>>,
    Path(policy_set_id): Path<Uuid>,
    Json(input): Json<rustok_channel::RenameResolutionPolicySetRequest>,
) -> Result<Response> {
    ensure_channel_manage_access(tenant.id, &current)?;
    let policy_set = ChannelService::new(ctx.db_clone())
        .with_oauth_reference(ctx.shared_get())
        .with_name_fallback_locale(channel_site_default(&site_locales))
        .with_effective_locale(channel_write_locale(&resolved_locale)?)
        .rename_resolution_policy_set_with_name_edit(
            tenant.id,
            policy_set_id,
            &input.name,
            input.name_edit.as_ref(),
        )
        .await
        .map_err(map_channel_error)?;
    invalidate_channel_resolution_cache(&ctx, tenant.id).await;
    Ok(json_response(policy_set))
}

async fn create_resolution_rule(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    current: CurrentUser,
    Path(policy_set_id): Path<Uuid>,
    Json(input): Json<rustok_channel::CreateResolutionRuleRequest>,
) -> Result<Response> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %current.user.id,
        policy_set_id = %policy_set_id,
        action_channel_id = %input.action_channel_id,
        "Handling create resolution rule request"
    );

    ensure_channel_manage_access(tenant.id, &current)?;
    ensure_policy_set_belongs_to_tenant(&ctx, tenant.id, policy_set_id).await?;
    ensure_channel_belongs_to_tenant(&ctx, tenant.id, input.action_channel_id).await?;

    let service = ChannelService::new(ctx.db_clone()).with_oauth_reference(ctx.shared_get());
    let rule = service
        .create_resolution_rule_for_tenant(
            tenant.id,
            policy_set_id,
            create_resolution_rule_input(input).map_err(map_channel_error)?,
        )
        .await
        .map_err(map_channel_error)?;
    invalidate_channel_resolution_cache(&ctx, tenant.id).await;

    Ok(json_response(rule))
}

async fn update_resolution_rule(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    current: CurrentUser,
    Path((policy_set_id, rule_id)): Path<(Uuid, Uuid)>,
    Json(input): Json<rustok_channel::UpdateResolutionRuleRequest>,
) -> Result<Response> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %current.user.id,
        policy_set_id = %policy_set_id,
        rule_id = %rule_id,
        "Handling update resolution rule request"
    );

    ensure_channel_manage_access(tenant.id, &current)?;
    ensure_policy_set_belongs_to_tenant(&ctx, tenant.id, policy_set_id).await?;

    if let Some(edit) = &input.action_channel_id {
        ensure_channel_belongs_to_tenant(&ctx, tenant.id, edit.value).await?;
    }

    let service = ChannelService::new(ctx.db_clone()).with_oauth_reference(ctx.shared_get());
    let rule = service
        .update_resolution_rule_for_tenant(
            tenant.id,
            policy_set_id,
            rule_id,
            update_resolution_rule_input(input),
        )
        .await
        .map_err(map_channel_error)?;
    invalidate_channel_resolution_cache(&ctx, tenant.id).await;

    Ok(json_response(rule))
}

async fn reorder_resolution_rules(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    current: CurrentUser,
    Path(policy_set_id): Path<Uuid>,
    Json(input): Json<ReorderResolutionRulesRequest>,
) -> Result<Response> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %current.user.id,
        policy_set_id = %policy_set_id,
        rule_count = input.rule_ids.len(),
        "Handling reorder resolution rules request"
    );

    ensure_channel_manage_access(tenant.id, &current)?;
    ensure_policy_set_belongs_to_tenant(&ctx, tenant.id, policy_set_id).await?;

    let service = ChannelService::new(ctx.db_clone()).with_oauth_reference(ctx.shared_get());
    let rules = service
        .reorder_resolution_rules_for_tenant(
            tenant.id,
            policy_set_id,
            ReorderChannelResolutionRulesInput {
                expected_rule_ids: input.expected_rule_ids,
                rule_ids: input.rule_ids,
            },
        )
        .await
        .map_err(map_channel_error)?;
    invalidate_channel_resolution_cache(&ctx, tenant.id).await;

    Ok(json_response(rules))
}

async fn activate_resolution_policy_set(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    current: CurrentUser,
    Extension(resolved_locale): Extension<rustok_api::ResolvedRequestLocale>,
    site_locales: Option<Extension<rustok_api::SiteLocaleAdmission>>,
    Path(policy_set_id): Path<Uuid>,
) -> Result<Response> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %current.user.id,
        policy_set_id = %policy_set_id,
        "Handling activate resolution policy set request"
    );

    ensure_channel_manage_access(tenant.id, &current)?;
    ensure_policy_set_belongs_to_tenant(&ctx, tenant.id, policy_set_id).await?;

    let service = ChannelService::new(ctx.db_clone())
        .with_oauth_reference(ctx.shared_get())
        .with_name_fallback_locale(channel_site_default(&site_locales))
        .with_effective_locale(channel_write_locale(&resolved_locale)?);
    let policy_set = service
        .set_active_resolution_policy_set(policy_set_id)
        .await
        .map_err(map_channel_error)?;
    invalidate_channel_resolution_cache(&ctx, tenant.id).await;

    Ok(json_response(policy_set))
}

async fn delete_resolution_policy_set(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    current: CurrentUser,
    Extension(resolved_locale): Extension<rustok_api::ResolvedRequestLocale>,
    site_locales: Option<Extension<rustok_api::SiteLocaleAdmission>>,
    Path(policy_set_id): Path<Uuid>,
) -> Result<Response> {
    ensure_channel_manage_access(tenant.id, &current)?;
    let service = ChannelService::new(ctx.db_clone())
        .with_oauth_reference(ctx.shared_get())
        .with_name_fallback_locale(channel_site_default(&site_locales))
        .with_effective_locale(channel_write_locale(&resolved_locale)?);
    let policy = service
        .delete_resolution_policy_set(tenant.id, policy_set_id)
        .await
        .map_err(map_channel_error)?;
    invalidate_channel_resolution_cache(&ctx, tenant.id).await;
    Ok(json_response(policy))
}

async fn delete_resolution_rule(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    current: CurrentUser,
    Path((policy_set_id, rule_id)): Path<(Uuid, Uuid)>,
) -> Result<Response> {
    tracing::debug!(
        tenant_id = %tenant.id,
        user_id = %current.user.id,
        policy_set_id = %policy_set_id,
        rule_id = %rule_id,
        "Handling delete resolution rule request"
    );

    ensure_channel_manage_access(tenant.id, &current)?;
    ensure_policy_set_belongs_to_tenant(&ctx, tenant.id, policy_set_id).await?;

    let service = ChannelService::new(ctx.db_clone()).with_oauth_reference(ctx.shared_get());
    let rule = service
        .remove_resolution_rule_for_tenant(tenant.id, policy_set_id, rule_id)
        .await
        .map_err(map_channel_error)?;
    invalidate_channel_resolution_cache(&ctx, tenant.id).await;

    Ok(json_response(rule))
}

/// Authorize from the token's effective permission ceiling, not the user's
/// persisted grants. REST handlers do not install a GraphQL RBAC task-local scope,
/// so re-resolving persisted grants here could widen an OAuth-scoped token.
fn ensure_channel_manage_access(tenant_id: Uuid, current: &CurrentUser) -> Result<()> {
    if current.user.tenant_id != tenant_id {
        return Err(Error::NotFound);
    }

    if [Permission::SETTINGS_MANAGE, Permission::MODULES_MANAGE]
        .iter()
        .any(|required| has_effective_permission(&current.permissions, required))
    {
        return Ok(());
    }

    Err(forbidden_error(
        "Permission denied: settings:manage or modules:manage required",
    ))
}

async fn ensure_channel_belongs_to_tenant(
    ctx: &ServerRuntimeContext,
    tenant_id: Uuid,
    channel_id: Uuid,
) -> Result<ChannelResponse> {
    let service = ChannelService::new(ctx.db_clone()).with_oauth_reference(ctx.shared_get());
    let channel = service
        .get_channel_for_tenant(tenant_id, channel_id)
        .await
        .map_err(map_channel_error)?;
    Ok(channel)
}

async fn ensure_policy_set_belongs_to_tenant(
    ctx: &ServerRuntimeContext,
    tenant_id: Uuid,
    policy_set_id: Uuid,
) -> Result<()> {
    let service = ChannelService::new(ctx.db_clone()).with_oauth_reference(ctx.shared_get());
    service
        .get_resolution_policy_set_for_tenant(tenant_id, policy_set_id)
        .await
        .map_err(map_channel_error)?;
    Ok(())
}

fn map_oauth_read_error(error: rustok_api::PortError) -> Error {
    tracing::error!(code = %error.code, "Channel Auth reference read failed");
    if error.kind == rustok_api::PortErrorKind::Unavailable {
        map_channel_error(rustok_channel::ChannelError::OAuthReferenceUnavailable)
    } else {
        map_channel_error(rustok_channel::ChannelError::OAuthReferenceInvalid)
    }
}

fn map_channel_error(error: rustok_channel::ChannelError) -> Error {
    use rustok_channel::ChannelError;

    match error {
        ChannelError::NotFound(_) => Error::NotFound,
        ChannelError::Validation(message)
        | ChannelError::InvalidTargetType(message)
        | ChannelError::InvalidTargetValue(message)
        | ChannelError::InvalidPolicyDefinition(message)
        | ChannelError::InvalidPolicyOperation(message) => Error::BadRequest(message),
        ChannelError::InactiveChannel(_) => http_error(rustok_web::HttpError::new(
            StatusCode::CONFLICT,
            "channel_inactive",
            "Channel is not active",
        )),
        ref error if error.is_stale_name_edit() => http_error(rustok_web::HttpError::new(
            StatusCode::CONFLICT,
            "channel_name_edit_stale",
            error.to_string(),
        )),
        ref error if error.is_stale_target_edit() => http_error(rustok_web::HttpError::new(
            StatusCode::CONFLICT,
            "channel_target_edit_stale",
            error.to_string(),
        )),
        ref error if error.is_stale_binding_edit() => http_error(rustok_web::HttpError::new(
            StatusCode::CONFLICT,
            "channel_binding_edit_stale",
            error.to_string(),
        )),
        ref error if error.is_stale_rule_field() => http_error(rustok_web::HttpError::new(
            StatusCode::CONFLICT,
            "channel_policy_rule_field_stale",
            error.to_string(),
        )),
        ref error if error.is_stale_rule_order() => http_error(rustok_web::HttpError::new(
            StatusCode::CONFLICT,
            "channel_policy_rule_order_stale",
            error.to_string(),
        )),
        ChannelError::SlugAlreadyExists(_)
        | ChannelError::TargetAlreadyExists(_, _)
        | ChannelError::PolicySetSlugAlreadyExists(_)
        | ChannelError::Conflict(_) => http_error(rustok_web::HttpError::new(
            StatusCode::CONFLICT,
            "channel_conflict",
            "The requested channel resource conflicts with an existing resource",
        )),
        ChannelError::OAuthReferenceUnavailable => http_error(rustok_web::HttpError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "channel_oauth_reference_unavailable",
            "OAuth application reference is unavailable",
        )),
        ChannelError::OAuthReferenceInvalid => Error::InternalServerError,
        ChannelError::Database(_error) => {
            tracing::error!(
                error_code = "channel_database_operation_failed",
                "Channel controller database operation failed"
            );
            Error::InternalServerError
        }
        ChannelError::Serialization(_error) => {
            tracing::error!(
                error_code = "channel_response_serialization_failed",
                "Channel controller serialization failed"
            );
            Error::InternalServerError
        }
    }
}

fn forbidden_error(description: impl Into<String>) -> Error {
    http_error(rustok_web::HttpError::forbidden("forbidden", description))
}

async fn invalidate_channel_resolution_cache(ctx: &ServerRuntimeContext, tenant_id: Uuid) {
    // The local version fence protects this process immediately; publishing the
    // durable generation lets other replicas invalidate without waiting for the
    // five-second reconciliation fallback.
    invalidate_tenant_channel_cache(ctx, tenant_id).await;
}

pub fn router() -> crate::routes::ServerRouter {
    axum::Router::new()
        .route("/api/channels/bootstrap", get(bootstrap))
        .route("/api/channels", post(create_channel))
        .route("/api/channels/", post(create_channel))
        .route(
            "/api/channels/{channel_id}",
            patch(update_channel).delete(delete_channel),
        )
        .route(
            "/api/channels/{channel_id}/active",
            post(set_channel_active),
        )
        .route(
            "/api/channels/{channel_id}/default",
            post(set_default_channel),
        )
        .route(
            "/api/channels/{channel_id}/locale-policy",
            patch(replace_channel_locale_policy),
        )
        .route("/api/channels/{channel_id}/targets", post(create_target))
        .route(
            "/api/channels/{channel_id}/targets/{target_id}",
            patch(update_target).delete(delete_target),
        )
        .route(
            "/api/channels/{channel_id}/targets/{target_id}/remove",
            post(delete_target_observed),
        )
        .route(
            "/api/channels/{channel_id}/modules",
            post(retired_channel_module_binding),
        )
        .route(
            "/api/channels/{channel_id}/modules/{binding_id}",
            delete(retired_channel_module_binding),
        )
        .route(
            "/api/channels/{channel_id}/modules/{binding_id}/remove",
            post(retired_channel_module_binding),
        )
        .route(
            "/api/channels/{channel_id}/oauth-apps",
            post(bind_oauth_app),
        )
        .route(
            "/api/channels/{channel_id}/oauth-apps/{binding_id}",
            delete(delete_oauth_app_binding),
        )
        .route(
            "/api/channels/{channel_id}/oauth-apps/{binding_id}/remove",
            post(delete_oauth_app_binding_observed),
        )
        .route("/api/channels/policies", post(create_resolution_policy_set))
        .route(
            "/api/channels/policies/{policy_set_id}",
            patch(rename_resolution_policy_set).delete(delete_resolution_policy_set),
        )
        .route(
            "/api/channels/policies/{policy_set_id}/activate",
            post(activate_resolution_policy_set),
        )
        .route(
            "/api/channels/policies/{policy_set_id}/rules",
            post(create_resolution_rule),
        )
        .route(
            "/api/channels/policies/{policy_set_id}/rules/reorder",
            post(reorder_resolution_rules),
        )
        .route(
            "/api/channels/policies/{policy_set_id}/rules/{rule_id}",
            patch(update_resolution_rule).delete(delete_resolution_rule),
        )
}

#[cfg(test)]
mod tests {
    use super::{CurrentTenant, CurrentUser, Permission, map_channel_error};
    use axum::{http::StatusCode, response::IntoResponse};
    use rustok_channel::ChannelError;
    use uuid::Uuid;

    #[tokio::test]
    async fn rest_channel_mutation_publishes_one_durable_invalidation() {
        use crate::services::{
            cache_runtime::ensure_cache_service,
            channel_cache_invalidation::CHANNEL_RESOLUTION_INVALIDATION_CHANNEL,
            server_runtime_context::ServerRuntimeContext,
        };
        use sea_orm::{ConnectionTrait, Database};

        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE channel_resolution_invalidation_state (scope TEXT PRIMARY KEY, generation BIGINT NOT NULL)",
        ).await.unwrap();
        db.execute_unprepared(
            "INSERT INTO channel_resolution_invalidation_state VALUES ('resolution', 1)",
        )
        .await
        .unwrap();
        let mut settings = crate::common::settings::RustokSettings::default();
        settings.cache.mode = rustok_cache::CacheDeploymentMode::Memory;
        let ctx = ServerRuntimeContext::new(db, settings);
        let cache = ensure_cache_service(&ctx);
        let mut subscriber = cache
            .invalidations()
            .subscribe_local_channel(CHANNEL_RESOLUTION_INVALIDATION_CHANNEL);

        super::invalidate_channel_resolution_cache(&ctx, Uuid::new_v4()).await;

        let first = tokio::time::timeout(std::time::Duration::from_secs(1), subscriber.recv())
            .await
            .expect("REST mutation must publish an invalidation")
            .expect("subscription must remain live");
        assert_eq!(first.channel, CHANNEL_RESOLUTION_INVALIDATION_CHANNEL);
        let mut second = Box::pin(subscriber.recv());
        assert!(
            futures_util::poll!(&mut second).is_pending(),
            "REST mutation must not publish twice"
        );
    }

    // Exercise the host's real Channel/locale middleware, not an injected
    // SiteLocaleAdmission. The mutation invokes the REST handler with an
    // already admitted operator; credential extraction is not under test.
    #[tokio::test]
    async fn channel_locale_rest_update_reopens_warm_host_admission_and_fences_ws() {
        use crate::{
            context::TenantContextExtension,
            middleware::{channel, locale},
            models::{tenants, users},
            services::{
                cache_runtime::ensure_cache_service,
                channel_cache_invalidation::CHANNEL_RESOLUTION_INVALIDATION_CHANNEL,
                server_runtime_context::ServerRuntimeContext,
            },
        };
        use axum::{
            Extension, Json, Router,
            body::{Body, to_bytes},
            extract::{Path, State},
            http::Request,
            middleware as axum_middleware,
            routing::get,
        };
        use rustok_api::{
            AuthPrincipalKind, ChannelContext, ChannelResolutionSource, PortActor, PortContext,
            RuntimeLocale, SiteLocaleAdmission, TenantContext, locale::RuntimeLocalePreferences,
            request::ResolvedRequestLocale,
        };
        use rustok_channel::{ChannelService, CreateChannelInput, CreateChannelTargetInput};
        use rustok_channel_ports::{
            CHANNEL_LOCALE_POLICY_WRITE_CLAIM, ChannelLocalePolicy, ChannelLocaleProjection,
            ReplaceChannelLocalePolicy, SharedChannelLocalePolicyPort,
        };
        use rustok_core::{SecurityActorKind, UserRole};
        use rustok_migrations::SqliteTestMigrator;
        use rustok_tenant_ports::TenantLocalePolicyPort;
        use sea_orm::{ActiveModelTrait, Set};
        use std::{sync::Arc, time::Duration};
        use tower::ServiceExt;

        async fn probe(
            Extension(channel): Extension<crate::context::ChannelContextExtension>,
            Extension(resolved): Extension<ResolvedRequestLocale>,
            Extension(admission): Extension<SiteLocaleAdmission>,
            Extension(proof): Extension<ChannelLocaleProjection>,
        ) -> Json<(
            ChannelContext,
            String,
            String,
            Vec<String>,
            ChannelLocaleProjection,
        )> {
            let scope = admission.channel_scope().expect("Channel-bound admission");
            assert_eq!(scope.tenant_id, channel.0.tenant_id);
            assert_eq!(scope.channel_id, channel.0.id);
            assert_eq!(scope.slug, channel.0.slug);
            assert_eq!(scope.revision, proof.configuration.revision);
            let candidates = admission.exact_candidates(&resolved.effective_locale);
            Json((
                channel.0,
                resolved.effective_locale,
                admission.default_locale().to_owned(),
                candidates,
                proof,
            ))
        }
        let db = rustok_test_utils::db::setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        let tenant_id = Uuid::new_v4();
        let now = chrono::Utc::now();
        let row = tenants::ActiveModel {
            id: Set(tenant_id),
            slug: Set(format!("warm-host-{tenant_id}")),
            name: Set("Warm host locale".into()),
            domain: Set(None),
            settings: Set(serde_json::json!({})),
            default_locale: Set("en".into()),
            is_active: Set(true),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(&db)
        .await
        .unwrap();
        let tenant = TenantContext {
            id: row.id,
            slug: row.slug,
            name: row.name,
            domain: row.domain,
            settings: row.settings,
            default_locale: row.default_locale,
            is_active: row.is_active,
        };
        let operator = || CurrentUser {
            user: users::Model::default_service_user(Uuid::new_v4(), tenant_id),
            session_id: Uuid::new_v4(),
            permissions: vec![Permission::SETTINGS_MANAGE],
            inferred_role: UserRole::SuperAdmin,
            actor_kind: SecurityActorKind::User,
            principal_kind: AuthPrincipalKind::DirectUser,
            client_id: None,
            scopes: Vec::new(),
            grant_type: "direct".into(),
            access_token_expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
            rbac_epoch: 0,
            static_authority_revision: None,
            oauth_credential: None,
            module_policy_authority: None,
        };
        let owner = ChannelService::new(db.clone());
        let port =
            rustok_channel::locale_policy::in_process_channel_locale_policy_port(db.clone(), None);
        let mut initial = Vec::new();
        let tag = |raw| RuntimeLocale::new(raw).unwrap();
        for (slug, host, language) in [
            ("web-fr", "fr.example.test", "fr-FR"),
            ("web-sr", "sr.example.test", "sr-Latn-RS"),
        ] {
            let channel = owner
                .create_channel(CreateChannelInput {
                    tenant_id,
                    slug: slug.into(),
                    name: slug.into(),
                    settings: None,
                })
                .await
                .unwrap();
            owner
                .add_target(
                    channel.id,
                    CreateChannelTargetInput {
                        target_type: "web_domain".into(),
                        value: host.into(),
                        is_primary: true,
                        settings: None,
                    },
                )
                .await
                .unwrap();
            initial.push(
                port.replace_publication_locale_policy(
                    PortContext::new(
                        tenant_id.to_string(),
                        PortActor::user(operator().user.id.to_string()),
                        "en",
                        "warm-host-fixture",
                    )
                    .with_claim(CHANNEL_LOCALE_POLICY_WRITE_CLAIM)
                    .with_deadline(Duration::from_secs(3)),
                    channel.id,
                    ReplaceChannelLocalePolicy {
                        expected_revision: 0,
                        policy: ChannelLocalePolicy::single(tag(language)),
                    },
                )
                .await
                .unwrap(),
            );
        }
        let mut settings = crate::common::settings::RustokSettings::default();
        settings.cache.mode = rustok_cache::CacheDeploymentMode::Memory;
        let ctx = ServerRuntimeContext::new(db, settings);
        ctx.shared_insert::<Option<Arc<dyn TenantLocalePolicyPort>>>(None);
        ctx.shared_insert::<Option<SharedChannelLocalePolicyPort>>(Some(port));
        let cache = ensure_cache_service(&ctx);
        let mut subscriber = cache
            .invalidations()
            .subscribe_local_channel(CHANNEL_RESOLUTION_INVALIDATION_CHANNEL);
        let router = Router::new()
            .route("/probe", get(probe))
            .layer(axum_middleware::from_fn_with_state(
                ctx.clone(),
                locale::resolve_locale,
            ))
            .layer(axum_middleware::from_fn_with_state(
                ctx.clone(),
                channel::resolve,
            ))
            .layer(axum_middleware::from_fn(locale::prepare_locale));
        let request = |host: &str| {
            let mut req = Request::builder()
                .uri("/probe")
                .header("host", host)
                .header("accept-language", "fr-FR")
                .body(Body::empty())
                .unwrap();
            req.extensions_mut()
                .insert(TenantContextExtension(tenant.clone()));
            req
        };
        let read = |host: &'static str, expected: &'static str, proof: ChannelLocaleProjection| {
            let router = router.clone();
            let req = request(host);
            async move {
                let response = router.oneshot(req).await.unwrap();
                assert_eq!(response.status(), StatusCode::OK);
                assert_eq!(
                    response.headers()["content-language"],
                    expected,
                    "HTTP Content-Language must use the current selected policy"
                );
                let (channel, effective, default, candidates, received): (
                    ChannelContext,
                    String,
                    String,
                    Vec<String>,
                    ChannelLocaleProjection,
                ) = serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap())
                    .unwrap();
                assert_eq!(channel.resolution_source, ChannelResolutionSource::Host);
                assert_eq!(channel.target_value.as_deref(), Some(host));
                assert_eq!(channel.id, proof.channel_id);
                assert_eq!(effective, expected);
                assert_eq!(default, expected);
                assert_eq!(candidates, vec![expected.to_owned()]);
                assert_eq!(received, proof);
                channel
            }
        };
        let fr = read("fr.example.test", "fr-FR", initial[0].clone()).await;
        let sr = read("sr.example.test", "sr-Latn-RS", initial[1].clone()).await;
        // Identical requests reuse the warm host-resolution keys.
        read("fr.example.test", "fr-FR", initial[0].clone()).await;
        read("sr.example.test", "sr-Latn-RS", initial[1].clone()).await;
        let preferences = RuntimeLocalePreferences::explicit(Some("fr-FR"));
        let (_, _, old_fr) = locale::resolve_ws_channel_locale_policy(&ctx, &fr, &preferences)
            .await
            .unwrap();
        let (_, _, old_sr) = locale::resolve_ws_channel_locale_policy(&ctx, &sr, &preferences)
            .await
            .unwrap();
        assert_eq!(old_fr.channel_projection(), Some(&initial[0]));
        assert_eq!(old_sr.channel_projection(), Some(&initial[1]));
        let old_generation = rustok_channel::read_resolution_invalidation_generation(ctx.db())
            .await
            .unwrap();
        let replacement = ReplaceChannelLocalePolicy {
            expected_revision: initial[0].configuration.revision,
            policy: ChannelLocalePolicy::single(tag("ja")),
        };
        let response = super::replace_channel_locale_policy(
            State(ctx.clone()),
            CurrentTenant(tenant.clone()),
            operator(),
            Path(fr.id),
            Json(replacement.clone()),
        )
        .await
        .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let changed: ChannelLocaleProjection =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
        changed
            .verify_replacement(tenant_id, fr.id, &replacement)
            .unwrap();
        assert_eq!(
            changed.configuration.revision,
            initial[0].configuration.revision + 1
        );
        assert!(
            rustok_channel::read_resolution_invalidation_generation(ctx.db())
                .await
                .unwrap()
                > old_generation
        );
        let invalidation = tokio::time::timeout(Duration::from_secs(1), subscriber.recv())
            .await
            .expect("REST locale mutation must publish durable invalidation")
            .unwrap();
        assert_eq!(
            invalidation.channel,
            CHANNEL_RESOLUTION_INVALIDATION_CHANNEL
        );

        // A stale cached context must not be reused after the successful REST response.
        let fresh_fr = read("fr.example.test", "ja", changed.clone()).await;
        read("sr.example.test", "sr-Latn-RS", initial[1].clone()).await;
        assert!(
            !old_fr.is_current_locally(&ctx),
            "REST write must fence the old WS lease"
        );
        assert!(
            !old_sr.is_current_locally(&ctx),
            "tenant-wide routing fence requires re-admission"
        );
        assert!(
            old_fr
                .revalidate(&ctx, Duration::from_secs(2))
                .await
                .is_err()
        );
        let (effective, _, new_fr) =
            locale::resolve_ws_channel_locale_policy(&ctx, &fresh_fr, &preferences)
                .await
                .unwrap();
        assert_eq!(effective, "ja");
        assert_eq!(new_fr.channel_projection(), Some(&changed));
        assert!(
            new_fr
                .revalidate(&ctx, Duration::from_secs(2))
                .await
                .is_ok()
        );
        let (effective, _, new_sr) =
            locale::resolve_ws_channel_locale_policy(&ctx, &sr, &preferences)
                .await
                .unwrap();
        assert_eq!(effective, "sr-Latn-RS");
        assert_eq!(new_sr.channel_projection(), Some(&initial[1]));

        // A rejected CAS cannot mutate or invalidate the newly admitted policy.
        let stale = super::replace_channel_locale_policy(
            State(ctx.clone()),
            CurrentTenant(tenant.clone()),
            operator(),
            Path(fr.id),
            Json(replacement),
        )
        .await;
        assert_eq!(
            stale.unwrap_err().into_response().status(),
            StatusCode::CONFLICT
        );
        assert!(new_fr.is_current_locally(&ctx));
        assert!(new_sr.is_current_locally(&ctx));
        read("fr.example.test", "ja", changed).await;
        assert_eq!(locale::tenant_locale_cache_stats(&ctx).await.db_queries, 0);
    }

    #[test]
    fn channel_management_uses_effective_token_permissions_not_persisted_role() {
        use crate::models::users;
        use rustok_api::AuthPrincipalKind;
        use rustok_core::{SecurityActorKind, UserRole};

        let tenant_id = Uuid::new_v4();
        let other_tenant = Uuid::new_v4();
        let principal = |permissions: Vec<Permission>| CurrentUser {
            user: users::Model::default_service_user(Uuid::new_v4(), tenant_id),
            session_id: Uuid::new_v4(),
            permissions,
            // Even a high persisted/inferred role cannot widen the token ceiling.
            inferred_role: UserRole::SuperAdmin,
            actor_kind: SecurityActorKind::User,
            principal_kind: AuthPrincipalKind::DirectUser,
            client_id: None,
            scopes: Vec::new(),
            grant_type: "direct".to_string(),
            access_token_expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
            rbac_epoch: 0,
            static_authority_revision: None,
            oauth_credential: None,
            module_policy_authority: None,
        };

        assert!(
            super::ensure_channel_manage_access(
                tenant_id,
                &principal(vec![Permission::USERS_READ])
            )
            .is_err()
        );
        let mut delegated = principal(vec![Permission::USERS_READ]);
        delegated.session_id = Uuid::nil();
        delegated.client_id = Some(Uuid::new_v4());
        delegated.principal_kind = AuthPrincipalKind::DelegatedUser;
        delegated.grant_type = "authorization_code".to_string();
        delegated.scopes = vec!["users:read".to_string()];
        assert!(super::ensure_channel_manage_access(tenant_id, &delegated).is_err());

        assert!(super::ensure_channel_manage_access(tenant_id, &principal(Vec::new())).is_err());
        assert!(
            super::ensure_channel_manage_access(
                tenant_id,
                &principal(vec![Permission::SETTINGS_MANAGE])
            )
            .is_ok()
        );
        assert!(
            super::ensure_channel_manage_access(
                tenant_id,
                &principal(vec![Permission::MODULES_MANAGE])
            )
            .is_ok()
        );
        assert!(
            super::ensure_channel_manage_access(
                other_tenant,
                &principal(vec![Permission::SETTINGS_MANAGE])
            )
            .is_err()
        );
    }

    #[test]
    fn maps_channel_not_found_to_not_found() {
        let response = map_channel_error(ChannelError::NotFound(Uuid::new_v4())).into_response();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn maps_channel_validation_to_bad_request() {
        let response = map_channel_error(ChannelError::InvalidTargetValue(
            "invalid target".to_string(),
        ))
        .into_response();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn maps_channel_conflicts_to_conflict() {
        let response = map_channel_error(ChannelError::SlugAlreadyExists("default".to_string()))
            .into_response();
        assert_eq!(response.status(), StatusCode::CONFLICT);

        let response = map_channel_error(ChannelError::TargetAlreadyExists(
            "web_domain".to_string(),
            "shop.example.test".to_string(),
        ))
        .into_response();
        assert_eq!(response.status(), StatusCode::CONFLICT);

        let response = map_channel_error(ChannelError::PolicySetSlugAlreadyExists(
            "default".to_string(),
        ))
        .into_response();
        assert_eq!(response.status(), StatusCode::CONFLICT);
    }

    #[test]
    fn maps_stale_target_edits_to_conflict() {
        let response = map_channel_error(ChannelError::stale_target_edit()).into_response();
        assert_eq!(response.status(), StatusCode::CONFLICT);
    }

    #[test]
    fn maps_stale_binding_edits_to_conflict() {
        let response = map_channel_error(ChannelError::stale_binding_edit()).into_response();
        assert_eq!(response.status(), StatusCode::CONFLICT);
    }

    #[test]
    fn maps_stale_name_edits_to_conflict() {
        let response = map_channel_error(ChannelError::stale_name_edit()).into_response();
        assert_eq!(response.status(), StatusCode::CONFLICT);
    }

    #[test]
    fn maps_inactive_channel_to_conflict() {
        let response =
            map_channel_error(ChannelError::InactiveChannel(Uuid::new_v4())).into_response();
        assert_eq!(response.status(), StatusCode::CONFLICT);
    }

    #[test]
    fn maps_channel_database_error_to_internal_server_error() {
        let response = map_channel_error(ChannelError::Database(sea_orm::DbErr::Custom(
            "database failure".to_string(),
        )))
        .into_response();
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[test]
    fn create_channel_request_converts_with_tenant_isolation() {
        let tenant_id = Uuid::new_v4();
        let request: rustok_channel::CreateChannelRequest =
            serde_json::from_str(r#"{"slug":"online-store","name":"Online Store"}"#)
                .expect("valid create channel request JSON");

        assert_eq!(request.slug, "online-store");
        assert_eq!(request.name, "Online Store");
        assert!(request.settings.is_none());

        let input = rustok_channel::create_channel_input(tenant_id, request);
        assert_eq!(input.tenant_id, tenant_id);
        assert_eq!(input.slug, "online-store");
        assert_eq!(input.name, "Online Store");
    }

    #[test]
    fn maps_invalid_policy_definition_to_bad_request() {
        let response = map_channel_error(ChannelError::InvalidPolicyDefinition(
            "syntax error".to_string(),
        ))
        .into_response();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn maps_channel_serialization_error_to_internal_server_error() {
        let response = map_channel_error(ChannelError::Serialization(
            serde_json::from_str::<serde_json::Value>("{invalid}").unwrap_err(),
        ))
        .into_response();
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[test]
    fn input_trimming_rejects_empty_or_whitespace() {
        let raw_slug = "   ";
        let raw_name = "\t\n ";
        assert!(raw_slug.trim().is_empty());
        assert!(raw_name.trim().is_empty());

        let valid_slug = "  web-store  ";
        assert_eq!(valid_slug.trim(), "web-store");
    }
}
