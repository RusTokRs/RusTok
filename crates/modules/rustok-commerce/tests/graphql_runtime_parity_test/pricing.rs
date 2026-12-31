use super::*;

use rustok_api::{
    HostRuntimeContext, ModuleEffectivePolicyDecisionView, ModuleEffectivePolicySelectionSource,
    ModuleEffectivePolicyView, PortActor, PortContext, PortError,
    graphql::GraphqlRuntimeInputs,
    module_policy::{
        ModuleEffectivePolicyReader, ModuleEffectivePolicyReaderError,
        SharedModuleEffectivePolicyReader,
    },
};
use rustok_channel_ports::{
    ActiveChannelOption, ActiveChannelSelection, ActiveChannelSelectionPort,
    CHANNEL_ACTIVE_SELECTION_CLAIM, CHANNEL_PUBLIC_OPTIONS_READ_CLAIM,
    ChannelPublicOptionsReadPort, ChannelSelection,
};

struct CommerceAvailable;

#[async_trait::async_trait]
impl ModuleEffectivePolicyReader for CommerceAvailable {
    async fn resolve(
        &self,
        _: Uuid,
    ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
        Ok(ModuleEffectivePolicyView {
            policy_revision: "test".into(),
            decisions: vec![ModuleEffectivePolicyDecisionView {
                module_slug: "commerce".into(),
                enabled: true,
                selection_source: ModuleEffectivePolicySelectionSource::ManifestDefault,
                denial_reasons: Vec::new(),
                policy_revision: "test".into(),
            }],
        })
    }
}

fn pricing_graphql_host(db: &DatabaseConnection) -> HostRuntimeContext {
    HostRuntimeContext::new(db.clone()).with_shared_value(SharedModuleEffectivePolicyReader(
        Arc::new(CommerceAvailable),
    ))
}

// This is an explicit fixture composition, not resolver-side reconstruction.
fn with_selected_fixture_pricing(
    host: HostRuntimeContext,
    db: &DatabaseConnection,
) -> HostRuntimeContext {
    let events = mock_non_durable_event_bus();
    let channel = host.shared_get::<ActiveChannelSelectionPortArc>();
    let product = rustok_product::ProductCatalogReadRuntime::in_process(db.clone(), events.clone());
    let service = rustok_pricing::PricingService::new_with_product_catalog_read_runtime(
        db.clone(),
        events,
        product,
    )
    .with_channel_selection(channel)
    .with_region_read_port(Some(rustok_region::in_process_region_read_port(db.clone())));
    let port: Arc<dyn rustok_pricing::PricingReadPort> = Arc::new(
        rustok_pricing::InProcessPricingReadPort::from_service(service),
    );
    host.with_shared_value(Some(port))
}
type ActiveChannelSelectionPortArc = Arc<dyn ActiveChannelSelectionPort>;

fn pricing_graphql_inputs(
    db: &DatabaseConnection,
    port: Option<Arc<dyn ChannelPublicOptionsReadPort>>,
) -> GraphqlRuntimeInputs {
    let mut host = pricing_graphql_host(db);
    if let Some(port) = port {
        host = host.with_shared_value(port);
    }
    GraphqlRuntimeInputs::new(host)
}

struct SelectedPricingChannel {
    tenant: Uuid,
    id: Uuid,
    allow: bool,
    identity_calls: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl ActiveChannelSelectionPort for SelectedPricingChannel {
    async fn resolve_active_selection(
        &self,
        context: PortContext,
        selector: ChannelSelection,
    ) -> Result<ActiveChannelSelection, PortError> {
        self.identity_calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(context.tenant_id, self.tenant.to_string());
        assert_eq!(context.claims, [CHANNEL_ACTIVE_SELECTION_CLAIM]);
        assert_eq!(
            selector,
            ChannelSelection::IdAndSlug {
                id: self.id,
                slug: "web".into()
            }
        );
        if !self.allow {
            return Err(PortError::not_found(
                "channel.inactive",
                "Channel not found",
            ));
        }
        Ok(ActiveChannelSelection {
            tenant_id: self.tenant,
            id: self.id,
            slug: "web".into(),
        })
    }
}

#[tokio::test]
async fn storefront_graphql_pricing_uses_host_channel_admission_and_selection() {
    use std::sync::atomic::Ordering;

    // Only Pricing tables are present. Neither admission nor selection can use
    // locally constructed Channel services on the host's database.
    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    rustok_pricing::ensure_pricing_tables(&db).await.unwrap();
    let tenant = Uuid::new_v4();
    let channel = Uuid::new_v4();
    let sale =
        seed_active_price_list(&db, tenant, "Web sale", Some(channel), Some("web"), None).await;
    seed_active_price_list(
        &db,
        tenant,
        "Other sale",
        Some(Uuid::new_v4()),
        Some("other"),
        None,
    )
    .await;
    let schema = build_schema(
        &db,
        tenant_context(tenant),
        request_context_with_channel(tenant, "en", channel, "web"),
        None,
    );
    let selected = Arc::new(SelectedPricingChannel {
        tenant,
        id: channel,
        allow: true,
        identity_calls: Default::default(),
    });
    let denied = Arc::new(SelectedPricingChannel {
        tenant,
        id: channel,
        allow: false,
        identity_calls: Default::default(),
    });
    let identity: Arc<dyn ActiveChannelSelectionPort> = selected.clone();
    let denied_admission: Arc<dyn ActiveChannelSelectionPort> = denied.clone();
    let host = pricing_graphql_host(&db);
    let document = "{ storefrontActivePriceLists { id channelSlug } }";
    let execute = |host| {
        schema.execute(Request::new(document).data(GraphqlRuntimeInputs::new(
            with_selected_fixture_pricing(host, &db),
        )))
    };

    let success = execute(host.clone().with_shared_value(identity.clone())).await;
    assert!(success.errors.is_empty(), "{:?}", success.errors);
    let data = success.data.into_json().unwrap();
    assert_eq!(
        data["storefrontActivePriceLists"],
        serde_json::json!([
            {"id": sale, "channelSlug": "web"}
        ])
    );
    assert_eq!(selected.identity_calls.load(Ordering::Relaxed), 2);

    for (host, message) in [
        (
            host.clone().with_shared_value(denied_admission),
            "The current storefront channel is unavailable",
        ),
        (host.clone(), "Commerce availability could not be verified"),
    ] {
        let refused = execute(host).await;
        assert_eq!(refused.errors.len(), 1, "{:?}", refused.errors);
        assert_eq!(refused.errors[0].message, message);
    }
    assert_eq!(selected.identity_calls.load(Ordering::Relaxed), 2);
}

struct PricingDirectory {
    tenant: Uuid,
    calls: Arc<std::sync::atomic::AtomicUsize>,
    answer: Result<Vec<ActiveChannelOption>, PortError>,
}

#[async_trait::async_trait]
impl ChannelPublicOptionsReadPort for PricingDirectory {
    async fn list_active_channel_options(
        &self,
        context: PortContext,
    ) -> Result<Vec<ActiveChannelOption>, PortError> {
        self.calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(context.tenant_id, self.tenant.to_string());
        assert_eq!(context.actor, PortActor::service("commerce"));
        assert_eq!(context.locale, "de");
        assert_eq!(context.correlation_id, "pricing-directory-test");
        assert_eq!(context.claims, [CHANNEL_PUBLIC_OPTIONS_READ_CLAIM]);
        assert_eq!(context.deadline_ms, Some(2_000));
        self.answer.clone()
    }
}

#[tokio::test]
async fn storefront_graphql_pricing_directory_uses_only_the_selected_owner_port() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    // Deliberately no Channel schema: a concrete-service fallback cannot pass.
    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    let tenant = Uuid::new_v4();
    let request = RequestContext {
        tenant_id: tenant,
        user_id: None,
        channel_id: None,
        channel_slug: None,
        channel_resolution_source: None,
        locale: "de".into(),
        correlation_id: "pricing-directory-test".into(),
    };
    let schema = Schema::build(
        CommerceQuery,
        async_graphql::EmptyMutation,
        EmptySubscription,
    )
    .data(db.clone())
    .data(tenant_context(tenant))
    .finish();
    let document = "{ storefrontPricingChannels { id slug name isActive isDefault status } }";
    let calls = Arc::new(AtomicUsize::new(0));
    let rows: Vec<_> = (0..251)
        .map(|i| ActiveChannelOption {
            id: Uuid::new_v4(),
            slug: format!("channel-{i}"),
            name: format!("Kanal {i}"),
            is_default: i == 0,
        })
        .collect();
    let provider: Arc<dyn ChannelPublicOptionsReadPort> = Arc::new(PricingDirectory {
        tenant,
        calls: calls.clone(),
        answer: Ok(rows.clone()),
    });
    let inputs = pricing_graphql_inputs(&db, Some(provider));
    let answer = schema
        .execute(
            Request::new(document)
                .data(request.clone())
                .data(inputs.clone()),
        )
        .await;
    assert!(answer.errors.is_empty(), "{:?}", answer.errors);
    let payload = answer.data.into_json().unwrap();
    let projected = payload["storefrontPricingChannels"].as_array().unwrap();
    assert_eq!(projected.len(), rows.len());
    for (actual, expected) in projected.iter().zip(&rows) {
        assert_eq!(
            actual,
            &serde_json::json!({
                "id": expected.id, "slug": expected.slug, "name": expected.name,
                "isActive": true, "isDefault": expected.is_default, "status": "active"
            })
        );
    }
    for denied in [
        Request::new(format!(
            "{{ storefrontPricingChannels(tenantId: \"{}\") {{ id }} }}",
            Uuid::new_v4()
        ))
        .data(request.clone()),
        Request::new(document).data(RequestContext {
            tenant_id: Uuid::new_v4(),
            ..request.clone()
        }),
    ] {
        let denied = schema.execute(denied.data(inputs.clone())).await;
        assert_eq!(denied.errors.len(), 1);
        assert_eq!(
            denied.errors[0].message,
            "Storefront catalog reads must use the current tenant"
        );
    }
    assert_eq!(calls.load(Ordering::Relaxed), 1);

    let failing: Arc<dyn ChannelPublicOptionsReadPort> = Arc::new(PricingDirectory {
        tenant,
        calls: calls.clone(),
        answer: Err(PortError::unavailable(
            "private.code",
            "private backend details",
        )),
    });
    for port in [Some(failing), None] {
        let failed = schema
            .execute(
                Request::new(document)
                    .data(request.clone())
                    .data(pricing_graphql_inputs(&db, port)),
            )
            .await;
        assert_eq!(failed.errors.len(), 1);
        let error = &failed.errors[0];
        assert_eq!(error.message, "Channel data is temporarily unavailable");
        let extensions = error.extensions.as_ref().unwrap();
        assert_eq!(
            extensions.get("code"),
            Some(&async_graphql::Value::from(
                "CHANNEL_TEMPORARILY_UNAVAILABLE"
            ))
        );
        assert_eq!(
            extensions.get("retryable"),
            Some(&async_graphql::Value::from(true))
        );
    }
    assert_eq!(calls.load(Ordering::Relaxed), 2);
}

