//! Host-only lifecycle operations for tenant identity, not storefronts.

use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderValue, StatusCode, header},
    response::Response,
    routing::{get, put},
};
use rustok_api::{HostAuthority, HostAuthorityContext};
use rustok_auth::{
    AuthLifecycleMutationError, AuthUserBootstrapDbWriter, AuthUserBootstrapRequest,
    validate_password_policy,
};
use rustok_core::{Rbac, UserRole};
use rustok_rbac::RbacRoleAssignmentDbWriter;
use rustok_tenant::{
    CreateTenantInput, TenantError, TenantResponse, TenantService, UpdateTenantInput,
};
use sea_orm::TransactionTrait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::common::settings::TenantRuntimeProfile;
use crate::error::{Error, Result};
use crate::services::event_bus::transactional_event_bus_from_context;
use crate::services::server_runtime_context::{ServerAuthRuntime, ServerRuntimeContext};

pub(crate) const PATH: &str = "/api/operator/tenants";
const MAX_PER_PAGE: u64 = 100;

#[derive(Deserialize)]
struct ListTenants {
    page: Option<u64>,
    per_page: Option<u64>,
}

#[derive(Serialize)]
struct TenantPage {
    tenants: Vec<Company>,
    total: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateCompany {
    name: String,
    slug: String,
    domain: Option<String>,
    admin: InitialAdmin,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InitialAdmin {
    email: String,
    name: String,
    password: String,
    // Only a host operator can explicitly attest to external verification.
    #[serde(default)]
    email_verified: bool,
}

#[derive(Serialize)]
struct Company {
    id: Uuid,
    slug: String,
    name: String,
    domain: Option<String>,
    is_active: bool,
    created_at: String,
    updated_at: String,
}

impl From<TenantResponse> for Company {
    fn from(tenant: TenantResponse) -> Self {
        Self {
            id: tenant.id,
            slug: tenant.slug,
            name: tenant.name,
            domain: tenant.domain,
            is_active: tenant.is_active,
            created_at: tenant.created_at,
            updated_at: tenant.updated_at,
        }
    }
}

#[derive(Serialize)]
struct CreatedCompany {
    tenant: Company,
    admin_id: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetActive {
    is_active: bool,
}

fn require_authority(
    ctx: &ServerRuntimeContext,
    authority: HostAuthorityContext,
    required: HostAuthority,
) -> Result<()> {
    if !authority.allows(required) {
        return Err(Error::Forbidden("Host manage authority is required".into()));
    }
    if ctx.settings().tenant.profile != TenantRuntimeProfile::MultiTenant {
        return Err(Error::NotFound);
    }
    Ok(())
}

fn write_service(ctx: &ServerRuntimeContext) -> TenantService {
    TenantService::with_event_bus(ctx.db_clone(), transactional_event_bus_from_context(ctx))
}

fn tenant_error(error: TenantError) -> Error {
    match error {
        TenantError::NotFound => Error::NotFound,
        TenantError::Validation(message) => Error::Validation(message),
        TenantError::SlugAlreadyExists(_) | TenantError::DomainAlreadyExists(_) => {
            Error::Conflict(error.to_string())
        }
        TenantError::EventPublish(_) => {
            tracing::error!("Tenant operator request could not publish the owner outbox event");
            Error::InternalServerError
        }
        _ => Error::InternalServerError,
    }
}

async fn list(
    State(ctx): State<ServerRuntimeContext>,
    authority: HostAuthorityContext,
    Query(query): Query<ListTenants>,
) -> Result<Json<TenantPage>> {
    require_authority(&ctx, authority, HostAuthority::Read)?;
    let page = query.page.unwrap_or(1);
    let per_page = query.per_page.unwrap_or(25);
    if page == 0 || !(1..=MAX_PER_PAGE).contains(&per_page) {
        return Err(Error::Validation("Invalid tenant pagination".into()));
    }
    let (tenants, total) = TenantService::new(ctx.db_clone())
        .list_tenants(page, per_page)
        .await
        .map_err(tenant_error)?;
    Ok(Json(TenantPage {
        tenants: tenants.into_iter().map(Company::from).collect(),
        total,
    }))
}

async fn detail(
    State(ctx): State<ServerRuntimeContext>,
    authority: HostAuthorityContext,
    Path(id): Path<Uuid>,
) -> Result<Json<Company>> {
    require_authority(&ctx, authority, HostAuthority::Read)?;
    TenantService::new(ctx.db_clone())
        .get_tenant(id)
        .await
        .map(Company::from)
        .map(Json)
        .map_err(tenant_error)
}

async fn create(
    State(runtime): State<ServerAuthRuntime>,
    authority: HostAuthorityContext,
    Json(input): Json<CreateCompany>,
) -> Result<(StatusCode, Json<CreatedCompany>)> {
    let ctx = runtime.runtime_ctx();
    require_authority(ctx, authority, HostAuthority::Manage)?;
    let auth_config = runtime.require_auth_config()?;
    validate_password_policy(&input.admin.password, auth_config.min_password_length())
        .map_err(|error| Error::Validation(error.to_string()))?;

    let txn = ctx.db().begin().await?;
    let company = async {
        let tenant = write_service(ctx)
            .create_tenant_in_transaction(
                &txn,
                CreateTenantInput {
                    name: input.name,
                    slug: input.slug,
                    domain: input.domain,
                },
            )
            .await
            .map_err(tenant_error)?;

        let admin = AuthUserBootstrapDbWriter::ensure_user_on(
            &txn,
            AuthUserBootstrapRequest {
                tenant_id: tenant.id,
                email: input.admin.email,
                name: input.admin.name,
                password: input.admin.password,
                email_verified: input.admin.email_verified,
            },
        )
        .await
        .map_err(|error| match error {
            AuthLifecycleMutationError::Validation(message) => Error::Validation(message),
            _ => {
                tracing::error!("Tenant operator request could not provision the initial identity");
                Error::InternalServerError
            }
        })?;
        if !admin.created {
            // This tenant was just created. Do not promote or overwrite an
            // account supplied by a trigger or unexpected owner behavior.
            return Err(Error::Conflict(
                "Initial administrator already exists".into(),
            ));
        }
        let role = UserRole::Admin;
        RbacRoleAssignmentDbWriter::assign_role_on(&txn, tenant.id, admin.id, role.clone())
            .await
            .map_err(|_| {
                tracing::error!("Tenant operator request could not assign the initial tenant role");
                Error::InternalServerError
            })?;

        let has_admin_role =
            rustok_rbac::has_system_role_membership_on(&txn, tenant.id, admin.id, &role).await?;
        let grants =
            rustok_rbac::resolve_persisted_permissions_on(&txn, &tenant.id, &admin.id).await?;
        let expected = Rbac::permissions_for_role(&role);
        if !has_admin_role
            || expected
                .iter()
                .any(|permission| !grants.contains(permission))
            || grants
                .iter()
                .any(|permission| !expected.contains(permission))
        {
            tracing::error!(
                "Tenant operator request found an unexpected initial role or grant set"
            );
            return Err(Error::InternalServerError);
        }

        Ok(CreatedCompany {
            tenant: tenant.into(),
            admin_id: admin.id,
        })
    }
    .await;
    let company = match company {
        Ok(company) => {
            txn.commit().await?;
            company
        }
        Err(error) => {
            txn.rollback().await?;
            return Err(error);
        }
    };

    tracing::info!(
        host_operator_id = %authority.actor_id(),
        tenant_id = %company.tenant.id,
        admin_id = %company.admin_id,
        "Host operator provisioned a tenant",
    );
    Ok((StatusCode::CREATED, Json(company)))
}

async fn set_active(
    State(ctx): State<ServerRuntimeContext>,
    authority: HostAuthorityContext,
    Path(id): Path<Uuid>,
    Json(input): Json<SetActive>,
) -> Result<Json<Company>> {
    require_authority(&ctx, authority, HostAuthority::Manage)?;
    let tenant = write_service(&ctx)
        .update_tenant(
            id,
            UpdateTenantInput {
                name: None,
                domain: None,
                is_active: Some(input.is_active),
                settings: None,
            },
        )
        .await
        .map_err(tenant_error)?;
    tracing::info!(
        host_operator_id = %authority.actor_id(),
        tenant_id = %tenant.id,
        is_active = tenant.is_active,
        "Host operator set tenant activity",
    );
    Ok(Json(tenant.into()))
}

async fn no_store(mut response: Response) -> Response {
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response
}

pub(crate) fn router() -> crate::routes::ServerRouter {
    axum::Router::new()
        .route(PATH, get(list).post(create))
        .route("/api/operator/tenants/{id}", get(detail))
        .route("/api/operator/tenants/{id}/active", put(set_active))
        .route_layer(axum::middleware::map_response(no_store))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        body::{Body, to_bytes},
        http::Request,
        middleware,
    };
    use rustok_core::events::EventTransport;
    use rustok_migrations::SqliteTestMigrator;
    use rustok_outbox::OutboxTransport;
    use serde_json::{Value, json};
    use std::sync::Arc;
    use tower::ServiceExt;

    async fn operator_router() -> (Router, ServerRuntimeContext) {
        let db = rustok_test_utils::db::setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
        ctx.shared_insert(Arc::new(OutboxTransport::new(db)) as Arc<dyn EventTransport>);
        let auth_config =
            crate::auth::test_auth_config("test-secret-must-be-at-least-32-bytes-long".into());
        let app = router()
            .route_layer(middleware::from_fn_with_state(
                ctx.clone(),
                crate::middleware::tenant::resolve,
            ))
            .with_state(ServerAuthRuntime::new(ctx.clone(), auth_config));
        (app, ctx)
    }

    async fn request(
        app: &Router,
        method: &str,
        path: &str,
        authority: Option<HostAuthorityContext>,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        if let Some(authority) = authority {
            request.extensions_mut().insert(authority);
        }
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
        let bytes = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    fn company(email: &str) -> Value {
        json!({
            "slug": "operator-company",
            "name": "Operator Company",
            "admin": {
                "name": "Initial Administrator",
                "email": email,
                "password": "A-test-only-initial-password-9876",
                "email_verified": true
            }
        })
    }

    #[tokio::test]
    async fn operator_routes_distinguish_host_manage_from_read_and_absence() {
        let (app, _) = operator_router().await;
        let read = HostAuthorityContext::read(Uuid::new_v4());
        assert_eq!(
            request(&app, "GET", PATH, None, Value::Null).await.0,
            StatusCode::FORBIDDEN,
        );
        assert_eq!(
            request(&app, "GET", PATH, read, Value::Null).await.0,
            StatusCode::OK,
        );
        assert_eq!(
            request(&app, "POST", PATH, read, company("operator@example.test"))
                .await
                .0,
            StatusCode::FORBIDDEN,
        );
    }

    #[tokio::test]
    async fn operator_provisions_atomically_and_manages_inactive_tenant_without_tenant_context() {
        let (app, ctx) = operator_router().await;
        let manage = HostAuthorityContext::manage(Uuid::new_v4());
        assert_eq!(
            request(&app, "POST", PATH, manage, company("not-an-email"))
                .await
                .0,
            StatusCode::BAD_REQUEST,
        );
        assert!(matches!(
            TenantService::new(ctx.db_clone())
                .get_tenant_by_slug("operator-company")
                .await,
            Err(TenantError::NotFound)
        ));

        let input = company("operator@example.test");
        let (status, created) = request(&app, "POST", PATH, manage, input.clone()).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        assert!(created["admin_id"].as_str().is_some());
        assert_eq!(created["tenant"]["is_active"], true);
        assert!(created["tenant"].get("settings").is_none());
        assert_eq!(
            request(&app, "POST", PATH, manage, input).await.0,
            StatusCode::CONFLICT,
        );

        let id = created["tenant"]["id"].as_str().unwrap();
        let detail_path = format!("{PATH}/{id}");
        let active_path = format!("{detail_path}/active");
        let (_, disabled) = request(
            &app,
            "PUT",
            &active_path,
            manage,
            json!({"is_active": false}),
        )
        .await;
        assert_eq!(disabled["is_active"], false);
        assert_eq!(
            request(&app, "GET", &detail_path, manage, Value::Null)
                .await
                .0,
            StatusCode::OK,
        );
        let (status, enabled) = request(
            &app,
            "PUT",
            &active_path,
            manage,
            json!({"is_active": true}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(enabled["is_active"], true);
    }
}
