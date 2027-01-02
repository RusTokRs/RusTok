use super::*;
use rustok_fulfillment::{
    FulfillmentService,
    dto::{CreateShippingOptionInput, ShippingOptionTranslationInput},
};
use rustok_fulfillment_ports::{ShippingOptionReadBinding, ShippingOptionResponse};
use rustok_test_utils::response::{GraphqlCheck, axum::collect};

#[derive(Clone, Copy, PartialEq)]
enum Wire {
    Rest,
    Graphql,
}
use Wire::*;
#[derive(Clone, Copy, PartialEq)]
enum Operation {
    Store,
    Detail,
    List,
}
use Operation::*;

const FIELDS: &str = "id tenant_id:tenantId name currency_code:currencyCode amount provider_id:providerId active allowed_shipping_profile_slugs:allowedShippingProfileSlugs metadata created_at:createdAt updated_at:updatedAt requested_locale:requestedLocale effective_locale:effectiveLocale available_locales:availableLocales translation_revision:translationRevision translations {locale name}";

struct Fixture {
    db: DatabaseConnection,
    host: HostRuntimeContext,
    tenant: Uuid,
    user: Uuid,
    rows: Vec<ShippingOptionResponse>,
    foreign: ShippingOptionResponse,
}
async fn seed(
    service: &FulfillmentService,
    tenant: Uuid,
    name: &str,
    currency: &str,
    metadata: Value,
) -> ShippingOptionResponse {
    service
        .create_shipping_option(
            tenant,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".into(),
                    name: name.into(),
                }],
                currency_code: currency.into(),
                amount: Decimal::new(1295, 2),
                provider_id: Some("manual".into()),
                allowed_shipping_profile_slugs: None,
                metadata,
            },
        )
        .await
        .unwrap()
}
impl Fixture {
    async fn new() -> Self {
        let db = setup_test_db().await;
        support::ensure_commerce_schema(&db).await;
        let tenant = Uuid::new_v4();
        let other = Uuid::new_v4();
        for id in [tenant, other] {
            seed_tenant(&db, id).await;
        }
        let service = FulfillmentService::new(db.clone());
        let foreign = seed(&service, other, "Foreign", "eur", json!({})).await;
        let mut rows = Vec::new();
        for (name, currency, meta) in [
            ("Parcel First", "eur", json!({"tag":"a"})),
            ("Parcel Second", "eur", json!({})),
            ("Parcel Closed", "eur", json!({})),
            ("Air", "usd", json!({})),
            (
                "Mobile",
                "eur",
                json!({"channel_visibility":{"allowed_channel_slugs":["mobile-app"]}}),
            ),
        ] {
            let option = seed(&service, tenant, name, currency, meta).await;
            rows.push(if name == "Parcel Closed" {
                service
                    .deactivate_shipping_option(tenant, option.id)
                    .await
                    .unwrap()
            } else {
                option
            });
        }
        // Seed values are the oracle for business data. Use the owner only for
        // generated identities, revision digests and commit timestamps.
        for (row, (name, currency, active)) in rows.iter().zip([
            ("Parcel First", "EUR", true),
            ("Parcel Second", "EUR", true),
            ("Parcel Closed", "EUR", false),
            ("Air", "USD", true),
            ("Mobile", "EUR", true),
        ]) {
            assert_eq!(row.tenant_id, tenant);
            assert!(!row.id.is_nil());
            assert_eq!(
                (&*row.name, &*row.currency_code, row.active),
                (name, currency, active)
            );
            assert!(!row.translation_revision.is_empty());
        }
        let host = host_runtime(&db, Arc::new(ScriptedFulfillmentReadPort::recording()))
            .with_shared_value(buyer_fixture_policy(&db));
        Self {
            db,
            host,
            tenant,
            user: Uuid::new_v4(),
            rows,
            foreign,
        }
    }
    fn api(&self, wire: Wire, tenant: Uuid, granted: bool, host: HostRuntimeContext) -> Api {
        let mut auth = auth_context(tenant, self.user);
        if !granted {
            auth.permissions.clear();
        }
        self.with_auth(wire, tenant, auth, host)
    }

    fn with_auth(
        &self,
        wire: Wire,
        tenant: Uuid,
        auth: AuthContext,
        host: HostRuntimeContext,
    ) -> Api {
        match wire {
            Rest => Api::Rest(
                rest_router_with_host(&host, tenant_context(tenant), auth),
                tenant,
            ),
            Graphql => Api::Graphql(
                graphql_schema_with_host(
                    &self.db,
                    tenant_context(tenant),
                    request_context(tenant),
                    auth,
                    host,
                ),
                tenant,
            ),
        }
    }
}

