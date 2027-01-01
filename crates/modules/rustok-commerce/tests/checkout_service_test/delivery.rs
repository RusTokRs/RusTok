use super::*;

#[tokio::test]
async fn checkout_without_fulfillment_flag_skips_fulfillment_creation() {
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
                metadata: serde_json::json!({ "source": "checkout-without-fulfillment-test" }),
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
                metadata: serde_json::json!({ "source": "checkout-without-fulfillment-test" }),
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
                metadata: serde_json::json!({ "source": "checkout-without-fulfillment-test" }),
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
                sku: Some("CHK-NO-FULFILL-1".to_string()),
                title: "Checkout Without Fulfillment Product".to_string(),
                quantity: 1,
                unit_price: Decimal::from_str("25.00").expect("valid decimal"),
                metadata: serde_json::json!({ "slot": 1 }),
            },
        )
        .await
        .unwrap();

    let completed = checkout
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
                create_fulfillment: false,
                metadata: serde_json::json!({ "flow": "checkout-without-fulfillment-test" }),
            },
        )
        .await
        .unwrap();

    assert_eq!(completed.cart.status, "completed");
    assert_eq!(completed.order.status, "paid");
    assert_eq!(completed.payment_collection.status, "captured");
    assert!(completed.fulfillment.is_none());
}

#[tokio::test]
async fn mixed_cart_creates_delivery_groups_and_uses_typed_shipping_selections() {
    let (db, cart_service, _, fulfillment) = setup().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    let region = RegionService::new(db.clone())
        .create_region(
            tenant_id,
            CreateRegionInput {
                translations: vec![RegionTranslationInput {
                    locale: "en".to_string(),
                    name: "United States".to_string(),
                }],
                currency_code: "usd".to_string(),
                tax_provider_id: None,
                tax_rate: Decimal::from_str("0.00").expect("valid decimal"),
                tax_included: false,
                country_tax_policies: None,
                countries: vec!["us".to_string()],
                metadata: serde_json::json!({ "source": "delivery-groups-test" }),
            },
        )
        .await
        .unwrap();
    let cold_option = fulfillment
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "Cold Chain".to_string(),
                }],
                currency_code: "usd".to_string(),
                amount: Decimal::from_str("12.50").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: Some(vec!["cold".to_string()]),
                metadata: serde_json::json!({ "source": "delivery-groups-test" }),
            },
        )
        .await
        .unwrap();
    let bulky_option = fulfillment
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "Bulky Freight".to_string(),
                }],
                currency_code: "usd".to_string(),
                amount: Decimal::from_str("34.00").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: Some(vec!["bulky".to_string()]),
                metadata: serde_json::json!({ "source": "delivery-groups-test" }),
            },
        )
        .await
        .unwrap();

    let cart = cart_service
        .create_cart(
            tenant_id,
            CreateCartInput {
                customer_id: None,
                email: Some("split@example.com".to_string()),
                region_id: Some(region.id),
                country_code: Some("us".to_string()),
                locale_code: Some("en".to_string()),
                selected_shipping_option_id: None,
                currency_code: "usd".to_string(),
                metadata: serde_json::json!({ "source": "delivery-groups-test" }),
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
                shipping_profile_slug: Some("cold".to_string()),
                sku: Some("COLD-1".to_string()),
                title: "Cold Shipment".to_string(),
                quantity: 1,
                unit_price: Decimal::from_str("15.00").expect("valid decimal"),
                metadata: serde_json::json!({ "slot": 1 }),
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
                shipping_profile_slug: Some("bulky".to_string()),
                sku: Some("BULKY-1".to_string()),
                title: "Bulky Shipment".to_string(),
                quantity: 1,
                unit_price: Decimal::from_str("40.00").expect("valid decimal"),
                metadata: serde_json::json!({ "slot": 2 }),
            },
        )
        .await
        .unwrap();

    assert_eq!(cart.delivery_groups.len(), 2);
    assert_eq!(cart.selected_shipping_option_id, None);
    let delivery_group_slugs = cart
        .delivery_groups
        .iter()
        .map(|group| group.shipping_profile_slug.as_str())
        .collect::<Vec<_>>();
    assert_eq!(delivery_group_slugs, vec!["bulky", "cold"]);

    let cart = cart_service
        .update_context(
            tenant_id,
            rustok_cart::CartContextUpdateRequest {
                expected_default_locale_revision: None,
                cart_id: cart.id,
                pricing_context: rustok_cart::CartPricingContextGuard::capture(&cart).unwrap(),
                pricing: rustok_cart::CartContextPricing::Preserve,
                input: UpdateCartContextInput {
                    email: cart.email.clone(),
                    region_id: cart.region_id,
                    country_code: cart.country_code.clone(),
                    locale_code: cart.locale_code.clone(),
                    selected_shipping_option_id: None,
                    shipping_selections: Some(vec![
                        CartShippingSelectionInput {
                            shipping_profile_slug: "cold".to_string(),
                            seller_id: None,
                            seller_scope: None,
                            selected_shipping_option_id: Some(cold_option.id),
                        },
                        CartShippingSelectionInput {
                            shipping_profile_slug: "bulky".to_string(),
                            seller_id: None,
                            seller_scope: None,
                            selected_shipping_option_id: Some(bulky_option.id),
                        },
                    ]),
                },
            },
        )
        .await
        .unwrap();

    assert_eq!(cart.selected_shipping_option_id, None);
    assert_eq!(cart.delivery_groups.len(), 2);
    let delivery_groups = cart
        .delivery_groups
        .iter()
        .map(|group| {
            (
                group.shipping_profile_slug.clone(),
                group.selected_shipping_option_id,
            )
        })
        .collect::<Vec<_>>();
    assert!(delivery_groups.contains(&(String::from("cold"), Some(cold_option.id))));
    assert!(delivery_groups.contains(&(String::from("bulky"), Some(bulky_option.id))));
}

