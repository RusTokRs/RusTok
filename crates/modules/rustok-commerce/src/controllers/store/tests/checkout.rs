use super::*;

#[tokio::test]
async fn store_payment_collection_transport_reuses_active_collection_and_preserves_cart_context_metadata()
 {
    let db = setup_test_db().await;
    support::ensure_commerce_schema_with_outbox(&db).await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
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
    let mut product_input = storefront_product_input();
    product_input.variants[0].inventory_quantity = 5;
    let catalog = test_catalog_service(db.clone());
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
        .expect("published product must include variant");
    let app = commerce_transport_router(test_app_context(db.clone()), tenant);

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
    let create_cart_body = to_bytes(create_cart_response.into_body(), usize::MAX)
        .await
        .expect("create cart body should read");
    let created_cart: serde_json::Value =
        serde_json::from_slice(&create_cart_body).expect("create cart response should be JSON");
    let cart_id = created_cart["cart"]["id"]
        .as_str()
        .expect("cart id should be returned");
    let shipping_option = FulfillmentService::new(db.clone())
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "Standard".to_string(),
                }],
                currency_code: "eur".to_string(),
                amount: Decimal::from_str("9.99").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: None,
                metadata: json!({ "source": "transport-checkout-test-shipping-option" }),
            },
        )
        .await
        .expect("shipping option should be created");
    let update_cart_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/store/carts/{cart_id}"))
                .header("content-type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::from(
                    json!({
                        "selected_shipping_option_id": shipping_option.id
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("update cart request should succeed");
    assert_eq!(update_cart_response.status(), StatusCode::OK);

    let add_line_item_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/store/carts/{cart_id}/line-items"))
                .header("content-type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::from(
                    json!({
                        "variant_id": variant.id,
                        "quantity": 1,
                        "metadata": { "source": "transport-payment-test-line-item" }
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("add line item request should succeed");
    assert_eq!(add_line_item_response.status(), StatusCode::OK);

    let create_collection_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/store/payment-collections")
                .header("content-type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .header("x-medusa-locale", "de")
                .body(Body::from(
                    json!({
                        "cart_id": cart_id,
                        "metadata": { "source": "transport-payment-test" }
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("create payment collection request should succeed");
    let create_collection_status = create_collection_response.status();
    let create_collection_body = to_bytes(create_collection_response.into_body(), usize::MAX)
        .await
        .expect("payment collection body should read");
    assert_eq!(
        create_collection_status,
        StatusCode::CREATED,
        "unexpected payment collection body: {}",
        String::from_utf8_lossy(&create_collection_body)
    );

    let first_collection: serde_json::Value = serde_json::from_slice(&create_collection_body)
        .expect("payment collection response should be JSON");
    assert_eq!(first_collection["status"], json!("pending"));
    assert_eq!(first_collection["currency_code"], json!("EUR"));
    assert_eq!(
        first_collection["metadata"]["source"],
        json!("transport-payment-test")
    );
    assert_eq!(
        first_collection["metadata"]["cart_context"]["locale"],
        json!("de")
    );
    assert_eq!(
        first_collection["metadata"]["cart_context"]["currency_code"],
        json!("EUR")
    );
    assert_eq!(
        first_collection["metadata"]["cart_context"]["email"],
        json!("buyer@example.com")
    );

    let reuse_collection_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/store/payment-collections")
                .header("content-type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .header("x-medusa-locale", "de")
                .body(Body::from(
                    json!({
                        "cart_id": cart_id,
                        "metadata": { "source": "transport-payment-test-retry" }
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("retry payment collection request should succeed");
    let reuse_collection_status = reuse_collection_response.status();
    let reuse_collection_body = to_bytes(reuse_collection_response.into_body(), usize::MAX)
        .await
        .expect("reused payment collection body should read");
    assert_eq!(
        reuse_collection_status,
        StatusCode::OK,
        "unexpected reused payment collection body: {}",
        String::from_utf8_lossy(&reuse_collection_body)
    );

    let reused_collection: serde_json::Value = serde_json::from_slice(&reuse_collection_body)
        .expect("reused payment collection response should be JSON");
    assert_eq!(reused_collection["id"], first_collection["id"]);
    assert_eq!(reused_collection["metadata"], first_collection["metadata"]);
}

#[tokio::test]
async fn store_checkout_transport_end_to_end_preserves_updated_cart_context() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema_with_outbox(&db).await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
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
    let region = RegionService::new(db.clone())
        .create_region(
            tenant_id,
            CreateRegionInput {
                translations: vec![RegionTranslationInput {
                    locale: "en".to_string(),
                    name: "Europe".to_string(),
                }],
                currency_code: "eur".to_string(),
                tax_provider_id: None,
                tax_rate: Decimal::from_str("20.00").expect("valid decimal"),
                tax_included: true,
                country_tax_policies: None,
                countries: vec!["de".to_string()],
                metadata: json!({ "source": "store-checkout-flow-region" }),
            },
        )
        .await
        .expect("region should be created");
    let shipping_option = FulfillmentService::new(db.clone())
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "Standard".to_string(),
                }],
                currency_code: "eur".to_string(),
                amount: Decimal::from_str("9.99").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: None,
                metadata: json!({ "source": "store-checkout-flow-shipping-option" }),
            },
        )
        .await
        .expect("shipping option should be created");
    let mut product_input = storefront_product_input();
    product_input.variants[0].inventory_quantity = 5;
    let catalog = test_catalog_service(db.clone());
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
        .expect("published product must include variant");
    let app = commerce_transport_router(test_app_context(db.clone()), tenant.clone());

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
                        "locale": "en"
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("create cart request should succeed");
    assert_eq!(create_cart_response.status(), StatusCode::CREATED);
    let token = create_cart_response.headers()[rustok_cart::GUEST_CART_TOKEN_HEADER]
        .to_str()
        .expect("guest cart token")
        .to_owned();
    let create_cart_body = to_bytes(create_cart_response.into_body(), usize::MAX)
        .await
        .expect("create cart body should read");
    let created_cart: serde_json::Value =
        serde_json::from_slice(&create_cart_body).expect("create cart response should be JSON");
    let cart_id = created_cart["cart"]["id"]
        .as_str()
        .expect("cart id should be returned");

    let update_cart_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/store/carts/{cart_id}"))
                .header("content-type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::from(
                    json!({
                        "email": "checkout@example.com",
                        "region_id": region.id,
                        "country_code": "de",
                        "locale": "de",
                        "selected_shipping_option_id": shipping_option.id
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("update cart request should succeed");
    let update_cart_status = update_cart_response.status();
    let update_cart_body = to_bytes(update_cart_response.into_body(), usize::MAX)
        .await
        .expect("update cart body should read");
    assert_eq!(
        update_cart_status,
        StatusCode::OK,
        "unexpected update cart body: {}",
        String::from_utf8_lossy(&update_cart_body)
    );
    let updated_cart: serde_json::Value =
        serde_json::from_slice(&update_cart_body).expect("update cart response should be JSON");
    assert_eq!(updated_cart["cart"]["email"], json!("checkout@example.com"));
    assert_eq!(updated_cart["cart"]["country_code"], json!("DE"));
    assert_eq!(updated_cart["cart"]["locale_code"], json!("de"));
    assert_eq!(updated_cart["cart"]["region_id"], json!(region.id));
    assert_eq!(
        updated_cart["cart"]["selected_shipping_option_id"],
        json!(null)
    );
    assert_eq!(updated_cart["context"]["locale"], json!("de"));
    assert_eq!(updated_cart["context"]["region"]["id"], json!(region.id));

    let add_line_item_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/store/carts/{cart_id}/line-items"))
                .header("content-type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::from(
                    json!({
                        "variant_id": variant.id,
                        "quantity": 1,
                        "metadata": { "source": "store-checkout-flow-line-item" }
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("add line item request should succeed");
    assert_eq!(add_line_item_response.status(), StatusCode::OK);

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
    let shipping_options_status = shipping_options_response.status();
    let shipping_options_body = to_bytes(shipping_options_response.into_body(), usize::MAX)
        .await
        .expect("shipping options body should read");
    assert_eq!(
        shipping_options_status,
        StatusCode::OK,
        "unexpected shipping options body: {}",
        String::from_utf8_lossy(&shipping_options_body)
    );
    let shipping_options: serde_json::Value = serde_json::from_slice(&shipping_options_body)
        .expect("shipping options response should be JSON");
    let options = shipping_options
        .as_array()
        .expect("shipping options should be an array");
    assert_eq!(options.len(), 1);
    assert_eq!(options[0]["id"], json!(shipping_option.id));

    let mut runtime_without_inventory = test_app_context(db.clone());
    runtime_without_inventory.checkout_inventory = None;
    let without_inventory = commerce_transport_router(runtime_without_inventory, tenant.clone())
        .with_guest_cart_token(token.clone());
    let mut runtime_without_fulfillment = test_app_context(db.clone());
    runtime_without_fulfillment.fulfillment_execution_port = None;
    let without_fulfillment =
        commerce_transport_router(runtime_without_fulfillment, tenant.clone())
            .with_guest_cart_token(token.clone());
    let mut runtime_without_region = test_app_context(db.clone());
    runtime_without_region.region_read_port = None;
    let without_region =
        commerce_transport_router(runtime_without_region, tenant).with_guest_cart_token(token);
    let payment_request = || {
        Request::builder()
            .method("POST")
            .uri("/store/payment-collections")
            .header("content-type", "application/json")
            .header("X-Tenant-ID", tenant_id.to_string())
            .header("x-medusa-locale", "de")
            .body(Body::from(
                json!({
                    "cart_id": cart_id,
                    "metadata": { "source": "store-checkout-flow-payment" }
                })
                .to_string(),
            ))
            .expect("request")
    };
    let refused_payment = without_region
        .clone()
        .oneshot(payment_request())
        .await
        .expect("missing Region should fail before the Payment command");
    assert_eq!(refused_payment.status(), StatusCode::SERVICE_UNAVAILABLE);

    let payment_collection_response = app
        .clone()
        .oneshot(payment_request())
        .await
        .expect("selected Region should allow creating the payment collection");
    let payment_collection_status = payment_collection_response.status();
    let payment_collection_body = to_bytes(payment_collection_response.into_body(), usize::MAX)
        .await
        .expect("payment collection body should read");
    assert_eq!(
        payment_collection_status,
        StatusCode::CREATED,
        "unexpected payment collection body: {}",
        String::from_utf8_lossy(&payment_collection_body)
    );
    let payment_collection: serde_json::Value = serde_json::from_slice(&payment_collection_body)
        .expect("payment collection response should be JSON");
    assert_eq!(
        payment_collection["metadata"]["cart_context"]["region_id"],
        json!(region.id)
    );
    assert_eq!(
        payment_collection["metadata"]["cart_context"]["country_code"],
        json!("DE")
    );
    assert_eq!(
        payment_collection["metadata"]["cart_context"]["locale"],
        json!("de")
    );
    assert_eq!(
        payment_collection["metadata"]["cart_context"]["selected_shipping_option_id"],
        json!(shipping_option.id)
    );
    assert_eq!(
        payment_collection["metadata"]["cart_context"]["email"],
        json!("checkout@example.com")
    );

    let reused = without_region
        .clone()
        .oneshot(payment_request())
        .await
        .expect("reusing a collection does not require Region");
    assert_eq!(reused.status(), StatusCode::OK);
    let reused: serde_json::Value =
        serde_json::from_slice(&to_bytes(reused.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(reused["id"], payment_collection["id"]);

    let complete_request = || {
        Request::builder()
            .method("POST")
            .uri(format!("/store/carts/{cart_id}/complete"))
            .header("content-type", "application/json")
            .header("idempotency-key", "store-checkout-flow-complete")
            .header("X-Tenant-ID", tenant_id.to_string())
            .body(Body::from(
                json!({
                    "create_fulfillment": false,
                    "metadata": { "source": "store-checkout-flow-complete" }
                })
                .to_string(),
            ))
            .expect("request")
    };
    let refused = without_fulfillment
        .clone()
        .oneshot(complete_request())
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
    let refused = without_inventory
        .clone()
        .oneshot(complete_request())
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
    let still_active = crate::graphql_runtime::native_cart_shipping_runtime(db.clone())
        .cart_service(db.clone())
        .get_cart(tenant_id, Uuid::parse_str(cart_id).unwrap())
        .await
        .unwrap();
    assert_eq!(still_active.status, "active");
    use crate::entities::checkout_operation;
    use sea_orm::EntityTrait;
    assert!(
        checkout_operation::Entity::find()
            .one(&db)
            .await
            .unwrap()
            .is_none()
    );

    let refused = without_region
        .clone()
        .oneshot(complete_request())
        .await
        .expect("missing Region should give an HTTP response");
    assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
    let locked_cart = crate::graphql_runtime::native_cart_shipping_runtime(db.clone())
        .cart_service(db.clone())
        .get_cart(tenant_id, Uuid::parse_str(cart_id).unwrap())
        .await
        .expect("the admitted Cart keeps its atomic checkout lock");
    assert_eq!(locked_cart.status, "checking_out");

    let complete_checkout_response = app
        .clone()
        .oneshot(complete_request())
        .await
        .expect("restoring Region should complete the same checkout");
    let complete_checkout_status = complete_checkout_response.status();
    let complete_checkout_body = to_bytes(complete_checkout_response.into_body(), usize::MAX)
        .await
        .expect("complete checkout body should read");
    assert_eq!(
        complete_checkout_status,
        StatusCode::OK,
        "unexpected complete checkout body: {}",
        String::from_utf8_lossy(&complete_checkout_body)
    );
    let completed: serde_json::Value = serde_json::from_slice(&complete_checkout_body)
        .expect("complete checkout response should be JSON");
    assert_eq!(completed["cart"]["status"], json!("completed"));
    assert_eq!(completed["cart"]["country_code"], json!("DE"));
    assert_eq!(completed["cart"]["locale_code"], json!("de"));
    assert_eq!(completed["cart"]["region_id"], json!(region.id));
    assert_eq!(
        completed["cart"]["selected_shipping_option_id"],
        json!(shipping_option.id)
    );
    assert_eq!(completed["context"]["locale"], json!("de"));
    assert_eq!(completed["context"]["region"]["id"], json!(region.id));
    assert_eq!(completed["order"]["status"], json!("paid"));
    assert_eq!(completed["order"]["tax_included"], json!(true));
    assert_eq!(
        completed["cart"]["tax_total"],
        completed["order"]["tax_total"]
    );
    assert_eq!(
        completed["cart"]["tax_lines"][0]["provider_id"],
        json!("region_default")
    );
    assert_eq!(
        completed["order"]["tax_lines"][0]["provider_id"],
        json!("region_default")
    );
    assert_eq!(
        completed["payment_collection"]["id"],
        payment_collection["id"]
    );
    assert_eq!(completed["payment_collection"]["status"], json!("captured"));
    assert_eq!(
        completed["payment_collection"]["amount"],
        completed["order"]["total_amount"]
    );
    assert!(completed["fulfillment"].is_null());

    let saved_operation = checkout_operation::Entity::find()
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    // A completed no-fulfillment plan still needs exact empty-set evidence.
    let no_owner_replay = without_fulfillment
        .oneshot(complete_request())
        .await
        .unwrap();
    assert_eq!(no_owner_replay.status(), StatusCode::SERVICE_UNAVAILABLE);
    let no_inventory_replay = without_inventory
        .clone()
        .oneshot(complete_request())
        .await
        .unwrap();
    let replay_status = no_inventory_replay.status();
    let replay_body = to_bytes(no_inventory_replay.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(
        replay_status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&replay_body)
    );
    let replayed: serde_json::Value = serde_json::from_slice(&replay_body).unwrap();
    assert_eq!(replayed["order"]["id"], completed["order"]["id"]);
    assert_eq!(
        replayed["payment_collection"]["id"],
        completed["payment_collection"]["id"]
    );

    let (parts, _) = complete_request().into_parts();
    let changed = Request::from_parts(
        parts,
        Body::from(json!({ "create_fulfillment": true }).to_string()),
    );
    let refused = without_inventory.clone().oneshot(changed).await.unwrap();
    assert!(!refused.status().is_success());
    without_inventory.clear_guest_cart_token();
    let no_capability = without_inventory.oneshot(complete_request()).await.unwrap();
    assert_eq!(no_capability.status(), StatusCode::NOT_FOUND);
    let operations = checkout_operation::Entity::find().all(&db).await.unwrap();
    assert_eq!(operations, [saved_operation]);

    // Verify replay with the same Idempotency-Key returns the existing completed order (Defect 2)
    let replay_response = without_region
        .oneshot(complete_request())
        .await
        .expect("completed checkout replay does not require Region");
    let replay_status = replay_response.status();
    let replay_body = to_bytes(replay_response.into_body(), usize::MAX)
        .await
        .expect("replay body should read");
    assert_eq!(
        replay_status,
        StatusCode::OK,
        "unexpected replay body: {}",
        String::from_utf8_lossy(&replay_body)
    );
    let replayed: serde_json::Value =
        serde_json::from_slice(&replay_body).expect("replay response should be JSON");
    assert_eq!(replayed["order"]["id"], completed["order"]["id"]);
    assert_eq!(replayed["cart"]["id"], completed["cart"]["id"]);
    assert_eq!(replayed["order"]["status"], json!("paid"));
}

#[tokio::test]
async fn store_checkout_transport_completes_guest_cart_with_existing_payment_and_no_fulfillment() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema_with_outbox(&db).await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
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
    let auth = AuthContext {
        user_id: actor_id,
        session_id: Uuid::new_v4(),
        tenant_id,
        permissions: vec![Permission::ORDERS_CREATE, Permission::ORDERS_READ],
        client_id: None,
        scopes: vec![],
        grant_type: "direct".to_string(),
    };
    let mut product_input = storefront_product_input();
    product_input.variants[0].inventory_quantity = 5;
    let catalog = test_catalog_service(db.clone());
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
        .expect("published product must include variant");
    let app = commerce_transport_router(test_app_context(db.clone()), tenant.clone());
    let authed_app = commerce_transport_router_with_auth(
        test_app_context(db.clone()),
        tenant.clone(),
        Some(auth),
    );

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
                        "email": "guest@example.com",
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
    let token = create_cart_response.headers()[rustok_cart::GUEST_CART_TOKEN_HEADER]
        .to_str()
        .expect("guest token must be ASCII")
        .to_owned();
    let create_cart_body = to_bytes(create_cart_response.into_body(), usize::MAX)
        .await
        .expect("create cart body should read");
    let created_cart: serde_json::Value =
        serde_json::from_slice(&create_cart_body).expect("create cart response should be JSON");
    let cart_id = created_cart["cart"]["id"]
        .as_str()
        .expect("cart id should be returned");
    let shipping_option = FulfillmentService::new(db.clone())
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "Standard".to_string(),
                }],
                currency_code: "eur".to_string(),
                amount: Decimal::from_str("9.99").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: None,
                metadata: json!({ "source": "transport-checkout-test-shipping-option" }),
            },
        )
        .await
        .expect("shipping option should be created");
    let update_cart_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/store/carts/{cart_id}"))
                .header("content-type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::from(
                    json!({
                        "selected_shipping_option_id": shipping_option.id
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("update cart request should succeed");
    assert_eq!(update_cart_response.status(), StatusCode::OK);

    for missing in ["product", "pricing", "inventory"] {
        let mut selected = test_app_context(db.clone());
        match missing {
            "product" => selected.selected_product_catalog_read_port = None,
            "pricing" => selected.pricing_read_port = None,
            "inventory" => selected.inventory_availability_port = None,
            _ => unreachable!(),
        }
        let refused = commerce_transport_router(selected, tenant.clone())
            .with_guest_cart_token(token.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/store/carts/{cart_id}/line-items"))
                    .header("content-type", "application/json")
                    .header("X-Tenant-ID", tenant_id.to_string())
                    .body(Body::from(
                        json!({"variant_id": variant.id, "quantity": 1}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            refused.status(),
            StatusCode::SERVICE_UNAVAILABLE,
            "{missing}"
        );
        let snapshot = crate::graphql_runtime::native_cart_shipping_runtime(db.clone())
            .cart_service(db.clone())
            .get_cart(tenant_id, Uuid::parse_str(cart_id).unwrap())
            .await
            .unwrap();
        assert!(snapshot.line_items.is_empty(), "{missing}");
    }

    let add_line_item_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/store/carts/{cart_id}/line-items"))
                .header("content-type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::from(
                    json!({
                        "variant_id": variant.id,
                        "quantity": 1,
                        "metadata": { "source": "transport-checkout-test-line-item" }
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("add line item request should succeed");
    assert_eq!(add_line_item_response.status(), StatusCode::OK);

    let payment_collection_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/store/payment-collections")
                .header("content-type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .header("x-medusa-locale", "de")
                .body(Body::from(
                    json!({
                        "cart_id": cart_id,
                        "metadata": { "source": "transport-checkout-test-payment" }
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("create payment collection request should succeed");
    assert_eq!(payment_collection_response.status(), StatusCode::CREATED);

    let complete_checkout_request = || {
        Request::builder()
            .method("POST")
            .uri(format!("/store/carts/{cart_id}/complete"))
            .header("content-type", "application/json")
            .header("idempotency-key", "transport-checkout-test-complete")
            .header("X-Tenant-ID", tenant_id.to_string())
            .body(Body::from(
                json!({
                    "create_fulfillment": false,
                    "metadata": { "source": "transport-checkout-test-complete" }
                })
                .to_string(),
            ))
            .expect("request")
    };
    let mut runtime_without_product = test_app_context(db.clone());
    runtime_without_product.selected_product_catalog_read_port = None;
    let without_product = commerce_transport_router(runtime_without_product, tenant.clone())
        .with_guest_cart_token(token.clone());
    let mut runtime_without_inventory = test_app_context(db.clone());
    runtime_without_inventory.checkout_inventory = None;
    let without_inventory = commerce_transport_router(runtime_without_inventory, tenant.clone())
        .with_guest_cart_token(token.clone());
    let mut runtime_without_pricing = test_app_context(db.clone());
    runtime_without_pricing.pricing_read_port = None;
    let without_pricing =
        commerce_transport_router(runtime_without_pricing, tenant).with_guest_cart_token(token);
    let cart_key = Uuid::parse_str(cart_id).expect("valid cart UUID");
    let carts =
        crate::graphql_runtime::native_cart_shipping_runtime(db.clone()).cart_service(db.clone());
    let before = carts
        .get_cart(tenant_id, cart_key)
        .await
        .expect("read cart");
    // No Product (even with a concrete native runtime still present) or
    // Inventory is allowed to start a fresh staged checkout.
    for missing in [&without_product, &without_inventory] {
        let refused = missing
            .clone()
            .oneshot(complete_checkout_request())
            .await
            .unwrap();
        assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
        let still_active = carts.get_cart(tenant_id, cart_key).await.unwrap();
        assert_eq!(still_active.status, "active");
    }
    use sea_orm::EntityTrait;
    assert!(
        crate::entities::checkout_operation::Entity::find()
            .one(&db)
            .await
            .unwrap()
            .is_none()
    );

    let refused = without_pricing
        .clone()
        .oneshot(complete_checkout_request())
        .await
        .expect("missing Pricing should give an HTTP response");
    assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
    let after = carts
        .get_cart(tenant_id, cart_key)
        .await
        .expect("read cart");
    assert_eq!(
        serde_json::to_value(before).unwrap(),
        serde_json::to_value(after).unwrap(),
    );

    let complete_checkout_response = app
        .clone()
        .oneshot(complete_checkout_request())
        .await
        .expect("complete checkout request should succeed");
    let complete_checkout_status = complete_checkout_response.status();
    let complete_checkout_body = to_bytes(complete_checkout_response.into_body(), usize::MAX)
        .await
        .expect("complete checkout body should read");
    assert_eq!(
        complete_checkout_status,
        StatusCode::OK,
        "unexpected complete checkout body: {}",
        String::from_utf8_lossy(&complete_checkout_body)
    );

    let completed: serde_json::Value = serde_json::from_slice(&complete_checkout_body)
        .expect("complete checkout response should be JSON");
    assert_eq!(completed["cart"]["status"], json!("completed"));
    assert_eq!(completed["order"]["status"], json!("paid"));
    assert_eq!(completed["payment_collection"]["status"], json!("captured"));
    assert!(completed["fulfillment"].is_null());
    assert_eq!(completed["context"]["locale"], json!("de"));

    let replay = without_pricing
        .clone()
        .oneshot(complete_checkout_request())
        .await
        .expect("guest checkout replay should complete");
    assert_eq!(replay.status(), StatusCode::OK);
    let replay_body = to_bytes(replay.into_body(), usize::MAX)
        .await
        .expect("guest checkout replay body should read");
    let replayed: serde_json::Value =
        serde_json::from_slice(&replay_body).expect("guest checkout replay should be JSON");
    assert_eq!(replayed["order"]["id"], completed["order"]["id"]);

    without_pricing.clear_guest_cart_token();
    let replay_without_access = without_pricing
        .oneshot(complete_checkout_request())
        .await
        .expect("guest checkout replay without capability should respond");
    assert_eq!(replay_without_access.status(), StatusCode::NOT_FOUND);

    let saved_operation = crate::entities::checkout_operation::Entity::find()
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    for missing in [without_product, without_inventory] {
        let replay = missing
            .clone()
            .oneshot(complete_checkout_request())
            .await
            .unwrap();
        let status = replay.status();
        let bytes = to_bytes(replay.into_body(), usize::MAX).await.unwrap();
        assert_eq!(
            status,
            StatusCode::OK,
            "{}",
            String::from_utf8_lossy(&bytes)
        );
        let replayed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(replayed["order"]["id"], completed["order"]["id"]);
        assert_eq!(
            replayed["payment_collection"]["id"],
            completed["payment_collection"]["id"]
        );
        let (parts, _) = complete_checkout_request().into_parts();
        let changed = Request::from_parts(
            parts,
            Body::from(json!({"create_fulfillment": true}).to_string()),
        );
        assert!(
            !missing
                .clone()
                .oneshot(changed)
                .await
                .unwrap()
                .status()
                .is_success()
        );
        missing.clear_guest_cart_token();
        assert_eq!(
            missing
                .oneshot(complete_checkout_request())
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(
        crate::entities::checkout_operation::Entity::find()
            .all(&db)
            .await
            .unwrap(),
        [saved_operation]
    );

    let get_order_response = authed_app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!(
                    "/store/orders/{}",
                    completed["order"]["id"]
                        .as_str()
                        .expect("order id should exist")
                ))
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("get order request should complete");
    assert_eq!(get_order_response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn store_checkout_transport_rejects_customer_owned_cart_without_auth() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema_with_outbox(&db).await;
    let tenant_id = Uuid::new_v4();
    let owner_user_id = Uuid::new_v4();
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
        permissions: vec![Permission::ORDERS_CREATE, Permission::ORDERS_READ],
        client_id: None,
        scopes: vec![],
        grant_type: "direct".to_string(),
    };
    create_customer_for_user(&db, tenant_id, owner_user_id, "owner@example.com").await;

    let owner_app = commerce_transport_router_with_auth(
        test_app_context(db.clone()),
        tenant.clone(),
        Some(owner_auth),
    );
    let guest_app = commerce_transport_router(test_app_context(db), tenant);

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

    let complete_checkout_response = guest_app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/store/carts/{cart_id}/complete"))
                .header("content-type", "application/json")
                .header("idempotency-key", "transport-checkout-owner-guard")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::from(
                    json!({
                        "create_fulfillment": false,
                        "metadata": { "source": "transport-checkout-owner-guard" }
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("complete checkout request should complete");
    let status = complete_checkout_response.status();
    let body = to_bytes(complete_checkout_response.into_body(), usize::MAX)
        .await
        .expect("complete checkout body should read");
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "unexpected complete checkout body: {}",
        String::from_utf8_lossy(&body)
    );
}

#[tokio::test]
async fn store_payment_collection_transport_returns_not_found_for_unknown_cart() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema_with_outbox(&db).await;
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
    let app = commerce_transport_router(test_app_context(db), tenant);

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/store/payment-collections")
                .header("content-type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::from(
                    json!({
                        "cart_id": Uuid::new_v4(),
                        "metadata": { "source": "unknown-cart-payment-guard" }
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("payment collection request should complete");

    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("payment collection body should read");
    assert_eq!(status, StatusCode::NOT_FOUND);
    let payload: serde_json::Value =
        serde_json::from_slice(&body).expect("payment collection error should be JSON");
    assert_eq!(payload["code"], json!("cart.cart_not_found"));
}

#[tokio::test]
async fn store_checkout_transport_rejects_payment_collection_for_completed_cart() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema_with_outbox(&db).await;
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
    let app = commerce_transport_router(test_app_context(db.clone()), tenant);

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
                        "email": "guest@example.com",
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

    let actor_id = Uuid::new_v4();
    let mut product_input = storefront_product_input();
    product_input.variants[0].inventory_quantity = 5;
    let catalog = test_catalog_service(db.clone());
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
        .expect("published product must include variant");

    let add_line_item_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/store/carts/{cart_id}/line-items"))
                .header("content-type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::from(
                    json!({
                        "variant_id": variant.id,
                        "quantity": 1,
                        "metadata": { "source": "completed-cart-payment-guard" }
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("add line item request should succeed");
    assert_eq!(add_line_item_response.status(), StatusCode::OK);

    let cart_service =
        crate::graphql_runtime::native_cart_shipping_runtime(db.clone()).cart_service(db.clone());
    let cart_uuid = Uuid::parse_str(cart_id).expect("cart id should be valid uuid");
    let completed = cart_service
        .complete_cart(tenant_id, cart_uuid)
        .await
        .expect("cart should transition to completed");
    assert_eq!(completed.status, "completed");

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/store/payment-collections")
                .header("content-type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::from(
                    json!({
                        "cart_id": cart_id,
                        "metadata": { "source": "completed-cart-payment-guard" }
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("payment collection request should complete");

    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("payment collection body should read");
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let payload: serde_json::Value =
        serde_json::from_slice(&body).expect("payment collection error should be JSON");
    assert_eq!(payload["code"], json!("commerce_store_invalid"));
    assert_eq!(
        payload["message"],
        json!("Cannot create payment collection for completed cart")
    );
}

#[tokio::test]
async fn store_checkout_transport_carries_cart_channel_snapshot_into_order() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema_with_outbox(&db).await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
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
    let mut product_input = storefront_product_input();
    product_input.variants[0].inventory_quantity = 5;
    let catalog = test_catalog_service(db.clone());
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
        .expect("published product must include variant");
    let mut channel = sample_channel_context("marketplace-eu");
    channel.tenant_id = tenant_id;
    let channel_id = channel.id;
    seed_active_channel_fixture(&db, &channel, true).await;
    use sea_orm::EntityTrait;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct SelectedChannel {
        deny: AtomicBool,
        fail_next_reservation: AtomicBool,
        owner: Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>,
        request_calls: Mutex<
            Vec<(
                rustok_api::PortContext,
                rustok_channel_ports::ChannelSelection,
            )>,
        >,
        calls: Mutex<
            Vec<(
                rustok_api::PortContext,
                rustok_channel_ports::ChannelSelection,
            )>,
        >,
    }

    #[async_trait::async_trait]
    impl rustok_channel_ports::ActiveChannelSelectionPort for SelectedChannel {
        async fn resolve_active_selection(
            &self,
            context: rustok_api::PortContext,
            selector: rustok_channel_ports::ChannelSelection,
        ) -> Result<rustok_channel_ports::ActiveChannelSelection, rustok_api::PortError> {
            // Since the Channel retirement, HTTP preflight and saved-cart
            // admission share the selected identity port. The page stays active
            // while the saved-cart admission is deliberately refused below.
            if context.channel.is_none() {
                self.request_calls
                    .lock()
                    .unwrap()
                    .push((context.clone(), selector.clone()));
                return self.owner.resolve_active_selection(context, selector).await;
            }
            self.calls
                .lock()
                .unwrap()
                .push((context.clone(), selector.clone()));
            if context.correlation_id.contains(":inventory:reserve:")
                && self.fail_next_reservation.swap(false, Ordering::Relaxed)
            {
                return Err(rustok_api::PortError::unavailable(
                    "test.checkout_channel_temporarily_unavailable",
                    "temporary Channel owner outage at reservation",
                ));
            }
            if self.deny.load(Ordering::Relaxed) {
                return Err(rustok_api::PortError::forbidden(
                    "test.checkout_channel_identity_denied",
                    "Channel identity was refused",
                ));
            }
            self.owner.resolve_active_selection(context, selector).await
        }
    }

    let selected = Arc::new(SelectedChannel {
        deny: AtomicBool::new(true),
        fail_next_reservation: AtomicBool::new(false),
        owner: rustok_channel::ports::in_process_active_selection_port(db.clone()),
        calls: Mutex::new(Vec::new()),
        request_calls: Mutex::new(Vec::new()),
    });
    let mut runtime = test_app_context(db.clone());
    runtime.stored_channel_admission = Some(selected.clone());
    let app = commerce_transport_router_with_context(runtime, tenant, None, Some(channel));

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
                        "email": "guest@example.com",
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
    assert_eq!(selected.request_calls.lock().unwrap().len(), 1);
    assert!(selected.calls.lock().unwrap().is_empty());
    let create_cart_body = to_bytes(create_cart_response.into_body(), usize::MAX)
        .await
        .expect("create cart body should read");
    let created_cart: serde_json::Value =
        serde_json::from_slice(&create_cart_body).expect("create cart response should be JSON");
    let cart_id = created_cart["cart"]["id"]
        .as_str()
        .expect("cart id should be returned");
    assert_eq!(created_cart["cart"]["channel_id"], json!(channel_id));
    assert_eq!(
        created_cart["cart"]["channel_slug"],
        json!("marketplace-eu")
    );
    let shipping_option = FulfillmentService::new(db.clone())
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "Channel Shipping".to_string(),
                }],
                currency_code: "eur".to_string(),
                amount: Decimal::from_str("9.99").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: None,
                metadata: json!({ "source": "channel-checkout-shipping-option" }),
            },
        )
        .await
        .expect("shipping option should be created");
    let patch = || {
        Request::builder()
            .method("POST")
            .uri(format!("/store/carts/{cart_id}"))
            .header("content-type", "application/json")
            .header("X-Tenant-ID", tenant_id.to_string())
            .body(Body::from(
                json!({ "selected_shipping_option_id": shipping_option.id }).to_string(),
            ))
            .expect("request")
    };
    let denied = app.clone().oneshot(patch()).await.expect("patch response");
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    let cart = crate::graphql_runtime::native_cart_shipping_runtime(db.clone())
        .cart_service(db.clone())
        .get_cart(tenant_id, Uuid::parse_str(cart_id).expect("cart UUID"))
        .await
        .expect("cart remains available");
    assert_eq!(cart.selected_shipping_option_id, None);
    assert_eq!(selected.calls.lock().unwrap().len(), 1);
    selected.deny.store(false, Ordering::Relaxed);
    let update_cart_response = app.clone().oneshot(patch()).await.expect("patch response");
    assert_eq!(update_cart_response.status(), StatusCode::OK);
    assert_eq!(
        selected.calls.lock().unwrap().len(),
        2,
        "the context patch must resolve the saved channel through the selected provider"
    );

    let add_line_item_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/store/carts/{cart_id}/line-items"))
                .header("content-type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::from(
                    json!({
                        "variant_id": variant.id,
                        "quantity": 1,
                        "metadata": { "source": "channel-checkout-line-item" }
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("add line item request should succeed");
    assert_eq!(add_line_item_response.status(), StatusCode::OK);
    assert_eq!(
        selected.calls.lock().unwrap().len(),
        3,
        "the physical line addition must use the selected provider for its response options"
    );

    let payment_collection_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/store/payment-collections")
                .header("content-type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::from(
                    json!({
                        "cart_id": cart_id,
                        "metadata": { "source": "channel-checkout-payment" }
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("create payment collection request should succeed");
    assert_eq!(payment_collection_response.status(), StatusCode::CREATED);

    let complete_request = || {
        Request::builder()
            .method("POST")
            .uri(format!("/store/carts/{cart_id}/complete"))
            .header("content-type", "application/json")
            .header("idempotency-key", "channel-checkout-complete")
            .header("X-Tenant-ID", tenant_id.to_string())
            .body(Body::from(
                json!({
                    "create_fulfillment": false,
                    "metadata": { "source": "channel-checkout-complete" }
                })
                .to_string(),
            ))
            .expect("request")
    };
    selected
        .fail_next_reservation
        .store(true, Ordering::Relaxed);
    let before_retry = app.clone().oneshot(complete_request()).await.unwrap();
    assert!(!before_retry.status().is_success());

    use crate::entities::{checkout_inventory_reservation, checkout_order_plan};
    let plan = checkout_order_plan::Entity::find()
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(plan.payload["inventory_owner"], json!("inventory.embedded"));
    let planned = checkout_inventory_reservation::Entity::find()
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(planned.status, "planned");

    let complete_checkout_response = app
        .clone()
        .oneshot(complete_request())
        .await
        .expect("retry should reuse the committed plan and planned reservation");
    assert_eq!(complete_checkout_response.status(), StatusCode::OK);

    let complete_checkout_body = to_bytes(complete_checkout_response.into_body(), usize::MAX)
        .await
        .expect("complete checkout body should read");
    let completed: serde_json::Value = serde_json::from_slice(&complete_checkout_body)
        .expect("complete checkout response should be JSON");
    assert_eq!(completed["order"]["channel_id"], json!(channel_id));
    assert_eq!(completed["order"]["channel_slug"], json!("marketplace-eu"));
    let stored = checkout_order_plan::Entity::find()
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.plan_hash, plan.plan_hash);
    let reservations = checkout_inventory_reservation::Entity::find()
        .all(&db)
        .await
        .unwrap();
    assert_eq!(reservations.len(), 1);
    assert_eq!(reservations[0].reservation_id, planned.reservation_id);
    let calls = selected.calls.lock().unwrap();
    assert_eq!(
        calls
            .iter()
            .filter(|(context, _)| context.correlation_id == format!("checkout:{cart_id}:channel"))
            .count(),
        1,
        "retry must not run the live checkout plan a second time",
    );
    assert_eq!(
        calls.len(),
        7,
        "only the failed reservation admission is repeated"
    );
    let request_calls = selected.request_calls.lock().unwrap();
    assert_eq!(
        request_calls.len(),
        7,
        "each HTTP request rechecks the current Channel identity"
    );
    for (context, selector) in request_calls.iter() {
        assert_eq!(context.tenant_id, tenant_id.to_string());
        assert!(matches!(selector,
            rustok_channel_ports::ChannelSelection::IdAndSlug { id, slug }
                if *id == channel_id && slug == "marketplace-eu"));
    }
    for (context, selector) in calls.iter() {
        assert_eq!(context.tenant_id, tenant_id.to_string());
        assert_eq!(context.channel.as_deref(), Some("marketplace-eu"));
        assert!(matches!(
            selector,
            rustok_channel_ports::ChannelSelection::IdAndSlug { id, slug }
                if *id == channel_id && slug == "marketplace-eu"
        ));
    }
}

#[derive(Clone)]
struct CheckoutCustomerReader {
    buyer: rustok_customer_ports::CustomerResponse,
    current_id: Arc<std::sync::Mutex<Option<Uuid>>>,
}

#[async_trait::async_trait]
impl rustok_customer_ports::CustomerReadPort for CheckoutCustomerReader {
    async fn read_customer_projection(
        &self,
        _: rustok_api::PortContext,
        _: rustok_customer_ports::CustomerProjectionRequest,
    ) -> Result<rustok_customer_ports::CustomerResponse, rustok_api::PortError> {
        panic!("checkout resolves the buyer by authenticated user")
    }

    async fn read_customer_projection_by_user(
        &self,
        context: rustok_api::PortContext,
        request: rustok_customer_ports::CustomerUserProjectionRequest,
    ) -> Result<rustok_customer_ports::CustomerResponse, rustok_api::PortError> {
        assert_eq!(context.tenant_id, self.buyer.tenant_id.to_string());
        assert_eq!(context.actor.id, request.user_id.to_string());
        assert_eq!(Some(request.user_id), self.buyer.user_id);
        let id = (*self.current_id.lock().unwrap()).ok_or_else(|| {
            rustok_api::PortError::unavailable("customer.owner_unavailable", "Reader offline")
        })?;
        Ok(rustok_customer_ports::CustomerResponse {
            id,
            ..self.buyer.clone()
        })
    }

    async fn list_customer_projections(
        &self,
        _: rustok_api::PortContext,
        _: rustok_customer_ports::CustomerListProjectionRequest,
    ) -> Result<rustok_customer_ports::CustomerListProjectionResponse, rustok_api::PortError> {
        panic!("checkout does not list buyers")
    }

    async fn list_profile_enrichment(
        &self,
        _: rustok_api::PortContext,
        _: rustok_customer_ports::CustomerProfileEnrichmentRequest,
    ) -> Result<Vec<rustok_customer_ports::CustomerProfileEnrichment>, rustok_api::PortError> {
        panic!("checkout does not fetch profile enrichment")
    }
}

#[tokio::test]
async fn store_order_transport_returns_customer_owned_order_after_checkout() {
    assert_store_order_customer_after_checkout(false).await;
}

#[tokio::test]
async fn store_checkout_revalidates_external_customer_on_replay() {
    assert_store_order_customer_after_checkout(true).await;
}

async fn assert_store_order_customer_after_checkout(external: bool) {
    let db = setup_test_db().await;
    support::ensure_commerce_schema_with_outbox(&db).await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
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
    let auth = AuthContext {
        user_id: actor_id,
        session_id: Uuid::new_v4(),
        tenant_id,
        permissions: vec![Permission::ORDERS_CREATE, Permission::ORDERS_READ],
        client_id: None,
        scopes: vec![],
        grant_type: "direct".to_string(),
    };
    let reader = external.then(|| {
        let now = chrono::Utc::now();
        let id = Uuid::new_v4();
        CheckoutCustomerReader {
            buyer: rustok_customer_ports::CustomerResponse {
                id,
                tenant_id,
                user_id: Some(actor_id),
                email: "customer@example.com".into(),
                first_name: None,
                last_name: None,
                phone: None,
                locale: None,
                metadata: json!({}),
                created_at: now,
                updated_at: now,
            },
            current_id: Arc::new(std::sync::Mutex::new(Some(id))),
        }
    });
    let customer_id = if let Some(reader) = &reader {
        // Only in this disposable fixture: remove the embedded table so any
        // implicit Customer read would make the regression fail.
        db.execute_unprepared("DROP TABLE customers").await.unwrap();
        reader.buyer.id
    } else {
        create_customer_for_user(&db, tenant_id, actor_id, "customer@example.com").await
    };
    let mut product_input = storefront_product_input();
    product_input.variants[0].inventory_quantity = 5;
    let catalog = test_catalog_service(db.clone());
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
        .expect("published product must include variant");
    let mut runtime = test_app_context(db.clone());
    if let Some(reader) = &reader {
        runtime.customer_read_port = Some(Arc::new(reader.clone()));
    }
    let app = commerce_transport_router_with_auth(runtime, tenant, Some(auth));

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
                        "email": "customer@example.com",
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
    assert_eq!(created_cart["cart"]["customer_id"], json!(customer_id));
    let shipping_option = FulfillmentService::new(db.clone())
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "Order Shipping".to_string(),
                }],
                currency_code: "eur".to_string(),
                amount: Decimal::from_str("9.99").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: None,
                metadata: json!({ "source": "transport-order-test-shipping-option" }),
            },
        )
        .await
        .expect("shipping option should be created");
    let update_cart_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/store/carts/{cart_id}"))
                .header("content-type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::from(
                    json!({
                        "selected_shipping_option_id": shipping_option.id
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("update cart request should succeed");
    assert_eq!(update_cart_response.status(), StatusCode::OK);

    let add_line_item_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/store/carts/{cart_id}/line-items"))
                .header("content-type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::from(
                    json!({
                        "variant_id": variant.id,
                        "quantity": 1,
                        "metadata": { "source": "transport-order-test-line-item" }
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("add line item request should succeed");
    assert_eq!(add_line_item_response.status(), StatusCode::OK);

    let payment_collection_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/store/payment-collections")
                .header("content-type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .header("x-medusa-locale", "de")
                .body(Body::from(
                    json!({
                        "cart_id": cart_id,
                        "metadata": { "source": "transport-order-test-payment" }
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("create payment collection request should succeed");
    assert_eq!(payment_collection_response.status(), StatusCode::CREATED);

    let complete_request = || {
        Request::builder()
            .method("POST")
            .uri(format!("/store/carts/{cart_id}/complete"))
            .header("content-type", "application/json")
            .header("idempotency-key", "transport-order-test-complete")
            .header("X-Tenant-ID", tenant_id.to_string())
            .body(Body::from(
                json!({
                    "create_fulfillment": false,
                    "metadata": { "source": "transport-order-test-complete" }
                })
                .to_string(),
            ))
            .expect("request")
    };
    let complete_checkout_response = app.clone().oneshot(complete_request()).await.unwrap();
    let complete_status = complete_checkout_response.status();
    let complete_checkout_body = to_bytes(complete_checkout_response.into_body(), usize::MAX)
        .await
        .expect("complete checkout body should read");
    let completed: serde_json::Value = serde_json::from_slice(&complete_checkout_body)
        .expect("complete checkout response should be JSON");
    assert_eq!(complete_status, StatusCode::OK, "{completed}");
    assert_eq!(completed["order"]["customer_id"], json!(customer_id));
    assert_eq!(
        completed["payment_collection"]["customer_id"],
        json!(customer_id),
    );
    if let Some(reader) = &reader {
        use crate::entities::checkout_operation;
        use rustok_order::entities::order;
        use rustok_payment::entities::payment_collection;
        use sea_orm::EntityTrait;

        let orders = order::Entity::find().all(&db).await.unwrap();
        let payments = payment_collection::Entity::find().all(&db).await.unwrap();
        let operations = checkout_operation::Entity::find().all(&db).await.unwrap();
        assert_eq!(orders.len(), 1);
        assert_eq!(payments.len(), 1);
        assert_eq!(operations.len(), 1);

        for (current_id, expected) in [
            (Some(Uuid::new_v4()), StatusCode::NOT_FOUND),
            (None, StatusCode::SERVICE_UNAVAILABLE),
        ] {
            *reader.current_id.lock().unwrap() = current_id;
            let denied = app.clone().oneshot(complete_request()).await.unwrap();
            let status = denied.status();
            let body = to_bytes(denied.into_body(), usize::MAX).await.unwrap();
            assert_eq!(status, expected, "{}", String::from_utf8_lossy(&body));
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert!(body.get("order").is_none());
            assert!(body.get("payment_collection").is_none());
            assert!(
                !body
                    .to_string()
                    .contains(completed["order"]["id"].as_str().unwrap())
            );
            assert!(
                !body
                    .to_string()
                    .contains(completed["payment_collection"]["id"].as_str().unwrap())
            );
        }

        *reader.current_id.lock().unwrap() = Some(customer_id);
        let replay = app.clone().oneshot(complete_request()).await.unwrap();
        let replay_status = replay.status();
        let replay: serde_json::Value =
            serde_json::from_slice(&to_bytes(replay.into_body(), usize::MAX).await.unwrap())
                .unwrap();
        assert_eq!(replay_status, StatusCode::OK, "{replay}");
        assert_eq!(replay["order"]["id"], completed["order"]["id"]);
        assert_eq!(replay["order"]["customer_id"], json!(customer_id));
        assert_eq!(
            replay["payment_collection"]["id"],
            completed["payment_collection"]["id"],
        );
        assert_eq!(order::Entity::find().all(&db).await.unwrap(), orders);
        assert_eq!(
            payment_collection::Entity::find().all(&db).await.unwrap(),
            payments
        );
        assert_eq!(
            checkout_operation::Entity::find().all(&db).await.unwrap(),
            operations
        );
    }

    let order_id = completed["order"]["id"]
        .as_str()
        .expect("order id should be returned");

    let get_order_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/store/orders/{order_id}"))
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("get order request should succeed");
    let get_order_status = get_order_response.status();
    let get_order_body = to_bytes(get_order_response.into_body(), usize::MAX)
        .await
        .expect("get order body should read");
    assert_eq!(
        get_order_status,
        StatusCode::OK,
        "unexpected get order body: {}",
        String::from_utf8_lossy(&get_order_body)
    );

    let order: serde_json::Value =
        serde_json::from_slice(&get_order_body).expect("order response should be JSON");
    assert_eq!(order["id"], completed["order"]["id"]);
    assert_eq!(order["customer_id"], json!(customer_id));
    assert_eq!(order["status"], json!("paid"));
    assert_eq!(order["currency_code"], json!("EUR"));
    assert_eq!(
        order["subtotal_amount"],
        completed["order"]["subtotal_amount"]
    );
    assert_eq!(order["total_amount"], completed["order"]["total_amount"]);
    assert_eq!(order["tax_included"], completed["order"]["tax_included"]);
    assert_eq!(order["tax_total"], completed["order"]["tax_total"]);
    assert_eq!(order["tax_lines"], completed["order"]["tax_lines"]);
    assert_eq!(order["tax_total"], json!("0"));
    assert_eq!(order["tax_lines"], json!([]));
}

#[tokio::test]
async fn store_order_transport_rejects_order_for_another_customer() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema_with_outbox(&db).await;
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
        permissions: vec![Permission::ORDERS_CREATE, Permission::ORDERS_READ],
        client_id: None,
        scopes: vec![],
        grant_type: "direct".to_string(),
    };
    let other_auth = AuthContext {
        user_id: other_user_id,
        session_id: Uuid::new_v4(),
        tenant_id,
        permissions: vec![Permission::ORDERS_READ],
        client_id: None,
        scopes: vec![],
        grant_type: "direct".to_string(),
    };
    create_customer_for_user(&db, tenant_id, owner_user_id, "owner@example.com").await;
    create_customer_for_user(&db, tenant_id, other_user_id, "other@example.com").await;
    let actor_id = owner_user_id;
    let mut product_input = storefront_product_input();
    product_input.variants[0].inventory_quantity = 5;
    let catalog = test_catalog_service(db.clone());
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
        .expect("published product must include variant");
    let owner_app = commerce_transport_router_with_auth(
        test_app_context(db.clone()),
        tenant.clone(),
        Some(owner_auth),
    );
    let other_app =
        commerce_transport_router_with_auth(test_app_context(db.clone()), tenant, Some(other_auth));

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
    let shipping_option = FulfillmentService::new(db.clone())
        .create_shipping_option(
            tenant_id,
            CreateShippingOptionInput {
                translations: vec![ShippingOptionTranslationInput {
                    locale: "en".to_string(),
                    name: "Ownership Shipping".to_string(),
                }],
                currency_code: "eur".to_string(),
                amount: Decimal::from_str("9.99").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: None,
                metadata: json!({ "source": "transport-order-ownership-shipping-option" }),
            },
        )
        .await
        .expect("shipping option should be created");
    let update_cart_response = owner_app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/store/carts/{cart_id}"))
                .header("content-type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::from(
                    json!({
                        "selected_shipping_option_id": shipping_option.id
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("update cart request should succeed");
    assert_eq!(update_cart_response.status(), StatusCode::OK);

    let add_line_item_response = owner_app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/store/carts/{cart_id}/line-items"))
                .header("content-type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::from(
                    json!({
                        "variant_id": variant.id,
                        "quantity": 1,
                        "metadata": { "source": "transport-order-ownership-line-item" }
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("add line item request should succeed");
    assert_eq!(add_line_item_response.status(), StatusCode::OK);

    let payment_collection_response = owner_app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/store/payment-collections")
                .header("content-type", "application/json")
                .header("X-Tenant-ID", tenant_id.to_string())
                .header("x-medusa-locale", "de")
                .body(Body::from(
                    json!({
                        "cart_id": cart_id,
                        "metadata": { "source": "transport-order-ownership-payment" }
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("create payment collection request should succeed");
    assert_eq!(payment_collection_response.status(), StatusCode::CREATED);

    let complete_checkout_response = owner_app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/store/carts/{cart_id}/complete"))
                .header("content-type", "application/json")
                .header("idempotency-key", "transport-order-ownership-complete")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::from(
                    json!({
                        "create_fulfillment": false,
                        "metadata": { "source": "transport-order-ownership-complete" }
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("complete checkout request should succeed");
    assert_eq!(complete_checkout_response.status(), StatusCode::OK);
    let complete_checkout_body = to_bytes(complete_checkout_response.into_body(), usize::MAX)
        .await
        .expect("complete checkout body should read");
    let completed: serde_json::Value = serde_json::from_slice(&complete_checkout_body)
        .expect("complete checkout response should be JSON");
    let order_id = completed["order"]["id"]
        .as_str()
        .expect("order id should be returned");

    let get_order_response = other_app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/store/orders/{order_id}"))
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("get order request should complete");
    let get_order_status = get_order_response.status();
    let get_order_body = to_bytes(get_order_response.into_body(), usize::MAX)
        .await
        .expect("get order body should read");
    assert_eq!(
        get_order_status,
        StatusCode::FORBIDDEN,
        "unexpected get order body: {}",
        String::from_utf8_lossy(&get_order_body)
    );
}

#[tokio::test]
async fn store_customer_me_transport_returns_customer_for_authenticated_user() {
    let db = setup_test_db().await;
    support::ensure_commerce_schema_with_outbox(&db).await;
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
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
    let auth = AuthContext {
        user_id,
        session_id: Uuid::new_v4(),
        tenant_id,
        permissions: vec![Permission::ORDERS_READ],
        client_id: None,
        scopes: vec![],
        grant_type: "direct".to_string(),
    };
    let customer_id =
        create_customer_for_user(&db, tenant_id, user_id, "customer-me@example.com").await;
    let app = commerce_transport_router_with_auth(test_app_context(db), tenant, Some(auth));

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/store/customers/me")
                .header("X-Tenant-ID", tenant_id.to_string())
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("get me request should succeed");
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("get me body should read");
    assert_eq!(
        status,
        StatusCode::OK,
        "unexpected get me body: {}",
        String::from_utf8_lossy(&body)
    );

    let customer: serde_json::Value =
        serde_json::from_slice(&body).expect("get me response should be JSON");
    assert_eq!(customer["id"], json!(customer_id));
    assert_eq!(customer["user_id"], json!(user_id));
    assert_eq!(customer["email"], json!("customer-me@example.com"));
    assert_eq!(customer["locale"], json!("de"));
}
