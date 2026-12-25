//! Durable admission of complete JWT generations. No key material is persisted.
use crate::jwt_clock::{ClockGuard, ClockSample, KEY_CLOCK_MARGIN_MS, LeaseDeadline};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, QueryResult, Statement, Value};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::error::Result;
use crate::jwt_keyring::{JwtPurpose, JwtSigningAlgorithm};
use crate::{AuthConfig, AuthError, JwtKeyringPublisher};

#[cfg(test)]
const RS256_ALGORITHM_MARKER: &str = "RS256";

mod authority;
mod observability;
mod witness;
use authority::AuthorityBinding;
pub use authority::JwtAuthorityConfig;
use observability::OperationMetrics;
pub use observability::{JwtClusterObservation, JwtOperationalMetrics, JwtReloadOutcome};
use witness::Witness;

const MAX_ENROLLED_KEYS: usize = 8192;
const MAX_LEDGER_BYTES: usize = 4 * 1024 * 1024;
const MAX_CAS_ATTEMPTS: usize = 8;
const LOCAL_LEASE: Duration = Duration::from_secs(10);
const DB_LEASE_MS: i64 = 15_000;
const DRAIN_MS: i64 = 60_000;
const MAX_GRANTS: usize = 256;
const MAX_GRANT_BYTES: usize = 4 * 1024 * 1024;
const OVERLAP_MARGIN_MS: i64 = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JwtAdmission {
    Admitted,
    Draining,
    AwaitingReplicas,
}

/// An irreversible, database-wide incident command receipt. The horizon is
/// conservative, not confirmation that every in-flight operation has stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct JwtRevocationReceipt {
    pub generation: u64,
    pub revoked_at_ms: i64,
    pub existing_lease_until_ms: i64,
    pub newly_revoked: bool,
}

fn revocation_purpose(purpose: &str) -> Result<&'static str> {
    let purpose = match purpose {
        "access" => JwtPurpose::Access,
        "password-reset" => JwtPurpose::PasswordReset,
        "email-verification" => JwtPurpose::EmailVerification,
        "invite" => JwtPurpose::Invite,
        _ => return Err(rejected()),
    };
    Ok(purpose.typ())
}

fn rejected() -> AuthError {
    AuthError::Validation("JWT generation rejected by durable fence".into())
}

fn unavailable() -> AuthError {
    AuthError::Internal("JWT generation fence unavailable or inconsistent".into())
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct KeyMetadata {
    pub(crate) identity: String,
    pub(crate) verification_identity: String,
    pub(crate) verify_until: Option<i64>,
    pub(crate) algorithm: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RingMetadata {
    pub(crate) algorithm: String,
    pub(crate) keys: BTreeMap<String, KeyMetadata>,
}

impl KeyMetadata {
    fn same_verifier(&self, candidate: &Self) -> bool {
        self.algorithm == candidate.algorithm
            && self.identity == candidate.identity
            && self.verification_identity == candidate.verification_identity
    }
}

pub(crate) type Snapshot = BTreeMap<String, RingMetadata>;

fn valid_algorithm_snapshot(snapshot: &Snapshot) -> bool {
    snapshot.len() == JwtPurpose::ALL.len()
        && JwtPurpose::ALL.into_iter().all(|purpose| {
            let Some(ring) = snapshot.get(purpose.typ()) else {
                return false;
            };
            let mut active = ring.keys.values().filter(|key| key.verify_until.is_none());
            active
                .next()
                .is_some_and(|key| key.algorithm == ring.algorithm)
                && active.next().is_none()
                && ring.keys.values().all(|key| {
                    JwtSigningAlgorithm::ALL.into_iter().any(|algorithm| {
                        algorithm.permitted_for(purpose) && algorithm.as_str() == key.algorithm
                    })
                })
        })
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplicaGrant {
    generation: u64,
    snapshot: Snapshot,
    until_ms: i64,
}

type ReplicaGrants = BTreeMap<String, ReplicaGrant>;

/// Directional transition: preserve old verification and permit both signers
/// throughout the overlap. The operator separately budgets outgoing JWT TTL.
fn rolling_compatible(old: &Snapshot, next: &Snapshot, now_ms: i64, horizon_ms: i64) -> bool {
    let now = now_ms.saturating_sub(KEY_CLOCK_MARGIN_MS) / 1000;
    let until = horizon_ms
        .saturating_add(OVERLAP_MARGIN_MS)
        .saturating_add(999)
        / 1000;
    if old.len() != next.len() {
        return false;
    }
    for (purpose, before) in old {
        let Some(after) = next.get(purpose) else {
            return false;
        };
        // Every currently accepted old verifier remains accepted, with no
        // shortened history deadline. The outgoing signer covers overlap.
        for (kid, key) in &before.keys {
            if key.verify_until.is_some_and(|cutoff| cutoff <= now) {
                continue;
            }
            let Some(other) = after.keys.get(kid) else {
                return false;
            };
            if !key.same_verifier(other) {
                return false;
            }
            match (key.verify_until, other.verify_until) {
                (None, Some(cutoff)) if cutoff <= until => return false,
                (Some(cutoff), Some(next_cutoff)) if next_cutoff < cutoff => return false,
                _ => {}
            }
        }
        // Every new signer was already a verifier on the older holder.
        for (kid, signer) in after
            .keys
            .iter()
            .filter(|(_, key)| key.verify_until.is_none())
        {
            let Some(other) = before.keys.get(kid) else {
                return false;
            };
            if !other.same_verifier(signer)
                || other.verify_until.is_some_and(|cutoff| cutoff <= until)
            {
                return false;
            }
        }
    }
    true
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SeenKey {
    identity: String,
    ever_active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    revoked_at_ms: Option<i64>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    generation: u64,
    current: Snapshot,
    // Never delete a binding, even after its verification window ends.
    seen: BTreeMap<String, BTreeMap<String, SeenKey>>,
}

impl Ledger {
    fn contains_revoked(&self, snapshot: &Snapshot) -> bool {
        let revoked: std::collections::HashSet<&str> = self
            .seen
            .values()
            .flat_map(|keys| keys.values())
            .filter(|binding| binding.revoked_at_ms.is_some())
            .map(|binding| binding.identity.as_str())
            .collect();
        snapshot
            .values()
            .flat_map(|ring| ring.keys.values())
            .any(|key| revoked.contains(key.identity.as_str()))
    }

    fn enroll(generation: u64, current: Snapshot) -> Self {
        let seen = current
            .iter()
            .map(|(purpose, ring)| {
                let keys = ring
                    .keys
                    .iter()
                    .map(|(kid, key)| {
                        // Pre-enrollment history is not evidence of an unused signer.
                        (
                            kid.clone(),
                            SeenKey {
                                identity: key.identity.clone(),
                                ever_active: true,
                                revoked_at_ms: None,
                            },
                        )
                    })
                    .collect();
                (purpose.clone(), keys)
            })
            .collect();
        Self {
            generation,
            current,
            seen,
        }
    }

    fn advance(mut self, generation: u64, next: Snapshot, now: i64) -> Result<Self> {
        if generation <= self.generation
            || next.len() != self.current.len()
            || !valid_algorithm_snapshot(&next)
            || !valid_algorithm_snapshot(&self.current)
            || self.contains_revoked(&next)
        {
            return Err(rejected());
        }

        for (purpose, ring) in &next {
            let old = self.current.get(purpose).ok_or_else(rejected)?;
            for (kid, key) in &ring.keys {
                let previous = old.keys.get(kid);
                let seen = self.seen.get(purpose).and_then(|keys| keys.get(kid));
                match (previous, seen) {
                    (Some(before), Some(binding)) => {
                        if key.identity != binding.identity || !before.same_verifier(key) {
                            return Err(rejected());
                        }
                        match (before.verify_until, key.verify_until) {
                            (Some(cutoff), None) if binding.ever_active || cutoff <= now => {
                                return Err(rejected());
                            }
                            (Some(cutoff), Some(next_cutoff)) if next_cutoff > cutoff => {
                                return Err(rejected());
                            }
                            _ => {}
                        }
                    }
                    // A known but absent ID is a permanent tombstone.
                    (None, Some(_)) => return Err(rejected()),
                    (Some(_), None) => return Err(unavailable()),
                    (None, None) => {
                        if self
                            .seen
                            .values()
                            .flat_map(|keys| keys.values())
                            .any(|binding| binding.identity == key.identity)
                        {
                            return Err(rejected());
                        }
                    }
                }
                let binding = self
                    .seen
                    .entry(purpose.clone())
                    .or_default()
                    .entry(kid.clone())
                    .or_insert_with(|| SeenKey {
                        identity: key.identity.clone(),
                        ever_active: false,
                        revoked_at_ms: None,
                    });
                binding.ever_active |= key.verify_until.is_none();
            }
        }
        if self.seen.values().map(BTreeMap::len).sum::<usize>() > MAX_ENROLLED_KEYS {
            return Err(rejected());
        }
        self.generation = generation;
        self.current = next;
        Ok(self)
    }
}

struct FenceMac {
    identity: [u8; 32],
    state: [u8; 32],
    authority: [u8; 32],
    witness: [u8; 32],
}

impl FenceMac {
    fn new(root: &str) -> Result<Self> {
        if !crate::config::mac_root_is_valid(root) {
            return Err(rejected());
        }
        let hkdf = Hkdf::<Sha256>::new(
            Some(b"rustok/auth/jwt-generation-fence/v1"),
            root.as_bytes(),
        );
        let mut identity = [0_u8; 32];
        let mut state = [0_u8; 32];
        hkdf.expand(b"key-identity", &mut identity)
            .map_err(|_| unavailable())?;
        hkdf.expand(b"state-envelope", &mut state)
            .map_err(|_| unavailable())?;
        let mut authority = [0_u8; 32];
        hkdf.expand(b"external-authority-identity", &mut authority)
            .map_err(|_| unavailable())?;
        let mut witness = [0_u8; 32];
        hkdf.expand(b"external-authority-witness/v1", &mut witness)
            .map_err(|_| unavailable())?;
        Ok(Self {
            identity,
            state,
            authority,
            witness,
        })
    }

    fn identity(&self, digest: &[u8; 32]) -> Result<String> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.identity).map_err(|_| unavailable())?;
        mac.update(digest);
        Ok(hex::encode(mac.finalize().into_bytes()))
    }

    fn state_mac(&self, payload: &str) -> Result<Hmac<Sha256>> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.state).map_err(|_| unavailable())?;
        mac.update(payload.as_bytes());
        Ok(mac)
    }
}

