use super::*;

struct SubstitutedPaymentRead {
    native: Arc<dyn rustok_payment_ports::CheckoutPaymentExecutionPort>,
    reads: Arc<std::sync::atomic::AtomicUsize>,
}

#[async_trait::async_trait]
impl rustok_payment_ports::CheckoutPaymentExecutionPort for SubstitutedPaymentRead {
    async fn prepare_checkout_collection(
        &self,
        _: rustok_api::PortContext,
        _: rustok_payment_ports::PrepareCheckoutPaymentCollectionRequest,
    ) -> Result<rustok_payment_ports::PaymentCollectionResponse, rustok_api::PortError> {
        panic!("completed checkout must not prepare another Payment")
    }
    async fn authorize_checkout_collection(
        &self,
        _: rustok_api::PortContext,
        _: rustok_payment_ports::AuthorizeCheckoutPaymentCollectionRequest,
    ) -> Result<rustok_payment_ports::PaymentCollectionResponse, rustok_api::PortError> {
        panic!("completed checkout must not authorize again")
    }
    async fn capture_checkout_collection(
        &self,
        _: rustok_api::PortContext,
        _: rustok_payment_ports::CaptureCheckoutPaymentCollectionRequest,
    ) -> Result<rustok_payment_ports::PaymentCollectionResponse, rustok_api::PortError> {
        panic!("completed checkout must not capture again")
    }
    async fn read_checkout_collection(
        &self,
        context: rustok_api::PortContext,
        request: rustok_payment_ports::ReadCheckoutPaymentCollectionRequest,
    ) -> Result<rustok_payment_ports::PaymentCollectionResponse, rustok_api::PortError> {
        self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            context.causation_id.as_deref(),
            Some(request.identity.checkout_operation_id.to_string().as_str())
        );
        let mut response = self
            .native
            .read_checkout_collection(context, request)
            .await?;
        response.id = Uuid::new_v4();
        Ok(response)
    }
}

struct SubstitutedPaymentAuthorization {
    native: Arc<dyn rustok_payment_ports::CheckoutPaymentExecutionPort>,
}

#[async_trait::async_trait]
impl rustok_payment_ports::CheckoutPaymentExecutionPort for SubstitutedPaymentAuthorization {
    async fn prepare_checkout_collection(
        &self,
        context: rustok_api::PortContext,
        request: rustok_payment_ports::PrepareCheckoutPaymentCollectionRequest,
    ) -> Result<rustok_payment_ports::PaymentCollectionResponse, rustok_api::PortError> {
        self.native
            .prepare_checkout_collection(context, request)
            .await
    }

    async fn authorize_checkout_collection(
        &self,
        context: rustok_api::PortContext,
        request: rustok_payment_ports::AuthorizeCheckoutPaymentCollectionRequest,
    ) -> Result<rustok_payment_ports::PaymentCollectionResponse, rustok_api::PortError> {
        let mut authorized = self
            .native
            .authorize_checkout_collection(context, request)
            .await?;
        // The real authorization has committed. A foreign cart in the selected
        // response cannot prove the checkout association or grant capture.
        authorized.cart_id = Some(Uuid::new_v4());
        Ok(authorized)
    }

    async fn capture_checkout_collection(
        &self,
        _: rustok_api::PortContext,
        _: rustok_payment_ports::CaptureCheckoutPaymentCollectionRequest,
    ) -> Result<rustok_payment_ports::PaymentCollectionResponse, rustok_api::PortError> {
        panic!("unverified authorization must not grant capture")
    }

    async fn read_checkout_collection(
        &self,
        context: rustok_api::PortContext,
        request: rustok_payment_ports::ReadCheckoutPaymentCollectionRequest,
    ) -> Result<rustok_payment_ports::PaymentCollectionResponse, rustok_api::PortError> {
        self.native.read_checkout_collection(context, request).await
    }
}

