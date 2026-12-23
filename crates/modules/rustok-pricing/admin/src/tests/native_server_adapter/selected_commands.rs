use std::sync::{Arc, Mutex};

use rustok_api::{
    AuthContext, HostRuntimeContext, Permission, PortActor, PortContext, PortError, TenantContext,
};
use rustok_pricing_ports::{
    ActivePriceListOption, AdminPricingPrice, ApplyVariantDiscountRequest, PriceAdjustmentPreview,
    PricingReadPort, PricingWritePort, SetPriceListPercentageRuleRequest, SetPriceListScopeRequest,
    UpsertVariantPriceRequest,
};
use uuid::Uuid;

use super::support::*;
use crate::model::*;
use crate::transport::native_server_adapter::*;

#[derive(Debug, PartialEq)]
enum Command {
    Price(UpsertVariantPriceRequest),
    Discount(ApplyVariantDiscountRequest),
    Rule(SetPriceListPercentageRuleRequest),
    Scope(SetPriceListScopeRequest),
}

struct SelectedWriter {
    calls: Mutex<Vec<(PortContext, Command)>>,
}

impl SelectedWriter {
    fn refuse<T>(&self, context: PortContext, command: Command) -> Result<T, PortError> {
        self.calls.lock().unwrap().push((context, command));
        Err(PortError::validation(
            "selected.refusal",
            "private provider payload",
        ))
    }
}

#[async_trait::async_trait]
impl PricingWritePort for SelectedWriter {
    async fn upsert_variant_price(
        &self,
        context: PortContext,
        request: UpsertVariantPriceRequest,
    ) -> Result<AdminPricingPrice, PortError> {
        self.refuse(context, Command::Price(request))
    }
    async fn apply_variant_discount(
        &self,
        context: PortContext,
        request: ApplyVariantDiscountRequest,
    ) -> Result<PriceAdjustmentPreview, PortError> {
        self.refuse(context, Command::Discount(request))
    }
    async fn set_price_list_percentage_rule(
        &self,
        context: PortContext,
        request: SetPriceListPercentageRuleRequest,
    ) -> Result<ActivePriceListOption, PortError> {
        self.refuse(context, Command::Rule(request))
    }
    async fn set_price_list_scope(
        &self,
        context: PortContext,
        request: SetPriceListScopeRequest,
    ) -> Result<ActivePriceListOption, PortError> {
        self.refuse(context, Command::Scope(request))
    }
}

fn identity() -> (TenantContext, AuthContext) {
    let tenant = TenantContext {
        id: Uuid::new_v4(),
        name: "Pricing test".into(),
        slug: "pricing-test".into(),
        domain: None,
        settings: Default::default(),
        default_locale: "en".into(),
        is_active: true,
    };
    let auth = AuthContext {
        user_id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        tenant_id: tenant.id,
        permissions: vec![Permission::PRODUCTS_UPDATE, Permission::PRODUCTS_LIST],
        client_id: None,
        scopes: vec!["pricing-test".into()],
        grant_type: "session".into(),
    };
    (tenant, auth)
}

fn price_draft() -> PricingPriceDraft {
    PricingPriceDraft {
        currency_code: "usd".into(),
        amount: "10.00".into(),
        compare_at_amount: "20".into(),
        price_list_id: String::new(),
        channel_id: String::new(),
        channel_slug: String::new(),
        min_quantity: String::new(),
        max_quantity: String::new(),
    }
}