#[tokio::test]
async fn complete_checkout_rejects_missing_shipping_selection_for_delivery_group() {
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
                    name: "United States".to_string(),
                }],
                currency_code: "usd".to_string(),
                tax_provider_id: None,
                tax_rate: Decimal::from_str("0.00").expect("valid decimal"),
                tax_included: false,
                country_tax_policies: None,
                countries: vec!["us".to_string()],
                metadata: serde_json::json!({ "source": "missing-selection-test" }),
            },
        )
        .await
        .unwrap();
    let cold_option = fulfillment
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "Cold Chain".to_string(),
                }],
                currency_code: "usd".to_string(),
                amount: Decimal::from_str("12.50").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: Some(vec!["cold".to_string()]),
                metadata: serde_json::json!({ "source": "missing-selection-test" }),
            },
        )
        .await
        .unwrap();

    let cart = cart_service
        .create_cart(
            tenant_id,
            CreateCartInput {
                customer_id: None,
                email: Some("split@example.com".to_string()),
                region_id: Some(region.id),
                country_code: Some("us".to_string()),
                locale_code: Some("en".to_string()),
                selected_shipping_option_id: None,
                currency_code: "usd".to_string(),
                metadata: serde_json::json!({ "source": "missing-selection-test" }),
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
                shipping_profile_slug: Some("cold".to_string()),
                sku: Some("COLD-1".to_string()),
                title: "Cold Shipment".to_string(),
                quantity: 1,
                unit_price: Decimal::from_str("15.00").expect("valid decimal"),
                metadata: serde_json::json!({ "slot": 1 }),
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
                shipping_profile_slug: Some("bulky".to_string()),
                sku: Some("BULKY-1".to_string()),
                title: "Bulky Shipment".to_string(),
                quantity: 1,
                unit_price: Decimal::from_str("40.00").expect("valid decimal"),
                metadata: serde_json::json!({ "slot": 2 }),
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
                shipping_option_id: None,
                shipping_selections: Some(vec![CartShippingSelectionInput {
                    shipping_profile_slug: "cold".to_string(),
                    seller_id: None,
                    seller_scope: None,
                    selected_shipping_option_id: Some(cold_option.id),
                }]),
                region_id: None,
                country_code: None,
                locale: None,
                create_fulfillment: true,
                metadata: serde_json::json!({ "flow": "missing-selection-test" }),
            },
        )
        .await
        .expect_err("checkout must reject a delivery group without shipping selection");

    match checkout_error(error) {
        CheckoutError::Validation(message) => {
            assert!(
                message.contains("Delivery group bulky does not have a selected shipping option"),
                "unexpected validation message: {message}"
            );
        }
        other => panic!("expected validation error, got {other:?}"),
    }
}

