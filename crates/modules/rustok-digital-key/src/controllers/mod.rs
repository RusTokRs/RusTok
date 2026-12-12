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
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use rustok_api::{
    HostRuntimeContext, Permission, PortActor, PortContext, PortErrorKind,
    context::{AuthContext, AuthPrincipalContext, TenantContext},
    has_effective_permission,
    module_policy::SharedModuleEffectivePolicyReader,
};
use rustok_web::{HttpError, HttpResult};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    dto::{
        DisclosedKey, DisclosedUnit, ImportFormat, ImportQuery, InventoryPage, Invoice,
        InvoiceQuery, InvoiceView, PoolReportQuery, PoolReportRow, Receipt, ReceiptStatus,
        StockQuery, StockRow, UnitsQuery, label,
    },
    error::DigitalKeyError,
    integrations::StockPostingPortFactory,
    ports::{StockOperation, StockPostingPort},
    services::{Crypto, MAX_IMPORT_BYTES, Vault},
};

#[derive(Clone)]
struct HttpState {
    vault: Vault,
    policy: Option<SharedModuleEffectivePolicyReader>,
    stores: Arc<BTreeMap<Uuid, StoreBinding>>,
    accounting: Option<Arc<dyn StockPostingPort>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StoreBinding {
    store_id: String,
    pools: BTreeSet<String>,
    sales_channel: Option<String>,
    #[serde(default)]
    issue_on_delivery: bool,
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
                || binding
                    .sales_channel
                    .as_deref()
                    .is_some_and(|channel| !label(channel))
                || binding.pools.is_empty()
                || binding.pools.len() > 128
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
        accounting: runtime
            .shared_get::<StockPostingPortFactory>()
            .map(|factory| (factory.0)(runtime.db_clone())),
    };
    Ok(router(state))
}

fn router(state: HttpState) -> Router {
    Router::new()
        .route("/api/digital-keys/invoices", post(submit).get(invoices))
        .route("/api/digital-keys/invoices/lookup", post(lookup_invoice))
        .route("/api/digital-keys/invoices/{id}", get(invoice))
        .route("/api/digital-keys/invoices/{id}/reject", post(reject))
        .route("/api/digital-keys/invoices/{id}/approve", post(approve))
        .route("/api/digital-keys/invoices/{id}/disclose", post(disclose))
        .route("/api/digital-keys/stock", get(stock))
        .route("/api/digital-keys/units", get(units))
        .route("/api/digital-keys/units/{id}/reveal", post(reveal_unit))
        .route(
            "/api/digital-keys/accounting/{operation}/{id}",
            post(post_stock),
        )
        .route("/api/digital-keys/availability", post(availability))
        .route("/api/digital-keys/pool-report", post(pool_report))
        .route("/api/digital-keys/invoices/{id}/delivery", post(delivery))
        .route("/api/digital-keys/invoices/{id}/delivered", post(delivered))
        .route(
            "/api/digital-keys/imports/template/{format}",
            get(import_template),
        )
        .layer(DefaultBodyLimit::max(64 * 1024))
        .route(
            "/api/digital-keys/imports",
            post(import).layer(DefaultBodyLimit::max(MAX_IMPORT_BYTES)),
        )
        .with_state(state)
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
            .submit(tenant.id, actor, invoice, binding.sales_channel.as_deref())
            .await
            .map_err(error)?,
    ))
}

async fn import_template(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path(format): Path<ImportFormat>,
) -> HttpResult<Response> {
    state
        .admit(
            &tenant,
            &auth,
            principal,
            Access::Operator(Permission::DIGITAL_KEYS_UPDATE),
            &headers,
        )
        .await?;
    let (extension, content_type, body): (_, _, &'static [u8]) = match format {
        ImportFormat::Csv => (
            "csv",
            "text/csv; charset=utf-8",
            include_bytes!("../../assets/digital-keys-template.csv"),
        ),
        ImportFormat::Xlsx => (
            "xlsx",
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            include_bytes!("../../assets/digital-keys-template.xlsx"),
        ),
        ImportFormat::Xml => (
            "xml",
            "application/xml; charset=utf-8",
            include_bytes!("../../assets/digital-keys-template.xml"),
        ),
    };
    Ok((
        [
            (header::CONTENT_TYPE, content_type.to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"digital-keys-template.{extension}\""),
            ),
            (header::CACHE_CONTROL, "no-store".to_owned()),
        ],
        body,
    )
        .into_response())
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

