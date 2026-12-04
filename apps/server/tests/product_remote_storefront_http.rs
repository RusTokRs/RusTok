#![allow(clippy::print_stdout, clippy::print_stderr)]

#![cfg(feature = "mod-commerce")]

mod support;
use support::test_auth_config;

use std::{net::SocketAddr, sync::Arc, time::Duration};

use axum::{Router, http::StatusCode};
use rustok_build::DeploymentProfile;
use rustok_channel::{ChannelService, CreateChannelInput};
use rustok_core::events::EventTransport;
use rustok_migrations::SqliteTestMigrator;
use rustok_modules::ModuleControlPlane;
use rustok_server::{
    common::settings::{RuntimeHostMode, RustokSettings, TenantRuntimeProfile},
    middleware::{rate_limit::PathRateLimitMiddlewareState, tenant},
    models::tenants,
    modules::{DeploymentSurfaceContract, ManifestManager, build_registry},
    routes::build_application_router,
    services::{
        app_router::compose_application_router,
        app_runtime::AppRuntimeBootstrap,
        cache_runtime::ensure_cache_service,
        event_bus::transactional_event_bus_from_context,
        graphql_schema::init_graphql_schema,
        host_runtime::{initialize_host_runtime_context, initialize_serving_runtime_services},
        marketplace_catalog_adapter::ServerMarketplaceCatalog,
        module_event_dispatcher::build_shared_runtime_extensions_with_host_providers,
        platform_composition::PlatformCompositionService,
        product_catalog_deployment::configure_product_catalog_deployment,
        server_runtime_context::{ServerAuthRuntime, ServerRuntimeContext},
    },
};
use rustok_test_utils::db::setup_test_db_with_migrations;
use sea_orm::{ActiveModelTrait, ConnectionTrait, DatabaseBackend, Set, Statement};
use serde_json::{Value, json};
use tokio::{net::TcpListener, sync::Notify};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn std::error::Error>>;
const TEST_TENANT_SLUG: &str = "catalog-consumer";

