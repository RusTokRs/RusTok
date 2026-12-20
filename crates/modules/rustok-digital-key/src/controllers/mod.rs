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
use rustok_accounting_ports::AccountingDocumentPostingPort;
use rustok_api::{
    HostRuntimeContext, ModuleEffectivePolicyView, Permission, PortErrorKind,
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
    integrations::DocumentPostingProvider,
    ports::StockOperation,
    services::{
        AccountingPostingError, Crypto, MAX_IMPORT_BYTES, Vault,
        chargeback_recoveries::{ConfirmedRecovery, RecordedRecovery},
        chargebacks::{ConfirmedChargeback, RecordedChargeback},
        financial_evidence::{
            FinancialEvidence, FinancialEvidencePage, FinancialEvidenceQuery,
            RecordedFinancialEvidence,
        },
        settlements::{RecordedSettlement, SettlementEvidence},
    },
};

mod supplier;

pub use supplier::{SupplierBridge, SupplierError, SupplierKey, SupplierOrder, SupplierReceipt};

#[derive(Clone)]
struct HttpState {
    vault: Vault,
    policy: Option<SharedModuleEffectivePolicyReader>,
    stores: Arc<BTreeMap<Uuid, StoreBinding>>,
    accounting: Option<Arc<dyn AccountingDocumentPostingPort>>,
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
    Ok(router(http_state(runtime)?))
}

fn http_state(runtime: &HostRuntimeContext) -> Result<HttpState, DigitalKeyError> {
    let accounting = runtime
        .shared_get::<DocumentPostingProvider>()
        .map(|factory| (factory.0)(runtime.db_clone()));
    let posting_settings = accounting.as_ref().and_then(|_| runtime.shared_get());
    Ok(HttpState {
        vault: Vault::new(runtime.db_clone(), Crypto::from_host(runtime)?)
            .with_posting_settings(posting_settings),
        policy: runtime.shared_get::<SharedModuleEffectivePolicyReader>(),
        stores: Arc::new(store_bindings()?),
        accounting,
    })
}