#[tokio::test]
async fn substituted_authorization_cannot_bind_or_capture_payment() {
    let (db, carts, checkout, fulfillment) = setup().await;
    let tenant = Uuid::new_v4();
    seed_tenant_context(&db, tenant).await;
    let region = RegionService::new(db.clone())
        .create_region(
            tenant,
            CreateRegionInput {
                translations: vec![RegionTranslationInput {
                    locale: "en".into(),
                    name: "Europe".into(),
                }],
                currency_code: "usd".into(),
                tax_provider_id: None,
                tax_rate: Decimal::ZERO,
                tax_included: true,
                country_tax_policies: None,
                countries: vec!["de".into()],
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap();
    let shipping = fulfillment
        .create_shipping_option(
            tenant,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".into(),
                    name: "Standard".into(),
                }],
                currency_code: "usd".into(),
                amount: Decimal::ONE,
                provider_id: None,
                allowed_shipping_profile_slugs: None,
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap();
    let cart = carts
        .create_cart(
            tenant,
            CreateCartInput {
                customer_id: Some(Uuid::new_v4()),
                email: Some("buyer@example.com".into()),
                region_id: Some(region.id),
                country_code: Some("de".into()),
                locale_code: Some("de".into()),
                selected_shipping_option_id: Some(shipping.id),
                currency_code: "usd".into(),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap();
    let cart = carts
        .add_line_item(
            tenant,
            cart.id,
            AddCartLineItemInput {
                product_id: None,
                variant_id: None,
                fulfillment_requirement: CartLineFulfillmentRequirement::Physical,
                shipping_profile_slug: None,
                sku: Some("UNVERIFIED-AUTH".into()),
                title: "Checkout product".into(),
                quantity: 1,
                unit_price: Decimal::new(25, 0),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap();
    let checkout =
        checkout.with_payment_execution_port(Arc::new(SubstitutedPaymentAuthorization {
            native: rustok_payment::in_process_checkout_payment_execution_port(
                db.clone(),
                rustok_commerce::checkout_execution_admission_port(db.clone()),
            ),
        }));
    assert!(
        checkout
            .complete_checkout(
                tenant,
                Uuid::new_v4(),
                CompleteCheckoutInput {
                    cart_id: cart.id,
                    shipping_option_id: None,
                    shipping_selections: None,
                    region_id: None,
                    country_code: None,
                    locale: None,
                    create_fulfillment: true,
                    metadata: serde_json::json!({}),
                }
            )
            .await
            .is_err()
    );
    let journal =
        rustok_commerce::CheckoutOperationJournal::new(db.clone(), support::outbox_event_bus(&db));
    let operation = journal
        .find_latest_by_cart(tenant, cart.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(operation.stage, "payment_ready");
    assert_eq!(operation.status, "reconciliation_required");
    assert_eq!(operation.payment_collection_id, None);
    assert_eq!(
        operation.last_error_code.as_deref(),
        Some(rustok_payment_ports::CHECKOUT_PAYMENT_MANUAL_RECONCILIATION_CODE)
    );
    let payment = PaymentService::new(db)
        .find_latest_collection_by_cart(tenant, cart.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(payment.status, "authorized");
    assert_eq!(payment.captured_amount, Decimal::ZERO);
}

#[tokio::test]
async fn repeated_complete_checkout_recovers_existing_result() {
    let (db, cart_service, checkout, fulfillment) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    let region = RegionService::new(db.clone())
        .create_region(
            tenant_id,
            CreateRegionInput {
                translations: vec![RegionTranslationInput {
                    locale: "en".to_string(),
                    name: "Europe".to_string(),
                }],
                currency_code: "usd".to_string(),
                tax_provider_id: None,
                tax_rate: Decimal::from_str("20.00").expect("valid decimal"),
                tax_included: true,
                country_tax_policies: None,
                countries: vec!["de".to_string()],
                metadata: serde_json::json!({ "source": "checkout-retry-test" }),
            },
        )
        .await
        .unwrap();
    let shipping_option = fulfillment
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "Standard".to_string(),
                }],
                currency_code: "usd".to_string(),
                amount: Decimal::from_str("9.99").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: None,
                metadata: serde_json::json!({ "source": "checkout-retry-test" }),
            },
        )
        .await
        .unwrap();

    let cart = cart_service
        .create_cart(
            tenant_id,
            CreateCartInput {
                customer_id: Some(Uuid::new_v4()),
                email: Some("buyer@example.com".to_string()),
                region_id: Some(region.id),
                country_code: Some("de".to_string()),
                locale_code: Some("de".to_string()),
                selected_shipping_option_id: Some(shipping_option.id),
                currency_code: "usd".to_string(),
                metadata: serde_json::json!({ "source": "checkout-retry-test" }),
            },
        )
        .await
        .unwrap();
    let cart = cart_service
        .add_line_item(
            tenant_id,
            cart.id,
            AddCartLineItemInput {
                product_id: None,
                variant_id: None,
                fulfillment_requirement: CartLineFulfillmentRequirement::Physical,
                shipping_profile_slug: None,
                sku: Some("CHK-RETRY-1".to_string()),
                title: "Checkout Retry Product".to_string(),
                quantity: 1,
                unit_price: Decimal::from_str("25.00").expect("valid decimal"),
                metadata: serde_json::json!({ "slot": 1 }),
            },
        )
        .await
        .unwrap();

    let first = checkout
        .complete_checkout(
            tenant_id,
            actor_id,
            CompleteCheckoutInput {
                cart_id: cart.id,
                shipping_option_id: None,
                shipping_selections: None,
                region_id: None,
                country_code: None,
                locale: None,
                create_fulfillment: true,
                metadata: serde_json::json!({ "flow": "checkout-retry-test" }),
            },
        )
        .await
        .unwrap();

    let second = checkout
        .complete_checkout(
            tenant_id,
            actor_id,
            CompleteCheckoutInput {
                cart_id: cart.id,
                shipping_option_id: None,
                shipping_selections: None,
                region_id: None,
                country_code: None,
                locale: None,
                create_fulfillment: true,
                metadata: serde_json::json!({ "flow": "checkout-retry-test" }),
            },
        )
        .await
        .unwrap();

    assert_eq!(first.cart.id, second.cart.id);
    assert_eq!(first.order.id, second.order.id);
    assert_eq!(first.payment_collection.id, second.payment_collection.id);
    assert_eq!(
        first.fulfillment.as_ref().map(|value| value.id),
        second.fulfillment.as_ref().map(|value| value.id)
    );
    // A completed canonical checkout has one durable Payment association.
    // A generic checkpoint cannot silently repoint it, even within the same tenant.
    let journal =
        rustok_commerce::CheckoutOperationJournal::new(db.clone(), support::outbox_event_bus(&db));
    let saved = journal
        .find_latest_by_cart(tenant_id, cart.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        saved.payment_collection_id,
        Some(first.payment_collection.id)
    );
    let unrelated_cart = cart_service
        .create_cart(
            tenant_id,
            CreateCartInput {
                customer_id: None,
                email: None,
                region_id: None,
                country_code: None,
                locale_code: None,
                selected_shipping_option_id: None,
                currency_code: "USD".into(),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap();
    let unrelated = PaymentService::new(db.clone())
        .create_collection(
            tenant_id,
            rustok_payment::dto::CreatePaymentCollectionInput {
                cart_id: Some(unrelated_cart.id),
                order_id: None,
                customer_id: None,
                currency_code: "USD".into(),
                amount: first.payment_collection.amount,
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap();
    let rebind = journal
        .checkpoint(rustok_commerce::CheckoutOperationCheckpoint {
            tenant_id,
            operation_id: saved.id,
            lease_owner: "rebind-attempt".into(),
            expected_stage: rustok_commerce::CheckoutOperationStage::PaymentAuthorized,
            next_stage: rustok_commerce::CheckoutOperationStage::PaymentCaptured,
            snapshot_hash: None,
            order_id: Some(first.order.id),
            payment_collection_id: Some(unrelated.id),
            lease_seconds: 30,
        })
        .await
        .unwrap_err();
    assert!(
        rebind
            .to_string()
            .contains("already bound to payment collection")
    );
    assert_eq!(
        journal
            .get(tenant_id, saved.id)
            .await
            .unwrap()
            .payment_collection_id,
        Some(first.payment_collection.id)
    );
    let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let checkout = checkout.with_payment_execution_port(Arc::new(SubstitutedPaymentRead {
        native: rustok_payment::in_process_checkout_payment_execution_port(
            db.clone(),
            rustok_commerce::checkout_execution_admission_port(db.clone()),
        ),
        reads: reads.clone(),
    }));
    let rejected = checkout
        .complete_checkout(
            tenant_id,
            actor_id,
            CompleteCheckoutInput {
                cart_id: cart.id,
                shipping_option_id: None,
                shipping_selections: None,
                region_id: None,
                country_code: None,
                locale: None,
                create_fulfillment: true,
                metadata: serde_json::json!({ "flow": "checkout-retry-test" }),
            },
        )
        .await;
    assert!(
        rejected.is_err(),
        "selected owner substituted a captured collection ID"
    );
    assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(
        PaymentService::new(db.clone())
            .get_collection(tenant_id, first.payment_collection.id)
            .await
            .unwrap()
            .status,
        "captured"
    );
}

#[tokio::test]
async fn completed_checkout_refuses_inconsistent_cart_without_repeating_paid_effects() {
    let (db, cart_service, checkout, fulfillment) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    let region = RegionService::new(db.clone())
        .create_region(
            tenant_id,
            CreateRegionInput {
                translations: vec![RegionTranslationInput {
                    locale: "en".to_string(),
                    name: "Europe".to_string(),
                }],
                currency_code: "usd".to_string(),
                tax_provider_id: None,
                tax_rate: Decimal::from_str("20.00").expect("valid decimal"),
                tax_included: true,
                country_tax_policies: None,
                countries: vec!["de".to_string()],
                metadata: serde_json::json!({ "source": "checkout-recovery-test" }),
            },
        )
        .await
        .unwrap();
    let shipping_option = fulfillment
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "Standard".to_string(),
                }],
                currency_code: "usd".to_string(),
                amount: Decimal::from_str("9.99").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: None,
                metadata: serde_json::json!({ "source": "checkout-recovery-test" }),
            },
        )
        .await
        .unwrap();

    let cart = cart_service
        .create_cart(
            tenant_id,
            CreateCartInput {
                customer_id: Some(Uuid::new_v4()),
                email: Some("buyer@example.com".to_string()),
                region_id: Some(region.id),
                country_code: Some("de".to_string()),
                locale_code: Some("de".to_string()),
                selected_shipping_option_id: Some(shipping_option.id),
                currency_code: "usd".to_string(),
                metadata: serde_json::json!({ "source": "checkout-recovery-test" }),
            },
        )
        .await
        .unwrap();
    let cart = cart_service
        .add_line_item(
            tenant_id,
            cart.id,
            AddCartLineItemInput {
                product_id: None,
                variant_id: None,
                fulfillment_requirement: CartLineFulfillmentRequirement::Physical,
                shipping_profile_slug: None,
                sku: Some("CHK-RECOVER-1".to_string()),
                title: "Checkout Recovery Product".to_string(),
                quantity: 1,
                unit_price: Decimal::from_str("25.00").expect("valid decimal"),
                metadata: serde_json::json!({ "slot": 1 }),
            },
        )
        .await
        .unwrap();

    let first = checkout
        .complete_checkout(
            tenant_id,
            actor_id,
            CompleteCheckoutInput {
                cart_id: cart.id,
                shipping_option_id: None,
                shipping_selections: None,
                region_id: None,
                country_code: None,
                locale: None,
                create_fulfillment: true,
                metadata: serde_json::json!({ "flow": "checkout-recovery-test" }),
            },
        )
        .await
        .unwrap();

    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "UPDATE carts SET status = ?, completed_at = NULL WHERE id = ? AND tenant_id = ?",
        vec!["checking_out".into(), cart.id.into(), tenant_id.into()],
    ))
    .await
    .unwrap();

    let recovered = checkout
        .complete_checkout(
            tenant_id,
            actor_id,
            CompleteCheckoutInput {
                cart_id: cart.id,
                shipping_option_id: None,
                shipping_selections: None,
                region_id: None,
                country_code: None,
                locale: None,
                create_fulfillment: true,
                metadata: serde_json::json!({ "flow": "checkout-recovery-test" }),
            },
        )
        .await
        .expect_err("a completed checkout receipt must not fabricate Cart completion");

    assert!(matches!(
        recovered,
        rustok_commerce::RecoveringStagedCheckoutError::Staged(
            rustok_commerce::StagedCheckoutError::Pipeline(
                rustok_commerce::CheckoutStagePipelineError::Finalization(_)
            )
        )
    ));
    let cart_after = cart_service.get_cart(tenant_id, cart.id).await.unwrap();
    assert_eq!(cart_after.status, "checking_out");
    assert_eq!(order_count(&db, tenant_id).await, 1);
    let existing = PaymentService::new(db.clone())
        .find_latest_collection_by_cart(tenant_id, cart.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(existing.id, first.payment_collection.id);
    assert_eq!(existing.status, "captured");
}

#[tokio::test]
async fn complete_checkout_rejects_reentry_for_checking_out_cart_without_artifacts() {
    let (db, cart_service, checkout, fulfillment) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    let region = RegionService::new(db.clone())
        .create_region(
            tenant_id,
            CreateRegionInput {
                translations: vec![RegionTranslationInput {
                    locale: "en".to_string(),
                    name: "Europe".to_string(),
                }],
                currency_code: "usd".to_string(),
                tax_provider_id: None,
                tax_rate: Decimal::from_str("20.00").expect("valid decimal"),
                tax_included: true,
                country_tax_policies: None,
                countries: vec!["de".to_string()],
                metadata: serde_json::json!({ "source": "checkout-reentry-guard-test" }),
            },
        )
        .await
        .unwrap();
    let shipping_option = fulfillment
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "Standard".to_string(),
                }],
                currency_code: "usd".to_string(),
                amount: Decimal::from_str("9.99").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: None,
                metadata: serde_json::json!({ "source": "checkout-reentry-guard-test" }),
            },
        )
        .await
        .unwrap();

    let cart = cart_service
        .create_cart(
            tenant_id,
            CreateCartInput {
                customer_id: Some(Uuid::new_v4()),
                email: Some("buyer@example.com".to_string()),
                region_id: Some(region.id),
                country_code: Some("de".to_string()),
                locale_code: Some("de".to_string()),
                selected_shipping_option_id: Some(shipping_option.id),
                currency_code: "usd".to_string(),
                metadata: serde_json::json!({ "source": "checkout-reentry-guard-test" }),
            },
        )
        .await
        .unwrap();
    let cart = cart_service
        .add_line_item(
            tenant_id,
            cart.id,
            AddCartLineItemInput {
                product_id: None,
                variant_id: None,
                fulfillment_requirement: CartLineFulfillmentRequirement::Physical,
                shipping_profile_slug: None,
                sku: Some("CHK-REENTRY-1".to_string()),
                title: "Checkout Reentry Guard Product".to_string(),
                quantity: 1,
                unit_price: Decimal::from_str("25.00").expect("valid decimal"),
                metadata: serde_json::json!({ "slot": 1 }),
            },
        )
        .await
        .unwrap();

    let checking_out = cart_service
        .begin_checkout(tenant_id, cart.id)
        .await
        .unwrap();
    assert_eq!(checking_out.status, "checking_out");

    let error = checkout
        .complete_checkout(
            tenant_id,
            actor_id,
            CompleteCheckoutInput {
                cart_id: cart.id,
                shipping_option_id: None,
                shipping_selections: None,
                region_id: None,
                country_code: None,
                locale: None,
                create_fulfillment: true,
                metadata: serde_json::json!({ "flow": "checkout-reentry-guard-test" }),
            },
        )
        .await
        .expect_err("re-entry from checking_out without artifacts must fail");

    match checkout_error(error) {
        CheckoutError::BoundaryFailure {
            stage: "prepare_atomic_cart_checkout",
            kind: rustok_api::PortErrorKind::Conflict,
            code,
            retryable: false,
            ..
        } => {
            assert_eq!(code, "cart.invalid_transition");
        }
        other => panic!("expected checkout-in-progress guard, got {other:?}"),
    }

    let cart_after = cart_service.get_cart(tenant_id, cart.id).await.unwrap();
    assert_eq!(cart_after.status, "checking_out");
    assert!(cart_after.completed_at.is_none());
}

