use super::*;

async fn test_catalog_service_with_bulky_profile(
    db: &sea_orm::DatabaseConnection,
    tenant_id: Uuid,
) -> CatalogService {
    let owner = Arc::new(crate::ShippingProfileService::new(db.clone()));
    owner
        .create_shipping_profile(
            tenant_id,
            crate::dto::CreateShippingProfileInput {
                slug: "bulky".into(),
                translations: vec![crate::dto::ShippingProfileTranslationInput {
                    locale: "en".into(),
                    name: "Bulky".into(),
                    description: None,
                }],
                metadata: json!({}),
            },
        )
        .await
        .expect("shipping profile should be registered with its owner");
    test_catalog_service(db.clone()).with_shipping_profile_port(owner)
}

#[tokio::test]
async fn store_shipping_options_transport_filters_channel_hidden_options() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    seed_store_tenant_context(&db, tenant_id).await;
    let tenant = TenantContext {
        id: tenant_id,
        name: "Store Test Tenant".to_string(),
        slug: format!("store-test-{tenant_id}"),
        domain: None,
        settings: json!({}),
        default_locale: "en".to_string(),
        is_active: true,
    };
    let fulfillment = FulfillmentService::new(db.clone());
    let visible_option = fulfillment
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "Visible Shipping".to_string(),
                }],
                currency_code: "eur".to_string(),
                amount: Decimal::from_str("9.99").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: None,
                metadata: json!({}),
            },
        )
        .await
        .expect("visible shipping option should be created");
    fulfillment
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "Hidden Shipping".to_string(),
                }],
                currency_code: "eur".to_string(),
                amount: Decimal::from_str("19.99").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: None,
                metadata: json!({
                    "channel_visibility": {
                        "allowed_channel_slugs": ["mobile-app"]
                    }
                }),
            },
        )
        .await
        .expect("hidden shipping option should be created");

    let mut channel = sample_channel_context("web-store");
    channel.tenant_id = tenant_id;
    seed_channel_binding(&db, &channel, MODULE_SLUG, true).await;
    let app =
        commerce_transport_router_with_context(test_app_context(db), tenant, None, Some(channel));

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/store/shipping-options?currency_code=eur&locale=de")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("shipping options request should succeed");
    assert_eq!(response.status(), StatusCode::OK);

    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("shipping options body should read");
    let json: serde_json::Value =
        serde_json::from_slice(&body).expect("shipping options response should be JSON");
    let options = json
        .as_array()
        .expect("shipping options should be an array");
    assert_eq!(options.len(), 1);
    assert_eq!(options[0]["id"], json!(visible_option.id));
}