#[tokio::test]
async fn storefront_graphql_pricing_helpers_respect_explicit_channel_override() {
    let (db, _catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let web_channel_id = Uuid::new_v4();
    let mobile_channel_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    seed_active_channel_fixture(&db, tenant_id, web_channel_id, "web-store", true).await;
    seed_active_channel_fixture(&db, tenant_id, mobile_channel_id, "mobile-app", true).await;

    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "UPDATE channels SET is_default = true WHERE id = ?",
        [web_channel_id.into()],
    ))
    .await
    .unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "INSERT INTO channel_translations (tenant_id, channel_id, locale, name)
         VALUES (?, ?, 'en', 'English web store'), (?, ?, 'de', 'Webshop')",
        [
            tenant_id.into(),
            web_channel_id.into(),
            tenant_id.into(),
            web_channel_id.into(),
        ],
    ))
    .await
    .unwrap();

    let other_tenant = Uuid::new_v4();
    rustok_test_host::insert_project(
        &db,
        other_tenant,
        "Parity Tenant",
        "foreign-pricing-tenant",
        "en",
        None,
    )
    .await
    .unwrap();
    seed_active_channel_fixture(&db, other_tenant, Uuid::new_v4(), "foreign", true).await;
    let inactive_channel = Uuid::new_v4();
    seed_active_channel_fixture(&db, tenant_id, inactive_channel, "inactive", true).await;
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "UPDATE channels SET is_active = false WHERE id = ?",
        [inactive_channel.into()],
    ))
    .await
    .unwrap();

    let global_list_id =
        seed_active_price_list(&db, tenant_id, "Global Sale", None, None, Some("12.5")).await;
    let web_list_id = seed_active_price_list(
        &db,
        tenant_id,
        "Web Sale",
        Some(web_channel_id),
        Some("web-store"),
        None,
    )
    .await;
    let mobile_list_id = seed_active_price_list(
        &db,
        tenant_id,
        "Mobile Sale",
        Some(mobile_channel_id),
        Some("mobile-app"),
        None,
    )
    .await;

    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context_with_channel(tenant_id, "de", web_channel_id, "web-store"),
        None,
    );
    let response = schema
        .execute(Request::new(format!(
            r#"
            query {{
              storefrontPricingChannels {{
                id
                slug
                name
              }}
              requestScoped: storefrontActivePriceLists {{
                id
                channelSlug
                adjustmentPercent
              }}
              explicitMobile: storefrontActivePriceLists(
                channelId: "{mobile_channel_id}",
                channelSlug: "mobile-app"
              ) {{
                id
                channelSlug
              }}
              mobileIdOnly: storefrontActivePriceLists(channelId: "{mobile_channel_id}") {{ id channelSlug }}
              mobileSlugOnly: storefrontActivePriceLists(channelSlug: "mobile-app") {{ id channelSlug }}
            }}
            "#
        )).data(GraphqlRuntimeInputs::new(
            with_selected_fixture_pricing(pricing_graphql_host(&db)
                .with_shared_value(rustok_channel::ports::in_process_public_options_read_port(db.clone()))
                .with_shared_value(rustok_channel::ports::in_process_active_selection_port(db.clone())), &db),
        )))
        .await;
    assert!(
        response.errors.is_empty(),
        "unexpected storefront pricing helper GraphQL errors: {:?}",
        response.errors
    );
    let json = response
        .data
        .into_json()
        .expect("GraphQL response must serialize");

    assert_eq!(json["mobileIdOnly"], json["explicitMobile"]);
    assert_eq!(json["mobileSlugOnly"], json["explicitMobile"]);

    let channel_slugs = json["storefrontPricingChannels"]
        .as_array()
        .expect("channels should be an array")
        .iter()
        .filter_map(|item| item["slug"].as_str().map(ToOwned::to_owned))
        .collect::<Vec<_>>();
    assert!(channel_slugs.contains(&"web-store".to_string()));
    assert!(channel_slugs.contains(&"mobile-app".to_string()));
    assert_eq!(channel_slugs, ["web-store", "mobile-app"]);
    assert_eq!(
        json["storefrontPricingChannels"][0]["name"],
        "English web store"
    );

    let request_scoped_ids = json["requestScoped"]
        .as_array()
        .expect("request-scoped lists should be an array")
        .iter()
        .filter_map(|item| item["id"].as_str().map(ToOwned::to_owned))
        .collect::<Vec<_>>();
    assert!(request_scoped_ids.contains(&global_list_id.to_string()));
    assert!(request_scoped_ids.contains(&web_list_id.to_string()));
    assert!(!request_scoped_ids.contains(&mobile_list_id.to_string()));

    let explicit_mobile_ids = json["explicitMobile"]
        .as_array()
        .expect("explicit mobile lists should be an array")
        .iter()
        .filter_map(|item| item["id"].as_str().map(ToOwned::to_owned))
        .collect::<Vec<_>>();
    assert!(explicit_mobile_ids.contains(&global_list_id.to_string()));
    assert!(explicit_mobile_ids.contains(&mobile_list_id.to_string()));
    assert!(!explicit_mobile_ids.contains(&web_list_id.to_string()));

    let global_rule = json["requestScoped"]
        .as_array()
        .expect("request-scoped lists should be an array")
        .iter()
        .find(|item| item["id"] == global_list_id.to_string())
        .expect("global list should be present");
    assert_eq!(global_rule["adjustmentPercent"], Value::from("12.5"));
}

#[tokio::test]
async fn storefront_graphql_active_price_lists_clear_rule_metadata_without_stale_state() {
    let (db, _catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    let price_list_id =
        seed_active_price_list(&db, tenant_id, "Global Sale", None, None, Some("12.5")).await;

    embedded_pricing_service(db.clone(), mock_non_durable_event_bus())
        .with_channel_runtime(Some(rustok_pricing::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
        )))
        .set_price_list_percentage_rule(tenant_id, actor_id, price_list_id, None)
        .await
        .expect("rule clear should succeed");

    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id, "de"),
        None,
    );
    let response = schema
        .execute(Request::new(
            r#"
            query {
              storefrontActivePriceLists {
                id
                ruleKind
                adjustmentPercent
              }
            }
            "#,
        ))
        .await;
    assert!(
        response.errors.is_empty(),
        "unexpected storefront active price lists GraphQL errors: {:?}",
        response.errors
    );
    let json = response
        .data
        .into_json()
        .expect("GraphQL response must serialize");
    let option = json["storefrontActivePriceLists"]
        .as_array()
        .expect("price lists should be an array")
        .iter()
        .find(|item| item["id"] == price_list_id.to_string())
        .expect("cleared price list should stay visible");

    assert_eq!(option["ruleKind"], Value::Null);
    assert_eq!(option["adjustmentPercent"], Value::Null);
}

#[tokio::test]
async fn storefront_graphql_active_price_lists_respect_scope_update_boundary() {
    let (db, _catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let web_channel_id = Uuid::new_v4();
    let mobile_channel_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    seed_active_channel_fixture(&db, tenant_id, web_channel_id, "web-store", true).await;
    seed_active_channel_fixture(&db, tenant_id, mobile_channel_id, "mobile-app", true).await;
    let price_list_id =
        seed_active_price_list(&db, tenant_id, "Movable Sale", None, None, Some("10")).await;

    embedded_pricing_service(db.clone(), mock_non_durable_event_bus())
        .with_channel_runtime(Some(rustok_pricing::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
        )))
        .set_price_list_scope(
            tenant_id,
            actor_id,
            price_list_id,
            Some(web_channel_id),
            Some("web-store".to_string()),
        )
        .await
        .expect("scope update should succeed");

    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context_with_channel(tenant_id, "de", web_channel_id, "web-store"),
        None,
    );
    let response = schema
        .execute(Request::new(format!(
            r#"
            query {{
              requestScoped: storefrontActivePriceLists {{
                id
                channelSlug
              }}
              explicitMobile: storefrontActivePriceLists(
                channelId: "{mobile_channel_id}",
                channelSlug: "mobile-app"
              ) {{
                id
              }}
            }}
            "#
        )))
        .await;
    assert!(
        response.errors.is_empty(),
        "unexpected storefront scope-update GraphQL errors: {:?}",
        response.errors
    );
    let json = response
        .data
        .into_json()
        .expect("GraphQL response must serialize");

    assert!(
        json["requestScoped"]
            .as_array()
            .expect("request-scoped lists should be an array")
            .iter()
            .any(|item| item["id"] == price_list_id.to_string()
                && item["channelSlug"] == "web-store"),
        "updated list should be visible in matching channel scope"
    );
    assert!(
        !json["explicitMobile"]
            .as_array()
            .expect("mobile lists should be an array")
            .iter()
            .any(|item| item["id"] == price_list_id.to_string()),
        "updated list should not leak into a different channel scope"
    );
}

#[tokio::test]
async fn admin_graphql_pricing_product_applies_price_list_rule_without_override() {
    let (db, catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;

    let created = catalog
        .create_product(tenant_id, actor_id, create_product_input())
        .await
        .expect("product should be created");
    let variant = created
        .variants
        .first()
        .expect("product should include a variant");
    let price_list_id = seed_active_price_list(&db, tenant_id, "Rule Sale", None, None, None).await;

    let pricing = embedded_pricing_service(db.clone(), mock_non_durable_event_bus())
        .with_channel_runtime(Some(rustok_pricing::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
        )));
    pricing
        .set_price(
            tenant_id,
            actor_id,
            variant.id,
            "EUR",
            Decimal::from_str("20.00").unwrap(),
            None,
        )
        .await
        .expect("base price should be updated");
    pricing
        .set_price_list_percentage_rule(
            tenant_id,
            actor_id,
            price_list_id,
            Some(Decimal::from_str("15").unwrap()),
        )
        .await
        .expect("rule should be stored");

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
              adminPricingProduct(
                tenantId: "{tenant_id}",
                id: "{product_id}",
                locale: "en",
                currencyCode: "EUR",
                priceListId: "{price_list_id}",
                quantity: 1
              ) {{
                variants {{
                  effectivePrice {{
                    amount
                    compareAtAmount
                    discountPercent
                    priceListId
                    onSale
                  }}
                }}
              }}
            }}
            "#,
            product_id = created.id,
        )))
        .await;
    assert!(
        response.errors.is_empty(),
        "unexpected admin rule-driven pricing GraphQL errors: {:?}",
        response.errors
    );
    let json = response
        .data
        .into_json()
        .expect("GraphQL response must serialize");

    assert_eq!(
        json["adminPricingProduct"]["variants"][0]["effectivePrice"]["amount"],
        Value::from("17")
    );
    assert_eq!(
        json["adminPricingProduct"]["variants"][0]["effectivePrice"]["compareAtAmount"],
        Value::from("20")
    );
    assert_eq!(
        json["adminPricingProduct"]["variants"][0]["effectivePrice"]["discountPercent"],
        Value::from("15")
    );
    assert_eq!(
        json["adminPricingProduct"]["variants"][0]["effectivePrice"]["priceListId"],
        Value::from(price_list_id.to_string())
    );
    assert_eq!(
        json["adminPricingProduct"]["variants"][0]["effectivePrice"]["onSale"],
        Value::from(true)
    );
}