#[tokio::test]
#[ignore = "requires the standalone Product and Taxonomy process fixture"]
async fn mounted_storefront_lists_use_the_selected_product_process() -> TestResult<()> {
    rustok_telemetry::init(rustok_telemetry::TelemetryConfig {
        service_name: "product-storefront-fixture".into(),
        log_format: rustok_telemetry::LogFormat::Pretty,
        metrics: false,
        otel: None,
    })?;
    let tenant_id: Uuid = std::env::var("RUSTOK_PRODUCT_TEST_TENANT_ID")?.parse()?;
    let product_id: Uuid = std::env::var("RUSTOK_PRODUCT_TEST_PRODUCT_ID")?.parse()?;
    let taxonomy_available: bool =
        std::env::var("RUSTOK_PRODUCT_TEST_TAXONOMY_AVAILABLE")?.parse()?;
    let browser_probe = taxonomy_available
        .then(|| std::env::var_os("RUSTOK_PRODUCT_TEST_STOREFRONT_PROBE"))
        .flatten();
    if browser_probe.is_some() && !cfg!(feature = "embed-storefront") {
        return Err("The storefront browser probe requires the embed-storefront feature".into());
    }
    let app = tokio::time::timeout(
        Duration::from_secs(60),
        compose_storefront(tenant_id, browser_probe.is_some()),
    )
    .await
    .map_err(|_| std::io::Error::other("Timed out preparing the Commerce HTTP runtime"))??;
    eprintln!("Commerce storefront runtime composed");
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = format!("http://{}", listener.local_addr()?);
    let stop = Arc::new(Notify::new());
    let shutdown = stop.clone();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async move { shutdown.notified().await })
        .await
    });
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()?;
    let rest = client
        .get(format!(
            "{endpoint}/store/products?locale=de&page=2&per_page=1"
        ))
        .header("X-Tenant-ID", tenant_id.to_string())
        .send()
        .await?;
    eprintln!("Commerce storefront REST responded");
    let graphql = client
        .post(format!("{endpoint}/api/graphql"))
        .header("X-Tenant-ID", tenant_id.to_string())
        .json(&json!({
            "query": "{ storefrontProducts(locale: \"de\", filter: { page: 2, perPage: 1 }) { items { id title tags } total } }"
        }))
        .send().await?;
    eprintln!("Commerce storefront GraphQL responded");
    let (rest_status, rest_body) = response_json(rest).await?;
    let (graphql_status, graphql_body) = response_json(graphql).await?;
    let browser_result = if let Some(probe) = browser_probe {
        let mut child = tokio::process::Command::new(probe)
            .env("RUSTOK_STOREFRONT_PROBE_API", &endpoint)
            .env("RUSTOK_STOREFRONT_PROBE_TENANT", TEST_TENANT_SLUG)
            .env("RUSTOK_STOREFRONT_PROBE_PRODUCT", product_id.to_string())
            .kill_on_drop(true)
            .spawn()?;
        Some(tokio::time::timeout(Duration::from_secs(160), child.wait()).await)
    } else {
        None
    };
    drop(client);
    stop.notify_one();
    tokio::time::timeout(Duration::from_secs(5), server)
        .await
        .map_err(|_| {
            std::io::Error::other("Timed out shutting down the Commerce HTTP listener")
        })???;
    if let Some(result) = browser_result {
        let status = result
            .map_err(|_| std::io::Error::other("The storefront browser probe timed out"))??;
        if !status.success() {
            return Err(
                format!("The mounted storefront browser probe failed with {status}").into(),
            );
        }
    }

    assert_eq!(graphql_status, StatusCode::OK, "{graphql_body}");
    if taxonomy_available {
        assert_eq!(rest_status, StatusCode::OK, "{rest_body}");
        assert!(graphql_body.get("errors").is_none(), "{graphql_body}");
        let expected = json!({
            "id": product_id,
            "title": "Published fixture",
            "tags": ["Remote tag"],
        });
        for item in [
            &rest_body["data"][0],
            &graphql_body["data"]["storefrontProducts"]["items"][0],
        ] {
            assert_eq!(item["id"], expected["id"], "{item}");
            assert_eq!(item["title"], expected["title"], "{item}");
            assert_eq!(item["tags"], expected["tags"], "{item}");
        }
        assert_eq!(rest_body["meta"]["total"], 2);
        assert_eq!(graphql_body["data"]["storefrontProducts"]["total"], 2);
    } else {
        assert_eq!(rest_status, StatusCode::SERVICE_UNAVAILABLE, "{rest_body}");
        assert_eq!(
            rest_body["code"], "commerce_store_product_unavailable",
            "{rest_body}"
        );
        assert_eq!(rest_body["retryable"], true, "{rest_body}");
        assert_eq!(
            graphql_body["errors"][0]["extensions"]["code"], "PRODUCT_TEMPORARILY_UNAVAILABLE",
            "{graphql_body}"
        );
        assert_eq!(
            graphql_body["errors"][0]["extensions"]["retryable"], true,
            "{graphql_body}"
        );
        assert!(graphql_body["data"]["storefrontProducts"].is_null());
    }
    println!("PRODUCT_REMOTE_STOREFRONT_HTTP_OK");
    Ok(())
}

