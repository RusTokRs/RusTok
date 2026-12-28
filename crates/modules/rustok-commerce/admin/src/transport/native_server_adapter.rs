use leptos::prelude::*;
#[cfg(feature = "ssr")]
use rustok_api::HostRuntimeContext;
#[cfg(feature = "ssr")]
use rustok_ui_core::normalize_ui_text as optional_text;
use serde::{Deserialize, Serialize};
use std::fmt::{Display, Formatter};

use crate::model::{
    CommerceAdminCartSnapshot, CommerceCartPromotionDraft, CommerceCartPromotionPreview,
    CommerceOrderChange, CommerceOrderChangeActionDraft, CommerceOrderChangeList,
};
#[cfg(feature = "ssr")]
use crate::model::{CommerceCartPromotionKind, CommerceCartPromotionScope};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ApiError {
    Graphql(String),
    ServerFn(String),
}

impl Display for ApiError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Graphql(error) => write!(f, "{error}"),
            Self::ServerFn(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ApiError {}

impl From<ServerFnError> for ApiError {
    fn from(value: ServerFnError) -> Self {
        Self::ServerFn(value.to_string())
    }
}

pub async fn fetch_order_changes(
    _token: Option<String>,
    _tenant_slug: Option<String>,
    tenant_id: String,
    order_id: Option<String>,
    status: Option<String>,
) -> Result<CommerceOrderChangeList, ApiError> {
    commerce_admin_order_changes_native(tenant_id, order_id, status)
        .await
        .map_err(Into::into)
}

pub async fn apply_order_change(
    _token: Option<String>,
    _tenant_slug: Option<String>,
    tenant_id: String,
    id: String,
    draft: CommerceOrderChangeActionDraft,
) -> Result<CommerceOrderChange, ApiError> {
    commerce_admin_apply_order_change_native(tenant_id, id, draft)
        .await
        .map_err(Into::into)
}

pub async fn cancel_order_change(
    _token: Option<String>,
    _tenant_slug: Option<String>,
    tenant_id: String,
    id: String,
    draft: CommerceOrderChangeActionDraft,
) -> Result<CommerceOrderChange, ApiError> {
    commerce_admin_cancel_order_change_native(tenant_id, id, draft)
        .await
        .map_err(Into::into)
}

pub async fn preview_cart_promotion(
    cart_id: String,
    payload: CommerceCartPromotionDraft,
) -> Result<CommerceCartPromotionPreview, ApiError> {
    commerce_admin_preview_cart_promotion_native(cart_id, payload)
        .await
        .map_err(Into::into)
}

pub async fn apply_cart_promotion(
    cart_id: String,
    payload: CommerceCartPromotionDraft,
) -> Result<CommerceAdminCartSnapshot, ApiError> {
    commerce_admin_apply_cart_promotion_native(cart_id, payload)
        .await
        .map_err(Into::into)
}

#[cfg(feature = "ssr")]
fn ensure_permission(
    permissions: &[rustok_api::Permission],
    required: &[rustok_api::Permission],
    message: &str,
) -> Result<(), ServerFnError> {
    if required
        .iter()
        .any(|permission| permissions.iter().any(|value| value == permission))
    {
        Ok(())
    } else {
        Err(ServerFnError::new(format!("Permission denied: {message}")))
    }
}

#[cfg(feature = "ssr")]
fn parse_cart_id(value: &str) -> Result<uuid::Uuid, ServerFnError> {
    uuid::Uuid::parse_str(value.trim()).map_err(|_| ServerFnError::new("Invalid cart_id"))
}

#[cfg(feature = "ssr")]
fn parse_optional_line_item_id(
    value: &str,
    scope: &CommerceCartPromotionScope,
) -> Result<Option<uuid::Uuid>, ServerFnError> {
    let trimmed = value.trim();
    match scope {
        CommerceCartPromotionScope::Cart | CommerceCartPromotionScope::Shipping => {
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Err(ServerFnError::new(
                    "line_item_id is allowed only for line_item scope",
                ))
            }
        }
        CommerceCartPromotionScope::LineItem => {
            if trimmed.is_empty() {
                return Err(ServerFnError::new(
                    "line_item_id is required for line_item scope",
                ));
            }
            uuid::Uuid::parse_str(trimmed)
                .map(Some)
                .map_err(|_| ServerFnError::new("Invalid line_item_id"))
        }
    }
}

