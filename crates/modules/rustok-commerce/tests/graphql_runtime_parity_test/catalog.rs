use super::*;

#[tokio::test]
async fn admin_graphql_rejects_product_read_tenant_substitution() {
    let (db, _, _) = setup().await;
    let tenant_id = Uuid::new_v4();
    let substituted_tenant_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;

    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id, "en"),
        Some(auth_context(tenant_id)),
    );
    let response = schema
        .execute(Request::new(format!(
            r#"
            query {{
              product(tenantId: "{substituted_tenant_id}", id: "{product_id}", locale: "en") {{ id }}
              products(tenantId: "{substituted_tenant_id}", locale: "en", filter: {{ page: 1, perPage: 20 }}) {{ total }}
              productAttributes(tenantId: "{substituted_tenant_id}", locale: "en") {{ total }}
              catalogCategories(tenantId: "{substituted_tenant_id}", locale: "en") {{ total }}
              catalogCategoryPlacement(tenantId: "{substituted_tenant_id}", categoryId: "{product_id}") {{ categoryId }}
              catalogCategoryCopy(tenantId: "{substituted_tenant_id}", categoryId: "{product_id}", locale: "en") {{ ownerRevision copy {{ name }} }}
              catalogCategorySeo(tenantId: "{substituted_tenant_id}", categoryId: "{product_id}", locale: "en") {{ resourceRevision copy {{ metaTitle }} }}
              catalogCategoryDeletePreflight(tenantId: "{substituted_tenant_id}", categoryId: "{product_id}") {{ categoryId dependencies }}
              productAttributeSchemas(tenantId: "{substituted_tenant_id}", locale: "en") {{ total }}
              productEffectiveForm(tenantId: "{substituted_tenant_id}", productId: "{product_id}", locale: "en") {{ categoryId }}
              productAttributeValues(tenantId: "{substituted_tenant_id}", productId: "{product_id}", locale: "en") {{ attributeId }}
              storefrontProduct(tenantId: "{substituted_tenant_id}", id: "{product_id}") {{ id }}
              storefrontProducts(tenantId: "{substituted_tenant_id}") {{ total }}
            }}
            "#,
            product_id = Uuid::new_v4(),
        )))
        .await;

    assert_eq!(response.errors.len(), 13, "{:#?}", response.errors);
    let messages = response
        .errors
        .into_iter()
        .map(|error| error.message)
        .collect::<Vec<_>>();
    assert_eq!(
        messages
            .iter()
            .filter(|message| message.as_str() == "Product reads must use the current tenant")
            .count(),
        11,
        "{messages:#?}"
    );
    assert_eq!(
        messages
            .iter()
            .filter(|message| message.as_str()
                == "Storefront catalog reads must use the current tenant")
            .count(),
        2,
        "{messages:#?}"
    );
}

#[tokio::test]
async fn admin_graphql_rejects_product_write_actor_from_another_tenant() {
    let (db, _, _) = setup().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;

    let mut foreign_auth = auth_context(Uuid::new_v4());
    foreign_auth.permissions = vec![Permission::PRODUCTS_CREATE];
    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id, "en"),
        Some(foreign_auth),
    );
    let response = schema
        .execute(Request::new(
            r#"
            mutation {
              createProduct(idempotencyKey: "foreign-actor-create", input: {
                translations: [{ locale: "en", title: "Unreachable", handle: "unreachable" }]
                variants: [{ sku: "UNREACHABLE", prices: [{ currencyCode: "EUR", amount: "1.00" }] }]
              }) { id }
            }
            "#,
        ))
        .await;

    assert_eq!(response.errors.len(), 1, "{:#?}", response.errors);
    assert_eq!(
        response.errors[0].message,
        "Authenticated actor is not bound to the current tenant"
    );
}