#[tokio::test]
async fn store_shipping_options_transport_filters_incompatible_shipping_profiles() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let channel_id = Uuid::new_v4();
    seed_store_tenant_context(&db, tenant_id).await;
    let tenant = TenantContext {
        id: tenant_id,
        name: "Store Test Tenant".to_string(),
        slug: format!("store-test-{tenant_id}"),
        domain: None,
        settings: json!({}),
        default_locale: "en".to_string(),
        is_active: true,
    };

    let catalog = test_catalog_service_with_bulky_profile(&db, tenant_id).await;
    let mut product_input = storefront_product_input();
    product_input.shipping_profile_slug = Some("bulky".into());
    let created = catalog
        .create_product(tenant_id, actor_id, product_input)
        .await
        .expect("product should be created");
    let published = catalog
        .publish_product(tenant_id, actor_id, created.id)
        .await
        .expect("product should be published");
    let variant = published
        .variants
        .first()
        .expect("published product should include variant");

    let fulfillment = FulfillmentService::new(db.clone());
    fulfillment
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "Default Shipping".to_string(),
                }],
                currency_code: "eur".to_string(),
                amount: Decimal::from_str("9.99").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: Some(vec!["default".to_string()]),
                metadata: json!({
                    "shipping_profiles": {
                        "allowed_slugs": ["default"]
                    }
                }),
            },
        )
        .await
        .expect("default shipping option should be created");
    let bulky_option = fulfillment
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "Bulky Freight".to_string(),
                }],
                currency_code: "eur".to_string(),
                amount: Decimal::from_str("29.99").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: Some(vec!["bulky".to_string()]),
                metadata: json!({
                    "shipping_profiles": {
                        "allowed_slugs": ["bulky"]
                    }
                }),
            },
        )
        .await
        .expect("bulky shipping option should be created");

    let cart_service =
        crate::graphql_runtime::native_cart_shipping_runtime(db.clone()).cart_service(db.clone());
    let (metadata, guest_cart_token) = rustok_cart::prepare_guest_cart_metadata(
        None,
        json!({ "source": "store-shipping-profile-filter" }),
    );
    let cart = cart_service
        .create_cart_with_channel(
            tenant_id,
            CreateCartInput {
                customer_id: None,
                email: Some("buyer@example.com".to_string()),
                region_id: None,
                country_code: Some("de".to_string()),
                locale_code: Some("de".to_string()),
                selected_shipping_option_id: None,
                currency_code: "eur".to_string(),
                metadata,
            },
            Some(channel_id),
            Some("web-store".to_string()),
        )
        .await
        .expect("cart should be created");
    cart_service
        .add_line_item(
            tenant_id,
            cart.id,
            AddCartLineItemInput {
                product_id: Some(published.id),
                variant_id: Some(variant.id),
                fulfillment_requirement: CartLineFulfillmentRequirement::Physical,
                shipping_profile_slug: Some("bulky".to_string()),
                sku: variant.sku.clone(),
                title: variant.title.clone(),
                quantity: 1,
                unit_price: Decimal::from_str("19.99").expect("valid decimal"),
                metadata: json!({ "slot": 1 }),
            },
        )
        .await
        .expect("line item should be added");

    let mut channel = sample_channel_context("web-store");
    channel.id = channel_id;
    channel.tenant_id = tenant_id;
    seed_channel_binding(&db, &channel, MODULE_SLUG, true).await;
    let app =
        commerce_transport_router_with_context(test_app_context(db), tenant, None, Some(channel))
            .with_guest_cart_token(guest_cart_token.expect("guest cart token should be issued"));

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!(
                    "/store/shipping-options?cart_id={}&currency_code=eur&locale=de",
                    cart.id
                ))
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("shipping options request should succeed");
    assert_eq!(response.status(), StatusCode::OK);

    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("shipping options body should read");
    let json: serde_json::Value =
        serde_json::from_slice(&body).expect("shipping options response should be JSON");
    let options = json
        .as_array()
        .expect("shipping options should be an array");
    assert_eq!(options.len(), 1);
    assert_eq!(options[0]["id"], json!(bulky_option.id));
    assert_eq!(
        options[0]["allowed_shipping_profile_slugs"],
        json!(["bulky"])
    );
}

