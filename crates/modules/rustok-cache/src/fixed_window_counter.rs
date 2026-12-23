//! Shared, fail-closed fixed-window counters. This is distributed coordination,
//! not a value cache: an unavailable or corrupt Redis primary must not create
//! a fresh process-local quota or silently admit an uncharged request.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use redis::Script;
use sha2::{Digest, Sha256};
use tokio::sync::OnceCell;

use crate::CacheService;

const RATE_LIMIT_REDIS_OPERATION_TIMEOUT: Duration = Duration::from_secs(2);
const RATE_LIMIT_REDIS_HEALTH_WINDOW_MS: i64 = 5_000;
const MAX_WINDOW_MS: i64 = 31_536_000_000;

// Repair legacy or restored counters that exist without an expiry. A counter
// that cannot be given a TTL must fail closed rather than rate-limit forever.
const RATE_LIMIT_REDIS_SCRIPT_SOURCE: &str = r#"
-- New counters must be born with an expiry in the same Redis command.
-- A script error is not a transaction rollback; INCR followed by a failed
-- PEXPIRE could leave a permanent key, including for a health probe.
local window = tonumber(ARGV[1])
if not window or window < 1 or window > 31536000000 or window ~= math.floor(window) then
    return redis.error_reply('invalid rate-limit window')
end
local previous_ttl = redis.call('PTTL', KEYS[1])
if previous_ttl == -2 then
    if not redis.call('SET', KEYS[1], '1', 'PX', ARGV[1], 'NX') then
        return redis.error_reply('rate-limit key creation failed')
    end
    local ttl = redis.call('PTTL', KEYS[1])
    if ttl < 0 or ttl > window then
        return redis.error_reply('invalid rate-limit expiry')
    end
    return {1, ttl}
end
-- A longer existing expiry may come from incompatible replica settings
-- or restored/corrupt state. Do not silently shorten the window or charge it.
if previous_ttl > window then
    return redis.error_reply('rate-limit expiry exceeds configured window')
end
-- Repair persistent legacy keys before GET or INCR can fail. Never extend
-- an existing expiry.
if previous_ttl == -1 then
    if redis.call('PEXPIRE', KEYS[1], ARGV[1]) ~= 1 then
        return redis.error_reply('rate-limit key expiry could not be established')
    end
end
-- Corrupt counters must not advance toward an admissible count.
local previous = redis.call('GET', KEYS[1])
if previous and not string.match(previous, '^[1-9][0-9]*$') then
    return redis.error_reply('invalid rate-limit counter')
end
local current = redis.call('INCR', KEYS[1])
local ttl = redis.call('PTTL', KEYS[1])
if ttl < 0 or ttl > window then
    return redis.error_reply('invalid rate-limit expiry')
end
return {current, ttl}
"#;

static RATE_LIMIT_REDIS_SCRIPT: LazyLock<Script> =
    LazyLock::new(|| Script::new(RATE_LIMIT_REDIS_SCRIPT_SOURCE));

