//! Durable owner operations for the platform module-composition projection.
//!
//! The host may adapt a typed manifest or release model at its boundary, but
//! it must not write `platform_state` directly. This owner service keeps the
//! active release pointer consistent with the durable composition snapshot.

use async_trait::async_trait;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, Statement, TransactionTrait,
    Value as SqlValue,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

use crate::ModuleCommandContext;
use crate::backend::SupportedBackend;
use rustok_api::{
    ModuleCompositionSnapshotView, PortError, StaticInstalledModuleView, StaticModuleRegistryView,
    manifest_hash::{canonical_manifest_snapshot_json, hash_manifest_snapshot},
};
use rustok_outbox_storage::idempotency::{self, Admission};

/// Stable identity of the single active platform composition projection.
pub const ACTIVE_MODULE_COMPOSITION_ID: &str = "active";

const MODULE_COMPOSITION_OWNER_SLUG: &str = "modules.composition";
const REPLACE_AND_ENQUEUE_BUILD_OPERATION: &str = "replace_and_enqueue_build";

/// Immutable manifest view. Active reads identify the serving composition;
/// candidate build receipts use the revision of the serving base instead.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModuleCompositionSnapshot {
    pub revision: i64,
    pub manifest_hash: String,
    pub manifest: Value,
}

/// Host-only continuity identity of the verified active composition.
/// The revision distinguishes replacements even when the manifest returns
/// to the same hash. The manifest itself stays with the policy resolver.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleCompositionIdentity {
    revision: i64,
    manifest_hash: String,
}

impl ModuleCompositionSnapshot {
    pub fn identity(&self) -> ModuleCompositionIdentity {
        ModuleCompositionIdentity {
            revision: self.revision,
            manifest_hash: self.manifest_hash.clone(),
        }
    }
}

impl ModuleCompositionIdentity {
    pub async fn is_current_on<C: ConnectionTrait>(
        &self,
        connection: &C,
    ) -> Result<bool, ModuleCompositionError> {
        Ok(
            SeaOrmModuleCompositionService::active_snapshot_on(connection)
                .await?
                .identity()
                == *self,
        )
    }

    /// Retain the owner row's shared lock through the effect commit.
    /// On SQLite the owner obtains the write reservation itself.
    /// Neither this check nor the nonlocking check bootstraps missing state.
    pub async fn require_current_in_transaction(
        &self,
        transaction: &DatabaseTransaction,
    ) -> Result<(), ModuleCompositionError> {
        let current =
            SeaOrmModuleCompositionService::lock_active_snapshot_in_transaction(transaction)
                .await?;
        if current.revision != self.revision {
            return Err(ModuleCompositionError::RevisionConflict {
                expected: self.revision,
                current: current.revision,
            });
        }
        if current.manifest_hash != self.manifest_hash {
            return Err(ModuleCompositionError::ManifestHashMismatch);
        }
        Ok(())
    }
}

impl From<ModuleCompositionSnapshot> for ModuleCompositionSnapshotView {
    fn from(snapshot: ModuleCompositionSnapshot) -> Self {
        Self {
            revision: snapshot.revision,
        }
    }
}

/// Host-composed read boundary for browser-safe installed static modules.
///
/// The composition owner controls the active revision, while the host adapts
/// its private manifest into the canonical projection exactly once. Browser
/// transports must not deserialize or inspect that manifest themselves.
#[async_trait]
pub trait StaticInstalledModuleReader: Send + Sync {
    async fn list(
        &self,
    ) -> Result<Vec<StaticInstalledModuleView>, StaticInstalledModuleReaderError>;
}

/// Stable host-port failure for an unavailable installed-module projection.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum StaticInstalledModuleReaderError {
    #[error("static installed module projection is unavailable")]
    Unavailable,
}

/// A host-composed installed-module reader shared with internal transports.
#[derive(Clone)]
pub struct SharedStaticInstalledModuleReader(pub Arc<dyn StaticInstalledModuleReader>);

/// Upper bound shared by GraphQL and native module-registry reads.
pub const STATIC_MODULE_REGISTRY_MAX_LIMIT: u32 = 100;

/// Request for one tenant- and locale-aware browser-safe module-registry view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StaticModuleRegistryQuery {
    pub tenant_id: Uuid,
    pub preferred_locale: String,
    pub fallback_locale: String,
    pub limit: u32,
}

/// Host-composed read boundary for the canonical static module-registry view.
///
/// The host resolves one active composition and applies catalog, effective
/// policy, and lifecycle projections before returning this browser-safe DTO.
#[async_trait]
pub trait StaticModuleRegistryReader: Send + Sync {
    async fn list(
        &self,
        query: StaticModuleRegistryQuery,
    ) -> Result<Vec<StaticModuleRegistryView>, StaticModuleRegistryReaderError>;
}

/// Stable host-port failure for an unavailable static registry projection.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum StaticModuleRegistryReaderError {
    #[error("static module registry projection is unavailable")]
    Unavailable,
}

/// A host-composed static module-registry reader shared with internal transports.
#[derive(Clone)]
pub struct SharedStaticModuleRegistryReader(pub Arc<dyn StaticModuleRegistryReader>);

/// Typed caller identity and concurrency context for one composition mutation.
/// The owner admits it before the host adapts the active manifest, which keeps
/// completed retries replayable after later composition changes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModuleCompositionOperation {
    /// Global composition is owned by the platform, never by an arbitrary
    /// tenant. The context therefore must be platform-scoped (`tenant_id` is
    /// absent) while retaining the authenticated actor and request evidence.
    pub context: ModuleCommandContext,
    pub expected_revision: i64,
}

/// Owner-provided immutable manifest replacement for an admitted operation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModuleCompositionUpdate {
    pub operation: ModuleCompositionOperation,
    pub manifest: Value,
}

/// Terminal composition mutation result retained by the shared owner-operation
/// ledger. Replaying the same idempotency key returns this exact snapshot and
/// build output without evaluating a new CAS or queueing another build.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModuleCompositionBuildReceipt<T> {
    pub snapshot: ModuleCompositionSnapshot,
    pub output: T,
}

