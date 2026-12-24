use std::time::Duration;

use axum::{
    body::to_bytes,
    extract::Request as AxumRequest,
    http::Method,
    middleware::{self, Next},
    response::IntoResponse,
};
use sea_orm::{ConnectOptions, DatabaseConnection};
use serde_json::{Value, json};

use crate::{
    services::statement,
    tests::vault::{setup_on, xlsx},
};

use super::*;

const WIN: &str = "DEMO0-WIN00-NOT00-REAL0-00001";
const WIN_2: &str = "DEMO0-WIN00-NOT00-REAL0-00002";
const XBOX: &str = "DEMO0-XBOX0-NOT00-REAL0-00001";
const ZERO: &str = "00000042";
const MAGENTO: Uuid = Uuid::from_u128(0x00000000_0000_4000_8000_000000000001);

#[derive(Clone, Copy)]
enum Caller {
    Operator,
    MaskedOperator,
    OtherViewer,
    ReadOnly,
    Magento,
    AutoStore,
    OtherTenant,
    OtherOperator,
}

struct Matrix {
    app: Router,
    db: DatabaseConnection,
    tenant: Uuid,
    other_tenant: Uuid,
    operator: Uuid,
    auto_store: Uuid,
}

impl Matrix {
    async fn new(db: DatabaseConnection, magento_auto_issue: bool) -> Self {
        let (db, vault, tenant, other_tenant) = setup_on(db).await;
        let auto_store = Uuid::new_v4();
        let stores = [(MAGENTO, "1", magento_auto_issue), (auto_store, "2", true)]
            .into_iter()
            .map(|(client, store, auto)| {
                (
                    client,
                    StoreBinding {
                        store_id: store.into(),
                        sales_channel: Some(
                            if client == MAGENTO {
                                "Magento"
                            } else {
                                "Digiseller"
                            }
                            .into(),
                        ),
                        pools: ["WINDOWS", "XBOX", "CREDIT"].map(str::to_owned).into(),
                        issue_on_delivery: auto,
                    },
                )
            })
            .collect();
        Self {
            app: router(HttpState {
                vault,
                stores: Arc::new(stores),
                policy: Some(SharedModuleEffectivePolicyReader(Arc::new(ActivePolicy))),
                accounting: None,
            }),
            db,
            tenant,
            other_tenant,
            operator: Uuid::new_v4(),
            auto_store,
        }
    }

    fn authenticate(&self, caller: Caller, request: &mut Request<Body>) {
        let (client, tenant, permissions) = match caller {
            Caller::Operator => (
                None,
                self.tenant,
                vec![
                    Permission::DIGITAL_KEYS_READ,
                    Permission::DIGITAL_KEYS_UPDATE,
                    Permission::DIGITAL_KEYS_EXECUTE,
                    Permission::DIGITAL_KEYS_RESOLVE,
                    Permission::DIGITAL_KEY_SECRETS_READ,
                ],
            ),
            Caller::ReadOnly => (None, self.tenant, vec![Permission::DIGITAL_KEYS_READ]),
            Caller::MaskedOperator => (None, self.tenant, vec![Permission::DIGITAL_KEYS_MANAGE]),
            Caller::OtherOperator => (None, self.other_tenant, vec![Permission::DIGITAL_KEYS_READ]),
            Caller::OtherViewer => (
                None,
                self.other_tenant,
                vec![
                    Permission::DIGITAL_KEYS_READ,
                    Permission::DIGITAL_KEY_SECRETS_READ,
                ],
            ),
            Caller::Magento | Caller::AutoStore | Caller::OtherTenant => {
                let client = if matches!(caller, Caller::AutoStore) {
                    self.auto_store
                } else {
                    MAGENTO
                };
                let tenant = if matches!(caller, Caller::OtherTenant) {
                    self.other_tenant
                } else {
                    self.tenant
                };
                (
                    Some(client),
                    tenant,
                    vec![
                        Permission::DIGITAL_KEYS_CREATE,
                        Permission::DIGITAL_KEYS_READ,
                        Permission::DIGITAL_KEYS_RESOLVE,
                    ],
                )
            }
        };
        request
            .extensions_mut()
            .insert(TenantContextExtension(TenantContext {
                id: tenant,
                name: "Digital Keys fixture".into(),
                slug: "digital-key-test".into(),
                domain: None,
                settings: json!({}),
                default_locale: "en".into(),
                is_active: true,
            }));
        let (kind, grant_type, session_id) = if client.is_some() {
            (
                AuthPrincipalKind::Service,
                "client_credentials",
                Uuid::nil(),
            )
        } else {
            (AuthPrincipalKind::DirectUser, "direct", self.operator)
        };
        request
            .extensions_mut()
            .insert(AuthPrincipalContextExtension(AuthPrincipalContext::new(
                kind,
            )));
        request
            .extensions_mut()
            .insert(AuthContextExtension(AuthContext {
                user_id: self.operator,
                session_id,
                tenant_id: tenant,
                scopes: permissions.iter().map(ToString::to_string).collect(),
                permissions,
                client_id: client,
                grant_type: grant_type.into(),
            }));
    }

