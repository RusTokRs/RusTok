//! Compatibility launcher and OAuth transport for the old deployment.

use std::{
    collections::BTreeMap,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, ensure};
use axum::{Router, routing::get};
use reqwest::{Client, Response, StatusCode};
use rustok_api::context::TenantContext;
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::Mutex;
use url::Url;
use uuid::Uuid;

use crate::{
    client::{Failure, Token, clear_token, http_client, read_json, success},
    config::{SupplierConfig, label, required},
    stock::{DeliveredKey, Order, ReceiptStatus, StockGateway, StockUnavailable},
    supplier_router,
};

const SCOPES: &str = "digital_keys:read digital_keys:create digital_keys:resolve";

/// Build the legacy listener address and router without changing its environment contract.
pub fn from_env() -> anyhow::Result<(SocketAddr, Router)> {
    let rustok_origin = Url::parse(&required("RUSTOK_ORIGIN")?)
        .map_err(|_| anyhow::anyhow!("RUSTOK_ORIGIN must be an HTTPS origin"))?;
    ensure!(
        rustok_origin.scheme() == "https"
            && rustok_origin.has_host()
            && rustok_origin.username().is_empty()
            && rustok_origin.password().is_none()
            && rustok_origin.path() == "/"
            && rustok_origin.query().is_none()
            && rustok_origin.fragment().is_none(),
        "RUSTOK_ORIGIN must be an HTTPS origin"
    );
    let client_id = required("RUSTOK_CLIENT_ID")?
        .parse::<Uuid>()
        .context("Invalid RUSTOK_CLIENT_ID")?;
    let store_id = required("RUSTOK_STORE_ID")?;
    ensure!(
        !client_id.is_nil() && label(&store_id),
        "Invalid store identity"
    );

    let bind = std::env::var("DIGISELLER_BIND")
        .unwrap_or_else(|_| "127.0.0.1:8080".into())
        .parse()
        .context("Invalid DIGISELLER_BIND")?;
    let stock = OAuthStockGateway::new(
        rustok_origin,
        client_id,
        required("RUSTOK_CLIENT_SECRET")?.into(),
        store_id,
    )?;
    let router = supplier_router(SupplierConfig::from_env()?, Arc::new(stock))?
        .route("/healthz", get(|| async { StatusCode::NO_CONTENT }));
    Ok((bind, router))
}

pub(crate) struct OAuthStockGateway {
    http: Client,
    rustok_origin: Url,
    client_id: Uuid,
    client_secret: SecretString,
    store_id: String,
    rustok_token: Mutex<Option<Token>>,
}

#[derive(Deserialize)]
struct OAuthToken {
    access_token: SecretString,
    expires_in: u64,
}

#[derive(Deserialize)]
struct Receipt {
    id: Uuid,
}

#[derive(Deserialize)]
struct ApiFailure {
    code: String,
}

#[async_trait::async_trait]
impl StockGateway for OAuthStockGateway {
    async fn availability(
        &self,
        _tenant: Option<&TenantContext>,
        pool: &str,
    ) -> Result<i64, StockUnavailable> {
        let response = self
            .request("api/digital-keys/availability", json!({"pools": [pool]}))
            .await?;
        let balances: BTreeMap<String, i64> = parse(response).await?;
        balances
            .get(pool)
            .copied()
            .filter(|count| *count >= 0)
            .ok_or(StockUnavailable)
    }

    async fn lookup(
        &self,
        _tenant: Option<&TenantContext>,
        invoice_id: &str,
    ) -> Result<Option<ReceiptStatus>, StockUnavailable> {
        let response = self
            .request(
                "api/digital-keys/invoices/lookup",
                json!({"invoice_id": invoice_id}),
            )
            .await?;
        if response.status() == StatusCode::NOT_FOUND {
            return match failure_code(response).await?.as_str() {
                "DIGITAL_KEYS_NOT_FOUND" => Ok(None),
                _ => Err(StockUnavailable),
            };
        }
        Ok(Some(parse(response).await?))
    }