#[tokio::test]
async fn complete_checkout_creates_multiple_fulfillments_for_delivery_groups() {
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
                    name: "United States".to_string(),
                }],
                currency_code: "usd".to_string(),
                tax_provider_id: None,
                tax_rate: Decimal::from_str("0.00").expect("valid decimal"),
                tax_included: false,
                country_tax_policies: None,
                countries: vec!["us".to_string()],
                metadata: serde_json::json!({ "source": "multi-fulfillment-test" }),
            },
        )
        .await
        .unwrap();
    let cold_option = fulfillment
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "Cold Chain".to_string(),
                }],
                currency_code: "usd".to_string(),
                amount: Decimal::from_str("12.50").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: Some(vec!["cold".to_string()]),
                metadata: serde_json::json!({ "source": "multi-fulfillment-test" }),
            },
        )
        .await
        .unwrap();
    let bulky_option = fulfillment
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "Bulky Freight".to_string(),
                }],
                currency_code: "usd".to_string(),
                amount: Decimal::from_str("34.00").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: Some(vec!["bulky".to_string()]),
                metadata: serde_json::json!({ "source": "multi-fulfillment-test" }),
            },
        )
        .await
        .unwrap();

    let cart = cart_service
        .create_cart(
            tenant_id,
            CreateCartInput {
                customer_id: None,
                email: Some("split@example.com".to_string()),
                region_id: Some(region.id),
                country_code: Some("us".to_string()),
                locale_code: Some("en".to_string()),
                selected_shipping_option_id: None,
                currency_code: "usd".to_string(),
                metadata: serde_json::json!({ "source": "multi-fulfillment-test" }),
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
                shipping_profile_slug: Some("cold".to_string()),
                sku: Some("COLD-1".to_string()),
                title: "Cold Shipment".to_string(),
                quantity: 1,
                unit_price: Decimal::from_str("15.00").expect("valid decimal"),
                metadata: serde_json::json!({ "slot": 1 }),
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
                shipping_profile_slug: Some("bulky".to_string()),
                sku: Some("BULKY-1".to_string()),
                title: "Bulky Shipment".to_string(),
                quantity: 1,
                unit_price: Decimal::from_str("40.00").expect("valid decimal"),
                metadata: serde_json::json!({ "slot": 2 }),
            },
        )
        .await
        .unwrap();

    let completed = checkout
        .complete_checkout(
            tenant_id,
            actor_id,
            CompleteCheckoutInput {
                cart_id: cart.id,
                shipping_option_id: None,
                shipping_selections: Some(vec![
                    CartShippingSelectionInput {
                        shipping_profile_slug: "cold".to_string(),
                        seller_id: None,
                        seller_scope: None,
                        selected_shipping_option_id: Some(cold_option.id),
                    },
                    CartShippingSelectionInput {
                        shipping_profile_slug: "bulky".to_string(),
                        seller_id: None,
                        seller_scope: None,
                        selected_shipping_option_id: Some(bulky_option.id),
                    },
                ]),
                region_id: None,
                country_code: None,
                locale: None,
                create_fulfillment: true,
                metadata: serde_json::json!({ "flow": "multi-fulfillment-test" }),
            },
        )
        .await
        .unwrap();

    assert_eq!(completed.cart.status, "completed");
    assert_eq!(completed.order.status, "paid");
    assert_eq!(completed.fulfillments.len(), 2);
    assert!(completed.fulfillment.is_none());
    assert_eq!(completed.cart.selected_shipping_option_id, None);
    assert_eq!(completed.cart.delivery_groups.len(), 2);

    let delivery_group_options = completed
        .cart
        .delivery_groups
        .iter()
        .map(|group| {
            (
                group.shipping_profile_slug.clone(),
                group.selected_shipping_option_id,
            )
        })
        .collect::<Vec<_>>();
    assert!(delivery_group_options.contains(&(String::from("cold"), Some(cold_option.id))));
    assert!(delivery_group_options.contains(&(String::from("bulky"), Some(bulky_option.id))));

    let fulfillment_profiles = completed
        .fulfillments
        .iter()
        .map(|item| {
            (
                item.metadata["delivery_group"]["shipping_profile_slug"]
                    .as_str()
                    .expect("delivery group profile slug should be present")
                    .to_string(),
                item.shipping_option_id,
            )
        })
        .collect::<Vec<_>>();
    assert!(fulfillment_profiles.contains(&(String::from("cold"), Some(cold_option.id))));
    assert!(fulfillment_profiles.contains(&(String::from("bulky"), Some(bulky_option.id))));
}

