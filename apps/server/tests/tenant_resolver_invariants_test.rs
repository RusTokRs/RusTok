use axum::{
    Extension, Json, Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
    middleware,
    routing::get,
};
use rustok_api::context::LoginTenant;
use rustok_cache::{CacheDeploymentMode, CacheService};
use rustok_migrations::SqliteTestMigrator as Migrator;
use rustok_server::{
    common::settings::{RustokSettings, TenantResolutionMode, TenantRuntimeProfile},
    context::{ChannelContext, ChannelContextExtension, ChannelResolutionSource, OptionalChannel},
    controllers::auth,
    extractors::tenant::CurrentTenant,
    middleware::{channel, tenant},
    services::{
        app_lifecycle::shutdown_runtime_workers,
        server_runtime_context::{ServerAuthRuntime, ServerRuntimeContext},
    },
};
use sea_orm::{ActiveModelTrait, DatabaseConnection, Set};
use serial_test::serial;
use tower::ServiceExt;
use uuid::Uuid;

async fn tenant_probe(CurrentTenant(tenant): CurrentTenant) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "id": tenant.id,
        "slug": tenant.slug,
        "is_active": tenant.is_active,
    }))
}

async fn tenant_channel_probe(
    CurrentTenant(tenant): CurrentTenant,
    OptionalChannel(channel): OptionalChannel,
) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "tenant_id": tenant.id,
        "channel_id": channel.as_ref().map(|channel| channel.id),
        "channel_tenant_id": channel.as_ref().map(|channel| channel.tenant_id),
    }))
}

async fn setup_tenant_router(
    settings: RustokSettings,
) -> (DatabaseConnection, ServerRuntimeContext, Router) {
    let db = rustok_test_utils::db::setup_test_db_with_migrations::<Migrator>().await;
    setup_tenant_router_on(settings, db).await
}

async fn setup_tenant_router_on(
    settings: RustokSettings,
    db: DatabaseConnection,
) -> (DatabaseConnection, ServerRuntimeContext, Router) {
    let runtime_ctx = ServerRuntimeContext::new(db.clone(), settings);
    let cache_service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
    tenant::init_tenant_cache_infrastructure(&runtime_ctx, &cache_service)
        .await
        .expect("initialize tenant cache");

    let auth = auth::router().with_state(ServerAuthRuntime::without_auth(runtime_ctx.clone()));
    let app = Router::new()
        .merge(auth)
        .route(
            "/admin/login",
            get(|Extension(binding): Extension<LoginTenant>| async move { Json(binding) }),
        )
        .route("/tenant-probe", get(tenant_probe))
        .route("/api/graphql", get(tenant_probe))
        .route("/storefront/products", get(tenant_probe))
        .route(
            "/tenant-channel-probe",
            get(tenant_channel_probe).layer(middleware::from_fn_with_state(
                runtime_ctx.clone(),
                channel::resolve,
            )),
        )
        .route_layer(middleware::from_fn_with_state(
            runtime_ctx.clone(),
            tenant::resolve,
        ))
        .with_state(runtime_ctx.clone());

    (db, runtime_ctx, app)
}

async fn request_path(app: &Router, path: &str, tenant_header: Option<&str>) -> StatusCode {
    let mut builder = Request::builder().uri(path);
    if let Some(tenant_header) = tenant_header {
        builder = builder.header("X-Tenant-ID", tenant_header);
    }
    app.clone()
        .oneshot(builder.body(Body::empty()).expect("request"))
        .await
        .expect("tenant-bound request should complete")
        .status()
}

async fn request_tenant_slug(app: &Router, tenant_header: &str) -> (StatusCode, Option<String>) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/tenant-probe")
                .header("X-Tenant-ID", tenant_header)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("tenant probe request should complete");

    let status = response.status();
    if !status.is_success() {
        return (status, None);
    }

    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body should read");
    let payload: serde_json::Value = serde_json::from_slice(&body).expect("json payload");
    (status, payload["slug"].as_str().map(ToString::to_string))
}