#[tokio::test]
async fn admin_graphql_rejects_foreign_actor_for_every_product_mutation() {
    let (db, _, _) = setup().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;

    let mut foreign_auth = auth_context(Uuid::new_v4());
    foreign_auth.permissions = vec![
        Permission::PRODUCTS_CREATE,
        Permission::PRODUCTS_UPDATE,
        Permission::PRODUCTS_DELETE,
        Permission::PRODUCTS_MANAGE,
    ];
    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id, "en"),
        Some(foreign_auth),
    );
    let id = Uuid::new_v4();
    // Execute each root independently: a validation error or non-null root
    // refusal must never prevent the other 18 operations from reaching admission.
    let mutations = [
        r#"create: createProduct(idempotencyKey: "foreign-actor-create-all", input: {
                translations: [{ locale: "en", title: "Blocked", handle: "blocked" }]
                variants: [{ sku: "BLOCKED", prices: [{ currencyCode: "EUR", amount: "1.00" }] }]
              }) { id }"#,
        r#"update: updateProduct(idempotencyKey: "foreign-actor-update-all", id: "{id}", input: {}) { id }"#,
        r#"publish: publishProduct(idempotencyKey: "foreign-actor-publish-all", id: "{id}") { id }"#,
        r#"delete: deleteProduct(idempotencyKey: "foreign-actor-delete-all", id: "{id}")"#,
        r#"createAttribute: createProductAttribute(idempotencyKey: "foreign-actor-create-attribute-all", locale: "en", input: {
                code: "blocked"
                valueType: "text"
                label: "Blocked"
                isLocalized: false
                isFilterable: false
                isSearchable: false
                isSortable: false
                showOnStorefront: false
              })"#,
        r#"createOption: createProductAttributeOption(idempotencyKey: "foreign-actor-create-option-all", locale: "en", input: {
                attributeId: "{id}"
                code: "blocked"
                label: "Blocked"
                position: 0
              })"#,
        r#"createCategory: createCatalogCategory(idempotencyKey: "foreign-actor-create-category-all", locale: "en", input: {
                code: "blocked"
                slug: "blocked"
                kind: "structural"
                name: "Blocked"
              })"#,
        r#"deleteCategory: deleteCatalogCategory(idempotencyKey: "foreign-actor-delete-category-all", input: {
                categoryId: "{id}"
                expectedOwnerRevision: "1"
                expectedParentId: null
                expectedPosition: 0
              })"#,
        r#"updateCategorySeo: updateCatalogCategorySeo(idempotencyKey: "foreign-actor-edit-category-seo-all", input: {
                categoryId: "{id}"
                locale: "en"
                expectedResourceRevision: "product-category-seo-resource-v1:1"
                metaTitle: null
                metaDescription: null
              }) { categoryId resourceRevision }"#,
        r#"updateCategoryCopy: updateCatalogCategoryCopy(idempotencyKey: "foreign-actor-edit-category-all", input: {
                categoryId: "{id}"
                locale: "en"
                expectedOwnerRevision: "1"
                name: "Blocked"
                slug: "blocked"
              }) { categoryId ownerRevision }"#,
        r#"moveCategory: moveCatalogCategory(idempotencyKey: "foreign-actor-move-category-all", input: {
                categoryId: "{id}"
                expectedOwnerRevision: "1"
                expectedParentId: null
                expectedPosition: 0
                expectedDestinationParentId: null
                expectedDestinationSiblingIds: []
                parentId: null
                position: 0
              }) { categoryId }"#,
        r#"createSchema: createProductAttributeSchema(idempotencyKey: "foreign-actor-create-schema-all", locale: "en", input: {
                code: "blocked"
                name: "Blocked"
              })"#,
        r#"createSchemaGroup: createProductAttributeSchemaGroup(idempotencyKey: "foreign-actor-create-schema-group-all", locale: "en", input: {
                schemaId: "{id}"
                code: "blocked"
                label: "Blocked"
                position: 0
              })"#,
        r#"createCategoryGroup: createCatalogCategoryAttributeGroup(idempotencyKey: "foreign-actor-create-category-group-all", locale: "en", input: {
                categoryId: "{id}"
                code: "blocked"
                label: "Blocked"
                position: 0
              })"#,
        r#"setSchemaMode: setCatalogCategorySchemaMode(idempotencyKey: "foreign-actor-set-schema-mode-all", input: {
                categoryId: "{id}"
                mode: "inherit"
              })"#,
        r#"bindSchemaAttribute: bindProductAttributeSchemaAttribute(idempotencyKey: "foreign-actor-bind-schema-attribute-all", input: {
                schemaId: "{id}"
                attributeId: "{id}"
                isRequired: false
                isDisabled: false
                position: 0
              })"#,
        r#"bindCategoryAttribute: bindCatalogCategoryAttribute(idempotencyKey: "foreign-actor-bind-category-attribute-all", input: {
                categoryId: "{id}"
                attributeId: "{id}"
                bindingKind: "addition"
                isDisabled: false
              })"#,
        r#"saveValues: saveProductAttributeValues(
                idempotencyKey: "foreign-actor-save-values-all"
                productId: "{id}"
                locale: "en"
                patches: []
              ) { attributeId }"#,
        r#"clearValues: clearDetachedProductAttributeValues(
                idempotencyKey: "foreign-actor-clear-values-all"
                productId: "{id}"
                locale: "en"
                attributeIds: []
              ) { attributeId }"#,
    ];
    assert_eq!(mutations.len(), 19);
    for mutation in mutations {
        let document = format!(
            "mutation {{ {} }}",
            mutation.replace("{id}", &id.to_string())
        );
        let response = schema.execute(Request::new(document)).await;
        assert_eq!(
            response.errors.len(),
            1,
            "{mutation}: {:#?}",
            response.errors
        );
        assert_eq!(
            response.errors[0].message, "Authenticated actor is not bound to the current tenant",
            "{mutation}: {:#?}",
            response.errors
        );
    }
}

