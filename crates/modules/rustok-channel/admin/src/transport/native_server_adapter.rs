use leptos::prelude::*;

#[cfg(feature = "ssr")]
use crate::model::{
    AvailableModuleItem, AvailableOauthAppItem, ChannelAdminOption, ChannelAdminPage,
    ChannelDetail, ChannelResolutionActionRecord, ChannelResolutionPolicySetDetail,
    ChannelResolutionPredicateRecord, ChannelResolutionRuleDefinitionRecord,
    ResolvedChannelContext,
};
use crate::model::{
    BindChannelModulePayload, BindChannelOauthAppPayload, ChannelAdminBootstrap,
    ChannelAdminBootstrapRequest, ChannelModuleBindingRecord, ChannelOauthAppRecord, ChannelRecord,
    ChannelResolutionPolicySetRecord, ChannelResolutionRuleRecord, ChannelTargetRecord,
    CreateChannelPayload, CreateChannelTargetPayload, CreateResolutionPolicySetPayload,
    CreateResolutionRulePayload, ReorderResolutionRulesPayload, UpdateChannelPayload,
    UpdateResolutionRulePayload,
};

#[cfg(feature = "ssr")]
fn map_target_expectation(
    expected: crate::model::TargetWriteExpectation,
) -> rustok_channel::TargetWriteExpectation {
    rustok_channel::TargetWriteExpectation {
        target: expected.target.map(map_target_edit_state),
        primary_id: expected.primary_id,
    }
}

#[cfg(feature = "ssr")]
fn map_target_edit_state(row: crate::model::TargetEditState) -> rustok_channel::TargetEditState {
    rustok_channel::TargetEditState {
        id: row.id,
        target_type: row.target_type,
        value: row.value,
        is_primary: row.is_primary,
        settings: row.settings,
    }
}

#[cfg(feature = "ssr")]
fn map_module_binding_expectation(
    expected: crate::model::BindingExpectation<crate::model::ModuleBindingState>,
) -> rustok_channel::BindingExpectation<rustok_channel::ModuleBindingState> {
    map_binding_expectation(expected, |value| rustok_channel::ModuleBindingState {
        is_enabled: value.is_enabled,
        settings: value.settings,
    })
}

#[cfg(feature = "ssr")]
fn map_oauth_binding_expectation(
    expected: crate::model::BindingExpectation<Option<String>>,
) -> rustok_channel::BindingExpectation<Option<String>> {
    map_binding_expectation(expected, |value| value)
}

#[cfg(feature = "ssr")]
fn map_binding_expectation<T, U>(
    expected: crate::model::BindingExpectation<T>,
    map: impl FnOnce(T) -> U,
) -> rustok_channel::BindingExpectation<U> {
    match expected {
        crate::model::BindingExpectation::Missing => rustok_channel::BindingExpectation::Missing,
        crate::model::BindingExpectation::Existing { id, value } => {
            rustok_channel::BindingExpectation::Existing {
                id,
                value: map(value),
            }
        }
    }
}

#[cfg(feature = "ssr")]
fn ensure_manage_permission(
    auth: &rustok_api::AuthContext,
    resolved_tenant_id: uuid::Uuid,
) -> Result<(), ServerFnError> {
    use rustok_api::Permission;
    use rustok_api::has_any_effective_permission;

    if auth.tenant_id.is_nil()
        || resolved_tenant_id.is_nil()
        || auth.tenant_id != resolved_tenant_id
    {
        tracing::warn!(
            auth_tenant_id = %auth.tenant_id,
            resolved_tenant_id = %resolved_tenant_id,
            code = "channel.admin_tenant_scope_mismatch",
            boundary = "channel_admin_native_transport",
            "channel admin permissions cannot cross the resolved tenant boundary"
        );
        return Err(ServerFnError::new("Channel admin access is denied"));
    }

    if auth.user_id.is_nil() {
        return Err(ServerFnError::new(
            "Channel admin access is denied: user identity missing",
        ));
    }

    if !has_any_effective_permission(
        &auth.permissions,
        &[Permission::SETTINGS_MANAGE, Permission::MODULES_MANAGE],
    ) {
        return Err(ServerFnError::new(
            "Permission denied: settings:manage or modules:manage required",
        ));
    }

    Ok(())
}

#[cfg(feature = "ssr")]
fn map_storage_error(error: sea_orm::DbErr) -> ServerFnError {
    tracing::error!(error = ?error, "Channel native admin storage operation failed");
    ServerFnError::new("Channel storage operation failed")
}

#[cfg(feature = "ssr")]
fn map_owner_error(error: rustok_channel::ChannelError) -> ServerFnError {
    use rustok_channel::ChannelError;

    match error {
        ChannelError::Database(error) => map_storage_error(error),
        ChannelError::Serialization(error) => {
            tracing::error!(error = ?error, "Channel native admin serialization failed");
            ServerFnError::new("Channel response could not be encoded")
        }
        ChannelError::NotFound(_) => ServerFnError::new("Channel resource not found"),
        other => ServerFnError::new(other),
    }
}

#[cfg(feature = "ssr")]
fn parse_uuid(value: &str, field_name: &str) -> Result<uuid::Uuid, ServerFnError> {
    let id = uuid::Uuid::parse_str(value.trim())
        .map_err(|_| ServerFnError::new(format!("Invalid {field_name}")))?;
    if id.is_nil() {
        return Err(ServerFnError::new(format!("{field_name} must not be nil")));
    }
    Ok(id)
}

#[cfg(feature = "ssr")]
async fn ensure_channel_belongs_to_tenant(
    service: &rustok_channel::ChannelService,
    tenant_id: uuid::Uuid,
    channel_id: uuid::Uuid,
) -> Result<ChannelRecord, ServerFnError> {
    let channel = service
        .get_channel_for_tenant(tenant_id, channel_id)
        .await
        .map_err(map_owner_error)?;
    Ok(map_channel_record(channel))
}

#[cfg(feature = "ssr")]
async fn ensure_policy_set_belongs_to_tenant(
    service: &rustok_channel::ChannelService,
    tenant_id: uuid::Uuid,
    policy_set_id: uuid::Uuid,
) -> Result<ChannelResolutionPolicySetRecord, ServerFnError> {
    let policy_set = service
        .get_resolution_policy_set_for_tenant(tenant_id, policy_set_id)
        .await
        .map_err(map_owner_error)?;
    Ok(map_policy_set_record(policy_set))
}