#[tokio::test]
async fn admin_graphql_pricing_product_prefers_explicit_override_over_price_list_rule() {
    let (db, catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;

    let created = catalog
        .create_product(tenant_id, actor_id, create_product_input())
        .await
        .expect("product should be created");
    let variant = created
        .variants
        .first()
        .expect("product should include a variant");
    let price_list_id = seed_active_price_list(&db, tenant_id, "Rule Sale", None, None, None).await;

    let pricing = embedded_pricing_service(db.clone(), mock_non_durable_event_bus())
        .with_channel_runtime(Some(rustok_pricing::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
        )));
    pricing
        .set_price(
            tenant_id,
            actor_id,
            variant.id,
            "EUR",
            Decimal::from_str("20.00").unwrap(),
            None,
        )
        .await
        .expect("base price should be updated");
    pricing
        .set_price_list_percentage_rule(
            tenant_id,
            actor_id,
            price_list_id,
            Some(Decimal::from_str("15").unwrap()),
        )
        .await
        .expect("rule should be stored");
    pricing
        .set_price_list_tier(
            tenant_id,
            actor_id,
            variant.id,
            price_list_id,
            "EUR",
            Decimal::from_str("14.00").unwrap(),
            Some(Decimal::from_str("20.00").unwrap()),
            None,
            None,
        )
        .await
        .expect("override row should be stored");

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
              adminPricingProduct(
                tenantId: "{tenant_id}",
                id: "{product_id}",
                locale: "en",
                currencyCode: "EUR",
                priceListId: "{price_list_id}",
                quantity: 1
              ) {{
                variants {{
                  effectivePrice {{
                    amount
                    compareAtAmount
                    discountPercent
                    priceListId
                  }}
                }}
              }}
            }}
            "#,
            product_id = created.id,
        )))
        .await;
    assert!(
        response.errors.is_empty(),
        "unexpected admin override precedence GraphQL errors: {:?}",
        response.errors
    );
    let json = response
        .data
        .into_json()
        .expect("GraphQL response must serialize");

    assert_eq!(
        json["adminPricingProduct"]["variants"][0]["effectivePrice"]["amount"],
        Value::from("14")
    );
    assert_eq!(
        json["adminPricingProduct"]["variants"][0]["effectivePrice"]["compareAtAmount"],
        Value::from("20")
    );
    assert_eq!(
        json["adminPricingProduct"]["variants"][0]["effectivePrice"]["discountPercent"],
        Value::from("30")
    );
    assert_eq!(
        json["adminPricingProduct"]["variants"][0]["effectivePrice"]["priceListId"],
        Value::from(price_list_id.to_string())
    );
}

#[tokio::test]
async fn admin_graphql_pricing_product_resolves_effective_price_for_explicit_channel() {
    let (db, catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let channel_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    seed_active_channel_fixture(&db, tenant_id, channel_id, "web-store", true).await;

    let created = catalog
        .create_product(tenant_id, actor_id, create_product_input())
        .await
        .expect("product should be created");
    let variant = created
        .variants
        .first()
        .expect("product should include a variant");
    embedded_pricing_service(db.clone(), mock_non_durable_event_bus())
        .with_channel_runtime(Some(rustok_pricing::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
        )))
        .set_prices(
            tenant_id,
            actor_id,
            variant.id,
            vec![rustok_commerce_foundation::dto::PriceInput {
                currency_code: "EUR".to_string(),
                channel_id: Some(channel_id),
                channel_slug: Some("web-store".to_string()),
                amount: Decimal::from_str("15.99").expect("valid decimal"),
                compare_at_amount: Some(Decimal::from_str("19.99").expect("valid decimal")),
            }],
        )
        .await
        .expect("channel-scoped price should be stored");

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
              adminPricingProduct(
                tenantId: "{tenant_id}",
                id: "{product_id}",
                locale: "en",
                currencyCode: "EUR",
                channelId: "{channel_id}",
                channelSlug: "web-store",
                quantity: 1
              ) {{
                id
                variants {{
                  id
                  prices {{
                    currencyCode
                    amount
                    channelId
                    channelSlug
                  }}
                  effectivePrice {{
                    currencyCode
                    amount
                    compareAtAmount
                    onSale
                    channelId
                    channelSlug
                  }}
                }}
              }}
            }}
            "#,
            product_id = created.id,
        )))
        .await;
    assert!(
        response.errors.is_empty(),
        "unexpected admin pricing product GraphQL errors: {:?}",
        response.errors
    );
    let json = response
        .data
        .into_json()
        .expect("GraphQL response must serialize");

    let prices = json["adminPricingProduct"]["variants"][0]["prices"]
        .as_array()
        .expect("prices should be an array");
    assert!(prices.iter().any(|item| {
        item["channelId"] == channel_id.to_string()
            && item["channelSlug"] == "web-store"
            && item["amount"] == "15.99"
    }));

    assert_eq!(
        json["adminPricingProduct"]["variants"][0]["effectivePrice"]["amount"],
        Value::from("15.99")
    );
    assert_eq!(
        json["adminPricingProduct"]["variants"][0]["effectivePrice"]["channelId"],
        Value::from(channel_id.to_string())
    );
    assert_eq!(
        json["adminPricingProduct"]["variants"][0]["effectivePrice"]["channelSlug"],
        Value::from("web-store")
    );
    assert_eq!(
        json["adminPricingProduct"]["variants"][0]["effectivePrice"]["compareAtAmount"],
        Value::from("19.99")
    );
    assert_eq!(
        json["adminPricingProduct"]["variants"][0]["effectivePrice"]["onSale"],
        Value::from(true)
    );
}

#[tokio::test]
async fn admin_graphql_pricing_product_keeps_compare_at_without_sale_semantics_when_amount_matches()
{
    let (db, catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;

    let created = catalog
        .create_product(tenant_id, actor_id, create_product_input())
        .await
        .expect("product should be created");
    let variant = created
        .variants
        .first()
        .expect("product should include a variant");
    embedded_pricing_service(db.clone(), mock_non_durable_event_bus())
        .with_channel_runtime(Some(rustok_pricing::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
        )))
        .set_price(
            tenant_id,
            actor_id,
            variant.id,
            "EUR",
            Decimal::from_str("19.99").expect("valid decimal"),
            Some(Decimal::from_str("19.99").expect("valid decimal")),
        )
        .await
        .expect("price should be updated");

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
              adminPricingProduct(
                tenantId: "{tenant_id}",
                id: "{product_id}",
                locale: "en",
                currencyCode: "EUR",
                quantity: 1
              ) {{
                variants {{
                  effectivePrice {{
                    amount
                    compareAtAmount
                    discountPercent
                    onSale
                  }}
                }}
              }}
            }}
            "#,
            product_id = created.id,
        )))
        .await;
    assert!(
        response.errors.is_empty(),
        "unexpected admin compare-at parity GraphQL errors: {:?}",
        response.errors
    );
    let json = response
        .data
        .into_json()
        .expect("GraphQL response must serialize");

    assert_eq!(
        json["adminPricingProduct"]["variants"][0]["effectivePrice"]["amount"],
        Value::from("19.99")
    );
    assert_eq!(
        json["adminPricingProduct"]["variants"][0]["effectivePrice"]["compareAtAmount"],
        Value::from("19.99")
    );
    assert_eq!(
        json["adminPricingProduct"]["variants"][0]["effectivePrice"]["discountPercent"],
        Value::Null
    );
    assert_eq!(
        json["adminPricingProduct"]["variants"][0]["effectivePrice"]["onSale"],
        Value::from(false)
    );
}

#[tokio::test]
async fn storefront_graphql_pricing_product_applies_channel_scoped_rule_only_for_matching_context()
{
    let (db, catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let web_channel_id = Uuid::new_v4();
    let mobile_channel_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    seed_active_channel_fixture(&db, tenant_id, web_channel_id, "web-store", true).await;
    seed_active_channel_fixture(&db, tenant_id, mobile_channel_id, "mobile-app", true).await;

    let created = catalog
        .create_product(tenant_id, actor_id, create_product_input())
        .await
        .expect("product should be created");
    let published = catalog
        .publish_product(tenant_id, actor_id, created.id)
        .await
        .expect("product should be published");
    let handle = published
        .translations
        .iter()
        .find(|item| item.locale == "en")
        .map(|item| item.handle.clone())
        .expect("published product should expose an English handle");
    let variant = published
        .variants
        .first()
        .expect("published product should include a variant");
    let price_list_id = seed_active_price_list(
        &db,
        tenant_id,
        "Web Rule Sale",
        Some(web_channel_id),
        Some("web-store"),
        None,
    )
    .await;

    let pricing = embedded_pricing_service(db.clone(), mock_non_durable_event_bus())
        .with_channel_runtime(Some(rustok_pricing::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
        )));
    assert_eq!(
        pricing
            .get_price(tenant_id, variant.id, "EUR")
            .await
            .expect("Pricing should read the initial catalog price"),
        Some(Decimal::from_str("19.99").unwrap()),
    );
    pricing
        .set_price(
            tenant_id,
            actor_id,
            variant.id,
            "EUR",
            Decimal::from_str("20.00").unwrap(),
            None,
        )
        .await
        .expect("base price should be updated");
    pricing
        .set_price_list_percentage_rule(
            tenant_id,
            actor_id,
            price_list_id,
            Some(Decimal::from_str("12.5").unwrap()),
        )
        .await
        .expect("rule should be stored");

    let web_schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context_with_channel(tenant_id, "en", web_channel_id, "web-store"),
        None,
    );
    let web_response = web_schema
        .execute(Request::new(format!(
            r#"
            query {{
              storefrontPricingProduct(
                tenantId: "{tenant_id}",
                handle: "{handle}",
                locale: "en",
                currencyCode: "EUR",
                priceListId: "{price_list_id}",
                quantity: 1
              ) {{
                variants {{
                  effectivePrice {{
                    amount
                    compareAtAmount
                    discountPercent
                    priceListId
                    channelSlug
                  }}
                }}
              }}
            }}
            "#
        )))
        .await;
    assert!(
        web_response.errors.is_empty(),
        "unexpected storefront matching-channel GraphQL errors: {:?}",
        web_response.errors
    );
    let web_json = web_response
        .data
        .into_json()
        .expect("GraphQL response must serialize");

    assert_eq!(
        web_json["storefrontPricingProduct"]["variants"][0]["effectivePrice"]["amount"],
        Value::from("17.5")
    );
    assert_eq!(
        web_json["storefrontPricingProduct"]["variants"][0]["effectivePrice"]["channelSlug"],
        Value::Null
    );

    let mobile_schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context_with_channel(tenant_id, "en", mobile_channel_id, "mobile-app"),
        None,
    );
    let mobile_response = mobile_schema
        .execute(Request::new(format!(
            r#"
            query {{
              storefrontPricingProduct(
                tenantId: "{tenant_id}",
                handle: "{handle}",
                locale: "en",
                currencyCode: "EUR",
                quantity: 1
              ) {{
                variants {{
                  effectivePrice {{
                    amount
                    priceListId
                    channelSlug
                  }}
                }}
              }}
            }}
            "#
        )))
        .await;
    assert!(
        mobile_response.errors.is_empty(),
        "unexpected storefront non-matching-channel GraphQL errors: {:?}",
        mobile_response.errors
    );
    let mobile_json = mobile_response
        .data
        .into_json()
        .expect("GraphQL response must serialize");

    assert_eq!(
        mobile_json["storefrontPricingProduct"]["variants"][0]["effectivePrice"]["amount"],
        Value::from("20")
    );
    assert_eq!(
        mobile_json["storefrontPricingProduct"]["variants"][0]["effectivePrice"]["priceListId"],
        Value::Null
    );
    assert_eq!(
        mobile_json["storefrontPricingProduct"]["variants"][0]["effectivePrice"]["channelSlug"],
        Value::Null
    );
}