#[tokio::test]
async fn admin_native_and_graphql_product_reads_are_equivalent() {
    let (db, catalog, _) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;

    let created = catalog
        .create_product(tenant_id, actor_id, create_product_input())
        .await
        .expect("product should be created");
    let native = catalog
        .get_product(tenant_id, created.id)
        .await
        .expect("native product read should succeed");

    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id, "de"),
        Some(auth_context(tenant_id)),
    );
    let response = schema
        .execute(Request::new(format!(
            r#"
            query {{
              product(tenantId: "{tenant_id}", id: "{product_id}", locale: "de") {{
                id
                status
                translations {{ locale title handle }}
                variants {{ id sku }}
              }}
            }}
            "#,
            product_id = created.id,
        )))
        .await;
    assert!(
        response.errors.is_empty(),
        "unexpected admin GraphQL parity errors: {:?}",
        response.errors
    );
    let graphql = response
        .data
        .into_json()
        .expect("GraphQL response must serialize");

    assert_eq!(graphql["product"]["id"], Value::from(native.id.to_string()));
    let native_status = serde_json::to_value(native.status)
        .expect("native status should serialize")
        .as_str()
        .expect("native status should serialize as a string")
        .to_ascii_uppercase();
    assert_eq!(graphql["product"]["status"], Value::from(native_status));
    let native_translation = native
        .translations
        .iter()
        .find(|translation| translation.locale == "de")
        .expect("native product should contain the requested locale");
    assert_eq!(
        graphql["product"]["translations"][0]["title"],
        Value::from(native_translation.title.clone())
    );
    assert_eq!(
        graphql["product"]["translations"][0]["handle"],
        Value::from(native_translation.handle.clone())
    );
    assert_eq!(
        graphql["product"]["variants"][0]["id"],
        Value::from(native.variants[0].id.to_string())
    );
    assert_eq!(
        graphql["product"]["variants"][0]["sku"],
        Value::from(native.variants[0].sku.clone())
    );
}

