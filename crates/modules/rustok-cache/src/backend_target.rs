//! Resolved deployment target and isolated candidate verification.
//!
//! Candidate preparation does not construct a second CacheService, register
//! namespace generations, publish invalidations or update active health metrics.

use std::sync::{Arc, Weak};
use std::time::Duration;

use rustok_cache_ports::{CacheBackend, CacheCompareAndSetOutcome};

use rustok_core::{Error, InMemoryCacheBackend, Result};
use uuid::Uuid;

#[cfg(feature = "redis-cache")]
use crate::backend_generation::{CacheBackendGenerationSnapshot, candidate_generation_scopes};
use crate::backend_lifecycle::ValueBackendAdmission;
#[cfg(feature = "redis-cache")]
use crate::shared_backend::SharedClientRedisCacheBackend;
use crate::{CacheBackendOptions, CacheDeploymentMode, CacheSettings};

const PROBE_TTL: Duration = Duration::from_secs(30);
const PREPARATION_TIMEOUT: Duration = Duration::from_secs(15);

/// One resolved deployment target shared by the value factory, namespace
/// generation store and invalidation transport. Policy and client must be
/// obtained from this same object, not independently resolved or copied.
pub(crate) struct ResolvedCacheTarget {
    pub(crate) mode: CacheDeploymentMode,
    pub(crate) redis_url: Option<String>,
    #[cfg(feature = "redis-cache")]
    pub(crate) redis_client: Option<redis::Client>,
}

impl ResolvedCacheTarget {
    pub(crate) fn new(mode: CacheDeploymentMode, redis_url: Option<String>) -> Self {
        #[cfg(feature = "redis-cache")]
        let redis_client = redis_url
            .as_ref()
            .and_then(|url| redis::Client::open(url.as_str()).ok());
        Self {
            mode,
            redis_url,
            #[cfg(feature = "redis-cache")]
            redis_client,
        }
    }

    pub(crate) fn redis_required(&self) -> bool {
        self.mode.requires_redis(self.redis_url.as_deref())
    }
}

/// Point-in-time Redis preparation evidence, not activation authority.
/// Counts refer only to the registered value-prefix and declared application
/// channel inventory sampled by this preparation. Missing counters and domain-owned aliases need further
/// recovery evidence. Transport probes do not establish domain readiness.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CandidateRedisValidation {
    pub registered_value_prefixes: usize,
    pub generation_reads: usize,
    pub missing_generation_keys: usize,
    pub owner_recovery_required_prefixes: usize,
    /// Exact declared channels that accepted SUBSCRIBE during the probe.
    pub subscribed_application_channels: usize,
    /// A separate random channel delivered the exact published nonce.
    pub pubsub_roundtrip_verified: bool,
}

/// A successfully probed, unpublished target bound to its preparation owner
/// and activation revision. Cross-target switching remains unavailable until
/// generation recovery and subscription cutover are coordinated.
/// Intentionally not Debug or serializable: the target can contain credentials.
pub struct PreparedCacheTarget {
    target: ResolvedCacheTarget,
    owner: Weak<ValueBackendAdmission>,
    revision: u64,
    redis_validation: Option<CandidateRedisValidation>,
}

impl PreparedCacheTarget {
    pub fn deployment_mode(&self) -> CacheDeploymentMode {
        self.target.mode
    }

    pub fn redis_required(&self) -> bool {
        self.target.redis_required()
    }

    /// Redis probe evidence for the sampled inventory; None for memory.
    pub fn redis_validation(&self) -> Option<CandidateRedisValidation> {
        self.redis_validation
    }

    pub(crate) fn matches(&self, owner: &Arc<ValueBackendAdmission>, revision: u64) -> bool {
        self.revision == revision
            && self
                .owner
                .upgrade()
                .is_some_and(|prepared| Arc::ptr_eq(&prepared, owner))
    }

    pub(crate) async fn prepare(
        mode: CacheDeploymentMode,
        url: Option<&str>,
        options: &CacheBackendOptions,
        owner: &Arc<ValueBackendAdmission>,
        revision: u64,
        prefixes: &[String],
        invalidation_channels: &[&str],
    ) -> Result<Self> {
        // Do not resolve process environment again during an operational change.
        let url = url.map(str::trim).filter(|url| !url.is_empty());
        match (mode, url) {
            (CacheDeploymentMode::Auto, _) => {
                return Err(Error::Cache(
                    "candidate requires an explicit deployment mode".into(),
                ));
            }
            (CacheDeploymentMode::Memory, Some(_)) => {
                return Err(Error::Cache(
                    "memory candidate must not specify a Redis target".into(),
                ));
            }
            (CacheDeploymentMode::Redis, None) => {
                return Err(Error::Cache(
                    "Redis candidate requires an explicit target".into(),
                ));
            }
            _ => {}
        }
        if let Some(url) = url {
            CacheSettings::for_resolved_target(Some(url))
                .validate()
                .map_err(|_| Error::Cache("invalid Redis candidate target".into()))?;
        }
        let target = ResolvedCacheTarget::new(mode, url.map(str::to_owned));
        let redis_validation = tokio::time::timeout(
            PREPARATION_TIMEOUT,
            verify_target(&target, options, prefixes, invalidation_channels),
        )
        .await
        .map_err(|_| Error::Cache("cache candidate verification timed out".into()))??;
        Ok(Self {
            target,
            owner: Arc::downgrade(owner),
            revision,
            redis_validation,
        })
    }
}

