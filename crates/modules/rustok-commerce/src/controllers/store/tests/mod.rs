use super::{
    MODULE_SLUG, RequestedCartContext, StoreAddCartLineItemInput, StoreCartContextPatch,
    StoreLineItemResolution, cart_context_metadata, checkout_actor_id, ensure_store_cart_access,
    merge_metadata, requested_cart_context,
};
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Path, State};
use axum::http::{Request, StatusCode};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::Response;
use rust_decimal::Decimal;
use rustok_api::Permission;
use rustok_api::RequestContext;
use rustok_api::context::ChannelResolutionSource;
use rustok_api::{AuthContext, ChannelContext, TenantContext};
pub use rustok_api::{AuthContextExtension, ChannelContextExtension, TenantContextExtension};
use rustok_cart::dto::SetCartAdjustmentInput;
use rustok_pricing::PricingService;
use rustok_pricing_ports::PriceResolutionContext;
use rustok_region::dto::{CreateRegionInput, RegionResponse, RegionTranslationInput};
use rustok_region::services::RegionService;
use rustok_test_utils::db::setup_test_db;
use rustok_test_utils::mock_transactional_event_bus;
pub use sea_orm::ConnectionTrait;
use sea_orm::{DatabaseBackend, Statement};
use serde_json::json;
pub use std::str::FromStr;
pub use tower::util::ServiceExt;
use uuid::Uuid;

use std::convert::Infallible;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Poll};

use crate::dto::{
    AddCartLineItemInput, CartLineFulfillmentRequirement, CartResponse, CreateCartInput,
    CreateProductInput, CreateShippingOptionInput, CreateVariantInput, PriceInput,
    ProductTranslationInput, ShippingOptionTranslationInput, StoreContextResponse,
};
use rustok_cart::CartService;
use rustok_customer::CustomerService;
use rustok_customer::dto::CreateCustomerInput;
use rustok_fulfillment::FulfillmentService;
use rustok_product::CatalogService;

mod support {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/mod.rs"));
}

fn sample_cart(customer_id: Option<Uuid>) -> CartResponse {
    CartResponse {
        id: Uuid::new_v4(),
        tenant_id: Uuid::new_v4(),
        channel_id: None,
        channel_slug: None,
        customer_id,
        email: Some("buyer@example.com".to_string()),
        region_id: None,
        country_code: None,
        locale_code: None,
        selected_shipping_option_id: None,
        status: "active".to_string(),
        currency_code: "USD".to_string(),
        subtotal_amount: Decimal::ZERO,
        adjustment_total: Decimal::ZERO,
        shipping_total: Decimal::ZERO,
        total_amount: Decimal::ZERO,
        tax_total: Decimal::ZERO,
        metadata: serde_json::json!({}),
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        completed_at: None,
        line_items: Vec::new(),
        adjustments: Vec::new(),
        tax_lines: Vec::new(),
        delivery_groups: Vec::new(),
    }
}

fn pricing_context(currency_code: &str, quantity: i32) -> PriceResolutionContext {
    PriceResolutionContext {
        currency_code: currency_code.to_ascii_uppercase(),
        region_id: None,
        price_list_id: None,
        channel_id: None,
        channel_slug: None,
        quantity: Some(quantity),
    }
}

fn sample_request_context(locale: &str) -> RequestContext {
    RequestContext {
        tenant_id: Uuid::new_v4(),
        user_id: None,
        correlation_id: "test-correlation-id".to_string(),
        channel_id: None,
        channel_slug: None,
        channel_resolution_source: None,
        locale: locale.to_string(),
    }
}

fn sample_channel_context(slug: &str) -> ChannelContext {
    ChannelContext {
        id: Uuid::new_v4(),
        tenant_id: Uuid::new_v4(),
        slug: slug.to_string(),
        name: format!("Channel {slug}"),
        is_active: true,
        status: "active".to_string(),
        target_type: Some("web_domain".to_string()),
        target_value: Some(format!("{slug}.example.test")),
        settings: json!({}),
        resolution_source: ChannelResolutionSource::Host,
        resolution_trace: Vec::new(),
    }
}