#[tokio::test]
async fn complete_checkout_keeps_seller_aware_delivery_groups_for_same_shipping_profile() {
    let (db, cart_service, checkout, fulfillment) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let seller_a_id = "seller-a-id";
    let seller_b_id = "seller-b-id";
    seed_tenant_context(&db, tenant_id).await;
    let region = RegionService::new(db.clone())
        .create_region(
            tenant_id,
            CreateRegionInput {
                translations: vec![RegionTranslationInput {
                    locale: "en".to_string(),
                    name: "United States".to_string(),
                }],
                currency_code: "usd".to_string(),
                tax_provider_id: None,
                tax_rate: Decimal::from_str("0.00").expect("valid decimal"),
                tax_included: false,
                country_tax_policies: None,
                countries: vec!["us".to_string()],
                metadata: serde_json::json!({ "source": "seller-aware-fulfillment-test" }),
            },
        )
        .await
        .unwrap();
    let seller_a_option = fulfillment
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "Seller A Standard".to_string(),
                }],
                currency_code: "usd".to_string(),
                amount: Decimal::from_str("10.00").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: Some(vec!["default".to_string()]),
                metadata: serde_json::json!({ "source": "seller-aware-fulfillment-test" }),
            },
        )
        .await
        .unwrap();
    let seller_b_option = fulfillment
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "Seller B Standard".to_string(),
                }],
                currency_code: "usd".to_string(),
                amount: Decimal::from_str("12.00").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: Some(vec!["default".to_string()]),
                metadata: serde_json::json!({ "source": "seller-aware-fulfillment-test" }),
            },
        )
        .await
        .unwrap();

    let cart = cart_service
        .create_cart(
            tenant_id,
            CreateCartInput {
                customer_id: None,
                email: Some("seller-aware@example.com".to_string()),
                region_id: Some(region.id),
                country_code: Some("us".to_string()),
                locale_code: Some("en".to_string()),
                selected_shipping_option_id: None,
                currency_code: "usd".to_string(),
                metadata: serde_json::json!({ "source": "seller-aware-fulfillment-test" }),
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
                sku: Some("SELLER-A-1".to_string()),
                title: "Seller A Shipment".to_string(),
                quantity: 1,
                unit_price: Decimal::from_str("15.00").expect("valid decimal"),
                metadata: serde_json::json!({
                    "seller": {
                        "id": seller_a_id,
                        "scope": "seller-a",
                        "label": "Seller A"
                    }
                }),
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
                sku: Some("SELLER-B-1".to_string()),
                title: "Seller B Shipment".to_string(),
                quantity: 1,
                unit_price: Decimal::from_str("18.00").expect("valid decimal"),
                metadata: serde_json::json!({
                    "seller": {
                        "id": seller_b_id,
                        "scope": "seller-b",
                        "label": "Seller B"
                    }
                }),
            },
        )
        .await
        .unwrap();

    let completed = checkout
        .complete_checkout(
            tenant_id,
            actor_id,
            CompleteCheckoutInput {
                cart_id: cart.id,
                shipping_option_id: None,
                shipping_selections: Some(vec![
                    CartShippingSelectionInput {
                        shipping_profile_slug: "default".to_string(),
                        seller_id: Some(seller_a_id.to_string()),
                        seller_scope: None,
                        selected_shipping_option_id: Some(seller_a_option.id),
                    },
                    CartShippingSelectionInput {
                        shipping_profile_slug: "default".to_string(),
                        seller_id: Some(seller_b_id.to_string()),
                        seller_scope: None,
                        selected_shipping_option_id: Some(seller_b_option.id),
                    },
                ]),
                region_id: None,
                country_code: None,
                locale: None,
                create_fulfillment: true,
                metadata: serde_json::json!({ "flow": "seller-aware-fulfillment-test" }),
            },
        )
        .await
        .unwrap();

    assert_eq!(completed.cart.delivery_groups.len(), 2);
    assert_eq!(completed.fulfillments.len(), 2);
    assert!(completed.fulfillment.is_none());

    let delivery_groups = completed
        .cart
        .delivery_groups
        .iter()
        .map(|group| {
            (
                group.shipping_profile_slug.clone(),
                group.seller_id.clone(),
                group.selected_shipping_option_id,
            )
        })
        .collect::<Vec<_>>();
    assert!(delivery_groups.contains(&(
        String::from("default"),
        Some(seller_a_id.to_string()),
        Some(seller_a_option.id),
    )));
    assert!(delivery_groups.contains(&(
        String::from("default"),
        Some(seller_b_id.to_string()),
        Some(seller_b_option.id),
    )));
    let fulfillment_groups = completed
        .fulfillments
        .iter()
        .map(|item| {
            (
                item.metadata["delivery_group"]["shipping_profile_slug"]
                    .as_str()
                    .expect("delivery group profile slug should be present")
                    .to_string(),
                item.metadata["delivery_group"]["seller_id"]
                    .as_str()
                    .expect("delivery group seller id should be present")
                    .to_string(),
                item.shipping_option_id,
                item.items.len(),
            )
        })
        .collect::<Vec<_>>();
    assert!(fulfillment_groups.contains(&(
        String::from("default"),
        seller_a_id.to_string(),
        Some(seller_a_option.id),
        1,
    )));
    assert!(fulfillment_groups.contains(&(
        String::from("default"),
        seller_b_id.to_string(),
        Some(seller_b_option.id),
        1,
    )));
    assert!(completed.fulfillments.iter().all(|item| {
        item.metadata
            .get("delivery_group")
            .and_then(|delivery_group| delivery_group.get("seller_scope"))
            .is_none()
    }));
    assert!(completed.fulfillments.iter().all(|item| {
        item.metadata
            .get("delivery_group")
            .and_then(|delivery_group| delivery_group.get("seller_label"))
            .is_none()
    }));

    let fulfillment_item_order_line_ids = completed
        .fulfillments
        .iter()
        .flat_map(|fulfillment| fulfillment.items.iter().map(|item| item.order_line_item_id))
        .collect::<Vec<_>>();
    assert_eq!(fulfillment_item_order_line_ids.len(), 2);
    assert_eq!(
        fulfillment_item_order_line_ids
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        2
    );
}