#[tokio::test]
async fn selected_writer_owns_every_command_without_local_database_or_product_runtime() {
    let (tenant, auth) = identity();
    let mut request = test_pricing_request(&auth, &tenant);
    request.channel_slug = Some("route-channel".into());
    let selected = Arc::new(SelectedWriter {
        calls: Mutex::new(Vec::new()),
    });
    let provider: Arc<dyn PricingWritePort> = selected.clone();
    let host = HostRuntimeContext::new(sea_orm::DatabaseConnection::default())
        .with_shared_value(Some(provider.clone()));
    let variant = Uuid::new_v4();
    let list = Uuid::new_v4();
    let channel = Uuid::new_v4();
    let mut draft = price_draft();
    draft.channel_id = channel.to_string();
    draft.channel_slug = "SHOP".into();
    let price = update_variant_price_native_with_context(
        &host,
        &auth,
        &tenant,
        &request,
        variant.to_string(),
        draft,
    )
    .await
    .unwrap_err();
    let discount = apply_variant_discount_native_with_context(
        &host,
        &auth,
        &tenant,
        &request,
        variant.to_string(),
        PricingDiscountDraft {
            currency_code: "USD".into(),
            discount_percent: "10".into(),
            price_list_id: list.to_string(),
            channel_id: String::new(),
            channel_slug: String::new(),
        },
    )
    .await
    .unwrap_err();
    let rule = update_price_list_rule_native_with_context(
        &host,
        &auth,
        &tenant,
        &request,
        list.to_string(),
        PricingPriceListRuleDraft {
            adjustment_percent: "15".into(),
        },
    )
    .await
    .unwrap_err();
    let scope = update_price_list_scope_native_with_context(
        &host,
        &auth,
        &tenant,
        &request,
        list.to_string(),
        PricingPriceListScopeDraft {
            channel_id: channel.to_string(),
            channel_slug: "SHOP".into(),
        },
    )
    .await
    .unwrap_err();
    for error in [price, discount, rule, scope] {
        assert!(error.to_string().contains("PRICING_REQUEST_INVALID"));
        assert!(!error.to_string().contains("private provider"));
    }
    {
        let calls = selected.calls.lock().unwrap();
        assert_eq!(calls.len(), 4);
        let keys = calls
            .iter()
            .map(|(context, _)| context.idempotency_key.clone().unwrap())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(keys.len(), 4);
        for (context, _) in calls.iter() {
            assert_eq!(context.tenant_id, tenant.id.to_string());
            assert_eq!(context.actor, PortActor::user(auth.user_id.to_string()));
            assert_eq!(context.correlation_id, request.correlation_id);
            assert!(context.require_write_semantics().is_ok());
            assert!(
                context
                    .claims
                    .contains(&Permission::PRODUCTS_UPDATE.to_string())
            );
        }
        assert_eq!(calls[0].0.channel.as_deref(), Some("shop"));
        assert_eq!(calls[1].0.channel, None);
        assert_eq!(calls[2].0.channel, None);
        assert_eq!(calls[3].0.channel.as_deref(), Some("shop"));
        assert!(
            matches!(&calls[0].1, Command::Price(r) if r.variant_id == variant && r.channel_id == Some(channel) && r.currency_code == "USD")
        );
        assert!(
            matches!(&calls[1].1, Command::Discount(r) if r.variant_id == variant && r.price_list_id == Some(list))
        );
        assert!(
            matches!(&calls[2].1, Command::Rule(r) if r.price_list_id == list && r.adjustment_percent == Some(rust_decimal::Decimal::from(15)))
        );
        assert!(
            matches!(&calls[3].1, Command::Scope(r) if r.price_list_id == list && r.channel_id == Some(channel))
        );
    }
    // A bare unselected provider must not revive an explicitly absent optional binding.
    let absent = host
        .clone()
        .with_shared_value(provider)
        .with_shared_value(None::<Arc<dyn PricingWritePort>>);
    let error = update_variant_price_native_with_context(
        &absent,
        &auth,
        &tenant,
        &request,
        variant.to_string(),
        price_draft(),
    )
    .await
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Selected Pricing write capability is unavailable")
    );
    let mut foreign = request.clone();
    foreign.tenant_id = Uuid::new_v4();
    let error = update_variant_price_native_with_context(
        &host,
        &auth,
        &tenant,
        &foreign,
        variant.to_string(),
        price_draft(),
    )
    .await
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Pricing request context is unavailable")
    );
    assert_eq!(selected.calls.lock().unwrap().len(), 4);
}

#[tokio::test]
async fn native_admin_product_listing_uses_selected_pricing_and_refuses_absence() {
    let db = rustok_test_utils::db::setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let (tenant, auth) = identity();
    seed_tenant_context(&db, tenant.id).await;
    let catalog = test_catalog(db.clone());
    let (product, _) = create_test_product(&catalog, tenant.id, auth.user_id).await;
    let host = test_app_context(db);
    let request = test_pricing_request(&auth, &tenant);
    let list = list_admin_products_native_with_context(
        &host,
        &auth,
        &tenant,
        &request,
        "en".into(),
        None,
        None,
    )
    .await
    .unwrap();
    assert!(list.items.iter().any(|item| item.id == product.to_string()));
    let absent = host.with_shared_value(None::<Arc<dyn PricingReadPort>>);
    assert!(
        list_admin_products_native_with_context(
            &absent,
            &auth,
            &tenant,
            &request,
            "en".into(),
            None,
            None
        )
        .await
        .unwrap_err()
        .to_string()
        .contains("Selected Pricing read capability is unavailable")
    );
}
