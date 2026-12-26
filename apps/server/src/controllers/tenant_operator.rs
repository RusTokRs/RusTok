//! Tenant lifecycle adapters for host operators and Root Tenant administrators.

use axum::{
    Extension, Json,
    extract::{Path, Query, State},
    http::{HeaderValue, StatusCode, header},
    response::Response,
    routing::{get, put},
};
use rustok_api::{
    AuthContext, AuthPrincipalContext, HostAuthority, HostAuthorityContext, PortError,
    PortErrorKind,
};
use rustok_auth::{
    AdminCredentialRequest, AuthAdminCredentialResolver, AuthAdminMutationContext,
    AuthAdminMutationError, AuthLifecycleMutationError, AuthUserBootstrapDbWriter,
    AuthUserBootstrapRequest, validate_password_policy,
};
use rustok_core::{ModuleRegistry, Rbac, UserRole, tenant_validation::TenantIdentifierValidator};
use rustok_modules::{
    ControlPlaneInfrastructure, ModuleCommandContext, ModuleControlPlane, NativeModuleAssignment,
    NativeModuleGrant, NativeModuleGrantCommand,
};
use rustok_rbac::RbacRoleAssignmentDbWriter;
use rustok_tenant::{
    CreateTenantInput, TenantError, TenantResponse, TenantService, UpdateTenantInput,
};
use sea_orm::{ConnectionTrait, DatabaseTransaction, TransactionTrait};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;

use crate::common::settings::{TenantResolutionMode, TenantRuntimeProfile};
use crate::error::{Error, Result};
use crate::extractors::tenant::CurrentTenant;
use crate::modules::ManifestManager;
use crate::services::auth_admin_mutation_provider::ServerAuthAdminMutationProvider;
use crate::services::event_bus::transactional_event_bus_from_context;
use crate::services::platform_composition::PlatformCompositionService;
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

#[derive(Serialize)]
struct RootTenantPage {
    root_tenant_id: Uuid,
    active_profile: TenantRuntimeProfile,
    routing_domain_required: bool,
    #[serde(flatten)]
    page: TenantPage,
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
    tenant_page(&ctx, query).await
}

async fn tenant_page(ctx: &ServerRuntimeContext, query: ListTenants) -> Result<Json<TenantPage>> {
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
    let company = provision_company(&runtime, input, None).await?;
    tracing::info!(
        host_operator_id = %authority.actor_id(),
        tenant_id = %company.tenant.id,
        admin_id = %company.admin_id,
        "Host operator provisioned a tenant",
    );
    Ok((StatusCode::CREATED, Json(company)))
}