    async fn request(
        &self,
        caller: Caller,
        method: Method,
        path: &str,
        body: impl Into<Body>,
        status: StatusCode,
    ) -> Value {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::AUTHORIZATION, "Bearer fixture")
            .header(header::CONTENT_TYPE, "application/json")
            .body(body.into())
            .unwrap();
        self.authenticate(caller, &mut request);
        let response = self.app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), status, "{path}");
        let bytes = to_bytes(response.into_body(), 2 * 1024 * 1024)
            .await
            .unwrap();
        if status == StatusCode::PAYLOAD_TOO_LARGE {
            return Value::Null;
        }
        serde_json::from_slice(&bytes).unwrap()
    }

    async fn post(&self, caller: Caller, path: &str, body: Value, status: StatusCode) -> Value {
        self.request(caller, Method::POST, path, body.to_string(), status)
            .await
    }

    async fn get(&self, caller: Caller, path: &str, status: StatusCode) -> Value {
        self.request(caller, Method::GET, path, Body::empty(), status)
            .await
    }

    async fn available(&self, caller: Caller) -> Value {
        self.post(
            caller,
            "/api/digital-keys/availability",
            json!({}),
            StatusCode::OK,
        )
        .await
    }
}

fn batch(format: &str, pool: &str, currency: &str, unit_cost: &str) -> String {
    format!(
        "/api/digital-keys/imports?id={}&format={format}&pool={pool}&source=fixture&location=test-warehouse&currency={currency}&unit_cost={unit_cost}",
        Uuid::new_v4()
    )
}

#[tokio::test]
async fn workspace_access_follows_stock_permissions_without_accounting() {
    let matrix = Matrix::new(Database::connect("sqlite::memory:").await.unwrap(), false).await;
    let path = "/api/digital-keys/workspace";
    matrix
        .get(Caller::Magento, path, StatusCode::FORBIDDEN)
        .await;
    for (caller, allowed) in [(Caller::ReadOnly, false), (Caller::MaskedOperator, true)] {
        let access = matrix.get(caller, path, StatusCode::OK).await;
        assert_eq!(
            access,
            json!({
                "can_reveal":false, "can_receive":allowed, "can_decide":allowed, "can_post":false,
                "can_read_journal":false, "can_read_fields":false, "can_create_fields":false,
                "can_edit_fields":false
            })
        );
    }
}

#[tokio::test]
async fn downloaded_templates_can_be_imported_through_the_owner_route() {
    for (format, mime) in [
        ("csv", "text/csv; charset=utf-8"),
        (
            "xlsx",
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        ),
        ("xml", "application/xml; charset=utf-8"),
    ] {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let matrix = Matrix::new(db, false).await;
        let path = format!("/api/digital-keys/imports/template/{format}");
        matrix
            .get(Caller::ReadOnly, &path, StatusCode::FORBIDDEN)
            .await;
        let mut request = Request::get(&path)
            .header(header::AUTHORIZATION, "Bearer fixture")
            .body(Body::empty())
            .unwrap();
        matrix.authenticate(Caller::MaskedOperator, &mut request);
        let response = matrix.app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], mime);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(
            response.headers()[header::CONTENT_DISPOSITION]
                .to_str()
                .unwrap(),
            format!("attachment; filename=\"digital-keys-template.{format}\"")
        );
        let bytes = to_bytes(response.into_body(), MAX_IMPORT_BYTES)
            .await
            .unwrap();
        matrix
            .request(
                Caller::MaskedOperator,
                Method::POST,
                &batch(format, "WINDOWS", "USD", "0"),
                bytes,
                StatusCode::OK,
            )
            .await;
        assert_eq!(matrix.available(Caller::Magento).await["WINDOWS"], 1);
    }
}

