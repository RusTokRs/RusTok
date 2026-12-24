#![cfg(all(feature = "mod-commerce", feature = "embed-storefront"))]

#[path = "support/product_axes_browser.rs"]
mod product_axes_browser;
#[path = "support/product_create_publication.rs"]
mod product_create_publication;
mod support;

use std::{error::Error, net::SocketAddr, path::Path, process::Stdio, sync::Arc, time::Duration};

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::ConnectInfo,
    http::{Request, StatusCode},
};
use rustok_channel::{ChannelService, CreateChannelInput, CreateChannelTargetInput};
use rustok_core::events::TransactionalEventBus;
use rustok_migrations::Migrator;
use rustok_modules::ModuleControlPlane;
use rustok_product::{CatalogService, CommerceError, ProductCatalogSchemaService};
use rustok_product_ports::{
    ProductAttributeValuePatch, ProductAttributeValuePatchValue, ProductStatus, UpdateProductInput,
};
use rustok_server::{
    common::settings::{
        EventDeliveryProfile, ForwardedHeadersMode, ProductCatalogPilotSettings, RustokSettings,
        TenantResolutionMode, TenantRuntimeProfile,
    },
    modules::{ManifestManager, build_registry},
    routes::build_application_router,
    services::{
        app_lifecycle::shutdown_runtime_workers,
        platform_composition::PlatformCompositionService,
        server_bootstrap::{bootstrap_application_router, initialize_server_context},
        server_runtime_context::{ServerAuthRuntime, ServerRuntimeContext},
    },
};
use rustok_taxonomy::{SyncModuleCategoryInput, sync_module_category_in_tx};
use rustok_test_utils::{
    assert_postgres_url,
    postgres_fixture::{PostgresChild, PostgresDatabase, with_postgres_database},
    unique_postgres_database_name,
};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait};
use sea_orm_migration::MigratorTrait;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{ChildStdin, ChildStdout, Command},
};
use tower::ServiceExt;
use uuid::Uuid;

const ADMIN_URL_ENV: &str = "RUSTOK_MIGRATION_SMOKE_ADMIN_URL";
const NEXT_BROWSER_ENV: &str = "RUSTOK_PRODUCT_SEARCH_PILOT_NEXT_BROWSER";
const HOST: &str = "catalog-pilot.localhost";
const CHANNEL: &str = "beta";
const TITLE: &str = "Copper reading lamp";
const COLOR: Uuid = Uuid::from_u128(0x101);
const SIZE: Uuid = Uuid::from_u128(0x102);
const RED: Uuid = Uuid::from_u128(0x111);
const BLUE: Uuid = Uuid::from_u128(0x112);
const SMALL: Uuid = Uuid::from_u128(0x121);
const LARGE: Uuid = Uuid::from_u128(0x122);
const RED_SKU: Uuid = Uuid::from_u128(0x211);
const MATCHING_SKU: &[(Uuid, Uuid)] = &[(COLOR, RED), (SIZE, SMALL)];
const CROSSED_SKUS: &[(Uuid, Uuid)] = &[(COLOR, RED), (SIZE, LARGE)];
const NATIVE_PATH: &str = "/api/fn/search/storefront-product-catalog";
const PUBLIC_UNAVAILABLE: &str = "Product search is temporarily unavailable";

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a disposable PostgreSQL server and an isolated RUSTOK_INSTANCE_ROOT"]
async fn full_host_mounts_exact_product_search_over_both_transports() -> TestResult<()> {
    rustok_telemetry::init(rustok_telemetry::TelemetryConfig {
        service_name: "product-search-pilot-host-fixture".into(),
        log_format: rustok_telemetry::LogFormat::Pretty,
        metrics: false,
        otel: None,
    })?;
    let admin_url = std::env::var(ADMIN_URL_ENV)?;
    let fixture_root = std::env::var("RUSTOK_INSTANCE_ROOT")?;
    if !Path::new(&fixture_root).is_absolute() || std::fs::read_dir(&fixture_root)?.next().is_some()
    {
        return Err("RUSTOK_INSTANCE_ROOT must be an empty, absolute fixture directory".into());
    }
    assert_postgres_url(&admin_url);
    let db_name = unique_postgres_database_name("product_search_pilot_host");
    with_postgres_database(&admin_url, &db_name, |fixture| async move {
        run_contract(&fixture).await
    })
    .await?;
    Ok(())
}