#[tokio::test]
async fn detached_pricing_requires_explicit_independent_read_and_write_owners() {
    use rustok_pricing_ports::{PricingReadPort, PricingWritePort};

    let (db, catalog, _) = setup().await;
    let tenant = Uuid::new_v4();
    seed_tenant_context(&db, tenant).await;
    let product = catalog
        .create_product(tenant, Uuid::new_v4(), create_product_input())
        .await
        .unwrap();
    let events = support::outbox_event_bus(&db);
    let product_read =
        rustok_product::ProductCatalogReadRuntime::in_process(db.clone(), events.clone());
    let reader = rustok_pricing::in_process_pricing_read_port(
        db.clone(),
        events.clone(),
        product_read.clone(),
        None,
        None,
    );
    let writer = rustok_pricing::in_process_pricing_write_port(
        db.clone(),
        events.clone(),
        product_read,
        None,
    );
    // A real, populated local Pricing database is present solely for detached
    // admission. No event bus or native Pricing owner is supplied by the schema.
    let schema = Schema::build(
        CommerceQuery,
        CommerceMutation::default(),
        EmptySubscription,
    )
    .data(db.clone())
    .data(tenant_context(tenant))
    .data(request_context(tenant, "en"))
    .data(pricing_update_auth_context(tenant))
    .finish();
    let read = format!(
        r#"{{ adminPricingProduct(tenantId:"{tenant}",id:"{}",currencyCode:"EUR") {{
            variants {{ effectivePrice {{ amount }} }}
        }} }}"#,
        product.id
    );
    let write = format!(
        r#"mutation {{ updateAdminPricingVariantPrice(tenantId:"{tenant}",variantId:"{}",
            idempotencyKey:"selected-writer",input:{{currencyCode:"EUR",amount:"23"}}) {{ amount }} }}"#,
        product.variants[0].id
    );
    for req in [
        Request::new(&read).data(events.clone()),
        Request::new(&read)
            .data(events.clone())
            .data(reader.clone())
            .data(None::<Arc<dyn PricingReadPort>>),
        Request::new(&read)
            .data(reader.clone())
            .data(GraphqlRuntimeInputs::new(pricing_graphql_host(&db))),
    ] {
        let result = schema.execute(req).await;
        assert_eq!(result.errors.len(), 1, "{:?}", result.errors);
        assert_eq!(
            result.errors[0].extensions.as_ref().unwrap().get("code"),
            Some(&async_graphql::Value::from(
                "PRICING_TEMPORARILY_UNAVAILABLE"
            )),
        );
    }

    for req in [
        Request::new(&write)
            .data(events.clone())
            .data(reader.clone()),
        Request::new(&write)
            .data(events.clone())
            .data(writer.clone())
            .data(None::<Arc<dyn PricingWritePort>>),
        Request::new(&write)
            .data(writer.clone())
            .data(GraphqlRuntimeInputs::new(pricing_graphql_host(&db))),
    ] {
        let result = schema.execute(req).await;
        assert_eq!(result.errors.len(), 1, "{:?}", result.errors);
        assert_eq!(
            result.errors[0].extensions.as_ref().unwrap().get("code"),
            Some(&async_graphql::Value::from(
                "PRICING_TEMPORARILY_UNAVAILABLE"
            )),
        );
    }

    // Denied commands have no price side effect. Bare explicit read works
    // without a Commerce-side event bus. Optional Some supports the same owner.
    let result = schema
        .execute(Request::new(&read).data(reader.clone()))
        .await;
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(
        result.data.into_json().unwrap()["adminPricingProduct"]["variants"][0]["effectivePrice"]["amount"],
        "19.99"
    );
    let result = schema
        .execute(Request::new(&write).data(Some(writer)))
        .await;
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(
        result.data.into_json().unwrap()["updateAdminPricingVariantPrice"]["amount"],
        "23"
    );
    let result = schema.execute(Request::new(&read).data(Some(reader))).await;
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(
        result.data.into_json().unwrap()["adminPricingProduct"]["variants"][0]["effectivePrice"]["amount"],
        "23"
    );
}

#[tokio::test]
async fn detached_product_pricing_lifecycle_requires_selected_transaction_participant() {
    use sea_orm::{EntityTrait, PaginatorTrait};
    type Lifecycle = Arc<rustok_product::NativeProductPricingPort>;
    type Command = Arc<dyn rustok_product_ports::ProductCatalogCommandPort>;
    type ProductRead = Arc<dyn rustok_product_ports::ProductCatalogReadPort>;

    let (db, _, _) = setup().await;
    let tenant = Uuid::new_v4();
    seed_tenant_context(&db, tenant).await;
    let events = support::outbox_event_bus(&db);
    let participant: Lifecycle = rustok_pricing::in_process_product_pricing_port(
        Some(rustok_product::in_process_product_variant_pricing_reference_port()),
        events.clone(),
        None,
    );
    let inventory = rustok_inventory::in_process_product_inventory_port(
        crate::product_reference::transaction(),
        db.clone(),
        events.clone(),
    );
    let compose_command = |pricing| {
        rustok_product::ProductCatalogCommandRuntime::in_process_with_collaborators(
            db.clone(),
            events.clone(),
            pricing,
            Some(inventory.clone()),
            None,
        )
        .with_shipping_profile_port(Arc::new(rustok_commerce::ShippingProfileService::new(
            db.clone(),
        )))
        .unwrap()
        .command_port()
    };
    let command: Command = compose_command(Some(participant.clone()));
    let without_pricing: Command = compose_command(None);
    let catalog_read: ProductRead =
        rustok_product::ProductCatalogReadRuntime::in_process_with_collaborators(
            db.clone(),
            events.clone(),
            Some(participant.clone()),
            Some(inventory.clone()),
            None,
        )
        .read_port();
    let reader = rustok_pricing::in_process_pricing_read_port(
        db.clone(),
        events.clone(),
        rustok_product::ProductCatalogReadRuntime::in_process(db.clone(), events.clone()),
        None,
        None,
    );
    let mut auth = pricing_update_auth_context(tenant);
    auth.permissions.push(Permission::PRODUCTS_CREATE);
    let schema = Schema::build(
        CommerceQuery,
        CommerceMutation::default(),
        EmptySubscription,
    )
    .data(db.clone())
    .data(tenant_context(tenant))
    .data(request_context(tenant, "en"))
    .data(auth)
    .finish();
    let document = r#"mutation {
      createProduct(idempotencyKey:"price-lifecycle",input:{
        translations:[{locale:"en",title:"Selected lifecycle",handle:"selected-lifecycle"}],
        variants:[{sku:"SELECTED-LIFECYCLE",prices:[{currencyCode:"EUR",amount:"31"}]}]
      }) { id }
    }"#;
    let before = rustok_product::entities::product::Entity::find()
        .count(&db)
        .await
        .unwrap();
    // Unavailable dependencies retain the Product owner's existing reclaimable
    // receipt lease. Use independent keys to exercise both negative paths;
    // neither may publish the Product or write its initial price.
    for request in [
        Request::new(document.replace("price-lifecycle", "missing-lifecycle")).data(participant),
        Request::new(document.replace("price-lifecycle", "withdrawn-lifecycle"))
            .data(command.clone())
            .data(None::<Command>),
        Request::new(document.replace("price-lifecycle", "missing-pricing"))
            .data(Some(without_pricing.clone())),
    ] {
        let result = schema.execute(request).await;
        assert_eq!(result.errors.len(), 1, "{:?}", result.errors);
        assert_eq!(
            rustok_product::entities::product::Entity::find()
                .count(&db)
                .await
                .unwrap(),
            before,
            "missing Pricing must not persist Product or initial SKU"
        );
    }
    let result = schema
        .execute(Request::new(document).data(Some(command)))
        .await;
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    let created = result.data.into_json().unwrap()["createProduct"]["id"].clone();
    let product_read =
        format!(r#"{{ product(tenantId:"{tenant}",id:{created},locale:"en") {{ id }} }}"#);
    for request in [
        Request::new(&product_read),
        Request::new(&product_read)
            .data(catalog_read.clone())
            .data(None::<ProductRead>),
    ] {
        let result = schema.execute(request).await;
        assert_eq!(
            result.errors.len(),
            1,
            "missing or withdrawn Product reads must fail: {:?}",
            result.errors
        );
    }
    let selected = schema
        .execute(Request::new(&product_read).data(Some(catalog_read)))
        .await;
    assert!(selected.errors.is_empty(), "{:?}", selected.errors);
    assert_eq!(selected.data.into_json().unwrap()["product"]["id"], created);
    let read = format!(
        r#"{{ adminPricingProduct(tenantId:"{tenant}",id:{created},currencyCode:"EUR") {{
            variants {{ effectivePrice {{ amount }} }}
        }} }}"#
    );
    let result = schema.execute(Request::new(read).data(Some(reader))).await;
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(
        result.data.into_json().unwrap()["adminPricingProduct"]["variants"][0]["effectivePrice"]["amount"],
        "31"
    );
    let replay = schema
        .execute(Request::new(document).data(Some(without_pricing)))
        .await;
    assert!(replay.errors.is_empty(), "{:?}", replay.errors);
    assert_eq!(
        replay.data.into_json().unwrap()["createProduct"]["id"],
        created
    );
    assert_eq!(
        rustok_product::entities::product::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        before + 1
    );
}