enum Api {
    Rest(Router, Uuid),
    Graphql(CommerceSchema, Uuid),
}
impl Api {
    async fn request(
        &self,
        op: Operation,
        path: &str,
        filter: Value,
        failure: Option<(StatusCode, &str, &str)>,
    ) -> Value {
        match self {
            Self::Rest(router, tenant) => {
                let request = Request::get(path)
                    .header("X-Tenant-ID", tenant.to_string())
                    .body(Body::empty())
                    .unwrap();
                let response = router.clone().oneshot(request).await.unwrap();
                let status = failure.map_or(StatusCode::OK, |f| f.0);
                assert_eq!(response.status(), status, "{path}");
                let response = collect("shipping", status, response, 64 * 1024)
                    .await
                    .unwrap();
                let body: Value = response.check().json().unwrap();
                if let Some((_, code, _)) = failure {
                    assert_eq!(body["code"], code);
                    assert!(!body.to_string().contains(OWNER_SENTINEL));
                }
                body
            }
            Self::Graphql(schema, tenant) => {
                let (name, args, ty, selection) = match op {
                    Store => (
                        "storefrontShippingOptions",
                        "filter",
                        "StorefrontContextFilter",
                        FIELDS.into(),
                    ),
                    Detail => ("shippingOption", "id", "UUID!", FIELDS.into()),
                    List => (
                        "shippingOptions",
                        "filter",
                        "ShippingOptionsFilter",
                        format!("items {{ {FIELDS} }} page perPage total hasNext"),
                    ),
                };
                let query = format!(
                    "query($tenant: UUID!, $input: {ty}) {{ {name}(tenantId:$tenant,{args}:$input) {{ {selection} }} }}"
                );
                let request = GraphqlRequest::new(query).variables(
                    async_graphql::Variables::from_json(json!({"tenant":tenant,"input":filter})),
                );
                let response = response_json(&schema.execute(request).await);
                let check = GraphqlCheck::new("shipping", &response).unwrap();
                if let Some((status, _, code)) = failure {
                    if status == StatusCode::NOT_FOUND {
                        check.assert_no_errors().unwrap();
                        assert_eq!(response["data"].get(name), Some(&Value::Null));
                        return Value::Null;
                    }
                    check.assert_error_count(1).unwrap();
                    check.error_path(0, &[json!(name)]).unwrap();
                    check.error_code(0, code).unwrap();
                    assert!(!response.to_string().contains(OWNER_SENTINEL));
                    if op == Detail {
                        assert_eq!(response["data"].get(name), Some(&Value::Null));
                    } else {
                        assert_eq!(response.get("data"), Some(&Value::Null));
                    }
                    return response["errors"][0]["extensions"].clone();
                }
                assert!(response.get("errors").is_none(), "{response}");
                check.assert_no_errors().unwrap();
                response["data"].get(name).unwrap().clone()
            }
        }
    }
}

fn projection(wire: Wire, mut actual: Value, row: &ShippingOptionResponse) -> Value {
    // The two protocols serialize timestamps and metadata differently.
    if wire == Graphql {
        actual["metadata"] = serde_json::from_str(actual["metadata"].as_str().unwrap()).unwrap();
        for (key, time) in [
            ("created_at", row.created_at),
            ("updated_at", row.updated_at),
        ] {
            assert_eq!(actual[key], time.to_rfc3339());
            actual[key] = json!(time);
        }
    }
    let expected = json!({"id":row.id,"tenant_id":row.tenant_id,"name":row.name,"currency_code":row.currency_code,
    "amount":"12.95","provider_id":"manual","active":row.active,"allowed_shipping_profile_slugs":null,
    "metadata":row.metadata,"created_at":row.created_at,"updated_at":row.updated_at,
    "requested_locale":"ru-RU","effective_locale":"en","available_locales":["en"],
    "translation_revision":row.translation_revision,"translations":[{"locale":"en","name":row.name}]});
    assert_eq!(actual, expected, "rustok-api:response-field");
    // Resource IDs, timestamps and revision digests were checked against their own store.
    for field in [
        "id",
        "tenant_id",
        "created_at",
        "updated_at",
        "translation_revision",
    ] {
        actual.as_object_mut().unwrap().remove(field);
    }
    actual
}
fn rows(wire: Wire, items: &Value, expected: &[ShippingOptionResponse]) -> Value {
    let items = items.as_array().unwrap();
    println!("rustok-api-count rows {} {}", expected.len(), items.len());
    assert_eq!(items.len(), expected.len(), "rustok-api:row-count");
    Value::Array(
        items
            .iter()
            .zip(expected)
            .map(|(item, row)| projection(wire, item.clone(), row))
            .collect(),
    )
}