async fn run_contract(fixture: &PostgresDatabase) -> TestResult<()> {
    let url = fixture.url();
    let db = fixture.connection();
    Migrator::up(&db, None).await?;
    let registry = build_registry();
    let mut manifest = ManifestManager::load()?;
    manifest.modules.retain(|slug, _| registry.contains(slug));
    manifest
        .settings
        .default_enabled
        .retain(|slug| registry.contains(slug));
    manifest.build.server.embed_admin = false;
    manifest.build.server.embed_storefront = true;
    ManifestManager::validate(&manifest)?;
    ManifestManager::validate_with_registry(&manifest, &registry)?;
    let snapshot = PlatformCompositionService::manifest_snapshot_json(&manifest)?;
    ModuleControlPlane::new(db.clone())
        .composition()
        .ensure_active_snapshot(&snapshot, "product-search-pilot-host-fixture")
        .await?;

    let (tenant, product) = seed_catalog_fixture(&db).await?;
    let publisher = verify_publication(&db, tenant, product).await?;
    let channels = ChannelService::new(db.clone());
    let channel = channels
        .create_channel(CreateChannelInput {
            tenant_id: tenant,
            slug: CHANNEL.into(),
            name: "Beta".into(),
            settings: None,
        })
        .await?;
    channels
        .set_default_channel_for_tenant(tenant, channel.id)
        .await?;

    channels
        .add_target(
            channel.id,
            CreateChannelTargetInput {
                target_type: "web_domain".into(),
                value: HOST.into(),
                is_primary: true,
                settings: None,
            },
        )
        .await?;

    let use_next_browser = std::env::var(NEXT_BROWSER_ENV).as_deref() == Ok("1");
    let mut settings = RustokSettings::default();
    if use_next_browser {
        settings.runtime.request_trust.forwarded_headers_mode = ForwardedHeadersMode::TrustedOnly;
        settings.runtime.request_trust.trusted_proxy_cidrs = vec!["127.0.0.1/32".into()];
        // Several complete page loads run back-to-back through the same
        // loopback proxy. Keep throttling enabled but avoid spending the
        // general HTTP burst budget on this SKU correctness test. The
        // dedicated Search quota and all shipped defaults are unchanged.
        settings.rate_limit.burst = 60;
    }
    settings.tenant.profile = TenantRuntimeProfile::Development;
    settings.tenant.resolution = TenantResolutionMode::Host;
    settings.events.delivery_profile = EventDeliveryProfile::Outbox;
    settings.events.sales_channel_index_refresh_enabled = true;
    settings.search.product_catalog_pilot = Some(ProductCatalogPilotSettings {
        tenant_id: tenant,
        channel_id: channel.id,
        channel_slug: CHANNEL.into(),
        locale: "en".into(),
    });
    let ctx = ServerRuntimeContext::new(db.clone(), settings.clone());
    let auth = support::test_auth_config();
    let router = build_application_router(settings.runtime.host_mode, &settings)
        .with_state(ServerAuthRuntime::new(ctx.clone(), auth.clone()));
    let deadline = Duration::from_secs(if use_next_browser { 180 } else { 90 });
    let runtime_completion = fixture.require_external_completion();
    let outcome = tokio::time::timeout(deadline, async {
        initialize_server_context(&ctx, "test-only-mac-root", url).await?;
        let app = bootstrap_application_router(router, ctx.clone(), auth, json!({}), settings).await?;
        wait_for_publication_delivery(&db, tenant, publisher).await?;
        verify_catalog(&app, product).await?;
        verify_leptos_document(&app, MATCHING_SKU, true, false).await?;
        verify_leptos_document(&app, CROSSED_SKUS, false, false).await?;
        let browser = if use_next_browser {
            let mut browser = NextBrowser::start(app.clone(), fixture).await?;
            browser.expect_stage("fresh").await?;
            Some(browser)
        } else {
            None
        };
        let removed = db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "DELETE FROM search_product_channel_documents WHERE tenant_id = $1 AND channel_id = $2 AND locale = 'en' AND product_id = $3",
            [tenant.into(), channel.id.into(), product.into()],
        )).await?;
        assert_eq!(removed.rows_affected(), 1, "Full startup must have enrolled the scope");
        verify_unavailable(&app).await?;
        verify_leptos_document(&app, CROSSED_SKUS, false, true).await?;
        if let Some(browser) = browser {
            browser.verify_stale().await?;
        }
        Ok::<_, Box<dyn Error + Send + Sync>>(())
    }).await;
    let shutdown = shutdown_runtime_workers(&ctx).await;
    if shutdown.is_ok() {
        runtime_completion.confirm();
    }
    outcome??;
    shutdown?;
    Ok(())
}