#[tokio::test]
async fn admin_graphql_update_pricing_variant_price_returns_written_row() {
    let (db, catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    seed_active_channel_fixture(&db, tenant_id, Uuid::new_v4(), "web-store", true).await;

    let created = catalog
        .create_product(tenant_id, actor_id, create_product_input())
        .await
        .expect("product should be created");
    let variant = created
        .variants
        .first()
        .expect("product should include a variant");

    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id, "en"),
        Some(pricing_update_auth_context(tenant_id)),
    );
    let response = schema
        .execute(Request::new(format!(
            r#"
            mutation {{
              updateAdminPricingVariantPrice(
                tenantId: "{tenant_id}",
                variantId: "{variant_id}",
                input: {{
                  currencyCode: "usd",
                  amount: "79.00",
                  compareAtAmount: "100.00",
                  channelSlug: "WEB-STORE"
                }}
              ) {{
                currencyCode
                amount
                compareAtAmount
                discountPercent
                onSale
                channelSlug
              }}
            }}
            "#,
            variant_id = variant.id,
        )))
        .await;
    assert!(
        response.errors.is_empty(),
        "unexpected update pricing GraphQL errors: {:?}",
        response.errors
    );
    let json = response
        .data
        .into_json()
        .expect("GraphQL response must serialize");

    assert_eq!(
        json["updateAdminPricingVariantPrice"]["currencyCode"],
        Value::from("USD")
    );
    assert_eq!(
        json["updateAdminPricingVariantPrice"]["amount"],
        Value::from("79")
    );
    assert_eq!(
        json["updateAdminPricingVariantPrice"]["compareAtAmount"],
        Value::from("100")
    );
    assert_eq!(
        json["updateAdminPricingVariantPrice"]["discountPercent"],
        Value::from("21")
    );
    assert_eq!(
        json["updateAdminPricingVariantPrice"]["onSale"],
        Value::from(true)
    );
    assert_eq!(
        json["updateAdminPricingVariantPrice"]["channelSlug"],
        Value::from("web-store")
    );
}

#[tokio::test]
async fn admin_graphql_update_pricing_variant_price_supports_price_list_tier_scope() {
    let (db, catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let channel_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    seed_active_channel_fixture(&db, tenant_id, channel_id, "web-store", true).await;

    let created = catalog
        .create_product(tenant_id, actor_id, create_product_input())
        .await
        .expect("product should be created");
    let variant = created
        .variants
        .first()
        .expect("product should include a variant");
    let price_list_id = seed_active_price_list(
        &db,
        tenant_id,
        "Tiered Sale",
        Some(channel_id),
        Some("web-store"),
        None,
    )
    .await;

    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id, "en"),
        Some(pricing_update_auth_context(tenant_id)),
    );
    let response = schema
        .execute(Request::new(format!(
            r#"
            mutation {{
              updateAdminPricingVariantPrice(
                tenantId: "{tenant_id}",
                variantId: "{variant_id}",
                input: {{
                  currencyCode: "eur",
                  amount: "14.50",
                  compareAtAmount: "19.99",
                  priceListId: "{price_list_id}",
                  channelId: "{channel_id}",
                  channelSlug: "WEB-STORE",
                  minQuantity: 5,
                  maxQuantity: 9
                }}
              ) {{
                currencyCode
                amount
                compareAtAmount
                discountPercent
                onSale
                priceListId
                channelId
                channelSlug
                minQuantity
                maxQuantity
              }}
            }}
            "#,
            variant_id = variant.id,
        )))
        .await;
    assert!(
        response.errors.is_empty(),
        "unexpected price-list tier GraphQL errors: {:?}",
        response.errors
    );
    let json = response
        .data
        .into_json()
        .expect("GraphQL response must serialize");

    assert_eq!(
        json["updateAdminPricingVariantPrice"]["currencyCode"],
        Value::from("EUR")
    );
    assert_eq!(
        json["updateAdminPricingVariantPrice"]["amount"],
        Value::from("14.5")
    );
    assert_eq!(
        json["updateAdminPricingVariantPrice"]["compareAtAmount"],
        Value::from("19.99")
    );
    assert_eq!(
        json["updateAdminPricingVariantPrice"]["discountPercent"],
        Value::from("27.46")
    );
    assert_eq!(
        json["updateAdminPricingVariantPrice"]["onSale"],
        Value::from(true)
    );
    assert_eq!(
        json["updateAdminPricingVariantPrice"]["priceListId"],
        Value::from(price_list_id.to_string())
    );
    assert_eq!(
        json["updateAdminPricingVariantPrice"]["channelId"],
        Value::from(channel_id.to_string())
    );
    assert_eq!(
        json["updateAdminPricingVariantPrice"]["channelSlug"],
        Value::from("web-store")
    );
    assert_eq!(
        json["updateAdminPricingVariantPrice"]["minQuantity"],
        Value::from(5)
    );
    assert_eq!(
        json["updateAdminPricingVariantPrice"]["maxQuantity"],
        Value::from(9)
    );

    let persisted = embedded_pricing_service(db.clone(), mock_non_durable_event_bus())
        .with_channel_runtime(Some(rustok_pricing::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
        )))
        .get_variant_prices(tenant_id, variant.id)
        .await
        .expect("variant prices should load")
        .into_iter()
        .find(|price| {
            price.price_list_id == Some(price_list_id)
                && price.channel_id == Some(channel_id)
                && price.channel_slug.as_deref() == Some("web-store")
                && price.min_quantity == Some(5)
                && price.max_quantity == Some(9)
        })
        .expect("scoped price-list tier should persist");
    assert_eq!(persisted.amount, Decimal::from_str("14.50").unwrap());
    assert_eq!(
        persisted.compare_at_amount,
        Some(Decimal::from_str("19.99").unwrap())
    );
}

#[tokio::test]
async fn admin_graphql_update_pricing_variant_price_rejects_price_list_scope_mismatch() {
    let (db, catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let web_channel_id = Uuid::new_v4();
    let mobile_channel_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;

    let created = catalog
        .create_product(tenant_id, actor_id, create_product_input())
        .await
        .expect("product should be created");
    let variant = created
        .variants
        .first()
        .expect("product should include a variant");
    let price_list_id = seed_active_price_list(
        &db,
        tenant_id,
        "Tiered Sale",
        Some(web_channel_id),
        Some("web-store"),
        None,
    )
    .await;

    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id, "en"),
        Some(pricing_update_auth_context(tenant_id)),
    );
    let response = schema
        .execute(Request::new(format!(
            r#"
            mutation {{
              updateAdminPricingVariantPrice(
                tenantId: "{tenant_id}",
                variantId: "{variant_id}",
                input: {{
                  currencyCode: "eur",
                  amount: "14.50",
                  compareAtAmount: "19.99",
                  priceListId: "{price_list_id}",
                  channelId: "{mobile_channel_id}",
                  channelSlug: "mobile-app",
                  minQuantity: 5,
                  maxQuantity: 9
                }}
              ) {{
                currencyCode
              }}
            }}
            "#,
            variant_id = variant.id,
        )))
        .await;

    assert_eq!(response.errors.len(), 1);
    assert_eq!(response.errors[0].message, "Pricing request is invalid");
    assert_eq!(
        response.errors[0]
            .extensions
            .as_ref()
            .and_then(|ext| ext.get("code")),
        Some(&async_graphql::Value::String(
            "PRICING_REQUEST_INVALID".to_string()
        ))
    );

    let scoped_override = embedded_pricing_service(db.clone(), mock_non_durable_event_bus())
        .with_channel_runtime(Some(rustok_pricing::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
        )))
        .get_variant_prices(tenant_id, variant.id)
        .await
        .expect("variant prices should load")
        .into_iter()
        .find(|price| price.price_list_id == Some(price_list_id));
    assert!(scoped_override.is_none());
}

#[tokio::test]
async fn admin_graphql_preview_pricing_variant_discount_returns_typed_preview() {
    let (db, catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;

    let created = catalog
        .create_product(tenant_id, actor_id, create_product_input())
        .await
        .expect("product should be created");
    let variant = created
        .variants
        .first()
        .expect("product should include a variant");

    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id, "en"),
        Some(pricing_update_auth_context(tenant_id)),
    );
    let response = schema
        .execute(Request::new(format!(
            r#"
            mutation {{
              previewAdminPricingVariantDiscount(
                tenantId: "{tenant_id}",
                variantId: "{variant_id}",
                input: {{
                  currencyCode: "eur",
                  discountPercent: "10"
                }}
              ) {{
                kind
                currencyCode
                currentAmount
                baseAmount
                adjustedAmount
                adjustmentPercent
                compareAtAmount
              }}
            }}
            "#,
            variant_id = variant.id,
        )))
        .await;
    assert!(
        response.errors.is_empty(),
        "unexpected preview pricing GraphQL errors: {:?}",
        response.errors
    );
    let json = response
        .data
        .into_json()
        .expect("GraphQL response must serialize");

    assert_eq!(
        json["previewAdminPricingVariantDiscount"]["kind"],
        Value::from("percentage_discount")
    );
    assert_eq!(
        json["previewAdminPricingVariantDiscount"]["currencyCode"],
        Value::from("EUR")
    );
    assert_eq!(
        json["previewAdminPricingVariantDiscount"]["currentAmount"],
        Value::from("19.99")
    );
    assert_eq!(
        json["previewAdminPricingVariantDiscount"]["baseAmount"],
        Value::from("19.99")
    );
    assert_eq!(
        json["previewAdminPricingVariantDiscount"]["adjustedAmount"],
        Value::from("17.99")
    );
    assert_eq!(
        json["previewAdminPricingVariantDiscount"]["adjustmentPercent"],
        Value::from("10")
    );
    assert_eq!(
        json["previewAdminPricingVariantDiscount"]["compareAtAmount"],
        Value::from("19.99")
    );
}