async fn request_host_tenant_slug(app: &Router, host: &str) -> (StatusCode, Option<String>) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/tenant-probe")
                .header("host", host)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("tenant host probe request should complete");

    let status = response.status();
    if !status.is_success() {
        return (status, None);
    }

    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body should read");
    let payload: serde_json::Value = serde_json::from_slice(&body).expect("json payload");
    (status, payload["slug"].as_str().map(ToString::to_string))
}

async fn insert_tenant(
    db: &DatabaseConnection,
    slug: &str,
    domain: Option<&str>,
    is_active: bool,
) -> rustok_tenant::entities::tenant::Model {
    let now = chrono::Utc::now();

    rustok_tenant::entities::tenant::ActiveModel {
        id: Set(Uuid::new_v4()),
        name: Set(format!("{slug} tenant")),
        slug: Set(slug.to_string()),
        domain: Set(domain.map(ToString::to_string)),
        settings: Set(serde_json::json!({})),
        default_locale: Set("en".to_string()),
        is_active: Set(is_active),
        created_at: Set(now.into()),
        updated_at: Set(now.into()),
    }
    .insert(db)
    .await
    .expect("tenant should insert")
}

async fn login_options(app: &Router) -> serde_json::Value {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/auth/login-options")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response.headers()["cache-control"]
            .to_str()
            .unwrap()
            .contains("no-store")
    );
    serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap()).unwrap()
}

#[tokio::test]
#[serial]
async fn fixed_installation_retries_setup_and_serves_warm_requests_without_a_database() {
    use rustok_installer_persistence::entities::install_session;
    let mut settings = RustokSettings::default();
    settings.tenant.profile = TenantRuntimeProfile::SingleTenant;
    let (db, ctx, app) = setup_tenant_router(settings).await;
    let site = insert_tenant(&db, "installed-site", None, true).await;
    // A tenant row alone is not installation evidence.
    assert_eq!(
        request_path(&app, "/api/auth/login-options", None).await,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    install_session::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(Some(site.id)),
        status: Set("completed".into()),
        profile: Set("monolith".into()),
        environment: Set("local".into()),
        database_engine: Set("sqlite".into()),
        seed_profile: Set("minimal".into()),
        plan_snapshot: Set(serde_json::json!({})),
        completed_at: Set(Some(chrono::Utc::now())),
        ..Default::default()
    }
    .insert(&db)
    .await
    .unwrap();

    let expected = serde_json::json!({"mode":"fixed", "slug":"installed-site"});
    assert_eq!(login_options(&app).await, expected);
    db.close().await.unwrap();
    assert_eq!(login_options(&app).await, expected);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/admin/login")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(
            &to_bytes(response.into_body(), 1024).await.unwrap()
        )
        .unwrap(),
        expected
    );
    assert_eq!(
        request_path(&app, "/tenant-probe", None).await,
        StatusCode::OK
    );
    shutdown_runtime_workers(&ctx).await.unwrap();
}