/// Process-lifetime key lifecycle for explicitly unmanaged embedders.
/// Reuse the durable ledger's transition rules without granting any durable
/// or cross-replica authority. The ledger stores only keyed identities.
pub(crate) struct LocalJwtHistory(Ledger);

impl LocalJwtHistory {
    pub(crate) fn enroll(
        generation: u64,
        keys: &crate::jwt_keyring::ValidatedJwtKeyrings,
        root: &str,
    ) -> Result<Self> {
        let mac = FenceMac::new(root)?;
        let snapshot = keys.fence_snapshot(|identity| mac.identity(identity))?;
        Ok(Self(Ledger::enroll(generation, snapshot)))
    }

    pub(crate) fn advance(
        &self,
        generation: u64,
        keys: &crate::jwt_keyring::ValidatedJwtKeyrings,
        root: &str,
    ) -> Result<Self> {
        let mac = FenceMac::new(root)?;
        let snapshot = keys.fence_snapshot(|identity| mac.identity(identity))?;
        self.0
            .clone()
            .advance(generation, snapshot, chrono::Utc::now().timestamp())
            .map(Self)
    }
}

/// Auth-owned database authority. Call only from trusted deployment composition.
/// The store admits a snapshot; it does not distribute secrets or publish keys
/// into a process. No database access is added to the JWT request path.
#[derive(Clone)]
pub struct JwtGenerationFence {
    db: DatabaseConnection,
    metrics: OperationMetrics,
    clock: Arc<ClockGuard>,
    binding: Option<AuthorityBinding>,
    witness: Option<Witness>,
}

struct StoredFence {
    generation: i64,
    payload: String,
    tag: String,
    lease_until_ms: i64,
    drain_until_ms: i64,
    untracked_until_ms: i64,
    replica_grants: String,
    now_ms: i64,
    revision: i64,
}

impl StoredFence {
    fn live_grants(&self) -> Result<ReplicaGrants> {
        if self.replica_grants.len() > MAX_GRANT_BYTES {
            return Err(unavailable());
        }
        let mut grants: ReplicaGrants =
            serde_json::from_str(&self.replica_grants).map_err(|_| unavailable())?;
        if grants.len() > MAX_GRANTS
            || grants.iter().any(|(key, grant)| {
                let valid_key = key
                    .split_once(':')
                    .is_some_and(|(incarnation, generation)| {
                        uuid::Uuid::parse_str(incarnation)
                            .ok()
                            .is_some_and(|id| !id.is_nil() && id.to_string() == incarnation)
                            && generation == grant.generation.to_string()
                    });
                !valid_key
                    || !valid_algorithm_snapshot(&grant.snapshot)
                    || grant.until_ms <= 0
                    || grant.until_ms > self.lease_until_ms
                    || i64::try_from(grant.generation)
                        .ok()
                        .is_none_or(|g| g > self.generation)
            })
        {
            return Err(unavailable());
        }
        grants.retain(|_, grant| grant.until_ms > self.now_ms);
        let covered = grants
            .values()
            .map(|g| g.until_ms)
            .chain(std::iter::once(self.untracked_until_ms))
            .max()
            .unwrap_or(0);
        if self.lease_until_ms > self.now_ms && covered < self.lease_until_ms {
            return Err(unavailable());
        }
        Ok(grants)
    }

    fn is_empty(&self) -> bool {
        self.generation == 0 && self.payload.is_empty() && self.tag.is_empty()
    }

    fn ledger(&self, mac: &FenceMac) -> Result<Option<Ledger>> {
        if self.is_empty() {
            return Ok(None);
        }
        if self.generation <= 0 || self.payload.len() > MAX_LEDGER_BYTES || self.tag.len() != 64 {
            return Err(unavailable());
        }
        let tag = hex::decode(&self.tag).map_err(|_| unavailable())?;
        mac.state_mac(&self.payload)?
            .verify_slice(&tag)
            .map_err(|_| unavailable())?;
        let ledger: Ledger = serde_json::from_str(&self.payload).map_err(|_| unavailable())?;
        if i64::try_from(ledger.generation).ok() != Some(self.generation)
            || !valid_algorithm_snapshot(&ledger.current)
            || ledger.seen.values().map(BTreeMap::len).sum::<usize>() > MAX_ENROLLED_KEYS
        {
            return Err(unavailable());
        }
        Ok(Some(ledger))
    }
}