fn assert_shipping_option_rejected(error: rustok_commerce::RecoveringStagedCheckoutError) {
    match checkout_error(error) {
        CheckoutError::BoundaryFailure {
            stage,
            kind,
            code,
            retryable,
            ..
        } => {
            assert_eq!(stage, "prepare_atomic_cart_checkout");
            assert_eq!(kind, rustok_api::PortErrorKind::NotFound);
            assert_eq!(code, "fulfillment.shipping_option_not_found");
            assert!(!retryable);
        }
        other => panic!("expected typed shipping option rejection, got {other:?}"),
    }
}

async fn order_count(db: &DatabaseConnection, tenant_id: Uuid) -> u64 {
    use rustok_order::entities::order;
    use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};

    order::Entity::find()
        .filter(order::Column::TenantId.eq(tenant_id))
        .count(db)
        .await
        .unwrap()
}

#[tokio::test]
async fn unknown_shipping_option_leaves_cart_active_and_unchanged() {
    let (db, cart_service, checkout, _) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    let region = RegionService::new(db.clone())
        .create_region(
            tenant_id,
            CreateRegionInput {
                translations: vec![RegionTranslationInput {
                    locale: "en".to_string(),
                    name: "Europe".to_string(),
                }],
                currency_code: "usd".to_string(),
                tax_provider_id: None,
                tax_rate: Decimal::from_str("20.00").expect("valid decimal"),
                tax_included: true,
                country_tax_policies: None,
                countries: vec!["de".to_string()],
                metadata: serde_json::json!({ "source": "checkout-lock-release-test" }),
            },
        )
        .await
        .unwrap();

    let cart = cart_service
        .create_cart(
            tenant_id,
            CreateCartInput {
                customer_id: Some(Uuid::new_v4()),
                email: Some("buyer@example.com".to_string()),
                region_id: Some(region.id),
                country_code: Some("de".to_string()),
                locale_code: Some("de".to_string()),
                selected_shipping_option_id: None,
                currency_code: "usd".to_string(),
                metadata: serde_json::json!({ "source": "checkout-lock-release-test" }),
            },
        )
        .await
        .unwrap();
    let cart = cart_service
        .add_line_item(
            tenant_id,
            cart.id,
            AddCartLineItemInput {
                product_id: None,
                variant_id: None,
                fulfillment_requirement: CartLineFulfillmentRequirement::Physical,
                shipping_profile_slug: None,
                sku: Some("CHK-LOCK-1".to_string()),
                title: "Checkout Lock Product".to_string(),
                quantity: 1,
                unit_price: Decimal::from_str("25.00").expect("valid decimal"),
                metadata: serde_json::json!({ "slot": 1 }),
            },
        )
        .await
        .unwrap();

    let error = checkout
        .complete_checkout(
            tenant_id,
            actor_id,
            CompleteCheckoutInput {
                cart_id: cart.id,
                shipping_option_id: Some(Uuid::new_v4()),
                shipping_selections: None,
                region_id: None,
                country_code: None,
                locale: None,
                create_fulfillment: true,
                metadata: serde_json::json!({ "flow": "checkout-lock-release-test" }),
            },
        )
        .await
        .expect_err("invalid shipping option must fail checkout");

    assert_shipping_option_rejected(error);

    let cart_after = cart_service.get_cart(tenant_id, cart.id).await.unwrap();
    assert_eq!(cart_after.status, "active");
    assert!(cart_after.completed_at.is_none());
    assert_eq!(cart_after.updated_at, cart.updated_at);
    assert_eq!(
        cart_after.selected_shipping_option_id,
        cart.selected_shipping_option_id
    );
    assert_eq!(cart_after.total_amount, cart.total_amount);
}