struct FailRead(bool);
#[async_trait]
impl rustok_fulfillment_ports::ShippingOptionReadPort for FailRead {
    async fn read_shipping_option_projection(
        &self,
        _: PortContext,
        _: rustok_fulfillment_ports::ReadShippingOptionProjectionRequest,
    ) -> Result<ShippingOptionResponse, PortError> {
        Err(port_error(
            PortErrorKind::Unavailable,
            "shipping.offline",
            self.0,
        ))
    }
    async fn list_shipping_option_projections(
        &self,
        _: PortContext,
        _: rustok_fulfillment_ports::ListShippingOptionProjectionsRequest,
    ) -> Result<Vec<ShippingOptionResponse>, PortError> {
        panic!("detail query unexpectedly listed options")
    }
}

async fn scenario(op: Operation, wire: Wire) -> Vec<Value> {
    let f = Fixture::new().await;
    let api = f.api(wire, f.tenant, true, f.host.clone());
    let mut observed = Vec::new();
    let id = f.rows[0].id;
    let (path, filter) = match op {
        Detail => (format!("/admin/shipping-options/{id}"), json!(id)),
        List => ("/admin/shipping-options".into(), Value::Null),
        Store => (
            "/store/shipping-options?currency_code=EUR&locale=ru-RU".into(),
            json!({"currencyCode":"EUR","locale":"ru-RU"}),
        ),
    };
    let wrong_actor = f.with_auth(
        wire,
        f.tenant,
        auth_context(f.foreign.tenant_id, f.user),
        f.host.clone(),
    );
    // REST rejects inconsistent trusted extensions in RequestContext before the handler.
    if let Api::Rest(router, tenant) = wrong_actor {
        let request = Request::get(&path)
            .header("X-Tenant-ID", tenant.to_string())
            .body(Body::empty())
            .unwrap();
        let response = collect(
            "mismatched tenant",
            StatusCode::INTERNAL_SERVER_ERROR,
            router.oneshot(request).await.unwrap(),
            256,
        )
        .await
        .unwrap();
        assert_eq!(
            response.check().text("text/plain").unwrap(),
            "Trusted auth context tenant mismatch"
        );
    } else {
        wrong_actor
            .request(
                op,
                &path,
                filter.clone(),
                Some((
                    StatusCode::FORBIDDEN,
                    "commerce_permission_denied",
                    "PERMISSION_DENIED",
                )),
            )
            .await;
    }
    if op != Store {
        let denied = f.api(wire, f.tenant, false, f.host.clone());
        denied
            .request(
                op,
                &path,
                filter.clone(),
                Some((
                    StatusCode::FORBIDDEN,
                    "commerce_permission_denied",
                    "PERMISSION_DENIED",
                )),
            )
            .await;
    }
    match op {
        Detail => {
            let value = api.request(op, &path, filter.clone(), None).await;
            observed.push(projection(wire, value, &f.rows[0]));
            for absent in [Uuid::new_v4(), f.foreign.id] {
                let body = api
                    .request(
                        op,
                        &format!("/admin/shipping-options/{absent}"),
                        json!(absent),
                        Some((StatusCode::NOT_FOUND, "commerce_admin_not_found", "")),
                    )
                    .await;
                if wire == Rest {
                    assert_eq!(
                        body,
                        json!({"code":"commerce_admin_not_found","message":"Commerce resource not found","retryable":false})
                    );
                }
            }
            let other = f.api(wire, f.foreign.tenant_id, true, f.host.clone());
            let foreign = other
                .request(
                    op,
                    &format!("/admin/shipping-options/{}", f.foreign.id),
                    json!(f.foreign.id),
                    None,
                )
                .await;
            observed.push(projection(wire, foreign, &f.foreign));
            for retryable in [false, true] {
                let host = f
                    .host
                    .clone()
                    .with_shared_value(Some(ShippingOptionReadBinding {
                        storefront: Arc::new(FailRead(retryable)),
                        admin: rustok_fulfillment::in_process_shipping_option_admin_read_port(
                            f.db.clone(),
                        ),
                    }));
                let failed = f
                    .api(wire, f.tenant, true, host)
                    .request(
                        op,
                        &path,
                        filter.clone(),
                        Some((
                            StatusCode::SERVICE_UNAVAILABLE,
                            "commerce_admin_fulfillment_storage_unavailable",
                            "SHIPPING_OPTION_TEMPORARILY_UNAVAILABLE",
                        )),
                    )
                    .await;
                // GraphQL exposes a stable category policy. HTTP forwards the individual decision.
                assert_eq!(
                    failed["retryable"],
                    if wire == Rest { retryable } else { true },
                    "rustok-api:response-field"
                );
            }
        }
        Store => {
            let result = api.request(op, &path, filter.clone(), None).await;
            observed.push(rows(wire, &result, &f.rows[..2]));
            let empty = api
                .request(
                    op,
                    "/store/shipping-options?currency_code=JPY&locale=ru-RU",
                    json!({"currencyCode":"JPY","locale":"ru-RU"}),
                    None,
                )
                .await;
            observed.push(rows(wire, &empty, &[]));
        }
        List => {
            for (suffix, input, expected) in [
                ("", Value::Null, &f.rows[..]),
                ("?active=false", json!({"active":false}), &f.rows[2..3]),
                (
                    "?currency_code=usd",
                    json!({"currencyCode":"usd"}),
                    &f.rows[3..4],
                ),
                (
                    "?provider_id=absent",
                    json!({"providerId":"absent"}),
                    &f.rows[..0],
                ),
            ] {
                let result = api
                    .request(op, &format!("{path}{suffix}"), input, None)
                    .await;
                let total = expected.len();
                let items = if wire == Rest {
                    assert_eq!(
                        result["meta"],
                        json!({"page":1,"per_page":20,"total":total,"total_pages":usize::from(total>0),"has_next":false,"has_prev":false})
                    );
                    &result["data"]
                } else {
                    assert_eq!(result["total"], total);
                    assert_eq!(result["page"], 1);
                    assert_eq!(result["perPage"], 20);
                    assert_eq!(result["hasNext"], false);
                    &result["items"]
                };
                observed.push(rows(wire, items, expected));
            }
            for (page, per, expected) in [
                (1, 1, &f.rows[..1]),
                (2, 1, &f.rows[1..2]),
                (3, 1, &f.rows[..0]),
                (0, 0, &f.rows[..1]),
                (1, 101, &f.rows[..2]),
                (u64::MAX, 2, &f.rows[..0]),
            ] {
                let uri = format!(
                    "{path}?active=true&currency_code=eur&provider_id=MANUAL&search=PaRCel&page={page}&per_page={per}"
                );
                let input = json!({"active":true,"currencyCode":"eur","providerId":"MANUAL","search":"PaRCel","page":page,"perPage":per});
                let data = api.request(op, &uri, input, None).await;
                let page = page.max(1);
                let per = per.clamp(1, 100);
                let next = page == 1 && per == 1;
                let items = if wire == Rest {
                    assert_eq!(
                        data["meta"],
                        json!({"page":page,"per_page":per,"total":2,"total_pages":2_u64.div_ceil(per),"has_next":next,"has_prev":page>1})
                    );
                    &data["data"]
                } else {
                    assert_eq!(data["page"], page);
                    assert_eq!(data["perPage"], per);
                    assert_eq!(data["total"], 2);
                    assert_eq!(data["hasNext"], next);
                    &data["items"]
                };
                observed.push(rows(wire, items, expected));
            }
        }
    }
    let withdrawn = f.api(
        wire,
        f.tenant,
        true,
        f.host
            .clone()
            .with_shared_value(None::<ShippingOptionReadBinding>),
    );
    withdrawn
        .request(
            op,
            &path,
            filter,
            Some((
                StatusCode::SERVICE_UNAVAILABLE,
                if op == Store {
                    "commerce_store_shipping_unavailable"
                } else {
                    "commerce_admin_fulfillment_storage_unavailable"
                },
                "SHIPPING_OPTION_TEMPORARILY_UNAVAILABLE",
            )),
        )
        .await;
    let service = FulfillmentService::new(f.db.clone());
    for (tenant, before) in [
        (f.tenant, &f.rows[..]),
        (f.foreign.tenant_id, std::slice::from_ref(&f.foreign)),
    ] {
        let stored = service
            .list_all_shipping_options(tenant, None, None)
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(stored).unwrap(),
            serde_json::to_value(before).unwrap(),
            "read changed owner state"
        );
    }
    observed
}

macro_rules! cases {
    ($name:ident,$op:ident) => {
        mod $name {
            use super::*;
            #[tokio::test]
            async fn rest() {
                scenario($op, Rest).await;
            }
            #[tokio::test]
            async fn graphql() {
                scenario($op, Graphql).await;
            }
            #[tokio::test]
            async fn parity() {
                assert_eq!(scenario($op, Rest).await, scenario($op, Graphql).await);
            }
        }
    };
}
cases!(storefront_shipping_options, Store);
cases!(shipping_option, Detail);
cases!(shipping_options, List);