#[tokio::test]
async fn storefront_graphql_filters_channel_hidden_products() {
    let (db, catalog, _) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let channel_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    seed_active_channel_fixture(&db, tenant_id, channel_id, "web-store", true).await;

    let mut visible_input = create_product_input();
    visible_input.translations[0].title = "Visible Product".to_string();
    visible_input.translations[0].handle = Some(unique_slug("visible-storefront-product-en"));
    visible_input.translations[1].title = "Sichtbares Produkt".to_string();
    visible_input.translations[1].handle = Some(unique_slug("sichtbares-storefront-product-de"));
    visible_input.variants[0].sku = Some("GRAPHQL-VISIBLE-SKU-1".to_string());
    let visible = catalog
        .create_product(tenant_id, actor_id, visible_input)
        .await
        .expect("visible product should be created");
    let visible = catalog
        .publish_product(tenant_id, actor_id, visible.id)
        .await
        .expect("visible product should be published");
    let visible_handle = visible
        .translations
        .iter()
        .find(|translation| translation.locale == "de")
        .map(|translation| translation.handle.clone())
        .expect("visible product should have de handle");

    let mut hidden_input = create_product_input();
    hidden_input.translations[0].title = "Hidden Product".to_string();
    hidden_input.translations[0].handle = Some(unique_slug("hidden-storefront-product-en"));
    hidden_input.translations[1].title = "Verstecktes Produkt".to_string();
    hidden_input.translations[1].handle = Some(unique_slug("verstecktes-storefront-product-de"));
    hidden_input.variants[0].sku = Some("GRAPHQL-HIDDEN-SKU-1".to_string());
    hidden_input.metadata = serde_json::json!({
        "channel_visibility": {
            "allowed_channel_slugs": ["mobile-app"]
        }
    });
    let hidden = catalog
        .create_product(tenant_id, actor_id, hidden_input)
        .await
        .expect("hidden product should be created");
    let hidden = catalog
        .publish_product(tenant_id, actor_id, hidden.id)
        .await
        .expect("hidden product should be published");
    let hidden_handle = hidden
        .translations
        .iter()
        .find(|translation| translation.locale == "de")
        .map(|translation| translation.handle.clone())
        .expect("hidden product should have de handle");

    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context_with_channel(tenant_id, "de", channel_id, "web-store"),
        None,
    );

    let visible_query = format!(
        r#"
        query {{
          storefrontProducts(locale: "de") {{
            total
            items {{ title handle }}
          }}
          storefrontProduct(locale: "de", handle: "{visible_handle}") {{
            translations {{ locale title handle }}
          }}
        }}
        "#
    );
    let visible_response = schema.execute(Request::new(visible_query)).await;
    assert!(
        visible_response.errors.is_empty(),
        "unexpected GraphQL errors for visible product: {:?}",
        visible_response.errors
    );
    let visible_json = visible_response
        .data
        .into_json()
        .expect("GraphQL response must serialize");
    let native_list = catalog
        .list_published_products_with_locale_fallback(
            tenant_id,
            "de",
            Some("en"),
            Some("web-store"),
            1,
            20,
        )
        .await
        .expect("native storefront list should succeed");
    let native_visible = catalog
        .get_published_product_by_handle_with_locale_fallback(
            tenant_id,
            &visible_handle,
            "de",
            Some("en"),
            Some("web-store"),
        )
        .await
        .expect("native storefront detail should succeed")
        .expect("visible product should exist through native storefront read");
    assert_eq!(
        visible_json["storefrontProducts"]["total"],
        Value::from(native_list.total)
    );
    assert_eq!(
        visible_json["storefrontProducts"]["items"][0]["title"],
        Value::from(native_list.items[0].title.clone())
    );
    assert_eq!(
        visible_json["storefrontProduct"]["translations"][0]["handle"],
        Value::from(
            native_visible
                .translations
                .iter()
                .find(|translation| translation.locale == "de")
                .expect("native storefront detail should contain de translation")
                .handle
                .clone()
        )
    );

    let hidden_query = format!(
        r#"
        query {{
          storefrontProduct(locale: "de", handle: "{hidden_handle}") {{
            id
          }}
        }}
        "#
    );
    let hidden_response = schema.execute(Request::new(hidden_query)).await;
    assert!(
        hidden_response.errors.is_empty(),
        "unexpected GraphQL errors for hidden product: {:?}",
        hidden_response.errors
    );
    let hidden_json = hidden_response
        .data
        .into_json()
        .expect("GraphQL response must serialize");
    assert!(hidden_json["storefrontProduct"].is_null());
    let native_hidden = catalog
        .get_published_product_by_handle_with_locale_fallback(
            tenant_id,
            &hidden_handle,
            "de",
            Some("en"),
            Some("web-store"),
        )
        .await
        .expect("native hidden-product storefront read should succeed");
    assert!(native_hidden.is_none());
}