async fn verify_capacity_quote_transports(
    db_url: &str,
    db: &DatabaseConnection,
    tenant: Uuid,
    product: Uuid,
    ids: &std::collections::BTreeSet<Uuid>,
    selected: Uuid,
    peer_sku: Uuid,
    buyer_variants: &[rustok_product::VariantResponse],
) -> TestResult<()> {
    use std::collections::BTreeMap;

    let registry = build_registry();
    let mut manifest = ManifestManager::load()?;
    manifest.modules.retain(|slug, _| registry.contains(slug));
    manifest
        .settings
        .default_enabled
        .retain(|slug| registry.contains(slug));
    manifest.build.server.embed_admin = false;
    manifest.build.server.embed_storefront = true;
    ManifestManager::validate(&manifest)?;
    ManifestManager::validate_with_registry(&manifest, &registry)?;
    let snapshot = PlatformCompositionService::manifest_snapshot_json(&manifest)?;
    ModuleControlPlane::new(db.clone())
        .composition()
        .ensure_active_snapshot(&snapshot, "product-quote-capacity-host")
        .await?;

    let events =
        TransactionalEventBus::new(Arc::new(rustok_outbox::OutboxTransport::new(db.clone())));
    let service = ChannelService::new(db.clone()).with_index_events(events);
    let channel = service
        .create_channel(CreateChannelInput {
            tenant_id: tenant,
            slug: CHANNEL.into(),
            name: "Capacity fixture channel".into(),
            settings: None,
        })
        .await?;
    service
        .set_default_channel_for_tenant(tenant, channel.id)
        .await?;
    service
        .add_target(
            channel.id,
            CreateChannelTargetInput {
                target_type: "web_domain".into(),
                value: HOST.into(),
                is_primary: true,
                settings: None,
            },
        )
        .await?;

    let mut settings = RustokSettings::default();
    settings.tenant.profile = TenantRuntimeProfile::Development;
    settings.tenant.resolution = TenantResolutionMode::Host;
    settings.events.delivery_profile = EventDeliveryProfile::Outbox;
    let browser = std::env::var("RUSTOK_PRODUCT_QUOTE_CAPACITY_BROWSER").as_deref() == Ok("1");
    if browser {
        settings.runtime.request_trust.forwarded_headers_mode = ForwardedHeadersMode::TrustedOnly;
        settings.runtime.request_trust.trusted_proxy_cidrs = vec!["127.0.0.1/32".into()];
        settings.rate_limit.burst = 120;
    }
    let ctx = ServerRuntimeContext::new(db.clone(), settings.clone());
    let auth = support::test_auth_config();
    let router = build_application_router(settings.runtime.host_mode, &settings)
        .with_state(ServerAuthRuntime::new(ctx.clone(), auth.clone()));
    let run = tokio::time::timeout(Duration::from_secs(if browser { 300 } else { 90 }), async {
        initialize_server_context(&ctx, "test-only-mac-root", db_url).await?;
        let app = bootstrap_application_router(router, ctx.clone(), auth, json!({}), settings).await?;
        let post = |path: &'static str, payload: Value| {
            let app = &app;
            async move {
                let request = Request::post(path)
                    .header("host", HOST)
                    .header("accept-language", "en")
                    .header("content-type", "application/json")
                    .header("accept", "application/json")
                    .body(Body::from(payload.to_string()))?;
                let (status, body) = response(app, request, 512 * 1024).await?;
                Ok::<_, Box<dyn Error + Send + Sync>>((status, body))
            }
        };
        let gql = json!({
            "query": "query($id: UUID!, $channel: UUID!) { storefrontPricingProduct(id: $id, locale: \"en\", currencyCode: \"USD\", quantity: 1, channelId: $channel, channelSlug: \"beta\") { id resolutionContext { currencyCode quantity channelId channelSlug } variants { id effectivePrice { currencyCode amount } } } }",
            "variables": {"id": product, "channel": channel.id},
        });
        let native_path = "/api/fn/product/storefront-buyer-quote";
        let native = |variant_ids: Vec<Uuid>| json!({"request": {
            "product_id": product, "variant_id": selected, "variant_ids": variant_ids, "locale": "en",
            "pricing": {"currencyCode": "USD", "quantity": 1, "channelId": channel.id,
                        "channelSlug": CHANNEL, "regionId": null, "priceListId": null},
        }});
        let ordered: Vec<_> = ids.iter().copied().collect();
        let quote_lines = |quote: &Value| -> TestResult<BTreeMap<Uuid, u32>> {
            assert_eq!(quote["id"], json!(product));
            assert_eq!(quote["resolutionContext"]["channelId"], json!(channel.id));
            assert_eq!(quote["resolutionContext"]["currencyCode"], "USD");
            assert_eq!(quote["resolutionContext"]["quantity"], 1);
            let mut prices = BTreeMap::new();
            for variant in quote["variants"].as_array().ok_or("missing HTTP quote variants")? {
                let id = Uuid::parse_str(variant["id"].as_str().ok_or("missing quoted SKU ID")?)?;
                let price = &variant["effectivePrice"];
                assert_eq!(price["currencyCode"], "USD");
                let amount = price["amount"].as_str().ok_or("missing quote amount")?;
                let (whole, fraction) = amount.split_once('.').unwrap_or((amount, ""));
                assert!(fraction.bytes().all(|digit| digit == b'0'));
                assert!(prices.insert(id, whole.parse::<u32>()?).is_none());
            }
            assert_eq!(prices.keys().copied().collect::<std::collections::BTreeSet<_>>(), *ids);
            assert!(prices.iter().all(|(id, price)| *price == if *id == selected { 37 } else { 19 }));
            Ok(prices)
        };
        assert!(
            !rustok_api::is_tenant_module_enabled(db, tenant, "commerce").await?,
            "fixture must exercise default-effective Commerce, not a tenant override",
        );
        let (status, body) = post("/api/graphql", gql.clone()).await?;
        assert_eq!(status, StatusCode::OK);
        let graphql: Value = serde_json::from_str(&body)?;
        assert!(graphql.get("errors").is_none(), "Pricing GraphQL errors: {:?}", graphql.get("errors"));
        let graphql = quote_lines(&graphql["data"]["storefrontPricingProduct"])?;
        let (status, body) = post(native_path, native(ordered.clone())).await?;
        assert_eq!(status, StatusCode::OK, "native quote: {}", body.chars().take(600).collect::<String>());
        assert_eq!(quote_lines(&serde_json::from_str(&body)?)?, graphql);

        let mut partial = ordered.clone();
        partial.retain(|id| *id != selected);
        // Keep the selected SKU present: this should hit the owner membership check,
        // not the request's cheaper "selected SKU must be listed" precondition.
        let omitted = partial.pop().ok_or("missing removable SKU")?;
        partial.push(selected);
        assert_eq!(partial.len(), 255);
        let mut replacement = ordered.clone();
        *replacement.iter_mut().find(|id| **id == omitted).ok_or("missing replacement SKU")? = peer_sku;
        let mut oversized = ordered.clone();
        oversized.push(peer_sku);
        for (name, input) in [("partial", partial), ("wrong Product", replacement), ("oversized", oversized)] {
            let (status, body) = post(native_path, native(input)).await?;
            assert!(!status.is_success(), "native {name} quote returned success");
            assert!(serde_json::from_str::<Value>(&body).ok()
                .is_none_or(|value| value.get("variants").is_none()));
        }
        tracing::info!("capacity HTTP quote parity: 256 exact prices; native partial, substituted and oversized requests refused");
        // Explicit tenant override in the disposable fixture. Module Manager owns the effective decision.
        db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO tenant_modules (id, tenant_id, module_slug, enabled, settings, created_at, updated_at) VALUES ($1, $2, 'commerce', FALSE, '{}'::jsonb, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
            [Uuid::new_v4().into(), tenant.into()])).await?;

        let (status, body) = post("/api/graphql", gql.clone()).await?;
        assert_eq!(status, StatusCode::OK);
        let denial: Value = serde_json::from_str(&body)?;
        assert!(denial["data"]["storefrontPricingProduct"].is_null());
        assert_eq!(denial["errors"][0]["extensions"]["code"], "MODULE_NOT_ENABLED");
        let (status, body) = post(native_path, native(ordered.clone())).await?;
        assert!(!status.is_success(), "native quote survived module denial");
        assert!(serde_json::from_str::<Value>(&body).ok()
            .is_none_or(|value| value.get("variants").is_none()));

        // Removing the explicit override restores the inherited deployment default.
        db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "DELETE FROM tenant_modules WHERE tenant_id = $1 AND module_slug = 'commerce'",
            [tenant.into()])).await?;

        let (status, body) = post("/api/graphql", gql).await?;
        assert_eq!(status, StatusCode::OK);
        let restored: Value = serde_json::from_str(&body)?;
        assert!(restored.get("errors").is_none());
        assert_eq!(quote_lines(&restored["data"]["storefrontPricingProduct"])?, graphql);
        let (status, body) = post(native_path, native(ordered)).await?;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(quote_lines(&serde_json::from_str(&body)?)?, graphql);
        tracing::info!("capacity HTTP tenant module policy: both routes deny after disable and restore all 256 prices after removal");
        if browser {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let origin = format!("http://{}", listener.local_addr()?);
            let (stop, shutdown) = tokio::sync::oneshot::channel::<()>();
            let server = tokio::spawn(async move {
                axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
                    .with_graceful_shutdown(async { drop(shutdown.await) })
                    .await
            });
            let frontend = Path::new(env!("CARGO_MANIFEST_DIR")).join("../next-frontend");
            let result = Command::new("node")
                .kill_on_drop(true)
                .current_dir(frontend)
                .arg("tests/product-quote-capacity-browser.mjs")
                .arg(origin)
                .arg(HOST)
                .arg(json!({
                    "product": product,
                    "selected": selected,
                    "color": COLOR,
                    "variants": buyer_variants.iter().map(|sku| json!({
                        "id": sku.id, "sku": sku.sku,
                    })).collect::<Vec<_>>(),
                }).to_string())
                .status().await;
            drop(stop);
            server.await??;
            assert!(result?.success(), "mounted quote browser run failed");
        }
        Ok::<_, Box<dyn Error + Send + Sync>>(())
    }).await;
    let shutdown = shutdown_runtime_workers(&ctx).await;
    run??;
    shutdown?;
    Ok(())
}

