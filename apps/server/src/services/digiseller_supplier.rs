//! Host composition only: bind the supplier to the existing tenant service app and owner.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    extract::{Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use rustok_api::{
    AuthContext, AuthPrincipalKind, HostRuntimeContext,
    context::{AuthPrincipalContext, OptionalTenant, TenantContext},
    module_policy::SharedModuleEffectivePolicyReader,
};
use rustok_auth::TokenRequest;
use rustok_digiseller_connector::{
    DeliveredKey, Order, ReceiptStatus, StockGateway, StockUnavailable, SupplierConfig,
    SupplierRoutes, supplier_router,
};
use rustok_digital_key::{
    controllers::{SupplierBridge, SupplierError, SupplierOrder},
    error::DigitalKeyError,
};
use rustok_secrets::{ExposeSecret, SecretString};
use tokio::sync::Mutex;
use uuid::Uuid;

use super::{oauth_token_service::OAuthTokenService, server_runtime_context::ServerAuthRuntime};
use crate::{
    error::{Error, Result},
    extractors::auth::resolve_current_user_from_access_token,
};

const SCOPES: &str = "digital_keys:read digital_keys:create digital_keys:resolve";

struct Binding {
    tenant: Uuid,
    client: Uuid,
    secret: SecretString,
    store: String,
    policy: SharedModuleEffectivePolicyReader,
}

struct NativeStock {
    opts: Arc<Binding>,
    bridge: SupplierBridge,
    runtime: ServerAuthRuntime,
    cached: Mutex<Option<(SecretString, Instant)>>,
}

pub(super) fn compose(
    host: HostRuntimeContext,
    runtime: ServerAuthRuntime,
) -> Result<HostRuntimeContext> {
    // A project artifact can be built and started without exposing any callback.
    let tenant = match std::env::var("DIGISELLER_TENANT_ID") {
        Ok(value) => id(&value)?,
        Err(std::env::VarError::NotPresent) => return Ok(host),
        Err(_) => return Err(bad_binding()),
    };
    if !runtime.runtime_ctx().settings().features.oauth_enabled {
        return Err(Error::BadRequest(
            "DigiSeller requires OAuth Service apps to be enabled".into(),
        ));
    }
    let opts = Arc::new(Binding {
        tenant,
        client: id(&required("RUSTOK_CLIENT_ID")?)?,
        secret: required("RUSTOK_CLIENT_SECRET")?.into(),
        store: required("RUSTOK_STORE_ID")?,
        policy: host.shared_get().ok_or_else(bad_binding)?,
    });
    let bridge = SupplierBridge::from_host(&host).map_err(|_| bad_binding())?;
    bridge
        .validate_store(opts.client, &opts.store)
        .map_err(|_| bad_binding())?;
    let config = SupplierConfig::from_env().map_err(|_| bad_binding())?;
    let stock = Arc::new(NativeStock {
        opts: opts.clone(),
        bridge,
        runtime,
        cached: Mutex::new(None),
    });
    let router = supplier_router(config, stock)
        .map_err(|_| bad_binding())?
        .route_layer(middleware::from_fn_with_state(opts, require_binding));
    Ok(host.with_shared_value(SupplierRoutes(router)))
}

fn bad_binding() -> Error {
    Error::BadRequest(
        "Invalid DigiSeller tenant, Service app, store or supplier configuration".into(),
    )
}

fn required(key: &str) -> Result<String> {
    std::env::var(key)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(bad_binding)
}

fn id(value: &str) -> Result<Uuid> {
    value
        .parse::<Uuid>()
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(bad_binding)
}

impl Binding {
    fn tenant_matches(&self, tenant: &TenantContext) -> bool {
        tenant.is_active && tenant.id == self.tenant
    }

    async fn enabled(&self) -> std::result::Result<bool, StockUnavailable> {
        let view = self
            .policy
            .0
            .resolve(self.tenant)
            .await
            .map_err(|_| StockUnavailable)?;
        Ok(["digiseller_connector", "digital_key"].iter().all(|slug| {
            view.decisions
                .iter()
                .any(|decision| decision.module_slug == *slug && decision.enabled)
        }))
    }
}

