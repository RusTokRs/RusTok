use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use chrono::{DateTime, FixedOffset, NaiveDateTime, TimeZone, Utc};
use reqwest::{Client, Response, StatusCode, header};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{json, value::RawValue};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use url::Url;

use crate::config::{Product, Quantity, SupplierConfig};

const MAX_RESPONSE: usize = 2 * 1024 * 1024;
pub const MAX_QUANTITY: u32 = 500;

pub struct SellerClient {
    http: Client,
    config: Arc<SupplierConfig>,
    seller_origin: Url,
    seller_token: Mutex<Option<Token>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Rustok,
    Digiseller,
    PurchasePending,
    InvalidPurchase,
}

pub(crate) struct Token {
    pub(crate) value: SecretString,
    pub(crate) valid_until: Instant,
}

impl Token {
    pub(crate) fn cached(&self) -> Option<SecretString> {
        (Instant::now() < self.valid_until).then(|| self.value.clone())
    }
}

#[derive(Deserialize)]
struct SellerToken {
    retval: i32,
    token: Option<SecretString>,
    seller_id: Option<u64>,
    valid_thru: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
struct PurchaseResult {
    retval: i32,
    content: Option<Purchase>,
}

#[derive(Deserialize)]
struct Purchase {
    item_id: u64,
    invoice_state: u32,
    cnt_goods: Option<Box<RawValue>>,
    unique_code_state: Option<UniqueCodeState>,
    date_pay: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct UniqueCodeState {
    state: u32,
}

pub struct VerifiedPurchase {
    pub(crate) quantity: u32,
    pub(crate) already_delivered: bool,
    pub(crate) paid_at: Option<i64>,
}

impl SellerClient {
    pub fn new(config: Arc<SupplierConfig>, seller_origin: Url) -> anyhow::Result<Self> {
        Ok(Self {
            http: http_client()?,
            config,
            seller_origin,
            seller_token: Mutex::new(None),
        })
    }

    pub async fn check_purchase(
        &self,
        invoice: u64,
        product: &Product,
    ) -> Result<VerifiedPurchase, Failure> {
        let token = self.seller_token().await?;
        let response = self
            .http
            .get(self.seller_url(&format!("api/purchase/info/{invoice}"))?)
            .query(&[("token", token.expose_secret())])
            .send()
            .await
            .map_err(|_| Failure::Digiseller)?;
        if response.status() == StatusCode::UNAUTHORIZED {
            clear_token(&self.seller_token, &token).await;
        }
        let record: PurchaseResult = success(response, Failure::Digiseller).await?;
        if record.retval != 0 {
            return Err(Failure::Digiseller);
        }
        let record = record.content.ok_or(Failure::Digiseller)?;
        if record.item_id != product.product_id {
            return Err(Failure::InvalidPurchase);
        }
        match record.invoice_state {
            1 => return Err(Failure::PurchasePending),
            3 => {}
            _ => return Err(Failure::InvalidPurchase),
        }
        Ok(VerifiedPurchase {
            quantity: invoice_quantity(record.cnt_goods.as_deref(), product.quantity)?,
            already_delivered: record
                .unique_code_state
                .is_some_and(|code| matches!(code.state, 2..=4)),
            paid_at: record
                .date_pay
                .as_ref()
                .and_then(serde_json::Value::as_str)
                .and_then(|date| payment_time(date, self.config.payment_time_offset)),
        })
    }

    async fn seller_token(&self) -> Result<SecretString, Failure> {
        let mut cache = self.seller_token.lock().await;
        if let Some(value) = cache.as_ref().and_then(Token::cached) {
            return Ok(value);
        }

        let sent_at = Utc::now();
        let timestamp = sent_at.timestamp();
        let mut digest = Sha256::new();
        digest.update(self.config.seller_api_key.expose_secret().as_bytes());
        digest.update(timestamp.to_string().as_bytes());
        let response = self.http.post(self.seller_url("api/apilogin")?)
            .json(&json!({"seller_id": self.config.seller_id, "timestamp": timestamp, "sign": hex::encode(digest.finalize())}))
            .send().await.map_err(|_| Failure::Digiseller)?;
        let token: SellerToken = success(response, Failure::Digiseller).await?;
        let ttl = token
            .valid_thru
            .ok_or(Failure::Digiseller)?
            .signed_duration_since(Utc::now())
            .num_seconds();
        let value = token.token.ok_or(Failure::Digiseller)?;
        if token.retval != 0
            || token.seller_id != Some(self.config.seller_id)
            || value.expose_secret().is_empty()
            || ttl <= 30
        {
            return Err(Failure::Digiseller);
        }
        *cache = Some(Token {
            value: value.clone(),
            valid_until: Instant::now() + Duration::from_secs((ttl - 30).min(7200) as u64),
        });
        Ok(value)
    }

    fn seller_url(&self, path: &str) -> Result<Url, Failure> {
        self.seller_origin
            .join(path)
            .map_err(|_| Failure::Digiseller)
    }
}

fn payment_time(raw: &str, offset: Option<FixedOffset>) -> Option<i64> {
    let value = raw.trim();
    let millis = if let Ok(date) = DateTime::parse_from_rfc3339(value) {
        date.timestamp_millis()
    } else {
        let offset = offset?;
        let date = NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f")
            .or_else(|_| NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f"))
            .ok()?;
        offset
            .from_local_datetime(&date)
            .single()?
            .timestamp_millis()
    };
    (millis > 0 && millis <= Utc::now().timestamp_millis().saturating_add(300_000))
        .then_some(millis)
}

fn invoice_quantity(raw: Option<&RawValue>, mode: Quantity) -> Result<u32, Failure> {
    let count = if let Some(raw) = raw {
        let (whole, fractional) = raw.get().split_once('.').unwrap_or((raw.get(), ""));
        if !fractional.bytes().all(|digit| digit == b'0') {
            return Err(Failure::InvalidPurchase);
        }
        whole.parse::<u32>().map_err(|_| Failure::InvalidPurchase)?
    } else if mode == Quantity::Single {
        1
    } else {
        return Err(Failure::InvalidPurchase);
    };
    if count == 0 || count > MAX_QUANTITY || (mode == Quantity::Single && count != 1) {
        return Err(Failure::InvalidPurchase);
    }
    Ok(count)
}

pub(crate) async fn clear_token(cache: &Mutex<Option<Token>>, rejected: &SecretString) {
    let mut cache = cache.lock().await;
    if cache
        .as_ref()
        .is_some_and(|token| token.value.expose_secret() == rejected.expose_secret())
    {
        *cache = None;
    }
}

pub(crate) async fn success<T: DeserializeOwned>(
    response: Response,
    failure: Failure,
) -> Result<T, Failure> {
    if !response.status().is_success() {
        return Err(failure);
    }
    read_json(response, failure).await
}

pub(crate) async fn read_json<T: DeserializeOwned>(
    mut response: Response,
    failure: Failure,
) -> Result<T, Failure> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| failure)? {
        if chunk.len() > MAX_RESPONSE - body.len() {
            return Err(failure);
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| failure)
}

pub(crate) fn http_client() -> Result<Client, reqwest::Error> {
    Client::builder()
        .https_only(!cfg!(test))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .default_headers(header::HeaderMap::from_iter([(
            header::ACCEPT,
            header::HeaderValue::from_static("application/json"),
        )]))
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(3))
        .build()
}