/// Owner result for an admitted composition mutation. `replayed` is runtime
/// delivery evidence and is intentionally not persisted in the terminal
/// receipt, so host notification adapters can repair at-least-once delivery.
#[derive(Clone, Debug, PartialEq)]
pub struct ModuleCompositionBuildEnqueueResult<T> {
    pub snapshot: ModuleCompositionSnapshot,
    pub output: T,
    pub replayed: bool,
}

/// Opaque lease for a composition mutation admitted by the shared receipt
/// ledger. It can only be completed or failed by this owner.
pub struct ModuleCompositionBuildLease(idempotency::Lease);

/// Admission outcome before the host reads or adapts a static manifest.
pub enum ModuleCompositionBuildAdmission<T> {
    Run(ModuleCompositionBuildLease),
    Replay(ModuleCompositionBuildEnqueueResult<T>),
}

#[derive(Serialize)]
struct ModuleCompositionOperationReceiptRequest<'a, R> {
    // The authenticated actor is the replay-principal boundary. Trace and
    // correlation values from the command context are observability evidence
    // and must not turn an otherwise identical retry into a conflict.
    actor_id: Uuid,
    expected_revision: i64,
    request: &'a R,
}

/// Host adapter that enqueues a build using the composition owner's open
/// transaction. The owner controls the transaction boundary; the host only
/// adapts its build persistence contract.
/// Failure of a [`ModuleCompositionBuildEnqueuer`] port. The composition
/// owner holds the transaction open, so `Unavailable` (the build queue
/// cannot accept work) aborts the operation while `Store` reports the
/// adapter's persistence failure.
#[derive(Debug, Error)]
pub enum ModuleCompositionBuildEnqueueError {
    #[error("{0}")]
    Unavailable(String),
    #[error("{0}")]
    Store(String),
}

#[async_trait]
pub trait ModuleCompositionBuildEnqueuer: Send + Sync {
    type Output: Send + Serialize + DeserializeOwned;

    async fn enqueue(
        &self,
        transaction: &DatabaseTransaction,
        snapshot: &ModuleCompositionSnapshot,
    ) -> Result<Self::Output, ModuleCompositionBuildEnqueueError>;
}

/// Owner-side database adapter for module-composition state.
#[derive(Clone)]
pub struct SeaOrmModuleCompositionService {
    db: DatabaseConnection,
}

/// Database adapter for the narrow active integration profile contract.
pub struct DatabaseActiveModuleCompositionReader(SeaOrmModuleCompositionService);

impl DatabaseActiveModuleCompositionReader {
    pub fn shared(
        db: DatabaseConnection,
    ) -> rustok_api::module_policy::SharedActiveModuleCompositionReader {
        rustok_api::module_policy::SharedActiveModuleCompositionReader(Arc::new(Self(
            SeaOrmModuleCompositionService::new(db),
        )))
    }
}

#[async_trait]
impl rustok_api::module_policy::ActiveModuleCompositionReader
    for DatabaseActiveModuleCompositionReader
{
    async fn integration_profile(
        &self,
        owner_slug: &str,
        retired_slug: &str,
        default_key: &str,
    ) -> Result<rustok_api::module_policy::ActiveModuleIntegrationProfile, PortError> {
        use rustok_api::module_policy::ActiveModuleIntegrationProfile;

        let snapshot = self.0.active_snapshot().await.map_err(|_| {
            PortError::unavailable("modules.composition_unavailable", "No serving composition")
        })?;
        let modules = &snapshot.manifest["modules"];
        let ai_selected = modules["ai"].is_object();
        let owner_selected = modules[owner_slug].is_object();
        let retired_selected = modules.get(retired_slug).is_some();
        let mut default_enabled = None;
        if ai_selected && owner_selected && !retired_selected {
            let defaults = &snapshot.manifest["settings"]["integration_defaults"];
            let invalid = || {
                PortError::unavailable(
                    "modules.integration_defaults_invalid",
                    "Composition integration defaults are invalid",
                )
            };
            if !defaults.is_null() && !defaults.is_object() {
                return Err(invalid());
            }
            if let Some(value) = defaults.get(default_key) {
                default_enabled = Some(value.as_bool().ok_or_else(invalid)?);
            }
        }
        Ok(ActiveModuleIntegrationProfile {
            ai_selected,
            owner_selected,
            retired_selected,
            default_enabled,
        })
    }
}