async fn verify_target(
    target: &ResolvedCacheTarget,
    options: &CacheBackendOptions,
    prefixes: &[String],
    invalidation_channels: &[&str],
) -> Result<Option<CandidateRedisValidation>> {
    if target.redis_required() {
        #[cfg(feature = "redis-cache")]
        {
            let client = target.redis_client.clone().ok_or_else(|| {
                Error::Cache("Redis candidate client could not be initialized".into())
            })?;
            let scopes = candidate_generation_scopes(prefixes)
                .map_err(|_| Error::Cache("candidate generation inventory unavailable".into()))?;
            let mut report = CandidateRedisValidation {
                registered_value_prefixes: scopes.len(),
                ..Default::default()
            };
            // No domain recovery or publication on real invalidation channels.
            report.subscribed_application_channels =
                crate::service::verify_candidate_invalidation_transport(
                    &client,
                    invalidation_channels,
                )
                .await?;
            report.pubsub_roundtrip_verified = true;
            // When no application value backend exists, verify connectivity and
            // operations on the generic probe prefix, not a fabricated inventory.
            if scopes.is_empty() {
                let backend =
                    candidate_primary(client, "rustok-cache:activation-probe", options).await?;
                verify_value_operations(&backend, &probe_nonce()).await?;
                return Ok(Some(report));
            }
            for scope in scopes {
                let backend = candidate_primary(client.clone(), &scope.prefix, options).await?;
                let nonce = probe_nonce();
                let active_key = scope.probe_key(scope.snapshot, &nonce);
                verify_value_operations(&backend, &active_key).await?;
                if !scope.unique_namespace {
                    report.owner_recovery_required_prefixes += 1;
                    continue;
                }
                let observed =
                    crate::generation::read_candidate_generation(&client, &scope.prefix).await?;
                report.generation_reads += 1;
                if observed.is_none() {
                    report.missing_generation_keys += 1;
                }
                let generation = observed.unwrap_or(0);
                if scope.snapshot.trusted && generation < scope.snapshot.generation {
                    return Err(Error::Cache(
                        "candidate generation is below the observed runtime floor".into(),
                    ));
                }
                let candidate_key = scope.probe_key(
                    CacheBackendGenerationSnapshot {
                        generation,
                        trusted: true,
                    },
                    &nonce,
                );
                if candidate_key != active_key {
                    verify_value_operations(&backend, &candidate_key).await?;
                }
            }
            return Ok(Some(report));
        }
        #[cfg(not(feature = "redis-cache"))]
        {
            let _ = (options, prefixes, invalidation_channels);
            return Err(Error::Cache(
                "Redis candidate is unsupported by this build".into(),
            ));
        }
    }

    // Exercise the same two local capacity policies as the serving factory.
    verify_value_operations(&InMemoryCacheBackend::new(PROBE_TTL, 8), &probe_nonce()).await?;
    verify_value_operations(
        &InMemoryCacheBackend::new_weighted(PROBE_TTL, 4096),
        &probe_nonce(),
    )
    .await?;
    Ok(None)
}

#[cfg(feature = "redis-cache")]
async fn candidate_primary(
    client: redis::Client,
    prefix: &str,
    options: &CacheBackendOptions,
) -> Result<SharedClientRedisCacheBackend> {
    // The production primary, deliberately without local fallback or serving
    // generation wrappers. Probe values are bounded by a short TTL.
    SharedClientRedisCacheBackend::new(
        client,
        prefix,
        PROBE_TTL,
        options.redis_circuit_breaker.clone(),
    )
    .await
    .map_err(|_| Error::Cache("Redis candidate backend construction failed".into()))
}

fn probe_nonce() -> String {
    format!("__rustok_activation_probe__:{}", Uuid::new_v4().simple())
}

async fn verify_value_operations(backend: &dyn CacheBackend, key: &str) -> Result<()> {
    let before = vec![0, 1, 255];
    let after = vec![255, 2, 0];

    // Never propagate raw transport errors: credentials and endpoint details
    // are not part of a candidate verification error.
    backend
        .health()
        .await
        .map_err(|_| Error::Cache("candidate health probe failed".into()))?;
    if backend
        .get(key)
        .await
        .map_err(|_| Error::Cache("candidate read probe failed".into()))?
        .is_some()
    {
        return Err(Error::Cache("candidate probe key already exists".into()));
    }
    backend
        .set_with_ttl(key.to_owned(), before.clone(), PROBE_TTL)
        .await
        .map_err(|_| Error::Cache("candidate write probe failed".into()))?;
    let verification = async {
        if backend
            .get(key)
            .await
            .map_err(|_| Error::Cache("candidate read probe failed".into()))?
            != Some(before.clone())
        {
            return Err(Error::Cache(
                "candidate read probe returned unexpected bytes".into(),
            ));
        }
        if backend
            .compare_and_set(key, &before, after.clone(), Some(PROBE_TTL))
            .await
            .map_err(|_| Error::Cache("candidate CAS probe failed".into()))?
            != CacheCompareAndSetOutcome::Applied
        {
            return Err(Error::Cache("candidate CAS probe was not applied".into()));
        }
        if backend
            .get(key)
            .await
            .map_err(|_| Error::Cache("candidate read probe failed".into()))?
            != Some(after)
        {
            return Err(Error::Cache(
                "candidate CAS probe returned unexpected bytes".into(),
            ));
        }
        Ok(())
    }
    .await;
    // Attempt cleanup even on verification failure; TTL bounds leftovers when
    // cleanup itself fails or the preparation future is cancelled.
    let cleanup = backend
        .invalidate(key)
        .await
        .map_err(|_| Error::Cache("candidate invalidation probe failed".into()));
    verification?;
    cleanup?;
    if backend
        .get(key)
        .await
        .map_err(|_| Error::Cache("candidate read probe failed".into()))?
        .is_some()
    {
        return Err(Error::Cache(
            "candidate invalidation probe left a value".into(),
        ));
    }
    Ok(())
}