async fn seed_channel_binding(
    db: &sea_orm::DatabaseConnection,
    channel: &ChannelContext,
    module_slug: &str,
    is_enabled: bool,
) {
    db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "INSERT INTO channels (id, tenant_id, slug, is_active, is_default, settings, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
            vec![
                channel.id.into(),
                channel.tenant_id.into(),
                channel.slug.clone().into(),
                channel.is_active.into(),
                false.into(),
                channel.settings.to_string().into(),
            ],
        ))
        .await
        .expect("channel should be inserted for test");

    db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "INSERT INTO channel_module_bindings (id, channel_id, module_slug, is_enabled, settings, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
            vec![
                Uuid::new_v4().into(),
                channel.id.into(),
                module_slug.into(),
                is_enabled.into(),
                json!({}).to_string().into(),
            ],
        ))
        .await
        .expect("channel module binding should be inserted for test");
}

async fn set_stock_location_channel_visibility(
    db: &sea_orm::DatabaseConnection,
    tenant_id: Uuid,
    allowed_channel_slugs: &[&str],
) {
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "UPDATE stock_locations SET metadata = ? WHERE tenant_id = ?",
        vec![
            json!({
                "channel_visibility": {
                    "allowed_channel_slugs": allowed_channel_slugs
                }
            })
            .to_string()
            .into(),
            tenant_id.into(),
        ],
    ))
    .await
    .expect("stock location visibility should be updated");
}

pub(crate) fn test_catalog_service(db: sea_orm::DatabaseConnection) -> CatalogService {
    let event_bus = mock_transactional_event_bus();
    CatalogService::new(db.clone(), event_bus.clone())
        .with_pricing_port(rustok_pricing::in_process_product_pricing_port(
            Some(rustok_product::in_process_product_variant_pricing_reference_port()),
            event_bus.clone(),
            Some(rustok_pricing::PricingChannelRuntime::from(
                rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
            )),
        ))
        .with_inventory_port(rustok_inventory::in_process_product_inventory_port(
            crate::services::context::embedded_inventory_transaction_reference(),
            db,
            event_bus.clone(),
        ))
}

pub(crate) fn storefront_product_input() -> CreateProductInput {
    CreateProductInput {
        attribute_values: Default::default(),
        translations: vec![
            ProductTranslationInput {
                locale: "en".to_string(),
                title: "Storefront Product".to_string(),
                description: Some("English description".to_string()),
                handle: Some("storefront-product-en".to_string()),
                meta_title: None,
                meta_description: None,
            },
            ProductTranslationInput {
                locale: "de".to_string(),
                title: "Storefront Produkt".to_string(),
                description: Some("German description".to_string()),
                handle: Some("storefront-product-de".to_string()),
                meta_title: None,
                meta_description: None,
            },
        ],
        variant_axes: vec![],
        variants: vec![CreateVariantInput {
            sku: Some("STOREFRONT-SKU-1".to_string()),
            barcode: None,
            shipping_profile_slug: None,
            axis_values: vec![],
            attribute_values: vec![],
            prices: vec![PriceInput {
                currency_code: "EUR".to_string(),
                channel_id: None,
                channel_slug: None,
                amount: Decimal::from_str("19.99").expect("valid decimal"),
                compare_at_amount: None,
            }],
            inventory_quantity: 0,
            inventory_policy: "deny".to_string(),
            weight: None,
            weight_unit: None,
        }],
        seller_id: None,
        vendor: Some("Storefront Vendor".to_string()),
        product_type: Some("physical".to_string()),
        shipping_profile_slug: None,
        primary_category_id: None,
        brands: vec![],
        tags: vec![],
        publish: false,
        metadata: json!({}),
    }
}

