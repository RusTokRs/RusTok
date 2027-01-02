use crate::services::{
    MENU_LOCALE_NOT_FOUND_ERROR_CODE, MENU_TRANSLATION_INTEGRITY_ERROR_CODE,
    channel_availability::{module_available, public_menu_available},
};
use crate::{
    ActiveMenuBindingResponse, BindActiveMenuInput, CreateMenuInput, MenuBindingService,
    MenuLocation, MenuResponse, MenuService, NavigationError,
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use rustok_api::{
    AuthContext, HostRuntimeContext, Permission, RequestContext, StorageScope,
    bound_table::RequestStorage, has_any_effective_permission,
    module_policy::SharedModuleEffectivePolicyReader,
};
use rustok_channel_ports::{ActiveChannelSelectionPort, ChannelActiveIdentityReadPort};
use rustok_web::{HttpError, HttpResult};
use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

#[derive(Debug, Deserialize, IntoParams, ToSchema)]
pub struct GetMenuParams {
    pub locale: Option<String>,
}
#[derive(Debug, Deserialize, IntoParams, ToSchema)]
pub struct CreateMenuParams {
    pub locale: Option<String>,
}

#[derive(Clone)]
pub struct NavigationHttpRuntime {
    db: DatabaseConnection,
    channels: Option<Arc<dyn ActiveChannelSelectionPort>>,
    module_policy: Option<SharedModuleEffectivePolicyReader>,
    active_channels: Option<Arc<dyn ChannelActiveIdentityReadPort>>,
}
impl NavigationHttpRuntime {
    fn from_host(runtime: &HostRuntimeContext) -> Self {
        Self {
            db: runtime.db_clone(),
            channels: runtime
                .shared_get::<Option<Arc<dyn ActiveChannelSelectionPort>>>()
                .unwrap_or_else(|| runtime.shared_get::<Arc<dyn ActiveChannelSelectionPort>>()),
            module_policy: runtime.shared_get::<SharedModuleEffectivePolicyReader>(),
            active_channels: runtime.shared_get::<Arc<dyn ChannelActiveIdentityReadPort>>(),
        }
    }
}
fn security(auth: &AuthContext) -> rustok_core::SecurityContext {
    rustok_core::security_context_from_access_token(
        auth.user_id,
        &auth.grant_type,
        &auth.permissions,
    )
}

#[utoipa::path(get, path = "/api/menus/{id}", tag = "navigation",
    params(("id" = Uuid, Path, description = "Menu ID"), GetMenuParams),
    responses((status = 200, body = MenuResponse), (status = 404), (status = 500)))]
pub async fn get_menu(
    State(runtime): State<NavigationHttpRuntime>,
    binding: RequestStorage,
    request: RequestContext,
    Path(id): Path<Uuid>,
    Query(params): Query<GetMenuParams>,
) -> HttpResult<Json<MenuResponse>> {
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_menu_id",
            "Menu ID must not be nil",
        ));
    }
    ensure_enabled(&runtime, binding.scope, &request).await?;
    let locale = params
        .locale
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| request.locale.trim().to_string());
    MenuService::new(runtime.db.clone())
        .get(
            binding.scope,
            rustok_core::SecurityContext::public_read(),
            id,
            &locale,
        )
        .await
        .map(Json)
        .map_err(map_error)
}

#[utoipa::path(get, path = "/api/menus/active/{location}", tag = "navigation",
    params(("location" = MenuLocation, Path), GetMenuParams),
    responses((status = 200, body = MenuResponse), (status = 404), (status = 500)))]