async fn seed_catalog_fixture(db: &DatabaseConnection) -> TestResult<(Uuid, Uuid)> {
    let tenant = Uuid::new_v4();
    let product = Uuid::new_v4();
    db.execute_unprepared(&format!(r#"
        INSERT INTO tenants (id, name, slug, domain, default_locale)
        VALUES ('{tenant}', 'Catalog pilot', 'catalog-pilot', '{HOST}', 'en');
        INSERT INTO tenant_locales (id, tenant_id, locale, name, native_name, is_default, is_enabled)
        VALUES (gen_random_uuid(), '{tenant}', 'en', 'English', 'English', TRUE, TRUE);
        INSERT INTO products (id, tenant_id, status)
        VALUES ('{product}', '{tenant}', 'draft');
        INSERT INTO product_translations (id, product_id, tenant_id, locale, title, handle)
        VALUES (gen_random_uuid(), '{product}', '{tenant}', 'en', '{TITLE}', 'copper-reading-lamp');
    "#)).await?;
    seed_sparse_skus(db, tenant, product).await?;
    Ok((tenant, product))
}

// Admit both axes through Taxonomy and the Product category form, but offer
// only Red/Small and Blue/Large. Red/Large does not exist as a sellable SKU.
async fn seed_sparse_skus(db: &DatabaseConnection, tenant: Uuid, product: Uuid) -> TestResult<()> {
    let category = Uuid::new_v4();
    let txn = db.begin().await?;
    sync_module_category_in_tx(
        &txn,
        tenant,
        SyncModuleCategoryInput {
            category_id: category,
            module_scope: "product".into(),
            canonical_key: format!("product-category-{category}"),
            locale: "en".into(),
            name: "Lamps".into(),
            slug: "lamps".into(),
            aliases: vec![],
            description: None,
            parent_id: None,
            position: 0,
            icon_key: None,
            color: None,
        },
    )
    .await?;
    let [color, size, red, blue, small, large] = [COLOR, SIZE, RED, BLUE, SMALL, LARGE];
    let [
        color_axis,
        size_axis,
        red_sku,
        blue_sku,
        red_color,
        blue_color,
        red_size,
        blue_size,
    ] = [0x201, 0x202, 0x211, 0x212, 0x221, 0x222, 0x223, 0x224].map(Uuid::from_u128);
    txn.execute_unprepared(&format!(r#"
        INSERT INTO catalog_categories (id, tenant_id, code, kind, path, level)
            VALUES ('{category}', '{tenant}', 'lamps', 'structural', 'lamps', 0);
        INSERT INTO category_attribute_schema_assignments (id, tenant_id, category_id, mode)
            VALUES (gen_random_uuid(), '{tenant}', '{category}', 'custom');
        INSERT INTO product_attributes (id, tenant_id, code, value_type, scope, is_filterable)
            VALUES ('{color}', '{tenant}', 'color', 'select', 'variant', TRUE),
                   ('{size}', '{tenant}', 'size', 'select', 'variant', TRUE);
        INSERT INTO product_attribute_options (id, tenant_id, attribute_id, code, position) VALUES
            ('{red}', '{tenant}', '{color}', 'red', 0), ('{blue}', '{tenant}', '{color}', 'blue', 1),
            ('{small}', '{tenant}', '{size}', 'small', 0), ('{large}', '{tenant}', '{size}', 'large', 1);
        INSERT INTO product_attribute_option_translations (id, option_id, locale, label) VALUES
            (gen_random_uuid(), '{red}', 'en', 'Red'), (gen_random_uuid(), '{blue}', 'en', 'Blue'),
            (gen_random_uuid(), '{small}', 'en', 'Small'), (gen_random_uuid(), '{large}', 'en', 'Large');
        INSERT INTO category_attributes (id, tenant_id, category_id, attribute_id, is_required, variant_axis_policy)
            VALUES (gen_random_uuid(), '{tenant}', '{category}', '{color}', TRUE, 'required'),
                   (gen_random_uuid(), '{tenant}', '{category}', '{size}', FALSE, 'allowed');
        UPDATE products SET primary_category_id = '{category}' WHERE id = '{product}';
        INSERT INTO product_variants (id, product_id, tenant_id, sku)
            VALUES ('{red_sku}', '{product}', '{tenant}', 'copper-red-small');
        INSERT INTO product_variant_axes (id, tenant_id, product_id, attribute_id, position) VALUES
            ('{color_axis}', '{tenant}', '{product}', '{color}', 0),
            ('{size_axis}', '{tenant}', '{product}', '{size}', 1);
        INSERT INTO product_variant_axis_values (id, tenant_id, axis_id, option_id, position) VALUES
            (gen_random_uuid(), '{tenant}', '{color_axis}', '{red}', 0),
            (gen_random_uuid(), '{tenant}', '{color_axis}', '{blue}', 1),
            (gen_random_uuid(), '{tenant}', '{size_axis}', '{small}', 0),
            (gen_random_uuid(), '{tenant}', '{size_axis}', '{large}', 1);
        INSERT INTO product_variant_attribute_values (id, tenant_id, variant_id, attribute_id) VALUES
            ('{red_color}', '{tenant}', '{red_sku}', '{color}'),
            ('{red_size}', '{tenant}', '{red_sku}', '{size}');
        INSERT INTO product_variant_attribute_value_options (tenant_id, value_id, option_id) VALUES
            ('{tenant}', '{red_color}', '{red}'), ('{tenant}', '{red_size}', '{small}');
        -- The owner constraints derive the first identity before the next SKU
        -- is inserted; never write a fixture-only combination identity.
        SET CONSTRAINTS ALL IMMEDIATE;
        SET CONSTRAINTS ALL DEFERRED;
        INSERT INTO product_variants (id, product_id, tenant_id, sku)
            VALUES ('{blue_sku}', '{product}', '{tenant}', 'copper-blue-large');
        INSERT INTO product_variant_attribute_values (id, tenant_id, variant_id, attribute_id) VALUES
            ('{blue_color}', '{tenant}', '{blue_sku}', '{color}'),
            ('{blue_size}', '{tenant}', '{blue_sku}', '{size}');
        INSERT INTO product_variant_attribute_value_options (tenant_id, value_id, option_id) VALUES
            ('{tenant}', '{blue_color}', '{blue}'), ('{tenant}', '{blue_size}', '{large}');
    "#)).await?;
    txn.commit().await?;
    Ok(())
}

async fn verify_publication(
    db: &DatabaseConnection,
    tenant: Uuid,
    product: Uuid,
) -> TestResult<Uuid> {
    let bus = TransactionalEventBus::new(Arc::new(rustok_outbox::OutboxTransport::new(db.clone())));
    let taxonomy = rustok_distribution::in_process_product_taxonomy_port(db.clone());
    let catalog = CatalogService::new(db.clone(), bus.clone())
        .with_taxonomy_port(taxonomy.clone())
        .with_pricing_port(rustok_pricing::in_process_product_pricing_port(
            Some(rustok_product::in_process_product_variant_pricing_reference_port()),
            bus.clone(),
            Some(rustok_pricing::PricingChannelRuntime::from(
                rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
            )),
        ))
        .with_inventory_port(rustok_inventory::in_process_product_inventory_port(
            rustok_inventory::InventoryProductAvailabilityRuntime::from_native_transaction(
                rustok_product::in_process_product_variant_inventory_transaction_port(),
            ),
            db.clone(),
            bus.clone(),
        ));
    let schema = ProductCatalogSchemaService::new(db.clone(), bus).with_taxonomy_port(taxonomy);
    let actor = Uuid::new_v4();
    let publish = || catalog.publish_product(tenant, actor, product);
    let state = || async {
        let row = db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT CAST(status AS TEXT) AS status, revision, published_at IS NOT NULL AS published,
                 (SELECT COUNT(*) FROM product_attribute_values WHERE tenant_id = $1 AND product_id = $2) AS root_values,
                 (SELECT COUNT(*) FROM sys_events WHERE tenant_id = $1 AND event_type = 'product.published'
                    AND payload ->> 'actor_id' = $3) AS published_events
             FROM products WHERE tenant_id = $1 AND id = $2",
            [tenant.into(), product.into(), actor.to_string().into()],
        )).await?.ok_or("fixture product missing")?;
        Ok::<_, Box<dyn Error + Send + Sync>>((
            row.try_get::<String>("", "status")?,
            row.try_get::<i32>("", "revision")?,
            row.try_get::<bool>("", "published")?,
            row.try_get::<i64>("", "root_values")?,
            row.try_get::<i64>("", "published_events")?,
        ))
    };
    let initial = state().await?;
    assert_eq!(initial.0, "draft");
    assert_eq!((initial.2, initial.3, initial.4), (false, 0, 0));

    // Fixture-only policy drift, like an imported draft missing an axis. Do not
    // weaken the supported schema write path, which already blocks this change.
    let extra = Uuid::new_v4();
    db.execute_unprepared(&format!(r#"
        INSERT INTO product_attributes (id, tenant_id, code, scope, value_type)
            VALUES ('{extra}', '{tenant}', 'material', 'variant', 'select');
        INSERT INTO category_attributes (id, tenant_id, category_id, attribute_id, variant_axis_policy)
            SELECT gen_random_uuid(), tenant_id, primary_category_id, '{extra}', 'required'
            FROM products WHERE id = '{product}' AND tenant_id = '{tenant}';
    "#)).await?;
    assert!(
        matches!(publish().await, Err(CommerceError::Validation(message))
        if message.contains("required variant axes") && message.contains(&extra.to_string()))
    );
    assert_eq!(state().await?, initial);
    let status_update = catalog
        .update_product(
            tenant,
            actor,
            product,
            UpdateProductInput {
                status: Some(ProductStatus::Active),
                ..Default::default()
            },
        )
        .await;
    assert!(
        matches!(&status_update, Err(CommerceError::Validation(message))
        if message.contains("required variant axes") && message.contains(&extra.to_string())),
        "{status_update:?}"
    );
    assert_eq!(
        state().await?,
        initial,
        "status-based publication must not bypass required axes"
    );
    db.execute_unprepared(&format!(r#"
        DELETE FROM category_attributes WHERE tenant_id = '{tenant}' AND attribute_id = '{extra}';
        UPDATE product_attributes SET scope = 'both' WHERE tenant_id = '{tenant}' AND id = '{COLOR}';
    "#)).await?;
    assert!(
        matches!(publish().await, Err(CommerceError::Validation(message))
        if message.contains("required product attributes are missing: color"))
    );
    assert_eq!(state().await?, initial);

    db.execute_unprepared(&format!(
        "UPDATE product_attributes SET scope = 'variant' WHERE tenant_id = '{tenant}' AND id = '{COLOR}';"
    )).await?;
    publish().await?;
    let active = state().await?;
    assert_eq!(active, ("active".into(), initial.1 + 1, true, 0, 1));
    publish().await?;
    assert_eq!(state().await?, active, "publication retry must not write");
    let ordinary_patch = schema
        .save_variant_attribute_values(
            tenant,
            actor,
            RED_SKU,
            "en",
            vec![ProductAttributeValuePatch {
                attribute_id: COLOR,
                value: ProductAttributeValuePatchValue::Select(BLUE),
            }],
        )
        .await;
    assert!(
        matches!(ordinary_patch, Err(CommerceError::Validation(message))
        if message.contains("must be changed through the variant axis command"))
    );
    assert_eq!(state().await?, active);

    Ok(actor)
}

async fn wait_for_publication_delivery(
    db: &DatabaseConnection,
    tenant: Uuid,
    actor: Uuid,
) -> TestResult<()> {
    // Let the real worker finish the published event before deliberately
    // removing its Search copy. Otherwise that event could restore the copy.
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let row = db
                .query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT dispatched_at IS NOT NULL AS delivered
                 FROM sys_events WHERE tenant_id = $1 AND event_type = 'product.published'
                   AND payload ->> 'actor_id' = $2",
                    [tenant.into(), actor.to_string().into()],
                ))
                .await?
                .ok_or("publication fixture event missing")?;
            if row.try_get::<bool>("", "delivered")? {
                return Ok::<_, Box<dyn Error + Send + Sync>>(());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .map_err(|_| "the local Outbox did not deliver the publication event")?
}

struct NextBrowser {
    child: PostgresChild,
    input: Option<ChildStdin>,
    stages: Lines<BufReader<ChildStdout>>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    server: tokio::task::JoinSet<std::io::Result<()>>,
}

impl NextBrowser {
    async fn start(app: Router, fixture: &PostgresDatabase) -> TestResult<Self> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let upstream = format!("http://{}", listener.local_addr()?);
        let (stop, shutdown) = tokio::sync::oneshot::channel::<()>();
        let mut server = tokio::task::JoinSet::new();
        server.spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(async { drop(shutdown.await) })
            .await
        });
        let frontend = Path::new(env!("CARGO_MANIFEST_DIR")).join("../next-frontend");
        let mut command = Command::new("node");
        command
            .arg("tests/product-search-pilot-browser.mjs")
            .current_dir(frontend)
            .arg(upstream)
            .arg(HOST)
            .arg(TITLE)
            .arg(
                json!({"color": COLOR, "size": SIZE, "red": RED, "small": SMALL, "large": LARGE})
                    .to_string(),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let child = fixture.spawn_child_with_completion_contract(&mut command)?;
        let (input, stdout) = child.take_piped_io().await?;
        let stages = BufReader::new(stdout).lines();
        Ok(Self {
            child,
            input: Some(input),
            stages,
            stop: Some(stop),
            server,
        })
    }

    async fn expect_stage(&mut self, stage: &str) -> TestResult<()> {
        let seen = self.stages.next_line().await?;
        assert_eq!(seen.as_deref(), Some(stage), "wrong Next browser stage");
        Ok(())
    }

    async fn verify_stale(mut self) -> TestResult<()> {
        let mut input = self.input.take().ok_or("missing browser stdin")?;
        input.write_all(b"stale\n").await?;
        self.expect_stage("stale").await?;
        assert!(self.child.wait().await?.success(), "Next browser failed");
        drop(self.stop.take());
        tokio::time::timeout(Duration::from_secs(5), self.server.join_next())
            .await?
            .ok_or("missing browser HTTP listener")???;
        self.child.confirm_descendant_completion().await?;
        Ok(())
    }
}

async fn verify_catalog(app: &Router, product: Uuid) -> TestResult<()> {
    for (query, axes, total) in [
        ("copper", &[][..], 1),
        ("copper", MATCHING_SKU, 1),
        ("copper", CROSSED_SKUS, 0),
        ("jellyfish", &[][..], 0),
    ] {
        let (status, native) = send(app, NATIVE_PATH, native_input(query, axes)).await?;
        assert!(status.is_success(), "{status}: {native}");
        let (status, graphql) = send(app, "/api/graphql", graphql_input(query, axes)).await?;
        assert_eq!(status, StatusCode::OK, "{graphql}");
        assert!(graphql.get("errors").is_none(), "{graphql}");
        let page = &graphql["data"]["storefrontProductCatalogSearch"];
        assert_eq!(page, &native, "GraphQL and native Product Search disagree");
        assert_eq!(page["total"], total);
        if total == 1 {
            assert_eq!(page["items"][0]["id"], product.to_string());
            assert_eq!(page["items"][0]["title"], TITLE);
        } else {
            assert_eq!(page["items"], json!([]));
        }
        if axes == CROSSED_SKUS {
            assert_eq!(
                facet_buckets(page, COLOR),
                json!([{"value": BLUE, "label": "Blue", "count": 1}])
            );
            assert_eq!(
                facet_buckets(page, SIZE),
                json!([{"value": SMALL, "label": "Small", "count": 1}])
            );
        }
    }
    Ok(())
}

async fn verify_unavailable(app: &Router) -> TestResult<()> {
    let (status, native) = send(app, NATIVE_PATH, native_input("copper", CROSSED_SKUS)).await?;
    assert!(!status.is_success(), "{status}: {native}");
    assert!(native.to_string().contains(PUBLIC_UNAVAILABLE), "{native}");
    assert!(!native.to_string().contains("\"total\""), "{native}");
    let (_, graphql) = send(app, "/api/graphql", graphql_input("copper", CROSSED_SKUS)).await?;
    assert!(
        graphql["data"]["storefrontProductCatalogSearch"].is_null(),
        "{graphql}"
    );
    assert!(
        graphql["errors"][0]["message"]
            .as_str()
            .is_some_and(|message| message == PUBLIC_UNAVAILABLE),
        "{graphql}"
    );
    Ok(())
}

async fn verify_leptos_document(
    app: &Router,
    axes: &[(Uuid, Uuid)],
    has_product: bool,
    unavailable: bool,
) -> TestResult<()> {
    let terms = axes
        .iter()
        .map(|(axis, option)| format!("{axis}:{option}"))
        .collect::<Vec<_>>()
        .join(",");
    let path = format!(
        "/en/modules/search?scope=catalog&q=copper&sku_facets={COLOR},{SIZE}&sku_axes={terms}"
    );
    let request = Request::get(path)
        .header("host", HOST)
        .header("accept-language", "en")
        .header("accept", "text/html")
        .body(Body::empty())?;
    let (status, body) = response(app, request, 512 * 1024).await?;
    assert_eq!(status, StatusCode::OK, "Leptos Search route did not render");
    assert!(body.contains("name=\"scope\"") && body.contains("value=\"catalog\""));
    assert_eq!(
        body.contains(TITLE),
        has_product,
        "wrong Leptos result state"
    );
    assert_eq!(body.contains(">No results<"), !has_product && !unavailable);
    if axes == CROSSED_SKUS && !unavailable {
        assert!(body.contains("Blue (1)") && body.contains("Small (1)"));
    }
    assert_eq!(
        body.contains("Search is temporarily unavailable"),
        unavailable,
        "Leptos must distinguish stale Search from an empty result"
    );
    Ok(())
}

fn facet_buckets(page: &Value, axis: Uuid) -> Value {
    let name = format!("axis:{axis}");
    page["axisFacets"]
        .as_array()
        .expect("facet array")
        .iter()
        .find(|facet| facet["name"].as_str() == Some(&name))
        .expect("requested facet")["buckets"]
        .clone()
}

fn catalog_input(query: &str, axes: &[(Uuid, Uuid)]) -> Value {
    let values = axes
        .iter()
        .map(|(axis, option)| json!({"attributeId": axis, "optionId": option}))
        .collect::<Vec<_>>();
    json!({"query": query, "axisValues": values, "facetAxes": [COLOR, SIZE], "inStockOnly": false})
}

fn native_input(query: &str, axes: &[(Uuid, Uuid)]) -> Value {
    json!({"input": catalog_input(query, axes)})
}

fn graphql_input(query: &str, axes: &[(Uuid, Uuid)]) -> Value {
    json!({
        "query": "query($input: StorefrontProductCatalogSearchInput!) { storefrontProductCatalogSearch(input: $input) { items { id title url } total axisFacets { name buckets { value label count } } } }",
        "variables": {"input": catalog_input(query, axes)}
    })
}

async fn send(app: &Router, path: &str, input: Value) -> TestResult<(StatusCode, Value)> {
    let request = Request::post(path)
        .header("host", HOST)
        .header("accept-language", "en")
        .header("content-type", "application/json")
        .header("accept", "application/json")
        .body(Body::from(input.to_string()))?;
    let (status, body) = response(app, request, 32 * 1024).await?;
    let value = serde_json::from_str(&body).unwrap_or(Value::String(body));
    Ok((status, value))
}

async fn response(
    app: &Router,
    mut request: Request<Body>,
    max_bytes: usize,
) -> TestResult<(StatusCode, String)> {
    // Supply only the connection peer. Tenant, Channel, locale, policy and
    // quota must all come from the actual serving middleware.
    request
        .extensions_mut()
        .insert(ConnectInfo("127.0.0.1:39000".parse::<SocketAddr>()?));
    let response = app.clone().oneshot(request).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), max_bytes).await?;
    Ok((status, String::from_utf8(bytes.to_vec())?))
}
