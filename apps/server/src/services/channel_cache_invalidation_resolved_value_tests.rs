use std::time::Duration;

use axum::{
    Json, Router,
    body::{Body, to_bytes},
    http::Request,
    middleware as axum_middleware,
    routing::get,
};
use rustok_cache::{CacheInvalidationMessage, VersionedCacheInvalidation};
use rustok_channel::{ChannelService, CreateChannelInput, entities::channel};
use rustok_migrations::SqliteTestMigrator as Migrator;
use sea_orm::{ActiveModelTrait, ConnectionTrait, EntityTrait, Set};
use tower::ServiceExt;
use uuid::Uuid;

use super::cache_runtime::ensure_cache_service;
use super::channel_cache_invalidation::{
    CHANNEL_RESOLUTION_INVALIDATION_CHANNEL, ChannelCacheInvalidationListenerHandle,
    start_channel_cache_invalidation_listener,
};
use super::server_runtime_context::ServerRuntimeContext;
use crate::common::settings::RustokSettings;
use crate::context::{OptionalChannel, TenantContext, TenantContextExtension};
use crate::middleware::channel as channel_middleware;
use crate::models::tenants;

const CHANNEL_RESOLUTION_INVALIDATION_KEY: &str = "*";

async fn channel_probe(OptionalChannel(channel): OptionalChannel) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "name": channel.map(|channel| channel.name),
    }))
}

async fn insert_tenant(db: &sea_orm::DatabaseConnection) -> tenants::Model {
    let now = chrono::Utc::now();
    tenants::ActiveModel {
        id: Set(Uuid::new_v4()),
        name: Set("Channel lag tenant".to_string()),
        slug: Set(format!("channel-lag-{}", Uuid::new_v4())),
        domain: Set(None),
        settings: Set(serde_json::json!({})),
        default_locale: Set("en".to_string()),
        is_active: Set(true),
        created_at: Set(now.into()),
        updated_at: Set(now.into()),
    }
    .insert(db)
    .await
    .expect("tenant should insert")
}

fn tenant_context(tenant: &tenants::Model) -> TenantContext {
    TenantContext {
        id: tenant.id,
        name: tenant.name.clone(),
        slug: tenant.slug.clone(),
        domain: tenant.domain.clone(),
        settings: tenant.settings.clone(),
        default_locale: tenant.default_locale.clone(),
        is_active: tenant.is_active,
    }
}

fn channel_router(ctx: ServerRuntimeContext) -> Router {
    Router::new()
        .route("/channel-probe", get(channel_probe))
        .route_layer(axum_middleware::from_fn_with_state(
            ctx.clone(),
            channel_middleware::resolve,
        ))
        .with_state(ctx)
}

async fn request_channel_name(app: &Router, tenant: &TenantContext) -> Option<String> {
    let mut request = Request::builder()
        .uri("/channel-probe")
        .body(Body::empty())
        .expect("channel probe request");
    request
        .extensions_mut()
        .insert(TenantContextExtension(tenant.clone()));

    let response = app
        .clone()
        .oneshot(request)
        .await
        .expect("channel probe should complete");
    assert!(response.status().is_success());
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("channel probe body");
    let payload: serde_json::Value = serde_json::from_slice(&body).expect("channel probe JSON");
    payload["name"].as_str().map(ToString::to_string)
}

async fn rename_channel(db: &sea_orm::DatabaseConnection, channel_id: Uuid, name: &str) {
    let model = channel::Entity::find_by_id(channel_id)
        .one(db)
        .await
        .expect("channel lookup should succeed")
        .expect("channel should exist");
    rustok_channel::ChannelService::new(db.clone())
        .update_channel(
            model.tenant_id,
            channel_id,
            rustok_channel::UpdateChannelInput {
                name: Some(name.to_string()),
                settings: None,
            },
        )
        .await
        .expect("channel update should commit");
}

fn invalidation_message(generation: u64) -> CacheInvalidationMessage {
    VersionedCacheInvalidation::new(
        CHANNEL_RESOLUTION_INVALIDATION_CHANNEL,
        CHANNEL_RESOLUTION_INVALIDATION_KEY,
        generation,
        generation,
    )
    .expect("versioned invalidation should be valid")
    .to_message()
    .expect("invalidation message should encode")
}

async fn wait_for_readiness(handle: &ChannelCacheInvalidationListenerHandle, expected: bool) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while handle.is_ready() != expected {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("channel invalidation readiness did not become {expected}"));
}