#[tokio::test]
async fn storefront_graphql_product_uses_channel_visible_inventory() {
    let (db, catalog, _) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let channel_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    seed_active_channel_fixture(&db, tenant_id, channel_id, "web-store", true).await;

    let mut input = create_product_input();
    input.translations[0].handle = Some(unique_slug("inventory-visible-product-en"));
    input.translations[1].handle = Some(unique_slug("inventory-visible-product-de"));
    input.variants[0].sku = Some("GRAPHQL-INVENTORY-SKU-1".to_string());
    input.variants[0].inventory_quantity = 8;
    let created = catalog
        .create_product(tenant_id, actor_id, input)
        .await
        .expect("product should be created");
    let published = catalog
        .publish_product(tenant_id, actor_id, created.id)
        .await
        .expect("product should be published");
    let handle = published
        .translations
        .iter()
        .find(|translation| translation.locale == "de")
        .map(|translation| translation.handle.clone())
        .expect("product should have de handle");

    set_stock_location_channel_visibility(&db, tenant_id, &["mobile-app"]).await;

    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context_with_channel(tenant_id, "de", channel_id, "web-store"),
        None,
    );

    let query = format!(
        r#"
        query {{
          storefrontProduct(locale: "de", handle: "{handle}") {{
            variants {{
              sku
              inventoryQuantity
              inStock
            }}
          }}
        }}
        "#
    );
    let response = schema.execute(Request::new(query)).await;
    assert!(
        response.errors.is_empty(),
        "unexpected GraphQL errors for inventory visibility: {:?}",
        response.errors
    );
    let json = response
        .data
        .into_json()
        .expect("GraphQL response must serialize");

    assert_eq!(
        json["storefrontProduct"]["variants"][0]["sku"],
        Value::from("GRAPHQL-INVENTORY-SKU-1")
    );
    assert_eq!(
        json["storefrontProduct"]["variants"][0]["inventoryQuantity"],
        Value::from(0)
    );
    assert_eq!(
        json["storefrontProduct"]["variants"][0]["inStock"],
        Value::from(false)
    );
}

#[tokio::test]
async fn storefront_graphql_rejects_inactive_channel() {
    let (db, _, _) = setup().await;
    let tenant_id = Uuid::new_v4();
    let channel_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    seed_active_channel_fixture(&db, tenant_id, channel_id, "web-store", false).await;

    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context_with_channel(tenant_id, "de", channel_id, "web-store"),
        None,
    );

    let mutation = r#"
        mutation {
          createStorefrontCart(
            input: {
              email: "buyer@example.com"
              currencyCode: "eur"
              locale: "de"
            }
          ) {
            cart { id }
          }
        }
    "#;
    let response = schema.execute(Request::new(mutation)).await;
    assert_eq!(response.errors.len(), 1, "expected module gate error");
    let error = &response.errors[0];
    assert_eq!(
        error.message,
        "Cart is not available in this storefront scope"
    );
    assert!(matches!(
        error
            .extensions
            .as_ref()
            .and_then(|extensions| extensions.get("code")),
        Some(async_graphql::Value::String(code)) if code == "MODULE_NOT_ENABLED"
    ));

    let query = r#"
        query {
          storefrontProduct(locale: "de", id: "00000000-0000-0000-0000-000000000000") {
            id
          }
        }
    "#;
    let query_response = schema.execute(Request::new(query)).await;
    assert_eq!(
        query_response.errors.len(),
        1,
        "expected module gate error for storefrontProduct"
    );
    let query_error = &query_response.errors[0];
    assert!(
        query_error.message.contains("channel is unavailable"),
        "unexpected query error message: {}",
        query_error.message
    );
    assert!(matches!(
        query_error
            .extensions
            .as_ref()
            .and_then(|extensions| extensions.get("code")),
        Some(async_graphql::Value::String(code)) if code == "MODULE_NOT_ENABLED"
    ));
}