#[cfg(feature = "ssr")]
async fn ensure_oauth_app_belongs_to_tenant(
    db: &sea_orm::DatabaseConnection,
    tenant_id: uuid::Uuid,
    oauth_app_id: uuid::Uuid,
) -> Result<(), ServerFnError> {
    use sea_orm::{ConnectionTrait, DbBackend, Statement};

    let backend = db.get_database_backend();
    let stmt = match backend {
        DbBackend::Postgres => Statement::from_sql_and_values(
            backend,
            r#"
            SELECT id
            FROM oauth_apps
            WHERE tenant_id = $1
              AND id = $2
              AND is_active = TRUE
              AND revoked_at IS NULL
            LIMIT 1
            "#,
            vec![tenant_id.into(), oauth_app_id.into()],
        ),
        DbBackend::MySql => Statement::from_sql_and_values(
            backend,
            r#"
            SELECT id
            FROM oauth_apps
            WHERE tenant_id = ?
              AND id = ?
              AND is_active = TRUE
              AND revoked_at IS NULL
            LIMIT 1
            "#,
            vec![tenant_id.into(), oauth_app_id.into()],
        ),
        DbBackend::Sqlite => Statement::from_sql_and_values(
            backend,
            r#"
            SELECT id
            FROM oauth_apps
            WHERE tenant_id = ?1
              AND id = ?2
              AND is_active = 1
              AND revoked_at IS NULL
            LIMIT 1
            "#,
            vec![tenant_id.into(), oauth_app_id.into()],
        ),
        _ => return Err(ServerFnError::new("unsupported database backend")),
    };
    let exists = db
        .query_one_raw(stmt)
        .await
        .map_err(map_storage_error)?
        .is_some();
    if !exists {
        return Err(ServerFnError::new(
            "OAuth app does not belong to the current tenant",
        ));
    }
    Ok(())
}

#[cfg(feature = "ssr")]
fn select_oauth_app_display_name(
    translations: &[(String, String)],
    requested_locale: Option<&str>,
    tenant_default_locale: Option<&str>,
    fallback_slug: &str,
) -> String {
    use rustok_api::locale::{
        PLATFORM_FALLBACK_LOCALE, UNKNOWN_PROVENANCE_LOCALE, resolve_by_locale_with_fallback,
    };
    use rustok_api::normalize_locale_tag;

    let non_und = translations
        .iter()
        .filter(|(locale, _)| {
            normalize_locale_tag(locale).as_deref() != Some(UNKNOWN_PROVENANCE_LOCALE)
        })
        .cloned()
        .collect::<Vec<_>>();
    if non_und.is_empty() {
        return fallback_slug.to_string();
    }

    let primary = requested_locale
        .or(tenant_default_locale)
        .unwrap_or(PLATFORM_FALLBACK_LOCALE);
    resolve_by_locale_with_fallback(&non_und, primary, tenant_default_locale, |(locale, _)| {
        locale.as_str()
    })
    .item
    .map(|(_, name)| name.clone())
    .unwrap_or_else(|| fallback_slug.to_string())
}

#[cfg(feature = "ssr")]
fn map_current_channel(value: rustok_api::ChannelContext) -> ResolvedChannelContext {
    ResolvedChannelContext {
        id: value.id.to_string(),
        tenant_id: value.tenant_id.to_string(),
        slug: value.slug,
        name: value.name,
        is_active: value.is_active,
        target_type: value.target_type,
        target_value: value.target_value,
        settings: value.settings,
        resolution_source: value.resolution_source,
        resolution_trace: value.resolution_trace,
    }
}

#[cfg(feature = "ssr")]
fn map_name_display_source(
    source: rustok_channel::ChannelNameDisplaySource,
) -> crate::model::ChannelNameDisplaySource {
    match source {
        rustok_channel::ChannelNameDisplaySource::Translation { locale } => {
            crate::model::ChannelNameDisplaySource::Translation { locale }
        }
        rustok_channel::ChannelNameDisplaySource::Slug => {
            crate::model::ChannelNameDisplaySource::Slug
        }
    }
}

#[cfg(feature = "ssr")]
fn map_channel_detail(value: rustok_channel::ChannelDetailResponse) -> ChannelDetail {
    ChannelDetail {
        translation_resource: value.translation_resource.map(|target| {
            rustok_ui_core::translation_workflow_route::TranslationWorkflowSeed {
                owner_slug: target.owner_slug.as_str().to_owned(),
                resource_kind: target.resource_kind.as_str().to_owned(),
                resource_id: target.resource_id.as_str().to_owned(),
            }
        }),
        display_name_source: value.display_name_source.map(map_name_display_source),
        channel: map_channel_record(value.channel),
        targets: value.targets.into_iter().map(map_target_record).collect(),
        module_bindings: value
            .module_bindings
            .into_iter()
            .map(map_module_binding_record)
            .collect(),
        oauth_apps: value
            .oauth_apps
            .into_iter()
            .map(map_oauth_app_record)
            .collect(),
    }
}

#[cfg(feature = "ssr")]
fn map_policy_set_detail(
    value: rustok_channel::ChannelResolutionPolicySetDetailResponse,
) -> ChannelResolutionPolicySetDetail {
    ChannelResolutionPolicySetDetail {
        translation_resource: value.translation_resource.map(|target| {
            rustok_ui_core::translation_workflow_route::TranslationWorkflowSeed {
                owner_slug: target.owner_slug.as_str().to_owned(),
                resource_kind: target.resource_kind.as_str().to_owned(),
                resource_id: target.resource_id.as_str().to_owned(),
            }
        }),
        display_name_source: value.display_name_source.map(map_name_display_source),
        policy_set: map_policy_set_record(value.policy_set),
        rules: value
            .rules
            .into_iter()
            .map(map_policy_rule_record)
            .collect(),
    }
}

#[cfg(feature = "ssr")]
fn map_channel_record(value: rustok_channel::ChannelResponse) -> ChannelRecord {
    ChannelRecord {
        id: value.id.to_string(),
        tenant_id: value.tenant_id.to_string(),
        slug: value.slug,
        name: value.name,
        is_active: value.is_active,
        is_default: value.is_default,
        settings: value.settings,
        created_at: value.created_at.to_rfc3339(),
        updated_at: value.updated_at.to_rfc3339(),
    }
}

#[cfg(feature = "ssr")]
fn map_policy_set_record(
    value: rustok_channel::ChannelResolutionPolicySetResponse,
) -> ChannelResolutionPolicySetRecord {
    ChannelResolutionPolicySetRecord {
        id: value.id.to_string(),
        tenant_id: value.tenant_id.to_string(),
        slug: value.slug,
        name: value.name,
        schema_version: value.schema_version,
        is_active: value.is_active,
        created_at: value.created_at.to_rfc3339(),
        updated_at: value.updated_at.to_rfc3339(),
    }
}

#[cfg(feature = "ssr")]
fn map_target_record(value: rustok_channel::ChannelTargetResponse) -> ChannelTargetRecord {
    ChannelTargetRecord {
        id: value.id.to_string(),
        channel_id: value.channel_id.to_string(),
        target_type: value.target_type,
        value: value.value,
        is_primary: value.is_primary,
        settings: value.settings,
        created_at: value.created_at.to_rfc3339(),
        updated_at: value.updated_at.to_rfc3339(),
    }
}

#[cfg(feature = "ssr")]
fn map_policy_rule_record(
    value: rustok_channel::ChannelResolutionRuleResponse,
) -> ChannelResolutionRuleRecord {
    ChannelResolutionRuleRecord {
        id: value.id.to_string(),
        policy_set_id: value.policy_set_id.to_string(),
        priority: value.priority,
        is_active: value.is_active,
        action_channel_id: value.action_channel_id.to_string(),
        definition: map_policy_rule_definition(value.definition),
        created_at: value.created_at.to_rfc3339(),
        updated_at: value.updated_at.to_rfc3339(),
    }
}