#[tokio::test]
async fn complete_checkout_rejects_stale_shipping_profile_snapshot_after_variant_binding_change() {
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
                metadata: serde_json::json!({ "source": "stale-shipping-profile-test" }),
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
                    name: "Cold Chain".to_string(),
                }],
                currency_code: "usd".to_string(),
                amount: Decimal::from_str("9.99").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: Some(vec!["cold".to_string()]),
                metadata: serde_json::json!({ "source": "stale-shipping-profile-test" }),
            },
        )
        .await
        .unwrap();

    create_checkout_shipping_profile(&db, tenant_id, "cold").await;
    create_checkout_shipping_profile(&db, tenant_id, "frozen").await;
    let catalog = checkout_catalog_fixture(&db);
    let mut product_input = create_product_input();
    product_input.publish = true;
    product_input.shipping_profile_slug = Some("cold".to_string());
    let product = catalog
        .create_product(tenant_id, actor_id, product_input)
        .await
        .unwrap();
    let variant = product
        .variants
        .first()
        .expect("product must have a variant")
        .clone();

    let cart = cart_service
        .create_cart(
            tenant_id,
            CreateCartInput {
                customer_id: None,
                email: Some("stale@example.com".to_string()),
                region_id: Some(region.id),
                country_code: Some("de".to_string()),
                locale_code: Some("de".to_string()),
                selected_shipping_option_id: Some(shipping_option.id),
                currency_code: "usd".to_string(),
                metadata: serde_json::json!({ "source": "stale-shipping-profile-test" }),
            },
        )
        .await
        .unwrap();
    let cart = cart_service
        .add_line_item(
            tenant_id,
            cart.id,
            AddCartLineItemInput {
                product_id: Some(product.id),
                variant_id: Some(variant.id),
                fulfillment_requirement: CartLineFulfillmentRequirement::Physical,
                shipping_profile_slug: Some("cold".to_string()),
                sku: variant.sku.clone(),
                title: variant.title,
                quantity: 1,
                unit_price: Decimal::from_str("25.00").expect("valid decimal"),
                metadata: serde_json::json!({ "slot": 1 }),
            },
        )
        .await
        .unwrap();

    let line = cart
        .line_items
        .first()
        .expect("cart must contain the cold variant");
    assert_eq!(line.shipping_profile_slug.as_deref(), Some("cold"));
    let updated_variant = catalog
        .update_variant(
            tenant_id,
            actor_id,
            variant.id,
            rustok_product::dto::UpdateVariantInput {
                shipping_profile_slug: rustok_api::Patch::Set("frozen".into()),
                expected_revision: Some(variant.revision.clone()),
                ..Default::default()
            },
        )
        .await
        .expect("Product should move the variant to the registered frozen profile");
    assert_eq!(
        updated_variant.shipping_profile_slug.as_deref(),
        Some("frozen")
    );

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
                metadata: serde_json::json!({ "flow": "stale-shipping-profile-test" }),
            },
        )
        .await
        .expect_err("checkout must reject stale shipping profile snapshots");

    match checkout_error(error) {
        CheckoutError::Validation(message) => {
            assert_eq!(
                message,
                format!("Line item {} uses stale shipping profile snapshot", line.id),
            );
        }
        other => panic!("expected validation error, got {other:?}"),
    }
    let persisted = cart_service.get_cart(tenant_id, cart.id).await.unwrap();
    assert_eq!(persisted.status, "active");
    assert_eq!(
        persisted.line_items[0].shipping_profile_slug.as_deref(),
        Some("cold")
    );
}

