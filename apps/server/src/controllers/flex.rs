use axum::{
    Json,
    extract::{Path, State},
    routing::get,
};
use uuid::Uuid;

use crate::error::Result;
use crate::extractors::{
    rbac::{
        RequireFlexEntriesCreate, RequireFlexEntriesDelete, RequireFlexEntriesList,
        RequireFlexEntriesRead, RequireFlexEntriesUpdate, RequireFlexSchemasCreate,
        RequireFlexSchemasDelete, RequireFlexSchemasList, RequireFlexSchemasRead,
        RequireFlexSchemasUpdate,
    },
    tenant::CurrentTenant,
};
use crate::services::event_bus::transactional_event_bus_from_context;
use crate::services::flex_standalone_service::FlexStandaloneSeaOrmService;
use crate::services::server_runtime_context::ServerRuntimeContext;
use flex::rest::{
    CreateFlexEntryRequest, CreateFlexSchemaRequest, DeleteFlexResponse, FlexEntryResponse,
    FlexSchemaResponse, UpdateFlexEntryRequest, UpdateFlexSchemaRequest,
};

#[derive(serde::Deserialize)]
struct StandaloneLocaleQuery {
    locale: Option<String>,
}

struct StandaloneOperationLocale(rustok_api::RuntimeLocale);

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for StandaloneOperationLocale {
    type Rejection = crate::error::Error;

    async fn from_request_parts(parts: &mut axum::http::request::Parts, state: &S) -> Result<Self> {
        use axum::extract::Query;
        let Query(query) = Query::<StandaloneLocaleQuery>::from_request_parts(parts, state)
            .await
            .map_err(|_| crate::error::Error::BadRequest("Invalid Flex locale query".into()))?;
        let presentation = parts
            .extensions
            .get::<rustok_api::ResolvedRequestLocale>()
            .map(|locale| locale.effective_locale.as_str());
        flex::standalone_operation_locale(query.locale.as_deref(), presentation)
            .map(Self)
            .map_err(map_flex_rest_error)
    }
}

fn standalone_service(ctx: &ServerRuntimeContext) -> FlexStandaloneSeaOrmService {
    FlexStandaloneSeaOrmService::new_governed(
        ctx.db_clone(),
        std::sync::Arc::new(transactional_event_bus_from_context(ctx)),
        ctx.shared_get::<rustok_core::ModuleRegistry>(),
    )
}