impl SeaOrmModuleCompositionService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// Loads the already admitted active composition snapshot.
    pub async fn active_snapshot(
        &self,
    ) -> Result<ModuleCompositionSnapshot, ModuleCompositionError> {
        Self::active_snapshot_on(&self.db).await
    }

    /// Ensures the active composition projection exists from a host-loaded
    /// bootstrap snapshot. The owner canonicalizes and hashes the snapshot;
    /// the host never supplies a precomputed identity.
    pub async fn ensure_active_snapshot(
        &self,
        bootstrap_manifest: &Value,
        bootstrap_actor: &str,
    ) -> Result<ModuleCompositionSnapshot, ModuleCompositionError> {
        Self::ensure_active_snapshot_on(&self.db, bootstrap_manifest, bootstrap_actor).await
    }

    /// Admits one static composition mutation before the host reads or adapts
    /// the active manifest. Completed receipts return their immutable output
    /// without invoking the host adapter again.
    pub async fn admit_build_operation<T, R>(
        &self,
        operation: &ModuleCompositionOperation,
        operation_request: &R,
    ) -> Result<ModuleCompositionBuildAdmission<T>, ModuleCompositionError>
    where
        T: Send + Serialize + DeserializeOwned,
        R: Serialize,
    {
        validate_operation(operation)?;
        let receipt_request = ModuleCompositionOperationReceiptRequest {
            actor_id: operation.context.actor_id,
            expected_revision: operation.expected_revision,
            request: operation_request,
        };
        let admission = idempotency::admit(
            &self.db,
            idempotency::OwnerOperationScope::Platform,
            MODULE_COMPOSITION_OWNER_SLUG,
            &operation.context.idempotency_key.to_string(),
            REPLACE_AND_ENQUEUE_BUILD_OPERATION,
            &receipt_request,
        )
        .await
        .map_err(ModuleCompositionError::OperationReceipt)?;

        match admission {
            Admission::Replay(value) => {
                let receipt = serde_json::from_value::<ModuleCompositionBuildReceipt<T>>(value)
                    .map_err(|error| {
                        ModuleCompositionError::OperationReceiptCorrupt(error.to_string())
                    })?;
                Ok(ModuleCompositionBuildAdmission::Replay(
                    ModuleCompositionBuildEnqueueResult {
                        snapshot: receipt.snapshot,
                        output: receipt.output,
                        replayed: true,
                    },
                ))
            }
            Admission::ReplayError(error) => Err(ModuleCompositionError::OperationReceipt(error)),
            Admission::Run(lease) => Ok(ModuleCompositionBuildAdmission::Run(
                ModuleCompositionBuildLease(lease),
            )),
        }
    }

    /// Terminal errors are replayed; retryable errors release the receipt
    /// after rollback so the same command can acquire a new lease.
    pub async fn fail_build_operation(
        &self,
        lease: ModuleCompositionBuildLease,
        error: &PortError,
    ) -> Result<(), ModuleCompositionError> {
        let result = if error.retryable {
            idempotency::release_retryable(&self.db, lease.0, error).await
        } else {
            idempotency::fail(&self.db, lease.0, error).await
        };
        result.map_err(ModuleCompositionError::OperationReceipt)
    }

    /// Replaces the immutable composition snapshot and requests a build in one
    /// transaction after the owner has admitted its operation. A failed enqueue
    /// rolls the CAS update and receipt completion back before this owner stores
    /// the corresponding terminal error.
    pub async fn replace_active_snapshot_and_enqueue<E>(
        &self,
        update: ModuleCompositionUpdate,
        enqueuer: &E,
        lease: ModuleCompositionBuildLease,
    ) -> Result<ModuleCompositionBuildEnqueueResult<E::Output>, ModuleCompositionError>
    where
        E: ModuleCompositionBuildEnqueuer,
    {
        self.enqueue_build(update, enqueuer, lease, None).await
    }

    /// Queue a target pinned to the current serving base without replacing it.
    /// A successful build has no authority to activate this candidate.
    pub async fn enqueue_candidate_build<E>(
        &self,
        update: ModuleCompositionUpdate,
        expected_base_hash: &str,
        enqueuer: &E,
        lease: ModuleCompositionBuildLease,
    ) -> Result<ModuleCompositionBuildEnqueueResult<E::Output>, ModuleCompositionError>
    where
        E: ModuleCompositionBuildEnqueuer,
    {
        self.enqueue_build(update, enqueuer, lease, Some(expected_base_hash))
            .await
    }

    async fn enqueue_build<E>(
        &self,
        update: ModuleCompositionUpdate,
        enqueuer: &E,
        lease: ModuleCompositionBuildLease,
        candidate_base_hash: Option<&str>,
    ) -> Result<ModuleCompositionBuildEnqueueResult<E::Output>, ModuleCompositionError>
    where
        E: ModuleCompositionBuildEnqueuer,
    {
        let transaction = if candidate_base_hash.is_some() {
            crate::backend::begin_fenced_transaction(&self.db).await
        } else {
            self.db.begin().await
        }
        .map_err(|error| ModuleCompositionError::Store(error.to_string()))?;
        crate::backend::set_platform_scope(&transaction)
            .await
            .map_err(|error| ModuleCompositionError::Store(error.to_string()))?;
        let result = async {
            let snapshot = if let Some(expected_base_hash) = candidate_base_hash {
                let base = Self::lock_active_snapshot_in_transaction(&transaction).await?;
                if update.operation.expected_revision != base.revision {
                    return Err(ModuleCompositionError::RevisionConflict {
                        expected: update.operation.expected_revision,
                        current: base.revision,
                    });
                }
                if base.manifest_hash != expected_base_hash {
                    return Err(ModuleCompositionError::ManifestHashMismatch);
                }
                let manifest = canonical_manifest_snapshot_json(&update.manifest)
                    .map_err(|error| ModuleCompositionError::Serialize(error.to_string()))?;
                ModuleCompositionSnapshot {
                    revision: base.revision,
                    manifest_hash: hash_manifest_snapshot(&manifest),
                    manifest,
                }
            } else {
                Self::replace_active_snapshot_on(&transaction, update).await?
            };
            let output = enqueuer
                .enqueue(&transaction, &snapshot)
                .await
                .map_err(ModuleCompositionError::BuildEnqueue)?;
            let receipt = ModuleCompositionBuildReceipt { snapshot, output };
            idempotency::complete(&transaction, lease.0, &receipt)
                .await
                .map_err(ModuleCompositionError::OperationReceipt)?;
            Ok(receipt)
        }
        .await;
        match result {
            Ok(result) => {
                transaction
                    .commit()
                    .await
                    .map_err(|error| ModuleCompositionError::Store(error.to_string()))?;
                Ok(ModuleCompositionBuildEnqueueResult {
                    snapshot: result.snapshot,
                    output: result.output,
                    replayed: false,
                })
            }
            Err(error) => {
                if let Err(rollback_err) = transaction.rollback().await {
                    tracing::warn!(%rollback_err, "failed to rollback module composition transaction");
                    // Do not release a receipt when rollback is not confirmed.
                    return Err(ModuleCompositionError::Store(rollback_err.to_string()));
                }
                let failure = operation_failure(&error);
                self.fail_build_operation(lease, &failure).await?;
                Err(error)
            }
        }
    }

    async fn replace_active_snapshot_on<C: ConnectionTrait>(
        connection: &C,
        update: ModuleCompositionUpdate,
    ) -> Result<ModuleCompositionSnapshot, ModuleCompositionError> {
        let current = Self::active_snapshot_on(connection).await?;
        if update.operation.expected_revision != current.revision {
            return Err(ModuleCompositionError::RevisionConflict {
                expected: update.operation.expected_revision,
                current: current.revision,
            });
        }
        let next_revision = current
            .revision
            .checked_add(1)
            .ok_or(ModuleCompositionError::RevisionOverflow)?;
        let canonical_manifest = canonical_manifest_snapshot_json(&update.manifest)
            .map_err(|error| ModuleCompositionError::Serialize(error.to_string()))?;
        let manifest_hash = hash_manifest_snapshot(&canonical_manifest);
        let backend = SupportedBackend::new(connection.get_database_backend())
            .map_err(|error| ModuleCompositionError::Store(error.to_string()))?;
        let placeholders = (1..=6)
            .map(|index| backend.placeholder(index))
            .collect::<Vec<_>>();
        let result = connection
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE platform_state SET revision = {}, manifest_json = {}, manifest_hash = {}, \
                     updated_by = {}, updated_at = {} WHERE id = {} AND revision = {}",
                    placeholders[0],
                    placeholders[1],
                    placeholders[2],
                    placeholders[3],
                    backend.now_sql(),
                    placeholders[4],
                    placeholders[5],
                ),
                vec![
                    next_revision.into(),
                    SqlValue::Json(Some(Box::new(canonical_manifest.clone()))),
                    manifest_hash.clone().into(),
                    update.operation.context.actor_id.to_string().into(),
                    ACTIVE_MODULE_COMPOSITION_ID.into(),
                    current.revision.into(),
                ],
            ))
            .await
            .map_err(|error| ModuleCompositionError::Store(error.to_string()))?;
        if result.rows_affected() != 1 {
            let refreshed = Self::active_snapshot_on(connection).await?;
            return Err(ModuleCompositionError::RevisionConflict {
                expected: current.revision,
                current: refreshed.revision,
            });
        }
        Ok(ModuleCompositionSnapshot {
            revision: next_revision,
            manifest_hash,
            manifest: canonical_manifest,
        })
    }

    pub async fn active_snapshot_on<C: ConnectionTrait>(
        connection: &C,
    ) -> Result<ModuleCompositionSnapshot, ModuleCompositionError> {
        Self::read_active_snapshot_on(connection, false).await
    }

    /// Hold the active composition against owner CAS updates. SQLite has
    /// no row lock: reserve the writer before reading, even for background
    /// callers that have not acquired another owner fence yet.
    pub async fn lock_active_snapshot_in_transaction(
        transaction: &sea_orm::DatabaseTransaction,
    ) -> Result<ModuleCompositionSnapshot, ModuleCompositionError> {
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(|error| ModuleCompositionError::Store(error.to_string()))?;
        if backend == SupportedBackend::Sqlite {
            let result = transaction
                .execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "UPDATE platform_state SET revision = revision WHERE id = {}",
                        backend.placeholder(1)
                    ),
                    vec![ACTIVE_MODULE_COMPOSITION_ID.into()],
                ))
                .await
                .map_err(|error| ModuleCompositionError::Store(error.to_string()))?;
            if result.rows_affected() != 1 {
                return Err(ModuleCompositionError::MissingActiveComposition);
            }
        }
        Self::read_active_snapshot_on(transaction, true).await
    }

    async fn read_active_snapshot_on<C: ConnectionTrait>(
        connection: &C,
        lock: bool,
    ) -> Result<ModuleCompositionSnapshot, ModuleCompositionError> {
        let backend = SupportedBackend::new(connection.get_database_backend())
            .map_err(|error| ModuleCompositionError::Store(error.to_string()))?;
        let row = connection
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT revision, manifest_hash, CAST(manifest_json AS TEXT) AS manifest_json \
                     FROM platform_state WHERE id = {}{}",
                    backend.placeholder(1),
                    if lock && backend == SupportedBackend::Postgres {
                        " FOR SHARE"
                    } else {
                        ""
                    },
                ),
                vec![ACTIVE_MODULE_COMPOSITION_ID.into()],
            ))
            .await
            .map_err(|error| ModuleCompositionError::Store(error.to_string()))?
            .ok_or(ModuleCompositionError::MissingActiveComposition)?;
        let revision = row
            .try_get("", "revision")
            .map_err(|error| ModuleCompositionError::Store(error.to_string()))?;
        if revision < 1 {
            return Err(ModuleCompositionError::InvalidRevision);
        }
        let manifest_json: String = row
            .try_get("", "manifest_json")
            .map_err(|error| ModuleCompositionError::Store(error.to_string()))?;
        let manifest = serde_json::from_str(&manifest_json)
            .map_err(|error| ModuleCompositionError::Deserialize(error.to_string()))?;
        let manifest_hash: String = row
            .try_get("", "manifest_hash")
            .map_err(|error| ModuleCompositionError::Store(error.to_string()))?;
        // The stored hash is the build artifact identity for this snapshot
        // (hosts pass it to the build queue as `artifact_identity`). Writers
        // canonicalize and hash before storing, so a mismatch means the row
        // was corrupted or written outside the owner: fail closed instead of
        // building/serving a manifest under an identity it does not have.
        if hash_manifest_snapshot(&manifest) != manifest_hash {
            return Err(ModuleCompositionError::ManifestHashMismatch);
        }
        Ok(ModuleCompositionSnapshot {
            revision,
            manifest_hash,
            manifest,
        })
    }

    pub async fn ensure_active_snapshot_on<C: ConnectionTrait>(
        connection: &C,
        bootstrap_manifest: &Value,
        bootstrap_actor: &str,
    ) -> Result<ModuleCompositionSnapshot, ModuleCompositionError> {
        if bootstrap_actor.trim().is_empty() {
            return Err(ModuleCompositionError::InvalidBootstrapActor);
        }
        let canonical_manifest = canonical_manifest_snapshot_json(bootstrap_manifest)
            .map_err(|error| ModuleCompositionError::Serialize(error.to_string()))?;
        let backend = SupportedBackend::new(connection.get_database_backend())
            .map_err(|error| ModuleCompositionError::Store(error.to_string()))?;
        let placeholders = (1..=4)
            .map(|index| backend.placeholder(index))
            .collect::<Vec<_>>();
        connection
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO platform_state (\
                        id, revision, manifest_json, manifest_hash, updated_by, created_at, updated_at\
                     ) VALUES ({}, 1, {}, {}, {}, {}, {}) ON CONFLICT DO NOTHING",
                    placeholders[0],
                    placeholders[1],
                    placeholders[2],
                    placeholders[3],
                    backend.now_sql(),
                    backend.now_sql(),
                ),
                vec![
                    ACTIVE_MODULE_COMPOSITION_ID.into(),
                    SqlValue::Json(Some(Box::new(canonical_manifest.clone()))),
                    hash_manifest_snapshot(&canonical_manifest).into(),
                    bootstrap_actor.to_owned().into(),
                ],
            ))
            .await
            .map_err(|error| ModuleCompositionError::Store(error.to_string()))?;
        Self::active_snapshot_on(connection).await
    }
}