async fn compose_storefront(tenant_id: Uuid, embed_storefront: bool) -> TestResult<Router> {
    eprintln!("Applying platform migrations to the Commerce fixture database");
    let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
    eprintln!("Commerce fixture database migrated");
    let now = chrono::Utc::now().fixed_offset();
    tenants::ActiveModel {
        id: Set(tenant_id),
        name: Set("Remote catalog consumer".into()),
        slug: Set(TEST_TENANT_SLUG.into()),
        domain: Set(None),
        settings: Set(json!({})),
        default_locale: Set("en".into()),
        is_active: Set(true),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(&db)
    .await?;
    for slug in ["product", "commerce"] {
        db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "INSERT INTO tenant_modules (id, tenant_id, module_slug, enabled, settings, created_at, updated_at)
             VALUES (?, ?, ?, TRUE, '{}', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
            [Uuid::new_v4().into(), tenant_id.into(), slug.into()],
        )).await?;
    }
    let channels = ChannelService::new(db.clone());
    channels
        .create_channel(CreateChannelInput {
            tenant_id,
            slug: "web".into(),
            name: "Web".into(),
            settings: None,
        })
        .await?;
    eprintln!("Commerce fixture tenant and default channel seeded");

    let mut settings = RustokSettings::default();
    let host_mode = if embed_storefront {
        RuntimeHostMode::StorefrontSsr
    } else {
        RuntimeHostMode::Api
    };
    settings.runtime.host_mode = host_mode;
    settings.tenant.profile = TenantRuntimeProfile::Development;
    let ctx = ServerRuntimeContext::new(db.clone(), settings.clone());
    let cache = ensure_cache_service(&ctx);
    tenant::init_tenant_cache_infrastructure(&ctx, &cache).await?;
    ctx.shared_insert(Arc::new(rustok_outbox::OutboxTransport::new(db)) as Arc<dyn EventTransport>);
    ctx.shared_insert(transactional_event_bus_from_context(&ctx));
    ctx.shared_insert(rustok_storage::StorageRuntime::in_memory());
    configure_product_catalog_deployment(&ctx).await?;
    eprintln!("Commerce connected to the selected Product provider");

    let registry = build_registry();
    let mut manifest = ManifestManager::load()?;
    manifest.modules.retain(|slug, _| registry.contains(slug));
    manifest
        .settings
        .default_enabled
        .retain(|slug| registry.contains(slug));
    manifest.build.server.embed_admin = false;
    manifest.build.server.embed_storefront = embed_storefront;
    ManifestManager::validate(&manifest)?;
    ManifestManager::validate_with_registry(&manifest, &registry)?;
    let snapshot = PlatformCompositionService::manifest_snapshot_json(&manifest)?;
    ModuleControlPlane::new(ctx.db_clone())
        .composition()
        .ensure_active_snapshot(&snapshot, "product-storefront-fixture")
        .await?;
    let auth = test_auth_config();
    let extensions = build_shared_runtime_extensions_with_host_providers(
        &registry,
        &settings,
        ctx.clone(),
        auth.clone(),
    )?;
    ctx.shared_insert(extensions);
    ctx.shared_insert(registry.clone());
    ctx.shared_insert(rustok_modules::SharedModuleMarketplaceCatalog(Arc::new(
        ServerMarketplaceCatalog::new(ctx.clone(), registry.clone()),
    )));
    initialize_host_runtime_context(&ctx)?;
    initialize_serving_runtime_services(&ctx)?;
    let graphql_schema = init_graphql_schema(&ctx)?;
    eprintln!("Commerce GraphQL schema composed");
    let auth_runtime = ServerAuthRuntime::new(ctx.clone(), auth.clone());
    let runtime = AppRuntimeBootstrap {
        deployment_surfaces: DeploymentSurfaceContract {
            profile: if embed_storefront {
                DeploymentProfile::ServerWithStorefront
            } else {
                DeploymentProfile::HeadlessApi
            },
            embed_admin: false,
            embed_storefront,
        },
        registry,
        graphql_schema: Some(graphql_schema),
        rate_limit_state: PathRateLimitMiddlewareState {
            policies: Arc::new(Vec::new()),
            auth_config: Some(auth),
            trusted_auth_dimensions: settings.rate_limit.trusted_auth_dimensions,
            request_trust: settings.runtime.request_trust.clone(),
        },
    };
    Ok(compose_application_router(
        build_application_router(host_mode, &settings).with_state(auth_runtime.clone()),
        ctx,
        auth_runtime,
        json!({}),
        runtime,
        &settings,
    )?)
}

async fn response_json(response: reqwest::Response) -> TestResult<(StatusCode, Value)> {
    let status = response.status();
    let body = response.bytes().await?;
    let json = serde_json::from_slice(&body).map_err(|error| {
        std::io::Error::other(format!(
            "{status}: {error}: {}",
            String::from_utf8_lossy(&body)
        ))
    })?;
    Ok((status, json))
}