pub(crate) fn test_app_context(
    db: sea_orm::DatabaseConnection,
) -> crate::controllers::CommerceHttpRuntime {
    let event_bus = rustok_core::events::TransactionalEventBus::new(std::sync::Arc::new(
        rustok_outbox::OutboxTransport::new(db.clone()),
    ));
    crate::controllers::CommerceHttpRuntime::in_process(db, event_bus)
}

pub(crate) async fn seed_store_tenant_context(db: &sea_orm::DatabaseConnection, tenant_id: Uuid) {
    db.execute_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Sqlite,
            "INSERT INTO tenants (id, name, slug, domain, settings, default_locale, is_active, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
            vec![
                tenant_id.into(),
                "Store Test Tenant".into(),
                format!("store-test-{tenant_id}").into(),
                sea_orm::Value::String(None),
                json!({}).to_string().into(),
                "en".into(),
                true.into(),
            ],
        ))
        .await
        .expect("tenant should be inserted");

    for (locale, name, native_name, is_default) in [
        ("en", "English", "English", true),
        ("de", "German", "Deutsch", false),
    ] {
        db.execute_raw(sea_orm::Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Sqlite,
                "INSERT INTO tenant_locales (id, tenant_id, locale, name, native_name, is_default, is_enabled, fallback_locale, created_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP)",
                vec![
                    Uuid::new_v4().into(),
                    tenant_id.into(),
                    locale.into(),
                    name.into(),
                    native_name.into(),
                    is_default.into(),
                    true.into(),
                    sea_orm::Value::String(None),
                ],
            ))
            .await
            .expect("tenant locale should be inserted");
    }

    db.execute_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Sqlite,
            "INSERT INTO tenant_modules (id, tenant_id, module_slug, enabled, settings, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
            vec![
                Uuid::new_v4().into(),
                tenant_id.into(),
                "commerce".into(),
                true.into(),
                json!({}).to_string().into(),
            ],
        ))
        .await
        .expect("commerce module should be enabled for tenant");
}

pub(crate) async fn create_customer_for_user(
    db: &sea_orm::DatabaseConnection,
    tenant_id: Uuid,
    user_id: Uuid,
    email: &str,
) -> Uuid {
    CustomerService::new(db.clone())
        .create_customer(
            tenant_id,
            CreateCustomerInput {
                user_id: Some(user_id),
                email: email.to_string(),
                first_name: Some("Store".to_string()),
                last_name: Some("Customer".to_string()),
                phone: None,
                locale: Some("de".to_string()),
                metadata: json!({}),
            },
        )
        .await
        .expect("customer should be created")
        .id
}

#[derive(Clone)]
pub(crate) struct TransportRequestContext {
    tenant: TenantContext,
    auth: Option<AuthContext>,
    channel: Option<ChannelContext>,
}

#[derive(Clone)]
pub(crate) struct StorefrontTestClient {
    router: Router,
    guest_cart_token: Arc<Mutex<Option<axum::http::HeaderValue>>>,
}

impl tower::Service<Request<Body>> for StorefrontTestClient {
    type Response = Response;
    type Error = Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Response, Infallible>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut TaskContext<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, mut request: Request<Body>) -> Self::Future {
        if !request
            .headers()
            .contains_key(rustok_cart::GUEST_CART_TOKEN_HEADER)
            && let Some(token) = self
                .guest_cart_token
                .lock()
                .expect("guest cart test token lock")
                .clone()
        {
            request
                .headers_mut()
                .insert(rustok_cart::GUEST_CART_TOKEN_HEADER, token);
        }

        let router = self.router.clone();
        let guest_cart_token = self.guest_cart_token.clone();
        Box::pin(async move {
            let response = tower::ServiceExt::oneshot(router, request).await?;
            if let Some(token) = response
                .headers()
                .get(rustok_cart::GUEST_CART_TOKEN_HEADER)
                .cloned()
            {
                *guest_cart_token.lock().expect("guest cart test token lock") = Some(token);
            }
            Ok(response)
        })
    }
}