#[tokio::test]
async fn store_update_cart_context_rejects_incompatible_shipping_profile_option() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let channel_id = Uuid::new_v4();
    seed_store_tenant_context(&db, tenant_id).await;
    let tenant = TenantContext {
        id: tenant_id,
        name: "Store Test Tenant".to_string(),
        slug: format!("store-test-{tenant_id}"),
        domain: None,
        settings: json!({}),
        default_locale: "en".to_string(),
        is_active: true,
    };

    let catalog = test_catalog_service_with_bulky_profile(&db, tenant_id).await;
    let mut product_input = storefront_product_input();
    product_input.shipping_profile_slug = Some("bulky".into());
    let created = catalog
        .create_product(tenant_id, actor_id, product_input)
        .await
        .expect("product should be created");
    let published = catalog
        .publish_product(tenant_id, actor_id, created.id)
        .await
        .expect("product should be published");
    let variant = published
        .variants
        .first()
        .expect("published product should include variant");

    let incompatible_option = FulfillmentService::new(db.clone())
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "Default Shipping".to_string(),
                }],
                currency_code: "eur".to_string(),
                amount: Decimal::from_str("9.99").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: Some(vec!["default".to_string()]),
                metadata: json!({
                    "shipping_profiles": {
                        "allowed_slugs": ["default"]
                    }
                }),
            },
        )
        .await
        .expect("shipping option should be created");

    let cart_service =
        crate::graphql_runtime::native_cart_shipping_runtime(db.clone()).cart_service(db.clone());
    let (metadata, guest_cart_token) = rustok_cart::prepare_guest_cart_metadata(
        None,
        json!({ "source": "store-shipping-profile-update" }),
    );
    let cart = cart_service
        .create_cart_with_channel(
            tenant_id,
            CreateCartInput {
                customer_id: None,
                email: Some("buyer@example.com".to_string()),
                region_id: None,
                country_code: Some("de".to_string()),
                locale_code: Some("de".to_string()),
                selected_shipping_option_id: None,
                currency_code: "eur".to_string(),
                metadata,
            },
            Some(channel_id),
            Some("web-store".to_string()),
        )
        .await
        .expect("cart should be created");
    cart_service
        .add_line_item(
            tenant_id,
            cart.id,
            AddCartLineItemInput {
                product_id: Some(published.id),
                variant_id: Some(variant.id),
                fulfillment_requirement: CartLineFulfillmentRequirement::Physical,
                shipping_profile_slug: Some("bulky".to_string()),
                sku: variant.sku.clone(),
                title: variant.title.clone(),
                quantity: 1,
                unit_price: Decimal::from_str("19.99").expect("valid decimal"),
                metadata: json!({ "slot": 1 }),
            },
        )
        .await
        .expect("line item should be added");

    let mut channel = sample_channel_context("web-store");
    channel.id = channel_id;
    channel.tenant_id = tenant_id;
    seed_channel_binding(&db, &channel, MODULE_SLUG, true).await;
    let app =
        commerce_transport_router_with_context(test_app_context(db), tenant, None, Some(channel))
            .with_guest_cart_token(guest_cart_token.expect("guest cart token should be issued"));

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/store/carts/{}", cart.id))
                .header("content-type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::from(
                    json!({
                        "selected_shipping_option_id": incompatible_option.id
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("update cart request should complete");

    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("update cart body should read");
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "unexpected update cart body: {}",
        String::from_utf8_lossy(&body)
    );
    let error_response: serde_json::Value =
        serde_json::from_slice(&body).expect("error response should be JSON");
    assert_eq!(error_response["code"], json!("commerce_store_invalid"));
}

#[tokio::test]
async fn store_shipping_options_transport_uses_cart_context_currency_over_query_drift() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    seed_store_tenant_context(&db, tenant_id).await;
    let tenant = TenantContext {
        id: tenant_id,
        name: "Store Test Tenant".to_string(),
        slug: format!("store-test-{tenant_id}"),
        domain: None,
        settings: json!({}),
        default_locale: "en".to_string(),
        is_active: true,
    };
    let fulfillment = FulfillmentService::new(db.clone());
    let eur_option = fulfillment
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "EU Standard".to_string(),
                }],
                currency_code: "eur".to_string(),
                amount: Decimal::from_str("9.99").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: None,
                metadata: json!({ "source": "store-shipping-options-eur" }),
            },
        )
        .await
        .expect("EUR shipping option should be created");
    let usd_option = fulfillment
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "US Express".to_string(),
                }],
                currency_code: "usd".to_string(),
                amount: Decimal::from_str("19.99").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: None,
                metadata: json!({ "source": "store-shipping-options-usd" }),
            },
        )
        .await
        .expect("USD shipping option should be created");
    let region = RegionService::new(db.clone())
        .create_region(
            tenant_id,
            CreateRegionInput {
                translations: vec![RegionTranslationInput {
                    locale: "en".into(),
                    name: "Europe".into(),
                }],
                currency_code: "EUR".into(),
                tax_provider_id: None,
                tax_rate: Decimal::ZERO,
                tax_included: false,
                country_tax_policies: None,
                countries: vec!["DE".into()],
                metadata: json!({}),
            },
        )
        .await
        .unwrap();
    let mut runtime = test_app_context(db.clone());
    runtime.region_read_port = None;
    let missing = commerce_transport_router(runtime, tenant.clone());
    let app = commerce_transport_router(test_app_context(db), tenant);
    let list = |filter: String| {
        Request::builder()
            .uri(format!("/store/shipping-options?{filter}"))
            .header("X-Tenant-ID", tenant_id.to_string())
            .body(Body::empty())
            .unwrap()
    };
    let regional_filter = format!("region_id={}", region.id);
    let refused = missing
        .clone()
        .oneshot(list(regional_filter.clone()))
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
    let unscoped = missing
        .oneshot(list("currency_code=EUR".into()))
        .await
        .unwrap();
    assert_eq!(unscoped.status(), StatusCode::OK);
    let regional = app.clone().oneshot(list(regional_filter)).await.unwrap();
    assert_eq!(regional.status(), StatusCode::OK);
    let regional: serde_json::Value =
        serde_json::from_slice(&to_bytes(regional.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(regional.as_array().unwrap().len(), 1);
    assert_eq!(regional[0]["id"], json!(eur_option.id));

    let create_cart_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/store/carts")
                .header("content-type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::from(
                    json!({
                        "email": "buyer@example.com",
                        "currency_code": "eur",
                        "locale": "de"
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("create cart request should succeed");
    assert_eq!(create_cart_response.status(), StatusCode::CREATED);
    let create_cart_body = to_bytes(create_cart_response.into_body(), usize::MAX)
        .await
        .expect("create cart body should read");
    let created_cart: serde_json::Value =
        serde_json::from_slice(&create_cart_body).expect("create cart response should be JSON");
    let cart_id = created_cart["cart"]["id"]
        .as_str()
        .expect("cart id should be returned");

    let shipping_options_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!(
                    "/store/shipping-options?cart_id={cart_id}&currency_code=usd"
                ))
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("shipping options request should succeed");
    let status = shipping_options_response.status();
    let body = to_bytes(shipping_options_response.into_body(), usize::MAX)
        .await
        .expect("shipping options body should read");
    assert_eq!(
        status,
        StatusCode::OK,
        "unexpected shipping options body: {}",
        String::from_utf8_lossy(&body)
    );

    let shipping_options: serde_json::Value =
        serde_json::from_slice(&body).expect("shipping options response should be JSON");
    let options = shipping_options
        .as_array()
        .expect("shipping options should be an array");
    assert_eq!(options.len(), 1, "cart context should override query drift");
    assert_eq!(options[0]["id"], json!(eur_option.id));
    assert_eq!(options[0]["currency_code"], json!("EUR"));
    assert_ne!(options[0]["id"], json!(usd_option.id));
}

#[tokio::test]
async fn store_shipping_options_transport_rejects_customer_owned_cart_for_foreign_customer() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    let owner_user_id = Uuid::new_v4();
    let other_user_id = Uuid::new_v4();
    seed_store_tenant_context(&db, tenant_id).await;
    let tenant = TenantContext {
        id: tenant_id,
        name: "Store Test Tenant".to_string(),
        slug: format!("store-test-{tenant_id}"),
        domain: None,
        settings: json!({}),
        default_locale: "en".to_string(),
        is_active: true,
    };
    let owner_auth = AuthContext {
        user_id: owner_user_id,
        session_id: Uuid::new_v4(),
        tenant_id,
        permissions: vec![],
        client_id: None,
        scopes: vec![],
        grant_type: "direct".to_string(),
    };
    let other_auth = AuthContext {
        user_id: other_user_id,
        session_id: Uuid::new_v4(),
        tenant_id,
        permissions: vec![],
        client_id: None,
        scopes: vec![],
        grant_type: "direct".to_string(),
    };
    create_customer_for_user(&db, tenant_id, owner_user_id, "owner@example.com").await;
    create_customer_for_user(&db, tenant_id, other_user_id, "other@example.com").await;

    let owner_app = commerce_transport_router_with_auth(
        test_app_context(db.clone()),
        tenant.clone(),
        Some(owner_auth),
    );
    let other_app =
        commerce_transport_router_with_auth(test_app_context(db), tenant, Some(other_auth));

    let create_cart_response = owner_app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/store/carts")
                .header("content-type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::from(
                    json!({
                        "email": "owner@example.com",
                        "currency_code": "eur",
                        "locale": "de"
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("create cart request should succeed");
    assert_eq!(create_cart_response.status(), StatusCode::CREATED);
    let create_cart_body = to_bytes(create_cart_response.into_body(), usize::MAX)
        .await
        .expect("create cart body should read");
    let created_cart: serde_json::Value =
        serde_json::from_slice(&create_cart_body).expect("create cart response should be JSON");
    let cart_id = created_cart["cart"]["id"]
        .as_str()
        .expect("cart id should be returned");

    let shipping_options_response = other_app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/store/shipping-options?cart_id={cart_id}"))
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("shipping options request should complete");
    let status = shipping_options_response.status();
    let body = to_bytes(shipping_options_response.into_body(), usize::MAX)
        .await
        .expect("shipping options body should read");
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "unexpected shipping options body: {}",
        String::from_utf8_lossy(&body)
    );
}
#[tokio::test]
async fn store_shipping_options_uses_saved_channel_id_instead_of_page_and_denies_closed_channel() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    seed_store_tenant_context(&db, tenant_id).await;
    let tenant = TenantContext {
        id: tenant_id,
        name: "Store Test Tenant".into(),
        slug: format!("store-test-{tenant_id}"),
        domain: None,
        settings: json!({}),
        default_locale: "en".into(),
        is_active: true,
    };
    let mut saved = sample_channel_context("saved-cart");
    saved.tenant_id = tenant_id;
    let mut page = sample_channel_context("current-page");
    page.tenant_id = tenant_id;
    for channel in [&saved, &page] {
        seed_channel_binding(&db, channel, MODULE_SLUG, true).await;
    }
    let fulfillment = FulfillmentService::new(db.clone());
    let mut options = Vec::new();
    for slug in ["saved-cart", "current-page"] {
        options.push(
            fulfillment
                .create_shipping_option(
                    tenant_id,
                    CreateShippingOptionInput {
                        translations: vec![ShippingOptionTranslationInput {
                            locale: "en".into(),
                            name: slug.into(),
                        }],
                        currency_code: "eur".into(),
                        amount: Decimal::ONE,
                        provider_id: None,
                        allowed_shipping_profile_slugs: None,
                        metadata: json!({"channel_visibility": {"allowed_channel_slugs": [slug]}}),
                    },
                )
                .await
                .unwrap(),
        );
    }
    let (metadata, token) = rustok_cart::prepare_guest_cart_metadata(None, json!({}));
    let cart = crate::graphql_runtime::native_cart_shipping_runtime(db.clone())
        .cart_service(db.clone())
        .create_cart_with_channel(
            tenant_id,
            CreateCartInput {
                customer_id: None,
                email: None,
                region_id: None,
                country_code: None,
                locale_code: Some("en".into()),
                selected_shipping_option_id: None,
                currency_code: "eur".into(),
                metadata,
            },
            Some(saved.id),
            None,
        )
        .await
        .unwrap();
    assert!(cart.channel_slug.is_none());
    let catalog = test_catalog_service(db.clone());
    let actor = Uuid::new_v4();
    let mut input = storefront_product_input();
    input.variants[0].inventory_quantity = 5;
    let product = catalog
        .create_product(tenant_id, actor, input)
        .await
        .unwrap();
    let product = catalog
        .publish_product(tenant_id, actor, product.id)
        .await
        .unwrap();
    let product_id = product.id;
    let variant_id = product.variants[0].id;
    set_stock_location_channel_visibility(&db, tenant_id, &["saved-cart"]).await;

    let app = commerce_transport_router_with_context(
        test_app_context(db.clone()),
        tenant.clone(),
        None,
        Some(page.clone()),
    )
    .with_guest_cart_token(token.clone().expect("guest cart capability"));
    let list = |with_cart: bool| {
        let uri = if with_cart {
            format!(
                "/store/shipping-options?currency_code=eur&cart_id={}",
                cart.id
            )
        } else {
            "/store/shipping-options?currency_code=eur".into()
        };
        app.clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
    };
    for (with_cart, option) in [(true, &options[0]), (false, &options[1])] {
        let response = list(with_cart).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let rows: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(rows[0]["id"], json!(option.id));
    }
    struct FailingOptionList {
        owner: Arc<dyn rustok_fulfillment_ports::ShippingOptionReadPort>,
    }

    #[async_trait::async_trait]
    impl rustok_fulfillment_ports::ShippingOptionReadPort for FailingOptionList {
        async fn list_shipping_option_projections(
            &self,
            context: rustok_api::PortContext,
            _: rustok_fulfillment_ports::ListShippingOptionProjectionsRequest,
        ) -> Result<Vec<rustok_fulfillment_ports::ShippingOptionResponse>, rustok_api::PortError>
        {
            assert_eq!(context.channel.as_deref(), Some("saved-cart"));
            Err(rustok_api::PortError::unavailable(
                "test.options_unavailable",
                "unavailable",
            ))
        }

        async fn read_shipping_option_projection(
            &self,
            context: rustok_api::PortContext,
            request: rustok_fulfillment_ports::ReadShippingOptionProjectionRequest,
        ) -> Result<rustok_fulfillment_ports::ShippingOptionResponse, rustok_api::PortError>
        {
            self.owner
                .read_shipping_option_projection(context, request)
                .await
        }
    }
    let mut unavailable = test_app_context(db.clone());
    unavailable.shipping_option_read_runtime =
        crate::graphql_runtime::CommerceShippingOptionReadRuntime::new(
            Arc::new(FailingOptionList {
                owner: rustok_fulfillment::in_process_shipping_option_read_port(db.clone()),
            }),
            rustok_fulfillment::in_process_shipping_option_admin_read_port(db.clone()),
        );
    let host = rustok_api::HostRuntimeContext::new(db.clone()).with_shared_value(
        rustok_channel::in_process_stored_channel_admission_port(db.clone()),
    );
    let native_failing_host = host
        .clone()
        .with_shared_value(unavailable.shipping_option_read_runtime.clone());
    let native_host = host.with_shared_value(
        crate::graphql_runtime::CommerceShippingOptionReadRuntime::in_process(db.clone()),
    );
    let native_context = || {
        rustok_api::PortContext::new(
            tenant_id.to_string(),
            rustok_api::PortActor::service("cart-storefront-test"),
            "en",
            "native-shipping-fixture",
        )
        .with_channel("current-page")
        .with_deadline(std::time::Duration::from_secs(2))
        .with_idempotency_key("native-shipping-fixture")
    };
    let event_bus = unavailable.event_bus();
    let product = unavailable.product_catalog_read_runtime();
    let native_workflow = crate::storefront_cart_runtime::StorefrontCartRuntime::new(
        product.read_port(),
        rustok_pricing::in_process_pricing_read_port(
            db.clone(),
            event_bus.clone(),
            product,
            Some(rustok_pricing::PricingChannelRuntime::from(
                rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
            )),
            Some(rustok_region::in_process_region_read_port(db.clone())),
        ),
        crate::graphql_runtime::native_cart_shipping_runtime(db.clone())
            .storefront_port(db.clone()),
        rustok_inventory::in_process_inventory_reservation_port(
            crate::services::context::embedded_inventory_product_reference(&db.clone()),
            db.clone(),
            event_bus,
        ),
    );
    let native_command = crate::storefront_cart_runtime::StorefrontCartAddCommand {
        cart_id: cart.id,
        variant_id,
        expected_product_id: Some(product_id),
        quantity: 1,
        expected_context: None,
        expected_locale: None,
        metadata: json!({}),
    };
    let failure = rustok_cart::with_guest_cart_request_scope(
        token.clone(),
        native_workflow.add_line_item_with_shipping_response(
            &native_failing_host,
            native_context(),
            None,
            "en",
            native_command.clone(),
        ),
    )
    .await
    .expect_err("selected Fulfillment failure must precede the native write");
    assert_eq!(failure.code, "test.options_unavailable");
    assert!(
        crate::graphql_runtime::native_cart_shipping_runtime(db.clone())
            .cart_service(db.clone())
            .get_cart(tenant_id, cart.id)
            .await
            .unwrap()
            .line_items
            .is_empty()
    );

    let failing_app = commerce_transport_router_with_context(unavailable, tenant, None, Some(page))
        .with_guest_cart_token(token.clone().expect("guest cart capability"));
    let line_mutation = |method: &str, line: Option<Uuid>, quantity: i32| {
        let mut uri = format!("/store/carts/{}/line-items", cart.id);
        let body = if let Some(id) = line {
            uri.push_str(&format!("/{id}"));
            json!({"quantity": quantity})
        } else {
            json!({"variant_id": variant_id, "quantity": quantity})
        };
        Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let cart_owner =
        crate::graphql_runtime::native_cart_shipping_runtime(db.clone()).cart_service(db.clone());
    let failure = failing_app
        .clone()
        .oneshot(line_mutation("POST", None, 1))
        .await
        .unwrap();
    assert_eq!(failure.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(
        cart_owner
            .get_cart(tenant_id, cart.id)
            .await
            .unwrap()
            .line_items
            .is_empty()
    );

    let response = app
        .clone()
        .oneshot(line_mutation("POST", None, 1))
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let added: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let line_id: Uuid = serde_json::from_value(added["line_items"][0]["id"].clone()).unwrap();
    let assert_saved_option = |response: &serde_json::Value| {
        let quotes = response["delivery_groups"][0]["available_shipping_options"]
            .as_array()
            .unwrap();
        assert_eq!(quotes.len(), 1);
        assert_eq!(quotes[0]["id"], json!(options[0].id));
    };
    assert_saved_option(&added);

    let owner_projection = cart_owner.get_cart(tenant_id, cart.id).await.unwrap();
    let native = crate::storefront_cart_runtime::enrich_native_cart_shipping(
        &native_host,
        native_context(),
        owner_projection,
        "en",
    )
    .await
    .unwrap();
    let quotes = &native.delivery_groups[0].available_shipping_options;
    assert_eq!(quotes.len(), 1);
    assert_eq!(quotes[0].id, options[0].id);

    let failure = failing_app
        .clone()
        .oneshot(line_mutation("POST", Some(line_id), 2))
        .await
        .unwrap();
    assert_eq!(failure.status(), StatusCode::SERVICE_UNAVAILABLE);
    let saved_cart = cart_owner.get_cart(tenant_id, cart.id).await.unwrap();
    assert_eq!(saved_cart.line_items[0].quantity, 1);

    let response = app
        .clone()
        .oneshot(line_mutation("POST", Some(line_id), 2))
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let updated: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(updated["line_items"][0]["quantity"], 2);
    assert_saved_option(&updated);

    let read_cart = || {
        app.clone().oneshot(
            Request::builder()
                .uri(format!("/store/carts/{}", cart.id))
                .body(Body::empty())
                .unwrap(),
        )
    };
    let response = read_cart().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let quotes = json["delivery_groups"][0]["available_shipping_options"]
        .as_array()
        .expect("delivery quotes");
    assert_eq!(quotes.len(), 1);
    assert_eq!(quotes[0]["id"], json!(options[0].id));

    let update_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/store/carts/{}", cart.id))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"selected_shipping_option_id": options[0].id}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = update_response.status();
    let body = to_bytes(update_response.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let updated: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let group = &updated["cart"]["delivery_groups"][0];
    assert_eq!(group["selected_shipping_option_id"], json!(options[0].id));
    let quotes = group["available_shipping_options"].as_array().unwrap();
    assert_eq!(quotes.len(), 1);
    assert_eq!(quotes[0]["id"], json!(options[0].id));

    let response = failing_app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/store/carts/{}", cart.id))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"email": "not-saved@example.com"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let error: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(error["code"], "commerce_store_shipping_unavailable");
    let persisted = crate::graphql_runtime::native_cart_shipping_runtime(db.clone())
        .cart_service(db.clone())
        .get_cart(tenant_id, cart.id)
        .await
        .unwrap();
    assert!(
        persisted.email.is_none(),
        "no Cart write after a failed option read"
    );

    let saved_cart = rustok_cart::with_guest_cart_request_scope(
        token,
        native_workflow.add_line_item_with_shipping_response(
            &native_host,
            native_context(),
            None,
            "en",
            native_command,
        ),
    )
    .await
    .unwrap();
    let quotes = &saved_cart.delivery_groups[0].available_shipping_options;
    assert_eq!(quotes.len(), 1);
    assert_eq!(quotes[0].id, options[0].id);
    let second = saved_cart
        .line_items
        .iter()
        .find(|item| item.id != line_id)
        .unwrap()
        .id;
    let failure = failing_app
        .clone()
        .oneshot(line_mutation("DELETE", Some(second), 0))
        .await
        .unwrap();
    assert_eq!(failure.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        cart_owner
            .get_cart(tenant_id, cart.id)
            .await
            .unwrap()
            .line_items
            .len(),
        2
    );
    let response = app
        .clone()
        .oneshot(line_mutation("DELETE", Some(second), 0))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let removed: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_saved_option(&removed);

    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "UPDATE channel_module_bindings SET is_enabled = 0 WHERE channel_id = ? AND module_slug = 'commerce'",
        [saved.id.into()],
    ))
    .await
    .unwrap();
    let response = list(true).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let failure: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(failure["code"], "commerce_store_shipping_channel_denied");
    assert_eq!(read_cart().await.unwrap().status(), StatusCode::FORBIDDEN);
    let owner_projection = cart_owner.get_cart(tenant_id, cart.id).await.unwrap();
    let failure = crate::storefront_cart_runtime::enrich_native_cart_shipping(
        &native_failing_host,
        native_context(),
        owner_projection,
        "en",
    )
    .await
    .expect_err("closed saved channel is rejected before the shipping option read");
    assert_eq!(failure.kind, rustok_api::PortErrorKind::Forbidden);

    // Removing the last physical item still works while shipping is unavailable.
    let response = failing_app
        .oneshot(line_mutation("DELETE", Some(line_id), 0))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let empty: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(empty["delivery_groups"], json!([]));
    let empty = crate::storefront_cart_runtime::enrich_native_cart_shipping(
        &rustok_api::HostRuntimeContext::new(db.clone()),
        native_context(),
        cart_owner.get_cart(tenant_id, cart.id).await.unwrap(),
        "en",
    )
    .await
    .unwrap();
    assert!(empty.delivery_groups.is_empty());
}