#[cfg(feature = "ssr")]
fn map_policy_rule_definition(
    value: rustok_channel::ChannelResolutionRuleDefinition,
) -> ChannelResolutionRuleDefinitionRecord {
    ChannelResolutionRuleDefinitionRecord {
        predicates: value
            .predicates
            .into_iter()
            .map(map_policy_predicate)
            .collect(),
        action: map_policy_action(value.action),
    }
}

#[cfg(feature = "ssr")]
fn map_policy_predicate(
    value: rustok_channel::ResolutionPredicate,
) -> ChannelResolutionPredicateRecord {
    match value {
        rustok_channel::ResolutionPredicate::HostEquals(value) => {
            ChannelResolutionPredicateRecord::HostEquals(value)
        }
        rustok_channel::ResolutionPredicate::HostSuffix(value) => {
            ChannelResolutionPredicateRecord::HostSuffix(value)
        }
        rustok_channel::ResolutionPredicate::OAuthAppEquals(value) => {
            ChannelResolutionPredicateRecord::OAuthAppEquals(value.to_string())
        }
        rustok_channel::ResolutionPredicate::SurfaceIs(rustok_channel::TargetSurface::Http) => {
            ChannelResolutionPredicateRecord::SurfaceIs("http".to_string())
        }
        rustok_channel::ResolutionPredicate::LocaleEquals(value) => {
            ChannelResolutionPredicateRecord::LocaleEquals(value)
        }
    }
}

#[cfg(feature = "ssr")]
fn map_policy_action(value: rustok_channel::ResolutionAction) -> ChannelResolutionActionRecord {
    match value {
        rustok_channel::ResolutionAction::ResolveToChannel { channel_id } => {
            ChannelResolutionActionRecord::ResolveToChannel {
                channel_id: channel_id.to_string(),
            }
        }
    }
}

#[cfg(feature = "ssr")]
fn map_module_binding_record(
    value: rustok_channel::ChannelModuleBindingResponse,
) -> ChannelModuleBindingRecord {
    ChannelModuleBindingRecord {
        id: value.id.to_string(),
        channel_id: value.channel_id.to_string(),
        module_slug: value.module_slug,
        is_enabled: value.is_enabled,
        settings: value.settings,
        created_at: value.created_at.to_rfc3339(),
        updated_at: value.updated_at.to_rfc3339(),
    }
}

#[cfg(feature = "ssr")]
fn map_oauth_app_record(value: rustok_channel::ChannelOauthAppResponse) -> ChannelOauthAppRecord {
    ChannelOauthAppRecord {
        id: value.id.to_string(),
        channel_id: value.channel_id.to_string(),
        oauth_app_id: value.oauth_app_id.to_string(),
        role: value.role,
        created_at: value.created_at.to_rfc3339(),
    }
}

#[cfg(feature = "ssr")]
fn owner_name_edit(edit: crate::model::ChannelNameEdit) -> rustok_channel::ChannelNameEdit {
    rustok_channel::ChannelNameEdit {
        locale: edit.locale,
        revision: edit.revision,
    }
}

#[cfg(feature = "ssr")]
async fn with_channel_request_locale(
    service: rustok_channel::ChannelService,
) -> Result<rustok_channel::ChannelService, ServerFnError> {
    let request = leptos_axum::extract::<rustok_api::RequestContext>()
        .await
        .map_err(ServerFnError::new)?;
    let policy = leptos_axum::extract::<rustok_api::SiteLocaleAdmission>()
        .await
        .ok();
    let locale = rustok_api::RuntimeLocale::new(&request.locale).map_err(ServerFnError::new)?;
    Ok(service
        .with_effective_locale(locale)
        .with_name_fallback_locale(
            policy
                .as_ref()
                .and_then(rustok_api::SiteLocaleAdmission::default_tenant_locale),
        ))
}

#[cfg(feature = "ssr")]
fn map_admin_page(page: rustok_channel::ChannelAdminPage) -> ChannelAdminPage {
    ChannelAdminPage {
        page: page.page,
        per_page: page.per_page,
        total: page.total,
    }
}