#[tokio::test]
async fn admin_graphql_apply_pricing_variant_discount_updates_base_row() {
    let (db, catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;

    let created = catalog
        .create_product(tenant_id, actor_id, create_product_input())
        .await
        .expect("product should be created");
    let variant = created
        .variants
        .first()
        .expect("product should include a variant");

    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id, "en"),
        Some(pricing_update_auth_context(tenant_id)),
    );
    let response = schema
        .execute(Request::new(format!(
            r#"
            mutation {{
              applyAdminPricingVariantDiscount(
                tenantId: "{tenant_id}",
                variantId: "{variant_id}",
                input: {{
                  currencyCode: "eur",
                  discountPercent: "10"
                }}
              ) {{
                kind
                adjustedAmount
                compareAtAmount
              }}
            }}
            "#,
            variant_id = variant.id,
        )))
        .await;
    assert!(
        response.errors.is_empty(),
        "unexpected apply pricing GraphQL errors: {:?}",
        response.errors
    );
    let json = response
        .data
        .into_json()
        .expect("GraphQL response must serialize");

    assert_eq!(
        json["applyAdminPricingVariantDiscount"]["kind"],
        Value::from("percentage_discount")
    );
    assert_eq!(
        json["applyAdminPricingVariantDiscount"]["adjustedAmount"],
        Value::from("17.99")
    );
    assert_eq!(
        json["applyAdminPricingVariantDiscount"]["compareAtAmount"],
        Value::from("19.99")
    );

    let updated = embedded_pricing_service(db.clone(), mock_non_durable_event_bus())
        .with_channel_runtime(Some(rustok_pricing::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
        )))
        .get_price(tenant_id, variant.id, "EUR")
        .await
        .expect("updated price should load");
    assert_eq!(updated, Some(Decimal::from_str("17.99").unwrap()));
}

#[tokio::test]
async fn admin_graphql_preview_and_apply_cart_shipping_promotion() {
    let (db, catalog, cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;

    let created = catalog
        .create_product(tenant_id, actor_id, create_product_input())
        .await
        .expect("product should be created");
    let published = catalog
        .publish_product(tenant_id, actor_id, created.id)
        .await
        .expect("product should be published");
    let variant = published
        .variants
        .first()
        .expect("published product should include a variant")
        .clone();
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
                metadata: serde_json::json!({ "source": "graphql-admin-cart-promotion" }),
            },
        )
        .await
        .expect("shipping option should be created");
    let cart = cart_service
        .create_cart(
            tenant_id,
            CreateCartInput {
                customer_id: None,
                email: Some("admin-preview@example.com".to_string()),
                region_id: None,
                country_code: Some("de".to_string()),
                locale_code: Some("en".to_string()),
                selected_shipping_option_id: Some(shipping_option.id),
                currency_code: "eur".to_string(),
                metadata: serde_json::json!({ "source": "graphql-admin-cart-promotion" }),
            },
        )
        .await
        .expect("cart should be created");
    let cart = cart_service
        .add_line_item(
            tenant_id,
            cart.id,
            AddCartLineItemInput {
                product_id: Some(published.id),
                variant_id: Some(variant.id),
                fulfillment_requirement: CartLineFulfillmentRequirement::Physical,
                shipping_profile_slug: None,
                sku: variant.sku.clone(),
                title: "Admin Cart Promotion Product".to_string(),
                quantity: 1,
                unit_price: Decimal::from_str("19.99").expect("valid decimal"),
                metadata: serde_json::json!({ "source": "graphql-admin-cart-promotion" }),
            },
        )
        .await
        .expect("line item should be created");

    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id, "en"),
        Some(admin_order_auth_context(tenant_id)),
    );
    let response = schema
        .execute(Request::new(format!(
            r#"
            mutation {{
              previewAdminCartPromotion(
                tenantId: "{tenant_id}",
                cartId: "{cart_id}",
                input: {{
                  kind: PERCENTAGE_DISCOUNT
                  scope: SHIPPING
                  sourceId: "promo-admin-cart"
                  discountPercent: "50"
                }}
              ) {{
                kind
                scope
                lineItemId
                currencyCode
                baseAmount
                adjustmentAmount
                adjustedAmount
              }}
              applyAdminCartPromotion(
                tenantId: "{tenant_id}",
                cartId: "{cart_id}",
                input: {{
                  kind: FIXED_DISCOUNT
                  scope: SHIPPING
                  sourceId: "promo-admin-cart"
                  amount: "4.99"
                  metadata: "{{\"campaign\":\"admin-shipping\"}}"
                }}
              ) {{
                shippingTotal
                adjustmentTotal
                totalAmount
                adjustments {{
                  lineItemId
                  sourceType
                  sourceId
                  amount
                  currencyCode
                  metadata
                }}
              }}
            }}
            "#,
            cart_id = cart.id,
        )))
        .await;
    assert!(
        response.errors.is_empty(),
        "unexpected admin cart promotion GraphQL errors: {:?}",
        response.errors
    );
    let json = response
        .data
        .into_json()
        .expect("GraphQL response must serialize");

    assert_eq!(
        json["previewAdminCartPromotion"]["kind"],
        Value::from("percentage_discount")
    );
    assert_eq!(
        json["previewAdminCartPromotion"]["scope"],
        Value::from("shipping")
    );
    assert_eq!(json["previewAdminCartPromotion"]["lineItemId"], Value::Null);
    assert_eq!(
        json["previewAdminCartPromotion"]["currencyCode"],
        Value::from("EUR")
    );
    assert_eq!(
        json["previewAdminCartPromotion"]["baseAmount"],
        Value::from("9.99")
    );
    assert_eq!(
        json["previewAdminCartPromotion"]["adjustmentAmount"],
        Value::from("4.99")
    );
    assert_eq!(
        json["previewAdminCartPromotion"]["adjustedAmount"],
        Value::from("5.00")
    );

    assert_eq!(
        json["applyAdminCartPromotion"]["shippingTotal"],
        Value::from("9.99")
    );
    assert_eq!(
        json["applyAdminCartPromotion"]["adjustmentTotal"],
        Value::from("4.99")
    );
    assert_eq!(
        json["applyAdminCartPromotion"]["totalAmount"],
        Value::from("24.99")
    );
    assert_eq!(
        json["applyAdminCartPromotion"]["adjustments"][0]["lineItemId"],
        Value::Null
    );
    assert_eq!(
        json["applyAdminCartPromotion"]["adjustments"][0]["sourceType"],
        Value::from("promotion")
    );
    assert_eq!(
        json["applyAdminCartPromotion"]["adjustments"][0]["sourceId"],
        Value::from("promo-admin-cart")
    );
    assert_eq!(
        json["applyAdminCartPromotion"]["adjustments"][0]["amount"],
        Value::from("4.99")
    );
    assert_eq!(
        json["applyAdminCartPromotion"]["adjustments"][0]["currencyCode"],
        Value::from("EUR")
    );
    let metadata: Value = serde_json::from_str(
        json["applyAdminCartPromotion"]["adjustments"][0]["metadata"]
            .as_str()
            .expect("adjustment metadata should be JSON string"),
    )
    .expect("adjustment metadata should parse");
    assert_eq!(metadata["scope"], Value::from("shipping"));
    assert_eq!(metadata["campaign"], Value::from("admin-shipping"));
    assert!(metadata.get("display_label").is_none());
}

#[tokio::test]
async fn admin_graphql_preview_cart_promotion_rejects_missing_line_item_target() {
    let (db, _catalog, cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    let cart = cart_service
        .create_cart(
            tenant_id,
            CreateCartInput {
                customer_id: None,
                email: Some("admin-invalid@example.com".to_string()),
                region_id: None,
                country_code: Some("de".to_string()),
                locale_code: Some("en".to_string()),
                selected_shipping_option_id: None,
                currency_code: "eur".to_string(),
                metadata: serde_json::json!({ "source": "graphql-admin-cart-promotion-invalid" }),
            },
        )
        .await
        .expect("cart should be created");

    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id, "en"),
        Some(admin_order_auth_context(tenant_id)),
    );
    let response = schema
        .execute(Request::new(format!(
            r#"
            mutation {{
              previewAdminCartPromotion(
                tenantId: "{tenant_id}",
                cartId: "{cart_id}",
                input: {{
                  kind: FIXED_DISCOUNT
                  scope: LINE_ITEM
                  sourceId: "promo-invalid"
                  amount: "1.00"
                }}
              ) {{
                kind
              }}
            }}
            "#,
            cart_id = cart.id,
        )))
        .await;

    assert_eq!(response.errors.len(), 1);
    assert!(
        response.errors[0]
            .message
            .contains("line_item_id is required for line_item scope")
    );
}

#[tokio::test]
async fn admin_graphql_update_price_list_rule_updates_active_option() {
    let (db, _catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    let price_list_id = seed_active_price_list(&db, tenant_id, "Rule Sale", None, None, None).await;

    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id, "en"),
        Some(pricing_update_auth_context(tenant_id)),
    );
    let response = schema
        .execute(Request::new(format!(
            r#"
            mutation {{
              updateAdminPricingPriceListRule(
                tenantId: "{tenant_id}",
                priceListId: "{price_list_id}",
                input: {{
                  adjustmentPercent: "15"
                }}
              ) {{
                id
                ruleKind
                adjustmentPercent
              }}
            }}
            "#
        )))
        .await;
    assert!(
        response.errors.is_empty(),
        "unexpected price-list rule GraphQL errors: {:?}",
        response.errors
    );
    let json = response
        .data
        .into_json()
        .expect("GraphQL response must serialize");

    assert_eq!(
        json["updateAdminPricingPriceListRule"]["id"],
        Value::from(price_list_id.to_string())
    );
    assert_eq!(
        json["updateAdminPricingPriceListRule"]["ruleKind"],
        Value::from("percentage_discount")
    );
    assert_eq!(
        json["updateAdminPricingPriceListRule"]["adjustmentPercent"],
        Value::from("15")
    );
}

#[tokio::test]
async fn admin_graphql_update_price_list_rule_rejects_future_price_list() {
    let (db, _catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    let future_list_id = seed_active_price_list_with_window(
        &db,
        tenant_id,
        "Future Rule Sale",
        None,
        None,
        None,
        Some(chrono::Utc::now() + chrono::Duration::days(1)),
        None,
    )
    .await;

    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id, "en"),
        Some(pricing_update_auth_context(tenant_id)),
    );
    let response = schema
        .execute(Request::new(format!(
            r#"
            mutation {{
              updateAdminPricingPriceListRule(
                tenantId: "{tenant_id}",
                priceListId: "{future_list_id}",
                input: {{
                  adjustmentPercent: "15"
                }}
              ) {{
                id
              }}
            }}
            "#
        )))
        .await;

    assert_eq!(response.errors.len(), 1);
    assert_eq!(response.errors[0].message, "Pricing request is invalid");
    assert_eq!(
        response.errors[0]
            .extensions
            .as_ref()
            .and_then(|ext| ext.get("code")),
        Some(&async_graphql::Value::String(
            "PRICING_REQUEST_INVALID".to_string()
        ))
    );
}