fn router(state: HttpState) -> Router {
    Router::new()
        .route("/api/digital-keys/invoices", post(submit).get(invoices))
        .route("/api/digital-keys/invoices/lookup", post(lookup_invoice))
        .route("/api/digital-keys/invoices/{id}", get(invoice))
        .route(
            "/api/digital-keys/invoices/{id}/financial-facts",
            post(record_financial_evidence).get(list_financial_evidence),
        )
        .route(
            "/api/digital-keys/invoices/{id}/financial-facts/{fact_id}",
            get(read_financial_evidence),
        )
        .route(
            "/api/digital-keys/invoices/{id}/financial-facts/{fact_id}/post",
            post(post_financial_fact),
        )
        .route(
            "/api/digital-keys/invoices/{id}/financial-facts/{fact_id}/settlement",
            post(record_settlement).get(read_settlement),
        )
        .route(
            "/api/digital-keys/invoices/{id}/financial-facts/{fact_id}/settlement/post",
            post(post_settlement),
        )
        .route(
            "/api/digital-keys/invoices/{id}/financial-facts/{fact_id}/chargebacks",
            post(record_chargeback),
        )
        .route(
            "/api/digital-keys/invoices/{id}/financial-facts/{fact_id}/chargebacks/{chargeback_id}",
            get(read_chargeback),
        )
        .route(
            "/api/digital-keys/invoices/{id}/financial-facts/{fact_id}/chargebacks/{chargeback_id}/post",
            post(post_chargeback),
        )
        .route(
            "/api/digital-keys/invoices/{id}/financial-facts/{fact_id}/chargebacks/{chargeback_id}/recoveries",
            post(record_chargeback_recovery),
        )
        .route(
            "/api/digital-keys/invoices/{id}/financial-facts/{fact_id}/chargebacks/{chargeback_id}/recoveries/{recovery_id}",
            get(read_chargeback_recovery),
        )
        .route("/api/digital-keys/invoices/{id}/reject", post(reject))
        .route("/api/digital-keys/invoices/{id}/approve", post(approve))
        .route("/api/digital-keys/invoices/{id}/disclose", post(disclose))
        .route("/api/digital-keys/stock", get(stock))
        .route("/api/digital-keys/workspace", get(workspace))
        .route("/api/digital-keys/units", get(units))
        .route("/api/digital-keys/units/{id}/reveal", post(reveal_unit))
        .route(
            "/api/digital-keys/accounting/{operation}/{id}",
            post(post_stock).get(stock_posting_status),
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
        Ok(self
            .admit_with_policy(tenant, auth, principal, access, headers)
            .await?
            .0)
    }

    async fn admit_with_policy(
        &self,
        tenant: &TenantContext,
        auth: &AuthContext,
        principal: AuthPrincipalContext,
        access: Access,
        headers: &HeaderMap,
    ) -> HttpResult<(Uuid, ModuleEffectivePolicyView)> {
        if headers.get(header::AUTHORIZATION).is_none() {
            return Err(deny());
        }
        self.authorize(tenant, auth, principal, access)
            .await
            .map_err(SupplierError::into_http)
    }

    async fn authorize(
        &self,
        tenant: &TenantContext,
        auth: &AuthContext,
        principal: AuthPrincipalContext,
        access: Access,
    ) -> Result<(Uuid, ModuleEffectivePolicyView), SupplierError> {
        let required = match access {
            Access::Bridge(permission) | Access::Operator(permission) => permission,
        };
        if !tenant.is_active
            || tenant.id.is_nil()
            || tenant.id != auth.tenant_id
            || !has_effective_permission(&auth.permissions, &required)
        {
            return Err(SupplierError::Forbidden);
        }
        let actor = match access {
            Access::Bridge(_) => {
                if !principal.kind.is_service()
                    || auth.require_scope(&required.to_string()).is_err()
                {
                    return Err(SupplierError::Forbidden);
                }
                auth.client_id
                    .filter(|id| self.stores.contains_key(id))
                    .ok_or(SupplierError::Forbidden)?
            }
            Access::Operator(_) => {
                if !principal.kind.is_direct_user() || auth.user_id.is_nil() {
                    return Err(SupplierError::Forbidden);
                }
                auth.user_id
            }
        };
        let policy = self.policy.as_ref().ok_or(DigitalKeyError::Storage)?;
        let view = policy
            .0
            .resolve(tenant.id)
            .await
            .map_err(|_| DigitalKeyError::Storage)?;
        if !enabled(&view, "digital_key") {
            return Err(SupplierError::Forbidden);
        }
        Ok((actor, view))
    }
}

fn enabled(policy: &ModuleEffectivePolicyView, slug: &str) -> bool {
    policy
        .decisions
        .iter()
        .any(|decision| decision.module_slug == slug && decision.enabled)
}

#[derive(serde::Serialize)]
struct Workspace {
    can_reveal: bool,
    can_receive: bool,
    can_decide: bool,
    can_post: bool,
    can_read_journal: bool,
    can_read_fields: bool,
    can_create_fields: bool,
    can_edit_fields: bool,
}

impl Workspace {
    fn resolve(auth: &AuthContext, policy: &ModuleEffectivePolicyView, bound: bool) -> Self {
        let has = |permission| has_effective_permission(&auth.permissions, &permission);
        let accounting = bound && enabled(policy, "accounting");
        let can_decide = has(Permission::DIGITAL_KEYS_EXECUTE);
        let can_read_journal = accounting && has(Permission::ACCOUNTING_READ);
        let can_read_fields = can_read_journal
            && enabled(policy, "flex")
            && has(Permission::FLEX_SCHEMAS_LIST)
            && has(Permission::FLEX_ENTRIES_READ);
        Self {
            can_reveal: has(Permission::DIGITAL_KEY_SECRETS_READ),
            can_receive: has(Permission::DIGITAL_KEYS_UPDATE),
            can_decide,
            can_post: accounting && can_decide && has(Permission::ACCOUNTING_UPDATE),
            can_read_journal,
            can_read_fields,
            can_create_fields: can_read_fields
                && has(Permission::ACCOUNTING_MANAGE)
                && has(Permission::FLEX_SCHEMAS_CREATE),
            can_edit_fields: can_read_fields
                && has(Permission::ACCOUNTING_UPDATE)
                && has(Permission::FLEX_ENTRIES_UPDATE),
        }
    }
}