impl StorefrontTestClient {
    pub(crate) fn with_guest_cart_token(self, token: String) -> Self {
        let token = axum::http::HeaderValue::from_str(&token)
            .expect("guest cart test token must be a valid header value");
        *self
            .guest_cart_token
            .lock()
            .expect("guest cart test token lock") = Some(token);
        self
    }

    pub(crate) fn clear_guest_cart_token(&self) {
        *self
            .guest_cart_token
            .lock()
            .expect("guest cart test token lock") = None;
    }
}

#[test]
fn store_cart_ownership_distinguishes_authentication_from_authorization() {
    let owner_id = Uuid::new_v4();
    let mut cart = sample_cart(Some(owner_id));

    let unauthenticated = super::ensure_store_cart_access(&cart, None, None)
        .expect_err("unauthenticated access to a customer cart must require authentication");
    assert_eq!(unauthenticated.status, StatusCode::UNAUTHORIZED);

    let authenticated = AuthContext {
        user_id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        tenant_id: cart.tenant_id,
        permissions: Vec::new(),
        client_id: None,
        scopes: Vec::new(),
        grant_type: "direct".to_string(),
    };
    let forbidden = super::ensure_store_cart_access(&cart, None, Some(&authenticated))
        .expect_err("authenticated non-owner access must be forbidden");
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN);

    let owner_auth = AuthContext {
        user_id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        tenant_id: cart.tenant_id,
        permissions: Vec::new(),
        client_id: None,
        scopes: Vec::new(),
        grant_type: "direct".to_string(),
    };
    cart.customer_id = Some(owner_id);
    assert!(
        super::ensure_store_cart_access(&cart, Some(owner_id), Some(&owner_auth)).is_ok(),
        "the actual customer owner must retain access"
    );
}

pub(crate) async fn inject_transport_context(
    State(context): State<TransportRequestContext>,
    req: axum::extract::Request,
    next: Next,
) -> Response {
    let (mut parts, body) = req.into_parts();
    let resolved_locale =
        rustok_api::resolve_request_locale(&parts, Some(context.tenant.default_locale.as_str()));
    parts.extensions.insert(resolved_locale);
    parts
        .extensions
        .insert(TenantContextExtension(context.tenant));
    if let Some(auth) = context.auth {
        parts.extensions.insert(AuthContextExtension(auth));
    }
    if let Some(channel) = context.channel {
        parts.extensions.insert(ChannelContextExtension(channel));
    }
    let req = axum::extract::Request::from_parts(parts, body);
    next.run(req).await
}

pub(crate) fn commerce_transport_router(
    ctx: crate::controllers::CommerceHttpRuntime,
    tenant: TenantContext,
) -> StorefrontTestClient {
    commerce_transport_router_with_auth(ctx, tenant, None)
}

pub(crate) fn commerce_transport_router_with_auth(
    ctx: crate::controllers::CommerceHttpRuntime,
    tenant: TenantContext,
    auth: Option<AuthContext>,
) -> StorefrontTestClient {
    commerce_transport_router_with_context(ctx, tenant, auth, None)
}

pub(crate) fn commerce_transport_router_with_context(
    ctx: crate::controllers::CommerceHttpRuntime,
    tenant: TenantContext,
    auth: Option<AuthContext>,
    channel: Option<ChannelContext>,
) -> StorefrontTestClient {
    let router = Router::new()
        .nest("/store", crate::controllers::store::axum_router())
        .with_state(ctx);

    let router = router
        .layer(axum::middleware::from_fn(
            rustok_cart::guest_access_http::resolve,
        ))
        .layer(from_fn_with_state(
            TransportRequestContext {
                tenant,
                auth,
                channel,
            },
            inject_transport_context,
        ));

    StorefrontTestClient {
        router,
        guest_cart_token: Arc::new(Mutex::new(None)),
    }
}

pub mod cart_patch;
pub mod carts;
pub mod checkout;
pub mod products;
pub mod shipping;

#[test]
fn support_shipment_context_constructs_valid_port_context() {
    let ctx = support::shipment_context(Uuid::new_v4());
    assert!(!ctx.tenant_id.is_empty());
}