#[derive(Debug, Error)]
pub enum ModuleCompositionError {
    #[error("active composition revision is invalid")]
    InvalidRevision,
    #[error("active composition manifest does not match its stored manifest hash")]
    ManifestHashMismatch,
    #[error("composition operation requires a positive expected revision")]
    InvalidExpectedRevision,
    #[error("composition operation command context is invalid: {0}")]
    InvalidCommandContext(String),
    #[error("composition operation must use the platform command scope")]
    InvalidOperationScope,
    #[error("active composition revision overflowed")]
    RevisionOverflow,
    #[error("active composition revision conflict: expected {expected}, current {current}")]
    RevisionConflict { expected: i64, current: i64 },
    #[error("bootstrap actor identity is required")]
    InvalidBootstrapActor,
    #[error("active module composition is unavailable")]
    MissingActiveComposition,
    #[error("module composition owner-operation receipt error: {0}")]
    OperationReceipt(PortError),
    #[error("module composition owner-operation receipt is corrupt: {0}")]
    OperationReceiptCorrupt(String),
    #[error("module composition store error: {0}")]
    Store(String),
    #[error("module composition build enqueue failed: {0}")]
    BuildEnqueue(#[from] ModuleCompositionBuildEnqueueError),
    #[error("failed to serialize module composition: {0}")]
    Serialize(String),
    #[error("failed to deserialize module composition: {0}")]
    Deserialize(String),
}

fn validate_operation(
    operation: &ModuleCompositionOperation,
) -> Result<(), ModuleCompositionError> {
    operation
        .context
        .validate()
        .map_err(|error| ModuleCompositionError::InvalidCommandContext(error.to_string()))?;
    if operation.context.tenant_id.is_some() {
        return Err(ModuleCompositionError::InvalidOperationScope);
    }
    if operation.expected_revision < 1 {
        return Err(ModuleCompositionError::InvalidExpectedRevision);
    }
    Ok(())
}

fn operation_failure(error: &ModuleCompositionError) -> PortError {
    match error {
        ModuleCompositionError::RevisionConflict { .. } => {
            PortError::conflict("modules.composition_revision_conflict", error.to_string())
        }
        ModuleCompositionError::BuildEnqueue(_) | ModuleCompositionError::Store(_) => {
            PortError::unavailable("modules.composition_unavailable", error.to_string())
        }
        ModuleCompositionError::InvalidRevision
        | ModuleCompositionError::InvalidExpectedRevision
        | ModuleCompositionError::InvalidCommandContext(_)
        | ModuleCompositionError::InvalidOperationScope
        | ModuleCompositionError::InvalidBootstrapActor
        | ModuleCompositionError::Serialize(_)
        | ModuleCompositionError::Deserialize(_) => {
            PortError::validation("modules.composition_invalid_request", error.to_string())
        }
        ModuleCompositionError::RevisionOverflow
        | ModuleCompositionError::ManifestHashMismatch
        | ModuleCompositionError::MissingActiveComposition
        | ModuleCompositionError::OperationReceipt(_)
        | ModuleCompositionError::OperationReceiptCorrupt(_) => {
            PortError::invariant_violation("modules.composition_invariant", error.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};
    use sea_orm_migration::{MigrationTrait, SchemaManager};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use uuid::Uuid;

    use rustok_outbox::SysEventsMigration;

    use super::*;

    struct RecordingEnqueuer {
        calls: AtomicUsize,
    }

    #[async_trait]
    impl ModuleCompositionBuildEnqueuer for RecordingEnqueuer {
        type Output = i64;

        async fn enqueue(
            &self,
            _transaction: &DatabaseTransaction,
            snapshot: &ModuleCompositionSnapshot,
        ) -> Result<Self::Output, ModuleCompositionBuildEnqueueError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(snapshot.revision)
        }
    }

    struct FailingEnqueuer;

    #[async_trait]
    impl ModuleCompositionBuildEnqueuer for FailingEnqueuer {
        type Output = ();

        async fn enqueue(
            &self,
            _transaction: &DatabaseTransaction,
            _snapshot: &ModuleCompositionSnapshot,
        ) -> Result<Self::Output, ModuleCompositionBuildEnqueueError> {
            Err(ModuleCompositionBuildEnqueueError::Unavailable(
                "build queue unavailable".to_string(),
            ))
        }
    }

    async fn setup_database() -> DatabaseConnection {
        let database = Database::connect("sqlite::memory:")
            .await
            .expect("database");
        database
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                "CREATE TABLE platform_state (\
                    id TEXT PRIMARY KEY,\
                    revision INTEGER NOT NULL,\
                    manifest_json TEXT NOT NULL,\
                    manifest_hash TEXT NOT NULL,\
                    updated_by TEXT NULL,\
                    created_at TEXT NOT NULL,\
                    updated_at TEXT NOT NULL\
                 )"
                .to_string(),
            ))
            .await
            .expect("composition table");
        SysEventsMigration
            .up(&SchemaManager::new(&database))
            .await
            .expect("owner operation receipt table");
        database
    }