#[tokio::test]
async fn catalog_identity_is_stable_and_inventory_is_reserved_after_staged_checkout() {
    let (db, catalog, cart_service, checkout, fulfillment) = setup_checkout().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;

    let created = catalog
        .create_product(tenant_id, actor_id, create_product_input())
        .await
        .unwrap();
    let published = catalog
        .publish_product(tenant_id, actor_id, created.id)
        .await
        .unwrap();
    let published_variant = published
        .variants
        .first()
        .expect("published product must have variant");

    let mut before = serde_json::to_value(
        catalog
            .get_product(tenant_id, published.id)
            .await
            .expect("legacy catalog read path must resolve published product before checkout"),
    )
    .expect("product response must serialize");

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
                metadata: serde_json::json!({ "source": "legacy-checkout-parity" }),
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
                currency_code: "eur".to_string(),
                amount: Decimal::from_str("9.99").expect("valid decimal"),
                provider_id: None,
                allowed_shipping_profile_slugs: None,
                metadata: serde_json::json!({ "source": "legacy-checkout-parity" }),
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
                currency_code: "eur".to_string(),
                metadata: serde_json::json!({ "source": "legacy-checkout-parity" }),
            },
        )
        .await
        .unwrap();
    let cart = cart_service
        .add_line_item(
            tenant_id,
            cart.id,
            AddCartLineItemInput {
                product_id: Some(published.id),
                variant_id: Some(published_variant.id),
                fulfillment_requirement: CartLineFulfillmentRequirement::Physical,
                shipping_profile_slug: None,
                sku: published_variant.sku.clone(),
                title: "Parity Product".to_string(),
                quantity: 1,
                unit_price: Decimal::from_str("19.99").expect("valid decimal"),
                metadata: serde_json::json!({ "source": "legacy-checkout-parity" }),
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
                create_fulfillment: true,
                metadata: serde_json::json!({ "source": "legacy-checkout-parity" }),
            },
        )
        .await
        .unwrap();
    assert_eq!(completed.cart.status, "completed");
    assert_eq!(completed.order.status, "paid");

    let after = serde_json::to_value(
        catalog
            .get_product(tenant_id, published.id)
            .await
            .expect("legacy catalog read path must resolve published product after checkout"),
    )
    .expect("product response must serialize");

    let available_before = before["variants"][0]["inventory_quantity"]
        .as_i64()
        .unwrap();
    assert_eq!(
        after["variants"][0]["inventory_quantity"].as_i64(),
        Some(available_before - 1)
    );
    before["variants"][0]["inventory_quantity"] = serde_json::json!(available_before - 1);
    assert_eq!(before, after);
    assert_eq!(
        after["translations"][0]["title"],
        Value::from("Parity Product")
    );
}