    async fn submit(
        &self,
        _tenant: Option<&TenantContext>,
        order: Order<'_>,
    ) -> Result<Uuid, StockUnavailable> {
        let mut input = json!({
            "invoice_id": order.invoice_id,
            "invoice_number": order.invoice_id,
            "order_id": order.invoice_id,
            "store_id": self.store_id,
            "lines": [{"line_id": order.line_id, "pool": order.pool, "quantity": order.quantity}],
        });
        if let Some(paid_at) = order.paid_at {
            input["paid_at"] = json!(paid_at);
        }
        let response = self.request("api/digital-keys/invoices", input).await?;
        Ok(parse::<Receipt>(response).await?.id)
    }

    async fn disclose(
        &self,
        _tenant: Option<&TenantContext>,
        receipt: Uuid,
    ) -> Result<Option<Vec<DeliveredKey>>, StockUnavailable> {
        let response = self
            .request(
                &format!("api/digital-keys/invoices/{receipt}/delivery"),
                json!({}),
            )
            .await?;
        if response.status() == StatusCode::CONFLICT {
            return match failure_code(response).await?.as_str() {
                "DIGITAL_KEYS_PENDING" | "DIGITAL_KEYS_INSUFFICIENT_STOCK" => Ok(None),
                _ => Err(StockUnavailable),
            };
        }
        Ok(Some(parse(response).await?))
    }
}

async fn parse<T: serde::de::DeserializeOwned>(response: Response) -> Result<T, StockUnavailable> {
    success(response, Failure::Rustok)
        .await
        .map_err(|_| StockUnavailable)
}

async fn failure_code(response: Response) -> Result<String, StockUnavailable> {
    read_json::<ApiFailure>(response, Failure::Rustok)
        .await
        .map(|body| body.code)
        .map_err(|_| StockUnavailable)
}

impl OAuthStockGateway {
    pub(crate) fn new(
        rustok_origin: Url,
        client_id: Uuid,
        client_secret: SecretString,
        store_id: String,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            http: http_client()?,
            rustok_origin,
            client_id,
            client_secret,
            store_id,
            rustok_token: Mutex::new(None),
        })
    }

    async fn request(
        &self,
        path: &str,
        body: serde_json::Value,
    ) -> Result<Response, StockUnavailable> {
        let token = self.rustok_token().await.map_err(|_| StockUnavailable)?;
        self.rustok_post(path, &token, body)
            .await
            .map_err(|_| StockUnavailable)
    }

    async fn rustok_token(&self) -> Result<SecretString, Failure> {
        let mut cache = self.rustok_token.lock().await;
        if let Some(value) = cache.as_ref().and_then(Token::cached) {
            return Ok(value);
        }

        let sent_at = Instant::now();
        let secret: String =
            url::form_urlencoded::byte_serialize(self.client_secret.expose_secret().as_bytes())
                .collect();
        let response = self
            .http
            .post(self.rustok_url("api/oauth/token")?)
            .basic_auth(self.client_id, Some(secret))
            .form(&[("grant_type", "client_credentials"), ("scope", SCOPES)])
            .send()
            .await
            .map_err(|_| Failure::Rustok)?;
        let token: OAuthToken = success(response, Failure::Rustok).await?;
        if token.access_token.expose_secret().is_empty() || token.expires_in <= 5 {
            return Err(Failure::Rustok);
        }
        let value = token.access_token.clone();
        *cache = Some(Token {
            value: token.access_token,
            valid_until: sent_at
                + Duration::from_secs(token.expires_in.saturating_sub(5).min(3600)),
        });
        Ok(value)
    }

    async fn rustok_post(
        &self,
        path: &str,
        token: &SecretString,
        body: serde_json::Value,
    ) -> Result<Response, Failure> {
        let response = self
            .http
            .post(self.rustok_url(path)?)
            .bearer_auth(token.expose_secret())
            .json(&body)
            .send()
            .await
            .map_err(|_| Failure::Rustok)?;
        if response.status() == StatusCode::UNAUTHORIZED {
            clear_token(&self.rustok_token, token).await;
        }
        Ok(response)
    }

    fn rustok_url(&self, path: &str) -> Result<Url, Failure> {
        self.rustok_origin.join(path).map_err(|_| Failure::Rustok)
    }
}