async fn workspace(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
) -> HttpResult<([(HeaderName, HeaderValue); 1], Json<Workspace>)> {
    let (_, policy) = state
        .admit_with_policy(
            &tenant,
            &auth,
            principal,
            Access::Operator(Permission::DIGITAL_KEYS_READ),
            &headers,
        )
        .await?;
    Ok((
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(Workspace::resolve(
            &auth,
            &policy,
            state.accounting.is_some(),
        )),
    ))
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
    Ok(Json(
        state
            .submit_bridge(tenant.id, actor, invoice)
            .await
            .map_err(SupplierError::into_http)?,
    ))
}

async fn record_financial_evidence(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path(invoice): Path<Uuid>,
    input: Result<Json<FinancialEvidence>, JsonRejection>,
) -> HttpResult<Json<Receipt>> {
    let client = state
        .admit(
            &tenant,
            &auth,
            principal,
            Access::Bridge(Permission::DIGITAL_KEYS_UPDATE),
            &headers,
        )
        .await?;
    let store = state.stores.get(&client).ok_or_else(deny)?;
    let Json(evidence) = input.map_err(|_| {
        error(DigitalKeyError::Invalid(
            "invalid financial evidence request",
        ))
    })?;
    let id = state
        .vault
        .record_financial_evidence(tenant.id, client, &store.store_id, invoice, evidence)
        .await
        .map_err(error)?;
    Ok(Json(Receipt { id }))
}

async fn list_financial_evidence(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path(invoice): Path<Uuid>,
    query: Result<Query<FinancialEvidenceQuery>, QueryRejection>,
) -> HttpResult<([(HeaderName, HeaderValue); 1], Json<FinancialEvidencePage>)> {
    admit_financial_reader(&state, &tenant, &auth, principal, &headers).await?;
    let Query(query) =
        query.map_err(|_| error(DigitalKeyError::Invalid("invalid financial evidence page")))?;
    let page = state
        .vault
        .list_financial_evidence(tenant.id, invoice, query)
        .await
        .map_err(error)?;
    Ok((
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(page),
    ))
}

async fn read_financial_evidence(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path((invoice, fact)): Path<(Uuid, Uuid)>,
) -> HttpResult<(
    [(HeaderName, HeaderValue); 1],
    Json<RecordedFinancialEvidence>,
)> {
    admit_financial_reader(&state, &tenant, &auth, principal, &headers).await?;
    let evidence = state
        .vault
        .read_financial_evidence(tenant.id, invoice, fact)
        .await
        .map_err(error)?;
    Ok((
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(evidence),
    ))
}

async fn record_settlement(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path((invoice, capture)): Path<(Uuid, Uuid)>,
    input: Result<Json<SettlementEvidence>, JsonRejection>,
) -> HttpResult<([(HeaderName, HeaderValue); 1], Json<RecordedSettlement>)> {
    let client = state
        .admit(
            &tenant,
            &auth,
            principal,
            Access::Bridge(Permission::DIGITAL_KEYS_UPDATE),
            &headers,
        )
        .await?;
    let store = state.stores.get(&client).ok_or_else(deny)?;
    let Json(evidence) = input.map_err(|_| {
        error(DigitalKeyError::Invalid(
            "invalid settlement evidence request",
        ))
    })?;
    let settlement = state
        .vault
        .record_settlement(
            tenant.id,
            client,
            &store.store_id,
            invoice,
            capture,
            evidence,
        )
        .await
        .map_err(error)?;
    Ok((
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(settlement),
    ))
}

async fn read_settlement(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path((invoice, capture)): Path<(Uuid, Uuid)>,
) -> HttpResult<([(HeaderName, HeaderValue); 1], Json<RecordedSettlement>)> {
    admit_financial_reader(&state, &tenant, &auth, principal, &headers).await?;
    let settlement = state
        .vault
        .read_settlement(tenant.id, invoice, capture)
        .await
        .map_err(error)?;
    Ok((
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(settlement),
    ))
}