async fn wait_for_channel_name(app: &Router, tenant: &TenantContext, expected: &str) {
    tokio::time::timeout(Duration::from_secs(7), async {
        loop {
            if request_channel_name(app, tenant).await.as_deref() == Some(expected) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("channel value did not converge to {expected}"));
}

async fn restore_generation_state(db: &sea_orm::DatabaseConnection, generation: u64) {
    db.execute_unprepared(
        "CREATE TABLE channel_resolution_invalidation_state (scope TEXT PRIMARY KEY, generation BIGINT NOT NULL)",
    )
    .await
    .expect("generation state table should be restored");
    db.execute_unprepared(&format!(
        "INSERT INTO channel_resolution_invalidation_state (scope, generation) VALUES ('resolution', {generation})"
    ))
    .await
    .expect("generation state row should be restored");
}

#[tokio::test]
async fn local_listener_lag_recovers_readiness_and_remote_resolved_value() {
    let db = rustok_test_utils::db::setup_test_db_with_migrations::<Migrator>().await;
    let tenant = insert_tenant(&db).await;
    let tenant_context = tenant_context(&tenant);
    let channel = ChannelService::new(db.clone())
        .create_channel(CreateChannelInput {
            tenant_id: tenant.id,
            slug: "default".to_string(),
            name: "Before listener lag".to_string(),
            settings: None,
        })
        .await
        .expect("default channel should insert");

    let ctx = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
    let cache = ensure_cache_service(&ctx);
    assert!(!cache.redis_configuration_present());
    start_channel_cache_invalidation_listener(&ctx, cache.clone())
        .await
        .expect("channel invalidation listener should start");
    let handle = ctx
        .shared_get::<ChannelCacheInvalidationListenerHandle>()
        .expect("channel invalidation listener handle");
    assert!(handle.is_ready());

    let app = channel_router(ctx);
    assert_eq!(
        request_channel_name(&app, &tenant_context).await.as_deref(),
        Some("Before listener lag")
    );

    rename_channel(&db, channel.id, "After listener lag").await;
    let generation = rustok_channel::read_resolution_invalidation_generation(&db)
        .await
        .expect("committed generation should be readable");
    db.execute_unprepared("DROP TABLE channel_resolution_invalidation_state")
        .await
        .expect("generation state should be removable for the lag fixture");

    let mut probe = cache
        .invalidations()
        .subscribe_local_channel(CHANNEL_RESOLUTION_INVALIDATION_CHANNEL);

    // The local bus holds 256 messages. With no Redis configured, publication
    // has no suspension point after broadcast::send, so this burst overflows
    // both the serving listener and the probe before either can drain.
    for _ in 0..300 {
        let outcome = cache
            .publish_invalidation(invalidation_message(generation))
            .await
            .expect("publish invalidation failed");
        assert_eq!(outcome.local_subscribers, 2);
        assert!(!outcome.redis_published);
    }

    match probe.recv().await {
        Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
            assert!(skipped >= 44);
        }
        other => panic!("expected deterministic local invalidation lag, got {other:?}"),
    }
    drop(probe);

    wait_for_readiness(&handle, false).await;
    assert_eq!(
        request_channel_name(&app, &tenant_context).await.as_deref(),
        Some("After listener lag")
    );

    // No replacement fast-path publication is sent. Restoring the durable
    // source must let reconciliation rotate the namespace, recover readiness
    // and replace the actual value returned by the serving middleware.
    restore_generation_state(&db, generation).await;
    wait_for_readiness(&handle, true).await;
    wait_for_channel_name(&app, &tenant_context, "After listener lag").await;
}

#[tokio::test]
async fn recovery_at_same_generation_does_not_readmit_old_cached_channel() {
    let db = rustok_test_utils::db::setup_test_db_with_migrations::<Migrator>().await;
    let tenant = insert_tenant(&db).await;
    let tenant_context = tenant_context(&tenant);
    let channel = ChannelService::new(db.clone())
        .create_channel(CreateChannelInput {
            tenant_id: tenant.id,
            slug: "default".into(),
            name: "Old cached name".into(),
            settings: None,
        })
        .await
        .expect("default channel should insert");
    let known = rustok_channel::read_resolution_invalidation_generation(&db)
        .await
        .unwrap();
    let ctx = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
    let cache = ensure_cache_service(&ctx);
    start_channel_cache_invalidation_listener(&ctx, cache.clone())
        .await
        .unwrap();
    let handle = ctx
        .shared_get::<ChannelCacheInvalidationListenerHandle>()
        .unwrap();
    let app = channel_router(ctx);
    assert_eq!(
        request_channel_name(&app, &tenant_context).await.as_deref(),
        Some("Old cached name")
    );

    rename_channel(&db, channel.id, "Current owner name").await;
    let newer = rustok_channel::read_resolution_invalidation_generation(&db)
        .await
        .unwrap();
    assert!(newer > known);
    // Model a restored owner snapshot that returns the generation number the
    // worker last applied. The newer notification nevertheless made those
    // cached values uncertain, so recovery cannot trust namespace equality.
    db.execute_unprepared(&format!(
        "UPDATE channel_resolution_invalidation_state SET generation = {known} WHERE scope = 'resolution'"
    )).await.unwrap();
    cache
        .publish_invalidation(invalidation_message(newer))
        .await
        .unwrap();
    wait_for_readiness(&handle, false).await;
    assert_eq!(
        request_channel_name(&app, &tenant_context).await.as_deref(),
        Some("Current owner name")
    );

    cache
        .publish_invalidation(invalidation_message(known))
        .await
        .unwrap();
    wait_for_readiness(&handle, true).await;
    assert_eq!(
        request_channel_name(&app, &tenant_context).await.as_deref(),
        Some("Current owner name")
    );
}

// The native selected locale port intentionally reads the admitted Channel
// context. A cross-runtime invalidation must therefore rotate the actual
// host-resolution cache, not merely report that the durable generation moved.
#[tokio::test]
#[ignore = "requires isolated Redis via RUSTOK_CACHE_REAL_REDIS_URL"]
async fn redis_channel_locale_cas_refreshes_two_warm_hosts_and_recovers_missed_publication() {
    use axum::Extension;
    use rustok_api::{
        ChannelResolutionSource, PortActor, PortContext, RuntimeLocale, SiteLocaleAdmission,
        request::ResolvedRequestLocale,
    };
    use rustok_channel::CreateChannelTargetInput;
    use rustok_channel_ports::{
        CHANNEL_LOCALE_POLICY_WRITE_CLAIM, ChannelLocalePolicy, ChannelLocaleProjection,
        ReplaceChannelLocalePolicy, SharedChannelLocalePolicyPort,
    };
    use rustok_tenant_ports::TenantLocalePolicyPort;
    use std::sync::Arc;
    use tokio::time::Instant;

    use super::channel_cache_invalidation::take_listener_tasks_for_shutdown;
    use crate::middleware::{channel::channel_cache_invalidator, locale};

    async fn probe(
        Extension(channel): Extension<crate::context::ChannelContextExtension>,
        Extension(resolved): Extension<ResolvedRequestLocale>,
        Extension(admission): Extension<SiteLocaleAdmission>,
        Extension(proof): Extension<ChannelLocaleProjection>,
    ) -> Json<(String, String, Vec<String>, ChannelLocaleProjection)> {
        let scope = admission.channel_scope().expect("Channel-bound admission");
        assert_eq!(scope.tenant_id, channel.0.tenant_id);
        assert_eq!(scope.channel_id, channel.0.id);
        assert_eq!(scope.slug, channel.0.slug);
        assert_eq!(scope.revision, proof.configuration.revision);
        assert_eq!(channel.0.resolution_source, ChannelResolutionSource::Host);
        Json((
            channel.0.target_value.expect("exact host binding"),
            resolved.effective_locale.clone(),
            admission.exact_candidates(&resolved.effective_locale),
            proof,
        ))
    }

    type Snapshot = (String, String, Vec<String>, ChannelLocaleProjection);

    async fn read(app: &Router, tenant: &TenantContext, host: &str) -> Snapshot {
        let mut request = Request::builder()
            .uri("/locale-probe")
            .header("host", host)
            .header("accept-language", "fr-FR")
            .body(Body::empty())
            .unwrap();
        request
            .extensions_mut()
            .insert(TenantContextExtension(tenant.clone()));
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        let language = response.headers()["content-language"]
            .to_str()
            .unwrap()
            .to_owned();
        let snapshot: Snapshot =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
        assert_eq!(snapshot.0, host);
        assert_eq!(snapshot.1, language);
        assert_eq!(snapshot.2, vec![language]);
        snapshot
    }

    fn expect(host: &str, language: &str, proof: &ChannelLocaleProjection) -> Snapshot {
        (
            host.to_owned(),
            language.to_owned(),
            vec![language.to_owned()],
            proof.clone(),
        )
    }

    fn router(ctx: &ServerRuntimeContext) -> Router {
        Router::new()
            .route("/locale-probe", get(probe))
            .layer(axum_middleware::from_fn_with_state(
                ctx.clone(),
                locale::resolve_locale,
            ))
            .layer(axum_middleware::from_fn_with_state(
                ctx.clone(),
                channel_middleware::resolve,
            ))
            .layer(axum_middleware::from_fn(locale::prepare_locale))
    }

    const FR: &str = "fr.example.test";
    const SR: &str = "sr.example.test";
    let url = std::env::var("RUSTOK_CACHE_REAL_REDIS_URL")
        .expect("RUSTOK_CACHE_REAL_REDIS_URL must point to isolated Redis");
    let db = rustok_test_utils::db::setup_test_db_with_migrations::<Migrator>().await;
    let row = insert_tenant(&db).await;
    let tenant = tenant_context(&row);
    let owner = ChannelService::new(db.clone());
    let port =
        rustok_channel::locale_policy::in_process_channel_locale_policy_port(db.clone(), None);
    let context = || {
        PortContext::new(
            tenant.id.to_string(),
            PortActor::user(Uuid::new_v4().to_string()),
            "en",
            "replica-locale-fixture",
        )
        .with_claim(CHANNEL_LOCALE_POLICY_WRITE_CLAIM)
        .with_deadline(Duration::from_secs(3))
    };
    let policy = |language| ChannelLocalePolicy::single(RuntimeLocale::new(language).unwrap());
    let mut initial = Vec::new();
    for (slug, host, language) in [("web-fr", FR, "fr-FR"), ("web-sr", SR, "sr-Latn-RS")] {
        let channel = owner
            .create_channel(CreateChannelInput {
                tenant_id: tenant.id,
                slug: slug.into(),
                name: slug.into(),
                settings: None,
            })
            .await
            .unwrap();
        owner
            .add_target(
                channel.id,
                CreateChannelTargetInput {
                    target_type: "web_domain".into(),
                    value: host.into(),
                    is_primary: true,
                    settings: None,
                },
            )
            .await
            .unwrap();
        initial.push(
            port.replace_publication_locale_policy(
                context(),
                channel.id,
                ReplaceChannelLocalePolicy {
                    expected_revision: 0,
                    policy: policy(language),
                },
            )
            .await
            .unwrap(),
        );
    }

    let make_replica = || {
        let mut settings = RustokSettings::default();
        settings.cache.mode = rustok_cache::CacheDeploymentMode::Redis;
        settings.cache.redis_url = Some(url.clone());
        let ctx = ServerRuntimeContext::new(db.clone(), settings);
        ctx.shared_insert::<Option<Arc<dyn TenantLocalePolicyPort>>>(None);
        ctx.shared_insert::<Option<SharedChannelLocalePolicyPort>>(Some(
            rustok_channel::locale_policy::in_process_channel_locale_policy_port(db.clone(), None),
        ));
        ctx
    };
    let a = make_replica();
    let b = make_replica();
    let cache_a = ensure_cache_service(&a);
    let cache_b = ensure_cache_service(&b);
    assert!(cache_a.redis_client_initialized());
    assert!(cache_b.redis_client_initialized());
    assert!(
        !cache_a
            .invalidations()
            .subscribe_local()
            .same_channel(&cache_b.invalidations().subscribe_local()),
        "replicas must not share an in-process bus"
    );
    let app_a = router(&a);
    let app_b = router(&b);
    start_channel_cache_invalidation_listener(&a, cache_a)
        .await
        .unwrap();
    // Anchor the listener clock before startup; only observations within four
    // seconds can prove Redis delivery before B's first five-second DB poll.
    let started = Instant::now();
    start_channel_cache_invalidation_listener(&b, cache_b)
        .await
        .unwrap();
    let handle_b = b
        .shared_get::<ChannelCacheInvalidationListenerHandle>()
        .unwrap();

    let client = redis::Client::open(url.as_str()).unwrap();
    let mut connection = client.get_multiplexed_async_connection().await.unwrap();
    tokio::time::timeout_at(started + Duration::from_secs(3), async {
        loop {
            let counts = redis::cmd("PUBSUB")
                .arg("NUMSUB")
                .arg(CHANNEL_RESOLUTION_INVALIDATION_CHANNEL)
                .query_async::<Vec<(String, usize)>>(&mut connection)
                .await
                .unwrap();
            if counts == vec![(CHANNEL_RESOLUTION_INVALIDATION_CHANNEL.to_owned(), 2)]
                && handle_b.is_ready()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("both independent Redis subscribers must be ready before warming caches");
    let old_fr = expect(FR, "fr-FR", &initial[0]);
    let old_sr = expect(SR, "sr-Latn-RS", &initial[1]);
    for app in [&app_a, &app_b] {
        for _ in 0..2 {
            assert_eq!(read(app, &tenant, FR).await, old_fr);
            assert_eq!(read(app, &tenant, SR).await, old_sr);
        }
    }
    let invalidator_b = channel_cache_invalidator(&b);
    let old_version = invalidator_b.tenant_version(tenant.id).unwrap();
    let old_generation = rustok_channel::read_resolution_invalidation_generation(&db)
        .await
        .unwrap();
    let replacement = ReplaceChannelLocalePolicy {
        expected_revision: initial[0].configuration.revision,
        policy: policy("ja"),
    };
    let changed = port
        .replace_publication_locale_policy(context(), initial[0].channel_id, replacement.clone())
        .await
        .unwrap();
    changed
        .verify_replacement(tenant.id, initial[0].channel_id, &replacement)
        .unwrap();
    assert!(
        rustok_channel::read_resolution_invalidation_generation(&db)
            .await
            .unwrap()
            > old_generation
    );

    // The owner CAS alone does not publish: both warm remote keys still hold
    // the old proof. This witnesses a genuine cache hit before notification.
    assert_eq!(read(&app_b, &tenant, FR).await, old_fr);
    assert_eq!(invalidator_b.tenant_version(tenant.id), Some(old_version));
    // This is the same production local-fence + durable publication used by
    // the successful REST and native server-function Channel write paths.
    channel_middleware::invalidate_tenant_channel_cache(&a, tenant.id).await;
    let japanese = expect(FR, "ja", &changed);
    assert_eq!(read(&app_a, &tenant, FR).await, japanese);
    assert_eq!(read(&app_a, &tenant, SR).await, old_sr);
    let deadline = started + Duration::from_secs(4);
    let mut observed = read(&app_b, &tenant, FR).await;
    while Instant::now() < deadline
        && (observed != japanese
            || !handle_b.is_ready()
            || invalidator_b.tenant_version(tenant.id) == Some(old_version))
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
        observed = read(&app_b, &tenant, FR).await;
    }
    assert_eq!(
        observed, japanese,
        "Redis publication left stale remote Channel locale"
    );
    assert!(
        Instant::now() < deadline,
        "Redis evidence must precede the first periodic poll"
    );
    assert!(handle_b.is_ready());
    assert_ne!(invalidator_b.tenant_version(tenant.id), Some(old_version));
    assert_eq!(read(&app_b, &tenant, SR).await, old_sr);

    // Commit another real owner CAS WITHOUT either local invalidation or Redis
    // publication. Both listeners must eventually recover from durable state.
    let missed = ReplaceChannelLocalePolicy {
        expected_revision: changed.configuration.revision,
        policy: policy("de-DE"),
    };
    let final_policy = port
        .replace_publication_locale_policy(context(), changed.channel_id, missed.clone())
        .await
        .unwrap();
    final_policy
        .verify_replacement(tenant.id, changed.channel_id, &missed)
        .unwrap();
    let german = expect(FR, "de-DE", &final_policy);
    assert_eq!(read(&app_b, &tenant, FR).await, japanese);
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if read(&app_a, &tenant, FR).await == german
                && read(&app_b, &tenant, FR).await == german
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("durable polling failed to recover the missed Channel locale publication");
    for (ctx, app) in [(&a, &app_a), (&b, &app_b)] {
        assert_eq!(read(app, &tenant, FR).await, german);
        assert_eq!(read(app, &tenant, SR).await, old_sr);
        assert_eq!(locale::tenant_locale_cache_stats(ctx).await.db_queries, 0);
        crate::services::stop_handle::StopHandle::ensure(ctx)
            .stop()
            .await;
        for task in take_listener_tasks_for_shutdown(ctx).await {
            task.abort();
            let result = task.await;
            assert!(result.is_ok() || result.is_err_and(|error| error.is_cancelled()));
        }
    }
}