pub async fn get_active_menu(
    State(runtime): State<NavigationHttpRuntime>,
    binding: RequestStorage,
    request: RequestContext,
    Path(location): Path<MenuLocation>,
    Query(params): Query<GetMenuParams>,
) -> HttpResult<Json<MenuResponse>> {
    let channel_id = request.channel_id.ok_or_else(|| {
        HttpError::not_found("active_menu_not_found", "Active menu was not found")
    })?;
    if channel_id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_channel_id",
            "Channel ID must not be nil",
        ));
    }
    ensure_enabled(&runtime, binding.scope, &request).await?;
    let locale = params
        .locale
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| request.locale.trim().to_string());
    MenuBindingService::new(runtime.db.clone())
        .get_active(
            binding.scope,
            rustok_core::SecurityContext::public_read(),
            channel_id,
            location,
            &locale,
        )
        .await
        .map_err(map_error)?
        .map(Json)
        .ok_or_else(|| HttpError::not_found("active_menu_not_found", "Active menu was not found"))
}

#[utoipa::path(post, path = "/api/admin/menus", tag = "navigation", params(CreateMenuParams), request_body = CreateMenuInput,
    responses((status = 201, body = MenuResponse), (status = 400), (status = 401), (status = 403)))]
pub async fn create_menu(
    State(runtime): State<NavigationHttpRuntime>,
    binding: RequestStorage,
    auth: AuthContext,
    request: RequestContext,
    Query(params): Query<CreateMenuParams>,
    Json(input): Json<CreateMenuInput>,
) -> HttpResult<(StatusCode, Json<MenuResponse>)> {
    require_permission(&auth, Permission::NAVIGATION_CREATE)?;
    if auth.user_id.is_nil() {
        return Err(HttpError::unauthorized(
            "authentication_required",
            "Actor user ID must not be nil",
        ));
    }
    if !binding.scope.matches_actor(&auth) {
        return Err(HttpError::forbidden(
            "tenant_mismatch",
            "Authenticated storage binding mismatch",
        ));
    }
    ensure_write_enabled(&runtime, binding.scope, &request).await?;
    let locale = params
        .locale
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| request.locale.trim().to_string());
    let menu = MenuService::new(runtime.db.clone())
        .create(binding.scope, security(&auth), &locale, input)
        .await
        .map_err(map_error)?;
    Ok((StatusCode::CREATED, Json(menu)))
}

#[derive(Serialize, ToSchema)]
#[schema(as = ActiveMenuBindingResponse)]
pub struct ActiveMenuBindingPayload {
    #[serde(rename = "tenant_id")]
    binding: Uuid,
    id: Uuid,
    channel_id: Uuid,
    location: MenuLocation,
    menu_id: Uuid,
}

impl ActiveMenuBindingPayload {
    fn new(storage: StorageScope, menu: ActiveMenuBindingResponse) -> Self {
        Self {
            binding: storage.for_adapter(),
            id: menu.id,
            channel_id: menu.channel_id,
            location: menu.location,
            menu_id: menu.menu_id,
        }
    }
}

#[utoipa::path(put, path = "/api/admin/menus/active/{location}", tag = "navigation",
    params(("location" = MenuLocation, Path)), request_body = BindActiveMenuInput,
    responses((status = 200, body = ActiveMenuBindingPayload), (status = 400), (status = 401), (status = 403), (status = 404), (status = 503)))]
pub async fn bind_active_menu(
    State(runtime): State<NavigationHttpRuntime>,
    binding: RequestStorage,
    auth: AuthContext,
    request: RequestContext,
    Path(location): Path<MenuLocation>,
    Json(input): Json<BindActiveMenuInput>,
) -> HttpResult<Json<ActiveMenuBindingPayload>> {
    require_permission(&auth, Permission::NAVIGATION_UPDATE)?;
    if auth.user_id.is_nil() {
        return Err(HttpError::unauthorized(
            "authentication_required",
            "Actor user ID must not be nil",
        ));
    }
    if !binding.scope.matches_actor(&auth) {
        return Err(HttpError::forbidden(
            "tenant_mismatch",
            "Authenticated storage binding mismatch",
        ));
    }
    ensure_write_enabled(&runtime, binding.scope, &request).await?;
    let channel_id = request.channel_id.ok_or_else(|| {
        HttpError::bad_request(
            "channel_context_required",
            "Active menu binding requires a resolved current channel",
        )
    })?;
    if channel_id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_channel_id",
            "Channel ID must not be nil",
        ));
    }
    if input.menu_id.is_nil() {
        return Err(HttpError::bad_request(
            "invalid_menu_id",
            "Menu ID must not be nil",
        ));
    }
    MenuBindingService::new(runtime.db.clone())
        .with_active_channel_reader(runtime.active_channels.clone())
        .bind(
            binding.scope,
            security(&auth),
            &request,
            location,
            input.menu_id,
        )
        .await
        .map(|menu| Json(ActiveMenuBindingPayload::new(binding.scope, menu)))
        .map_err(map_error)
}