async fn record_chargeback(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path((invoice, capture)): Path<(Uuid, Uuid)>,
    input: Result<Json<ConfirmedChargeback>, JsonRejection>,
) -> HttpResult<([(HeaderName, HeaderValue); 1], Json<RecordedChargeback>)> {
    let client = state
        .admit(
            &tenant,
            &auth,
            principal,
            Access::Bridge(Permission::DIGITAL_KEYS_UPDATE),
            &headers,
        )
        .await?;
    let store = state.stores.get(&client).ok_or_else(deny)?;
    let Json(evidence) = input.map_err(|_| {
        error(DigitalKeyError::Invalid(
            "invalid chargeback evidence request",
        ))
    })?;
    let chargeback = state
        .vault
        .record_chargeback(
            tenant.id,
            client,
            &store.store_id,
            invoice,
            capture,
            evidence,
        )
        .await
        .map_err(error)?;
    Ok((
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(chargeback),
    ))
}

async fn read_chargeback(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path((invoice, capture, id)): Path<(Uuid, Uuid, Uuid)>,
) -> HttpResult<([(HeaderName, HeaderValue); 1], Json<RecordedChargeback>)> {
    admit_financial_reader(&state, &tenant, &auth, principal, &headers).await?;
    let chargeback = state
        .vault
        .read_chargeback(tenant.id, invoice, capture, id)
        .await
        .map_err(error)?;
    Ok((
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(chargeback),
    ))
}

async fn record_chargeback_recovery(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path((invoice, capture, chargeback)): Path<(Uuid, Uuid, Uuid)>,
    input: Result<Json<ConfirmedRecovery>, JsonRejection>,
) -> HttpResult<([(HeaderName, HeaderValue); 1], Json<RecordedRecovery>)> {
    let client = state
        .admit(
            &tenant,
            &auth,
            principal,
            Access::Bridge(Permission::DIGITAL_KEYS_UPDATE),
            &headers,
        )
        .await?;
    let store = state.stores.get(&client).ok_or_else(deny)?;
    let Json(evidence) = input.map_err(|_| {
        error(DigitalKeyError::Invalid(
            "invalid chargeback recovery request",
        ))
    })?;
    let recovery = state
        .vault
        .record_chargeback_recovery(
            tenant.id,
            client,
            &store.store_id,
            invoice,
            (capture, chargeback),
            evidence,
        )
        .await
        .map_err(error)?;
    Ok((
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(recovery),
    ))
}

async fn read_chargeback_recovery(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path((invoice, capture, chargeback, id)): Path<(Uuid, Uuid, Uuid, Uuid)>,
) -> HttpResult<([(HeaderName, HeaderValue); 1], Json<RecordedRecovery>)> {
    admit_financial_reader(&state, &tenant, &auth, principal, &headers).await?;
    let recovery = state
        .vault
        .read_chargeback_recovery(tenant.id, invoice, capture, chargeback, id)
        .await
        .map_err(error)?;
    Ok((
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(recovery),
    ))
}

