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
const PRODUCT_CATALOG_NATIVE_PATH: &str = "/api/fn/product/storefront/catalog-list";
const PRODUCT_FACETS_NATIVE_PATH: &str = "/api/fn/product/storefront/catalog-facets";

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
    let facet_category_id: Uuid =
        std::env::var("RUSTOK_PRODUCT_TEST_FACET_CATEGORY_ID")?.parse()?;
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
        compose_storefront(tenant_id, cfg!(feature = "embed-storefront")),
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
    let direct_result = verify_standalone_direct_catalog(
        &client,
        &endpoint,
        tenant_id,
        product_id,
        facet_category_id,
        taxonomy_available,
    )
    .await;
    let facets_result = verify_standalone_storefront_facets(
        &client,
        &endpoint,
        tenant_id,
        facet_category_id,
        taxonomy_available,
    )
    .await;
    let observe_planning =
        browser_probe.is_some() && std::env::var_os("RUSTOK_INDEX_PLAN_EVIDENCE").is_some();
    if observe_planning {
        println!("M91_DIRECT_PLAN_BEGIN");
    }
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
    if observe_planning {
        println!("M91_DIRECT_PLAN_END");
    }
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
    direct_result?;
    println!("PRODUCT_MOUNTED_STOREFRONT_LIST_FILTERS_OK");
    facets_result?;
    println!("PRODUCT_MOUNTED_STOREFRONT_FACETS_OK");
    if observe_planning {
        // One rejected, storage-free plan proves the actual trace target is visible
        // in this same executable. Keep it outside the measured Direct window.
        use rustok_index::{
            EntityName, IndexQuery, IndexQueryScope, ModuleName, Pagination, SchemaRef,
            SchemaRegistry, SchemaVersion,
        };
        println!("M91_DIRECT_PLAN_CONTROL_BEGIN");
        assert!(
            SchemaRegistry::new()
                .plan_query(&IndexQuery {
                    scope: IndexQueryScope {
                        tenant_id,
                        locale: None
                    },
                    schema: SchemaRef {
                        module: ModuleName::new("rustok-product")?,
                        entity: EntityName::new("product")?,
                        version: SchemaVersion::INITIAL,
                    },
                    fields: vec![],
                    filter: None,
                    order_by: vec![],
                    pagination: Pagination::Offset {
                        limit: 1,
                        offset: 0
                    },
                    include_exact_count: false,
                })
                .is_err()
        );
        println!("M91_DIRECT_PLAN_CONTROL_END");
    }
    println!("PRODUCT_REMOTE_STOREFRONT_HTTP_OK");
    Ok(())
}