pub fn axum_router(runtime: &HostRuntimeContext) -> Result<axum::Router, NavigationError> {
    let state = NavigationHttpRuntime::from_host(runtime);
    Ok(axum::Router::new()
        .route("/api/menus/{id}", axum::routing::get(get_menu))
        .route(
            "/api/menus/active/{location}",
            axum::routing::get(get_active_menu),
        )
        .route("/api/admin/menus", axum::routing::post(create_menu))
        .route(
            "/api/admin/menus/active/{location}",
            axum::routing::put(bind_active_menu),
        )
        .with_state(state))
}

async fn ensure_enabled(
    runtime: &NavigationHttpRuntime,
    storage: StorageScope,
    request: &RequestContext,
) -> HttpResult<()> {
    let enabled = public_menu_available(
        runtime.module_policy.as_ref(),
        runtime.channels.as_deref(),
        storage,
        request,
    )
        .await
        .map_err(|error| {
            tracing::warn!(channel_id = ?request.channel_id, code = %error.code, "navigation channel gate unavailable");
            HttpError::internal("Unable to evaluate channel availability")
        })?;
    if enabled {
        Ok(())
    } else {
        Err(HttpError::not_found("menu_not_found", "Menu was not found"))
    }
}
async fn ensure_write_enabled(
    runtime: &NavigationHttpRuntime,
    storage: StorageScope,
    request: &RequestContext,
) -> HttpResult<()> {
    match module_available(runtime.module_policy.as_ref(), storage, request).await {
        Ok(true) => Ok(()),
        Ok(false) => Err(HttpError::forbidden(
            "module_not_enabled",
            "Navigation is not enabled",
        )),
        Err(error) => {
            tracing::warn!(code = %error.code, "Navigation write policy unavailable");
            Err(HttpError::service_unavailable(
                "navigation_module_policy_unavailable",
                "Navigation availability is temporarily unavailable",
            ))
        }
    }
}

fn require_permission(auth: &AuthContext, permission: Permission) -> HttpResult<()> {
    if has_any_effective_permission(&auth.permissions, &[permission]) {
        Ok(())
    } else {
        Err(HttpError::forbidden(
            "navigation_permission_denied",
            "Permission denied",
        ))
    }
}
fn map_error(error: NavigationError) -> HttpError {
    let message = error.public_message();
    match error {
        NavigationError::Rich(rich)
            if rich.error_code.as_deref() == Some(MENU_LOCALE_NOT_FOUND_ERROR_CODE) =>
        {
            HttpError::not_found("menu_locale_not_found", message)
        }
        NavigationError::Rich(rich)
            if rich.error_code.as_deref() == Some(MENU_TRANSLATION_INTEGRITY_ERROR_CODE) =>
        {
            HttpError::internal(message)
        }
        NavigationError::MenuNotFound(_) => HttpError::not_found("menu_not_found", message),
        NavigationError::Conflict(msg) => HttpError::conflict("navigation_conflict", msg),
        NavigationError::Validation(msg) => {
            HttpError::bad_request("navigation_validation_failed", msg)
        }
        NavigationError::Forbidden(_) => {
            HttpError::forbidden("navigation_permission_denied", message)
        }
        NavigationError::Database(_) => HttpError::internal(message),
        NavigationError::ChannelUnavailable => {
            HttpError::service_unavailable("navigation_channel_unavailable", message)
        }
        _ => HttpError::bad_request("navigation_operation_failed", message),
    }
}

