//! Mounted Storefront -> authenticated Product gRPC -> PostgreSQL.
use std::sync::atomic::{AtomicUsize, Ordering};

use rustok_api::PortActor;
use rustok_core::MigrationSource;
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use rustok_product::{CatalogService, ProductCatalogReadRuntime};
use rustok_product_ports::grpc::{
    GrpcProductCatalogReadProvider, ProductCatalogGrpcBearerAuthenticator,
    ProductCatalogGrpcBearerInterceptor, ProductCatalogGrpcOperation, ProductCatalogGrpcService,
    proto::product_catalog_read_service_server::ProductCatalogReadServiceServer,
};
use sea_orm::{ConnectOptions, Database, DatabaseConnection, DbBackend, Statement};
use sea_orm_migration::SchemaManager;
use tokio::sync::oneshot;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::{
    service::Interceptor,
    transport::{Endpoint, Server},
};

use super::*;

const DATABASE_ENV: &str = "RUSTOK_PRODUCT_QUERY_GRAPH_HTTP_DATABASE_URL";
const NATIVE_PATH: &str = "/api/fn/product/storefront/catalog-list";
const GRAPHQL_PATH: &str = "/api/graphql";

#[tokio::test]
#[ignore = "requires a fresh loopback PostgreSQL database named qg_http_*"]
async fn both_mounted_lists_reach_real_postgres_product_over_grpc() -> TestResult<()> {
    let database_url = url::Url::parse(&std::env::var(DATABASE_ENV)?)?;
    if !matches!(database_url.scheme(), "postgres" | "postgresql")
        || database_url.host_str() != Some("127.0.0.1")
        || database_url.port().is_none()
        || !database_url.path().starts_with("/qg_http_")
        || database_url.query().is_some()
    {
        return Err("expected a dedicated qg_http_* PostgreSQL database on 127.0.0.1".into());
    }
    let mut options = ConnectOptions::new(database_url.to_string());
    options.max_connections(3).sqlx_logging(false);
    let db = Database::connect(options).await?;
    let tenant_id = Uuid::new_v4();
    let product_id = Uuid::new_v4();
    seed_owner(&db, tenant_id, product_id).await?;

    // This is the actual CatalogService and production gRPC adapter; only the
    // interceptor adds an assertion counter after authenticating the fixture call.
    let bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let owner = Arc::new(CatalogService::new(db.clone(), bus));
    let token = Uuid::new_v4().simple().to_string();
    let auth = ProductCatalogGrpcBearerAuthenticator::new(
        &token,
        PortActor::service("storefront-query-graph-http-fixture"),
    )?
    .with_allowed_operations([ProductCatalogGrpcOperation::ListFilteredPublishedProducts]);
    let mut auth = ProductCatalogGrpcBearerInterceptor::new(auth);
    let calls = Arc::new(AtomicUsize::new(0));
    let received = calls.clone();
    let grpc = ProductCatalogReadServiceServer::with_interceptor(
        ProductCatalogGrpcService::new(owner),
        move |request: tonic::Request<()>| {
            let result = auth.call(request)?;
            received.fetch_add(1, Ordering::SeqCst);
            Ok(result)
        },
    );
    let grpc_listener = TcpListener::bind("127.0.0.1:0").await?;
    let grpc_addr = grpc_listener.local_addr()?;
    let (stop_grpc, grpc_shutdown) = oneshot::channel();
    let grpc_task = tokio::spawn(
        Server::builder()
            .add_service(grpc)
            .serve_with_incoming_shutdown(TcpListenerStream::new(grpc_listener), async {
                drop(grpc_shutdown.await);
            }),
    );
    let product = GrpcProductCatalogReadProvider::connect(
        Endpoint::from_shared(format!("http://{grpc_addr}"))?
            .connect_timeout(Duration::from_secs(5)),
    )
    .await?
    .with_bearer_token(&token)?;
    let app = tokio::time::timeout(
        Duration::from_secs(60),
        compose_storefront_with_product(
            tenant_id,
            true,
            Some(ProductCatalogReadRuntime::external(Arc::new(product))),
        ),
    )
    .await??;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let (stop_http, http_shutdown) = oneshot::channel();
    let http_task = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async {
            drop(http_shutdown.await);
        })
        .await
    });
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()?;

    for (step, (locale, search, page, total, title)) in [
        ("de", "%", 1, 1, Some("Echter Tisch 50%")),
        ("fr", "Desk", 1, 1, Some("Remote Desk")),
        ("de", "not-found", 1, 0, None),
        ("de", "Desk", 2, 1, None),
    ]
    .into_iter()
    .enumerate()
    {
        let before = 2 * step;
        let (status, native) =
            response_json(native_list(&client, &base, tenant_id, locale, search, page).await?)
                .await?;
        assert_eq!(status, StatusCode::OK, "{native}");
        assert_eq!(calls.load(Ordering::SeqCst), before + 1);
        let (status, graphql) =
            response_json(graphql_list(&client, &base, tenant_id, locale, search, page).await?)
                .await?;
        assert_eq!(status, StatusCode::OK, "{graphql}");
        assert_eq!(calls.load(Ordering::SeqCst), before + 2);
        assert!(graphql.get("errors").is_none(), "{graphql}");
        for list in [&native, &graphql["data"]["storefrontProductCatalog"]] {
            assert_eq!(list["total"], total, "{list}");
            assert_eq!(list["page"], page, "{list}");
            assert_eq!(list["perPage"], 12, "{list}");
            assert_eq!(list["hasNext"], false, "{list}");
            let rows = list["items"].as_array().expect("catalog items");
            if let Some(title) = title {
                assert_eq!(rows.len(), 1, "{list}");
                assert_eq!(rows[0]["id"], product_id.to_string(), "{list}");
                assert_eq!(rows[0]["title"], title, "{list}");
            } else {
                assert!(rows.is_empty(), "{list}");
            }
        }
    }

    stop_grpc.send(()).expect("Product listener is running");
    tokio::time::timeout(Duration::from_secs(5), grpc_task).await???;
    let native = native_list(&client, &base, tenant_id, "de", "Desk", 1).await?;
    assert!(
        native.status().is_server_error(),
        "{}",
        native.text().await?
    );
    let (status, graphql) =
        response_json(graphql_list(&client, &base, tenant_id, "de", "Desk", 1).await?).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        graphql["errors"][0]["extensions"]["code"],
        "PRODUCT_TEMPORARILY_UNAVAILABLE"
    );
    assert!(graphql["data"]["storefrontProductCatalog"].is_null());
    assert_eq!(calls.load(Ordering::SeqCst), 8);

    drop(client);
    stop_http.send(()).expect("Storefront listener is running");
    tokio::time::timeout(Duration::from_secs(5), http_task).await???;
    db.close().await?;
    Ok(())
}