    fn operation(expected_revision: i64, idempotency_key: Uuid) -> ModuleCompositionOperation {
        ModuleCompositionOperation {
            context: ModuleCommandContext {
                actor_id: Uuid::new_v4(),
                tenant_id: None,
                trace_id: "test:platform-composition".to_string(),
                correlation_id: Uuid::new_v4(),
                idempotency_key,
            },
            expected_revision,
        }
    }

    fn update(operation: ModuleCompositionOperation, manifest: Value) -> ModuleCompositionUpdate {
        ModuleCompositionUpdate {
            operation,
            manifest,
        }
    }

    #[test]
    fn owner_projects_the_browser_safe_composition_revision() {
        let view = ModuleCompositionSnapshotView::from(ModuleCompositionSnapshot {
            revision: 9,
            manifest_hash: "sha256:manifest".to_string(),
            manifest: serde_json::json!({ "modules": {} }),
        });

        assert_eq!(view.revision, 9);
        assert_eq!(
            serde_json::to_value(view).expect("composition view serializes"),
            serde_json::json!({ "revision": 9 })
        );
    }

    async fn admit_recording_operation(
        service: &SeaOrmModuleCompositionService,
        operation: &ModuleCompositionOperation,
        request: &Value,
    ) -> ModuleCompositionBuildLease {
        match service
            .admit_build_operation::<i64, _>(operation, request)
            .await
            .expect("admit composition operation")
        {
            ModuleCompositionBuildAdmission::Run(lease) => lease,
            ModuleCompositionBuildAdmission::Replay(_) => {
                panic!("first operation admission must run")
            }
        }
    }