/// Use the same owner facet through the mounted Leptos and GraphQL contracts.
async fn verify_standalone_storefront_facets(
    client: &reqwest::Client,
    endpoint: &str,
    tenant_id: Uuid,
    category_id: Uuid,
    taxonomy_available: bool,
) -> TestResult<()> {
    for category in [Some(category_id), None] {
        let graphql = client
            .post(format!("{endpoint}/api/graphql"))
            .header("X-Tenant-ID", tenant_id.to_string())
            .json(&json!({
                "query": "query MountedFacets($filter: StorefrontProductCatalogFilter) { storefrontProductCatalogFacets(locale: \"de\", filter: $filter, facetCodes: [\"featured\"]) { code label valueType isLocalized isEnumerable isTruncated totalProducts values { value label count } } }",
                "variables": { "filter": { "categoryId": category, "attributeFilters": ["featured=false"] } },
            }))
            .send()
            .await?;
        let (status, graphql) = response_json(graphql).await?;
        assert_eq!(status, StatusCode::OK, "{graphql}");
        let native = if cfg!(feature = "embed-storefront") {
            let mut form =
                "locale=de&attribute_filters[0]=featured%3Dfalse&facet_codes[0]=featured"
                    .to_owned();
            if let Some(id) = category {
                form.push_str(&format!("&category_id={id}"));
            }
            let response = client
                .post(format!("{endpoint}{PRODUCT_FACETS_NATIVE_PATH}"))
                .header("X-Tenant-ID", tenant_id.to_string())
                .header("content-type", "application/x-www-form-urlencoded")
                .header("accept", "application/json")
                .body(form)
                .send()
                .await?;
            Some((response.status(), response.text().await?))
        } else {
            None
        };

        let facets = &graphql["data"]["storefrontProductCatalogFacets"];
        if category.is_some() && !taxonomy_available {
            assert!(facets.is_null(), "{graphql}");
            let error = &graphql["errors"][0]["extensions"];
            assert_eq!(
                error["code"], "PRODUCT_TEMPORARILY_UNAVAILABLE",
                "{graphql}"
            );
            assert_eq!(error["retryable"], true, "{graphql}");
            if let Some((status, body)) = native {
                assert!(status.is_server_error(), "{status}: {body}");
            }
            continue;
        }

        assert!(graphql.get("errors").is_none(), "{graphql}");
        assert_eq!(facets.as_array().expect("catalog facets").len(), 1);
        let facet = &facets[0];
        assert_eq!(facet["code"], "featured");
        assert_eq!(facet["label"], "Featured");
        assert_eq!(facet["valueType"], "boolean");
        assert_eq!(facet["isEnumerable"], true);
        assert_eq!(facet["isTruncated"], false);
        let expected_total = if category.is_some() { 1 } else { 2 };
        assert_eq!(facet["totalProducts"], expected_total);
        let values = facet["values"].as_array().expect("facet buckets");
        assert_eq!(values.len(), expected_total as usize);
        assert!(
            values
                .iter()
                .any(|bucket| bucket["value"] == "true" && bucket["count"] == 1)
        );
        if category.is_none() {
            assert!(
                values
                    .iter()
                    .any(|bucket| bucket["value"] == "false" && bucket["count"] == 1)
            );
        }
        if let Some((status, body)) = native {
            assert_eq!(status, StatusCode::OK, "{body}");
            let native: Value = serde_json::from_str(&body)?;
            assert_eq!(&native, facets);
        }
    }
    Ok(())
}