#[tokio::test]
async fn staged_checkout_refuses_unowned_locked_or_completed_cart_before_context_edit() {
    let (db, carts, checkout, _) = setup().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    let actor_id = Uuid::new_v4();
    for completed in [false, true] {
        let cart = carts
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
        let locked = carts.begin_checkout(tenant_id, cart.id).await.unwrap();
        let frozen = if completed {
            carts.complete_cart(tenant_id, cart.id).await.unwrap()
        } else {
            locked
        };
        let error = checkout
            .complete_checkout(
                tenant_id,
                actor_id,
                CompleteCheckoutInput {
                    cart_id: cart.id,
                    shipping_option_id: Some(Uuid::new_v4()),
                    shipping_selections: Some(Vec::new()),
                    region_id: Some(Uuid::new_v4()),
                    country_code: Some("FR".into()),
                    locale: Some("fr".into()),
                    create_fulfillment: false,
                    metadata: serde_json::json!({}),
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(checkout_error(error),
            CheckoutError::BoundaryFailure { stage: "prepare_atomic_cart_checkout", kind: rustok_api::PortErrorKind::Conflict, code, retryable: false, .. }
                if code == "cart.invalid_transition"));
        let current = carts.get_cart(tenant_id, cart.id).await.unwrap();
        assert_eq!(current.status, frozen.status);
        assert_eq!(current.updated_at, frozen.updated_at);
        assert_eq!(current.region_id, frozen.region_id);
        assert_eq!(current.country_code, frozen.country_code);
        assert_eq!(current.locale_code, frozen.locale_code);
        assert_eq!(
            current.selected_shipping_option_id,
            frozen.selected_shipping_option_id
        );
    }
    // A pure invalid projection remains a validation refusal, not an opaque stage failure.
    let cart = carts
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
    let cart = carts
        .add_line_item(
            tenant_id,
            cart.id,
            AddCartLineItemInput {
                product_id: Some(Uuid::new_v4()),
                variant_id: Some(Uuid::new_v4()),
                fulfillment_requirement: CartLineFulfillmentRequirement::Digital,
                shipping_profile_slug: None,
                sku: Some("context-validation".into()),
                title: "Context validation".into(),
                quantity: 1,
                unit_price: Decimal::ONE,
                metadata: serde_json::json!({}),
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
                shipping_option_id: None,
                shipping_selections: Some(vec![CartShippingSelectionInput {
                    shipping_profile_slug: "unavailable".into(),
                    seller_id: None,
                    seller_scope: None,
                    selected_shipping_option_id: None,
                }]),
                region_id: None,
                country_code: None,
                locale: None,
                create_fulfillment: false,
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap_err();
    let failure = checkout_error(error);
    assert!(
        matches!(
            failure,
            CheckoutError::BoundaryFailure {
                stage: "prepare_atomic_cart_checkout",
                kind: rustok_api::PortErrorKind::Validation,
                retryable: false,
                ..
            } | CheckoutError::Validation(_)
        ),
        "expected typed validation refusal, got {failure:?}"
    );
    let current = carts.get_cart(tenant_id, cart.id).await.unwrap();
    assert_eq!(current.status, "active");
    assert_eq!(current.updated_at, cart.updated_at);
    assert_eq!(
        current.line_items[0].updated_at,
        cart.line_items[0].updated_at
    );
}