    #[tokio::test]
    async fn bootstrap_canonicalizes_and_reuses_the_active_snapshot() {
        let database = setup_database().await;
        let service = SeaOrmModuleCompositionService::new(database);

        let snapshot = service
            .ensure_active_snapshot(&serde_json::json!({ "z": 1, "a": 2 }), "bootstrap")
            .await
            .expect("bootstrap snapshot");
        assert_eq!(snapshot.revision, 1);
        assert_eq!(snapshot.manifest, serde_json::json!({ "a": 2, "z": 1 }));
        assert_eq!(
            service
                .ensure_active_snapshot(&serde_json::json!({ "changed": true }), "bootstrap")
                .await
                .expect("existing snapshot"),
            snapshot
        );
    }

    #[tokio::test]
    async fn composition_identity_rejects_aba_and_does_not_bootstrap_missing_state() {
        let database = setup_database().await;
        let service = SeaOrmModuleCompositionService::new(database.clone());
        let initial = service
            .ensure_active_snapshot(&serde_json::json!({"default_enabled": ["a"]}), "bootstrap")
            .await
            .unwrap();
        let original = initial.identity();
        let enqueuer = RecordingEnqueuer {
            calls: AtomicUsize::new(0),
        };
        for (revision, manifest) in [
            (1, serde_json::json!({"default_enabled": ["b"]})),
            (2, initial.manifest.clone()),
        ] {
            let command = operation(revision, Uuid::new_v4());
            let lease = admit_recording_operation(&service, &command, &manifest).await;
            service
                .replace_active_snapshot_and_enqueue(update(command, manifest), &enqueuer, lease)
                .await
                .unwrap();
            assert!(!original.is_current_on(&database).await.unwrap());
        }
        let restored = service.active_snapshot().await.unwrap();
        assert_eq!(restored.manifest_hash, initial.manifest_hash);
        assert_eq!(restored.revision, 3);
        let renewed = restored.identity();
        // The owner must take its own SQLite write reservation without
        // requiring a prior slug lock or modifying the active revision.
        let tx = crate::backend::begin_fenced_transaction(&database)
            .await
            .unwrap();
        assert!(matches!(
            original.require_current_in_transaction(&tx).await,
            Err(ModuleCompositionError::RevisionConflict {
                expected: 1,
                current: 3
            })
        ));
        renewed.require_current_in_transaction(&tx).await.unwrap();
        tx.rollback().await.unwrap();

        database
            .execute_unprepared("DELETE FROM platform_state WHERE id = 'active'")
            .await
            .unwrap();
        assert!(matches!(
            renewed.is_current_on(&database).await,
            Err(ModuleCompositionError::MissingActiveComposition)
        ));
        assert!(matches!(
            service.active_snapshot().await,
            Err(ModuleCompositionError::MissingActiveComposition)
        ));
        let tx = crate::backend::begin_fenced_transaction(&database)
            .await
            .unwrap();
        assert!(matches!(
            renewed.require_current_in_transaction(&tx).await,
            Err(ModuleCompositionError::MissingActiveComposition)
        ));
        tx.rollback().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_composition_identity_fences_owner_replacement_in_both_directions() {
        use std::time::Duration;
        let db = Database::connect(std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let schema = format!("composition_fence_{}", Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let setup = db.begin().await.unwrap();
        setup
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        setup.execute_unprepared("CREATE TABLE platform_state (id TEXT PRIMARY KEY, revision BIGINT NOT NULL, manifest_json JSONB NOT NULL, manifest_hash TEXT NOT NULL, updated_by TEXT, created_at TIMESTAMPTZ NOT NULL, updated_at TIMESTAMPTZ NOT NULL)").await.unwrap();
        let initial = SeaOrmModuleCompositionService::ensure_active_snapshot_on(
            &setup,
            &serde_json::json!({"default_enabled": ["a"]}),
            "bootstrap",
        )
        .await
        .unwrap()
        .identity();
        setup.commit().await.unwrap();

        // An effect that already owns the shared row lock precedes the CAS.
        let effect = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        effect
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        initial
            .require_current_in_transaction(&effect)
            .await
            .unwrap();
        let worker_db = db.clone();
        let worker_schema = schema.clone();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let mut writer = tokio::spawn(async move {
            let tx = crate::backend::begin_fenced_transaction(&worker_db)
                .await
                .unwrap();
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {worker_schema}"))
                .await
                .unwrap();
            ready_tx.send(()).unwrap();
            let updated = SeaOrmModuleCompositionService::replace_active_snapshot_on(
                &tx,
                update(
                    operation(1, Uuid::new_v4()),
                    serde_json::json!({"default_enabled": ["b"]}),
                ),
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
            updated.identity()
        });
        ready_rx.await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(150), &mut writer)
                .await
                .is_err()
        );
        effect.commit().await.unwrap();
        let second = writer.await.unwrap();

        // A replacement that holds the row first invalidates the waiting
        // effect even when the manifest returns to its original hash.
        let writer = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        writer
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        SeaOrmModuleCompositionService::replace_active_snapshot_on(
            &writer,
            update(
                operation(2, Uuid::new_v4()),
                serde_json::json!({"default_enabled": ["a"]}),
            ),
        )
        .await
        .unwrap();
        let worker_db = db.clone();
        let worker_schema = schema.clone();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let mut effect = tokio::spawn(async move {
            let tx = crate::backend::begin_fenced_transaction(&worker_db)
                .await
                .unwrap();
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {worker_schema}"))
                .await
                .unwrap();
            ready_tx.send(()).unwrap();
            let result = second.require_current_in_transaction(&tx).await;
            tx.rollback().await.unwrap();
            result
        });
        ready_rx.await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(150), &mut effect)
                .await
                .is_err()
        );
        writer.commit().await.unwrap();
        assert!(matches!(
            effect.await.unwrap(),
            Err(ModuleCompositionError::RevisionConflict {
                expected: 2,
                current: 3
            })
        ));
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn active_snapshot_rejects_a_manifest_that_does_not_match_its_stored_hash() {
        let database = setup_database().await;
        let service = SeaOrmModuleCompositionService::new(database.clone());
        service
            .ensure_active_snapshot(&serde_json::json!({ "initial": true }), "bootstrap")
            .await
            .expect("bootstrap snapshot");

        // Rewrite the manifest without updating its hash: the stored hash is
        // the build artifact identity, so the owner must fail closed.
        database
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                "UPDATE platform_state SET manifest_json = '{\"tampered\":true}' WHERE id = 'active'"
                    .to_string(),
            ))
            .await
            .expect("tamper manifest");
        assert!(matches!(
            service.active_snapshot().await,
            Err(ModuleCompositionError::ManifestHashMismatch)
        ));