/// Exercise Query Graph Direct through the live standalone Product owner, not
/// through the legacy list operations or the scripted binding in the other tests.
async fn verify_standalone_direct_catalog(
    client: &reqwest::Client,
    endpoint: &str,
    tenant_id: Uuid,
    tagged_product_id: Uuid,
    category_id: Uuid,
    taxonomy_available: bool,
) -> TestResult<()> {
    // The tagged Product belongs to a child category and is the only featured
    // web Product. The untagged Product is outside that subtree and not featured.
    for (search, category, featured, expected_count, expect_tagged) in [
        ("Published", None, None, 2, true),
        ("no-fixture-match-451e", None, None, 0, false),
        ("Published", Some(category_id), Some(true), 1, true),
        ("Published", Some(category_id), Some(false), 0, false),
        ("Published", None, Some(false), 1, false),
    ] {
        let attributes = featured.map(|value| format!("featured={value}"));
        let graphql = client
            .post(format!("{endpoint}/api/graphql"))
            .header("X-Tenant-ID", tenant_id.to_string())
            .json(&json!({
                "query": "query DirectCatalog($filter: StorefrontProductCatalogFilter) { storefrontProductCatalog(locale: \"de\", filter: $filter) { items { id title handle tags } total page perPage hasNext } }",
                "variables": { "filter": {
                    "page": 1, "perPage": 12, "search": search,
                    "categoryId": category, "attributeFilters": attributes.iter().collect::<Vec<_>>(),
                } },
            }))
            .send()
            .await?;
        let (graphql_status, graphql) = response_json(graphql).await?;
        assert_eq!(graphql_status, StatusCode::OK, "{graphql}");
        let native = if cfg!(feature = "embed-storefront") {
            let mut form = format!("locale=de&page=1&search={search}");
            if let Some(id) = category {
                form.push_str(&format!("&category_id={id}"));
            }
            if let Some(value) = featured {
                form.push_str(&format!("&attribute_filters[0]=featured%3D{value}"));
            }
            let response = client
                .post(format!("{endpoint}{PRODUCT_CATALOG_NATIVE_PATH}"))
                .header("X-Tenant-ID", tenant_id.to_string())
                .header("content-type", "application/x-www-form-urlencoded")
                .header("accept", "application/json")
                .body(form)
                .send()
                .await?;
            Some((response.status(), response.text().await?))
        } else {
            None
        };

        if (category.is_some() || expect_tagged) && !taxonomy_available {
            assert_eq!(
                graphql["errors"][0]["extensions"]["code"], "PRODUCT_TEMPORARILY_UNAVAILABLE",
                "{graphql}"
            );
            assert_eq!(graphql["errors"][0]["extensions"]["retryable"], true);
            assert!(graphql["data"]["storefrontProductCatalog"].is_null());
            if let Some((status, body)) = native {
                assert!(status.is_server_error(), "{status}: {body}");
            }
            continue;
        }

        assert!(graphql.get("errors").is_none(), "{graphql}");
        let page = &graphql["data"]["storefrontProductCatalog"];
        assert_eq!(
            page["total"], expected_count,
            "search={search}, category={category:?}, featured={featured:?}: {page}"
        );
        assert_eq!(page["page"], 1);
        assert_eq!(page["perPage"], 12);
        assert_eq!(page["hasNext"], false);
        let items = page["items"].as_array().expect("catalog items");
        assert_eq!(items.len(), expected_count as usize);
        if expect_tagged {
            let tagged = items
                .iter()
                .find(|item| item["id"] == tagged_product_id.to_string())
                .expect("tagged Product must be in the requested tenant and channel");
            assert_eq!(tagged["title"], "Published fixture");
            assert_eq!(tagged["tags"], json!(["Remote tag"]));
        } else {
            for item in items {
                assert_ne!(item["id"], tagged_product_id.to_string());
                assert_eq!(item["title"], "Published fixture");
                assert_eq!(item["tags"], json!([]));
            }
        }

        if let Some((status, body)) = native {
            assert_eq!(status, StatusCode::OK, "{body}");
            let native: Value = serde_json::from_str(&body)?;
            for key in ["total", "page", "perPage", "hasNext"] {
                assert_eq!(native[key], page[key], "{key}");
            }
            let native_items = native["items"].as_array().expect("native catalog items");
            assert_eq!(native_items.len(), items.len());
            for (native_item, graphql_item) in native_items.iter().zip(items) {
                for key in ["id", "title", "handle", "tags"] {
                    assert_eq!(native_item[key], graphql_item[key], "{key}");
                }
            }
        }
    }
    Ok(())
}

async fn compose_storefront(tenant_id: Uuid, embed_storefront: bool) -> TestResult<Router> {
    compose_storefront_with_product(tenant_id, embed_storefront, None).await
}

async fn compose_storefront_with_product(
    tenant_id: Uuid,
    embed_storefront: bool,
    selected_product: Option<rustok_product::ProductCatalogReadRuntime>,
) -> TestResult<Router> {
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
    for (locale, name, native_name, is_default) in [
        ("en", "English", "English", true),
        ("de", "German", "Deutsch", false),
    ] {
        db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "INSERT INTO tenant_locales (id, tenant_id, locale, name, native_name, is_default, is_enabled)
             VALUES (?, ?, ?, ?, ?, ?, TRUE)",
            [
                Uuid::new_v4().into(), tenant_id.into(), locale.into(), name.into(),
                native_name.into(), is_default.into(),
            ],
        ))
        .await?;
    }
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
    match selected_product {
        Some(runtime) => ctx.shared_insert(runtime),
        None => configure_product_catalog_deployment(&ctx).await?,
    }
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

#[cfg(feature = "embed-storefront")]
#[path = "product_remote_storefront_http/query_graph_postgres.rs"]
mod query_graph_postgres;

#[cfg(feature = "embed-storefront")]
mod query_graph_direct_http {
    use std::sync::Mutex;