async fn provision_company(
    runtime: &ServerAuthRuntime,
    input: CreateCompany,
    authority: Option<&RootWriteAuthority>,
) -> Result<CreatedCompany> {
    let ctx = runtime.runtime_ctx();
    let auth_config = runtime.require_auth_config()?;
    validate_password_policy(&input.admin.password, auth_config.min_password_length())
        .map_err(|error| Error::Validation(error.to_string()))?;

    let txn = ctx.db().begin().await?;
    let company = async {
        let authority = match authority {
            Some(authority) => Some((
                authority,
                authority
                    .lock_and_check(&txn)
                    .await
                    .map_err(root_port_error)?,
            )),
            None => None,
        };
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

        if let Some((authority, deadline)) = authority {
            authority
                .settle(&txn, deadline)
                .await
                .map_err(root_port_error)?;
        }
        Ok(CreatedCompany {
            tenant: tenant.into(),
            admin_id: admin.id,
        })
    }
    .await;
    match company {
        Ok(company) => {
            txn.commit().await?;
            Ok(company)
        }
        Err(error) => {
            txn.rollback().await?;
            Err(error)
        }
    }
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

#[derive(Clone, Copy)]
struct RootActor {
    tenant_id: Uuid,
    user_id: Uuid,
}

impl RootActor {
    async fn authorize(
        ctx: &ServerRuntimeContext,
        tenant_id: Uuid,
        auth: &AuthContext,
        principal: AuthPrincipalContext,
    ) -> Result<Self> {
        rustok_rbac::require_direct_control_plane_user(
            rustok_rbac::RbacControlPlanePrincipal {
                tenant_id: auth.tenant_id,
                principal_kind: principal.kind,
            },
            tenant_id,
        )
        .map_err(|_| root_port_error(root_forbidden()))?;
        crate::services::rbac_request_scope::ensure_scope_authority(
            Some(ctx.db()),
            &tenant_id,
            &auth.user_id,
        )
        .await?;
        let actor = Self {
            tenant_id,
            user_id: auth.user_id,
        };
        actor.check(ctx.db()).await.map_err(root_port_error)?;
        Ok(actor)
    }

    async fn check(self, db: &impl ConnectionTrait) -> Result<(), PortError> {
        let root = TenantService::root_tenant_id(db)
            .await
            .map_err(root_unavailable)?;
        if root != Some(self.tenant_id)
            || !rustok_rbac::has_system_role_membership_on(
                db,
                self.tenant_id,
                self.user_id,
                &UserRole::SuperAdmin,
            )
            .await
            .map_err(root_unavailable)?
        {
            return Err(root_forbidden());
        }
        Ok(())
    }
}

struct RootWriteAuthority {
    actor: RootActor,
    credential: AuthAdminMutationContext,
    provider: ServerAuthAdminMutationProvider,
}

impl RootWriteAuthority {
    async fn prepare(
        runtime: &ServerAuthRuntime,
        actor: RootActor,
        auth: &AuthContext,
        principal: AuthPrincipalContext,
    ) -> Result<Self> {
        let ctx = runtime.runtime_ctx();
        let provider =
            ServerAuthAdminMutationProvider::new(ctx, runtime.require_auth_config()?.clone());
        let credential = provider
            .bind(
                AdminCredentialRequest {
                    tenant_id: actor.tenant_id,
                    user_id: actor.user_id,
                    session_id: auth.session_id,
                    client_id: auth.client_id,
                    grant_type: &auth.grant_type,
                    scopes: &auth.scopes,
                },
                principal.kind,
                None,
            )
            .map_err(|_| root_port_error(root_forbidden()))?;
        rustok_auth::application_clock::admit_now(ctx.db())
            .await
            .map_err(|error| root_port_error(root_unavailable(error)))?;
        Ok(Self {
            actor,
            credential,
            provider,
        })
    }

    async fn lock_and_check(
        &self,
        tx: &DatabaseTransaction,
    ) -> Result<chrono::DateTime<chrono::Utc>, PortError> {
        let deadline = self
            .provider
            .lock_direct_admin_credential(tx, &self.credential)
            .await
            .map_err(root_credential_error)?;
        rustok_rbac::lock_actor_role_grants_on(tx, self.actor.tenant_id, self.actor.user_id)
            .await
            .map_err(root_unavailable)?;
        self.actor
            .check(tx)
            .await
            .map_err(|error| error.with_retryable(true))?;
        Ok(deadline)
    }

    async fn settle(
        &self,
        tx: &DatabaseTransaction,
        deadline: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), PortError> {
        self.provider
            .settle_direct_admin_credential(tx, &self.credential, deadline)
            .await
            .map_err(root_credential_error)
    }
}

fn root_credential_error(error: AuthAdminMutationError) -> PortError {
    match error {
        AuthAdminMutationError::Unauthorized | AuthAdminMutationError::Forbidden(_) => {
            root_forbidden().with_retryable(true)
        }
        error => root_unavailable(error),
    }
}

fn root_forbidden() -> PortError {
    PortError::forbidden(
        "tenant.root_authority_required",
        "Root Tenant SuperAdmin session is required",
    )
}

fn root_unavailable(error: impl std::fmt::Display) -> PortError {
    PortError::unavailable("tenant.root_authority_unavailable", error.to_string())
}

fn root_port_error(error: PortError) -> Error {
    match error.kind {
        PortErrorKind::Validation => Error::Validation(error.message),
        PortErrorKind::NotFound => Error::NotFound,
        PortErrorKind::Conflict => Error::Conflict(error.message),
        PortErrorKind::Forbidden => Error::Forbidden(error.message),
        _ => {
            tracing::warn!(code = %error.code, %error, "Root Tenant operation unavailable");
            Error::Http(rustok_web::HttpError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "unavailable",
                "Root Tenant operation unavailable",
            ))
        }
    }
}