#[cfg(test)]
mod public_channel_tests {
    use super::*;
    use async_graphql::{EmptyMutation, EmptySubscription, Schema};
    use axum::response::IntoResponse;
    use rustok_api::context::{ChannelContext, ChannelContextExtension, ChannelResolutionSource};
    use rustok_api::{
        ModuleEffectivePolicyDecisionView, ModuleEffectivePolicySelectionSource,
        ModuleEffectivePolicyView, PortActorKind, PortContext, PortError, TenantContext,
        graphql::GraphqlRuntimeInputs,
        module_policy::{ModuleEffectivePolicyReader, ModuleEffectivePolicyReaderError},
    };
    use rustok_channel_ports::{
        ActiveChannelSelection, CHANNEL_ACTIVE_SELECTION_CLAIM, ChannelSelection,
    };
    use rustok_core::{MigrationSource, SecurityContext};
    use rustok_test_utils::response::{GraphqlCheck, axum::collect};
    use sea_orm_migration::SchemaManager;
    use serde_json::json;
    use tower::ServiceExt;

    struct ModulePolicy(Uuid, bool);

    #[async_trait::async_trait]
    impl ModuleEffectivePolicyReader for ModulePolicy {
        async fn resolve(
            &self,
            tenant_id: Uuid,
        ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
            assert_eq!(tenant_id, self.0);
            Ok(ModuleEffectivePolicyView {
                policy_revision: "test".into(),
                decisions: vec![ModuleEffectivePolicyDecisionView {
                    module_slug: "navigation".into(),
                    enabled: self.1,
                    selection_source: ModuleEffectivePolicySelectionSource::ManifestDefault,
                    policy_revision: "test".into(),
                    denial_reasons: Vec::new(),
                }],
            })
        }
    }

    struct ChannelReply {
        tenant_id: Uuid,
        channel_id: Uuid,
        result: Result<bool, PortError>,
    }

    #[async_trait::async_trait]
    impl ActiveChannelSelectionPort for ChannelReply {
        async fn resolve_active_selection(
            &self,
            context: PortContext,
            selector: ChannelSelection,
        ) -> Result<ActiveChannelSelection, PortError> {
            assert_eq!(context.tenant_id, self.tenant_id.to_string());
            assert_eq!(context.actor.kind, PortActorKind::Service);
            assert_eq!(context.correlation_id, "menu-request");
            assert!(
                context
                    .claims
                    .iter()
                    .any(|claim| claim == CHANNEL_ACTIVE_SELECTION_CLAIM)
            );
            assert_eq!(context.deadline_ms, Some(2_000));
            assert_eq!(
                selector,
                ChannelSelection::IdAndSlug {
                    id: self.channel_id,
                    slug: "web".into()
                }
            );
            if self.result.clone()? {
                Ok(ActiveChannelSelection {
                    tenant_id: self.tenant_id,
                    id: self.channel_id,
                    slug: "web".into(),
                })
            } else {
                Err(PortError::not_found(
                    "channel.inactive",
                    "Channel not found",
                ))
            }
        }
    }