#[utoipa::path(
    get,
    path = "/api/v1/flex/schemas",
    tag = "flex",
    security(("bearer_auth" = [])),
    params(("locale" = Option<String>, Query, description = "Exact standalone translation locale; defaults to the admitted presentation locale")),
    responses(
        (status = 200, description = "List standalone Flex schemas", body = [FlexSchemaResponse]),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
async fn list_schemas(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    StandaloneOperationLocale(locale): StandaloneOperationLocale,
    RequireFlexSchemasList(_user): RequireFlexSchemasList,
) -> Result<Json<Vec<FlexSchemaResponse>>> {
    tracing::debug!(tenant_id = %tenant.id, "Handling list Flex schemas request");
    require_flex_module(&ctx, tenant.id).await?;
    let service = standalone_service(&ctx);
    let rows = flex::list_schemas(&service, tenant.id, &locale)
        .await
        .map_err(map_flex_rest_error)?;
    Ok(Json(
        rows.into_iter().map(FlexSchemaResponse::from).collect(),
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/flex/schemas/{schema_id}",
    tag = "flex",
    security(("bearer_auth" = [])),
    params(("locale" = Option<String>, Query, description = "Exact standalone translation locale; defaults to the admitted presentation locale"), ("schema_id" = Uuid, Path, description = "Standalone Flex schema ID")),
    responses(
        (status = 200, description = "Standalone Flex schema", body = FlexSchemaResponse),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found")
    )
)]
async fn get_schema(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    StandaloneOperationLocale(locale): StandaloneOperationLocale,
    RequireFlexSchemasRead(_user): RequireFlexSchemasRead,
    Path(schema_id): Path<Uuid>,
) -> Result<Json<FlexSchemaResponse>> {
    tracing::debug!(
        tenant_id = %tenant.id,
        schema_id = %schema_id,
        "Handling get Flex schema request"
    );
    require_flex_module(&ctx, tenant.id).await?;
    let service = standalone_service(&ctx);
    let row = flex::find_schema(&service, tenant.id, &locale, schema_id)
        .await
        .map_err(map_flex_rest_error)?
        .ok_or(crate::error::Error::NotFound)?;
    Ok(Json(FlexSchemaResponse::from(row)))
}

#[utoipa::path(
    post,
    path = "/api/v1/flex/schemas",
    tag = "flex",
    security(("bearer_auth" = [])),
    request_body = CreateFlexSchemaRequest,
    params(("locale" = Option<String>, Query, description = "Exact standalone translation locale; defaults to the admitted presentation locale")),
    responses(
        (status = 200, description = "Created standalone Flex schema", body = FlexSchemaResponse),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
async fn create_schema(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    StandaloneOperationLocale(locale): StandaloneOperationLocale,
    RequireFlexSchemasCreate(user): RequireFlexSchemasCreate,
    Json(input): Json<CreateFlexSchemaRequest>,
) -> Result<Json<FlexSchemaResponse>> {
    tracing::debug!(
        tenant_id = %tenant.id,
        slug_len = input.slug.len(),
        "Handling create Flex schema request"
    );
    require_flex_module(&ctx, tenant.id).await?;
    let service = standalone_service(&ctx);
    let row = flex::create_schema(
        &service,
        tenant.id,
        &locale,
        Some(user.user.id),
        input.into_command().map_err(map_flex_config_parse_error)?,
    )
    .await
    .map_err(map_flex_rest_error)?;

    Ok(Json(FlexSchemaResponse::from(row)))
}

#[utoipa::path(
    patch,
    path = "/api/v1/flex/schemas/{schema_id}",
    tag = "flex",
    security(("bearer_auth" = [])),
    params(("locale" = Option<String>, Query, description = "Exact standalone translation locale; defaults to the admitted presentation locale"), ("schema_id" = Uuid, Path, description = "Standalone Flex schema ID")),
    request_body = UpdateFlexSchemaRequest,
    responses(
        (status = 200, description = "Updated standalone Flex schema", body = FlexSchemaResponse),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found")
    )
)]
async fn update_schema(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    StandaloneOperationLocale(locale): StandaloneOperationLocale,
    RequireFlexSchemasUpdate(user): RequireFlexSchemasUpdate,
    Path(schema_id): Path<Uuid>,
    Json(input): Json<UpdateFlexSchemaRequest>,
) -> Result<Json<FlexSchemaResponse>> {
    tracing::debug!(
        tenant_id = %tenant.id,
        schema_id = %schema_id,
        "Handling update Flex schema request"
    );
    require_flex_module(&ctx, tenant.id).await?;
    let service = standalone_service(&ctx);
    let row = flex::update_schema(
        &service,
        tenant.id,
        &locale,
        Some(user.user.id),
        schema_id,
        input.into_command().map_err(map_flex_config_parse_error)?,
    )
    .await
    .map_err(map_flex_rest_error)?;

    Ok(Json(FlexSchemaResponse::from(row)))
}

#[utoipa::path(
    delete,
    path = "/api/v1/flex/schemas/{schema_id}",
    tag = "flex",
    security(("bearer_auth" = [])),
    params(("schema_id" = Uuid, Path, description = "Standalone Flex schema ID")),
    responses(
        (status = 200, description = "Deleted standalone Flex schema", body = DeleteFlexResponse),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found")
    )
)]
async fn delete_schema(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    RequireFlexSchemasDelete(user): RequireFlexSchemasDelete,
    Path(schema_id): Path<Uuid>,
) -> Result<Json<DeleteFlexResponse>> {
    tracing::debug!(
        tenant_id = %tenant.id,
        schema_id = %schema_id,
        "Handling delete Flex schema request"
    );
    require_flex_module(&ctx, tenant.id).await?;
    let service = standalone_service(&ctx);
    flex::delete_schema(&service, tenant.id, Some(user.user.id), schema_id)
        .await
        .map_err(map_flex_rest_error)?;

    Ok(Json(DeleteFlexResponse::success()))
}