#[tokio::test]
async fn admin_catalog_graphql_applies_vendor_filter_before_pagination() {
    let (db, catalog, _) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;

    async fn create_vendor_product(
        catalog: &CatalogService,
        tenant_id: Uuid,
        actor_id: Uuid,
        vendor: &str,
        slug: &str,
        sku: &str,
    ) {
        let mut input = create_product_input();
        input.vendor = Some(vendor.to_string());
        input.translations[0].title = slug.to_string();
        input.translations[0].handle = Some(unique_slug(slug));
        input.variants[0].sku = Some(sku.to_string());
        catalog
            .create_product(tenant_id, actor_id, input)
            .await
            .expect("vendor test product should be created");
    }

    create_vendor_product(
        &catalog,
        tenant_id,
        actor_id,
        "Acme",
        "Acme First",
        "ACME-1",
    )
    .await;
    create_vendor_product(
        &catalog,
        tenant_id,
        actor_id,
        "Acme",
        "Acme Second",
        "ACME-2",
    )
    .await;
    create_vendor_product(
        &catalog,
        tenant_id,
        actor_id,
        "Other",
        "Other Vendor",
        "OTHER-1",
    )
    .await;

    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id, "en"),
        Some(auth_context(tenant_id)),
    );

    let first_page = schema
        .execute(Request::new(format!(
            r#"
            query {{
              adminProductCatalog(
                tenantId: "{tenant_id}",
                locale: "en",
                filter: {{ vendor: "Acme", page: 1, perPage: 1 }}
              ) {{
                total
                page
                perPage
                hasNext
                items {{ vendor title }}
              }}
            }}
            "#
        )))
        .await;
    assert!(
        first_page.errors.is_empty(),
        "vendor-filtered admin catalog query failed: {:#?}",
        first_page.errors
    );
    let first_page = first_page
        .data
        .into_json()
        .expect("admin catalog page should serialize");
    assert_eq!(first_page["adminProductCatalog"]["total"], Value::from(2));
    assert_eq!(first_page["adminProductCatalog"]["page"], Value::from(1));
    assert_eq!(first_page["adminProductCatalog"]["perPage"], Value::from(1));
    assert_eq!(
        first_page["adminProductCatalog"]["hasNext"],
        Value::from(true)
    );
    assert_eq!(
        first_page["adminProductCatalog"]["items"][0]["vendor"],
        Value::from("Acme")
    );

    let second_page = schema
        .execute(Request::new(format!(
            r#"
            query {{
              adminProductCatalog(
                tenantId: "{tenant_id}",
                locale: "en",
                filter: {{ vendor: "Acme", page: 2, perPage: 1 }}
              ) {{
                total
                page
                perPage
                hasNext
                items {{ vendor title }}
              }}
            }}
            "#
        )))
        .await;
    assert!(
        second_page.errors.is_empty(),
        "second vendor-filtered admin catalog page failed: {:#?}",
        second_page.errors
    );
    let second_page = second_page
        .data
        .into_json()
        .expect("second admin catalog page should serialize");
    assert_eq!(second_page["adminProductCatalog"]["total"], Value::from(2));
    assert_eq!(second_page["adminProductCatalog"]["page"], Value::from(2));
    assert_eq!(
        second_page["adminProductCatalog"]["hasNext"],
        Value::from(false)
    );
    assert_eq!(
        second_page["adminProductCatalog"]["items"][0]["vendor"],
        Value::from("Acme")
    );
}

#[tokio::test]
async fn category_delete_graphql_requires_manage_permission() {
    let (db, _, _) = setup().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id, "en"),
        Some(auth_context(tenant_id)),
    );
    let category_id = Uuid::new_v4();
    let read = schema.execute(Request::new(format!(
        r#"{{ catalogCategoryDeletePreflight(tenantId: "{tenant_id}", categoryId: "{category_id}") {{ categoryId dependencies }} }}"#,
    ))).await;
    let write = schema.execute(Request::new(format!(
        r#"mutation {{ deleteCatalogCategory(idempotencyKey: "read-only-category-delete", input: {{
            categoryId: "{category_id}", expectedOwnerRevision: "1", expectedPosition: 0
        }}) }}"#,
    ))).await;
    for response in [read, write] {
        assert_eq!(response.errors.len(), 1, "{:#?}", response.errors);
        assert_eq!(
            response.errors[0].message,
            "Permission denied: products:manage required"
        );
    }
}
