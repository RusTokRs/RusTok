use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use axum::{
    Form, Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{net::TcpListener, task::JoinHandle};
use url::Url;
use uuid::Uuid;

use crate::{
    client::SellerClient,
    config::{Product, Quantity, SupplierConfig},
    standalone::OAuthStockGateway,
    supplier,
};

const RECEIPT: &str = "7c589cc4-623b-40ef-a943-c5f059d84e31";

#[derive(Default)]
struct Fixture {
    login: AtomicUsize,
    oauth: AtomicUsize,
    purchases: AtomicUsize,
    lookups: AtomicUsize,
    submissions: AtomicUsize,
    disclosures: AtomicUsize,
}

async fn start(app: Router) -> (Url, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, server)
}

fn config(pool: &str) -> Arc<SupplierConfig> {
    Arc::new(SupplierConfig {
        seller_id: 70,
        seller_api_key: "test-api-key".into(),
        supplier_key: "test-supplier-key".into(),
        payment_time_offset: Some("+03:00".parse().unwrap()),
        products: BTreeMap::from([
            (
                "game-8".into(),
                Product {
                    product_id: 8,
                    pool: pool.into(),
                    quantity: Quantity::Invoice,
                },
            ),
            (
                "game-9".into(),
                Product {
                    product_id: 9,
                    pool: "EMPTY".into(),
                    quantity: Quantity::Single,
                },
            ),
        ]),
    })
}

fn signature(number: u64) -> String {
    supplier_signature("game-8", number)
}

fn supplier_signature(product: &str, number: u64) -> String {
    hex::encode(Sha256::digest(format!(
        "{product}:{number}:test-supplier-key"
    )))
}

async fn oauth(
    State(fixture): State<Arc<Fixture>>,
    headers: HeaderMap,
    Form(form): Form<BTreeMap<String, String>>,
) -> Json<Value> {
    assert!(
        headers["authorization"]
            .to_str()
            .unwrap()
            .starts_with("Basic ")
    );
    assert_eq!(form["grant_type"], "client_credentials");
    assert_eq!(
        form["scope"],
        "digital_keys:read digital_keys:create digital_keys:resolve"
    );
    fixture.oauth.fetch_add(1, Ordering::SeqCst);
    Json(json!({"access_token": "test-rustok-token", "expires_in": 60}))
}