#[tokio::test]
async fn checkout_preflight_failure_does_not_create_payment_or_order_artifacts() {
    let (db, cart_service, checkout, _) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    let region = RegionService::new(db.clone())
        .create_region(
            tenant_id,
            CreateRegionInput {
                translations: vec![RegionTranslationInput {
                    locale: "en".to_string(),
                    name: "Europe".to_string(),
                }],
                currency_code: "usd".to_string(),
                tax_provider_id: None,
                tax_rate: Decimal::from_str("20.00").expect("valid decimal"),
                tax_included: true,
                country_tax_policies: None,
                countries: vec!["de".to_string()],
                metadata: serde_json::json!({ "source": "checkout-compensation-test" }),
            },
        )
        .await
        .unwrap();

    let cart = cart_service
        .create_cart(
            tenant_id,
            CreateCartInput {
                customer_id: Some(Uuid::new_v4()),
                email: Some("buyer@example.com".to_string()),
                region_id: Some(region.id),
                country_code: Some("de".to_string()),
                locale_code: Some("de".to_string()),
                selected_shipping_option_id: None,
                currency_code: "usd".to_string(),
                metadata: serde_json::json!({ "source": "checkout-compensation-test" }),
            },
        )
        .await
        .unwrap();
    let cart = cart_service
        .add_line_item(
            tenant_id,
            cart.id,
            AddCartLineItemInput {
                product_id: None,
                variant_id: None,
                fulfillment_requirement: CartLineFulfillmentRequirement::Physical,
                shipping_profile_slug: None,
                sku: Some("CHK-COMP-1".to_string()),
                title: "Checkout Compensation Product".to_string(),
                quantity: 1,
                unit_price: Decimal::from_str("25.00").expect("valid decimal"),
                metadata: serde_json::json!({ "slot": 1 }),
            },
        )
        .await
        .unwrap();

    let error = checkout
        .complete_checkout(
            tenant_id,
            actor_id,
            CompleteCheckoutInput {
                cart_id: cart.id,
                shipping_option_id: Some(Uuid::new_v4()),
                shipping_selections: None,
                region_id: None,
                country_code: None,
                locale: None,
                create_fulfillment: true,
                metadata: serde_json::json!({ "flow": "checkout-compensation-test" }),
            },
        )
        .await
        .expect_err("invalid shipping option must be rejected before checkout acquires the cart");

    assert_shipping_option_rejected(error);

    let payment_collection = PaymentService::new(db.clone())
        .find_latest_collection_by_cart(tenant_id, cart.id)
        .await
        .unwrap();
    assert!(
        payment_collection.is_none(),
        "preflight checkout failure should not create payment artifacts"
    );
    assert_eq!(order_count(&db, tenant_id).await, 0);
}

#[tokio::test]
async fn retry_after_preflight_failure_creates_checkout_artifacts() {
    let (db, cart_service, checkout, fulfillment) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    let region = RegionService::new(db.clone())
        .create_region(
            tenant_id,
            CreateRegionInput {
                translations: vec![RegionTranslationInput {
                    locale: "en".to_string(),
                    name: "Europe".to_string(),
                }],
                currency_code: "usd".to_string(),
                tax_provider_id: None,
                tax_rate: Decimal::from_str("20.00").expect("valid decimal"),
                tax_included: true,
                country_tax_policies: None,
                countries: vec!["de".to_string()],
                metadata: serde_json::json!({ "source": "checkout-retry-after-failure-test" }),
            },
        )
        .await
        .unwrap();
    let shipping_option = fulfillment
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "Standard".to_string(),
                }],
                currency_code: "usd".to_string(),
                amount: Decimal::from_str("9.99").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: None,
                metadata: serde_json::json!({ "source": "checkout-retry-after-failure-test" }),
            },
        )
        .await
        .unwrap();

    let cart = cart_service
        .create_cart(
            tenant_id,
            CreateCartInput {
                customer_id: Some(Uuid::new_v4()),
                email: Some("buyer@example.com".to_string()),
                region_id: Some(region.id),
                country_code: Some("de".to_string()),
                locale_code: Some("de".to_string()),
                selected_shipping_option_id: None,
                currency_code: "usd".to_string(),
                metadata: serde_json::json!({ "source": "checkout-retry-after-failure-test" }),
            },
        )
        .await
        .unwrap();
    let cart = cart_service
        .add_line_item(
            tenant_id,
            cart.id,
            AddCartLineItemInput {
                product_id: None,
                variant_id: None,
                fulfillment_requirement: CartLineFulfillmentRequirement::Physical,
                shipping_profile_slug: None,
                sku: Some("CHK-RETRY-AFTER-FAIL-1".to_string()),
                title: "Checkout Retry After Failure Product".to_string(),
                quantity: 1,
                unit_price: Decimal::from_str("25.00").expect("valid decimal"),
                metadata: serde_json::json!({ "slot": 1 }),
            },
        )
        .await
        .unwrap();

    let first_error = checkout
        .complete_checkout(
            tenant_id,
            actor_id,
            CompleteCheckoutInput {
                cart_id: cart.id,
                shipping_option_id: Some(Uuid::new_v4()),
                shipping_selections: None,
                region_id: None,
                country_code: None,
                locale: None,
                create_fulfillment: true,
                metadata: serde_json::json!({ "flow": "checkout-retry-after-failure-test" }),
            },
        )
        .await
        .expect_err("first checkout must fail on invalid shipping option");

    assert_shipping_option_rejected(first_error);

    let failed_collection = PaymentService::new(db.clone())
        .find_latest_collection_by_cart(tenant_id, cart.id)
        .await
        .unwrap();
    assert!(
        failed_collection.is_none(),
        "preflight checkout failure should not create payment artifacts"
    );

    assert_eq!(order_count(&db, tenant_id).await, 0);

    let retried = checkout
        .complete_checkout(
            tenant_id,
            actor_id,
            CompleteCheckoutInput {
                cart_id: cart.id,
                shipping_option_id: Some(shipping_option.id),
                shipping_selections: None,
                region_id: None,
                country_code: None,
                locale: None,
                create_fulfillment: true,
                metadata: serde_json::json!({ "flow": "checkout-retry-after-failure-test" }),
            },
        )
        .await
        .unwrap();

    assert_eq!(retried.cart.id, cart.id);
    assert_eq!(retried.cart.status, "completed");
    assert_eq!(order_count(&db, tenant_id).await, 1);
    assert_eq!(retried.order.status, "paid");
    assert_eq!(retried.payment_collection.status, "captured");
}