#[tokio::test]
async fn admin_graphql_update_price_list_rule_clears_metadata() {
    let (db, _catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    let price_list_id =
        seed_active_price_list(&db, tenant_id, "Rule Sale", None, None, Some("12.5")).await;

    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id, "en"),
        Some(pricing_update_auth_context(tenant_id)),
    );
    let response = schema
        .execute(Request::new(format!(
            r#"
            mutation {{
              updateAdminPricingPriceListRule(
                tenantId: "{tenant_id}",
                priceListId: "{price_list_id}",
                input: {{
                  adjustmentPercent: null
                }}
              ) {{
                id
                ruleKind
                adjustmentPercent
              }}
            }}
            "#
        )))
        .await;
    assert!(
        response.errors.is_empty(),
        "unexpected clear-rule GraphQL errors: {:?}",
        response.errors
    );
    let json = response
        .data
        .into_json()
        .expect("GraphQL response must serialize");

    assert_eq!(
        json["updateAdminPricingPriceListRule"]["id"],
        Value::from(price_list_id.to_string())
    );
    assert_eq!(
        json["updateAdminPricingPriceListRule"]["ruleKind"],
        Value::Null
    );
    assert_eq!(
        json["updateAdminPricingPriceListRule"]["adjustmentPercent"],
        Value::Null
    );
}

#[tokio::test]
async fn admin_graphql_update_price_list_scope_updates_active_option_and_rows() {
    let (db, catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let channel_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    seed_active_channel_fixture(&db, tenant_id, channel_id, "web-store", true).await;
    let created = catalog
        .create_product(tenant_id, actor_id, create_product_input())
        .await
        .expect("product should be created");
    let variant = created
        .variants
        .first()
        .expect("product should include a variant");
    let price_list_id =
        seed_active_price_list(&db, tenant_id, "Scoped Sale", None, None, None).await;

    embedded_pricing_service(db.clone(), mock_non_durable_event_bus())
        .with_channel_runtime(Some(rustok_pricing::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
        )))
        .set_price_list_tier(
            tenant_id,
            actor_id,
            variant.id,
            price_list_id,
            "EUR",
            Decimal::from_str("14.00").unwrap(),
            Some(Decimal::from_str("19.99").unwrap()),
            None,
            None,
        )
        .await
        .expect("override row should be stored");

    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id, "en"),
        Some(pricing_update_auth_context(tenant_id)),
    );
    let response = schema
        .execute(Request::new(format!(
            r#"
            mutation {{
              updateAdminPricingPriceListScope(
                tenantId: "{tenant_id}",
                priceListId: "{price_list_id}",
                input: {{
                  channelId: "{channel_id}",
                  channelSlug: "WEB-STORE"
                }}
              ) {{
                id
                channelId
                channelSlug
              }}
            }}
            "#
        )))
        .await;
    assert!(
        response.errors.is_empty(),
        "unexpected price-list scope GraphQL errors: {:?}",
        response.errors
    );
    let json = response
        .data
        .into_json()
        .expect("GraphQL response must serialize");

    assert_eq!(
        json["updateAdminPricingPriceListScope"]["id"],
        Value::from(price_list_id.to_string())
    );
    assert_eq!(
        json["updateAdminPricingPriceListScope"]["channelId"],
        Value::from(channel_id.to_string())
    );
    assert_eq!(
        json["updateAdminPricingPriceListScope"]["channelSlug"],
        Value::from("web-store")
    );

    let scoped_row = embedded_pricing_service(db.clone(), mock_non_durable_event_bus())
        .with_channel_runtime(Some(rustok_pricing::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
        )))
        .get_variant_prices(tenant_id, variant.id)
        .await
        .expect("variant prices should load")
        .into_iter()
        .find(|price| price.price_list_id == Some(price_list_id))
        .expect("scoped override should exist");
    assert_eq!(scoped_row.channel_id, Some(channel_id));
    assert_eq!(scoped_row.channel_slug.as_deref(), Some("web-store"));
}

#[tokio::test]
async fn admin_graphql_update_price_list_scope_clears_boundary_and_rows() {
    let (db, catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let channel_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    seed_active_channel_fixture(&db, tenant_id, channel_id, "web-store", true).await;
    let created = catalog
        .create_product(tenant_id, actor_id, create_product_input())
        .await
        .expect("product should be created");
    let variant = created
        .variants
        .first()
        .expect("product should include a variant");
    let price_list_id = seed_active_price_list(
        &db,
        tenant_id,
        "Scoped Sale",
        Some(channel_id),
        Some("web-store"),
        None,
    )
    .await;

    embedded_pricing_service(db.clone(), mock_non_durable_event_bus())
        .with_channel_runtime(Some(rustok_pricing::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
        )))
        .set_price_list_tier_with_channel(
            tenant_id,
            actor_id,
            variant.id,
            price_list_id,
            "EUR",
            Decimal::from_str("14.00").unwrap(),
            Some(Decimal::from_str("19.99").unwrap()),
            Some(channel_id),
            Some("web-store".to_string()),
            None,
            None,
        )
        .await
        .expect("scoped override row should be stored");

    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id, "en"),
        Some(pricing_update_auth_context(tenant_id)),
    );
    let response = schema
        .execute(Request::new(format!(
            r#"
            mutation {{
              updateAdminPricingPriceListScope(
                tenantId: "{tenant_id}",
                priceListId: "{price_list_id}",
                input: {{
                  channelId: null,
                  channelSlug: null
                }}
              ) {{
                id
                channelId
                channelSlug
              }}
            }}
            "#
        )))
        .await;
    assert!(
        response.errors.is_empty(),
        "unexpected clear-scope GraphQL errors: {:?}",
        response.errors
    );
    let json = response
        .data
        .into_json()
        .expect("GraphQL response must serialize");

    assert_eq!(
        json["updateAdminPricingPriceListScope"]["id"],
        Value::from(price_list_id.to_string())
    );
    assert_eq!(
        json["updateAdminPricingPriceListScope"]["channelId"],
        Value::Null
    );
    assert_eq!(
        json["updateAdminPricingPriceListScope"]["channelSlug"],
        Value::Null
    );

    let global_row = embedded_pricing_service(db.clone(), mock_non_durable_event_bus())
        .with_channel_runtime(Some(rustok_pricing::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
        )))
        .get_variant_prices(tenant_id, variant.id)
        .await
        .expect("variant prices should load")
        .into_iter()
        .find(|price| price.price_list_id == Some(price_list_id))
        .expect("override row should remain present");
    assert_eq!(global_row.channel_id, None);
    assert_eq!(global_row.channel_slug, None);
}

#[tokio::test]
async fn pricing_graphql_facades_reject_price_list_channel_mismatch() {
    let (db, catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let web_channel_id = Uuid::new_v4();
    let mobile_channel_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    seed_active_channel_fixture(&db, tenant_id, web_channel_id, "web-store", true).await;
    seed_active_channel_fixture(&db, tenant_id, mobile_channel_id, "mobile-app", true).await;

    let created = catalog
        .create_product(tenant_id, actor_id, create_product_input())
        .await
        .expect("product should be created");
    let published = catalog
        .publish_product(tenant_id, actor_id, created.id)
        .await
        .expect("product should be published");
    let handle = published
        .translations
        .iter()
        .find(|item| item.locale == "en")
        .map(|item| item.handle.clone())
        .expect("published product should expose an English handle");
    let price_list_id = seed_active_price_list(
        &db,
        tenant_id,
        "Web Rule Sale",
        Some(web_channel_id),
        Some("web-store"),
        Some("12.5"),
    )
    .await;

    let admin_schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id, "en"),
        Some(auth_context(tenant_id)),
    );
    let admin_response = admin_schema
        .execute(Request::new(format!(
            r#"
            query {{
              adminPricingProduct(
                tenantId: "{tenant_id}",
                id: "{product_id}",
                locale: "en",
                currencyCode: "EUR",
                priceListId: "{price_list_id}",
                channelId: "{mobile_channel_id}",
                channelSlug: "mobile-app",
                quantity: 1
              ) {{
                id
              }}
            }}
            "#,
            product_id = created.id,
        )))
        .await;
    assert!(
        admin_response.errors.iter().any(|error| {
            error.message == "Pricing query is invalid"
                && error.extensions.as_ref().and_then(|ext| ext.get("code"))
                    == Some(&async_graphql::Value::String(
                        "PRICING_REQUEST_INVALID".to_string(),
                    ))
        }),
        "expected admin channel mismatch validation error, got {:?}",
        admin_response.errors
    );

    let storefront_schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context_with_channel(tenant_id, "en", web_channel_id, "web-store"),
        None,
    );
    let storefront_response = storefront_schema
        .execute(Request::new(format!(
            r#"
            query {{
              storefrontPricingProduct(
                tenantId: "{tenant_id}",
                handle: "{handle}",
                locale: "en",
                currencyCode: "EUR",
                priceListId: "{price_list_id}",
                channelId: "{mobile_channel_id}",
                channelSlug: "mobile-app",
                quantity: 1
              ) {{
                id
              }}
            }}
            "#
        )))
        .await;
    assert!(
        storefront_response.errors.iter().any(|error| {
            error.message == "Pricing query is invalid"
                && error.extensions.as_ref().and_then(|ext| ext.get("code"))
                    == Some(&async_graphql::Value::String(
                        "PRICING_REQUEST_INVALID".to_string(),
                    ))
        }),
        "expected storefront channel mismatch validation error, got {:?}",
        storefront_response.errors
    );
}

#[tokio::test]
async fn admin_graphql_pricing_product_rejects_non_letter_currency_code() {
    let (db, _catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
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
              adminPricingProduct(
                tenantId: "{tenant_id}",
                id: "{product_id}",
                locale: "en",
                currencyCode: "US1",
                quantity: 1
              ) {{
                id
              }}
            }}
            "#,
            product_id = Uuid::new_v4(),
        )))
        .await;

    assert!(
        response.errors.iter().any(|error| {
            error.message == "Commerce query could not be completed safely"
                && error.extensions.as_ref().and_then(|ext| ext.get("code"))
                    == Some(&async_graphql::Value::String(
                        "COMMERCE_QUERY_OPERATION_FAILED".to_string(),
                    ))
        }),
        "expected GraphQL currency_code validation error, got {:?}",
        response.errors
    );
}

#[tokio::test]
async fn admin_graphql_pricing_product_rejects_non_positive_quantity() {
    let (db, _catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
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
              adminPricingProduct(
                tenantId: "{tenant_id}",
                id: "{product_id}",
                locale: "en",
                currencyCode: "USD",
                quantity: 0
              ) {{
                id
              }}
            }}
            "#,
            product_id = Uuid::new_v4(),
        )))
        .await;

    assert!(
        response.errors.iter().any(|error| {
            error.message == "Commerce query could not be completed safely"
                && error.extensions.as_ref().and_then(|ext| ext.get("code"))
                    == Some(&async_graphql::Value::String(
                        "COMMERCE_QUERY_OPERATION_FAILED".to_string(),
                    ))
        }),
        "expected GraphQL quantity validation error, got {:?}",
        response.errors
    );
}