#[tokio::test]
#[serial]
async fn root_tenant_survives_single_to_multi_profile_transition() {
    use rustok_installer::{InstallSessionRecord, InstallState};
    use rustok_installer_persistence::{InstallerPersistenceService, entities::install_session};

    let db = rustok_test_utils::db::setup_test_db_with_migrations::<Migrator>().await;
    let root = insert_tenant(&db, "root-site", None, true).await;
    let verified = install_session::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(Some(root.id)),
        status: Set("verified".into()),
        profile: Set("monolith".into()),
        environment: Set("local".into()),
        database_engine: Set("sqlite".into()),
        seed_profile: Set("minimal".into()),
        plan_snapshot: Set(serde_json::json!({})),
        attempt_generation: Set(1),
        lock_owner: Set(Some("profile-transition-fixture".into())),
        lock_expires_at: Set(Some(chrono::Utc::now() + chrono::Duration::minutes(5))),
        ..Default::default()
    }
    .insert(&db)
    .await
    .unwrap();
    InstallerPersistenceService::new(db.clone())
        .set_state(
            &InstallSessionRecord {
                id: verified.id,
                tenant_id: verified.tenant_id,
                status: verified.status,
                attempt_generation: verified.attempt_generation,
                lock_owner: verified.lock_owner,
                lock_expires_at: verified.lock_expires_at,
            },
            InstallState::Completed,
        )
        .await
        .unwrap();
    assert_eq!(
        rustok_tenant::TenantService::root_tenant_id(&db)
            .await
            .unwrap(),
        Some(root.id)
    );

    let mut fixed = RustokSettings::default();
    fixed.tenant.profile = TenantRuntimeProfile::SingleTenant;
    let (_, fixed_ctx, app) = setup_tenant_router_on(fixed, db.clone()).await;
    tenant::validate_persisted_tenant_profile(&fixed_ctx)
        .await
        .unwrap();
    assert_eq!(
        login_options(&app).await,
        serde_json::json!({"mode":"fixed", "slug":"root-site"})
    );
    assert_eq!(
        request_tenant_slug(&app, "another").await,
        (StatusCode::OK, Some(root.slug.clone()))
    );
    shutdown_runtime_workers(&fixed_ctx).await.unwrap();

    let mut multi = RustokSettings::default();
    multi.tenant.profile = TenantRuntimeProfile::MultiTenant;
    let (_, multi_ctx, app) = setup_tenant_router_on(multi, db.clone()).await;
    tenant::validate_persisted_tenant_profile(&multi_ctx)
        .await
        .unwrap();
    let second = insert_tenant(&db, "second-site", None, true).await;
    for (id, slug) in [(root.id, root.slug), (second.id, second.slug)] {
        assert_eq!(
            request_tenant_slug(&app, &id.to_string()).await,
            (StatusCode::OK, Some(slug))
        );
    }
    assert_eq!(
        rustok_tenant::TenantService::root_tenant_id(&db)
            .await
            .unwrap(),
        Some(root.id)
    );
    assert!(
        tenant::validate_persisted_tenant_profile(&fixed_ctx)
            .await
            .is_err()
    );
    shutdown_runtime_workers(&multi_ctx).await.unwrap();
}