/// A reconnecting Redis counter for one namespace. Clones share connection
/// initialization; independent namespaces retain their existing isolation.
#[derive(Clone)]
pub struct RedisFixedWindowCounter {
    client: redis::Client,
    key_prefix: String,
    connection: Arc<OnceCell<redis::aio::ConnectionManager>>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FixedWindowCounterError {
    #[error("rate_limit.backend=redis requires a configured Redis runtime")]
    NotConfigured,
    #[error("invalid rate-limit window")]
    InvalidWindow,
    #[error("invalid Redis rate-limit counter")]
    InvalidCounter,
    #[error("invalid Redis rate-limit expiry")]
    InvalidExpiry,
    #[error("redis rate-limit health counter returned invalid evidence")]
    InvalidProbe,
    #[error("{operation} timed out after {timeout_ms} ms")]
    Timeout {
        operation: &'static str,
        timeout_ms: u128,
    },
    #[error("{operation} failed")]
    Execution { operation: &'static str },
}

impl CacheService {
    /// Distributed counters always require the configured Redis primary.
    pub fn redis_fixed_window_counter(
        &self,
        key_prefix: impl Into<String>,
    ) -> Result<RedisFixedWindowCounter, FixedWindowCounterError> {
        let client = self
            .redis_client()
            .cloned()
            .ok_or(FixedWindowCounterError::NotConfigured)?;
        Ok(RedisFixedWindowCounter::from_client(client, key_prefix))
    }
}

impl RedisFixedWindowCounter {
    /// Construct from an already-owned Redis client. Runtime composition
    /// should use CacheService::redis_fixed_window_counter instead.
    pub(crate) fn from_client(client: redis::Client, key_prefix: impl Into<String>) -> Self {
        Self {
            client,
            key_prefix: key_prefix.into(),
            connection: Arc::new(OnceCell::new()),
        }
    }

    async fn redis_connection(
        &self,
    ) -> Result<redis::aio::ConnectionManager, FixedWindowCounterError> {
        let manager = redis_with_timeout(
            RATE_LIMIT_REDIS_OPERATION_TIMEOUT,
            "redis rate-limit connection",
            self.connection
                .get_or_try_init(|| self.client.get_connection_manager()),
        )
        .await?;
        Ok(manager.clone())
    }

    /// Atomically charge one request. Returns the count and remaining
    /// lifetime rounded up to seconds. Millisecond window is bounded to
    /// 1..=365 days; no local fallback or application retry after unknown
    /// command outcome. The existing v1 namespace is preserved.
    pub async fn charge(
        &self,
        identity: &str,
        window_ms: i64,
    ) -> Result<(usize, u64), FixedWindowCounterError> {
        if !(1..=MAX_WINDOW_MS).contains(&window_ms) {
            return Err(FixedWindowCounterError::InvalidWindow);
        }
        let key = redis_rate_limit_key(&self.key_prefix, identity);
        let mut connection = self.redis_connection().await?;
        let (current, ttl): (i64, i64) = redis_with_timeout(
            RATE_LIMIT_REDIS_OPERATION_TIMEOUT,
            "redis rate-limit script",
            RATE_LIMIT_REDIS_SCRIPT
                .key(&key)
                .arg(window_ms)
                .invoke_async(&mut connection),
        )
        .await?;
        decode_redis_rate_limit_result(current, ttl, window_ms)
    }

    /// Exercise creation and increment, not just PING. Probe keys are
    /// unique, short-lived and separate from normal HTTP admission keys.
    pub async fn check_health(&self) -> Result<(), FixedWindowCounterError> {
        let mut connection = self.redis_connection().await?;
        let probe_key = redis_rate_limit_key(
            &self.key_prefix,
            &format!("rustok-rate-limit-health-probe:{}", uuid::Uuid::new_v4()),
        );
        let (first, second) = redis_with_timeout(
            RATE_LIMIT_REDIS_OPERATION_TIMEOUT,
            "redis rate-limit health counter",
            async {
                let first: (i64, i64) = RATE_LIMIT_REDIS_SCRIPT
                    .key(&probe_key)
                    .arg(RATE_LIMIT_REDIS_HEALTH_WINDOW_MS)
                    .invoke_async(&mut connection)
                    .await?;
                let second: (i64, i64) = RATE_LIMIT_REDIS_SCRIPT
                    .key(&probe_key)
                    .arg(RATE_LIMIT_REDIS_HEALTH_WINDOW_MS)
                    .invoke_async(&mut connection)
                    .await?;
                Ok::<_, redis::RedisError>((first, second))
            },
        )
        .await?;
        validate_redis_health_probe(first, second)
    }
}

fn redis_rate_limit_key(key_prefix: &str, identity: &str) -> String {
    format!(
        "{key_prefix}:v1:sha256:{}",
        hex::encode(Sha256::digest(identity.as_bytes()))
    )
}

fn decode_redis_rate_limit_result(
    current: i64,
    ttl: i64,
    window_ms: i64,
) -> Result<(usize, u64), FixedWindowCounterError> {
    let current = usize::try_from(current)
        .ok()
        .filter(|count| *count > 0)
        .ok_or(FixedWindowCounterError::InvalidCounter)?;
    if ttl < 0 || ttl > window_ms {
        return Err(FixedWindowCounterError::InvalidExpiry);
    }
    Ok((current, (ttl as u64).div_ceil(1_000)))
}

fn validate_redis_health_probe(
    first: (i64, i64),
    second: (i64, i64),
) -> Result<(), FixedWindowCounterError> {
    let invalid = || FixedWindowCounterError::InvalidProbe;
    let (first_count, _) =
        decode_redis_rate_limit_result(first.0, first.1, RATE_LIMIT_REDIS_HEALTH_WINDOW_MS)
            .map_err(|_| invalid())?;
    let (second_count, _) =
        decode_redis_rate_limit_result(second.0, second.1, RATE_LIMIT_REDIS_HEALTH_WINDOW_MS)
            .map_err(|_| invalid())?;
    if first_count != 1
        || second_count != 2
        || first.1 != RATE_LIMIT_REDIS_HEALTH_WINDOW_MS
        || second.1 <= 0
        || second.1 > first.1
    {
        return Err(invalid());
    }
    Ok(())
}

async fn redis_with_timeout<T, E, F>(
    timeout: Duration,
    operation: &'static str,
    future: F,
) -> Result<T, FixedWindowCounterError>
where
    F: std::future::Future<Output = Result<T, E>>,
{
    tokio::time::timeout(timeout, future)
        .await
        .map_err(|_| FixedWindowCounterError::Timeout {
            operation,
            timeout_ms: timeout.as_millis(),
        })?
        // Redis errors can include server replies and connection details.
        // These diagnostics cross into module GraphQL logs; retain only the
        // fixed operation label, never the backend's uncontrolled text.
        .map_err(|_| FixedWindowCounterError::Execution { operation })
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn counter_clones_share_one_reconnecting_connection_slot() {
        let client = redis::Client::open("redis://127.0.0.1:6379/").unwrap();
        let counter = RedisFixedWindowCounter::from_client(client, "rate-limit:test");
        assert!(Arc::ptr_eq(
            &counter.connection,
            &counter.clone().connection
        ));
    }

    #[tokio::test]
    async fn invalid_windows_are_refused_before_connection_initialization() {
        let client = redis::Client::open("redis://127.0.0.1:6379/").unwrap();
        let counter = RedisFixedWindowCounter::from_client(client, "rate-limit:test");
        for window in [0, -1, MAX_WINDOW_MS + 1] {
            assert_eq!(
                counter.charge("client", window).await,
                Err(FixedWindowCounterError::InvalidWindow)
            );
        }
        assert!(counter.connection.get().is_none());
    }

    #[test]
    fn redis_rate_limit_script_repairs_counters_without_expiry() {
        assert!(RATE_LIMIT_REDIS_SCRIPT_SOURCE.contains("if previous_ttl == -1 then"));
        assert!(
            RATE_LIMIT_REDIS_SCRIPT_SOURCE
                .contains("redis.call('SET', KEYS[1], '1', 'PX', ARGV[1], 'NX')")
        );
        assert!(RATE_LIMIT_REDIS_SCRIPT_SOURCE.contains("redis.call('PEXPIRE'"));
        assert!(RATE_LIMIT_REDIS_SCRIPT_SOURCE.contains("redis.call('PTTL'"));
        assert!(RATE_LIMIT_REDIS_SCRIPT_SOURCE.contains("if ttl < 0 or ttl > window then"));
        assert!(RATE_LIMIT_REDIS_SCRIPT_SOURCE.contains("redis.error_reply"));
    }

    #[test]
    fn redis_rate_limit_key_is_bounded_stable_and_redacts_identity() {
        let identity = "ip:1.2.3.4|tenant:550e8400-e29b-41d4-a716-446655440000";
        let first = redis_rate_limit_key("rustok:rate-limit:api", identity);
        let second = redis_rate_limit_key("rustok:rate-limit:api", identity);

        assert_eq!(first, second);
        assert!(first.starts_with("rustok:rate-limit:api:v1:sha256:"));
        assert!(!first.contains("1.2.3.4"));
        assert!(!first.contains("550e8400"));
        assert!(first.len() < 160);
    }

    #[tokio::test]
    async fn redis_operation_timeout_bounds_stalled_backend_work() {
        let error = redis_with_timeout(
            Duration::from_millis(5),
            "test rate-limit operation",
            std::future::pending::<Result<(), std::io::Error>>(),
        )
        .await
        .unwrap_err();

        assert!(error.to_string().contains("timed out"));
    }

    #[tokio::test]
    async fn redis_connection_timeout_includes_waiting_for_initializer() {
        let client = redis::Client::open("redis://127.0.0.1:6379/").expect("Redis client");
        let counter = RedisFixedWindowCounter::from_client(client, "rate-limit-initializer-test");
        let connection = &counter.connection;

        let held_slot = Arc::clone(connection);
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let initializer = tokio::spawn(async move {
            held_slot
                .get_or_try_init(|| async move {
                    started_tx.send(()).expect("initializer started");
                    std::future::pending::<Result<redis::aio::ConnectionManager, String>>().await
                })
                .await
                .map(|_| ())
        });
        started_rx.await.expect("initialization slot acquired");

        let result = tokio::time::timeout(
            RATE_LIMIT_REDIS_OPERATION_TIMEOUT + Duration::from_secs(2),
            counter.redis_connection(),
        )
        .await;
        initializer.abort();
        assert!(
            initializer
                .await
                .expect_err("initializer cancelled")
                .is_cancelled()
        );

        let Err(error) = result.expect("waiting for initializer must also be bounded") else {
            panic!("stalled initialization cannot succeed");
        };
        assert!(error.to_string().contains("timed out"));
        assert!(connection.get().is_none());
    }

    #[test]
    fn redis_rate_limit_result_rejects_invalid_counters_and_expiry() {
        for (count, ttl) in [(-1, 1000), (0, 1000), (1, -1), (1, -2), (1, 2001)] {
            assert!(matches!(
                decode_redis_rate_limit_result(count, ttl, 2000),
                Err(FixedWindowCounterError::InvalidCounter
                    | FixedWindowCounterError::InvalidExpiry)
            ));
        }
        assert_eq!(decode_redis_rate_limit_result(1, 0, 2000).unwrap(), (1, 0));
        assert_eq!(
            decode_redis_rate_limit_result(2, 1501, 2000).unwrap(),
            (2, 2)
        );
    }

    #[test]
    fn redis_health_probe_requires_creation_increment_and_nonextended_expiry() {
        assert!(validate_redis_health_probe((1, 5000), (2, 4999)).is_ok());
        assert!(validate_redis_health_probe((1, 5000), (2, 5000)).is_ok());
        for (first, second) in [
            ((2, 5000), (3, 4999)),
            ((1, 5000), (1, 4999)),
            ((1, 4998), (2, 4999)),
            ((1, 5001), (2, 4999)),
            ((1, 5000), (2, -1)),
            ((1, 5000), (2, 0)),
            ((1, 4999), (2, 4998)),
        ] {
            assert!(validate_redis_health_probe(first, second).is_err());
        }
    }

    #[tokio::test]
    #[ignore = "requires an isolated Redis instance via RUSTOK_CACHE_REAL_REDIS_URL"]
    async fn real_redis_rate_limit_preserves_precision_and_rejects_corrupt_counters() {
        let url = std::env::var("RUSTOK_CACHE_REAL_REDIS_URL").expect("isolated Redis URL");
        let client = redis::Client::open(url).expect("Redis client");
        let mut connection = client.get_multiplexed_async_connection().await.unwrap();
        let prefix = format!("rate-limit-regression:{}", Uuid::new_v4());
        let key = redis_rate_limit_key(&prefix, "client");
        let script = Script::new(RATE_LIMIT_REDIS_SCRIPT_SOURCE);
        let window_ms = 60_501_i64;

        let (count, ttl): (i64, i64) = script
            .key(&key)
            .arg(window_ms)
            .invoke_async(&mut connection)
            .await
            .unwrap();
        assert_eq!(count, 1);
        assert_eq!(ttl, window_ms);

        let _: () = redis::cmd("SET")
            .arg(&key)
            .arg(-1)
            .query_async(&mut connection)
            .await
            .unwrap();
        let counter = RedisFixedWindowCounter::from_client(client, prefix);
        for _ in 0..2 {
            assert!(matches!(
                counter.charge("client", 60_000).await,
                Err(FixedWindowCounterError::Execution { .. })
            ));
        }
        let stored: i64 = redis::cmd("GET")
            .arg(&key)
            .query_async(&mut connection)
            .await
            .unwrap();
        assert_eq!(stored, -1);
        let ttl: i64 = redis::cmd("PTTL")
            .arg(&key)
            .query_async(&mut connection)
            .await
            .unwrap();
        assert!(ttl > 0 && ttl <= 60_000);

        // A longer configured window from another writer must not be silently
        // shortened, renewed, or charged under the local policy.
        let _: () = redis::cmd("SET")
            .arg(&key)
            .arg(2)
            .arg("PX")
            .arg(120_000)
            .query_async(&mut connection)
            .await
            .unwrap();
        assert!(matches!(
            counter.charge("client", 60_000).await,
            Err(FixedWindowCounterError::Execution { .. })
        ));
        let stored: i64 = redis::cmd("GET")
            .arg(&key)
            .query_async(&mut connection)
            .await
            .unwrap();
        assert_eq!(stored, 2);
        let ttl: i64 = redis::cmd("PTTL")
            .arg(&key)
            .query_async(&mut connection)
            .await
            .unwrap();
        assert!(ttl > 60_000 && ttl <= 120_000);

        // Probe exercises real writes without charging the existing user key.
        counter.check_health().await.unwrap();
        let stored: i64 = redis::cmd("GET")
            .arg(&key)
            .query_async(&mut connection)
            .await
            .unwrap();
        assert_eq!(stored, 2);

        // Overflow must not leave persistent counters blocked indefinitely.
        for invalid in ["9223372036854775807", "9223372036854775808"] {
            let _: () = redis::cmd("SET")
                .arg(&key)
                .arg(invalid)
                .query_async(&mut connection)
                .await
                .unwrap();
            for _ in 0..2 {
                assert!(matches!(
                    counter.charge("client", 60_000).await,
                    Err(FixedWindowCounterError::Execution { .. })
                ));
            }
            let stored: String = redis::cmd("GET")
                .arg(&key)
                .query_async(&mut connection)
                .await
                .unwrap();
            assert_eq!(stored, invalid);
            let ttl: i64 = redis::cmd("PTTL")
                .arg(&key)
                .query_async(&mut connection)
                .await
                .unwrap();
            assert!(ttl > 0 && ttl <= 60_000);
        }

        // GET can also fail on a restored wrong-type key.
        let _: u64 = redis::cmd("DEL")
            .arg(&key)
            .query_async(&mut connection)
            .await
            .unwrap();
        let _: u64 = redis::cmd("RPUSH")
            .arg(&key)
            .arg("invalid-counter")
            .query_async(&mut connection)
            .await
            .unwrap();
        assert!(matches!(
            counter.charge("client", 60_000).await,
            Err(FixedWindowCounterError::Execution { .. })
        ));
        let ttl: i64 = redis::cmd("PTTL")
            .arg(&key)
            .query_async(&mut connection)
            .await
            .unwrap();
        assert!(ttl > 0 && ttl <= 60_000);

        let deleted: u64 = redis::cmd("DEL")
            .arg(&key)
            .query_async(&mut connection)
            .await
            .unwrap();
        assert_eq!(deleted, 1);
    }

    #[tokio::test]
    async fn redis_backend_errors_do_not_expose_connection_or_reply_details() {
        let result = redis_with_timeout(
            Duration::from_secs(1),
            "redis rate-limit script",
            std::future::ready(Err::<(), _>(std::io::Error::other(
                "backend reply with password=secret",
            ))),
        )
        .await;
        assert_eq!(
            result.unwrap_err().to_string(),
            "redis rate-limit script failed"
        );
    }
}
