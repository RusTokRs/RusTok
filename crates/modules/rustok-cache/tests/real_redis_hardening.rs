use std::net::TcpListener;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustok_cache::{
    CacheBackendOptions, CacheDeploymentMode, CacheGenerationSource, CacheLeaseOptions,
    CacheLeaseOutcome, CacheService, DurableCacheInvalidationRecord, VersionedCacheInvalidation,
};
use rustok_core::CircuitBreakerConfig;
use tokio::process::{Child, Command};

#[tokio::test]
#[ignore = "requires an isolated Redis instance via RUSTOK_CACHE_REAL_REDIS_URL"]
async fn candidate_probes_registered_prefixes_without_repairing_generations() {
    let url = real_redis_url();
    let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
    let unique = format!("candidate-unique-{}", uuid::Uuid::new_v4());
    let canonical = format!("candidate-canonical-{}", uuid::Uuid::new_v4());
    let alias = format!("candidate-alias-{}", uuid::Uuid::new_v4());
    rustok_cache::bind_cache_backend_generation_aliases(&canonical, &[&alias]).unwrap();
    let ttl = Duration::from_secs(30);
    let first = service.backend(&unique, ttl, 8).await;
    let _weighted = service.backend_weighted(&unique, ttl, 4096).await;
    let _alias = service.backend(&alias, ttl, 8).await;
    first.set("live".into(), vec![1]).await.unwrap();
    let before = first.write_epoch();
    let candidate = service
        .prepare_value_backend_target(CacheDeploymentMode::Redis, Some(&url))
        .await
        .unwrap();
    let report = candidate.redis_validation().unwrap();
    assert_eq!(report.registered_value_prefixes, 2);
    assert_eq!(report.generation_reads, 1);
    assert_eq!(report.missing_generation_keys, 1);
    assert_eq!(report.owner_recovery_required_prefixes, 1);
    assert!(report.pubsub_roundtrip_verified);
    assert_eq!(report.subscribed_application_channels, 0);
    assert_eq!(first.write_epoch(), before);
    assert_eq!(first.get("live").await.unwrap(), Some(vec![1]));

    // A missing counter below a trusted local floor must not be repaired
    // by an unpublished candidate, even when Redis is reachable.
    rustok_cache::observe_cache_backend_generation(&unique, 5).unwrap();
    assert!(
        service
            .prepare_value_backend_target(CacheDeploymentMode::Redis, Some(&url))
            .await
            .is_err()
    );
    let remote = CacheService::from_mode(CacheDeploymentMode::Redis, Some(&url));
    assert_eq!(
        remote
            .namespace_generations()
            .read(&unique)
            .await
            .unwrap()
            .value(),
        0
    );
    assert_eq!(first.write_epoch().unwrap().generation, 5);
}

#[tokio::test]
#[ignore = "requires an isolated Redis 7 instance with ACL administration via RUSTOK_CACHE_REAL_REDIS_URL"]
async fn candidate_cannot_pass_with_only_generic_probe_acl() {
    let url = real_redis_url();
    let client = redis::Client::open(url.as_str()).unwrap();
    let mut conn = client.get_multiplexed_async_connection().await.unwrap();
    let username = format!("candidate-{}", uuid::Uuid::new_v4().simple());
    let password = uuid::Uuid::new_v4().simple().to_string();
    redis::cmd("ACL")
        .arg("SETUSER")
        .arg(&username)
        .arg("on")
        .arg(format!(">{password}"))
        .arg("~rustok-cache:activation-probe:*")
        .arg("resetchannels")
        .arg("&rustok-cache:activation-probe:*")
        .arg("+@all")
        .query_async::<()>(&mut conn)
        .await
        .unwrap();
    let mut restricted = url::Url::parse(&url).unwrap();
    restricted.set_username(&username).unwrap();
    restricted.set_password(Some(&password)).unwrap();
    let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
    let generic = service
        .prepare_value_backend_target(CacheDeploymentMode::Redis, Some(restricted.as_str()))
        .await;
    let prefix = format!("candidate-denied-{}", uuid::Uuid::new_v4());
    let _handle = service.backend(&prefix, Duration::from_secs(30), 8).await;
    let scoped = service
        .prepare_value_backend_target(CacheDeploymentMode::Redis, Some(restricted.as_str()))
        .await;
    redis::cmd("ACL")
        .arg("DELUSER")
        .arg(&username)
        .query_async::<i64>(&mut conn)
        .await
        .unwrap();
    assert!(generic.is_ok());
    let Err(error) = scoped else {
        panic!("generic ACL incorrectly validated application namespace")
    };
    assert!(!error.to_string().contains(&password));
}