async fn require_binding(
    State(opts): State<Arc<Binding>>,
    OptionalTenant(tenant): OptionalTenant,
    request: Request,
    next: Next,
) -> Response {
    // Fail before external seller calls for a foreign tenant or disabled module.
    if !tenant
        .as_ref()
        .is_some_and(|tenant| opts.tenant_matches(tenant))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    match opts.enabled().await {
        Ok(true) => next.run(request).await,
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

impl NativeStock {
    async fn token(&self) -> std::result::Result<SecretString, StockUnavailable> {
        let mut cached = self.cached.lock().await;
        if let Some((token, until)) = cached.as_ref()
            && Instant::now() < *until
        {
            return Ok(token.clone());
        }
        let requested_at = Instant::now();
        let response = OAuthTokenService::exchange(
            &self.runtime,
            self.opts.tenant,
            &TokenRequest {
                grant_type: "client_credentials".into(),
                client_id: Some(self.opts.client.to_string()),
                client_secret: Some(self.opts.secret.expose_secret().to_owned()),
                scope: Some(SCOPES.into()),
                code: None,
                redirect_uri: None,
                code_verifier: None,
                refresh_token: None,
            },
            None,
        )
        .await
        .map_err(|_| StockUnavailable)?;
        if response.access_token.is_empty() || response.expires_in <= 5 {
            return Err(StockUnavailable);
        }
        let token = SecretString::from(response.access_token);
        *cached = Some((
            token.clone(),
            requested_at + Duration::from_secs((response.expires_in - 5).min(300)),
        ));
        Ok(token)
    }

    async fn authenticate<'a>(
        &self,
        tenant: Option<&'a TenantContext>,
    ) -> std::result::Result<(&'a TenantContext, AuthContext, AuthPrincipalContext), StockUnavailable>
    {
        let tenant = tenant
            .filter(|t| self.opts.tenant_matches(t))
            .ok_or(StockUnavailable)?;
        if !self.opts.enabled().await? {
            return Err(StockUnavailable);
        }
        let token = self.token().await?;
        // Only cache the token, never grants or an admitted principal.
        let user = match resolve_current_user_from_access_token(
            &self.runtime,
            tenant.id,
            token.expose_secret(),
        )
        .await
        {
            Ok(user) => user,
            Err((status, _)) => {
                if status.is_client_error() {
                    let mut cache = self.cached.lock().await;
                    if cache
                        .as_ref()
                        .is_some_and(|(cached, _)| cached.expose_secret() == token.expose_secret())
                    {
                        *cache = None;
                    }
                }
                return Err(StockUnavailable);
            }
        };
        if user.principal_kind != AuthPrincipalKind::Service
            || user.client_id != Some(self.opts.client)
            || user.user.tenant_id != tenant.id
            || user.grant_type != "client_credentials"
        {
            return Err(StockUnavailable);
        }
        Ok((
            tenant,
            AuthContext {
                user_id: user.user.id,
                session_id: user.session_id,
                tenant_id: tenant.id,
                permissions: user.permissions,
                client_id: user.client_id,
                scopes: user.scopes,
                grant_type: user.grant_type,
            },
            AuthPrincipalContext::new(user.principal_kind),
        ))
    }
}

#[async_trait::async_trait]
impl StockGateway for NativeStock {
    async fn availability(
        &self,
        tenant: Option<&TenantContext>,
        pool: &str,
    ) -> std::result::Result<i64, StockUnavailable> {
        let (tenant, auth, principal) = self.authenticate(tenant).await?;
        self.bridge
            .availability(tenant, &auth, principal, pool)
            .await
            .map_err(|_| StockUnavailable)
    }

    async fn lookup(
        &self,
        tenant: Option<&TenantContext>,
        invoice_id: &str,
    ) -> std::result::Result<Option<ReceiptStatus>, StockUnavailable> {
        let (tenant, auth, principal) = self.authenticate(tenant).await?;
        match self
            .bridge
            .lookup(tenant, &auth, principal, invoice_id)
            .await
        {
            Ok(receipt) => Ok(Some(ReceiptStatus {
                id: receipt.id,
                issued: receipt.issued,
            })),
            Err(SupplierError::Owner(DigitalKeyError::NotFound)) => Ok(None),
            Err(_) => Err(StockUnavailable),
        }
    }

    async fn submit(
        &self,
        tenant: Option<&TenantContext>,
        order: Order<'_>,
    ) -> std::result::Result<Uuid, StockUnavailable> {
        let (tenant, auth, principal) = self.authenticate(tenant).await?;
        self.bridge
            .submit(
                tenant,
                &auth,
                principal,
                &self.opts.store,
                SupplierOrder {
                    invoice_id: order.invoice_id,
                    line_id: order.line_id,
                    pool: order.pool,
                    quantity: order.quantity,
                    paid_at: order.paid_at,
                },
            )
            .await
            .map_err(|_| StockUnavailable)
    }

    async fn disclose(
        &self,
        tenant: Option<&TenantContext>,
        id: Uuid,
    ) -> std::result::Result<Option<Vec<DeliveredKey>>, StockUnavailable> {
        let (tenant, auth, principal) = self.authenticate(tenant).await?;
        match self.bridge.disclose(tenant, &auth, principal, id).await {
            Ok(keys) => Ok(Some(
                keys.into_iter()
                    .map(|key| DeliveredKey {
                        line_id: key.line_id,
                        product_key: key.product_key.into(),
                    })
                    .collect(),
            )),
            Err(SupplierError::Owner(
                DigitalKeyError::Pending | DigitalKeyError::InsufficientStock,
            )) => Ok(None),
            Err(_) => Err(StockUnavailable),
        }
    }
}