async fn root_list(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    Query(query): Query<ListTenants>,
) -> Result<Json<RootTenantPage>> {
    let root = RootActor::authorize(&ctx, tenant.id, &auth, principal).await?;
    let Json(page) = tenant_page(&ctx, query).await?;
    Ok(Json(RootTenantPage {
        root_tenant_id: root.tenant_id,
        active_profile: ctx.settings().tenant.profile,
        routing_domain_required: ctx.settings().tenant.resolution == TenantResolutionMode::Host,
        page,
    }))
}

async fn root_access(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    auth: AuthContext,
    principal: AuthPrincipalContext,
) -> Result<StatusCode> {
    RootActor::authorize(&ctx, tenant.id, &auth, principal).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn root_detail(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    Path(id): Path<Uuid>,
) -> Result<Json<Company>> {
    let root = RootActor::authorize(&ctx, tenant.id, &auth, principal).await?;
    require_target_profile(&ctx, root, id)?;
    TenantService::new(ctx.db_clone())
        .get_tenant(id)
        .await
        .map(Company::from)
        .map(Json)
        .map_err(tenant_error)
}

async fn root_create(
    State(runtime): State<ServerAuthRuntime>,
    CurrentTenant(tenant): CurrentTenant,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    Json(input): Json<CreateCompany>,
) -> Result<(StatusCode, Json<CreatedCompany>)> {
    let ctx = runtime.runtime_ctx();
    let root = RootActor::authorize(ctx, tenant.id, &auth, principal).await?;
    if ctx.settings().tenant.profile != TenantRuntimeProfile::MultiTenant {
        return Err(Error::Conflict(
            "Tenant creation requires the multi-tenant profile".into(),
        ));
    }
    if input.admin.email_verified {
        return Err(Error::Validation(
            "Initial password account must verify its email".into(),
        ));
    }
    let routing = &ctx.settings().tenant;
    match routing.resolution {
        TenantResolutionMode::Host => {
            let domain = input
                .domain
                .as_deref()
                .ok_or_else(|| Error::Validation("Host routing requires a tenant domain".into()))?;
            TenantIdentifierValidator::validate_host(domain)
                .map_err(|error| Error::Validation(error.to_string()))?;
        }
        TenantResolutionMode::Subdomain => {
            let slug = TenantIdentifierValidator::validate_slug(&input.slug)
                .map_err(|error| Error::Validation(error.to_string()))?;
            if !routing.base_domains.iter().any(|base| {
                TenantIdentifierValidator::validate_host(&format!("{slug}.{base}")).is_ok_and(
                    |host| {
                        crate::middleware::tenant::subdomain_identifier(
                            &host,
                            &routing.base_domains,
                        )
                        .is_ok_and(|resolved| resolved == slug)
                    },
                )
            }) {
                return Err(Error::Validation(
                    "Tenant slug must form a valid hostname with a configured base domain".into(),
                ));
            }
        }
        TenantResolutionMode::Header => {}
    }
    let authority = RootWriteAuthority::prepare(&runtime, root, &auth, principal).await?;
    let company = provision_company(&runtime, input, Some(&authority)).await?;
    tracing::info!(
        actor_id = %root.user_id, acting_tenant_id = %root.tenant_id,
        tenant_id = %company.tenant.id, "Root Tenant administrator provisioned a tenant",
    );
    Ok((StatusCode::CREATED, Json(company)))
}

async fn root_set_active(
    State(runtime): State<ServerAuthRuntime>,
    CurrentTenant(tenant): CurrentTenant,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    Path(id): Path<Uuid>,
    Json(input): Json<SetActive>,
) -> Result<Json<Company>> {
    let ctx = runtime.runtime_ctx();
    let root = RootActor::authorize(ctx, tenant.id, &auth, principal).await?;
    require_target_profile(ctx, root, id)?;
    let authority = RootWriteAuthority::prepare(&runtime, root, &auth, principal).await?;
    let tx = ctx.db().begin().await?;
    let deadline = authority
        .lock_and_check(&tx)
        .await
        .map_err(root_port_error)?;
    let tenant = write_service(ctx)
        .update_tenant_in_transaction(
            &tx,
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
    authority
        .settle(&tx, deadline)
        .await
        .map_err(root_port_error)?;
    tx.commit().await?;
    tracing::info!(
        actor_id = %root.user_id, acting_tenant_id = %root.tenant_id,
        tenant_id = %id, active = input.is_active, "Root Tenant administrator set tenant activity",
    );
    Ok(Json(tenant.into()))
}

fn require_target_profile(ctx: &ServerRuntimeContext, root: RootActor, target: Uuid) -> Result<()> {
    if ctx.settings().tenant.profile == TenantRuntimeProfile::MultiTenant
        || target == root.tenant_id
    {
        Ok(())
    } else {
        Err(Error::NotFound)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetNativeModuleGrant {
    allowed: bool,
    expected_revision: u64,
    idempotency_key: Uuid,
}

async fn native_grant_writer<'a>(
    ctx: &ServerRuntimeContext,
    registry: &'a ModuleRegistry,
) -> Result<rustok_modules::ModuleLifecycleDbWriter<'a>> {
    let manifest = PlatformCompositionService::active_manifest(ctx.db())
        .await
        .map_err(|error| root_port_error(root_unavailable(error)))?;
    let co_requisites = ManifestManager::module_policy_corequisites(&manifest)
        .map_err(|error| root_port_error(root_unavailable(error)))?;
    let events = Arc::new(transactional_event_bus_from_context(ctx));
    let infrastructure =
        ControlPlaneInfrastructure::default().with_transactional_event_writer(events);
    Ok(
        ModuleControlPlane::with_infrastructure(ctx.db_clone(), infrastructure)
            .lifecycle(registry, manifest.settings.default_enabled)
            .with_corequisites(co_requisites),
    )
}

async fn root_module_grant(
    State(ctx): State<ServerRuntimeContext>,
    Extension(registry): Extension<ModuleRegistry>,
    CurrentTenant(tenant): CurrentTenant,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    Path((id, slug)): Path<(Uuid, String)>,
) -> Result<Json<NativeModuleGrant>> {
    let root = RootActor::authorize(&ctx, tenant.id, &auth, principal).await?;
    require_target_profile(&ctx, root, id)?;
    TenantService::new(ctx.db_clone())
        .get_tenant(id)
        .await
        .map_err(tenant_error)?;
    native_grant_writer(&ctx, &registry)
        .await?
        .native_module_grant(id, &slug)
        .await
        .map(Json)
        .map_err(root_port_error)
}

async fn root_module_assignments(
    State(ctx): State<ServerRuntimeContext>,
    Extension(registry): Extension<ModuleRegistry>,
    CurrentTenant(tenant): CurrentTenant,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<NativeModuleAssignment>>> {
    let root = RootActor::authorize(&ctx, tenant.id, &auth, principal).await?;
    require_target_profile(&ctx, root, id)?;
    TenantService::new(ctx.db_clone())
        .get_tenant(id)
        .await
        .map_err(tenant_error)?;
    native_grant_writer(&ctx, &registry)
        .await?
        .native_module_assignments(id)
        .await
        .map(Json)
        .map_err(root_port_error)
}

async fn root_set_module_grant(
    State(runtime): State<ServerAuthRuntime>,
    Extension(registry): Extension<ModuleRegistry>,
    CurrentTenant(tenant): CurrentTenant,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    Path((id, slug)): Path<(Uuid, String)>,
    Json(input): Json<SetNativeModuleGrant>,
) -> Result<Json<NativeModuleGrant>> {
    let ctx = runtime.runtime_ctx();
    let root = RootActor::authorize(ctx, tenant.id, &auth, principal).await?;
    require_target_profile(ctx, root, id)?;
    TenantService::new(ctx.db_clone())
        .get_tenant(id)
        .await
        .map_err(tenant_error)?;
    let key = input.idempotency_key;
    let authority = RootWriteAuthority::prepare(&runtime, root, &auth, principal).await?;
    let result = native_grant_writer(ctx, &registry)
        .await?
        .set_native_module_grant(
            NativeModuleGrantCommand {
                acting_tenant_id: root.tenant_id,
                module_slug: slug,
                allowed: input.allowed,
                expected_revision: input.expected_revision,
                context: ModuleCommandContext {
                    actor_id: root.user_id,
                    tenant_id: Some(id),
                    trace_id: rustok_telemetry::current_trace_id()
                        .filter(|id| !id.is_empty())
                        .unwrap_or_else(|| format!("root-tenant:{key}")),
                    correlation_id: key,
                    idempotency_key: key,
                },
            },
            move |tx| {
                Box::pin(async move {
                    let deadline = authority.lock_and_check(tx).await?;
                    Ok((authority, deadline))
                })
            },
            |tx, (authority, deadline)| {
                Box::pin(async move { authority.settle(tx, deadline).await })
            },
        )
        .await
        .map_err(root_port_error)?;
    ctx.effective_policy_cache().invalidate_tenant(id);
    tracing::info!(
        actor_id = %root.user_id, acting_tenant_id = %root.tenant_id, tenant_id = %id,
        module_slug = %result.module_slug, revision = result.revision, allowed = result.allowed,
        command_id = %key, "Root Tenant administrator received a native module grant receipt",
    );
    Ok(Json(result))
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
        .route("/api/root/tenants", get(root_list).post(root_create))
        .route("/api/root/tenants/access", get(root_access))
        .route("/api/root/tenants/{id}", get(root_detail))
        .route("/api/root/tenants/{id}/active", put(root_set_active))
        .route(
            "/api/root/tenants/{id}/modules",
            get(root_module_assignments),
        )
        .route(
            "/api/root/tenants/{id}/modules/{slug}",
            get(root_module_grant).put(root_set_module_grant),
        )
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
    async fn root_management_checks_current_system_membership_in_the_routed_tenant() {
        use crate::models::{sessions, users};
        use crate::services::rbac_request_scope::{RbacRequestScope, with_rbac_request_scope};
        use rustok_api::AuthPrincipalKind;
        use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Set};

        let (_, ctx) = operator_router().await;
        let tx = ctx.db().begin().await.unwrap();
        let mut principals = Vec::new();
        for slug in ["root-authority", "customer-authority"] {
            let tenant = write_service(&ctx)
                .create_tenant_in_transaction(
                    &tx,
                    CreateTenantInput {
                        name: slug.into(),
                        slug: slug.into(),
                        domain: None,
                    },
                )
                .await
                .unwrap();
            let user = AuthUserBootstrapDbWriter::ensure_user_on(
                &tx,
                AuthUserBootstrapRequest {
                    tenant_id: tenant.id,
                    email: format!("{slug}@example.test"),
                    name: "Administrator".into(),
                    password: "test-super-admin-password".into(),
                    email_verified: true,
                },
            )
            .await
            .unwrap();
            RbacRoleAssignmentDbWriter::assign_role_on(
                &tx,
                tenant.id,
                user.id,
                UserRole::SuperAdmin,
            )
            .await
            .unwrap();
            principals.push(AuthContext {
                user_id: user.id,
                session_id: Uuid::new_v4(),
                tenant_id: tenant.id,
                permissions: Rbac::permissions_for_role(&UserRole::SuperAdmin)
                    .iter()
                    .cloned()
                    .collect(),
                client_id: None,
                scopes: vec![],
                grant_type: "direct".into(),
            });
        }
        let mut root = principals.remove(0);
        let customer = principals.remove(0);
        TenantService::bind_root_tenant_in_transaction(&tx, root.tenant_id)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let direct = AuthPrincipalContext::new(AuthPrincipalKind::DirectUser);
        assert!(
            RootActor::authorize(&ctx, root.tenant_id, &root, direct)
                .await
                .is_ok()
        );
        assert!(matches!(
            RootActor::authorize(&ctx, customer.tenant_id, &customer, direct).await,
            Err(Error::Forbidden(_))
        ));
        assert!(matches!(
            RootActor::authorize(
                &ctx,
                root.tenant_id,
                &root,
                AuthPrincipalContext::new(AuthPrincipalKind::Service)
            )
            .await,
            Err(Error::Forbidden(_))
        ));

        let session = sessions::ActiveModel::new(
            root.tenant_id,
            root.user_id,
            "root-session-fixture".into(),
            chrono::Utc::now() + chrono::Duration::hours(1),
            None,
            None,
        )
        .insert(ctx.db())
        .await
        .unwrap();
        root.session_id = session.id;
        let current = crate::extractors::auth::CurrentUser {
            user: users::Entity::find_by_id(root.user_id)
                .one(ctx.db())
                .await
                .unwrap()
                .unwrap(),
            session_id: session.id,
            permissions: root.permissions.clone(),
            inferred_role: UserRole::SuperAdmin,
            actor_kind: rustok_core::SecurityActorKind::User,
            principal_kind: AuthPrincipalKind::DirectUser,
            client_id: None,
            scopes: vec![],
            grant_type: "direct".into(),
            access_token_expires_at: chrono::Utc::now() + chrono::Duration::minutes(10),
            rbac_epoch: crate::services::rbac_runtime::request_authority_epoch(
                root.tenant_id,
                root.user_id,
            )
            .unwrap(),
            static_authority_revision: Some(Arc::new(
                rustok_rbac::read_static_actor_authority_revision_on(
                    ctx.db(),
                    root.tenant_id,
                    root.user_id,
                )
                .await
                .unwrap(),
            )),
            oauth_credential: None,
            module_policy_authority: None,
        };
        let scope = RbacRequestScope::authenticated(&current, current.access_token_expires_at);
        with_rbac_request_scope(Some(scope), async {
            let runtime = ServerAuthRuntime::new(
                ctx.clone(),
                crate::auth::test_auth_config("test-secret-must-be-at-least-32-bytes-long".into()),
            );
            let actor = RootActor::authorize(&ctx, root.tenant_id, &root, direct)
                .await
                .unwrap();
            let authority = RootWriteAuthority::prepare(&runtime, actor, &root, direct)
                .await
                .unwrap();
            let tx = ctx.db().begin().await.unwrap();
            let deadline = authority.lock_and_check(&tx).await.unwrap();
            authority.settle(&tx, deadline).await.unwrap();
            let expired = authority
                .settle(&tx, chrono::Utc::now() - chrono::Duration::seconds(1))
                .await
                .unwrap_err();
            assert_eq!(expired.kind, PortErrorKind::Forbidden);
            tx.rollback().await.unwrap();

            sessions::ActiveModel {
                id: Set(session.id),
                revoked_at: Set(Some(chrono::Utc::now().into())),
                ..Default::default()
            }
            .update(ctx.db())
            .await
            .unwrap();
            let tx = ctx.db().begin().await.unwrap();
            let error = authority.lock_and_check(&tx).await.unwrap_err();
            assert_eq!(error.kind, PortErrorKind::Forbidden);
            tx.rollback().await.unwrap();
        })
        .await;

        // Deliberately invalidate the fixture's only membership. The original
        // authenticated permission snapshot remains available to the caller.
        use crate::models::_entities::user_roles;
        user_roles::Entity::delete_many()
            .filter(user_roles::Column::UserId.eq(root.user_id))
            .exec(ctx.db())
            .await
            .unwrap();
        assert!(matches!(
            RootActor::authorize(&ctx, root.tenant_id, &root, direct).await,
            Err(Error::Forbidden(_))
        ));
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