#[server(prefix = "/api/fn", endpoint = "channel/bootstrap")]
pub(super) async fn channel_bootstrap_native(
    request: ChannelAdminBootstrapRequest,
) -> Result<ChannelAdminBootstrap, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;
        use rustok_api::{
            AuthContext, OptionalChannel, RequestContext, TenantContext, normalize_locale_tag,
        };
        use rustok_channel::ChannelService;
        use rustok_core::ModuleRegistry;
        use sea_orm::{ConnectionTrait, DbBackend, QueryResult, Statement};

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let db = runtime_ctx.db_clone();
        let registry = expect_context::<ModuleRegistry>();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        let request_context = leptos_axum::extract::<RequestContext>()
            .await
            .map_err(ServerFnError::new)?;
        let site_locales = leptos_axum::extract::<rustok_api::SiteLocaleAdmission>()
            .await
            .ok();
        let current_channel = leptos_axum::extract::<OptionalChannel>()
            .await
            .ok()
            .and_then(|value| value.0);

        ensure_manage_permission(&auth, tenant.id)?;

        let locale =
            rustok_api::RuntimeLocale::new(&request_context.locale).map_err(ServerFnError::new)?;
        let service = ChannelService::new(db.clone())
            .with_effective_locale(locale)
            .with_name_fallback_locale(
                site_locales
                    .as_ref()
                    .and_then(rustok_api::SiteLocaleAdmission::default_tenant_locale),
            );
        let catalog = service
            .read_admin_catalog(
                tenant.id,
                rustok_channel::ChannelBootstrapRequest {
                    channel_page: request.channel_page,
                    policy_page: request.policy_page,
                    channel_id: request.channel_id,
                    policy_set_id: request.policy_set_id,
                },
            )
            .await
            .map_err(map_owner_error)?;

        let mut available_modules = registry
            .list()
            .into_iter()
            .map(|module| AvailableModuleItem {
                slug: module.slug().to_string(),
                name: module.name().to_string(),
                kind: if registry.is_core(module.slug()) {
                    "core".to_string()
                } else {
                    "optional".to_string()
                },
            })
            .collect::<Vec<_>>();
        available_modules.sort_by(|left, right| left.slug.cmp(&right.slug));

        let requested_locale = normalize_locale_tag(&request_context.locale)
            .filter(|locale| locale != rustok_api::UNKNOWN_PROVENANCE_LOCALE);
        let tenant_default_locale = normalize_locale_tag(
            site_locales
                .as_ref()
                .map_or(tenant.default_locale.as_str(), |policy| {
                    policy.default_locale()
                }),
        )
        .filter(|locale| locale != rustok_api::UNKNOWN_PROVENANCE_LOCALE);
        let backend = db.get_database_backend();
        let apps_stmt = match backend {
            DbBackend::Postgres => Statement::from_sql_and_values(
                backend,
                r#"
                SELECT oa.id, oa.slug, oa.app_type, oa.is_active
                FROM oauth_apps oa
                WHERE oa.tenant_id = $1
                  AND oa.is_active = TRUE
                  AND oa.revoked_at IS NULL
                ORDER BY oa.slug ASC
                "#,
                vec![tenant.id.into()],
            ),
            DbBackend::MySql => Statement::from_sql_and_values(
                backend,
                r#"
                SELECT oa.id, oa.slug, oa.app_type, oa.is_active
                FROM oauth_apps oa
                WHERE oa.tenant_id = ?
                  AND oa.is_active = TRUE
                  AND oa.revoked_at IS NULL
                ORDER BY oa.slug ASC
                "#,
                vec![tenant.id.into()],
            ),
            DbBackend::Sqlite => Statement::from_sql_and_values(
                backend,
                r#"
                SELECT oa.id, oa.slug, oa.app_type, oa.is_active
                FROM oauth_apps oa
                WHERE oa.tenant_id = ?1
                  AND oa.is_active = 1
                  AND oa.revoked_at IS NULL
                ORDER BY oa.slug ASC
                "#,
                vec![tenant.id.into()],
            ),
            _ => return Err(ServerFnError::new("unsupported database backend")),
        };
        let oauth_rows = db
            .query_all_raw(apps_stmt)
            .await
            .map_err(map_storage_error)?;
        let mut translations_by_app: std::collections::HashMap<uuid::Uuid, Vec<(String, String)>> =
            std::collections::HashMap::new();
        if !oauth_rows.is_empty() {
            let translations_stmt = match backend {
                DbBackend::Postgres => Statement::from_sql_and_values(
                    backend,
                    r#"
                    SELECT oat.app_id, oat.locale, oat.name
                    FROM oauth_app_translations oat
                    INNER JOIN oauth_apps oa
                      ON oa.id = oat.app_id
                     AND oa.tenant_id = oat.tenant_id
                    WHERE oa.tenant_id = $1
                      AND oa.is_active = TRUE
                      AND oa.revoked_at IS NULL
                    ORDER BY oat.locale ASC
                    "#,
                    vec![tenant.id.into()],
                ),
                DbBackend::MySql => Statement::from_sql_and_values(
                    backend,
                    r#"
                    SELECT oat.app_id, oat.locale, oat.name
                    FROM oauth_app_translations oat
                    INNER JOIN oauth_apps oa
                      ON oa.id = oat.app_id
                     AND oa.tenant_id = oat.tenant_id
                    WHERE oa.tenant_id = ?
                      AND oa.is_active = TRUE
                      AND oa.revoked_at IS NULL
                    ORDER BY oat.locale ASC
                    "#,
                    vec![tenant.id.into()],
                ),
                DbBackend::Sqlite => Statement::from_sql_and_values(
                    backend,
                    r#"
                    SELECT oat.app_id, oat.locale, oat.name
                    FROM oauth_app_translations oat
                    INNER JOIN oauth_apps oa
                      ON oa.id = oat.app_id
                     AND oa.tenant_id = oat.tenant_id
                    WHERE oa.tenant_id = ?1
                      AND oa.is_active = 1
                      AND oa.revoked_at IS NULL
                    ORDER BY oat.locale ASC
                    "#,
                    vec![tenant.id.into()],
                ),
                _ => return Err(ServerFnError::new("unsupported database backend")),
            };
            let translation_rows = db
                .query_all_raw(translations_stmt)
                .await
                .map_err(map_storage_error)?;
            for row in translation_rows {
                let app_id = row
                    .try_get::<uuid::Uuid>("", "app_id")
                    .map_err(map_storage_error)?;
                let locale = row
                    .try_get::<String>("", "locale")
                    .map_err(map_storage_error)?;
                let name = row
                    .try_get::<String>("", "name")
                    .map_err(map_storage_error)?;
                translations_by_app
                    .entry(app_id)
                    .or_default()
                    .push((locale, name));
            }
        }

        let oauth_apps = oauth_rows
            .into_iter()
            .map(
                |row: QueryResult| -> Result<AvailableOauthAppItem, ServerFnError> {
                    let app_id = row
                        .try_get::<uuid::Uuid>("", "id")
                        .map_err(map_storage_error)?;
                    let slug = row
                        .try_get::<String>("", "slug")
                        .map_err(map_storage_error)?;
                    let translations = translations_by_app
                        .get(&app_id)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    let name = select_oauth_app_display_name(
                        translations,
                        requested_locale.as_deref(),
                        tenant_default_locale.as_deref(),
                        &slug,
                    );
                    Ok(AvailableOauthAppItem {
                        id: app_id.to_string(),
                        name,
                        slug,
                        app_type: row
                            .try_get::<String>("", "app_type")
                            .map_err(map_storage_error)?,
                        is_active: row
                            .try_get::<bool>("", "is_active")
                            .map_err(map_storage_error)?,
                    })
                },
            )
            .collect::<Result<Vec<_>, _>>()?;

        Ok(ChannelAdminBootstrap {
            current_channel: current_channel.map(map_current_channel),
            channels: catalog
                .channels
                .into_iter()
                .map(map_channel_detail)
                .collect(),
            channel_page: map_admin_page(catalog.channel_page),
            policy_sets: catalog
                .policy_sets
                .into_iter()
                .map(map_policy_set_detail)
                .collect(),
            policy_page: map_admin_page(catalog.policy_page),
            channel_options: catalog
                .channel_options
                .into_iter()
                .map(|option| ChannelAdminOption {
                    id: option.id.to_string(),
                    slug: option.slug,
                    name: option.name,
                })
                .collect(),
            exact_names: crate::model::ChannelAdminExactNames {
                locale: catalog.exact_names.locale,
                channels: catalog.exact_names.channels,
                policy_sets: catalog.exact_names.policy_sets,
                channel_revisions: catalog.exact_names.channel_revisions,
                policy_set_revisions: catalog.exact_names.policy_set_revisions,
            },
            legacy_names: crate::model::ChannelAdminLegacyNames {
                channels: catalog.legacy_names.channels,
                policy_sets: catalog.legacy_names.policy_sets,
            },
            available_modules,
            oauth_apps,
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new(
            "channel/bootstrap requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "channel/create-channel")]
pub(super) async fn channel_create_native(
    payload: CreateChannelPayload,
) -> Result<ChannelRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;
        use rustok_api::{AuthContext, TenantContext};
        use rustok_channel::{ChannelService, CreateChannelInput};

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let db = runtime_ctx.db_clone();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        ensure_manage_permission(&auth, tenant.id)?;

        let service =
            with_channel_request_locale(ChannelService::for_mutation(db, runtime_ctx.shared_get()))
                .await?;
        let channel = service
            .create_channel_with_name_locale(
                CreateChannelInput {
                    tenant_id: tenant.id,
                    slug: payload.slug,
                    name: payload.name,
                    settings: payload.settings,
                },
                payload.expected_name_locale.as_deref(),
            )
            .await
            .map_err(map_owner_error)?;

        Ok(map_channel_record(channel))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = payload;
        Err(ServerFnError::new(
            "channel/create-channel requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "channel/set-default")]
pub(super) async fn channel_set_default_native(
    channel_id: String,
) -> Result<ChannelRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;
        use rustok_api::{AuthContext, TenantContext};
        use rustok_channel::ChannelService;

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let db = runtime_ctx.db_clone();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        ensure_manage_permission(&auth, tenant.id)?;

        let service =
            with_channel_request_locale(ChannelService::for_mutation(db, runtime_ctx.shared_get()))
                .await?;
        let channel_uuid = parse_uuid(&channel_id, "channel_id")?;
        ensure_channel_belongs_to_tenant(&service, tenant.id, channel_uuid).await?;
        let updated = service
            .set_default_channel_for_tenant(tenant.id, channel_uuid)
            .await
            .map_err(map_owner_error)?;

        Ok(map_channel_record(updated))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = channel_id;
        Err(ServerFnError::new(
            "channel/set-default requires the `ssr` feature",
        ))
    }
}

/// Renames a channel or replaces its settings through the in-process owner.
#[server(prefix = "/api/fn", endpoint = "channel/update-channel")]
pub(super) async fn channel_update_native(
    channel_id: String,
    payload: UpdateChannelPayload,
) -> Result<ChannelRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;
        use rustok_api::{AuthContext, TenantContext};
        use rustok_channel::{ChannelService, UpdateChannelInput};

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let db = runtime_ctx.db_clone();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        ensure_manage_permission(&auth, tenant.id)?;

        let service =
            with_channel_request_locale(ChannelService::for_mutation(db, runtime_ctx.shared_get()))
                .await?;
        let channel_uuid = parse_uuid(&channel_id, "channel_id")?;
        let edit = payload.name_edit.map(owner_name_edit);
        let updated = service
            .update_channel_with_name_edit(
                tenant.id,
                channel_uuid,
                UpdateChannelInput {
                    name: payload.name,
                    settings: payload.settings,
                },
                edit.as_ref(),
            )
            .await
            .map_err(map_owner_error)?;

        Ok(map_channel_record(updated))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (channel_id, payload);
        Err(ServerFnError::new(
            "channel/update-channel requires the `ssr` feature",
        ))
    }
}

/// Activates or deactivates a channel through the in-process owner.
#[server(prefix = "/api/fn", endpoint = "channel/set-active")]
pub(super) async fn channel_set_active_native(
    channel_id: String,
    is_active: bool,
) -> Result<ChannelRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;
        use rustok_api::{AuthContext, TenantContext};
        use rustok_channel::ChannelService;

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let db = runtime_ctx.db_clone();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        ensure_manage_permission(&auth, tenant.id)?;

        let service =
            with_channel_request_locale(ChannelService::for_mutation(db, runtime_ctx.shared_get()))
                .await?;
        let channel_uuid = parse_uuid(&channel_id, "channel_id")?;
        let updated = service
            .set_channel_active(tenant.id, channel_uuid, is_active)
            .await
            .map_err(map_owner_error)?;

        Ok(map_channel_record(updated))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (channel_id, is_active);
        Err(ServerFnError::new(
            "channel/set-active requires the `ssr` feature",
        ))
    }
}