#[tokio::test]
async fn admin_graphql_pricing_product_rejects_resolution_context_without_currency_code() {
    let (db, _catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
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
              adminPricingProduct(
                tenantId: "{tenant_id}",
                id: "{product_id}",
                locale: "en",
                priceListId: "{price_list_id}",
                quantity: 1
              ) {{
                id
              }}
            }}
            "#,
            product_id = Uuid::new_v4(),
            price_list_id = Uuid::new_v4(),
        )))
        .await;

    assert!(
        response.errors.iter().any(|error| {
            error.message == "Commerce query could not be completed safely"
                && error.extensions.as_ref().and_then(|ext| ext.get("code"))
                    == Some(&async_graphql::Value::String(
                        "COMMERCE_QUERY_OPERATION_FAILED".to_string(),
                    ))
        }),
        "expected GraphQL missing currency_code validation error, got {:?}",
        response.errors
    );
}

#[tokio::test]
async fn storefront_graphql_pricing_product_rejects_invalid_resolution_context() {
    let (db, _catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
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
              storefrontPricingProduct(
                tenantId: "{tenant_id}",
                handle: "missing-product",
                locale: "en",
                currencyCode: "EU1",
                quantity: 0
              ) {{
                id
              }}
            }}
            "#
        )))
        .await;

    assert!(
        response.errors.iter().any(|error| {
            error.message == "Commerce query could not be completed safely"
                && error.extensions.as_ref().and_then(|ext| ext.get("code"))
                    == Some(&async_graphql::Value::String(
                        "COMMERCE_QUERY_OPERATION_FAILED".to_string(),
                    ))
        }),
        "expected storefront GraphQL currency_code validation error, got {:?}",
        response.errors
    );
}

#[tokio::test]
async fn storefront_graphql_pricing_product_rejects_resolution_context_without_currency_code() {
    let (db, _catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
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
              storefrontPricingProduct(
                tenantId: "{tenant_id}",
                handle: "missing-product",
                locale: "en",
                priceListId: "{price_list_id}",
                quantity: 1
              ) {{
                id
              }}
            }}
            "#,
            price_list_id = Uuid::new_v4(),
        )))
        .await;

    assert!(
        response.errors.iter().any(|error| {
            error.message == "Commerce query could not be completed safely"
                && error.extensions.as_ref().and_then(|ext| ext.get("code"))
                    == Some(&async_graphql::Value::String(
                        "COMMERCE_QUERY_OPERATION_FAILED".to_string(),
                    ))
        }),
        "expected storefront GraphQL missing currency_code validation error, got {:?}",
        response.errors
    );
}

#[tokio::test]
async fn pricing_graphql_facades_preserve_seller_id_as_identity_boundary() {
    let (db, catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;

    let mut input = create_product_input();
    input.seller_id = Some("seller-alpha-id".to_string());
    input.vendor = Some("Localized Vendor Display".to_string());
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
        .find(|item| item.locale == "en")
        .map(|item| item.handle.clone())
        .expect("published product should have an English handle");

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
              adminPricingProduct(
                tenantId: "{tenant_id}",
                id: "{product_id}",
                locale: "en"
              ) {{
                sellerId
                vendor
              }}
              storefrontPricingProduct(
                tenantId: "{tenant_id}",
                handle: "{handle}",
                locale: "en"
              ) {{
                sellerId
                vendor
              }}
            }}
            "#,
            product_id = published.id,
        )))
        .await;
    assert!(
        response.errors.is_empty(),
        "unexpected pricing facade GraphQL errors: {:?}",
        response.errors
    );
    let json = response
        .data
        .into_json()
        .expect("GraphQL response must serialize");

    assert_eq!(
        json["adminPricingProduct"]["sellerId"],
        Value::from("seller-alpha-id")
    );
    assert_eq!(
        json["storefrontPricingProduct"]["sellerId"],
        Value::from("seller-alpha-id")
    );
    assert_eq!(
        json["adminPricingProduct"]["vendor"],
        Value::from("Localized Vendor Display")
    );
    assert_eq!(
        json["storefrontPricingProduct"]["vendor"],
        Value::from("Localized Vendor Display")
    );
}

#[tokio::test]
async fn admin_pricing_product_cannot_relabel_the_authenticated_tenant() {
    let (db, _catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id, "en"),
        Some(auth_context(tenant_id)),
    );
    let response = schema.execute(Request::new(format!(
        r#"query {{ adminPricingProduct(tenantId: "{}", id: "{}", currencyCode: "EUR") {{ id }} }}"#,
        Uuid::new_v4(), Uuid::new_v4(),
    ))).await;
    assert!(
        !response.errors.is_empty(),
        "foreign tenant must be rejected before Product/Pricing access"
    );
    assert!(response.data.into_json().unwrap()["adminPricingProduct"].is_null());
}

#[tokio::test]
async fn storefront_pricing_catalog_and_quotes_expose_owner_counts_context_and_source() {
    let (db, catalog, _cart_service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    let product = catalog
        .create_product(tenant_id, actor_id, create_product_input())
        .await
        .unwrap();
    let product = catalog
        .publish_product(tenant_id, actor_id, product.id)
        .await
        .unwrap();
    let handle = product
        .translations
        .iter()
        .find(|copy| copy.locale == "en")
        .unwrap()
        .handle
        .clone();
    let schema = build_schema(
        &db,
        tenant_context(tenant_id),
        request_context(tenant_id, "en"),
        None,
    );
    let response = schema.execute(Request::new(format!(r#"
        query {{
          storefrontPricingCatalog(locale: "en") {{
            items {{ id variantCount saleVariantCount currencies }}
          }}
          priced: storefrontPricingProduct(handle: "{handle}", currencyCode: "EUR", quantity: 3) {{
            resolutionContext {{ currencyCode quantity }} resolvedAt
            variants {{ id effectivePrice {{ amount currencyCode source {{ priceId kind ruleKind adjustmentPercent }} }} }}
          }}
          unpriced: storefrontPricingProduct(handle: "{handle}", currencyCode: "KWD", quantity: 3) {{
            resolutionContext {{ currencyCode quantity }} resolvedAt
            variants {{ id effectivePrice {{ amount }} }}
          }}
        }}
    "#))).await;
    assert!(
        response.errors.is_empty(),
        "unexpected pricing facade errors: {:?}",
        response.errors
    );
    let value = response.data.into_json().unwrap();
    let row = value["storefrontPricingCatalog"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == product.id.to_string())
        .unwrap();
    assert_eq!(
        row["variantCount"],
        Value::from(product.variants.len() as u64)
    );
    assert_eq!(row["currencies"], serde_json::json!(["EUR"]));
    assert_eq!(
        value["priced"]["resolutionContext"]["quantity"],
        Value::from(3)
    );
    assert!(value["priced"]["resolvedAt"].as_str().is_some());
    let quote = &value["priced"]["variants"][0]["effectivePrice"];
    assert_eq!(quote["amount"], Value::from("19.99"));
    assert_eq!(quote["source"]["kind"], Value::from("base"));
    assert!(
        !Uuid::parse_str(quote["source"]["priceId"].as_str().unwrap())
            .unwrap()
            .is_nil()
    );
    assert_eq!(
        value["unpriced"]["resolutionContext"]["currencyCode"],
        Value::from("KWD")
    );
    assert!(value["unpriced"]["variants"][0]["effectivePrice"].is_null());
}

fn embedded_pricing_service(
    db: sea_orm::DatabaseConnection,
    events: rustok_core::events::TransactionalEventBus,
) -> PricingService {
    let product = rustok_product::ProductCatalogReadRuntime::in_process(db.clone(), events.clone());
    PricingService::new_with_product_catalog_read_runtime(db, events, product)
}

#[tokio::test]
async fn admin_graphql_promotion_selects_public_provider_and_refuses_withdrawal() {
    use rustok_cart_ports::{
        CartPromotionKind, CartPromotionPort, CartPromotionPreview, CartPromotionRequest,
        CartResponse,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Provider(AtomicUsize);
    #[async_trait::async_trait]
    impl CartPromotionPort for Provider {
        async fn read_cart_promotion_preview(
            &self,
            ctx: PortContext,
            req: CartPromotionRequest,
        ) -> Result<CartPromotionPreview, PortError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(CartPromotionPreview {
                tenant_id: Uuid::parse_str(&ctx.tenant_id).unwrap(),
                cart_id: req.cart_id,
                scope: req.scope,
                source_id: req.source_id,
                requested_amount: req.amount,
                kind: CartPromotionKind::FixedDiscount,
                line_item_id: req.line_item_id,
                currency_code: "EUR".into(),
                base_amount: Decimal::from(4),
                adjustment_amount: Decimal::ONE,
                adjusted_amount: Decimal::from(3),
            })
        }
        async fn apply_cart_promotion(
            &self,
            _: PortContext,
            _: CartPromotionRequest,
        ) -> Result<CartResponse, PortError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(PortError::unavailable(
                "private.owner",
                "private provider failure",
            ))
        }
    }
    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    let tenant = Uuid::new_v4();
    let cart = Uuid::new_v4();
    let provider = Arc::new(Provider(AtomicUsize::new(0)));
    let selected: Arc<dyn CartPromotionPort> = provider.clone();
    for withdrawn in [false, true] {
        let host = HostRuntimeContext::new(db.clone())
            .with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(
                CommerceAvailable,
            )))
            .with_shared_value(selected.clone())
            .with_shared_value(if withdrawn {
                None
            } else {
                Some(selected.clone())
            });
        let schema = Schema::build(
            CommerceQuery,
            CommerceMutation::default(),
            EmptySubscription,
        )
        .data(GraphqlRuntimeInputs::new(host))
        .data(tenant_context(tenant))
        .data(request_context(tenant, "en"))
        .data(admin_order_auth_context(tenant))
        .finish();
        let mutation = format!(
            r#"mutation {{
          previewAdminCartPromotion(tenantId: "{tenant}", cartId: "{cart}", input: {{
            kind: FIXED_DISCOUNT scope: SHIPPING sourceId: "selected" amount: "1"
          }}) {{ adjustedAmount }}
        }}"#
        );
        let response = schema.execute(Request::new(mutation)).await;
        if withdrawn {
            assert_eq!(response.errors.len(), 1);
        } else {
            assert!(response.errors.is_empty(), "{:?}", response.errors);
            assert_eq!(
                response.data.into_json().unwrap()["previewAdminCartPromotion"]["adjustedAmount"],
                "3"
            );
        }
        assert_eq!(provider.0.load(Ordering::SeqCst), 1);
    }
}