struct SubstitutedFence {
    inner: rustok_commerce::CheckoutPaymentAdmissionFence,
}

#[async_trait::async_trait]
impl rustok_payment_ports::CheckoutPaymentAdmissionFencePort<sea_orm::DatabaseTransaction>
    for SubstitutedFence
{
    async fn stamp_admission(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        context: rustok_api::PortContext,
        request: rustok_payment_ports::StampCheckoutPaymentAdmissionRequest,
    ) -> Result<rustok_payment_ports::StampedCheckoutPaymentAdmission, rustok_api::PortError> {
        let mut response = self.inner.stamp_admission(txn, context, request).await?;
        response.request.cart_id = Uuid::new_v4();
        Ok(response)
    }
}

#[tokio::test]
async fn checkout_operation_admission_uses_the_selected_cart_owner() {
    use rustok_api::{PortActor, PortContext, PortErrorKind};
    use rustok_cart_ports::{CART_CHECKOUT_IDENTITY_READ_CLAIM, ReadCartCheckoutIdentityRequest};
    use rustok_commerce::services::{
        BeginCheckoutOperation, CheckoutOperationError, CheckoutOperationJournal,
    };

    let (db, cart_service, _, _) = setup().await;
    let tenant_id = Uuid::new_v4();
    let cart = cart_service
        .create_cart(
            tenant_id,
            CreateCartInput {
                customer_id: None,
                email: None,
                region_id: None,
                country_code: None,
                locale_code: None,
                selected_shipping_option_id: None,
                currency_code: "usd".to_string(),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .expect("embedded cart");
    let input = BeginCheckoutOperation {
        tenant_id,
        cart_id: cart.id,
        idempotency_key: "cart-owner-admission".to_string(),
        request_hash: "0123456789abcdef".to_string(),
        snapshot_hash: None,
    };
    let port = rustok_cart::in_process_cart_checkout_identity_read_port(db.clone());
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("checkout-admission-test"),
        "en",
        "cart-identity-test",
    )
    .with_deadline(std::time::Duration::from_secs(2));
    let request = ReadCartCheckoutIdentityRequest { cart_id: cart.id };
    let missing_claim = port
        .read_cart_checkout_identity(context.clone(), request)
        .await
        .unwrap_err();
    assert_eq!(missing_claim.kind, PortErrorKind::Forbidden);

    let mut buyer = context
        .clone()
        .with_claim(CART_CHECKOUT_IDENTITY_READ_CLAIM);
    buyer.actor = PortActor::user(Uuid::new_v4().to_string());
    let buyer_error = port
        .read_cart_checkout_identity(buyer, request)
        .await
        .unwrap_err();
    assert_eq!(buyer_error.kind, PortErrorKind::Forbidden);

    let mut foreign_tenant = context.with_claim(CART_CHECKOUT_IDENTITY_READ_CLAIM);
    foreign_tenant.tenant_id = Uuid::new_v4().to_string();
    let foreign_error = port
        .read_cart_checkout_identity(foreign_tenant, request)
        .await
        .unwrap_err();
    assert_eq!(foreign_error.kind, PortErrorKind::NotFound);

    let journal = CheckoutOperationJournal::new(db.clone(), support::outbox_event_bus(&db))
        .with_cart_identity_read_port(port.clone())
        .with_payment_admission_fence(Some(
            rustok_payment::in_process_checkout_payment_admission_fence_port(),
        ));
    let unbound = CheckoutOperationJournal::new(db.clone(), support::outbox_event_bus(&db))
        .with_payment_admission_fence(Some(
            rustok_payment::in_process_checkout_payment_admission_fence_port(),
        ));
    assert!(matches!(
        unbound.begin(input.clone()).await,
        Err(CheckoutOperationError::CartOwnerRead { retryable: true })
    ));
    let (owner_db, _, _, _) = setup().await;
    let selected = journal.clone().with_cart_identity_read_port(
        rustok_cart::in_process_cart_checkout_identity_read_port(owner_db),
    );

    assert!(matches!(
        selected.begin(input.clone()).await,
        Err(CheckoutOperationError::Validation(_))
    ));
    assert!(
        journal
            .find_by_key(tenant_id, cart.id, &input.idempotency_key)
            .await
            .expect("journal lookup")
            .is_none()
    );

    let unavailable_db = sea_orm::Database::connect("sqlite::memory:")
        .await
        .expect("unavailable owner fixture");
    let unavailable = journal.clone().with_cart_identity_read_port(
        rustok_cart::in_process_cart_checkout_identity_read_port(unavailable_db),
    );
    assert!(matches!(
        unavailable.begin(input.clone()).await,
        Err(CheckoutOperationError::CartOwnerRead { retryable: true })
    ));

    // A substituted receipt after a real Payment stamp must roll back both
    // owner journal and Commerce insert (and emit no admission outbox event).
    let collection = PaymentService::new(db.clone())
        .create_collection(
            tenant_id,
            rustok_payment_ports::CreatePaymentCollectionInput {
                cart_id: Some(cart.id),
                order_id: None,
                customer_id: None,
                currency_code: "USD".into(),
                amount: Decimal::ONE,
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap();
    let payments = rustok_payment::PaymentProviderOperationJournal::new(db.clone());
    let pending = payments
        .begin(rustok_payment::BeginProviderOperation {
            tenant_id,
            payment_collection_id: collection.id,
            refund_id: None,
            operation: "authorize".into(),
            provider_id: "manual".into(),
            idempotency_key: "admission-fence-rollback".into(),
            request_payload: serde_json::json!({}),
        })
        .await
        .unwrap();
    let withheld = journal.clone().with_payment_admission_fence(None);
    assert!(matches!(
        withheld.begin(input.clone()).await,
        Err(CheckoutOperationError::PaymentAdmissionFence { retryable: true })
    ));
    let substituted =
        journal
            .clone()
            .with_payment_admission_fence(Some(Arc::new(SubstitutedFence {
                inner: rustok_payment::in_process_checkout_payment_admission_fence_port(),
            })));
    assert!(matches!(
        substituted.begin(input.clone()).await,
        Err(CheckoutOperationError::PaymentAdmissionFence { retryable: false })
    ));
    assert_eq!(
        payments
            .get(tenant_id, pending.id)
            .await
            .unwrap()
            .admission_epoch,
        pending.admission_epoch
    );
    assert!(
        journal
            .find_by_key(tenant_id, cart.id, &input.idempotency_key)
            .await
            .unwrap()
            .is_none()
    );
    use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
    assert_eq!(
        rustok_outbox::SysEvents::find()
            .filter(rustok_outbox::entity::Column::TenantId.eq(tenant_id))
            .filter(
                rustok_outbox::entity::Column::EventType.eq("checkout.operation.admission_changed")
            )
            .count(&db)
            .await
            .unwrap(),
        0
    );
    let created = journal.begin(input.clone()).await.expect("admitted cart");
    assert_eq!(
        payments
            .get(tenant_id, pending.id)
            .await
            .unwrap()
            .admission_epoch,
        created.admission_epoch
    );

    let replay = unavailable
        .begin(input.clone())
        .await
        .expect("retained operation");
    assert_eq!(replay.id, created.id);
    let unbound_replay = unbound
        .begin(input)
        .await
        .expect("retained operation without live Cart");
    assert_eq!(unbound_replay.id, created.id);
}

#[tokio::test]
async fn checkout_operation_lease_renewal_and_fencing_prevents_expired_executor_side_effects() {
    let (db, cart_service, _, _) = setup().await;
    let tenant_id = Uuid::new_v4();
    let cart = cart_service
        .create_cart(
            tenant_id,
            CreateCartInput {
                customer_id: None,
                email: Some("lease-fence@example.com".to_string()),
                region_id: None,
                country_code: None,
                locale_code: None,
                selected_shipping_option_id: None,
                currency_code: "usd".to_string(),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .expect("cart created");
    let cart_id = cart.id;
    let journal = rustok_commerce::services::CheckoutOperationJournal::new(
        db.clone(),
        mock_non_durable_event_bus(),
    )
    .with_cart_identity_read_port(rustok_cart::in_process_cart_checkout_identity_read_port(
        db.clone(),
    ))
    .with_payment_admission_fence(Some(
        rustok_payment::in_process_checkout_payment_admission_fence_port(),
    ));

    let op = journal
        .begin(rustok_commerce::services::BeginCheckoutOperation {
            tenant_id,
            cart_id,
            idempotency_key: "lease-fencing-test".to_string(),
            request_hash: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                .to_string(),
            snapshot_hash: Some(
                "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789".to_string(),
            ),
        })
        .await
        .expect("operation created");

    // Executor A claims execution with 10 seconds lease
    let claimed_a = journal
        .claim_execution(tenant_id, op.id, "executor-A", 10)
        .await
        .expect("claim succeeds")
        .expect("claimed by A");
    assert_eq!(claimed_a.lease_owner.as_deref(), Some("executor-A"));

    // Executor A successfully renews lease while valid
    let renewed_a = journal
        .renew_lease(tenant_id, op.id, "executor-A", 30)
        .await
        .expect("A can renew valid lease");
    assert_eq!(renewed_a.lease_owner.as_deref(), Some("executor-A"));

    // Foreign executor B cannot renew A's lease
    let foreign_err = journal
        .renew_lease(tenant_id, op.id, "executor-B", 30)
        .await;
    assert!(
        foreign_err.is_err(),
        "executor B must not be able to renew executor A's lease"
    );

    // Simulate lease expiration by setting lease_expires_at in the past
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
    rustok_commerce::entities::checkout_operation::Entity::update_many()
        .col_expr(
            rustok_commerce::entities::checkout_operation::Column::LeaseExpiresAt,
            sea_orm::sea_query::Expr::value(
                chrono::Utc::now().fixed_offset() - chrono::Duration::seconds(10),
            ),
        )
        .filter(rustok_commerce::entities::checkout_operation::Column::Id.eq(op.id))
        .exec(&db)
        .await
        .expect("lease expired");

    // Executor A's renew_lease now FAILS because the lease has expired (fencing)
    let expired_err = journal
        .renew_lease(tenant_id, op.id, "executor-A", 30)
        .await;
    assert!(
        expired_err.is_err(),
        "expired lease renewal MUST be rejected (fencing)"
    );

    // New executor B can now reclaim execution
    let claimed_b = journal
        .claim_execution(tenant_id, op.id, "executor-B", 30)
        .await
        .expect("reclaim succeeds")
        .expect("claimed by B");
    assert_eq!(claimed_b.lease_owner.as_deref(), Some("executor-B"));

    // Stale executor A is completely locked out
    let stale_err = journal
        .renew_lease(tenant_id, op.id, "executor-A", 30)
        .await;
    assert!(
        stale_err.is_err(),
        "stale executor A is fenced from renewing lease"
    );
}

#[tokio::test]
async fn expired_lease_executor_is_fenced_from_order_creation_without_ghost_orders() {
    let (db, cart_service, _, _) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    let cart = cart_service
        .create_cart(
            tenant_id,
            CreateCartInput {
                customer_id: None,
                email: Some("lease-order-fence@example.com".to_string()),
                region_id: None,
                country_code: None,
                locale_code: None,
                selected_shipping_option_id: None,
                currency_code: "usd".to_string(),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .expect("cart created");
    let cart_id = cart.id;

    let journal = rustok_commerce::services::CheckoutOperationJournal::new(
        db.clone(),
        mock_non_durable_event_bus(),
    )
    .with_cart_identity_read_port(rustok_cart::in_process_cart_checkout_identity_read_port(
        db.clone(),
    ))
    .with_payment_admission_fence(Some(
        rustok_payment::in_process_checkout_payment_admission_fence_port(),
    ));
    let op = journal
        .begin(rustok_commerce::services::BeginCheckoutOperation {
            tenant_id,
            cart_id,
            idempotency_key: "lease-fencing-order-test".to_string(),
            request_hash: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                .to_string(),
            snapshot_hash: Some(
                "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789".to_string(),
            ),
        })
        .await
        .expect("operation created");

    // Executor A claims execution
    journal
        .claim_execution(tenant_id, op.id, "executor-A", 10)
        .await
        .expect("claim succeeds");

    // Transition to inventory_reserved
    journal
        .checkpoint(rustok_commerce::services::CheckoutOperationCheckpoint {
            tenant_id,
            operation_id: op.id,
            lease_owner: "executor-A".to_string(),
            expected_stage: rustok_commerce::services::CheckoutOperationStage::Created,
            next_stage: rustok_commerce::services::CheckoutOperationStage::InventoryReserved,
            snapshot_hash: None,
            order_id: None,
            payment_collection_id: None,
            lease_seconds: 10,
        })
        .await
        .expect("checkpoint succeeds");

    // Expire executor A's lease in DB
    use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
    rustok_commerce::entities::checkout_operation::Entity::update_many()
        .col_expr(
            rustok_commerce::entities::checkout_operation::Column::LeaseExpiresAt,
            sea_orm::sea_query::Expr::value(
                chrono::Utc::now().fixed_offset() - chrono::Duration::seconds(10),
            ),
        )
        .filter(rustok_commerce::entities::checkout_operation::Column::Id.eq(op.id))
        .exec(&db)
        .await
        .expect("lease expired");

    // Executor A attempts create_pending_and_adopt with expired lease
    let event_bus = mock_non_durable_event_bus();
    let creation_executor = rustok_commerce::services::CheckoutOrderCreationExecutor::new(
        db.clone(),
        event_bus.clone(),
        rustok_inventory::in_process_inventory_reservation_identity_port(
            crate::product_reference::transaction(),
            db.clone(),
            event_bus.clone(),
        ),
        rustok_order::in_process_checkout_order_lifecycle_binding(
            db.clone(),
            event_bus.clone(),
            Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )),
        ),
        rustok_order::in_process_checkout_order_projection_read_port(
            db.clone(),
            event_bus.clone(),
            Some(rustok_order::OrderServiceRuntime::new(
                None,
                Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
            )),
        ),
    )
    .with_stored_channel_admission(Some(
        rustok_channel::ports::in_process_active_selection_port(db.clone()),
    ));

    let create_input = rustok_order::CreateOrderInput {
        customer_id: None,
        currency_code: "USD".to_string(),
        shipping_total: rust_decimal::Decimal::ZERO,
        line_items: vec![],
        adjustments: vec![],
        tax_lines: vec![],
        metadata: serde_json::json!({}),
    };

    let result = creation_executor
        .create_pending_and_adopt(
            tenant_id,
            actor_id,
            op.id,
            "executor-A",
            create_input,
            None,
            None,
            "en",
            None,
        )
        .await;

    assert!(
        result.is_err(),
        "stale executor A must be fenced by renew_lease before creating order"
    );

    // Verify zero rows in orders were created
    let orders_count = rustok_order::entities::order::Entity::find()
        .filter(rustok_order::entities::order::Column::TenantId.eq(tenant_id))
        .count(&db)
        .await
        .expect("count orders");
    assert_eq!(orders_count, 0, "no ghost order must exist in orders table");
}

#[tokio::test]
async fn unverified_handoff_can_park_without_compensation_or_losing_the_original_code() {
    let (db, cart_service, _, _) = setup().await;
    let tenant_id = Uuid::new_v4();
    let cart = cart_service
        .create_cart(
            tenant_id,
            CreateCartInput {
                customer_id: None,
                email: None,
                region_id: None,
                country_code: None,
                locale_code: None,
                selected_shipping_option_id: None,
                currency_code: "usd".to_string(),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap();
    let journal = rustok_commerce::services::CheckoutOperationJournal::new(
        db.clone(),
        mock_non_durable_event_bus(),
    )
    .with_cart_identity_read_port(rustok_cart::in_process_cart_checkout_identity_read_port(
        db.clone(),
    ))
    .with_payment_admission_fence(Some(
        rustok_payment::in_process_checkout_payment_admission_fence_port(),
    ));
    let operation = journal
        .begin(rustok_commerce::services::BeginCheckoutOperation {
            tenant_id,
            cart_id: cart.id,
            idempotency_key: "original-adoption-handoff".to_string(),
            request_hash: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                .to_string(),
            snapshot_hash: None,
        })
        .await
        .unwrap();
    journal
        .claim_execution(tenant_id, operation.id, "adoption-executor", 60)
        .await
        .unwrap()
        .unwrap();
    let parked = journal
        .mark_reconciliation_required(
            tenant_id,
            operation.id,
            "adoption-executor",
            "inventory.adoption_response_mismatch",
            "Inventory handoff requires review of the existing checkout identity",
        )
        .await
        .unwrap();
    assert_eq!(parked.status, "reconciliation_required");
    assert_eq!(parked.execution_admission, "settling");
    assert_eq!(
        parked.last_error_code.as_deref(),
        Some("inventory.adoption_response_mismatch")
    );
    assert!(parked.completed_at.is_some());
    assert!(parked.lease_owner.is_none());
    assert_eq!(parked.id, operation.id);
    assert_eq!(parked.idempotency_key, operation.idempotency_key);
    assert!(
        journal
            .claim_compensation(tenant_id, operation.id, "must-not-auto-compensate", 60)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        journal
            .claim_execution(tenant_id, operation.id, "must-not-rekey-or-replay", 60)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn unverified_handoff_parking_is_lease_and_tenant_fenced() {
    let (db, cart_service, _, _) = setup().await;
    let tenant_id = Uuid::new_v4();
    let cart = cart_service
        .create_cart(
            tenant_id,
            CreateCartInput {
                customer_id: None,
                email: None,
                region_id: None,
                country_code: None,
                locale_code: None,
                selected_shipping_option_id: None,
                currency_code: "usd".to_string(),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap();
    let journal = rustok_commerce::services::CheckoutOperationJournal::new(
        db.clone(),
        mock_non_durable_event_bus(),
    )
    .with_cart_identity_read_port(rustok_cart::in_process_cart_checkout_identity_read_port(
        db.clone(),
    ))
    .with_payment_admission_fence(Some(
        rustok_payment::in_process_checkout_payment_admission_fence_port(),
    ));
    let operation = journal
        .begin(rustok_commerce::services::BeginCheckoutOperation {
            tenant_id,
            cart_id: cart.id,
            idempotency_key: "fenced-adoption-handoff".to_string(),
            request_hash: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                .to_string(),
            snapshot_hash: None,
        })
        .await
        .unwrap();
    journal
        .claim_execution(tenant_id, operation.id, "current-executor", 60)
        .await
        .unwrap()
        .unwrap();
    for (tenant, executor) in [
        (Uuid::new_v4(), "current-executor"),
        (tenant_id, "stale-executor"),
    ] {
        assert!(
            journal
                .mark_reconciliation_required(
                    tenant,
                    operation.id,
                    executor,
                    "inventory.adoption_response_mismatch",
                    "same identity requires review",
                )
                .await
                .is_err()
        );
    }
    let unchanged = journal.get(tenant_id, operation.id).await.unwrap();
    assert_eq!(unchanged.status, "executing");
    assert_eq!(unchanged.lease_owner.as_deref(), Some("current-executor"));
    assert!(unchanged.last_error_code.is_none());
}

#[tokio::test]
async fn checkout_order_checkpoint_requires_selected_identity_and_is_write_once() {
    use rustok_api::{PortContext, PortError};
    use rustok_commerce::services::{
        BeginCheckoutOperation, CheckoutOperationCheckpoint, CheckoutOperationError,
        CheckoutOperationJournal, CheckoutOperationStage,
    };
    use rustok_order_ports::{
        BindCheckoutOrderIdentityRequest, CheckoutOrderIdentityPort, CheckoutOrderIdentitySnapshot,
        ReadCheckoutOrderIdentityByCartRequest, ReadCheckoutOrderIdentityByOperationRequest,
    };
    let (db, carts, _, _) = setup().await;
    let tenant = Uuid::new_v4();
    let cart = carts
        .create_cart(
            tenant,
            CreateCartInput {
                customer_id: None,
                email: None,
                region_id: None,
                country_code: None,
                locale_code: None,
                selected_shipping_option_id: None,
                currency_code: "usd".into(),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap();
    let journal = CheckoutOperationJournal::new(db.clone(), mock_non_durable_event_bus())
        .with_cart_identity_read_port(rustok_cart::in_process_cart_checkout_identity_read_port(
            db.clone(),
        ))
        .with_payment_admission_fence(Some(
            rustok_payment::in_process_checkout_payment_admission_fence_port(),
        ));
    let hash = "a".repeat(64);
    let op = journal
        .begin(BeginCheckoutOperation {
            tenant_id: tenant,
            cart_id: cart.id,
            idempotency_key: "order-bind-once".into(),
            request_hash: "b".repeat(64),
            snapshot_hash: Some(hash.clone()),
        })
        .await
        .unwrap();
    journal
        .claim_execution(tenant, op.id, "proof-worker", 30)
        .await
        .unwrap()
        .unwrap();
    journal
        .checkpoint(CheckoutOperationCheckpoint {
            tenant_id: tenant,
            operation_id: op.id,
            lease_owner: "proof-worker".into(),
            expected_stage: CheckoutOperationStage::Created,
            next_stage: CheckoutOperationStage::InventoryReserved,
            snapshot_hash: None,
            order_id: None,
            payment_collection_id: None,
            lease_seconds: 30,
        })
        .await
        .unwrap();
    let order = Uuid::new_v4();
    let first = CheckoutOperationCheckpoint {
        tenant_id: tenant,
        operation_id: op.id,
        lease_owner: "proof-worker".into(),
        expected_stage: CheckoutOperationStage::InventoryReserved,
        next_stage: CheckoutOperationStage::OrderCreated,
        snapshot_hash: None,
        order_id: Some(order),
        payment_collection_id: None,
        lease_seconds: 30,
    };
    assert!(matches!(
        journal.checkpoint(first.clone()).await,
        Err(CheckoutOperationError::OrderOwnerRead { retryable: true })
    ));
    assert!(journal.get(tenant, op.id).await.unwrap().order_id.is_none());
    struct Identity(CheckoutOrderIdentitySnapshot);
    #[async_trait::async_trait]
    impl CheckoutOrderIdentityPort for Identity {
        async fn read_by_operation(
            &self,
            _: PortContext,
            _: ReadCheckoutOrderIdentityByOperationRequest,
        ) -> Result<Option<CheckoutOrderIdentitySnapshot>, PortError> {
            Ok(Some(self.0.clone()))
        }
        async fn read_by_cart(
            &self,
            _: PortContext,
            _: ReadCheckoutOrderIdentityByCartRequest,
        ) -> Result<Option<CheckoutOrderIdentitySnapshot>, PortError> {
            unreachable!()
        }
        async fn bind(
            &self,
            _: PortContext,
            _: BindCheckoutOrderIdentityRequest,
        ) -> Result<CheckoutOrderIdentitySnapshot, PortError> {
            unreachable!()
        }
    }
    let correct = CheckoutOrderIdentitySnapshot {
        checkout_operation_id: op.id,
        tenant_id: tenant,
        order_id: order,
        source_cart_id: Some(cart.id),
        payment_collection_id: None,
        shipping_option_id: None,
        snapshot_hash: Some(hash),
        request_hash: Some("c".repeat(64)),
    };
    let wrong = CheckoutOrderIdentitySnapshot {
        source_cart_id: Some(Uuid::new_v4()),
        ..correct.clone()
    };
    let wrong = journal
        .clone()
        .with_order_identity_read_port(Arc::new(Identity(wrong)));
    assert!(matches!(
        wrong.checkpoint(first.clone()).await,
        Err(CheckoutOperationError::OrderOwnerRead { retryable: false })
    ));
    let selected = journal
        .clone()
        .with_order_identity_read_port(Arc::new(Identity(correct)));
    assert_eq!(
        selected.checkpoint(first).await.unwrap().order_id,
        Some(order)
    );
    let next = CheckoutOperationCheckpoint {
        tenant_id: tenant,
        operation_id: op.id,
        lease_owner: "proof-worker".into(),
        expected_stage: CheckoutOperationStage::OrderCreated,
        next_stage: CheckoutOperationStage::PaymentReady,
        snapshot_hash: None,
        order_id: Some(order),
        payment_collection_id: None,
        lease_seconds: 30,
    };
    let mut changed = next.clone();
    changed.order_id = Some(Uuid::new_v4());
    assert!(matches!(
        journal.checkpoint(changed).await,
        Err(CheckoutOperationError::Conflict(_))
    ));
    // The saved association is immutable; reasserting it requires no live Order reader.
    assert_eq!(
        journal.checkpoint(next).await.unwrap().order_id,
        Some(order)
    );
    let unauthorized = CheckoutOperationCheckpoint {
        tenant_id: tenant,
        operation_id: op.id,
        lease_owner: "proof-worker".into(),
        expected_stage: CheckoutOperationStage::PaymentReady,
        next_stage: CheckoutOperationStage::PaymentAuthorized,
        snapshot_hash: None,
        order_id: Some(order),
        payment_collection_id: Some(Uuid::new_v4()),
        lease_seconds: 30,
    };
    assert!(matches!(
        journal.checkpoint(unauthorized.clone()).await,
        Err(CheckoutOperationError::Conflict(message)) if message.contains("selected authorization proof")
    ));
    let mut no_binding = unauthorized;
    no_binding.payment_collection_id = None;
    assert!(matches!(
        journal.checkpoint(no_binding).await,
        Err(CheckoutOperationError::Conflict(message)) if message.contains("requires a Payment collection binding")
    ));
    let unchanged = journal.get(tenant, op.id).await.unwrap();
    assert_eq!(unchanged.stage, "payment_ready");
    assert_eq!(unchanged.payment_collection_id, None);
}

#[tokio::test]
async fn substituted_atomic_snapshot_parks_before_checkpoint_or_financial_effects() {
    let (db, carts, checkout, _) = setup().await;
    let tenant = Uuid::new_v4();
    seed_tenant_context(&db, tenant).await;
    let cart = carts
        .create_cart(
            tenant,
            CreateCartInput {
                customer_id: Some(Uuid::new_v4()),
                email: Some("buyer@example.com".into()),
                region_id: None,
                country_code: None,
                locale_code: Some("en".into()),
                selected_shipping_option_id: None,
                currency_code: "usd".into(),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap();
    let cart = carts
        .add_line_item(
            tenant,
            cart.id,
            AddCartLineItemInput {
                product_id: None,
                variant_id: None,
                fulfillment_requirement: CartLineFulfillmentRequirement::Digital,
                shipping_profile_slug: None,
                sku: None,
                title: "Digital item".into(),
                quantity: 1,
                unit_price: Decimal::new(25, 0),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap();
    let checkout = checkout.with_substituted_atomic_scope();
    let result = checkout
        .complete_checkout(
            tenant,
            Uuid::new_v4(),
            CompleteCheckoutInput {
                cart_id: cart.id,
                shipping_option_id: None,
                shipping_selections: None,
                region_id: None,
                country_code: None,
                locale: None,
                create_fulfillment: false,
                metadata: serde_json::json!({}),
            },
        )
        .await;
    assert!(result.is_err());
    let operation =
        rustok_commerce::CheckoutOperationJournal::new(db.clone(), support::outbox_event_bus(&db))
            .find_latest_by_cart(tenant, cart.id)
            .await
            .unwrap()
            .unwrap();
    assert_eq!(operation.status, "reconciliation_required");
    assert_eq!(operation.stage, "created");
    assert_eq!(
        operation.last_error_code.as_deref(),
        Some("cart.atomic_checkout_snapshot_mismatch")
    );
    assert!(operation.snapshot_hash.is_none());
    assert!(operation.order_id.is_none());
    assert!(operation.payment_collection_id.is_none());
    assert_eq!(
        carts.get_cart(tenant, cart.id).await.unwrap().status,
        "checking_out"
    );
}