#[tokio::test]
#[ignore = "requires an isolated Redis 7 instance with ACL administration via RUSTOK_CACHE_REAL_REDIS_URL"]
async fn candidate_transport_checks_declared_channels_without_live_publication() {
    use futures_util::StreamExt;

    const CHANNEL: &str = "candidate.test.application.invalidation";
    let url = real_redis_url();
    let client = redis::Client::open(url.as_str()).unwrap();
    let mut conn = client.get_multiplexed_async_connection().await.unwrap();
    let username = format!("candidate-transport-{}", uuid::Uuid::new_v4().simple());
    let password = uuid::Uuid::new_v4().simple().to_string();
    redis::cmd("ACL")
        .arg("SETUSER")
        .arg(&username)
        .arg("on")
        .arg(format!(">{password}"))
        .arg("~rustok-cache:activation-probe:*")
        .arg("resetchannels")
        .arg("&rustok-cache:activation-probe:*")
        .arg("+@all")
        .query_async::<()>(&mut conn)
        .await
        .unwrap();
    let mut restricted = url::Url::parse(&url).unwrap();
    restricted.set_username(&username).unwrap();
    restricted.set_password(Some(&password)).unwrap();

    let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
    let bus = service.invalidations();
    bus.declare_candidate_channel(CHANNEL).unwrap();
    service
        .clone()
        .invalidations()
        .declare_candidate_channel(CHANNEL)
        .unwrap();
    let mut local = bus.subscribe_local();
    let stats = bus.stats();
    let mut observer = client.get_async_pubsub().await.unwrap();
    observer.subscribe(CHANNEL).await.unwrap();
    let denied = service
        .prepare_value_backend_target(CacheDeploymentMode::Redis, Some(restricted.as_str()))
        .await;
    redis::cmd("ACL")
        .arg("SETUSER")
        .arg(&username)
        .arg(format!("&{CHANNEL}"))
        .query_async::<()>(&mut conn)
        .await
        .unwrap();
    let accepted = service
        .clone()
        .prepare_value_backend_target(CacheDeploymentMode::Redis, Some(restricted.as_str()))
        .await;
    // A module declared after the previous probe must be covered by a new one.
    let late_channel = format!("{CHANNEL}.late");
    bus.declare_candidate_channel(&late_channel).unwrap();
    let late_denied = service
        .prepare_value_backend_target(CacheDeploymentMode::Redis, Some(restricted.as_str()))
        .await;
    redis::cmd("ACL")
        .arg("SETUSER")
        .arg(&username)
        .arg(format!("&{late_channel}"))
        .query_async::<()>(&mut conn)
        .await
        .unwrap();
    let late_accepted = service
        .prepare_value_backend_target(CacheDeploymentMode::Redis, Some(restricted.as_str()))
        .await;
    redis::cmd("ACL")
        .arg("DELUSER")
        .arg(&username)
        .query_async::<i64>(&mut conn)
        .await
        .unwrap();

    let Err(error) = denied else {
        panic!("candidate accepted without application subscription ACL")
    };
    assert!(!error.to_string().contains(&password));
    let report = accepted.unwrap().redis_validation().unwrap();
    assert!(report.pubsub_roundtrip_verified);
    assert_eq!(report.subscribed_application_channels, 1);
    assert!(late_denied.is_err());
    assert_eq!(
        late_accepted
            .unwrap()
            .redis_validation()
            .unwrap()
            .subscribed_application_channels,
        2
    );
    assert_eq!(bus.stats(), stats);
    assert!(matches!(
        local.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    let mut messages = observer.on_message();
    assert!(
        tokio::time::timeout(Duration::from_millis(100), messages.next())
            .await
            .is_err()
    );
    assert_eq!(service.deployment_mode(), CacheDeploymentMode::Memory);
}

#[tokio::test]
#[ignore = "requires an isolated Redis instance via RUSTOK_CACHE_REAL_REDIS_URL"]
async fn failed_post_subscribe_recovery_never_delivers_buffered_messages() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let url = real_redis_url();
    let service = CacheService::from_mode(CacheDeploymentMode::Redis, Some(&url));
    let channel = format!("candidate.recovery.{}", uuid::Uuid::new_v4());
    let calls = Arc::new(AtomicUsize::new(0));
    let handler_calls = Arc::clone(&calls);
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let invalidations = service.invalidations();
    let subscribed_channel = channel.clone();
    let task = tokio::spawn(async move {
        invalidations
            .consume_subscription_with_recovery(
                &subscribed_channel,
                move || async move {
                    started_tx.send(()).unwrap();
                    release_rx.await.unwrap();
                    Err("owner recovery rejected".into())
                },
                move |_| {
                    handler_calls.fetch_add(1, Ordering::SeqCst);
                    async {}
                },
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), started_rx)
        .await
        .unwrap()
        .unwrap();
    service
        .publish_invalidation(rustok_cache::CacheInvalidationMessage::new(
            &channel, "buffered",
        ))
        .await
        .unwrap();
    release_tx.send(()).unwrap();
    let result = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
    assert!(result.is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
#[ignore = "requires an isolated Redis 7 instance with ACL administration via RUSTOK_CACHE_REAL_REDIS_URL"]
async fn verified_shared_read_rejects_fallback_after_redis_acl_loss() {
    let url = real_redis_url();
    let client = redis::Client::open(url.as_str()).unwrap();
    let mut conn = client.get_multiplexed_async_connection().await.unwrap();
    let username = format!("verified-generation-{}", uuid::Uuid::new_v4().simple());
    let password = uuid::Uuid::new_v4().simple().to_string();
    redis::cmd("ACL")
        .arg("SETUSER")
        .arg(&username)
        .arg("on")
        .arg(format!(">{password}"))
        .arg("~*")
        .arg("+@all")
        .query_async::<()>(&mut conn)
        .await
        .unwrap();
    let mut restricted = url::Url::parse(&url).unwrap();
    restricted.set_username(&username).unwrap();
    restricted.set_password(Some(&password)).unwrap();
    let service = CacheService::from_mode(CacheDeploymentMode::Redis, Some(restricted.as_str()));
    let store = service.namespace_generations();
    let namespace = format!("verified-generation-{}", uuid::Uuid::new_v4());
    let initial = store.read_verified_shared(&namespace).await.unwrap();
    redis::cmd("ACL")
        .arg("SETUSER")
        .arg(&username)
        .arg("-get")
        .query_async::<()>(&mut conn)
        .await
        .unwrap();
    let fallback = store.read(&namespace).await;
    let rejected = store.read_verified_shared(&namespace).await;
    redis::cmd("ACL")
        .arg("DELUSER")
        .arg(&username)
        .query_async::<i64>(&mut conn)
        .await
        .unwrap();
    assert!(initial.is_shared());
    assert_eq!(
        fallback.unwrap().source(),
        CacheGenerationSource::LocalFallback
    );
    assert!(rejected.is_err());
}

fn real_redis_url() -> String {
    std::env::var("RUSTOK_CACHE_REAL_REDIS_URL")
        .expect("RUSTOK_CACHE_REAL_REDIS_URL must point to an isolated Redis instance")
}

async fn pause_redis_all(url: &str, duration: Duration) {
    let client = redis::Client::open(url).expect("Redis URL should be valid");
    let mut connection = client
        .get_multiplexed_async_connection()
        .await
        .expect("Redis control connection should open");
    let reply = redis::cmd("CLIENT")
        .arg("PAUSE")
        .arg(duration.as_millis().min(u128::from(u64::MAX)) as u64)
        .arg("ALL")
        .query_async::<String>(&mut connection)
        .await
        .expect("Redis CLIENT PAUSE should succeed");
    assert_eq!(reply, "OK");
}

fn reserve_loopback_port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0))
        .expect("loopback port should be reservable")
        .local_addr()
        .expect("reserved loopback address")
        .port()
}

async fn wait_for_redis(url: &str) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(client) = redis::Client::open(url)
                && let Ok(mut connection) = client.get_multiplexed_async_connection().await
            {
                let pong = redis::cmd("PING")
                    .query_async::<String>(&mut connection)
                    .await;
                if pong.as_deref() == Ok("PONG") {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("spawned Redis did not become ready");
}

async fn spawn_redis(binary: &str, port: u16) -> Child {
    let child = Command::new(binary)
        .arg("--bind")
        .arg("127.0.0.1")
        .arg("--port")
        .arg(port.to_string())
        .arg("--save")
        .arg("")
        .arg("--appendonly")
        .arg("no")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("redis-server should start");
    wait_for_redis(&format!("redis://127.0.0.1:{port}/")).await;
    child
}

async fn stop_redis(child: &mut Child) {
    child.kill().await.expect("redis-server should stop");
    child.wait().await.expect("redis-server should be reaped");
}

fn fast_recovery_options() -> CacheBackendOptions {
    CacheBackendOptions {
        redis_circuit_breaker: CircuitBreakerConfig {
            failure_threshold: 1,
            success_threshold: 1,
            timeout: Duration::from_millis(200),
            half_open_max_requests: Some(1),
        },
        ..Default::default()
    }
}

async fn wait_for_backend_health(backend: &dyn rustok_cache_ports::CacheBackend) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if backend.health().await.is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("shared Redis backend did not recover");
}

#[tokio::test]
#[ignore = "requires an isolated Redis instance via RUSTOK_CACHE_REAL_REDIS_URL"]
async fn namespace_generation_is_shared_and_monotonic_across_services() {
    let url = real_redis_url();
    let first_service = CacheService::from_url(Some(&url));
    let second_service = CacheService::from_url(Some(&url));
    let namespace = format!("real-generation-{}", uuid::Uuid::new_v4());

    let first_store = first_service.namespace_generations();
    let second_store = second_service.namespace_generations();

    let initial = first_store.read(&namespace).await.unwrap();
    assert_eq!(initial.value(), 0);
    assert_eq!(initial.source(), CacheGenerationSource::SharedRedis);

    let first = first_store.bump(&namespace).await.unwrap();
    assert_eq!(first.value(), 1);
    assert!(first.is_shared());

    let observed = second_store.read(&namespace).await.unwrap();
    assert_eq!(observed.value(), 1);
    assert_eq!(observed.source(), CacheGenerationSource::SharedRedis);

    let second = second_store.bump(&namespace).await.unwrap();
    assert_eq!(second.value(), 2);
    assert_eq!(first_store.read(&namespace).await.unwrap().value(), 2);
}

#[tokio::test]
#[ignore = "requires an isolated Redis instance via RUSTOK_CACHE_REAL_REDIS_URL"]
async fn durable_invalidation_reaches_a_ready_redis_subscriber() {
    let url = real_redis_url();
    let publisher = CacheService::from_url(Some(&url));
    let subscriber = CacheService::from_url(Some(&url));
    let namespace = format!("real-invalidation-generation-{}", uuid::Uuid::new_v4());
    let channel = format!("real.cache.invalidation.{}", uuid::Uuid::new_v4());

    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let (message_tx, message_rx) = tokio::sync::oneshot::channel();
    let message_tx = Arc::new(Mutex::new(Some(message_tx)));
    let invalidations = subscriber.invalidations();
    let subscribe_channel = channel.clone();
    let task = tokio::spawn(async move {
        invalidations
            .consume_subscription_with_ready(
                &subscribe_channel,
                move || async move {
                    if ready_tx.send(()).is_err() {
                        tracing::debug!(
                            "real redis hardening ready receiver dropped before signal"
                        );
                    }
                },
                move |message| {
                    let message_tx = Arc::clone(&message_tx);
                    async move {
                        if let Some(sender) = message_tx
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .take()
                        {
                            drop(sender.send(message));
                        }
                    }
                },
            )
            .await
    });

    tokio::time::timeout(Duration::from_secs(5), ready_rx)
        .await
        .expect("Redis invalidation subscriber did not become ready")
        .expect("Redis invalidation ready signal was dropped");

    let generation = publisher
        .bump_cache_backend_generation(&namespace)
        .await
        .unwrap();
    let record = DurableCacheInvalidationRecord::new(
        uuid::Uuid::new_v4(),
        Some(uuid::Uuid::new_v4()),
        channel,
        "tenant:42",
        generation.generation,
        1_000,
        "tenant.updated",
        Some("live-redis-test".to_string()),
    )
    .unwrap();
    let outcome = publisher
        .invalidations()
        .publish_durable(&record)
        .await
        .unwrap();
    assert!(outcome.redis_published);

    let message = tokio::time::timeout(Duration::from_secs(5), message_rx)
        .await
        .expect("Redis invalidation message was not received")
        .expect("Redis invalidation message sender was dropped");
    let decoded = VersionedCacheInvalidation::from_message(&message).unwrap();
    assert_eq!(decoded.generation, generation.generation);
    assert_eq!(decoded.key, "tenant:42");

    task.abort();
}

#[tokio::test]
#[ignore = "requires an isolated Redis instance via RUSTOK_CACHE_REAL_REDIS_URL"]
async fn distributed_lease_enforces_token_ownership_and_reacquisition() {
    let url = real_redis_url();
    let first_service = CacheService::from_url(Some(&url));
    let second_service = CacheService::from_url(Some(&url));
    let key = format!("real-lease-{}", uuid::Uuid::new_v4());
    let options =
        CacheLeaseOptions::new(Duration::from_secs(2), Duration::from_millis(500)).unwrap();

    let first = match first_service
        .try_acquire_distributed_lease("hardening", &key, options)
        .await
        .unwrap()
    {
        CacheLeaseOutcome::Acquired(lease) => lease,
        CacheLeaseOutcome::Contended => panic!("first lease acquisition must succeed"),
    };

    assert!(matches!(
        second_service
            .try_acquire_distributed_lease("hardening", &key, options)
            .await
            .unwrap(),
        CacheLeaseOutcome::Contended
    ));

    assert!(first.release().await.unwrap());

    let second = match second_service
        .try_acquire_distributed_lease("hardening", &key, options)
        .await
        .unwrap()
    {
        CacheLeaseOutcome::Acquired(lease) => lease,
        CacheLeaseOutcome::Contended => panic!("lease must be acquirable after owner release"),
    };
    assert!(second.release().await.unwrap());
}

#[tokio::test]
#[ignore = "requires an isolated Redis instance via RUSTOK_CACHE_REAL_REDIS_URL"]
async fn shared_client_weighted_backend_honors_subsecond_ttl_and_invalidation() {
    let url = real_redis_url();
    let service = CacheService::from_url(Some(&url));
    let prefix = format!("real-weighted-{}", uuid::Uuid::new_v4());
    let backend = service
        .backend_weighted(&prefix, Duration::from_secs(10), 1024 * 1024)
        .await;

    backend
        .set_with_ttl(
            "short".to_string(),
            b"value".to_vec(),
            Duration::from_millis(80),
        )
        .await
        .unwrap();
    assert_eq!(backend.get("short").await.unwrap(), Some(b"value".to_vec()));

    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(backend.get("short").await.unwrap(), None);

    backend
        .set("invalidate".to_string(), b"value".to_vec())
        .await
        .unwrap();
    backend.invalidate("invalidate").await.unwrap();
    assert_eq!(backend.get("invalidate").await.unwrap(), None);
}

#[tokio::test]
#[ignore = "requires Redis 7 CLIENT PAUSE via RUSTOK_CACHE_REAL_REDIS_URL"]
async fn shared_backend_times_out_opens_circuit_and_recovers_after_latency() {
    let url = real_redis_url();
    let service = CacheService::from_url(Some(&url));
    let backend = service
        .backend_shared_client_with_options(
            &format!("real-latency-{}", uuid::Uuid::new_v4()),
            Duration::from_secs(30),
            128,
            fast_recovery_options(),
        )
        .await;
    backend
        .health()
        .await
        .expect("shared Redis backend should start healthy");

    pause_redis_all(&url, Duration::from_millis(2_400)).await;
    tokio::time::sleep(Duration::from_millis(25)).await;

    let timed_out_at = Instant::now();
    let timeout_error = backend
        .health()
        .await
        .expect_err("paused Redis health must hit the bounded operation timeout");
    let timeout_elapsed = timed_out_at.elapsed();
    assert!(
        timeout_error
            .to_string()
            .contains("shared Redis cache operation timed out after 2000 ms")
    );
    assert!(timeout_elapsed < Duration::from_millis(2_500));

    let rejected_at = Instant::now();
    let open_error = backend
        .health()
        .await
        .expect_err("opened Redis circuit must reject the next health probe");
    assert!(
        open_error
            .to_string()
            .contains("Redis unavailable (circuit breaker open)")
    );
    assert!(rejected_at.elapsed() < Duration::from_millis(250));

    tokio::time::sleep(Duration::from_millis(1_200)).await;
    backend
        .health()
        .await
        .expect("half-open Redis probe should recover after CLIENT PAUSE expires");
    backend
        .health()
        .await
        .expect("closed Redis circuit should remain healthy after recovery");
}

#[tokio::test]
#[ignore = "requires redis-server via RUSTOK_CACHE_REDIS_SERVER_BIN"]
async fn shared_backend_recovers_across_two_redis_restarts() {
    let binary = std::env::var("RUSTOK_CACHE_REDIS_SERVER_BIN")
        .expect("RUSTOK_CACHE_REDIS_SERVER_BIN must point to redis-server");
    let port = reserve_loopback_port();
    let url = format!("redis://127.0.0.1:{port}/");
    let mut redis_process = spawn_redis(binary.as_str(), port).await;

    let service = CacheService::from_url(Some(&url));
    let backend = service
        .backend_shared_client_with_options(
            &format!("real-restart-{}", uuid::Uuid::new_v4()),
            Duration::from_secs(30),
            128,
            fast_recovery_options(),
        )
        .await;
    backend
        .health()
        .await
        .expect("shared Redis backend should start healthy");

    for cycle in 1_u8..=2 {
        stop_redis(&mut redis_process).await;

        let failed_at = Instant::now();
        backend
            .health()
            .await
            .expect_err("stopped Redis must fail shared backend health");
        assert!(failed_at.elapsed() < Duration::from_millis(2_500));

        let rejected_at = Instant::now();
        let open_error = backend
            .health()
            .await
            .expect_err("opened Redis circuit must reject while Redis is stopped");
        assert!(
            open_error
                .to_string()
                .contains("Redis unavailable (circuit breaker open)")
        );
        assert!(rejected_at.elapsed() < Duration::from_millis(250));

        redis_process = spawn_redis(binary.as_str(), port).await;
        wait_for_backend_health(backend.as_ref()).await;

        let key = format!("cycle-{cycle}");
        let value = vec![cycle];
        backend
            .set(key.clone(), value.clone())
            .await
            .expect("recovered backend should accept writes");
        assert_eq!(
            backend
                .get(&key)
                .await
                .expect("recovered backend should accept reads"),
            Some(value)
        );
    }

    stop_redis(&mut redis_process).await;
}