#[cfg(feature = "ssr")]
fn parse_decimal(value: &str, field_name: &str) -> Result<rust_decimal::Decimal, ServerFnError> {
    value
        .trim()
        .parse::<rust_decimal::Decimal>()
        .map_err(|_| ServerFnError::new(format!("Invalid {field_name}")))
}

#[cfg(feature = "ssr")]
fn parse_required_decimal(
    value: &str,
    field_name: &str,
) -> Result<rust_decimal::Decimal, ServerFnError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(ServerFnError::new(format!(
            "{field_name} is required for the selected promotion kind"
        )));
    }
    parse_decimal(trimmed, field_name)
}

#[cfg(feature = "ssr")]
fn ensure_unused_decimal(value: &str, field_name: &str) -> Result<(), ServerFnError> {
    if value.trim().is_empty() {
        Ok(())
    } else {
        Err(ServerFnError::new(format!(
            "{field_name} must be omitted for the selected promotion kind"
        )))
    }
}

#[cfg(feature = "ssr")]
fn parse_metadata_json(value: &str) -> Result<serde_json::Value, ServerFnError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        Ok(serde_json::Value::Object(Default::default()))
    } else {
        serde_json::from_str(trimmed)
            .map_err(|_| ServerFnError::new("Invalid JSON metadata payload"))
    }
}

#[cfg(feature = "ssr")]
fn normalize_source_id(value: &str) -> Result<String, ServerFnError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        Err(ServerFnError::new("source_id is required"))
    } else {
        Ok(trimmed.to_string())
    }
}