async fn admit_financial_reader(
    state: &HttpState,
    tenant: &TenantContext,
    auth: &AuthContext,
    principal: AuthPrincipalContext,
    headers: &HeaderMap,
) -> HttpResult<()> {
    state
        .admit(
            tenant,
            auth,
            principal,
            Access::Operator(Permission::DIGITAL_KEYS_READ),
            headers,
        )
        .await?;
    if !has_effective_permission(&auth.permissions, &Permission::ACCOUNTING_READ) {
        return Err(deny());
    }
    Ok(())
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
    Ok(Json(
        state
            .availability_bridge(tenant.id, actor, query.pools)
            .await
            .map_err(SupplierError::into_http)?,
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
    Ok(Json(
        state
            .lookup_bridge(tenant.id, app, &input.invoice_id)
            .await
            .map_err(SupplierError::into_http)?,
    ))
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
    let keys = state
        .delivery_bridge(tenant.id, actor, id)
        .await
        .map_err(SupplierError::into_http)?;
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
    let binding = state.stores.get(&actor).ok_or_else(deny)?;
    state
        .vault
        .validate_delivery_scope(tenant.id, actor, id, &binding.store_id, &binding.pools)
        .await
        .map_err(error)?;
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

async fn stock_posting_status(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path((operation, id)): Path<(StockOperation, Uuid)>,
) -> HttpResult<Json<crate::services::posting_queue::AutoPostingStatus>> {
    let (_, view) = state
        .admit_with_policy(
            &tenant,
            &auth,
            principal,
            Access::Operator(Permission::DIGITAL_KEYS_READ),
            &headers,
        )
        .await?;
    if !has_effective_permission(&auth.permissions, &Permission::ACCOUNTING_READ)
        || !enabled(&view, "accounting")
    {
        return Err(deny());
    }
    let status = state
        .vault
        .auto_posting_status(tenant.id, operation, id)
        .await
        .map_err(error)?;
    Ok(Json(status))
}

async fn post_financial_fact(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path((invoice, fact)): Path<(Uuid, Uuid)>,
) -> HttpResult<Json<Receipt>> {
    let (initiated_by, view) = state
        .admit_with_policy(
            &tenant,
            &auth,
            principal,
            Access::Operator(Permission::DIGITAL_KEYS_EXECUTE),
            &headers,
        )
        .await?;
    let accounting = accounting_for_post(&state, &auth, &view)?;
    let id = state
        .vault
        .post_financial_fact_to_accounting(
            accounting,
            tenant.id,
            invoice,
            fact,
            initiated_by,
            &tenant.default_locale,
        )
        .await
        .map_err(accounting_post_error)?;
    Ok(Json(Receipt { id }))
}

async fn post_chargeback(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path((invoice, capture, chargeback)): Path<(Uuid, Uuid, Uuid)>,
) -> HttpResult<Json<Receipt>> {
    let (initiated_by, view) = state
        .admit_with_policy(
            &tenant,
            &auth,
            principal,
            Access::Operator(Permission::DIGITAL_KEYS_EXECUTE),
            &headers,
        )
        .await?;
    let accounting = accounting_for_post(&state, &auth, &view)?;
    let id = state
        .vault
        .post_chargeback_to_accounting(
            accounting,
            tenant.id,
            invoice,
            (capture, chargeback),
            initiated_by,
            &tenant.default_locale,
        )
        .await
        .map_err(accounting_post_error)?;
    Ok(Json(Receipt { id }))
}

async fn post_settlement(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path((invoice, capture)): Path<(Uuid, Uuid)>,
) -> HttpResult<Json<Receipt>> {
    let (initiated_by, view) = state
        .admit_with_policy(
            &tenant,
            &auth,
            principal,
            Access::Operator(Permission::DIGITAL_KEYS_EXECUTE),
            &headers,
        )
        .await?;
    let accounting = accounting_for_post(&state, &auth, &view)?;
    let id = state
        .vault
        .post_settlement_to_accounting(
            accounting,
            tenant.id,
            invoice,
            capture,
            initiated_by,
            &tenant.default_locale,
        )
        .await
        .map_err(accounting_post_error)?;
    Ok(Json(Receipt { id }))
}

async fn post_stock(
    State(state): State<HttpState>,
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
    Path((operation, id)): Path<(StockOperation, Uuid)>,
) -> HttpResult<Json<Receipt>> {
    let (initiated_by, view) = state
        .admit_with_policy(
            &tenant,
            &auth,
            principal,
            Access::Operator(Permission::DIGITAL_KEYS_EXECUTE),
            &headers,
        )
        .await?;
    let accounting = accounting_for_post(&state, &auth, &view)?;
    let journal_id = state
        .vault
        .post_stock_document(
            accounting,
            tenant.id,
            operation,
            id,
            Some(initiated_by),
            &tenant.default_locale,
        )
        .await
        .map_err(accounting_post_error)?;
    Ok(Json(Receipt { id: journal_id }))
}

fn accounting_for_post<'a>(
    state: &'a HttpState,
    auth: &AuthContext,
    view: &ModuleEffectivePolicyView,
) -> HttpResult<&'a dyn AccountingDocumentPostingPort> {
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
    if !enabled(view, "accounting") {
        return Err(deny());
    }
    Ok(accounting.as_ref())
}

fn accounting_post_error(failure: AccountingPostingError) -> HttpError {
    let failure = match failure {
        AccountingPostingError::Source(failure) => return error(failure),
        AccountingPostingError::Owner(failure) => failure,
    };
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