async fn native_list(
    client: &reqwest::Client,
    base: &str,
    tenant: Uuid,
    locale: &str,
    search: &str,
    page: u64,
) -> reqwest::Result<reqwest::Response> {
    let mut form = url::form_urlencoded::Serializer::new(String::new());
    form.append_pair("locale", locale)
        .append_pair("page", &page.to_string())
        .append_pair("search", search);
    client
        .post(format!("{base}{NATIVE_PATH}"))
        .header("x-tenant-id", tenant.to_string())
        .header("content-type", "application/x-www-form-urlencoded")
        .header("accept", "application/json")
        .body(form.finish())
        .send()
        .await
}

async fn graphql_list(
    client: &reqwest::Client,
    base: &str,
    tenant: Uuid,
    locale: &str,
    search: &str,
    page: u64,
) -> reqwest::Result<reqwest::Response> {
    client.post(format!("{base}{GRAPHQL_PATH}")).header("x-tenant-id", tenant.to_string())
        .json(&json!({
            "query": "query Catalog($locale: String!, $search: String!, $page: Int!) { storefrontProductCatalog(locale: $locale, filter: { search: $search, page: $page, perPage: 12 }) { total page perPage hasNext items { id title } } }",
            "variables": { "locale": locale, "search": search, "page": page },
        })).send().await
}

async fn seed_owner(db: &DatabaseConnection, tenant: Uuid, chosen: Uuid) -> TestResult<()> {
    // No Index migration: the actual owner database has no materialized storefront.
    db.execute_unprepared("CREATE TABLE tenants (id UUID PRIMARY KEY); CREATE TABLE oauth_apps (id UUID PRIMARY KEY, tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE, UNIQUE (tenant_id, id));").await?;
    let manager = SchemaManager::new(db);
    for migration in rustok_taxonomy::migrations::migrations()
        .into_iter()
        .chain(rustok_channel::migrations::migrations())
    {
        migration.up(&manager).await?;
    }
    flex::cache_generation::create_field_definition_cache_generation_table(&manager).await?;
    for migration in rustok_product::migrations::migrations()
        .into_iter()
        .chain(rustok_outbox::OutboxModule.migrations())
    {
        migration.up(&manager).await?;
    }
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO tenants (id) VALUES ($1)",
        [tenant.into()],
    ))
    .await?;
    let draft = Uuid::new_v4();
    let restricted = Uuid::new_v4();
    let distractor = Uuid::new_v4();
    for (id, active, visibility) in [
        (chosen, true, json!({})),
        (draft, false, json!({})),
        (
            restricted,
            true,
            json!({"channel_visibility":{"allowed_channel_slugs":["internal"]}}),
        ),
        (distractor, true, json!({})),
    ] {
        db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO products (id, tenant_id, status, published_at, metadata) VALUES ($1, $2, (CASE WHEN $3 THEN 'active' ELSE 'draft' END)::product_status_enum, CASE WHEN $3 THEN now() ELSE NULL END, $4)",
            [id.into(), tenant.into(), active.into(), visibility.into()])).await?;
    }
    for (id, locale, title, handle) in [
        (chosen, "de", "Echter Tisch 50%", "direct-http-de"),
        (chosen, "en", "Remote Desk", "direct-http-en"),
        (draft, "de", "Draft Table 50%", "draft-http"),
        (restricted, "de", "Internal Table 50%", "internal-http"),
        (
            distractor,
            "de",
            "No literal wildcard here",
            "unrelated-http",
        ),
    ] {
        db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO product_translations (id, product_id, tenant_id, locale, title, handle) VALUES ($1, $2, $3, $4, $5, $6)",
            [Uuid::new_v4().into(), id.into(), tenant.into(), locale.into(), title.into(), handle.into()])).await?;
    }
    Ok(())
}