    #[tokio::test]
    async fn http_menu_creation_checks_current_module_grant_for_each_project() {
        let db = rustok_test_utils::db::setup_test_db().await;
        let schema = SchemaManager::new(&db);
        for migration in crate::NavigationModule.migrations() {
            migration.up(&schema).await.unwrap();
        }
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let create = |tenant_id, enabled| {
            let db = db.clone();
            async move {
                let reader =
                    SharedModuleEffectivePolicyReader(Arc::new(ModulePolicy(tenant_id, enabled)));
                let host = HostRuntimeContext::new(db).with_shared_value(reader);
                let user_id = Uuid::new_v4();
                create_menu(
                    State(NavigationHttpRuntime::from_host(&host)),
                    RequestStorage {
                        scope: StorageScope::try_from(tenant_id).unwrap(),
                        slug: tenant_id.to_string(),
                        default_locale: "en".into(),
                    },
                    AuthContext {
                        tenant_id,
                        user_id,
                        session_id: Uuid::new_v4(),
                        permissions: vec![Permission::NAVIGATION_CREATE],
                        client_id: None,
                        scopes: Vec::new(),
                        grant_type: "direct".into(),
                    },
                    RequestContext {
                        tenant_id,
                        user_id: Some(user_id),
                        locale: "en".into(),
                        channel_id: None,
                        channel_slug: None,
                        channel_resolution_source: None,
                        correlation_id: "menu-grant-fixture".into(),
                    },
                    Query(CreateMenuParams { locale: None }),
                    Json(CreateMenuInput {
                        translations: vec![crate::MenuTranslationInput {
                            locale: "en".into(),
                            name: "Main".into(),
                        }],
                        location: MenuLocation::Header,
                        items: Vec::new(),
                    }),
                )
                .await
            }
        };

        let (_, Json(first_menu)) = create(first, true).await.unwrap();
        let denied = create(first, false).await.unwrap_err().into_response();
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        let (_, Json(second_menu)) = create(second, true).await.unwrap();

        let service = MenuService::new(db);
        let second_scope = StorageScope::try_from(second).unwrap();
        assert!(matches!(
            service
                .get(
                    second_scope,
                    SecurityContext::public_read(),
                    first_menu.id,
                    "en"
                )
                .await,
            Err(NavigationError::MenuNotFound(_))
        ));
        let visible = service
            .get(
                second_scope,
                SecurityContext::public_read(),
                second_menu.id,
                "en",
            )
            .await
            .unwrap();
        assert_eq!(visible.name, "Main");
    }

