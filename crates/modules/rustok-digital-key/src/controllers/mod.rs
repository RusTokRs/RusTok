use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{
        DefaultBodyLimit, Path, Query, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{HeaderMap, HeaderValue, StatusCode, header},
    routing::{get, post},
};
use rustok_api::{
    HostRuntimeContext, Permission,
    context::{AuthContext, AuthPrincipalContext, TenantContext},
    has_effective_permission,
    module_policy::SharedModuleEffectivePolicyReader,
};
use rustok_web::{HttpError, HttpResult};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    dto::{DisclosedKey, ImportQuery, Invoice, InvoiceView, Receipt, StockQuery, StockRow, label},
    error::DigitalKeyError,
    services::{Crypto, MAX_IMPORT_BYTES, Vault},
};

#[derive(Clone)]
struct HttpState {
    vault: Vault,
    policy: Option<SharedModuleEffectivePolicyReader>,
    stores: Arc<BTreeMap<Uuid, StoreBinding>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StoreBinding {
    store_id: String,
    pools: BTreeSet<String>,
}

enum Access {
    Operator(Permission),
    Bridge(Permission),
}

fn store_bindings() -> Result<BTreeMap<Uuid, StoreBinding>, DigitalKeyError> {
    let invalid = || DigitalKeyError::Invalid("invalid RUSTOK_DIGITAL_KEY_STORES configuration");
    let raw = match std::env::var("RUSTOK_DIGITAL_KEY_STORES") {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => return Ok(BTreeMap::new()),
        Err(_) => return Err(invalid()),
    };
    let stores: BTreeMap<Uuid, StoreBinding> = serde_json::from_str(&raw).map_err(|_| invalid())?;
    if stores.len() > 1024
        || stores.iter().any(|(id, binding)| {
            id.is_nil()
                || !label(&binding.store_id)
                || binding.pools.is_empty()
                || binding.pools.len() > 512
                || !binding.pools.iter().all(|pool| label(pool))
        })
    {
        return Err(invalid());
    }
    Ok(stores)
}

/// Host-composed digital key routes. The host supplies tenant and principal middleware.
pub fn axum_router(runtime: &HostRuntimeContext) -> Result<Router, DigitalKeyError> {
    let state = HttpState {
        vault: Vault::new(runtime.db_clone(), Crypto::from_host(runtime)?),
        policy: runtime.shared_get::<SharedModuleEffectivePolicyReader>(),
        stores: Arc::new(store_bindings()?),
    };
    Ok(Router::new()
        .route("/api/digital-keys/invoices", post(submit).get(invoices))
        .route("/api/digital-keys/invoices/{id}", get(invoice))
        .route("/api/digital-keys/invoices/{id}/reject", post(reject))
        .route("/api/digital-keys/invoices/{id}/approve", post(approve))
        .route("/api/digital-keys/invoices/{id}/disclose", post(disclose))
        .route("/api/digital-keys/stock", get(stock))
        .route("/api/digital-keys/availability", get(availability))
        .route("/api/digital-keys/invoices/{id}/delivery", post(delivery))
        .route("/api/digital-keys/invoices/{id}/delivered", post(delivered))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .route(
            "/api/digital-keys/imports",
            post(import).layer(DefaultBodyLimit::max(MAX_IMPORT_BYTES)),
        )
        .with_state(state))
}

impl HttpState {
    async fn admit(
        &self,
        tenant: &TenantContext,
        auth: &AuthContext,
        principal: AuthPrincipalContext,
        access: Access,
        headers: &HeaderMap,
    ) -> HttpResult<Uuid> {
        let required = match access {
            Access::Bridge(permission) | Access::Operator(permission) => permission,
        };
        if !tenant.is_active
            || tenant.id.is_nil()
            || tenant.id != auth.tenant_id
            || !has_effective_permission(&auth.permissions, &required)
            || headers.get(header::AUTHORIZATION).is_none()
        {
            return Err(deny());
        }
        let actor = match access {
            Access::Bridge(_) => {
                if !principal.kind.is_service()
                    || auth.require_scope(&required.to_string()).is_err()
                {
                    return Err(deny());
                }
                auth.client_id
                    .filter(|id| self.stores.contains_key(id))
                    .ok_or_else(deny)?
            }
            Access::Operator(_) => {
                if !principal.kind.is_direct_user() || auth.user_id.is_nil() {
                    return Err(deny());
                }
                auth.user_id
            }
        };
        let policy = self
            .policy
            .as_ref()
            .ok_or_else(|| error(DigitalKeyError::Storage))?;
        let view = policy
            .0
            .resolve(tenant.id)
            .await
            .map_err(|_| error(DigitalKeyError::Storage))?;
        if !view
            .decisions
            .iter()
            .any(|decision| decision.module_slug == "digital_key" && decision.enabled)
        {
            return Err(deny());
        }
        Ok(actor)
    }
}

async fn submit(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    input: Result<Json<Invoice>, JsonRejection>,
) -> HttpResult<Json<Receipt>> {
    let actor = state
        .admit(
            &tenant,
            &auth,
            principal,
            Access::Bridge(Permission::DIGITAL_KEYS_CREATE),
            &headers,
        )
        .await?;
    let Json(invoice) =
        input.map_err(|_| error(DigitalKeyError::Invalid("invalid invoice request")))?;
    let binding = state.stores.get(&actor).ok_or_else(deny)?;
    if binding.store_id != invoice.store_id
        || invoice
            .lines
            .iter()
            .any(|line| !binding.pools.contains(&line.pool))
    {
        return Err(deny());
    }
    Ok(Json(
        state
            .vault
            .submit(tenant.id, actor, invoice)
            .await
            .map_err(error)?,
    ))
}

async fn import(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    query: Result<Query<ImportQuery>, QueryRejection>,
    bytes: Bytes,
) -> HttpResult<Json<Receipt>> {
    let actor = state
        .admit(
            &tenant,
            &auth,
            principal,
            Access::Operator(Permission::DIGITAL_KEYS_UPDATE),
            &headers,
        )
        .await?;
    let Query(query) =
        query.map_err(|_| error(DigitalKeyError::Invalid("invalid batch parameters")))?;
    Ok(Json(
        state
            .vault
            .import(tenant.id, actor, query, bytes)
            .await
            .map_err(error)?,
    ))
}

async fn stock(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    query: Result<Query<StockQuery>, QueryRejection>,
) -> HttpResult<Json<Vec<StockRow>>> {
    state
        .admit(
            &tenant,
            &auth,
            principal,
            Access::Operator(Permission::DIGITAL_KEYS_READ),
            &headers,
        )
        .await?;
    let Query(query) =
        query.map_err(|_| error(DigitalKeyError::Invalid("invalid stock parameters")))?;
    Ok(Json(
        state.vault.stock(tenant.id, query).await.map_err(error)?,
    ))
}

#[derive(Deserialize)]
struct InvoiceQuery {
    #[serde(default)]
    offset: u32,
}

async fn invoices(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Query(query): Query<InvoiceQuery>,
) -> HttpResult<Json<Vec<InvoiceView>>> {
    state
        .admit(
            &tenant,
            &auth,
            principal,
            Access::Operator(Permission::DIGITAL_KEYS_READ),
            &headers,
        )
        .await?;
    Ok(Json(
        state
            .vault
            .invoices(tenant.id, query.offset)
            .await
            .map_err(error)?,
    ))
}

async fn invoice(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<InvoiceView>> {
    state
        .admit(
            &tenant,
            &auth,
            principal,
            Access::Operator(Permission::DIGITAL_KEYS_READ),
            &headers,
        )
        .await?;
    Ok(Json(
        state.vault.invoice(tenant.id, id).await.map_err(error)?,
    ))
}

async fn approve(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<Receipt>> {
    let actor = state
        .admit(
            &tenant,
            &auth,
            principal,
            Access::Operator(Permission::DIGITAL_KEYS_EXECUTE),
            &headers,
        )
        .await?;
    Ok(Json(
        state
            .vault
            .approve(tenant.id, actor, id)
            .await
            .map_err(error)?,
    ))
}

async fn reject(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<Receipt>> {
    let actor = state
        .admit(
            &tenant,
            &auth,
            principal,
            Access::Operator(Permission::DIGITAL_KEYS_EXECUTE),
            &headers,
        )
        .await?;
    Ok(Json(
        state
            .vault
            .reject(tenant.id, actor, id)
            .await
            .map_err(error)?,
    ))
}

async fn disclose(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> HttpResult<(
    [(header::HeaderName, HeaderValue); 2],
    Json<Vec<DisclosedKey>>,
)> {
    let actor = state
        .admit(
            &tenant,
            &auth,
            principal,
            Access::Operator(Permission::DIGITAL_KEYS_RESOLVE),
            &headers,
        )
        .await?;
    let keys = state
        .vault
        .disclose(tenant.id, actor, id)
        .await
        .map_err(error)?;
    Ok(secret_response(keys))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PoolQuery {
    pool: String,
}

#[derive(serde::Serialize)]
struct Availability {
    available: i64,
}

async fn availability(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Query(query): Query<PoolQuery>,
) -> HttpResult<Json<Availability>> {
    let actor = state
        .admit(
            &tenant,
            &auth,
            principal,
            Access::Bridge(Permission::DIGITAL_KEYS_READ),
            &headers,
        )
        .await?;
    if !state
        .stores
        .get(&actor)
        .is_some_and(|binding| binding.pools.contains(&query.pool))
    {
        return Err(deny());
    }
    let available = state
        .vault
        .availability(tenant.id, query.pool)
        .await
        .map_err(error)?;
    Ok(Json(Availability { available }))
}

async fn delivery(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> HttpResult<SecretResponse> {
    let actor = state
        .admit(
            &tenant,
            &auth,
            principal,
            Access::Bridge(Permission::DIGITAL_KEYS_RESOLVE),
            &headers,
        )
        .await?;
    let keys = state
        .vault
        .prepare_delivery(tenant.id, actor, id)
        .await
        .map_err(error)?;
    Ok(secret_response(keys))
}

async fn delivered(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<Receipt>> {
    let actor = state
        .admit(
            &tenant,
            &auth,
            principal,
            Access::Bridge(Permission::DIGITAL_KEYS_RESOLVE),
            &headers,
        )
        .await?;
    Ok(Json(
        state
            .vault
            .acknowledge_delivery(tenant.id, actor, id)
            .await
            .map_err(error)?,
    ))
}

type SecretResponse = (
    [(header::HeaderName, HeaderValue); 2],
    Json<Vec<DisclosedKey>>,
);

fn secret_response(keys: Vec<DisclosedKey>) -> SecretResponse {
    (
        [
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
            (header::PRAGMA, HeaderValue::from_static("no-cache")),
        ],
        Json(keys),
    )
}

fn deny() -> HttpError {
    HttpError::new(
        StatusCode::FORBIDDEN,
        "DIGITAL_KEYS_FORBIDDEN",
        "Digital key operation is forbidden",
    )
}

fn error(error: DigitalKeyError) -> HttpError {
    let (status, code) = match &error {
        DigitalKeyError::Invalid(_) => (StatusCode::BAD_REQUEST, "DIGITAL_KEYS_INVALID"),
        DigitalKeyError::Conflict => (StatusCode::CONFLICT, "DIGITAL_KEYS_CONFLICT"),
        DigitalKeyError::InsufficientStock => {
            (StatusCode::CONFLICT, "DIGITAL_KEYS_INSUFFICIENT_STOCK")
        }
        DigitalKeyError::Pending => (StatusCode::CONFLICT, "DIGITAL_KEYS_PENDING"),
        DigitalKeyError::NotFound => (StatusCode::NOT_FOUND, "DIGITAL_KEYS_NOT_FOUND"),
        DigitalKeyError::Storage | DigitalKeyError::Crypto => {
            (StatusCode::SERVICE_UNAVAILABLE, "DIGITAL_KEYS_UNAVAILABLE")
        }
    };
    HttpError::new(status, code, error.to_string())
}