fn invoice(id: &str, store: &str, lines: Value) -> Value {
    json!({"invoice_id":id,"invoice_number":id,"order_id":id,"store_id":store,"lines":lines})
}

async fn run_storage_matrix(db: DatabaseConnection) {
    use Caller::*;
    use StatusCode as S;

    let matrix = Matrix::new(db, false).await;
    assert_eq!(
        matrix.available(Magento).await,
        json!({"WINDOWS":0,"XBOX":0,"CREDIT":0})
    );

    let windows_batch = batch("xlsx", "WINDOWS", "USD", "1.25");
    let workbook = xlsx(&format!(
        r#"<c r="A2" t="inlineStr"><is><t>{WIN}</t></is></c>"#
    ));
    let forged_actor = format!("{windows_batch}&recorded_by={}", Uuid::new_v4());
    matrix
        .request(
            Operator,
            Method::POST,
            &forged_actor,
            workbook.clone(),
            S::BAD_REQUEST,
        )
        .await;
    let imported = matrix
        .request(
            MaskedOperator,
            Method::POST,
            &windows_batch,
            workbook.clone(),
            S::OK,
        )
        .await;
    assert_eq!(
        matrix
            .request(Operator, Method::POST, &windows_batch, workbook, S::OK)
            .await,
        imported
    );
    let batch_id = imported["id"].as_str().unwrap();
    let units_query = format!("/api/digital-keys/units?pool=WINDOWS&batch_id={batch_id}");
    let page = matrix.get(MaskedOperator, &units_query, S::OK).await;
    let units = page["units"].as_array().unwrap();
    assert_eq!(units.len(), 1);
    assert_eq!(units[0]["pool"], "WINDOWS");
    assert_eq!(units[0]["unit_cost"], "1.25");
    assert_eq!(units[0]["recorded_by"], json!(matrix.operator));
    assert_eq!(units[0]["issued_at"], Value::Null);
    assert_eq!(units[0]["sale"], Value::Null);
    assert_eq!(page["next_before_id"], Value::Null);
    assert_eq!(page["can_reveal"], false);
    assert!(!page.to_string().contains(WIN));
    assert!(units[0].get("ciphertext").is_none());
    assert!(units[0].get("fingerprint").is_none());
    let viewer_page = matrix.get(Operator, &units_query, S::OK).await;
    assert_eq!(viewer_page["can_reveal"], true);
    assert!(!viewer_page.to_string().contains(WIN));
    let unit_id = units[0]["id"].as_str().unwrap();
    let reveal = format!("/api/digital-keys/units/{unit_id}/reveal");
    for denied in [MaskedOperator, ReadOnly, Magento] {
        let result = matrix.post(denied, &reveal, json!({}), S::FORBIDDEN).await;
        assert!(!result.to_string().contains(WIN));
    }
    matrix
        .post(OtherViewer, &reveal, json!({}), S::NOT_FOUND)
        .await;
    assert_eq!(
        matrix.post(Operator, &reveal, json!({}), S::OK).await,
        json!({"id":unit_id,"product_key":WIN})
    );
    let audit = matrix
        .db
        .query_all_raw(statement(
            &matrix.db,
            "SELECT unit_id, disclosed_by FROM digital_key_unit_disclosures WHERE tenant_id=$1",
            [matrix.tenant.into()],
        ))
        .await
        .unwrap();
    assert_eq!(audit.len(), 1);
    assert_eq!(
        audit[0].try_get_by::<Uuid, _>("unit_id").unwrap(),
        Uuid::parse_str(unit_id).unwrap()
    );
    assert_eq!(
        audit[0].try_get_by::<Uuid, _>("disclosed_by").unwrap(),
        matrix.operator
    );
    matrix.get(Magento, &units_query, S::FORBIDDEN).await;
    assert_eq!(
        matrix.get(OtherOperator, &units_query, S::OK).await["units"],
        json!([])
    );
    let csv_page = (0..101).fold(String::from("product_key\n"), |mut csv, index| {
        csv.push_str(&format!("DEMO-PAGE-{index}\n"));
        csv
    });
    matrix
        .request(
            Operator,
            Method::POST,
            &batch("csv", "PAGINATION", "USD", "1.25"),
            csv_page,
            S::OK,
        )
        .await;
    let first = matrix
        .get(Operator, "/api/digital-keys/units?pool=PAGINATION", S::OK)
        .await;
    assert_eq!(first["units"].as_array().unwrap().len(), 100);
    let cursor = first["next_before_id"].as_str().unwrap();
    let last = matrix
        .get(
            Operator,
            &format!("/api/digital-keys/units?pool=PAGINATION&before_id={cursor}"),
            S::OK,
        )
        .await;
    let rows = last["units"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_ne!(rows[0]["id"], cursor);
    assert_eq!(last["next_before_id"], Value::Null);
    let csv = format!("type,sku,product_key\nserial,WINDOWS,{WIN_2}\n");
    matrix
        .request(
            Operator,
            Method::POST,
            &batch("csv", "WINDOWS", "EUR", "1.50"),
            csv,
            S::OK,
        )
        .await;
    matrix
        .request(
            Operator,
            Method::POST,
            &batch("csv", "CREDIT", "JPY", "12"),
            format!("product_key\n{ZERO}\n"),
            S::OK,
        )
        .await;

    let duplicate = format!("product_key\nSHOULD-ROLL-BACK\n{WIN}\n");
    matrix
        .request(
            Operator,
            Method::POST,
            &batch("csv", "XBOX", "USD", "1"),
            duplicate,
            S::CONFLICT,
        )
        .await;
    matrix
        .request(
            Operator,
            Method::POST,
            &windows_batch,
            xlsx(r#"<c r="A2" t="inlineStr"><is><t>DEMO-OTHER-WINDOWS</t></is></c>"#),
            S::CONFLICT,
        )
        .await;
    for (format, body) in [
        (
            "csv",
            Body::from("type,sku,product_key\nkey,WRONG-POOL,DEMO-BAD\n"),
        ),
        ("xml", Body::from("<keys><key>UNBALANCED</keys>")),
        (
            "xml",
            Body::from("<!DOCTYPE keys [<!ENTITY x 'test'>]><keys><key>&x;</key></keys>"),
        ),
        (
            "xlsx",
            Body::from(xlsx(
                r#"<c r="A2" t="str"><f>CONCAT("0",7)</f><v>07</v></c>"#,
            )),
        ),
        ("xlsx", Body::from(xlsx(r#"<c r="A2"><v>0042</v></c>"#))),
        (
            "xlsx",
            Body::from([0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1].to_vec()),
        ),
        ("xls", Body::from("not an XLSX workbook")),
    ] {
        matrix
            .request(
                Operator,
                Method::POST,
                &batch(format, "XBOX", "USD", "1"),
                body,
                S::BAD_REQUEST,
            )
            .await;
    }
    matrix
        .request(
            Operator,
            Method::POST,
            &batch("csv", "XBOX", "USD", "1"),
            "product_key\nDEMO-DUPLICATE\nDEMO-DUPLICATE\n",
            S::CONFLICT,
        )
        .await;
    let too_many = format!(
        "product_key\n{}",
        (0..1001)
            .map(|id| format!("DEMO-LIMIT-{id}\n"))
            .collect::<String>()
    );
    matrix
        .request(
            Operator,
            Method::POST,
            &batch("csv", "XBOX", "USD", "1"),
            too_many,
            S::BAD_REQUEST,
        )
        .await;
    matrix
        .request(
            Operator,
            Method::POST,
            &batch("csv", "XBOX", "USD", "1"),
            vec![b'x'; MAX_IMPORT_BYTES + 1],
            S::PAYLOAD_TOO_LARGE,
        )
        .await;
    for (currency, cost) in [("JPY", "1.25"), ("USD", "-1"), ("usd", "1"), ("XXX", "1")] {
        matrix
            .request(
                Operator,
                Method::POST,
                &batch("csv", "XBOX", currency, cost),
                "product_key\nDEMO-COST\n",
                S::BAD_REQUEST,
            )
            .await;
    }
    matrix
        .request(
            Magento,
            Method::POST,
            &batch("csv", "XBOX", "USD", "1"),
            "product_key\nDEMO-NOT-AUTHORIZED\n",
            S::FORBIDDEN,
        )
        .await;
    assert_eq!(
        matrix.available(Magento).await,
        json!({"WINDOWS":2,"XBOX":0,"CREDIT":1})
    );
    assert_eq!(
        matrix.available(OtherTenant).await,
        json!({"WINDOWS":0,"XBOX":0,"CREDIT":0})
    );

    let lines = json!([{"line_id":"B","pool":"XBOX","quantity":1},{"line_id":"A","pool":"WINDOWS","quantity":2}]);
    let mut paid_invoice = invoice("matrix-1", "1", lines.clone());
    let paid_at = 1_767_225_600_000_i64;
    paid_invoice["paid_at"] = json!(paid_at);
    let submitted = matrix
        .post(
            Magento,
            "/api/digital-keys/invoices",
            paid_invoice.clone(),
            S::OK,
        )
        .await;
    assert_eq!(
        matrix
            .post(Magento, "/api/digital-keys/invoices", paid_invoice, S::OK)
            .await,
        submitted
    );
    let mut conflicting = lines;
    conflicting[0]["quantity"] = json!(2);
    matrix
        .post(
            Magento,
            "/api/digital-keys/invoices",
            invoice("matrix-1", "1", conflicting),
            S::CONFLICT,
        )
        .await;
    matrix
        .post(
            Magento,
            "/api/digital-keys/invoices",
            invoice(
                "wrong-store",
                "2",
                json!([{"line_id":"A","pool":"CREDIT","quantity":1}]),
            ),
            S::FORBIDDEN,
        )
        .await;
    matrix
        .post(
            Magento,
            "/api/digital-keys/invoices",
            invoice(
                "wrong-pool",
                "1",
                json!([{"line_id":"A","pool":"OTHER","quantity":1}]),
            ),
            S::FORBIDDEN,
        )
        .await;
    matrix
        .post(
            Magento,
            "/api/digital-keys/invoices",
            invoice(
                "bad-qty",
                "1",
                json!([{"line_id":"A","pool":"CREDIT","quantity":501}]),
            ),
            S::BAD_REQUEST,
        )
        .await;

    let detail = format!(
        "/api/digital-keys/invoices/{}",
        submitted["id"].as_str().unwrap()
    );
    let delivery = format!("{detail}/delivery");
    let approve = format!("{detail}/approve");
    let acknowledge = format!("{detail}/delivered");
    let reject = format!("{detail}/reject");
    let pending = matrix
        .get(
            Operator,
            "/api/digital-keys/invoices?pending_only=true&sales_channel=Magento",
            S::OK,
        )
        .await;
    assert_eq!(pending.as_array().unwrap().len(), 1);
    assert_eq!(pending[0]["id"], submitted["id"]);
    assert_eq!(pending[0]["paid_at"], paid_at);
    matrix
        .post(Magento, &delivery, json!({}), S::CONFLICT)
        .await;
    matrix
        .post(Magento, &acknowledge, json!({}), S::CONFLICT)
        .await;
    matrix
        .post(ReadOnly, &approve, json!({}), S::FORBIDDEN)
        .await;
    matrix
        .post(Operator, &approve, json!({}), S::CONFLICT)
        .await;
    assert_eq!(
        matrix.available(Magento).await,
        json!({"WINDOWS":2,"XBOX":0,"CREDIT":1})
    );

    matrix
        .request(
            Operator,
            Method::POST,
            &batch("xml", "XBOX", "USD", "2.50"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><keys><key>{XBOX}&amp;ТЕСТ</key></keys>"#
            ),
            S::OK,
        )
        .await;
    let approval = matrix
        .post(MaskedOperator, &approve, json!({}), S::OK)
        .await;
    assert_eq!(approval, json!({ "id": submitted["id"] }));
    matrix.post(Operator, &approve, json!({}), S::OK).await;
    assert_eq!(
        matrix
            .get(
                Operator,
                "/api/digital-keys/invoices?pending_only=true&sales_channel=Magento",
                S::OK
            )
            .await,
        json!([])
    );
    let magento_unit = matrix.get(Operator, &units_query, S::OK).await;
    assert!(magento_unit["units"][0]["issued_at"].is_i64());
    let unit = &magento_unit["units"][0];
    assert_eq!(unit["sale"]["channel"], "Magento");
    assert_eq!(unit["sale"]["store_id"], "1");
    assert_eq!(unit["sale"]["order_id"], "matrix-1");
    assert_eq!(unit["sale"]["paid_at"], paid_at);
    assert_eq!(unit["sale"]["delivery_started_at"], Value::Null);
    let issue_time = unit["issued_at"].as_i64().unwrap();
    assert_eq!(
        matrix
            .get(
                Operator,
                &format!("{units_query}&sales_channel=Magento&issued_from_ms={issue_time}"),
                S::OK
            )
            .await["units"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        matrix
            .get(
                Operator,
                &format!("{units_query}&issued_until_ms={issue_time}"),
                S::OK
            )
            .await["units"],
        json!([])
    );
    matrix.post(Operator, &reject, json!({}), S::CONFLICT).await;
    matrix
        .post(AutoStore, &delivery, json!({}), S::NOT_FOUND)
        .await;
    matrix
        .post(OtherTenant, &delivery, json!({}), S::NOT_FOUND)
        .await;
    matrix
        .post(
            MaskedOperator,
            &format!("{detail}/disclose"),
            json!({}),
            S::FORBIDDEN,
        )
        .await;
    let issued = matrix.post(Magento, &delivery, json!({}), S::OK).await;
    assert_eq!(
        matrix.post(Magento, &delivery, json!({}), S::OK).await,
        issued
    );
    let mut windows: Vec<_> = issued
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["line_id"] == "A")
        .map(|row| row["product_key"].as_str().unwrap())
        .collect();
    windows.sort_unstable();
    assert_eq!(windows, [WIN, WIN_2]);
    assert!(
        issued
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["line_id"] == "B" && row["product_key"] == format!("{XBOX}&ТЕСТ"))
    );
    assert!(
        !matrix
            .get(ReadOnly, &detail, S::OK)
            .await
            .to_string()
            .contains("NOT00")
    );
    assert!(
        !matrix
            .get(Operator, "/api/digital-keys/invoices", S::OK)
            .await
            .to_string()
            .contains("NOT00")
    );
    matrix.post(Magento, &acknowledge, json!({}), S::OK).await;
    matrix.post(Magento, &acknowledge, json!({}), S::OK).await;
    let acknowledged = matrix.get(Operator, &units_query, S::OK).await;
    assert!(acknowledged["units"][0]["sale"]["delivered_at"].is_i64());
    matrix
        .post(Magento, &delivery, json!({}), S::CONFLICT)
        .await;
    let direct = matrix
        .post(Operator, &format!("{detail}/disclose"), json!({}), S::OK)
        .await;
    assert_eq!(direct, issued);

    let one = json!([{"line_id":"C","pool":"CREDIT","quantity":1}]);
    let reject_id = matrix
        .post(
            AutoStore,
            "/api/digital-keys/invoices",
            invoice("matrix-reject", "2", one.clone()),
            S::OK,
        )
        .await;
    let rejected = format!(
        "/api/digital-keys/invoices/{}",
        reject_id["id"].as_str().unwrap()
    );
    matrix
        .post(Operator, &format!("{rejected}/reject"), json!({}), S::OK)
        .await;
    matrix
        .post(Operator, &format!("{rejected}/reject"), json!({}), S::OK)
        .await;
    matrix
        .post(
            Operator,
            &format!("{rejected}/approve"),
            json!({}),
            S::CONFLICT,
        )
        .await;
    matrix
        .post(
            AutoStore,
            &format!("{rejected}/delivery"),
            json!({}),
            S::CONFLICT,
        )
        .await;
    assert_eq!(matrix.available(AutoStore).await["CREDIT"], 1);

    let automatic = matrix
        .post(
            AutoStore,
            "/api/digital-keys/invoices",
            invoice("matrix-auto", "2", one),
            S::OK,
        )
        .await;
    let auto_url = format!(
        "/api/digital-keys/invoices/{}/delivery",
        automatic["id"].as_str().unwrap()
    );
    assert_eq!(
        matrix.post(AutoStore, &auto_url, json!({}), S::OK).await[0]["product_key"],
        ZERO
    );
    let other_sale = matrix
        .get(
            Operator,
            "/api/digital-keys/units?pool=CREDIT&sales_channel=Digiseller",
            S::OK,
        )
        .await;
    assert_eq!(other_sale["units"][0]["sale"]["channel"], "Digiseller");
    assert_eq!(other_sale["units"][0]["sale"]["store_id"], "2");
    assert_eq!(other_sale["units"][0]["sale"]["order_id"], "matrix-auto");
    assert!(other_sale["units"][0]["sale"]["delivery_started_at"].is_i64());
    assert_eq!(other_sale["units"][0]["sale"]["delivered_at"], Value::Null);
    assert_eq!(
        matrix.available(Magento).await,
        json!({"WINDOWS":0,"XBOX":0,"CREDIT":0})
    );

    let report = matrix
        .post(Magento, "/api/digital-keys/pool-report", json!({}), S::OK)
        .await;
    let rows = report.as_array().unwrap();
    let windows = rows.iter().find(|row| row["pool"] == "WINDOWS").unwrap();
    assert_eq!(
        (
            &windows["received"],
            &windows["sold"],
            &windows["available"]
        ),
        (&json!(2), &json!(2), &json!(0))
    );
    let credit = rows.iter().find(|row| row["pool"] == "CREDIT").unwrap();
    assert_eq!(credit["sold"], 0);
    let costs = matrix
        .get(Operator, "/api/digital-keys/stock?pool=WINDOWS", S::OK)
        .await;
    let costs = costs.as_array().unwrap();
    for (currency, cost) in [("USD", 125), ("EUR", 150)] {
        let row = costs
            .iter()
            .find(|row| row["currency"] == currency)
            .unwrap();
        assert_eq!(row["issued_cost_in_period_minor"], cost);
        assert_eq!(row["location"], "test-warehouse");
        assert_eq!(row["source"], "fixture");
    }
    let audit = matrix
        .db
        .query_one_raw(Statement::from_string(
            matrix.db.get_database_backend(),
            "SELECT COUNT(*) AS n FROM digital_key_disclosures",
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(audit.try_get_by::<i64, _>("n").unwrap(), 4);
}

#[tokio::test]
async fn imports_and_delivery_matrix() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.execute_unprepared("PRAGMA foreign_keys = ON")
        .await
        .unwrap();
    run_storage_matrix(db).await;
}

async fn postgres_fixture() -> (DatabaseConnection, DatabaseConnection, String) {
    let url = std::env::var("RUSTOK_DIGITAL_KEYS_TEST_DATABASE_URL").unwrap();
    let admin = Database::connect(&url).await.unwrap();
    let schema = format!("digital_key_matrix_{}", Uuid::new_v4().simple());
    admin
        .execute_unprepared(&format!("CREATE SCHEMA {schema}"))
        .await
        .unwrap();
    let mut options = ConnectOptions::new(url);
    options.set_schema_search_path(&schema);
    (admin, Database::connect(options).await.unwrap(), schema)
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database"]
async fn postgres_imports_and_delivery_matrix() {
    let (admin, db, schema) = postgres_fixture().await;
    run_storage_matrix(db).await;
    admin
        .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL, Magento PHP client, PHP cURL, Python and OpenSSL"]
async fn postgres_magento_client_over_https() {
    let (admin, db, schema) = postgres_fixture().await;
    let matrix = Arc::new(Matrix::new(db, true).await);
    matrix
        .request(
            Caller::Operator,
            Method::POST,
            &batch("xml", "XBOX", "USD", "1.25"),
            format!("<keys><key>{XBOX}</key></keys>"),
            StatusCode::OK,
        )
        .await;
    let claims = matrix.clone();
    let app = matrix.app.clone().layer(middleware::from_fn(
        move |mut request: AxumRequest, next: Next| {
            let claims = claims.clone();
            async move {
                if request.headers().get(header::AUTHORIZATION).and_then(|h| h.to_str().ok()) != Some("Bearer magento-fixture-token") {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                claims.authenticate(Caller::Magento, &mut request);
                next.run(request).await
            }
        },
    )).route(
        "/api/oauth/token",
        post(|headers: HeaderMap, axum::Form(form): axum::Form<BTreeMap<String, String>>| async move {
            assert_eq!(headers.get(header::AUTHORIZATION).and_then(|h| h.to_str().ok()),
                Some("Basic MDAwMDAwMDAtMDAwMC00MDAwLTgwMDAtMDAwMDAwMDAwMDAxOmZpeHR1cmUtc2VjcmV0"));
            assert_eq!(form.get("grant_type").map(String::as_str), Some("client_credentials"));
            assert_eq!(form.get("scope").map(String::as_str),
                Some("digital_keys:create digital_keys:resolve digital_keys:read"));
            Json(json!({"access_token": "magento-fixture-token", "expires_in": 900, "token_type": "Bearer"}))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let runner = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/scripts/magento-client-probe.py"
    );
    let result = tokio::time::timeout(
        Duration::from_secs(30),
        tokio::process::Command::new("python3")
            .arg(runner)
            .arg(upstream.to_string())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .expect("Magento transport probe timed out")
    .expect("could not run the Magento transport probe");
    server.abort();
    admin
        .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .unwrap();
    assert!(
        result.status.success(),
        "Magento client probe failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
}
