use std::{sync::Arc, time::Duration};

use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use quick_xml::{Reader, events::Event, name::QName};
use rustok_api::context::OptionalTenant;
use secrecy::ExposeSecret;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::{
    client::{Failure, MAX_QUANTITY, SellerClient},
    config::{SupplierConfig, supplier_id},
    stock::{self, StockGateway},
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Clone)]
struct Supplier {
    config: Arc<SupplierConfig>,
    seller: Arc<SellerClient>,
    stock: Arc<dyn StockGateway>,
}

/// Construct the signed supplier callbacks without mounting a listener.
pub fn supplier_router(
    config: SupplierConfig,
    stock: Arc<dyn StockGateway>,
) -> anyhow::Result<Router> {
    let config = Arc::new(config);
    let seller = SellerClient::new(
        config.clone(),
        url::Url::parse("https://api.digiseller.com/")?,
    )?;
    Ok(router(config, seller, stock))
}

pub(crate) fn router(
    config: Arc<SupplierConfig>,
    seller: SellerClient,
    stock_gateway: Arc<dyn StockGateway>,
) -> Router {
    Router::new()
        .route("/supplier/stock", post(stock))
        .route("/supplier/order", post(order))
        .layer(DefaultBodyLimit::max(16 * 1024))
        .with_state(Supplier {
            config,
            seller: Arc::new(seller),
            stock: stock_gateway,
        })
}

#[derive(Deserialize)]
struct StockRequest {
    product_id: String,
    count: u32,
    sign: String,
}

#[derive(Serialize)]
struct StockResponse {
    product_id: String,
    count: i64,
}

#[derive(Deserialize)]
struct OrderRequest {
    id: String,
    inv: u64,
    sign2: String,
}

#[derive(Serialize)]
struct OrderResponse {
    id: String,
    inv: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    goods: Option<String>,
}

enum Format {
    Json,
    Xml,
}

async fn stock(
    State(state): State<Supplier>,
    OptionalTenant(tenant): OptionalTenant,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, StatusCode> {
    let (format, input) = decode::<StockRequest>(&headers, &body)?;
    if !supplier_id(&input.product_id) || input.count > MAX_QUANTITY {
        return Err(StatusCode::BAD_REQUEST);
    }
    let signed = signed(
        &state.config,
        &input.product_id,
        input.count.into(),
        &input.sign,
    );
    if !signed {
        return Err(StatusCode::FORBIDDEN);
    }
    let product = state
        .config
        .products
        .get(&input.product_id)
        .ok_or(StatusCode::NOT_FOUND)?;
    let count = tokio::time::timeout(
        REQUEST_TIMEOUT,
        state.stock.availability(tenant.as_ref(), &product.pool),
    )
    .await
    .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
    .map_err(|_| upstream_status(Failure::Rustok))?;
    reply(
        format,
        StockResponse {
            product_id: input.product_id,
            count,
        },
    )
}

async fn order(
    State(state): State<Supplier>,
    OptionalTenant(tenant): OptionalTenant,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, StatusCode> {
    let (format, input) = decode::<OrderRequest>(&headers, &body)?;
    if !supplier_id(&input.id) || input.inv == 0 {
        return Err(StatusCode::BAD_REQUEST);
    }
    if !signed(&state.config, &input.id, input.inv, &input.sign2) {
        return Err(StatusCode::FORBIDDEN);
    }
    let product = state
        .config
        .products
        .get(&input.id)
        .ok_or(StatusCode::NOT_FOUND)?;
    let goods = tokio::time::timeout(REQUEST_TIMEOUT, async {
        match state.seller.check_purchase(input.inv, product).await {
            Ok(purchase) => {
                stock::deliver(
                    state.stock.as_ref(),
                    tenant.as_ref(),
                    input.inv,
                    product,
                    purchase,
                )
                .await
            }
            Err(Failure::PurchasePending) => Ok(None),
            Err(error) => Err(error),
        }
    })
    .await
    .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
    .map_err(upstream_status)?;
    reply(
        format,
        OrderResponse {
            id: input.id,
            inv: input.inv,
            goods,
        },
    )
}

fn signed(config: &SupplierConfig, product: &str, number: u64, signature: &str) -> bool {
    let mut supplied = [0u8; 32];
    if hex::decode_to_slice(signature, &mut supplied).is_err() {
        return false;
    }
    let mut digest = Sha256::new();
    digest.update(product.as_bytes());
    digest.update(b":");
    digest.update(number.to_string().as_bytes());
    digest.update(b":");
    digest.update(config.supplier_key.expose_secret().as_bytes());
    bool::from(digest.finalize().as_slice().ct_eq(&supplied))
}

fn decode<T: DeserializeOwned>(
    headers: &HeaderMap,
    body: &[u8],
) -> Result<(Format, T), StatusCode> {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .map(str::trim)
        .ok_or(StatusCode::UNSUPPORTED_MEDIA_TYPE)?;
    if content_type.eq_ignore_ascii_case("application/json")
        || content_type.eq_ignore_ascii_case("text/json")
    {
        let value = serde_json::from_slice(body).map_err(|_| StatusCode::BAD_REQUEST)?;
        return Ok((Format::Json, value));
    }
    if content_type.eq_ignore_ascii_case("text/xml")
        || content_type.eq_ignore_ascii_case("application/xml")
    {
        let xml = std::str::from_utf8(body).map_err(|_| StatusCode::BAD_REQUEST)?;
        let xml = xml.strip_prefix('\u{feff}').unwrap_or(xml);
        validate_xml(xml)?;
        let value = quick_xml::de::from_str(xml).map_err(|_| StatusCode::BAD_REQUEST)?;
        return Ok((Format::Xml, value));
    }
    Err(StatusCode::UNSUPPORTED_MEDIA_TYPE)
}

fn validate_xml(xml: &str) -> Result<(), StatusCode> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut depth = 0;
    let mut root_seen = false;
    loop {
        match reader.read_event().map_err(|_| StatusCode::BAD_REQUEST)? {
            Event::Decl(_) if !root_seen => {}
            Event::Comment(_) => {}
            Event::Start(node) if !root_seen && node.name() == QName(b"request") => {
                root_seen = true;
                depth = 1;
            }
            Event::Start(_) if (1..32).contains(&depth) => depth += 1,
            Event::End(_) if depth > 0 => depth -= 1,
            Event::Empty(_) | Event::Text(_) | Event::CData(_) | Event::GeneralRef(_)
                if depth > 0 => {}
            Event::Eof if root_seen && depth == 0 => return Ok(()),
            _ => return Err(StatusCode::BAD_REQUEST),
        }
    }
}

fn reply(format: Format, body: impl Serialize) -> Result<Response, StatusCode> {
    let (content_type, payload) = match format {
        Format::Json => (
            "application/json",
            serde_json::to_string(&body).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
        ),
        Format::Xml => (
            "text/xml; charset=utf-8",
            quick_xml::se::to_string_with_root("response", &body)
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
        ),
    };
    Ok((
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        payload,
    )
        .into_response())
}

fn upstream_status(failure: Failure) -> StatusCode {
    if failure == Failure::InvalidPurchase {
        return StatusCode::UNPROCESSABLE_ENTITY;
    }
    tracing::warn!(upstream = ?failure, "Supplier request could not be completed");
    StatusCode::BAD_GATEWAY
}