    use rustok_api::{PortContext, PortError};
    use rustok_product::{
        FilteredPublishedProductsRequest, ProductCatalogReadPort, ProductCatalogReadProfile,
        ProductCatalogReadRuntime, ProductProjectionRequest, ProductStatus,
        PublishedProductsRequest, StorefrontProductList, StorefrontProductListItem,
        VariantProductProjectionRequest, dto::ProductResponse,
    };
    use rustok_product_ports::grpc::{
        GrpcProductCatalogReadProvider, ProductCatalogGrpcOperation, ProductCatalogGrpcService,
        TrustedProductCatalogAuthority,
        proto::product_catalog_read_service_server::ProductCatalogReadServiceServer,
    };
    use tokio_stream::wrappers::TcpListenerStream;
    use tonic::transport::{Endpoint, Server};

    use super::*;

    const GRAPHQL_PATH: &str = "/api/graphql";
    const PRIVATE_OWNER_DETAIL: &str = "fixture-internal-product-endpoint";
    const TRACE_PARENT: &str = "00-463ac35c9f6413ad48485a3953bb6124-0020000000000001-01";

    struct CountingProductOwner {
        id: Uuid,
        received: Mutex<Vec<(PortContext, FilteredPublishedProductsRequest)>>,
    }

    #[async_trait::async_trait]
    impl ProductCatalogReadPort for CountingProductOwner {
        async fn read_product_projection(
            &self,
            _: PortContext,
            _: ProductProjectionRequest,
        ) -> Result<ProductResponse, PortError> {
            panic!("the list must not read an individual Product")
        }

        async fn read_variant_product_projection(
            &self,
            _: PortContext,
            _: VariantProductProjectionRequest,
        ) -> Result<ProductResponse, PortError> {
            panic!("the list must not read an individual variant")
        }

        async fn list_published_products(
            &self,
            _: PortContext,
            _: PublishedProductsRequest,
        ) -> Result<StorefrontProductList, PortError> {
            panic!("the filtered list must not fall back to the legacy Product operation")
        }

        async fn list_filtered_published_products(
            &self,
            context: PortContext,
            request: FilteredPublishedProductsRequest,
        ) -> Result<StorefrontProductList, PortError> {
            self.received
                .lock()
                .expect("fixture calls")
                .push((context, request.clone()));
            match request.query.search.as_deref() {
                Some("offline") => {
                    return Err(PortError::unavailable(
                        "product.fixture_offline",
                        PRIVATE_OWNER_DETAIL,
                    ));
                }
                Some("denied") => {
                    return Err(PortError::forbidden(
                        "product.fixture_denied",
                        PRIVATE_OWNER_DETAIL,
                    ));
                }
                // A late successful empty page still must not escape the two-second
                // budget. Keep the fixture bounded even if cancellation is not delivered.
                Some("timeout") => tokio::time::sleep(Duration::from_secs(3)).await,
                _ => {}
            }

            let visible = request.query.search.as_deref() == Some("match");
            let now = chrono::DateTime::from_timestamp(1_700_000_000, 0).expect("fixture time");
            let items = visible
                .then(|| StorefrontProductListItem {
                    id: self.id,
                    status: ProductStatus::Active,
                    title: "Localized Product fixture".into(),
                    handle: "direct-http".into(),
                    seller_id: None,
                    vendor: None,
                    product_type: None,
                    tags: vec!["owner-tag".into()],
                    primary_image: None,
                    price_from: None,
                    created_at: now,
                    published_at: Some(now),
                })
                .into_iter()
                .collect();
            Ok(StorefrontProductList {
                applied_brand_id: request.brand_id,
                applied_tag_id: request.query.tag_id,
                applied_price_filter: None,
                price_filter_available: None,
                items,
                total: if visible { 13 } else { 0 },
                page: request.query.page,
                per_page: request.query.per_page,
                has_next: false,
            })
        }
    }