#[tokio::test]
#[serial]
async fn single_tenant_login_and_requests_share_the_runtime_cache() {
    let db = rustok_test_utils::db::setup_test_db_with_migrations::<Migrator>().await;
    let site = insert_tenant(&db, "real-site", None, true).await;
    let foreign = insert_tenant(&db, "foreign", None, true).await;
    let mut settings = RustokSettings::default();
    settings.tenant.profile = TenantRuntimeProfile::SingleTenant;
    settings.tenant.default_id = Some(site.id);
    let (db, ctx, app) = setup_tenant_router_on(settings, db).await;
    assert!(ctx.shared_contains::<std::sync::Arc<tenant::TenantCacheInfrastructure>>());
    assert_eq!(
        login_options(&app).await,
        serde_json::json!({"mode":"fixed", "slug":"real-site"})
    );
    assert_eq!(
        request_path(&app, "/api/graphql", None).await,
        StatusCode::OK
    );
    assert_eq!(
        request_tenant_slug(&app, &foreign.id.to_string()).await,
        (StatusCode::OK, Some(site.slug.clone()))
    );
    let stats = tenant::tenant_cache_stats(&ctx).await;
    assert_eq!(stats.misses, 1);
    assert!(stats.hits >= 2);
    assert_eq!((stats.negative_hits, stats.negative_misses), (0, 1));
    // Even warm login and routing depend on the host's exact CacheService.
    let cache = ctx.shared_get::<CacheService>().unwrap();
    let pause = cache
        .quiesce_value_backends(std::time::Duration::from_secs(1))
        .await
        .unwrap();
    for path in ["/tenant-probe", "/api/auth/login-options"] {
        assert_eq!(
            request_path(&app, path, None).await,
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }
    drop(pause);
    assert_eq!(login_options(&app).await["slug"], "real-site");

    let mut updated: rustok_tenant::entities::tenant::ActiveModel = site.into();
    updated.slug = Set("renamed-site".to_owned());
    let site = updated.update(&db).await.unwrap();
    tenant::invalidate_tenant_cache_by_uuid(&ctx, site.id)
        .await
        .unwrap();
    assert_eq!(login_options(&app).await["slug"], "renamed-site");

    shutdown_runtime_workers(&ctx).await.unwrap();
    let mut disabled: rustok_tenant::entities::tenant::ActiveModel = site.into();
    disabled.is_active = Set(false);
    disabled.update(&db).await.unwrap();
    for path in ["/tenant-probe", "/api/auth/login-options"] {
        assert_eq!(request_path(&app, path, None).await, StatusCode::FORBIDDEN);
    }
}

#[tokio::test]
#[serial]
async fn request_selectors_share_the_runtime_cache_without_crossing_tenants() {
    let (db, ctx, app) = setup_tenant_router(RustokSettings::default()).await;
    let first = insert_tenant(&db, "first-site", None, true).await;
    let second = insert_tenant(&db, "second-site", None, true).await;
    let one = first.id.to_string();
    let two = second.id.to_string();
    let (a, b) = tokio::join!(
        request_tenant_slug(&app, &one),
        request_tenant_slug(&app, &one)
    );
    assert_eq!(a, (StatusCode::OK, Some(first.slug.clone())));
    assert_eq!(a, b);
    assert_eq!(
        request_tenant_slug(&app, &two).await,
        (StatusCode::OK, Some(second.slug.clone()))
    );
    let cold = tenant::tenant_cache_stats(&ctx).await;
    assert_eq!(cold.negative_misses, 2, "one cache fill per selector");
    let cache = ctx.shared_get::<CacheService>().unwrap();
    let pause = cache
        .quiesce_value_backends(std::time::Duration::from_secs(1))
        .await
        .unwrap();
    assert_eq!(
        request_path(&app, "/tenant-probe", Some(&one)).await,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    drop(pause);

    db.close().await.unwrap();
    for (id, slug) in [(&one, first.slug), (&two, second.slug)] {
        assert_eq!(
            request_tenant_slug(&app, id).await,
            (StatusCode::OK, Some(slug))
        );
    }
    let warm = tenant::tenant_cache_stats(&ctx).await;
    assert_eq!(warm.hits, cold.hits + 2);
    assert_eq!(
        warm.negative_misses, cold.negative_misses,
        "warm hits do not probe the shared backends"
    );
    shutdown_runtime_workers(&ctx).await.unwrap();
}

#[tokio::test]
#[serial]
async fn tenant_bound_http_transports_reject_missing_tenant_assertion() {
    let settings = RustokSettings::default();
    let (_db, _runtime_ctx, app) = setup_tenant_router(settings).await;

    assert_eq!(
        login_options(&app).await,
        serde_json::json!({"mode":"select"})
    );
    for path in ["/tenant-probe", "/api/graphql", "/storefront/products"] {
        assert_eq!(
            request_path(&app, path, None).await,
            StatusCode::BAD_REQUEST,
            "{path} must fail closed without tenant identity"
        );
    }
}

#[tokio::test]
#[serial]
async fn tenant_bound_http_transports_reject_attacker_controlled_identifier() {
    let settings = RustokSettings::default();
    let (_db, _runtime_ctx, app) = setup_tenant_router(settings).await;

    for path in ["/tenant-probe", "/api/graphql", "/storefront/products"] {
        assert_eq!(
            request_path(&app, path, Some("../../other-tenant")).await,
            StatusCode::BAD_REQUEST,
            "{path} must reject malformed tenant identity"
        );
    }
}

#[tokio::test]
#[serial]
async fn channel_selectors_never_establish_or_replace_the_tenant() {
    use rustok_channel::{ChannelService, CreateChannelInput, CreateChannelTargetInput};

    let (db, _runtime_ctx, app) = setup_tenant_router(RustokSettings::default()).await;
    let a = insert_tenant(&db, "boundary-a", None, true).await;
    let b = insert_tenant(&db, "boundary-b", None, true).await;
    let empty = insert_tenant(&db, "boundary-empty", None, true).await;
    let service = ChannelService::new(db);
    let create = |tenant_id| CreateChannelInput {
        tenant_id,
        slug: "store".into(),
        name: "Store".into(),
        settings: None,
    };
    let a_channel = service.create_channel(create(a.id)).await.unwrap();
    let b_channel = service.create_channel(create(b.id)).await.unwrap();
    service
        .add_target(
            b_channel.id,
            CreateChannelTargetInput {
                target_type: "web_domain".into(),
                value: "foreign-store.example.test".into(),
                is_primary: true,
                settings: None,
            },
        )
        .await
        .unwrap();

    let request = |tenant_id: Option<Uuid>| {
        let mut request = Request::builder()
            .uri("/tenant-channel-probe?channel=store")
            .header("X-Channel-ID", b_channel.id.to_string())
            .header("X-Channel-Slug", "store")
            .header("host", "foreign-store.example.test");
        if let Some(tenant_id) = tenant_id {
            request = request.header("X-Tenant-ID", tenant_id.to_string());
        }
        request.body(Body::empty()).unwrap()
    };
    assert_eq!(
        app.clone().oneshot(request(None)).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );
    for (tenant_id, expected) in [
        (a.id, Some(a_channel.id)),
        (b.id, Some(b_channel.id)),
        (empty.id, None),
    ] {
        let mut request = request(Some(tenant_id));
        // Simulate stale context from another host adapter. In particular,
        // an empty tenant must never inherit a channel after a lookup miss.
        request
            .extensions_mut()
            .insert(ChannelContextExtension(ChannelContext {
                id: b_channel.id,
                tenant_id: b.id,
                slug: "store".into(),
                name: "Foreign store".into(),
                is_active: true,
                status: "active".into(),
                target_type: None,
                target_value: None,
                settings: serde_json::json!({}),
                resolution_source: ChannelResolutionSource::HeaderId,
                resolution_trace: vec![],
            }));
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(payload["tenant_id"], serde_json::json!(tenant_id));
        assert_eq!(payload["channel_id"], serde_json::json!(expected));
        assert_eq!(
            payload["channel_tenant_id"],
            serde_json::json!(expected.map(|_| tenant_id))
        );
    }
}

#[tokio::test]
#[serial]
async fn host_tenant_resolution_does_not_search_channel_targets() {
    use rustok_channel::{ChannelService, CreateChannelInput, CreateChannelTargetInput};

    let mut settings = RustokSettings::default();
    settings.tenant.resolution = TenantResolutionMode::Host;
    let (db, _runtime_ctx, app) = setup_tenant_router(settings).await;
    let tenant = insert_tenant(&db, "boundary-host", Some("workspace.example.test"), true).await;
    let service = ChannelService::new(db);
    let channel = service
        .create_channel(CreateChannelInput {
            tenant_id: tenant.id,
            slug: "store".into(),
            name: "Store".into(),
            settings: None,
        })
        .await
        .unwrap();
    service
        .add_target(
            channel.id,
            CreateChannelTargetInput {
                target_type: "web_domain".into(),
                value: "storefront.example.test".into(),
                is_primary: true,
                settings: None,
            },
        )
        .await
        .unwrap();

    let (status, slug) = request_host_tenant_slug(&app, "storefront.example.test").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(slug.is_none());
    let (status, slug) = request_host_tenant_slug(&app, "workspace.example.test").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(slug.as_deref(), Some("boundary-host"));
}

#[tokio::test]
#[serial]
async fn header_resolution_resolves_active_tenant_context() {
    let mut settings = RustokSettings::default();
    settings.tenant.resolution = TenantResolutionMode::Header;

    let (db, _runtime_ctx, app) = setup_tenant_router(settings).await;
    insert_tenant(&db, "resolver-header", None, true).await;

    let response = app
        .oneshot(
            Request::builder()
                .uri("/tenant-probe")
                .header("X-Tenant-ID", "resolver-header")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("header resolver request should complete");

    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body should read");

    assert_eq!(status, StatusCode::OK);
    let payload: serde_json::Value = serde_json::from_slice(&body).expect("json payload");
    assert_eq!(payload["slug"], "resolver-header");
}

#[tokio::test]
#[serial]
async fn host_resolution_resolves_tenant_by_domain() {
    let mut settings = RustokSettings::default();
    settings.tenant.resolution = TenantResolutionMode::Host;

    let (db, _runtime_ctx, app) = setup_tenant_router(settings).await;
    insert_tenant(
        &db,
        "resolver-host",
        Some("resolver-host.example.test"),
        true,
    )
    .await;

    for host in [
        "resolver-host.example.test",
        "Resolver-Host.Example.TEST.:443",
    ] {
        assert_eq!(
            request_host_tenant_slug(&app, host).await,
            (StatusCode::OK, Some("resolver-host".to_string()))
        );
    }
    assert_eq!(
        request_host_tenant_slug(&app, "resolver-host.example.test..").await,
        (StatusCode::BAD_REQUEST, None)
    );
}

#[tokio::test]
#[serial]
async fn subdomain_resolution_extracts_slug_and_resolves_tenant() {
    let mut settings = RustokSettings::default();
    settings.tenant.resolution = TenantResolutionMode::Subdomain;
    settings.tenant.base_domains = vec!["example.test".to_string()];

    let (db, _runtime_ctx, app) = setup_tenant_router(settings).await;
    insert_tenant(&db, "resolver-subdomain", None, true).await;

    let response = app
        .oneshot(
            Request::builder()
                .uri("/tenant-probe")
                .header("host", "resolver-subdomain.example.test")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("subdomain resolver request should complete");

    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body should read");

    assert_eq!(status, StatusCode::OK);
    let payload: serde_json::Value = serde_json::from_slice(&body).expect("json payload");
    assert_eq!(payload["slug"], "resolver-subdomain");
}

#[tokio::test]
#[serial]
async fn overlapping_base_domains_do_not_route_a_base_to_another_tenant() {
    let mut settings = RustokSettings::default();
    settings.tenant.resolution = TenantResolutionMode::Subdomain;
    // Typed settings bypass the deserializer's length-based sorting.
    settings.tenant.base_domains = vec![
        "example.test".to_string(),
        "division.example.test".to_string(),
    ];
    let (db, _runtime_ctx, app) = setup_tenant_router(settings).await;
    insert_tenant(&db, "division", None, true).await;
    insert_tenant(&db, "resolver-subdomain", None, true).await;

    // The more specific configured base is reserved, even when its label
    // names a real, enabled tenant under the broader base.
    assert_eq!(
        request_host_tenant_slug(&app, "division.example.test").await,
        (StatusCode::BAD_REQUEST, None)
    );
    assert_eq!(
        request_host_tenant_slug(&app, "resolver-subdomain.division.example.test").await,
        (StatusCode::OK, Some("resolver-subdomain".to_string()))
    );
    assert_eq!(
        request_host_tenant_slug(&app, "resolver-subdomain.example.test").await,
        (StatusCode::OK, Some("resolver-subdomain".to_string()))
    );
    assert_eq!(
        request_host_tenant_slug(&app, "a.b.division.example.test").await,
        (StatusCode::BAD_REQUEST, None)
    );
}

#[tokio::test]
#[serial]
async fn conflicting_id_and_slug_headers_are_rejected() {
    let mut settings = RustokSettings::default();
    settings.tenant.resolution = TenantResolutionMode::Header;

    let (db, _runtime_ctx, app) = setup_tenant_router(settings).await;
    let tenant = insert_tenant(&db, "canonical-slug", None, true).await;

    let response = app
        .oneshot(
            Request::builder()
                .uri("/tenant-probe")
                .header("X-Tenant-ID", tenant.id.to_string())
                .header("X-Tenant-Slug", "different-slug")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("conflicting tenant request should complete");

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
#[serial]
async fn resolver_returns_not_found_for_unknown_tenant() {
    let mut settings = RustokSettings::default();
    settings.tenant.resolution = TenantResolutionMode::Header;

    let (_db, _runtime_ctx, app) = setup_tenant_router(settings).await;

    let response = app
        .oneshot(
            Request::builder()
                .uri("/tenant-probe")
                .header("X-Tenant-ID", "missing-tenant")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("missing tenant request should complete");

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
#[serial]
async fn resolver_returns_forbidden_for_inactive_tenant() {
    let mut settings = RustokSettings::default();
    settings.tenant.resolution = TenantResolutionMode::Header;

    let (db, _runtime_ctx, app) = setup_tenant_router(settings).await;
    insert_tenant(&db, "resolver-disabled", None, false).await;

    let response = app
        .oneshot(
            Request::builder()
                .uri("/tenant-probe")
                .header("X-Tenant-ID", "resolver-disabled")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("disabled tenant request should complete");

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
#[serial]
async fn slug_cache_invalidation_refreshes_deactivated_tenant_state() {
    let mut settings = RustokSettings::default();
    settings.tenant.resolution = TenantResolutionMode::Header;

    let (db, runtime_ctx, app) = setup_tenant_router(settings).await;
    let tenant_model = insert_tenant(&db, "resolver-deactivate-cache", None, true).await;

    let (status, slug) = request_tenant_slug(&app, "resolver-deactivate-cache").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(slug.as_deref(), Some("resolver-deactivate-cache"));

    let mut active: rustok_tenant::entities::tenant::ActiveModel = tenant_model.into();
    active.is_active = Set(false);
    active.updated_at = Set(chrono::Utc::now().into());
    active
        .update(&db)
        .await
        .expect("tenant deactivation should persist");

    let (stale_status, stale_slug) = request_tenant_slug(&app, "resolver-deactivate-cache").await;
    assert_eq!(stale_status, StatusCode::OK);
    assert_eq!(stale_slug.as_deref(), Some("resolver-deactivate-cache"));

    tenant::invalidate_tenant_cache_by_slug(&runtime_ctx, "resolver-deactivate-cache")
        .await
        .expect("tenant cache invalidation must succeed");

    let (refreshed_status, refreshed_slug) =
        request_tenant_slug(&app, "resolver-deactivate-cache").await;
    assert_eq!(refreshed_status, StatusCode::FORBIDDEN);
    assert_eq!(refreshed_slug, None);
}

#[tokio::test]
#[serial]
async fn slug_negative_cache_invalidation_allows_created_tenant_to_resolve() {
    let mut settings = RustokSettings::default();
    settings.tenant.resolution = TenantResolutionMode::Header;

    let (db, runtime_ctx, app) = setup_tenant_router(settings).await;

    let (missing_status, _) = request_tenant_slug(&app, "resolver-created-after-miss").await;
    assert_eq!(missing_status, StatusCode::NOT_FOUND);

    insert_tenant(&db, "resolver-created-after-miss", None, true).await;

    let (cached_miss_status, cached_miss_slug) =
        request_tenant_slug(&app, "resolver-created-after-miss").await;
    assert_eq!(cached_miss_status, StatusCode::NOT_FOUND);
    assert_eq!(cached_miss_slug, None);

    tenant::invalidate_tenant_cache_by_slug(&runtime_ctx, "resolver-created-after-miss")
        .await
        .expect("tenant cache invalidation must succeed");

    let (refreshed_status, refreshed_slug) =
        request_tenant_slug(&app, "resolver-created-after-miss").await;
    assert_eq!(refreshed_status, StatusCode::OK);
    assert_eq!(
        refreshed_slug.as_deref(),
        Some("resolver-created-after-miss")
    );
}

#[tokio::test]
#[serial]
async fn tenant_resolver_bypasses_both_cache_polarities_when_listener_stops() {
    let mut settings = RustokSettings::default();
    settings.tenant.resolution = TenantResolutionMode::Host;

    let (db, runtime_ctx, app) = setup_tenant_router(settings).await;
    let old_host = "tenant-outage-old.example.test";
    let new_host = "tenant-outage-new.example.test";
    let tenant = insert_tenant(&db, "resolver-listener-outage", Some(old_host), true).await;

    assert_eq!(
        request_host_tenant_slug(&app, old_host).await.0,
        StatusCode::OK
    );
    assert_eq!(
        request_host_tenant_slug(&app, new_host).await.0,
        StatusCode::NOT_FOUND
    );

    assert_eq!(
        request_host_tenant_slug(&app, old_host).await.0,
        StatusCode::OK
    );
    assert_eq!(
        request_host_tenant_slug(&app, new_host).await.0,
        StatusCode::NOT_FOUND
    );
    let primed = tenant::tenant_cache_stats(&runtime_ctx).await;
    assert!(primed.hits > 0, "old host was read from the positive cache");
    assert!(
        primed.negative_hits > 0,
        "new host was read from the negative cache"
    );

    // Drain the actual invalidation worker without rotating the namespace.
    // This fixture mounts only the tenant middleware, not the HTTP shutdown guard.
    shutdown_runtime_workers(&runtime_ctx)
        .await
        .expect("stop tenant invalidation through the runtime lifecycle");

    let mut change: rustok_tenant::entities::tenant::ActiveModel = tenant.into();
    change.domain = Set(Some(new_host.to_string()));
    let updated = change.update(&db).await.expect("change tenant domain");

    assert_eq!(
        request_host_tenant_slug(&app, old_host).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request_host_tenant_slug(&app, new_host).await.0,
        StatusCode::OK
    );

    let mut deactivate: rustok_tenant::entities::tenant::ActiveModel = updated.into();
    deactivate.is_active = Set(false);
    deactivate.update(&db).await.expect("deactivate tenant");

    assert_eq!(
        request_host_tenant_slug(&app, new_host).await.0,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
#[serial]
async fn host_cache_invalidation_refreshes_domain_change() {
    let mut settings = RustokSettings::default();
    settings.tenant.resolution = TenantResolutionMode::Host;

    let (db, runtime_ctx, app) = setup_tenant_router(settings).await;
    let tenant_model = insert_tenant(
        &db,
        "resolver-domain-change",
        Some("old-domain.example.test"),
        true,
    )
    .await;

    let (old_status, old_slug) = request_host_tenant_slug(&app, "old-domain.example.test").await;
    assert_eq!(old_status, StatusCode::OK);
    assert_eq!(old_slug.as_deref(), Some("resolver-domain-change"));

    let mut active: rustok_tenant::entities::tenant::ActiveModel = tenant_model.into();
    active.domain = Set(Some("new-domain.example.test".to_string()));
    active.updated_at = Set(chrono::Utc::now().into());
    active
        .update(&db)
        .await
        .expect("tenant domain change should persist");

    let (stale_old_status, stale_old_slug) =
        request_host_tenant_slug(&app, "old-domain.example.test").await;
    assert_eq!(stale_old_status, StatusCode::OK);
    assert_eq!(stale_old_slug.as_deref(), Some("resolver-domain-change"));

    tenant::invalidate_tenant_cache_by_host(&runtime_ctx, "old-domain.example.test")
        .await
        .expect("old-host cache invalidation must succeed");
    tenant::invalidate_tenant_cache_by_host(&runtime_ctx, "new-domain.example.test")
        .await
        .expect("new-host cache invalidation must succeed");

    let (old_refreshed_status, old_refreshed_slug) =
        request_host_tenant_slug(&app, "old-domain.example.test").await;
    assert_eq!(old_refreshed_status, StatusCode::NOT_FOUND);
    assert_eq!(old_refreshed_slug, None);

    let (new_refreshed_status, new_refreshed_slug) =
        request_host_tenant_slug(&app, "new-domain.example.test").await;
    assert_eq!(new_refreshed_status, StatusCode::OK);
    assert_eq!(
        new_refreshed_slug.as_deref(),
        Some("resolver-domain-change")
    );
}

#[tokio::test]
#[serial]
async fn uuid_cache_invalidation_refreshes_updated_tenant_state() {
    let mut settings = RustokSettings::default();
    settings.tenant.resolution = TenantResolutionMode::Header;

    let (db, runtime_ctx, app) = setup_tenant_router(settings).await;
    let tenant_model = insert_tenant(&db, "resolver-uuid-cache", None, true).await;
    let tenant_id = tenant_model.id;

    let (status, slug) = request_tenant_slug(&app, &tenant_id.to_string()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(slug.as_deref(), Some("resolver-uuid-cache"));

    let mut active: rustok_tenant::entities::tenant::ActiveModel = tenant_model.into();
    active.is_active = Set(false);
    active.updated_at = Set(chrono::Utc::now().into());
    active
        .update(&db)
        .await
        .expect("tenant update should persist");

    tenant::invalidate_tenant_cache_by_uuid(&runtime_ctx, tenant_id)
        .await
        .expect("tenant cache invalidation must succeed");

    let (refreshed_status, refreshed_slug) =
        request_tenant_slug(&app, &tenant_id.to_string()).await;
    assert_eq!(refreshed_status, StatusCode::FORBIDDEN);
    assert_eq!(refreshed_slug, None);
}