async fn login(
    State(fixture): State<Arc<Fixture>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Json<Value> {
    assert_eq!(headers["accept"], "application/json");
    assert_eq!(body["seller_id"], 70);
    let timestamp = body["timestamp"].as_i64().unwrap();
    assert_eq!(
        body["sign"],
        hex::encode(Sha256::digest(format!("test-api-key{timestamp}")))
    );
    fixture.login.fetch_add(1, Ordering::SeqCst);
    Json(json!({
        "retval": 0, "seller_id": 70, "token": "test-seller-token",
        "valid_thru": chrono::Utc::now() + chrono::Duration::minutes(10),
    }))
}

async fn purchase(
    State(fixture): State<Arc<Fixture>>,
    Path(invoice): Path<u64>,
    Query(query): Query<BTreeMap<String, String>>,
    headers: HeaderMap,
) -> Json<Value> {
    assert_eq!(headers["accept"], "application/json");
    fixture.purchases.fetch_add(1, Ordering::SeqCst);
    assert_eq!(query["token"], "test-seller-token");
    let (state, item, count) = match invoice {
        42 => (3, 8, json!(2.0)),
        43 => (5, 8, json!(2)),
        44 => (3, 9, json!(2)),
        45 => (3, 8, json!(1.5)),
        46 => (3, 8, json!(2)),
        47 => (1, 8, json!(2)),
        48 | 49 => (3, 8, json!(2)),
        _ => panic!("unexpected invoice"),
    };
    let delivered = matches!(invoice, 48 | 49)
        || (invoice == 42 && fixture.disclosures.load(Ordering::SeqCst) != 0);
    Json(json!({"retval": 0, "content": {
        "invoice_state": state,
        "item_id": item,
        "cnt_goods": count,
        "date_pay": "2026-01-01 03:00:00",
        "unique_code_state": {"state": if delivered { 2 } else { 1 }}
    }}))
}

fn owner_auth(headers: HeaderMap) {
    assert_eq!(headers["authorization"], "Bearer test-rustok-token");
}

async fn availability(headers: HeaderMap, Json(body): Json<Value>) -> Json<Value> {
    owner_auth(headers);
    if body == json!({"pools": ["EMPTY"]}) {
        Json(json!({"EMPTY": 0}))
    } else {
        assert_eq!(body, json!({"pools": ["POOL"]}));
        Json(json!({"POOL": 15}))
    }
}

async fn lookup(
    State(fixture): State<Arc<Fixture>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    owner_auth(headers);
    fixture.lookups.fetch_add(1, Ordering::SeqCst);
    if body["invoice_id"] == "42" && fixture.submissions.load(Ordering::SeqCst) != 0 {
        return Json(json!({"id": RECEIPT, "issued": true})).into_response();
    }
    if matches!(body["invoice_id"].as_str(), Some("46" | "49")) {
        return Json(json!({"id": "2272a484-4cdd-4665-8366-b54acd6cf4dc", "issued": false}))
            .into_response();
    }
    (
        StatusCode::NOT_FOUND,
        Json(json!({"code": "DIGITAL_KEYS_NOT_FOUND"})),
    )
        .into_response()
}

async fn submit(
    State(fixture): State<Arc<Fixture>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Json<Value> {
    owner_auth(headers);
    assert_eq!(
        body,
        json!({
            "invoice_id": "42", "invoice_number": "42", "order_id": "42", "store_id": "digiseller:70",
            "paid_at": 1_767_225_600_000_i64,
            "lines": [{"line_id": "8", "pool": "POOL", "quantity": 2}]
        })
    );
    fixture.submissions.fetch_add(1, Ordering::SeqCst);
    Json(json!({"id": RECEIPT}))
}

async fn delivery(
    State(fixture): State<Arc<Fixture>>,
    Path(receipt): Path<String>,
    headers: HeaderMap,
) -> Response {
    owner_auth(headers);
    if receipt != RECEIPT {
        return (
            StatusCode::CONFLICT,
            Json(json!({"code": "DIGITAL_KEYS_INSUFFICIENT_STOCK"})),
        )
            .into_response();
    }
    fixture.disclosures.fetch_add(1, Ordering::SeqCst);
    Json(json!([
        {"line_id": "8", "pool": "POOL", "product_key": "KEY<1>"},
        {"line_id": "8", "pool": "POOL", "product_key": "KEY&2"},
    ]))
    .into_response()
}

#[tokio::test]
async fn verifies_provider_invoice_and_replays_issued_keys_through_oauth() {
    let fixture = Arc::new(Fixture::default());
    let (upstream_url, upstream_server) = start(
        Router::new()
            .route("/api/oauth/token", post(oauth))
            .route("/api/apilogin", post(login))
            .route("/api/purchase/info/{invoice}", get(purchase))
            .route("/api/digital-keys/availability", post(availability))
            .route("/api/digital-keys/invoices/lookup", post(lookup))
            .route("/api/digital-keys/invoices", post(submit))
            .route("/api/digital-keys/invoices/{id}/delivery", post(delivery))
            .with_state(fixture.clone()),
    )
    .await;
    let config = config("POOL");
    let seller = SellerClient::new(config.clone(), upstream_url.clone()).unwrap();
    let stock = Arc::new(
        OAuthStockGateway::new(
            upstream_url,
            Uuid::new_v4(),
            "test-oauth-secret".into(),
            "digiseller:70".into(),
        )
        .unwrap(),
    );
    let (url, server) = start(supplier::router(config, seller, stock)).await;
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let request = |invoice| {
        http.post(url.join("supplier/order").unwrap()).json(&json!({
            "id": "game-8", "inv": invoice, "sign2": signature(invoice),
            "count": 99, "options": [{"id": 123, "user_data": "unsigned"}],
        }))
    };

    let forbidden = http
        .post(url.join("supplier/order").unwrap())
        .json(&json!({
            "id": "game-8", "inv": 42, "sign2": signature(43)
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);
    assert_eq!(fixture.login.load(Ordering::SeqCst), 0);
    assert_eq!(fixture.oauth.load(Ordering::SeqCst), 0);

    let xml_request = |path, xml: String| {
        http.post(url.join(path).unwrap())
            .header("content-type", "text/xml; charset=utf-8")
            .body(xml)
    };
    let forbidden_xml = xml_request("supplier/stock", format!(
        r#"<!DOCTYPE request SYSTEM "https://example.test/unused"><request><product_id>game-8</product_id><count>1</count><sign>{}</sign></request>"#,
        signature(1)
    )).send().await.unwrap();
    assert_eq!(forbidden_xml.status(), StatusCode::BAD_REQUEST);
    assert_eq!(fixture.oauth.load(Ordering::SeqCst), 0);
    let unavailable = xml_request(
        "supplier/stock",
        format!(
            "<request><product_id>game-9</product_id><count>1</count><sign>{}</sign></request>",
            supplier_signature("game-9", 1)
        ),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(
        unavailable.headers()["content-type"],
        "text/xml; charset=utf-8"
    );
    assert_eq!(
        unavailable.text().await.unwrap(),
        "<response><product_id>game-9</product_id><count>0</count></response>"
    );
    let stock = http
        .post(url.join("supplier/stock").unwrap())
        .json(&json!({
            "product_id": "game-8", "count": 1, "sign": signature(1)
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(stock.status(), StatusCode::OK);
    assert_eq!(
        stock.json::<Value>().await.unwrap(),
        json!({"product_id": "game-8", "count": 15})
    );

    let first = request(42).send().await.unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(first.headers()["cache-control"], "no-store");
    let first = first.json::<Value>().await.unwrap();
    assert_eq!(
        first,
        json!({"id": "game-8", "inv": 42, "goods": "KEY&lt;1&gt;<br>\nKEY&amp;2"})
    );
    let replay = xml_request(
        "supplier/order",
        format!(
            "<request><id>game-8</id><inv>42</inv><sign2>{}</sign2></request>",
            signature(42)
        ),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(replay.status(), StatusCode::OK);
    assert_eq!(replay.headers()["cache-control"], "no-store");
    let reply: BTreeMap<String, String> =
        quick_xml::de::from_str(&replay.text().await.unwrap()).unwrap();
    assert_eq!(reply["id"], "game-8");
    assert_eq!(reply["inv"], "42");
    assert_eq!(reply["goods"], first["goods"].as_str().unwrap());

    for invoice in [43, 44, 45, 48, 49] {
        assert_eq!(
            request(invoice).send().await.unwrap().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    for invoice in [46, 47] {
        assert_eq!(
            request(invoice)
                .send()
                .await
                .unwrap()
                .json::<Value>()
                .await
                .unwrap(),
            json!({"id": "game-8", "inv": invoice})
        );
    }

    assert_eq!(fixture.login.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.oauth.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.purchases.load(Ordering::SeqCst), 9);
    assert_eq!(fixture.lookups.load(Ordering::SeqCst), 5);
    assert_eq!(fixture.submissions.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.disclosures.load(Ordering::SeqCst), 2);

    server.abort();
    upstream_server.abort();
}