    #[tokio::test]
    async fn mounted_native_and_graphql_catalog_use_one_direct_product_read_per_request()
    -> TestResult<()> {
        let tenant_id = Uuid::new_v4();
        let product = product_owner_fixture();
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let endpoint = Endpoint::from_shared(format!("http://{}", listener.local_addr()?))?
            .connect_timeout(Duration::from_secs(2));
        let authority = TrustedProductCatalogAuthority::new(
            tenant_id.to_string(),
            rustok_api::PortActor::service("mounted-catalog-fixture"),
        )
        .allow_operation(ProductCatalogGrpcOperation::ListFilteredPublishedProducts);
        let service = ProductCatalogReadServiceServer::with_interceptor(
            ProductCatalogGrpcService::new(product.clone()),
            move |mut request: tonic::Request<()>| {
                request.extensions_mut().insert(authority.clone());
                Ok(request)
            },
        );
        let (stop, shutdown) = tokio::sync::oneshot::channel();
        let grpc = tokio::spawn(async move {
            Server::builder()
                .add_service(service)
                .serve_with_incoming_shutdown(TcpListenerStream::new(listener), async {
                    drop(shutdown.await);
                })
                .await
        });

        let result = async {
            let client = GrpcProductCatalogReadProvider::connect(endpoint).await?;
            let runtime = ProductCatalogReadRuntime::external(Arc::new(client));
            run_mounted_catalog_fixture(tenant_id, &product, runtime).await
        }
        .await;
        // If the receiver already closed, the join below still reports its result.
        stop.send(()).unwrap_or(());
        tokio::time::timeout(Duration::from_secs(5), grpc).await???;
        result
    }

    #[tokio::test]
    async fn mounted_native_and_graphql_catalog_use_the_embedded_direct_product_binding()
    -> TestResult<()> {
        let product = product_owner_fixture();
        let runtime = ProductCatalogReadRuntime::new(
            product.clone(),
            ProductCatalogReadProfile::EmbeddedNative,
        );
        run_mounted_catalog_fixture(Uuid::new_v4(), &product, runtime).await
    }

    fn product_owner_fixture() -> Arc<CountingProductOwner> {
        Arc::new(CountingProductOwner {
            id: Uuid::new_v4(),
            received: Mutex::new(Vec::new()),
        })
    }