        // Restore the manifest and corrupt only the hash instead.
        database
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                "UPDATE platform_state SET manifest_json = '{\"initial\":true}', manifest_hash = 'deadbeef' WHERE id = 'active'"
                    .to_string(),
            ))
            .await
            .expect("tamper hash");
        assert!(matches!(
            service.active_snapshot().await,
            Err(ModuleCompositionError::ManifestHashMismatch)
        ));
    }

    #[tokio::test]
    async fn admission_requires_platform_scoped_context_and_positive_revision() {
        let service = SeaOrmModuleCompositionService::new(setup_database().await);
        let request = serde_json::json!({ "change": "install" });

        let tenant_scoped = ModuleCompositionOperation {
            context: ModuleCommandContext {
                actor_id: Uuid::new_v4(),
                tenant_id: Some(Uuid::new_v4()),
                trace_id: "test:tenant-composition".to_string(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
            expected_revision: 1,
        };
        assert!(matches!(
            service
                .admit_build_operation::<i64, _>(&tenant_scoped, &request)
                .await,
            Err(ModuleCompositionError::InvalidOperationScope)
        ));

        for operation in [
            ModuleCompositionOperation {
                context: ModuleCommandContext {
                    actor_id: Uuid::nil(),
                    tenant_id: None,
                    trace_id: "test:invalid-actor".to_string(),
                    correlation_id: Uuid::new_v4(),
                    idempotency_key: Uuid::new_v4(),
                },
                expected_revision: 1,
            },
            ModuleCompositionOperation {
                context: ModuleCommandContext {
                    actor_id: Uuid::new_v4(),
                    tenant_id: None,
                    trace_id: "".to_string(),
                    correlation_id: Uuid::new_v4(),
                    idempotency_key: Uuid::new_v4(),
                },
                expected_revision: 1,
            },
            ModuleCompositionOperation {
                context: ModuleCommandContext {
                    actor_id: Uuid::new_v4(),
                    tenant_id: None,
                    trace_id: "test:invalid-idempotency".to_string(),
                    correlation_id: Uuid::new_v4(),
                    idempotency_key: Uuid::nil(),
                },
                expected_revision: 1,
            },
        ] {
            let error = match service
                .admit_build_operation::<i64, _>(&operation, &request)
                .await
            {
                Ok(_) => panic!("invalid operation context must fail before receipt admission"),
                Err(error) => error,
            };
            assert!(matches!(
                error,
                ModuleCompositionError::InvalidCommandContext(_)
            ));
        }

        assert!(matches!(
            service
                .admit_build_operation::<i64, _>(&operation(0, Uuid::new_v4()), &request)
                .await,
            Err(ModuleCompositionError::InvalidExpectedRevision)
        ));
    }

    #[tokio::test]
    async fn admission_records_the_platform_receipt_scope() {
        let database = setup_database().await;
        let service = SeaOrmModuleCompositionService::new(database.clone());
        let operation = operation(1, Uuid::new_v4());
        let _lease = admit_recording_operation(
            &service,
            &operation,
            &serde_json::json!({ "change": "install" }),
        )
        .await;

        let row = database
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT tenant_id, scope_key FROM owner_operation_receipts".to_string(),
            ))
            .await
            .expect("load receipt")
            .expect("composition receipt");
        let tenant_id: Option<String> = row.try_get("", "tenant_id").expect("tenant ID");
        let scope_key: String = row.try_get("", "scope_key").expect("scope key");
        assert_eq!(tenant_id, None);
        assert_eq!(scope_key, "platform");
    }

    #[tokio::test]
    async fn candidate_build_pins_the_base_and_replays_without_changing_serving_state() {
        let database = setup_database().await;
        let service = SeaOrmModuleCompositionService::new(database);
        let base = service
            .ensure_active_snapshot(&serde_json::json!({"modules": {"blog": {}}}), "bootstrap")
            .await
            .unwrap();
        let enqueuer = RecordingEnqueuer {
            calls: AtomicUsize::new(0),
        };
        let request = serde_json::json!({"change": "uninstall", "module": "blog"});
        let operation = operation(base.revision, Uuid::new_v4());
        let lease = admit_recording_operation(&service, &operation, &request).await;
        let target = serde_json::json!({"modules": {}});
        let candidate = service
            .enqueue_candidate_build(
                update(operation.clone(), target.clone()),
                &base.manifest_hash,
                &enqueuer,
                lease,
            )
            .await
            .unwrap();
        assert_eq!(candidate.snapshot.revision, base.revision);
        assert_eq!(candidate.snapshot.manifest, target);
        assert_ne!(candidate.snapshot.manifest_hash, base.manifest_hash);
        assert_eq!(service.active_snapshot().await.unwrap(), base);
        let ModuleCompositionBuildAdmission::Replay(replay) = service
            .admit_build_operation::<i64, _>(&operation, &request)
            .await
            .unwrap()
        else {
            panic!("candidate receipt must replay");
        };
        assert_eq!(replay.snapshot, candidate.snapshot);
        assert_eq!(enqueuer.calls.load(Ordering::SeqCst), 1);

        let stale = self::operation(base.revision + 1, Uuid::new_v4());
        let stale_lease = admit_recording_operation(&service, &stale, &request).await;
        let error = service
            .enqueue_candidate_build(
                update(stale, target.clone()),
                &base.manifest_hash,
                &enqueuer,
                stale_lease,
            )
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            ModuleCompositionError::RevisionConflict { .. }
        ));
        assert_eq!(enqueuer.calls.load(Ordering::SeqCst), 1);
        assert_eq!(service.active_snapshot().await.unwrap(), base);

        let wrong_base = self::operation(base.revision, Uuid::new_v4());
        let lease = admit_recording_operation(&service, &wrong_base, &request).await;
        let error = service
            .enqueue_candidate_build(
                update(wrong_base, target),
                &"0".repeat(64),
                &enqueuer,
                lease,
            )
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            ModuleCompositionError::ManifestHashMismatch
        ));
        assert_eq!(enqueuer.calls.load(Ordering::SeqCst), 1);
        assert_eq!(service.active_snapshot().await.unwrap(), base);
    }

    #[tokio::test]
    async fn snapshot_replacement_requires_revision_and_replays_the_terminal_build() {
        let database = setup_database().await;
        let service = SeaOrmModuleCompositionService::new(database);
        service
            .ensure_active_snapshot(&serde_json::json!({ "initial": true }), "bootstrap")
            .await
            .expect("bootstrap snapshot");

        let enqueuer = RecordingEnqueuer {
            calls: AtomicUsize::new(0),
        };
        let request = serde_json::json!({ "change": "install", "reason": "test" });
        let initial_operation = operation(1, Uuid::new_v4());
        let lease = admit_recording_operation(&service, &initial_operation, &request).await;
        let updated = service
            .replace_active_snapshot_and_enqueue(
                update(
                    initial_operation.clone(),
                    serde_json::json!({ "z": 1, "a": 2 }),
                ),
                &enqueuer,
                lease,
            )
            .await
            .expect("replace snapshot");
        assert_eq!(updated.snapshot.revision, 2);
        assert_eq!(
            updated.snapshot.manifest,
            serde_json::json!({ "a": 2, "z": 1 })
        );
        assert_eq!(updated.output, 2);

        let replay = service
            .admit_build_operation::<i64, _>(&initial_operation, &request)
            .await
            .expect("terminal receipt must replay");
        let ModuleCompositionBuildAdmission::Replay(replay) = replay else {
            panic!("completed operation must replay");
        };
        assert_eq!(replay.snapshot, updated.snapshot);
        assert_eq!(replay.output, updated.output);
        assert!(!updated.replayed);
        assert!(replay.replayed);
        assert_eq!(enqueuer.calls.load(Ordering::SeqCst), 1);

        let mut changed_evidence = initial_operation.clone();
        changed_evidence.context.trace_id = "test:changed-composition-trace".to_string();
        changed_evidence.context.correlation_id = Uuid::new_v4();
        let changed_observability_replay = service
            .admit_build_operation::<i64, _>(&changed_evidence, &request)
            .await
            .expect("changed observability context replays composition operation");
        let ModuleCompositionBuildAdmission::Replay(changed_observability_replay) =
            changed_observability_replay
        else {
            panic!("changed observability context must replay the completed operation");
        };
        assert_eq!(changed_observability_replay.snapshot, updated.snapshot);
        assert_eq!(changed_observability_replay.output, updated.output);
        assert!(changed_observability_replay.replayed);

        assert!(matches!(
            {
                let stale_operation = operation(1, Uuid::new_v4());
                let stale_lease = admit_recording_operation(
                    &service,
                    &stale_operation,
                    &serde_json::json!({ "change": "install", "reason": "stale" }),
                )
                .await;
                service
                    .replace_active_snapshot_and_enqueue(
                        update(stale_operation, serde_json::json!({ "another": true })),
                        &enqueuer,
                        stale_lease,
                    )
                    .await
            },
            Err(ModuleCompositionError::RevisionConflict {
                expected: 1,
                current: 2,
            })
        ));
    }

    #[tokio::test]
    async fn build_enqueue_and_snapshot_cas_commit_or_rollback_together() {
        let database = setup_database().await;
        let service = SeaOrmModuleCompositionService::new(database);
        service
            .ensure_active_snapshot(&serde_json::json!({ "initial": true }), "bootstrap")
            .await
            .expect("bootstrap snapshot");

        let committed_operation = operation(1, Uuid::new_v4());
        let committed_lease = admit_recording_operation(
            &service,
            &committed_operation,
            &serde_json::json!({ "change": "install", "reason": "commit" }),
        )
        .await;
        let receipt = service
            .replace_active_snapshot_and_enqueue(
                update(
                    committed_operation,
                    serde_json::json!({ "committed": true }),
                ),
                &RecordingEnqueuer {
                    calls: AtomicUsize::new(0),
                },
                committed_lease,
            )
            .await
            .expect("atomic composition update");
        assert_eq!(receipt.snapshot.revision, 2);
        assert_eq!(receipt.output, 2);
        let failing_operation = operation(2, Uuid::new_v4());
        let failing_lease = admit_recording_operation(
            &service,
            &failing_operation,
            &serde_json::json!({ "change": "install", "reason": "rollback" }),
        )
        .await;
        assert!(matches!(
            service
                .replace_active_snapshot_and_enqueue(
                    update(
                        failing_operation.clone(),
                        serde_json::json!({ "rolled_back": true })
                    ),
                    &FailingEnqueuer,
                    failing_lease,
                )
                .await,
            Err(ModuleCompositionError::BuildEnqueue(_))
        ));
        assert_eq!(
            service.active_snapshot().await.expect("active snapshot"),
            receipt.snapshot
        );
        let retry = service
            .admit_build_operation::<(), _>(
                &failing_operation,
                &serde_json::json!({ "change": "install", "reason": "rollback" }),
            )
            .await
            .expect("retryable queue failure releases the receipt");
        assert!(matches!(retry, ModuleCompositionBuildAdmission::Run(_)));
    }
}