/// Deletes a channel and everything that referenced it.
#[server(prefix = "/api/fn", endpoint = "channel/delete-channel")]
pub(super) async fn channel_delete_native(
    channel_id: String,
) -> Result<ChannelRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;
        use rustok_api::{AuthContext, TenantContext};
        use rustok_channel::ChannelService;

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let db = runtime_ctx.db_clone();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        ensure_manage_permission(&auth, tenant.id)?;

        let service =
            with_channel_request_locale(ChannelService::for_mutation(db, runtime_ctx.shared_get()))
                .await?;
        let channel_uuid = parse_uuid(&channel_id, "channel_id")?;
        let deleted = service
            .delete_channel(tenant.id, channel_uuid)
            .await
            .map_err(map_owner_error)?;

        Ok(map_channel_record(deleted))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = channel_id;
        Err(ServerFnError::new(
            "channel/delete-channel requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "channel/create-target")]
pub(super) async fn channel_create_target_native(
    channel_id: String,
    payload: CreateChannelTargetPayload,
) -> Result<ChannelTargetRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;
        use rustok_api::{AuthContext, TenantContext};
        use rustok_channel::{ChannelService, CreateChannelTargetInput};

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let db = runtime_ctx.db_clone();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        ensure_manage_permission(&auth, tenant.id)?;

        let service = ChannelService::new(db.clone());
        let channel_uuid = parse_uuid(&channel_id, "channel_id")?;
        ensure_channel_belongs_to_tenant(&service, tenant.id, channel_uuid).await?;
        let target = service
            .add_target_for_tenant_checked(
                tenant.id,
                channel_uuid,
                CreateChannelTargetInput {
                    target_type: payload.target_type,
                    value: payload.value,
                    is_primary: payload.is_primary,
                    settings: payload.settings,
                },
                payload.expected.map(map_target_expectation),
            )
            .await
            .map_err(map_owner_error)?;

        Ok(map_target_record(target))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (channel_id, payload);
        Err(ServerFnError::new(
            "channel/create-target requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "channel/update-target")]
pub(super) async fn channel_update_target_native(
    channel_id: String,
    target_id: String,
    payload: CreateChannelTargetPayload,
) -> Result<ChannelTargetRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;
        use rustok_api::{AuthContext, TenantContext};
        use rustok_channel::{ChannelService, UpdateChannelTargetInput};

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let db = runtime_ctx.db_clone();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        ensure_manage_permission(&auth, tenant.id)?;

        let service = ChannelService::for_mutation(db, runtime_ctx.shared_get());
        let channel_uuid = parse_uuid(&channel_id, "channel_id")?;
        let target_uuid = parse_uuid(&target_id, "target_id")?;
        ensure_channel_belongs_to_tenant(&service, tenant.id, channel_uuid).await?;
        let target = service
            .update_target_for_tenant_checked(
                tenant.id,
                channel_uuid,
                target_uuid,
                UpdateChannelTargetInput {
                    target_type: payload.target_type,
                    value: payload.value,
                    is_primary: payload.is_primary,
                    settings: payload.settings,
                },
                payload.expected.map(map_target_expectation),
            )
            .await
            .map_err(map_owner_error)?;

        Ok(map_target_record(target))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (channel_id, target_id, payload);
        Err(ServerFnError::new(
            "channel/update-target requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "channel/bind-module")]
pub(super) async fn channel_bind_module_native(
    channel_id: String,
    payload: BindChannelModulePayload,
) -> Result<ChannelModuleBindingRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;
        use rustok_api::{AuthContext, TenantContext};
        use rustok_channel::{BindChannelModuleInput, ChannelService};

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let db = runtime_ctx.db_clone();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        ensure_manage_permission(&auth, tenant.id)?;

        let service = ChannelService::for_mutation(db, runtime_ctx.shared_get());
        let channel_uuid = parse_uuid(&channel_id, "channel_id")?;
        ensure_channel_belongs_to_tenant(&service, tenant.id, channel_uuid).await?;
        let binding = service
            .bind_module_for_tenant_checked(
                tenant.id,
                channel_uuid,
                BindChannelModuleInput {
                    module_slug: payload.module_slug,
                    is_enabled: payload.is_enabled,
                    settings: payload.settings,
                },
                payload.expected.map(map_module_binding_expectation),
            )
            .await
            .map_err(map_owner_error)?;

        Ok(map_module_binding_record(binding))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (channel_id, payload);
        Err(ServerFnError::new(
            "channel/bind-module requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "channel/bind-oauth-app")]
pub(super) async fn channel_bind_oauth_app_native(
    channel_id: String,
    payload: BindChannelOauthAppPayload,
) -> Result<ChannelOauthAppRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;
        use rustok_api::{AuthContext, TenantContext};
        use rustok_channel::{BindChannelOauthAppInput, ChannelService};

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let db = runtime_ctx.db_clone();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        ensure_manage_permission(&auth, tenant.id)?;

        let channel_uuid = parse_uuid(&channel_id, "channel_id")?;
        let oauth_app_uuid = parse_uuid(&payload.oauth_app_id, "oauth_app_id")?;
        let service = ChannelService::new(db.clone());
        ensure_channel_belongs_to_tenant(&service, tenant.id, channel_uuid).await?;

        let binding = service
            .bind_oauth_app_for_tenant_checked(
                tenant.id,
                channel_uuid,
                BindChannelOauthAppInput {
                    oauth_app_id: oauth_app_uuid,
                    role: payload.role,
                },
                payload.expected.map(map_oauth_binding_expectation),
            )
            .await
            .map_err(map_owner_error)?;

        Ok(map_oauth_app_record(binding))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (channel_id, payload);
        Err(ServerFnError::new(
            "channel/bind-oauth-app requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "channel/delete-target")]
pub(super) async fn channel_delete_target_native(
    channel_id: String,
    target_id: String,
    expected: crate::model::TargetEditState,
) -> Result<ChannelTargetRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;
        use rustok_api::{AuthContext, TenantContext};
        use rustok_channel::ChannelService;

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let db = runtime_ctx.db_clone();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        ensure_manage_permission(&auth, tenant.id)?;

        let service = ChannelService::for_mutation(db, runtime_ctx.shared_get());
        let channel_uuid = parse_uuid(&channel_id, "channel_id")?;
        let target_uuid = parse_uuid(&target_id, "target_id")?;
        ensure_channel_belongs_to_tenant(&service, tenant.id, channel_uuid).await?;
        let target = service
            .delete_target_for_tenant_checked(
                tenant.id,
                channel_uuid,
                target_uuid,
                Some(map_target_edit_state(expected)),
            )
            .await
            .map_err(map_owner_error)?;

        Ok(map_target_record(target))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (channel_id, target_id, expected);
        Err(ServerFnError::new(
            "channel/delete-target requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "channel/delete-module-binding")]
pub(super) async fn channel_delete_module_binding_native(
    channel_id: String,
    binding_id: String,
    expected: crate::model::BindingExpectation<crate::model::ModuleBindingState>,
) -> Result<ChannelModuleBindingRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;
        use rustok_api::{AuthContext, TenantContext};
        use rustok_channel::ChannelService;

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let db = runtime_ctx.db_clone();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        ensure_manage_permission(&auth, tenant.id)?;

        let service = ChannelService::for_mutation(db, runtime_ctx.shared_get());
        let channel_uuid = parse_uuid(&channel_id, "channel_id")?;
        let binding_uuid = parse_uuid(&binding_id, "binding_id")?;
        ensure_channel_belongs_to_tenant(&service, tenant.id, channel_uuid).await?;
        let binding = service
            .remove_module_binding_for_tenant_checked(
                tenant.id,
                channel_uuid,
                binding_uuid,
                Some(map_module_binding_expectation(expected)),
            )
            .await
            .map_err(map_owner_error)?;

        Ok(map_module_binding_record(binding))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (channel_id, binding_id, expected);
        Err(ServerFnError::new(
            "channel/delete-module-binding requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "channel/delete-oauth-app-binding")]
pub(super) async fn channel_delete_oauth_app_binding_native(
    channel_id: String,
    binding_id: String,
    expected: crate::model::BindingExpectation<Option<String>>,
) -> Result<ChannelOauthAppRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;
        use rustok_api::{AuthContext, TenantContext};
        use rustok_channel::ChannelService;

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let db = runtime_ctx.db_clone();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        ensure_manage_permission(&auth, tenant.id)?;

        let service = ChannelService::new(db.clone());
        let channel_uuid = parse_uuid(&channel_id, "channel_id")?;
        let binding_uuid = parse_uuid(&binding_id, "binding_id")?;
        ensure_channel_belongs_to_tenant(&service, tenant.id, channel_uuid).await?;
        let binding = service
            .revoke_oauth_app_binding_for_tenant_checked(
                tenant.id,
                channel_uuid,
                binding_uuid,
                Some(map_oauth_binding_expectation(expected)),
            )
            .await
            .map_err(map_owner_error)?;

        Ok(map_oauth_app_record(binding))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (channel_id, binding_id, expected);
        Err(ServerFnError::new(
            "channel/delete-oauth-app-binding requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "channel/create-resolution-policy-set")]
pub(super) async fn channel_create_resolution_policy_set_native(
    payload: CreateResolutionPolicySetPayload,
) -> Result<ChannelResolutionPolicySetRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;
        use rustok_api::{AuthContext, TenantContext};
        use rustok_channel::{ChannelService, CreateChannelResolutionPolicySetInput};

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let db = runtime_ctx.db_clone();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        ensure_manage_permission(&auth, tenant.id)?;

        let service = with_channel_request_locale(ChannelService::new(db.clone())).await?;
        let policy_set = service
            .create_resolution_policy_set_with_name_locale(
                CreateChannelResolutionPolicySetInput {
                    tenant_id: tenant.id,
                    slug: payload.slug,
                    name: payload.name,
                    is_active: payload.is_active,
                },
                payload.expected_name_locale.as_deref(),
            )
            .await
            .map_err(map_owner_error)?;

        Ok(map_policy_set_record(policy_set))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = payload;
        Err(ServerFnError::new(
            "channel/create-resolution-policy-set requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "channel/rename-resolution-policy-set")]
pub(super) async fn channel_rename_resolution_policy_set_native(
    policy_set_id: String,
    payload: crate::model::RenameResolutionPolicySetPayload,
) -> Result<ChannelResolutionPolicySetRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::{AuthContext, HostRuntimeContext, TenantContext};
        let runtime = expect_context::<HostRuntimeContext>();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        ensure_manage_permission(&auth, tenant.id)?;
        let id = parse_uuid(&policy_set_id, "policy_set_id")?;
        let edit = payload.name_edit.map(owner_name_edit);
        let policy_set =
            with_channel_request_locale(rustok_channel::ChannelService::new(runtime.db_clone()))
                .await?
                .rename_resolution_policy_set_with_name_edit(
                    tenant.id,
                    id,
                    &payload.name,
                    edit.as_ref(),
                )
                .await
                .map_err(map_owner_error)?;
        Ok(map_policy_set_record(policy_set))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (policy_set_id, payload);
        Err(ServerFnError::new(
            "channel/rename-resolution-policy-set requires the `ssr` feature",
        ))
    }
}

#[server(
    prefix = "/api/fn",
    endpoint = "channel/activate-resolution-policy-set"
)]
pub(super) async fn channel_activate_resolution_policy_set_native(
    policy_set_id: String,
) -> Result<ChannelResolutionPolicySetRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;
        use rustok_api::{AuthContext, TenantContext};
        use rustok_channel::ChannelService;

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let db = runtime_ctx.db_clone();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        ensure_manage_permission(&auth, tenant.id)?;

        let service = with_channel_request_locale(ChannelService::new(db.clone())).await?;
        let policy_set_uuid = parse_uuid(&policy_set_id, "policy_set_id")?;
        ensure_policy_set_belongs_to_tenant(&service, tenant.id, policy_set_uuid).await?;
        let policy_set = service
            .set_active_resolution_policy_set(policy_set_uuid)
            .await
            .map_err(map_owner_error)?;

        Ok(map_policy_set_record(policy_set))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = policy_set_id;
        Err(ServerFnError::new(
            "channel/activate-resolution-policy-set requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "channel/delete-resolution-policy-set")]
pub(super) async fn channel_delete_resolution_policy_set_native(
    policy_set_id: String,
) -> Result<ChannelResolutionPolicySetRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::{AuthContext, HostRuntimeContext, TenantContext};
        use rustok_channel::ChannelService;

        let runtime = expect_context::<HostRuntimeContext>();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        ensure_manage_permission(&auth, tenant.id)?;
        let id = parse_uuid(&policy_set_id, "policy_set_id")?;
        let service = with_channel_request_locale(ChannelService::new(runtime.db_clone())).await?;
        let policy = service
            .delete_resolution_policy_set(tenant.id, id)
            .await
            .map_err(map_owner_error)?;
        Ok(map_policy_set_record(policy))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = policy_set_id;
        Err(ServerFnError::new(
            "channel/delete-resolution-policy-set requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "channel/create-resolution-rule")]
pub(super) async fn channel_create_resolution_rule_native(
    policy_set_id: String,
    payload: CreateResolutionRulePayload,
) -> Result<ChannelResolutionRuleRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;
        use rustok_api::{AuthContext, TenantContext};
        use rustok_channel::{ChannelService, CreateChannelResolutionRuleInput};

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let db = runtime_ctx.db_clone();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        ensure_manage_permission(&auth, tenant.id)?;

        let policy_set_uuid = parse_uuid(&policy_set_id, "policy_set_id")?;
        let action_channel_id = parse_uuid(&payload.action_channel_id, "action_channel_id")?;
        let service = ChannelService::new(db.clone());
        ensure_policy_set_belongs_to_tenant(&service, tenant.id, policy_set_uuid).await?;
        ensure_channel_belongs_to_tenant(&service, tenant.id, action_channel_id).await?;

        let (priority, is_active, definition) =
            build_native_rule_definition_payload(payload, action_channel_id)?;
        for predicate in &definition.predicates {
            if let rustok_channel::ResolutionPredicate::OAuthAppEquals(oauth_app_id) = predicate {
                ensure_oauth_app_belongs_to_tenant(&db, tenant.id, *oauth_app_id).await?;
            }
        }

        let rule = service
            .create_resolution_rule_for_tenant(
                tenant.id,
                policy_set_uuid,
                CreateChannelResolutionRuleInput {
                    priority,
                    is_active,
                    definition,
                },
            )
            .await
            .map_err(map_owner_error)?;

        Ok(map_policy_rule_record(rule))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (policy_set_id, payload);
        Err(ServerFnError::new(
            "channel/create-resolution-rule requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "channel/update-resolution-rule")]
pub(super) async fn channel_update_resolution_rule_native(
    policy_set_id: String,
    rule_id: String,
    payload: UpdateResolutionRulePayload,
) -> Result<ChannelResolutionRuleRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use crate::model::PolicyRuleFieldEdit;
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;
        use rustok_api::{AuthContext, TenantContext};
        use rustok_channel::{
            ChannelRuleFieldEdit, ChannelService, UpdateResolutionRuleRequest,
            update_resolution_rule_input,
        };

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let db = runtime_ctx.db_clone();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        ensure_manage_permission(&auth, tenant.id)?;

        let service = ChannelService::new(db.clone());
        let policy_set_uuid = parse_uuid(&policy_set_id, "policy_set_id")?;
        let rule_uuid = parse_uuid(&rule_id, "rule_id")?;
        ensure_policy_set_belongs_to_tenant(&service, tenant.id, policy_set_uuid).await?;

        fn wire_edit<T>(edit: Option<PolicyRuleFieldEdit<T>>) -> Option<ChannelRuleFieldEdit<T>> {
            edit.map(|edit| ChannelRuleFieldEdit::new(edit.expected, edit.value))
        }

        let action_channel_id = payload
            .action_channel_id
            .as_ref()
            .map(|edit| {
                Ok::<_, ServerFnError>(ChannelRuleFieldEdit::new(
                    parse_uuid(&edit.expected, "expected_action_channel_id")?,
                    parse_uuid(&edit.value, "action_channel_id")?,
                ))
            })
            .transpose()?;
        if let Some(edit) = &action_channel_id {
            ensure_channel_belongs_to_tenant(&service, tenant.id, edit.value).await?;
        }
        if let Some(edit) = &payload.oauth_app_id {
            let trimmed = edit.value.trim();
            if !trimmed.is_empty() {
                let oauth_app_uuid = parse_uuid(trimmed, "oauth_app_id")?;
                ensure_oauth_app_belongs_to_tenant(&db, tenant.id, oauth_app_uuid).await?;
            }
        }

        let rule = service
            .update_resolution_rule_for_tenant(
                tenant.id,
                policy_set_uuid,
                rule_uuid,
                update_resolution_rule_input(UpdateResolutionRuleRequest {
                    priority: wire_edit(payload.priority),
                    is_active: wire_edit(payload.is_active),
                    action_channel_id,
                    host_equals: wire_edit(payload.host_equals),
                    host_suffix: wire_edit(payload.host_suffix),
                    oauth_app_id: wire_edit(payload.oauth_app_id),
                    surface: wire_edit(payload.surface),
                    locale: wire_edit(payload.locale),
                }),
            )
            .await
            .map_err(map_owner_error)?;

        Ok(map_policy_rule_record(rule))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (policy_set_id, rule_id, payload);
        Err(ServerFnError::new(
            "channel/update-resolution-rule requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "channel/reorder-resolution-rules")]
pub(super) async fn channel_reorder_resolution_rules_native(
    policy_set_id: String,
    payload: ReorderResolutionRulesPayload,
) -> Result<Vec<ChannelResolutionRuleRecord>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;
        use rustok_api::{AuthContext, TenantContext};
        use rustok_channel::{ChannelService, ReorderChannelResolutionRulesInput};

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let db = runtime_ctx.db_clone();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        ensure_manage_permission(&auth, tenant.id)?;

        let service = ChannelService::new(db.clone());
        let policy_set_uuid = parse_uuid(&policy_set_id, "policy_set_id")?;
        ensure_policy_set_belongs_to_tenant(&service, tenant.id, policy_set_uuid).await?;
        let expected_rule_ids = payload
            .expected_rule_ids
            .iter()
            .map(|rule_id| parse_uuid(rule_id, "expected_rule_id"))
            .collect::<Result<Vec<_>, _>>()?;
        let rule_ids = payload
            .rule_ids
            .iter()
            .map(|rule_id| parse_uuid(rule_id, "rule_id"))
            .collect::<Result<Vec<_>, _>>()?;

        let rules = service
            .reorder_resolution_rules_for_tenant(
                tenant.id,
                policy_set_uuid,
                ReorderChannelResolutionRulesInput {
                    expected_rule_ids,
                    rule_ids,
                },
            )
            .await
            .map_err(map_owner_error)?;

        Ok(rules.into_iter().map(map_policy_rule_record).collect())
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (policy_set_id, payload);
        Err(ServerFnError::new(
            "channel/reorder-resolution-rules requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "channel/delete-resolution-rule")]
pub(super) async fn channel_delete_resolution_rule_native(
    policy_set_id: String,
    rule_id: String,
) -> Result<ChannelResolutionRuleRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;
        use rustok_api::{AuthContext, TenantContext};
        use rustok_channel::ChannelService;

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let db = runtime_ctx.db_clone();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        ensure_manage_permission(&auth, tenant.id)?;

        let service = ChannelService::new(db.clone());
        let policy_set_uuid = parse_uuid(&policy_set_id, "policy_set_id")?;
        let rule_uuid = parse_uuid(&rule_id, "rule_id")?;
        ensure_policy_set_belongs_to_tenant(&service, tenant.id, policy_set_uuid).await?;
        let rule = service
            .remove_resolution_rule_for_tenant(tenant.id, policy_set_uuid, rule_uuid)
            .await
            .map_err(map_owner_error)?;

        Ok(map_policy_rule_record(rule))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (policy_set_id, rule_id);
        Err(ServerFnError::new(
            "channel/delete-resolution-rule requires the `ssr` feature",
        ))
    }
}

#[cfg(feature = "ssr")]
fn build_native_rule_definition_payload(
    payload: CreateResolutionRulePayload,
    action_channel_id: uuid::Uuid,
) -> Result<(i32, bool, rustok_channel::ChannelResolutionRuleDefinition), ServerFnError> {
    use rustok_channel::{ResolutionAction, ResolutionPredicate, TargetSurface};

    let mut predicates = Vec::new();

    if let Some(host_equals) = payload
        .host_equals
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        predicates.push(ResolutionPredicate::HostEquals(host_equals.to_string()));
    }
    if let Some(host_suffix) = payload
        .host_suffix
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        predicates.push(ResolutionPredicate::HostSuffix(host_suffix.to_string()));
    }
    if let Some(oauth_app_id) = payload
        .oauth_app_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        predicates.push(ResolutionPredicate::OAuthAppEquals(parse_uuid(
            oauth_app_id,
            "oauth_app_id",
        )?));
    }
    if let Some(surface) = payload
        .surface
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let surface = match surface.to_ascii_lowercase().as_str() {
            "http" => TargetSurface::Http,
            other => {
                return Err(ServerFnError::new(format!(
                    "Unsupported surface `{other}`; only `http` is currently supported",
                )));
            }
        };
        predicates.push(ResolutionPredicate::SurfaceIs(surface));
    }
    if let Some(locale) = payload
        .locale
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        predicates.push(ResolutionPredicate::LocaleEquals(locale.to_string()));
    }

    Ok((
        payload.priority,
        payload.is_active,
        rustok_channel::ChannelResolutionRuleDefinition {
            predicates,
            action: ResolutionAction::ResolveToChannel {
                channel_id: action_channel_id,
            },
        },
    ))
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::{build_native_rule_definition_payload, select_oauth_app_display_name};
    use crate::model::CreateResolutionRulePayload;
    use rustok_channel::{ResolutionPredicate, TargetSurface};
    use uuid::Uuid;

    #[test]
    fn native_channel_errors_hide_storage_details_but_preserve_stale_edit_feedback() {
        use rustok_channel::ChannelError;

        let secret = "private_sql_schema_detail";
        let error = super::map_owner_error(ChannelError::Database(sea_orm::DbErr::Custom(
            secret.into(),
        )));
        assert!(!error.to_string().contains(secret));
        assert!(
            error
                .to_string()
                .contains("Channel storage operation failed")
        );

        let serialization = serde_json::from_str::<serde_json::Value>("{").unwrap_err();
        let error = super::map_owner_error(ChannelError::Serialization(serialization));
        assert!(
            error
                .to_string()
                .contains("Channel response could not be encoded")
        );

        let error = super::map_owner_error(ChannelError::stale_rule_order());
        assert!(error.to_string().contains("The rule order changed"));
        let error = super::map_owner_error(ChannelError::stale_name_edit());
        assert!(
            error
                .to_string()
                .contains("The name or its editing language changed")
        );
    }

    #[test]
    fn select_oauth_app_display_name_prefers_requested_default_and_slug_without_und() {
        let translations = vec![
            ("en".to_string(), "Storefront App".to_string()),
            ("ru".to_string(), "Витрина".to_string()),
            ("und".to_string(), "Legacy".to_string()),
        ];

        assert_eq!(
            select_oauth_app_display_name(&translations, Some("ru"), Some("en"), "storefront"),
            "Витрина"
        );
        assert_eq!(
            select_oauth_app_display_name(&translations, Some("de"), Some("en"), "storefront"),
            "Storefront App"
        );
        assert_eq!(
            select_oauth_app_display_name(
                &[("und".to_string(), "Legacy".to_string())],
                None,
                None,
                "storefront"
            ),
            "storefront"
        );
        assert_eq!(
            select_oauth_app_display_name(&[], Some("en"), Some("en"), "storefront"),
            "storefront"
        );
    }

    #[test]
    fn build_native_rule_definition_payload_accepts_case_insensitive_surface() {
        let channel_id = Uuid::new_v4();
        let (_, _, definition) = build_native_rule_definition_payload(
            CreateResolutionRulePayload {
                priority: 10,
                is_active: true,
                action_channel_id: channel_id.to_string(),
                host_equals: None,
                host_suffix: None,
                oauth_app_id: None,
                surface: Some(" HTTP ".to_string()),
                locale: None,
            },
            channel_id,
        )
        .expect("uppercase surface should normalize");

        assert_eq!(
            definition.predicates,
            vec![ResolutionPredicate::SurfaceIs(TargetSurface::Http)]
        );
    }
}