    async fn routed_menu(
        host: &HostRuntimeContext,
        tenant: &TenantContext,
        request: &RequestContext,
        path: String,
        status: StatusCode,
    ) -> rustok_test_utils::response::axum::CollectedResponse {
        let mut http = axum::http::Request::get(path)
            .header("x-correlation-id", &request.correlation_id)
            .extension(rustok_api::TenantContextExtension(tenant.clone()))
            .extension(rustok_api::ResolvedRequestLocale {
                requested_locale: Some(request.locale.clone()),
                effective_locale: request.locale.clone(),
            });
        if let Some(id) = request.channel_id {
            http = http.extension(ChannelContextExtension(ChannelContext {
                id,
                tenant_id: request.tenant_id,
                slug: request.channel_slug.clone().unwrap(),
                name: "Web".into(),
                is_active: true,
                status: "active".into(),
                target_type: None,
                target_value: None,
                settings: json!({}),
                resolution_source: ChannelResolutionSource::Host,
                resolution_trace: vec![],
            }));
        }
        let response = axum_router(host)
            .unwrap()
            .oneshot(http.body(axum::body::Body::empty()).unwrap())
            .await
            .unwrap();
        collect("GET menu", status, response, 64 * 1024)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn menu_reads_use_the_same_host_channel_decision_without_channel_tables() {
        let db = rustok_test_utils::db::setup_test_db().await;
        let schema = SchemaManager::new(&db);
        for migration in crate::NavigationModule.migrations() {
            migration.up(&schema).await.unwrap();
        }
        let tenant_id = Uuid::new_v4();
        let channel_id = Uuid::new_v4();
        let tenant = TenantContext {
            id: tenant_id,
            name: "Example".into(),
            slug: "example".into(),
            domain: None,
            settings: Default::default(),
            default_locale: "en".into(),
            is_active: true,
        };
        let service = MenuService::new(db.clone());
        let seed = |project: Uuid| {
            service.create(
                StorageScope::try_from(project).unwrap(),
                SecurityContext::system(),
                "en",
                CreateMenuInput {
                    translations: vec![crate::dto::MenuTranslationInput {
                        locale: "en".into(),
                        name: "Main".into(),
                    }],
                    location: MenuLocation::Header,
                    items: vec![crate::MenuItemInput {
                        translations: vec![crate::MenuItemTranslationInput {
                            locale: "en".into(),
                            title: "Catalog".into(),
                        }],
                        url: Some("/catalog".into()),
                        icon: None,
                        position: 0,
                        children: None,
                    }],
                },
            )
        };
        let menu = seed(tenant_id).await.unwrap();
        let foreign = seed(Uuid::new_v4()).await.unwrap();
        let request = RequestContext {
            tenant_id,
            user_id: None,
            channel_id: Some(channel_id),
            channel_slug: Some("web".into()),
            channel_resolution_source: None,
            locale: "en".into(),
            correlation_id: "menu-request".into(),
        };

        let item_id = menu.items[0].id;
        assert!(!menu.id.is_nil() && !item_id.is_nil());
        let expected = json!({
            "id":menu.id, "name":"Main", "location":"header",
            "effective_locale":"en", "available_locales":["en"],
            "items":[{"id":item_id,"title":"Catalog","url":"/catalog","icon":null,"children":[]}]
        });
        for (tenant_enabled, reply, request, status, code) in [
            (true, Some(Ok(true)), request.clone(), StatusCode::OK, None),
            (
                false,
                None,
                request.clone(),
                StatusCode::NOT_FOUND,
                Some("MODULE_NOT_ENABLED"),
            ),
            (
                true,
                Some(Ok(false)),
                request.clone(),
                StatusCode::NOT_FOUND,
                Some("MODULE_NOT_ENABLED"),
            ),
            (
                true,
                Some(Err(PortError::unavailable(
                    "channel.unavailable",
                    "private provider detail",
                ))),
                request.clone(),
                StatusCode::INTERNAL_SERVER_ERROR,
                Some("INTERNAL_SERVER_ERROR"),
            ),
            (
                true,
                Some(Err(PortError::not_found(
                    "channel.missing",
                    "Unknown channel",
                ))),
                request.clone(),
                StatusCode::NOT_FOUND,
                Some("MODULE_NOT_ENABLED"),
            ),
            (
                true,
                None,
                request.clone(),
                StatusCode::INTERNAL_SERVER_ERROR,
                Some("INTERNAL_SERVER_ERROR"),
            ),
            (
                true,
                None,
                RequestContext {
                    tenant_id: Uuid::new_v4(),
                    ..request.clone()
                },
                StatusCode::NOT_FOUND,
                Some("MODULE_NOT_ENABLED"),
            ),
            (
                true,
                None,
                RequestContext {
                    channel_id: None,
                    channel_slug: None,
                    ..request.clone()
                },
                StatusCode::OK,
                None,
            ),
        ] {
            let mut host = HostRuntimeContext::new(db.clone()).with_shared_value(
                SharedModuleEffectivePolicyReader(Arc::new(ModulePolicy(
                    tenant_id,
                    tenant_enabled,
                ))),
            );
            if let Some(result) = reply {
                let port: Arc<dyn ActiveChannelSelectionPort> = Arc::new(ChannelReply {
                    tenant_id,
                    channel_id,
                    result,
                });
                host = host.with_shared_value(port);
            }

            let result = get_menu(
                State(NavigationHttpRuntime::from_host(&host)),
                RequestStorage {
                    scope: StorageScope::from_active(&tenant).unwrap(),
                    slug: tenant.slug.clone(),
                    default_locale: tenant.default_locale.clone(),
                },
                request.clone(),
                Path(menu.id),
                Query(GetMenuParams { locale: None }),
            )
            .await;
            if status == StatusCode::OK {
                assert_eq!(result.unwrap().0.name, "Main");
            } else {
                assert_eq!(
                    result
                        .expect_err("gate must deny the menu")
                        .into_response()
                        .status(),
                    status
                );
            }

            // RequestContext is reconstructed by the HTTP extractor. A mismatched
            // trusted channel is refused before the handler can apply its own gate.
            let mismatch = request.tenant_id != tenant.id;
            let http_status = if mismatch {
                StatusCode::INTERNAL_SERVER_ERROR
            } else {
                status
            };
            let routed = routed_menu(
                &host,
                &tenant,
                &request,
                format!("/api/menus/{}", menu.id),
                http_status,
            )
            .await;
            if mismatch {
                assert_eq!(
                    routed.check().text("text/plain").unwrap(),
                    "Trusted channel context tenant mismatch"
                );
            } else if status == StatusCode::OK {
                assert_eq!(
                    routed.check().json::<serde_json::Value>().unwrap(),
                    expected
                );
            } else {
                let (code, message) = if status == StatusCode::NOT_FOUND {
                    ("menu_not_found", "Menu was not found")
                } else {
                    ("internal_error", "Unable to evaluate channel availability")
                };
                assert_eq!(
                    routed.check().json::<serde_json::Value>().unwrap(),
                    json!({"code":code,"message":message})
                );
            }
            let schema = Schema::build(
                crate::graphql::NavigationQuery,
                EmptyMutation,
                EmptySubscription,
            )
            .data(db.clone())
            .data(tenant.clone())
            .data(request.clone())
            .data(GraphqlRuntimeInputs::new(host.clone()))
            .finish();
            let query = r#"query($id: UUID!, $locale: String) {
                menu(id: $id, locale: $locale) {
                    id name location effective_locale: effectiveLocale available_locales: availableLocales
                    items { id title url icon children { id } }
                }
            }"#;
            let read = |id: Uuid, locale: &str| {
                async_graphql::Request::new(query).variables(async_graphql::Variables::from_json(
                    json!({"id":id,"locale":locale}),
                ))
            };
            let response = serde_json::to_value(schema.execute(read(menu.id, "en")).await).unwrap();
            let check = GraphqlCheck::new("menu", &response).unwrap();
            if let Some(code) = code {
                check.assert_error_count(1).unwrap();
                check.error_path(0, &[json!("menu")]).unwrap();
                check.error_code(0, code).unwrap();
                assert_eq!(response.get("data"), Some(&serde_json::Value::Null));
                let detail = response.to_string();
                for hidden in [
                    "Main",
                    "Catalog",
                    "private provider detail",
                    &menu.id.to_string(),
                ] {
                    assert!(!detail.contains(hidden));
                }
            } else {
                check.assert_no_errors().unwrap();
                let mut graphql_expected = expected.clone();
                graphql_expected["location"] = json!("HEADER");
                assert_eq!(response["data"]["menu"], graphql_expected);
                // The exact-locale public read must not return English on a miss.
                for (id, locale, error) in [
                    (menu.id, "fr", "menu_locale_not_found"),
                    (Uuid::new_v4(), "en", "menu_not_found"),
                    (foreign.id, "en", "menu_not_found"),
                ] {
                    let missing = routed_menu(
                        &host,
                        &tenant,
                        &request,
                        format!("/api/menus/{id}?locale={locale}"),
                        StatusCode::NOT_FOUND,
                    )
                    .await;
                    let body = missing.check().json::<serde_json::Value>().unwrap();
                    assert_eq!(body["code"], error);
                    assert!(body.get("items").is_none() && body.get("name").is_none());
                    assert!(!body.to_string().contains("Catalog"));
                    let result =
                        serde_json::to_value(schema.execute(read(id, locale)).await).unwrap();
                    let check = GraphqlCheck::new("menu", &result).unwrap();
                    check
                        .assert_no_errors()
                        .unwrap()
                        .data_null("/menu")
                        .unwrap();
                }
            }
        }
    }
}