async fn units(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    query: Result<Query<UnitsQuery>, QueryRejection>,
) -> HttpResult<([(HeaderName, HeaderValue); 1], Json<InventoryPage>)> {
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
        query.map_err(|_| error(DigitalKeyError::Invalid("invalid inventory filters")))?;
    let page = state.vault.units(tenant.id, query).await.map_err(error)?;
    Ok((
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(InventoryPage {
            page,
            can_reveal: has_effective_permission(
                &auth.permissions,
                &Permission::DIGITAL_KEY_SECRETS_READ,
            ),
        }),
    ))
}

async fn reveal_unit(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> HttpResult<SecretResponse<DisclosedUnit>> {
    let actor = state
        .admit(
            &tenant,
            &auth,
            principal,
            Access::Operator(Permission::DIGITAL_KEY_SECRETS_READ),
            &headers,
        )
        .await?;
    if !has_effective_permission(&auth.permissions, &Permission::DIGITAL_KEYS_READ) {
        return Err(deny());
    }
    let unit = state
        .vault
        .reveal_unit(tenant.id, actor, id)
        .await
        .map_err(error)?;
    Ok(secret_response(unit))
}

async fn invoices(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    query: Result<Query<InvoiceQuery>, QueryRejection>,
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
    let Query(query) =
        query.map_err(|_| error(DigitalKeyError::Invalid("invalid invoice filters")))?;
    Ok(Json(
        state
            .vault
            .invoices(tenant.id, query)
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
) -> HttpResult<SecretResponse<Vec<DisclosedKey>>> {
    let actor = state
        .admit(
            &tenant,
            &auth,
            principal,
            Access::Operator(Permission::DIGITAL_KEYS_RESOLVE),
            &headers,
        )
        .await?;
    if !has_effective_permission(&auth.permissions, &Permission::DIGITAL_KEY_SECRETS_READ) {
        return Err(deny());
    }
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
    pools: Option<BTreeSet<String>>,
}

async fn availability(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    input: Result<Json<PoolQuery>, JsonRejection>,
) -> HttpResult<Json<BTreeMap<String, i64>>> {
    let actor = state
        .admit(
            &tenant,
            &auth,
            principal,
            Access::Bridge(Permission::DIGITAL_KEYS_READ),
            &headers,
        )
        .await?;
    let Json(query) = input.map_err(|_| error(DigitalKeyError::Invalid("invalid pool request")))?;
    let binding = state.stores.get(&actor).ok_or_else(deny)?;
    let pools = match query.pools {
        Some(pools) if !pools.is_empty() && pools.is_subset(&binding.pools) => pools,
        Some(_) => return Err(deny()),
        None => binding.pools.clone(),
    };
    Ok(Json(
        state
            .vault
            .availability(tenant.id, pools)
            .await
            .map_err(error)?,
    ))
}

async fn pool_report(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    input: Result<Json<PoolReportQuery>, JsonRejection>,
) -> HttpResult<Json<Vec<PoolReportRow>>> {
    let app = state
        .admit(
            &tenant,
            &auth,
            principal,
            Access::Bridge(Permission::DIGITAL_KEYS_READ),
            &headers,
        )
        .await?;
    let Json(query) =
        input.map_err(|_| error(DigitalKeyError::Invalid("invalid report period")))?;
    let binding = state.stores.get(&app).ok_or_else(deny)?;
    Ok(Json(
        state
            .vault
            .pool_report(tenant.id, app, &binding.store_id, &binding.pools, query)
            .await
            .map_err(error)?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InvoiceLookup {
    invoice_id: String,
}

async fn lookup_invoice(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    input: Result<Json<InvoiceLookup>, JsonRejection>,
) -> HttpResult<Json<ReceiptStatus>> {
    let app = state
        .admit(
            &tenant,
            &auth,
            principal,
            Access::Bridge(Permission::DIGITAL_KEYS_RESOLVE),
            &headers,
        )
        .await?;
    let Json(input) =
        input.map_err(|_| error(DigitalKeyError::Invalid("invalid invoice lookup")))?;
    if !label(&input.invoice_id) {
        return Err(error(DigitalKeyError::Invalid("invalid invoice lookup")));
    }
    let binding = state.stores.get(&app).ok_or_else(deny)?;
    let receipt = state
        .vault
        .receipt_for_external_invoice(tenant.id, app, &input.invoice_id)
        .await
        .map_err(error)?;
    state
        .vault
        .validate_delivery_scope(
            tenant.id,
            app,
            receipt.id,
            &binding.store_id,
            &binding.pools,
        )
        .await
        .map_err(error)?;
    Ok(Json(receipt))
}

async fn delivery(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> HttpResult<SecretResponse<Vec<DisclosedKey>>> {
    let actor = state
        .admit(
            &tenant,
            &auth,
            principal,
            Access::Bridge(Permission::DIGITAL_KEYS_RESOLVE),
            &headers,
        )
        .await?;
    let binding = state.stores.get(&actor).ok_or_else(deny)?;
    state
        .vault
        .validate_delivery_scope(tenant.id, actor, id, &binding.store_id, &binding.pools)
        .await
        .map_err(error)?;
    let keys = state
        .vault
        .prepare_delivery(tenant.id, actor, id, binding.issue_on_delivery)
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

type SecretResponse<T> = ([(header::HeaderName, HeaderValue); 2], Json<T>);

fn secret_response<T>(secret: T) -> SecretResponse<T> {
    (
        [
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
            (header::PRAGMA, HeaderValue::from_static("no-cache")),
        ],
        Json(secret),
    )
}

async fn post_stock(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path((operation, id)): Path<(StockOperation, Uuid)>,
) -> HttpResult<Json<Receipt>> {
    let initiated_by = state
        .admit(
            &tenant,
            &auth,
            principal,
            Access::Operator(Permission::DIGITAL_KEYS_EXECUTE),
            &headers,
        )
        .await?;
    if !has_effective_permission(&auth.permissions, &Permission::ACCOUNTING_UPDATE) {
        return Err(deny());
    }
    let accounting = state.accounting.as_ref().ok_or_else(|| {
        HttpError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "DIGITAL_KEYS_ACCOUNTING_UNAVAILABLE",
            "Accounting is not selected",
        )
    })?;
    let view = state
        .policy
        .as_ref()
        .ok_or_else(deny)?
        .0
        .resolve(tenant.id)
        .await
        .map_err(|_| error(DigitalKeyError::Storage))?;
    if !view
        .decisions
        .iter()
        .any(|decision| decision.module_slug == "accounting" && decision.enabled)
    {
        return Err(deny());
    }
    let amounts = state
        .vault
        .posting_amounts(tenant.id, operation, id)
        .await
        .map_err(error)?;
    let document_key = format!("digital_key:{}:{id}", operation.operation_type());
    let context = PortContext::new(
        tenant.id.to_string(),
        PortActor::service("digital_key"),
        &tenant.default_locale,
        &document_key,
    )
    .with_idempotency_key(document_key)
    .with_deadline(std::time::Duration::from_secs(5));
    let journal_id = accounting
        .post(context, initiated_by, operation, id, amounts)
        .await
        .map_err(|failure| {
            let (status, message) = match failure.kind {
                PortErrorKind::NotFound | PortErrorKind::Validation => (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "Accounting could not apply the tenant posting rule",
                ),
                PortErrorKind::Conflict => (
                    StatusCode::CONFLICT,
                    "The accounting posting conflicts with the existing journal",
                ),
                _ => (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Accounting could not complete the posting",
                ),
            };
            HttpError::new(status, "DIGITAL_KEYS_ACCOUNTING", message)
        })?;
    Ok(Json(Receipt { id: journal_id }))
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

#[cfg(test)]
mod tests;