#[utoipa::path(
    get,
    path = "/api/v1/flex/schemas/{schema_id}/entries",
    tag = "flex",
    security(("bearer_auth" = [])),
    params(("locale" = Option<String>, Query, description = "Exact standalone translation locale; defaults to the admitted presentation locale"), ("schema_id" = Uuid, Path, description = "Standalone Flex schema ID")),
    responses(
        (status = 200, description = "List standalone Flex entries", body = [FlexEntryResponse]),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
async fn list_entries(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    StandaloneOperationLocale(locale): StandaloneOperationLocale,
    RequireFlexEntriesList(_user): RequireFlexEntriesList,
    Path(schema_id): Path<Uuid>,
) -> Result<Json<Vec<FlexEntryResponse>>> {
    tracing::debug!(
        tenant_id = %tenant.id,
        schema_id = %schema_id,
        "Handling list Flex entries request"
    );
    require_flex_module(&ctx, tenant.id).await?;
    let service = standalone_service(&ctx);
    let rows = flex::list_entries(&service, tenant.id, &locale, schema_id)
        .await
        .map_err(map_flex_rest_error)?;
    Ok(Json(
        rows.into_iter().map(FlexEntryResponse::from).collect(),
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/flex/schemas/{schema_id}/entries/{entry_id}",
    tag = "flex",
    security(("bearer_auth" = [])),
    params(("locale" = Option<String>, Query, description = "Exact standalone translation locale; defaults to the admitted presentation locale"),
        ("schema_id" = Uuid, Path, description = "Standalone Flex schema ID"),
        ("entry_id" = Uuid, Path, description = "Standalone Flex entry ID")
    ),
    responses(
        (status = 200, description = "Standalone Flex entry", body = FlexEntryResponse),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found")
    )
)]
async fn get_entry(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    StandaloneOperationLocale(locale): StandaloneOperationLocale,
    RequireFlexEntriesRead(_user): RequireFlexEntriesRead,
    Path((schema_id, entry_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<FlexEntryResponse>> {
    tracing::debug!(
        tenant_id = %tenant.id,
        schema_id = %schema_id,
        entry_id = %entry_id,
        "Handling get Flex entry request"
    );
    require_flex_module(&ctx, tenant.id).await?;
    let service = standalone_service(&ctx);
    let row = flex::find_entry(&service, tenant.id, &locale, schema_id, entry_id)
        .await
        .map_err(map_flex_rest_error)?
        .ok_or(crate::error::Error::NotFound)?;
    Ok(Json(FlexEntryResponse::from(row)))
}

#[utoipa::path(
    post,
    path = "/api/v1/flex/schemas/{schema_id}/entries",
    tag = "flex",
    security(("bearer_auth" = [])),
    params(("locale" = Option<String>, Query, description = "Exact standalone translation locale; defaults to the admitted presentation locale"), ("schema_id" = Uuid, Path, description = "Standalone Flex schema ID")),
    request_body = CreateFlexEntryRequest,
    responses(
        (status = 200, description = "Created standalone Flex entry", body = FlexEntryResponse),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    )
)]
async fn create_entry(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    StandaloneOperationLocale(locale): StandaloneOperationLocale,
    RequireFlexEntriesCreate(user): RequireFlexEntriesCreate,
    Path(schema_id): Path<Uuid>,
    Json(input): Json<CreateFlexEntryRequest>,
) -> Result<Json<FlexEntryResponse>> {
    tracing::debug!(
        tenant_id = %tenant.id,
        schema_id = %schema_id,
        "Handling create Flex entry request"
    );
    require_flex_module(&ctx, tenant.id).await?;
    let service = standalone_service(&ctx);
    let row = flex::create_entry(
        &service,
        tenant.id,
        &locale,
        Some(user.user.id),
        input.into_command(schema_id),
    )
    .await
    .map_err(map_flex_rest_error)?;

    Ok(Json(FlexEntryResponse::from(row)))
}

#[utoipa::path(
    patch,
    path = "/api/v1/flex/schemas/{schema_id}/entries/{entry_id}",
    tag = "flex",
    security(("bearer_auth" = [])),
    params(("locale" = Option<String>, Query, description = "Exact standalone translation locale; defaults to the admitted presentation locale"),
        ("schema_id" = Uuid, Path, description = "Standalone Flex schema ID"),
        ("entry_id" = Uuid, Path, description = "Standalone Flex entry ID")
    ),
    request_body = UpdateFlexEntryRequest,
    responses(
        (status = 200, description = "Updated standalone Flex entry", body = FlexEntryResponse),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found")
    )
)]
async fn update_entry(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    StandaloneOperationLocale(locale): StandaloneOperationLocale,
    RequireFlexEntriesUpdate(user): RequireFlexEntriesUpdate,
    Path((schema_id, entry_id)): Path<(Uuid, Uuid)>,
    Json(input): Json<UpdateFlexEntryRequest>,
) -> Result<Json<FlexEntryResponse>> {
    tracing::debug!(
        tenant_id = %tenant.id,
        schema_id = %schema_id,
        entry_id = %entry_id,
        "Handling update Flex entry request"
    );
    require_flex_module(&ctx, tenant.id).await?;
    let service = standalone_service(&ctx);
    let row = flex::update_entry(
        &service,
        tenant.id,
        &locale,
        Some(user.user.id),
        schema_id,
        entry_id,
        input.into_command(),
    )
    .await
    .map_err(map_flex_rest_error)?;

    Ok(Json(FlexEntryResponse::from(row)))
}

#[utoipa::path(
    delete,
    path = "/api/v1/flex/schemas/{schema_id}/entries/{entry_id}",
    tag = "flex",
    security(("bearer_auth" = [])),
    params(
        ("schema_id" = Uuid, Path, description = "Standalone Flex schema ID"),
        ("entry_id" = Uuid, Path, description = "Standalone Flex entry ID")
    ),
    responses(
        (status = 200, description = "Deleted standalone Flex entry", body = DeleteFlexResponse),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found")
    )
)]
async fn delete_entry(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    RequireFlexEntriesDelete(user): RequireFlexEntriesDelete,
    Path((schema_id, entry_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<DeleteFlexResponse>> {
    tracing::debug!(
        tenant_id = %tenant.id,
        schema_id = %schema_id,
        entry_id = %entry_id,
        "Handling delete Flex entry request"
    );
    require_flex_module(&ctx, tenant.id).await?;
    let service = standalone_service(&ctx);
    flex::delete_entry(&service, tenant.id, Some(user.user.id), schema_id, entry_id)
        .await
        .map_err(map_flex_rest_error)?;

    Ok(Json(DeleteFlexResponse::success()))
}

pub fn router() -> crate::routes::ServerRouter {
    axum::Router::new()
        .route(
            "/api/v1/flex/schemas",
            get(list_schemas).post(create_schema),
        )
        .route(
            "/api/v1/flex/schemas/",
            get(list_schemas).post(create_schema),
        )
        .route(
            "/api/v1/flex/schemas/{schema_id}",
            get(get_schema).patch(update_schema).delete(delete_schema),
        )
        .route(
            "/api/v1/flex/schemas/{schema_id}/entries",
            get(list_entries).post(create_entry),
        )
        .route(
            "/api/v1/flex/schemas/{schema_id}/entries/",
            get(list_entries).post(create_entry),
        )
        .route(
            "/api/v1/flex/schemas/{schema_id}/entries/{entry_id}",
            get(get_entry).patch(update_entry).delete(delete_entry),
        )
}

async fn require_flex_module(ctx: &ServerRuntimeContext, tenant_id: Uuid) -> Result<()> {
    use rustok_api::module_policy::{
        ModuleEffectivePolicyReaderError, SharedModuleEffectivePolicyReader,
    };

    let unavailable = || {
        map_flex_module_availability_error(flex::rest::FlexModuleAvailabilityError::Unavailable(
            ModuleEffectivePolicyReaderError::Unavailable,
        ))
    };
    let host = crate::services::host_runtime::host_runtime_context_from_context(ctx)
        .map_err(|_| unavailable())?;
    let reader = host
        .shared_get::<SharedModuleEffectivePolicyReader>()
        .ok_or_else(unavailable)?;
    flex::rest::ensure_module_enabled(reader.0.as_ref(), tenant_id)
        .await
        .map_err(map_flex_module_availability_error)
}

fn map_flex_module_availability_error(
    error: flex::rest::FlexModuleAvailabilityError,
) -> crate::error::Error {
    match error {
        flex::rest::FlexModuleAvailabilityError::Disabled => {
            crate::error::http_error(rustok_web::HttpError::new(
                axum::http::StatusCode::FORBIDDEN,
                "MODULE_NOT_ENABLED",
                "Module 'flex' is not enabled for this tenant",
            ))
        }
        flex::rest::FlexModuleAvailabilityError::Unavailable(_error) => {
            tracing::error!(
                error_code = "flex_module_availability_lookup_failed",
                "Flex module availability lookup failed"
            );
            crate::error::Error::InternalServerError
        }
    }
}

fn map_flex_config_parse_error(
    error: flex::FieldDefinitionsConfigParseError,
) -> crate::error::Error {
    crate::error::Error::BadRequest(error.message().to_string())
}

fn map_flex_rest_error(error: rustok_core::field_schema::FlexError) -> crate::error::Error {
    let mapped = flex::map_flex_error(error);
    match mapped.kind {
        flex::FlexMappedErrorKind::Internal => crate::error::Error::InternalServerError,
        flex::FlexMappedErrorKind::NotFound => crate::error::Error::NotFound,
        flex::FlexMappedErrorKind::BadUserInput => crate::error::Error::BadRequest(mapped.message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::TenantContext;
    use crate::extractors::auth::CurrentUser;
    use crate::models::_entities::tenant_modules;
    use crate::models::{flex_entries, flex_schemas, tenants, users};
    use rustok_api::Permission;
    use rustok_core::{
        UserRole, UserStatus,
        field_schema::{FieldDefinition, FieldType},
    };
    use rustok_migrations::SqliteTestMigrator as Migrator;
    use rustok_test_utils::db::setup_test_db_with_migrations;
    use sea_orm::{ActiveModelTrait, EntityTrait, Set};
    use serde_json::json;
    use std::collections::HashMap;

    struct TestPolicy {
        tenant_id: Uuid,
        enabled: Option<bool>,
    }

    #[async_trait::async_trait]
    impl rustok_api::module_policy::ModuleEffectivePolicyReader for TestPolicy {
        async fn resolve(
            &self,
            tenant_id: Uuid,
        ) -> std::result::Result<
            rustok_api::module_policy::ModuleEffectivePolicyView,
            rustok_api::module_policy::ModuleEffectivePolicyReaderError,
        > {
            use rustok_api::module_policy::{
                ModuleEffectivePolicyDecisionView, ModuleEffectivePolicyReaderError,
                ModuleEffectivePolicyView,
            };
            assert_eq!(tenant_id, self.tenant_id);
            let enabled = self
                .enabled
                .ok_or(ModuleEffectivePolicyReaderError::Unavailable)?;
            Ok(ModuleEffectivePolicyView {
                policy_revision: "test".into(),
                decisions: vec![ModuleEffectivePolicyDecisionView {
                    module_slug: "flex".into(),
                    enabled,
                    selection_source:
                        rustok_api::ModuleEffectivePolicySelectionSource::ManifestDefault,
                    policy_revision: "test".into(),
                    denial_reasons: vec![],
                }],
            })
        }
    }

    fn test_runtime_context(
        db: sea_orm::DatabaseConnection,
        tenant_id: Uuid,
        enabled: Option<bool>,
    ) -> ServerRuntimeContext {
        use crate::services::host_runtime::SharedHostRuntimeContext;
        use rustok_api::{HostRuntimeContext, module_policy::SharedModuleEffectivePolicyReader};

        let ctx = ServerRuntimeContext::new(
            db.clone(),
            crate::common::settings::RustokSettings::default(),
        );
        ctx.shared_insert::<std::sync::Arc<dyn rustok_core::events::EventTransport>>(
            std::sync::Arc::new(rustok_outbox::OutboxTransport::new(db.clone())),
        );
        let host =
            HostRuntimeContext::new(db).with_shared_value(SharedModuleEffectivePolicyReader(
                std::sync::Arc::new(TestPolicy { tenant_id, enabled }),
            ));
        ctx.shared_insert(SharedHostRuntimeContext(host));
        ctx.shared_insert(rustok_core::ModuleRegistry::new().register(flex::FlexModule));
        ctx
    }

    async fn seed_flex_write_policy(db: &sea_orm::DatabaseConnection) {
        let mut manifest: crate::modules::ModulesManifest =
            toml::from_str(include_str!("../../../../modules.toml"))
                .expect("parse fixture manifest");
        manifest.modules.retain(|slug, _| slug == "flex");
        manifest.settings.default_enabled = vec!["flex".into()];
        let snapshot = crate::services::platform_composition::PlatformCompositionService::manifest_snapshot_json(&manifest)
            .expect("encode fixture manifest");
        rustok_modules::ModuleControlPlane::new(db.clone())
            .composition()
            .ensure_active_snapshot(&snapshot, "flex-rest-test")
            .await
            .expect("seed active composition");
    }

    async fn enable_flex_module(db: &sea_orm::DatabaseConnection, tenant_id: Uuid) {
        tenant_modules::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant_id),
            module_slug: Set("flex".to_string()),
            allowed: sea_orm::NotSet,
            enabled: Set(Some(true)),
            settings: Set(json!({})),
            created_at: Set(chrono::Utc::now().into()),
            updated_at: Set(chrono::Utc::now().into()),
        }
        .insert(db)
        .await
        .expect("enable flex module for tenant");
    }

    fn tenant_context(model: &tenants::Model) -> TenantContext {
        TenantContext {
            id: model.id,
            name: model.name.clone(),
            slug: model.slug.clone(),
            domain: model.domain.clone(),
            settings: model.settings.clone(),
            default_locale: model.default_locale.clone(),
            is_active: model.is_active,
        }
    }

    fn current_user(tenant_id: Uuid) -> CurrentUser {
        let actor_id = Uuid::new_v4();
        CurrentUser {
            user: users::Model {
                id: actor_id,
                tenant_id,
                email: "flex-admin@example.com".to_string(),
                password_hash: "hash".to_string(),
                name: Some("Flex Admin".to_string()),
                status: UserStatus::Active,
                email_verified_at: None,
                last_login_at: None,
                failed_login_count: 0,
                locked_until: None,
                password_changed_at: None,
                recovery_revision: 0,
                metadata: json!({}),
                created_at: chrono::Utc::now().into(),
                updated_at: chrono::Utc::now().into(),
            },
            session_id: Uuid::new_v4(),
            permissions: vec![
                Permission::FLEX_SCHEMAS_CREATE,
                Permission::FLEX_SCHEMAS_READ,
                Permission::FLEX_SCHEMAS_UPDATE,
                Permission::FLEX_SCHEMAS_DELETE,
                Permission::FLEX_SCHEMAS_LIST,
                Permission::FLEX_ENTRIES_CREATE,
                Permission::FLEX_ENTRIES_READ,
                Permission::FLEX_ENTRIES_UPDATE,
                Permission::FLEX_ENTRIES_DELETE,
                Permission::FLEX_ENTRIES_LIST,
            ],
            inferred_role: UserRole::Admin,
            actor_kind: rustok_core::SecurityActorKind::User,
            principal_kind: rustok_api::AuthPrincipalKind::DirectUser,
            client_id: None,
            scopes: Vec::new(),
            grant_type: "direct".to_string(),
            access_token_expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
            rbac_epoch: crate::services::rbac_runtime::request_authority_epoch(tenant_id, actor_id)
                .expect("fixture authority epoch"),
            static_authority_revision: None,
            oauth_credential: None,
            module_policy_authority: None,
        }
    }

    fn field_definition(field_key: &str, is_localized: bool, position: i32) -> FieldDefinition {
        FieldDefinition {
            field_key: field_key.to_string(),
            field_type: FieldType::Text,
            label: HashMap::from([("en".to_string(), field_key.to_string())]),
            description: None,
            is_localized,
            is_required: false,
            default_value: None,
            validation: None,
            position,
            is_active: true,
        }
    }

    #[tokio::test]
    async fn rest_handlers_reject_disabled_flex_module() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Disabled Flex Tenant", "flex-rest-disabled")
            .insert(&db)
            .await
            .expect("tenant should insert");
        let tenant_ctx = tenant_context(&tenant);
        // Explicit enablement cannot bypass the effective owner policy.
        enable_flex_module(&db, tenant.id).await;
        let ctx = test_runtime_context(db.clone(), tenant.id, Some(false));

        let error = list_schemas(
            State(ctx),
            CurrentTenant(tenant_ctx),
            StandaloneOperationLocale(rustok_api::RuntimeLocale::new("en").unwrap()),
            RequireFlexSchemasList(current_user(tenant.id)),
        )
        .await
        .expect_err("disabled flex module must reject REST access");

        match error {
            crate::error::Error::Http(http) => {
                assert_eq!(http.status, axum::http::StatusCode::FORBIDDEN);
                assert_eq!(http.code, "MODULE_NOT_ENABLED");
            }
            other => panic!("expected MODULE_NOT_ENABLED HTTP error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn rest_gate_fails_closed_when_authority_is_missing_or_unavailable() {
        let db = sea_orm::Database::connect("sqlite::memory:")
            .await
            .expect("database fixture");
        let tenant_id = Uuid::new_v4();
        let missing = ServerRuntimeContext::new(
            db.clone(),
            crate::common::settings::RustokSettings::default(),
        );
        let unavailable = test_runtime_context(db, tenant_id, None);
        for ctx in [missing, unavailable] {
            assert!(matches!(
                require_flex_module(&ctx, tenant_id).await,
                Err(crate::error::Error::InternalServerError)
            ));
        }
    }

    #[tokio::test]
    async fn rest_handlers_roundtrip_standalone_schema_and_entry() {
        let db = setup_test_db_with_migrations::<Migrator>().await;

        let mut tenant = tenants::ActiveModel::new("Flex Tenant", "flex-rest");
        tenant.default_locale = Set("ru".to_string());
        let tenant = tenant
            .insert(&db)
            .await
            .expect("tenant should insert for flex rest tests");
        let tenant_ctx = tenant_context(&tenant);
        let user = current_user(tenant.id);
        // Inherited/default enablement is sufficient without an explicit row.
        let ctx = test_runtime_context(db.clone(), tenant.id, Some(true));
        seed_flex_write_policy(&db).await;

        use axum::extract::FromRequestParts;
        let mut http = axum::http::Request::builder()
            .uri("/api/v1/flex/schemas?locale=sr_latn_rs")
            .body(())
            .unwrap();
        http.extensions_mut()
            .insert(rustok_api::ResolvedRequestLocale {
                requested_locale: Some("en".into()),
                effective_locale: "en".into(),
            });
        let (mut parts, _) = http.into_parts();
        let explicit = StandaloneOperationLocale::from_request_parts(&mut parts, &ctx)
            .await
            .unwrap();
        assert_eq!(explicit.0.as_str(), "sr-Latn-RS");
        let Json(created_schema) = create_schema(
            State(ctx.clone()),
            CurrentTenant(tenant_ctx.clone()),
            explicit,
            RequireFlexSchemasCreate(current_user(tenant.id)),
            Json(CreateFlexSchemaRequest {
                slug: "landing_page".to_string(),
                name: "Лендинг".to_string(),
                description: Some("Описание".to_string()),
                fields_config: serde_json::to_value(vec![
                    field_definition("slug", false, 0),
                    field_definition("title", true, 1),
                ])
                .expect("fields config json"),
                settings: Some(json!({"layout": "hero"})),
                is_active: Some(true),
            }),
        )
        .await
        .expect("schema should create");

        assert_eq!(created_schema.slug, "landing_page");
        assert_eq!(created_schema.name, "Лендинг");

        let Json(listed_schemas) = list_schemas(
            State(ctx.clone()),
            CurrentTenant(tenant_ctx.clone()),
            StandaloneOperationLocale(rustok_api::RuntimeLocale::new("sr-Latn-RS").unwrap()),
            RequireFlexSchemasList(current_user(tenant.id)),
        )
        .await
        .expect("schemas should list");
        assert_eq!(listed_schemas.len(), 1);
        assert_eq!(listed_schemas[0].id, created_schema.id);

        let Json(updated_schema) = update_schema(
            State(ctx.clone()),
            CurrentTenant(tenant_ctx.clone()),
            StandaloneOperationLocale(rustok_api::RuntimeLocale::new("sr-Latn-RS").unwrap()),
            RequireFlexSchemasUpdate(current_user(tenant.id)),
            Path(created_schema.id),
            Json(UpdateFlexSchemaRequest {
                name: Some("Лендинг 2".to_string()),
                description: Some("Новое описание".to_string()),
                fields_config: None,
                settings: Some(json!({"layout": "feature-grid"})),
                is_active: Some(true),
                verify_existing_values: None,
            }),
        )
        .await
        .expect("schema should update");
        assert_eq!(updated_schema.name, "Лендинг 2");
        assert_eq!(updated_schema.settings, json!({"layout": "feature-grid"}));

        let Json(created_entry) = create_entry(
            State(ctx.clone()),
            CurrentTenant(tenant_ctx.clone()),
            StandaloneOperationLocale(rustok_api::RuntimeLocale::new("sr-Latn-RS").unwrap()),
            RequireFlexEntriesCreate(current_user(tenant.id)),
            Path(created_schema.id),
            Json(CreateFlexEntryRequest {
                entity_type: None,
                entity_id: None,
                data: json!({"slug": "landing", "title": "Привет"}),
                status: Some("draft".to_string()),
            }),
        )
        .await
        .expect("entry should create");

        assert_eq!(created_entry.schema_id, created_schema.id);
        assert_eq!(
            created_entry.data,
            json!({"slug": "landing", "title": "Привет"})
        );

        // Keep the request reader's positive snapshot, but close the live
        // owner gate. A stale REST admission must not authorize a write.
        use sea_orm::{ColumnTrait, QueryFilter, sea_query::Expr};
        enable_flex_module(&db, tenant.id).await;
        tenant_modules::Entity::update_many()
            .col_expr(tenant_modules::Column::Enabled, Expr::value(false))
            .filter(tenant_modules::Column::TenantId.eq(tenant.id))
            .filter(tenant_modules::Column::ModuleSlug.eq("flex"))
            .exec(&db)
            .await
            .expect("disable fixture tenant intent");
        let denied = update_entry(
            State(ctx.clone()),
            CurrentTenant(tenant_ctx.clone()),
            StandaloneOperationLocale(rustok_api::RuntimeLocale::new("sr-Latn-RS").unwrap()),
            RequireFlexEntriesUpdate(current_user(tenant.id)),
            Path((created_schema.id, created_entry.id)),
            Json(UpdateFlexEntryRequest {
                data: Some(json!({"slug": "landing", "title": "Must not persist"})),
                status: Some("published".to_string()),
            }),
        )
        .await;
        assert!(matches!(
            denied,
            Err(crate::error::Error::InternalServerError)
        ));
        let retained = flex_entries::Entity::find_by_id(created_entry.id)
            .one(&db)
            .await
            .expect("retained entry lookup")
            .expect("disable must not remove entry");
        assert_eq!(retained.status, "draft");

        tenant_modules::Entity::update_many()
            .col_expr(tenant_modules::Column::Enabled, Expr::value(true))
            .filter(tenant_modules::Column::TenantId.eq(tenant.id))
            .filter(tenant_modules::Column::ModuleSlug.eq("flex"))
            .exec(&db)
            .await
            .expect("restore fixture tenant intent");

        let Json(updated_entry) = update_entry(
            State(ctx.clone()),
            CurrentTenant(tenant_ctx.clone()),
            StandaloneOperationLocale(rustok_api::RuntimeLocale::new("sr-Latn-RS").unwrap()),
            RequireFlexEntriesUpdate(current_user(tenant.id)),
            Path((created_schema.id, created_entry.id)),
            Json(UpdateFlexEntryRequest {
                data: Some(json!({"slug": "landing", "title": "Здравствуйте"})),
                status: Some("published".to_string()),
            }),
        )
        .await
        .expect("entry should update");

        assert_eq!(updated_entry.status, "published");
        assert_eq!(
            updated_entry.data,
            json!({"slug": "landing", "title": "Здравствуйте"})
        );

        let Json(listed_entries) = list_entries(
            State(ctx.clone()),
            CurrentTenant(tenant_ctx.clone()),
            StandaloneOperationLocale(rustok_api::RuntimeLocale::new("sr-Latn-RS").unwrap()),
            RequireFlexEntriesList(current_user(tenant.id)),
            Path(created_schema.id),
        )
        .await
        .expect("entries should list");
        assert_eq!(listed_entries.len(), 1);
        assert_eq!(listed_entries[0].id, created_entry.id);

        let Json(fetched_entry) = get_entry(
            State(ctx.clone()),
            CurrentTenant(tenant_ctx.clone()),
            StandaloneOperationLocale(rustok_api::RuntimeLocale::new("sr-Latn-RS").unwrap()),
            RequireFlexEntriesRead(current_user(tenant.id)),
            Path((created_schema.id, created_entry.id)),
        )
        .await
        .expect("entry should resolve");
        assert_eq!(fetched_entry.status, "published");
        assert_eq!(
            fetched_entry.data,
            json!({"slug": "landing", "title": "Здравствуйте"})
        );

        // The same governed owner receives explicit GraphQL locale independently
        // of the admitted presentation language and project default.
        use async_graphql::{EmptySubscription, Schema};
        use flex::graphql::{FlexGraphqlRuntime, FlexMutation, FlexQuery};
        let host = ctx
            .shared_get::<crate::services::host_runtime::SharedHostRuntimeContext>()
            .unwrap()
            .0;
        let gql = Schema::build(FlexQuery, FlexMutation, EmptySubscription)
            .data(FlexGraphqlRuntime::new(
                std::sync::Arc::new(standalone_service(&ctx)),
                db.clone(),
                flex::FieldDefRegistry::new(),
                std::sync::Arc::new(
                    crate::services::field_definition_cache::FieldDefinitionCache::new(),
                ),
                std::sync::Arc::new(
                    crate::services::flex_attached_values::FlexAttachedValuesGraphqlAdapter::new(
                        db.clone(),
                    ),
                ),
            ))
            .data(rustok_api::graphql::GraphqlRuntimeInputs::new(host))
            .data(tenant_ctx.clone())
            .data(rustok_api::AuthContext {
                user_id: user.user.id,
                tenant_id: tenant.id,
                session_id: Uuid::new_v4(),
                permissions: vec![
                    Permission::FLEX_SCHEMAS_READ,
                    Permission::FLEX_SCHEMAS_UPDATE,
                ],
                client_id: None,
                scopes: vec![],
                grant_type: "direct".into(),
            })
            .data(rustok_api::RequestContext {
                tenant_id: tenant.id,
                user_id: Some(user.user.id),
                correlation_id: "flex-language-test".into(),
                channel_id: None,
                channel_slug: None,
                channel_resolution_source: None,
                locale: "en".into(),
            })
            .finish();
        let response = gql.execute(format!(r#"mutation {{ updateFlexSchema(id: "{}", locale: "fr", input: {{name: "French schema"}}) {{ name }} }}"#, created_schema.id)).await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        assert_eq!(
            response.data.into_json().unwrap()["updateFlexSchema"]["name"],
            "French schema"
        );
        let original = gql
            .execute(format!(
                r#"{{ flexSchema(id: "{}", locale: "sr-Latn-RS") {{ name }} }}"#,
                created_schema.id
            ))
            .await;
        assert!(original.errors.is_empty(), "{:?}", original.errors);
        assert_eq!(
            original.data.into_json().unwrap()["flexSchema"]["name"],
            "Лендинг 2"
        );
        let refused = gql.execute(format!(r#"mutation {{ updateFlexSchema(id: "{}", locale: "und", input: {{name: "Invalid"}}) {{ name }} }}"#, created_schema.id)).await;
        assert!(!refused.errors.is_empty());

        let Json(delete_entry_response) = delete_entry(
            State(ctx.clone()),
            CurrentTenant(tenant_ctx.clone()),
            RequireFlexEntriesDelete(current_user(tenant.id)),
            Path((created_schema.id, created_entry.id)),
        )
        .await
        .expect("entry should delete");
        assert!(delete_entry_response.success);
        assert!(
            flex_entries::Entity::find_by_id(created_entry.id)
                .one(&db)
                .await
                .expect("entry lookup should succeed")
                .is_none()
        );

        let Json(delete_schema_response) = delete_schema(
            State(ctx),
            CurrentTenant(tenant_ctx),
            RequireFlexSchemasDelete(user),
            Path(created_schema.id),
        )
        .await
        .expect("schema should delete");
        assert!(delete_schema_response.success);
        assert!(
            flex_schemas::Entity::find_by_id(created_schema.id)
                .one(&db)
                .await
                .expect("schema lookup should succeed")
                .is_none()
        );
    }

    #[tokio::test]
    async fn create_schema_rejects_invalid_fields_config_payload() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant = tenants::ActiveModel::new("Flex Tenant", "flex-rest-invalid")
            .insert(&db)
            .await
            .expect("tenant should insert for invalid payload test");
        let ctx = test_runtime_context(db.clone(), tenant.id, Some(true));

        let error = create_schema(
            State(ctx),
            CurrentTenant(tenant_context(&tenant)),
            StandaloneOperationLocale(rustok_api::RuntimeLocale::new("en").unwrap()),
            RequireFlexSchemasCreate(current_user(tenant.id)),
            Json(CreateFlexSchemaRequest {
                slug: "broken".to_string(),
                name: "Broken".to_string(),
                description: None,
                fields_config: json!({"not": "an array"}),
                settings: None,
                is_active: None,
            }),
        )
        .await
        .expect_err("invalid fields config must be rejected");

        match error {
            crate::error::Error::BadRequest(message) => {
                assert!(message.contains("fields_config must be a valid JSON array"));
            }
            other => panic!("expected bad request, got {other:?}"),
        }
    }

    #[test]
    fn maps_flex_rest_errors_to_stable_http_error_kinds() {
        use axum::http::StatusCode;
        use axum::response::IntoResponse;
        use rustok_core::field_schema::FlexError;

        let not_found = map_flex_rest_error(FlexError::NotFound(Uuid::new_v4()));
        assert_eq!(not_found.into_response().status(), StatusCode::NOT_FOUND);

        let validation =
            map_flex_rest_error(FlexError::InvalidFieldKey("invalid field".to_string()));
        assert_eq!(validation.into_response().status(), StatusCode::BAD_REQUEST);

        let internal = map_flex_rest_error(FlexError::Database("db connection lost".to_string()));
        assert_eq!(
            internal.into_response().status(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }
}