    async fn run_mounted_catalog_fixture(
        tenant_id: Uuid,
        product: &CountingProductOwner,
        runtime: ProductCatalogReadRuntime,
    ) -> TestResult<()> {
        let app = tokio::time::timeout(
            Duration::from_secs(60),
            compose_storefront_with_product(tenant_id, true, Some(runtime)),
        )
        .await??;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}", listener.local_addr()?);
        let (stop, shutdown) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(async {
                drop(shutdown.await);
            })
            .await
        });
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(10))
            .build()?;
        let result = exercise(&client, &base, tenant_id, product).await;
        drop(client);
        // If the receiver already closed, the join below still reports its result.
        stop.send(()).unwrap_or(());
        tokio::time::timeout(Duration::from_secs(5), server).await???;
        result
    }

    async fn exercise(
        client: &reqwest::Client,
        base: &str,
        tenant_id: Uuid,
        product: &CountingProductOwner,
    ) -> TestResult<()> {
        for (case, (search, expected_error)) in [
            ("match", None),
            ("empty", None),
            ("offline", Some("PRODUCT_TEMPORARILY_UNAVAILABLE")),
            ("denied", Some("PRODUCT_ACCESS_DENIED")),
            ("timeout", Some("PRODUCT_TEMPORARILY_UNAVAILABLE")),
        ]
        .into_iter()
        .enumerate()
        {
            let traceparent = if search == "empty" {
                "invalid"
            } else {
                TRACE_PARENT
            };
            let expected_traceparent = (search != "empty").then_some(TRACE_PARENT);
            let native = client
                .post(format!("{base}{PRODUCT_CATALOG_NATIVE_PATH}"))
                .header("x-tenant-id", tenant_id.to_string())
                .header("traceparent", traceparent)
                .header("content-type", "application/x-www-form-urlencoded")
                .header("accept", "application/json")
                .body(format!("locale=de&page=2&search={search}"))
                .send()
                .await?;
            let native_status = native.status();
            let native_body = native.text().await?;
            {
                let calls = product.received.lock().expect("native calls");
                assert_eq!(
                    calls.len(),
                    2 * case + 1,
                    "Leptos must call Product once for {search}; {native_status}: {native_body}"
                );
            }

            let graphql = client.post(format!("{base}{GRAPHQL_PATH}"))
                .header("x-tenant-id", tenant_id.to_string())
                .header("traceparent", traceparent)
                .json(&json!({
                    "query": "query Catalog($search: String!) { storefrontProductCatalog(locale: \"de\", filter: { page: 2, perPage: 12, search: $search }) { items { id title tags } total page perPage hasNext } }",
                    "variables": { "search": search },
                }))
                .send().await?;
            let (graphql_status, graphql_body) = response_json(graphql).await?;
            {
                let calls = product.received.lock().expect("GraphQL calls");
                assert_eq!(
                    calls.len(),
                    2 * case + 2,
                    "GraphQL must call Product once for {search}; {graphql_status}: {graphql_body}"
                );
                let [(native, native_request), (graphql, graphql_request)] = &calls[(2 * case)..]
                else {
                    unreachable!("exactly two HTTP calls")
                };
                for context in [native, graphql] {
                    assert_eq!(context.tenant_id, tenant_id.to_string());
                    assert_eq!(context.locale, "de");
                    assert_eq!(context.traceparent.as_deref(), expected_traceparent);
                    assert!(!context.correlation_id.is_empty());
                    assert!(context.deadline_ms.is_some_and(|ms| ms > 0 && ms <= 2_000));
                }
                assert_eq!(native.channel, graphql.channel);
                assert_eq!(native_request, graphql_request);
                assert_eq!(native_request.public_channel_slug, native.channel);
                assert_eq!(native_request.fallback_locale.as_deref(), Some("en"));
                assert_eq!(native_request.query.page, 2);
                assert_eq!(native_request.query.per_page, 12);
                assert_eq!(native_request.query.search.as_deref(), Some(search));
            }

            assert_eq!(graphql_status, StatusCode::OK, "{graphql_body}");
            if let Some(expected_error) = expected_error {
                assert!(
                    native_status.is_server_error(),
                    "{native_status}: {native_body}"
                );
                assert!(!native_body.contains(PRIVATE_OWNER_DETAIL), "{native_body}");
                assert_eq!(
                    graphql_body["errors"][0]["extensions"]["code"],
                    expected_error
                );
                assert!(
                    !graphql_body.to_string().contains(PRIVATE_OWNER_DETAIL),
                    "{graphql_body}"
                );
                continue;
            }

            assert_eq!(native_status, StatusCode::OK, "{native_body}");
            assert!(graphql_body.get("errors").is_none(), "{graphql_body}");
            let native_body: Value = serde_json::from_str(&native_body)?;
            let graphql_result = &graphql_body["data"]["storefrontProductCatalog"];
            for key in ["total", "page", "perPage", "hasNext"] {
                assert_eq!(native_body[key], graphql_result[key], "{key}");
            }
            let expected_total = if search == "match" { 13 } else { 0 };
            assert_eq!(native_body["total"], expected_total);
            assert_eq!(native_body["page"], 2);
            assert_eq!(native_body["perPage"], 12);
            assert_eq!(native_body["hasNext"], false);
            if search == "match" {
                for document in [&native_body, graphql_result] {
                    assert_eq!(document["items"].as_array().expect("result items").len(), 1);
                    assert_eq!(document["items"][0]["id"], product.id.to_string());
                    assert_eq!(document["items"][0]["title"], "Localized Product fixture");
                    assert_eq!(document["items"][0]["tags"], json!(["owner-tag"]));
                }
            } else {
                assert_eq!(native_body["items"], json!([]));
                assert_eq!(graphql_result["items"], json!([]));
            }
        }
        Ok(())
    }
}