#[cfg(feature = "ssr")]
fn cart_promotion_port_context(
    tenant: &rustok_api::TenantContext,
    auth: &rustok_api::AuthContext,
    cart_id: uuid::Uuid,
    operation: &str,
    is_write: bool,
) -> rustok_api::PortContext {
    let correlation_id = format!("commerce-admin-cart-promotion:{operation}:{cart_id}");
    let context = rustok_api::PortContext::new(
        tenant.id.to_string(),
        rustok_api::PortActor::user(auth.user_id.to_string()),
        tenant.default_locale.as_str(),
        correlation_id.clone(),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    if is_write {
        context.with_idempotency_key(correlation_id)
    } else {
        context
    }
}

#[cfg(feature = "ssr")]
fn cart_promotion_request(
    cart_id: uuid::Uuid,
    payload: &CommerceCartPromotionDraft,
    line_item_id: Option<uuid::Uuid>,
    metadata: serde_json::Value,
) -> Result<rustok_cart::CartPromotionRequest, ServerFnError> {
    let source_id = normalize_source_id(&payload.source_id)?;
    let (kind, amount) = match &payload.kind {
        CommerceCartPromotionKind::PercentageDiscount => {
            ensure_unused_decimal(&payload.amount, "amount")?;
            (
                rustok_cart::CartPromotionKindRequest::PercentageDiscount,
                parse_required_decimal(&payload.discount_percent, "discount_percent")?,
            )
        }
        CommerceCartPromotionKind::FixedDiscount => {
            ensure_unused_decimal(&payload.discount_percent, "discount_percent")?;
            (
                rustok_cart::CartPromotionKindRequest::FixedDiscount,
                parse_required_decimal(&payload.amount, "amount")?,
            )
        }
    };
    let scope = match &payload.scope {
        CommerceCartPromotionScope::Cart => rustok_cart::CartPromotionScopeRequest::Cart,
        CommerceCartPromotionScope::LineItem => rustok_cart::CartPromotionScopeRequest::LineItem,
        CommerceCartPromotionScope::Shipping => rustok_cart::CartPromotionScopeRequest::Shipping,
    };
    Ok(rustok_cart::CartPromotionRequest {
        cart_id,
        line_item_id,
        scope,
        kind,
        source_id,
        amount,
        metadata,
    })
}

#[cfg(feature = "ssr")]
async fn preview_cart_promotion_native_with_context(
    app_ctx: &HostRuntimeContext,
    auth: &rustok_api::AuthContext,
    tenant: &rustok_api::TenantContext,
    cart_id: String,
    payload: CommerceCartPromotionDraft,
) -> Result<CommerceCartPromotionPreview, ServerFnError> {
    use rustok_api::Permission;

    ensure_permission(
        &auth.permissions,
        &[Permission::ORDERS_READ],
        "orders:read required",
    )?;

    let cart_id = parse_cart_id(&cart_id)?;
    let line_item_id = parse_optional_line_item_id(&payload.line_item_id, &payload.scope)?;
    let request = cart_promotion_request(cart_id, &payload, line_item_id, serde_json::Value::Null)?;
    let preview = app_ctx
        .shared_get::<rustok_cart::CartShippingRuntime>()
        .unwrap_or_default()
        .promotion_port(app_ctx.db_clone())
        .read_cart_promotion_preview(
            cart_promotion_port_context(tenant, auth, cart_id, "preview", false),
            request,
        )
        .await
        .map_err(|error| ServerFnError::new(error.message))?;

    Ok(map_cart_promotion_preview(payload.scope, preview))
}

#[cfg(feature = "ssr")]
async fn apply_cart_promotion_native_with_context(
    app_ctx: &HostRuntimeContext,
    auth: &rustok_api::AuthContext,
    tenant: &rustok_api::TenantContext,
    cart_id: String,
    payload: CommerceCartPromotionDraft,
) -> Result<CommerceAdminCartSnapshot, ServerFnError> {
    use rustok_api::Permission;

    ensure_permission(
        &auth.permissions,
        &[Permission::ORDERS_UPDATE],
        "orders:update required",
    )?;

    let cart_id = parse_cart_id(&cart_id)?;
    let line_item_id = parse_optional_line_item_id(&payload.line_item_id, &payload.scope)?;
    let metadata = parse_metadata_json(&payload.metadata_json)?;
    let request = cart_promotion_request(cart_id, &payload, line_item_id, metadata)?;
    let cart = app_ctx
        .shared_get::<rustok_cart::CartShippingRuntime>()
        .unwrap_or_default()
        .promotion_port(app_ctx.db_clone())
        .apply_cart_promotion(
            cart_promotion_port_context(tenant, auth, cart_id, "apply", true),
            request,
        )
        .await
        .map_err(|error| ServerFnError::new(error.message))?;

    Ok(map_cart_snapshot(cart))
}

#[cfg(feature = "ssr")]
fn map_cart_promotion_preview(
    scope: CommerceCartPromotionScope,
    preview: rustok_cart::services::cart::CartPromotionPreview,
) -> CommerceCartPromotionPreview {
    CommerceCartPromotionPreview {
        kind: match preview.kind {
            rustok_cart::services::cart::CartPromotionKind::PercentageDiscount => {
                CommerceCartPromotionKind::PercentageDiscount
            }
            rustok_cart::services::cart::CartPromotionKind::FixedDiscount => {
                CommerceCartPromotionKind::FixedDiscount
            }
        },
        scope,
        line_item_id: preview.line_item_id.map(|value| value.to_string()),
        currency_code: preview.currency_code,
        base_amount: preview.base_amount.normalize().to_string(),
        adjustment_amount: preview.adjustment_amount.normalize().to_string(),
        adjusted_amount: preview.adjusted_amount.normalize().to_string(),
    }
}

#[cfg(feature = "ssr")]
fn map_cart_snapshot(cart: rustok_cart::dto::CartResponse) -> CommerceAdminCartSnapshot {
    CommerceAdminCartSnapshot {
        id: cart.id.to_string(),
        currency_code: cart.currency_code,
        shipping_total: cart.shipping_total.normalize().to_string(),
        adjustment_total: cart.adjustment_total.normalize().to_string(),
        total_amount: cart.total_amount.normalize().to_string(),
        adjustments: cart
            .adjustments
            .into_iter()
            .map(|adjustment| crate::model::CommerceAdminCartAdjustment {
                id: adjustment.id.to_string(),
                line_item_id: adjustment.line_item_id.map(|value| value.to_string()),
                source_type: adjustment.source_type,
                source_id: adjustment.source_id,
                scope: adjustment
                    .metadata
                    .get("scope")
                    .and_then(|value| value.as_str())
                    .map(ToString::to_string),
                amount: adjustment.amount.normalize().to_string(),
                currency_code: adjustment.currency_code,
                metadata: adjustment.metadata.to_string(),
            })
            .collect(),
    }
}

#[server(prefix = "/api/fn", endpoint = "commerce/admin/order-changes")]
async fn commerce_admin_order_changes_native(
    tenant_id: String,
    order_id: Option<String>,
    status: Option<String>,
) -> Result<CommerceOrderChangeList, ServerFnError> {
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (tenant_id, order_id, status);
        Err(ServerFnError::new(
            "commerce/admin/order-changes requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "commerce/admin/apply-order-change")]
async fn commerce_admin_apply_order_change_native(
    tenant_id: String,
    id: String,
    draft: CommerceOrderChangeActionDraft,
) -> Result<CommerceOrderChange, ServerFnError> {
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (tenant_id, id, draft);
        Err(ServerFnError::new(
            "commerce/admin/apply-order-change requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "commerce/admin/cancel-order-change")]
async fn commerce_admin_cancel_order_change_native(
    tenant_id: String,
    id: String,
    draft: CommerceOrderChangeActionDraft,
) -> Result<CommerceOrderChange, ServerFnError> {
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (tenant_id, id, draft);
        Err(ServerFnError::new(
            "commerce/admin/cancel-order-change requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "commerce/admin/preview-cart-promotion")]
async fn commerce_admin_preview_cart_promotion_native(
    cart_id: String,
    payload: CommerceCartPromotionDraft,
) -> Result<CommerceCartPromotionPreview, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::{AuthContext, TenantContext};

        let app_ctx = expect_context::<HostRuntimeContext>();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        preview_cart_promotion_native_with_context(&app_ctx, &auth, &tenant, cart_id, payload).await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (cart_id, payload);
        Err(ServerFnError::new(
            "commerce/admin/preview-cart-promotion requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "commerce/admin/apply-cart-promotion")]
async fn commerce_admin_apply_cart_promotion_native(
    cart_id: String,
    payload: CommerceCartPromotionDraft,
) -> Result<CommerceAdminCartSnapshot, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::{AuthContext, TenantContext};

        let app_ctx = expect_context::<HostRuntimeContext>();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        apply_cart_promotion_native_with_context(&app_ctx, &auth, &tenant, cart_id, payload).await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (cart_id, payload);
        Err(ServerFnError::new(
            "commerce/admin/apply-cart-promotion requires the `ssr` feature",
        ))
    }
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;
    use rustok_api::Permission;
    use rustok_api::{AuthContext, HostRuntimeContext, TenantContext};
    use rustok_cart::dto::{AddCartLineItemInput, CreateCartInput};
    use rustok_fulfillment::FulfillmentService;
    use rustok_fulfillment::dto::CreateShippingOptionInput;
    use rustok_test_utils::db::setup_test_db;
    use rustok_test_utils::mock_non_durable_event_bus;
    use serde_json::json;

    mod support {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../tests/support/mod.rs"
        ));
    }

    fn test_app_context(db: sea_orm::DatabaseConnection) -> HostRuntimeContext {
        HostRuntimeContext::new(db.clone())
            .with_shared_value(rustok_cart::CartShippingRuntime::new(
                rustok_fulfillment::in_process_shipping_option_read_port(db),
            ))
            .with_shared_value(mock_non_durable_event_bus())
    }

    fn test_tenant() -> TenantContext {
        TenantContext {
            id: uuid::Uuid::new_v4(),
            slug: "acme".to_string(),
            name: "Acme".to_string(),
            domain: None,
            settings: json!({}),
            default_locale: "en".to_string(),
            is_active: true,
        }
    }

    fn auth_with_permissions(permissions: Vec<Permission>) -> AuthContext {
        AuthContext {
            user_id: uuid::Uuid::new_v4(),
            session_id: uuid::Uuid::new_v4(),
            tenant_id: uuid::Uuid::new_v4(),
            permissions,
            client_id: None,
            scopes: vec![],
            grant_type: "password".to_string(),
        }
    }

    async fn seed_tenant_context(db: &sea_orm::DatabaseConnection, tenant: &TenantContext) {
        rustok_test_host::insert_project(
            db,
            tenant.id,
            &tenant.name,
            &tenant.slug,
            &tenant.default_locale,
            tenant.domain.as_deref(),
        )
        .await
        .expect("insert commerce project");
        rustok_test_host::insert_language(
            db,
            tenant.id,
            &tenant.default_locale,
            "English",
            "English",
            true,
        )
        .await
        .expect("insert default language");
    }

    async fn create_shipping_profile_for_cart(
        db: &sea_orm::DatabaseConnection,
        tenant_id: uuid::Uuid,
    ) {
        use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Set};

        rustok_commerce::entities::shipping_profile::ActiveModel {
            id: Set(uuid::Uuid::new_v4()),
            tenant_id: Set(tenant_id),
            slug: Set("default".to_string()),
            active: Set(true),
            metadata: Set(json!({})),
            created_at: Set(chrono::Utc::now().into()),
            updated_at: Set(chrono::Utc::now().into()),
        }
        .insert(db)
        .await
        .expect("insert shipping profile");

        rustok_commerce::entities::shipping_profile_translation::ActiveModel {
            id: Set(uuid::Uuid::new_v4()),
            shipping_profile_id: Set(rustok_commerce::entities::shipping_profile::Entity::find()
                .filter(rustok_commerce::entities::shipping_profile::Column::TenantId.eq(tenant_id))
                .one(db)
                .await
                .expect("load shipping profile")
                .expect("shipping profile exists")
                .id),
            locale: Set("en".to_string()),
            name: Set("Default".to_string()),
            description: Set(Some("Default shipping profile".to_string())),
        }
        .insert(db)
        .await
        .expect("insert shipping profile translation");
    }

    async fn create_shipping_option_for_cart(
        db: &sea_orm::DatabaseConnection,
        tenant_id: uuid::Uuid,
    ) -> uuid::Uuid {
        let service = FulfillmentService::new(db.clone());
        let option = service
            .create_shipping_option(
                tenant_id,
                CreateShippingOptionInput {
                    provider_id: Some("manual".to_string()),
                    amount: rust_decimal::Decimal::new(999, 2),
                    currency_code: "EUR".to_string(),
                    allowed_shipping_profile_slugs: Some(vec!["default".to_string()]),
                    translations: vec![rustok_fulfillment::dto::ShippingOptionTranslationInput {
                        locale: "en".to_string(),
                        name: "Standard shipping".to_string(),
                    }],
                    metadata: json!({}),
                },
            )
            .await
            .expect("create shipping option");
        option.id
    }

    async fn seed_cart_with_shipping(
        db: &sea_orm::DatabaseConnection,
        tenant: &TenantContext,
    ) -> (uuid::Uuid, uuid::Uuid) {
        support::ensure_commerce_schema(db).await;
        seed_tenant_context(db, tenant).await;
        create_shipping_profile_for_cart(db, tenant.id).await;

        let cart_service = rustok_cart::CartShippingRuntime::new(
            rustok_fulfillment::in_process_shipping_option_read_port(db.clone()),
        )
        .cart_service(db.clone());
        let shipping_option_id = create_shipping_option_for_cart(db, tenant.id).await;
        let cart = cart_service
            .create_cart(
                tenant.id,
                CreateCartInput {
                    customer_id: None,
                    email: Some("cart@example.com".to_string()),
                    region_id: None,
                    country_code: Some("DE".to_string()),
                    locale_code: Some("en".to_string()),
                    selected_shipping_option_id: Some(shipping_option_id),
                    currency_code: "EUR".to_string(),
                    metadata: json!({}),
                },
            )
            .await
            .expect("create cart");
        let cart = cart_service
            .add_line_item(
                tenant.id,
                cart.id,
                AddCartLineItemInput {
                    product_id: None,
                    variant_id: None,
                    shipping_profile_slug: Some("default".to_string()),
                    sku: Some("SKU-1".to_string()),
                    title: "Operator line".to_string(),
                    quantity: 1,
                    unit_price: rust_decimal::Decimal::new(1999, 2),
                    metadata: json!({}),
                },
            )
            .await
            .expect("add line item");
        (cart.id, cart.line_items[0].id)
    }

    #[tokio::test]
    async fn preview_cart_promotion_native_with_context_supports_shipping_scope() {
        let db = setup_test_db().await;
        let app = test_app_context(db.clone());
        let tenant = test_tenant();
        let auth = auth_with_permissions(vec![Permission::ORDERS_READ]);
        let (cart_id, _) = seed_cart_with_shipping(&db, &tenant).await;

        let preview = preview_cart_promotion_native_with_context(
            &app,
            &auth,
            &tenant,
            cart_id.to_string(),
            CommerceCartPromotionDraft {
                kind: CommerceCartPromotionKind::PercentageDiscount,
                scope: CommerceCartPromotionScope::Shipping,
                line_item_id: String::new(),
                source_id: "promo-shipping-native".to_string(),
                discount_percent: "50".to_string(),
                amount: String::new(),
                metadata_json: String::new(),
            },
        )
        .await
        .expect("preview shipping promotion");

        assert_eq!(preview.kind, CommerceCartPromotionKind::PercentageDiscount);
        assert_eq!(preview.scope, CommerceCartPromotionScope::Shipping);
        assert_eq!(preview.line_item_id, None);
        assert_eq!(preview.currency_code, "EUR");
        assert_eq!(preview.base_amount, "9.99");
        assert_eq!(preview.adjustment_amount, "4.99");
        assert_eq!(preview.adjusted_amount, "5");
    }

    #[tokio::test]
    async fn apply_cart_promotion_native_with_context_snapshots_shipping_adjustment() {
        let db = setup_test_db().await;
        let app = test_app_context(db.clone());
        let tenant = test_tenant();
        let auth = auth_with_permissions(vec![Permission::ORDERS_UPDATE]);
        let (cart_id, _) = seed_cart_with_shipping(&db, &tenant).await;

        let cart = apply_cart_promotion_native_with_context(
            &app,
            &auth,
            &tenant,
            cart_id.to_string(),
            CommerceCartPromotionDraft {
                kind: CommerceCartPromotionKind::FixedDiscount,
                scope: CommerceCartPromotionScope::Shipping,
                line_item_id: String::new(),
                source_id: "promo-shipping-native".to_string(),
                discount_percent: String::new(),
                amount: "4.99".to_string(),
                metadata_json: "{\"campaign\":\"native-operator\"}".to_string(),
            },
        )
        .await
        .expect("apply shipping promotion");

        assert_eq!(cart.shipping_total, "9.99");
        assert_eq!(cart.adjustment_total, "4.99");
        assert_eq!(cart.total_amount, "24.99");
        assert_eq!(cart.adjustments.len(), 1);
        let adjustment = &cart.adjustments[0];
        assert_eq!(adjustment.source_type, "promotion");
        assert_eq!(
            adjustment.source_id.as_deref(),
            Some("promo-shipping-native")
        );
        assert_eq!(adjustment.scope.as_deref(), Some("shipping"));
        assert_eq!(adjustment.amount, "4.99");
        assert_eq!(adjustment.currency_code, "EUR");
        assert!(
            adjustment
                .metadata
                .contains("\"campaign\":\"native-operator\"")
        );
        assert!(adjustment.metadata.contains("\"scope\":\"shipping\""));
    }

    #[tokio::test]
    async fn preview_cart_promotion_native_with_context_rejects_missing_line_item_target() {
        let db = setup_test_db().await;
        let app = test_app_context(db);
        let tenant = test_tenant();
        let auth = auth_with_permissions(vec![Permission::ORDERS_READ]);

        let error = preview_cart_promotion_native_with_context(
            &app,
            &auth,
            &tenant,
            uuid::Uuid::new_v4().to_string(),
            CommerceCartPromotionDraft {
                kind: CommerceCartPromotionKind::FixedDiscount,
                scope: CommerceCartPromotionScope::LineItem,
                line_item_id: String::new(),
                source_id: "promo-line-item".to_string(),
                discount_percent: String::new(),
                amount: "3.00".to_string(),
                metadata_json: String::new(),
            },
        )
        .await
        .expect_err("line item scope must require line_item_id");

        assert!(
            error
                .to_string()
                .contains("line_item_id is required for line_item scope"),
            "unexpected error: {error}"
        );
    }

    #[tokio::test]
    async fn apply_cart_promotion_native_with_context_enforces_orders_update_permission() {
        let db = setup_test_db().await;
        let app = test_app_context(db.clone());
        let tenant = test_tenant();
        let auth = auth_with_permissions(vec![Permission::ORDERS_READ]);
        let (cart_id, _) = seed_cart_with_shipping(&db, &tenant).await;

        let error = apply_cart_promotion_native_with_context(
            &app,
            &auth,
            &tenant,
            cart_id.to_string(),
            CommerceCartPromotionDraft {
                kind: CommerceCartPromotionKind::FixedDiscount,
                scope: CommerceCartPromotionScope::Shipping,
                line_item_id: String::new(),
                source_id: "promo-shipping-native".to_string(),
                discount_percent: String::new(),
                amount: "4.99".to_string(),
                metadata_json: String::new(),
            },
        )
        .await
        .expect_err("orders:update must be required");

        assert!(
            error
                .to_string()
                .contains("Permission denied: orders:update required"),
            "unexpected error: {error}"
        );
    }
}