impl JwtGenerationFence {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            metrics: OperationMetrics::default(),
            clock: Arc::new(ClockGuard::new()),
            binding: None,
            witness: None,
        }
    }

    fn checked_mac(&self, root: &str) -> Result<FenceMac> {
        let mac = FenceMac::new(root)?;
        if let Some(binding) = &self.binding {
            binding.verify_mac(&mac)?;
        }
        Ok(mac)
    }

    fn statement(&self, backend: DbBackend, sql: &str, values: Vec<Value>) -> Result<Statement> {
        match &self.binding {
            Some(binding) => binding.bind_statement(backend, sql, values),
            None => Ok(Statement::from_sql_and_values(backend, sql, values)),
        }
    }

    async fn load(&self) -> Result<StoredFence> {
        self.load_at(ClockSample::now()).await
    }

    async fn load_at(&self, before: ClockSample) -> Result<StoredFence> {
        if !self.clock.healthy_at(before) {
            return Err(unavailable());
        }
        // A checked witnessed read may persist time evidence. Its existing
        // commit-outcome guard fences the witness if cancellation interrupts
        // an uncertain commit; a timeout alone grants no authority.
        let observation = before
            .read_with_deadline(async {
                match &self.witness {
                    Some(witness) => witness.read_checked(self, before).await,
                    None => self.read_on(&self.db, false, false).await,
                }
            })
            .await;
        let after = ClockSample::now();
        if !self.clock.healthy_at(after) {
            return Err(unavailable());
        }
        let stored = observation.ok_or_else(unavailable)??;
        if !self.clock.validate_db(before, after, stored.now_ms) {
            return Err(unavailable());
        }
        Ok(stored)
    }

    // Only emergency revocation may read without using the clock as an
    // expiry oracle: it never grants, removes or extends authority.
    async fn load_raw(&self) -> Result<StoredFence> {
        match &self.witness {
            Some(witness) => witness.read(self).await,
            None => self.read_on(&self.db, false, false).await,
        }
    }

    async fn read_on(
        &self,
        db: &impl ConnectionTrait,
        witnessed: bool,
        lock: bool,
    ) -> Result<StoredFence> {
        let backend = db.get_database_backend();
        let clock = match backend {
            DbBackend::Postgres => "CAST(EXTRACT(EPOCH FROM clock_timestamp()) * 1000 AS BIGINT)",
            DbBackend::Sqlite => "CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)",
            _ => return Err(unavailable()),
        };
        let revision = if witnessed {
            "witness_revision"
        } else {
            "CAST(0 AS BIGINT)"
        };
        let locking = if lock && backend == DbBackend::Postgres {
            " FOR UPDATE"
        } else {
            ""
        };
        let sql = format!(
            "SELECT generation, payload, tag, lease_until_ms, drain_until_ms, untracked_until_ms, replica_grants, {revision} AS witness_revision, {clock} AS now_ms FROM auth_jwt_generation_fence WHERE id = 1{locking}"
        );
        let statement = self.statement(backend, &sql, vec![])?;
        let row = db
            .query_one_raw(statement)
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(unavailable)?;
        let stored = StoredFence {
            generation: row.try_get("", "generation").map_err(|_| unavailable())?,
            payload: row.try_get("", "payload").map_err(|_| unavailable())?,
            tag: row.try_get("", "tag").map_err(|_| unavailable())?,
            lease_until_ms: row
                .try_get("", "lease_until_ms")
                .map_err(|_| unavailable())?,
            drain_until_ms: row
                .try_get("", "drain_until_ms")
                .map_err(|_| unavailable())?,
            untracked_until_ms: row
                .try_get("", "untracked_until_ms")
                .map_err(|_| unavailable())?,
            replica_grants: row
                .try_get("", "replica_grants")
                .map_err(|_| unavailable())?,
            now_ms: row.try_get("", "now_ms").map_err(|_| unavailable())?,
            revision: row
                .try_get("", "witness_revision")
                .map_err(|_| unavailable())?,
        };
        if stored.revision < 0
            || stored.now_ms <= 0
            || stored.lease_until_ms < 0
            || stored.drain_until_ms < 0
            || stored.untracked_until_ms < 0
            || stored.untracked_until_ms > stored.lease_until_ms
        {
            return Err(unavailable());
        }
        Ok(stored)
    }

    async fn execute_checked(&self, statement: Statement, revision: i64) -> Result<u64> {
        let before = ClockSample::now();
        if !self.clock.healthy_at(before) {
            return Err(unavailable());
        }
        // The entire CAS consumes one budget, including both pool/lock
        // acquisitions and both commits. Witnessed cancellation during
        // an uncertain commit is fenced by CommitOutcomeGuard.
        let result = before
            .read_with_deadline(async {
                match &self.witness {
                    Some(witness) => Ok(witness
                        .apply(self, statement, revision, false, Some(before))
                        .await?
                        .0),
                    None => Ok(self
                        .db
                        .execute_raw(statement)
                        .await
                        .map_err(|_| unavailable())?
                        .rows_affected()),
                }
            })
            .await;
        if !self.clock.healthy_at(ClockSample::now()) {
            return Err(unavailable());
        }
        result.ok_or_else(unavailable)?
    }

    async fn query_checked(
        &self,
        statement: Statement,
        revision: i64,
    ) -> Result<Option<QueryResult>> {
        match &self.witness {
            Some(witness) => Ok(witness
                .apply(self, statement, revision, true, None)
                .await?
                .1),
            None => self
                .db
                .query_one_raw(statement)
                .await
                .map_err(|_| unavailable()),
        }
    }

    /// Trusted operator command, not a request/tenant capability.
    /// The supplied stable root must authenticate the enrolled authority.
    /// The CAS updates only the envelope and tag, preserving all leases.
    pub async fn revoke_key(
        &self,
        root: &str,
        purpose: &str,
        kid: &str,
    ) -> Result<JwtRevocationReceipt> {
        let purpose = revocation_purpose(purpose)?;
        if !crate::jwt_keyring::valid_kid(kid) {
            return Err(rejected());
        }
        let mac = self.checked_mac(root)?;
        for _ in 0..MAX_CAS_ATTEMPTS {
            let stored = self.load_raw().await?;
            let mut ledger = stored.ledger(&mac)?.ok_or_else(rejected)?;
            let binding = ledger
                .seen
                .get_mut(purpose)
                .and_then(|keys| keys.get_mut(kid))
                .ok_or_else(rejected)?;
            if let Some(revoked_at_ms) = binding.revoked_at_ms {
                return Ok(JwtRevocationReceipt {
                    generation: ledger.generation,
                    revoked_at_ms,
                    existing_lease_until_ms: stored.lease_until_ms,
                    newly_revoked: false,
                });
            }
            binding.revoked_at_ms = Some(stored.now_ms);
            let payload = serde_json::to_string(&ledger).map_err(|_| unavailable())?;
            // Reserve enough envelope headroom for every possible revocation
            // in admission; an emergency command must not prune identities.
            if payload.len() > MAX_LEDGER_BYTES {
                return Err(unavailable());
            }
            let tag = hex::encode(mac.state_mac(&payload)?.finalize().into_bytes());
            let backend = self.db.get_database_backend();
            // Lease-only writes do not modify the authenticated envelope.
            // Compare its tag, not the lease registry, and return the horizon
            // from the updated row. This serializes with concurrent grants
            // without repeatedly losing to ordinary renewal traffic.
            let sql = match backend {
                DbBackend::Postgres => {
                    "UPDATE auth_jwt_generation_fence SET payload = $1, tag = $2 WHERE id = 1 AND generation = $3 AND tag = $4 RETURNING lease_until_ms"
                }
                DbBackend::Sqlite => {
                    "UPDATE auth_jwt_generation_fence SET payload = ?1, tag = ?2 WHERE id = 1 AND generation = ?3 AND tag = ?4 RETURNING lease_until_ms"
                }
                _ => return Err(unavailable()),
            };
            let updated = self
                .query_checked(
                    self.statement(
                        backend,
                        sql,
                        vec![
                            payload.into(),
                            tag.into(),
                            stored.generation.into(),
                            stored.tag.into(),
                        ],
                    )?,
                    stored.revision,
                )
                .await?;
            if let Some(row) = updated {
                let existing_lease_until_ms: i64 = row
                    .try_get("", "lease_until_ms")
                    .map_err(|_| unavailable())?;
                tracing::warn!(
                    generation = ledger.generation,
                    "JWT emergency key revocation committed"
                );
                return Ok(JwtRevocationReceipt {
                    generation: ledger.generation,
                    revoked_at_ms: stored.now_ms,
                    existing_lease_until_ms,
                    newly_revoked: true,
                });
            }
        }
        Err(unavailable())
    }

    /// Renew only the exact local generation. A grant is bounded from before
    /// DB IO; an expired/delayed grant cannot revive a local deadline.
    pub async fn renew(&self, publisher: &JwtKeyringPublisher) -> Result<bool> {
        let result = self.renew_inner(publisher).await;
        if self.clock.faulted() {
            publisher.fence_clock()?;
        }
        self.metrics.record(
            "renew",
            match &result {
                Ok(true) => "granted",
                Ok(false) => "denied",
                Err(_) => "error",
            },
        );
        result
    }

    async fn renew_inner(&self, publisher: &JwtKeyringPublisher) -> Result<bool> {
        if !publisher.clock_healthy()? {
            return Err(unavailable());
        }
        let mac = self.checked_mac(publisher.lease_root())?;
        let (generation, snapshot) = publisher.lease_metadata(|identity| mac.identity(identity))?;
        let Some(deadline) = self
            .grant(publisher, generation, snapshot, &mac, true)
            .await?
        else {
            return Ok(false);
        };
        publisher.install_lease(generation, deadline)
    }

    /// Obtain a grant for the exact admitted candidate before exchanging
    /// local keys and lease in a single write-fenced operation.
    pub async fn activate(
        &self,
        publisher: &JwtKeyringPublisher,
        generation: u64,
        candidate: AuthConfig,
    ) -> Result<bool> {
        let result = self.activate_inner(publisher, generation, candidate).await;
        if self.clock.faulted() {
            publisher.fence_clock()?;
        }
        self.metrics.record(
            "activate",
            match &result {
                Ok(true) => "applied",
                Ok(false) => "denied",
                Err(_) => "error",
            },
        );
        result
    }

    async fn activate_inner(
        &self,
        publisher: &JwtKeyringPublisher,
        generation: u64,
        candidate: AuthConfig,
    ) -> Result<bool> {
        if !publisher.clock_healthy()? {
            return Err(unavailable());
        }
        if !publisher.accepts_grant_candidate(generation, &candidate)? {
            return Err(rejected());
        }
        crate::validate_auth_config(&candidate)?;
        let mac = self.checked_mac(candidate.secret())?;
        let snapshot = candidate.fence_snapshot(|identity| mac.identity(identity))?;
        let Some(deadline) = self
            .grant(publisher, generation, snapshot, &mac, false)
            .await?
        else {
            return Ok(false);
        };
        if !publisher.publish_granted(generation, candidate, deadline)? {
            return Ok(false);
        }
        // Only after the local write fence has drained old crypto and
        // installed the new generation may this incarnation ACK replacement.
        let started = Instant::now();
        let ack = self.acknowledge(publisher, generation, &mac).await;
        self.metrics.record_ack(
            started.elapsed(),
            match &ack {
                Ok(true) => "complete",
                Ok(false) => "deferred",
                Err(_) => "error",
            },
        );
        ack?;
        Ok(true)
    }

    /// Remove only grants of this incarnation that can no longer be used.
    /// Generation is monotonic under the local write fence; even a delayed
    /// renewal cannot reinstall an older grant after this ACK.
    async fn acknowledge(
        &self,
        publisher: &JwtKeyringPublisher,
        applied: u64,
        mac: &FenceMac,
    ) -> Result<bool> {
        let prefix = format!("{}:", publisher.incarnation());
        for _ in 0..MAX_CAS_ATTEMPTS {
            let stored = self.load().await?;
            // Validate the durable envelope before modifying its grant registry.
            let _ = stored.ledger(mac)?;
            let mut grants = stored.live_grants()?;
            let before = grants.len();
            grants.retain(|key, grant| !key.starts_with(&prefix) || grant.generation >= applied);
            if grants.len() == before {
                return Ok(true);
            }
            let horizon = grants
                .values()
                .map(|grant| grant.until_ms)
                .chain(std::iter::once(stored.untracked_until_ms))
                .max()
                .unwrap_or(0);
            let encoded = serde_json::to_string(&grants).map_err(|_| unavailable())?;
            let backend = self.db.get_database_backend();
            let sql = match backend {
                DbBackend::Postgres => {
                    "UPDATE auth_jwt_generation_fence SET lease_until_ms = $1, replica_grants = $2 WHERE id = 1 AND generation = $3 AND tag = $4 AND drain_until_ms = $5 AND lease_until_ms = $6 AND replica_grants = $7"
                }
                DbBackend::Sqlite => {
                    "UPDATE auth_jwt_generation_fence SET lease_until_ms = ?1, replica_grants = ?2 WHERE id = 1 AND generation = ?3 AND tag = ?4 AND drain_until_ms = ?5 AND lease_until_ms = ?6 AND replica_grants = ?7"
                }
                _ => return Err(unavailable()),
            };
            let updated = self
                .execute_checked(
                    self.statement(
                        backend,
                        sql,
                        vec![
                            horizon.into(),
                            encoded.into(),
                            stored.generation.into(),
                            stored.tag.into(),
                            stored.drain_until_ms.into(),
                            stored.lease_until_ms.into(),
                            stored.replica_grants.into(),
                        ],
                    )?,
                    stored.revision,
                )
                .await?;
            if updated == 1 {
                return Ok(true);
            }
        }
        // Contention does not invalidate the installed lease. Renewal will
        // retry the ACK; until then the old grant conservatively remains.
        Ok(false)
    }

    async fn grant(
        &self,
        publisher: &JwtKeyringPublisher,
        generation: u64,
        snapshot: Snapshot,
        mac: &FenceMac,
        already_applied: bool,
    ) -> Result<Option<LeaseDeadline>> {
        let generation_sql = i64::try_from(generation).map_err(|_| rejected())?;
        if generation_sql <= 0 {
            return Err(rejected());
        }
        let key = format!("{}:{generation}", publisher.incarnation());
        for _ in 0..MAX_CAS_ATTEMPTS {
            let started = ClockSample::now();
            let stored = self.load_at(started).await?;
            let ledger = stored.ledger(mac)?;
            if ledger
                .as_ref()
                .is_some_and(|ledger| ledger.contains_revoked(&snapshot))
            {
                if already_applied {
                    publisher.fence_revoked_generation(generation)?;
                }
                self.metrics.record("grant", "revoked");
                return Ok(None);
            }
            let admitted = ledger.as_ref().is_some_and(|ledger| {
                generation == ledger.generation && snapshot == ledger.current
            });
            if !admitted {
                self.metrics.record("grant", "not_admitted");
                return Ok(None);
            }
            if stored.drain_until_ms > stored.now_ms {
                self.metrics.record("grant", "draining");
                return Ok(None);
            }
            let mut grants = stored.live_grants()?;
            if already_applied {
                // Renewal observes the locally installed generation, so it
                // can retry an ACK lost to CAS contention during activation.
                let prefix = format!("{}:", publisher.incarnation());
                grants.retain(|key, grant| {
                    !key.starts_with(&prefix) || grant.generation >= generation
                });
            }
            if !grants.contains_key(&key) && grants.len() >= MAX_GRANTS {
                self.metrics.record("grant", "capacity");
                return Ok(None);
            }
            let until = stored
                .now_ms
                .checked_add(DB_LEASE_MS)
                .ok_or_else(unavailable)?;
            let until = if let Some(previous) = grants.get(&key) {
                if previous.snapshot != snapshot || previous.generation != generation {
                    return Err(unavailable());
                }
                until.max(previous.until_ms)
            } else {
                until
            };
            grants.insert(
                key.clone(),
                ReplicaGrant {
                    generation,
                    snapshot: snapshot.clone(),
                    until_ms: until,
                },
            );
            let encoded = serde_json::to_string(&grants).map_err(|_| unavailable())?;
            if encoded.len() > MAX_GRANT_BYTES {
                self.metrics.record("grant", "capacity");
                return Ok(None);
            }
            let horizon = grants
                .values()
                .map(|grant| grant.until_ms)
                .chain(std::iter::once(stored.untracked_until_ms))
                .max()
                .unwrap_or(0);
            let backend = self.db.get_database_backend();
            let sql = match backend {
                DbBackend::Postgres => {
                    "UPDATE auth_jwt_generation_fence SET lease_until_ms = $1, replica_grants = $2 WHERE id = 1 AND generation = $3 AND tag = $4 AND drain_until_ms = $5 AND lease_until_ms = $6 AND replica_grants = $7"
                }
                DbBackend::Sqlite => {
                    "UPDATE auth_jwt_generation_fence SET lease_until_ms = ?1, replica_grants = ?2 WHERE id = 1 AND generation = ?3 AND tag = ?4 AND drain_until_ms = ?5 AND lease_until_ms = ?6 AND replica_grants = ?7"
                }
                _ => return Err(unavailable()),
            };
            let updated = self
                .execute_checked(
                    self.statement(
                        backend,
                        sql,
                        vec![
                            horizon.into(),
                            encoded.into(),
                            generation_sql.into(),
                            stored.tag.into(),
                            stored.drain_until_ms.into(),
                            stored.lease_until_ms.into(),
                            stored.replica_grants.into(),
                        ],
                    )?,
                    stored.revision,
                )
                .await?;
            if updated == 1 {
                if !self.clock.healthy_at(ClockSample::now()) {
                    return Err(unavailable());
                }
                let deadline = LeaseDeadline::new(started, LOCAL_LEASE, self.clock.clone())
                    .ok_or_else(unavailable)?;
                return Ok(Some(match &self.witness {
                    Some(witness) => deadline.with_witness_fault(witness.fault.clone()),
                    None => deadline,
                }));
            }
        }
        self.metrics.record("grant", "contention");
        Ok(None)
    }

    /// Admit before local publication. Same generation is idempotent only for
    /// the same canonical snapshot, including exact verifier identities and cutoffs.
    pub async fn admit(&self, generation: u64, candidate: &AuthConfig) -> Result<JwtAdmission> {
        let result = self.admit_inner(generation, candidate).await;
        self.metrics.record(
            "admit",
            match &result {
                Ok(JwtAdmission::Admitted) => "admitted",
                Ok(JwtAdmission::Draining) => "draining",
                Ok(JwtAdmission::AwaitingReplicas) => "awaiting_replicas",
                Err(AuthError::Validation(_)) => "rejected",
                Err(_) => "error",
            },
        );
        result
    }

    async fn admit_inner(&self, generation: u64, candidate: &AuthConfig) -> Result<JwtAdmission> {
        let generation_sql = i64::try_from(generation).map_err(|_| rejected())?;
        if generation_sql <= 0 {
            return Err(rejected());
        }
        crate::validate_auth_config(candidate)?;
        let mac = self.checked_mac(candidate.secret())?;
        let snapshot = candidate.fence_snapshot(|identity| mac.identity(identity))?;
        for _ in 0..MAX_CAS_ATTEMPTS {
            let stored = self.load().await?;
            let previous = stored.ledger(&mac)?;
            let grants = stored.live_grants()?;
            let horizon = stored
                .lease_until_ms
                .max(stored.now_ms.saturating_add(DB_LEASE_MS));
            if previous
                .as_ref()
                .is_some_and(|ledger| ledger.contains_revoked(&snapshot))
            {
                return Err(rejected());
            }
            let rolling = stored.drain_until_ms <= stored.now_ms
                && previous.as_ref().is_some_and(|ledger| {
                    !ledger.contains_revoked(&ledger.current)
                        && !grants
                            .values()
                            .any(|grant| ledger.contains_revoked(&grant.snapshot))
                        && rolling_compatible(&ledger.current, &snapshot, stored.now_ms, horizon)
                });
            let next = match previous {
                None => Ledger::enroll(generation, snapshot.clone()),
                Some(ledger) if generation == ledger.generation => {
                    return if snapshot == ledger.current {
                        Ok(JwtAdmission::Admitted)
                    } else {
                        Err(rejected())
                    };
                }
                Some(ledger) => ledger.advance(
                    generation,
                    snapshot.clone(),
                    stored.now_ms.saturating_add(KEY_CLOCK_MARGIN_MS) / 1000,
                )?,
            };
            // Reject an oversized ledger before closing renewal. A candidate
            // that cannot be persisted must not start an avoidable drain.
            let payload = serde_json::to_string(&next).map_err(|_| unavailable())?;
            // Each missing timestamp could grow the envelope by at most
            // 40 bytes (field name, separator and signed i64 value).
            let remaining_revocations = next
                .seen
                .values()
                .flat_map(|keys| keys.values())
                .filter(|binding| binding.revoked_at_ms.is_none())
                .count();
            if payload
                .len()
                .saturating_add(remaining_revocations.saturating_mul(40))
                > MAX_LEDGER_BYTES
            {
                return Err(rejected());
            }
            if rolling {
                // Every outstanding grant is an acknowledgement of the actual
                // verifier set. Older incompatible grants must expire before
                // promotion; do not drain the compatible current generation.
                if stored.untracked_until_ms > stored.now_ms
                    || grants.values().any(|grant| {
                        !rolling_compatible(
                            &grant.snapshot,
                            &snapshot,
                            stored.now_ms,
                            grant.until_ms,
                        )
                    })
                {
                    return Ok(JwtAdmission::AwaitingReplicas);
                }
            } else if stored.lease_until_ms > stored.now_ms {
                if stored.drain_until_ms > stored.now_ms {
                    return Ok(JwtAdmission::Draining);
                }
                let until = stored
                    .now_ms
                    .checked_add(DRAIN_MS)
                    .ok_or_else(unavailable)?;
                let backend = self.db.get_database_backend();
                let sql = match backend {
                    DbBackend::Postgres => {
                        "UPDATE auth_jwt_generation_fence SET drain_until_ms = $1 WHERE id = 1 AND generation = $2 AND tag = $3 AND drain_until_ms = $4"
                    }
                    DbBackend::Sqlite => {
                        "UPDATE auth_jwt_generation_fence SET drain_until_ms = ?1 WHERE id = 1 AND generation = ?2 AND tag = ?3 AND drain_until_ms = ?4"
                    }
                    _ => return Err(unavailable()),
                };
                let updated = self
                    .execute_checked(
                        self.statement(
                            backend,
                            sql,
                            vec![
                                until.into(),
                                stored.generation.into(),
                                stored.tag.into(),
                                stored.drain_until_ms.into(),
                            ],
                        )?,
                        stored.revision,
                    )
                    .await?;
                if updated == 1 {
                    return Ok(JwtAdmission::Draining);
                }
                continue;
            }
            let tag = hex::encode(mac.state_mac(&payload)?.finalize().into_bytes());
            let encoded = serde_json::to_string(&grants).map_err(|_| unavailable())?;
            let retained_horizon = if rolling { stored.lease_until_ms } else { 0 };
            let backend = self.db.get_database_backend();
            let sql = match backend {
                DbBackend::Postgres => {
                    "UPDATE auth_jwt_generation_fence SET generation = $1, payload = $2, tag = $3, lease_until_ms = $4, drain_until_ms = 0, untracked_until_ms = 0, replica_grants = $5 WHERE id = 1 AND generation = $6 AND tag = $7 AND lease_until_ms = $8 AND drain_until_ms = $9 AND replica_grants = $10"
                }
                DbBackend::Sqlite => {
                    "UPDATE auth_jwt_generation_fence SET generation = ?1, payload = ?2, tag = ?3, lease_until_ms = ?4, drain_until_ms = 0, untracked_until_ms = 0, replica_grants = ?5 WHERE id = 1 AND generation = ?6 AND tag = ?7 AND lease_until_ms = ?8 AND drain_until_ms = ?9 AND replica_grants = ?10"
                }
                _ => return Err(unavailable()),
            };
            let updated = self
                .execute_checked(
                    self.statement(
                        backend,
                        sql,
                        vec![
                            generation_sql.into(),
                            payload.into(),
                            tag.into(),
                            retained_horizon.into(),
                            encoded.into(),
                            stored.generation.into(),
                            stored.tag.into(),
                            stored.lease_until_ms.into(),
                            stored.drain_until_ms.into(),
                            stored.replica_grants.into(),
                        ],
                    )?,
                    stored.revision,
                )
                .await?;
            if updated == 1 {
                return Ok(JwtAdmission::Admitted);
            }
        }
        Err(unavailable())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::Database;
    use sea_orm_migration::SchemaManager;

    pub(super) const ROOT: &str = "stable-host-root-for-fence-tests-only-32bytes";
    #[test]
    fn fence_mac_rejects_invalid_independent_root() {
        let pair = rustok_test_utils::jwt::RsaKeyPairFixture::generate().unwrap();
        for root in ["short", pair.public_pem(), pair.private_pem()] {
            assert!(FenceMac::new(root).is_err());
        }
        assert!(FenceMac::new(ROOT).is_ok());
    }

    use rustok_test_utils::jwt::{JwtKeyringFixture, RsaKeyPairFixture};

    /// Fresh key identities per isolated ledger, reused only within that test.
    pub(super) struct FenceKeys {
        rings: JwtKeyringFixture,
        pub(super) next: RsaKeyPairFixture,
        third: RsaKeyPairFixture,
    }

    impl FenceKeys {
        pub(super) fn generate() -> Self {
            Self {
                rings: JwtKeyringFixture::generate().unwrap(),
                next: RsaKeyPairFixture::generate().unwrap(),
                third: RsaKeyPairFixture::generate().unwrap(),
            }
        }

        pub(super) fn old(&self) -> &RsaKeyPairFixture {
            &self.rings.access
        }

        pub(super) fn config(
            &self,
            root: &str,
            kid: &str,
            pair: &RsaKeyPairFixture,
            history: Option<(&str, &RsaKeyPairFixture, i64)>,
        ) -> AuthConfig {
            let doc = self.rings.document_with_access(1, kid, pair, history);
            crate::build_auth_config_from_document(
                root.to_string(),
                900,
                Default::default(),
                doc.to_string().as_bytes(),
            )
            .unwrap()
            .1
        }
    }

    #[test]
    fn durable_snapshot_rejects_unsupported_and_inconsistent_algorithm_metadata() {
        let keys = FenceKeys::generate();
        let config = keys.config(
            ROOT,
            "old",
            keys.old(),
            Some(("new", &keys.next, 4_000_000_000)),
        );
        let mac = FenceMac::new(ROOT).unwrap();
        let snapshot = config
            .fence_snapshot(|identity| mac.identity(identity))
            .unwrap();
        assert!(valid_algorithm_snapshot(&snapshot));

        let mut ring_marker = snapshot.clone();
        ring_marker.get_mut("JWT").unwrap().algorithm = "HS256".to_string();
        assert!(!valid_algorithm_snapshot(&ring_marker));

        let mut key_marker = snapshot;
        key_marker
            .get_mut("JWT")
            .unwrap()
            .keys
            .get_mut("new")
            .unwrap()
            .algorithm = "HS256".to_string();
        assert!(!valid_algorithm_snapshot(&key_marker));
    }

    #[test]
    fn mixed_algorithm_rolling_overlap_requires_staging_and_keeps_retirement_terminal() {
        let keys = FenceKeys::generate();
        let now = chrono::Utc::now().timestamp();
        let until = now + 3600;
        let ec = crate::jwt_keyring::es256_test_access("next-ec");
        let mut staged = keys.rings.document(2);
        staged["access"]["keyring"]["verification_keys"] = serde_json::json!([{
            "kid": "next-ec", "material": ec["public_key_pem"], "algorithm": "ES256", "verify_until": until,
        }]);
        let mut switched = keys.rings.document(3);
        switched["access"] = ec;
        switched["access"]["keyring"]["verification_keys"] = serde_json::json!([{
            "kid": "access", "material": keys.rings.access.public_pem(), "verify_until": until,
        }]);

        let mac = FenceMac::new(ROOT).unwrap();
        let prepare = |doc: &serde_json::Value| {
            crate::build_auth_config_from_document(
                ROOT.to_string(),
                900,
                Default::default(),
                doc.to_string().as_bytes(),
            )
            .unwrap()
            .1
            .fence_snapshot(|identity| mac.identity(identity))
            .unwrap()
        };
        let initial = prepare(&keys.rings.document(1));
        let staged = prepare(&staged);
        let switched = prepare(&switched);
        assert!(!rolling_compatible(
            &initial,
            &switched,
            now * 1000,
            (now + 10) * 1000
        ));
        assert!(rolling_compatible(
            &staged,
            &switched,
            now * 1000,
            (now + 10) * 1000
        ));
        let ledger = Ledger::enroll(1, initial.clone())
            .advance(2, staged, now)
            .unwrap()
            .advance(3, switched, now)
            .unwrap();
        assert_eq!(ledger.current["JWT"].algorithm, "ES256");
        assert_eq!(ledger.current["JWT"].keys["access"].algorithm, "RS256");
        assert!(ledger.advance(4, initial, now).is_err());
    }

    #[test]
    fn durable_key_metadata_requires_an_explicit_algorithm() {
        let old =
            r#"{"identity":"material","verification_identity":"verifier","verify_until":null}"#;
        assert!(serde_json::from_str::<KeyMetadata>(old).is_err());
        let null = r#"{"identity":"material","verification_identity":"verifier","verify_until":null,"algorithm":null}"#;
        assert!(serde_json::from_str::<KeyMetadata>(null).is_err());
        let canonical = r#"{"identity":"material","verification_identity":"verifier","verify_until":null,"algorithm":"RS256"}"#;
        let key: KeyMetadata = serde_json::from_str(canonical).unwrap();
        assert_eq!(key.algorithm, RS256_ALGORITHM_MARKER);
        assert_eq!(serde_json::to_string(&key).unwrap(), canonical);
        let mut different = key.clone();
        different.algorithm = "HS256".to_string();
        assert!(!key.same_verifier(&different));
    }

    #[test]
    fn prepared_snapshot_records_only_rs256_metadata() {
        let keys = FenceKeys::generate();
        let cfg = keys.config(
            ROOT,
            "old",
            keys.old(),
            Some(("new", &keys.next, 4_000_000_000)),
        );
        let mac = FenceMac::new(ROOT).unwrap();
        let snapshot = cfg
            .fence_snapshot(|identity| mac.identity(identity))
            .unwrap();
        let ring = snapshot.get("JWT").unwrap();
        assert_eq!(ring.keys.len(), 2);
        assert_eq!(snapshot.len(), 4);
        let identities: std::collections::HashSet<_> = snapshot
            .values()
            .flat_map(|ring| ring.keys.values().map(|key| key.identity.as_str()))
            .collect();
        assert_eq!(identities.len(), 5);
        assert!(snapshot.values().all(|ring| {
            ring.algorithm == RS256_ALGORITHM_MARKER
                && ring
                    .keys
                    .values()
                    .all(|key| key.algorithm == RS256_ALGORITHM_MARKER)
        }));
        let serialized = serde_json::to_string(&snapshot).unwrap();
        let decoded: Snapshot = serde_json::from_str(&serialized).unwrap();
        assert!(snapshot == decoded);
    }

    pub(super) async fn database() -> DatabaseConnection {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        for migration in crate::migrations::jwt_fence_migrations() {
            migration.up(&SchemaManager::new(&db)).await.unwrap();
        }
        db
    }

    #[tokio::test]
    async fn jwt_schema_fresh_install_and_unused_rollback_preserve_empty_contract() {
        let db = database().await;
        let manager = SchemaManager::new(&db);
        let check_empty = || async {
            let fence = JwtGenerationFence::new(db.clone());
            let stored = fence.load().await.unwrap();
            assert!(stored.is_empty());
            assert_eq!(stored.lease_until_ms, 0);
            assert_eq!(stored.drain_until_ms, 0);
            assert_eq!(stored.untracked_until_ms, 0);
            assert_eq!(stored.replica_grants, "{}");
            assert!(stored.live_grants().unwrap().is_empty());
        };
        check_empty().await;
        for migration in crate::migrations::jwt_fence_migrations().into_iter().rev() {
            migration.down(&manager).await.unwrap();
        }
        assert!(
            !manager
                .has_table("auth_jwt_generation_fence")
                .await
                .unwrap()
        );
        for migration in crate::migrations::jwt_fence_migrations() {
            migration.up(&manager).await.unwrap();
        }
        check_empty().await;
        assert!(db.execute_unprepared(
            "INSERT INTO auth_jwt_generation_fence (id, generation, payload, tag) VALUES (2, 0, '', '')",
        ).await.is_err());
        assert!(
            db.execute_unprepared(
                "UPDATE auth_jwt_generation_fence SET generation = -1 WHERE id = 1",
            )
            .await
            .is_err()
        );
        assert!(
            db.execute_unprepared(
                "UPDATE auth_jwt_generation_fence SET generation = 1 WHERE id = 1",
            )
            .await
            .is_err()
        );
        for column in ["lease_until_ms", "drain_until_ms", "untracked_until_ms"] {
            assert!(
                db.execute_unprepared(&format!(
                    "UPDATE auth_jwt_generation_fence SET {column} = -1 WHERE id = 1",
                ))
                .await
                .is_err()
            );
        }
        check_empty().await;
    }

    #[tokio::test]
    async fn jwt_schema_rollback_refuses_enrollment() {
        let keys = FenceKeys::generate();
        let first = keys.config(ROOT, "old", keys.old(), None);
        let enrolled_db = database().await;
        let enrolled = JwtGenerationFence::new(enrolled_db.clone());
        assert_eq!(
            enrolled.admit(1, &first).await.unwrap(),
            JwtAdmission::Admitted
        );
        let before = enrolled.load().await.unwrap();
        let last = crate::migrations::jwt_fence_migrations().pop().unwrap();
        assert!(last.down(&SchemaManager::new(&enrolled_db)).await.is_err());
        let after = enrolled.load().await.unwrap();
        assert_eq!(before.generation, after.generation);
        assert_eq!(before.payload, after.payload);
        assert_eq!(before.tag, after.tag);
        assert_eq!(before.replica_grants, after.replica_grants);
    }

    #[tokio::test]
    async fn emergency_revocation_fences_current_and_stale_replicas_without_file_change() {
        let keys = FenceKeys::generate();
        use crate::{decode_access_token, encode_access_token};
        use rustok_core::UserRole;
        use uuid::Uuid;
        let db = database().await;
        let fence = JwtGenerationFence::new(db.clone());
        let until = chrono::Utc::now().timestamp() + 3600;
        let first = keys.config(ROOT, "old", keys.old(), None);
        let staged = keys.config(ROOT, "old", keys.old(), Some(("new", &keys.next, until)));
        let clean = keys.config(ROOT, "new", &keys.next, None);
        assert!(fence.revoke_key(ROOT, "access", "old").await.is_err());
        assert_eq!(
            fence.admit(1, &first).await.unwrap(),
            JwtAdmission::Admitted
        );
        let (live_a, a) = first.clone().into_cluster_jwt(1).unwrap();
        let (live_b, b) = first.into_cluster_jwt(1).unwrap();
        assert!(fence.renew(&a).await.unwrap());
        assert!(fence.renew(&b).await.unwrap());
        assert_eq!(
            fence.admit(2, &staged).await.unwrap(),
            JwtAdmission::Admitted
        );
        assert!(fence.activate(&a, 2, staged.clone()).await.unwrap());
        let issue = |cfg: &AuthConfig| {
            encode_access_token(
                cfg,
                Uuid::new_v4(),
                Uuid::new_v4(),
                UserRole::Customer,
                Uuid::new_v4(),
            )
        };
        let token = issue(&live_a).unwrap();
        assert!(decode_access_token(&live_b, &token).is_ok());
        assert!(fence.revoke_key(ROOT, "access", "missing").await.is_err());
        assert!(fence.revoke_key(ROOT, "unknown", "old").await.is_err());
        assert!(
            fence
                .revoke_key(
                    "wrong-host-root-for-emergency-tests-32bytes",
                    "access",
                    "old"
                )
                .await
                .is_err()
        );
        let receipt = fence.revoke_key(ROOT, "access", "old").await.unwrap();
        assert!(receipt.newly_revoked);
        assert_eq!(receipt.generation, 2);
        let reopened = JwtGenerationFence::new(db.clone());
        let repeat = reopened.revoke_key(ROOT, "access", "old").await.unwrap();
        assert!(!repeat.newly_revoked);
        assert_eq!(receipt.revoked_at_ms, repeat.revoked_at_ms);
        assert!(reopened.admit(2, &staged).await.is_err());
        assert!(!reopened.renew(&a).await.unwrap());
        assert!(!reopened.renew(&b).await.unwrap());
        assert!(issue(&live_a).is_err());
        assert!(decode_access_token(&live_b, &token).is_err());
        assert!(!a.lease_readiness().unwrap().is_ready());
        let deadline =
            LeaseDeadline::new(ClockSample::now(), LOCAL_LEASE, fence.clock.clone()).unwrap();
        assert!(!a.install_lease(2, deadline).unwrap());
        assert_eq!(
            reopened.admit(3, &clean).await.unwrap(),
            JwtAdmission::Draining
        );
        db.execute_unprepared("UPDATE auth_jwt_generation_fence SET lease_until_ms = 0, replica_grants = '{}' WHERE id = 1")
            .await.unwrap();
        assert_eq!(
            reopened.admit(3, &clean).await.unwrap(),
            JwtAdmission::Admitted
        );
        assert!(reopened.activate(&a, 3, clean.clone()).await.unwrap());
        assert!(issue(&live_a).is_ok());
        assert!(decode_access_token(&live_a, &token).is_err());
        assert!(!reopened.renew(&b).await.unwrap());
        assert!(
            reopened
                .admit(4, &keys.config(ROOT, "renamed", keys.old(), None))
                .await
                .is_err()
        );
        assert!(reopened.admit(4, &staged).await.is_err());
    }

    #[tokio::test]
    async fn emergency_revocation_serializes_with_renewal_and_reports_horizon() {
        let keys = FenceKeys::generate();
        let db = database().await;
        let fence = JwtGenerationFence::new(db.clone());
        let other = JwtGenerationFence::new(db);
        let first = keys.config(ROOT, "old", keys.old(), None);
        assert_eq!(
            fence.admit(1, &first).await.unwrap(),
            JwtAdmission::Admitted
        );
        let (_, publisher) = first.into_cluster_jwt(1).unwrap();
        let (renewal, revoked) = tokio::join!(
            fence.renew(&publisher),
            other.revoke_key(ROOT, "access", "old"),
        );
        let _ = renewal.unwrap();
        let receipt = revoked.unwrap();
        assert!(receipt.newly_revoked);
        assert_eq!(
            receipt.existing_lease_until_ms,
            fence.load().await.unwrap().lease_until_ms
        );
        assert!(!fence.renew(&publisher).await.unwrap());
        assert!(!publisher.lease_readiness().unwrap().is_ready());
    }

    #[tokio::test]
    async fn emergency_revocation_of_history_requires_removal_before_renewal() {
        let keys = FenceKeys::generate();
        let db = database().await;
        let fence = JwtGenerationFence::new(db.clone());
        let until = chrono::Utc::now().timestamp() + 3600;
        let first = keys.config(ROOT, "new", &keys.next, Some(("old", keys.old(), until)));
        assert_eq!(
            fence.admit(1, &first).await.unwrap(),
            JwtAdmission::Admitted
        );
        let (_, publisher) = first.clone().into_cluster_jwt(1).unwrap();
        assert!(fence.renew(&publisher).await.unwrap());
        assert!(
            fence
                .revoke_key(ROOT, "access", "old")
                .await
                .unwrap()
                .newly_revoked
        );
        assert!(!fence.renew(&publisher).await.unwrap());
        assert!(!publisher.lease_readiness().unwrap().is_ready());
        assert!(fence.admit(2, &first).await.is_err());
        let clean = keys.config(ROOT, "new", &keys.next, None);
        assert_eq!(
            fence.admit(2, &clean).await.unwrap(),
            JwtAdmission::Draining
        );
        db.execute_unprepared("UPDATE auth_jwt_generation_fence SET lease_until_ms = 0, replica_grants = '{}' WHERE id = 1")
            .await.unwrap();
        assert_eq!(
            fence.admit(2, &clean).await.unwrap(),
            JwtAdmission::Admitted
        );
        assert!(fence.activate(&publisher, 2, clean).await.unwrap());
        assert!(publisher.lease_readiness().unwrap().is_ready());
        assert!(fence.admit(3, &first).await.is_err());
    }

    #[tokio::test]
    async fn rolling_stage_and_promotion_wait_for_old_replica_grants() {
        let keys = FenceKeys::generate();
        use crate::{decode_access_token, encode_access_token};
        use rustok_core::UserRole;
        use uuid::Uuid;
        let db = database().await;
        let fence = JwtGenerationFence::new(db.clone());
        let until = chrono::Utc::now().timestamp() + 3600;
        let first = keys.config(ROOT, "old", keys.old(), None);
        let staged = keys.config(ROOT, "old", keys.old(), Some(("new", &keys.next, until)));
        let promoted = keys.config(ROOT, "new", &keys.next, Some(("old", keys.old(), until)));
        assert_eq!(
            fence.admit(1, &first).await.unwrap(),
            JwtAdmission::Admitted
        );
        let (live_a, a) = first.clone().into_cluster_jwt(1).unwrap();
        let (live_b, b) = first.into_cluster_jwt(1).unwrap();
        assert_ne!(a.incarnation(), b.incarnation());
        assert!(fence.renew(&a).await.unwrap());
        assert!(fence.renew(&b).await.unwrap());
        let issue = |cfg: &AuthConfig| {
            encode_access_token(
                cfg,
                Uuid::new_v4(),
                Uuid::new_v4(),
                UserRole::Customer,
                Uuid::new_v4(),
            )
            .unwrap()
        };
        let old = issue(&live_a);
        assert_eq!(
            fence.admit(2, &staged).await.unwrap(),
            JwtAdmission::Admitted
        );
        assert!(fence.activate(&a, 2, staged.clone()).await.unwrap());
        assert!(decode_access_token(&live_b, &issue(&live_a)).is_ok());
        assert!(!fence.renew(&b).await.unwrap());
        assert_eq!(
            fence.admit(3, &promoted).await.unwrap(),
            JwtAdmission::AwaitingReplicas
        );
        assert!(fence.renew(&a).await.unwrap());
        assert!(fence.activate(&b, 2, staged).await.unwrap());
        // Both incarnations have now applied the staged verifier set.
        // The post-publication ACK removed only their own previous grants.
        let stored = fence.load().await.unwrap();
        let grants = stored.live_grants().unwrap();
        assert_eq!(grants.len(), 2);
        assert!(grants.values().all(|grant| grant.generation == 2));
        assert_eq!(
            fence.admit(3, &promoted).await.unwrap(),
            JwtAdmission::Admitted
        );
        assert!(fence.activate(&a, 3, promoted.clone()).await.unwrap());
        let fresh = issue(&live_a);
        assert_eq!(
            jsonwebtoken::decode_header(&fresh).unwrap().kid.as_deref(),
            Some("new")
        );
        assert!(decode_access_token(&live_b, &fresh).is_ok());
        assert!(decode_access_token(&live_a, &issue(&live_b)).is_ok());
        assert!(decode_access_token(&live_a, &old).is_ok());
        assert!(fence.activate(&b, 3, promoted).await.unwrap());
        assert!(decode_access_token(&live_b, &fresh).is_ok());
    }

    #[tokio::test]
    async fn incompatible_policy_or_unmanaged_runtime_never_reserves_candidate_grant() {
        let keys = FenceKeys::generate();
        let fence = JwtGenerationFence::new(database().await);
        let until = chrono::Utc::now().timestamp() + 3600;
        let first = keys.config(ROOT, "old", keys.old(), None);
        let staged = keys.config(ROOT, "old", keys.old(), Some(("new", &keys.next, until)));
        assert_eq!(
            fence.admit(1, &first).await.unwrap(),
            JwtAdmission::Admitted
        );
        let (_, publisher) = first.clone().into_cluster_jwt(1).unwrap();
        let (_, unmanaged) = first.into_live_jwt(1).unwrap();
        assert!(fence.renew(&publisher).await.unwrap());
        assert_eq!(
            fence.admit(2, &staged).await.unwrap(),
            JwtAdmission::Admitted
        );
        let before = fence.load().await.unwrap();
        for candidate in [
            staged
                .clone()
                .with_issuer("different-issuer")
                .expect("valid fixed issuer candidate"),
            staged
                .clone()
                .with_audience("different-audience")
                .expect("valid fixed audience candidate"),
            staged
                .clone()
                .with_expiration(1800, staged.refresh_expiration())
                .expect("valid fixed expiration candidate"),
            staged
                .clone()
                .with_expiration(staged.access_expiration(), staged.refresh_expiration() + 1)
                .expect("valid fixed expiration candidate"),
            staged
                .clone()
                .with_min_password_length(staged.min_password_length() + 1)
                .expect("valid fixed password policy candidate"),
        ] {
            assert!(fence.activate(&publisher, 2, candidate).await.is_err());
        }
        assert!(fence.activate(&unmanaged, 2, staged.clone()).await.is_err());
        let after = fence.load().await.unwrap();
        assert_eq!(before.replica_grants, after.replica_grants);
        assert_eq!(before.lease_until_ms, after.lease_until_ms);
        assert_eq!(before.revision, after.revision);
        assert_eq!(publisher.generation().unwrap(), 1);
        assert!(fence.activate(&publisher, 2, staged).await.unwrap());
        assert_eq!(publisher.generation().unwrap(), 2);
    }

    #[tokio::test]
    async fn candidate_grant_is_not_an_ack_until_local_publication() {
        let keys = FenceKeys::generate();
        let db = database().await;
        let fence = JwtGenerationFence::new(db.clone());
        let until = chrono::Utc::now().timestamp() + 3600;
        let first = keys.config(ROOT, "old", keys.old(), None);
        let staged = keys.config(ROOT, "old", keys.old(), Some(("new", &keys.next, until)));
        let promoted = keys.config(ROOT, "new", &keys.next, Some(("old", keys.old(), until)));
        assert_eq!(
            fence.admit(1, &first).await.unwrap(),
            JwtAdmission::Admitted
        );
        let (_, a) = first.clone().into_cluster_jwt(1).unwrap();
        let (_, b) = first.into_cluster_jwt(1).unwrap();
        assert!(fence.renew(&a).await.unwrap());
        assert!(fence.renew(&b).await.unwrap());
        assert_eq!(
            fence.admit(2, &staged).await.unwrap(),
            JwtAdmission::Admitted
        );

        // Reserve the next lease but do not install it: this cannot remove
        // either previous grant or authorize the promotion.
        let mac = FenceMac::new(staged.secret()).unwrap();
        let snapshot = staged
            .fence_snapshot(|identity| mac.identity(identity))
            .unwrap();
        assert!(
            fence
                .grant(&a, 2, snapshot, &mac, false)
                .await
                .unwrap()
                .is_some()
        );
        assert_eq!(a.generation().unwrap(), 1);
        assert_eq!(
            fence.admit(3, &promoted).await.unwrap(),
            JwtAdmission::AwaitingReplicas
        );
        assert!(fence.activate(&a, 2, staged).await.unwrap());
        assert_eq!(
            fence.admit(3, &promoted).await.unwrap(),
            JwtAdmission::AwaitingReplicas
        );
        let stored = fence.load().await.unwrap();
        let grants = stored.live_grants().unwrap();
        assert!(grants.values().any(|grant| grant.generation == 1));
        // A disconnected B cannot ACK; it stops locally and its old grant
        // remains a barrier until the conservative database deadline.
        b.revoke_lease();
        let mut remaining = grants;
        remaining.retain(|_, grant| grant.generation != 1);
        let horizon = remaining
            .values()
            .map(|grant| grant.until_ms)
            .max()
            .unwrap_or(0);
        db.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
            "UPDATE auth_jwt_generation_fence SET replica_grants = ?1, lease_until_ms = ?2 WHERE id = 1",
            vec![serde_json::to_string(&remaining).unwrap().into(), horizon.into()],
        )).await.unwrap();
        assert_eq!(
            fence.admit(3, &promoted).await.unwrap(),
            JwtAdmission::Admitted
        );
    }

    #[tokio::test]
    async fn cluster_drain_fences_old_holders_before_advancing() {
        let keys = FenceKeys::generate();
        use crate::{decode_access_token, encode_access_token};
        use rustok_core::UserRole;
        use uuid::Uuid;
        let db = database().await;
        let fence = JwtGenerationFence::new(db.clone());
        let first = keys.config(ROOT, "old", keys.old(), None);
        let second = keys.config(ROOT, "new", &keys.next, None);
        assert_eq!(
            fence.admit(1, &first).await.unwrap(),
            JwtAdmission::Admitted
        );
        let (live_a, a) = first.clone().into_cluster_jwt(1).unwrap();
        let (live_b, b) = first.into_cluster_jwt(1).unwrap();
        let issue = |cfg: &AuthConfig| {
            encode_access_token(
                cfg,
                Uuid::new_v4(),
                Uuid::new_v4(),
                UserRole::Customer,
                Uuid::new_v4(),
            )
        };
        assert!(issue(&live_a).is_err());
        assert!(fence.renew(&a).await.unwrap());
        assert!(fence.renew(&b).await.unwrap());
        let old = issue(&live_a).unwrap();
        assert!(decode_access_token(&live_b, &old).is_ok());
        assert_eq!(
            fence.admit(2, &second).await.unwrap(),
            JwtAdmission::Draining
        );
        assert!(!fence.renew(&a).await.unwrap());
        assert!(!fence.renew(&b).await.unwrap());
        // Simulate all local leases and the conservative DB deadline expiring.
        a.revoke_lease();
        b.revoke_lease();
        db.execute_unprepared("UPDATE auth_jwt_generation_fence SET lease_until_ms = 0, replica_grants = '{}' WHERE id = 1")
            .await.unwrap();
        assert!(issue(&live_a).is_err());
        assert!(decode_access_token(&live_b, &old).is_err());
        assert_eq!(
            fence.admit(2, &second).await.unwrap(),
            JwtAdmission::Admitted
        );
        assert!(!fence.renew(&a).await.unwrap());
        // revoke_lease is terminal host shutdown, not a renewable clock
        // expiry. Stopped publishers must not reopen at a later generation.
        assert!(a.publish(2, second.clone()).is_err());
        assert!(b.publish(2, second.clone()).is_err());
        assert!(issue(&live_a).is_err());
        assert!(issue(&live_b).is_err());

        let (next_a, a) = second.clone().into_cluster_jwt(2).unwrap();
        let (next_b, b) = second.into_cluster_jwt(2).unwrap();
        assert!(issue(&next_a).is_err());
        assert!(issue(&next_b).is_err());
        assert!(fence.renew(&a).await.unwrap());
        assert!(fence.renew(&b).await.unwrap());
        assert!(issue(&next_a).is_ok());
        assert!(decode_access_token(&next_a, &old).is_err());
        assert!(decode_access_token(&next_b, &issue(&next_a).unwrap()).is_ok());
        assert!(issue(&live_a).is_err());
        assert!(issue(&live_b).is_err());
    }

    #[tokio::test]
    async fn malformed_registry_keys_are_refused_before_expiry_or_ack() {
        let keys = FenceKeys::generate();
        let db = database().await;
        let fence = JwtGenerationFence::new(db.clone());
        let first = keys.config(ROOT, "old", keys.old(), None);
        assert_eq!(
            fence.admit(1, &first).await.unwrap(),
            JwtAdmission::Admitted
        );
        let (_, publisher) = first.into_cluster_jwt(1).unwrap();
        assert!(fence.renew(&publisher).await.unwrap());
        let stored = fence.load().await.unwrap();
        let mut grants = stored.live_grants().unwrap();
        let key = grants.keys().next().unwrap().clone();
        let grant = grants.remove(&key).unwrap();
        grants.insert("invalid-incarnation:1".to_string(), grant);
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE auth_jwt_generation_fence SET replica_grants = ?1 WHERE id = 1",
            vec![serde_json::to_string(&grants).unwrap().into()],
        ))
        .await
        .unwrap();
        assert!(fence.renew(&publisher).await.is_err());
    }

    #[tokio::test]
    async fn persists_floor_and_tombstones_across_store_recreation() {
        let keys = FenceKeys::generate();
        let db = database().await;
        let first = keys.config(ROOT, "old", keys.old(), None);
        let second = keys.config(ROOT, "new", &keys.next, None);
        let fence = JwtGenerationFence::new(db.clone());
        fence.admit(1, &first).await.unwrap();
        fence.admit(2, &second).await.unwrap();
        drop(fence);
        let restarted = JwtGenerationFence::new(db);
        restarted.admit(2, &second).await.unwrap();
        assert!(restarted.admit(1, &first).await.is_err());
        assert!(restarted.admit(2, &first).await.is_err());
        assert!(restarted.admit(3, &first).await.is_err());
        assert!(
            restarted
                .admit(3, &keys.config(ROOT, "renamed", keys.old(), None))
                .await
                .is_err()
        );
        assert!(
            restarted
                .admit(3, &keys.config(ROOT, "old", &keys.third, None))
                .await
                .is_err()
        );
        assert!(
            restarted
                .admit(
                    3,
                    &keys.config(
                        "different-host-root-for-fence-tests-32bytes",
                        "new",
                        &keys.next,
                        None
                    )
                )
                .await
                .is_err()
        );
        restarted
            .admit(3, &keys.config(ROOT, "third", &keys.third, None))
            .await
            .unwrap();
        let row = restarted.load().await.unwrap();
        assert!(!row.payload.contains("-----BEGIN ") && !row.payload.contains(ROOT));
        assert!(!row.payload.contains(keys.old().public_pem()));
        assert!(!row.payload.contains(keys.next.public_pem()));
    }

    #[tokio::test]
    async fn staged_keys_promote_once_and_retirement_is_terminal() {
        let keys = FenceKeys::generate();
        let fence = JwtGenerationFence::new(database().await);
        let until = chrono::Utc::now().timestamp() + 3600;
        let first = keys.config(ROOT, "old", keys.old(), None);
        fence.admit(1, &first).await.unwrap();
        let staged = keys.config(ROOT, "old", keys.old(), Some(("new", &keys.next, until)));
        fence.admit(2, &staged).await.unwrap();
        let extended = keys.config(
            ROOT,
            "old",
            keys.old(),
            Some(("new", &keys.next, until + 1)),
        );
        assert!(fence.admit(3, &extended).await.is_err());
        let promoted = keys.config(ROOT, "new", &keys.next, Some(("old", keys.old(), until)));
        fence.admit(3, &promoted).await.unwrap();
        assert!(fence.admit(4, &staged).await.is_err());
        let demoted = keys.config(ROOT, "old", keys.old(), Some(("new", &keys.next, until)));
        assert!(fence.admit(4, &demoted).await.is_err());
        fence
            .admit(4, &keys.config(ROOT, "new", &keys.next, None))
            .await
            .unwrap();
        assert!(fence.admit(5, &promoted).await.is_err());
    }

    #[test]
    fn same_reuse_identity_cannot_change_exact_verifier() {
        let keys = FenceKeys::generate();
        let config = keys.config(ROOT, "old", keys.old(), None);
        let mac = FenceMac::new(config.secret()).unwrap();
        let current = config
            .fence_snapshot(|identity| mac.identity(identity))
            .unwrap();
        let mut next = current.clone();
        next.get_mut("JWT")
            .unwrap()
            .keys
            .get_mut("old")
            .unwrap()
            .verification_identity = "changed-exact-verifier".into();
        assert!(current != next);
        assert!(Ledger::enroll(1, current).advance(2, next, 1).is_err());
    }

    #[tokio::test]
    async fn missing_or_tampered_authority_is_not_reenrolled() {
        let keys = FenceKeys::generate();
        let db = database().await;
        let fence = JwtGenerationFence::new(db.clone());
        let first = keys.config(ROOT, "old", keys.old(), None);
        fence.admit(1, &first).await.unwrap();
        db.execute_unprepared(
            "UPDATE auth_jwt_generation_fence SET tag = '0000000000000000000000000000000000000000000000000000000000000000' WHERE id = 1",
        ).await.unwrap();
        assert!(matches!(
            fence.admit(1, &first).await,
            Err(AuthError::Internal(_))
        ));
        db.execute_unprepared("DELETE FROM auth_jwt_generation_fence WHERE id = 1")
            .await
            .unwrap();
        assert!(matches!(
            fence.admit(2, &first).await,
            Err(AuthError::Internal(_))
        ));
    }

    #[tokio::test]
    async fn pre_enrollment_history_cannot_become_a_signer() {
        let keys = FenceKeys::generate();
        let fence = JwtGenerationFence::new(database().await);
        let until = chrono::Utc::now().timestamp() + 3600;
        let first = keys.config(ROOT, "old", keys.old(), Some(("new", &keys.next, until)));
        fence.admit(1, &first).await.unwrap();
        let promoted = keys.config(ROOT, "new", &keys.next, Some(("old", keys.old(), until)));
        assert!(fence.admit(2, &promoted).await.is_err());
    }

    #[tokio::test]
    async fn concurrent_same_generation_conflict_has_one_authority() {
        let keys = FenceKeys::generate();
        let db = database().await;
        let a = JwtGenerationFence::new(db.clone());
        let b = JwtGenerationFence::new(db);
        let first = keys.config(ROOT, "one", keys.old(), None);
        let second = keys.config(ROOT, "two", &keys.next, None);
        let (left, right) = tokio::join!(a.admit(1, &first), b.admit(1, &second));
        assert_ne!(left.is_ok(), right.is_ok());
        if left.is_ok() {
            a.admit(1, &first).await.unwrap();
            assert!(b.admit(1, &second).await.is_err());
        } else {
            b.admit(1, &second).await.unwrap();
            assert!(a.admit(1, &first).await.is_err());
        }
    }
}
